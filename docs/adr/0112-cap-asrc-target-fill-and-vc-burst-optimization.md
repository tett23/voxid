# ADR 0112: ASRC 目標滞留量の上限キャップおよび Buf = 512 時 VoiceConversion バースト負荷最適化

Status: proposed

## 文脈

[ADR 0108](0108-latency-reduction-and-dsp-bottleneck-optimization.md) の実装により、非ダイレクト入力の ASRC 目標滞留量 `target_fill_frames` は `2 * block_frames` から `1 * block_frames` へ半減し、`VoiceConversionProcessor` の無音および無変換バイパス、YIN 間引き、ならびに実数半サイズ FFT が導入された。
しかし、2026 年 12 月 18 日の `Buf = 512` 遅延およびプロファイラ計測調査（[Buf = 512 時の遅延内訳およびプロファイラ負荷計測レポート](../research/2026-12-18-buf-512-latency-measurement.md)）により、`block_frames = 512`（`48,000 Hz`、1 ブロック予算 `10,666,667 ns`）以上の大ブロック設定では 2 つの構造的課題が残ることが明らかになった。

第一に、`AsrcConfig::for_block_frames` が `block_frames` に比例して `target_fill_frames` を増やすため、`Buf = 512` 設定時の非ダイレクト入力では `ADR 0108` 適用後も `512 frames`（`10.67 ms`）の ASRC 滞留遅延が発生し、`1024 frames` 設定では `21.33 ms` まで膨張する。
第二に、`VoiceConversionProcessor` は `48,000 Hz` 時に `hop_size = 128` 固定で動作するため、`Buf = 512` では 1 コールバック内で `process_hop` が 4 回連続実行される。
[ロードマップ](../roadmap.md)の `v1.0.0-rc.4` で予定している SIMD 化を待たずとも、残存する三角関数、超越関数、YIN 差分計算および剰余演算のボトルネックを解消すれば、`Buf = 512` の 4 ホップ集中バースト時にもオーバーランを抑止できる。

そのため、本 ADR では `AsrcConfig::for_block_frames` への目標滞留量上限キャップの導入と、`VoiceConversionProcessor` のバースト負荷削減に関する設計および不変条件を定める。

## 調査した事項

基準リビジョン `main`（`36073d4`）の `crates/voxid/src/capture.rs` および `crates/voxid/src/engine/voice_conversion.rs` を確認し、以下の事実を確かめた。

### ASRC の目標滞留量設定

`crates/voxid/src/capture.rs` の `AsrcConfig::for_block_frames`（47 行目から 49 行目）は、`Self::for_block_frames_with_multiplier(block_frames, ring_capacity_frames, 1)` を呼び出している。
`for_block_frames_with_multiplier`（53 行目から 77 行目）は、`target_fill_frames = block.saturating_mul(mult).clamp(min_target, max_target)`（`max_target = cap / 2`）および `high_watermark_frames = target_fill_frames.saturating_add(block).clamp(target_fill_frames, cap)` を計算する。
また、`crates/voxid/src/io.rs` の `build_asrc_slot_configs`（18 行目から 32 行目）は、`ring_capacity = block_frames * 16` として `AsrcConfig::for_block_frames(block_frames, ring_capacity)` を呼んでいる。

したがって、`block_frames = 512` のとき `ring_capacity = 8192` となり、`target_fill_frames` に上限がないため `512 frames`（`48,000 Hz` 時 `10.67 ms`）、`high_watermark_frames = 1024 frames`（`21.33 ms`）が設定される。
[Buf = 512 時の遅延内訳レポート](../research/2026-12-18-buf-512-latency-measurement.md)でも、この `block_frames` 比例による過剰滞留が指摘されている。

### VoiceConversionProcessor の残存ボトルネック

`crates/voxid/src/engine/voice_conversion.rs` の `VoiceConversionProcessor` には、`ADR 0108` の最適化適用後も次の 5 つの負荷要因が残っている。
なお、`Buf = 512`（`48,000 Hz`）の 1 ブロックでは `process_hop`（499 行目から 817 行目）が 4 回実行され、`YIN_HOP_INTERVAL = 4`（21 行目）によりそのうち 1 回で YIN が必ず実行される。

