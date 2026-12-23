# ADR 0014: GUI からのワンクリックドライバ導入と macOS TCC 権限アクション

Status: superseded {"changes":[{"part":"実装すること / 2. GUI からのワンクリック特権インストール（組み立てるコマンドに --force を足す）","by":["docs/adr/0248-skip-reinstalling-identical-hal-driver.md"],"kind":"supplement"}]}

## 文脈

[ADR 0008](0008-native-driver-install-and-permissions.md) は `Voxid.driver` の導入手順を定めたが、利用者にターミナルで `sudo voxid driver install --bundle <PATH>` を手動実行させる設計であり、GUI だけでは導入を完了できない。
また、[ADR 0009](0009-gui-engine-and-metering-integration.md) と [ADR 0013](0013-physical-device-app-and-system-audio-capture.md) は `PreflightReport` による起動前検査と警告表示を導入したが、現在の `crates/voxid-gui/src/app.rs` は警告文を並べるだけで修復アクションを持たない。
さらに、`crates/voxid/src/driver/inspect.rs` の `SystemMicrophonePermissionProvider` と `collect_status` は macOS 上でも `MicrophonePermission::NotDetermined` と `SystemAudioPermission::NotDetermined` の固定値を返しており、利用者がシステム設定で許可を与えても警告が消えない。

デスクトップアプリケーションの利用者は、初回起動や権限設定のためにターミナル（黒い画面）へコマンドを打ち込むことを望まない。
したがって本 ADR は、`Voxid.driver` バンドルの自動探索、`voxid-gui` からのワンクリック特権導入、macOS 実 TCC 状態の読み取り、および警告バナー上の権限要求とシステム設定遷移の仕組みを定める。

## 調査した事項

現在のリポジトリ実装を調査し、以下の事実を確認した。

- [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs) の `collect_status`（77 行目）は、`SystemAudioPermission` を macOS 固定で `SystemAudioPermission::NotDetermined` に設定している（92 行目から 95 行目）。
- 同ファイルの `SystemMicrophonePermissionProvider`（109 行目）は、`authorization_status` で `MicrophonePermission::NotDetermined` を固定返しし、`request_access` は `self.authorization_status()` を返すのみで OS の許可プロンプトを呼ばない（112 行目から 125 行目）。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) は起動時に `preflight_warnings: Vec<String>`（141 行目）を 1 度だけ生成し、サイドバーの警告ボックス（1012 行目から 1031 行目）へ文字列を描画するのみで、再評価メソッドや修復ボタンを持たない。
- [scripts/macos/build-driver-bundle.sh](../../scripts/macos/build-driver-bundle.sh) は引数を省略したとき `target/release/Voxid.driver`（--profile debug 指定時は `target/debug/Voxid.driver`）へバンドルを生成する（47 行目から 64 行目）。
- [crates/voxid/src/catalog.rs](../../crates/voxid/src/catalog.rs) の `mod macos`（246 行目）は、追加の Objective-C ラッパークレートを使わずに `#[link(name = "...", kind = "framework")]` と `extern "C"` で CoreAudio フレームワークを直接呼び出している。

次に、macOS における権限確認 API とシステム設定 URL スキームの仕様を確認した。

- macOS では `osascript -e 'do shell script "..." with administrator privileges'` を実行すると、システム標準の Touch ID またはパスワード認証ダイアログが表示され、承認時のみ指定コマンドが管理者権限で実行される `[1]`。
- 利用者が認証ダイアログをキャンセルした場合、`osascript` は非ゼロで終了し、標準エラー出力にキャンセルを示すメッセージ（`User canceled. (-128)`）を返す `[1]`。
- マイク権限の状態は `AVFoundation` の `AVCaptureDevice.authorizationStatus(for: .audio)`（`AVMediaTypeAudio`）で取得でき、`NotDetermined`（0）、`Restricted`（1）、`Denied`（2）、`Authorized`（3）の 4 値を返す `[2]`。
- 画面およびシステム音声録音の許可状態は `CoreGraphics` の `CGPreflightScreenCaptureAccess()` でプロンプトなしに確認でき、`CGRequestScreenCaptureAccess()` で許可要求または設定画面への誘導を行える `[3]`。
- macOS のシステム設定は `open` コマンドへ `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone` または `x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture` を渡すことで該当ペインを直接開ける。

