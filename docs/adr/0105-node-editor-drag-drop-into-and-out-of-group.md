# ADR 0105: ノードエディタのグループへのドラッグ＆ドロップ挿入とグループ外ドラッグ解除

Status: proposed

## 文脈

現行のノードエディタ（[ADR 0091](0091-node-editor-empty-group-button.md)）では、グループに所属するノードをマウスでドラッグしてグループ枠の外へ移動しても、グループから外れない。
マウスボタンを離した時点で `reorder_group_members_by_y` が呼ばれ、ノードの座標が元のグループ枠内へ強制的に戻されるためである。
その結果、ノードをグループから外す操作は右クリックメニューの `Remove from Group` か、グループ全体の `Ungroup` に限られている。

また、グループに所属していないノードをグループ枠へドラッグ＆ドロップして挿入する操作も、利用者が狙いどおりに成功させにくい状態にある。
ドラッグ中にノードがドロップ可能領域に入っていることを示す視覚フィードバックがなく、ドロップ判定もノード中心点 1 点のみを基準としているためである。

そこで本 ADR では、グループ所属ノードをグループ枠の外へドラッグして離したときにグループから外す動作と、別グループへドロップしたときに別グループへ移す動作を定める。
あわせて、グループ枠との重なり判定を矩形交差へ拡張し、ドロップ可能なグループ枠をドラッグ中にハイライト表示する仕様を定める。

## 調査した事項

`main`（コミット `bf7d054`）の [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs)、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)、および [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) を調査し、以下の事実を確認した。

- `handle_node_canvas_mouse_up`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1222-L1240)）は、`EndpointDragTarget::Node(nid)` のドロップ時に `curr.node_groups` から `nid` を含むグループ `gid` を探し、見つかった場合はノードの現在位置にかかわらず無条件で `reorder_group_members_by_y(&mut next, &gid)` を実行する。
- ドラッグ中のマウス移動処理（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2289-L2322)）は `bridge.move_graph_node(node_id, snapped)`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3603-L3613)）を呼び出してノード座標だけを更新するため、グループ所属ノードのドラッグ中も `node.position` 自体はグループ枠の外へ移動する。
- `compute_group_bounds`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L162-L197)）は、`group.node_ids` に存在するメンバーノードの外接矩形にパディングを加えてグループ境界を算出し、メンバーが 0 件の空グループでは `group.position` を起点に幅 `GROUP_EMPTY_WIDTH`（`260.0`）および高さ `GROUP_EMPTY_HEIGHT`（`110.0`）を返す。
- そのため、グループ所属ノードをドラッグした後の `curr` に対して `compute_group_bounds` を呼ぶと、移動後のドラッグ中ノード自体を含む拡張された境界が返る一方、ドラッグ開始時のスナップショット `prev`（`drag_start_graph_snapshot`）に対して `compute_group_bounds` を呼ぶと、ドラッグ開始時点の元グループ枠境界が得られる。
- 未所属ノードのドロップ判定（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1241-L1251)）は、`node.position.x + NODE_WIDTH * 0.5` と `node.position.y + estimate_node_height(node.kind) * 0.5` の中心座標 1 点のみが `compute_group_bounds(g, &curr.nodes)` の内側にあるかを判定している。
- `insert_node_into_group`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L289-L331)）は、`node.position.y` と既存メンバーの Y 座標を比較して `group.node_ids` の挿入位置を決め、`rewire_group_edges` と `layout_group_members` を実行する。
- `validate_node_groups`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L803-L810)）は、`ins.len() != 1 || outs.len() != 1` のノード種別（`Input`、`Output`、`Splitter`、`Mixer`）を `GraphValidationError::IncompatibleGroupNodeArity` として拒否する。
- `remove_node_from_group_with_undo`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1655-L1667)）は、`group.node_ids.retain(|id| id != &nid)` の後に残余メンバーがあれば `layout_group_members` で詰め直し、0 件になっても空グループを削除せず保持する（[ADR 0091](0091-node-editor-empty-group-button.md)）。
- グループ枠の描画処理（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2356-L2402)）は、枠のボーダー色を `is_group_selected`、`!group.enabled`、`group.bypass`、および既定の `ACCENT_BLUE` の 4 通りのみで決定しており、ノードドラッグ中のドロップ先ハイライト表示を持たない（`ACCENT_GREEN` は同ファイル 27 行目でインポート済みである）。

