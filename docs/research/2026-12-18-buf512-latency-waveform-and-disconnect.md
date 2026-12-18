# `Buf = 512` 遅延 29.5 ms・無波形（Steinberg UR22mkII / FOSTEX）・AirPods Pro 切断時 DEGRADED 調査レポート（2026-12-18）

## 概要

- **対象リビジョン**: `1c3e46c22397f0332a293fb93f3317fb194d5bbe`（`main`、未コミット作業ツリー上の `config.toml` / `profiles/moe-voice.toml` を含む）
- **問いと結論**:
  1. **`Buf = 512` 時の総遅延 `29.5 ms` (`buf:512 dev:13 safe:13 graph:512 in_dev:240 asrc:128`) の内訳と `<= 16 ms` / `<= 5 ms` の実現可能性**:
     - `DeviceLatencyMetrics::total_latency_ms`（`crates/voxid/src/ui_state/mod.rs:313-322`）は `512 + 13 + 13 + 512 + 240 + 128 = 1,418 frames` を `48,000 Hz` で除し、`29.542 ms`（表示 `29.5 ms`）を算出している [P1][P2]。
     - **数学的に `Buf = 512` で `<= 5 ms` は不可能**: 出力バッファ単体 `actual_buffer_frames = 512` だけで `512 / 48,000 = 10.667 ms`（`5 ms` 上限の 2.13 倍）を消費するため、他要素がすべて `0` でも達成できない [P2]。`<= 5 ms`（`<= 240 frames`）には `Buf = 64`（`1.333 ms`）または `Buf = 128`（`2.667 ms`）＋ VC 無効／バイパス＋ `FullDuplexCallback`（`asrc = 0` 修正後）が必要である。
     - **`Buf = 512` で `<= 16 ms`（`<= 768 frames`）の条件**: `actual_buffer_frames = 512` の時点で残余予算は `256 frames`（`5.333 ms`）しかない。`VoiceConversionLatencyMode::LowLatency`（`fft_size = 256` = `5.333 ms`）単体でも `512 + 256 = 768 frames = 16.000 ms` に達するため、実機ハードウェア遅延（`dev:13 + safe:13 + in_dev:68` = `94 frames` = `1.958 ms`）を含めると VC 有効のまま `<= 16 ms` を満たすには `buffer_frames` を `128` または `256` へ下げる必要がある（例: `Buf = 128` + `VC LowLatency` + `asrc:128` + 有線機器 = `606 frames` = `12.625 ms`、`bench_probe` 実測で `CompiledAudioGraph::process_block` p99 = `0.193 ms` / `0` オーバーラン）。さらに現状の `config.toml:418-460, 663` では `node-vc-1` と `node-vp-1` の両方が `Standard` で直列有効化されており、`graph_latency_frames = 1024`（`21.333 ms`）まで増加しているほか、`LowLatency` モードは `edit.rs` / `GraphNodeParamKey` / `voxid-gui` から設定できない [P3][P4][P5]。
  2. **`Steinberg UR22mkII`（マイク `in-4`）および `FOSTEX USB AUDIO HP-A4`（`out-2`）が無波形／停止になり、`AirPods Pro`（`out-5`）は動く理由**:
     - **`AirPods Pro`（`out-5`）が動く理由**: `out-5`（`config.toml:171-178`）および `out-out-5`（`config.toml:504-510`）が `enabled = true` であり、`AudioGraph::process_block` は継続稼働して `in-3`（System Audio）や `in-5`（BGM Loop, `auto_play = true`）を `outputs[3]` へ出力し、`metering_tap` が非ゼロ波形を記録しているためである（オフライン再現 `ChannelId(10003)` ピーク `0.00945`）[P1][P6][P7]。`out-5` が OS 既定出力の状態で切断されても、`IoStallMonitor`（`500 ms` 閾値、`io.rs:1530`）が `poll_io_stall_recovery`（`bridge.rs:2746-2767`）経由でドライバを新しい既定出力へ再起動する。
     - **`FOSTEX`（`out-2`）が無波形になる理由**: `config.toml:146`（`out-2.enabled = false`）、`config.toml:466`（`out-out-2.enabled = false`）、`config.toml:714`（`waveform_scope = "enabled_only"`）の三重の無効化により、(a) `visible_waveform_channels()`（`ui_state/mod.rs:936-943`）が UI から `out-2` を完全に非表示にし、(b) `waveform_scope = "all"` に切り替えても `CompiledAudioGraph`（`compiled_graph.rs:1948-1957`）と `config_to_snapshot`（`runtime.rs:100`）が `out-2` 出力バッファを `0.0` にするため、`metering_tap`（`graph.rs:956-962`）は常に無音バケット（`ChannelId(10000)` ピーク `0.0`）のみを送出する [P1][P4][P6][P7]。
     - **`Steinberg UR22mkII`（`in-4`, `44,100 Hz`）の入力波形が動かない理由**:
       - **主因（実機 AUHAL プローブで確定）**: `config.toml:4` が `monitor_device = "System Default"` であるため、AirPods Pro 切断時や macOS 既定出力が `Steinberg UR22mkII` に切り替わった際（`coreaudiod` ログ `19:45:35` で実測）、`select_clock_plan_with_resolver`（`io.rs:209-237`）が `IoClockMode::FullDuplexCallback` を選択する。`MacOsFullDuplexStream::open_recoverable`（`io_macos.rs:1842-1851, 1976`）は Bus 1（入力側）を `44,100 Hz`、Bus 0（出力側）を `48,000 Hz` で初期化する（初期化自体は成功 `0`）が、`full_duplex_render_callback`（`io_macos.rs:1754-1766`）内の **`AudioUnitRender(..., bus=1, ...)` が全コールバックで `OSStatus = -10863`（`kAudioUnitErr_CannotDoInCurrentContext`）を返して失敗**し、1764–1766 行目がエラーを握りつぶして `input_scratch` を `[0.0, 0.0]` で埋める [P8][P9]。これにより `AudioGraph::process_block` は `in-3` / `in-5` → `out-5` を動かし続けたまま、`in-4` のみ完全な無音となる。
       - **`OutputCallbackDirect` 経路の確認**: `FOSTEX` または `AirPods Pro` が既定出力のときの `MacOsInputStream`（`44,100 Hz`）単体では、`AudioUnitRender` は正常動作し（実機 `maxL = 0.0457` = `-26.8 dBFS`、Ch 2 `-88.2 dBFS`）、`CaptureBridgePool` の 44.1→48 kHz リサンプラ経由で `ChannelId(1)` に非ゼロ波形バケット（`0.0354`）が出ることを実測確認した [P7][P9]。
  3. **`AirPods Pro`（`in-7`）切断で `DEGRADED ... capture stream open failed for input 'in-7' (30-A7-F5-2A-AD-E3:input)` になる理由**:
     - `PlatformAudioIoDriver::start_with_config_recoverable`（`crates/voxid/src/io.rs:1211-1240`）および `start_timer_fallback_inner`（`io.rs:1344-1372`）が `inp.enabled` を検査せず、`config.toml:119` で `enabled = false` の `in-7` に対しても `open_macos_capture_stream` を呼ぶためである（[ADR 0129](../adr/0129-fix-device-mute-mon-audio-and-waveform-drop.md) による事前オープン設計の副作用）[P8][P10]。
     - 切断状態で `MacOsInputStream::open`（`io_macos.rs:1143-1148`）が失敗すると、`io.rs:1225-1237` が `mark_faulted()`・`self.faulted_slots += 1`・`self.warnings.push(...)` を実行し、`GuiEngineBridge::is_audio_degraded()`（`bridge.rs:3698`）および `VoxidApp::is_top_bar_degraded()`（`app.rs:2807-2812, 5384-5385`）がトップバーを `DEGRADED` 表示にする [P8][P11]。さらに接続中であっても `in-7` を無条件に開くため、`coreaudiod` 上で `BluetoothHALPlugIn_StartIO` が発火（`19:35:18.343` 実測）して AirPods Pro が 24 kHz HFP/SCO モードへ落ち、`in_dev:240`（`5.0 ms`）が遅延表示へ混入する要因にもなっていた [P9]。

