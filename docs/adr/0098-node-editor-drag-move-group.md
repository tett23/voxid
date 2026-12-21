# ADR 0098: ノードエディタのグループ枠ドラッグ移動とグループ枠レイアウト修正

Status: superseded [{"part":"グループ枠ドラッグ確定時の StateAction::SetGraph と即時保存","by":["docs/adr/0158-declarative-state-reconciler-architecture.md"],"kind":"supplement"},{"part":"実装すること / 5. (in / out ポートの上端 32.0 * zoom と下端 56.0 px、グループのエッジ端点 +42.0 px)、不変条件 I5","by":["docs/adr/0235-unify-control-height-and-group-port-row.md"],"kind":"replace"}]

## 文脈

voxid のノードエディタでは、利用者が複数の DSP ノードを直列にまとめたグループをキャンバス上で任意の座標へ移動できる必要がある。
しかし現状の実装では、グループ枠を左ドラッグしても移動処理が動かず、グループ内のメンバーノードをドラッグして移動しようとしても `mouse_up` 時に元のグループ位置へ戻ってしまう。

さらに、グループ枠の描画レイアウトにも 2 つの崩れがある。
1 つ目は、グループ枠の最小幅が `212.0` px しかなくヘッダの `Group N` と `ON`、`BYP`、`Ungroup` の各ボタンが収まらないため、`Ungroup` ボタンがグループ枠の右端からはみ出すことである。
2 つ目は、グループ枠の `in` と `out` ポートの下端と最初のメンバーノードの上端が重なり、ポートの文字が隠れることである。

そこで本 ADR では、音声スレッドと波形描画を止めないグループ枠のドラッグ移動、ドラッグ確定時の Undo 記録と永続化、およびグループ枠の最小幅、ヘッダ省略表示、上部パディングの修正仕様を定める。

## 調査した事項

`main`（コミット `484e2cc`）の関連ファイルを確認し、以下の事実を確かめた。

- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L25-L50) の `NodeGroupConfig` は `position: NodePosition`（既定値 `x: 260.0, y: 120.0`）と `node_ids: Vec<String>` を保持している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1074-L1078) の `VoxidApp` にはノード単体ドラッグ用の `dragging_node: Option<(String, f32, f32)>` と `dragging_node_raw: Option<NodePosition>`、および `active_snap_guides: (Option<f32>, Option<f32>)` があるが、グループドラッグ用の状態フィールドはない。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2109-L2118) のグループ枠 `on_mouse_down` は `selected_graph_group` の更新とノード選択のクリアのみを行い、`drag_start_graph_snapshot` の保存やドラッグ開始状態の記録を行わない。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2142-L2144), [2211〜2213 行目](../../crates/voxid-gui/src/node_editor.rs#L2211-L2213), [2249〜2251 行目](../../crates/voxid-gui/src/node_editor.rs#L2249-L2251), [2387 行目](../../crates/voxid-gui/src/node_editor.rs#L2387) では、ヘッダ内のボタン群、`in` ポート、`out` ポート、およびグループ内のノードカードがそれぞれ `on_mouse_down` で `cx.stop_propagation()` を呼んでいる。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2002-L2037) の `on_mouse_move` は `dragging_node`、`marquee_select`、`panning_canvas` のみを処理している。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L932-L950) の `handle_node_canvas_mouse_up` は、ドラッグしていたノードが既存グループに所属している場合に `reorder_group_members_by_y(&mut next, &gid)` を呼ぶ。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L198-L207), [332〜352 行目](../../crates/voxid-gui/src/node_editor.rs#L332-L352) の `reorder_group_members_by_y` はノードの Y 座標順に `group.node_ids` を並べ替えた後、`layout_group_members(&group, &mut graph.nodes)` で全メンバーを元の `group.position` 基準へ再配置するため、メンバーノードをドラッグしても `mouse_up` 時に元の位置へ戻る。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L36-L57), [161〜196 行目](../../crates/voxid-gui/src/node_editor.rs#L161-L196) では、`NODE_WIDTH = 176.0`、`GROUP_PAD_X = 18.0`、`GROUP_EMPTY_WIDTH = NODE_WIDTH + GROUP_PAD_X * 2.0 = 212.0`、`GROUP_PAD_TOP = 38.0`、`NODE_HEADER_HEIGHT = 30.0` と定義されており、`compute_group_bounds` は空グループと単一列メンバーグループの幅をいずれも `212.0` px として計算する。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2119-L2260) のグループ枠描画では、ヘッダ内の `group.name` に省略表示がなく `ON`、`BYP`、`Ungroup` ボタンとともに `212.0` px 幅からはみ出し、また `in` と `out` ポートが `top = (NODE_HEADER_HEIGHT + 2.0) * zoom`（`32.0 * zoom`）かつ最小高さ `WCAG_TARGET_MIN_PX`（`24.0` px）で配置されるため、`group.position.y + 38.0` に置かれる先頭メンバーノードと重なる。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L567-L582) の `edge_bezier_geometry_with_width` は、グループとノードのエッジ端点 Y 座標を `origin.1 + (NODE_HEADER_HEIGHT + 12.0) * zoom`（`+42.0 * zoom`）として計算している。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2978-L2982), [3361〜3371 行目](../../crates/voxid-gui/src/bridge.rs#L3361-L3371), [3569〜3641 行目](../../crates/voxid-gui/src/bridge.rs#L3569-L3641) では、`set_graph` が `apply_structural_config` 経由で `AudioIoDriver::stop` とエンジン再構築を伴うのに対し、`move_graph_node` は `self.config` の更新と `self.mark_dirty()` のみ、`persist_metadata_only` は音声エンジンを止めずに設定検証と `config.toml` 保存のみを行う。

## 実装すること

### 1. グループ枠ドラッグの開始

`VoxidApp` に `dragging_group: Option<(String, f32, f32)>` と `dragging_group_raw: Option<(f32, f32)>` を追加する。
グループ枠の `on_mouse_down(MouseButton::Left, ...)` では、`pane_height_drag.is_some()` の場合は処理せず、それ以外では `cx.stop_propagation()`、`dismiss_tooltip()`、`node_context_menu = None` を実行した上でドラッグ状態を開始する。

ドラッグ開始時は、`drag_start_graph_snapshot` に現在のグラフスナップショットを保存し、`dragging_group` に `(group.id, px_x, px_y)` を、`dragging_group_raw` に現在の `(group.position.x, group.position.y)` を設定する。
同時に `selected_graph_group = Some(group.id)` を設定して `selected_graph_nodes` と `state.graph_selection` をクリアする。
ヘッダのトグルボタン群、`in` と `out` ポート、およびグループ内のノードカードはすでに `cx.stop_propagation()` を呼んでいるため、それらの操作ではグループドラッグは開始されない。

### 2. ドラッグ中の追従と非構造ライブ更新

キャンバスの `on_mouse_move` で `dragging_group` が `Some((group_id, last_x, last_y))` のとき、ポインタ移動量を `graph_zoom` で割った `(dx, dy)` を `dragging_group_raw` に加算して未スナップ座標を更新する。
続けて純粋関数 `snap_group_position` を呼び、未スナップ座標を非負範囲（`x >= 0.0` かつ `y >= 0.0`）へクランプした上で、`NODE_GRID_SNAP_PX`（`16.0` px）のグリッドスナップと他ノードおよび他グループとの整列スナップ（閾値 `NODE_ALIGN_THRESHOLD_PX = 10.0` px）を適用し、`active_snap_guides` を更新する。

座標が求まったら、音声スレッドや波形描画を止めない非構造ライブ更新として `bridge.move_node_group(&group_id, snapped_pos)` を呼び出す。
`move_node_group` はメモリ上の `config.graph` 内で対象グループの `group.position` を更新し、`layout_group_members(&group, &mut graph.nodes)` によって全メンバーノードを新しい `group.position` 基準へ連動移動させた上で `mark_dirty()` を呼ぶ。
その後 `dragging_group` を `Some((group_id, cur_x, cur_y))` に更新して再描画を通知する。

### 3. ドロップ時の確定と Undo 記録

`handle_node_canvas_mouse_up` では、`dragging_group` を取り出してクリアし、`dragging_group_raw = None` および `active_snap_guides = (None, None)` に戻す。
`drag_start_graph_snapshot` と現在のグラフを比較し、対象グループの `group.position` が `f32::EPSILON` を超えて変化していれば、`bridge.persist_graph_positions()`（内部で `persist_metadata_only` を呼び、音声エンジンを止めずに検証と `config.toml` への保存を行う）を実行し、`push_graph_undo(prev)` で移動前のグラフを Undo 履歴（[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)）へ 1 ステップ記録する。
移動量が `f32::EPSILON` 以下の場合は単なるクリックとみなし、Undo 履歴を積まない。

### 4. グループ内メンバーノードのドラッグ維持

グループに所属するメンバーノード自体をドラッグした場合は、従来どおり `dragging_node` として処理する。
`handle_node_canvas_mouse_up` では `reorder_group_members_by_y` を呼び、現在の `group.position` を基準にグループ内の縦順並べ替えと再配置を行う。

### 5. グループ枠のレイアウト崩れ修正

定数 `GROUP_MIN_WIDTH: f32 = 260.0` を追加し、`GROUP_EMPTY_WIDTH` を `GROUP_MIN_WIDTH` とする。
`compute_group_bounds` でメンバーがいるグループの幅を計算する際も `((max_x - min_x) + GROUP_PAD_X * 2.0).max(GROUP_MIN_WIDTH)` を返し、空グループとメンバーありグループの双方で最小幅 `260.0` px 以上を保証する。

グループヘッダ行の `group.name` 要素には `min_w_0()`、`flex_1()`、`truncate()`（省略表示）を指定し、右側の `ON`、`BYP`、`Ungroup` ボタン群のコンテナには `shrink_0()` を指定する。
これによりグループ名が長い場合でもボタン群がグループ枠の右端からはみ出さない。

`GROUP_PAD_TOP` は `38.0` px から `66.0` px へ拡大する。
`in` と `out` ポートは `top = (NODE_HEADER_HEIGHT + 2.0) * zoom`（`32.0 * zoom`）、最小高さ `WCAG_TARGET_MIN_PX`（`24.0` px）で描画されるため、ポート下端は `56.0` px 付近に収まり、`group.position.y + 66.0` に配置される先頭メンバーノードの上端と重ならない。
`edge_bezier_geometry_with_width` のエッジ端点 Y 座標 `NODE_HEADER_HEIGHT + 12.0`（`+42.0` px）もポート領域（`32.0`〜`56.0` px）の中央付近と整合した状態を保つ。

## 実装しないこと

- グループ内メンバーノードを枠外へドラッグした際の自動グループ解除や他グループへの自動移動。
- 複数グループの同時ドラッグ移動。
- グループ枠のドラッグによる手動幅リサイズ。

## 型とデータ構造

`VoxidApp`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)）に次の 2 フィールドを追加する。

