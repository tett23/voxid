# ADR 0227: トレイのメニューから GUI プロセスを再起動する

Status: accepted-pending {"depends":["docs/adr/0164-system-tray-menubar-status-and-bypass.md","docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0175-macos-cmd-q-and-quit-confirmation.md","docs/adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md","docs/adr/0226-gui-always-attaches-to-daemon.md"]}

## 文脈

指示者は、メニューバー（macOS）とシステムトレイ（Linux、Windows）のメニューから GUI を再起動したいと求めた。
今のトレイのメニューには、常駐デーモンを再起動する `Restart Daemon`（[root ADR 0174](0174-tray-daemon-status-and-restart.md)、[root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md)）はあるが、GUI のプロセスを入れ替える項目は無い。
本 ADR では、GUI のプロセスを入れ替える操作を「GUI の再起動」と呼ぶ。GUI の再起動は、常駐デーモンを止めずに、`voxid-gui` のプロセスだけを終了して同じ引数で起動し直す操作である。

今のメニューの `Quit GUI` は、トレイが動いているときにはプロセスを終了しない。
[root ADR 0185](0185-keep-tray-visible-on-gui-close-while-daemon-running.md) は、トレイが動いているときの `DetachKeepDaemon` の終了をトレイ常駐（ウィンドウを隠してプロセスを残す）に変えた。
そのため、利用者がトレイから GUI を入れ替える手段は、今は `Stop Engine & Quit`（デーモンも止める）の後に手で起動し直すことしか無い。

本 ADR は、[root ADR 0226](0226-gui-always-attaches-to-daemon.md) の実装の後に実装する。
0226 は、Windows を含むすべての OS で GUI を常に常駐デーモンへ `AttachedClient` で接続させ、`RuntimeMode::EmbeddedInGui` を消す。
したがって、本 ADR の時点で、トレイを持つ GUI の `RuntimeMode` は `AttachedClient` だけである。
`AttachedClient` では、音声と録音はデーモンが処理するので、GUI が終了しても音声も録音も止まらない（[root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)）。

それでも、指示者は、録音中の GUI の再起動では確認を出すと決めた。
確認を出す理由は、利用者が録音中と気づかずに GUI を再起動することを防ぐためである。
確認の仕組みは、[root ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) の終了確認のガードの評価と、0174 の `Restart Daemon` の録音中の確認の形に倣う。

## 調査した事項

以下は、ブランチ `refactor/module-responsibilities`（コミット `8d98d02`、`main` の `49ce28c` からの分岐）で、`rg`、`sed -n`、`grep -n` を使って確かめた。行番号はこのコミットのものである。
0226 で変わる箇所は、その旨を書き添えた。

1. トレイのメニューの項目は、ID とラベルの定数、純粋な投影、OS のアダプタの三か所で作る。
   - 定数: `crates/voxid-gui/src/tray.rs:8-26`（ID の `restart_daemon`、`open_logs`、`quit_gui`、`stop_engine_and_quit` と、ラベルの `Restart Daemon`、`Open Logs`、`Quit GUI`、`Stop Engine & Quit`）。
   - 操作の列挙: `tray.rs:225-233` の `TrayAction`、`tray.rs:236-246` の `TrayDispatchOutcome`、`tray.rs:255-266` の `TrayMenuSnapshot`。
   - 有効と無効の投影: `tray.rs:276-310` の `build_tray_menu_snapshot`。`Quit GUI` は `daemon_connected && runtime_mode == AttachedClient && !is_restarting && !tray_resident` のときだけ有効である（`tray.rs:293-296`）。`Restart Daemon` は `DaemonLifecycleState::can_restart`（`tray.rs:49-51`、`AttachedClient` かつ `Restarting` でないとき）に従う。
   - ID から操作への対応: `tray.rs:425-436` の `map_menu_id_to_action`。
   - OS のアダプタ: `crates/voxid-gui/src/tray_native.rs:39-157` の `NativeTrayBackend::new` が `muda` の `MenuItem` を作り、`status_header`、`daemon_status_row`、区切り、`Master Bypass`、`Show/Hide Window`、`OS Mute`、区切り、`Restart Daemon`、`Open Logs`、`Quit GUI`、`Stop Engine & Quit` の順に `menu.append` する（`tray_native.rs:100-122`）。`apply_snapshot`（`tray_native.rs:161-210`）は、前の投影と違う項目だけを `set_text` や `set_enabled` で更新する。

2. メニューのイベントは、100 ms ごとのポーリングで処理される。
   `crates/voxid-gui/src/main.rs:594-664` の `start_system_tray_loop` のループ（`main.rs:620-662`）は、`app.poll_tray_backend` を呼び（`main.rs:625`）、返った `TrayDispatchOutcome` ごとに GPUI の副作用を起こす。`ShowWindowFromTray`、`ConfirmRestartWhileRecording`、`ShowQuitConfirmation` では `apply_tray_resident_show` でウィンドウを出し（`main.rs:648-652`）、`QuitGuiKeepDaemon` と `StopEngineAndQuit` では `should_quit = true` にして `cx.quit()` を呼ぶ（`main.rs:653-661`）。
   `poll_tray_backend`（`crates/voxid-gui/src/app/tray_controller.rs:408-434`）は、`try_recv_action`（`tray_native.rs:212-219`、`MenuEvent::receiver().try_recv()`）で取り出した操作を `dispatch_tray_action`（`tray_controller.rs:346-405`）に渡す。

