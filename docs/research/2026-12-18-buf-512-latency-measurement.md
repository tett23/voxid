# `Buf = 512` 時の遅延内訳およびプロファイラ負荷計測レポート（2026-12-18）

## 概要

- **問い**: `buffer_frames = 512`（`48,000 Hz`）設定時に発生する音声経路の全遅延内訳と DSP 処理負荷はどうなっており、並行作業中の `ADR 0108` および追加の最適化でどこまで削減できるか。
- **主な計測値・結論**:
  1. **`Buf = 512` の音声経路遅延は最小でも `42.67 ms`（`OutputCallbackDirect` + `VoiceConversion` 有効時、`device_latency` / `safety_offset` 除く）に達する**。内訳はハードウェアバッファ `512 frames`（`10.67 ms`）、非ダイレクト入力 ASRC `target_fill_frames = 1024 frames`（`21.33 ms`）、`VoiceConversion` STFT/OLA `512 samples`（`10.67 ms`）であり、Bluetooth 出力（`AirPods Pro`、`7680 frames = 160.00 ms`）と合算すると実遅延は `202.67 ms` となる [P1][P2][P3][P4]。
  2. **`voxid perf bench`（既定 `GainPan` グラフ、10,000 ブロック）では軽量だが、`VoiceConversion` を含む複合 DSP グラフでは `512 frames` でも `701` 回（7.01%）のオーバーランが発生した**。`512 frames` では `1` ブロックあたり `hop 128` が **4 回**連続実行されるため、`DSP::VoiceConversionStft`（`40,000 calls`、`Allocs = 0`）が総処理時間の **98.1%**（`40.073 s`、平均 `4.007 ms/block`、p99 `1.446 ms/hop`）を占め、`CompiledAudioGraph::process_block` の p99 は `6.647 ms`（予算 `10.667 ms` の `62.3%`）に達した [P5][P6]。
  3. **`ADR 0108` により ASRC 滞留遅延は `21.33 ms` → `10.67 ms`（`-10.67 ms`）へ半減し、高遅延デバイス警告・全二重推奨・プロファイラ計測是正・`VoiceConversionStft` CPU 削減が実現される** [P7]。ただし `Buf = 512` 特有の問題として、`target_fill_frames` が `block_frames` に比例して膨張する点と、`4 hop/block` 集中実行によるバースト負荷が残るため、上限キャップ付き ASRC と低バッファ（`128 / 256`）を安全に使える最適化が有効である [P2][P6][P7]。
- **未確認事項**: `ADR 0108` 適用後ブランチ（`.worktrees/adr-0108`）上での `Buf = 512` 実測ベンチマーク、および有線デバイス単独での CoreAudio `device_latency_frames` / `safety_offset_frames` 実値は本調査では未計測。

## 測定経路

```mermaid
flowchart LR
  InDev["入力デバイス<br/>(未計上: dev_in + safe_in)"] --> Mode{"IoClockMode<br/>(io.rs:128-132)"}
  Mode -->|"OutputCallbackDirect<br/>(非ダイレクト入力)"| ASRC["ASRC SPSC リング<br/>現行: target_fill = 1024 (21.33 ms)<br/>ADR 0108: target_fill = 512 (10.67 ms)"]
  Mode -->|"FullDuplexCallback<br/>(同一物理デバイス)"| DirectIn["ダイレクト同期入力<br/>ASRC バイパス (0 ms)"]
  ASRC --> Graph["CompiledAudioGraph<br/>VoiceConversion: 512 samples (10.67 ms)<br/>512 frames = hop 128 x 4 回/block"]
  DirectIn --> Graph
  Graph --> OutCB["CoreAudio 出力コールバック<br/>actual_buffer_frames = 512 (10.67 ms)"]
  OutCB --> OutDev["出力デバイス<br/>dev_out + safe_out<br/>(例: AirPods Pro 7680 = 160.00 ms)"]
```

## 環境と方法

