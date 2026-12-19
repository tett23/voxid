# ADR 0168: センターパンをユニティゲインとする線形ステレオバランス則への変更

Status: accepted-pending

## 文脈

現在の `voxid` では、ミキサーとコンパイル済みノードグラフのパン処理がすべて `pan_gains` 関数（[crates/voxid/src/mixer/gain.rs](../../crates/voxid/src/mixer/gain.rs#L18-L27)）を通じて計算される。
同関数は [ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) の不変条件 `I3` に基づき、モノラル信号向けの等電力パン則 `(cos(theta), sin(theta))` を採用している。

しかし、`pan = 0.0`（センター）かつ `gain_db = 0.0` の設定では、等電力パン則は左右ともに `0.70710677`（約 `-3.01 dB`、音響パワーは半分）の係数を出力する。
そのため、`System Audio` をはじめとするすべてのステレオ入力および `GainPan` ノードは、フェーダーが `0.0 dB` でパンが中央であっても常に `-3.01 dB` 減衰して再生される。

実際、`voxid` を停止して OS の直接再生（線形ゲイン `1.0`、`0.0 dB`）へ戻した瞬間、ユーザーには `+3.01 dB` の明確な音量と音圧の上昇が聞こえる。
この音圧低下は、既定のステレオパススルーにおいて「`0.0 dB` かつ中央パンなら原音と同一レベルで通過する」という期待と食い違う。

本 ADR では、`pan_gains` をセンターで厳密に `(1.0, 1.0)`（`0.0 dB`、ユニティゲイン）を返す線形ステレオバランス則へ変更し、[ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) の不変条件 `I3` および関連する仕様とテストを置き換える設計を定める。
なお、[ADR 0021](0021-howling-detection-and-auto-protection.md) の `HowlingGuard`（既定の `auto_attenuate` モード、閾値 `-3.0 dBFS`、継続時間 `80 ms`）は、大音量のマスタリング済み楽曲を減衰させ得る別の意図的な保護機能であり、本 ADR が扱う常時 `-3.01 dB` 減衰の原因とは区別する。

## 調査した事項

`.worktrees/adr-proposals`（コミット `3879a4a13d4978a15438576c82497af59adccd8c`）のコードと文書を調査し、以下の事実を確認した。

- **`pan_gains` の現行実装**:
  [crates/voxid/src/mixer/gain.rs](../../crates/voxid/src/mixer/gain.rs#L18-L27) の `pan_gains(pan: f32) -> (f32, f32)` は、`NaN` を `0.0` に置き換えたうえで `pan` を `[-100.0, 100.0]` にクランプし、`p = (clamped + 100.0) / 200.0` と `theta = p * std::f32::consts::FRAC_PI_2` から `(theta.cos(), theta.sin())` を返す。
  Python 3 で `f32` の `cos(pi / 4)` を計算すると `0.7071067690849304`（約 `-3.0103 dB`）、`0.5` の減衰量は `-6.0206 dB` となる。
- **ミキサーおよびグラフからの呼び出し箇所**:
  [crates/voxid/src/mixer/engine.rs](../../crates/voxid/src/mixer/engine.rs#L282)（`pan_left`、`pan_right` は [engine.rs](../../crates/voxid/src/mixer/engine.rs#L181-L182) および [engine.rs](../../crates/voxid/src/mixer/engine.rs#L197-L198) で適用）、
  [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L480)（初期構築）、[graph.rs](../../crates/voxid/src/engine/graph.rs#L1249)（`SetInputPan`）、[graph.rs](../../crates/voxid/src/engine/graph.rs#L1428)（スナップショット適用、`pan_left` と `pan_right` は [graph.rs](../../crates/voxid/src/engine/graph.rs#L906-L907) および [graph.rs](../../crates/voxid/src/engine/graph.rs#L1088-L1089) で適用）、
  および [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L2007)（`GainPan` ノードで `pan_gains(node.pan * 100.0)`）がすべて `pan_gains` を共有している。
- **`pan` の値域の違い**:
  [crates/voxid/src/mixer/types.rs](../../crates/voxid/src/mixer/types.rs#L78) の `InputChannelConfig::pan` は `[-100.0, 100.0]` を表す。
  一方で、[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1248) の `InputDevice::pan`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L154) と [crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs#L456) で `100.0` 倍）および [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1198-L1203) の `GainPan` ノードの `pan` は `[-1.0, 1.0]` に正規化されている。
- **現行 ADR と仕様書の記述**:
  [ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) の不変条件 `I3`（169 行目）と本文（24、104、158、160 から 161、184、206 行目）が等電力パン則を規定し、[docs/specifications.md](../specifications.md#L82-L83) も「左ゲインの二乗と右ゲインの二乗の和を 1.0 に保つ」と記述している。
- **既存テストへの影響**:
  `crates/voxid/tests/` を `rg` で検索し、次の影響を確認した。
  - [crates/voxid/tests/mixer.rs](../../crates/voxid/tests/mixer.rs#L180-L196) の `adr0003_i3_equal_power_pan_law_and_clamping` は、`l * l + r * r == 1.0` を直接アサートしている。
  - [crates/voxid/tests/adr0015_audio_io_and_sources.rs](../../crates/voxid/tests/adr0015_audio_io_and_sources.rs#L310) および [386 行目](../../crates/voxid/tests/adr0015_audio_io_and_sources.rs#L386) は `voxid::mixer::pan_gains(0.0)` を動的に参照しており、`FRAC_1_SQRT_2` をハードコードしていない。
  - `std::f32::consts::FRAC_1_SQRT_2` をセンターパン係数として直接アサートしているテストファイルは、`adr0011_node_graph.rs:405`、`adr0022_callback_io.rs:269-270`、`adr0039_sidechain_ducking.rs:360`、`adr0041_bgm_se_queues.rs:153,286`、`adr0080_live_ducking_toggle.rs:214`、`adr0089_output_groups.rs:250,435`、`adr0129_device_mute_mon_waveform.rs:127,171,445,465`、`adr0134_click_free_fades.rs:105,220,405`、`adr0140_io_and_latency.rs:418,436`、および `adr0155_graph_index_and_live_ops.rs:190,439` の 10 ファイルである。
  - コメントのみが等電力パンに言及するテストファイルは、`adr0005_engine.rs:191` と `adr0077_input_channel_mode.rs:240` の 2 ファイルである。
- **`HowlingGuard` の既定値**:
  [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L941-L946) および [991 から 1001 行目](../../crates/voxid/src/config.rs#L991-L1001) の `HowlingGuardConfig::default()` は、`mode = HowlingProtectionMode::AutoAttenuate`（`auto_attenuate`）、`threshold_dbfs = -3.0`、`sustain_ms = 80`、`attenuation_db = -18.0`、`safety_ceiling_dbfs = -1.0` である。

## 実装すること

### 1. `pan_gains` の線形ステレオバランス則への置き換え

[crates/voxid/src/mixer/gain.rs](../../crates/voxid/src/mixer/gain.rs#L14-L27) の `pan_gains(pan: f32) -> (f32, f32)` を、次の線形ステレオバランス則に置き換える。
関数のシグネチャと入力値域（`[-100.0, 100.0]`、`NaN` は `0.0` 扱い）は維持する。

```rust
/// Returns `(left_gain, right_gain)` of the unity-gain-center linear stereo balance law.
///
/// `pan` is clamped to `[-100.0, 100.0]`, where `-100.0` is hard left `(1.0, 0.0)`,
/// `0.0` is center `(1.0, 1.0)` (0 dB unity gain), and `+100.0` is hard right `(0.0, 1.0)`.
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let clamped = if pan.is_nan() {
        0.0
    } else {
        pan.clamp(-100.0, 100.0)
    };
    let p = (clamped + 100.0) / 200.0;
    if p <= 0.5 {
        (1.0, p * 2.0)
    } else {
        ((1.0 - p) * 2.0, 1.0)
    }
}
```

この計算により、センター（`pan = 0.0`）ではビット一致で `(1.0, 1.0)`（`0.0 dB`）が返る。
左寄り（`pan < 0.0`）では左チャンネルを `1.0` に保ち右チャンネルだけを線形に減衰し、右寄り（`pan > 0.0`）では右チャンネルを `1.0` に保ち左チャンネルだけを線形に減衰する。

### 2. [ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) との関係と文書更新

本 ADR が採択され実装を完了したとき、[ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) のステータスを `Status: superseded [{"part":"不変条件 I3（等電力ステレオ定位）","by":["docs/adr/0168-unity-gain-center-pan-balance-law.md"]}]` に更新する（実装待ちの間は `superseded-pending` とする）。

あわせて、実装と同じ変更で [docs/specifications.md](../specifications.md#L82-L83) のステレオ定位の記述と、[crates/voxid/src/mixer/types.rs](../../crates/voxid/src/mixer/types.rs#L77) の `InputChannelConfig::pan` のドキュメントコメントを線形ステレオバランス則へ更新する。
[ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) の本文はコミット済み ADR の変更不可の決まりに従い書き換えない。

### 3. 既存テストの更新

[crates/voxid/tests/mixer.rs](../../crates/voxid/tests/mixer.rs#L180-L196) の `adr0003_i3_equal_power_pan_law_and_clamping` は、「テスト設計」の節に定める `adr0168_i1` から `adr0168_i4` の 4 テストへ置き換える。
「調査した事項」で列挙した `FRAC_1_SQRT_2` をハードコードする 10 ファイルの期待値（およびコメントのみの 2 ファイル）を、センターパン係数 `1.0` に更新する。
[crates/voxid/tests/adr0015_audio_io_and_sources.rs](../../crates/voxid/tests/adr0015_audio_io_and_sources.rs#L310) および [386 行目](../../crates/voxid/tests/adr0015_audio_io_and_sources.rs#L386) は `pan_gains(0.0)` を呼んでいるため計算式自体は変更不要だが、実装後に回帰なく通過することを確認する。

## 実装しないこと

- モノラル入力向け等電力パン則とステレオバランス則をユーザー設定で切り替えるモードの追加。
- バイノーラル定位（[ADR 0064](0064-binaural-spatialization-itd-ild-hrtf-distance.md)）の計算式の変更。
- `pan_gains` の関数シグネチャや、`InputChannelConfig::pan`（`[-100.0, 100.0]`）と `InputDevice::pan`（`[-1.0, 1.0]`）の単位の変更。
- コミット済みの [ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) 本文の書き換え。
- `voxid` 側での OS 再生音量補正や固定 `+3.01 dB` メイクアップゲインの追加。
- [ADR 0021](0021-howling-detection-and-auto-protection.md) の `HowlingGuard` の既定値や保護動作の変更。

## 型とデータ構造

既存の公開型および関数シグネチャ `pub fn pan_gains(pan: f32) -> (f32, f32)` は変更しない。
内部の呼び出し規約として、次の 2 種類の `pan` 表現は従来どおり維持する。

| 箇所 | 型とフィールド | 値域 | `pan_gains` への渡し方 |
| --- | --- | --- | --- |
| [crates/voxid/src/mixer/types.rs](../../crates/voxid/src/mixer/types.rs#L78) | `InputChannelConfig::pan: f32` | `[-100.0, 100.0]` | `pan_gains(input.pan)` |
| [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1248) | `InputDevice::pan: f32` | `[-1.0, 1.0]` | `pan * 100.0` で `InputChannelConfig::pan` へ変換 |
| [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L2007) | `CompiledNode::pan: f32` | `[-1.0, 1.0]` | `pan_gains(node.pan * 100.0)` |

## 不変条件

- I1: `pan_gains(pan)` が返す `(l, r)` は、任意の実数および `NaN`、`-inf`、`+inf` に対して有限であり、`0.0 <= l <= 1.0` かつ `0.0 <= r <= 1.0` かつ `l.max(r) == 1.0` を満たす。
- I2: `pan_gains(0.0)`、`pan_gains(-0.0)`、および `pan_gains(f32::NAN)` はビット一致で `(1.0, 1.0)` を返す。
- I3: `pan <= -100.0` では `pan_gains(pan) == (1.0, 0.0)`、`pan >= 100.0` では `pan_gains(pan) == (0.0, 1.0)` をビット一致で満たし、`[-100.0, 100.0]` の範囲内で `l` は単調非増加、`r` は単調非減少である。
- I4: `pan_gains` は左右対称であり、任意の有限な `pan` に対して `let (l1, r1) = pan_gains(pan); let (l2, r2) = pan_gains(-pan);` としたとき `l1 == r2` かつ `r1 == l2`（許容誤差 `1e-6` 以内）を満たす。
- I5: `gain_db = 0.0`、`pan = 0.0`、フラット EQ、ダッキング無効、および `HowlingProtectionMode::Off` に設定した `AudioGraph` で、`Input`、バイパス済み `Limiter`、バイパス済み `Splitter`、`Output` の経路に任意の有限ステレオ入力（`[-1.0, 1.0]`）を通したとき、定常状態の全サンプルで `(out[f][c] - in[f][c]).abs() <= 1e-6` を満たす。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `pan = 0.0` または `-0.0` | `(1.0, 1.0)`（ビット一致） | I1, I2, I4 |
| `pan = f32::NAN` | `(1.0, 1.0)`（ビット一致） | I1, I2 |
| `pan = -100.0` | `(1.0, 0.0)`（ビット一致） | I1, I3, I4 |
| `pan = +100.0` | `(0.0, 1.0)`（ビット一致） | I1, I3, I4 |
| `pan = -50.0` | `(1.0, 0.5)`（許容誤差 `1e-6` 以内） | I1, I3, I4 |
| `pan = +50.0` | `(0.5, 1.0)`（許容誤差 `1e-6` 以内） | I1, I3, I4 |
| `pan = -150.0` または `f32::NEG_INFINITY` | `(1.0, 0.0)`（クランプ後とビット一致） | I1, I3 |
| `pan = +150.0` または `f32::INFINITY` | `(0.0, 1.0)`（クランプ後とビット一致） | I1, I3 |
| `AudioGraph`（`gain_db = 0.0`、`pan = 0.0`、`Input -> Bypassed Limiter -> Bypassed Splitter -> Output`、フラット EQ、ダッキング無効、`HowlingProtectionMode::Off`）に非対称ステレオ入力 | 定常状態の全サンプルで `abs(out[f][c] - in[f][c]) <= 1e-6` | I5 |

## 受けいれ条件

- A1: `gain_db = 0.0`、`pan = 0.0` のステレオ入力を `MixerEngine`、`AudioGraph`、および `CompiledAudioGraph` の `GainPan` ノードへ通したとき、定常状態（フェードおよびスムージング完了後）の出力サンプルが入力サンプルと一致する（許容誤差 `1e-6` 以内）。
- A2: [crates/voxid/tests/mixer.rs](../../crates/voxid/tests/mixer.rs) を含む既存の自動テスト一式（`cargo test`）が、センターパン係数を `1.0` とする更新後の期待値で通過する。
- A3: 実機で `System Audio` を `gain_db = 0.0`、`pan = 0.0` で通過させた状態と、`voxid` を停止して OS 直接再生へ戻した状態を聴き比べ、`-3.01 dB` の音量低下が発生しないことを確認する（手動確認項目）。

## テスト設計

テストは `voxid` クレートの単体テストおよび結合テストとして実装する。
[ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) の不変条件 `I3` を本 ADR が置き換えるため、該当テストの名前は本 ADR の番号に付け直す。

- `adr0168_i1_pan_gains_bounded_and_peak_unity`: `-150.0` から `+150.0` のスイープおよび `NaN`、`±inf` に対して、`0.0 <= l, r <= 1.0` かつ `l.max(r) == 1.0` かつ有限値であることを検証する。
- `adr0168_i2_center_and_nan_return_exact_unity`: `pan = 0.0`、`-0.0`、`f32::NAN` が `to_bits()` を含めて厳密に `(1.0_f32, 1.0_f32)` を返すことを検証する。
- `adr0168_i3_hard_pan_clamping_and_monotonicity`: `-150.0`、`NEG_INFINITY`、`-100.0` で `(1.0, 0.0)`、`+100.0`、`+150.0`、`INFINITY` で `(0.0, 1.0)` となり、`[-100.0, 100.0]` 上で `l` が単調非増加かつ `r` が単調非減少であることを検証する。
- `adr0168_i4_pan_gains_symmetry`: `-100.0` から `+100.0` のスイープで `pan_gains(pan)` と `pan_gains(-pan)` の左右が誤差 `1e-6` 以内で反転一致することを検証する。
- `adr0168_i5_audio_graph_end_to_end_unity_passthrough`: `gain_db = 0.0`、`pan = 0.0`、フラット EQ、ダッキング無効、`HowlingProtectionMode::Off` に構成した `AudioGraph`（`Input -> Bypassed Limiter -> Bypassed Splitter -> Output`）へ非対称ステレオ信号を入力し、定常状態の全サンプルで `(out[f][c] - in[f][c]).abs() <= 1e-6` を検証して、将来の隠れた減衰段の混入を防止する。
- `adr0168_a1_zero_db_center_pan_is_unity_passthrough`: `MixerEngine`、`AudioGraph`、および `CompiledAudioGraph` の `GainPan` ノードに対し、`gain_db = 0.0`、`pan = 0.0` で非対称ステレオ信号（例として `[0.4, -0.7]`）を入力し、定常状態の出力が入力と誤差 `1e-6` 以内で一致することを検証する。
- 既存テストの更新: `adr0003_i3_equal_power_pan_law_and_clamping`（[crates/voxid/tests/mixer.rs](../../crates/voxid/tests/mixer.rs#L180-L196)）を上記 `adr0168_i1` から `adr0168_i4` へ置き換え、`adr0168_i5` を追加し、「調査した事項」で列挙した `FRAC_1_SQRT_2` ハードコード箇所（10 ファイル）とコメント（2 ファイル）を更新する。
- 自動テスト一式（`A2`）: `cargo test` を実行し、更新後の全テストが通過することを確認する。
- 手動確認（`A3`）: macOS 実機で音楽を再生しながら `voxid`（`System Audio` 入力、`gain_db = 0.0`、`pan = 0.0`、EQ バイパス）を起動および停止し、切替時の音量差が聴感上消えていることを確認する。

## トレードオフ

線形ステレオバランス則は、センターで両チャンネルが `1.0` となるためクリッピングを招くゲインブーストがなく、かつ計算が乗算と減算のみで単純になる。
標準的な DAW のステレオバランスノブとも一致するため、ステレオ入力の左右バランス調整として直感的に振る舞う。

一方で、モノラル向け等電力パン則との対比として、相関のあるモノラル信号を左右に複製して入力した場合の知覚音量の一定性（総電力 `l^2 + r^2 = 1.0`）は失われる。
線形バランス則のセンター `(1.0, 1.0)` は、ハードレフト `(1.0, 0.0)` と比べて音響パワーで `+3.01 dB`（`1^2 + 1^2 = 2`）、モノラル和の振幅で `+6.02 dB`（`1 + 1 = 2`）高くなる。
しかし、ステレオ優先の仮想ミキサーである `voxid` では、`System Audio` などのステレオ入力を `pan = 0.0` でビット一致の `0.0 dB` ユニティパススルーにできる利点が上回り、この挙動は OBS、Voicemeeter、および標準的な DAW のステレオバランス操作とも一致するため、トレードオフとして受け入れる。

また、`+3.01 dB` 相当（`sqrt(2)` 倍）をセンターへ与える等電力則のバリエーションも検討したが、その方式は `pan = 0.0` で `(1.0, 1.0)` になるものの、`pan = ±100.0` で片側に `1.414`（`+3.01 dB`）のブーストが発生し、予期しないクリッピングの原因になるため採用しない。
本プロジェクトの主用途は `System Audio` を含むステレオソースのパススルーとミキシングであるため、センターでの無減衰と全域での無ブースト（`<= 1.0`）を優先した。

さらに、[ADR 0021](0021-howling-detection-and-auto-protection.md) の `HowlingGuard`（`auto_attenuate`、`-3.0 dBFS` 超過が `80 ms` 継続した場合に減衰）は、大音量のマスタリング済み楽曲でも発動して音量を下げ得るが、ハウリングや持続的過大入力に対する意図的な安全保護として本 ADR では変更せずに維持する。
そのため、ユニティパススルーを検証する不変条件 `I5` およびテストでは `HowlingProtectionMode::Off` を明示的に指定する。

## 参考文献

- [ADR 0003: ステレオ音声ミキサー、ルーティングエンジンおよびスナップショットの設計](0003-stereo-mixer-routing-and-snapshots.md)
- [ADR 0021: ハウリング検出および自動保護（減衰と一時無効化）の設計](0021-howling-detection-and-auto-protection.md)
- [ADR 0064: バイノーラル定位ノードと空間音響処理（ITD、ILD、HRTF、および距離モデル）](0064-binaural-spatialization-itd-ild-hrtf-distance.md)
- [voxid 仕様書](../specifications.md)
