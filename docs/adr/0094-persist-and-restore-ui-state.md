# ADR 0094: UI レイアウトと表示状態の永続化および復元

Status: superseded [{"part":"実装すること / 1.（UiLayoutConfig への show_bottom_deck の追加）","by":["docs/adr/0232-toggle-bottom-deck-from-center-toolbar.md"],"kind":"supplement"}]

## 文脈

現在の voxid は、ウィンドウの位置とサイズに加えて、ペイン分割比率および一部パネルの高さだけを `config.toml` に保存している。
そのため、利用者がセンターペインの表示モード、右ペインの開閉、左サイドバーのタブ、波形スコープ、タイムベース、ノードエディタのズーム倍率とパン位置、EQ パネルや SE デッキの開閉状態、選択中の SE キュー、およびグループの折りたたみ状態を変更しても、アプリを再起動するとすべて既定値へ戻る。

一方で、UI 状態の保存は [ADR 0072](0072-immediate-config-save-on-edit.md) の 5 秒末尾デバウンス保存および [ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) の波形非停止原則と両立しなければならない。
また、既存の `config.toml` に新しいフィールドが存在しない場合に加えて、利用者が `config.toml` を直接手編集して未知のキーや不正な値を書いた場合でも、設定全体の読み込みやアプリ起動を失敗させず安全側へ倒す必要がある。

そこで本 ADR では、既存の `UiLayoutConfig` および `ChannelGroup` を後方互換性と手編集耐性を保ったまま拡張し、永続化すべき UI 表示状態を保存および復元する仕様を定める。
あわせて、一時的な UI 操作状態との境界、フィールド単位の安全デシリアライズ、値域クランプと無効参照のフォールバック、および非同期デバウンス保存の経路を明確にする。

## 調査した事項

`main` ブランチ（コミット `3aa4f25`）の関連ソースコードを調査し、以下の事実を確かめた。

