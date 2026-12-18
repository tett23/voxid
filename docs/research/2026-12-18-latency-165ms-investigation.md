# voxid 165 ms 遅延原因調査レポート（2026-12-18）

## 概要

- **問い**: `voxid` の GUI トップバーに表示される推定遅延（約 `165.3 ms`）は何を合算した値であり、実音声経路のどこに遅延とボトルネックが存在するか。
- **結論**:
  1. **表示上の `165.3 ms` の直接原因（約 96.8%）は Bluetooth 出力デバイス（AirPods Pro）のデバイス遅延である**。稼働中の `voxid-gui` から IPC `Status` で取得した実値は `estimated_latency_ms = 165.33333`（`actual_buffer_frames = 256`、`device_latency_frames = 7680`、`safety_offset_frames = 0`、`graph_latency_frames = 0`、`sample_rate_hz = 48000`）であり、`7680 frames = 160.0 ms` が macOS 既定出力デバイス `AirPods Pro` の `kAudioDevicePropertyLatency` に由来する [P1][P2][P3]。
  2. **表示されていない「隠れた遅延」が実音声経路に存在する**。`io_macos.rs` が `graph_latency_frames: 0` を固定で返すため、`VoiceConversion` の STFT/OLA 遅延（`512 samples = 10.67 ms` @ 48 kHz）が `graph` に計上されていない [P4][P5]。さらに、`OutputCallbackDirect` モード時は非ダイレクト入力の ASRC SPSC リングバッファが `target_fill_frames = 2 * block_frames`（`256` 設定時 `512 frames = 10.67 ms`、上限 `high_watermark = 1024 frames = 21.33 ms`）を保持し、入力側デバイスの `device_latency_frames` / `safety_offset_frames` も `DeviceLatencyMetrics` に含まれない [P6][P7]。
  3. **CPU 演算時間そのものは 165 ms の原因ではないが、`VoiceConversion` は低バッファ化時のボトルネックになる**。`voxid perf bench`（`GainPan` のみ）の 1 ブロック処理時間は `p99 <= 8.2 µs`（予算の 0.15%）でオーバーラン 0 回だった一方、`NoiseSuppressor + Equalizer + VoiceConversion + Compressor + Limiter` 全有効時の計測では `DSP::VoiceConversionStft` が処理時間の **96.9%〜98.1%**（`128 frames` で p99 `835.0 µs`、`256 frames` で 2 hop 計 p99 `1.28〜1.45 ms`、10,000 ブロック中 `4〜17` 回のオーバーラン）を占めた [P8][P9]。
- **未確認事項**: 有線出力デバイス（`FOSTEX USB AUDIO HP-A4`、`Steinberg UR22mkII`）単独に切り替えた場合の CoreAudio `kAudioDevicePropertyLatency` / `kAudioDevicePropertySafetyOffset` 実測値、および `profiling` feature 有効化ビルドの `voxid-gui` 実機コールバックでのスパン分布は本調査では実機出力切替を行っていないため未確認。

## 測定経路

```mermaid
flowchart LR
  InDev["入力デバイス<br/>(例: Steinberg UR22mkII)<br/>[未計上: dev_in + safe_in + buf]"] --> CapCB["CoreAudio 入力コールバック<br/>MacOsInputStream"]
  CapCB --> ASRC["SPSC リング + ASRC<br/>(target_fill = 2 * block_frames<br/>= 512 frames = 10.67 ms @ 256)<br/>[未計上]"]
  ASRC --> Graph["AudioGraph / CompiledAudioGraph<br/>VoiceConversion: 512 samples (10.67 ms)<br/>NS / EQ / Comp / Lim: 0 samples<br/>[未計上: graph_latency_frames = 0 固定]"]
  Graph --> OutCB["CoreAudio 出力コールバック<br/>MacOsDirectOutputDriver<br/>(buf: 256 = 5.33 ms)"]
  OutCB --> OutDev["出力デバイス (System Default)<br/>AirPods Pro (Bluetooth)<br/>(dev: 7680 = 160.0 ms, safe: 0)"]
```

- 実線太字部（`buf:256 + dev:7680 + safe:0 + graph:0` = **7936 frames / 165.33 ms**）が GUI トップバー表示値（実測済み）[P1][P10]。
- 破線/注記部（入力デバイス遅延、ASRC `target_fill` 10.67 ms、`VoiceConversion` 10.67 ms）は実装コード上で実在するが `DeviceLatencyMetrics` に未計上の遅延経路 [P4][P5][P6]。

