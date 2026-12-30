# ADR 0161: OBS WebSocket v5 連携によるシーン連動プリセット切替

Status: superseded {"changes":[{"part":"実装すること / 3. Reconciler 経由のクリックレス切替と切断時保護","by":["docs/adr/0287-apply-changes-made-during-io-recovery.md"],"kind":"supplement","note":"復旧中に断られたシーンは、最後の一つを覚え、復旧の後に適用する。"}],"depends":["docs/adr/0158-declarative-state-reconciler-architecture.md"]}

## 文脈

配信者や VTuber が voxid を OBS Studio と併用する場合、配信シーンを切り替えるたびに voxid 側でもスナップショットやボイスプロファイルを手動で切り替えなければならない。
現在の voxid は Stream Deck 向けの受信サーバー `LocalBridgeServer`（[ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md)）を備えるが、OBS Studio からのシーン変更イベントを能動的に購読してプリセットを切り替えるクライアント機能を持たない。

また、配信中のプリセット切替は [ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md)（波形非停止原則）を守り、不要なグラフ再コンパイルやクリックノイズを起こしてはならない。
さらに、OBS Studio が一時的に再起動または切断されたときに生声（dry voice）へ自動的に戻ると、配信者の意図しない地声が配信へ露出する危険がある。
そこで本 ADR では、[ADR 0158](0158-declarative-state-reconciler-architecture.md) の宣言的状態管理および `EngineReconciler` の土台の上に、安全な OBS WebSocket v5 クライアント連携を定める。

## 調査した事項

現行コードベース（`.worktrees/poc` および本提案 worktree）を調査し、以下の事実を確認した。

- **既存設定とプリセット構造**:
  `VoxidConfig`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)）は `active_snapshot: Option<String>`、`active_profile: Option<String>`、および `local_bridge: LocalBridgeConfig` を保持する。
  ミキサースナップショット（`MixerSnapshot`）は `snapshots/<id>.toml` に保存され、ボイスプロファイル（`VoiceProfileConfig`）は `profiles/<id>.toml` に保存される。
- **既存の WebSocket 実装パターン**:
  `LocalBridgeServer`（[crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs)）は外部 WebSocket クレートに依存せず、`std::net` 上の専用スレッドで動作し、上限 64 KiB のフレーム検証（`MAX_BODY_BYTES`）、純 Rust の SHA-1 および `base64_encode`、有界チャネル（`BRIDGE_CHANNEL_CAPACITY = 64`）、および制御スレッドからの非ブロッキング `poll` を採用している。
  ワークスペースの `Cargo.toml` および `crates/voxid/Cargo.toml` には `tokio`、`tungstenite`、`sha2` の依存は含まれない。
- **Reconciler とプリセット切替経路の現状**:
  `.worktrees/poc` の `crates/voxid/src/engine/reconciler.rs` および [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) に、[ADR 0158](0158-declarative-state-reconciler-architecture.md) に基づく `EngineReconciler::diff` と `commit_config_on_runtime` が導入されている。
  一方、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の既存 `switch_snapshot` は `apply_structural_config` を呼び、`switch_profile` は `GraphNodeParamKey` を個別送出する経路を残している（[ADR 0059](0059-glitch-free-voice-profile-switching.md)）。
- **パラメータスムージング**:
  [crates/voxid/src/engine/smoothing.rs](../../crates/voxid/src/engine/smoothing.rs) はサンプル単位の線形ランプ `SmoothedParam`（既定 `DEFAULT_SMOOTHING_MS = 10.0` ms）を提供しており、`compiled_graph.rs` と `voice_conversion.rs` の双方で利用されている。
- **設定モーダルと CLI 構成**:
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `SettingsTab` は現在 `Recording` と `Assets` の 2 タブで構成される（[ADR 0128](0128-settings-modal-sidebar-and-asset-directories.md)）。
  [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs) は `snapshot`、`profile`、`bus`、`record` などのサブコマンドを持つが、OBS 連携用サブコマンドはまだ存在しない。

