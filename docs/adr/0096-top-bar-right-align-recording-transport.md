# ADR 0096: トップバーの録音操作群の右寄せ配置への復帰

Status: accepted

## 文脈

現在の `voxid-gui` では、ウィンドウ最上部のトップバー上段で録音操作群（`recording-transport`）が左側のコントロール群（`left_controls`）のすぐ隣に詰まって表示されている。
[ADR 0082](0082-top-bar-buf-and-show-voice-layout.md) は `Buf:` バッファサイズ切替ボタン群を波形ツールバーへ移し、ステータス行（`top-bar-status-row`）を左詰めに統一すると同時に、上段のコントロール行（`top-bar-controls`）の配置も `.justify_between()` から `.justify_start()` へ変更した。
その結果、通常幅のウィンドウでも `REC` ボタンや `Target: ...` を含む `recording-transport` が右端から離れ、左側の `Show Voice` ボタンの直後に寄ってしまった。

録音操作群はアプリ全体の状態を切り替える左側コントロール群とは役割が異なり、右端へ離して配置する方が視認性と誤操作防止の観点で自然である。
一方で、下段の `top-bar-status-row`（`ACTIVE | ...` 等）は左端基準で安定して読めるため、左詰めを維持する必要がある。
そのため本 ADR では、`top-bar-controls` の配置を `.justify_between()` に戻して `recording-transport` を右寄せに配置し、`top-bar-status-row` の左詰めおよび既存の狭幅折り返しと最小ターゲットサイズを維持する設計を定める。

## 調査した事項

`main` ブランチ（`cb688ae`）の `crates/voxid-gui/src/app.rs`、`crates/voxid-gui/src/main.rs`、`crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs`、および [ADR 0082](0082-top-bar-buf-and-show-voice-layout.md) と [仕様書](../specifications.md) を調査し、以下の事実を確かめた。

### 1. 現行トップバーの実装（`crates/voxid-gui/src/app.rs`）

`VoxidApp::render_top_bar`（4622 行目）は、外枠コンテナ `top-bar`（4928〜4940 行目）の内側に上段 `top-bar-controls` と下段 `top-bar-status-row` の 2 行を縦積みで配置している。
上段 `top-bar-controls`（4942〜4953 行目）は `.w_full().flex().flex_wrap().items_center().justify_start().gap_2()` を持ち、子要素として `left_controls` と `recording_transport` の 2 つを並べている。
下段 `top-bar-status-row`（4955〜4985 行目以降）は `.w_full().flex().flex_wrap().items_center().justify_start().gap_2()` を持ち、条件付きの `render_loading_indicator(cx)`、`audio-status-label`（稼働時は `ACCENT_GREEN` の `"ACTIVE | ..."`、停止時は `ACCENT_AMBER` の `"STOPPED | ..."`）、および条件付きの `top-bar-error-banner` を左詰めで描画している。

`left_controls`（4660〜4822 行目）は `.flex().flex_wrap().items_center().gap_2()` を持ち、VOX Monogram アイコンと `"voxid"`、`snapshot-cycle`、`profile-cycle`、`master-bypass`、`howling-guard-mode`（条件付きで警告バッジと `howling-guard-reset`）、`settings-toggle`、`toggle-right-pane`、および `RuntimeTarget::BrowserDemo` 時の表示とトグル群をこの順で含む。
`recording_transport`（4830〜4926 行目）は `.id("recording-transport").debug_selector(|| "recording-transport".to_string()).flex_shrink_0()` を持ち、`recording-toggle`、`recording-target-link`、条件付きの `recording_status_notice`、および非録音時かつ `recording_output_path` があるときの `rec-edit-latest`（`"Edit Latest"`）を含む。