- **基準リビジョン**: `85305cd70dc1d573dfdc53ddf0743dd292031c68`（`main` 作業ツリー、未コミット変更は `config.toml` と `profiles/profile-1.toml` のみ）
- **OS / ハードウェア**: macOS 27.0 (Build `26A428`), Apple M1 Max (10 cores), 64 GiB RAM
- **計測条件**:
  - サンプルレート: `48,000 Hz`
  - ブロック長比較: `512 frames`（予算 `10,666,667 ns`）、`256 frames`（予算 `5,333,334 ns`）、`128 frames`（予算 `2,666,667 ns`）
  - 反復数: 各 `10,000` ブロック（ウォームアップなし、`MemoryAudioBackend`、ビルドオプション `--release --features voxid/profiling`）
- **計測コマンド**:
  1. 既定グラフ（`Input -> GainPan -> Output`）:
     ```sh
     cargo run --release --features voxid/profiling -p voxid-cli -- perf bench --blocks 10000 --sample-rate 48000 --frames 512
     cargo run --release --features voxid/profiling -p voxid-cli -- perf bench --blocks 10000 --sample-rate 48000 --frames 256
     cargo run --release --features voxid/profiling -p voxid-cli -- perf bench --blocks 10000 --sample-rate 48000 --frames 128
     ```
  2. 複合 DSP グラフ（`Input -> NoiseSuppressor -> Equalizer -> VoiceConversion(pitch=+4st, formant=+2st, mix=100%) -> Compressor -> Limiter -> Output`、165 Hz 正弦波入力）:
     - スクラッチハーネス（`scratch/bench_dsp`、`voxid` `fs,ipc,profiling`、`--release`）で `512 / 256 / 128 frames` を連続実行 [P6]。

## 結果

### 1. `voxid perf bench`（既定 `GainPan` グラフ、10,000 ブロック, 48,000 Hz）

| フレーム数 | ブロック予算 (ns) | `p99_upper` (ns) | Overruns | `CompiledAudioGraph::process_block` Total / p99 | `Input` p99 | `Output` p99 | `GainPan` p99 | `ParametricEq` p99 | Allocs |
| ---: | ---: | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| **512** [P5] | 10,666,667 | 65,535 | 3 | 222.88 ms / 17,583 ns (34.5%) | 3,084 ns | 2,167 ns | 1,625 ns | 667 ns | 0 |
| **256** [P5] | 5,333,334 | 8,191 | 0 | 67.97 ms / 5,667 ns (46.5%) | 1,500 ns | 1,000 ns | 750 ns | 167 ns | 0 |
| **128** [P5] | 2,666,667 | 4,095 | 3 | 96.62 ms / 3,542 ns (70.9%) | 958 ns | 583 ns | 417 ns | 125 ns | 0 |

### 2. 複合 DSP グラフ（`NS + EQ + VC + Comp + Lim`、10,000 ブロック, 48,000 Hz）[P6]

| フレーム数 | ブロック予算 (ns) | `p99_upper` (ns) | Overruns | `CompiledAudioGraph::process_block` Total / p99 | `DSP::VoiceConversionStft` Calls / Self / 平均 / p99 | `DSP::ParametricEq` Self / p99 | `DSP::NoiseSuppressor` Self / p99 | Allocs |
| ---: | ---: | ---: | ---: | --- | --- | --- | --- | ---: |
| **512** | 10,666,667 | 67,108,863 | **701** | 40.841 s / 6,647,417 ns | 40,000 (`4.00/blk`) / 40.073 s (98.1%) / 1.002 ms/hop / 1,446,166 ns | 167.34 ms / 8,667 ns | 148.07 ms / 18,333 ns | 0 |
| **256** | 5,333,334 | 16,777,215 | **177** | 14.455 s / 1,466,875 ns | 20,000 (`2.00/blk`) / 14.164 s (98.0%) / 0.708 ms/hop / 509,500 ns | 62.82 ms / 3,709 ns | 70.81 ms / 4,958 ns | 0 |
| **128** | 2,666,667 | 2,097,151 | **7** | 5.100 s / 1,042,834 ns | 10,000 (`1.00/blk`) / 4.997 s (98.0%) / 0.500 ms/hop / 1,019,917 ns | 21.76 ms / 2,333 ns | 21.73 ms / 4,875 ns | 0 |

