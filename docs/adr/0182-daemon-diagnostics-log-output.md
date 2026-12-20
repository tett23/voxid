# ADR 0182: 常駐デーモンの診断ログ出力、ローテーション、および参照コマンド

Status: superseded-pending {"changes":[{"part":"実装すること / 3.・不変条件 / I7（起動破棄 INFO 分離および inactive_capture_skips 単独増加時の出力抑止）","by":["docs/adr/0203-capture-xrun-isolation-block-policy-and-startup-priming.md"],"kind":"supplement"}],"depends":["docs/adr/0161-obs-websocket-scene-preset-switching.md","docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0164-system-tray-menubar-status-and-bypass.md","docs/adr/0173-daemon-realtime-audio-io-startup.md","docs/adr/0174-tray-daemon-status-and-restart.md"]}

## 文脈

現在稼働している常駐デーモン（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)）では、起動時や運用時の診断メッセージが実機で失われている。
具体的には、デタッチ起動と `LaunchAgent` 経由の起動で標準出力と標準エラーが破棄されるため、xrun、`discard_frames`、音声 I/O 警告、`clock_mode` 起動ログ、および `CoreAudio` 復帰ログを確認できない。

さらに、常駐デーモンは GUI から独立して動作し続けるため（[ADR 0173](0173-daemon-realtime-audio-io-startup.md)、[ADR 0174](0174-tray-daemon-status-and-restart.md)）、端末に依存しないログ永続化と参照経路が欠かせない。
利用者が後から障害原因を追跡できるよう、ローテーション付きのログファイル永続化と最小限の参照コマンドが必要である。

あわせて、GUI の利用者が端末を開かずに診断ログへ到達できる入口も求められる。
メニューバーまたはシステムトレイから、OS 既定のテキストエディタまたはファイルマネージャでログをすぐ開ければ、障害発生時の確認手順を短縮できる。

一方で、診断記録の仕組みは音声処理のリアルタイム性を損なってはならない。
リアルタイムオーディオスレッドから直接ファイル書き込みやロックを行うと音切れやドロップアウトの原因になるため、カウンタ計測と非同期のファイル書き出しを分離する必要がある。

そのため、本 ADR ではプラットフォーム標準のユーザー権限ログディレクトリへの永続化、リアルタイム処理と分離した定期フラッシュ、サイズ上限付きローテーション、秘密情報マスク規則との整合、最小限のログ参照コマンド `voxid daemon logs`、およびトレイからの `Open Logs` 操作を定義する。

## 調査した事項

既存の起動経路とログ出力箇所を `.worktrees/adr-proposals` のソースコードで確認し、次の事実を特定した。

- `spawn_detached_daemon`（`crates/voxid-cli/src/daemon_cmd.rs:640-652`）は、`stdin`、`stdout`、`stderr` をすべて `std::process::Stdio::null()` に接続して子プロセスを起動する。
- `render_macos_launch_agent_plist`（`crates/voxid/src/daemon.rs:114-156`）は `StandardOutPath` と `StandardErrorPath` を出力しない。
- `render_linux_systemd_daemon_unit`（`crates/voxid/src/daemon.rs:177-203`）は `StandardOutput` と `StandardError` を出力しない。
- `render_windows_user_task_xml`（`crates/voxid/src/daemon.rs:237-278`）と `windows_hkcu_run_fallback_args`（`crates/voxid/src/daemon.rs:295-312`）にはログ出力先指定が存在しない。
- Unix 版の `run_daemon`（`crates/voxid-cli/src/engine_cmd.rs:110-405`）は、preflight 警告（`engine_cmd.rs:126-128`）、テレメトリ SHM 初期化警告（`engine_cmd.rs:146-148`）、ローカルブリッジ待受通知（`engine_cmd.rs:164-167`）、OBS WebSocket 警告（`engine_cmd.rs:176`、`engine_cmd.rs:373`、`engine_cmd.rs:993-1114`）、仮想バックエンド警告（`engine_cmd.rs:191-197`、`engine_cmd.rs:204-210`）、ファイルソース読込警告（`engine_cmd.rs:212-214`）、`start_with_config_and_fallback` 警告（`engine_cmd.rs:223-225`）、`clock_mode` 起動ログ（`engine_cmd.rs:249-263`）、`io_restart_rx` 復帰警告（`engine_cmd.rs:275-277`）、ホットリロード警告（`engine_cmd.rs:367`、`engine_cmd.rs:1126-1128`）、停止メッセージ（`engine_cmd.rs:403`）を `eprintln!`、`println!`、または `stdout` に出力する。
- Windows 版の `run_daemon`（`crates/voxid-cli/src/engine_cmd.rs:1224-1268`）も警告と起動停止メッセージを `eprintln!`、`println!`、または `stdout` に出力する。
- `handle_ipc_request` 内の `CommitConfig` と `LiveCommit`（`crates/voxid-cli/src/engine_cmd.rs:829-831`、`engine_cmd.rs:844-846`）も `runtime.take_backend_warnings()` を `eprintln!` に出力する。
- `crates/voxid/src/io.rs:66` は OS 出力ミュート復元の失敗を `eprintln!` で出力する。

次に、音声 I/O の診断カウンタと警告回収経路を確認し、次の事実を特定した。

- `IoDriverStats`（`crates/voxid/src/io.rs:148-155`）は `callbacks_processed`、`input_xruns`、`output_xruns`、`faulted_slots`、`clock_mode`、`latency_metrics` を持つが、`discard_frames` の統計と `last_render_status` を持たない。
- `PlatformAudioIoDriver::take_warnings`（`crates/voxid/src/io.rs:1141-1143`）は非致命警告を `Vec<String>` として取り出すが、`run_daemon` の制御ループ（`crates/voxid-cli/src/engine_cmd.rs:270-385`）から定期的には呼ばれていない。
- `PlatformAudioIoDriver::stats`（`crates/voxid/src/io.rs:1875-1891`）は macOS の `IoDriverBackend::MacOsFullDuplex` が返す `stream.render_error_count()`（`crates/voxid/src/io_macos.rs:2066-2068`）のみを `input_xruns` に設定し、`output_xruns` は `0` 固定である。
- `crates/voxid/src/io_macos.rs:734` と `crates/voxid/src/io_macos.rs:2072-2074` は、`coreaudio_service_restart_generation()` と `last_render_status()` を原子ロードで公開する。
- `IoStallMonitor`（`crates/voxid/src/io.rs:1907-1971`）は `coreaudiod` 再起動世代の増加またはコールバック停滞を検出するが、復帰トリガの理由をログに残さない。
- `CaptureProducer`（`crates/voxid/src/capture.rs:238`、`capture.rs:255-260`）と `CaptureBridgePool::xrun_count`（`crates/voxid/src/capture.rs:548-553`）は `SharedRingHeader::xrun_count` を `Ordering::Relaxed` で読む。
- `CaptureBridgePool::consume_slots`（`crates/voxid/src/capture.rs:587-589`、`capture.rs:605-607`）は ASRC 高水位超過時に `view.discard_frames(avail - target_before_read)` を呼ぶが、戻り値の破棄フレーム数をどこにも記録しない。
- `SharedRingHeader`（`crates/voxid/src/backend/ring.rs:16-32`）は `#[repr(C)]` で共有メモリ互換性が要求され（`size_of::<SharedRingHeader>() == 48`、`align_of::<SharedRingHeader>() == 8`）、`discard_frames`（`crates/voxid/src/backend/ring.rs:143-157`）はヘッダに破棄カウンタを持たない。
- `crates/voxid-cli/src/engine_cmd.rs:96-105` の `prepare_daemon_io_driver` は `PlatformAudioIoDriver::new` と `set_virtual_shm_arena` のみを行う。
- `CountingAllocator`（`crates/voxid/src/profiler/alloc.rs:32`）は既に実装されており、`crates/voxid/tests/adr0025_realtime_alloc.rs` などでリアルタイム処理のゼロアロケーション検証に使われている。

さらに、既存の権限管理、秘密情報マスク、および CLI 構造を確認した。

- `ensure_private_dir`（`crates/voxid/src/engine/lock.rs:22-27`）はディレクトリに `0o700` を設定し、`RuntimeLock::acquire`（`crates/voxid/src/engine/lock.rs:86`）はロックファイルに `0o600` を設定する。
- `ObsWebSocketConfig`（`crates/voxid/src/config.rs:232-292`）はカスタム `fmt::Debug` で `password` を `[REDACTED]` にマスクする（`config.rs:283`）。
- 一方、`LocalBridgeConfig`（`crates/voxid/src/config.rs:159-167`）は `auth_token` を持つが `#[derive(Debug)]` のままでマスクしていない。
- `crates/voxid/src/engine/obs_ws.rs:735` は認証失敗メッセージで `(credentials redacted)` を用いる。
- `DaemonCommand`（`crates/voxid-cli/src/daemon_cmd.rs:27-54`）には `Install`、`Uninstall`、`Start`、`Stop`、`Restart`、`Status` のみがあり、ログ参照サブコマンドは存在しない。また、`run_daemon_command`（`crates/voxid-cli/src/daemon_cmd.rs:103-131`）はサブコマンド分岐より前に `daemon_service_path` を解決する。
- `crates/voxid/src/driver/mod.rs:43-49` は終了コード定数 `EXIT_IOERR`（`74`）、`EXIT_PROTOCOL`（`76`）、`EXIT_NOPERM`（`77`）を定義する。
- `Cargo.toml` および `crates/voxid/Cargo.toml` に対する検索では `log`、`tracing`、`env_logger` クレートの依存は見つからなかった。

続いて、メニューバーおよびシステムトレイからログを開く設計のために `main` ブランチ（`dc08c2a`）の GUI 実装と既存 ADR（[ADR 0164](0164-system-tray-menubar-status-and-bypass.md)、[ADR 0174](0174-tray-daemon-status-and-restart.md)）を確認し、次の事実を特定した。