```rust
pub(crate) dragging_group: Option<(String, f32, f32)>,
pub(crate) dragging_group_raw: Option<(f32, f32)>,
```

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の定数と純粋関数を次のように定義する。

```rust
const GROUP_PAD_TOP: f32 = 66.0;
const GROUP_MIN_WIDTH: f32 = 260.0;
const GROUP_EMPTY_WIDTH: f32 = GROUP_MIN_WIDTH;

/// グループ枠のワールド座標を非負クランプ、グリッドスナップ、および整列スナップする純粋関数。
pub fn snap_group_position(
    raw: (f32, f32),
    moving_group_id: Option<&str>,
    graph: &AudioGraphConfig,
) -> ((f32, f32), Option<f32>, Option<f32>);
```

`GuiEngineBridge`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)）に音声エンジンを再構築しない非構造移動メソッドを追加する。

```rust
/// グループ座標と所属メンバーノード座標を音声エンジンを止めずにライブ更新する。
pub fn move_node_group(
    &mut self,
    group_id: &str,
    position: NodePosition,
) -> Result<(), EngineError>;

/// 現在のグラフ位置変更を音声エンジンを止めずに検証して保存する。
pub fn persist_graph_positions(&mut self) -> Result<(), EngineError>;
```

## 不変条件

- `I1`: グループ枠のドラッグ移動で `group.position` が `(gx, gy)`（`gx >= 0.0` かつ `gy >= 0.0`）へ更新されると、対象グループの `node_ids` に含まれる全メンバーノードの座標が `layout_group_members` により `x = gx + GROUP_PAD_X` および `y >= gy + GROUP_PAD_TOP` へ連動更新される。
- `I2`: グループ枠の `mouse_up` 時に `group.position` がドラッグ開始時より `f32::EPSILON` を超えて変化していれば、移動後のグループ座標とメンバーノード座標が確定保持され、移動前の `AudioGraphConfig` が Undo 履歴へ 1 件積まれ、Undo により移動前座標へ戻る。移動量が `f32::EPSILON` 以下の場合は Undo 履歴が増えない。
- `I3`: グループ所属ノード単体をドラッグして `mouse_up` した場合は、`reorder_group_members_by_y` が既存の `group.position` を保持したままメンバーの Y 座標順に `group.node_ids` を並べ替えて再配置する。
- `I4`: `compute_group_bounds` が返すグループ枠の幅は、空グループおよびメンバーありグループのいずれでも常に `GROUP_MIN_WIDTH`（`260.0` px）以上であり、ヘッダ内の `ON`、`BYP`、`Ungroup` ボタンの右端がグループ枠の右端を超えない。
- `I5`: グループ枠の `in` と `out` ポート領域の下端（`group.position.y + NODE_HEADER_HEIGHT + 2.0 + WCAG_TARGET_MIN_PX = group.position.y + 56.0`）は、先頭メンバーノードの上端（`group.position.y + GROUP_PAD_TOP = group.position.y + 66.0`）より常に小さく、両者の矩形が重ならない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空グループ `grp-1`（`(260.0, 120.0)`）を左ドラッグで `(320.0, 180.0)` 付近へ移動し `mouse_up` | `grp-1.position` がスナップ済み座標へ確定し、Undo 履歴が 1 件増え、Undo で `(260.0, 120.0)` へ戻る | `I1, I2` |
| メンバー 2 個を持つ `grp-1` を左ドラッグで `(-50.0, -30.0)` 方向へ移動 | `grp-1.position` は `(0.0, 0.0)` 以上へクランプされ、2 個のメンバーノードも新座標基準で連動移動する | `I1` |
| `grp-1` を移動量 `0.0` で左クリックして `mouse_up` | `grp-1.position` は変化せず、Undo 履歴は積まれない | `I2` |
| `grp-1` 内の先頭ノードを 2 番目ノードより下へドラッグして `mouse_up` | `grp-1.position` は維持されたまま `grp-1.node_ids` の順序が入れ替わり、`layout_group_members` で縦に整列する | `I3` |
| 長い名前 `"Very Long Group Name For Layout Test"` を持つメンバーありグループを描画 | `compute_group_bounds` の幅が `260.0` px 以上となり、`Ungroup` ボタンがグループ枠右端内に収まる | `I4` |
| メンバー 1 個を持つ `grp-1` を描画 | `in` / `out` ポートの矩形下端が先頭メンバーノードの上端より上にあり重ならない | `I5` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで、`snap_group_position` によるズーム換算デルタ追従、グリッドスナップと整列スナップ、非負クランプ、および `move_node_group` による全メンバーノード連動移動が検証される。
- `A2`: `crates/voxid-gui` のユニットテストで、グループドラッグ完了時の座標確定、Undo 履歴の 1 件記録（無移動時は非記録）、および Undo による移動前座標復元が検証される。
- `A3`: `crates/voxid-gui` のユニットテストで、グループ内メンバーノードのドラッグ＆ドロップが `reorder_group_members_by_y` により `node_ids` の縦順並べ替えとして動作することが検証される。
- `A4`: `crates/voxid-gui` のユニットテストおよび GPUI ヘッドレステストで、空グループと長い名前を持つメンバーありグループの幅が `260.0` px 以上であり、ヘッダ内の `ON`、`BYP`、`Ungroup` ボタンがグループ枠右端からはみ出さないことが検証される。
- `A5`: `crates/voxid-gui` のユニットテストおよび GPUI ヘッドレステストで、グループ枠の `in` と `out` ポートの矩形と先頭メンバーノードの矩形が重ならないことが検証される。

