# ADR 0189: macOS .app バンドルパッケージング、GUI ドライバ更新および削除、および sudo 案内除去

Status: superseded-pending [{"part":"build-app-bundle.sh の既定アイコン","by":["docs/adr/0217-macos-installer-appledouble-exclusion-and-diskutil-dmg.md"],"kind":"replace"}]

## 文脈

Voxid は、[ADR 0014](0014-gui-driver-install-and-permission-actions.md) および [ADR 0062](0062-async-driver-install-nonblocking-ui.md) により、macOS 仮想音声ドライバ `Voxid.driver` を `voxid-gui` の起動前検査バナーから非同期で導入および更新する仕組みを備えている。
しかし、現行リポジトリには GUI バイナリ、CLI バイナリ、および `Voxid.driver` を一体化した macOS `.app` バンドルを組み立てるパッケージング手順が存在しない。

さらに、現行の GUI はドライバが正常に導入された後は警告バナーを閉じるため、通常運用中にドライバのバージョン確認、再導入、またはアンインストールを行う手段を持たない。
加えて、起動前検査の警告メッセージが共通フォーマット関数を通じて `sudo voxid driver install --bundle <PATH>` という CLI 手順を GUI 画面へ表示しており、デスクトップ利用者に端末操作を求める状態が残っている。

したがって本 ADR は、macOS `.app` バンドルのパッケージングと任意パスからの解決保証、GUI からのターミナル不要なドライバ更新および確認付きアンインストール、ならびに GUI 可視文言からの `sudo` 案内除去を定める。

## 調査した事項

`.worktrees/adr-proposals`（コミット `842e39d`）のコードとワークフローを調査し、以下の事実を確認した。

