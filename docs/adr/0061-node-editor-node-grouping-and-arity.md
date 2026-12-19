# ADR 0061: ノードエディタのノードグループ化と arity 検証および一括制御

Status: superseded [{"part":"空グループ禁止・Input所属・境界エッジ推論モデル","by":["docs/adr/0091-node-editor-empty-group-button.md"]},{"part":"グループおよびグループ内ノードのOFF無音化とグループ枠上BYP表示","by":["docs/adr/0104-node-group-off-bypasses-remove-byp-button.md"]},{"part":"グループ ON/OFF/BYP の軽量ライブコマンド化と node_groups 除外の添字解決","by":["docs/adr/0155-fix-graph-node-index-offset-and-group-live-ops.md"],"kind":"supplement"}]

## 文脈

voxid のノードエディタは個別の DSP ノードを接続して音声処理グラフを構築できるが、関連する複数ノードをまとめて扱う仕組みを持たない。
たとえば「Input」「NoiseGate」「NoiseSuppressor」「Compressor」を直列につないだマイク処理チェインでは、配信中に処理系統ごとミュートしたりエフェクト群を一時バイパスしたりしたい場面が多い。
しかし現状のグラフ定義と UI では、ユーザーは各ノードの `ON`/`OFF` と `BYP` を 1 つずつ手動で切り替える必要がある。

そこで本 ADR では、関連ノードを 1 つの論理グループへまとめ、グループの入出力 arity 契約を検証した上で一括 `ON`/`OFF` および `BYP` 制御と Undo/Redo 対応を提供する設計を定める。

## 調査した事項

[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs)、[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)、[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs)、および [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) を調査し、以下の事実を確認した。

- `AudioGraphConfig`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L14-L19)）は `nodes: Vec<GraphNodeConfig>` と `edges: Vec<GraphEdgeConfig>` のみを保持し、グループ配列を持たない。
- `GraphNodeKind::ports()`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L70-L85)）は、`Input` を `0-in / 1-out`、`Output` を `1-in / 0-out`、`Splitter` を `1-in / 3-out`、`Mixer` を `3-in / 1-out`、その他の中間 DSP ノードを `1-in / 1-out` として定義している。
- `AudioGraphConfig::validate_and_sort`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L356-L448)）はノード ID 重複、デバイス参照、ポート方向、自己ループ、および閉路を検証して `GraphValidationError`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L161-L196)）を返し、`VoxidConfig::validate`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1447-L1451)）がそれを `ValidationError::InvalidGraph` へ変換する。
- `CompiledAudioGraph::compile`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L862-L977)）はトポロジカル順に `CompiledNode` を構築し、`process_block`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1198-L1552)）でノードの `enabled == false` 時に `output_buffer` を `[0.0, 0.0]` で埋め、`GainPan`、`Delay`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、および `VoiceConversion` の中間ノードでは `bypass == true` 時に入力をそのまま出力へコピーする（`Input`、`Output`、`Splitter`、および `Mixer` は `node.bypass` を参照しない）。
- `edit::remove_graph_node`（[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L893-L908)）はノード削除時に接続エッジも除去するが、グループ定義が存在しないためグループメンバーの整合処理はない。
- `VoxidApp`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L439)）はエラー通知用の `last_error: Option<String>` を持ち、さらに [ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) に基づく `graph_undo_stack` と `graph_redo_stack`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L507-L509)）を保持する。
- `GraphSelectionTarget`（[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L113-L121)）は `Channel`、`Group`、`GraphNode`、および `GraphEdge` の単一ターゲットのみを選択対象としており、ノードエディタ（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L974-L977)）上の複数ノード選択とグループ枠描画は未実装である。

## 実装すること

### 1. `AudioGraphConfig` への `node_groups` 追加と後方互換性