3. `Quit GUI` の終了の経路は、0175 の終了確認と共通である。
   - `dispatch_tray_action` の `QuitGuiKeepDaemon` は `request_quit(QuitRequestSource::TrayQuitGui)` を呼ぶ（`tray_controller.rs:382-391`）。
   - `request_quit_with_predicates`（`tray_controller.rs:243-286`）は、`resolve_quit_target_mode`（`crates/voxid-gui/src/quit_guard.rs:143-166`）で終了の形を決める。`TrayQuitGui` は `AttachedClient` かつ接続中のときだけ `DetachKeepDaemon` になり、それ以外は `None`（無視）になる（`quit_guard.rs:151-157`）。
   - 終了が決まると、`execute_quit`（`tray_controller.rs:213-235`）が `BridgeEffect::FlushPendingSave` で保存待ちの `config.toml` を書き出し（`tray_controller.rs:232`）、`apply_quit_execution`（`crates/voxid-gui/src/app/quit_controller.rs:68-104`）を呼ぶ。
   - `resolve_quit_execution_action`（`quit_guard.rs:35-49`）は、`DetachKeepDaemon` かつ `tray_active` のとき `EnterTrayResident` を返す。このときプロセスは終了しない（`quit_controller.rs:70-77`）。トレイのメニューはトレイが動いているときにしか出ないので、トレイの `Quit GUI` は常にトレイ常駐になる。
   - `DetachAndExitProcess` では `bridge.shutdown()` で接続を切り、`quit_committed = true` にする（`quit_controller.rs:91-101`）。デーモンを止める `stop_engine_and_shutdown()` は `StopEngineAndExitProcess` だけが呼ぶ（`quit_controller.rs:78-90`）。
   - プロセスの終了時には、`cx.on_app_quit`（`crates/voxid-gui/src/app/mod.rs:1488-1489`）と `impl Drop for VoxidApp`（`app/mod.rs:566-568`）が `finalize_app_exit`（`quit_controller.rs:109-118`）を呼ぶ。

4. 録音中かどうかの判定と確認の仕組みは、0175 と 0174 に次の形である。
   - 判定の入力: `quit_guard_context`（`tray_controller.rs:172-186`）は、`bridge` があれば `is_recording_active_for_quit` を、無ければ `state.audio_status` の値を使う。`is_recording_active_for_quit`（`crates/voxid-gui/src/bridge/ipc.rs:264-277`）は、`AttachedClient` で接続中なら `IpcRequest::Status` でデーモンに問い合わせ、届かなければ手元の `AudioEngineStatus` に戻る。
   - 判定の述語: `recording_active_guard`（`quit_guard.rs:74-82`）と、その一つだけを並べた `DEFAULT_QUIT_GUARD_PREDICATES`（`quit_guard.rs:85`）を、`evaluate_quit_guards`（`quit_guard.rs:170`）が評価する。`QuitGuardReason` は、後の送信のガードを足すために `#[non_exhaustive]` である（`quit_guard.rs:53-55`）。
   - 0175 の終了確認: `build_quit_confirmation_plan`（`quit_guard.rs:201`）が、題 `Recording in Progress`（`quit_guard.rs:238`）、`Cancel`、`DetachKeepDaemon` のときの `Quit GUI (Keep Recording)`、`Stop Recording & Quit` のボタンを作る（`quit_guard.rs:221-242`）。確認が開いている間の次の終了の要求は、開いている確認をそのまま使い、ウィンドウを出して `ShowConfirmation` を返す（`tray_controller.rs:256-260`）。
   - 0174 の `Restart Daemon` の録音中の確認: `request_daemon_restart`（`crates/voxid-gui/src/app/views/degraded_modal.rs:136-169`）は、録音中なら `RestartConfirmationState` で確認のオーバーレイを開き、`restore_window_from_hidden` でウィンドウを出して `ConfirmRestartWhileRecording` を返す（`degraded_modal.rs:156-162`）。確認は `Cancel` と `Restart Daemon` の二つのボタンを持つ（`crates/voxid-gui/src/app/views/modals.rs:544-596`）。0175 の終了確認とは別の状態である（`tray.rs:248-252`）。
   - 確認どうしの重なり: `RestartConfirmation` と `QuitConfirmation` は優先の高い確認である（`crates/voxid-gui/src/app/state.rs:151-153`）。`open_confirmation_overlay`（`crates/voxid-gui/src/app/overlay_state.rs:384-400`）は、`clear_other_overlays_for` で、開く確認のほかの優先の高い確認を閉じる（`overlay_state.rs:357-363`）。Escape は、優先の高い確認を取り消す（`overlay_state.rs:454-462`）。

5. GUI のプロセスには、二重起動を防ぐ仕組みが無い。
   - `rg -n -i 'single.instance|SingleInstance|flock|try_lock_exclusive|LSMultipleInstances' crates --glob '*.rs'` は 2 行を返し、どちらもエンジンの `engine.lock` のもの（`crates/voxid/src/engine/lock.rs:1` と `crates/voxid/tests/adr0005_engine.rs:348`）である。`voxid-gui` に GUI のプロセスのロックは無い。
   - 起動時の GUI は、`prepare_with_policy_and_spawner_inner`（`crates/voxid-gui/src/bridge/startup.rs:352`）で `engine.sock` への接続を試し、応答が無ければ `is_runtime_lock_held` を見て重複したデーモンの起動を避ける（`startup.rs:388-393`）。
   - 推測（未確認）: 新旧の `AttachedClient` の GUI は、同じデーモンに同時に接続でき、その間はトレイのアイコンが二つ出る。

