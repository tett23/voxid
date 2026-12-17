# ADR 0009: GUI、オーディオエンジン、BS.1770-4 計測、およびネイティブドライバ接続の統合

Status: accepted-pending

## 文脈

`voxid` は [ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) から [ADR 0008](0008-native-driver-install-and-permissions.md) までを通じて、設定管理、仮想音声デバイス抽象化、ステレオミキサー、GPUI シェル、エンジンランタイム、レベル計測、Wasm 対応、およびネイティブドライバ導入の各サブシステムを定義した。
しかし、これらのコンポーネントはまだ独立したモジュールとして存在しており、起動から音声入出力、UI 操作、計測表示、および設定永続化までを一貫して結ぶ統合経路が未定義である。
そのため、`v1.0.0-rc.1` として利用者が単体でアプリケーションを起動して操作し、配信ソフトウェアと接続できる状態へ到達するための統合境界を決定する必要がある。

## 調査した事項

現在のリポジトリ実装を調査した結果、各サブシステム間には次の接続ギャップが存在する。

`crates/voxid-gui` の `VoxidApp` は、プラットフォーム非依存の状態モデル `VoxidShellState` とローカルの `WaveformRing` を保持しているが、起動時の `config.toml` 読み込み、終了時の保存、および `AudioEngineRuntime` や `engine.sock` への接続処理を持たない。
そのため、GUI 上のスライダーやボタン操作は `VoxidShellState` のメモリ上の値を変えるだけで、音声処理と設定ファイルの双方に反映されない。

`crates/voxid/src/engine/runtime.rs` の `AudioEngineRuntime` と `EngineCommand` は、基本的なゲイン、パン、ミュート、バイパス、およびスナップショット適用の指令を持つが、入力のディレイ補正（`delay_ms`）、位相反転（`phase_invert`）、ソロモード（`SoloMode`）、ならびにグループの有効化およびソロを切り替える指令を欠いている。
さらに、`VoxidShellState` の `ChannelMixerState::pan` は `[-1.0, 1.0]` の範囲で定義されているのに対し、`VoxidConfig` の `InputDevice::pan` と `MixerSnapshot` は `[-100.0, 100.0]` の範囲で定義されている。

`crates/voxid/src/engine/graph.rs` の `AudioGraph` は、第 6 段階の `MeteringTap` として簡易な `BasicWaveformTap` を既定値で組み込んでいる。
そのため、[ADR 0006](0006-level-and-loudness-metering.md) で実装済みの `LevelMeter` が計算する True Peak と Momentary LUFS はまだ `WaveformBucket` に供給されていない。

`crates/voxid-cli` の `voxid run` は、単一インスタンスロックと IPC サーバーを起動するものの、[ADR 0008](0008-native-driver-install-and-permissions.md) の `voxid::driver` が提供するドライバプロトコル互換性とマイク権限の起動前検査を呼び出していない。
加えて、`crates/voxid-hal-driver/src/lib.rs` の `HalDriverState` は `MemoryAudioBackend` によるスタブ状態であり、`coreaudiod` と `voxid` エンジンを結ぶ `shm_open` と `mmap` の共有メモリ境界、および `.driver` バンドルを組み立てるビルドスクリプトも未実装である。

## 実装すること

### `voxid-gui` の起動とライフサイクル

`voxid-gui` は起動時にまず設定ファイルのパスを解決して `config.toml` を読み込み、存在しない場合は検証済みの既定 `VoxidConfig` をメモリ上に用意する。
設定パスの解決順序は `--config`（または `-c`）、環境変数 `VOXID_CONFIG`、カレントディレクトリの `config.toml` とする。
次に、ランタイムディレクトリの `engine.sock` へ接続を試み、既存エンジンが応答するかを判定する。

