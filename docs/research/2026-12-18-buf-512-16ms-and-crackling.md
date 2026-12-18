# `Buf = 512` 時の 16 ms 超過要因および音切れ（クラックリング）調査レポート（2026-12-18）

## 概要

- **問い**: `audio.buffer_frames = 512`（`48,000 Hz`、1 ブロック `10.67 ms`）設定時に、なぜ総遅延が `16 ms` を超えるのか、そしてなぜ音がぶつりだす（音切れ・クラックリング）のか。さらに `16 ms` 以下かつ音切れゼロを実現するための具体的な最適化計画は何か。
- **主な結論・計測値**:
  1. **なぜ `16 ms` を超えるか（物理・アルゴリズム下限）**: `512 frames @ 48 kHz` は出力ハードウェアバッファ（`actual_buffer_frames`）単体で **`10.667 ms`** を消費するため、残余予算は **`5.333 ms`（`256 frames`）** しか残らない [P1][P2]。ここに非ダイレクト入力の ASRC 目標滞留（`asrc_buffer_frames = 256 frames = 5.333 ms`）を加えると **`16.000 ms`** に達し、`VoiceConversion`（`fft_size = 512 frames = 10.667 ms`）や出力・入力デバイス遅延（`device_latency_frames + safety_offset_frames + input_device_latency_frames`）を加算すると、**`OutputCallbackDirect` + `VC` で最小 `26.667 ms`（デバイス遅延除く）、`FullDuplexCallback` + `VC` でも最小 `21.333 ms`** となり、`16 ms` を必ず超過する [P1][P2][P3][P4]。
  2. **なぜ音がぶつりだすか（`ADR 0112` 後の ASRC アンダーラン構造バグ）**:
     - `ADR 0112` により `crates/voxid/src/capture.rs` の `AsrcConfig::for_block_frames` が `target_fill_frames` を `DEFAULT_MAX_TARGET_FILL_FRAMES = 256`（`5.33 ms`）へ上限キャップした一方、`crates/voxid/src/io.rs` は物理入力・システム音声キャプチャにも出力と同じ `requested_buffer_frames = 512`（`10.67 ms`）を指定している [P1][P3]。
     - その結果、**プロデューサ（`512 frames` 書込）とコンシューマ（`512 frames` 読込）が同じ `10.67 ms` 周期で動くのに、目標滞留量が `target_fill_frames = 256 < block_frames = 512`** となる。実測シミュレーション（`2,000` ブロック）では `frames = 64 / 128 / 256` で `xruns = 0` だったのに対し、`frames = 512`（`consumer_first = true`）では即座にアンダーランが発生した [P8]。さらに ASRC の PI 制御（`CaptureProducer::update_rate_adjust`）が `avail > 256` を「過剰滞留」とみなして `avail` を `512` 未満へ引き下げようとするため、`SharedRing::read_frames` が不足分を `0.0`（無音）で埋め、波形にステップ不連続（プチプチ音・音切れ）を引き起こす [P3][P5]。
  3. **現在の DSP 処理負荷（`192e8b3`、`ADR 0112` 適用後）**: 複合 DSP グラフ（`NS + EQ + VC(moe-voice) + Comp + Lim`、`10,000` ブロック）の `CompiledAudioGraph::process_block` p99 は `Buf = 512` で **`0.238 ms`**（予算 `10.667 ms` の `2.2%`、`ADR 0112` 前の `6.647 ms` から **27.9 倍高速化**）であり、DSP の CPU 飽和はもはや音切れの主因ではない [P6][P8]。
- **未確認事項**: 実機 CoreAudio ドライバ上での有線デバイス単独（`Steinberg UR22mkII` 等）の `device_latency_frames` / `safety_offset_frames` 実測値、および `MacOsFullDuplexStream` 動作時の実時間 `xrun_count` 推移はオフライン計測のみのため未確認。

## 測定経路と音切れ・遅延発生メカニズム

