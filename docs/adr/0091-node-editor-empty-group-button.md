# ADR 0091: ノードエディタの空グループ作成ボタンと縦積み直列実行およびグループ IN/OUT ポート

Status: superseded [{"part":"空グループ・非空グループ・グループ内ノードのenabled == false時の無音化","by":["docs/adr/0104-node-group-off-bypasses-remove-byp-button.md"]},{"part":"Input と Output のグループ所属禁止","by":["docs/adr/0194-endpoint-node-groups-without-in-or-out.md"]}]

## 文脈

現行のノードエディタ（[ADR 0061](0061-node-editor-node-grouping-and-arity.md)）では、グループを作成する手段が 1 つ以上のノードを選択したときに表示されるツールバー右側の `Group (N)` ボタンまたはノード右クリックメニューに限られている。
そのため、ノードをまだ配置していない状態や未選択の状態から空のグループ枠を先に用意し、後からノードをドラッグして整理する操作ができない。
また、[ADR 0061](0061-node-editor-node-grouping-and-arity.md) は空の `node_ids` を検証エラーとして拒否し、最後のノードが削除されたときにグループ自体を自動削除する仕様となっている。

さらに、現行のグループは自由配置されたメンバーノードの境界エッジから入出力を推論する方式であり、グループ自体が明示的な `in` と `out` のポートを持たない。
その結果、ユーザーはグループ内のノード同士を手動で配線する必要があり、空のグループを他ノードと事前に配線しておくこともできない。

そこで本 ADR では、ノードエディタ上部のノード追加ツールバー（`add_bar`）に `+ Group` ボタンを追加してノード未選択時でも空グループを作成できるようにする。
あわせて、グループを「内部ノードを縦一列に積み上げて上から下へ直列実行し、グループ自体が `in` と `out` のポートを持つコンテナ」として再設計し、[ADR 0061](0061-node-editor-node-grouping-and-arity.md) の該当仕様を置き換える。

## 調査した事項

[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs)、[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs)、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)、および [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) を調査し、以下の事実を確認した。

- `NodeGroupConfig`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L26-L35)）は `id`、`name`、`node_ids`、`enabled`、`bypass` のみを保持し、キャンバス上の座標を表す `position` フィールドを持たない。
- `GraphNodeKind::ports`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L88-L104)）は `GainPan`、`Delay`、`VoiceConversion`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、および `BinauralPanner` の 9 種を `(&["in"], &["out"])` として定義している。
- `GraphPortRef`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L145-L148)）と `GraphEdgeConfig`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L152-L157)）は `node_id: String` と `port: String` の組で有向エッジの端点を表現している。
- `AudioGraphConfig::validate_and_sort`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L440-L534)）は `self.nodes` のみから `node_map` を構築してエッジと閉路を検証し、最後に `validate_node_groups`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L537-L623)）を呼ぶ。
- `validate_node_groups`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L552-L570)）は `group.node_ids.is_empty()` を `GraphValidationError::EmptyGroupMembers` で拒否し、ノード単体の arity として `ins.len() <= 1 && outs.len() == 1`（`Input` を含む）を許可している。
- `edit::remove_graph_node`（[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L1151-L1155)）と GUI の `remove_node_from_group_with_undo`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L947)）は、ノード削除後に `node_ids.is_empty()` となったグループを自動削除する。
- `CompiledAudioGraph::compile`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1158-L1205)）は `graph_cfg.node_groups.iter().enumerate()` でループし、`member_indices.is_empty()` のとき `continue` する一方で `nodes[m_idx].group_index = Some(g_idx)` に `enumerate()` の `g_idx` を割り当てているため、先頭に空グループが存在すると後続グループの `group_index` と `node_groups` ベクタの添字がずれる構造になっている。
- ノードエディタのツールバー `add_bar`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1104-L1133)）には `GraphNodeKind::GainPan` から `Mixer` までの 11 種のノード追加ボタンが並び、既存の `Group (N)` ボタン（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1165-L1177)）は `selected_count > 0` のときだけ右側領域に表示される。
- `compute_group_bounds`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L144-L177)）は `group.node_ids` に一致するノードが 1 つも見つからない場合に `None` を返すため、空グループは描画されず、ドラッグ終了時の枠内ドロップ判定（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L714-L718)）の対象にもならない。

## 実装すること

### 1. ツールバーへの `+ Group` ボタン追加と空グループ作成