既存の `AudioEngineRuntime` が稼働中であれば、`voxid-gui` は `RuntimeMode::AttachedClient` として `engine.sock` 経由の IPC 接続を確立する。
この場合、`voxid-gui` は新規の `engine.lock` を取得せず、既存エンジンが保持する設定と稼働状態を同期して UI を初期化する。
一方で `engine.sock` が不在または未応答であれば、`voxid-gui` は `RuntimeMode::EmbeddedInGui` として自ら `engine.lock` と `engine.sock` を確立し、読み込んだ `VoxidConfig` からインプロセスで `AudioEngineRuntime` を起動する。

アプリケーションの終了時、`EmbeddedInGui` モードのときは `AudioEngineRuntime` へ優雅な停止を指示し、オーディオスレッドの停止と `engine.lock` および `engine.sock` の解放を待つ。
その後、未保存のデバウンス待ち変更を含む最新の `VoxidConfig` を `config.toml` へ一時ファイル経由でアトミックに書き出してからプロセスを終了する。
`AttachedClient` モードのときはバックグラウンドのヘッドレスエンジンを停止させず、自身の IPC 接続とローカルの未保存タイマーだけを閉じて終了する。

### `VoxidShellState` 操作とエンジンおよび設定永続化の配線

`voxid-gui` におけるユーザー操作を音声エンジンと `config.toml` の双方へ一貫して反映するため、統合層 `GuiEngineBridge` を設ける。
`VoxidApp` は `VoxidShellState` の状態変更を直接完結させず、すべてのミキサー操作を `GuiEngineBridge` へ渡す。

単一パラメータの変更操作（入力の有効化、ソロ、ゲイン、パン、ディレイ、位相反転、バイパス、グループの有効化、ソロ、ゲイン、出力バスへのセンド、および物理モニター選択）は、即座に `EngineCommand` へ変換する。
`EmbeddedInGui` モードではその `EngineCommand` を `EngineCommandQueue` へ直接投入し、`AttachedClient` モードでは対応する `IpcRequest` として `engine.sock` へ送信する。
同時に `GuiEngineBridge` はメモリ上の `VoxidConfig` を更新して検証し、50 ms のデバウンス間隔で `config.toml` へアトミック保存する。

構造を変更する操作（デバイスの追加と削除、グループの作成と削除、およびスナップショットの切り替え）は、`voxid::edit` 相当の純粋な設定編集関数を用いて新しい `VoxidConfig` を構築して検証する。
検証に成功したときのみ即座に `config.toml` へアトミック保存し、`MixerSnapshot` を生成して `EngineCommand::ApplySnapshot`（または `AttachedClient` 時の `IpcRequest::ReloadConfig` と `IpcRequest::SnapshotApply`）を送出する。
検証に失敗した場合は `VoxidConfig`、`config.toml`、および稼働中エンジンの状態を一切変更せず、UI のステータス表示へエラーを通知する。

なお、`VoxidShellState` と `VoxidConfig` の間で表現が異なる値は `GuiEngineBridge` が変換を担う。
具体的には、`ChannelMixerState::pan`（`[-1.0, 1.0]`）に `100.0` を乗じて `InputDevice::pan`（`[-100.0, 100.0]`）へ変換し、逆方向の同期時は `100.0` で除した上でそれぞれ有効範囲へクランプする。

### `AudioGraph` の `MeteringTap` と `LevelMeter` および 2D キャンバスの接続

`AudioGraph` の第 6 段階で用いる既定の `MeteringTap` を、簡易な `BasicWaveformTap` から [ADR 0006](0006-level-and-loudness-metering.md) の `LevelMeter` を内蔵した `Bs1770MeteringTap` へ置き換える。
`Bs1770MeteringTap` は `MeteringTap::reset` が呼ばれた初期化時または構成変更時にのみ、すべての入力チャンネルとすべての出力バスの合計数分の `LevelMeter::new(48_000)` を事前確保する。

