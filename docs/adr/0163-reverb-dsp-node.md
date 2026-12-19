# ADR 0163: ゼロアロケーションのステレオリバーブ DSP ノードの追加

Status: accepted-pending {"depends":["docs/adr/0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md","docs/adr/0158-declarative-state-reconciler-architecture.md"]}

## 文脈

現在の voxid のオーディオグラフには、`GainPan`、`Delay`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`VoiceConversion`、`VoiceProfile`、`BinauralPanner`、`Splitter`、および `Mixer` が存在する。
一方で、空間的な残響を付与するステレオリバーブノードは提供されておらず、配信や通話の音声に自然な響きを足すには外部プラグインや別アプリを経由する必要がある。

本 ADR では、外部クレートへ依存せずオーディオスレッド上でゼロアロケーション動作するステレオリバーブ DSP ノード `GraphNodeKind::Reverb` を追加する設計を定める。
具体的には、Freeverb および Schroeder 型の 8 並列ローパスフィードバックコムフィルタと 4 直列オールパスフィルタを固定長バッファで実装し、[ADR 0133](0133-click-free-dsp-node-enable-and-bypass-crossfade.md) および [ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md) のクリックレス遷移と状態リセット規約へ準拠させる。
あわせて、[ADR 0158](0158-declarative-state-reconciler-architecture.md) の `EngineReconciler` および `StateAction::SetGraphNodeParam` を通じて、グラフ再構築なしでのライブ更新とドラッグ単位 Undo を備えた UI をノードエディタへ統合する。

## 調査した事項

`.worktrees/poc`（コミット `d57d80b9689b6e7f444848ff24e2124520c9b905`）のコードを調査し、以下の事実を確認した。
`adr-proposals` 作業ツリー（コミット `9204998dc24c839e2dcad891834f2b568eac551c`）には `crates/voxid/src/engine/reconciler.rs` がまだ存在しないため、コード参照には行番号つきのパス表記を用いる。

- **グラフノード定義とバリデーション**: `crates/voxid/src/graph.rs:53-135` の `GraphNodeKind` は `#[serde(rename_all = "snake_case")]` で TOML へ直列化される。
  `ports()` で `(&["in"], &["out"])` を返すノード種別は、`validate_node_groups`（`crates/voxid/src/graph.rs:828-835`）および `is_group_compatible_node_kind`（`crates/voxid-gui/src/node_editor.rs:418-421`）によりノードグループ内へ配置できる。
  `validate_node_params`（`crates/voxid/src/graph.rs:922-1040`）は全パラメータの有限性を検査した上で、ノード種別ごとの範囲を検証する。
- **コンパイル済みグラフと DSP ノードの統合構造**: `crates/voxid/src/engine/compiled_graph.rs:1049-1071` の `CompiledNode` は、固定長バッファを持つ専用プロセッサを `binaural: Option<Box<BinauralPannerProcessor>>` の形で保持する。
  `GraphNodeParamKey`（`crates/voxid/src/engine/compiled_graph.rs:121-188`）は `MixPct`（`"mix_pct"`）を既に定義しているが、`room_size`、`damping`、`pre_delay_ms`、`low_cut_hz`、`stereo_width` に対応するバリアントは持っていない。
  `CompiledAudioGraph::latency_frames`（`crates/voxid/src/engine/compiled_graph.rs:1463-1489`）は各ノードのアルゴリズム遅延を加算する。
- **非有限値サニタイズと状態リセットの現状**: `crates/voxid/src/engine/compiled_graph.rs:34-37` の `sanitize_sample` は `x.is_finite()` のみを検査し、非正規化数（denormal）をゼロへフラッシュしない。
  `CompiledAudioGraph::set_node_enabled` および `set_node_bypass`（`crates/voxid/src/engine/compiled_graph.rs:1559-1580`）は `enable_gain`、`wet_mix`、および `needs_state_reset` を更新し、整定後のリセットは `reset_compiled_node_state`（`crates/voxid/src/engine/compiled_graph.rs:2255-2271`）が行う。
  `crates/voxid/src/engine/smoothing.rs:17-100` の `SmoothedParam`、`smoothing_samples_for_rate`（48 kHz で 480 サンプル、10 ms）、および `crossfade_wet_dry` は固定サイズの `Copy` 値型として既に利用可能である。
