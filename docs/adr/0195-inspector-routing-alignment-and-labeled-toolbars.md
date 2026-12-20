# ADR 0195: インスペクタ出力ルーティング行の縦揃えとラベル付きツールバーの整理

Status: superseded {"changes":[{"part":"実装すること / 3. 波形ツールバーの 2 段構成とラベル明確化, 実装すること / 4. ノードエディタツールバーの 2 段構成とラベル明確化, I2, I3","by":["docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md"]},{"part":"実装すること / 1. および 2. (固定列ルーティング行幅 40/44/30 px と単一行配置および min_w(px(36.0))), 型とデータ構造 (ROUTE_TOGGLE_COL_W, ROUTE_TAP_COL_W, ROUTE_STEP_COL_W), 不変条件 / I1 (固定列幅前提)","by":["docs/adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md"]}],"depends":["docs/adr/0056-wcag-target-size-typography-and-se-filter-layout.md","docs/adr/0082-top-bar-buf-and-show-voice-layout.md","docs/adr/0144-waveform-zoom-and-node-editor-reset-button.md","docs/adr/0151-unify-zoom-controls-between-waveform-and-node-editor.md","docs/adr/0165-high-resolution-waveform-zoom-and-detail.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md"]}

## 文脈

現在の `voxid-gui` には、操作列の縦揃えの崩れ、意味を判別しにくい略称や無ラベルのツールバー、および現在値表示と見分けにくいリセットボタンという 3 つの UI レイアウト上の課題がある。
いずれも機能や音声処理には問題がないものの、情報密度の高い編集画面で操作対象を即座に識別し誤操作を防ぐうえで障壁となっている。

第 1 に、左サイドバー下部のインスペクタ内にある `Route to Virtual Outputs:` 領域では、出力デバイス名が長い行や未接続の行で操作ボタンの位置が左右にずれる。
デバイス名要素に伸縮と省略の指定がなく、右側の操作ボタン群にも縮小禁止や固定列幅がないため、`FOSTEX USB AUDIO HP-A4` のような長い出力名では `+3` ボタンがサイドバー右端からはみ出してクリップされる。
さらに、未接続行では `Pre` / `Post`、`-3`、`+3` が描画されないため、接続済み行と未接続行のあいだで `ON` / `OFF` ボタンの水平位置すら揃わない。

第 2 に、波形ツールバーは性質の異なる 5 つの操作グループを単一の折り返し行へ混在させており、各グループの役割が見た目から判別しにくい。
スコープ切替と時間幅切替にはグループラベルがなく、水平時間ズームは `"T:"`、垂直振幅ズームは `"V:"`、バッファプリセットは `"Buf:"` という短い略称に留まっている。
加えて、`render_zoom_controls` が現在倍率表示（例: `"100%"`）のすぐ右に同じ `"100%"` ラベルのリセットボタンを並べるため、どちらが現在値でどちらがリセット操作かを瞬時に区別しにくい。

第 3 に、ノードエディタ上部のサブツールバーは、左側へ 14 種の DSP ノード追加ボタンと `Group` ボタンを無ラベルで並べ、右側へ配線解除、グループ化、削除、履歴操作、自動整列、チェーン入出力、およびズーム操作を一塊にして押し込んでいる。
そのため、各操作群の区切りや `Export` / `Import` がポータブルチェーン TOML を扱う機能であることが伝わらず、右端の狭い領域に追いやられたズーム操作群が `[- 73% +]` の下段へ `[100%]` だけを落とす不格好な 2 段折り返しを起こす。

そこで本 ADR では、[ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) で導入した UI パーツカタログ（`ui/controls.rs` および `ui/catalog.rs`）を通じて共通部品とカタログ検証を整備したうえで、インスペクタ出力ルーティング行、波形ツールバー、およびノードエディタツールバーの 3 箇所を一貫した設計へ修正する。

## 調査した事項

`main`（コミット `7f10ab8`）の `crates/voxid-gui/src/`、既存 ADR、仕様書、および関連テストを調査し、以下の事実を確認した。

### 1. インスペクタの出力ルーティング行（`crates/voxid-gui/src/app/views/inspector.rs`）

左サイドバー全体は [crates/voxid-gui/src/app/views/sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L790) で幅 `330.0` px に固定されている。
`render_inspector`（[crates/voxid-gui/src/app/views/inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L155-L1587)）の `inspector-scroll` は `.p_2()`（左右各 `8.0` px）の余白と `.overflow_y_scroll()` を持つため、内部コンテンツが利用できる最大幅は約 `314.0` px（スクロールバー表示時はさらに狭い）に制限される。

入力チャンネル選択時の `Route to Virtual Outputs:` 節（[641〜809 行目](../../crates/voxid-gui/src/app/views/inspector.rs#L641-L809)）では、出力一覧が空のとき（656〜686 行目）に `"No virtual or physical output targets yet."` と `insp-sends-add-out` ボタンを描画し、出力一覧が非空のときに出力デバイスごとの行を `.flex().items_center().justify_between().gap_1()`（699〜703 行目）で構築している。

各行の左側にある出力名 `div()`（704〜713 行目）は `.text_xs()` と文字色だけを指定しており、同じサイドバー内のグループ名が [sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L222-L250) で採用している `.flex_1().min_w(px(0.0))`、`.truncate()`、および `with_truncated_tooltip` を備えていない。
`with_truncated_tooltip`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L231-L275)）は、`el: gpui::Stateful<gpui::Div>` に対して `.relative()`、幅計測用の `inset_0().size_full()` キャンバス、および `.on_hover(...)` を直接付与する仕様であり、`cx: &mut Context<VoxidApp>` を受け取る。
したがって、汎用部品側（`ui/controls.rs`）は `crate::app` への逆輸入禁止規則（[ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)）のため `with_truncated_tooltip` を呼び出せず、呼び出し側が `Stateful<Div>` へ `with_truncated_tooltip` を適用した要素を渡す構造が必要となる。

右側の操作ボタン群 `div()`（715〜718 行目）は `.flex().items_center().gap_1()` だけで `.flex_shrink_0()` を持たない。
また、`in-route-{cid}-{bus_idx}`（`"ON"` / `"OFF"`、720〜730 行目）に続いて `.when(connected, ...)`（732〜806 行目）の条件分岐内で `in-tap-{cid}-{bus_idx}`（`"Pre"` / `"Post"`）、`in-send-m-{cid}-{bus_idx}`（`"-3"`）、および `in-send-p-{cid}-{bus_idx}`（`"+3"`）をマウントするため、未接続行には右側 3 列の要素自体が存在しない。

