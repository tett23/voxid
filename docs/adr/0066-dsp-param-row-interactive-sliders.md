# ADR 0066: DSP パラメータ編集行へのインタラクティブスライダー追加と 1 ドラッグ 1 Undo 履歴

Status: proposed

## 文脈

voxid のノードエディタおよび右ペインは、[ADR 0037](0037-node-editor-dsp-parameter-controls-and-processing.md) および [ADR 0046](0046-right-pane-voice-conversion-panel.md) に基づいて DSP ノードのパラメータ編集行を提供している。
しかし現状のパラメータ行は数値ラベルと `-`、`+`、`Reset` の 3 ボタンだけを備えており、ポインタの水平ドラッグで値を連続的に掃引できるスライダーを持たない。
そのため、`-90.0` dB から `0.0` dB や `5.0` ms から `1000.0` ms のように広い範囲を持つパラメータでは目的の値へ到達するまでに多数回のクリックを要し、現在値が許容範囲のどの位置にあるかも視覚的に把握しづらい。

一方で、既存のパラメータ変更操作はクリックごとに即座に Undo 履歴を積む実装になっている。
連続的なスライダードラッグに同じ仕組みをそのまま流用すると、ポインタ移動の 1 フレームごとに Undo スタックが消費されてしまい、`Cmd+Z` または `Ctrl+Z` で編集前の状態へ一括で戻せない。

そこで本 ADR では、全 DSP パラメータの有効範囲と比率変換を一元管理する純粋関数を定義したうえで、[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の最小ターゲットサイズ基準を満たす水平スライダーをパラメータ行へ追加し、ドラッグ中のリアルタイム反映と 1 ドラッグ 1 Undo 履歴の両立を定める。

## 調査した事項

`.worktrees/adr-proposals` ワークツリーの関連実装と既存 ADR を確認し、以下の事実を確かめた。

- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1403-L1607) では、ノードエディタ右上の `render_inline_graph_param_panel`（幅 `268.0` px、最大高 `360.0` px、`id_prefix = "inline-"`）と下端の `render_graph_inspector`（`id_prefix = ""`）の双方が `render_node_params_controls`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1609-L1841)）を呼び出している。
- `render_node_params_controls` 内では、`Compressor`、`Limiter`、`NoiseGate`、`Equalizer` が `render_dsp_param_row`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1953-L1968)）を経由して `render_dsp_param_row_with_prefix`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1971-L2044)）を呼ぶ。ただし現状の `render_dsp_param_row` は仮引数 `_id_prefix` を無視して `""` を渡しており、`VoiceConversion` 分岐（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1830-L1837)）も `id_prefix` を引き継がず `"inline-"` を固定で渡している。また `GainPan` と `Delay` は独自の `pill_button` 行を持ち、`NoiseSuppressor` 分岐は未実装のため `_ => {}` に落ちている。
- 右ペインの `render_right_pane`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L7270-L7272)）は `render_voice_conversion_controls(&vc_node, "", "Calibrate 3s", cx)`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1843-L1950)）を呼び出し、4 つの数値パラメータ行で `render_dsp_param_row_with_prefix` を使用している。
- `render_dsp_param_row_with_prefix` は現在、数値表示テキストと `-`、`+`、`Reset` ボタンを横 1 列に配置し、各ボタンの `on_click` で `clamp_dsp_node_param`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2068-L2096)）と `set_graph_node_param_with_undo`（[app.rs](../../crates/voxid-gui/src/app.rs#L2270-L2293)）を呼んでいる。
- `clamp_dsp_node_param` は `GainPan`、`Delay`、`Compressor`、`Limiter`、`NoiseGate`、`Equalizer`、`NoiseSuppressor`、`VoiceConversion` の各境界値を関数内の `match` 式へ直接記述している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L488-L509) の `VoxidApp` は、チャンネルフェーダーのドラッグ用に `dragging_fader` と `fader_bounds_map: Rc<RefCell<HashMap<String, (f32, f32)>>>`、EQ カーブ用に `eq_dragging_band` と `eq_curve_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>` を保持する。なおコードベース上に `bounds_tracker` という名前の識別子は存在せず、`gpui::canvas` のペイントコールバック内で描画矩形の座標と幅を `Rc<RefCell<...>>` へ記録する構成をとっている。
- `render_gain_bar`（[app.rs](../../crates/voxid-gui/src/app.rs#L8209-L8305)）は、`on_mouse_down` で `fader_bounds_map` からトラックの `(origin_x, width)` を引いてクリック位置へ即座に移動しつつ `dragging_fader` を開始し、`VoxidApp::render` ルート要素の `on_mouse_move` と `on_mouse_up`（[app.rs](../../crates/voxid-gui/src/app.rs#L7469-L7482)）で追従と終了を行う。一方、ルート要素にはまだ `on_mouse_up_out` が設定されていない。
- 1 ドラッグ 1 Undo 履歴の仕組みはノード位置ドラッグ（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L938-L953), [L1070](../../crates/voxid-gui/src/node_editor.rs#L1070)）に実装されており、`on_mouse_down` で `drag_start_graph_snapshot` を退避し、ドラッグ中は `bridge` へ直接反映し、`on_mouse_up` で開始前と現在のグラフスナップショットを比較して差分があれば `push_graph_undo(prev)` を 1 回だけ呼ぶ。
- `GuiEngineBridge::set_graph_node_param`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2424-L2494)）は `self.config` 更新と `mark_dirty()` のみを行い Undo スタックを操作せず、`GainPan` に `SetGraphNodeGainPan`、`Delay` に `SetGraphNodeDelayMs`、`Compressor`、`Limiter`、`NoiseGate`、`Equalizer`、`VoiceConversion` に `EngineCommand::SetGraphNodeParam` を送信する。なお `NoiseSuppressor` は [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1161-L1166) で `SetGraphNodeParam` を受け付けるが、`bridge.rs` の対象リストには未登録である。
- [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) および `WCAG_TARGET_MIN_PX`（[app.rs](../../crates/voxid-gui/src/app.rs#L106)）により、ポインタ入力ターゲットの最小寸法は `24.0` px と定められている。
- [ADR 0064](0064-binaural-spatialization-itd-ild-hrtf-distance.md)（`Status: proposed`）が扱う `BinauralPanner` は提案段階であり、[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L31-L46) の `GraphNodeKind` にはまだ含まれていない。

## 実装すること

### 1. DSP パラメータ範囲定義と正規化および逆変換ヘルパ

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) に、DSP ノード種別とパラメータキーから許容範囲 `(min, max)` を返す純粋関数 `dsp_node_param_range(kind: GraphNodeKind, key: &str) -> (f64, f64)` を追加する。
内部実装では既知パラメータのみを返す補助関数 `dsp_node_param_range_opt(kind: GraphNodeKind, key: &str) -> Option<(f64, f64)>` を定義し、`dsp_node_param_range` は `dsp_node_param_range_opt(kind, key).unwrap_or((0.0, 1.0))` を返す。
既存の `clamp_dsp_node_param(kind, key, value)` も `dsp_node_param_range_opt` を参照する形へ一本化し、既知キーのクランプ範囲を重複定義しないようにする（非有限入力の `0.0` 置き換えおよび未知キーの素通し挙動は維持する）。

