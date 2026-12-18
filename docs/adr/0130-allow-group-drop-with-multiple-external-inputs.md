# ADR 0130: 複数外部入力を持つグループへのノードドロップ許可

Status: accepted

## 文脈

ノードエディタにおいて、複数の入力元から `grp-1:in` へファンイン接続されたグループへ未接続の `1-in/1-out` ノードをドロップすると、挿入に失敗する事象が発生している。
たとえば、`Steinberg -> grp-1:in` と `AirPods Pro -> grp-1:in` の 2 本の外部入力エッジが存在する状態で、`Voice Profile` ノードを `grp-1` へドロップすると、`group \`grp-1\` cannot absorb conflicting external input edges` というエラーが返される。

[ADR 0114](0114-node-editor-selection-exclusivity-and-group-drop.md) では、グループ自身の既存外部エッジと挿入ノードの外部エッジの衝突を検査する仕組みを `rewire_group_edges` に導入した。
しかし、入力側と出力側の検査構造が非対称になっており、グループ `group_id:in` 自体へ既に接続された複数のファンイン入力エッジまで衝突として拒否してしまう。
本 ADR では、`group_id:in` への既存ファンイン入力と挿入メンバー側の外部入力を分離して検査し、複数外部入力を持つグループへのノードドロップを許可する仕様を定める。

## 調査した事項

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L269-L367) の `rewire_group_edges` および [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L792-L850) の `validate_node_groups` を調査し、以下の事実を確認した。

- **入力側の単一集合への混在**: `rewire_group_edges`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L278-L321)）は、メンバーノードへの外部入力（`(false, true)`）と `group_id:in` への既存外部入力（`(false, false)` かつ `edge.to.node_id == group_id`）の両方を同一の `ext_in_sources: BTreeSet<GraphPortRef>` に挿入している。さらに 317 行目で `ext_in_targets.len() > 1 || ext_in_sources.len() > 1` を拒否しているため、`group_id:in` に 2 本以上のファンイン入力があるだけで、未接続ノードや互換ノードをドロップしても必ずエラーになる。
- **出力側の分離検査**: 出力側（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L280-L330)）は、メンバー側からの外部出力先 `ext_out_member_targets` と `group_id:out` からの既存外部出力先 `ext_out_group_targets` を別々の集合で管理している。そのため、`group_id:out` に複数のファンアウト出力がある場合でも、外部出力を持たないノードの挿入や、出力先集合が一致するノードの挿入を許可できる。
- **グラフ検証の仕様**: `validate_node_groups`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L831-L847)）は、グループメンバーへの直接エッジのみを禁止しており、`group_id:in` への複数ファンイン入力および `group_id:out` からの複数ファンアウト出力を許容している。

## 実装すること

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L269-L330) の `rewire_group_edges` において、外部入力の検査を出力側と対称な 2 集合の構造へ改める。

- **外部入力集合の分離**: 従来の `ext_in_sources` を、メンバーノードへの外部入力元を集める `ext_in_member_sources: BTreeSet<GraphPortRef>` と、`group_id:in` への既存外部入力元を集める `ext_in_group_sources: BTreeSet<GraphPortRef>` に分離する。`(false, true)` のエッジは `ext_in_member_sources` と `ext_in_targets` に記録し、`(false, false)` かつ `edge.to.node_id == group_id && edge.from.node_id != group_id` のエッジは `ext_in_group_sources` に記録する。
- **入力衝突判定の更新**: 入力側の衝突判定を `ext_in_targets.len() > 1 || (!ext_in_group_sources.is_empty() && !ext_in_targets.is_empty() && ext_in_member_sources != ext_in_group_sources)` に変更する。これにより、`group_id:in` に 2 本以上の既存ファンイン入力があっても、新規挿入ノードが外部入力を持たない場合（`ext_in_targets.is_empty()`）または同一の入力元集合を持つ場合（`ext_in_member_sources == ext_in_group_sources`）は、既存の全入力エッジを保持したまま挿入を許可する。
- **出力側の対称性確認**: `ext_out_group_targets` 側の判定（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L322-L330)）はすでに同一の構造で実装されているため、既存の判定を維持し、複数ファンアウト出力を持つグループへのノード挿入が動作することをテストで確認する。

## 実装しないこと

- `rewire_group_edges` および `insert_node_into_group` の関数シグネチャの変更。
- 複数メンバーノードがそれぞれ異なる外部入力を同時に保持したままグループ内へ取り込む分岐配線モデルの導入。
- `AudioGraphConfig` や `NodeGroupConfig` の永続化形式の変更。

## 型とデータ構造

永続化される設定型および公開関数のシグネチャは変更しない。
[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L278-L279) の `rewire_group_edges` 内部でのみ、ローカル変数 `ext_in_sources` を `ext_in_member_sources: BTreeSet<GraphPortRef>` および `ext_in_group_sources: BTreeSet<GraphPortRef>` に置き換える。

## 不変条件

