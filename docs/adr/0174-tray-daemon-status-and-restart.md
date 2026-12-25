# ADR 0174: メニューバーとシステムトレイへの常駐デーモン状態表示と再起動操作の追加

Status: superseded {"changes":[{"part":"実装すること / 3. 共通 voxid daemon restart CLI ヘルパーと OS 別手順","by":["docs/adr/0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md"],"kind":"supplement","note":"self.bridge == None 時は voxid daemon restart CLI を呼ばず start_bridge_reinit で再接続優先フローを実行し、disconnected_runtime_mode() に従ってトレイ状態を投影する。"},{"part":"実装すること / 1. デーモンライフサイクル状態の分離表示","by":["docs/adr/0243-poll-daemon-off-ui-thread.md"],"kind":"supplement","note":"要求に 3 秒応答が無いときの状態 NotResponding を足し、Daemon: Not responding と表示する。"},{"part":"実装すること / 3. 共通 voxid daemon restart CLI ヘルパーと OS 別手順","by":["docs/adr/0244-restart-daemon-without-config-file.md"],"kind":"supplement","note":"config.toml が無いとき、指定が無ければ止める前に失敗し、--allow-missing-config があればサービスに頼まずデタッチで起動する。"},{"part":"実装すること / 3. 共通 voxid daemon restart CLI ヘルパーと OS 別手順","by":["docs/adr/0255-force-restart-unresponsive-daemon.md"],"kind":"supplement","note":"終了コード 75 と --force を足す。"},{"part":"実装すること / 3. 共通 voxid daemon restart CLI ヘルパーと OS 別手順","by":["docs/adr/0260-wait-for-starting-daemon.md"],"kind":"supplement","note":"起動中のデーモンは止めずに待つ。"}],"depends":["docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0164-system-tray-menubar-status-and-bypass.md"]}

## 文脈

[ADR 0164](0164-system-tray-menubar-status-and-bypass.md) は、OS ネイティブのメニューバーおよびシステムトレイにオーディオエンジンの稼働状態ヘッダ（`ACTIVE`、`BYPASSED`、`RECORDING`、`DEGRADED`、`DISCONNECTED`）とバイパス切替などのクイック操作を導入した。
しかし、現在のトレイメニューはオーディオエンジン本体の状態だけを表示しており、主所有者である常駐デーモン（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)）の生存状態や接続状態を区別できない。
また、デーモンが停止、異常終了、または応答不能に陥った際に、利用者がターミナルへ移動せずメニューバーから直接デーモンを再起動する手段がない。

さらに、現行の `GuiEngineBridge::is_connected()` は `shut_down` フラグの反転のみを返すため、外部からのデーモン停止やクラッシュをトレイへ即座に反映できない。
一方、`voxid-gui` は `RuntimeMode::EmbeddedInGui` や `RuntimeMode::WasmInProcess` でも動作し、再起動処理でメインスレッドや 100 ms 周期のトレイポーリングを止めない非同期実行が求められる。
加えて、録音中の再起動によるデータ欠落の防止、`config.toml` の未保存編集の保持、および `OS Mute` 保護状態の維持も同時に満たす必要がある。

本 ADR は、メニューバーとシステムトレイに常駐デーモン専用の読み取り専用ステータス行と `Restart Daemon` 操作を追加する設計を定める。
あわせて、共通の再起動処理を担う `voxid daemon restart` CLI サブコマンド、非ブロッキングの再接続と `TelemetryShmReader` 世代リセット、録音中ガードの連携方針、および Windows 向け `system-tray` CI 検査の扱いも定義する。

## 調査した事項

`.worktrees/adr-proposals-rc2` の現行ソースコードおよびワークフローを調査し、以下の事実を確認した。

- **現行トレイメニューとポーリングループ**:
  [crates/voxid-gui/src/tray.rs](../../crates/voxid-gui/src/tray.rs)（8〜20 行目、126〜191 行目、306〜315 行目）は 6 種のメニュー項目（`status_header`、`toggle_master_bypass`、`toggle_window`、`toggle_os_mute`、`quit_gui`、`stop_engine_and_quit`）と `TrayMenuSnapshot` を定義する。
  [crates/voxid-gui/src/tray_native.rs](../../crates/voxid-gui/src/tray_native.rs)（19〜165 行目）は `NativeTrayBackend` として `muda` と `tray-icon` を包み、前回スナップショットとの差分がある項目のみを更新する。
  [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs)（367〜436 行目）の `start_system_tray_loop` は、100 ms 間隔で `app.poll_tray_backend(&mut tray_backend)` を呼び出し、`TrayDispatchOutcome` に応じてウィンドウ表示切替と終了処理を行う。
