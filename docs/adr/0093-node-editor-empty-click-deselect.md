# ADR 0093: ノードエディタ空白クリックによる選択解除と下部インスペクタ非表示

Status: proposed

## 文脈

voxid のノードエディタでは、ノードやエッジを選択するとキャンバス下部に選択対象用のインスペクタパネル（`node-inline-inspector`）が表示され、選択ノードの名称（`Input: in-in-4` 等）、`EN`、`BYP`、`Input Mode`、`Delete Node` などの操作項目が並ぶ。
また、ノード選択時にはキャンバス右上にフローティングのパラメータパネル（`inline-graph-param-panel`）も重畳表示される。

しかし現在の実装では、ノードを選択したあとにキャンバスの空白部分をクリックしても選択状態が解除されない。
キャンバス左クリック時のハンドラがエッジ選択（`GraphSelectionTarget::GraphEdge`）だけを解除し、ノード選択（`GraphSelectionTarget::GraphNode`）や配線待機状態（`pending_wire_from`）を残すためである。
その結果、一度ノードを選択すると下部インスペクタとフローティングパネルが消えず、作業面積を圧迫し続ける。

そこで本 ADR では、ノードエディタキャンバスの空白部分を左クリックしたときに選択状態と配線待機状態をまとめて解除し、下部インスペクタとフローティングパネルを非表示にする振る舞いを定める。
あわせて、キャンバスをパンするためのドラッグ操作および `Shift` ドラッグによる矩形選択（`marquee_select`）との区別規則を明確にする。

## 調査した事項

`main` ブランチ（コミット `3aa4f25`）の [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) と [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) を調査し、以下の事実を確かめた。

