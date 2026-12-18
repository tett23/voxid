# ADR 0078: 左サイドバー Input チャンネルのドラッグ＆ドロップ並び替えと最上部移動

Status: accepted

## 文脈

現在の `voxid-gui` では、左サイドバーの Input チャンネルをドラッグ＆ドロップしてグループへの所属を変更できても、チャンネルの表示順序を自由に並び替える手段がない。
具体的には、任意の Input をいちばん上（グループ群および先頭 Input の上）へ移動したり、同じグループ内または未所属（ungrouped）の Input 同士で上下の順序を入れ替えたりする操作ができない。

この制約には、描画構造と設定正規化という二つの原因がある。
第一に、サイドバーは常にすべてのグループを先に描画したあとで未所属領域を末尾に描画するため、未所属 Input をグループ群より上へ配置できない。
第二に、`VoxidConfig` の保存時に呼ばれる正規化処理が入力配列 `inputs` を識別子 `id` の昇順へ並べ替えるうえ、`GuiEngineBridge` と `AudioGraph` が `inputs` の配列インデックスから `ChannelId` と `InputId` を割り当てているため、単純に `inputs` の並び順を変えるだけでは設定保存で元に戻るか、音声ルーティングと波形の対応が壊れる。

そこで本 ADR では、`inputs` の正規順序に基づく安定な `ChannelId` と `InputId` の対応を保ったまま、表示順だけを独立して管理および永続化する仕組みを導入する。
あわせて、左サイドバーの Input 領域最上部への専用ドロップゾーンと、各 Input 行への上下挿入位置判定付きドロップハンドラを追加し、グループ内外の移動を含む任意位置への並び替えを可能にする。

## 調査した事項

