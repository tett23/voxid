# ADR 0193: ニューラルノイズ抑制と音響エコーキャンセラ統合ノード（VoiceIsolation）の追加

Status: accepted-pending

## 文脈

現在の voxid には定常ノイズを抑える `GraphNodeKind::NoiseSuppressor` があるが、その実体は時間領域の単一帯域エンベロープ追従器であり、打鍵音、ファン音、環境雑音、およびスピーカーからの回り込み音（エコー）を強く抑えつつ声の明瞭度を保つ用途には力不足である。
[ADR 0040](0040-device-and-master-eq-panel-and-denoiser.md) は当時の設計判断として時間領域処理を選び、ニューラルネットワーク推論モデルを後続 ADR へ委ねていた。

一方で、音声通話や配信では、Discord の Krisp や RNNoise 相当のニューラルノイズ抑制（NS）と、スピーカー再生音がマイクへ戻る現象を防ぐ音響エコーキャンセラ（AEC）を、専門用語の知識なしにすぐ使える単一ノードとして求める声がある。
しかし、C や C++ 製の外部ライブラリを無条件に組み込むと、voxid が CI で検証している `wasm32-unknown-unknown` と `wasm32-wasip2` のビルド、クロスコンパイル、およびオーディオスレッドのゼロアロケーション規約を壊すおそれがある。

そのため本 ADR では、純粋 Rust 製のニューラル NS（`nnnoiseless`）と純粋 Rust 製の分割ブロック周波数領域適応フィルタ（PB-FDAF）による AEC を統合した専用ノード `GraphNodeKind::VoiceIsolation` を新設する設計を定める。
既存の `GraphNodeKind::NoiseSuppressor` は 0 フレーム遅延の軽量構成および既存設定との後方互換のためにそのまま維持し、新ノードでは参照入力ポート `ref_in` の任意配線、固定長リングアダプタによる 10 ms 一定遅延、および `Off`、`Light`、`Standard`、`Aggressive` のプリセットを提供する。

## 調査した事項

`.worktrees/adr-proposals`（コミット `6d004f8`）の実装および依存クレートを調査し、以下の事実を確認した。

