# ADR 0166: バイナリ IPC フレーミングと差分ライブコミットの導入

Status: superseded {"changes":[{"part":"実装すること / 4（RevisionMismatch の後のやり直しを 1 回とする決定）","by":["docs/adr/0278-apply-device-changes-off-ui-thread.md"],"kind":"replace","note":"裏で送る確定に限り、3 回までとする。"}],"depends":["docs/adr/0158-declarative-state-reconciler-architecture.md","docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md"]}

## 文脈

voxid の `RuntimeMode::AttachedClient` では、GUI でのフェーダー操作やノブ操作のたびに、`VoxidConfig` 全体の NDJSON シリアライズと Unix ドメインソケット接続の張り直しが発生している。
この構造では、本来であれば [ADR 0158](0158-declarative-state-reconciler-architecture.md) の `EngineReconciler::diff` が数バイトの差分コマンド列に絞り込んでいる変更でも、設定ツリー全体を往復させており、高頻度の連続ドラッグ操作で不要な CPU 負荷、ヒープ確保、およびシステムコール回数が増える。

加えて、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) が常駐デーモンを音声処理の主所有者として位置づけるため、`AttachedClient` は通常のデスクトップ利用における主経路になる。
したがって、常駐デーモンと GUI の間で発生するホットな IPC 経路から、差分破棄、`serde_json` 変換、および要求ごとのソケット再接続を取り除く必要がある。

本 ADR は、外部シリアライズクレートを追加しない二層の高速化として、差分のみのライブコミットと、固定長ヘッダ付きバイナリフレーミングおよび永続 IPC 接続の導入を定める。
一方で、`config.toml`、`profiles/*.toml`、`snapshots/*.toml` の永続化、`LocalBridgeServer` の外部 HTTP/WebSocket JSON API、および CLI の `--json` 出力は現行の `serde`/`toml`/`serde_json` を維持し、変更の影響を `engine.sock` のホット経路に限定する。

## 調査した事項

`.worktrees/poc`（`d57d80b9689b6e7f444848ff24e2124520c9b905`）の実装および `.worktrees/adr-proposals`（`9204998dc24c839e2dcad891834f2b568eac551c`）の関連 ADR を調査し、以下の事実を確認した。

- **NDJSON と 1 要求 1 接続の `engine.sock` 実装**:
  `crates/voxid/src/engine/ipc.rs` の `IpcServer`（12 行目）は、`handle_connection`（70〜100 行目）で 1 接続につき 1 要求だけを読み、86 行目で `serde_json::from_str::<IpcRequest>`、94 行目で `serde_json::to_string(&response)` を呼んで即座に接続を閉じる。
  同ファイルの `send_ipc_request`（115〜150 行目）は、119 行目で呼び出しごとに `UnixStream::connect(socket_path)` を実行し、134 行目で `serde_json::to_string`、148 行目で `serde_json::from_str::<IpcResponse>` を呼ぶ。
- **`AttachedClient` における `ReconcilePlan` の破棄と全設定の往復**:
  `crates/voxid-gui/src/bridge.rs` の `GuiEngineBridge::commit`（2226〜2307 行目）は、2227 行目で `EngineReconciler::diff(&self.config, &desired)?` を計算し、`NoOp`（2229〜2236 行目）およびインプロセス実行（2263〜2274 行目）ではその計画を利用する。
  しかし、`RuntimeMode::AttachedClient` の分岐（2277〜2302 行目）では計算済みの `plan` を破棄し、2278〜2283 行目で `IpcRequest::CommitConfig { config: Box::new(norm.clone()) }` として `VoxidConfig` 全体を送り、2284〜2288 行目で `IpcResponse::Config(committed)` として全設定を受け取る。
  サーバ側でも、`crates/voxid-cli/src/engine_cmd.rs` の `handle_ipc_request`（660〜674 行目）は `commit_config_on_runtime` の戻り値 `_plan` を捨てて `IpcResponse::Config(runtime.config().clone())` を返し、`crates/voxid-gui/src/bridge.rs` の `handle_embedded_ipc`（1767〜1773 行目）も同様に `IpcResponse::Config(self.config.clone())` を返す。