`.worktrees/adr-proposals`（コミット `2e37d03`）および [ADR 0072](0072-immediate-config-save-on-edit.md)（`main` コミット `4f1015c`）を調査し、以下の事実を確かめた。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（3102〜3463 行目）の `render_sidebar` は、`SidebarEmptyState::None` 分岐（3158〜3404 行目）でまず `for group in &groups` により各グループコンテナ `group-drop-{gid}`（3166〜3185 行目）を描画し、その後に `unassigned-drop-zone`（3352〜3403 行目）を描画している。そのため、グループが存在する状態では未所属 Input をグループの上へ配置する領域も、Input 領域の最上部にドロップ先も存在しない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（4627〜4677 行目）の `render_channel_row` は、`on_drag(DraggedChannel { channel_id: cid }, ...)`（4673 行目）によりドラッグ開始のみを実装しており、`drag_over::<DraggedChannel>` と `on_drop` を備えていない。そのため、別の Input 行の上下へドロップして挿入位置を指定できない。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)（1408〜1436 行目）の `VoxidConfig::to_toml_string` と `VoxidConfig::normalized` は、[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) の決定論的直列化契約に従い `inputs` を `InputDevice::id` の昇順へ並べ替え、`groups` の `member_ids` も昇順へ並べ替える。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（905〜964 行目および 987〜996 行目）の `sync_into_shell_state` と `channel_config_id` は、`self.config.inputs` のインデックス `idx` をそのまま `ChannelId(idx as u32)` に対応付けている。同様に `set_input_enabled`、`set_input_gain_db`、`set_input_pan`、`set_input_delay_ms`、`set_input_phase_invert`、`set_input_solo`、`set_input_bypass`、および `set_input_eq`（1060〜1203 行目）も `id.0 as usize` で `self.config.inputs` を引き、`InputId(id.0)` の `EngineCommand` を送る。
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)（53〜58 行目）の `config_to_snapshot`、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)（779〜785 行目および 893〜899 行目）の `AudioGraph`、および [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)（18〜32 行目、798〜817 行目、および 839〜860 行目）のキャプチャスロット構築は、いずれも `config.inputs` のインデックスを `InputId` および `WaveformBucket::channel_id` として参照している。したがって、`config.inputs` の要素順を直接入れ替えた状態で `reload_config` を行わずにいると、音声ルーティング、ゲイン、ミュート、および波形履歴が別チャンネルへずれる。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs)（432〜465 行目、667〜687 行目、および 716〜732 行目）の `VoxidShellState` は、`channel(id)` と `histories` を `ChannelId` キーで引き、`filtered_channels` と `visible_waveform_channels` を `self.channels` のベクタ順で返す。ただし [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（874 行目）の `sync_into_shell_state` は呼び出しごとに `state.histories.clear()` を実行している。
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs)（503〜527 行目）には `assign_device_group` があるものの、`inputs` の表示順を並び替える編集関数は存在しない。また [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（2579〜2585 行目）の `mark_dirty()` は `pending_save = true` と `last_dirty_at` を更新し、[ADR 0072](0072-immediate-config-save-on-edit.md) により非構造編集のデバウンス保存および終了時フラッシュ経路として位置付けられている。

## 実装すること

本 ADR では、表示順の永続化モデル、エンジンと UI 状態の同期契約、および左サイドバーのドラッグ＆ドロップ操作について、以下の 3 点を実装する。

### 1. `VoxidConfig::input_order` の導入と純粋編集関数 (`crates/voxid`)

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoxidConfig` に、入力チャンネルの UI 表示順を `InputDevice::id` の配列で保持する `input_order: Vec<String>` を追加する。
フィールドには `#[serde(default, skip_serializing_if = "Vec::is_empty")]` を付与し、`input_order` を持たない既存の `config.toml` を後方互換で読み込み、未並び替え状態では従来とバイト単位で同一の TOML を出力する。

`VoxidConfig::normalized` では、`inputs`、`outputs`、`groups`、および `sends` の識別子順正規化（[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md)）を変更せず維持したうえで、`input_order` だけはアルファベット順へ並べ替えない。
その代わり、`VoxidConfig::normalized` は `input_order` から `inputs` に存在しない古い識別子と重複要素のみを取り除き、利用者が指定した相対順序を保持する。
表示順の解決には補助メソッド `VoxidConfig::effective_input_order(&self) -> Vec<String>` を設け、`input_order` に含まれる有効な識別子を先頭から並べた後、`input_order` 未記載の入力識別子を `inputs` の順で末尾へ補う。

あわせて [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) に、入力チャンネルの表示順とグループ所属を検証付きで更新する純粋編集関数 `reorder_input_and_group` を追加する。
この関数は、移動元 `source_id` および参照先 `anchor_id` が `config.inputs` に存在すること（出力デバイスのみの ID は `EditError::InputOnlyOperation`、未存在は `EditError::DeviceNotFound`）、ならびに変更先グループが指定された場合は `config.groups` に存在すること（未存在は `EditError::GroupNotFound`）を検証する。
位置指定 `InputReorderTarget` に応じて `effective_input_order` から `source_id` を取り除き、`Top` なら先頭インデックス `0`、`Bottom` なら末尾、`Before(anchor_id)` なら `anchor_id` の直前、`After(anchor_id)` なら `anchor_id` の直後へ挿入して `next.input_order` を更新し、`target_group_id` が指定されていれば `assign_device_group` と同じ規則で `groups` の `member_ids` も同時に更新する。
また、`edit::remove_device` で入力を削除したときは `next.input_order` から該当識別子を除去し、`edit::add_device` と `edit::add_file_audio_input` で入力を追加したときは `next.input_order` が非空であれば末尾へ新規識別子を追加する。

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) には、ブリッジ未接続環境（Wasm 試用モードなど）でも同等の並び替えを扱えるよう、`VoxidShellState::reorder_input_channel` を追加する。
このメソッドは、`ChannelId` や `histories` を書き換えずに `self.channels` 内の `IoDirection::Input` 要素のみを並べ替え、必要に応じて `group_id` と `groups` の `member_ids` を更新する。

### 2. `ChannelId` の不変維持と `mark_dirty()` による保存同期 (`crates/voxid-gui/src/bridge.rs`)

`GuiEngineBridge` は、並び替え後も `self.config.inputs` の配列順を変更しないことで、すべての入力の `ChannelId(canonical_idx as u32)` と `AudioGraph` の `InputId(canonical_idx as u32)` の対応を不変に保つ。
これにより、各入力の音声ルーティング、ゲイン、ミュート、ソロ、パン、ディレイ、EQ、`WaveformBucket` の配信先、および `selected_target` は並び替え前後で一切ずれない。