各 DSP ノードのパラメータ範囲、`Reset` 既定値、`-` / `+` ボタン用ステップ、およびスライダードラッグ用ステップは次の表のとおりとする。
なお、`GainPan` の `gain_db` と `pan`、`Delay` の `delay_ms`、および `NoiseSuppressor` の `strength` と `threshold_db` も本 ADR で `render_dsp_param_row_with_prefix` の対象へ揃え、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2477-L2481) の `EngineCommand::SetGraphNodeParam` 送出対象に `GraphNodeKind::NoiseSuppressor` を追加する。
また、[ADR 0064](0064-binaural-spatialization-itd-ild-hrtf-distance.md) の `BinauralPanner` が実装される際は、`azimuth_deg`（`(-180.0, 180.0)`）、`elevation_deg`（`(-90.0, 90.0)`）、および `distance_m`（`(0.2, 20.0)`）を同じ `dsp_node_param_range_opt` テーブルへ追加して本節のスライダー機構へ統合する。

| ノード種別 | パラメータキー | 範囲 `(min, max)` | 既定値 | ボタンステップ | スライダーステップ |
| --- | --- | --- | --- | --- | --- |
| `GainPan` | `gain_db` | `(-120.0, 24.0)` | `0.0` | `3.0` | `0.5` |
| `GainPan` | `pan` | `(-1.0, 1.0)` | `0.0` | `0.25` | `0.01` |
| `Delay` | `delay_ms` | `(0.0, 500.0)` | `0.0` | `10.0` | `1.0` |
| `Compressor` | `threshold_db` | `(-60.0, 0.0)` | `-18.0` | `3.0` | `1.0` |
| `Compressor` | `ratio` | `(1.0, 20.0)` | `4.0` | `0.5` | `0.1` |
| `Compressor` | `attack_ms` | `(0.1, 200.0)` | `10.0` | `5.0` | `0.1` |
| `Compressor` | `release_ms` | `(5.0, 1000.0)` | `100.0` | `25.0` | `1.0` |
| `Compressor` | `makeup_db` | `(-12.0, 24.0)` | `0.0` | `1.0` | `0.1` |
| `Limiter` | `ceiling_db` | `(-24.0, 0.0)` | `-1.0` | `0.5` | `0.1` |
| `Limiter` | `release_ms` | `(5.0, 500.0)` | `50.0` | `10.0` | `1.0` |
| `NoiseGate` | `threshold_db` | `(-90.0, 0.0)` | `-40.0` | `5.0` | `1.0` |
| `NoiseGate` | `attack_ms` | `(0.1, 100.0)` | `2.0` | `1.0` | `0.1` |
| `NoiseGate` | `release_ms` | `(5.0, 1000.0)` | `100.0` | `25.0` | `1.0` |
| `Equalizer` | `low_gain_db` | `(-18.0, 18.0)` | `0.0` | `1.0` | `0.1` |
| `Equalizer` | `mid_gain_db` | `(-18.0, 18.0)` | `0.0` | `1.0` | `0.1` |
| `Equalizer` | `high_gain_db` | `(-18.0, 18.0)` | `0.0` | `1.0` | `0.1` |
| `NoiseSuppressor` | `strength` | `(0.0, 1.0)` | `0.7` | `0.1` | `0.01` |
| `NoiseSuppressor` | `threshold_db` | `(-90.0, 0.0)` | `-35.0` | `5.0` | `1.0` |
| `VoiceConversion` | `pitch_semitones` | `(-12.0, 12.0)` | `0.0` | `0.5` | `0.1` |
| `VoiceConversion` | `formant_shift_st` | `(-12.0, 12.0)` | `0.0` | `0.5` | `0.1` |
| `VoiceConversion` | `stereo_width_pct` | `(0.0, 200.0)` | `100.0` | `10.0` | `1.0` |
| `VoiceConversion` | `mix_pct` | `(0.0, 100.0)` | `100.0` | `10.0` | `1.0` |

