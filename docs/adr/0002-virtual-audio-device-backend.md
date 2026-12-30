# ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装

Status: superseded-pending {"changes":[{"part":"実装すること / 1.（AudioBackend と共通のデータ型の実装の場所を voxid-shm に変え、voxid は再公開する）","by":["docs/adr/0249-split-shared-memory-crate-from-core.md"],"kind":"replace"},{"part":"不変条件 / I5","by":["docs/adr/0288-pin-virtual-device-shared-memory-slots.md"],"kind":"supplement","note":"消した機器のスロットは、記録の無いスロットが尽きてから、ほかの機器に使う。"}]}

## 文脈

`voxid` は OBS Studio の音声ミキサー代替およびフォーリー収録向けの声変換基盤として動作するアプリケーションである。
この用途を満たすため、ステレオ（2 チャンネル）かつサンプリングレート 48 kHz を前提に、10 個以上の入力デバイスと 10 個以上の仮想出力デバイスを同時に扱える構成が求められる。
さらに、利用者は実行中に仮想デバイスを動的に追加、削除、および有効化または無効化できる必要がある。

しかし、仮想音声デバイスを OS へ登録する仕組みはプラットフォームごとに大きく異なる。
単一の実装では macOS と Linux の双方に対応できず、OS 固有のライフサイクル差異が上位のミキサーや DSP 処理へ漏れ出すおそれがある。

したがって、プラットフォーム固有の音声デバイス制御を共通の Rust トレイトで抽象化し、リアルタイムオーディオスレッドの制約を満たすバックエンド構造を定義する。

## 調査した事項

[技術調査レポート](../research/2026-12-16-technical-research.md) および公開ドキュメントの調査により、主要プラットフォームの仮想音声デバイス方式について以下の事実を確認した。

| プラットフォーム | 採用方式 | 実行空間とプロセス境界 | 動的追加と削除の扱い |
| --- | --- | --- | --- |
| macOS | `AudioServerPlugIn` | `coreaudiod` 内のユーザー空間プラグイン（`.driver` バンドル内の `cdylib`） | 単一プラグイン内部のオブジェクトモデルで複数デバイスを公開する |
| Linux | `PipeWire`（`pipewire-rs`） | ユーザー空間クライアントノード | アプリケーションから直接 `Audio/Sink` と `Audio/Source` を増減できる |
| Windows | WDK ドライバと共有メモリ | カーネル空間ドライバとユーザー空間アプリ | カーネルドライバの実装と署名が必要でありユーザー空間単独では追加できない |

macOS の `AudioServerPlugIn` では、`AudioServerPlugInDriverInterface` を実装した `.driver` バンドルを `/Library/Audio/Plug-Ins/HAL/` へ配置する。
このプラグインは `voxid` 本体とは別プロセスである `coreaudiod` 上で動作するため、音声データと制御状態の受け渡しには共有メモリとロックフリーリングバッファによるプロセス間通信（IPC）が適している。
なお、プラグインの配置と `coreaudiod` の再起動には管理者権限が必要になる。

一方で Linux の `PipeWire` では、`pipewire-rs` を用いてユーザー空間から仮想ノードを動的に作成および破棄できる。
`media.class` に `Audio/Sink` または `Audio/Source` を指定することで、アプリケーションのプロセス内から直接デバイスを増減できる。

なお、macOS の `DoIOOperation` コールバックと `voxid` 本体間の共有メモリにおける実測遅延、および 20 個以上のデバイスを同時稼働させた実機での CPU 負荷は現時点で未確認である。
これらはプロトタイプ実装および統合検証の段階で実測する。

## 実装すること

プラットフォーム固有の差異を吸収し、リアルタイム性を保証するために次の要素を実装する。

1. コアライブラリ内にプラットフォーム共通の抽象化層（`AudioBackend` トレイトおよび共通データ型）を実装する。
2. すべての仮想音声デバイスの音声フォーマットを、サンプリングレート 48,000 Hz（48 kHz）、チャンネル数 2（ステレオ）、サンプル型 `f32` に統一する。
3. 最低でも入力 10 個以上かつ出力 10 個以上を同時に扱えるよう、事前確保された固定容量スロット（既定の上限は入力 32 個、出力 32 個）によるデバイス管理と動的追加、削除、および有効無効切り替えのライフサイクルを実装する。
4. macOS バックエンドとして、`AudioServerPlugIn` を実装する `.driver` 用 `cdylib` クレートと、`voxid` 本体と共有メモリ上のロックフリーリングバッファ（`ringbuf` 等）で音声フレームを交換する IPC 層を実装する。
5. Linux バックエンドとして、`pipewire-rs` を用いて仮想シンクおよび仮想ソースノードを動的に登録、状態変更、および破棄する `PipeWireBackend` を実装する。
6. Wasm および WASI バックエンドとして、利用者がブラウザ上で動作を試して判断できる `WebAudioBackend`（`wasm32-unknown-unknown`、WebAudio と AudioWorklet 経由のマイク入力およびサンプル音声再生）と、WASI および自動テスト向けの `MemoryAudioBackend`（`wasm32-wasip2` 対応）を実装する。
7. リアルタイムオーディオコールバック（`DoIOOperation`、PipeWire プロセスコールバック、AudioWorklet コールバック、および内部音声処理スレッド）において、ヒープメモリの確保、解放、ミューテックスロック、およびブロッキング I/O を排除したロックフリー処理経路を実装する。