`GuiEngineBridge::sync_into_shell_state` は、`self.config.inputs` を直接走査する代わりに `self.config.effective_input_order()` の順で入力識別子を辿り、各識別子の `self.config.inputs` 上のインデックス `canonical_idx` から `ChannelId(canonical_idx as u32)` を生成して `state.channels` へ登録する。
さらに、`sync_into_shell_state` は冒頭で `state.histories.clear()` を呼ぶのではなく、同期後の `state.channels` に生存している `ChannelId` の波形履歴を保持し、削除されたチャンネルの履歴のみを破棄する。
これにより、グループ内外の移動に伴う状態同期でも 2D 波形の描画履歴が途切れない。

`GuiEngineBridge` に追加する `reorder_input_channel(&mut self, cid: ChannelId, placement: ShellInputPlacement, target_group: Option<Option<GroupId>>) -> Result<ReorderInputOutcome, EngineError>` は、グループ変更の有無によって次のように保存と同期を切り替える。

- **グループ所属が変わらない純粋な並び替え**: `edit::reorder_input_and_group` が計算した `next.input_order` により順序が変化した場合のみ `self.config = next` を反映し、`AudioIoDriver` や `AudioGraph` を再起動せずに `self.mark_dirty()` のみを呼び出す（変更がない無変更時は `mark_dirty()` を呼ばない）。これにより [ADR 0072](0072-immediate-config-save-on-edit.md) のデバウンス保存および終了時とウィンドウクローズ時のフラッシュ経路で `config.toml` へ永続化される。
- **グループ内外への移動を伴う並び替え**: `groups[*].member_ids` の変化により `AudioGraph` の DCA グループゲインやソロ制御が変わるため、`self.apply_structural_config(next)` を呼び出して `config.toml` への保存と `AudioGraph` の再同期を同時に完了する。

いずれの経路でも、呼び出し元の `VoxidApp::reorder_input_channel(&mut self, cid: ChannelId, placement: ShellInputPlacement, target_group: Option<Option<GroupId>>)` は完了後に `bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled)` を実行し、表示順、グループ所属、既存の `ChannelId`、波形履歴、および選択対象 `selected_target` を一貫した状態に保つ。

### 3. 左サイドバーの最上部ドロップゾーンと Input 行挿入ドロップ UI (`crates/voxid-gui/src/app.rs`)

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_sidebar`（`SidebarEmptyState::None` 分岐）と `render_channel_row` を拡張し、最上部を含む任意位置へのドラッグ移動を実現する。

第一に、サイドバー Input 領域の最上部（すべてのグループおよび先頭 Input 行の上）に常設ドロップゾーン `input-top-drop-zone`（最小高さ `20.0` px）を配置する。
`DraggedChannel` をドラッグしてこの領域へ重ねると `drag_over::<DraggedChannel>` で青色の枠線と背景色に強調表示され、`on_drop` でドラッグ元の `channel_id` が `IoDirection::Input` であることを確認したうえで `reorder_input_channel(cid, ShellInputPlacement::Top, Some(None))` を呼ぶ。
これにより、どのグループに所属していた Input であってもグループから外れて（`group_id = None`）最上部へ移動する。

第二に、Input 領域の描画順を `self.state.channels` の表示順（すなわち `effective_input_order`）に連動させ、グループより前に位置する未所属 Input がグループの下へ押し下げられないようにする。
具体的には、`channels` 内の `IoDirection::Input` を先頭から走査し、未所属 Input がグループの最初のメンバーより前に現れた場合はその未所属 Input（`filtered_ids` に含まれる行）をグループ群より上の位置に描画し、グループ所属 Input が現れた時点でそのグループのボックス `group-drop-{gid}`（内部メンバーも `channels` の表示順で並べる）を 1 回だけ描画する。
どのメンバーも持たない空グループや未描画のまま残ったグループは、従来のグループ順で未所属下部ドロップゾーン `unassigned-drop-zone` の直前に描画する。
最下部には引き続き `unassigned-drop-zone` を置き、最下部側へ配置された未所属 Input の表示と、`DraggedChannel` ドロップによるグループ解除兼末尾配置（`ShellInputPlacement::Bottom`、`Some(None)`）を受け付ける。

第三に、`render_channel_row` で `ch.direction == IoDirection::Input` の行に `drag_over::<DraggedChannel>` と `on_drop` を追加し、行単位で `Before` と `After` の挿入位置を指定できるようにする。
各 Input 行は描画時の矩形を `input_row_bounds: Rc<RefCell<HashMap<ChannelId, Bounds<Pixels>>>>` へ記録し、`on_drop` では `cx.stop_propagation()` を呼んで親コンテナ（`group-drop-{gid}` または `unassigned-drop-zone`）へのドロップ伝播を止める。
ドロップ位置が対象行の垂直中心より上（`mouse_y < bounds.origin.y + bounds.size.height * 0.5`）であれば `ShellInputPlacement::Before(target_cid)`、下であれば `ShellInputPlacement::After(target_cid)` を選び（未描画で矩形未記録時は移動元インデックスが対象より大きければ `Before`、小さければ `After` とする）、移動先グループにはドロップ先 Input 行の現在のグループ `target_ch.group_id` を渡す。
そのため、先頭 Input 行の上半部へドロップした場合も `Before(先頭 Input)` として「いちばん上」へ移動し、グループ内の別 Input 行へドロップした場合はそのグループのメンバーとして指定位置へ挿入される。
なお、自己自身（`dragged.channel_id == target_cid`）へのドロップ、および `IoDirection::Output` チャンネルのドロップは無視する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- Output チャンネル同士、およびグループ（`group-row-{gid}`）同士のドラッグ＆ドロップ並び替え（本 ADR は Input チャンネルの並び替えに限定する）。
- Input チャンネルを Output 領域へドロップする操作、または Output チャンネルを Input 領域へドロップする操作。
- 1 つのグループを複数のブロックへ分割して間に未所属 Input を挟む表示（グループボックス `group-drop-{gid}` は単一のまとまりとして描画し、グループ内の相対順だけを `input_order` に従わせる）。
- `voxid devices reorder` のような CLI サブコマンドや専用 `IpcRequest` の追加。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoxidConfig` に `input_order` を追加する。