- `crates/voxid-gui/src/tray.rs:8-24` は `TRAY_MENU_ID_*` 定数（8 項目）と `TRAY_LABEL_*` 定数（8 種）を定義する。
- `crates/voxid-gui/src/tray.rs:208-259` は `TrayStatusInputs`、`TrayAction`（6 バリアント）、`TrayDispatchOutcome`（7 バリアント）、および `TrayMenuSnapshot` を定義し、`build_tray_menu_snapshot`（`tray.rs:268-300`）がスナップショットを構築して `map_menu_id_to_action`（`tray.rs:414-425`）が ID 文字列を `TrayAction` へ変換する。
- `crates/voxid-gui/src/tray_native.rs:20-32` の `NativeTrayBackend` は `muda::MenuItem` と `CheckMenuItem` を保持し、`NativeTrayBackend::new`（`tray_native.rs:38-147`）で `sep_bottom` の下に `restart_daemon`、`quit_gui`、`stop_engine_and_quit` を並べ、`apply_snapshot`（`tray_native.rs:151-197`）で差分更新し、`try_recv_action`（`tray_native.rs:199-206`）で `MenuEvent` を `map_menu_id_to_action` へ渡す。
- `crates/voxid-gui/src/app.rs:5251-5313` の `VoxidApp::dispatch_tray_action` は全 `TrayAction` を処理し、`crates/voxid-gui/src/main.rs:419-481` の `start_system_tray_loop` が `TrayDispatchOutcome` の全バリアントを分岐処理する（`TrayDispatchOutcome::None` は何もせず終了しない）。
- `crates/voxid-gui/src/bridge.rs:600` の `GuiEngineBridge::settings_opener: Box<dyn SystemSettingsOpener>`（`crates/voxid/src/driver/mod.rs:394-396`）が既存の OS オープナー抽象であり、Unix の `new_attached`（`bridge.rs:1104`）と `startup_embedded_inner`（`bridge.rs:1282`）では `MacOsSystemSettingsOpener`（`crates/voxid/src/driver/inspect.rs:567-589`、`/usr/bin/open` を使用）が注入される一方、Windows 版 `startup`（`bridge.rs:1332`）とブラウザ版 `new_wasm`（`bridge.rs:1437`）では `WasmNoopSettingsOpener`（`bridge.rs:7258-7264`）が注入される。テスト時は `set_preflight_environment`（`bridge.rs:1710-1725`）で差し替えられ、`VoxidApp::handle_open_microphone_settings`（`app.rs:2428-2442`）から呼ばれる。
- `crates/voxid-gui/src/app.rs:6262-6381` はフォルダ選択ダイアログ用に `osascript` と `zenity` を呼ぶが、ファイルやログを OS 既定のテキストエディタまたはファイルマネージャで開く処理は `crates/` 全体（`xdg-open`、`explorer`、`ShellExecute`、`cmd` を検索）に存在しない。
- `crates/voxid-gui/tests/adr0164_tray_snapshots.rs:122-143`、同 `397-433`、および `crates/voxid-gui/tests/adr0174_tray_daemon_status_and_restart.rs:194-226` は `TrayStatusInputs` のみから `build_tray_menu_snapshot` を呼び、`TrayMenuSnapshot` の直接リテラル構築やメニュー総数アサートを持たない。
- `crates/voxid-gui/tests/adr0164_tray_snapshots.rs:264-271` は `write_tray_snapshot_bundle` による `tray-menu-snapshots.txt` 出力を検査し、`crates/voxid-gui/tests/adr0174_tray_daemon_status_and_restart.rs:166-170` は `map_menu_id_to_action` を検査する。

なお、`launchd` や `systemd` が `StandardOutPath` や `StandardErrorPath` を開いたままの状態で同じファイルをローテーションすると、プロセス外のリダイレクタが旧 inode へ書き込み続ける懸念がある。
ただし、この挙動は macOS 実機の `launchd` では本調査時点で未確認である。

## 実装すること

### 1. ログディレクトリと権限の解決規則

ログディレクトリは、環境変数 `VOXID_LOG_DIR`、`config.toml` の `[logging].dir`、プラットフォーム標準ディレクトリの順で解決する。
環境変数または設定値が空文字や空白のみのときは無視して次の候補へ進む。
既存の `VOXID_RUNTIME_DIR`（`crates/voxid/src/engine/lock.rs:35-39`）は環境変数が `!explicit.is_empty()` かどうかのみを判定し、空白のみの文字列は除外しない。
これに対し、本 ADR のログディレクトリ解決では環境変数と `[logging].dir` の双方で `trim().is_empty()` により空白のみの文字列も無効値として扱い、次の候補へフォールバックする。

プラットフォーム標準のログディレクトリは、いずれも非昇格ユーザー権限で書き込めるパスとする。

| プラットフォーム | 既定のログディレクトリ | 既定パスの解決に使う環境変数 |
| --- | --- | --- |
| macOS | `~/Library/Logs/voxid/` | `HOME` |
| Linux およびその他 Unix | `$XDG_STATE_HOME/voxid/` または `~/.local/state/voxid/` | `XDG_STATE_HOME`、`HOME` |
| Windows | `%LOCALAPPDATA%\voxid\logs\` | `LOCALAPPDATA`、`USERPROFILE` |

Unix 環境では、ログディレクトリ作成時に `0o700`、ログファイル作成およびオープン時に `0o600` を強制する。
ディレクトリ権限設定には既存の `ensure_private_dir`（`crates/voxid/src/engine/lock.rs:22-27`）と同等のヘルパを再利用し、他ユーザーからの読み取りや書き込みを防ぐ。

一方、Windows 環境ではユーザープロファイル配下の `%LOCALAPPDATA%\voxid\logs\` を用い、POSIX パーミッションは適用しない。
また、Windows では Task Scheduler XML や `HKCU\...\Run` 登録に環境変数を埋め込まないため、既定以外のログディレクトリを使う場合は `config.toml` の `[logging].dir` またはユーザー環境変数 `VOXID_LOG_DIR` を設定する。

### 2. ファイルの役割分離とサービス定義テンプレートの更新

ローテーション時の inode 分離を防ぎながら初期化前クラッシュも捕捉するため、ログファイルを 2 つに分離する。
`daemon.log` は `run_daemon` 内の `DiagnosticLogWriter` が唯一の管理主体として追記およびローテーションする本体診断ログである。
`daemon-bootstrap.log` は、パニックや動的ライブラリ読込失敗など `DiagnosticLogWriter` 初期化前後の標準出力と標準エラーを保存する捕捉ログである。

起動経路ごとの接続先は次のように変更する。

- `spawn_detached_daemon`（`crates/voxid-cli/src/daemon_cmd.rs:640-652`）は、`stdin` を `Stdio::null()` のままとし、`stdout` と `stderr` を `0o600` かつ追記モードで開いた `daemon-bootstrap.log` のファイル記述子へ接続する。
- `render_macos_launch_agent_plist_with_log_dir`（既存 `render_macos_launch_agent_plist`: `crates/voxid/src/daemon.rs:114-156`）は、`bootstrap_log_dir` 指定時に `StandardOutPath` と `StandardErrorPath` の両方に `daemon-bootstrap.log` の絶対パスを XML エスケープして出力する。
- `render_linux_systemd_daemon_unit_with_log_dir`（既存 `render_linux_systemd_daemon_unit`: `crates/voxid/src/daemon.rs:177-203`）は、`bootstrap_log_dir` 指定時に `StandardOutput=append:<daemon-bootstrap.log>` と `StandardError=append:<daemon-bootstrap.log>` を設定する。
- `render_windows_user_task_xml`（`crates/voxid/src/daemon.rs:237-278`）と `windows_hkcu_run_fallback_args`（`crates/voxid/src/daemon.rs:295-312`）は、コンソールなしで起動する仕様を維持し、本体診断ログは `run_daemon` 内の `DiagnosticLogWriter` が `daemon.log` へ直接追記する。

`run_daemon` は起動時に `daemon-bootstrap.log` のサイズが `max_file_bytes` を超えていれば `daemon-bootstrap.log.1` へ退避し、起動ごとの肥大化を防ぐ。
リネーム後は新しい `daemon-bootstrap.log` を `0o600` かつ追記モードで開き、Unix 上で `STDOUT_FILENO` または `STDERR_FILENO` の `fstat`（`st_dev` と `st_ino`）が退避前の旧 `daemon-bootstrap.log`（すなわち現在の `daemon-bootstrap.log.1`）と一致する記述子だけを `dup2` で新ファイルへ張り直す。
この張り直しにより、`spawn_detached_daemon`、`launchd`、および `systemd` のいずれから起動した場合も旧 inode への書き込み分離を防ぎつつ、対話端末やテスト用パイプは変更せずに保つ。

`DiagnosticLogWriter` の初期化に失敗した場合でも、デーモンは停止させずに音声処理を継続する。
このとき、`run_daemon` は `stderr` へ一度だけ警告を出し、対話端末接続時は端末へ、サービス管理下またはデタッチ起動時は `daemon-bootstrap.log` へ失敗を通知する。

サービス定義の生成関数は、既存公開シグネチャを後方互換ラッパとして維持しつつ、環境変数引き継ぎ用の `env_log_dir` と出力先用の `bootstrap_log_dir` を分離して受け取る。
具体的には、`crates/voxid/src/daemon.rs` の既存関数（`render_macos_launch_agent_plist`、`render_linux_systemd_daemon_unit`、`render_service_definition`）は `(None, None)` を渡すラッパとして残し、`env_log_dir: Option<&Path>` と `bootstrap_log_dir: Option<&Path>` を受け取る `*_with_log_dir` 系関数を新設する。

Unix 上で `voxid daemon install` を実行する際は、解決したログディレクトリをサービス起動時へ引き継ぎつつ初回起動前に準備する。
`bootstrap_log_dir` に基づいて `StandardOutPath`/`StandardErrorPath` または `StandardOutput`/`StandardError` を出力し、`--dry-run` を除く実行時にそのディレクトリを `0o700` で事前作成する。
一方で、`VOXID_LOG_DIR` が明示的に設定された場合（`env_log_dir` が `Some` のとき）に限り、`VOXID_RUNTIME_DIR` と同様に `EnvironmentVariables` または `Environment=` へ出力してサービス起動時へ引き継ぐ。

`spawn_detached_daemon`（`crates/voxid-cli/src/daemon_cmd.rs:640-679`）についても、`run_daemon_command` が `env_log_dir` と `bootstrap_log_dir` を分離して解決し渡す。
呼び出し元の `run_daemon_command` は `config_path` から `config.toml` を許容読込（不在または解析失敗時は `None`）した上で `default_daemon_log_paths` により `bootstrap_log_dir` を解決し、`spawn_detached_daemon` はそのディレクトリを `0o700` で作成して `daemon-bootstrap.log` を `0o600`・追記モードで開き、`env_log_dir` が `Some` のときのみ `VOXID_LOG_DIR` を子プロセス環境へ渡す。

さらに、`run_daemon` はフォアグラウンド実行（対話端末接続時）でも `daemon.log` へ必ず出力し、標準出力および標準エラーへのミラーは `stderr` が端末か、またはログファイル初期化に失敗したときだけに限定する。
これにより、サービス管理下では同じ行が `daemon-bootstrap.log` と `daemon.log` の両方へ重複出力されることを避ける。

Windows 環境では、サービス定義への環境変数埋め込みや `daemon-bootstrap.log` リダイレクトを行わず、`daemon.log` への本体記録のみを扱う。
`render_windows_user_task_xml` と `windows_hkcu_run_fallback_args` の既存形式を変えず `VOXID_LOG_DIR` の埋め込みを行わないほか、Windows 版の `run_daemon`（`crates/voxid-cli/src/engine_cmd.rs:1224-1268`）は `DiagnosticLogWriter` による `daemon.log` への起動、警告、ファイルソース読込、および停止メッセージの記録のみを対象とし、Unix 固有の `daemon-bootstrap.log` や macOS 固有の `CoreAudio` 関連診断項目は扱わない。

なお、`crates/voxid/src/io.rs:66` の `OsOutputMuteGuard::restore` 内 `eprintln!` は、`restore` がロガーを受け取らない終了経路にあるため直接 `DiagnosticLogWriter` へ配線せず、既存の `eprintln!` を維持する。
サービス管理下およびデタッチ起動時の出力は `daemon-bootstrap.log` へ捕捉され、対話端末接続時は `stderr` へ表示される。

### 3. リアルタイム非干渉の診断カウンタと定期フラッシュ

リアルタイムオーディオスレッドから、ファイル I/O、ミューテックス取得、`println!`、`eprintln!`、およびヒープ確保を行わない。
`SharedRingHeader`（`crates/voxid/src/backend/ring.rs:16-32`）の `#[repr(C)]` レイアウトは macOS HAL ドライバとの ABI 互換のため変更しない。

