# ADR 0128: 設定モーダルの2ペイン構成とアセット読み込みディレクトリの複数指定

Status: accepted

## 文脈

現行の設定モーダル（`render_settings_panel`）は、録音出力先と録音ターゲットのみを扱う単一ペインのダイアログとして実装されている。
そのため、利用者がアセットブラウザで読み込む BGM、SFX、および録音済みオーディオのディレクトリを GUI から追加または削除する手段がなく、`config.toml` を直接編集する必要がある。

利用者は、設定モーダルを左側のナビゲーションサイドバーで切り替える 2 ペイン構成とし、録音先ディレクトリの設定に加えて、アセット読み込みディレクトリを複数指定できる管理画面を求めている。
本 ADR では、既存の `config.toml` スキーマ（[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md)、[ADR 0026](0026-audio-recording-and-output-directory.md)）との後方互換性を保ちながら、設定モーダルの 2 ペイン化と複数アセットディレクトリの管理、永続化、および再スキャンを実現する設計を定める。

## 調査した事項

メインリポジトリの関連コードを調査し、以下の事実を確認した。

- **設定モーダルの現行実装**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12184-L12388) の `render_settings_panel` は幅 `520.0` px の単一カラムモーダルを描画しており、ヘッダ題名 `"Settings - Audio Recording"`、実効出力先表示、テキスト入力欄 `recording-dir-input`（`AssetTextField::RecordingOutputDir`）、フォルダ選択ボタン `recording-choose-folder`（`"Choose Folder..."`）、ターゲット選択行 `rec-target-*`、リセットボタン `recording-reset-default`、および保存ボタン `recording-save-settings` を持つ。
- **録音フォルダ選択と保存処理**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4687-L4847) に `toggle_settings_panel`、`choose_recording_folder`、`poll_recording_folder_picker`、`reset_recording_dir_default`、および `save_recording_settings` が実装されており、保存成功時に `bridge.scan_audio_assets()` を呼んでカタログを更新している。
- **設定モデルの既存構造**: [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L44) の `VoxidConfig::assets` は `AudioAssetLibraryConfig`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1034-L1040)）であり、その中の `asset_dirs: AudioAssetDirsConfig`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1005-L1023)）は `bgm: Vec<String>`（既定 `["assets/bgm"]`）、`sfx: Vec<String>`（既定 `["assets/sfx"]`）、および `recorded: Vec<String>`（既定 `["recordings"]`）を既に複数要素の配列として保持している。
- **録音設定の検証規則**: [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L2641-L2666) の `check_recording_config` は `output_dir` について空白のみ、NUL バイト（`\0`）、および `..` パストラバーサルを拒否する。
- **カタログスキャン**: [crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs#L92-L156) の `AudioAssetCatalog::scan_from_config_dir` は `library.asset_dirs.bgm`、`sfx`、および `recorded` の各 `Vec<String>` を順に走査し、`resolve_asset_dir` で相対パスを `config.toml` の親ディレクトリ基準に解決した上で、`scan_wav_dir` により正規化パス単位で重複排除して統合する。
- **GUI ブリッジの保存とスキャン**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2858-L2861) の `scan_audio_assets` は `asset_library_with_recording_dir`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4491-L4498)）を通じて `effective_recording_dir()` を `recorded` 候補へ補完してスキャンし、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4432-L4447) の `persist_metadata_only` はオーディオ再生を中断せずに設定を検証および正規化して `config.toml` へ保存する。

## 実装すること

### 1. 設定モーダルの 2 ペイン構成

設定モーダル（`settings-panel-overlay`）の本体を、左ナビゲーションサイドバーと右コンテンツペインの 2 ペイン構成へ拡張する。
モーダル幅は 2 ペインを無理なく収めるため `680.0` px 以上とし、ヘッダ題名は `"Settings"` に改める。

