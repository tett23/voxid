# ADR 0030: ノードエディタのパン・ズーム・スナップおよびコンテキスト操作

Status: superseded-pending [{"part":"実装すること / 1. (ドラッグでの移動量とカーソル中心の拡大の式の graph_zoom)、不変条件 I3 の (cursor - origin) / zoom - pan","by":["docs/adr/0239-scale-node-positions-with-text-size.md"],"kind":"replace"}]

## 文脈

[ADR 0011](0011-node-editor-audio-graph.md) により、Voxid の GPUI ノードエディタは入力・処理・出力ノードとポート間の有向エッジをキャンバス上に配置し、音声グラフを編集できるようになった。

しかし、初期実装のままでは大規模なグラフ編集時にキャンバス全体を移動・拡大縮小する操作、ノードを整列配置するスナップ補助、およびキャンバス上のエッジやノードを直接操作する手段が不足しており、操作効率に課題があった。

利用者がグラフの全体像と細部を素早く行き来し、整ったレイアウトを保ちながらノードやエッジの有効化・バイパス・削除を直感的に行えるようにするため、キャンバスのパン・ズーム、ノードのグリッド・整列スナップ、およびエッジ・ノードのコンテキスト操作を定義する（本 ADR は既に実装済みの拡張を事後的に記録するものである）。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp`（191〜199 行目）は、`graph_pan: (f32, f32)`、`graph_zoom: f32`、`graph_canvas_origin: Rc<Cell<(f32, f32)>>`、`dragging_node_raw: Option<NodePosition>`、`panning_canvas: Option<(f32, f32)>`、`active_snap_guides: (Option<f32>, Option<f32>)`、`node_context_menu: Option<(String, f32, f32)>`、および `edge_context_menu: Option<(GraphPortRef, GraphPortRef, f32, f32)>` を保持している。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `node-editor-canvas`（643〜769 行目）は、`MouseButton::Left`（ノード外かつエッジ非ヒット時）および `MouseButton::Middle` によるキャンバスドラッグパンと、`on_scroll` によるカーソル位置中心のズーム（`0.5..=2.0`）を処理している。
- 同ファイルの `snap_node_position`（103〜141 行目）は、`NODE_GRID_SNAP_PX = 16.0` と `NODE_ALIGN_THRESHOLD_PX = 10.0` を用いて他ノードとの X/Y 整列を優先し、該当しない軸を 16px グリッドに丸めた座標とガイド線座標を返す。
- 同ファイルの `hit_test_edge`（67〜99 行目）は、`edge_bezier_geometry`（36〜46 行目）と `eval_cubic_bezier`（48〜63 行目）を `0..=24` 分割で評価し、`EDGE_HIT_THRESHOLD_PX = 10.0` 以内の最近傍エッジと中点（`t = 0.5`）を返す。
- 同ファイルのキャンバスおよび下部ストリップ（933〜1177 行目）は、選択エッジ中点の `selected-edge-delete-btn`（`Delete`）、エッジ右クリックの `edge-context-menu`（`Delete Edge`）、下部 `Edges:` ストリップの `edge-del-{idx}`（`×` アイコン）、およびノード右クリックの `node-context-menu`（`Enable/Disable Node`、`Bypass/Unbypass Node`、`Delete Node`）を描画している。

## 実装すること

本 ADR では、ノードエディタの操作性を高める以下 3 領域の振る舞いを定める。

### 1. キャンバスのドラッグパンとカーソル中心ズーム

キャンバスの空白領域を `MouseButton::Left`（ノードおよびエッジにヒットしない場合）または `MouseButton::Middle` でドラッグすると、`panning_canvas` を起点として `graph_pan` をスクリーン差分 `/ graph_zoom` だけ更新し、キャンバス全体を移動する。

`on_scroll` によるスクロールホイール入力では、ズーム倍率 `graph_zoom` を `0.5..=2.0` の範囲にクランプしたうえで、スクロール前後のカーソル下ワールド座標 `(cursor - origin) / zoom - pan` が一致するように `graph_pan` を同時補正する。サブツールバーの `-` / `%` / `+` ボタンでも同じ `0.5..=2.0` 範囲の段階変更とリセットを行える。

### 2. ノードの 16px グリッドスナップと 10px 整列スナップ

ノードのドラッグ移動中およびドロップ配置時（[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) の経路を含む）には `snap_node_position` を適用し、移動中ノード自身を除く他ノードの X 座標・Y 座標との距離が `NODE_ALIGN_THRESHOLD_PX`（`10.0` px）以内であれば最も近いノードの座標へ整列スナップし、その軸のガイド座標を `Some` として返す。

整列対象が `10.0` px 以内に存在しない軸は `NODE_GRID_SNAP_PX`（`16.0` px）単位のグリッドへ丸め、ガイド座標は `None` とする。ノードのドラッグ中に `active_snap_guides` が `Some` の軸については、キャンバス描画時に `ACCENT_AMBER` 色の 1px ガイド線を表示し、`MouseButton::Left` の解放時にガイドを消去する。

### 3. エッジの直接ヒット判定とノード・エッジのコンテキスト操作

キャンバス上の左クリック・右クリック時に `hit_test_edge` を呼び出し、3 次ベジェ曲線（`edge_bezier_geometry` を 25 点 `step in 0..=24` で離散評価）から `EDGE_HIT_THRESHOLD_PX`（`10.0` px）以内にある最近傍エッジを検出する。

左クリックでエッジが選択された場合は、ベジェ中点（`t = 0.5`）にフローティングの削除ボタン `selected-edge-delete-btn`（`Delete`）を表示する。右クリックでエッジにヒットした場合は `edge-context-menu`（`Delete Edge`）を開き、下部 `Edges:` ストリップには各エッジのチップと並行して `edge-del-{idx}` の `×` 削除ボタンを提供する。

ノードカードを右クリックした場合はイベント伝播を停止して対象ノードを選択し、カーソル位置に `node-context-menu` を開いて `Enable Node` / `Disable Node`、`Bypass Node` / `Unbypass Node`、および `Delete Node` の 3 操作を実行できるようにする。

## 実装しないこと

- 複数ノードの矩形選択（ラバーバンド選択）および一括移動・一括スナップ。
- ユーザー設定ファイルへの一時的なパン・ズーム位置（`graph_pan`・`graph_zoom`）の永続化。
- エッジの中間経由点（ウェイポイント）の手動編集やベジェ曲率の個別カスタマイズ。

## 型とデータ構造

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) における主要な定数、純粋関数シグネチャ、およびアプリ状態は次のとおりである。

```rust
const NODE_GRID_SNAP_PX: f32 = 16.0;
const NODE_ALIGN_THRESHOLD_PX: f32 = 10.0;
const EDGE_HIT_THRESHOLD_PX: f32 = 10.0;

