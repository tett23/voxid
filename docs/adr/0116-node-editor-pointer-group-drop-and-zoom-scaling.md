# ADR 0116: ノードエディタのポインタ接触によるグループドロップ判定とズームアウト時のレイアウト縮小

Status: superseded [{"part":"実装すること / 2. ズームアウト時のノードカードおよびグループ枠の内部レイアウト縮小 (ボタンおよびポート最小寸法の 24.0 px 未満への縮小), 不変条件 / I5, 境界の入力と期待する振る舞い (graph_zoom = 0.5 行)","by":["docs/adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md"]},{"part":"実装すること / 1. (ワールド座標への変換と許容幅の zoom)、型とデータ構造 (screen_to_world_point)、不変条件 I1 と I2 の zoom","by":["docs/adr/0239-scale-node-positions-with-text-size.md"],"kind":"replace"}]

## 文脈

現行のノードエディタでは、ノードをドラッグしてグループへ挿入するとき、ノード矩形とグループ境界矩形の交差（`rects_intersect`）およびノード中心点のグループ内包（`point_in_rect`）のみでドロップ先を判定している。
しかし、ポインタがグループの枠線や内側へすでに接触していても、ドラッグ中ノードの矩形がまだグループ境界と重なっていない場合や、グループ所属ノードの中心点が元グループ寄りに残る場合は、グループ枠が緑色（`ACCENT_GREEN`）にハイライトされず、ドロップしてもグループへ挿入されない。

あわせて、ノードエディタをズームアウト（`graph_zoom < 1.0`）したとき、ノードカードの外枠幅（`NODE_WIDTH * zoom`）とグループ枠の座標および寸法は `zoom` で縮小される一方、カードおよびグループ内部のヘッダー余白、フォントサイズ、トグルやピルボタンの最小寸法、およびポートチップの寸法が固定値のまま描画される。
そのため、ズームアウト時に内部の要素が縮小されたカードやグループ枠からはみ出し、隣接するノードやグループへ重なって視認性と操作性を損なう事象が起きている。

本 ADR では、ポインタ座標がグループ境界へ接触した時点で即座にドロップ先としてハイライトおよび確定する判定仕様を定める。
さらに、`graph_zoom < 1.0` のズームアウト時にノードカードおよびグループ枠の内部レイアウトを `zoom` に比例して縮小し、枠外へのはみ出しを防ぐ描画仕様を定める。

## 調査した事項

`adr-proposals`（コミット `38ecccd`）の [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) を調査し、以下の事実を確認した。

### 1. グループドロップ判定とハイライトの現状

- **ドロップ先判定がノード矩形基準であること**: `find_drop_target_group_id`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L370-L434)）は、対象ノードのワールド矩形 `node_rect` と各グループ境界の交差 `rects_intersect` を検査し、既存グループ所属ノードが元グループ境界内に留まるときはさらにノード中心点の `point_in_rect` を要求している。ポインタの現在位置は引数に含まれない。
- **ドラッグ中の緑枠ハイライト**: `node-group-frame` 描画（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2579-L2604)）は `self.dragging_endpoint` が `Some((EndpointDragTarget::Node(nid), _, _))` のときに `find_drop_target_group_id` を呼び出し、一致したグループの枠色を `group_frame_border_color`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L451-L467)）で `ACCENT_GREEN` に切り替える。
- **ドロップ確定処理**: `handle_node_canvas_mouse_up`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1445-L1511)）も `find_drop_target_group_id(&curr, Some(&prev), nid)` の結果のみで別グループへの移動や未所属ノードのグループ挿入を決定しており、`ev.position` のポインタ座標を使っていない。
- **ポインタ座標の保持とワールド座標変換**: `on_mouse_move`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2510-L2545)）は `self.dragging_endpoint` に `(target, cur_x, cur_y)` を保存している。また、ホイールズーム処理（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2493-L2497)）では `graph_canvas_origin`（`ox`, `oy`）、`graph_pan`、および `graph_zoom` を用いて `((cursor_x - ox) / zoom - pan.0, (cursor_y - oy) / zoom - pan.1)` でキャンバス上のスクリーン座標をワールド座標へ変換している。

