# ADR 0127: ノードエディタのエッジ障害物回避ルーティングと自動整列の垂直配置最適化

Status: superseded [{"part":"実装すること 1（重心順の並べ替えとカードを押し下げる処理）、I6","by":["docs/adr/0297-align-main-flow-and-reserve-edge-lanes.md"],"kind":"replace"},{"part":"I5 と、描画と当たり判定が使う関数","by":["docs/adr/0297-align-main-flow-and-reserve-edge-lanes.md"],"kind":"supplement"}]

## 文脈

現行のノードエディタでは、エッジの両端点の間に別のノードやグループ（例として `System Audio -> Splitter 1` の間に配置された `Group 1`）が存在するとき、エッジが中間障害物の矩形を一直線に横切って描画される。
この挙動では、実際には `Group 1` へ接続されていないエッジが `Group 1` の中央を貫通して見え、信号経路の接続関係を誤認しやすい。

この問題には二つの原因がある。
第一に、`apply_auto_align_layout` が各列のエンドポイントを現在の Y 座標と ID の順だけで上端から機械的に積み上げるため、隣接列の接続関係や中間列をまたぐスキップ層エッジを考慮して縦位置を調整できない。
第二に、描画とヒット判定の双方が端点座標のみを受け取る単一 3 次ベジェ曲線 `edge_bezier_geometry_with_width` に依存しているため、中間障害物との交差判定も迂回経路の生成も行われない。

そこで本 ADR では、自動整列における垂直配置最適化とベジェ曲線の障害物回避ルーティングを組み合わせる仕様を定める。
具体的には、`apply_auto_align_layout` へ重心順の列内並べ替えとスキップ層エッジの垂直レーン確保を追加して貫通自体を減らしつつ、トポロジ上または手動配置で障害物と交差するエッジは `edge_routed_segments` により水平接線を持つ 2〜3 区間の 3 次ベジェ曲線で上下の余白へ迂回させる。

## 調査した事項

`adr-proposals`（コミット `80d19ca`）の [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) および [crates/voxid-gui/tests/adr0101_share_node_group_edge_code.rs](../../crates/voxid-gui/tests/adr0101_share_node_group_edge_code.rs) を調査し、以下の事実を確かめた。

