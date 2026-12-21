# ADR 0206: ノードエディタコンテキストメニューの上側および左側反転、動的高さ算出、および縦スクロール安全弁

Status: superseded [{"part":"CONTEXT_MENU_ITEM_HEIGHT_PX = 30.0 と、そこから求めた高さの数値 (GROUP_CONTEXT_MENU_HEIGHT 278.0 px、EDGE_CONTEXT_MENU_HEIGHT 301.0 px など)","by":["docs/adr/0235-unify-control-height-and-group-port-row.md"],"kind":"replace"}]

## 文脈

[root ADR 0053](0053-node-delete-auto-reconnect-and-context-menu-clamp.md) は `clamp_context_menu_position` によりノードエディタのコンテキストメニュー座標をキャンバス境界内へクランプする契約を導入したが、`main`（`4049a76`）時点のメニュー高さ定数は実際の項目数に対して過小に固定されている。
さらに [root ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) による 4 方向移動操作や互換グループ編入項目の追加によって項目数が動的に増加するため、固定高さに基づく位置クランプではキャンバス下端付近でメニュー項目が領域外へ見切れる。

加えて、現行の `clamp_context_menu_position` は下端または右端を超過しても上側または左側へ反転せず右端または下端へ押し付けるだけであるため、開いたメニューがクリック位置の要素と重なりやすい。
また `edge-context-menu` と `group-context-menu` はレンダー時の再クランプを持たず、`ContextMenuFrame` 自体に最大高さ上限と縦スクロールの安全弁がないため、キャンバス高さがメニュー高さより小さい場合に末尾の項目へ到達できない。

そのため本 ADR では、`main`（`4049a76`）の実装を基準として、下端または右端の超過時に上側または左側へ反転する `clamp_context_menu_position` の再定義、`NODE_CONTEXT_MENU_HEIGHT` を廃止した項目寸法ベースの高さ定数と `node_context_menu_height` による動的高さ算出の導入、ならびに `ContextMenuFrame::max_height_px` を用いた 3 種メニューのレンダー時再クランプと縦スクロール安全弁を定める。

## 調査した事項

`main`（コミット `4049a76`）の `crates/voxid-gui/src/`、テスト群、および関連 ADR を調査し、以下の事実を確認した。

### 1. 固定サイズ定数と実描画項目数および幅の不整合

`crates/voxid-gui/src/node_editor/mod.rs:179-189` には非公開定数（`const`）として `EDGE_CONTEXT_MENU_WIDTH = 140.0`、`EDGE_CONTEXT_MENU_HEIGHT = 44.0`、`NODE_CONTEXT_MENU_WIDTH = 156.0`、`NODE_CONTEXT_MENU_HEIGHT = 216.0`、`GROUP_CONTEXT_MENU_WIDTH = 156.0`、および `GROUP_CONTEXT_MENU_HEIGHT = 148.0` の 6 定数が定義されている。

しかし、これら 3 種のメニューはいずれも旧固定高さ定数より大きい実要素を描画している。
具体的には、各メニューの実構造と実測寸法は次のとおりである。

- **`edge-context-menu`（`crates/voxid-gui/src/node_editor/render.rs:1254-1306`）**: 描画幅は `.width_px(EDGE_CONTEXT_MENU_WIDTH.max(180.0))`（`180.0` px）であり、内部に `"Insert Node"` 見出し（実測高 `20.0` px）、`max_h(px(220.0)).overflow_y_scroll()` の `insert_list`（`INSERTABLE_EDGE_NODE_KINDS` `11` 項目）、区切り線 `div().h(px(1.0)).my_1()`（`1.0 + 4.0 * 2 = 9.0` px）、および `ctx-edge-delete` ボタン（実測高 `30.0` px）を含む。外枠のパディングとボーダー（上下計 `10.0` px）および子要素間ギャップ 3 箇所（`3 * 4.0 = 12.0` px）を加えた実測高さは `301.0` px であるが、右クリック時（`render.rs:750-758`）には `EDGE_CONTEXT_MENU_WIDTH`（`140.0` px）と `EDGE_CONTEXT_MENU_HEIGHT`（`44.0` px）が渡されている。
- **`node-context-menu`（`crates/voxid-gui/src/node_editor/render.rs:1309-1478`）**: 常時 `7` 項目（`Edit Parameters`, `Enable/Disable Node`, `Move Left/Right/Up/Down` の `4` 件, `Delete Node`）、グループ内外に応じた `1` 項目（非所属時は `Bypass/Unbypass Node`、所属時は `Remove from Group`）、複数選択時の `Group Selected`（`0..=1` 項目）、および互換グループごとの `Add to Group: {name}` または `Move to Group: {name}`（`0..N` 項目）で構成され、最小でも `8` 項目を含む。
- **`group-context-menu`（`crates/voxid-gui/src/node_editor/render.rs:1480-1575`）**: `Edit Group`, `Rename Group`, `Move Left`, `Move Right`, `Move Up`, `Move Down`, `Enable/Disable Group`, および `Ungroup` の固定 `8` 項目で構成される。

