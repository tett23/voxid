# ADR 0114: ノードエディタの選択排他性と1要素グループへのドロップ修正

Status: proposed

## 文脈

現行のノードエディタでは、グループ内の要素（ノード）を選択している状態でもグループ枠の選択状態が同時に維持される事象が報告されている。
この二重選択状態では、利用者がノードだけを選択して操作する意図に反し、グループ枠の選択強調も画面上に残り続ける。
グループ内のノードや任意のノードが選択されたときは、グループ側の選択状態を解除し、ノード選択とグループ選択が排他的に切り替わる必要がある。

また、ノードエディタでノードをグループへドラッグ＆ドロップしても挿入や移動が効かない事象が報告されており、特に1要素グループに関わる操作で発生しやすい。
この事象は、グループ所属ノードを別グループへ移動する際の元グループ境界判定、対象グループと対象ノード間に既存エッジがある場合の再配線、および1要素グループ内ノードのドラッグ中における元グループ枠の追従描画に起因する。

本 ADR では、ノード選択とグループ選択の排他性を保証する選択状態の遷移規則を定める。
あわせて、1要素グループを含むグループへのドロップおよびグループ外や別グループへのドロップが確実に機能するための判定条件、エッジ再配線、およびドラッグ中の枠描画仕様を定める。

## 調査した事項

`main`（コミット `ceb6bb1`）の [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) および [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) を調査し、以下の事実を確認した。

### 1. ノード選択とグループ選択の二重選択

- **グループ枠クリックの排他処理**: グループ枠の `on_mouse_down`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2522-L2545)）は、`this.selected_graph_group = Some(gid_sel.clone())` を設定すると同時に `this.selected_graph_nodes.clear()` および `this.state.graph_selection = None` を実行している。
- **ノードカード左クリックのグループ選択解除漏れ**: `node-card` の左クリック `on_mouse_down`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2663-L2697)）は、`this.selected_graph_nodes` と `this.state.graph_selection` を更新する一方、`this.selected_graph_group = None` を設定していない。そのため、グループを選択した後にグループ内または任意のノードをクリックすると、`selected_graph_group` が残存し、グループ枠（`ACCENT_AMBER`）とノード（`ACCENT_BLUE`）が同時に選択状態で描画される。
- **ノードカード右クリックのグループ選択解除漏れ**: `node-card` の右クリック `on_mouse_down`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2699-L2709)）も、`this.state.graph_selection = Some(GraphSelectionTarget::GraphNode(node_id_ctx.clone()))` を設定する際、`this.selected_graph_group = None` を設定していない。
- **Shift+左クリック解除時の `state.graph_selection` 残存**: `node-card` の左クリックで Shift を押しながら唯一の選択済みノードを解除して `selected_graph_nodes` が空になっても、2690 行目で `this.state.graph_selection = Some(GraphSelectionTarget::GraphNode(node_id.clone()))` が無条件で代入される。
- **矩形選択での同時選択**: `handle_node_canvas_mouse_up` の `marquee_select` 処理（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1267-L1310)）は、ノード一覧の交差判定（1279〜1290 行目）とグループ一覧の交差判定（1291〜1302 行目）を独立に実行し、それぞれ `selected_graph_nodes.insert` と `selected_graph_group = Some(...)` を行う。グループ内ノード（特に1要素グループ内のノード）はグループ境界矩形の内側に配置されるため、ノードを矩形選択で囲むとグループ境界とも必ず交差し、ノードとグループの両方が同時に選択状態になる。

### 2. 1要素グループに関わるドロップ失敗要因

