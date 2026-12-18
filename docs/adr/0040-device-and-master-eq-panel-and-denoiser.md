# ADR 0040: デバイス別・マスターパラメトリック EQ パネルとノイズ抑制・パイプライン管理

Status: superseded-pending [{"part":"下部 EQ パネルの Device EQ タブ切替","by":["docs/adr/0073-remove-device-eq-panel-tab.md"]}]

## 文脈

[ロードマップ](../roadmap.md) の `v1.0.0-rc.2` では、左サイドバーで選択した入出力デバイスごとの個別 EQ と全体へ適用するマスター EQ をメイン画面上で切り替え、周波数特性カーブを見ながらバンドごとに調整できる機能が求められている。さらに同リリース候補版では、声変換パイプラインのステージ追加・削除・並び替え・有効無効切り替えを GUI から行えるようにし、ノイズ抑制／ノイズ除去ステージを組み込めるようにする必要がある。

現状の [ADR 0037](0037-node-editor-dsp-parameter-controls-and-processing.md) はグラフ上の `Equalizer` ノードに対して 3 バンド固定周波数・固定 Q 値の Biquad 処理を導入したが、入出力デバイス単位やマスター段のパラメトリック EQ 設定、メイン画面の周波数特性カーブ描画、および `GraphNodeKind::NoiseSuppressor` の実処理は未実装のままである。本 ADR では、これらをリアルタイム音声処理のゼロアロケーション制約および [ADR 0034](0034-metering-silence-skip-and-waveform-quad-rendering.md)・[ADR 0036](0036-waveform-4px-two-quad-simplification.md) の低 CPU 描画方針と両立させる設計を定める。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoxidConfig`（18〜45 行目）、`InputDevice`（363〜385 行目）、および `OutputDevice`（389〜401 行目）には、デバイス別またはマスターのパラメトリック EQ バンド配列を保持するフィールドが存在しない。
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `BiquadKind`（71〜75 行目）は `LowShelf`、`Peaking`、`HighShelf` の 3 種を持ち、`BiquadState::set_coefficients`（103〜155 行目）は周波数・Q 値・ゲイン・サンプルレートから Biquad 係数を算出するが、`DspNodeParams::update_eq_coefficients`（230〜253 行目）では 100 Hz / 1000 Hz / 8000 Hz に固定されている。
- 同ファイルの `GraphNodeKind::VoiceConversion | GraphNodeKind::NoiseSuppressor` 分岐（817〜829 行目）は、`enabled == false` で無音、それ以外は入力サンプルをサニタイズして出力へコピーするのみのパススルースタブとなっている。
- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) の `GraphNodeKind`（31〜46 行目）には `NoiseSuppressor` が既に定義されており、入出力ポート `(&["in"], &["out"])` を持つ中間ノードとして登録されている。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の波形・メーター描画は `window.paint_quad` を用いて GPUI の `BoundsTree` 負荷を抑える設計（[ADR 0034](0034-metering-silence-skip-and-waveform-quad-rendering.md)、[ADR 0036](0036-waveform-4px-two-quad-simplification.md)）を採用している。

## 実装すること

本 ADR では、以下 3 領域の仕様を定める。

### 1. デバイス別・マスターパラメトリック EQ の設定とゼロアロケーション処理

`VoxidConfig` の `InputDevice`、`OutputDevice`、およびルートレベル（マスター EQ 用）に、`EqBandConfig` の固定上限配列または `Vec`（既定 4〜6 バンド、最大 8 バンド）と EQ バイパスフラグを追加する。各バンドは中心／カットオフ周波数（`freq_hz`: `20.0..=20000.0` Hz）、ゲイン（`gain_db`: `-24.0..=24.0` dB）、Q 値（`q`: `0.1..=18.0`）、フィルタ種別（`EqFilterType`: `LowShelf`, `Peaking`, `HighShelf`, `LowPass`, `HighPass`）、およびバンド単位の `enabled` を保持する。

`AudioEngineRuntime` と `CompiledAudioGraph` は、入力デバイス段・出力バス段・マスター段それぞれに固定長配列 `[BiquadState; MAX_EQ_BANDS]`（`MAX_EQ_BANDS = 8`）を事前割り当てして保持し、`process_block` およびライブパラメータ更新経路でヒープ割り当てやロックを一切行わずにステレオ Biquad フィルタを直列適用する。パラメータ変更時は `freq_hz`、`gain_db`、`q` を上記範囲へクランプした上で `BiquadState::set_coefficients` を更新し、非有限値入力に対しても有限値のみを出力する。

### 2. メイン画面 EQ パネルと GPU `paint_quad` による周波数特性カーブ描画

`crates/voxid-gui` のメイン画面に、左サイドバーで選択中の入出力デバイス EQ とマスター EQ をタブ／トグルで切り替える EQ パネルを追加する。パネル上部には対数周波数軸（`20 Hz`〜`20 kHz`）と振幅軸（`-24 dB`〜`+24 dB`）のグリッドを持つ周波数特性カーブ領域を配置し、全有効バンドの合成マグニチュード応答 `H(f)`（dB）を 4 px 間隔程度の離散列として `window.paint_quad` で描画する。

[ADR 0034](0034-metering-silence-skip-and-waveform-quad-rendering.md) および [ADR 0036](0036-waveform-4px-two-quad-simplification.md) に従い、カーブ描画はパス生成やフレームごとの動的バッファ確保を行わず、固定刻みの垂直または階段状 `quad` 群とバンドごとのハンドル `quad` のみを `paint_quad` へ渡すことで低 CPU を維持する。パネル下部およびカーブ上のバンドハンドルから、各バンドの `freq_hz`、`gain_db`、`q`、`filter_type`、および `enabled` を直接操作でき、変更は即座に `VoxidConfig` と `AudioEngineRuntime` へ反映される。

### 3. `NoiseSuppressor` ゼロアロケーション DSP 処理と GUI パイプライン管理

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `GraphNodeKind::NoiseSuppressor` スタブを置き換え、オーディオスレッド上でヒープ割り当てを行わない事前割り当て済みノイズ抑制ステージを実装する。ノイズ抑制は固定長状態（フレームごとの適応ノイズフロア推定器、アタック／リリース平滑化ゲイン、`strength` `0.0..=1.0`、および `threshold_db` `-90.0..=0.0` dB を含む構造体）を用い、`enabled == false` で無音、`bypass == true` でサニタイズ済みパススルー、通常時は推定ノイズフロア近傍の定常雑音を指定強度で減衰させる。

また、`crates/voxid-gui` にパイプラインステージ管理 UI を追加し、中間処理ステージ（`Equalizer`、`NoiseSuppressor`、`NoiseGate`、`Compressor`、`Limiter`、`GainPan`）の追加・削除・上下並び替え（順序入れ替え）・有効／無効およびバイパス切り替えを直感的に操作できるようにする。並び替えおよびバイパス変更はグラフ構造更新またはライブ更新を通じてオーディオエンジンへ反映される。

## 実装しないこと

- FFT ベースの外部ニューラルネットワーク推論モデル（RNNoise 等の外部重み読み込み）の組み込み（本 ADR ではゼロアロケーションかつ固定計算時間の時間領域／簡易帯域分割ノイズ抑制を対象とし、重み付きモデルは後続 ADR へ委ねる）。
- VST プラグインのパイプライン統合（`v1.0.0-rc.4` の範囲）。
- 3D 波形表示や独立ウィンドウ分離（`v1.0.0-rc.3` の範囲）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) にパラメトリック EQ 用の設定型を追加し、`VoxidConfig`、`InputDevice`、`OutputDevice` に統合する。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EqFilterType {
    LowShelf,
    Peaking,
    HighShelf,
    LowPass,
    HighPass,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqBandConfig {
    pub enabled: bool,
    pub filter_type: EqFilterType,
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParametricEqConfig {
    #[serde(default)]
    pub bypass: bool,
    #[serde(default)]
    pub bands: Vec<EqBandConfig>,
}
```

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) には `MAX_EQ_BANDS = 8` の固定長配列を用いた `ParametricEqProcessor` と、固定長フィールドのみで構成される `NoiseSuppressorState` を定義し、`CompiledNode` および `AudioEngineRuntime` のデバイス／マスター段に組み込む。