あわせて、正規化比率とパラメータ値を相互変換する純粋関数 `param_value_to_ratio(value: f64, min: f64, max: f64) -> f64` および `ratio_to_param_value(ratio: f64, min: f64, max: f64, step: f64) -> f64` を設ける。
`param_value_to_ratio` は、引数のいずれかが非有限または `max <= min` の場合に `0.0` を返し、それ以外は `((value - min) / (max - min)).clamp(0.0, 1.0)` を返す。
`ratio_to_param_value` は、`min` または `max` が非有限のとき `0.0`、`max <= min` または `ratio` が非有限のとき `min` を返す。
有効入力では `r = ratio.clamp(0.0, 1.0)` として線形補間 `raw = min + (max - min) * r` を求め、`step.is_finite() && step > 0.0` のときは `r <= 0.0` で `min`、`r >= 1.0` で `max`、それ以外では `(raw / step).round() * step` を `[min, max]` へクランプして返し、浮動小数点誤差による微小な `-0.0` を `0.0` に正規化する。

### 2. パラメータ行 UI と WCAG 2.2 準拠の水平スライダー

`render_dsp_param_row_with_prefix` の行構成を、上段のラベルとボタン群、および下段の水平スライダートラックによる 2 段縦積みレイアウトへ改める。
上段には左端にパラメータ表示文字列（`display`）、右端に既存の `-`（`{id_prefix}dsp-{key}-minus`）、`+`（`{id_prefix}dsp-{key}-plus`）、および `Reset`（`{id_prefix}dsp-{key}-reset`）ボタンを従来どおり維持し、ボタン操作時の即時更新および 1 クリック 1 Undo 履歴の振る舞いを変えない。
下段には行全幅を使う水平スライダートラックを配置し、要素 ID とデバッグセレクタに `{id_prefix}dsp-{key}-slider` を付与する。