6. GUI の起動の引数と環境変数は、次のとおりである。
   - 引数: `-c/--config <PATH>`、`--embedded`、`--allow-embedded-fallback`、`--render-tray-preview <DIR>`、`--catalog`、`-h/--help`（`main.rs:10-22`）。解析は `parse_cli_args`（`main.rs:133-145`）が `std::env::args_os().skip(1)` と環境変数の `VOXID_CONFIG`、`VOXID_EMBEDDED` から行う。
   - `--render-tray-preview` と `--catalog` の起動は、トレイのループに入らない（`main.rs:465-508`）。
   - 0226 の 10 節は、`--embedded` と `--allow-embedded-fallback` を渡された GUI を終了コード 1 で終わらせ、`VOXID_EMBEDDED` を無視すると決めている。したがって、0226 の後にトレイのループに入る起動の引数は `--config` だけである。

7. 配布の形は、OS ごとに次のとおりである。
   - macOS: `scripts/macos/build-app-bundle.sh` が `Voxid.app/Contents/MacOS/voxid-gui` に GUI を置き（`build-app-bundle.sh:168`、`177`）、`Info.plist` の `CFBundleExecutable` を `voxid-gui`、`CFBundleIdentifier` を `com.github.tett23.voxid` とする（`build-app-bundle.sh:216-221`）。`Info.plist` に `LSMultipleInstancesProhibited` は無い（`build-app-bundle.sh:207-241`）。同じバンドルに CLI の `voxid` も置く（`build-app-bundle.sh:180`）。
   - Linux: `scripts/linux/build-tarball.sh` が `bin/voxid-gui` を置き、`.desktop` の `Exec=voxid-gui` で起動する（`build-tarball.sh:56`、`64`）。
   - Windows: `scripts/windows/build-msi.ps1` がある。今の Windows の GUI は常に `EmbeddedInGui` で起動する（`startup.rs:860-884`）が、0226 の後は `AttachedClient` になる。

8. `bridge` が無いときのトレイの `runtime_mode` は `disconnected_runtime_mode()`（`app/mod.rs:2069-2089`）である。0226 の 3 節は、これを `wasm32` のほかのどの OS でも `AttachedClient` にする。`bridge` の再初期化中は `DaemonLifecycleState::Restarting` になる（`tray_controller.rs:47-53`）。

9. 仕様書と README のうち、本 ADR で変わる箇所は次のとおりである。
   - `docs/specifications.md:455`（トレイの項目と `Quit GUI` の有効の条件）、`docs/specifications.md:458`（メニューの並び）、`docs/specifications.md:476-483`（`resolve_quit_execution_action` とトレイ常駐、`start_system_tray_loop` の副作用）。
   - `docs/specifications.md:464`（`Restart Daemon` の録音中の確認）、`docs/specifications.md:540`（`OverlayState` と `OverlayKind` の列挙子）、`docs/specifications.md:570`（`handle_escape_key` の優先の高い確認）に、再起動の確認を足す。
   - `docs/specifications.md:290`（起動の手順）に、再起動の後の待ちを足す。
   - `README.md` は、トレイの項目を `Open Logs` しか挙げていない（`README.md:36`）。README は変えない。

## 実装すること

### 1. メニューの項目

トレイのメニューに、ID `restart_gui`、ラベル `Restart GUI` の項目を足す。
置き場所は `Open Logs` と `Quit GUI` の間とする。GUI のプロセスに関わる項目（`Restart GUI`、`Quit GUI`）を並べるためである。
並びは、`Restart Daemon`、`Open Logs`、`Restart GUI`、`Quit GUI`、`Stop Engine & Quit` となる。

`tray.rs` には、次を足す。

- 定数 `TRAY_MENU_ID_RESTART_GUI = "restart_gui"` と `TRAY_LABEL_RESTART_GUI = "Restart GUI"`。
- `TrayAction::RestartGui` と、`map_menu_id_to_action` の `TRAY_MENU_ID_RESTART_GUI => Some(TrayAction::RestartGui)`。
- `TrayDispatchOutcome::RestartGui` と `TrayDispatchOutcome::ShowGuiRestartConfirmation`。
- `TrayMenuSnapshot::restart_gui_enabled: bool`。

`tray_native.rs` は、`quit_gui` と同じ形で `restart_gui` の `MenuItem` を作って `Open Logs` の後に `append` し、`apply_snapshot` で `restart_gui_enabled` の変化を `set_enabled` に反映する。

### 2. 有効にする条件

`Restart GUI` は、`runtime_mode == RuntimeMode::AttachedClient` かつ `daemon_lifecycle` が `Restarting` でないときに有効にする。
0226 の後は、トレイを持つ GUI の `runtime_mode` は常に `AttachedClient` なので、無効になるのは `Restarting` の間だけである。

`Quit GUI` と違い、`Restart GUI` は接続していないとき（`daemon_connected == false`）と、トレイ常駐のとき（`tray_resident == true`）も有効にする。
接続が切れた GUI の作り直しは、再起動の主な用途の一つだからである。
トレイ常駐から再起動したときは、新しい GUI は通常の起動と同じくウィンドウを出す。