その代わり、`CaptureBridgePool` と `PlatformAudioIoDriver` は `Arc<CaptureDiagnosticCounters>` で共有するプロセスローカルの `AtomicU64` カウンタを保持し、`Ordering::Relaxed` で更新する。

- `capture_discard_events`: `CaptureBridgePool::consume_slots`（`crates/voxid/src/capture.rs:588`、`capture.rs:606`）で `view.discard_frames(...)` の戻り値が `0` より大きかった回数。
- `capture_discard_frames`: 同箇所で破棄したフレーム数の累計。
- `capture_xruns`: `CaptureBridgePool::xrun_count()`（`crates/voxid/src/capture.rs:548-553`）の集計値を `consume_slots` 内で `CaptureDiagnosticCounters::xruns` に書き込んだ値。
- `input_xruns` と `last_render_status`: macOS の `MacOsFullDuplex` ストリーム（`crates/voxid/src/io_macos.rs:2066-2074`、`crates/voxid/src/io.rs:1877-1880`）が返す `stream.render_error_count()`（`input_xruns` に格納、`output_xruns` は `0` 固定）と最後の非ゼロ `OSStatus`。

`run_daemon` の非 RT 制御ループ（`crates/voxid-cli/src/engine_cmd.rs:270-385`）は、`metrics_interval_ms`（既定 `1000` ms）ごとにカウンタのスナップショットを取り、前回値からの差分を評価する。
差分が非ゼロのとき、または `clock_mode` や `faulted_slots` が変化したときだけ、1 行の `INFO` または `WARN` レコードを `DiagnosticLogWriter` へ書き出す。
変化が無い定常状態では定期行を出さず、不要なディスク書き込みを抑える。

加えて、制御ループと起動停止処理は次のイベントを発生時に即座に記録しフラッシュする。

- 起動完了時: `clock_mode`、サンプルレート、`buffer_frames`、入出力数、ログファイルパス、PID。
- 警告回収時: `preflight`、テレメトリ SHM、仮想バックエンド、ファイルソース、OBS WebSocket、ホットリロード、`CommitConfig`、`LiveCommit`、および `io_driver.take_warnings()` の各警告。
- `CoreAudio` 復帰時: `IoStallMonitor::evaluate` が返したトリガ種別（`coreaudiod_generation_bump` または `callback_stall`）、旧世代と新世代、経過コールバック数、復帰完了までの時間、復帰後の `clock_mode`、復帰警告。
- 停止時: 終了理由と累積カウンタ最終値。

### 4. ログ形式とサイズ上限付きローテーション

各ログ行は 1 行 1 レコードの UTF-8 テキストとし、先頭に UTC ISO-8601 ミリ秒タイムスタンプ、レベル、コンポーネント、および本文を置く。
書式は `YYYY-MM-DDTHH:MM:SS.mmmZ <LEVEL> <component>: <message>` とする。
本文に含まれる改行文字（`\n`、`\r`）はエスケープ（`\\n`、`\\r`）して 1 行 1 レコードを維持する。

ローテーションは `max_file_bytes`（既定 `5_242_880` バイト、すなわち 5 MiB）と `max_files`（既定 `5`、現行ファイルを含む総世代数）で制御する。
現行 `daemon.log` に次の 1 行（改行込み）を追記すると `max_file_bytes` を超える場合、現行ファイルサイズが `0` より大きければ書き込み前にローテーションを行う。
ローテーションでは `daemon.log.(max_files - 1)` を削除し、`i = max_files - 2` から `1` まで `daemon.log.i` を `daemon.log.(i + 1)` にリネームし、`daemon.log` を `daemon.log.1` にリネームした上で新しい `daemon.log` を `0o600` で作成する。
現行ファイルサイズが `0` のときに単一の巨大行が渡された場合は、無限ローテーションを避けるためそのまま 1 回書き込み、次の行でローテーションする。

`max_files == 1` のときはバックアップファイルを作らず、上限超過時に現行ファイルを切り詰めて新規書き込みを行う。

各設定項目の許可範囲は、`max_file_bytes` が `65_536` から `104_857_600`（64 KiB から 100 MiB）、`max_files` が `1` から `20`、`metrics_interval_ms` が `100` から `60_000` とする。
範囲外の値は暗黙にクランプせず、既存の `VoxidConfig::validate`（`crates/voxid/src/config.rs:3058-3097`）に合わせて `ValidationError` で拒否する。

この上限設定により、既定設定での総容量は概算 `25 MiB`（現行と 4 世代、さらに `daemon-bootstrap.log` 分の最大 2 世代を含め概算 `35 MiB`）以内に収まる。

### 5. 秘密情報のマスク規則との整合

既存の [ADR 0161](0161-obs-websocket-scene-preset-switching.md)、`crates/voxid/src/config.rs:283`（`[REDACTED]`）、および `crates/voxid/src/engine/obs_ws.rs:735`（`(credentials redacted)`）と整合させ、診断ログへ秘密情報を平文で残さない。
すべてのログ書き込み経路は `redact_log_message` を通してからファイルへ書き出す。

`redact_log_message` は次の規則を適用する。

- 実行時に保持する既知の秘密値一覧（`obs_websocket.password`、`obs_websocket.password_env` の解決値、`local_bridge.auth_token`、および自動生成されたローカルブリッジトークン）のうち、長さ `MIN_SECRET_REDACTION_LEN`（`4`）以上のものを長い順に完全一致で検索し、一致した部分文字列を `[REDACTED]` に置換する。長さ `4` 未満の極端に短い秘密値は通常ログ文字列の過剰マスクを防ぐため生の部分文字列置換の対象外とし、次の構造化パターンでのみマスクする。
- 大文字小文字を区別しない構造化形式 `Authorization: Bearer <value>`、`password=<value>`、`auth_token=<value>`、`token=<value>`（空白、カンマ、セミコロン、または引用符で区切られる長さ 1 以上の `<value>`）は、キーと区切りを保持したまま値部分 `<value>` のみを `[REDACTED]` に置換する（例: `Authorization: Bearer [REDACTED]`、`password=[REDACTED]`）。
- あわせて、`LocalBridgeConfig`（`crates/voxid/src/config.rs:159-167`）の `#[derive(Debug)]` をカスタム `fmt::Debug` に変更し、`ObsWebSocketConfig`（`crates/voxid/src/config.rs:283`）と同様に `.field("auth_token", &self.auth_token.as_ref().map(|_| "[REDACTED]"))` と出力する。

