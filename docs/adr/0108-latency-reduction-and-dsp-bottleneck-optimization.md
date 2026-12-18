# ADR 0108: 遅延削減、計測是正および声変換 DSP ボトルネック最適化

Status: proposed

## 文脈

2026 年 12 月 18 日の実機遅延調査（[voxid 165 ms 遅延原因調査レポート](../research/2026-12-18-latency-165ms-investigation.md)）により、稼働中の `voxid-gui` が表示する `165.3 ms` の遅延内訳と、表示に現れない隠れた遅延および低バッファ化時の DSP ボトルネックが特定された。
調査では、表示上の `165.3 ms` のうち `96.8%` が既定出力の Bluetooth デバイス遅延であり、残りの実音声経路にも未計上のバッファ遅延と `VoiceConversionStft` の高負荷が存在することが判明した。

一方、[ロードマップ](../roadmap.md)では `v1.0.0-rc.4` に SIMD とインラインアセンブリによる DSP 高速化と遅延削減が位置付けられている。
しかし、調査で特定されたボトルネックのうち、ASRC バッファ量の引き下げ、高遅延デバイスの警告表示、遅延メトリクスとプロファイラの計測是正、および `VoiceConversionStft` のアルゴリズム的 CPU 削減は、`v1.0.0-rc.4` を待たずに実装できる。

そのため、本 ADR では `v1.0.0-rc.4` の SIMD 高速化に先行して実施する遅延削減、計測是正および CPU 負荷最適化の方針と不変条件を定める。

## 調査した事項

稼働中の `voxid-gui` から IPC `"Status"` で取得した遅延メトリクスは `estimated_latency_ms = 165.33333` であり、内訳は `actual_buffer_frames = 256`、`device_latency_frames = 7680`、`safety_offset_frames = 0`、`graph_latency_frames = 0`、`sample_rate_hz = 48000` であった（[2026-12-18-latency-165ms-investigation.md](../research/2026-12-18-latency-165ms-investigation.md)）。
`7680 frames`（`160.0 ms`）は、`monitor_device = "System Default"` により選択された Bluetooth 出力デバイス `AirPods Pro` の `kAudioDevicePropertyLatency` に由来する。

`crates/voxid/src/io_macos.rs` の `configure_device_buffer_and_query_metrics`（362 行目から 408 行目）は、`graph_latency_frames: 0` を固定値で返しており、入力デバイスの遅延も `DeviceLatencyMetrics` に含めていない。
また、`crates/voxid/src/io.rs` の `select_clock_plan_with_resolver`（61 行目から 140 行目）は、有効な物理入力とマスター物理出力が同一デバイス UID の場合のみ `IoClockMode::FullDuplexCallback` を選択し、それ以外は `IoClockMode::OutputCallbackDirect` を選択する。

非ダイレクト入力の ASRC SPSC リングバッファでは、`crates/voxid/src/capture.rs` の `AsrcConfig::for_block_frames`（47 行目から 66 行目）が `target_fill_frames = 2 * block_frames` および `high_watermark_frames = target_fill_frames + 2 * block_frames` を既定値としている。
`block_frames = 256`（`48000 Hz`）の設定では、`target_fill_frames = 512 frames`（`10.67 ms`）、上限 `high_watermark_frames = 1024 frames`（`21.33 ms`）の滞留遅延が音声経路に発生する。

プロファイラ計測については、`crates/voxid/src/engine/runtime.rs`（524 行目）が `ProfilerAggregator::record_block_duration` を呼び出している一方、`crates/voxid/src/io.rs` の `DirectCallbackProcessor::process_single_chunk`（277 行目から 314 行目）は同メソッドを呼び出していない。
その結果、`FullDuplexCallback` または `OutputCallbackDirect` で稼働中の `voxid-gui` に対し `voxid perf report` を実行しても、ブロック統計が `0` になる（[2026-12-18-latency-165ms-investigation.md](../research/2026-12-18-latency-165ms-investigation.md)）。

`VoiceConversionProcessor`（`crates/voxid/src/engine/voice_conversion.rs`）は、`48000 Hz` 以下で `fft_size = 512`（`hop_size = 128`、アルゴリズム遅延 `512 samples` = `10.67 ms`）、`48000 Hz` 超で `fft_size = 1024`（`hop_size = 256`）を使用する（14 行目から 15 行目、131 行目から 139 行目、270 行目から 278 行目）。
`process_hop`（474 行目から 741 行目）は毎ホップで `estimate_yin_f0`（`YIN_WINDOW_SIZE = 1024`、`48000 Hz` 時は `yin_decim = 2`）と 4 回の `fft_in_place`（分析、ケプストラム逆 FFT、ケプストラム順 FFT、合成）を無条件に実行する。
オフライン複合グラフベンチマーク（`NoiseSuppressor + Equalizer + VoiceConversion + Compressor + Limiter`、`48000 Hz`、10,000 ブロック）では、`DSP::VoiceConversionStft` が総処理時間の `96.9%` から `98.1%`（p99 `658` から `835 µs/hop`）を占め、`256 frames`（2 hop/block、ブロック予算 `5,333,334 ns`）時に `4` 回から `17` 回のオーバーランが発生した（アロケーションは `0` 回）。