なお、出力チャンネル選択時の `Connected Inputs (Routing):` 節（[821〜948 行目](../../crates/voxid-gui/src/app/views/inspector.rs#L821-L948)）にも類似の `out-route-*` と条件付き `out-tap-*` の行構造が存在し、その直後の `Sidechain Ducking:` 節は [950〜1413 行目](../../crates/voxid-gui/src/app/views/inspector.rs#L950-L1413)、`Group Inspector` 節は [1414〜1531 行目](../../crates/voxid-gui/src/app/views/inspector.rs#L1414-L1531) に配置されている。

### 2. 波形ツールバー（`crates/voxid-gui/src/app/views/waveform.rs`）

`waveform-toolbar`（[crates/voxid-gui/src/app/views/waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1155-L1428)）は `.w_full().min_h(px(40.0)).flex_shrink_0().px_3().py_1()` のコンテナに `.flex().flex_wrap().items_center().justify_between().gap_x_2().gap_y_1()` を適用し、1 行の中に 5 つの操作群を直接並べている。

5 つの操作群の内訳は、スコープ切替（`waveform-enabled-only`、`scope-all`、`scope-selected`、1173〜1216 行目、ラベルなし）、時間幅とフリーズ（`tb-100ms`、`tb-250ms`、`tb-500ms`、`tb-2s`、`tb-10s`、`freeze-toggle`、1219〜1287 行目、ラベルなし）、時間ズーム（`"T:"`、`render_zoom_controls`、および `waveform-time-window-readout`、1290〜1339 行目）、垂直振幅ズーム（`"V:"` と `render_zoom_controls`、1342〜1379 行目）、および `!is_browser_demo` 時のバッファプリセット（`waveform-buffer-presets`、`"Buf:"`、および `buffer-preset-{64,128,256,512}`、1381〜1428 行目）である。

### 3. ノードエディタツールバー（`crates/voxid-gui/src/node_editor/render.rs`）

ノードエディタのサブツールバーは `add_bar`（[272〜318 行目](../../crates/voxid-gui/src/node_editor/render.rs#L272-L318)）と `sub_toolbar`（[326〜441 行目](../../crates/voxid-gui/src/node_editor/render.rs#L326-L441)）で構成され、`.px_3().py_1().border_b_1().bg(rgb(BG_PANEL)).flex().items_center().justify_between().gap_2()` の単一行に左右を並べる。
左側の `add_bar`（`.flex().items_center().gap_1().flex_wrap()`）には、14 種の DSP ノード追加ボタン（`add-node-{slug}`）と `add-empty-group`（`"Group"`）をラベルなしで並べる。

右側のコンテナ（339〜440 行目、`.flex().items_center().gap_1()`）には、条件付きの `cancel-wire`（`"Cancel Wire"`）、`group-selected-nodes`（`"Group ({N})"`）、`delete-graph-sel`（`"Delete"`）、`graph-undo`（`"Undo"`）、`graph-redo`（`"Redo"`）、`auto-align`（`"Auto Align"`）、`.px(px(6.0))` へ狭めた `chain-export-open`（`"Export"`）と `chain-import-open`（`"Import"`）、およびズーム操作群をラベルなしで直列配置している。
このうち `.debug_selector(...)` が付与されているのは `add-node-*`（298 行目）、`add-empty-group`（313 行目）、`chain-export-open`（400 行目）、`chain-import-open`（409 行目）、および `render_zoom_controls` 内の 4 要素のみであり、`cancel-wire`、`group-selected-nodes`、`delete-graph-sel`、`graph-undo`、`graph-redo`、`auto-align`（343〜396 行目）、および `sub_toolbar` 自体には `.debug_selector(...)` が存在しない。

また、415 行目のズーム操作群は `crate::app::render_zoom_controls` 経由で呼ばれている。
[crates/voxid-gui/src/ui/mod.rs](../../crates/voxid-gui/src/ui/mod.rs#L29) はすでに `render_zoom_controls` を公開しているため、`crate::ui::controls::render_zoom_controls` を直接参照すれば [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の逆輸入排除方針とも整合する。

### 4. 共通コントロール、配色トークン、カタログ、および既存 ADR・テスト

[crates/voxid-gui/src/ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L755-L819) の `render_zoom_controls` は、810 行目でリセットボタンを `pill_button(ids.reset, "100%", false)` として構築している。
倍率ラベル（784〜794 行目）は `.flex_shrink_0().min_w(px(36.0)).font_family("Menlo").text_xs().text_center()` を指定しており、拡大縮小ボタンは `pill_icon_button`（最小高さ `PRIMARY_ACTION_MIN_HEIGHT_PX = 28.0` px）で構築され、コンテナの `.items_center()`（767 行目）によって垂直方向の中央（`bounds.center().y`）で揃う。

一方、`toggle_button`（[ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L488-L516)）は `FONT_SIZE_MD_PX`（`14.0` px）と `SPACE_SM_PX`（`8.0` px）の左右パディングを適用するうえ、`ControlVisualKind::SmallToggle { active: bool }` の `active: true` 状態（183〜200 行目）は `ACCENT_BLUE`（`0x3b82f6`）背景に `TEXT_ON_ACCENT`（`0xffffff`）を描画するため WCAG コントラスト比が `3.68:1` にとどまる（[ADR 0179](0179-ui-control-hover-and-active-feedback.md)）。
これに対し、`ButtonVariant::Primary`（`ControlVisualKind::Selected`）は `BG_SELECTED`（`0x1d4ed8`）・`BG_SELECTED_HOVER`（`0x2563eb`）・`BG_SELECTED_ACTIVE`（`0x1e40af`）対 `TEXT_ON_ACCENT` でそれぞれ `6.70:1`、`5.17:1`、`8.72:1` を満たし、`ButtonVariant::Secondary`（`ControlVisualKind::Secondary`）も `BG_CARD`・`BG_CONTROL_HOVER`・`BG_CONTROL_ACTIVE` 対 `TEXT_PRIMARY` で `12.87:1`、`10.96:1`、`13.83:1` を満たす。

[crates/voxid-gui/src/ui/catalog.rs](../../crates/voxid-gui/src/ui/catalog.rs#L340-L538) の `DEFAULT_CATALOG_ENTRIES` は `Controls` 層にボタン群、トグル群、および `StatusBadge` を登録しているが、ツールバーグループ部品、固定列ルーティング行部品、および `render_zoom_controls` のエントリはまだ登録されていない。

既存文書では、[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md)（`Status: accepted`）、[ADR 0151](0151-unify-zoom-controls-between-waveform-and-node-editor.md)（`Status: accepted`）、[ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md)（`Status: accepted`）、[ADR 0082](0082-top-bar-buf-and-show-voice-layout.md)（`Status: superseded` で `ADR 0096` による置換記録あり）、および [docs/specifications.md](../specifications.md#L332-L337)（332 行目と 337 行目）が `"100%"`、`"T:"`、`"V:"`、および `"Buf:"` 表記を前提としている。

既存テストでは、次の 6 ファイルが本 ADR の変更箇所を直接または構造的に検査している。

- [adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs#L73-L91): `controls.rs` 内のリテラル `pill_button(ids.reset, "100%", false)` を検査している。
- [adr0151_unify_zoom_controls.rs](../../crates/voxid-gui/tests/adr0151_unify_zoom_controls.rs#L58-L307): `render_zoom_controls` の存在、`.cursor_pointer()` と `cx.stop_propagation()` の各 3 箇所、波形とノードエディタ間のボタン寸法一致、倍率変更時のラベル幅と X 座標不変性、およびクリック操作を検査している。
- [adr0165_waveform_zoom_separation.rs](../../crates/voxid-gui/tests/adr0165_waveform_zoom_separation.rs#L77-L320): 波形ツールバー上の `tb-*`、`waveform-time-zoom-*`、`waveform-time-window-readout`、および `waveform-zoom-*` の存在とクリック操作を検査している。
- [adr0082_top_bar_and_waveform_buffer_layout.rs](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs#L69-L423): `render_top_bar` に `"Buf:"` が含まれないこと、`render_center_pane`（107〜118 行目）に `waveform-buffer-presets`、`buffer-preset-`、および `flex_shrink_0` が含まれること、ならびに `680x720` 狭幅折り返し（376〜423 行目）を検査している。
- [adr0071_enabled_only_waveform_toolbar.rs](../../crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs#L61-L282): `render_center_pane` 内の `waveform-enabled-only`、`flex_wrap`、`flex_shrink_0`、および `680x720` 狭幅折り返しを検査している。
- [adr0178_ui_catalog.rs](../../crates/voxid-gui/tests/adr0178_ui_catalog.rs#L47-L320): `DEFAULT_CATALOG_ENTRIES` 全件の WCAG AA（`4.5:1` 以上）、[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) 最小ターゲットサイズ（`24.0` px 以上）、`1360x860` と `960x640` での描画境界、および `ui/` と `node_editor/` の `crate::app` 逆輸入禁止を検査している。

## 実装すること

### 1. `ui/controls.rs` の共通パーツ追加と `ui/catalog.rs` への登録

[crates/voxid-gui/src/ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs) に、ラベル付きツールバー構成、固定列ルーティング行、および改善したズーム操作を提供する共通ビルダーと定数を追加し、[crates/voxid-gui/src/ui/mod.rs](../../crates/voxid-gui/src/ui/mod.rs) から再エクスポートする。

- **ラベル付きツールバー部品（`labeled_toolbar_row`、`toolbar_group`、`toolbar_divider`）**:
  `labeled_toolbar_row()` は `.w_full().flex().flex_wrap().items_center().gap_x_3().gap_y_1()` の横並び行コンテナを返す。
  `toolbar_group(label: &'static str, content: impl IntoElement)` は `.max_w_full().flex().flex_wrap().items_center().gap_1()` のコンテナの先頭に、`.flex_shrink_0().whitespace_nowrap().text_xs().text_color(rgb(TEXT_MUTED))` のセクションラベルを配置し、続けて `content` を配置する。
  短い操作群では内側の操作ボタン群が折り返さずセクションラベルと 1 つの塊として折り返し、`Add Node:` のような多ボタン群でも `max_w_full()` と `flex_wrap()` によりウィンドウ端でクリップせず自然に複数行へ折り返す。
  `toolbar_divider()` は `.w(px(1.0)).h(px(16.0)).bg(rgb(BORDER_SUBTLE)).flex_shrink_0()` の縦区切り線を返す。
- **固定列ルーティング行部品（`aligned_route_row`、`aligned_route_header`、`route_column_toggle`）**:
  ルーティング行の右側操作列幅と列間ギャップを定数 `ROUTE_TOGGLE_COL_W = 40.0`、`ROUTE_TAP_COL_W = 44.0`、`ROUTE_STEP_COL_W = 30.0`、および `ROUTE_COL_GAP_PX = 4.0` として定義する。
  すべての列幅とスロット最小高さは [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の `WCAG_TARGET_MIN_PX`（`24.0` px）以上を満たす。
  `route_column_toggle` は [ADR 0179](0179-ui-control-hover-and-active-feedback.md) 準拠の `ButtonVariant::Primary`（`active == true` 時）または `ButtonVariant::Secondary`（`active == false` 時）を `control_visual_palette(variant.to_control_visual_kind())` で取得し、`palette.default` の背景色・枠線色・文字色と `apply_button_feedback(el, palette)` を適用する。
  そのうえで `.w(px(col_w)).min_w(px(col_w)).min_h(px(WCAG_TARGET_MIN_PX)).px(px(SPACE_XS_PX)).py(px(3.0)).rounded_sm().border_1().flex().items_center().justify_center().flex_shrink_0().text_xs().whitespace_nowrap()` を設定し（`.border_1()` により [ADR 0179](0179-ui-control-hover-and-active-feedback.md) のホバー時 2 px ずれを防ぐ）、`"OFF"`（`40.0` px）、`"Post"`（`44.0` px）、および `"-3"` / `"+3"`（`30.0` px）が枠内で折り返しやクリップを起こさないようにする。
  列値が `None`（未接続）のスロットには同一幅の空スペーサ `div().w(px(col_w)).h(px(WCAG_TARGET_MIN_PX)).flex_shrink_0()` を描画し、行間の列位置を厳密に固定する。
  `aligned_route_row(row_id, label_el, controls_id, slots)` は左側スロットを `.flex_1().min_w_0().overflow_hidden()` とし、呼び出し側が構築して渡す `label_el`（省略表示と `with_truncated_tooltip` を含む要素）をそのまま格納する。
  右側操作列のコンテナには `.id(controls_id).debug_selector(...)` と `.flex().items_center().gap(px(ROUTE_COL_GAP_PX)).flex_shrink_0()` を設定し、未接続行でも操作列右端の境界を直接計測できるようにする。
  `aligned_route_header(left_label, toggle_label, tap_label, step_label)` は左側ラベルを `.flex_1().min_w_0().truncate()`、右側列見出しを `.flex().items_center().gap(px(ROUTE_COL_GAP_PX)).flex_shrink_0()` で並べ、`toggle_label` を `ROUTE_TOGGLE_COL_W`、`tap_label` を `ROUTE_TAP_COL_W`、`step_label` を `ROUTE_STEP_COL_W * 2.0 + ROUTE_COL_GAP_PX`（`64.0` px）の幅へ揃える。
- **`render_zoom_controls` のリセットボタン文言更新**:
  `render_zoom_controls`（[controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L810)）の `pill_button(ids.reset, "100%", false)` を `pill_button(ids.reset, "Reset 100%", false)` へ変更する。
  倍率ラベルの `.min_w(px(36.0)).font_family("Menlo").text_xs().text_center()`、[ADR 0151](0151-unify-zoom-controls-between-waveform-and-node-editor.md) の `.cursor_pointer()` と `cx.stop_propagation()`、および 8 つの既存 `debug_selector` ID はすべて維持する。

さらに、[crates/voxid-gui/src/ui/catalog.rs](../../crates/voxid-gui/src/ui/catalog.rs) の `DEFAULT_CATALOG_ENTRIES`（`CatalogLayer::Controls`）へ `toolbar-group`、`aligned-route-row`、および `zoom-controls` の 3 エントリを追加し、`UiCatalogView` の `render_controls_section(&self, cx: &mut Context<Self>)` にプレビューを描画する。
すべての新規エントリの `contrast_pairs` は WCAG 2.2 AA（`4.5:1` 以上）を満たすペア（`TEXT_MUTED / BG_PANEL` `7.24:1`、`TEXT_MUTED / BG_CARD` `6.52:1`、`PRIMARY_BUTTON_CONTRAST_PAIRS` `5.17:1`〜`8.72:1`、`SECONDARY_BUTTON_CONTRAST_PAIRS` `10.96:1`〜`13.83:1`）のみで構成し、`3.68:1` にとどまる `ControlVisualKind::SmallToggle { active: true }` の配色は使用しない。

| Catalog `id` | `title` | `states` | `min_target` | `contrast_pairs` |
| --- | --- | --- | --- | --- |
| `toolbar-group` | `"Labeled Toolbar Group"` | `&["Default", "Active", "Disabled", "LongText", "Narrow"]` | `Some(InteractiveButtonKind::PillButton)` | `TEXT_MUTED / BG_PANEL`（`7.24:1`）+ Primary / Secondary 状態ペア |
| `aligned-route-row` | `"Aligned Route Row"` | `&["Default", "Active", "Disabled", "LongText", "Narrow"]` | `Some(InteractiveButtonKind::SmallToggle)` | `TEXT_MUTED / BG_CARD`（`6.52:1`）+ Primary / Secondary 状態ペア |
| `zoom-controls` | `"Zoom Controls"` | `&["Default", "Active", "LongText", "Narrow"]` | `Some(InteractiveButtonKind::PillButton)` | `TEXT_MUTED / BG_PANEL`（`7.24:1`）+ Primary / Secondary 状態ペア |

### 2. インスペクタ `Route to Virtual Outputs:` の縦揃え修正（`inspector.rs`）

[crates/voxid-gui/src/app/views/inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L641-L809) の `Route to Virtual Outputs:` 節を `aligned_route_header` および `aligned_route_row` へ移行する。
なお、出力一覧が空の場合（656〜686 行目）の空状態表示と `insp-sends-add-out` ボタンは従来どおり維持し、`aligned_route_header` は描画しない。

出力一覧が空でない場合、各行の直上に `aligned_route_header("Output", "Send", "Tap", "dB")` による控えめな列見出し行を配置する。
右側列見出しは `ROUTE_TOGGLE_COL_W`（`40.0` px）・`ROUTE_TAP_COL_W`（`44.0` px）・`ROUTE_STEP_COL_W * 2.0 + ROUTE_COL_GAP_PX`（`64.0` px）の幅と `ROUTE_COL_GAP_PX`（`4.0` px）間隔で固定列と一致させる。

各出力行では、呼び出し側（`inspector.rs`）が左側の出力名要素を `div().id(label_id.clone()).debug_selector(move || dbg_label_id.clone()).w_full().min_w_0().text_xs().text_color(...).truncate().child(out_name.clone())` として構築し、[sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L222-L250) と同じ `with_truncated_tooltip(..., label_id, out_name, 12.0, Rc::clone(&self.tooltip_text_bounds_map), cx)` でラップして `aligned_route_row` の `label_el` 引数へ渡す。
ここで `label_id` は `format!("in-route-label-{}-{bus_idx}", cid.0)` とし、長い出力名が省略されたときだけホバーで完全名を提示する。

各行の右側操作クラスターには `controls_id` として `format!("in-route-controls-{}-{bus_idx}", cid.0)` を渡し、列 1 に `route_column_toggle(..., ROUTE_TOGGLE_COL_W)` による `in-route-{cid}-{bus_idx}`（`40.0` px）、列 2 に接続時のみ `in-tap-{cid}-{bus_idx}`（`44.0` px）、列 3 に接続時のみ `in-send-m-{cid}-{bus_idx}`（`30.0` px）、列 4 に接続時のみ `in-send-p-{cid}-{bus_idx}`（`30.0` px）を配置する（未接続時は列 2〜4 を `None` として同幅スペーサを描画する）。
これにより、右側操作列の合計幅は接続状態や出力名長にかかわらず常に `156.0` px（`40 + 4 + 44 + 4 + 30 + 4 + 30`）で一定となり、サイドバー幅 `330.0` px（`inspector-scroll` 内側約 `314.0` px）の内部に無理なく収まり、すべての `in-route-*` の X 座標と `in-route-controls-*` の右端が縦に揃う。

### 3. 波形ツールバーの 2 段構成とラベル明確化（`waveform.rs`）

[crates/voxid-gui/src/app/views/waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1155-L1428) の `waveform-toolbar` を `.flex().flex_col().gap_1()` の 2 段レイアウトへ変更し、`labeled_toolbar_row`、`toolbar_group`、およびグループ間の `toolbar_divider` を用いてグループ境界と役割を明示する。

- **上段（表示対象、時間範囲、およびバッファ設定）**:
  `toolbar_group("Channels:", ...)`（`waveform-enabled-only`、`scope-all`、`scope-selected`）→ `toolbar_divider()` → `toolbar_group("Range:", ...)`（`tb-100ms`、`tb-250ms`、`tb-500ms`、`tb-2s`、`tb-10s`、`freeze-toggle`）を配置し、`!is_browser_demo` のときのみ続けて `toolbar_divider()` → `toolbar_group("Buffer:", ...)`（`.id("waveform-buffer-presets").debug_selector(...)` 付き、`buffer-preset-64`、`buffer-preset-128`、`buffer-preset-256`、`buffer-preset-512`）を配置する。
- **下段（ズーム操作）**:
  `toolbar_group("Time Zoom:", ...)`（`render_zoom_controls` による `waveform-time-zoom-out`、`waveform-time-zoom-label`、`waveform-time-zoom-in`、`waveform-time-zoom-reset` と `waveform-time-window-readout`）→ `toolbar_divider()` → `toolbar_group("Amp Zoom:", ...)`（`render_zoom_controls` による `waveform-zoom-out`、`waveform-zoom-label`、`waveform-zoom-in`、`waveform-zoom-reset`）を配置する。

この変更により、従来の略称 `"T:"`、`"V:"`、および `"Buf:"` はそれぞれ `"Time Zoom:"`、`"Amp Zoom:"`、および `"Buffer:"` へ置き換えられ、無ラベルだったスコープ群と時間幅群にも `"Channels:"` と `"Range:"` の見出しが付く。
また、`waveform-toolbar`、`waveform-buffer-presets`、および各ボタンの既存 `debug_selector` ID と `.flex_shrink_0()` はすべて保持する。

### 4. ノードエディタツールバーの 2 段構成とラベル明確化（`node_editor/render.rs`）

[crates/voxid-gui/src/node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L326-L441) の `sub_toolbar` を `.id("node-editor-toolbar").debug_selector(|| "node-editor-toolbar".to_string()).px_3().py_1().border_b_1().border_color(rgb(BORDER_SUBTLE)).bg(rgb(BG_PANEL)).flex().flex_col().gap_1()` の 2 段レイアウトへ変更し、`crate::ui::controls` の `labeled_toolbar_row`、`toolbar_group`、`toolbar_divider`、および `render_zoom_controls` を使用する。
これにより、415 行目の `crate::app::render_zoom_controls` は `crate::ui::controls::render_zoom_controls` へ切り替わり、`node_editor` の逆輸入も解消される。

- **上段（ノードおよびグループ追加）**:
  `toolbar_group("Add Node:", ...)` に 14 種の DSP ノード追加ボタン（`add-node-{slug}`）を並べ、`toolbar_divider()` を挟んで `toolbar_group("Group:", ...)` に `add-empty-group`（`IconKind::Plus` アイコン付き、表示ラベル `"Group"`）を配置する。
- **下段（グラフ編集、入出力、およびズーム）**:
  `pending_from.is_some() || selected_count > 0 || has_graph_sel` のときのみ `toolbar_group("Selection:", ...)`（`cancel-wire`、`group-selected-nodes`、`delete-graph-sel`）と直後の `toolbar_divider()` を描画し、非選択かつ非配線中（3 条件すべて偽）のときは `Selection:` グループと区切り線を非表示とする。
  続いて `toolbar_group("History:", ...)`（`graph-undo`、`graph-redo`）→ `toolbar_divider()` → `toolbar_group("Layout:", ...)`（`auto-align`）→ `toolbar_divider()` → `toolbar_group("Chain:", ...)`（`chain-export-open`、`chain-import-open`）→ `toolbar_divider()` → `toolbar_group("Zoom:", ...)`（`render_zoom_controls` による `zoom-out`、`zoom-level-label`、`zoom-in`、`zoom-reset`）を配置する。

`chain-export-open` と `chain-import-open` に付いていた窮屈な `.px(px(6.0))` 上書きは削除し、`pill_button` の標準パディング（`SPACE_MD_PX = 12.0` px）へ戻す。
下段を全幅の独立行として確保することで、`Zoom:` グループが右端に押し詰められて `[- 73% +]` と `[Reset 100%]` に分断される 2 段折り返しを防ぐ。

あわせて、上段と下段の既存 `debug_selector` ID（14 種の `add-node-*`、`add-empty-group`、`chain-export-open`、`chain-import-open`、および 4 つの `zoom-*`）を保持したうえで、現在未付与の `cancel-wire`、`group-selected-nodes`、`delete-graph-sel`、`graph-undo`、`graph-redo`、および `auto-align`（[node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L344-L396)）にも各要素 ID と同名の `.debug_selector(...)` を付与する。

### 5. 既存 ADR・仕様書・既存テストの更新（実装 PR に含める変更）

本 ADR を実装する PR では、文言変更・ラベル変更・構造変更に伴い次の既存 ADR のステータス行、仕様書、および既存テストを同時に更新する。

- **[docs/adr/0144-waveform-zoom-and-node-editor-reset-button.md](0144-waveform-zoom-and-node-editor-reset-button.md)**（現在 `Status: accepted`）:
  `I4` のリセットボタン表記 `"100%"` を本 ADR の `"Reset 100%"` へ置換するため、`Status` 行を次の値へ更新する。
  `Status: superseded [{"part":"I4","by":["docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md"]}]`
- **[docs/adr/0151-unify-zoom-controls-between-waveform-and-node-editor.md](0151-unify-zoom-controls-between-waveform-and-node-editor.md)**（現在 `Status: accepted`）:
  `I1` のリセットボタン構成 `pill_button(..., "100%", false)` を `"Reset 100%"` へ置換するため、`Status` 行を次の値へ更新する。
  `Status: superseded [{"part":"I1","by":["docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md"]}]`
- **[docs/adr/0165-high-resolution-waveform-zoom-and-detail.md](0165-high-resolution-waveform-zoom-and-detail.md)**（現在 `Status: accepted`）:
  波形ツールバーのズーム接頭辞 `"T:"` / `"V:"` を `"Time Zoom:"` / `"Amp Zoom:"` へ置換するため、`Status` 行を次の値へ更新する。
  `Status: superseded [{"part":"実装すること / 受けいれ条件 (T: / V: 接頭辞)","by":["docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md"]}]`
- **[docs/adr/0082-top-bar-buf-and-show-voice-layout.md](0082-top-bar-buf-and-show-voice-layout.md)**（現在 `Status: superseded [{"part":"実装すること / 2. トップバーのステータス表示の左詰め配置と toggle-right-pane の左側移動 (top-bar-controls の justify_start), 型とデータ構造 (TopBarLayoutPlan.controls_justify_start)","by":["docs/adr/0096-top-bar-right-align-recording-transport.md"],"kind":"replace"}]`）:
  既存の [ADR 0096](0096-top-bar-right-align-recording-transport.md) の変更記録を保持したまま、`I1` の `"Buf:"` ラベルを `"Buffer:"` へ置換する要素を配列末尾へ追記する。
  `Status: superseded [{"part":"実装すること / 2. トップバーのステータス表示の左詰め配置と toggle-right-pane の左側移動 (top-bar-controls の justify_start), 型とデータ構造 (TopBarLayoutPlan.controls_justify_start)","by":["docs/adr/0096-top-bar-right-align-recording-transport.md"],"kind":"replace"},{"part":"I1","by":["docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md"]}]`
- **[docs/specifications.md](../specifications.md#L332-L337)**:
  332 行目の波形ツールバー記述（`Buf:` → `Buffer:`、`T:` → `Time Zoom:`、`V:` → `Amp Zoom:`、および `Channels:` / `Range:` を含む 2 段のラベル付きツールバー構成）と 337 行目のノードエディタズームツールバー記述（`"100%"` → `"Reset 100%"` 固定ラベルおよび 2 段のラベル付きツールバー構成）を最新化する。
- **既存テストの更新と回帰確認**:
  [adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs#L73-L91) の `I4` 検査（`"100%"`）を `"Reset 100%"` 検査へ更新して `adr0195_i4_*` へ引き継ぎ、[adr0151_unify_zoom_controls.rs](../../crates/voxid-gui/tests/adr0151_unify_zoom_controls.rs)、[adr0165_waveform_zoom_separation.rs](../../crates/voxid-gui/tests/adr0165_waveform_zoom_separation.rs)、[adr0082_top_bar_and_waveform_buffer_layout.rs](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs#L107-L118)、[adr0071_enabled_only_waveform_toolbar.rs](../../crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs)、および [adr0178_ui_catalog.rs](../../crates/voxid-gui/tests/adr0178_ui_catalog.rs) がすべてパスすることを確認する。

## 実装しないこと

- `Connected Inputs (Routing):`（[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L821-L948)）、`Sidechain Ducking:`（[950〜1413 行目](../../crates/voxid-gui/src/app/views/inspector.rs#L950-L1413)）、および `Group Inspector`（[1414〜1531 行目](../../crates/voxid-gui/src/app/views/inspector.rs#L1414-L1531)）の列レイアウト変更。
- `foley_editor` など波形ツールバーとノードエディタ以外の独立ズーム UI の変更。
- 波形ズーム（`0.25..=4.0` / `0.25..=8.0`）およびノードエディタズーム（`0.5..=2.0`）の倍率範囲、刻み幅、および永続化スキーマの変更。
- ツールバーおよびインスペクタにおける操作要素 ID（`debug_selector`）の改名や削除。

## 型とデータ構造

[crates/voxid-gui/src/ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs) に追加する定数、構造体、およびビルダー関数のシグネチャを以下に示す。

```rust
/// Fixed column widths and inter-column gap (px) for aligned inspector routing rows (ADR 0056 >= 24.0 px).
pub const ROUTE_TOGGLE_COL_W: f32 = 40.0;
pub const ROUTE_TAP_COL_W: f32 = 44.0;
pub const ROUTE_STEP_COL_W: f32 = 30.0;
pub const ROUTE_COL_GAP_PX: f32 = 4.0;

/// Horizontal wrapping row container for labeled toolbar groups.
pub fn labeled_toolbar_row() -> gpui::Div;

/// Labeled toolbar section pairing a muted `text_xs` non-wrapping label with `content`.
pub fn toolbar_group(label: &'static str, content: impl IntoElement) -> gpui::Div;

/// Subtle 1 px vertical separator between adjacent toolbar groups.
pub fn toolbar_divider() -> gpui::Div;

/// Slot widgets rendered inside an [`aligned_route_row`].
pub struct AlignedRouteSlots {
    pub toggle: gpui::AnyElement,
    pub tap: Option<gpui::AnyElement>,
    pub step_down: Option<gpui::AnyElement>,
    pub step_up: Option<gpui::AnyElement>,
}

/// Renders a fixed-column inspector routing header aligned to [`AlignedRouteSlots`].
pub fn aligned_route_header(
    left_label: &'static str,
    toggle_label: &'static str,
    tap_label: &'static str,
    step_label: &'static str,
) -> gpui::Div;

/// Renders a routing row placing caller-built `label_el` (with truncation/tooltip) and fixed-width right columns.
pub fn aligned_route_row(
    row_id: impl Into<SharedString>,
    label_el: impl IntoElement,
    controls_id: impl Into<SharedString>,
    slots: AlignedRouteSlots,
) -> gpui::Stateful<gpui::Div>;

/// Builds a compact `text_xs` `.border_1()` toggle using `ButtonVariant::Primary` / `Secondary` (`>= WCAG AA` & `>= 24.0 px`).
pub fn route_column_toggle(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    width_px: f32,
) -> gpui::Stateful<gpui::Div>;
```

## 不変条件

- `I1`: `Route to Virtual Outputs:` の各行は固定列幅（`ON` / `OFF` `40.0` px、`Pre` / `Post` `44.0` px、`-3` `30.0` px、`+3` `30.0` px、列間隔 `4.0` px、合計 `156.0` px、すべて高さ `>= 24.0` px）の右側操作列 `in-route-controls-{cid}-{bus_idx}` に `.flex_shrink_0()` を持ち、未接続行では `Pre` / `Post`、`-3`、および `+3` の位置に同幅のスペーサを描画するため、すべての行で `in-route-*` の X 座標と `in-route-controls-*` 右端が一致し、左側ラベル（`in-route-label-*`）と重ならず、`inspector-scroll` 右端を超えない。出力が 0 件のときは見出し行を描画せず `insp-sends-add-out` を提示する。
- `I2`: `waveform-toolbar` は上段に `Channels:`、`Range:`、および（`!is_browser_demo` 時のみ）`Buffer:`、下段に `Time Zoom:` および `Amp Zoom:` を持つ 2 段の `labeled_toolbar_row` で描画され、`CenterPaneMode::NodeEditor` では非表示、`"T:"`、`"V:"`、および `"Buf:"` の略称を含まず、既存の `debug_selector` ID（`waveform-enabled-only`、`scope-all`、`scope-selected`、`tb-*`、`freeze-toggle`、`waveform-time-zoom-*`、`waveform-time-window-readout`、`waveform-zoom-*`、`waveform-buffer-presets`、`buffer-preset-*`）をすべて保持する。
- `I3`: ノードエディタの `node-editor-toolbar` は上段に `Add Node:`（14 DSP ノード）と `Group:`（`add-empty-group`）、下段に条件付き `Selection:`（配線中・ノード選択・グラフ選択がいずれもないときは非表示）、`History:`、`Layout:`、`Chain:`（標準ピルパディング）、および `Zoom:` を持つ 2 段の `labeled_toolbar_row` で描画され、既存および新規の `debug_selector` ID（14 種の `add-node-*`、`add-empty-group`、`cancel-wire`、`group-selected-nodes`、`delete-graph-sel`、`graph-undo`、`graph-redo`、`auto-align`、`chain-export-open`、`chain-import-open`、`zoom-out`、`zoom-level-label`、`zoom-in`、`zoom-reset`）をすべて保持し、標準幅 `1360x860` で `Zoom:` 群の全要素が中心 Y 座標（`bounds.center().y`）差 `1e-3` px 未満の同一行に収まる。
- `I4`: `render_zoom_controls` のリセットボタン（`waveform-time-zoom-reset`、`waveform-zoom-reset`、および `zoom-reset`）は現在のズーム倍率にかかわらず常に固定ラベル `"Reset 100%"` を表示し、クリックで倍率を `1.0`（ノードエディタでは `graph_pan = (0.0, 0.0)` も）へ戻し、波形時間ズーム `25%..=800%`、波形振幅ズーム `25%..=400%`、およびノードエディタズーム `50%..=200%` の全域で各倍率ラベル幅の変動幅が `1e-3` px 未満かつリセットボタン X 座標の変動幅が `1e-3` px 未満である。
- `I5`: `ui/catalog.rs` の `DEFAULT_CATALOG_ENTRIES` に `toolbar-group`、`aligned-route-row`、および `zoom-controls` が登録され、すべてのコントラストペアが WCAG 2.2 AA（`4.5:1` 以上）を、すべてのターゲット種別が [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の最小寸法（`24.0` px 以上）を満たす。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 出力名 `"FOSTEX USB AUDIO HP-A4"` かつ接続済み行と、短い出力名かつ未接続行の混在 | 接続行と未接続行で `in-route-*` の X 座標差および `in-route-controls-*` 右端差が各 `1e-3` px 未満、`in-route-label-*` 右端が `in-route-controls-*` 左端以下、かつ `in-route-controls-*` 右端が `inspector-scroll` 右端以下 | I1 |
| 出力チャンネル 0 件（`outputs.is_empty()`）の入力インスペクタ | 列見出し行は描画されず、`"No virtual or physical output targets yet."` と `insp-sends-add-out` が表示される | I1 |
| `VoxidApp` の `Waveform2D` / `Split` 表示（標準 `1360x860` および狭幅 `960x640`、非 `BrowserDemo`） | `waveform-toolbar` が 2 段構成で `"Channels:"`、`"Range:"`、`"Buffer:"`、`"Time Zoom:"`、および `"Amp Zoom:"` を表示し、既存 `debug_selector` がすべて取得でき、`"T:"`・`"V:"`・`"Buf:"` を含まない | I2 |
| `Waveform2D` / `Split`（`RuntimeTarget::BrowserDemo`）および `CenterPaneMode::NodeEditor` | `BrowserDemo` では `waveform-buffer-presets` が非表示で他 4 グループのみ表示され、`NodeEditor` では `waveform-toolbar` 自体が非表示となる | I2 |
| バッファ切替進行中（`is_buffer_switch_in_progress() == true`）の波形ツールバー | `Buffer:` グループの `buffer-preset-{64,128,256,512}` が無効化スタイルで同位置かつ同ラベルに維持される | I2 |
| `NodeEditor` 非選択かつ非配線状態（`1360x860` および `960x640`） | `node-editor-toolbar` が 6 グループ（`Add Node:`、`Group:`、`History:`、`Layout:`、`Chain:`、`Zoom:`）のみを表示して `Selection:` を隠し、`1360x860` で `zoom-out`〜`zoom-reset` の `bounds.center().y` 差が `1e-3` px 未満 | I3 |
| `NodeEditor` 選択あり／配線中状態（`1360x860` および `960x640`） | `Selection:` グループを含めた 7 グループと `cancel-wire`・`group-selected-nodes`・`delete-graph-sel`・`graph-undo`・`graph-redo`・`auto-align` の各 `debug_selector` が取得でき、`1360x860` で `zoom-out`〜`zoom-reset` の `bounds.center().y` 差が `1e-3` px 未満 | I3 |
| 波形時間ズーム `{0.25, 0.75, 1.0, 8.0}`、波形振幅ズーム `{0.25, 0.75, 1.0, 4.0}`、ノードエディタズーム `{0.5, 0.73, 1.0, 2.0}` | 各リセットボタンの表示文言が `"Reset 100%"` であり、各群内で倍率ラベル幅の最大最小差が `1e-3` px 未満かつリセットボタン `origin.x` の最大最小差が `1e-3` px 未満、クリックで `1.0` に戻る | I4 |
| `UiCatalog::default_catalog()` および `UiCatalogView`（`1360x860` と `960x640`、`7` 状態切替） | `toolbar-group`、`aligned-route-row`、`zoom-controls` の境界が空でなく、`all_contrast_pairs_meet_aa()` と `all_targets_meet_adr0056()` が `true` | I5 |

## 受けいれ条件

- `A1`: `crates/voxid-gui` の GPUI テストで、長い出力デバイス名（`"FOSTEX USB AUDIO HP-A4"` 等）を含む接続済み行と未接続行を並べて描画した際に `in-route-*` の X 座標と `in-route-controls-*` 右端が一致し、`in-route-label-*` と重ならず、`inspector-scroll` 右端内に収まること、ならびに出力 0 件時の空状態表示を検証できる。
- `A2`: `crates/voxid-gui` の GPUI テストで、`Waveform2D` と `Split` の両モードにおいて `waveform-toolbar` が上段と下段の 2 段構造を持ち、`BrowserDemo`・`NodeEditor`・バッファ切替中の表示制御とすべての既存 `debug_selector` が機能することを検証できる。
- `A3`: `crates/voxid-gui` の GPUI テストで、`NodeEditor` モードにおいて非選択時（6 グループ、`Selection:` 非表示）と選択・配線時（7 グループ、`cancel-wire`・`group-selected-nodes`・`delete-graph-sel`・`graph-undo`・`graph-redo`・`auto-align` 含む）、`chain-export-open` / `chain-import-open`（標準ピルパディング）、および `zoom-*` が 2 段のラベル付き行に描画され、標準幅 `1360x860` でズーム操作群が `bounds.center().y` 差 `1e-3` px 未満の 1 行に収まることを検証できる。
- `A4`: `crates/voxid-gui` の GPUI テストおよびカタログテストで、`render_zoom_controls` の 3 箇所（時間ズーム `25%..=800%`、振幅ズーム `25%..=400%`、ノードエディタ `50%..=200%`）すべてにおいてリセットボタンが `"Reset 100%"` としてラベル幅不変・X 座標不変・リセット動作を満たし、`toolbar-group`、`aligned-route-row`、および `zoom-controls` が `--catalog` 契約検査に合格することを検証できる。
- `A5`: メンテナーが実機 GUI（通常ウィンドウおよび `voxid-gui --catalog`）を起動し、長いデバイス名を含むインスペクタ、波形ツールバー、およびノードエディタツールバーの視認性と縦揃え崩れやボタン切れがないことを目視で確認する。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0195_i<番号>_<内容>` および `adr0195_a<番号>_<内容>` とする。

既存の [crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs#L73-L91) にある `adr0144_i4_a1_a4_waveform_and_node_editor_zoom_controls` は `render_zoom_controls` のリセットボタン表記が `"100%"` であることを検査しているため、本 ADR 実装時に該当構造検査を `"Reset 100%"` へ更新し、`adr0195_i4_a4_zoom_reset_button_uses_explicit_reset_100_label` へ引き継ぐ（`adr0144` の `A1` と `A4` のクリック動作検証自体は維持する）。
あわせて、[adr0151_unify_zoom_controls.rs](../../crates/voxid-gui/tests/adr0151_unify_zoom_controls.rs)、[adr0165_waveform_zoom_separation.rs](../../crates/voxid-gui/tests/adr0165_waveform_zoom_separation.rs)、[adr0082_top_bar_and_waveform_buffer_layout.rs](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs)、[adr0071_enabled_only_waveform_toolbar.rs](../../crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs)、および [adr0178_ui_catalog.rs](../../crates/voxid-gui/tests/adr0178_ui_catalog.rs) を実行し、既存契約および逆輸入禁止の回帰がないことを検証する。

- `crates/voxid-gui/src/ui/controls.rs`（単体テスト）:
  - `adr0195_i1_route_column_widths_and_contrast_meet_wcag`: `ROUTE_TOGGLE_COL_W`、`ROUTE_TAP_COL_W`、および `ROUTE_STEP_COL_W` がすべて `WCAG_TARGET_MIN_PX`（`24.0` px）以上であること、ならびに `route_column_toggle` が用いる `ButtonVariant::Primary` / `Secondary` の全状態配色が WCAG AA（`4.5:1` 以上）を満たすことを検証する。
- `crates/voxid-gui/tests/adr0195_inspector_routing_and_toolbars.rs`（新規 GPUI 結合テスト）:
  - `adr0195_i1_a1_inspector_routing_rows_align_and_never_clip`: `"FOSTEX USB AUDIO HP-A4"` と短い出力名を接続済みと未接続の両状態で描画した際に `in-route-*` の X 座標一致、`in-route-controls-*` 右端一致、`in-route-label-*` と操作列の非重複、`inspector-scroll` 内収容、最小ターゲット寸法（`>= 24.0` px）を検証し、さらに出力 0 件時の空状態（`insp-sends-add-out` 表示）を検証する。
  - `adr0195_i2_a2_waveform_toolbar_two_row_labeled_layout`: `1360x860` と `960x640`、`Waveform2D` / `Split` / `NodeEditor`、`BrowserDemo`、およびバッファ切替進行中状態で `waveform-toolbar` の上段と下段の Y 座標分離、すべての既存 `debug_selector` 存在、および `"T:"`、`"V:"`、`"Buf:"` 非存在を検証する。
  - `adr0195_i3_a3_node_editor_toolbar_two_row_labeled_layout`: `NodeEditor` で `1360x860` と `960x640`、および非選択状態（6 グループ、`Selection:` 非表示）と選択・配線状態（7 グループ、`cancel-wire`、`group-selected-nodes`、`delete-graph-sel`、`graph-undo`、`graph-redo`、`auto-align` の各 `debug_selector` 存在）を描画し、上段と下段の分離、`zoom-out`〜`zoom-reset` の `1360x860` での `bounds.center().y` 差 `1e-3` px 未満、ならびに `chain-export-open` / `chain-import-open` の `.px(px(6.0))` 削除を検証する。
  - `adr0195_i4_a4_zoom_reset_button_uses_explicit_reset_100_label`: `render_zoom_controls` の `"Reset 100%"` ラベル、波形時間ズーム（`25%..=800%`）、波形振幅ズーム（`25%..=400%`）、およびノードエディタズーム（`50%..=200%`）における各ラベル幅不変性と各 `reset` ボタン X 座標不変性（各 `< 1e-3` px）、ならびにクリックによる `1.0` リセットを検証する。
  - `adr0195_i5_a4_catalog_registers_toolbar_route_and_zoom_entries`: `UiCatalog::default_catalog()` に `toolbar-group`、`aligned-route-row`、および `zoom-controls` が存在し、`UiCatalogView` が `1360x860` と `960x640` の双方で非空境界かつ WCAG AA / [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) を満たすことを検証する。
- 手動目視確認（`A5`）:
  - メンテナーが実機で `cargo run -p voxid-gui` および `cargo run -p voxid-gui -- --catalog` を起動し、長い出力名を持つインスペクタ行、波形ツールバー 2 段、ノードエディタツールバー 2 段、およびカタログ内の全状態プレビューに潰れや見切れがないことを確認する。

## トレードオフ

波形ツールバーとノードエディタツールバーを 1 段から 2 段へ改めることで、センターペインの縦方向の空間はツールバー 1 行分（約 30〜36 px）だけ減少する。
しかし、これまで無ラベルや 1 文字略称で分かりにくかった操作群に明確な見出しが付き、狭いウィンドウやノード選択時にも `Zoom:` 群や `Export` / `Import` が不自然に折り返されたり押し潰されたりしなくなる利点のほうが大きい。

また、インスペクタの `Route to Virtual Outputs:` で未接続行にも 3 つの空スペーサ列を確保するため、未接続行だけで見ると右側に余白が生じる。
それでも、接続済み行と未接続行の混在時に `ON` / `OFF` 列が縦一直線に揃い、接続を切り替えた瞬間に行の横位置が跳ねないため、ルーティング一覧の走査性と操作精度が大きく向上する。

## 参考文献

- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0082: トップバーの Buf 切替の波形ツールバー移動と左寄せ配置への整理](0082-top-bar-buf-and-show-voice-layout.md)
- [ADR 0144: 波形ペインの水平ズーム操作とノードエディタの 100% リセットボタンの明示化](0144-waveform-zoom-and-node-editor-reset-button.md)
- [ADR 0151: 波形ツールバーとノードエディタのズーム操作 UI の統一](0151-unify-zoom-controls-between-waveform-and-node-editor.md)
- [ADR 0165: 高解像度波形サブバケット描画と水平時間ズームおよび垂直振幅ズームの分離](0165-high-resolution-waveform-zoom-and-detail.md)
- [ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- [ADR 0179: UI コントロールのホバーとアクティブの視覚フィードバック統一](0179-ui-control-hover-and-active-feedback.md)