1. **ケプストラムリフタリングの毎ホップ `cos` 呼び出し**:
   `process_hop` の 648 行目から 654 行目は、`for q in 0..=lifter`（`lifter` は `16` から `fft_n / 4 = 128`）の各反復で `(PI * q as f32 / lifter as f32).cos()` を直接呼び出している。
2. **スペクトルチルトおよび LPF 係数の毎回再計算**:
   `process_hop` の 728 行目から 734 行目は、`spectral_tilt_db` が非ゼロのとき毎ホップ全 `half_bins`（`257` ビン）で `(freq / 1000.0).log2()` と `10.0_f32.powf(gain_db / 20.0)` を再計算している。
   また、`process_block`（452 行目）は毎ブロック `yin_lpf_alpha(self.sample_rate_hz)` を呼んで `exp()` を計算している。
3. **冗長なバッファ初期化および不要な対数計算**:
   `process_hop` の 709 行目と 710 行目は `self.out_mag.fill(0.0)` と `self.out_phase.fill(0.0)` を実行しているが、直後の 717 行目から 753 行目の `for k in 0..half_bins` ループで全要素が上書きされる。
   さらに 599 行目は、`need_envelope` が偽（ピッチシフト量とフォルマントシフト量がともに実効 `0`）のホップでも `self.env_log[k] = (mag + 1e-6).ln()` を全ビンで計算している。
4. **分岐を含む位相ラッピングと剰余演算付きリングアクセス**:
   `wrap_phase`（1070 行目から 1078 行目）は `while phase > PI` と `while phase < -PI` のループを用いており、位相差が大きいときに複数回の分岐が発生する。
   また、`process_block`（470 行目）と `process_hop`（511 行目、549 行目、813 行目）は、2 の冪である `fft_n`（`512` または `1024`）に対して `% fft_n` の剰余演算でリング添字を計算している。
5. **YIN 差分関数の直接二重ループ**:
   `estimate_yin_f0_with_scratch`（996 行目から 1009 行目）は、`tau = 1..=upper_lag`（`48,000 Hz` 時 `yin_decim = 2`、`yin_sr = 24,000 Hz`、`upper_lag = 511`）と `half = 512` の二重ループで `511 * 512` 回の積和演算を 1 ホップ内で実行している。
   あわせて 972 行目から 975 行目のエネルギー計算で `ring` を 1 回走査し、987 行目から 989 行目で `linear` へコピーした後に再度走査している。

## 実装すること

本 ADR では、次の 2 項目を実装する。

### 1. ASRC 目標滞留量の上限キャップ

`crates/voxid/src/capture.rs` に既定目標滞留量の上限定数 `DEFAULT_MAX_TARGET_FILL_FRAMES: usize = 256`（`48,000 Hz` 時 `5.33 ms`）を定義する。
`AsrcConfig::for_block_frames(block_frames, ring_capacity_frames)` は、基準目標量を `block_frames.max(1).min(DEFAULT_MAX_TARGET_FILL_FRAMES)` とし、リング容量の半分 `ring_capacity_frames.max(2) / 2` でクランプした値を `target_fill_frames` に設定する。
`high_watermark_frames` は従来どおり `target_fill_frames.saturating_add(block_frames.max(1)).clamp(target_fill_frames, ring_capacity_frames.max(2))` とする。

これにより、`block_frames = 512`（`ring_capacity_frames = 8192`）では `target_fill_frames = 256`（`5.33 ms`）および `high_watermark_frames = 768`（`16.00 ms`）となり、`Buf = 512` 時の ASRC 滞留遅延が [ADR 0108](0108-latency-reduction-and-dsp-bottleneck-optimization.md) 比でさらに半減する。
一方、`block_frames <= 256`（`128` および `256`）では従来どおり `target_fill_frames == block_frames` を維持する。
高ジッタ環境向けの明示的オーバーライド手段である `AsrcConfig::for_block_frames_with_multiplier` および `AsrcConfig::with_target_fill_frames` は、既存の挙動を維持し `256` 上限を強制しない。

本変更は [ADR 0108](0108-latency-reduction-and-dsp-bottleneck-optimization.md) の不変条件 `I1`（「`ring_capacity_frames >= 2 * block_frames` のとき `target_fill_frames == block_frames`」）を `block_frames > 256` の範囲で更新するため、該当テストの名称および期待値を本 ADR の不変条件に合わせて更新する。