- **グラフノードとポート定義**: [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) の `GraphNodeKind`（55〜73 行目）は `#[serde(rename_all = "snake_case")]` で直列化され、`ports()`（100〜118 行目）は `Mixer` のような多入力ノード（`(&["in", "in_a", "in_b"], &["out"])`）を既に表現できる。
  `validate_node_groups`（832〜839 行目）と [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `is_group_compatible_node_kind`（445〜448 行目）は入出力数がともに 1 のノードのみグループ化を許す。
  `validate_node_params`（926〜1052 行目）と `param_as_f64`（1079〜1085 行目）は数値型と文字列のみを検証しており、真偽値 `toml::Value::Boolean` を直接扱う分岐はまだない。
- **コンパイル済みグラフのポート合算仕様と既存 NS**: [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `CompiledNode`（1127〜1150 行目）は `input_sources: Vec<SignalSource>` のみを持ち、`CompiledAudioGraph::compile`（1408〜1422 行目）は宛先ポート `edge.to.port` を区別せず全入力エッジを `input_sources` へ追加している。
  また `process_block_with_routing`（1914〜1933 行目）は `input_sources` を単一の `self.scratch` へ加算するため、このまま 2 入力ノードへ `ref_in` を追加すると参照信号がマイク音声へ混ざる。
  既存の `NoiseSuppressorState`（679〜781 行目）は単一帯域のエンベロープ比較のみを行い、遅延は 0 フレーム（1553〜1623 行目の `latency_frames()`）である。
- **FFT とゼロアロケーション流儀**: [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs)（102〜141 行目）は事前計算した回転因子テーブルによる基数 2 FFT を実装し、音声スレッドで動的確保を行わない。
  一方で `CompiledAudioGraph` の `min_work_buffer_len()` と `work_buffer_capacities_and_ptrs()`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) 1474〜1520 行目）が全作業バッファの事前確保を検査している。
- **ライブ更新、IPC、Chain、Profiler、および UI 統合箇所**: [crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs)（391〜406 行目、810〜831 行目、875〜890 行目）は全パラメータキーが揃っていればグラフ再構築なしで `EngineCommand::SetGraphNodeParam` を発行する。
  [crates/voxid/src/engine/ipc_wire.rs](../../crates/voxid/src/engine/ipc_wire.rs)（1142〜1216 行目）は `GraphNodeParamKey` のバイナリタグ `0..=32` を使用中である。
  [crates/voxid/src/chain.rs](../../crates/voxid/src/chain.rs)（441〜459 行目）に日本語表示名、[crates/voxid/src/profiler/span.rs](../../crates/voxid/src/profiler/span.rs)（22〜51 行目）に `SpanId(1)..=SpanId(27)`（`SPAN_ID_COUNT = 28`）が定義されている。
  [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) では `node_card_height_for_group_state`（1511〜1525 行目）とカード描画（3768〜3832 行目）が複数入力ポートの縦並びチップ描画に既に対応しており、`INSERTABLE_EDGE_NODE_KINDS`（668〜679 行目）と `build_graph_with_inserted_node`（762〜774 行目）は `in` と `out` ポートの有無で辺挿入可否を判定している。
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（2067 行目、6764 行目、6774〜6778 行目）は `pipeline_add_kind` と `latency_metrics` の参照を持ち、[crates/voxid-gui/src/cpu_usage.rs](../../crates/voxid-gui/src/cpu_usage.rs) の `format_audio_status_label`（115〜138 行目、特に `graph_latency_frames` を出力する 130 行目）を呼び出して遅延を表示している。
  また、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の `GuiEngineBridge::set_graph_node_param`（6655〜6672 行目、6707〜6724 行目）は `toml_f32`（7186 行目）を用いてライブパラメータ送出を行う。
- **ビルド環境、WASM 制約、および外部クレート調査**: [Cargo.toml](../../Cargo.toml) と [crates/voxid/Cargo.toml](../../crates/voxid/Cargo.toml)（9〜28 行目）は純粋 Rust 構成であり、[.github/workflows/ci.yml](../../.github/workflows/ci.yml)（165 行目、193〜202 行目）は `wasm32-unknown-unknown` と `wasm32-wasip2` のビルドとテストを必須としている。
  `cargo info` およびレジストリのソースコードから、候補クレートの版数、ライセンス、および割り当て挙動を次のとおり確認した。
  - `nnnoiseless` `0.5.2`（`BSD-3-Clause`、`default-features = false` で依存は `easyfft` と `once_cell` のみ）: Xiph RNNoise の純粋 Rust 移植であり、48 kHz 固定、フレーム長 `FRAME_SIZE = 480`（10 ms）、入力値は `[-32768.0, 32767.0]` スケールを要求する（`src/denoise.rs:46,86-90`）。`DenoiseState::process_frame` 自体は `Vec` を生成しないが、非公開関数 `common()`（`src/lib.rs:107-136`）が初回のみ `OnceCell` を初期化し、`easyfft 0.4.2` がスレッドローカルの `RealFftPlanner`（`src/lib.rs:87-98`）と `HashMap` ベースのスクラッチバッファ（`src/dyn_size/realfft.rs:94-174`）を初回呼び出し時のみ初期化する。なお、`nnnoiseless 0.5.2` の `wasm32-unknown-unknown` / `wasm32-wasip2` ビルド通過は未確認であり、受けいれ条件 `A1` で検証する。
  - `deep_filter` `0.2.5`（`MIT/Apache-2.0`）: DeepFilterNet 系は高品質だが重みと推論基盤が大きく、軽量既定構成には重い。
  - `webrtc-audio-processing` `2.1.0` および `speexdsp` `0.1.2`（`MIT`）: C または C++ の FFI 依存があり、外部ツールチェーン不要ビルドと `wasm32` ターゲットを阻害する。
  - `aec3` `0.5.0`（`MIT OR BSD-3-Clause`）: WebRTC AEC3 の純粋 Rust 移植だが、`src/audio_processing/audio_buffer.rs:456` の実処理経路に `.to_vec()` 呼び出しが存在し、音声スレッドでのゼロアロケーション保証と両立しない。
  - `sonora-aec3` `0.3.0`（`BSD-3-Clause`、MSRV `1.91`）: WebRTC AEC3 の純粋 Rust 移植だが、MSRV `1.91` 要件、3 分割 QMF（Quadrature Mirror Filter）を含む構成の複雑さ、および非テスト実行経路におけるゼロアロケーション性が未検証であることから採用を見送る（なお `src/echo_remover.rs:786` の `.to_vec()` は `#[cfg(test)]` テスト内の呼び出しであり、実行時処理ではない）。

## 実装すること

### 1. バックエンド選定と方式比較

音声品質、リアルタイム（RT）安全性、`wasm32` 互換性、およびライセンスの両立を基準に、NS と AEC の方式を比較して選定する。

| 用途 | 候補 | 種別とライセンス | 遅延とフレーム | WASM とツールチェーン | RT ゼロアロケーション | 採否と理由 |
| --- | --- | --- | --- | --- | --- | --- |
| ニューラル NS | `nnnoiseless` `0.5.2`（`default-features = false`） | 純粋 Rust / `BSD-3-Clause` | 480 サンプル（10 ms @ 48 kHz） | C/C++ 不要、`wasm32` ビルドは実装時 `A1` で検証 | スレッド初回または `warmup_thread_local()` 後の定常状態は 0 回 | **採用**: 低 CPU（約 1〜2%）、音声区間検出（VAD: Voice Activity Detection）確率出力あり、軽量モデル内蔵 |
| ニューラル NS | `deep_filter` `0.2.5` / ONNX | Rust + ML 基盤 / `MIT/Apache-2.0` | 10〜20 ms | 重みサイズと依存が大 | 推論基盤の確保管理が必要 | **見送り**: 既定依存には重く、将来オプトイン枠とする |
| ニューラル NS | `webrtc-audio-processing` `2.1.0` | C++ FFI | 10 ms | C++ / meson 必須、`wasm32` 不可 | FFI 境界の保証困難 | **不採用**: CI のクロスビルドと `wasm32` 規約に反する |
| 既存 NS | `NoiseSuppressorState` | 内蔵時間領域処理 | 0 サンプル | 純粋 Rust | 0 回 | **維持**: 0 遅延構成と既存設定互換のために残す |
| AEC | 自前 PB-FDAF + ダブルトーク検出（DTD）+ 残留エコー抑制（RES） | 純粋 Rust（新規実装） | NS 側 480 フレームに統合（追加遅延 0） | C/C++ 不要、`wasm32` 対応 | 0 回（事前確保固定バッファと事前計算 FFT テーブル） | **採用**: 割り当て完全ゼロ、任意バッファ長整合、`voxid` 規約に完全適合 |
| AEC | `aec3` `0.5.0` / `sonora-aec3` `0.3.0` | 純粋 Rust / `MIT OR BSD-3-Clause` / `BSD-3-Clause` | 10 ms（3 分割 QMF） | `wasm32` 可（`sonora-aec3` は MSRV `1.91`） | `aec3` は実処理に `.to_vec()` あり、`sonora-aec3` は非テスト実行経路が未検証 | **見送り**: `aec3` の実処理確保、`sonora-aec3` の MSRV `1.91`・3 分割 QMF の複雑さ・ゼロアロケーション未検証のため |
| AEC | `speexdsp` `0.1.2` / WebRTC C++ | C / C++ FFI | 10〜20 ms | ネイティブツールチェーン必須 | FFI 依存 | **不採用**: `wasm32` 不可かつツールチェーン依存 |

以上の比較より、NS には `nnnoiseless`（`0.5.2`、`default-features = false`）を、AEC には `crates/voxid/src/engine/voice_isolation.rs` に実装する純粋 Rust の分割ブロック周波数領域適応フィルタ（PB-FDAF）を採用する。
[crates/voxid/Cargo.toml](../../crates/voxid/Cargo.toml) には `neural-ns` フィーチャ（既定有効 `default = ["neural-ns"]`）と任意依存 `nnnoiseless = { version = "0.5.2", default-features = false, optional = true }` を追加し、`--no-default-features` 指定時のみ純粋 Rust のスペクトルウィナー抑制へフォールバックする。

### 2. GraphNodeKind::VoiceIsolation、プリセット、および ref_in ポート

[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) の `GraphNodeKind` に `VoiceIsolation`（TOML 名 `"voice_isolation"`、英語表示名 `"Voice Isolation"`、日本語表示名 `"音声分離 (NS+AEC)"`）を追加する。
`ports()` は `(&["in", "ref_in"], &["out"])` を返し、`intermediate_kinds()` へ `Self::VoiceIsolation` を加える。
`in` ポートが 2 本あるため、`validate_node_groups` と `is_group_compatible_node_kind` により `NodeGroupConfig` への組み込みは自動的に禁止される。

`ref_in` ポートは任意接続とする。
`ref_in` が未接続の場合、AEC 適応フィルタ更新をスキップし、NS（および有効な場合は音声ゲート）のみで動作する。
スピーカー音の回り込みを消したい利用者は、マイク主経路とは独立した上流または別系統の枝（`InputSourceKind::SystemAudio` やアプリ音声の `Input` ノード、あるいは BGM 再生系からスピーカー `Output` へ向かう途中の `Splitter` 出力など）を `ref_in` へ配線する。
なお、`VoiceIsolation` の下流（`VoiceIsolation.out -> ... -> Splitter -> VoiceIsolation.ref_in`）から `ref_in` へ戻る閉路は `AudioGraphConfig::validate_and_sort` が `GraphValidationError::CycleDetected` として拒否し、また `Output` ノードは出力ポートを持たないため意図しないフィードバック閉路は作られない。

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) にはプリセット列挙型 `VoiceIsolationPreset`（`Off`、`Light`、`Standard`、`Aggressive`）を定義し、各プリセットに対応する既定パラメータを次の表のとおり定める。