なお、macOS 14.2 以降の Audio Process Tap（`NSAudioCaptureUsageDescription`）単体の TCC 許可状態を取得する公開 API の有無は未確認であり、本 ADR では公開 API として確認できる `CGPreflightScreenCaptureAccess()` を基本の判定に用い、実機確認で挙動を検証する。

## 実装すること

本 ADR では、利用者がターミナルを使わずに警告を解消できるよう、次の 4 点を実装する。

### 1. ドライババンドル自動解決 (`resolve_driver_bundle_path`)

`crates/voxid/src/driver/inspect.rs` に、環境に応じて `Voxid.driver` の場所を自動探索する関数 `resolve_driver_bundle_path` を追加する。
この関数は、環境変数、実行ファイル周辺のアプリバンドル配置、および開発ビルド出力先を順に調べ、有効な `Voxid.driver`（`inspect_bundle` が成功するもの）が見つかった時点でその `PathBuf` を返す。

探索の優先順位は次のとおりとする。

1. 環境変数 `VOXID_DRIVER_BUNDLE`（空でない場合のみ候補とする。開発時の上書きやテスト用）。
2. 実行ファイルと同階層（`<exe_dir>/Voxid.driver`）。
3. `.app` バンドル内のリソース階層（`<exe_dir>/../Resources/Voxid.driver`）。
4. 開発ビルド出力先（カレントディレクトリまたは実行ファイルの上位ディレクトリを起点とした `target/driver-bundle/Voxid.driver`、`target/release/Voxid.driver`、`target/debug/Voxid.driver`）。

すべての候補が見つからないか不正なバンドルであった場合、`resolve_driver_bundle_path` は探索した全パスを保持した `DriverBundleResolution::NotFound { searched_paths }` を返す。
開発環境でバンドルが未生成であり、かつリポジトリルートに `scripts/macos/build-driver-bundle.sh` が存在する場合は、GUI の導入アクションから同スクリプトを呼び出して `target/release/Voxid.driver` を生成した上で再解決を試みることができる。
スクリプトが存在しない配布バイナリ環境でバンドルが見つからない場合は、コマンド入力を求めない明確なバンドル欠落エラーを警告バナーに表示する。

### 2. GUI からのワンクリック特権インストール (`GuiDriverInstaller`)

`crates/voxid-gui`（および共有トレイト定義を置く `crates/voxid/src/driver/`）に、特権導入を抽象化する `GuiDriverInstaller` トレイトを定義する。
GUI はこのトレイト経由でのみドライバの導入と更新を実行し、テスト環境では OS ダイアログを一切起動しないモック実装（`MockGuiDriverInstaller`）へ差し替えられる構造にする。

macOS 向けの本番実装 `OsascriptDriverInstaller` は、次の手順で動作する。

1. `resolve_driver_bundle_path` で有効な `Voxid.driver` パスを取得する（未生成かつ開発スクリプトがある場合はビルドを実行する）。
2. 実行する `voxid` CLI バイナリ（同階層の `voxid`、またはパス解決された実行ファイル）を特定し、`voxid driver install --bundle <解決パス>` のコマンド文字列を組み立てる。
3. コマンド文字列内の各パスは POSIX シングルクォートで安全にエスケープし、AppleScript 文字列リテラル内での二重引用符とバックスラッシュもエスケープした上で `osascript -e 'do shell script "..." with administrator privileges'` を実行する。
4. 実行が成功（終了コード 0）したら、直ちに `PreflightReport` を再スキャンして警告バナーを更新する。
5. 利用者が認証ダイアログをキャンセルした場合は、破壊的変更を行わずに `GuiDriverInstallOutcome::Cancelled` を返し、警告バナーを維持する。

