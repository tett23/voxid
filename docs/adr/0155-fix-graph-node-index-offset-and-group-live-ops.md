# ADR 0155: グラフ `node_index` ズレ解消とグループおよびスナップショットのライブ更新整合化

Status: accepted

## 文脈

[コードベース調査報告](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md) により、`node_groups` を含むオーディオグラフで物理出力が意図せず無音化し、無関係なグループの `ON`/`OFF` 操作で音量が急変する不具合が特定された。
この現象は、`node_groups` を除外しないインデックス解決による `node_index` のズレと、ノードグループの切り替えが全グラフ再コンパイルを発火する実装が複合して発生している。

さらに、同調査ではライブ操作とオーディオエンジン状態の不整合が複数見つかった。
具体的には、サイドバーの `set_bus_enabled` における出力ドライバ有効化漏れ、`compiled_graph` 経路における DCA グループゲインの未適用と出力グループゲインのステップ変化、および `ApplySnapshot` と `ClearDuckingRules` におけるライブ状態同期漏れである。

本 ADR では、[ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md)（波形非停止原則）および [ADR 0109](0109-sync-device-enabled-between-sidebar-and-node-editor.md)（サイドバーとノードエディタ間の有効状態同期）に基づき、これら 5 箇所の設計と実装の不整合を一括して是正する。

## 調査した事項

`.worktrees/adr-proposals` の現行コードを調査し、以下の事実を確認した。

- **`node_index` の `+N` オフセット**: [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L528-L659) の `AudioGraphConfig::validate_and_sort` は `node_map` と `group_map` を同一の `sorted: Vec<String>` にトポロジカルソートして返す。
  しかし [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1135-L1208) の `CompiledAudioGraph::compile` は `sorted_ids` から `node_groups` をスキップ（`else { continue; }`）し、`nodes: Vec<CompiledNode>` に実ノードのみを格納する。
  一方、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L941-L953) の `build_graph_node_index_map` と [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4342-L4351) の `resolve_graph_node_index` は `node_groups` を除外せず `sorted` の添字をそのまま `node_index` として登録および解決している。
  その結果、`node_groups` が 1 件以上あるグラフでは `SetGraphNodeEnabled`、`SetGraphNodeBypass`、`SetGraphNodeGainPan`、`SetGraphNodeDelayMs`、`SetGraphNodeParam` が誤ったノードまたは範囲外の添字を更新する。
- **ノードグループ `ON`/`OFF` および `BYP` の再コンパイル**: [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L210-L216) には `EngineCommand::SetNodeGroupEnabled` と `SetNodeGroupBypass` が定義され、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1466-L1481) および [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1537-L1564) に処理が実装されている。
  しかし [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2715-L2735) の `set_node_group_enabled_with_undo` と `set_node_group_bypass_with_undo` はこれらを使用せず、`apply_graph_mutation_with_undo` 経由で `bridge.set_graph`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4014-L4034)）を呼ぶため、`SwapCompiledGraph`（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1411-L1419)）による `graph_swap_fade` の 0 リセットと全ノード再構築が発生する。
- **`set_bus_enabled` のドライバ通知漏れ**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4623-L4626) の `set_graph_node_enabled` は `driver.set_output_enabled(idx, enabled)` を呼び出すが、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2459-L2481) の `set_bus_enabled` はこれを呼ばない。
- **`compiled_graph` 経路のグループゲイン不整合**: [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L863-L911) の入力ループは `group_gain_target`（`g.gain.current`）を取得するものの、AFL モニタ合算（906-909 行目）にのみ乗算し、`input.compiled_scratch` へ書き込む `post_l` と `post_r`（899-901 行目）には乗算していない。
  また、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L930-L951) では出力バスループの前に `group.gain.next_sample()` をブロック長ぶん先送りし、940 行目でブロック末尾の `gr.gain.current` のみを参照しているため、出力グループゲインがサンプル単位で補間されずステップ変化になる。
- **`ApplySnapshot` と `ClearDuckingRules` の更新漏れ**: [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1368-L1410) の `ApplySnapshot` は `self.inputs` と `self.buses` の一部のみを更新し、`self.groups`、`input.sends`、`input.group_idx`、`bus.group_idx`、および `bus.master_gain_linear` を更新しない。
  そのため、後続の `SetBusMute { muted: false }`（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1293-L1299)）で旧スナップショット以前の `master_gain_linear` に戻る。
  また、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1537-L1539) の `ClearDuckingRules` は `self.ducking_rules.clear()` のみを行い、`self.compiled_graph` 側のダッキングルールを消去しない。

