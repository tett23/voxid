# ADR 0214: 波形キャンバスの縦スクロール復帰と修飾キー限定ホイールズームへの統一

Status: accepted-pending

## 文脈

現行の 2D 波形ビュー（`CenterPaneMode::Waveform2D` および `CenterPaneMode::Split`）では、波形トラック数が増えたときに波形ビューの下のほうへスクロールできない問題が発生している。
とりわけ画面幅が狭い場合やトラックが縦に多数並ぶ構成では、波形キャンバスがスクロール領域の大部分を占めるため、利用者が下のトラックを確認しようとしても一覧を送れない。

この問題の直接の原因は、[ADR 0149](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md) と [ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md) によって各トラックの波形キャンバス領域 `waveform-canvas-{cid.0}` が無修飾のスクロールホイールをズームへ割り当て、`cx.stop_propagation()` で親コンテナへのイベント伝播を遮断していることにある。
さらに、親要素の `waveform-tracks` にも `Cmd`/`Ctrl` を要求する別の `on_scroll` ハンドラが残っているため、キャンバス上とキャンバス外でホイール操作の意味が食い違っている。

そのため本 ADR では、DAW やブラウザの標準挙動に合わせて縦スクロールを優先し、無修飾のスクロールホイールを一切遮断せず親スクロールコンテナへ透過させる。
あわせて、ホイールによるズーム操作は修飾キー必須（`Cmd`/`Ctrl` で時間軸ズーム、`Shift` で垂直振幅ズーム）へ統一し、ツールバーのクリックズーム操作（`Time Zoom:` および `Amp Zoom:`）は修飾キーなしでそのまま維持する。

## 調査した事項

`main`（コミット `3a8314a`）の `crates/voxid-gui/`、関連 ADR、既存テスト、および [docs/specifications.md](../specifications.md) を調査し、以下の事実を確認した。

### 1. 波形キャンバスとトラック一覧の二重 `on_scroll` 構造

`crates/voxid-gui/src/app/views/waveform.rs:1685-1707` の `render_waveform_track` は、高さ `px(84.0)`（`1679` 行目）の行内にある各波形キャンバス `waveform-canvas-{cid.0}` に `.on_scroll(...)` を直接付与している。
このハンドラは修飾キーの有無を問わず `ev.delta.pixel_delta(px(16.0)).y` を読み取り、`ev.modifiers.shift` が `true` なら `scroll_waveform_zoom(this.waveform_zoom, delta_y, true)`、そうでなければ `scroll_waveform_time_zoom(this.waveform_time_zoom, delta_y)` を呼び出し、倍率が変化したか否かにかかわらず `1706` 行目で無条件に `cx.stop_propagation()` を実行する。

一方で、`crates/voxid-gui/src/app/views/waveform.rs:1073-1100` の `waveform-tracks` にも `.on_scroll(...)` が付与されている。
こちらは `ev.modifiers.platform || ev.modifiers.control`（`1081` 行目）が `true` のときだけ `ev.modifiers.shift` の有無で `scroll_waveform_zoom` と `scroll_waveform_time_zoom` を呼び出して `cx.stop_propagation()` を実行し、無修飾のスクロールは親へ流す。
しかし、子要素である `waveform-canvas-{cid.0}` が先にすべてのスクロールイベントを捕捉して `cx.stop_propagation()` を呼ぶため、キャンバス上では `waveform-tracks` の修飾キー判定へ到達せず、無修飾スクロールも親コンテナへ届かない。

### 2. 親スクロールコンテナと狭幅時の縦スクロール経路

波形トラック一覧 `waveform-tracks` を包む親縦スクロールコンテナは、画面モードに応じた内側コンテナと狭幅時の外側コンテナで構成される。

