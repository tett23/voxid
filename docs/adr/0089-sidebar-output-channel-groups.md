# ADR 0089: 左サイドバー Virtual Outputs のチャンネルグループ管理とドラッグ＆ドロップ所属

Status: proposed

## 文脈

現在の `voxid-gui` では、左サイドバーの Input 側に対して [ADR 0012](0012-gui-drag-group-and-device-rename.md) および [ADR 0078](0078-sidebar-input-drag-reorder-to-top.md) により、Input グループ（`GroupKind::Dca` または `GroupKind::Link` の入力チャンネル専用グループ）の作成、インライン名前編集、折りたたみ、ドラッグ＆ドロップによる所属変更、削除、およびグループ単位の有効化とゲインとソロの制御が実装されている。
しかし、左サイドバーの Virtual Outputs（Output）側にはチャンネルグループの枠も未所属ドロップ領域も存在せず、出力バスは `Monitor Out:` の下に平坦な一覧として並んでいるだけである。

設定モデルと音声エンジンの側でも、出力チャンネル専用のグループを区別して処理する仕組みが不足している。
実際、`ChannelGroup` の `GroupKind` には `Dca` と `Link` しか定義されておらず、グループへ所属させられるデバイス方向（Input か Output か）を検査する制約も存在しないため、GUI や設定検証の層で Input と Output の誤混入を体系的に防ぐことができない。

そこで本 ADR では、`GroupKind::Output` を導入して Out グループ（`GroupKind::Output` の出力チャンネル専用グループ）を明示的に表現し、左サイドバーの Virtual Outputs 領域でも Input グループと同等のグループ管理（作成、リネーム、折りたたみ、ドラッグ＆ドロップ所属と解除、削除、およびグループ単位の `ON/OFF`、ゲイン、モニター制御）を行える設計を定める。
あわせて、設定の永続化と [ADR 0072](0072-immediate-config-save-on-edit.md) に沿った `mark_dirty()` の 5 秒デバウンス保存、音声エンジン同期、および既存 `config.toml` と既存 Input グループに対する後方互換性の契約を定義する。

## 調査した事項