また、ホットリロード（`reload_from_disk`、`crates/voxid-cli/src/engine_cmd.rs:1117-1130`、呼び出し元 `engine_cmd.rs:366-377`）、`CommitConfig`、および `LiveCommit` により設定が更新された際は、更新後の秘密値一覧を `DiagnosticLogWriter::set_secrets` へ再同期する。

### 6. `voxid daemon logs` サブコマンド

最小限の診断参照手段として `voxid daemon logs` を追加する。
このコマンドはデーモン稼働中か停止中かを問わず、解決済みのログファイルから末尾指定行数を読み出す。
ファイル全体を一括でメモリに載せず、末尾から逆方向チャンク読みで必要な行数だけ取得する。
`--follow` 指定時は一定間隔（`200` ms）でファイル追記と inode 変更（ローテーション）を監視し、追従を継続する。
`--path` 指定時はファイルが存在しなくても解決済みパスのみを標準出力に表示して終了コード `0` を返す。
`--path` と `--follow` を併用した場合は `--path` を優先し、追従せず解決済みパスのみを出力して終了コード `0` を返す。
本文表示時に対象ファイルが存在しない場合は、`stderr` に案内メッセージを出して終了コード `0` を返す。
権限エラーやディレクトリ異常で読み込みに失敗した場合は `EXIT_IOERR`（`74`）を返す。

さらに、`voxid daemon logs` は `config.toml` が不在のときは警告なしで、破損または検証エラーのときは `stderr` へ 1 行の警告を出した上で `[logging].dir` を無視し、`VOXID_LOG_DIR` から OS 標準ディレクトリへのフォールバックで解決を続行する。
また、`run_daemon_command`（`crates/voxid-cli/src/daemon_cmd.rs:103-131`）では `DaemonCommand::Logs` を `daemon_service_path` 解決および権限チェックより前に分岐させ、`HOME`、`XDG_CONFIG_HOME`、`APPDATA` が未設定でも `VOXID_LOG_DIR` 等から動作できるようにする。

### 7. メニューバーおよびシステムトレイからの `Open Logs` 操作

[ADR 0164](0164-system-tray-menubar-status-and-bypass.md) および [ADR 0174](0174-tray-daemon-status-and-restart.md) が定義する OS メニューバーとシステムトレイに、診断ログを開く `Open Logs` 項目を追加する。
メニュー項目の ID は `open_logs`（`TRAY_MENU_ID_OPEN_LOGS`）、表示ラベルは `Open Logs`（`TRAY_LABEL_OPEN_LOGS`）とし、`NativeTrayBackend::new` の下部区切り線 `sep_bottom` 配下にある `restart_daemon` の直後（`quit_gui` の直前）に配置する。
`Open Logs` はデーモンの停止時、再起動中、切断時、または `EmbeddedInGui` 時にも診断確認のために利用したいため、`runtime_mode != RuntimeMode::WasmInProcess` である限り常に有効（`open_logs_enabled = true`）とする。
なお、既存の `TrayStatusInputs` のフィールド構成は変更せず、既存の [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) および [ADR 0174](0174-tray-daemon-status-and-restart.md) のテスト（`crates/voxid-gui/tests/adr0164_tray_snapshots.rs`、`crates/voxid-gui/tests/adr0174_tray_daemon_status_and_restart.rs`）はすべて `TrayStatusInputs` から `build_tray_menu_snapshot` を呼ぶだけで `TrayMenuSnapshot` のリテラル構築やメニュー項目総数アサートを持たないため、既存テストの互換性を維持できる。
あわせて、`format_tray_snapshot_summary_table`（`crates/voxid-gui/src/tray.rs:587-702`）の出力行には `open_logs_enabled={}` を追記し、CI アーティファクト `tray-menu-snapshots.txt` でも有効状態を確認できるようにする（既存テストはファイル存在のみを検査するため互換性に影響しない）。

クリック時の動作では、`map_menu_id_to_action("open_logs")` が `TrayAction::OpenLogs` を返し、`VoxidApp::dispatch_tray_action` が `VoxidApp::open_daemon_logs` を呼び出す。
`VoxidApp::open_daemon_logs` は、`self.bridge` が接続されているときは `GuiEngineBridge::open_daemon_logs` へ委譲し、その中で `default_daemon_log_paths(Some(&self.config.logging))` により `[logging].dir` を含めて解決した `DaemonLogPaths` を `self.log_opener` へ渡す。
一方、`self.bridge` が `None`（起動失敗時など）のときは、非 `wasm32` 環境で `default_daemon_log_paths(None)` と `VoxidApp` 上の差し替え可能オープナー（テスト時は `VoxidApp::set_daemon_log_opener_for_test` で注入、未設定時は `OsDaemonLogOpener`）を直接使う。
また、`RuntimeMode::WasmInProcess` ではネイティブトレイ上 `open_logs_enabled` を `false` とし、プログラム経由で `VoxidApp::dispatch_tray_action(TrayAction::OpenLogs)` が直接呼ばれた場合は `GuiEngineBridge::open_daemon_logs` が `WasmNoopDaemonLogOpener`（常に `Err` を返す）を介して失敗を返し、`self.last_error = Some(err)` を設定した上で `TrayDispatchOutcome::None` を返す。
開く処理が成功した場合は既存の `self.last_error` を変更せず、失敗した場合のみ `self.last_error = Some(err)` を設定し、いずれの場合も `TrayDispatchOutcome::None` を返す。
これにより、`crates/voxid-gui/src/main.rs:451-473` のループへ新しい結果バリアントを増やさずに統合できる。

ログのパス解決とコマンド実行は、既存の `SystemSettingsOpener`（`crates/voxid-gui/src/bridge.rs:600`）と同様に `DaemonLogOpener` トレイトで抽象化し、純粋な解決関数と計画関数に分離してテスト可能にする。
既存の `settings_opener` とは異なり、`DaemonLogOpener` には Windows 版 `GuiEngineBridge::startup`（`bridge.rs:1296-1342`）にも Unix の `new_attached` および `startup_embedded_inner` と同じく本番実装 `OsDaemonLogOpener` を注入し、`WasmNoopDaemonLogOpener` は `new_wasm`（`bridge.rs:1354-1444`）のみに注入する。
`select_log_open_target` は、常に `default_daemon_log_paths`（`VOXID_LOG_DIR`、`config.logging.dir`、OS 標準ディレクトリの優先順）で解決した `DaemonLogPaths` だけを入力に取り、UI や IPC からの任意パス指定を許さない。
対象選定の規則は一意に次のとおり定める。

- `paths.main_log`（`<dir>/daemon.log`）が通常ファイルとして存在する場合は `LogOpenTarget::File` を選び、絶対パスへ正規化して返す。
- `paths.main_log` が存在せず `paths.dir` がディレクトリとして存在する場合は、空の `daemon.log` ファイルを作成せずに `LogOpenTarget::Dir` を選び、絶対パスへ正規化して返す。
- `paths.main_log` も `paths.dir` も存在しない場合は、空ファイルや空ディレクトリを暗黙作成せずエラーを返し、`VoxidApp` が `last_error` へ通知する。

絶対パスへ正規化することで、仮に環境変数等で `-` から始まる相対ディレクトリ名が設定されても、起動コマンド側でオプションフラグとして誤解釈される問題を同時に防ぐ。

OS ごとの起動コマンド計画は純粋関数 `plan_open_logs_command(os, target)` が生成し、シェルを一切介さず固定プログラムと単一パス引数として `std::process::Command::arg` へ渡す。
Windows における既定関連付けの選択肢を比較した結果、本 ADR では `explorer.exe` 方式を一意に採用する。

| Windows の選択肢 | シェルインジェクション耐性 | 追加依存と純粋計画テスト | 採用可否と理由 |
| --- | --- | --- | --- |
| `cmd /C start "" <path>` | 低（`cmd.exe` 独自の `&`、`\|`、`^`、`%` 解釈が残る） | 追加依存なし | 不採用。パス中の記号によるコマンド注入とコンソールちらつきを招く |
| `ShellExecuteW` FFI | 高（シェル解釈なし） | `windows-sys` の直接依存または `unsafe` FFI が必要 | 不採用。`program + args` 計画としてクロスプラットフォーム単体テストしにくい |
| `explorer.exe <path>` | 高（`CreateProcessW` 経由の直接引数渡し） | 追加依存なし。`LogOpenCommandPlan` で全 OS 共通検証可能 | 採用。ファイルは Windows 関連付けで開き、ディレクトリは Explorer で開ける |

以上を踏まえたプラットフォーム別の実行計画と起動方法は次の表のとおりである。

| プラットフォーム | `LogOpenTarget::File`（`daemon.log` 存在時） | `LogOpenTarget::Dir`（未存在かつ `dir` 存在時） | プロセス起動方法 |
| --- | --- | --- | --- |
| macOS | `/usr/bin/open -t <main_log>`（OS 既定のテキストエディタ） | `/usr/bin/open <log_dir>`（Finder で親ディレクトリ） | `status()` で LaunchServices 引継の終了コードを確認 |
| Linux | `xdg-open <main_log>` | `xdg-open <log_dir>` | `spawn()` で起動し GUI スレッドをブロックしない（プロセス生成失敗のみ `Err`） |
| Windows | `explorer.exe <main_log>` | `explorer.exe <log_dir>` | `spawn()` で起動し、既存プロセス引継時の終了コード `1` による誤エラーとブロックを防ぐ（プロセス生成失敗のみ `Err`） |