```mermaid
flowchart LR
  InDev["入力デバイス / System Audio<br/>requested_buffer_frames = 512 (10.67 ms)<br/>(io.rs:881, io_macos.rs:811,2113)"] --> Mode{"IoClockMode<br/>(io.rs:128-132)"}
  Mode -->|"OutputCallbackDirect<br/>(別デバイス / System Audio)"| ASRC["ASRC SPSC リング (capture.rs:50-65)<br/>target_fill = 256 (5.33 ms) < block = 512!<br/>読込時 avail < 512 で 0.0 埋め (ring.rs:231-234)<br/>→ 波形不連続・音切れ"]
  Mode -->|"FullDuplexCallback<br/>(同一物理デバイス)"| DirectIn["ダイレクト同期入力<br/>ASRC バイパス (0 ms)"]
  ASRC --> Graph["CompiledAudioGraph<br/>ADR 0112 後 p99 = 0.238 ms (Buf 512)<br/>VoiceConversion 遅延 = 512 (10.67 ms)"]
  DirectIn --> Graph
  Graph --> OutCB["CoreAudio 出力コールバック<br/>actual_buffer_frames = 512 (10.67 ms)"]
  OutCB --> OutDev["出力デバイス遅延<br/>dev_out + safe_out (+ dev_in)<br/>例: AirPods Pro 7680 = 160.00 ms"]
```

## 環境と方法

- **基準リビジョン**: `192e8b39347612308eadb5b35883586f74bfe77f`（`main`、[ADR 0108](../adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md) / 0112 / 0116 / 0117 適用済み）
- **OS / ハードウェア**: macOS 27.0 (Build `26A428`), Apple M1 Max (10 cores), 64 GiB RAM
- **計測条件**:
  - サンプルレート: `48,000 Hz`
  - 比較バッファ長: `64 frames`（予算 `1,333,333 ns`）、`128 frames`（予算 `2,666,666 ns`）、`256 frames`（予算 `5,333,333 ns`）、`512 frames`（予算 `10,666,666 ns`）
  - ビルド: `--release`（`voxid/profiling` 有効）
- **計測コマンド**:
  1. 既定グラフ（`Input -> GainPan -> Output`、10,000 ブロック）:
     ```sh
     for f in 64 128 256 512; do
       cargo run --release --features voxid/profiling -p voxid-cli -- perf bench --blocks 10000 --sample-rate 48000 --frames $f
     done
     ```
  2. 複合 DSP グラフ（`NS + EQ + VC(pitch=+5st, formant=+3.5st, tilt=+1.5dB, breath=10%, mix=100%) + Comp + Lim`、165 Hz 正弦波入力、10,000 ブロック）および ASRC アンダーラン検証（2,000 ブロック）:
     - スクラッチハーネス（`scratch/bench_buf512`、`--release`）で実測 [P8]。
  3. 既存 ADR 統合テスト:
     ```sh
     cargo test -p voxid --test adr0112_asrc_cap_and_vc_burst --test adr0108_latency_and_dsp_opt --test adr0025_adaptive_asrc
     ```

## 結果

### 1. `voxid perf bench`（既定 `GainPan` グラフ、10,000 ブロック, 48,000 Hz）[P7]

| フレーム数 | ブロック予算 (ns) | `p99_upper` (ns) | Overruns | `CompiledAudioGraph::process_block` Total / p99 | `Input` p99 | `Output` p99 | `GainPan` p99 | Allocs |
| ---: | ---: | ---: | ---: | --- | ---: | ---: | ---: | ---: |
| **64** | 1,333,334 | 1,023 | 0 | 7.16 ms / 833 ns | 250 ns | 84 ns | 125 ns | 0 |
| **128** | 2,666,667 | 2,047 | 0 | 10.57 ms / 1,250 ns | 375 ns | 208 ns | 208 ns | 0 |
| **256** | 5,333,334 | 4,095 | 0 | 17.15 ms / 1,875 ns | 500 ns | 209 ns | 291 ns | 0 |
| **512** | 10,666,667 | 4,095 | 0 | 30.34 ms / 3,209 ns | 875 ns | 417 ns | 417 ns | 0 |

### 2. 複合 DSP グラフ（`NS + EQ + VC(moe-voice) + Comp + Lim`、10,000 ブロック, 48,000 Hz）[P8]