### 2. レイアウト計画型と既存テスト

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（799〜827 行目）は `TopBarLayoutPlan` と `plan_top_bar_layout` を定義しており、`controls_justify_start: true` および `status_row_justify_start: true` を返している。
同ファイルの単体テスト `adr0082_i3_a3_waveform_toolbar_with_buffer_and_top_bar_layout`（13754〜13814 行目）は、`assert!(top.controls_justify_start);`（13805 行目）を検証している。

結合テスト [crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs) は 3 つのテストを持つ。
`adr0082_i1_i2_a1_a2_structural_top_bar_and_waveform_buffer_separation`（68〜113 行目）は `render_top_bar` 内に `"justify_start"` と `"flex_wrap"` が含まれることを検査している。
`adr0082_i1_i2_a1_a2_top_bar_alignment_and_waveform_buffer_switch`（116〜306 行目）は、既定ウィンドウサイズ `1360.0 x 860.0` px（[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs) 37 行目、248 行目）で `toggle-right-pane` が `recording-transport` の左にあることと、`audio-status-label` が `top-bar-status-row` の左端に揃うことを検査している。
`adr0082_i3_a3_narrow_viewport_top_bar_and_waveform_toolbar_wrap`（309〜410 行目）は、狭幅 `680.0 x 720.0` px でボタンが最小ターゲットサイズを満たしつつ親コンテナからはみ出さずに折り返すことを検査している。

## 実装すること

### 1. `top-bar-controls` の `.justify_between()` への変更

`VoxidApp::render_top_bar` の `top-bar-controls` コンテナにある `.justify_start()` を `.justify_between()` へ変更する。
`left_controls` の構成要素と順序（`settings-toggle` の直後に `toggle-right-pane` を置く並び）および `recording_transport` の構成要素と `.flex_shrink_0()` は変更しない。
これにより、1 行に収まるウィンドウ幅では `left_controls` が `top-bar-controls` の左端に、`recording_transport` が右端に配置される。

下段の `top-bar-status-row` は `.justify_start()` を変更せず、`render_loading_indicator(cx)`、`audio-status-label`、および `top-bar-error-banner` の左詰め配置を維持する。
狭幅で `left_controls` と `recording_transport` の合計幅が `top-bar-controls` の幅を超える場合も、`.flex_wrap()` により `recording_transport` は次の行へ折り返され、親コンテナの境界からはみ出さない。

### 2. `TopBarLayoutPlan` と既存テストの更新

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `TopBarLayoutPlan` にある `controls_justify_start: bool` フィールドを `controls_justify_between: bool` へ置き換え、`plan_top_bar_layout` で `true` を返すよう変更する。
あわせて、`adr0082_i3_a3_waveform_toolbar_with_buffer_and_top_bar_layout` の `controls_justify_start` 検証を `controls_justify_between` の検証へ更新する。

[crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs) は、本 ADR による部分置換と整合するよう更新する。
具体的には、`render_top_bar` の `top-bar-controls` が `justify_between` を用いることと、通常幅 `1360.0 x 860.0` px で `recording-transport` が `top-bar-controls` の右端付近（`left_controls` から離れて右寄せ）に配置され、かつ `top-bar-status-row` の `audio-status-label` が引き続き左詰めであることを検証するテストを整備する。

### 3. ドキュメントと ADR ステータスの更新

本 ADR の実装時に、[仕様書](../specifications.md) の「GUI」節にある上部バーの記述を更新し、`top-bar-controls` が `.justify_between()` で左側に `left_controls`、右側に `recording_transport` を配置することと本 ADR へのリンクを明記する。
また、[ADR 0082](0082-top-bar-buf-and-show-voice-layout.md) のステータスを `superseded [{"part":"実装すること / 2. トップバーのステータス表示の左詰め配置と toggle-right-pane の左側移動 (top-bar-controls の justify_start), 型とデータ構造 (TopBarLayoutPlan.controls_justify_start)","by":["docs/adr/0096-top-bar-right-align-recording-transport.md"],"kind":"replace"}]` へ更新する。

## 実装しないこと