### 3. 録音中の確認

録音中かどうかは、0175 の終了確認と同じく、`evaluate_quit_guards(DEFAULT_QUIT_GUARD_PREDICATES, &self.quit_guard_context())` で判定する。
返った理由（`QuitGuardReason`）が一つ以上あるときを「録音中」とみなし、確認を出す。
同じ述語を使うのは、終了と再起動で録音中の判定が食い違わないようにするためである。後に送信のガードが述語に足されたときも、再起動の確認に同じく含まれる。

確認は、0174 の `RestartConfirmation` に倣った、別のオーバーレイ `GuiRestartConfirmation` で出す。
0175 の `QuitConfirmation` を使わない理由は、その確認のボタンと実行の経路（`execute_quit` から `EnterTrayResident`）が終了のためのもので、再起動に合わないからである。
`OverlayKind::GuiRestartConfirmation` は、`RestartConfirmation` と `QuitConfirmation` と同じく優先の高い確認とする（`is_high_priority_confirmation` と `is_confirmation` を真にし、`open_confirmation_overlay` で `gui_restart_confirmation` に入れ、`clear_other_overlays_for` と `handle_escape_key` で扱う）。
描画は、0174 の `render_restart_confirmation_modal`（`modals.rs:544-596`）と同じ形の `render_gui_restart_confirmation_modal` で行う。

確認の文面とボタンは、純粋な関数 `build_gui_restart_confirmation_plan`（`quit_guard.rs`）で作る。

- 理由が空のときは `None` を返す。
- 理由が `RecordingActive { elapsed_ms }` 一つのときは、題を `Restart GUI While Recording?`、本文を `Recording is currently active (mm:ss). The daemon keeps recording while the GUI restarts.` とする。
- ほかの理由を含むときは、題を `Restart GUI?`、本文を `An active background task is still running. The daemon keeps running while the GUI restarts.` とする。
- ボタンは `Cancel` と `Restart GUI` の二つだけとする。録音を止めてから再起動するボタンは置かない。GUI の再起動は録音を止めないので、止めたい利用者は先に録音を止めればよい。

ボタンの振る舞いは、次のとおりとする。

- `Cancel`（Escape も同じ）: `cancel_gui_restart` が確認を閉じる。ほかの状態は変えない。
- `Restart GUI`: `confirm_gui_restart(&mut launcher)` が確認を閉じ、`quit_committed` と 2 節の有効の条件をその時点の状態でもう一度評価する。条件を満たさないときは何もせずに `false` を返す。満たすときは、ガードを評価し直さずに `execute_gui_restart(launcher)` を呼び、その結果を返す。ボタンの処理は、`true` が返ったときだけ `cx.quit()` を呼ぶ。

確認が開いている間に操作が重なったときは、次のとおりに扱う。

- トレイの `Restart GUI` がもう一度選ばれたとき: 確認を開き直さず、起動もしない。ウィンドウを出して `ShowGuiRestartConfirmation` を返す。0175 の終了確認が開いている間の終了の要求（調査した事項の 4）と同じ扱いである。
- `QuitConfirmation` か `RestartConfirmation` が開いている間に `Restart GUI` が選ばれたとき: 開いている確認を変えず、起動もしない。ウィンドウを出して `ShowWindowFromTray` を返す。利用者がまだ答えていない終了やデーモンの再起動の確認を、黙って消さないためである。
- `GuiRestartConfirmation` が開いている間の終了の要求（トレイの `Quit GUI` と `Stop Engine & Quit`、`Cmd+Q`、ウィンドウを閉じる操作）と `Restart Daemon`: `request_quit_with_predicates` と `request_daemon_restart` は、評価の初めに `cancel_gui_restart` で再起動の確認を閉じ、その後は今の経路のとおりに進む。後から選ばれた操作を優先する点で、`open_confirmation_overlay` の今の決まり（調査した事項の 4）と揃う。
- `Show/Hide Window`、`Master Bypass`、`OS Mute`、`Open Logs`: 確認を変えない。ウィンドウを隠しても確認は残り、次にウィンドウを出したときに見える。

### 4. 再起動の手順

`dispatch_tray_action` の `TrayAction::RestartGui` は、次の順に処理する。

1. `quit_committed == true` のとき、または 2 節の有効の条件をその時点の状態で満たさないとき（投影は 100 ms 古いことがある）は、何もせずに `TrayDispatchOutcome::None` を返す。
2. 3 節の重なりの扱いに当たるときは、その扱いのとおりに返す。
3. 録音中のときは、`GuiRestartConfirmation` を開き、`restore_window_from_hidden` でウィンドウを出して `ShowGuiRestartConfirmation` を返す。
4. 録音中でないときは、`TrayDispatchOutcome::RestartGui` を返す。

`start_system_tray_loop` は、`ShowGuiRestartConfirmation` を `ShowQuitConfirmation` と同じく `apply_tray_resident_show` で扱う。
`TrayDispatchOutcome::RestartGui` を受けたときは、次の順に処理する。