なお、`obs` と `websocket` で `crates/` を検索したところ、既存の OBS 連携コードは見つからず、OBS への言及はロードマップ、モックアップ、および CPU 使用率表示（[ADR 0141](0141-obs-style-cpu-usage-display.md)）にとどまる。

## 実装すること

### 1. OBS WebSocket v5 クライアントとバックグラウンドワーカー

`crates/voxid/src/engine/obs_ws.rs` を追加し、OBS WebSocket v5 プロトコルに対応する専用スレッド型クライアント `ObsWebSocketClient` を実装する。
`LocalBridgeServer` と同様に `std::net::TcpStream` と専用スレッド（`voxid-obs-ws`）を用い、受信イベントを有界の非ブロッキングチャネル（容量 64）で制御スレッドへ渡すことで、UI スレッドおよびオーディオスレッドを一切ブロックしない。

接続シーケンスは OBS WebSocket v5 仕様に従う。
サーバーから `Hello`（op 0）を受信したら、`authentication` フィールドが存在する場合に限り、純 Rust の RFC 6234 SHA-256 実装と既存の `base64_encode` を用いて `secret = base64(sha256(password + salt))` および `auth = base64(sha256(secret + challenge))` を算出する。
その後、`rpcVersion: 1` および `eventSubscriptions: 4`（`Scenes` ビット `1 << 2`）を含む `Identify`（op 1）を送信し、`Identified`（op 2）受信直後に `GetCurrentProgramScene` リクエスト（op 6）を発行して初期シーンを同期する。

WebSocket フレームの読み書きと Base64 エンコードは、`local_bridge.rs` のヘルパーを内部共有モジュールへ抽出して再利用する。
クライアント送信フレームには RFC 6455 に従い 4 バイトマスクを適用し、受信フレーム長は `MAX_OBS_FRAME_BYTES`（64 KiB）で打ち切る。
接続失敗、認証失敗、切断、およびフレーム上限超過時は、`reconnect_initial_ms`（既定 500 ms）から `reconnect_max_ms`（既定 30,000 ms）までの指数バックオフにジッターを加えて自動再接続する。
OBS が起動していない間はエラーでプロセスを停止させず、`ObsConnectionState::Disconnected` として静かに再試行を継続する。

### 2. シーン連動マッピングと設定モデル

`VoxidConfig` に `[obs_websocket]` セクション（`ObsWebSocketConfig`）を追加する。
既定値は `enabled = false`、`url = "ws://127.0.0.1:4455"`、`crossfade_ms = 30.0`、`on_disconnect = "keep_current"`、`allow_insecure_remote = false`、`reconnect_initial_ms = 500`、`reconnect_max_ms = 30000`、`scene_bindings = []` とする。

パスワードの指定は `password_env`（例: `"VOXID_OBS_WS_PASSWORD"`）を推奨し、平文パスワードを `config.toml` に保存せずに済むようにする。
`password` フィールドは任意のフォールバックまたは認証参照（例: OS キーチェーン参照 `keychain:<service>/<account>`）として残すが、指定順序は `password_env` の値、キーチェーン参照、インライン `password` の順で解決する。
いずれの値もログ、`Debug` 出力、GUI、および CLI 出力では必ずマスクする。

各 `ObsSceneBinding` は `scene_name: String` を `snapshot_id: Option<String>` および `profile_id: Option<String>` の組へ対応づける。
一つのバインディングでは `snapshot_id` と `profile_id` の少なくとも一方を必須とし、`scene_name` の重複を検証エラーとして拒否する。

### 3. Reconciler 経由のクリックレス切替と切断時保護

制御スレッド（`GuiEngineBridge` および `voxid run` ループ）は、`LocalBridgeServer::poll` と同様に `ObsWebSocketClient::poll` を定期実行する。
初期 `GetCurrentProgramScene` 応答（op 7）または `CurrentProgramSceneChanged` イベント（op 5）を受け取ると、`scene_bindings` から一致するエントリを引く。
一致しないシーン名の場合は現在状態を変更せず、警告ログのみに留めてエラーにはしない。

