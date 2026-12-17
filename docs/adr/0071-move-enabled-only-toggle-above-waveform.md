# ADR 0071: Enabled Only トグルの波形ペイン上部への移動と波形スコープ統合

Status: proposed

## 文脈

voxid の GUI では、有効なチャンネルだけを表示対象に絞り込む操作が左サイドバーと中央ペインの両方に分散している。
[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) に基づく現在の実装では、左サイドバーの `Devices` タブヘッダに `Enabled Only` ボタンが置かれ、中央ペイン上部のツールバーに波形スコープ切替の `Enabled` ボタンが置かれている。

この配置は利用者の操作意図と一致せず、重複した 2 系統の絞り込み状態を生んでいる。
左サイドバーの `Enabled Only` はサイドバー内のデバイス一覧だけを隠すため、無効化したチャンネルをサイドバーから再び有効化しにくくなる一方で、2D 波形ビューの既定スコープ（`WaveformScope::All`）には影響しない。
さらに、中央ペインのツールバーは単一の固定高さ行にモード切替、波形スコープ、時間軸、およびフリーズを詰め込んでいるため、`Split` モードでは波形領域の直上に配置されず、狭い幅でも折り返さない。

そのため本 ADR では、`Enabled Only` トグルを左サイドバーから削除して波形表示領域の直上にある波形ツールバーへ移し、波形スコープ切替（`WaveformScope::EnabledOnly` と `WaveformScope::All`）へ統合するとともに、狭幅での折り返しと [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の最小ターゲットサイズを保証する構成を定める。

## 調査した事項

`.worktrees/adr-proposals`（`2e37d03`）の [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) および [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L3493-L3524) の `render_sidebar` は、`SidebarTab::Devices` のヘッダ行に `"Filter: (all)"`（または `"Filter: {query}"`）の表示と `pill_button("filter-enabled", "Enabled Only", enabled_only)` を配置し、クリック時に `this.state.sidebar_filter.enabled_only` を反転している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L3103-L3157) の `render_sidebar` は `self.state.filtered_channels()` と `self.state.sidebar_empty_state()` を参照し、`SidebarEmptyState::NoFilterMatches` 時に `"Clear Filter"` ボタン（`sidebar-clear-filter`）で `this.state.clear_sidebar_filter()` を呼ぶ。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L667-L687) の `filtered_channels` は `self.sidebar_filter.enabled_only` と `self.sidebar_filter.query` に基づいてサイドバー表示用のチャンネル一覧だけを絞り込み、`visible_waveform_channels` には影響しない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6283-L6401) の `render_center_pane` は、高さ固定（`.h(px(40.0))`）かつ `.flex_wrap()` を持たない単一の `toolbar` を中央ペイン最上部に配置している。
- 上記 `toolbar` の左群（[app.rs](../../crates/voxid-gui/src/app.rs#L6292-L6360)）にはモード切替（`mode-wf`、`mode-ne`、`mode-split`、`toggle-eq-panel`）と波形スコープ切替（`scope-enabled` `"Enabled"`、`scope-all` `"All"`、`scope-selected` `"Selected"`）が並び、右群（[app.rs](../../crates/voxid-gui/src/app.rs#L6361-L6401)）には時間軸（`tb-500ms`、`tb-2s`、`tb-10s`）と `freeze-toggle` が並ぶ。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6403-L6444) の `render_center_pane` の `body` は、`CenterPaneMode::Waveform2D` で `waveform-scroll`、`CenterPaneMode::NodeEditor` で `render_node_editor`、`CenterPaneMode::Split` で上段 `render_node_editor` と下段 `waveform-scroll-split` を描画する。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L206-L211) および [L716-L732](../../crates/voxid/src/ui_state/mod.rs#L716-L732) では、`WaveformScope` が `EnabledOnly`、`All`、`SelectedOnly` の 3 値を取り、`visible_waveform_channels` が `WaveformScope::EnabledOnly` 時に `c.enabled == true` のチャンネルのみを返す。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L779-L791) および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6249-L6264) では、`WaveformScope::EnabledOnly` で有効チャンネルが 0 件のとき `WaveformEmptyState::NoEnabledChannels` となり、`"Show All Channels"` ボタン（`wf-scope-show-all`）で `waveform_scope = WaveformScope::All` へ戻せる。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L106-L153) および [L8568-L8590](../../crates/voxid-gui/src/app.rs#L8568-L8590) の `pill_button` は [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) に従い、`min_w(px(WCAG_TARGET_MIN_PX))`（`24.0` px）と `min_h(px(PRIMARY_ACTION_MIN_HEIGHT_PX))`（`28.0` px）を適用している。
- 同じワークツリー内の `accepted-pending` である [ADR 0060](0060-draggable-main-pane-height-splitters.md) は、`CenterPaneMode::Split` における上段ノードエディタと下段波形領域の境界に `split-divider` を追加する構成をとる。

## 実装すること

### 1. 左サイドバーからの `Enabled Only` トグル削除と `SidebarFilter` の整理

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L3493-L3524) の `render_sidebar` から `pill_button("filter-enabled", "Enabled Only", enabled_only)` を削除し、サイドバーから `Enabled Only` を切り替える UI を廃止する。
これにより、無効化した入出力デバイスもサイドバー一覧に常に残り、サイドバー上の有効トグル（`ON`）からいつでも再有効化できる。

