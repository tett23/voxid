# ADR 0216: インスペクタ出力ルーティング行の過剰折り返し解消とペイン分割バーの視覚調和

Status: accepted-pending

## 文脈

現在の `voxid-gui`（`main` コミット `09dc0d3`）には、左サイドバーの標準表示でレイアウトと視覚的連続性を損なう二つの表示不具合が存在する。
一つは、入力チャンネルのインスペクタ内にある `Route to Virtual Outputs:` で、通常の `1.0x` 倍率かつ `330.0` px 幅サイドバーにもかかわらず、`Virtual Out 1` などの出力名の下段に `OFF` ボタンが左寄りで折り返されて浮いて見える問題である。
もう一つは、3 ペイン領域と下部 `BGM Deck` のあいだに配置された `deck-height-divider` が高さ `24.0` px の太い黒帯として露出するため、インスペクタ右端の `1.0` px 縦枠線 `border_r_1()` が `BGM Deck` の上で途切れて見える問題である。

これらの不具合は、いずれも [ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) で導入された WCAG 2.2 AA 対応（`1.4.12` 文字間隔耐性と `2.5.8` 最小ターゲット寸法 `24.0` px）を通常デスクトップ表示へ組み込む際の境界値と配色設計の食い違いから生じている。
本 ADR では、[ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) の列縦揃え、[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) の `24.0` px ヒット領域と文字間隔耐性、ならびに [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) のフォーカスおよびキーボード操作を維持したまま、これら二つの表示不具合を最小変更で解消する設計を定める。

## 調査した事項

`main`（コミット `09dc0d3`）の `crates/voxid-gui/src/`、関連 ADR（`0195`、`0198`、`0199`、`0200`、`0201`）、および既存テストを調査し、以下の事実を確認した。

### 1. インスペクタ出力ルーティング行の 2 段折り返しと `OFF` 孤立の要因

左サイドバーの横幅と利用可能幅の実測は、`330.0` px に対して実質 `313.0` px にとどまる。
`crates/voxid-gui/src/app/views/sidebar.rs:788-790` は `ReflowMode::ThreePane` 時のサイドバーに `.w(px(330.0))` と `.border_r_1().border_color(rgb(BORDER_SUBTLE))` を設定するため、`sidebar-body` の幅は `329.0` px となる。
これを受けて `crates/voxid-gui/src/app/views/inspector.rs:210-213` は `sidebar_body_bounds` の幅から `16.0` px（`:1708` の `.p_2()` 左右パディング計 `16.0` px）を減算し、利用可能幅 `insp_avail_w` を `Some(313.0)`（`320.0` px 幅の `SinglePane` 時は `:207-208` で `Some(304.0)`）として算出している。

一方で、`crates/voxid-gui/src/app/views/inspector.rs:204-205` は文字間隔拡張の設定有無にかかわらず `route_column_widths_px(rem_px, Some(crate::ui::TextSpacingSpec::wcag_minimum()))` を常時呼び出している。
調査の結果、`VoxidApp` 本体には `crates/voxid-gui/src/ui/catalog.rs:816, 827-829, 1311-1314` が持つ `preview_wcag_spacing` のような文字間隔上書きフラグや切替関数は存在しない。
[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)（`140` 行目および `148-150` 行目）が、`gpui 0.3.0` の `TextStyle` に字間および語間の API がない前提で WASM ホスト CSS の `1.4.12` 上書き耐性を見込むため、常時 `Some(TextSpacingSpec::wcag_minimum())` を渡す設計としたためである。

その結果、通常の `1.0x`（`BASE_REM_SIZE_PX = 16.0` px、`crates/voxid-gui/src/ui/tokens.rs:96`）時でも右側操作列の幅が過剰に膨張している。
`crates/voxid-gui/src/ui/accessibility.rs:100-125` の `TextSpacingSpec::wcag_minimum().char_width_expansion_factor()` は `1.0 + 0.12 + 0.16 = 1.28` を返す。
これを `crates/voxid-gui/src/ui/controls.rs:865-871, 885-913` の `route_column_widths_px` へ適用すると、`toggle_w = 57.0` px（`2.75 * 16.0 * 1.28 = 56.32` 切り上げ）、`tap_w = 67.0` px（`66.56` 切り上げ）、`step_w = 47.0` px（`46.08` 切り上げ）、`gap_px = 4.0` px となり、合計幅 `total_w` は `230.0` px に達する（これに対し `spacing = None` の場合は `44.0, 52.0, 36.0` px、合計 `180.0` px であり、`controls.rs:1458-1473` の単体テストで検証されている）。