1. `VoxidApp::execute_gui_restart(&mut launcher)` を呼ぶ。`launcher` は `GuiRestartLauncher` の本番の実装 `OsGuiRestartLauncher`（`std::process::Command` で起動する）である。
2. `execute_gui_restart` は、`BridgeEffect::FlushPendingSave` で保存待ちの `config.toml` を書き出し（`execute_quit` と同じ）、新しい GUI を子プロセスとして起動する（5 節）。起動に失敗したときは、`last_error` に理由を書き、`false` を返す。古い GUI は終了しない。
3. 起動できたときは、`execute_gui_restart` は `commit_restart_exit` を呼んで `true` を返す。`commit_restart_exit` は、`stop_engine_on_exit = false` にし、`bridge.shutdown()` で接続だけを切り、開いている確認とオーバーレイを閉じ、`quit_committed = true` にする（`DetachAndExitProcess` と同じ状態の遷移）。
4. `execute_gui_restart` が `true` を返したときだけ、`cx.quit()` を呼んでループを抜ける。

起動と状態の遷移を `VoxidApp` のメソッドにまとめるのは、`main.rs` のループと確認のボタンの処理を通さずに、模擬の起動器で `I5`、`I6`、`I12` をテストできるようにするためである。

### 5. 新しいプロセスの起動

新しい GUI は、すべての OS で、古い GUI の実行ファイル（`std::env::current_exe()`）を、古い GUI の起動の引数（`std::env::args_os().skip(1)`）をそのまま順に渡して、`std::process::Command` で起動する。
環境変数は古い GUI のものを引き継ぐので、`VOXID_CONFIG` も引き継がれる。
加えて、環境変数 `VOXID_GUI_RESTART_WAIT_PID` に古い GUI の PID を十進で入れる。

macOS の `.app` から起動した GUI でも、`open -n` や Launch Services を使わず、バンドルの中の実行ファイル `Voxid.app/Contents/MacOS/voxid-gui` を直接起動する。
理由は三つある。第一に、`open` は引数をそのまま渡すために `--args` と `-n` が要り、バンドルの外（`cargo run` や Linux の `bin/voxid-gui`）では使えない。第二に、直接の起動はすべての OS で一つの経路で済む。第三に、引数と環境変数をそのまま引き継げる。
起動の計画は、純粋な関数 `plan_gui_restart_command(exe: PathBuf, args: Vec<OsString>, pid: u32) -> GuiRestartCommand` で作り、テストで確かめる。

自分自身の再 exec（`execv` で同じ PID のままプロセスを置き換える）は使わない。
再 exec は `cx.quit()`、`on_app_quit`、`Drop` を通らないので、`finalize_app_exit` と `bridge.shutdown()` の後始末を飛ばすからである。

### 6. 古いプロセスの終了を待つ（二重起動の競合）

新しい GUI は、起動の初め（`parse_cli_args` の前、`application()` の前）に `VOXID_GUI_RESTART_WAIT_PID` を読み、その PID のプロセスが終わるまで待つ。
待つ理由は、GUI に二重起動を防ぐ仕組みが無く（調査した事項の 5）、古い GUI が `config.toml` の書き出しと接続の切断を終える前に新しい GUI が設定を読み、デーモンに接続し、トレイのアイコンを出すことを防ぐためである。

待ちは、`gui_restart.rs` の `wait_for_pid_exit` で行う。待ちの手順は、次のとおりとする。

- `VOXID_GUI_RESTART_WAIT_PID` は自分の環境から消さない。次の再起動では `Command::env` が新しい PID で上書きするので、古い値は子に渡らない。また、edition 2024（`Cargo.toml:13`）では `std::env::remove_var` が `unsafe` である。
- 値が `1` から `2147483647`（`i32::MAX`）までの十進の整数でないときは、待たずに起動を続ける。上限を `i32::MAX` にするのは、Unix の `pid_t` が `i32` で、負の値を `kill` に渡すとプロセスグループ（`-1` ではすべてのプロセス）を指すからである。
- Unix では、`libc::kill(pid, 0)` が `ESRCH` を返すまで 50 ms ごとに確かめる。
- 待ちの上限は 10 秒とする。上限を超えたときは、標準エラーに警告を書いて起動を続ける。
- Windows では、`OpenProcess(SYNCHRONIZE, FALSE, pid)` で得たハンドルを `WaitForSingleObject(handle, 10_000)` で待つ。`OpenProcess` が失敗したときは、古い GUI はもう終わったとみなして起動を続ける。依存には、`voxid-gui` の `[target.'cfg(windows)'.dependencies]` に `windows-sys`（`Win32_Foundation`、`Win32_System_Threading`）を足す。

## 実装しないこと

- 0226 の実装の前の状態（`EmbeddedInGui` の GUI）での GUI の再起動。
- 確認の中の、録音を止めてから再起動するボタン。
- GUI のプロセスの二重起動を一般に防ぐ仕組み（GUI のロック、macOS の `LSMultipleInstancesProhibited`）。
- GUI の上のボタン、キーボードショートカット、macOS のアプリのメニュー（`Quit voxid` の並び）からの再起動。
- 再起動の前後でウィンドウの表示の状態（トレイ常駐か）を引き継ぐこと。
- 古い GUI が終わらないときに強制終了すること。

## 型とデータ構造

