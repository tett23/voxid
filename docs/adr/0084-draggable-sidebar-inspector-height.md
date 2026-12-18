# ADR 0084: 左サイドバー下部インスペクタの高さドラッグ調整と永続化

Status: proposed

## 文脈

現在の `voxid-gui` では、左サイドバー下部のミキサーインスペクタ領域（`render_inspector`）の高さが `280.0` px の固定値として定義されている。
しかし、選択中のチャンネルに入出力ルーティングや複数のサイドチェインダッキング設定がぶら下がると、固定高さ `280.0` px では設定項目が縦に収まらず、インスペクタ内部のスクロール操作が増える。
一方で、チャンネルやグループが少数しかない状態では、上側のチャンネル一覧（`sidebar-scroll`）に余白が残り、利用者がその余白をインスペクタへ譲りたくても調整する手段が存在しない。

他方、中央ペインと下部 BGM/SE デッキの高さ調整については、[ADR 0060](0060-draggable-main-pane-height-splitters.md) によって水平スプリッタ基盤（`PaneHeightDragTarget`、`render_pane_height_divider`、`effective_panel_height`、`UiLayoutConfig`）がすでに導入されている。
また、レイアウト変更を含む非構造設定の保存基盤についても、[ADR 0072](0072-immediate-config-save-on-edit.md) によって `GuiEngineBridge::set_ui_layout` を経由した 5 秒デバウンス保存および終了時フラッシュが確立されている。

そこで本 ADR では、[ADR 0060](0060-draggable-main-pane-height-splitters.md) の水平スプリッタ基盤と [ADR 0072](0072-immediate-config-save-on-edit.md) の永続化基盤を左サイドバーへ拡張し、`sidebar-scroll` と `render_inspector` の境界にドラッグ可能な水平ディバイダを追加する設計を定める。
あわせて、インスペクタの最小高さを現行の `280.0` px に維持しつつ、上方向へドラッグして伸ばす際には上側の `sidebar-scroll` が潰れない範囲へ制限し、確定した高さを `UiLayoutConfig` に保存して再起動時に復元する契約を定義する。

## 調査した事項

