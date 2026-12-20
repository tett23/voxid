# ADR 0123: Buf = 512 音切れ修正および 16 ms 以下低遅延モード

Status: superseded [{"part":"I3（非ダイレクト入力 128 クランプおよび ASRC 整合）","by":["docs/adr/0188-macos-tap-buffer-metrics-and-output-ring-fade.md"],"kind":"supplement"},{"part":"I3（既定値 128 クランプを MatchOutput 既定へ変更）","by":["docs/adr/0203-capture-xrun-isolation-block-policy-and-startup-priming.md"],"kind":"replace"}]

## 文脈

[ADR 0112](0112-cap-asrc-target-fill-and-vc-burst-optimization.md) の実装により、非ダイレクト入力の ASRC（Adaptive Sample Rate Conversion）目標滞留量 `target_fill_frames` には `DEFAULT_MAX_TARGET_FILL_FRAMES = 256` の上限が設けられ、`VoiceConversionProcessor` のバースト負荷も大幅に低減した。
しかし、2026 年 12 月 18 日の追加調査（[Buf = 512 時の 16 ms 超過要因および音切れ調査レポート](../research/2026-12-18-buf-512-16ms-and-crackling.md)）により、`audio.buffer_frames = 512`（`48,000 Hz`、1 ブロック `10.67 ms`）設定時に 2 つの問題が残ることが判明した。

第一に、非ダイレクト入力経路では `target_fill_frames`（`256` フレーム）が入力側ブロック長（`512` フレーム）を下回るため、定常動作中に ASRC リングのアンダーランおよび 0 埋めによる音切れ（クラックリング）が発生する。
第二に、`VoiceConversionProcessor` の STFT ウィンドウ長 `fft_size` が `48,000 Hz` 以下で `512` サンプル（`10.67 ms`）に固定されているため、`Buf = 512`（`10.67 ms`）と合算するとアルゴリズム遅延とバッファ遅延の合計だけで `21.33 ms` に達し、総遅延 `16.00 ms` 以下の要件を満たせない。

そのため、本 ADR では入力キャプチャのブロック長分離と `AsrcConfig` 不変条件の修正によって `Buf = 512` 時の音切れを解消し、あわせて `VoiceConversionProcessor` に低遅延モード（`fft_size = 256`、`hop_size = 64`）を追加する設計を定める。

## 調査した事項

基準リビジョン `main`（`192e8b3`）の `crates/voxid/src/io.rs`、`crates/voxid/src/capture.rs`、`crates/voxid/src/engine/voice_conversion.rs` および `crates/voxid/src/config.rs` を確認し、以下の事実を確かめた。

### ASRC アンダーランと破棄の要因

`crates/voxid/src/io.rs` の 881 行目は、非ダイレクト入力（`PhysicalDevice`、`SystemAudio`、`Application`）に対して `open_macos_capture_stream(inp, producer, n as u32)` を呼び出し、出力と同一のブロック長 `n`（`Buf = 512` 時は `512`）を `requested_buffer_frames` に渡している。
さらに `crates/voxid/src/io.rs` の `build_asrc_slot_configs`（18 行目から 32 行目）は、`ring_capacity = block_frames * 16` として `AsrcConfig::for_block_frames(block_frames, ring_capacity)` を呼んでいる。

一方、`crates/voxid/src/capture.rs` の `AsrcConfig::for_block_frames`（50 行目から 65 行目）は、`target_fill_frames` を `DEFAULT_MAX_TARGET_FILL_FRAMES = 256`（24 行目）で上限キャップし、`high_watermark_frames` を `target_fill_frames + block`（`Buf = 512` 時は `768`）に設定している。
その結果、入力コールバックが `512` フレーム単位で書き込むにもかかわらず目標滞留量が `256` フレームとなり、コンシューマ先行（`consumer_first = true`）の 2,000 ブロック ASRC シミュレーションでは開始直後にアンダーラン（`xruns = 1`）が発生した。
また、`CaptureBridgePool::consume_slots`（`crates/voxid/src/capture.rs` 460 行目から 465 行目）は消費前に `target_fill_frames + n` の滞留を期待するため、`high_watermark_frames = 768` では OS ジッタによるわずかな先行到着で `avail > high_watermark_frames` となり、フレーム破棄が発生する。

### 16 ms 超過と VoiceConversion のアルゴリズム遅延