予算一覧（[budgets.md](../budgets.md)）を確認したところ、現在の登録項目は通常 CI 実行時間（`<= 300 s`）とテストスキップ数（`<= 0` 件）の 2 件であり、DSP ブロック処理時間の予算はまだ登録されていない。

## 実装すること

本 ADR では、次の 4 項目を実装する。

1. **ASRC 目標バッファ量の削減**:
   `AsrcConfig::for_block_frames`（`crates/voxid/src/capture.rs`）の既定 `target_fill_frames` を `2 * block_frames` から `1 * block_frames` へ引き下げ、`high_watermark_frames` を `target_fill_frames + block_frames`（下限はリング容量に応じた安全値）へ縮小する。
   また、設定値または初期化オプションで `target_fill_frames` の倍率またはフレーム数を上書きできるようにし、ジッタの小さい環境での非ダイレクト入力遅延を半減する。

2. **高遅延モニターデバイスの警告表示と有線および全二重の推奨**:
   出力側の `device_latency_frames` が閾値（`sample_rate_hz / 100` フレーム、すなわち `10.0 ms` 超、`48000 Hz` では `480 frames` 超）を超える場合、GUI のトップバーまたはステータス領域に高遅延警告を表示する。
   警告には、検出した `device_latency_frames` とミリ秒換算値、有線オーディオデバイスへの切り替え推奨、および入出力を同一デバイスに揃えて `IoClockMode::FullDuplexCallback`（[ADR 0022](0022-callback-driven-low-latency-audio-io.md)）を有効化する案内を含める。

3. **遅延メトリクスとプロファイラ計測経路の是正**:
   `DeviceLatencyMetrics`（`crates/voxid/src/ui_state/mod.rs`）の `graph_latency_frames` に、グラフ内の有効な DSP ノードが持つアルゴリズム遅延（`VoiceConversionProcessor::latency_samples`、`BinauralPannerProcessor` の ITD 遅延、`Delay` ノード設定値などの経路最大または直列合算値）を設定し、`io_macos.rs` の `0` 固定を廃止する。
   さらに、`DeviceLatencyMetrics` に入力側デバイス遅延（`input_device_latency_frames`）と非ダイレクト入力時の ASRC 目標残量（`asrc_buffer_frames`）を追加し、`total_latency_ms` に合算して隠れた遅延を可視化する。
   あわせて、`DirectCallbackProcessor::process_single_chunk`（`crates/voxid/src/io.rs`）でブロック処理時間を計測し、プロファイラ有効時（`profiling` feature または実行時有効化）に `ProfilerAggregator::record_block_duration`（[ADR 0017](0017-embedded-profiler-and-telemetry.md)、[ADR 0054](0054-profiler-gui-and-dsp-granular-spans.md)）へ記録する。

4. **`VoiceConversionStft` のアルゴリズム的 CPU 削減（ゼロアロケーション維持）**:
   `VoiceConversionProcessor`（`crates/voxid/src/engine/voice_conversion.rs`）に対し、オーディオコールバック内のヒープアロケーション `0` 回およびロックフリーを維持したまま、次の最適化を導入して `48000 Hz`、`256 frames` 条件のオーバーランを `0` 回に抑える。
   第一に、無音区間（入力エネルギーが閾値未満）および無変換設定時（`mix_pct <= 0.0`、または実効のピッチ、フォルマント、スペクトルチルト、ブレス量がすべて無変換）には、`process_hop` 内の FFT、ケプストラムおよび位相ロック処理をスキップし、遅延整合済みのドライ信号（`dry_ring`）を出力する。
   第二に、`estimate_yin_f0` の実行を毎ホップから間引き（例として 2 ホップから 4 ホップに 1 回）、非更新ホップでは直前の `live_f0_hz` と `live_voiced_prob` を保持して再利用する。
   第三に、実数入力の共役対称性を利用した FFT 演算およびケプストラム対称部の冗長演算を削減し、無効果オプション（`spectral_tilt_db` や `breathiness_pct` が実質 `0` の場合）の対数および三角関数呼び出しを省略する。

## 実装しないこと