## 測定経路・因果フロー

```mermaid
flowchart LR
  subgraph Capture["入力キャプチャ (io.rs / io_macos.rs)"]
    In4["in-4: Steinberg UR22mkII<br/>44,100 Hz (ch:2)"]
    In7["in-7: AirPods Pro (enabled=false)<br/>24,000 Hz / 切断時未検出"]
    In3["in-3: System Audio (ProcessTap)<br/>+ in-5: BGM Loop (auto_play=true)"]
  end

  Mode{"IoClockMode<br/>(io.rs:209-237)"}
  In4 --> Mode
  In7 -->|"io.rs:1211 enabled未検査でopen"| OpenIn7["接続中: HFP 24kHz化 + in_dev=240<br/>切断時: Err -> faulted_slots+=1 -> DEGRADED"]

  Mode -->|"FullDuplexCallback<br/>(DefaultOut = Steinberg時)"| FD["MacOsFullDuplexStream<br/>bus1=44.1kHz / bus0=48kHz<br/>AudioUnitRender -> OSStatus -10863<br/>input_scratch = [0.0, 0.0] (無音)"]
  Mode -->|"OutputCallbackDirect<br/>(DefaultOut = AirPods/FOSTEX時)"| ASRC["MacOsInputStream (128f) + ASRC<br/>asrc_buffer_frames = 128 (2.67 ms)"]

  In3 --> Graph["AudioGraph + CompiledAudioGraph<br/>config.toml現行: VC+VP = 1024f (21.33 ms)<br/>単一VC Standard = 512f (10.67 ms)<br/>単一VC LowLatency = 256f (5.33 ms)"]
  FD --> Graph
  ASRC --> Graph

  Graph -->|"inp.compiled_scratch -> metering_tap (graph.rs:926)"| WfIn["入力波形 (in-4)"]
  Graph -->|"out_out_2.enabled=false -> 0.0 (compiled_graph.rs:1948)"| Out2["out-2: FOSTEX (enabled=false)<br/>waveform_scope=enabled_only で非表示<br/>All時も 0.0 バケット"]
  Graph -->|"out_out_5.enabled=true -> 信号あり"| Out5["out-5: AirPods Pro (enabled=true)<br/>波形動作 (bus出力 0.00945)"]
```