- **元グループ境界との交差による他グループへのドロップ抑止**: `handle_node_canvas_mouse_up`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1350-L1399)）は、既にグループ `gid` に所属しているノード `nid` のドロップ時、`curr` 上のノード矩形が `prev`（ドラッグ開始時のスナップショット）上の元グループ境界 `orig_bounds` と交差していると `still_inside_orig = true` と判定し、無条件で `reorder_group_members_by_y(&mut next, &gid)` を実行する。`find_drop_target_group_id`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L363-L373)）も同様に `prev_bounds` との交差時は `None` を返す。1要素グループは単一ノードの周囲に密着した矩形であるため、近接または重なる別グループへノードをドラッグしても `orig_bounds` との交差が残りやすく、別グループへのドロップおよびハイライトが発動しない。
- **ドラッグ中の1要素グループ枠の追従描画**: グループ枠描画（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2482-L2485)）は、ドラッグ中も現在スナップショット `&graph.nodes` に対して `compute_group_bounds` を呼び出す。1要素グループでは `compute_group_bounds`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L156-L191)）が唯一のメンバーノードの現在座標から境界を算出するため、1要素グループ内のノードをドラッグすると元グループの枠自体がノードに追従して移動して見え、元グループ枠外へ出たかどうかの視覚的手掛かりが失われる。
- **`rewire_group_edges` による自己ループ生成とロールバック**: `rewire_group_edges`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L204-L281)）は、`member_set` に `group.node_ids` のみを含め、`group_id` 自体を含めない。そのため、1要素グループ（または非空グループ）`group_id` と挿入対象ノード `nid` の間に直接エッジ（`nid -> group_id:in` または `group_id:out -> nid`）が存在する状態で `nid` を `group_id` へドロップすると、そのエッジは内部エッジとして除去されず、`nid` 側の端点だけが `group_id` に書き換わって `group_id:out -> group_id:in` の自己ループエッジが生成される。その結果、`bridge.set_graph(next)` 内のグラフ検証（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L589) の `SelfLoop` および 649 行目の `CycleDetected`）が失敗し、`commit_graph_drop_mutation`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1222-L1257)）が `bridge.set_graph(prev)` で元の状態へ巻き戻す。
- **グループ既存外部エッジと挿入ノード外部エッジの衝突**: `rewire_group_edges` は `member_set` に属するノードへの外部入力エッジ数（`ext_in_count`）と外部出力元数（`ext_out_sources`）のみを検査しており、`group_id` 自体に既に接続されている外部エッジ（`A -> group_id:in` や `group_id:out -> B`）を合算していない。そのため、異なる外部入力元や外部出力先を持つノードを既に外部接続済みのグループへドロップした際、再配線後の検証に失敗して `prev` へ巻き戻される。

## 実装すること

### 1. ノード選択とグループ選択の排他性

ノードが1つ以上選択状態になるすべての操作において、`selected_graph_group` を `None` に設定し、ノード選択とグループ選択が同時に成立しないようにする。
逆に、グループ枠が選択されたときは従来どおりノード側の選択をすべて解除する。

- **ノードカード左クリック**: `node-card` の左クリック `on_mouse_down` において、Shift なしクリックでノードを選択したとき、および Shift クリックによるトグル後に `selected_graph_nodes` が非空であるときは `self.selected_graph_group = None` とし、`self.state.graph_selection` を選択中ノード（Shift 追加時はクリックしたノード、Shift 解除後に残余があれば先頭ノード、空になった場合は `None`）へ更新する。
- **ノードカード右クリック**: `node-card` の右クリック `on_mouse_down` で `state.graph_selection` に `GraphSelectionTarget::GraphNode` を設定する際も、`self.selected_graph_group = None` を設定する。
- **矩形選択（`marquee_select`）**: `handle_node_canvas_mouse_up` の矩形選択において、ノードの交差判定とグループの交差判定を行った後、`!self.selected_graph_nodes.is_empty()` であれば `self.selected_graph_group = None` とする。`selected_graph_nodes` が空であり、かつグループ境界が矩形と交差した場合にのみ `selected_graph_group = Some(...)` を設定する。あわせて、`selected_graph_nodes.len() == 1` のときは `state.graph_selection` をそのノードに設定し、複数選択または空のときは `state.graph_selection = None` とする。
- **グループ枠クリックとエッジ選択**: `group-frame` の左クリックでは既存の `selected_graph_group = Some(gid_sel)`、`selected_graph_nodes.clear()`、および `state.graph_selection = None` を維持する。キャンバス上のエッジ左クリックでは `selected_graph_group = None` に加え `selected_graph_nodes.clear()` を行い、エッジ選択時の排他性も保つ。