- ARM64 NEON や x86_64 AVX2 などの SIMD 命令およびインラインアセンブリによる DSP カーネルの実装は、[ロードマップ](../roadmap.md)の `v1.0.0-rc.4` で扱うため本 ADR では実装しない。
- `VoiceConversionProcessor` の `fft_size` 自体の縮小（例として `512` から `256` への変更）は音質と周波数分解能のトレードオフ評価が別途必要であるため、本 ADR では実装しない。
- Bluetooth A2DP デバイス自体のハードウェアおよびプロトコル遅延の短縮はアプリケーション層で制御できないため、対象外とする。

## 型とデータ構造

`DeviceLatencyMetrics`（`crates/voxid/src/ui_state/mod.rs`）に、入力側デバイス遅延と ASRC 目標バッファ量を表現するフィールドを追加する。
既存の JSON IPC 応答および状態復元との後方互換を保つため、新規フィールドには `#[serde(default)]` を付与する。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct DeviceLatencyMetrics {
    pub actual_buffer_frames: u32,
    pub device_latency_frames: u32,
    pub safety_offset_frames: u32,
    pub graph_latency_frames: u32,
    #[serde(default)]
    pub input_device_latency_frames: u32,
    #[serde(default)]
    pub asrc_buffer_frames: u32,
}
```

高遅延出力デバイスの判定は、`DeviceLatencyMetrics` 上の純粋関数として定義し、GUI とテストの双方から同一の閾値判定を参照できるようにする。

```rust
impl DeviceLatencyMetrics {
    #[must_use]
    pub fn is_high_output_device_latency(self, sample_rate_hz: u32) -> bool {
        let threshold_frames = sample_rate_hz.max(1) / 100; // 10.0 ms
        self.device_latency_frames > threshold_frames
    }
}
```

## 不変条件

- `I1`: `AsrcConfig::for_block_frames(block_frames, ring_capacity_frames)` は、任意の正の `block_frames` と `ring_capacity_frames >= 2` に対して `1 <= target_fill_frames <= high_watermark_frames <= ring_capacity_frames` を満たし、`ring_capacity_frames >= 2 * block_frames` のとき `target_fill_frames == block_frames` を返す。
- `I2`: `DeviceLatencyMetrics::total_latency_ms(sample_rate_hz)` は、`actual_buffer_frames + device_latency_frames + safety_offset_frames + graph_latency_frames + input_device_latency_frames + asrc_buffer_frames` の総フレーム数を `sample_rate_hz.max(1)` で除したミリ秒値を返す。
- `I3`: `DeviceLatencyMetrics::is_high_output_device_latency(sample_rate_hz)` は、`device_latency_frames > sample_rate_hz.max(1) / 100` のときのみ `true` を返し、境界値以下では `false` を返す。
- `I4`: `VoiceConversionProcessor::process_block` は、無音バイパス時、無変換バイパス時および YIN 更新間引き時のいずれにおいてもヒープアロケーションを `0` 回に保ち、有限でない浮動小数点数（`NaN` や無限大）を出力しない。
- `I5`: `profiling` feature 有効時かつプロファイラが有効な状態で `DirectCallbackProcessor::process_single_chunk` を 1 回実行するごとに、`ProfilerAggregator` の記録対象ブロック数がちょうど `1` 増加する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `block_frames = 256, ring_capacity_frames = 4096` | `target_fill_frames == 256`, `high_watermark_frames == 512` | `I1` |
| `block_frames = 128, ring_capacity_frames = 128` | `target_fill_frames == 64`, `high_watermark_frames == 128` | `I1` |
| 全メトリクス項目が `0`、`sample_rate_hz = 48000` | `total_latency_ms == 0.0` | `I2` |
| `buf=256, dev=7680, safe=0, graph=512, in_dev=128, asrc=256`, `sr=48000` | `total_latency_ms == (8832 * 1000.0) / 48000.0` | `I2` |
| `device_latency_frames = 480`, `sample_rate_hz = 48000` | `is_high_output_device_latency == false` | `I3` |
| `device_latency_frames = 481`, `sample_rate_hz = 48000` | `is_high_output_device_latency == true` | `I3` |
| 無音入力（`0.0`）または `mix_pct = 0.0` の連続ブロック処理 | アロケーション `0` 回、全出力サンプルが有限値 | `I4` |
| `DirectCallbackProcessor::process_single_chunk` を 10 回呼び出し | 記録されたブロック数が `10` 増加する | `I5` |

## 受けいれ条件

- `A1`: `AsrcConfig::for_block_frames` の既定 `target_fill_frames` が `block_frames`（リング容量が十分な場合）になり、非ダイレクト入力の ASRC 滞留遅延が従来比で半減している。
- `A2`: `device_latency_frames > sample_rate_hz / 100` のとき、GUI 上に遅延フレーム数、ミリ秒換算値、有線出力への切り替え推奨および `FullDuplexCallback` 推奨の警告が表示される。
- `A3`: `VoiceConversion` ノードを有効化したグラフで `graph_latency_frames > 0`（`48000 Hz` 時は `512` 以上）が `DeviceLatencyMetrics` に計上され、非ダイレクト入力時は `asrc_buffer_frames` が計上される。
- `A4`: `DirectCallbackProcessor` 経路の実行中に `voxid perf enable` と `voxid perf report` を実行したとき、`Blocks: total > 0` として実ブロック統計が取得できる。
- `A5`: `--features voxid/profiling` を有効化した `48000 Hz`、`256 frames`、10,000 ブロックの複合グラフベンチマーク（`NoiseSuppressor + Equalizer + VoiceConversion + Compressor + Limiter`）において、`DSP::VoiceConversionStft` のオーバーランが `0` 回かつアロケーション `0` 回である。

## テスト設計

自動テストは、各不変条件と受けいれ条件の番号を先頭に付けたテスト名で実装する。

- `ADR 0108 I1: AsrcConfig::for_block_frames defaults target_fill_frames to block_frames`（単体テスト、境界ケース `ring_capacity_frames < 2 * block_frames` を含む）
- `ADR 0108 I2, I3: DeviceLatencyMetrics sums all latency fields and detects high output device latency`（単体テスト、境界値 `480` と `481` を検証）
- `ADR 0108 I4: VoiceConversionProcessor bypasses silence and identity transform with zero allocations`（単体テスト、無音と無変換と `NaN` 入力を検証）
- `ADR 0108 I5, A4: DirectCallbackProcessor records block duration to ProfilerAggregator`（結合テスト、`MemoryIoDriver` または `DirectCallbackProcessor` でブロック統計記録を検証）
- `ADR 0108 A3: audio graph latency and asrc buffer frames are reflected in DeviceLatencyMetrics`（結合テスト、`VoiceConversion` 有効グラフと非ダイレクト入力の合算値を検証）
- `ADR 0108 A5: composite DSP benchmark completes 10000 blocks at 256 frames with zero overruns`（ベンチマークまたは結合テスト、実機確認とあわせて計測）
- 手動確認（`A2`）: GUI を起動し、Bluetooth 出力デバイス（`AirPods Pro` など `480 frames` 超）をモニターデバイスに選択した状態で高遅延警告と有線推奨案内が表示され、有線デバイスへ切り替えると警告が消えることを目視確認する。

## トレードオフ

`target_fill_frames` を `2 * block_frames` から `1 * block_frames` へ半減すると、遅延は半減する一方で、入力側 OS スレッドのコールバックジッタに対する吸収余裕が減少する。
ジッタが大きい環境ではアンダーランが増える可能性があるため、設定による倍率調整の余地を残して安全側に切り替えられるようにした。

また、`VoiceConversionProcessor` の YIN F0 推定を間引くことで CPU 負荷を大幅に削減できる一方、`LiveDynamic` モードにおけるピッチ追従の応答分解能は `2.67 ms` から間引き間隔（`5.33 ms` から `10.67 ms`）へわずかに低下する。
しかし、人間の発話における基本周波数の変化速度に対して `10 ms` 以下の追従間隔は実務上十分な滑らかさを保ち、オーバーラン解消の利益が上回る。

さらに、`DeviceLatencyMetrics` に入力側遅延とグラフ遅延および ASRC 遅延をすべて合算することで、従来は隠れていた遅延が GUI 上の合計値に上乗せされる。
見かけ上の表示数値は増えるが、実音声経路の正確な遅延を把握して適切なバッファ設定やデバイス選択を判断するために必要な是正である。

## 参考文献

- [voxid 165 ms 遅延原因調査レポート（2026-12-18）](../research/2026-12-18-latency-165ms-investigation.md)
- [voxid ロードマップ](../roadmap.md)
- [予算の一覧](../budgets.md)
- [ADR 0017: 組み込みプロファイラとテレメトリ](0017-embedded-profiler-and-telemetry.md)
- [ADR 0022: コールバック駆動低遅延オーディオ I/O](0022-callback-driven-low-latency-audio-io.md)
- [ADR 0023: ハードウェアバッファサイズと遅延メトリクス](0023-hardware-buffer-size-and-latency-metrics.md)
- [ADR 0025: 非同期入力向け適応 ASRC](0025-adaptive-asrc-for-async-inputs.md)
- [ADR 0038: 声変換エンジンとプロファイル管理](0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0054: プロファイラ GUI と DSP 粒度スパン](0054-profiler-gui-and-dsp-granular-spans.md)
- [ADR 0085: 声変換 DSP 品質と萌え・イケメン調整](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)