### 1. `config.rs` の設定構造とクランプ機構

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L45-L46) の `VoxidConfig` は `#[serde(default)] pub ui_layout: UiLayoutConfig` を保持している。
同ファイルの [UiLayoutConfig](../../crates/voxid/src/config.rs#L507-L578) には `#[serde(default)]` が付いており、現在は `split_ratio`、`eq_panel_height_px`、`deck_height_px`、および `inspector_height_px` の 4 つの `f32` フィールドのみを保存している。
同ファイルには非有限値を既定値へ戻して範囲内に収める補助関数 `clamp_finite`（[498〜504 行目](../../crates/voxid/src/config.rs#L498-L504)）がある。

また、同ファイルの [ChannelGroup](../../crates/voxid/src/config.rs#L1098-L1112) は `id`、`name`、`kind`、`member_ids`、`enabled`、`gain_db`、`mute`、`solo`、および `monitor` を持つが、`collapsed` フィールドは持たない。

### 2. `ui_state/mod.rs` のシェル状態と型定義

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L365-L383) の `VoxidShellState` は、`center_pane_mode: CenterPaneMode`、`waveform_scope: WaveformScope`、`timebase: Timebase`、`right_pane_collapsed: bool`、`selected_target: Option<SelectionTarget>`、`graph_selection: Option<GraphSelectionTarget>`、および `groups: Vec<IoGroup>` を保持している。
[VoxidShellState::new](../../crates/voxid/src/ui_state/mod.rs#L418-L442) はこれらを固定の初期値（`CenterPaneMode::Waveform2D`、`WaveformScope::All`、`Timebase::Sec2`、`right_pane_collapsed: true`）で初期化している。

なお、右ペイン（[render_right_pane](../../crates/voxid-gui/src/app.rs#L10013-L10016)）には音声プロファイルパネルのみが配置されており、タブ切り替えは存在しない。
一方、タブ切り替えは左サイドバーの [SidebarTab](../../crates/voxid-gui/src/app.rs#L920-L925)（`Devices` と `Assets`）に存在する。
さらに、`IoGroup`（[86〜97 行目](../../crates/voxid/src/ui_state/mod.rs#L86-L97)）には `collapsed: bool` と `toggle_group_collapsed`（[714 行目](../../crates/voxid/src/ui_state/mod.rs#L714)）がある。

### 3. `app.rs`、`node_editor.rs`、および `bridge.rs` の現状

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1380-L1507) の `VoxidApp::new_with_config_and_runtime_dir` は、`ui_layout` から `split_ratio`、`eq_panel_height_px`、`deck_height_px`、および `inspector_height_px` の 4 項目だけを復元している。
一方で、`graph_pan: (0.0, 0.0)`、`graph_zoom: 1.0`、`sidebar_tab: SidebarTab::default()`、`show_eq_panel: true`、`se_selected_queue_id: None`、および `se_panel_collapsed: false` は起動時に固定値で初期化されている。

ノードエディタのズーム倍率 `graph_zoom` は、[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1218) および [1524 行目](../../crates/voxid-gui/src/node_editor.rs#L1524) で `[0.5, 2.0]` の範囲に制限されている。

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3419-L3426) の `GuiEngineBridge::set_ui_layout` は、`layout.clamped()` を比較して変化があるときだけ `self.config.ui_layout` を更新し、`self.mark_dirty()` を呼んでいる。
同ファイルの `sync_into_shell_state`（[1242〜1258 行目](../../crates/voxid-gui/src/bridge.rs#L1242-L1258)）は、`IoGroup` の生成時に `collapsed: false` を固定設定している。

## 実装すること

本 ADR では、UI の表示状態とレイアウト設定を安全に保存および復元するため、以下の 4 点を実装する。

### 1. `UiLayoutConfig` と `ChannelGroup` の後方互換拡張

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `UiLayoutConfig` に `#[serde(default)]` 付きで次のフィールドを追加し、旧 `config.toml` に `[ui_layout]` セクション自体または新フィールドが欠落していても既定値で読み込めるようにする。

- `center_pane_mode: CenterPaneMode`（既定値 `CenterPaneMode::Waveform2D`）
- `right_pane_collapsed: bool`（既定値 `true`）
- `sidebar_tab: SidebarTab`（既定値 `SidebarTab::Devices`）
- `show_eq_panel: bool`（既定値 `true`）
- `se_panel_collapsed: bool`（既定値 `false`）
- `se_selected_queue_id: Option<String>`（既定値 `None`、`#[serde(default, skip_serializing_if = "Option::is_none")]`）
- `waveform_scope: WaveformScope`（既定値 `WaveformScope::All`）
- `timebase: Timebase`（既定値 `Timebase::Sec2`）
- `graph_zoom: f32`（既定値 `1.0`）
- `graph_pan_x: f32`（既定値 `0.0`）
- `graph_pan_y: f32`（既定値 `0.0`）

なお、`UiLayoutConfig` は `se_selected_queue_id: Option<String>` を保持するため `Copy` を外して `Clone` とし、`CenterPaneMode`、`WaveformScope`、`Timebase`、および `SidebarTab`（`crates/voxid/src/ui_state/mod.rs` へ移動して `voxid_gui::app::SidebarTab` として再エクスポートする）には `Serialize` と `Deserialize` および `#[serde(rename_all = "snake_case")]` を付与する。

また、グループの折りたたみ状態を永続化するため、`ChannelGroup` に `#[serde(default, skip_serializing_if = "is_false")] pub collapsed: bool` を追加する。

### 2. TOML 手編集に対する安全側デシリアライズ、値域クランプ、およびフォールバック

利用者が `config.toml` を直接手編集した場合でも設定全体のパースエラーや起動失敗を起こさないよう、次の安全側（fail-safe）規則を適用する。

- **未知キーの無視**: `UiLayoutConfig` には `#[serde(default)]` のみを付与し、`deny_unknown_fields` を使用しないことで、`[ui_layout]` 内の未知キーを無視して読み込みを継続する。
- **フィールド単位の安全デシリアライズ**: `UiLayoutConfig` の各フィールドおよび `ChannelGroup.collapsed` には `#[serde(deserialize_with = "...")]` を適用し、手編集による未知の列挙値文字列（例: `center_pane_mode = "typo"`）、型違い（例: `show_eq_panel = "yes"` や `graph_zoom = "abc"`）、または範囲外値があっても、そのフィールドだけを安全側の既定値へフォールバックして `VoxidConfig::from_toml_str` と `VoxidConfig::validate` を成功させる。
- **値域クランプと無効参照フォールバック**: `UiLayoutConfig::clamped(&self) -> Self` および起動時復元処理では、不正な値や削除済みリソースへの参照によって UI が破綻しないよう次の検証を行う。

| 対象 | 有効範囲または条件 | 不正時、型違い時、または未存在時のフォールバック |
| --- | --- | --- |
| `graph_zoom` | 有限値かつ `[0.5, 2.0]` | 非有限値または型違いなら `1.0`、範囲外なら `[0.5, 2.0]` にクランプ |
| `graph_pan_x` / `graph_pan_y` | 有限値かつ `[-100_000.0, 100_000.0]` | 非有限値または型違いなら `0.0`、範囲外なら `[-100_000.0, 100_000.0]` にクランプ |
| `split_ratio` / 各種パネル高さ | 既存の `ADR 0060` および `ADR 0084` の範囲 | 型違い時は各既定値、非有限値や範囲外時は `clamp_finite` による正規化 |
| `center_pane_mode` / `sidebar_tab` / `waveform_scope` / `timebase` | 定義済みの `snake_case` 列挙値 | 未知文字列や型違い時は各列挙型の既定値 |
| `right_pane_collapsed` / `show_eq_panel` / `se_panel_collapsed` / `ChannelGroup.collapsed` | 真偽値 | 型違い時は各フィールドの既定値（`ChannelGroup.collapsed` は `false`） |
| `se_selected_queue_id` | 非空かつ空白のみでない文字列であり、`config.se_queues` 内に一致する `queue_id` が存在 | 空文字、空白のみ、型違い、または未存在 ID の場合は `None`（All Queues 表示） |

### 3. `GuiEngineBridge` を経由した非同期デバウンス保存

すべての永続化対象 UI 状態の変更は、メインスレッドで同期 `File::sync_all` や `AudioIoDriver` 再起動を行わず、[ADR 0072](0072-immediate-config-save-on-edit.md) および [ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) に従い `mark_dirty()` による 5 秒末尾デバウンス保存へ統一する。

`VoxidApp` に現在の永続化対象状態を `UiLayoutConfig` へ組み立てて `bridge.set_ui_layout(...)` を呼ぶ補助メソッドを追加し、次の操作完了時に呼び出す。

1. センターペインモード切替（`Waveform2D` / `NodeEditor` / `Split`）
2. 右ペインの開閉（ツールバーボタンおよびノードダブルクリックによる自動展開）
3. 左サイドバータブ切替（`Devices` / `Assets`、ファイルドロップ時の自動切替を含む）
4. EQ パネルの表示切替（`show_eq_panel`）
5. 波形スコープ切替（`All` / `EnabledOnly` / `SelectedOnly`、および `toggle_waveform_enabled_only`）とタイムベース切替（`500 ms` / `2 s` / `10 s`）
6. ノードエディタのズーム操作（ボタンクリックおよびホイールスクロール）とパン終了（`mouse_up`）
7. 下部 SE デッキの折りたたみ切替（`se_panel_collapsed`）および SE キュー選択（`se_selected_queue_id`）
8. ペイン境界ドラッグ終了（既存の `finish_pane_height_drag`）

あわせて、`GuiEngineBridge` に `set_group_collapsed(&mut self, id: GroupId, collapsed: bool) -> Result<(), EngineError>` を追加する。
このメソッドは `self.config.groups.get_mut(id.0 as usize)` の存在を確かめたうえで `grp.collapsed` を更新し、`mark_dirty()` のみを呼ぶ（変更がない場合は no-op とし、`apply_structural_config` は呼ばない）。

### 4. アプリ起動時および状態同期時の復元

`VoxidApp::new_with_config_and_runtime_dir` は、`bridge.config().ui_layout.clamped()` を読み取り、`state.center_pane_mode`、`state.right_pane_collapsed`、`state.waveform_scope`、`state.timebase`、`sidebar_tab`、`show_eq_panel`、`se_panel_collapsed`、`graph_zoom`、`graph_pan`、および `se_selected_queue_id`（`config.se_queues` に存在する場合のみ）を初期状態として復元する。

また、`GuiEngineBridge::sync_into_shell_state` は、`IoGroup` を構築する際に `collapsed: false` ではなく `collapsed: g.collapsed` を設定する。
本 ADR の実装完了時には [docs/specifications.md](../specifications.md) の GUI 永続化仕様も更新する。

## 実装しないこと

永続化対象と一時状態の境界を明確にするため、次の項目は `config.toml` へ保存しない。

- モーダル、ピッカー、コンテキストメニュー、およびインライン編集状態（`active_picker`、`picker_search_query`、`node_context_menu`、`edge_context_menu`、`channel_context_menu`、`inline_rename`、`profile_rename`、`stage_rename`、`group_rename_input`、`eq_freq_input`、`show_settings_panel`、`show_manual_asset_form`、`foley_editor`、`consent_prompt`）
- ドラッグ中および操作途中の状態（`dragging_node`、`dragging_node_raw`、`panning_canvas`、`active_snap_guides`、`pending_wire_from`、`marquee_select`、`dragging_fader`、`dragging_dsp_param`、`eq_dragging_band`、`binaural_dragging_node`、`binaural_elev_dragging_node`、`pane_height_drag`、`drag_start_graph_snapshot`）
- 検索入力、一時フィルタ、ページ番号、波形フリーズ、選択ターゲット、および Undo/Redo 履歴（`sidebar_filter`、`se_search_query`、`se_search_focused`、`se_page_index`、`asset_filter`、`frozen`、`selected_target`、`graph_selection`、`selected_graph_nodes`、`graph_undo_stack`、`graph_redo_stack`）
- BGM やアセットの再生状態（`bgm_playing`、`file_loop_playing`、`previewing_asset_input`）

## 型とデータ構造

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) に `SidebarTab` を移動（または共有定義）し、列挙型へ `Serialize` と `Deserialize` を付与する。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CenterPaneMode {
    #[default]
    Waveform2D,
    NodeEditor,
    Split,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarTab {
    #[default]
    Devices,
    Assets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveformScope {
    EnabledOnly,
    #[default]
    All,
    SelectedOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Timebase {
    Ms500,
    #[default]
    Sec2,
    Sec10,
}
```

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に手編集時のフィールド単位フォールバック用デシリアライザと座標クランプ定数を追加し、`UiLayoutConfig` および `ChannelGroup` を次のように拡張する。

```rust
pub const GRAPH_ZOOM_MIN: f32 = 0.5;
pub const GRAPH_ZOOM_MAX: f32 = 2.0;
pub const GRAPH_ZOOM_DEFAULT: f32 = 1.0;

pub const GRAPH_PAN_MIN: f32 = -100_000.0;
pub const GRAPH_PAN_MAX: f32 = 100_000.0;
pub const GRAPH_PAN_DEFAULT: f32 = 0.0;

fn deserialize_or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de> + Default,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(T::deserialize(value).unwrap_or_default())
}

fn deserialize_optional_non_empty_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(match value {
        toml::Value::String(s) if !s.trim().is_empty() => Some(s),
        _ => None,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiLayoutConfig {
    #[serde(deserialize_with = "deserialize_split_ratio_or_default")]
    pub split_ratio: f32,
    #[serde(deserialize_with = "deserialize_eq_panel_height_or_default")]
    pub eq_panel_height_px: f32,
    #[serde(deserialize_with = "deserialize_deck_height_or_default")]
    pub deck_height_px: f32,
    #[serde(
        default = "default_inspector_height_px",
        deserialize_with = "deserialize_inspector_height_or_default"
    )]
    pub inspector_height_px: f32,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub center_pane_mode: CenterPaneMode,
    #[serde(deserialize_with = "deserialize_bool_true_on_err")]
    pub right_pane_collapsed: bool,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub sidebar_tab: SidebarTab,
    #[serde(deserialize_with = "deserialize_bool_true_on_err")]
    pub show_eq_panel: bool,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub se_panel_collapsed: bool,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_non_empty_string"
    )]
    pub se_selected_queue_id: Option<String>,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub waveform_scope: WaveformScope,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub timebase: Timebase,
    #[serde(deserialize_with = "deserialize_graph_zoom_or_default")]
    pub graph_zoom: f32,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub graph_pan_x: f32,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub graph_pan_y: f32,
}

pub struct ChannelGroup {
    // ... 既存フィールド ...
    #[serde(
        default,
        skip_serializing_if = "is_false",
        deserialize_with = "deserialize_or_default"
    )]
    pub collapsed: bool,
}
```

## 不変条件

- I1: `[ui_layout]` セクションを持たない旧 `config.toml`、および一部フィールドのみを持つ `config.toml` をデシリアライズしたとき、欠落フィールドはすべて `UiLayoutConfig::default()` および `ChannelGroup::collapsed == false` と一致する。
- I2: `UiLayoutConfig::clamped()` は、`graph_zoom` を有限かつ `[0.5, 2.0]`（非有限時は `1.0`）の範囲内に、`graph_pan_x` と `graph_pan_y` を有限かつ `[-100_000.0, 100_000.0]`（非有限時は `0.0`）の範囲内に正規化する。
- I3: 起動時の UI 状態復元において、`se_selected_queue_id` が空文字、空白のみ、型違い、または `config.se_queues` に存在しない ID の場合は `None` にフォールバックし、存在する有効なキュー ID の場合はそのキュー ID が選択される。
- I4: `GuiEngineBridge::set_ui_layout` および `set_group_collapsed` は、変更がある場合に `mark_dirty()` による非同期デバウンス保存のみを予約し、同期 `File::sync_all` と `apply_structural_config`（`AudioIoDriver` 再起動）を実行しない。
- I5: 永続化対象の各 UI 状態（`center_pane_mode`、`right_pane_collapsed`、`sidebar_tab`、`show_eq_panel`、`se_panel_collapsed`、`se_selected_queue_id`、`waveform_scope`、`timebase`、`graph_zoom`、`graph_pan`、およびグループの `collapsed`）を変更してデバウンス保存または終了時フラッシュを実行したあと、同じ `config.toml` から再起動した `VoxidApp` は変更後の値と一致する状態で起動する。
- I6: 手編集によって `[ui_layout]` 内に未知キー、未知の列挙値文字列、型違いの値、または不正な `ChannelGroup.collapsed` が書かれた `config.toml` に対しても、`VoxidConfig::from_toml_str` および `VoxidConfig::validate` はエラーを返さず、不正フィールドのみを安全側の既定値へフォールバックする。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `[ui_layout]` を含まない旧 `config.toml` | 全 UI 状態フィールドが既定値で読み込まれる | I1 |
| `[ui_layout]` に未知キー、`center_pane_mode = "typo"`、`show_eq_panel = "yes"`、`collapsed = "bad"` | `from_toml_str` と `validate` が成功し、不正フィールドのみ既定値になる | I6 |
| `graph_zoom = NaN` または `0.1` または `5.0` | `NaN` は `1.0`、`0.1` は `0.5`、`5.0` は `2.0` に正規化される | I2 |
| `graph_pan_x = Infinity`, `graph_pan_y = -200_000.0` | `graph_pan_x` は `0.0`、`graph_pan_y` は `-100_000.0` に正規化される | I2 |
| `se_selected_queue_id = ""` または `Some("deleted-queue")` | `None` にフォールバックする | I3 |
| 存在しない `GroupId(99)` への `set_group_collapsed` | `Err(EngineError::InvalidConfig(_))` を返し `has_pending_save()` は `false` のまま | I4 |
| 全永続化 UI 状態を変更し `shutdown()` でフラッシュ後に再起動 | 再起動後の `VoxidApp` が変更後の全 UI 状態と一致する | I5 |

## 受けいれ条件

- A1: 旧形式の `config.toml`（`[ui_layout]` 欠落、または既存の 4 フィールドのみ記載）がエラーなく読み込まれ、新フィールドが既定値で補完される。
- A2: `graph_zoom` の範囲外値（`0.5` 未満または `2.0` 超）が `[0.5, 2.0]` に、`graph_pan_x` / `graph_pan_y` の範囲外値（`±100_000.0` 超）が `[-100_000.0, 100_000.0]` にクランプされ、非有限値が既定値（`1.0` または `0.0`）へフォールバックする。
- A3: 空文字、空白のみ、型違い、または削除済みの SE キュー ID が `config.toml` に書かれていても、起動時に `None`（All Queues）へ安全にフォールバックする。
- A4: センターペインモード、右ペイン開閉、サイドバータブ、EQ パネル表示、SE デッキ折りたたみと選択キュー、波形スコープとタイムベース、ノードエディタのズームとパン、およびグループ折りたたみを変更してアプリを終了し再起動すると、変更後の状態がそのまま復元される。
- A5: UI 状態の変更操作で `apply_structural_config` や同期保存が走らず、[ADR 0072](0072-immediate-config-save-on-edit.md) の `pending_save` と [ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) の波形非停止原則を満たす。
- A6: 手編集された `[ui_layout]` の未知キー、未知列挙値文字列、数値や真偽値の型違い、および `ChannelGroup.collapsed` の型違いを含む `config.toml` でも `VoxidConfig::from_toml_str` と `VoxidConfig::validate` が成功し、安全側の既定値で `VoxidApp` が起動する。

## テスト設計

単体テストおよび GPUI 統合テストファイル `crates/voxid-gui/tests/adr0094_ui_state_persistence.rs` を作成し、以下のテストを実装する。

1. `adr0094_i1_a1_legacy_toml_deserializes_with_defaults`: `[ui_layout]` を持たない旧 TOML と 4 フィールドのみの TOML を読み込み、新フィールドと `ChannelGroup.collapsed` が既定値になることを検証する。
2. `adr0094_i2_a2_clamps_graph_zoom_and_pan_boundaries`: `graph_zoom` の境界外値（`0.1`、`5.0`、`NaN`、`Inf`）と `graph_pan_x` / `graph_pan_y` の非有限値および極端値（`-200_000.0`、`200_000.0`）が仕様どおり正規化されることを検証する。
3. `adr0094_i3_a3_invalid_or_missing_se_queue_falls_back_to_none`: 空文字（`""`）、空白のみ、および `se_queues` に存在しない `se_selected_queue_id` を含む設定で `VoxidApp` を起動し、`se_selected_queue_id` が `None` にフォールバックすることを検証する。
4. `adr0094_i4_a5_ui_state_changes_use_debounced_save_without_reload`: `set_ui_layout` と `set_group_collapsed` が `pending_save` のみを立て、`config_save_count()` を即座に増やさず、`shutdown()` 時に保存されること、および存在しない `GroupId` でエラーを返すことを検証する。
5. `adr0094_i5_a4_roundtrip_persists_and_restores_all_ui_state`: `VoxidApp` 上でセンターペインモード、右ペイン開閉、サイドバータブ、EQ パネル表示、SE デッキ折りたたみとキュー選択、波形スコープとタイムベース、ノードエディタのズームとパン、およびグループ折りたたみを変更し、フラッシュ後に新しい `VoxidApp` を起動して全項目が復元されることを検証する。
6. `adr0094_i6_a6_hand_edited_invalid_ui_toml_fails_safe`: `[ui_layout]` の未知キー、未知列挙値文字列（`"typo"`）、型違い（`"yes"`, `123`）、および不正な `ChannelGroup.collapsed` を含む TOML を `VoxidConfig::from_toml_str` と `validate` に通し、エラーにならず安全側の既定値で復元されることを検証する。

## トレードオフ

`UiLayoutConfig` に `se_selected_queue_id: Option<String>` を含めることで、UI 表示状態が `[ui_layout]` セクションに一元化される反面、`UiLayoutConfig` は `Copy` トレイトを実装できなくなる（`Clone` のみ）。
しかし、`set_ui_layout` の呼び出し箇所は `app.rs` 内の一部に限られており、`Copy` から `Clone` への変更に伴う影響は局所的である。

また、グループ折りたたみ状態を `UiLayoutConfig` 内の ID リスト（`Vec<String>`）ではなく `ChannelGroup.collapsed` に持たせることで、グループ削除時に孤立した ID が設定ファイルに残る問題を構造的に防げる。
一方で、`MixerSnapshot` が `Vec<ChannelGroup>` を共有しているため、スナップショット切替時にはスナップショット側が保持する折りたたみ状態が適用される。

## 参考文献

- [ADR 0060: メインペイン上下分割スプリッタのドラッグ調整とレイアウト永続化](0060-draggable-main-pane-height-splitters.md)
- [ADR 0072: 全編集操作の 5 秒デバウンス保存統合と終了時確実フラッシュ](0072-immediate-config-save-on-edit.md)
- [ADR 0084: 左サイドバーインスペクタ高さのドラッグ調整と永続化](0084-draggable-sidebar-inspector-height.md)
- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