## 環境と方法

- **基準リビジョン**: `1c3e46c22397f0332a293fb93f3317fb194d5bbe`（`main`）
- **OS / ハードウェア**: macOS 27.0（Build `26A428`, `arm64`）、Apple M1 Max（10 cores）、64 GiB RAM（`68,719,476,736` bytes）
- **稼働中デーモン**: `./target/release/voxid-gui`（`PID 65109`、停止・破壊せず非干渉で `voxid status` / `voxid perf status` および `log show` により観測）
- **実機オーディオ構成**: `system_profiler SPAudioDataType` および CoreAudio API プローブ（`probe_ca.swift`）で実測。
- **計測コマンド**:
  1. 組み込みプロファイラ（`voxid perf bench`, `--release --features voxid/profiling`, 10,000 ブロック, `48,000 Hz`, 既定 `Input -> GainPan -> Output`）:
     ```zsh
     cargo run --release --features voxid/profiling -p voxid-cli -- perf status
     ./target/release/voxid status
     for f in 64 128 256 512; do
       ./target/release/voxid perf bench --blocks 10000 --sample-rate 48000 --frames $f --format text
     done
     ```
  2. 現行 `config.toml` の実グラフ（`Comp + Gate + NS + EQ + VC + VP + Lim + Ducking`, 5,000 ブロック, `--release`, `voxid/profiling` 有効）および `DirectCallbackProcessor` + `CaptureBridgePool` 波形計測（`bench_probe` スクラッチバイナリ [P7]）。
  3. CoreAudio 実機 AUHAL プローブ（`probe_ca.swift`, `probe_steinberg.swift`, `probe_steinberg_lr.swift`, `probe_fullduplex_48.swift`）[P9]。
  4. 既存 ADR 統合テスト:
     ```zsh
     cargo test -p voxid --test adr0123_buf512_crackling_and_low_latency --test adr0129_device_mute_mon_waveform --test adr0111_physical_device_capture_and_recovery
     ```

## 結果と詳細

### 1. `Buf = 512` 遅延 `29.5 ms` の内訳とプロファイラ実測

#### 1.1 `buf:512 dev:13 safe:13 graph:512 in_dev:240 asrc:128` の完全内訳（`48,000 Hz` 基準）

| 項目 | フィールド（`DeviceLatencyMetrics`） | フレーム数 | 時間（ms） | 構成比 | 発生源と根拠 |
| --- | --- | ---: | ---: | ---: | --- |
| `buf:512` | `actual_buffer_frames` | 512 | 10.667 | 36.1% | `config.toml:10` → `configure_device_buffer_and_query_metrics` (`io_macos.rs:876-891`) |
| `graph:512` | `graph_latency_frames` | 512 | 10.667 | 36.1% | 単一 `VC`/`VP` ノード（`Standard`, `fft_size=512`, `voice_conversion.rs:17,204-209,377-379`, `compiled_graph.rs:1411-1480`）。※現行 `config.toml` は `node-vc-1` + `node-vp-1` 直列で `1024`（`21.333 ms`） |
| `in_dev:240` | `input_device_latency_frames` | 240 | 5.000 | 16.9% | `keep_inputs.iter().map(device_latency_frames).max()` (`io.rs:1257-1261,1296`)。`enabled=false` の `in-7`（AirPods Pro HFP `24 kHz`, `in_ltnc=240`）が開放され `Steinberg`（`68`）を上書き |
| `asrc:128` | `asrc_buffer_frames` | 128 | 2.667 | 9.0% | `build_asrc_slot_configs` (`io.rs:117-137`) → `AsrcConfig::for_io_block_frames(128, 512, ...)` → `target_fill_frames=128`。全入力（ファイル／無効入力含む）に付与されるため `FullDuplex` 時も `128` 残存（`capture.rs:459-471`） |
| `dev:13` | `device_latency_frames` | 13 | 0.271 | 0.9% | `FOSTEX USB AUDIO HP-A4` / `Steinberg UR22mkII` の `kAudioDevicePropertyLatency(outp)` 実測 `13` (`probe_ca.swift`, `io_macos.rs:897-906`) |
| `safe:13` | `safety_offset_frames` | 13 | 0.271 | 0.9% | `FOSTEX USB AUDIO HP-A4` / `Steinberg UR22mkII` の `kAudioDevicePropertySafetyOffset(outp)` 実測 `13` (`probe_ca.swift`, `io_macos.rs:907-916`) |
| **合計** | `total_latency_ms(48_000)` | **1,418** | **29.542** | **100.0%** | UI 表示 **`29.5 ms`**（`ui_state/mod.rs:313-322`, `app.rs:5389-5401`） |

#### 1.2 組み込みプロファイラ（`voxid perf bench` および `config.toml` 実グラフ）計測結果