## 環境と方法

- **基準リビジョン**: `bf7d054`
- **OS / ハードウェア**: macOS 27.0 (Build `26A428`), Apple M1 Max (10 cores), 64 GiB RAM, `rustc 1.100.1 (20ddd0171 2026-11-25)`
- **稼働中デーモン確認**:
  - IPC ソケット `/var/folders/5t/47dyfgwj64v0jt16_pgwr8gw0000gn/T/voxid-501/engine.sock` へ `"Status"` を送信し、`AudioEngineStatus` JSON を取得 [P1]。
  - `system_profiler SPAudioDataType` で OS 既定入出力デバイスと各デバイスのサンプルレート・トランスポートを確認 [P2]。
  - `./target/release/voxid perf enable` → 2 秒待機 → `voxid perf report` → `voxid perf disable` を実行 [P11]。
- **オフラインベンチマーク (`voxid perf bench`)**:
  - 標準コマンド: `cargo run --release -p voxid-cli --features voxid/profiling -- perf bench --blocks 10000 --frames 128 --sample-rate 48000` および `--frames 256`（グラフ構成: `Input -> GainPan -> Output`、10,000 ブロック、ウォームアップなし、`MemoryAudioBackend` 使用）[P8][P12]。
  - 注意: `voxid` クレートの `profiling` feature が無効な既定ビルドでは `profile_scope!` が no-op になるため、`--features voxid/profiling` を明示して計測した [P13]。
- **DSP 複合グラフベンチマーク（`VoiceConversion` / `NoiseSuppressor` / `Equalizer` 含む）**:
  - スクラッチハーネス（`voxid` feature `fs,ipc,profiling`、`--release`）で `Input -> NoiseSuppressor -> Equalizer -> VoiceConversion (pitch=+4st, formant=+2st, mix=100%) -> Compressor -> Limiter -> Output` の直列グラフを構築し、`MemoryAudioBackend` + `ProfilerAggregator` で 10,000 ブロック（`48000 Hz`, `128 frames` / `256 frames`）を実行 [P9]。

## 結果

### 1. 稼働中 `voxid-gui` の遅延内訳（実測）

| 項目 | 値 (frames) | 時間換算 (ms @ 48 kHz) | 割合 | 取得元・根拠 |
| --- | ---: | ---: | ---: | --- |
| `actual_buffer_frames` (`buf`) | 256 | 5.333 | 3.23% | IPC `"Status"` / `config.toml` (`buffer_frames = 256`) [P1][P3] |
| `device_latency_frames` (`dev`) | 7680 | 160.000 | 96.77% | IPC `"Status"` / `AirPods Pro` (`kAudioDevicePropertyLatency`) [P1][P2][P4] |
| `safety_offset_frames` (`safe`) | 0 | 0.000 | 0.00% | IPC `"Status"` / `kAudioDevicePropertySafetyOffset` [P1][P4] |
| `graph_latency_frames` (`graph`) | 0 | 0.000 | 0.00% | IPC `"Status"`（コード上で `0` 固定）[P1][P4] |
| **GUI 表示合計 (`estimated_latency_ms`)** | **7936** | **165.333** | **100.00%** | `ACTIVE \| 48000 Hz \| 256 frames \| 165.3 ms` [P1][P10] |

### 2. コード上のアルゴリズム / バッファリング遅延（未計上分含む）

