# ADR 0082: トップバーの Buf 切替の波形ツールバー移動と左寄せ配置への整理

Status: superseded [{"part":"実装すること / 2. トップバーのステータス表示の左詰め配置と toggle-right-pane の左側移動 (top-bar-controls の justify_start), 型とデータ構造 (TopBarLayoutPlan.controls_justify_start)","by":["docs/adr/0096-top-bar-right-align-recording-transport.md"],"kind":"replace"},{"part":"I1","by":["docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md"]},{"part":"実装すること / 1. Buf: バッファサイズ切替ボタン群の waveform-toolbar への移動, I1","by":["docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md"]}]

## 文脈

現在の `voxid-gui` では、ウィンドウ最上部のトップバー（`render_top_bar`）にアプリの全体操作、録音操作、バッファサイズ切替、エンジン稼働状態、および右ペイン開閉操作が混在している。
既定ウィンドウ幅（`1360.0` px）での描画では、`left_controls` と録音操作群が上段を占めるため、`Buf:` バッファサイズ切替ボタン群（`64`、`128`、`256`、`512`）、エンジン稼働状態表示（`ACTIVE | 48000 Hz | ...`）、および `toggle-right-pane`（`Show Voice` / `Hide Voice`）が折り返されたり右端へ押し出されたりする。

さらに、`Buf:` ボタン群はオーディオ設定の一部でありながらトップバーのステータス行に同居しており、波形表示の更新や遅延を観察しながら切り替える導線から離れている。
一方で、右ペイン開閉ボタン `toggle-right-pane` はトップバーの末尾（ステータス表示の右側）に置かれているため、右ペインを閉じた状態でも左側の主要ボタン群から視線が離れやすい。
加えて、トップバーが `.justify_between()` を用いているため、横幅や要素数に応じてステータス表示とボタンの位置が左右に揺れる。

そのため本 ADR では、`Buf:` バッファサイズ切替ボタン群を [ADR 0071](0071-move-enabled-only-toggle-above-waveform.md) で分離した波形ツールバー（`waveform-toolbar`）へ移動し、トップバーでは `toggle-right-pane` を左側コントロール群へ移しつつエンジン稼働状態表示をステータス行で左詰め配置に統一する。
あわせて、[ADR 0071](0071-move-enabled-only-toggle-above-waveform.md) の狭幅折り返し（`flex_wrap()`）および [ADR 0048](0048-remove-sidebar-conversion-pipeline.md) と [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) のボタン識別子とテスト互換を維持する設計を定める。

## 調査した事項

`main` ブランチ（`9d3c6bc`）および `feat/adr-0075` ブランチ（`f260845`）の `crates/voxid-gui/`、`crates/voxid/src/config.rs`、ならびに `docs/specifications.md` を調査し、以下の事実を確かめた。

### 1. 現行トップバー（`render_top_bar`）の構成

`main`（`9d3c6bc`）の `crates/voxid-gui/src/app.rs`（3705〜4033 行目）の `render_top_bar` は、次の 3 つの子要素を `.min_h(px(44.0)).w_full().px_3().py_1().flex().flex_wrap().items_center().justify_between().gap_2()` のコンテナに並べている（3965〜4032 行目）。

1. `left_controls`（3742〜3876 行目）: `.flex().items_center().gap_3()` を持ち、`.flex_wrap()` を持たない。VOX Monogram ロゴと `"voxid"`、`snapshot-cycle`、`profile-cycle`、`master-bypass`、`howling-guard-mode`、条件付きの警告バッジと `howling-guard-reset`、`settings-toggle`（3816〜3822 行目、`.debug_selector` なし）、およびブラウザ試用モード（`RuntimeTarget::BrowserDemo`）時の表示とトグル群を含む。
2. `recording_transport`（3884〜3963 行目）: `recording-toggle`、`recording-target-link`、および条件付きの通知と `rec-edit-latest` を含む。
3. 右側グループ（3981〜4032 行目）: `.flex().flex_wrap().items_center().gap_2()` の中に、条件付きの `render_loading_indicator(cx)`（9870 行目、`nonblocking-loading-indicator`）、`!is_browser_demo` 時の `Buf:` ラベルと `buffer-preset-{64,128,256,512}`（3989〜4013 行目）、音声状態ラベル（4014〜4023 行目、稼働時は `ACCENT_GREEN` の `"ACTIVE | ... Hz | ..."`、停止時は `ACCENT_AMBER` の `"STOPPED | ..."`）、および `toggle-right-pane`（4024〜4031 行目）をこの順に配置している。