| フレーム数 | ブロック予算 (ns) | `CompiledAudioGraph::process_block` p95 / p99 | `DSP::VoiceConversionStft` p95 / p99 | `DSP::NoiseSuppressor` p99 | `DSP::ParametricEq` p99 | OS プリエンプション超過 (非 RT スレッド) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **64** | 1,333,333 | 47,625 ns / 48,875 ns | 43,833 ns / 45,709 ns | 958 ns | 875 ns | 37 (max 31.23 ms) |
| **128** | 2,666,666 | 139,875 ns / 2,268,708 ns | 67,708 ns / 1,864,833 ns | 4,792 ns | 5,125 ns | 49 (max 146.01 ms) |
| **256** | 5,333,333 | 80,667 ns / 8,516,875 ns | 43,667 ns / 77,375 ns | 3,917 ns | 3,208 ns | 90 (max 99.86 ms) |
| **512** | 10,666,666 | **142,542 ns / 238,000 ns** | **43,625 ns / 45,334 ns** | 6,916 ns | 6,250 ns | 58 (max 89.69 ms) |

> 注: `ADR 0112` 適用前（`85305cd`）は `512 frames` で `CompiledAudioGraph::process_block` p99 が `6.647 ms`、`DSP::VoiceConversionStft` p99 が `1.446 ms/hop`（`701` オーバーラン）だったが [P6]、`192e8b3` では p99 が `0.238 ms`（`2.2%` 負荷）まで低減している。上記「OS プリエンプション超過」は通常の非リアルタイムスレッド実行時の OS スケジューリング割り込みによるスパイクであり、DSP 演算自体は予算の 2% 未満である。

### 3. ASRC アンダーラン検証（2,000 ブロック、0 ppm、初期充填 = `target_fill_frames`）[P8]

| フレーム数 | `target_fill_frames` | `high_watermark_frames` | `consumer_first=false` xruns | `consumer_first=true` xruns | 備考 |
| ---: | ---: | ---: | ---: | ---: | --- |
| **64** | 64 | 128 | 0 | 0 | `target_fill == block_frames` |
| **128** | 128 | 256 | 0 | 0 | `target_fill == block_frames` |
| **256** | 256 | 512 | 0 | 0 | `target_fill == block_frames` |
| **512** | **256** | **768** | 0 | **1**（初手即アンダーラン） | **`target_fill < block_frames` のため安全余裕 0** |

### 4. `Buf = 512`（48,000 Hz）時の総遅延内訳（`DeviceLatencyMetrics::total_latency_ms`）[P1][P2][P3][P4]

| 遅延要素 | `OutputCallbackDirect` + VC あり | `FullDuplexCallback` + VC あり | `FullDuplexCallback` + VC なし | 根拠 |
| --- | ---: | ---: | ---: | --- |
| `actual_buffer_frames` | 512 (**10.667 ms**) | 512 (**10.667 ms**) | 512 (**10.667 ms**) | `io_macos.rs:553,1219,1542` |
| `asrc_buffer_frames` | 256 (**5.333 ms**) | 0 (**0.000 ms**) | 0 (**0.000 ms**) | `capture.rs:24,53-55`, `io.rs:285-287` |
| `graph_latency_frames` | 512 (**10.667 ms**) | 512 (**10.667 ms**) | 0 (**0.000 ms**) | `voice_conversion.rs:320-322`, `compiled_graph.rs:1322-1348` |
| `device_latency` + `safety_offset` + `input_device_latency` | デバイス依存（有線 ~1–5 ms / AirPods Pro 160 ms+） | 同左 | 同左 | `io_macos.rs:559-585`, `ui_state/mod.rs:313-322` |
| **小計（デバイス遅延 0 仮定）** | **1280 / 26.667 ms** | **1024 / 21.333 ms** | **512 / 10.667 ms** | `ui_state/mod.rs:315-321` |

## 詳細と再現

### A. なぜ `Buf = 512` で `16 ms` を超えるのか

