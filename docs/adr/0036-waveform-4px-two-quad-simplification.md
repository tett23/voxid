# ADR 0036: 波形の 4 px 列集約と 2 quad 描画への簡素化

Status: superseded [{"part":"I1, I2","by":["docs/adr/0165-high-resolution-waveform-zoom-and-detail.md"],"kind":"replace"}]

## 文脈

[ADR 0035](./0035-waveform-column-decimation-and-true-peak-threshold.md) 適用後の `voxid-gui` リリースビルド（PID `44569`、コミット `21f658f`）を `sample 44569 2` で計測したところ、アクティブサンプル 49 件のうち 41 件が GPUI の `BoundsTree::insert`・`paint_quad`・`Scene` 挿入に集中していた（[2026-12-18-post-adr0035-cpu-measurement.md](../research/2026-12-18-post-adr0035-cpu-measurement.md)）。

しかし、`ADR 0035` の `WAVEFORM_COLUMN_STEP_PX = 2.5` と列あたり最大 8 個の `quad` 描画（L/R のピーク帯・RMS コア・2 px ピークキャップ・隣接段差ブリッジ）では、ウィンドウ幅 750 px に対して最大 300 列・約 2,400 個の `quad` が毎フレーム `BoundsTree` へ投入される。

そのため、本 ADR は `ADR 0035` の `2.5 px` 列幅と多段 `quad` 描画を置き換え、列幅を `4.0 px` へ広げるとともに列あたり L/R 各 1 個（計 2 個）の `quad` 描画へ簡素化する。

なお、プレビュー実機確認では、`top -l 2 -s 1 -pid 58477` によりリリースビルドの定常負荷が `2.6% CPU`・メモリ `62M` であることを確認した。

## 調査した事項

現在の `.worktrees/adr-proposals`（`main` マージ後）における [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) と [crates/voxid-gui/tests/adr0035_waveform_decimation.rs](../../crates/voxid-gui/tests/adr0035_waveform_decimation.rs) を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6212) の `WAVEFORM_COLUMN_STEP_PX` は `2.5` であり、`paint_waveform_canvas`（6274 行目以降）は列ごとにピーク帯（L/R）・RMS コア（L/R）・2 px ピークキャップ（L/R）・段差ブリッジ（L/R）の最大 8 個の `window.paint_quad` を実行している。
- 同ファイル 56 行目と 58 行目の `WAVE_RMS_L`（`0x0284c7`）および `WAVE_RMS_R`（`0x059669`）は、`paint_waveform_canvas` 内の RMS コア描画（6370 行目・6393 行目）以外から参照されていない。
- [crates/voxid-gui/tests/adr0035_waveform_decimation.rs](../../crates/voxid-gui/tests/adr0035_waveform_decimation.rs#L60-L83) の `adr0035_i1_a1_column_decimation_bounds_and_peak_preservation` は、幅 `750.0` に対して `waveform_max_columns(750.0, WAVEFORM_COLUMN_STEP_PX) == 300` と `cols_dense.len() == 300` を期待している。

## 実装すること

本 ADR では、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) と関連テストに対して以下 3 点を実装する。

1. `WAVEFORM_COLUMN_STEP_PX` を `2.5` から `4.0` へ引き上げ、750 px 幅での最大列数を `300` から `188`（`(750.0 / 4.0).ceil()`）へ削減する。
2. `paint_waveform_canvas` の列ループで描くプリミティブを、L チャンネルの `quad` 1 個と R チャンネルの `quad` 1 個（列あたり計 2 個）のみへ簡素化し、RMS コア・ピークキャップ・隣接段差ブリッジの描画と未使用となる `WAVE_RMS_L`・`WAVE_RMS_R` 定数を削除する。
3. [crates/voxid-gui/tests/adr0035_waveform_decimation.rs](../../crates/voxid-gui/tests/adr0035_waveform_decimation.rs) の `adr0035_i1_a1_column_decimation_bounds_and_peak_preservation` を更新し、`waveform_max_columns(750.0, WAVEFORM_COLUMN_STEP_PX) == 188`（および `cols_dense.len() == 188`）を検証するように合わせる。

## 実装しないこと

- `decimate_waveform_buckets` および `waveform_max_columns` の集約アルゴリズムとシグネチャの変更。
- `ADR 0035` の非波形タブ時 `cx.notify()` スキップ（`I2` / `A2`）および True Peak FIR しきい値ゲート（`I3` / `A3`）の変更。
- 波形グリッド線や中央 L/R 区切り線の描画仕様の変更。

## 型とデータ構造