オーディオスレッド上で呼ばれる `MeteringTap::process_channel` の内部では、ヒープ確保、解放、およびブロッキングロックを一切行わない。
各チャンネルに対応する固定長配列ベースの `LevelMeter::process_frames` へステレオフレーム列を渡し、480 フレーム（48 kHz で 10 ms）が埋まるたびにコールバック内で `LevelFrame` を受け取る。
受け取った `LevelFrame` は `WaveformBucket::from_level_frame` 相当のゼロアロケーション変換で `WaveformBucket` へ詰め替え、`WaveformProducer::try_push` で `WaveformRing` へ書き込む。
`WaveformRing` が満杯のときはオーディオスレッドを止めずにバケットを破棄し、ドロップ回数のカウンタのみを原子的に加算する。

入力チャンネルと出力バスを単一の `WaveformRing` で混同せずに識別するため、両者に重複しない `ChannelId` を割り当てる。
`VoxidApp` は描画フレームごとに `WaveformConsumer` から到着済みの `WaveformBucket` をすべてドレインする。
`VoxidShellState::frozen` が偽のときはドレインしたバケットを `TrackWaveformHistory` へ追加し、`frozen` が真のときはリング溢れを防ぐためドレインのみを行ってバケットを破棄し、画面上の履歴を凍結する。
また、`AttachedClient` モードのときは、エンジン側のメータリング配信（共有メモリ上のメータリングリングまたは IPC の購読ストリーム）から受信した `WaveformBucket` を GUI 側の `WaveformRing` へ流し込むことで、インプロセス時と同一の描画経路を維持する。

### `voxid run` の起動前検査

`voxid run` は `AudioEngineRuntime` のオーディオグラフを開始する前に、[ADR 0008](0008-native-driver-install-and-permissions.md) で定めた `voxid::driver` を用いて起動前検査（プリフライトチェック）を実行する。
検査対象は、導入済みドライババンドルの有無、バンドルの `VoxidShmProtocolVersion` とエンジンの `SHM_PROTOCOL_VERSION` の一致、および macOS における `MicrophonePermission` の状態である。

ドライバの未導入、プロトコル不一致、またはマイク権限の拒否と制限が検出された場合、`voxid run` は標準エラー出力へ原因と利用者が実行すべき対処コマンド（`voxid driver install` やシステム設定の案内）を明確な警告として出力する。
このとき、物理ドライバデバイスを参照するチャンネル（`driver_device` が設定された入力または出力）については、対応するデバイス状態を `DeviceLifecycleState::Disabled` または `Faulted` として扱う。
一方で、仮想音声デバイスのみで構成されたルーティングおよびテスト用の `MemoryAudioBackend` 構成は、プリフライト警告が出ていても起動をブロックせずに続行する。

### macOS 共有メモリ IPC 境界とドライババンドル構築スクリプト

`voxid-hal-driver`（`coreaudiod` プロセス内）と `voxid` エンジン（ユーザープロセス）の間のリアルタイム音声データ受け渡しは、POSIX の `shm_open` と `mmap` を用いた単一の共有メモリ領域で行う。
macOS の `shm_open` は先頭の `/` を含む名前長が 31 バイト以内という制限を持つため、共有メモリオブジェクト名は `/voxid-shm-<uid>-v1` の形式とし、31 バイト未満に収める。

共有メモリ領域の先頭には `ShmArenaHeader` を配置し、マジック値、`SHM_PROTOCOL_VERSION`、エンジンの生存フラグ、および最大スロット数（入力 32、出力 32 の合計 64 スロット）を記録する。
各スロットには [ADR 0002](0002-virtual-audio-device-backend.md) で定義した `SharedRingHeader` と固定長インターリーブ `f32` サンプル配列を連続配置する。
`voxid` エンジン側が起動時に `shm_open(O_CREAT | O_RDWR)` と `ftruncate` で領域を初期化し、`peer_alive` を真に保ちながら読み書きを行う。
`voxid-hal-driver` 側はプラグインの初期化または非リアルタイムの制御スレッドでのみ `shm_open` と `mmap` を実行し、`ShmArenaHeader::protocol_version` が `SHM_PROTOCOL_VERSION` と一致することを検証する。
`coreaudiod` から呼ばれる `DoIOOperation` リアルタイムコールバック内では `shm_open`、`mmap`、ヒープ確保、およびロックを一切行わず、マップ済みの `SharedRingHeader` だけを参照して音声サンプルを転送する。
プロトコル不一致、未マップ、またはエンジンの `peer_alive` が偽のとき、`DoIOOperation` は直ちに無音（`0.0_f32`）を書き込んで戻る。

