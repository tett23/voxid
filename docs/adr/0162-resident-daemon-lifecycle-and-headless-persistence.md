# ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化

Status: superseded {"changes":[{"part":"実装すること / 4. GUI のシームレスなアタッチ、自動起動、およびデタッチ（手順 3）","by":["docs/adr/0226-gui-always-attaches-to-daemon.md"],"kind":"replace"},{"part":"実装すること / 2. OS ユーザーレベルサービス登録と `voxid daemon` CLI（サービスの起動の引数に `--wait-for-lock`）","by":["docs/adr/0242-service-daemon-waits-for-engine-lock.md"],"kind":"supplement"},{"part":"実装すること / 2. OS ユーザーレベルサービス登録と `voxid daemon` CLI（`voxid daemon stop` の順序）","by":["docs/adr/0242-service-daemon-waits-for-engine-lock.md"],"kind":"replace"},{"part":"サービスの登録と停止、GUI の起動の手順","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 で、プレーヤーのサービスと起動も扱う。"}],"depends":["docs/adr/0158-declarative-state-reconciler-architecture.md"]}

## 文脈

現在の voxid では、GUI アプリケーション `voxid-gui` を直接起動したときに先行するデーモンが存在しないと、オーディオエンジンが `RuntimeMode::EmbeddedInGui` として GUI プロセス内部で起動する。
この構成では、利用者がウィンドウを閉じるか GUI プロセスがクラッシュすると、ルーティングと仮想オーディオ入出力が即座に停止し、OBS Studio や通話アプリへの音声供給が途切れる。
一方、既存のヘッドレス常駐モード（`voxid run`、`RuntimeMode::HeadlessDaemon`）は、[ADR 0005](0005-audio-engine-runtime-and-control-plane.md) で導入され、[ADR 0008](0008-native-driver-install-and-permissions.md) で Linux 向けの `systemd` ユーザーユニット生成（`voxid service`）のみが定義されたにとどまる。

加えて、現行の `RuntimeMode::AttachedClient` 実装には、常駐デーモンを主所有者とする運用を阻む 3 つの欠陥がある。
第一に、`GuiEngineBridge` が `AttachedClient` モードで動作する際、波形およびメーターのテレメトリ（`WaveformBucket`）を受け取る経路が接続されておらず、GUI の波形表示が完全に停止する。
第二に、OS のユーザーレベル常駐サービス登録（macOS の `LaunchAgent`、Linux の `systemd --user`、Windows のユーザーレベル起動登録）と起動停止 CLI が揃っておらず、GUI 起動時に常駐デーモンへシームレスに接続および自動起動する契約もない。
第三に、ローカル IPC ソケット（`engine.sock`）にディレクトリおよびソケット権限の制限、接続元ユーザー検証（peer credential 検査）、および明示的なプロトコルバージョン折衝がない。

そこで本 ADR では、非特権ユーザーレベルの常駐デーモンをオーディオ処理の主所有者として位置づけ、OS サービス管理 CLI、IPC セキュリティとバージョン折衝、GUI のシームレスな接続と切断、および `AttachedClient` モードにおける共有メモリ経由の波形とメーター継続表示を定める。
状態同期には [ADR 0158](0158-declarative-state-reconciler-architecture.md) が定義する `IpcRequest::CommitConfig` を利用する。

## 調査した事項

`.worktrees/poc`（`d57d80b9689b6e7f444848ff24e2124520c9b905`）の現行コードを調査し、以下の事実を確認した（`.worktrees/adr-proposals` の `9204998` との間で一部の行番号がずれるため、以下の行番号は `poc` 基準である）。

