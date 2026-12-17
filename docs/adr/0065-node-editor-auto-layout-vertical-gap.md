# ADR 0065: ノードエディタ自動整列における縦方向 1 グリッド以上の間隔確保

Status: proposed

## 文脈

[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) により、Voxid のノードエディタは `Auto Align` ボタンでノードをトポロジカル順の列へ自動整列できるようになった。
しかし、実機で同一列に複数ノードを縦並びへ整列すると、上下に隣接するノードカード同士の隙間が極端に狭くなり、設定によっては前のノードの下端と次のノードの上端が接するほど近接する。

この問題には二つの原因がある。
第一に、[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) によるターゲットサイズ引き上げ（`WCAG_TARGET_MIN_PX = 24.0` px）と長めノード名の行折り返しを自動整列の高さ見積もり関数が反映しておらず、実際の描画高さより小さい値で次の Y 座標を算出している。
第二に、自動整列の開始座標と行間隔が [ADR 0030](0030-node-editor-pan-zoom-snap-and-context-actions.md) のスナップグリッド（`NODE_GRID_SNAP_PX = 16.0` px）に揃っていないため、スナップ適用時に縦方向余白がさらに目減りする。

そこで本 ADR では、ノードカード描画高さの計算を実スタイルへ整合させたうえで、同一列内の隣接ノード間に最低 1 グリッド分以上の縦方向ギャップを確保し、かつスナップ後の座標でもその余白が保たれる自動整列仕様を定める。

## 調査した事項

`.worktrees/adr-proposals` の `crates/voxid-gui/src/`、`crates/voxid/src/`、および `crates/voxid-gui/tests/` を確認し、以下の事実を確かめた。

- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L28-L33) には `NODE_WIDTH = 176.0`、`NODE_HEADER_HEIGHT = 30.0`、`PORT_ROW_HEIGHT = 24.0`、`NODE_GRID_SNAP_PX = 16.0`、および `NODE_ALIGN_THRESHOLD_PX = 10.0` が定義されており、`NODE_HEIGHT` や `GRID_SIZE` という名前の定数は存在しない。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L669-L702) の `bg_and_edges_canvas` は `let step = (32.0 * zoom).max(12.0);`（672 行目）により背景グリッド線を `32.0` px（`2.0 * NODE_GRID_SNAP_PX`）間隔で描画し、[snap_node_position](../../crates/voxid-gui/src/node_editor.rs#L104-L142) は他ノードとの差が `10.0` px を超える軸を `16.0` px 単位へ丸める。
- [compute_auto_align_positions](../../crates/voxid-gui/src/node_editor.rs#L158-L242) は `START_X = 40.0`、`START_Y = 40.0`、`COL_PITCH_X = NODE_WIDTH + 64.0`（`240.0` px）、`ROW_GAP_Y = 28.0` を用いて各ノードの Y 座標を `estimated_node_card_height(node) + ROW_GAP_Y` ずつ加算している。
- [estimated_node_card_height](../../crates/voxid-gui/src/node_editor.rs#L144-L153) は `NODE_HEADER_HEIGHT (30.0) + badge_h (18.0 または 0.0) + port_rows * PORT_ROW_HEIGHT (24.0) + 12.0` を返すため、1 ポートかつパラメータバッジなしで `66.0` px、1 ポートかつバッジありで `84.0` px、3 ポート（`Splitter` または `Mixer`）かつバッジなしで `114.0` px と算出する。
- 一方、実際のノードカード描画（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L971-L1177)）では、外枠に `.border_1()`（上下計 `2.0` px）、ヘッダーに `.py_1()`（上下計 `8.0` px）と `.border_b_1()`（`1.0` px）および [small_toggle](../../crates/voxid-gui/src/app.rs#L8665-L8689)（`WCAG_TARGET_MIN_PX = 24.0` px 以上）が入り、さらにバッジは `.pb_1().text_xs()`、`ports_row` は `.p_1()`（上下計 `8.0` px）とポート間の `.gap_1()`（`4.0 * (port_rows - 1)` px）を含む。
- 加えて、カードヘッダーのタイトル領域（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1115-L1124)）には単一行制約がなく、`NODE_WIDTH = 176.0` px から左右パディングとトグル 2 個を除いた狭い幅で `Voice Conversion` や `Noise Suppressor`（[GraphNodeKind::display_name](../../crates/voxid/src/graph.rs#L51-L66)）などの名称が 2 行以上へ折り返すため、ヘッダー実高が `30.0` px を大きく上回る。
- この結果、たとえば 3 ポートの `Splitter` や 2 行折り返しタイトルを持つバッジ付きノードでは実描画高さが `estimated_node_card_height` を `20` px 前後以上超過し、`ROW_GAP_Y = 28.0` px を加えても上下カード間の隙間が数 px に縮むか接触する。
- さらに、`START_X = 40.0`、`START_Y = 40.0`、および `y += estimated_node_card_height(node) + 28.0` が `NODE_GRID_SNAP_PX`（`16.0` px）の倍数でないため、配置後に `snap_node_position` で `16.0` px グリッドへ丸めると上下ノードの合計で最大 `16.0` px（各ノード最大 `8.0` px）だけ間隔がさらに狭まり得る。
- [crates/voxid-gui/tests/adr0045_node_editor_ux.rs](../../crates/voxid-gui/tests/adr0045_node_editor_ux.rs#L226-L264) の `adr0045_i2_auto_align_layers_and_avoids_overlap` は同一列内ノードの Y 座標差が `80.0` px 以上であることしか検査しておらず、カード実高を差し引いた空きギャップやスナップ後の余白を検証していない。

## 実装すること

### 1. グリッド基準値と自動整列開始座標の統一

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の背景グリッド描画で使われている `32.0` px を定数 `CANVAS_GRID_STEP_PX: f32 = 32.0`（`= 2.0 * NODE_GRID_SNAP_PX`）として切り出し、スナップグリッド `NODE_GRID_SNAP_PX = 16.0` と視覚グリッド `CANVAS_GRID_STEP_PX = 32.0` の関係をコード上で明示する。

自動整列の開始座標を `AUTO_ALIGN_START_X: f32 = 32.0` および `AUTO_ALIGN_START_Y: f32 = 32.0` へ変更する。
水平方向の列ピッチは [ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) で定めた `NODE_WIDTH + 64.0`（`240.0` px `= 15.0 * NODE_GRID_SNAP_PX`）を `AUTO_ALIGN_COL_PITCH_X` として維持するため、全列の X 座標は従来どおりのレイヤ間隔を保ちつつ常に `NODE_GRID_SNAP_PX` の整数倍となる。

### 2. ノードカード実描画高さの固定上界化と単一行化

カードヘッダーのタイトル領域（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1115-L1124)）およびパラメータバッジ領域（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1164-L1172)）の折り返しによる高さ膨張を防ぐため、タイトルとバッジには単一行表示（折り返し抑止とはみ出し切り詰め）を適用する。

そのうえで、自動整列の高さ計算関数 `node_card_height(node: &GraphNodeConfig) -> f32` を定義し、GPUI 描画構成と一致する保守的な上界を返すようにする。
`node_card_height(node)` は、外枠ボーダー `NODE_CARD_BORDER_Y`（`2.0` px）、単一行ヘッダー上界 `NODE_CARD_HEADER_HEIGHT`（`38.0` px）、パラメータバッジ有無に応じた `NODE_PARAM_BADGE_HEIGHT`（`dsp_node_param_summary(node).is_some()` のとき `20.0` px、それ以外は `0.0` px）、ポート領域高さ（`NODE_PORTS_PADDING_Y = 8.0` px に `port_rows * WCAG_TARGET_MIN_PX` と `(port_rows - 1) * PORT_ROW_GAP_Y` を加えた値、ただし `port_rows = in_ports.len().max(out_ports.len()).max(1)` かつ `PORT_ROW_GAP_Y = 4.0` px）、およびサブピクセル描画差吸収用の安全余白 `NODE_CARD_HEIGHT_MARGIN`（`4.0` px）の和とする。

既存のベジェ曲線接続点オフセットに使われている `NODE_HEADER_HEIGHT = 30.0` はエッジ描画互換のため維持し、カード外形のレイアウト計算とは混用しない。

### 3. 縦方向 1 グリッド分以上のギャップ確保とグリッド切り上げ配置

同一列内に縦並びとなる連続 2 ノード（上側ノードを `u`、下側ノードを `v` とする）間の空き（`v` の上端 Y 座標 `y_v` から `u` の下端 `y_u + node_card_height(u)` を引いた値）の最小値を `AUTO_ALIGN_MIN_VERTICAL_GAP_PX: f32 = CANVAS_GRID_STEP_PX`（`32.0` px）と定める。
`32.0` px は背景の視覚グリッド 1 マス分に等しく、スナップグリッド `NODE_GRID_SNAP_PX`（`16.0` px）に対しても 2 マス分に当たるため、どちらのグリッド尺度を基準にしても最低 1 グリッド分以上の余白を満たす。

`compute_auto_align_positions` では、上側ノード `u` の配置座標 `y_u` から次のノード `v` の候補座標 `y_raw = y_u + node_card_height(u) + AUTO_ALIGN_MIN_VERTICAL_GAP_PX` を算出し、補助関数 `ceil_to_grid(y_raw, NODE_GRID_SNAP_PX)` により `NODE_GRID_SNAP_PX`（`16.0` px）の整数倍へ切り上げて `y_v` を決定する。

この切り上げにより、出力される全ノードの座標 `(x, y)` は常に `NODE_GRID_SNAP_PX`（`16.0` px）の整数倍になる。
したがって、配置後のノードへ [ADR 0030](0030-node-editor-pan-zoom-snap-and-context-actions.md) の `snap_node_position` を適用しても座標の丸め誤差は `0.0` px となり、スナップ後も 1 グリッド分以上の縦方向余白が維持される。
また、異なる行のノード同士は Y 座標が少なくとも `node_card_height(u) + 32.0 >= 108.0` px 離れるため、`NODE_ALIGN_THRESHOLD_PX`（`10.0` px）による別行への誤整列も起きない。

## 実装しないこと

- ノードごとの接続トポロジに応じたエッジ交差最小化（杉山法のバリアセンタ並べ替え等）や列内 Y 座標の中央揃え。
- ユーザー設定による自動整列のグリッドサイズまたはギャップ倍率のカスタマイズ UI。
- `snap_node_position` のスナップ単位（`NODE_GRID_SNAP_PX = 16.0` px）や整列しきい値（`NODE_ALIGN_THRESHOLD_PX = 10.0` px）自体の変更。

## 型とデータ構造

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) における関連定数および純粋関数の構成を次のとおり定める。

```rust
const NODE_GRID_SNAP_PX: f32 = 16.0;
const CANVAS_GRID_STEP_PX: f32 = 32.0;

const AUTO_ALIGN_START_X: f32 = 32.0;
const AUTO_ALIGN_START_Y: f32 = 32.0;
const AUTO_ALIGN_COL_PITCH_X: f32 = NODE_WIDTH + 64.0;
const AUTO_ALIGN_MIN_VERTICAL_GAP_PX: f32 = CANVAS_GRID_STEP_PX;

const NODE_CARD_BORDER_Y: f32 = 2.0;
const NODE_CARD_HEADER_HEIGHT: f32 = 38.0;
const NODE_PARAM_BADGE_HEIGHT: f32 = 20.0;
const NODE_PORTS_PADDING_Y: f32 = 8.0;
const PORT_ROW_GAP_Y: f32 = 4.0;
const NODE_CARD_HEIGHT_MARGIN: f32 = 4.0;

pub fn node_card_height(node: &GraphNodeConfig) -> f32;

fn ceil_to_grid(value: f32, grid: f32) -> f32 {
    (value / grid).ceil() * grid
}
```

`compute_auto_align_positions(graph: &AudioGraphConfig) -> BTreeMap<String, NodePosition>` のシグネチャと列割り当て規則（[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)）は変更しない。

## 不変条件

- `I1`: `compute_auto_align_positions(graph)` が同一列に配置する任意の連続 2 ノード `(u, v)`（`y_u < y_v`）について、`y_v - (y_u + node_card_height(u)) >= AUTO_ALIGN_MIN_VERTICAL_GAP_PX`（`32.0` px、すなわち `>= NODE_GRID_SNAP_PX`）が常に成り立つ。
- `I2`: `compute_auto_align_positions(graph)` が出力するすべてのノード座標 `(x, y)` は `NODE_GRID_SNAP_PX`（`16.0` px）の整数倍であり、整列後グラフの各ノードへ `snap_node_position(pos, Some(&node.id), &aligned_nodes)` を適用しても座標は変化せず、`I1` の縦方向ギャップがそのまま保たれる。
- `I3`: `compute_auto_align_positions(graph)` が列 `col` に配置するノードの X 座標は `AUTO_ALIGN_START_X + col as f32 * AUTO_ALIGN_COL_PITCH_X`（列間ピッチ `240.0` px）であり、[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) の列順序（`Input` は列 `0`、中間ノードはトポロジカル順 `1..=max_mid_col`、`Output` は `max_mid_col + 1`）を保つ。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空のグラフ（ノード `0` 件） | 空のマップを返し、パニックしない | `I1, I2, I3` |
| 単一ノード（`GainPan` 1 件） | 列 `1` の座標 `(272.0, 32.0)` に配置され、`16.0` px の倍数になる | `I2, I3` |
| 同一列に 1 ポートかつパラメータバッジなしノード（`GainPan` 等）を 2 個縦並び | 上側ノードの下端（`y_0 + 76.0`）から次ノード上端（`y_1`）までのギャップが `32.0` px 以上あり、両座標が `16.0` px の倍数になる | `I1, I2` |
| 同一列にパラメータバッジありノード（`Compressor` 等）と 3 ポートノード（`Splitter` / `Mixer`）を混在配置 | バッジ分（`+20.0` px）と 3 ポート分（`132.0` px 以上）の `node_card_height` を踏まえてもギャップが `32.0` px 以上確保され、`16.0` px 境界に揃う | `I1, I2` |
| 自動整列後の全ノード座標へ `snap_node_position` を再適用 | 全ノードの返却座標が自動整列直後の座標と一致し、ギャップが `32.0` px 未満へ縮小しない | `I2` |
| `Input -> A -> B -> Output` の 4 段直列グラフを自動整列 | 列間の X 座標差がすべて `240.0` px となり、列順序が保たれる | `I3` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` の単体テストで、`node_card_height` のバッジ有無およびポート数別計算、同一列内の縦方向ギャップ（`>= 32.0` px、`>= NODE_GRID_SNAP_PX`）、スナップ再適用後の座標不変性、および水平レイヤ間隔 `240.0` px の維持が検証される。
- `A2`: 既存の [ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) テスト（`adr0045_i2_auto_align_layers_and_avoids_overlap` および `adr0045_i2_auto_align_is_undoable`）を含む `cargo test -p voxid-gui` がパスする。
- `A3`: GUI 上で `Voice Conversion` や `Splitter` 等の高さが異なるノードを同一列に並べて `Auto Align` を実行した際、カード同士が接触せず背景グリッド 1 マス（`32.0` px）以上の空きがあることを目視で確認できる。

## テスト設計

- `adr0065_i1_auto_align_preserves_one_grid_vertical_gap`（`crates/voxid-gui/src/node_editor.rs` の `#[cfg(test)]`）により、バッジなし（`GainPan`）、バッジあり（`Compressor`、`VoiceConversion`）、および多ポート（`Splitter`、`Mixer`）それぞれの `node_card_height` と、それらを同一列に含むグラフにおける `y_next - (y_prev + node_card_height(prev)) >= AUTO_ALIGN_MIN_VERTICAL_GAP_PX` を全隣接ペアで検証する（`I1, A1`）。
- `adr0065_i2_auto_align_coordinates_are_grid_snapped`（同モジュール）により、整列後の全座標 `(x, y)` が `NODE_GRID_SNAP_PX`（`16.0` px）で割り切れることと、`snap_node_position(pos, Some(&node.id), &aligned_nodes).0 == pos` が成り立ち余白が減らないことを検証する（`I2, A1`）。
- `adr0065_i3_auto_align_keeps_horizontal_layer_pitch`（同モジュール）により、トポロジカル列間の X 差が `240.0` px（`NODE_WIDTH + 64.0`）であることを検証する（`I3, A1`）。
- 既存の `adr0045_i2_auto_align_layers_and_avoids_overlap` および `adr0045_i2_auto_align_is_undoable`（[crates/voxid-gui/tests/adr0045_node_editor_ux.rs](../../crates/voxid-gui/tests/adr0045_node_editor_ux.rs#L226-L303)）を `cargo test -p voxid-gui` で実行して回帰がないことを確かめる（`A2`）。
- GUI での手動確認（`A3`）では、`GainPan`、`VoiceConversion`（長い表示名とパラメータバッジあり）、および `Splitter`（3 ポート）を並列接続した状態で `Auto Align` を押し、各カードのタイトルが単一行で収まり上下のカード間に背景グリッド 1 マス（`32.0` px）以上の空きがあることを目視で確認する。

## トレードオフ

縦方向ギャップの下限を `NODE_GRID_SNAP_PX`（`16.0` px）ではなく `CANVAS_GRID_STEP_PX`（`32.0` px）とし、さらに `node_card_height` に安全余白を加えた上で `16.0` px 境界へ切り上げるため、同一列に多数のノードを並べたときの総高さは従来より広がる。
しかし、背景の視覚グリッド 1 マス分以上の視認余白とスナップ時の完全な不変性を同時に保証でき、キャンバスはパンおよびズーム（[ADR 0030](0030-node-editor-pan-zoom-snap-and-context-actions.md)）を備えているため実運用上の支障は小さい。

また、カードヘッダーのタイトルとパラメータバッジを単一行へ制限することで、長いカスタムラベルを付けたノードではカード内の一部文字が省略される。
ただし、カード高さが内容長によって際限なく伸びる状態をなくせるため、純粋関数による非重複で固定余白のレイアウトを確実に保てる。
なお、完全なラベル名はインラインパラメータパネルやコンテキスト操作等で参照できるため実用上の情報欠損は限定的である。

## 参考文献

- [ADR 0030: ノードエディタのパン・ズーム・スナップおよびコンテキスト操作](0030-node-editor-pan-zoom-snap-and-context-actions.md)
- [ADR 0045: ノードエディタの Undo/Redo・自動整列・インラインパラメータ編集と UI 拡張](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
