# ADR 0120: 自動整列におけるグループエンドポイント統合と非重複配置

Status: superseded [{"part":"境界の表の「グループを持たない直列グラフ」の行のうち、y がグループを扱わない整列と同じになること","by":["docs/adr/0297-align-main-flow-and-reserve-edge-lanes.md"],"kind":"replace"}]

## 文脈

現行のノードエディタでは、`Auto Align` ボタンを実行しても `node_groups` に属するグループが自動整列の対象に含まれない。
そのため、グループが元の位置へ取り残されて隣接ノードと重なったり、グループ内のメンバーノードが個別の孤立ノードとして移動されてグループ枠が異常に引き伸ばされたりする事象が起きている。

この問題には二つの原因がある。
第一に、`compute_auto_align_positions` が `graph.node_groups` を参照せず、グループ所属ノードも独立ノードと同じく `mid_ids` へ登録して `indegree == 0` の列 1 へ配置する。
第二に、呼び出し元の `auto_align_graph` が `node.position` のみを更新し、`group.position` の更新および `layout_group_members` によるメンバー再配置を行わない。
さらに、横方向の列座標が固定ピッチ `AUTO_ALIGN_COL_PITCH_X`（`240.0` px）の等差数列であるため、幅 `260.0` px 以上のグループを配置すると次の列のノードと水平方向に重なる。

そこで本 ADR では、グループを単一のエンドポイントとしてトポロジカル列割り当てへ統合し、全スタンドアロンノードとグループの間で水平と垂直の両方に重なりを生じない自動整列仕様を定める。

## 調査した事項

`adr-proposals`（コミット `192e8b3`）の [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) を調査し、以下の事実を確かめた。

- **グループを無視した列割り当て**: `compute_auto_align_positions`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1050-L1130)）は `graph.nodes` のみを走査し、`Input` と `Output` 以外の全ノードを `mid_ids` へ入れている。エッジはグループ ID に接続されるため、グループ所属ノードは `indegree == 0` として扱われ、列 1 へ移動する。
- **固定ピッチによる水平重なり**: 同関数（1121 行目）は列 `col` の X 座標を `AUTO_ALIGN_START_X + col as f32 * AUTO_ALIGN_COL_PITCH_X`（`32.0 + col * 240.0`）で算出している。一方、`compute_group_bounds`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L217-L252)）が返すグループ幅は最小でも `GROUP_MIN_WIDTH = 260.0` px であり、`AUTO_ALIGN_COL_PITCH_X = 240.0` px を超過する。
- **グループ座標とメンバー座標の未更新**: `auto_align_graph`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L3997-L4031)）は `compute_auto_align_positions` の戻り値で `next.nodes` の `position` のみを書き換えており、`next.node_groups` の `position` 更新および `layout_group_members`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L254-L263)）の呼び出しを行わない。
- **既存の縦方向ギャップとグリッドスナップ**: [ADR 0065](0065-node-editor-auto-layout-vertical-gap.md) により、`AUTO_ALIGN_START_X = 32.0`、`AUTO_ALIGN_START_Y = 32.0`、`AUTO_ALIGN_COL_PITCH_X = NODE_WIDTH + 64.0`（`240.0` px）、`AUTO_ALIGN_MIN_VERTICAL_GAP_PX = CANVAS_GRID_STEP_PX`（`32.0` px）、および `NODE_GRID_SNAP_PX = 16.0` px が定義されている。
- **既存テストの依存**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L4870-L5009) の `adr0065_i1_...`、`adr0065_i2_...`、`adr0065_i3_...` および [crates/voxid-gui/tests/adr0045_node_editor_ux.rs](../../crates/voxid-gui/tests/adr0045_node_editor_ux.rs#L226-L303) は `compute_auto_align_positions(&graph)` を直接呼び出して戻り値の `BTreeMap<String, NodePosition>` を検証している。

## 実装すること

### 1. `apply_auto_align_layout` の導入と `auto_align_graph` の更新

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) に `pub fn apply_auto_align_layout(graph: &mut AudioGraphConfig) -> bool` を新設する。
この関数は、スタンドアロンノード座標、`group.position`、およびグループ内メンバーノード座標をまとめて更新し、いずれかの座標が `f32::EPSILON` を超えて変化したときに `true`、変化がないときに `false` を返す。

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `auto_align_graph` は、`compute_auto_align_positions` ではなく `apply_auto_align_layout(&mut next)` を呼び出し、戻り値が `false` のときは `bridge.set_graph` を呼ばずに `false` を返す。

