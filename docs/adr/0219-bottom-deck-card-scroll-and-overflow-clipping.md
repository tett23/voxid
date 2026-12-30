# ADR 0219: 下部デッキ各カードのボーダー内側クリッピング、縦スクロール、および狭幅二重スクロール防止

Status: superseded-pending [{"part":"実装すること / 1〜3 のスクロール領域と高さ配分","by":["docs/adr/0271-foley-playback-mode-and-bottom-deck-layout.md"]}]

## 文脈

現行の画面下部デッキ（`bottom-bgm-se-deck`）において、既定高さ（`deck_height_px = 148.0` px）または画面高さが小さい環境で表示すると、`SE Queues (0)` カード（`se-queues-card`）内の空状態案内行および `+ Add SE Queue` / `Open Assets` ボタンがカードの下ボーダーを突き抜け、下部デッキの下端で途中裁断されて操作不能になる不具合が発生している。

この崩れは、`se-queues-card` と共有枠ヘルパ `deck_card_container` に縦方向のオーバーフロー制御（`.overflow_y_scroll()`）および独立高カード用の高さ拘束（`.h_full()`）が欠如していることに起因する。
`bottom-bgm-se-deck` 自体は非狭幅時に `.h(px(effective_h)).flex_shrink_0().overflow_hidden()` で外枠を固定し裁断しているが、子である `se-queues-card` が `overflow: visible` のまま描画されるため、カード枠高を超過した子要素が角丸ボーダーの外へはみ出した上でデッキ最下端で切られてしまう。

また、起案中の [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) では画面下部デッキへ `foley-loops-card`（`render_foley_loops_card`）を追加し、`1120.0` px 以上の `ThreeColumns` 横並びと `920.0..1120.0` px の `TwoColumnsStackedLeft`（左列 `deck-left-stacked-col` に `bgm-deck-card` と `foley-loops-card` を縦積み）を導入する計画である。
したがって本 ADR では、既定の `deck_height_px = 148.0` px を維持したまま、`deck_card_container` および `deck-cards-grid` におけるクリッピング、カード内縦スクロール、および狭幅リフロー時の二重スクロール防止をレイアウトモードごとに一貫した契約として定める。

## 調査した事項

`main`（コミット `09dc0d3`）の `crates/voxid-gui/src/app/views/bgm_se.rs`、関連するレイアウトと UI 基盤コード、既存テスト（`adr0086`、`adr0199`、`adr0208`、`adr0209`、`adr0212`）、および起案中の [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md)、ならびに依存する GPUI 0.3.0 のソースコードを調査し、以下の事実を確認した。

### 1. `deck_card_container` と `se-queues-card` における突き抜けと裁断の原因

`crates/voxid-gui/src/app/views/bgm_se.rs:529-544` の `deck_card_container(id)` は、`bg(rgb(BG_CARD))`、`border_1()`、`border_color(rgb(BORDER_SUBTLE))`、`rounded_md()`、`px(px(10.0))`、`py(px(7.0))`、`flex().flex_col().gap(px(6.0))`、および `min_w(px(0.0)).min_h(px(0.0))` のみを設定しており、`.overflow_y_scroll()` も `.overflow_hidden()` も持たない。

`render_bgm_deck_card`（`bgm_se.rs:774-799`）は呼び出し側で個別に `.overflow_y_scroll()` を付与している一方、`render_se_queues_card`（`bgm_se.rs:922-937`）は `Self::deck_card_container("se-queues-card")` に `.drag_over::<DraggedAsset>(...)` と `.on_drop(...)` のみを繋いでおり、縦スクロールもオーバーフロークリッピングも一切持たない。
さらに `render_se_queues_card` の末尾（`bgm_se.rs:1503-1507`）は `two_columns` 時に `.flex_1().min_w(px(0.0))` のみを設定して `.h_full()` を明示せず、`!two_columns` 時は `.w_full().flex_shrink_0()` を設定している。

一方で、`render_bottom_bgm_se_deck_for_reflow`（`bgm_se.rs:1518-1596`）は、`deck_height_px`（`crates/voxid/src/config.rs:873-877` で既定 `DECK_HEIGHT_DEFAULT_PX = 148.0`、最小 `DECK_HEIGHT_MIN_PX = 96.0`、最大 `DECK_HEIGHT_MAX_PX = 320.0`）を `effective_panel_height`（`crates/voxid-gui/src/app/views/inspector.rs:6, 9, 134`：`MAIN_PANE_MIN_HEIGHT_PX = 120.0`、`PANE_DIVIDER_HEIGHT_PX = 24.0`）でクランプして `effective_h` を算出している。
非狭幅時（`!narrow`）の `bottom-bgm-se-deck` は `deck.h(px(effective_h)).flex_shrink_0().overflow_hidden()`（`bgm_se.rs:1594`）であり、`border_t_1()`（`1.0` px）と `py(px(DECK_OUTER_PADDING_Y_PX))`（上下計 `16.0` px、`bgm_se.rs:30, 1584, 1587`）を差し引いた `deck-cards-grid` の利用可能高さは `effective_h - 17.0` px（既定 `148.0` px 時は `131.0` px、最小 `96.0` px 時は `79.0` px）となる。
しかし、`two_columns` 時の `deck-cards-grid`（`bgm_se.rs:1554-1564`）は `.flex().flex_row().items_stretch().gap(px(DECK_COLUMN_GAP_PX)).flex_1().min_h(px(0.0))` であり、`.h_full()` と `.overflow_hidden()` を持たない。