`AudioGraphConfig` に `#[serde(default)] pub node_groups: Vec<NodeGroupConfig>` を追加し、グループ ID、表示名、所属ノード ID 一覧、有効状態、およびバイパス状態を永続化する。
既存の `config.toml` に `node_groups` キーが存在しない場合も `#[serde(default)]` により空ベクタとしてデシリアライズし、後方互換性を維持する。
さらに、`AudioGraphConfig::normalized()` で `node_groups` を `id` 昇順に整列する。
`edit::remove_graph_node`（[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L907)）でノードを削除した際は各グループの `node_ids` から該当ノード ID を除去し、`node_ids` が空になったグループは `node_groups.retain(|g| !g.node_ids.is_empty())` で自動削除する。

### 2. グループの arity 制約とバリデーション

グループは単一出力（`1-out`）に収まる直列チェインまたは `Input` 起点のサブグラフとして定義し、外部との入出力契約を壊すノード構成を拒否する。
具体的には、`AudioGraphConfig::validate_and_sort` に以下の検証を追加し、違反時は新規の `GraphValidationError` バリアントを返して `VoxidConfig::validate` から `ValidationError::InvalidGraph` として報告する。

1. **グループ ID とメンバー参照の検証**: グループの空 ID や重複 ID、空の `node_ids`（`[]`）、存在しないノード ID への参照、同一グループ内の重複登録、および 1 つのノードが複数グループへ重複所属する構成を拒否する。
2. **ノード単体の arity 制約**: グループに所属できるノードは入力ポート数 `<= 1` かつ出力ポート数 `== 1` の種別（`Input`（`0-in / 1-out`）または中間 `1-in / 1-out` ノード）に限定する。`Output`（`1-in / 0-out`）、`Splitter`（`1-in / 3-out`）、および `Mixer`（`3-in / 1-out`）はグループの arity 契約と合致しないため追加を拒否する。
3. **グループ内サブグラフの境界 arity 制約**: グループ全体の外部入力接続元ポート（`enabled` を問わずグループ外からグループ内へ入る接続）が最大 1 本であり、かつグループ外へ出ていくグループ内出力ポート（ファンアウト可）が高々 1 つ（単一出口ポート）であることを要求する。複数の `Input` ノードの混在や、並列チェインにより外部入力接続元が 2 本以上または外部出力ポートが 2 つ以上になる構成は拒否する。

GUI からグループを作成またはメンバー追加する際も、確定前に同じ arity 検証を実行し、不適合時は変更を適用せず `VoxidApp::last_error` に理由を設定してユーザーへ通知する。

### 3. グループと内部ノードの `ON`/`OFF` および `BYP` 実行動作

`CompiledAudioGraph::compile` 時にグループ構成を解決し、音声スレッド上の `process_block` でヒープ確保なしにグループ単位とノード単位の `enabled` や `bypass` を評価する。
各状態における信号処理の振る舞いは次のとおりとする。

- **グループ全体が `OFF`（`group.enabled == false`）**: グループ内の全ノードを処理対象から外し、各ノードおよびグループ出口の `output_buffer` を `[0.0, 0.0]` で埋めて後続ノードへの出力を無音停止する。
- **グループ全体が `BYP`（`group.bypass == true` かつ `group.enabled == true`）**: グループ入口へ流入する信号をグループ内の DSP 処理を飛ばしてグループ出口の `output_buffer` へそのまま素通りさせる。先頭に `Input` ノードがある場合は、ダッキングと `input_eqs` 適用後の `Input` ノードの `output_buffer`（素のマイク入力をそのまま通し、グループ内の中間 DSP ノードだけをバイパスする）を出口へ素通りさせる。
- **グループ内の任意ノードが `OFF`（`node.enabled == false`）**: 既存の `CompiledAudioGraph` が `OFF` ノード出力を `[0.0, 0.0]` とする仕様に加え、グループ内でそのノード以降に接続された下流ノードの処理およびゲインや信号の伝播を停止し、グループ出口までを無音化する。
- **グループ内の任意ノードが `BYP`（`node.bypass == true` かつ `node.enabled == true`）**: 従来どおり当該ノードの入力を加工せずそのまま次ノードへ素通りさせる。

### 4. ノードエディタ GUI と Undo/Redo 対応

