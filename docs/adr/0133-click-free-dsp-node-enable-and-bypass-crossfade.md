# ADR 0133: DSP ノード、ダッキング、およびハウリング保護のクリックレスクロスフェードとライブ更新

Status: superseded [{"part":"Input・Output・Splitter・Mixer ノードのランプとバイパス適用除外","by":["docs/adr/0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md"],"kind":"replace"},{"part":"グループ操作の軽量コマンド化・ApplySnapshot/ClearDuckingRules 同期","by":["docs/adr/0155-fix-graph-node-index-offset-and-group-live-ops.md"],"kind":"supplement"}]

## 文脈

ノードエディタやサイドバーで `Voice Conversion` などの DSP ノードの有効状態（`ON` / `OFF`）やバイパス状態（`BYP`）、Sidechain Ducking の有効状態やパラメータ、ならびに `HowlingGuard` の保護モードを再生中に切り替えると、鋭いクリックノイズ、STFT のリングアウト過渡応答、および `0.7 dBTP` 付近の `CLIP` スパイクが発生する。
この現象は、DSP ノード、Sidechain Ducking、および `HowlingGuard` のいずれもが、切り替え時に共通のフェードランプを挟まずにゲインや出力を即座に切り替えたり、パラメータ変更時に CoreAudio ストリームを再起動したりするために起こる。
さらに、無効化やバイパス時に内部のリングバッファやフィルタ状態が消去されないため、再有効化した瞬間に過去の STFT フレームやディレイ残響が飛び出す。

本 ADR では、`crates/voxid/src/engine/smoothing.rs` の `SmoothedParam` と共通クロスフェードヘルパ `crossfade_wet_dry` を中核に据え、DSP ノード（`VoiceConversion`、`VoiceProfile`、`BinauralPanner`、`CompiledNode`）、Sidechain Ducking、および `HowlingGuard` のすべてのゲイン、有効、バイパス、およびモード遷移を 5〜10 ms の滑らかなランプへ統一する設計を定める。
あわせて、`update_ducking_rule` がグラフ構造不変の変更時にストリーム再構築（`apply_structural_config`）を呼ばず、`EngineCommand` 経由でライブ更新する経路を確立する。
既存の `config.toml` スキーマや UI レイアウトは変更しない。

## 調査した事項

`.worktrees/adr-proposals` の現行コードを調査し、以下の事実を確認した。