一致したエントリがある場合は、現在の `VoxidConfig` を複製して対象 `MixerSnapshot` と `VoiceProfileConfig` を反映した `desired` を構築し、[ADR 0158](0158-declarative-state-reconciler-architecture.md) の `EngineReconciler::diff` および `commit_config_on_runtime` 経路で適用する。
その際、`active_snapshot` や `active_profile` のメタデータ更新のみでデバイス数とグラフトポロジが変わらないときは、`SwapCompiledGraph` を発行せずに `ReconcilePlan::LiveCommands` を選択する。
また、現行の `commit_config_on_runtime`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)）および `EngineReconciler::diff` を拡張し、`crossfade_ms`（既定 `30.0` ms、許容範囲 `0.0..=500.0` ms）をライブコマンドのランプ長として `SmoothedParam::set_target` へ渡すことで、シーン切替時のクリックノイズを抑止する。

OBS との接続が切断されたときの既定動作は `ObsDisconnectPolicy::KeepCurrent` とし、直前の `active_snapshot` および `active_profile` を維持する。
一時的な OBS 再起動や切断によって生声が配信へ露出する事故を防ぐため、別スナップショットへ戻す `ObsDisconnectPolicy::FallbackSnapshot` は明示的なオプトインとし、`fallback_snapshot` が非空の有効な ID である場合だけ許可する。

### 4. セキュリティ要件

URL 検証では `ws://` と `wss://` スキームのみを受け入れる。
ループバックホスト（`127.0.0.1`、`::1`、`localhost`）以外への平文 `ws://` 接続は、`allow_insecure_remote = true` が明示されない限り設定検証エラーとして拒否する。
`wss://` のリモート接続は警告バナーを表示した上で設定可能とするが、本 ADR の初期実装範囲では TLS クレートを導入せず、非ループバック `wss://` が選択された場合は未対応ターゲットエラーとして安全に失敗させる（トレードオフ節を参照）。

`ObsWebSocketConfig` の `Debug` 実装は `password` を常に `Some("[REDACTED]")` に置き換える。
`password_env` が設定されている場合、UI と CLI は環境変数名と「設定済みか未設定か」だけを表示し、値自体は一切表示しない。

### 5. GUI と CLI

GUI の設定モーダル（`SettingsTab`）に `Obs` タブを追加し、`Recording` および `Assets` と並列に配置する。
`Obs` タブには接続状態インジケータ（`Disabled`、`Disconnected`、`Connecting`、`AuthFailed`、`Connected`）、有効化トグル、URL 入力欄、非ループバック警告表示、`password_env` 入力欄、マスク済みパスワード入力欄、`crossfade_ms` 入力欄、`on_disconnect` ポリシー選択（既定 `KeepCurrent` とオプトイン `FallbackSnapshot`）、および `scene_bindings` の追加削除エディタを配置する。

CLI には `voxid obs` サブコマンドを追加し、設定確認、設定更新、およびシーンバインディング管理を提供する。
`voxid obs status` は接続設定、認証方式、`password_env` の設定有無、マスク済みパスワード有無、切断時ポリシー、および登録済みバインディング件数を出力する。

## 実装しないこと

- OBS Studio 側へのシーン変更、ソース表示切替、配信開始または停止といった制御リクエストの送信（本 ADR はシーン状態の購読と voxid 側のプリセット切替に限定する）。
- オーディオスレッド上でのネットワーク I/O、JSON 解析、暗号ハッシュ計算、ヒープメモリ確保、またはロック取得。
- 外部非同期ランタイム（`tokio`）や重量 WebSocket クレートの新規導入。
- `voxid` 本体への root デーモン権限の同梱および Planar SIMD バッファ構成への変更（これらは本 ADR の範囲外であり、別 ADR、たとえば計画中の [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) および [ADR 0044](0044-simd-and-inline-asm-dsp-acceleration.md) で扱う）。
- 切断時に既定で生声（dry voice）や無フィルタ状態へ自動的に戻す挙動。