`main` ブランチ（コミット `b808a95`）の `crates/voxid/`、`crates/voxid-gui/`、および `crates/voxid-cli/` を調査し、以下の事実を確かめた。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1088-L1109) の `GroupKind` は `Dca` と `Link` の 2 値のみであり、`ChannelGroup` には `id`、`name`、`kind`、`member_ids`、`enabled`、`gain_db`、`mute`、`solo` の各フィールドがあるが `monitor` フィールドは存在しない。また [check_mixer_state](../../crates/voxid/src/config.rs#L2578-L2589) は `group.member_ids` の各要素が `inputs` または `outputs` のどちらかに存在するかを確かめるだけであり、`GroupKind` とデバイス方向の整合までは検査していない。
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L487-L715) には `create_group`、`delete_group`、`add_group_member`、`remove_group_member`、`rename_group`、`assign_device_group`、`reorder_input_and_group`、`set_group_enabled`、`set_group_gain`、および `set_group_solo` が定義されている。しかし `assign_device_group` と `add_group_member` はグループの `GroupKind` と対象デバイスの方向一致を検証せず、さらに `set_group_monitor` に相当する編集関数が存在しない。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L86-L95) の `IoGroup` には `id`、`name`、`collapsed`、`enabled`、`solo`、`gain_db`、および `member_ids` があるが、方向を示すフィールドと `monitor` フィールドが存在しない。また [VoxidShellState::assign_channel_group](../../crates/voxid/src/ui_state/mod.rs#L513-L526) はチャンネルの `direction` とグループ種別の一致を検証しない。
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L48-L165) の `config_to_snapshot` は `norm.groups` から `g.kind == GroupKind::Dca` のみを `DcaGroupConfig` へ変換して `inputs` の `group_id` を解決する一方、`OutputBusConfig` には `group_id` が存在しない。さらに [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L263-L271) の `GraphBus` にも `group_idx` が無く、[EngineCommand](../../crates/voxid/src/engine/mod.rs#L162-L177) にもグループ単位のモニター制御コマンドが存在しない。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L950-L1078) の `sync_into_shell_state` は `inputs` に対して `group_id` を解決する（995〜1000 行目）一方で、`outputs` に対しては一律で `group_id: None` を設定している（1043 行目）。同ファイルの [add_group](../../crates/voxid-gui/src/bridge.rs#L2394-L2409) は `kind: GroupKind::Dca` を固定で作成し、`set_group_enabled`、`set_group_solo`、および `set_group_gain_db`（1530〜1574 行目）は `self.config.groups` を更新して `mark_dirty()` を呼び出す。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L3102-L3130) の `add_new_group` は Input グループのみを作成する。また [render_sidebar](../../crates/voxid-gui/src/app.rs#L4816-L5074) の `SidebarEmptyState::None` 分岐では全 `groups` を上側の Input 領域に描画し、下側の出力領域には `Monitor Out:` 行の後に `IoDirection::Output` チャンネルを平坦に並べるだけとなっており、Out グループ枠と未所属 Out ドロップ領域が存在しない。[render_sidebar_group_box](../../crates/voxid-gui/src/app.rs#L4630-L4814) の `on_drop::<DraggedChannel>` は `IoDirection::Input` のみを受け入れ、[render_channel_row](../../crates/voxid-gui/src/app.rs#L6436-L6440) は Input と Output の双方で `DraggedChannel` のドラッグを開始できる。
- [crates/voxid-cli/src/mixer_cmd.rs](../../crates/voxid-cli/src/mixer_cmd.rs#L35-L48) の `GroupKindArg` と `run_group`（300〜324 行目）は `GroupKind` を網羅的に分岐している。また [crates/voxid/tests/config.rs](../../crates/voxid/tests/config.rs#L104-L115) の `adr0001_i2_deterministic_serialization_order` は `to_toml_string()` を用いて出力デバイスを `GroupKind::Dca` へ入れたフィクスチャの正規化順を比較している（`validate()` は呼ばない）。

## 実装すること

本 ADR では、設定モデルと検証、音声エンジン同期、ブリッジと UI 状態、および左サイドバーの Virtual Outputs グループ操作 UI の 4 点を実装する。

### 1. `GroupKind::Output` と設定モデルの拡張および検証 (`crates/voxid`)

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `GroupKind` に `Output` バリアント（`#[serde(rename_all = "snake_case")]` により TOML 上は `"output"`）を追加し、`GroupKind::is_output(self) -> bool` 補助メソッドを設ける。
あわせて `ChannelGroup` に `#[serde(default, skip_serializing_if = "is_false")] pub monitor: bool` を追加し、`ChannelGroup::new` では `monitor: false` で初期化する。
`monitor` フィールドへ `#[serde(default, skip_serializing_if = "is_false")]` を付けることで、`monitor` キーが無い既存の `config.toml` は `monitor = false` として後方互換で読み込まれ、`monitor == false` のまま保存するときは従来とバイト単位で同一の TOML を出力する。

`check_mixer_state` では、`ChannelGroup::kind` に応じて `member_ids` の方向整合を検証する。
具体的には、`group.kind == GroupKind::Output` の場合は全メンバーが `outputs` に含まれなければならず、`inputs` に含まれる ID が指定されたときは新設の `ValidationError::GroupMemberDirectionMismatch` を返し、どちらにも存在しないときは従来の `ValidationError::DanglingGroupMember` を返す。
同様に、`group.kind` が `Dca` または `Link` の場合は全メンバーが `inputs` に含まれなければならず、`outputs` のみの ID が含まれるときは `ValidationError::GroupMemberDirectionMismatch` を返す。

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) では、`EditError` に `GroupDirectionMismatch { group_id: String, device_id: String }`、`OutputGroupOnlyOperation { id: String }`、および `InputGroupOnlyOperation { id: String }` を追加し、すべてのグループ操作で方向整合を強制する。
`assign_device_group` は `resolve_kind` で解決したデバイス種別と指定グループの `GroupKind::is_output()` が一致しない場合に `EditError::GroupDirectionMismatch` を返して元の `VoxidConfig` を変更せず、一致する場合のみ同一方向の他グループから対象 `device_id` を外して対象グループへ移動する。
`add_group_member` も対象グループの方向とメンバーのデバイス種別の不一致を `EditError::GroupDirectionMismatch` で拒否し、`reorder_input_and_group` は `target_group_id` に `GroupKind::Output` が指定された場合に `EditError::GroupDirectionMismatch` を返す。
さらに `set_group_monitor(config, id, monitor)` を追加して `GroupKind::Output` のみで `monitor` 更新を許可し、`set_group_solo` は `GroupKind::Output` に対して `EditError::InputGroupOnlyOperation` を返す。
あわせて [crates/voxid-cli/src/mixer_cmd.rs](../../crates/voxid-cli/src/mixer_cmd.rs) の `GroupKindArg` に `Output` を追加し、`run_group` の列挙表示へ `"output"` を対応させる。

### 2. `AudioEngineRuntime` と `AudioGraph` での Out グループ同期

[crates/voxid/src/mixer/types.rs](../../crates/voxid/src/mixer/types.rs) の `DcaGroupConfig` に `#[serde(default, skip_serializing_if = "is_false")] pub monitor: bool` を追加し、`OutputBusConfig` に `#[serde(default, skip_serializing_if = "Option::is_none")] pub group_id: Option<GroupId>` を追加する。
[crates/voxid/src/mixer/snapshot.rs](../../crates/voxid/src/mixer/snapshot.rs) の `MixerSnapshot::validate` は `bus.group_id` が `Some(gid)` のとき `group_ids` に存在することを確かめ、存在しない場合は `MixerError::UnknownBusGroupReference` を返す。

[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) の `config_to_snapshot` は、`norm.groups` から `GroupKind::Dca` に加えて `GroupKind::Output` も `DcaGroupConfig` へ変換し、`group_ids` の対応を維持したまま `snap.groups` へ格納する。
そのうえで `norm.inputs` の `group_id` は従来どおり `g.kind == GroupKind::Dca` のみから解決し、`norm.outputs` の `OutputBusConfig::group_id` は `g.kind == GroupKind::Output && g.member_ids.contains(&o.id)` から解決する。
この構成により、`AudioEngineRuntime::group_id(&str)` と `GuiEngineBridge::group_config_id(GroupId)` が指す `GroupId(idx as u32)` は `norm.groups` のインデックス上で常に一致し、既存の Input 側 DCA グループの挙動は変化しない。

[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) の `EngineCommand` に `SetGroupMonitor { id: GroupId, monitor: bool }` を追加し、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs) の `GraphGroup` へ `monitor: bool` を、`GraphBus` へ `group_idx: Option<usize>` を追加する。
`AudioGraph::drain_commands` では `SetGroupEnabled` が再有効化時（`enabled == true && !group.muted`）にも `group.master_gain_linear` へスムージング復帰するように修正し、`SetGroupMonitor` で `group.monitor` を更新する。
`AudioGraph::process_block` では、レガシーミキサー経路と `compiled_graph` 経路の双方でブロックごとに `self.groups` のゲインスムーサーを進め、出力バスの処理時に所属グループのゲイン（無効またはミュート時は `0.0`）をバス出力へ乗算し、`!any_solo && (bus.monitor || group_monitor)`（`compiled_graph` 経路では `bus.monitor || group_monitor`）の条件でモニター出力へ合算する。