- **バンドル解決と CLI バイナリ探索**（[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs)）:
  `BundleSearchContext::from_env`（[23-31 行目](../../crates/voxid/src/driver/inspect.rs#L23-L31)）は `std::env::current_exe().ok()` をそのまま `exe_path` に格納し、シンボリックリンクの正規化を行わない。
  `resolve_driver_bundle_path`（[46-107 行目](../../crates/voxid/src/driver/inspect.rs#L46-L107)）は `ctx.exe_path` もそのまま参照し、`env_override`、`<exe_dir>/Voxid.driver`、`<exe_dir>/../Resources/Voxid.driver`（[59-64 行目](../../crates/voxid/src/driver/inspect.rs#L59-L64)）、および `cwd` と `exe_path` 祖先の `target/{driver-bundle,release,debug}/Voxid.driver` を順に探索する。
  `resolve_voxid_cli_bin_from`（[457-467 行目](../../crates/voxid/src/driver/inspect.rs#L457-L467)）は `exe_path` の親ディレクトリ直下にある `voxid` を `sibling.is_file()` で確認するため、`.app/Contents/MacOS/voxid` が同梱されていない場合やシンボリックリンク経由で起動された場合は失敗を返す。
  `find_dev_build_driver_script`（[444-454 行目](../../crates/voxid/src/driver/inspect.rs#L444-L454)）は [ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) に従い `ctx.exe_path` の祖先のみから `scripts/macos/build-driver-bundle.sh` を探す。
  `build_osascript_install_script`（[431-441 行目](../../crates/voxid/src/driver/inspect.rs#L431-L441)）と `OsascriptDriverInstaller`（[476-564 行目](../../crates/voxid/src/driver/inspect.rs#L476-L564)）は導入と更新用のスクリプト生成および `install_driver` と `spawn_install` のみを持ち、アンインストール機能を持たない。
- **ドライバトレイトと起動前警告文言**（[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs)）:
  `Platform`（[53-59 行目](../../crates/voxid/src/driver/mod.rs#L53-L59)）が定義されているが、`GuiDriverInstaller`（[360-369 行目](../../crates/voxid/src/driver/mod.rs#L360-L369)）は `install_driver` と `spawn_install` のみを定義し、アンインストール用のメソッドおよび結果型を持たない。
  `format_preflight_warning`（[759-776 行目](../../crates/voxid/src/driver/mod.rs#L759-L776)）は `Platform` 引数を取らず、`DriverNotInstalled`（[761-763 行目](../../crates/voxid/src/driver/mod.rs#L761-L763)）で `"voxid: warning: Voxid.driver is not installed; run \`sudo voxid driver install --bundle <PATH>\` to enable CoreAudio virtual devices"` を、`DriverProtocolMismatch`（[764-766 行目](../../crates/voxid/src/driver/mod.rs#L764-L766)）で `"voxid: warning: Voxid.driver protocol version {driver} mismatches engine {engine}; rebuild and reinstall with \`sudo voxid driver install --bundle <PATH>\`"` を返す。また `MicrophonePermission` と `SystemAudioPermission` は `Display` を実装せず `perm.as_str()` で文字列化される（[138-169 行目](../../crates/voxid/src/driver/mod.rs#L138-L169)）。
  一方、`DriverError::PermissionRequired`（[304-307 行目](../../crates/voxid/src/driver/mod.rs#L304-L307)）は CLI で非特権実行された利用者へ `sudo` コマンドを提示する。
- **CLI のドライバコマンド**（[crates/voxid-cli/src/driver_cmd.rs](../../crates/voxid-cli/src/driver_cmd.rs)）:
  `DriverCommand`（[34-70 行目](../../crates/voxid-cli/src/driver_cmd.rs#L34-L70)）と `run_driver`（[128-261 行目](../../crates/voxid-cli/src/driver_cmd.rs#L128-L261)）は `status`、`install`、および `uninstall` を備える。
  `run_driver` の `Install` と `Uninstall` は実効 UID が 0 のときに `RealPrivilegedOps` で `Voxid.driver` の配置、更新、または削除と `killall coreaudiod` を実行し、非 root 実行時は `sudo <exe> driver ...`（[191-195 行目](../../crates/voxid-cli/src/driver_cmd.rs#L191-L195)、[244 行目](../../crates/voxid-cli/src/driver_cmd.rs#L244)）を組み立てて終了コード 77 で拒否する。
  なお、`Uninstall` はドライバ未導入時に `"Voxid.driver is not installed."` を標準出力へ出して終了コード 0 で終了する（[231-234 行目](../../crates/voxid-cli/src/driver_cmd.rs#L231-L234)）。
  また、`voxid-cli` の `run_daemon`（[crates/voxid-cli/src/engine_cmd.rs:127](../../crates/voxid-cli/src/engine_cmd.rs#L127)）は `format_preflight_warning` をそのまま標準エラー出力へ出力する。
- **GUI の状態、設定画面、および確認モーダル**（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)、[crates/voxid/src/ui_state/loading.rs](../../crates/voxid/src/ui_state/loading.rs)）:
  `render_preflight_banner`（[app.rs:2700-2822](../../crates/voxid-gui/src/app.rs#L2700-L2822)）は `format_preflight_warning(warning)`（[2804 行目](../../crates/voxid-gui/src/app.rs#L2804)）をそのまま画面へ描画し、`DriverNotInstalled` に `"Install Driver"` ボタン、`DriverProtocolMismatch` に `"Update Driver"` ボタンを付与する。
  `SettingsTab`（[app.rs:1304-1309](../../crates/voxid-gui/src/app.rs#L1304-L1309)）と `render_settings_panel`（[app.rs:15700-15850](../../crates/voxid-gui/src/app.rs#L15700-L15850)）は `Recording`、`Assets`、および `Obs` の 3 タブのみを持ち、ドライバ管理画面を持たない。なお `settings-panel-overlay`（[app.rs:15750-15754](../../crates/voxid-gui/src/app.rs#L15750-L15754)）は `.occlude()` でメイン画面全体（サイドバーの警告バナーを含む）を覆う。
  `ConsentAction`（[loading.rs:21-27](../../crates/voxid/src/ui_state/loading.rs#L21-L27)）と `render_consent_modal`（[app.rs:16741-16818](../../crates/voxid-gui/src/app.rs#L16741-L16818)）には削除確認用の仕組みがあるが、ドライバアンインストール用のアクションと処理（`confirm_consent_prompt` [app.rs:4172-4183](../../crates/voxid-gui/src/app.rs#L4172-L4183)）は実装されていない。
  `GuiEngineBridge`（[bridge.rs:1770-1819](../../crates/voxid-gui/src/bridge.rs#L1770-L1819)）は `refresh_preflight`、`install_or_update_driver`、および `spawn_install_or_update_driver` を持つが、ドライバ詳細状態取得とアンインストール呼び出しを持たない。
  なお、`CliDaemonRestartController`（[bridge.rs:355-366](../../crates/voxid-gui/src/bridge.rs#L355-L366)）および `spawn_default_detached_daemon`（[bridge.rs:896-908](../../crates/voxid-gui/src/bridge.rs#L896-L908)）はいずれも `std::env::current_exe()` の親ディレクトリにある `voxid` を優先探索するが、シンボリックリンク経由起動時の `canonicalize` は行わない。
- **既存パッケージングとリリース CI**（[scripts/macos/build-driver-bundle.sh](../../scripts/macos/build-driver-bundle.sh)、[.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml)）:
  `scripts/macos/build-driver-bundle.sh`（[1-131 行目](../../scripts/macos/build-driver-bundle.sh#L1-L131)）は `Voxid.driver` を組み立てて `codesign --force --deep --sign -` と検証を実行する。ただし `--out-dir` と `--profile` のみを受け付け、`--target <TRIPLE>` および `--skip-build` を持たない。
  また `scripts/macos/` に `.app` バンドル用のスクリプトはなく、`.github/workflows/release-and-nightly.yml`（[18-88 行目](../../.github/workflows/release-and-nightly.yml#L18-L88)）も `cargo build` と `cargo test` およびトレイプレビューのアップロードのみを行い、`Voxid.app` のパッケージングやアーカイブ生成を持たない。

一方、Apple の Developer ID 証明書と公証アカウントを用いたリリース CI 上の署名検証、および Finder から `/Applications/Voxid.app` を起動した実機上での GUI アンインストール動作は現時点で未確認である。
これらは受けいれ条件の確認項目として切り分ける。

## 実装すること

本 ADR では、macOS 利用者が端末を開かずにアプリとドライバを導入、更新、および削除できるよう、次の 3 点を実装する。

### 1. macOS `.app` バンドルパッケージングと任意配置でのパス解決

新規スクリプト `scripts/macos/build-app-bundle.sh` を追加し、`Voxid.app` バンドルを一貫した構成で生成できるようにする。
同スクリプトは macOS 標準の POSIX `/bin/sh` および BSD 互換コマンドで動作し、生成先に同じ構成のバンドルを配置する。

バンドル内部の配置は下表のとおりとする。

| バンドル内の相対パス | 中身 | 権限 |
| --- | --- | --- |
| `Contents/MacOS/voxid-gui` | `voxid-gui` バイナリ（`native-window,system-tray` 有効） | `0755` |
| `Contents/MacOS/voxid` | `voxid-cli` の `voxid` バイナリ | `0755` |
| `Contents/Resources/Voxid.driver` | [build-driver-bundle.sh](../../scripts/macos/build-driver-bundle.sh) が生成した HAL ドライババンドル一式 | `0755` / `0644` |
| `Contents/Info.plist` | アプリ識別子、版、TCC 利用理由キーを含むメタデータ | `0644` |

`Contents/Info.plist` には `CFBundleExecutable`（`voxid-gui`）、`CFBundleIdentifier`（`com.github.tett23.voxid`）、`CFBundleName`（`Voxid`）、`CFBundleDisplayName`（`Voxid`）、`CFBundlePackageType`（`APPL`）、`CFBundleShortVersionString` と `CFBundleVersion`（ルート [Cargo.toml](../../Cargo.toml) の `version`）、`LSMinimumSystemVersion`（`14.2`）、`NSHighResolutionCapable`（`true`）、`NSMicrophoneUsageDescription`（[ADR 0008](0008-native-driver-install-and-permissions.md) 準拠）、および `NSAudioCaptureUsageDescription`（[ADR 0013](0013-physical-device-app-and-system-audio-capture.md) 準拠）を必ず記述する。
なお、アイコンファイル `Contents/Resources/Voxid.icns` が `--icon <PATH>`（または環境変数 `VOXID_MACOS_ICON`）で指定された場合、または既に存在する場合は同梱して `CFBundleIconFile` を記述し、省略された場合や未指定時は `CFBundleIconFile` を付けずにパッケージングを成功させてランタイムの Dock アイコン描画（[crates/voxid-gui/src/main.rs:537-748](../../crates/voxid-gui/src/main.rs#L537-L748)）を継続利用する。

あわせて、[scripts/macos/build-driver-bundle.sh](../../scripts/macos/build-driver-bundle.sh) に `--target <TRIPLE>` および `--skip-build` オプションを追加する。`--target <TRIPLE>` 指定時は `cargo build --target <TRIPLE>` を行って `target/<TRIPLE>/<profile>/libvoxid_hal_driver.dylib` を参照し（未指定時は `target/<profile>/libvoxid_hal_driver.dylib`）、`--skip-build` 指定時は `cargo build` を省いて既存の `dylib` から `Voxid.driver` を組み立てる。

署名は内側から外側への順序で行い、ローカルおよび通常の CI ではアドホック署名（`--sign -`）を既定とする。
リリース向けには `--sign-identity <IDENTITY>`（または環境変数 `VOXID_CODESIGN_IDENTITY`）と `--entitlements <PATH>`（または環境変数 `VOXID_MACOS_ENTITLEMENTS`）の署名フックを用意する。
`"-"` 以外のアイデンティティが指定された場合、スクリプトは `Voxid.driver` 内のバイナリとバンドル、`Contents/MacOS/voxid`、`Contents/MacOS/voxid-gui`、および `Voxid.app` 全体に対して `--options runtime --timestamp` を付与して署名し（エンタイトルメント指定時は `voxid-gui` と `voxid` に適用する）、最後に `codesign --verify --deep --strict` で検証する。

あわせて、[.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml) の `aarch64-apple-darwin` ジョブに `scripts/macos/build-app-bundle.sh` の呼び出しを追加する。
同ジョブは既に `cargo build` で生成済みの `--target aarch64-apple-darwin --profile release --skip-build` を指定して `Voxid.app` を組み立て、`ditto -c -k --sequesterRsrc --keepParent` で `Voxid-macos-aarch64.zip` としてアーカイブした上で `actions/upload-artifact@v4` でアップロードする。

さらに、[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs) の `BundleSearchContext::from_env`、`resolve_driver_bundle_path`、および `resolve_voxid_cli_bin_from`、ならびに [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の `CliDaemonRestartController` と `spawn_default_detached_daemon` を強化し、`/Applications/Voxid.app` をはじめスペースや記号を含む任意ディレクトリ、およびシンボリックリンク経由で起動された場合でも確実に `Contents/Resources/Voxid.driver` と `Contents/MacOS/voxid` を解決できるようにする。
具体的には、`BundleSearchContext::from_env` が取得した `current_exe()` を `fs::canonicalize` で実体パスへ正規化する（失敗時は元のパスを保持する）。
加えて、`resolve_driver_bundle_path` の内部でも `ctx.exe_path` を `fs::canonicalize`（失敗時は元の `exe_path` を保持）してからバンドル候補を探索し、`from_env()` を経由しない単体テストでもシンボリックリンク経由の解決を保証する。
同様に `resolve_voxid_cli_bin_from` も、`exe_path` の親ディレクトリに `voxid` が見つからない場合は `fs::canonicalize(exe_path)` 後の親ディレクトリを再検査し、それでも見つからない場合は [ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) に従い裸の `"voxid"` へフォールバックせず `Err` を返す。
さらに `CliDaemonRestartController`（[bridge.rs:355-366](../../crates/voxid-gui/src/bridge.rs#L355-L366)）および `spawn_default_detached_daemon`（[bridge.rs:896-908](../../crates/voxid-gui/src/bridge.rs#L896-L908)）でも `std::env::current_exe()` に対して `fs::canonicalize`（失敗時は元のパス）を適用した親ディレクトリの `voxid` を優先探索し、シンボリックリンク起動時の常駐デーモン連携も保証する。
なお、`resolve_driver_bundle_path` の探索優先順位（`VOXID_DRIVER_BUNDLE`、`<exe_dir>/Voxid.driver`、`<exe_dir>/../Resources/Voxid.driver`、`target/{driver-bundle,release,debug}/Voxid.driver`）は [ADR 0014](0014-gui-driver-install-and-permission-actions.md) の契約として維持する。

### 2. GUI からのドライバ更新とアンインストール、および確認ダイアログ

[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) に結果型 `GuiDriverUninstallOutcome`（`Uninstalled`、`NotInstalled`、`BundleMissing { searched_paths: Vec<PathBuf> }`、`Cancelled`、`Failed(String)`）を追加し、`GuiDriverInstaller` トレイトを拡張する。
既存のテストモックとの互換性を保つため、追加する `uninstall_driver` と非 `wasm` 向けの `spawn_uninstall` には既定実装を与える。

本番実装 `OsascriptDriverInstaller`（[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs)）は、`build_osascript_uninstall_script(voxid_bin: &Path) -> String` を用いて `'<voxid_bin>' driver uninstall` を組み立てる。
導入用の `build_osascript_install_script` と共有の内部ヘルパを使い、すべてのパス引数に `shell_single_quote` を、スクリプト全体に `applescript_escape` を適用した上で `/usr/bin/osascript` の絶対パスで実行する。
これにより、[ADR 0008](0008-native-driver-install-and-permissions.md) の「`voxid` CLI 自体は権限昇格を行わない」原則と [ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) の注入防止および絶対パス固定の不変条件を維持する。
`osascript` が終了コード 0 で返った場合、標準出力が `"Voxid.driver is not installed."` を含めば `GuiDriverUninstallOutcome::NotInstalled` を返し、それ以外は `GuiDriverUninstallOutcome::Uninstalled` を返す。
一方、`osascript` が非ゼロの終了コードで終了した場合、標準エラー出力に `"User canceled"` または `"-128"` が含まれれば `GuiDriverUninstallOutcome::Cancelled` を返し、その他の異常終了または起動失敗時は `GuiDriverUninstallOutcome::Failed`（標準エラー出力、空なら終了ステータス、起動失敗時はエラー詳細）を返す。
なお、更新（同一または異なるプロトコル版への再配置）は既存の `voxid driver install --bundle <PATH>` と `OsascriptDriverInstaller::spawn_install` が原子的差し替えと `coreaudiod` 再起動を行うため、同じ導入経路を再利用する。

GUI 層（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)）では、起動前バナーの消滅後も利用者がドライバを更新および削除できるよう、`SettingsTab::Driver`（左ナビゲーション項目 `"Driver"`、セレクタ `settings-nav-driver`）を追加する。
あわせて `GuiEngineBridge` に `platform(&self) -> Platform`、`driver_status(&self) -> DriverStatus`、`uninstall_driver(&mut self) -> GuiDriverUninstallOutcome`、および非 `wasm` 向けの `spawn_uninstall_driver(&mut self)` を追加し、`VoxidApp` が保持する `platform: Platform` と `driver_status: DriverStatus` を `refresh_preflight()` ごとに同期更新する。
`SettingsTab::Driver` の表示内容と操作ボタンはプラットフォーム名ではなく `driver_status.compatibility`（`Compatibility`）をキーにして次の表のとおりとし、将来の Windows ドライバ対応（[ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md)）でも `NotInstalled` / `ProtocolMismatch` / `Compatible` の表示と操作をそのまま再利用できるようにする。

| 互換状態（`Compatibility`） | 表示する状態 | 操作ボタンの状態 |
| --- | --- | --- |
| `Compatibility::NotInstalled` | 未導入と導入対象（macOS ではバンドル有無） | `Install Driver`（`settings-driver-install-btn`）を有効化し、`Update` と `Uninstall` を無効化する |
| `Compatibility::ProtocolMismatch { .. }` | 導入済み版、プロトコル不一致の旨 | `Update Driver`（`settings-driver-update-btn`）および `Uninstall Driver`（`settings-driver-uninstall-btn`）を有効化する |
| `Compatibility::Compatible` | 導入済み版とプロトコル版 | `Reinstall / Update Driver`（`settings-driver-update-btn`）および `Uninstall Driver`（`settings-driver-uninstall-btn`）を有効化する |
| `Compatibility::NotApplicable` | システムドライバ不要の旨 | ドライバ操作ボタン（`settings-driver-install-btn`、`settings-driver-update-btn`、`settings-driver-uninstall-btn`）をすべて無効（disabled）にする |

なお、`settings-panel-overlay` が `.occlude()` でメイン画面の警告バナーを覆うため、`SettingsTab::Driver` のモーダル本文内（`.occlude()` の内側）にも `self.preflight_status_message` を描画し、設定画面上から操作した `Cancelled`、`NotInstalled`、`BundleMissing`、および `Failed` のフィードバックが即座に視認できるようにする。

`"Uninstall Driver"` ボタンを押下したときは、直ちに OS の管理者認証ダイアログを起動せず、まず既存の `ConsentPromptState` と `render_consent_modal` を用いてアプリ内確認ダイアログを表示する。
そのため、[crates/voxid/src/ui_state/loading.rs](../../crates/voxid/src/ui_state/loading.rs) の `ConsentAction` に `UninstallDriver` バリアントを追加し、`ConsentPromptState::uninstall_driver()` で削除の影響（`/Library/Audio/Plug-Ins/HAL/Voxid.driver` の削除、`coreaudiod` 再起動による一時的な音声停止、および仮想デバイスの利用停止）を説明する。
利用者が確認モーダルで `"Uninstall"`（`consent-confirm-btn`）を押下したときのみ `VoxidApp::handle_uninstall_driver` を起動し、`spawn_uninstall_driver` をバックグラウンドスレッドで実行する。

非同期進行管理は [ADR 0062](0062-async-driver-install-nonblocking-ui.md) に従い、`VoxidApp` に `driver_uninstall_op_id` と `driver_uninstall_rx` を追加して `tick_loading()` の `poll_driver_uninstall` で回収する。
既存の `is_driver_install_in_progress(&self) -> bool` と `poll_driver_install(&mut self) -> bool` は既存テスト互換のためそのまま維持し、新たに両者を合わせた `is_driver_operation_in_progress(&self) -> bool` を設けて、導入または更新とアンインストールのいずれかが進行中である間は双方の操作を相互に禁止し、バナーおよび設定画面のドライバ操作ボタンをすべて無効化する。
アンインストール結果（`apply_driver_uninstall_outcome`）は全バリアントで次のとおり処理し、最後に `self.refresh_preflight()` で表示を同期する。

- `GuiDriverUninstallOutcome::Uninstalled`: `preflight_status_message` にアンインストール完了の旨（または通知と `last_error = None`）を設定し、`bridge.restart_io_driver_async()` と `self.refresh_preflight()` を呼び出して `coreaudiod` 再起動後の入出力状態と警告バナーを即座に同期する（[ADR 0113](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md) 準拠）。
- `GuiDriverUninstallOutcome::NotInstalled`: `preflight_status_message` に既に未導入である旨（`"Voxid.driver is not installed."` 等）を記録し、`coreaudiod` を再起動せず `self.refresh_preflight()` を呼び出す。
- `GuiDriverUninstallOutcome::BundleMissing { searched_paths }`: 探索パス件数と先頭パスを含むエラーメッセージを `preflight_status_message` に記録し、`self.refresh_preflight()` を呼び出す。
- `GuiDriverUninstallOutcome::Cancelled`: `preflight_status_message` にキャンセルされた旨（`"Driver uninstallation cancelled."` 等）を記録し、導入状態および構成を変更しない。
- `GuiDriverUninstallOutcome::Failed(err)`（およびチャネル切断 `Disconnected`）: `preflight_status_message` に失敗詳細を記録し、`self.refresh_preflight()` を呼び出す。

### 3. GUI 可視文言からの `sudo voxid driver ...` 除去

[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) の `format_preflight_warning`（[759-776 行目](../../crates/voxid/src/driver/mod.rs#L759-L776)）から `sudo voxid driver install --bundle <PATH>` の文言をすべて削除し、プラットフォームを受け取る `format_preflight_warning_for(platform: Platform, warning: &PreflightWarning) -> String` を中核関数として新設する。
`format_preflight_warning(warning: &PreflightWarning) -> String` は `format_preflight_warning_for(Platform::current(), warning)` へ委譲し、`voxid run` の標準エラー出力契約（`voxid: warning:` 接頭辞、[ADR 0009](0009-gui-engine-and-metering-integration.md)）を維持したまま、アプリ内の導線（`Install Driver` または `Update Driver` および `Settings -> Driver`）を案内する中立な文言へ改訂する。

さらに GUI 画面表示向けに `format_preflight_warning_for_gui(platform: Platform, warning: &PreflightWarning) -> String` を [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) に追加し、`voxid: warning:` 接頭辞を含まない自然な GUI 案内文を返す。
`format_preflight_warning_for` と `format_preflight_warning_for_gui` は全プラットフォーム・全バリアント（[ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md) で追加される `PipeWireUnavailable { reason: String }` を含む）を網羅し、いずれのプラットフォームでも `"sudo "` を含まず、Windows および Linux（`Platform::Windows` / `Platform::Linux`）では `"Voxid.driver"` を出力しない。
`VoxidApp::render_preflight_banner`（[crates/voxid-gui/src/app.rs:2804](../../crates/voxid-gui/src/app.rs#L2804)）の描画呼び出しを `format_preflight_warning_for_gui(self.platform, warning)` へ切り替え、`crates/voxid-gui/src/` および起動前警告フォーマッタの出力文字列のどこにも `sudo` コマンド案内が存在しない状態にする。

一方で、ターミナルから CLI を直接実行した利用者向けの説明は意図どおり維持する。
具体的には、[crates/voxid-cli/src/driver_cmd.rs](../../crates/voxid-cli/src/driver_cmd.rs) の `--help` テンプレートと `sudo <exe> driver ...` のリトライコマンド生成、ならびに [crates/voxid/src/driver/mod.rs:304-307](../../crates/voxid/src/driver/mod.rs#L304-L307) の `DriverError::PermissionRequired` メッセージは変更しない。

## 実装しないこと

本 ADR の実装範囲から、次の事項を除外する。

- Apple 公証（`xcrun notarytool`）の自動実行および CI への Developer ID 証明書シークレット登録（スクリプトに署名フックを用意するのみとし、証明書配置と公証運用は別途扱う）。
- `SMAppService` や `SMJobBless` を用いた特権常駐ヘルパー、および `.pkg` インストーラの導入。
- `voxid` CLI 自身による `sudo` や `osascript` の自動実行（[ADR 0008](0008-native-driver-install-and-permissions.md) を維持する）。
- Windows 向けインストーラ（MSI 等）および Linux 向けデスクトップパッケージ（AppImage や Flatpak 等）の生成。
- 既存の未使用列挙値 `ConsentAction::PrivilegedDriverInstall` の削除（既存コードへの不必要な破壊を避ける）。

## 型とデータ構造

### `crates/voxid/src/driver/mod.rs`

アンインストール結果型、トレイト拡張、および GUI 用警告フォーマッタを定義する。

```rust
/// Outcome of a GUI-initiated privileged driver uninstallation (ADR 0189).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuiDriverUninstallOutcome {
    Uninstalled,
    NotInstalled,
    BundleMissing { searched_paths: Vec<PathBuf> },
    Cancelled,
    Failed(String),
}

pub trait GuiDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome;

    #[cfg(not(target_family = "wasm"))]
    fn spawn_install(&mut self) -> Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>> {
        None
    }

    fn uninstall_driver(&mut self) -> GuiDriverUninstallOutcome {
        GuiDriverUninstallOutcome::Failed("driver uninstallation is not implemented".to_string())
    }

    #[cfg(not(target_family = "wasm"))]
    fn spawn_uninstall(
        &mut self,
    ) -> Option<std::sync::mpsc::Receiver<GuiDriverUninstallOutcome>> {
        None
    }
}

/// Formats a [`PreflightWarning`] as a `voxid: warning:` diagnostic line for the given [`Platform`].
#[must_use]
pub fn format_preflight_warning_for(platform: Platform, warning: &PreflightWarning) -> String;

/// Formats a [`PreflightWarning`] as a `voxid: warning:` diagnostic line for [`Platform::current()`].
#[must_use]
pub fn format_preflight_warning(warning: &PreflightWarning) -> String;

/// Formats a [`PreflightWarning`] for GUI banner display without CLI prefixes or `sudo` commands.
#[must_use]
pub fn format_preflight_warning_for_gui(platform: Platform, warning: &PreflightWarning) -> String;
```

`Platform::MacOs` に対して `format_preflight_warning_for` および `format_preflight_warning_for_gui` が生成する文言は次の表のとおりとする。
表にない `PipeWireUnavailable { reason }`（[ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md)）および `Platform::Windows` 向け文言（[ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md)）はそれぞれの ADR で具体文言を定めるが、いずれの関数も非 macOS プラットフォームでは `Voxid.driver` を含めず、すべてのプラットフォームで `"sudo "` を含めない。

| バリアント | `format_preflight_warning_for(Platform::MacOs, ...)`（CLI / 共通） | `format_preflight_warning_for_gui(Platform::MacOs, ...)`（GUI バナー） |
| --- | --- | --- |
| `DriverNotInstalled` | `"voxid: warning: Voxid.driver is not installed; use Install Driver in the Voxid app (or Settings -> Driver) to enable CoreAudio virtual devices"` | `"Voxid.driver is not installed. Click Install Driver below (or open Settings -> Driver) to enable CoreAudio virtual devices."` |
| `DriverProtocolMismatch { driver, engine }` | `"voxid: warning: Voxid.driver protocol version {driver} mismatches engine {engine}; use Update Driver in the Voxid app (or Settings -> Driver) to update"` | `"Voxid.driver protocol version {driver} does not match engine {engine}. Click Update Driver below (or open Settings -> Driver) to update."` |
| `MicrophonePermissionNotAuthorized(perm)` | 既存どおり（`voxid: warning: ...`） | `"macOS microphone permission is \`{perm.as_str()}\` (allow access in System Settings -> Privacy & Security -> Microphone)."` |
| `SystemAudioPermissionNotAuthorized(perm)` | 既存どおり（`voxid: warning: ...`） | `"macOS system audio recording permission is \`{perm.as_str()}\` (allow access in System Settings -> Privacy & Security -> Screen & System Audio Recording)."` |

### `crates/voxid/src/driver/inspect.rs`

アンインストール用 AppleScript ビルダーを追加し、`OsascriptDriverInstaller` に `uninstall_driver` と `spawn_uninstall` を実装する。

```rust
/// Builds the AppleScript `do shell script "..." with administrator privileges` expression
/// that invokes `voxid driver uninstall`.
#[must_use]
pub fn build_osascript_uninstall_script(voxid_bin: &Path) -> String;
```

### `crates/voxid/src/ui_state/loading.rs`

`ConsentAction` および `ConsentPromptState` にアンインストール確認を追加する。

```rust
pub enum ConsentAction {
    DeleteChannel { channel_id: ChannelId, name: String },
    DeleteGroup { group_id: GroupId, name: String },
    OverwritePreset { name: String },
    PrivilegedDriverInstall,
    UninstallDriver,
    RequestPermission { target: String },
}

impl ConsentPromptState {
    #[must_use]
    pub fn uninstall_driver() -> Self;
}
```

### `crates/voxid-gui/src/bridge.rs` と `crates/voxid-gui/src/app.rs`

`GuiEngineBridge` に詳細状態取得およびアンインストール操作を追加し、`SettingsTab` と `VoxidApp` を拡張する。
`VoxidApp` の `bridge == None` 時の初期値は `platform = Platform::current()`、`driver_status = DriverStatus { platform: Platform::current(), install: DriverInstallState::NotApplicable, engine_version: voxid::VERSION.to_string(), engine_protocol_version: voxid::driver::SHM_PROTOCOL_VERSION, compatibility: Compatibility::NotApplicable, microphone: MicrophonePermission::NotApplicable, system_audio: SystemAudioPermission::NotApplicable, pipewire: None }`、`driver_uninstall_op_id = None`、および `driver_uninstall_rx = None` とし、`bridge` が存在する場合は `bridge.driver_status()` と `driver_status.platform` で初期化する。

```rust
// crates/voxid-gui/src/bridge.rs
impl GuiEngineBridge {
    #[must_use]
    pub fn platform(&self) -> Platform;
    #[must_use]
    pub fn driver_status(&self) -> DriverStatus;
    pub fn uninstall_driver(&mut self) -> GuiDriverUninstallOutcome;
    #[cfg(not(target_family = "wasm"))]
    pub fn spawn_uninstall_driver(
        &mut self,
    ) -> Option<std::sync::mpsc::Receiver<GuiDriverUninstallOutcome>>;
}

// crates/voxid-gui/src/app.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Recording,
    Assets,
    Obs,
    Driver,
}

pub struct VoxidApp {
    // ... existing fields ...
    pub platform: Platform,
    pub driver_status: DriverStatus,
    pub driver_uninstall_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    pub driver_uninstall_rx: Option<std::sync::mpsc::Receiver<GuiDriverUninstallOutcome>>,
}

impl VoxidApp {
    #[must_use]
    pub fn is_driver_uninstall_in_progress(&self) -> bool;
    #[must_use]
    pub fn is_driver_operation_in_progress(&self) -> bool;
    pub(crate) fn poll_driver_uninstall(&mut self) -> bool;
    pub fn request_uninstall_driver_consent(&mut self);
    pub fn handle_uninstall_driver(&mut self);
}
```

## CLI の呼び出しとヘルプ

既存の `voxid driver` サブコマンド群（`status`、`install`、`uninstall`）の構文、オプション、終了コード、および `--help` 文面は変更しない。

`scripts/macos/build-driver-bundle.sh` には `[--target <TRIPLE>]` と `[--skip-build]` を追加し、呼び出し構文と `-h` / `--help`（終了コード 0）を次のとおり更新する。
既定値は `--profile release`、`--out-dir` が `target/<target>/<profile>`（`--target` 省略時は `target/<profile>`）とし、不正な引数や `--profile` の値不正は終了コード `2`、`dylib` または `voxid_hal_plugin_factory` シンボル欠落時は終了コード `1` で終了する。

```text
scripts/macos/build-driver-bundle.sh [--out-dir <DIR>] [--profile <debug|release>] [--target <TRIPLE>] [--skip-build]
Usage: build-driver-bundle.sh [--out-dir <DIR>] [--profile <debug|release>] [--target <TRIPLE>] [--skip-build]
```

新規追加するビルドスクリプト `scripts/macos/build-app-bundle.sh` の呼び出し構文は次のとおりである。

```text
scripts/macos/build-app-bundle.sh [--out-dir <DIR>] [--profile <debug|release>] [--target <TRIPLE>] [--sign-identity <ID>] [--entitlements <PATH>] [--icon <PATH>] [--skip-build]
```

`--help` または `-h` を渡したときの出力は次のとおりとし、終了コード 0 で終了する。

```text
Usage: build-app-bundle.sh [--out-dir <DIR>] [--profile <debug|release>] [--target <TRIPLE>] [--sign-identity <ID>] [--entitlements <PATH>] [--icon <PATH>] [--skip-build]
```

`build-app-bundle.sh` の既定値と終了コードは次のとおりとする。

- 既定値: `--profile` は `release`、`--out-dir` は `--target <TRIPLE>` 指定時 `target/<TRIPLE>/<profile>`（省略時 `target/<profile>`）、`--sign-identity` は環境変数 `VOXID_CODESIGN_IDENTITY` または `-`（アドホック署名）、`--entitlements` は環境変数 `VOXID_MACOS_ENTITLEMENTS`、`--icon` は環境変数 `VOXID_MACOS_ICON`（いずれも省略可）。
- 終了コード: 成功および `-h` / `--help` は `0`、未知のオプション・引数不足・`--profile` の値不正は `2`、必要なビルド成果物（`voxid-gui`、`voxid`、`Voxid.driver`）・明示指定された `--entitlements` または `--icon` パスの欠落・`codesign` 検証失敗は `1` とする。

## 不変条件

本 ADR が保証する性質は次のとおりである。

- `I1`: `BundleSearchContext`（`from_env` と `resolve_driver_bundle_path` の双方での正規化を含む）、`resolve_voxid_cli_bin_from`、`CliDaemonRestartController`、および `spawn_default_detached_daemon` は、通常の `.app/Contents/MacOS/voxid-gui` 配置だけでなくシンボリックリンク経由または空白や特殊文字を含む任意ディレクトリに配置された場合でも、`Contents/Resources/Voxid.driver` と同階層 `Contents/MacOS/voxid` を解決し、同階層 `voxid` が存在しない場合は裸の `"voxid"` へフォールバックせず失敗を返す。
- `I2`: `build_osascript_uninstall_script` は、任意のパス文字列を含む入力に対して `shell_single_quote` と `applescript_escape` を適用した `do shell script "..." with administrator privileges` 式を生成し、改行、二重引用符、シングルクォート、および制御文字による AppleScript またはシェル構文脱出を許さない。
- `I3`: `format_preflight_warning`、`format_preflight_warning_for`、および `format_preflight_warning_for_gui` は、すべての `PreflightWarning` バリアントと `Platform` に対して `"sudo"` を含まない文字列を返し、`Platform::Windows` と `Platform::Linux` では `"Voxid.driver"` を含めず、`Platform::MacOs` の `DriverNotInstalled` と `DriverProtocolMismatch` ではアプリ内の GUI 操作案内を含める。
- `I4`: `VoxidApp` 上で `Uninstall Driver` を要求したときは直接 `GuiDriverInstaller::uninstall_driver` または `spawn_uninstall` を呼ばず、まず `ConsentAction::UninstallDriver` を持つ `ConsentPromptState` を開き、利用者が確認操作を実行したときのみアンインストールを開始する。
- `I5`: `VoxidApp` は `is_driver_operation_in_progress() == true` の間、追加の導入、更新、およびアンインストールの起動要求をすべて無視し、導入または更新とアンインストールが同時に実行されないことを保証する。
- `I6`: 非同期アンインストールにおいて `GuiDriverUninstallOutcome::Cancelled` が返った場合、`preflight_status_message` にキャンセル状態を記録し、導入状態および構成を変更しない。
- `I7`: 非同期アンインストールにおいて `GuiDriverUninstallOutcome::Uninstalled` が返った場合、進行中状態とローディング追跡を完了させ、`restart_io_driver_async` と `refresh_preflight` によりドライバ状態を `NotInstalled` へ同期する。

境界入力と期待挙動の対応を以下の表に示す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `/Applications/Voxid.app/Contents/MacOS/voxid-gui`（`Contents/MacOS/voxid` と `Contents/Resources/Voxid.driver` 同梱） | 両パスを正しく解決して `Found` と `Ok` を返す | I1 |
| `/tmp/My 'Voxid' App/Voxid.app/Contents/MacOS/voxid-gui`（同階層に `voxid` なし） | `resolve_voxid_cli_bin_from` は裸の `"voxid"` を返さず `Err` を返す | I1 |
| `voxid_bin = "/Applications/My \"Voxid\" App\n/Contents/MacOS/voxid"` | シングルクォートと制御文字がエスケープされた安全な AppleScript 文字列を返す | I2 |
| `PreflightWarning` の全バリアントと `Platform::{MacOs, Linux, Windows}` | `format_preflight_warning`、`format_preflight_warning_for`、および `format_preflight_warning_for_gui` の出力に `"sudo"` を含まず、`Windows` / `Linux` では `"Voxid.driver"` も含まない | I3 |
| `SettingsTab::Driver` 上でアンインストール要求後、確認ダイアログで Cancel | `uninstall_driver` 呼び出し回数は 0 回のまま確認ダイアログを閉じる | I4 |
| 導入処理が進行中（`is_driver_install_in_progress() == true`）でのアンインストール開始、または逆順 | 2 番目の操作は無視され、`GuiDriverInstaller::spawn_install`、`spawn_uninstall`、および同期フォールバックの合計呼び出し回数は 1 のまま保たれる | I5 |
| バックグラウンドアンインストールから `Cancelled` 受信（またはチャネル切断） | `loading_tracker` が完了し、`preflight_status_message` が更新される | I6 |
| バックグラウンドアンインストールから `Uninstalled` 受信 | `PreflightWarning::DriverNotInstalled` が再出現し、`is_driver_operation_in_progress()` が `false` になる | I7 |

## 受けいれ条件

- `A1`: `cargo test --workspace`（`voxid` および `voxid-gui` を含む）が `osascript` や `sudo` を自動起動することなくすべて成功すること（[ADR 0008](0008-native-driver-install-and-permissions.md) A7 および [ADR 0014](0014-gui-driver-install-and-permission-actions.md) A3 準拠）。
- `A2`: `crates/voxid-gui/src/` 配下の非テストコードおよび `format_preflight_warning` / `format_preflight_warning_for` / `format_preflight_warning_for_gui` の出力に `"sudo voxid driver"` や `"sudo "` 文字列が残っていないことを自動テストで検証すること。
- `A3`: macOS 環境で `scripts/macos/build-app-bundle.sh` を実行し、生成された `Voxid.app` が `Contents/MacOS/voxid-gui`、`Contents/MacOS/voxid`、`Contents/Resources/Voxid.driver`、および必要なキーを備えた `Contents/Info.plist` を含み、`codesign --verify --deep --strict Voxid.app` が終了コード 0 で通ること。
- `A4`: GitHub Actions の `release-and-nightly.yml` で `aarch64-apple-darwin` ジョブが `Voxid.app` を生成および検証し、アーカイブ成果物をアップロードすること。
- `A5`: macOS 実機にて、`Voxid.app` を `/Applications/Voxid.app` へ配置し Finder から起動した状態で、端末を一切開かずに GUI から `Voxid.driver` の初回導入、再更新（`Settings -> Driver`）、および確認モーダル経由のアンインストールが認証ダイアログのみで完了し、システムの「サウンド」一覧とプリフライト状態が正しく追従することをメンテナーが手作業で確かめること。

## テスト設計

自動テストは既存のモック分離パターンとテスト命名規則に従い、以下のケースを実装する。
[ADR 0014](0014-gui-driver-install-and-permission-actions.md) `A3` のソーススキャンテストがテストファイル内の `Command::new("osascript")` と `Command::new("sudo")` を禁止しているため、モック経由の単体テストおよび結合テストのみで構成する。

- `crates/voxid/src/driver/tests.rs`:
  - `adr0189_i1_app_bundle_paths_resolve_from_arbitrary_location_and_symlink`: スペースを含む仮の `.app/Contents/MacOS` とシンボリックリンク経由のパスで `resolve_driver_bundle_path`（`from_env()` を介さない直接構築を含む）と `resolve_voxid_cli_bin_from` の解決および欠落時 `Err` を検証する。
  - `adr0189_i2_osascript_uninstall_script_escapes_special_characters`: `build_osascript_uninstall_script` に対しスペース、シングルクォート、二重引用符、バックスラッシュ、および制御文字を含むパスを渡して安全なエスケープを検証する。
  - `adr0189_i3_a2_preflight_warnings_contain_no_sudo_and_point_to_gui`: `PreflightWarning` の全バリアントと各 `Platform` に対して `format_preflight_warning`、`format_preflight_warning_for`、および `format_preflight_warning_for_gui` が `"sudo"` を含まず、`Platform::MacOs` では GUI 案内文字列を含み、`Platform::Windows` と `Platform::Linux` では `"Voxid.driver"` を含まないことを検証する。
  - `adr0189_a2_no_sudo_guidance_in_gui_sources`: `crates/voxid-gui/src/` 配下の全 `.rs` ファイルを再帰走査し、`#[cfg(test)]` ブロックより前の非テストコード領域（`#[cfg(test)]` 以降のテストモジュールを除外した範囲）に `"sudo voxid"` および `"sudo "` が存在しないことを静的スキャンで検証する。
- `crates/voxid-gui/tests/adr0189_driver_settings_and_uninstall.rs`（新規 `#[gpui::test]` 結合テスト）:
  - `adr0189_i4_uninstall_requires_consent_prompt_and_respects_cancel`: `SettingsTab::Driver` から `request_uninstall_driver_consent` を呼び、`ConsentAction::UninstallDriver` モーダルが開き、キャンセル時は `uninstall_driver` が呼ばれないことを検証する。
  - `adr0189_i5_install_and_uninstall_are_mutually_exclusive`: 非同期導入中に `handle_uninstall_driver` を呼んでも無視され、逆に非同期アンインストール中に `handle_install_or_update_driver` を呼んでも無視されることを検証する。
  - `adr0189_i6_async_uninstall_cancel_and_disconnect_preserve_state`: 非同期アンインストールで `Cancelled` およびチャネル切断を受けた際に `loading_tracker` が完了し、`preflight_status_message` のみ更新されて導入状態が維持されることを検証する。
  - `adr0189_i7_async_uninstall_success_updates_status_and_preflight`: 確認モーダル確定から `GuiDriverUninstallOutcome::Uninstalled` 受信後に `PreflightWarning::DriverNotInstalled` が復活し、`SettingsTab::Driver` の表示状態が `NotInstalled` へ切り替わることを検証する。
- `A3` のビルドスクリプト検証は macOS 環境（ローカルおよび `release-and-nightly.yml` の `macos-latest` ランナー）で実行する。
- `A5` の実機検証手順は次のとおりとする。
  1. `scripts/macos/build-app-bundle.sh` で生成した `Voxid.app` を `/Applications/` へコピーし、Finder からダブルクリックで起動する。
  2. 左サイドバーの `Preflight Warnings` に `sudo` コマンド案内が出ないことを確認し、`Install Driver` ボタンと認証ダイアログだけで `Voxid.driver` を導入する。
  3. `Settings -> Driver` タブを開き、導入済みバージョン表示、再インストール／更新、および確認モーダル経由の `Uninstall Driver` が端末操作なしで完了することを確かめる。

## トレードオフ

- **`.app` 内への `voxid` CLI 同梱 vs GUI プロセス内での特権ロジック自己実行**:
  GUI バイナリ自身が特権用隠しサブコマンドを持って `osascript` から自分自身を呼び出す案も考えられるが、起動時引数分岐の複雑化と UI フレームワーク依存を特権プロセスへ持ち込む欠点がある。
  一方、`Contents/MacOS/voxid` を同梱する方式は、既に `CliDaemonRestartController` と `spawn_default_detached_daemon` が同階層の `voxid` を探す既存設計（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)、[ADR 0174](0174-tray-daemon-status-and-restart.md)）と完全に噛み合い、特権実行範囲も最小の CLI バイナリに閉じ込められるため、本案を採用する。
- **既存 `ConsentPromptState` の再利用 vs 専用アンインストール確認モーダル新設**:
  専用の確認状態構造体を追加する方法は柔軟性があるが、オーバーレイ状態を増やすと [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) が整理しようとしている排他管理の複雑さを増やす。
  既存の `ConsentAction` と `ConsentPromptState` を再利用する方式は既存モーダル描画とテスト基盤をそのまま共有できるため、本案を採用する。
- **`format_preflight_warning` 自体の改訂と GUI 専用関数併設 vs GUI 側での文字列置換**:
  GUI 側だけで `"sudo ..."` を置換する方式は脆弱で抜け漏れが起きやすい。
  ライブラリ側の `format_preflight_warning` 自体から `sudo` を排除し、さらに GUI 向けに接頭辞なしの `format_preflight_warning_for_gui` を分けることで、CLI と GUI の双方で誤った端末案内が露出しない構成を採用する。

## 参考文献

- [ADR 0008: ネイティブ仮想音声コンポーネントの導入、更新、削除とマイクの権限](0008-native-driver-install-and-permissions.md)
- [ADR 0009: GUI、オーディオエンジン、BS.1770-4 計測、およびネイティブドライバ接続の統合](0009-gui-engine-and-metering-integration.md)
- [ADR 0013: 物理入出力デバイス、アプリケーション音声、およびシステム音声の列挙と取り込み](0013-physical-device-app-and-system-audio-capture.md)
- [ADR 0014: GUI からのワンクリックドライバ導入と macOS TCC 権限アクション](0014-gui-driver-install-and-permission-actions.md)
- [ADR 0062: ドライバ導入処理のバックグラウンドスレッド化による非ブロッキング UI 維持](0062-async-driver-install-nonblocking-ui.md)
- [ADR 0106: 仮想入出力デバイスの macOS CoreAudio HAL ドライバおよび共有メモリ同期の統合](0106-sync-virtual-devices-to-macos-hal-driver.md)
- [ADR 0113: ドライバ更新後の音声ドライバ再起動と macOS CoreAudio HAL 仮想入出力認識の修正](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md)
- [ADR 0157: macOS ドライバ導入、LocalBridgeServer、および CoreAudio 境界検証のセキュリティ強化](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0174: メニューバーとシステムトレイへの常駐デーモン状態表示と再起動操作の追加](0174-tray-daemon-status-and-restart.md)
- [ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- [ADR 0190: Linux PipeWire ネイティブ動的仮想ノード生成とリアルタイム音声ブリッジ](0190-linux-pipewire-native-dynamic-virtual-nodes.md)
- [ADR 0191: Windows 仮想オーディオドライバおよびターミナル非表示インストーラの設計](0191-windows-virtual-audio-driver-and-terminal-free-installer.md)