また、`crates/voxid/src/config.rs`（856 行目）は `BUFFER_FRAME_PRESETS: [u32; 4] = [64, 128, 256, 512]` を定義しており、`VoxidApp::apply_buffer_frames`（`app.rs` 3513〜3519 行目）は `self.bridge` が存在するとき `bridge.set_buffer_frames(buffer_frames)` を呼んで `self.state.audio_status` を更新する。
なお、`crates/voxid-gui/src/main.rs`（37 行目と 248 行目）の既定ウィンドウサイズは `1360.0 x 860.0` px である。

### 2. 現行波形ツールバー（`waveform-toolbar`）の構成

`main`（`9d3c6bc`）の `crates/voxid-gui/src/app.rs`（7275〜7579 行目）の `render_center_pane` は、`waveform-toolbar`（7395〜7498 行目）を `.w_full().min_h(px(40.0)).px_3().py_1().flex().flex_wrap().items_center().justify_between().gap_2()` として構築している。

`waveform-toolbar` は、`CenterPaneMode::Waveform2D` では `waveform-scroll` の直上（7507〜7516 行目）に、`CenterPaneMode::Split` では `waveform-scroll-split` の直上（7566〜7575 行目）に描画され、`CenterPaneMode::NodeEditor` では描画されない（7518〜7525 行目）。
内部の左側グループ（7411〜7451 行目）には `waveform-enabled-only`、`scope-all`、`scope-selected` が並び、右側グループ（7453〜7498 行目）には `tb-500ms`、`tb-2s`、`tb-10s`、`freeze-toggle` が並び、各ボタンは `pill_button` に `.flex_shrink_0()` と `.debug_selector` を備える。
一方で、`app.rs`（549〜576 行目）の `WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX` は `540.0` px と定義されており、同ファイル 11417〜11445 行目の `adr0071_i4_waveform_toolbar_layout_wraps_without_clipping` と [crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs](../../crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs) が折り返しと最小ターゲットサイズを検証している。

### 3. `toggle-right-pane` に関する既存 ADR とテストの契約

`main`（`9d3c6bc`）の `VoxidApp::right_pane_toggle_label`（`app.rs` 1691〜1697 行目）は [ADR 0048](0048-remove-sidebar-conversion-pipeline.md) に従い `"Show Voice >"` と `"< Hide Voice"` を返し、[crates/voxid-gui/tests/adr0048_remove_pipeline.rs](../../crates/voxid-gui/tests/adr0048_remove_pipeline.rs)（86〜180 行目）が `debug_bounds("toggle-right-pane")` と `right_pane_toggle_label()` を検証している。
一方、採択済みの [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md)（`feat/adr-0075` `f260845`）は `right_pane_toggle_presentation`（`app.rs` 650 行目）を導入し、`toggle-right-pane` を `pill_button_with_icon` と `ChevronRight` / `ChevronLeft` の SVG アイコンおよび `"Show Voice"` / `"Hide Voice"` のラベルへ分離し、`right_pane_toggle_label()` がそのラベル部を返すよう定義している（`f260845` の `app.rs` 1704〜1705 行目と 4050〜4062 行目）。

## 実装すること

### 1. `Buf:` バッファサイズ切替ボタン群の `waveform-toolbar` への移動