`crates/voxid-gui/src/node_editor.rs` に複数ノード選択、グループ枠描画、および一括制御 UI を追加する。
ユーザーは `Shift` クリックまたはキャンバス上のドラッグ範囲選択で複数ノードを選択し、ツールバーボタンまたは右クリックメニューからグループを作成できる。
既存グループの枠内へノードをドラッグするかメニュー操作を行うことでグループへの追加と解除を実行できる。

キャンバス上では、所属ノード群を囲む角丸のグループ枠、グループタイトル、および一括 `ON`/`OFF` と `BYP` のトグルボタンを描画する。
グループの作成、ノードの追加と解除、グループ名の変更、およびグループの `ON`/`OFF` と `BYP` の切替はすべて変更前の `AudioGraphConfig` スナップショットを `push_graph_undo` へ記録し、[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) の Undo/Redo で元に戻せるようにする。

## 実装しないこと

- グループの中に別グループを入れるネスト（入れ子）構造。
- `Splitter` や `Mixer` を内包した多入力および多出力（`N-in / M-out`）グループのサポート。
- グループ枠を折りたたんで内部ノードカードを非表示にする折りたたみ表示機能。

## 型とデータ構造

`crates/voxid/src/graph.rs` にグループ定義と検証エラーを追加する。

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeGroupConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub node_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bypass: bool,
}

pub struct AudioGraphConfig {
    #[serde(default)]
    pub nodes: Vec<GraphNodeConfig>,
    #[serde(default)]
    pub edges: Vec<GraphEdgeConfig>,
    #[serde(default)]
    pub node_groups: Vec<NodeGroupConfig>,
}

// GraphValidationError に追加するバリアント
pub enum GraphValidationError {
    // 既存バリアント...
    EmptyGroupId,
    DuplicateGroupId(String),
    EmptyGroupMembers(String),
    UnknownGroupNodeReference {
        group_id: String,
        node_id: String,
    },
    DuplicateGroupMembership {
        node_id: String,
        group_ids: Vec<String>,
    },
    IncompatibleGroupNodeArity {
        group_id: String,
        node_id: String,
        kind: GraphNodeKind,
    },
    IncompatibleGroupSubgraphArity {
        group_id: String,
        external_inputs: usize,
        external_outputs: usize,
    },
}
```

GUI 側（`crates/voxid-gui/src/app.rs`）では、複数選択状態 `selected_graph_nodes: BTreeSet<String>` を `VoxidApp` に保持し、`GuiEngineBridge::set_graph`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2079-L2083)）を通じてグループ変更を検証付きで適用する。

## 不変条件

- `I1`: `AudioGraphConfig` の `node_groups` は `#[serde(default)]` により未指定の TOML を空ベクタとして読み込み、空の `node_ids`、1 ノードの重複所属、`Output` と `Splitter` と `Mixer` の混入、および外部入力接続元が 2 本以上または外部出力ポートが 2 つ以上となる不適合サブグラフ arity を `validate_and_sort` が `GraphValidationError` として拒否する。
- `I2`: `CompiledAudioGraph::process_block` はグループが `enabled == false` のときグループ内全ノードと後続出力を `[0.0, 0.0]` に無音化し、グループが `bypass == true` かつ `enabled == true` のとき入口信号を出口へ素通りさせ、グループ内の任意ノードが `enabled == false` のときはそのノード以降の下流ノード処理を停止して無音化する。
- `I3`: ノードエディタでグループ作成、ノード追加と解除、およびグループ `ON`/`OFF` と `BYP` の切替を行うと、arity 不適合時はグラフを変更せず `last_error` にエラーを通知し、成功時は変更前の `AudioGraphConfig` を `graph_undo_stack` へ積んで Undo/Redo で復元できる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `node_groups` キーを含まない旧形式の `config.toml` | `node_groups` が空の `AudioGraphConfig` として検証に成功する | `I1` |
| 空の `node_ids`（`[]`）を持つグループを登録 | `EmptyGroupMembers` で拒否される | `I1` |
| `Input -> NoiseGate -> Compressor` の 3 ノードを 1 グループに登録 | 単一出口の適合グループとして検証に成功する | `I1` |
| `Splitter`、`Mixer`、または `Output` を含むグループを登録 | `IncompatibleGroupNodeArity` で拒否される | `I1` |
| 同一ノードを 2 つのグループへ登録 | `DuplicateGroupMembership` で拒否される | `I1` |
| 独立した 2 本の直列チェインを 1 つのグループへ登録 | `IncompatibleGroupSubgraphArity` で拒否される | `I1` |
| グループを `OFF`（`enabled = false`）にして音声ブロックを処理 | グループ出口および後続出力がすべて `[0.0, 0.0]` になる | `I2` |
| グループを `BYP`（`bypass = true`, `enabled = true`）にして処理 | グループ入口の信号（先頭 `Input` 時はダッキングと `input_eqs` 適用後の出力）が中間 DSP を飛ばして出口へ出力される | `I2` |
| グループ内の中間ノード（例: `NoiseGate`）を `OFF` にして処理 | `NoiseGate` とその下流ノード処理が停止し、グループ出口が `[0.0, 0.0]` になる | `I2` |
| GUI で `Splitter` を含む選択ノードにグループ作成を実行 | グラフは変化せず `last_error` にエラー通知が表示される | `I3` |
| GUI でグループ作成と `ON`/`OFF` 切替の後に `Cmd+Z` / `Ctrl+Z` を実行 | 変更前のグループ構成と状態へ戻る | `I3` |