### 3. `GuiEngineBridge` と `VoxidShellState` の方向チェック付き同期と保存

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `IoGroup` に `pub direction: IoDirection` と `pub monitor: bool` を追加し、`VoxidShellState::set_group_monitor(&mut self, id: GroupId, monitor: bool)` を設ける。
`VoxidShellState::assign_channel_group` は戻り値を `bool` とし、`group_id` が `Some(gid)` のときは対象チャンネルの `direction` と対象グループの `direction` が一致する場合のみ所属を更新し、不一致または未存在時は状態を変更せず `false` を返す。

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) には次の拡張を行う。

- **グループ生成と ID 採番**: `next_unique_group_id_for_kind(&self, kind: GroupKind) -> (String, String)` と `add_group_with_kind(&mut self, id: &str, name: &str, kind: GroupKind) -> Result<(), EngineError>` を追加する。`GroupKind::Output` は `"out-grp-{n}"` と `"Out Group {n}"` を生成して `edit::create_group` と `apply_structural_config` により即時保存とエンジン再読込を行い、既存の `next_unique_group_id` と `add_group` は `GroupKind::Dca` へ委譲する。
- **状態同期**: `sync_into_shell_state` は `IoGroup` に `direction`（`Output` なら `IoDirection::Output`、それ以外は `IoDirection::Input`）と `monitor: g.monitor` を設定する。さらに `inputs` の `group_id` は `g.kind != GroupKind::Output` のグループのみから、`outputs` の `group_id` は `g.kind == GroupKind::Output` のグループのみから解決して設定する。
- **パラメータ更新の 5 秒デバウンス保存**: `set_group_monitor(&mut self, id: GroupId, monitor: bool)` を追加し、対象が `GroupKind::Output` であることを検証したうえで `grp.monitor` を更新し、`self.mark_dirty()` と `EngineCommand::SetGroupMonitor` を実行する。`set_group_solo` は対象が `GroupKind::Output` のとき `Err(EngineError::InvalidConfig(...))` を返して `mark_dirty()` を呼ばない。既存の `set_group_enabled` と `set_group_gain_db` は Out グループに対してもそのまま `self.config.groups` を更新し、[ADR 0072](0072-immediate-config-save-on-edit.md) の `mark_dirty()` による 5 秒デバウンスと終了時フラッシュで保存する。
- **構造変更の即時保存と同期**: `assign_device_group`、`rename_group`、および `remove_group` は Out グループに対しても既存の `apply_structural_config` 経路で `config.toml` の即時保存と `AudioEngineRuntime::reload_config`（`AttachedClient` 時は `IpcRequest::ReloadConfig`）を実行する。入力と出力の誤混入時は `edit::assign_device_group` のエラーにより `config.toml` とエンジンを変更せず拒否する。