## 実装すること

### 1. `sorted_node_ids()` の統一による `node_index` ズレの解消

[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) の `AudioGraphConfig` に `sorted_node_ids(&self, inputs: &[InputDeviceConfig], outputs: &[OutputDeviceConfig]) -> Result<Vec<String>, GraphValidationError>` を追加する。
このメソッドは `validate_and_sort` の結果から `node_groups` の ID を除外し、`self.nodes` に属する実ノードの ID のみをトポロジカル順で返す。

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `CompiledAudioGraph::compile`、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) の `build_graph_node_index_map`、および [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の `resolve_graph_node_index` はすべて `sorted_node_ids()` を参照するように統一する。
`CompiledAudioGraph::compile` 内の `steps: Vec<CompiledStep>` 構築には引き続き `validate_and_sort` の全要素（ノードとグループの両方）を使用するが、`nodes: Vec<CompiledNode>` の格納順と `node_index` の解決は三箇所すべてで `sorted_node_ids()` に一致させる。
これにより、`node_groups` が存在するグラフでも `SetGraphNodeEnabled`、`SetGraphNodeBypass`、`SetGraphNodeGainPan`、`SetGraphNodeDelayMs`、`SetGraphNodeParam` が常に正しい `CompiledNode` を指すようにする。

### 2. ノードグループ `ON`/`OFF` と `BYP` の軽量ライブコマンド化

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) に `set_node_group_enabled(&mut self, group_id: &str, enabled: bool) -> Result<(), EngineError>` と `set_node_group_bypass(&mut self, group_id: &str, bypass: bool) -> Result<(), EngineError>` を追加する。
両メソッドは `self.config.graph` 内の対象グループを更新し、`mark_dirty()` を呼び出した上で、`self.runtime` の `graph_node_group_index(group_id)`（未接続時は `config.graph.node_groups` の位置）を解決して `EngineCommand::SetNodeGroupEnabled` または `SetNodeGroupBypass` を送信する。

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `set_node_group_enabled_with_undo` と `set_node_group_bypass_with_undo` は `apply_graph_mutation_with_undo`（`bridge.set_graph` 経由の `SwapCompiledGraph`）の呼び出しを廃止し、新設した `bridge.set_node_group_enabled` と `bridge.set_node_group_bypass` を呼び出して Undo 履歴（`push_graph_undo`）を記録する形式へ切り替える。
これは [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4289-L4330) の `set_graph_node_enabled_with_undo` と `set_graph_node_bypass_with_undo` と同じ構成である。

### 3. `bridge.set_bus_enabled` における出力ドライバ通知の追加

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2459-L2481) の `set_bus_enabled` で、対象出力バスの `dev.enabled = enabled` を更新した直後に、`#[cfg(all(unix, not(target_family = "wasm")))]` 環境下で `self.io_driver` が存在する場合に `let _ = driver.set_output_enabled(bus_idx as usize, enabled);` を呼び出す。
これにより、サイドバーからの出力バス有効化とノードエディタからの `set_graph_node_enabled`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4623-L4626)）で物理出力ストリームの開閉挙動を一致させる。

### 4. `compiled_graph` 経路における DCA グループゲイン適用とサンプル単位スムージング

[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs) の `AudioGraph::process_block` 内 `compiled_graph` 経路で、`self.groups` の各グループゲインをブロック先頭でサンプル数 `n` 分だけ事前に評価するか、サンプル単位で `next_sample()` を進めながら適用する。
具体的には、入力ループで DCA グループに属する入力の `post_l` と `post_r` に対してサンプル単位の `group_gain` を乗算して `input.compiled_scratch[f]` へ書き込み、AFL モニタ合算へもそのまま `post_l` と `post_r` を使用する。
また、出力バスループでもブロック末尾の `gr.gain.current` ではなくサンプル `f` に対応する `group_gain` を `bus.master_gain.next_sample()` に乗算し、DCA グループと出力グループの両方でクリックノイズのないサンプル単位の連続変化を実現する。