- **既存の `BiquadState` と `BinauralPannerProcessor` の流儀**: `crates/voxid/src/engine/compiled_graph.rs:212-367` の `BiquadState` は `BiquadKind::HighPass` と `reset_state()` を備える。
  `crates/voxid/src/engine/binaural.rs:67-251` の `BinauralPannerProcessor` は `from_params`、`set_param`、`sync_enable_bypass_state`、`reset_dsp_state`、および `process_block` を公開しており、`crates/voxid/src/engine/mod.rs:6` でモジュール公開されている。
- **Reconciler と GUI Bridge のライブ更新経路**: `crates/voxid/src/engine/reconciler.rs:780-801` の `diff_graph` および `crates/voxid-gui/src/bridge.rs:4931-4946` は、`GraphNodeParamKey::parse` に一致するパラメータ変更を `EngineCommand::SetGraphNodeParam` として発行する。
  `crates/voxid/src/engine/reconciler.rs:358-377` の `requires_graph_or_topology_rebuild` は、既存キーの値変更のみであれば `ReconcilePlan::LiveCommands` を返し、`SwapCompiledGraph` を発生させない。
- **ノードエディタ UI とドラッグ単位 Undo**: `crates/voxid-gui/src/node_editor.rs:2871-2900` の `add_bar` は `pill_button_with_icon` で中間ノード追加ボタンを描画し、ID および `debug_selector` に `add-node-{kind_slug}` を割り当てる。
  `INSERTABLE_EDGE_NODE_KINDS`（`crates/voxid-gui/src/node_editor.rs:641-651`）はエッジ右クリックメニューから挿入可能な 1 入力 1 出力ノードを列挙している。
  インラインインスペクタ（`node-inline-inspector`、`crates/voxid-gui/src/node_editor.rs:4070-4083`）は `render_graph_inspector`（`crates/voxid-gui/src/node_editor.rs:4226-4477`）を呼び出し、スライダ行は `render_dsp_param_row`（`crates/voxid-gui/src/node_editor.rs:5189-5350`）経由でドラッグ中に `set_graph_node_param_live`（`crates/voxid-gui/src/app.rs:4455-4466`）を呼び、離した時点で `finish_dsp_param_drag`（`crates/voxid-gui/src/app.rs:4469-4476`）が `StateAction::SetGraphNodeParam` の単一 Undo エントリを確定する。
  右サイドインスペクタでグラフノードを描画する独立の実装は確認できなかった。

## 実装すること

### 1. `GraphNodeKind::Reverb` と TOML 検証の追加

`crates/voxid/src/graph.rs` の `GraphNodeKind` に `Reverb` バリアントを追加し、TOML 上で `kind = "reverb"` として直列化および復元できるようにする。
`display_name()` は `"Reverb"`、`ports()` は `(&["in"], &["out"])` を返し、`intermediate_kinds()` にも `Self::Reverb` を加える。
入出力アリティが 1 入力 1 出力であるため、単独配置とノードグループ内配置の両方を既存の検証規則のまま許可する。

`validate_node_params` には `GraphNodeKind::Reverb` 分岐を追加し、以下のパラメータすべてについて数値型かつ有効範囲内であることを検証する。
範囲外の値や非数値の値は `GraphValidationError::InvalidParameter` として拒否し、既存の `validate_binaural_range` は共通の `validate_numeric_range` へ一般化して再利用する。

| TOML キー | `GraphNodeParamKey` | 範囲 | 既定値 | UI 刻み | 単位 |
| --- | --- | --- | --- | --- | --- |
| `room_size` | `RoomSize`（新規） | `0.0..=1.0` | `0.5` | `0.01` | 比率 |
| `damping` | `Damping`（新規） | `0.0..=1.0` | `0.5` | `0.01` | 比率 |
| `pre_delay_ms` | `PreDelayMs`（新規） | `0.0..=200.0` | `10.0` | `1.0` | ms |
| `low_cut_hz` | `LowCutHz`（新規） | `20.0..=500.0` | `80.0` | `5.0` | Hz |
| `stereo_width` | `StereoWidth`（新規） | `0.0..=1.0` | `1.0` | `0.01` | 比率 |
| `mix_pct` | `MixPct`（既存） | `0.0..=100.0` | `25.0` | `1.0` | % |

