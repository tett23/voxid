# ADR 0099: 左サイドバー Input と Output 共通の並び替えとグループ移動および Out 側ドラッグ＆ドロップ統一

Status: proposed

## 文脈

現在の `voxid-gui` では、左サイドバーの Input 側に対して [ADR 0078](0078-sidebar-input-drag-reorder-to-top.md) により、最上部ドロップゾーン `input-top-drop-zone`、各 Input 行の上下判定（`Before` と `After`）による挿入ドロップ、`effective_input_order` に基づく未所属行とグループボックスの混在描画、および末尾の `unassigned-drop-zone` が実装されている。
一方で、左サイドバーの Virtual Outputs（Output）側には [ADR 0089](0089-sidebar-output-channel-groups.md) で Out グループ（`GroupKind::Output`）が導入されたものの、表示順の永続化とドラッグ＆ドロップによる並び替えが見送られていた。

そのため、Out 側では 2 つの操作上の問題と、コード構造上の重複が生じている。
第一に、Output 領域には最上部ドロップゾーンが存在せず、すべての Out グループが常に未所属 Output より上に固定描画されるため、Output デバイスをドラッグでいちばん上へ移動できない。
第二に、Output 行には行単位の `drag_over` と `on_drop` が付与されておらず、Out グループ内の Output 行へ別の Output をドラッグ＆ドロップして挿入位置や所属を変える操作がきかない。
さらに、Input 側の並び替えロジックが `crates/voxid`、`crates/voxid-gui/src/bridge.rs`、および `crates/voxid-gui/src/app.rs` の各層で Input 専用として実装されており、サイドバーの描画とドロップ処理が Input と Output で重複し、乖離している。

そこで本 ADR では、`VoxidConfig::output_order` を追加したうえで、純粋編集関数、UI 状態、エンジンブリッジ、および左サイドバー描画を方向パラメータ付きの共通ヘルパへ統一し、Out 側の先頭移動およびグループへのドラッグ＆ドロップを Input 側と同等に動作させる。

## 調査した事項