[ADR 0008](0008-native-driver-install-and-permissions.md) が定めた「`voxid` CLI 自体は `sudo` や `osascript` を呼ばない」という原則は維持する。
特権昇格のダイアログを起動するのは `voxid-gui` 上で利用者が「Install Driver」または「Update Driver」ボタンを押下したときだけに限定し、自動起動時やテスト時には絶対に呼ばない（[ADR 0008](0008-native-driver-install-and-permissions.md) A7 準拠）。

### 3. macOS 実 TCC 状態の読み取りと GUI 権限アクション

`crates/voxid/src/driver/inspect.rs` の `SystemMicrophonePermissionProvider` を更新し、macOS では固定値ではなく実際の TCC 状態を返すようにする。
`authorization_status` は `AVFoundation` の `AVCaptureDevice` へ Objective-C ランタイム FFI 経由で問い合わせ、`AVMediaTypeAudio` に対する `authorizationStatusForMediaType:` の戻り値（0..=3）を `MicrophonePermission` の各バリアントへ変換する。
`request_access` は現在の状態が `NotDetermined` のときのみ `requestAccessForMediaType:completionHandler:` を呼んで OS の許可ダイアログを表示し、完了後の状態を返す。
一方、`voxid driver status` や `collect_status` は引き続き `authorization_status` のみを呼び、`request_access` を呼ばないため、[ADR 0008](0008-native-driver-install-and-permissions.md) I8 の読み取り専用性を損なわない。

システム音声録音権限についても同様に `SystemAudioPermissionProvider` トレイトを定義し、本番実装 `SystemAudioPermissionDetector` とテスト用モックを分離する。
macOS の本番実装では `CoreGraphics` の `CGPreflightScreenCaptureAccess()` を呼び、許可済みなら `SystemAudioPermission::Authorized` を返す。
未許可の場合は、既に要求済みか未決定かに応じて `SystemAudioPermission::Denied` または `SystemAudioPermission::NotDetermined` を返し、`request_access` では `CGRequestScreenCaptureAccess()` を呼び出す。

さらに、システム設定の該当ペインを開く操作を `SystemSettingsOpener` トレイトで抽象化する。
本番実装は macOS の `open` コマンドで次の URL を起動し、テスト時は呼び出されたターゲットを記録するモックを用いる。

| 対象権限 | 開く URL |
| --- | --- |
| マイク権限 | `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone` |
| システム音声録音権限 | `x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture` |

### 4. GUI 警告バナーのアクション UI と自動再スキャン

`crates/voxid-gui/src/app.rs` の `VoxidApp` は、警告を単なる文字列配列ではなく構造化された `PreflightReport` として保持し、項目ごとに説明文と操作ボタンを描画する。

| 警告バリアント | 状態条件 | 表示する操作ボタン |
| --- | --- | --- |
| `DriverNotInstalled` | バンドル未導入 | `Install Driver` |
| `DriverProtocolMismatch` | プロトコル版不一致 | `Update Driver` |
| `MicrophonePermissionNotAuthorized` | `NotDetermined` | `Request Access` |
| `MicrophonePermissionNotAuthorized` | `Denied` または `Restricted` | `Open System Settings` |
| `SystemAudioPermissionNotAuthorized` | `NotDetermined` | `Request Access` |
| `SystemAudioPermissionNotAuthorized` | `Denied` | `Open System Settings` |

