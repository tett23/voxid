# ADR 0194: `in` または `out` を持たないエンドポイントノードグループ

Status: superseded [{"part":"文脈（13-14行目）および実装すること / 5. 左サイドバーの ChannelGroup との独立性（127-131行目：同一 device_id の複数 Input 分割を含む）","by":["docs/adr/0196-unify-endpoint-groups-and-conflict-resolution-ui.md"]},{"part":"実装すること / 3. エンドポイントグループの enabled 変更が ChannelGroup 同期を起こさない前提（100行目）","by":["docs/adr/0196-unify-endpoint-groups-and-conflict-resolution-ui.md"],"kind":"supplement"},{"part":"実装しないこと / InputEndpoint や OutputEndpoint と左サイドバーの ChannelGroup との自動双方向生成・同期禁止（141行目、ゲインフェーダー等の NodeGroupConfig 複製禁止は継続）","by":["docs/adr/0196-unify-endpoint-groups-and-conflict-resolution-ui.md"]}]

## 文脈

現行のノードエディタのノードグループ（`NodeGroupConfig`）は、[ADR 0091](0091-node-editor-empty-group-button.md) により「`1-in / 1-out` の中間 DSP ノードを縦一列に直列実行し、グループ自身が `in` と `out` の双方のポートを持つコンテナ」として定義されている。
この仕様はエフェクトチェインをまとめる用途には適合するが、キャンバス左端の複数の入力エンドポイント（`GraphNodeKind::Input`）をまとめる用途や、右端の複数の出力エンドポイント（`GraphNodeKind::Output`）をまとめる用途には適合しない。

その結果、利用者が複数のマイクや仮想入力を 1 つの入力グループ枠へ整理したり、複数の配信先やモニター出力を 1 つの出力グループ枠へ整理したりしようとしても、検証処理が `Input` と `Output` の所属を `IncompatibleGroupNodeArity` で拒否する。
仮に入力専用のグループを作れたとしても、グループ枠に入力に使わない `in` ポートが残る、あるいは出力専用のグループに不要な `out` ポートが残る状態では、配線可能な向きが直感と食い違う。

なお、左サイドバーの `Devices` タブにはデバイス単位でミキサーフェーダーやミュートを束ねる `ChannelGroup`（`VoxidConfig::groups`）がすでに存在する。
しかし、左サイドバーのグループはミキサー上のゲイン制御と DCA または出力バスの管理を担当しており、ノードエディタ上の視覚的な整理と信号トポロジの束ね方とは責務が異なる。

そこで本 ADR では、`NodeGroupConfig` の TOML スキーマに冗長な種別フラグを増やすことなく、所属ノードから導出されるグループ種別（`NodeGroupKind`）によって `InputEndpoint`（`in` なし、かつ `out` のみ）および `OutputEndpoint`（`in` のみ、かつ `out` なし）をサポートする設計を定める。
あわせて、既存の空グループ、直列 DSP グループ、ライブコマンド更新（[ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md) と [ADR 0158](0158-declarative-state-reconciler-architecture.md)）、ポータブルチェーン入出力（[ADR 0170](0170-portable-dsp-chain-toml-import-export.md)）、および左サイドバーの `ChannelGroup` との整合条件を規定する。

## 調査した事項

`.worktrees/adr-proposals`（コミット `b049cea`）の実装を調査し、以下の事実を確認した。

### 1. グラフ定義と検証およびマイグレーション（`crates/voxid/src/graph.rs`）

`NodeGroupConfig`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L32-L43)）は `id`、`name`、`node_ids`、`enabled`、`bypass`、および `position` のみを保持し、グループ種別や折りたたみ状態（`collapsed`）のフィールドを持たない。
`GraphNodeKind::ports`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L100-L118)）は `Input` を `(&[], &["out"])`、`Output` を `(&["in"], &[])`、`Splitter` を `(&["in"], &["out", "out_a", "out_b"])`、`Mixer` を `(&["in", "in_a", "in_b"], &["out"])`、残り 11 種の中間 DSP ノードを `(&["in"], &["out"])` として定義している。