`crates/voxid-gui/src/node_editor.rs` の `add_bar` 末尾（`+ Gain / Pan` などのノード追加ボタン群の並び）に `+ Group` ボタン（ID: `add-empty-group`）を常時表示する。
ノードが未選択の状態でもこのボタンを押下でき、空の `node_ids` を持つ新規 `NodeGroupConfig` を生成して `push_graph_undo` 付きで `AudioGraphConfig::node_groups` へ追加する。
新規グループは `add_intermediate_node` と同様に `next_node_seq` に応じたオフセット座標へ配置し、既存ノードや既存グループと重なりにくい位置に置く。

空グループの位置を永続化するため、`NodeGroupConfig` に `#[serde(default = "default_group_position")] pub position: NodePosition` を追加する。
`position` キーを持たない既存の `config.toml` は `#[serde(default)]` により既定座標（`x: 260.0, y: 120.0`）へデシリアライズし、後方互換性を維持する。
また、`edit::remove_graph_node` および GUI の `remove_node_from_group_with_undo` は、メンバー削除後に `node_ids` が空になってもグループを自動削除せず保持する。
グループ自体の削除はグループ枠の `Ungroup` ボタン、右クリックメニュー、またはグループ選択時の `Delete` 操作で明示的に行う。

### 2. 縦積み直列実行モデルと arity 制約の再定義

グループは内部ノードを縦一列に積み上げて上から下へ直列実行するコンテナとして定義する。
グループに所属できるノード種別は、単一入力かつ単一出力（`ins.len() == 1 && outs.len() == 1`）の DSP ノード（`GainPan`、`Delay`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`VoiceConversion`、`BinauralPanner`）に限定する。
`Input`（`0-in / 1-out`）、`Output`（`1-in / 0-out`）、`Splitter`（`1-in / 3-out`）、および `Mixer`（`3-in / 1-out`）は縦一列の直列パイプラインに収まらないため、グループへの追加を `GraphValidationError::IncompatibleGroupNodeArity` で拒否する。

グループ内の処理順は `NodeGroupConfig::node_ids` の先頭（上）から末尾（下）の順とする。
GUI でノードをグループ枠内へドロップしたときは、ドロップ位置の Y 座標に応じて `node_ids` の該当位置へ挿入し、グループ内の全メンバーノードを `group.position` を起点とした縦一列の座標へ自動整列する。
グループ内でノードを上下にドラッグ移動したときも、Y 座標の順序に従って `node_ids` を並べ替えてから縦一列へ再整列する。
`compute_group_bounds` は `group.node_ids` が空のときは `group.position` を起点に既定サイズ（幅 `NODE_WIDTH + 36.0` = `212.0`、高さ `110.0`）を返し、非空のときは縦に並んだメンバー群を囲む矩形を返す。

### 3. グループ自身の `in` / `out` ポートと配線、検証、およびコンパイル

グループは自身のポートとして `(&["in"], &["out"])` を持つ。
`GraphPortRef`（`node_id`, `port`）の構造は変更せず、`AudioGraphConfig::validate_and_sort` において `node_id` の有効対象を「`nodes` の ID と `node_groups` の ID の和集合」へ拡張する。
`nodes` の ID と `node_groups` の ID の重複は検証エラー（`DuplicateGroupId`）として拒否し、両者の名前空間が衝突しないことを保証する。
これにより、既存の `GraphEdgeConfig` と TOML 形式を変えずに、外部ノードからグループへの配線（`node.out -> grp-1.in`）、グループから外部ノードへの配線（`grp-1.out -> node.in`）、およびグループ間の配線（`grp-1.out -> grp-2.in`）をすべて同一の検証と閉路検出で扱える。

グループに所属するノードは、グループ自身の `in` / `out` を通じて外部と接続し、内部では `node_ids` 順に直列実行されるため、`AudioGraphConfig::edges` にグループ所属ノードを端点とするエッジを残さない。
`validate_node_groups` はグループ所属ノードを端点に持つ手動エッジを `GraphValidationError::GroupMemberDirectEdge` で拒否する。
GUI で選択ノードからグループを新規作成する際、または未所属ノードをグループへドロップして追加する際は、内部で完結する直列エッジを除去し、外部との境界エッジをグループの `in` または `out` ポートへ自動付け替えしてから検証する（複数入力や複数出力など単一 `in`/`out` に収まらないエッジがある場合は変更を適用せず `last_error` へ通知する）。

`CompiledAudioGraph::compile` は、`nodes` と `node_groups` を統合したトポロジカル順でグループをコンパイルする。
各グループの実行仕様は次のとおりとする。

