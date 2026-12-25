# ADR 0218: config.toml 非自動作成でのクリーン起動保証と LaunchAgent 無限ループ防止

Status: superseded-pending {"changes":[{"part":"実装すること / 3. `voxid-gui` クリーン起動時の安全動作（`RuntimeMode::EmbeddedInGui` 初期化）","by":["docs/adr/0226-gui-always-attaches-to-daemon.md"],"kind":"replace"},{"part":"実装すること / 1. `config.toml` の非自動作成と `voxid run` / `voxid daemon` の安全動作（`--allow-missing-config` の例外）","by":["docs/adr/0226-gui-always-attaches-to-daemon.md"],"kind":"supplement"},{"part":"実装すること / 4. と I5 のうち、復旧のときに monitor_devices を作り直す決まり","by":["docs/adr/0254-show-monitor-device-by-name.md"],"kind":"replace","note":"monitor_device と機器の一覧から表示を決める。"}],"depends":["docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0202-cross-platform-installer-and-uninstaller.md"]}

## 文脈

macOS 統合インストーラ（`.pkg`）を用いたクリーンインストール直後に、常駐デーモン `com.voxid.engine` が無限クラッシュループを起こし、GUI アプリケーション `voxid-gui` も音声エンジンへ接続できない不具合が実機で確認された。
利用者が初期設定を作成する前に `LaunchAgent` と GUI の自動起動が同時に既定の `config.toml` を要求するため、導入直後からシステム全体が縮退状態へ陥る。

この不具合に対して当初は `config.toml` の自動初期化案も検討したが、起動経路での `config.toml` 自動作成は既存環境の消失や外付けボリューム未マウントや権限異常を空設定で隠蔽する事故につながる。
設定ファイルが存在しないパスへ自動的に空の `config.toml` を書き出すと、ユーザーの既存設定の喪失や誤上書き、およびパス誤りの無言握り潰しを引き起こす危険がある。

したがって本 ADR では、いかなる起動経路でも `config.toml` の自動生成、初期化、および上書きを一切行わない安全な設計を採用する。
具体的には、`LaunchAgent` 等のサービス定義による不在時無限クラッシュループの抑止、クリーン起動時の `voxid-gui` メモリ上 `EmbeddedInGui` 初期化による `self.bridge == None` 回避、および万一の `self.bridge == None` 時における非同期 `RetryAudioIo` 復旧を定める。

## 調査した事項

`main`（コミット `0b5643b`）のソースコード、macOS 実機の `man launchd.plist`、および [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) と [ADR 0202](0202-cross-platform-installer-and-uninstaller.md) を照合し、不具合の発生経路と OS サービス仕様を特定した。
なお、本 ADR 作成時点の `.worktrees/adr-proposals` には `main` 上の一部変更が存在しないため、ソースコードへの相対リンクと行番号はすべて `main`（`0b5643b`）を基準として記述している。

### 1. `.pkg` 導入時の `LaunchAgent` 登録と無限クラッシュループ