## 実装すること

### 1. 矩形交差によるドロップ先グループの判定

ノードとグループ枠の重なり判定を、中心点 1 点ではなくノード矩形とグループ枠矩形の交差判定に改める。
ノードのワールド座標矩形 `(nx, ny, nw, nh)` は、`nw = NODE_WIDTH`、`nh = node_card_height_for_group_state(node, in_group)` で算出する。
グループ枠のワールド座標矩形 `(gx, gy, gw, gh)` は `compute_group_bounds` で算出する。

二つの矩形は `nx + nw >= gx && nx <= gx + gw && ny + nh >= gy && ny <= gy + gh` を満たすとき交差していると判定する。
ドラッグ中ノードの矩形が複数のグループ枠と同時に交差する場合は、ノード中心 `(nx + nw * 0.5, ny + nh * 0.5)` と各グループ中心 `(gx + gw * 0.5, gy + gh * 0.5)` のユークリッド距離が最も近いグループをドロップ先として選ぶ（距離が等しいときは `node_groups` 配列の先頭側を優先する）。

### 2. グループ所属ノードのドラッグによるグループ外解除と別グループ移動

グループ所属ノード（`existing_group_id = Some(gid)`）のドラッグ終了時、`handle_node_canvas_mouse_up` はドラッグ開始時のスナップショット `prev` から元グループ `gid` の境界 `(orig_gx, orig_gy, orig_gw, orig_gh)` を `compute_group_bounds` で算出する。
ノードの現在矩形 `(nx, ny, nw, nh)` が元グループ境界と交差している場合は、従来どおり `reorder_group_members_by_y(&mut next, &gid)` を実行してグループ内の縦積み順序を更新する。

ノードの現在矩形が元グループ境界と交差していない場合は、グループ外へドラッグされたとみなして `gid` の `node_ids` から該当ノード `nid` を取り除く。
残余メンバーがいる場合は `layout_group_members` で `gid` のメンバーを詰め直し、残余メンバーが 0 件になった場合も [ADR 0091](0091-node-editor-empty-group-button.md) に従って空グループを保持する。

元グループから外れたノードの現在矩形が別のグループ `other_gid`（`other_gid != gid`）の境界と交差している場合は、ノード種別が `1-in/1-out`（`ins.len() == 1 && outs.len() == 1`）であることを確認した上で `insert_node_into_group(&mut next, &other_gid, nid)` を呼び出し、新グループへ Y 座標順で挿入する。
`other_gid` と交差しない場合は、ノードを現在のドロップ先座標 `(node.position.x, node.position.y)` にそのまま配置する。
いずれの場合も変更適用後に `self.push_graph_undo(prev)` を記録し、1 回の Undo 操作で元グループ所属および元の座標へ戻せるようにする。

`insert_node_into_group` または `bridge.set_graph(next)` が失敗した場合（外部入出力エッジの競合など）は、`bridge.set_graph(prev)` でドラッグ開始時の状態へ復元し、`self.last_error` へエラーを設定する。

### 3. 未所属ノードのグループへのドラッグ＆ドロップ挿入

グループ未所属ノード（`existing_group_id = None`）のドラッグ終了時は、ノード種別が `1-in/1-out` である場合に限り、矩形交差で判定したドロップ先グループ `target_gid` へ `insert_node_into_group(&mut next, &target_gid, nid)` を実行する。
空グループおよび非空グループの双方に対し、`compute_group_bounds` が返す境界を使って同様に挿入し、Y 座標順の縦積み整列を行う。
`Input`、`Output`、`Splitter`、および `Mixer` など `1-in/1-out` 非対応のノードはドロップ先グループへ挿入せず、通常の自由配置ノードとしてドロップ先座標に留める。

### 4. ドラッグ中のグループ枠ハイライト表示

`dragging_endpoint` が `Some((EndpointDragTarget::Node(nid), _, _))` である間、描画処理は現在ドラッグ中のノードがドロップにより挿入される対象グループ ID を純粋関数で算出する。
対象グループ ID の算出条件は次のとおりとする。