- **`ReconcilePlan::LiveCommands` が生成するコマンド種別**:
  `crates/voxid/src/engine/reconciler.rs` の `ReconcilePlan`（20〜35 行目）は、`NoOp`、`LiveCommands { commands, output_driver_toggles, input_driver_toggles }`、および `Structural { requires_stream_rebuild, output_driver_toggles, input_driver_toggles }` の 3 バリアントを持つ。
  `EngineReconciler::diff` が発行する `EngineCommand` は、ゲイン、パン、ミュート、ソロ、位相、ディレイ、バイパス、有効化、チャネルモード、センド、グループ操作、EQ（`SetInputEq`、`SetBusEq`、`SetMasterEq`）、ハウリング保護モード、`SetDuckingRuleEnabled`、`SetDuckingRule`、グラフノード操作（`SetGraphNodeEnabled`、`SetGraphNodeBypass`、`SetGraphNodeGainPan`、`SetGraphNodeDelayMs`、`SetGraphNodeParam`）、ノードグループ操作、および `BgmSetFade` の 32 バリアントである。
  このうち `SetDuckingRule` は `crates/voxid/src/engine/mod.rs`（245 行目）で `#[serde(skip)]` が付与されており、`CompiledDuckingRule`（`crates/voxid/src/engine/compiled_graph.rs` 809〜825 行目）がサンプルレート依存の事前計算係数と平滑化状態（`SmoothedParam`）を保持しているため、残る 31 バリアントをバイナリ符号化の対象とする。
- **リアルタイム音声スレッドと設定永続化および外部 JSON の境界**:
  `crates/voxid/src/engine/graph.rs`（`process_block` は 802 行目）および `crates/voxid/src/mixer/engine.rs` には `serde`、`serde_json`、`toml::` の出現が 0 件である。
  `crates/voxid/src/engine/compiled_graph.rs` での `serde` および `toml::Value` の参照は、制御側の型に対する `derive`（120 行目 `GraphNodeParamKey`、386 行目 `ParametricEqSnapshot`）とグラフコンパイル時のパラメータ読取（733 行目 `from_params`、2314 行目 `param_f32`、2427 行目）に限られる。
  `crates/voxid-gui/src/bridge.rs` の `SAVE_DEBOUNCE`（83 行目）は `Duration::from_secs(5)` であり、`flush_debounced_save`（1911〜1925 行目）が単一パラメータ変更の `config.toml` 保存を 5 秒間隔でまとめる。
  `crates/voxid/src/fs.rs`（4 行目、144〜151 行目、188 行目、272 行目）および `crates/voxid/src/config.rs`（1345 行目、1361 行目）は、`snapshots/<id>.toml` と `profiles/<id>.toml` を TOML で読み書きする。
  `crates/voxid/src/engine/local_bridge.rs`（1〜4 行目、563 行目、602 行目、645 行目、652 行目）は Stream Deck や外部ツール向けの `127.0.0.1` HTTP/WebSocket ブリッジであり、入出力に `serde_json` を必要とする。
- **依存クレート構成と関連型**:
  `crates/voxid/Cargo.toml`（14 行目）は `ipc = ["fs", "dep:serde_json"]` を定義しており、`serde_json` は既にオプション依存である。
  `crates/voxid/src/mixer/types.rs` の `InputId`（22 行目）、`GroupId`（27 行目）、`BusId`（32 行目）は `u32` ラッパーであり、`SoloMode`（37 行目）と `SendTap`（49 行目）はそれぞれ 3 バリアントと 2 バリアントである。
  `crates/voxid/src/engine/compiled_graph.rs` の `GraphNodeParamKey`（121〜150 行目）は 28 バリアント、`MAX_DUCKING_RULES`（798 行目）は `64`、`crates/voxid/src/config.rs` の `MAX_EQ_BANDS`（236 行目）は `8` である。
  `crates/voxid/src/ui_state/mod.rs` の `AudioEngineStatus`（333〜356 行目）と `DeviceLatencyMetrics`（299〜308 行目）は固定長の数値および列挙型と、通常 `None` の `recording_output_path: Option<String>` から構成される。
- **提案中 [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) との整合**:
  [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) は `IPC_PROTOCOL_VERSION: u32`、`PeerCredentials` 検査、`IpcRequest::Hello` / `IpcResponse::Hello`、および `config_revision: u64` を提案しており、本 ADR はこれらの認証とリビジョン番号を前提として共有する。

## 実装すること

本 ADR では、`engine.sock` のホット経路に対して、以下の 5 つの変更を行う。

### 1. 差分のみのライブコミットと `Ack` 応答

`GuiEngineBridge::commit` は、`EngineReconciler::diff(&self.config, &desired)` が `ReconcilePlan::LiveCommands` を返した場合、その `plan` を破棄せず `AttachedClient` 経路へそのまま渡す。
含まれる全コマンドがバイナリ符号化に対応していれば、クライアントは `VoxidConfig` 全体ではなく、ライブコマンド列、入力および出力ドライバトグル列、そしてクライアントが最後に同期した `expected_revision: u64` のみを収めた `LiveCommit` フレームを送信する。