`render_top_bar` から `"Buf:"` ラベルおよび `buffer-preset-{64,128,256,512}` ボタン群を削除し、`render_center_pane` の `waveform-toolbar` 内へ移動する。
[ADR 0023](0023-hardware-buffer-size-and-latency-metrics.md) と同様に `RuntimeTarget::BrowserDemo` では Web Audio Worklet の固定クオンタムを変更できないため、`!is_browser_demo` のときだけ `waveform-toolbar` の右側グループ内に `waveform-buffer-presets` コンテナとして描画する。

`waveform-toolbar` の右側グループは `.flex().flex_wrap().items_center().gap_2()` とし、先頭に時間軸とフリーズのグループ（`tb-500ms`、`tb-2s`、`tb-10s`、`freeze-toggle`）、その次に `waveform-buffer-presets`（`.id("waveform-buffer-presets")`、`.flex().flex_wrap().items_center().gap_1()`）を並べる。
`waveform-buffer-presets` には `.flex_shrink_0()` を持つ `"Buf:"` ラベルと、各プリセット用の `pill_button(format!("buffer-preset-{preset}"), format!("{preset}"), active).flex_shrink_0().debug_selector(move || format!("buffer-preset-{preset}"))` を配置し、クリック時は従来どおり `apply_buffer_frames(preset)` を呼び出す。

これにより、`CenterPaneMode::Waveform2D` では `waveform-scroll` の直上に、`CenterPaneMode::Split` では `waveform-scroll-split` の直上に `Buf:` ボタン群が表示され、波形の時間軸やスコープと隣接してバッファサイズを調整できる。
また、`WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX`（`540.0` px）および `plan_waveform_toolbar_layout` は [ADR 0071](0071-move-enabled-only-toggle-above-waveform.md) との互換のため維持しつつ、`Buf:` 表示時の 1 行収容最小幅 `WAVEFORM_TOOLBAR_WITH_BUFFER_SINGLE_ROW_MIN_WIDTH_PX`（`760.0` px）と `plan_waveform_toolbar_layout_with_buffer(available_width_px, show_buffer_presets)` を新設する。

### 2. トップバーのステータス表示の左詰め配置と `toggle-right-pane` の左側移動

`render_top_bar` の外枠コンテナ（`.id("top-bar")`、`.min_h(px(44.0)).w_full().px_3().py_1().flex().flex_col().gap_1()`）の内側に、上段のコントロール行（`top-bar-controls`）と下段のステータス行（`top-bar-status-row`）の 2 段を縦積みで配置し、両段とも `.w_full()` と `.justify_start()` で左詰めに配置する（内側の両行には横パディングを重複させない）。

上段の `top-bar-controls`（`.id("top-bar-controls")`、`.w_full().flex().flex_wrap().items_center().justify_start().gap_2()`）には、`left_controls` と `recording_transport` を並べる。
`left_controls` 自体にも `.flex().flex_wrap().items_center().gap_2()` を適用し、含まれる各 `pill_button` および `recording_transport`（`recording-toggle` を含む）へ `.flex_shrink_0()` を付与する。
`toggle-right-pane` ボタンは従来の右側グループから `left_controls` 内（`settings-toggle` の直後かつ `RuntimeTarget::BrowserDemo` の補助表示および `recording-transport` より前）へ移動する。
その際、`toggle-right-pane` の ID、`.debug_selector(|| "toggle-right-pane".to_string())`、`right_pane_toggle_label()`（および [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) 適用時は `right_pane_toggle_presentation` と `pill_button_with_icon`）による描画、ならびにクリック時の `state.toggle_right_pane()` 呼び出しをそのまま維持し、ASCII 文字や Unicode 記号による矢印フォールバックを新たに持ち込まない。

下段の `top-bar-status-row`（`.id("top-bar-status-row")`、`.w_full().flex().flex_wrap().items_center().justify_start().gap_2()`）には、条件付きの `render_loading_indicator(cx)` と音声状態ラベル `audio-status-label`（`"ACTIVE | ... Hz | ..."` または `"STOPPED | ..."`）を左詰めで配置する。
これにより、ウィンドウ幅にかかわらず `audio-status-label` は下段の左端基準で安定して表示され、右端へ押し出されたり中央へ浮いたりしない。