さらに、この `230.0` px と折り返し閾値の組み合わせが、通常 `1.0x` かつ `330.0` px サイドバーでの常時 2 段折り返しを引き起こしている。
`crates/voxid-gui/src/ui/controls.rs:870, 1079-1080` の `aligned_route_row_responsive` は、`ROUTE_LABEL_MIN_W_PX = 88.0` px を用いて `available_w < ROUTE_LABEL_MIN_W_PX + widths.total_w` のときに `wrap_stacked = true` を発動する。
`88.0 + 230.0 = 318.0` px は `insp_avail_w = 313.0` px を `5.0` px 超過し、見出し行 `aligned_route_header_with_widths`（`controls.rs:976-997`）も `88.0 + 4.0 + 230.0 = 322.0 > 313.0` となる。
したがって、[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)（`150` 行目）が `200%` 拡大時や `320` px リフロー時のみと想定していた 2 段折り返しが、通常 `1.0x` のデスクトップ表示で常時発動する。

加えて、`wrap_stacked == true` の 2 段構造自体が未接続行の `OFF` ボタンを左寄りに孤立させて見せる。
`crates/voxid-gui/src/ui/controls.rs:1056-1090` は、未接続行（`inspector.rs:919` で `tap`, `step_down`, `step_up` がすべて `None`）でも `controls` 内に透明スペーサー 3 個（`gap` 3 個を含め右端 `173.0` px 分、`spacing = None` 時でも `136.0` px 分）を配置したうえで、2 段目全体を `.justify_end()` で右寄せする。
そのため、`controls` 右端は `313.0` px に揃う一方、`OFF` ボタン（`57.0` px）はその左端である `83.0` px 付近に置かれ、上段ラベルの右下に空白を大きく残したまま左寄りの 2 段目へ浮いて見える。
また、同じ `wrap_stacked` 相当の幅で折り返す見出し行 `aligned_route_header_with_widths` は `.flex_wrap().justify_between()` のため 2 段目が左端揃えとなり、行側の `.justify_end()` と開始 X 座標も食い違う。

なお、既存テストの検査内容も確認した。
`crates/voxid-gui/tests/adr0195_routing_alignment_and_labeled_toolbars.rs:169-173` は、[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) 実装時の更新により `ctrl_0.size.width` と `ctrl_1.size.width` が `route_column_widths_px(BASE_REM_SIZE_PX, Some(TextSpacingSpec::wcag_minimum())).total_w` と一致することを検証し、同 `:177-179` はラベルと操作列が 1 行または 2 段のどちらで非重複でも合格する `disjoint` 判定を用いていたため、通常 `1.0x` での 2 段化を検出できなかった。
一方、`crates/voxid-gui/tests/adr0199_wcag_reflow_scaling_and_targets.rs:402-406, 444-463` は `route_column_widths_px(16.0, Some(spacing))` の計算と、実画面での `in-route-*` の X 座標一致および `in-route-controls-*` の右端一致（`1.0x` と `2.0x` 双方）のみを検査している。

### 2. `render_pane_height_divider` と `deck-height-divider` の黒帯および枠線途切れ要因

`VoxidApp` の 3 ペイン行と下部デッキのあいだには、配色と枠線の境界に不連続が生じている。
`crates/voxid-gui/src/app/mod.rs:572-578` の `root` コンテナは `.bg(rgb(BG_WINDOW))`（`0x111318`、`ui/tokens.rs:7`）を持ち、`:821-843` の `ReflowMode::ThreePane` で上から順に 3 ペイン行、`deck-height-divider`、および `bottom-bgm-se-deck` を縦に並べる。
このうち 3 ペイン行の左右端にある `sidebar`（`sidebar.rs:760, 788-790`）および `right-pane-scroll`（`right_pane.rs:384, 395`）は `.bg(rgb(BG_PANEL))`（`0x181b22`）と左右境界線 `.border_r_1()` / `.border_l_1()`（`BORDER_SUBTLE = 0x68768e`）を持ち、`sidebar` 下端の `inspector-scroll`（`inspector.rs:1709-1711`）は `.bg(rgb(BG_CARD))`（`0x20242e`）と `.border_t_1()` を持つ。
真下の `bottom-bgm-se-deck`（`bgm_se.rs:1580-1586`）も全幅の `.bg(rgb(BG_PANEL))` と `.border_t_1().border_color(rgb(BORDER_SUBTLE))` を持つ。