## 実装しないこと

初期段階のスコープを明確にするため、次の項目は本 ADR では実装しない。

- Windows 向けの WDK カーネルドライバおよび署名基盤は実装しない。
- 48 kHz 以外のサンプリングレート変換（リサンプリング）や、モノラルおよび 3 チャンネル以上のマルチチャンネル仮想デバイス公開は実装しない。
- 声変換 DSP アルゴリズム、ミキサーのルーティング仕様、および CLI サブコマンドの呼び出し構文は別の ADR で扱う。

## 型とデータ構造

制御プレーンとリアルタイムデータプレーンの責務を分離するため、バックエンド抽象化層と共有メモリ構造を以下の型で定義する。

```rust
use core::sync::atomic::{AtomicBool, AtomicU64};

/// 仮想音声デバイスを一意に識別する安定 ID。
/// リアルタイムスレッドでアロケーションなしに比較できるよう Copy とする。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeviceId(pub u32);

/// デバイスの入出力方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceDirection {
    /// アプリケーションへ音声を取り込む入力デバイス。
    Input,
    /// OBS Studio 等へ音声を供給する仮想出力デバイス。
    Output,
}

/// 仮想音声デバイスのライフサイクル状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceLifecycleState {
    /// 登録済みだが音声入出力パスから切り離された無効状態。
    Disabled,
    /// 音声入出力を実行している有効状態。
    Enabled,
    /// 対向プロセス切断やバックエンド異常により無音縮退した状態。
    Faulted,
}

/// 仮想音声デバイスが扱う固定音声フォーマット。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    /// サンプリングレート（本 ADR では 48_000 のみ許可）。
    pub sample_rate_hz: u32,
    /// チャンネル数（本 ADR ではステレオ 2 のみ許可）。
    pub channels: u16,
    /// 1 回のコールバックで処理するフレーム数。
    pub frames_per_buffer: usize,
}

/// 仮想音声デバイスの登録仕様（非リアルタイム制御スレッドで使用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualDeviceSpec {
    pub id: DeviceId,
    pub name: String,
    pub direction: DeviceDirection,
    pub format: AudioFormat,
    pub enabled: bool,
}

/// バックエンドの容量上限と対応状況を表すメタデータ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub max_inputs: usize,
    pub max_outputs: usize,
    pub supports_dynamic_hotplug: bool,
}

/// デバイス制御操作で発生しうるエラー。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioBackendError {
    DuplicateDeviceId(DeviceId),
    CapacityExceeded(DeviceDirection),
    DeviceNotFound(DeviceId),
    UnsupportedFormat(AudioFormat),
    BackendUnavailable(String),
    PermissionDenied(String),
    IpcError(String),
}

/// プラットフォーム固有の仮想音声デバイス制御を抽象化するトレイト。
/// メソッドは非リアルタイムの制御スレッドから呼び出す。
pub trait AudioBackend: Send {
    fn capabilities(&self) -> BackendCapabilities;
    fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError>;
    fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError>;
    fn set_device_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<(), AudioBackendError>;
    fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError>;
    fn list_devices(&self) -> Vec<VirtualDeviceSpec>;
}
```

リアルタイムデータプレーンでは、macOS の共有メモリ IPC および内部スレッド間受け渡しに次の固定長ロックフリー構造を用いる。
共有メモリ領域はデバイスの最大スロット数（入力 32 個、出力 32 個）分を起動時に一括確保し、コールバック中の動的確保を排除する。

