# ADR 0092: グループ内で縦積みされたノードの IN / OUT ポート非表示

Status: accepted

## 文脈

[ADR 0091](0091-node-editor-empty-group-button.md) では、ノードエディタのグループを「内部ノードを縦一列に積み上げて上から下へ直列実行し、グループ自体が `in` と `out` のポートを持つコンテナ」として再設計した。
グループに所属するノードは `1-in / 1-out` の DSP ノードに限定され、内部では `node_ids` の先頭から末尾へ向かって自動的に直列接続されて処理される。
さらに、`AudioGraphConfig::validate_and_sort` はグループ所属ノードを端点に持つ手動エッジを `GraphValidationError::GroupMemberDirectEdge` で拒否する仕様となっている。

しかし、現行のノードエディタ UI（`crates/voxid-gui/src/node_editor.rs`）では、ノードがグループに所属しているかどうかにかかわらず、すべてのノードカードに `in` と `out` のポートピンを描画している。
そのため、グループ内で縦積みされたノードにもクリック可能なポートピンが残り、ユーザーに対して内部の直列接続とは別に手動配線が必要であるかのような誤解を与えるほか、押しても検証エラーにしかならない操作導線が画面上に露出している。

そこで本 ADR では、グループに所属して縦にスタックされているノードを描画するとき、そのノード自身の `in` / `out` ポートピンとポートからの配線開始および接続操作を非表示にする。
外部との接続はグループ枠自身の `in` / `out` ポートのみに集約し、ノードをグループから外したときだけノード自身の `in` / `out` ポートを再表示する。

## 調査した事項

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) を調査し、以下の事実を確認した。

- ノードカード描画ループ（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1713-L1963)）では、すべての `graph.nodes` に対して `node.kind.ports()` から `in_ports` と `out_ports` を取得し、`port-in-{node_id}-{port}` および `port-out-{node_id}-{port}` の要素とクリックハンドラ（`complete_wire_to` および `pending_wire_from` の設定）を無条件に描画している。
- グループ枠の描画ループ（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1605-L1710)）はノードカード描画ループの直前で `graph.node_groups` を描画しており、`Ungroup` ボタン（`group-ungroup-{group_id}`）もここで配置されている。
- ノード右クリックメニュー（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2137-L2146)）には `Remove from Group` ボタン（`ctx-node-ungroup-member`）があり、`remove_node_from_group_with_undo` を呼び出してノードをグループから外す。
- カード高さの計算関数 `node_card_height`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L501-L512)）および `estimate_node_height`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L136-L140)）は、グループ所属の有無を受け取らず、常に `node.kind.ports()` の行数に応じたポート領域の高さを加算している。

## 実装すること

### 1. グループ所属ノードの `in` / `out` ポート非表示

ノードエディタのノードカード描画ループにおいて、描画対象のノードが `graph.node_groups` のいずれかの `node_ids` に含まれているかを判定する。
グループに所属しているノードについては、カード下部の `ports_row`（`port-in-{node_id}-{port}` と `port-out-{node_id}-{port}` のポートピン、ならびに `pending_wire_from` の設定および `complete_wire_to` の呼び出しを行うクリックハンドラ）を生成しない。

一方、どのグループにも所属していないノードについては、従来どおり `node.kind.ports()` に従って `in` / `out` ポートピンと配線用クリックハンドラを描画する。
また、配線開始状態（`pending_wire_from`）を保持したままノードがグループへ追加された場合に備え、グループ追加操作の完了時に `pending_wire_from` がグループ所属ノードを参照していれば `None` へリセットする。

### 2. グループ枠ポートへの集約とグループ解除時の再表示

グループに所属するノード群の外部接続は、[ADR 0091](0091-node-editor-empty-group-button.md) で導入したグループ枠自身の `in` / `out` ポートのみを表示して受け付ける。
ノードはグループ内で上下にスタックされて自動接続されるため、メンバーノードの個別ポートを介した外部接続導線は設けない。