デーモンは `expected_revision` と自身の `config_revision` を照合し、一致した場合にのみドライバトグルとコマンド列を `AudioEngineRuntime` へ適用する。
適用に成功すると、デーモンは `config_revision` を 1 加算し、自身の `runtime.config()` を同じ差分内容へ更新した上で、`VoxidConfig` 全体ではなく固定長の `Ack { config_revision }` フレームのみを返す。

ただし、`commands`、`input_driver_toggles`、および `output_driver_toggles` がすべて空の `LiveCommit` を受信した場合、デーモンは状態変更と `config_revision` の加算を行わず、現在の `config_revision` を入れた `Ack` を返す。
これにより、同一リビジョンに対する空更新や再送がべき等になる。

### 2. 固定長ヘッダ付きバイナリフレーミング（外部クレート不使用）

`engine.sock` 上のすべての送受信は、外部シリアライズクレートを追加せず、`std` のリトルエンディアン変換（`to_le_bytes` / `from_le_bytes`）だけで実装する 12 バイトの固定長ヘッダ付きバイナリフレームに統一する。
ヘッダは `[magic: 4B][version: u16][kind: u16][payload_len: u32]` とし、`magic` は ASCII バイト列 `b"VXIP"`、`version` は初期値 `1` とする。

ホット経路で頻出するメッセージ（`LiveCommit`、`Ack`、`RevisionMismatch`、`Status`、`Hello`、および単発の `SetInputGainDb` 等を含むライブコマンド群）は、コンパクトなリトルエンディアンバイナリペイロードで符号化および復号する。
この経路では `serde_json` を一切呼び出さない。

一方で、頻度が高くない管理系および全設定転送のメッセージ（`CommitConfigFull`、`GetConfig`、`CatalogList`、`ProfilerReport`、`ProfilerTrace`、汎用エラー文字列など）は、同じ 12 バイトヘッダの内側に UTF-8 の JSON ペイロードを収める `kind` を用意して既存の `serde_json` を再利用する。
この割り切りにより、`VoxidConfig` の全フィールドに対して手書きバイナリシリアライザを二重管理する負担を避けつつ、スライダードラッグ等のホット経路から JSON 解析を完全に排除する。

### 3. 永続 IPC 接続と自動再接続

`IpcClient` は、呼び出しごとに `UnixStream::connect` を実行する現在の実装（`IpcClient::send` と `send_ipc_request`）から、接続ハンドル（Unix では `UnixStream`、Windows 導入時は名前付きパイプ）を保持する永続クライアントへ拡張する。
`IpcServer` 側も、1 リクエストごとに切断せず、非ブロッキングの複数クライアント接続管理（1 接続あたり 1 フレーム単位の読み書き、上限接続数および読み書きタイムアウト付き）に対応する。

ピア認証（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)）と `Hello` バージョン折衝は、接続確立時に 1 回だけ実行し、後続の `LiveCommit` ごとには繰り返さない。
既存の単発ヘルパー `send_ipc_request` は、CLI の単発コマンドや既存テストの互換性のために内部でバイナリフレーミングを利用しつつ残す。

送信または受信で EOF、`BrokenPipe`、`ConnectionReset`、またはタイムアウトを検知した場合、クライアントは切断済みのストリームを破棄して新規接続を張り直し、ピア検証と `Hello` を再実行した上で、要求を 1 回だけ再送する。
再接続自体が失敗した場合や、再送でも失敗した場合は無限リトライせず、`EngineError::NotRunning` または `EngineError::Ipc` を呼び出し元へ返す。

`LiveCommit` が `expected_revision` を運ぶため、デーモン側で適用直後に `Ack` が失われて再送が走った場合でも、2 回目の要求は `RevisionMismatch { current_revision }` として拒否され、二重適用は起きない。

### 4. 構造変更、`SetDuckingRule`、およびリビジョン不一致時のフォールバック

以下のいずれかに該当する場合、`AttachedClient` は `LiveCommit` を使わず、`CommitConfigFull` フレーム（`VoxidConfig` 全体）を送信して全状態を再同期する。

- `EngineReconciler::diff` が `ReconcilePlan::Structural` を返したとき。
- `ReconcilePlan::LiveCommands` にバイナリ符号化非対応のコマンド（v1 では事前計算係数を含む `EngineCommand::SetDuckingRule`、または将来の未割り当てバリアント）が含まれているとき。
- `LiveCommitReq` の応答として `RevisionMismatchResp { current_revision }` を受信したとき（たとえば別クライアントや `config.toml` ホットリロードが先に状態を変更した場合）。

