# ADR 0185: デーモン稼働中の GUI 閉鎖時にシステムトレイを常駐維持する

Status: superseded-pending {"changes":[{"part":"実装すること / 3. 非表示（トレイ常駐）中の CPU 使用率最小化","by":["docs/adr/0243-poll-daemon-off-ui-thread.md"],"kind":"supplement","note":"1000 ms ごとの軽量な状態確認を、UI スレッドで待たずに問い合わせのスレッドから行う。接続が一つ増える。"},{"part":"実装すること / 3. 非表示（トレイ常駐）中の CPU 使用率最小化","by":["docs/adr/0253-attach-automatically-when-late-daemon-answers.md"],"kind":"supplement","note":"未接続のときは 2 秒おきに接続を試す。"}],"depends":["docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0164-system-tray-menubar-status-and-bypass.md","docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0175-macos-cmd-q-and-quit-confirmation.md"]}

## 文脈

実機での検証において、指示者からメニューバーのデーモン状態表示と再起動操作は正常に動作するものの、`Cmd+Q` で `voxid-gui` を閉じるとデーモンが稼働中であってもメニューバーから voxid のトレイアイコンが消える点が報告された。
[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) では常駐デーモンをオーディオ処理の主所有者とし、GUI を閉じても音声処理と録音を継続する契約を定めている。
しかし現状の実装では、[ADR 0164](0164-system-tray-menubar-status-and-bypass.md) の `tray-icon` が `voxid-gui` プロセス内部に生成されるため、`DetachKeepDaemon` 経路でプロセスごと終了するとトレイアイコンも同時に消滅する。

その結果、利用者は GUI を閉じた後にメニューバーからデーモンの稼働確認、[ADR 0174](0174-tray-daemon-status-and-restart.md) の再起動、マスターバイパス切替、OS ミュート切替、GUI の再表示、および完全終了（`Stop Engine & Quit`）を行えない。

一方で、[ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) が定めた終了ガード（録音中の確認ダイアログ）と、`EmbeddedInGui` または `StopEngine` 時の完全終了の振る舞いは維持する必要がある。

本 ADR は、`system-tray` 有効かつ常駐デーモン接続時（`RuntimeMode::AttachedClient`）の `DetachKeepDaemon` 操作をプロセス終了ではなく「トレイ常駐モード（ウィンドウ非表示、低 CPU 待機）」へ変更する設計を定める。
あわせて、macOS の Dock 表示切替、ウィンドウ非表示中のポーリング停止と軽量状態更新、`Show Window` による即時再表示、および [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) のステータス遷移方針を記録する。

## 調査した事項

`main` ブランチ（`798e70b`）の `crates/voxid-gui` ソースコードおよび依存クレート `gpui 0.3.0` / `gpui_platform_macos 0.3.0` を調査し、以下の事実を確認した。

- **すべての終了入口が `DetachKeepDaemon` でプロセス終了と切断を実行している**:
  [crates/voxid-gui/src/quit_guard.rs](../../crates/voxid-gui/src/quit_guard.rs#L5-L20) は 5 つの `QuitRequestSource`（`CmdQ`、`MenuQuit`、`WindowClose`、`TrayQuitGui`、`TrayStopEngineAndQuit`）と 2 つの `QuitTargetMode`（`DetachKeepDaemon`、`StopEngine`）を定義する。
  [crates/voxid-gui/src/quit_guard.rs](../../crates/voxid-gui/src/quit_guard.rs#L114-L137) の `resolve_quit_target_mode` は、`AttachedClient` かつ `daemon_connected` のとき、`TrayStopEngineAndQuit` 以外の全入口を `DetachKeepDaemon` へ解決する。
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4969-L5008) の `execute_quit` は、`DetachKeepDaemon` 時にも `bridge.shutdown()` を呼んで `self.quit_committed = true` を設定する。
  [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1445-L1447) の `GuiEngineBridge::is_connected()` は `!self.shut_down && self.daemon_lifecycle_state.is_connected()` であり、`bridge.shutdown()`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3259-L3318)）は `self.shut_down = true` と `self.daemon_lifecycle_state = DaemonLifecycleState::Stopped` を設定するため、仮にプロセスを残しても永続的に `false` になる。
  さらに呼び出し元の [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L364-L381)（`QuitVoxid` は `MenuQuit` として渡される）、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12627-L12635)（ルート `.on_key_down`）、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L15122-L15130)（Settings モーダル `.on_key_down`）、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L15996-L16010)（`quit-confirm-keep-btn`）、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L16012-L16024)（`quit-confirm-stop-btn`）、および [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L468-L477)（`start_system_tray_loop`）はいずれも `DetachKeepDaemon` で `cx.quit()` を実行する。
- **ウィンドウ閉鎖が非 macOS で自動終了を招く構造である**:
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12546-L12555) の `window.on_window_should_close` は `matches!(outcome, QuitRequestOutcome::ProceedQuit(_))` を返し、そのままウィンドウを破棄する。
  `gpui-0.3.0/src/app.rs:531-539` の `QuitMode::Default` は macOS で `Explicit`、その他 OS で `LastWindowClosed` として振る舞うため、非 macOS では最後のウィンドウを閉じるとプロセスが終了する。
  またウィンドウが破棄されると、[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L455-L463) の `SetWindowVisible(true)`（現在は `cx.activate(true)` のみ）ではウィンドウを再表示できない。