既存の `compute_auto_align_positions(graph: &AudioGraphConfig) -> BTreeMap<String, NodePosition>` は、複製した `graph` に `apply_auto_align_layout` を適用したうえで、全ノード（グループ内メンバーの更新後座標を含む）および全グループ ID の最終 `NodePosition` を格納したマップを返す互換関数として維持する。

### 2. グループをエンドポイントとしたトポロジカル列割り当て

`mid_ids` の構築時、グループ所属ノード（`is_node_in_any_group(&node.id, &graph.node_groups)` が `true` のノード）は `mid_ids` から除外する。
代わりに、各 `NodeGroupConfig` の `id` を `mid_ids` へ登録し、`graph.edges` の `from.node_id` および `to.node_id` に現れるグループ ID をトポロジカルソートの対象に含める。

これにより、`Input`（列 `0`）、中間エンドポイント（スタンドアロン中間ノードおよびグループ、列 `1..=max_mid_col`）、`Output`（列 `max_mid_col + 1`）の階層が決まる。
なお、`compute_group_bounds` の幅および高さがメンバーの配置に依存するため、列配置の計算前に各グループのメンバー配置を `layout_group_members` 相当の順序で正規化した寸法を基準として用いる。

### 3. 累積幅に基づく列 X 座標と実高に基づく縦積み Y 座標

列 `c` の X 座標 `col_x[c]` は、`col_0 = AUTO_ALIGN_START_X` を起点として累積的に決定する。
次の列 `c + 1` の X 座標は、列 `c` に属する全エンドポイント（スタンドアロンノード幅 `NODE_WIDTH`、グループ幅 `compute_group_bounds` の `width`）の最大幅 `max_endpoint_width(c)` を用いて次の式で算出する。

```
col_{c+1} = ceil_to_grid(
    col_c + max(AUTO_ALIGN_COL_PITCH_X, max_endpoint_width(c) + AUTO_ALIGN_MIN_HORIZONTAL_GAP_PX),
    NODE_GRID_SNAP_PX,
)
```

ここで `AUTO_ALIGN_MIN_HORIZONTAL_GAP_PX: f32 = 64.0` と定める。
列 `c` に標準ノード（幅 `176.0` px）しか存在しないときは `176.0 + 64.0 = 240.0 = AUTO_ALIGN_COL_PITCH_X` となるため、[ADR 0065](0065-node-editor-auto-layout-vertical-gap.md) の列間ピッチ `240.0` px がそのまま保たれる。
一方、幅 `260.0` px 以上のグループを含む列では `max_endpoint_width(c) + 64.0` を `NODE_GRID_SNAP_PX`（`16.0` px）へ切り上げた間隔が確保され、次の列のエンドポイントと水平方向に重ならない。

各列の縦方向配置では、その列に属する全エンドポイントを現在の Y 座標の昇順、同値時は ID の辞書順でソートする。
先頭エンドポイントの Y 座標を `AUTO_ALIGN_START_Y` とし、各エンドポイントの配置後にその実高（スタンドアロンノードは `node_card_height`、グループは `compute_group_bounds` の高さ）と `AUTO_ALIGN_MIN_VERTICAL_GAP_PX`（`32.0` px）を加算し、`ceil_to_grid(..., NODE_GRID_SNAP_PX)` で切り上げた値を次の Y 座標とする。

### 4. グループ座標適用とメンバー再配置

