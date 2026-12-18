# ADR 0137: 設定モーダルの水平オーバーフロー修正と空入力時の Add 操作の抑止

Status: proposed

## 文脈

[ADR 0128](0128-settings-modal-sidebar-and-asset-directories.md) により設定モーダル（`render_settings_panel`）が左サイドバーと右ペインの 2 ペイン構成となり、`Assets` タブから複数の読み込みディレクトリを追加および削除できるようになった。
しかし、現行の実装には 2 つの操作性および表示上の不具合が残っている。

1 つ目は、アセットディレクトリ入力欄が空または空白のみの状態で `Add` ボタンをクリックしたときにエラーが表示される点である。
入力欄のプレースホルダー表示中に `Add` を押すだけでも `invalid configuration: invalid assets.asset_dirs.bgm: asset directory must not be empty or whitespace-only` が表示されるため、利用者が意図せずエラー状態に入る。

2 つ目は、長いパスや長いエラーメッセージが表示されたときに、設定モーダル内の要素が右端からはみ出す点である。
モーダル全体の幅が `700.0` px に固定されているにもかかわらず、右ペインおよび内部のフレックス子要素に縮小と折り返しの制約がないため、`Recorded`、`Remove`、および `+ Add Folder` などのボタンがモーダル右端の外へ押し出されたり切り詰められたりする。

本 ADR では、空入力時の `Add` ボタンおよび Enter キー操作の振る舞いを整理し、設定モーダル全体のフレックスレイアウト制約を定めてすべての操作要素とエラー表示をモーダル枠内に収める。

## 調査した事項

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) および [crates/voxid-gui/tests/adr0128_gui_settings.rs](../../crates/voxid-gui/tests/adr0128_gui_settings.rs) を調査し、以下の事実を確認した。

- **`Add` ボタンの描画とクリック処理**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12875-L12881) の `render_settings_assets_tab` は、`self.asset_dir_input` の内容にかかわらず `settings-assets-add-path`（`"Add"`）を常に有効な `pill_button("settings-assets-add-path", "Add", true)` として描画し、クリック時に `this.add_asset_load_dir(&raw)` を呼んでいる。
- **Enter キー押下時の処理**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L3252-L3254) の `AssetTextField::AssetLoadDir` に対する `"enter"` 分岐は、`self.asset_dir_input` が空または空白のみでも `self.add_asset_load_dir(&raw)` を呼んでいる。
- **ディレクトリ追加の検証と既存テスト**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4877-L4905) の `add_asset_load_dir(&mut self, raw_dir: &str)` は `voxid::edit::add_asset_dir` を呼び、検証に失敗すると `self.asset_settings_error` を設定する。また、[crates/voxid-gui/tests/adr0128_gui_settings.rs](../../crates/voxid-gui/tests/adr0128_gui_settings.rs#L199) は `app.add_asset_load_dir("../bad")` によって `asset_settings_error` が設定されることを検証している。
- **無効ボタンの既存ヘルパー**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L13460-L13467) に `pill_button_disabled` が定義されており、`.opacity(0.5)` と落ち着いた配色でクリック不可のボタンを描画できる。
- **設定モーダルのルートとサイドバーの制約**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12904-L13001) の `render_settings_panel` はモーダル幅を `w(px(700.0))` とし、`sidebar` に `w(px(160.0))` を指定しているが `flex_shrink_0()` を持たない。さらに右ペインラッパー `div().flex_1().child(right_pane)` には `min_w(px(0.0))` と `overflow_hidden()` がない。
- **各タブ内の制約不足**: `render_settings_assets_tab`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12717-L12900)）および `render_settings_recording_tab`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12563-L12715)）では、`settings-pane-assets` と `settings-pane-recording`、`settings-assets-dir-input`、`recording-dir-input`、および `dir_list` 内のパス表示コンテナが `min_w(px(0.0))` と `overflow_hidden()` を持たない。エラー表示行にも `w_full().min_w(px(0.0))` がなく、アクションボタンやカテゴリボタン群にも `flex_shrink_0()` が指定されていない。

## 実装すること

### 1. 空入力時の `Add` ボタン無効化と Enter キー抑止