左サイドバーには `settings-nav-recording`（`"Recording"`）と `settings-nav-assets`（`"Assets"`）の 2 つの項目を縦に並べ、選択中のタブ状態 `SettingsTab`（`Recording` または `Assets`、既定値は `Recording`）を切り替える。
`toggle_settings_panel` でモーダルを開くときは下書き状態とエラー表示を初期化するが、直前に開いていた `SettingsTab` は保持してよい。

### 2. Recording タブ

`SettingsTab::Recording` を選択したときは、右ペインに既存の録音設定 UI をそのまま配置する。
具体的には、実効出力ディレクトリの表示、インラインパス入力欄 `recording-dir-input`（`AssetTextField::RecordingOutputDir`）、OS フォルダ選択ボタン `recording-choose-folder`（表示ラベル `"Browse..."`）、録音ターゲット選択ボタン群 `rec-target-*`（[ADR 0074](0074-recording-target-filter-and-display-names.md)）、既定値リセットボタン `recording-reset-default`、および保存ボタン `recording-save-settings` を維持する。

録音設定の保存およびリセットは既存の `persist_recording_settings` を通じて `config.toml` の `[recording]` へ永続化し、保存後に `bridge.scan_audio_assets()` を再実行する。

### 3. Assets タブと複数ディレクトリ管理

`SettingsTab::Assets` を選択したときは、右ペインにアセット読み込みディレクトリの管理画面を表示する。
設定の永続化先は既存の `[assets.asset_dirs]`（`AudioAssetDirsConfig` の `bgm`、`sfx`、および `recorded`）を維持し、既存の `config.toml` との後方互換性を保つ。

右ペインの上部には対象カテゴリを切り替えるセグメントボタン（`settings-assets-cat-bgm`、`settings-assets-cat-sfx`、および `settings-assets-cat-recorded`、既定値は `BGM`）を置き、選択中カテゴリに登録されたディレクトリ一覧を行ごとに表示する。
各行には正規化済みパスと削除ボタン `Remove`（`settings-assets-dir-remove-{index}`）を配置し、任意のディレクトリを削除できるようにする。

ディレクトリを追加する手段として、OS フォルダピッカーを開く `+ Add Folder` ボタン（`settings-assets-add-folder`）と、手入力用のテキスト入力欄 `settings-assets-dir-input`（`AssetTextField::AssetLoadDir`）および追加ボタン `Add`（`settings-assets-add-path`）の両方を設ける。
OS フォルダピッカーは `choose_recording_folder` と同様に非同期チャンネルで受け取り、`poll_asset_folder_picker` により選択結果を即座に選択中カテゴリへ追加する。

### 4. 正規化、検証、重複排除、および即時永続化と再スキャン

追加するディレクトリ文字列には次の正規化と検証を適用する。

- 前後の空白を除去し、空文字列または空白のみの入力を拒否する。
- NUL バイト（`\0`）および `..` を含むパストラバーサル（パス要素の `ParentDir`）を拒否し、モーダル内のエラー領域へ理由を表示する。
- バックスラッシュ `\` を `/` へ統一し、ルートディレクトリ（`/`）以外の末尾スラッシュを除去する。
- 正規化後の文字列が選択中カテゴリの `Vec<String>` に既に存在する場合は重複追加せず、既存順を保つ。

ディレクトリの追加または削除が成功したときは、即座に `GuiEngineBridge::save_asset_dirs` を呼び出して `persist_metadata_only` 経由で `config.toml` へ保存し、直後に `self.asset_catalog = bridge.scan_audio_assets()` を実行してアセットブラウザを最新化する。
`scan_audio_assets` は引き続き `asset_library_with_recording_dir` と `asset_scan_spec` を経由するため、`assets/bgm`、`assets/sfx`、および `recordings`（または実効録音ディレクトリ）の既定フォールバック動作と録音ディレクトリの浅いスキャン規則（[ADR 0070](0070-register-recorded-audio-into-assets.md)）が維持される。

## 実装しないこと

- `AudioAssetDirsConfig` をカテゴリなしの単一配列へ置き換える破壊的スキーマ変更（既存の `bgm`、`sfx`、`recorded` の区分を維持する）。
- オーディオエンジンまたは IPC プロトコルへの新しいコマンド追加（アセットディレクトリの更新は制御スレッド側の `persist_metadata_only` と `AudioAssetCatalog` 再スキャンで完結させる）。
- モーダル内からの個別手動アセット（`manual_assets`）の編集 UI（既存のサイドバー登録 UI に委ねる）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に以下の型とメソッドを追加または拡張する。

```rust
// crates/voxid-gui/src/app.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Recording,
    Assets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetTextField {
    SearchQuery,
    ManualName,
    ManualPath,
    RecordingOutputDir,
    AssetLoadDir,
}
```

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) にはディレクトリリストの純粋な編集関数を追加し、`VoxidConfig::validate` の `check_asset_dirs_config` と共有する。

```rust
// crates/voxid/src/edit.rs
pub fn add_asset_dir(
    config: &VoxidConfig,
    category: AudioAssetCategory,
    raw_dir: &str,
) -> Result<VoxidConfig, EditError>;