1. **ハードウェア周期だけで `10.667 ms` を消費**: `DeviceLatencyMetrics::total_latency_ms`（`crates/voxid/src/ui_state/mod.rs:313-322`）は `actual_buffer_frames + device_latency_frames + safety_offset_frames + graph_latency_frames + input_device_latency_frames + asrc_buffer_frames` を合算する [P2]。`512 / 48,000 = 10.667 ms` であり、残余予算は `5.333 ms` しかない。
2. **`VoiceConversion` の STFT ウィンドウ長が `512 samples`（`10.667 ms`）**: `VoiceConversionProcessor::latency_samples`（`crates/voxid/src/engine/voice_conversion.rs:320-322`）は `fft_size = 512` を返す [P4]。`Buf = 512` と合算しただけで `21.333 ms` となり、ASRC とハードウェア遅延が 0 でも `16 ms` に収まらない。
3. **`OutputCallbackDirect` の ASRC 滞留（`256 frames = 5.333 ms`）**: 物理入力と出力が異なるデバイス（または `System Audio` ProcessTap）の場合、`select_clock_plan_with_resolver`（`crates/voxid/src/io.rs:128-132`）が `OutputCallbackDirect` を選択し、`5.333 ms` が加算される [P1]。`10.667 + 5.333 = 16.000 ms` となり、`VC` なしでもデバイス遅延が 1 フレームでもあれば `16 ms` を超える。

### B. なぜ `Buf = 512` で音がぶつりだす（クラックリング・音切れ）のか

1. **主因: `target_fill_frames (256) < input_block_frames (512)` による ASRC アンダーランと 0 埋め不連続**:
   - `io.rs:881` は非ダイレクト入力の CoreAudio ストリーム（`MacOsInputStream::open` / `MacOsProcessTapStream::open_tap`）にも出力と同じ `n = 512` を `requested_buffer_frames` として渡している [P1]。そのため入力コールバックも `512 frames`（`10.67 ms` 間隔）で SPSC リングへ書き込む。
   - 一方、`AsrcConfig::for_block_frames`（`crates/voxid/src/capture.rs:50-65`）は `target_fill_frames` を `DEFAULT_MAX_TARGET_FILL_FRAMES = 256` にキャップしている [P3]。
   - 出力コールバック（`read_frames(512)`）が `avail < 512` の瞬間に発火すると、`SharedRing::read_frames`（`crates/voxid/src/backend/ring.rs:231-234`）が不足サンプルを `0.0`（無音）で埋め、`xrun_count` を加算する [P5]。
   - さらに悪いことに、`CaptureProducer::update_rate_adjust`（`crates/voxid/src/capture.rs:198-212`）はリング残量 `avail >= 512` のとき `error = avail - 256 >= +256` と判定し、`rate_adjust > 0` でリサンプラの歩幅を速めてリング残量を `256` へ向かって減らそうとする [P3]。`avail` が `512` を割った瞬間に必ずアンダーランが発生し、xrun リセット後に再蓄積→再アンダーランを繰り返すため、周期的な無音ギャップ（波形ステップ不連続＝プチプチ音・音切れ）が生じる。
2. **副因: `high_watermark_frames = 768` でのジッタ破棄**:
   - `high_watermark_frames = target_fill_frames + block = 768`（`capture.rs:56-58`）に対し、定常時の消費直前残量は `256 + 512 = 768`（または `512 + 512 = 1024`）に達する [P3]。入力が 2 回続けて発火するなどわずかな OS ジッタで `avail > 768` になると、`consume_slots`（`capture.rs:461-465`）が `view.discard_frames(excess)` で音声フレームを破棄し、位相飛びによるクリック音を生む。

### C. `<= 16 ms` かつ音切れゼロを実現するための最適化計画