| プリセット | `ns_enabled` | `ns_strength` | `aec_enabled` | `aec_strength` | `residual_echo_suppression` | `voice_gate_threshold_db` |
| --- | --- | --- | --- | --- | --- | --- |
| `Off` (`"off"`) | `false` | `0.0` | `false` | `0.0` | `0.0` | `-90.0` |
| `Light` (`"light"`) | `true` | `0.55` | `true` | `0.55` | `0.35` | `-75.0` |
| `Standard` (`"standard"`、既定) | `true` | `0.85` | `true` | `0.85` | `0.70` | `-60.0` |
| `Aggressive` (`"aggressive"`) | `true` | `1.00` | `true` | `1.00` | `0.95` | `-48.0` |

`validate_node_params` には `GraphNodeKind::VoiceIsolation` 分岐を追加し、全パラメータの型と値域を検証する。
TOML 検証における受け付け規則は次のとおり定める。
- `ns_enabled` と `aec_enabled`: `toml::Value::Boolean` または厳密な整数 `toml::Value::Integer(0 | 1)` のみを受け付け、小数値や `0`/`1` 以外の整数および文字列は `InvalidParameter` として拒否する。
- `preset`: `toml::Value::String`（`"off"`、`"light"`、`"standard"`、`"aggressive"`）または厳密な整数 `toml::Value::Integer(0..=3)` のみを受け付け、小数値や範囲外整数および未知文字列は `InvalidParameter` として拒否する。
- 連続値パラメータ（`ns_strength`、`aec_strength`、`aec_delay_ms`、`residual_echo_suppression`、`voice_gate_threshold_db`）: 既存の `validate_numeric_range` により有限の `Float` または `Integer` を範囲内で受け付け、`NaN`・`±Inf`・範囲外値は拒否する。

一方、`EngineCommand::SetGraphNodeParam` で `f32` を受け取る `VoiceIsolationProcessor::set_param` および `VoiceIsolationPreset::from_param_f32` では、真偽値キーは `v >= 0.5` を `true`（`false` は `< 0.5`）として扱い、`preset` は有限値を `round().clamp(0.0, 3.0)` で `0..=3` に丸めて解決し、連続値キーは有効範囲へクランプする（非有限値は無視する）。

| TOML キー | `GraphNodeParamKey` | 範囲 | 既定値（`Standard`） | UI 刻み | 単位と役割 |
| --- | --- | --- | --- | --- | --- |
| `preset` | `VoiceIsolationPreset` | `"off"`, `"light"`, `"standard"`, `"aggressive"` | `"standard"` | なし | 一括プリセット識別子 |
| `ns_enabled` | `NsEnabled` | `false` / `true` | `true` | なし | ニューラル NS 有効化 |
| `ns_strength` | `NsStrength` | `0.0..=1.0` | `0.85` | `0.01` | NS ドライ/ウェット適用強度 |
| `aec_enabled` | `AecEnabled` | `false` / `true` | `true` | なし | AEC 有効化（`ref_in` 接続時に動作） |
| `aec_strength` | `AecStrength` | `0.0..=1.0` | `0.85` | `0.01` | 適応フィルタステップ強度 |
| `aec_delay_ms` | `AecDelayMs` | `0.0..=200.0` | `0.0` | `1.0` | 参照遅延の手動オフセット（`0.0` は自動推定） |
| `residual_echo_suppression` | `ResidualEchoSuppression` | `0.0..=1.0` | `0.70` | `0.01` | ポストフィルタ残留エコー抑制強度 |
| `voice_gate_threshold_db` | `VoiceGateThresholdDb` | `-90.0..=-20.0` | `-60.0` | `1.0` | VAD 連動ゲート閾値（`-90.0` で実質無効） |