ところが、その間に挟まる `render_pane_height_divider`（`crates/voxid-gui/src/app/views/inspector.rs:1944-2021`）は、ヒット領域の高さを確保しつつ周囲のパネルと分断する配色になっている。
外側コンテナ（`:1957-2003`）は `.h(px(PANE_DIVIDER_HEIGHT_PX)).min_h(px(WCAG_TARGET_MIN_PX))`（`24.0` px）の透明な要素であり、内側視覚帯（`:2005-2020`）は `.w_full().h(px(PANE_DIVIDER_VISUAL_HEIGHT_PX))`（`6.0` px、`tokens.rs:103`）に `.bg(rgb(BG_WINDOW))`（`0x111318`）と `.group_hover(id, |s| s.bg(rgb(BORDER_SUBTLE)))`、および `36.0 × 2.0` px のつまみピルを配置する。
そのため、`deck-height-divider` では外枠 `24.0` px 全体に親 `root` の `BG_WINDOW`（`0x111318`）がそのまま露出し、中央 `6.0` px も `BG_WINDOW` で塗られるため、`sidebar`（および `inspector-scroll`）の右端 `border_r_1()` と `bottom-bgm-se-deck` の上端 `border_t_1()` のあいだに `24.0` px 高さの太い黒帯が横切り、`border_r_1()` が途中で途切れて見える。
同様に、`inspector-height-divider`（`sidebar.rs:812-816`）も `.bg(rgb(BG_PANEL))` の `sidebar-body` 内に置かれながら内側 `6.0` px に `.bg(rgb(BG_WINDOW))` を塗っているため、`BG_PANEL` より暗い `6.0` px の黒帯が引かれている。

既存テストおよび回帰制約については、4 つのテストファイルを確認した。
`crates/voxid-gui/tests/adr0199_wcag_reflow_scaling_and_targets.rs:149-214` は 4 箇所すべてのスプリッタ（`split-divider`, `eq-height-divider`, `inspector-height-divider`, `deck-height-divider`）の `debug_bounds.size.height >= WCAG_TARGET_MIN_PX`（`24.0` px）、`PANE_DIVIDER_VISUAL_HEIGHT_PX == 6.0`、および `PANE_DIVIDER_HIT_HEIGHT_PX == 24.0` を検査する。
`crates/voxid-gui/tests/adr0086_bottom_deck_layout.rs:372-375` は `(divider_tall.bottom() - deck_tall.top()).abs() <= 1.0` を検査し、`crates/voxid-gui/tests/adr0084_sidebar_inspector_height.rs:245-251` は `sidebar-scroll -> inspector-height-divider -> inspector-scroll` の縦順を検査し、`crates/voxid-gui/tests/adr0179_control_feedback.rs:265-271` は直接 `.hover(` 呼び出しの総数を `ui/controls.rs` の 1 箇所のみに制限している。

## 実装すること

### 1. インスペクタ出力ルーティング行の 1 行収容と狭幅折り返し時の整列整理

`crates/voxid-gui/src/app/views/inspector.rs:204-205` で常時渡していた `Some(crate::ui::TextSpacingSpec::wcag_minimum())` を廃止し、実適用中の文字間隔だけを返す補助関数 `effective_route_text_spacing() -> Option<crate::ui::TextSpacingSpec>` を経由して `route_column_widths_px(rem_px, effective_route_text_spacing())` を呼び出す。
現行の `VoxidApp`（ネイティブおよび単一 `<canvas>` WASM の双方）には `ui/catalog.rs` の `preview_wcag_spacing` に相当する字間および語間上書き状態が存在しないため、同関数は通常時に `None` を返す（将来 `VoxidApp` 側で文字間隔拡張設定やホスト DOM 適用検知を導入した場合は、その状態が有効なときだけ `Some(TextSpacingSpec::wcag_minimum())` を返す単一分岐点とする）。
これにより、通常の `1.0x` 倍率では `route_widths` が `toggle_w = 44.0`、`tap_w = 52.0`、`step_w = 36.0`、`total_w = 180.0` px となり、`330.0` px サイドバー（`insp_avail_w = 313.0` px）内で左ラベル幅 `129.0` px（`313.0 - 180.0 - 4.0`）を確保して `Virtual Out 1` 等を省略せずに 1 行へ収容し、`catalog.rs:1311-1314` の既定挙動とも一致させる。