| ベンチマーク条件 | `frames` | 予算 (ns) | `graph_latency` | `process_block` p95 / p99 | 主ホットスポット (`Share%` / p99) | Overruns | Allocs |
| --- | ---: | ---: | ---: | --- | --- | ---: | ---: |
| `voxid perf bench`（既定 `GainPan`, 10,000 blk） | 64 | 1,333,334 | 0 | 1,584 / 1,667 ns | `process_block` 33.9%, `GainPan` 28.7% (583 ns) | 0 | 0 |
| `voxid perf bench`（既定 `GainPan`, 10,000 blk） | 128 | 2,666,667 | 0 | 4,542 / 11,667 ns | `GainPan` 36.1% (2,500 ns), `process_block` 30.5% | 0 | 0 |
| `voxid perf bench`（既定 `GainPan`, 10,000 blk） | 256 | 5,333,334 | 0 | 7,917 / 21,125 ns | `GainPan` 36.6% (3,084 ns), `process_block` 27.2% | 0 | 0 |
| `voxid perf bench`（既定 `GainPan`, 10,000 blk） | 512 | 10,666,667 | 0 | 8,209 / 31,208 ns | `GainPan` 40.5% (3,584 ns), `process_block` 25.5% | 0 | 0 |
| `config.toml` 現行（`VC+VP Standard`, 5,000 blk） | 64 | 1,333,334 | 1,024 (21.33 ms) | 172,541 / 361,083 ns | `VoiceConversionStft` 55.3% (236,125 ns), `ParametricEq` 30.0% | 4 (非RT) | 0 |
| `config.toml` 現行（`VC+VP Standard`, 5,000 blk） | 128 | 2,666,667 | 1,024 (21.33 ms) | 248,000 / 325,333 ns | `VoiceConversionStft` 56.1% (114,542 ns), `ParametricEq` 29.9% | 8 (非RT) | 0 |
| `config.toml` 現行（`VC+VP Standard`, 5,000 blk） | 256 | 5,333,334 | 1,024 (21.33 ms) | 396,375 / 510,333 ns | `VoiceConversionStft` 56.4% (101,542 ns), `ParametricEq` 30.9% | 0 | 0 |
| `config.toml` 現行（`VC+VP Standard`, 5,000 blk） | 512 | 10,666,667 | 1,024 (21.33 ms) | 672,625 / 881,125 ns | `VoiceConversionStft` 56.7% (81,916 ns), `ParametricEq` 30.9% | 1 (非RT) | 0 |
| 単一 `VC Standard` (`node-vp-1` bypass, 5,000 blk) | 512 | 10,666,667 | 512 (10.67 ms) | 1,076,083 / 2,327,000 ns | `ParametricEq` 44.3% (93,458 ns), `VoiceConversionStft` 39.2% | 0 | 0 |
| 単一 `VC LowLatency` (`fft=256`, 5,000 blk) | 128 | 2,666,667 | 256 (5.33 ms) | **149,042 / 193,333 ns** | `VoiceConversionStft` 42.1% (56,958 ns), `ParametricEq` 41.3% | **0** | 0 |
| 単一 `VC LowLatency` (`fft=256`, 5,000 blk) | 256 | 5,333,334 | 256 (5.33 ms) | 280,584 / 377,750 ns | `VoiceConversionStft` 43.0% (67,375 ns), `ParametricEq` 41.5% | 1 (非RT) | 0 |
| 単一 `VC LowLatency` (`fft=256`, 5,000 blk) | 512 | 10,666,667 | 256 (5.33 ms) | 617,833 / 916,958 ns | `VoiceConversionStft` 42.5% (69,000 ns), `ParametricEq` 41.7% | 2 (非RT) | 0 |
| 両方 `VC+VP LowLatency` (5,000 blk) | 512 | 10,666,667 | 512 (10.67 ms) | 1,320,042 / 1,769,667 ns | `VoiceConversionStft` 59.9% (87,208 ns), `ParametricEq` 28.6% | 3 (非RT) | 0 |

※ 注: `bench_probe` の `overruns` は通常スレッド（非 RT AudioWorkgroup）実行時の OS プリエンプション（`p99_upper = 2.1 ms` 未満でも単発スパイクが予算超過と判定）であり、`CompiledAudioGraph::process_block` p99 自体は全構成でブロック予算の 10% 未満・ヒープアロケーション `0` である。

#### 1.3 `Buf = 512` で `<= 5 ms` が不可能な数学的理由と `<= 16 ms` / `<= 5 ms` 達成構成

- **なぜ `Buf = 512` で `<= 5 ms` は不可能か**:
  `48,000 Hz` における `5.0 ms` の総遅延上限は `5.0 × 48 = 240 frames` である。しかし `actual_buffer_frames = 512` 単体で **`512 / 48,000 = 10.667 ms`**（`240 frames` の **2.13 倍**）を占有するため、`dev = safe = graph = in_dev = asrc = 0` を仮定しても不等式 `512 + ... <= 240` を満たす解が存在しない。また、`VoiceConversion` を有効にしたまま `<= 5 ms` を満たすことも、`LowLatency` 最小値 `fft_size = 256`（`5.333 ms > 5.0 ms`）のため不可能である（`fft_size = 128` は周波数分解能 `375 Hz/bin` となり `47-600 Hz` 音声変換が破綻する）。