pub fn remove_asset_dir(
    config: &VoxidConfig,
    category: AudioAssetCategory,
    dir: &str,
) -> Result<VoxidConfig, EditError>;
```

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) には `persist_metadata_only` を用いる保存メソッド `save_asset_dirs(&mut self, asset_dirs: AudioAssetDirsConfig) -> Result<(), EngineError>` を追加する。

## 不変条件

- I1: 設定モーダルの左サイドバー操作により `SettingsTab` を `Recording` と `Assets` の間で切り替えたとき、選択中タブのみが有効状態になり、対応する右ペインだけが表示される。
- I2: `add_asset_dir` は入力パスから前後空白と非ルートの末尾スラッシュを除き、`\` を `/` に正規化した上で、空入力、NUL バイト、および `..` 要素を含む入力をエラーとして拒否する。
- I3: 同一カテゴリに対して正規化後が等しいディレクトリを複数回追加しても、そのカテゴリのリストには高々 1 件しか保持されない。
- I4: `remove_asset_dir` により指定ディレクトリを削除したとき、他カテゴリのリストおよび残余ディレクトリの順序は変化しない。
- I5: `save_asset_dirs` による更新は `config.toml` に永続化され、再読み込み後の `VoxidConfig::assets.asset_dirs` と一致する。
- I6: 複数ディレクトリを設定した状態で `AudioAssetCatalog::scan_from_config_dir` を実行すると、すべての有効ディレクトリ配下の対応オーディオファイルが収集され、重複パスは 1 件に統合される。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `SettingsTab` を `Recording` から `Assets` へ切替 | `active_settings_tab == SettingsTab::Assets` となり Assets ペインが表示される | I1 |
| `""` または `"   "` を `add_asset_dir` へ渡す | `Err` を返し `asset_dirs` は変化しない | I2 |
| `"../escape"` または `"a\0b"` を `add_asset_dir` へ渡す | `Err` を返し `asset_dirs` は変化しない | I2 |
| `"/tmp/bgm/"` と `"/tmp/bgm"` を順に `add_asset_dir` へ渡す | `"/tmp/bgm"` が 1 件だけ登録される | I2, I3 |
| 2 件登録された状態から 1 件目を `remove_asset_dir` で削除 | 2 件目のみが残り、他カテゴリは変化しない | I4 |
| `save_asset_dirs` 後に `config.toml` を再読込 | 保存した複数ディレクトリ配列がそのまま復元される | I5 |
| 2 つのディレクトリに各 1 曲と同一パスの重複を含む構成でスキャン | 合計 2 件が返り重複しない | I6 |

## 受けいれ条件

- A1: 設定モーダルを開いたとき、左サイドバーの `settings-nav-recording` と `settings-nav-assets` により `Recording` タブと `Assets` タブを切り替えられる。
- A2: `Recording` タブで録音ターゲット選択、インラインパス入力、`"Browse..."` ボタン、リセット、および保存が従来どおり動作し、`config.toml` へ永続化される。
- A3: `Assets` タブで `+ Add Folder`（OS フォルダピッカー）またはテキスト入力から複数の読み込みディレクトリを追加でき、`Remove` ボタンで任意のディレクトリを削除できる。
- A4: ディレクトリの追加または削除を行うと即座に `config.toml` へ保存され、`AudioAssetCatalog` が再スキャンされてアセット一覧へ反映される。
- A5: タブ切替、複数ディレクトリの追加、削除、重複排除、正規化、`config.toml` 永続化、および複数ディレクトリからの `AudioAssetCatalog` スキャンを検証する単体テストおよび GUI テストがすべて通過し、スキップされるテストが 0 件である。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0128_i<番号>_<内容>` および `adr0128_a<番号>_<内容>` とする。