ここで `se-queues-card` の `SeDeckContentState::NoQueues`（`queues.is_empty()` かつ `!self.se_panel_collapsed`）における高さ内訳を実コードから算出した。
カード自身の上下パディングとボーダー（`7.0 * 2 + 1.0 * 2 = 16.0` px）および子要素間の `gap(px(6.0))` × 3（`18.0` px）に加え、`se-queues-header`（`bgm_se.rs:835-920`、ボタン高さ `WCAG_TARGET_MIN_PX = 24.0` px）、`se-deck-disabled-reason`（`938-948` 行目、`text_xs()` 約 `16.0` px）、`se-pads-toolbar`（`1063-1198` 行目、`small_toggle` 高さ `>= 24.0` px、折り返し 2 行時は `>= 56.0` px）、および `se-deck-empty-no-queue`（`1212-1242` 行目、`py_1()` 上下計 `8.0` px ＋ 案内文約 `16.0` px ＋ `se-empty-add-queue` と `se-empty-open-assets` の高さ `>= 24.0` px ＋ 折り返し `gap_2` `8.0` px）が縦に積まれる。
その結果、ツールバーが 1 行に収まる幅でも合計要求高さは約 `140`〜`158` px、ツールバーや空状態ボタンが折り返す幅では約 `172`〜`206` px に達し、既定 `148.0` px における内側高さ `131.0` px を超過してカード下ボーダーを突き抜け、`bottom-bgm-se-deck` 下端で裁断される。

### 2. `se-pad-list` の内側スクロールと最小高さ時の潰れリスク

`SeDeckContentState::ButtonsVisible` 時（`bgm_se.rs:1300-1455`）の `se-pad-list`（`1301-1307` 行目）は、現在 `.w_full().flex_1().min_h(px(0.0)).overflow_y_scroll()` を持っている。
親の `se-queues-card` に `.h_full().min_h(px(0.0)).overflow_y_scroll()` を付与した場合、`se-pad-list` が `.flex_1().min_h(px(0.0)).overflow_y_scroll()` のままだと、最小高さ `96.0` px や複数キュー表示で `se-queues-header`、`se-queues-status-row`、および `se-pads-toolbar` が枠高を占めた際に `se-pad-list` の高さが `0.0` px まで縮小してパッド群が消えるほか、カード内と `se-pad-list` 内の二重スクロールが生じる。
なお、`crates/voxid-gui/tests/` 全件を検索した結果、`se-pad-list` に対してスクロール操作を行うテストはなく、`adr0086_bottom_deck_layout.rs:183, 320, 328, 334` および `adr0208_gui_se_pad_removal_and_empty_clip.rs:302` が `debug_bounds("se-pad-list")` の有無のみを検査していることを確認した。

### 3. GPUI 0.3.0 における `overflow_y_scroll()`、`drag_over`、`on_drop`、および `debug_bounds`

依存クレート `gpui-0.3.0`（`Cargo.lock:2033`）の実装を確認し、`overflow_y_scroll()` が以下のとおり動作することを確かめた。

- `div.rs:1581-1584`: `.overflow_y_scroll()` は `base_style.overflow.y = Some(Overflow::Scroll)` を設定する。
- `div.rs:2477-2479` および `style.rs:638-660`: `style.overflow_mask(bounds, window.rem_size())` がボーダー幅を差し引いた要素内側の `ContentMask` を返し、`window.with_content_mask(...)` によって子要素の描画がカードボーダー内側で確実にクリップされる。
- `div.rs:2480-2520, 2676-2709, 3455-3510`: `self.scroll_offset.is_some()` であるため `should_insert_hitbox` が常に `true` となり、`paint_debug_info`（`debug_bounds`）、`paint_mouse_listeners`（`drag_over::<DraggedAsset>` / `on_drop`）、および `paint_scroll_listener`（`ScrollEvent`）が同一の `hitbox` 上で競合せず共存する。実際、`bgm-deck-card`（`bgm_se.rs:774-789`）は既に `.overflow_y_scroll().drag_over::<DraggedAsset>(...).on_drop(...)` を併用し、`adr0209` および `adr0212` のテストが通過している。
- `style.rs:1219-1222`: `Overflow::Scroll` の Taffy ノードは自動最小サイズ `0` を持ち、子要素の超過分を親のスクロール領域へ寄与させない。

### 4. 狭幅リフロー（`narrow`）および `SingleColumn` における二重スクロール構造