なお、`self.groups` の `gain.next_sample()` は入力側と出力側で二重に進めないよう、ブロック内で各グループにつき 1 回だけ `n` サンプル分を進める。
サンプル単位の値を一時バッファ（上限 `MAX_BUFFER_FRAMES` の事前確保領域へ格納）で共有することで、入力ループと出力ループの両方が同一のサンプル列を参照できるようにする。

### 5. `ApplySnapshot` と `ClearDuckingRules` のライブ状態同期

[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1368-L1410) の `EngineCommand::ApplySnapshot(snapshot)` で、既存の `inputs` と `buses` の一部更新に加えて以下を同期する。

- **`self.groups` の更新**: `snapshot.groups` に一致する `GraphGroup` の `enabled`、`muted`、`solo`、`monitor`、`master_gain_linear` を更新し、`gain.set_target(if g.enabled && !g.muted { linear } else { 0.0 }, ramp)` を設定する。
- **グループ所属 `group_idx` の更新**: `snapshot.inputs` と `snapshot.buses` の `group_id` から `self.groups` 内の添字を再解決し、`input.group_idx` と `bus.group_idx` を更新する。
- **`input.sends` の更新**: `snapshot.inputs` の `sends` に合わせて `input.sends` の `tap` と `gain.set_target(db_to_linear(s.level_db), ramp)` を更新する。
- **`bus.master_gain_linear` の更新**: `bus.master_gain_linear = db_to_linear(snap_bus.gain_db_or_zero())` を同時に更新し、後続の `SetBusMute { muted: false }` で旧ゲインへ戻る問題を解消する。

さらに、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `CompiledAudioGraph` に `pub fn clear_ducking_rules(&mut self)` を追加し、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1537-L1539) の `EngineCommand::ClearDuckingRules` で `self.ducking_rules.clear()` とともに `cg.clear_ducking_rules()` を呼び出す。

## 実装しないこと

- [コードベース調査報告](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md) の第 2 部で挙がった別件（`AttachedClient` モードの IPC 送信漏れ、`bridge.config` と `runtime.config` の不整合、`BinauralPanner` 状態リセット漏れ、32 チャンネル上限、セキュリティ指摘事項など）の修正。
- `AudioGraphConfig::validate_and_sort` の戻り値から `node_groups` を取り除く変更（`CompiledAudioGraph::compile` が `steps` のトポロジカル順構築にグループを含む順序を必要とするため）。
- `ApplySnapshot` における入力数、バス数、およびグループ数が増減する構造変更のリアルタイム再確保（要素数の増減は引き続き `rebuild_from_config` または `SwapCompiledGraph` で扱う）。

## 型とデータ構造

既存の型定義への新規フィールド追加はなく、以下のメソッドを追加する。

```rust
// crates/voxid/src/graph.rs
impl AudioGraphConfig {
    /// Validates and topologically sorts the graph, returning only concrete node IDs
    /// (excluding `node_groups`) in the exact order used by `CompiledAudioGraph::nodes`.
    pub fn sorted_node_ids(
        &self,
        inputs: &[InputDeviceConfig],
        outputs: &[OutputDeviceConfig],
    ) -> Result<Vec<String>, GraphValidationError>;
}

// crates/voxid/src/engine/compiled_graph.rs
impl CompiledAudioGraph {
    /// Clears all compiled ducking rules without releasing capacity.
    pub fn clear_ducking_rules(&mut self);
}

// crates/voxid-gui/src/bridge.rs
impl GuiEngineBridge {
    /// Updates a node group's `enabled` state with a lightweight audio command.
    pub fn set_node_group_enabled(&mut self, group_id: &str, enabled: bool) -> Result<(), EngineError>;

    /// Updates a node group's `bypass` state with a lightweight audio command.
    pub fn set_node_group_bypass(&mut self, group_id: &str, bypass: bool) -> Result<(), EngineError>;
}
```

また、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs) の `AudioGraph` には、オーディオスレッド上で `self.groups` のサンプル単位ゲインを保持するための事前確保済みスクラッチバッファ（例：`group_gain_scratch: Vec<Vec<f32>>`、`self.groups.len()` × `MAX_BUFFER_FRAMES` 相当）を必要に応じて保持し、リアルタイム処理中にヒープ確保を行わない。

## 不変条件

