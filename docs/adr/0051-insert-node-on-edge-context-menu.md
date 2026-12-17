# ADR 0051: エッジ右クリックコンテキストメニューからのノード挿入

Status: accepted-pending

## 文脈

voxid のノードエディタでは、入力ノードから出力ノードまでの音声処理経路を有向エッジで結線する。利用者は既存の配線（例: `Mic -> Output`）の途中にイコライザやコンプレッサ、音声変換ノードなどを後から挟み込みたい場面が多い。

しかし現状では、エッジを右クリックしたときに開くコンテキストメニューに「Delete Edge」しか存在しない。そのため利用者は、対象のエッジを削除し、ツールバーからノードを追加してキャンバス上で位置を調整し、さらに 2 本のエッジを手動で張り直す必要があり、手順が煩雑である。

そのため本 ADR では、エッジの右クリックコンテキストメニューから中間ノード種別を選択し、対象エッジの削除、中点座標への新ノード配置、および前後 2 本のエッジの張り替えを 1 ステップのアトミックな操作として実行する設計を定める。

## 調査した事項

`.worktrees/adr-proposals` のコードベースを調査し、以下の事実を確認した。

- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1061-L1097) の `edge_context_menu` 描画処理は、`self.edge_context_menu` が `Some((ctx_from, ctx_to, mx, my))` のときに幅 `140.0` px のメニュー（`id("edge-context-menu")`）を表示し、子要素として `pill_button("ctx-edge-delete", "Delete Edge", true)`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1083-L1094)）のみを持つ。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L700-L720) のキャンバス右クリックハンドラは、`hit_test_edge` でヒットしたエッジを選択状態に設定し、`this.edge_context_menu = Some((edge.from, edge.to, lx.max(4.0), ly.max(4.0)))` を代入する。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L212-L272) の `add_intermediate_node(&mut self, kind: GraphNodeKind)` は、`next_node_seq` から `node-{slug}-{seq}` の ID と既定パラメータ・ラベルを生成し、固定オフセット座標 `(260.0 + offset, 120.0 + offset)` に `GraphNodeConfig` を組み立てて `bridge.add_graph_node(node)` を呼ぶ。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L104-L138) の `snap_node_position` は、`NODE_GRID_SNAP_PX`（`16.0` px、[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L31)）単位のグリッドスナップと既存ノードへの整列スナップを返す。
- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L70-L85) の `GraphNodeKind::ports` において、`GainPan`、`Delay`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`VoiceConversion` の 8 種別はいずれも入力ポート `&["in"]` と出力ポート `&["out"]` を持つ。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1821-L1825) の `GuiEngineBridge::set_graph(&mut self, graph: AudioGraphConfig)` は、`apply_structural_config`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2213-L2240)）を通じて `next.validate()`、正規化・保存、およびエンジン再コンパイルを原子的に実行する。
- [ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)（`Status: proposed`）は `VoxidApp` への上限 `64` のグラフ Undo/Redo スタックを定義しているが、`crates/voxid-gui/src/` にはまだ未実装である。

## 実装すること

### 1. エッジコンテキストメニューへの「Insert Node」セクション追加

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1061-L1097) の `edge-context-menu` 内に、既存の `ctx-edge-delete` ボタンに加えて「Insert Node」セクションを追加する。メニューの幅は項目名が収まるよう拡張し、メニュー項目数がキャンバス高さに収まらない場合も操作できるよう必要に応じたスクロールまたはコンパクトな余白を持たせる。

選択可能な中間ノード種別は、単一入力・単一出力（`in` / `out`）を持つ次の 8 種別に限定する。

- `GainPan`
- `Delay`
- `NoiseGate`
- `NoiseSuppressor`
- `Equalizer`
- `Compressor`
- `Limiter`
- `VoiceConversion`

各ボタンの要素 ID は `ctx-edge-insert-{slug}`（例: `ctx-edge-insert-equalizer`）とし、クリック時に挿入処理を実行して `edge_context_menu` を `None` に閉じる。

### 2. 中点座標算出と 2 本エッジのアトミックな張り替え

挿入処理（`insert_node_on_edge`）では、始点ノード（`from.node_id`）と終点ノード（`to.node_id`）の現在座標から中点 `((from_pos.x + to_pos.x) * 0.5, (from_pos.y + to_pos.y) * 0.5)` を求め、`snap_node_position` によりグリッドスナップを適用した座標を新ノードの位置とする。新ノードの ID・ラベル・既定パラメータは `add_intermediate_node` と共通のヘルパーから生成し、ロジックの重複を避ける。

グラフの更新は単一の `AudioGraphConfig` クローン上で次の手順を一括適用し、`bridge.set_graph(next_graph)` を 1 回だけ呼び出して原子的に反映する。

1. 対象エッジ `from -> to` を `edges` から検索して削除し、元の `enabled` 値を取得する（対象エッジが存在しない場合はエラーとし、グラフを変更しない）。
2. 生成した新ノード `new_node` を `nodes` へ追加する。
3. `from -> GraphPortRef { node_id: new_node.id, port: "in" }` および `GraphPortRef { node_id: new_node.id, port: "out" } -> to` の 2 本のエッジを `enabled` を継承して `edges` へ追加する。

`bridge.set_graph(next_graph)` がバリデーション失敗またはエンジン再コンパイル失敗で `Err` を返した場合、元のグラフをそのまま保持し、`self.last_error` にエラーメッセージを設定する。成功時は `self.state.graph_selection` を `Some(GraphSelectionTarget::GraphNode(new_node.id))` に更新する。

### 3. Undo/Redo 履歴（[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)）への 1 ステップ記録