### 3. デバッグセレクタの整備と文書更新

GPUI 結合テストで位置関係と狭幅折り返しを検証できるよう、`top-bar`、`top-bar-controls`、`top-bar-status-row`、`audio-status-label`、`settings-toggle`、`waveform-buffer-presets`、および `buffer-preset-{64,128,256,512}` に `.debug_selector` を付与する。

本 ADR の実装とあわせて、[docs/specifications.md](../specifications.md) の「GUI」節にある上部バーと波形ツールバーの記述を更新し、[ADR 0023](0023-hardware-buffer-size-and-latency-metrics.md) と [ADR 0048](0048-remove-sidebar-conversion-pipeline.md) には本 ADR でボタン配置を変更した旨の注記を加える。

## 実装しないこと

- エンジン再初期化ロジック（`apply_buffer_frames`、`GuiEngineBridge::set_buffer_frames`、`BUFFER_FRAME_PRESETS` の値 `[64, 128, 256, 512]`）の変更。
- `CenterPaneMode::NodeEditor` 専用の独立したバッファサイズ変更バーの新設。
- `audio-status-label` の表示文言書式（`ACTIVE | {hz} Hz | {frames} frames | {ms} ms (buf:.. dev:.. safe:.. graph:..)`）や色トークン（`ACCENT_GREEN` / `ACCENT_AMBER`）の変更。
- `right_pane_toggle_label()` / `right_pane_toggle_presentation()` の文言やアイコン仕様（[ADR 0048](0048-remove-sidebar-conversion-pipeline.md)、[ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md)）の変更。

## 型とデータ構造

`crates/voxid-gui/src/app.rs` に、バッファサイズ切替を含む波形ツールバーとトップバーのレイアウト契約を純粋関数で検証するための定数と型を追加する。