### 4. 左サイドバー Virtual Outputs セクションの Out グループ UI とドラッグ＆ドロップ (`crates/voxid-gui`)

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` に `add_new_output_group(&mut self)` と `apply_group_monitor(&mut self, gid: GroupId, monitor: bool)` を追加し、`render_sidebar`、`render_sidebar_group_box`、および `render_inspector` を拡張する。

第一に、`render_sidebar` の `SidebarEmptyState::None` 分岐では、上側の Input 領域で描画するグループを `group.direction == IoDirection::Input` に限定し、Out グループが Input 領域へ混入して描画されないようにする。
`unassigned-drop-zone` と `input-top-drop-zone` は従来どおり `IoDirection::Input` のみを受け入れ、`IoDirection::Output` のドロップを拒否する。

第二に、`render_sidebar` の出力領域（上側の区切り線以降）に `virtual-outputs-header` 行（見出し `"Virtual Outputs"` および `+ Out Group` ボタン `add-out-grp`）を配置し、既存の `Monitor Out:` 行の後に Out グループ一覧（`group.direction == IoDirection::Output`）と未所属 Output ドロップ領域 `output-unassigned-drop-zone` を描画する。
`output-unassigned-drop-zone` は未所属の `IoDirection::Output` チャンネル（`c.group_id.is_none()` かつ `filtered_ids` に含まれる行）を `outputs` の正規順で描画し、未所属 Output が空かつ Out グループが 1 つ以上ある場合はプレースホルダ `"Drop output here to unassign"` を表示する。
`DraggedChannel` が `output-unassigned-drop-zone` 上へドラッグされたときは青色の枠線と背景色でハイライトし、ドロップされたチャンネルが `IoDirection::Output` のときのみ `assign_channel_group(cid, None)` を呼んで未所属へ解除し、`IoDirection::Input` のときは `last_error` を設定して拒否する。

第三に、`render_sidebar_group_box` を `group.direction` に応じて分岐させる。
グループ枠（`group-drop-{gid}`）の `on_drop::<DraggedChannel>` は `ch.direction == group.direction` のときのみ `assign_channel_group(cid, Some(gid))` を実行し、方向が一致しないチャンネル（Input を Out グループへ、または Output を Input グループへドロップした場合）は拒否して `last_error` を設定し、状態と `config.toml` を変更しない。
また、`DraggedAsset` の受け入れ（`drag_over::<DraggedAsset>` と `on_drop::<DraggedAsset>`）は `group.direction == IoDirection::Input` のグループのみに付与し、Out グループでは無効とする。
グループヘッダ行（`group-row-{gid}`）には、Input と Out の双方で折りたたみボタン（`grp-collapse-{gid}`）、ダブルクリックでインライン編集を開始できる名前表示（`grp-name-{gid}`）、`ON` トグル（`grp-en-{gid}`）、および `Del` ボタン（`grp-del-{gid}`）を共通配置し、中央の操作ボタンだけを方向に応じて Input グループは `S`（`grp-solo-{gid}`）、Out グループは `MON`（`grp-mon-{gid}`）に切り替える。
あわせて、`render_inspector` の `SelectionTarget::Group(gid)` 分岐では、既存のタイトルダブルクリックおよび `Rename` ボタン、削除ボタン、および `-3 dB` と `+3 dB` のゲイン調整に加えて、Out グループ選択時には `ON` と `Monitor` のトグルも表示してインスペクタから直接操作できるようにする。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- Output チャンネル同士および Out グループ同士のドラッグ＆ドロップによる表示順序の任意並び替え（`VoxidConfig::output_order` のような新規順序フィールドは導入せず、`outputs` と `groups` の正規順序に従う）。
- Input チャンネルと Output チャンネルの双方を同時に所属させられる混合グループ。
- 物理モニターデバイス選択（`Monitor Out:`）自体のグループ化や、複数モニター出力先の同時割り当て。
- 新規 `IpcRequest` バリアントの追加（Out グループの構造変更は既存の `IpcRequest::ReloadConfig` と `config.toml` 同期で完結させる）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に追加および変更する型定義は次のとおりである。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    Dca,
    Link,
    Output,
}

impl GroupKind {
    #[must_use]
    pub const fn is_output(self) -> bool {
        matches!(self, GroupKind::Output)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelGroup {
    pub id: String,
    pub name: String,
    pub kind: GroupKind,
    #[serde(default)]
    pub member_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub gain_db: f32,
    pub mute: bool,
    #[serde(default)]
    pub solo: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub monitor: bool,
}

pub enum ValidationError {
    // 既存バリアントは変更しない
    GroupMemberDirectionMismatch {
        group_id: String,
        member_id: String,
    },
}
```

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs)、[crates/voxid/src/mixer/types.rs](../../crates/voxid/src/mixer/types.rs)、および [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) に追加する型と関数は次のとおりである。

