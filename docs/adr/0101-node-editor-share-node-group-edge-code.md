# ADR 0101: ノードエディタの素のノード、グループ、およびエッジの共通化

Status: accepted

## 文脈

voxid のノードエディタ（`crates/voxid-gui/src/node_editor.rs`）では、素のノードとノードグループがともに `GraphPortRef` の端点としてエッジで接続され、キャンバス上で選択、移動、有効化とバイパスの切替、および配線操作の対象となる。
そのため、画面上の振る舞いとデータ整合性を保つには、素のノードとグループが同じ幾何計算と UI ロジックを共有している必要がある。

しかし現状のコードでは、ポート描画、エッジ座標の計算、エッジ上へのノード挿入、ドラッグ移動とスナップ、およびヘッダ操作が素のノードとグループで別々に実装されている。
その結果、配線待機中のポート背景色の不一致や、グループ接続エッジに対するノード挿入の失敗など、重複と振る舞いの乖離が生じている。

そこで本 ADR では、素のノード、ノードグループ、およびエッジの共通データ構造、純粋関数、および UI ヘルパを定義し、重複した実装を統合する設計を定める。

## 調査した事項

`main`（コミット `f522eb0`）の [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs)、[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs)、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)、および別ワークツリー上の `ADR 0098` 設計を確認し、以下の事実を確かめた。

### すでに共有されている箇所

- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L153-L156) の `GraphPortRef` は `node_id` フィールドにノード ID とグループ ID の双方を格納し、エッジ表現を共通化している。
- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L524-L655) の `validate_and_sort` は、[endpoint_ports](../../crates/voxid/src/graph.rs#L774-L786) と [validate_port_ref](../../crates/voxid/src/graph.rs#L1014-L1055) を使って `nodes` と `node_groups` のポート解決、方向検証、およびトポロジカルソートを共通処理している。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1709-L1720) ではノードとグループのスクリーン矩形を `endpoint_rects` マップへ統合し、[hit_test_edge_with_widths](../../crates/voxid-gui/src/node_editor.rs#L621-L653) および右クリックコンテキストメニュー（[1939〜1960 行目](../../crates/voxid-gui/src/node_editor.rs#L1939-L1960)）がノード間、グループ間、および両者間のエッジを共通で判定している。

### 重複および未共有の箇所

- **ポート描画とクリック配線**：グループの `in` と `out` ポート（[2190〜2265 行目](../../crates/voxid-gui/src/node_editor.rs#L2190-L2265)）と素のノードのポート行（[2287〜2364 行目](../../crates/voxid-gui/src/node_editor.rs#L2287-L2364)）が別々に記述されている。共通のスタイル定義（`WCAG_TARGET_MIN_PX`、`IconKind::PortPin`、余白）が 4 箇所に重複し、入力ポートの配線待機時背景色がグループでは `ACCENT_BLUE`、素のノードでは `ACCENT_GREEN` と食い違っている。また、グループポートには `on_mouse_down` の `cx.stop_propagation()` があるが、素のノードのポートにはない。
- **エッジ座標計算とエッジ上ノード挿入**：[edge_bezier_geometry_with_width](../../crates/voxid-gui/src/node_editor.rs#L567-L582) は `hit_test_edge_with_widths` のみから呼ばれ、キャンバス描画ループ（[1804〜1824 行目](../../crates/voxid-gui/src/node_editor.rs#L1804-L1824)）は同じ 3 次ベジェ始点、終点、および制御点計算をインラインで重複させている。さらに、[compute_insert_node_on_edge](../../crates/voxid-gui/src/node_editor.rs#L529-L563) は端点の座標を `graph.nodes` のみから検索しているため、グループに接続されたエッジでは端点が見つからず失敗する。なお、`port_pin_position_world` という関数は現在のコードベースに存在しない。
- **ドラッグ移動、スナップ、およびクランプ**：[snap_node_position](../../crates/voxid-gui/src/node_editor.rs#L657-L695) は他ノードの座標のみを整列候補とし、非負座標へのクランプを持たない。`main` にはグループドラッグが未実装であり、`ADR 0098` の設計ではグループ専用の `dragging_group`、`dragging_group_raw`、および `snap_group_position`（非負クランプとノードおよびグループ双方への整列）を別系統として追加する構成になっている。
- **ヘッダ描画、選択状態、および削除**：素のノードのヘッダ（[2444〜2512 行目](../../crates/voxid-gui/src/node_editor.rs#L2444-L2512)）はタイトルの `truncate()` と `with_truncated_tooltip`、`ON/OFF` および `BYP` トグルの `with_abbreviated_tooltip` を持つが、グループヘッダ（[2120〜2189 行目](../../crates/voxid-gui/src/node_editor.rs#L2120-L2189)）はこれらを欠いている。また、選択状態もノードとエッジの `state.graph_selection` に対してグループは独立した `selected_graph_group`（[app.rs 1172 行目](../../crates/voxid-gui/src/app.rs#L1172)）に分かれており、[handle_node_canvas_mouse_up](../../crates/voxid-gui/src/node_editor.rs#L894-L918) の矩形選択は `graph.nodes` のみを対象とし、[delete_selected_graph_target](../../crates/voxid-gui/src/node_editor.rs#L1092-L1141) は `state.graph_selection` が空のときだけ `selected_graph_group` を参照する。

## 実装すること

### 1. 共通端点境界とエッジ幾何の統合

`crates/voxid-gui/src/node_editor.rs` に、ノード ID とグループ ID のいずれを受け取ってもワールド座標上の矩形 `(x, y, width, height)` を返す純粋関数 `endpoint_bounds_world` を導入する。
素のノードの場合は `(node.position.x, node.position.y, NODE_WIDTH, node_card_height_for_group_state(node, in_group))` を返し、グループの場合は `compute_group_bounds(group, &graph.nodes)` を返す。

`compute_insert_node_on_edge` は `graph.nodes` の直接検索をやめ、`endpoint_bounds_world` から始点と終点の中心座標を取得する。
これにより、ノード間だけでなく、グループを含むエッジへのノード挿入も同一経路で動作する。

キャンバスのエッジ描画ループ（[1804〜1824 行目](../../crates/voxid-gui/src/node_editor.rs#L1804-L1824)）は、インラインの制御点計算を廃して `edge_bezier_geometry_with_width` を直接呼び出す。
これにより、描画と `hit_test_edge_with_widths` の幾何計算を 1 箇所に保つ。

### 2. 共通ポートチップ描画ヘルパ

ポート描画の 4 箇所の重複を解消するため、方向（入力または出力）、対象 `GraphPortRef`、表示ラベル、デバッグ ID、および配線状態を受け取る共通ヘルパ `render_graph_port_chip` を導入する。
入力ポートの配線待機時背景色は `ACCENT_GREEN`、出力ポートの配線開始元ハイライト色は `ACCENT_AMBER`、通常時は `BG_TRACK` に統一する。

`render_graph_port_chip` は `on_mouse_down(MouseButton::Left, ...)` で必ず `cx.stop_propagation()` を呼び、ポート押下時に親のノードカードやグループ枠のドラッグ開始へ伝播しないようにする。
クリック処理もヘルパ内で共通化し、入力ポートは `complete_wire_to(port_ref)`、出力ポートは `pending_wire_from = Some(port_ref)` を実行する。

### 3. 共通スナップ、クランプ、およびドラッグ移動

`snap_node_position` と `ADR 0098` で導入される `snap_group_position` を、共通関数 `snap_endpoint_position` に統合する。
`snap_endpoint_position` は移動対象 ID（ノード ID またはグループ ID）、未スナップ座標、および `AudioGraphConfig` を受け取り、まず `x >= 0.0` かつ `y >= 0.0` へ非負クランプした上で、移動対象自身を除く全ノードと全グループの座標に対して `NODE_ALIGN_THRESHOLD_PX`（`10.0` px）以内の整列スナップを適用し、整列しない軸を `NODE_GRID_SNAP_PX`（`16.0` px）のグリッドに丸める。

`VoxidApp` のドラッグ状態は `EndpointDragTarget`（`Node(String)` または `Group(String)`）を用いた共通状態へ統合し、キャンバスの `on_mouse_move` と `handle_node_canvas_mouse_up` でのズーム換算デルタ計算、未スナップ座標保持、および移動有無による Undo 記録判定を単一の処理経路で実行する。

### 4. 共通ヘッダと選択状態の統合

ノードカードとグループ枠のヘッダ描画を共通ヘルパ `render_endpoint_header` にまとめる。
タイトル領域には `flex_1()`、`min_w(px(0.0))`、`truncate()`、および `with_truncated_tooltip` を共通適用し、`ON/OFF` と `BYP` の各ボタンには `small_toggle`、`with_abbreviated_tooltip`、および `on_mouse_down` での `cx.stop_propagation()` を共通適用する。

グループ枠の矩形選択と削除の整合を保つため、`handle_node_canvas_mouse_up` の矩形選択判定では `endpoint_bounds_world` を使ってノードと同様にグループ枠の交差判定も行い、選択時は `selected_graph_group` を更新する。

## 実装しないこと

- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) の `GraphPortRef`、`AudioGraphConfig` の TOML スキーマ、および検証ロジックの変更。
- グループ枠に対する右クリックコンテキストメニューの新規追加、および複数グループの同時選択機能。
- `Splitter` や `Mixer` など複数ポートを持つノードにおけるポートごとの個別 Y 座標オフセット計算（既存の `NODE_HEADER_HEIGHT + 12.0` 基準を共通化の範囲とする）。

## 型とデータ構造

`crates/voxid-gui/src/node_editor.rs` に以下の型および共通関数を追加または統合する。

```rust
/// ドラッグ移動やスナップの対象となるキャンバス上の端点種別。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EndpointDragTarget {
    Node(String),
    Group(String),
}

/// 共通ポートチップの入出力方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PortChipDirection {
    Input,
    Output,
}

/// ノード ID またはグループ ID からワールド座標の矩形 `(x, y, width, height)` を返す。
pub fn endpoint_bounds_world(
    graph: &AudioGraphConfig,
    endpoint_id: &str,
) -> Option<(f32, f32, f32, f32)>;

/// ノードとグループ共通の非負クランプ、整列スナップ、およびグリッドスナップを計算する。
pub fn snap_endpoint_position(
    raw: NodePosition,
    moving_endpoint_id: Option<&str>,
    graph: &AudioGraphConfig,
) -> (NodePosition, Option<f32>, Option<f32>);
```

`VoxidApp`（`crates/voxid-gui/src/app.rs`）のドラッグ状態は以下のように統合する。

```rust
pub(crate) dragging_endpoint: Option<(EndpointDragTarget, f32, f32)>,
pub(crate) dragging_endpoint_raw: Option<NodePosition>,
```

## 不変条件

- `I1`: `endpoint_bounds_world` は `graph.nodes` と `graph.node_groups` のいずれの ID に対しても有効な `(x, y, width, height)` を返し、`compute_insert_node_on_edge` はノード間、グループ間、およびノードとグループ間のいずれのエッジでも端点座標を解決して中点にノードを挿入する。
- `I2`: エッジ描画と `hit_test_edge_with_widths` は同一の `edge_bezier_geometry_with_width` を呼び出し、同一の `(from, from_width_screen, to, zoom)` に対して始点、第 1 制御点、第 2 制御点、および終点が完全に一致する。
- `I3`: `render_graph_port_chip` で描画される素のノードとグループのポートは、入力ポートの配線待機中背景色が `ACCENT_GREEN`、出力ポートの配線開始元背景色が `ACCENT_AMBER` であり、双方とも左押下でイベント伝播を停止する。
- `I4`: `snap_endpoint_position` は移動対象がノードかグループかを問わず、常に `x >= 0.0` かつ `y >= 0.0` にクランプし、`NODE_ALIGN_THRESHOLD_PX` 以内の他ノードまたは他グループ座標に整列させ、それ以外の軸を `NODE_GRID_SNAP_PX` に丸める。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空の `AudioGraphConfig` に対して `endpoint_bounds_world(&graph, "missing")` を呼ぶ | `None` を返す | `I1` |
| グループ `grp-1` からノード `n-out` へのエッジに対して `compute_insert_node_on_edge` を呼ぶ | 挿入計画が `Ok` となり、新ノードが両端点の中心付近に配置される | `I1` |
| `from = (100.0, 80.0)`、`from_width_screen = 260.0`、`to = (500.0, 140.0)`、`zoom = 1.0` で描画側とヒット判定側を比較する | 4 点の座標が誤差なく一致する | `I2` |
| `pending_wire_from = Some(...)` の状態で素のノードの `in` とグループの `in` を描画する | 両ポートの背景色がともに `ACCENT_GREEN` になる | `I3` |
| `raw = NodePosition { x: -24.0, y: 123.0 }` を既存グループ座標 `(120.0, 120.0)` の近くで `snap_endpoint_position` に渡す | `x = 0.0` にクランプされ、`y = 120.0` に整列スナップし、`guide_y = Some(120.0)` を返す | `I4` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで、`endpoint_bounds_world` がノードとグループの双方を解決し、`compute_insert_node_on_edge` がグループ接続エッジへノードを挿入できることが検証される。
- `A2`: `crates/voxid-gui` のユニットテストで、エッジ描画と `hit_test_edge_with_widths` が共通の `edge_bezier_geometry_with_width` に基づく同一座標を扱うことが検証される。
- `A3`: `crates/voxid-gui` の GPUI ヘッドレステストで、素のノードのポートとグループのポートが配線待機中に同一のハイライト色（`ACCENT_GREEN`）になり、ポート左押下で親要素のドラッグが開始されないことが検証される。
- `A4`: `crates/voxid-gui` のユニットテストで、`snap_endpoint_position` がノードとグループの双方に対して非負クランプ、相互整列スナップ、およびグリッドスナップを共通で適用することが検証される。

## テスト設計

テスト名は `adr` スキルの規則に従い、不変条件および受けいれ条件の番号を接頭辞に含める。

- `adr0101_i1_a1_endpoint_bounds_and_insert_on_group_edge`: 空グラフで `None` を返すこと、ノードとグループ双方の境界を返すこと、およびグループ接続エッジに対して `compute_insert_node_on_edge` が成功することを検証する。
- `adr0101_i2_a2_edge_geometry_shared_between_draw_and_hit_test`: `edge_bezier_geometry_with_width` が返す 4 点と `hit_test_edge_with_widths` の判定中心が一致することを検証する。
- `adr0101_i3_a3_shared_port_chip_highlight_and_stop_propagation`: GPUI ヘッドレステストで素のノードとグループの入力ポートが配線待機中に同じ背景色になり、ポート押下でドラッグが発火しないことを検証する。
- `adr0101_i4_a4_snap_endpoint_position_clamps_and_aligns_nodes_and_groups`: 負座標のクランプ、ノードとグループ間の相互整列スナップ、およびグリッドスナップを検証する。

## トレードオフ

素のノードとグループのドラッグ状態を `EndpointDragTarget` に統合すると、既存の `dragging_node` を参照しているテストや呼び出し箇所の更新が必要になる。
しかし、座標換算、スナップ、Undo 判定の二重管理をなくすことで、今後のキャンバス操作修正が片側だけに漏れる不具合を防げるため統合を優先した。

また、入力ポートの配線待機色を `ACCENT_GREEN` に統一することで、従来のグループ入力ポート（`ACCENT_BLUE`）から色が変わる。
出力ポート（`ACCENT_AMBER`）や通常のエッジ線（`ACCENT_BLUE`）と視覚的に区別しやすいため、`ACCENT_GREEN` へ統一する判断とした。

## 参考文献

なし