あわせて、仮に `TextSpacingSpec::wcag_minimum()` が適用された場合でも `330.0` px サイドバーで不用意に折り返さないよう、`crates/voxid-gui/src/ui/controls.rs:870` の `ROUTE_LABEL_MIN_W_PX` を `88.0` px から `72.0` px へ見直す。
これにより、`Some(TextSpacingSpec::wcag_minimum())` が適用される条件下（`total_w = 230.0` px）でも、行の折り返し閾値 `72.0 + 230.0 = 302.0` px および見出し `aligned_route_header_with_widths` の合計幅 `72.0 + 4.0 + 230.0 = 306.0` px がともに `313.0` px 以下に収まる。
なお、`aligned_route_header_with_widths`（`controls.rs:976-997`）は `.flex_wrap().gap_1()`（`4.0` px 隙間）により `[ROUTE_LABEL_MIN_W_PX + widths.total_w, ROUTE_LABEL_MIN_W_PX + 4.0 + widths.total_w)` の `4.0` px 遷移帯（`1.0x` で `252.0..256.0` px、`wcag_minimum` で `302.0..306.0` px）で行側より先に折り返す特性があるが、`VoxidApp` の `313.0` / `304.0` px および `UiCatalogView` の `288.0` / `314.0` px はいずれもこの `4.0` px 遷移帯の外に位置する（見出し側を同一閾値へ同期する場合は、`aligned_route_header_with_widths` へ同じ判定を取り込むだけで整合できる）。
一方、`200%` テキスト拡大時や極狭幅では引き続き `wrap_stacked == true` が発動し、ラベルの完全潰れを防止する。

さらに、`crates/voxid-gui/src/ui/controls.rs:1081-1090` の `aligned_route_row_responsive` において、`wrap_stacked == true` の下段コンテナを `.w_full().flex().justify_end().child(controls)` から `.w_full().flex().justify_start().child(controls)` へ改める。
この変更により、未接続行の `controls` 内に [ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) 準拠の 3 つのスペーサー（`tap`, `step_down`, `step_up`）を残したままでも、2 段折り返し時の `OFF` ボタンが上段ラベル左端および折り返し見出しの `Send` 列と揃って浮きを防ぎ、全行の `in-route-*` の X 座標一致と `in-route-controls-*` の右端および幅一致（`< 1e-3` px）を完全に保つ（上記の `4.0` px 遷移帯外では見出しとデータ行の折り返し状態も一致する）。

### 2. `render_pane_height_divider` の視覚刷新と `deck-height-divider` の背景および境界連続化

`crates/voxid-gui/src/app/views/inspector.rs:1944-2021` の `render_pane_height_divider` について、`24.0` px のヒット領域（`.h(px(PANE_DIVIDER_HEIGHT_PX)).min_h(px(WCAG_TARGET_MIN_PX))`）、`.role(gpui::Role::Splitter)`、`.aria_label(...)`、`.aria_orientation(gpui::Orientation::Horizontal)`、`apply_focus_ring(..., true, true)`、`.on_mouse_down(...)`、および `.on_key_down(...)`（`up`/`down`/`home`）をすべて維持したまま、視覚帯と境界構造を次のとおり改める。

1. **共通視覚帯から `BG_WINDOW` 黒帯を撤去（`inspector.rs:2005-2020`）**:
   内側 `6.0` px コンテナ（`PANE_DIVIDER_VISUAL_HEIGHT_PX`）の常時 `.bg(rgb(BG_WINDOW))` を削除して透明とし、ホバー時のみ `.group_hover(id, |s| s.bg(rgb(BG_CONTROL_HOVER)))` を適用して直接 `.hover(` を増やさない（[ADR 0179](0179-ui-control-hover-and-active-feedback.md) 準拠）。
   各境界の `1.0` px 水平線はすでに隣接ペイン側（`top_pane` の `border_b_1()`、`eq-panel` の `border_t_1()`、`inspector-scroll` の `border_t_1()`、および下記の `deck-height-divider` 上端 `border_t_1()`）に存在するため、二重線を避けて既存の `36.0 × 2.0` px つまみピル（`.bg(rgb(BORDER_SUBTLE))`）のみを中央に配置し、4 箇所すべてを周囲と馴染む引き締まった境界へ統一する。
2. **`deck-height-divider` の背景および境界線を `BGM Deck` と一体化（`inspector.rs:1950-1972`、`bgm_se.rs:1580-1595`）**:
   `render_pane_height_divider` 内の `target == PaneHeightDragTarget::BottomDeckHeight`（`ReflowMode::ThreePane` の `deck-height-divider` 専用、関数シグネチャ変更なし）において、スプリッタの `24.0` px 外側コンテナへ周囲のデッキと同じ `.bg(rgb(BG_PANEL))` と上端の `.border_t_1().border_color(rgb(BORDER_SUBTLE))` を付与し、同時に `ReflowMode::ThreePane` 時（`narrow == false`、すなわち `deck-height-divider` が直上に存在するとき）は `bottom-bgm-se-deck`（`bgm_se.rs:1584-1585`）側の重複する `.border_t_1()` を省略する（`ReflowMode::SinglePane` 時は従来どおり維持する）。
   これにより、上側の `sidebar`（`border_r_1()`）および `right-pane-scroll`（`border_l_1()`）が `deck-height-divider` 上端の `BORDER_SUBTLE` 水平線へ隙間なく突き当たり、下側の `bottom-bgm-se-deck` まで連続する `BG_PANEL` 面として描画されるため、`24.0` px 高さの太い黒帯と枠線途切れが完全に解消される。