```rust
// crates/voxid/src/edit.rs
pub enum EditError {
    // 既存バリアントは変更しない
    GroupDirectionMismatch { group_id: String, device_id: String },
    OutputGroupOnlyOperation { id: String },
    InputGroupOnlyOperation { id: String },
}

pub fn set_group_monitor(
    config: &VoxidConfig,
    id: &str,
    monitor: bool,
) -> Result<VoxidConfig, EditError> { /* ... */ }

// crates/voxid/src/mixer/types.rs
pub struct DcaGroupConfig {
    pub id: GroupId,
    pub name: String,
    pub collapsed: bool,
    pub enabled: bool,
    pub muted: bool,
    pub solo: bool,
    pub master_gain_db: f32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub monitor: bool,
}

pub struct OutputBusConfig {
    pub id: BusId,
    pub name: String,
    pub master_gain_db: f32,
    pub muted: bool,
    pub monitor: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<GroupId>,
}

pub enum MixerError {
    // 既存バリアントは変更しない
    UnknownBusGroupReference {
        bus_id: BusId,
        group_id: GroupId,
    },
}

// crates/voxid/src/engine/mod.rs
pub enum EngineCommand {
    // 既存バリアントは変更しない
    SetGroupMonitor { id: GroupId, monitor: bool },
}
```

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs)、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)、および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に追加および変更する型とメソッドは次のとおりである。