### 2. ズームアウト時の内部レイアウト固定値

- **ノードカードとグループ枠の外形**: `node-group-frame`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2598-L2633)）は `.w(px(gw)).h(px(gh))` で、`node-card`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2758-L2772)）は `.w(px(NODE_WIDTH * zoom))` でそれぞれ `zoom` 倍率の寸法を持つが、どちらも `.overflow_hidden()` を持たない。
- **ポートチップとグループポート配置の固定値**: `render_graph_port_chip`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1091-L1145)）は `.min_h(px(WCAG_TARGET_MIN_PX))`、`.px_1()`、`.py(px(2.0))`、`.text_sm()`、および `ICON_SIZE_XS_PX` を固定で使用する。また、グループの `in`/`out` ポートチップ（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2666-L2690)）は `.left(px(4.0))` および `.right(px(4.0))` の固定オフセットを使用している。
- **ヘッダーとトグルボタンの固定値**: `render_endpoint_header`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1147-L1253)）は `.px_2().py_1()` と `.text_sm()` のタイトルに加え、`on_off_toggle`、`small_toggle`、および `pill_button`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12684-L12869)）を呼び出している。これらのボタン関数は `button_target_spec`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L577-L597)）の `min_width_px`（`WCAG_TARGET_MIN_PX` = `24.0`）および `min_height_px`、固定のパディング（`.px_3()`、`.py_1()`、`.px(8.0)`、`.py(3.0)`）、および `.text_sm()` を適用する。
- **パラメータバッジの固定値**: `node-card` 内の `param_badge`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2830-L2843)）は `.px_2().pb_1().text_xs()` を固定で使用している。

## 実装すること

### 1. ポインタ接触によるグループドロップ判定と緑枠ハイライト

グループ挿入可能なノード（`EndpointDragTarget::Node(nid)`）をドラッグしている間、現在のポインタ座標をワールド座標へ変換し、グループ枠への接触判定を最優先で用いる。

1. **ワールド座標への変換**: 描画時（`node-group-frame` の `drop_target_group_id` 計算）は `self.dragging_endpoint` の `(cur_x, cur_y)` を、ドロップ確定時（`handle_node_canvas_mouse_up`）は `ev.position` の `(x, y)` をそれぞれ `graph_canvas_origin`（`ox`, `oy`）、`graph_pan`（`pan`）、および `zoom = self.graph_zoom.max(0.1)` を用いて `((x - ox) / zoom - pan.0, (y - oy) / zoom - pan.1)` により `pointer_world` へ変換する。
2. **ポインタ接触判定の導入**: 新規純粋関数 `find_drop_target_group_id_at(graph, prev_graph, node_id, pointer_world, zoom)` を設ける。`pointer_world` が `Some((px_w, py_w))` のときは、自グループ以外の互換グループ（空または既存メンバーを持つグループ）の各境界 `(gx, gy, gw, gh)` を縁接触許容値 `tol = GROUP_DROP_EDGE_TOLERANCE_PX / zoom.max(0.1)`（`GROUP_DROP_EDGE_TOLERANCE_PX = 4.0`）だけ外側に広げた矩形 `(gx - tol, gy - tol, gw + 2.0 * tol, gh + 2.0 * tol)` に `(px_w, py_w)` が含まれるかを検査する。
3. **複数候補の優先順位**: ポインタが複数のグループ境界（許容幅込み）に同時に接触した場合は、グループ中心からポインタ座標までの二乗距離が最小のグループを優先し、同距離では `node_groups` 配列の先頭側を採用する。
4. **即時の緑枠ハイライトとドロップ確定**: ドラッグ中の描画でこの判定によりグループが選ばれた瞬間、対象グループの枠色を `ACCENT_GREEN` で描画する。そのまま `mouse_up` が発生したときは、ドラッグ中ノードが別グループに所属していた場合も含め、同じ `find_drop_target_group_id_at` の戻り値に従って対象グループへ挿入または移動する。
5. **非ポインタ呼び出しのフォールバック**: `pointer_world` が `None` のときは従来の `rects_intersect` および中心点 `point_in_rect` 判定へフォールバックし、既存の `find_drop_target_group_id` 呼び出し元や既存テストの振る舞いを維持する。