macOS で `status()` を採用する根拠は、`/usr/bin/open` が LaunchServices へ非同期で要求を渡して直ちに終了するため、GUI スレッドを長時間ブロックせずに起動失敗の終了コードだけを捕捉できる点にあり、既存の `MacOsSystemSettingsOpener`（`crates/voxid/src/driver/inspect.rs:573-581`）と一貫している。
一方、Linux の `xdg-open` と Windows の `explorer.exe` では環境によって子プロセスが待機するか正常時でも終了コード `1` を返すため `spawn()` を用い、`spawn()` 呼び出し自体の失敗（バイナリ不在や OS 生成エラー）だけを `Err` として扱い、生成後の子プロセス終了コードは失敗とみなさない。

既存の [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) および [ADR 0174](0174-tray-daemon-status-and-restart.md) との整合について、両 ADR は現在 `Status: accepted` であり、本 ADR の追加によって両 ADR の不変条件（[ADR 0164](0164-system-tray-menubar-status-and-bypass.md) `I1` から `I5`、[ADR 0174](0174-tray-daemon-status-and-restart.md) `I1` から `I6`）は一つも置き換えられない。
また、`adr-guard` の状態遷移規則上 `accepted` から `superseded-pending` への直接遷移は許可されないため、本 ADR の `proposed` 段階では両 ADR の `Status:` 行を変更せず、本 ADR の `depends` に [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) と [ADR 0174](0174-tray-daemon-status-and-restart.md) を記載する。
本 ADR の実装を完了して `accepted` へ遷移する PR では、[ADR 0164](0164-system-tray-menubar-status-and-bypass.md) の `Status:` を `superseded {"changes":[{"part":"3. メニューヘッダとクイックメニュー操作","by":["docs/adr/0182-daemon-diagnostics-log-output.md"],"kind":"supplement"}],"depends":["docs/adr/0158-declarative-state-reconciler-architecture.md","docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md"]}` へ更新する。
一方、[ADR 0174](0174-tray-daemon-status-and-restart.md) は `Restart Daemon` の配置（`Quit GUI` の上）と `I1`〜`I6` が変更されないため `accepted` のまま維持し、隣接配置の参照関係のみ本 ADR の `depends` で記録する。

### 8. 実装時の関連文書更新

本 ADR を実装するプルリクエストでは、`docs/specifications.md`（本 ADR へのリンク付き）と `README.md` のログ関連項目（既定ログディレクトリ、`VOXID_LOG_DIR`、`[logging]` 設定、`voxid daemon logs` の使い方、およびトレイの `Open Logs` 操作）を同時に更新する。

## 実装しないこと

- `log`、`tracing`、`slog` などの外部ロギングクレートの新規追加は行わない。
- macOS Unified Logging（`os_log`）や Windows Event Log へのネイティブ統合は行わない。
- `SharedRingHeader` の `#[repr(C)]` レイアウト変更は行わない。
- GUI 内の独自ログビューア画面の新規作成は行わない（OS 既定のテキストエディタまたはファイルマネージャへの委譲のみを行う）。
- 過去ログの圧縮（gzip 等）やリモート転送機能は実装しない。
- `voxid run` や `voxid engine serve` 以外の一般 CLI サブコマンド出力のファイル化は行わない。
- `crates/voxid/src/io.rs:66` の `OsOutputMuteGuard::restore` 内 `eprintln!` の `DiagnosticLogWriter` への直接配線は行わない。

## 型とデータ構造

### 設定型（`crates/voxid/src/config.rs`）

既存の `VoxidConfig`（`crates/voxid/src/config.rs:20-69`）に、`#[serde(default)]` 付きで `logging: LoggingConfig` フィールドを追加する。
これにより、既存の `config.toml` は変更なしで読み込みできる。

```rust
pub const DEFAULT_LOG_MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
pub const MIN_LOG_MAX_FILE_BYTES: u64 = 64 * 1024;
pub const MAX_LOG_MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;

pub const DEFAULT_LOG_MAX_FILES: usize = 5;
pub const MIN_LOG_MAX_FILES: usize = 1;
pub const MAX_LOG_MAX_FILES: usize = 20;

pub const DEFAULT_LOG_METRICS_INTERVAL_MS: u64 = 1000;
pub const MIN_LOG_METRICS_INTERVAL_MS: u64 = 100;
pub const MAX_LOG_METRICS_INTERVAL_MS: u64 = 60_000;

/// Diagnostic log configuration under `[logging]` in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggingConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(default = "default_log_max_file_bytes")]
    pub max_file_bytes: u64,
    #[serde(default = "default_log_max_files")]
    pub max_files: usize,
    #[serde(default = "default_log_metrics_interval_ms")]
    pub metrics_interval_ms: u64,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            dir: None,
            max_file_bytes: DEFAULT_LOG_MAX_FILE_BYTES,
            max_files: DEFAULT_LOG_MAX_FILES,
            metrics_interval_ms: DEFAULT_LOG_METRICS_INTERVAL_MS,
        }
    }
}
```

`VoxidConfig::validate`（`crates/voxid/src/config.rs:3058-3097`）では `self.logging` の各値を検証し、範囲外の場合はクランプせず `ValidationError::InvalidLoggingConfig { field, value, min, max }` を返す。

### 診断ログおよびカウンタ型（`crates/voxid/src/diagnostics.rs` 新規、`io.rs`、`capture.rs`）

```rust
/// Severity level for daemon diagnostic log records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagLogLevel {
    Info,
    Warn,
    Error,
}

impl DiagLogLevel {
    /// Returns the uppercase fixed log tag (`"INFO"`, `"WARN"`, or `"ERROR"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

/// Minimum raw secret length eligible for exact substring redaction.
pub const MIN_SECRET_REDACTION_LEN: usize = 4;

/// Resolved log directory and file paths for the resident daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonLogPaths {
    pub dir: PathBuf,
    pub main_log: PathBuf,      // <dir>/daemon.log
    pub bootstrap_log: PathBuf, // <dir>/daemon-bootstrap.log
}

/// Rotation and flushing settings derived from `LoggingConfig`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogRotationPolicy {
    pub max_file_bytes: u64,
    pub max_files: usize,
}

/// Reason returned when `IoStallMonitor` triggers asynchronous I/O recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoRecoveryTrigger {
    CoreAudioGenerationBump { from: u64, to: u64 },
    CallbackStall { stalled_ms: u64, callbacks_processed: u64 },
}

/// Process-local atomic counters for lock-free capture diagnostics shared between
/// `CaptureBridgePool` and `PlatformAudioIoDriver`.
#[derive(Debug, Default)]
pub struct CaptureDiagnosticCounters {
    pub discard_events: AtomicU64,
    pub discard_frames: AtomicU64,
    pub xruns: AtomicU64,
}

/// Delta snapshot emitted by the non-RT daemon loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoDiagnosticSnapshot {
    pub callbacks_processed: u64,
    pub input_xruns: u64,
    pub output_xruns: u64,
    pub capture_xruns: u64,
    pub capture_discard_events: u64,
    pub capture_discard_frames: u64,
    pub faulted_slots: u32,
    pub last_render_status: i32,
    pub clock_mode: IoClockMode,
}

/// Resolves daemon log paths from explicit overrides and OS env vars.
pub fn resolve_daemon_log_paths(
    env_dir: Option<&str>,
    config_dir: Option<&str>,
    home: Option<&str>,
    xdg_state_home: Option<&str>,
    local_app_data: Option<&str>,
    user_profile: Option<&str>,
) -> Option<DaemonLogPaths>;

/// Convenience wrapper reading process env vars and optional `[logging].dir`.
pub fn default_daemon_log_paths(config: Option<&LoggingConfig>) -> Option<DaemonLogPaths>;

/// Redacts registered secrets (>= `MIN_SECRET_REDACTION_LEN`, longest first)
/// and structured auth/password/token values (replacing only `<value>` with `[REDACTED]`).
pub fn redact_log_message(message: &str, secrets: &[String]) -> String;

/// Single-owner writer managing `daemon.log` permissions, redaction, and rotation.
pub struct DiagnosticLogWriter {
    paths: DaemonLogPaths,
    policy: LogRotationPolicy,
    secrets: Vec<String>,
    file: File,
    current_size: u64,
    mirror_stderr: bool,
}
// 主なメソッド:
// - open(paths, policy, secrets, mirror_stderr) -> io::Result<Self>
// - rotate_bootstrap_if_needed(&self) -> io::Result<Option<BootstrapRotation>>
//   （超過時に daemon-bootstrap.log.1 へ退避し、旧 inode と一致する stdout/stderr を dup2 で新ファイルへ張り直すための情報または処理を提供）
// - set_secrets(&mut self, secrets: Vec<String>)
// - write_record(&mut self, level: DiagLogLevel, component: &str, message: &str) -> io::Result<()>
// - paths(&self) -> &DaemonLogPaths
```

`IoDriverStats`（`crates/voxid/src/io.rs:148-155`）には `capture_xruns: u64`、`capture_discard_events: u64`、`capture_discard_frames: u64`、`last_render_status: i32` を追加し、既定値 `0` で後方互換を保つ。
`IoStallMonitor::evaluate_with_reason` を追加し、既存の `evaluate` はその結果が `Some(_)` かどうかを返す委譲関数として維持する。

`PlatformAudioIoDriver` は `capture_counters: Arc<CaptureDiagnosticCounters>` を保持し、Mac の直接コールバック経路（`DirectCallbackProcessor::from_plan`、`crates/voxid/src/io.rs:1486-1493`）およびタイマーフォールバック経路（`start_timer_fallback_inner`、`crates/voxid/src/io.rs:1672-1679`）で `Arc::clone(&self.capture_counters)` を `CaptureBridgePool` へ渡す。
`DirectCallbackProcessor::from_config` など既存の公開呼び出し元は、内部で新規 `Arc::new(CaptureDiagnosticCounters::default())` を生成して後方互換を維持する。
`PlatformAudioIoDriver::stats`（`crates/voxid/src/io.rs:1875-1891`）は、`self.capture_counters` の各 `AtomicU64` を `Ordering::Relaxed` で読み出して `IoDriverStats` を埋める。

`crates/voxid/src/daemon.rs` では、既存の `render_macos_launch_agent_plist`、`render_linux_systemd_daemon_unit`、`render_service_definition` のシグネチャを後方互換ラッパ（`(None, None)` を委譲）として残し、`env_log_dir: Option<&Path>` と `bootstrap_log_dir: Option<&Path>` を受け取る `render_macos_launch_agent_plist_with_log_dir`、`render_linux_systemd_daemon_unit_with_log_dir`、`render_service_definition_with_log_dir` を追加する。

### トレイの `Open Logs` および OS ログオープナー型（`diagnostics.rs`、`tray.rs`、`tray_native.rs`、`bridge.rs`）

`crates/voxid/src/diagnostics.rs` に、純粋なログ開対象型と OS 別コマンド計画関数を追加する。

```rust
/// Target OS family for planning external log opener commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogOpenOs {
    MacOs,
    Windows,
    Linux,
}