算出された列座標 `(x, y)` をスタンドアロンノードの `node.position` およびグループの `group.position` へ適用する。
続いて、すべてのグループに対して `layout_group_members(group, &mut graph.nodes)` を実行し、グループ内のメンバーノードを新しい `group.position` の内側へ整列させる。

これにより、任意のスタンドアロンノード対、スタンドアロンノードとグループの対、およびグループ対のすべてにおいて、ワールド座標の境界矩形（`endpoint_bounds_world`）が互いに交差しない非重複配置が成り立つ。

## 実装しないこと

- グループ内部のメンバーノード順序の並べ替えや、グループ内部の横幅拡張。
- エッジ交差最小化や、列内の垂直中央揃え。
- グループ枠パディング定数（`GROUP_PAD_X`、`GROUP_PAD_TOP`、`GROUP_PAD_BOTTOM`、`GROUP_MIN_WIDTH`）の変更。

## 型とデータ構造

永続化される設定型（`AudioGraphConfig`、`NodeGroupConfig`、`GraphNodeConfig`）は変更しない。
[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) に定数 `AUTO_ALIGN_MIN_HORIZONTAL_GAP_PX` および公開関数 `apply_auto_align_layout` を追加する。

```rust
const AUTO_ALIGN_MIN_HORIZONTAL_GAP_PX: f32 = 64.0;

pub fn apply_auto_align_layout(graph: &mut AudioGraphConfig) -> bool;

pub fn compute_auto_align_positions(graph: &AudioGraphConfig) -> BTreeMap<String, NodePosition>;
```

## 不変条件