加えて、警告バナーのヘッダに `Refresh` ボタンを配置し、利用者がいつでも手動で `PreflightReport` を再評価できるようにする。
また、`Install Driver`、`Update Driver`、`Request Access` の各アクション完了時、およびアプリウィンドウがフォーカスを取り戻した（アクティブ化された）タイミングで `PreflightReport` を自動的に再評価し、許可や導入が済んでいれば警告バナーを即座に消去する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- `voxid` CLI サブコマンド（`voxid driver install` 等）からの `osascript` や `sudo` の自動呼び出しは実装しない（[ADR 0008](0008-native-driver-install-and-permissions.md) を維持する）。
- 特権ヘルパーツール（`SMAppService` や `SMJobBless`）および `.pkg` インストーラの作成は実装しない。
- `Voxid.driver` および `voxid-gui.app` への Developer ID 署名と公証（Notarization）は実装しない。
- Linux や Windows 向けの GUI 特権昇格（`pkexec` 等）および設定ペイン遷移は本 ADR では実装しない。

## 型とデータ構造

`crates/voxid/src/driver/mod.rs`、`crates/voxid/src/driver/inspect.rs`、および `crates/voxid-gui/src/app.rs` に追加する主な型とトレイトを以下に定義する。

```rust
/// バンドル自動探索の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverBundleResolution {
    Found(PathBuf),
    NotFound { searched_paths: Vec<PathBuf> },
}

/// 探索ルートを指定して Voxid.driver を自動解決するためのコンテキスト。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleSearchContext {
    pub env_override: Option<PathBuf>,
    pub exe_path: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
}

/// 優先順位に従って有効な Voxid.driver バンドルを探索する。
pub fn resolve_driver_bundle_path(ctx: &BundleSearchContext) -> DriverBundleResolution;

/// システム音声録音権限の読み取りと要求を抽象化するトレイト。
pub trait SystemAudioPermissionProvider {
    fn authorization_status(&self) -> SystemAudioPermission;
    fn request_access(&mut self) -> SystemAudioPermission;
}

/// macOS 向けの実システム音声録音権限プロバイダ（CoreGraphics FFI）。
pub struct SystemAudioPermissionDetector;

/// GUI からのドライバ導入結果を表現する列挙型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuiDriverInstallOutcome {
    Installed(PathBuf),
    Cancelled,
    BundleMissing { searched_paths: Vec<PathBuf> },
    Failed(String),
}

/// GUI から特権ドライバ導入を実行するトレイト（本番とモックを分離）。
pub trait GuiDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome;
}

/// システム設定の権限画面を開く対象。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemSettingsPane {
    Microphone,
    ScreenAndSystemAudio,
}

/// システム設定を開く操作を抽象化するトレイト。
pub trait SystemSettingsOpener {
    fn open_pane(&mut self, pane: SystemSettingsPane) -> Result<(), String>;
}
```

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `resolve_driver_bundle_path` は `env_override`、実行ファイル同階層、`.app/Contents/Resources`、および開発ビルド出力先の優先順で探索し、最初に `inspect_bundle` の検証を通過した有効なバンドルだけを返す。
- `I2`: `resolve_driver_bundle_path` が有効なバンドルを見つけられない場合、空でない `searched_paths` を含む `DriverBundleResolution::NotFound` を返し、不完全なディレクトリを誤って返さない。
- `I3`: `GuiDriverInstaller` の呼び出しは利用者が `Install Driver` または `Update Driver` アクションを実行したときに限られ、`voxid-gui` の起動処理および自動テストでは OS の認証ダイアログや `sudo` を一切起動しない。
- `I4`: `OsascriptDriverInstaller` がシェルコマンド文字列を組み立てるとき、パスに含まれる空白、単一引用符、二重引用符、およびバックスラッシュは安全にエスケープされ、シェル構文として解釈されない。
- `I5`: `GuiDriverInstaller::install_driver` が `Cancelled` または `Failed` を返したとき、導入済みドライバの状態は変化せず、`PreflightReport` の該当警告は維持される。
- `I6`: `collect_status` および `voxid driver status` は `MicrophonePermissionProvider::authorization_status` と `SystemAudioPermissionProvider::authorization_status` のみを呼び、`request_access` を 1 回も呼ばない。
- `I7`: GUI 上でドライバ導入成功、`Request Access` 完了、または `Refresh` 実行の後に行われる `PreflightReport` の再評価により、解消された項目に対応する警告は `warnings` から直ちに消える。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `env_override` と `target/release/Voxid.driver` の両方が有効な状態 | 優先順位の高い `env_override` のパスが返る | I1 |
| `.app/Contents/Resources/Voxid.driver` が壊れたディレクトリで `target/release/Voxid.driver` が有効 | 壊れたバンドルを飛ばして `target/release/Voxid.driver` が返る | I1 |
| すべての探索候補にバンドルが存在しない状態 | `DriverBundleResolution::NotFound` と探索済みパス一覧が返る | I2 |
| `voxid-gui` の起動およびモック注入下の自動テスト実行 | OS 認証ダイアログと `sudo` の起動回数は 0 回である | I3 |
| 空白と単一引用符 `'` を含むディレクトリ配下の `Voxid.driver` パス | エスケープされた安全なコマンド文字列が生成される | I4 |
| `MockGuiDriverInstaller` が `Cancelled` を返す | 警告バナーは消えず、キャンセル通知のみ表示される | I5 |
| `NotDetermined` 状態で `collect_status` を実行 | `request_access` 呼び出し回数は 0 回である | I6 |
| モック状態でドライバ導入済みかつ両権限 `Authorized` にして `Refresh` 実行 | `PreflightReport.warnings` が空になり警告バナーが消える | I7 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: `resolve_driver_bundle_path` が `.app/Contents/Resources/Voxid.driver`、実行ファイル同階層、および `target/` 配下から有効な `Voxid.driver` を自動解決し、未存在時は欠落エラーを返せること。
- `A2`: `voxid-gui` の警告バナーに `Install Driver`、`Request Access`、`Open System Settings`、および `Refresh` のアクションが備わり、モックプロバイダを用いた自動テストで操作から警告解消までを検証できること。
- `A3`: 自動テストおよび CI ワークフローに `sudo` や実 `osascript` 認証ダイアログを起動する処理が含まれないこと（[ADR 0008](0008-native-driver-install-and-permissions.md) A7 準拠）。
- `A4`: macOS 実機において、ターミナルでコマンドを実行することなく GUI の `Install Driver` 押下と Touch ID / パスワード認証だけで `Voxid.driver` が `/Library/Audio/Plug-Ins/HAL` へ導入され、警告が消えること。
- `A5`: macOS 実機において、`SystemMicrophonePermissionProvider` と `SystemAudioPermissionDetector` が OS の実 TCC 状態を反映し、GUI からの許可要求またはシステム設定画面での許可付与後に `Refresh` またはウィンドウ復帰で警告が消えること。