## 型とデータ構造

`crates/voxid/src/config.rs` に以下の設定型を追加し、`VoxidConfig` に `#[serde(default)] pub obs_websocket: ObsWebSocketConfig` を追加する。

```rust
/// Default OBS WebSocket v5 endpoint on loopback.
pub const DEFAULT_OBS_WS_URL: &str = "ws://127.0.0.1:4455";
/// Default crossfade ramp duration on scene-triggered preset changes.
pub const DEFAULT_OBS_CROSSFADE_MS: f32 = 30.0;
/// Maximum allowed crossfade ramp duration in milliseconds.
pub const OBS_CROSSFADE_MS_MAX: f32 = 500.0;
/// Default initial reconnect delay in milliseconds.
pub const DEFAULT_OBS_RECONNECT_INITIAL_MS: u64 = 500;
/// Default maximum reconnect backoff delay in milliseconds.
pub const DEFAULT_OBS_RECONNECT_MAX_MS: u64 = 30_000;
/// Maximum accepted WebSocket frame payload size in bytes.
pub const MAX_OBS_FRAME_BYTES: usize = 64 * 1024;

/// Behavior applied when the OBS WebSocket connection is lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObsDisconnectPolicy {
    /// Keep the currently active snapshot and voice profile to avoid exposing raw voice.
    #[default]
    KeepCurrent,
    /// Explicitly opt in to switching to `fallback_snapshot` on disconnect.
    FallbackSnapshot,
}

/// Mapping from an OBS program scene name to a voxid snapshot and/or voice profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsSceneBinding {
    pub scene_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
}

/// Configuration for OBS WebSocket v5 scene-triggered preset switching (`[obs_websocket]`).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ObsWebSocketConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_obs_ws_url")]
    pub url: String,
    #[serde(default)]
    pub allow_insecure_remote: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default = "default_obs_crossfade_ms")]
    pub crossfade_ms: f32,
    #[serde(default)]
    pub on_disconnect: ObsDisconnectPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_snapshot: Option<String>,
    #[serde(default = "default_obs_reconnect_initial_ms")]
    pub reconnect_initial_ms: u64,
    #[serde(default = "default_obs_reconnect_max_ms")]
    pub reconnect_max_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scene_bindings: Vec<ObsSceneBinding>,
}

impl std::fmt::Debug for ObsWebSocketConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObsWebSocketConfig")
            .field("enabled", &self.enabled)
            .field("url", &self.url)
            .field("allow_insecure_remote", &self.allow_insecure_remote)
            .field("password_env", &self.password_env)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("crossfade_ms", &self.crossfade_ms)
            .field("on_disconnect", &self.on_disconnect)
            .field("fallback_snapshot", &self.fallback_snapshot)
            .field("reconnect_initial_ms", &self.reconnect_initial_ms)
            .field("reconnect_max_ms", &self.reconnect_max_ms)
            .field("scene_bindings", &self.scene_bindings)
            .finish()
    }
}
```

`crates/voxid/src/engine/obs_ws.rs` には、ワーカー状態と受信イベントを表す以下の型を定義する。

```rust
/// Connection lifecycle state reported to GUI and CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObsConnectionState {
    Disabled,
    Disconnected,
    Connecting,
    AuthFailed,
    Connected,
}

/// Non-blocking events delivered from the `voxid-obs-ws` thread to the control thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObsInboundEvent {
    StateChanged(ObsConnectionState),
    ProgramSceneChanged { scene_name: String },
    Disconnected { reason: String },
    Warning { message: String },
}
```

`config.toml` の設定例は次のとおりである。

