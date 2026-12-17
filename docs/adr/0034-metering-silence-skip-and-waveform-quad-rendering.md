# ADR 0034: メータリング無音スキップ・FIR 最適化と波形の GPU quad 描画

Status: accepted-pending

## 文脈

[ADR 0033](./0033-gui-conditional-redraw-and-30fps-throttle.md) 適用後の `voxid-gui` リリースビルド（PID `20008`、コミット `ffbdec5`）を実機オーディオ稼働中に `sample` で計測したところ、CPU 使用率は `10.3%` であり、非アイドル時のスタック上位が 2 箇所に集中していた（[2026-12-18-release-cpu-hotspot-profiling.md](../research/2026-12-18-release-cpu-hotspot-profiling.md)）。

第 1 のホットスポットは [crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs) の BS.1770 / True Peak メータリングであり、`ChannelMeterState::process_sample` が 46 サンプル、`LevelMeter::process_frames` が 8 サンプル、計 54 サンプルを占めた。現在の実装は入力サンプルごとに K-weighting 2 段 Biquad（`f64`）と 4×12 タップ FIR オーバーサンプリング（毎回 `% 12` 剰余演算を含む）を無音フレームかどうかにかかわらず実行している。

第 2 のホットスポットは GPUI の CPU パスラスタイザであり、`Binner::find_spans` が 9 サンプル、`Binner::merge_cells` が 8 サンプル、`BoundsTree::insert` が 6 サンプル、計 23 サンプルを占めた。[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_vertical_stereo_meters` はすでに `window.paint_quad` のみで描画している一方、`paint_waveform_canvas` は `PathBuilder::fill()` と `PathBuilder::stroke()`（`fill_l`, `stroke_l`, `fill_r`, `stroke_r`）を毎フレーム構築している。

これら 2 箇所の CPU 負荷を削減するため、メータリングの無音高速パスと FIR リング最適化、および波形エンベロープの GPU `quad` 描画への置き換えを行う。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs) の `TruePeakDetector`（147〜188 行目）は `history: [f32; 12]` と `position: usize` を持ち、`process_sample` 内で 4×12 タップ（計 48 積和）と `(self.position + 12 - tap) % 12` および `(self.position + 1) % 12` を毎サンプル実行している。
- 同ファイルの `ChannelMeterState::process_sample`（223〜235 行目）は、`k_stage1`・`k_stage2` の 2 段 Biquad と `true_peak.process_sample` を無条件に実行している。
- 同ファイルの `LevelMeter::process_frames`（336〜340 行目）および `process_interleaved`（345〜358 行目）は全フレームを `push_frame` に渡し、480 フレームごとに `finish_bucket` を呼んで `LevelFrame` を発行する。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `paint_waveform_canvas`（6207〜6370 行目）は、バケットごとの縦帯 `paint_quad` に加えて `l_points` / `r_points` を `Vec` に集め、`PathBuilder::fill()`（`fill_l`, `fill_r`）と `PathBuilder::stroke(px(1.8))`（`stroke_l`, `stroke_r`）を `window.paint_path` で描画している。
- 同ファイルの `render_vertical_stereo_meters`（6446〜6520 行目以降）は、`paint_quad`、`paint_meter_bar_segments`、`paint_peak_hold_tick` により `window.paint_quad` のみで描画しており、`PathBuilder` を使用していない。

## 実装すること

本 ADR では、以下 2 点を実装する。

### 1. メータリングの無音高速パスと True Peak FIR 最適化（`crates/voxid/src/metering/mod.rs`）

`LevelMeter::process_frames` および `process_interleaved` において、入力ブロックの全サンプルが有限かつ絶対値 `<= 1e-7`（または `== 0.0`）の無音・極小信号であり、かつ両チャネルの `TruePeakDetector` 履歴および `Biquad` 内部状態（`s1`, `s2`）が十分減衰済み（絶対値 `<= 1e-12` または `0.0` に整定済み）である場合は、4×12 FIR ループおよび K-weighting Biquad 演算をスキップする高速パスを設ける。高速パスでも `frames_in_bucket` の加算、480 フレーム境界での `finish_bucket` 呼び出し、および `LevelFrame` 発行（`seq` 単調増加を含む）は通常経路と同一に保つ。

また、`TruePeakDetector` の `history` を 24 スロットの二重リングバッファ（`[f32; 24]`、書き込み時に `position` と `position + 12` の双方へ格納し、`position` は `11` 到達時に `0` へ折り返す）へ変更し、タップ走査を連続スライス参照およびアンロール化することでサンプルごとの `% 12` 剰余演算を除去する。これにより、非無音信号における BS.1770 LUFS および True Peak の計算結果を既存実装とビット一致または `1e-6` 以内に保ち、ヒープ割り当て 0 回を維持する。

### 2. 波形の GPU `quad` 描画化（`crates/voxid-gui/src/app.rs`）

`paint_waveform_canvas` から `l_points` / `r_points` の `Vec` 構築および `PathBuilder::fill()` / `PathBuilder::stroke()`（`fill_l`, `stroke_l`, `fill_r`, `stroke_r`）と `window.paint_path` の呼び出しを削除する。代わりに、バケットごとの `window.paint_quad(quad(...))` による半透明エンベロープ縦帯と RMS コア縦帯に加え、各バケットのピーク先端（2 px 高のピークキャップ `quad` および隣接バケット間の段差を結ぶブリッジ縦 `quad`）を `window.paint_quad` で描画する。`render_vertical_stereo_meters` はすでに `paint_quad` のみを使用しているため変更しない。

## 実装しないこと

- 48,000 Hz 以外のサンプルレート対応や BS.1770-4 係数自体の変更。
- GPU シェーダーの独自実装や GPUI ライブラリ側の `path_winding::Binner` 改修。
- `render_vertical_stereo_meters` の描画方式変更（すでに `paint_quad` 化済みのため）。

## 型とデータ構造

[crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs) の `TruePeakDetector` の内部配列を以下のように変更する。公開型 `LevelMeter`、`LevelFrame`、`WaveformBucket` のシグネチャは変更しない。

```rust
#[derive(Debug, Clone, Copy)]
struct TruePeakDetector {
    history: [f32; 24],
    position: usize,
    bucket_max: f32,
}
```

`ChannelMeterState` にはフィルタ状態および FIR 履歴が整定済みかを判定するヘルパーメソッド（`is_settled(&self) -> bool` 等）を追加し、無音ブロック入力時に `skip_silent_frames(&mut self, count: usize)` 相当で状態を維持したままバケット境界を進める。

## 不変条件

- `I1`: 非無音信号（正弦波、インパルス、ステップ、クリップを含む任意の有限信号）に対して、`LevelMeter` が生成する各 `LevelFrame` の `peak_linear`、`rms_linear`、`true_peak_dbtp`、`lufs_momentary`、`lufs_short_term` はベースライン実装と `1e-6` 以内で一致し、`seq` と `clipped` は厳密に一致する。
- `I2`: 状態が整定した無音・極小ブロック（全サンプルの絶対値 `<= 1e-7`）を `process_frames` または `process_interleaved` へ渡した場合も、ヒープ割り当てを行わず（0 alloc）、480 フレームごとの `LevelFrame` 発行回数と `seq` 増分は通常経路と同一であり、有音ブロック再開後の追従誤差は `1e-6` 以内である。
- `I3`: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `paint_waveform_canvas` は `PathBuilder` および `window.paint_path` を使用せず、`window.paint_quad` のみで波形エンベロープ・RMS コア・ピークキャップを描画し、`render_vertical_stereo_meters` も `window.paint_quad` のみを維持する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空スライス（`&[]`）を `process_frames` に渡す | `emit` は呼ばれず状態・`seq` は変化しない | `I1, I2` |
| 1 フレームのみ（非無音）を `process_frames` に渡す | `emit` は呼ばれず、`frames_in_bucket` が 1 進む | `I1` |
| 480 フレームの非無音信号（1 バケットちょうど） | `LevelFrame` が 1 回発行され、True Peak / LUFS がベースラインと `1e-6` 以内で一致する | `I1` |
| 480 フレームの完全無音（`0.0`）または `1e-8` 信号（整定後） | 高速パスを通り、ヒープ割り当て 0 回で `LevelFrame` が 1 回発行され、`seq` が 1 進む | `I2` |
| 無音高速パス直後に 481 フレームの有音信号（1 バケット＋1 あふれ） | 1 バケット目が `1e-6` 以内で一致して発行され、残り 1 フレームが次バケットへ繰り越される | `I1, I2` |
| `paint_waveform_canvas` に空または複数バケットの波形データを渡す | `PathBuilder` / `paint_path` を呼ばず `paint_quad` のみで描画完了する | `I3` |

## 受けいれ条件

- `A1` (`adr0034_a1_non_silent_metering_matches_baseline`): 複数の非無音テスト信号（正弦波、矩形波、過渡インパルス、無音→有音遷移）に対し、`TruePeakDetector` 二重バッファ化および無音高速パス導入後の `LevelMeter` 出力がベースライン計算と `1e-6` 以内で一致することが検証される。
- `A2` (`adr0034_a2_silence_fast_path_zero_alloc_and_bucket_cadence`): 無音ブロック入力時に無音高速パスが動作し、ヒープ割り当て 0 回で 480 フレーム単位の `LevelFrame` 発行および `seq` 単調増加が維持されることが検証される。
- `A3` (`adr0034_a3_waveform_canvas_uses_paint_quad_without_path_builder`): `paint_waveform_canvas` が `PathBuilder` および `paint_path` を使用せず `window.paint_quad` で波形を描画すること、および `render_vertical_stereo_meters` が `paint_quad` を維持することが検証される。

## テスト設計

- `adr0034_i1_a1_non_silent_metering_equivalence`: 48 kHz ステレオの非無音信号および有音・無音混合信号を `LevelMeter` に投入し、既存の 12 スロット剰余版と同一の `LevelFrame`（`peak_linear`, `rms_linear`, `true_peak_dbtp`, `lufs_momentary`, `lufs_short_term` が `1e-6` 以内、`seq`, `clipped` が厳密一致）を得ることを検証する（`I1`, `A1`）。
- `adr0034_i2_a2_silence_fast_path_zero_alloc`: 無音ブロック（`0.0` および `<= 1e-7`）を連続投入した際、`LevelFrame` が 480 フレームごとに発行され、直後の有音信号でも誤差 `1e-6` 以内で復帰し、処理中にヒープ割り当てが発生しないことを検証する（`I2`, `A2`）。
- `adr0034_i3_a3_paint_waveform_canvas_uses_paint_quad`: `paint_waveform_canvas` の実装および描画経路が `PathBuilder` / `paint_path` を呼ばず `window.paint_quad` のみを用いることを検証する（`I3`, `A3`）。

## トレードオフ

波形のピーク輪郭を `PathBuilder::stroke(px(1.8))` の連続折れ線からバケット単位の 2 px ピークキャップおよび段差ブリッジ `quad` に置き換えることで、斜め線のアンチエイリアスは階段状の縦横矩形近似になる。しかし、30 fps で連続更新される波形タイムラインでは 1 バケット幅が数ピクセル程度であり、視認性を損なわずに GPUI の CPU パスラスタイズ負荷（`Binner` / `BoundsTree`）を排除できる利点が大きい。

また、メータリングの無音高速パスではブロック先頭で無音判定（最大振幅チェック）を行うため、有音ブロックに対してはサンプル走査分の微小な前処理が増えるが、12 タップ×4 相の FIR 積和と 2 段 Biquad を無音時に丸ごと省略できるため、無音チャネルやアイドル区間を含む実運用全体の CPU 削減効果が上回る。

## 参考文献

- [2026-12-18-release-cpu-hotspot-profiling.md](../research/2026-12-18-release-cpu-hotspot-profiling.md): `voxid-gui` リリースビルドの `sample` 性能調査記録