## テスト設計

不変条件 `I1` から `I7` および受けいれ条件 `A1` から `A3` は、一時ディレクトリとモック実装を用いた自動テストとして実装し、次のテスト名を付ける。

- `adr0014_i1_bundle_resolver_respects_priority_and_skips_invalid`: 複数箇所に配置した有効および不正なダミーバンドルに対し、優先順位どおりに有効なバンドルだけが選ばれることを検証する。
- `adr0014_i2_a1_bundle_resolver_reports_searched_paths_when_missing`: バンドルが一切存在しない一時ディレクトリ構成で `NotFound` と探索候補リストが返ることを検証する。
- `adr0014_i4_osascript_command_builder_escapes_special_characters`: 空白、単一引用符、二重引用符を含むパスを渡したとき、生成されるコマンドと AppleScript 引数が安全にエスケープされることを検証する。
- `adr0014_i3_i5_a2_gui_install_action_handles_success_and_cancel`: `MockGuiDriverInstaller` を注入した GUI 状態テストで、成功時は警告が消え、キャンセル時は警告が維持されることを検証する。
- `adr0014_i6_status_collection_never_requests_permissions`: 状態が `NotDetermined` のモック `MicrophonePermissionProvider` と `SystemAudioPermissionProvider` を `collect_status` に渡し、`request_access` が 0 回であることを検証する。
- `adr0014_i7_a2_permission_actions_and_refresh_clear_resolved_warnings`: `Request Access`、`Open System Settings`（モック `SystemSettingsOpener` で URL 種別を記録）、および `Refresh` によって解決済みの警告が消えることを検証する。
- `adr0014_a3_no_osascript_or_sudo_in_automated_tests`: 自動テストコード内に実 `sudo` または実 `osascript` を実行する箇所が存在しないことを確かめる。