## 不変条件

- `I1`: `ParametricEqProcessor` および `NoiseSuppressorState` を含む `AudioEngineRuntime` / `CompiledAudioGraph::process_block` は、任意の有効設定および非有限値（`NaN`・`±Inf`）入力に対してヒープ割り当て・ロックを一切行わず、常に有限値（`is_finite()`）のみを出力する。
- `I2`: `EqBandConfig` のパラメータは `freq_hz` ∈ `[20.0, 20000.0]`、`gain_db` ∈ `[-24.0, 24.0]`、`q` ∈ `[0.1, 18.0]` に、`NoiseSuppressor` のパラメータは `strength` ∈ `[0.0, 1.0]`、`threshold_db` ∈ `[-90.0, 0.0]` にクランプされ、バンド数超過時も `MAX_EQ_BANDS`（8 バンド）以内で決定的に処理される。
- `I3`: GUI の EQ パネルは選択デバイス（Input / Output）と Master EQ を相互に切り替え可能であり、合成周波数特性カーブを `paint_quad` の固定上限列数で描画し、パイプラインステージの並び替え・バイパス操作後に GUI 状態と `VoxidConfig` のステージ順序・バイパス状態が一致する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 0 バンド、8 バンド、9 バンド以上の `EqBandConfig`（範囲外 `freq_hz` / `gain_db` / `q` を含む） | ヒープ割り当て 0 回で最大 8 バンドまでクランプ済み係数で処理され、出力が有限値となる | `I1, I2` |
| `NoiseSuppressor`（`strength = 1.0`, `threshold_db = -30.0`）へ定常低レベルノイズと発話相当信号を入力する | 定常低レベルノイズは減衰し、発話信号および `bypass = true` 時は減衰せず通過する | `I1, I2` |
| 非有限サンプル（`NaN` / `Inf`）を EQ および `NoiseSuppressor` へ入力する | 内部状態がリセット・サニタイズされ、出力はすべて有限値となる | `I1` |
| GUI で入力デバイス選択から Master EQ タブへ切り替え、バンドゲイン変更とパイプライン順序入れ替えを行う | 選択対象が切り替わり、合成カーブ `quad` 群が更新され、`VoxidConfig` の該当 EQ とステージ順が一致する | `I3` |