- `crates/voxid-gui/src/app/views/waveform.rs:1287-1296`: `CenterPaneMode::Waveform2D` 時に `waveform-scroll`（`.overflow_y_scroll().track_scroll(&self.waveform_scroll_handle)`）を描画する。
- `crates/voxid-gui/src/app/views/waveform.rs:1355-1363`: `CenterPaneMode::Split` 時に `waveform-scroll-split`（`.overflow_y_scroll().track_scroll(&self.waveform_scroll_handle)`）を描画する。
- `crates/voxid-gui/src/app/views/waveform.rs:1381-1396`: `plan_shell_reflow_layout` が `ReflowMode::SinglePane` を返す狭幅時（`970-975` 行目、幅 `640.0` px 未満）は、上記 `waveform-scroll` または `waveform-scroll-split` を含む `body` と EQ パネルの外側に `center-narrow-scroll`（`.overflow_y_scroll()`、`.track_scroll(...)` なし）が重なる。

トラック数が増えてこれらの縦スクロールコンテナがオーバーフローした状態でも、ポインタが `waveform-canvas-{cid.0}` 上にある限り無修飾ホイールが遮断されるため、下のトラックへスクロールできない。

### 3. macOS における `Shift` + マウスホイールの軸変換と既存ズーム関数

`crates/voxid-gui/src/app/views/waveform.rs:1082` および `1690` 行目はともに `ev.delta.pixel_delta(px(16.0)).y` のみを参照している。
macOS では `Shift` キーを押しながらマウスホイールを操作すると縦スクロールのデルタが横軸の `delta.x` へ変換される場合があるため、`.y` のみを読む実装では macOS 上の `Shift` + マウスホイールによる垂直振幅ズームが反応しない。
なお、同クレートの `crates/voxid-gui/src/foley_editor.rs:1240-1241` は `pixel_delta` の `.y` と `.x` の双方を読み取る構成をすでに採用している。

純粋関数の側では、`crates/voxid-gui/src/app/views/waveform.rs:431-453` に `scroll_waveform_time_zoom(current, delta_y)`（範囲 `0.25..=8.0`、乗数 `1.1`、しきい値 `0.01`）と `scroll_waveform_zoom(current, delta_y, modifiers_zoom)`（範囲 `0.25..=4.0`、乗数 `1.1`、`modifiers_zoom == false` で常に `None`）が定義されている。
後者の挙動は `crates/voxid-gui/src/app/tests.rs:944-956` の `adr0144_i3_waveform_scroll_requires_modifier_key` で検証されている。

### 4. ツールバーのクリックズーム操作と増築防止の前提

`crates/voxid-gui/src/app/views/waveform.rs:1194-1278` の `waveform-toolbar` は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) に基づき `waveform-channels-trigger`、`waveform-range-trigger`、`freeze-toggle`、`waveform-view-trigger` の 4 要素で構成されている。
`waveform-view-trigger` から開く `render_waveform_view_menu`（`1492-1577` 行目）の `waveform-view-menu` には、水平時間ズームの `Time Zoom:`（`waveform-time-zoom-out`、`waveform-time-zoom-label`、`waveform-time-zoom-in`、`waveform-time-zoom-reset`、`waveform-time-window-readout`）と垂直振幅ズームの `Amp Zoom:`（`waveform-zoom-out`、`waveform-zoom-label`、`waveform-zoom-in`、`waveform-zoom-reset`）が配置されている。
これらは旧 [ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md) の `T:` / `V:` と `-` / `+` / `100%` を [ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) および [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) に沿って改称して収容したものであり、`crates/voxid-gui/src/ui/controls.rs:1170-1239` の `render_zoom_controls` により `.cursor_pointer()`、`cx.stop_propagation()`、および固定ラベル `"Reset 100%"` を備え、修飾キーなしのクリックズームとして機能する。

### 5. 既存 ADR ステータス、仕様書、および既存テストへの影響

`main`（`3a8314a`）における関連 ADR のステータスと影響する既存テスト、および [docs/specifications.md](../specifications.md) の記述は次のとおりである（なお `.worktrees/adr-proposals` ブランチ `f4c20a3` 時点では `0144` と `0165` が `accepted` のままだが、本調査は `main` を正とする）。

