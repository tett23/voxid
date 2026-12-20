# ADR 0086: 下部 BGM/SE デッキのモック準拠左右 2 カラムカードレイアウト

Status: superseded [{"part":"実装すること / 3-1. ヘッダ行（se-queues-header、常時表示）, I2（se-bridge-status の常時表示部分）","by":["docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md"]},{"part":"実装すること / 1. 2 カラム固定構成（1120.0 px 以上での 3 カラムおよび 920..1120 px での左列縦積み 2 カラム構成の追加）","by":["docs/adr/0213-separate-foley-loops-from-bgm-deck.md"],"kind":"replace"},{"part":"実装すること / 1., 3-4.（bgm-deck-card 無条件 .overflow_y_scroll()、deck-cards-grid の狭幅スクロール前提、および se-pad-list 個別 .overflow_y_scroll()）","by":["docs/adr/0219-bottom-deck-card-scroll-and-overflow-clipping.md"],"kind":"replace"}]

## 文脈

現在の `voxid-gui` における画面下部の BGM および SE デッキ領域（`render_bottom_bgm_se_deck`）は、上段に横 1 行の `bgm_bar` を置き、その下段に `queue_header` と SE パッド領域を縦積みする単一カラム構造となっている。
この縦積み配置では、BGM コントロール行の右側や SE 領域の下端に暗い背景（`BG_PANEL`）の余白が残り、画面全体の密度と視認性が低下する。
さらに、モック（[docs/mockups/index.html](../mockups/index.html#L769-L825)）が示す左右 2 カラムのカード構成、独立したキュー状態行、Stream Deck Bridge 状態表示、および常設の SE フィルタ検索バーが製品 UI へ未反映のままである。

一方で、下部デッキに関しては複数の既存 ADR が重要な契約をすでに定めている。
[ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) は BGM デッキ操作、SE パッド、ショートカット、およびローカルブリッジを定義し、[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) は `24.0` px 以上のターゲットサイズと `SE_SEARCH_BOX_MIN_WIDTH_PX`（`160.0` px）の検索ボックス保護を定めている。
加えて、[ADR 0058](0058-disable-bgm-se-when-no-matching-input.md) は対応入力不在時の無効理由表示と操作抑止、[ADR 0060](0060-draggable-main-pane-height-splitters.md) は `deck-height-divider` による高さドラッグ調整、[ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) は SVG アイコン描画、そして [ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md) はキュー 0 件時の常時表示と `OneShotAudio` 補助行を規定している。

そのため本 ADR では、これら既存 ADR の要素 ID、デバッグセレクタ、および機能契約を維持したまま、`bottom-bgm-se-deck` をモック準拠の左右 2 カラム `.deck-card` レイアウトへ刷新する設計を定める。
あわせて、狭幅ウィンドウでの縦積み折り返し、左カードの不要な黒空白抑止、右カードの Stream Deck Bridge 状態表示とキュー状態行の分離、ならびに検証すべき不変条件と結合テストを定義する。

## 調査した事項

`main` ブランチ（コミット `735e286`）の関連実装およびテストと、モック [docs/mockups/index.html](../mockups/index.html)（`main` と `.worktrees/adr-proposals` コミット `2e37d03` で同一であることを `diff -q` で確認）を調査し、以下の事実を確かめた。

### 1. モックの `.deck-bar` および `.deck-card` 構造

[docs/mockups/index.html](../mockups/index.html) は、下部デッキ領域の CSS と HTML を次の構造で定義している。

- `footer.deck-bar`（[index.html](../mockups/index.html#L470-L478)）は、`background: var(--panel)`（`#171c26`）と `border-top: 1px solid var(--border)`（`#2c3545`）を持ち、`padding: 8px 14px`、`display: grid`、`grid-template-columns: 1.05fr 1.65fr`、`gap: 12px`、および `align-items: stretch` で左右 2 カラムを均等に引き伸ばしている。
- `.deck-card`（[index.html](../mockups/index.html#L479-L488)）は、`background: var(--card)`（`#1e2430`）、`border: 1px solid var(--border)`、`border-radius: 8px`、`padding: 7px 10px`、`flex-direction: column`、`gap: 6px`、および `min-width: 0` を持つカードコンテナである。
- 左カード（[index.html](../mockups/index.html#L770-L795)）は、見出し行（`BGM Deck` と状態表示）、操作行（トラック選択、`Play`、`Stop`、`Instant`、`Fade`、秒数）、およびアクティブトラック概要行で構成されている。
- 右カード（[index.html](../mockups/index.html#L797-L824)）は、見出しとブリッジ状態表示（`127.0.0.1:19840`、`Stream Deck Bridge: ON`）を置くヘッダ、3 列の `.se-queues-row`（`.se-queue-pill` ごとにキュー名、待機数 `Q:{n}`、`Clear` ボタン、再生中タイトルまたは `Idle` を表示、[index.html](../mockups/index.html#L510-L528)、[L2152-L2169](../mockups/index.html#L2152-L2169)）、`.se-pads-toolbar`（`All` タブ、キュー別タブ、および `placeholder="Filter SE..."` 検索入力、[index.html](../mockups/index.html#L529-L535)、[L806-L822](../mockups/index.html#L806-L822)）、ならびに内部スクロール可能な `.se-pads-grid`（[index.html](../mockups/index.html#L536-L543)）で構成されている。

### 2. 現行 `render_bottom_bgm_se_deck` と関連ヘルパーの実装

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) および [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) を調査し、現行の描画、レイアウト計算、および設定構造について以下を確認した。

- `VoxidApp::render`（[app.rs](../../crates/voxid-gui/src/app.rs#L9459-L9479)）は、ルート要素へ `window_root_bounds` 用の `bounds_tracker` を配置した上で、メインペイン行の下に `render_pane_height_divider("deck-height-divider", PaneHeightDragTarget::BottomDeckHeight, cx)` と `render_bottom_bgm_se_deck(cx)` を配置している。
- `render_pane_height_divider`（[app.rs](../../crates/voxid-gui/src/app.rs#L7812-L7844)）は `.id(id)` と `.cursor_row_resize()` を設定しているが、`.debug_selector` を持たないため GPUI テストから `debug_bounds("deck-height-divider")` で直接座標を計測できない。
- `render_bottom_bgm_se_deck`（[app.rs](../../crates/voxid-gui/src/app.rs#L9808-L10376)）は、`bottom-bgm-se-deck`（`.h(px(effective_h)).flex_shrink_0().overflow_hidden().bg(rgb(BG_PANEL)).border_t_1().border_color(rgb(BORDER_SUBTLE)).px_3().py_2().flex().flex_col().gap_1()`）に横 1 行の `bgm_bar` と SE 領域を縦積みしており、左右 2 カラムおよび `.deck-card` 枠を持たない。
- 同関数の `se-search-box`（[app.rs](../../crates/voxid-gui/src/app.rs#L10059-L10087)）は `if compact_mode`（`se_buttons.len() > SE_COMPACT_LIST_THRESHOLD` すなわち `32` 件超）の内側でのみ描画され、32 件以下の構成では画面に表示されない。
- 同関数の `left_filter_region`（[app.rs](../../crates/voxid-gui/src/app.rs#L10006-L10056)）はキュー絞り込みボタン `se-q-{id}` と `se-clr-{id}` を同じフィルタ行に並べており、モックの `.se-queues-row` に相当するキュー状態行を持たない。
- 同関数の `se-pad-list`（[app.rs](../../crates/voxid-gui/src/app.rs#L10290-L10309)）は、`compact_mode` 時に `.max_h(px(72.0)).overflow_hidden()` を設定しており、縦スクロールで残りのパッドを閲覧できない。
- `plan_se_header_layout`（[app.rs](../../crates/voxid-gui/src/app.rs#L522-L548)）は、`viewport_width_px < 800.0` または推定幅超過時に `splits_into_two_rows = true` を返すが、`compact_mode == false` のときは `search_box_rendered_width_px` を `0.0` としている。
- `VoxidConfig::local_bridge`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L60)、[L152-L166](../../crates/voxid/src/config.rs#L152-L166)）は `enabled: bool` と `port: u16`（既定値 `DEFAULT_LOCAL_BRIDGE_PORT = 19_840`）を保持し、`GuiEngineBridge`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L141)、[L230-L234](../../crates/voxid-gui/src/bridge.rs#L230-L234)）は `local_bridge: Option<LocalBridgeServer>` を内部に持つが、実バインドアドレスを UI へ返す公開メソッドを持たない。

### 3. 維持すべき既存結合テスト

既存の以下の 5 つのテストスイートが、下部デッキの振る舞いと要素契約を検証していることを確認した。

- [crates/voxid-gui/tests/adr0041_gui_bgm_se_deck.rs](../../crates/voxid-gui/tests/adr0041_gui_bgm_se_deck.rs): `bgm_tracks`、`bgm_switch_track`、`bgm_set_transition_mode`、`bgm_set_fade_seconds`、`bgm_play`、`bgm_stop`、`trigger_se_button`、`handle_se_shortcut`、`se_queue_statuses`、`clear_se_queue`、`is_se_compact_mode`、および `visible_se_buttons` を検証している。
- [crates/voxid-gui/tests/adr0056_wcag_se_layout.rs](../../crates/voxid-gui/tests/adr0056_wcag_se_layout.rs): `button_target_spec`、`TEXT_MUTED` のコントラスト比、および `plan_se_header_layout`（幅 `1280.0`、`760.0`、`720.0`、キュー `0`、`1`、`8` 件、検索幅 `160.0` px 以上）を検証している。
- [crates/voxid-gui/tests/adr0058_gui_disabled_bgm_se.rs](../../crates/voxid-gui/tests/adr0058_gui_disabled_bgm_se.rs): `is_bgm_deck_enabled`、`bgm_deck_disabled_reason`（`"Add a Loop Audio input to enable BGM Deck"`）、`is_se_deck_enabled`、`is_se_queue_enabled`、および `se_deck_disabled_reason`（`"Add an SE Queue input to enable SE Pads"`）と操作抑止を検証している。
- [crates/voxid-gui/tests/adr0060_pane_splitters.rs](../../crates/voxid-gui/tests/adr0060_pane_splitters.rs): `clamp_deck_height`（`[96.0, 320.0]` px）、`effective_panel_height`、`BottomDeckHeight` のドラッグ更新、および `UiLayoutConfig` の復元と永続化を検証している。
- [crates/voxid-gui/tests/adr0076_gui_se_queue_and_deck.rs](../../crates/voxid-gui/tests/adr0076_gui_se_queue_and_deck.rs): `se_deck_empty_state`（`NoQueues`、`NoSeButtons`、`NoFilterMatches`、`ButtonsVisible`）、`oneshot_inputs`、`add_se_queue_from_deck`、およびワンクリック SE パッド登録を検証している。

## 実装すること

### 1. 左右 2 カラム `.deck-card` レイアウトと狭幅時の縦積み折り返し

`bottom-bgm-se-deck`（`.id("bottom-bgm-se-deck").debug_selector(|| "bottom-bgm-se-deck".to_string())`）は、`BG_PANEL` 背景、上端境界線 `BORDER_SUBTLE`、外側パディング（水平 `12.0` px、垂直 `8.0` px）、および [ADR 0060](0060-draggable-main-pane-height-splitters.md) の `.h(px(effective_h)).flex_shrink_0().overflow_hidden()` を維持したまま、内側のカード配置コンテナ `deck-cards-grid` へ 2 カラムと 1 カラムの切替を導入する。
利用可能幅は `self.window_root_bounds` から取得し、未計測の初回描画時のみ標準デスクトップ幅 `1280.0` px として純粋関数 `plan_bottom_deck_layout(available_width_px)` を評価する。

十分な幅（`available_width_px >= DECK_TWO_COLUMN_MIN_WIDTH_PX`、すなわち `920.0` px 以上）があるときは、`deck-cards-grid` を `.flex().flex_row().items_stretch().gap(px(12.0)).flex_1().min_h(px(0.0))` として左右 2 カラムで並べる。
左カード `bgm-deck-card` にはモックの `1.05fr : 1.65fr` に基づき算出した幅 `left_card_width_px`（利用可能内側幅 × `1.05 / 2.70`）と `.flex_shrink_0()` を与え、右カード `se-queues-card` には `.flex_1().min_w(px(0.0))` を与えて残余幅を割り当てる。

狭幅ウィンドウ（`available_width_px < 920.0` px または非有限幅）では、2 カラムの横に潰れた表示を避けるため、`deck-cards-grid` を縦積み 1 カラム（`.flex().flex_col().gap(px(8.0)).flex_1().min_h(px(0.0)).overflow_y_scroll()`）へ折り返す。
縦積み時の両カードには `.w_full().flex_shrink_0()` を指定し、上部が `bgm-deck-card`、下部が `se-queues-card` となる順序で互いに重ならずスクロール到達できるよう配置する。

両カード（`bgm-deck-card` と `se-queues-card`）はモックの `.deck-card` に対応する共通スタイルとして、背景 `BG_CARD`（`0x20242e`）、枠線 `border_1().border_color(rgb(BORDER_SUBTLE))`、角丸 `rounded_md()`、内側パディング `px(px(10.0)).py(px(7.0))`、要素間ギャップ `gap(px(6.0))`、および `.min_w(px(0.0)).min_h(px(0.0))` を備える。

### 2. 左カード（`BGM Deck`）の構成と下部黒空白の抑止

`bgm-deck-card`（`.id("bgm-deck-card").debug_selector(|| "bgm-deck-card".to_string()).overflow_y_scroll()`）の内部は、伸長用の空き要素を一切入れずに上から順に詰めて配置する。
各行の構成は次のとおりとする。

1. **ヘッダ行**: 左端に `BGM Deck`（`text_sm()`、太字）、右端に再生状態表示（有効かつ再生中は `ACCENT_BLUE` で `"PLAYING"`、それ以外は `TEXT_MUTED` で `"STOPPED"`）を配置する。
2. **トラック選択行**: `.w_full().flex().flex_wrap().items_center().gap_1()` の行に `bgm-track-{tid}` ボタン群を配置する。有効な `LoopAudio` 入力が存在し対象トラックが有効な場合は `small_toggle`、無効な場合は `small_toggle_disabled` で描画する。
3. **再生および遷移操作行**: `.w_full().flex().flex_wrap().items_center().gap_1()` の行に、`bgm-deck-play`（`Play` / `Stop`）、`bgm-mode-instant`（`Instant`）、`bgm-mode-fade`（`Fade`）、`bgm-fade-dec`（`-0.5s`）、`{fade_sec:.1}s` 表示、および `bgm-fade-inc`（`+0.5s`）を配置する。`!bgm_enabled` 時はすべて `small_toggle_disabled` を用いる。
4. **状態および無効案内行**: `bgm_deck_disabled_reason()` が `Some(reason)` を返す場合は `bgm-deck-disabled-reason` として `"Add a Loop Audio input to enable BGM Deck"` を表示する。`bgm_enabled == true` の場合は選択中トラック名（選択中は `Active: {track_name} (Loop)`、未選択時は `No track selected`）と状態インジケータバー（再生中は `ACCENT_GREEN`、停止中は `BORDER_SUBTLE`）を 1 行で表示する。

この配置により、2 カラム時は `items_stretch()` によってカード外枠が `BG_CARD` として右カードと高さを揃えつつ、カード内に余分な黒空白（`BG_PANEL`）を生じさせない。
狭幅の縦積み時は `bgm-deck-card` が内容高さだけで描画されるため、操作行の下に不必要な余白を残さず下段の `se-queues-card` へ接続する。
さらに、[ADR 0060](0060-draggable-main-pane-height-splitters.md) の最小高さ `96.0` px まで縮めた場合も `.overflow_y_scroll()` により全操作要素へ到達できる。

### 3. 右カード（`SE Queues`）の構成と Stream Deck Bridge 状態表示

`se-queues-card`（`.id("se-queues-card").debug_selector(|| "se-queues-card".to_string())`）は、モックの右カード構造に沿って上から順にヘッダ、無効理由バー、キュー状態行、フィルタおよび検索バー、ならびに SE パッド領域と `OneShotAudio` 補助行を配置する。

#### 3-1. ヘッダ行（`se-queues-header`、常時表示）

ヘッダ行は `.id("se-queues-header").debug_selector(|| "se-queues-header".to_string()).w_full().flex().flex_wrap().items_center().justify_between().gap_2()` とし、左側に `"SE Queues ({total_se_count})"` を表示する。
右側には、Stream Deck Bridge 状態表示 `se-bridge-status`（`.id("se-bridge-status").debug_selector(|| "se-bridge-status".to_string())`）と折りたたみトグル `se-panel-collapse`（`.id("se-panel-collapse").debug_selector(|| "se-panel-collapse".to_string())`、ラベル `"Collapse"` / `"Expand"`）を並べる。

`se-bridge-status` の表示内容は `GuiEngineBridge::local_bridge_addr()` と `config.local_bridge` を受け取る純粋関数 `stream_deck_bridge_presentation` で決定する。
ローカルブリッジが実際にバインド稼働中（`bound_addr == Some(addr)`）のときは `127.0.0.1:{port}` のアドレスと `"Stream Deck Bridge: ON"`（アクティブ色強調）を表示する。
`local_bridge.enabled == false` のときは `"Stream Deck Bridge: OFF"` を `TEXT_MUTED` で表示し、`local_bridge.enabled == true` かつ未バインド（`AttachedClient`、ポート衝突、または `wasm32`）のときは `127.0.0.1:{port}` と `"Stream Deck Bridge: Inactive"` を表示する。

#### 3-2. 無効理由バーとキュー状態行（`se-queues-status-row`）

`se_deck_disabled_reason()` が `Some(reason)` を返す場合、`se-queues-header` の直下に既存の要素 ID `se-deck-disabled-reason`（`"Add an SE Queue input to enable SE Pads"`）を描画する。

`!self.se_panel_collapsed` かつ `!queues.is_empty()` のときは、独立したキュー状態行 `se-queues-status-row`（`.id("se-queues-status-row").debug_selector(|| "se-queues-status-row".to_string()).w_full().flex().flex_wrap().gap(px(6.0))`）を描画する。
各 `SeQueueStatusEntry` に対して状態ピル `se-queue-pill-{queue_id}`（`.min_w(px(140.0)).flex_1().bg(rgb(BG_TRACK)).border_1().rounded_sm()`）を生成し、キュー名（`q.name`）、現在状態（`q.active > 0` なら枠線強調の上で `Playing: {active}` および `Q:{queued}`、待機中なら `Idle` および `Q:{queued}`）、ならびに既存の `Clear` ボタン `se-clr-{queue_id}`（`is_se_queue_enabled(&q.queue_id)` なら `small_toggle`、無効なら `small_toggle_disabled`）を収容する。

#### 3-3. フィルタおよび検索バー（`se-pads-toolbar`）

`!self.se_panel_collapsed` のとき、`se-queues-status-row` の直下に `se-pads-toolbar`（`.id("se-pads-toolbar").debug_selector(|| "se-pads-toolbar".to_string()).w_full().flex().flex_wrap().items_center().justify_between().gap_2()`）を配置する。
[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の 2 領域分離を維持し、左領域（`.flex_1().min_w(px(0.0)).flex().flex_wrap().items_center().gap_1()`）と右領域（`.flex().items_center().gap_2().flex_shrink_0()`）に分ける。

左領域には、`se-filter-all`（ラベル `"All ({total_se_count})"`）、各キューのフィルタボタン `se-q-{queue_id}`（ラベル `q.name`）、および `+ Add SE Queue` ボタン `se-deck-add-queue`（[ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md)）を配置する。
右領域には、`se-search-box`（`.debug_selector(|| "se-search-box".to_string())`、最小幅 `SE_SEARCH_BOX_MIN_WIDTH_PX` = `160.0` px、`.flex_shrink_0()`、未入力時は `"Filter SE..."`、入力時は `"Filter: {query}"`）をボタン数にかかわらず常時配置し、検索文字列が空でないときのみ `se-search-clear` を表示する。
33 件以上のコンパクトモード（`compact_mode == true`）時は、従来のページ送り操作（`se-page-prev`、`{page + 1}/{total_pages}`、`se-page-next`）を `se-search-box` 群の横に並べる。

あわせて `plan_se_header_layout(viewport_width_px, queue_count, compact_mode)` を更新し、2 カラム時（`viewport_width_px >= 920.0`）は右カード内側幅を基準として `splits_into_two_rows` を判定するとともに、`compact_mode == false` の場合も `search_box_rendered_width_px` が `SE_SEARCH_BOX_MIN_WIDTH_PX`（`160.0` px）以上になるよう契約を揃える。

#### 3-4. SE パッドグリッド（`se-pad-list`）と `OneShotAudio` 補助行（`se-oneshot-strip`）

`!self.se_panel_collapsed` の本体領域は、[ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md) が定めた `SeDeckContentState` の 4 分岐（`NoQueues`、`NoSeButtons`、`NoFilterMatches`、`ButtonsVisible`）と `se-oneshot-strip` を維持する。
`ButtonsVisible` で描画する `se-pad-list`（`.id("se-pad-list").debug_selector(|| "se-pad-list".to_string())`）は、従来の `compact_mode` 時の `max_h(px(72.0)).overflow_hidden()` による切り捨てを廃止し、`.w_full().flex_1().min_h(px(0.0)).overflow_y_scroll().flex().flex_wrap().gap(px(5.0))` とすることで、高さ `effective_h` の範囲内で縦スクロールしながら全パッドへアクセスできるようにする。

各パッド `se-pad-{btn.id}` は `InteractiveButtonKind::SePadButton` の最小サイズ `WCAG_TARGET_MIN_PX`（`24.0` px）以上を満たした上で、標準モード（32 件以下）ではモックの `.se-pad-btn` に準拠してパッド名、ショートカット表示（あれば）、および所属キュー名を見やすく収めるパッドカード（最小幅 `116.0` px、背景 `BG_TRACK`、枠線 `BORDER_SUBTLE`、角丸 `rounded_sm()`）として描画し、33 件超のコンパクトモードでは 1 行型のコンパクトパッド（最小幅 `145.0` px）として描画する。
対象キューが無効（`!is_se_queue_enabled(&btn.queue_id)`）なパッドは、`small_toggle_disabled` 相当の無効見た目とクリック抑止を保つ（[ADR 0058](0058-disable-bgm-se-when-no-matching-input.md)）。

`!oneshots.is_empty()` のときは、`se-queues-card` の本体下部に既存の `se-oneshot-strip`（`se-oneshot-trig-{id}` と `se-oneshot-to-pad-{id}`）を配置する。

### 4. 既存要素 ID、SVG アイコン、および `ADR 0060` 境界の維持

本刷新では既存の要素 ID とデバッグセレクタをすべて保持し、新規追加したコンテナおよび `render_pane_height_divider` へ `.debug_selector` を付与する。
具体的には、`render_pane_height_divider`（[app.rs](../../crates/voxid-gui/src/app.rs#L7812-L7844)）へ `.debug_selector(move || id.to_string())` を追加することで `deck-height-divider` の描画矩形をテストから取得可能にし、`bottom-bgm-se-deck`、`bgm-deck-card`、`se-queues-card`、`se-queues-header`、`se-bridge-status`、`se-queues-status-row`、`se-pads-toolbar`、`se-search-box`、`se-panel-collapse`、および `se-pad-list` の相対位置と重なり不在を GPUI 結合テストで直接検証できるようにする。

また、[ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) に従い、`se-search-box`（`IconKind::Search`）、`se-search-clear`（`IconKind::Close`）、`se-page-prev`（`IconKind::ChevronLeft`）、および `se-page-next`（`IconKind::ChevronRight`）の単色 SVG アイコン描画を変更しない。

## 実装しないこと

- 下部デッキの `se-bridge-status` クリックによる `LocalBridgeConfig` の有効化、無効化、ポート変更、および TCP リスナー再起動の実装（表示専用とし、設定変更は既存の `config.toml` に委ねる）。
- モックに存在するデモ専用トグル（`#se-scale-toggle-btn` の `100+ SE Demo`）および擬似タイマーによる BGM 再生プログレスバーのアニメーショントラック同期（既存 `AudioEngineStatus` に BGM トラック長や再生位置が未導入のため、静的状態インジケータにとどめる）。
- 左右 `.deck-card` 間の幅を変更する垂直スプリッタの追加、および `bgm-track-*` ピル操作から `<select>` 型プルダウンへの置き換え。
- オーディオエンジンの BGM/SE DSP 処理、CLI コマンド、および IPC/Bridge プロトコル仕様の変更。

## 型とデータ構造

### `crates/voxid-gui/src/bridge.rs`

`GuiEngineBridge` に、ローカル HTTP/WebSocket ブリッジの実バインド先アドレスを返す読み取りメソッドを追加する。

```rust
impl GuiEngineBridge {
    /// Returns the bound loopback address of `LocalBridgeServer` when active.
    #[must_use]
    pub fn local_bridge_addr(&self) -> Option<std::net::SocketAddr> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.local_bridge.as_ref().map(|b| b.local_addr())
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
    }
}
```

### `crates/voxid-gui/src/app.rs`

下部デッキの 2 カラム配置およびブリッジ状態表示を純粋関数として切り出し、単体テストから直接検証できるようにする。

```rust
/// Minimum viewport width (px) required to render `bottom-bgm-se-deck` in 2 columns (ADR 0086).
pub const DECK_TWO_COLUMN_MIN_WIDTH_PX: f32 = 920.0;
pub const DECK_OUTER_PADDING_X_PX: f32 = 12.0;
pub const DECK_OUTER_PADDING_Y_PX: f32 = 8.0;
pub const DECK_COLUMN_GAP_PX: f32 = 12.0;
pub const DECK_LEFT_COLUMN_WEIGHT: f32 = 1.05;
pub const DECK_RIGHT_COLUMN_WEIGHT: f32 = 1.65;

/// Pure layout plan for the two-column / single-column bottom BGM & SE deck (ADR 0086).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BottomDeckLayoutPlan {
    pub two_columns: bool,
    pub left_card_width_px: f32,
    pub right_card_width_px: f32,
    pub scrolls_outer_cards: bool,
}

/// Pure presentation model for the Stream Deck Bridge status badge in `se-queues-header` (ADR 0086).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamDeckBridgePresentation {
    pub is_active: bool,
    pub badge_label: String,
    pub endpoint_label: Option<String>,
}
```

`plan_bottom_deck_layout(available_width_px: f32) -> BottomDeckLayoutPlan` は、`available_width_px.is_finite() && available_width_px >= DECK_TWO_COLUMN_MIN_WIDTH_PX` のとき `two_columns = true` とし、`content_w = (available_width_px - 2.0 * DECK_OUTER_PADDING_X_PX - DECK_COLUMN_GAP_PX).max(0.0)` を `1.05 : 1.65` で按分した `left_card_width_px` と `right_card_width_px` および `scrolls_outer_cards = false` を返す。
それ以外の幅（`920.0` px 未満または非有限値）では `two_columns = false`、両幅 `0.0`（コンテナ全幅追従を示す）、および `scrolls_outer_cards = true` を返す。

`stream_deck_bridge_presentation(enabled: bool, port: u16, bound_addr: Option<std::net::SocketAddr>) -> StreamDeckBridgePresentation` は、入力状態に応じて次の 3 通りの表示モデルを返す。

- `bound_addr` が `Some(addr)` の場合: `is_active = true`、`badge_label = "Stream Deck Bridge: ON"`、`endpoint_label = Some(addr.to_string())` を返す。
- `enabled == true` かつ `bound_addr.is_none()` の場合: `is_active = false`、`badge_label = "Stream Deck Bridge: Inactive"`、`endpoint_label = Some(format!("127.0.0.1:{port}"))` を返す。
- `enabled == false` の場合: `is_active = false`、`badge_label = "Stream Deck Bridge: OFF"`、`endpoint_label = None` を返す。

## 不変条件

- `I1`: `plan_bottom_deck_layout(available_width_px)` および `bottom-bgm-se-deck` のカード配置は、利用可能幅が `DECK_TWO_COLUMN_MIN_WIDTH_PX`（`920.0` px）以上のとき左に `bgm-deck-card`、右に `se-queues-card` を比率 `1.05 : 1.65` の 2 カラムで水平配置して重なりと親枠はみ出しを起こさず、`920.0` px 未満または非有限幅のときは上段に `bgm-deck-card`、下段に `se-queues-card` を置く縦積み 1 カラムへ折り返して外部縦スクロールを有効化し、いずれの幅および `LoopAudio` 有無でも `bgm-deck-card` 内に伸長スペーサによる不要な黒空白を作らない。
- `I2`: `bgm-deck-card` は見出し、状態表示（`PLAYING` / `STOPPED`）、トラック選択（`bgm-track-*`）、再生制御（`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc`）、および有効時概要または無効理由（`bgm-deck-disabled-reason`）を備え、`se-queues-card` はヘッダ（`SE Queues (N)`、`se-bridge-status`、`se-panel-collapse`）、キュー状態行（`se-queues-status-row` 内の `se-queue-pill-*` と `se-clr-*`）、2 領域分割ツールバー（`se-pads-toolbar` 内の `se-filter-all`、`se-q-*`、`se-deck-add-queue`、常時表示かつ幅 `SE_SEARCH_BOX_MIN_WIDTH_PX` = `160.0` px 以上の `se-search-box`）、および内部スクロール可能な SE パッドと `OneShotAudio` 導線を備え、すべての操作ボタンが `WCAG_TARGET_MIN_PX`（`24.0` px）以上のターゲットサイズを満たす。
- `I3`: `deck-height-divider` による高さドラッグ調整（`[DECK_HEIGHT_MIN_PX, DECK_HEIGHT_MAX_PX]` = `[96.0, 320.0]` px へのクランプおよび `effective_panel_height` による `MAIN_PANE_MIN_HEIGHT_PX` 保護）と既存の全要素 ID およびデバッグセレクタは維持され、無構成（キュー 0 件）、無効入力（[ADR 0058](0058-disable-bgm-se-when-no-matching-input.md)）、33 件超のコンパクトページモード（[ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md)）、折りたたみ切り替え、および Bridge 状態変化のすべてにおいてパニックせず状態と表示が一致する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 通常幅 `1280.0` px で `plan_bottom_deck_layout` と描画境界を評価する | `two_columns == true`、左幅 < 右幅（`1.05 : 1.65`）、`bgm-deck-card` が `se-queues-card` の左側に重なりなく並ぶ | I1 |
| 境界幅 `920.0` px と `919.0` px、狭幅 `760.0` px、および `f32::NAN` を評価する | `920.0` px では 2 カラム、`919.0` px、`760.0` px、および `NaN` では `scrolls_outer_cards == true` の縦積み 1 カラムへ折り返す | I1 |
| 空構成（`inputs = []`, `se_queues = []`, `se_buttons = []`）で描画する | `bgm-deck-disabled-reason` と `se-deck-empty-no-queue` および `se-deck-disabled-reason` が表示され、下部に黒空白を残さない | I1, I2, I3 |
| 3 キュー、18 パッド、`OneShotAudio` 1 件、Bridge 有効（`127.0.0.1:ephemeral`）の構成 | `se-bridge-status` が `ON` と実アドレスを表示し、`se-queues-status-row` に 3 個のキューピル、`se-pads-toolbar` に `se-search-box`（幅 `>= 160.0` px）、`se-pad-list` に 18 個のパッド、`se-oneshot-strip` が描画される | I2 |
| 34 件以上の SE ボタン登録（コンパクトモード）および 32 件以下の構成 | いずれも `se-search-box`（幅 `>= 160.0` px）が常時表示され、33 件以上では `se-page-prev` / `se-page-next` が現れ、`se-pad-list` は縦スクロール可能で切り捨てない | I2, I3 |
| `deck-height-divider` を上端（`320.0` px 相当）と下端（`96.0` px 相当）へドラッグし、`se-panel-collapse` を切り替える | `deck_height_px` が `[96.0, 320.0]` にクランプされ、`deck-height-divider` が `bottom-bgm-se-deck` 直上に留まり、折りたたみ時も `se-queues-header` が維持される | I3 |

## 受けいれ条件

- `A1` (`adr0086_a1_two_column_deck_cards_and_narrow_wrap`): 標準幅（`1280` px 以上）でモック準拠の左右 2 カラム `.deck-card`（`1.05 : 1.65`）が重なりや黒空白なく描画され、狭幅（`920` px 未満）で縦積み 1 カラムへ折り返すことを単体テストおよび GPUI `VisualTestContext` で検証する。
- `A2` (`adr0086_a2_bgm_card_and_se_card_controls_with_wcag_and_bridge_status`): 左カード（`bgm-deck-card`）の全 BGM 操作と無効時案内、および右カード（`se-queues-card`）の `se-bridge-status`、`se-queues-status-row`、`se-pads-toolbar`（常時表示かつ `160.0` px 以上の `se-search-box`）、`se-pad-list`、`se-oneshot-strip` が描画され、`WCAG_TARGET_MIN_PX` と [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) / [ADR 0058](0058-disable-bgm-se-when-no-matching-input.md) / [ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md) の契約を満たすことを検証する。
- `A3` (`adr0086_a3_preserve_deck_height_divider_and_existing_selectors`): `deck-height-divider` による高さドラッグ調整と既存要素 ID およびデバッグセレクタ、ならびに既存 5 テストスイートがすべて維持されて通過することを検証する。

## テスト設計

`crates/voxid-gui/src/app.rs` の単体テストモジュールおよび新規結合テストファイル `crates/voxid-gui/tests/adr0086_bottom_deck_layout.rs`（`#[test]` および `#[gpui::test]`）へ以下のテストを追加する。

- `adr0086_i1_a1_bottom_deck_layout_plan_two_columns_and_wrap`（`crates/voxid-gui` 単体テスト）: `plan_bottom_deck_layout` に対し、`1280.0` px、`920.0` px（境界）、`919.0` px、`760.0` px、`0.0` px、および `f32::NAN` を入力し、2 カラム時の `1.05 : 1.65` 幅配分と狭幅または非有限入力時の 1 カラム折り返しを検証する（`I1`, `A1`）。
- `adr0086_i2_a2_stream_deck_bridge_presentation_states`（`crates/voxid-gui` 単体テスト）: `stream_deck_bridge_presentation` に対し、実バインドアドレスあり、設定有効かつ未バインド、および設定無効の 3 状態を入力し、`is_active`、ラベル、エンドポイント文字列の一致を検証する（`I2`, `A2`）。
- `adr0086_i1_i2_a1_a2_two_column_geometry_and_narrow_wrap_in_gpui`（`crates/voxid-gui/tests/adr0086_bottom_deck_layout.rs`）: `VisualTestContext` 上で `LoopAudio` 2 件、`SeQueue` 3 件、`SeButtonConfig` 6 件、`OneShotAudio` 1 件、および `local_bridge.enabled = true`（エフェメラルポートまたは未バインドケース含む）を構成し、標準幅 `1280×800` で `bgm-deck-card` が `se-queues-card` の左側に横並びかつ重なりなく配置され `se-search-box` 幅が `160.0` px 以上であること、ならびに狭幅 `760×800` へリサイズ後に `bgm-deck-card` が上段で `se-queues-card` が下段となる縦積み折り返しが生じることを `debug_bounds` で検証する（`I1`, `I2`, `A1`, `A2`）。
- `adr0086_i2_i3_a2_a3_empty_compact_collapse_and_divider_drag`（`crates/voxid-gui/tests/adr0086_bottom_deck_layout.rs`）: 空構成、36 件のコンパクトモード（`se-search-box`、ページ送り、`OneShotAudio` 補助行）、`se-panel-collapse` のトグル、および `deck-height-divider` のドラッグによる `bottom-bgm-se-deck` 高さ追従（`[96.0, 320.0]` px 範囲）を `VisualTestContext` 上で検証する（`I2`, `I3`, `A2`, `A3`）。

あわせて、実装完了後は既存の `adr0041_gui_bgm_se_deck`、`adr0056_wcag_se_layout`、`adr0058_gui_disabled_bgm_se`、`adr0060_pane_splitters`、および `adr0076_gui_se_queue_and_deck` を含む `cargo test -p voxid -p voxid-gui` を実行して回帰がないことを確かめる。

## トレードオフ

ウィンドウ幅 `920.0` px を境に 2 カラムと縦積み 1 カラムを切り替える方式は、920 px 未満のウィンドウで縦方向のスクロールが増える一方で、右カード内の `se-search-box`（最小 `160.0` px）やキュー絞り込みタブと左カードの BGM 操作群が狭い横幅で互いに押し潰し合う破綻を防げる。
CSS Grid の `auto-fit` 相当を無条件に適用するより予測可能な幅配分になるため、テストによる幾何検証と WCAG ターゲットサイズの同時保証を優先する。

また、トラック選択をモックの `<select>` ドロップダウンへ置き換えず既存の `bgm-track-*` ボタンピルの折り返し行として維持する選択は、トラック数が非常に多い場合に左カード内が縦に数行へ増える可能性がある。
しかし、1 クリックでの即時トラック切替というライブ配信中の操作性と `bgm-track-*` 要素 ID の互換性を保てるため、既存のピル方式を維持しつつ `.overflow_y_scroll()` で溢れを吸収する設計を採る。

さらに、`se-bridge-status` を設定変更可能なトグルボタンではなく稼働状態とバインド先アドレスの表示専用にとどめることで、GUI 稼働中のポート変更やリスナー再起動に伴うエラー復旧処理とテスト複雑性を増やさずに、利用者が Stream Deck 連携の接続先と稼働可否を即座に把握できるようにする。

## 参考文献

- [ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0058: 対応する LoopAudio / SeQueue 入力がない場合の BGM デッキ・SE パッド無効化](0058-disable-bgm-se-when-no-matching-input.md)
- [ADR 0060: メインペイン・EQ パネル・下部 BGM/SE デッキの高さドラッグ調整スプリッタ](0060-draggable-main-pane-height-splitters.md)
- [ADR 0075: 設計原則：文字・記号代替アイコンの禁止と SVG ベクターアイコン統一](0075-design-principle-svg-icons-no-text-fallback.md)
- [ADR 0076: インプット追加欄へのフォーリーと SE キュー導線および下部 SE デッキの常時表示とパッド生成](0076-input-picker-foley-se-queue-and-deck-visibility.md)
- [docs/mockups/index.html](../mockups/index.html)