## 受けいれ条件

- `A1` (`adr0040_a1_parametric_eq_config_and_zero_alloc_processing`): `VoxidConfig`（デバイス別および Master）の `ParametricEqConfig` 永続化・往復シリアライズと、`AudioEngineRuntime` / `CompiledAudioGraph` でのゼロアロケーション・クランプ済み Biquad 処理が検証される。
- `A2` (`adr0040_a2_noise_suppressor_zero_alloc_and_attenuation`): `GraphNodeKind::NoiseSuppressor` がヒープ割り当て 0 回で定常雑音を減衰させ、`bypass`・`enabled`・非有限入力境界を正しく扱うことが検証される。
- `A3` (`adr0040_a3_gui_eq_panel_curve_quads_and_pipeline_reorder`): `crates/voxid-gui` で選択デバイス EQ と Master EQ の切り替え、合成周波数特性カーブの `paint_quad` 描画、バンドパラメータ操作、およびパイプラインステージの並び替え・バイパス制御が検証される。

## テスト設計

- `adr0040_i1_a1_parametric_eq_zero_alloc_and_finite_output`: `ParametricEqProcessor` と `CompiledAudioGraph` に対して 0〜10 バンドおよび `NaN` / `Inf` 入力で `process_block` を実行し、割り当て 0 回と出力有限性を検証する（`I1`, `A1`）。
- `adr0040_i2_a1_eq_band_clamping_and_frequency_response`: 各 `EqFilterType`（`LowShelf`, `Peaking`, `HighShelf`, `LowPass`, `HighPass`）の境界クランプと代表周波数における増幅・減衰応答、および `VoxidConfig` TOML 往復を検証する（`I2`, `A1`）。
- `adr0040_i1_i2_a2_noise_suppressor_attenuation_and_bypass`: `NoiseSuppressor` ノードへ定常ノイズ・高レベル信号・`NaN` を入力し、割り当て 0 回・ノイズ減衰・`bypass` パススルー・無音無効化を検証する（`I1`, `I2`, `A2`）。
- `adr0040_i3_a3_gui_device_master_eq_switch_and_pipeline_reorder`: `voxid-gui` テストでデバイス／Master EQ 切り替え、周波数特性カーブのマグニチュード算出と固定列数 `quad` 境界、およびパイプラインステージ並び替え・バイパス反映を検証する（`I3`, `A3`）。

## トレードオフ

パラメトリック EQ の最大バンド数を `MAX_EQ_BANDS = 8` の固定長配列に制限することで、任意のバンド数を無制限に追加できる柔軟性は捨てる代わりに、オーディオスレッド上での動的メモリ確保を完全に排除し、GUI 側の周波数特性カーブ計算も定数時間で完結させられる。

また、`NoiseSuppressor` を外部ニューラル推論ではなく固定長状態の適応ノイズフロア減衰として実装することで、リアルタイム遅延と CPU 負荷を最小限に抑えられる。将来的に高精度なスペクトル／ニューラルノイズ除去を追加する場合は、別ノード種別または設定モードとして段階的に拡張できる。

## 参考文献

- [ADR 0034: メータリング無音スキップ・FIR 最適化と波形の GPU quad 描画](0034-metering-silence-skip-and-waveform-quad-rendering.md)
- [ADR 0036: 波形の 4 px 列集約と 2 quad 描画への簡素化](0036-waveform-4px-two-quad-simplification.md)
- [ADR 0037: ノードエディタの DSP パラメータ制御とリアルタイム DSP 処理](0037-node-editor-dsp-parameter-controls-and-processing.md)
- [voxid ロードマップ](../roadmap.md)