公開型 `DecimatedWaveformColumn` と公開関数 `waveform_max_columns`・`decimate_waveform_buckets` のシグネチャは変更しない。一方、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) から `WAVE_RMS_L` と `WAVE_RMS_R` 定数を削除し、`WAVEFORM_COLUMN_STEP_PX` の値を `4.0` に更新する。

## 不変条件

- `I1`: `WAVEFORM_COLUMN_STEP_PX` は `4.0` であり、任意の非空バケット列およびキャンバス幅 `w > 1.0` に対して `waveform_max_columns(w, WAVEFORM_COLUMN_STEP_PX)` は `(w / 4.0).ceil()`（`w = 750.0` で `188`）を返し、全バケットの最大 `peak_l_linear`・`peak_r_linear` が列集約結果に保存される。
- `I2`: `paint_waveform_canvas` は列ループ内で L チャンネル 1 個と R チャンネル 1 個の計 2 個の `window.paint_quad` のみを呼び出し、コードベース内に `WAVE_RMS_L` および `WAVE_RMS_R` を残さない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空のバケット列（`&[]`）または幅 `w <= 1.0` | `waveform_max_columns` および `decimate_waveform_buckets` が `0` 列を返しパニックしない | `I1` |
| 幅 `w = 750.0`、`WAVEFORM_COLUMN_STEP_PX = 4.0` | `waveform_max_columns(750.0, WAVEFORM_COLUMN_STEP_PX)` が `188` を返す | `I1` |
| 幅 `w = 750.0` に `3000` バケットを渡す | 出力列数が `188` 以下となり、最大 `peak_l_linear`・`peak_r_linear` が欠落しない | `I1` |
| `crates/voxid-gui/src/app.rs` の `paint_waveform_canvas` | 列ループ内の `window.paint_quad` 呼び出しが L/R 各 1 回（計 2 回）で、`WAVE_RMS_L`・`WAVE_RMS_R` が存在しない | `I2` |

## 受けいれ条件

- `A1` (`adr0036_a1_four_px_column_step_caps_columns_at_188`): `WAVEFORM_COLUMN_STEP_PX == 4.0` により幅 `750.0` px で `waveform_max_columns(750.0, WAVEFORM_COLUMN_STEP_PX) == 188` となり、過密入力の最大ピーク値が保存されることが検証される。
- `A2` (`adr0036_a2_two_quads_per_column_without_rms_constants`): `paint_waveform_canvas` が列あたり L/R 各 1 個（計 2 個）の `quad` のみを描画し、`WAVE_RMS_L`・`WAVE_RMS_R` が削除されていることが検証される。

## テスト設計

- `adr0035_i1_a1_column_decimation_bounds_and_peak_preservation`: 既存テストを更新し、`waveform_max_columns(750.0, WAVEFORM_COLUMN_STEP_PX) == 188` および `cols_dense.len() == 188`、ならびに最大ピーク保存を検証する（`I1`, `A1`）。
- `adr0036_i1_a1_four_px_step_and_peak_preservation`: `WAVEFORM_COLUMN_STEP_PX == 4.0`、空入力・境界幅 `w <= 1.0`、幅 `750.0` での列数上限 `188`、および最大ピーク保存を検証する（`I1`, `A1`）。
- `adr0036_i2_a2_two_quad_canvas_and_no_rms_constants`: `crates/voxid-gui/src/app.rs` の `paint_waveform_canvas` 列ループ内の `window.paint_quad` 呼び出し数が 2 回であることと、`WAVE_RMS_L`・`WAVE_RMS_R` が存在しないことを検証する（`I2`, `A2`）。

## トレードオフ

列幅を `2.5 px` から `4.0 px` へ広げ、RMS コア・ピークキャップ・段差ブリッジの 6 個の `quad` を省くことで、波形の細かな段差表現や RMS 帯の重ね描きは無くなる。しかし、1 フレームあたりの波形 `quad` 数は `300 × 8 = 2,400` 個から `188 × 2 = 376` 個へと約 6 分の 1 に減少し、GPUI の `BoundsTree` 挿入負荷を大幅に抑えつつピーク包絡線の視認性を維持できる。

## 参考文献

- [2026-12-18-post-adr0035-cpu-measurement.md](../research/2026-12-18-post-adr0035-cpu-measurement.md): [ADR 0035](0035-waveform-column-decimation-and-true-peak-threshold.md) 適用後の CPU 使用率・プロファイラ実測調査
- [ADR 0035](./0035-waveform-column-decimation-and-true-peak-threshold.md): 波形の列間引き描画と True Peak FIR しきい値ゲート