ノードが右クリックメニューの `Remove from Group`、グループ枠の `Ungroup` ボタン、またはグループ削除によってグループから外れた場合は、次回の描画更新でグループ所属判定が偽となるため、通常どおりそのノード自身の `in` / `out` ポートピンと配線ハンドラを再表示する。
これにより、グループから取り出した直後のノードを、再起動や手動リフレッシュなしにすぐ他のノードやグループと配線できる。

### 3. ポート非表示に伴うカード高さ計算の整合

グループ所属ノードでは `ports_row` を描画しないため、グループ内の縦積み整列や `compute_group_bounds` で使用するノードカードの高さも、ポート領域を除いた実際の描画高さに合わせる。
具体的には、グループ所属の有無に応じてポート領域の高さ（`ports_h`）を含めるかどうかを切り替える高さ算出関数を用意し、グループ枠内に不要な縦方向の余白が生じないようにする。

### 4. 仕様書（`docs/specifications.md`）の更新方針

本 ADR の実装と同じ変更で、`docs/specifications.md` のノードエディタおよびグループの記述を更新する。
更新箇所には、「グループに所属して縦にスタックされているノードは上下で自動接続されるため、ノード自身の `in` / `out` ポートピンおよびポートからの配線操作を表示せず、グループ枠の `in` / `out` ポートのみを表示すること」、および「ノードをグループから外したときは通常どおりノード自身の `in` / `out` ポートを再表示すること」を、[ADR 0092](0092-hide-stacked-node-ports-in-group.md) へのリンク付きで明記する。

## 実装しないこと

- グループ枠自身の `in` / `out` ポートの非表示化や配置変更（[ADR 0091](0091-node-editor-empty-group-button.md) の仕様をそのまま維持する）。
- グループ内で縦積みされたノード間を結ぶ内部矢印や内部ワイヤーの描画追加（縦積みの並び順で実行順を表す）。
- `crates/voxid` 側の `AudioGraphConfig`、`NodeGroupConfig`、または `CompiledAudioGraph` のデータ構造と検証ロジックの変更（グループ所属ノードへの直接エッジ拒否は [ADR 0091](0091-node-editor-empty-group-button.md) で定義済みである）。

## 型とデータ構造

永続化される設定型（`AudioGraphConfig`、`NodeGroupConfig`、`GraphNodeConfig`）には変更を加えない。
GUI モジュール（`crates/voxid-gui/src/node_editor.rs`）には、描画と単体テストの両方から共通して参照できる純粋関数を追加する。

```rust
/// Returns `true` if `node_id` belongs to any group in `node_groups`.
pub fn is_node_in_any_group(node_id: &str, node_groups: &[NodeGroupConfig]) -> bool {
    node_groups
        .iter()
        .any(|group| group.node_ids.iter().any(|id| id == node_id))
}

/// Computes the rendered height of a node card, omitting the port row when `in_group` is `true`.
pub fn node_card_height_for_group_state(node: &GraphNodeConfig, in_group: bool) -> f32
```

既存の `node_card_height(node)` は `node_card_height_for_group_state(node, false)` を呼ぶラッパーとして維持し、グループ外ノードに対する既存テストとの互換性を保つ。

## 不変条件