一方、メニュー内のボタン要素（`pill_button`, `pill_button_menu_item`, `pill_button_danger`、`crates/voxid-gui/src/ui/controls.rs:408-412, 642-679`、`crates/voxid-gui/src/ui/accessibility.rs:143`、`crates/voxid-gui/src/ui/tokens.rs:92`）は最小高さ `24.0` px の下限に加えて上下パディングとボーダーおよび文字高を含み、1 項目あたり実測 `30.0` px の高さを持つ。
さらに `ContextMenuFrame`（`crates/voxid-gui/src/ui/overlay.rs:540-547`）は `padding_px = 4.0`（上下計 `8.0` px）、`border_1()`（上下計 `2.0` px）、および `.gap_1()`（項目間 `4.0` px）を付与するため、固定 8 項目の `group-context-menu` だけでも `10.0 + 8 * 30.0 + 7 * 4.0 = 278.0` px に達し、旧定数 `148.0` px と `216.0` px のいずれをも超過する。

### 2. 座標クランプ、レンダー時再クランプ、および `ContextMenuFrame` の現状

`crates/voxid-gui/src/node_editor/layout.rs:772-793` の `clamp_context_menu_position` は、`max_x = (canvas_w - menu_w - 4.0).max(4.0)` および `max_y = (canvas_h - menu_h - 4.0).max(4.0)` に対し、有限値入力を `[4.0, max]` へ単調クランプするのみである（非有限入力は `4.0`）。
右端または下端を超過したときに、クリック位置の左側（`raw_x - menu_w`）または上側（`raw_y - menu_h`）へ反転する分岐は存在せず、キャンバスサイズおよびメニューサイズに対する非有限値や負値の正規化も持たない。

また、レンダー時の再クランプ（`cw > 0.0 && ch > 0.0` の確認を含む）は `node-context-menu`（`render.rs:1310-1322`）にのみ実装されており、`edge-context-menu`（`render.rs:1254`）と `group-context-menu`（`render.rs:1480`）は右クリック時に保存した座標をそのまま描画している。
さらに `ContextMenuFrame`（`crates/voxid-gui/src/ui/overlay.rs:454-552`）は `width_px`、`min_width_px`、`padding_px`、`bg_color`、および `border_color` のみを持ち、`ModalFrame`（`overlay.rs:223-229`）のような `max_height_px` 指定による `max_h` と `overflow_y_scroll()` の仕組みを持たない。

### 3. 関連 ADR および既存テストとの整合

[root ADR 0053](0053-node-delete-auto-reconnect-and-context-menu-clamp.md) の `I2` と `crates/voxid-gui/tests/adr0053_node_delete_clamp.rs:235-237` は、キャンバス `800x600`、メニュー `196x140`、入力 `(780.0, 580.0)` に対して単調クランプ値 `(600.0, 456.0)` を期待している。
一方、`crates/voxid-gui/src/node_editor/tests.rs:2729-2736` は `GROUP_CONTEXT_MENU_WIDTH` と `GROUP_CONTEXT_MENU_HEIGHT` 定数を直接参照しており、両定数を維持して値のみ項目寸法から算出する形へ更新すれば既存テストの参照を維持できる。

さらに、[root ADR 0119](0119-group-context-menu-and-buffer-preset-sync.md) は `GROUP_CONTEXT_MENU_HEIGHT: f32 = 112.0` を型例として記載し、[root ADR 0136](0136-node-editor-group-rename.md) は項目追加に伴う同定数の更新を記している。
加えて、[root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) は、UI を変更する後続 ADR に対して `UiTier`、対象リージョン上限、および常時表示要素の非増加を明記する増築防止チェックを求めている。

## 実装すること

### 1. `clamp_context_menu_position` の上側および左側反転と境界クランプ