```rust
pub struct VoxidConfig {
    // ... 既存フィールド
    #[serde(default)]
    pub inputs: Vec<InputDevice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_order: Vec<String>,
    // ... 既存フィールド
}
```

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) には挿入位置と編集関数を追加する。

```rust
/// Target placement when reordering an input channel in the sidebar display list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputReorderTarget {
    /// Move to the very top of all inputs (display index 0).
    Top,
    /// Move to the end of all inputs.
    Bottom,
    /// Insert immediately before the input with the given `InputDevice::id`.
    Before(String),
    /// Insert immediately after the input with the given `InputDevice::id`.
    After(String),
}

pub fn reorder_input_and_group(
    config: &VoxidConfig,
    source_id: &str,
    target: &InputReorderTarget,
    target_group_id: Option<Option<&str>>,
) -> Result<VoxidConfig, EditError> { /* ... */ }
```

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs)、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)、および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) には以下の型と関数を追加する。

```rust
// crates/voxid/src/ui_state/mod.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellInputPlacement {
    Top,
    Bottom,
    Before(ChannelId),
    After(ChannelId),
}

// crates/voxid-gui/src/bridge.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReorderInputOutcome {
    pub changed: bool,
    pub group_changed: bool,
}

impl GuiEngineBridge {
    pub fn reorder_input_channel(
        &mut self,
        cid: ChannelId,
        placement: ShellInputPlacement,
        target_group: Option<Option<GroupId>>,
    ) -> Result<ReorderInputOutcome, EngineError> { /* ... */ }
}

// crates/voxid-gui/src/app.rs (VoxidApp フィールドとメソッド追加)
input_row_bounds: Rc<RefCell<HashMap<ChannelId, Bounds<Pixels>>>>,
pub fn reorder_input_channel(
    &mut self,
    cid: ChannelId,
    placement: ShellInputPlacement,
    target_group: Option<Option<GroupId>>,
) { /* ... */ }
```

## 不変条件

- `I1`: 並び替えおよびグループ内外の移動を行っても、各 Input の `VoxidConfig::inputs` 上の正規位置に基づく `ChannelId` と `InputId` の対応は不変であり、各 Input の音声ルーティング（send、ダッキング、および録音タップ）、ゲイン、ミュート（`enabled`）、選択状態、および `WaveformBucket` の履歴蓄積先（`histories`）が別の Input へずれない。
- `I2`: `input-top-drop-zone` へのドロップまたは先頭 Input 行の上半部（`Before`）へのドロップを含む任意位置指定により、任意の Input（グループ所属 Input をグループから外して最上部へ置く移動を含む）を最上部（表示順インデックス `0`）および任意位置へ移動でき、自己自身または `IoDirection::Output` のドロップでは `input_order` と `groups` が変化しない。
- `I3`: グループ変更を伴わない並び替えは `mark_dirty()` により `pending_save == true` を立てて `AudioIoDriver` を停止せずに [ADR 0072](0072-immediate-config-save-on-edit.md) の保存と終了時フラッシュ経路で `config.toml` の `input_order` へ保存され（グループ変更を伴う移動は `apply_structural_config` で即時保存とエンジン同期が実行され）、再起動後の `GuiEngineBridge::startup` と `sync_into_shell_state` で保存済みの表示順とグループ所属が復元される。