```rust
/// 共有メモリ上に配置するスロット単位のロックフリーリングバッファヘッダ。
#[repr(C)]
pub struct SharedRingHeader {
    pub magic: u32,
    pub version: u32,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub reserved: u16,
    /// デバイスが有効でありデータ送受信中かを示すフラグ。
    pub active: AtomicBool,
    /// 対向プロセスが生存しているかを示すハートビートフラグ。
    pub peer_alive: AtomicBool,
    /// 書き込み済み累計フレーム数（単調非減少）。
    pub write_pos: AtomicU64,
    /// 読み込み済み累計フレーム数（単調非減少）。
    pub read_pos: AtomicU64,
    /// オーバーランおよびアンダーランの発生回数。
    pub xrun_count: AtomicU64,
}

/// リアルタイムオーディオスレッドへ渡されるデバイス単位の参照ビュー。
/// ヒープ確保やミューテックスを含まず、事前確保されたスライスのみを扱う。
pub struct RealtimeAudioSlice<'a> {
    pub id: DeviceId,
    pub direction: DeviceDirection,
    pub enabled: bool,
    /// インターリーブされたステレオ f32 サンプルバッファ（長さは frames_per_buffer * 2）。
    pub samples: &'a mut [f32],
}
```

## 不変条件

仮想音声デバイスバックエンドが常に満たすべき性質を以下に定める。

- `I1`: すべての仮想音声デバイスはサンプリングレート 48,000 Hz かつチャンネル数 2 のフォーマットのみを受け入れ、それ以外のフォーマット指定は登録時に拒否される。
- `I2`: バックエンドが同時に保持する登録済みデバイス数は、入力 10 個以上かつ出力 10 個以上の同時運用を保証しつつ、事前確保された上限容量（既定は入力 32 個、出力 32 個）を超えない。
- `I3`: 既に登録されている `DeviceId` と同じ識別子でデバイスを追加することはできず、重複時は既存デバイスを変更せずにエラーを返す。
- `I4`: 無効化されたデバイス（`DeviceLifecycleState::Disabled`）は登録一覧に保持されたまま音声入出力から切り離され、出力バッファへは無音（`0.0_f32`）のみを書き込む。
- `I5`: 削除されたデバイスは以降の一覧に含まれず、そのデバイスが占有していた固定容量スロットは後続の追加操作で再利用可能になる。
- `I6`: リアルタイムオーディオコールバックの実行中は、ヒープメモリの確保、解放、およびブロッキングロックの取得を一切行わない。
- `I7`: 共有メモリリングバッファの読み書き位置（`read_pos` および `write_pos`）は単調非減少の `u64` フレームカウンタとして更新され、容量超過またはデータ不足時はメモリ破壊やパニックを起こさずに `xrun_count` を増加させて無音補完または古いフレームの破棄を行う。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| サンプルレート `44_100` Hz またはチャンネル数 `1` のデバイス追加 | `UnsupportedFormat` を返し、デバイスを登録しない | I1 |
| 空の状態から入力 10 個と出力 10 個のデバイスを順に追加 | すべて成功し、合計 20 個のデバイスが登録一覧に現れる | I2 |
| 上限容量（入力 32 個、出力 32 個）ちょうどまで追加 | 32 個目までは成功し、33 個目の追加は `CapacityExceeded` を返す | I2 |
| 既存の `DeviceId` と同一の ID でデバイスを追加 | `DuplicateDeviceId` を返し、既存デバイスの状態を変更しない | I3 |
| 有効なデバイスを無効化してから音声ブロックを処理 | 一覧には `Disabled` として残り、出力サンプルはすべて `0.0_f32` になる | I4 |
| 存在しない `DeviceId` に対する削除または有効無効切り替え | `DeviceNotFound` を返し、他デバイスに影響を与えない | I3, I5 |
| デバイスを 1 つ削除した直後に別デバイスまたは同一 ID で追加 | 解放されたスロットを再利用して登録に成功する | I5 |
| リアルタイムコールバック内で 1 ブロック（128 フレーム）を処理 | 計測上のヒープ確保回数および解放回数が 0 回になる | I6 |
| リングバッファ容量ちょうど（N フレーム）の書込と N+1 フレーム目の書込 | N フレーム目までは欠損なく読み出せ、N+1 フレーム目は `xrun_count` を 1 増やして安全に処理する | I7 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: コアライブラリのバックエンド層において、入力 10 個以上かつ出力 10 個以上のステレオ 48 kHz 仮想デバイスを同時に登録し、動的な追加、削除、および有効無効切り替えを実行できること。
- `A2`: リアルタイムオーディオコールバックのテストにおいて、音声フレーム処理中にヒープアロケーションとブロッキングロックが発生しないことを自動検証できること。
- `A3`: macOS 環境で `.driver` バンドルを `/Library/Audio/Plug-Ins/HAL/` に配置した状態で、`voxid` が作成した仮想出力デバイスをシステム設定および OBS Studio の音声入力ソースとして認識し、ステレオ 48 kHz で音声を受信できること。
- `A4`: Linux の PipeWire 環境で `PipeWireBackend` を起動した状態で、`voxid` が作成した仮想シンクおよび仮想ソースが PipeWire ノードとして現れ、実行中の追加、削除、および無効化が反映されること。
- `A5`: 共有メモリ IPC または PipeWire の対向側が停止した際に、稼働側がパニックやデッドロックを起こさず `DeviceLifecycleState::Faulted` へ遷移して無音出力へ縮退すること。