`VoiceConversion` が既に `StereoWidthPct`（`0.0..=200.0`）を持つため、`Reverb` では単位の混同を避ける目的で `StereoWidth`（`0.0..=1.0`）を別バリアントとして定義する。
`GraphNodeParamKey::parse` に上記 5 つの新規キーを追加する。

### 2. 固定長バッファによるステレオリバーブ DSP（`crates/voxid/src/engine/reverb.rs`）

新規モジュール `crates/voxid/src/engine/reverb.rs` を追加し、`crates/voxid/src/engine/mod.rs` から `pub mod reverb;` および `pub use reverb::ReverbProcessor;` として公開する。
`ReverbProcessor` は 48 kHz 基準の固定長配列のみを内包し、`CompiledAudioGraph::compile` 時に `Option<Box<ReverbProcessor>>` として制御スレッドで一度だけ確保する。
この構成により、`CompiledNode` 本体のスタックおよび配列サイズ肥大を防ぎつつ、オーディオスレッドでのヒープ確保と解放を完全にゼロに保つ。

ディレイラインの構成には、Freeverb および Schroeder 型の 8 並列ローパスフィードバックコムフィルタと 4 直列オールパスフィルタを左右チャンネル各 1 系統ずつ用いる。
44.1 kHz の標準チューニング値を 48 kHz へ換算した基準長は次のとおりとする。

- コムフィルタ基準長（L）: `[1215, 1293, 1390, 1476, 1548, 1623, 1695, 1760]` サンプル。
- オールパスフィルタ基準長（L）: `[605, 480, 371, 245]` サンプル。
- ステレオスプレッドオフセット: 右チャンネルの各コムおよびオールパス長へ `25` サンプル（`STEREO_SPREAD_SAMPLES = 25`）を加算する。
- 固定バッファ上限: `MAX_COMB_SAMPLES = 1785`（`1760 + 25`）、`MAX_ALLPASS_SAMPLES = 630`（`605 + 25`）、プリディレイリング `MAX_REVERB_PRE_DELAY_SAMPLES = 9601`（48 kHz で最大 200 ms のリング格納に必要な長さ）。

1 インスタンスあたりの固定ディレイ領域は、`16 * 1785 * 4 = 114,240` バイト（コム）、`8 * 630 * 4 = 20,160` バイト（オールパス）、および `9601 * 8 = 76,808` バイト（ステレオプリディレイ）の合計 `211,208` バイト（約 206.3 KiB）である。
`sample_rate_hz` が 48 kHz と異なる場合は、各ディレイ長とプリディレイサンプル数を `sample_rate_hz / 48_000.0` で比例換算した上で、`1..=MAX_COMB_SAMPLES`、`1..=MAX_ALLPASS_SAMPLES`、および `0..=(MAX_REVERB_PRE_DELAY_SAMPLES - 1)` にクランプする。
そのため、48 kHz を超えるサンプルレートでも配列境界外アクセスやヒープ再確保を起こさず、安全な範囲内で動作する。

### 3. 信号処理アルゴリズムと安定性保証

`process_block` は各フレームを `sanitize_sample` で有限化した上で、以下の手順でステレオ出力を生成する。

1. **プリディレイ**: 入力フレーム `dry` を `pre_delay_ring` へ書き込み、`pre_delay_samples` サンプル前のフレームを読み出す（`pre_delay_samples == 0` のときは `dry` をそのまま用いる）。
2. **ローカットフィルタ**: 既存の `BiquadState`（`BiquadKind::HighPass`、`Q = std::f32::consts::FRAC_1_SQRT_2`、`gain_db = 0.0`）をプリディレイ後信号へ適用し、超低域および DC 成分がフィードバックループへ蓄積するのを防ぐ。
3. **モノサムとヘッドルーム調整**: ローカット後の左右平均に固定入力ゲイン `FIXED_INPUT_GAIN = 0.015` を掛けた値 `tank_in = (hp[0] + hp[1]) * 0.5 * FIXED_INPUT_GAIN` を左右のコムフィルタバンクへ入力する。
4. **8 並列ローパスフィードバックコムフィルタ**: パラメータ `room_size` からフィードバック係数 `fb = 0.70 + room_size * 0.28`（`0.70..=0.98`、常に 1 未満）を求め、パラメータ `damping` から 1 次ローパス係数 `damp1 = damping * 0.40` および `damp2 = 1.0 - damp1` を求める。
   各コムはバッファ出力 `out` に対し `filter_store = sanitize_reverb_sample(out * damp2 + filter_store * damp1)` を更新し、バッファへ `sanitize_reverb_sample(tank_in + filter_store * fb)` を書き込む。