`RevisionMismatchResp` を受信した場合、クライアントは再送の直前に `GetConfigReq` で最新設定を取得して `self.config` とローカルの `config_revision` を更新した上で、`EngineReconciler::diff` を 1 回だけやり直す。
再計算の結果が構造変更であれば `CommitConfigFullReq` へ切り替え、再度 `RevisionMismatchResp` となった場合は無限ループさせず呼び出し元へエラーを返す。

### 5. `config_revision` 連携と既存 CLI およびテストからの段階的移行

[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) が導入する `config_revision: u64` は、デーモンの `AudioEngineRuntime` が単一の値として管理する。
`LiveCommit` 適用、`CommitConfigFullReq` 適用、および `config.toml` ホットリロードのたびに `config_revision` を 1 加算し、`Hello`、`AckResp`、`StatusResp`、`ConfigResp` のすべてに最新の値を載せる。

`voxid-cli` の既存 `IpcRequest` 呼び出し（`engine_cmd.rs`、`perf_cmd.rs`、`main.rs`）と `voxid-gui` の既存非ホット呼び出し（`CatalogList`、`StartRecording` 等）は、そのまま `LegacyJson` 相当の `kind` 値で同じ 12 バイトバイナリヘッダ上に乗せて移行できる。
また、既存の `voxid-gui/src/bridge.rs` の単発コマンド送信箇所（`TriggerOneShot`、`StopFileSource`、`SetLoopPlaying`、`SendCommand` など）も、同じ永続 `IpcClient` 経由に集約する。

## 実装しないこと

- `config.toml` の永続化形式と 5 秒デバウンス（`crates/voxid-gui/src/bridge.rs` の `SAVE_DEBOUNCE`、83 行目）の変更。
- `profiles/*.toml` および `snapshots/*.toml` の TOML 形式と `serde`/`toml` 利用の変更。
- `LocalBridgeServer`（`crates/voxid/src/engine/local_bridge.rs`）の外部向け HTTP/WebSocket JSON プロトコルのバイナリ化や変更。
- CLI の `--json` 出力（`devices discover --json`、`perf report --format json`、`help --ai` など）の変更。
- `bincode`、`rmp-serde`、`postcard`、`prost` などの外部バイナリシリアライズクレートの追加。
- リアルタイム音声スレッド（`crates/voxid/src/engine/graph.rs`、`crates/voxid/src/mixer/engine.rs`、`compiled_graph.rs` の `process_block`）での処理変更やメモリ確保の追加。
- `Voxid.driver` 用共有メモリ `/voxid-shm-v1`（`SHM_PROTOCOL_VERSION = 3`）や [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) の `TelemetryShmRing` のレイアウト変更。
- `VoxidConfig` 全フィールドの手書きバイナリシリアライザの実装（`CommitConfigFull` および `GetConfig` のフォールバック時は既存の JSON 表現を 12 バイトヘッダ内に格納する）。

## 型とデータ構造

`crates/voxid/src/engine/ipc.rs`（または新規サブモジュール `crates/voxid/src/engine/ipc_wire.rs`）に、以下の定数、フレームヘッダ、メッセージ種別、およびライブコマンド符号化定義を追加する。

### 1. フレームヘッダ（12 バイト固定、リトルエンディアン）

| オフセット | サイズ | フィールド | 型 | 値と制約 |
| --- | --- | --- | --- | --- |
| `0` | `4` | `magic` | `[u8; 4]` | 固定値 `b"VXIP"` |
| `4` | `2` | `version` | `u16` | 初期値 `1`（一致しない場合は拒否） |
| `6` | `2` | `kind` | `u16` | `IpcFrameKind` の数値タグ |
| `8` | `4` | `payload_len` | `u32` | ペイロード長（`<= MAX_IPC_PAYLOAD_BYTES`） |

### 2. Rust 定数と型定義