さらに、macOS 上で配布および導入可能な `Voxid.driver` バンドルを再現性高く生成するため、`scripts/macos/build-driver-bundle.sh` を整備する。
このスクリプトは `cargo build -p voxid-hal-driver --release` を実行し、生成された動的ライブラリを `Voxid.driver/Contents/MacOS/Voxid` へ配置した上で、`CFBundleIdentifier`、`CFBundleExecutable`、`CFBundleShortVersionString`、`VoxidShmProtocolVersion`、および `AudioServerPlugIn` 用の `CFPlugInFactories` と `CFPlugInTypes` を含む `Contents/Info.plist` を書き出す。

## 実装しないこと

声変換パイプラインの DSP ステージ編集、EQ、コンプレッサー、サイドチェインダッキング、録音機能、および 3D 波形表示は `v1.0.0-rc.2` 以降の対象であり、本 ADR では実装しない。
`voxid-pipewire` における実 Linux `pipewire-rs` デーモンとの音声ストリーム接続は別 ADR の対象とし、本 ADR では扱わない。
`Voxid.driver` への Developer ID 署名と公証、ならびに Wasm ブラウザ版における IndexedDB 等を用いた永続化も本 ADR の範囲外とする。

## 型とデータ構造

統合に伴い、`crates/voxid/src/engine/`、`crates/voxid/src/driver/`、`crates/voxid-gui/`、および `crates/voxid-hal-driver/` に次の型とバリアントを追加および拡張する。

```rust
/// 既存の EngineCommand（ADR 0005）へ統合用バリアントを追加する。
#[derive(Debug, Clone, PartialEq)]
pub enum EngineCommand {
    // 既存のバリアントは変更しない
    SetMasterBypass(bool),
    SetInputEnabled { id: InputId, enabled: bool },
    SetInputGainDb { id: InputId, gain_db: f32 },
    SetInputPan { id: InputId, pan: f32 },
    SetInputMute { id: InputId, muted: bool },
    SetInputBypass { id: InputId, bypass: bool },
    SetBusGainDb { id: BusId, gain_db: f32 },
    SetBusMute { id: BusId, muted: bool },
    SetBusMonitor { id: BusId, monitor: bool },
    SetSend { input_id: InputId, bus_id: BusId, level_db: f32, tap: SendTap, enabled: bool },
    SetGroupGainDb { id: GroupId, gain_db: f32 },
    SetGroupMute { id: GroupId, muted: bool },
    SetMonitorDevice(Option<String>),
    ApplySnapshot(MixerSnapshot),
    // 本 ADR で追加するバリアント
    SetInputDelayMs { id: InputId, delay_ms: f32 },
    SetInputPhaseInvert { id: InputId, phase_invert: bool },
    SetInputSolo { id: InputId, solo: SoloMode },
    SetGroupEnabled { id: GroupId, enabled: bool },
    SetGroupSolo { id: GroupId, solo: bool },
}

/// 既存の IpcRequest（ADR 0005）へ GUI 統合用の要求を追加する。
#[derive(Debug, Clone, PartialEq)]
pub enum IpcRequest {
    Status,
    DevicesList { kind: Option<String> },
    DevicesGain { id: String, db: f32 },
    SnapshotApply { id: String },
    MonitorSet { device: Option<String> },
    BusMonitor { id: String, enabled: bool },
    ReloadConfig,
    Shutdown,
    // 本 ADR で追加するバリアント
    GetConfig,
    SendCommand(EngineCommand),
}
```

`AudioGraph` の第 6 段階に接続する BS.1770-4 メータリングタップ、GUI とエンジンの接続境界、起動前検査の結果型、および共有メモリレイアウトは次のとおり定義する。