- ドラッグ中ノードが `1-in/1-out` 非対応のときは対象なしとする。
- ドラッグ中ノードがグループ未所属のときは、現在位置のノード矩形と交差するグループを対象とする。
- ドラッグ中ノードがグループ `gid` に所属しているときは、`drag_start_graph_snapshot`（`prev`）上の `gid` 境界と交差しない位置まで移動しており、かつ別のグループ `other_gid != gid` の境界と交差している場合に限り `other_gid` を対象とする。

グループ枠の描画では、算出されたドロップ対象グループ ID と一致するグループのボーダー色を `ACCENT_GREEN` で描画し、ドロップでグループへ挿入できることを視覚的に示す。

## 実装しないこと

- ノード複数選択状態での一括ドラッグによるグループ挿入およびグループ外解除。
- グループ所属ノードをグループ外へ外す際の、グループ `in`/`out` エッジの自動再配線（外されたノードは単独ノードとなり、グループの外部接続はグループ側に残る）。
- グループ枠のパディング定数（`GROUP_PAD_X`、`GROUP_PAD_TOP`、`GROUP_PAD_BOTTOM`）および空グループサイズ定数（`GROUP_EMPTY_WIDTH`、`GROUP_EMPTY_HEIGHT`）の変更。

## 型とデータ構造

永続化される設定型（`AudioGraphConfig`、`NodeGroupConfig`、`GraphNodeConfig`）は変更しない。
[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) に、ドロップ先グループ判定を担う純粋関数を追加して `handle_node_canvas_mouse_up` とグループ枠描画の双方から共有する。

```rust
fn is_group_compatible_node_kind(kind: GraphNodeKind) -> bool {
    let (ins, outs) = kind.ports();
    ins.len() == 1 && outs.len() == 1
}

fn rects_intersect(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    a.0 + a.2 >= b.0 && a.0 <= b.0 + b.2 && a.1 + a.3 >= b.1 && a.1 <= b.1 + b.3
}

fn find_drop_target_group_id(
    graph: &AudioGraphConfig,
    prev_graph: Option<&AudioGraphConfig>,
    node_id: &str,
) -> Option<String>
```

`find_drop_target_group_id` は、ノードが存在し `is_group_compatible_node_kind(node.kind)` を満たす場合にのみ、`prev_graph` 上の元グループ境界との非交差チェックおよび `graph.node_groups` との矩形交差判定（複数交差時は中心間距離最小、同距離時は配列順）を行って挿入先グループ ID を返す。

## 不変条件

- `I1`: グループ `gid` に所属するノードを `prev` 上の `gid` 境界と交差しない位置へドラッグして離したとき、別グループと交差しなければ `gid.node_ids` から該当ノードが外れてドロップ先座標に配置され、残余メンバーは `layout_group_members` で詰め直され、`gid` 自体は 0 件になっても保持される。
- `I2`: グループ `gid` に所属するノードを `prev` 上の `gid` 境界と交差する位置で離したとき、ノードは `gid` に留まり `reorder_group_members_by_y` で Y 座標順に再整列される。
- `I3`: グループ `gid` に所属する `1-in/1-out` ノードを `prev` 上の `gid` 境界の外かつ別グループ `other_gid` 境界と交差する位置へドラッグして離したとき、`gid` から外れて `other_gid` へ Y 座標順で挿入される。
- `I4`: グループ未所属の `1-in/1-out` ノードを空グループまたは非空グループの境界と矩形交差する位置へドラッグして離したとき、ノードは対象グループへ Y 座標順で挿入される一方、`1-in/1-out` 非対応ノード（`Input`、`Output`、`Splitter`、`Mixer`）はどのグループ境界と交差してもグループへ挿入されない。
- `I5`: グループ外解除、別グループ移動、および未所属からのグループ挿入のいずれも、`push_graph_undo(prev)` により 1 回の Undo 操作でドラッグ開始前のグループ所属および座標へ戻る。
- `I6`: `find_drop_target_group_id` が `Some(target_gid)` を返すドラッグ中状態に限り、対象グループの枠ボーダー色が `ACCENT_GREEN` でハイライトされる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 1 メンバーのみを持つグループのノードを元グループ枠外（他グループ非交差）へドロップ | ノードがグループから外れてドロップ座標へ配置され、グループは空グループとして残る | `I1` |
| 2 メンバーを持つグループの上側ノードを下側ノードより下の座標へ動かし元グループ枠内でドロップ | ノードはグループに留まり、`node_ids` が Y 座標順に入れ替わって再整列される | `I2` |
| グループ A 所属ノードをグループ A 枠外かつグループ B 枠と交差する座標へドロップ | グループ A から外れ、グループ B へ Y 座標順で挿入される | `I3` |
| 未所属の `GainPan` ノードを空グループまたは非空グループの枠と矩形交差する位置へドロップ | 対象グループへ Y 座標順で挿入され、縦積み配置される | `I4` |
| 未所属の `Splitter` ノードをグループ枠と矩形交差する位置へドロップ | グループへ挿入されず、未所属のままドロップ座標に配置される | `I4` |
| グループ外解除または別グループ移動の直後に Undo を 1 回実行 | 元グループの `node_ids` とドラッグ開始前のノード座標が復元される | `I5` |
| 未所属の `GainPan` ノードをグループ枠と重なる位置へドラッグ中 | 対象グループ枠のボーダー色が `ACCENT_GREEN` になる | `I6` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで、グループ外ドロップによる解除（残余メンバー詰め直しと空グループ保持を含む）、グループ内再整列、別グループへのドロップ移動、空グループと非空グループへの矩形交差挿入、`1-in/1-out` 非対応ノードの挿入拒否、1 ステップ Undo 復元、および `find_drop_target_group_id` によるドロップ対象判定が検証される。
- `A2`: ノードエディタでグループ所属ノードを枠外へドラッグして離すとグループから外れ、未所属ノードをグループ枠へドラッグすると `ACCENT_GREEN` の枠ハイライトが表示されてドロップで縦積み挿入される。
- `A3`: `cargo test -p voxid-gui` がパスする。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、不変条件および受けいれ条件の番号を接頭辞に含める。