```rust
pub const IPC_FRAME_MAGIC: [u8; 4] = *b"VXIP";
pub const IPC_FRAME_VERSION: u16 = 1;
pub const IPC_FRAME_HEADER_BYTES: usize = 12;

/// Upper bound on a single IPC frame payload (16 MiB for full config fallback).
pub const MAX_IPC_PAYLOAD_BYTES: u32 = 16 * 1024 * 1024;
/// Upper bound on commands in one `LiveCommit` frame.
pub const MAX_LIVE_COMMANDS: usize = 4096;
/// Upper bound on input or output driver toggles in one `LiveCommit` frame.
pub const MAX_DRIVER_TOGGLES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum IpcFrameKind {
    // Hot binary request/response frames (zero serde_json)
    HelloReq = 0x0001,
    HelloResp = 0x0002,
    StatusReq = 0x0003,
    StatusResp = 0x0004,
    LiveCommitReq = 0x0005,
    AckResp = 0x0006,
    RevisionMismatchResp = 0x0007,

    // Cold/control frames carrying UTF-8 JSON payloads inside the same 12B header
    CommitConfigFullReq = 0x0101,
    GetConfigReq = 0x0102,
    ConfigResp = 0x0103,
    LegacyJsonReq = 0x01F0,
    LegacyJsonResp = 0x01F1,
    ErrorResp = 0x01FF,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveCommitPayload {
    pub expected_revision: u64,
    pub commands: Vec<EngineCommand>,
    pub input_driver_toggles: Vec<(u32, bool)>,
    pub output_driver_toggles: Vec<(u32, bool)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AckPayload {
    pub config_revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevisionMismatchPayload {
    pub current_revision: u64,
}

/// Persistent client holding a reusable Unix domain socket (or future Windows Named Pipe).
pub struct PersistentIpcClient {
    socket_path: PathBuf,
    // stream: Option<UnixStream>,
    // negotiated_revision: u64,
}
```

### 3. `LiveCommit` ペイロード構造とバイナリコマンドタグ

`LiveCommitReq` のペイロードは、先頭 20 バイトの固定部（`expected_revision: u64`、`command_count: u32`、`input_toggle_count: u32`、`output_toggle_count: u32`）の後に、コマンド列、入力ドライバトグル列、出力ドライバトグル列が続く。
各ドライバトグルは `index: u32` と `enabled: u8`（`0` または `1`）の 5 バイトである。

各コマンドは 1 バイトの `tag: u8` で始まり、その後に固定長のリトルエンディアンフィールドが続く。
真偽値は `0` または `1` のみを有効とし、列挙型は明示的な `match` で変換して未知の値を復号エラーにする。

| タグ | `EngineCommand` バリアント | ペイロードフィールド（`tag` 除く） | サイズ（`tag` 込み） |
| --- | --- | --- | --- |
| `0x01` | `SetHowlingProtectionMode(mode)` | `mode: u8` | 2 B |
| `0x02` | `SetMasterEq { eq }` | `bypass: u8`, `band_count: u8` (`<= 8`), `bands[band_count]` | 3 + 15n B |
| `0x03` | `SetInputEnabled { id, enabled }` | `id: u32`, `enabled: u8` | 6 B |
| `0x04` | `SetInputGainDb { id, gain_db }` | `id: u32`, `gain_db: f32` | 9 B |
| `0x05` | `SetInputPan { id, pan }` | `id: u32`, `pan: f32` | 9 B |
| `0x06` | `SetInputMute { id, muted }` | `id: u32`, `muted: u8` | 6 B |
| `0x07` | `SetInputSolo { id, solo }` | `id: u32`, `solo: u8` | 6 B |
| `0x08` | `SetInputPhaseInvert { id, phase_invert }` | `id: u32`, `phase_invert: u8` | 6 B |
| `0x09` | `SetInputDelayMs { id, delay_ms }` | `id: u32`, `delay_ms: f32` | 9 B |
| `0x0A` | `SetInputBypass { id, bypass }` | `id: u32`, `bypass: u8` | 6 B |
| `0x0B` | `SetInputChannelMode { id, channel_mode }` | `id: u32`, `channel_mode: u8` | 6 B |
| `0x0C` | `SetInputEq { id, eq }` | `id: u32`, `bypass: u8`, `band_count: u8`, `bands[band_count]` | 7 + 15n B |
| `0x0D` | `SetBusGainDb { id, gain_db }` | `id: u32`, `gain_db: f32` | 9 B |
| `0x0E` | `SetBusMute { id, muted }` | `id: u32`, `muted: u8` | 6 B |
| `0x0F` | `SetBusMonitor { id, monitor }` | `id: u32`, `monitor: u8` | 6 B |
| `0x10` | `SetBusEq { id, eq }` | `id: u32`, `bypass: u8`, `band_count: u8`, `bands[band_count]` | 7 + 15n B |
| `0x11` | `SetGroupEnabled { id, enabled }` | `id: u32`, `enabled: u8` | 6 B |
| `0x12` | `SetGroupMute { id, muted }` | `id: u32`, `muted: u8` | 6 B |
| `0x13` | `SetGroupSolo { id, solo }` | `id: u32`, `solo: u8` | 6 B |
| `0x14` | `SetGroupMonitor { id, monitor }` | `id: u32`, `monitor: u8` | 6 B |
| `0x15` | `SetGroupGainDb { id, gain_db }` | `id: u32`, `gain_db: f32` | 9 B |
| `0x16` | `SetSend { input_id, bus_id, level_db, tap, enabled }` | `input_id: u32`, `bus_id: u32`, `level_db: f32`, `tap: u8`, `enabled: u8` | 15 B |
| `0x17` | `SetDuckingRuleEnabled { index, enabled }` | `index: u32`, `enabled: u8` | 6 B |
| `0x18` | `SetGraphNodeEnabled { node_index, enabled }` | `node_index: u32`, `enabled: u8` | 6 B |
| `0x19` | `SetGraphNodeBypass { node_index, bypass }` | `node_index: u32`, `bypass: u8` | 6 B |
| `0x1A` | `SetGraphNodeGainPan { node_index, gain_db, pan }` | `node_index: u32`, `gain_db: f32`, `pan: f32` | 13 B |
| `0x1B` | `SetGraphNodeDelayMs { node_index, delay_ms }` | `node_index: u32`, `delay_ms: f32` | 9 B |
| `0x1C` | `SetGraphNodeParam { node_index, key, value }` | `node_index: u32`, `key: u8` (`0..=27`), `value: f32` | 10 B |
| `0x1D` | `SetNodeGroupEnabled { group_index, enabled }` | `group_index: u32`, `enabled: u8` | 6 B |
| `0x1E` | `SetNodeGroupBypass { group_index, bypass }` | `group_index: u32`, `bypass: u8` | 6 B |
| `0x1F` | `BgmSetFade { fade_seconds }` | `fade_seconds: f32` | 5 B |