```toml
[obs_websocket]
enabled = true
url = "ws://127.0.0.1:4455"
password_env = "VOXID_OBS_WS_PASSWORD"
crossfade_ms = 30.0
on_disconnect = "keep_current"

[[obs_websocket.scene_bindings]]
scene_name = "Chat"
snapshot_id = "talk"
profile_id = "moe-voice"

[[obs_websocket.scene_bindings]]
scene_name = "Game"
snapshot_id = "game-duck"
```

## CLI の呼び出しとヘルプ

`crates/voxid-cli/src/main.rs` に `obs` サブコマンドを追加する。
認証情報の安全を保つため、`--password` の直接引数渡しは設けず、`--password-env` または対話なし環境変数経由での設定を基本とする。

```text
voxid obs status
voxid obs set [--enabled <true|false>] [--url <URL>] [--password-env <VAR>] [--allow-insecure-remote <true|false>] [--crossfade-ms <MS>] [--on-disconnect <keep_current|fallback_snapshot>] [--fallback-snapshot <ID>]
voxid obs bind --scene <NAME> [--snapshot <ID>] [--profile <ID>]
voxid obs unbind --scene <NAME>
voxid obs list-bindings
```

`voxid obs --help` の出力は次の文面とする。

```text
Manage OBS WebSocket v5 scene-triggered preset switching

Usage: voxid obs <COMMAND>

Commands:
  status         Show OBS WebSocket configuration and redacted auth status
  set            Update OBS WebSocket connection and safety settings
  bind           Bind an OBS program scene name to a snapshot and/or profile
  unbind         Remove a scene binding by OBS scene name
  list-bindings  List configured OBS scene-to-preset bindings
  help           Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## 不変条件

- `I1`: `obs_websocket.enabled` が `false` のときバックグラウンドワーカースレッドは起動されず、有効時であっても `allow_insecure_remote` が `false` のまま非ループバックの `ws://` URL が指定された場合は設定検証エラーとして接続を拒否する。
- `I2`: `password_env` または `password` を含む `ObsWebSocketConfig` の `Debug` 出力、ログ、GUI 表示、および `voxid obs status` の出力に、平文パスワード、認証シークレット、およびチャレンジ応答文字列は一切現れない。
- `I3`: OBS WebSocket v5 サーバーが `authentication` フィールド付きの `Hello`（op 0）を返した場合、クライアントは `base64(sha256(base64(sha256(password + salt)) + challenge))` で計算した値だけを `Identify`（op 1）に含めて送信し、認証失敗、切断、およびフレーム上限超過時は UI スレッドとオーディオスレッドをブロックせずにバックオフ付き再接続へ遷移する。
- `I4`: `GetCurrentProgramScene` 応答または `CurrentProgramSceneChanged` イベントの `sceneName` が `scene_bindings` に一致し、かつデバイス構成とグラフトポロジが変わらない場合、`EngineReconciler::diff` と `commit_config_on_runtime` 経路は `SwapCompiledGraph` を発行せずに `crossfade_ms`（`0.0..=500.0` ms）の線形ランプでプリセットまたはプロファイルを切り替える。
- `I5`: OBS との接続が切断されたとき、`on_disconnect` の既定値 `keep_current` では直前の `active_snapshot` と `active_profile` を維持し、明示的に `fallback_snapshot` が選択かつ検証済みの場合のみ指定スナップショットへ切り替える。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `enabled = false` で `url` と `scene_bindings` を設定する | ワーカースレッドは起動されず、ネットワーク接続も音声変更も起きない | `I1` |
| `enabled = true`、`allow_insecure_remote = false`、`url = "ws://192.0.2.10:4455"` | 設定検証が非ループバック `ws://` としてエラーを返し、接続を試みない | `I1` |
| `password_env = Some("VOXID_OBS_WS_PASSWORD")`（環境変数に秘密値を設定）および `password = Some("s3cr3t")` | `Debug`、ログ、GUI、および `voxid obs status` に `"s3cr3t"` や環境変数の値が出ず、`[REDACTED]` と環境変数設定有無のみ出る | `I2` |
| 認証情報付き `Hello`（op 0）に正しいパスワードと誤ったパスワードを渡す | 正しい場合は `Identified` 後に `GetCurrentProgramScene` を送信し、誤った場合は `AuthFailed` 経由でバックオフ再接続へ遷移する | `I2, I3` |
| 受信 WebSocket フレーム長が `MAX_OBS_FRAME_BYTES`（65,536 バイト）と 1 バイト超過（65,537 バイト） | 65,536 バイトは受理され、65,537 バイトは接続を閉じてバックオフ再接続へ遷移する | `I3` |
| 空の `scene_bindings`、または未登録の `sceneName` を受信する | 現在の `active_snapshot` と `active_profile` は変わらず、エラーは発生しない | `I4` |
| 1 件の `scene_bindings`（`snapshot_id` のみ、`profile_id` のみ、または両方）に一致するシーン名を受信する | `commit_config_on_runtime` 経路で対象が適用され、`SwapCompiledGraph` 回数は増えない | `I4` |
| `crossfade_ms` に `0.0`、`30.0`、`500.0`、`500.1`、`-1.0`、`NaN` を与える | `0.0..=500.0` の有限値は受理され、範囲外および非有限値は設定検証エラーになる | `I4` |
| プリセット適用後に OBS サーバーが切断する（`keep_current` とオプトイン `fallback_snapshot` の双方） | `keep_current` では現在状態を維持し、`fallback_snapshot` 指定時のみ指定スナップショットを適用する | `I5` |