/// Resolved filesystem target under `DaemonLogPaths` for opening logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogOpenTarget {
    File(PathBuf),
    Dir(PathBuf),
}

/// Shell-free external command plan for opening `daemon.log` or its parent directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogOpenCommandPlan {
    pub program: &'static str,
    pub args: Vec<std::ffi::OsString>,
}

/// Selects `<dir>/daemon.log` when it exists as a file, or falls back to `<dir>`
/// when the directory exists without creating an empty log file.
#[cfg(not(target_family = "wasm"))]
pub fn select_log_open_target(paths: &DaemonLogPaths) -> Result<LogOpenTarget, String>;

/// Pure command planner from `(os, target)` to `(program, args)` without shell invocation.
#[must_use]
pub fn plan_open_logs_command(os: LogOpenOs, target: &LogOpenTarget) -> LogOpenCommandPlan;
```

`crates/voxid-gui/src/tray.rs`、`crates/voxid-gui/src/tray_native.rs`、および `crates/voxid-gui/src/bridge.rs` の変更は次のとおりとする。

```rust
// crates/voxid-gui/src/tray.rs
pub const TRAY_MENU_ID_OPEN_LOGS: &str = "open_logs";
pub const TRAY_LABEL_OPEN_LOGS: &str = "Open Logs";

pub enum TrayAction {
    ToggleMasterBypass,
    ToggleWindowVisibility,
    ToggleOsMute,
    RestartDaemon,
    OpenLogs,
    QuitGuiKeepDaemon,
    StopEngineAndQuit,
}

pub struct TrayMenuSnapshot {
    pub icon_state: TrayIconState,
    pub header_label: String,
    pub daemon_status_label: String,
    pub master_bypass_checked: bool,
    pub os_mute_checked: bool,
    pub window_toggle_label: &'static str,
    pub restart_daemon_label: &'static str,
    pub restart_daemon_enabled: bool,
    pub open_logs_enabled: bool,
    pub quit_gui_enabled: bool,
}

// crates/voxid-gui/src/bridge.rs
/// Abstracts opening daemon diagnostic logs (production OS opener vs. mock / wasm noop).
pub trait DaemonLogOpener {
    fn open_logs(&mut self, paths: &voxid::diagnostics::DaemonLogPaths) -> Result<(), String>;
}
```

`NativeTrayBackend`（`crates/voxid-gui/src/tray_native.rs:20-32`）には `open_logs: MenuItem` フィールドを追加し、`apply_snapshot` で `snapshot.open_logs_enabled` の変化を反映する。
`GuiEngineBridge`（`crates/voxid-gui/src/bridge.rs:600` 付近）には `log_opener: Box<dyn DaemonLogOpener>`、`open_daemon_logs(&mut self) -> Result<(), String>`（`default_daemon_log_paths(Some(&self.config.logging))` を使用）、およびテスト差し替え用の `set_daemon_log_opener_for_test` を追加する。
さらに、`VoxidApp` にも `set_daemon_log_opener_for_test(&mut self, opener: Box<dyn DaemonLogOpener>)` を追加し、`self.bridge` が `None` のフォールバック経路でも OS コマンドを起動せずモックで検証できるようにする。

## CLI の呼び出しとヘルプ

`DaemonCommand`（`crates/voxid-cli/src/daemon_cmd.rs:27-54`）に `Logs` バリアントを追加する。
`--tail` は `clap` の非表示別名 `alias = "tail"`（`visible_alias` ではない）として定義する。
そのため、`--tail` は実行時に受け付けるが、`voxid daemon logs --help` の出力一覧には表示されない。
また、`DaemonCommand::Logs` は `run_daemon_command`（`crates/voxid-cli/src/daemon_cmd.rs:103-131`）内で `daemon_service_path` 解決や権限チェックに依存せず実行する。

`voxid daemon --help` の `Commands` 一覧にも `logs       Show resident daemon diagnostic logs` を追加する。

```text
voxid daemon logs [OPTIONS]
  -n, --lines <LINES>   Number of trailing lines to show (alias: --tail) [default: 100]
  -f, --follow          Wait for appended log lines and follow rotation
      --bootstrap       Read daemon-bootstrap.log instead of daemon.log
      --path            Print the resolved log file path and exit
```

実行例は次のとおりである。

```text
$ voxid daemon logs
$ voxid daemon logs --lines 50
$ voxid daemon logs --tail 200 --follow
$ voxid daemon logs --bootstrap --lines 40
$ voxid daemon logs --path
```

`voxid daemon logs --help` の出力文面は次のとおりとする。

```text
Show resident daemon diagnostic logs

Usage: voxid daemon logs [OPTIONS]

Options:
  -n, --lines <LINES>  Number of trailing lines to show [default: 100]
  -f, --follow         Wait for appended log lines and follow rotation
      --bootstrap      Read daemon-bootstrap.log instead of daemon.log
      --path           Print the resolved log file path and exit
  -h, --help           Print help
