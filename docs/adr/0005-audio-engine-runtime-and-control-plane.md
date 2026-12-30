# ADR 0005: オーディオエンジンランタイムと制御プレーンの設計

Status: superseded-pending {"changes":[{"part":"実装すること / 4.（未保存の変更を残す読み直し）","by":["docs/adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md"],"kind":"supplement"},{"part":"実装すること / 5.（CLI が config.toml を更新する手順）","by":["docs/adr/0247-lock-config-read-modify-write.md"],"kind":"supplement"},{"part":"実装すること / 3. ロックフリーコマンドキューとパラメータ平滑化","by":["docs/adr/0287-apply-changes-made-during-io-recovery.md"],"kind":"supplement","note":"デーモンの列は 512 個を足して作り、止める指令のために空ける。"}]}

## 文脈

[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md)、[ADR 0002](0002-virtual-audio-device-backend.md)、[ADR 0003](0003-stereo-mixer-routing-and-snapshots.md)、および [ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) により、設定形式、仮想デバイスバックエンド、ステレオミキサー、および GPUI シェルの各部品は個別に定義された。
しかし、これらを `v1.0.0-rc.1` として統合し、1 本のリアルタイム音声処理ループと制御経路として動かすランタイム構造はまだ定まっていない。

具体的には、ヘッドレス常駐プロセス `voxid run` と GUI アプリケーション `voxid-gui` のどちらがオーディオエンジンを保持するか、複数起動をどう防ぐかを決める必要がある。
あわせて、ブロック単位の音声グラフ実行順序、UI や CLI からオーディオスレッドへのロックフリー指令伝達、設定ファイルのホットリロード、ローカル IPC 仕様、および Wasm 環境でのインプロセス動作を統一的に定義する必要がある。

本 ADR では、これらを結ぶ `AudioEngineRuntime` と制御プレーンの設計を確定する。

## 調査した事項

現在のリポジトリには、[Cargo.toml](../../Cargo.toml) と [src/main.rs](../../src/main.rs) の最小スケルトンのみが存在し、ワークスペース分割や音声エンジン実装はまだ行われていない。

既存の設計文書を確認したところ、関連する仕様は次のとおり定まっている。
[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) は `crates/voxid`（コアライブラリ）、`crates/voxid-cli`（バイナリ `voxid`）、`crates/voxid-gui`（バイナリ `voxid-gui`）の 3 クレート構成と `VoxidConfig`、および `voxid status`、`devices`、`snapshot`、`run` サブコマンドを定義している。
[ADR 0002](0002-virtual-audio-device-backend.md) は `AudioBackend` トレイト、48 kHz ステレオ `f32` の `AudioFormat`、および `RealtimeAudioSlice` を定義し、リアルタイムコールバック内でのヒープ確保とロックを禁止している。
[ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) は `MixerEngine`、`MixerSnapshot`、`InputId`、`GroupId`、`BusId`、および入力から出力バスとモニター出力への処理順序を定義している。
[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) は 10 ms 相当の計測データを送る `WaveformBucket` と `AudioEngineStatus` を定義し、SPSC リングバッファ経由での UI 供給を求めている。

なお、OS ごとの仮想オーディオドライバ実機における最小安定バッファ長と、実 IPC 経由で 10 トラック以上の計測データを連続転送した際の遅延実測値は本ワークツリーでは未確認である。

## 実装すること

本 ADR では、オーディオエンジンランタイムと制御プレーンとして次の 7 点を実装する。

### 1. プロセスモデルと単一インスタンス制御

1 人のユーザーにつき稼働できるアクティブなオーディオエンジンは常に 1 つだけに制限する。
排他制御にはユーザー単位のランタイムディレクトリ（Linux は `$XDG_RUNTIME_DIR/voxid/`、macOS は `$TMPDIR/voxid-<uid>/`）に配置するロックファイル `engine.lock` と、ローカル IPC ソケット `engine.sock` を用いる。

