# ADR 0153: 波形ペインのズーム倍率を水平時間軸から垂直振幅ゲインへ変更する

Status: superseded [{"part":"I4","by":["docs/adr/0165-high-resolution-waveform-zoom-and-detail.md"],"kind":"replace"}]

## 文脈

[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) および [ADR 0149](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md) は、波形ペインの `waveform_zoom`（`0.25..=4.0`、既定値 `1.0`）を水平方向の時間ウィンドウ拡大縮小として実装した。
しかし、この設計では無音や定常信号の波形に対してズーム操作を行っても描画上の変化がほとんど見えず、表示時間幅を切り替える `Timebase`（`500 ms`、`2 s`、`10 s`）とも役割が重なっていた。

本 ADR では、[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) の水平ズーム仕様を改定し、`waveform_zoom` を垂直方向の波形振幅（ゲイン表示倍率）のスケーリングへ変更する。
これにより、小さな音量の波形を縦方向に拡大して視認しやすくしつつ、水平方向の時間幅は常に `Timebase::visible_bucket_count()` が厳密に決定する構成へ整理する。

## 調査した事項

`.worktrees/adr-proposals` の関連コードを調査し、以下の事実を確認した。

- **波形トラックのバケット切り出し**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L10249-L10260) の `render_waveform_track` は `effective_waveform_bucket_count(timebase, waveform_zoom)` で切り出し件数を算出し、`h.buckets` の末尾から `visible` を取得している。
- **知覚スケール変換**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L14164-L14170) の `shape_waveform_sample(v: f32) -> f32` は、非有限値に対して `0.0` を返し、それ以外は `[-1.0, 1.0]` にクランプした上で `clamped.signum() * clamped.abs().powf(0.55)` を計算する。
- **水平バケット数とキャンバス描画**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L14501-L14505) の `effective_waveform_bucket_count` は `(base / zoom).round().clamp(1, MAX_HISTORY_BUCKETS)` を返している。
  また、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L14584-L14595) の `paint_waveform_canvas` は `total = effective_waveform_bucket_count(timebase, waveform_zoom).max(1)` で水平ステップ幅 `step_w` を計算し、`col.peak_l_linear` と `col.peak_r_linear` に `shape_waveform_sample` を直接適用して高さを求めている。
  なお、`DecimatedWaveformColumn`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L14254-L14261)）は `peak_l_linear` と `peak_r_linear` に加えて `rms_l_linear` と `rms_r_linear` も保持している。
- **既存の単体テストと結合テスト**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L15713-L15734) の `adr0144_i2_effective_waveform_bucket_count_scales_and_clamps` が水平バケット数の増減を検証している。

## 実装すること

### 1. 水平バケット数の `Timebase` 基準への復元

`render_waveform_track` のバケット切り出し件数および `paint_waveform_canvas` の `total`（`step_w = w / total as f32` の分母）から `waveform_zoom` による時間軸スケーリングを外し、`timebase.visible_bucket_count()`（描画時のゼロ除算防止には `.max(1)`）を直接使用する。
`effective_waveform_bucket_count` は不要となるため削除する。

### 2. 垂直振幅スケーリング用純粋関数 `waveform_amplitude_ratio` の導入