- `top-bar-status-row`（`audio-status-label` や `top-bar-error-banner`）の配置変更や表示文言の変更。
- `waveform-toolbar` 内にある `Buf:` バッファサイズ切替ボタン群の位置や動作の変更。
- `left_controls` 内のボタン順序（`toggle-right-pane` の位置を含む）および `recording_transport` 内部の要素構成の変更。
- `WCAG_TARGET_MIN_PX`（`24.0` px）および `PRIMARY_ACTION_MIN_HEIGHT_PX`（`28.0` px）の基準値の変更。

## 型とデータ構造

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `TopBarLayoutPlan` と `plan_top_bar_layout` を次の定義へ変更する。

```rust
/// Pure layout plan for the top bar (ADR 0082, ADR 0096).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopBarLayoutPlan {
    pub wraps: bool,
    pub controls_justify_between: bool,
    pub status_row_justify_start: bool,
    pub toggle_right_pane_in_left_controls: bool,
    pub buffer_presets_in_top_bar: bool,
    pub button_min_width_px: f32,
    pub button_min_height_px: f32,
    pub buttons_flex_shrink_zero: bool,
    pub clipped_button_count: usize,
}

/// Computes the top bar layout plan for a given window width (ADR 0082, ADR 0096).
#[must_use]
pub fn plan_top_bar_layout(_available_width_px: f32) -> TopBarLayoutPlan {
    let spec = button_target_spec(InteractiveButtonKind::PillButton);
    TopBarLayoutPlan {
        wraps: true,
        controls_justify_between: true,
        status_row_justify_start: true,
        toggle_right_pane_in_left_controls: true,
        buffer_presets_in_top_bar: false,
        button_min_width_px: spec.min_width_px,
        button_min_height_px: spec.min_height_px,
        buttons_flex_shrink_zero: true,
        clipped_button_count: 0,
    }
}
```

## 不変条件

- `I1`: `render_top_bar` の `top-bar-controls` は `justify_between()` を持ち、1 行に収まる幅（`1360.0 x 860.0` px など）で描画したとき、`left_controls` の末尾要素（通常時は `toggle-right-pane`）と `recording-transport` の間に空白が保たれ、`recording-transport` の右端が `top-bar-controls` の右端に揃う（`(controls_bounds.right() - transport_bounds.right()).abs() < 1.0`）。
- `I2`: `render_top_bar` の `top-bar-status-row` は `justify_start()` を維持し、ローディング表示とエラーバナーが非表示のとき `audio-status-label` の左端が `top-bar-status-row` の左端に揃う（`(audio_status_bounds.left() - status_row_bounds.left()).abs() < 1.0`）。
- `I3`: 狭幅ウィンドウ（`680.0 x 720.0` px）および非有限幅を含む任意の幅で、`top-bar-controls` は `flex_wrap()` により `recording-transport` を含む各ボタンが最小幅 `WCAG_TARGET_MIN_PX`（`24.0` px）以上および最小高さ `PRIMARY_ACTION_MIN_HEIGHT_PX`（`28.0` px）以上を保ったまま `top-bar` からはみ出さず、`plan_top_bar_layout(width)` は `controls_justify_between == true`、`status_row_justify_start == true`、かつ `clipped_button_count == 0` を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| デスクトップ通常幅（`1360.0 x 860.0` px）、通常モード | `toggle-right-pane` の右端より右に `recording-transport` があり、`recording-transport` の右端が `top-bar-controls` の右端に揃う | `I1` |
| デスクトップ通常幅（`1360.0 x 860.0` px）、`BrowserDemo` モード | `left_controls` 内の試用モードトグル群の右に空白を空けて `recording-transport` が右端に揃う | `I1` |
| デスクトップ通常幅（`1360.0 x 860.0` px）、ローディングおよびエラーなし | `audio-status-label` が `top-bar-controls` より下の `top-bar-status-row` 左端に揃う | `I2` |
| 狭幅ウィンドウ（`680.0 x 720.0` px） | `settings-toggle`、`toggle-right-pane`、`recording-toggle` が `24.0 x 28.0` px 以上を保ち、`top-bar` からはみ出さずに複数行へ折り返す | `I3` |
| `plan_top_bar_layout` に `360.0`、`680.0`、`1360.0`、`f32::NAN` を入力 | すべての入力で `controls_justify_between == true`、`status_row_justify_start == true`、`clipped_button_count == 0` を満たす | `I3` |