5. **4 直列オールパスフィルタ**: コム出力の総和を、フィードバック係数 `ALLPASS_FEEDBACK = 0.5` の 4 段オールパスへ通す。
   各段はバッファ出力 `buf_out` と入力 `x` から `y = buf_out - x` を出力し、`sanitize_reverb_sample(x + buf_out * 0.5)` を書き込む。
6. **ステレオ幅ミックス**: `wet1 = 0.5 * (1.0 + width)` および `wet2 = 0.5 * (1.0 - width)` を用い、`wet = [out_l * wet1 + out_r * wet2, out_r * wet1 + out_l * wet2]` を算出する。
   `width == 0.0` では左右が同一のモノラル残響となり、`width == 1.0` では `STEREO_SPREAD_SAMPLES` に由来する最大のステレオ非相関が得られる。
7. **ドライ/ウェット混合とクリックレス遷移**: `mix_smoother` が返す `m`（`0.0..=1.0`）により、`mixed = [dry[0] * (1.0 - m) + wet[0] * m, dry[1] * (1.0 - m) + wet[1] * m]` を算出する。
   続いて `enable_gain` と `wet_mix` を用いて `crossfade_wet_dry(dry, mixed, w, g)` を適用し、最終出力を `sanitize_sample` で有限化して書き込む。

`sanitize_reverb_sample(x)` は `!x.is_finite() || x.abs() < DENORMAL_THRESHOLD`（`DENORMAL_THRESHOLD = 1.0e-20_f32`）のときに `0.0` を返す補助関数とする。
これにより、既存の `sanitize_sample` が扱わない非正規化数の残留および CPU 性能劣化を防ぐ。

`mix_pct`（`mix_smoother`: `0.0..=1.0`）、`room_size` 変換後の `fb`（`feedback_smoother`: `0.70..=0.98`）、`damping` 変換後の `damp1`（`damping_smoother`: `0.0..=0.40`）、および `stereo_width`（`width_smoother`: `0.0..=1.0`）は `SmoothedParam` 経由で `ramp_samples = smoothing_samples_for_rate(sample_rate_hz)` にかけて滑らかに補間し、ライブ操作時のジッパーノイズを抑える。
`mix_pct == 0.0` かつ `mix_smoother` が整定している場合は、`mixed` を厳密に `dry` と一致させる。

### 4. `CompiledAudioGraph` への統合と状態リセット

`CompiledNode` に `reverb: Option<Box<ReverbProcessor>>` を追加し、`CompiledAudioGraph::compile` で `GraphNodeKind::Reverb` ノードに対して初期化する。
グループ所属時は `BinauralPannerProcessor` と同じく `sync_enable_bypass_state(true, eff_bypass)` を呼び、実効有効状態 `eff_enabled = true` および実効バイパス `eff_bypass = !node.enabled || node.bypass` を同期させる。

`process_compiled_node` の `GraphNodeKind::Reverb` 分岐は、`BinauralPanner` 分岐と同様に `effective_enable_bypass(node)` を算出し、`reverb.process_block(&scratch[..n], &mut node.output_buffer[..n], eff_enabled, eff_bypass)` を呼び出す。
`enable_gain` が `0.0` に整定した無効化時、または `wet_mix` が `0.0` に整定したバイパス時には、`ReverbProcessor::reset_dsp_state` を呼び出して全コムバッファ、全オールパスバッファ、全 `filter_store`、プリディレイリング、書き込み位置、および `low_cut_hpf` 状態をゼロクリアする。
さらに、`reset_compiled_node_state` にも `if let Some(ref mut rev) = node.reverb { rev.reset_dsp_state(); }` を追加し、`CompiledStep::Group` 整定後のリセット経路でも残響の残留を防ぐ（[ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md) 準拠）。