`crates/voxid-gui/src/node_editor/layout.rs` の `clamp_context_menu_position(raw_x, raw_y, canvas_w, canvas_h, menu_w, menu_h)` に局所定数 `const MARGIN: f32 = 4.0;` を定義し、軸ごとの反転付きクランプへ更新する。

各軸（横軸 `raw = raw_x, canvas = canvas_w, menu = menu_w` および縦軸 `raw = raw_y, canvas = canvas_h, menu = menu_h`）の計算規則は次のとおりとする。

1. `raw` が非有限（`!raw.is_finite()`）なら `MARGIN`（`4.0`）を返す。
2. `canvas` は非有限または負値のとき `0.0`（有限かつ非負なら `canvas`）に、`menu` は非有限または負値のとき `0.0`（有限かつ非負なら `menu`）に正規化する（実装時にこの非有限および負値正規化を追加し、境界テストで検証する）。
3. 超過判定 `raw + menu + MARGIN > canvas` が真のとき、候補座標を `raw - menu`（右端超過時は左側、下端超過時は上側へ反転）とし、偽のときは `raw` とする。
4. 候補座標を `[MARGIN, (canvas - menu - MARGIN).max(MARGIN)]` の閉区間へクランプして返す。

この規則により、右下端付近のクリックではメニューがポインタ直上の左上側へ反転配置され、かつ反転先が左端または上端の `MARGIN` を割り込む場合やキャンバスがメニューより狭い極小サイズの場合でも、戻り値は常に `[4.0, (canvas - menu - 4.0).max(4.0)]` に収まる。

### 2. `NODE_CONTEXT_MENU_HEIGHT` の廃止、項目寸法定数からの算出、および動的高さヘルパーの導入

`crates/voxid-gui/src/node_editor/mod.rs` から固定高さ定数 `NODE_CONTEXT_MENU_HEIGHT`（`216.0`）のみを削除する。
一方、`EDGE_CONTEXT_MENU_HEIGHT` と `GROUP_CONTEXT_MENU_HEIGHT` は非公開定数（`const`）として維持し、実測項目寸法定数から算出する定数へ更新する。
あわせて `EDGE_CONTEXT_MENU_WIDTH` を実描画幅と一致する `180.0` px へ更新し、右クリック時とレンダー時の双方で `EDGE_CONTEXT_MENU_WIDTH` を直接参照する。

`crates/voxid-gui/src/node_editor/mod.rs` に定義する非公開定数群は次のとおりとする。

- `CONTEXT_MENU_CHROME_Y_PX: f32 = 10.0`: 外枠の上下パディング `4.0 * 2` と上下ボーダー `1.0 * 2` の和。
- `CONTEXT_MENU_ITEM_HEIGHT_PX: f32 = 30.0`: メニュー項目ボタン 1 件あたりの実測高さ。
- `CONTEXT_MENU_ITEM_GAP_PX: f32 = 4.0`: `ContextMenuFrame` の `.gap_1()` による項目間隔。
- `EDGE_CONTEXT_MENU_HEADER_HEIGHT_PX: f32 = 20.0`: `"Insert Node"` 見出しの実測高さ。
- `EDGE_INSERT_LIST_MAX_HEIGHT_PX: f32 = 220.0`: `insert_list` の `.max_h(px(220.0))` 上限。
- `EDGE_CONTEXT_MENU_DIVIDER_HEIGHT_PX: f32 = 9.0`: 区切り線 `div().h(px(1.0)).my_1()` の実測高さ（`1.0 + 4.0 * 2`）。
- `EDGE_CONTEXT_MENU_HEIGHT: f32`: `CONTEXT_MENU_CHROME_Y_PX + EDGE_CONTEXT_MENU_HEADER_HEIGHT_PX + EDGE_INSERT_LIST_MAX_HEIGHT_PX + EDGE_CONTEXT_MENU_DIVIDER_HEIGHT_PX + CONTEXT_MENU_ITEM_HEIGHT_PX + 3.0 * CONTEXT_MENU_ITEM_GAP_PX`（`301.0` px）。
- `GROUP_CONTEXT_MENU_ITEM_COUNT: usize = 8` および `GROUP_CONTEXT_MENU_HEIGHT: f32 = context_menu_height_for_items(GROUP_CONTEXT_MENU_ITEM_COUNT)`（`278.0` px）。