| 構成案 | `buf` | `dev+safe` | `graph` | `in_dev` | `asrc` | 合計 (frames) | 合計 (ms) | `<= 16 ms` | `<= 5 ms` | 必要な変更 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- | --- |
| 現状観測 (`in-7` 接続時・単一 VC) | 512 | 26 | 512 | 240 | 128 | 1,418 | **29.54** | NG | NG | — |
| 現状 `config.toml` (`VC+VP` 直列) | 512 | 26 | 1,024 | 68 | 128 | 1,758 | **36.63** | NG | NG | — |
| `Buf 512` + `in-7` 除外 + VC bypass (`OutputDirect`) | 512 | 26 | 0 | 68 | 128 | 734 | **15.29** | **OK** | NG | `io.rs:1211` `inp.enabled` 判定 + VC 無効 |
| `Buf 512` + `in-7` 除外 + VC bypass (`FullDuplex`) | 512 | 26 | 0 | 68 | 0 | 606 | **12.63** | **OK** | NG | 上記 + `asrc_buffer_frames` 修正 + `FullDuplex` 44.1kHz 修正 |
| `Buf 512` + 単一 VC `LowLatency` (`FullDuplex`) | 512 | 26 | 256 | 68 | 0 | 862 | **17.96** | 近接 (hw込) | NG | hw 遅延 `94f` 除けば `16.00 ms` |
| **`Buf 128` + 単一 VC `LowLatency` (`OutputDirect`)** | 128 | 26 | 256 | 68 | 128 | **606** | **12.63** | **OK** | NG | `Buf=128` + `latency_mode="low_latency"` UI/edit 対応 |
| **`Buf 256` + 単一 VC `LowLatency` (`OutputDirect`)** | 256 | 26 | 256 | 68 | 128 | **734** | **15.29** | **OK** | NG | `Buf=256` + `latency_mode="low_latency"` UI/edit 対応 |
| **`Buf 64` + VC bypass (`FullDuplex`, `asrc=0`)** | 64 | 26 | 0 | 68 | 0 | **158** | **3.29** | OK | **OK** | `Buf=64` + VC off + `asrc`/FullDuplex 修正 |
| **`Buf 128` + VC bypass (`FullDuplex`, `asrc=0`)** | 128 | 26 | 0 | 68 | 0 | **222** | **4.63** | OK | **OK** | `Buf=128` + VC off + `asrc`/FullDuplex 修正 |

※ `VC LowLatency` 運用上の欠落点: `VoiceConversionLatencyMode::LowLatency` は `crates/voxid/src/config.rs:1594` と `voice_conversion.rs:211` に実装済みだが、`write_voice_profile_dsp_params`（`crates/voxid/src/edit.rs:1521-1565`）が出力せず、`GraphNodeParamKey`（`compiled_graph.rs:77-106`）にキーが存在せず、`crates/voxid-gui/src/` にも切替 UI が無い。また `config.toml:663` では `node-vc-1` と `node-vp-1` が重複して直列化されているため、不要側の削除またはバイパスが必要である。

---

### 2. `Steinberg UR22mkII` と `FOSTEX USB AUDIO HP-A4` 無波形／`AirPods Pro` 波形ありの原因

#### 2.1 `out-5`（`AirPods Pro`）が動作し、`AudioGraph::process_block` が止まらない理由

- `config.toml:4` が `monitor_device = "System Default"` であるため、`select_clock_plan_with_resolver`（`crates/voxid/src/io.rs:176-182`）は `out-5` をマスターに固定せず OS 既定出力を追従する。
- `out-5` が HFP `24,000 Hz` または A2DP `48,000 Hz` で接続中、`MacOsDirectOutputDriver` は Bus 0 フォーマットを `48,000 Hz` で設定し（`io_macos.rs:1562`）、CoreAudio AUHAL がデバイス側レートへ変換するためコールバックは停止しない。`out-5`（`config.toml:173`）と `out-out-5`（`config.toml:508`）は `enabled = true` であり、`in-3`（System Audio）および `in-5`（BGM Loop、`auto_play = true`、`config.toml:95-97`）から `out-5` バスへの信号が `metering_tap`（`graph.rs:956-962`）で計測されるため、`out-5` 波形は動き続ける（`bench_probe` でも `ChannelId(10003)` に `0.00945` の非ゼロピークを観測）[P6][P7]。
- `out-5` がマスター出力中に切断された場合でも、コールバック停止から `DEFAULT_IO_STALL_THRESHOLD = 500 ms`（`io.rs:1530`）後に `poll_io_stall_recovery`（`bridge.rs:2746-2767`）が `spawn_monitor_driver_restart` を起動し、OS の新しい既定出力（例: `FOSTEX` や `Steinberg UR22mkII`）へ再接続する。`out-5` 用の `extra_output_ring`（`io.rs:440-445`）は `MacOsOutputStream::open`（`io_macos.rs:1377`）が `resolve_audio_object_id`（フォールバック有り）を呼ぶため起動失敗を起こさない。