## 受けいれ条件

- `A1`: `top-bar-controls` が `.justify_between()` を用いて `recording-transport` を右寄せに配置し、`1360.0 x 860.0` px で `recording-transport` の右端が `top-bar-controls` の右端に揃うことを構造検査と `#[gpui::test]` で確認できる。
- `A2`: `top-bar-status-row` の左詰め配置（`audio-status-label` の左端一致）と狭幅（`680.0 x 720.0` px）での折り返しおよび最小ターゲットサイズが維持されることを `#[gpui::test]` と単体テストで確認できる。
- `A3`: `cargo test -p voxid-gui` がパスし、実機 GUI ウィンドウの通常幅（`1360` px 付近）および狭幅（`680` px 付近）で `REC` ボタンと `Target:` 表示の右寄せ配置および折り返しに視認崩れがない。

## テスト設計

### 1. 単体テスト（`crates/voxid-gui/src/app.rs`）

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `adr0082_i3_a3_waveform_toolbar_with_buffer_and_top_bar_layout` を更新（または `adr0096_i3_a2_top_bar_layout_plan` として検証を追加）し、`plan_top_bar_layout` に対して `360.0`、`680.0`、`1360.0`、`f32::NAN` を入力したとき `controls_justify_between == true`、`status_row_justify_start == true`、`clipped_button_count == 0` を満たすことを検証する。

### 2. GUI 結合テスト（`crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs` および ADR 0096 テスト）

[crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs) の構造検査と配置テストを本 ADR に合わせて更新する。
あわせて、変えた不変条件を確かめるテストには `adr0096_i1_a1_` 等の接頭辞を付け、`render_top_bar` の `top-bar-controls` が `justify_between` を含むこと、`1360.0 x 860.0` px で `recording-transport` の右端が `top-bar-controls` の右端と一致すること（誤差 `1.0` px 未満）、`audio-status-label` が引き続き `top-bar-status-row` の左端に揃うこと、および `680.0 x 720.0` px で折り返しと最小ターゲットサイズを満たすことを検証する。

### 3. 手動確認（`A3`）

`cargo test -p voxid-gui` の通過後、実機 GUI ウィンドウを既定幅（`1360` px）と狭幅（`680` px 付近）で開き、上段右端の `REC` ボタンと `Target:` 表示、上段左側の `Show Voice` ボタン、および下段左端の `ACTIVE | ...` 表示の位置関係を目視で確認する。

## トレードオフ

`top-bar-controls` に `.justify_between()` を適用すると、ウィンドウ幅を広げたときに `Show Voice` ボタンと `recording-transport` の間の空白が広がり、マウスの移動距離が増える。
しかし、録音開始や停止の誤操作を避けるうえでも全体操作群と録音操作群を視覚的に分離する方が分かりやすく、従来のトップバー配置とも一致するため、右寄せ復帰の利点が上回る。

## 参考文献

- [ADR 0048: 右サイドバーの Conversion Pipeline 削除と Voice Profiles / Voice Conversion への整理](0048-remove-sidebar-conversion-pipeline.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0075: デザイン原則: アイコンを文字や Unicode 記号で代替せず SVG ベクターアイコンで描画する](0075-design-principle-svg-icons-no-text-fallback.md)
- [ADR 0082: トップバーの Buf 切替の波形ツールバー移動と左寄せ配置への整理](0082-top-bar-buf-and-show-voice-layout.md)