### 2. VoiceConversionStft のバースト負荷削減（ゼロアロケーション維持）

`crates/voxid/src/engine/voice_conversion.rs` の `VoiceConversionProcessor` に対し、オーディオスレッドでのヒープアロケーション `0` 回およびロックフリーを維持したまま、以下の 5 つの最適化を実装する。

1. **冗長な初期化と不要な対数計算の削除**:
   `process_hop` 内の不要な `out_mag.fill(0.0)` と `out_phase.fill(0.0)` を削除する。
   また、`need_envelope` が偽のときは 590 行目から 600 行目のループ内で `env_log[k]` の `.ln()` 計算を実行しない。
2. **スペクトルチルトおよび LPF 係数の事前計算キャッシュ**:
   `VoiceConversionProcessor` に `yin_lpf_alpha: f32` フィールドを追加して `new` 時に 1 回だけ計算する。
   また、`tilt_gain_buf: Vec<f32>`（長さ `half_bins`）と `cached_tilt_db: f32` を事前確保し、`recompute_effective_params` で `spectral_tilt_db` が変化したときのみ `tilt_gain_buf` を更新し、`process_hop` 内では配列参照のみを行う。
3. **ケプストラムリフタリングの回転漸化式化**:
   `for q in 0..=lifter` ループの `(PI * q as f32 / lifter as f32).cos()` を、事前計算したステップ角の回転漸化式（`cos` と `sin` の複素乗算更新）へ置き換え、ホップ内の `cos` 呼び出しを `lifter` 回から `1` 回（または事前計算テーブル参照により `0` 回）へ削減する。
4. **分岐なし位相ラッピングとリングバッファの連続スライス化**:
   `wrap_phase` を `phase - TAU * (phase * (1.0 / TAU)).round()` の分岐なし計算へ置き換える。
   `process_block` のリング更新添字をビットマスク `& (fft_n - 1)` 化し、`process_hop` の `in_ring` 読み出しと `ola_ring` 加算（無変換バイパス時を含む）を `ring_pos..fft_n` と `0..ring_pos` の 2 区間連続スライスループへ変更して `% fft_n` 剰余演算を排除する。
5. **YIN 差分関数の高速化**:
   `VoiceConversionProcessor` に YIN 用の事前確保スクラッチバッファを追加し、`estimate_yin_f0_with_scratch` において `tau` ごとの二重ループ積和を、FFT ベースの自己相関またはスライディング累積エネルギーを用いた計算（あるいは `min_lag..=upper_lag` 外の差分積和の省略とアンロールしやすい連続積和）へ最適化する。
   これにより、`Buf = 512` 時に 4 ホップに 1 回発火する YIN 計算のスパイクを抑え、`48,000 Hz`、`512 frames`、10,000 ブロックの複合 DSP ベンチマーク（`NoiseSuppressor + Equalizer + VoiceConversion + Compressor + Limiter`）において `CompiledAudioGraph::process_block` のオーバーランを `0` 回（または `p99` がブロック予算 `10,666,667 ns` に対して十分な余裕を持つ水準）へ引き下げる。

## 実装しないこと

- ARM64 NEON や x86_64 AVX2 などの明示的 SIMD 組み込み関数およびインラインアセンブリの導入は、[ロードマップ](../roadmap.md)の `v1.0.0-rc.4` で扱うため本 ADR では実装しない。
- `VoiceConversionProcessor` の `fft_size`（`48,000 Hz` 以下で `512`）および `hop_size`（`128`）の縮小はアルゴリズム遅延や音質特性が変わるため、本 ADR では変更しない。
- `AsrcConfig::for_block_frames_with_multiplier` および `AsrcConfig::with_target_fill_frames` に対する強制的な `256` 上限キャップは、高ジッタ環境向けの手動設定を阻害するため実装しない。

## 型とデータ構造

`crates/voxid/src/capture.rs` に、既定目標滞留量の上限定数と `AsrcConfig::for_block_frames` の振る舞いを定義する。