- `I1`: 任意の有効な `AudioGraphConfig`（`node_groups` が 0 件または 1 件以上）に対して、`sorted_node_ids()` の各添字 `i` の ID は `CompiledAudioGraph::compile` が生成する `nodes[i].id`、`build_graph_node_index_map` の返却値、および `resolve_graph_node_index` の返却値と完全に一致する。
- `I2`: `set_node_group_enabled_with_undo` および `set_node_group_bypass_with_undo` の実行時、オーディオエンジンへ送信されるコマンドは `EngineCommand::SetNodeGroupEnabled` または `SetNodeGroupBypass` のみであり、`SwapCompiledGraph` は送信されない。
- `I3`: 任意の出力バスインデックス `bus_idx` に対する `GuiEngineBridge::set_bus_enabled(ChannelId(OUTPUT_CHANNEL_ID_OFFSET + bus_idx), enabled)` は、`self.io_driver` が存在する場合に `driver.set_output_enabled(bus_idx as usize, enabled)` を呼び出す。
- `I4`: `compiled_graph` 経路の `AudioGraph::process_block` で DCA グループに属する入力および出力グループに属するバスを処理するとき、`group.gain` が `0.0` へランプまたは到達したブロックでは対象出力が無音化し、ランプ途中のブロックでは先頭サンプルから末尾サンプルにかけて単調かつ連続的に変化する。
- `I5`: `EngineCommand::ApplySnapshot(snapshot)` 実行後、`self.groups` の状態、`input.group_idx`、`bus.group_idx`、`input.sends` のゲイン目標値、および `bus.master_gain_linear` は `snapshot` と一致し、直後に `SetBusMute { muted: false }` を実行しても `bus.master_gain` の目標値は `snapshot` の `master_gain_db` に対応する線形値になる。
- `I6`: `EngineCommand::ClearDuckingRules` 実行後、`self.ducking_rules` と `self.compiled_graph.ducking_rules()` の両方が空になる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `node_groups` 2 件を含みトポロジカル順でグループ後ろに出力ノードがあるグラフで `resolve_graph_node_index` と `build_graph_node_index_map` を呼ぶ | グループを除外した `CompiledAudioGraph::nodes` の添字と一致し、最後のノードも範囲外にならない | `I1` |
| ノードエディタでグループの `ON`/`OFF` または `BYP` を切り替える | `SetNodeGroupEnabled` または `SetNodeGroupBypass` のみが発行され、`SwapCompiledGraph` は発行されず他出力の `graph_swap_fade` も発火しない | `I2` |
| `io_driver` 付きの `GuiEngineBridge` で `set_bus_enabled` を `false` から `true` へ呼ぶ | `driver.set_output_enabled(bus_idx, true)` が呼ばれる | `I3` |
| `compiled_graph` 有効状態で DCA グループを `enabled = false` または `gain_db = -120.0` にしてブロック処理する | 対象入力の `compiled_scratch` および出力がランプ後に `0.0` になり、出力グループ側もサンプル単位で連続減衰する | `I4` |
| `ApplySnapshot` で `bus.master_gain_db = -6.0` と `group` ゲインを変更した後に `SetBusMute { muted: false }` を送る | バスゲイン目標が `-6.0 dB` 相当の線形値へ戻り、旧スナップショット値へ戻らない | `I5` |
| ダッキングルールが登録された `compiled_graph` 有効状態へ `ClearDuckingRules` のみを送る | `self.ducking_rules` と `compiled_graph.ducking_rules()` の両方が空になり、以降のブロックでダッキング減衰が起きない | `I6` |

## 受けいれ条件