エッジ上へのノード挿入は 1 ステップのグラフ編集として扱う。`bridge.set_graph(next_graph)` が成功したときに限り、編集前の `AudioGraphConfig` スナップショットを 1 件だけ Undo スタック（[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)）へ積み、Redo スタックを空にする。

なお、[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) の Undo/Redo スタックが実装されていない段階では、Undo スタック連携のフックポイント（編集成功時に編集前スナップショットを積む経路）を用意し、[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) 実装と整合させる。バリデーション失敗時は Undo スタックへ積まない。

## 実装しないこと

- 複数入力または複数出力ポートを持つノード種別（`Splitter`、`Mixer`）のエッジ挿入メニューへの追加（ポート選択 UI が別途必要となるため）。
- エッジ挿入時に既存ノード群を自動で押し広げて再レイアウトする処理（必要に応じて利用者がドラッグまたは `Auto Align` で調整する）。
- エッジ上へのノードドラッグ＆ドロップによる自動割り込み挿入。

## 型とデータ構造

既存の型定義への変更は不要であり、[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) に純粋なグラフ変換関数と `VoxidApp` メソッドを追加する。

```rust
/// 挿入対象エッジ上の新ノード仕様を受け取り、挿入後の AudioGraphConfig を構築する純粋関数。
pub fn build_graph_with_inserted_node(
    graph: &AudioGraphConfig,
    from: &GraphPortRef,
    to: &GraphPortRef,
    new_node: GraphNodeConfig,
) -> Result<AudioGraphConfig, String>;

/// VoxidApp のメソッド
pub(crate) fn insert_node_on_edge(
    &mut self,
    from: &GraphPortRef,
    to: &GraphPortRef,
    kind: GraphNodeKind,
);
```

## 不変条件

- `I1`: エッジ `from -> to` に対するノード挿入が成功すると、元のエッジ `from -> to` は存在せず、グリッドスナップされた中点座標に新規ノード `new_node` が追加され、`from -> new_node.in` および `new_node.out -> to` の 2 本のエッジ（元の `enabled` を継承）が存在し、バリデーションまたは対象エッジ不在により失敗した場合は元のグラフが変更されずに保持される。
- `I2`: エッジ上へのノード挿入は 1 ステップのグラフ編集として扱われ、成功時は挿入前の `AudioGraphConfig` が Undo 履歴（[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)）へ 1 件のみ積まれて 1 回の Undo で挿入前の状態へ戻り、失敗時は Undo 履歴が変化しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 始点 `(100.0, 100.0)`・終点 `(300.0, 200.0)` を結ぶ有効エッジへ `Equalizer` を挿入 | 元エッジが消え、スナップ済み中点 `(208.0, 144.0)`（既存ノード整列なしの場合）に `Equalizer` が配置され、`from -> new.in` と `new.out -> to` が接続される | `I1` |
| `enabled: false` のエッジへ `GainPan` を挿入 | 新規 2 本のエッジ `from -> new.in` と `new.out -> to` の `enabled` がともに `false` になる | `I1` |
| グラフに存在しないエッジ `from -> to` を指定して挿入を実行 | エラーを返し、新規ノード追加も既存エッジ変更も行われず、Undo 履歴も増えない | `I1, I2` |
| 挿入成功後に Undo を 1 回実行 | 新規ノードと 2 本のエッジが取り除かれ、元のエッジ `from -> to` 1 本の状態へ戻る | `I2` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで、`build_graph_with_inserted_node` によるエッジ置換・中点スナップ座標配置・`enabled` 継承・存在しないエッジ指定時の非変更が検証される。
- `A2`: ノードエディタでエッジを右クリックすると「Insert Node」セクションに 8 種別（`GainPan`、`Delay`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`VoiceConversion`）と「Delete Edge」が表示され、選択により 1 ステップでノード挿入と 2 本の配線が完了する。
- `A3`: 挿入操作の前後で `ADR 0045` の Undo/Redo 履歴が 1 ステップとして機能し（または履歴連携経路がテストされ）、`cargo test -p voxid-gui` がパスする。

## テスト設計

- `adr0051_i1_insert_node_replaces_edge_with_snapped_midpoint`: 始点 `(100.0, 100.0)` と終点 `(300.0, 200.0)` を結ぶエッジへ `Equalizer` を挿入し、元エッジが消えて `from -> new.in`・`new.out -> to` が作られ、座標が `(208.0, 144.0)` にスナップされることを検証する。
- `adr0051_i1_insert_node_preserves_disabled_edge_state`: `enabled: false` のエッジへ `GainPan` を挿入し、生成される 2 本のエッジが `enabled: false` を継承することを検証する。
- `adr0051_i1_i2_insert_on_missing_edge_preserves_graph_and_history`: 存在しないエッジに対する挿入がエラーを返し、グラフと Undo 履歴の双方が変化しないことを検証する。
- `adr0051_i2_insert_node_records_single_undo_step`: 挿入成功時に Undo 履歴へ挿入前スナップショットが 1 件積まれ、1 回の Undo で元の単一エッジ状態へ戻ることを検証する。

## トレードオフ

`bridge.add_graph_node`・`remove_graph_edge`・`add_graph_edge` を順に 3 回呼ぶ方式は実装が単純だが、各呼び出しで `VoxidConfig` の検証・保存・エンジン再コンパイルが 3 回走り、Undo 履歴も 3 ステップに分断される。また途中で失敗した際にグラフが不整合な中間状態のまま残る。

本 ADR では `AudioGraphConfig` をメモリ上で一括構築してから `bridge.set_graph` を 1 回だけ呼ぶ方式を採用した。この方式は再コンパイルを 1 回に抑え、失敗時の完全なロールバックと Undo 履歴の 1 ステップ化を保証する。

## 参考文献

- [ADR 0045: ノードエディタの Undo/Redo・自動整列・インラインパラメータ編集と UI 拡張](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)