`512 frames` 時のその他スパン（10,000 ブロック、`Allocs = 0`）:
- `CompiledNode::Conversion`（`VoiceConversion` + `Compressor` + `Limiter`）: `30,000 calls` (`3.00/blk`), Self `329.80 ms` (0.8%), Total `40.402 s`, p95 `2.404 ms`, p99 `3.962 ms`
- `CompiledNode::Input`: `10,000 calls`, Self `24.76 ms` (0.1%), p99 `2,959 ns`
- `CompiledNode::Output`: `10,000 calls`, Self `21.39 ms` (0.1%), p99 `2,209 ns`
- `DSP::SidechainDucking`: `10,000 calls`, Self `4.00 ms` (0.0%), p99 `667 ns`

### 3. `Buf = 512`（48,000 Hz）時の全遅延内訳と `ADR 0108` による変化

| 遅延要素 | 現行（`85305cd`）frames / ms | `ADR 0108` 適用後 frames / ms | モード差・GUI 表示計上 | 根拠 |
| --- | ---: | ---: | --- | --- |
| ハードウェアバッファ (`actual_buffer_frames`) | 512 / **10.667 ms** | 512 / **10.667 ms** | 共通 / 計上済み | `io_macos.rs:376,403` [P1] |
| 非ダイレクト入力 ASRC (`target_fill_frames`) | 1024 / **21.333 ms** (上限 2048 / 42.667 ms) | 512 / **10.667 ms** (上限 1024 / 21.333 ms) | `OutputCallbackDirect` のみ（`FullDuplex` は **0 ms**）/ 現行未計上→[ADR 0108](../adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md) で計上 | `capture.rs:47-66`, `io.rs:18-32` [P2][P3][P7] |
| グラフ遅延 (`VoiceConversion` STFT/OLA) | 512 / **10.667 ms** | 512 / **10.667 ms** | VC 有効時（NS/EQ/Comp/Lim は 0）/ 現行 `0` 固定→[ADR 0108](../adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md) で計上 | `voice_conversion.rs:14,138,270-278`, `io_macos.rs:406` [P1][P4][P7] |
| 出力デバイス遅延 (`device_latency_frames`) | 依存（AirPods Pro 時 7680 / **160.000 ms**） | 同左（`> 10 ms` で有線切替警告） | 共通 / 計上済み | `io_macos.rs:382-391` [P1][P7] |
| 出力 safety offset (`safety_offset_frames`) | 依存（デバイス固有） | 同左 | 共通 / 計上済み | `io_macos.rs:392-401` [P1] |
| 入力デバイス遅延 (`input_device_latency_frames`) | 依存（現行未取得） | 依存（[ADR 0108](../adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md) で計上） | 共通 / 現行未計上→[ADR 0108](../adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md) で計上 | `io_macos.rs:362-408` [P1][P7] |
| **小計（有線・デバイス遅延 0 仮定、`OutputCallbackDirect` + VC）** | **2048 / 42.667 ms** | **1536 / 32.000 ms** | **`-10.667 ms` 削減** | [P1][P2][P4][P7] |
| **小計（有線・デバイス遅延 0 仮定、`FullDuplexCallback` + VC）** | **1024 / 21.333 ms** | **1024 / 21.333 ms** | ASRC 回避によりさらに **`-10.667 ms`** | [P3][P4][P7] |

## 詳細と再現

### A. `FullDuplexCallback` と `OutputCallbackDirect` の遅延差

`select_clock_plan_with_resolver`（`crates/voxid/src/io.rs:61-140`）は、有効な物理入力とマスター物理出力が同一物理デバイス UID の場合のみ `IoClockMode::FullDuplexCallback` を選択し、`direct_input_slots[idx] = true` を設定する [P3]。
- `FullDuplexCallback`（`io_macos.rs:1101-1157`）は同一 AUHAL ユニットの入力バス 1 から `AudioUnitRender` で同期取得した `input_scratch` を直接 `DirectCallbackProcessor::process_callback_interleaved` に渡すため、SPSC リングと ASRC `target_fill_frames`（`Buf = 512` 時 `21.333 ms`）を経由しない [P1][P3]。
- `OutputCallbackDirect`（`io_macos.rs:886-915`）は独立した入力キャプチャストリームから SPSC リングへ書き込み、`CaptureBridgePool::consume_slots`（`capture.rs:383-411`）で消費するため、`target_fill_frames` 分の滞留遅延が常に発生する [P1][P2]。

### B. `Buf = 512` 特有のボトルネックと最適化余地