`CompiledAudioGraph::latency_frames` において、`GraphNodeKind::Reverb` の固有アルゴリズム遅延は `0` フレームとする。
`pre_delay_ms` はウェット経路のみに掛かる音響効果であり、ドライ信号は遅延なしで通過するため、PDC 補正の対象にしない。

`CompiledAudioGraph::set_node_param` には `(GraphNodeKind::Reverb, _)` 分岐を追加し、`reverb.set_param(key, value)` へ委譲する。
`EngineReconciler::diff`（`crates/voxid/src/engine/reconciler.rs` の `diff_graph`）および `GuiEngineBridge`（`crates/voxid-gui/src/bridge.rs`）の対象ノード種別リストに `GraphNodeKind::Reverb` を加え、6 パラメータすべての変更を `EngineCommand::SetGraphNodeParam` としてライブ適用する。

### 5. ノードエディタ UI の統合

`crates/voxid-gui/src/node_editor.rs` において、次の 5 箇所へ `GraphNodeKind::Reverb` を追加する。

- ツールバー `add_bar` 配列へ `GraphNodeKind::Reverb` を追加し、`+ Reverb` ボタン（ID および `debug_selector`: `add-node-reverb`）を表示する。
- `INSERTABLE_EDGE_NODE_KINDS` 配列を長さ 10 に拡張し、`GraphNodeKind::Reverb` を追加する。
- `kind_slug` に `GraphNodeKind::Reverb => "reverb"` を、`default_intermediate_node_params` に表の全既定値を追加する。
- `dsp_node_param_summary` に `GraphNodeKind::Reverb` 分岐を追加し、`format!("R{:.0}% M{:.0}%", room_size * 100.0, mix_pct)` の形式でカード要約バッジを表示する。
- `dsp_node_param_range_opt`、`dsp_param_slider_step`、および `render_graph_inspector` に 6 パラメータのスライダ定義を追加し、インラインインスペクタ（`node-inline-inspector`）から `render_dsp_param_row` 経由で編集できるようにする。

各スライダは既存の `render_dsp_param_row` を再利用するため、ドラッグ中は `set_graph_node_param_live` が [ADR 0158](0158-declarative-state-reconciler-architecture.md) の `StateAction::SetGraphNodeParam` をライブコミットし、マウス離下時の `finish_dsp_param_drag` が 1 回の Undo エントリを積む。

## 実装しないこと

- 96 kHz および 192 kHz 向けの倍長ディレイバッファ確保（48 kHz 基準バッファへクランプして安全動作させる）。
- コンボリューションリバーブ（IR ファイル読み込み）や変調付きオールパス（コーラス系 FDN リバーブ）。
- 既存の `room_size` とは別の `decay_s` パラメータの同時提供（フィードバック係数の二重管理を避けるため `room_size` に統一する）。
- `node-inline-inspector` とは別の独立した右サイドグラフインスペクタの新設（既存の `render_graph_inspector` 経由の表示のみを対象とする）。
- ノード固有のプリセット管理 UI。

## 型とデータ構造

`crates/voxid/src/graph.rs` の変更は次のとおりとする。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphNodeKind {
    // 既存のバリアントは省略
    BinauralPanner,
    Reverb,
}
```

`crates/voxid/src/engine/compiled_graph.rs` の `GraphNodeParamKey` および `CompiledNode` の変更は次のとおりとする。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GraphNodeParamKey {
    // 既存のバリアントは省略（MixPct は既存を流用）
    RoomSize,
    Damping,
    PreDelayMs,
    LowCutHz,
    StereoWidth,
}

struct CompiledNode {
    // 既存のフィールドは省略
    binaural: Option<Box<BinauralPannerProcessor>>,
    reverb: Option<Box<ReverbProcessor>>,
}
```

`crates/voxid/src/engine/reverb.rs` の主要な型と公開シグネチャは次のとおりとする。