### 2. ズームアウト時のノードカードおよびグループ枠の内部レイアウト縮小

ノードカードおよびグループ枠の内部要素は、`graph_zoom` を引数またはスケール係数 `layout_scale = zoom.min(1.0)`（`zoom >= 1.0` では `1.0`、あるいは全ズーム域で最小ターゲット寸法制約と整合する比例係数）として縮小描画する。
特に `graph_zoom < 1.0` のズームアウト時において、すべての内部寸法を `zoom` に比例させてカードおよびグループ枠内に収める。

1. **ヘッダー余白とタイトルフォント**: `render_endpoint_header` に `zoom`（またはスケール係数 `scale = zoom.min(1.0)`）を渡し、ヘッダーの水平パディング（基準 `8.0 * scale`）、垂直パディング（基準 `4.0 * scale`）、要素間隔（`4.0 * scale`）、およびタイトルのフォントサイズ（`.text_size(px(14.0 * scale))`）を縮小する。あわせて `with_truncated_tooltip` へ渡すフォントサイズ基準値も `14.0 * scale` に合わせる。
2. **トグルボタンとピルボタンの縮小**: `node_editor.rs` から呼ばれる `ON`/`OFF` トグル、`BYP` トグル、および `Ungroup` ピルボタンについて、拡大または等倍時（`zoom >= 1.0`）は `button_target_spec` に従って `WCAG_TARGET_MIN_PX`（`24.0` px）以上を維持する一方、ズームアウト時（`zoom < 1.0`）は `min_w`、`min_h`、水平および垂直パディング（`px` と `py`）、および文字サイズ（`14.0 * scale`）を `scale` 倍へ縮小するスケーリング版ヘルパーまたはスケール指定手段を設ける。
3. **ポートチップとグループポート配置の縮小**: `render_graph_port_chip` で `.min_h(px(WCAG_TARGET_MIN_PX * scale))`、`.px(px(4.0 * scale))`、`.py(px(2.0 * scale))`、`.gap(px(4.0 * scale))`、`.text_size(px(14.0 * scale))`、およびアイコンサイズ `ICON_SIZE_XS_PX * scale` を適用する。グループ枠の `in`/`out` ポートチップ配置でも水平オフセットを `.left(px(4.0 * scale))` および `.right(px(4.0 * scale))` とし、ノードカードのポート行パディング（`p_1` / `gap_1`）および `param_badge` のパディングと文字サイズ（`.text_size(px(12.0 * scale))`）も `scale` 倍する。
4. **はみ出し防止のクリッピング**: `node-card` と `node-group-frame` の両コンテナに `.overflow_hidden()` を付与し、極小ズームや長いラベル、または複数ボタンの並びであっても縮小後のカードやグループ枠の外へ描画が溢れないようにする。

## 実装しないこと

- ズームイン時（`graph_zoom > 1.0`）における `WCAG_TARGET_MIN_PX` を下回るボタンやポートの縮小、およびテキストの自動折り返しレイアウトへの変更。
- ノードカード幅 `NODE_WIDTH`、グループパディング定数（`GROUP_PAD_X`、`GROUP_PAD_TOP`、`GROUP_PAD_BOTTOM`）、および `compute_group_bounds` のワールド座標計算式の変更。
- 複数ノード選択状態での一括ドラッグによるグループドロップ対応。
- グループ枠に所属するノードと非対応ノード（`Input`、`Output`、`Splitter`、`Mixer`）の互換性ルールの変更。

## 型とデータ構造

永続化される設定型（`AudioGraphConfig`、`NodeGroupConfig`、`GraphNodeConfig`）は変更しない。
[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) に定数と純粋関数を追加または整理し、既存の `find_drop_target_group_id` は互換ラッパーとして残す。