```rust
// crates/voxid-gui/src/tray.rs
pub const TRAY_MENU_ID_RESTART_GUI: &str = "restart_gui";
pub const TRAY_LABEL_RESTART_GUI: &str = "Restart GUI";

pub enum TrayAction {
    // 既存の列挙子
    RestartGui,
}

pub enum TrayDispatchOutcome {
    // 既存の列挙子
    RestartGui,
    ShowGuiRestartConfirmation,
}

pub struct TrayMenuSnapshot {
    // 既存のフィールド
    pub restart_gui_enabled: bool,
}

// crates/voxid-gui/src/quit_guard.rs
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuiRestartConfirmationPlan {
    pub reasons: Vec<QuitGuardReason>,
    pub title: String,
    pub message: String,
    pub cancel_label: &'static str,  // "Cancel"
    pub proceed_label: &'static str, // "Restart GUI"
}

/// 理由が空のときは None を返す。
pub fn build_gui_restart_confirmation_plan(
    reasons: Vec<QuitGuardReason>,
) -> Option<GuiRestartConfirmationPlan>;

// crates/voxid-gui/src/app/state.rs
pub enum OverlayKind {
    // 既存の列挙子
    GuiRestartConfirmation,
}

pub enum OverlayState {
    // 既存の列挙子
    GuiRestartConfirmation(GuiRestartConfirmationPlan),
}

// crates/voxid-gui/src/gui_restart.rs（新設、非 wasm）
pub const GUI_RESTART_WAIT_PID_ENV: &str = "VOXID_GUI_RESTART_WAIT_PID";
pub const GUI_RESTART_WAIT_POLL_MS: u64 = 50;
pub const GUI_RESTART_WAIT_TIMEOUT_MS: u64 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuiRestartCommand {
    pub program: std::path::PathBuf,
    pub args: Vec<std::ffi::OsString>,
    /// (GUI_RESTART_WAIT_PID_ENV, 古い GUI の PID の十進)
    pub env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

pub fn plan_gui_restart_command(
    exe: std::path::PathBuf,
    args: Vec<std::ffi::OsString>,
    pid: u32,
) -> GuiRestartCommand;

/// 値が 1 から i32::MAX までの十進の整数のときだけ Some を返す。
pub fn parse_wait_pid(value: Option<&std::ffi::OsStr>) -> Option<u32>;

/// pid のプロセスの終了を見たときは true、上限を超えたときは false を返す。
pub fn wait_for_pid_exit(pid: u32, timeout: std::time::Duration) -> bool;

pub trait GuiRestartLauncher {
    /// 子プロセスを起動し、失敗したときは理由を返す。
    fn launch(&mut self, command: &GuiRestartCommand) -> Result<(), String>;
}

pub struct OsGuiRestartLauncher;

// crates/voxid-gui/src/app/mod.rs
pub struct VoxidApp {
    // 既存のフィールド
    pub gui_restart_confirmation: Option<GuiRestartConfirmationPlan>,
}

// crates/voxid-gui/src/app/tray_controller.rs
impl VoxidApp {
    /// 起動に成功して終了を確定したときだけ true を返す。
    pub fn execute_gui_restart<L: GuiRestartLauncher + ?Sized>(&mut self, launcher: &mut L) -> bool;
    /// 確認の `Restart GUI`。条件を評価し直し、満たすときだけ execute_gui_restart を呼ぶ。
    pub fn confirm_gui_restart<L: GuiRestartLauncher + ?Sized>(&mut self, launcher: &mut L) -> bool;
    /// 確認の `Cancel` と Escape。確認を閉じたときは true を返す。
    pub fn cancel_gui_restart(&mut self) -> bool;
    fn commit_restart_exit(&mut self);
}
```

## CLI の呼び出しとヘルプ

`voxid-gui` の引数とヘルプは変えない。
`VOXID_GUI_RESTART_WAIT_PID` は再起動のための内部の環境変数であり、ヘルプには載せない。

## 不変条件