`crates/voxid-gui/src/app/mod.rs:1056-1075` と `crates/voxid-gui/src/ui/tokens.rs:102` により、`viewport_w < 640.0` px（`SHELL_NARROW_REFLOW_BREAKPOINT_PX`）のとき `ReflowMode::SinglePane`（`narrow == true`）となり、`NarrowReflowPane::Deck` では `narrow-pane-body`（`.flex_1().min_h(px(0.0)).overflow_hidden()`、`mod.rs:900-910`）の直下に `bottom-bgm-se-deck` が配置される。
現行コードの `narrow == true` かつ `!deck_layout.two_columns` では、`bottom-bgm-se-deck`（`bgm_se.rs:1592`）と `deck-cards-grid`（`bgm_se.rs:1574`）の双方に `.overflow_y_scroll()` が付いており、さらに `bgm-deck-card`（`bgm_se.rs:775`）にも無条件の `.overflow_y_scroll()` が付いている。

また、`640.0 <= viewport_w < 920.0` px（例: `adr0086` の `760×800`）では `narrow == false` かつ `two_columns == false` となる。
このとき `bottom-bgm-se-deck` は固定/クランプ高 `effective_h` の `.overflow_hidden()` となり、`deck-cards-grid` が `.flex_1().min_h(px(0.0)).overflow_y_scroll()` としてカード列を縦スクロールさせるため、各カードに `.h_full()` や個別 `.overflow_y_scroll()` を付与するとカードごとに押し潰されて二重スクロールになる。

### 5. 起案中 [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) の 3 カード構成との整合点

起案中の [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md)（`129-138` 行目）は、`>= 1120.0` px の `ThreeColumns`（`bgm-deck-card` | `foley-loops-card` | `se-queues-card`）、`920.0..1120.0` px の `TwoColumnsStackedLeft`（左列コンテナ `deck-left-stacked-col` に `bgm-deck-card` と `foley-loops-card` を縦積み、右列に `se-queues-card`）、および `< 920.0` px の `SingleColumn` を導入し、さらに `foley-loops-card` 外枠へ無条件の `.overflow_y_scroll()` を指定する予定となっている。
左列 `deck-left-stacked-col` に 2 カードを縦積みする `TwoColumnsStackedLeft` で仮に各カードへ `.flex_1()` や個別 `.overflow_y_scroll()` を与えると、既定 `148.0` px 時でも 1 カードあたり `(131.0 - 8.0) / 2 = 61.5` px、最小 `96.0` px 時には `35.5` px しか残らず両方とも常にスクロール必須となり、また `deck-left-stacked-col` に `.h_full()` が無いと親の行高へ拘束されずスクロールが機能しない。
そのため、`TwoColumnsStackedLeft` では左列コンテナ `deck-left-stacked-col` 側へ `.h_full().min_h(px(0.0)).overflow_y_scroll()` を与えて単一スクロールを担わせ、左列内の `render_bgm_deck_card` と `render_foley_loops_card` は `internal_scroll = false`（`.w_full().flex_shrink_0()`）として自然な高さに展開させる設計が整合する。

## 実装すること

### 1. 共通カード枠 `deck_card_container` への条件付き縦スクロールとクリッピング統一

`crates/voxid-gui/src/app/views/bgm_se.rs:529-544` の `deck_card_container` を、`internal_scroll: bool` を受け取る構成へ改め、すべてのデッキカード（`bgm-deck-card`、`se-queues-card`、および [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) 統合後の `foley-loops-card`）が共通のクリッピングとスクロール規約に従うようにする。

- `internal_scroll == true`（`!narrow` かつ独立した高さを占める列カード: 現行 2 カラム `two_columns` の `bgm-deck-card` と `se-queues-card`、[ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) 統合後は `ThreeColumns` の 3 カードおよび `TwoColumnsStackedLeft` の右列 `se-queues-card`）の場合、`deck_card_container` は既存スタイルに加えて **`.h_full().overflow_y_scroll()`**（`min_h(px(0.0))` 維持）を適用する。これによりカード内容が `effective_h - 2.0 * DECK_OUTER_PADDING_Y_PX - 1.0` を超えても、ボーダー外側へ突き抜けずカード内で縦スクロールして全操作ボタンへ到達できる。
- `internal_scroll == false`（`narrow == true` の狭幅リフロー、`!two_columns` / `SingleColumn` の 1 列縦積み、および [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) 統合後の `TwoColumnsStackedLeft` 左列内に縦積みされる `bgm-deck-card` と `foley-loops-card`）の場合、`deck_card_container` は `.h_full()` および `.overflow_y_scroll()` を付けず、呼び出し側で `.w_full().flex_shrink_0()` を適用して自然な高さへ展開する。