- **`VoiceConversionProcessor::process_block` の即時切り替え**: [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L524-L541) は、`!enabled` のときに `output[..n].fill([0.0, 0.0])` で即座に出力をゼロへ落とし、`bypass` のときに `input[i]` をそのままコピーして早期リターンする。そのため、非ゼロ振幅の連続信号が流れている状態で切り替えるとステップ不連続が発生する。
- **`VoiceConversionProcessor` の状態未消去**: [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L119-L127) は `in_ring`、`side_ring`、`dry_ring_l`、`dry_ring_r`、および `ola_ring` を保持するが、無効化やバイパス遷移時にこれらをゼロクリアする処理が存在しない。結果として、再有効化時に古い `ola_ring` や `side_ring` の残存フレームが出力へ混入する。
- **`process_compiled_node` の即時切り替え**: [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1769-L2034) は、`GainPan`、`Delay`、`Compressor`、`Limiter`、`NoiseGate`、`Equalizer`、`NoiseSuppressor` の各分岐で `!node.enabled` なら即座に `[0.0, 0.0]` を出力し、`node.bypass` なら即座に `scratch[i]` をコピーする。`set_node_enabled`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1397-L1401)）と `set_node_bypass`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1404-L1408)）もブール値を書き換えるのみで、スムージングを起動しない。
- **`BinauralPannerProcessor::process_block` の即時切り替え**: [crates/voxid/src/engine/binaural.rs](../../crates/voxid/src/engine/binaural.rs#L214-L231) も同様に、`!enabled` で即座に `[0.0, 0.0]` を出力し、`bypass` で即座に `input[i]` を返す。
- **Sidechain Ducking の即時ゲイン跳躍**: [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L795-L811) の `CompiledDuckingRule::set_enabled` と `process_sample` は、`!enabled` になると即座に `current_gain = 1.0`、`envelope = 0.0`、`hold_remaining = 0` へ戻す。さらに、`compute_ducking_gains`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L910-L944)）は `if !rule.enabled { continue; }` で無効化されたルールを即座にスキップするため、ダッキング中に無効化すると減衰ゲインから `1.0` へ 1 サンプルで跳躍する。
- **`update_ducking_rule` によるストリーム再構築**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2600-L2608) の `update_ducking_rule` は、`set_ducking_rule_enabled`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2621-L2636)）と異なり `self.apply_structural_config(next)`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4559-L4571)）を毎回呼び出し、CoreAudio ストリームの再起動を引き起こす。また、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1493-L1501) の `EngineCommand::SetDuckingRule` は `self.ducking_rules` のみを書き換え、`self.compiled_graph` 側の `ducking_rules` を更新しない。
- **`HowlingGuard` のモード切り替えと解除**: [crates/voxid/src/engine/howling_guard.rs](../../crates/voxid/src/engine/howling_guard.rs#L116-L217) の `HowlingGuard` は、独自の `current_gain: f32` と `release_coeff: f32` を持ち、`AutoDisable` 発火時は `current_gain = 0.0` へ即時無音化する。`set_mode` や `reset` で解除する際も、`SmoothedParam` を介さず独自のリリース計算のみに依存している。
- **既存の線形スムーザ**: [crates/voxid/src/engine/smoothing.rs](../../crates/voxid/src/engine/smoothing.rs#L3-L75) には、ヒープ確保を行わない `Copy` 型の `SmoothedParam` と、サンプルレートから 10 ms 相当のランプ長（48 kHz で 480 サンプル）を算出する `smoothing_samples_for_rate` が既に存在する。

## 実装すること

### 1. 共通スムージングおよびクロスフェードヘルパ

[crates/voxid/src/engine/smoothing.rs](../../crates/voxid/src/engine/smoothing.rs) に、ステレオ信号のドライとウェットをクロスフェードして有効ゲインを乗じる共通ヘルパ `crossfade_wet_dry(dry: [f32; 2], wet: [f32; 2], wet_mix: f32, enable_gain: f32) -> [f32; 2]` を追加する。
このヘルパは、各サンプルで `mixed = dry * (1.0 - w) + wet * w` を算出し、さらに `mixed * g` を返す（ここで `w = wet_mix.clamp(0.0, 1.0)`、`g = enable_gain.clamp(0.0, 1.0)`）。

DSP ノード、Sidechain Ducking、および `HowlingGuard` のすべての状態遷移は、個別の線形補間や即時代入を実装せず、共通の `SmoothedParam` と `smoothing_samples_for_rate`（48 kHz で 240〜480 サンプル、5〜10 ms）および `crossfade_wet_dry` を共有する。

### 2. DSP ノード（`VoiceConversion`、`VoiceProfile`、`BinauralPanner`、`CompiledNode`）への適用

`VoiceConversionProcessor`（`VoiceConversion` および `VoiceProfile` の両方で使用）と `BinauralPannerProcessor` は、`process_block` の引数 `enabled` と `bypass` の変化を内部で検知し、`enable_gain: SmoothedParam` と `wet_mix: SmoothedParam` の目標値を `ramp_samples`（5〜10 ms 相当）で更新する。
`enable_gain` または `wet_mix` がフェード中（`!is_settled()`）の間は、出力を無音化またはドライ直結に切り替えず、`crossfade_wet_dry` を通じて滑らかに減衰またはドライへ移行させる。

`!enabled` かつ `enable_gain.is_settled()` かつ `enable_gain.current <= 0.0` に到達したとき、および `bypass` かつ `wet_mix.is_settled()` かつ `wet_mix.current <= 0.0` に到達したときは、内部状態をリセットする。
`VoiceConversionProcessor` のリセット対象は `ola_ring`、`dry_ring_l`、`dry_ring_r`、`side_ring`、`in_ring`、`ring_pos`、`hop_counter`、ならびに位相および YIN 状態（`prev_in_phase`、`sum_out_phase`、`yin_ring`、`yin_lpf_state`、`voicing_gate`、`prev_frame_energy`）とする。
`BinauralPannerProcessor` のリセット対象は `delay_ring_l`、`delay_ring_r`、`hrir_history`、`air_lpf_z1`、および各 `BiquadState` とする。

`CompiledNode` には `enable_gain: SmoothedParam`、`wet_mix: SmoothedParam`、および `ramp_samples: usize` を追加し、`CompiledAudioGraph` 構築時に `enabled` と `bypass` の初期値に合わせて整定済みで初期化する。
`set_node_enabled` および `set_node_bypass` は、それぞれの目標値を `ramp_samples` で更新する。
`process_compiled_node` 内の対象ノード（`GainPan`、`Delay`、`Equalizer`、`Compressor`、`Limiter`、`NoiseGate`、`NoiseSuppressor`）は、`!node.enabled && node.enable_gain.is_settled()` のときのみ即座に無音を出力し、それ以外は `crossfade_wet_dry` で出力する。
無効化またはバイパスへフェード完了したときは、それぞれの内部状態（`delay_ring`、`eq_bands`、エンベロープ、`noise_suppressor`）をリセットする。

### 3. Sidechain Ducking のライブ更新とスムージング

`CompiledDuckingRule` に `enable_gain: SmoothedParam`、`gain_smoother: SmoothedParam`、および `ramp_samples: usize` を追加し、`set_enabled` とダッキングゲインの復帰に `SmoothedParam` を用いる。
`set_enabled(false)` が呼ばれたときは、`current_gain` や `envelope` を即座に `1.0` へ戻さず、`enable_gain.set_target(0.0, self.ramp_samples)` を設定する。
`compute_ducking_gains` は、`!rule.enabled && rule.enable_gain.is_settled()` となるまで対象ルールのサンプル処理を継続し、有効時のダッキングゲイン `duck_gain` と無減衰ゲイン `1.0` を `enable_gain.next_sample()` で補間して出力する。
`enable_gain` が `0.0` に整定した時点で初めて `envelope` と `hold_remaining` をゼロクリアし、`current_gain` を `1.0` へ戻す。

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2600-L2608) の `update_ducking_rule` は、ルール一覧の件数や ID 順が変わらないパラメータ更新（しきい値、減衰量、アタック、リリース、ホールド、比率、トリガ、ターゲット、有効状態の編集）において、`apply_structural_config` を呼ばずに設定を検証して保存し、`EngineCommand::SetDuckingRule { index, rule }` を送信してライブ更新する。
[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1493-L1501) の `EngineCommand::SetDuckingRule` ハンドラは、`self.ducking_rules` と `self.compiled_graph` の両方を更新し、既存の `envelope`、`hold_remaining`、`current_gain`、および `enable_gain` の現在値を引き継いで不連続を防ぐ。

### 4. `HowlingGuard` のモード遷移とリセットのスムージング

`HowlingGuard` に `gain_smoother: SmoothedParam` と `ramp_samples: usize` を追加し、`set_mode` および `reset` による保護解除やモード遷移時に `gain_smoother.set_target(1.0, self.ramp_samples)` を起動する。
`AutoDisable` や `AutoAttenuate` から `Off` へ切り替えたとき、または `reset()` を呼んだときは、`current_gain` を即座に `1.0` へ戻さず、`gain_smoother` と `release_coeff` に従って 5〜20 ms の範囲で滑らかに `1.0` へ復帰させる。
`AutoDisable` 発火時の無音化も `gain_smoother.set_target(0.0, self.ramp_samples)` を経由させ、発火直後の 1 サンプル目からステップ不連続が起きないようにする。

### 5. オーディオスレッドでのゼロアロケーション保証

`SmoothedParam` は固定サイズの `Copy` 値型であり、`CompiledNode`、`VoiceConversionProcessor`、`BinauralPannerProcessor`、`CompiledDuckingRule`、および `HowlingGuard` の構造体内にインラインで配置する。
したがって、`process_block`、`process_compiled_node`、`compute_ducking_gains`、`HowlingGuard::process`、および各制御コマンドの実行経路でヒープ確保、解放、ロックは発生しない。

## 実装しないこと

- ノード間の遅延補正（PDC）値の動的変更や、グラフ構造の再コンパイル。
- `Input`、`Output`、`Splitter`、`Mixer` ノードへのバイパスクロスフェードの追加（`Input` と `Output` は既存の入出力ゲインスムーザで制御されるため）。
- ルールの追加（`add_ducking_rule`）および削除（`remove_ducking_rule`）における `apply_structural_config` の廃止。
- UI 側のトグル操作仕様や `config.toml` スキーマの変更。

## 型とデータ構造

[crates/voxid/src/engine/smoothing.rs](../../crates/voxid/src/engine/smoothing.rs#L3-L75) に以下の共通関数を追加する。

```rust
/// Crossfades `dry` and `wet` by `wet_mix` and scales by `enable_gain`.
#[inline]
#[must_use]
pub fn crossfade_wet_dry(dry: [f32; 2], wet: [f32; 2], wet_mix: f32, enable_gain: f32) -> [f32; 2]
```

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L750-L763) の `CompiledDuckingRule` および [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L959-L977) の `CompiledNode` に、それぞれスムージング用フィールドを追加する。

```rust
pub struct CompiledDuckingRule {
    // 既存フィールドは省略
    pub enable_gain: SmoothedParam,
    pub gain_smoother: SmoothedParam,
    pub ramp_samples: usize,
}

struct CompiledNode {
    // 既存フィールドは省略
    enable_gain: SmoothedParam,
    wet_mix: SmoothedParam,
    ramp_samples: usize,
}
```

[crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L102-L175) の `VoiceConversionProcessor`、[crates/voxid/src/engine/binaural.rs](../../crates/voxid/src/engine/binaural.rs#L65-L100) の `BinauralPannerProcessor`、および [crates/voxid/src/engine/howling_guard.rs](../../crates/voxid/src/engine/howling_guard.rs#L62-L78) の `HowlingGuard` に、インラインで `SmoothedParam` フィールドを追加する。

```rust
// VoiceConversionProcessor / BinauralPannerProcessor 内のインラインフィールド
ramp_samples: usize,
last_enabled: bool,
last_bypass: bool,
enable_gain: SmoothedParam,
wet_mix: SmoothedParam,
needs_state_reset: bool,

// HowlingGuard 内のインラインフィールド
gain_smoother: SmoothedParam,
ramp_samples: usize,
```

## 不変条件

- `I1`: 48 kHz 環境で `VoiceConversion`、`VoiceProfile`、`GainPan`、`Delay`、`Equalizer`、`Compressor`、`Limiter`、`NoiseGate`、`NoiseSuppressor`、または `BinauralPanner` の `enabled` または `bypass` を切り替えたとき、共通の `SmoothedParam` と `crossfade_wet_dry` による 240〜480 サンプル（5〜10 ms）の線形ランプによって隣接サンプル間の最大振幅差（`|y[i] - y[i - 1]|`）が有界に保たれ、階段状の不連続が発生しない。
- `I2`: 振幅 `0.5` の連続 440 Hz 正弦波を入力して処理中に DSP ノード、Sidechain Ducking、または `HowlingGuard` の状態を切り替えたとき、全出力サンプルの絶対値ピークは `0.6` 以下（`0 dBTP` 未満）にとどまり、`CLIP` スパイクが発生しない。
- `I3`: `VoiceConversionProcessor` が無効化またはバイパスへフェードアウトして `0.0` へ整定したとき、`ola_ring`、`dry_ring_l`、`dry_ring_r`、`side_ring`、および `in_ring` はゼロクリアされ、再有効化またはバイパス解除時に過去の残存フレームが出力されない。
- `I4`: Sidechain Ducking のルールがダッキング中（`current_gain < 1.0`）に `SetDuckingRuleEnabled` で無効化または再有効化されたとき、`CompiledDuckingRule` は `enable_gain: SmoothedParam` を介して 5〜10 ms で滑らかに遷移し、1 サンプルでの `1.0` 跳躍を起こさない。
- `I5`: 既存の Sidechain Ducking ルールに対する `update_ducking_rule` は、`apply_structural_config`（ストリーム再構築）を呼び出さずに `EngineCommand::SetDuckingRule` でリアルタイム更新し、既存のエンベロープとゲイン状態を引き継ぐ。
- `I6`: `HowlingGuard` がトリップ状態（`AutoDisable` または `AutoAttenuate`）から `set_mode` または `reset` で解除されたとき、出力ゲインは `SmoothedParam` に従って滑らかに `1.0` へ復帰し、隣接サンプル差が有界かつピークが `0.6` 以下に収まる。
- `I7`: `process_block`、`process_compiled_node`、`compute_ducking_gains`、`HowlingGuard::process`、および各制御コマンドの実行中にヒープメモリの確保および解放が一切発生しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 無音から DSP ノードの `enabled` を `true` にする | ランプ長内で `0.0` から滑らかに立ち上がり、ピークが `0.6` 以下になる | `I1, I2` |
| 440 Hz 正弦波（振幅 `0.5`）の途中で DSP ノードの `enabled` / `bypass` を切り替える | ステップ不連続なく遷移し、無効化やバイパス整定後に内部状態がクリアされる | `I1, I2, I3` |
| ダッキング減衰中に `SetDuckingRuleEnabled(false)` を送る | ゲインが 5〜10 ms のランプで `1.0` へ復帰し、整定後にエンベロープがクリアされる | `I2, I4` |
| 再生中に `update_ducking_rule` でしきい値や減衰量を変更する | `structural_rebuilds` が増えず、クリックやストリーム再起動なしで新パラメータが反映される | `I2, I5` |
| `HowlingGuard` がトリップした状態で `set_mode(Off)` または `reset()` を呼ぶ | ゲインが `SmoothedParam` に従って滑らかに `1.0` へ復帰し、クリックが発生しない | `I2, I6` |
| 上記すべての操作をオーディオスレッドで実行する | ヒープ確保と解放およびロックが発生しない | `I7` |

## 受けいれ条件

- `A1`: `VoiceConversionProcessor`（`VoiceConversion` および `VoiceProfile`）に振幅 `0.5` の連続 440 Hz 正弦波を入力し、処理途中で `enabled` と `bypass` を切り替えたとき、隣接サンプル差が有界でありピークが `0.6` 以下であることを自動テストで確認する。
- `A2`: `CompiledNode` の `Equalizer`、`Compressor`、`GainPan`、`Delay`、`Limiter`、`NoiseGate`、`NoiseSuppressor`、および `BinauralPanner` に連続 440 Hz 正弦波を入力し、`enabled` と `bypass` の切り替え時に 5〜10 ms のランプで不連続なく遷移しピークが `0.6` 以下であることを自動テストで確認する。
- `A3`: `VoiceConversionProcessor` を無効化またはバイパスしてフェード完了させた後に無音で再有効化したとき、古い `ola_ring`、`dry_ring_l`、`dry_ring_r`、`side_ring` の残存データが出力されないことを自動テストで確認する。
- `A4`: Sidechain Ducking の有効と無効の切り替え（`SetDuckingRuleEnabled`）において、ダッキング中の無効化および再有効化で隣接サンプル差が有界かつピークが `0.6` 以下であることを自動テストで確認する。
- `A5`: `Bridge::update_ducking_rule` を呼び出したとき、`structural_rebuilds` が増加せず（`apply_structural_config` が呼ばれず）、コンパイル済みグラフ上のルールパラメータがライブ更新されることを自動テストで確認する。
- `A6`: `HowlingGuard` のトリップ状態から `set_mode`（`AutoDisable` → `AutoAttenuate` → `Off`）および `reset` を実行したとき、ゲイン復帰時の隣接サンプル差が有界かつピークが `0.6` 以下であることを自動テストで確認する。

## テスト設計

すべての受けいれ条件は、`cargo test` でスキップなし（`#[ignore]` なし）の自動テストとして実装する。
テスト関数名は `adr0133_a<番号>_<内容>` の形式に従う。

- `adr0133_a1_voice_conversion_and_profile_enable_bypass_click_free`: `VoiceConversionProcessor`（`VoiceConversion` と `VoiceProfile` の設定を模擬）へ 48 kHz、振幅 `0.5` の連続 440 Hz 正弦波を入力し、ストリーム途中で `enabled`（`true` → `false` → `true`）および `bypass`（`false` → `true` → `false`）を切り替え、最大サンプル間差分 `|y[i] - y[i - 1]|` がしきい値以内かつ最大振幅が `<= 0.6` であることを検証する。
- `adr0133_a2_compiled_nodes_and_binaural_enable_bypass_click_free`: `CompiledAudioGraph` 上の `Equalizer`、`Compressor`、`GainPan`、`Delay`、`Limiter`、`NoiseGate`、`NoiseSuppressor`、および `BinauralPannerProcessor` へ振幅 `0.5` の連続 440 Hz 正弦波を入力し、`set_node_enabled` と `set_node_bypass` を切り替えたときの最大サンプル間差分がしきい値以内かつピークが `<= 0.6` であることを検証する。
- `adr0133_a3_voice_conversion_clears_ring_buffers_after_fadeout`: `VoiceConversionProcessor` に信号を通してリングバッファを充填した後、`enabled = false` でランプ長以上の無音ブロックを処理してフェードアウトを完了させ、無音入力のまま再有効化しても非ゼロの過去フレームが出力されないことを検証する。
- `adr0133_a4_ducking_toggle_click_free`: `CompiledAudioGraph`（または `compute_ducking_gains`）上でトリガ信号によりダッキングが効いている最中に `SetDuckingRuleEnabled { enabled: false }` および `true` を適用し、隣接サンプル差分が有界かつ出力ピークが `<= 0.6` であることを検証する。
- `adr0133_a5_update_ducking_rule_live_without_structural_rebuild`: `VoxidBridge` で `update_ducking_rule` を実行した前後の `structural_rebuilds` が増加しないこと、および変更したパラメータがオーディオ処理へ即時反映されることを検証する。
- `adr0133_a6_howling_guard_mode_switch_and_reset_click_free`: `HowlingGuard` を `AutoDisable` および `AutoAttenuate` でトリップさせた状態から `set_mode` と `reset` を呼び出し、連続正弦波の入力に対して隣接サンプル差分が有界かつピークが `<= 0.6` であることを検証する。

## トレードオフ

`enabled` や `bypass`、`SetDuckingRuleEnabled`、および `HowlingGuard` の切り替え時に 5〜10 ms のフェードランプを走らせるため、無効化やバイパス直後の数ミリ秒間は処理が継続する。
これにより、従来の即時早期リターンに比べて切り替え直後の 240〜480 サンプル分だけ CPU 負荷が残るが、フェード完了後は即座にゼロ出力またはスキップ状態へ移行するため定常負荷は変わらない。

また、バイパス切り替え時に `VoiceConversionProcessor` や `Delay` のウェット側遅延とドライ側無遅延信号をクロスフェードする際、位相のずれによる一時的なコムフィルタ効果が生じる可能性がある。
しかし、10 ms という短いクロスフェードウィンドウに限定することで聴感上の違和感を最小化し、ステップ不連続による `CLIP` スパイクを確実に防ぐ利点の方が大きい。

## 参考文献

- [crates/voxid/src/engine/smoothing.rs](../../crates/voxid/src/engine/smoothing.rs)
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs)
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)
- [crates/voxid/src/engine/binaural.rs](../../crates/voxid/src/engine/binaural.rs)
- [crates/voxid/src/engine/howling_guard.rs](../../crates/voxid/src/engine/howling_guard.rs)
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [ADR 0038: リアルタイム音声変換プロセッサの事前確保設計](0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0122: ノードエディタのボイスプロファイルノード](0122-node-editor-voice-profile-node.md)