`crates/voxid/src/engine/voice_conversion.rs` の `VoiceConversionProcessor::new`（176 行目から 184 行目）は、`sample_rate_hz <= 48_000` のとき `fft_size = DEFAULT_FFT_SIZE`（14 行目、`512`）、`hop_size = fft_size / 4`（`128`）を固定で設定している。
`48,000 Hz` におけるアルゴリズム遅延は `512 / 48,000 = 10.67 ms` であり、`FullDuplexCallback`（ASRC 遅延 `0 ms`）かつ `Buf = 512`（`10.67 ms`）の条件でも合算 `21.33 ms` となって `16.00 ms` を超過する。

## 実装すること

本 ADR では、次の 2 項目を実装する。

### 1. 非ダイレクト入力ブロック長の分離および AsrcConfig 不変条件の修正

`crates/voxid/src/io.rs` に非ダイレクト入力キャプチャの既定ブロック長上限 `DEFAULT_CAPTURE_BLOCK_FRAMES: usize = 128`（`48,000 Hz` 時 `2.67 ms`）を定義する。
非ダイレクト入力に対して `open_macos_capture_stream` を呼ぶ際（881 行目）および `build_asrc_slot_configs`（18 行目から 32 行目）では、出力とエンジンの `block_frames`（`n`）から分離した `input_block_frames = block_frames.min(DEFAULT_CAPTURE_BLOCK_FRAMES)` を用いる。

`crates/voxid/src/capture.rs` の `AsrcConfig::for_block_frames(input_block_frames, ring_capacity_frames)` は、`target_fill_frames >= input_block_frames`（`ring_capacity_frames >= 2 * input_block_frames` のとき）を不変条件として保証し、`high_watermark_frames` を `target_fill_frames + input_block_frames * 2` 以上（出力ブロック長 `output_block_frames` を渡す `AsrcConfig::for_io_block_frames(input_block_frames, output_block_frames, ring_capacity_frames)` では `target_fill_frames + output_block_frames.max(input_block_frames) + input_block_frames * 2` 以上、かつ `ring_capacity_frames` 以下）へ拡張する。
これにより、`Buf = 512` でも非ダイレクト入力は `128` フレーム単位で供給され、`target_fill_frames = 128`（`2.67 ms`）かつ `high_watermark_frames >= 896` となって 2,000 ブロックの ASRC シミュレーションで `xruns = 0` を達成する。

### 2. VoiceConversion の低遅延 STFT モード（fft_size = 256, hop_size = 64）の追加

`crates/voxid/src/config.rs` の `VoiceConversionParams` および `crates/voxid/src/engine/voice_conversion.rs` に、STFT ウィンドウサイズを選択する低遅延モード設定（`VoiceConversionLatencyMode`、`Standard` が `fft_size = 512`、`LowLatency` が `fft_size = 256`, `hop_size = 64`）を追加する。
既定値は互換性とピッチ精度維持のため `Standard`（`48,000 Hz` 以下で `fft_size = 512`）とし、低遅延モードを有効化した場合は `48,000 Hz` 時の `VoiceConversionProcessor::latency_samples()` が `256` フレーム（`5.33 ms`）を返すようにする。

これにより、`FullDuplexCallback`（ASRC `0 ms`）かつ `Buf = 512`（`10.67 ms`）で低遅延 VC モード（`5.33 ms`）を使用した場合、デバイス固有遅延を除いたアルゴリズムおよびバッファ遅延の合計が `16.00 ms` に収まる。
また、VC 無効時または非ダイレクト入力（ASRC `128` フレーム = `2.67 ms`）かつ `Buf = 512`（`10.67 ms`）では、VC なしの合計遅延が `13.33 ms` 以下となる。

## 実装しないこと

- 既定の `VoiceConversion` モードを `fft_size = 256` へ変更することは、低音域（`47 Hz` 付近）のピッチ推定と周波数分解能が変化するため、本 ADR では行わない。
- Bluetooth 機器（`AirPods Pro` 等の `160 ms` 級出力デバイス遅延）のハードウェア遅延削減は OS と機器側の制約であるため、本 ADR の対象に含めない。
- `AsrcConfig::for_block_frames_with_multiplier` および `AsrcConfig::with_target_fill_frames` への強制的な上限キャップは、高ジッタ環境向けの手動設定を妨げるため実装しない。

## 型とデータ構造