- **空グループ（`node_ids.is_empty()`）**: `enabled == false`（`OFF`）のときは `out` バッファを `[0.0, 0.0]` で埋め、`enabled == true` のときは `bypass` の値にかかわらず `in` への入力合計（未接続時は `[0.0, 0.0]`）を `out` へそのまま素通りさせる。
- **非空グループで `OFF`（`enabled == false`）のとき**: 内部全ノードの実行を停止し、内部ノードおよびグループ `out` バッファを `[0.0, 0.0]` で埋める。
- **非空グループで `BYP`（`enabled == true` かつ `bypass == true`）のとき**: グループ `in` の入力合計を内部ノードを飛ばしてグループ `out` へ直接コピーする。
- **非空グループで通常実行（`enabled == true` かつ `bypass == false`）のとき**: グループ `in` の入力合計を `node_ids[0]` の入力とし、`node_ids[i]` の出力を `node_ids[i + 1]` の入力へ順に渡して末尾ノードの出力をグループ `out` とする。途中のノードが `enabled == false` の場合はそのノード以降の下流ノードとグループ `out` を `[0.0, 0.0]` とし、`bypass == true` の場合はそのノードの入力をそのまま次段へ素通りさせる。

音声スレッドの `process_block` はこれらすべてを事前確保済みバッファ上でゼロアロケーション実行する。
あわせて、`CompiledAudioGraph::compile` における `group_index` の割り当て不整合（空グループをスキップした際に `enumerate()` の添字がずれる問題）を解消する。

### 4. `ADR 0061` からの置換範囲（`superseded`）

本 ADR は [ADR 0061](0061-node-editor-node-grouping-and-arity.md) の以下の決定を置き換える。

- 空の `node_ids` の拒否（`EmptyGroupMembers`）およびノード削除時の空グループ自動削除を廃止し、空グループの作成と保持を許可する。
- グループ所属可能ノードから `Input`（`0-in / 1-out`）を除外し、縦積み直列できる `1-in / 1-out` ノードに限定する。
- 自由配置ノードの境界エッジから外部入出力を推論するモデルを廃止し、グループ自身が `in` / `out` ポートを持ち内部を `node_ids` 順に縦積み直列実行するモデルへ置き換える。

## 実装しないこと

- グループの中に別グループを入れるネスト（入れ子）構造。
- `Splitter` や `Mixer` など多入力または多出力のノードを内包するグループ。
- グループ枠の折りたたみ表示機能や、グループ内でノードを横並びに分岐配置するレイアウト。

## 型とデータ構造

`crates/voxid/src/graph.rs` の `NodeGroupConfig` と `GraphValidationError` を次のように更新する。

```rust
fn default_group_position() -> NodePosition {
    NodePosition { x: 260.0, y: 120.0 }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeGroupConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub node_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bypass: bool,
    #[serde(default = "default_group_position")]
    pub position: NodePosition,
}

// GraphValidationError に追加するバリアント（EmptyGroupMembers は廃止）
pub enum GraphValidationError {
    // 既存バリアント...
    NonFiniteGroupPosition {
        group_id: String,
    },
    GroupMemberDirectEdge {
        group_id: String,
        node_id: String,
    },
}
```

`NodeGroupConfig` は `position: NodePosition`（`f32` を含む）を持つため、`Eq` derive を外して `PartialEq` のみを derive する（`GraphNodeConfig` と同一）。
`CompiledAudioGraph` 側では、空グループを含めたすべてのグループについて `in` 用入力ソース一覧、状態（`enabled`, `bypass`）、メンバー列インデックス、および `out` 出力バッファを事前確保する。

## 不変条件