- `I1`: `build_tray_menu_snapshot` の `restart_gui_enabled` は、`runtime_mode == AttachedClient && !matches!(daemon_lifecycle, Restarting)` と等しい（`daemon_connected` と `tray_resident` によらない）。
- `I2`: `map_menu_id_to_action("restart_gui")` は `Some(TrayAction::RestartGui)` を返す。
- `I3`: `plan_gui_restart_command(exe, args, pid)` の `program` は `exe` と等しく、`args` は入力の `args` と順も中身も等しく、`env` は `(VOXID_GUI_RESTART_WAIT_PID, pid の十進)` の一組だけである。
- `I4`: `restart_gui_enabled` が偽になる状態で `dispatch_tray_action(TrayAction::RestartGui)` を呼ぶと、`TrayDispatchOutcome::None` を返し、`quit_committed`、`bridge`、`gui_restart_confirmation` を変えない。
- `I5`: `commit_restart_exit` の後、`stop_engine_on_exit == false` かつ `quit_committed == true` であり、`stop_engine_and_shutdown` は呼ばれていない。
- `I6`: 子プロセスの起動に失敗したとき、`quit_committed == false` のままで、`bridge` は残り、`last_error` は `Some` である。
- `I7`: `parse_wait_pid` は、`1` から `2147483647` までの十進の整数の文字列のときだけ `Some` を返す。
- `I8`: `rg -n 'execv|\.exec\(|CommandExt|"open"|"/usr/bin/open"' crates/voxid-gui/src/gui_restart.rs` は一致なし（終了コード 1）を返す（再 exec と `open` を使わない）。終了コード 2（ファイルが無い）は満たさない。コメントの中の語も一致するので、このファイルのコメントにもこれらの語を書かない。
- `I9`: 有効の条件を満たし、ほかの確認が開いておらず、ガードの理由が一つ以上あるとき、`dispatch_tray_action(TrayAction::RestartGui)` は `ShowGuiRestartConfirmation` を返し、`gui_restart_confirmation` は `Some`、`window_visible == true`、`tray_resident == false`、`quit_committed == false` である。
- `I10`: 有効の条件を満たし、ほかの確認が開いておらず、ガードの理由が空のとき、`dispatch_tray_action(TrayAction::RestartGui)` は `TrayDispatchOutcome::RestartGui` を返し、`gui_restart_confirmation` は `None` のままである。
- `I11`: `cancel_gui_restart` の後、`gui_restart_confirmation` は `None`、`quit_committed == false` で、`bridge` は残る。
- `I12`: `confirm_gui_restart(launcher)` は、有効の条件を満たすときはガードの理由があっても起動器をちょうど一回呼び、条件を満たさないときは起動器を呼ばずに `false` を返す。どちらの場合も、戻った後の `gui_restart_confirmation` は `None` である。
- `I13`: 有効の条件を満たし、`gui_restart_confirmation` が `Some` のときの `dispatch_tray_action(TrayAction::RestartGui)` は `ShowGuiRestartConfirmation` を返し、`gui_restart_confirmation` を変えない。`quit_confirmation` か `restart_confirmation` が `Some` のときは `ShowWindowFromTray` を返し、その確認を変えず、`gui_restart_confirmation` は `None` のままである。
- `I14`: `gui_restart_confirmation` が `Some` のときに `request_quit_with_predicates`（どの `QuitRequestSource` でも）か `request_daemon_restart` を呼ぶと、戻った後の `gui_restart_confirmation` は `None` である。
- `I15`: `build_gui_restart_confirmation_plan` は、理由が空のとき `None` を返し、空でないとき `cancel_label == "Cancel"` かつ `proceed_label == "Restart GUI"` の `Some` を返す。理由が `RecordingActive` 一つのとき、`title` は `Restart GUI While Recording?` で、`message` は経過時間を `mm:ss` で含む。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `AttachedClient`、接続中、`Running` | 有効 | `I1` |
| `AttachedClient`、`Disconnected` | 有効 | `I1` |
| `AttachedClient`、`Restarting` | 無効、`None` | `I1`, `I4` |
| `AttachedClient`、`tray_resident == true` | 有効 | `I1` |
| `WasmInProcess` | 無効 | `I1` |
| 録音中でない | `RestartGui`、確認なし | `I10` |
| 録音中、`tray_resident == true` | 確認を開き、ウィンドウを出す | `I9` |
| 録音の経過が `0` ms | 確認を開き、本文は `00:00` を含む | `I9`, `I15` |
| 再起動の確認を開いたまま `Restart GUI` | 確認は一つのまま | `I13` |
| 終了確認を開いたまま `Restart GUI` | 終了確認は残る、再起動の確認は開かない | `I13` |
| 再起動の確認を開いたまま `Quit GUI`、`Stop Engine & Quit`、`Cmd+Q`、`Restart Daemon` | 再起動の確認は閉じる | `I14` |
| 確認の `Cancel` | 起動しない | `I11` |
| 確認の `Restart GUI`、まだ録音中 | 起動器を一回呼ぶ | `I12` |
| 確認の `Restart GUI`、その間に `Restarting` になった | 起動しない、`false` | `I12` |
| 理由が空 | `None` | `I15` |
| `args` が空 | `args` は空 | `I3` |
| `args` が一つ | 同じ一つ | `I3` |
| `args` が `-c`、空白を含むパス | 二つのまま順も同じ | `I3` |
| `args` に UTF-8 でない `OsString` | そのまま | `I3` |
| `VOXID_GUI_RESTART_WAIT_PID` が無い、空、`0`、`-1`、`abc`、`2147483648`、`4294967296` | `None` | `I7` |
| `VOXID_GUI_RESTART_WAIT_PID` が `1`、`2147483647` | `Some` | `I7` |
| 子の起動の失敗（存在しない `exe`） | 終了しない | `I6` |

## 受けいれ条件

自動で確かめる条件は、次のとおりである。

- `A1`: `I1` から `I7` と、`I9` から `I15` を確かめるテストが `cargo test -p voxid-gui` で通る。
- `A2`: `I8` の `rg` が終了コード 1 を返す。
- `A3`: 既存のトレイと確認のテスト（`crates/voxid-gui/tests/adr0164_tray_snapshots.rs`、`adr0174_tray_daemon_status_and_restart.rs`、`adr0175_macos_cmd_q_and_quit_confirmation.rs`、`adr0185_tray_resident_on_gui_close.rs`、`adr0220_tray_restart_reconnect.rs`）が、本 ADR の変更の後も通る。
- `A4`: Unix と Windows で、`voxid-gui` の実体の代わりに短く眠る子を起動して `VOXID_GUI_RESTART_WAIT_PID` に生きている PID を渡したとき、待ちがその PID の終了の後に戻ることを、統合テストで確かめる。

実機で手で確かめる条件は、次のとおりである。

