# ADR 0220: self.bridge 不在時におけるトレイ Restart Daemon の非同期再接続対応

Status: superseded {"changes":[{"part":"実装すること / 1. 非同期ブリッジ再初期化ヘルパ `start_bridge_reinit` の共通化と全入口ガード","by":["docs/adr/0253-attach-automatically-when-late-daemon-answers.md"],"kind":"supplement","note":"手動の再接続は自動の接続を止めて始まり、つながると取り消しの履歴を消す。"},{"part":"実装しないこと（`self.bridge == None` で CLI を呼ばない項目）","by":["docs/adr/0255-force-restart-unresponsive-daemon.md"],"kind":"supplement","note":"利用者が強制の再起動を確認したときだけ、CLI を呼ぶ。"}],"depends":["docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0218-bootstrap-default-config-on-clean-install.md"]}

## 文脈

`voxid-gui` が起動時に外部常駐デーモンへの接続へ失敗して `self.bridge == None` となった状態では、メニューバーおよびシステムトレイに `Daemon: Disconnected` が表示されたまま `Restart Daemon` 操作も効かず復旧できなくなる問題が発生する。
実機では、macOS の権限確認プロンプト等により `voxid` デーモンの起動および IPC ソケット待ち受け完了までに 46 秒を要した事例があり、GUI 側の自動起動タイムアウト（5 秒）を超過した結果として `self.bridge == None` へ落ちる経路が確認されている。

本来、[ADR 0174](0174-tray-daemon-status-and-restart.md) は `DaemonLifecycleState::Disconnected` や `Error` の状態であってもトレイの `Restart Daemon` を押下可能にし、常駐デーモンの再起動と再接続を行える契約を定めている。
また、[ADR 0218](0218-bootstrap-default-config-on-clean-install.md) は `self.bridge == None` から UI スレッドを止めずに復旧するための非同期ブリッジ再初期化機構（`bridge_config_path`、`bridge_runtime_dir`、`bridge_attach_policy`、`bridge_reinit_op_id`、`bridge_reinit_rx`、および `poll_bridge_reinit`）を導入している。
しかし、現行コードは `self.bridge == None` 時のトレイ状態投影、再起動ディスパッチ、およびトレイポーリングループを [ADR 0218](0218-bootstrap-default-config-on-clean-install.md) の再初期化機構と接続していないため、トレイからの復旧導線が機能しない。

本 ADR では、[ADR 0218](0218-bootstrap-default-config-on-clean-install.md) で導入された非同期再初期化機構を単一の正本として再利用し、`self.bridge == None` 状態でもトレイの `Restart Daemon` から安全かつ非ブロッキングに再接続または起動を行える設計を定める。
あわせて、`config.toml` を自動作成しない原則（[ADR 0218](0218-bootstrap-default-config-on-clean-install.md)）と既存 UI 密度ルール（[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)、新規 UI 要素追加 0 件）を維持しつつ、権限待ち等で既に起動中の `voxid` が存在する場合の競合抑止とスコープ境界を明確にする。

## 調査した事項

`main`（コミット `482393b`）のソースコードおよび [ADR 0174](0174-tray-daemon-status-and-restart.md) と [ADR 0218](0218-bootstrap-default-config-on-clean-install.md) を照合し、以下の事実を確認した。
なお、本 ADR 作成時点の `.worktrees/adr-proposals` には `main` 上の一部変更（[ADR 0218](0218-bootstrap-default-config-on-clean-install.md) を含む）が存在しないため、ソースコードへの相対リンクと行番号はすべて `main`（`482393b`）を基準として記述している。

### 1. 46 秒起動遅延時に `self.bridge == None` へ落ちる経路と既起動デーモンとの競合