#### 2.2 `FOSTEX USB AUDIO HP-A4`（`out-2`）が無波形になる原因と `metering_tap` の仕様

| 段階 | 処理位置 | `out-2` (`enabled = false`) での挙動 | 結果 |
| --- | --- | --- | --- |
| 1. UI 表示フィルタ | `ui_state/mod.rs:794-799, 936-943`, `app.rs:9718-9728` | `config.toml:714` が `waveform_scope = "enabled_only"`、`config.toml:146` が `out-2.enabled = false` | `visible_waveform_channels()` から除外され、トラック自体が非表示 |
| 2. 事前リング確保 | `io.rs:439-449` (`extra_output_rings`) | [ADR 0129](../adr/0129-fix-device-mute-mon-audio-and-waveform-drop.md) により `enabled` を見ず `extra_output_rings[0]` を確保 | リング自体は存在 |
| 3. グラフ出力ノード | `compiled_graph.rs:1948-1957` | `config.toml:466` の `out-out-2.enabled = false` により `if node.enabled` が偽 | `outputs[0]` へ一切書き込まない（`[0.0, 0.0]`） |
| 4. バスマスタ／ミュート | `runtime.rs:100`, `graph.rs:947-950` | `muted: o.mute \|\| !o.enabled` により `master_gain = 0.0` を乗算 | `out_buf` は完全な `0.0` |
| 5. メータリングタップ | `graph.rs:956-962` (`Bs1770MeteringTap`) | `outputs` 全バスに対して無条件に `process_channel` を呼ぶ（`skip_silent_frames` で 480 フレーム毎に発行） | `waveform_scope = "all"` にしても **`ChannelId(10000)` は `peak = 0.0` 固定**（`bench_probe` 実測 `32` バケット全 `0.0`） |

補足として、`AudioGraph::process_block` のコンパイル済み経路における `metering_tap` の計測点は、**入力側が `CompiledAudioGraph` の手前（`inp.compiled_scratch`、`active_gain`/`fader_gain`/`pan` 後、`graph.rs:856-933`）**、**出力側が `CompiledAudioGraph` と `bus.master_gain` / `group_gain` 乗算の後（`graph.rs:939-962`）**である。入力も `enabled = false` なら `active_gain = 0.0`（`graph.rs:897`）により `0.0` バケットになる。

#### 2.3 `Steinberg UR22mkII`（`in-4`, `44,100 Hz`）入力波形が動かない原因

1. **主因（実機検証済み）: `MacOsFullDuplexStream` の異レート `AudioUnitRender` 失敗（`OSStatus = -10863`）と無音握りつぶし**
   - `Steinberg UR22mkII`（`AppleUSBAudioEngine:Yamaha Corporation:Steinberg UR22mkII:1111000:1,2`）は入出力両対応（`ch=(in:2, out:2)`）かつ公称 `44,100 Hz` で稼働している [P9]。
   - `config.toml:4` の `monitor_device = "System Default"` により、AirPods Pro 切断時などに macOS 既定出力が `Steinberg UR22mkII` に切り替わると（`coreaudiod` ログ `2026-12-18 19:45:35.813` で実測）、`select_clock_plan_with_resolver`（`io.rs:209-237`）が UID 一致を検出して **`IoClockMode::FullDuplexCallback`** を選択する。
   - `MacOsFullDuplexStream::open_recoverable`（`io_macos.rs:1842-1851, 1976`）は Bus 1（入力、`ScopeOutput`）を `dev_rate_hz = 44,100 Hz`、Bus 0（出力、`ScopeInput`）を `SAMPLE_RATE_HZ = 48,000 Hz` に設定する。`AudioUnitSetProperty` / `AudioUnitInitialize` / `AudioOutputUnitStart` はすべて `0` を返すが、`full_duplex_render_callback`（`io_macos.rs:1754-1766`）内の **`AudioUnitRender(state.unit, ..., 1, frames, &mut in_abl)` が全コールバックで `OSStatus = -10863`（`kAudioUnitErr_CannotDoInCurrentContext`）を返却**する。
   - ところが `io_macos.rs:1764-1766` は `if status != 0 { state.input_scratch[..frames].fill([0.0, 0.0]); }` としてエラーを無視するため、`Steinberg` 入力のみが完全な `0.0` となり、`in-3` / `in-5` 経由の `out-5`（AirPods Pro）出力波形は動き続ける。
   - 実機 `Steinberg UR22mkII` に対する `probe_fullduplex_48.swift` 実測結果:
     - `bus1=44100.0 bus0=48000.0`: `callbacks=26, errors=26, last=-10863, maxAbs=0.0, nonZero=0`
     - `bus1=48000.0 bus0=48000.0`: `callbacks=25, errors=7, last=0, maxAbs=0.049104244, nonZero=18`
     - `bus1=44100.0 bus0=44100.0`: `callbacks=25, errors=0, last=0, maxAbs=0.037500978, nonZero=25`