```rust
pub const NUM_REVERB_COMBS: usize = 8;
pub const NUM_REVERB_ALLPASSES: usize = 4;
pub const STEREO_SPREAD_SAMPLES: usize = 25;
pub const MAX_COMB_SAMPLES: usize = 1785;
pub const MAX_ALLPASS_SAMPLES: usize = 630;
pub const MAX_REVERB_PRE_DELAY_SAMPLES: usize = 9601;
pub const DENORMAL_THRESHOLD: f32 = 1.0e-20;

#[derive(Debug, Clone, PartialEq)]
struct CombFilter {
    buffer: [f32; MAX_COMB_SAMPLES],
    len: usize,
    pos: usize,
    filter_store: f32,
}

#[derive(Debug, Clone, PartialEq)]
struct AllpassFilter {
    buffer: [f32; MAX_ALLPASS_SAMPLES],
    len: usize,
    pos: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReverbProcessor {
    sample_rate_hz: u32,
    room_size: f32,
    damping: f32,
    pre_delay_ms: f32,
    pre_delay_samples: usize,
    low_cut_hz: f32,
    stereo_width: f32,
    mix_pct: f32,
    feedback_smoother: SmoothedParam,
    damping_smoother: SmoothedParam,
    width_smoother: SmoothedParam,
    mix_smoother: SmoothedParam,
    enable_gain: SmoothedParam,
    wet_mix: SmoothedParam,
    ramp_samples: usize,
    needs_state_reset: bool,
    low_cut_hpf: BiquadState,
    pre_delay_ring: [[f32; 2]; MAX_REVERB_PRE_DELAY_SAMPLES],
    pre_delay_write_pos: usize,
    combs_l: [CombFilter; NUM_REVERB_COMBS],
    combs_r: [CombFilter; NUM_REVERB_COMBS],
    allpasses_l: [AllpassFilter; NUM_REVERB_ALLPASSES],
    allpasses_r: [AllpassFilter; NUM_REVERB_ALLPASSES],
}

impl ReverbProcessor {
    #[must_use]
    pub fn from_params(params: &BTreeMap<String, toml::Value>, sample_rate_hz: u32) -> Self;
    pub fn set_param(&mut self, key: GraphNodeParamKey, value: f32);
    pub fn sync_enable_bypass_state(&mut self, enabled: bool, bypass: bool);
    pub fn reset_dsp_state(&mut self);
    pub fn process_block(
        &mut self,
        input: &[StereoFrame],
        output: &mut [StereoFrame],
        enabled: bool,
        bypass: bool,
    );
}
```

## 不変条件