pub fn hit_test_edge(
    cursor: (f32, f32),
    edges: &[GraphEdgeConfig],
    node_positions: &BTreeMap<String, (f32, f32, usize, usize)>,
    zoom: f32,
) -> Option<(GraphEdgeConfig, (f32, f32))>;

pub fn snap_node_position(
    raw: NodePosition,
    moving_node_id: Option<&str>,
    nodes: &[GraphNodeConfig],
) -> (NodePosition, Option<f32>, Option<f32>);
```

`VoxidApp` 側では `graph_pan: (f32, f32)`、`graph_zoom: f32`、`panning_canvas: Option<(f32, f32)>`、`active_snap_guides: (Option<f32>, Option<f32>)`、`node_context_menu: Option<(String, f32, f32)>`、および `edge_context_menu: Option<(GraphPortRef, GraphPortRef, f32, f32)>` を保持する。

## 不変条件

- `I1`: `snap_node_position(raw, moving_node_id, nodes)` は、他ノードの X または Y 座標との差の絶対値が `10.0` 以下であれば最も近いノードの座標にスナップして対応するガイド座標を `Some` で返し、`10.0` を超える軸は `16.0` の整数倍へ丸めてガイド座標を `None` とする。
- `I2`: `hit_test_edge(cursor, edges, node_positions, zoom)` は、25 点サンプリングされた 3 次ベジェ曲線上の点との距離が `10.0` px 以内にあるエッジが存在すれば距離最小のエッジと中点 `eval_cubic_bezier(..., 0.5)` を `Some` で返し、すべてのエッジについて距離が `10.0` px を超えるか端点ノード位置が欠損していれば `None` を返す。
- `I3`: スクロールズーム更新後の `graph_zoom` は常に `[0.5, 2.0]` に収まり、ズーム変更が適用されたときは変更前後の `(cursor - origin) / zoom - pan` がカーソル位置で一致する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `nodes` が空、または全他ノードと `> 10.0` px 離れた `raw = (53.0, 74.0)` | `(48.0, 80.0)` に丸め、ガイドは `(None, None)` を返す | `I1` |
| `moving_node_id = Some("b")` かつ他ノード `"a"` が `(105.0, 203.0)` で `raw = (112.0, 196.0)`（差 `<= 10.0`） | `(105.0, 203.0)` にスナップし、ガイド `(Some(105.0), Some(203.0))` を返す | `I1` |
| `edges` が空、またはベジェ曲線から `60.0` px 離れた `cursor` | `None` を返す | `I2` |
| ベジェ中点から `3.0` px 離れた `cursor`（`<= 10.0` px） | 該当エッジと中点座標を `Some` で返す | `I2` |
| `graph_zoom = 0.5` で縮小スクロール、または `2.0` で拡大スクロール | `graph_zoom` は `[0.5, 2.0]` を超えず不変のまま保たれる | `I3` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで `snap_node_position` の 10px 整列スナップ・16px グリッドスナップ・ガイド座標、および `hit_test_edge` のヒット・ミス判定が検証される。
- `A2`: `node-editor-canvas` 上で左/中ドラッグによるパン、カーソル中心のスクロールズーム（`0.5..=2.0`）、ドラッグ中の `ACCENT_AMBER` ガイド線描画、エッジ選択時の中点 `selected-edge-delete-btn`、エッジ右クリックの `edge-context-menu`、下部 `Edges:` ストリップの `edge-del-{idx}`、およびノード右クリックの `node-context-menu`（`Enable/Disable`、`Bypass/Unbypass`、`Delete Node`）が機能する。
- `A3`: `cargo test -p voxid-gui` がパスする。

## テスト設計

- `snap_node_position_aligns_to_existing_nodes_and_grid`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1548-L1566)）により、既存ノード近傍での整列スナップ・ガイド返却と遠方での 16px グリッドスナップを検証する（`I1`, `A1`）。
- `hit_test_edge_detects_click_near_cubic_bezier`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1569-L1599)）により、3 次ベジェ中点近傍でのヒットと 60px 離れた位置でのミスを検証する（`I2`, `A1`）。
- `I3` のスクロールズーム境界と `A2` の GPUI インタラクション（パン、ズーム、ガイド線、フローティング削除ボタン、`Edges:` ストリップ削除、ノード/エッジのコンテキストメニュー）は `cargo test -p voxid-gui` および GUI 手動操作で確認する（`I3`, `A2`, `A3`）。

## トレードオフ

ノードの位置スナップでは、16px グリッドへの丸めよりも他ノードとの X/Y 整列（10px しきい値）を優先しているため、グリッドからわずかにずれた既存ノードに対しても縦横のラインを揃えられる一方、ノードが密集した領域では意図せず別ノードの軸へ吸い寄せられる場合がある。

エッジのヒット判定では、GPUI のパス描画と同一の `edge_bezier_geometry` 式を 25 点の折れ線サンプリングで近似評価するため、幾何誤差を小さく保ちつつ追加の空間インデックスや外部幾何クレートなしで高速に判定できる。

## 参考文献

- [ADR 0011: ノードエディタと音声処理グラフの汎用化](0011-node-editor-audio-graph.md)
- [ADR 0019: オーディオアセットブラウザと入力チャンネルへのドラッグ配置](0019-audio-asset-browser-and-drag-to-input.md)