### 3. 信号処理パイプラインと 480 サンプルフレームアダプタ

`crates/voxid/src/engine/voice_isolation.rs` を新設し、`VoiceIsolationProcessor` を実装する。
あらゆるホストバッファ長（`64`、`128`、`256`、`512`、および任意の `1..=MAX_BUFFER_FRAMES`）で途切れやジッタなく動作させるため、容量 `480 + MAX_BUFFER_FRAMES`（`4576` フレーム）の事前確保済み FIFO（`mic_in_fifo`、`ref_in_fifo`、`out_fifo`）を備える。
`sample_rate_hz < 44_100` を含む 48 kHz 以外のサンプルレート（`8 kHz`〜`192 kHz`）では、事前確保した 4 タップ Catmull-Rom 補間リサンプラにより、1 ブロックの入力（最大 `MAX_BUFFER_FRAMES`）を 48 kHz 換算で `480` フレーム以下となる小チャンク単位（事前確保した固定スクラッチ最大 `480` フレーム）へ分割して 48 kHz FIFO へ逐次投入・取り出しを行う。これによりアップサンプリング倍率が大きい低レート環境でも FIFO 容量 `480 + MAX_BUFFER_FRAMES` を溢れさせずにゼロアロケーションで動作する。

初期化および `reset_dsp_state()` 時に、`out_fifo` を `480` サンプルの無音 `[0.0, 0.0]` で事前充填し、`in_fifo_len = 0`、`out_fifo_len = 480` とする。
`VoiceIsolationProcessor::process_block` は [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs) と同様にクリックレスの有効化・バイパスランピング（`enable_gain`、`wet_mix`、`sync_enable_bypass_state`）を内部で管理し、無効化またはバイパスのランプが整定（`enable_gain <= 0.0` または `wet_mix <= 0.0`）した時点で `self.reset_dsp_state()` を呼び出して内部状態を初期化する。
各サンプル `i = 0..n`（48 kHz 換算）では次の順序で処理する。
1. `out_fifo` から 1 フレームを取り出して出力へ書く。
2. `mic_in[i]` と `ref_in`（未接続時は `[0.0, 0.0]`）をサニタイズし、`mic_in_fifo` と `ref_in_fifo` へ 1 フレーム追加する。
3. `in_fifo_len == 480` に達したら 480 サンプルフレーム処理を実行し、結果の 480 サンプルを `out_fifo` へ書き込んで `in_fifo_len` を 0 に戻す。

48 kHz 動作時は、この「先取り出し、後蓄積、満杯実行」の規則により、すべての時刻で `in_fifo_len + out_fifo_len == 480` が保たれ、コールバック長 `n` に依らず厳密に `480` サンプル（`10.0 ms`）の一定アルゴリズム遅延を実現する。
サンプルレートが 48 kHz 以外（44.1 kHz や 96 kHz 等）の場合は、前述の事前確保したチャンク分割型 4 タップ Catmull-Rom 補間リサンプラで 48 kHz との間を変換し、`latency_samples()` を `((480.0 * sample_rate_hz as f64) / 48_000.0).round() as usize` として返す。

480 サンプルフレーム内部の DSP パイプラインは、必ず「ハイパスフィルタ、AEC、残留エコー抑制（RES）、ニューラル NS、VAD 音声ゲート」の順で直列適用する。
非線形なスペクトルマスクを持つ NS より先に線形 AEC を行うことで、スピーカー参照信号とマイク回り込み信号の線形相関を保ったまま高いエコー消去量（ERLE）を得られる。

- **DC カット / 80 Hz ハイパスフィルタ**: `BiquadState`（`BiquadKind::HighPass`、`80.0 Hz`、`Q = FRAC_1_SQRT_2`）を `mic`（L/R）および `ref` モノラル和へ適用する。
- **PB-FDAF 音響エコーキャンセラ（`aec_enabled` かつ `ref_in` 接続時）**:
  - 参照信号モノラル和 `0.5 * (ref_l + ref_r)` を長さ `13,440` サンプル（`280 ms` @ 48 kHz）のリングバッファへ格納し、手動 `aec_delay_ms`（`0..=9600` サンプル）と 12 kHz 間引き相互相関による自動遅延推定で参照ウィンドウを整列する。
  - 480 サンプルフレームを `B = 240` サンプル（`5 ms`）の 2 サブブロックに分け、FFT 長 `N = 512`、フィルタ長 `L_h = 240`、パーティション数 `P = 16`（`3840` サンプル、残響長 `80 ms`）のオーバーラップセーブ PB-FDAF を適用する。円環畳み込みエイリアシングを避けるため `B + L_h - 1 = 479 <= 512` を満たし、各パーティション更新で勾配制約（先頭 240 タップのみ保持し後半 272 要素をゼロ化）を行う。
  - 事前計算した 512 点基数 2 実数 FFT 回転因子テーブル（[crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs) と同方式）を使い、スレッドローカル確保を一切発生させない。
  - ダブルトーク検出器（DTD）は Geigel 比および周波数領域コヒーレンス `|S_ye|^2 / (S_yy * S_ee + eps)` を併用し、近端発話中はステップサイズを抑えてフィルタ発散を防ぐ。さらに出力電力が入力電力の `1.5` 倍を超えた場合は適応重みを安全リセットして原音パスへ退避する。