```rust
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};
use std::path::PathBuf;
use crate::backend::SharedRingHeader;
use crate::config::VoxidConfig;
use crate::driver::{Compatibility, MicrophonePermission};
use crate::metering::LevelMeter;
use crate::ui_state::{ChannelId, WaveformBucket, WaveformConsumer};

/// ADR 0006 の LevelMeter を用いて 10 ms ごとに WaveformBucket を供給するタップ。
pub struct Bs1770MeteringTap {
    meters: Vec<LevelMeter>,
    dropped_buckets: u64,
}

/// GUI 操作からエンジンおよび config.toml へ反映する統合ブリッジ。
pub struct GuiEngineBridge {
    mode: RuntimeMode,
    config_path: PathBuf,
    config: VoxidConfig,
    pending_save: bool,
}

/// 起動前検査の警告内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreflightWarning {
    DriverNotInstalled,
    DriverProtocolMismatch { driver: u32, engine: u32 },
    MicrophonePermissionNotAuthorized(MicrophonePermission),
}

/// voxid run の起動前検査結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightReport {
    pub compatibility: Compatibility,
    pub microphone: MicrophonePermission,
    pub warnings: Vec<PreflightWarning>,
    pub virtual_routing_ready: bool,
}

/// 共有メモリアリーナの先頭ヘッダ（voxid と voxid-hal-driver の境界）。
#[repr(C)]
pub struct ShmArenaHeader {
    pub magic: u32,
    pub protocol_version: u32,
    pub max_input_slots: u16,
    pub max_output_slots: u16,
    pub engine_pid: AtomicU32,
    pub peer_alive: AtomicBool,
    pub reserved: [u8; 3],
}

/// 1 スロット分の共有メモリ領域（ヘッダと固定長ステレオサンプルリング）。
#[repr(C)]
pub struct ShmSlotRegion {
    pub header: SharedRingHeader,
    /// 48 kHz ステレオで 8192 フレーム分のインターリーブサンプル領域。
    pub samples_bits: [AtomicU32; 8192 * 2],
}
```

## スクリプトと起動時検査の仕様

`scripts/macos/build-driver-bundle.sh` は次の構文で呼び出し、引数を省略したときはワークスペースの `target/release/Voxid.driver` へバンドルを出力する。

```text
scripts/macos/build-driver-bundle.sh [--out-dir <DIR>] [--profile <debug|release>]
```

スクリプトはビルド成果物から `Voxid.driver/Contents/MacOS/Voxid` と `Voxid.driver/Contents/Info.plist` を生成し、バイナリが `voxid_hal_plugin_factory` シンボルを公開していることを `nm` で検証した上で終了コード 0 で終了する。
シンボル欠落やビルド失敗時は不完全なバンドルを残さずに非ゼロの終了コードで終了する。

`voxid run` は起動前検査で警告を検出した際、標準エラー出力へ `voxid: warning:` で始まる診断行を出力した上で仮想ルーティングの実行を継続する。

## 不変条件

統合層および各境界が常に満たすべき性質を以下に定める。