- **自動整列の縦方向配置**: `apply_auto_align_layout`（[crates/voxid-gui/src/node_editor.rs#L1055-L1227](../../crates/voxid-gui/src/node_editor.rs#L1055-L1227)）は列ごとに `(current_y, id)` でソートし、`AUTO_ALIGN_START_Y`（`32.0`）から `AUTO_ALIGN_MIN_VERTICAL_GAP_PX`（`32.0`）間隔で順に配置している。隣接列の接続先 Y 座標による並べ替えや、スキップ層エッジ（`to_col - from_col > 1`）を避ける縦位置シフトは行われていない。
- **単一 3 次ベジェ幾何**: `edge_bezier_geometry_with_width`（[crates/voxid-gui/src/node_editor.rs#L852-L867](../../crates/voxid-gui/src/node_editor.rs#L852-L867)）は `BezierQuad`（`((f32, f32), (f32, f32), (f32, f32), (f32, f32))`）を 1 組だけ返し、始点 `from.1 + (NODE_HEADER_HEIGHT + 12.0) * zoom` から終点 `to.1 + (NODE_HEADER_HEIGHT + 12.0) * zoom` までを結ぶ。
- **キャンバス描画ループ**: エッジ描画（[crates/voxid-gui/src/node_editor.rs#L2573-L2606](../../crates/voxid-gui/src/node_editor.rs#L2573-L2606)）は `endpoint_rects_for_canvas` から始点、終点、および幅のみを取り、`edge_bezier_geometry_with_width` の結果に対して `PathBuilder::move_to` と `pb.cubic_bezier_to` を 1 回だけ呼んでいる。
- **ヒット判定**: `hit_test_edge_with_widths`（[crates/voxid-gui/src/node_editor.rs#L906-L938](../../crates/voxid-gui/src/node_editor.rs#L906-L938)）も `edge_bezier_geometry_with_width` を呼び、25 点（`step in 0..=24`）の離散サンプリングから `EDGE_HIT_THRESHOLD_PX`（`10.0` px）以内の最近傍エッジと中点 `eval_cubic_bezier(..., 0.5)` を返す。左右クリックハンドラ（[2667〜2725 行目](../../crates/voxid-gui/src/node_editor.rs#L2667-L2725)）はこれを呼んで選択および右クリックコンテキストメニュー表示を行う。
- **端点矩形と障害物候補の構築**: `endpoint_rects`（[crates/voxid-gui/src/node_editor.rs#L2478-L2489](../../crates/voxid-gui/src/node_editor.rs#L2478-L2489)）は全ノードの `(x, y, NODE_WIDTH * zoom)` と `compute_group_bounds` から得た全グループの `(x, y, width)` を持つが、高さ情報を持たず、グループ所属ノードとスタンドアロンノードを区別していない。
- **既存テストのシグネチャ依存**: [crates/voxid-gui/tests/adr0101_share_node_group_edge_code.rs#L175-L197](../../crates/voxid-gui/tests/adr0101_share_node_group_edge_code.rs#L175-L197) は `edge_bezier_geometry_with_width` と 4 引数の `hit_test_edge_with_widths` を直接呼び出して検証している。

## 実装すること

### 1. 自動整列 `apply_auto_align_layout` の垂直配置最適化

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `apply_auto_align_layout` において、各列の X 座標決定（[ADR 0120](0120-auto-align-group-endpoints-and-no-overlap.md)）を保ったまま、列内の縦順と Y 座標の決定を拡張する。

第一に、接続エンドポイント同士を水平方向に揃えるため、列内順序を重心（barycenter）法で並べ替える。
列 `0..=max_col` に対して前向きパス（接続元列の平均 Y 順）と後ろ向きパス（接続先列の平均 Y 順）を各 2 回反復し、接続を持たないエンドポイントは相対順序（`current_y` と `id` の順）を保つ。

第二に、中間列をまたぐスキップ層エッジ（`to_col - from_col > 1`）を検出し、障害物となる中間ノードやグループを貫通しない水平レーンを縦移動で確保する。
初期積み上げ後の各スキップ層エッジ `(u -> v)` について、端点 `u` と `v` のポート Y 座標帯 `[min(port_y_u, port_y_v) - EDGE_AVOID_MARGIN_PX, max(port_y_u, port_y_v) + EDGE_AVOID_MARGIN_PX]` と中間列 `from_col < c < to_col` の障害物矩形 `w` が垂直方向に重なるかを判定する。
重なりが生じたときは、中間障害物 `w` をスキップ層レーンの下側へ押し下げる配置と、スキップ層の両端点 `u` および `v` を `w` の下側へ移動する配置を比較し、列内の非重複制約（`AUTO_ALIGN_MIN_VERTICAL_GAP_PX` 以上のギャップ）と `NODE_GRID_SNAP_PX` スナップを満たしたうえで総垂直移動量が小さい方を採用する。

この最適化後も、密集したグラフや手動配置によって依然として中間障害物と交差するエッジについては、次のセクション 2〜5 のベジェ障害物回避ルーティングが迂回経路を生成する。

### 2. 共通ルーティング関数 `edge_routed_segments` の導入

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) に `pub fn edge_routed_segments(...) -> Vec<BezierQuad>` を追加する。
この関数は、1 本のエッジに対する描画用 `PathBuilder` ループとヒット判定の両方が同一の経路を得るための単一の情報源とする。

キャンバス描画ループは `edge_routed_segments` が返す全 `BezierQuad` セグメントを順に `pb.cubic_bezier_to` で連結して描画する。
最初のセグメントの始点 `segments[0].0` で `pb.move_to` を呼び、各セグメント `( _, p1, p2, p3 )` に対して `pb.cubic_bezier_to(p3, p1, p2)` を実行する。

ヒット判定は、新設する `hit_test_edge_with_obstacles` が各エッジに対して `edge_routed_segments` を呼び出し、返された全セグメントをそれぞれ `0..=24` の 25 点でサンプリングして最短距離を判定する。
ヒット時に返す代表中点は、セグメント数が 1 のときは `eval_cubic_bezier(segments[0], 0.5)`、2 のときは接続点 `segments[0].3`、3 のときは中央区間の中点 `eval_cubic_bezier(segments[1], 0.5)` とし、迂回曲線上の位置を返す。
既存の `hit_test_edge_with_widths` は後方互換のためシグネチャを保ち、障害物スライスに空スライス `&[]` を渡して `hit_test_edge_with_obstacles` へ委譲する。

### 3. 中間障害物矩形の収集と除外規則

障害物矩形はキャンバスローカル座標 `(x, y, w, h)`（px 単位）で表し、識別子 `id` と紐づけて収集する。
収集対象は、`!is_node_in_any_group(&node.id, &graph.node_groups)` を満たすスタンドアロンノード（幅 `NODE_WIDTH * zoom`、高さ `node_card_height(node) * zoom`）および `compute_group_bounds` が境界を返す全グループ（幅 `gw_w * zoom`、高さ `gh_w * zoom`）とする。

エッジ `edge` ごとのルーティング時には、次の障害物を除外する。

- `edge.from.node_id` および `edge.to.node_id` に一致するノードまたはグループ
- `edge.from.node_id` または `edge.to.node_id` がグループである場合、そのグループの `node_ids` に含まれるメンバーノード

この除外により、端点自身および端点グループ内部のメンバーが障害物として誤検出されることを防ぐ。

### 4. 非交差時の既存曲線保持

各障害物矩形 `(ox, oy, ow, oh)` に対し、余白 `margin = EDGE_AVOID_MARGIN_PX * zoom`（`EDGE_AVOID_MARGIN_PX = 16.0`）を四辺に加えたパディング済み障害物矩形 `(ox - margin, oy - margin, ow + 2.0 * margin, oh + 2.0 * margin)` を定義する。

最初に `edge_bezier_geometry_with_width((fx, fy), fw, (tx, ty), zoom)` で既定の単一 3 次ベジェ曲線 `default_quad` を計算する。
`default_quad` を `0..=24` で分割した 24 本の線分がいずれのパディング済み障害物矩形とも交差しない場合、`edge_routed_segments` は `vec![default_quad]` を返し、既存の単一ベジェ曲線をそのまま維持する。

### 5. 交差時の上下迂回ルーティング

`default_quad` が 1 つ以上のパディング済み障害物矩形と交差する場合、交差した全障害物の統合垂直スパン `[min_y, max_y]` および統合水平スパン `[min_x, max_x]` を求める。
ここで `min_y` は交差障害物群の上端 `oy` の最小値、`max_y` は下端 `oy + oh` の最大値である。

迂回先の Y 座標 `clearance_y` は、上側候補 `above_y = min_y - margin` と下側候補 `below_y = max_y + margin` から短い経路を選ぶ。
始点 `start = (sx, sy)` と終点 `end = (ex, ey)` に対する垂直移動距離をそれぞれ `dist_above = (sy - above_y).abs() + (ey - above_y).abs()` と `dist_below = (sy - below_y).abs() + (ey - below_y).abs()` で比較し、`dist_above < dist_below` なら `above_y`、`dist_below < dist_above` なら `below_y` を選ぶ。
距離が同値（`(dist_above - dist_below).abs() <= f32::EPSILON`）のときは、`above_y >= 4.0` であれば `above_y` を優先し、それ以外は `below_y` を選ぶ。

選択した `clearance_y` を通る迂回経路は、端点と接続点で水平接線（制御点の Y 座標が隣接する端点または接続点の Y 座標と等しい）を持つ 2 区間または 3 区間の 3 次ベジェ曲線で構成する。
水平接線により、`clearance_y` 付近で曲線が障害物側へオーバーシュートしない。

- **3 区間経路**（`sx < enter_x` かつ `exit_x < ex`、ここで `enter_x = min_x - margin`、`exit_x = max_x + margin`）:
  1. 進入区間: `(sx, sy)` から `(enter_x, clearance_y)` へ水平接線で結ぶ。
  2. 通過区間: `(enter_x, clearance_y)` から `(exit_x, clearance_y)` へ水平線分相当の 3 次ベジェ曲線（制御点 Y = `clearance_y`）で結ぶ。
  3. 脱出区間: `(exit_x, clearance_y)` から `(ex, ey)` へ水平接線で結ぶ。
- **2 区間経路**（障害物が端点と水平方向に重なる場合や `sx >= ex` の逆向きエッジの場合）:
  1. 前半区間: `(sx, sy)` から `(mid_x, clearance_y)`（`mid_x = 0.5 * (sx + ex)`）へ水平接線で結ぶ。
  2. 後半区間: `(mid_x, clearance_y)` から `(ex, ey)` へ水平接線で結ぶ。

各区間の制御点 X オフセットは、端点間 X 距離の半分 `((p3.0 - p0.0).abs() * 0.5)` を基準とし、逆向きエッジでも滑らかな S 字を保つよう、進入または脱出方向に応じて最小オフセット `40.0 * zoom` を適用する。
生成した迂回セグメントが別の未統合障害物と交差する場合は、その障害物を統合スパンへ追加して `clearance_y` とセグメントを再計算する（最大で障害物数回まで反復）。
この反復により、複数の独立した障害物が縦横に並ぶ場合でも、いずれの障害物矩形とも交差しない迂回経路を得る。

## 実装しないこと

- [ADR 0120](0120-auto-align-group-endpoints-and-no-overlap.md) が定める列 X 座標のトポロジカル割り当てやグループ内メンバー順序の変更。
- A* グリッド探索や直交マンハッタン配線への変更。
- エッジどうしの重なり回避やエッジラベル描画の追加。
- 永続化データ構造（`AudioGraphConfig`）への経路座標の保存。

## 型とデータ構造

永続化される設定型（`AudioGraphConfig`、`NodeGroupConfig`、`GraphNodeConfig`）および自動整列関数（`apply_auto_align_layout`、`compute_auto_align_positions`）の公開シグネチャは変更しない。
[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) に定数 `EDGE_AVOID_MARGIN_PX`、障害物型 `EdgeObstacleRect`、ならびにルーティングおよびヒット判定関数を追加する。

```rust
const EDGE_AVOID_MARGIN_PX: f32 = 16.0;

#[derive(Debug, Clone, PartialEq)]
pub struct EdgeObstacleRect {
    pub id: String,
    pub rect: (f32, f32, f32, f32), // (x, y, width, height) in canvas-local px
}

pub fn edge_routed_segments(
    from: (f32, f32),
    from_width_screen: f32,
    to: (f32, f32),
    zoom: f32,
    obstacles: &[EdgeObstacleRect],
    excluded_ids: &[&str],
) -> Vec<BezierQuad>;

pub fn hit_test_edge_with_obstacles(
    cursor: (f32, f32),
    edges: &[GraphEdgeConfig],
    endpoint_rects: &BTreeMap<String, (f32, f32, f32)>,
    obstacles: &[EdgeObstacleRect],
    excluded_by_edge: &BTreeMap<(String, String), Vec<String>>,
    zoom: f32,
) -> Option<(GraphEdgeConfig, (f32, f32))>;
```

`hit_test_edge_with_widths` は既存シグネチャのまま `hit_test_edge_with_obstacles` へ空の障害物一覧を渡して呼び出す。
キャンバス描画および左右クリックハンドラは、共通のヘルパーから構築した `obstacles` と `excluded_by_edge` を使用する。

## 不変条件

- `I1`: `edge_routed_segments` は常に 1〜3 個の `BezierQuad` を返し、先頭セグメントの始点 `segments[0].0` と末尾セグメントの終点 `segments[segments.len() - 1].3` は同一引数の `edge_bezier_geometry_with_width` の始点と終点に一致し、隣接セグメント間は `segments[k].3 == segments[k + 1].0` で連続する。
- `I2`: いずれのパディング済み非除外障害物矩形も既定曲線 `edge_bezier_geometry_with_width` と交差しないとき（障害物が空の場合を含む）、`edge_routed_segments` は長さ 1 の `vec![edge_bezier_geometry_with_width(...)]` を返す。
- `I3`: `edge.from.node_id`、`edge.to.node_id`、および端点グループに所属するメンバーノードの ID が `excluded_ids` に含まれるとき、それらの障害物矩形は交差判定と迂回計算から除外される。
- `I4`: 既定曲線が 1 つ以上のパディング済み非除外障害物矩形と交差するとき、`edge_routed_segments` は 2〜3 個の水平接線 3 次ベジェ区間を返し、選択された `clearance_y` は上側経路 `min_y - EDGE_AVOID_MARGIN_PX * zoom` と下側経路 `max_y + EDGE_AVOID_MARGIN_PX * zoom` のうち垂直移動距離が短い側（同距離かつ `above_y >= 4.0` のときは上側）であり、返された全区間上のサンプリング線分はいずれの非除外障害物矩形とも交差しない。
- `I5`: キャンバス描画の `PathBuilder` と `hit_test_edge_with_obstacles` は同一の `edge_routed_segments` を使用し、迂回したエッジの中間点近傍で `hit_test_edge_with_obstacles` が `Some((edge, midpoint))` を返す一方、迂回により回避された障害物中央の座標では `None` を返す。
- `I6`: `apply_auto_align_layout` は、スキップ層エッジ `(u -> v)`（`to_col - from_col > 1`）と中間列の障害物 `w` が存在し、垂直再配置によって列内非重複とグリッドスナップを保ったまま回避できるとき、`u` と `v` のポート Y 座標を結ぶ水平帯が `w` の矩形と交差しない Y 座標へエンドポイントを配置する。
- `I7`: `apply_auto_align_layout` の垂直配置最適化後も、`ADR 0120` の全エンドポイント非重複（[ADR 0120](0120-auto-align-group-endpoints-and-no-overlap.md) `I1`）、グループメンバー内包（[ADR 0120](0120-auto-align-group-endpoints-and-no-overlap.md) `I2`）、列 X 座標間隔（[ADR 0120](0120-auto-align-group-endpoints-and-no-overlap.md) `I3`）、および `NODE_GRID_SNAP_PX` スナップと `AUTO_ALIGN_MIN_VERTICAL_GAP_PX` 以上のギャップ（[ADR 0120](0120-auto-align-group-endpoints-and-no-overlap.md) `I4`）が成り立ち、整列済みグラフへの再適用は `false` を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 障害物が空、または既定曲線と交差する障害物なし | `edge_routed_segments` は長さ 1 の `edge_bezier_geometry_with_width` 同一曲線を返す | `I1, I2` |
| 障害物が `from` または `to` 端点自身のみ | 除外規則により障害物なしと扱われ、既定の単一曲線を返す | `I2, I3` |
| 端点間にグループ障害物 1 個があり、上側迂回のほうが垂直距離が短い | `above_y = min_y - EDGE_AVOID_MARGIN_PX * zoom` を通る 2〜3 区間を返し、障害物矩形と交差しない | `I1, I4` |
| 上側と下側の垂直距離が同値で `above_y >= 4.0` | 上側経路 `above_y` を優先して迂回する | `I4` |
| 上側と下側の垂直距離が同値で `above_y < 4.0` | 下側経路 `below_y` を選択して迂回する | `I4` |
| 迂回後の曲線中点へのカーソル入力と障害物中央へのカーソル入力 | 曲線中点では `Some((edge, midpoint))` を返し、障害物中央では `None` を返す | `I5` |
| `System Audio (col 0) -> Splitter 1 (col 2)` が `Group 1 (col 1)` をまたぐグラフへの `apply_auto_align_layout` | 垂直再配置により `System Audio` と `Splitter 1` の水平帯が `Group 1` と交差せず、列内ギャップ `32.0` px 以上かつ `16.0` px スナップを保ち、再実行で `false` を返す | `I6, I7` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで、障害物なし時の単一ベジェ保持（`I2`）、端点およびグループメンバー除外（`I3`）、上下迂回経路選択と同距離タイブレーク（`I4`）、迂回経路に沿ったヒット判定（`I5`）、ならびに `apply_auto_align_layout` によるスキップ層垂直回避およびべき等性（`I6, I7`）が検証される。
- `A2`: 既存の [ADR 0065](0065-node-editor-auto-layout-vertical-gap.md)、[ADR 0101](0101-node-editor-share-node-group-edge-code.md)（`crates/voxid-gui/tests/adr0101_share_node_group_edge_code.rs`）、[ADR 0120](0120-auto-align-group-endpoints-and-no-overlap.md)、および `hit_test_edge_detects_click_near_cubic_bezier` を含む `cargo test -p voxid-gui` がすべてパスする。
- `A3`: GUI 上で `System Audio -> Splitter 1` の間に `Group 1` を配置したグラフで `Auto Align` を実行したとき、エッジが `Group 1` を貫通しない縦位置へ整列し、さらに手動配置で障害物を挟んだ場合もエッジが上下の余白を滑らかに迂回して左クリック選択および右クリックコンテキストメニュー表示が機能することを目視で確認できる。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、不変条件および受けいれ条件の番号を接頭辞に含める。

- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) のテストモジュールに次の単体テストを追加する。
  - `adr0127_i1_i2_edge_routed_segments_keeps_single_bezier_without_obstacles`: 障害物が空または非交差位置にあるとき、`edge_routed_segments` が `edge_bezier_geometry_with_width` と同一の単一 `BezierQuad` を返すことを検証する（`I1, I2, A1`）。
  - `adr0127_i3_edge_routed_segments_excludes_endpoints_and_group_members`: `from`、`to`、および端点グループ所属ノード ID が `excluded_ids` により除外され、不要な迂回が起きないことを検証する（`I3, A1`）。
  - `adr0127_i4_edge_routed_segments_avoids_intermediate_obstacle_and_breaks_ties`: 中間障害物がある場合に上側または下側の短い経路を選び、同距離時は `above_y >= 4.0` で上側、`above_y < 4.0` で下側を選ぶこと、および全区間のサンプル点が障害物矩形と交差しないことを検証する（`I1, I4, A1`）。
  - `adr0127_i5_hit_test_edge_with_obstacles_matches_detour_curve`: 迂回経路の中点近傍で `hit_test_edge_with_obstacles` がヒットし、回避された障害物中央ではミスすることを検証する（`I5, A1`）。
  - `adr0127_i6_i7_auto_align_avoids_skip_layer_piercing_and_is_idempotent`: `System Audio (col 0) -> Group 1 (col 1) -> Splitter 1 (col 2)` と `System Audio -> Splitter 1` を持つグラフへ `apply_auto_align_layout` を適用し、スキップ層エッジの水平帯が `Group 1` と交差しないこと、全座標が `NODE_GRID_SNAP_PX` の倍数かつ列内ギャップ `AUTO_ALIGN_MIN_VERTICAL_GAP_PX` 以上であること、および再適用が `false` を返すことを検証する（`I6, I7, A1`）。
- `cargo test -p voxid-gui` を実行し、新規テストと既存テスト（`adr0065_*`、`adr0101_share_node_group_edge_code`、`adr0120_*` を含む）がすべてパスすることを確かめる（`A2`）。
- GUI 手動確認（`A3`）では、`Auto Align` 実行時のスキップ層レーン確保と、手動で障害物を挟んだ状態での回避描画、クリック選択、および右クリックメニュー動作を確認する。

## トレードオフ

- **自動整列の垂直最適化とベジェ迂回の役割分担**: 自動整列 `apply_auto_align_layout` 側で重心並べ替えとスキップ層エッジの垂直回避を先に行うことで、通常のトポロジではエッジ自体が障害物を避けた直線的なレーンに配置され、グラフ全体の可読性が高まる。その反面、垂直位置が単純な `(current_y, id)` 順から変化しうるが、密集トポロジや手動配置で残る交差は `edge_routed_segments` が確実に迂回するため、両者の組み合わせで可読性と確実性を両立する。
- **局所的な上下迂回と直交自動配線の比較**: 本設計では A* グリッド探索やマンハッタン直交配線ではなく、統合障害物スパンの上下余白を通る 2〜3 区間の水平接線 3 次ベジェを採用した。直交配線に比べると複数障害物が階段状に重なる場合の最適最短性は劣る一方、既存のベジェ曲線ベースの視覚スタイルと統一でき、計算量が小さくズームやドラッグ中の毎フレーム描画でも遅延が生じない。
- **後方互換ラッパーの維持**: `hit_test_edge_with_widths` の引数を直接増やすと [crates/voxid-gui/tests/adr0101_share_node_group_edge_code.rs](../../crates/voxid-gui/tests/adr0101_share_node_group_edge_code.rs) の既存テストが破損するため、障害物対応版 `hit_test_edge_with_obstacles` を別関数として追加し、既存関数は空障害物スライスを渡すラッパーとした。今後すべての呼び出し元を統合する場合は後続の ADR で整理できる。

## 参考文献

- [ADR 0065: ノードエディタ自動整列における縦方向 1 グリッド以上の間隔確保](0065-node-editor-auto-layout-vertical-gap.md)
- [ADR 0101: ノードエディタの素のノード、グループ、およびエッジの共通化](0101-node-editor-share-node-group-edge-code.md)
- [ADR 0120: 自動整列におけるグループエンドポイント統合と非重複配置](0120-auto-align-group-endpoints-and-no-overlap.md)