## 受けいれ条件

- `A1`: モック OBS WebSocket v5 サーバーに対して、認証なし接続および SHA-256 チャレンジ応答認証接続が成功し、誤パスワード、切断、およびフレーム上限超過（65,537 バイト）を非ブロッキングかつバックオフ付きで処理できることを自動テストで確認する。
- `A2`: 初期 `GetCurrentProgramScene` 応答および `CurrentProgramSceneChanged` イベントにより、スナップショット、ボイスプロファイル、および両方の組み合わせが `EngineReconciler::diff` と `commit_config_on_runtime` 経由で `SwapCompiledGraph` を増やさずに `crossfade_ms` ランプ付きで切り替わることを自動テストで確認する。
- `A3`: `on_disconnect = keep_current` の既定動作で切断時に直前プリセットが維持されること、および `on_disconnect = fallback_snapshot`（オプトイン）で指定スナップショットへ切り替わることを自動テストで確認する。
- `A4`: `password_env` と `password` の秘匿性（`Debug`、ログ、GUI、CLI `voxid obs status`）、非ループバック `ws://` 拒否、Settings モーダル `OBS` タブ（`SettingsTab::Obs`）の表示とバインディング編集、および CLI `voxid obs` サブコマンドを自動テストで確認する。

## テスト設計

テスト関数名は `adr` スキルの規則に従い、`adr0161_i<番号>_<内容>` および `adr0161_a<番号>_<内容>` とする。
CI 上で実機の OBS Studio を不要にするため、すべての WebSocket 結合テストはテスト内で `127.0.0.1:0` にバインドするインプロセス `TcpListener` モック OBS WebSocket v5 サーバーを使用し、`#[ignore]` を付けずに実行する。