- **残留エコー抑制（RES）ポストフィルタ**: 線形エコー推定スペクトル `Y_hat(k)` と誤差スペクトル `E(k)` からサブバンドの残留エコー比を求め、パラメータ `residual_echo_suppression`（`0.0..=1.0`）に応じたウィナー型スペクトル減衰を適用する。
- **ニューラルノイズ抑制（`ns_enabled` 時）**: `Box<DenoiseState<'static>>` を L/R 用に 2 基保持し、`[-32768.0, 32767.0]` へスケーリングして `process_frame` を実行する。480 サンプルすべてで `|L - R| < 1e-7` の場合は L チャンネルのみ計算して R へ複製するモノラル高速経路を通り、CPU 負荷を半減させる。出力は `ns_strength` で前段信号と線形ブレンドする。
- **VAD 連動音声ゲート**: `nnnoiseless` が返す `vad_prob` と処理後フレーム RMS を用い、`voice_gate_threshold_db`（`-90.0..=-20.0` dB）を下回る無発話区間の打鍵音残渣をアタック 3 ms、リリース 60 ms で滑らかに減衰させる。

`nnnoiseless` の `common()` はクレート非公開（`fn common()`）であるため、`VoiceIsolationProcessor::from_params` および `VoiceIsolationProcessor::warmup_thread_local()` の中でダミーの `DenoiseState` に対して `process_frame` を 1 回だけ呼び出し、`COMMON`（`OnceCell`）ならびに実行スレッドの `easyfft` `thread_local` プランナと `HashMap` スクラッチバッファ（`dyn_size/realfft.rs:94-174`）を事前確保する。
アプリ制御スレッドやユニットテストでは開始時に `warmup_thread_local()` を呼び出し、OS 管理のオーディオコールバックスレッド（CoreAudio AUHAL など事前初期化点へ介入できないスレッド）では当該スレッドでの初回ブロック処理がスレッドローカル状態のウォームアップとなり、それ以降の定常ブロック処理はすべてゼロアロケーションで動作する。

### 4. CompiledAudioGraph、Reconciler、IPC Wire、および Profiler 統合

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) において、参照入力ポート `ref_in` を主信号 `scratch` と分離して扱う仕組みを導入する。
`CompiledNode` に `ref_sources: Vec<SignalSource>` と `voice_isolation: Option<Box<VoiceIsolationProcessor>>` を、`CompiledAudioGraph` に `ref_scratch: Vec<StereoFrame>`（長さ `MAX_BUFFER_FRAMES`）を追加する。
`CompiledAudioGraph::compile` では `nodes[to_n].kind == GraphNodeKind::VoiceIsolation && edge.to.port == "ref_in"` の辺だけを `ref_sources` へ振り分け、それ以外は従来どおり `input_sources` へ追加する。
これにより `latency_frames()` の `in_lat` は主信号パス `input_sources` のみを辿り、`VoiceIsolation` ノード自身の遅延は有効かつ非バイパス時に `voice_isolation.latency_samples()`（48 kHz で `480`）、無効またはバイパス時に `0` を返す。

`process_block_with_routing` は `self.nodes[idx].ref_sources` が非空の場合のみ `sum_signal_sources` で `self.ref_scratch` へ合算し、`process_compiled_node` へ `Option<&[StereoFrame]>` として渡す。
`min_work_buffer_len()` と `work_buffer_capacities_and_ptrs()` には `self.ref_scratch` を含める。ノードの無効化・バイパス整定後のリセットは `VoiceConversion` と同じく `VoiceIsolationProcessor::process_block` 内から `self.reset_dsp_state()` を呼び出して実行し、さらに `reset_compiled_node_state` にも `if let Some(ref mut vi) = node.voice_isolation { vi.reset_dsp_state(); }` を追加する。

パラメータ、リコンサイラ、および IPC 統合では、`GraphNodeParamKey`（および [crates/voxid/src/engine/ipc_wire.rs](../../crates/voxid/src/engine/ipc_wire.rs) の `u8` タグ `33..=40`）へ前節の 8 キーを追加する。
[crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs) の `diff_graph`（810〜831 行目）および `toml_param_f32`（875〜890 行目）と、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の `GuiEngineBridge::set_graph_node_param`（6655〜6672 行目、6707〜6724 行目、および `toml_f32` 7186 行目）に `GraphNodeKind::VoiceIsolation` を追加し、`toml::Value::Boolean` と `VoiceIsolationPreset` 文字列を `f32` へ変換できるようにする。
また、`reconciler.rs` が変更キーを `BTreeMap` の辞書順（`"aec_*"`・`"ns_*"` が `"preset"` より先）で送出してもパラメータ衝突を起こさないよう、確定的な更新契約として次のとおり定める。GUI のプリセット選択時は（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) 5093〜5115 行目の `VoiceProfile` と同様に）対象ノードの `preset` および関連パラメータ群を `StateAction::SetGraph` で一括更新して単一の Undo ステップとし、`VoiceIsolationProcessor::set_param(GraphNodeParamKey::VoiceIsolationPreset, ...)` 自体はプリセット識別子のみを更新して他の 7 パラメータを上書きしない。

プロファイラとポータブルチェーン統合では、[crates/voxid/src/profiler/span.rs](../../crates/voxid/src/profiler/span.rs) に `SPAN_DSP_VOICE_ISOLATION: SpanId = SpanId(28)`（`"DSP::VoiceIsolation"`、カテゴリ `"dsp"`）を追加し、`SPAN_ID_COUNT` を `29` に更新する。
あわせて [crates/voxid/src/chain.rs](../../crates/voxid/src/chain.rs) の `kind_display_name_ja` に `GraphNodeKind::VoiceIsolation => "音声分離 (NS+AEC)"` を追加し、ポータブルチェーンでも利用可能にする。