```rust
// crates/voxid/src/ui_state/mod.rs
#[derive(Debug, Clone, PartialEq)]
pub struct IoGroup {
    pub id: GroupId,
    pub name: String,
    pub direction: IoDirection,
    pub collapsed: bool,
    pub enabled: bool,
    pub solo: bool,
    pub monitor: bool,
    pub gain_db: f32,
    pub member_ids: Vec<ChannelId>,
}

impl VoxidShellState {
    pub fn assign_channel_group(&mut self, channel_id: ChannelId, group_id: Option<GroupId>) -> bool { /* ... */ }
    pub fn set_group_monitor(&mut self, id: GroupId, monitor: bool) { /* ... */ }
}

// crates/voxid-gui/src/bridge.rs
impl GuiEngineBridge {
    pub fn next_unique_group_id_for_kind(&self, kind: GroupKind) -> (String, String) { /* ... */ }
    pub fn add_group_with_kind(&mut self, id: &str, name: &str, kind: GroupKind) -> Result<(), EngineError> { /* ... */ }
    pub fn set_group_monitor(&mut self, id: GroupId, monitor: bool) -> Result<(), EngineError> { /* ... */ }
}

// crates/voxid-gui/src/app.rs
impl VoxidApp {
    fn add_new_output_group(&mut self) { /* ... */ }
    fn apply_group_monitor(&mut self, gid: GroupId, monitor: bool) { /* ... */ }
}
```

## 不変条件

- `I1`: Input グループ（`GroupKind::Dca` または `GroupKind::Link`）には `inputs` のデバイスのみを、Out グループ（`GroupKind::Output`）には `outputs` のデバイスのみを所属させられ、設定検証（`VoxidConfig::validate`）、編集関数（`edit::assign_device_group`、`edit::add_group_member`、`edit::reorder_input_and_group`）、ブリッジ（`GuiEngineBridge::assign_device_group`）、UI 状態（`VoxidShellState::assign_channel_group`）、およびサイドバードロップハンドラのいずれの層でも Input と Output の混入を拒否して元の設定と状態を不変に保つ。
- `I2`: Output チャンネルを `group-drop-{gid}`（Out グループ）または `output-unassigned-drop-zone` へドラッグ＆ドロップすると単一所属の原則でグループ所属の作成、他 Out グループへの移動、および未所属への解除が完結し、構造変更（Out グループの作成、削除、リネーム、所属変更）は即時保存とエンジン再読込により、非構造変更（Out グループの `enabled`、`gain_db`、`monitor`）は [ADR 0072](0072-immediate-config-save-on-edit.md) の `mark_dirty()` による 5 秒デバウンスと終了時フラッシュにより `config.toml` へ永続化され、再起動後の `GuiEngineBridge::startup` と `sync_into_shell_state` で復元される。
- `I3`: `GroupKind::Output` と `ChannelGroup::monitor` の導入は、既存の Input グループおよび `monitor` キーが無い旧 `config.toml` の読み込み、バイト同一な正規化シリアライズ（`monitor == false` の場合）、`ChannelId` と `InputId` の対応、ならびに既存 Input グループの有効化とゲインとソロ制御を一切破壊しない。