## テスト設計

テスト名は `adr` スキルの規則に従い、不変条件および受けいれ条件の番号を接頭辞に含める。

- `adr0098_i1_group_drag_moves_group_and_all_members`: グループ座標更新時に非負クランプ、グリッドスナップ、および全メンバーノード連動移動が行われることを検証する。
- `adr0098_i2_group_drag_mouseup_commits_and_pushes_undo`: ドラッグ移動ありの `mouse_up` で移動先座標が確定し Undo で元位置に戻ること、および移動なしクリックで Undo 履歴が増えないことを検証する。
- `adr0098_i3_member_node_drag_reorders_within_group`: グループ内ノードのドラッグと `mouse_up` で `group.position` を保ったまま `node_ids` が Y 座標順に並べ替わることを検証する。
- `adr0098_i4_a4_group_header_fits_within_min_width`: `compute_group_bounds` が `260.0` px 以上の幅を返すこと、および GPUI ヘッドレステストで長いグループ名でも `ON`、`BYP`、`Ungroup` の bounds 右端が `node-group-frame-{id}` の bounds 右端以下であることを検証する。
- `adr0098_i5_a5_group_ports_do_not_overlap_first_member`: GPUI ヘッドレステストで `port-group-in-{id}` と `port-group-out-{id}` の bounds 下端が先頭メンバーノードの bounds 上端以下であることを検証する。

## トレードオフ

`GROUP_PAD_TOP` を `38.0` px から `66.0` px へ増やすことでグループ枠全体の縦幅が `28.0` px 増えるが、ポートピンと先頭メンバーノードの視認性と操作性を優先した。
また、グループ枠の最小幅 `GROUP_MIN_WIDTH` を `260.0` px に広げることで幅 `176.0` px のメンバーノード右側に余白が生じるが、ヘッダ内操作ボタンのはみ出し防止とグループ名の可読性を優先した。
さらに、ドラッグ中は構造再コンパイルを伴う `bridge.set_graph` を使わず非構造更新（`move_node_group`）に限定することで、ドラッグ中の音切れと波形停止を防ぐ設計とした。

## 参考文献

- [ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md): ノードエディタの Undo/Redo 履歴管理
- [ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md): 非構造編集における音声と波形の連続性の維持
- [ADR 0091](0091-node-editor-empty-group-button.md): 空のノードグループ作成とヘッダ操作 UI