2. **`OutputCallbackDirect` 経路（`MacOsInputStream` + `CaptureBridgePool`）の実測検証**:
   - OS 既定出力が `FOSTEX` または `AirPods Pro` で `OutputCallbackDirect` が選ばれる場合、`MacOsInputStream::open`（`io_macos.rs:1138-1243`）は `Steinberg` 単体 AUHAL で `44,100 Hz` を正常取得する（`probe_steinberg.swift`: `callbacks=43, renderErrors=0, maxAbs=0.0249`、`probe_steinberg_lr.swift`: `maxL=0.0457 (-26.8 dBFS), maxR=3.89e-5 (-88.2 dBFS)`）[P9]。
   - `bench_probe` により、`44,100 Hz` / `128` フレーム入力 → `CaptureProducer`（`nominal_step = 0.91875`）→ `CaptureBridgePool` → `AudioGraph` でも `ChannelId(1)`（`in-4`）に非ゼロ波形バケット（ピーク `0.0354`）が出ることを確認した [P7]。なお、`kAudioDevicePropertyBufferFrameSize` は CoreAudio 上で `ScopeGlobal` であるため、他ストリームが `Steinberg` に `512` を設定すると `128` 想定の `AsrcConfig` とずれて破棄／ジッタが生じうるが、無波形（`0.0`）にはならない。

---

### 3. `AirPods Pro`（`in-7`）切断時に `DEGRADED` になる原因と対処

1. **直接原因（`crates/voxid/src/io.rs:1211-1240`, `1344-1372`）**:
   - `PlatformAudioIoDriver::start_with_config_recoverable`（`io.rs:1211-1240`）および `start_timer_fallback_inner`（`io.rs:1344-1372`）は、`config.inputs` を走査する際に `PhysicalDevice | SystemAudio | Application` の種別と `!processor.is_direct_input_slot(idx)` のみを判定し、**`inp.enabled`（`config.toml:119` で `in-7` は `false`）を確認せずに `open_macos_capture_stream` を呼び出す** [P8]。
   - これは [ADR 0129](../adr/0129-fix-device-mute-mon-audio-and-waveform-drop.md) が「無効チャネルも事前オープンする」方針で `enabled` フィルタを撤廃し、未接続エラーを `faulted_slots` に計上する仕様とした結果である [P10]。
   - `AirPods Pro`（`30-A7-F5-2A-AD-E3:input`）が切断されると、`MacOsInputStream::open`（`io_macos.rs:1143-1148`）が `EngineError::Ipc("no macOS input device found for 30-A7-F5-2A-AD-E3:input")` を返し、`io.rs:1225-1237` が `p.mark_faulted()`・`self.faulted_slots += 1`・`self.warnings.push("capture stream open failed for input `in-7` (30-A7-F5-2A-AD-E3:input): ...")` を記録する。
   - その後、`GuiEngineBridge::is_audio_degraded()`（`bridge.rs:3698-3700`）が `stats.faulted_slots > 0` で `true` を返し、さらに `VoxidApp::is_top_bar_degraded()`（`app.rs:2807-2812`）が `is_audio_degraded() || (running && last_error.is_some())` で `true` となり、トップバー（`app.rs:5384-5385`）が **`DEGRADED`** を表示する [P11]。
2. **副次影響（接続中の帯域・遅延劣化）**:
   - `AirPods Pro` 接続中でも `enabled = false` の `in-7` を無条件に開くため、`voxid-gui` 起動時に `BluetoothHALPlugIn_StartIO` が発火（`coreaudiod` ログ `19:35:18.343` [P9]）して AirPods Pro が `24,000 Hz` HFP/SCO 通話モードへ遷移し、`in_dev:240`（`5.000 ms`）が総遅延へ加算される。
   - 同様に `select_clock_plan_with_resolver`（`io.rs:211`）も `inp.enabled` を確認していないほか、`keep_extra_outputs`（`io.rs:1243-1254`）も `out.enabled` を確認せず、かつ `MacOsOutputStream::open`（`io_macos.rs:1377`）が `resolve_audio_object_id` を呼ぶため、切断中の追加物理出力（`out-5` 等）があると OS 既定出力へ重複ストリームを開いてしまう。
3. **推奨される扱い（[ADR 0129](../adr/0129-fix-device-mute-mon-audio-and-waveform-drop.md) との両立）**:
   - **無効入力のスキップ**: `io.rs:211`、`io.rs:1211-1240`、`io.rs:1344-1372`、`capture.rs:464`（`asrc_buffer_frames`）では `inp.enabled == false`（および `LoopAudio`/`OneShotAudio`/`SeQueue` 等の非キャプチャ入力）を除外し、無効デバイス未接続で `faulted_slots` や `warnings` を増やさない。
   - **動的有効化・切断耐性**: 無効だった物理入力がライブで `SetInputEnabled { enabled: true }` された場合のみオンデマンドで `MacOsCaptureStream` を開く（既存の `CaptureSlot` と `OwnedSharedRing` は事前確保済みのまま無音維持するため他ストリームを止めない）。また有効中の Bluetooth／ホットプラグ入力が未接続で開けない場合でも、他チャネルが正常なら全体 `DEGRADED` にせずスロット単位の `DeviceUnavailable` 表示に留め、`kAudioHardwarePropertyDevices` リスナーで再接続を検知する。