- **トレイバックエンドと OS ミュート保護は `voxid-gui` 内に属する**:
  [crates/voxid-gui/Cargo.toml](../../crates/voxid-gui/Cargo.toml#L13-L33) では `system-tray = ["dep:tray-icon"]` が `native-window` と独立した feature として定義されている。
  [crates/voxid-gui/src/tray_native.rs](../../crates/voxid-gui/src/tray_native.rs#L20-L32) の `NativeTrayBackend` は `main.rs` の [start_system_tray_loop](../../crates/voxid-gui/src/main.rs#L419-L481) が 100 ms 周期で `app.poll_tray_backend(&mut tray_backend)` を呼ぶことで駆動される。
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1586-L1595) の `cx.on_app_quit` および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12529-L12538) の `Drop for VoxidApp` は `should_restore_os_mute_on_exit()`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4925-L4928)）を満たすときのみ `restore_os_output_mute_on_exit()` を呼び、`AttachedClient` のままプロセスを維持すれば `os_output_mute_guard` も保持される。
- **トレイのメニュー項目と状態取得経路にギャップがある**:
  [crates/voxid-gui/src/tray.rs](../../crates/voxid-gui/src/tray.rs#L17-L24) は `Show Window`、`Hide Window`、`Quit GUI`、および `Stop Engine & Quit` のラベルを定義し、[build_tray_menu_snapshot](../../crates/voxid-gui/src/tray.rs#L269-L300) は `AttachedClient` かつ再起動中以外のときに `quit_gui_enabled = true` を返す。
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4835-L4866) の `tray_status_inputs` と `tray_menu_snapshot` はキャッシュ済みの `self.state.audio_status` と `bridge.daemon_lifecycle_state()` を読むだけであり、`poll_tray_backend`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5156-L5167)）は `IpcRequest::Status` を自発的に送信しない。
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5104-L5107) の `TrayAction::ToggleWindowVisibility` は `self.window_visible` を反転するだけである。
- **非表示中も 30 fps 周期タスクが波形と状態を処理し続ける**:
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1107) は `UI_TICK_INTERVAL_MS = 33`（約 30 fps）を定義し、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1432-L1447) のタイマーが `app.tick_ui()`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1913-L1958)）を無条件に呼び出す。
  `tick_ui` は `self.window_visible` を参照せずに `tick_waveform()`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2567-L2629)、`bridge.drain_waveform_buckets` の呼び出しと `self.state.histories` 更新）、`tick_loading()`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1888-L1909)）、`cpu_sampler.sample(now_ms)`、および `tooltip_state.tick(now_ms)` を実行する。
  なお、`drain_waveform_buckets`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3195-L3241)）は共有メモリリーダーがない場合に `IpcRequest::PollTelemetry` を 25 ms 間隔で送信する。
  一方、`se_queue_statuses()`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L13107-L13112)）は独立タイマーではなく描画パス内の 3 箇所（[app.rs](../../crates/voxid-gui/src/app.rs#L8816)、[app.rs](../../crates/voxid-gui/src/app.rs#L9342)、[app.rs](../../crates/voxid-gui/src/app.rs#L13489)）から呼ばれるため、`render()` を止めれば自動的に停止する。
- **GPUI 0.3.0 は macOS の `ActivationPolicy` 切替と `Application::on_reopen` を標準提供する**:
  `gpui-0.3.0/src/platform.rs:169-175` は `ActivationPolicy::Regular` と `ActivationPolicy::Accessory` を定義し、`gpui-0.3.0/src/app.rs:2362-2372` の `App::set_activation_policy` が `gpui_platform_macos-0.3.0/src/platform.rs:655-666` の `NSApplication::setActivationPolicy:` を呼び出す。
  `gpui-0.3.0/src/app.rs:2367-2369` の文書コメントには、`Regular` へ戻した後はメニューバー再表示のため `Self::activate` を呼ぶ必要がある旨が明記されている。
  さらに `gpui-0.3.0/src/app.rs:374-385` の `Application::on_reopen` は、`application().run(...)` の呼び出し前に登録することで Dock アイコンクリック等の再起動通知を受け取れる。
- **未確認事項**:
  macOS 実機で `ActivationPolicy::Accessory` 切替と `cx.hide()` を組み合わせた際に、`tray-icon` のステータスバーアイテムが維持されつつ Dock アイコンだけが消え、`Show Window` 後の `ActivationPolicy::Regular` と `cx.activate(true)` でアプリメニューバーとキーボードフォーカスが確実に復帰するかは未確認である。
  また、Windows および Linux（`ksni`）でウィンドウを非表示にした際に `cx.hide()` で期待どおりウィンドウのみが隠れ、タスクバーまたはトレイからの復帰が成立するかも未確認である。

## 案の比較

`DetachKeepDaemon` 時にトレイアイコンを維持する方法として、案 A（`voxid-gui` をトレイ常駐モードで維持する）と案 B（別バイナリ `voxid-tray` へ分離する）を比較した。

| 比較観点 | 案 A: `voxid-gui` をトレイ常駐モードで維持（採用） | 案 B: 別バイナリ `voxid-tray` 分離 |
| --- | --- | --- |
| 保守コスト | 既存の `tray.rs`、`tray_native.rs`、`GuiEngineBridge`、`os_output_mute_guard` をそのまま再利用できる。変更は終了確定時の分岐と非表示中の省電力制御に限定される | 3 つ目のバイナリ、パッケージング、CI ビルド対象を追加し、トレイロジックとデーモン再起動ロジックを共有クレートへ切り出す必要がある。`voxid-tray` と `voxid-gui` の単一インスタンス制御も追加される |
| IPC 負荷と操作応答 | `PersistentIpcClient` は 1 本のみで、非表示中は波形購読と描画を停止して軽量な状態確認（1 Hz）だけを行う。`Show Window` は既存ウィンドウの即時再表示で遅延が極めて小さい | トレイと GUI で二重の IPC 接続または GUI 間 IPC が必要になる。`Show Window` 時に `voxid-gui` を起動し直す場合、起動と初期同期に待ち時間が発生する |
| [ADR 0174](0174-tray-daemon-status-and-restart.md) 互換 | `DaemonLifecycleState`、`RestartConfirmationState`、`os_output_mute_guard` の単一所有権を崩さずに維持できる | `os_output_mute_guard` と録音中再起動確認ダイアログの所有権がプロセス間で分断され、`RestartConfirmationState` の受け渡し再設計が必要になる |
| [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) 互換 | 既存の `QuitRequestSource`、`QuitGuardReason`、`QuitConfirmationState` をそのまま再利用し、`DetachKeepDaemon` の着地処理だけを「終了」から「トレイ常駐へ遷移」へ差し替えるだけで済む | 録音中確認ダイアログを出すために `voxid-gui` を起動するか、トレイ側にも別 UI の確認ダイアログを重複実装する必要がある |
| 待機メモリ（RSS） | GPUI ランタイムとウィンドウ構造体を保持する分だけ常駐 RSS は案 B より大きい | トレイ専用プロセスだけを残すため最小 RSS になる |

保守コスト、IPC 負荷、即時再表示の応答性、および [ADR 0174](0174-tray-daemon-status-and-restart.md) / [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) との互換性を総合的に評価し、本 ADR では **案 A（`voxid-gui` トレイ常駐モード）** を採用する。
待機 RSS が実機計測で問題になった場合にのみ、案 B を後続 ADR で再検討する。

## 実装すること

### 1. トレイ常駐モードへの遷移契約（`DetachKeepDaemon`）

`system-tray` feature が有効であり、かつ `RuntimeMode::AttachedClient` で常駐デーモンへ接続中の場合、`QuitRequestSource::CmdQ`、`MenuQuit`、`WindowClose`、および `TrayQuitGui` の承認（非録音時の即時実行、または確認ダイアログでの `QuitKeepDaemonRunning` / `StopActiveAndQuit` 選択）はプロセス終了ではなく `EnterTrayResident` へ着地する。
遷移時の責務は、`cx` を受け取らない `VoxidApp::execute_quit` と各呼び出し側（`cx` を保持する UI / トレイ層）で次のとおり分離する。

- `VoxidApp::execute_quit` の責務: `resolve_quit_execution_action(mode, self.tray_active)` が `EnterTrayResident` を返した場合、`stop_guards_first == true` なら先に `stop_active_guards` を実行し、続けて `bridge.flush_pending_save()`、`self.window_visible = false`、`self.tray_resident = true`、`self.last_hidden_status_poll_ms = None`、および `self.quit_confirmation = None` のみを実行する。`bridge.shutdown()`、`bridge.stop_engine_and_shutdown()`、`restore_os_output_mute_on_exit()`、および `self.quit_committed = true` は実行しない。
- 呼び出し側の責務: `main.rs` の `QuitVoxid` / `start_system_tray_loop`、`app.rs` のルート `.on_key_down` / Settings モーダル `.on_key_down` / `window.on_window_should_close` / `quit-confirm-keep-btn` / `quit-confirm-stop-btn` は、`EnterTrayResident` のときに macOS では `cx.set_activation_policy(ActivationPolicy::Accessory)` を呼んでから `cx.hide()` を実行し、`cx.quit()` を呼ばない。

このとき `PersistentIpcClient` と `NativeTrayBackend` は生存し続けるため、メニューバーのトレイアイコンは消えず、`DaemonLifecycleState`、`Master Bypass`、`OS Mute`、`Restart Daemon`、`Show Window`、および `Stop Engine & Quit` の全操作が継続利用できる。

一方で、次のいずれかの場合は従来どおり完全終了（トレイアイコンごとプロセス終了）を実行する。

- `QuitTargetMode::StopEngine`（`EmbeddedInGui` モードでの全終了入口、デーモン未接続時、および `TrayStopEngineAndQuit`）: [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) の録音確認を経た上で、`execute_quit` が `stop_active_guards`、`flush_pending_save()`、`restore_os_output_mute_on_exit()`、および `bridge.stop_engine_and_shutdown()` を実行し、呼び出し側が `cx.quit()` を実行する。
- `system-tray` feature が無効なビルド（または初期化時にトレイバックエンドが利用不可だった環境、`self.tray_active == false`）: 戻れるトレイ入口が存在しないため、[ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) どおり `DetachAndExitProcess` として `execute_quit` が `bridge.shutdown()` を実行し、呼び出し側が `cx.quit()` を呼んで常駐デーモンは生かしたまま GUI を終了する。

### 2. `WindowClose`、`Hide Window`、`Show Window`、および macOS Dock 表示切替

ウィンドウ閉鎖時の意図しないプロセス終了とウィンドウ破棄を防ぐため、`system-tray` が稼働中のデスクトップビルドでは `cx.set_quit_mode(gpui::QuitMode::Explicit)` を設定し、`window.on_window_should_close` の戻り値と終了実行を統一する。
`window.on_window_should_close` は、`DetachKeepDaemon` が `EnterTrayResident` へ解決された場合に macOS で `ActivationPolicy::Accessory` へ切り替えて `cx.hide()` を呼び、`cx.quit()` を呼ばずに `false` を返してウィンドウ破棄を阻止する。
`QuitMode::Explicit` 下ではウィンドウを閉じてもプロセスが自動終了しないため、`DetachAndExitProcess` または `StopEngineAndExitProcess` のときは `window.on_window_should_close` が `cx.quit()` を呼んでから `true` を返す。

トレイメニューの `Hide Window`（`TrayAction::ToggleWindowVisibility` で `window_visible` を `false` にする場合）と `EnterTrayResident` は、どちらもウィンドウ非表示と省電力状態（第 3 節）へ入る点で共通させる。
macOS における Dock 表示切替だけを用途別に次のとおり分離する。

| 状態遷移 | `window_visible` | `tray_resident` | ウィンドウ操作 | macOS `ActivationPolicy` |
| --- | --- | --- | --- | --- |
| 起動時、`Show Window`、`on_reopen`、確認ダイアログ表示 | `true` | `false` | `cx.activate(true)`（ウィンドウ前面化） | `ActivationPolicy::Regular` に切替後に `cx.activate(true)` |
| トレイ `Hide Window` | `false` | `false` | `cx.hide()`（ウィンドウ隠蔽） | `ActivationPolicy::Regular` を維持（Dock から復帰可） |
| `DetachKeepDaemon`（`Cmd+Q`、`Quit voxid`、`WindowClose`、`Quit GUI`） | `false` | `true` | `cx.hide()`（ウィンドウ隠蔽） | `ActivationPolicy::Accessory` に切替（Dock から隠しメニューバーに常駐） |
| `StopEngine`（`Stop Engine & Quit`、`EmbeddedInGui` 終了） | 終了 | 終了 | `cx.quit()`（プロセスとトレイを終了） | 終了 |

OS からの再オープン通知に対応するため、`application().run(...)` の呼び出し前に `Application::on_reopen` を登録し、`Rc<RefCell<Option<Entity<VoxidApp>>>>` 経由で `VoxidApp` を取得して `Show Window` と同一の復帰経路を呼ぶ。

終了経路の一貫性を保つため、`main.rs` の `QuitVoxid` アクションは `MenuQuit` のまま維持しつつ、`QuitRequestSource::CmdQ`、`MenuQuit`、`WindowClose`、`TrayQuitGui`、および `TrayStopEngineAndQuit` の全入口が同一の `resolve_quit_execution_action` を通ることを保証する。

非表示中に `ShowConfirmation`（録音中の終了確認）または `ConfirmRestartWhileRecording`（録音中の再起動確認）が返った場合は、`tray_resident` を `false`、`window_visible` を `true` へ戻し、`ActivationPolicy::Regular` と `cx.activate(true)` で必ず前面表示する。

トレイメニューの `quit_gui` 項目については、既存ラベル `Quit GUI` と内部 ID `quit_gui` の互換性を維持する。
`tray_resident == true`（すでにウィンドウを閉じてトレイ常駐中）のときは `quit_gui_enabled` を `false` にして無意味な再操作を抑止し、代わりに `toggle_window`（`Show Window`）と `stop_engine_and_quit`（`Stop Engine & Quit`）で操作意図を明確にする。

### 3. 非表示（トレイ常駐）中の CPU 使用率最小化

`self.window_visible == false` の間は、`tick_ui()`（33 ms 周期）の先頭で `self.poll_daemon_restart()`、`self.poll_config_watch()`、および（`self.bridge` が `Some` の場合）`let _ = bridge.flush_debounced_save()` のみを行い、戻り値の変更有無にかかわらず `false` を返して早期リターンする。
この早期リターンにより、非表示中は以下の高頻度処理を完全に停止する。

- `tick_waveform()` のスキップ: `TelemetryShmReader::drain_into`、`IpcRequest::PollTelemetry` フォールバック、SPSC リングへの push、`self.state.histories` への蓄積とデシメーションを一切実行しない。
- `cx.notify()` の抑止: 非表示中は `tick_ui()` が `false` を返すことに加え、[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L445-L447) の `start_system_tray_loop` でも `cx.notify()` 呼び出し条件を `app.window_visible && !outcomes.is_empty()` に限定し、GPUI の `render()`、波形描画、および `render()` 内に存在する `se_queue_statuses()` 呼び出し（[app.rs](../../crates/voxid-gui/src/app.rs#L8816)、[app.rs](../../crates/voxid-gui/src/app.rs#L9342)、[app.rs](../../crates/voxid-gui/src/app.rs#L13489)）を発火させない。
- `tick_loading()` および UI タイマーのスキップ: `poll_buffer_switch`、`poll_asset_scan`、`poll_external_asset_import`、`poll_driver_install`、`poll_voice_calibration`、`poll_recording_folder_picker`、`poll_asset_folder_picker`、`poll_monitor_device_switch`、`drain_bridge_warnings`、`loading_tracker.advance_frame()`、`cpu_sampler.sample(now_ms)`、および `tooltip_state.tick(now_ms)`（と `tooltip_state.dismiss()`）を非表示中は実行しない。`poll_config_watch()` のみ、外部設定変更の整合性維持のため `tick_ui()` 先頭の非表示分岐から直接呼ぶ。
- `bridge.take_ipc_recording_update()` および `last_recording_elapsed_sec` 更新のスキップ: 非表示中の録音状態確認は次段落の 1000 ms 軽量ステータス確認へ一本化し、未消費の IPC 録音通知は `window_visible == true` 復帰後の `tick_ui()` で処理する。

トレイアイコンとメニューの正確性を保つため、非表示中の状態監視は `VoxidApp::poll_tray_backend` が 1000 ms 周期で間引き実行する。
`start_system_tray_loop` は 100 ms 周期のメニューイベント回収を維持しつつ、`poll_tray_backend` 内で `self.window_visible == false` のときに `self.now_ms()` と `self.last_hidden_status_poll_ms` を比較し、初回（`None`）または経過時間が `TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS`（`1000` ms）以上の場合だけ `self.last_hidden_status_poll_ms = Some(now_ms)` を更新して `bridge.refresh_tray_status_lightweight()` を 1 回呼ぶ。

バックグラウンドの整合性維持としては、`tick_ui()` 先頭の非表示分岐から `self.poll_daemon_restart()`、`self.poll_config_watch()`、および `bridge.flush_debounced_save()` のみを軽量に実行する。
いずれも戻り値による `cx.notify()` は呼ばない。

`Show Window`、`Application::on_reopen`、または確認ダイアログ表示で `window_visible` が `true` に戻った瞬間は、共通の復帰処理で `self.last_hidden_status_poll_ms = None` を設定し、`bridge.drain_waveform_buckets(|_| {})` を 1 回呼んで非表示中に滞留した古いバケットを読み捨てて `telemetry_reader` を最新位置へ追いつかせた上で、`self.refresh_preflight()` と `cx.notify()` を実行して次フレームから新規バケットの蓄積と表示を即座に再開する。

### 4. 既存 [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) および [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) の `Status:` 行遷移方針

本 ADR は提案時点では `Status: proposed` であり、[ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) および [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) の本文および `Status:` 行は変更しない。
本 ADR を採択する時点では、[ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) の本文を変更せず、ステータス行の値を `superseded-pending` と次の JSON ペイロードへ遷移させる。

```json
{
  "changes": [
    {
      "part": "実装すること / 2. 終了入口の統一とモード別の後始末",
      "by": ["docs/adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md"],
      "kind": "replace",
      "note": "system-tray 有効時の DetachKeepDaemon は bridge.shutdown() と cx.quit() の代わりにトレイ常駐モード（ウィンドウ非表示、低 CPU）へ遷移する"
    },
    {
      "part": "不変条件 I4",
      "by": ["docs/adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md"],
      "kind": "supplement",
      "note": "StopEngine と非 system-tray 時の終了契約を維持しつつ、system-tray 有効時の DetachKeepDaemon で IPC 接続とトレイを保持し flush_pending_save() のみ実行する"
    }
  ],
  "depends": [
    "docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md",
    "docs/adr/0164-system-tray-menubar-status-and-bypass.md"
  ]
}
```

[ADR 0164](0164-system-tray-menubar-status-and-bypass.md) についても同様に本文を変更せず、採択時点でステータス行を `superseded-pending` と次の JSON ペイロードへ遷移させる。

```json
{
  "changes": [
    {
      "part": "実装すること / 3. メニューヘッダとクイックメニュー操作",
      "by": ["docs/adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md"],
      "kind": "replace",
      "note": "quit_gui 行の挙動を「デーモンを生かしたまま GUI とトレイを終了」から「トレイ常駐モード（ウィンドウ非表示、低 CPU）へ遷移」へ変更する"
    },
    {
      "part": "不変条件 I5",
      "by": ["docs/adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md"],
      "kind": "supplement",
      "note": "quit_gui_enabled の有効条件に !tray_resident（および ADR 0174 の !is_restarting）を加える"
    }
  ],
  "depends": [
    "docs/adr/0158-declarative-state-reconciler-architecture.md",
    "docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md"
  ]
}
```

[ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md)、[ADR 0164](0164-system-tray-menubar-status-and-bypass.md)、および本 ADR の実装と受けいれ条件がすべて完了した後に、それぞれの同じ `changes` 配列を保ったまま `superseded` へ遷移させる。

## 実装しないこと

- 別バイナリ `voxid-tray` の新設およびトレイ専用プロセスの分離（案 B は却下）。
- [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) の `TrayIconState`（5 状態）や SVG アセットの追加または変更。
- `EmbeddedInGui` モードまたは `Stop Engine & Quit` 操作時のトレイ残留（エンジンを停止する場合はトレイアイコンごと終了する）。
- OS の強制終了（`SIGKILL`、`Force Quit`）後のトレイアイコン自動再起動。
- ログイン時の GUI 自動起動（`LaunchAgent` やスタートアップ登録）の設定追加。
- 非表示中の `tray-icon` ポーリング周期の完全停止（メニュークリック応答性を保つため 100 ms のイベント回収は維持する）。

## 型とデータ構造

`crates/voxid-gui/src/quit_guard.rs` に、承認済み終了操作の着地先を表す純粋な列挙型と変換関数を追加する。

```rust
/// 承認済み終了操作の実行方法（ADR 0185）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitExecutionAction {
    /// デーモン接続とトレイを維持したままウィンドウを隠し、トレイ常駐モードへ遷移する。
    EnterTrayResident,
    /// bridge.shutdown() と cx.quit() で GUI とトレイを終了する（system-tray 無効時の DetachKeepDaemon）。
    DetachAndExitProcess,
    /// OS ミュート復元とエンジン/デーモン停止を行い、GUI とトレイを完全終了する。
    StopEngineAndExitProcess,
}

/// target_mode と system-tray 稼働可否から実行方法を決定する。
#[must_use]
pub const fn resolve_quit_execution_action(
    target_mode: QuitTargetMode,
    tray_active: bool,
) -> QuitExecutionAction {
    match target_mode {
        QuitTargetMode::StopEngine => QuitExecutionAction::StopEngineAndExitProcess,
        QuitTargetMode::DetachKeepDaemon => {
            if tray_active {
                QuitExecutionAction::EnterTrayResident
            } else {
                QuitExecutionAction::DetachAndExitProcess
            }
        }
    }
}
```

`crates/voxid-gui/src/app.rs` の `VoxidApp` と `crates/voxid-gui/src/tray.rs` に、トレイ常駐状態と軽量ポーリング間隔を追加する。

```rust
// crates/voxid-gui/src/app.rs
pub const TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS: u64 = 1_000;

pub struct VoxidApp {
    // ... 既存フィールド ...
    pub window_visible: bool,
    pub tray_resident: bool,
    pub tray_active: bool, // 初期値は false。main.rs:432-438 で NativeTrayBackend::new 成功時のみ true にする。
    last_hidden_status_poll_ms: Option<u64>,
}

// crates/voxid-gui/src/tray.rs
#[derive(Debug, Clone, Copy)]
pub struct TrayStatusInputs<'a> {
    pub daemon_connected: bool,
    pub daemon_lifecycle: &'a DaemonLifecycleState,
    pub degraded: bool,
    pub master_bypass: bool,
    pub os_muted: bool,
    pub window_visible: bool,
    pub tray_resident: bool,
    pub runtime_mode: RuntimeMode,
    pub status: Option<&'a AudioEngineStatus>,
    pub cpu_usage_pct: Option<f32>,
}

// QuitRequestOutcome（crates/voxid-gui/src/quit_guard.rs）は既存互換のためバリアント名を変更せず、
// 呼び出し側（main.rs / on_key_down / on_window_should_close / quit-confirm-keep-btn / quit-confirm-stop-btn）が
// `resolve_quit_execution_action(mode, app.tray_active)` で挙動を分岐する。
// これにより ADR 0175 の既存ユニットテストのシグネチャ破壊を避ける。

// TrayDispatchOutcome（crates/voxid-gui/src/tray.rs）に追加するバリアント。
pub enum TrayDispatchOutcome {
    // ... 既存バリアント ...
    EnterTrayResident,
    ShowWindowFromTray,
}
```

`tray_active` は `VoxidApp` 初期化時点で `false` とし、[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L432-L438) の `start_system_tray_loop` で `NativeTrayBackend::new(&initial)` が `Ok(backend)` を返した直後にのみ `true` を設定する。
初期化失敗時、`system-tray` feature 無効ビルド、`wasm32`、およびヘッドレス単体テストでは既定値 `false` のままとなる。

`TrayDispatchOutcome::ShowWindowFromTray` と `SetWindowVisible(true)` は次のとおり役割を分ける。
`SetWindowVisible(true)` は `Hide Window`（`tray_resident == false` かつ `window_visible == false`）からの復帰で使われ、`start_system_tray_loop` は共通の復帰処理と `cx.activate(true)` のみを実行する。
`ShowWindowFromTray` はトレイ常駐モード（`tray_resident == true`）からの復帰で使われ、`tray_resident = false` かつ `window_visible = true` に戻した上で、`start_system_tray_loop` が macOS の `ActivationPolicy::Regular` 切替、`cx.activate(true)`、および `cx.notify()` を実行する。
また、`EnterTrayResident` を受け取った `start_system_tray_loop` は macOS の `ActivationPolicy::Accessory` 切替と `cx.hide()` を実行し、`cx.quit()` を呼ばずにループを継続する。
`QuitGuiKeepDaemon`（`tray_active == false` で `DetachAndExitProcess` となる場合）および `StopEngineAndQuit` を受け取った場合は、`execute_quit` 実行後に `cx.quit()` を呼んでループを抜ける。

`TrayStatusInputs` への `tray_resident: bool` 追加に伴い、`build_tray_menu_snapshot` の `quit_gui_enabled` 計算に `!inputs.tray_resident` を追加し、既存の全構築箇所を更新する。
対象箇所は `crates/voxid-gui/src/app.rs:4849`（`tray_status_inputs`）、`crates/voxid-gui/src/tray.rs:615, 629, 643, 657, 671`、`crates/voxid-gui/src/main.rs:68`、`crates/voxid-gui/tests/adr0164_tray_snapshots.rs:128, 397, 410, 423`、および `crates/voxid-gui/tests/adr0174_tray_daemon_status_and_restart.rs:194` である。

`crates/voxid-gui/src/bridge.rs` には、波形を一切ドレインせず内部にタイマーも持たない軽量ステータス確認 `pub fn refresh_tray_status_lightweight(&mut self) -> Option<AudioEngineStatus>` を追加する。
この関数は `AttachedClient` 時に呼び出されるたびに `IpcRequest::Status` を 1 回だけ送信し、成功時は `daemon_lifecycle_state` を `Running { pid }` へ維持しつつ `AudioEngineStatus` を返し、失敗時は `observe_ipc_error(&err)` を通じて切断やエラー状態を `daemon_lifecycle_state` へ反映する。
1000 ms の間引き判定は `bridge.rs` ではなく `VoxidApp::poll_tray_backend` が `self.now_ms()` と `self.last_hidden_status_poll_ms` を用いて行う。

## 不変条件

- `I1`: `resolve_quit_execution_action(target_mode, tray_active)` は、`target_mode == StopEngine` で常に `StopEngineAndExitProcess`、`target_mode == DetachKeepDaemon && tray_active == true` で `EnterTrayResident`、`target_mode == DetachKeepDaemon && tray_active == false` で `DetachAndExitProcess` を返す。
- `I2`: `EnterTrayResident` の実行時、`execute_quit` は `flush_pending_save()`（`stop_guards_first == true` の場合は先に `stop_active_guards`）を実行する一方、`bridge.shutdown()`、`bridge.stop_engine_and_shutdown()`、`restore_os_output_mute_on_exit()`、および `self.quit_committed = true` のいずれも実行せず、呼び出し側も `cx.quit()` を呼ばず、`window_visible == false` かつ `tray_resident == true` かつ `is_connected() == true` を維持する。
- `I3`: `tray_resident == true` かつ `window_visible == false` のとき、`build_tray_menu_snapshot` は `window_toggle_label == "Show Window"` かつ `quit_gui_enabled == false` を返し、`TrayAction::ToggleWindowVisibility` の受信で `window_visible == true` かつ `tray_resident == false` かつ `ShowWindowFromTray` へ遷移する。
- `I4`: `window_visible == false` の間に `tick_ui()` が呼ばれたとき、先頭で `poll_daemon_restart()`、`poll_config_watch()`、および `bridge.flush_debounced_save()` のみを実行して `false` を返し、`tick_waveform()`（SHM 波形ドレインと `histories` 更新）、`tick_loading()` 内の残り全ポーリング（`poll_buffer_switch`、`poll_asset_scan`、`poll_external_asset_import`、`poll_driver_install`、`poll_voice_calibration`、`poll_recording_folder_picker`、`poll_asset_folder_picker`、`poll_monitor_device_switch`、`drain_bridge_warnings`、`loading_tracker.advance_frame()`）、`bridge.take_ipc_recording_update()`、`cpu_sampler.sample()`、および `tooltip_state.tick()` は実行されない。また `main.rs` の `start_system_tray_loop` も `window_visible == false` の間は `cx.notify()` を発火しない。
- `I5`: `window_visible == false` かつ `tray_active == true` の間、`VoxidApp::poll_tray_backend` は `self.now_ms()` と `self.last_hidden_status_poll_ms` の差が `TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS`（`1000` ms）未満の連続呼び出しでは `bridge.refresh_tray_status_lightweight()` を呼ばず、初回（`None`）または間隔経過後のみ 1 回だけ呼んで `daemon_lifecycle_state` と録音状態を更新する。
- `I6`: `StopEngine` 経路（`EmbeddedInGui` での `Cmd+Q` / `WindowClose` / `MenuQuit`、または `AttachedClient` での `TrayStopEngineAndQuit`）および `tray_active == false` での `DetachKeepDaemon` では、トレイ常駐モードへ遷移せず、[ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) どおり録音中確認ダイアログと完全終了（またはデタッチ終了）を実行する。
- `I7`: `window_visible == false` の状態で `ShowConfirmation`（録音中の終了確認）または `ConfirmRestartWhileRecording`（録音中の再起動確認）が発生した場合、`window_visible == true` かつ `tray_resident == false` へ遷移してウィンドウ前面化（macOS では `ActivationPolicy::Regular` と `cx.activate(true)`）を要求する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `resolve_quit_execution_action(DetachKeepDaemon, true)` | `EnterTrayResident` | `I1` |
| `resolve_quit_execution_action(DetachKeepDaemon, false)` | `DetachAndExitProcess` | `I1` |
| `resolve_quit_execution_action(StopEngine, true)` / `(StopEngine, false)` | どちらも `StopEngineAndExitProcess` | `I1` |
| `AttachedClient` 接続中かつ `tray_active == true` で非録音の `Cmd+Q` / `MenuQuit` / `WindowClose` / `TrayQuitGui` | `flush_pending_save()` 実行、`bridge.shutdown()` 未実行、`cx.quit()` 未実行、`window_visible == false`、`tray_resident == true`、トレイアイコン維持 | `I2, I3` |
| 録音中に `AttachedClient` かつ `tray_active == true` で `Cmd+Q` 後、`QuitKeepDaemonRunning` を選択 | 録音とデーモンを維持したまま `EnterTrayResident` へ遷移し、確認ダイアログを閉じる | `I2, I6` |
| `tray_resident == true` かつ `window_visible == false` で `build_tray_menu_snapshot` を取得 | `window_toggle_label == "Show Window"`、`quit_gui_enabled == false`、`stop_engine_and_quit` は有効 | `I3` |
| `tray_resident == true` かつ `window_visible == false` で `TrayAction::ToggleWindowVisibility` を配送 | `ShowWindowFromTray` を返し、`window_visible == true`、`tray_resident == false` へ遷移 | `I3` |
| `window_visible == false` で `tick_ui()` を 10 回連続呼び出し | `drain_waveform_buckets` 呼び出し回数 0、`tick_loading()` の残りポーリングと `take_ipc_recording_update()` 未実行、`cpu_sampler` と `tooltip_state.tick()` 未更新、`tick_ui()` はすべて `false` | `I4` |
| `window_visible == false` かつ経過時間 `0` ms / `999` ms / `1000` ms で `poll_tray_backend` の軽量ポーリング判定 | `0` ms と `999` ms はスキップ、`1000` ms（ちょうど境界）で 1 回だけ `refresh_tray_status_lightweight()` 経由の `IpcRequest::Status` 実行 | `I5` |
| `EmbeddedInGui` または `TrayStopEngineAndQuit`（`tray_active == true`） | 録音中なら確認ダイアログを表示し、承認後に `restore_os_output_mute_on_exit()`、`stop_engine_and_shutdown()`、`cx.quit()` を実行 | `I6` |
| `window_visible == false` で `TrayAction::StopEngineAndQuit`（録音中）または `RestartDaemon`（録音中） | `window_visible == true`、`tray_resident == false` に戻り、確認ダイアログが前面表示される | `I7` |

## 受けいれ条件

- `A1`（自動テスト）: `resolve_quit_execution_action` の全組合せ、`EnterTrayResident` 時の `flush_pending_save` / 非 `shutdown` / 非 `restore_os_mute` / 接続維持、および `tray_resident == true` かつ `window_visible == false` 中のスナップショットと `Show Window` 復帰が自動テストで検証される。
- `A2`（自動テスト）: `window_visible == false` 中に `tick_ui()` が波形ドレイン、履歴蓄積、`tooltip_state.tick()`、`tick_loading()` 系ポーリング（`poll_config_watch()` を除く）、`take_ipc_recording_update()`、`cpu_sampler.sample()`、および `cx.notify()` 判定をスキップし、かつ `poll_tray_backend` が `self.now_ms()` と `last_hidden_status_poll_ms` を用いて軽量ステータス確認を 1000 ms 間隔でのみ実行することが自動テストで検証される。
- `A3`（自動テスト）: `EmbeddedInGui`、`TrayStopEngineAndQuit`、および `tray_active == false` 時の終了経路が従来どおり [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) の契約を守り、非表示中の確認ダイアログ要求で `window_visible == true` かつ `tray_resident == false` に復帰することが自動テストで検証される。
- `A4`（自動テスト）: `cargo test -p voxid-gui --features system-tray` が既存の [ADR 0164](0164-system-tray-menubar-status-and-bypass.md)、[ADR 0174](0174-tray-daemon-status-and-restart.md)、および [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) のテストを含めてすべて通る。
- `A5`（実機確認 / macOS）: `--features native-window,system-tray` ビルドで常駐デーモン接続中に `Cmd+Q`、`Quit voxid`、ウィンドウ閉じるボタン、およびトレイ `Quit GUI` をそれぞれ実行し、ウィンドウと Dock アイコンが閉じてメニューバーのトレイアイコンが消えずに残ること、トレイの `Show Window` でウィンドウとメニューバーが即座に復帰すること、トレイからの `Restart Daemon` と `Master Bypass` が機能すること、および `Stop Engine & Quit` でトレイごと完全終了することを確認する。
- `A6`（実機確認 / CPU 計測）: macOS で `AttachedClient` 起動後に `Cmd+Q` でトレイ常駐へ遷移した状態で 30 秒間の `voxid-gui` CPU 使用率を計測し、ウィンドウ表示中と比較して明確に低下すること（目標: アイドル時 1% 未満）を確認する。

## テスト設計

自動テストは `crates/voxid-gui/tests/` に新規ファイル（例: `adr0185_tray_resident_on_gui_close.rs`）または既存 `adr0175` テスト群の拡張として追加する。

1. `adr0185_i1_a1_resolve_quit_execution_action_matrix`: `QuitTargetMode` × `tray_active` の全 4 通りで `EnterTrayResident` / `DetachAndExitProcess` / `StopEngineAndExitProcess` が正しく返ることを検証する（`I1, A1`）。
2. `adr0185_i2_a1_enter_tray_resident_keeps_bridge_and_flushes_config`: `AttachedClient` かつ `tray_active == true` で `CmdQ` / `MenuQuit` / `WindowClose` / `TrayQuitGui`（非録音および録音中 `QuitKeepDaemonRunning`）を実行し、未保存設定がフラッシュされつつ `is_connected() == true`、`quit_committed == false`、OS ミュート未復元、`window_visible == false`、`tray_resident == true` であることを検証する（`I2, A1`）。
3. `adr0185_i3_a1_tray_resident_snapshot_and_show_window`: `tray_resident == true` かつ `window_visible == false` のスナップショットで `window_toggle_label == "Show Window"` かつ `quit_gui_enabled == false` を確認し、`ToggleWindowVisibility` 後に `ShowWindowFromTray` と `window_visible == true`、`tray_resident == false` を検証する（`I3, A1`）。
4. `adr0185_i4_a2_hidden_tick_ui_skips_waveform_and_notify`: `window_visible == false` の状態で波形バケット、ツールチップホバー状態、および `tick_loading()` 系ポーリング（`poll_buffer_switch`、`poll_monitor_device_switch`、`drain_bridge_warnings` など）の入力を仕掛けつつ `tick_ui()` を複数回呼び、波形ドレイン回数 0、履歴未増加、`tooltip_state.tick()` 未実行、`tick_loading()` 系ポーリング未実行、`take_ipc_recording_update()` 未消費、戻り値すべて `false` を検証する（`I4, A2`）。
5. `adr0185_i5_a2_hidden_status_poll_throttled_to_1000ms`: `now_ms` オーバーライドを用いて `VoxidApp::poll_tray_backend` を `0` ms、`999` ms、`1000` ms 境界で呼び出し、`last_hidden_status_poll_ms` に基づく `bridge.refresh_tray_status_lightweight()` の実行可否と `daemon_lifecycle_state` の切断検知反映を確かめる（`I5, A2`）。
6. `adr0185_i6_a3_stop_engine_and_no_tray_preserve_exit_contract`: `EmbeddedInGui`、`TrayStopEngineAndQuit`、および `tray_active == false` の `DetachKeepDaemon` が `EnterTrayResident` に入らず従来どおり終了処理を行うことを検証する（`I6, A3`）。
7. `adr0185_i7_a3_hidden_confirmation_restores_window_visibility`: `window_visible == false` かつ `tray_resident == true` の録音中に `TrayStopEngineAndQuit` および `RestartDaemon` を配送し、`window_visible == true` かつ `tray_resident == false` に戻ることを検証する（`I7, A3`）。
8. 回帰テスト実行（`A4`）: `cargo test -p voxid-gui --features system-tray` を実行し、既存の [ADR 0164](0164-system-tray-menubar-status-and-bypass.md)、[ADR 0174](0174-tray-daemon-status-and-restart.md)、および [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) のテストを含めすべて成功することを確認する。
9. 手動確認（`A5, A6`）: macOS 実機で `voxid-gui --features native-window,system-tray` を起動し、全終了入口からのトレイ維持、Dock 非表示と `Show Window` 復帰、メニューバーからのバイパス切替とデーモン再起動、`Stop Engine & Quit` での完全終了、および常駐待機中の CPU 使用率を確認する。

## トレードオフ

- **ウィンドウ破棄ではなく非表示＋`ActivationPolicy::Accessory`**:
  ウィンドウを破棄して再作成する案はメモリをわずかに削減できるが、GPUI の `VoxidApp` 状態やフォーカス、ウィンドウ位置の復元処理が複雑になり、非 macOS の `QuitMode::LastWindowClosed` との競合も招く。
  非表示維持は `Show Window` を瞬時に完了でき、ウィンドウ位置と UI 状態をそのまま保てる。
- **非表示中の完全ポーリング停止 vs 1000 ms 軽量ステータス確認**:
  完全に IPC を止めると外部でデーモンが停止またはクラッシュしてもトレイが `ACTIVE` / `Running` のまま古くなる。
  1000 ms 周期の `IpcRequest::Status` 1 回だけであれば波形転送や描画を伴わないため負荷は極小であり、トレイ表示の信頼性を保てる。
- **`Hide Window`（Dock 維持）と `DetachKeepDaemon`（macOS Dock 非表示）の分離**:
  どちらも `ActivationPolicy::Accessory` にする案もあるが、明示的に「Hide Window」を選んだ利用者が Dock アイコンや `Cmd+Tab` で戻りたい期待を損なう。
  `Cmd+Q` / ウィンドウ閉鎖 / `Quit GUI` のみを `Accessory` 化することで、一般的な macOS 常駐ユーティリティの挙動と一致する。
- **`QuitRequestOutcome` のシグネチャ維持**:
  `QuitRequestOutcome` に新規バリアントを追加すると [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) の既存テストと全呼び出し箇所の意味が変わる。
  既存の `ProceedQuit(QuitTargetMode)` を維持したまま `resolve_quit_execution_action(mode, tray_active)` で実行分岐を解決することで、変更範囲と互換性リスクを最小化できる。

## 参考文献

- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0164: クロスプラットフォームのメニューバーとシステムトレイによる状態表示とバイパス切替](0164-system-tray-menubar-status-and-bypass.md)
- [ADR 0174: メニューバーとシステムトレイへの常駐デーモン状態表示と再起動操作の追加](0174-tray-daemon-status-and-restart.md)
- [ADR 0175: macOS の Cmd+Q 終了対応と録音中および送出中の確認ダイアログ](0175-macos-cmd-q-and-quit-confirmation.md)