```rust
/// Default upper cap for `AsrcConfig::for_block_frames` target fill (5.33 ms at 48 kHz).
pub const DEFAULT_MAX_TARGET_FILL_FRAMES: usize = 256;

impl AsrcConfig {
    /// Builds a safe default ASRC configuration from `block_frames` and `ring_capacity_frames`.
    #[must_use]
    pub fn for_block_frames(block_frames: usize, ring_capacity_frames: usize) -> Self {
        let block = block_frames.max(1);
        let cap = ring_capacity_frames.max(2);
        let capped_block = block.min(DEFAULT_MAX_TARGET_FILL_FRAMES);
        let max_target = cap / 2;
        let target_fill_frames = capped_block.clamp(1, max_target.max(1));
        let high_watermark_frames = target_fill_frames
            .saturating_add(block)
            .clamp(target_fill_frames, cap);
        Self {
            enabled: true,
            target_fill_frames,
            high_watermark_frames,
            ..Self::for_block_frames_with_multiplier(block, cap, 1)
        }
    }
}
```

`crates/voxid/src/engine/voice_conversion.rs` の `VoiceConversionProcessor` には、動的アロケーションなしで係数を保持するための事前確保フィールドを追加する。
すべての `Vec` フィールドは `VoiceConversionProcessor::new` で固定長に確保し、`process_block` および `set_param` では長さを変更しない。

```rust
pub struct VoiceConversionProcessor {
    // 既存フィールドは省略
    yin_lpf_alpha: f32,
    tilt_gain_buf: Vec<f32>,
    cached_tilt_db: f32,
    // YIN 高速化用の事前確保スクラッチバッファ（要素数は new 時に固定）
    yin_fft_re: Vec<f32>,
    yin_fft_im: Vec<f32>,
    yin_cum_sq: Vec<f32>,
}
```

## 不変条件

- `I1`: `AsrcConfig::for_block_frames(block_frames, ring_capacity_frames)` は、任意の正の `block_frames` と `ring_capacity_frames >= 2` に対して `1 <= target_fill_frames <= high_watermark_frames <= ring_capacity_frames` を満たし、`ring_capacity_frames >= 2 * block_frames.min(256)` のとき `target_fill_frames == block_frames.min(256)` および `high_watermark_frames == (target_fill_frames + block_frames).min(ring_capacity_frames)` を返す。
- `I2`: `AsrcConfig::for_block_frames_with_multiplier(block_frames, ring_capacity_frames, mult)` および `AsrcConfig::with_target_fill_frames` は、`256` 上限キャップを受けず指定倍率または指定フレーム数（`ring_capacity_frames / 2` 上限）を設定する。
- `I3`: `VoiceConversionProcessor::process_block` は、`pitch_semitones`、`formant_shift_st`、`spectral_tilt_db` および `breathiness_pct` がすべて有効な通常動作状態およびバイパス状態の双方で、ヒープアロケーション `0` 回かつ全出力サンプルが有限値（`is_finite()`）である。
- `I4`: `VoiceConversionProcessor` に `pitch_semitones != 0.0` または `formant_shift_st != 0.0` を設定して正弦波入力を連続処理したとき、出力 RMS が `0.0` より大きく有限値であり、無音入力では出力が `0.0` に収束する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `block_frames = 128, ring_capacity_frames = 2048` | `target_fill_frames == 128`, `high_watermark_frames == 256` | `I1` |
| `block_frames = 256, ring_capacity_frames = 4096` | `target_fill_frames == 256`, `high_watermark_frames == 512` | `I1` |
| `block_frames = 512, ring_capacity_frames = 8192` | `target_fill_frames == 256`, `high_watermark_frames == 768` | `I1` |
| `block_frames = 1024, ring_capacity_frames = 16384` | `target_fill_frames == 256`, `high_watermark_frames == 1280` | `I1` |
| `block_frames = 512, ring_capacity_frames = 256` | `target_fill_frames == 128`, `high_watermark_frames == 256` | `I1` |
| `for_block_frames_with_multiplier(256, 4096, 2)` | `target_fill_frames == 512`, `high_watermark_frames == 768` | `I2` |
| `pitch=+5st, formant=+3.5st, tilt=+1.5dB, breath=10%` かつ `NaN` 混入入力 | アロケーション `0` 回、全出力サンプルが有限値 | `I3, I4` |

## 受けいれ条件