`crates/voxid-gui/src/node_editor/layout.rs` には次の `pub(super)` ヘルパー関数を定義し、`node_editor/mod.rs` の `pub(in crate::node_editor) use self::layout::{ ... };` へ `compatible_groups_for_node_menu`、`context_menu_height_for_items`、および `node_context_menu_height` を追加してモジュール内へ再エクスポートする。

- `context_menu_height_for_items(item_count: usize) -> f32`: `const fn` として定義し、`item_count > 1` のとき `(item_count - 1) as f32 * CONTEXT_MENU_ITEM_GAP_PX`、それ以外で `0.0` をギャップ和とし、`CONTEXT_MENU_CHROME_Y_PX + item_count as f32 * CONTEXT_MENU_ITEM_HEIGHT_PX + gaps` を返す（`0` 件で `10.0`、`1` 件で `40.0`、`8` 件で `278.0` px）。
- `node_context_menu_item_count(in_group: bool, has_selection: bool, compatible_group_count: usize) -> usize`: 常時 7 項目に `!in_group`（`Bypass/Unbypass Node`）、`has_selection`（`Group Selected`）、`in_group`（`Remove from Group`）、および `compatible_group_count` を加えた件数を返す。
- `node_context_menu_height(in_group: bool, has_selection: bool, compatible_group_count: usize) -> f32`: `context_menu_height_for_items(node_context_menu_item_count(in_group, has_selection, compatible_group_count))` を返す（最小 8 項目で `278.0` px、`has_selection` や互換グループ 1 件追加ごとに `+34.0` px）。
- `compatible_groups_for_node_menu(graph: &AudioGraphConfig, channel_groups: &[voxid::config::ChannelGroup], node_id: &str, member_group_id: Option<&str>) -> Vec<(String, String)>`: `evaluate_group_drop_compatibility_with_groups` を用いて互換グループ `(id, name)` 一覧を抽出し、右クリック時とレンダー時の双方で高さ計算およびメニュー項目生成の唯一の正本として共有する。

### 3. `ContextMenuFrame::max_height_px` の追加と 3 種メニューでの再クランプおよび縦スクロール安全弁

`crates/voxid-gui/src/ui/overlay.rs` の `ContextMenuFrame` にフィールド `max_height_px: Option<f32>`（`new` 時は `None`）およびビルダーメソッド `max_height_px(mut self, max_height_px: f32) -> Self` を追加する。
`ContextMenuFrame::build` は `self.max_height_px` が `Some(h)` かつ `h.is_finite()` のときに限り `.max_h(px(h.max(0.0))).overflow_y_scroll()` を適用し、非有限値の無視および負値の `0.0` クランプを行う（実装時にこの `h.is_finite()` および `h.max(0.0)` ガードを追加し、境界テストで検証する）。未指定時の既存動作は変えない。

`crates/voxid-gui/src/node_editor/render.rs` では、3 種のメニューすべてに対して右クリック時とレンダー時の双方を一貫させる。
具体的には、右クリックハンドラ（エッジ `render.rs:749-758`、グループ `render.rs:967-976`、ノード `render.rs:1171-1180`）ではエッジに `EDGE_CONTEXT_MENU_WIDTH` と `EDGE_CONTEXT_MENU_HEIGHT`、グループに `GROUP_CONTEXT_MENU_WIDTH` と `GROUP_CONTEXT_MENU_HEIGHT`、ノードに `NODE_CONTEXT_MENU_WIDTH` と `compatible_groups_for_node_menu` および `node_context_menu_height` の算出結果を用いて `clamp_context_menu_position` を呼ぶ。
続くレンダー時（`edge-context-menu`, `node-context-menu`, `group-context-menu`）では、`let (cw, ch) = self.canvas_bounds.get();` を読み取り、`cw > 0.0 && ch > 0.0` のときに同じ幅と高さで `clamp_context_menu_position` による再クランプを行い、`ch > 0.0` のときに `.max_height_px((ch - 8.0).max(80.0))` を適用する。あわせて `insert_list` の高さ上限は `EDGE_INSERT_LIST_MAX_HEIGHT_PX` を参照し、`edge-context-menu` の幅指定は `EDGE_CONTEXT_MENU_WIDTH` を直接渡す。

### 4. `ADR 0201` 増築防止チェックおよび既存 ADR の `superseded` 予定表