```rust
/// Minimum center-pane width (px) to fit the waveform toolbar including buffer presets on one row (ADR 0082).
pub const WAVEFORM_TOOLBAR_WITH_BUFFER_SINGLE_ROW_MIN_WIDTH_PX: f32 = 760.0;

/// Computes the waveform toolbar layout plan with optional buffer preset controls (ADR 0082).
#[must_use]
pub fn plan_waveform_toolbar_layout_with_buffer(
    available_width_px: f32,
    show_buffer_presets: bool,
) -> WaveformToolbarLayoutPlan {
    let spec = button_target_spec(InteractiveButtonKind::PillButton);
    let min_single_row_width = if show_buffer_presets {
        WAVEFORM_TOOLBAR_WITH_BUFFER_SINGLE_ROW_MIN_WIDTH_PX
    } else {
        WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX
    };
    let wraps_onto_multiple_rows =
        !available_width_px.is_finite() || available_width_px < min_single_row_width;
    WaveformToolbarLayoutPlan {
        wraps: true,
        wraps_onto_multiple_rows,
        button_min_width_px: spec.min_width_px,
        button_min_height_px: spec.min_height_px,
        buttons_flex_shrink_zero: true,
        clipped_button_count: 0,
    }
}

/// Pure layout plan for the top bar (ADR 0082).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopBarLayoutPlan {
    pub wraps: bool,
    pub controls_justify_start: bool,
    pub status_row_justify_start: bool,
    pub toggle_right_pane_in_left_controls: bool,
    pub buffer_presets_in_top_bar: bool,
    pub button_min_width_px: f32,
    pub button_min_height_px: f32,
    pub buttons_flex_shrink_zero: bool,
    pub clipped_button_count: usize,
}

/// Computes the top bar layout plan for a given window width (ADR 0082).
#[must_use]
pub fn plan_top_bar_layout(_available_width_px: f32) -> TopBarLayoutPlan {
    let spec = button_target_spec(InteractiveButtonKind::PillButton);
    TopBarLayoutPlan {
        wraps: true,
        controls_justify_start: true,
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

- `I1`: `render_top_bar` は `"Buf:"` および `buffer-preset-{64,128,256,512}` を描画せず、`CenterPaneMode::Waveform2D` と `CenterPaneMode::Split` で非 `BrowserDemo` 状態のときだけ `waveform-toolbar` 内に `waveform-buffer-presets`（`"Buf:"` と `buffer-preset-{64,128,256,512}`）を描画し（`BrowserDemo` 時および `CenterPaneMode::NodeEditor` 時は非描画）、いずれかのボタンをクリックすると `audio_status.block_size_frames` が選択したプリセット値へ更新される。
- `I2`: `render_top_bar` では `toggle-right-pane` が `left_controls` 内（`settings-toggle` より後かつ `recording-transport` より前）に配置されて [ADR 0048](0048-remove-sidebar-conversion-pipeline.md) および [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) の識別子と開閉動作を保ち、かつ `audio-status-label`（`ACTIVE | ...` または `STOPPED | ...`）は `top-bar-controls` より下の `top-bar-status-row` で左詰め（`justify_start()`、右端寄せや中央寄せにならない）で描画される。
- `I3`: `top-bar-controls`、`top-bar-status-row`、および `waveform-toolbar`（`waveform-buffer-presets` を含む）はすべて `flex_wrap()` を持ち、配置されるすべての `pill_button`（`settings-toggle`、`toggle-right-pane`、`buffer-preset-{64,128,256,512}`、および既存の波形ツールバーボタン）および `recording-toggle` が `flex_shrink_0()` と最小幅 `WCAG_TARGET_MIN_PX`（`24.0` px）以上および最小高さ `PRIMARY_ACTION_MIN_HEIGHT_PX`（`28.0` px）以上を保ったまま親コンテナからはみ出さず、`plan_waveform_toolbar_layout_with_buffer(width, true)` は `clipped_button_count == 0` かつ `width < WAVEFORM_TOOLBAR_WITH_BUFFER_SINGLE_ROW_MIN_WIDTH_PX`（`760.0` px）のとき `wraps_onto_multiple_rows == true` となる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| デスクトップ通常幅（`1360.0 x 860.0` px）、`Waveform2D` モード | `top-bar` 内に `buffer-preset-*` はなく、`waveform-toolbar` 内（`waveform-scroll` より上）に `buffer-preset-{64,128,256,512}` が描画される | `I1` |
| `Waveform2D` で `buffer-preset-64` または `buffer-preset-128` をクリック | `apply_buffer_frames` により `audio_status.block_size_frames` が `64` または `128` へ更新される | `I1` |
| `CenterPaneMode::Split` へ切替 | `waveform-toolbar` および `buffer-preset-{64,128,256,512}` が `waveform-scroll-split` より上に描画される | `I1` |
| `CenterPaneMode::NodeEditor` または `RuntimeTarget::BrowserDemo` | `waveform-buffer-presets` と `buffer-preset-*` は描画されない（`NodeEditor` では `waveform-toolbar` 自体も非表示） | `I1` |
| 通常幅（`1360.0 x 860.0` px）で `top-bar` を描画 | `toggle-right-pane` が `settings-toggle` の右かつ `recording-transport` の左に配置され、`audio-status-label` は `top-bar-status-row` の左端位置（ローディング非表示時は `status_row.left() == audio_status.left()`）に描画される | `I2` |
| `toggle-right-pane` をクリック（折りたたみ時と展開時） | `right_pane_collapsed` が反転し、`right_pane_toggle_label()` が `"Show Voice"`（[ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) 適用前は `"Show Voice >"`）と `"Hide Voice"`（同 `"< Hide Voice"`）へ切り替わる | `I2` |
| `plan_waveform_toolbar_layout_with_buffer` に `360.0`、`540.0`、`759.0`、`760.0`、`1280.0`、および `f32::NAN` を入力 | `360.0`、`540.0`、`759.0`、および `f32::NAN` は複数行折り返し、`760.0` と `1280.0` は 1 行となり、すべて `clipped_button_count == 0` を満たす | `I3` |
| 狭幅ウィンドウ（`680.0 x 720.0` px）で `top-bar` と `waveform-toolbar` を描画 | `toggle-right-pane` と `buffer-preset-{64,128,256,512}` を含む各ボタンが `24.0 x 28.0` px 以上を保ち、親コンテナから横および縦にはみ出さず複数行へ折り返す | `I3` |

## 受けいれ条件

- `A1`: `Buf:` と `buffer-preset-{64,128,256,512}` が `render_top_bar` から `waveform-toolbar`（`Waveform2D` と `Split`、非 `BrowserDemo`）へ移り、クリック操作でバッファサイズが切り替わることを構造検査と `#[gpui::test]` で確認できる。
- `A2`: `toggle-right-pane` がトップバー左側のコントロール群へ移って [ADR 0048](0048-remove-sidebar-conversion-pipeline.md) および [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) 互換の開閉動作を保ち、`audio-status-label` がステータス行で左詰め配置されることを `#[gpui::test]` で確認できる。
- `A3`: `top-bar` と `waveform-toolbar` の双方が `flex_wrap()`、`flex_shrink_0()`、および [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の最小ターゲットサイズを満たし、狭幅（`680.0 x 720.0` px）でも見切れや重なりなく折り返すことを単体テストと `#[gpui::test]` で確認できる。
- `A4`: `cargo test -p voxid-gui` がパスし（既存の `adr0048_remove_pipeline`、`adr0071_enabled_only_waveform_toolbar`、および適用後の `adr0075_svg_icons` を含む）、実機 GUI ウィンドウの標準幅および狭幅でトップバーと波形ツールバーの視認崩れがない。

## テスト設計

### 1. 単体テスト（`crates/voxid-gui/src/app.rs`）

`crates/voxid-gui/src/app.rs` の `#[cfg(test)]` に純粋レイアウト計画関数の検証を追加する。

- `adr0082_i3_a3_waveform_toolbar_with_buffer_and_top_bar_layout`: `plan_waveform_toolbar_layout_with_buffer` に対して `show_buffer_presets = true`（境界幅 `760.0` px、狭幅 `360.0` px、`540.0` px、`759.0` px、通常幅 `1280.0` px、非有限値 `f32::NAN`）と `show_buffer_presets = false`（[ADR 0071](0071-move-enabled-only-toggle-above-waveform.md) 互換の `540.0` px 境界）を与え、折り返し判定、`button_min_width_px >= WCAG_TARGET_MIN_PX`、`button_min_height_px >= PRIMARY_ACTION_MIN_HEIGHT_PX`、`buttons_flex_shrink_zero == true`、および `clipped_button_count == 0` を検証する。あわせて `plan_top_bar_layout` に対して各幅を与え、`controls_justify_start`、`status_row_justify_start`、`toggle_right_pane_in_left_controls`、および `!buffer_presets_in_top_bar` を検証する。

### 2. GUI 結合テスト（`crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs`）

[crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs](../../crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs) および [crates/voxid-gui/tests/adr0048_remove_pipeline.rs](../../crates/voxid-gui/tests/adr0048_remove_pipeline.rs) と同じ形式で、構造検査と `#[gpui::test]`（`VisualTestContext`）を追加する。

- `adr0082_i1_i2_a1_a2_structural_top_bar_and_waveform_buffer_separation`: `extract_fn_body` で抽出した `app.rs` の `render_top_bar` 内に `"Buf:"` と `"buffer-preset-"` が存在しないこと、`render_top_bar` が `justify_start` と `flex_wrap` を用い `toggle-right-pane` が `recording-transport` より前（`left_controls` 内）に構築されること、および `render_center_pane` の `waveform-toolbar` 内に `waveform-buffer-presets` と `buffer-preset-` が `flex_shrink_0` 付きで含まれることを検証する。
- `adr0082_i1_i2_a1_a2_top_bar_alignment_and_waveform_buffer_switch`: `1360.0 x 860.0` px の `VisualTestContext` で描画し、`top-bar-controls` 内の座標順（`settings-toggle` の右端 <= `toggle-right-pane` の左端、かつ `toggle-right-pane` の右端 <= `recording-transport` の左端）、`audio-status-label` が `top-bar-status-row` の左端（`top-bar-controls` より下段）に左詰め配置されていること、`toggle-right-pane` クリックで `right_pane_collapsed` とラベル（`"Show Voice"` / `"Hide Voice"` を含むこと）が切り替わること、`Waveform2D` と `Split` で `buffer-preset-{64,128,256,512}` が `waveform-toolbar` 内に収まりクリックで `audio_status.block_size_frames` が切り替わること、および `NodeEditor` と `BrowserDemo` 状態で `buffer-preset-*` が非表示であることを検証する。
- `adr0082_i3_a3_narrow_viewport_top_bar_and_waveform_toolbar_wrap`: `680.0 x 720.0` px の `VisualTestContext` で描画し、`top-bar` 内の `settings-toggle`、`toggle-right-pane`、`recording-toggle` と `waveform-toolbar` 内の `waveform-enabled-only`、`scope-all`、`scope-selected`、`tb-500ms`、`freeze-toggle`、`buffer-preset-64`、`buffer-preset-128`、`buffer-preset-256`、`buffer-preset-512` の `debug_bounds` を取得して、各ボタンが `WCAG_TARGET_MIN_PX`（`24.0` px）以上の幅と `PRIMARY_ACTION_MIN_HEIGHT_PX`（`28.0` px）以上の高さを満たし、親コンテナ境界をはみ出さず複数行へ折り返していることを検証する。

### 3. 手動確認（`A4`）

`cargo test -p voxid-gui` の通過後、実機 GUI ウィンドウを既定幅（`1360` px）と狭幅（`680` px 付近）で開き、トップバー左側の `Show Voice` / `Hide Voice` ボタンの開閉動作、下段左詰めの `ACTIVE | ...` 表示、および `Waveform` と `Split` モードでの `Buf: 64 / 128 / 256 / 512` によるバッファサイズ切替と折り返しを目視で確認する。

## トレードオフ

`Buf:` ボタン群を `waveform-toolbar` へ移すことで、`CenterPaneMode::NodeEditor` を表示している間はトップバーから直接バッファサイズを切り替えられなくなる。
しかし、バッファサイズは波形の遅延と時間軸を確認しながら調整する場面が多く、`NodeEditor` 利用時もワンクリックで `Split` または `Waveform` へ切り替えて操作できるため、トップバーの過密と折り返し崩壊を解消して関連操作を波形ペインへ集約する利点が上回る。

また、トップバーを上段コントロール行と下段ステータス行の 2 段構成に固定すると、極めて広いウィンドウ幅（`1600` px 以上）でもトップバーの高さが 1 行分増えたままになる。
一方で、既定幅（`1360` px）では既に 2 段に折り返していたうえ、ステータス行を常に独立した左詰め行に保つことでウィンドウ幅や一時バッジ有無によるレイアウトの跳ねを防げる。

## 参考文献

- [ADR 0018: 非ブロッキング UI とローディング表示閾値（500 ms）](0018-non-blocking-ui-and-loading-threshold.md)
- [ADR 0023: ハードウェアバッファサイズ制御と実測推定遅延の可視化](0023-hardware-buffer-size-and-latency-metrics.md)
- [ADR 0048: 右サイドバーの Conversion Pipeline 削除と Voice Profiles / Voice Conversion への整理](0048-remove-sidebar-conversion-pipeline.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0071: Enabled Only トグルの波形ペイン上部への移動と波形スコープ統合](0071-move-enabled-only-toggle-above-waveform.md)
- [ADR 0075: デザイン原則: アイコンを文字や Unicode 記号で代替せず SVG ベクターアイコンで描画する](0075-design-principle-svg-icons-no-text-fallback.md)