- `crates/voxid/tests/adr0161_obs_websocket.rs`（新規単体および結合テスト）:
  - `adr0161_i1_disabled_and_non_loopback_ws_rejected`: `enabled = false` で接続が起きないこと、および `allow_insecure_remote = false` の非ループバック `ws://` URL が検証エラーになることを検証する。
  - `adr0161_i2_secrets_redacted_in_debug_and_events`: `password_env` と `password` を含む設定の `Debug` 出力、認証失敗時の `ObsInboundEvent::Warning`、およびエラー文字列に秘密値が含まれないことを検証する。
  - `adr0161_i3_a1_auth_handshake_reconnect_and_frame_limit`: モックサーバーで SHA-256 チャレンジ応答検証（op 0、op 1、op 2、op 6）、誤パスワード拒否後の `AuthFailed` とバックオフ再接続、および 65,536 バイト受理と 65,537 バイト切断を検証する。
  - `adr0161_i4_a2_scene_event_switches_via_reconciler_without_swap`: 初期 `GetCurrentProgramScene` と `CurrentProgramSceneChanged` が、`snapshot_id`、`profile_id`、および両方一致の各ケースで `SwapCompiledGraph` を増やさずに `crossfade_ms` ランプ付きで適用されることを検証し、未登録シーン名で無変更となることと `crossfade_ms` 境界検証も確認する。
  - `adr0161_i5_a3_disconnect_keep_current_and_opt_in_fallback`: 接続後のモックサーバー切断で、`keep_current` が現在状態を維持し、オプトイン `fallback_snapshot` が指定スナップショットへ切り替えることを検証する。
- `crates/voxid-gui/tests/adr0161_obs_settings_tab.rs`（新規 GUI テスト、GPUI `test-support`）:
  - `adr0161_i2_a4_obs_settings_tab_masks_password_and_edits_bindings`: `SettingsTab::Obs` の切替、接続状態インジケータ表示、マスク済みパスワード欄、非ループバック警告表示、および `scene_bindings` 追加削除を検証する。
- `crates/voxid-cli/tests/adr0161_obs_cli.rs`（新規 CLI テスト）:
  - `adr0161_i2_a4_obs_cli_status_masks_secret_and_manages_bindings`: `voxid obs set`、`bind`、`unbind`、`list-bindings`、および `status` が平文秘密を出力せずに設定を検証更新することを検証する。

## トレードオフ

OBS WebSocket v5 認証に必要な SHA-256 と WebSocket フレーム処理を純 Rust で実装する方針を採ると、実装と RFC 6234 テストベクタ検証のコード量は増える。
しかし、`local_bridge.rs` と同様に外部依存（`tokio`、`tungstenite`、`sha2`）を増やさずに済むため、ビルド時間、WASM ターゲット分離、およびサプライチェーン監査コストを低く保てる。

TLS 対応（リモート `wss://`）については、初期段階ではループバック `ws://`（OBS と voxid を同一配信 PC で動かす主用途）に集中し、TLS 依存の追加判断を別 ADR へ先送りする。
これにより、既定構成の安全性を損なわずに、依存関係を最小限に抑えたまま OBS 連携を提供できる。

また、切断時ポリシーの既定値を `keep_current` に固定すると、OBS クラッシュ後に配信者が手動でプリセットを切り替える手間が生じる場合がある。
しかし、誤って生声が配信へ流れるリスクは手動切替の手間よりはるかに大きいため、安全側へ倒し、自動切替を望む利用者のみ `fallback_snapshot` をオプトインする設計を選ぶ。

## 参考文献

- [OBS WebSocket v5 Protocol Documentation](https://github.com/obsproject/obs-websocket/blob/master/docs/generated/protocol.md)
- [RFC 6455: The WebSocket Protocol](https://datatracker.ietf.org/doc/html/rfc6455)
- [FIPS 180-4 / RFC 6234: US Secure Hash Algorithms (SHA-256)](https://datatracker.ietf.org/doc/html/rfc6234)
- [ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
- [ADR 0044: SIMD とインラインアセンブリによる DSP 高速化](0044-simd-and-inline-asm-dsp-acceleration.md)
- [ADR 0059: オーディオストリームを停止しない音声プロファイル切替](0059-glitch-free-voice-profile-switching.md)
- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0128: 設定モーダルの2ペイン構成とアセット読み込みディレクトリの複数指定](0128-settings-modal-sidebar-and-asset-directories.md)
- [ADR 0141: OBS 方式のプロセス CPU 使用率の計測とステータスバー表示](0141-obs-style-cpu-usage-display.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)
- [crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs)
- [crates/voxid/src/engine/smoothing.rs](../../crates/voxid/src/engine/smoothing.rs)
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs)