各 `EqBandConfig` は `enabled: u8`、`filter_type: u8`、`freq_hz: f32`、`gain_db: f32`、`q: f32`、`slope_db_oct: u8` の 15 バイトである。
単一の `SetInputGainDb` コマンドとドライバトグル 0 件の `LiveCommitReq` は、ヘッダ 12 バイト + 固定部 20 バイト + コマンド 9 バイトで合計 41 バイトである。
対応する `AckResp` はヘッダ 12 バイト + `config_revision: u64`（8 バイト）で合計 20 バイトとなり、1 往復の合計は 61 バイトである。

### 4. `StatusResp` バイナリペイロード

`StatusResp` は `running: u8`、`sample_rate_hz: u32`、`block_size_frames: u32`、`estimated_latency_ms: f32`、`DeviceLatencyMetrics` の 6 個の `u32`（24 バイト）、`clock_mode: u8`、`howling_mode: u8`、`howling_tripped: u8`、`current_attenuation_db: f32`、`recording_active: u8`、`recording_elapsed_ms: u64`、`recording_dropped_frames: u64`、`config_revision: u64`、`recording_output_path` の有無フラグ `u8`（`1` のとき `len: u32` と UTF-8 バイト列が続く）の順で符号化する。
`recording_output_path` が `None` のとき、`StatusResp` はヘッダ 12 バイト + ペイロード 70 バイトで合計 82 バイトである。

## 不変条件