1. **ASRC `target_fill_frames` の固定倍率による過剰滞留**（`crates/voxid/src/capture.rs:52`、`crates/voxid/src/io.rs:19`）:
   `for_block_frames` は `2 * block_frames`（[ADR 0108](../adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md) でも `1 * block_frames`）を既定としており、`ring_capacity = block_frames * 16`（`512` 時は `8192 frames = 170.67 ms`）に対して上限キャップがない [P2][P3]。`512 frames`（`10.67 ms`）は OS コールバック間隔として十分に長いため、ジッタ吸収に必要な ASRC 余裕を「`block_frames` の固定倍率」ではなく「`min(block_frames, 256)` 相当の時間上限（例: `5.33 ms`）または実測ジッタ適応値」に抑えれば、`OutputCallbackDirect` 時の `Buf = 512` 遅延をさらに削減できる。
2. **`VoiceConversionStft` の `4 hop/block` 集中実行とバーストオーバーラン**:
   `VoiceConversionProcessor::process_block`（`voice_conversion.rs:455-459`）は `hop_size = 128` 固定で動作するため、`Buf = 512` では 1 回のコールバック内で `process_hop()` が 4 回連続実行される [P4]。実測では `40,000` ホップの合計が `40.073 s`（平均 `1.002 ms/hop`、`4.007 ms/block`）、`CompiledAudioGraph::process_block` の p99 が `6.647 ms` となり、10,000 ブロック中 `701` 回（`7.01%`）が `10.667 ms` 予算を超過した [P6]。
   `ADR 0108` のアルゴリズム最適化（無音・無変換バイパス、YIN 間引き、実数 FFT 対称性活用）は全バッファサイズに効くが、特に `512 frames` の 4 ホップ集中による CPU バーストとオーバーランの抑止に直結する [P7]。
3. **低バッファ（`128 / 256`）常用化による根本解消**:
   `Buf = 512` は `actual_buffer_frames` だけで `10.67 ms` を消費し、非ダイレクト入力と `VoiceConversion` を併用すると `ADR 0108` 適用後でも `32.00 ms` が残る [P1][P2][P4][P7]。`ADR 0108` の `VoiceConversionStft` 最適化および `v1.0.0-rc.4` の SIMD 化で `1 hop` あたりの p99 を `128 frames` 予算（`2.67 ms`）に対して十分な余裕へ引き下げれば、`Buf = 512` を使わずに `Buf = 128` / `256` をオーバーラン 0 で常用できる。

## 限界

- `voxid perf bench` および `bench_dsp` は `MemoryAudioBackend` 上のオフライン計測であり、`RtWorkgroupGuard` は `NoopAudioWorkgroup`（`RtSchedule: mode=standard`）を使用しているため、実機 CoreAudio リアルタイムスレッドの優先度制御や割り込みジッタは含まない [P5][P6]。
- `ADR 0108` は別ワークツリー（`.worktrees/adr-0108`）で並行実装中であり、本レポートの実測値は `main`（`85305cd`）上の結果である [P7]。

## 参考文献

- [P1] macOS CoreAudio 遅延取得・AUHAL 実装: [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L362-L408), [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L886-L915), [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1101-L1157)（コミット `85305cd`）。
- [P2] ASRC / キャプチャリング実装: [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L47-L66), [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L383-L411)（コミット `85305cd`）。
- [P3] I/O クロック計画・直接駆動: [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L18-L32), [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L61-L140), [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L277-L314)（コミット `85305cd`）。
- [P4] 声変換 DSP 実装: [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L14-L16), [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L138), [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L270-L278), [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L455-L602)（コミット `85305cd`）。
- [P5] `voxid perf bench` 実測出力（2026-12-18、`--features voxid/profiling`, `48000 Hz`, `512 / 256 / 128 frames`, `10000 blocks`）。
- [P6] 複合 DSP ベンチマーク（`scratch/bench_dsp`）実測出力（2026-12-18、`MemoryAudioBackend`, `NS+EQ+VC+Comp+Lim`, `48000 Hz`, `512 / 256 / 128 frames`, `10000 blocks`）。
- [P7] [ADR 0108](../adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md) 仕様: [.worktrees/adr-0108/docs/adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md](../../.worktrees/adr-0108/docs/adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md#L1-L156)（2026-12-18 参照）。