```

## 不変条件

- `I1`: ログディレクトリ解決は `VOXID_LOG_DIR`（非空非空白）、`config.toml` の `[logging].dir`（非空非空白）、プラットフォーム標準の既定経路の優先順位に従い、プラットフォーム標準の既定経路はいずれも非昇格ユーザー権限のパスを返す。
- `I2`: Unix 環境で `DiagnosticLogWriter` が作成または初期化するログディレクトリのモードは `0o700`、ログファイル、ローテーション後の新ファイル、および `spawn_detached_daemon` が作成または開く `daemon-bootstrap.log` のモードは `0o600` である。
- `I3`: `spawn_detached_daemon`、`render_macos_launch_agent_plist_with_log_dir`（`bootstrap_log_dir` 指定時）、および `render_linux_systemd_daemon_unit_with_log_dir`（`bootstrap_log_dir` 指定時）は `stdout` と `stderr` を `/dev/null` や `Stdio::null()` に向けず、`daemon-bootstrap.log` へ追記接続する。
- `I4`: リアルタイムオーディオスレッドから呼ばれる処理（`CaptureBridgePool::consume_slots` および音声コールバック内カウンタ更新）は、ファイル I/O、ロック、標準出力書き込み、およびヒープ確保を行わず、原子更新のみで診断カウンタを更新する。
- `I5`: ローテーション適用後、`daemon.log` のファイル数は常に `max_files` 以下であり、単一行が `max_file_bytes` 以下である限り、いずれのログファイルサイズも `max_file_bytes` を超えない。また、起動時に `daemon-bootstrap.log` が `max_file_bytes` を超えていれば `daemon-bootstrap.log.1` へ退避され、旧 inode を参照していた `stdout`/`stderr` は新 `daemon-bootstrap.log` へ `dup2` で張り直される。
- `I6`: `redact_log_message` を通過した出力文字列は、長さ `MIN_SECRET_REDACTION_LEN`（`4`）以上の登録済み秘密値、および `Authorization: Bearer`、`password=`、`auth_token=`、`token=` の値部分を平文で含まない（値部分のみ `[REDACTED]` に置換する）。
- `I7`: `DiagnosticLogWriter` への書き込みで `clock_mode`、`faulted_slots`、および全診断カウンタの差分がゼロの定常サイクルは、メトリクス行を 1 行も出力しない。
- `I8`: `voxid daemon logs` は `--lines N` で対象ファイルの末尾から最大 `N` 行を出力し（`N == 0` は 0 行、終了コード `0`）、未存在ファイルでは本文表示時に案内メッセージ、`--path` 時に解決済みパスを出力して終了コード `0` を返し（`--path` は `--follow` より優先）、`--follow` 時は追記とローテーション後の新 inode に追従する。
- `I9`: `TrayMenuSnapshot::open_logs_enabled` は `runtime_mode != RuntimeMode::WasmInProcess` のとき常に `true`（`WasmInProcess` では `false`）であり、`map_menu_id_to_action("open_logs")` は `Some(TrayAction::OpenLogs)` を返し、`VoxidApp::dispatch_tray_action(TrayAction::OpenLogs)` は任意の `RuntimeMode`、`DaemonLifecycleState`、および録音状態に対して `TrayDispatchOutcome::None` を返して `DaemonLogOpener` を呼び出す（`WasmInProcess` の直接呼び出し時はエラーを `last_error` へ記録）。
- `I10`: `select_log_open_target` と `plan_open_logs_command` は、空の `daemon.log` や存在しないログディレクトリを暗黙作成せず、解決済み `DaemonLogPaths` の存在する `daemon.log` または親ディレクトリ `dir` の絶対パスのみを選び、シェルを介さない OS 別の固定プログラム（macOS は `/usr/bin/open` と `-t` またはディレクトリ単体、Linux は `xdg-open`、Windows は `explorer.exe`）へ単一パス引数として渡す。
- `I11`: `LoggingConfig::default()` は既存 `config.toml` と後方互換の既定値（`dir = None`、`max_file_bytes = 5_242_880`、`max_files = 5`、`metrics_interval_ms = 1000`）を持ち、`VoxidConfig::validate` は範囲外値（`max_file_bytes` が `65_536..=104_857_600` 外、`max_files` が `1..=20` 外、`metrics_interval_ms` が `100..=60_000` 外）を暗黙にクランプせず `ValidationError::InvalidLoggingConfig` で拒否する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `VOXID_LOG_DIR=""`、`config.logging.dir=Some("  ")`、`HOME=/Users/u`（macOS） | `/Users/u/Library/Logs/voxid` を返す | I1 |
| `VOXID_LOG_DIR="/custom/logs"`、`config.logging.dir=Some("/cfg/logs")` | `/custom/logs` を返す | I1 |
| 既存ログディレクトリの権限が `0o755` の状態で起動（Unix） | ディレクトリを `0o700`、作成ログ（`daemon.log` および `daemon-bootstrap.log`）を `0o600` に修正する | I2 |
| `render_macos_launch_agent_plist_with_log_dir` に `bootstrap_log_dir` を渡した出力 | `StandardOutPath` と `StandardErrorPath` が `daemon-bootstrap.log` を指す | I3 |
| `CaptureBridgePool::consume_slots` で ASRC 高水位超過が 1 回（128 フレーム破棄） | `discard_events` が `1`、`discard_frames` が `128` 増え、ファイル I/O とヒープ確保は発生しない | I4 |
| `max_file_bytes=200`、`max_files=3` で 120 バイトの行を 1 回、2 回、6 回書き込む | 1 回目は単一ファイル 120 バイト、2 回目でローテーションして 2 ファイル各 120 バイト、6 回目でもファイル数は 3 以下かつ各ファイル 200 バイト以下 | I5 |
| 空の `daemon.log` に `max_file_bytes=64` を超える 100 バイトの単一行を書き込む | 無限ローテーションせず 1 回だけ書き込まれる | I5 |
| `max_files=1` で上限超過する行を書き込む | バックアップファイルを作らず現行ファイルのみを切り詰めて新行を書く | I5 |
| 起動時に `daemon-bootstrap.log` が `max_file_bytes` を超過 | `daemon-bootstrap.log.1` へ退避され、新規 `daemon-bootstrap.log` は空になり旧 inode 参照 fd も新ファイルへ張り直される | I5 |
| 秘密値 `"s3cr3t!"` を含む文字列と `Authorization: Bearer abc123` | 順に `[REDACTED]`、`Authorization: Bearer [REDACTED]` に置換され、平文が残らない | I6 |
| 長さ 2 の秘密値 `"ab"` と通常文字列 `"enabled=true"`、および `"password=ab"` | `"enabled=true"` は保持され、`"password=ab"` のみ `"password=[REDACTED]"` に置換される | I6 |
| 秘密値一覧が空かつ通常文字列 `"clock_mode=FullDuplexCallback"` | 文字列はそのまま保持される | I6 |
| 連続 10 回の制御ループ評価でカウンタ差分ゼロかつ状態不変 | メトリクス行は 0 行 | I7 |
| 0 行ファイル、1 行ファイル、100 行ファイルに `--lines 10` および `--lines 0` | 順に 0 行、1 行、末尾 10 行、0 行を出力し終了コード `0` | I8 |
| 存在しないログファイルに `voxid daemon logs` および `--path --follow` | 前者は案内メッセージで終了コード `0`、後者は追従せず解決済みパスを出力して終了コード `0` | I8 |
| `map_menu_id_to_action("open_logs")` および `RuntimeMode` 全 3 種 × `DaemonLifecycleState` 全 6 種 | `Some(TrayAction::OpenLogs)` を返し、`WasmInProcess` 以外の全状態で `open_logs_enabled == true` となる | I9 |
| `DaemonLogPaths` で `daemon.log` が存在する場合と、`dir` のみ存在する場合と、双方未存在の場合 | 順に `LogOpenTarget::File`、`LogOpenTarget::Dir`、エラーとなり、未存在時に空ファイルは作成されない | I10 |
| `plan_open_logs_command` に `File` と `Dir`、および空白や `&` や `%` を含むパスを渡す | macOS `File` のみ `-t` 付き `/usr/bin/open`、その他はシェルを介さず単一引数にそのまま渡される | I10 |
| `max_file_bytes=65535` または `max_files=0` または `metrics_interval_ms=60001` | クランプせず `ValidationError::InvalidLoggingConfig` を返す | I11 |

## 受けいれ条件

### 自動確認（単体・結合テスト）

- `A1`: macOS、Linux、Windows の既定ログディレクトリ解決と、`VOXID_LOG_DIR` および `[logging].dir` 上書き、および `0o700` / `0o600` 権限強制が単体テストで検証される。
- `A2`: `spawn_detached_daemon`（`daemon_cmd.rs` 単体テストおよび CLI 経由）、`render_macos_launch_agent_plist_with_log_dir`、`render_linux_systemd_daemon_unit_with_log_dir` が `daemon-bootstrap.log` へ追記接続し、`env_log_dir` と `bootstrap_log_dir` を分離して扱い、`Stdio::null()` や `/dev/null` へ破棄しないことがテストで検証される。
- `A3`: `CaptureBridgePool::consume_slots` の `discard_frames` 回数とフレーム数、および `xruns` が `CountingAllocator` 上でゼロアロケーションのまま `AtomicU64` に記録され、非 RT 制御ループが差分、起動時 `clock_mode`、警告、復帰理由、および停止サマリを `daemon.log` へフラッシュすることがテストで検証される。
- `A4`: `max_file_bytes` と `max_files` に従ったローテーション（`max_files=1`、通常上限、単一巨大行、起動時の `daemon-bootstrap.log.1` 退避と旧 inode 参照 fd の張り直し）と、定常時の無出力抑止がテストで検証される。
- `A5`: `redact_log_message` と `LocalBridgeConfig` の `fmt::Debug` が秘密情報を `[REDACTED]` に置換することがテストで検証される。
- `A6`: `voxid daemon logs` の `--lines`、`--tail` 別名、`--bootstrap`、`--path`、`--follow`（追記およびローテーション追従）、未存在ファイル処理、`config.toml` 不在/破損時のフォールバック、および `--help`（`voxid daemon --help` の `Commands` 一覧を含む）出力が CLI テストで検証される。
- `A7`: `SharedRingHeader` のサイズ（`48` バイト）とアラインメント（`8` バイト）が変わっていないことが検証される。
- `A8`: `select_log_open_target` と `plan_open_logs_command` の単体テスト、ならびに `voxid-gui` のトレイ結合テスト（`open_logs` ID マッピング、`open_logs_enabled` 行列、`GuiEngineBridge` 経由および `bridge == None` 経路双方のモック `DaemonLogOpener` による成功時とエラー時の `last_error` 設定、`WasmInProcess` 直接呼び出し時挙動、既存 [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) および [ADR 0174](0174-tray-daemon-status-and-restart.md) スナップショット互換、`format_tray_snapshot_summary_table` 更新）が検証される。
- `A9`: `LoggingConfig::default()` の後方互換と、`VoxidConfig::validate` が範囲外の `max_file_bytes`、`max_files`、`metrics_interval_ms` をクランプせず `ValidationError::InvalidLoggingConfig` で拒否することが単体テストで検証される。

### 実機確認（手動）

- `A10`: macOS 実機で `voxid daemon install` と `voxid daemon restart` を実行し、`~/Library/Logs/voxid/`（`0700`）と両ログファイル（`0600`）の権限、`daemon-bootstrap.log` による未配線 `stderr`（例: `crates/voxid/src/io.rs:66`）捕捉、`coreaudiod` 再起動ログ、ローテーション世代上限維持、およびメニューバー `Open Logs` による OS 既定のテキストエディタおよび Finder 起動を確認する。

## テスト設計

テスト関数名は `adr` スキルの規則に従い、`adr0182_i<番号>_<内容>` および `adr0182_a<番号>_<内容>` とする。

- `crates/voxid/tests/adr0182_diagnostics_log.rs`（新規単体および結合テスト）:
  - `adr0182_i1_a1_log_dir_resolution_precedence_and_platform_defaults`: macOS、Linux、Windows の既定値、空文字フォールバック、`VOXID_LOG_DIR` と `[logging].dir` の優先順位を検証する。
  - `adr0182_i2_a1_log_dir_and_file_permissions_unix`: `0o755` の既存ディレクトリを `0o700` に修正し、新規およびローテーション後の `daemon.log` が `0o600` であることを検証する（Unix 限定）。
  - `adr0182_i5_a4_log_rotation_bounds_and_single_oversized_line`: 空ファイル、ちょうど収まる書き込み、1 バイト超過、複数世代、`max_files == 1`、空ファイルへの単一巨大行、および起動時の `daemon-bootstrap.log` の `.1` 退避と inode 張り直しを検証する。
  - `adr0182_i6_a5_redact_log_message_and_local_bridge_debug`: 既知秘密値（長さ `4` 以上と `4` 未満の境界、長短包含順序）、`Authorization: Bearer`、`password=`、`auth_token=`、`token=` の値部分のみのマスク、および `LocalBridgeConfig` の `Debug` 出力を検証する。
  - `adr0182_i7_a4_metrics_logger_suppresses_unchanged_cycles`: カウンタ差分ゼロの連続サイクルでメトリクス行が増えないこと、差分発生時と `clock_mode` 変更時のみ 1 行出力されることを検証する。
  - `adr0182_i4_a3_capture_discard_counters_track_events_and_frames`: `CaptureBridgePool::consume_slots` で ASRC 高水位超過を起こし、`CountingAllocator`（`crates/voxid/src/profiler/alloc.rs:32`）で `thread_alloc_count() == 0` を確かめつつ `discard_events`、`discard_frames`、`xruns` が正しく更新されることを検証する。
  - `adr0182_a3_io_stall_monitor_reports_recovery_trigger_reason`: `IoStallMonitor::evaluate_with_reason` が `CoreAudioGenerationBump` と `CallbackStall` を区別して返すことを検証する。
  - `adr0182_a3_non_rt_event_logging_records_lifecycle_and_warnings`: 起動 `clock_mode`、警告回収、復帰理由、停止サマリ、および設定再読込時の `set_secrets` 再同期が `daemon.log` へ記録およびマスクされることを検証する。
  - `adr0182_a7_shared_ring_header_layout_unchanged`: `size_of::<SharedRingHeader>() == 48` および `align_of::<SharedRingHeader>() == 8` を検証する。
  - `adr0182_i11_a9_config_logging_default_and_validation_rejects_out_of_range`: `LoggingConfig::default()` の既定値と、`VoxidConfig::validate` が範囲外の `max_file_bytes`、`max_files`、`metrics_interval_ms` を `ValidationError::InvalidLoggingConfig` で拒否することを検証する。
  - `adr0182_i10_a8_select_log_open_target_and_command_plan`: `daemon.log` 存在時、親ディレクトリのみ存在時（空 `daemon.log` を作成しないこと）、双方未存在時のエラー、絶対パス正規化、ならびに macOS、Windows、および Linux の `plan_open_logs_command` 出力（空白と `&` や `%` を含むパスでもシェル引数分割されないこと）を検証する。
- `crates/voxid-gui/tests/adr0182_tray_open_logs.rs`（新規結合テスト）:
  - `adr0182_i9_a8_tray_open_logs_menu_and_enablement`: `map_menu_id_to_action("open_logs")`、`TrayMenuSnapshot::open_logs_enabled`（`RuntimeMode` と `DaemonLifecycleState` 全組み合わせ）、`format_tray_snapshot_summary_table` の `open_logs_enabled` 出力、ならびに既存 [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) および [ADR 0174](0174-tray-daemon-status-and-restart.md) スナップショット互換性を検証する。
  - `adr0182_i9_i10_a8_dispatch_open_logs_uses_opener_and_reports_error`: モック `DaemonLogOpener` を注入した `VoxidApp` および `GuiEngineBridge`（`bridge == Some` 経路、`bridge == None` での `VoxidApp::set_daemon_log_opener_for_test` 経路、`WasmInProcess` 直接呼び出し経路を含む）に `TrayAction::OpenLogs` を送信し、`Some(&config.logging)` を反映した `DaemonLogPaths` が渡され `TrayDispatchOutcome::None` が返ること、録音中や停止状態でも拒否されないこと、およびオープナー失敗時や `WasmInProcess` 時に `last_error` が設定されることを検証する。
- `crates/voxid-cli/src/daemon_cmd.rs`（`#[cfg(all(test, not(target_arch = "wasm32")))] mod tests` 内単体テスト）:
  - `adr0182_i2_i3_a2_spawn_detached_daemon_writes_bootstrap_log`: 非公開関数 `spawn_detached_daemon` を直接呼び出し、`bootstrap_log_dir` を `0o700` で作成して `daemon-bootstrap.log`（`0o600`）へ子プロセスの `stdout`/`stderr` が記録されること、および `env_log_dir` が `Some` のときのみ `VOXID_LOG_DIR` が引き継がれることを検証する。