```rust
const GROUP_DROP_EDGE_TOLERANCE_PX: f32 = 4.0;

fn screen_to_world_point(
    screen_pos: (f32, f32),
    canvas_origin: (f32, f32),
    pan: (f32, f32),
    zoom: f32,
) -> (f32, f32);

fn find_drop_target_group_id_at(
    graph: &AudioGraphConfig,
    prev_graph: Option<&AudioGraphConfig>,
    node_id: &str,
    pointer_world: Option<(f32, f32)>,
    zoom: f32,
) -> Option<String>;
```

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) には、既存の `on_off_toggle`、`small_toggle`、および `pill_button` の挙動（`scale == 1.0` 相当で `WCAG_TARGET_MIN_PX` 以上を保証）を保ったまま、ズームアウト時の縮小係数 `scale: f32` を受け取るヘルパー（例として `on_off_toggle_scaled`、`small_toggle_scaled`、`pill_button_scaled`）を追加する。

## 不変条件

- `I1`: `screen_to_world_point((sx, sy), (ox, oy), pan, zoom)` は `zoom` が `0.1` 以上であるとき `((sx - ox) / zoom - pan.0, (sy - oy) / zoom - pan.1)` を返し、キャンバス描画変換 `(world + pan) * zoom + origin` の逆変換と一致する。
- `I2`: グループ挿入可能なノードをドラッグ中、`pointer_world` が `Some((px, py))` であり、かつ自グループ以外のグループ境界から `GROUP_DROP_EDGE_TOLERANCE_PX / zoom.max(0.1)` 以内に `(px, py)` が接触または内包されているとき、ノード矩形がグループ境界と未交差であっても `find_drop_target_group_id_at` はそのグループ ID を返す。
- `I3`: `pointer_world` が複数の互換グループ境界（許容幅込み）に同時に接触しているとき、`find_drop_target_group_id_at` はポインタ座標からグループ中心までの距離が最小のグループ ID を返す。
- `I4`: `pointer_world` が `None` のとき、`find_drop_target_group_id_at` は `find_drop_target_group_id` と同一の `rects_intersect` および中心点 `point_in_rect` 判定結果を返す。
- `I5`: ズームアウト時（`scale = zoom.min(1.0) < 1.0`）の内部レイアウト寸法（ヘッダー余白、タイトルとバッジとボタンとポートの文字サイズ、トグルおよびピルボタンの `min_w` と `min_h` とパディング、ポートチップの `min_h` とパディングとアイコンサイズ、およびグループポート水平オフセット）は基準寸法に `scale` を乗じた値となり、`zoom >= 1.0` のときは `scale = 1.0` として `WCAG_TARGET_MIN_PX` 以上を維持する。
- `I6`: すべての `node-card` および `node-group-frame` は `.overflow_hidden()` を持ち、ズームアウト時に内部要素が外形矩形の外へ描画されない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `screen_pos = (300.0, 200.0)`、`origin = (100.0, 50.0)`、`pan = (20.0, 10.0)`、`zoom = 0.5` | `pointer_world = (380.0, 290.0)` を返す | `I1` |
| ノード矩形がグループ `grp-1` と未交差だが、`pointer_world` が `grp-1` の右端から `4.0 / zoom` px 以内 | `find_drop_target_group_id_at` が `Some("grp-1")` を返し、描画時枠色が `ACCENT_GREEN` になる | `I2` |
| グループ `grp-1` 所属ノードをドラッグし、ノード中心が `grp-1` 側に残ったまま `pointer_world` が `grp-2` 内へ接触して `mouse_up` | `grp-1` から外れて `grp-2` へ挿入される | `I2` |
| `pointer_world` が `grp-1` と `grp-2` の重複領域にあり、`grp-2` の中心により近い | `find_drop_target_group_id_at` が `Some("grp-2")` を返す | `I3` |
| `pointer_world = None` で `find_drop_target_group_id_at` を呼び出す | 従来の `rects_intersect` 基準で同一結果を返す | `I4` |
| `graph_zoom = 0.5` で `node-card` と `node-group-frame` を描画 | `ON`/`BYP`/`Ungroup` とポートチップの最小高さが `WCAG_TARGET_MIN_PX * 0.5` になり、カードとグループが `.overflow_hidden()` を持つ | `I5, I6` |
| `graph_zoom = 1.0` および `1.5` でトグルとポートチップを描画 | `scale = 1.0` となり、`min_w` および `min_h` が `WCAG_TARGET_MIN_PX` 以上に保たれる | `I5` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで、スクリーン座標からワールド座標への変換、ポインタのグループ縁接触（`GROUP_DROP_EDGE_TOLERANCE_PX / zoom`）でのターゲット検出、複数候補時の中心距離優先、`pointer_world = None` フォールバック、およびズームアウト時の内部スケール値が検証される。
- `A2`: ノードエディタでノードをドラッグして別グループの枠縁または内側へポインタが触れた時点で対象グループ枠が `ACCENT_GREEN` に変化し、そのままドロップするとグループ挿入または別グループ移動が完了する。
- `A3`: ノードエディタをズームアウト（`graph_zoom < 1.0`）した状態で、ノードカードおよびグループ枠内のヘッダー、ボタン、バッジ、ポートチップが枠内に収まり、隣接ノードへはみ出さない。
- `A4`: `cargo test -p voxid-gui` がパスする。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、不変条件および受けいれ条件の番号を接頭辞に含める。

- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) のテストモジュールに次のテストを追加する。
  - `adr0116_i1_a1_screen_to_world_point_inverts_canvas_transform`: 任意の `origin`、`pan`、`zoom`（`0.5`、`1.0`、`1.5`）で `screen_to_world_point` が描画座標変換の逆変換と一致することを検証する。
  - `adr0116_i2_a1_pointer_edge_contact_selects_drop_target_group`: ノード矩形がグループ境界と重なっていない場合でも、ポインタ座標がグループ縁から `GROUP_DROP_EDGE_TOLERANCE_PX / zoom` 以内に接触していればそのグループが返り、許容幅を超えると `None` になることを検証する。
  - `adr0116_i2_a1_mouse_up_drops_into_pointer_contacted_group`: ポインタ接触中のグループに対して `handle_node_canvas_mouse_up` がグループ挿入および別グループ移動を実行することを検証する。
  - `adr0116_i3_a1_pointer_overlapping_groups_prefers_nearest_center`: ポインタが複数グループの許容範囲に同時に触れているとき、中心距離が近いグループが選ばれることを検証する。
  - `adr0116_i4_a1_none_pointer_falls_back_to_rect_intersection`: `pointer_world = None` のときに従来の `rects_intersect` 判定と一致することを検証する。
  - `adr0116_i5_i6_a1_zoom_out_scales_interior_layout_and_preserves_wcag_at_1x`: `zoom < 1.0` でスケール後のボタン、ポート、およびフォント寸法が `zoom` 倍になり、`zoom >= 1.0` では `WCAG_TARGET_MIN_PX` 以上が維持されることを検証する。

## トレードオフ

ポインタ座標がグループ枠へ接触した時点でノード矩形の重なりより先にグループドロップを成立させる設計としたため、大きなノードや1要素グループ内のノードをドラッグした際も、利用者がポインタを向けたグループへ直感的にドロップできる。
一方で、ノードの端だけがグループにかすっていてもポインタがグループ外にあれば意図せず吸い込まれないため、誤挿入も抑えられる。

ズームアウト時（`graph_zoom < 1.0`）に内部ボタンとポートチップの最小寸法を `WCAG_TARGET_MIN_PX * zoom` へ縮小する設計は、極小ズーム時のターゲットサイズが 24px 未満になる点と引き換えに、カード間の重なりや操作不能なはみ出しを解消する。
等倍以上（`graph_zoom >= 1.0`）では `scale = 1.0` を維持するため、標準表示における WCAG 2.2 ターゲットサイズ要件（[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md)）は引き続き満たされる。

## 参考文献

- [ADR 0056: WCAG ターゲットサイズ・タイポグラフィ・SE フィルタレイアウトの統一](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0105: ノードエディタのグループへのドラッグ＆ドロップ挿入とグループ外ドラッグ解除](0105-node-editor-drag-drop-into-and-out-of-group.md)
- [ADR 0114: ノードエディタの選択排他性と1要素グループへのドロップ修正](0114-node-editor-selection-exclusivity-and-group-drop.md)