macOS の `.pkg` インストーラが生成する常駐デーモン登録スクリプトは、設定ファイルの有無を確認せずに `LaunchAgent` を登録して即座に起動する。
[scripts/macos/build-macos-pkg.sh](../../scripts/macos/build-macos-pkg.sh#L133-L147) の `DAEMON_SCRIPTS/postinstall` は、`stat -f %Su /dev/console` で特定した対話ユーザーのコンテキストで `/bin/launchctl asuser "$CONSOLE_UID" /usr/bin/su -m "$CONSOLE_USER" -c "\"$VOXID_BIN\" daemon install"` を呼び出す。

呼び出された `voxid daemon install` は、既定設定パスを解決した上で設定ファイル不在のまま無条件に `launchctl bootstrap` を実行する。
[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L457-L463) は `vfs::resolve_default_config_path(cli.config.as_deref(), None)`（[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L778-L855)）を呼び、クリーン環境では `~/Library/Application Support/voxid/config.toml`（[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L802-L808)）を得る。
続いて [crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs#L176-L226) および [register_service](../../crates/voxid-cli/src/daemon_cmd.rs#L533-L592) は、`abs_path(config_path)` を埋め込んだサービス定義を書き出し、macOS では `!no_start` 時に `abs_cfg` の存在を確認せず `launchctl bootstrap` を呼ぶ（[crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs#L549-L553)）。

さらに、現行の `LaunchAgent` plist と `voxid run` の組み合わせが無限クラッシュループを引き起こす。
[crates/voxid/src/daemon.rs](../../crates/voxid/src/daemon.rs#L165-L191) が生成する plist は `ProgramArguments` に `voxid --config "<config_path>" run --foreground`、`RunAtLoad` に `<true/>`、`KeepAlive` に `<key>SuccessfulExit</key><false/>` を設定している（Linux の `Restart=on-failure` は [crates/voxid/src/daemon.rs](../../crates/voxid/src/daemon.rs#L252-L270)、Windows の `LeastPrivilege` タスク XML は [crates/voxid/src/daemon.rs](../../crates/voxid/src/daemon.rs#L305-L346)）。
一方、[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L246-L248)（Windows 版は [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L1668-L1670)）の `run_daemon` は先頭で `vfs::load_config(path)?.ok_or_else(|| format!("config file {} does not exist", path.display()))?` を実行する。
そのため、`config.toml` 不在時は [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L470-L473) が `voxid: error: config file ... does not exist` を出力して非ゼロ終了し、`KeepAlive.SuccessfulExit = false` によって `launchd` がスロットリング間隔ごとに無限再起動する。

macOS 実機の `man launchd.plist`（`KeepAlive`、`PathState`、`SuccessfulExit`、`RunAtLoad` の各節）を確認したところ、`KeepAlive` 辞書の複数キーは **OR** 評価される仕様が明記されていた。
具体的には、`KeepAlive` 説明に `"If multiple keys are provided, launchd ORs them"` および `"The use of this key implicitly implies RunAtLoad, causing launchd to speculatively launch the job."` と記載され、`SuccessfulExit` にも `"This key implies that \"RunAtLoad\" is set to true"` と記載されている。
したがって、`KeepAlive` 内に `PathState` と `SuccessfulExit = false` を併記すると OR 評価により `config.toml` 不在時でも `SuccessfulExit = false` 側が成立し、無限クラッシュループを止められない。
対照的に、`RunAtLoad` と `SuccessfulExit` を外して `KeepAlive` に `PathState`（`<key><config_path></key><true/>`）のみを置いた場合は、`config.toml` 不在時に `PathState` が偽となるため再起動ループを起こさず、`voxid daemon install` 時に `config.toml` 不在なら `launchctl bootstrap` 自体を呼ばないことで導入直後の試行起動も防げる。
なお、`bootstrap` を省略した同一セッション中はジョブが `launchd` ドメインにロードされないため、後から GUI 等で `config.toml` を保存した直後に `launchd` が即座にデーモンを起動することはなく、次回ログイン時（`launchd` が `plist` を読み込む時点）または設定保存後の `voxid daemon start` 実行時から `PathState` が有効になる。

### 2. `voxid-gui` クリーン起動時の `self.bridge == None` 経路と UI 縮退

`voxid-gui` 単体をクリーンインストール直後に起動した場合も、`config.toml` 不在のまま存在しないデーモンを起動しようとして `self.bridge == None` へ落ちる。
[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L121-L129) と [main](../../crates/voxid-gui/src/main.rs#L509-L576) は、`resolve_config_path` で既定設定パスを解決し、既定ポリシー `DaemonAttachPolicy::AttachOrAutoStart`（[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L7-L15)）で `VoxidApp::new_with_config_and_policy` を呼び出す。

[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L202-L263) の `GuiEngineBridge::startup_with_policy_and_spawner` は、`vfs::load_config(&config_path)` が `Ok(None)` を返した際に `loaded.unwrap_or_default().normalized()`（211 行目）でメモリ上の既定設定を生成できるにもかかわらず、続く 221〜257 行目で未接続時に無条件で `spawn_daemon`（[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L133-L169)）を呼ぶ。
ディスク上に `config.toml` が存在しないため子プロセスの `voxid --config <config_path> run --foreground` は即座に非ゼロ終了し、5 秒後に `Err(EngineError::NotRunning)` が返る。
`AttachOrAutoStart` は `EmbeddedInGui` へフォールバックしないため（246〜257 行目）、[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L1250-L1276) で `self.bridge = None` および `self.last_error = Some(err.to_string())` となる。

対照的に、同ファイルの `startup_inner`（[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L391-L409)）および Windows 版 `startup`（[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L628-L731)）は、`try_attach_daemon` で既存デーモンが見つからない場合に `startup_embedded_inner`（[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L412-L623)）経由で実在するインプロセスモード `RuntimeMode::EmbeddedInGui`（[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L700-L710)）として正常初期化する実装を既に備えている。

さらに、`self.bridge == None` で起動した UI は診断表示と復旧操作の両方を閉ざす。
[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L1303-L1327) では `bridge == None` 時に `preflight_report.compatibility = Compatibility::NotApplicable` が設定されるため、[crates/voxid-gui/src/degraded.rs](../../crates/voxid-gui/src/degraded.rs#L1065-L1080) と [open_driver_settings_from_diagnosis](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L166-L174) の `"Open Driver Settings"` が無効化される。
また、[crates/voxid-gui/src/app/views/degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L71-L75) で `daemon_lifecycle` が `Disconnected` となるため、[crates/voxid-gui/src/degraded.rs](../../crates/voxid-gui/src/degraded.rs#L631-L660) および [685-693 行目](../../crates/voxid-gui/src/degraded.rs#L685-L693) が見出し `"Audio is stopped"` と理由 `"Unexpected audio issue"` を生成する。
その状態で利用者が `"Retry"`（`DegradedAction::RetryAudioIo`）を押しても、[crates/voxid-gui/src/app/views/degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L362-L369) が `self.bridge` の不在で即座に `"Audio engine bridge is unavailable."` を返し、`VoxidApp`（[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L309-L542)）が接続コンテキストを保持していないため再初期化も行えない。

### 3. GUI 起動後の暗黙保存経路と初回保存ディレクトリ

クリーン起動後の暗黙書き込みを完全に防ぐ上では、ウィンドウ境界監視と初回保存の 2 点に注意が必要である。
第一に、[crates/voxid-gui/src/app/lifecycle.rs](../../crates/voxid-gui/src/app/lifecycle.rs#L37-L54) の `attach_window` はウィンドウ表示やリサイズごとに `BridgeEffect::SetWindowBounds` を送出し、[crates/voxid-gui/src/bridge/config_store.rs](../../crates/voxid-gui/src/bridge/config_store.rs#L306-L329) の `set_window_bounds` が `pending_save = true` を立てるため、5 秒後の `flush_debounced_save`（268〜282 行目）や終了時フラッシュが未編集状態でも `config.toml` を書き出す経路になり得る。
第二に、[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L169-L182) の `save_config` が呼ぶ [write_atomic](../../crates/voxid/src/fs.rs#L1144-L1164) は `save_snapshot`（275 行目）や `save_onboarding_marker`（[crates/voxid/src/install.rs](../../crates/voxid/src/install.rs#L946-L965)）と異なり親ディレクトリの `fs::create_dir_all` を行わないため、`~/Library/Application Support/voxid` 不在のクリーン環境から利用者が初めて明示保存すると `ENOENT` で失敗する。

## 実装すること

本 ADR では、`config.toml` の自動作成と初期化を一切行わず、クリーンインストール直後からデーモン無限ループと `self.bridge == None` を防ぐ以下の 4 つの変更を実装する。

### 1. `config.toml` の非自動作成と `voxid run` / `voxid daemon` の安全動作

`voxid daemon install`、`voxid run` / `voxid engine serve`、および `voxid-gui` のいずれの起動および登録経路でも、`config.toml` の自動生成、初期化、および上書きは一切実装しない。
[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L246-L248) および Windows 版 [1668-1670 行目](../../crates/voxid-cli/src/engine_cmd.rs#L1668-L1670) の `run_daemon` は従来どおり変更せず、`config.toml` 不在時は `--config` 指定と既定パスのいずれであっても非ゼロ終了コードと `config file <path> does not exist` エラーを返してタイプミス、マウント外れ、および権限異常を隠さない。

一方、利用者が GUI での設定変更や CLI 編集コマンドで明示的に設定を永続化する初回保存だけが失敗しないよう、[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L169-L182) の `save_config` に限り、`path.parent()` が非空かつ存在しない場合に `fs::create_dir_all(parent)` を行ってから `write_atomic` へ渡す。
また、クリーンインストール時の `voxid-gui` が起動直後のウィンドウ配置通知だけで空設定をディスクへ書き出す事故を防ぐため、[crates/voxid-gui/src/bridge/config_store.rs](../../crates/voxid-gui/src/bridge/config_store.rs#L306-L329) の `GuiEngineBridge::set_window_bounds` は、`wasm` 以外のネイティブ環境で `config_path` がディスク上にまだ存在しない場合（`!self.config_path.exists()`）に `BridgeCore::set_window_bounds_with`（および `apply_window_bounds`）を呼ばず、メモリ上の `self.config.window_bounds = Some(bounds)` と `self.sync_runtime_config()` のみを更新して `pending_save = true` および `last_dirty_at` を立てずに `Ok(())` を返す。
既存ファイルが存在する場合（`self.config_path.exists()`）のみ、従来どおり `BridgeCore::set_window_bounds_with` とデバウンス保存を実行する。

### 2. OS サービス定義の無限クラッシュループ防止と不在時登録ガード

[crates/voxid/src/daemon.rs](../../crates/voxid/src/daemon.rs#L165-L191) の `render_macos_launch_agent_plist_with_log_dir` は、`man launchd.plist` の仕様に従い `RunAtLoad` と `KeepAlive.SuccessfulExit` を削除し、`KeepAlive` を `PathState` 単一キーのみへ変更する。

```xml
  <key>KeepAlive</key>
  <dict>
    <key>PathState</key>
    <dict>
      <key>{cfg}</key>
      <true/>
    </dict>
  </dict>
```

この定義により、`KeepAlive` 辞書内の複数キー OR 評価による `SuccessfulExit = false` 暴走を完全に排除し、`config.toml` が存在しない間は `PathState` が偽となって `launchd` が再起動ループを起こさない。
ただし、下述のとおり `config.toml` 不在時に `launchctl bootstrap` を省略した同一セッション中では、後から `config.toml` を保存した直後に `launchd` がジョブを拾って自動起動することはなく、次回ログイン時（`launchd` が `plist` を読み込む時点）または設定保存後の `voxid daemon start` 実行時から `PathState` による常駐維持と `voxid daemon stop`（`launchctl bootout`、[crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs#L678-L690)）による停止の双方が有効になる。
既存の [crates/voxid-cli/tests/adr0162_daemon_cli.rs](../../crates/voxid-cli/tests/adr0162_daemon_cli.rs#L32-L90) の `adr0162_a1_render_macos_plist_linux_unit_and_windows_task` は関数全体を改名せず、Windows タスク定義、レガシーサービス警告、および `--dry-run` 出力等の残部検証を維持する。
その上で、本 ADR が変更する macOS plist の `PathState`（旧 `RunAtLoad` と `SuccessfulExit` 検証の削除）および Linux unit の `ConditionPathExists=` 検証のみを `adr0218_` テスト（`crates/voxid/tests/adr0218_config_non_bootstrap.rs` の `adr0218_i2_a1_daemon_definitions_guard_missing_config`）へ分離する。

Linux では、[crates/voxid/src/daemon.rs](../../crates/voxid/src/daemon.rs#L252-L270) の `render_linux_systemd_daemon_unit_with_log_dir` の `[Unit]` セクションへ `ConditionPathExists=<config_path>` を追加し、`config.toml` 不在時に `systemd --user` がユニットを失敗扱いおよび `Restart=on-failure` ループへ入れず静かにスキップするようにする。
Windows の `render_windows_user_task_xml`（[crates/voxid/src/daemon.rs](../../crates/voxid/src/daemon.rs#L305-L346)）は、Task Scheduler XML の `<LogonTrigger>` に宣言的なファイル存在条件キーが存在しないため、`LogonTrigger` と `<RestartOnFailure><Interval>PT5S</Interval><Count>3</Count></RestartOnFailure>`（最大 3 回で停止、無限ループなし）および `HKCU\...\Run` フォールバック（単発実行）の制約を前提として動作させる。

加えて、[crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs#L223) の `DaemonCommand::Install`（および `register_service` [533-592 行目](../../crates/voxid-cli/src/daemon_cmd.rs#L533-L592)）は、`abs_cfg` がディスク上に存在しない場合にサービス定義ファイルの書き出しと `launchctl bootout`（既存登録の掃除）や `systemctl --user daemon-reload` / `enable` 登録のみを行い、`launchctl bootstrap` や `systemctl --user enable --now` による即時起動をスキップする。
このため、`bootstrap` を省略した同一セッション中に GUI 等から `config.toml` を保存した直後は `launchd` や `systemd --user` がサービスを即座に起動せず、次回ログイン時または `voxid daemon start` 実行時から `PathState` / `ConditionPathExists` が有効になる。
同様に `DaemonCommand::Start`（[242-263 行目](../../crates/voxid-cli/src/daemon_cmd.rs#L242-L263)）も、`!abs_cfg.exists()` の場合はサービス起動やデタッチ起動を行わず `config file <path> does not exist` を標準エラーへ出して非ゼロ終了（`EXIT_IOERR`）する。

### 3. `voxid-gui` クリーン起動時の安全動作（`RuntimeMode::EmbeddedInGui` 初期化）

[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L202-L263) の `GuiEngineBridge::startup_with_policy_and_spawner` は、`vfs::load_config(&config_path)?` の結果を `config_exists = loaded.is_some()` として保持し、ファイルが存在しない場合（`!config_exists`）でも `config.toml` をディスクへ書き出さない。
その上で `DaemonAttachPolicy::AttachOrAutoStart` または `AttachOrAutoStartWithFallback` の接続手順を次のように改める。

1. まず `try_attach_daemon(&socket_path, false, &config)?` を実行し、既存の健全なデーモンが稼働中であれば `RuntimeMode::AttachedClient` として接続し、`ProtocolMismatch` や `AlreadyRunning` 等は [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) `I2`/`I5` に従ってそのままエラーを返す。
2. `try_attach_daemon` が `Ok(None)` を返し、かつ `!config_exists`（`config.toml` がディスク上に存在しない）の場合は、存在しない `config.toml` に対する `spawn_daemon`（`voxid run` デーモン自動起動）を **行わず**、直ちに `Self::startup_embedded_inner(config_path, runtime_dir, config, false)` を呼び出してメモリ上の `VoxidConfig::default().normalized()` による `RuntimeMode::EmbeddedInGui` で正常初期化する。
3. `try_attach_daemon` が `Ok(None)` を返し、かつ `config_exists == true` の場合のみ、従来どおり `spawn_daemon` と待機（`AttachOrAutoStartWithFallback` 時のみ `EmbeddedInGui` へフォールバック）を実行する。

これにより、`config.toml` が存在しないクリーンインストール時の `voxid-gui` では、`self.bridge` が `Some(...)`（`RuntimeMode::EmbeddedInGui`）として起動し、`"Audio engine bridge is unavailable."` や `"Audio is stopped"` にならず、`"Open Driver Settings"` および `OnboardingWizard` がそのまま利用できる。
`config.toml` のディスク作成は、利用者がデバイス追加や設定保存などの明示的な変更を行ったときにだけ実行される。

### 4. `self.bridge == None` 時の非同期 `RetryAudioIo` 復旧

`config.toml` が存在する状態でデーモン起動タイムアウトや `ProtocolMismatch` 等の外部要因により万一 `self.bridge == None` で `VoxidApp` が起動した場合にも、UI スレッドを止めずに復旧できるようにする。
[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs) の `VoxidApp` に、`bridge_config_path: PathBuf`、`bridge_runtime_dir: PathBuf`、`bridge_explicit_isolated_shm: bool`、`#[cfg(all(unix, not(target_family = "wasm")))] bridge_attach_policy: Option<crate::bridge::DaemonAttachPolicy>`、ならびに非同期再初期化追跡用の `bridge_reinit_op_id: Option<OperationId>` と `#[cfg(not(target_family = "wasm"))] bridge_reinit_rx: Option<std::sync::mpsc::Receiver<Result<GuiEngineBridge, String>>>` を保持させる（`new_with_config_and_runtime_dir_inner` で `startup_for_test` 分岐へ渡す前に各値を複製して保存する）。

`self.bridge == None` の状態で `DegradedAction::RetryAudioIo`（[crates/voxid-gui/src/app/views/degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L362-L369)）が呼ばれたときは、既存の二重起動ガードに加えて `self.bridge_reinit_op_id.is_some()` と `self.bridge_reinit_rx.is_some()` を検査する。
未実行であれば `LoadingTracker` へ操作を登録して `bridge_reinit_op_id` を保持し、`degraded_diagnosis_modal.active_action = Some(DegradedAction::RetryAudioIo)` および `DegradedRecoveryFeedback::InProgress { message: "Reconnecting audio engine...".to_string() }` へ遷移させた上で、`std::thread::spawn` を起動して `mpsc::channel` の送信端へ再初期化結果を返す。
ワーカースレッド内では、`bridge_explicit_isolated_shm` が `true` の場合は `GuiEngineBridge::startup_for_test`、`false` かつ Unix で `bridge_attach_policy` が `Some(policy)` の場合は `GuiEngineBridge::startup_with_policy`、それ以外は `GuiEngineBridge::startup` を呼ぶ（`wasm` 環境では同期的に `GuiEngineBridge::new_wasm(VoxidConfig::default())` で完了する）。

33 ms 周期の `tick_loading()`（[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L1872-L1895)）からは新規メソッド `poll_bridge_reinit(&mut self) -> bool` を呼び出し、`bridge_reinit_rx.try_recv()` で結果を回収する。
結果を受信した時点で `bridge_reinit_op_id` を `LoadingTracker::finish` で終了して `bridge_reinit_rx` を解放し、`Ok(new_bridge)` の場合は以下の手順で初期起動時（[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L1264-L1340)）と同等に UI 状態を再構築した上で `finalize_degraded_recovery_action` を呼ぶ。

1. `new_bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled)` を実行し、`self.bridge = Some(new_bridge)` を格納した上で `self.sync_desired_from_bridge()` を実行する。
2. 起動失敗時に保持していた古いエラーを消すため `self.last_error = None` を設定した後に `self.drain_bridge_warnings()` を呼び出し、新ブリッジに警告がある場合のみそれを `self.last_error` へ記録する。
3. `self.bridge` から `refresh_catalog()` を呼び出して `self.catalog_snapshot` を更新し、`self.monitor_devices` を `["System Default", "None"]` から再構築して `self.catalog_snapshot.physical_outputs` の各 `uid` および設定済み `monitor_device` を重複なく追加し、`self.project_selected_monitor_device_idx()` で現在設定に同期する。
4. `self.driver_status`、`self.platform`、および `self.refresh_preflight()` を更新した上で、初期起動時（[1346-1409 行目](../../crates/voxid-gui/src/app/mod.rs#L1346-L1409)）に `bridge` から初期化していた残りの状態を同期する。具体的には、`self.next_channel_id` と `self.next_group_id` は現在値と `cfg.inputs.len() as u32 + 1` / `cfg.groups.len() as u32 + 1` の大きい方（`.max(...)`）へ引き上げて ID 衝突を防ぎ、`self.asset_catalog`（`scan_audio_assets`）、`self.recording_dir_input`、`self.recording_target_draft`、`self.bgm_selected_track_id`、`self.bgm_transition_mode`、`self.bgm_fade_seconds`、および `self.apply_ui_layout_config(&cfg.ui_layout.clamped(), &cfg.se_queues)` を `new_bridge.config()` から同期する（`desired_config`、`graph_revision`、および `se_queues` 状態は手順 1 の `sync_desired_from_bridge()` で同期済みであり、`last_recording_elapsed_sec` やモーダル、ドラッグ、フォーカス等の過渡的 UI 状態は同期不要として維持する）。

一方、`Err(detail)` を受信した場合はその `detail` を、チャネル切断（`TryRecvError::Disconnected`）を受信した場合は固定のエラーメッセージ（`"Audio engine bridge reinitialization worker disconnected unexpectedly.".to_string()`）を失敗理由 `detail` として生成し、`self.degraded_diagnosis_modal.active_action = None`、`self.last_error = Some(detail.clone())`、および `DegradedRecoveryFeedback::Failed { message: format!("Audio engine bridge is unavailable: {detail}") }` を設定する。

### 5. 仕様書（`docs/specifications.md`）の更新

[docs/specifications.md](../../docs/specifications.md#L249)（CLI 表の `voxid run` 動作）、[261-264 行目](../../docs/specifications.md#L261-L264)（CLI の設定ファイル不在時動作）、[287 行目](../../docs/specifications.md#L287)（GUI 節の `config.toml` 非存在時 `EmbeddedInGui` 起動および `RetryAudioIo` 非同期再初期化）、ならびに [577 行目](../../docs/specifications.md#L577)（クロスプラットフォーム統合インストーラー節の `LaunchAgent` `PathState` と非自動作成方針）を本 ADR の振る舞いに合わせて更新し、本 ADR へのリンクを添える。

## 実装しないこと

- 起動時、デーモン登録時、または CLI 読み取り時における `config.toml` の自動作成、初期化、修復、およびリセット処理（`ensure_default_config_exists` の類は一切実装しない）。
- 不在の `config.toml`（`--config` 指定および既定パスの双方）に対する `voxid run` / `voxid engine serve` のフォールバック起動（タイプミス、マウント外れ、権限異常を隠さないため非ゼロ終了を維持する）。
- `voxid status` や `voxid install verify` など読み取り専用コマンド実行時のファイル作成（[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L481-L486) および [crates/voxid/src/install.rs](../../crates/voxid/src/install.rs#L1192-L1200) の読み取り専用契約を維持）。
- `scripts/macos/build-macos-pkg.sh` からの `config.toml` 生成ハードコード。
- `config.toml` が存在する通常環境における `DaemonAttachPolicy::AttachOrAutoStart` の `EmbeddedInGui` 暗黙フォールバック解禁や、`ProtocolMismatch` 時のフォールバック解禁（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) `I2`/`I5` を維持）。

## 型とデータ構造

`crates/voxid/src/fs.rs` へ新規公開関数は追加しない（既存の `load_config` と `save_config` のみを維持し、`save_config` 内に明示保存時の親ディレクトリ作成だけを追加する）。

[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs) の `VoxidApp` には再接続コンテキストと非同期再初期化状態を保持するフィールドを追加し、`tick_loading()` から呼び出す `poll_bridge_reinit(&mut self) -> bool` を設ける。

```rust
pub struct VoxidApp {
    // ... existing fields ...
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
    pub(crate) bridge_reinit_rx: Option<std::sync::mpsc::Receiver<Result<GuiEngineBridge, String>>>,
}
```

## 不変条件

- `I1`: `voxid daemon install`、`voxid run`、`voxid engine serve`、`voxid daemon start`、および `voxid-gui` の起動処理は、`config.toml`（およびその親ディレクトリ）が存在しない状態で実行されても `config.toml` を一切作成せず、既存ファイルや壊れたシンボリックリンクも変更しない。
- `I2`: `render_macos_launch_agent_plist_with_log_dir` は `RunAtLoad` と `KeepAlive.SuccessfulExit` を出力せず `KeepAlive` に `PathState`（`<config_path>: true`）のみを出力し、`render_linux_systemd_daemon_unit_with_log_dir` は `ConditionPathExists=<config_path>` を出力し、`voxid daemon install` は `config.toml` 不在時に `launchctl bootstrap` や `systemctl --user enable --now` 等でプロセスを起動せず、`voxid daemon start` および `voxid run` は `config.toml` 不在時に非ゼロ終了コードで失敗する。
- `I3`: `GuiEngineBridge::startup_with_policy_and_spawner` は、`config.toml` 不在かつ既存デーモン未稼働時に `spawn_daemon` を呼ばずメモリ上の `VoxidConfig::default().normalized()` を用いて `RuntimeMode::EmbeddedInGui` で正常初期化して `!config_path.exists()` を保ち、一方 `config.toml` 存在時は [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) `I5` に従ってデーモン接続または自動起動（および `ProtocolMismatch` 拒否）を行う。
- `I4`: `voxid-gui` は `config.toml` 不在時の起動後に `self.bridge.is_some()` かつ `preflight_report.compatibility` が実プラットフォーム相当で開始し、自動ウィンドウ配置通知（`SetWindowBounds`）のみでは `config.toml` をディスクへ新規作成せず、利用者が設定保存（`save_config`）を明示実行したときのみ親ディレクトリを作成して `config.toml` を書き出す。
- `I5`: 万一 `self.bridge == None` で起動した `VoxidApp` において `DegradedAction::RetryAudioIo` が呼ばれたときは、UI スレッドをブロックせずバックグラウンドスレッドと `tick_loading()` の `poll_bridge_reinit()` で `GuiEngineBridge` を非同期再初期化し、成功時は `bridge`、`catalog_snapshot`、および `monitor_devices` を再構築して復旧し、失敗時は具体的な診断エラーを返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `config.toml` 不在（親ディレクトリも不在）で `voxid daemon install --dry-run --no-start` および `voxid daemon install` を実行する | macOS plist に `PathState` のみ（`RunAtLoad` / `SuccessfulExit` なし）、Linux unit に `ConditionPathExists=` が含まれ、実インストール時も `config.toml` は作成されず、サービス即時起動も実行されない | `I1, I2` |
| 既定パスまたは明示 `--config /tmp/missing.toml`（不在）で `voxid run --foreground` / `voxid daemon start` を実行する | `config.toml` を作成せず（`!config_path.exists()`）、`does not exist` エラーで非ゼロ終了する | `I1, I2` |
| 不正な TOML を書き込んだ `config.toml` で `voxid run` を実行する | 既存ファイルを上書きや初期化せず、パースまたは検証エラーで非ゼロ終了する | `I1, I2` |
| `config.toml` 不在かつ既存デーモン未稼働で `GuiEngineBridge::startup_with_policy_and_spawner`（`AttachOrAutoStart`）を呼ぶ | `spawn_daemon` は 0 回、`RuntimeMode::EmbeddedInGui` で `Ok(...)` を返し、`!config_path.exists()` を維持する | `I1, I3` |
| `config.toml` 存在下で `GuiEngineBridge::startup_with_policy_and_spawner` を呼ぶ（正常デーモン / `ProtocolMismatch` / `spawn` 失敗） | 正常デーモン時は `AttachedClient`、`ProtocolMismatch` 時はフォールバックせず `Err(ProtocolMismatch)`、`AttachOrAutoStart` の `spawn` 失敗時は `Err` を返す | `I3` |
| `config.toml` 不在で `VoxidApp` を起動し `set_window_bounds`（自動境界通知）を実行する | `self.bridge.is_some()`、`"Audio is stopped"` / `"Audio engine bridge is unavailable."` にならず、ディスク上に `config.toml` は作成されない（`!config_path.exists()`） | `I1, I4` |
| 親ディレクトリ不在の `config.toml` に対し明示的に `save_config`（または GUI 設定保存）を実行する | 親ディレクトリと有効な `config.toml` が作成され、`load_config` が `Ok(Some(_))` を返す | `I4` |
| `self.bridge == None` の `VoxidApp` で `DegradedAction::RetryAudioIo` を実行する | 即座に `InProgress` へ遷移し、`tick_loading()` 完了後に成功時は `self.bridge.is_some()`、`catalog_snapshot`、および `monitor_devices` が再構築されて復旧し、失敗時は具体的エラーを返す | `I5` |

## 受けいれ条件

- `A1`: `crates/voxid/src/daemon.rs` と `crates/voxid/src/fs.rs` が本 ADR の `I1`、`I2`、`I4` を満たし、`crates/voxid-cli/tests/adr0162_daemon_cli.rs`（`adr0162_a1_render_macos_plist_linux_unit_and_windows_task` の関数名は維持し、旧 `RunAtLoad` / `SuccessfulExit` 検証を `adr0218_` テストへ分離した残部）と `crates/voxid/tests/adr0218_config_non_bootstrap.rs` が全件通過すること。
- `A2`: `voxid daemon install`、`voxid daemon start`、`voxid run`、および `voxid engine serve` が `config.toml` 不在時にファイルを新規作成せず、かつ無限クラッシュループや不正な自動起動を起こさず、`crates/voxid-cli/tests/adr0218_daemon_no_bootstrap.rs` が全件通過すること。
- `A3`: `voxid-gui` が `config.toml` 不在時に `RuntimeMode::EmbeddedInGui` で正常起動して `!config_path.exists()` を保ち、明示保存時のみ永続化し、かつ `self.bridge == None` 時の非同期 `RetryAudioIo` で復旧でき、`crates/voxid-gui/tests/adr0218_gui_clean_startup.rs` および既存テスト（`adr0162_attached_lifecycle`、`adr0072_debounced_save_and_flush`、`adr0178_bridge_platform_core`）が全件通過すること。
- `A4`（実機確認）: macOS 実機で `~/Library/Application Support/voxid` 不在のクリーン状態から `Voxid-macos-<arch>.pkg`（`Start Background Audio Engine at Login` 有効）を導入し、`config.toml` が自動作成されないまま `com.voxid.engine` が `daemon-bootstrap.log` でクラッシュループしないこと、ならびに `Voxid.app` 起動後に `"Audio is stopped"` または `"Audio engine bridge is unavailable."` にならず `Open Driver Settings` と `OnboardingWizard` が利用可能であることをメンテナーが確認すること。
- `A5`: [docs/specifications.md](../../docs/specifications.md)（[249 行目](../../docs/specifications.md#L249)、[261-264 行目](../../docs/specifications.md#L261-L264)、[287 行目](../../docs/specifications.md#L287)、および [577 行目](../../docs/specifications.md#L577)）が本 ADR の `config.toml` 非自動作成、`PathState` / `ConditionPathExists`、GUI メモリ上起動、および `RetryAudioIo` 非同期再初期化の仕様へ更新されていること。

## テスト設計

テスト関数名は `adr` スキルの規則に従い `adr0218_i<番号>_...` および `adr0218_a<番号>_...` とする。

- `crates/voxid/tests/adr0218_config_non_bootstrap.rs`（新規単体および結合テスト）:
  - `adr0218_i2_a1_daemon_definitions_guard_missing_config`: `render_macos_launch_agent_plist_with_log_dir` の出力に `<key>PathState</key>` と `<key><config_path></key><true/>` が含まれ `<key>RunAtLoad</key>` および `<key>SuccessfulExit</key>` が含まれないこと、ならびに `render_linux_systemd_daemon_unit_with_log_dir` の出力に `ConditionPathExists=<config_path>` が含まれることを検証する。
  - `adr0218_i4_a1_save_config_creates_missing_parent_only_on_explicit_save`: 親ディレクトリごと不在のパスに対して `load_config` は `Ok(None)` のままファイルやディレクトリを作らず、明示的な `save_config` のみが親ディレクトリを作成して有効な TOML を書き出すことを検証する。
- `crates/voxid-cli/tests/adr0218_daemon_no_bootstrap.rs`（新規 CLI 結合テスト）:
  - `adr0218_i1_i2_a2_daemon_install_and_start_never_create_missing_config`: クリーンな一時 `HOME` / `XDG_CONFIG_HOME` 上で `voxid daemon install --dry-run` および保護された一時サービスディレクトリへの `voxid daemon install` を実行した後に `!config_path.exists()` が成り立つこと、ならびに `config.toml` 不在時の `voxid daemon start` がファイルを作成せず非ゼロ終了することを検証する。
  - `adr0218_i1_i2_a2_voxid_run_rejects_missing_default_and_explicit_config`: クリーンな一時 `HOME` で引数なし `voxid run --foreground`、`--config <OS 既定パス>`、および `--config <存在しない明示パス>` のいずれもが `config.toml` を作成せず（`!config_path.exists()`）`does not exist` エラーで非ゼロ終了すること、ならびに不正 TOML を書いた既存 `config.toml` を上書きせずエラー終了することを検証する。
- `crates/voxid-gui/tests/adr0218_gui_clean_startup.rs`（新規結合テストおよび `#[gpui::test]`）:
  - `adr0218_i1_i3_a3_gui_bridge_clean_startup_uses_embedded_without_writing_config`: `config.toml` 不在かつデーモン未稼働の状態で `GuiEngineBridge::startup_with_policy_and_spawner(..., DaemonAttachPolicy::AttachOrAutoStart, ...)` を呼び出し、`spawn_daemon` が一切呼ばれず `RuntimeMode::EmbeddedInGui` で成功し、`!config_path.exists()` が保たれることを検証する。
  - `adr0218_i1_i4_a3_gui_app_clean_startup_allows_settings_and_persists_only_on_explicit_save`: `config.toml` 不在から起動した `VoxidApp` の `self.bridge.is_some()` が成り立ち、`"Audio is stopped"` / `"Audio engine bridge is unavailable."` にならず、自動 `set_window_bounds` だけでは `!config_path.exists()` を保ち、明示的な設定変更と保存（`SaveConfigNow`）後にはじめて `config.toml` が作成されることを検証する。
  - `adr0218_i5_a3_gui_app_retry_audio_io_recovers_from_none_bridge`: `self.bridge == None` で開始した `VoxidApp` から `DegradedAction::RetryAudioIo` を実行すると即座に `DegradedRecoveryFeedback::InProgress` へ遷移し、`tick_loading()` の `poll_bridge_reinit()` 完了後に成功時は `self.bridge.is_some()`、`catalog_snapshot`、および `monitor_devices` が再構築されて復旧し（かつ `config.toml` 不在時はファイルを作成せず）、失敗時は具体的診断エラーへ遷移することを検証する。
- 手動確認（`A4`）:
  1. macOS のテスト環境から `~/Library/Application Support/voxid` と `~/Library/LaunchAgents/com.voxid.engine.plist` を削除し、クリーン状態を作る。
  2. `Voxid-macos-<arch>.pkg` を `Start Background Audio Engine at Login` 有効で導入する。
  3. `~/Library/Application Support/voxid/config.toml` が自動作成されていないこと（`!exists`）、`~/Library/Logs/voxid/daemon-bootstrap.log` に 10 秒周期のクラッシュループが出ないこと、および `~/Library/LaunchAgents/com.voxid.engine.plist` に `PathState` のみが設定されていることを確認する。
  4. `/Applications/Voxid.app` を起動し、トップバーおよび診断モーダルが `"Audio is stopped"` / `"Audio engine bridge is unavailable."` にならず `Open Driver Settings` と `OnboardingWizard` が利用できること、さらに任意の設定保存操作後に `~/Library/Application Support/voxid/config.toml` が初めて作成されることを確認する。

## トレードオフ

- **`config.toml` を自動生成せず GUI を `EmbeddedInGui` で起動する選択**:
  クリーンインストール直後にバックグラウンドデーモンを強制起動する方式（既定 `config.toml` の自動初期化）と比べ、GUI 起動時に `config.toml` を作成しない限りユーザーはウィンドウを閉じた後も常駐するヘッドレスデーモンを持たず、アプリ終了時に音声処理が停止する。
  しかし、起動時の自動ファイル作成を完全に廃することで、既存ファイル消失時や外付けドライブ未マウント時、あるいは `--config` タイプミス時に空設定で上書きや誤起動する事故を原理的にゼロにでき、クリーン起動した GUI も `EmbeddedInGui` として音声設定、ドライバ導入、およびオンボーディングを完全に実行できる安全性の利点が上回る。
  利用者がデバイスや設定を追加して保存した後は `config.toml` がディスクへ永続化される。
  ただし、同一セッション中の設定保存直後は `bootstrap` 省略により `launchd` がジョブを拾わないため即座には常駐せず、同セッション中は `EmbeddedInGui` のまま動作し、アプリ再起動時（`AttachOrAutoStart` の自動起動）または次回ログイン時（および `voxid daemon start` 実行時）から `LaunchAgent` の `PathState` による常駐デーモン運用へ移行する。

- **`LaunchAgent` の `KeepAlive` を `PathState` 単一キーとし `SuccessfulExit` を外す選択**:
  `KeepAlive` に `PathState` と `SuccessfulExit = false` を並べる案は一見すると安全だが、`man launchd.plist` のとおり `KeepAlive` 辞書内の複数キーは OR 評価されるため、`config.toml` 不在時にも `SuccessfulExit = false` による無限クラッシュループが残ってしまう。
  `PathState` のみを指定し `daemon install` 時も `config.toml` 不在なら `bootstrap` を呼ばない方式にすれば、不在時の無限ループを確実に防げる。
  なお、同一セッション中の設定保存直後は `launchd` がジョブをロードしていないため即座には常駐しないものの、次回ログイン時または `voxid daemon start` 実行時から `PathState` による自動常駐が有効になる。
  一方で、`config.toml` が存在する状態でエンジンが異常終了しただけでなく万一正常終了（終了コード 0）した場合も `launchd` が再起動対象とするため、意図的に停止するときは既存の `voxid daemon stop`（`launchctl bootout`）を必ず経由する運用とする。

- **初回永続化を明示保存に限定し `SetWindowBounds` 単独で作成しない選択**:
  ウィンドウ表示直後の `observe_window_bounds` で即座に `config.toml` を書き出すと、何も設定していない初回起動や外付け設定ボリューム未マウント時に空設定ファイルが作られてしまう。
  `!config_path.exists()` 時は `SetWindowBounds` でメモリ上の保持のみにとどめ、明示保存時のみ `save_config` で親ディレクトリ作成と書き込みを行うことで、非意図的なファイル生成と既存環境消失時の上書き事故を防げる。
  その代償として、設定を一切変更せずウィンドウ位置だけを動かして閉じた初回起動ではウィンドウ位置が保存されないが、設定ファイル非自動作成の原則との整合性を優先する。

## 参考文献

- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0202: クロスプラットフォームの統合インストーラーおよびアンインストーラー設計](0202-cross-platform-installer-and-uninstaller.md)
- macOS `launchd.plist(5)` マニュアル（`KeepAlive`、`PathState`、`SuccessfulExit`、`RunAtLoad` の各仕様）
- [scripts/macos/build-macos-pkg.sh](../../scripts/macos/build-macos-pkg.sh): macOS `.pkg` インストーラ生成および `postinstall` による `LaunchAgent` 登録スクリプト
- [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs): 設定パス解決（`resolve_default_config_path`）および `config.toml` 読み書き（`load_config` / `save_config`）
- [crates/voxid/src/daemon.rs](../../crates/voxid/src/daemon.rs): macOS LaunchAgent plist、Linux systemd ユニット、および Windows タスク定義の生成
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs): エンジン実行モード（`RuntimeMode::EmbeddedInGui` / `AttachedClient`）定義
- [crates/voxid/src/install.rs](../../crates/voxid/src/install.rs): 導入診断（`install verify`）およびオンボーディングマーカー永続化
- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs): CLI エントリポイントおよび設定パス解決とエラー出力
- [crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs): `voxid daemon install` / `start` / `stop` サブコマンドおよび OS サービス登録
- [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs): `voxid run` / `engine serve` 実行および設定ファイル不在時の終了処理
- [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs): `voxid-gui` エントリポイントおよび既定 `AttachOrAutoStart` ポリシー指定
- [crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs): `GuiEngineBridge` 初期化およびデーモン接続と自動起動制御
- [crates/voxid-gui/src/bridge/config_store.rs](../../crates/voxid-gui/src/bridge/config_store.rs): GUI 設定のデバウンス保存およびウィンドウ境界更新（`set_window_bounds`）
- [crates/voxid-gui/src/degraded.rs](../../crates/voxid-gui/src/degraded.rs): 音声縮退状態の診断表示文言および復旧アクション生成
- [crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs): `VoxidApp` 状態初期化、`tick_loading` 周期ポーリング、および非同期復旧統合
- [crates/voxid-gui/src/app/lifecycle.rs](../../crates/voxid-gui/src/app/lifecycle.rs): ウィンドウアタッチ時の境界監視と `SetWindowBounds` 送出
- [crates/voxid-gui/src/app/views/degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs): 診断モーダル UI と `DegradedAction::RetryAudioIo` 実行ハンドラ