あわせて、`render_bgm_deck_card`（`bgm_se.rs:775`）の個別 `.overflow_y_scroll()` 呼び出しを削除して `deck_card_container("bgm-deck-card", internal_scroll)` に統合し、`render_se_queues_card`（`bgm_se.rs:922, 1503-1507`）も `deck_card_container("se-queues-card", internal_scroll)` へ統一して、`two_columns` 時の `flex_1().min_w(px(0.0))` とあわせて `h_full()` / `overflow_y_scroll()` が有効になるようにする。
また、[ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) の `render_foley_loops_card` についても、無条件の `.overflow_y_scroll()` ではなく `internal_scroll: bool` を受け取って `deck_card_container("foley-loops-card", internal_scroll)` へ統合し、`ThreeColumns` 時のみ `internal_scroll = true`、`TwoColumnsStackedLeft` 左列、`SingleColumn`、および `narrow` 時は `internal_scroll = false`（`.w_full().flex_shrink_0()`）を適用する。
`drag_over::<DraggedAsset>` と `on_drop`、および `debug_selector` はすべてのモードでそのまま維持する。

### 2. `deck-cards-grid`、`deck-left-stacked-col`、および `bottom-bgm-se-deck` の高さ拘束と単一スクロール化

`crates/voxid-gui/src/app/views/bgm_se.rs:1553-1595` の `deck-cards-grid`、`bottom-bgm-se-deck`、および [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) の `TwoColumnsStackedLeft` 左列コンテナ `deck-left-stacked-col`（`.h_full()` 追加を含む）をレイアウトモードごとに次のとおり整備し、クリッピングの抜け穴と多重スクロールを解消する。

| レイアウト条件 | `bottom-bgm-se-deck` | `deck-cards-grid`（および列コンテナ） | 各カード（`deck_card_container`） |
| --- | --- | --- | --- |
| `!narrow` かつ `two_columns`（現行 2 列、または [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) の `ThreeColumns`） | `.flex().flex_col().h(px(effective_h)).flex_shrink_0().overflow_hidden()` | `.flex().flex_row().items_stretch().flex_1().min_h(px(0.0)).h_full().overflow_hidden()` | `internal_scroll = true`（`.h_full().overflow_y_scroll()`） |
| `!narrow` かつ `TwoColumnsStackedLeft`（[ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) の `920..1120` px） | `.flex().flex_col().h(px(effective_h)).flex_shrink_0().overflow_hidden()` | `.flex().flex_row().items_stretch().flex_1().min_h(px(0.0)).h_full().overflow_hidden()`。左列 `deck-left-stacked-col` へ `.h_full()` を追加し `.w(px(left_w)).flex_shrink_0().h_full().min_h(px(0.0)).flex().flex_col().gap(px(8.0)).overflow_y_scroll()` | 左列 2 カード（`render_bgm_deck_card` と `render_foley_loops_card`）は `internal_scroll = false`（`.w_full().flex_shrink_0()`）、右列 `se-queues-card` は `internal_scroll = true` |
| `!narrow` かつ 1 列（`640.0..920.0` px、`SingleColumn`） | `.flex().flex_col().h(px(effective_h)).flex_shrink_0().overflow_hidden()` | `.flex().flex_col().gap(px(8.0)).flex_1().min_h(px(0.0)).h_full().overflow_y_scroll()` | `internal_scroll = false`（`.w_full().flex_shrink_0()`） |
| `narrow == true`（`< 640.0` px、`SinglePane` リフロー） | `.flex().flex_col().flex_1().min_h(px(0.0)).overflow_y_scroll()` | `.w_full().flex_shrink_0().flex().flex_col().gap(px(8.0))`（`.overflow_y_scroll()` なし） | `internal_scroll = false`（`.w_full().flex_shrink_0()`） |

これにより、どの幅帯でも各カードまたは列の有効高さは非狭幅時に `effective_h - 2.0 * DECK_OUTER_PADDING_Y_PX - 1.0` へ正確に拘束され、かつスクロールコンテナが垂直方向に二重化しない。

### 3. `se-pad-list` の単一スクロール統合と空状態余白の最小調整

`crates/voxid-gui/src/app/views/bgm_se.rs:1301-1310` の `se-pad-list` から `.flex_1().min_h(px(0.0)).overflow_y_scroll()` を取り除き、`.w_full().flex_shrink_0().flex().flex_wrap().gap(px(5.0))` に統一する。
`se-queues-card` 自体が非狭幅複数カラム時に `.overflow_y_scroll()` を担い、狭幅および 1 列時は外側コンテナが縦スクロールを担うため、`se-pad-list` が最小高さ `96.0` px 下で `0.0` px に潰れる現象と、カード内二重スクロールを同時に防げる。

また、既定値 `DECK_HEIGHT_DEFAULT_PX = 148.0` px は波形およびノードエディタ領域を圧迫しないため変更しない。
代わりに補助調整として、`se-queues-card` の 3 つの空状態コンテナ（`se-deck-empty-no-queue` `bgm_se.rs:1221-1222`、`se-deck-empty-no-pads` `1252-1253` 行目、および `se-deck-empty-no-matches` `1279-1280` 行目）の `.py_1()` を削除し `.gap(px(6.0))` に抑えることで、既定 `148.0` px での初期表示時の可視量を増やしつつ、残余の超過分は `se-queues-card` 内の縦スクロールで完全に吸収する。

### 4. [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 増築防止チェックと既存 ADR の扱い