- **既存デーモン起動経路と `voxid run` / `voxid service`**:
  [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs)（90〜107 行目）は `Command::Run { foreground }` と Linux 向けの `Command::Service` を既に定義している。
  [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)（98〜296 行目、910〜954 行目）の `run_daemon` は `RuntimeLock::acquire`、`IpcServer::bind`、`AudioEngineRuntime::new_in_process(..., RuntimeMode::HeadlessDaemon)`、`PlatformAudioIoDriver`、および `config.toml` の 50 ms デバウンスホットリロードを実行し、macOS では [ADR 0147](0147-unify-macos-shm-default-path-to-posix.md) の `MacOsShmAudioBackend::open_default()`（POSIX `/voxid-shm-v1`）を接続する。
  また、`handle_ipc_request`（660〜674 行目）は [ADR 0158](0158-declarative-state-reconciler-architecture.md) の `IpcRequest::CommitConfig` を既に処理できる。
  [crates/voxid-cli/src/driver_cmd.rs](../../crates/voxid-cli/src/driver_cmd.rs)（83〜96 行目、276〜348 行目）の `voxid service` は `systemd` ユーザーユニット（[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) 681〜700 行目の `systemd_user_unit_path` と `render_systemd_unit` による `voxid.service`）の書き出しと削除のみを行い、root 実行を `EXIT_NOPERM` で拒否するが、起動、停止、macOS、Windows には対応していない。