ポート解決を担う `GROUP_PORTS`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L687)）および `endpoint_ports`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L803-L815)）は、すべてのグループ ID に対して無条件で `(&["in"], &["out"])` を返している。
さらに、`validate_and_sort`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L535-L666)）はエッジのポート検証（[589〜631 行目](../../crates/voxid/src/graph.rs#L589-L631)）を実行した後に `validate_node_groups`（[663 行目](../../crates/voxid/src/graph.rs#L663)）を呼び出す。

`validate_node_groups`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L817-L875)）は、各メンバーに対して `ins.len() != 1 || outs.len() != 1` の場合に `GraphValidationError::IncompatibleGroupNodeArity`（[832〜839 行目](../../crates/voxid/src/graph.rs#L832-L839)）を返し、グループ所属ノードを端点とするエッジが存在する場合に `GraphValidationError::GroupMemberDirectEdge`（[856〜872 行目](../../crates/voxid/src/graph.rs#L856-L872)）を返す。
また、`AudioGraphConfig::migrate_legacy_node_groups`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L353-L421)）は `has_input_member` または `has_member_edge` が真であるだけでグループから `GraphNodeKind::Input` ノードをすべて除外する（[391〜395 行目](../../crates/voxid/src/graph.rs#L391-L395)）ため、このまま `Input` グループを保存すると再読込時にメンバーが剥がれてしまう。

### 2. コンパイル済みグラフとライブ同期（`compiled_graph.rs` と `reconciler.rs`）

`CompiledAudioGraph::compile`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1368-L1406)）は `node_groups` ごとに `CompiledNodeGroup`（[1153〜1163 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1153-L1163)）を生成し、全メンバーの `enable_gain` を `1.0` に固定して `!enabled` を `wet_mix` へ畳み込む（[1374〜1388 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1374-L1388)）とともに、`CompiledNodeGroup` 自体の `enable_gain` も `1.0` に固定して `!group_cfg.enabled || group_cfg.bypass` を `wet_mix` へ畳み込んでいる（[1391〜1405 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1391-L1405)）。
同じ挙動は `effective_enable_bypass`（[41〜47 行目](../../crates/voxid/src/engine/compiled_graph.rs#L41-L47)）、`set_node_enabled`（[1636〜1657 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1636-L1657)）、`set_node_bypass`（[1660〜1681 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1660-L1681)）、`set_node_group_enabled`（[1689〜1701 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1689-L1701)）、および `set_node_group_bypass`（[1704〜1716 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1704-L1716)）にも存在する。

しかし、`fill_compiled_input_node`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L49-L101)）では `crossfade_wet_dry(dry, wet, w, g)`（[98 行目](../../crates/voxid/src/engine/compiled_graph.rs#L98)）の `dry` が生の入力音であるため、`effective_enable_bypass` が `enable_gain` を `1.0` にして `wet_mix` を `0.0` にすると無音化ではなく生入力の通過になる。
同様に、`GraphNodeKind::Output` 分岐（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L2098-L2121)）は `crossfade_wet_dry(dry, dry, w, g)`（[2114 行目](../../crates/voxid/src/engine/compiled_graph.rs#L2114)）で `w` を無視しており、`node.output_buffer` を `[0.0, 0.0]` で埋める（[2120 行目](../../crates/voxid/src/engine/compiled_graph.rs#L2120)）。

さらに、`process_block_with_routing` の `CompiledStep::Group`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1947-L2029)）は直列実行を前提とし、冒頭で `settled_bypass` の早期素通り判定（[1960〜1979 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1960-L1979)）を行ったあと、各メンバー実行後に `self.scratch` を直前メンバーの `output_buffer` で上書きする（[2001 行目](../../crates/voxid/src/engine/compiled_graph.rs#L2001)）。
そのため、現在のループのまま複数の `Input` を入れると先行入力が上書きされて最後の入力しか残らず、複数の `Output` を入れると 1 台目の出力後に `self.scratch` が `[0.0, 0.0]` で上書きされて 2 台目以降が無音になる。

一方、`EngineReconciler::diff`（[crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs#L42-L107)）では `normalize_endpoint_enabled`（[236〜282 行目](../../crates/voxid/src/engine/reconciler.rs#L236-L282)）が `config.inputs` や `config.outputs` とグラフの `Input` や `Output` ノードの `enabled` を同期し、`diff_graph`（[837〜850 行目](../../crates/voxid/src/engine/reconciler.rs#L837-L850)）が `SetNodeGroupEnabled` と `SetNodeGroupBypass` を `LiveCommands` として発行している。
構造変更判定 `requires_graph_or_topology_rebuild`（[crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs#L335-L408)）は `node_groups` の追加、削除、および `node_ids` の変更時にグラフ再コンパイル（`ReconcilePlan::Structural { requires_stream_rebuild: false, .. }`、[90〜96 行目](../../crates/voxid/src/engine/reconciler.rs#L90-L96)）を返し、グループ `enabled` と `bypass` のみの変更では `SwapCompiledGraph` を起こさない。

### 3. ポータブルチェーンとサイドバーグループ（`chain.rs` と `config.rs`）

`export_portable_chain`（[crates/voxid/src/chain.rs](../../crates/voxid/src/chain.rs#L905-L1049)）は `GraphNodeKind::Input` と `GraphNodeKind::Output` を `nodes` から除外して抽象 `slots` へ写像する（[990〜992 行目](../../crates/voxid/src/chain.rs#L990-L992)）一方、`source_graph.node_groups` をそのまま複製している（[1015〜1026 行目](../../crates/voxid/src/chain.rs#L1015-L1026)）。
そのため、エンドポイントノードを含むグループをそのまま出力すると `PortableNodeGroup::node_ids` に存在しないノード ID が残り、`parse_portable_chain` や `apply_portable_chain` から呼ばれる `validate_portable_chain` 内の `validate_and_sort`（[822 行目](../../crates/voxid/src/chain.rs#L822)）で失敗する。

左サイドバーのミキサーグループは [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1613-L1648) の `ChannelGroup` と `GroupKind`（`Dca`、`Link`、`Output`）で表現され、`VoxidConfig::groups`（[40 行目](../../crates/voxid/src/config.rs#L40)）に格納されている。
独立した `output_groups` フィールドは存在せず、入力側も出力側も同一の `groups` 配列内で `GroupKind` によって区別され、GUI 側では `next_unique_group_id_for_kind`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3483-L3496)）が種別ごとの ID と既定名を生成し、`set_group_gain_db`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4218-L4232)）がミキサーのグループゲイン更新を担い、エンジン側では `config_to_snapshot`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L71-L115)）が `GroupKind` に応じた入力チャンネルと出力バスとの紐づけを構築している。

### 4. ノードエディタ UI（`crates/voxid-gui/src/node_editor.rs`）

`render_node_editor_canvas` のグループ枠描画（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L3618-L3758)）は、すべてのグループ枠に対して `port-group-in-{id}`（[3730〜3742 行目](../../crates/voxid-gui/src/node_editor.rs#L3730-L3742)）と `port-group-out-{id}`（[3744〜3756 行目](../../crates/voxid-gui/src/node_editor.rs#L3744-L3756)）の両方を無条件で描画している。
また、グループヘッダ描画（[3721〜3728 行目](../../crates/voxid-gui/src/node_editor.rs#L3721-L3728)）は [ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md) により `show_bypass = false` を渡しており、グループ所属ノードカードは `in_group == true` のときポート行を省略し（[3778 行目](../../crates/voxid-gui/src/node_editor.rs#L3778)）カード上の `BYP` ボタンも非表示にしている（[3912 行目](../../crates/voxid-gui/src/node_editor.rs#L3912)）。

ドラッグドロップおよびエッジ処理では、`is_group_compatible_node_kind`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L445-L448)）と `find_drop_target_group_id_at`（[467〜565 行目](../../crates/voxid-gui/src/node_editor.rs#L467-L565)）が `1-in / 1-out` ノードのみを対象とし、`rewire_group_edges`（[296〜399 行目](../../crates/voxid-gui/src/node_editor.rs#L296-L399)）は複数の外部入力先（[345 行目](../../crates/voxid-gui/src/node_editor.rs#L345)）および複数の外部出力元（[354 行目](../../crates/voxid-gui/src/node_editor.rs#L354)）を拒否している。
さらに、`apply_auto_align_layout`（[1540〜1915 行目](../../crates/voxid-gui/src/node_editor.rs#L1540-L1915)）はすべてのグループを `mid_ids`（[1562〜1564 行目](../../crates/voxid-gui/src/node_editor.rs#L1562-L1564)）に入れて中央列（列 `1..=max_mid_col`）へ配置しており、`Input` の列 `0` や `Output` の右端列 `output_col` には配置しない。

## 実装すること

### 1. メンバーから導出するグループ種別（`NodeGroupKind`）と厳格な混在禁止規則

`NodeGroupConfig` の永続化フィールドは増やさず、所属ノードの構成から `NodeGroupKind` を純粋関数で導出する。
冗長な手動フラグを `config.toml` へ持たせないため、既存の `config.toml` は変更なしでデシリアライズでき、メンバーと種別の不整合も構造上発生しない。

`NodeGroupKind` の 4 つのバリアントと公開ポート、および許容メンバーは次の表のとおり定める。

| `NodeGroupKind` | メンバー条件 | 公開ポート `(in, out)` | 内部実行モデル |
| --- | --- | --- | --- |
| `Empty` | `node_ids` が空 | `(&["in"], &["out"])` | 空素通り（[ADR 0091](0091-node-editor-empty-group-button.md) および [ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md) と同一） |
| `Series` | 全メンバーが `1-in / 1-out` DSP ノード | `(&["in"], &["out"])` | 上から下への縦積み直列実行 |
| `InputEndpoint` | 全メンバーが `GraphNodeKind::Input` | `(&[], &["out"])` | 並列合算して `out` のみ出力 |
| `OutputEndpoint` | 全メンバーが `GraphNodeKind::Output` | `(&["in"], &[])` | `in` のみの入力を全メンバーへ並列分配 |

グループ内の混在は一切許可せず、同一グループ内は単一のカテゴリに揃える。
具体的には、`Input`、`Output`、および `1-in / 1-out` DSP の異なるカテゴリを混在させた場合は `GraphValidationError::MixedGroupNodeKinds` で拒否し、`Splitter` または `Mixer` を含めた場合は従来どおり `GraphValidationError::IncompatibleGroupNodeArity` で拒否する。

### 2. グラフ検証とマイグレーションおよびポータブルチェーンの更新

`AudioGraphConfig::validate_and_sort` では、エッジ検証よりも前にグループの存在参照、arity、および同種性を検証して `group_kinds: BTreeMap<&str, NodeGroupKind>` を構築する。
`endpoint_ports` はこの `group_kinds` を参照して `NodeGroupKind::ports()` を返すため、`validate_port_ref`（[1087〜1128 行目](../../crates/voxid/src/graph.rs#L1087-L1128)）の分岐に従い、`InputEndpoint` への `to.port == "in"` または未定義ポート、および `OutputEndpoint` からの `from.port == "out"` または未定義ポートは `UnknownPortReference` として拒否され、既知の逆方向ポート（`InputEndpoint` への `to.port == "out"` および `OutputEndpoint` からの `from.port == "in"`）は `InvalidPortDirection` として拒否される。

[ADR 0095](0095-migrate-legacy-adr0061-input-node-groups.md) で導入された `AudioGraphConfig::migrate_legacy_node_groups` は、すでに [ADR 0194](0194-endpoint-node-groups-without-in-or-out.md) 形式である純粋な `InputEndpoint` グループを破壊しないよう判定条件を精密化する。
具体的には、`has_member_edge`（メンバーに直接エッジがある旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) 形式）または `has_input_member && has_non_input_member`（旧形式の `Input` と DSP の混在グループ）に該当する場合のみマイグレーションを実行し、純粋な `Input` のみのグループでメンバー直接エッジがない場合はそのまま保持する。

ポータブルチェーン（`crates/voxid/src/chain.rs`）の入出力については次の 3 点を定める。

- **検証時のスロット ID グループ拒否**: `validate_portable_chain`（[649〜860 行目](../../crates/voxid/src/chain.rs#L649-L860)）は、`validate_and_sort` がエンドポイントグループを許可するようになった後も、`preset.node_groups[*].node_ids` に `slots.inputs` または `slots.outputs` のスロット ID が含まれる場合は引き続き `ChainImportError::InvalidTopology` として明示的に拒否する。
- **エクスポート時の展開と重複排除**: `export_portable_chain`（[905〜1049 行目](../../crates/voxid/src/chain.rs#L905-L1049)）では、ハードウェア非依存の抽象スロットへ写像される `InputEndpoint` グループおよび `OutputEndpoint` グループを `PortableChainPreset::node_groups` に含めない。代わりに、`InputEndpoint` グループの `out` ポートを起点とするエッジを所属 `Input` ノードに対応する各抽象入力スロットからのエッジへ、`OutputEndpoint` グループの `in` ポートを終点とするエッジを所属 `Output` ノードに対応する各抽象出力スロットへのエッジへ展開する（両端がエンドポイントグループである `InputEndpoint -> OutputEndpoint` エッジは双方の `node_ids` の直積に展開する）。展開後の `PortableChainEdge` 列は、`apply_portable_chain`（[1295〜1322 行目](../../crates/voxid/src/chain.rs#L1295-L1322)）と同じく `(from, to)` の `PortablePortRef` ペアをキーにして先着順で重複排除する。
- **インポート時の既存エンドポイント接続規則**: `apply_portable_chain` の `ChainApplyMode::InsertIntoCurrent`（[1188〜1242 行目](../../crates/voxid/src/chain.rs#L1188-L1242)）では、既存ノードの再利用検索対象を「いずれの `node_groups` にも属さない非グループノード」に限定し、対象デバイスの既存 `Input` または `Output` ノードがすべてエンドポイントグループに所属している場合は既存グループポートへ接続せず、新しい非グループの `Input` または `Output` ノードを追加して配線する（`GroupMemberDirectEdge` 違反と他メンバーへの意図しない信号混入を防ぐため）。

### 3. エンドポイントグループの `enabled`、`bypass`、および音声実行仕様

`InputEndpoint` グループおよび `OutputEndpoint` グループにおける `enabled` トグルは、個別デバイスの `enabled` を上書きせず、グループ境界におけるマスターゲート（ミュート）として機能させる。
この設計により、グループ全体の `ON` または `OFF` を切り替えても [ADR 0109](0109-sync-device-enabled-between-sidebar-and-node-editor.md) のデバイス同期や `io_driver` のストリーム開閉を誘発せず、[ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md) と [ADR 0158](0158-declarative-state-reconciler-architecture.md) に従った `SetNodeGroupEnabled` によるクリックレスな `LiveCommands` 更新を維持できる。

具体的な `CompiledAudioGraph` の処理は次のとおり定める。

- **グループ種別の保持と `compile` 時の初期ゲイン**: `CompiledNodeGroup` に `kind: NodeGroupKind` を、また `CompiledNode` に所属グループ種別 `group_kind: Option<NodeGroupKind>` を追加し、`CompiledAudioGraph::compile`（[1374〜1405 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1374-L1405)）で初期化する。`compile` では、`Series` メンバーは従来どおり `enable_gain = 1.0`・`wet_mix = if !enabled || bypass { 0.0 } else { 1.0 }` とする一方、`InputEndpoint` および `OutputEndpoint` メンバーは単体ノードと同じく `enable_gain = if node.enabled { 1.0 } else { 0.0 }`、`wet_mix = if node.bypass { 0.0 } else { 1.0 }` で初期化する。同様に `CompiledNodeGroup` 自体も、`Empty` と `Series` は `enable_gain = 1.0`・`wet_mix = if !enabled || bypass { 0.0 } else { 1.0 }`、`InputEndpoint` と `OutputEndpoint` は `enable_gain = if group_cfg.enabled { 1.0 } else { 0.0 }`、`wet_mix = 1.0` で初期化する。
- **個別メンバーの `enabled` / `bypass` 評価とライブ更新**: `effective_enable_bypass`（[41〜47 行目](../../crates/voxid/src/engine/compiled_graph.rs#L41-L47)）は `node.group_kind == Some(NodeGroupKind::Series)` のときのみ `(true, !node.enabled || node.bypass)` を返し、`InputEndpoint`・`OutputEndpoint` メンバーおよび非グループノードでは `(node.enabled, node.bypass)` を返す。`set_node_enabled`（[1636〜1657 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1636-L1657)）および `set_node_bypass`（[1665〜1681 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1665-L1681)）も `node.group_kind == Some(NodeGroupKind::Series)` のときのみ `OFF` を `wet_mix` バイパスへ畳み込み、`InputEndpoint`・`OutputEndpoint` メンバーでは非グループノード側の分岐（`enable_gain` と `wet_mix` の独立ランプ）を実行して `set_node_bypass` が `enable_gain` を `1.0` で上書きしないようにする。
- **グループ `enabled` / `bypass` のライブ更新**: `set_node_group_enabled`（[1689〜1701 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1689-L1701)）では、`group.kind` が `InputEndpoint` または `OutputEndpoint` のときに `group.wet_mix` ではなく `group.enable_gain` を `if enabled { 1.0 } else { 0.0 }` へ `group.ramp_samples` でランプし、`!enabled` 時に `group.needs_state_reset = true`（`enabled` 時は `false`）を設定する。一方、`set_node_group_bypass`（[1704〜1716 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1704-L1716)）では、`InputEndpoint` と `OutputEndpoint` に対して `group.bypass` の保持値のみを更新し、`group.enable_gain` と `group.wet_mix` を変更しない。
- **`CompiledStep::Group` 内の分岐順序と実行モデル**: `CompiledStep::Group`（[1947〜2029 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1947-L2029)）では、既存の `settled_bypass` 早期素通り判定（[1960〜1979 行目](../../crates/voxid/src/engine/compiled_graph.rs#L1960-L1979)）よりも前に `self.node_groups[g_idx].kind` で分岐し、`InputEndpoint` と `OutputEndpoint` を専用パスへ送る。`InputEndpoint` では `input_sources` を参照せず、全メンバーの `Input` ノードを並列に処理して `group.output_buffer` へ合算したあと `group.enable_gain` をサンプル単位で乗算する（`enabled == false` のランプ完了時は `[0.0, 0.0]` を出力する）。`OutputEndpoint` では `input_sources` を `self.scratch` へ合算し、`group.enable_gain` をサンプル単位で `self.scratch` へ乗算したうえで全メンバーの `Output` ノードへ同じ `self.scratch` を読み取り専用で渡して物理出力へ加算する（メンバーの `output_buffer` で `self.scratch` を上書きしない）。
- **`bypass` の UI 表示と後方互換**: [ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md) と同じく全種別のグループ枠ヘッダに `BYP` ボタンを表示せず、`InputEndpoint` と `OutputEndpoint` では `CompiledNodeGroup::bypass` を音声処理上で参照しない（`NodeGroupConfig::bypass` フィールドは後方互換のため `#[serde(default)]` で維持する）。

### 4. ノードエディタ UI のポート描画、配線、ドロップ、および Auto Align

グループ枠の描画（`render_node_editor_canvas`）では、`NodeGroupKind::ports()` に基づき `InputEndpoint` には `port-group-out-{id}` のみを、`OutputEndpoint` には `port-group-in-{id}` のみを、`Empty` および `Series` には双方を描画する。
エッジ描画（`GraphRenderCache::build`）およびグループ内カードのポート行省略（`in_group == true`）は従来のグループポート接続モデルをそのまま用いるため、外部エッジは `InputEndpoint` の単一 `out` ポートまたは `OutputEndpoint` の単一 `in` ポートへ自然に配線される。

グループ作成（`create_node_group_from_selection`）とドロップ挿入（`insert_node_into_group`）の `rewire_group_edges` は、グループの種別に応じて配線制約を切り替える。
`InputEndpoint` の構築や追加では複数メンバーから外部へ出ていたエッジをすべて `group.out -> target` へ統合して重複排除する一方で、すでに外部入力エッジが存在する空グループへの `Input` ドロップは拒否する。
対称的に、`OutputEndpoint` の構築や追加では複数メンバーへ入っていた外部エッジをすべて `source -> group.in` へ統合して重複排除する一方で、すでに外部出力エッジが存在する空グループへの `Output` ドロップは拒否する。

ドラッグ中のドロップ判定と拒否フィードバックでは、従来の `find_drop_target_group_id_at`（[467〜565 行目](../../crates/voxid-gui/src/node_editor.rs#L467-L565)）の本体を `Option<DropTargetEvaluation>` を返す `evaluate_drop_target_group_at` として切り出し（`find_drop_target_group_id_at` は互換ラッパーとして `Compatible(id)` のみ `Some(id)` を返す）、空グループへ `Input` または `Output` をドロップしたとき互換な外部エッジがなければ該当種別へ特化させ、すでにメンバーを持つ異種グループ、非互換エッジを持つ空グループ、または `Splitter` や `Mixer` に対してドラッグしたときは `Incompatible { group_id, reason }` を返す。
`render_node_editor_canvas`（[3604〜3633 行目](../../crates/voxid-gui/src/node_editor.rs#L3604-L3633)）は `evaluate_drop_target_group_at` の結果を `group_frame_border_color`（[591〜607 行目](../../crates/voxid-gui/src/node_editor.rs#L591-L607)）へ渡し、`Compatible` 時は `ACCENT_GREEN`、`Incompatible` 時は `ACCENT_RED` でホバー枠を描画する。
そのまま非互換なグループ枠上でマウスを離したときは、`handle_node_canvas_mouse_up`（[2469〜2521 行目](../../crates/voxid-gui/src/node_editor.rs#L2469-L2521)）が `evaluate_drop_target_group_at` の `Incompatible { reason, .. }` を受けて `commit_graph_drop_mutation(prev, curr, Err(reason))`（[2294〜2334 行目](../../crates/voxid-gui/src/node_editor.rs#L2294-L2334)）を呼び出し、`node_groups` と `edges` を一切変更せずドラッグ開始前の `prev` 座標スナップショットへロールバックしたうえで `self.last_error = Some(reason)` を設定する。
また、メンバー削除または `Delete` で最後のメンバーが外れたときは、[ADR 0091](0091-node-editor-empty-group-button.md) と同じくグループ枠を `Empty` として保持する。

`apply_auto_align_layout` では、`InputEndpoint` グループを `mid_ids` から除外して左端列（列 `0`、単独の `Input` ノードと同列）へ配置し、`OutputEndpoint` グループを右端列（列 `output_col`、単独の `Output` ノードと同列）へ配置する。
`Empty` および `Series` グループは従来どおりトポロジカル深さに従って中間列（列 `1..=max_mid_col`）へ配置する。

### 5. 左サイドバーの `ChannelGroup` との独立性

左サイドバーの `VoxidConfig::groups`（`ChannelGroup`、`GroupKind::{Dca, Link, Output}`）とグラフ上の `AudioGraphConfig::node_groups`（`NodeGroupConfig`）は、引き続き互いに独立した機構として維持する。
すなわち、キャンバス上で `InputEndpoint` または `OutputEndpoint` の `NodeGroupConfig` を作成、変更、または削除しても `VoxidConfig::groups` は自動生成も同期もせず、逆にサイドバーの `ChannelGroup` 操作も `node_groups` を変更しない。
両者を分離することで、同一 `device_id` を指す複数の `Input` グラフノードを別々の視覚グループへ分けたり、ミキサー上の DCA フェーダー構成と独立にキャンバス上の配線整理を行ったりできる。

### 6. 既存 ADR の部分置換記録

本 ADR が採択（`accepted`）される時点では、[ADR 0091](0091-node-editor-empty-group-button.md) の「`Input` と `Output` のグループ所属禁止」および [ADR 0095](0095-migrate-legacy-adr0061-input-node-groups.md) の「`validate_and_sort` による単独 `Input` 所属拒否」を本 ADR で部分置換（`superseded`）する記録を行う。

## 実装しないこと

- グループ枠を折りたたんで内部メンバーカードを隠し、グループ内エッジとメンバー個別ポートを切り替える折りたたみ（collapse/expand）機能（[ADR 0091](0091-node-editor-empty-group-button.md) と同じく非対応を継続する）。
- `NodeGroupConfig` への手動 `kind` フィールド追加や、1 つのグループ内への `Input`、`Output`、および `1-in / 1-out` DSP ノードの混在許可。
- `InputEndpoint` や `OutputEndpoint` と左サイドバーの `ChannelGroup`（`VoxidConfig::groups`）との自動双方向生成やゲインフェーダー統合。
- ポータブルチェーン（`*.voxid-chain.toml`）の `node_groups` へのエンドポイントグループ構造（スロット ID 所属グループ）の保存およびインポート。

## 型とデータ構造

`NodeGroupConfig` のフィールド定義は変更しない。
`crates/voxid/src/graph.rs` に導出種別 `NodeGroupKind` と分類関数、および混在エラーバリアントを追加する。

```rust
/// Derived behavioral and port-exposure kind of a [`NodeGroupConfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeGroupKind {
    Empty,
    Series,
    InputEndpoint,
    OutputEndpoint,
}

impl NodeGroupKind {
    /// Returns `(input_ports, output_ports)` exposed by a group of this kind.
    #[must_use]
    pub const fn ports(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            Self::Empty | Self::Series => (&["in"], &["out"]),
            Self::InputEndpoint => (&[], &["out"]),
            Self::OutputEndpoint => (&["in"], &[]),
        }
    }
}

/// Classifies `group` strictly from its members in `node_map`, rejecting
/// missing member references (`UnknownGroupNodeReference`), incompatible arities
/// (`Splitter`/`Mixer` -> `IncompatibleGroupNodeArity`), and mixed node
/// categories (`MixedGroupNodeKinds`).
pub fn classify_node_group(
    group: &NodeGroupConfig,
    node_map: &BTreeMap<&str, &GraphNodeConfig>,
) -> Result<NodeGroupKind, GraphValidationError>;

pub enum GraphValidationError {
    // 既存バリアント...
    MixedGroupNodeKinds {
        group_id: String,
        node_id: String,
    },
}
```

`crates/voxid/src/engine/compiled_graph.rs` の内部構造体 `CompiledNodeGroup` には `kind: NodeGroupKind` を、`CompiledNode` には `group_kind: Option<NodeGroupKind>` をそれぞれ追加する。
さらに、`crates/voxid-gui/src/node_editor.rs` にはドロップ互換性と非互換理由を返す判定型 `DropTargetEvaluation` と評価関数 `evaluate_drop_target_group_at` を追加し、`group_frame_border_color` および `handle_node_canvas_mouse_up` がその判定結果を消費する。

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
enum DropTargetEvaluation {
    Compatible(String),
    Incompatible { group_id: String, reason: String },
}

fn evaluate_drop_target_group_at(
    graph: &AudioGraphConfig,
    prev_graph: Option<&AudioGraphConfig>,
    node_id: &str,
    pointer_world: Option<(f32, f32)>,
    zoom: f32,
) -> Option<DropTargetEvaluation>;
```

## 不変条件

- `I1`: 任意の `NodeGroupConfig` に対し、`classify_node_group` は `node_ids` が空なら `Empty`、すべて `Input` なら `InputEndpoint`、すべて `Output` なら `OutputEndpoint`、すべて `1-in / 1-out` DSP なら `Series` を返し、`node_map` に存在しない `node_id` を含む場合は `UnknownGroupNodeReference`、異なるカテゴリの混在には `MixedGroupNodeKinds`、`Splitter` または `Mixer` には `IncompatibleGroupNodeArity` を返す。
- `I2`: `AudioGraphConfig::validate_and_sort` は `validate_port_ref`（[1087〜1128 行目](../../crates/voxid/src/graph.rs#L1087-L1128)）に従い、`InputEndpoint` への入力エッジのうち `to.port == "in"` または未定義ポート、および `OutputEndpoint` からの出力エッジのうち `from.port == "out"` または未定義ポートを `UnknownPortReference` として拒否し、既知の逆方向ポート（`InputEndpoint` への `to.port == "out"` および `OutputEndpoint` からの `from.port == "in"`）を `InvalidPortDirection` として拒否する。
- `I3`: `AudioGraphConfig::migrate_legacy_node_groups` はメンバー直接エッジを持たない有効な `InputEndpoint` グループに対して何も変更せず `false` を返し、旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) 形式の直接エッジ付きグループまたは `Input` と DSP の混在グループのみを変換する。
- `I4`: `CompiledAudioGraph::process_block` は `InputEndpoint` グループの `enabled == true` 時に全有効メンバーの入力を並列合算して出力し、`enabled == false` のランプ完了後に `[0.0, 0.0]` を出力する一方、`OutputEndpoint` グループの `enabled == true` 時は `in` への入力を全有効メンバーの出力バスへ並列分配し、`enabled == false` のランプ完了後はメンバーの出力バスへ加算しない。
- `I5`: `EngineReconciler::diff` は `InputEndpoint` および `OutputEndpoint` グループの `enabled` 変更のみを含む差分に対して `ReconcilePlan::LiveCommands`（`SetNodeGroupEnabled` のみ、`SwapCompiledGraph` および `input_driver_toggles` と `output_driver_toggles` なし）を返す。
- `I6`: GUI のグループ描画は `InputEndpoint` に `port-group-out-{id}` のみ、`OutputEndpoint` に `port-group-in-{id}` のみを描画し、非互換なグループ枠へのドロップ時は `node_groups` と `edges` を変更せず `last_error` へ通知し、`apply_auto_align_layout` は `InputEndpoint` を列 `0`、`OutputEndpoint` を `output_col` へ配置する。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空グループ `node_ids = []` の `classify_node_group` と描画 | `Empty` と判定され、`port-group-in-*` と `port-group-out-*` の双方が描画される | I1, I6 |
| `Input` 2 つを含むグループと `grp.out -> gain.in` エッジ | `InputEndpoint` と判定され、検証を通過し、両入力の合算信号が `gain` へ届く | I1, I4 |
| `InputEndpoint` グループへ `src.out -> grp.in` を接続して検証 | `UnknownPortReference { node_id: grp, port: "in" }` で拒否される | I2 |
| `InputEndpoint` グループへ `src.out -> grp.out` を接続して検証 | `InvalidPortDirection { node_id: grp, port: "out", expected: Input }` で拒否される | I2 |
| `OutputEndpoint` グループへ `grp.out -> dst.in` を接続して検証 | `UnknownPortReference { node_id: grp, port: "out" }` で拒否される | I2 |
| `OutputEndpoint` グループへ `grp.in -> dst.in` を接続して検証 | `InvalidPortDirection { node_id: grp, port: "in", expected: Output }` で拒否される | I2 |
| `Input` と `GainPan` を同一グループへ入れて検証 | `MixedGroupNodeKinds` で拒否される | I1 |
| 直接エッジのない `InputEndpoint` グループに `migrate_legacy_node_groups` を実行 | 変更せず `false` を返し、`Input` メンバーが保持される | I3 |
| `InputEndpoint` グループを `enabled = false` へ変更 | `LiveCommands(SetNodeGroupEnabled)` のみが発行され、ランプ後に無音化し個別 `config.inputs[*].enabled` は変わらない | I4, I5 |
| `OutputEndpoint` グループに `Output` 2 台を接続し `enabled = true` で実行 | 同一の `in` 信号が両方の出力バスへ加算される | I4 |
| `GainPan` を `InputEndpoint` 枠へドロップ、または `Input` を入力エッジ付き空グループへドロップ | 枠を `ACCENT_RED` 表示し、ドロップ後にグループ構成とエッジを変えず座標を戻して `last_error` を設定する | I6 |
| `InputEndpoint`、`Series`、および `OutputEndpoint` を持つグラフで `Auto Align` | 左列（列 0）に `InputEndpoint`、中央列に `Series`、右列に `OutputEndpoint` が重なりなく並ぶ | I6 |

## 受けいれ条件

- `A1`: `crates/voxid` のテストで、`InputEndpoint` と `OutputEndpoint` の検証、無効ポート方向への配線拒否、混在拒否、`migrate_legacy_node_groups` の非破壊保持、および `export_portable_chain` のスロット展開が検証される。
- `A2`: `crates/voxid` のエンジンテストで、`InputEndpoint` の並列合算とグループ `OFF` ミュート、`OutputEndpoint` の並列分配とグループ `OFF` ミュート、メンバー単体 `OFF` の独立動作、および `EngineReconciler::diff` の `LiveCommands` 判定がゼロアロケーションで検証される。
- `A3`: `crates/voxid-gui` のテストで、`port-group-in-*` と `port-group-out-*` の種別ごとの表示出し分け、選択からのエンドポイントグループ作成、空グループへのドロップによる特化、非互換ドロップ時の拒否フィードバックと無破壊ロールバック、および `Auto Align` の列配置が検証される。
- `A4`: `docs/specifications.md` ならびに採択時の [ADR 0091](0091-node-editor-empty-group-button.md) と [ADR 0095](0095-migrate-legacy-adr0061-input-node-groups.md) のステータス行を更新し、`cargo test -p voxid -p voxid-gui` がパスする。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0194_i<番号>_<内容>` 形式で追加する。
また、既存テストの該当アサーションは本 ADR の実装時に本 ADR の仕様へ更新する。[adr0061_node_grouping.rs](../../crates/voxid/tests/adr0061_node_grouping.rs#L230-L255) および [adr0091_node_grouping.rs](../../crates/voxid/tests/adr0091_node_grouping.rs#L160-L188) では `Splitter` と `Mixer` の `IncompatibleGroupNodeArity` 拒否を維持したまま `Input` と `Output` 単体所属ケースのみを本 ADR の許容仕様へ更新し、混在グループ（`in-in-4` と `n-gate`）を検証している [adr0095_legacy_group_migration.rs](../../crates/voxid/tests/adr0095_legacy_group_migration.rs#L84-L116) のアサーションは `IncompatibleGroupNodeArity` から `MixedGroupNodeKinds` へ更新する。

- `crates/voxid/tests/adr0194_endpoint_node_groups.rs`:
  - `adr0194_i1_i2_a1_classifies_endpoint_groups_and_rejects_invalid_ports_and_mixing`: `Empty`、`Series`、`InputEndpoint`、`OutputEndpoint` の分類、存在しない `node_id` 参照の `UnknownGroupNodeReference` 拒否、混在の `MixedGroupNodeKinds` 拒否、`Splitter` と `Mixer` の `IncompatibleGroupNodeArity` 拒否、ならびに `InputEndpoint` と `OutputEndpoint` に対する `UnknownPortReference` および `InvalidPortDirection` 拒否を検証する。
  - `adr0194_i3_a1_migration_preserves_adr0194_input_groups_and_exports_slots`: 直接エッジのない `InputEndpoint` グループを `migrate_legacy_node_groups` が保持すること、旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) 形式のみを引き続き変換すること、および `export_portable_chain` がエンドポイントグループをスロットエッジへ展開することを検証する。
  - `adr0194_i4_a2_compiled_endpoint_groups_process_parallel_and_mute_on_off`: `InputEndpoint` 2 入力の合算とグループ `OFF` 無音化、`OutputEndpoint` 2 出力への並列分配とグループ `OFF` 無音化、およびメンバー単体 `OFF` の独立ミュートを検証する。
  - `adr0194_i5_a2_reconciler_emits_live_commands_for_endpoint_group_toggle`: `InputEndpoint` および `OutputEndpoint` の `enabled` 変更時に `EngineReconciler::diff` が `LiveCommands(SetNodeGroupEnabled)` のみを返すことを検証する。
- `crates/voxid-gui/tests/` または `crates/voxid-gui/src/node_editor.rs` 単体および GPUI テスト:
  - `adr0194_i6_a3_renders_unidirectional_group_ports_and_rejects_incompatible_drop`: `InputEndpoint` で `port-group-in-*` が描画されず `port-group-out-*` のみ描画されること、`OutputEndpoint` でその逆になること、空グループへの `Input` または `Output` ドロップによる特化、および非互換ドロップ時のロールバックと `last_error` 通知を検証する。
  - `adr0194_i6_a3_auto_align_places_endpoint_groups_in_outer_columns`: `InputEndpoint` が列 `0`、`Series` が中間列、`OutputEndpoint` が `output_col` へ重なりなく整列することを検証する。

## トレードオフ

- **導出による `NodeGroupKind` と TOML への明示 `kind` フィールド追加の比較**: 明示フィールドを `NodeGroupConfig` に保存する案では空グループに事前種別を付けられる一方、メンバー変更や外部編集で `kind` と `node_ids` が乖離するリスクと TOML スキーマ拡張のコストが生じる。
  メンバー構成からの純粋導出を採用することで既存の `config.toml` と完全な後方互換を保ち、状態不整合の余地をなくせる。
  空グループのまま `in` のみまたは `out` のみへ制限したい需要は少ないため、最初のノードをドロップした時点で特化する挙動で実用上十分である。
- **同種グループ限定の混在禁止と `Input` と DSP の混在許容の比較**: 1 つのグループへ `Input` と `1-in / 1-out` DSP を混在させる案（旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) 相当）は、複数の `Input` の並列合算と直列 DSP チェインの境界定義が曖昧になり、バイパスや `Auto Align` の列判定も複雑化する。
  グループを `InputEndpoint`、`Series`、および `OutputEndpoint` の単一種別に限定し、`InputEndpoint` グループと `Series` グループを 1 本のエッジでつなぐ構成に統一したほうが、検証、信号処理、およびレイアウトのすべてが単純で堅牢になる。
- **エンドポイントグループ `OFF` 時の無音化と自動バイパスの比較**: [ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md) は `Series` グループで `OFF` を素通りとしたが、`InputEndpoint` には素通り元の上流入力がなく、`OutputEndpoint` には素通り先の下流出力がない。
  そのため、エンドポイントグループに限り `OFF` をグループ出力または出力分配の無音ゲートとして定義し、個別デバイスの `enabled` と切り離すことで直感どおりの動作と [ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md) 準拠のライブ切替を両立した。

## 参考文献

- [ADR 0061: ノードエディタのノードグループ化と arity 検証および一括制御](0061-node-editor-node-grouping-and-arity.md)
- [ADR 0088: 設計原則：設定・エフェクト切替時の波形非停止（ゼロドロップアウト原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0091: ノードエディタの空グループ作成ボタンと縦積み直列実行およびグループ IN/OUT ポート](0091-node-editor-empty-group-button.md)
- [ADR 0095: 旧 ADR 0061 形式の Input 所属グループと直接エッジの読み込み時マイグレーション](0095-migrate-legacy-adr0061-input-node-groups.md)
- [ADR 0104: グループおよびグループ内ノードの OFF 自動バイパス化とグループ内 BYP ボタン削除](0104-node-group-off-bypasses-remove-byp-button.md)
- [ADR 0109: 左サイドバーとノードエディタの入出力デバイス ON/OFF 状態の双方向同期](0109-sync-device-enabled-between-sidebar-and-node-editor.md)
- [ADR 0155: グラフ node_index ズレ解消とグループおよびスナップショットのライブ更新整合化](0155-fix-graph-node-index-offset-and-group-live-ops.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [ADR 0170: ポータブル DSP チェーンプリセットの TOML エクスポート・インポート](0170-portable-dsp-chain-toml-import-export.md)