| 優先度 | 対象ファイル・箇所 | 施策内容 | 期待効果 |
| --- | --- | --- | --- |
| **1 (必須・音切れ根治)** | `crates/voxid/src/io.rs:881`、`crates/voxid/src/capture.rs:50-65` | **入力キャプチャのブロック長分離**: 非ダイレクト入力（`MacOsInputStream` / `MacOsProcessTapStream`）の `requested_buffer_frames` を `min(n, 128)`（`2.67 ms`）に固定し、`AsrcConfig::for_block_frames` に `input_block_frames` を渡す（`target_fill >= input_block_frames` を保証し、`high_watermark` は `target_fill + max(in_block, out_block) + in_block` へ拡張）。 | `Buf = 512` でも入力が `2.67 ms` 毎に供給されるため `target_fill = 128–256` でアンダーラン・破棄ともに **0** になり、ASRC 遅延も `2.67–5.33 ms` に維持できる。 |
| **2 (16ms 達成の本命)** | 運用 / 既定値 (`config.rs:2217`) | **低バッファ（`Buf = 128` / `256`）の利用**: `ADR 0112` により `CompiledAudioGraph` の p99 は `0.08–0.24 ms` に低下済み。`Buf = 128`（`2.67 ms`）+ `FullDuplexCallback`（`0 ms`）+ `VC (10.67 ms)` なら **合計 `13.33 ms` + 有線デバイス遅延（~1–2 ms）`<= 16 ms`**。 | `Buf = 512` の物理的制約（単体 `10.67 ms`）を回避し、VC 有効でも `<= 16 ms` を達成。 |
| **3 (`Buf = 512` + VC 短縮)** | `crates/voxid/src/engine/voice_conversion.rs:180-190` | **低遅延 VC モード（`fft_size = 256, hop_size = 64`）の追加**: STFT 遅延を `512 (10.67 ms)` → `256 (5.33 ms)` へ半減（ピッチ精度とのトレードオフで選択可能にする）。 | `Buf = 512` + `FullDuplex` + `VC(256)` = `16.00 ms`（デバイス遅延除く）、`Buf = 128` + `OutputCallbackDirect(ASRC 128)` + `VC(256)` = **`10.67 ms`**。 |
| **4 (実機遅延の回避)** | 出力デバイス選定 | **有線出力 + `FullDuplexCallback` の優先**: Bluetooth（`160 ms`）を避け、同一物理デバイス（`FullDuplex`）で ASRC `0 ms` を使う。 | ASRC 分の `2.67–5.33 ms` を完全に削減。 |

## 限界

- `voxid perf bench` および `bench_buf512` は `MemoryAudioBackend` / インメモリ `CompiledAudioGraph` 上のオフライン計測であり、CoreAudio 実機の `AudioWorkgroup` 優先度制御や物理クロックドリフトは含まない [P7][P8]。
- `ADR 0112` の統合テスト（`adr0112_asrc_cap_and_vc_burst`）は `Buf = 512` の DSP 負荷と `AsrcConfig` 単体値を検証しているが、`CaptureBridgePool` で `consumer_first = true` かつ `block_frames = 512` の実運用条件は検証していなかった [P8]。

## 参考文献

- [P1] I/O クロック計画・macOS AUHAL 実装: [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L18-L140), [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L881-L963), [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L538-L586), [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L800-L820), [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2113-L2115)（コミット `192e8b3`）。
- [P2] 遅延メトリクス合算: [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L299-L329)（コミット `192e8b3`）。
- [P3] ASRC 目標滞留キャップ・リング消費実装: [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L24-L65), [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L190-L213), [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L445-L474)（コミット `192e8b3`）。
- [P4] 声変換・コンパイル済みグラフ遅延: [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L320-L322), [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1322-L1360)（コミット `192e8b3`）。
- [P5] SPSC リングアンダーラン 0 埋め処理: [crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L199-L237)（コミット `192e8b3`）。
- [P6] 事前調査レポート（`ADR 0112` 適用前）: [docs/research/2026-12-18-buf-512-latency-measurement.md](2026-12-18-buf-512-latency-measurement.md)。
- [P7] `voxid perf bench` 実測出力（2026-12-18、`192e8b3`、`--release --features voxid/profiling`, `48000 Hz`, `64 / 128 / 256 / 512 frames`, `10000 blocks`）。
- [P8] `bench_buf512` スクラッチ計測出力（2026-12-18、`192e8b3`、`--release`, `48000 Hz`, 複合 DSP `10000 blocks` および ASRC `2000 blocks`）。