- `I1`: `AudioGraphConfig::validate_and_sort` は空の `node_ids` を持つ `NodeGroupConfig` を許可し、ノードとグループの ID 重複、`1-in / 1-out` 以外のノード（`Input`、`Output`、`Splitter`、`Mixer`）の所属、非有限な `position`、グループ所属ノードへの直接エッジ、およびグループ自身を含む閉路を `GraphValidationError` として拒否する。
- `I2`: `edit::remove_graph_node` および GUI のグループメンバー解除操作は、最後のノードが取り除かれてもグループを自動削除せず空グループとして保持する。
- `I3`: `CompiledAudioGraph::process_block` は空グループを `enabled == true` 時に `in` から `out` へ素通り（未接続時は無音）、`enabled == false` 時に無音としてゼロアロケーション処理し、非空グループを `node_ids` の先頭から末尾の直列順で処理する。
- `I4`: ノードエディタは `add_bar` の `+ Group` ボタンからノード未選択時でも空グループを作成してキャンバス上に `in` / `out` ポート付きで描画し、未所属ノードの枠内ドロップで `node_ids` への挿入と縦一列整列を行い、変更前の `AudioGraphConfig` を `graph_undo_stack` へ積んで Undo/Redo で復元できる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空の `node_ids: []` と有効な `position` を持つグループを検証 | 検証に成功する | `I1` |
| `position` キーを持たない旧 `config.toml` のグループを読み込み | 既定座標 `(260.0, 120.0)` でデシリアライズされ検証に成功する | `I1` |
| `Input`、`Output`、`Splitter`、または `Mixer` をグループへ所属させて検証 | `IncompatibleGroupNodeArity` で拒否される | `I1` |
| グループ所属ノードに直接エッジを接続した構成を検証 | `GroupMemberDirectEdge` で拒否される | `I1` |
| `grp-1.out -> grp-1.in` の自己ループまたはグループ経由の閉路を検証 | `SelfLoop` または `CycleDetected` で拒否される | `I1` |
| 1 ノードだけを含むグループからそのノードを削除 | グループは削除されず `node_ids: []` の空グループとして残る | `I2` |
| 空グループの `in` に信号を接続し `enabled = true` で処理 | `out` に同じ信号がそのまま出力される（`enabled = false` なら `[0.0, 0.0]`） | `I3` |
| `[GainPan, Compressor]` の 2 ノードを縦積みしたグループを処理 | グループ `in` の信号が `GainPan` を経て `Compressor` へ直列に伝わり、グループ `out` へ出力される | `I3` |
| ノード未選択で `add_bar` の `+ Group` を押下し、未所属 `GainPan` を枠内へドロップ | 空グループが描画され、ドロップ後に `GainPan` がグループ内へ縦整列して所属し、`Cmd+Z` / `Ctrl+Z` で元に戻る | `I4` |

## 受けいれ条件

- `A1`: `crates/voxid` のユニットテストで空グループの検証通過、`position` の後方互換デシリアライズ、`Input`/`Output`/`Splitter`/`Mixer` 所属拒否、グループ所属ノード直接エッジ拒否、グループ経由の閉路検出、およびノード削除時の空グループ保持が検証される。
- `A2`: `CompiledAudioGraph` のテストで空グループの素通りと `OFF` 無音化、縦積み直列実行、グループ `OFF`/`BYP`、および内部ノード `OFF`/`BYP` がゼロアロケーションで動作することが検証される。
- `A3`: `crates/voxid-gui` のテストと実機確認で、`add_bar` の `+ Group` ボタンによる空グループ作成、空グループ枠と `in`/`out` ポートの描画、ドラッグ＆ドロップによるノード追加と縦一列整列、グループ `in`/`out` ポートへのワイヤー接続、および Undo/Redo 復元が動作する。
- `A4`: `cargo test -p voxid -p voxid-gui` がパスする。

## テスト設計

`crates/voxid/tests/` に `adr0091_i1_*`、`adr0091_i2_*`、`adr0091_a1_*`（グラフ検証と空グループ保持）、および `adr0091_i3_*`、`adr0091_a2_*`（`CompiledAudioGraph` の空グループ素通りと縦積み直列実行およびゼロアロケーション）のユニットテストを追加する。
`crates/voxid-gui` には `adr0091_i4_*` および `adr0091_a3_*`（空グループ作成、ドロップ挿入、縦整列、ポート配線、Undo/Redo）の単体テストを追加する。
手動確認手順（`A3`）としては、実機ウィンドウのノードエディタでノード未選択状態から `+ Group` を押し、空グループ枠の `in`/`out` を `Input` と `Output` に配線した状態で空グループに音を素通りさせ、その後 `GainPan` や `Compressor` を枠内へドラッグ＆ドロップして縦に並び音質が変化することを目視および聴感で確認する。

## トレードオフ

グループを縦一列の直列実行（`1-in / 1-out`）とグループ自身の `in` / `out` ポートに限定したため、自由配置された複雑なサブグラフ（分岐や合流を含む処理）をそのまま 1 グループにまとめることはできない。
一方で、この制約により空グループの存在と事前配線が自然に定義でき、グループ内のノード間を手動で配線する手間をなくしつつ、縦積みの上から下という直感的な実行順序と `BYP` の意味論を明確に保てる。
分岐や合流を扱いたい場合は、グループの外で `Splitter` や `Mixer` を用いて複数のグループを接続することで構成できる。

## 参考文献

- [ADR 0011: ノードエディタ型オーディオグラフの設計](0011-node-editor-audio-graph.md)
- [ADR 0045: ノードエディタの Undo/Redo・自動整列・インラインパラメータ編集と UI 拡張](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)
- [ADR 0061: ノードエディタのノードグループ化と arity 検証および一括制御](0061-node-editor-node-grouping-and-arity.md)