境界の入力に対する期待動作を次の表に示す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| グループ所属の Input `mic-2` を `input-top-drop-zone` へドロップ | `mic-2` がグループから外れて `input_order[0]` になり、サイドバーの最上部（グループ群の上）に描画される | I1, I2 |
| 先頭以外の Input `mic-3` を先頭 Input 行 `mic-1` の上半部（`Before`）へドロップ | `mic-3` が `mic-1` の直前かつ `mic-1` と同じグループ所属（未所属なら未所属）で表示順先頭へ移動する | I1, I2 |
| 末尾 Input `mic-3` を `mic-1` の下半部（`After`）へドロップ | `mic-3` が `mic-1` の直後（インデックス 1）へ挿入され、`mic-2` の前に配置される | I2 |
| 未所属 Input `mic-3` をグループ内 Input `mic-2` の上半部へドロップ | `mic-3` がそのグループに所属し、`mic-2` の直前位置に配置される | I1, I2 |
| 1 件のみの Input を `input-top-drop-zone` または自分自身 `ch-row-0` へドロップ | 無変更（no-op）として扱われ、`pending_save` が立たず保存回数も増えない | I2, I3 |
| Output チャンネルを `input-top-drop-zone` または Input 行へドロップ | 拒否（無視）され、`input_order`、`outputs`、および `groups` のいずれも変化しない | I1, I2 |
| `mic-1`（ゲイン `-6 dB`、有効）と `mic-2`（ゲイン `+3 dB`、ミュート）の順を `["mic-2", "mic-1"]` に並び替えた後で `mic-2` を操作し、`AudioGraph` から `ChannelId(0)` へ波形を入力 | 操作は `mic-2`（`InputId(1)`）にのみ効き、`ChannelId(0)` の波形バケットは `mic-1` のトラックにのみ蓄積される | I1 |
| 同一グループ内での並び替え直後に `pending_save()` を確認し、デバウンス期限到達（または `shutdown()`）後に `GuiEngineBridge::startup` で再起動 | 並び替え直後は `pending_save() == true`、保存および再起動後の `sync_into_shell_state` で `["mic-2", "mic-1"]` の順と各チャンネルの設定および波形対応が復元される | I1, I3 |
| `input_order` キーが欠落した旧 `config.toml` の読み込み、または削除済み ID を含む `input_order` の正規化 | エラーなく読み込まれ、欠落時は `inputs` の正規順になり、存在しない ID は除去される | I3 |

## 受けいれ条件

- `A1`: サイドバー Input 領域最上部の `input-top-drop-zone` および各 Input 行（上半部 `Before` と下半部 `After`）へのドラッグ＆ドロップで、グループ内外の移動を含め「いちばん上」および任意位置へ Input を移動できる。
- `A2`: 並び替えおよびグループ内外移動の前後で `ChannelId` と `InputId` の対応が保たれ、音声ルーティング、ゲイン、ミュート、選択状態、および 2D 波形の対応がずれない。
- `A3`: 並び替え結果が `config.toml` の `input_order` へ保存（純粋並び替えは [ADR 0072](0072-immediate-config-save-on-edit.md) 準拠の `mark_dirty()`、グループ変更時は `apply_structural_config`）され、アプリ再起動後に同じ表示順とグループ所属が復元され、`cargo test -p voxid` と `cargo test -p voxid-gui` がすべてパスする。

## テスト設計

単体テストおよび結合テストを `crates/voxid/tests/adr0078_input_reorder.rs` および `crates/voxid-gui/tests/adr0078_gui_sidebar_reorder.rs` に実装する。

