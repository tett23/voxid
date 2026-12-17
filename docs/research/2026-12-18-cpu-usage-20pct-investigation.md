# CPU 使用率約 20% に関する最適化調査 (2026-12-18)

## 概要

- **調査の問い**: リリースビルドの `voxid-gui` が通常稼働時やアイドル時に CPU 使用率約 15%〜20% を消費する主要因は何か。また、5% 前後への削減に向けてどの層を最適化すべきか。
- **結論**: 観測された CPU 負荷は 2 つのスレッドにほぼ二分されている。
  1. **オーディオ処理スレッド (`voxid-audio-io`)**: 標本数の `163 / 1318`（1 コアあたり約 `12.4%`）。内訳は `VoiceConversionProcessor::process_block`（`80 / 1318`、約 `6.1%`）と `ParametricEqProcessor::process_block`（`52 / 1318`、約 `3.9%`）が大半を占める。
  2. **GUI メインスレッド (`com.apple.main-thread`)**: 標本数の `135 / 1318`（1 コアあたり約 `10.2%`）。33 ms 周期（約 30 fps）の `tick_ui()` が `tick_waveform()` 経由で `WaveformBucket` を受信するたびにルートビューへ `cx.notify()` を発行し、ウィンドウ全体の GPUI レイアウトと再描画（`Window::draw`）を実行している。
- **未確認事項**: `voxid-gui` 単体バイナリに対する `ADR 0054` の GUI スパン別（`VoxidApp::render` や各ペイン）の内訳計測は、今回 `/usr/bin/sample` のコールツリーで代替しており、GUI 内の個別ウィジェット単位のナノ秒計測は未実施である。

## 計測環境と再現条件

- **対象コミット**: `main` ブランチ `b94deff`（`Wrap top bar controls so right pane toggle stays visible with WCAG sizing`）
- **実行環境**: macOS 27.0 (`26A428`) / Apple Silicon (ARM64)
- **実測コマンド**:
  1. GUI プロセス起動と CPU およびメモリ確認:
     ```sh
     ./target/release/voxid-gui
     ps -p <PID> -o pid,pcpu,pmem,rss,etime,comm
     ```
  2. macOS `sample` による 3 秒間（1 ms 間隔）のコールスタックサンプリング:
     ```sh
     sample <PID> 3 -file <scratch>/voxid_gui_sample.txt
     ```
  3. オフライン DSP マイクロベンチマーク（`voxid/profiling` 有効化、4000 ブロック）:
     ```sh
     cargo run --release -p voxid-cli --features voxid/profiling -- perf bench --blocks 4000
     ```

## 計測結果

### 1. ライブプロセス (`voxid-gui`, PID `95427`) の CPU とスレッド内訳

`ps` によるスナップショットでは **CPU 使用率 `15.7%`**、**RSS `117,376 KB`**（物理フットプリント `74.1M`、ピーク `76.7M`）であった。
`/usr/bin/sample`（3 秒間、各スレッド `1318` サンプル、スクラッチ出力はリポジトリ外に保存）におけるアクティブ時間の内訳を下表に示す。
`com.apple.main-thread` の `1318` サンプルは、`DisplayLink` 経由の描画（`135`）、`mach_msg2_trap` での待機（`1173`）、および RunLoop 周辺の制御（`10`）に分かれる。

| スレッド / 関数 | サンプル数 / 1318 | 1 コア換算占有率 | 主な処理内容 |
| --- | ---: | ---: | --- |
| `com.apple.main-thread` (稼働分) | `135` | `10.2%` | `DisplayLink` 経由の GPUI フレーム更新 |
| └─ `gpui::Window::draw` | `77` | `5.8%` | `Div::paint`、`TextLayout::paint_lines`、`Scene::push_primitive` |
| └─ レイアウトと prepaint 等 | `58` | `4.4%` | `Div::request_layout`、`Div::prepaint`、`BoundsTree::insert` |
| `voxid-audio-io` (稼働分、待機 `1155`) | `163` | `12.4%` | `CaptureBridgePool::process_graph_block_with_direct` |
| └─ `VoiceConversionProcessor::process_block` | `80` | `6.1%` | STFT/位相再合成 (`42`)、`fft_in_place` (`17`)、`estimate_yin_f0` (`6`)、`logf`/`atan2f` (`5`)、他 (`10`) |
| └─ `ParametricEqProcessor::process_block` | `52` | `3.9%` | フレーム単位の多段 Biquad フィルタ処理 |
| └─ `Bs1770MeteringTap::process_channel` | `17` | `1.3%` | K-weighting フィルタおよび RMS/TruePeak 計測 |
| └─ `HowlingGuard::process` | `7` | `0.5%` | ハウリング検出と抑制処理 |
| └─ グラフ制御オーバーヘッド他 | `7` | `0.5%` | `CompiledAudioGraph` と `AudioGraph` の制御 |