| 構成要素 | 遅延量 (samples / frames) | 時間換算 (ms @ 48 kHz) | `DeviceLatencyMetrics` への計上 | 根拠 |
| --- | ---: | ---: | --- | --- |
| `VoiceConversionProcessor` (48 kHz 以下) | 512 samples (`fft_size = 512`, `hop = 128`) | 10.667 | **未計上** (`graph = 0` 固定) | `voice_conversion.rs:14,136-138,270-278` [P5] |
| `VoiceConversionProcessor` (>48 kHz) | 1024 samples (`fft_size = 1024`, `hop = 256`) | 10.667 (@ 96 kHz) | **未計上** (`graph = 0` 固定) | `voice_conversion.rs:15,133-135,270-278` [P5] |
| `VoiceConversion` YIN F0 ウィンドウ (制御遅延) | 1024 samples (`yin_decim = 2` → 2048 相当) | 42.667 (分析ウィンドウ長) | 音声パス外（`LiveDynamic` 追従遅延） | `voice_conversion.rs:16,28-36,447-453` [P5] |
| `NoiseSuppressorState` | 0 samples (1-sample IIR 包絡線) | 0.000 | 該当なし (0) | `compiled_graph.rs:550-644` [P14] |
| `ParametricEqProcessor` / `Compressor` / `Limiter` | 0 samples (時間領域・先読みなし) | 0.000 | 該当なし (0) | `compiled_graph.rs:1815-1849,1882-1905` [P14] |
| `BinauralPannerProcessor` | 0〜512 samples (ITD 遅延リング) | 0.000〜10.667 | **未計上** | `binaural.rs:16,85-87` [P15] |
| `Delay` ノード / `InputDevice.delay_ms` | 設定値 (`0〜500 ms`) | 設定値 (`config.toml` では `0.0`) | **未計上** | `compiled_graph.rs:1044,1098`, `graph.rs:430,476` |
| 非ダイレクト入力 ASRC SPSC リング | `target_fill = 2 * block_frames` (512 @ 256) | 10.667 (上限 21.333) | **未計上** | `io.rs:18-32`, `capture.rs:47-66,396-404` [P6][P7] |

### 3. `voxid perf bench` および DSP スパン計測結果（10,000 ブロック, 48,000 Hz）

| ケース | ブロック予算 (ns) | p99 上限 / 実測 p99 (ns) | Overruns | 主要ホットスポット (Share / Self / p99) | Allocs |
| --- | ---: | ---: | ---: | --- | ---: |
| `voxid perf bench` (`GainPan`, 128 frames) [P8] | 2,666,667 | hist upper: 4,095 | 0 | `CompiledAudioGraph::process_block` (34.4%, Total 27.28 ms, p99 2,000 ns) | 0 |
| `voxid perf bench` (`GainPan`, 256 frames) [P8] | 5,333,334 | hist upper: 8,191 | 0 | `CompiledAudioGraph::process_block` (46.1%, Total 33.42 ms, p99 6,125 ns) | 0 |
| DSP 複合 `CompiledAudioGraph` (NS+EQ+VC+Comp+Lim, 128 frames) [P9] | 2,666,667 | hist upper: 1,048,575 / graph p99: 847,667 | 0 | `DSP::VoiceConversionStft` (98.0%, 1.00 call/blk, Self 5.318 s, p99 835,042 ns) | 0 |
| DSP 複合 `CompiledAudioGraph` (NS+EQ+VC+Comp+Lim, 256 frames) [P9] | 5,333,334 | hist upper: 2,097,151 / graph p99: 1,275,791 | 17 | `DSP::VoiceConversionStft` (98.1%, 2.00 calls/blk, Self 11.040 s, p99 658,250 ns) | 0 |
| DSP 複合 `AudioGraph + CompiledAudioGraph` (256 frames) [P9] | 5,333,334 | hist upper: 2,097,151 / graph p99: 1,454,292 | 4 | `DSP::VoiceConversionStft` (96.9%, 2.00 calls/blk, Self 10.828 s, p99 695,625 ns) | 0 |

その他の DSP スパン（`AudioGraph + CompiledAudioGraph`, 256 frames, 10,000 ブロック）:
- `DSP::NoiseSuppressor`: Share `0.4%`, Self `48,038,183 ns` (平均 `4.80 µs/block`, p99 `5,292 ns`)
- `DSP::ParametricEq`: Share `0.4%`, 4 calls/block, Self `46,582,144 ns` (平均 `4.66 µs/block`, p99 `4,542 ns`)
- `CompiledNode::Input` / `Output`: 各 `0.0%`, p99 `792 ns` / `834 ns`

## 詳細と再現

### A. GUI トップバー表示と CoreAudio 遅延取得の仕組み

`crates/voxid-gui/src/app.rs:4748-4758` は `AudioEngineStatus` の `estimated_latency_ms` と `latency_metrics` を `"{} | {} Hz | {} frames | {:.1} ms (buf:{} dev:{} safe:{} graph:{})"` として描画する [P10]。`AudioEngineStatus::estimated_latency_ms` は `crates/voxid/src/ui_state/mod.rs:275-282` の `DeviceLatencyMetrics::total_latency_ms` で `(actual_buffer_frames + device_latency_frames + safety_offset_frames + graph_latency_frames) * 1000.0 / sample_rate_hz` として算出される [P16]。