`main` ブランチ（コミット `02fcd8a`）の `crates/voxid-gui/`、`crates/voxid/src/config.rs`、および既存テストを調査し、以下の事実を確かめた。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4516-L4533) の `render_sidebar` は、幅 `330.0` px、高さ `h_full()` の縦並び `flex_col` コンテナ内に `header`、`.id("sidebar-scroll").flex_1().overflow_y_scroll()`、および `self.render_inspector(cx)` を順に配置しており、`sidebar-scroll` に `.min_h(px(0.0))` と `.debug_selector` が無く、両領域の境界にスプリッタを持たない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4426-L4508) の `render_sidebar` 内の `header` は、`Devices` タブ（通常時およびフィルタ表示時）と `Assets` タブで表示行数が変わるため、サイドバー全体ではなく `header` より下の領域の高さが `sidebar-scroll` と `render_inspector` の実質的な配分対象となる。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L7170-L7180) の `render_inspector` は、要素 ID `"inspector-scroll"`（`.debug_selector(|| "inspector-scroll".to_string())`）のコンテナに `.h(px(280.0))` を固定指定しており、`.flex_shrink_0()` を持たない。なお、[crates/voxid-gui/tests/adr0046_right_pane_vc.rs](../../crates/voxid-gui/tests/adr0046_right_pane_vc.rs#L281-L288) が `debug_bounds("inspector-scroll")` を参照している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L60-L161) は、`PANE_DIVIDER_HEIGHT_PX = 6.0`、`PaneHeightDragTarget`（`SplitRatio`、`EqPanelHeight`、`BottomDeckHeight`）、`PaneHeightDragState`、`apply_pane_height_drag`、および `effective_panel_height` を定義している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L7182-L7273) は、`begin_pane_height_drag`、`update_pane_height_drag`、`finish_pane_height_drag`、および `render_pane_height_divider` を定義している。`render_pane_height_divider` は `.id(id)` と `.cursor_row_resize()` を設定し、`on_mouse_down` で `cx.stop_propagation()` を呼ぶが、`.debug_selector` は付与していない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8787-L8864) の `VoxidApp::render` は、ルート要素の `on_mouse_move`、`on_mouse_up`、および `on_mouse_up_out` で `pane_height_drag` を更新および確定し、`update_pane_height_drag` が `true` を返したときは後続の `dragging_dsp_param` と `dragging_fader` 処理をスキップする。また、`render_gain_bar`（[app.rs](../../crates/voxid-gui/src/app.rs#L9796)）や EQ カーブおよびノードエディタのハンドラも `pane_height_drag.is_some()` 時にドラッグ開始と更新を抑止している。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L464-L550) の `UiLayoutConfig` は `#[serde(default)]` 付きで `split_ratio`、`eq_panel_height_px`、および `deck_height_px` を保持し、`clamped()` で各範囲へ丸める。[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2714-L2721) の `GuiEngineBridge::set_ui_layout` は `layout.clamped()` を `self.config.ui_layout` へ設定して変化時のみ `mark_dirty()` を呼び出す。
- [crates/voxid-gui/tests/adr0060_pane_splitters.rs](../../crates/voxid-gui/tests/adr0060_pane_splitters.rs#L164-L192) および [crates/voxid-gui/tests/adr0072_debounced_save_and_flush.rs](../../crates/voxid-gui/tests/adr0072_debounced_save_and_flush.rs#L389-L392) は `UiLayoutConfig` を構造体リテラルで初期化しており、新フィールド追加時に `..Default::default()` または明示フィールドの補完が必要となる。

## 実装すること

本 ADR では、[ADR 0060](0060-draggable-main-pane-height-splitters.md) のスプリッタ機構と [ADR 0072](0072-immediate-config-save-on-edit.md) の永続化機構を用いて、以下の 5 点を実装する。

### 1. 左サイドバーへの水平スプリッタ配置と `sidebar-body` 領域の計測

`render_sidebar` 内で `header` の直下に配置するボディ領域（`.id("sidebar-body")`、`.relative().flex_1().min_h(px(0.0)).flex().flex_col().overflow_hidden()`）を新設し、このコンテナへ `bounds_tracker(Rc::clone(&self.sidebar_body_bounds))` を配置する。
その内側に、上から順に `sidebar-scroll`（`.id("sidebar-scroll").debug_selector(|| "sidebar-scroll".to_string()).flex_1().min_h(px(0.0)).overflow_y_scroll()`）、`self.render_pane_height_divider("inspector-height-divider", PaneHeightDragTarget::InspectorHeight, cx)`、および `self.render_inspector(cx)` を配置する。

`header` を除く `sidebar-body` の高さを計測対象とすることで、`Devices` タブと `Assets` タブの切替やフィルタ行表示の有無で `header` の高さが変わっても、`sidebar-scroll` と `inspector-scroll` で配分可能な正味の高さが正確に取得できる。
あわせて、`render_pane_height_divider` に `.debug_selector(move || id.to_string())` を付与し、`inspector-height-divider` を GPUI 結合テストから直接操作および計測できるようにする。

### 2. 最小高さ保証と上方向拡張時の `sidebar-scroll` 保護

`INSPECTOR_HEIGHT_MIN_PX` と `INSPECTOR_HEIGHT_DEFAULT_PX` を現行高さと一致する `280.0` px とし、許容上限 `INSPECTOR_HEIGHT_MAX_PX` を `720.0` px、上側のチャンネル一覧へ必ず残す最小高さを `SIDEBAR_LIST_MIN_HEIGHT_PX = 120.0` px と定める。
設定値のクランプ関数 `clamp_inspector_height(height_px: f32) -> f32` は、非有限値（`NaN` や無限大）に対して `INSPECTOR_HEIGHT_DEFAULT_PX`（`280.0` px）を返し、有限値に対して `[INSPECTOR_HEIGHT_MIN_PX, INSPECTOR_HEIGHT_MAX_PX]`（`[280.0, 720.0]` px）へクランプする。

`render_inspector` では、まず `desired_h = clamp_inspector_height(self.inspector_height_px)` を求め、次に `sidebar_body_bounds` が計測済み（`Some(b)`）のときは `available_px = (f32::from(b.size.height) - PANE_DIVIDER_HEIGHT_PX).max(0.0)` に対して既存の `effective_panel_height(desired_h, INSPECTOR_HEIGHT_MIN_PX, available_px, SIDEBAR_LIST_MIN_HEIGHT_PX)` で実効高さ `effective_h` を算出する。
`sidebar_body_bounds` が未計測（`None`）の初回描画時は `effective_h = desired_h` とし、`inspector-scroll` コンテナに `.h(px(effective_h)).flex_shrink_0()` を指定して従来の `.debug_selector(|| "inspector-scroll".to_string())` を維持する。

この計算により、十分なウィンドウ高さがある通常状態ではインスペクタが `280.0` px より低く縮まないことが保証される。
同時に、ウィンドウ高さが極端に小さく `available_px < INSPECTOR_HEIGHT_MIN_PX + SIDEBAR_LIST_MIN_HEIGHT_PX` となる場合に限っては `effective_panel_height` によって `sidebar-scroll` の最小高さ `SIDEBAR_LIST_MIN_HEIGHT_PX`（`120.0` px）の確保が優先され、上側の一覧操作が不能になることを防ぐ。

### 3. ドラッグ状態管理と干渉抑止

`PaneHeightDragTarget` に `InspectorHeight` バリアントを追加し、`VoxidApp` に `pub inspector_height_px: f32` と `sidebar_body_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>` を追加する。
`begin_pane_height_drag(PaneHeightDragTarget::InspectorHeight, start_mouse_y)` では、`container_height_px` に `sidebar_body_bounds` の高さから `PANE_DIVIDER_HEIGHT_PX` を引いた値（未計測時は `0.0`）を記録する。
さらに、`container_height_px > 0.0` のときは `effective_panel_height(self.inspector_height_px, INSPECTOR_HEIGHT_MIN_PX, container_height_px, SIDEBAR_LIST_MIN_HEIGHT_PX).max(INSPECTOR_HEIGHT_MIN_PX)` を `start_value` に設定し、縮小状態からドラッグを始めた場合でもポインタ移動に即座に追従してジャンプしないようにする。

`apply_pane_height_drag` の `PaneHeightDragTarget::InspectorHeight` 分岐では、上方向ドラッグ（`dy = current_mouse_y - drag.start_mouse_y < 0`）で高さが増加し下方向ドラッグで減少するよう `raw = clamp_inspector_height(drag.start_value - dy)` を計算する。
そのうえで `drag.container_height_px.is_finite() && drag.container_height_px > 0.0` のときは、上側の `sidebar-scroll` へ `SIDEBAR_LIST_MIN_HEIGHT_PX` を残す上限 `container_cap = (drag.container_height_px - SIDEBAR_LIST_MIN_HEIGHT_PX).max(INSPECTOR_HEIGHT_MIN_PX)` を用いて `raw.min(container_cap)` を返し、それ以外（未計測時や `0.0` 以下）では `raw` をそのまま返す。
これにより、上方向へ行き過ぎたドラッグ後も境界に張り付いて下方向へ戻す際の不感帯（遊び）が発生せず、かつ設定値としての `inspector_height_px` が `280.0` px 未満へ落ちない。

ドラッグ中の干渉抑止は既存の `pane_height_drag` 機構を共有する。
`inspector-height-divider` の `on_mouse_down` が `cx.stop_propagation()` を呼んで開始した後は、`VoxidApp::render` の `on_mouse_move` が `update_pane_height_drag` で処理して早期リターンするため、インスペクタ内のゲインフェーダー（`render_gain_bar`）やチャンネル行の `DraggedChannel` ドラッグおよび中央ペインのノードや EQ 操作と干渉しない。

### 4. `UiLayoutConfig` への永続化と後方互換および再起動復元

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `UiLayoutConfig` に `#[serde(default = "default_inspector_height_px")] pub inspector_height_px: f32` を追加し、`UiLayoutConfig::default()` で `INSPECTOR_HEIGHT_DEFAULT_PX`（`280.0` px）を、`UiLayoutConfig::clamped()` で `Self::clamp_inspector_height_px(self.inspector_height_px)` を適用する。
これにより、`[ui_layout]` セクション自体が欠落した旧 `config.toml` に加えて、`[ui_layout]` 内に `split_ratio` 等のみを含み `inspector_height_px` が欠落した既存 `config.toml` も既定値 `280.0` px で後方互換を維持してデシリアライズできる。

ドラッグ確定時（`on_mouse_up` および `on_mouse_up_out` が呼ぶ `finish_pane_height_drag`）には、`bridge.set_ui_layout(UiLayoutConfig { split_ratio: self.split_ratio, eq_panel_height_px: self.eq_panel_height_px, deck_height_px: self.deck_height_px, inspector_height_px: self.inspector_height_px })` を呼び出す。
[ADR 0072](0072-immediate-config-save-on-edit.md) の方針に従い、ドラッグ中の毎フレームでは `VoxidApp` の描画状態のみを更新してディスク I/O を行わず、確定時の `set_ui_layout` による `mark_dirty()` と 5 秒デバウンス保存またはウィンドウクローズおよびアプリ終了時の即時フラッシュで `config.toml` へ永続化する。
再起動時は `VoxidApp::new_with_config_and_runtime_dir` が `bridge.config().ui_layout.clamped()` から `inspector_height_px` を取り出して `VoxidApp.inspector_height_px` を初期化する。

### 5. 既存テストおよび仕様書の更新

[crates/voxid-gui/tests/adr0060_pane_splitters.rs](../../crates/voxid-gui/tests/adr0060_pane_splitters.rs) および [crates/voxid-gui/tests/adr0072_debounced_save_and_flush.rs](../../crates/voxid-gui/tests/adr0072_debounced_save_and_flush.rs) にある `UiLayoutConfig` 構造体リテラルへ `..Default::default()` または `inspector_height_px` フィールドを補完する。
また、本 ADR の実装と同時に [docs/specifications.md](../specifications.md) の「GUI」節にある左サイドバー下部ミキサーインスペクタの説明を更新し、高さドラッグ調整と `UiLayoutConfig` への保存を追記する。

## 実装しないこと

- 左サイドバー全体の横幅（現行 `330.0` px）を変更する垂直スプリッタの追加。
- ダブルクリックによる既定高さ（`280.0` px）リセットやキーボードショートカットによるインスペクタ高さ変更。
- ドラッグ途中の毎フレームでの即時 `save_config` 実行（[ADR 0072](0072-immediate-config-save-on-edit.md) の `set_ui_layout` と末尾デバウンス保存に統合する）。
- インスペクタ領域の完全な折りたたみボタン（トグルによる非表示化）の追加。

## 型とデータ構造

### `crates/voxid/src/config.rs`

`UiLayoutConfig` と関連定数を以下のとおり拡張する。

```rust
/// Minimum height of the left sidebar inspector in logical pixels (ADR 0084).
pub const INSPECTOR_HEIGHT_MIN_PX: f32 = 280.0;
/// Maximum height of the left sidebar inspector in logical pixels (ADR 0084).
pub const INSPECTOR_HEIGHT_MAX_PX: f32 = 720.0;
/// Default height of the left sidebar inspector in logical pixels (ADR 0084).
pub const INSPECTOR_HEIGHT_DEFAULT_PX: f32 = 280.0;

const fn default_inspector_height_px() -> f32 {
    INSPECTOR_HEIGHT_DEFAULT_PX
}

/// Persistent GUI pane split ratios and panel heights in logical pixels (ADR 0060, ADR 0084).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiLayoutConfig {
    pub split_ratio: f32,
    pub eq_panel_height_px: f32,
    pub deck_height_px: f32,
    #[serde(default = "default_inspector_height_px")]
    pub inspector_height_px: f32,
}
```

`UiLayoutConfig` には `clamp_inspector_height_px(height_px: f32) -> f32` を追加し、`clamped(self)` で `inspector_height_px` も合わせてクランプする。

### `crates/voxid-gui/src/app.rs`

`SIDEBAR_LIST_MIN_HEIGHT_PX`、クランプ関数、`PaneHeightDragTarget::InspectorHeight`、および `VoxidApp` フィールドを追加する。

```rust
/// Minimum height reserved for the left sidebar scrollable list above the inspector (ADR 0084).
pub const SIDEBAR_LIST_MIN_HEIGHT_PX: f32 = 120.0;

/// Active splitter target during a vertical pane-height drag (ADR 0060, ADR 0084).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneHeightDragTarget {
    SplitRatio,
    EqPanelHeight,
    BottomDeckHeight,
    InspectorHeight,
}

/// Clamps `inspector_height_px` into `[280.0, 720.0]` (ADR 0084).
#[must_use]
pub fn clamp_inspector_height(height_px: f32) -> f32 {
    UiLayoutConfig::clamp_inspector_height_px(height_px)
}
```

`VoxidApp` には以下の 2 フィールドを追加する。

- `pub inspector_height_px: f32`
- `sidebar_body_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>`

## 不変条件

- `I1`: 任意のドラッグ位置、`inspector_height_px`、および `sidebar_body` 利用可能高さに対して、保持される `inspector_height_px` は `[INSPECTOR_HEIGHT_MIN_PX, INSPECTOR_HEIGHT_MAX_PX]`（`[280.0, 720.0]` px、非有限値は `280.0` px）にクランプされて `280.0` px 未満へ縮まず、かつ描画時の実効高さ `effective_h` は `sidebar-scroll` に `SIDEBAR_LIST_MIN_HEIGHT_PX`（`120.0` px）を残す上限 `(available_px - SIDEBAR_LIST_MIN_HEIGHT_PX).max(0.0)` 以下に保たれる。
- `I2`: `pane_height_drag` が `Some(PaneHeightDragState { target: PaneHeightDragTarget::InspectorHeight, .. })` である間は `inspector_height_px` のみが更新され、他のスプリッタ値（`split_ratio`、`eq_panel_height_px`、`deck_height_px`）およびインスペクタや一覧内のフェーダーとドラッグ操作（`dragging_fader`、`eq_dragging_band`、`dragging_dsp_param`）は開始および更新されない。
- `I3`: `[ui_layout]` 全体または `inspector_height_px` フィールドのみが省略された既存 `VoxidConfig` は `inspector_height_px = 280.0` でデシリアライズされ、起動時復元では `[280.0, 720.0]` へクランプされた値が `VoxidApp.inspector_height_px` に適用され、ドラッグ確定時（`on_mouse_up` または `on_mouse_up_out`）に `GuiEngineBridge::set_ui_layout` を経由して `config.ui_layout` 更新と `pending_save` 予約（およびフラッシュと再起動後の復元）が行われる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `inspector-height-divider` を下方向へ大きくドラッグ（例: 100 px 相当）または `clamp_inspector_height(100.0)` を評価 | `inspector_height_px` は最小値 `280.0` px にクランプされ、それより縮まない | I1 |
| `inspector_height_px` へ `NaN`、`-50.0`、または `999.0` を渡す | 非有限値は `280.0` px、負値は `280.0` px、過大値は `720.0` px にクランプされる | I1 |
| `container_height_px <= 0.0`（または `NaN`）で `apply_pane_height_drag(InspectorHeight, ...)` を評価 | パニックや不自然な縮退を起こさず `clamp_inspector_height(start_value - dy)` を返す | I1 |
| `sidebar-body` 利用可能高さ `520.0` px で `inspector-height-divider` を上端へ大きくドラッグ（`dy = -500.0`） | `apply_pane_height_drag` は `520.0 - 120.0 = 400.0` px を上限として返し、`sidebar-scroll` に `120.0` px を残す | I1 |
| 小さいウィンドウで `sidebar-body` 利用可能高さが `320.0` px（または `80.0` px） | `effective_panel_height` により描画高さは `200.0` px（または `0.0` px）へ縮退し、`sidebar-scroll` が負または `0.0` px 未満へ潰れない | I1 |
| `InspectorHeight` ドラッグ中に `update_pane_height_drag` を実行し、その後に `render_gain_bar` 等へポインタが重なる | `inspector_height_px` のみが変化し、`split_ratio`、`eq_panel_height_px`、`deck_height_px`、および `dragging_fader` は変化しない | I2 |
| `inspector_height_px` 欠落の `[ui_layout]` TOML または `[ui_layout]` 自体が無い TOML を読み込み、範囲外値（`100.0` や `999.0`）で `VoxidApp` を起動 | 欠落時は `280.0` px で読み込まれ、範囲外値は起動時に `[280.0, 720.0]` へクランプされる | I3 |
| `inspector-height-divider` のドラッグを完了して `on_mouse_up` または `on_mouse_up_out` を発火 | `set_ui_layout` が呼ばれて `pending_save == true` となり、フラッシュ後に新しい `VoxidApp` を起動すると同じ高さが復元される | I3 |

## 受けいれ条件

- `A1`: 左サイドバー内の `sidebar-scroll` と `inspector-scroll` の間に `inspector-height-divider`（`cursor_row_resize`）が描画され、ドラッグでインスペクタ高さが追従し、`280.0` px 未満に縮まない。
- `A2`: 上方向へのドラッグ時に、上側の `sidebar-scroll` へ最小高さ `SIDEBAR_LIST_MIN_HEIGHT_PX`（`120.0` px）を残す範囲までインスペクタを伸ばすことができ、小ウィンドウ時にも `sidebar-scroll` が潰れない。
- `A3`: ドラッグ中にインスペクタ内フェーダーや他パネル操作と干渉せず、確定時（`on_mouse_up` / `on_mouse_up_out`）に `set_ui_layout` 経由で `VoxidConfig` へ永続化され、再起動時に復元される。
- `A4`: `[ui_layout]` または `inspector_height_px` を持たない既存の `config.toml` をエラーなく後方互換読み込みでき、既定値 `280.0` px で初期化される。

## テスト設計

単体テストおよび GPUI 結合テストを `crates/voxid-gui/tests/adr0084_sidebar_inspector_height.rs`（`#[test]` および `#[gpui::test]`）へ追加し、あわせて `crates/voxid-gui/tests/adr0060_pane_splitters.rs` と `crates/voxid-gui/tests/adr0072_debounced_save_and_flush.rs` の `UiLayoutConfig` 初期化を更新して `cargo test -p voxid -p voxid-gui` を実行する。

- `adr0084_i1_clamp_inspector_height_and_sidebar_list_protection`: `clamp_inspector_height` の下限 `280.0` px、上限 `720.0` px、および非有限値 `280.0` px のクランプと、`effective_panel_height` および `apply_pane_height_drag(InspectorHeight)` が `SIDEBAR_LIST_MIN_HEIGHT_PX`（`120.0` px）を残すことを検証する（`I1`, `A1`, `A2`）。
- `adr0084_i2_inspector_drag_isolation_from_other_splitters_and_fader`: `InspectorHeight` ドラッグの上下方向符号（上ドラッグで増加、下ドラッグで減少）と、他スプリッタ値および `dragging_fader` が影響を受けないことを検証する（`I2`, `A3`）。
- `adr0084_i3_a4_ui_layout_inspector_height_compat_and_clamp`: `[ui_layout]` 無しの旧 TOML と `inspector_height_px` のみ欠落した既存 TOML の双方で `280.0` px が補完されること、および範囲外値（`100.0`、`999.0`、`NaN`）の起動時復元クランプを検証する（`I3`, `A4`）。
- `adr0084_i1_i2_i3_a1_a2_a3_gui_divider_drag_persist_and_restore`: `#[gpui::test]`（`VisualTestContext`）で実ウィンドウ（標準サイズおよび小ウィンドウサイズ）を描画し、`debug_bounds("sidebar-scroll")`、`debug_bounds("inspector-height-divider")`、および `debug_bounds("inspector-scroll")` の `origin.y` 昇順での配置関係（上から `sidebar-scroll`、`inspector-height-divider`、`inspector-scroll`）と初期高さ `280.0` px を確かめる。続けて、`inspector-height-divider` を上方向へドラッグして `inspector-scroll` が伸びかつ `sidebar-scroll` が `120.0` px 以上残ること、下方向へ大きくドラッグしても `280.0` px 未満へ縮まないこと、確定後に `set_ui_layout` で `pending_save == true` となり `flush_pending_save` 後に別 `VoxidApp` インスタンスを起動すると変更後の高さが復元されることを検証する（`I1`, `I2`, `I3`, `A1`, `A2`, `A3`）。

## トレードオフ

インスペクタの最小高さを現行の `280.0` px に固定する設計は、既存レイアウトでのインスペクタ視認性を維持し誤ドラッグで操作欄が潰れるのを防ぐ。
一方で、高さの非常に小さいウィンドウでは `280.0` px のまま固定すると上側の `sidebar-scroll` が消失するため、`effective_panel_height` により描画時だけ `SIDEBAR_LIST_MIN_HEIGHT_PX`（`120.0` px）の確保を優先して縮退させ、設定値自体は `280.0` px 以上を維持する折衷を採った。

また、`UiLayoutConfig` への永続化を [ADR 0072](0072-immediate-config-save-on-edit.md) の `set_ui_layout` に委ねる設計は、ドラッグ中の高頻度なディスク書き込みを避けられる反面、アプリ全体の保存デバウンス（5 秒）または終了時フラッシュに依存する。
この点は [ADR 0072](0072-immediate-config-save-on-edit.md) のウィンドウクローズおよび終了時フラッシュ機構で保護されるため、新たな即時保存経路は設けない。

## 参考文献

- なし（[ADR 0060: メインペイン・EQ パネル・下部 BGM/SE デッキの高さドラッグ調整スプリッタ](0060-draggable-main-pane-height-splitters.md)、[ADR 0072: 全編集操作の 5 秒デバウンス保存統合と終了時確実フラッシュ](0072-immediate-config-save-on-edit.md)、ならびに `main` ブランチの [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)、および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の実装に基づく）