### 2. オフライン DSP ベンチマーク (`perf bench --blocks 4000`)

`cargo run --release -p voxid-cli --features voxid/profiling -- perf bench --blocks 4000`（1 ブロック予算 `2,666,667 ns`）では、オーバーラン 0 回で完了した。
ループ全体のヒストグラム上限は `p99_upper = 4,095 ns` であり、各スパンの直近 1024 サンプル実測パーセンタイルは最大 `p99 = 1,292 ns` であった。
ベンチマーク用構成にはボイス変換ノードが含まれないため、実アプリの `voxid-audio-io`（`12.4%`）との差分の主因が `VoiceConversionProcessor`（`6.1%`）および実機オーディオ I/O ループにあることが確認できる。

| Span | Category | Calls | Calls/Unit | Share(%) | Self(ns) | Total(ns) | p95(ns) | p99(ns) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `CompiledAudioGraph::process_block` | `compiled_graph` | 4000 | 1.00 | 43.5% | 2,181,600 | 5,016,182 | 1291 | 1292 |
| `CompiledNode::Input` | `node` | 4000 | 1.00 | 16.6% | 834,798 | 1,008,355 | 250 | 334 |
| `CompiledNode::Output` | `node` | 4000 | 1.00 | 15.2% | 762,231 | 762,231 | 209 | 250 |
| `CompiledNode::GainPan` | `node` | 4000 | 1.00 | 10.8% | 543,854 | 543,854 | 125 | 208 |
| `DSP::ParametricEq` | `dsp` | 12000 | 3.00 | 10.4% | 522,763 | 522,763 | 42 | 83 |
| `DSP::SidechainDucking` | `dsp` | 4000 | 1.00 | 3.4% | 170,936 | 170,936 | 42 | 42 |

## 処理経路とボトルネックの構造

```mermaid
flowchart TD
    subgraph GUI["GUI メインスレッド (10.2% / 観測済み)"]
        T["33ms タイマー (app.rs)"] --> U["tick_ui()"]
        U --> W["tick_waveform()"]
        W -->|"WaveformBucket 受信で true"| N["ルート VoxidApp へ cx.notify()"]
        N --> D["GPUI ウィンドウ全体の layout / prepaint / paint (30 fps)"]
    end

    subgraph DSP["voxid-audio-io スレッド (12.4% / 観測済み)"]
        IO["CaptureBridgePool::process_graph_block_with_direct"] --> AG["AudioGraph::process_block"]
        AG --> CG["CompiledAudioGraph::process_block"]
        CG --> VC["VoiceConversionProcessor (6.1%)\nYIN + 512/1024pt STFT + 位相ボコーダ"]
        CG --> EQ["ParametricEqProcessor (3.9%)\nフレーム単位の多段 Biquad"]
        AG --> MT["Bs1770MeteringTap (1.3%) + HowlingGuard (0.5%)"]
    end
```

### 観察された実装上の原因

1. **GUI 全体再描画 (`crates/voxid-gui/src/app.rs` L682-L696, L941-L954, L1201-L1234)**:
   33 ms タイマーが呼ぶ `tick_ui()` 内の `tick_waveform()` は、`bridge.drain_waveform_buckets(...)` で 1 バケットでも受け取ると（無音区間でも連続して届くため）、`!frozen && waveforms_visible` が真のあいだ毎フレーム `true` を返す。
   その結果、ルートエンティティ `VoxidApp` 全体に対して毎秒 30 回 `cx.notify()` が走り、更新不要なトップバー、左インスペクタ、ノードエディタ、EQ カーブ、下部 BGM/SE デッキ、右ペインまで含めて GPUI のレイアウト計算とテキストおよび矩形描画が毎回実行されている。
2. **ボイス変換の常時 STFT/YIN 実行 (`crates/voxid/src/engine/voice_conversion.rs` L14-L16, L81-L85, L330-L390)**:
   `VoiceConversionProcessor::process_block` は `enabled && !bypass` の間、実効パラメータ（`effective_params`）のピッチシフト量とフォルマントシフト量がともに `0.0`（あるいは無音入力や `mix_pct == 0.0`）であっても、常に YIN F0 推定と STFT（`48 kHz` 以下は `512` 点、`48 kHz` 超は `1024` 点、前後 FFT 2 回と `atan2f`/`logf`/`sinf` 位相再合成）をホップごとに実行している。