- **`GuiEngineBridge` の接続判定と IPC / テレメトリ経路**:
  [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（1237〜1239 行目）の `is_connected()` は `!self.shut_down` を返すだけであり、デーモンの実生存や IPC 切断を検知しない。
  同ファイルの `AttachedClient` 経路は、`socket_path`（355 行目）、`attached_ipc_client: Option<Mutex<PersistentIpcClient>>`（361 行目）、`telemetry_reader: Option<TelemetryShmReader>`（387 行目）、`attached_telemetry_epoch`（389 行目）、`attached_telemetry_seq`（391 行目）、`attached_telemetry_poll_enabled`（393 行目）、および `last_telemetry_poll_at`（395 行目）を保持する。
  [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（2555〜2566 行目）には未保存設定をフラッシュする `flush_pending_save()` があり、（2801〜2807 行目）には `IpcRequest::Shutdown` を送ってから閉じる `stop_engine_and_shutdown()` がある。
  一方、Windows 版 `GuiEngineBridge::startup`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1089-L1133)）は常に `RuntimeMode::EmbeddedInGui` で起動する。
- **永続 IPC クライアントとテレメトリ共有メモリの再接続挙動**:
  [crates/voxid/src/engine/ipc.rs](../../crates/voxid/src/engine/ipc.rs)（745〜883 行目、927〜955 行目）の `PersistentIpcClient` は、`close()`（821〜823 行目）、`connect_and_hello()`（826〜883 行目）、および切断時に 1 回だけ再接続して `Hello` をやり直す `send()`（927〜955 行目）を持つ。
  同ファイル（50〜51 行目）の注記どおり、Windows の名前付きパイプ IPC は未実装である。
  [crates/voxid/src/engine/telemetry_shm.rs](../../crates/voxid/src/engine/telemetry_shm.rs)（153〜184 行目）の `init_header_and_slots` はライター初期化時に `epoch` をインクリメントして `write_seq` を `0` に戻す。
  同ファイルの `TelemetryShmReader::drain_into`（719〜770 行目）は、`epoch` または `engine_pid` の変化を検知するとマッピングを再オープンし、`last_seq` を `0` にリセットする。
- **既存 `voxid daemon` CLI と OS サービス定義の差異**:
  [crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs)（27〜49 行目）の `DaemonCommand` は `Install`、`Uninstall`、`Start`、`Stop`、`Status` を持つが、`Restart` サブコマンドはまだ存在しない。
  同ファイル（98〜113 行目）は `Install` と `Start` に対する Unix root 実行を `EXIT_NOPERM` で拒否する。
  [crates/voxid/src/daemon.rs](../../crates/voxid/src/daemon.rs)（114〜156 行目）の macOS `LaunchAgent` plist は `<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>` を設定するため、`IpcRequest::Shutdown` による正常終了（[engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L814-L817)）では `launchd` が自動再起動しない。
  Linux の `systemd --user` ユニット（[daemon.rs](../../crates/voxid/src/daemon.rs#L177-L203)）は `Restart=on-failure` を設定し、Windows タスク定義（[daemon.rs](../../crates/voxid/src/daemon.rs#L237-L278)）は `RestartOnFailure` を設定する。
  また、[daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs#L196-L206) の `Stop` の IPC 送信および（236〜274 行目）の `collect_daemon_status` は `#[cfg(unix)]` に限定されており、非 Unix（Windows）では `(false, None, None, None)` を返す。
- **`OS Mute` と録音状態の管理位置**:
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（3115〜3119 行目）の `restore_os_output_mute_on_exit` は GUI 終了時に `os_output_mute_guard` を復元するため、GUI プロセスを維持するデーモン再起動では `os_output_mute_guard` が破棄されない。
  録音状態は `self.state.audio_status.recording_active`（[app.rs](../../crates/voxid-gui/src/app.rs#L1901-L1917)）および `bridge.is_recording_active_for_quit(&self.state.audio_status)`（[ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) で定義される、`AttachedClient` では `IpcRequest::Status` の最新値を取得し失敗時のみキャッシュへフォールバックするヘルパー）で参照する。なお、既存の `bridge.is_runtime_recording_active()`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L6420-L6424)）は `AttachedClient` で常に `false` を返すため使用しない。
- **CI における Windows `system-tray` カバレッジ**:
  [.github/workflows/ci.yml](../../.github/workflows/ci.yml)（204〜220 行目）の `windows-test` ジョブ（`timeout-minutes: 5`）は `voxid` と `voxid-cli` のみを `cargo check` および `cargo test` しており、`voxid-gui --features system-tray` を検査しない。
  一方、[.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml)（68〜85 行目）はリリースと毎晩のスケジュール実行時に `windows-latest` を含む 4 ターゲットで `voxid-gui --features native-window,system-tray --release` と `--render-tray-preview` を実行する。
  [crates/voxid-gui/Cargo.toml](../../crates/voxid-gui/Cargo.toml)（18 行目、33 行目）は `system-tray = ["dep:tray-icon"]` を `native-window` から独立した feature として定義する。
- **未確認事項**:
  `windows-test` に `cargo check -p voxid-gui --features system-tray` を追加した際のビルド増分と、`timeout-minutes: 5` 以内に安定して収まるかは未確認である。
  また、再起動確認の最終的な UI 文言およびモーダル配置の詳細（[ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) が扱う終了確認ダイアログとは独立した `RestartConfirmationState` として分離し、`is_recording_active_for_quit` ヘルパーのみを共有する）は本 ADR 執筆時点で未確認である。

## 実装すること

### 1. デーモンライフサイクル状態の分離表示

[ADR 0164](0164-system-tray-menubar-status-and-bypass.md) の先頭行 `status_header`（オーディオエンジン状態）は変更せず、その直下に読み取り専用のデーモン状態行 `daemon_status_row`（選択不可）を追加する。
このように行を分離する理由は、エンジン自身の処理状態（`ACTIVE`、`BYPASSED`、`RECORDING`、`DEGRADED`、`DISCONNECTED`）と常駐プロセスの管理状態（`Running`、`Stopped`、`Restarting`、`Embedded`、`Disconnected`、`Error`）を独立に判別でき、[ADR 0164](0164-system-tray-menubar-status-and-bypass.md) `I3` のヘッダ書式と既存スナップショット互換を維持できるためである。

`DaemonLifecycleState` が取り得る 6 状態と表示ラベル、および `status_header` のアイコン状態との関係は次の表のとおりとする。
エラーメッセージや PID を含む場合でも、表示ラベルは必ず 1 行（改行なし）かつ安全に長さ上限（最大 64 文字、超過時は末尾 `...`）へ切り詰める。

| `DaemonLifecycleState` | `daemon_status_row` の表示ラベル | `daemon_connected` の扱い |
| --- | --- | --- |
| `Running { pid }` | `pid` が `Some(p)` なら `Daemon: Running (PID {p})`、`None` なら `Daemon: Running` | `true`（エンジン状態に応じて 5 アイコンを反映） |
| `Stopped` | `Daemon: Stopped` | `false`（[ADR 0164](0164-system-tray-menubar-status-and-bypass.md) の `Disconnected` アイコン） |
| `Restarting` | `Daemon: Restarting...` | `false`（再起動中は操作を抑止） |
| `Embedded` | `Daemon: Embedded` | インプロセスランタイム稼働中は `true` |
| `Disconnected` | `Daemon: Disconnected` | `false`（`Disconnected` アイコン） |
| `Error { message }` | `Daemon: Error` または `Daemon: Error: {truncated}` | `false`（`Disconnected` アイコン） |

`GuiEngineBridge` は `shut_down` とは独立に `daemon_lifecycle_state: DaemonLifecycleState` を保持し、起動時、IPC 応答成功時、`EngineError::NotRunning` 検知時、`EngineError::ProtocolMismatch` 検知時、および再起動の開始および完了時に状態を更新する。
あわせて、`GuiEngineBridge::is_connected(&self)` は `!self.shut_down && self.daemon_lifecycle_state.is_connected()` を返すように変更し、デーモン停止やクラッシュ後に `true` が残留する既存不具合を解消する。
これにより、外部でデーモンが停止またはクラッシュしても、トレイの `daemon_status_row` と `status_header` が実状態へ追従する。

### 2. メニュー項目 `Restart Daemon` の配置と有効条件

クイックメニューのセパレータ下部（`Quit GUI` の上）に `restart_daemon` 項目を追加する。
表示ラベルは通常時 `Restart Daemon`、再起動進行中は `Restarting Daemon...` とする。

`restart_daemon` の有効条件は、`RuntimeMode::AttachedClient` かつ `daemon_lifecycle_state` が `Restarting` 以外のとき（`Running`、`Stopped`、`Disconnected`、`Error`）のみ `true` とする。
`RuntimeMode::EmbeddedInGui`（現在の Windows を含む）および `RuntimeMode::WasmInProcess` では再起動対象の外部常駐デーモンが存在しないため、`restart_daemon_enabled` を `false` にして選択不可とする。
あわせて、`DaemonLifecycleState::Restarting` 中は `quit_gui_enabled` も `false` として、再起動遷移中の意図しないデタッチ競合を防ぐ。

### 3. 共通 `voxid daemon restart` CLI ヘルパーと OS 別手順

再起動手順は `voxid-gui` 内に重複実装せず、既存の [crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs) に `DaemonCommand::Restart` を追加して共通の正本とする。
GUI 側で `stop` と `start` を直接組み立てる案は、`launchd`、`systemd --user`、およびタスクスケジューラの分岐を二重保守する欠点がある。
一方、`voxid daemon restart` を正本とし、プラットフォーム別の計画組み立てを `crates/voxid/src/daemon.rs` の純粋関数に置けば、CLI とトレイの挙動および root 拒否規則（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) `I1`）が一致し、テストも容易になる。

`voxid daemon restart` は、まず Unix で `Privilege::Root` を `EXIT_NOPERM`（77）で拒否した上で、次の順序でグレースフル再起動を実行する。
1. IPC が到達可能であれば `IpcRequest::Shutdown` を送信し、デーモンを正常終了させて設定保存や終了処理を完了させる。
2. `engine.lock` / `engine.sock` の解放または旧 PID の終了を上限時間（既定 3 秒）まで短い間隔（25 ms）で待機する。
3. OS サービス定義が存在する場合はマネージャ経由で起動し、存在しない場合は `spawn_detached_daemon`（`--config <path> run --foreground`）でデタッチ起動する。
4. 新デーモンの `Hello` 応答と `IPC_PROTOCOL_VERSION` 一致を上限時間（既定 5 秒）まで待機し、一致しない場合は `protocol_mismatch` として非ゼロで終了する。

OS ごとのサービスマネージャ連携と現行実装の差異は次の表のとおりである。

| OS | サービス定義が存在する場合 | サービス定義がない場合 | 差異と注意点 |
| --- | --- | --- | --- |
| macOS (`LaunchAgent`) | `IpcRequest::Shutdown` で正常終了後、`launchctl kickstart -k gui/<uid>/com.voxid.engine`（未ロード時は `launchctl bootstrap`） | `IpcRequest::Shutdown` 待機後に `setsid` で `voxid --config <path> run --foreground` を起動 | `KeepAlive.SuccessfulExit = false` のため `Shutdown` だけでは自動復帰せず、明示的な `kickstart` / `bootstrap` が必須 |
| Linux (`systemd --user`) | `IpcRequest::Shutdown` 待機後に `systemctl --user restart voxid-engine.service` | `IpcRequest::Shutdown` 待機後に `setsid` で `voxid --config <path> run --foreground` を起動 | `systemctl --user restart` は停止済み状態からも起動可能だが、先んじた IPC `Shutdown` で安全に終了させる |
| Windows (`Task Scheduler`) | `schtasks /End /TN VoxidEngine`（稼働中のみ）後に `schtasks /Run /TN VoxidEngine` | `DETACHED_PROCESS \| CREATE_NO_WINDOW` で `voxid --config <path> run --foreground` を起動 | 名前付きパイプ IPC が未実装の間は GUI が `EmbeddedInGui` で動作し、トレイの `Restart Daemon` は無効化される |

なお、再起動前の `config.toml` 整合性を守るため、`voxid-gui` は `voxid daemon restart` を起動する前に必ず `flush_pending_save()` を実行する。
また、デーモン再起動中も `voxid-gui` プロセス自体は終了しないため、`os_output_mute_guard`（[app.rs](../../crates/voxid-gui/src/app.rs#L3115-L3119)）は保持され、`OS Mute` によるハウリング抑止状態は再起動を跨いで維持される。

### 4. 非ブロッキング実行、安全再接続、および `TelemetryShmReader` 世代リセット

トレイの `Restart Daemon` が呼ばれた際、GUI メインスレッドおよび `start_system_tray_loop`（100 ms 周期）を一切ブロックしない。
`dispatch_tray_action` は同期的に状態を `DaemonLifecycleState::Restarting` へ遷移させ、すでに `Restarting` であれば二重実行を拒否（`TrayDispatchOutcome::None`）する。
その後、バックグラウンドタスク（`cx.background_executor()` または専用ワーカースレッド）へ `DaemonRestartController` 経由の再起動処理と再接続プローブを委譲し、完了結果はチャネル経由で 100 ms ポーリングループが回収する。

再起動の開始時には、旧 `PersistentIpcClient` を `close()` して送信競合を避け、完了時の再接続では次の手順を踏む。
1. 新規に `PersistentIpcClient::connect_and_hello()` を実行し、`IPC_PROTOCOL_VERSION` の一致を検証する。
2. `protocol_mismatch` を検知した場合は `DaemonLifecycleState::Error { message }` へ遷移させ、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) `I2`/`I5` に従って `EmbeddedInGui` へは暗黙フォールバックしない。
3. 応答の `telemetry_shm_name` から `TelemetryShmReader::open_from_spec` を呼び出して旧リーダーを必ず置換し、`attached_telemetry_epoch` と `attached_telemetry_seq` を新リーダーの値（`last_epoch()`、`0`）へリセットする。
4. 共有メモリが開けない環境では `attached_telemetry_poll_enabled = true` に設定し、`attached_telemetry_epoch` と `attached_telemetry_seq` を `0` にリセットして `IpcRequest::PollTelemetry` フォールバックへ切り替える。
5. `IpcRequest::GetConfig` および `IpcRequest::Status` を取得して `self.config`、`self.config_revision`、および `self.state.audio_status` を同期し、`DaemonLifecycleState::Running { pid }` へ遷移させる。

再起動コマンドが失敗またはタイムアウトした場合は、GUI プロセスを落とさずに `DaemonLifecycleState::Error { message }` へ遷移させ、`Restart Daemon` を再有効化して利用者が再試行できるようにする。

### 5. 録音中の再起動ガード（[ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) 連携）

録音中（`bridge.is_recording_active_for_quit(&self.state.audio_status).0 == true`、または `bridge` 未接続時に `self.state.audio_status.recording_active == true`）に `Restart Daemon` が押された場合、即座にデーモンを停止してはならない。
代わりに `TrayDispatchOutcome::ConfirmRestartWhileRecording` を返し、メインウィンドウを表示および前面化した上で、再起動専用の `RestartConfirmationState` を用いて確認警告を提示する（[ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) の終了確認フローおよび `QuitGuardReason` とは状態管理を分離し、録音判定ヘルパー `is_recording_active_for_quit` のみを共有する）。
利用者が明示的に確認した場合（`confirm_restart_daemon()`）にのみ、第 4 節の非ブロッキング再起動処理を開始する。
非録音時は確認を挟まず即座にバックグラウンド再起動へ進む。

### 6. Windows `system-tray` CI ビルド検査の追加

[.github/workflows/ci.yml](../../.github/workflows/ci.yml) の `windows-test` ジョブに `cargo check -p voxid-gui --features system-tray` を追加することを提案範囲に含める。
これにより、毎晩の `release-and-nightly.yml` を待たずに、PR 時点で Windows 向けの `tray.rs`、`tray_native.rs`、および `daemon.rs` 整合性のコンパイル退行を検知できる。
ただし、`timeout-minutes: 5` 内に安定して収まるかは実装時に実測して判断し、超過する場合はタイムアウト調整または専用ジョブ分離を行う。

## 実装しないこと

- [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) の `TrayIconState`（5 状態）や SVG アセットの追加または変更（デーモン状態は専用テキスト行で分離表現する）。
- Windows 名前付きパイプ IPC の新規実装（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) の後続作業とし、それまで Windows では `Embedded` 表示と `Restart Daemon` 無効化に留める）。
- `Restart Daemon` 失敗時または `protocol_mismatch` 時の `RuntimeMode::EmbeddedInGui` への暗黙フォールバック。
- デーモン再起動に伴う `voxid-gui` プロセス自体の再起動や `os_output_mute_guard` の自動解除。
- 既存の `voxid daemon start`、`stop`、`status`、`install`、`uninstall` サブコマンドの破壊的変更。
- [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) で扱う `Cmd+Q` 終了経路および確認ダイアログ詳細デザインの重複定義。

## 型とデータ構造

`crates/voxid-gui/src/tray.rs` に次の定数、型、およびフィールドを追加または更新する。

```rust
pub const TRAY_MENU_ID_DAEMON_STATUS_ROW: &str = "daemon_status_row";
pub const TRAY_MENU_ID_RESTART_DAEMON: &str = "restart_daemon";

pub const TRAY_LABEL_RESTART_DAEMON: &str = "Restart Daemon";
pub const TRAY_LABEL_RESTARTING_DAEMON: &str = "Restarting Daemon...";

/// Lifecycle status of the resident audio daemon, displayed separately from
/// the audio engine's `TrayIconState` (ADR 0174).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonLifecycleState {
    Running { pid: Option<u32> },
    Stopped,
    Restarting,
    Embedded,
    Disconnected,
    Error { message: String },
}

impl DaemonLifecycleState {
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        matches!(self, Self::Running { .. } | Self::Embedded)
    }

    #[must_use]
    pub const fn can_restart(&self, runtime_mode: RuntimeMode) -> bool {
        matches!(runtime_mode, RuntimeMode::AttachedClient) && !matches!(self, Self::Restarting)
    }
}

/// Formats the single-line read-only daemon status row (max 64 chars for error suffix).
#[must_use]
pub fn format_daemon_status_row(state: &DaemonLifecycleState) -> String;
```

`TrayStatusInputs`、`TrayAction`、`TrayDispatchOutcome`、および `TrayMenuSnapshot` を次のように拡張する。

```rust
#[derive(Debug, Clone, Copy)]
pub struct TrayStatusInputs<'a> {
    pub daemon_connected: bool,
    pub daemon_lifecycle: &'a DaemonLifecycleState,
    pub degraded: bool,
    pub master_bypass: bool,
    pub os_muted: bool,
    pub window_visible: bool,
    pub runtime_mode: RuntimeMode,
    pub status: Option<&'a AudioEngineStatus>,
    pub cpu_usage_pct: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleMasterBypass,
    ToggleWindowVisibility,
    ToggleOsMute,
    RestartDaemon,
    QuitGuiKeepDaemon,
    StopEngineAndQuit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayDispatchOutcome {
    None,
    SetWindowVisible(bool),
    ConfirmRestartWhileRecording,
    RestartDaemonStarted,
    ShowQuitConfirmation,
    QuitGuiKeepDaemon,
    StopEngineAndQuit,
}

/// Restart-specific confirmation prompt state, decoupled from ADR 0175's quit dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartConfirmationState {
    pub recording_elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuSnapshot {
    pub icon_state: TrayIconState,
    pub header_label: String,
    pub daemon_status_label: String,
    pub master_bypass_checked: bool,
    pub os_mute_checked: bool,
    pub window_toggle_label: &'static str,
    pub restart_daemon_label: &'static str,
    pub restart_daemon_enabled: bool,
    pub quit_gui_enabled: bool,
}
```

`crates/voxid-gui/src/bridge.rs` には、テスト差し替え可能な再起動制御トレイトと再接続結果を定義する。

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonReconnectInfo {
    pub pid: Option<u32>,
    pub telemetry_shm_name: Option<String>,
    pub config_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonRestartOutcome {
    Restarted(DaemonReconnectInfo),
    ProtocolMismatch { expected: u32, actual: u32, message: String },
    Failed { message: String },
}

/// Abstract daemon restart runner so non-blocking lifecycle transitions can be
/// tested deterministically without invoking real OS service managers.
pub trait DaemonRestartController: Send + 'static {
    fn restart_and_wait(&self, config_path: &Path, runtime_dir: &Path) -> Result<(), String>;
}
```

`crates/voxid/src/daemon.rs` には、プラットフォーム別の再起動計画を表現する純粋型 `DaemonRestartStep` および計画関数 `plan_daemon_restart(kind, service_installed, service_path, voxid_bin, config_path)` を追加する。

## CLI の呼び出しとヘルプ

`crates/voxid-cli/src/daemon_cmd.rs` の `DaemonCommand` に `Restart` サブコマンドを追加する。

```text
voxid daemon restart
```

`voxid daemon restart --help` が表示する文面は次のとおりとする。

```text
Restart the resident audio daemon

Gracefully shuts down the running daemon if reachable, waits for lock/socket
release, starts it via the installed user-level service manager (or detached
process if no service is installed), and waits for IPC Hello readiness.
Refuses to run as root on Unix (exit 77).

Usage: voxid daemon restart

Options:
  -h, --help  Print help
```

`voxid daemon --help` の `Commands` 一覧にも `restart    Restart the resident audio daemon` を追加する。

## 不変条件

- `I1`: `format_daemon_status_row` は任意の `DaemonLifecycleState`（空文字、改行、または長大な `Error.message` を含む）に対してパニックせず、改行を含まない 1 行文字列を返し、`DaemonLifecycleState::Error` の付加文言を上限 64 文字以内（超過時は末尾 `...`）に収める。
- `I2`: `TrayMenuSnapshot::restart_daemon_enabled` は `runtime_mode == RuntimeMode::AttachedClient` かつ `daemon_lifecycle != DaemonLifecycleState::Restarting` のときだけ `true` になり、`quit_gui_enabled` は `daemon_lifecycle == DaemonLifecycleState::Restarting` のとき必ず `false` になる。
- `I3`: `recording_active == true` の状態で `TrayAction::RestartDaemon` が実行された場合、再起動処理は開始されず `DaemonLifecycleState::Restarting` へも遷移せず、`TrayDispatchOutcome::ConfirmRestartWhileRecording` が返る。
- `I4`: 非録音時（または明示確認後）の `RestartDaemon` は、再起動実行前に保留中の `config.toml` 保存をフラッシュし、すでに `Restarting` であれば二重実行せず、再起動中に `os_output_mute_guard` のミュート状態を解除しない。
- `I5`: 再起動完了後の再接続では `PersistentIpcClient` が新規に `Hello` 折衝を完了し、`TelemetryShmReader` の `last_seq` が `0` にリセットされて新 `epoch` へ追従し、`protocol_mismatch` 発生時は `RuntimeMode::EmbeddedInGui` へフォールバックせず `DaemonLifecycleState::Error` へ遷移する。
- `I6`: Unix において `voxid daemon restart` は `Privilege::Root` で実行された場合にファイルを変更せずプロセスを起動および停止せず `EXIT_NOPERM`（77）で終了する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Error { message: "" }` | `Daemon: Error` を返し改行を含まない | `I1` |
| `Error { message: "a\nb\nc" }`（改行を含む） | 改行を空白へ正規化した 1 行文字列を返す | `I1` |
| `Error { message: "x".repeat(200) }`（上限超過） | 付加文言が 64 文字以下（末尾 `...`）に切り詰められる | `I1` |
| `Running { pid: Some(1234) }` と `Running { pid: None }` | それぞれ `Daemon: Running (PID 1234)` と `Daemon: Running` を返す | `I1` |
| `AttachedClient` かつ `Running` / `Stopped` / `Disconnected` / `Error` | `restart_daemon_enabled == true`、`restart_daemon_label == "Restart Daemon"` | `I2` |
| `AttachedClient` かつ `Restarting` | `restart_daemon_enabled == false`、`quit_gui_enabled == false`、`restart_daemon_label == "Restarting Daemon..."` | `I2` |
| `EmbeddedInGui` または `WasmInProcess`（任意の `DaemonLifecycleState`） | `restart_daemon_enabled == false` | `I2` |
| `recording_active == true` で `TrayAction::RestartDaemon` | `ConfirmRestartWhileRecording` を返し、再起動コマンド呼び出し回数は `0` | `I3` |
| `pending_save == true` かつ `os_muted == true` で `RestartDaemon` 実行、続けて `Restarting` 中にもう一度 `RestartDaemon` | 保存フラッシュが 1 回実行され、再起動起動回数は `1` のまま、`os_muted` は `true` を維持する | `I4` |
| 再起動後に新デーモンが `epoch + 1` と `write_seq = 0` で起動 | `TelemetryShmReader` が再オープンされ、`last_seq == 0` となり新世代のバケットを受信する | `I5` |
| 再起動後の `Hello` が `protocol_mismatch` を返す | `DaemonLifecycleState::Error` へ遷移し、`mode() == RuntimeMode::AttachedClient` を維持する（`EmbeddedInGui` に変わらない） | `I5` |
| `Privilege::Root` で `voxid daemon restart` を呼ぶ | IPC `Shutdown` 送信やサービス操作を一切行わず終了コード `77` で終了する | `I6` |

## 受けいれ条件

本 ADR の受けいれ条件は、CI で成否が決まる自動検証条件（`A1`〜`A4`）と実機で確認する手動条件（`A5`）に分ける。

- `A1`（自動で確かめる条件、成否）: `cargo test -p voxid-gui` で 6 種の `DaemonLifecycleState` 表示整形（境界値含む）、`restart_daemon_enabled` / `quit_gui_enabled` 判定、および録音中ガードがパスする。
- `A2`（自動で確かめる条件、成否）: モック `DaemonRestartController` と実 IPC ソケット／共有メモリを用いた結合テストで、非ブロッキング再起動、`flush_pending_save`、二重実行抑止、`OS Mute` 維持、`TelemetryShmReader` 世代リセット、および `protocol_mismatch` 時の非フォールバックがパスする。
- `A3`（自動で確かめる条件、成否）: `cargo test -p voxid -p voxid-cli` で `plan_daemon_restart` の 3 OS 分岐および `voxid daemon restart` の root 拒否（`EXIT_NOPERM`）がパスする。
- `A4`（自動で確かめる条件、成否）: `.github/workflows/ci.yml` の `windows-test`（または分離ジョブ）で `cargo check -p voxid-gui --features system-tray` がパスし、`wasm32-unknown-unknown` ビルドが影響を受けない。
- `A5`（手動確認、自動判定の対象外）: macOS 実機（`LaunchAgent` あり／なしの両方）および Linux 実機（`systemd --user`）で、メニューバーから `Restart Daemon` を実行した際に GUI がフリーズせず `Daemon: Restarting...` → `Daemon: Running` へ遷移し、波形表示と音声ルーティングが復帰し、Windows 実機で `Daemon: Embedded` と `Restart Daemon` 無効化が表示されることを確認する。

## テスト設計

テスト関数名は `adr` スキルの規則に従い、`adr0174_i<番号>_<内容>` とする。

- `crates/voxid-gui/tests/adr0174_tray_daemon_status_and_restart.rs`（新規結合テスト）:
  - `adr0174_i1_a1_format_daemon_status_row_boundaries`: 全 6 状態、`pid` の有無、空エラー、改行入りエラー、200 文字超過エラーがパニックせず 1 行かつ上限 64 文字以内に整形されることを検証する（`I1, A1`）。
  - `adr0174_i2_a1_restart_and_quit_enablement_matrix`: `AttachedClient` / `EmbeddedInGui` / `WasmInProcess` と全 6 状態の直積で `restart_daemon_enabled`、`restart_daemon_label`、`quit_gui_enabled` を検証する（`I2, A1`）。
  - `adr0174_i3_a1_restart_while_recording_requests_confirmation`: `recording_active == true` で `TrayAction::RestartDaemon` を送ると `ConfirmRestartWhileRecording` が返り、コントローラの再起動呼び出し回数が `0` であることを検証する（`I3, A1`）。
  - `adr0174_i4_a2_restart_flushes_config_dedups_and_keeps_os_mute`: `pending_save == true` と `os_muted == true` の状態で `RestartDaemon` を連続 2 回送信し、保存フラッシュが実行され、起動回数が `1` に抑止され、`os_muted` が維持されることを検証する（`I4, A2`）。
  - `adr0174_i5_a2_restart_reconnects_hello_resets_shm_epoch_and_refuses_fallback`: テスト用 IPC サーバーと `TelemetryShmWriter` を再起動（`epoch + 1`、`write_seq = 0`）させた場合に `TelemetryShmReader` がリセットされ新世代バケットを受信すること、および `protocol_mismatch` 応答時に `DaemonLifecycleState::Error` へ遷移し `EmbeddedInGui` へフォールバックしないことを検証する（`I5, A2`）。
- `crates/voxid-cli/tests/adr0174_daemon_restart_cli.rs`（新規単体および結合テスト）:
  - `adr0174_i6_a3_daemon_restart_refuses_root`: `Privilege::Root` 注入時に `voxid daemon restart` が副作用なしで終了コード `77` を返すことを検証する（`I6, A3`）。
  - `adr0174_a3_plan_daemon_restart_cross_platform`: macOS（サービスあり／なし）、Linux（サービスあり／なし）、Windows（サービスあり／なし）の `plan_daemon_restart` 出力を検証する（`A3`）。
- 既存テスト追従:
  - `crates/voxid-gui/tests/adr0164_tray_snapshots.rs`（124〜134 行目、388〜421 行目）および `crates/voxid-gui/src/main.rs`（68〜76 行目）の `TrayStatusInputs` 構築へ `daemon_lifecycle` フィールドを渡す（既存の [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) 検証内容は維持する）。
- 手動確認（`A5`）:
  1. macOS（`LaunchAgent` 導入済み、および未導入のデタッチ起動）で `voxid-gui --features native-window,system-tray` を起動し、メニューバーに `Daemon: Running` が表示されることを確認する。
  2. `Restart Daemon` をクリックし、GUI が操作可能なまま `Daemon: Restarting...` から `Daemon: Running` へ復帰し、ライブ波形と `OS Mute` 状態が保持されることを確認する。
  3. 録音中に `Restart Daemon` をクリックし、即座に停止せず確認警告へ遷移することを確認する。
  4. Linux（`systemd --user`）で同様の再起動動作、Windows で `Daemon: Embedded` 表示および `Restart Daemon` 無効化を確認する。

## トレードオフ

メニュー内に `daemon_status_row` を追加してエンジン状態行と分離すると、メニュー縦幅が 1 行分増える。
しかし、オーディオ処理の劣化やバイパス状態と、常駐プロセス自体の生存、再起動、およびエラー状態を一目で区別でき、[ADR 0164](0164-system-tray-menubar-status-and-bypass.md) の既存ヘッダ書式と互換性を保てる利点が上回る。

また、再起動処理の正本を `voxid daemon restart` CLI サブコマンドへ集約すると、GUI から外部プロセス（`voxid`）を呼び出す必要があり、開発環境で `voxid` バイナリが隣に配置されていない場合は失敗する。
一方で、OS ごとのサービスマネージャ分岐や root 拒否規則を 1 か所に統一でき、ターミナル利用とメニューバー操作で同じ再起動保証を得られる。

最後に、`windows-test` CI ジョブへ `voxid-gui --features system-tray` の `cargo check` を追加すると CI 時間がわずかに増えるが、Windows でのトレイ関連コンパイル破損をリリース前夜ではなく PR 時点で即座に発見できる。

## 参考文献

- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0164: クロスプラットフォームのメニューバーとシステムトレイによる状態表示とバイパス切替](0164-system-tray-menubar-status-and-bypass.md)
- [ADR 0175: macOS の Cmd+Q 終了対応と録音中および送出中の確認ダイアログ](0175-macos-cmd-q-and-quit-confirmation.md)
- [crates/voxid-gui/src/tray.rs](../../crates/voxid-gui/src/tray.rs)
- [crates/voxid-gui/src/tray_native.rs](../../crates/voxid-gui/src/tray_native.rs)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [crates/voxid-gui/Cargo.toml](../../crates/voxid-gui/Cargo.toml)
- [crates/voxid-gui/tests/adr0164_tray_snapshots.rs](../../crates/voxid-gui/tests/adr0164_tray_snapshots.rs)
- [crates/voxid/src/daemon.rs](../../crates/voxid/src/daemon.rs)
- [crates/voxid/src/engine/ipc.rs](../../crates/voxid/src/engine/ipc.rs)
- [crates/voxid/src/engine/telemetry_shm.rs](../../crates/voxid/src/engine/telemetry_shm.rs)
- [crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs)
- [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
- [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml)