スライダーのヒット領域は [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の最小ターゲットサイズ基準を満たすため、高さ `DSP_SLIDER_HEIGHT_PX`（`= WCAG_TARGET_MIN_PX = 24.0` px 以上）と `cursor_ew_resize()` を設定する。
`gpui::canvas` による描画では、ヒット領域の垂直中央へ高さ `6.0` px のトラック背景（`BG_TRACK`、枠線 `BORDER_SUBTLE`）を描き、現在値の正規化比率 `ratio = param_value_to_ratio(value, min, max)` に応じた塗りつぶしバー（幅 `w * ratio`、`ACCENT_BLUE`）と、現在位置を示すつまみ（幅 `10.0` px、高さ `14.0` px、`TEXT_PRIMARY`）を `window.paint_quad` で重ね描きする。
同時にペイントコールバック内で、当該 `slider_id` の `(origin_x, width)` を `VoxidApp::dsp_slider_bounds_map` へ記録する。

加えて、これまで固定値を渡していた `render_dsp_param_row`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1953-L1968)）の仮引数 `_id_prefix` を `id_prefix` へ改めてそのまま伝播させ、かつ `render_node_params_controls` の `VoiceConversion` 分岐（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1830-L1837)）も呼び出し元の `id_prefix` を渡すように修正する。
これにより、インラインパネル（`inline-`）、下端インスペクタ（`""`）、および右ペイン（`""`）の間で要素 ID と描画矩形キャッシュキーが衝突しなくなる。
また、`GainPan` は `"Gain: {val:.1} dB"` および `"Pan: {val:.2}"`、`Delay` は `"Delay: {val:.0} ms"`、`NoiseSuppressor` は `"Strength: {val:.2}"` および `"Threshold: {val:.0} dB"` の表示形式で `render_dsp_param_row_with_prefix` へ統合し、`render_right_pane`（[app.rs](../../crates/voxid-gui/src/app.rs#L7299-L7332)）のルートコンテナにも `.id("right-pane-scroll").overflow_y_scroll()` を付与して狭小高さ時の縦スクロールを確保する。

### 3. スライダーのクリック移動、ドラッグ追従、および 1 ドラッグ 1 Undo 履歴

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` に、スライダー境界マップ `dsp_slider_bounds_map: Rc<RefCell<HashMap<String, (f32, f32)>>>` とドラッグ中状態 `pub dragging_dsp_param: Option<DspParamDragState>` を追加する。
また Undo スタックを汚さずに音声スレッドと設定状態だけを更新するヘルパメソッド `set_graph_node_param_live(&mut self, node_id: &str, key: &str, value: toml::Value) -> bool`（内部で `bridge.set_graph_node_param` を呼び、`EngineCommand::SetGraphNodeParam` 等でリアルタイム反映する）と、ドラッグ終了時の比較および Undo 登録を担う `finish_dsp_param_drag(&mut self)` を設ける。

ポインタ操作のライフサイクルは次の 3 段階で構成する。

1. **プレス開始（`on_mouse_down(MouseButton::Left)`）**: スライダー要素上で `cx.stop_propagation()` を呼び、背後のノードカード移動やキャンバスパンへのイベント漏洩を防ぐ。続いて `dsp_slider_bounds_map` から当該 `slider_id` の `(left_x, width)` を取得し、未登録または `width <= 1.0` の場合はドラッグを開始せずそのまま戻る。有効な矩形が得られた場合は `this.drag_start_graph_snapshot = this.current_graph_snapshot()` で開始前スナップショットを退避し、ポインタ X 座標から `ratio` および `ratio_to_param_value(..., drag_step)` を算出して `set_graph_node_param_live` で即時適用するとともに `this.dragging_dsp_param = Some(DspParamDragState { ... })` を設定する。
2. **ドラッグ追従（`on_mouse_move`）**: `VoxidApp::render` ルート要素の `on_mouse_move`（[app.rs](../../crates/voxid-gui/src/app.rs#L7469-L7476)）で `this.dragging_dsp_param` を処理し、`dragging_dsp_param.is_some()` の間は `dragging_fader` 等の他ドラッグを発火させない。もし `event.pressed_button != Some(MouseButton::Left)` であればボタン離し取りこぼしとみなして `finish_dsp_param_drag()` を呼ぶ。押下継続中はポインタ X 座標から算出した新値が現在値と異なる場合のみ `set_graph_node_param_live` を呼んでリアルタイムに音声へ反映し、この間 `push_graph_undo` は一切呼ばない。
3. **リリース確定（`on_mouse_up` および `on_mouse_up_out`）**: `VoxidApp::render` ルート要素に既存の `on_mouse_up(MouseButton::Left, ...)` に加えて `on_mouse_up_out(MouseButton::Left, ...)` を追加し、ウィンドウ内外のどちらでボタンが離されても `finish_dsp_param_drag()` を実行する。`finish_dsp_param_drag()` は `dragging_dsp_param` と `drag_start_graph_snapshot` を回収し、対象ノードのパラメータ集合が開始前スナップショットと異なっている場合にのみ `push_graph_undo(prev)` を 1 回だけ呼ぶ。値が変化していなければ Undo スタックへ積まない。

## 実装しないこと

- 対数スケールや指数カーブによる非線形スライダーマッピング（既存の `clamp_dsp_node_param` と同じ線形範囲マッピングに統一し、周波数系の非線形マッピングは既存の 2D EQ カーブで扱う）。
- スライダー上でのダブルクリックによる既定値リセット（同パラメータ行の右上に明示的な `Reset` ボタンがあるため、連続クリック誤爆を防ぐ）。
- キーボード矢印キーによるスライダーのフォーカス移動と増減操作、およびテキスト入力による直接数値入力。
- `VoiceConversion` のモード切替ボタン（`Manual` / `Sampled` / `Live`）や `Calibrate 3s` ボタンへのスライダー適用。

## 型とデータ構造

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) に定数、パラメータ仕様補助関数、および純粋関数群を追加する。

```rust
pub const DSP_SLIDER_HEIGHT_PX: f32 = WCAG_TARGET_MIN_PX; // 24.0 px
pub const DSP_SLIDER_TRACK_HEIGHT_PX: f32 = 6.0;
pub const DSP_SLIDER_THUMB_WIDTH_PX: f32 = 10.0;
pub const DSP_SLIDER_THUMB_HEIGHT_PX: f32 = 14.0;

pub fn dsp_node_param_range(kind: GraphNodeKind, key: &str) -> (f64, f64);
pub fn dsp_param_slider_step(kind: GraphNodeKind, key: &str) -> f64;
pub fn param_value_to_ratio(value: f64, min: f64, max: f64) -> f64;
pub fn ratio_to_param_value(ratio: f64, min: f64, max: f64, step: f64) -> f64;
```

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) にドラッグ状態構造体と `VoxidApp` フィールドを追加する。

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct DspParamDragState {
    pub slider_id: String,
    pub node_id: String,
    pub kind: GraphNodeKind,
    pub key: &'static str,
    pub drag_step: f64,
    pub left_x: f32,
    pub width: f32,
}

// VoxidApp の追加フィールド
pub dragging_dsp_param: Option<DspParamDragState>,
pub(crate) dsp_slider_bounds_map: Rc<RefCell<HashMap<String, (f32, f32)>>>,
```

## 不変条件

- `I1`: 任意の登録済み DSP パラメータ `(kind, key)` について `dsp_node_param_range(kind, key)` は `min.is_finite() && max.is_finite() && min < max` を満たす `(min, max)` を返し、`clamp_dsp_node_param(kind, key, value)` は任意の `f64` 入力（範囲外数値、`NaN`、`±Inf` を含む）に対して `[min, max]` 内の有限値を返す。
- `I2`: 任意の有限境界 `min < max` と任意の `f64` 入力に対して、`param_value_to_ratio(value, min, max)` は `[0.0, 1.0]` 内の有限値を返し、`ratio_to_param_value(ratio, min, max, step)` は `[min, max]` 内の有限値を返す。また `min <= value <= max` かつ `step <= 0.0` のとき `ratio_to_param_value(param_value_to_ratio(value, min, max), min, max, 0.0)` は誤差 `1e-9` 以内で元の `value` に一致し、`step > 0.0` のとき中間位置の結果は誤差 `1e-9` 以内で `step` の整数倍へ丸められる。
- `I3`: `render_dsp_param_row_with_prefix` が描画するすべてのパラメータ行において、スライダートラック `{id_prefix}dsp-{key}-slider` のバウンディングボックス高さは `24.0` px（`WCAG_TARGET_MIN_PX`）以上であり、同一行内の `-`、`+`、`Reset` ボタンのバウンディングボックスと重ならない。
- `I4`: スライダーに対する 1 回のプレス、任意回の水平ドラッグ、およびリリース（`on_mouse_up` または `on_mouse_up_out`）において、ドラッグ中のライブ更新では `graph_undo_stack` が増加せず、リリース時に最終値が開始前と異なる場合のみ厳密に `1` 件の Undo 履歴が積まれ、値が開始前と等しい場合は `0` 件のままである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 各 DSP ノードの全登録パラメータキーと未知キー `"unknown"` | 登録キーでは `min < max` の正しい範囲を返し、未知キーでは `dsp_node_param_range` が `(0.0, 1.0)`、`clamp_dsp_node_param` が元値をそのまま返す | I1 |
| 下限未満値、上限超過値、`f64::NAN`、`f64::INFINITY` | `clamp_dsp_node_param` はすべて `[min, max]` 内の有限値（非有限は `0.0` のクランプ値）を返す | I1 |
| `ratio = -0.5`, `0.0`, `0.5`, `1.0`, `1.5`, `f64::NAN`、および `max <= min` | `param_value_to_ratio` は `[0.0, 1.0]` に収まり、`ratio_to_param_value` は `min`〜`max` 内の有限値を返し、異常範囲や `NaN` でパニックしない | I2 |
| `min = -60.0, max = 0.0, step = 1.0` に `ratio = 0.333` | `(raw / 1.0).round() * 1.0 = -40.0` のように `step` 倍数へ丸められる | I2 |
| インラインパネル（幅 `268.0` px）および右ペイン（幅 `280.0` px）でのパラメータ行描画 | スライダー高さが `24.0` px 以上で、`-` / `+` / `Reset` ボタンと領域が重複しない | I3 |
| スライダー中央をクリックし、左右へ 5 回ドラッグしてから上方向へ外れてウィンドウ外または他要素上でリリース | 移動中は値が連続追従し Undo 履歴が増えず、リリース時に `1` 件だけ Undo 履歴が積まれ、1 回の Undo で開始前の値へ戻る | I4 |
| スライダーを押下し、同じ値の位置のままドラッグせずにリリース | 値が開始前と変わらないため `graph_undo_stack` へ履歴が積まれない | I4 |

## 受けいれ条件

- `A1`: `dsp_node_param_range`、`clamp_dsp_node_param`、`param_value_to_ratio`、および `ratio_to_param_value` が全 DSP パラメータの範囲、非有限防御、往復変換、ステップ丸め、および `WCAG_TARGET_MIN_PX` 定数整合を満たすことを単体テストで確認できる。
- `A2`: ノードエディタ（インラインパネルおよび下端インスペクタ）および右ペイン（`VoiceConversion`）に、高さ `24.0` px 以上の水平スライダー `{id_prefix}dsp-{key}-slider` と既存の `-` / `+` / `Reset` ボタンが重複なく描画され、クリックおよび水平ドラッグで `GainPan`、`Delay`、`Compressor`、`Limiter`、`NoiseGate`、`Equalizer`、`NoiseSuppressor`、`VoiceConversion` のパラメータがリアルタイム更新されることを結合テストで確認できる。
- `A3`: スライダーの連続水平ドラッグ（`on_mouse_up` および `on_mouse_up_out` 双方の終了経路）において Undo 履歴がドラッグ単位で厳密に `1` 件だけ記録され、`Cmd+Z` / `Ctrl+Z` 1 回でドラッグ開始前の値へ復元されることを結合テストで確認できる。

## テスト設計

単体テストは [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `#[cfg(test)]` モジュールへ追加する。

- `adr0066_i1_param_range_and_clamp_boundaries`: 表に定義した全 DSP ノードと全キーについて `dsp_node_param_range` が `min < max` を返すこと、最小値未満、最大値超過、`NaN`、および `±Inf` が `clamp_dsp_node_param` で `[min, max]` へクランプされること、ならびに未知キーがそのまま通過することを検証する（`I1`, `A1`）。
- `adr0066_i2_ratio_roundtrip_and_step_snapping`: `param_value_to_ratio` と `ratio_to_param_value` の境界クランプ（`ratio < 0.0`、`ratio > 1.0`、`NaN`、`max <= min`）、連続値（`step = 0.0`）の往復一致（誤差 `1e-9` 以内）、および `step > 0.0`（`0.1`、`0.5`、`1.0`、`0.01`）でのステップ丸めと `-0.0` 正規化を検証する（`I2`, `A1`）。
- `adr0066_i3_slider_target_height_meets_wcag_minimum`: `DSP_SLIDER_HEIGHT_PX >= WCAG_TARGET_MIN_PX`（`24.0` px）およびつまみとトラックの高さがヒット領域内に収まることを検証する（`I3`, `A1`）。

GUI 結合テストは新規ファイル `crates/voxid-gui/tests/adr0066_dsp_param_sliders.rs` に `#[gpui::test]` として追加し、`cargo test -p voxid-gui` で既存の `adr0037_gui_node_params` および `adr0046_right_pane_vc` とあわせて実行する。

- `adr0066_i3_a2_param_rows_render_sliders_and_buttons`: `GainPan`、`Delay`、`Compressor`、`Limiter`、`NoiseGate`、`Equalizer`、`NoiseSuppressor`、および `VoiceConversion` を含むグラフを開き、インラインパネル（`inline-dsp-*-slider`）、下端インスペクタ（`dsp-*-slider`）、および右ペイン `VoiceConversion`（`dsp-*-slider`）で全スライダーと `-` / `+` / `Reset` ボタンが描画されること、各スライダーの高さが `24.0` px 以上であること、および同一行内のボタンとバウンディングボックスが重ならないことを検証する（`I3`, `A2`）。
- `adr0066_i4_a2_a3_slider_drag_updates_live_and_pushes_single_undo`: `Compressor` の `threshold_db` スライダーと右ペイン `VoiceConversion` の `pitch_semitones` スライダーに対して、`simulate_mouse_down` でクリック位置へ即値変更し、水平方向に複数回 `simulate_mouse_move` を送って値が連続変化する間に `graph_undo_stack.len()` が増えないことを確かめ、`simulate_mouse_up`（およびスライダー領域外座標でのリリース）後に `graph_undo_stack.len()` が開始前から厳密に `+1` されることと、`undo_graph()` 1 回でドラッグ開始前の値へ戻ることを検証する。加えて、同一値位置で離した場合は Undo 履歴が増えないことも検証する（`I4`, `A2`, `A3`）。

## トレードオフ

パラメータ行を「ラベル＋ボタン行」と「全幅スライダー行」の 2 段縦積みにすると、1 パラメータあたりの縦高さが従来より約 `26.0` px 増えるため、同時に一覧できるパラメータ行数はわずかに減る。
しかし、`render_inline_graph_param_panel`（幅 `268.0` px）および右ペイン（幅 `280.0` px）の横幅内で `-` / `+` / `Reset` ボタンと高さ `24.0` px の水平スライダーを 1 行に押し込むとトラック幅が極端に狭くなって細かいドラッグ調整ができなくなる。
2 段構成を採ることで、行の全幅をスライダー操作に確保して高い操作精度を保ちつつ、インラインパネルと下端インスペクタの既存の `overflow_y_scroll()` および右ペインへ追加する縦スクロールにより全パラメータへ確実にアクセスできる。

また、ドラッグ開始時のスナップショットをノード位置ドラッグと共通の `drag_start_graph_snapshot` で扱う設計は、`VoxidApp` の Undo 機構をシンプルに保てる一方で、複数種別のドラッグを同時に開始しないことを前提とする。
今回の設計では `on_mouse_down` で `cx.stop_propagation()` を行い、`dragging_dsp_param` 中は `on_mouse_move` で他ドラッグを排他するため、実用上の競合は起きない。

## 参考文献

- [ADR 0037: ノードエディタの DSP パラメータ制御とリアルタイム DSP 処理](0037-node-editor-dsp-parameter-controls-and-processing.md)
- [ADR 0045: ノードエディタの Undo/Redo・自動整列・インラインパラメータ編集と UI 拡張](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)
- [ADR 0046: 右ペイン Voice Conversion パネルと左インスペクタの役割分離](0046-right-pane-voice-conversion-panel.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0064: バイノーラル定位ノードと空間音響処理（ITD、ILD、HRTF、および距離モデル）](0064-binaural-spatialization-itd-ild-hrtf-distance.md)
- W3C WCAG 2.2 Understanding Success Criterion 2.5.8: Target Size (Minimum)