`voxid run` はヘッドレスのオーディオエンジンプロセスを起動し、既定ではバックグラウンド常駐、または `--foreground` 指定時にフォアグラウンドで実行を継続する。
一方、`voxid-gui` は起動時に `engine.sock` への接続を試み、既に `voxid run` が稼働していればそのエンジンへ制御および計測クライアントとして接続する。
既存のエンジンが稼働していない場合のみ、`voxid-gui` は自プロセス内に `AudioEngineRuntime` を起動し、同じ `engine.sock` を公開して後続の `voxid` CLI からの操作も受け付ける。
別の `voxid run` が既にロックを保持中の状態で起動された場合は、既存エンジンを妨害せず `EngineAlreadyRunning` エラーを返して終了する。

### 2. リアルタイム音声グラフのブロック実行順序

オーディオスレッドは固定フレーム長（既定は 48 kHz ステレオで 128 フレーム、約 2.67 ms）のコールバックごとに、次の 6 段階の順序で音声グラフを実行する。

1. 制御スレッドからの SPSC コマンドキューを非ブロッキングでドレインし、各パラメータの目標値と状態フラグを更新する。
2. `AudioBackend` から有効な入力デバイスの `RealtimeAudioSlice` を取得する（無効または `Faulted` の入力は無音 `0.0_f32` とする）。
3. 各入力について、NaN と無限大のサニタイズ、入力有効化とミュート、位相反転、ディレイ補正、および変換バイパスフック（`conversion_bypass` または `master_bypass` が真のときは素通し、偽のときは `v1.0.0-rc.1` では素通しの変換フックを呼び出す）を順に適用する。
4. [ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) の `MixerEngine` により、Pre-Fader 分岐（PFL ソロおよび `SendTap::PreFader`）、平滑化済みゲインと等電力パン、Post-Fader 分岐（AFL ソロおよび `SendTap::PostFader`）を処理し、出力バスおよびモニターミックスへ加算する。
5. 各出力バスの `RealtimeAudioSlice` を `AudioBackend` へ書き込み、選択中の物理モニターデバイスへモニターミックスを出力する。
6. 入力および出力バスの計測タップへブロックを供給し、480 フレーム（10 ms）ごとに `WaveformBucket` を事前確保済みの SPSC 計測キューへ書き込む。

すべての段階において、オーディオスレッドはヒープの確保と解放、ミューテックスの取得、およびブロッキング I/O を一切行わない。

### 3. ロックフリーコマンドキューとパラメータ平滑化

UI スレッドおよび IPC 受信スレッドからオーディオスレッドへの指示は、起動時に事前確保した固定容量（既定 1024 件）の SPSC リングバッファ `EngineCommandQueue` を経由して伝達する。
キューが満杯のとき、送信側はオーディオスレッドを待たせずに `EngineError::CommandQueueFull` を返す。

フェーダー操作、CLI の `gain` 指定、およびスナップショット一括適用による急激な音量変化でジッパーノイズが発生しないよう、ゲイン、パン、センド量、およびミュート減衰にはサンプル単位の線形または指数平滑化（時定数 10 ms、48 kHz で 480 サンプル）を適用する。
スナップショット適用時のように複数パラメータを同時に変える場合も、コマンド列をブロック境界で一括反映し、途中状態が出力へ漏れないようにする。

### 4. 設定ファイルとスナップショットのホットリロード

ネイティブ環境の制御スレッドは、`config.toml` および `snapshots/<id>.toml` の更新を監視（デバウンス 50 ms）し、変更を検知した際に自動で設定を再読み込みする。
読み込み時には [ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) と [ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) の整合性検証を実行する。

構文エラー、重複 ID、または存在しない参照を含む不正なファイルが検出された場合、制御スレッドはエラーを報告して破棄し、オーディオスレッドへは一切のコマンドを送らず直前の妥当な稼働状態を維持する。
検証に成功した場合のみ、制御スレッドが `AudioBackend` 上のデバイス追加、削除、および有効無効を反映し、対応するミキサー更新コマンドを `EngineCommandQueue` へ投入する。

### 5. ローカル IPC による CLI 制御

稼働中のエンジンに対する `voxid` CLI からの操作は、`engine.sock` 上の改行区切り JSON（1 リクエスト 1 レスポンス）で行う。
IPC プロトコルは [ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) の `status`、`devices`（`list`、`add`、`remove`、`enable`、`disable`、`gain`）、および `snapshot apply` に加え、本 ADR で追加する `monitor set`、`bus monitor`、および `reload` を網羅する。