- I1: 任意の有限値、非有限値（`NaN` および `±Inf`）、または非正規化数の入力とパラメータを与えても、`ReverbProcessor::process_block` と `process_compiled_node` の全出力サンプルは有限であり、内部フィードバック状態およびディレイバッファに非有限値と絶対値 `1.0e-20` 未満の非ゼロ値が残らない。
- I2: 有効かつ非バイパスで `mix_pct > 0.0` かつ `room_size` が `[0.0, 1.0]` の任意値（最大 `1.0` の `feedback = 0.98` を含む）にあるとき、単位インパルス `[1.0, 1.0]` と後続 96,000 フレームの無音に対する出力は初期区間で非ゼロになり、かつ末尾 10% 区間の RMS が前半ピーク区間（512 フレームウィンドウの最大 RMS）より小さくなって発散しない。
- I3: `mix_pct == 0.0` かつスムージング整定済みのとき、出力は `[sanitize_sample(in[0]), sanitize_sample(in[1])]` とビット一致し、`mix_pct == 100.0` かつモノラル入力のとき、`stereo_width == 0.0` では左右出力が完全一致、`stereo_width == 1.0` では左右差分エネルギーが正となる。
- I4: `enabled` および `bypass` の切替時に出力は `SmoothedParam` の 5〜10 ms ランプで連続遷移し、無効化またはバイパスへの整定完了後（単独配置およびグループ所属の両方）は全ディレイバッファ、`filter_store`、書き込み位置、および `low_cut_hpf` 状態がゼロへ戻り、再有効化後の無音入力へ過去の残響が漏れない。
- I5: `CompiledAudioGraph::compile` 完了後、`ReverbProcessor::process_block`、`ReverbProcessor::set_param`、`ReverbProcessor::reset_dsp_state`、`CompiledAudioGraph::process_block_pre_routed`、および `CompiledAudioGraph::set_node_param` はヒープ確保および解放を 0 回とする。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空ブロック（`n = 0`） | パニックせず状態破壊なし、確保 0 回 | I1, I5 |
| `input = [[NaN, Inf], [-Inf, 1e-30]]` | 出力はすべて有限、内部の非正規化状態は `0.0` | I1 |
| `room_size = 1.0`, `damping = 0.0`, 単位インパルス後に 96,000 フレーム無音 | `feedback = 0.98` で初期残響あり、末尾 RMS がピーク RMS を下回り発散しない | I2 |
| `room_size = 0.0`, `pre_delay_ms = 0.0`, `mix_pct = 25.0` | 最小減衰（`feedback = 0.70`）で即時応答し発散しない | I2 |
| `pre_delay_ms = 200.0`, `mix_pct = 100.0`, 単位インパルス（48 kHz） | 先頭 `9600` サンプル（インデックス `0..9600`）は完全に無音であり、最初の非ゼロ出力は最短コム長を加えた位置（0 始まりで `10815` 番目）で開始する | I2, I3 |
| `mix_pct = 0.0`（整定済み）、任意の有限ステレオ波形 | 入力とビット一致で通過 | I3 |
| `mix_pct = 100.0`, `stereo_width = 0.0` と `1.0`、モノラルインパルス | `0.0` で `L == R`、`1.0` で `sum((L - R)^2) > 0` | I3 |
| `enabled: true -> false`（または `bypass: false -> true`）整定後に再有効化 | 遷移中にステップ不連続がなく、再有効化後の無音出力が完全ゼロ | I4 |
| `sample_rate_hz = 96_000`, `pre_delay_ms = 200.0` | バッファ長上限でクランプされ、境界外アクセスと確保が起きない | I1, I5 |
| `set_param(RoomSize, 2.0)` / `set_param(LowCutHz, NaN)` | `2.0` は `1.0` へクランプ、`NaN` は無視される | I1 |

## 受けいれ条件

- A1: `GraphNodeKind::Reverb` が `kind = "reverb"` で TOML 往復直列化でき、単独ノードとノードグループ内（1 入力 1 出力）の両方で検証を通り、範囲外または非有限パラメータを `GraphValidationError::InvalidParameter` で拒否する。
- A2: `EngineReconciler::diff` が `Reverb` ノードの 6 パラメータいずれかの変更を `ReconcilePlan::LiveCommands`（`EngineCommand::SetGraphNodeParam`）として分類し、`SwapCompiledGraph` を要求しない。
- A3: `cargo test -p voxid --test adr0163_reverb_dsp_node` で `I1`〜`I5` および `A1`、`A2` を検証する全テストが通過する。
- A4: `cargo test -p voxid-gui --test adr0163_gui_reverb_node` で `+ Reverb` ツールバーボタン（`add-node-reverb`）、`INSERTABLE_EDGE_NODE_KINDS`、カード要約バッジ、インラインインスペクタの 6 スライダの範囲クランプ、およびドラッグ完了時の単一 Undo エントリ（`StateAction::SetGraphNodeParam`）が検証される。

## テスト設計

自動テストは `crates/voxid/tests/adr0163_reverb_dsp_node.rs` と `crates/voxid-gui/tests/adr0163_gui_reverb_node.rs` に配置する。
各テスト関数名には不変条件および受けいれ条件の番号を付ける。

