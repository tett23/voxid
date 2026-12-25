# ADR 0202: クロスプラットフォームの統合インストーラーおよびアンインストーラー設計

Status: superseded-pending {"changes":[{"part":"macOS パッケージング（.pkg AppleDouble 除外、署名保持、diskutil DMG 移行）","by":["docs/adr/0217-macos-installer-appledouble-exclusion-and-diskutil-dmg.md"],"kind":"supplement"},{"part":"実装すること / 2. と 3-1.（更新のたびに Voxid.driver を差し替えて coreaudiod に再読込させる手順）","by":["docs/adr/0248-skip-reinstalling-identical-hal-driver.md"],"kind":"replace"},{"part":"パッケージが登録し消すサービス","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 で、プレーヤーのサービスも扱う。"}],"depends":["docs/adr/0008-native-driver-install-and-permissions.md","docs/adr/0014-gui-driver-install-and-permission-actions.md","docs/adr/0113-fix-hal-driver-update-reload-and-coreaudio-properties.md","docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0182-daemon-diagnostics-log-output.md","docs/adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md","docs/adr/0190-linux-pipewire-native-dynamic-virtual-nodes.md","docs/adr/0191-windows-virtual-audio-driver-and-terminal-free-installer.md","docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md"]}

## 文脈

Voxid は、OS ごとの仮想オーディオ機構と非特権ユーザーレベル常駐デーモンの設計を個別の ADR として整備してきた。
具体的には、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) が非特権ユーザーレベル常駐デーモンを、[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) が macOS の `Voxid.app` 組み立てと GUI ドライバ削除を、[ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md) が Linux PipeWire ネイティブ動的ノードを、そして [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) が Windows 仮想ドライバおよびターミナル非表示要件をそれぞれ定めている。

しかし、エンドユーザーが配布物を取得してからアプリ、仮想オーディオ基盤、および常駐デーモンを一括で導入、自己診断、アップグレード、および完全削除する統合ライフサイクルはまだ定義されていない。
現在の構成では、macOS で `Voxid.app` を `/Applications/` に置いただけでは CoreAudio に仮想デバイスが認識されず、配布用の署名済みおよび公証済み `.pkg` や `.dmg` も存在しない。
さらに、Windows の統合 `VoxidSetup.msi` におけるアプリ本体とドライバと自動起動と Add/Remove Programs（ARP）登録の一体化、Linux の `.deb` / `.rpm` / `.tar.gz` 配布、導入後の自己診断と失敗時ロールバック、ならびにユーザーデータの選択的保持を伴う統合アンインストールと残骸ゼロ検証が欠けている。

加えて、現在の `voxid` および `voxid-gui` は `--config` と `VOXID_CONFIG` 未指定時に相対パス `"config.toml"` へフォールバックするため、バンドルやシステムディレクトリから起動した環境では書き込み失敗や設定ファイル散乱を招く。
そこで本 ADR では、先行する [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)、[ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md)、および [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) の決定を引き継ぎつつ、OS ごとの仮想 I/O 認識前提を明示した上で、配布から導入、更新、診断、および完全削除までの統合仕様を定める。

## 調査した事項

`.worktrees/adr-proposals`（ベース `f4c20a38`）上の提案 ADR 群と、`main`（コミット `215ded9d`）のコード、ビルドスクリプト、CI ワークフロー、および仕様書を照合し、以下の事実を確認した。
なお、`.worktrees/adr-proposals` は `f4c20a38` をベースにしており、`crates/voxid-gui/src/app/views/settings.rs`、`crates/voxid-gui/src/ui/overlay.rs`、`crates/voxid-gui/src/app/views/modals.rs`、および `crates/voxid-gui/src/app/channels.rs` 等の一部モジュール分割と行番号は `main`（`215ded9d`）にのみ存在するため、本 ADR のソースコードおよび `docs/specifications.md` への相対リンクと行番号はすべて `main`（`215ded9d`）を基準として参照している。
一方、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 等の未マージ提案 ADR は `.worktrees/adr-proposals` 上の提案内容を参照している。

### 1. OS ごとの仮想 I/O 認識条件と現行ギャップ

OS ごとに仮想入出力デバイスがシステムのサウンド設定や OBS Studio 等の外部アプリケーションから認識されるための必須条件は、現行コードと先行 ADR により次のとおり定まっている。

- **macOS（CoreAudio HAL プラグイン方式）**:
  [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L16-L31) と [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L1213-L1325) が示すとおり、`/Library/Audio/Plug-Ins/HAL/Voxid.driver` に `Voxid.driver` を `root:wheel` 所有（ディレクトリと `Contents/MacOS/Voxid` は `0755`、その他は `0644`）で配置し、`/usr/bin/killall coreaudiod` で `coreaudiod` に再読込させ、かつエンジン側が POSIX `/voxid-shm-v1`（`SHM_PROTOCOL_VERSION = 3`）またはファイルバック共有メモリ `/Library/Preferences/Audio/Data/voxid-shm-v1`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L38)）へ仮想デバイスを登録して初めて認識される。
  したがって、`Voxid.app` を `/Applications/` へ配置しただけでは CoreAudio に仮想デバイスは現れない。
  また、配布環境で Gatekeeper やシステム検証を通すには Developer ID 署名と Apple 公証（`xcrun notarytool`）が要る。