エンジンが稼働中の場合、CLI の変更系コマンドは `config.toml` をアトミックに更新したうえで IPC 経由で稼働中エンジンへ即時反映する。
エンジンが停止中の場合、変更系コマンドは `config.toml` のみを更新して終了し、`status` は `running: false` を含む状態を返す。

### 6. Wasm ターゲットでのインプロセス動作

`wasm32-unknown-unknown` ターゲットでは、OS プロセス、ロックファイル、ローカル IPC ソケット、および設定ファイル監視が存在しない。
そのため、ブラウザ上の `voxid-gui` は外部デーモンへ接続せず、`WebAudioBackend`（AudioWorklet）に直結した `AudioEngineRuntime` を同一タブ内でインプロセス起動する。

このモードでは IPC 層をコンパイル対象から除外し、UI 状態モデルが `EngineCommandQueue` へ直接コマンドを書き込み、同じプロセス内の計測キューから `WaveformBucket` を読み出して 2D 波形ビューを更新する。

### 7. 追加 CLI サブコマンドとフラグ

本 ADR では、`voxid run --foreground` フラグ、物理モニター先を切り替える `voxid monitor set <DEVICE>`、および出力バスのモニター聴取を切り替える `voxid bus monitor --id <ID> <on|off>` を追加する。

## 実装しないこと

声変換アルゴリズム本体、EQ、ダイナミクス、サイドチェインダッキング、録音機能、および 3D 波形表示は `v1.0.0-rc.2` 以降の対象であり、本 ADR では変換ステージを素通しするフックのみを用意する。
Windows 向けの名前付きパイプ IPC やネットワーク越しのリモート制御は本 ADR の対象外とする。
複数ユーザー間でのオーディオエンジン共有や、同一ユーザーによる複数エンジンの同時稼働モードは実装しない。

## 型とデータ構造

`crates/voxid` のランタイムおよび制御プレーンで用いる主要な型を次のとおり定義する。

```rust
use crate::backend::{AudioBackendError, DeviceId};
use crate::config::VoxidConfig;
use crate::mixer::{BusId, GroupId, InputId, MixerError, MixerSnapshot, SendTap};
use crate::ui::AudioEngineStatus;

/// オーディオエンジンランタイムで発生するエラー。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    AlreadyRunning,
    NotRunning,
    CommandQueueFull,
    InvalidConfig(String),
    Backend(AudioBackendError),
    Mixer(MixerError),
    Ipc(String),
}

/// 制御スレッドからオーディオスレッドへ送るロックフリー指令。
#[derive(Debug, Clone, PartialEq)]
pub enum EngineCommand {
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
}

/// ジッパーノイズを防ぐためのサンプル単位平滑化パラメータ。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmoothedParam {
    pub current: f32,
    pub target: f32,
    pub step_per_sample: f32,
}

/// 1 ブロック処理を実行するリアルタイム音声グラフの実行単位。
pub struct AudioGraphStats {
    pub processed_blocks: u64,
    pub xrun_count: u64,
    pub last_block_frames: u32,
}

/// ローカル IPC で送受信する改行区切り JSON リクエスト。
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
}

/// ローカル IPC で返却する改行区切り JSON レスポンス。
#[derive(Debug, Clone, PartialEq)]
pub enum IpcResponse {
    Ok,
    Status(AudioEngineStatus),
    Config(VoxidConfig),
    Error { code: String, message: String },
}

/// 起動モードに応じたエンジン配置形態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeMode {
    /// `voxid run` によるヘッドレスプロセス。
    HeadlessDaemon,
    /// `voxid-gui` 内に埋め込まれたインプロセスエンジン。
    EmbeddedInGui,
    /// `voxid-gui` が既存のヘッドレスプロセスへ IPC 接続する形態。
    AttachedClient,
    /// ブラウザ上の Wasm で IPC なしに動作する形態。
    WasmInProcess,
}
```

`AudioEngineRuntime` は `VoxidConfig` から生成され、ネイティブ環境では `DeviceId` と `InputId` および `BusId` の対応表を制御スレッド側で管理する。
`WaveformBucket` は [ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) で定義された型のまま、`AudioGraph` の計測タップ段階から SPSC 計測キューへ書き込まれる。