### 3. [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 増築防止チェック

本 ADR は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節の増築防止チェック項目を次のとおり満たす。

| チェック項目 | 確認結果 |
| --- | --- |
| (1) 追加要素の `UiTier` | 新規 UI 要素（ボタン、トグル、メニュー、タブ等）の追加は **0 件** であり、既存の `aligned_route_row_responsive`、`render_pane_height_divider`、および `bottom-bgm-se-deck` のレイアウトと視覚表現のみを修正する |
| (2) 対象リージョンの常時表示上限 | 全 8 `UiRegionId` において常時表示の対話要素数は **0 件増** である |
| (3) 収容先または削減対象 | 新規要素が存在しないため追加の収容先は不要であり、重複した黒帯塗りと重複 `border_t_1()` を削減する |

### 4. 既存 ADR との整合と `superseded` の要否および仕様書とテストの同期

本 ADR による既存 ADR の扱い、維持する契約、および実装 PR 時に行うステータス更新は次のとおりである（本提案時点では既存 ADR、コード、およびテストを変更しない）。

| 対象 ADR | 現ステータス（`main` `09dc0d3`） | 整合と本 ADR 実装 PR 時の `superseded` 要否 |
| --- | --- | --- |
| [ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) | `superseded`（`0199`, `0201` による部分置換済み） | `I1` の列整列不変条件（`in-route-*` の X 座標一致、`in-route-controls-*` の右端一致、`label` 非重なり、`inspector-scroll` 内収容）を **維持** するため、`superseded` 追加不要。なお `adr0195_routing_alignment_and_labeled_toolbars.rs:170` の期待幅引数（`ADR 0199` 実装時に `Some(TextSpacingSpec::wcag_minimum())` へ更新された箇所）は `effective_route_text_spacing()`（通常 `None`）へ整合させる |
| [ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) | `accepted-pending` | `2.5.8` 最小ターゲット寸法（`I1`：`24.0` px 以上、`PANE_DIVIDER_HIT_HEIGHT_PX = 24.0`）、`1.4.4` テキスト拡大（`I2`）、`1.4.12` 耐性テスト（`adr0199_i3_a3`）、および `1.4.10` `320×640` Reflow（`I4`, `I5`）は **すべて維持** する。一方で、`Status` 行は既存の `"depends":["docs/adr/0056-wcag-target-size-typography-and-se-filter-layout.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md","docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"]`（`docs/adr/0199-*.md:3`）をそのまま保持した `Status: superseded-pending {"changes":[...],"depends":[...]}`（`0199` が先に `accepted` 済みの場合は `superseded`）として、次の 3 部分のみ置換を記録する：(a) `inspector.rs:204-205` で常時 `Some(TextSpacingSpec::wcag_minimum())` を渡す前提（`実装すること / 3.`, `I3` の一部）、(b) `ROUTE_LABEL_MIN_W_PX = 88.0`（`72.0` へ改定）と `wrap_stacked` 下段の右寄せ（`.justify_start()` へ改定）、(c) `render_pane_height_divider` の内側 `.bg(rgb(BG_WINDOW))` 塗りと `deck-height-divider` 外側無背景前提（`実装すること / 1.` の 105〜106 行目および境界表 338 行目の一部） |
| [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) | `accepted-pending` | `Role::Splitter`、`apply_focus_ring`、およびキーボード `ArrowUp`/`ArrowDown`/`Home` 操作をすべて維持するため `superseded` 不要 |
| [ADR 0086](0086-bottom-deck-two-column-mockup-layout.md) | `superseded`（`0201` による部分置換済み） | `deck-height-divider` と `bottom-bgm-se-deck` の隣接配置を維持するため `superseded` 追加不要 |
| [ADR 0084](0084-draggable-sidebar-inspector-height.md) | `accepted` | `inspector-height-divider` の縦順を維持するため `superseded` 不要 |
| [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) | `superseded-pending` | 新規要素 0 件で増築防止予算に適合するため `superseded` 不要 |