## 再現と残る問い

- **実行コマンドと検証結果**:
  1. `cargo test -p voxid --test adr0123_buf512_crackling_and_low_latency --test adr0129_device_mute_mon_waveform --test adr0111_physical_device_capture_and_recovery`
     - `adr0111_physical_device_capture_and_recovery`: 2 passed, 0 failed
     - `adr0123_buf512_crackling_and_low_latency`: 4 passed, 0 failed
     - `adr0129_device_mute_mon_waveform`: 2 passed, 1 failed（`adr0129_a3_compiled_graph_solo_routes_only_solo_to_monitor` が `compiled_graph.rs` / [ADR 0134](../adr/0134-startup-master-and-bus-fade-in-ramp.md) `graph_swap_fade` との干渉で `expected 0.5, got 0.26614714` となり失敗）
  2. `./target/release/voxid perf bench --blocks 10000 --sample-rate 48000 --frames {64,128,256,512} --format text`（`--features voxid/profiling` ビルド済みバイナリで全4ケース完了）
  3. スクラッチバイナリ `bench_probe` および CoreAudio 実機プローブ `probe_ca.swift` / `probe_steinberg.swift` / `probe_steinberg_lr.swift` / `probe_fullduplex_48.swift` 実行完了。
- **残る問い・未確認事項**:
  - 稼働中プロセス `voxid-gui`（`PID 65109`）の内部状態（現在の `IoClockMode` や `faulted_slots` 実値）は、`voxid-gui` が `--features voxid/profiling` なしでビルドされており、かつ `voxid status` が `clock_mode` / `latency_metrics` / `faulted_slots` を出力しないため IPC からは直接取得していない（`coreaudiod` 統合ログとコード経路から確定）。
  - `MacOsFullDuplexStream` で Bus 1 を `SAMPLE_RATE_HZ`（`48,000 Hz`）に設定した場合に CoreAudio AUHAL 内部で最初の 7 コールバックがエラー（`-10863`）になり 8 回目以降回復した挙動（`probe_fullduplex_48.swift`: `errors=7, nonZero=18/25`）について、安定収束までの厳密なコールバック数とクロックドリフト長期耐性は未検証。

## 参考文献

- [P1] 遅延メトリクス・波形スコープ・履歴状態: `crates/voxid/src/ui_state/mod.rs:310-330, 360-415, 788-800, 934-985`（コミット `1c3e46c`）
- [P2] ユーザー設定・ライブプロファイル: `config.toml:1-245, 418-515, 660-755`、`profiles/moe-voice.toml:1-21`
- [P3] 音声変換 STFT・遅延モード実装: `crates/voxid/src/engine/voice_conversion.rs:17-21, 198-245, 320-405`、`crates/voxid/src/config.rs:1591-1691`、`crates/voxid/src/edit.rs:1521-1588`
- [P4] コンパイル済みグラフ・ノード処理・遅延積算: `crates/voxid/src/engine/compiled_graph.rs:39-106, 1171-1265, 1409-1480, 1728-1959, 2147-2170`
- [P5] ASRC ブロック長分離とキャップ: `crates/voxid/src/capture.rs:24-141, 219-339, 457-471, 504-606`
- [P6] オーディオグラフと BS.1770 メータリングタップ: `crates/voxid/src/engine/graph.rs:850-972`、`crates/voxid/src/engine/runtime.rs:87-105`、`crates/voxid/src/metering/mod.rs:364-554`
- [P7] 実測プロファイラおよび波形シミュレーション出力: `./target/release/voxid perf bench`（`voxid-cli` `--features voxid/profiling`）および `scratch/bench_probe` 実行結果（2026-12-18）
- [P8] I/O クロック計画・ドライバ起動・キャプチャ開放・ストール監視: `crates/voxid/src/io.rs:109-251, 426-477, 539-644, 1176-1405, 1529-1603`
- [P9] macOS CoreAudio AUHAL 実装および実機プローブ: `crates/voxid/src/io_macos.rs:296-319, 872-1038, 1138-1244, 1372-1460, 1623-2009`、実機 `probe_ca.swift` / `probe_steinberg.swift` / `probe_steinberg_lr.swift` / `probe_fullduplex_48.swift`、`coreaudiod` システムログ（2026-12-18 19:35–19:47）
- [P10] 関連 ADR: `docs/adr/0111-fix-physical-device-waveform-capture-and-recovery.md`、`docs/adr/0123-fix-buf-512-crackling-and-low-latency.md`、`docs/adr/0129-fix-device-mute-mon-audio-and-waveform-drop.md`
- [P11] GUI ブリッジとトップバー状態・波形描画: `crates/voxid-gui/src/bridge.rs:734-816, 2068-2091, 2348-2370, 2746-2812, 3679-3709`、`crates/voxid-gui/src/app.rs:1342-1356, 2387-2449, 2807-2812, 3438-3448, 5378-5411, 9712-9772, 10138-10239, 13970-14401`