- `crates/voxid/src/edit.rs`（単体テスト）:
  - `adr0128_i2_add_asset_dir_normalizes_and_rejects_invalid_paths`: 末尾スラッシュ除去、`\` 正規化、および空文字、NUL、`..` の拒否を検証する。
  - `adr0128_i3_add_asset_dir_deduplicates_normalized_paths`: 同一ディレクトリの重複追加が 1 件に抑えられることを検証する。
  - `adr0128_i4_remove_asset_dir_preserves_other_categories_and_order`: 指定ディレクトリ削除時に他カテゴリと残余順序が保たれることを検証する。
- `crates/voxid/src/asset_catalog.rs`（単体テスト）:
  - `adr0128_i6_scan_multiple_asset_dirs_and_deduplicates`: 複数の `bgm` / `sfx` / `recorded` ディレクトリから全ファイルが収集され、重複パスが統合されることを検証する。
- `crates/voxid-gui/src/bridge.rs` および `crates/voxid-gui/src/app.rs`（結合および GUI テスト）:
  - `adr0128_i1_a1_settings_sidebar_switches_between_recording_and_assets`: `settings-nav-recording` と `settings-nav-assets` によるタブ切替とペイン表示を検証する。
  - `adr0128_a2_recording_tab_persists_target_and_output_dir`: `Recording` タブでのターゲット選択、パス保存、およびリセットが `config.toml` へ反映されることを検証する。
  - `adr0128_i5_a3_a4_assets_tab_add_remove_persists_and_rescans`: `Assets` タブで複数ディレクトリの追加（テキスト入力およびピッカー結果反映）と削除を行った際に `config.toml` へ即時永続化され、`asset_catalog` が再スキャンされることを検証する。

## トレードオフ

`AudioAssetDirsConfig` のカテゴリ別構造（`bgm`、`sfx`、`recorded`）を維持したため、既存の `config.toml` や `AudioAssetCatalog`、および外部ドロップの保存先解決（[ADR 0020](0020-external-file-drop-copy-to-assets.md)）を壊さずに済む。
一方で、UI 側にはカテゴリ切替の 1 ステップが増えるが、アセットブラウザのカテゴリフィルタ（BGM / SFX / Recorded）と直接対応するため、利用者がどの種別として読み込まれるかを誤解しにくい利点がある。

## 参考文献

- [ADR 0019: Audio Asset Browser and Drag-to-Input](0019-audio-asset-browser-and-drag-to-input.md)
- [ADR 0020: 外部ファイルドロップのアセット取り込み](0020-external-file-drop-copy-to-assets.md)
- [ADR 0026: Audio Recording and Output Directory](0026-audio-recording-and-output-directory.md)
- [ADR 0070: 録音済み音声のアセット自動登録](0070-register-recorded-audio-into-assets.md)
- [ADR 0074: 録音ターゲットのフィルタと表示名](0074-recording-target-filter-and-display-names.md)