- `A1`: `block_frames = 512`（`ring_capacity_frames = 8192`）で `AsrcConfig::for_block_frames` を呼び出したとき、`target_fill_frames == 256`（`48,000 Hz` 時 `5.33 ms`）および `high_watermark_frames == 768` になり、`PlatformAudioIoDriver` の非ダイレクト入力経路における `DeviceLatencyMetrics::asrc_buffer_frames` が `256` になる。
- `A2`: `--features voxid/profiling` を有効化した `48,000 Hz`、`512 frames`（`4 hop/block`、ブロック予算 `10,666,667 ns`）、10,000 ブロックの複合 DSP ベンチマーク（`NoiseSuppressor + Equalizer + VoiceConversion(pitch=+4st, formant=+2st, mix=100%) + Compressor + Limiter`）において、オーバーランが `0` 回かつアロケーションが `0` 回である。
- `A3`: 同条件の `48,000 Hz`、`256 frames`（`2 hop/block`、ブロック予算 `5,333,334 ns`）、10,000 ブロックの複合 DSP ベンチマークでもオーバーラン `0` 回かつアロケーション `0` 回を維持する。

## テスト設計

自動テストは、各不変条件と受けいれ条件の番号を先頭に付けたテスト名で実装する。
なお、`crates/voxid/tests/adr0108_latency_and_dsp_opt.rs` の `adr0108_i1_asrc_config_defaults_target_fill_frames_to_block_frames` は本 ADR により仕様が拡張されるため、`adr0112_i1_i2_asrc_config_caps_target_fill_frames_at_256` へ更新（または `512 / 1024 frames` 境界検証を統合）する。

- `ADR 0112 I1, I2, A1: AsrcConfig::for_block_frames caps target_fill_frames at 256 while preserving overrides`（単体テストおよび結合テスト、`128 / 256 / 512 / 1024 frames` と狭小リング容量 `256`、および `PlatformAudioIoDriver` の `asrc_buffer_frames` を検証）
- `ADR 0112 I3, I4: VoiceConversionProcessor processes active conversion with zero allocations and finite output`（単体テスト、全オプション有効時、無変換時、`NaN` 混入入力およびピッチ追従精度の回帰を検証）
- `ADR 0112 A2, A3: composite DSP benchmark completes 10000 blocks at 512 and 256 frames with zero overruns`（ベンチマークまたは結合テスト、`--release --features voxid/profiling` 環境での `overruns == 0` および `Allocs == 0` を計測）

## トレードオフ

`AsrcConfig::for_block_frames` に `256 frames`（`48,000 Hz` 時 `5.33 ms`）の上限を設けると、`Buf = 512` 以上の大ブロック設定でも非ダイレクト入力の ASRC 滞留遅延を `5.33 ms` に抑えられる。
一方で、入力側 OS スレッドのコールバック間隔が `5.33 ms` を大きく超えて揺らぐ環境では、`target_fill_frames = 512` の場合に比べてアンダーランが発生しやすくなる。
これに対しては、`high_watermark_frames` に `block_frames` 分の余裕（`Buf = 512` 時 `768 frames`）を残し、さらに `for_block_frames_with_multiplier` と `with_target_fill_frames` で明示的に上書きできる設計とすることで安全側の回避手段を確保した。

また、`VoiceConversionProcessor` に `tilt_gain_buf` や YIN スクラッチバッファを追加することで、インスタンスあたりのメモリ使用量が数キロバイト増加する。
しかし、これらはすべて `new` 時に事前確保され、リアルタイムスレッドのキャッシュ局所性と CPU 消費を大幅に改善するため、遅延とオーバーラン削減の利益がメモリ増分を上回る。

## 参考文献

- [Buf = 512 時の遅延内訳およびプロファイラ負荷計測レポート（2026-12-18）](../research/2026-12-18-buf-512-latency-measurement.md)
- [ADR 0108: 遅延削減、計測是正および声変換 DSP ボトルネック最適化](0108-latency-reduction-and-dsp-bottleneck-optimization.md)
- [ADR 0025: 非同期入力に対する適応 ASRC](0025-adaptive-asrc-for-async-inputs.md)
- [ADR 0038: 声変換エンジンとプロファイル管理](0038-voice-conversion-engine-and-profile-management.md)
- [voxid ロードマップ](../roadmap.md)
- [予算の一覧](../budgets.md)