一方で、`VoxidShellState::sidebar_filter`（`SidebarFilter`）、`filtered_channels`、`sidebar_empty_state`、および `clear_sidebar_filter` の API と不変条件（[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の `I2` と [ADR 0016](0016-ui-empty-state-design-principle.md) の `I2`）は `crates/voxid` 側で維持する。
`render_sidebar` ヘッダでは、`!self.state.sidebar_filter.query.is_empty() || self.state.sidebar_filter.enabled_only` のときだけ `"Filter: {query}"` 等の現在フィルタ表示を残し、通常状態（`query` が空かつ `enabled_only == false`）では余分なフィルタ行を描画しない。

### 2. 中央ペインのツールバー分離と波形ツールバーの配置

`render_center_pane` の単一ツールバーを、中央ペイン全体を切り替えるモードツールバー（`center-toolbar`）と、波形表示の直上に置く波形ツールバー（`waveform-toolbar`）の 2 つへ分離する。
`center-toolbar` には表示モード切替（`mode-wf` `"Waveform"`、`mode-ne` `"Node Editor"`、`mode-split` `"Split"`）および `EQ` パネル切替（`toggle-eq-panel` `"EQ"`）を置く。

`waveform-toolbar` は、`CenterPaneMode::Waveform2D` では `waveform-scroll` の直上に、`CenterPaneMode::Split` では `waveform-scroll-split` の直上（[ADR 0060](0060-draggable-main-pane-height-splitters.md) の `split-divider` より下側、下段波形コンテナの先頭）に配置する。
`CenterPaneMode::NodeEditor` では波形領域を表示しないため、`waveform-toolbar` を描画しない。

### 3. `Enabled Only` トグルの波形スコープ統合

波形ツールバー（`waveform-toolbar`）の左側グループに `pill_button("waveform-enabled-only", "Enabled Only", scope == WaveformScope::EnabledOnly)` を配置し、従来の重複ボタン `scope-enabled`（`"Enabled"`）を置き換える。
同じ左側グループには、残りの波形スコープボタン `scope-all`（`"All"`、`scope == WaveformScope::All`）および `scope-selected`（`"Selected"`、`scope == WaveformScope::SelectedOnly`）を並べる。
右側グループには、時間軸ボタン（`tb-500ms` `"500 ms"`、`tb-2s` `"2 s"`、`tb-10s` `"10 s"`）およびフリーズボタン（`freeze-toggle` `"Freeze"` または `"FROZEN"`）を並べる。

`waveform-enabled-only` のクリックでは `VoxidShellState::toggle_waveform_enabled_only` を呼び出し、`waveform_scope` を次のように遷移させる。

- `WaveformScope::All` または `WaveformScope::SelectedOnly` のときにクリックすると、`WaveformScope::EnabledOnly` へ切り替え、`Enabled Only` ボタンを active 表示にする。
- `WaveformScope::EnabledOnly` のときにクリックすると、`WaveformScope::All` へ戻し、`Enabled Only` ボタンを非 active、`All` ボタンを active 表示にする。
- `WaveformEmptyState::NoEnabledChannels` の `"Show All Channels"` ボタン（`wf-scope-show-all`）をクリックした場合も `WaveformScope::All` へ戻り、`Enabled Only` の active 状態が自動的に解除される。

この統合により、`Enabled Only` が `visible_waveform_channels`（[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の `I7`）および `waveform_empty_state`（[ADR 0016](0016-ui-empty-state-design-principle.md) の `I3`）と完全に一致し、サイドバーと波形ビューのあいだで「有効のみ」の意味が重複しない。

### 4. 狭幅折り返し（`flex_wrap()`）と WCAG 2.2 ターゲットサイズ遵守

`center-toolbar` と `waveform-toolbar` の両方で、固定高さ `.h(px(40.0))` の代わりに `.w_full().min_h(px(40.0)).px_3().py_1().flex().flex_wrap().items_center().justify_between().gap_2()` を用いる。
各サブグループ（スコープ群、時間軸、およびフリーズ群）も `.flex().flex_wrap().items_center().gap_1()` とし、配置するすべての `pill_button` に `.flex_shrink_0()` を付与する。

すべてのボタンは `pill_button`（`button_target_spec(InteractiveButtonKind::PillButton)`）を介して構築するため、最小幅 `24.0` px 以上（`WCAG_TARGET_MIN_PX`）および最小高さ `28.0` px 以上（`PRIMARY_ACTION_MIN_HEIGHT_PX`、かつ `>= WCAG_TARGET_MIN_PX`）が常に保たれ、狭幅時にもボタンが潰れず次行へ折り返す。
また、GPUI 結合テストで座標取得できるよう、`waveform-toolbar`、`waveform-enabled-only`、`scope-all`、`scope-selected`、`waveform-scroll`、および `waveform-scroll-split` に `.debug_selector` を付与する。

## 実装しないこと

- 左サイドバー向けのテキスト検索入力ボックスの新規追加（`sidebar_filter.query` の UI 入力導線は別課題とする）。
- `WaveformScope::SelectedOnly` と `EnabledOnly` の同時適用を表す新しい組み合わせバリアントの追加（3 値 `WaveformScope` と既存不変条件を維持する）。
- `WaveformScope` の設定ファイル（`VoxidConfig`）への永続化。
- `filter-enabled` を前提とした `VoxidShellState::sidebar_filter` フィールドや `filtered_channels` 関数の削除。

## 型とデータ構造

### `crates/voxid/src/ui_state/mod.rs`

`VoxidShellState` に、波形上部の `Enabled Only` トグル専用の純粋状態遷移メソッドを追加する。

```rust
impl VoxidShellState {
    /// Returns true when the waveform view is filtered to enabled channels only (ADR 0071).
    #[must_use]
    pub const fn is_waveform_enabled_only(&self) -> bool {
        matches!(self.waveform_scope, WaveformScope::EnabledOnly)
    }

    /// Toggles `waveform_scope` between `WaveformScope::EnabledOnly` and `WaveformScope::All` (ADR 0071).
    pub fn toggle_waveform_enabled_only(&mut self) {
        self.waveform_scope = match self.waveform_scope {
            WaveformScope::EnabledOnly => WaveformScope::All,
            WaveformScope::All | WaveformScope::SelectedOnly => WaveformScope::EnabledOnly,
        };
    }
}
```

### `crates/voxid-gui/src/app.rs`

[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の `SeHeaderLayoutPlan` と同様に、波形ツールバーの折り返しと最小ターゲットサイズを純粋関数で検証できるよう、レイアウト計画型と判定関数を追加する。

```rust
pub const WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX: f32 = 540.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveformToolbarLayoutPlan {
    pub wraps: bool,
    pub wraps_onto_multiple_rows: bool,
    pub button_min_width_px: f32,
    pub button_min_height_px: f32,
    pub buttons_flex_shrink_zero: bool,
    pub clipped_button_count: usize,
}

#[must_use]
pub fn plan_waveform_toolbar_layout(available_width_px: f32) -> WaveformToolbarLayoutPlan {
    let spec = button_target_spec(InteractiveButtonKind::PillButton);
    let wraps_onto_multiple_rows =
        !available_width_px.is_finite() || available_width_px < WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX;
    WaveformToolbarLayoutPlan {
        wraps: true,
        wraps_onto_multiple_rows,
        button_min_width_px: spec.min_width_px,
        button_min_height_px: spec.min_height_px,
        buttons_flex_shrink_zero: true,
        clipped_button_count: 0,
    }
}
```

## 不変条件

- `I1`: `render_sidebar` は `filter-enabled` ボタンを描画せず、サイドバーのデバイス一覧は `waveform-enabled-only` トグルの操作によって無効チャンネルを非表示にしない。
- `I2`: `CenterPaneMode::Waveform2D` および `CenterPaneMode::Split` の描画では、`waveform-toolbar` が波形スクロール領域（`waveform-scroll` または `waveform-scroll-split`）より上方に配置され、その内部に `waveform-enabled-only`（`"Enabled Only"`）、`scope-all`（`"All"`）、`scope-selected`（`"Selected"`）、時間軸、および `freeze-toggle` が含まれ、重複する `scope-enabled` ボタンは描画されない。
- `I3`: `waveform-enabled-only` をクリックすると `toggle_waveform_enabled_only()` により `WaveformScope::EnabledOnly` と `WaveformScope::All` が交互に切り替わり、`waveform_scope == WaveformScope::EnabledOnly` のあいだは `visible_waveform_channels()` が `enabled == true` のチャンネルだけを返し、有効チャンネルが 0 件のときは `waveform_empty_state()` が `WaveformEmptyState::NoEnabledChannels` を返す。
- `I4`: `center-toolbar` と `waveform-toolbar` は `flex_wrap()` により折り返し可能であり、すべてのツールバーボタンは `flex_shrink_0()` と `min_width_px >= WCAG_TARGET_MIN_PX`（`24.0` px）および `min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX`（`28.0` px）を満たし、任意の正のペイン幅に対して `plan_waveform_toolbar_layout` の `clipped_button_count` が `0` である（かつ `available_width_px < WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX` のとき `wraps_onto_multiple_rows == true` となる）。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 登録チャンネル 0 件で `Waveform2D` を描画 | 波形ツールバーに `waveform-enabled-only` が表示され、波形の空状態が `NoDevicesConfigured` となる | I2 |
| 有効 1 件と無効 1 件、初期状態（`WaveformScope::All`） | サイドバーには 2 件とも表示され、波形には 2 件とも表示され、`is_waveform_enabled_only() == false` となる | I1, I3 |
| `waveform-enabled-only` を 1 回クリック | `waveform_scope == WaveformScope::EnabledOnly` となり、波形は有効 1 件だけを表示し、サイドバーは 2 件のまま維持する | I1, I3 |
| `WaveformScope::EnabledOnly` の状態で再度クリック | `waveform_scope == WaveformScope::All` へ戻り、波形に 2 件が表示される | I3 |
| `WaveformScope::SelectedOnly` の状態でクリック | `waveform_scope == WaveformScope::EnabledOnly` へ切り替わり、`scope-selected` が非 active になる | I3 |
| 有効 0 件と無効 1 件で `waveform-enabled-only` を有効化 | `waveform_empty_state()` が `NoEnabledChannels` となり、`"Show All Channels"` 押下で `WaveformScope::All` へ戻る | I3 |
| `CenterPaneMode::Split` に切り替え | `waveform-toolbar` が波形領域（`waveform-scroll-split`）より上に配置され、`scope-enabled` と `filter-enabled` は存在しない | I1, I2 |
| `CenterPaneMode::NodeEditor` に切り替え | `waveform-toolbar` は描画されず、`center-toolbar` のみが表示される | I2 |
| ペイン幅 `360.0` px、`539.0` px、`540.0` px、および `1280.0` px でレイアウト計算 | `360.0` px と `539.0` px では複数行へ折り返し、`540.0` px と `1280.0` px では 1 行に収まり、すべて `button_min_width_px >= 24.0`、`button_min_height_px >= 28.0`、`clipped_button_count == 0` となる | I4 |

## 受けいれ条件

- `A1`: `render_sidebar` から `filter-enabled`（`Enabled Only`）ボタンが削除され、サイドバー上の無効チャンネル一覧に影響しない。
- `A2`: `waveform-toolbar` が `Waveform2D` と `Split` の波形スクロール領域直上に配置され、`waveform-enabled-only`（`"Enabled Only"`）で有効チャンネルのみの波形表示と全チャンネル表示を直感的に切り替えられる。
- `A3`: 重複していた `scope-enabled`（`"Enabled"`）が整理され、`WaveformScope` の `All` / `Selected` / `Enabled Only` が矛盾なく連動する。
- `A4`: `waveform-toolbar` および `center-toolbar` が `flex_wrap()` と [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の最小ターゲットサイズ（`WCAG_TARGET_MIN_PX = 24.0` px 以上、`pill_button` 最小高さ `28.0` px）を満たすことが単体テストと結合テストで確認できる。

## テスト設計

### 1. 単体テスト（`crates/voxid/src/ui_state/mod.rs` および `crates/voxid-gui/src/app.rs`）

`crates/voxid/src/ui_state/mod.rs` の `#[cfg(test)]` に状態遷移テストを追加し、`crates/voxid-gui/src/app.rs` の `#[cfg(test)]` にレイアウト計画テストを追加する。

- `adr0071_i3_toggle_waveform_enabled_only_transitions`: `WaveformScope::All`、`EnabledOnly`、`SelectedOnly` の各状態から `toggle_waveform_enabled_only()` を呼んだ際の遷移と、`visible_waveform_channels()`、`waveform_empty_state()`、および `filtered_channels()` の結果を検証する。
- `adr0071_i4_waveform_toolbar_layout_wraps_without_clipping`: `plan_waveform_toolbar_layout` に対し狭幅（`360.0` px、`539.0` px）、境界幅（`540.0` px）、通常幅（`1280.0` px）、および非有限値（`f32::NAN`）を与え、`wraps == true`、`wraps_onto_multiple_rows` の切り替わり、`button_min_width_px >= WCAG_TARGET_MIN_PX`、`button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX`、`buttons_flex_shrink_zero == true`、および `clipped_button_count == 0` を検証する。

### 2. GUI 結合テスト（`crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs`）

[adr0048_remove_pipeline.rs](../../crates/voxid-gui/tests/adr0048_remove_pipeline.rs) および [adr0056_wcag_se_layout.rs](../../crates/voxid-gui/tests/adr0056_wcag_se_layout.rs) と同じ形式で、構造検査と `#[gpui::test]`（`VisualTestContext`）による結合テストを追加する。

- `adr0071_i1_i2_structural_toolbar_and_sidebar_separation`: `app.rs` の `render_sidebar` に `filter-enabled` が存在しないこと、および `render_center_pane`（または波形ツールバー描画関数）に `scope-enabled` が存在せず `waveform-enabled-only`、`flex_wrap`、および `flex_shrink_0` が含まれることを検証する。
- `adr0071_i1_i2_i3_a1_a2_a3_waveform_enabled_only_placement_and_toggle`: 有効チャンネル 1 件と無効チャンネル 1 件を登録した `VoxidApp` を `VisualTestContext` で描画し、`Waveform2D` と `Split` の両方で `waveform-toolbar` および `waveform-enabled-only` の描画矩形（`debug_bounds`）が波形スクロール領域の上端（`toolbar_bounds.bottom() <= scroll_bounds.top()`）に位置すること、`NodeEditor` モードでは非表示になること、`waveform-enabled-only` のクリックで `visible_waveform_channels()` が 1 件→2 件へ切り替わり `sidebar_filter.enabled_only` は `false` のまま保たれること、さらに `scope-selected` 選択中のクリックで `EnabledOnly` へ遷移することを検証する。
- `adr0071_i4_a4_narrow_viewport_wrapping_and_target_size`: ウィンドウ幅を狭く設定した `VisualTestContext` 上で `waveform-enabled-only`、`scope-all`、`scope-selected`、`tb-500ms`、`freeze-toggle` の `debug_bounds` を取得し、各ボタンの幅と高さが `WCAG_TARGET_MIN_PX`（`24.0` px）以上（高さは `28.0` px 以上）であり、かつ `waveform-toolbar` の境界をはみ出さず複数行へ折り返していることを検証する。

### 3. 手動確認

実機 GUI ウィンドウを起動してウィンドウ幅を最小付近まで狭めた状態で `Waveform` モードおよび `Split` モードを切り替え、波形領域の直上に `Enabled Only` ボタンが折り返し崩れなく表示され、トグル操作で無効チャンネルの波形表示が即座に出入りする一方、左サイドバーの一覧から無効チャンネルが消えないことを目視で確認する（`A1`, `A2`, `A3`, `A4`）。

## トレードオフ

`Enabled Only` を左サイドバーから削除して `WaveformScope::EnabledOnly` へ統合することで、左サイドバーだけを有効チャンネルに絞り込む独立フィルタ UI はなくなる。
しかし、サイドバーにはデバイスの有効/無効を切り替える役割が残るため無効チャンネルが見えている方が操作しやすく、波形側の重複ボタン（`Enabled` と `Enabled Only`）を解消して認知負荷と画面占有を減らせる利点が上回る。

また、波形ツールバーを `center-toolbar` から分離したことで、`Waveform2D` モードではツールバーが上下 2 段になり波形表示の高さが約 `40` px 減少する。
一方で、`Split` モードでは波形操作群が波形領域のすぐ上に配置されて視線移動が減り、`NodeEditor` モードでは不要な波形ボタンが消えて狭幅時の折り返し負荷も下がる。

## 参考文献

- [ADR 0004: GPUI シェル・左サイドバーフィルタ・縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
- [ADR 0011: ノードグラフ UI と音声ルーティング](0011-node-editor-audio-graph.md)
- [ADR 0016: UI Empty State 設計原則](0016-ui-empty-state-design-principle.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0060: メインペイン・EQ パネル・下部 BGM/SE デッキの高さドラッグ調整スプリッタ](0060-draggable-main-pane-height-splitters.md)
- W3C WCAG 2.2 Understanding Success Criterion 2.5.8: Target Size (Minimum)
