# ADR 0095: 旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) 形式の Input 所属グループと直接エッジの読み込み時マイグレーション

Status: superseded [{"part":"validate_and_sort による単独 Input 所属拒否","by":["docs/adr/0194-endpoint-node-groups-without-in-or-out.md"]}]

## 文脈

[ADR 0091](0091-node-editor-empty-group-button.md) の適用後、旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) 下で作成された既存の `config.toml` を読み込むと設定検証が失敗し、アプリケーションの起動と設定の再読み込みができなくなる。
具体的には、`invalid engine configuration: config.toml: invalid audio graph: node 'in-in-4' (Input) in group 'grp-1' violates 1-in/1-out group arity` のような検証エラーが発生する。

このエラーは、旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) と [ADR 0091](0091-node-editor-empty-group-button.md) のあいだで `node_groups` のデータモデルが非互換になったために起きている。
旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) では、`Input` ノード（`0-in / 1-out`）をグループへ所属させることと、グループ所属ノード同士や外部ノードとのあいだに直接エッジを張ることが許可されていた。
一方、[ADR 0091](0091-node-editor-empty-group-button.md) はグループを「`1-in / 1-out` ノードを縦一列に直列実行し、グループ自身が `in` と `out` のポートを持つコンテナ」へ再設計し、`Input` ノードの所属とメンバーノードへの直接エッジを検証エラーとしたが、既存 `config.toml` の移行処理を伴っていなかった。

そこで本 ADR では、`AudioGraphConfig::validate_and_sort` の厳格な検証契約を維持したまま、`config.toml` 読み込み時のパース経路で旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) 形式の `node_groups` を検出し、[ADR 0091](0091-node-editor-empty-group-button.md) 形式へ自動マイグレーションする仕組みを定める。

## 調査した事項

`main`（`cb688ae`）の [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)、[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs)、[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs)、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)、および [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs) を調査し、以下の事実を確認した。

- `VoxidConfig::from_toml_str`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L2107-L2109)）は `parse(text)` で TOML をそのままデシリアライズしており、グラフ構造のマイグレーションを行っていない。
- `fs::load_config`（[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L104-L124)）は `VoxidConfig::from_toml_str` でパースした直後に `config.validate()` を呼び出し、`VoxidConfig::validate`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L2172-L2202)）が `graph.validate_and_sort(&self.inputs, &self.outputs)` を実行する。
- `GuiEngineBridge::startup`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L214-L220)）および IPC 経由の設定再読み込み（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L888)）は `vfs::load_config` を通じて `config.toml` を読み込む。
- `EngineRuntime::reload_config_str`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L561-L565)）と `crates/voxid-gui/src/main.rs`（[crates/voxid-gui/src/main.rs#L192-L194)）も `VoxidConfig::from_toml_str` を経由して設定を読み込む。
- `AudioGraphConfig::from_toml_str`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L335-L337)）は単体のグラフ TOML をデシリアライズし、`NodeGroupConfig::position` は `#[serde(default = "default_group_position")]`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L41-L42)）により省略時に既定座標へ復元される。
- `validate_node_groups`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L598-L656)）は、`group.node_ids` 内の各ノードに対して `ins.len() != 1 || outs.len() != 1` の場合に `GraphValidationError::IncompatibleGroupNodeArity` を返し、`edges` にグループメンバーを端点とするエッジが含まれる場合に `GraphValidationError::GroupMemberDirectEdge` を返す。
- `AudioGraphConfig` をフィールドに持つ設定型は `VoxidConfig` のみであり、`MixerSnapshot` と `VoiceProfileConfig` はグラフ定義を持たない。

## 実装すること

### 1. マイグレーションの適用箇所と責務分離

`AudioGraphConfig::validate_and_sort`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L448-L579)）および `validate_node_groups`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L598-L656)）の厳格な検証規則は一切緩和しない。
検証層は引き続き `Input` ノードのグループ所属とグループメンバーへの直接エッジを拒否する。

代わりに、`AudioGraphConfig` にマイグレーションメソッド `migrate_legacy_node_groups(&mut self) -> bool` を追加し、`VoxidConfig::from_toml_str` および `AudioGraphConfig::from_toml_str` のデシリアライズ直後に呼び出す。
これにより、`fs::load_config`、`GuiEngineBridge::startup`、IPC の `ReloadConfig`、および `EngineRuntime::reload_config_str` を含むすべての TOML 読み込み経路が、起動時や再読み込み時に自動変換された `AudioGraphConfig` を受け取る。
変換後の設定をユーザーが GUI や編集操作で保存（`fs::save_config`）すれば、以後は [ADR 0091](0091-node-editor-empty-group-button.md) 形式で永続化される。

### 2. 旧形式の検出とグループ内ノード順序の復元

