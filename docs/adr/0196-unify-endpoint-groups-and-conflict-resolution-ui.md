# ADR 0196: エンドポイントグループの単一正本化と齟齬解消 UI

Status: proposed {"depends":["docs/adr/0100-enabled-only-waveform-excludes-muted-group.md","docs/adr/0109-sync-device-enabled-between-sidebar-and-node-editor.md","docs/adr/0155-fix-graph-node-index-offset-and-group-live-ops.md","docs/adr/0158-declarative-state-reconciler-architecture.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0194-endpoint-node-groups-without-in-or-out.md"]}

## 文脈

voxid の入出力グループは、左サイドバーの `ChannelGroup`（`VoxidConfig::groups`）、ノードエディタの `NodeGroupConfig`（`AudioGraphConfig::node_groups`）、および中央ペインの 2D 波形ビュー（`Enabled Only`）にまたがって表示および制御される。
[ADR 0194](0194-endpoint-node-groups-without-in-or-out.md) は `InputEndpoint` および `OutputEndpoint` のノードグループを導入した際、左サイドバーの `ChannelGroup` とノードエディタの `NodeGroupConfig` は責務が異なるという理由で両者を互いに独立かつ非同期とした。

しかし、この分離は利用者の期待および波形表示の仕様と衝突し、実運用中の設定ファイルで深刻な不整合を引き起こしている。
`Enabled Only` 波形リストは [ADR 0100](0100-enabled-only-waveform-excludes-muted-group.md) に従って `VoxidConfig::groups` の有効状態を参照するため、ノードエディタ上で出力グループや入力グループを `ON` にしても、左サイドバー側が `OFF` であれば波形が表示されない。
逆に、左サイドバー側でグループを変更してもノードエディタのグループ枠が追従せず、同一のグループ番号や ID が両側で衝突したり、同じ `"Group 4"` という名前が重複生成されたりする状態がサイレントに保存される。

そのため本 ADR では、`VoxidConfig::groups` をエンドポイントグループの唯一の正本（Single Source of Truth）として再定義し、左サイドバー、ノードエディタ、`Enabled Only` 波形リスト、およびオーディオエンジンが常に一致する単一更新経路を確立する。
あわせて、起動時や外部編集時に既存の不整合を検出した場合はサイレントに上書きせず、利用者が差分と波形への影響を確認して解消方針を選べる齟齬解消モーダル UI と、重複しない自動命名規則を定める。

## 調査した事項

`main`（`7d80546`）の実コードと設定ファイルを調査し、以下の事実を確認した。

### 1. [ADR 0194](0194-endpoint-node-groups-without-in-or-out.md) における意図的分離と現状の型構造