- `adr0163_i1_nan_inf_and_denormal_inputs_produce_finite_clean_state`: `NaN`、`±Inf`、`1e-30`、および範囲外パラメータを注入し、全出力が有限かつ内部バッファに非正規化数が残らないことを検証する。
- `adr0163_i2_impulse_response_decays_stably_including_max_room_size`: `room_size = 0.0`、`0.5`、`1.0` の単位インパルス応答を測定し、初期非ゼロと後端減衰を検証する。
- `adr0163_i3_mix_zero_is_exact_passthrough`: `mix_pct = 0.0` 整定済みで複数ブロックを入力し、ビット一致通過を検証する。
- `adr0163_i3_stereo_width_controls_lr_decorrelation`: 同一モノラルインパルスに対し、`stereo_width = 0.0` の `L == R` 一致と `stereo_width = 1.0` の差分エネルギー正値を検証する。
- `adr0163_i4_enable_and_bypass_crossfade_and_reset_clears_reverb_tail`: 残響生成中に無効化およびバイパスへ切り替え、ランプの連続性と再有効化後の無音ゼロ残留を検証する。
- `adr0163_i4_group_bypass_reset_clears_reverb_state`: ノードグループ内の `Reverb` でグループバイパス整定後に再有効化し、`reset_compiled_node_state` により過去の残響が漏れないことを検証する。
- `adr0163_i5_reverb_process_and_param_update_do_not_allocate`: カウンティングアロケータを用いて、コンパイル後の `process_block_pre_routed`、`set_node_param`、および `reset_dsp_state` の確保回数が 0 であることを検証する。
- `adr0163_a1_toml_roundtrip_group_arity_and_param_validation`: `kind = "reverb"` の TOML 往復、グループ内配置、および 6 パラメータ境界外と非有限値の拒否を検証する。
- `adr0163_a2_reconciler_emits_live_set_graph_node_param_without_swap`: 6 パラメータそれぞれの変更に対して `EngineReconciler::diff` が `ReconcilePlan::LiveCommands` を返すことを検証する。
- `adr0163_a4_gui_reverb_toolbar_summary_slider_clamp_and_drag_undo`: `Reverb` の `INSERTABLE_EDGE_NODE_KINDS` 収録、`dsp_node_param_summary` の出力、全 6 パラメータの `clamp_dsp_node_param`、およびドラッグ開始から終了までの単一 Undo エントリ生成を検証する。

## トレードオフ

- **固定長配列によるメモリ消費とゼロアロケーション**: `ReverbProcessor` を `Box` 経由で約 206.3 KiB 固定確保することで、オーディオコールバックでの動的確保とキャッシュ断片化を排除できる。
  一方で、ノード数を大量に配置した場合や 96 kHz 以上で 200 ms のプリディレイが要る場合は制約が残るため、高サンプルレート対応が必要になった時点で別 ADR としてバッファ長拡張を検討する。
- **Freeverb 構成の採用**: 8 並列コムと 4 直列オールパスは計算量が小さく、パラメータの直感性と安定性（`fb <= 0.98`）が高い。
  FDN やコンボリューション方式と比べると高密度な超大ホール残響ではメタリックな色付けが出うるが、配信や通話向けのリアルタイム声加工用途では低負荷と無依存性を優先した。
- **入力側 `BiquadState` ローカット**: フィードバック内ではなくプリディレイ後の入力へハイパスを置くことで、フィルタの計算回数をステレオ 1 回に抑えつつ DC と低域の蓄積を防げる。
  残響音だけの低域を極端に変化させたい場合は、フィードバック内フィルタを別 ADR で追加できる。
- **`StereoWidth` と既存 `StereoWidthPct` の分離**: 既存の `VoiceConversion` 用 `stereo_width_pct`（`0.0..=200.0`）を流用せず、`Reverb` 専用の `stereo_width`（`0.0..=1.0`）を設けることで、`GraphNodeParamKey` バリアントが 1 つ増える代わりに UI 表示と TOML 設定の意味を一意に保てる。

## 参考文献

- Jezar at Dreampoint, "Freeverb" (public-domain C++ implementation, comb/allpass delay lengths and room/damp scaling constants).
- Manfred R. Schroeder, "Natural Sounding Artificial Reverberation", Journal of the Audio Engineering Society, Vol. 10, No. 3, pp. 219-223, 1962.
- [ADR 0133](0133-click-free-dsp-node-enable-and-bypass-crossfade.md)（DSP ノードのクリックレスクロスフェード）
- [ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)（`CompiledNode` ランプと状態リセットの統一）
- [ADR 0158](0158-declarative-state-reconciler-architecture.md)（宣言的状態管理と Reconciler アーキテクチャ）