境界の入力に対する期待動作を次の表に示す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| Input チャンネルを Out グループ枠 `group-drop-{gid}` または `output-unassigned-drop-zone` へドロップ、あるいは `edit::assign_device_group` で Input ID へ `GroupKind::Output` を指定 | 拒否（エラー返却と `last_error` 設定）され、`config.groups`、`state.groups`、および `config.toml` は変更されない | I1 |
| Output チャンネルを Input グループ枠 `group-drop-{gid}`、Input 領域の `unassigned-drop-zone`、または `input-top-drop-zone` へドロップ、あるいは `edit::assign_device_group` で Output ID へ `GroupKind::Dca` を指定 | 拒否され、`config.groups`、`state.groups`、および `config.toml` は変更されない | I1 |
| 0 件の Out グループ状態で `+ Out Group`（`add-out-grp`）を押下し、続けてインラインリネームで `"  Stream Mix  "` を確定 | `GroupKind::Output` のグループが `"Stream Mix"` として作成され、Virtual Outputs 領域へ描画されて `config.toml` に保存される | I2 |
| 未所属 Output `bus-1` を Out グループ A へドロップ、続いて別の Out グループ B へドロップ、最後に `output-unassigned-drop-zone` へドロップ | A の `member_ids` へ入り、次に A から外れて B へのみ移動し、最後に未所属領域へ戻る | I2 |
| 折りたたまれた（`collapsed == true`）Out グループ枠へ未所属 Output `bus-1` をドロップ | 折りたたみ状態でも受け入れられ、`bus-1` がその Out グループの `member_ids` へ追加される | I2 |
| Out グループの `ON/OFF`、ゲイン、または `MON` を変更した直後に `pending_save()` を確認し、デバウンス期限到達後（または `shutdown()` 時）に再起動 | 変更直後は `pending_save() == true` かつ `AudioGraph` 出力へ即時反映され、保存後の再起動で `enabled`、`gain_db`、`monitor`、および所属が復元される | I2 |
| `GroupKind::Output` と `monitor` キーを含まない旧 `config.toml`（既存 Input グループのみ）を読み込み、`to_toml_string()` と `AudioEngineRuntime` を実行 | エラーなく読み込まれて従来どおりの TOML 文字列と Input グループ音声処理を維持し、Input 領域には Input グループのみが描画される | I3 |

## 受けいれ条件

- `A1`: 左サイドバー Virtual Outputs 領域の `+ Out Group` から Out グループを作成し、折りたたみ、インラインリネーム（空文字と空白のみは拒否）、`ON/OFF`、ゲイン、`MON`、および同意確認付き削除を行える。
- `A2`: Output チャンネルを Out グループ枠へドラッグ＆ドロップして所属および別 Out グループへの移動ができ、`output-unassigned-drop-zone` へのドロップで未所属へ戻せるとともに、Input と Output の交差ドロップおよび API レベルの誤混入が拒否される。
- `A3`: Out グループの構造変更が即時保存と `AudioEngineRuntime` 同期で、状態変更（`ON/OFF`、ゲイン、`MON`）が [ADR 0072](0072-immediate-config-save-on-edit.md) 準拠の `mark_dirty()` 5 秒デバウンスと終了時フラッシュで `config.toml` へ永続化され、再起動後に復元され、既存の Input グループと旧 `config.toml` のテストを含む `cargo test -p voxid` と `cargo test -p voxid-gui` がすべてパスする。

## テスト設計

単体テストおよび結合テストを `crates/voxid/tests/adr0089_output_groups.rs` および `crates/voxid-gui/tests/adr0089_gui_output_groups.rs` に実装し、実装に先立ってテストを作成する。