- `crates/voxid-cli/tests/adr0182_daemon_logs_cli.rs`（新規結合テスト）:
  - `adr0182_i3_a2_service_templates_and_bootstrap_log_wiring`: plist の `StandardOutPath` / `StandardErrorPath`、systemd unit の `StandardOutput=append:` / `StandardError=append:`、`env_log_dir` と `bootstrap_log_dir` の分離、`daemon install --dry-run` の `VOXID_LOG_DIR` 伝播、`daemon install` 時の `0o700` 事前作成、および CLI 経由（`voxid daemon start`）の `daemon-bootstrap.log` 出力を検証する。
  - `adr0182_i8_a6_daemon_logs_lines_tail_bootstrap_path_and_missing`: 0 行、1 行、多数行、`--lines 0`、`--tail`、`--bootstrap`、`--path`、`--path --follow` 併用、未存在ファイル、`config.toml` 不在/破損時のフォールバック、`HOME` 未設定かつ `VOXID_LOG_DIR` 指定での実行、`voxid daemon --help` の `logs` 記載、および `voxid daemon logs --help` 文面を検証する。
  - `adr0182_i8_a6_daemon_logs_follow_appends_and_rotation`: `voxid daemon logs --follow --lines 0` を起動し、追記およびローテーション（リネーム＋新 inode 作成）後の両方の行が出力へ追従することを検証する。

### 実機手動確認（`A10`）

macOS 上で `voxid daemon install` と `voxid daemon restart` を実行し、次の項目を手動で確かめる。

- `~/Library/Logs/voxid/` の権限が `0700` であり、`daemon.log` と `daemon-bootstrap.log` の権限が `0600` であること。
- `daemon-bootstrap.log` が生成され、初期化前や未配線経路の `stderr`（例: `crates/voxid/src/io.rs:66`）を捕捉できること。
- `daemon.log` に起動 `clock_mode` 行が出力され、`coreaudiod` 再起動（`sudo killall coreaudiod`）後に復帰トリガ理由と復帰後 `clock_mode` が記録されること。
- 小さな `max_file_bytes`（例: `65536`）と `max_files = 3` を設定して上限超過まで書き込ませた際に、`daemon.log` 系ファイル数が `3` 以下に保たれること。
- macOS のメニューバーから `Open Logs` をクリックした際に `daemon.log` が OS 既定のテキストエディタ（`open -t`）で開かれること、および `daemon.log` を削除して親ディレクトリのみ残した状態でクリックした際に空の `daemon.log` が作られず Finder で `~/Library/Logs/voxid` が開かれること。

## トレードオフ

### `daemon.log` と `daemon-bootstrap.log` の 2 ファイル分離

単一ファイルへ `launchd` の `StandardOutPath` と内部ロガーの両方から書く方式は、ファイル数が減る利点がある。
しかし、ローテーション後にリダイレクタが旧 inode へ書き続ける問題と、同じ行の二重出力問題が生じる。
本 ADR では 2 ファイルに分離することで、ファイルが 1 組増える代わりに、ローテーション整合性と初期化前クラッシュ捕捉の両方を確実に保つ。

### 外部ロギングクレートを使わない `std` 実装

`tracing` や `tracing-appender` を導入すれば構造化フィールドやフィルタ機能が充実する。
一方、本リポジトリの `crates/voxid` は軽量な依存構成を保っており、常駐デーモンの要件は単一行テキスト出力、サイズローテーション、および秘密情報マスクに限られる。
したがって、`std` のみの最小モジュールで実装する方が保守コストとビルド時間増加を抑えられる。

### `SharedRingHeader` 非変更とプロセスローカル原子カウンタ

`SharedRingHeader` に `discard_frames` フィールドを足せば、別プロセスからも破棄数を直接参照できる。
しかし、共有メモリヘッダのレイアウト変更は macOS HAL ドライバの再ビルドと再インストールを伴う破壊的変更になる。
そのため、消費側である `voxid` プロセス内の `AtomicU64` に記録し、SHM ABI を維持する選択を取る。

### OS 既定のテキストエディタまたはファイルマネージャへの委譲と `explorer.exe` 採用

GUI 内にテキストログビューアを自前実装すれば、OS の `.log` ファイル関連付けに依存せず一定の表示を提供できる。
しかし、検索、コピー、および大容量ログ追従まで実装すると保守対象が広がり、`Open Logs` の用途に対して過剰になる。
したがって、OS 既定のテキストエディタまたはファイルマネージャへ委譲し、Windows でも `cmd /C start` ではなく `explorer.exe` を直接 `spawn` することで、シェルインジェクションの危険と追加依存の双方を避ける選択を取る。

## 参考文献

- [ADR 0161: OBS WebSocket v5 連携によるシーン連動プリセット切替](0161-obs-websocket-scene-preset-switching.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0164: クロスプラットフォームのメニューバーとシステムトレイによる状態表示とバイパス切替](0164-system-tray-menubar-status-and-bypass.md)
- [ADR 0173: 常駐デーモン起動時のリアルタイム音声 I/O 初期化と共有メモリ接続](0173-daemon-realtime-audio-io-startup.md)
- [ADR 0174: メニューバーとシステムトレイへの常駐デーモン状態表示と再起動操作の追加](0174-tray-daemon-status-and-restart.md)
- `crates/voxid/src/daemon.rs`、`crates/voxid-cli/src/daemon_cmd.rs`、`crates/voxid-cli/src/engine_cmd.rs`、`crates/voxid/src/io.rs`、`crates/voxid/src/io_macos.rs`、`crates/voxid/src/capture.rs`、`crates/voxid/src/backend/ring.rs`、`crates/voxid/src/engine/lock.rs`、`crates/voxid/src/config.rs`、`crates/voxid/src/engine/obs_ws.rs`、`crates/voxid/src/driver/mod.rs`、`crates/voxid/src/driver/inspect.rs`、`crates/voxid-gui/src/tray.rs`、`crates/voxid-gui/src/tray_native.rs`、`crates/voxid-gui/src/app.rs`、`crates/voxid-gui/src/bridge.rs`、`crates/voxid-gui/src/main.rs`、`crates/voxid-gui/tests/adr0164_tray_snapshots.rs`、`crates/voxid-gui/tests/adr0174_tray_daemon_status_and_restart.rs`