### 2. グループ所属ノードの別グループドロップ優先判定と1要素グループのドラッグ中枠描画

既にグループ `gid` に所属する `1-in/1-out` ノード `nid` をドラッグ中のとき、元グループ境界 `orig_bounds` との交差判定よりも先に、別グループ `other_gid != gid` への明確なドロップ意図を判定する。
具体的には、`find_drop_target_group_id` および `handle_node_canvas_mouse_up` で次の優先順位を共有する。

1. `nid` の現在矩形が別グループ `other_gid != gid` と交差し、かつ「`nid` の中心点が `other_gid` の境界内にある」または「`nid` の現在矩形が `orig_bounds` と交差していない」場合は、`other_gid` をドロップ先グループとして採用する（複数候補がある場合は中心間距離が最小のもの、同距離時は `node_groups` 配列の先頭側を優先する）。
2. 上記に該当せず、`nid` の現在矩形が `orig_bounds` と交差している場合は、元グループ `gid` 内での Y 座標順再整列（`reorder_group_members_by_y`）を実行する。
3. 上記のいずれにも該当しない場合は、元グループ `gid` から外して現在のドロップ先座標に自由配置ノードとして配置する。

さらに、ノード `nid` をドラッグ中のグループ枠描画（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2482-L2485)）において、現在描画中のグループがドラッグ中ノード `nid` の元グループ `gid` であり、かつ `drag_start_graph_snapshot`（`prev`）が存在する場合は、`curr` ではなく `prev` のノード座標を用いて `compute_group_bounds` を計算する。
これにより、1要素グループのノードをドラッグしても元グループの枠がノードに追従して移動しなくなり、利用者は元グループ枠から外へ出たことと別グループ枠へ入ったことを画面上で正確に視認できる。

### 3. `rewire_group_edges` の自己ループ防止と外部接続衝突の明示的処理

`rewire_group_edges` において、グループ `group_id` の既存メンバーと新規挿入ノードの集合 `member_set` に加え、`group_id` 自身との直接エッジを正しく内部エッジとして扱う。

- **グループ自身との接続の吸収**: `(from_in && edge.to.node_id == group_id)` および `(edge.from.node_id == group_id && to_in)` を満たすエッジは、新メンバーとグループを直列に接続していた内部化対象エッジであるため、`from_in && to_in` と同様に再配線後のエッジ一覧から除去する。これにより、`group_id:out -> group_id:in` の自己ループエッジ生成を防ぐ。
- **外部入力と外部出力の統合検査**: 外部入力数および入力元の検査には、`member_set` への外部入力（`!from_in && to_in && edge.from.node_id != group_id`）だけでなく、`group_id` への既存外部入力（`!from_in && edge.to.node_id == group_id`）も含めて送信元 `GraphPortRef`（または `node_id`）を検証する。同様に外部出力も `member_set` からの外部出力と `group_id` からの既存外部出力を合算し、単一の外部入力と単一の外部出力に統合できない異なる接続が衝突する場合のみ、自己ループではなく理由を示すエラーメッセージを返してロールバックする。
- **同一の外部入力元と出力先の重複排除**: `A -> group_id:in` と `A -> nid:in` が同じ送信元ポートから来ていた場合は、重複エッジを 1 本にまとめて正常に挿入する。

## 実装しないこと

- 複数ノード選択状態での一括ドラッグによるグループ挿入およびグループ外解除。
- `1-in/1-out` 非対応ノード（`Input`、`Output`、`Splitter`、`Mixer`）のグループ挿入許可。
- `GROUP_PAD_X`、`GROUP_PAD_TOP`、`GROUP_PAD_BOTTOM`、および空グループサイズ定数の変更。
- グループ枠内に複数の並列レーンを持たせる配線モデルの変更。