### 5. ノードエディタ UI とプリセット操作

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) のツールバー `add_bar` に `GraphNodeKind::VoiceIsolation`（ID と `debug_selector` は `add-node-voice-isolation`）を追加し、`INSERTABLE_EDGE_NODE_KINDS`（長さ 11）へも追加してマイク出力辺への 1 クリック挿入（`ref_in` 未接続の NS 単体モードから開始）を可能にする。
また、`build_graph_after_node_delete_with_reconnect`（180〜231 行目）において `VoiceIsolation` ノード削除時の自動再配線は `in_edge.to.port == "in"` の主入力辺のみを対象とし、`ref_in` 辺は下流ノードへ絶対に再接続しない。
さらに `kind_slug` は `"voice-isolation"`、`default_intermediate_node_params` は `Standard` プリセットの全 8 キーを設定し、`dsp_node_param_range_opt`（5807 行目）および `dsp_param_slider_step`（5854 行目）へ全連続値パラメータの範囲と刻みを登録し、`dsp_node_param_summary` は例として `"Std NS85% AEC85% 10ms"`（`ref_in` 未接続または AEC 無効時は `"Std NS85% 10ms"`）を返す。

インラインインスペクタ `render_graph_inspector` には `GraphNodeKind::VoiceIsolation` 専用セクションを追加し、以下の要素を配置する。
- プリセット選択ボタン行（`Off`、`Light`、`Standard`、`Aggressive`）
- 独立トグル（`Noise Suppression` オン/オフ、`Echo Cancel (AEC)` オン/オフ）と、`ref_in` 未接続時に「スピーカー音を消すには System Audio 等を `ref_in` へ接続」と示す状態表示
- スライダ行（`NS Strength`、`AEC Strength`、`RES`、`Delay (ms)`、`Voice Gate (dB)`）
- 固定のアルゴリズム遅延表示ラベル（例: `Algorithmic Latency: 10.0 ms (480 frames @ 48 kHz)`）

## 実装しないこと

- DeepFilterNet や ONNX Runtime（`ort` / `tract`）などの大型推論モデルの既定ビルドへの同梱（既定ビルド時間とバイナリサイズ、および `wasm32` 対応を守るため、将来必要になった場合に別フィーチャとして検討する）。
- WebRTC C++（`webrtc-audio-processing`）や `speexdsp` C FFI の採用。
- 48 kHz 以外のサンプルレートで専用に学習し直した RNN 重みの同梱（48 kHz 固定の RNNoise モデルへリサンプリング接続する）。
- 既存 `GraphNodeKind::NoiseSuppressor` の処理変更や廃止（0 フレーム遅延互換のためそのまま維持する）。
- `NodeGroupConfig` への `VoiceIsolation` ノードの組み込み許可（2 入力ポート `in` と `ref_in` を持つためグループ対象外とする）。

## 型とデータ構造

[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) および [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に追加する型は次のとおりとする。

```rust
// crates/voxid/src/graph.rs
pub enum GraphNodeKind {
    // 既存バリアント省略
    Reverb,
    VoiceIsolation,
}

// crates/voxid/src/config.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceIsolationPreset {
    Off,
    Light,
    #[default]
    Standard,
    Aggressive,
}

impl VoiceIsolationPreset {
    pub fn parse(s: &str) -> Option<Self>;
    pub const fn as_str(self) -> &'static str;
    pub const fn display_name(self) -> &'static str;
    pub const fn to_param_f32(self) -> f32;
    pub fn from_param_f32(v: f32) -> Self;
}
```

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) および `crates/voxid/src/engine/voice_isolation.rs` の主要シグネチャは次のとおりとする。

```rust
// crates/voxid/src/engine/compiled_graph.rs
pub enum GraphNodeParamKey {
    // 既存バリアント 0..=32 省略
    VoiceIsolationPreset,      // tag 33: "preset"
    NsEnabled,                 // tag 34: "ns_enabled"
    NsStrength,                // tag 35: "ns_strength"
    AecEnabled,                // tag 36: "aec_enabled"
    AecStrength,               // tag 37: "aec_strength"
    AecDelayMs,                // tag 38: "aec_delay_ms"
    ResidualEchoSuppression,   // tag 39: "residual_echo_suppression"
    VoiceGateThresholdDb,      // tag 40: "voice_gate_threshold_db"
}

struct CompiledNode {
    // 既存フィールド省略
    input_sources: Vec<SignalSource>,
    ref_sources: Vec<SignalSource>,
    voice_isolation: Option<Box<VoiceIsolationProcessor>>,
}

// crates/voxid/src/engine/voice_isolation.rs
pub const VOICE_ISOLATION_FRAME_SAMPLES: usize = 480;
pub const VOICE_ISOLATION_MAX_DELAY_MS: f32 = 200.0;

pub struct VoiceIsolationProcessor { /* 事前確保 FIFO、PB-FDAF、Box<DenoiseState> 等 */ }

impl VoiceIsolationProcessor {
    pub fn warmup_thread_local();
    pub fn from_params(params: &BTreeMap<String, toml::Value>, sample_rate_hz: u32) -> Self;
    pub fn set_param(&mut self, key: GraphNodeParamKey, value: f32);
    pub fn sync_enable_bypass_state(&mut self, enabled: bool, bypass: bool);
    pub fn reset_dsp_state(&mut self);
    pub const fn latency_samples(&self) -> usize;
    pub fn process_block(
        &mut self,
        mic_in: &[StereoFrame],
        ref_in: Option<&[StereoFrame]>,
        out: &mut [StereoFrame],
        enabled: bool,
        bypass: bool,
    );
}
```

## 不変条件