[ADR 0194](0194-endpoint-node-groups-without-in-or-out.md)（[13〜14 行目](0194-endpoint-node-groups-without-in-or-out.md#L13-L14)、[100 行目](0194-endpoint-node-groups-without-in-or-out.md#L100)、[127〜131 行目](0194-endpoint-node-groups-without-in-or-out.md#L127-L131)、および [141 行目](0194-endpoint-node-groups-without-in-or-out.md#L141)）は、「左サイドバーの `ChannelGroup` とノードエディタの `NodeGroupConfig` は責務が異なる」と位置づけ、両者の自動生成や同期を行わない設計を採用していた。
そのため、[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L21-L45) の `VoxidConfig` は `groups: Vec<ChannelGroup>`（41 行目）と `graph: Option<AudioGraphConfig>`（45 行目）を独立に保持している。

`ChannelGroup`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1732-L1752)）は `id`、`name`、`kind: GroupKind`（`Dca`、`Link`、`Output`、[1717〜1721 行目](../../crates/voxid/src/config.rs#L1717-L1721)）、`member_ids`、`enabled`、`gain_db`、`mute`、`solo`、`monitor`、および `collapsed` を保持する。
一方、[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L107-L118) の `NodeGroupConfig` は `id`、`name`、`node_ids`、`enabled`、`bypass`、および `position` を保持し、`classify_node_group`（[55〜101 行目](../../crates/voxid/src/graph.rs#L55-L101)）によって `NodeGroupKind`（`Empty`、`Series`、`InputEndpoint`、`OutputEndpoint`、[32〜37 行目](../../crates/voxid/src/graph.rs#L32-L37)）に分類される。

### 2. 実設定ファイル（[config.toml](../../config.toml)）で確認された 4 種類の不整合

[config.toml](../../config.toml#L140-L168) の `[[groups]]` と [config.toml](../../config.toml#L598-L641) の `[[graph.node_groups]]` を突き合わせた結果、以下の 4 件の齟齬と衝突が確認された。

| 対象 | 左サイドバー側（`[[groups]]`） | ノードエディタ側（`[[graph.node_groups]]`） | 発生している問題 |
| --- | --- | --- | --- |
| 出力グループ | `out-grp-1` (`"Out Group 1"`, `["out-3", "out-4"]`, `enabled = false`) | `grp-4` (`"Group 4"`, `["out-out-3", "out-out-4"]`, `enabled = true`) | `waveform_scope = "enabled_only"`（[674 行目](../../config.toml#L674)）時に `Virtual Out 1` と `Virtual Out 2` が波形に表示されない |
| マイク入力グループ | `grp-1` (`"Mic"`, `["in-4", "in-7"]`, `enabled = true`) | `grp-3` (`"Group 4"`, `["in-in-4", "in-in-7"]`, `enabled = false`) | 同一入力集合に対して ID、名前、および `enabled` が食い違い、さらに `grp-4` と名前 `"Group 4"` が重複する |
| BGM-SE グループ | `grp-2` (`"BGM-SE"`, `["in-5", "in-6", "se-queue-1"]`, `enabled = false`) | `grp-2` (`"BGM-SE"`, `node_ids = []`, `enabled = true`) | `in-in-5`、`in-in-6`、および `in-se-queue-1` が [233〜287 行目](../../config.toml#L233-L287) に存在するのに `node_ids` が空であり `enabled` も反転している |
| ID 衝突 | `grp-1` (`"Mic"`, `["in-4", "in-7"]`) | `grp-1` (`"Mic"`, `["node-comp-1", "node-gate-2", "node-ns-1", "node-eq-1", "node-vc-1", "node-vp-1"]`) | 入力チャンネルグループと中間 DSP の `Series` グループが同一の ID `"grp-1"` と名前 `"Mic"` を共有している |

### 3. 波形判定、検証、採番、および編集経路の分散

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L810-L821) の `is_group_effectively_enabled`（`g.enabled && !g.mute`）と `is_channel_effectively_enabled`、および [956〜978 行目](../../crates/voxid/src/ui_state/mod.rs#L956-L978) の `visible_waveform_channels` は、`VoxidShellState::groups` を参照して `WaveformScope::EnabledOnly` の対象を決定する。
そして、`sync_config_into_shell_state`（[crates/voxid-gui/src/bridge/mod.rs](../../crates/voxid-gui/src/bridge/mod.rs#L238-L272)）は `config.groups` のみを `VoxidShellState::groups` へ転記しており、`graph.node_groups` を参照しない。

設定検証の側では、`VoxidConfig::validate`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L3388-L3428)）および `check_mixer_state`（[3881〜3996 行目](../../crates/voxid/src/config.rs#L3881-L3996)）が `groups` 内の ID 重複のみを検査し、`AudioGraphConfig::validate_and_sort`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L627-L762)）が `nodes` と `node_groups` 内の ID 重複のみを検査しているため、`groups` と `node_groups` 間の ID 衝突、名称重複、およびエンドポイント対応の不一致を検出できない。

自動命名と ID 採番についても、`add_empty_group`（[crates/voxid-gui/src/node_editor/interaction.rs](../../crates/voxid-gui/src/node_editor/interaction.rs#L553-L583)）と `create_node_group_from_selection`（[585〜699 行目](../../crates/voxid-gui/src/node_editor/interaction.rs#L585-L699)）が `let group_num = graph.node_groups.len() + 1;`（565 行目、673 行目）で名前を組み立てているため、既存グループ数と末尾番号がずれたときに既存の `"Group 4"` と重複する。
さらに、`next_node_group_id`（[crates/voxid-gui/src/node_editor/layout.rs](../../crates/voxid-gui/src/node_editor/layout.rs#L679-L688)）は `graph.node_groups` のみを見て `grp-{n}` を採番し、`next_unique_group_id_for_kind`（[crates/voxid-gui/src/bridge/mixer.rs](../../crates/voxid-gui/src/bridge/mixer.rs#L70-L83)）は `self.config.groups` のみを見て `grp-{n}` と `out-grp-{n}` を採番しているため、両側で同じ ID が生成される。

編集経路も統一されていない。
左サイドバー側の `add_new_group`、`add_new_output_group`、`remove_group`、`assign_channel_group`、`reorder_channel`、`reorder_input_channel`、および `commit_inline_rename`（[crates/voxid-gui/src/app/channels.rs](../../crates/voxid-gui/src/app/channels.rs#L266-L502)）は `StateAction` を通さず `bridge.add_group`、`bridge.remove_group`、`bridge.rename_group`、`bridge.assign_device_group`、および `bridge.reorder_channel`（[crates/voxid-gui/src/bridge/mixer.rs](../../crates/voxid-gui/src/bridge/mixer.rs#L847-L1027)）を直接呼んでいる。
これに対し、`apply_group_enabled`（[channels.rs](../../crates/voxid-gui/src/app/channels.rs#L1349-L1356)）とノードエディタ側の `set_node_group_enabled_with_undo`（[interaction.rs](../../crates/voxid-gui/src/node_editor/interaction.rs#L734-L739)）は `StateAction`（[crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs#L14-L145)）経由で更新している。

### 4. モーダルおよびトップバー警告 UI の基盤

[ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) により、排他的なモーダル状態は `OverlayKind` と `OverlayState`（[crates/voxid-gui/src/app/state.rs](../../crates/voxid-gui/src/app/state.rs#L14-L86)）および `overlay_state.rs`（[crates/voxid-gui/src/app/overlay_state.rs](../../crates/voxid-gui/src/app/overlay_state.rs#L9-L76)）で管理される。
すべてのモーダル枠は `.occlude()` と全イベント遮断を備えた `ModalFrame`（[crates/voxid-gui/src/ui/overlay.rs](../../crates/voxid-gui/src/ui/overlay.rs#L37-L200)）と `ButtonVariant`（[crates/voxid-gui/src/ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L23-L28)）で構築される。
また、トップバーには `audio-status-label`（[crates/voxid-gui/src/app/views/top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L689-L734)）が配置されており、警告色トークンとして `BG_WARN_SURFACE`（`0x451a03`）と `TEXT_WARN`（`0xfbbf24`、コントラスト比 `8.97:1` >= `WCAG_AA_MIN_CONTRAST_RATIO` `4.5:1`）、および `WCAG_TARGET_MIN_PX`（`24.0` px、[crates/voxid-gui/src/ui/tokens.rs](../../crates/voxid-gui/src/ui/tokens.rs#L48-L88)）が定義済みである。

## 実装すること

### 1. 単一正本化（`VoxidConfig::groups` とエンドポイント射影の同期）

`InputEndpoint` および `OutputEndpoint` に相当するすべてのエンドポイントグループについて、`VoxidConfig::groups`（`ChannelGroup`）を ID、名前、所属デバイス（`member_ids`）、`enabled`、および `mute` の唯一の正本とする。
`Series`（`1-in / 1-out` DSP ノード群）および DSP 用 `Empty` グループ（`VoxidConfig::groups` に `id` を持たない空枠）は、ミキサーチャンネルを持たない DSP 専用グループとして引き続き `graph.node_groups` に保持する。
ただし、**ID と表示名の名前空間は `VoxidConfig::groups` と共有し、双方をまたぐ ID 衝突（`Series` と `ChannelGroup` の ID 一致）および名称重複を禁止する**。

空グループ（`node_ids.is_empty()`）の由来は `VoxidConfig::groups` への登録有無で一意に区別し、自己矛盾を排除する。

- **エンドポイント由来の空グループ**: `VoxidConfig::groups` に同一 `id` の `ChannelGroup` が存在する空 `NodeGroupConfig` は「エンドポイント由来の空グループ」として扱う。DSP ノード（`1-in / 1-out`）のドロップを拒否し、対応する `ChannelGroup::kind` に一致する `Input`（`!kind.is_output()`）または `Output`（`kind.is_output()`）のみを受け入れる。
- **DSP 用 `Empty` グループ**: `VoxidConfig::groups` に同一 `id` が存在しない空 `NodeGroupConfig` のみを DSP 用 `Empty` グループとする。従来どおり DSP ノードまたは（[ADR 0194](0194-endpoint-node-groups-without-in-or-out.md) の配線制約を満たす）`Input` / `Output` ノードを受け入れられる。

`crates/voxid/src/group_sync.rs`（[crates/voxid/src/lib.rs](../../crates/voxid/src/lib.rs) から公開）を新設し、正本である `VoxidConfig::groups` から `graph.node_groups` のエンドポイントグループを導出する決定論的変換関数 `sync_endpoint_groups_from_channel_groups(&mut VoxidConfig) -> Result<(), GroupSyncError>` を定義する。
`GroupSyncError` には `std::fmt::Display` を実装し、[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L144-L166) の `EngineError::InvalidConfig(String)` へ変換する（`From<GroupSyncError> for EngineError` および `state_actions.rs` のエラー変換）。
`sync_endpoint_groups_from_channel_groups` は次の規則で射影を更新する。

- **`config.graph == None` の扱い**: `config.graph` が `None` のときは何も変更せず `Ok(())` を返す。`graph: None` を勝手に `Some(...)` 化せず、`node_groups` 投影を作成しない。
- **対応ノードの解決**: `config.graph` が `Some(graph)` のとき、各 `ChannelGroup` について、`!group.kind.is_output()` なら `GraphNodeKind::Input`、`group.kind.is_output()` なら `GraphNodeKind::Output` のノードのうち `device_id` が `group.member_ids` に含まれるものをすべて収集する。
- **`NodeGroupConfig` の生成と更新**: 収集されたノードが 1 件以上ある場合、または既存の `graph.node_groups` に同一 `id` の枠がすでに存在する場合に限り、`graph.node_groups` 内の `id == group.id` エントリを更新または新規追加する。その際、`name = group.name.clone()`、`enabled = group.enabled && !group.mute` を設定し、`node_ids` は既存枠の出現順を保ちつつ追加分を `(position.y, position.x, id)` 順で並べる。
- **座標の保持と算出、および `layout_group_members`**:
  - 既存の `graph.node_groups` に同一 `id` の枠がある場合は、その `NodeGroupConfig::position` をそのまま保持する。
  - 新規生成する場合の `position` は、収集されたメンバーノードの最小座標から `NodePosition { x: min_x - 18.0, y: min_y - 66.0 }`（[node_editor/mod.rs](../../crates/voxid-gui/src/node_editor/mod.rs#L135-L137) の `GROUP_PAD_X = 18.0`・`GROUP_PAD_TOP = 66.0` と同値）とする。メンバーが 0 件または座標が非有限の場合は `default_group_position()`（`(260.0, 120.0)`、[graph.rs](../../crates/voxid/src/graph.rs#L25-L26)）を用いる。
  - `sync_endpoint_groups_from_channel_groups` 自体は GUI のカード高さ計算に依存する `layout_group_members`（[layout.rs](../../crates/voxid-gui/src/node_editor/layout.rs#L187-L196)）を呼ばず、GUI 層でノードエディタ操作または `StateAction` 反映後にメンバー変化があったグループへ `layout_group_members` を適用する。
- **メンバー加入・脱退時の外部エッジ処理と `rewire_group_edges` との責務分担**:
  - `rewire_group_edges`（[layout.rs](../../crates/voxid-gui/src/node_editor/layout.rs#L198-L326)）はキャンバス操作時の事前制約（`Empty` 枠の逆方向外部エッジや `Series` 内部分岐）の検証を担う UI ヘルパとして維持する。
  - `sync_endpoint_groups_from_channel_groups` 自身はサイドバー起因の同期でも単体完結するようエッジ整合を担う。メンバー**加入**時は、加入メンバーの外部エッジ（`InputEndpoint` は `member.out -> target`、`OutputEndpoint` は `source -> member.in`）をグループポート（`group.id.out -> target` / `source -> group.id.in`）へ付け替えて `(from, to)` で重複排除し、`member <-> group.id` 直結エッジは除去する（非メンバーの逆方向外部エッジがグループポートにある場合は `GroupSyncError::ValidationFailed` を返す）。
  - 一部メンバー**脱退**時（グループ枠が残る場合）は、グループポートの外部エッジをグループ枠側にそのまま残し、脱退ノードへの個別エッジ自動複製は行わず非グループ状態へ戻す。グループ自体が**削除**される場合は、枠を `graph.node_groups` から削除するとともに `edge.from.node_id == group_id || edge.to.node_id == group_id` の外部エッジを除去する。
- **未配置サイドバーグループの扱い**: `member_ids` が空、または対応ノードが `graph.nodes` に 1 件も存在せず、かつ `graph.node_groups` にも同一 `id` の枠が存在しない `ChannelGroup` については、キャンバス上に不要な空枠を新規生成しない。
- **孤立エンドポイントグループの排除**: `graph.node_groups` 内に `InputEndpoint` または `OutputEndpoint` と分類される枠が存在し、かつ `VoxidConfig::groups` に一致する `id` が存在しない場合は、正規状態での射影不整合として扱い、通常編集経路では残存させない。

編集経路はすべて単一の `StateAction` と `reduce`（[crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs)）へ統合し、片側だけを変更する更新経路を廃止する。
具体的には、`StateAction` に `CreateChannelGroup`、`DeleteChannelGroup`、`RenameChannelGroup`、`AssignDeviceToGroup`、`ReorderChannel`、および `ResolveGroupSyncConflicts` を追加する。
そして、[crates/voxid-gui/src/app/channels.rs](../../crates/voxid-gui/src/app/channels.rs#L266-L502)（`reorder_channel` / `reorder_input_channel` の [408〜459 行目](../../crates/voxid-gui/src/app/channels.rs#L408-L459) および [bridge/mixer.rs](../../crates/voxid-gui/src/bridge/mixer.rs#L930-L1027) の `target_group` 変更を含む）の `bridge.*` 直呼び出しを `dispatch_action` または `dispatch_with_undo` へ置き換える。
`reduce` における各グループ操作の同期規則は次のとおりとする。

- **左サイドバー側の操作**:
  - `CreateChannelGroup`、`DeleteChannelGroup`、`RenameChannelGroup`、`AssignDeviceToGroup`、`SetGroupEnabled`、および `SetGroupMute` は、`VoxidConfig::groups` を更新した直後に `sync_endpoint_groups_from_channel_groups` を実行する。
  - `ReorderChannel` は `edit::reorder_channel_and_group`（[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L715-L799)）を実行し、`target_group_id.is_some()` かつ `VoxidConfig::groups` が変化した場合のみ `sync_endpoint_groups_from_channel_groups` を実行する。
  - `DeleteChannelGroup` で `ChannelGroup` を削除したときは、対応する `graph.node_groups` 枠とその枠に接続する外部エッジを削除し、メンバーノードを非グループ状態へ戻す。
- **ノードエディタ側の作成、追加、削除、リネーム、ON/OFF**:
  - `create_node_group_from_selection`、`add_node_to_group_with_undo`、`remove_node_from_group_with_undo`、`rename_node_group_with_undo`、および `set_node_group_enabled_with_undo` において、対象がエンドポイントノードまたは既存の `ChannelGroup` に対応する枠であれば、`SetGraph` で `node_groups` だけを書き換えず、正本である `VoxidConfig::groups` を更新したうえで `sync_endpoint_groups_from_channel_groups` を適用する。
  - メンバーノードを 1 つグループへ入れたときは、対応デバイスが別の `ChannelGroup` に所属していればその所属を解除して移動する（同一デバイスを指す複数の `Input` または `Output` ノードが同じ `ChannelGroup` のメンバーに揃う）。
  - `NodeGroupConfig` の `ON/OFF` で `enabled = true` にしたときは `ChannelGroup::enabled = true` かつ `ChannelGroup::mute = false` に設定する。
- **`ungroup_node_group_with_undo` とノード単体削除の分離**:
  - **`ungroup_node_group_with_undo`**（[interaction.rs](../../crates/voxid-gui/src/node_editor/interaction.rs#L763-L780)）: 対象がエンドポイントグループまたはエンドポイント由来の空枠である場合は `StateAction::DeleteChannelGroup` を経由し、`VoxidConfig::groups` から `ChannelGroup` ごと削除したうえで `graph.node_groups` 枠とグループ直結エッジを除去し、全メンバーを非グループ化する（`Series` / DSP 用 `Empty` は `node_groups` 枠とグループ直結エッジのみを削除する）。
  - **ノード単体削除**（`build_graph_after_node_delete_with_reconnect`、[layout.rs](../../crates/voxid-gui/src/node_editor/layout.rs#L79-L145)）: 該当 `node_id` のみを `nodes` と `group.node_ids` から除外し、`ChannelGroup` および `NodeGroupConfig` 枠自体は削除しない（`ChannelGroup::member_ids` のデバイス所属も保持する）。
- **空枠の昇格と維持**:
  - DSP 用 `Empty` 枠（`VoxidConfig::groups` 未登録）へ初めて `Input` または `Output` ノードをドロップした時点では、対応する `ChannelGroup`（`GroupKind::Dca` または `GroupKind::Output`）を同じ `id`、`name`、および `enabled` で `VoxidConfig::groups` へ登録して同期対象へ昇格させる。
  - エンドポイント由来の枠から最後のノードを外して `node_ids` が空になった場合は、`VoxidConfig::groups` 側の `ChannelGroup` とキャンバス上の空 `NodeGroupConfig` を同一 `id` で維持し、エンドポイント由来の空グループとして次のメンバー追加に備える。
- **新規不整合防止ガード（`validate_group_sync_invariants`）**:
  - `validate_group_sync_invariants(&VoxidConfig) -> Result<(), GroupSyncError>` を定義し、`detect_group_sync_conflicts(config)` が空でない場合に `Err(GroupSyncError::UnresolvedConflictRemains(...))` を返す（`reduce` では `EngineError::InvalidConfig` へ変換する）。
  - `reduce` では、グループ編集関連アクション（`CreateChannelGroup`、`DeleteChannelGroup`、`RenameChannelGroup`、`AssignDeviceToGroup`、`target_group_id.is_some()` かつ `groups` 変更を伴う `ReorderChannel`、`SetGroupEnabled`、`SetGroupMute`、`SetNodeGroupEnabled`、および `node_groups`・エンドポイント所属・`Series` 名/ID を変更する `SetGraph`）に限り、**編集前後の双方**で `validate_group_sync_invariants` を検証し、未解決不整合を抱えたままのグループ編集および新規不整合の発生を拒否する。
  - 非グループ編集（フェーダーゲイン、パン、EQ、Send、表示順のみの変更、`ui_layout` など）および `StateAction::ResolveGroupSyncConflicts`（解消後のみ検証）は拒否しない。
  - **保存経路（`BridgeEffect::SaveConfigNow`、`flush_debounced_save`、`flush_pending_save`、[config_store.rs](../../crates/voxid-gui/src/bridge/config_store.rs#L260-L295)）では `validate_group_sync_invariants` を呼ばず、非グループ編集の保存をブロックしない。**

また、本 ADR の採択・実装完了（`accepted`）時には、[ADR 0194](0194-endpoint-node-groups-without-in-or-out.md) のステータス行を次の具体的な配列構成へ更新し、部分置換（`superseded`）を記録する。

- 更新後のステータス行: ``Status: superseded [{"part":"文脈（13-14行目）および実装すること / 5. 左サイドバーの ChannelGroup との独立性（127-131行目：同一 device_id の複数 Input 分割を含む）","by":["docs/adr/0196-unify-endpoint-groups-and-conflict-resolution-ui.md"]},{"part":"実装すること / 3. エンドポイントグループの enabled 変更が ChannelGroup 同期を起こさない前提（100行目）","by":["docs/adr/0196-unify-endpoint-groups-and-conflict-resolution-ui.md"],"kind":"supplement"},{"part":"実装しないこと / InputEndpoint や OutputEndpoint と左サイドバーの ChannelGroup との自動双方向生成・同期禁止（141行目、ゲインフェーダー等の NodeGroupConfig 複製禁止は継続）","by":["docs/adr/0196-unify-endpoint-groups-and-conflict-resolution-ui.md"]}]``

### 2. サイレント不整合の禁止と齟齬解消 UI（`OverlayState::GroupSyncConflict`）

`crates/voxid/src/group_sync.rs` に純粋関数 `detect_group_sync_conflicts(config: &VoxidConfig) -> Vec<GroupSyncConflict>` を定義する。
`GroupSyncConflictKind` は次の 7 バリアントを検出し、検出順は決定論的（ID 昇順および項目種別順）に並べる。

1. `IdCollisionWithDspGroup`: `VoxidConfig::groups` の `id` が `graph.node_groups` 内の `Series` グループ（`NodeGroupKind::Series`）の `id` と一致する（`VoxidConfig::groups` に `id` を持つ空 `NodeGroupConfig` はエンドポイント由来の空グループとして扱い、本種別には含めない）。
2. `DuplicateGroupName`: `VoxidConfig::groups` と `graph.node_groups` の全体（両者をまたぐ重複、および各配列内の重複を含む）で、前後空白除去後に同一の表示名を持つ別グループが存在する。
3. `EnabledMismatch`: 同一 ID または同一エンドポイント集合で対応づく `ChannelGroup`（実効状態 `cg.enabled && !cg.mute`）と `NodeGroupConfig`（`ng.enabled`）の有効状態が食い違う。
4. `MembershipMismatch`: 同一 ID の `ChannelGroup` と `NodeGroupConfig`（空 `node_ids` のエンドポイント由来空枠を含む）の間で、グループ所属のデバイス集合（`cg.member_ids` のうちグラフ上にエンドポイントノードが存在するデバイス群と、`ng.node_ids` が指す `device_id` 集合）が一致しない。
5. `NameMismatch`: 同一 ID または同一エンドポイント集合で対応づく `ChannelGroup` と `NodeGroupConfig` の `name` が異なる。
6. `OrphanEndpointNodeGroup`: `graph.node_groups` に `InputEndpoint` または `OutputEndpoint` のグループが存在するが、`VoxidConfig::groups` に対応する `id` が存在しない（同一デバイス集合を持つ別 ID の `ChannelGroup` がある場合はペア候補として関連づけて報告する）。
7. `MissingEndpointProjection`: `config.graph` が `Some(graph)` の場合において、`VoxidConfig::groups` に `graph.nodes` 上のエンドポイントノードを持つメンバーが含まれるにもかかわらず、`graph.node_groups` に同一 `id` の `NodeGroupConfig` が存在しない（`config.graph == None` のときは一切検出しない）。

`detect_group_sync_conflicts` は、以下の 3 つの設定読み込み境界で必ず実行する。

- **アプリ起動時**: `startup`（[crates/voxid-gui/src/bridge/startup.rs](../../crates/voxid-gui/src/bridge/startup.rs#L209)）で `VoxidConfig` を読み込んで `VoxidApp` を初期化した直後。
- **プロファイル切替時**: `switch_config_profile`（[crates/voxid-gui/src/bridge/profiles.rs](../../crates/voxid-gui/src/bridge/profiles.rs#L472) および [app/views/modals.rs](../../crates/voxid-gui/src/app/views/modals.rs#L92)）ならびに `switch_profile`（[bridge/profiles.rs](../../crates/voxid-gui/src/bridge/profiles.rs#L251)）完了後。
- **`config.toml` 外部変更リロード時**: `poll_config_watch` から `apply_external_config_str`（[crates/voxid-gui/src/bridge/config_store.rs](../../crates/voxid-gui/src/bridge/config_store.rs#L179-L230)）および `apply_config_reload_outcome`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L1385)）を実行した直後。

齟齬が 1 件以上検出された場合、GUI は**サイレントな自動上書きを行わず**、`OverlayState::GroupSyncConflict`（`OverlayKind::GroupSyncConflict`）を自動で開く。
`OverlayState::GroupSyncConflict` は [crates/voxid-gui/src/app/overlay_state.rs](../../crates/voxid-gui/src/app/overlay_state.rs#L9-L76) の実構造に合わせて次のとおり統合する。

- **`VoxidApp` 保持フィールドと排他遷移**: `VoxidApp`（[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L440-L485)）に `pub group_sync_conflict_modal: Option<GroupSyncConflictModalState>` および `group_sync_conflict_focus: gpui::FocusHandle` を追加する。`clear_other_overlays_for(&mut self, keep: OverlayKind)`（[overlay_state.rs](../../crates/voxid-gui/src/app/overlay_state.rs#L232-L275)）に `if keep != OverlayKind::GroupSyncConflict { self.group_sync_conflict_modal = None; }` を加え、他モーダルと排他に保つ。
- **`active_overlay_kind()` と `DegradedDiagnosis` との関係**: `active_overlay_kind()`（[overlay_state.rs](../../crates/voxid-gui/src/app/overlay_state.rs#L9-L43)）の優先順位を `QuitConfirmation` > `RestartConfirmation` > `Consent` > `GroupSyncConflict` > `DegradedDiagnosis` > `FoleyEditor` > `ChainPreview` > `ChainImport` > `ChainExport` > `ConfigProfileManage` > `Settings` > `None` とする。`GroupSyncConflict` 表示中は `ModalFrame` が背面の `audio-status-label` クリックを遮断し、逆に `DegradedDiagnosis` 表示中に外部リロードで `GroupSyncConflict` が開く場合は `prepare_overlay_transition` 経由で `degraded_diagnosis_modal.open = false` へ排他遷移する。
- **`handle_escape_key()` の優先順位**: [overlay_state.rs](../../crates/voxid-gui/src/app/overlay_state.rs#L358-L433) の優先順位（1. 高優先度確認モーダル `QuitConfirmation` / `RestartConfirmation` > 2. コンテキストメニューおよびピッカー > 3. テキスト入力フォーカス > 4. 一般モーダル）において、4 段目の `match self.active_overlay_kind()` に `OverlayKind::GroupSyncConflict => { self.close_group_sync_conflict_modal(); EscapeOutcome::ClosedOverlay }` を追加する（閉鎖後も `self.desired_config`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L440)）に不整合が残るためバッジは維持される）。

解消モーダルと解消関数 `resolve_group_sync_conflicts`、およびトップバー警告バッジの仕様は次のとおり定める。

- **`ModalFrame` 準拠の描画**: [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) に従い、`ModalFrame`（`.occlude()`、`BACKDROP_MODAL`、および全ポインタとスクロールの遮断）で描画する。各衝突レコードについて「種別（`GroupSyncConflictKind`）」「サイドバー側（`VoxidConfig::groups` の ID、名前、メンバー、ON/OFF）」「ノードエディタ側（`graph.node_groups` の ID、名前、メンバー、ON/OFF）」「波形 `Enabled Only` への影響（現在非表示になっている、または表示されているチャンネル名一覧）」を表形式で提示する。
- **解消方針の選択と型の一致**: モーダル下部に一括操作として `GroupConflictResolutionPlan::ApplySidebarAsSource`（`ButtonVariant::Primary`、ラベル `"サイドバーを正本として同期"`）、`GroupConflictResolutionPlan::ApplyNodeEditorAsSource`（`ButtonVariant::Secondary`、ラベル `"ノードエディタ側を正本として反映"`）、および各行の選択を `(conflict_id, ConflictResolution)` の配列で渡す `GroupConflictResolutionPlan::ApplyPerConflict(Vec<(String, ConflictResolution)>)`（ラベル `"項目ごとに適用"`）を配置する。`IdCollisionWithDspGroup` と `DuplicateGroupName` については、`ConflictResolution::ReassignCollidingDspOrNodeGroup` により衝突している DSP グループまたは重複名へ未使用 ID と未使用連番名を割り当てる選択肢を提示する。
- **`resolve_group_sync_conflicts` の解消規則（特に `ApplyNodeEditorAsSource`）**:
  - `IdCollisionWithDspGroup`（`ApplySidebarAsSource` / `ApplyNodeEditorAsSource` 共通）: `Series` グループは `ChannelGroup` に取り込めない（`I6`）ため、衝突している DSP 側（`Series` グループ）に `next_unique_group_id` で未使用の新規 ID を採番し、`graph.edges` 上の該当グループ ID 参照も付け替える。`ChannelGroup` 側の ID は保持する。
  - `MissingEndpointProjection`（`ApplyNodeEditorAsSource` 含む）: `ChannelGroup` を削除せず、最終段の `sync_endpoint_groups_from_channel_groups` によって `ChannelGroup` から `NodeGroupConfig` 投影を新規生成する。
  - 空 `node_ids` の `MembershipMismatch`（[config.toml](../../config.toml) の `grp-2` 例）: `ApplyNodeEditorAsSource` 適用時は、`ChannelGroup` 自体は削除せず残したまま `member_ids` を空（`Vec::new()`）にし、`name` と `enabled`（`ng.enabled` に合わせて `cg.enabled = ng.enabled` とし、`ng.enabled == true` のときは `cg.mute = false`）を `NodeGroupConfig` 側へ揃える。
  - `OrphanEndpointNodeGroup`: `ApplySidebarAsSource` ではペア候補 `ChannelGroup` へ統合または孤立枠を除去し、`ApplyNodeEditorAsSource` ではペア候補 `ChannelGroup` の更新または新規 `ChannelGroup` 作成によって `VoxidConfig::groups` 側へ取り込む。
  - `DuplicateGroupName`: いずれの方針でも `next_unique_group_name` で衝突解消後の重複名を未使用連番名へ付け替え、全処理の最後に `sync_endpoint_groups_from_channel_groups` を適用して `detect_group_sync_conflicts(&resolved).is_empty()` を保証する。
- **Undo 対応と即時保存**: 適用ボタン押下時は、`resolve_group_sync_conflicts` で生成した `resolved: VoxidConfig` に対して `detect_group_sync_conflicts(&resolved).is_empty()` を検証したうえで、`dispatch_with_undo(StateAction::ResolveGroupSyncConflicts { resolved_config: Box::new(resolved) })` で単一 Undo エントリとして反映し、続けて `dispatch_effect(BridgeEffect::SaveConfigNow)` で即座に `config.toml` へ保存する。
- **一時閉鎖時のトップバー常設バッジ**: 利用者が `Escape` または `"後で解消する"` ボタン（`ButtonVariant::Ghost`）でモーダルを閉じた場合でも、`self.desired_config`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L440)）から計算される未解消件数 `count` が 1 件以上である限り、トップバーの `audio-status-label` 隣（[top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L734) 付近）に `group-sync-conflict-badge` を表示し続ける。
  - バッジは [assets/icons/warning.svg](../../assets/icons/warning.svg) を用いた `IconKind::Warning`（[crates/voxid-gui/src/icons.rs](../../crates/voxid-gui/src/icons.rs#L8-L25) に追加、`ICON_SIZE_XS_PX`・`TEXT_WARN`）と正確な文言 `format!("Group Sync: {count}")` を並べ、最小高さ `.min_h(px(WCAG_TARGET_MIN_PX))`（`24.0` px 以上）、`BG_WARN_SURFACE`（`0x451a03`）背景、`ACCENT_AMBER` 枠線、および `TEXT_WARN`（`0xfbbf24`、コントラスト比 `8.97:1`）文字で描画する。クリックすると `OverlayState::GroupSyncConflict` を再表示する。

### 3. 重複しない自動命名（`next_unique_group_name`）と ID 採番

[crates/voxid-gui/src/node_editor/interaction.rs](../../crates/voxid-gui/src/node_editor/interaction.rs#L565) および [673 行目](../../crates/voxid-gui/src/node_editor/interaction.rs#L673) の `graph.node_groups.len() + 1`、`next_node_group_id`（[layout.rs](../../crates/voxid-gui/src/node_editor/layout.rs#L679-L688)）、および `next_unique_group_id_for_kind`（[bridge/mixer.rs](../../crates/voxid-gui/src/bridge/mixer.rs#L70-L83)）を廃止し、`crates/voxid/src/group_sync.rs` の純粋関数 `next_unique_group_id` および `next_unique_group_name` に統一する。

接頭辞ルールは既存のサイドバー規約（[bridge/mixer.rs](../../crates/voxid-gui/src/bridge/mixer.rs#L72-L74)）および [config.toml](../../config.toml#L161) に合わせて次のとおり統一する。

- **入力グループ（`GroupKind::Dca | GroupKind::Link`・`InputEndpoint`）および DSP 用グループ（`Empty`・`Series`）**: ID 接頭辞 `"grp-"`、表示名接頭辞 `"Group"`。
- **出力グループ（`GroupKind::Output`・`OutputEndpoint`）**: ID 接頭辞 `"out-grp-"`、表示名接頭辞 `"Out Group"`。

`next_unique_group_id(config: &VoxidConfig, prefix: &str) -> String` は、`config.groups` と `config.graph.as_ref().map(|g| &g.node_groups)` の双方に含まれる全 ID を走査し、`format!("{prefix}{n}")`（`n >= 1`）がどちらにも存在しない最小の正整数 `n` を返す。
同様に、`next_unique_group_name(config: &VoxidConfig, prefix: &str) -> String` は双方の全グループ名（前後空白を除去し ASCII 大文字小文字を区別せず比較）を走査し、`format!("{prefix} {n}")`（`n >= 1`）が未使用となる最小の正整数 `n` を返す。
これにより、既存の `[Group 1, Group 2, Group 4]` のような欠番を含む状態でも、既存の `"Group 4"` と衝突せず `"Group 3"`（すべて埋まっていれば `"Group 5"`）が採番される。

なお、ノードエディタ上で `Output` ノードからグループを作成した場合も出力グループ規約（`"out-grp-"` / `"Out Group"`）で採番されるため、既存の [crates/voxid-gui/tests/adr0194_endpoint_node_groups.rs](../../crates/voxid-gui/tests/adr0194_endpoint_node_groups.rs#L115-L133) で出力グループ ID を `"grp-2"`（`port-group-in-grp-2` / `port-group-out-grp-2`）と期待しているアサーションは `"out-grp-1"`（`port-group-in-out-grp-1` / `port-group-out-out-grp-1`）へ更新する。

## 実装しないこと

- `Series`（`1-in / 1-out` DSP ノード列）グループを左サイドバーの `Devices` タブへミキサーフェーダーとして表示すること（`Series` はミキサーチャンネルを持たないため、`graph.node_groups` にのみ表示し、ID と名前の名前空間共有と衝突禁止のみを適用する）。
- `AudioGraphConfig::validate_and_sort`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L627-L762)）および `VoxidConfig::validate`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L3388-L3428)）自体にクロス名前空間検査やエンドポイント同期検査を組み込むこと（既存 `config.toml` の読み込みと解消 UI の表示を妨げないため、同期不変条件の検証は `validate_group_sync_invariants` として分離する）。
- 既存の [config.toml](../../config.toml) をリポジトリのコミットやアプリ起動時にユーザー確認なしでサイレント書き換えする自動マイグレーション（必ず `OverlayState::GroupSyncConflict` で提示し、ユーザーの確定操作によって適用する）。
- `ChannelGroup::gain_db`、`solo`、`monitor`、および `collapsed` を `NodeGroupConfig` の TOML フィールドへ複製保存すること（正本は `VoxidConfig::groups` のみに保持する）。
- ポータブルチェーン（`*.voxid-chain.toml`）のフォーマット変更（[ADR 0194](0194-endpoint-node-groups-without-in-or-out.md) のスロット展開仕様をそのまま維持し、インポート時は `sync_endpoint_groups_from_channel_groups` と衝突しないように採番と検証を行う）。

## 型とデータ構造

`crates/voxid/src/group_sync.rs` に以下の型、純粋関数、および決定論的変換関数を定義し、`crates/voxid/src/lib.rs` から `pub mod group_sync;` として公開する。

```rust
// crates/voxid/src/group_sync.rs

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GroupSyncConflictKind {
    IdCollisionWithDspGroup,
    DuplicateGroupName,
    EnabledMismatch,
    MembershipMismatch,
    NameMismatch,
    OrphanEndpointNodeGroup,
    MissingEndpointProjection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupSnapshotSummary {
    pub id: String,
    pub name: String,
    pub member_device_ids: Vec<String>,
    pub node_ids: Vec<String>,
    pub enabled: Option<bool>,
    pub kind_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupSyncConflict {
    pub conflict_id: String,
    pub kind: GroupSyncConflictKind,
    pub sidebar_group: Option<GroupSnapshotSummary>,
    pub node_group: Option<GroupSnapshotSummary>,
    pub affected_waveform_channels: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictResolution {
    UseSidebar,
    UseNodeEditor,
    /// Used when resolving `IdCollisionWithDspGroup` or `DuplicateGroupName`:
    /// keeps the sidebar group's ID/name and reassigns a fresh unique ID/name to the colliding group.
    ReassignCollidingDspOrNodeGroup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupConflictResolutionPlan {
    ApplySidebarAsSource,
    ApplyNodeEditorAsSource,
    ApplyPerConflict(Vec<(String, ConflictResolution)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupSyncError {
    UnresolvedConflictRemains(Vec<GroupSyncConflictKind>),
    InvalidGroupKindForNodeSync { group_id: String },
    ValidationFailed(String),
}

impl std::fmt::Display for GroupSyncError { /* ... */ }
impl From<GroupSyncError> for crate::engine::EngineError {
    fn from(err: GroupSyncError) -> Self {
        Self::InvalidConfig(err.to_string())
    }
}

pub fn detect_group_sync_conflicts(config: &VoxidConfig) -> Vec<GroupSyncConflict>;
pub fn validate_group_sync_invariants(config: &VoxidConfig) -> Result<(), GroupSyncError>;
pub fn sync_endpoint_groups_from_channel_groups(config: &mut VoxidConfig) -> Result<(), GroupSyncError>;
pub fn resolve_group_sync_conflicts(
    config: &VoxidConfig,
    plan: &GroupConflictResolutionPlan,
) -> Result<VoxidConfig, GroupSyncError>;
pub fn next_unique_group_id(config: &VoxidConfig, prefix: &str) -> String;
pub fn next_unique_group_name(config: &VoxidConfig, prefix: &str) -> String;
```

GUI 層では、`crates/voxid-gui/src/state_actions.rs` の `StateAction`、`crates/voxid-gui/src/app/state.rs` の `OverlayKind` / `OverlayState`、および `crates/voxid-gui/src/app/mod.rs` の `VoxidApp` を次のように拡張する。

```rust
// crates/voxid-gui/src/state_actions.rs (追加バリアント)
pub enum StateAction {
    // 既存バリアント...
    CreateChannelGroup {
        id: String,
        name: String,
        kind: voxid::config::GroupKind,
        member_ids: Vec<String>,
    },
    DeleteChannelGroup {
        id: String,
    },
    RenameChannelGroup {
        id: String,
        new_name: String,
    },
    AssignDeviceToGroup {
        device_id: String,
        group_id: Option<String>,
    },
    ReorderChannel {
        direction: voxid::edit::DeviceKind,
        source_id: String,
        target: voxid::edit::ChannelReorderTarget,
        target_group_id: Option<Option<String>>,
    },
    ResolveGroupSyncConflicts {
        resolved_config: Box<voxid::config::VoxidConfig>,
    },
}

// crates/voxid-gui/src/app/state.rs
pub enum OverlayKind {
    // 既存バリアント...
    GroupSyncConflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GroupSyncConflictModalState {
    pub conflicts: Vec<voxid::group_sync::GroupSyncConflict>,
    pub per_conflict_choices: std::collections::BTreeMap<String, voxid::group_sync::ConflictResolution>,
    pub error: Option<String>,
}

pub enum OverlayState {
    // 既存バリアント...
    GroupSyncConflict(GroupSyncConflictModalState),
}

// crates/voxid-gui/src/app/mod.rs (VoxidApp フィールド追加)
pub struct VoxidApp {
    // 既存フィールド...
    pub group_sync_conflict_modal: Option<GroupSyncConflictModalState>,
    group_sync_conflict_focus: gpui::FocusHandle,
}
```

## 不変条件

- `I1`: `sync_endpoint_groups_from_channel_groups` を適用した任意の有効な `VoxidConfig`（通常編集または解消適用後の状態）について、`detect_group_sync_conflicts(&config)` は空のベクタを返し、`VoxidConfig::groups` と `graph.node_groups` の間に `Series` との ID 重複および表示名重複が存在しない。
- `I2`: `StateAction` 経由のグループ作成、削除、名称変更、メンバー変更、並び替えに伴う所属変更、および有効化切替（サイドバーとノードエディタの双方）の直後、エンドポイントグループに対応する `ChannelGroup`（`g.enabled && !g.mute`）、`NodeGroupConfig`（`ng.enabled`）、および `VoxidShellState::visible_waveform_channels()`（`WaveformScope::EnabledOnly`）の可視性判定が常に一致する。
- `I3`: `detect_group_sync_conflicts` が 1 件以上の齟齬を返す `VoxidConfig` を起動時、プロファイル切替時、または外部ファイルリロード時に読み込んだ場合、`VoxidConfig` は自動上書きされず、`OverlayState::GroupSyncConflict` が開く（一時的に閉じた場合でも `self.desired_config` に齟齬が残る限りトップバーの `group-sync-conflict-badge` が `"Group Sync: N"` で未解消件数を表示し続ける）。
- `I4`: `resolve_group_sync_conflicts(&config, &plan)` が `Ok(resolved)` を返したとき、`detect_group_sync_conflicts(&resolved)` は常に空であり、`GUI` の解消適用は `undo_stack` へ解消前 `VoxidConfig` を記録したうえで単一トランザクションとして反映および保存される。
- `I5`: `next_unique_group_id` および `next_unique_group_name` が返す文字列は、`VoxidConfig::groups` と `graph.node_groups` の双方の既存 ID 集合および既存表示名集合（前後空白除去かつ ASCII 大文字小文字非区別）のいずれにも含まれず、未使用の最小正整数 `N >= 1` を用いる。
- `I6`: すべての `Series` グループおよび DSP 用 `Empty` グループ（`VoxidConfig::groups` 未登録の空枠）は `VoxidConfig::groups` と ID を共有せず、すべての `InputEndpoint`・`OutputEndpoint` グループおよびエンドポイント由来の空グループ（`VoxidConfig::groups` に同一 `id` を持つ空枠）は同一 `id` の `ChannelGroup` なしに `graph.node_groups` へ残存せず、DSP ノードのドロップを受け入れない。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `groups` と `node_groups` がともに空の `VoxidConfig`（または `graph == None`）に `detect_group_sync_conflicts` を実行 | 空のベクタ `[]` が返り（`MissingEndpointProjection` も挙げない）、齟齬モーダルもトップバー警告バッジも表示されない | I1, I3 |
| [config.toml](../../config.toml) のような `IdCollisionWithDspGroup`、`DuplicateGroupName`、`EnabledMismatch`、`MembershipMismatch`、`NameMismatch`、`OrphanEndpointNodeGroup`、および `MissingEndpointProjection` を含む設定を読み込む | 自動上書きせず全 7 種の齟齬が検出されて `OverlayState::GroupSyncConflict` が開き、`Escape` 閉鎖後はトップバーの `group-sync-conflict-badge`（`"Group Sync: N"`）が表示され、非グループ編集（ゲイン変更等）の保存はブロックされない | I3 |
| 上記の衝突設定に対して `ApplySidebarAsSource` または `ApplyNodeEditorAsSource` で `resolve_group_sync_conflicts` を実行 | `grp-1` の `Series` グループへ新規 ID と新規名が再採番され、`grp-2` は `ApplySidebarAsSource` で `in-in-5`/`in-in-6`/`in-se-queue-1` を吸収・`ApplyNodeEditorAsSource` で `ChannelGroup::member_ids` を空にして維持され、`detect_group_sync_conflicts` が空になり、Undo で元に戻せる | I1, I4, I6 |
| `node_groups` に `"Group 1"`, `"Group 2"`, `"Group 4"`（計 3 件、かつ `groups` に `"Group 3"`）が存在する状態で `next_unique_group_name(&cfg, "Group")` を呼ぶ | 既存の `"Group 4"` ともサイドバーの `"Group 3"` とも衝突しない `"Group 5"` が返る | I5 |
| ノードエディタで `out-3` と `out-4` を選択してグループ作成後にグループを `OFF` にする | `VoxidConfig::groups` に新規 `GroupKind::Output` グループ（ID `"out-grp-1"`、名前 `"Out Group 1"`）が作成されて `enabled = false` になり、`WaveformScope::EnabledOnly` から `out-3` と `out-4` が即座に消える | I1, I2, I5, I6 |
| エンドポイント由来の空グループ（`VoxidConfig::groups` に `id` がある空 `NodeGroupConfig`）へ `GainPan` をドロップ、または `Series` を新規作成・リネームして既存 `ChannelGroup` と衝突させる | ドロップおよび `Series` との名前・ID 衝突が拒否され、`VoxidConfig::groups` へ `Series` は追加されない | I1, I5, I6 |

## 受けいれ条件

- `A1`: `crates/voxid` の単体および結合テストで、実機 [config.toml](../../config.toml) と同等の 4 パターンを含む全 7 種の `GroupSyncConflictKind` の検出、3 つの解消方針（`ApplySidebarAsSource`、`ApplyNodeEditorAsSource`、`ApplyPerConflict`）の完全解消、`sync_endpoint_groups_from_channel_groups` の射影一致（`graph == None` 保持・座標保持・加入脱退エッジ整合含む）、および `next_unique_group_id` / `next_unique_group_name` の非重複採番が検証される。
- `A2`: `crates/voxid-gui` のテストで、左サイドバー（`reorder_channel` の `target_group` 変更含む）またはノードエディタ（`ungroup` とノード単体削除の分離含む）のいずれからエンドポイントグループを操作しても、他方の表示、オーディオエンジン状態、および `WaveformScope::EnabledOnly` の波形リストが常に一致し、Undo と Redo でも整合が保たれることが検証される。
- `A3`: `crates/voxid-gui` のテストで、齟齬を含む設定での起動時、プロファイル切替時、および外部リロード時にサイレント上書きが起きず `OverlayState::GroupSyncConflict` が開くこと、`Escape` で閉じた後にトップバーの `group-sync-conflict-badge`（`"Group Sync: N"` + `IconKind::Warning`、最小高さ `24.0` px 以上、WCAG AA `4.5:1` 以上）が表示されてクリックで再表示できること、非グループ編集の保存はブロックされないこと、および解消適用でバッジが消えて保存されることが検証される。
- `A4`: `Series` DSP グループと `ChannelGroup` の ID または名前が重複する編集操作、エンドポイント由来の空枠への DSP ノードドロップ、および未解決不整合状態でのグループ編集が `EngineError::InvalidConfig` で拒否されることがテストで検証される。
- `A5`: [docs/specifications.md](../specifications.md)、[ADR 0194](0194-endpoint-node-groups-without-in-or-out.md) のステータス行、および [crates/voxid-gui/tests/adr0194_endpoint_node_groups.rs](../../crates/voxid-gui/tests/adr0194_endpoint_node_groups.rs#L115-L133) の出力グループ ID アサーションを更新し、`cargo test -p voxid -p voxid-gui` がスキップなしでパスする。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0196_i<番号>_a<番号>_<内容>` 形式で実装する。

- `crates/voxid/tests/adr0196_endpoint_group_sync.rs`:
  - `adr0196_i3_a1_detects_all_seven_group_sync_conflict_kinds`: 実設定相当の不整合構成を入力し、`IdCollisionWithDspGroup`、`DuplicateGroupName`、`EnabledMismatch`、`MembershipMismatch`、`NameMismatch`、`OrphanEndpointNodeGroup`、および `MissingEndpointProjection` の全 7 種が漏れなく検出され（かつ `graph == None` 時には `MissingEndpointProjection` を挙げず）、波形影響チャンネル一覧が正確に出力されることを検証する。
  - `adr0196_i1_i4_i6_a1_resolves_conflicts_under_all_three_plans`: `ApplySidebarAsSource`、`ApplyNodeEditorAsSource`（`IdCollisionWithDspGroup` の DSP 再採番、`MissingEndpointProjection` の生成、空 `node_ids` の `ChannelGroup::member_ids` 空化維持を含む）、および `ApplyPerConflict` の各方針で解消後コンフィグを生成し、`detect_group_sync_conflicts` が空になり、`Series` グループが `VoxidConfig::groups` に混入せず、孤立エンドポイントグループが残らないことを検証する。
  - `adr0196_i5_a1_unique_group_id_and_name_skip_both_namespaces`: `VoxidConfig::groups` と `graph.node_groups` の双方に欠番や重複候補（`"Group 4"`、`"grp-1"`、`"out-grp-1"`）がある状態で `next_unique_group_id` と `next_unique_group_name` が最小未使用番号を返し、同一操作を連続しても重複しないことを検証する。
  - `adr0196_i1_i6_a4_rejects_cross_namespace_collision_and_orphan_endpoint_edit`: `Series` グループとの ID 衝突、名称重複、エンドポイント由来の空枠への DSP ドロップ、および未解決不整合状態でのグループ編集が `GroupSyncError` / `EngineError::InvalidConfig` で拒否されることを検証する。
- `crates/voxid-gui/tests/adr0196_group_sync_and_conflict_ui.rs`:
  - `adr0196_i2_a2_sidebar_and_node_editor_endpoint_groups_stay_synced_with_waveform`: ノードエディタからの `Input` / `Output` グループ作成（`"grp-"` / `"out-grp-"` 採番）、リネーム、メンバー追加/削除（`ungroup` とノード単体削除の分離含む）、`ON/OFF`、および左サイドバーからの同等操作（`reorder_channel` の `target_group` 変更含む）について、双方の状態、`WaveformScope::EnabledOnly` 波形一覧、および Undo/Redo が常に一致することを検証する。
  - `adr0196_i3_i4_a3_conflict_modal_opens_on_load_persists_badge_on_escape_and_resolves_with_undo`: 齟齬を含む設定の起動読込、プロファイル切替、および外部リロードでサイレント上書きせず `OverlayState::GroupSyncConflict` が開くこと、`Escape` 閉鎖後に `group-sync-conflict-badge`（`"Group Sync: N"`、高さ `24.0` px 以上）が表示され非グループ編集の保存はブロックされないこと、バッジクリックで再表示できること、および適用後にモーダルとバッジが消えて Undo 可能であることを `#[gpui::test]` で検証する。

## トレードオフ

- **`VoxidConfig::groups` を唯一の正本とする案と双方向マージの比較**: サイドバーとノードエディタを独立のままイベント駆動で相互同期し続ける案は、起動時や外部編集で齟齬が生じた際の勝者が定まらず再び状態乖離を生む。`VoxidConfig::groups` を唯一の正本とし `graph.node_groups` のエンドポイントグループを射影へ限定することで、波形表示、ミキサーフェーダー、およびグラフの三者が常に単一の真実を参照する。その代わり、ノードエディタ上で同一デバイスを指す複数の `Input` ノードを別々の `ChannelGroup` に分割することはできなくなるが、物理または仮想デバイス単位の制御と波形一覧の整合を優先する。
- **不整合検出時のモーダル提示と起動時サイレント自動修復の比較**: 起動時にサイドバー優先で静かに上書きする案は実装が単純だが、利用者がノードエディタ側で調整した設定や意図せず衝突していた `grp-1` などの構成を無断で失う危険がある。本 ADR のモーダル提示とトップバー常設バッジは利用者の確認操作を要するものの、差分と `Enabled Only` 波形への影響を明示したうえで Undo 可能な一括解消を提供でき、サイレントな状態破損を防げる。
- **基本 `validate()` と同期不変条件検査の分離**: `VoxidConfig::validate()` や `AudioGraphConfig::validate_and_sort()` 自体で旧設定のグループ齟齬をすべてエラーにすると、既存の `config.toml` を起動時に読み込めなくなり GUI 上で解消モーダルを出せない。読み込み境界では基本検証ののちに `detect_group_sync_conflicts` を走らせて解消 UI へ誘導し、グループ編集アクションの還元境界でのみ `validate_group_sync_invariants` により新規不整合を禁止する二段構えとすることで、既存環境からの安全な移行、非グループ編集の保存維持、および将来の不整合防止を両立する。

## 参考文献

- [ADR 0100: Enabled Only 時の波形リストからのミュート済みグループ除外](0100-enabled-only-waveform-excludes-muted-group.md)
- [ADR 0109: 左サイドバーとノードエディタの入出力デバイス ON/OFF 状態の双方向同期](0109-sync-device-enabled-between-sidebar-and-node-editor.md)
- [ADR 0155: グラフ `node_index` ズレ解消とグループおよびスナップショットのライブ更新整合化](0155-fix-graph-node-index-offset-and-group-live-ops.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- [ADR 0194: `in` または `out` を持たないエンドポイントノードグループ](0194-endpoint-node-groups-without-in-or-out.md)
- [config.toml](../../config.toml)
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs)
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)
- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs)
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs)
- [crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs)
- [crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs)
- [crates/voxid-gui/src/app/state.rs](../../crates/voxid-gui/src/app/state.rs)
- [crates/voxid-gui/src/app/overlay_state.rs](../../crates/voxid-gui/src/app/overlay_state.rs)
- [crates/voxid-gui/src/app/channels.rs](../../crates/voxid-gui/src/app/channels.rs)
- [crates/voxid-gui/src/app/views/top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs)
- [crates/voxid-gui/src/bridge/mixer.rs](../../crates/voxid-gui/src/bridge/mixer.rs)
- [crates/voxid-gui/src/bridge/config_store.rs](../../crates/voxid-gui/src/bridge/config_store.rs)
- [crates/voxid-gui/src/node_editor/interaction.rs](../../crates/voxid-gui/src/node_editor/interaction.rs)
- [crates/voxid-gui/src/node_editor/layout.rs](../../crates/voxid-gui/src/node_editor/layout.rs)
- [crates/voxid-gui/src/ui/overlay.rs](../../crates/voxid-gui/src/ui/overlay.rs)
- [crates/voxid-gui/src/ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs)
- [crates/voxid-gui/src/icons.rs](../../crates/voxid-gui/src/icons.rs)
- [crates/voxid-gui/tests/adr0194_endpoint_node_groups.rs](../../crates/voxid-gui/tests/adr0194_endpoint_node_groups.rs)