- [ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md): `Status: superseded [{"part":"I4","by":["docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md"]}]`。修飾キー必須かつ通常スクロールで縦スクロールさせる原則（`I3`, `A2`）を定めていた。
- [ADR 0149](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md): `Status: superseded [{"part":null,"by":["docs/adr/0165-high-resolution-waveform-zoom-and-detail.md"],"kind":"supplement","note":"Shift+scroll adjusts vertical amplitude zoom; unmodified scroll adjusts horizontal time zoom"}]`。`waveform-canvas-{cid.0}` への無修飾ズーム導入と縦スクロール遮断（`I1`, `A1`, `A2`）を定めた。
- [ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md): `Status: superseded [{"part":"実装すること / 受けいれ条件 (T: / V: 接頭辞)","by":["docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md"]}]`。「実装すること / 4.」と `I5` で、キャンバス上の無修飾スクロールによる時間ズームと無条件 `cx.stop_propagation()` を引き継いだ。
- `crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs`: `adr0144_a2_waveform_scroll_zoom_vs_vertical_scroll`（`191-279` 行目）と `adr0149_i2_a2_non_canvas_scroll_preserves_vertical_scroll_and_modifier_zoom`（`393-467` 行目）はキャンバス外の `meter-readout-{cid}` で縦スクロールと `Cmd`/`Ctrl + Shift` 垂直振幅ズームを検証している。一方で、`adr0149_i1_a1_waveform_canvas_scroll_zooms_without_modifier`（`282-390` 行目）はキャンバス上の無修飾スクロールで `waveform_time_zoom` が変化し縦スクロールしないことをアサートしている。
- `crates/voxid-gui/tests/adr0165_waveform_zoom_separation.rs`: `adr0165_i5_a3_waveform_scroll_and_toolbar_separate_time_and_amp_zoom`（`246-266` 行目）は `canvas_pos` への無修飾正方向スクロールで `waveform_time_zoom` が増加し `waveform_scroll_handle.offset()` が不変であることをアサートしている。
- [docs/specifications.md](../specifications.md#L332): `332` 行目に「波形キャンバス上の通常スクロールおよび波形領域上の `Cmd`/`Ctrl` + スクロールは水平時間ズーム（`effective_waveform_bucket_count`）を更新し、`Shift` 併用のスクロールは垂直振幅ゲイン（`waveform_amplitude_ratio`）を更新する（キャンバス外の通常スクロールはトラック一覧の縦スクロールを維持…）」と記載されている。

## 実装すること

### 1. 波形キャンバスとトラック一覧のホイール責務統一（縦スクロール優先）

`crates/voxid-gui/src/app/views/waveform.rs:1689-1707` にある `waveform-canvas-{cid.0}` の `.on_scroll(...)` ハンドラを削除し、波形領域全体のホイール処理を親コンテナ `waveform-tracks`（`1073-1100` 行目）の単一 `.on_scroll(...)` ハンドラへ統一する。

`waveform-tracks` の `.on_scroll(...)` は、ズーム修飾キー（`shift`、`platform`、`control`）がいずれも押されていない無修飾のスクロールイベント（縦 `delta.y` と横 `delta.x` の双方）ではズームを実行せず、一切 `cx.stop_propagation()` を呼ばずに親スクロールコンテナ（`waveform-scroll`、`waveform-scroll-split`、および狭幅時の `center-narrow-scroll`）へ透過させる。
これにより、波形トラックが増えて高さがはみ出した場合でも、利用者はキャンバス上のどこでホイールやトラックパッドを操作しても確実に一番下まで縦スクロールできる。

### 2. 修飾キー限定ズームへの統一と macOS `Shift` 軸変換対応

[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) の修飾キー必須原則へ回帰しつつ、[ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md) の時間ズームと垂直振幅ズームの分離を維持するため、`waveform-tracks` の `.on_scroll(...)` におけるズーム操作を次のルールへ統一する。

1. **`Cmd`/`Ctrl` + スクロール（`Shift` なし）**: `(ev.modifiers.platform || ev.modifiers.control) && !ev.modifiers.shift` のとき、`ev.delta.pixel_delta(px(16.0)).y` を用いて水平時間ズーム `scroll_waveform_time_zoom(this.waveform_time_zoom, delta_y)` を実行し、`cx.stop_propagation()` を呼ぶ（macOS と Windows/Linux の双方で有効）。
2. **`Shift` + スクロール（`Cmd`/`Ctrl` の有無は問わない）**: `ev.modifiers.shift` が `true` のとき、垂直振幅ズーム `scroll_waveform_zoom(this.waveform_zoom, delta, true)` を実行し、`cx.stop_propagation()` を呼ぶ。macOS では `Shift` + マウスホイール操作で `delta.y` が `delta.x` へ変換されることがあるため、`delta = if delta_y.abs() >= delta_x.abs() { delta_y } else { delta_x }` のように主軸のデルタ値を使う。
3. **上限および下限到達時の伝播抑止**: 上記 1 または 2 の修飾キー付きズーム操作中は、倍率が上限（`4.0` または `8.0`）または下限（`0.25`）に達して値が変化しないときや微小デルタ時でも、`cx.stop_propagation()` を呼んで意図しない背後の縦スクロール暴発を防ぐ。
4. **非修飾時のツールバークリックズーム維持**: `waveform-view-menu` 内の `Time Zoom:`（`waveform-time-zoom-*`、旧 `T: - / + / 100%`）と `Amp Zoom:`（`waveform-zoom-*`、旧 `V: - / + / 100%`）のクリックズーム操作は、引き続き修飾キーなしでそのまま使えるように維持し、単一ポインタ代替（WCAG 2.2 SC 2.5.7）を保つ。

### 3. [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 増築防止チェックへの適合

本 ADR は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節の増築防止チェック項目を次のとおり満たす。

1. **追加要素の `UiTier`**: 新規 UI 要素の追加は **0 件**であり、変更対象となる波形ズーム操作（`waveform-tracks` の修飾キー付きホイール操作および `waveform-view-menu` 内のクリックズーム）は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の `Studio` 階層に属する（既存の `waveform-canvas-{cid.0}` と `waveform-tracks` のスクロールイベント処理のみを変更する）。
2. **対象リージョンの常時表示上限**: `WaveformToolbar`（上限 `8` 件、現行 `4` 件）を含め、全 8 リージョンで常時表示対話要素数は **0 件増** である。
3. **収容先または削減対象**: 新規要素がないため収容先の追加は不要であり、コード上は `waveform-canvas-{cid.0}` の重複 `.on_scroll(...)` を削除して `waveform-tracks` に統一する。

### 4. 既存 ADR の `superseded` 予定と関連文書の同期対象

本 ADR の実装 PR 時に、次の既存 ADR ステータス行および [docs/specifications.md](../specifications.md) を更新する（本提案時点では既存 ADR とコードを変更しない）。

| 対象 ADR | 現ステータス（`main`） | 本 ADR での置換予定 | 維持する部分 |
| --- | --- | --- | --- |
| [ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) | `superseded`（`part: "I4"`、`by: ADR 0195`） | `superseded` 配列へ本 ADR による部分更新を追加予定（`実装すること / 3.`・`A2` のうち、`Cmd`/`Ctrl` 単独で水平時間ズーム `waveform_time_zoom` を操作し、`Shift` 併用で垂直振幅ズームを優先する仕様拡張、および `adr0144_a2_*` テストの整理） | 修飾キー必須と縦スクロール優先原則、`I1`、`I2`（[ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md) 置換済み）、`I3`（`modifiers_zoom == false` で `None`）、`UiLayoutConfig` 永続化、ノードエディタ側 |
| [ADR 0149](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md) | `superseded`（`kind: "supplement"`、`by: ADR 0165`） | `superseded` 配列へ本 ADR による置換を追加予定（`実装すること / 1.` の波形キャンバス直接スクロールズーム、`実装すること / 3.` の仕様改定、`I1`、`I2`（キャンバス外限定前提）、`A1`、`A2`（キャンバス外限定縦スクロール前提）、および `adr0149_i1_a1_*` / `adr0149_i2_a2_*` テスト） | `実装すること / 2.` および `A3`（ツールバーズームボタンの `.cursor_pointer()` と `cx.stop_propagation()`） |
| [ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md) | `superseded`（`part: "T: / V: 接頭辞"`、`by: ADR 0195`） | `superseded` 配列へ本 ADR による部分置換を追加予定（`実装すること / 4.` のキャンバス上無修飾スクロールズームと無条件伝播抑止、`I5`、境界表のスクロール行、および `adr0165_i5_a3_*` の無修飾キャンバスズーム検証） | 2 ms サブバケット（`I1`）、`effective_waveform_bucket_count`（`I2`）、適応的細列描画と quad 予算（`I3`, `I4`）、`Timebase` 5 段階（`A1`, `A2`）、`waveform_time_zoom` と `waveform_zoom` の分離と永続化（`A3`） |

あわせて、実装 PR 時に [docs/specifications.md](../specifications.md#L332)（`332` 行目）の波形スクロール操作の記述を「波形領域（キャンバス上を含む）の無修飾スクロールは親コンテナの縦スクロールへ透過し、`Cmd`/`Ctrl` + スクロール（`Shift` なし）で水平時間ズーム、`Shift` + スクロール（macOS 横軸変換を含む）で垂直振幅ズームを更新して伝播を抑止する（[ADR 0214](adr/0214-restore-waveform-vertical-scroll-and-modifier-zoom.md)）」へ同期更新する。

## 実装しないこと

- 新規の UI ボタン、メニュー項目、または独立スクロールバーの追加（`ADR 0201` 増築防止）。
- `waveform_time_zoom`（`0.25..=8.0`）と `waveform_zoom`（`0.25..=4.0`）の範囲、乗算係数 `1.1`、クリック刻み、および `UiLayoutConfig` 永続化仕様の変更。
- `node_editor` および `foley_editor` の `on_scroll` 仕様の変更。
- 波形トラックの高さ、水平パン操作、または水平スクロールバーの追加。
- 提案段階での既存 ADR ファイル、仕様書、およびソースコードの変更。

## 型とデータ構造

`UiLayoutConfig` や `VoxidApp` の既存フィールド定義は変更しない。
一方で、修飾キーの振り分けと macOS `Shift` 横軸デルタ対応を単体テスト可能な純粋関数として切り出すため、`crates/voxid-gui/src/app/views/waveform.rs` に以下の補助型および関数を追加する。

```rust
// crates/voxid-gui/src/app/views/waveform.rs
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum WaveformScrollIntent {
    /// Unmodified wheel/trackpad scroll: do not zoom, do not call stop_propagation().
    VerticalScrollPassThrough,
    /// Cmd/Ctrl + scroll without Shift: update waveform_time_zoom and stop_propagation().
    HorizontalTimeZoom { delta_y: f32 },
    /// Shift + scroll (with or without Cmd/Ctrl): update waveform_zoom using primary axis delta and stop_propagation().
    VerticalAmplitudeZoom { delta: f32 },
}

#[must_use]
pub(crate) fn primary_waveform_scroll_delta(delta: gpui::Point<gpui::Pixels>) -> f32 {
    let dx: f32 = delta.x.into();
    let dy: f32 = delta.y.into();
    if dy.abs() >= dx.abs() { dy } else { dx }
}

#[must_use]
pub(crate) fn classify_waveform_scroll(
    delta: gpui::Point<gpui::Pixels>,
    modifiers: gpui::Modifiers,
) -> WaveformScrollIntent {
    if modifiers.shift {
        WaveformScrollIntent::VerticalAmplitudeZoom {
            delta: primary_waveform_scroll_delta(delta),
        }
    } else if modifiers.platform || modifiers.control {
        WaveformScrollIntent::HorizontalTimeZoom {
            delta_y: delta.y.into(),
        }
    } else {
        WaveformScrollIntent::VerticalScrollPassThrough
    }
}
```

`waveform-tracks` の `.on_scroll(...)` は `ev.delta.pixel_delta(px(16.0))` を `classify_waveform_scroll` へ渡し、`VerticalScrollPassThrough` のときは即座に関数を抜けて `cx.stop_propagation()` を呼ばない。
`HorizontalTimeZoom` と `VerticalAmplitudeZoom` のときは、対応する `scroll_waveform_time_zoom` または `scroll_waveform_zoom` が `Some` を返したときだけ状態を更新して `persist_ui_layout()` と `cx.notify()` を呼び、戻り値が `None` のときを含めて必ず `cx.stop_propagation()` を呼ぶ。

## 不変条件

- `I1`: 任意のスクロールデルタと `!modifiers.shift && !modifiers.platform && !modifiers.control` を満たす修飾キーに対して、`classify_waveform_scroll` は常に `WaveformScrollIntent::VerticalScrollPassThrough` を返し、`waveform-canvas-{cid.0}` および `waveform-tracks` はズーム倍率を変更せず `cx.stop_propagation()` を呼ばない。
- `I2`: `modifiers.shift == true` のとき（`modifiers.platform` と `modifiers.control` の真偽にかかわらず）、`classify_waveform_scroll` は `WaveformScrollIntent::VerticalAmplitudeZoom { delta }`（`delta` は `|delta_y| >= |delta_x|` なら `delta_y`、そうでなければ `delta_x`）を返し、`waveform-tracks` は `scroll_waveform_zoom(current, delta, true)` に従って `waveform_zoom` のみを更新し、上限・下限到達時および微小デルタ時を含めて `cx.stop_propagation()` を呼ぶ。
- `I3`: `(modifiers.platform || modifiers.control) && !modifiers.shift` のとき、`classify_waveform_scroll` は `WaveformScrollIntent::HorizontalTimeZoom { delta_y }` を返し、`waveform-tracks` は `scroll_waveform_time_zoom(current, delta_y)` に従って `waveform_time_zoom` のみを更新し、上限・下限到達時および微小デルタ時を含めて `cx.stop_propagation()` を呼ぶ。
- `I4`: `waveform-scroll`、`waveform-scroll-split`、または狭幅時の `center-narrow-scroll` が縦方向にオーバーフローしている状態で、`waveform-canvas-{cid.0}` 上へ無修飾の縦スクロールを送ると、ズーム倍率は不変のままスクロール位置が下方へ移動し、末尾トラックへ到達できる。
- `I5`: `waveform-view-menu` 内の `Time Zoom:` と `Amp Zoom:` のクリックズーム操作（`-`、`+`、`Reset 100%`）は修飾キーなしで引き続き機能し、新規 UI 要素の追加および各 `UiRegionId` の密度予算変更は発生しない。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 無修飾でゼロデルタ `(0.0, 0.0)` または横のみデルタ `(24.0, 0.0)` | `VerticalScrollPassThrough` を返し、ズーム倍率不変かつ `stop_propagation` しない | `I1` |
| 縦オーバーフロー時に `waveform-canvas-{first_cid}` 上へ無修飾負方向スクロールを連続送信 | `waveform_time_zoom` と `waveform_zoom` は不変のまま縦スクロールし、末尾トラック `waveform-canvas-{last_cid}` が表示領域内へ入る | `I1, I4` |
| `Cmd` のみまたは `Ctrl` のみ（`Shift` なし）+ 正方向縦スクロール `delta_y = 24.0` | `waveform_time_zoom` のみ増加し、`waveform_zoom` と縦スクロール位置は不変 | `I3` |
| `Cmd` のみまたは `Ctrl` のみ（`Shift` なし）+ 横のみデルタ `delta = (24.0, 0.0)` | `HorizontalTimeZoom { delta_y: 0.0 }` を返し、両ズーム倍率と縦スクロール位置は不変のまま `stop_propagation` する | `I3` |
| `Shift` のみまたは `Cmd`/`Ctrl + Shift` + 正方向縦スクロール `delta_y = 24.0` | `waveform_zoom` のみ増加し、`waveform_time_zoom` と縦スクロール位置は不変 | `I2` |
| `Shift` + 横変換デルタ `delta = (24.0, 0.0)`（macOS `Shift` + ホイール相当） | 主軸 `delta = 24.0` を採用して `waveform_zoom` のみ増加し、`waveform_time_zoom` と縦スクロール位置は不変 | `I2` |
| `waveform_time_zoom == 8.0` で `Cmd` + 正方向スクロール、または `waveform_zoom == 4.0` で `Shift` + 正方向スクロール | 倍率は上限のまま不変だが、`stop_propagation` により背後の縦スクロール位置は動かない | `I2, I3` |
| `waveform_time_zoom == 0.25` で `Cmd`/`Ctrl`（`Shift` なし）+ 負方向スクロール `delta_y = -24.0`、または `waveform_zoom == 0.25` で `Shift` + 負方向スクロール `delta_y = -24.0` | 倍率は下限 `0.25` のまま不変だが、`stop_propagation` により背後の縦スクロール位置は動かない | `I2, I3` |
| 修飾キーなしで `waveform-view-trigger` から `waveform-time-zoom-in` / `waveform-zoom-in` / 各 `reset` をクリック | それぞれのズーム倍率が更新または `1.0` へ戻り、他軸や縦スクロールに影響しない | `I5` |

## 受けいれ条件

- `A1`: `Waveform2D`（`waveform-scroll`）、`Split`（`waveform-scroll-split`）、および狭幅 `SinglePane`（`center-narrow-scroll`）のそれぞれで多数トラックを表示したとき、`waveform-canvas-{cid.0}` 上での無修飾縦スクロールによりズーム倍率を変えずに末尾トラックまで縦スクロールできることを GPUI 結合テストで検証できる。
- `A2`: 波形領域（キャンバス上およびキャンバス外）で `Cmd`/`Ctrl` + スクロール（`Shift` なし）が `waveform_time_zoom` のみを更新し、`Shift` + スクロール（`Shift` 単体・`Cmd`/`Ctrl + Shift`・縦 `delta.y`・macOS 横 `delta.x`）が `waveform_zoom` のみを更新し、上限・下限到達時を含めて背後に縦スクロールしないことを単体テストおよび GPUI 結合テストで検証できる。
- `A3`: `waveform-view-menu` 内の `Time Zoom:` と `Amp Zoom:` のクリックズーム操作が修飾キーなしで維持され、更新後の `adr0144_waveform_zoom_and_reset.rs`、`adr0165_waveform_zoom_separation.rs`、および新規 `adr0214_waveform_vertical_scroll.rs` を含む `cargo test -p voxid-gui` が全件通過する。
- `A4`: メンテナーが macOS 実機 GUI で多トラックを表示し、波形キャンバス上のトラックパッドおよびマウスホイールで最下部トラックまで途切れなく縦スクロールでき、`Cmd` + スクロールで時間ズーム、`Shift` + スクロールで垂直振幅ズームが動作することを確認する。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0214_i<番号>_<内容>` および `adr0214_a<番号>_<内容>` とする。

### 1. 単体テストと新規結合テスト

- `crates/voxid-gui/src/app/tests.rs`（新規単体テスト）:
  - `adr0214_i1_i2_i3_classify_waveform_scroll_and_macos_shift_axis`: `primary_waveform_scroll_delta` および `classify_waveform_scroll` に対し、無修飾（縦・横・ゼロ）、`Cmd`/`Ctrl` のみ、`Shift` のみ（`delta.y` 優位および macOS 横軸変換 `delta.x` 優位）、および `Cmd`/`Ctrl + Shift` の全組み合わせを検証する。
- `crates/voxid-gui/tests/adr0214_waveform_vertical_scroll.rs`（新規 GPUI 結合テスト）:
  - `adr0214_i1_i4_a1_unmodified_canvas_scroll_reaches_bottom_track`: 12 トラック構成の `Waveform2D`（`waveform-scroll`）、`Split`（`waveform-scroll-split`）、および狭幅 `320×640`（`center-narrow-scroll`）のそれぞれで、`waveform-canvas-{first_cid}` の中心座標へ無修飾の負方向縦スクロールを連続送信し、先頭トラックから最下部トラック `waveform-canvas-{last_cid}` へ縦スクロールで到達できること（狭幅 `center-narrow-scroll` には `.track_scroll(...)` がないため、`vcx.debug_bounds(...)` により最下部トラックの境界が親スクロールコンテナの可視領域内に収まること）、かつ `waveform_time_zoom` と `waveform_zoom` が不変であることを検証する。あわせて `include_str!("../src/app/views/waveform.rs")` で `waveform-canvas-` コンテナに `.on_scroll(` が残っていないことを確認する。
  - `adr0214_i2_i3_a2_modifier_scroll_zooms_and_stops_propagation_at_bounds`: キャンバス上およびキャンバス外で `Cmd`/`Ctrl`（`Shift` なし）スクロールが `waveform_time_zoom` のみ、`Shift` スクロール（`Shift` 単体、`Cmd`/`Ctrl + Shift`、縦 `delta.y`、および macOS 横変換 `delta.x`）が `waveform_zoom` のみを更新し、`waveform_time_zoom`（`0.25` / `8.0`）および `waveform_zoom`（`0.25` / `4.0`）の下限・上限到達時でも縦スクロールオフセットが変化しないことを検証する。
  - `adr0214_i5_a3_toolbar_click_zoom_remains_unmodified`: 修飾キーなしで `waveform-view-trigger` から `waveform-view-menu` を開き、`Time Zoom:` および `Amp Zoom:` の `-` / `+` / `Reset 100%` ボタンが従来どおり倍率変更とリセットを行えること、ならびに `REGION_DENSITY_BUDGETS` が変更されていないことを検証する。

### 2. 既存テストへの影響と追従更新（実装 PR 時に実施）

- `crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs`:
  - `adr0149_i1_a1_waveform_canvas_scroll_zooms_without_modifier`（`282-390` 行目）: 無修飾のキャンバス上スクロールで `waveform_time_zoom` が増減して縦スクロールしない前提のため本 ADR と衝突する。実装 PR 時に本 ADR へ置換して削除または `adr0214_waveform_vertical_scroll.rs` へ引き継ぐ。
  - `adr0144_a2_waveform_scroll_zoom_vs_vertical_scroll`（`191-279` 行目）および `adr0149_i2_a2_non_canvas_scroll_preserves_vertical_scroll_and_modifier_zoom`（`393-467` 行目）: キャンバス外での無修飾縦スクロールと `Cmd`/`Ctrl + Shift` 垂直振幅ズームの挙動自体は本 ADR 後も維持されるが、`ADR 0149` の「キャンバス外限定」コメントを現行仕様に合わせて整理する。
- `crates/voxid-gui/tests/adr0165_waveform_zoom_separation.rs`:
  - `adr0165_i5_a3_waveform_scroll_and_toolbar_separate_time_and_amp_zoom`（`246-266` 行目）: `canvas_pos` への無修飾スクロールで `waveform_time_zoom` が増加し縦スクロールしない前提を、`Cmd`/`Ctrl`（`Shift` なし）スクロールへ更新し、無修飾スクロールによる縦移動は `adr0214_waveform_vertical_scroll.rs` と整合させる。

### 3. 手動確認

- メンテナーが macOS 実機 GUI で多トラック表示を開き、波形キャンバス上のトラックパッドおよびマウスホイール操作で最下部トラックまで縦スクロールできること、ならびに `Cmd` + スクロールと `Shift` + スクロールがそれぞれ時間ズームと垂直振幅ズームとして機能することを確認する（`A4`）。

## トレードオフ

波形キャンバス上の無修飾スクロールを親スクロールコンテナへ透過させると、修飾キーを使わずにホイールだけで波形を直接ズームする手段は失われる。
しかし、波形キャンバスがビュー面積の大半を占めるレイアウトで無修飾ホイールをズームに奪われると、多トラック表示時や狭幅時に下のトラックへ縦スクロールできないという重大な閲覧不能を引き起こす。

これに対して、`Cmd`/`Ctrl` + スクロールによる時間軸ズームと `Shift` + スクロールによる垂直振幅ズームは DAW やブラウザの標準操作と一致し、修飾キーを使わない場合も `waveform-view-menu` 内のクリックズームが常に利用できる。
さらに `waveform-tracks` へ単一の `.on_scroll(...)` ハンドラを集約することで、キャンバス内外の挙動の食い違いとコード重複も同時に解消できる。

## 参考文献

- [ADR 0144: 波形ペインの水平ズーム操作とノードエディタの 100% リセットボタンの明示化](0144-waveform-zoom-and-node-editor-reset-button.md)
- [ADR 0149: 波形キャンバス上のスクロールズームとツールバーボタンのクリック応答改善](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md)
- [ADR 0165: 高解像度波形サブバケット描画と水平時間ズームおよび垂直振幅ズームの分離](0165-high-resolution-waveform-zoom-and-detail.md)
- [ADR 0195: インスペクタ出力ルーティング列揃えとツールバー操作群のラベル付き整理](0195-inspector-routing-alignment-and-labeled-toolbars.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [docs/specifications.md](../specifications.md)