- `I1`: `group_id:in` に 2 本以上の既存外部入力エッジが接続された状態で、外部入力エッジを持たない `1-in/1-out` ノードを `insert_node_into_group` で `group_id` へ挿入するとき、`rewire_group_edges` はエラーを返さず既存の全外部入力エッジを保持する。
- `I2`: `group_id:in` に 1 本以上の既存外部入力エッジ集合 `ext_in_group_sources` がある状態で、挿入後メンバーのうち 1 ノードだけが外部入力エッジ集合 `ext_in_member_sources` を持つとき、`ext_in_member_sources == ext_in_group_sources` ならば挿入が成功して重複エッジが 1 本ずつに統合され、`ext_in_member_sources != ext_in_group_sources` ならば外部入力衝突エラーで失敗する。
- `I3`: `rewire_group_edges` において、2 つ以上の異なるメンバーノードが外部入力エッジを持つとき（`ext_in_targets.len() > 1`）、外部入力衝突エラーを返す。
- `I4`: `group_id:out` に 2 本以上の既存外部出力エッジが接続された状態で、外部出力エッジを持たない `1-in/1-out` ノードを `insert_node_into_group` で `group_id` へ挿入するとき、`rewire_group_edges` はエラーを返さず既存の全外部出力エッジを保持する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `a -> grp-1:in` と `b -> grp-1:in` がある状態で未接続ノード `n-free` を `grp-1` へ挿入 | 挿入が成功し、`a -> grp-1:in` と `b -> grp-1:in` の両方が保持される | `I1` |
| `a -> grp-1:in` と `b -> grp-1:in` がある状態で `a -> n-free:in` と `b -> n-free:in` を持つ `n-free` を `grp-1` へ挿入 | 挿入が成功し、`a -> grp-1:in` と `b -> grp-1:in` の 2 本に重複排除される | `I2` |
| `a -> grp-1:in` と `b -> grp-1:in` がある状態で `c -> n-free:in`（または `a -> n-free:in` のみ）を持つ `n-free` を `grp-1` へ挿入 | `group \`grp-1\` cannot absorb conflicting external input edges` を返して失敗する | `I2` |
| `a -> n1:in` と `b -> n2:in` を持つ 2 つのメンバーノード `n1` と `n2` を対象に `rewire_group_edges` を実行 | `group \`grp-1\` cannot absorb conflicting external input edges` を返して失敗する | `I3` |
| `grp-1:out -> out1:in` と `grp-1:out -> out2:in` がある状態で未接続ノード `n-free` を `grp-1` へ挿入 | 挿入が成功し、`grp-1:out -> out1:in` と `grp-1:out -> out2:in` の両方が保持される | `I4` |

## 受けいれ条件

- `A1`: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の単体テストで、複数ファンイン入力を持つグループへの未接続ノード挿入、入力元集合が一致するノード挿入と重複排除、入力元集合が不一致のノード挿入の拒否、複数メンバーへの外部入力衝突拒否、および複数ファンアウト出力を持つグループへの未接続ノード挿入が検証される。
- `A2`: `cargo test -p voxid-gui` がパスする。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、不変条件および受けいれ条件の番号を接頭辞に含める。

- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) のテストモジュールに次のテストを追加する。
  - `adr0130_i1_a1_drop_unwired_node_into_group_with_multiple_external_inputs`: `a -> grp-1:in` と `b -> grp-1:in` の複数入力を持つ `grp-1` へ未接続ノード `n-free` を `insert_node_into_group` で挿入し、エラーにならず両方の入力エッジが保持されることを検証する。
  - `adr0130_i2_a1_matching_and_conflicting_fan_in_sources_on_group_drop`: `grp-1:in` が `{a, b}` の 2 入力を持つ状態で、`{a, b}` からの入力を持つ `n-free` の挿入が成功して重複排除されること、および `{a}` のみまたは `{c}` からの入力を持つ `n-free` の挿入が衝突エラーになることを検証する。
  - `adr0130_i3_a1_rejects_external_inputs_to_multiple_group_members`: 2 つ以上のメンバーノードがそれぞれ外部入力エッジを持つ場合に `rewire_group_edges` が衝突エラーを返すことを検証する。
  - `adr0130_i4_a1_drop_unwired_node_into_group_with_multiple_external_outputs`: `grp-1:out -> out1:in` と `grp-1:out -> out2:in` の複数出力を持つ `grp-1` へ未接続ノード `n-free` を `insert_node_into_group` で挿入し、エラーにならず両方の出力エッジが保持されることを検証する。

## トレードオフ

`ext_in_group_sources` が空のグループに対して複数の外部入力を持つ単一ノードをドロップした場合も、グループ化後の `group_id:in` は複数ファンインを許容するため、挿入が許可される。
厳格に単一入力のみを許す設計に比べてファンイン配線の自由度を損なわず、出力側の `ext_out_group_targets` とも一貫した挙動になる。

## 参考文献

なし