- `A5`（macOS）: `Voxid.app` を `/Applications` から起動し、常駐デーモンに接続した状態で、メニューバーの `Restart GUI` を選ぶ。古いウィンドウが閉じ、新しいウィンドウが開き、Dock とメニューバーのアイコンが一つずつになること、`Daemon: Running (PID n)` の `n` が変わらないこと、音声が途切れないこと、マイクの権限の確認が再び出ないことを確かめる。
- `A6`（macOS）: トレイ常駐の状態で録音を始め、`Restart GUI` を選ぶ。ウィンドウが出て `Restart GUI While Recording?` の確認が出ること、`Cancel` では何も変わらないこと、もう一度選んで `Restart GUI` を押すと GUI が入れ替わり、録音が途切れずに続くことを確かめる。
- `A7`（macOS または Linux）: 端末から `voxid-gui --config <既定でないパス>` で起動して `Restart GUI` を選び、新しい GUI が同じ `config.toml` を使うことを確かめる。
- `A8`（Linux）: システムトレイの `Restart GUI` で、トレイのアイコンが一つのまま GUI が入れ替わることを確かめる。
- `A9`（Windows）: システムトレイの `Restart GUI` で、トレイのアイコンが一つのまま GUI が入れ替わり、音声が途切れないことを確かめる。

## テスト設計

- 単体テスト（`crates/voxid-gui/src/tray.rs`、`quit_guard.rs`、`gui_restart.rs`）: 境界の表の各行を、`root_adr0227_i1_…`、`root_adr0227_i3_…`、`root_adr0227_i7_…`、`root_adr0227_i15_…` の名前で書く。
- 結合テスト（`crates/voxid-gui/tests/adr0227_tray_restart_gui.rs`）: `VoxidApp` に模擬の `TrayBackend` を付け、`RestartGui` を流して `I4`、`I9`、`I10`、`I13` を確かめる。録音中の状態は、0175 のテストと同じく `bridge` を `None` にして `state.audio_status.recording_active` を真にして作る。`I14` は、再起動の確認を開いた後に `request_quit_with_predicates` と `request_daemon_restart` を呼んで確かめる。`I5`、`I6`、`I11`、`I12` は、`execute_gui_restart` と `confirm_gui_restart` に `GuiRestartLauncher` の模擬（呼ばれた回数を記録するものと、常に失敗するもの）を渡して確かめる。
- `A4` は、`#[cfg(unix)]` の結合テストでは `std::process::Command::new("sleep").arg("0.3")`、`#[cfg(windows)]` の結合テストでは `std::process::Command::new("powershell").args(["-NoProfile", "-Command", "Start-Sleep -Milliseconds 300"])` の子の PID を `wait_for_pid_exit` に渡し、戻るまでの時間が子の終了の後であることを確かめる。
- `A5` から `A9` は、上の受けいれ条件の手順で手で確かめる。

## トレードオフ

- 録音中の確認（採った案）と確認なしの比較: `AttachedClient` では GUI の再起動は録音を止めないので、確認はクリックを一つ増やすだけで、録音を守るためには要らない。しかし、指示者は、利用者が録音中と気づかずに GUI を再起動することを防ぐために確認を出すと決めた。確認は録音中にしか出ないので、ふだんの再起動の手間は増えない。
- 別のオーバーレイ（採った案）と 0175 の `QuitConfirmation` の再利用の比較: 再利用すれば状態の型が増えない。しかし、0175 の確認のボタン（`Quit GUI (Keep Recording)`、`Stop Recording & Quit`）と `execute_quit` の経路は終了のためのもので、トレイが動いているときは `EnterTrayResident` になり、再起動にならない。0174 が `Restart Daemon` の確認を 0175 と別の状態にした（調査した事項の 4）のと同じ理由で、別のオーバーレイにした。
- 直接の起動（採った案）と `open -n -a Voxid.app --args …` の比較: `open` は Launch Services を通るので、macOS の上でのアプリの扱いが Finder からの起動と同じになる。しかし、`open` は古い GUI がまだ動いているときに `-n` が無いと古い GUI を前に出すだけで、`-n` を付けると二重起動の競合を待ちなしで起こす。また、バンドルの外では使えない。推測（未確認）: 直接の起動でも、実行ファイルが `Contents/MacOS` にあるので、AppKit はバンドルを見つけ、Dock のアイコンと権限はバンドルのものになる。これは `A5` で確かめる。
- PID の待ち（採った案）とパイプの EOF の待ちの比較: パイプを子に継がせれば、PID の再利用の心配が無い。しかし、Rust の `Command` は既定で `O_CLOEXEC` を付けるので、継がせるには `unsafe` の `pre_exec` か `libc` の直接の操作が要る。10 秒の上限と 50 ms の間隔では、PID の再利用が起きる見込みは小さい（推測）。
- 推測（未確認）: Linux で、パッケージの更新で実行ファイルが差し替えられた後は、`current_exe()` が ` (deleted)` の付いたパスを返し、起動に失敗する。このときは `I6` のとおり古い GUI が残り、`last_error` に理由が出る。
- 確認はガードの理由だけを見るので、GUI の上の未完了の操作（開いているダイアログの入力など）は確認なしに失われる。保存待ちの `config.toml` だけは書き出す。

## 参考文献

- [root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [root ADR 0164](0164-system-tray-menubar-status-and-bypass.md)
- [root ADR 0174](0174-tray-daemon-status-and-restart.md)
- [root ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md)
- [root ADR 0185](0185-keep-tray-visible-on-gui-close-while-daemon-running.md)
- [root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md)
- [root ADR 0226](0226-gui-always-attaches-to-daemon.md)