- `I1`: `apply_auto_align_layout(graph)` 適用後、`graph` 内のすべてのスタンドアロンノード（`!is_node_in_any_group`）およびすべてのグループについて、`endpoint_bounds_world(graph, id)` で得られる境界矩形はどの異なる 2 エンドポイント間でも交差しない（`!rects_intersect(a, b)`）。
- `I2`: `apply_auto_align_layout(graph)` はグループ所属ノードを独立したトポロジカル列へ配置せず、各 `group` に対して `layout_group_members` 適用後のメンバー矩形がすべて `compute_group_bounds(group, &graph.nodes)` の内側に収まる。
- `I3`: `apply_auto_align_layout(graph)` により列 `c` から列 `c + 1` へ遷移するとき、`col_{c+1} - col_c >= max(AUTO_ALIGN_COL_PITCH_X, max_endpoint_width(c) + AUTO_ALIGN_MIN_HORIZONTAL_GAP_PX)` が成り立ち、グループを含まないグラフでは全列の X 座標差が `AUTO_ALIGN_COL_PITCH_X`（`240.0` px）と一致する。
- `I4`: `apply_auto_align_layout(graph)` および `compute_auto_align_positions(graph)` が配置するすべてのスタンドアロンノード座標およびグループ座標 `(x, y)` は `NODE_GRID_SNAP_PX`（`16.0` px）の整数倍であり、同一列内の隣接エンドポイント間には `AUTO_ALIGN_MIN_VERTICAL_GAP_PX`（`32.0` px）以上の垂直ギャップがある。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空のグラフ（ノード `0` 件、グループ `0` 件） | `apply_auto_align_layout` は `false` を返し、`compute_auto_align_positions` は空マップを返す | `I1` |
| `Input -> Group(幅 260.0 px, メンバー 2 件) -> Output` のグラフ | `Group` が列 1、`Output` が列 2 に配置され、列 2 の X 座標が `272.0 + ceil_to_grid(260.0 + 64.0, 16.0) = 608.0` となり、メンバーは `Group` 内側に揃う | `I1, I2, I3, I4` |
| 同一列に `Group` とスタンドアロン `Compressor` を並べたグラフ | 両者の縦方向ギャップが `32.0` px 以上確保され、`endpoint_bounds_world` が交差しない | `I1, I4` |
| グループを持たない直列グラフ `Input -> GainPan -> Compressor -> Output` | 各列の X 座標差が `240.0` px となり、[ADR 0065](0065-node-editor-auto-layout-vertical-gap.md) と同一の座標を返す | `I3, I4` |
| すでに整列済みのグラフへ再度 `apply_auto_align_layout` を適用 | `false` を返し、全ノードおよび全グループ座標を変化させない | `I1, I2, I3, I4` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` の単体テストで、グループを含むグラフに対する `apply_auto_align_layout` および `compute_auto_align_positions` が `I1`〜`I4` を満たすこと（全エンドポイント非重複、メンバーの内包、グループ幅に応じた列 X 間隔、`16.0` px グリッドスナップ、および縦 `32.0` px 以上ギャップ）が検証される。
- `A2`: 既存の [ADR 0065](0065-node-editor-auto-layout-vertical-gap.md) テスト（`adr0065_i1_...`、`adr0065_i2_...`、`adr0065_i3_...`）および [ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) テストを含む `cargo test -p voxid-gui` がパスする。
- `A3`: GUI 上でグループとスタンドアロンノードが混在するグラフ（例: `Group 1` と `Compressor`）に対して `Auto Align` を実行したとき、グループがメンバーを内包したまま適切な列へ移動し、隣接ノードと重ならないこと、かつ 1 回の Undo で整列前の全ノードとグループの配置へ戻ることを目視で確認できる。

## テスト設計

- `adr0120_i1_i2_auto_align_groups_prevent_overlap_and_align_members`（`crates/voxid-gui/src/node_editor.rs` の `#[cfg(test)]`）により、`Input`、メンバー 2 件を持つ `Group`、同列のスタンドアロン `Compressor`、および `Output` から成るグラフへ `apply_auto_align_layout` を適用し、全スタンドアロンノードとグループのペアで `rects_intersect` が `false` であること、および全メンバーが `compute_group_bounds` の内側に収まることを検証する（`I1, I2, A1`）。
- `adr0120_i3_i4_auto_align_expands_column_pitch_for_wide_groups_and_snaps`（同モジュール）により、幅 `260.0` px のグループを含む列の次列 X 座標が `col_c + 336.0`（`ceil_to_grid(260.0 + 64.0, 16.0)`）になること、全座標が `NODE_GRID_SNAP_PX` の倍数であること、同一列の縦方向ギャップが `32.0` px 以上であること、および再実行時に `false` を返すことを検証する（`I3, I4, A1`）。
- 既存の `adr0065_i1_auto_align_preserves_one_grid_vertical_gap`、`adr0065_i2_auto_align_coordinates_are_grid_snapped`、`adr0065_i3_auto_align_keeps_horizontal_layer_pitch`、および [crates/voxid-gui/tests/adr0045_node_editor_ux.rs](../../crates/voxid-gui/tests/adr0045_node_editor_ux.rs) を `cargo test -p voxid-gui` で実行し、グループなしグラフへの後方互換性を確かめる（`A2`）。
- 手動確認（`A3`）では、グループを含むグラフを意図的に崩して `Auto Align` を実行し、ノードとグループの重なりがないことと Undo で元に戻ることを確かめる。

## トレードオフ

グループの最小幅 `260.0` px に `64.0` px の水平ギャップを加えて `16.0` px グリッドへ切り上げるため、グループを含む列の次の列は標準ノード列より `96.0` px 広くなる（`240.0` px ではなく `336.0` px）。
これによりグラフ全体の横幅はわずかに広がるが、列ごとに幅を累積計算するためグループのない列のピッチ `240.0` px は維持され、水平方向の重なりを完全に防げる。

また、`compute_auto_align_positions` の戻り値型 `BTreeMap<String, NodePosition>` を維持するため、既存の単体テストと結合テストを書き換えずに済む一方、実際のグラフ更新には `apply_auto_align_layout` を使うよう呼び出し規約を分ける必要がある。

## 参考文献

- [ADR 0045: ノードエディタの Undo/Redo・自動整列・インラインパラメータ編集と UI 拡張](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)
- [ADR 0065: ノードエディタ自動整列における縦方向 1 グリッド以上の間隔確保](0065-node-editor-auto-layout-vertical-gap.md)