`voxid-gui` の標準起動経路は、既定の接続ポリシーでデーモンを起動したあと固定 5 秒でタイムアウトする。
[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L121-L129) と [main](../../crates/voxid-gui/src/main.rs#L573) は `DaemonAttachPolicy::AttachOrAutoStart`（[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L7-L15)）で `VoxidApp::new_with_config_and_policy` を呼び出す。
続いて [crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L235-L247) の `startup_with_policy` は `autostart_timeout = Duration::from_secs(5)` を渡して `prepare_with_policy_and_spawner`（[315-392 行目](../../crates/voxid-gui/src/bridge/startup.rs#L315-L392)）を実行し、`config.toml` が存在する状態で既存ソケットが未応答（`try_attach_daemon` が `Ok(None)`）であれば `spawn_default_detached_daemon` を起動して 5 秒間待機する。

一方、デーモン本体 `voxid run`（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L246-L566)）は、設定読み込み後に権限状態の確認、排他ロック取得、IPC バインド、音声ドライバ開始の順に初期化を進める。
具体的には、`collect_status`（[257-263 行目](../../crates/voxid-cli/src/engine_cmd.rs#L257-L263)、macOS の TCC 権限状態確認を含む）、`RuntimeLock::acquire(&runtime_dir)`（[273 行目](../../crates/voxid-cli/src/engine_cmd.rs#L273)）、`IpcServer::bind(&sock_path)`（[275 行目](../../crates/voxid-cli/src/engine_cmd.rs#L275)）、`io_driver.start_with_config_and_fallback`（[382 行目](../../crates/voxid-cli/src/engine_cmd.rs#L382)）を順に終えたあと、`server.poll`（[566 行目](../../crates/voxid-cli/src/engine_cmd.rs#L566)）で初めて `IpcRequest::Hello` に応答する。
そのため、macOS の権限確認プロンプト応答待ち等で起動に 5 秒を超過（例: 46 秒）すると、`try_attach_daemon`（[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L174)）が `EngineError::NotRunning` を受け続けて 5 秒で打ち切られ、[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L1294-L1297) で `self.bridge = None` となる。

この状態から再接続を試みる際は、既起動デーモンの保持する排他ロック `engine.lock` と、新規デーモン起動との衝突に注意が要る。
[crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs#L76-L101) の `RuntimeLock::acquire` は、別プロセスが `<runtime_dir>/engine.lock` を保持している場合に `TryLockError::WouldBlock` から `EngineError::AlreadyRunning`（`"audio engine is already running"`、[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L163)）を返す。
また、`AttachOrAutoStartWithFallback` ポリシーや `startup_inner`（[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L375-L382)、[551 行目](../../crates/voxid-gui/src/bridge/startup.rs#L551)）では、`try_attach_daemon` 失敗後に `prepare_embedded_inner`（[566 行目](../../crates/voxid-gui/src/bridge/startup.rs#L566)）が `RuntimeLock::acquire` を呼ぶため、先行デーモンが権限待ちでロック保持中かつ `engine.sock` 未応答であると `EngineError::AlreadyRunning` を返す。
なお、`voxid daemon restart` CLI（[crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs#L298-L474)）は無条件で `SendIpcShutdown` のあと新規起動を行うため、既に起動完了したデーモンへの再接続時には不要な再停止を招き、`engine.sock` 未バインド時には `SendIpcShutdown` が空振りして後続の起動処理と競合する。

### 2. トレイメニューの有効条件と状態投影の乖離

`tray.rs` の純粋スナップショット投影関数自体は、[ADR 0174](0174-tray-daemon-status-and-restart.md) の契約どおり `AttachedClient` かつ `Restarting` 以外の状態で `Restart Daemon` を有効にしている。
[crates/voxid-gui/src/tray.rs](../../crates/voxid-gui/src/tray.rs#L48-L51) の `DaemonLifecycleState::can_restart` は `matches!(runtime_mode, RuntimeMode::AttachedClient) && !matches!(self, Self::Restarting)` を返し、[build_tray_menu_snapshot](../../crates/voxid-gui/src/tray.rs#L276-L310) の 285〜291 行目がその戻り値を `restart_daemon_enabled` へ設定し、`Restarting` 中のみラベルを `TRAY_LABEL_RESTARTING_DAEMON`（`"Restarting Daemon..."`、[23 行目](../../crates/voxid-gui/src/tray.rs#L23)）へ切り替える。

しかし、`VoxidApp::tray_status_inputs` は `self.bridge == None` の場合に実ポリシーや再初期化進行状態を無視して `EmbeddedInGui` かつ `Disconnected` を返している。
[crates/voxid-gui/src/app/tray_controller.rs](../../crates/voxid-gui/src/app/tray_controller.rs#L40-L52) の 47〜51 行目は `self.bridge` が `None` のとき一律で `(false, RuntimeMode::EmbeddedInGui, &DaemonLifecycleState::Disconnected)` を返すため、`AttachOrAutoStart` 起動失敗後であっても `can_restart(RuntimeMode::EmbeddedInGui)` が `false` になり、トレイの `Restart Daemon` 項目（[crates/voxid-gui/src/tray_native.rs](../../crates/voxid-gui/src/tray_native.rs#L73-L78)、[199-201 行目](../../crates/voxid-gui/src/tray_native.rs#L199-L201)）が常に無効化される。
さらに、`self.bridge_reinit_op_id.is_some()` の間も `DaemonLifecycleState::Restarting` を返さないため、非同期再接続の進行中表示へ切り替わらない。

### 3. 再起動ディスパッチ、既存再初期化機構、およびトレイポーリングの欠落

トレイの `Restart Daemon` クリックと診断モーダルの `RestartDaemon` の双方から呼ばれる共通入口は、`self.bridge == None` 時に無操作で終了している。
[crates/voxid-gui/src/app/tray_controller.rs](../../crates/voxid-gui/src/app/tray_controller.rs#L367) は `TrayAction::RestartDaemon` に対して `self.request_daemon_restart()` を呼び、[crates/voxid-gui/src/app/views/degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L136-L158) の `request_daemon_restart` は 137〜139 行目で `let Some(bridge) = &self.bridge else { return TrayDispatchOutcome::None; };` を返している。
同様に、[crates/voxid-gui/src/app/tray_controller.rs](../../crates/voxid-gui/src/app/tray_controller.rs#L112-L127) の `start_daemon_restart_now` も `self.bridge` が `None` なら `false` を返すため、`confirm_restart_daemon`（[130-136 行目](../../crates/voxid-gui/src/app/tray_controller.rs#L130-L136)）も機能しない。
なお、メインのトレイイベントループ（[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L620-L663)）は `TrayDispatchOutcome::RestartDaemonStarted` 時に無操作、`ConfirmRestartWhileRecording` 時に `apply_tray_resident_show` でウィンドウを再表示する実装を既に備えている。

一方、[ADR 0218](0218-bootstrap-default-config-on-clean-install.md) によって `VoxidApp` には再接続に必要な接続情報と完了回収処理が既に備わっている。
[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L321-L332) は `bridge_config_path`、`bridge_runtime_dir`、`bridge_explicit_isolated_shm`、`bridge_attach_policy`、`bridge_reinit_op_id`、および `bridge_reinit_rx` を保持し、[1905-2044 行目](../../crates/voxid-gui/src/app/mod.rs#L1905-L2044) の `is_bridge_reinit_in_progress`、`apply_reinitialized_bridge`、および `poll_bridge_reinit` が非同期再初期化の回収と UI 状態同期を完結させている。
ただし、非同期開始処理は [crates/voxid-gui/src/app/views/degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L367-L446) の `DegradedAction::RetryAudioIo` 内に直接書かれており、共通ヘルパとして切り出されていない。
加えて、100 ms 周期の `poll_tray_backend`（[crates/voxid-gui/src/app/tray_controller.rs](../../crates/voxid-gui/src/app/tray_controller.rs#L400-L425)、408 行目）およびウィンドウ非表示時の `tick_ui`（[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L2075-L2080)）はいずれも `poll_daemon_restart()` だけを呼んでおり、`poll_bridge_reinit()` を呼ばないため、ウィンドウ非表示中やトレイポーリング単体では再初期化完了を回収できない。

## 実装すること

本 ADR では、[ADR 0218](0218-bootstrap-default-config-on-clean-install.md) の非同期再初期化機構を共通ヘルパ `VoxidApp::start_bridge_reinit` として切り出し、`self.bridge == None` 時のトレイ `Restart Daemon` と状態投影を接続する以下の 5 つの事項を実装する。

### 1. 非同期ブリッジ再初期化ヘルパ `start_bridge_reinit` の共通化と全入口ガード

[crates/voxid-gui/src/app/views/degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L367-L446) の `DegradedAction::RetryAudioIo` 内にインライン配置されている再初期化起動処理を、[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs) の単一メソッド `VoxidApp::start_bridge_reinit(&mut self, active_action: Option<DegradedAction>, in_progress_message: Option<&str>) -> bool` へ抽出する。
非 `wasm` 環境（`#[cfg(not(target_family = "wasm"))]`）では、`self.is_bridge_reinit_in_progress()` が真なら即座に `false` を返して二重発火を抑止し、未実行なら `LoadingTracker` へ操作を登録して `self.bridge_reinit_op_id` と `self.bridge_reinit_rx` を設定し、バックグラウンドスレッド（本番時は `prepare_reinit` または `prepare_reinit_with_policy`、テスト時は注入された spawner）で再初期化を実行する。
一方 `wasm` 環境（[crates/voxid-gui/src/app/views/degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L421-L445)）では `bridge_reinit_op_id` と `bridge_reinit_rx` を持たないため、`#[cfg(target_family = "wasm")]` の同期分岐として切り分けて `GuiEngineBridge::new_wasm(VoxidConfig::default())` を即座に実行し、成功時は `apply_reinitialized_bridge` を呼び、失敗時は `self.last_error` を更新して同期完了させる。
いずれの環境でも、`active_action` と `in_progress_message` が指定された場合（診断モーダルからの起動時）のみ `degraded_diagnosis_modal.active_action` と `DegradedRecoveryFeedback::InProgress`（`wasm` の同期成功時は `finalize_degraded_recovery_action`、同期失敗時は `DegradedRecoveryFeedback::Failed`）を更新し、トレイメニューからの起動（`None` かつモーダル閉鎖中）では診断モーダルを開いたり `active_action` と `feedback` を汚染したりしない。
なお、この経路でも `config.toml` の自動作成や初期化は一切行わない（[ADR 0218](0218-bootstrap-default-config-on-clean-install.md) `I1` を維持する）。

続いて、`self.bridge == None` 時の `request_daemon_restart`（[crates/voxid-gui/src/app/views/degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L136-L158)）と `start_daemon_restart_now`（[crates/voxid-gui/src/app/tray_controller.rs](../../crates/voxid-gui/src/app/tray_controller.rs#L112-L127)）を次のように拡張する。
`confirm_restart_daemon`（[crates/voxid-gui/src/app/tray_controller.rs](../../crates/voxid-gui/src/app/tray_controller.rs#L130-L136)、135 行目）および `BridgeEffect::StartDaemonRestart`（[crates/voxid-gui/src/app/actions.rs](../../crates/voxid-gui/src/app/actions.rs#L204)）は `request_daemon_restart` を経由せず `start_daemon_restart_now` を直接呼ぶため、`self.bridge == None` 時の有効条件と二重発火ガードは `start_daemon_restart_now` 内にも配置する。

1. `self.bridge` が `Some(bridge)` の場合は従来どおり [ADR 0174](0174-tray-daemon-status-and-restart.md) の `bridge.begin_daemon_restart()`（`voxid daemon restart` CLI 経由のグレースフル再起動）を実行する。
2. `self.bridge` が `None` の場合、`request_daemon_restart` はまず `self.disconnected_runtime_mode() == RuntimeMode::AttachedClient` かつ `!self.is_bridge_reinit_in_progress()` を検査し、条件を満たさなければ `TrayDispatchOutcome::None` を返す。
3. 条件を満たす場合、`request_daemon_restart` は `self.quit_guard_context()`（[crates/voxid-gui/src/app/tray_controller.rs](../../crates/voxid-gui/src/app/tray_controller.rs#L164-L178)）と同様に `self.state.audio_status.recording_active` を確認し、録音中であれば `RestartConfirmationState` を設定して `restore_window_from_hidden()` を呼び、`TrayDispatchOutcome::ConfirmRestartWhileRecording` を返す。
4. `start_daemon_restart_now` は、`self.bridge == None` の先頭で `self.disconnected_runtime_mode() == RuntimeMode::AttachedClient && !self.is_bridge_reinit_in_progress()` を再検査し、非該当時は `false` を返す。条件を満たす場合のみ `start_bridge_reinit(None, None)` を起動してその結果（`bool`）を返し、`request_daemon_restart` は `true` が返ったら `TrayDispatchOutcome::RestartDaemonStarted` を返す（`DegradedAction::RestartDaemon` から呼ばれた場合のみ [degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L464-L473) が `active_action` と `InProgress` を設定し、失敗時は `disconnected_daemon_lifecycle` の `Error` メッセージも参照して `Failed` へ反映する）。

テストで共有の `default_runtime_dir()`（[crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs#L34-L51)）および共有 SHM を汚さず、かつ実デーモンのプロセス起動を避けるため、`VoxidApp` にテスト用コンストラクタ `new_with_config_and_runtime_dir_and_policy_for_test` を用意し、独立した `runtime_dir`、`RuntimeLock`、およびテスト用 spawner を隔離して注入できるようにする。

### 2. トレイ状態投影（`Restarting` / `Running` / `Embedded` / `Error`）とボタン有効条件の整合

`VoxidApp`（[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L320-L333)）に、`self.bridge == None` の間の直近トレイ状態を保持する `disconnected_daemon_lifecycle: crate::tray::DaemonLifecycleState`（初期値 `DaemonLifecycleState::Disconnected`）を追加する。
あわせて、`self.bridge == None` 時に起動ポリシーから想定モードを返す純粋メソッド `disconnected_runtime_mode(&self) -> RuntimeMode` を設ける。
このメソッドは、`wasm32` 環境では `RuntimeMode::WasmInProcess`、非 Unix（Windows 等）および Unix でも `self.bridge_explicit_isolated_shm == true` または `self.bridge_attach_policy == Some(DaemonAttachPolicy::EmbeddedOnly)` のときは `RuntimeMode::EmbeddedInGui` を返し、それ以外の Unix（標準の `AttachOrAutoStart`、`AttachOrAutoStartWithFallback`、および未指定 `None`）では `RuntimeMode::AttachedClient` を返す。

[crates/voxid-gui/src/app/tray_controller.rs](../../crates/voxid-gui/src/app/tray_controller.rs#L40-L52) の `tray_status_inputs(&self)` は、`self.bridge` が `None` のとき次のように投影を切り替える。
`daemon_connected` は `false`、`runtime_mode` は `self.disconnected_runtime_mode()` とする。
`daemon_lifecycle` は、`self.is_bridge_reinit_in_progress()`（`self.bridge_reinit_op_id.is_some()` 等）が真の間は `&DaemonLifecycleState::Restarting` を返し、それ以外のときは `&self.disconnected_daemon_lifecycle` を返す。
この変更により、[crates/voxid-gui/src/tray.rs](../../crates/voxid-gui/src/tray.rs#L49-L51) の `DaemonLifecycleState::can_restart` と [291 行目](../../crates/voxid-gui/src/tray.rs#L291) の `build_tray_menu_snapshot` を改変せず（[ADR 0174](0174-tray-daemon-status-and-restart.md) `I2` を維持したまま）、`self.bridge == None` かつ再初期化停止中に `Restart Daemon` が有効になり、再初期化中は `"Daemon: Restarting..."` と `"Restarting Daemon..."`（選択不可）へ切り替わって二重発火を防ぐ。

完了結果の回収（[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L2002-L2044) の `poll_bridge_reinit`）では、モーダル閉鎖中に `feedback` を無条件上書きしないよう `poll_daemon_restart`（[crates/voxid-gui/src/app/tray_controller.rs](../../crates/voxid-gui/src/app/tray_controller.rs#L89-L108)）と同じガードを入れる。
すなわち、`let should_update_modal = self.degraded_diagnosis_modal.open || self.degraded_diagnosis_modal.active_action.is_some();` を先に評価した上で結果を処理する。
成功時（`Ok(prepared)`）は、`self.disconnected_daemon_lifecycle = DaemonLifecycleState::Disconnected` へ戻して `apply_reinitialized_bridge` により `self.bridge = Some(new_bridge)` を設定し、トレイ表示を `new_bridge.daemon_lifecycle_state()`（`Daemon: Running (PID ...)`、`Daemon: Running`、または `Daemon: Embedded`）へ遷移させた上で、`should_update_modal` が真のときのみ `finalize_degraded_recovery_action` を呼ぶ。
失敗時（`Err(detail)` またはチャネル切断）は、`self.degraded_diagnosis_modal.active_action = None`、`self.last_error = Some(detail.clone())`、および `self.disconnected_daemon_lifecycle = DaemonLifecycleState::Error { message: detail.clone() }` を設定して `Daemon: Error: ...` へ遷移させ、`can_restart(RuntimeMode::AttachedClient)` が再び `true` になることで利用者がトレイから再試行できるようにし、`should_update_modal` が真のときのみ `self.degraded_diagnosis_modal.feedback = Some(DegradedRecoveryFeedback::Failed { ... })` を更新する。
さらに、`poll_tray_backend`（[crates/voxid-gui/src/app/tray_controller.rs](../../crates/voxid-gui/src/app/tray_controller.rs#L408)）およびウィンドウ非表示時の `tick_ui`（[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L2075-L2080)）でも `self.poll_bridge_reinit()` を呼び出し、ウィンドウを閉じている間やトレイポーリングループ単体でも再初期化の完了が遅延なくトレイスナップショットへ反映されるようにする。

### 3. 権限待ち等で既に起動中のデーモンへの対応とスコープ切り分け

`self.bridge == None` からの `Restart Daemon` では、`voxid daemon restart` CLI ではなく `prepare_reinit_with_policy`（または `prepare_reinit`）による再接続優先フローを呼び分ける（[ADR 0174](0174-tray-daemon-status-and-restart.md) の CLI 正本に対する `bridge == None` 時の例外経路とする）。
`prepare_with_policy_and_spawner`（[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L336-L389)）は先頭で `try_attach_daemon(&socket_path, false, &config)?` を実行するため、46 秒遅延の後で先行デーモンが既に `engine.sock` をバインドして応答可能になっていれば、追加プロセスを起動せず既存の稼働中デーモンへ `AttachedClient` として即座に接続できる。

一方、既存 `engine.sock` がまだ応答せず、かつ `config_exists == true` の場合に、`voxid` が権限プロンプト待ちや初期化途中で `<runtime_dir>/engine.lock` を既に保持している場合がある。
重複デーモン起動によるエラーや無用なプロセス生成を避けるため、[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L349-L365) の `spawn_daemon` 呼び出し前に、非破壊ロック検査ヘルパー `is_runtime_lock_held(runtime_dir: &Path) -> bool` を追加する。
このヘルパーは `OpenOptions::new().read(true).create(false).open(&lock_path)` で既存の `engine.lock` を読み取り専用かつ非作成で開き、`try_lock()` が `Err(TryLockError::WouldBlock)` を返した場合のみ `true` を返す（`NotFound`、ロック取得成功、およびその他のエラーでは `false` を返し、取得した `File` はスコープ終了で即解放する）。
`is_runtime_lock_held(&runtime_dir)` が `true` のときは、先行するデーモンが既にロックを保持して初期化進行中であるため `spawn_daemon` を呼ばず、そのまま `autostart_timeout`（5 秒）だけ `try_attach_daemon` で `engine.sock` の応答を待つ。
5 秒以内に先行デーモンが `engine.sock` で `Hello` に応答すればそのまま `AttachedClient` として接続し、5 秒経っても未応答のままタイムアウトした場合は `is_runtime_lock_held(&runtime_dir)` を再確認する。
タイムアウト時点で依然として `is_runtime_lock_held(&runtime_dir)` が `true` であれば、`AttachOrAutoStartWithFallback` であっても `EmbeddedInGui` へ逃がさず `Err(EngineError::AlreadyRunning)`（[145 行目](../../crates/voxid/src/engine/mod.rs#L145)、`"audio engine is already running"` は [163 行目](../../crates/voxid/src/engine/mod.rs#L163)）を返して `DaemonLifecycleState::Error` へ遷移させる。
対照的に、`autostart_timeout` の待機中に先行プロセスがソケットを開けずに終了してロックが解放されていた場合（タイムアウト時の再確認が `false`）は `Err(EngineError::NotRunning)` を返し、`AttachOrAutoStart` では次回再試行で新規起動できるようにしつつ `AttachOrAutoStartWithFallback` では既存のフォールバック分岐へ進める。

### 4. `ADR 0201` 増築防止チェック

本 ADR による GUI およびトレイの UI 要素の追加は **0 件** とする。
既存のトレイメニュー項目 `TRAY_MENU_ID_DAEMON_STATUS_ROW` と `TRAY_MENU_ID_RESTART_DAEMON`、および既存の診断モーダル状態のみを再利用し、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の常時表示密度上限を変更しない。

### 5. 既存 ADR の `superseded` 予定と `docs/specifications.md` の更新

本 ADR の実装 PR 時に、次の既存 ADR ステータス行および [docs/specifications.md](../../docs/specifications.md) を更新する（本提案時点では既存 ADR と仕様書を変更しない）。

| 対象 ADR | 現ステータス（`main`） | 変更予定と対象 `part` | 維持する契約 |
| --- | --- | --- | --- |
| [ADR 0174](0174-tray-daemon-status-and-restart.md) | `accepted` | 本 ADR 採択時に `superseded-pending`、実装完了時に `superseded` 予定（`changes` 配列へ `kind: "supplement"` で追加。対象: `実装すること / 3. 共通 voxid daemon restart CLI ヘルパーと OS 別手順` の `self.bridge == None` 時に `voxid daemon restart` CLI へ寄せず `start_bridge_reinit` へ迂回する例外、および `self.bridge == None` 時の `disconnected_runtime_mode()` による状態投影） | `DaemonLifecycleState` と `can_restart` 契約（`I2`）、`self.bridge == Some(...)` 時の `voxid daemon restart` CLI 正本、録音中確認（`I3`）、`flush_pending_save` と `os_output_mute_guard` 保持（`I4`）、および再接続時の `Hello` と `TelemetryShmReader` リセット（`I5`） |
| [ADR 0218](0218-bootstrap-default-config-on-clean-install.md) | `accepted-pending` | 変更不要（本 ADR は [ADR 0218](0218-bootstrap-default-config-on-clean-install.md) の `RetryAudioIo` インライン処理を `start_bridge_reinit` へ共通抽出し、モーダル閉鎖中ガード、トレイ回収経路、および `is_runtime_lock_held` による重複 `spawn_daemon` 抑止を補完する） | `config.toml` 非自動作成（`I1`）、OS サービス定義の `PathState` / `ConditionPathExists`（`I2`）、クリーン起動時の `EmbeddedInGui` 初期化（`I3`）、および非同期再初期化機構（`I5`） |

あわせて、[docs/specifications.md](../../docs/specifications.md) は **更新要** と判定し、実装 PR 時に以下の 2 箇所を更新して本 ADR へのリンクを添える。

- [docs/specifications.md](../../docs/specifications.md#L288)（288 行目）: `bridge == None` 時の非同期復旧手段として `RetryAudioIo` に加えトレイと診断モーダルの `Restart Daemon` からも共通の `start_bridge_reinit` で再接続すること、および `engine.lock` 保持中は重複 `spawn_daemon` を抑止することを追記する。
- [docs/specifications.md](../../docs/specifications.md#L457-L458)（457〜458 行目）: `self.bridge == None` 時でも接続ポリシーから想定する `RuntimeMode` を投影して `Restart Daemon` を有効化すること、`self.bridge == None` 時は `voxid daemon restart` CLI ではなく `start_bridge_reinit` による再接続優先フローを用いる例外経路、および `poll_tray_backend` と非表示時 `tick_ui` で `poll_bridge_reinit` を回収することを追記する。

## 実装しないこと

- `config.toml` の自動生成、初期化、修復、および上書き処理（[ADR 0218](0218-bootstrap-default-config-on-clean-install.md) の原則を維持）。
- `self.bridge == None` 時における `voxid daemon restart` CLI の直接呼び出し（[ADR 0174](0174-tray-daemon-status-and-restart.md) の CLI 正本に対する例外として、未接続状態からの不要な `IpcRequest::Shutdown` 送信と二重起動競合を避け、再接続優先の `start_bridge_reinit` を用いる）。
- `GuiEngineBridge::startup_with_policy` の `autostart_timeout`（5 秒）の大幅延長（起動時の UI ブロックを広げず、タイムアウト後のトレイおよび診断モーダルからの非同期再接続で回復させる）。
- `voxid run` デーモン本体（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)）の起動順序変更および TCC 権限プロンプト挙動の改修（別課題として切り分ける）。
- 新規トレイメニュー項目、新規メニューバーボタン、または新規モーダル UI 要素の追加（[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) に従い新規 UI 要素 0 件）。
- Windows 名前付きパイプ IPC の新規実装（Windows の `disconnected_runtime_mode()` は `EmbeddedInGui` を維持し、`Restart Daemon` 無効化を保つ）。

## 型とデータ構造

`crates/voxid-gui/src/tray.rs` の公開型（`DaemonLifecycleState`、`TrayStatusInputs`、`TrayMenuSnapshot`、`TrayAction`、`TrayDispatchOutcome`）は変更しない。
[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs) の `VoxidApp` に `disconnected_daemon_lifecycle` フィールド、テスト用コンストラクタ `new_with_config_and_runtime_dir_and_policy_for_test`、テスト用 spawner 差し替えフック（本番既定は `spawn_default_detached_daemon`）、ならびに `start_bridge_reinit` と `disconnected_runtime_mode` ヘルパを追加する。

```rust
pub struct VoxidApp {
    // ... existing fields (root ADR 0218) ...
    pub(crate) bridge: Option<GuiEngineBridge>,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    bridge_config_path: PathBuf,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    bridge_runtime_dir: PathBuf,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    bridge_explicit_isolated_shm: bool,
    #[cfg(all(unix, not(target_family = "wasm")))]
    bridge_attach_policy: Option<crate::bridge::DaemonAttachPolicy>,
    pub bridge_reinit_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    pub(crate) bridge_reinit_rx:
        Option<std::sync::mpsc::Receiver<Result<crate::bridge::PreparedBridgeReinit, String>>>,
    disconnected_daemon_lifecycle: crate::tray::DaemonLifecycleState,
    #[cfg(all(unix, not(target_family = "wasm")))]
    bridge_reinit_spawner: Option<fn(&Path, &Path) -> Result<(), voxid::engine::EngineError>>,
}
```

[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs) には、モジュール内ヘルパ `is_runtime_lock_held(runtime_dir: &Path) -> bool` と、テストから spawner を注入できる `prepare_reinit_with_policy_and_spawner` を追加する。

## 不変条件

- `I1`: `self.bridge == None` の `VoxidApp` において、`disconnected_runtime_mode() == RuntimeMode::AttachedClient` かつ再初期化進行中でないとき `tray_menu_snapshot().restart_daemon_enabled` は `true` になり、`EmbeddedOnly` / `Windows` / `WasmInProcess` / `bridge_explicit_isolated_shm == true` / 再初期化進行中（`bridge_reinit_op_id.is_some()`）のときは `false` になる。
- `I2`: `self.bridge == None` かつ非録音時に `TrayAction::RestartDaemon`（または `DegradedAction::RestartDaemon`）が実行された場合、UI スレッドをブロックせず `self.bridge_reinit_op_id.is_some()` となり、トレイ表示は `Daemon: Restarting...`（`restart_daemon_label == "Restarting Daemon..."`、`restart_daemon_enabled == false`）へ遷移し、進行中の再度の `RestartDaemon`、`confirm_restart_daemon()`、`BridgeEffect::StartDaemonRestart`、および `RetryAudioIo` は抑止される。
- `I3`: `poll_bridge_reinit`（`tick_loading`、`poll_tray_backend`、および非表示時 `tick_ui` から呼ばれる）の完了後、成功時は `self.bridge.is_some()` とともにトレイ状態が `Daemon: Running...`（`AttachedClient`）または `Daemon: Embedded`（`EmbeddedInGui`）へ遷移し、失敗時は `self.bridge == None` のまま `DaemonLifecycleState::Error { message }`（`Daemon: Error: ...`）へ遷移して `restart_daemon_enabled == true` へ復帰する。いずれの場合も、診断モーダルが閉じており `active_action == None` のときは `degraded_diagnosis_modal.feedback` を上書きしない。
- `I4`: `self.bridge == None` からの `RestartDaemon` の開始、成功、および失敗のいずれの経路でも、`config.toml` およびその親ディレクトリが存在しない場合はファイルを一切新規作成せず、一方 `recording_active == true` のときは即時再初期化を開始せず `TrayDispatchOutcome::ConfirmRestartWhileRecording` を返して `confirm_restart_daemon()` 後のみ開始する。
- `I5`: `GuiEngineBridge::prepare_with_policy_and_spawner` は、`try_attach_daemon` が `Ok(None)` かつ `config_exists == true` のとき、`<runtime_dir>/engine.lock` が既に他プロセスにロック保持中であれば重複 `spawn_daemon` を呼ばずに `autostart_timeout` だけソケット応答を待機し、時間内に応答があれば `AttachedClient` を返し、タイムアウト時点で依然ロック保持中なら `Err(EngineError::AlreadyRunning)` を返し、待機中にロックが解放されていた場合は `Err(EngineError::NotRunning)` を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `self.bridge == None`、Unix、`AttachOrAutoStart`、`reinit` 停止中 | `tray_menu_snapshot().restart_daemon_enabled == true`、`daemon_status_label == "Daemon: Disconnected"` | `I1` |
| `self.bridge == None`、Unix、`EmbeddedOnly`（または `Windows` / `WasmInProcess` / `bridge_explicit_isolated_shm`） | `tray_menu_snapshot().restart_daemon_enabled == false` | `I1` |
| `self.bridge == None`、非録音時で `TrayAction::RestartDaemon` を 2 回連続実行 | 1 回目は `RestartDaemonStarted` かつ `bridge_reinit_op_id.is_some()`、トレイは `Daemon: Restarting...` / `Restarting Daemon...` / `restart_daemon_enabled == false`、2 回目は `TrayDispatchOutcome::None` | `I1, I2` |
| `self.bridge == None`、モーダル閉鎖中で `TrayAction::RestartDaemon` 完了または失敗 | トレイ状態のみ `Running` または `Error` へ遷移し、`degraded_diagnosis_modal.feedback` は `None` のまま維持される | `I3` |
| `self.bridge == None` で `RestartDaemon` 完了（モックデーモンが `engine.sock` 応答） | `poll_tray_backend` / `tick_loading` 後に `self.bridge.is_some()`、トレイが `Daemon: Running...` かつ `icon_state != Disconnected` | `I3` |
| `self.bridge == None` で `RestartDaemon` 完了（`config.toml` 不在、デーモン未稼働） | `self.bridge.is_some()`（`EmbeddedInGui`）、トレイが `Daemon: Embedded`、かつ `!config_path.exists()` | `I3, I4` |
| `self.bridge == None` で `RestartDaemon` 完了（不正 TOML または起動失敗） | `self.bridge == None` のまま `daemon_status_label` が `Daemon: Error: ...` に遷移し `restart_daemon_enabled == true` に戻る | `I3` |
| `self.bridge == None` かつ `recording_active == true` で `TrayAction::RestartDaemon` | `ConfirmRestartWhileRecording` を返し `bridge_reinit_op_id == None`、続く `confirm_restart_daemon()` で `start_bridge_reinit` が起動する | `I4` |
| `config_exists == true`、`engine.sock` 不在、別プロセスが `engine.lock` を保持中に `prepare_with_policy_and_spawner` を呼ぶ | `spawn_daemon` 呼び出し回数は `0` 回、時間内ソケット開通なら `AttachedClient`、ロック保持のままタイムアウトなら `Err(EngineError::AlreadyRunning)`、待機中にロック解放されたなら `Err(EngineError::NotRunning)` | `I5` |

## 受けいれ条件

- `A1`（自動で確かめる条件、成否）: `cargo test -p voxid-gui --test adr0220_tray_restart_reconnect` が全件通過し、`self.bridge == None` 時のトレイ `Restart Daemon` 有効化、`Restarting` 遷移と二重実行抑止、`Running` / `Embedded` / `Error` 遷移、モーダル閉鎖中の `feedback` 非汚染、`config.toml` 非作成、録音中確認、および `engine.lock` 保持中の重複起動抑止（`AlreadyRunning` と解放時 `NotRunning` の整合）をすべて検証する。
- `A2`（自動で確かめる条件、成否）: `cargo test -p voxid-gui` が全件通過し、既存のトレイ、ライフサイクル、およびクリーン起動テスト（`adr0162_attached_lifecycle`、`adr0164_tray_snapshots`、`adr0174_tray_daemon_status_and_restart`、`adr0185_tray_resident_on_gui_close`、`adr0218_gui_clean_startup`）に退行がないこと。
- `A3`（自動で確かめる条件、成否）: `cargo check --workspace` および `cargo clippy --workspace --all-targets -- -D warnings`（ならびに `wasm32` / `system-tray` 対象ターゲット）が警告ゼロで通過すること。
- `A4`（実機確認、自動判定の対象外）: macOS 実機で `config.toml` ありかつ `voxid` 起動が 5 秒以上遅延した状態（`self.bridge == None` かつ `Daemon: Disconnected`）から、トレイの `Restart Daemon` が押下可能であり、実行中に `Daemon: Restarting...` を経由して遅延起動したデーモンへ再接続し `Daemon: Running` へ復帰すること（および `config.toml` 不在時はファイルを作成せず `Daemon: Embedded` になること）をメンテナーが確認する。
- `A5`（文書同期、自動判定の対象外）: 本 ADR の実装 PR 時に、[ADR 0174](0174-tray-daemon-status-and-restart.md) の `Status` 行（`superseded` 記録）および [docs/specifications.md](../../docs/specifications.md#L288)（`288` 行目と `457-458` 行目）が本 ADR の内容に合わせて更新されること。

## テスト設計

テスト関数名は `adr` スキルの規則に従い、`adr0220_i<番号>_...` とする。
テストファイルは `crates/voxid-gui/tests/adr0220_tray_restart_reconnect.rs`（`#![cfg(all(unix, not(target_arch = "wasm32")))]`）を新設し、既存のトレイと GUI のテスト構成（`MockTrayBackend`、`VoxidApp`、`gpui::TestAppContext`、実 `IpcServer`、`RuntimeLock`）に沿って実装する。
また、全テストは共有の `default_runtime_dir()` と本物のデーモン起動を避けるため、テスト固有の一時 `runtime_dir`、`RuntimeLock`、およびテスト用 spawner を隔離した `VoxidApp::new_with_config_and_runtime_dir_and_policy_for_test` を用いる。

- `adr0220_i1_tray_restart_enablement_when_bridge_none`:
  テスト固有の一時 `runtime_dir` に対し `VoxidApp::new_with_config_and_runtime_dir_and_policy_for_test` を `DaemonAttachPolicy::AttachOrAutoStart`（および失敗する spawner）で呼び出して `self.bridge == None` の状態を作り、`tray_menu_snapshot().restart_daemon_enabled == true` および `daemon_status_label == "Daemon: Disconnected"` になること、対照的に `DaemonAttachPolicy::EmbeddedOnly`（無効 TOML 等で `self.bridge == None` にした状態）では `restart_daemon_enabled == false` であり、`confirm_restart_daemon()` と `BridgeEffect::StartDaemonRestart` も拒否されることを検証する（`I1, I2, A1`）。
- `adr0220_i2_i3_tray_restart_transitions_restarting_to_running_and_dedups`:
  `new_with_config_and_runtime_dir_and_policy_for_test` で生成した `self.bridge == None` かつ `Disconnected` 状態（モーダル閉鎖中）の `VoxidApp` に対し、テスト固有の `runtime_dir` 上で別スレッドにより遅延起動したテスト用 `IpcServer`（`RuntimeLock` 保持下、起動前は未バインド、150 ms 後にバインドして `Hello`、`GetConfig`、および `Status` に応答）と無操作 spawner を用意する。`poll_tray_backend` 経由で `TrayAction::RestartDaemon` を送ると `TrayDispatchOutcome::RestartDaemonStarted` と `self.bridge_reinit_op_id.is_some()` になり、スナップショットが `Daemon: Restarting...`、`Restarting Daemon...`、および `restart_daemon_enabled == false` へ遷移し、進行中の 2 回目 `TrayAction::RestartDaemon`、`BridgeEffect::StartDaemonRestart`、および `DegradedAction::RetryAudioIo` がともに抑止されることを確認する。その後 `poll_tray_backend` をポーリングして再初期化完了後に `self.bridge.is_some()`、トレイ表示が `Daemon: Running` へ遷移すること、および閉鎖中の `degraded_diagnosis_modal.feedback` が `None` のまま汚染されないことを検証する（`I2, I3, A1`）。
- `adr0220_i3_i4_tray_restart_error_and_clean_embedded_without_creating_config`:
  `new_with_config_and_runtime_dir_and_policy_for_test` で生成した不正 TOML の `config.toml` で `self.bridge == None` となった `VoxidApp` から `TrayAction::RestartDaemon` を実行し、完了後に `self.bridge == None` のまま `Daemon: Error: ...` かつ `restart_daemon_enabled == true` へ戻ることを検証する。続いて `config.toml`（および親ディレクトリ）を削除した状態で再度 `TrayAction::RestartDaemon` を実行すると、`config.toml` を一切作成せず（`!config_path.exists()`）`EmbeddedInGui` として復帰し、トレイが `Daemon: Embedded` になることを検証する（`I3, I4, A1`）。
- `adr0220_i4_tray_restart_while_recording_when_bridge_none`:
  `new_with_config_and_runtime_dir_and_policy_for_test` で生成した `self.bridge == None` かつ `state.audio_status.recording_active = true` の状態で `TrayAction::RestartDaemon` を送ると `TrayDispatchOutcome::ConfirmRestartWhileRecording` が返り `bridge_reinit_op_id.is_none()` のまま開始しないこと、および `confirm_restart_daemon()` を呼ぶと `start_bridge_reinit` が開始されることを検証する（`I4, A1`）。
- `adr0220_i5_reinit_avoids_duplicate_spawn_when_runtime_lock_held`:
  `config.toml` 存在下で別スレッドが `RuntimeLock::acquire(&rt_dir)` を保持したまま `IpcServer::bind` 前の状態を作り、`GuiEngineBridge::startup_with_policy_and_spawner` を呼んだ際、`spawn_daemon` が 0 回であることを検証する。時間内に `IpcServer::bind` が完了する場合は `AttachedClient` で成功し、未バインドのままロック保持継続でタイムアウトする場合は `Err(EngineError::AlreadyRunning)` を返し、待機中に `RuntimeLock` がドロップされて解放されたままタイムアウトする場合は `Err(EngineError::NotRunning)` を返すことを検証する（`I5, A1`）。
- 手動確認（`A4`）:
  1. macOS 環境で有効な `config.toml` を用意し、デーモン起動が 5 秒を超える状況（初回 TCC 許可待ち等）で `Voxid.app` を起動し、メニューバーに `Daemon: Disconnected` が表示された状態で `Restart Daemon` がクリック可能であることを確認する。
  2. `Restart Daemon` をクリックし、GUI が固まらず `Daemon: Restarting...` を経由して `Daemon: Running`（またはデーモン起動失敗時は `Daemon: Error: ...`）へ遷移し、`config.toml` が上書きまたは自動作成されないことを確認する。

## トレードオフ

- **`self.bridge == None` 時に `voxid daemon restart` CLI ではなく `start_bridge_reinit` を使う選択**:
  [ADR 0174](0174-tray-daemon-status-and-restart.md) と同様に常に `voxid daemon restart` CLI を呼ぶ案もあるが、まだ GUI が未接続な状態では 46 秒遅延後に起動を完了したばかりの健全なデーモンまで強制停止して再起動することになる。
  `start_bridge_reinit` を使って `try_attach_daemon` を先に行う方式なら、起動完了済みデーモンへ無停止で再接続でき、真に未起動のときだけ起動または `EmbeddedInGui`（`config.toml` 不在時）へ進める利点がある。
  その代償として、完全にハングした別プロセスの強制再起動は行わないが、ハング検知時は `EngineError::AlreadyRunning` / タイムアウトを `Daemon: Error` として明示し、利用者がログ確認や手動停止へ進めるようにする。

- **`engine.lock` 保持時に重複 `spawn_daemon` を抑止し `AlreadyRunning` を返す選択**:
  ロック保持中でも無条件で `spawn_daemon` を飛ばす現行方式では、子プロセス側が `RuntimeLock::acquire` で `"audio engine is already running"` エラーを出して即終了するだけで、GUI 側には `NotRunning`（または `AttachOrAutoStartWithFallback` 時の `AlreadyRunning`）しか見えず不要なプロセス生成が残る。
  事前に非破壊で `is_runtime_lock_held` を検査して重複 `spawn` を省けば、起動遅延中の先行デーモンを邪魔せずにソケット開通を待ち受けられ、未応答時も一貫した `EngineError::AlreadyRunning` として `Daemon: Error` へ表示できる。
  ただし、先行プロセスが `RuntimeLock::acquire` より前のステップで停止している場合はロック未取得のため従来どおり起動競争となるが、先に `RuntimeLock` を獲得した 1 本だけが生存し二重常駐は起きない。

- **非表示中 `tick_ui` と `poll_tray_backend` でも `poll_bridge_reinit` を回収する選択**:
  `tick_loading()` のみに頼ると、ウィンドウ非表示中やトレイバックエンドのポーリングループ単体で `Restart Daemon` を実行したときに完了が反映されない。
  `poll_bridge_reinit()` 自体は `bridge_reinit_rx.is_none()` のとき即 `false` を返す軽量処理であるため、`poll_tray_backend` と非表示時 `tick_ui` の双方から呼んでもオーバーヘッドは無視でき、トレイ状態と実状態の乖離を防げる。

## 参考文献

- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0174: メニューバーとシステムトレイへの常駐デーモン状態表示と再起動操作の追加](0174-tray-daemon-status-and-restart.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [ADR 0218: config.toml 非自動作成でのクリーン起動保証と LaunchAgent 無限ループ防止](0218-bootstrap-default-config-on-clean-install.md)
- [crates/voxid-gui/src/tray.rs](../../crates/voxid-gui/src/tray.rs)
- [crates/voxid-gui/src/tray_native.rs](../../crates/voxid-gui/src/tray_native.rs)
- [crates/voxid-gui/src/app/tray_controller.rs](../../crates/voxid-gui/src/app/tray_controller.rs)
- [crates/voxid-gui/src/app/views/degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs)
- [crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs)
- [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs)
- [crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs)
- [crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs)
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)
- [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)
- [crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs)