- `crates/voxid-gui/src/node_editor.rs` のテストモジュールに次のテストを追加する。
  - `adr0105_i1_a1_drag_grouped_node_outside_detaches_and_keeps_empty_group`: 単独メンバーのグループからノードを枠外へドラッグ終了したときに `node_ids` が空になり、空グループが保持され、ノードがドロップ先座標に配置されることを検証する。
  - `adr0105_i2_a1_drag_grouped_node_inside_reorders_by_y`: 複数メンバーのグループ枠内でノードを上下にドラッグ終了したときに `reorder_group_members_by_y` で順序が更新されることを検証する。
  - `adr0105_i3_a1_drag_grouped_node_into_other_group_moves_membership`: グループ A から枠外かつグループ B 枠交差位置へドラッグ終了したときにグループ A から外れてグループ B へ挿入されることを検証する。
  - `adr0105_i4_a1_drop_ungrouped_node_intersects_empty_and_nonempty_groups`: 未所属の `1-in/1-out` ノードが矩形交差で空グループと非空グループの双方に挿入され、`Splitter` や `Input` などの非対応ノードは挿入されないことを検証する。
  - `adr0105_i5_a1_undo_restores_group_membership_in_one_step`: グループ外解除および別グループ移動の直後に Undo を 1 回実行するとドラッグ開始前のグループ所属と座標へ戻ることを検証する。
  - `adr0105_i6_a1_find_drop_target_group_id_highlights_compatible_target`: 未所属ノードの矩形交差中およびグループ所属ノードの元枠外別グループ交差中に `find_drop_target_group_id` が対象グループ ID を返し、非対応ノードや元枠内ドラッグでは `None` を返すことを検証する。

## トレードオフ

グループ外解除の判定をドラッグ開始時点 `prev` のグループ境界との非交差で定義したため、ノード矩形が元グループ枠に少しでも掛かっている間はグループ内の並べ替えとして扱われる。
ノード中心点だけで判定する場合と比べると、ノードを元グループの端まで少し動かしただけで意図せず外れる誤操作を防げる一方、完全に外すにはノード矩形が元グループ枠から離れるまでドラッグする必要がある。
なお、グループ枠の外側に少し広めの余白を足して判定する案もあるが、画面上のグループ枠ボーダーと一致させる方が利用者の視覚的予測と一致するため採用しない。

## 参考文献

- [ADR 0091: ノードエディタの空グループ作成ボタンと縦積み直列実行およびグループ IN/OUT ポート](0091-node-editor-empty-group-button.md)