## 型とデータ構造

永続化される設定型（`AudioGraphConfig`、`NodeGroupConfig`、`GraphNodeConfig`）は変更しない。
[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の既存純粋関数 `find_drop_target_group_id` および `rewire_group_edges` のシグネチャは維持し、内部判定ロジックを更新する。
また、選択状態の排他性を単体テストからも直接検証できるよう、必要に応じて純粋な選択更新ヘルパーを `node_editor.rs` 内に整理する。

## 不変条件

- `I1`: 任意のノードを左クリック、Shift+左クリック（結果として `selected_graph_nodes` が非空の場合）、または右クリックで選択したとき、`selected_graph_group` は常に `None` になる。
- `I2`: `marquee_select` の終了時に `selected_graph_nodes` が 1 つ以上含まれる場合、矩形がグループ境界と交差していても `selected_graph_group` は `None` になり、ノードとグループが同時に選択状態にならない。
- `I3`: `group-frame` の左クリックで `selected_graph_group` が `Some(gid)` になったとき、`selected_graph_nodes` は空になり `state.graph_selection` は `None` になる。
- `I4`: 1要素グループ `gid` に所属する `1-in/1-out` ノードをドラッグして別グループ `other_gid` へドロップしたとき、ノード中心が `other_gid` の境界内にある（またはノード矩形が `prev` 上の `gid` 境界と交差しない）ならば、`gid` から外れて `other_gid` へ挿入される。
- `I5`: 1要素グループ `group_id` と直接エッジで接続された `1-in/1-out` ノード（`nid -> group_id:in` または `group_id:out -> nid`）を `group_id` へドロップしたとき、`rewire_group_edges` は自己ループ `group_id:out -> group_id:in` を生成せず、対象ノードをグループ内へ吸収して正常に再配線する。
- `I6`: 1要素グループ所属ノードのドラッグ中、元グループ `gid` の枠描画位置は `drag_start_graph_snapshot`（`prev`）上の座標に固定され、ドラッグ中ノードに追従して移動しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| グループ `grp-1` を選択済みの状態で、グループ内のノードを左クリック | `selected_graph_nodes` にそのノードが入り、`selected_graph_group` が `None` になる | `I1` |
| グループ `grp-1` を選択済みの状態で、グループ内ノードを Shift+左クリックして選択追加 | `selected_graph_nodes` にそのノードが追加され、`selected_graph_group` が `None` になる | `I1` |
| 1要素グループ `grp-1` 内のノードを囲む範囲で矩形選択（`marquee_select`）を実行 | `selected_graph_nodes` にそのノードが入り、`selected_graph_group` が `None` のままになる | `I2` |
| ノードもグループも含まない空白を除外し、グループ枠のみを囲んで矩形選択を実行 | `selected_graph_nodes` が空のまま、`selected_graph_group` にそのグループが設定される | `I2` |
| ノードが選択された状態でグループ枠 `grp-1` を左クリック | `selected_graph_group` が `Some("grp-1")` になり、`selected_graph_nodes` が空、`state.graph_selection` が `None` になる | `I3` |
| 1要素グループ `grp-1` 内のノードを、隣接するグループ `grp-2` の内側（中心が `grp-2` 内）へドロップ | `grp-1` の元境界とわずかに重なっていても、`grp-1` から外れて `grp-2` へ挿入される | `I4` |
| `n2 -> grp-1:in` で接続された未所属ノード `n2` を 1要素グループ `grp-1` へドロップ | 自己ループエラーにならず、`n2` が `grp-1` に挿入され、`n2 -> grp-1:in` エッジが除去される | `I5` |
| 異なる外部入力元 `a -> grp-1:in` と `b -> n2:in` を持つ状態で `n2` を `grp-1` へドロップ | 自己ループにならず衝突エラーを返して `prev` へ復元し、`last_error` に理由を設定する | `I5` |
| 1要素グループ `grp-1` 内のノードをドラッグ中 | `find_drop_target_group_id` 判定および元グループ枠の境界計算が `prev` 基準で保たれ、元グループ枠がノードに追従しない | `I6` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで、ノードの左クリック、Shift クリック、および右クリック時のグループ選択解除、矩形選択時のノード優先排他性、グループクリック時のノード選択解除、1要素グループから別グループへのドロップ、グループ直接接続ノードのドロップ時自己ループ防止と再配線、外部エッジ衝突時のロールバック、およびドラッグ中の元グループ枠境界固定が検証される。
- `A2`: ノードエディタでグループ内ノードをクリックまたは矩形選択したとき、グループ枠の選択枠線（`ACCENT_AMBER`）が消え、ノードのみが選択状態になる。
- `A3`: ノードエディタで1要素グループへ別ノードをドロップしたとき、および1要素グループ内のノードを別グループや枠外へドラッグ＆ドロップしたとき、意図どおりグループ挿入、移動、および解除が行われる。
- `A4`: `cargo test -p voxid-gui` がパスする。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、不変条件および受けいれ条件の番号を接頭辞に含める。

- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) のテストモジュールに次のテストを追加する。
  - `adr0114_i1_a1_node_click_clears_selected_group`: グループ選択中にグループ内ノードを左クリック、Shift+左クリック、および右クリックしたとき、`selected_graph_group` が `None` になることを検証する。
  - `adr0114_i2_a1_marquee_select_node_inside_group_does_not_select_group`: 1要素グループ内のノードを囲む矩形選択を実行したとき、`selected_graph_nodes` のみが選択され `selected_graph_group` が `None` のままになることを検証する。
  - `adr0114_i3_a1_group_click_clears_selected_nodes`: ノード選択中にグループ枠を左クリックしたとき、`selected_graph_group` が設定され `selected_graph_nodes` と `state.graph_selection` がクリアされることを検証する。
  - `adr0114_i4_a1_drag_single_member_node_to_adjacent_group_moves_it`: 1要素グループ内のノードを近接する別グループ（中心が別グループ境界内）へドラッグ＆ドロップしたとき、元グループ境界とのわずかな重なりがあっても別グループへ移動することを検証する。
  - `adr0114_i5_a1_drop_connected_node_into_single_member_group_avoids_self_loop`: `nid -> grp-1:in` または `grp-1:out -> nid` で接続されたノードを1要素グループ `grp-1` へドロップしたときに自己ループを生成せず正常に挿入され、異なる外部入力元が衝突する場合のみエラーでロールバックされることを検証する。
  - `adr0114_i6_a1_drag_single_member_group_keeps_prev_frame_bounds`: 1要素グループ内のノードをドラッグ中、元グループの枠境界が `prev` スナップショット基準の位置に固定され、移動中ノードに追従しないことを検証する。

## トレードオフ

矩形選択（`marquee_select`）でノードとグループが同時に交差した場合にノード選択を優先してグループ選択を無効化する設計としたため、グループ内のノードを囲むつもりの操作でグループ全体が意図せず削除（Ungroup）対象になる事故を防げる。
一方で、矩形選択でグループだけを選びたい場合はノードに掛からないグループ余白またはタイトルバーのみを囲む必要があるが、グループ枠のクリックで即座にグループ全体を選択できるため操作上の不利益は小さい。

また、1要素グループ内のノードを別グループへドロップする条件として「ノード中心点が別グループ境界内にある」ことを加えたため、グループ同士が近接している配置でも別グループへの移動が効きやすくなる。
元グループと別グループが重なる配置で中心点も元グループ寄りに留まる場合は従来どおり元グループ内にとどまるため、意図しないグループ脱出も抑えられる。

## 参考文献

- [ADR 0091: ノードエディタの空グループ作成ボタンと縦積み直列実行およびグループ IN/OUT ポート](0091-node-editor-empty-group-button.md)
- [ADR 0105: ノードエディタのグループへのドラッグ＆ドロップ挿入とグループ外ドラッグ解除](0105-node-editor-drag-drop-into-and-out-of-group.md)