`config.toml` では `monitor_device = "System Default"` かつ物理出力 `out-2` (`FOSTEX USB AUDIO HP-A4`) が `enabled = false`、`out-3`/`out-4` が `virtual` である [P3]。`select_clock_plan_with_resolver`（`crates/voxid/src/io.rs:71-77`）は `monitor_device = "System Default"` を優先して `master_output_uid = None` を返し、`MacOsDirectOutputDriver::open_recoverable`（`crates/voxid/src/io_macos.rs:1028-1029`）が OS 既定出力デバイス（`AirPods Pro`）に対して `configure_device_buffer_and_query_metrics(dev_id, 256, false)` を呼ぶ [P4][P7]。ここで Bluetooth A2DP 出力固有の `kAudioDevicePropertyLatency = 7680`（160.0 ms）が取得され、`256 + 7680 = 7936 frames`（**165.33 ms**）となる [P1][P2]。

なお、現行 `config.toml` では `node-vc-1`（`voice_conversion`）が `[[graph.nodes]]` に存在するものの、`[[graph.edges]]` 上で他ノードと接続されていない状態であり、もし接続した場合はさらに `+512 samples`（`+10.67 ms`）の実遅延が加わる [P3][P5]。

### B. 最適化・遅延削減のボトルネック候補

1. **モニター出力デバイスの変更（最重要・即時効果: -160 ms）**:
   `monitor_device = "System Default"` が Bluetooth デバイス（`AirPods Pro`、`dev:7680`）を指していることが 165.3 ms の 96.8% を占める [P1][P2]。有線オーディオインターフェース（`FOSTEX USB AUDIO HP-A4` や `Steinberg UR22mkII`）を `monitor_device` に指定すれば Bluetooth 出力遅延 160 ms を解消できる。さらに `Steinberg UR22mkII` を入出力双方に指定すると `IoClockMode::FullDuplexCallback` が有効になり、入力 SPSC + ASRC リングもバイパスされる [P7]。
2. **非ダイレクト入力の ASRC 目標バッファ量（`target_fill_frames`）の削減（-5.3〜-10.7 ms）**:
   `crates/voxid/src/capture.rs:52` は `target_fill_frames = 2 * block_frames`（`256` 設定時 `512 frames = 10.67 ms`）を既定としている [P6]。ジッタが小さい環境では `1 * block_frames`（例: `256` または `128`）への引き下げや設定可能化により SPSC 滞留遅延を半減できる余地がある。
3. **ハードウェアバッファサイズ `buffer_frames` の引き下げ（`256` → `128` / `64`）**:
   `config.toml` の `256 frames`（5.33 ms）を `128 frames`（2.67 ms）または `64 frames`（1.33 ms）に下げることで入出力バッファ遅延を削減できる [P3]。ただし後述の `VoiceConversionStft` の p99 演算時間に注意が必要である。
4. **`VoiceConversionProcessor` の STFT ウィンドウ長と CPU 負荷の最適化（-5.3 ms + xrun 耐性向上）**:
   `VoiceConversionProcessor` は `fft_size = 512`（10.67 ms 遅延）で、1 hop あたり p99 `658〜835 µs`（256 frames では 2 hop/block で p99 `1.28〜1.45 ms`、10,000 blocks 中 `4〜17` 回のオーバーラン）を消費する [P5][P9]。`buffer_frames = 64`（予算 `1.33 ms`）へ下げると `VoiceConversion` のホップ実行ブロックで p99 が予算の 60% 超に達するため、SIMD 化・YIN 間引き計算の分散やホップ処理の軽量化が必要となる。
5. **遅延可視化とプロファイラ計測経路の是正**:
   `io_macos.rs:373, 406` の `graph_latency_frames: 0` 固定を改め、`CompiledAudioGraph` / `AudioGraph` のアルゴリズム遅延と ASRC `target_fill_frames`、入力デバイス遅延を計測・表示に含めるべきである [P4][P6]。また、`DirectCallbackProcessor`（`io.rs:291`）が `ProfilerAggregator::record_block_duration` を呼ばないため、実機稼働中に `voxid perf report` で `Blocks: total=0` となる点も計測改善対象である [P7][P11]。