- `I1`: `VoiceIsolationProcessor::process_block` は、`warmup_thread_local()` 実行後の定常状態において、任意の `n`（`1..=MAX_BUFFER_FRAMES`）、任意の有効パラメータ、および非有限値（`NaN` や `±Inf`）入力に対してヒープ確保と解放およびロックを 0 回で行い、常に有限値（`is_finite()`）のみを出力する。
- `I2`: 48 kHz 動作時の `VoiceIsolationProcessor` は、64、128、256、および 512 を含む任意のブロック長 `n` に対して `in_fifo_len + out_fifo_len == 480` を保ち、有効かつ非バイパス時に `CompiledAudioGraph::latency_frames()` は `480`（無効またはバイパス時は `0`）を返す。
- `I3`: `CompiledAudioGraph` の配線処理において、`VoiceIsolation.ref_in` へのエッジは `ref_sources` のみに接続されて主入力 `scratch` へ加算されず、`ref_in` 未接続時（`ref_in: None`）は AEC による主信号の減衰や破綻を起こさずに NS 単体として動作する。
- `I4`: `VoiceIsolation` の全パラメータは値域（`ns_strength` ∈ `[0.0, 1.0]`、`aec_strength` ∈ `[0.0, 1.0]`、`aec_delay_ms` ∈ `[0.0, 200.0]`、`residual_echo_suppression` ∈ `[0.0, 1.0]`、`voice_gate_threshold_db` ∈ `[-90.0, -20.0]`）へクランプされ、無効化時またはバイパス整定後の状態リセットにより残留残響と適応フィルタ状態がゼロクリアされる。
- `I5`: 48 kHz の定常雑音混入音声（`SNR = 0 dB`）に対し、`Standard` プリセット（`ref_in` 未接続）は雑音区間 RMS を `10 dB` 以上減衰させつつクリーン発話区間 RMS の `85%` 以上を保持する。
- `I6`: 48 kHz の既知スピーカ回り込み信号（遅延 `25 ms`、模擬残響尾、エコーリターンロス `ERL = 0 dB`、すなわち近端発話と同等レベルのエコー入力）に対し、`Standard` プリセット（`ref_in` 接続）は `1.5 s` 以内に収束して単一遠端区間で `15 dB` 以上の ERLE を達成し、ダブルトーク区間の近端発話エネルギーを `80%` 以上保持する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空ブロック（`n = 0`）、64、128、256、512、および 4096 フレーム入力 | `n = 0` は安全に 0 処理され、その他は割り当て 0 回、遅延 480 サンプル一定で処理される | `I1, I2` |
| `ref_in` 未接続で `mic_in` に定常ホワイト/ファン雑音 + 発話信号を入力 | 雑音が `10 dB` 以上抑圧され、発話区間の `85%` 以上が保たれる | `I3, I5` |
| `ref_in` に既知遠端音声、`mic_in` に 25 ms 遅延した同エコー（単独および近端音声重畳）を入力 | 1.5 s 以内に `15 dB` 以上の ERLE に収束し、近端音声を消さない | `I3, I6` |
| `mic_in` または `ref_in` に `NaN` / `+Inf` を含むブロックを入力 | 内部状態を安全回復し、全出力サンプルが有限値になる | `I1, I4` |
| 範囲外パラメータ（例: `aec_delay_ms = 999.0`, `ns_strength = -1.0`）または NodeGroup 組み込み | パラメータは範囲内へクランプされ、NodeGroup 組み込みは検証エラーで拒否される | `I3, I4` |
| `bypass = true` 遷移後の `enabled = false` 遷移および再有効化 | 無効化で無音、バイパス整定後とリセット後に残留状態がゼロ化される | `I2, I4` |

## 受けいれ条件

- `A1` (`adr0193_a1_graph_kind_ports_and_wasm_build`): `GraphNodeKind::VoiceIsolation` の TOML 往復、`(&["in", "ref_in"], &["out"])` ポート検証、`NodeGroupConfig` 組み込み拒否、既存 `NoiseSuppressor` 互換、および `wasm32-unknown-unknown` / `wasm32-wasip2` ビルド通過が検証される。
- `A2` (`adr0193_a2_zero_alloc_and_fixed_latency_across_buffer_sizes`): `warmup_thread_local()` 後の `CompiledAudioGraph::process_block` がブロック長 `64`、`128`、`256`、`512` すべてでヒープ確保 0 回、解放 0 回、出力有限、かつ遅延 `480` フレーム一定で動作することが検証される。
- `A3` (`adr0193_a3_ns_snr_improvement_and_voice_preservation`): 合成音声とファン/白色雑音（`SNR = 0 dB`）を入力した際に、`Standard` プリセットが雑音区間を `10 dB` 以上抑圧しつつ音声区間の `85%` 以上を保持することが検証される。
- `A4` (`adr0193_a4_aec_erle_and_double_talk_preservation`): 模擬室間エコー（25 ms 遅延 + FIR 残響、`ERL = 0 dB`）を `ref_in` 接続で処理した際に、1.5 s 以内に `15 dB` 以上の ERLE を達成し、ダブルトーク時も近端発話の `80%` 以上を保持し、`ref_in` 音声が `out` へ直接混入しないことが検証される。
- `A5` (`adr0193_a5_realtime_cpu_budget_and_reconciler_live_params`): 48 kHz かつ `480` サンプル処理のリリースビルド処理時間が 1 フレームあたり `1.5 ms`（RT 予算比 15%）以下であること、および `EngineReconciler::diff` と `ipc_wire` タグ `33..=40` がグラフ再構築なしにライブ更新できることが検証される。
- `A6` (`adr0193_a6_gui_palette_inspector_presets_and_latency_badge`): `voxid-gui` でツールバー追加、辺挿入メニュー、プリセットボタン（`Off`、`Light`、`Standard`、`Aggressive`）、NS/AEC トグル、スライダ、および `10.0 ms` 遅延表示が検証される。