`migrate_legacy_node_groups` は、`self.node_groups` の各グループについて、旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) 形式に該当するかを判定し、該当する場合のみ変換を行う。
変換対象となる条件は、グループに `GraphNodeKind::Input` のノードが含まれていること、または `self.edges` にそのグループのメンバーノードを端点（`from.node_id` または `to.node_id`）とするエッジが存在することである。
すでに [ADR 0091](0091-node-editor-empty-group-button.md) 形式に適合しているグループには変更を加えない。

変換対象のグループでは、まずグループ内の元のメンバー集合 `old_members` に閉じたエッジ（`from` と `to` がともに `old_members` に含まれるエッジ）から信号の流れに沿ったノード順序を復元する。
具体的には、`old_members` 内の誘導部分グラフに対してトポロジカルソート（入次数 0 のノードを元の `group.node_ids` 出現順で取り出す安定ソート）を行い、上流から下流への直列順を得る。
続いて、`GraphNodeKind::Input` のノードを除外し、残った `1-in / 1-out` ノードをその直列順で新しい `group.node_ids` に設定する。

### 3. 境界エッジの付け替えと内部エッジの除去

`Input` ノードをグループ外へ分離した後の残余メンバー集合 `remaining_members` を基準に、`self.edges` を次の規則で書き換える。

- **残余メンバーが 1 つ以上ある場合**: `from` と `to` の両方が `remaining_members` に含まれるエッジ（DSP ノード間の内部直列エッジ）は除去する。
  `from` が `remaining_members` 外（グループから分離された `Input` ノードを含む）かつ `to` が `remaining_members` 内のエッジは、`to` を `{ node_id: group.id, port: "in" }` に付け替える。
  `from` が `remaining_members` 内かつ `to` が `remaining_members` 外のエッジは、`from` を `{ node_id: group.id, port: "out" }` に付け替える。
- **残余メンバーが空になった場合**: グループが `Input` ノードのみで構成されていた場合は、`group.node_ids` を空ベクタのまま空グループとして保持する。
  元の `Input` ノードからグループ外ノードへのエッジが存在したときは、そのエッジを `Input -> group.in` と `group.out -> external` の 2 本へ分割して付け替え、空グループの素通り動作と `ON`/`OFF` 制御を維持する。

いずれの場合も、付け替え後の `(from, to)` ペアが重複するエッジは先頭のみを残して重複排除する。
グループが複数存在し、あるグループのメンバーから別グループのメンバーへ直接エッジが張られていた場合も、グループを順に処理することで双方の端点が `grpA.out -> grpB.in` へ段階的に付け替えられる。

なお、旧グループに `Output`、`Splitter`、`Mixer` など `Input` 以外の非 `1-in / 1-out` ノードが含まれていた場合や、付け替え不能な不正な分岐が残る場合は、無理に修復せず後続の `validate_and_sort` に検証エラーとして拒否させる。

## 実装しないこと

- `config.toml` を読み込んだ直後にディスク上のファイルを無断で自動上書き保存すること。
- `AudioGraphConfig::validate_and_sort` や `validate_node_groups` の検証ルールを緩めて旧形式をそのまま通すこと。
- 旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) でも禁止されていた `Splitter`、`Mixer`、または `Output` を含むグループの救済変換。

## 型とデータ構造

`crates/voxid/src/graph.rs` の `AudioGraphConfig` に公開メソッドを追加する。

```rust
impl AudioGraphConfig {
    /// Migrates legacy ADR 0061 node groups (Input members and direct member edges)
    /// into ADR 0091 group I/O ports and serial `node_ids` order.
    /// Returns `true` if any group or edge was modified.
    pub fn migrate_legacy_node_groups(&mut self) -> bool {
        // ...
    }
}
```

既存の `NodeGroupConfig`、`GraphEdgeConfig`、および `GraphValidationError` の型定義は変更しない。

## 不変条件