- `I1`: `voxid-gui` の起動時、`engine.sock` が応答すれば `RuntimeMode::AttachedClient` として接続して新規ロックを取得せず、未応答であれば `RuntimeMode::EmbeddedInGui` として単一インスタンスロックと `engine.sock` を確立する。
- `I2`: `GuiEngineBridge` を介したミキサー操作は、検証に成功したときのみ `VoxidConfig` と `EngineCommandQueue`（または IPC）を更新し、検証に失敗したときは直前の `VoxidConfig` と `config.toml` を変更しない。
- `I3`: `ChannelMixerState::pan`（`[-1.0, 1.0]`）と `InputDevice::pan`（`[-100.0, 100.0]`）の相互変換は、範囲外の入力をクランプした上で往復誤差が `1e-5` 以下に収まる。
- `I4`: `Bs1770MeteringTap::process_channel` は任意のブロック長に対してヒープ確保回数とロック取得回数が 0 回であり、480 フレーム蓄積ごとに `LevelMeter` の計算値と一致する `WaveformBucket` を 1 つ生成する。
- `I5`: `VoxidApp` が `frozen` を有効にしている間も `WaveformConsumer` のドレインは継続され、`WaveformRing` の溢れを起こさずに `TrackWaveformHistory` の表示履歴のみを凍結する。
- `I6`: `voxid run` の起動前検査でドライバ未導入、プロトコル不一致、またはマイク権限の非許可が検出された場合でも、仮想ルーティング構成はブロックされずに起動を完了する。
- `I7`: macOS 共有メモリ名 `/voxid-shm-<uid>-v1` のバイト長は 31 バイト未満であり、`ShmArenaHeader::protocol_version` が `SHM_PROTOCOL_VERSION` と一致しない場合、`voxid-hal-driver` はデータ領域を読まずに無音（`0.0_f32`）を出力する。
- `I8`: `voxid-gui` が `EmbeddedInGui` モードで優雅に終了するとき、`AudioEngineRuntime` の停止、ロックとソケットの解放、および `config.toml` のアトミック保存が完了してからプロセスを終了する。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 既存エンジン稼働中と未稼働の 2 状態で `voxid-gui` を起動 | 稼働中は `AttachedClient` になりロックを取らず、未稼働時は `EmbeddedInGui` でロックとソケットを作る | I1 |
| 不正な ID 参照を含むデバイス削除または重複 ID の追加を `GuiEngineBridge` へ渡す | エラーを返し、エンジン状態と `config.toml` は変更前のまま維持される | I2 |
| `pan` に `-1.5`、`0.0`、`1.0` を与えて UI と設定の間で往復変換 | `-1.5` は `-1.0`（設定側 `-100.0`）へクランプされ、`0.0` と `1.0` は誤差 `1e-5` 以下で一致する | I3 |
| 128 フレーム、480 フレーム、960 フレームのブロックを `Bs1770MeteringTap` へ渡す | ヒープ確保 0 回で動作し、累計 480 フレームごとに 1 つの `WaveformBucket` を送出する | I4 |
| `frozen = true` の状態で 5000 バケット分の音声を流す | `WaveformConsumer` は空になり、`TrackWaveformHistory` のバケット数と末尾 `seq` は変化しない | I5 |
| プロトコル不一致かつマイク権限 `Denied` の環境で仮想デバイス構成の `voxid run` を起動 | 警告を出力しつつ起動は成功し、仮想入出力のルーティングが動作する | I6 |
| `uid = 4294967295` での共有メモリ名生成と、プロトコル版 `999` の共有メモリヘッダ受信 | 名前長は 31 バイト未満に収まり、`voxid-hal-driver` は全サンプルに `0.0_f32` を書く | I7 |
| 未保存のゲイン変更を抱えたまま `EmbeddedInGui` の `voxid-gui` を終了 | `config.toml` に最新ゲインが保存され、`engine.lock` と `engine.sock` が削除される | I8 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: `voxid-gui` が起動時に `config.toml` を読み込み、既存エンジンがあれば `AttachedClient`、無ければ `EmbeddedInGui` として起動でき、終了時に設定を安全に保存できる。
- `A2`: `VoxidShellState` 上のデバイス追加削除、グループ操作、全チャンネルパラメータ、センド、モニター選択、およびスナップショット切り替えがエンジンと `config.toml` の双方に反映される。
- `A3`: `AudioGraph` が `Bs1770MeteringTap` を用いて全入力および全出力バスの Peak、RMS、True Peak、Momentary LUFS、およびクリップ状態を `VoxidApp` の 2D キャンバスへ供給できる。
- `A4`: `voxid run` が起動前にドライバ互換性とマイク権限を検査して警告を出しつつ、仮想ルーティングの動作を阻害しない。
- `A5`: `voxid-hal-driver` と `voxid` エンジンが `shm_open` と `mmap` の共有メモリレイアウトで接続でき、`scripts/macos/build-driver-bundle.sh` が有効な `Voxid.driver` バンドルを生成する。

## テスト設計