実機に依存する受けいれ条件 `A4` と `A5` は、以下の手順で人が検証する。

1. `A4`: `Voxid.driver` を未導入（または `sudo voxid driver uninstall` 済み）の macOS 実機で `voxid-gui` を起動し、警告バナーの `Install Driver` を押下して Touch ID / パスワード認証ダイアログだけで導入が完了し、警告バナーが消えて Audio MIDI 設定に `Voxid` デバイスが現れることを確かめる。
2. `A5`: macOS のシステム設定でマイクおよび画面とシステム音声録音の許可を外した状態で `voxid-gui` を起動し、両方の警告が出ることを確認した上で `Request Access` または `Open System Settings` から許可を与え、ウィンドウへ戻った際（または `Refresh` 押下時）に警告バナーが消えることを確かめる。

## トレードオフ

GUI からの特権昇格に `SMAppService` や特権ヘルパーツールではなく `osascript` の `with administrator privileges` を採用する方式は、macOS の標準認証ダイアログを最小の実装コストで利用でき、別途ヘルパーバイナリの署名や XPC 通信を設計する必要がない。
一方で、AppleScript 経由の実行はコマンド文字列のエスケープに細心の注意を要し、将来の配布時には公証付きインストーラやヘルパーへの移行を検討する余地を残す。
現段階では、利用者がターミナルに触れずに即座に導入できる利点を優先して `osascript` 方式を採用し、コマンド生成ロジックを純粋関数として単体テストで厳密に検証する。

また、システム音声録音権限の判定に `CGPreflightScreenCaptureAccess()` を用いる方式は、macOS 14.2 以降の Audio Process Tap 固有の TCC 状態と完全に一致しない場合があるという制約を持つ。
しかし、公開 API として安全に事前確認と設定遷移を提供できる標準手段が CoreGraphics に存在し、実機での許可付与後の再評価と組み合わせることで利用者の迷いを防げるため、この方式を採用する。

## 参考文献

- `[1]` Apple Inc., Technical Note TN2065: do shell script in AppleScript (`with administrator privileges`), Apple Developer Documentation Archive, https://developer.apple.com/library/archive/technotes/tn2065/_index.html
- `[2]` Apple Inc., AVCaptureDevice.authorizationStatus(for:) and requestAccess(for:completionHandler:), Apple Developer Documentation, https://developer.apple.com/documentation/avfoundation/avcapturedevice/1624613-authorizationstatus
- `[3]` Apple Inc., CGPreflightScreenCaptureAccess and CGRequestScreenCaptureAccess, Apple Developer Documentation, https://developer.apple.com/documentation/coregraphics/cgpreflightscreencaptureaccess
- [ADR 0008: ネイティブ仮想音声コンポーネントの導入、更新、削除とマイクの権限](0008-native-driver-install-and-permissions.md)
- [ADR 0009: GUI、オーディオエンジン、BS.1770-4 計測、およびネイティブドライバ接続の統合](0009-gui-engine-and-metering-integration.md)
- [ADR 0013: 物理入出力デバイス、アプリケーション音声、およびシステム音声の列挙と取り込み](0013-physical-device-app-and-system-audio-capture.md)