- **GUI の起動分岐と切断時の挙動**:
  [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（571〜636 行目）の `GuiEngineBridge::startup_inner` は、`engine.sock` へ `IpcRequest::Status` を送信して応答が得られた場合のみ `RuntimeMode::AttachedClient` を選択し、応答がない場合は `RuntimeMode::EmbeddedInGui` としてインプロセス起動する。
  同ファイルの `shutdown`（1967〜2024 行目）および `Drop`（5485〜5489 行目）は、`AttachedClient` モードでは `IpcRequest::Shutdown` を送らず `flush_pending_save()` のみを実行する。
  一方、Windows 版 `GuiEngineBridge::startup`（754〜796 行目）は常に `EmbeddedInGui` モードで起動する。
- **`AttachedClient` で波形が消える原因**:
  [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)（219 行目、560〜562 行目）では、`AudioEngineRuntime` がプロセス内の SPSC リング `WaveformRing::new(4096)`（[crates/voxid/src/ui_state/ring.rs](../../crates/voxid/src/ui_state/ring.rs)）を保持し、`drain_waveform_buckets` から読み出す。
  [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（373〜375 行目、594 行目、621〜622 行目、1943〜1959 行目）には `attached_wf_tx`、`attached_wf_rx`、および `push_attached_waveform_bucket` が定義されているものの、リポジトリ内のどこからも `push_attached_waveform_bucket` が呼ばれていない。
  そのため、`AttachedClient` モードでは [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（2457〜2460 行目）の `drain_waveform_buckets` が常に空を返し、波形とメーターが停止する。
- **共有メモリと IPC の境界およびセキュリティ上のギャップ**:
  [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)（35 行目、160〜168 行目）の `ShmArena`（POSIX `/voxid-shm-v1`）は、`voxid-hal-driver` と `_coreaudiod` 間の音声 I/O スロット専用であり、`SHM_PROTOCOL_VERSION = 3`（[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) 16 行目）に属し、波形やメーターの領域を持たない。
  [crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs)（19〜36 行目、61〜86 行目）および [crates/voxid/src/engine/ipc.rs](../../crates/voxid/src/engine/ipc.rs)（19〜36 行目、70〜100 行目）は、`runtime_dir` や `engine.sock` に `0o700` や `0o600` を設定しておらず、peer credential 検査も行わない。
  さらに、`lock.rs` の 34 行目は `fs::metadata(&tmp).map(|m| m.uid())` を使用しており、`TMPDIR` が共有ディレクトリ（`/tmp` など）の場合にプロセス UID ではなく `0` が混入する恐れがある。
  [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)（328〜480 行目）の `IpcRequest` と `IpcResponse` には IPC プロトコルバージョンの折衝バリアントが存在しない。

## 実装すること

本 ADR では、常駐デーモンを音声処理の主所有者とする運用を支えるために、以下の 5 つの仕組みを実装する。

### 1. 非特権ユーザーレベル常駐デーモンと特権サービスの明示的却下

常駐デーモンは必ず非特権ユーザー権限で実行し、root 権限の macOS `LaunchDaemon`、Windows の `SYSTEM` サービス、および `/var/run/voxid/voxid.sock` などのシステム共有ソケットは採用しない。
macOS で仮想デバイスを動的に追加および削除する処理は、一度だけ導入した `Voxid.driver` HAL プラグインと POSIX 共有メモリ `/voxid-shm-v1`（[ADR 0147](0147-unify-macos-shm-default-path-to-posix.md)）を経由するため、デーモンに常時 root 権限は不要である。
TOML 解析、ローカル IPC、HTTP/WebSocket ブリッジ、および DSP 処理を root で常駐させることは最小権限の原則に反するだけでなく、macOS のログインセッションに紐づく音声機能（Process Tap、ScreenCaptureKit、AirPods などのユーザー別 Bluetooth デバイス、ユーザー別 `config.toml`）を機能不全にする。

そのため、Unix では `voxid daemon install` と `voxid daemon start` が `Privilege::Root` で呼び出された場合に `EXIT_NOPERM`（77）で拒否する（`voxid service` と同じ方針）。
ランタイムディレクトリ（`default_runtime_dir()`）は `0o700`、Unix ドメインソケット（`engine.sock`）は `0o600` で作成し、フォールバック時のユーザー識別には `tmp` ディレクトリの所有者ではなく実行プロセスの実効 UID（`geteuid`）を用いる。

### 2. OS ユーザーレベルサービス登録と `voxid daemon` CLI

既存の `voxid run --foreground` を常駐プロセスの実体として維持しつつ、OS ごとのユーザーレベルサービス登録とライフサイクル管理を行う `voxid daemon` サブコマンドを追加する。
さらに、`voxid engine serve` は `voxid run --foreground` と等価なエイリアスとして提供する（既存スクリプトおよび [ADR 0005](0005-audio-engine-runtime-and-control-plane.md) との互換性を保つため `voxid run` は変更せず残す）。

各 OS の登録先と管理方式は次の表のとおりである。

| OS | 登録ファイルまたはエントリ | サービス種別 | 再起動および自動起動設定 | 管理コマンド連携 |
| --- | --- | --- | --- | --- |
| macOS | `~/Library/LaunchAgents/com.voxid.engine.plist` | `launchd` ユーザー `LaunchAgent` | `RunAtLoad = true`、`KeepAlive` で異常終了時のみ再起動（`SuccessfulExit = false`） | `launchctl bootstrap/bootout gui/<uid>`、`kickstart`、`print` |
| Linux | `$XDG_CONFIG_HOME/systemd/user/voxid-engine.service`（未設定時は `~/.config/systemd/user/voxid-engine.service`） | `systemd --user` ユニット | `Restart=on-failure`、`WantedBy=default.target` | `systemctl --user daemon-reload/enable/disable/start/stop/is-active` |
| Windows | タスクスケジューラのユーザーログオンタスク `VoxidEngine`（非昇格、失敗時は `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` へフォールバック） | ユーザーレベルバックグラウンドプロセス（コンソール非表示） | ログオン時自動起動、異常終了時再起動ポリシー | `schtasks` または登録エントリ経由での起動、停止、状態確認 |

Linux では、既存の `voxid service`（[ADR 0008](0008-native-driver-install-and-permissions.md)）が生成する `voxid.service` が既に存在する場合、`voxid daemon status` および `voxid daemon install` が二重常駐を防ぐ警告を出し、移行案内を表示する。
`voxid daemon stop` は、IPC 経由の `IpcRequest::Shutdown` を優先的に送り、サービスマネージャ管理下であれば一時停止（`bootout` または `systemctl --user stop`）を行って意図しない `KeepAlive` 再起動を防ぐ。

### 3. IPC ピア認証と明示的な `protocol_version` 折衝

ローカル IPC（Unix ドメインソケットおよび将来の Windows 名前付きパイプ）では、接続受理ごとに呼び出し元の本人性を検証する。
macOS では `LOCAL_PEERCRED`（または `getpeereid`）、Linux では `SO_PEERCRED`、Windows では名前付きパイプのクライアントトークン SID を取得し、デーモン自身の実行 UID（または SID）と一致しない接続を即座に切断する。

加えて、`IPC_PROTOCOL_VERSION: u32`（初期値 `1`）を定義し、`IpcRequest::Hello` と `IpcResponse::Hello` による明示的なバージョン折衝を導入する。
クライアント（`voxid-gui` や `voxid daemon`）が接続して `Hello` を送ると、デーモンは `ipc_protocol_version`、`engine_version`、`shm_protocol_version`、およびテレメトリ共有メモリ識別子（`telemetry_shm_name`）を返す。
`ipc_protocol_version` が一致しない場合、デーモンまたはクライアントは状態変更要求を送らず `protocol_mismatch` エラーを返して接続を拒否し、`EmbeddedInGui` へ暗黙に二重起動してはならない（利用者にバージョン不整合と再起動または更新手順を通知する）。

### 4. GUI のシームレスなアタッチ、自動起動、およびデタッチ

`voxid-gui` は既定で常駐デーモンを主所有者として扱う接続手順を踏む。
起動時の手順は次の順序である。

1. `engine.sock` へ接続し、ピア検証と `IpcRequest::Hello` 折衝を行う。
   成功した場合は `RuntimeMode::AttachedClient` として接続し、`IpcRequest::GetConfig` で稼働中設定を取得して UI 状態へ同期する。
2. `EngineError::NotRunning` であり、かつ `--embedded`（または環境変数 `VOXID_EMBEDDED=1`）が指定されていない場合、OS サービスが導入済みであればサービス起動を行い、未導入であれば `voxid run --foreground` をデタッチされたバックグラウンド子プロセス（`setsid` または Windows の `DETACHED_PROCESS | CREATE_NO_WINDOW`）として自動起動する。
   起動後は上限時間（既定 5 秒）まで短い間隔で `Hello` を再試行し、応答を確認してから `AttachedClient` として接続する。
3. `--embedded` が明示指定された場合、または `--allow-embedded-fallback` 下でデーモン自動起動に失敗した場合のみ、`RuntimeMode::EmbeddedInGui` へフォールバックする。
   既定設定では、デーモンが既に `RuntimeLock` を保持しているときや `protocol_mismatch` のときに `EmbeddedInGui` へフォールバックしない。

ウィンドウを閉じる際または `GuiEngineBridge::shutdown` / `Drop` が走る際、`AttachedClient` モードでは保留中の設定保存をフラッシュし、ローカルのテレメトリ共有メモリマッピングと IPC 接続を解放するだけで終了する。
`AttachedClient` からの通常の終了では `IpcRequest::Shutdown` を決して送信せず、常駐デーモンおよびオーディオ処理はそのまま継続する。
設定変更および外部リロードの同期には [ADR 0158](0158-declarative-state-reconciler-architecture.md) の `IpcRequest::CommitConfig` を用い、レスポンスに含まれる `config_revision: u64`（または `GetConfig` と `Status` のリビジョン比較）で CLI 側からの変更やホットリロードも GUI へ反映する。

### 5. `AttachedClient` モードにおける波形とメーターの継続表示

`Voxid.driver` 用の POSIX 共有メモリ `/voxid-shm-v1`（`0o666`、`SHM_PROTOCOL_VERSION = 3`）を変更せず、波形およびメーター配信専用のユーザー限定読み取り専用共有メモリリング（`TelemetryShmRing`）を新設する。
Unix では `/voxid-telemetry-<uid>-v1`（`0o600`、実行ユーザーのみ読み書き可）、Windows では現在ユーザー SID のみに読み取り許可を与えた名前付きファイルマッピングを使用する。

`TelemetryShmRing` は単一ライター（デーモンの制御ループ）かつ複数リーダー（`voxid-gui`、複数ウィンドウ、CLI モニタ）構成とする。
各スロットは `#[repr(C)]` の固定サイズ POD（`TelemetryBucketSlot`）であり、リング全体の書き込みシーケンス（`write_seq: AtomicU64`）、デーモンの世代番号（`epoch: AtomicU64`）、および `engine_pid: AtomicU32` をヘッダに持つ。
リーダーは自分の `last_seq` とヘッダの `write_seq` を比較して未読スロットを読み出し、読み出し前後に各スロットの `seq`（または odd/even の seqlock 世代）を確認することで、ロックフリーかつ複数クライアント間でバケットを奪い合わずに全トラックの波形とメーターを再現する。

オーディオスレッドは従来どおりプロセス内の SPSC `WaveformRing` に書き込むだけとし、`mmap` や共有メモリ初期化、OS IPC を一切実行しない。
デーモン制御ループ（`run_daemon`）が `runtime.drain_waveform_buckets()` で取り出した `WaveformBucket` を `TelemetryShmWriter` へ一括転送する。
GUI 側の `GuiEngineBridge::drain_waveform_buckets()` は、`AttachedClient` モードで `TelemetryShmReader` から新規バケットを読み出して呼び出し元へ渡し、もし `epoch` 変化や `engine_pid` 変化を検知した場合は共有メモリを再オープンして `last_seq` をリセットする。
共有メモリが利用できないテスト環境や制限環境向けには、同じ `epoch` と `since_seq` カーソルを使うコンパクトな `IpcRequest::PollTelemetry` をフォールバック経路として提供する。

## 実装しないこと

- root 権限の macOS `LaunchDaemon`、Windows `SYSTEM` サービス、および `/var/run/voxid/voxid.sock` などのシステム共有ソケットの導入。
- Planar / 64 バイト境界アラインバッファおよび SIMD / インラインアセンブリ高速化（[ADR 0044](0044-simd-and-inline-asm-dsp-acceleration.md)（提案中）の責務であり、本 ADR の範囲外とする）。
- `Voxid.driver` が使用する `/voxid-shm-v1`（`SHM_PROTOCOL_VERSION = 3`）のレイアウト変更やテレメトリの混載。
- 既存の `voxid run`、`voxid service`、および既存 `IpcRequest` バリアントの即時削除。
- `RuntimeMode::EmbeddedInGui` モード自体の廃止（明示的なフォールバックおよび統合テスト用に残す）。
- `LocalBridgeServer`（HTTP/WebSocket）の TLS 化や外部ネットワーク公開。

## 型とデータ構造

`crates/voxid/src/engine/ipc.rs` および `crates/voxid/src/engine/mod.rs` に以下のプロトコル定数、バージョン折衝バリアント、およびフォールバックテレメトリ要求を追加する。

```rust
/// Explicit IPC wire protocol version negotiated during `IpcRequest::Hello`.
pub const IPC_PROTOCOL_VERSION: u32 = 1;

/// IPC peer identity verification result obtained from OS socket credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCredentials {
    pub uid: u32,
    pub pid: Option<u32>,
}

/// Added field on `AudioEngineStatus` (`#[serde(default)]` keeps old clients compatible).
// pub config_revision: u64,

/// Added variants on `IpcRequest` (existing variants stay compatible).
pub enum IpcRequest {
    // ... existing variants ...
    Hello {
        protocol_version: u32,
    },
    PollTelemetry {
        epoch: u64,
        since_seq: u64,
        max_buckets: usize,
    },
}

/// Added variants on `IpcResponse` (existing variants stay compatible).
pub enum IpcResponse {
    // ... existing variants ...
    Hello {
        protocol_version: u32,
        engine_version: String,
        shm_protocol_version: u32,
        telemetry_shm_name: Option<String>,
        config_revision: u64,
    },
    TelemetryBatch {
        epoch: u64,
        latest_seq: u64,
        buckets: Vec<WaveformBucket>,
    },
}
```

`crates/voxid/src/engine/telemetry_shm.rs`（新規モジュール）に、プロセス間共有の固定長レイアウトを定義する。

```rust
pub const TELEMETRY_SHM_MAGIC: u32 = 0x564F_5854; // "VOXT"
pub const TELEMETRY_SHM_VERSION: u32 = 1;
pub const TELEMETRY_SHM_CAPACITY: usize = 4096;

#[repr(C)]
pub struct TelemetryShmHeader {
    pub magic: u32,
    pub version: u32,
    pub capacity: u32,
    pub reserved: u32,
    pub epoch: AtomicU64,
    pub write_seq: AtomicU64,
    pub engine_pid: AtomicU32,
    pub cpu_usage_pct_bits: AtomicU32, // f32::to_bits(), NaN means unavailable
}

#[repr(C)]
pub struct TelemetryBucketSlot {
    /// Even value indicates stable data; odd value indicates write in progress (seqlock).
    pub guard: AtomicU64,
    pub channel_id: u32,
    pub flags: u32, // bit 0: clipped
    pub seq: u64,
    pub peak_l_linear: f32,
    pub peak_r_linear: f32,
    pub rms_l_linear: f32,
    pub rms_r_linear: f32,
    pub true_peak_dbtp: f32,
    pub lufs_momentary: f32,
}
```

`crates/voxid/src/daemon.rs`（新規モジュール）に、プラットフォーム抽象のユーザーレベルサービス定義と計画型を置く。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonServiceKind {
    MacOsLaunchAgent,
    LinuxSystemdUser,
    WindowsUserTask,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonStatusReport {
    pub service_kind: DaemonServiceKind,
    pub service_installed: bool,
    pub service_path: String,
    pub running: bool,
    pub pid: Option<u32>,
    pub ipc_protocol_version: Option<u32>,
    pub config_revision: Option<u64>,
    pub legacy_service_warning: Option<String>,
}
```

`crates/voxid-gui/src/bridge.rs` の起動オプションとして、以下を追加する。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonAttachPolicy {
    /// Default: attach to running daemon, or auto-start user daemon if not running.
    AttachOrAutoStart,
    /// Attach or auto-start, falling back to `EmbeddedInGui` only if auto-start fails.
    AttachOrAutoStartWithFallback,
    /// Force in-process `EmbeddedInGui` mode (CLI `--embedded` / tests).
    EmbeddedOnly,
}
```

## CLI の呼び出しとヘルプ

`voxid daemon` サブコマンドと `voxid engine serve` エイリアスの呼び出し構文は以下のとおりである。

```text
voxid daemon install [--dry-run] [--no-start]
voxid daemon uninstall [--dry-run]
voxid daemon start
voxid daemon stop
voxid daemon status [--format <text|json>]
voxid engine serve [--foreground]
```

`voxid daemon --help` が表示する文面は以下のとおりとする。

```text
Manage the unprivileged user-level voxid audio daemon service

Installs, removes, starts, stops, and inspects the resident audio engine
daemon for the current user (LaunchAgent on macOS, systemd --user on Linux,
or user-level Task Scheduler on Windows). Never requires root and refuses to
run install/start as root on Unix.

Usage: voxid daemon <COMMAND>

Commands:
  install    Install the user-level daemon service definition
  uninstall  Stop and remove the user-level daemon service definition
  start      Start the resident audio daemon
  stop       Stop the resident audio daemon
  status     Show service installation, process, and IPC protocol status

Options:
  -h, --help  Print help
```

`voxid-gui` には、常駐デーモン運用の既定動作を上書きするオプションを追加する。

```text
voxid-gui [--config <PATH>] [--embedded] [--allow-embedded-fallback]
```

## 不変条件

- `I1`: Unix において `voxid daemon install` および `voxid daemon start` は、`Privilege::Root` で実行された場合にファイルを変更せずプロセスを起動せずに `EXIT_NOPERM`（77）で終了する。
- `I2`: `IpcServer` は接続元の実効 UID（Windows では SID）がデーモン自身と一致しない接続に対して要求を処理せずに切断し、`IpcRequest::Hello` の `protocol_version` が `IPC_PROTOCOL_VERSION` と異なる場合に `protocol_mismatch` エラーを返して状態変更要求を拒否する。
- `I3`: `RuntimeMode::AttachedClient` で起動した `GuiEngineBridge` において `shutdown()` または `Drop` を実行しても、常駐デーモンへ `IpcRequest::Shutdown` は送信されず、デーモンの `IpcRequest::Status` は `running == true` を維持する。
- `I4`: `TelemetryShmRing` に書き込まれた `WaveformBucket` 群（`epoch` および連続する `seq` を持つ）を複数の独立した `TelemetryShmReader` が読み出した場合、各リーダーは互いのカーソルを破壊せずに同じバケット列を取得し、リング容量（4096）を超過して上書きされた場合でもパニックやデータ破損を起こさず最新の利用可能位置へ追従する。
- `I5`: `AttachedClient` 接続後に `CommitConfig` または外部設定変更が成功した直後、クライアントとデーモンの `config_revision` および `config.normalized()` は一致し、`protocol_mismatch` または `RuntimeLock` 保持時には既定ポリシー（`AttachOrAutoStart`）が `EmbeddedInGui` へ暗黙フォールバックしない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Privilege::Root` で `voxid daemon install` または `start` を呼ぶ | サービスファイルは作成されず、終了コード `77` が返る | `I1` |
| 別 UID のクライアント（テスト用偽装 credentials）が IPC へ接続する | リクエストハンドラは呼ばれず接続が拒否される | `I2` |
| `protocol_version = IPC_PROTOCOL_VERSION + 1` で `IpcRequest::Hello` を送る | `IpcResponse::Error { code: "protocol_mismatch", .. }` が返り、設定変更は発生しない | `I2, I5` |
| `AttachedClient` モードで `GuiEngineBridge` を作成後に `shutdown()` および `drop()` する | デーモンへの `Shutdown` 送信回数は 0 であり、デーモンは稼働を続ける | `I3` |
| 空の `TelemetryShmRing` を 2 つのリーダーで読む | どちらのリーダーも 0 件を返し、`last_seq` は変わらない | `I4` |
| 1 件およびちょうど `4096` 件の `WaveformBucket` を書いて 2 つのリーダーで読む | 両リーダーとも同一の 1 件または `4096` 件を順序どおり取得する | `I4` |
| `4097` 件（容量 + 1）書き込んだ後にリーダーが読む | 欠落を検知して最古の未上書き位置（0 始まりで `seq 1` 以降）へ進み、破損やパニックなしで最新 `4096` 件を読む | `I4` |
| デーモンの `epoch` が変化（再起動）した後に既存リーダーが読む | リーダーが再接続して `last_seq` をリセットし、新世代のバケットを受け取る | `I4` |
| `AttachedClient` から `CommitConfig` を適用し、その後別クライアントで `GetConfig` を呼ぶ | 両クライアントとデーモンの `config_revision` および正規化済み `VoxidConfig` が一致する | `I5` |

## 受けいれ条件

- `A1`: `voxid daemon install | uninstall | start | stop | status` のサービスファイル生成（macOS `LaunchAgent` plist、Linux `systemd --user` unit、Windows タスク定義）、`--dry-run`、および root 拒否が自動テストで通過する。
- `A2`: IPC の `0o700`/`0o600` 権限、ピア UID 検査、`IpcRequest::Hello` による `protocol_version` 折衝と不一致拒否、および `runtime_dir` の実効 UID 決定が結合テストで通過する。
- `A3`: `voxid-gui` を `AttachedClient` モードで起動して `CommitConfig` を送った後、GUI を閉じて再接続しても、デーモンプロセスと `running == true` および設定状態が途切れず維持され、かつ `TelemetryShmRing` 経由で波形とメーターが継続して描画されることを結合テスト（および macOS 実機での手動確認）で確かめる。
- `A4`: `voxid-gui` がデーモン未起動時に自動起動して `AttachedClient` 接続できること、および `--embedded` 指定時のみ `EmbeddedInGui` で起動すること、ならびに `protocol_mismatch` 時に暗黙フォールバックしないことを自動テストで確かめる。

## テスト設計

テスト関数名は `adr` スキルの命名規則に従い、`adr0162_i<番号>_<内容>` および `adr0162_a<番号>_<内容>` とする。

- `crates/voxid-cli/tests/adr0162_daemon_cli.rs`（新規結合テスト）:
  - `adr0162_i1_a1_daemon_install_and_start_refuse_root`: `Privilege::Root` 注入時に `install` と `start` がファイル変更なしで終了コード `77` を返すことを検証する。
  - `adr0162_a1_render_macos_plist_linux_unit_and_windows_task`: 3 OS 向けの定義生成（`RunAtLoad`、`KeepAlive`、`Restart=on-failure`、非昇格ユーザー実行）および `--dry-run` 出力、既存 `voxid.service` 検出警告を検証する。
  - `adr0162_a1_daemon_lifecycle_start_status_stop`: 一時 `VOXID_RUNTIME_DIR` と `config.toml` で `voxid run --foreground` 相当の起動、IPC `status`、および `stop` 後の終了を検証する。
- `crates/voxid/tests/adr0162_ipc_and_telemetry_shm.rs`（新規単体および結合テスト）:
  - `adr0162_i2_a2_ipc_permissions_peer_cred_and_hello_negotiation`: `runtime_dir` の `0o700`、`engine.sock` の `0o600`、不一致 UID の拒否（認証フックによる単体テスト）、`Hello` の一致と `protocol_mismatch` 拒否を検証する。
  - `adr0162_i4_telemetry_shm_empty_single_exact_and_overflow`: 空、1 件、4096 件、4097 件の境界と、2 つの独立リーダーが相互干渉せず全件（または最新 4096 件）を読み出せることを検証する。
  - `adr0162_i4_telemetry_shm_epoch_change_resets_reader`: ライターの世代変更（再起動模擬）後にリーダーが新世代を自動追従することを検証する。
- `crates/voxid-gui/tests/adr0162_attached_lifecycle.rs`（新規結合テスト）:
  - `adr0162_i3_a3_attached_client_detach_keeps_daemon_alive`: `AttachedClient` 起動、`CommitConfig`、`shutdown()`、`Drop` の後もデーモンの PID と `Status.running == true` が維持されることを検証する。
  - `adr0162_i4_a3_attached_client_receives_live_waveform_buckets`: デーモンが `TelemetryShmWriter` へ書き込んだ `WaveformBucket` 列を `AttachedClient` の `GuiEngineBridge::drain_waveform_buckets` がそのまま取得できることを検証する。
  - `adr0162_i5_a4_autostart_embedded_flag_and_mismatch_policy`: 自動起動、`--embedded` 指定、`protocol_mismatch` 時の非フォールバック、および `config_revision` 同期を検証する。
- **手動確認（`A3` の実機項目）**:
  1. macOS で `voxid daemon install` と `voxid daemon start` を実行し、物理マイクから仮想出力へ音声を流す。
  2. `voxid-gui` を起動してライブ波形とメーターが表示されること、および録音や通話アプリ側で音声が通ることを確認する。
  3. `voxid-gui` を `Cmd+Q` で終了し、通話アプリ側の音声が途切れないことを確認する。
  4. `voxid-gui` を再起動し、変更済み設定とライブ波形が即座に復帰することを確認する。

## トレードオフ

波形とメーターを専用のユーザー限定共有メモリリング（`TelemetryShmRing`）に分離すると、制御ループで `WaveformBucket` を SPSC リングから共有メモリへコピーするわずかなメモリ帯域と、追加の共有メモリ管理コードが発生する。
しかし、この分離によって `Voxid.driver` の `/voxid-shm-v1`（`0o666`）ABI を変更せずに済み、テレメトリをユーザー権限（`0o600`）に閉じ込めたまま、オーディオスレッドからロックやシステムコールを完全に排除できる。

また、非特権ユーザーレベルの常駐デーモン（`LaunchAgent` や `systemd --user`）を採用すると、ログオン前のシステムレベル音声ルーティングは行えない。
一方で、仮想デバイスの追加や削除は既に `Voxid.driver` と `/voxid-shm-v1` 経由で非特権のまま動作しており、ユーザーセッションの Bluetooth デバイスや Process Tap、および最小権限の原則をすべて維持できる利点が上回る。

## 参考文献

- [ADR 0005: オーディオエンジンランタイムと制御プレーンの設計](0005-audio-engine-runtime-and-control-plane.md)
- [ADR 0008: ネイティブ仮想音声コンポーネントの導入、更新、削除とマイクの権限](0008-native-driver-install-and-permissions.md)
- [ADR 0044: SIMD とインラインアセンブリによる DSP 高速化](0044-simd-and-inline-asm-dsp-acceleration.md)
- [ADR 0147: macOS 共有メモリの既定経路を POSIX `/voxid-shm-v1` に統一](0147-unify-macos-shm-default-path-to-posix.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs)
- [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)
- [crates/voxid-cli/src/driver_cmd.rs](../../crates/voxid-cli/src/driver_cmd.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)
- [crates/voxid/src/engine/ipc.rs](../../crates/voxid/src/engine/ipc.rs)
- [crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs)
- [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs)
- [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)
- [crates/voxid/src/ui_state/ring.rs](../../crates/voxid/src/ui_state/ring.rs)