## CLI の呼び出しとヘルプ

本 ADR で追加および拡張する CLI の呼び出し構文と実行例は次のとおりである。

```text
voxid run [--foreground]
voxid monitor set <DEVICE>
voxid monitor clear
voxid bus monitor --id <ID> <on|off>

実行例:
  voxid run --foreground
  voxid monitor set "MacBook Pro Speakers"
  voxid bus monitor --id bus-stream on
  voxid bus monitor --id bus-stream off
```

`voxid run --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Run the headless audio routing daemon

Usage: voxid run [OPTIONS]

Options:
      --foreground  Keep the audio engine attached to the foreground terminal
  -h, --help        Print help
```

`voxid monitor --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Manage physical monitor output device

Usage: voxid monitor <COMMAND>

Commands:
  set    Set the physical monitor output device
  clear  Disable physical monitor output
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid bus --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Manage output bus routing and monitoring

Usage: voxid bus <COMMAND>

Commands:
  monitor  Toggle monitor routing for an output bus
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## 不変条件

オーディオエンジンランタイムと制御プレーンが常に満たすべき性質を以下に定める。

- `I1`: 同一ユーザーのランタイムディレクトリにおいて同時に稼働できる `AudioEngineRuntime` は高々 1 つであり、ロック保持中の重複起動は既存エンジンへ影響を与えずに `EngineError::AlreadyRunning` を返す。
- `I2`: オーディオスレッドの 1 ブロック処理は「コマンドドレイン、入力キャプチャ、入力チェーンとバイパス、ミキサー処理、バス出力とモニター出力、計測タップ」の固定順序で実行され、処理中のヒープ確保回数とブロッキングロック取得回数は 0 回である。
- `I3`: `EngineCommandQueue` が容量上限に達した状態での新規コマンド送信はオーディオスレッドをブロックせず `EngineError::CommandQueueFull` を返し、上限未満の連続送信は先入れ先出し（FIFO）順序で反映される。
- `I4`: `SmoothedParam` の目標値を変更したとき、出力係数は急変せず設定された平滑化ステップに従って単調に目標値へ近づき、指定サンプル数経過後に目標値と一致する。
- `I5`: ホットリロード時に不正な `config.toml` または不正な `MixerSnapshot` が渡された場合、制御スレッドはエラーを返して直前の有効なエンジン状態と音響出力を無傷のまま継続する。
- `I6`: 稼働中のエンジンに対して `voxid devices gain`、`voxid snapshot apply`、`voxid monitor set`、または `voxid bus monitor` を実行すると、`config.toml` の内容と稼働中エンジンの状態が一致する。
- `I7`: `wasm32-unknown-unknown` ビルドでは IPC モジュールとファイルシステム監視を含めずにインプロセス構成でコンパイルでき、UI からのコマンドがオーディオコールバックへ直接反映される。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| ロック未取得の状態で `voxid run` を起動し、続けて 2 つ目の `voxid run` を起動 | 1 つ目は成功し、2 つ目は `AlreadyRunning` で終了し 1 つ目は継続する | I1 |
| 128 フレームの音声ブロックを 0 入力 0 出力および 10 入力 10 出力で処理 | 固定順序で全段階が完了し、ヒープ確保回数が 0 回になる | I2 |
| 容量 1024 の `EngineCommandQueue` へ 1024 件と 1025 件目のコマンドを送信 | 1024 件目までは成功し FIFO で処理され、1025 件目は `CommandQueueFull` を返す | I3 |
| ゲインを `0.0` から `1.0` へ変更し 480 サンプル処理 | 初回サンプルは `0.0` と `1.0` の中間値を取り、480 サンプル後に `1.0` に到達する | I4 |
| 稼働中に構文エラーまたは存在しない `BusId` を含む `config.toml` を配置してリロード | リロードはエラーを返し、変更前のゲインとルーティングで音声処理が継続する | I5 |
| 稼働中エンジンへ `voxid monitor set` と `voxid bus monitor --id bus-1 on` を実行 | IPC 応答が成功し、かつ `config.toml` にも同じ設定が保存される | I6 |
| `wasm32-unknown-unknown` ターゲットでインプロセスエンジンへコマンドを投入 | IPC なしでコマンドが適用され、次のブロック出力と `WaveformBucket` に反映される | I7 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: `voxid run` と `voxid run --foreground` でヘッドレスエンジンを起動でき、稼働中は 2 重起動が拒否され、`voxid-gui` が既存エンジンへアタッチして操作できる。
- `A2`: 10 以上の入力と 10 以上の出力バスを持つ構成で、リアルタイム音声ブロック処理がロックフリーかつゼロアロケーションで動作し、10 ms ごとに `WaveformBucket` が出力される。
- `A3`: `config.toml` または `snapshots/<id>.toml` を編集して保存すると、稼働中のエンジンへ自動反映され、不正な変更時は直前の構成が維持される。
- `A4`: 稼働中エンジンに対して `voxid status`、`voxid devices gain`、`voxid snapshot apply`、`voxid monitor set`、および `voxid bus monitor` を実行でき、実行結果が即時反映かつ永続化される。
- `A5`: `wasm32-unknown-unknown` ターゲットで IPC を含まないインプロセスエンジンがビルドでき、ブラウザ上のテストまたは WebAudio モックで入出力と計測が動作する。

## テスト設計

不変条件 `I1` から `I7` と受けいれ条件 `A1` から `A5` は、モックバックエンドおよび一時ディレクトリ上のローカル IPC を用いた自動テストとして実装し、次の命名規則を付ける。

- `adr0005_i1_a1_single_instance_lock_prevents_duplicate_engine`: 一時ランタイムディレクトリ上で 1 つ目のエンジンがロックを取得した後、2 つ目の起動が `EngineError::AlreadyRunning` になることを検証する。
- `adr0005_i2_a2_audio_graph_order_and_zero_allocations`: カスタムアロケータでヒープ確保回数を計測しつつ、入力、バイパスフック、ミキサー、バス出力、モニター出力、および計測タップの順序と 0 アロケーションを検証する。
- `adr0005_i3_command_queue_capacity_and_fifo_order`: 容量 1024 の境界までコマンドが FIFO で処理され、1025 件目で `CommandQueueFull` を返すことを検証する。
- `adr0005_i4_parameter_smoothing_avoids_step_discontinuity`: ゲイン急変時の出力包絡線が単調に補間され、ステップ状の不連続が生じないことを検証する。
- `adr0005_i5_a3_invalid_hot_reload_preserves_previous_state`: 不正な `config.toml` のリロードが拒否され、直前の有効構成が維持されることを検証する。
- `adr0005_i6_a4_ipc_cli_updates_live_engine_and_config`: ローカルソケット経由で `devices gain`、`snapshot apply`、`monitor set`、`bus monitor` を実行し、ライブ状態と `config.toml` の双方が更新されることを検証する。
- `adr0005_i7_a5_wasm_in_process_mode_builds_and_processes`: `wasm32-unknown-unknown` ターゲットでのビルド成功と、IPC なしでのインプロセス音声ブロック処理を検証する。

## トレードオフ

`voxid run` を独立したヘッドレスプロセスとして稼働させ、`voxid-gui` が既存エンジンへのアタッチと未起動時の埋め込み起動の双方に対応する方式は、起動時の接続判定とロック管理の実装を増やす。
しかし、GUI を閉じた状態でも仮想デバイスとミキサーをバックグラウンドで動かし続けられ、CLI からのスクリプト操作と GUI 操作をシームレスに両立できるためこの構成を採用する。

ローカル IPC に gRPC やバイナリプロトコルではなく Unix ドメインソケット上の改行区切り JSON を採用する設計は、高頻度な PCM 音声ストリームの転送には向かない。
一方で、音声データは共有メモリまたはインプロセスに留め、IPC には制御コマンドと低頻度の状態照会だけを流すため、デバッグ容易性と依存クレートの削減を優先して JSON を採用する。

## 参考文献

- [voxid ロードマップ](../roadmap.md)
- [voxid 仕様書](../specifications.md)
- [ADR 0001: クレート分割構成、プレーンテキスト TOML 設定管理、および CLI 基盤](0001-crate-layout-cli-and-plaintext-config.md)
- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0003: ステレオ音声ミキサー、ルーティングエンジンおよびスナップショットの設計](0003-stereo-mixer-routing-and-snapshots.md)
- [ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