`crates/voxid/src/config.rs` に `VoiceConversionLatencyMode` を追加し、`VoiceConversionParams` へ組み込む。
`serde(default)` を付与することで、既存の永続化設定ファイルとの後方互換性を保つ。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceConversionLatencyMode {
    #[default]
    Standard,
    LowLatency,
}

pub struct VoiceConversionParams {
    pub pitch_semitones: f32,
    pub formant_shift_st: f32,
    pub stereo_width_pct: f32,
    pub mix_pct: f32,
    pub breathiness_pct: f32,
    pub spectral_tilt_db: f32,
    #[serde(default)]
    pub latency_mode: VoiceConversionLatencyMode,
}
```

`crates/voxid/src/capture.rs` には、入力ブロック長と出力ブロック長を別々に受け取る `AsrcConfig::for_io_block_frames` を追加し、既存の `AsrcConfig::for_block_frames` は入出力同一ブロック長として委譲する。

```rust
impl AsrcConfig {
    #[must_use]
    pub fn for_io_block_frames(
        input_block_frames: usize,
        output_block_frames: usize,
        ring_capacity_frames: usize,
    ) -> Self {
        let in_block = input_block_frames.max(1);
        let out_block = output_block_frames.max(in_block);
        let cap = ring_capacity_frames.max(2);
        let max_target = (cap / 2).max(1);
        let target_fill_frames = in_block.min(DEFAULT_MAX_TARGET_FILL_FRAMES).clamp(1, max_target);
        let min_high_watermark = target_fill_frames
            .saturating_add(out_block)
            .saturating_add(in_block.saturating_mul(2));
        let high_watermark_frames = min_high_watermark.clamp(target_fill_frames, cap);
        Self {
            enabled: true,
            target_fill_frames,
            high_watermark_frames,
            ..Self::for_block_frames_with_multiplier(in_block, cap, 1)
        }
    }
}
```

## 不変条件

- `I1`: `AsrcConfig::for_block_frames(input_block_frames, ring_capacity_frames)` は、`ring_capacity_frames >= 2 * input_block_frames` かつ `input_block_frames <= DEFAULT_MAX_TARGET_FILL_FRAMES` のとき `target_fill_frames >= input_block_frames` を満たし、さらに `high_watermark_frames >= (target_fill_frames + input_block_frames * 2).min(ring_capacity_frames)` を満たす。
- `I2`: `AsrcConfig::for_io_block_frames(input_block_frames, output_block_frames, ring_capacity_frames)` は、`ring_capacity_frames >= 2 * input_block_frames` のとき `target_fill_frames >= input_block_frames.min(DEFAULT_MAX_TARGET_FILL_FRAMES)` を満たし、`high_watermark_frames >= (target_fill_frames + output_block_frames.max(input_block_frames) + input_block_frames * 2).min(ring_capacity_frames)` を満たす。
- `I3`: `crates/voxid/src/io.rs` の非ダイレクト入力キャプチャ設定（`build_asrc_slot_configs` および `requested_buffer_frames`）は、出力とエンジンの `block_frames` に対して `input_block_frames == block_frames.min(128)` を用い、`Buf = 512` 時に `target_fill_frames == 128`（`48,000 Hz` 時 `2.67 ms`）となる。
- `I4`: `VoiceConversionProcessor` を `VoiceConversionLatencyMode::LowLatency`（`48,000 Hz`）で初期化したとき、`fft_size == 256`、`hop_size == 64` かつ `latency_samples() == 256`（`5.33 ms`）となり、すべての音声出力サンプルが有限値（`is_finite()`）かつオーディオスレッドでのヒープアロケーションが `0` 回である。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `for_block_frames(128, 8192)` | `target_fill_frames == 128`, `high_watermark_frames >= 384` | `I1` |
| `for_block_frames(256, 8192)` | `target_fill_frames == 256`, `high_watermark_frames >= 768` | `I1` |
| `for_io_block_frames(128, 512, 8192)` | `target_fill_frames == 128`, `high_watermark_frames >= 896` | `I2`, `I3` |
| `for_io_block_frames(128, 512, 512)` | `target_fill_frames == 128`, `high_watermark_frames == 512` | `I2` |
| `VoiceConversionLatencyMode::LowLatency`（`48,000 Hz`） | `latency_samples() == 256`（`5.33 ms`） | `I4` |

## 受けいれ条件

- `A1`: `buffer_frames = 512`、入力キャプチャ `128` フレーム分離設定の `CaptureBridgePool` 2,000 ブロック ASRC シミュレーション（`consumer_first = true` および `consumer_first = false`）において、`xrun_count() == 0` である。
- `A2`: `Buf = 512`（`48,000 Hz`）かつ `VoiceConversionLatencyMode::LowLatency` 有効時、`FullDuplexCallback`（ASRC `0 ms`）構成におけるアルゴリズムおよびバッファ総遅延（`actual_buffer_frames + asrc_buffer_frames + graph_latency_frames`）が `16.00 ms`（`768` フレーム）以下であり、VC 無効かつ非ダイレクト入力（ASRC `128` フレーム）構成では `13.33 ms`（`640` フレーム）以下である。
- `A3`: `cargo test -p voxid --test adr0123_buf512_crackling_and_low_latency`（および既存テスト `adr0112_asrc_cap_and_vc_burst`、`adr0108_latency_and_dsp_opt`）がすべて通過する。

## テスト設計

統合テストファイル `crates/voxid/tests/adr0123_buf512_crackling_and_low_latency.rs` を新設し、以下のテストケースを実装する。

- `adr0123_i1_i2_asrc_config_target_fill_and_high_watermark`: `AsrcConfig::for_block_frames` と `AsrcConfig::for_io_block_frames` に対し、境界表の全入力で `target_fill_frames >= input_block_frames`（キャップ適用範囲内）と拡張された `high_watermark_frames` の下限を検証する。
- `adr0123_i3_capture_block_decoupled_to_128_at_buf_512`: `block_frames = 512` で構成した ASRC スロット設定の `target_fill_frames == 128`（`2.67 ms` @ `48,000 Hz`）および `high_watermark_frames >= 896` を検証する。
- `adr0123_a1_buf_512_asrc_simulation_zero_xruns`: `output_block_frames = 512`、`input_block_frames = 128`、`target_fill_frames = 128` の `CaptureBridgePool` を用いて `consumer_first = true` と `consumer_first = false` の双方で 2,000 ブロックを駆動し、`xrun_count() == 0` を検証する。
- `adr0123_i4_a2_voice_conversion_low_latency_fft_256`: `VoiceConversionLatencyMode::LowLatency`（`48,000 Hz`）で `latency_samples() == 256`（`5.33 ms`）であること、正弦波連続処理の全出力サンプルが有限値であること、および `Buf = 512` + `FullDuplexCallback` + `VC(256)` の合計遅延が `768` フレーム（`16.00 ms`）であることを検証する。

なお、`ADR 0112` の不変条件 `I1`（「`high_watermark_frames == (target_fill_frames + block_frames).min(ring_capacity_frames)`」）は本 ADR により `high_watermark_frames >= (target_fill_frames + input_block_frames * 2).min(ring_capacity_frames)` へ更新されるため、該当テストがある場合は本 ADR の番号に更新する。

## トレードオフ

非ダイレクト入力の `requested_buffer_frames` を `128` フレーム（`2.67 ms`）へ分離すると、入力側の OS オーディオコールバック頻度が `Buf = 512` 時と比べて 4 倍になる。
しかし、入力コールバックはロックフリーの SPSC リング書込と EMA / PI 制御の軽量演算のみを実行するため、CPU 負荷の増加は軽微であり、音切れと ASRC 遅延 `2.67 ms` 維持の利益が上回る。

`VoiceConversionLatencyMode::LowLatency`（`fft_size = 256`）は周波数ビン間隔が `48,000 / 256 = 187.5 Hz` となり、`fft_size = 512`（`93.75 Hz`）に比べて低音域の倍音分離とフォルマント包絡の滑らかさが低下する。
そのため、既定値は従来の `Standard`（`fft_size = 512`）に据え置き、遅延予算が厳しい環境向けに利用者が明示的に選択できる方式とする。

## 参考文献

- [Buf = 512 時の 16 ms 超過要因および音切れ調査レポート](../research/2026-12-18-buf-512-16ms-and-crackling.md)
- [ADR 0108: 低遅延化および DSP ボトルネック最適化](0108-latency-reduction-and-dsp-bottleneck-optimization.md)
- [ADR 0112: ASRC 目標滞留量の上限キャップおよび Buf = 512 時 VoiceConversion バースト負荷最適化](0112-cap-asrc-target-fill-and-vc-burst-optimization.md)