### 1. キャンバス空白部分のクリックとドラッグの現行処理

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1434-L1473) のキャンバス `on_mouse_down(MouseButton::Left, ...)` は、最初に `this.node_context_menu = None` と `this.edge_context_menu = None` を実行し（[1437〜1438 行目](../../crates/voxid-gui/src/node_editor.rs#L1437-L1438)）、`this.dragging_node.is_none()` のときに `hit_test_edge` を評価する（[1443〜1455 行目](../../crates/voxid-gui/src/node_editor.rs#L1443-L1455)）。
エッジにヒットしなかった場合、[1456〜1461 行目](../../crates/voxid-gui/src/node_editor.rs#L1456-L1461) は `matches!(this.state.graph_selection, Some(GraphSelectionTarget::GraphEdge { .. }))` のときだけ `this.state.graph_selection = None` とし、`GraphSelectionTarget::GraphNode(_)` をクリアしない。
続いて [1462〜1469 行目](../../crates/voxid-gui/src/node_editor.rs#L1462-L1469) は、`ev.modifiers.shift` が真なら `this.marquee_select = Some(((lx, ly), (lx, ly)))` を開始し、偽なら `this.selected_graph_nodes.clear()` を押下時点で即座に実行したうえで `this.panning_canvas = Some((px_x, px_y))` を設定する。

一方、ノードカード（[1820 行目](../../crates/voxid-gui/src/node_editor.rs#L1820)、[1855 行目](../../crates/voxid-gui/src/node_editor.rs#L1855)）、グループ枠ヘッダの操作ボタン領域（[1661〜1663 行目](../../crates/voxid-gui/src/node_editor.rs#L1661-L1663)）、および `inline-graph-param-panel`（[2242〜2244 行目](../../crates/voxid-gui/src/node_editor.rs#L2242-L2244)）は `on_mouse_down` で `cx.stop_propagation()` を呼ぶため、これらへのクリックはキャンバスの `on_mouse_down` に伝播しない。

### 2. ポインタ移動と離上時の状態更新

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1540-L1582) の `on_mouse_move` では、`this.panning_canvas` が `Some((last_x, last_y))` のときに `this.graph_pan` を更新したうえで `this.panning_canvas = Some((cur_x, cur_y))` へ直前座標を上書きする（[1576〜1581 行目](../../crates/voxid-gui/src/node_editor.rs#L1576-L1581)）。
そのため、`on_mouse_up` および `on_mouse_up_out`（[1583〜1594 行目](../../crates/voxid-gui/src/node_editor.rs#L1583-L1594)）から呼ばれる `handle_node_canvas_mouse_up`（[662〜729 行目](../../crates/voxid-gui/src/node_editor.rs#L662-L729)）の時点では、パン開始時の座標を参照できない。

さらに、`handle_node_canvas_mouse_up` の `marquee_select` 処理（[670〜691 行目](../../crates/voxid-gui/src/node_editor.rs#L670-L691)）は `!ev.modifiers.shift` のとき `self.selected_graph_nodes.clear()` を行って矩形内のノードを `selected_graph_nodes` に追加するが、`self.state.graph_selection` と `self.pending_wire_from` を更新もクリアもしない。
また、`self.pending_wire_from` はポートクリック（[1790〜1793 行目](../../crates/voxid-gui/src/node_editor.rs#L1790-L1793)）で設定されたあと、`Cancel Wire` ボタン（[1158〜1163 行目](../../crates/voxid-gui/src/node_editor.rs#L1158-L1163)）または配線完了（[851 行目](../../crates/voxid-gui/src/node_editor.rs#L851)）以外でクリアされない。

### 3. パネル描画条件とアプリ状態フィールド

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2190-L2203) では、下部インスペクタ `node-inline-inspector` が `.when_some(self.state.graph_selection.as_ref(), ...)` で描画されており、`self.state.graph_selection` が `None` であれば `render_graph_inspector`（[2342〜2400 行目](../../crates/voxid-gui/src/node_editor.rs#L2342-L2400)）を含めて一切描画されない。
同様に、フローティングパネル `inline-graph-param-panel`（[1965〜1969 行目](../../crates/voxid-gui/src/node_editor.rs#L1965-L1969)、[2206〜2260 行目](../../crates/voxid-gui/src/node_editor.rs#L2206-L2260)）も `if let Some(GraphSelectionTarget::GraphNode(selected_id)) = &selected` で描画されており、`self.state.graph_selection` が `None` になると非表示になる。

なお、`VoxidApp`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1083) および [1177〜1178 行目](../../crates/voxid-gui/src/app.rs#L1177-L1178)）は現在 `panning_canvas: Option<(f32, f32)>`、`selected_graph_nodes: BTreeSet<String>`、`marquee_select: Option<((f32, f32), (f32, f32))>` を保持している。

## 実装すること

### 1. 空白クリック判定とパン開始座標の保持

左ドラッグによるキャンバスパンと空白部分の単クリックを区別するため、`VoxidApp` にパン開始座標 `pan_start_pos: Option<(f32, f32)>` を追加し、画面座標のクリック判定しきい値 `CANVAS_CLICK_DRAG_THRESHOLD_PX = 4.0` と純粋関数 `is_canvas_empty_click` を定義する。
`is_canvas_empty_click(start, end)` は `start` と `end` のユークリッド距離が `CANVAS_CLICK_DRAG_THRESHOLD_PX` 以下（`dx.hypot(dy) <= CANVAS_CLICK_DRAG_THRESHOLD_PX`）のとき `true` を返し、いずれかの成分が非有限値（`NaN` など）またはしきい値超過のときは `false` を返す。

### 2. 各選択状態とメニューのクリア条件

ノードエディタの選択状態を一括解除するヘルパー `VoxidApp::clear_graph_selection(&mut self)` を追加し、`self.state.graph_selection = None`、`self.selected_graph_nodes.clear()`、`self.pending_wire_from = None`、`self.node_context_menu = None`、および `self.edge_context_menu = None` を実行する。
その上で、キャンバスイベントの振る舞いを次のとおり統一する。

1. **左ボタン押下（`on_mouse_down(MouseButton::Left, ...)`）**: `this.node_context_menu` と `this.edge_context_menu` は従来どおり押下時に即座に `None` へクリアする。`this.dragging_node.is_none()` かつ `hit_test_edge` がミスしたとき、`GraphEdge` のみの早期クリアおよび `this.selected_graph_nodes.clear()` の先行実行は行わない。`ev.modifiers.shift` が真なら `this.marquee_select` を開始し、偽なら `this.panning_canvas = Some((px_x, px_y))` と `this.pan_start_pos = Some((px_x, px_y))` を同時に設定する。
2. **右ボタン押下（`on_mouse_down(MouseButton::Right, ...)`）**: 従来どおり `this.node_context_menu` と `this.edge_context_menu` を即座に `None` へクリアし、エッジにヒットした場合のみエッジ選択と `edge_context_menu` を設定する。
3. **通常左クリックまたはパン終了（`handle_node_canvas_mouse_up`）**: `self.pan_start_pos.take()` が `Some(start)` を返したとき、`ev.position` を終点 `end` として `is_canvas_empty_click(start, end)` を評価する。`true`（移動距離 `4.0` px 以下）であれば空白クリックと判定して `self.clear_graph_selection()` を呼び出す。`false`（移動距離 `4.0` px 超のパンドラッグ）であれば `self.state.graph_selection`、`self.selected_graph_nodes`、および `self.pending_wire_from` を維持する。
4. **矩形選択終了（`handle_node_canvas_mouse_up` の `marquee_select`）**: 矩形ヒット判定のあと、`!ev.modifiers.shift` かつ `self.selected_graph_nodes.is_empty()` であれば `self.clear_graph_selection()` を呼び出し、単体選択や配線待機状態が残らないようにする。`ev.modifiers.shift` が真のまま既存選択を保持した場合、または矩形が 1 件以上のノードにヒットした場合は既存の選択状態を維持する。

### 3. 下部インスペクタとフローティングパネルの連動非表示

空白クリックによって `clear_graph_selection()` が `self.state.graph_selection = None` を設定し `cx.notify()` で再描画が走ると、`.when_some(self.state.graph_selection.as_ref(), ...)` を描画条件とする `node-inline-inspector` と、`GraphSelectionTarget::GraphNode` を描画条件とする `inline-graph-param-panel` の双方が非表示になる。

なお、本 ADR の実装完了時には [docs/specifications.md](../specifications.md) のノードエディタ節へ空白クリックによる選択解除とパネル非表示の仕様を追記する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- 右クリックによる空白キャンバス押下時の `state.graph_selection` や `selected_graph_nodes` の解除（右クリックはコンテキストメニューの開閉と閉じる操作に限定する）。
- `Escape` キー押下時のグラフ選択解除の追加（本 ADR はキャンバス空白クリックによる選択解除に限定する）。
- 複数ノード選択（`selected_graph_nodes`）専用のマルチノードインスペクタパネルの新設。
- `CANVAS_CLICK_DRAG_THRESHOLD_PX` の設定ファイル（`VoxidConfig`）への外出しとユーザー設定化。

## 型とデータ構造

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` にパン開始座標フィールドを追加し（初期値 `None`）、[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) に定数、純粋関数、およびクリアメソッドを追加する。

```rust
// crates/voxid-gui/src/app.rs (VoxidApp)
pub(crate) pan_start_pos: Option<(f32, f32)>,
```

```rust
// crates/voxid-gui/src/node_editor.rs
pub(crate) const CANVAS_CLICK_DRAG_THRESHOLD_PX: f32 = 4.0;

pub(crate) fn is_canvas_empty_click(start: (f32, f32), end: (f32, f32)) -> bool {
    let dx = end.0 - start.0;
    let dy = end.1 - start.1;
    dx.hypot(dy) <= CANVAS_CLICK_DRAG_THRESHOLD_PX
}

impl VoxidApp {
    pub(crate) fn clear_graph_selection(&mut self) {
        self.state.graph_selection = None;
        self.selected_graph_nodes.clear();
        self.pending_wire_from = None;
        self.node_context_menu = None;
        self.edge_context_menu = None;
    }
}
```

## 不変条件

- `I1`: `is_canvas_empty_click(start, end)` は 2 点間のユークリッド距離が `4.0` px 以下のとき `true`、それを超えるときおよび非有限値を含むとき `false` を返す。
- `I2`: `clear_graph_selection` 実行後は `self.state.graph_selection`、`self.pending_wire_from`、`self.node_context_menu`、`self.edge_context_menu` がすべて `None` となり、`self.selected_graph_nodes` が空となる。
- `I3`: キャンバスの空白部分を左クリック（`pan_start_pos` から離上座標までの移動距離が `4.0` px 以下）したときは `clear_graph_selection` が実行されて下部インスペクタ `node-inline-inspector` と `inline-graph-param-panel` が非表示になり、移動距離が `4.0` px を超えるパンドラッグ時は `state.graph_selection`、`selected_graph_nodes`、および `pending_wire_from` が保持される。
- `I4`: `marquee_select` 完了時に `!ev.modifiers.shift` かつ `selected_graph_nodes` が空のときは `state.graph_selection` と `pending_wire_from` がクリアされ、1 件以上のノードがヒットしたときまたは `ev.modifiers.shift` で既存選択が残るときは解除されない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 開始点と終了点が同一座標 `(100.0, 200.0)` | `is_canvas_empty_click` が `true` を返す | I1 |
| 開始点 `(100.0, 200.0)`、終了点 `(104.0, 200.0)`（ちょうど 4.0 px） | `is_canvas_empty_click` が `true` を返す | I1 |
| 開始点 `(100.0, 200.0)`、終了点 `(104.1, 200.0)` または `f32::NAN` | `is_canvas_empty_click` が `false` を返す | I1 |
| `GraphNode`、`selected_graph_nodes`、`pending_wire_from`、各メニューがすべて設定された状態で `clear_graph_selection` を呼ぶ | すべて `None` または空になる | I2 |
| ノード選択中にキャンバス空白を左クリック（移動 0.0 px） | `graph_selection` 等がすべて解除され、下部インスペクタとフローティングパネルが消える | I2, I3 |
| ノード選択中にキャンバス空白を 20.0 px パンドラッグして離上 | `graph_selection`、`selected_graph_nodes`、`pending_wire_from` が維持される | I3 |
| `Shift` なしの `marquee_select` でノード 0 件にヒット | `selected_graph_nodes`、`graph_selection`、`pending_wire_from` がすべてクリアされる | I4 |
| `marquee_select` で 1 件以上のノードにヒット | ヒットしたノード群が `selected_graph_nodes` に保持される | I4 |

## 受けいれ条件

- `A1`: ノードまたはエッジを選択して下部インスペクタ（`node-inline-inspector`）および `inline-graph-param-panel` が表示された状態から、ノードエディタキャンバスの空白部分を左クリックすると選択状態と配線待機状態がすべて解除され、下部インスペクタとフローティングパネルが即座に非表示になる。
- `A2`: キャンバス空白部分を `4.0` px を超えてドラッグしてパンした場合は、選択中のノード、複数選択集合、および配線待機状態が解除されない。
- `A3`: `is_canvas_empty_click`、状態クリア、およびクリックとパンの境界を検証する自動テストがすべて通過する。

## テスト設計

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) のテストモジュールに以下の単体テストを追加する。

- `adr0093_i1_canvas_empty_click_threshold_boundaries`: 移動距離 `0.0` px、`4.0` px（境界）、`4.1` px（超過）、斜め方向（`(3.0, 4.0)` で `5.0` px）、および `NaN` 入力に対する `is_canvas_empty_click` の返り値を検証する。
- `adr0093_i2_clear_graph_selection_resets_all_targets`: `state.graph_selection`（`GraphNode` および `GraphEdge`）、`selected_graph_nodes`、`pending_wire_from`、`node_context_menu`、`edge_context_menu` を設定した状態から `clear_graph_selection` を呼び、すべてが `None` または空になることを検証する。
- `adr0093_i3_empty_click_deselects_while_pan_drag_preserves_selection`: `pan_start_pos` を設定した状態で `is_canvas_empty_click` 条件が成立する終点と超過する終点の双方について、クリック時のみ選択解除されパンドラッグ時は選択と `pending_wire_from` が維持されることを検証する。
- `adr0093_i4_marquee_empty_hit_clears_selection_without_shift`: ノードにヒットしない `marquee_select` 完了時に、`!shift` であれば `state.graph_selection` と `pending_wire_from` も含めて解除され、ノードにヒットした場合および `shift` 保持時は維持されることを検証する。

手動確認（`A1`）では、実機ウィンドウで `Input` ノードを選択して下部に `Input: in-in-4` 等を含むインスペクタが表示された状態から、ノードエディタの空白部分を左クリックしてインスペクタとフローティングパネルが消えること、および空白ドラッグでパンしたときは選択が消えないことを確認する。

## トレードオフ

選択解除の判定を `on_mouse_down` ではなく `handle_node_canvas_mouse_up` へ移し、`4.0` px の移動しきい値でクリックとパンを区別する設計を採った。
`on_mouse_down` 時点で即座に解除する案と比べると、`pan_start_pos` フィールドの追加と離上時の距離判定が 1 段増える。
しかし、パン操作のたびに選択中のノードと下部インスペクタが消える不便を防ぎつつ、クリック時は確実に非表示へ戻せる利点が上回るため本方式を採用した。

## 参考文献

- なし（既存の [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) のイベント処理と描画条件に基づく）