- `I1`: `EngineReconciler::diff` が `ReconcilePlan::LiveCommands` を返し、かつ含まれる全コマンドがバイナリ符号化対象であるとき、`AttachedClient` は `VoxidConfig` 全体を送らず `LiveCommitReq` フレームのみを送信し、デーモンは `VoxidConfig` 全体ではなく `AckResp` フレームを返す。
- `I2`: すべてのバイナリフレームは `[magic: 4B ("VXIP")][version: u16][kind: u16][payload_len: u32]` の 12 バイトのリトルエンディアンヘッダで始まり、`magic` 不一致、未対応 `version`、未知の `kind`、`payload_len > MAX_IPC_PAYLOAD_BYTES`、`command_count > MAX_LIVE_COMMANDS`、`toggle_count > MAX_DRIVER_TOGGLES`、または途中切断（EOF）を、状態変更および上限超過のメモリ確保なしで拒否する。
- `I3`: `LiveCommitReq` の `expected_revision` がデーモン側の現在の `config_revision` と一致しないとき、デーモンはコマンド列とドライバトグル列を一切適用せず `config_revision` も変更せずに `RevisionMismatchResp { current_revision }` を返し、クライアントは再同期なしでローカルの `self.config` を更新しない。
- `I4`: バイナリ符号化対象の全 31 バリアントの `EngineCommand`、`AckPayload`、および `AudioEngineStatus`（`config_revision` を含む）は、`encode` と `decode` の往復で元の値と等価な値を復元し（`f32` は IEEE 754 ビット表現を保持し、非有限値の適用拒否はハンドラ側で行う）、このホット符号化および復号経路で `serde_json` を一切呼び出さない。
- `I5`: 永続 IPC 接続が EOF、`BrokenPipe`、`ConnectionReset`、またはタイムアウトで切断されたとき、クライアントは切断済みのストリームを破棄して新規接続を張り直し、ピア検証と `Hello` 折衝を再実行した上で、要求を最大 1 回だけ再送し、再送後も失敗した場合は無限リトライせずにエラーを返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空の `LiveCommitReq`（コマンド 0 件、トグル 0 件、`expected_revision == current_revision`） | 状態変更も `config_revision` 加算も行わず `AckResp { config_revision: current_revision }` を返す | I1, I3 |
| 単一コマンドの `LiveCommitReq`（`SetInputGainDb` 1 件、トグル 0 件） | 要求 41 バイトと応答 20 バイト（往復 61 バイト）で反映され、`config_revision` が 1 増える | I1, I4 |
| `payload_len == MAX_IPC_PAYLOAD_BYTES`（ちょうど収まる） | 復号処理へ進み、上限超過エラーにならない | I2 |
| `payload_len == MAX_IPC_PAYLOAD_BYTES + 1`（一つあふれる） | ペイロードバッファ確保前に拒否し、状態を変更しない | I2 |
| `command_count == MAX_LIVE_COMMANDS`（ちょうど収まる） | 全コマンドが復号される | I2, I4 |
| `command_count == MAX_LIVE_COMMANDS + 1`（一つあふれる） | 復号エラーで拒否し、状態を変更しない | I2 |
| `band_count == 8`（`MAX_EQ_BANDS` ちょうど）の `SetInputEq` | 復号に成功し全 8 バンドが一致する | I4 |
| `band_count == 9`（`MAX_EQ_BANDS` を一つあふれる）の `SetInputEq` | 復号エラーで拒否する | I2, I4 |
| `magic` 不一致、`version == 0`、`version == 2`、未知の `kind`、未知のコマンドタグ | 状態を変更せずエラーを返す | I2 |
| ヘッダが 29 バイトを宣言したまま 10 バイトで EOF | パニックや状態変更を起こさず復号エラーを返す | I2 |
| `expected_revision` が `current_revision - 1` または `current_revision + 1` または `u64::MAX` | 適用をスキップし `RevisionMismatchResp { current_revision }` を返す | I3 |
| `f32` 境界値（`-0.0`、`0.0`、`-60.0`、`12.0`、`f32::NAN`、`f32::INFINITY`） | コーデック往復はビット単位で一致し、非有限のゲインはハンドラの検証で拒否される | I4 |
| 1 回の EOF 切断後に `LiveCommitReq` を送信（デーモン稼働中） | 1 回再接続して `Hello` 後に完了する（適用済みだった場合は `RevisionMismatchResp` で二重適用を防ぐ） | I3, I5 |
| デーモン停止中に `LiveCommitReq` を送信 | 最大 1 回の再接続試行後に `EngineError::NotRunning` を返す | I5 |

## 受けいれ条件