`main` ブランチ（コミット `484e2cc`）および [ADR 0078](0078-sidebar-input-drag-reorder-to-top.md) と [ADR 0089](0089-sidebar-output-channel-groups.md) を調査し、以下の事実を確かめた。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L30-L35) および [effective_input_order](../../crates/voxid/src/config.rs#L2297-L2342) では、`VoxidConfig` が `input_order: Vec<String>` と `effective_input_order()` を持ち、`normalized()` が存在しない識別子と重複のみを除去して相対順を保つ。しかし `outputs` に対応する `output_order` フィールドは存在しない。
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L654-L747) の `InputReorderTarget`、`ensure_input_device`、および `reorder_input_and_group` は `inputs` のみを対象としており、出力デバイス ID を渡すと `EditError::InputOnlyOperation` を返し、`GroupKind::Output` を渡すと `EditError::GroupDirectionMismatch` を返す。また [add_device](../../crates/voxid/src/edit.rs#L198-L204)、[add_file_audio_input](../../crates/voxid/src/edit.rs#L280-L282)、および [remove_device](../../crates/voxid/src/edit.rs#L337-L354) は `DeviceKind::Input` に対してのみ `input_order` を保守している。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L371) および [reorder_input_channel](../../crates/voxid/src/ui_state/mod.rs#L564-L640) では、`ShellInputPlacement` と `VoxidShellState::reorder_input_channel` が `IoDirection::Input` のみをフィルタして並び替え、出力チャンネルに対しては `false` を返す。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1276-L1346) の `sync_into_shell_state` は、入力を `effective_input_order()` の順で走査して `ChannelId(idx as u32)` を割り当てる一方、出力は `self.config.outputs.iter().enumerate()` の順で走査して `ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32)` を割り当てている。同ファイルの [reorder_input_channel](../../crates/voxid-gui/src/bridge.rs#L2888-L2967) は `cid.0 >= OUTPUT_CHANNEL_ID_OFFSET` および `anchor_cid.0 >= OUTPUT_CHANNEL_ID_OFFSET` をエラーで拒否し、[crates/voxid-gui/tests/adr0088_waveform_continuity.rs](../../crates/voxid-gui/tests/adr0088_waveform_continuity.rs#L38-L67) の `ALLOWED_STRUCTURAL_CALLERS` に `"reorder_input_channel"` として登録されている。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5275-L5429) の `render_sidebar`（`SidebarEmptyState::None` 分岐）は、Input 側に `input-top-drop-zone`、グループ前後への未所属 Input 混在描画、および `reorder_input_channel`（`ShellInputPlacement::Bottom`）呼び出し付きの `unassigned-drop-zone` を備える。これに対し Output 側（[5510〜5568 行目](../../crates/voxid-gui/src/app.rs#L5510-L5568)）には最上部ドロップゾーンが無く、常に全 `output_groups` を先に描画してから `output-unassigned-drop-zone`（`assign_channel_group(cid, None)` のみを呼ぶ）を描画する。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5005-L5040) の `render_sidebar_group_box` は `group-drop-{gid}` に `drag_over::<DraggedChannel>` と `on_drop`（`assign_channel_group`）を付与しているが、グループ行 `group-row-{gid}` 自体をドラッグする `on_drag` は Input と Output の双方に存在しない。さらに [render_channel_row](../../crates/voxid-gui/src/app.rs#L6938-L6997) は `ch.direction == IoDirection::Input` の場合だけ `input_row_bounds` への矩形記録、`drag_over::<DraggedChannel>`、および `on_drop`（`Before` と `After` 判定）を付与しているため、Output 行へのドロップはすべて無視される。

## 実装すること

本 ADR では、設定と純粋編集関数の共通化、UI 状態とブリッジの共通化、および左サイドバー UI の統一と Out 側ドラッグ＆ドロップ修正の 3 点を実装する。

### 1. `VoxidConfig::output_order` と共通編集関数 `reorder_channel_and_group` (`crates/voxid`)

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoxidConfig` に、出力チャンネルの UI 表示順を `OutputDevice::id` の配列で保持する `output_order: Vec<String>` を追加する。
フィールドには `#[serde(default, skip_serializing_if = "Vec::is_empty")]` を付与し、`output_order` を持たない既存の `config.toml` を後方互換で読み込み、未並び替え状態では従来とバイト単位で同一の TOML を出力する。
あわせて `VoxidConfig::effective_output_order(&self) -> Vec<String>` を追加し、`effective_input_order` と共通の内部ヘルパで有効な順序を解決する。
`VoxidConfig::normalized` は `output_order` についても `input_order` と同様にアルファベット順へ並べ替えず、`outputs` に存在しない識別子と重複要素のみを取り除く。

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) には、方向パラメータ `DeviceKind` を受け取る共通関数 `reorder_channel_and_group` と配置指定型 `ChannelReorderTarget` を定義する。
既存の `InputReorderTarget` は `ChannelReorderTarget` の型エイリアスとし、`reorder_input_and_group` は `reorder_channel_and_group(config, DeviceKind::Input, ...)` へ委譲する後方互換ラッパーとして維持する。
`reorder_channel_and_group` は次の手順で検証と更新を行う。

- **方向一致のデバイス検証**: `direction == DeviceKind::Input` なら `source_id` と `anchor_id` が `config.inputs` に存在することを検証し（`outputs` のみの ID には `EditError::InputOnlyOperation`、未存在には `EditError::DeviceNotFound`）、`direction == DeviceKind::Output` なら `config.outputs` に存在することを検証する（`inputs` のみの ID には新設の `EditError::OutputOnlyOperation`、未存在には `EditError::DeviceNotFound`）。
- **方向一致のグループ検証**: `target_group_id` に `Some(Some(gid))` が指定された場合は `config.groups` に存在することを確かめ（未存在は `EditError::GroupNotFound`）、`target_group.kind.is_output() != (direction == DeviceKind::Output)` のときは `EditError::GroupDirectionMismatch` を返して元の設定を変更しない。
- **表示順とグループ所属の更新**: `effective_input_order` または `effective_output_order` から `source_id` を取り除いて `Top`、`Bottom`、`Before(anchor_id)`、または `After(anchor_id)` の位置へ挿入し、対応する順序フィールドを更新する。`target_group_id` が `Some(...)` の場合は、`direction` に一致するグループ（`group.kind.is_output() == (direction == DeviceKind::Output)`）からのみ `source_id` を外し、指定があれば対象グループの `member_ids` へ追加する。