- `A1`: `node_groups` を含むグラフでノードの `enabled`、`bypass`、`param` を変更したとき、対象ノード自身のみが変化し、後続ノードや範囲外への誤操作が起きないことを単体および結合テストで確認する。
- `A2`: ノードエディタからグループの `ON`/`OFF` と `BYP` を操作したとき、`SwapCompiledGraph` が送信されず、他ノードおよび他出力の波形連続性が維持され、かつ Undo と Redo が機能することを確認する。
- `A3`: `GuiEngineBridge::set_bus_enabled` が `io_driver.set_output_enabled` を呼び出すことをテストで確認する。
- `A4`: `compiled_graph` 経路で DCA グループと出力グループのミュート、無効化、およびゲイン変更がサンプル単位のスムージングで出力に反映されることをテストで確認する。
- `A5`: `ApplySnapshot` と `ClearDuckingRules` の単体コマンド実行により、`groups`、`sends`、`master_gain_linear`、および `compiled_graph.ducking_rules()` が期待どおり更新および消去されることをテストで確認する。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0155_i<番号>_<内容>` および `adr0155_a<番号>_<内容>` とする。

- `crates/voxid/tests/adr0155_graph_index_and_live_ops.rs`（新規結合テスト）:
  - `adr0155_i1_a1_sorted_node_ids_excludes_groups_and_matches_compiled_nodes`: `node_groups` がトポロジカル順の途中に含まれるグラフで、`sorted_node_ids()`、`CompiledAudioGraph::compile` の `nodes` 順、および `build_graph_node_index_map` が完全に一致し、グループ後方の出力ノードに対する `SetGraphNodeEnabled` が正しいノードを切り替えることを検証する。
  - `adr0155_i4_a4_compiled_graph_applies_samplewise_dca_and_output_group_gain`: `compiled_graph` 有効状態で DCA グループと出力グループの `SetGroupMute` / `SetGroupGainDb` を実行し、DCA 配下入力がゼロへ収束することと出力グループのランプがサンプル単位で連続変化することを検証する。
  - `adr0155_i5_a5_apply_snapshot_syncs_groups_sends_and_master_gain_linear`: `ApplySnapshot` で `groups`、`sends`、`master_gain_db` を更新した直後に `SetBusMute { muted: false }` を送り、`master_gain_linear` やグループゲインが旧値に戻らないことを検証する。
  - `adr0155_i6_a5_clear_ducking_rules_clears_compiled_graph_rules`: `compiled_graph` 有効状態の `AudioGraph` に `ClearDuckingRules` 単体を送り、`compiled_graph.ducking_rules()` が空になることを検証する。
- [crates/voxid-gui/tests/adr0061_node_grouping.rs](../../crates/voxid-gui/tests/adr0061_node_grouping.rs) または新規 GUI テスト:
  - `adr0155_i2_a2_node_group_toggle_dispatches_lightweight_command_without_swap`: `set_node_group_enabled_with_undo` と `set_node_group_bypass_with_undo` が `SetNodeGroupEnabled` / `SetNodeGroupBypass` を送信し、`SwapCompiledGraph` を発生させないこと、および Undo/Redo で状態が戻ることを検証する。
  - `adr0155_i3_a3_set_bus_enabled_notifies_io_driver`: `GuiEngineBridge::set_bus_enabled` がモックまたはテスト用ドライバ状態の出力有効化経路と整合することを検証する。

## トレードオフ

`validate_and_sort` の戻り値自体を変更せず `sorted_node_ids()` を別メソッドとして切り出すことで、グループを含む実行ステップ順の構築と実ノードの添字解決を安全に分離できる。
一方で、今後はグラフノードの添字を扱う新規箇所を追加する際に `validate_and_sort` ではなく `sorted_node_ids()` を選ぶ規律が必要になるため、既存の `validate_and_sort` のドキュメントコメントにもグループが含まれる旨を明記する。

また、ノードグループの `ON`/`OFF` と `BYP` を `SetNodeGroupEnabled` / `SetNodeGroupBypass` へ切り替えることで、操作時の無音ディップと全ノード状態リセットを完全に解消できる。
その反面、`node_groups` のメンバー追加や削除など構造自体を変える操作では引き続き `bridge.set_graph`（`SwapCompiledGraph`）を用いる境界を維持する。

## 参考文献

- [コードベース全体監査およびグラフ `node_index` ズレによる出力無音・急変バグ調査](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md)
- [ADR 0061: ノードエディタのノードグループ化と入力アリティ](0061-node-editor-node-grouping-and-arity.md)
- [ADR 0088: 波形非停止原則（不必要な再コンパイルと再起動の禁止）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0109: サイドバーとノードエディタ間のデバイス有効状態同期](0109-sync-device-enabled-between-sidebar-and-node-editor.md)
- [ADR 0133: DSP ノード有効化・バイパス切替のクリックノイズ抑止クロスフェード](0133-click-free-dsp-node-enable-and-bypass-crossfade.md)
- [ADR 0134: 起動時マスターおよびバスのフェードインランプ](0134-startup-master-and-bus-fade-in-ramp.md)
- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs)
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs)