- `A1`（数の条件 / バイト予算）: 単一パラメータ変更（`SetInputGainDb` 1 件、ドライバトグル 0 件）の `LiveCommitReq` と `AckResp` の往復合計バイト数が `<= 128` バイトであること（設計値は 61 バイト）。
- `A2`（数の条件 / レイテンシ予算）: 永続接続上の `LiveCommitReq`（`SetInputGainDb` 1 件、ドライバトグル 0 件）の往復レイテンシ p99 が、ローカル Unix ドメインソケット環境で `<= 1.0 ms` であること（計測ワークフローまたはベンチマーク記録で確かめる）。
- `A3`（機能条件 / 差分コミットとフォールバック）: `AttachedClient` モードにおいて、ライブ変更時に `CommitConfigFullReq` の送信が 0 回であること、`Structural` 変更および `SetDuckingRule` 変更時に `CommitConfigFullReq` へフォールバックすること、リビジョン不一致時に `RevisionMismatchResp` を受けて再同期すること、およびホット経路が `serde_json` を呼ばないこと。
- `A4`（機能条件 / 永続接続と再接続）: 同一クライアントからの連続 100 回の `SetInputGainDb` コミットでサーバ側の `accept` 回数が 1 回であること、および途中のサーバ切断（EOF）後にクライアントが自動再接続して後続要求を完了し、`expected_revision` によって二重適用が起きないこと。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0166_i<番号>_<内容>` および `adr0166_a<番号>_<内容>` とする。

- `crates/voxid/tests/adr0166_ipc_wire.rs`（新規単体テスト）:
  - `adr0166_i2_frame_header_rejects_bad_magic_version_kind_and_overflow`: 不正 `magic`、未対応 `version`、未知 `kind`、`payload_len = MAX_IPC_PAYLOAD_BYTES + 1`、`command_count = MAX_LIVE_COMMANDS + 1`、および途中 EOF の拒否を検証する。
  - `adr0166_i4_roundtrip_all_live_commands_and_status`: 全 31 バリアントの `EngineCommand`（EQ の `band_count = 0, 8` 境界、`band_count = 9` 拒否、`f32` ビット境界を含む）、`AckPayload`、および `AudioEngineStatus`（`recording_output_path` が `None` と `Some`）の往復一致を検証する。
  - `adr0166_i1_a1_single_gain_live_commit_roundtrip_bytes_under_budget`: `SetInputGainDb` 1 件とトグル 0 件の `LiveCommitReq`（41 バイト）および `AckResp`（20 バイト）の合計が 128 バイト以下（61 バイト）であることを検証する。
- `crates/voxid-gui/tests/adr0166_binary_ipc_and_diff_commit.rs`（新規結合テスト）:
  - `adr0166_i1_i3_a3_live_commit_avoids_full_config_and_handles_revision_mismatch`: `AttachedClient` でライブ変更時に `CommitConfigFullReq` が 0 回で `AckResp` のみ返ること、構造変更および `SetDuckingRule` 時に `CommitConfigFullReq` へフォールバックすること、外部更新後の `RevisionMismatchResp` で再同期して状態が壊れないことを検証する。
  - `adr0166_i5_a4_persistent_connection_reuses_socket_and_reconnects_once`: 100 回の連続ゲイン変更で `accept` 回数が 1 回であること、途中切断後に 1 回再接続して回復し二重適用が起きないこと、およびデーモン停止後に `EngineError::NotRunning` を返すことを検証する。
  - `adr0166_i1_i3_empty_live_commit_is_noop`: 空の `LiveCommitReq` が状態変更も `config_revision` 加算も起こさないことを検証する。
- ベンチマーク（`A2` の計測用）:
  - `crates/voxid/benches/` または `cargo test --release` の専用ベンチマークターゲットで、ローカル Unix ドメインソケット上の永続接続で 10,000 回の `SetInputGainDb` 往復を行い、p50、p95、p99 レイテンシを記録する（`A2` の `p99 <= 1.0 ms` の比較対象）。
  - 比較のため、変更前の 1 接続 1 NDJSON `CommitConfig` と同じ負荷で計測し、`docs/benchmarks/` に記録を残す。
  - また、`run_daemon`（`crates/voxid-cli/src/engine_cmd.rs` 275 行目）には `10 ms` のスリープループが存在するため、ベンチマークでは IPC イベント待ち（またはポーリング間隔）がレイテンシ計測に与える影響を切り分けて記録する。

## トレードオフ

- **独自固定長フレーミング vs 外部クレート（`bincode`、`postcard` 等）**:
  独自のリトルエンディアン符号化は依存追加ゼロかつ `std` のみで動作し、フレーム長とバイト予算を完全に制御できる。
  一方で、コマンド種別を追加するたびにエンコーダ、デコーダ、タグ表を手動で更新する保守負担が生じるため、未対応コマンドの自動 `CommitConfigFull` フォールバックと往復単体テスト（`adr0166_i4_roundtrip_all_live_commands_and_status`）で漏れを検知する。
- **ホット経路のみのバイナリ化 vs 全 `IpcRequest` のバイナリ化**:
  管理系要求と `CommitConfigFullReq` / `GetConfigReq` を同一ヘッダ内の JSON ペイロードに残すことで、実装量と不具合面積を大きく減らせる。
  一方で、`engine.sock` 実装から `serde_json` のオプション依存自体は外れないが、高頻度操作のレイテンシとアロケーションはほぼすべて解消される。
- **永続接続の複数クライアント対応**:
  サーバ側が接続を保持すると、ファイルディスクリプタ数と停滞クライアントの管理（上限接続数と読み書きタイムアウト）が必要になる。
  ただし、`engine.sock` はユーザー限定のローカルソケットであり、通常は `voxid-gui` と数個の CLI プロセスのみが接続するため、実装規模は小さい。
- **既存テストおよび `run_daemon` 10 ms スリープとの関係**:
  [ADR 0158](0158-declarative-state-reconciler-architecture.md) までの既存結合テストが NDJSON 前提で `IpcServer` を直接モックしている箇所（`crates/voxid-gui/tests/adr0158_declarative_commit.rs` など）は、実装時に新しい `IpcServer` / `IpcClient` API へ合わせて更新する。
  また、`A2` の `p99 <= 1.0 ms` を実デーモンで達成するには、`run_daemon` の `std::thread::sleep(Duration::from_millis(10))`（`crates/voxid-cli/src/engine_cmd.rs` 275 行目）を将来的にイベント駆動または短縮ポーリングで見直す必要がある。

## 参考文献

- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