## 受けいれ条件

- `A1`: `crates/voxid` のユニットテストで `node_groups` の後方互換デシリアライズ、arity 制約違反の `ValidationError::InvalidGraph` 検出、およびノード削除時のグループメンバー除去と空グループ削除が検証される。
- `A2`: `CompiledAudioGraph` のテストでグループ `OFF` の無音化、グループ `BYP` の入口から出口への素通り、グループ内ノード `OFF` による下流停止と無音化、および内部ノード `BYP` の素通りがゼロアロケーションで動作することが検証される。
- `A3`: `crates/voxid-gui` のテストと実機確認で、複数ノード選択やドラッグおよびメニューによるグループ作成と追加および解除、グループ枠とタイトルおよび一括 `ON`/`OFF` と `BYP` トグルの表示、arity 不適合時のエラー通知、および Undo/Redo 復元が動作する。
- `A4`: `cargo test -p voxid -p voxid-gui` がパスする。

## テスト設計

`crates/voxid/tests/` にグループ arity 検証とノード削除時の空グループ除去を検証する `adr0061_i1_*` および `adr0061_a1_*` のテスト、ならびに `CompiledAudioGraph` の信号処理とゼロアロケーションを検証する `adr0061_i2_*` および `adr0061_a2_*` のテストを追加する。
`crates/voxid-gui` にはグループ作成、エラー通知、および Undo/Redo を検証する単体テスト `adr0061_i3_*` および `adr0061_a3_*` を追加する。
手動確認手順（`A3`）としては、実機ウィンドウのノードエディタで複数ノードを選択してグループを作成し、グループ枠へのノードドラッグによる追加とメニューからの解除、枠上の `ON`/`OFF` と `BYP` トグル操作、ならびに `Cmd+Z` / `Ctrl+Z` による Undo/Redo の視覚反映を目視で確認する。

## トレードオフ

グループの arity 契約を「各ノードが入力 `<= 1` かつ出力 `== 1`、外部入力接続元が最大 1 本、かつ外部出力ポートが高々 1 つ」に限定したため、`Splitter` や `Mixer` を含む複雑なサブグラフをそのまま 1 グループにまとめることはできない。
一方で、この制約により「入口の信号を出口へ素通りさせる」というグループ `BYP` の意味論が一意に定まり、複数の入力や出力をどうマッピングするかという曖昧さと UI の複雑化を避けられる。
将来的に多入出力グループが必要になった場合は、グループ境界の仮想ポート定義を別 ADR で拡張できる。

## 参考文献

- [ADR 0011: ノードエディタ型オーディオグラフの設計](0011-node-editor-audio-graph.md)
- [ADR 0045: ノードエディタの Undo/Redo・自動整列・インラインパラメータ編集と UI 拡張](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)