線形振幅 `linear: f32` とズーム倍率 `waveform_zoom: f32` から `[0.0, 1.0]` の正規化描画高さを算出する純粋関数 `waveform_amplitude_ratio(linear: f32, waveform_zoom: f32) -> f32` を [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に追加する。
この関数は、非有限値（`NaN` および `±Infinity`）を `0.0` として扱い、負値を含む `linear` を `0.0` 以上へクランプした上で `UiLayoutConfig::clamp_waveform_zoom(waveform_zoom)` を掛け、`shape_waveform_sample` に渡した結果を `0.0..=1.0` にクランプして返す。

`paint_waveform_canvas` では、`peak_l`、`peak_r`、`rms_l`、および `rms_r` の描画高さ算出に `waveform_amplitude_ratio(linear, waveform_zoom) * lane_h` を適用する。
これにより、無音（`0.0`）は倍率にかかわらず高さ `0.0` のまま維持され、`waveform_zoom > 1.0` で小音量信号が最大 `1.0 * lane_h` まで拡大され、`waveform_zoom < 1.0` で大音量信号の描画高さが縮小される。

### 3. 既存ズーム UI および永続化仕様の維持

`UiLayoutConfig::waveform_zoom` の範囲（`0.25..=4.0`、既定値 `1.0`）、`render_zoom_controls` のボタン構成（`-`、`+`、`100%`）、および [ADR 0149](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md) と [ADR 0151](0151-unify-zoom-controls-between-waveform-and-node-editor.md) で定めた修飾キー付きスクロールズームの動作は変更しない。

### 4. [ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) のテスト更新と ADR 0153 テストの追加

[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) の水平バケット数テスト（`adr0144_i2_effective_waveform_bucket_count_scales_and_clamps`）を削除し、本 ADR の不変条件と受けいれ条件を検証するテストへ置き換える。
具体的には、垂直振幅スケーリングの単調性、境界値（`0.0`、`1.0`、`> 1.0`、`< 1.0`、非有限値）、および `waveform_zoom` 変更時も水平表示バケット数が `Timebase::visible_bucket_count()` のまま保たれることを検証する。

## 実装しないこと

- dBFS グリッド線（`0`、`-6`、`-12`、`-24`、`-48 dBFS`）の描画位置の動的スケーリング（必要に応じて別 ADR で扱う）。
- `waveform_zoom` の範囲（`0.25..=4.0`）やステップ刻み（`0.25` および `1.1` 倍）の変更。
- 波形履歴の保持上限 `MAX_HISTORY_BUCKETS` や `Timebase` の時間幅定義の変更。

## 型とデータ構造

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に追加する純粋関数のシグネチャと実装方針は次のとおりとする。

```rust
// crates/voxid-gui/src/app.rs
pub(crate) fn waveform_amplitude_ratio(linear: f32, waveform_zoom: f32) -> f32 {
    if !linear.is_finite() {
        return 0.0;
    }
    let zoom = UiLayoutConfig::clamp_waveform_zoom(waveform_zoom);
    let scaled = linear.max(0.0) * zoom;
    if !scaled.is_finite() {
        return 1.0;
    }
    shape_waveform_sample(scaled).clamp(0.0, 1.0)
}
```

## 不変条件

- I1: 任意の有限な非負振幅 `linear >= 0.0` と任意の `waveform_zoom: f32` に対して、`waveform_amplitude_ratio(linear, waveform_zoom)` は常に `0.0..=1.0` の有限値を返し、`linear` が非有限値または `0.0` 以下のときは `0.0` を返す。
- I2: `waveform_zoom == 1.0` のとき、`linear >= 0.0` に対する `waveform_amplitude_ratio(linear, 1.0)` は `shape_waveform_sample(linear).clamp(0.0, 1.0)` と一致する。
- I3: 任意の `linear > 0.0` に対して、`zoom > 1.0` のとき `waveform_amplitude_ratio(linear, zoom) >= waveform_amplitude_ratio(linear, 1.0)`（かつ `shape_waveform_sample(linear) < 1.0` なら真に大きい）となり、`0.25 <= zoom < 1.0` のとき `waveform_amplitude_ratio(linear, zoom) <= waveform_amplitude_ratio(linear, 1.0)` となる。
- I4: 任意の `timebase: Timebase` と任意の `waveform_zoom: f32` に対して、`render_waveform_track` が切り出す最大バケット数および `paint_waveform_canvas` の水平分割基準 `total` は常に `timebase.visible_bucket_count()` と一致する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `waveform_amplitude_ratio(0.0, 4.0)` | `0.0` | I1 |
| `waveform_amplitude_ratio(-0.5, 2.0)` | `0.0` | I1 |
| `waveform_amplitude_ratio(f32::NAN, 1.0)` | `0.0` | I1 |
| `waveform_amplitude_ratio(f32::INFINITY, 1.0)` | `0.0` | I1 |
| `waveform_amplitude_ratio(0.1, 1.0)` | `shape_waveform_sample(0.1)` | I2 |
| `waveform_amplitude_ratio(0.1, 4.0)` | `shape_waveform_sample(0.4)`（`> shape_waveform_sample(0.1)` かつ `<= 1.0`） | I1, I3 |
| `waveform_amplitude_ratio(0.5, 4.0)` | `1.0`（クランプ上限） | I1, I3 |
| `waveform_amplitude_ratio(0.5, 0.25)` | `shape_waveform_sample(0.125)`（`< shape_waveform_sample(0.5)`） | I1, I3 |
| `timebase = Timebase::Sec2`, `waveform_zoom = 4.0` の切り出し上限と `total` | `200`（`Timebase::Sec2.visible_bucket_count()`） | I4 |

## 受けいれ条件

- A1: `paint_waveform_canvas` が `peak_l`、`peak_r`、`rms_l`、および `rms_r` の高さ算出に `waveform_amplitude_ratio(..., waveform_zoom) * lane_h` を使用し、`waveform_zoom` の増減で波形バーの縦方向の高さが拡大縮小される。
- A2: `render_waveform_track` と `paint_waveform_canvas` の水平時間ウィンドウが `waveform_zoom` によって切り詰められず、`Timebase::visible_bucket_count()` の時間幅を常に維持する。
- A3: `render_zoom_controls` の `-`、`+`、`100%` ボタンと修飾キー付きスクロールズームが引き続き `waveform_zoom` を更新し、`UiLayoutConfig` への永続化が維持される。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0153_i<番号>_<内容>` および `adr0153_a<番号>_<内容>` とする。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（単体テスト）:
  - `adr0153_i1_waveform_amplitude_ratio_clamps_bounds_and_non_finite`: `0.0`、負値、`NaN`、`±Infinity` で `0.0` を返し、大振幅と高倍率の組み合わせでも `1.0` を超えないことを検証する。
  - `adr0153_i2_i3_waveform_amplitude_ratio_scales_vertically`: `waveform_zoom == 1.0` で `shape_waveform_sample(linear)` と一致し、`zoom > 1.0` で高さが増大（上限 `1.0`）、`zoom < 1.0` で高さが減少することを検証する。
  - `adr0153_i4_a2_waveform_zoom_preserves_timebase_visible_bucket_count`: すべての `Timebase` と `waveform_zoom`（`0.25`、`1.0`、`4.0`）の組み合わせで、切り出しバケット数が `timebase.visible_bucket_count()` と一致することを検証する。
- [crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs)（GUI 結合テスト）:
  - 既存の `adr0144_i4_a1_a4_waveform_and_node_editor_zoom_controls` および `adr0144_a2_waveform_scroll_zoom_vs_vertical_scroll` により `A3` の UI 操作とスクロールズームを維持検証し、必要に応じて `A1` と `A2` の結合検証を追記する。

## トレードオフ

`shape_waveform_sample` へ渡す前に線形振幅へ `waveform_zoom` を乗算する方式を採ることで、無音（`0.0`）が常に `0.0` に保たれ、小音量帯の対数的な視認性を保ったまま垂直方向に拡大できる。
一方で、既に `0 dBFS` に近い大音量信号へ `waveform_zoom > 1.0` を適用すると `1.0 * lane_h` に飽和するため、クリップ付近の波形形状を詳細に見たい場合は `100%` 以下へ戻して確認する前提となる。

## 参考文献

- [ADR 0144: 波形ペインの水平ズーム操作とノードエディタの 100% リセットボタンの明示化](0144-waveform-zoom-and-node-editor-reset-button.md)
- [ADR 0149: 波形キャンバス上の修飾キー付きスクロールズームとツールバー操作の修正](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md)
- [ADR 0151: 波形ペインとノードエディタのズーム操作部品の共通化](0151-unify-zoom-controls-between-waveform-and-node-editor.md)