## テスト設計

- `adr0193_i1_i2_a1_a2_voice_isolation_zero_alloc_and_buffer_sizes`: `CompiledAudioGraph` 上に `VoiceIsolation` を配置し、`warmup_thread_local()` 後に `set_thread_counting(true)` を有効化して `64`、`128`、`256`、`512` フレームおよび `NaN`/`Inf` 入力で `process_block` を実行し、`thread_alloc_count() == 0`、`thread_dealloc_count() == 0`、出力有限性、および `latency_frames() == 480`（バイパスまたは無効時は `0`）を検証する。
- `adr0193_i3_i5_a3_voice_isolation_ns_snr_and_voice_clarity`: `ref_in` 未接続で、基本周波数 150 Hz 系の倍音合成発話区間と定常ファン/白色雑音区間（`SNR = 0 dB`）を交互に入力し、無発話雑音区間で `10 dB` 以上の減衰と発話区間で `85%` 以上の RMS 保持を検証する。
- `adr0193_i3_i6_a4_voice_isolation_aec_erle_and_double_talk`: 既知の遠端ピンク雑音と模擬音声信号を `25 ms` 遅延と減衰 FIR（`ERL = 0 dB`）に通して `mic_in` へ混ぜ、`ref_in` へ元信号を接続した状態で `2.0 s` 分処理し、後半 `0.5 s` の ERLE が `15 dB` 以上であること、ダブルトーク区間の近端発話 RMS が `80%` 以上残ること、および `ref_in` 単独入力時に出力へ漏れないことを検証する。
- `adr0193_i4_a1_a5_reconciler_ipc_wire_and_param_clamping`: `GraphNodeKind::VoiceIsolation` の TOML パラメータ検証（真偽値または厳密整数 `0`/`1`、プリセット文字列または厳密整数 `0..=3`、小数値・範囲外値・不正型の拒否）、`VoiceIsolationProcessor::set_param` での範囲外 `f32` クランプ、`NodeGroupConfig` 組み込み時の `IncompatibleGroupNodeArity` エラー、`ipc_wire` タグ `33..=40` の往復、および `EngineReconciler::diff` が全パラメータ変更で `SwapCompiledGraph` を起こさないことを検証する。
- `adr0193_a5_voice_isolation_cpu_budget_bench`: 48 kHz 環境で `2.0 s` 分（`200` ブロック × `480` サンプル、L/R 非同一ステレオおよび L==R モノラル両条件）を計測し、リリース構成で 10 ms フレームあたり平均処理時間が `1.5 ms` 以下であることを検証する。
- `adr0193_a6_gui_voice_isolation_node_and_presets`: `voxid-gui` テストで `add-node-voice-isolation`、`INSERTABLE_EDGE_NODE_KINDS`、`dsp_node_param_range_opt` / `dsp_node_param_range`、`dsp_param_slider_step`、`clamp_dsp_node_param`、`build_graph_after_node_delete_with_reconnect`（`in` のみ再接続し `ref_in` を再接続しないこと）、`StateAction::SetGraph` 経由のプリセット一括適用、およびインスペクタ内の遅延表示と `ref_in` チップ描画を検証する。

## トレードオフ

`nnnoiseless` と自前 PB-FDAF を組み合わせる設計は、DeepFilterNet3 や最新の DNN ベース超低歪みエコー抑圧器と比べると、極端な非線形スピーカー歪みや残響が極めて長い部屋での追従上限（本設計では `80 ms` 残響尾 + `200 ms` 遅延補正）において理論上やや控えめな性能に留まる。
しかし、外部 C/C++ ツールチェーンと巨大モデル重みを排除できるため、macOS、Linux、Windows、および `wasm32` 全ターゲットでの単一ビルド維持、RT ゼロアロケーション保証、そして 10 ms 固定アルゴリズム遅延での実用的な Discord 級ノイズおよびエコーの除去を同時に満たせる。

また、`VoiceIsolation` へ 480 サンプル（10 ms）の固定アルゴリズム遅延を受け入れる代わりに、ホストバッファ長（64〜512）と無関係に RNNoise へ正確な 480 サンプル単位を供給できる。
超低遅延（0 フレーム）を最優先したい既存用途には従来の `GraphNodeKind::NoiseSuppressor` をそのまま残しているため、利用者はグラフ上で用途に応じて使い分けられる。

## 参考文献

- [ADR 0040: デバイス別・マスターパラメトリック EQ パネルとノイズ抑制・パイプライン管理](0040-device-and-master-eq-panel-and-denoiser.md)
- [ADR 0108: 遅延メトリクスと DSP 最適化](0108-latency-reduction-and-dsp-bottleneck-optimization.md)
- [ADR 0133: クリックレス DSP ノード有効化・バイパスクロスフェード](0133-click-free-dsp-node-enable-and-bypass-crossfade.md)
- [ADR 0156: CompiledNode ランピング・バイノーラル状態リセット・IPC 同期の修正](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)
- [ADR 0158: 宣言的状態リコンサイラアーキテクチャ](0158-declarative-state-reconciler-architecture.md)
- [ADR 0163: ゼロアロケーションのステレオリバーブ DSP ノードの追加](0163-reverb-dsp-node.md)
- [ADR 0170: ポータブル DSP チェーン TOML インポート・エクスポート](0170-portable-dsp-chain-toml-import-export.md)
- `nnnoiseless` v0.5.2 (https://github.com/jneem/nnnoiseless)
- `aec3` v0.5.0 (https://github.com/RubyBit/aec3-rs) および `sonora-aec3` v0.3.0 (https://github.com/dignifiedquire/sonora)