本 ADR は既存カードの描画コンテナ、オーバーフロークリップ、およびスクロール責任境界の是正のみを行い、ボタン、ラベル、メニュー項目、および設定項目を含む新規 UI 要素を **0 件** しか追加しない。
したがって、`UiRegionId::ALL`（8 リージョン）および `REGION_DENSITY_BUDGETS`（`BgmDeckHeader`、`SeQueuesHeader` を含む全リージョン）の予算は一切変更しない。

本提案 ADR の起案時点では既存のコミット済み ADR、仕様書、およびコードを変更しない。
本 ADR の実装 PR を作成する際、以下の予定表に従って既存 ADR のステータス行および [docs/specifications.md](../specifications.md#L309) を更新する（[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) および [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の要件はすべて維持するため変更しない）。

| 対象文書 | 現ステータスと箇所 | 実装 PR 時の更新内容 | 置換および更新対象 |
| --- | --- | --- | --- |
| [ADR 0086](0086-bottom-deck-two-column-mockup-layout.md) | `Status: accepted`（先行 ADR で `superseded` 済みの場合はその `changes` 配列） | `superseded` の `changes` 配列へ追記（`kind: "replace"`、`by: ["docs/adr/0219-bottom-deck-card-scroll-and-overflow-clipping.md"]`） | `実装すること / 1., 3-4.` の `bgm-deck-card` 無条件 `.overflow_y_scroll()`、`deck-cards-grid` の狭幅スクロール前提、および `se-pad-list` 個別の `.flex_1().min_h(px(0.0)).overflow_y_scroll()` を `deck_card_container` ベースの単一縦スクロールへ置換 |
| [ADR 0212](0212-restore-bgm-deck-transition-controls.md) | `Status: proposed`（実装順序により `accepted` / `accepted-pending` / `superseded`） | `superseded-pending` または `superseded`（`kind: "replace"`、`by: ["docs/adr/0219-bottom-deck-card-scroll-and-overflow-clipping.md"]`）を付与 | `実装すること / 1.4` および境界表の `bgm-deck-card` 外枠無条件 `.overflow_y_scroll()` 維持を、`deck_card_container("bgm-deck-card", internal_scroll)` による条件付き縦スクロールへ置換 |
| [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) | `Status: proposed`（実装順序により `accepted` / `accepted-pending` / `superseded`） | `superseded-pending` または `superseded`（`kind: "replace"`、`by: ["docs/adr/0219-bottom-deck-card-scroll-and-overflow-clipping.md"]`）を付与 | `実装すること / 4.2` の `Self::deck_card_container("foley-loops-card").overflow_y_scroll()` 無条件指定を `render_foley_loops_card` の `internal_scroll` 引数統合へ置換し、`TwoColumnsStackedLeft` 左列コンテナ `deck-left-stacked-col` の `.h_full()` を補完 |
| [docs/specifications.md](../specifications.md#L309) | 309 行目 | 「縦スクロール可能な SE パッドグリッド `se-pad-list`」を `se-queues-card`（非狭幅複数カラム時）または外側コンテナ（狭幅および 1 列時）の縦スクロール統合へ更新し、非狭幅横並びカードが `deck_card_container(..., true)` によるボーダー内側クリッピングとカード内縦スクロールを備え、狭幅および 1 列時は外側コンテナの単一縦スクロールへ委ねる旨を追記して本 ADR へリンク | 下部デッキ節の `se-pad-list` 記述およびカードクリッピングとスクロール責務の記述 |

## 実装しないこと

- `DECK_HEIGHT_DEFAULT_PX`（`148.0` px）および `DECK_HEIGHT_MIN_PX`（`96.0` px）の引き上げ（中央の波形およびノードエディタ表示領域を狭めないため）。
- 常時表示 UI コントロール、ボタン、折りたたみスイッチ、または専用スクロールバー装飾部品の新規追加。
- `narrow`（`< 640.0` px）または 1 列縦積み（`< 920.0` px）の個別カード内でのミニスクロール有効化（外側スクロールとの二重スクロール罠を防ぐため）。
- 提案段階における既存 ADR、仕様書、および実装コードの変更。

## 型とデータ構造

`crates/voxid-gui/src/app/views/bgm_se.rs` において変更するヘルパ関数のシグネチャおよびレイアウト責務は次のとおりである（設定型や公開状態のフィールド追加は行わない）。

```rust
// crates/voxid-gui/src/app/views/bgm_se.rs

impl VoxidApp {
    /// Shared rounded card container for `bgm-deck-card`, `se-queues-card`,
    /// and (after root ADR 0213) `foley-loops-card`.
    /// When `internal_scroll` is `true`, bounds the card height to its column slot
    /// (`.h_full()`) and enables border-clipped vertical scrolling (`.overflow_y_scroll()`).
    /// When `internal_scroll` is `false` (single-column / narrow reflow / stacked-left column),
    /// leaves overflow visible so the card expands to its natural height inside the outer scroller.
    pub(in crate::app) fn deck_card_container(
        id: &'static str,
        internal_scroll: bool,
    ) -> gpui::Stateful<gpui::Div>;
}
```

## 不変条件

- `I1`: 非狭幅の横並びレイアウト（現行 2 カラム `two_columns`、および [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) 統合後の `ThreeColumns` と `TwoColumnsStackedLeft` 右列）において、`deck-cards-grid` は `.h_full().overflow_hidden()` で高さ `effective_h - 2.0 * DECK_OUTER_PADDING_Y_PX - 1.0` に収まり、独立高を持つ各カード（`bgm-deck-card`、`se-queues-card`、および統合後の `foley-loops-card`）は `.h_full().min_h(px(0.0)).overflow_y_scroll()` を持つため、カード枠の `debug_bounds` 高さは `effective_h - 2.0 * DECK_OUTER_PADDING_Y_PX - 1.0` に収まり、内部コンテンツの高さがカード枠高を超えても描画がカード枠内へクリップされ、スクロール後に末尾要素が枠内（`card.top()..=card.bottom()`）へ収まる。
- `I2`: 既定デッキ高さ `DECK_HEIGHT_DEFAULT_PX`（`148.0` px）および最小デッキ高さ `DECK_HEIGHT_MIN_PX`（`96.0` px）下の `se-queues-card`（`NoQueues` の `se-empty-add-queue` と `se-empty-open-assets`、`NoSeButtons` の `se-empty-open-assets`、`NoFilterMatches` の `se-filter-reset`、および `ButtonsVisible` の `se-pad-*` と `se-oneshot-*`）および `bgm-deck-card`（`bgm-deck-play` と遷移 4 操作、および統合後の `foley-loops-card`）は、縦スクロール後に各操作ボタンの中心座標が親カード枠の内側（`card.top() ..= card.bottom()`）に入り、クリックが反応し、かつ `WCAG_TARGET_MIN_PX`（`24.0` px）以上かつ非重複で配置される。
- `I3`: [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) 統合後の中幅レイアウト（`920.0 <= available_width_px < 1120.0` px、`TwoColumnsStackedLeft`）では、左列コンテナ `deck-left-stacked-col` 自体が `.h_full().min_h(px(0.0)).overflow_y_scroll()` を持ち、内部の `render_bgm_deck_card` と `render_foley_loops_card` が `internal_scroll = false` の `.w_full().flex_shrink_0()` として縦積みされるため、左列内の各カードが極小高さに押し潰されたり二重スクロールになったりせず左列スクロールで両カードの全要素へ到達でき、右列の `se-queues-card` も独立して枠高維持と縦スクロールを保つ。
- `I4`: 1 カラム縦積み（`640.0 <= available_width_px < 920.0` px、`SingleColumn`）および狭幅リフロー（`available_width_px < 640.0` px、`320×640` `NarrowReflowPane::Deck`）では各カードが `internal_scroll = false` の `.w_full().flex_shrink_0()` で自然な高さに展開し、かつ `narrow` 時の `deck-cards-grid` は `.overflow_y_scroll()` を持たず `bottom-bgm-se-deck` のみがスクロールするため、二重スクロールが発生せず、`right() <= viewport_width` ならびに [ADR 0086](0086-bottom-deck-two-column-mockup-layout.md) および [ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) の配置契約が維持される。
- `I5`: `.overflow_y_scroll()` を持つカード（`bgm-deck-card`、`se-queues-card`、および統合後の `foley-loops-card`）に対する `DraggedAsset` の `drag_over` と `on_drop`、ならびに `debug_bounds` が正常に機能し、かつ新規 UI 要素追加 0 件（`REGION_DENSITY_BUDGETS` 不変）および `bgm_se.rs` 内の `.hover(` 直接呼び出し 0 件を維持する。

境界の入力に対する期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `SE Queues (0)` 空状態（`NoQueues`）、`1280×800`、既定 `deck_height_px = 148.0` | `se-queues-card` の高さが `bottom-bgm-se-deck` 内側（`<= 131.0` px）に収まり、`se-queues-card` 内の縦スクロールで `se-empty-add-queue` と `se-empty-open-assets` が枠内に現れてクリック動作する | `I1, I2` |
| `SE Queues (0)` 空状態（`NoQueues`）、`920×640` および `1280×800`、最小 `deck_height_px = 96.0` | `se-queues-card` が `79.0` px 枠内に収まり、縦スクロール後に `se-empty-add-queue` と `se-empty-open-assets` が `>= 24×24` px かつ枠内でクリック可能になる | `I1, I2` |
| `ButtonsVisible`（複数キュー、`se-pad-*`、および `se-oneshot-strip`）、`1280×800`、最小 `deck_height_px = 96.0` | `se-pad-list` が `0.0` px に潰れず、`se-queues-card` 内の縦スクロールで先頭のヘッダから末尾の `se-oneshot-trig-*` まで到達してトリガーできる | `I1, I2` |
| `NoSeButtons` および `NoFilterMatches`、`1280×800`、最小 `deck_height_px = 96.0` | `se-queues-card` 内の縦スクロールで `se-empty-open-assets` および `se-filter-reset` へ到達し、クリックで状態遷移する | `I1, I2` |
| [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) 統合後の中幅 `1000×800`（`TwoColumnsStackedLeft`）および広幅 `1280×800`（`ThreeColumns`）、最小 `96.0` px | `1000×800` では左列コンテナ `deck-left-stacked-col` が縦スクロールして `bgm-deck-card` と `foley-loops-card` へ到達でき、`1280×800` では 3 カードそれぞれが枠高内に収まり独立して縦スクロールする | `I1, I3` |
| 1 カラム `760×800`（`SingleColumn`）および狭幅リフロー `320×640`（`NarrowReflowPane::Deck`） | 各カードは自然な高さに展開し、`760×800` では `deck-cards-grid`、`320×640` では `bottom-bgm-se-deck` のみが単一スクロールを担い、幅 `<= viewport_width` で全操作へ到達できる | `I4` |
| `se-queues-card` および `bgm-deck-card`（統合後は `foley-loops-card`）への `DraggedAsset` ドロップ | `.overflow_y_scroll()` 下でもドロップが受け入れられ、`REGION_DENSITY_BUDGETS` 不変および `.hover(` 0 件を保つ | `I5` |

## 受けいれ条件

- `A1`: `crates/voxid-gui/tests/adr0219_bottom_deck_card_scroll.rs` により、既定高さ `148.0` px および最小高さ `96.0` px 下で `se-queues-card`（`NoQueues`、`NoSeButtons`、`NoFilterMatches`、`ButtonsVisible`）と `bgm-deck-card`（および [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) 統合後は `foley-loops-card`）が親枠を突き抜けず、縦スクロールで `se-empty-add-queue` と `se-empty-open-assets` を含む全操作へ到達してクリック動作することが自動検証される。
- `A2`: 同テストおよび `adr0086`、`adr0199`、`adr0201`、`adr0209`、`adr0212`（統合後は `adr0213`）のテストにより、`320×640` 狭幅リフローと `760×800` 1 列構成での単一スクロールおよび自然なカード高さ展開、`DraggedAsset` ドロップとの非競合、ならびに `UiRegionId::ALL` 予算不変が自動検証され、`cargo test -p voxid-gui` が全件通過する。
- `A3`: メンテナーが実機 GUI ウィンドウで幅と高さを最小付近まで縮小した状態で `SE Queues (0)` カードをスクロールし、ボーダー突き抜けやボタン見切れがなく `+ Add SE Queue` と `Open Assets` が視認および操作できることを目視確認する。

## テスト設計

テストファイル `crates/voxid-gui/tests/adr0219_bottom_deck_card_scroll.rs` を新設し、`adr` スキルの命名規則（`adr0219_i<番号>_<内容>` / `adr0219_a<番号>_<内容>`）に従って以下のテストを実装する。

1. `adr0219_i1_i2_a1_se_empty_states_clip_within_card_and_scroll_to_all_actions`
   - `VoxidConfig::default()`（`SE Queues (0)`、`NoQueues` 状態）のウィンドウを `1280×800`（既定 `deck_height_px = 148.0` および最小 `96.0`）と `920×640`（最小 `96.0`）で開き、`se-queues-card` の高さが `bottom-bgm-se-deck` 内側高さ（`effective_h - 17.0 + 1.0` 許容誤差内）に収まることを検証する。
   - `se-queues-card` 上で `ScrollEvent`（`delta_y < 0.0`）を送出した後、`se-empty-add-queue` と `se-empty-open-assets` の中心が `se-queues-card` 枠内（`top ..= bottom`）に収まり、`WCAG_TARGET_MIN_PX`（`24.0` px）以上かつ重なりなしで存在することを検証し、実際に `se-empty-add-queue` をクリックして `se_queues` が 1 件追加され、`se-empty-open-assets` クリックで `SidebarTab::Assets` へ切り替わることを確認する。
   - 続いて `NoSeButtons`（キュー 1 件、ボタン 0 件）と `NoFilterMatches`（ボタンあり、不一致検索クエリ）でも同様に最小 `96.0` px 下で `se-empty-open-assets` と `se-filter-reset` へスクロール到達してクリックできることを検証する（`I1, I2, A1`）。
2. `adr0219_i1_i2_a1_buttons_visible_bgm_and_foley_cards_scroll_at_min_height`
   - 複数キュー、複数 `se-pad-*`、`se-oneshot-strip`、および複数 `bgm-track-*` を持つ構成で `deck_height_px = 96.0` を設定し、`se-pad-list` の高さが `> 0.0` px であること、`se-queues-card` 内の縦スクロールで `se-oneshot-trig-*` まで到達してクリックできること、および `bgm-deck-card`（[ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) 統合後は `foley-loops-card` も追加）内で縦スクロールして末尾のコントロールまで到達およびクリックできることを検証する（`I1, I2, A1`）。
3. `adr0219_i3_i4_i5_a2_narrow_reflow_single_scroll_stacked_left_and_drop_noninterference`
   - `760×800`（`!narrow && SingleColumn`）および `320×640`（`narrow`、`NarrowReflowPane::Deck`）で、`se-queues-card` と `bgm-deck-card`（統合後は `foley-loops-card`）が自然な高さで重なりなく縦積みされ、`right() <= viewport_width` を満たし、外側スクロール（`760×800` では `deck-cards-grid`、`320×640` では `bottom-bgm-se-deck`）のスクロールで `se-empty-add-queue` / `se-empty-open-assets` へ到達できること、さらに [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) 統合後は `1000×800`（`TwoColumnsStackedLeft`）で `deck-left-stacked-col` の左列スクロールが機能することを検証する。
   - あわせて `bgm_se.rs` 内のソース検査として、全 `deck_card_container` 呼び出しに `.overflow_y_scroll()` 方針が統一されており `narrow` 時二重スクロールの原因となる無条件のカード内スクロールが残っていないこと、`bgm_se.rs` の `.hover(` 直接呼び出しが `0` 件であること、`DraggedAsset` ドロップが機能すること、および `REGION_DENSITY_BUDGETS` が不変であることを検証する（`I3, I4, I5, A2`）。
4. 手動確認（`A3`）: メンテナーが実機 GUI ウィンドウを縮小し、`SE Queues (0)` のカード境界とボタン操作を目視確認する。

## トレードオフ

第 1 に、`DECK_HEIGHT_DEFAULT_PX`（`148.0` px）を引き上げて空状態の全行を初期高さへ無理に収める案ではなく、既定値 `148.0` px を保ったまま `deck_card_container` に `.h_full().overflow_y_scroll()`（非狭幅の独立高カード時）を適用し、空状態パディングを最小限削る設計を選んだ。
既定高さを `180.0`〜`200.0` px へ増やすと、すべての利用環境で上部の波形、ノードエディタ、および EQ 領域が常時圧迫され、かつユーザーがスプリッタで最小 `96.0` px まで縮めた場合やツールバーが折り返す画面幅では結局同じ見切れが再発する。
本設計であれば、上部作業領域の既定面積を 1 ピクセルも奪わずに、どのデッキ高さでもボーダー突き抜けを完全に防ぎつつ全操作への到達性を保証できる（一方、既定高さの狭い幅では下段のボタンを見るのにカード内スクロールを要する場合がある点がトレードオフである）。

第 2 に、`se-pad-list` の独立した `.overflow_y_scroll()` を廃止して `se-queues-card` の縦スクロールへ一本化する設計を選んだ。
SE パッドが極めて多い状態でもヘッダやキュー状態行を固定したままパッド一覧だけをスクロールしたい要求に対しては、ヘッダが一緒にスクロールアウトする点がトレードオフとなる。
しかし、ヘッダ、ステータス行、およびツールバーだけで `79.0` px（最小 `96.0` px 時）を超過する状況でも `se-pad-list` が `0.0` px に潰れず、かつ空状態とパッド表示状態でスクロール経路を 1 本に統一できるため、見切れや操作不能のリスクを確実に排除できる利点が上回る。

第 3 に、`narrow`（`< 640.0` px）や 1 列縦積み（`< 920.0` px）、および [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) の `TwoColumnsStackedLeft` 左列内カードでは `internal_scroll = false` としてカード内個別スクロールを無効化する設計を選んだ。
カードごとに独立スクロールさせる案に比べ、単一スクロールコンテナへ委ねるため二重スクロールによるホイール引っかかりを回避でき、狭幅リフロー時の全カード視認性と操作性を確保できる。

## 参考文献

- [ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0058: 対応する LoopAudio / SeQueue 入力がない場合の BGM デッキ・SE パッド無効化](0058-disable-bgm-se-when-no-matching-input.md)
- [ADR 0060: メインペイン・EQ パネル・下部 BGM/SE デッキの高さドラッグ調整スプリッタ](0060-draggable-main-pane-height-splitters.md)
- [ADR 0076: インプット追加欄へのフォーリーと SE キュー導線および下部 SE デッキの常時表示とパッド生成](0076-input-picker-foley-se-queue-and-deck-visibility.md)
- [ADR 0086: 下部 BGM/SE デッキのモック準拠左右 2 カラムカードレイアウト](0086-bottom-deck-two-column-mockup-layout.md)
- [ADR 0179: UI コントロールのホバーとアクティブの視覚フィードバック統一](0179-ui-control-hover-and-active-feedback.md)
- [ADR 0199: WCAG 2.2 AA ターゲット寸法、テキスト拡大、文字間隔耐性、および 320px リフロー対応](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [ADR 0209: アセットブラウザから BGM デッキおよび SE キューへのドラッグ＆ドロップ追加](0209-asset-drag-drop-to-bgm-and-se-decks.md)
- [ADR 0212: BGM Deck の汎用 More メニュー廃止と遷移 4 操作の常時表示への復帰](0212-restore-bgm-deck-transition-controls.md)
- [ADR 0213: フォーリーループの BGM デッキからの分離と同時再生専用 UI（Foley Loops）](0213-separate-foley-loops-from-bgm-deck.md)
- [docs/specifications.md](../specifications.md)