## テスト設計

不変条件 `I1` から `I7` および受けいれ条件 `A1`、`A2`、`A5` は、CI で常時実行可能なインメモリモックバックエンドおよび共有メモリリングバッファの単体テストとして実装する。
各テスト関数には規則に従い以下の名前を付ける。

- `adr0002_i1_rejects_non_48khz_or_non_stereo_format`: 44.1 kHz やモノラルなどの不正フォーマットが `UnsupportedFormat` で拒否されることを検証する。
- `adr0002_i2_a1_supports_10_plus_inputs_and_outputs_within_capacity`: 入力 10 個以上と出力 10 個以上を同時登録でき、上限 32 個を超えると `CapacityExceeded` になることを検証する。
- `adr0002_i3_rejects_duplicate_device_id`: 同一 `DeviceId` の重複追加が `DuplicateDeviceId` を返し既存状態を変えないことを検証する。
- `adr0002_i4_disabled_device_outputs_silence_and_keeps_registration`: 無効化時に登録状態を維持したまま出力バッファがすべて `0.0_f32` になることを検証する。
- `adr0002_i5_removed_device_frees_slot_for_reuse`: 上限まで登録した状態から 1 デバイスを削除し、直後に新規デバイスを追加できることを検証する。
- `adr0002_i6_a2_realtime_callback_performs_zero_heap_allocations`: カスタムアロケータでスレッド単位の確保回数を計測し、コールバック処理中のヒープ確保および解放が 0 回であることを検証する。
- `adr0002_i7_ringbuf_handles_exact_capacity_and_overflow_safely`: リングバッファの境界容量での読み書きと、容量超過時の `xrun_count` 更新および無音補完を検証する。
- `adr0002_a5_peer_disconnect_degrades_safely_to_faulted_silence`: `peer_alive` を偽に設定した状態でコールバックを呼び出し、デッドロックせず無音出力かつ `Faulted` 状態へ縮退することを検証する。

プラットフォーム実機に依存する受けいれ条件 `A3` および `A4` は、以下の手順で検証する。

1. `A3`（macOS 実機確認）: `.driver` バンドルをビルドして `/Library/Audio/Plug-Ins/HAL/` へ配置し、`coreaudiod` を再起動した後、`voxid` から仮想入力 10 個と仮想出力 10 個を生成し、OBS Studio 上でステレオ 48 kHz の音声入力およびフォーリー収録用入力として認識かつ録音できることを確かめる。
2. `A4`（Linux 実機確認）: PipeWire が稼働する Linux 環境で統合テストを実行し、`pw-cli ls Node` コマンドの出力に作成した仮想シンクおよび仮想ソースが現れ、無効化と削除に応じてノード状態が更新されることを確かめる。

## トレードオフ

macOS で `AudioServerPlugIn` と共有メモリ IPC を採用する構成は、`.driver` バンドルの配置と `coreaudiod` 再起動に管理者権限が必要になるという運用上の制約を伴う。
しかし、Apple が提供するユーザー空間公式インタフェースを使うことで、カーネル拡張（kext）の廃止方針に準拠しつつ単一ドライバから複数デバイスを安定して公開できる利点がある。

また、音声フォーマットを 48 kHz ステレオに固定し、最大スロット数を 32 入力かつ 32 出力の事前確保制とする設計は、任意フォーマットや無制限のデバイス作成を制限する。
その代わり、リアルタイムオーディオスレッドにおけるゼロアロケーションとロックフリー性を単純かつ確実に保証でき、音声途切れやデッドロックの危険性を抑えられる。

Windows 向け WDK ドライバを本 ADR のスコープから外したことで初期の対応 OS は macOS と Linux に限られるが、両プラットフォームにおける実用的な低遅延動作と動的デバイス管理を先行して確立できる。

## 参考文献

- [voxid 技術調査レポート](../research/2026-12-16-technical-research.md)
- Apple Inc., Audio Server Plug-In (`AudioServerPlugIn.h`), Apple Developer Documentation, https://developer.apple.com/documentation/coreaudio
- PipeWire Project, PipeWire Documentation and `pipewire-rs`, freedesktop.org, https://docs.pipewire.org/