- `I1`: `is_node_in_any_group(&node.id, &graph.node_groups)` が `true` を返すノードについて、ノードカード描画は `port-in-{id}-*` と `port-out-{id}-*` のポートピンを生成せず、ポートクリックによる `pending_wire_from` 設定と `complete_wire_to` 呼び出しを発生させない。
- `I2`: `is_node_in_any_group(&node.id, &graph.node_groups)` が `false` を返すノード（未所属ノード、および `Remove from Group` や `Ungroup` でグループから外れたノード）について、ノードカード描画は `node.kind.ports()` に一致する `in` / `out` ポートピンと配線ハンドラを表示する。
- `I3`: グループに所属するノード数の多少にかかわらず、グループ枠自身の `in` / `out` ポート（[ADR 0091](0091-node-editor-empty-group-button.md)）は常に描画され、外部との配線接続を受け付ける。
- `I4`: グループ所属ノードのカード高さ `node_card_height_for_group_state(node, true)` はポート行の高さを含まず、`node_card_height_for_group_state(node, false)` は従来の `node_card_height(node)` と一致する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `node_groups` が空の状態で `GainPan` ノードを描画 | `is_node_in_any_group` が `false` となり、ノードの `in` と `out` ポートが表示される | `I2` |
| 1 ノード（`GainPan`）を含むグループ内のノードを描画 | ノード自身の `in` と `out` ポートは非表示になり、グループ枠の `in` と `out` ポートのみが表示される | `I1, I3` |
| 2 ノード以上（`[GainPan, Compressor]`）を含むグループ内の各ノードを描画 | すべての所属ノードで `in` と `out` ポートが非表示になり、グループ枠の `in` と `out` ポートのみが表示される | `I1, I3` |
| グループ所属ノードへ `Remove from Group` または `Ungroup` を実行して描画 | 外れたノードの `in` と `out` ポートが再表示され、高さ算出も `node_card_height` と一致する | `I2, I4` |
| 空グループ（`node_ids: []`）とグループ外の `Input` / `Output` ノードを描画 | 空グループ枠の `in` / `out` ポートおよびグループ外ノードのポートがすべて表示される | `I2, I3` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` の単体テストで、グループ所属ノードと未所属ノードの判定、`Remove from Group` および `Ungroup` 後の状態遷移、ならびにグループ所属有無に応じたカード高さ計算が検証される。
- `A2`: 実機ウィンドウのノードエディタで、グループへ追加した縦積みノードの `in` / `out` ポートが非表示になり、グループ枠の `in` / `out` ポートで外部ノードと配線でき、さらに `Remove from Group` で外したノードの `in` / `out` ポートが再表示されることを目視確認する。
- `A3`: `docs/specifications.md` に本 ADR の仕様がリンク付きで反映され、`cargo test -p voxid-gui` がパスする。

## テスト設計

`crates/voxid-gui/src/node_editor.rs` のテストモジュールに、`adr0092_i1_grouped_node_hides_ports`、`adr0092_i2_ungrouped_node_restores_ports`、および `adr0092_i4_card_height_omits_ports_when_grouped` を追加する。
これらのテストでは、`NodeGroupConfig` へのノード追加、`remove_node_from_group_with_undo`、および `ungroup_node_group_with_undo` の前後で `is_node_in_any_group` と `node_card_height_for_group_state` の返り値が期待どおりに変化することを検証する。

手動確認手順（`A2`）では、ノードエディタ上で空グループを作成または複数ノードをグループ化し、グループ枠内に縦積みされたノードカードから `in` / `out` ポートピンが消えていることを確認する。
続いてグループ枠の `in` / `out` ポートを `Input` と `Output` に接続して音声が通ることを確認し、最後にグループ内ノードを右クリックして `Remove from Group` を実行し、グループから外れたノードに `in` / `out` ポートピンが再表示されることを確認する。

## トレードオフ

グループ内のノードから `in` / `out` ポートピンを完全に隠すため、グループ内部でノード同士を自由に並列分岐させたり部分的に手動配線し直したりする操作は UI 上から行えなくなる。
しかし、[ADR 0091](0091-node-editor-empty-group-button.md) によってグループは縦一列の直列実行コンテナとして定義されており、グループ所属ノードへの直接エッジ自体が検証で禁止されているため、無効なポートを表示し続けるよりも非表示にする方が UI とデータモデルの整合性が高い。
分岐や合流が必要な構成では、対象ノードをグループから外すか、グループ外で `Splitter` と `Mixer` を用いて複数のグループを接続することで対応できる。

## 参考文献

- [ADR 0061: ノードエディタのノードグループ化と arity 検証および一括制御](0061-node-editor-node-grouping-and-arity.md)
- [ADR 0091: ノードエディタの空グループ作成ボタンと縦積み直列実行およびグループ IN/OUT ポート](0091-node-editor-empty-group-button.md)