さらに、`edit::add_device` で `DeviceKind::Output` を追加したときは `next.output_order` が非空であれば末尾へ追加し、`edit::remove_device` で `DeviceKind::Output` を削除したときは `next.output_order` から該当識別子を除去する。

### 2. `VoxidShellState` と `GuiEngineBridge` の共通化 (`crates/voxid`, `crates/voxid-gui/src/bridge.rs`)

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) に共通配置型 `ReorderPlacement`（既存の `ShellInputPlacement` は型エイリアスとして維持）と共通メソッド `VoxidShellState::reorder_channel` を追加する。
`reorder_channel` は移動元 `cid` の `direction`（`IoDirection::Input` または `IoDirection::Output`）を取得し、`Before(anchor)` と `After(anchor)` の参照先が同じ `direction` であること、および `target_group` の `IoGroup::direction` が同じ `direction` であることを検証する。
そのうえで `self.channels` 内の対象 `direction` 要素だけを並び替え、他方の `direction` 要素の順序は変更せず、必要に応じて `assign_channel_group` を呼ぶ。
既存の `reorder_input_channel` は `IoDirection::Input` を確認したうえで `reorder_channel` へ委譲するラッパーとして残す。

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) では次の 3 点を変更する。

- **出力表示順の同期**: `sync_into_shell_state` で `self.config.outputs` を直接走査する代わりに `self.config.effective_output_order()` の順で出力識別子を辿り、各識別子の `self.config.outputs` 上の正規インデックス `canonical_idx` から `ChannelId(OUTPUT_CHANNEL_ID_OFFSET + canonical_idx as u32)` と `BusId(canonical_idx as u32)` の対応を維持したまま `state.channels` へ登録する。これにより、Output 側の並び替え前後でも音声出力、バスゲイン、ミュート、モニター、および選択対象 `selected_target` が一切ずれない。
- **共通メソッド `reorder_channel`**: `ReorderInputOutcome` を `ReorderChannelOutcome`（`ReorderInputOutcome` は型エイリアスとして維持）へ一般化し、`GuiEngineBridge::reorder_channel(&mut self, cid: ChannelId, placement: ReorderPlacement, target_group: Option<Option<GroupId>>) -> Result<ReorderChannelOutcome, EngineError>` を追加する。`cid.0 >= OUTPUT_CHANNEL_ID_OFFSET` かどうかで `DeviceKind::Output` と `DeviceKind::Input` を判定し、`anchor_cid` の方向一致を検証したうえで `edit::reorder_channel_and_group` を呼び出す。グループ変更を伴う場合は `self.apply_structural_config(next)` を実行し、順序変更のみの場合は `self.config = next.normalized(); self.mark_dirty();` で [ADR 0072](0072-immediate-config-save-on-edit.md) のデバウンス保存へ渡す。既存の `reorder_input_channel` は互換ラッパーとして維持する。
- **`ADR 0088` 呼び出し元一覧の更新**: [crates/voxid-gui/tests/adr0088_waveform_continuity.rs](../../crates/voxid-gui/tests/adr0088_waveform_continuity.rs#L38-L67) の `ALLOWED_STRUCTURAL_CALLERS` に `"reorder_channel"` を反映する。

### 3. 左サイドバー描画と行ドロップの統一 (`crates/voxid-gui/src/app.rs`)

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` が持つ `input_row_bounds` を、Input と Output 双方の行矩形を記録する `channel_row_bounds: Rc<RefCell<HashMap<ChannelId, Bounds<Pixels>>>>` へ置き換える。
また、`VoxidApp::reorder_channel(&mut self, cid: ChannelId, placement: ReorderPlacement, target_group: Option<Option<GroupId>>)` を追加し、`reorder_input_channel` は互換ラッパーとする。

`render_sidebar` における Input 領域と Output 領域の一覧描画は、方向 `IoDirection` を引数に取る共通ヘルパ `render_sidebar_channel_section` へ統合する。
共通ヘルパは、対象方向に応じて次の要素を順に構築する。

1. **最上部ドロップゾーン**: `IoDirection::Input` では `input-top-drop-zone`、`IoDirection::Output` では `output-top-drop-zone`（最小高さ `20.0` px）を配置する。`DraggedChannel` ドロップ時は方向一致を確認して `reorder_channel(cid, ReorderPlacement::Top, Some(None))` を呼び、グループ所属を解除して最上部（表示順インデックス `0`）へ移動する。方向不一致時は `last_error` を設定して拒否する。
2. **表示順連動のグループと未所属行の混在描画**: `channels` 内の対象方向チャンネルを先頭から走査し、最後のグループ所属チャンネルより前に現れた未所属チャンネルはグループ群の上または間に描画し、グループ所属チャンネルが現れた時点でそのグループのボックス（`render_sidebar_group_box`）を 1 回だけ描画する。未描画のまま残ったグループや空グループは、従来のグループ順で末尾ドロップゾーンの直前に描画する。
3. **末尾未所属ドロップゾーン**: `IoDirection::Input` では `unassigned-drop-zone`（`DraggedAsset` ドロップも継続して受け入れる）、`IoDirection::Output` では `output-unassigned-drop-zone` を配置する。`DraggedChannel` ドロップ時は方向一致を確認して `reorder_channel(cid, ReorderPlacement::Bottom, Some(None))` を呼び、グループから外して末尾へ移動する。方向不一致時は `last_error` を設定して拒否する。

`render_sidebar_group_box` は Input と Output の双方で `group-drop-{gid}` の `on_drop::<DraggedChannel>` を共有し、方向が一致する場合のみ `assign_channel_group(cid, Some(gid))` を実行し、不一致時は `last_error` を設定して拒否する。
さらに `render_channel_row` の `ch.direction == IoDirection::Input` 条件を外し、Input と Output の双方の行に対して `channel_row_bounds` への矩形記録、`drag_over::<DraggedChannel>`、および `on_drop::<DraggedChannel>` を付与する。
`on_drop` では `cx.stop_propagation()` を呼んだうえで、自己ドロップ（`dragged.channel_id == cid`）を無視し、ドラッグ元チャンネルとドロップ先行チャンネルの `direction` が異なる場合は `last_error` を設定して拒否する。
方向が一致する場合は、ドロップ座標と矩形中心の比較から `Before(cid)` または `After(cid)` を選び、移動先グループとしてドロップ先行の `group_id` を渡して `reorder_channel` を呼ぶ。
これにより、Output グループ内の行や未所属 Output 行へのドロップで、任意位置への並び替えとグループ内外の移動が Input 側と同一の挙動で動作する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- グループヘッダ行 `group-row-{gid}` 自体をドラッグしてグループ同士の表示順を並び替える機能（Input 側にも未実装であり、本 ADR ではチャンネルの並び替えとグループ所属変更および In と Out のコード共有に限定する）。
- Input チャンネルを Output グループまたは Output ドロップゾーンへドロップする操作、および Output チャンネルを Input グループまたは Input ドロップゾーンへドロップする操作。
- 1 つのグループを複数のブロックへ分割して間に未所属チャンネルを挟む表示。
- 新規 CLI サブコマンドや `IpcRequest` バリアントの追加。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) および [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) に追加および変更する型定義は次のとおりである。

```rust
// crates/voxid/src/config.rs
pub struct VoxidConfig {
    // ... 既存フィールド
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_order: Vec<String>,
    #[serde(default)]
    pub outputs: Vec<OutputDevice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_order: Vec<String>,
    // ... 既存フィールド
}

// crates/voxid/src/edit.rs
pub enum EditError {
    // ... 既存バリアント
    OutputOnlyOperation { id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelReorderTarget {
    Top,
    Bottom,
    Before(String),
    After(String),
}

pub type InputReorderTarget = ChannelReorderTarget;

pub fn reorder_channel_and_group(
    config: &VoxidConfig,
    direction: DeviceKind,
    source_id: &str,
    target: &ChannelReorderTarget,
    target_group_id: Option<Option<&str>>,
) -> Result<VoxidConfig, EditError> { /* ... */ }
```

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs)、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)、および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に追加および変更する型とメソッドは次のとおりである。

```rust
// crates/voxid/src/ui_state/mod.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReorderPlacement {
    Top,
    Bottom,
    Before(ChannelId),
    After(ChannelId),
}

pub type ShellInputPlacement = ReorderPlacement;

impl VoxidShellState {
    pub fn reorder_channel(
        &mut self,
        cid: ChannelId,
        placement: ReorderPlacement,
        target_group: Option<Option<GroupId>>,
    ) -> bool { /* ... */ }
}

// crates/voxid-gui/src/bridge.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReorderChannelOutcome {
    pub changed: bool,
    pub group_changed: bool,
}

pub type ReorderInputOutcome = ReorderChannelOutcome;

impl GuiEngineBridge {
    pub fn reorder_channel(
        &mut self,
        cid: ChannelId,
        placement: ReorderPlacement,
        target_group: Option<Option<GroupId>>,
    ) -> Result<ReorderChannelOutcome, EngineError> { /* ... */ }
}

// crates/voxid-gui/src/app.rs
// VoxidApp フィールド変更: input_row_bounds -> channel_row_bounds
channel_row_bounds: Rc<RefCell<HashMap<ChannelId, Bounds<Pixels>>>>,
```

## 不変条件

- `I1`: Input と Output の双方で並び替えおよびグループ内外の移動を行っても、`VoxidConfig::inputs` と `VoxidConfig::outputs` の正規位置に基づく `ChannelId`、`InputId`、および `BusId` の対応は不変であり、音声ルーティング、ゲイン、ミュート、モニター、ソロ、選択状態、および `WaveformBucket` の履歴蓄積先が別チャンネルへずれない。
- `I2`: Input と Output の双方で、最上部ドロップゾーン（`input-top-drop-zone` または `output-top-drop-zone`）および各チャンネル行の上半部（`Before`）と下半部（`After`）へのドロップにより、グループ内外の移動を含めて先頭（表示順インデックス `0`）および任意位置へ移動でき、異なる方向間のドロップおよび自己自身へのドロップでは `input_order`、`output_order`、および `groups` が変化しない。
- `I3`: グループ変更を伴わない純粋な並び替えは `mark_dirty()` により `pending_save == true` を立てて `AudioIoDriver` を停止せずに [ADR 0072](0072-immediate-config-save-on-edit.md) の保存経路で `input_order` または `output_order` へ保存され（グループ変更を伴う移動は `apply_structural_config` で即時保存とエンジン同期が実行され）、`output_order` が欠落した既存の `config.toml` もエラーなく読み込まれて未並び替え時は従来とバイト同一に直列化される。

境界の入力に対する期待動作を次の表に示す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| Out グループ所属の Output `bus-2` を `output-top-drop-zone` へドロップ | `bus-2` が Out グループから外れて `output_order[0]` になり、Virtual Outputs 領域の最上部（Out グループ群の上）に描画される | I1, I2 |
| 先頭以外の Output `bus-3` を先頭 Output 行 `bus-1` の上半部（`Before`）へドロップ | `bus-3` が `bus-1` の直前かつ `bus-1` と同じグループ所属（未所属なら未所属）で表示順先頭へ移動する | I1, I2 |
| 未所属 Output `bus-3` を Out グループ内の Output 行 `bus-2` の下半部（`After`）へドロップ | `bus-3` がその Out グループへ所属し、`bus-2` の直後へ挿入される | I1, I2 |
| 1 件のみの Output を `output-top-drop-zone` または自分自身へドロップ | 無変更（no-op）として扱われ、`pending_save` が立たず保存回数も増えない | I2, I3 |
| Input チャンネルを `output-top-drop-zone`、Output 行、Out グループ枠、または `output-unassigned-drop-zone` へドロップ（および逆方向のドロップ） | 拒否されて `last_error` が設定され、`input_order`、`output_order`、および `groups` のいずれも変化しない | I1, I2 |
| `edit::reorder_channel_and_group` で `DeviceKind::Output` に Input デバイス ID または Input グループ ID を指定 | `EditError::OutputOnlyOperation` または `EditError::GroupDirectionMismatch` を返して元設定を変更しない | I1, I2 |
| `bus-1`（ゲイン `-6 dB`）と `bus-2`（ゲイン `+3 dB`、モニター有効）を `["bus-2", "bus-1"]` に並び替えた後で `bus-2` を操作 | 操作は `bus-2`（`BusId(1)`）にのみ効き、`bus-1` のゲインとモニター設定は変わらない | I1 |
| Out 側での純粋並び替え直後に `pending_save()` を確認し、デバウンス期限到達または `shutdown()` 後に再起動 | 直後は `pending_save() == true`、再起動後の `sync_into_shell_state` で `["bus-2", "bus-1"]` の表示順とグループ所属が復元される | I1, I3 |
| `output_order` キーが欠落した旧 `config.toml` の読み込み、または削除済み ID を含む `output_order` の正規化 | エラーなく読み込まれ、欠落時は `outputs` の正規順かつ `to_toml_string()` は従来とバイト同一となり、存在しない ID は除去される | I3 |

## 受けいれ条件

- `A1`: Output 側でも `output-top-drop-zone`、各 Output 行（`Before` と `After`）、Out グループ枠 `group-drop-{gid}`、および `output-unassigned-drop-zone` へのドラッグ＆ドロップで先頭、末尾、および任意位置への並び替えと Out グループへの所属、移動、および解除ができ、Input と Output の交差ドロップは拒否される。
- `A2`: Input と Output のサイドバー描画、行ドロップ、UI 状態、エンジンブリッジ、および純粋編集関数が方向パラメータ付きの共通ヘルパへ統一され、`ADR 0088` の `ALLOWED_STRUCTURAL_CALLERS` 検査を含めて `ChannelId`、`InputId`、および `BusId` の対応と既存の Input 側挙動が維持される。
- `A3`: `output_order` の保存、復元、および後方互換性を含め、`cargo test -p voxid` と `cargo test -p voxid-gui` がすべてパスする。

## テスト設計

単体テストおよび結合テストを `crates/voxid/tests/adr0099_shared_channel_reorder.rs` および `crates/voxid-gui/tests/adr0099_gui_shared_sidebar_reorder.rs` に実装し、実装に先立ってテストを作成する。

- `adr0099_i2_a1_edit_reorder_channel_and_group_input_and_output`: `edit::reorder_channel_and_group` に対し、`DeviceKind::Input` と `DeviceKind::Output` の双方で `Top`、`Bottom`、`Before`、`After`、グループ外から先頭への移動、未所属からグループ内行への挿入、自己ドロップの no-op、方向不一致（`InputOnlyOperation`、`OutputOnlyOperation`、`GroupDirectionMismatch`）、存在しないデバイスやグループのエラー拒否、ならびに `add_device` と `remove_device` による `output_order` 保守を検証する（`I2`, `A1`）。
- `adr0099_i3_a3_config_output_order_compat_and_normalization`: `output_order` が省略された旧 `config.toml` がエラーなく読み込まれてバイト同一に直列化されること、`output_order` を保持したまま `outputs` の決定論的正規化が維持されること、削除済み ID や重複が除去されること、および TOML 往復直列化後も表示順が保たれることを検証する（`I3`, `A3`）。
- `adr0099_i1_i2_i3_a1_a2_a3_gui_output_reorder_to_top_group_drop_and_restart`: `#[gpui::test]` 上の `VoxidApp` と `GuiEngineBridge` を用い、`output-top-drop-zone` へのドロップおよび先頭 Output 行上半部（`Before`）へのドロップで最上部へ移動すること、Out グループ内の Output 行への `Before` と `After` ドロップで所属変更と任意位置挿入ができること、`output-unassigned-drop-zone` へのドロップでグループ解除と末尾移動ができること、Input と Output の交差ドロップが `last_error` で拒否されること、並び替え後も `BusId` とゲインとモニターの対応がずれないこと、純粋並び替えで `mark_dirty()` により `pending_save() == true` となり保存および再起動後に同じ順序と所属が復元されることを検証する（`I1`, `I2`, `I3`, `A1`, `A2`, `A3`）。
- あわせて [crates/voxid-gui/tests/adr0088_waveform_continuity.rs](../../crates/voxid-gui/tests/adr0088_waveform_continuity.rs) の `ALLOWED_STRUCTURAL_CALLERS` に `"reorder_channel"` を反映し、既存の `adr0078` および `adr0089` テスト群が引き続きパスすることを確かめる（`A2`, `A3`）。

手作業での確認手順として、`voxid-gui` を複数の Out グループと複数 Output がある構成で起動し、Out グループ内の Output を `output-top-drop-zone` へドラッグしてグループから外れつつ Virtual Outputs のいちばん上へ移動すること、別の Output 行（グループ内と未所属の双方）の上下へドラッグして任意位置へ挿入およびグループ所属変更ができること、Input と Output を交差ドロップしたときに拒否されること、および再起動後も並び順が保たれることを確認する。

## トレードオフ

Input 側の `input_order` と対称に `VoxidConfig::output_order` を別フィールドとして追加し、`outputs` の正規化順（`id` 昇順）を変更しない設計とした。
`outputs` 配列の要素順を直接並び替える案は `output_order` を増やさずに済む一方、[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) の決定論的直列化契約と衝突し、並び替えのたびに `BusId` の振り直しと `AudioGraph` 再構築による音途切れを招く。
`output_order` を分離して共通ヘルパ `reorder_channel_and_group`、`reorder_channel`、および `render_sidebar_channel_section` で扱うことにより、`ChannelId` と `BusId` の対応を不変に保ったまま純粋並び替えを `mark_dirty()` で完結させ、Input と Output のコード重複も解消できる。

また、グループヘッダ行 `group-row-{gid}` 自体をドラッグしてグループ同士を並び替える機能は本 ADR に含めなかった。
まずはチャンネルの並び替えとグループ所属変更の経路を Input と Output で統一して構造を整理するほうが変更範囲を抑えられ、グループ同士の並び替えが必要になった場合も共通化した `render_sidebar_channel_section` 上へ後から追加できる。

## 参考文献

- [ADR 0001: クレート構成、CLI、および平文設定モデル](0001-crate-layout-cli-and-plaintext-config.md)
- [ADR 0012: サイドバーのドラッグ＆ドロップによるグループ変更とインライン名編集](0012-gui-drag-group-and-device-rename.md)
- [ADR 0072: 全編集操作の 5 秒デバウンス保存統合と終了時確実フラッシュ](0072-immediate-config-save-on-edit.md)
- [ADR 0078: 左サイドバー Input チャンネルのドラッグ＆ドロップ並び替えと最上部移動](0078-sidebar-input-drag-reorder-to-top.md)
- [ADR 0088: 設計原則・波形履歴を途切れさせない構造変更とライブ変更の分離](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0089: 左サイドバー Virtual Outputs のチャンネルグループ管理とドラッグ＆ドロップ所属](0089-sidebar-output-channel-groups.md)