### C. 再現コマンド

```sh
# 1. 稼働中デーモンの AudioEngineStatus (IPC) 取得
python3 -c '
import os, socket, glob
for s in glob.glob(os.path.join(os.environ.get("TMPDIR", "/tmp"), "voxid-*", "engine.sock")):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as c:
        c.connect(s); c.sendall(b"\"Status\"\n"); print(c.recv(4096).decode())
'

# 2. voxid perf bench (profiling feature 有効化)
cargo run --release -p voxid-cli --features voxid/profiling -- perf bench --blocks 10000 --frames 128 --sample-rate 48000
cargo run --release -p voxid-cli --features voxid/profiling -- perf bench --blocks 10000 --frames 256 --sample-rate 48000
```

## 限界

- 稼働中の `voxid-gui` は `profiling` feature 無効かつ `DirectCallbackProcessor` 経由で動作しているため、`voxid perf enable` → `voxid perf report` ではスパンおよびブロック統計が `0` となった（そのため、ノード別スパン実測には `MemoryAudioBackend` 上のオフラインベンチマークを使用した）[P9][P11]。
- 本レポートでは `FOSTEX USB AUDIO HP-A4` や `Steinberg UR22mkII` への実機モニター出力切り替えは実行していないため、それら有線デバイスの `kAudioDevicePropertyLatency` 実値は未計測（推測に基づく推定のみ避け、未確認として扱う）。
- スクラッチ DSP ベンチマーク（`bench_dsp`）は `MemoryAudioBackend` 上で正弦波 165 Hz を入力したオフライン単体計測であり、実機 CoreAudio コールバックの割り込みジッタや OS スケジューリング遅延は含まない。

## 参考文献

- [P1] 稼働中 `voxid-gui` IPC `"Status"` 応答（2026-12-18 実測, `/var/folders/5t/47dyfgwj64v0jt16_pgwr8gw0000gn/T/voxid-501/engine.sock`）。
- [P2] macOS `system_profiler SPAudioDataType` 出力（2026-12-18 実測, `AirPods Pro` が `Default Output Device: Yes`）。
- [P3] voxid 設定ファイル: [config.toml](../../config.toml#L1-L152), [config.toml](../../config.toml#L304-L440)（コミット `bf7d054` 作業ツリー）。
- [P4] macOS CoreAudio 遅延取得: [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L362-L408), [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1028-L1029)（コミット `bf7d054`）。
- [P5] 声変換 DSP 実装: [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L14-L36), [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L131-L139), [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L270-L278)（コミット `bf7d054`）。
- [P6] ASRC / キャプチャリング実装: [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L25-L67), [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L396-L404)（コミット `bf7d054`）。
- [P7] I/O クロック計画・直接駆動: [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L18-L32), [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L70-L140), [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L291-L299)（コミット `bf7d054`）。
- [P8] `voxid perf bench` 実測出力（2026-12-18、`--features voxid/profiling`, `128/256 frames`, `10000 blocks`）。
- [P9] DSP 複合ベンチマーク (`bench_dsp`) 実測出力（2026-12-18、`MemoryAudioBackend`, `NS+EQ+VC+Comp+Lim`, `128/256 frames`, `10000 blocks`）。
- [P10] GUI トップバー描画: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4746-L4758)（コミット `bf7d054`）。
- [P11] 稼働中デーモンへの `voxid perf enable/report/disable` 出力（2026-12-18 実測、`Blocks: total=0`）。
- [P12] `voxid perf` CLI 実装: [crates/voxid-cli/src/perf_cmd.rs](../../crates/voxid-cli/src/perf_cmd.rs#L207-L291)（コミット `bf7d054`）。
- [P13] プロファイラマクロ定義: [crates/voxid/src/profiler/mod.rs](../../crates/voxid/src/profiler/mod.rs#L114-L120)（コミット `bf7d054`）。
- [P14] ノイズ抑制・EQ・リミッタ実装: [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L550-L644), [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1815-L1905)（コミット `bf7d054`）。
- [P15] バイノーラルパンナー実装: [crates/voxid/src/engine/binaural.rs](../../crates/voxid/src/engine/binaural.rs#L16-L87)（コミット `bf7d054`）。
- [P16] 遅延メトリクス合算式: [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L265-L283)（コミット `bf7d054`）。