- `adr0078_i2_a1_edit_reorder_to_top_before_after_and_group_transfer`: `edit::reorder_input_and_group` に対し、`Top`、`Bottom`、`Before`、`After`、グループから外して `Top` へ移動する操作、未所属からグループ内行への挿入、自己自身への no-op ドロップ、および Output ID や存在しない ID のエラー拒否を検証する（`I2`, `A1`）。
- `adr0078_i3_a3_config_input_order_roundtrip_compat_and_normalization`: `input_order` が省略された旧 `config.toml` の読み込み、`input_order` を保持したまま `inputs` の決定論的正規化が壊れないこと、削除済み ID や重複の除去、および TOML 往復直列化後も表示順が保たれることを検証する（`I3`, `A3`）。
- `adr0078_i1_a2_channel_id_audio_routing_gain_mute_and_waveform_integrity`: ゲイン、ミュート、および send 設定が異なる複数 Input を最上部移動やグループ移動で並び替えた後、`GuiEngineBridge` 経由のゲインとミュート操作が正しい `InputId` と `AudioGraph` 出力へ作用すること、ならびに `AudioGraph` が生成する `WaveformBucket` が移動後の正しい `ChannelId` の `histories` と描画トラックへ対応することを検証する（`I1`, `A2`）。
- `adr0078_i1_i2_i3_a1_a3_gui_sidebar_drag_to_top_mark_dirty_and_restart`: `#[gpui::test]` 上の `VoxidApp` と `GuiEngineBridge` を用い、グループ所属 Input の `input-top-drop-zone` へのドロップおよび先頭 Input 上半部（`Before`）へのドロップで最上部（グループ外かつインデックス 0）へ移動すること、`selected_target` と既存 `histories` が維持されること、純粋並び替えでは `mark_dirty()` により `pending_save == true` となりデバウンス期限後または `shutdown()` 時に `config.toml` へ保存されること、ならびに新規 `VoxidApp::new_with_config` 再起動後に同じ表示順とグループ所属が復元されることを検証する（`I1`, `I2`, `I3`, `A1`, `A3`）。

手作業での確認手順として、`voxid-gui` を複数グループと複数 Input がある構成で起動し、グループ内の Input をサイドバー最上部の `input-top-drop-zone` へドラッグしてグループから外れつつ先頭に移動すること、別の Input 行の上下へドラッグして任意位置へ挿入できること、移動後にそのチャンネルのゲインとミュートと波形表示が他チャンネルと入れ替わらないこと、およびアプリ再起動後も同じ順序が保たれることを確認する。

## トレードオフ

`VoxidConfig::inputs` 自体の配列順を変えるのではなく、別の `input_order: Vec<String>` で表示順だけを管理する設計とした。
`inputs` の並びを直接変える案は一見単純だが、[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) の決定論的直列化契約（`normalized()` による `id` 順ソート）と衝突し、さらに並び替えのたびに `AudioGraph` と `AudioIoDriver` の再構築による音途切れや `ChannelId` 振り直しを引き起こす。
別フィールド `input_order` に分離することで、既存の `inputs`、`InputId`、`ChannelId`、および `WaveformBucket` の対応を一切壊さず、かつ純粋並び替えを音途切れなしの `mark_dirty()` デバウンス保存で完結させられる。

一方で、グループボックスを単一コンテナとして描画するため、同一グループ内のメンバー間に未所属 Input を挟み込むような順序が `input_order` 上で生じた場合も、グループメンバーはグループボックス内に連続表示される制約が残る。
この点は一般的なミキサーや DAW のフォルダグループと同等の挙動であり、グループ内の並び替えおよびグループ外（最上部または最下部）への移動という利用目的を十分に満たす。

## 参考文献

- [ADR 0001: クレート構成、CLI、および平文設定モデル](0001-crate-layout-cli-and-plaintext-config.md)
- [ADR 0004: GPUI シェル、サイドバー絞り込み、および 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
- [ADR 0009: GUI、オーディオエンジン、BS.1770-4 計測、およびネイティブドライバ接続の統合](0009-gui-engine-and-metering-integration.md)
- [ADR 0012: サイドバーのドラッグ＆ドロップによるグループ変更とインライン名編集](0012-gui-drag-group-and-device-rename.md)
- [ADR 0019: 音声アセットブラウザと Input へのドラッグ＆ドロップ追加](0019-audio-asset-browser-and-drag-to-input.md)
- [ADR 0072: 全編集操作の 5 秒デバウンス保存統合と終了時確実フラッシュ](0072-immediate-config-save-on-edit.md)