- **Windows（署名済みカーネルドライバ方式）**:
  [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) が定めたとおり、カーネルオーディオドライバ（`VoxidAudio.sys`、`VoxidAudio.inf`、`VoxidAudio.cat`）を Driver Store へ登録し、ユーザーが `Local\voxid-shm-v1` 共有メモリハンドルを `IOCTL_VOXID_ATTACH_SHM`（[crates/voxid/src/backend/windows.rs](../../crates/voxid/src/backend/windows.rs#L34-L39)）と `IOCTL_VOXID_SYNC_DEVICE` で同期して初めて WASAPI へ露出する。
  単に `voxid-gui.exe` と `voxid.exe` を配置しただけでは仮想デバイスは露出せず、テスト署名モードなしで読み込むには EV コード署名および Partner Center Attestation（または WHQL）署名が必須である。
- **Linux（PipeWire ユーザー空間動的ノード方式）**:
  [ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md) および [crates/voxid-cli/src/driver_cmd.rs](../../crates/voxid-cli/src/driver_cmd.rs#L159-L164) が示すとおり、カーネルドライバや HAL プラグインは不要であり、`$XDG_RUNTIME_DIR/pipewire-0` で稼働するユーザー空間の PipeWire セッションに対し、`native-pipewire` フィーチャーを有効化してビルドしたバイナリが非特権で `Audio/Sink` と `Audio/Source` ノードを生成したときに認識される。
  PipeWire セッションが不在または到達不能のときはアプリ内縮退動作となり、`PreflightWarning::PipeWireUnavailable` を通知する。

### 2. 既存のパッケージング、CLI、および GUI ドライバ管理の実装状況

パッケージングスクリプトと CI ワークフローは、バンドル生成とバイナリビルドまでが実装されている。

- [scripts/macos/build-driver-bundle.sh](../../scripts/macos/build-driver-bundle.sh#L1-L157) は `Voxid.driver` を組み立てて `codesign --force --deep --sign -` でアドホック署名し、`VoxidShmProtocolVersion = 3` を埋め込む。
- [scripts/macos/build-app-bundle.sh](../../scripts/macos/build-app-bundle.sh#L1-L286) は `voxid-gui`（`native-window,system-tray`）、`voxid`、および `Contents/Resources/Voxid.driver` を含む `Voxid.app`（`CFBundleIdentifier` は `com.github.tett23.voxid`）を組み立て、`--sign-identity` 指定時は `--options runtime --timestamp` で内側から外側へ署名する。
  ただし、`.pkg`（`pkgbuild` / `productbuild`）、`.dmg`、および `xcrun notarytool` 公証スクリプトは存在しない。
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml#L1-L286) は `ubuntu-latest` と `windows-latest` のジョブを持ち、`macos-latest` ジョブを持たない。
- [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml#L78-L89) は `aarch64-apple-darwin` 向け `Voxid-macos-aarch64.zip` のアップロード、Linux 向け `native-pipewire` ビルド、および Windows 向け `cargo build` を行うが、`.pkg`、`.dmg`、`VoxidSetup.msi`、`.deb`、`.rpm`、および `.tar.gz` 配布パッケージを生成していない。

CLI と GUI のドライバおよびデーモン管理は、単体操作の実装が整っている一方、アプリ全体の統合導線と統合コマンドを持たない。

- [crates/voxid-cli/src/driver_cmd.rs](../../crates/voxid-cli/src/driver_cmd.rs#L34-L96) は `voxid driver status|install|uninstall` と旧 `voxid service` を実装し、[crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs#L32-L83) と [crates/voxid/src/daemon.rs](../../crates/voxid/src/daemon.rs#L10-L439) は `voxid daemon install|uninstall|start|stop|restart|status|logs`（`~/Library/LaunchAgents/com.voxid.engine.plist`、`$XDG_CONFIG_HOME/systemd/user/voxid-engine.service`、タスク `VoxidEngine` および `HKCU\...\Run` フォールバック）を実装している。
  ただし、自己診断コマンドやアプリ全体の統合アンインストールコマンドは存在しない。
- [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L259-L663) は Windows 向けに `VoxidSetup.msi` と `voxid-driver-helper.exe` を探索する `resolve_windows_installer_path` および `ShellExecuteExW("runas")` 経由の `Win32ShellExecuteLauncher` を備えるが、`VoxidSetup.msi` を構築する WiX 定義はまだ存在しない。
  さらに、[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L395-L433) の `build_windows_elevation_request` および [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md)（107 行目）は `ElevationAction::Uninstall` に対して `msiexec /x "<escaped_path>" /passive /norestart` を生成しているため、現行設計のまま統合 MSI でドライバ単体削除ボタンを押すとアプリ本体まで削除されてしまう矛盾がある。
- [crates/voxid-gui/src/app/views/settings.rs](../../crates/voxid-gui/src/app/views/settings.rs#L6-L12) の `SettingsTab` は `Recording`, `Assets`, `Obs`, `Driver` の 4 タブで構成され、[crates/voxid-gui/src/app/views/settings.rs](../../crates/voxid-gui/src/app/views/settings.rs#L1470-L1684) が `Compatibility` に応じたドライバ単体のインストール、更新、および削除 UI を描画している。
  また、[crates/voxid/src/ui_state/loading.rs](../../crates/voxid/src/ui_state/loading.rs#L21-L98)、[crates/voxid-gui/src/ui/overlay.rs](../../crates/voxid-gui/src/ui/overlay.rs#L214-L300) の `ConfirmDialogFrame`、および [crates/voxid-gui/src/app/views/modals.rs](../../crates/voxid-gui/src/app/views/modals.rs#L632-L664) が `ConsentAction::UninstallDriver` の確認モーダルを提供しており、[docs/specifications.md](../../docs/specifications.md#L542)（[crates/voxid-gui/src/app/channels.rs](../../crates/voxid-gui/src/app/channels.rs#L225-L263)、[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L801-L810)）が `Settings` 背面描画および `OverlayState::Settings` 復帰を定めている。
  なお、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)（提案中）は `Settings` 内に `Advanced` タブ（`SettingsTab::Advanced`）を新設し、UI 変更 ADR に対して 3 項目の増築防止チェックを必須としている。

### 3. ユーザー設定、ランタイム状態、および保存データの配置現状

設定ファイル、プロファイル、一時ファイル、ログ、および録音データの現行パス解決はモジュールごとに次のように実装されている。

- **設定ファイルと派生データディレクトリ**:
  [crates/voxid-gui/src/bridge/config_store.rs](../../crates/voxid-gui/src/bridge/config_store.rs#L11-L21) の `resolve_config_path` と [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L32-L451) は、`--config` と `VOXID_CONFIG` のどちらも指定されない場合に相対パス `"config.toml"` を返す。
  また、[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L4-L5) と [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L748-L765) は `base_dir(config_path)`（`config.toml` の親ディレクトリ）の直下に `snapshots/<id>.toml` と `profiles/<id>.toml` を配置し、[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1438-L1469) は `AudioAssetDirsConfig` のフィールド `bgm`（既定値 `["assets/bgm"]`）、`sfx`（既定値 `["assets/sfx"]`）、および `recorded`（既定値 `["recordings"]`）を定義している。
- **録音出力ディレクトリ**:
  [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L791-L857) の `default_recording_dir` は、未設定時に各 OS のユーザーの `Downloads`（Linux では `XDG_DOWNLOAD_DIR` 優先、環境変数欠落時のみ相対 `"recordings"`）を返し、`recording.output_dir` 指定時のみ指定先（相対時は `base_dir` 基準）を使う。
  したがって、既定の録音先はアプリ専用フォルダではなくユーザー共用の `Downloads` フォルダである。
- **ランタイムソケット、ロック、共有メモリ、およびログ**:
  [crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs#L11-L63) は `default_runtime_dir()`（`VOXID_RUNTIME_DIR`、Linux の `$XDG_RUNTIME_DIR/voxid`、または `$TMPDIR/voxid-<euid>`）配下に `engine.lock` と `engine.sock` を配置する。
  共有メモリは macOS HAL 用の `/voxid-shm-v1`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L35)）およびファイルバック `/Library/Preferences/Audio/Data/voxid-shm-v1`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L38)）、Windows 用の `Local\voxid-shm-v1`（[crates/voxid/src/backend/windows.rs](../../crates/voxid/src/backend/windows.rs#L31)）、ならびにテレメトリ用の `/voxid-telemetry-<uid>-v1`（[crates/voxid/src/engine/telemetry_shm.rs](../../crates/voxid/src/engine/telemetry_shm.rs#L43-L45)）である。
  ログは [crates/voxid/src/diagnostics.rs](../../crates/voxid/src/diagnostics.rs#L254-L296) が macOS で `~/Library/Logs/voxid`、Linux で `$XDG_STATE_HOME/voxid`（または `~/.local/state/voxid`）、Windows で `%LOCALAPPDATA%\voxid\logs` と定めている。

### 4. 既定の境界と未確認事項

先行 ADR と実環境の制約から、以下を未確認事項および分離ゲートとして扱う。

- Apple Developer ID Application / Installer 証明書による本署名、Apple 公証（`xcrun notarytool`）通過、および Gatekeeper 有効 macOS 実機での `.pkg` と `.dmg` 導入およびアンインストール検証は証明書環境が未構成のため未確認である。
- Windows の EV コード署名、Partner Center Attestation / WHQL 署名済みドライバ同梱 MSI、および Secure Boot + SmartScreen 有効な Windows 10/11 実機での導入と ARP アンインストール検証は未確認である。
- Linux デスクトップ実機（Ubuntu / Fedora 上の `wireplumber`、`pipewire-pulse`、およびデスクトップ環境）での `.deb` / `.rpm` パッケージ導入、トレイ表示、および削除確認は未確認である。

## 実装すること

### 1. OS ごとの仮想 I/O 認識前提とプラットフォーム固有 ADR との責務境界

本 ADR は各 OS の内部ドライバ実装を変更せず、配布パッケージと統合ライフサイクルが満たすべき責務境界を次の表のとおり統合する。

| OS | 仮想 I/O 認識の必須条件 | 先行 ADR の責務（維持、変更なし） | 本 ADR の責務（統合配布、導入、および削除） |
| --- | --- | --- | --- |
| macOS | `/Library/Audio/Plug-Ins/HAL/Voxid.driver` 配置 + `coreaudiod` 再読込 + `/voxid-shm-v1` 接続（配布時は Developer ID 署名と公証） | `Voxid.app` 構成、`build-app-bundle.sh`、`OsascriptDriverInstaller`、`SettingsTab::Driver`（[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)） | `.pkg` 統合インストーラ、`.dmg` + 初回ウィザード、署名と公証フック、`.app` 含む統合アンインストールと残骸ゼロ検証 |
| Windows | 署名済みカーネルドライバの Driver Store 登録 + `Local\voxid-shm-v1` と IOCTL 同期（配布時は EV + Attestation/WHQL 署名） | `VoxidAudio.sys/.inf/.cat` の IOCTL 契約、`windows_subsystem = "windows"`、`WindowsDriverInstaller`（[ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md)、ただしドライバ単体削除の `/x` 指定は本 ADR で `REMOVE=DriverFeature` へ置換） | `VoxidSetup.msi`（WiX v4/v5）の `AppFeature` + `DriverFeature` + ARP + タスク管理統合、サイレント/パッシブ導入、データ保持付き削除 |
| Linux | ユーザー空間 `pipewire` セッション稼働 + `native-pipewire` 有効バイナリによる `pw_stream` 動的ノード生成 | `PipeWireBackend`、`Audio/Sink` と `Audio/Source`、`PipeWireUnavailable` 警告（[ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md)） | `.deb` / `.rpm` / `.tar.gz` パッケージ、`.desktop`、アイコン、`systemd --user` ユニット連携、PipeWire 不在案内、Flatpak 評価 |

macOS において、`Voxid.app` のみを `/Applications/Voxid.app` へコピーしても CoreAudio 仮想入出力は有効にならない。
同様に、Windows でも `voxid-gui.exe` のみを配置するだけでは仮想デバイスは認識されない。
そのため、各 OS の一次配布物はアプリ本体と仮想 I/O 有効化前提（macOS `.pkg` での `Voxid.driver` 配置と `coreaudiod` 再読込、Windows `.msi` での署名済みドライバ登録、Linux パッケージでの `native-pipewire` バイナリと PipeWire 依存宣言）を一体として提供する。

### 2. 統合設定ディレクトリ解決とアップグレード時のデータ保護

`.app` やシステム領域にインストールされた GUI、CLI、および常駐デーモンが同一の設定ファイルを確実に読み書きできるよう、ユーザー設定ディレクトリの解決規則を統一する。
`resolve_config_path`（[crates/voxid-gui/src/bridge/config_store.rs](../../crates/voxid-gui/src/bridge/config_store.rs#L11-L21) と [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L448-L451) 双方から呼ぶ `voxid::fs::resolve_default_config_path` を新設）の解決優先順は次のとおりとする。

1. CLI `--config <PATH>`（最優先）
2. 環境変数 `VOXID_CONFIG`（非空時）
3. カレントディレクトリの `./config.toml` が既に存在する場合のみ `./config.toml`（開発環境および既存テスト互換のため維持）
4. OS ごとのユーザー設定ディレクトリ配下の `config.toml`（macOS: `~/Library/Application Support/voxid/config.toml`、Linux: `$XDG_CONFIG_HOME/voxid/config.toml` または `~/.config/voxid/config.toml`、Windows: `%APPDATA%\voxid\config.toml`）

この解決規則により、Finder から起動された `/Applications/Voxid.app` でも、スタートメニューやデスクトップランチャーから起動された場合でも、`config.toml`、`profiles/`、`snapshots/`、およびアプリ管理下の `assets/`（`assets/bgm/`, `assets/sfx/`）がすべて書き込み可能なユーザー専用設定ディレクトリに集約される。
さらに、アップグレード時には OS パッケージのファイル置換領域（`/Applications/Voxid.app`、`Program Files\Voxid\`、`/usr/bin/`）とユーザーデータ領域（ユーザー設定ディレクトリと録音出力先）を完全に分離し、既存の `config.toml`、`profiles/`、`snapshots/`、`assets/`、`onboarding-state.toml`、および録音データを一切上書きおよび削除しない。

アップグレード手順は次の 5 段階で実行する。

1. **稼働状態および録音と送出の確認**:
   `IpcRequest::Hello` と `IpcRequest::Status` で常駐デーモンの稼働状態と録音中（`recording_active`）または音声入出力稼働状態を確認し、GUI アップグレード導線や対話インストーラで録音中を検知した場合は停止確認を行ってから録音フラッシュを完了させる。
2. **デーモンの安全停止**:
   `IpcRequest::Shutdown` を送信してソケットと `engine.lock` の解放を待ち、OS サービスマネージャ管理下であれば一時停止（macOS `launchctl bootout`、Linux `systemctl --user stop`、Windows `schtasks /End`）を行う。
3. **バイナリとドライバの原子的置換**:
   アプリ本体を新バージョンへ置換し、ドライバが必要な OS では `Voxid.driver` の原子的差し替えと `coreaudiod` 再読込（macOS）または MSI `MajorUpgrade` によるドライバ更新（Windows）を実行する。
4. **バージョンとプロトコル整合確認**:
   導入後の自己診断（第 4 節）により `engine_version`、`SHM_PROTOCOL_VERSION`（`3`）、および `IPC_PROTOCOL_VERSION`（`1`）の一致を確認する。
5. **常駐デーモン再起動**:
   既存のユーザーレベル常駐設定が有効な場合、更新後のバイナリでサービス定義を必要に応じて再同期してデーモンを再起動する。

### 3. 統合インストーラー仕様（OS 別）

#### 3-1. macOS 統合インストーラー（`.pkg` 優先および `.dmg` + 初回ウィザード）

macOS の標準配布形式は署名済みおよび公証済みの統合インストーラパッケージ `Voxid-macos-<arch>.pkg`（`scripts/macos/build-macos-pkg.sh` で生成）とし、ドラッグ導入を好む利用者向けの補助配布として `Voxid-macos-<arch>.dmg`（`scripts/macos/build-macos-dmg.sh` で生成）を提供する。

**ビルド時のコンポーネント構成、署名、および公証手順**（`scripts/macos/build-macos-pkg.sh` および `scripts/macos/build-macos-dmg.sh`）は次のとおりとする。

- **`.pkg` コンポーネントおよび製品 ID**:
  `pkgbuild` と `productbuild`（`Distribution.xml`）で組み立て、製品配布パッケージ ID は `com.github.tett23.voxid.pkg` とする。
  構成要素は、必須コンポーネント `VoxidApp`（パッケージ ID `com.github.tett23.voxid.pkg.app`、バンドル ID `com.github.tett23.voxid` を `/Applications/Voxid.app` へ配置）、選択可能（既定 ON）コンポーネント `VoxidHalDriver`（パッケージ ID `com.github.tett23.voxid.pkg.driver`、HAL ドライババンドル ID `com.github.tett23.voxid.driver`）、および任意のユーザーレベル `LaunchAgent` 登録オプション（パッケージ ID `com.github.tett23.voxid.pkg.daemon`）の 3 つとする。
- **署名と公証手順（ビルド時のみ）**:
  `scripts/macos/build-app-bundle.sh` により `Developer ID Application` で `Voxid.app` を内側から外側へ署名（CI やローカル無署名検証時はアドホック署名 `--sign -`）し、`productbuild` で生成した `.pkg` を `Developer ID Installer`（`--sign` 指定時）で署名する。
  リリース配布時は `xcrun notarytool submit --wait` と `xcrun stapler staple` によりオフライン検証可能な公証済み `.pkg`（および `.dmg`）を生成する。

**インストーラ実行時の `.pkg` `postinstall` スクリプト**は端末画面を一切表示せず、以下の処理を一貫して行う（ビルド時の署名と公証処理は含まない）。

1. `Voxid.app` が `/Applications/Voxid.app` へ展開された後、`CONSOLE_USER=$(stat -f %Su /dev/console)` 単独で対話コンソールユーザーを特定する（`root` 実行となる `postinstall` では `$USER` を使わず、`CONSOLE_USER` が空、`root`、または `loginwindow` でないことを確認して `CONSOLE_UID=$(id -u "$CONSOLE_USER")` を得る）。
2. 既に稼働中の `voxid` デーモンがある場合は、`launchctl asuser "$CONSOLE_UID"` 経由で対話ユーザーのドメインから停止させる（決して `root` のホームを参照しない）。
3. `VoxidHalDriver`（`com.github.tett23.voxid.pkg.driver`）が選択されている場合は、`/Applications/Voxid.app/Contents/MacOS/voxid driver install --bundle /Applications/Voxid.app/Contents/Resources/Voxid.driver`（[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) と [ADR 0113](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md) の原子的配置と `coreaudiod` 再読込）を実行する。
4. 常駐オプション（`com.github.tett23.voxid.pkg.daemon`）が選択された場合は、`launchctl asuser "$CONSOLE_UID"` 経由で非特権ユーザー権限のまま `voxid daemon install` を実行し、`root` 所有の `LaunchAgent` を作らない。

一方、`.dmg` から `/Applications/Voxid.app` へコピーされた場合は、前述の前提のとおり配置直後の時点では `Voxid.driver` が未導入である。
そのため、`voxid-gui` は初回起動時（`virtual_io_ready == false` かつ `<config_dir>/onboarding-state.toml` に完了またはスキップが未記録のとき）にアプリ内初回導入ウィザード（`OnboardingWizard`）を表示し、[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) の `OsascriptDriverInstaller` によるドライバ一括導入、任意のログイン時自動起動（`LaunchAgent` 登録）選択、および導入後の自己診断を端末操作と `sudo` 案内なしで完結させる。

#### 3-2. Windows 統合インストーラー（WiX MSI、ターミナル非表示）

Windows の統合配布形式は WiX Toolset v4/v5 で構築する署名済み `VoxidSetup.msi`（定義配置 `packaging/windows/VoxidSetup.wxs` および生成スクリプト `scripts/windows/build-msi.ps1`）とし、実行中のコンソールウィンドウ露出を完全に排除する。
これは [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) で定めた `VoxidSetup.msi` 契約を引き継ぎ、さらにフィーチャー分割によってドライバ単体削除とアプリ統合削除の矛盾を解消する。

`VoxidSetup.msi` は次の構成要素を単一トランザクションおよび `MajorUpgrade` 規約で管理する。

1. **アプリ本体配置（`AppFeature`、必須）**:
   `%ProgramFiles%\Voxid\` に `voxid-gui.exe`（`#![windows_subsystem = "windows"]`）、`voxid.exe`、および関連メタデータを配置し、スタートメニューショートカットを登録する。
2. **仮想オーディオドライバ登録（`DriverFeature`、独立フィーチャー）**:
   `VoxidAudio.sys`、`VoxidAudio.inf`、および `VoxidAudio.cat` を `DriverFeature` として同梱し、コンソールコマンド（`pnputil.exe` 等）を起動しないネイティブ DLL カスタムアクション（[ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) に従う `newdev.dll` / `setupapi.dll` の `SetupCopyOEMInfW`、`DiInstallDriverW`、および `DiUninstallDriverW` 直接呼び出し）で Driver Store へ登録および削除する。
   カーネルドライバが Phase 2 未完成の間は `DriverFeature` を安全にゲート分割し、Phase 2 完了時点で標準有効化する。
   あわせて、GUI の `SettingsTab::Driver`（`ConsentAction::UninstallDriver` / `WindowsDriverInstaller::uninstall_driver`）からのドライバ単体削除は `msiexec /i "<escaped_path>" REMOVE=DriverFeature /passive /norestart`（または `voxid-driver-helper.exe --uninstall`）を実行して `AppFeature` を残し、一方 `SettingsTab::Advanced` からの統合アンインストール（`ConsentAction::UninstallApplication`）や ARP 削除では `msiexec /x "<escaped_path>" /passive /norestart`（または ProductCode による `/x`）で製品全体を削除する（[ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) の `/x` 記述を本 ADR で上書き予定、第 7 節参照）。
3. **非昇格ユーザーレベル自動起動**:
   MSI 本体（`SYSTEM` 権限）から直接グローバルサービス（`SYSTEM` サービス）は登録せず、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) に従って非昇格ユーザーセッション側（GUI 初回起動または対話カスタムアクションの非偽装ユーザー文脈）で `VoxidEngine` タスクスケジューラ（失敗時 `HKCU\...\Run` フォールバック）を登録する。
   `voxid-gui.exe` からの子プロセス起動には `CREATE_NO_WINDOW`（`0x0800_0000`）を適用する。
4. **ARP 登録とアップグレード**:
   Windows の「設定 > アプリ > インストールされているアプリ」（Add/Remove Programs）へ製品名、バージョン、発行元、アイコン、および製品削除経路（`MsiExec.exe /X` / WiX UI でのユーザーデータ保持選択）を登録し、`MajorUpgrade` で旧版からの安全な上書き更新を行う。
5. **署名要件**:
   `voxid-gui.exe`、`voxid.exe`、カスタムアクション DLL、および `VoxidSetup.msi` に Authenticode 署名を付与し、`VoxidAudio.sys/.cat` には EV コード署名と Microsoft Partner Center Attestation（または WHQL）署名を付与する。

#### 3-3. Linux パッケージ仕様（`.deb` / `.rpm` / `.tar.gz`）と Flatpak 制約評価

Linux 向け配布パッケージは、すべて `--features native-window,system-tray,native-pipewire` を有効化してビルドした `voxid` と `voxid-gui` を収録する。
配布形式は次の 3 種とし、パッケージスクリプトは root による `systemctl --user` 実行を試みない（パッケージインストール時の `postinst` でユーザーのホームディレクトリやセッション D-Bus に触れない）。

| 配布形式 | 配置先と依存宣言 | `systemd --user` 連携とデスクトップ統合 |
| --- | --- | --- |
| `.deb`（Ubuntu / Debian、`scripts/linux/build-deb.sh`） | `/usr/bin/voxid`, `/usr/bin/voxid-gui`, `/usr/share/applications/com.github.tett23.voxid.desktop`, `/usr/share/icons/hicolor/...`（`Depends: libc6, libpipewire-0.3-0` および `Recommends: pipewire, wireplumber, pipewire-pulse` を確定宣言） | テンプレートを `/usr/lib/systemd/user/voxid-engine.service`（ユーザー有効化時は `voxid daemon install` による `$XDG_CONFIG_HOME/systemd/user/voxid-engine.service`）として提供し、GUI 初回ウィザードまたは `Settings -> Advanced` から非特権で有効化 |
| `.rpm`（Fedora / RHEL 系、`scripts/linux/build-rpm.sh`） | `/usr/bin/voxid`, `/usr/bin/voxid-gui`, `.desktop`, アイコン（`Requires: pipewire-libs` および `Recommends: pipewire, wireplumber, pipewire-pulse` を宣言） | `.deb` と同じく非特権ユーザーセッション側で `voxid daemon install` 連携を提供 |
| ポータブル `.tar.gz`（`scripts/linux/build-tarball.sh`） | `bin/voxid`, `bin/voxid-gui`, `share/applications/*.desktop`, 同梱 `install-user.sh` / `uninstall-user.sh`（`~/.local/bin` と `~/.local/share/applications` へ非特権導入）＋ SHA-256 チェックサムと署名 | `install-user.sh` が非特権でバイナリと `.desktop` の配置を行い、任意で `voxid daemon install` を実行（root 実行時は拒否または `--system` のみ明示分離） |

Linux で PipeWire デーモンが停止している、または PulseAudio や ALSA のみの環境で起動された場合、パッケージ導入自体は失敗させず、GUI の初回ウィザードおよび [ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md) のプリフライトバナー（`PreflightWarning::PipeWireUnavailable`）で「PipeWire ユーザーセッションを開始して Refresh を押してください」と非 `sudo` の案内を表示する。

**Flatpak の制約評価**:
Flatpak による配布を検討および評価した結果、本 ADR では **Flatpak を公式主配布形式として採用しない（対象外）** と判断する。
不採用の理由は次の 3 つである。

1. Flatpak サンドボックス内からはホストの `systemd --user` ユニットの登録および `systemctl --user` 制御ができず、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) のユーザーレベル常駐デーモン方針と衝突する。
2. `/dev/shm` 上の `TelemetryShmRing`、任意ディレクトリの音声アセットと録音先、および将来の VST3 プラグイン探索（[ADR 0043](0043-vst3-plugin-host-and-pipeline-integration.md) 提案中）に対して広範な `--filesystem=host` と D-Bus 穴あけが必要になり、サンドボックスの意味が薄れる。
3. `pipewire` クライアント接続と `RTKit` によるリアルタイムスレッド昇格がポータル経由で制限や不安定化を起こすリスクがある。

そのため、Linux ではネイティブパッケージ（`.deb` / `.rpm`）と非特権 `.tar.gz` に資源を集中する。

### 4. 導入後の自己診断（`voxid install verify`）と失敗時の原子ロールバック

インストールおよびアップグレードの完了直後、ならびに利用者が診断を行いたいときに実行できる統合自己診断機能 `voxid install verify`（および GUI の `OnboardingWizard` と `Settings` 内自己診断表示 `InstallHealthReport`）を新設する。
自己診断は読み取り専用であり、次の 4 項目を検証して構造化レポートを返す。

1. **バイナリと設定ディレクトリの健全性**: `voxid` と `voxid-gui` のバイナリ解決、`resolve_default_config_path` の親ディレクトリ書き込み可能性。
2. **OS 仮想 I/O の認識前提確認**: macOS では `/Library/Audio/Plug-Ins/HAL/Voxid.driver` の存在、権限、バンドル署名（読み取り可能範囲）、および `coreaudiod` 接続準備、Windows では `WindowsDriverProbe` による `IOCTL_VOXID_GET_VERSION` 応答確認、Linux では `inspect_pipewire_status` による PipeWire 到達性確認。
3. **プロトコルとバージョン整合**: エンジン本体とドライバの `SHM_PROTOCOL_VERSION`（`3`）一致、および常駐デーモン稼働時は `IpcRequest::Hello` による `IPC_PROTOCOL_VERSION`（`1`）と `engine_version` の一致確認。
4. **常駐サービスの整合**: サービス定義（`LaunchAgent` / `systemd --user` / `VoxidEngine` タスク）が存在する場合、その `ProgramArguments` / `ExecStart` が現在インストール済みの `voxid` 実行ファイルとユーザー設定ディレクトリを指していること（旧パス残留の検知）。

失敗時の原子ロールバック契約は次のとおりとする。
インストーラがファイルを配置する際は、必ずターゲットディレクトリ直下の隠し一時ディレクトリまたはステージング領域へ展開と検証（`Info.plist` 検証、シンボル検証、チェックサム検証）を完了させてから原子的リネームで反映する。
更新途中で失敗した場合、macOS では [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L629-L656) のロールバック機構（`.Voxid.driver.previous` の戻しと `.Voxid.driver.staging` の削除）に加え、アプリバンドル置換でも `.Voxid.app.previous` からの復元を行い、Windows MSI では標準の Windows Installer ロールバックスクリプトで事前状態へ戻し、Linux の `.tar.gz` ユーザー導入でもステージング展開中の失敗時に一時ファイルを残さず復元する。
これにより、半端に壊れたアプリやドライバを残さない。

### 5. 安全な停止手順と統合アンインストーラー（選択的保持、GUI 導線、および残骸ゼロ検証）

#### 5-1. 削除および更新前の安全な停止手順

アンインストールまたはアップグレードが要求されたとき、まずオーディオ処理と録音データを保護する停止シーケンスを実行する。

1. `engine.sock`（Windows は名前付きパイプまたはロック状態）へ `IpcRequest::Hello` と `IpcRequest::Status` を送り、稼働中デーモンと録音中（`recording_active == true`）またはアクティブな仮想送出（`running == true` かつアクティブ入出力あり）を検知する。
2. 録音中の場合は、GUI 確認モーダルまたは CLI プロンプト（非対話 `--yes` / `--stop-recording` 未指定時は安全のため中止または停止確認を要求）で利用者に通知し、停止承認後に録音のフラッシュとファイナライズ完了を待ってから停止へ進む。
3. デーモンの停止では、`IpcRequest::Shutdown` を送信し、`WaitForExit`（`engine.lock` と `engine.sock` 解放、PID 終了確認）を待機し、サービスマネージャ管理下であれば `launchctl bootout` / `systemctl --user disable --now` / `schtasks /End` を実行する。
   タイムアウト時のみ明示的シグナル（`SIGTERM`）へフォールバックし、データ破損を防ぐ。

#### 5-2. 完全削除の対象と選択的保持

アンインストール時に対象とする項目を「既定で削除するもの」と「ユーザー同意チェックボックス（既定 OFF）が ON のときのみ削除するもの」に厳密に分離する。

| 区分 | 対象項目 | macOS パス / エントリ | Windows パス / エントリ | Linux パス / エントリ |
| --- | --- | --- | --- | --- |
| **既定で削除** | 仮想オーディオドライバ | `/Library/Audio/Plug-Ins/HAL/Voxid.driver` + `killall coreaudiod`（OS 既定値退避復元付き） | `VoxidAudio.sys/.inf/.cat`（`DiUninstallDriverW` で Driver Store 登録解除） | 不要（プロセス停止で PipeWire 動的ノード自動消滅） |
| **既定で削除** | 常駐デーモンおよび自動起動登録 | `launchctl bootout` + `~/Library/LaunchAgents/com.voxid.engine.plist` | `schtasks /Delete /TN VoxidEngine /F` + `HKCU\...\Run\VoxidEngine` + `%APPDATA%\voxid\VoxidEngine.xml` | `systemctl --user disable --now voxid-engine.service` + `$XDG_CONFIG_HOME/systemd/user/voxid-engine.service` と旧 `voxid.service` + `/usr/lib/systemd/user/voxid-engine.service`（パッケージ削除時）+ `systemctl --user daemon-reload` |
| **既定で削除** | アプリ本体、ショートカット、およびレシート | `/Applications/Voxid.app` + `for pkg_id in $(pkgutil --pkgs='^com\.github\.tett23\.voxid\.'); do pkgutil --forget "$pkg_id"; done`（対象: `com.github.tett23.voxid.pkg.app`, `com.github.tett23.voxid.pkg.driver`, `com.github.tett23.voxid.pkg.daemon`, `com.github.tett23.voxid.pkg`） | `%ProgramFiles%\Voxid\` + スタートメニュー + ARP エントリ（MSI `/x` 削除） | `/usr/bin/voxid*`（または `~/.local/bin/voxid*`）+ `.desktop` + アイコン |
| **既定で削除** | 一時実行ファイル、ソケット、共有メモリ、および一時ログ | `default_runtime_dir()`（`engine.lock`, `engine.sock`）、POSIX `/voxid-shm-v1`、`/Library/Preferences/Audio/Data/voxid-shm-v1`（`SHM_FILE_FALLBACK_PATH`、[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L38)）、`/voxid-telemetry-<uid>-v1`、`~/Library/Logs/voxid/` | `Local\voxid-shm-v1`、テレメトリ共有メモリ、`%LOCALAPPDATA%\voxid\logs\` | `$XDG_RUNTIME_DIR/voxid/`（`engine.lock`, `engine.sock`）、`/dev/shm/voxid-*`、`$XDG_STATE_HOME/voxid/` |
| **ユーザー同意時のみ削除（既定 OFF）** | 設定、プロファイル、スナップショット、アセット、およびウィザード状態 | `~/Library/Application Support/voxid/`（`config.toml`, `profiles/`, `snapshots/`, `onboarding-state.toml`, 同配下の `assets/`） | `%APPDATA%\voxid\`（`config.toml`, `profiles/`, `snapshots/`, `onboarding-state.toml`, 同配下の `assets/`） | `$XDG_CONFIG_HOME/voxid/`（または `~/.config/voxid/` 配下の `config.toml`, `profiles/`, `snapshots/`, `onboarding-state.toml`, 同配下の `assets/`） |

録音データの保護には特別な安全境界を設ける。
[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L791-L857) が示すとおり、既定の録音保存先がユーザー共用の `Downloads` フォルダであるため、アンインストーラは `~/Downloads` や `%USERPROFILE%\Downloads` といったユーザー共用ディレクトリを**絶対に丸ごと削除してはならない**。
`remove_user_data` チェックボックスが ON にされた場合でも、自動削除対象は Voxid 専用設定ディレクトリ（`config.toml`, `profiles/`, `snapshots/`, `onboarding-state.toml`, および設定ディレクトリ配下の `assets/` / `recordings/`）に限定し、外部のカスタム録音ディレクトリ（`recording.output_dir` が専用ディレクトリ外を指す場合）は `protected_paths` に含めて**自動削除対象外（`I5` 準拠）**に統一し、削除が必要な場合はユーザー自身で整理する案内を表示する。

#### 5-3. GUI 導線、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 増築防止チェック、および OS 標準アンインストール手順

GUI 上のアンインストール導線は [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) と [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の情報設計と整合させる。
既存の `Settings -> Driver`（`SettingsTab::Driver`）の `"Uninstall Driver"` ボタン（`settings-driver-uninstall-btn`）は「仮想オーディオドライバ単体の削除」（macOS は `Voxid.driver`、Windows は `DriverFeature` のみ）の責務をそのまま維持する。
それとは明確に区別して、**「Voxid アプリケーションとドライバの統合アンインストール」**（`"Uninstall Voxid..."`、`settings-app-uninstall-btn`）は **`Settings -> Advanced`（`SettingsTab::Advanced`）の単一箇所のみ** に配置し、`SettingsTab::Driver` 下部や他タブへの重複配置および補助リンク追加は行わない（[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の「1 つの設定と状態につき 1 つの正本 UI」原則に準拠）。

**[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 増築防止チェック**:
本 ADR の GUI 変更は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) が定める 3 項目の増築防止チェックを以下のとおり満たす。

1. **追加要素の `UiTier`**:
   `OnboardingWizard`（初回起動または未完了時のみ開くウィザードモーダル）、`SettingsTab::Advanced` 内の `"Uninstall Voxid..."` ボタン（`settings-app-uninstall-btn`）、`ConsentAction::UninstallApplication` モーダル内のチェックボックス、および自己診断結果表示（`InstallHealthReport`）はすべて **`Diagnostics` 階層** に属し、`Primary` 階層へは一切追加しない。
2. **対象リージョンの常時表示上限**:
   `TopBar`（上限 8 件）を含む `UiRegionId` 8 リージョンの常時表示対話要素数は **0 件増** である。
   `ModalPrimaryActions`（カード単位上限 3 件）に対しても、`ConsentAction::UninstallApplication` モーダルの主操作ボタンは `Cancel` と `Uninstall` の **2 件**、`OnboardingWizard` の各ステップカードも主ボタン **3 件以内**（詳細は折りたたみ）に収める。
3. **収容先または削減対象**:
   常時表示面への増築は行わず、統合アンインストール導線は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) が新設する `SettingsTab::Advanced` 単一箇所へ収容し、`OnboardingWizard` は完了またはスキップ後に自動で開かないモーダルとして隔離する。
   また、`SettingsTab::Driver` への統合削除用補助リンクは追加せず、重複導線を排除する。

`"Uninstall Voxid..."` を押下すると、`ConsentPromptState::uninstall_application(...)`（新規 `ConsentAction::UninstallApplication { remove_user_data: bool }`）の確認モーダルを開く。
同モーダルは [docs/specifications.md](../../docs/specifications.md#L542) に従い `Settings` モーダルを背面に描画したまま前面に重畳し、録音中または稼働中の事前警告、既定で削除される一覧の明示、および **既定 OFF のチェックボックス `"Also delete my settings, voice/config profiles, and Voxid-managed audio assets"`**（セレクタ `consent-remove-user-data-checkbox`）を備える。
利用者がキャンセルまたは `Escape` を押下した場合は `OverlayState::Settings { tab: SettingsTab::Advanced }` へ復帰し、確定したときのみ `OverlayState::Settings` へ復帰した上で非同期の統合アンインストールを実行する。

macOS の GUI 経路では `/Applications/Voxid.app` 自身の削除を含むため、実行中バイナリの削除とプロセス終了を安全に完了させる専用の自己削除機構を用いる。
具体的には、GUI から `/tmp` または一時ステージング領域へ展開した非ブロッキング後処理ヘルパー（または `osascript` が起動する自己削除対応アンインストール処理）により、アプリ終了を待機してから `Voxid.app`、`Voxid.driver`、レシート、および共有メモリを削除する。

CLI および OS 標準パッケージマネージャのアンインストール導線も、GUI と同等の削除範囲および残骸ゼロ契約を提供する。
具体的には、CLI の `voxid uninstall`（`.app` 同梱の `Contents/Resources/uninstall-voxid.sh` を含む）で非対話および対話削除を実行でき、Windows は ARP（`msiexec /x` と WiX UI でのデータ保持選択）、Linux は `apt remove` / `apt purge`、`dnf remove`、および `uninstall-user.sh` で同等の削除と残骸ゼロを達成する。

#### 5-4. 残骸ゼロ検証

統合アンインストール完了の直前（または検証コマンド `voxid uninstall --verify-only` および CI テスト）に、OS 別の残骸ゼロ検査（`ResidualCheckReport`）を実行する。
既定削除対象（アプリバイナリおよび `.app`、ドライババンドルおよび Driver Store エントリ、常駐サービス定義および Linux の `/usr/lib/systemd/user/voxid-engine.service`、ランタイムソケットとロックファイル、`/Library/Preferences/Audio/Data/voxid-shm-v1` を含む共有メモリセグメント、一時ログディレクトリ）がすべて不在であり、稼働中 `voxid` / `voxid-gui` プロセスが 0 件であることを確認する。
`remove_user_data == false` の場合は `config.toml` と `profiles/` が**そのまま残っていること**を、逆に `remove_user_data == true` の場合は Voxid 専用設定ディレクトリ配下の管理ファイルも 0 件であることを検証する（ただし共用 `Downloads` ディレクトリおよび外部カスタム録音先は常に存在し無傷であることを確認する）。

### 6. リリース CI と手動実機検証の切り分け

自動化できる検証と、証明書と実機操作が必須の手動検証を厳密に切り分け、ワークフローごとの実行先を次のとおり確定する。

- **PR ごとの自動検査（[.github/workflows/ci.yml](../../.github/workflows/ci.yml)）**:
  - **クロスプラットフォーム単体および結合テスト（`build-and-test`, `test-gui`, `windows-test`, `windows-gui-test`）**:
    設定ディレクトリ解決（`resolve_default_config_path`）、アップグレードデータ保持計画、統合アンインストール計画（`remove_user_data` の `false`/`true`、共用 `Downloads` と外部カスタム録音先の非破壊）、録音中停止ガード、残骸ゼロ検証ロジック、`OnboardingWizard` 状態遷移、および `SettingsTab::Advanced` 導線をモックと一時ディレクトリ上で決定論的にテストする（`0 skipped`、[ADR 0079](0079-zero-skipped-tests-budget.md) 準拠）。
  - **Linux (`ubuntu-latest`、`build-and-test` または専用 Linux パッケージジョブ)**:
    `.deb` / `.rpm` / `.tar.gz` パッケージのビルドとメタデータ検査（`dpkg-deb -I` による `Depends:`/`Recommends:` 確認、`native-pipewire` 有効化確認、`/usr/lib/systemd/user/voxid-engine.service` 収録確認）、一時プレフィックスまたはコンテナ内での導入、`voxid install verify`、アンインストール、および残骸ゼロ検証を自動実行する。
  - **Windows (`windows-latest`、`windows-test` および `windows-gui-test`)**:
    `VoxidSetup.wxs` 構文検査、`build_windows_elevation_request` による `REMOVE=DriverFeature`（ドライバ単体削除）と `/x`（製品統合削除）の分離確認、および `MockWindowsElevationLauncher` / `MockWindowsDriverBridge` によるアップグレード、アンインストール、およびデータ保持境界の自動テストを実行する。
- **夜間およびリリース時の macOS とパッケージ配布検査（[.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml)）**:
  - **macOS (`macos-latest`、`aarch64-apple-darwin` ジョブに限定)**:
    PR CI のランナーコストと 300 秒予算（[ADR 0027](0027-standard-ci-duration-budget.md)）を守るため、macOS 実ランナー上のパッケージビルドおよび削除検査は `.github/workflows/ci.yml` へ追加せず `.github/workflows/release-and-nightly.yml` に限定して実行する。
    同ジョブで `build-app-bundle.sh`、`.pkg` 生成（`pkgbuild` / `productbuild` の構成、`com.github.tett23.voxid.pkg.*` コンポーネント ID、および `postinstall` 構文検証）、`.dmg` 生成、`codesign --verify --deep --strict`（アドホック署名）、ならびに一時 `VOXID_HAL_DIR`、`HOME`、および `VOXID_RUNTIME_DIR` を用いた導入、ロールバック、および統合アンインストール残骸ゼロテストを実行する。
  - **Linux (`ubuntu-latest`, `ubuntu-24.04-arm`) および Windows (`windows-latest`)**:
    リリース成果物（`.deb`, `.rpm`, `.tar.gz`, `VoxidSetup.msi`）を生成してチェックサムを付与し、アーカイブとして保存する。
- **手動検証が必要な範囲（署名証明書と実機受けいれゲート）**:
  - **macOS**: Developer ID 署名、`xcrun notarytool` 公証、およびステープル済みの `.pkg` と `.dmg` を用い、Gatekeeper 有効な macOS 実機で、`.pkg` 導入直後に端末操作なしで音声ルーティングと OBS 認識ができること、録音中に GUI からアンインストールした際に安全停止して残骸ゼロになることをメンテナーが確認する。
  - **Windows**: EV と Partner Center Attestation / WHQL 署名済みの `VoxidSetup.msi` を用い、Secure Boot と SmartScreen 有効な Windows 10/11 標準ユーザー実機で、黒い画面ゼロで導入、アップグレード（設定保持）、設定アプリ（ARP）および GUI（`SettingsTab::Driver` 単体削除と `SettingsTab::Advanced` 統合削除の区別含む）からの完全削除と残骸ゼロを確認する。
  - **Linux**: `wireplumber` と `pipewire-pulse` 環境のデスクトップ実機（Ubuntu / Fedora）で `.deb` / `.rpm` 導入、初回起動ウィザードまたは自動設定、OBS 認識、およびアンインストール（データ保持確認含む）を確認する。

### 7. 既存 ADR の `superseded` 予定一覧

本 ADR の実装 PR 時（本提案の採択前時点では既存 ADR を書き換えない）にステータス行へ `superseded-pending` または `superseded` を記録する予定の既存 ADR と対象 `part` は次のとおりである。

| 対象 ADR | 現ステータス | 置換予定の `part` | 置換内容と適用タイミング |
| --- | --- | --- | --- |
| [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) | `accepted-pending` | `実装すること / 3. ターミナル非表示の導入、更新、削除および voxid-gui 要件`（`WindowsDriverInstaller` による `msiexec /x` 指定） | `SettingsTab::Driver`（`ConsentAction::UninstallDriver`）では `msiexec /i "<path>" REMOVE=DriverFeature /passive /norestart` によりドライバフィーチャーのみを削除し、`/x` は製品統合削除（`ConsentAction::UninstallApplication` と ARP）に充てるよう本 ADR で上書きする（Windows 統合インストーラ実装 PR 時） |

## 実装しないこと

本 ADR の責務を明確にするため、以下は本 ADR の範囲に含めない。

- macOS `Voxid.driver` の共有メモリ ABI（`/voxid-shm-v1`, `SHM_PROTOCOL_VERSION = 3`）および `OsascriptDriverInstaller` の単体契約変更（[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) を維持）。
- Linux `PipeWireBackend` の `pw_stream` ノード生成ロジック変更（[ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md) を維持）。
- Windows カーネルドライバ `VoxidAudio.sys` の IOCTL 契約変更および `WindowsVirtualAudioBackend` の変更（[ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) を維持）。
- Flatpak、Snap、および AppImage の公式配布対応（第 3-3 節の評価に基づき Flatpak 等は当面対象外とする）。
- root 権限の `LaunchDaemon`、Windows `SYSTEM` サービス、および端末操作や `sudo` を GUI 利用者に要求する導入および削除導線（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) と [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) を維持）。
- アプリ内自動アップデータの常駐バックグラウンドダウンロード機能（本 ADR ではパッケージおよびインストーラ経由の上書きアップグレードの原子性とデータ保持を定める）。

## 型とデータ構造

### 1. 設定ディレクトリ解決（`crates/voxid/src/fs.rs`）

`crates/voxid/src/fs.rs` に、OS 標準ユーザー設定ディレクトリ解決と保護対象データパス列挙を追加する。

```rust
/// 開発時のカレントディレクトリ `./config.toml` 互換を保ちつつ、
/// パッケージ導入環境向けに OS 標準ユーザー設定ディレクトリを解決する。
#[must_use]
pub fn resolve_default_config_path_for(
    platform: crate::driver::Platform,
    cli_arg: Option<&Path>,
    env_config: Option<&str>,
    cwd_config_exists: bool,
    xdg_config_home: Option<&str>,
    home: Option<&str>,
    appdata: Option<&str>,
) -> PathBuf;

#[must_use]
pub fn resolve_default_config_path(cli_arg: Option<&Path>, env_config: Option<&str>) -> PathBuf;
```

### 2. 統合自己診断、統合アンインストール、および残骸検査（`crates/voxid/src/install.rs`）

`crates/voxid/src/install.rs`（新規モジュール、wasm32 向け最小型または `#[cfg(not(target_arch = "wasm32"))]` 実装分離）に、導入自己診断、統合アンインストール計画、データ保持ポリシー、および残骸ゼロ検査の純粋モデルを定義する。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallVerificationState {
    Pass,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallCheckItem {
    pub id: &'static str,
    pub label: String,
    pub state: InstallVerificationState,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallHealthReport {
    pub platform: crate::driver::Platform,
    pub engine_version: String,
    pub shm_protocol_version: u32,
    pub ipc_protocol_version: u32,
    pub config_path: PathBuf,
    pub virtual_io_ready: bool,
    pub checks: Vec<InstallCheckItem>,
}

/// 統合アンインストールにおけるユーザーデータ保持設定（既定は保持 = remove_user_data: false）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UninstallDataPolicy {
    pub remove_user_data: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UninstallStep {
    StopRecordingIfActive,
    ShutdownDaemonIpc,
    WaitDaemonExit { timeout_ms: u64 },
    UnregisterUserService { path: PathBuf },
    RemoveNativeDriver,
    RemoveAppArtifacts { paths: Vec<PathBuf> },
    RemoveRuntimeAndLogs { paths: Vec<PathBuf> },
    RemoveManagedUserData { dir: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallPlan {
    pub platform: crate::driver::Platform,
    pub policy: UninstallDataPolicy,
    pub recording_active: bool,
    pub steps: Vec<UninstallStep>,
    /// いかなる場合も自動削除してはならない保護パス（Downloads 等の共用ディレクトリと外部カスタム録音先）。
    pub protected_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResidualCheckReport {
    pub clean: bool,
    pub remaining_artifacts: Vec<PathBuf>,
    pub preserved_user_data_present: bool,
}
```

### 3. Windows 昇格コマンド境界（`crates/voxid/src/driver/inspect.rs`）

`crates/voxid/src/driver/inspect.rs` の `ElevationAction` および `build_windows_elevation_request` は、ドライバ単体削除と製品統合削除を次のように区別する。

- `ElevationAction::Uninstall`（`SettingsTab::Driver` の `Uninstall Driver` から呼ばれるドライバ単体削除）は、`VoxidSetup.msi` に対して `/i "<escaped_path>" REMOVE=DriverFeature /passive /norestart` を生成し、`voxid-driver-helper.exe` に対して `--uninstall` を生成する。
- 新規 `ElevationAction::UninstallProduct`（`SettingsTab::Advanced` の `Uninstall Voxid...` および `voxid uninstall` から呼ばれる統合削除）は、`VoxidSetup.msi` に対して `/x "<escaped_path>" /passive /norestart` を生成する。

### 4. GUI 状態、初回ウィザード、同意チェックボックス、およびオーバーレイ復帰（`crates/voxid` と `crates/voxid-gui`）

`crates/voxid/src/ui_state/loading.rs`、`crates/voxid-gui/src/ui/overlay.rs`、および `crates/voxid-gui/src/app/state.rs` に、初回導入ウィザード、統合アンインストール確認モーダル、同意チェックボックス拡張、および `OverlayState::Settings` 復帰仕様を定義する。

```rust
// crates/voxid/src/install.rs (初回ウィザード完了フラグの永続化モデル)
/// `<base_dir(config_path)>/onboarding-state.toml` に保存する初回ウィザード完了記録。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub struct OnboardingCompletionMarker {
    pub completed: bool,
    pub skipped: bool,
    pub engine_version: String,
}

#[must_use]
pub fn onboarding_marker_path(config_path: &Path) -> PathBuf;

#[must_use]
pub fn should_open_onboarding_wizard(
    virtual_io_ready: bool,
    marker: Option<&OnboardingCompletionMarker>,
) -> bool;

// crates/voxid/src/ui_state/loading.rs
pub enum ConsentAction {
    // ... existing variants ...
    UninstallDriver,
    UninstallApplication { remove_user_data: bool },
    RequestPermission { target: String },
}

impl ConsentPromptState {
    #[must_use]
    pub fn uninstall_application(
        platform: crate::driver::Platform,
        recording_active: bool,
        remove_user_data: bool,
    ) -> Self;
}

// crates/voxid-gui/src/ui/overlay.rs (ConfirmDialogFrame への同意チェックボックス拡張)
pub struct ConfirmDialogFrame {
    frame: ModalFrame,
    title: SharedString,
    body_lines: Vec<SharedString>,
    checkbox: Option<AnyElement>,
    actions: Vec<AnyElement>,
}

impl ConfirmDialogFrame {
    #[must_use]
    pub fn checkbox(mut self, checkbox: impl IntoElement) -> Self;
}

// crates/voxid-gui/src/app/state.rs (初回ウィザード状態および排他オーバーレイ拡張)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnboardingStep {
    #[default]
    WelcomeAndDriver,
    ResidentDaemonOption,
    HealthCheckResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OnboardingWizardState {
    pub step: OnboardingStep,
    pub install_daemon: bool,
    pub in_progress: bool,
    pub health_report: Option<voxid::install::InstallHealthReport>,
    pub last_error: Option<String>,
}

pub enum OverlayKind {
    // ... existing variants ...
    OnboardingWizard,
}

pub enum OverlayState {
    // ... existing variants ...
    OnboardingWizard(OnboardingWizardState),
}
```

`ConsentAction::UninstallApplication { remove_user_data }` は `ConsentPromptState::uninstall_application` 生成時に必ず `remove_user_data: false`（チェックボックス既定 OFF）で初期化し、`modals.rs::render_consent_modal` で `ConfirmDialogFrame::checkbox` を通じてセレクタ `"consent-remove-user-data-checkbox"` を描画する。
また、`Settings` 表示中に開いた同意モーダルが `Settings` 背面描画および `OverlayState::Settings` 復帰の対象かを判定するヘルパを `ConsentAction::UninstallDriver | ConsentAction::UninstallApplication { .. }` へ統一する（[docs/specifications.md](../../docs/specifications.md#L542)、[crates/voxid-gui/src/app/channels.rs](../../crates/voxid-gui/src/app/channels.rs#L225-L263)、および [crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L801-L810) と整合）。
これにより、`SettingsTab::Advanced` から `"Uninstall Voxid..."` を開いた状態では `Settings` を背面に描画したまま `Consent` モーダルを表示し、キャンセル時、`Escape` 押下時、および確定時のいずれも `OverlayState::Settings { tab: SettingsTab::Advanced }` へ戻る。

## CLI の呼び出しとヘルプ

既存の `voxid driver` と `voxid daemon` を補完するため、統合検証と統合アンインストール用のサブコマンド `voxid install` と `voxid uninstall` を `crates/voxid-cli/src/main.rs` に追加する。

```text
voxid install verify [--format <text|json>]
voxid uninstall [--dry-run] [--yes] [--remove-user-data] [--stop-recording] [--verify-only]
```

`voxid install --help`、`voxid install verify --help`、および `voxid uninstall --help` の出力文面は以下のとおりとする。

`voxid install --help`:

```text
Inspect and verify Voxid installation and virtual audio I/O readiness

Usage: voxid install <COMMAND>

Commands:
  verify  Verify installation, virtual audio I/O readiness, and version alignment

Options:
  -h, --help  Print help
```

`voxid install verify --help`:

```text
Verify installation, virtual audio I/O readiness, and version alignment

Usage: voxid install verify [OPTIONS]

Options:
      --format <FORMAT>  Output format [default: text] [possible values: text, json]
  -h, --help             Print help
```

`voxid uninstall --help`:

```text
Uninstall Voxid, its virtual audio driver, and user-level daemon registration

Removes the application bundle/binaries, native virtual driver (if applicable),
user-level resident service, and temporary runtime/log files. By default, user
configuration (config.toml, profiles/, snapshots/) and recordings are preserved.

Usage: voxid uninstall [OPTIONS]

Options:
      --dry-run           Print planned removal and preserved paths without changing anything
      --yes               Proceed without interactive confirmation
      --remove-user-data  Also remove config.toml, profiles/, snapshots/, and managed assets
      --stop-recording    Finalize and stop an active recording before uninstalling
      --verify-only       Check for residual artifacts without modifying files
  -h, --help              Print help
```

## 不変条件

- `I1`: `resolve_default_config_path_for` は、`--config` と `VOXID_CONFIG` がなくカレントディレクトリに `./config.toml` が存在しない場合に相対 `"config.toml"` を返さず OS ごとのユーザー設定ディレクトリ配下を返し、かつ `./config.toml` が既存の場合のみ互換のため `./config.toml` を返す。
- `I2`: `InstallHealthReport`（`voxid install verify`）は、対象 OS で仮想 I/O の前提条件（macOS は HAL バンドルとプロトコル一致、Windows は `IOCTL_VOXID_GET_VERSION` とプロトコル一致、Linux は PipeWire セッション到達性）のいずれかが欠落している場合に `virtual_io_ready == false` を返し、単にアプリバイナリが存在するだけでは `virtual_io_ready == true` にしない。
- `I3`: ロールバック機構（macOS `.pkg` / `build-app-bundle.sh` のステージングと `.previous` バックアップ、および `voxid driver install` の `execute`）は、展開、検証、および配置の途中で失敗した場合にステージング残骸を削除し、既存の動作可能なアプリとドライバを元の状態へ復元する。
- `I4`: アップグレード計画および実行は、アプリバイナリとドライバを置換しても `config.toml`、`profiles/`、`snapshots/`、`onboarding-state.toml`、および録音出力ファイルを変更および削除しない。
- `I5`: `plan_uninstall`（および `ConsentAction::UninstallApplication`）は、既定値 `UninstallDataPolicy { remove_user_data: false }` のとき `UninstallStep::RemoveManagedUserData` を生成せず、かつ `remove_user_data == true` のときも `Downloads`（`default_recording_dir`）や Voxid 専用ディレクトリ外のカスタム録音出力先を `protected_paths` として決して削除ステップに含めない。
- `I6`: 録音中（`recording_active == true`）に統合アンインストールまたはアップグレードが要求された場合、`StopRecordingIfActive` を最初に計画し、停止承認（または `--stop-recording`）なしではデーモン終了とドライバ削除を開始しない。
- `I7`: `ResidualCheckReport` は、アンインストール後にアプリ本体、仮想ドライバ、常駐サービス定義、および一時ランタイムとログファイル（`/Library/Preferences/Audio/Data/voxid-shm-v1` と `/usr/lib/systemd/user/voxid-engine.service` を含む）のいずれかが 1 件でも残存している場合に `clean == false` と残存パス一覧を返し、`remove_user_data == false` のときはユーザー設定ファイルの存在を正常な保持として扱う。
- `I8`: GUI の統合アンインストール導線およびプリフライト案内は、全プラットフォームで端末起動や `sudo` コマンド入力を要求せず、`ConsentAction::UninstallApplication` のチェックボックス初期値は常に `remove_user_data == false` である。

境界となる入力に対する期待と不変条件の対応は次のとおりとする。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `--config` なし、`VOXID_CONFIG` なし、`./config.toml` 不在の環境で `resolve_default_config_path_for` を呼ぶ | macOS では `~/Library/Application Support/voxid/config.toml`、Linux では `$XDG_CONFIG_HOME/voxid/config.toml`、Windows では `%APPDATA%\voxid\config.toml` を返す | `I1` |
| `./config.toml` が存在する開発ディレクトリで `--config` と `VOXID_CONFIG` なしで呼ぶ | 互換維持のため `./config.toml` を返す | `I1` |
| macOS で `/Applications/Voxid.app` のみ存在し `/Library/Audio/Plug-Ins/HAL/Voxid.driver` が不在の状態で自己診断を実行 | `virtual_io_ready == false` と失敗チェック項目を返す | `I2` |
| Linux で PipeWire セッション未起動の状態で自己診断を実行 | `virtual_io_ready == false` かつ `Warn`（非致命縮退）を返す | `I2` |
| `Voxid.driver` または `Voxid.app` の置換ステップで権限または I/O エラーが発生する | ステージングディレクトリが削除され、`.previous` から既存バンドルが元のパスへ復元される | `I3` |
| 既存 `config.toml`、`profiles/p1.toml`、および `Downloads/rec.wav` が存在する状態でアップグレードを実行 | ファイル内容がバイト単位で維持され、削除や上書きが 0 件である | `I4` |
| `UninstallDataPolicy::default()`（`remove_user_data: false`）で `plan_uninstall` を呼ぶ | `RemoveAppArtifacts`、`RemoveNativeDriver`、`UnregisterUserService`、および `RemoveRuntimeAndLogs` を含み、`RemoveManagedUserData` は含まない | `I5` |
| `remove_user_data: true` かつ録音先が `~/Downloads`（または専用設定ディレクトリ外の `/Volumes/Media/Rec`）で `plan_uninstall` を呼ぶ | Voxid 専用設定ディレクトリのみ `RemoveManagedUserData` に含み、`~/Downloads` および外部録音先は `protected_paths` として除外する | `I5` |
| `recording_active == true` で `--stop-recording` なしで統合アンインストールを呼ぶ | 削除ステップを実行せず、録音中停止確認エラーまたは停止プロンプトを返す | `I6` |
| 削除後に `engine.sock`、`/Library/Preferences/Audio/Data/voxid-shm-v1`、または `com.voxid.engine.plist` が 1 件残っている状態で残骸検査を実行 | `ResidualCheckReport { clean: false, remaining_artifacts: [..] }` を返す | `I7` |
| GUI の `Settings -> Advanced`（`SettingsTab::Advanced`）から `"Uninstall Voxid..."` を開く | `ConsentAction::UninstallApplication { remove_user_data: false }` が生成され、文言に `"sudo"` を含まず、操作後は `OverlayState::Settings { tab: SettingsTab::Advanced }` へ復帰する | `I8` |

## 受けいれ条件

- `A1`: `resolve_default_config_path`、`InstallHealthReport`（`voxid install verify`）、`plan_uninstall`、`UninstallDataPolicy`、および `ResidualCheckReport`（`voxid uninstall --verify-only`）が実装され、不変条件 `I1`〜`I8` を満たす単体および結合テストが全ターゲット CI で `0 skipped` で通過すること。
- `A2`: GUI 上で `SettingsTab::Driver` のドライバ単体削除と区別された `SettingsTab::Advanced` の統合アンインストール導線（`"Uninstall Voxid..."`、`OverlayState::Settings` 復帰整合含む）、`ConsentAction::UninstallApplication`（チェックボックス既定 OFF）、および初回ウィザード（`OnboardingWizard`）が実装され、端末や `sudo` を案内しないことが自動テストで検証されること。
- `A3`: Linux CI（`ubuntu-latest`、`.github/workflows/ci.yml`）で `.deb` / `.rpm` / `.tar.gz` パッケージがビルドされ、非特権展開環境での `voxid install verify`、データ保持付きアンインストール（`remove_user_data` の `false` と `true`）、および残骸ゼロ検査が自動通過すること。
- `A4`: macOS CI（`macos-latest`、`.github/workflows/release-and-nightly.yml` の `aarch64-apple-darwin` ジョブ）で `build-app-bundle.sh` に加え `.pkg` および `.dmg` パッケージングスクリプトが正常終了し、一時 `VOXID_HAL_DIR` と `HOME` を用いた導入、ロールバック、アップグレードデータ保持、アンインストール、および残骸ゼロ検査が自動通過すること。
- `A5`: Windows CI（`windows-latest`、`.github/workflows/ci.yml`）で `VoxidSetup.wxs`（WiX 利用可能環境）またはインストーラ計画（`REMOVE=DriverFeature` と `/x` の区別含む）、ARP とデータ保護境界、およびコンソール非表示（`CREATE_NO_WINDOW`）の検査が自動通過すること。
- `A6`（手動実機受けいれゲート、完了まで `accepted-pending`）: 署名および公証環境（macOS Developer ID + Notarization、Windows EV + Partner Center Attestation / WHQL）および 3 OS の実機デスクトップ環境において、端末操作なしでインストール→仮想 I/O 認識と OBS 疎通→設定保持アップグレード→録音中保護付きアンインストール→残骸ゼロが成立することをメンテナーが手作業で確かめること。

## テスト設計

テスト関数名は `adr` スキルの規則に従い `adr0202_i<番号>_...` および `adr0202_a<番号>_...` とする。

- `crates/voxid/tests/adr0202_installer_lifecycle.rs`（新規結合テスト）:
  - `adr0202_i1_a1_default_config_path_uses_os_dir_unless_cwd_exists`: 3 OS のパス解決、CLI と `VOXID_CONFIG` の優先、`./config.toml` 存在時の互換維持、および不在時の相対パス回避を検証する。
  - `adr0202_i2_a1_install_verify_requires_virtual_io_preconditions`: バイナリのみ存在しドライバや PipeWire が欠落した状態で `virtual_io_ready == false` になることを検証する。
  - `adr0202_i3_a1_failed_replace_rolls_back_staging_and_restores_previous`: 配置や置換の途中の I/O 失敗時にステージングが消え `.previous` から復元されることを検証する。
  - `adr0202_i4_a1_upgrade_preserves_config_profiles_and_recordings`: 一時ディレクトリ上でアップグレード計画を実行し、`config.toml`、`profiles/`、`snapshots/`、`onboarding-state.toml`、および `Downloads/` 内録音ファイルの不変を検証する。
  - `adr0202_i5_i6_a1_uninstall_plan_respects_data_policy_downloads_guard_and_recording`: 既定 `remove_user_data == false` でのデータ保持、`true` 時の `Downloads` および外部録音ディレクトリ保護、ならびに `recording_active == true` 時の停止ガードを検証する。
  - `adr0202_i7_a1_residual_check_detects_leftovers_and_verifies_zero_residuals`: 残骸（`/Library/Preferences/Audio/Data/voxid-shm-v1` や `/usr/lib/systemd/user/voxid-engine.service` 等）がある場合（`clean == false`）と完全削除後（`clean == true`）の検出を検証する。
- `crates/voxid-cli/tests/adr0202_install_uninstall_cli.rs`（新規結合テスト）:
  - `adr0202_a1_install_verify_and_uninstall_dry_run_cli`: `voxid install --help`、`voxid install verify --help`、`voxid install verify --format json`、`voxid uninstall --dry-run`、および `voxid uninstall --verify-only` の終了コードと出力契約を検証する。
- `crates/voxid-gui/tests/adr0202_onboarding_and_app_uninstall.rs`（新規 `#[gpui::test]` 結合テスト）:
  - `adr0202_a2_onboarding_wizard_runs_and_skips_when_ready`: `virtual_io_ready == false` かつ完了フラグ未記録時に `OnboardingWizard` が開き `sudo` や端末起動を案内しないこと、完了またはスキップ後の起動および `virtual_io_ready == true` 時には自動スキップされることを検証する。
  - `adr0202_a2_settings_advanced_uninstall_route_and_settings_restore`: `"Uninstall Voxid..."`（`settings-app-uninstall-btn`）が `SettingsTab::Advanced` のみに配置され（`SettingsTab::Driver` の `settings-driver-uninstall-btn` と独立）、`Settings` 背面に `ConsentAction::UninstallApplication` モーダルを開き、キャンセル時および確定時の双方で `OverlayState::Settings { tab: SettingsTab::Advanced }` へ復帰することを検証する。
  - `adr0202_i8_a2_uninstall_application_modal_defaults_to_preserve_user_data`: `ConsentAction::UninstallApplication` モーダルのチェックボックス初期値が `false`（`remove_user_data == false`）であること、文言に `"sudo"` を含まないこと、およびチェック操作で切り替わることを検証する。
- パッケージングスクリプト検査（CI ジョブ）:
  - `adr0202_a3_linux_package_build_and_clean_uninstall`（`.github/workflows/ci.yml`）: `.deb` / `.rpm` / `.tar.gz` ビルドおよび一時プレフィックスでの導入、診断、削除、および残骸ゼロ検査。
  - `adr0202_a4_macos_pkg_dmg_structure_and_rollback`（`.github/workflows/release-and-nightly.yml` の `aarch64-apple-darwin` ジョブ）: macOS 環境での `.pkg` / `.dmg` ビルド、コンポーネント ID、`postinstall` 構文、および一時ディレクトリでのロールバックと削除検査。
  - `adr0202_a5_windows_msi_plan_and_no_console`（`.github/workflows/ci.yml`）: Windows 環境での WiX 定義検査、`REMOVE=DriverFeature` と `/x` の区別、およびコンソール非表示検証。
- 手動確認（`A6`）:
  1. macOS（Developer ID 署名および公証済みの `.pkg` および `.dmg`）、Windows（EV + Attestation 署名済み `VoxidSetup.msi`）、および Linux（`wireplumber` + `pipewire-pulse` 環境の `.deb` / `.rpm`）の標準ユーザー実機で導入を実行し、端末操作なしで OS サウンド設定と OBS Studio に仮想入出力が現れることを確認する。
  2. 設定、プロファイル、および録音を作成した状態で新バージョンへ上書きアップグレードし、すべてが引き継がれることを確認する。
  3. 録音中にアプリ内から統合アンインストールを実行して安全停止を確かめ、既定保持（`remove_user_data = false`）と完全削除（`remove_user_data = true`、ただし `Downloads` 無傷）の双方で残骸ゼロを確認する。

## トレードオフ

- **macOS 一次配布に `.pkg` を採用し `.dmg` を補助にする選択**:
  `.dmg` ドラッグ単体ではユーザーに初回起動時の管理者権限ダイアログ（`Voxid.driver` 導入）を必須で要求することになり、導入前に OS サウンド設定へ仮想デバイスが現れない。
  `.pkg` を標準配布にすることで 1 回のインストーラ認証で `/Applications/Voxid.app` と `/Library/Audio/Plug-Ins/HAL/Voxid.driver` と任意常駐を一括完了でき、一方の `.dmg` 経路には初回ウィザードで安全なフォールバックを提供できるため、両方の利点を維持できる。
- **Linux における Flatpak の対象外化**:
  Flatpak は配布の単一化に魅力があるものの、`systemd --user` 連携、共有メモリ、ホスト音声資産パス、将来の VST3 探索、および RT スケジューリングでサンドボックス制約と整合コストが過大になる。
  `.deb` / `.rpm` と非特権 `.tar.gz` に絞ることで、非特権常駐と PipeWire ネイティブノードの確実な動作を優先する。
- **録音先（`Downloads`）の自動削除対象からの除外**:
  利用者が「全データ削除」を選んだ際に録音ファイルが残る可能性はあるが、既定録音先である共用 `Downloads` フォルダやユーザー指定ドキュメントフォルダを誤削除する壊滅的リスクを完全に防ぐため、自動削除は Voxid 専用設定ディレクトリ配下に厳格に限定する。

## 参考文献

- [ADR 0008: ネイティブ仮想音声コンポーネントの導入、更新、削除とマイクの権限](0008-native-driver-install-and-permissions.md)
- [ADR 0014: GUI からのワンクリックドライバ導入と macOS TCC 権限アクション](0014-gui-driver-install-and-permission-actions.md)
- [ADR 0027: 標準 CI の実行時間予算](0027-standard-ci-duration-budget.md)
- [ADR 0043: VST3 プラグインホストと DSP パイプライン統合](0043-vst3-plugin-host-and-pipeline-integration.md)
- [ADR 0079: テストスキップ数 0 件の予算](0079-zero-skipped-tests-budget.md)
- [ADR 0113: ドライバ更新後の音声ドライバ再起動と macOS CoreAudio HAL 仮想入出力認識の修正](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0174: メニューバーとシステムトレイへの常駐デーモン状態表示と再起動操作の追加](0174-tray-daemon-status-and-restart.md)
- [ADR 0178: GUI アーキテクチャ再構築と UI パーツカタログの整備](0178-gui-architecture-and-ui-component-catalog.md)
- [ADR 0182: 常駐デーモン診断ログ出力と障害追跡性の向上](0182-daemon-diagnostics-log-output.md)
- [ADR 0189: macOS .app バンドルパッケージング、GUI ドライバ更新および削除、および sudo 案内除去](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)
- [ADR 0190: Linux PipeWire ネイティブ動的仮想ノード生成とリアルタイム音声ブリッジ](0190-linux-pipewire-native-dynamic-virtual-nodes.md)
- [ADR 0191: Windows 仮想オーディオドライバおよびターミナル非表示インストーラの設計](0191-windows-virtual-audio-driver-and-terminal-free-installer.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [docs/specifications.md](../../docs/specifications.md)
- [scripts/macos/build-driver-bundle.sh](../../scripts/macos/build-driver-bundle.sh)
- [scripts/macos/build-app-bundle.sh](../../scripts/macos/build-app-bundle.sh)
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
- [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml)
- [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs)
- [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs)
- [crates/voxid/src/daemon.rs](../../crates/voxid/src/daemon.rs)
- [crates/voxid/src/diagnostics.rs](../../crates/voxid/src/diagnostics.rs)
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)
- [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs)
- [crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs)
- [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)
- [crates/voxid/src/backend/windows.rs](../../crates/voxid/src/backend/windows.rs)
- [crates/voxid/src/ui_state/loading.rs](../../crates/voxid/src/ui_state/loading.rs)
- [crates/voxid-cli/src/driver_cmd.rs](../../crates/voxid-cli/src/driver_cmd.rs)
- [crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs)
- [crates/voxid-gui/src/bridge/config_store.rs](../../crates/voxid-gui/src/bridge/config_store.rs)
- [crates/voxid-gui/src/ui/overlay.rs](../../crates/voxid-gui/src/ui/overlay.rs)
- [crates/voxid-gui/src/app/state.rs](../../crates/voxid-gui/src/app/state.rs)
- [crates/voxid-gui/src/app/channels.rs](../../crates/voxid-gui/src/app/channels.rs)
- [crates/voxid-gui/src/app/views/modals.rs](../../crates/voxid-gui/src/app/views/modals.rs)
- [crates/voxid-gui/src/app/views/settings.rs](../../crates/voxid-gui/src/app/views/settings.rs)
