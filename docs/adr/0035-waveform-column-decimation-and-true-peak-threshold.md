# ADR 0035: 波形の列間引き描画と True Peak FIR しきい値ゲート

Status: superseded-pending [{"part":"I1","by":["docs/adr/0165-high-resolution-waveform-zoom-and-detail.md"],"kind":"replace"}]

## 文脈

[ADR 0034](./0034-metering-silence-skip-and-waveform-quad-rendering.md) 適用後の `voxid-gui` リリースビルド（PID `79008`、コミット `ce6a9b6`）を実機オーディオ稼働中に `sample 79008 2` で計測したところ、CPU 使用率は `9.7%` であり、目標である `5%` 程度以下に向けて残存ホットスポットが 2 箇所に集中していた（[2026-12-18-cpu-5pct-target-analysis.md](../research/2026-12-18-cpu-5pct-target-analysis.md)）。

第 1 のホットスポットは GPUI のシーン構築処理であり、`BoundsTree::insert`（14 サンプル）、`Window::paint_quad`（9 サンプル）、`Scene::try_insert_primitive`（8 サンプル）、`Primitive::clipped_bounds`（5 サンプル）の計 36 サンプルを占めた。[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `paint_waveform_canvas` は表示バケットを 1 件ずつ個別の `quad` 群として投入するため、1 フレームあたり数千個のプリミティブが `BoundsTree` に挿入されている。さらに、波形タブ以外のタブを表示している間も波形更新のたびに `cx.notify()` が発火し、不要な再描画を引き起こしている。

第 2 のホットスポットは [crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs) の `ChannelMeterState::process_sample` であり、25 サンプルを占めた。`ADR 0034` の無音しきい値（`1e-7` = -140 dBFS）では実機マイクの環境ノイズ（-70〜-40 dBFS）で高速パスに入らず、ピークが -12 dBFS 未満の区間でも全サンプルに対して 4×12 タップの True Peak FIR オーバーサンプリングが実行され続けている。

これら 2 箇所の残存 CPU 負荷を削減するため、波形キャンバスの画面列単位への間引き集約と非波形タブ時の再描画スキップ、および True Peak FIR の振幅しきい値ゲートを導入する。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `paint_waveform_canvas`（6207 行目以降）は `buckets.iter().enumerate()` で全バケットを走査し、バケットごとに半透明ピーク帯・RMS コア・2 px ピークキャップ・隣接段差ブリッジの `window.paint_quad` を実行している。
- 同ファイルの `tick_ui`（507〜520 行目）は `tick_waveform`（738〜798 行目）の戻り値をそのまま `dirty` に合算し、`cx.spawn` 内の 33 ms 周期ループ（301〜316 行目）で `dirty == true` のとき `cx.notify()` を呼んでいる。`tick_waveform` は `drain_waveform_ring` や `self.consumer.pop()` による波形履歴の更新と再描画要求の判定を兼ねている。
- [crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs) の `LevelMeter::process_frames`（368〜382 行目）は、無音高速パスに該当しないブロックをすべて `push_frame` 経由で `ChannelMeterState::process_sample`（255〜267 行目）へ渡し、K-weighting 2 段 Biquad と `TruePeakDetector::process_sample`（184〜205 行目）を無条件に実行している。

## 実装すること

本 ADR では、以下 2 点を実装する。

### 1. 波形の画面列単位への間引き集約と非波形タブ時の通知スキップ（`crates/voxid-gui/src/app.rs`）

`paint_waveform_canvas` において、描画幅 `w` に対して `step_px`（`2.5..=3.0` px、例として `2.5` px）から最大列数 `max_cols = (w / step_px).ceil()` を算出し、可視バケットを画面列ビンへ集約する。各列ビン内では対象バケット群の `min` / `max`（振幅の最大ピークおよび最大 RMS 値）を取って 1 列分のエンベロープ・RMS コア・ピークキャップ・ブリッジのみを `window.paint_quad` で描画し、ピーク視認性を保ったまま 1 フレームあたりの `paint_quad` プリミティブ数を約 5〜10 分の 1 に削減する。

また、`tick_ui`（または周期ティック処理）において、`self.state.center_tab != CenterTab::Waveforms` のときは波形更新のみを理由とする `cx.notify()` をスキップする。この間も `tick_waveform` 内の `drain_waveform_ring` および `self.consumer.pop()` による波形履歴への蓄積は継続し、波形タブへ切り替えた直後に最新の波形履歴が表示されるようにする。

### 2. True Peak FIR しきい値ゲート（`crates/voxid/src/metering/mod.rs`）

`LevelMeter::process_frames`（および `process_interleaved` 経由の呼び出し）において、入力ブロックの全サンプルの絶対値最大値（ブロックピーク）が `0.25`（-12 dBFS）未満である場合は、4×12 タップの True Peak FIR オーバーサンプリング（`TruePeakDetector::process_sample`）をスキップし、`sample_peak`（`bucket_peak`）をそのまま True Peak 値として採用する。ブロックピークが `0.25` 以上へ遷移した際は、前回の低振幅区間で残った古い FIR 遅延線による誤差を防ぐため、FIR 履歴をゼロリセットするか遷移直前の末尾 12 サンプルのみを FIR へ供給したうえで通常演算を再開する。

このしきい値ゲート適用中も、`bucket_peak`、`bucket_sum_squares`（RMS）、および K-weighting 2 段 Biquad（`k_stage1`・`k_stage2` による LUFS 計測）は全サンプルに対して正確に実行し、ヒープ割り当て 0 回を維持する。

## 実装しないこと

- 波形データのリングバッファ容量や `Timebase` のバケット粒度（480 フレーム単位）自体の変更。
- K-weighting Biquad による LUFS 計算および RMS 計算の近似・間引き。
- `TRUE_PEAK_FIR_48K` 係数や 4× オーバーサンプリング倍率の変更。

## 型とデータ構造

公開型 `LevelMeter`、`LevelFrame`、`WaveformBucket` のシグネチャは変更しない。[crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs) にはしきい値定数（`TRUE_PEAK_GATE_LINEAR: f32 = 0.25`）とブロックピーク判定および末尾 12 サンプルのプライミング／リセット用ヘルパーを追加する。

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `paint_waveform_canvas` には、バケットスライスと `step_px`（`2.5..=3.0`）から列単位の集約値（`peak_l_linear`, `rms_l_linear`, `peak_r_linear`, `rms_r_linear` の列内最大値と描画位置）を算出する純粋関数ヘルパーを切り出し、単体テストから直接検証できるようにする。

## 不変条件

- `I1`: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の列間引き集約は、任意の非空バケット列およびキャンバス幅 `w > 1.0` に対して、生成される列数が `(w / step_px).ceil()`（`step_px` は `2.5..=3.0`）以下であり、全バケットの最大 `peak_l_linear` / `peak_r_linear` がいずれかの列のピーク値として保存される。
- `I2`: `self.state.center_tab != CenterTab::Waveforms` の状態で波形バケットのみが到着した周期ティックでは、`histories` への `drain_waveform_ring` / 履歴蓄積は行われつつ、`tick_ui` は波形更新のみを理由に `true`（`cx.notify()` 発火）を返さない。
- `I3`: [crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs) の `LevelMeter` は、ブロックピーク `< 0.25` の区間でも `rms_linear`、`lufs_momentary`、`lufs_short_term`、および `peak_linear` をベースラインと `1e-6` 以内で一致させ、ブロックピーク `>= 0.25` の区間では `true_peak_dbtp` もベースラインと `1e-6` 以内で一致し、全経路でヒープ割り当てを行わない（0 alloc）。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空のバケット列（`&[]`）または幅 `w <= 1.0` を列集約へ渡す | 出力列数は `0` となりパニックしない | `I1` |
| バケット数 `1` の入力を列集約へ渡す | 出力列数は `1` で、元バケットのピーク・RMS と一致する | `I1` |
| 幅 `w = 750.0`、`step_px = 2.5` に `3000` バケット（10 倍過密）を渡す | 出力列数は `<= 300`（`ceil(750.0 / 2.5)`）となり、最大ピーク値が欠落しない | `I1` |
| `center_tab != CenterTab::Waveforms` で波形リングに 1 件投入して `tick_ui` を呼ぶ | `histories` にバケットが蓄積され、`tick_ui` は `false` を返す | `I2` |
| ブロックピーク `0.1`（`< 0.25`）の 480 フレームを `LevelMeter` に渡す | `true_peak_dbtp` は `sample_peak` 基準となり、`rms_linear` と LUFS はベースラインと `1e-6` 以内で一致し 0 alloc | `I3` |
| `< 0.25` ブロックの直後に `>= 0.25`（例: `0.5`）の 480 フレームを渡す | 履歴リセットまたは末尾 12 サンプル供給により遷移直後から `true_peak_dbtp` がベースラインと `1e-6` 以内で一致する | `I3` |

## 受けいれ条件

- `A1` (`adr0035_a1_waveform_column_decimation_preserves_peaks_and_caps_quads`): `paint_waveform_canvas` の列間引き集約により列数が `(w / step_px).ceil()`（`step_px` ∈ `2.5..=3.0`）以下に抑えられ、列内最大ピークが保存されることが検証される。
- `A2` (`adr0035_a2_non_waveform_tab_skips_notify_while_draining_history`): `center_tab != CenterTab::Waveforms` 時に波形のみ更新されたティックで `cx.notify()` 用フラグが `false` になりつつ、波形履歴のドレインと蓄積が継続することが検証される。
- `A3` (`adr0035_a3_true_peak_threshold_gate_preserves_lufs_rms_and_high_level_tp`): ピーク `< 0.25` 区間で True Peak FIR がスキップされても LUFS・RMS がベースラインと `1e-6` 以内で一致し、`>= 0.25` への遷移後も True Peak が `1e-6` 以内で一致し、全経路が 0 alloc であることが検証される。

## テスト設計

- `adr0035_i1_a1_column_decimation_bounds_and_peak_preservation`: 空・1 バケット・過密（3000 バケット / 幅 750 px）の入力に対して列数が `(w / step_px).ceil()` 以下であり、全バケットの最大ピークが欠落しないことを検証する（`I1`, `A1`）。
- `adr0035_i2_a2_non_waveform_tab_drains_without_notify`: `CenterTab::Waveforms` 以外のタブ選択状態で波形バケットを投入して `tick_ui` を呼び出し、`tick_ui() == false` かつ `histories` にバケットが追加されることを検証する（`I2`, `A2`）。
- `adr0035_i3_a3_true_peak_gate_below_and_above_threshold`: ピーク `< 0.25` 信号と `>= 0.25` 信号、および両者の連続遷移を `LevelMeter` に投入し、LUFS・RMS・高振幅 True Peak の一致（`1e-6` 以内）とヒープ割り当て 0 回を検証する（`I3`, `A3`）。

## トレードオフ

波形キャンバスを `step_px`（`2.5..=3.0` px）単位の列へ集約することで、時間軸解像度は 1 列あたり数ピクセル単位に丸められるが、画面上そもそも 1 px 未満の幅に重なっていたバケット群を 1 個の `quad` 群へ統合するため視認可能なピーク形状は保たれ、GPUI の `BoundsTree` 負荷を大幅に削減できる。

また、ピーク `< 0.25`（-12 dBFS 未満）の信号で True Peak FIR を省略すると、-12 dBFS 未満の区間ではサンプル間ピーク（最大数 dB 程度の差）が `sample_peak` に置き換わる。しかし、クリッピング監視やマスタリング上の True Peak 管理が重要になるのは主に -12 dBFS 以上の高レベル信号であり、低レベルな環境ノイズや通常会話区間での 4×12 FIR 負荷を排除できる利点が大きい。

## 参考文献

- [2026-12-18-cpu-5pct-target-analysis.md](../research/2026-12-18-cpu-5pct-target-analysis.md): リリースビルド 9.7% → 5% 以下削減に向けた詳細ホットスポット調査
- [ADR 0034](./0034-metering-silence-skip-and-waveform-quad-rendering.md): メータリング無音スキップ・FIR 最適化と波形の GPU quad 描画