3. **パラメトリック EQ のフレーム単位ループ (`crates/voxid/src/engine/compiled_graph.rs` L433-L445, L1302-L1304, L1582-L1587)**:
   `ParametricEqProcessor::process_block` は外側のループがフレーム単位（`*frame = self.process_frame(*frame)`）となっており、`ADR 0057` で導入した最大 4 段カスケード Biquad（最大 8 バンド）をサンプルごとに走査している。
   `perf bench` でも `input_eqs`、`output_eqs`、`master_eqs` の計 3 箇所が毎ブロック呼ばれており、ブロック単位（外側バンド/ステージループ、内側サンプルループ）やフラットバンドのスキップ余地がある。

## 最適化候補（次の ADR 候補）

設計前提（OBS 等の配信アプリと共存するためリソース消費を最小限に抑える）と CPU 5% 前後への削減目標に照らし、以下の段階的アプローチを提案する。
これらは振る舞いや内部設計の変更を伴うため、実装前にそれぞれ ADR で承認を得る。
以下に示す削減見込みは、今回の観測値（GUI `10.2%`、ボイス変換 `6.1%`、EQ `3.9%`）から導いた推定値である。

1. **GUI 描画範囲の分離と無音時スキップ（推定削減: GUI `10.2%` → `1〜2%`）**:
   - 波形表示とレベルメータを独立した GPUI `Entity` または `canvas` サブビューへ分離し、30 fps の `cx.notify()` 対象をその領域のみに限定する。
   - 無音時（レベル変化が描画ピクセル単位で同一）には再描画通知をスキップし、ノードエディタの静的パスおよび EQ 曲線は状態変更時のみ再構築する。
2. **VoiceConversionProcessor のアイドリングおよびバイパス高速パス（推定削減: DSP `6.1%` → 無効・無変化時 `0%`）**:
   - `mode != VoiceTuningMode::LiveDynamic` かつ `effective_params.pitch_semitones == 0.0 && effective_params.formant_shift_st == 0.0 && effective_params.stereo_width_pct == 100.0`、または `effective_params.mix_pct == 0.0`、またはテール減衰後の無音ブロックでは STFT、YIN、および超越関数計算をバイパスする（遅延整合が必要な場合のみドライリングを進行）。
   - アクティブ時の STFT および位相計算についても、実数 FFT 化やベクトル化（`vForce` / SIMD）を検討する（[roadmap.md](../roadmap.md#L47) の `v1.0.0` SIMD 方針とも整合）。
3. **ParametricEqProcessor のブロック処理化と有効ステージ圧縮（推定削減: DSP `3.9%` → `1%` 未満）**:
   - `enabled == false` や `gain_db == 0.0`（Peak/Shelf）のバンドをパラメータ更新時に事前フィルタしてアクティブステージ配列を作り、ブロック単位（外側ステージ、内側フレーム）で処理して自動ベクトル化とキャッシュ局所性を高める。

## 参考文献

- リポジトリ実装:
  - `crates/voxid-gui/src/app.rs` (commit `b94deff`, L680-L697, L941-L954, L1201-L1234)
  - `crates/voxid/src/engine/voice_conversion.rs` (commit `b94deff`, L14-L16, L81-L85, L330-L390)
  - `crates/voxid/src/engine/compiled_graph.rs` (commit `b94deff`, L433-L445, L1302-L1304, L1582-L1587)
  - `crates/voxid/src/engine/graph.rs` (commit `b94deff`, L725-L775)
  - `crates/voxid/src/profiler/report.rs` (commit `b94deff`, L66-L82, L147-L156)
- 関連 ADR とロードマップ:
  - `docs/adr/0038-voice-conversion-engine-and-profile-management.md`
  - `docs/adr/0054-profiler-gui-and-dsp-granular-spans.md`
  - `docs/adr/0057-eq-steep-hpf-lpf-slope-and-direct-controls.md`
  - `docs/roadmap.md` (L47)
- 実測生データ:
  - `/usr/bin/sample` 出力（PID `95427`, 3 秒間, 1 ms 間隔, `1318` サンプル、スクラッチ出力 `voxid_gui_sample.txt`）
  - `cargo run --release -p voxid-cli --features voxid/profiling -- perf bench --blocks 4000` 出力