不変条件 `I1` から `I8` および受けいれ条件 `A1` から `A5` は、モックバックエンド、一時ディレクトリ上の IPC と共有メモリ、およびカスタムアロケータを用いた自動テストで検証し、次のテスト名を付ける。

- `adr0009_i1_a1_gui_startup_selects_attached_or_embedded_mode`: 一時ランタイムディレクトリで既存 `engine.sock` の有無を切り替えて起動モード判定とロック排他を検証する。
- `adr0009_i2_a2_bridge_wires_commands_and_preserves_config_on_error`: `GuiEngineBridge` 経由の正常操作が `EngineCommandQueue` と `config.toml` に反映され、不正操作時に変更前状態が保たれることを検証する。
- `adr0009_i3_pan_scale_conversion_clamps_and_roundtrips`: `ChannelMixerState::pan` と `InputDevice::pan` の境界値クランプと往復精度を検証する。
- `adr0009_i4_a3_bs1770_metering_tap_zero_alloc_and_matches_level_meter`: カスタムアロケータでヒープ確保回数 0 回を確認しつつ、異なるブロック長で `Bs1770MeteringTap` の出力が `LevelMeter` と一致することを検証する。
- `adr0009_i5_frozen_view_drains_ring_without_mutating_history`: `frozen = true` で大量の `WaveformBucket` を送出したとき、リングが満杯にならず表示履歴が凍結されることを検証する。
- `adr0009_i6_a4_preflight_warns_without_blocking_virtual_routing`: プロトコル不一致とマイク権限拒否のモック診断結果で `PreflightReport` が警告を返しつつ仮想ルーティングを許可することを検証する。
- `adr0009_i7_a5_shm_name_length_and_protocol_mismatch_outputs_silence`: 最大長の `uid` に対する共有メモリ名長が 31 バイト未満であること、およびプロトコル不一致時に `voxid-hal-driver` が無音を出力することを検証する。
- `adr0009_i8_a1_graceful_shutdown_flushes_config_and_releases_lock`: `EmbeddedInGui` 終了時にデバウンス中の変更が `config.toml` へ保存され、ロックとソケットが解放されることを検証する。
- `adr0009_a5_build_driver_bundle_script_produces_valid_info_plist`: 手動および macOS CI 上で `scripts/macos/build-driver-bundle.sh` を実行し、`Voxid.driver` の配置構造、`Info.plist` の必須キー、および `voxid_hal_plugin_factory` シンボルの存在を検証する。

## トレードオフ

`voxid-gui` が起動時に既存エンジンへのアタッチとインプロセス起動を自動判別する方式は、起動経路の分岐と IPC 同期の実装量を増やす。
しかし、利用者が事前に `voxid run` を起動していなくても GUI 単体で直ちに音声処理を開始でき、逆にヘッドレスデーモン稼働中は既存の仮想デバイスを切断せずに UI を開閉できるため、この統合方式を採用する。

macOS の共有メモリ IPC において動的スロット割り当てではなく固定長 64 スロットを一括マップする設計は、未使用スロット分の仮想メモリを消費する。
一方で、`DoIOOperation` のリアルタイムスレッド内で `mmap` や再割り当てを一切発生させないためには起動時一括確保が不可欠であり、遅延と安定性を優先して固定レイアウトを採用する。

## 参考文献

- [voxid ロードマップ](../roadmap.md)
- [voxid 仕様書](../specifications.md)
- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0003: ステレオ音声ミキサー、ルーティングエンジンおよびスナップショットの設計](0003-stereo-mixer-routing-and-snapshots.md)
- [ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
- [ADR 0005: オーディオエンジンランタイム、リアルタイム音声グラフ、および制御プレーン](0005-audio-engine-runtime-and-control-plane.md)
- [ADR 0006: ピーク、True Peak、および BS.1770-4 ラウドネス計測](0006-level-and-loudness-metering.md)
- [ADR 0008: ネイティブ仮想音声ドライバの導入と権限管理](0008-native-driver-install-and-permissions.md)
- ITU-R BS.1770-4 (Algorithms to measure audio programme loudness and true-peak audio level)