- `I1`: `AudioGraphConfig::validate_and_sort` は、`Input` ノードを含む `node_groups` に対して `GraphValidationError::IncompatibleGroupNodeArity` を返し、グループメンバーを端点に持つエッジに対して `GraphValidationError::GroupMemberDirectEdge` を返す。
- `I2`: `Input` ノードと `1-in / 1-out` DSP ノードが直列接続された旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) 形式の TOML を `VoxidConfig::from_toml_str` または `AudioGraphConfig::from_toml_str` で読み込むと、`Input` ノードはグループ外に配置され、残りの DSP ノードはエッジの上流から下流の順で `group.node_ids` に並び、境界エッジが `Input -> group.in` と `group.out -> external` に付け替えられて `validate_and_sort` を通過する。
- `I3`: `migrate_legacy_node_groups` は冪等であり、すでに [ADR 0091](0091-node-editor-empty-group-button.md) 形式に適合しているグラフや空の `node_groups` に対しては何も変更せず `false` を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `node_groups` が空の TOML | グラフを変更せず `false` を返し、検証を通過する | I3 |
| すでに `group.in` と `group.out` で接続された [ADR 0091](0091-node-editor-empty-group-button.md) 形式の TOML | グラフを変更せず `false` を返し、検証を通過する | I3 |
| `Input` と `NoiseGate`、`Compressor` が直列でグループ化された旧 TOML（`node_ids` が逆順記載） | `Input` がグループ外へ外れ、`node_ids` が `[NoiseGate, Compressor]` の信号順になり、`Input -> grp.in` と `grp.out -> Output` が張られて検証を通過する | I2 |
| `Input` ノード 1 つだけを含む旧グループと `Input -> Output` エッジ | 空グループ `node_ids: []` となり、`Input -> grp.in` と `grp.out -> Output` へ変換されて検証を通過する | I2 |
| マイグレーションを通さず `AudioGraphConfig` 構造体に直接 `Input` 所属を設定して `validate_and_sort` を呼ぶ | `IncompatibleGroupNodeArity` エラーで失敗する | I1 |
| マイグレーションを通さず `AudioGraphConfig` 構造体にグループメンバーへの直接エッジを設定して `validate_and_sort` を呼ぶ | `GroupMemberDirectEdge` エラーで失敗する | I1 |

## 受けいれ条件

- `A1`: 実ユーザー環境で失敗していた `Input` ノード所属グループ（例: `in-in-4` を含む `grp-1`）を含む旧 `config.toml` を `fs::load_config` でエラーなく読み込める。
- `A2`: マイグレーション後の `VoxidConfig` を `fs::save_config` で保存し、再読み込みしても同一のグラフ構造とルーティングが保たれる。
- `A3`: マイグレーション後のグラフを `CompiledAudioGraph::compile` でコンパイルし、元の直列チェインと同等の信号経路およびグループの `ON`/`OFF`/`BYP` 制御が機能する。

## テスト設計

`crates/voxid/tests/adr0095_legacy_group_migration.rs` を新規作成し、以下の単体テストと統合テストを実装する。

- `adr0095_i1_validate_and_sort_still_rejects_input_and_direct_edges`: マイグレーションを経由せず直接構築した `AudioGraphConfig` に `Input` メンバーまたはメンバー直接エッジがある場合、`validate_and_sort` がそれぞれ `IncompatibleGroupNodeArity` と `GroupMemberDirectEdge` を返すことを検証する。
- `adr0095_i2_a1_a2_migrates_input_member_and_rewires_edges`: `Input` ノードと複数 DSP ノードおよび直接エッジを含む旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) 形式の `config.toml`（`node_ids` の記載順がエッジ順と異なるケースを含む）を `VoxidConfig::from_toml_str` および `fs::load_config` で読み込み、エッジ順の `node_ids` 復元、`Input` 分離、境界エッジ付け替え、`validate` 成功、および `save_config` 後の再読み込み一致を検証する。
- `adr0095_i2_migrates_input_only_group_to_empty_passthrough_group`: `Input` のみを含むグループが `node_ids: []` かつ `Input -> grp.in -> grp.out -> Output` に変換されることを検証する。
- `adr0095_i3_migration_is_idempotent_on_adr0091_graph`: すでに [ADR 0091](0091-node-editor-empty-group-button.md) 形式のグラフに対して `migrate_legacy_node_groups` が `false` を返し、内容を変えないことを検証する。
- `adr0095_a3_compiled_graph_preserves_routing_and_group_bypass`: マイグレーション後の設定を `CompiledAudioGraph::compile` でコンパイルし、音声が入力からグループ内 DSP を経て出力へ届くことと、グループの `BYP` / `OFF` が機能することを検証する。

## トレードオフ

- **パース時自動変換と明示的マイグレーションコマンドの比較**: 専用の CLI マイグレーションコマンドをユーザーに手動実行させる案に比べ、`from_toml_str` での自動変換はユーザーが既存の `config.toml` のまま即座に起動できる利点がある。
  一方、アプリを起動せずに TOML を読んだ場合でもメモリ上で変換が走るが、純粋関数的な変換でありディスクを無断で書き換えないため安全性が高い。
- **空グループ保持とグループ削除の比較**: `Input` のみで構成されていた旧グループを削除する案に比べ、空グループとして保持して `Input -> grp.in -> grp.out -> external` を維持する案は、ユーザーが設定していたグループの `ON`/`OFF` 状態を失わずに済む。

## 参考文献

- [ADR 0061: ノードエディタのノードグループ化と arity 検証および一括制御](0061-node-editor-node-grouping-and-arity.md)
- [ADR 0091: ノードエディタの空グループ作成ボタンと縦積み直列実行およびグループ IN/OUT ポート](0091-node-editor-empty-group-button.md)