`render_settings_assets_tab` において、`self.asset_dir_input.trim().is_empty()` が真の間は `settings-assets-add-path`（`"Add"`）を `pill_button_disabled("settings-assets-add-path", "Add")` で描画し、クリックハンドラ（`.on_click`）を付与しない。
これにより、空または空白のみの状態で `Add` ボタンをクリックしても `add_asset_load_dir` は呼ばれず、`invalid configuration` エラーは表示されない。
`self.asset_dir_input.trim().is_empty()` が偽になったときのみ、従来どおり `pill_button("settings-assets-add-path", "Add", true)` とクリックハンドラを有効化する。
どちらの状態でも `.debug_selector(|| "settings-assets-add-path".to_string())` と `.flex_shrink_0()` は維持する。

`AssetTextField::AssetLoadDir` で `"enter"` キーが押されたときは、`raw.trim().is_empty()` が真であれば `add_asset_load_dir` を呼ばず no-op とする。
これにより、空入力のまま Enter キーを押してもエラーは設定されない。
一方で、`add_asset_load_dir(&mut self, raw_dir: &str)` 自体の `voxid::edit::add_asset_dir` による検証処理は維持するため、`"../bad"` のような非空の不正入力やテストからの直接呼び出しでは従来どおり `asset_settings_error` が設定される。

### 2. 設定モーダルの水平オーバーフロー防止

設定モーダル全体の幅 `w(px(700.0))` の内側に左右ペインとすべての操作要素を収めるため、次のレイアウト制約を適用する。

| 対象要素 | 適用する制約 | 目的 |
| --- | --- | --- |
| `sidebar`（`render_settings_panel`） | `.flex_shrink_0()` | サイドバー幅 `160.0` px の圧縮を防ぐ |
| 右ペインラッパー（`render_settings_panel`） | `.flex_1().min_w(px(0.0)).overflow_hidden()` | 右ペインがモーダル内の残り幅を超えて広がるのを防ぐ |
| `settings-pane-assets`、`settings-pane-recording` | `.min_w(px(0.0)).overflow_hidden()` | 各タブペインの最小幅による親の押し広げを防ぐ |
| `settings-assets-dir-input`、`recording-dir-input` | `.min_w(px(0.0)).overflow_hidden()` | 長い入力文字列が隣接ボタンを押し出すのを防ぐ |
| `dir_list` 各行のパス表示コンテナ | `.min_w(px(0.0)).overflow_hidden()` | 長いディレクトリパスが `Remove` ボタンを押し出すのを防ぐ |
| エラー表示行（`asset_settings_error`、`recording_settings_error`） | `.w_full().min_w(px(0.0))` | 長いエラー文言をペイン幅内で折り返し、横幅拡大を防ぐ |
| 操作ボタンおよびカテゴリボタン群 | `.flex_shrink_0()` | `BGM`、`SFX`、`Recorded`、`Remove`、`Add`、`+ Add Folder`、`Browse...`、`Reset Default`、および `Save` の潰れを防ぐ |

## 実装しないこと

- `voxid::edit::add_asset_dir` の空文字および空白拒否ルール自体の削除（`config.toml` 直接編集や非空不正入力の検証として維持する）。
- 設定モーダル幅 `w(px(700.0))` やウィンドウ全体への横スクロールバー追加による回避。
- `pill_button_container_scaled` への一律 `.flex_shrink_0()` 追加（設定モーダル以外の既存レイアウトへの意図しない影響を避けるため、対象ボタンへ明示的に指定する）。

## 不変条件