あわせて、実装 PR 時に [docs/specifications.md](../specifications.md#L330)（`330`, `547`, `552` 行目）へ、`effective_route_text_spacing()` による通常 `1.0x` 時の 1 行収容、`ROUTE_LABEL_MIN_W_PX = 72.0` と `wrap_stacked` 左端揃え、および `deck-height-divider` の `BG_PANEL`＋上端境界統合を反映し、本 ADR へのリンクを添える。

## 実装しないこと

- [ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) の列縦揃え原則、未接続行スペーサーの保持（X 座標整列契約）、および `route_column_widths_px` の基本 rem 定数（`ROUTE_TOGGLE_COL_REM = 2.75`, `ROUTE_TAP_COL_REM = 3.25`, `ROUTE_STEP_COL_REM = 2.25`）の変更。
- [ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) の `PANE_DIVIDER_HIT_HEIGHT_PX = 24.0`（`WCAG_TARGET_MIN_PX`）、`PANE_DIVIDER_VISUAL_HEIGHT_PX = 6.0`、および `eq.rs:1073` の目盛り間引き余裕設計の変更。
- サイドバー幅（`330.0` px）や `deck-height-divider` のレイアウト位置（`bottom-bgm-se-deck` 直上のフロー配置）自体の変更、ならびに新規 UI 要素の追加。
- 本提案段階における既存 ADR、ソースコード、および既存テストの変更。

## 型とデータ構造

`crates/voxid-gui/src/ui/controls.rs` の定数変更と、`crates/voxid-gui/src/app/views/inspector.rs` に追加する補助関数は次のとおりである。

```rust
// crates/voxid-gui/src/ui/controls.rs
pub const ROUTE_LABEL_MIN_W_PX: f32 = 72.0;

// crates/voxid-gui/src/app/views/inspector.rs
#[must_use]
pub(crate) fn effective_route_text_spacing() -> Option<crate::ui::TextSpacingSpec> {
    None
}
```

## 不変条件

- `I1`: 通常 `1.0x` 倍率かつ `330.0` px 幅サイドバー（`ReflowMode::ThreePane`）において、入力インスペクタの `Route to Virtual Outputs:` の見出し行と各出力行（`"Virtual Out 1"` や長い出力名を含む接続行と未接続行）は 1 行で描画され（各行で `in-route-label-*` と `in-route-0-*` の `center().y` 差 `< 1e-3` px）、全行の `in-route-*` X 座標差および `in-route-controls-*` 右端差が `1e-3` px 未満で揃い、ラベルと操作列は重ならず `inspector-scroll` 右端内に収まる。
- `I2`: `TextSpacingSpec::wcag_minimum()` 適用条件（`route_column_widths_px(rem, Some(TextSpacingSpec::wcag_minimum()))`、`total_w = 230.0` px @ `1.0x`）では `ROUTE_LABEL_MIN_W_PX + total_w <= 313.0` px により `330.0` px サイドバーでも 1 行に収まり、さらに `wrap_stacked == true` が発動した場合（`UiCatalogView` の `avail_w = 288.0` かつ `preview_wcag_spacing = true` で `total_w = 230.0 <= 288.0`、`180.0 <= available_w < 252.0` 狭幅、および `VoxidApp` の `ui_text_scale = 2.0`）も下段 `controls` が左端揃え（`.justify_start()`）かつ 3 スペーサー保持で描画され、全行の `in-route-*` X 座標一致と `in-route-controls-*` 右端および幅の一致を保つ（さらに非クリップ検証対象の `UiCatalogView` `avail_w = 288.0` かつ `preview_wcag_spacing = true`、または `available_w < 252.0` 条件ではクリップや水平溢れを起こさない）。
- `I3`: 4 箇所すべてのペイン高さスプリッタ（`deck-height-divider`, `inspector-height-divider`, `split-divider`, `eq-height-divider`）は `debug_bounds.size.height >= WCAG_TARGET_MIN_PX`（`24.0` px）、`Role::Splitter`、およびキーボード操作を維持し、内側視覚帯に `.bg(rgb(BG_WINDOW))` の黒帯を持たず、`ReflowMode::ThreePane` の `deck-height-divider` は `.bg(rgb(BG_PANEL))` と上端 `.border_t_1().border_color(rgb(BORDER_SUBTLE))` により `sidebar` の `border_r_1()` と隙間のない境界を形成しつつ `deck-height-divider.bottom() == bottom-bgm-se-deck.top()` を保つ。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `1360×860`、`ui_text_scale = 1.0`、入力選択時に `"Virtual Out 1"`（未接続）と `"FOSTEX USB AUDIO HP-A4"`（接続）を描画 | 両行とも `in-route-label-*` と `in-route-*` の `center().y` 差 `< 1e-3` px の 1 行で表示され、`in-route-*` X 座標差および `in-route-controls-*` 右端差 `< 1e-3` px、`ctrl.size.width == 180.0` px | `I1` |
| `route_column_widths_px(16.0, Some(TextSpacingSpec::wcag_minimum()))` および `UiCatalogView` の `preview_wcag_spacing = true` | `total_w = 230.0` px、`ROUTE_LABEL_MIN_W_PX + total_w = 302.0 <= 313.0` px、かつ `cat-route-row-connected` と `cat-route-row-disconnected` の右端および `ON` / `OFF` X 座標が `< 1e-3` px で揃い 1 行に収まる | `I2` |
| `UiCatalogView`（`avail_w = 288.0`, `preview_wcag_spacing = true` で `total_w = 230.0 <= 288.0`）または `available_w < 252.0`（`1.0x`, `>= 180.0` px） | `wrap_stacked == true` で下段 `controls` が左端整列で描画され、全行の `in-route-*` X 座標差と `in-route-controls-*` 右端差 `< 1e-3` px を保ち、コンテナ右端を超えてクリップしない | `I2` |
| `VoxidApp` で `ui_text_scale = 2.0`（`330.0` px サイドバーまたは `320×640` 狭幅リフロー、`wrap_stacked == true`） | 下段 `controls` が左端整列で描画され、全行の `in-route-*` X 座標差と `in-route-controls-*` 右端差 `< 1e-3` px（列整列）を保つ | `I2` |
| `1360×860`（`Split` + `Show EQ` + `ThreePane`）で 4 スプリッタと `bottom-bgm-se-deck` を描画 | 全 4 スプリッタの `height >= 24.0` px、`deck-height-divider.bottom() == bottom-bgm-se-deck.top()`（誤差 `<= 1.0` px）、`BG_WINDOW` 黒帯なし、`deck-height-divider` は `BG_PANEL`＋上端境界線で描画 | `I3` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` の GPUI テストで、通常 `1.0x` かつ `330.0` px サイドバーにおいて `Virtual Out 1` 等の未接続行を含む `in-route-row-*` が 1 行で描画され、`OFF` ボタンが 2 段目に落ちて浮かないこと、および `in-route-*` と `in-route-controls-*` の X 座標整列が `< 1e-3` px で維持されることを検証できる。
- `A2`: `crates/voxid-gui` の GPUI テストで、`TextSpacingSpec::wcag_minimum()` 相当条件（`route_column_widths_px` と `UiCatalogView` の `preview_wcag_spacing = true`、特に `avail_w = 288.0` で `total_w = 230.0 <= 288.0`）および `available_w < 252.0` 狭幅条件における `wrap_stacked` の左端整列・列整列・クリップ非発生、ならびに `VoxidApp` の `2.0x` 拡大条件（`1360×860` と `320×640`）における列整列維持と `adr0199_i3_a3` 合格を検証できる。
- `A3`: `crates/voxid-gui` の GPUI テストおよび構造検証で、4 箇所のペインスプリッタが `debug_bounds.height >= 24.0` px と `adr0199_i1_a1` / `adr0086` 契約を維持したまま、内側 `.bg(rgb(BG_WINDOW))` 塗りを排除し、`ThreePane` の `deck-height-divider` が `BG_PANEL` と上端 `border_t_1()` により `sidebar` の `border_r_1()` と連続して見えることを検証でき、さらにメンテナーが実機 GUI のスクリーンショット比較で崩れ解消を目視確認できる。

## テスト設計

結合テストは `crates/voxid-gui/tests/adr0216_inspector_route_row_and_divider.rs` に新設し、`adr` スキルの命名規則に従って `adr0216_i<番号>_a<番号>_<内容>` 形式で実装する。
あわせて、既存の `adr0195_routing_alignment_and_labeled_toolbars.rs`（`170` 行目の期待幅を `effective_route_text_spacing()` 基準の `None` へ更新）、`adr0199_wcag_reflow_scaling_and_targets.rs`、`adr0084_sidebar_inspector_height.rs`、`adr0086_bottom_deck_layout.rs`、`adr0179_control_feedback.rs`、および `adr0200_focus_accesskit_dragging.rs` がすべてパスすることを確認する。

- `adr0216_i1_a1_normal_1x_330px_route_rows_single_line_without_floating_off`: `1360×860`、`ui_text_scale = 1.0` で入力チャンネルを選択し、`"Virtual Out 1"`（未接続）と `"FOSTEX USB AUDIO HP-A4"`（接続）を描画して、`in-route-label-*` と `in-route-*` の `center().y` 差 `< 1e-3` px（1 行収容）、`in-route-*` X 座標一致、`in-route-controls-*` 右端一致、および `ctrl.size.width == 180.0` px を検証する。
- `adr0216_i2_a2_wcag_text_spacing_and_320px_narrow_resilience`: `ROUTE_LABEL_MIN_W_PX + route_column_widths_px(16.0, Some(TextSpacingSpec::wcag_minimum())).total_w <= 313.0` px を確認し、`UiCatalogView`（`avail_w = 288.0` の `preview_narrow_320 = true` かつ `preview_wcag_spacing = true` で `total_w = 230.0 <= 288.0`）および `available_w < 252.0`（`1.0x`, `>= 180.0` px）条件下で `wrap_stacked` 時の左端整列、列 X 座標一致、および非クリップを検証し、さらに `VoxidApp` の `ui_text_scale = 2.0`（`1360×860` および `320×640` リフロー下）で列整列（`wrap_stacked` 時の左端整列と列 X 座標・右端一致）のみを検証する。
- `adr0216_i3_a3_divider_preserves_24px_hit_target_without_dark_gap`: `1360×860`（`Split` + `Show EQ`）で 4 スプリッタの `debug_bounds.height >= 24.0` px、`deck-height-divider.bottom() == bottom-bgm-se-deck.top()`、`bgm_se.rs` / `inspector.rs` / `app/mod.rs` のスタイル構造（スプリッタ内側の `BG_WINDOW` 削除と `ThreePane` 時 `deck-height-divider` の `BG_PANEL`＋上端境界化、`.hover(` 不増）を検証する。

手動確認（`A3`）として、メンテナーが通常デスクトップウィンドウを起動し、(1) 入力選択時インスペクタの `Virtual Out 1` と `OFF` ボタンが 1 行に収まり左寄りに浮かないこと、(2) 左サイドバー下端の `border_r_1()` が `deck-height-divider` の太い黒帯で途切れず `BGM Deck` の境界線と自然に接続することを視認する。

## トレードオフ

`inspector.rs` の通常 `1.0x` 描画で `effective_route_text_spacing()` が `None` を返すようにし、`ROUTE_LABEL_MIN_W_PX` を `72.0` px へ下げることで、文字間隔上書き時の動的変更には将来 `effective_route_text_spacing()` への状態配線が必要になる。
しかし、現行の `VoxidApp`（ネイティブおよび単一 `<canvas>` WASM）ではブラウザや OS の文字間隔上書きが個別テキストへ伝播しないため、通常 `1.0x` で全利用者に過剰な `230.0` px 幅と 2 段折り返しを強いる不利益をなくしつつ、`Some(TextSpacingSpec::wcag_minimum())` 時の耐性確認も `ROUTE_LABEL_MIN_W_PX` と `UiCatalog` で維持できる。

また、`deck-height-divider` の `24.0` px 外側コンテナを透明ではなく `BG_PANEL` と上端 `border_t_1()` へ統合することで、[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) が当初想定した「スプリッタ外側背景を透明に保つ」記述を一部改定することになる。
しかし、背景色の `BG_PANEL` は下接する `bottom-bgm-se-deck` と完全に同色であるため視覚上の肥大感を生まず、ホバー時も控えめなハイライトにとどめながら `24.0` px のポインタヒット領域と `border_r_1()` の連続性を同時に達成できる。

## 参考文献

- [P1] W3C, *Web Content Accessibility Guidelines (WCAG) 2.2*（`1.4.10`, `1.4.12`, `2.5.8`）, W3C Recommendation, 2023-10-05, https://www.w3.org/TR/WCAG22/
- [P2] `voxid` [root ADR 0084: 左サイドバー下部インスペクタの高さドラッグ調整と永続化](0084-draggable-sidebar-inspector-height.md)
- [P3] `voxid` [root ADR 0086: 下部 BGM/SE デッキのモック準拠左右 2 カラムカードレイアウト](0086-bottom-deck-two-column-mockup-layout.md)
- [P4] `voxid` [root ADR 0179: UI コントロールのホバーとアクティブの視覚フィードバック統一](0179-ui-control-hover-and-active-feedback.md)
- [P5] `voxid` [root ADR 0195: インスペクタ出力ルーティング行の縦揃えとラベル付きツールバーの整理](0195-inspector-routing-alignment-and-labeled-toolbars.md)
- [P6] `voxid` [root ADR 0199: WCAG 2.2 AA ターゲット寸法、テキスト拡大、文字間隔耐性、および 320px リフロー対応](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)
- [P7] `voxid` [root ADR 0200: WCAG 2.2 AA キーボードフォーカス、AccessKit 連携、およびドラッグ代替操作の実装](0200-wcag-focus-accesskit-and-dragging-alternatives.md)
- [P8] `voxid` [root ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