[root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の増築防止チェック項目に対する確認結果は次のとおりである。

- **(1) `UiTier`**: ノード、グループ、およびエッジの右クリックコンテキストメニューはいずれも `UiTier::Studio` のオンデマンドオーバーレイであり、常時可視要素ではない。
- **(2) 対象リージョンの常時表示上限**: `NodeEditorToolbar`（上限 `8` 件）ほか全 8 リージョンへの常時表示要素の追加は **0 件** である。
- **(3) 収容先**: 新規のボタンやツールバー項目を増設せず、既存の `ContextMenuFrame` の位置および高さ算出と縦スクロール安全弁のみを改修する。

本 ADR の実装 PR マージ時にステータス行および既存テストを更新する対象は次のとおりであり、本提案段階では既存 ADR を変更しない。

| 対象 ADR またはテスト | 現状態（`main` `4049a76`） | 置換または更新予定の内容 | 根拠 |
| --- | --- | --- | --- |
| [root ADR 0053](0053-node-delete-auto-reconnect-and-context-menu-clamp.md) | `Status: accepted-pending` | `実装すること / 2. コンテキストメニュー座標のキャンバス内クランプ`、`不変条件 / I2` および境界表、`受けいれ条件 / A2`、`テスト設計 / adr0053_i2_clamp_context_menu_keeps_menu_inside_canvas`、および `トレードオフ` の単調クランプ、固定高さ、および初回のみクランプ前提を本 ADR で置換（`kind: "replace"`、`I1` と `I3` は維持） | `docs/adr/0053-node-delete-auto-reconnect-and-context-menu-clamp.md:45-57, 98, 107-109, 115, 125, 132` |
| [root ADR 0119](0119-group-context-menu-and-buffer-preset-sync.md) | `Status: accepted` | `型とデータ構造` の `GROUP_CONTEXT_MENU_HEIGHT` が項目寸法定数からの算出値（`278.0` px）へ更新される旨を注記（定数名と `I1` のキャンバス内クランプ契約自体は維持） | `docs/adr/0119-group-context-menu-and-buffer-preset-sync.md:76-77` |
| `adr0053_node_delete_clamp.rs` | `assert_eq!((x1, y1), (600.0, 456.0));` | 反転導入に伴い `(780.0, 580.0)` の期待値を `(584.0, 440.0)` へ更新 | `crates/voxid-gui/tests/adr0053_node_delete_clamp.rs:235-237` |

## 実装しないこと

- サイドバーの `channel-context-menu`（`crates/voxid-gui/src/app/views/sidebar.rs:1291-1302`）、`OverflowMenuFrame`、および `AddNodePaletteMenuFrame` に対する反転クランプや高さ計算式の変更。
- `ModalFrame` および `ConfirmDialogFrame`、ならびにツールチップの座標計算変更。
- GPUI のレイアウト後サイズ計測を用いた次フレームでのメニュー座標補正（項目数に基づく動的高さ算出および寸法定数算出により単一フレームで確定する）。
- 本提案作成時点での既存 ADR（[root ADR 0053](0053-node-delete-auto-reconnect-and-context-menu-clamp.md)、[root ADR 0119](0119-group-context-menu-and-buffer-preset-sync.md)）のステータス行や `main` コードへの先行書き換え。

## 型とデータ構造

`crates/voxid-gui/src/ui/overlay.rs`、`crates/voxid-gui/src/node_editor/mod.rs`、および `crates/voxid-gui/src/node_editor/layout.rs` に導入または変更する定義は次のとおりである。

```rust
// crates/voxid-gui/src/ui/overlay.rs
pub struct ContextMenuFrame {
    id: &'static str,
    left_px: f32,
    top_px: f32,
    width_px: Option<f32>,
    min_width_px: Option<f32>,
    padding_px: f32,
    max_height_px: Option<f32>,
    bg_color: u32,
    border_color: u32,
    children: Vec<AnyElement>,
}

impl ContextMenuFrame {
    /// Caps menu height in logical pixels and enables vertical scrolling when content exceeds it.
    #[must_use]
    pub fn max_height_px(mut self, max_height_px: f32) -> Self;
}

// crates/voxid-gui/src/node_editor/mod.rs
pub(in crate::node_editor) use self::layout::{
    compatible_groups_for_node_menu, context_menu_height_for_items, node_context_menu_height,
    // 既存の再エクスポート項目は維持
};

const CONTEXT_MENU_CHROME_Y_PX: f32 = 10.0;
const CONTEXT_MENU_ITEM_HEIGHT_PX: f32 = 30.0;
const CONTEXT_MENU_ITEM_GAP_PX: f32 = 4.0;
const EDGE_CONTEXT_MENU_HEADER_HEIGHT_PX: f32 = 20.0;
const EDGE_INSERT_LIST_MAX_HEIGHT_PX: f32 = 220.0;
const EDGE_CONTEXT_MENU_DIVIDER_HEIGHT_PX: f32 = 9.0;
const EDGE_CONTEXT_MENU_WIDTH: f32 = 180.0;
const EDGE_CONTEXT_MENU_HEIGHT: f32 = CONTEXT_MENU_CHROME_Y_PX
    + EDGE_CONTEXT_MENU_HEADER_HEIGHT_PX
    + EDGE_INSERT_LIST_MAX_HEIGHT_PX
    + EDGE_CONTEXT_MENU_DIVIDER_HEIGHT_PX
    + CONTEXT_MENU_ITEM_HEIGHT_PX
    + 3.0 * CONTEXT_MENU_ITEM_GAP_PX; // 301.0 px
const NODE_CONTEXT_MENU_WIDTH: f32 = 156.0;
// NODE_CONTEXT_MENU_HEIGHT は削除
const GROUP_CONTEXT_MENU_WIDTH: f32 = 156.0;
const GROUP_CONTEXT_MENU_ITEM_COUNT: usize = 8;
const GROUP_CONTEXT_MENU_HEIGHT: f32 = context_menu_height_for_items(GROUP_CONTEXT_MENU_ITEM_COUNT); // 278.0 px

// crates/voxid-gui/src/node_editor/layout.rs
pub(super) const fn context_menu_height_for_items(item_count: usize) -> f32;

pub(super) fn node_context_menu_item_count(
    in_group: bool,
    has_selection: bool,
    compatible_group_count: usize,
) -> usize;

pub(super) fn node_context_menu_height(
    in_group: bool,
    has_selection: bool,
    compatible_group_count: usize,
) -> f32;

pub(super) fn compatible_groups_for_node_menu(
    graph: &AudioGraphConfig,
    channel_groups: &[voxid::config::ChannelGroup],
    node_id: &str,
    member_group_id: Option<&str>,
) -> Vec<(String, String)>;

pub fn clamp_context_menu_position(
    raw_x: f32,
    raw_y: f32,
    canvas_w: f32,
    canvas_h: f32,
    menu_w: f32,
    menu_h: f32,
) -> (f32, f32);
```

## 不変条件

- `I1`: `clamp_context_menu_position(raw_x, raw_y, canvas_w, canvas_h, menu_w, menu_h)` の戻り値 `(x, y)` は、正規化後サイズ `cw`（非有限または負値のとき `0.0`）、`ch`（非有限または負値のとき `0.0`）、`mw`（非有限または負値のとき `0.0`）、`mh`（同左）に対して常に `4.0 <= x <= (cw - mw - 4.0).max(4.0)` および `4.0 <= y <= (ch - mh - 4.0).max(4.0)`（非有限座標入力時は `4.0`）を満たし、さらに有限入力 `raw_x + mw + 4.0 > cw` では `raw_x - mw` を、有限入力 `raw_y + mh + 4.0 > ch` では `raw_y - mh` をクランプ前の候補座標として用いる。
- `I2`: `context_menu_height_for_items(n)` は項目数 `n` に対して狭義単調増加（`n >= 1` で `h(n + 1) - h(n) == 34.0`）であり、`node_context_menu_height` は `in_group`、`has_selection`、および `compatible_group_count` に応じた実描画項目数と 1 対 1 で一致し、`GROUP_CONTEXT_MENU_HEIGHT` は 8 項目分（`278.0` px）、`EDGE_CONTEXT_MENU_HEIGHT` は `301.0` px となる。
- `I3`: `ContextMenuFrame::max_height_px(h)` を設定した要素ツリーは、`h.is_finite()` のときに限り `max_h(px(h.max(0.0)))` と `.overflow_y_scroll()` を備え、未設定時および非有限値指定時は高さ上限制約を加えない。
- `I4`: `edge-context-menu`、`node-context-menu`、および `group-context-menu` の 3 種すべてが、右クリック時とレンダー時の双方で同じ幅定数と高さ（エッジとグループは項目寸法から算出した高さ定数、ノードは `node_context_menu_height`）による `clamp_context_menu_position` を適用し、さらに `ch > 0.0` のレンダー時に `max_height_px((ch - 8.0).max(80.0))` を適用するため、任意項目数かつ任意キャンバスサイズでメニューがキャンバス境界から逸脱せず縦スクロールで末尾項目へ到達できる。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `canvas = 800x600`, `menu = 196x140`, `raw = (780.0, 580.0)` | `(584.0, 440.0)` が返り、右端および下端超過分が左側および上側へ反転した上でマージン内に収まる | `I1` |
| `canvas = 800x600`, `menu = 156x278`, `raw = (100.0, 500.0)` | `(100.0, 222.0)` が返り、下端超過の `y` のみ上側へ反転し `x` は維持される | `I1` |
| `canvas = 800x600`, `menu = 156x278`, `raw = (640.0, 318.0)`（境界ちょうど） | 超過判定が偽となり、反転せず `(640.0, 318.0)` が返る | `I1` |
| `canvas = 800x600`, `menu = 156x278`, `raw = (641.0, 319.0)`（`1.0` px 超過） | 両軸で反転し `(485.0, 41.0)` が返る | `I1` |
| `canvas = 800x400`, `menu = 156x278`, `raw = (100.0, 200.0)`（反転時 `-78.0 < 4.0`） | 反転後に上端マージンへクランプされ `(100.0, 4.0)` が返る | `I1` |
| `canvas = 800x600`, `menu = 196x140`, `raw = (-10.0, -5.0)` および `(f32::NAN, f32::INFINITY)` | 双方とも `(4.0, 4.0)` が返る | `I1` |
| `canvas = (f32::NAN, -100.0)`, `menu = (f32::INFINITY, -20.0)`, `raw = (50.0, 50.0)` | サイズが `0.0` に正規化され、反転や NaN 伝播を起こさず `(4.0, 4.0)` が返る | `I1` |
| `canvas = 150x100`, `menu = 196x140`, `raw = (50.0, 50.0)`（極小キャンバス） | `(4.0, 4.0)` が返り、上限と下限の逆転を起こさない | `I1` |
| `context_menu_height_for_items(0, 1, 8)`、`node_context_menu_height`（`(false, false, 0)` と `(false, true, 3)`）、`GROUP_CONTEXT_MENU_HEIGHT`、および `EDGE_CONTEXT_MENU_HEIGHT` | 順に `10.0, 40.0, 278.0`、ノード `278.0` と `414.0`、グループ `278.0`、エッジ `301.0` となる | `I2` |
| `ContextMenuFrame::max_height_px` に `f32::NAN`、`f32::INFINITY`、および `-12.0` を指定 | 非有限値は上限制約を付与せず、負値は `0.0` px にクランプする | `I3` |
| 低高さキャンバス（`ch = 200.0` px）下端付近で 3 種メニュー（ノードは互換グループ 3 件あり）を開き描画 | 上側へ反転し、`y = 4.0` かつ実高さ上限が `192.0` px に抑えられ、縦スクロールで末尾の削除または解除項目へ到達できる | `I1, I2, I3, I4` |
| 極小高さキャンバス（`ch = 70.0` px）で `group-context-menu` を描画 | `max_height_px` が下限 `80.0` px にクランプされ、負または `0` の高さ上限にならない | `I3, I4` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで、`clamp_context_menu_position` の上側および左側反転、境界ちょうど（非反転）と `1.0` px 超過（反転）、反転後の左端および上端クランプ、座標とサイズ双方の負値および非有限入力の正規化、ならびに極小キャンバスのすべてが検証される。
- `A2`: `crates/voxid-gui` のユニットテストおよび静的コード検査で、`NODE_CONTEXT_MENU_HEIGHT` が廃止され、`EDGE_CONTEXT_MENU_HEIGHT`（`301.0` px）および `GROUP_CONTEXT_MENU_HEIGHT`（`278.0` px）が項目寸法定数から算出され、動的高さ算出ヘルパー（`context_menu_height_for_items`、`node_context_menu_item_count`、`node_context_menu_height`、`compatible_groups_for_node_menu`）が実項目数と一致する値を返すことが検証される。
- `A3`: `ContextMenuFrame::max_height_px` の有限正値指定時に高さ上限と縦スクロールが有効になり、負値指定時は `0.0` px にクランプされ、未指定時および非有限値指定時には上限制約が付与されないことが検証される。
- `A4`: `#[gpui::test]` 結合テストで、低高さおよび下端または右端付近のキャンバスで `edge-context-menu`、`node-context-menu`（互換グループあり）、および `group-context-menu` を開いたとき、3 種すべてでメニュー外枠がキャンバス内に収まり、`Delete` と `Ungroup` 項目が到達可能であること、ならびに `canvas_bounds` 縮小後の再レンダーで 3 種すべての位置と高さが追従して再クランプされることが検証される。
- `A5`: 更新した [adr0053_node_delete_clamp.rs](../../crates/voxid-gui/tests/adr0053_node_delete_clamp.rs) および新規 `adr0206_*` テストを含め、`cargo test -p voxid-gui` が全件パスする。

## テスト設計

- `adr0206_i1_a1_clamp_context_menu_flips_above_and_left_on_overflow`: `clamp_context_menu_position` に右端超過、下端超過、境界ちょうど、`1.0` px 超過、反転後の上端または左端割り込み、座標の負値と非有限値、キャンバスとメニューサイズの負値と非有限値、極小キャンバス、および同サイズ再クランプの冪等性を与え、境界表と一致する座標が返ることを検証する。
- `adr0206_i2_a2_dynamic_context_menu_heights_match_item_counts`: `context_menu_height_for_items(0, 1, 8)`（`10.0, 40.0, 278.0`）、`node_context_menu_item_count` と `node_context_menu_height`（`in_group`, `has_selection`, `compatible_group_count = 0..=3`）、`compatible_groups_for_node_menu`、`GROUP_CONTEXT_MENU_HEIGHT`（`278.0`）、および `EDGE_CONTEXT_MENU_HEIGHT`（`301.0`）を検証し、あわせて `node_editor/mod.rs` に `NODE_CONTEXT_MENU_HEIGHT` が定義されていないことを検査する。
- `adr0206_i3_a3_context_menu_frame_max_height_applies_scroll_safety_valve`: `#[gpui::test]` で `ContextMenuFrame` に多数項目を入れて `max_height_px(120.0)` 指定時、未指定時、`max_height_px(f32::NAN)`、および `max_height_px(-12.0)` を描画し、有限正値時のみ `debug_bounds` の高さが `120.0` px 以下、負値時は `0.0` px クランプ、未指定および非有限時は非制限となることを検証する。
- `adr0206_i1_i4_a4_all_three_node_editor_menus_flip_and_clamp_in_low_canvas`: `#[gpui::test]` で低高さキャンバス（`ch = 240.0` px 等）および互換グループありのグラフに対して `edge-context-menu`、`node-context-menu`、および `group-context-menu` をそれぞれキャンバス下端および右端付近で開き、3 種とも上側および左側へ反転すること、メニュー外枠 `debug_bounds` がキャンバス上下端内に収まり高さが `(ch - 8.0).max(80.0)` 以下で `ctx-edge-delete`、`ctx-node-delete`、および `ctx-group-ungroup` が存在すること、さらに `canvas_bounds` を縮小した再レンダーで 3 種すべての位置と高さが追従することを検証する。
- 既存テストの更新（`A5`）: `adr0053_i2_clamp_context_menu_keeps_menu_inside_canvas`（`adr0053_node_delete_clamp.rs:235-237`）の右下超過期待値を `(584.0, 440.0)` へ更新し、`cargo test -p voxid-gui` を実行する。

## トレードオフ

メニューが下端または右端を超過した際に `canvas - menu - 4.0` へ単調に押し戻す [root ADR 0053](0053-node-delete-auto-reconnect-and-context-menu-clamp.md) の方式を続けると、右クリックしたノードやエッジの真上をメニューが覆う。
本 ADR では `raw - menu` を候補として上側または左側へ反転したうえで `[4.0, max]` へクランプするため、ポインタ直下の対象を隠さずに開きつつ、反転先が上端または左端を越える場合でも境界外へはみ出さない。

また、GPUI のレイアウト計算後に実測高さを取り直して次フレームで位置補正する方式は、初期フレームでの位置飛びと 1 フレーム遅延によるチラつきを招く。
項目寸法定数と項目数から高さを算出し、想定を超過する低キャンバス時のみ `ContextMenuFrame::max_height_px` の縦スクロール安全弁で吸収する方式は、追加のレイアウト状態を持たずに初回フレームから安定した位置と操作性を保証する。

## 参考文献

なし