- I1: `self.asset_dir_input.trim().is_empty()` が真の間、`settings-assets-add-path` は無効状態で描画されてクリックしても `add_asset_load_dir` を呼ばず、`asset_settings_error` は `None` のまま保たれる。
- I2: `AssetTextField::AssetLoadDir` が選択された状態で `self.asset_dir_input.trim().is_empty()` が真のときに Enter キーを押しても、`add_asset_load_dir` は呼ばれず `asset_settings_error` は変化しない。
- I3: 非空の不正パス（例として `"../bad"`）を `add_asset_load_dir` または `Add` 操作へ渡したときは、従来どおり `asset_settings_error` にエラー文字列が設定される。
- I4: 100 文字を超える長いパスまたはエラーメッセージを設定モーダルの `Assets` タブまたは `Recording` タブへ与えて描画したとき、右ペインおよびその内部のすべてのボタンの描画領域の右端が設定モーダル本体の右端を超えない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `asset_dir_input = ""` または `"   "` で `Add` をクリック | no-op となり `asset_settings_error == None` | I1 |
| `asset_dir_input = "   "` で `AssetLoadDir` にて Enter を押下 | no-op となり `asset_settings_error == None` | I2 |
| `asset_dir_input = "../bad"` で `Add` をクリック | `asset_settings_error` が `Some(...)` になる | I3 |
| 120 文字のパスを登録し、長いエラーを表示してモーダルを描画 | すべてのボタンと右ペインの右端がモーダル右端以下に収まる | I4 |

## 受けいれ条件

- A1: `Settings -> Assets` で入力欄が空または空白のみのとき、`Add` ボタンが無効表示となり、クリックしてもエラーが表示されない。
- A2: `Settings -> Assets` で入力欄に空白以外のパスを入力したとき、`Add` ボタンが有効表示となり、クリックまたは Enter キーで追加できる。
- A3: `Settings -> Assets` で入力欄が空または空白のみのとき、Enter キーを押してもエラーが表示されない。
- A4: `Settings -> Assets` および `Settings -> Recording` で長いパスや長いエラーメッセージが表示されても、`Recorded`、`Remove`、`Add`、`+ Add Folder`、`Browse...`、`Reset Default`、および `Save` の各ボタンがモーダル右端からはみ出さず表示される。
- A5: 上記 A1 から A4 および既存の [ADR 0128](0128-settings-modal-sidebar-and-asset-directories.md) の GUI テストがすべて通過し、スキップされるテストが 0 件である。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0137_i<番号>_<内容>` および `adr0137_a<番号>_<内容>` とし、[crates/voxid-gui/tests/adr0128_gui_settings.rs](../../crates/voxid-gui/tests/adr0128_gui_settings.rs) または新規の `crates/voxid-gui/tests/adr0137_gui_settings_layout.rs` に追加する。

- `adr0137_i1_a1_empty_asset_dir_disables_add_button_without_error`: `asset_dir_input` が空および空白のみの状態で `settings-assets-add-path` をクリックしても `asset_settings_error` が `None` であり、`asset_dirs` が変化しないことを検証する。
- `adr0137_i2_a3_empty_asset_dir_enter_key_is_noop`: `AssetTextField::AssetLoadDir` 選択中に空および空白のみの状態で `"enter"` キーを送出しても `asset_settings_error` が `None` のままであることを検証する。
- `adr0137_i3_a2_non_empty_valid_and_invalid_asset_dir_still_works`: 空白以外の有効パスでは `Add` で追加でき、`"../bad"` では従来どおり `asset_settings_error` が設定されることを検証する。
- `adr0137_i4_a4_long_path_and_error_do_not_overflow_settings_modal`: 120 文字超のディレクトリパスおよび長いエラーメッセージを設定した状態で `Settings` モーダルを描画し、`settings-pane-assets`、`settings-pane-recording`、および各ボタンのレイアウト境界がモーダル本体（`w(px(700.0))`）の右端内に収まることを検証する。

## トレードオフ

空入力時に `Add` ボタンを非表示にするのではなく `pill_button_disabled` による無効表示としたため、ボタンの位置が入力の有無で動かずレイアウトが安定する。
一方で、入力欄が空のあいだはクリックでエラーメッセージを出して入力を促すことはできなくなるが、プレースホルダー文字列 `"Enter asset directory path..."` により入力が必要であることは明示されている。

水平オーバーフロー対策として `overflow_hidden()` と `min_w(px(0.0))` を採用したため、極端に長いディレクトリパスは右端でクリップされる。
しかし、ボタンやカテゴリ切替が画面外に押し出されて操作不能になる問題を防ぐ方が優先度が高く、エラーメッセージ自体は `w_full().min_w(px(0.0))` により折り返して全文を読めるため実用上の支障はない。

## 参考文献

- [ADR 0128: 設定モーダルの2ペイン構成とアセット読み込みディレクトリの複数指定](0128-settings-modal-sidebar-and-asset-directories.md)