- `adr0089_i1_config_and_edit_reject_input_output_group_cross_contamination`: `VoxidConfig::validate`、`edit::assign_device_group`、`edit::add_group_member`、`edit::reorder_input_and_group`、`edit::set_group_monitor`、および `edit::set_group_solo` を対象に、Input ID と `GroupKind::Output` の組み合わせおよび Output ID と `GroupKind::Dca` または `GroupKind::Link` の組み合わせがエラーで拒否され、元設定が不変であることを検証する（`I1`）。
- `adr0089_i2_a3_audio_graph_output_group_gain_enable_and_monitor_sync`: `AudioEngineRuntime` と `AudioGraph` を用い、Out グループに属する出力バスの信号に対して `SetGroupGainDb`、`SetGroupEnabled`（無効化と再有効化）、および `SetGroupMonitor` がレガシー経路と `compiled_graph` 経路の双方で正しく作用し、未所属出力バスには影響しないことを検証する（`I2`, `A3`）。
- `adr0089_i3_legacy_config_roundtrip_and_existing_input_group_preservation`: `GroupKind::Output` および `monitor` フィールドが無い既存の `config.toml` を読み込み、`to_toml_string()` が従来とバイト単位で一致すること、ならびに Out グループを混在させても既存 Input グループの `DcaGroupConfig`、ゲイン、およびソロ制御が破壊されないことを検証する（`I3`）。
- `adr0089_i1_i2_a1_a2_a3_gui_sidebar_output_groups_drag_persist_and_restart`: `#[gpui::test]` 上の `VoxidApp` と `GuiEngineBridge` を用い、`add_new_output_group` による Out グループ作成（Virtual Outputs 側にのみ描画され Input 領域に出ないこと）、インラインリネームと空名拒否、折りたたみ、Output チャンネルの所属と別 Out グループへの移動と `output-unassigned-drop-zone` への解除、Input と Output の交差割り当て拒否（`last_error` 設定と `config.toml` 無変更）、`apply_group_enabled` と `apply_group_gain_db` と `apply_group_monitor` による `mark_dirty()` 5 秒デバウンス保存、ならびに再起動後の `VoxidApp::new_with_config_and_runtime_dir` による Out グループ構成の復元を検証する（`I1`, `I2`, `A1`, `A2`, `A3`）。

手作業での確認手順として、`voxid-gui` を起動して複数の Virtual Output を追加し、`Virtual Outputs` ヘッダ横の `+ Out Group` から Out グループを作成してダブルクリックでリネームすること、Output チャンネルを Out グループ枠へドラッグ＆ドロップして所属と折りたたみを確かめること、Input チャンネルを Out グループ枠へドラッグしたときに拒否されて混入しないこと、Out グループの `ON/OFF`、ゲイン、および `MON` の切り替えがモニター出力とバス出力へ効くこと、およびアプリ再起動後も Out グループの所属と設定が復元されることを確認する。

## トレードオフ

Out グループを `ChannelGroup` とは別の配列（例: `output_groups: Vec<ChannelGroup>`）へ分離せず、既存の `VoxidConfig::groups` 上に `GroupKind::Output` として統一した。
配列を分離する案では `Dca` と `Output` を型レベルで分けられる一方、`config.toml` のスキーマ、CLI の `group` コマンド、`VoxidShellState::groups`、`SelectionTarget::Group(GroupId)`、およびインスペクタの編集導線を二重に管理する必要が生じる。
既存の `groups` 配列に `GroupKind::Output` を加えて方向整合を検証する設計により、既存のグループ削除、リネーム、インスペクタ、および永続化基盤をそのまま再利用しつつ、設定検証と編集 API と UI の全層で Input と Output の誤混入を確実に防げる。

また、Out グループの作成ボタンを上部ツールバーの `+ Group` と統合して選択対象で切り替えるのではなく、`Virtual Outputs` ヘッダ横に独立した `+ Out Group` ボタンとして配置した。
選択状態に応じて `+ Group` の挙動を切り替える案は、直前に選択していた対象によって作成されるグループ種別が変わり誤作成を招きやすく、既存の `+ Group` による Input グループ作成フローとも曖昧になる。
`Virtual Outputs` セクション内に `+ Out Group` を明示配置することで、利用者は作成先を迷わず視覚的に把握でき、従来の `+ Group` 操作の互換性も保てる。

## 参考文献

- [ADR 0001: クレート分割構成、プレーンテキスト TOML 設定管理、および CLI 基盤](0001-crate-layout-cli-and-plaintext-config.md)
- [ADR 0012: サイドバーのドラッグ＆ドロップによるグループ管理および入出力とグループ名のインライン編集](0012-gui-drag-group-and-device-rename.md)
- [ADR 0072: 全編集操作の 5 秒デバウンス保存統合と終了時確実フラッシュ](0072-immediate-config-save-on-edit.md)
- [ADR 0078: 左サイドバー Input チャンネルのドラッグ＆ドロップ並び替えと最上部移動](0078-sidebar-input-drag-reorder-to-top.md)
- [voxid 仕様書](../specifications.md)
