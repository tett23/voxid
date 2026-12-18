# ADR 0085: 声変換 DSP 品質の拡張と萌え声およびイケボ向けチューニング

Status: proposed

## 文脈

[ADR 0038](0038-voice-conversion-engine-and-profile-management.md) により、voxid は `VoiceConversionProcessor` を用いた 15 ms 以下かつゼロアロケーションのリアルタイム声変換エンジンを備えている。
続いて [ADR 0069](0069-voice-profile-moe-preset.md) がビルトイン声変換プリセットの枠組み `BuiltInVoicePreset` と「萌え声（`moe-voice`）」を追加し、現在提案中の [ADR 0083](0083-voice-profile-ikemen-preset.md) が「イケボ（`ikemen-voice`）」の追加を計画している。

しかし、[イケボおよび萌え声向けボイスチェンジャーの DSP 構成と voxid 現行実装との比較調査](../research/2026-12-18-voice-changer-ikemen-moe-dsp-survey.md) が明らかにしたとおり、現行の `VoiceConversionProcessor` には 4 つの信号処理上の課題が残る。
具体的には、13 ビン固定移動平均によるスペクトル包絡の過度な平滑化、位相ロックと無声子音保護の欠如（`Manual` と `Sampled` におけるサ行の破綻や金属音）、48 kHz 時 YIN 推定の下限周波数制約（約 93.9 Hz）、および気息成分（ブレシネス）とスペクトル傾斜を制御する表現パラメータの欠如である。

そのため本 ADR では、`15 ms` 以下のアルゴリズム遅延とオーディオスレッドのゼロアロケーションを維持したまま、`VoiceConversionProcessor` の信号処理品質を商用および定番 VST 水準へ引き上げる仕様を定める。
あわせて、`VoiceConversionParams` と `GraphNodeParamKey` へ `breathiness_pct` と `spectral_tilt_db` を後方互換付きで追加し、`BuiltInVoicePreset::MoeVoice` の初期値を更新するとともに、[ADR 0069](0069-voice-profile-moe-preset.md) との状態連携方針を明確化する。

## 調査した事項

`main` ブランチ（コミット `735e286`）および `.worktrees/adr-proposals`（コミット `2e37d03`、提案中の [ADR 0083](0083-voice-profile-ikemen-preset.md) を含む）を調査し、以下の事実を確かめた。

- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L14-L19) の `VoiceConversionProcessor` は、`DEFAULT_FFT_SIZE = 512`、`HIGH_SR_FFT_SIZE = 1024`、`YIN_WINDOW_SIZE = 1024`、`MIN_F0_HZ = 75.0`、`MAX_F0_HZ = 600.0`、および `YIN_VOICED_THRESHOLD = 0.60` を定数として定義している。
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L450-L460) は、対数振幅スペクトル `env_log` に対して `smooth_radius = 6` の 13 ビン単純移動平均を適用している。48 kHz かつ 512 点 FFT のビン間隔は `93.75 Hz` であるため、この平滑化幅は約 `1,219 Hz` となり、第 1 フォルマント（F1）と第 2 フォルマント（F2）のピークが鈍る。
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L469-L485) の位相ボコーダ合成ループは `src_bin = k_src_f.round()` のビン単位位相伝播のみを行っており、スペクトルピーク周辺の垂直位相ロックや過渡音リセットを持たない。
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L294-L327) の `recompute_effective_params` および [L403-L420](../../crates/voxid/src/engine/voice_conversion.rs#L403-L420) の `process_hop` は、`LiveDynamic` モード時のみ `live_voiced_prob < YIN_VOICED_THRESHOLD` の区間で `pitch_semitones` を減衰させる。`Manual` と `Sampled` では `live_voiced_prob` を変換抑制に使わず、`formant_shift_st` も全モードで無声保護を受けない。
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L634-L660) の `estimate_yin_f0` は `yin_cmnd` 長を `YIN_WINDOW_SIZE / 2 = 512` としているため、`upper_lag` が `511` へ切り詰められる。その結果、48 kHz 時の実効下限周波数は `48000 / 511 = 約 93.9 Hz` となり、`MIN_F0_HZ = 75.0` すら検出できない。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1381-L1437) の `VoiceConversionParams` は `#[serde(default)]` 付きで `pitch_semitones`、`formant_shift_st`、`stereo_width_pct`、および `mix_pct` の 4 項目のみを定義している。また、[L1556-L1565](../../crates/voxid/src/config.rs#L1556-L1565) の `BuiltInVoicePreset::MoeVoice` は `pitch_semitones = 5.0`、`formant_shift_st = 3.5`、`stereo_width_pct = 100.0`、`mix_pct = 100.0` のみを返す。
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L75-L138) の `GraphNodeParamKey` は声変換用に `PitchSemitones`、`FormantShiftSt`、`StereoWidthPct`、`MixPct`、`VoiceTuningMode`、`TargetF0Hz`、および `BaselineF0Hz` を定義しているが、ブレシネスとスペクトル傾斜のキーは未定義である。
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L1268-L1377) は `apply_voice_profile_to_config` と 6 引数の `update_voice_profile_params` を提供しており、既存テスト [crates/voxid/tests/adr0038_voice_conversion.rs](../../crates/voxid/tests/adr0038_voice_conversion.rs#L276-L320) が 6 引数シグネチャを直接呼び出している。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2546-L2607) の `render_voice_conversion_controls` は右ペイン（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L9143)）とインラインインスペクタ（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2507)）の双方から共通呼び出しされており、`dsp_node_param_range_opt`（[L3513-L3517](../../crates/voxid-gui/src/node_editor.rs#L3513-L3517)）および `dsp_param_slider_step`（[L3553-L3554](../../crates/voxid-gui/src/node_editor.rs#L3553-L3554)）と連動してスライダーを描画する。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2770-L2809) の `switch_profile` は `SetGraphNodeParam` コマンドでノードパラメータをエンジンへ同期し、[L3479-L3509](../../crates/voxid-gui/src/bridge.rs#L3479-L3509) の `voice_conversion_node_matches_profile` はノードの TOML パラメータとアクティブプロファイルの一致を判定する。
- [crates/voxid-cli/src/profile_cmd.rs](../../crates/voxid-cli/src/profile_cmd.rs#L77-L151) の `ProfileCommand::Set` と `ProfileCommand::Presets` および `print_profile_summary`（[L308-L319](../../crates/voxid-cli/src/profile_cmd.rs#L308-L319)）は現行 4 項目のみを入出力する。

## 実装すること

本 ADR では、信号処理の品質改善、表現パラメータ追加、プリセット更新、および既存環境との互換性維持のため、以下 5 点を実装する。

### 1. ケプストラムリフタリングによるスペクトル包絡抽出（15 ms 遅延とゼロアロケーション維持）

[crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs) における `smooth_radius = 6` の 13 ビン固定移動平均を廃止し、事前割り当て済みの実ケプストラム作業バッファ（`cep_re` と `cep_im`、長さ `fft_size`）上のローパスケプストラムリフタリングへ置き換える。
まず `env_log[0..half_bins]` をエルミート対称に `cep_re` へ配置し、既存の `fft_in_place(..., inverse: true)` を再利用して実ケプストラムを算出する。

次に、ケフレンシ（ケプストラム領域のサンプル単位インデックス `q`）の高次成分である倍音微細構造を除去しつつフォルマントピークを保持する余弦テーパ付きリフタウィンドウを適用する。
既定のリフタ次数は `base_lifter = ((sample_rate_hz as f32) * 0.0016).round() as usize`（48 kHz 時 `77` サンプル、44.1 kHz 時 `71` サンプル）とし、有声フレームで有効な `live_f0_hz` が得られた場合は基本周期 `T0 = sample_rate_hz as f32 / live_f0_hz` の `0.65` 倍で上限を抑え、`[16, fft_size / 4]` の範囲へクランプする。
`0 <= q <= lifter` および対称側 `fft_size - q` に Raised-Cosine 重み `0.5 * (1.0 + cos(PI * q / lifter))` を掛けて残余ケフレンシを `0.0` とし、順 FFT 後の実部を `[-20.0, 20.0]` にクランプしてから指数変換して `self.env_src` を得る。

この方式により、48 kHz 時でも実効平滑化帯域幅が約 `450 Hz` 相当へ引き締まり、1,219 Hz 幅の移動平均で起きていた F1 と F2 の潰れを防ぎながら、高い F0 でも倍音谷の混入を抑えられる。
また、作業バッファはすべて `VoiceConversionProcessor::new` で事前確保し、`fft_size`（48 kHz 時 `512` サンプル = `10.67 ms`、44.1 kHz 時 `512` サンプル = `11.61 ms`）を変更しないため、ヒープ割り当て 0 回と `<= 15 ms` の遅延予算をそのまま維持する。

### 2. 全モード共通の無声子音保護と垂直位相ロックおよび過渡音リセット

[crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs) の `process_hop` に、全モード（`Manual`、`Sampled`、および `LiveDynamic`）で機能する無声子音保護と垂直位相ロックを組み込む。
なお、[ADR 0038](0038-voice-conversion-engine-and-profile-management.md) の契約および既存テストとの整合を保つため、`effective_params()` 自体は設定値とモード補正後の基準値を返し、音声フレームの無声保護係数は `process_hop` 内の合成ステップへ適用する。

無声子音保護では、毎ホップの `live_voiced_prob` から滑らかなランプ関数 `smoothstep(0.20, 0.55, live_voiced_prob)` を算出し、アタック速めかつリリース緩やかな指数移動平均で `voicing_gate`（`[0.0, 1.0]`）を更新する。
合成ステップでは、`voicing_gate` が低い無声区間で実効ピッチシフト比を `0.0` 半音側へ滑らかに引き戻し（`eff_pitch_st = effective_params.pitch_semitones * voicing_gate`）、あわせて実効フォルマントシフト量も `eff_formant_st = effective_params.formant_shift_st * (0.25 + 0.75 * voicing_gate)` へ抑制することで、サ行や破裂音の金属音化と籠もりを防ぐ。
`LiveDynamic` における既存の `live_pitch_ema_st` の減衰制御もそのまま維持する。

垂直位相ロックでは、事前割り当て済みバッファ（`peak_bins`、`bin_peak`、`peak_out_phase`）を用いて Laroche & Dolson 型のスペクトルピーク位相ロックを実装する。
最初に `mag_buf[0..half_bins]` の局所極大ピークを検出し、すべての分析ビン `b` を最も近いピークビン `p_src = bin_peak[b]` へ対応付ける。
出力位相の算出は 2 パスで行い、第 1 パスで各ピークビンに対応する出力中心ビンの位相を瞬間周波数積算で更新し、第 2 パスで各出力ビン `k` に最も近いピークの更新後位相へ入力スペクトル上の相対位相差 `phase_buf[src_bin] - phase_buf[p_src]` を加算してロックする。
さらに、フレームエネルギーが前フレーム比で急増した過渡音立ち上がりかつ無声寄りのフレームでは、出力積算位相を現在入力位相でリセットし、アタックのにじみを抑える。

### 3. YIN 解析用バッファの 2 倍デシメーションによる低域 F0 検出対応

`VoiceConversionProcessor` の低音域検出限界（現行 48 kHz 時約 `93.9 Hz`）を拡張するため、音声信号経路を一切遅延させない YIN 解析用デシメーションを導入する。
サンプルレートに応じたデシメーション係数 `yin_decim` を `if sr >= 80_000 { 4 } else if sr >= 32_000 { 2 } else { 1 }` と定め、44.1 kHz と 48 kHz では 2 倍デシメーション（実効解析レート `22,050 Hz` と `24,000 Hz`）、88.2 kHz と 96 kHz では 4 倍デシメーションとする。

音声コールバックで入力を受け取る際、主経路の `in_ring` は全サンプルを書き込む一方、YIN 用の 1 次ローパス状態 `yin_lpf_state`（カットオフ約 4 kHz 相当の固定係数 IIR）を通した信号のみを `yin_decim` サンプルに 1 回 `yin_ring` へ書き込む。
`YIN_WINDOW_SIZE = 1024` と `yin_cmnd` 長 `512` のまま、`MIN_F0_HZ` を `47.0` に引き下げ、`estimate_yin_f0` に実効レート `sample_rate_hz / yin_decim` を渡す。
これにより、48 kHz 時には `24,000 / 511 = 約 47.0 Hz`、44.1 kHz 時には `22,050 / 511 = 約 43.2 Hz` まで検出可能となり、`calibrate_speaker_baseline` にも同一のデシメーションを適用することで低音イケボ話者の F0 抽出精度を改善する。
なお、2 倍デシメーション時に `YIN_WINDOW_SIZE = 1024` のリング全体が最新サンプルで埋まるまでには `2048` 入力サンプル（48 kHz 時約 `42.7 ms`）を要する。

### 4. 新表現パラメータ（`breathiness_pct` と `spectral_tilt_db`）の追加とライブ調整

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoiceConversionParams` に以下の 2 フィールドを追加し、既存の `#[serde(default)]` と `Default::default()` により旧 4 フィールドのみの TOML をそのまま読み込める後方互換を保つ。

- `breathiness_pct: f32`: 範囲 `[0.0, 100.0]` %、既定値 `0.0`。有声音区間に対して、事前割り当てした決定的 xorshift32 PRNG（`noise_rng`）で生成した高域帯域制限雑音（1.5 kHz から 8.0 kHz を中心とする重み付け、有声フレームエネルギーと `voicing_gate` に追従）を混合し、息漏れ感と透明感を加える。`0.0` のときおよび無音時は雑音を一切加算しない。
- `spectral_tilt_db: f32`: 範囲 `[-6.0, 6.0]` dB、既定値 `0.0`。ピボット周波数 `1,000 Hz` を中心に対数周波数軸上の滑らかな傾斜ゲイン `gain_db = spectral_tilt_db * (log2(freq / 1000.0) / 3.0).clamp(-1.0, 1.0)` を算出して包絡ゲインへ乗算し、正値で高域の明るさ、負値で低域の温かみと高域の丸みをフォルマントシフトと独立に制御する。

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `GraphNodeParamKey` に `BreathinessPct`（TOML キー `"breathiness_pct"`）と `SpectralTiltDb`（TOML キー `"spectral_tilt_db"`）を追加し、`VoiceConversionProcessor::from_params` と `set_param` で非有限値防御とクランプ付きで反映する。
[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) の `apply_voice_profile_to_config` は両キーをノードの `params` へ書き込み、既存の 6 引数関数 `update_voice_profile_params` のシグネチャは後方互換のため維持した上で、全 6 パラメータを受け取る拡張関数 `update_voice_profile_params_extended` を追加する。
GUI では [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `render_voice_conversion_controls`、`dsp_node_param_range_opt`、および `dsp_param_slider_step` に `"breathiness_pct"`（刻み `1.0` / ボタン刻み `5.0` %）と `"spectral_tilt_db"`（刻み `0.1` / ボタン刻み `0.5` dB）を追加し、右ペインパネルとインラインインスペクタの双方からライブ調整できるようにする。
また、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の `switch_profile` で両パラメータを `SetGraphNodeParam` へ送信し、`voice_conversion_node_matches_profile` ではノード側キー未設定時の既定値 `0.0` をフォールバックとして比較する。

### 5. `BuiltInVoicePreset::MoeVoice` の更新および `ADR 0069` と `ADR 0083` との連携方針

[ADR 0069](0069-voice-profile-moe-preset.md) で定義した `BuiltInVoicePreset::MoeVoice` の `default_params()` を次のとおり更新する。
従来の `pitch_semitones = 5.0`、`formant_shift_st = 3.5`、`stereo_width_pct = 100.0`、および `mix_pct = 100.0` は調査レポートが示した破綻回避の安全基点として維持し、新たに `breathiness_pct = 10.0` と `spectral_tilt_db = 1.5` を設定して可愛らしさと透明感のある明るさを付与する。

この変更に伴い、[ADR 0069](0069-voice-profile-moe-preset.md) は `default_params` および「実装しないこと」の一部が本 ADR によって置き換えられる。
本 ADR が採択された後のステータス遷移では、`adr-guard` の遷移規則に従い [ADR 0069](0069-voice-profile-moe-preset.md) のステータス行を次の順序で更新する。
未実装状態で本 ADR を `accepted-pending` へ移す場合は、通常 `accepted-pending` の既存 ADR に対して `superseded-pending` を用いるのに対し、[ADR 0069](0069-voice-profile-moe-preset.md) は既に `Status: accepted` であるため、`adr-guard` が許可する `Status: superseded [{"part":"実装しないこと / 1. ビルトイン声変換プリセット「萌え声」の定義","by":["docs/adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md"],"kind":"replace","note":"本ADR 0085の実装待ち (accepted-pending)"}]` として先行連携するか、または本 ADR の実装完了時に `Status: accepted` と同時に `superseded` へ更新する（`adr-guard` の状態遷移規則は `accepted` から `superseded-pending` への直接遷移を許さないため、`accepted` 済みの ADR には `superseded [...]` 形式を使う）。

また、現在提案中の [ADR 0083](0083-voice-profile-ikemen-preset.md)（`BuiltInVoicePreset::IkemenVoice`）が本 ADR と前後して実装される場合は、`IkemenVoice::default_params()` における `breathiness_pct` と `spectral_tilt_db` の初期値を `0.0`（`..VoiceConversionParams::default()`）として構造体リテラルの整合を保つ。
あわせて、本 ADR の実装時には [docs/specifications.md](../specifications.md) の声変換ノードおよびプロファイル仕様を更新する。

## 実装しないこと

- `GraphNodeKind::Equalizer` の可変 8 バンドパラメトリック化およびディエッサーノードの新設（別 ADR で扱う）。
- `VoiceProfileConfig::stages` とグラフ上の前後段ノード（`NoiseGate`、`Equalizer`、`Compressor`）との自動同期（別 ADR で扱う）。
- ステレオ入力時の Side 成分に対する独立ピッチおよびフォルマント変換。
- 15 ms 遅延予算を超えるニューラルネットワークや GPU 推論ベースの声質変換（RVC 等）。

## 型とデータ構造

### `crates/voxid/src/config.rs`

`VoiceConversionParams` に `breathiness_pct` と `spectral_tilt_db` を追加し、`BuiltInVoicePreset::MoeVoice` の既定パラメータを更新する。

```rust
/// Core DSP parameters for voice conversion (ADR 0038, ADR 0085).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceConversionParams {
    pub pitch_semitones: f32,
    pub formant_shift_st: f32,
    pub stereo_width_pct: f32,
    pub mix_pct: f32,
    pub breathiness_pct: f32,
    pub spectral_tilt_db: f32,
}

impl Default for VoiceConversionParams {
    fn default() -> Self {
        Self {
            pitch_semitones: 0.0,
            formant_shift_st: 0.0,
            stereo_width_pct: 100.0,
            mix_pct: 100.0,
            breathiness_pct: 0.0,
            spectral_tilt_db: 0.0,
        }
    }
}
```

`BuiltInVoicePreset::MoeVoice.default_params()` の返却値は以下のとおり定める。

```rust
VoiceConversionParams {
    pitch_semitones: 5.0,
    formant_shift_st: 3.5,
    stereo_width_pct: 100.0,
    mix_pct: 100.0,
    breathiness_pct: 10.0,
    spectral_tilt_db: 1.5,
}
```

### `crates/voxid/src/engine/compiled_graph.rs` と `crates/voxid/src/edit.rs`

`GraphNodeParamKey` へのバリアント追加と、`edit.rs` の非破壊パラメータ更新関数を以下に示す。

```rust
// crates/voxid/src/engine/compiled_graph.rs
pub enum GraphNodeParamKey {
    // ... existing variants ...
    PitchSemitones,
    FormantShiftSt,
    StereoWidthPct,
    MixPct,
    BreathinessPct,
    SpectralTiltDb,
    VoiceTuningMode,
    TargetF0Hz,
    BaselineF0Hz,
    // ...
}

// crates/voxid/src/edit.rs
#[allow(clippy::too_many_arguments)]
pub fn update_voice_profile_params_extended(
    profile: &VoiceProfileConfig,
    mode: Option<VoiceTuningMode>,
    pitch_semitones: Option<f32>,
    formant_shift_st: Option<f32>,
    stereo_width_pct: Option<f32>,
    mix_pct: Option<f32>,
    breathiness_pct: Option<f32>,
    spectral_tilt_db: Option<f32>,
) -> Result<VoiceProfileConfig, EditError>;
```

### `crates/voxid/src/engine/voice_conversion.rs`

`VoiceConversionProcessor` に追加する事前割り当てバッファおよび内部状態を以下に示す。
すべて `VoiceConversionProcessor::new` で一度だけ確保し、`process_block` と `set_param` では一切割り当てを行わない。

```rust
pub struct VoiceConversionProcessor {
    // ... existing fields ...
    yin_decim: usize,
    yin_decim_counter: usize,
    yin_lpf_state: f32,
    voicing_gate: f32,
    prev_frame_energy: f32,
    noise_rng: u32,
    cep_re: Vec<f32>,
    cep_im: Vec<f32>,
    peak_bins: Vec<usize>,
    bin_peak: Vec<usize>,
    peak_out_phase: Vec<f32>,
}
```

## CLI の呼び出しとヘルプ

[crates/voxid-cli/src/profile_cmd.rs](../../crates/voxid-cli/src/profile_cmd.rs) の `voxid profile set` に `--breathiness`（`value_name = "PCT"`）と `--tilt`（`value_name = "DB"`、`allow_hyphen_values = true`）オプションを追加し、`presets` と `set` の出力末尾へ `breath={:.0}%` と `tilt={:+.1}dB` を表示する。

```text
voxid profile set <id> [--mode <MODE>] [--pitch <ST>] [--formant <ST>] [--width <PCT>] [--mix <PCT>] [--breathiness <PCT>] [--tilt <DB>]
voxid profile set my-moe --breathiness 10 --tilt 1.5
voxid profile set my-ikemen --breathiness 0 --tilt -2.0
```

`voxid profile set --help` の出力は次の形式とする。

```text
Update tuning mode and voice conversion parameters of a profile

Usage: voxid profile set [OPTIONS] <ID>

Arguments:
  <ID>  Profile identifier

Options:
      --mode <MODE>          Voice tuning mode [possible values: manual, sampled, live_dynamic]
      --pitch <PITCH>        Pitch shift in semitones (-12.0..=12.0)
      --formant <FORMANT>    Formant shift in semitones (-12.0..=12.0)
      --width <WIDTH>        Stereo width percentage (0.0..=200.0)
      --mix <MIX>            Dry/wet mix percentage (0.0..=100.0)
      --breathiness <PCT>    Breathiness aspiration percentage (0.0..=100.0)
      --tilt <DB>            Spectral tilt in dB (-6.0..=6.0)
  -h, --help                 Print help
```

## 不変条件

- `I1`: `VoiceConversionProcessor::process_block` および `set_param`（`BreathinessPct` と `SpectralTiltDb` を含む）は、44.1 kHz、48 kHz、および 96 kHz のいずれの初期化条件でもヒープ割り当てと解放およびロックを一切行わず、`NaN` と `±inf` を含む入力サンプルおよびパラメータを受けても常に有限値（`is_finite()`）のみを出力する。
- `I2`: `VoiceConversionProcessor` のアルゴリズム遅延（`latency_samples()` と `latency_ms()`）は 44.1 kHz と 48 kHz の双方で `15 ms` 以下であり、2 倍デシメーション YIN 解析は `50.0..=600.0 Hz` の有声定常信号（`2048` サンプル以上入力後）から誤差 `3 Hz` 以内で基本周波数を検出する。
- `I3`: `breathiness_pct` と `spectral_tilt_db` を含まない旧 4 フィールド形式の `VoiceProfileConfig` TOML は `breathiness_pct = 0.0` と `spectral_tilt_db = 0.0` として正常にデシリアライズされ、`VoiceConversionParams::validate()` は有限かつ範囲内（`breathiness_pct` が `[0.0, 100.0]`、`spectral_tilt_db` が `[-6.0, 6.0]`）のみを受理し、`BuiltInVoicePreset::MoeVoice.default_params()` は `pitch_semitones == 5.0`、`formant_shift_st == 3.5`、`breathiness_pct == 10.0`、および `spectral_tilt_db == 1.5` を返す。
- `I4`: 全モード（`Manual`、`Sampled`、`LiveDynamic`）の有声入力では `spectral_tilt_db = +6.0` で `-6.0` 比の高域対低域エネルギー比が増加し `breathiness_pct = 50.0` で `0.0` 比の高域非周期性エネルギーが増加する一方、無声ノイズ入力では `live_voiced_prob` 低下に伴いピッチおよびフォルマントの実効シフト量が抑制され、完全無音入力では `breathiness_pct > 0.0` でも無音を出力する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `VoiceConversion` ノードに `NaN` と `±inf` を含む入力および `BreathinessPct` / `SpectralTiltDb` の `NaN` 更新を与えて `process_block` を反復実行する | ヒープ割り当てと解放が 0 回であり、すべての出力サンプルが有限値となる | `I1` |
| 44.1 kHz および 48 kHz で `50 Hz`（低域イケボ帯域）と `250 Hz` の有声信号を入力する | `latency_ms() <= 15.0` を満たし、`live_f0_hz()` が `50 Hz` 入力に対して `47.0..=53.0 Hz` を返す | `I2` |
| `breathiness_pct` と `spectral_tilt_db` を省いた旧 TOML 文字列、範囲外値（`breathiness_pct = 120.0`、`spectral_tilt_db = -8.0`、または `NaN`）、および `BuiltInVoicePreset::MoeVoice` を検証する | 旧 TOML は `0.0` 補完で通り、範囲外値と `NaN` は `ValidationError::InvalidVoiceConversionParam` を返し、`MoeVoice` は `breathiness_pct == 10.0` と `spectral_tilt_db == 1.5` を返す | `I3` |
| 有声母音様信号、白色雑音（無声子音様信号）、および完全無音に対して `Manual` モード（`pitch_semitones = 5.0`、`breathiness_pct = 50.0`、`spectral_tilt_db = 6.0`）を適用する | 有声入力では非ゼロの変換および高域傾斜と気息成分増加が観測され、無音入力では出力が `0.0` のままとなり、無声入力ではピッチシフト成分が抑制される | `I4` |

## 受けいれ条件

- `A1` (`adr0085_a1_zero_alloc_cepstrum_phase_lock_and_low_yin`): ケプストラムリフタリング包絡推定、垂直位相ロック、および 2 倍デシメーション YIN による低域 `~47 Hz` 追従が、`15 ms` 以下の遅延かつヒープ割り当て 0 回と非有限値サニタイズを満たすことが単体および結合テストで確認される。
- `A2` (`adr0085_a2_all_mode_unvoiced_protect_and_expression_dsp`): 全モード（`Manual`、`Sampled`、`LiveDynamic`）での無声子音保護、ならびに `breathiness_pct` と `spectral_tilt_db` によるスペクトル出力変化（無音時雑音漏れなしを含む）が自動テストで確認される。
- `A3` (`adr0085_a3_toml_backward_compat_and_moe_preset_update`): 旧 4 フィールド TOML の後方互換デシリアライズ、新フィールドのバリデーションとクランプ、および `BuiltInVoicePreset::MoeVoice` の新既定値（`breathiness_pct = 10.0`、`spectral_tilt_db = 1.5`）と既存 `adr0069` 契約の維持が単体テストで確認される。
- `A4` (`adr0085_a4_gui_sliders_bridge_and_cli_set`): GUI の右ペインパネルおよびノードインスペクタにおける `Breathiness` と `Tilt` スライダーの描画と操作、プロファイル切替時の `GuiEngineBridge` 同期、ならびに `voxid profile set --breathiness --tilt` と `voxid profile presets` が結合テストで確認される。

## テスト設計

自動テストは `crates/voxid/tests/adr0085_voice_conversion_dsp.rs`、`crates/voxid-gui/tests/adr0085_gui_vc_expression.rs`、および `crates/voxid-cli/tests/adr0085_cli_vc_expression.rs` に追加し、既存の `adr0038_voice_conversion` および `adr0069` スイートとあわせて全件通過を検証する。

- `adr0085_i1_a1_zero_alloc_dsp_and_nan_inf_guard`（`crates/voxid/tests/adr0085_voice_conversion_dsp.rs`）: `CountingAllocator` 下で 44.1 kHz、48 kHz、および 96 kHz のグラフを作成し、`BreathinessPct`、`SpectralTiltDb`、および `NaN`/`±inf` 入力を与えて `process_block` を連続実行し、割り当て回数 0 回と全出力サンプルの有限性を検証する（`I1`, `A1`）。
- `adr0085_i2_a1_latency_within_15ms_and_low_f0_yin_47hz`（`crates/voxid/tests/adr0085_voice_conversion_dsp.rs`）: 44.1 kHz と 48 kHz で `latency_ms() <= 15.0` を検証し、`50 Hz`、`75 Hz`、および `220 Hz` の合成有声音に対してリアルタイム `live_f0_hz()` と `calibrate_speaker_baseline` が誤差 `3 Hz` 以内で F0 を検出することを検証する（`I2`, `A1`）。
- `adr0085_i3_a3_toml_backward_compat_validation_and_moe_preset`（`crates/voxid/tests/adr0085_voice_conversion_dsp.rs`）: `breathiness_pct` と `spectral_tilt_db` を省略した旧 4 フィールド TOML の読込結果が既定値 `0.0` になること、範囲外値と `NaN` の検証拒否と `clamped()`、および `BuiltInVoicePreset::MoeVoice` の全パラメータと `apply_voice_profile_to_config` 後のプロセッサ反映を検証する（`I3`, `A3`）。
- `adr0085_i4_a2_unvoiced_protect_cepstrum_tilt_and_breathiness`（`crates/voxid/tests/adr0085_voice_conversion_dsp.rs`）: 有声音に対するフォルマントシフト（F1/F2 ピーク追従）および `+5.0` 半音シフトの動作、無声広帯域ノイズ入力時の `voicing_gate` によるシフト抑制、`spectral_tilt_db = +6.0` 対 `-6.0` での高域対低域エネルギー比の変化、`breathiness_pct = 50.0` での有声高域ノイズ付加、および無音入力時の `0.0` 出力を検証する（`I4`, `A2`）。
- `adr0085_i3_a4_gui_vc_sliders_and_profile_sync`（`crates/voxid-gui/tests/adr0085_gui_vc_expression.rs`）: 右ペインおよびインラインインスペクタに `dsp-breathiness_pct-slider` と `dsp-spectral_tilt_db-slider` が描画されてドラッグおよび `+/-`/`Reset` 操作で値が更新されること、`MoeVoice` プリセット適用時に `breathiness_pct == 10.0` と `spectral_tilt_db == 1.5` がノードへ同期されることを検証する（`I3`, `A4`）。
- `adr0085_i3_a4_cli_profile_set_breathiness_and_tilt`（`crates/voxid-cli/tests/adr0085_cli_vc_expression.rs`）: `voxid profile set --breathiness 12 --tilt 1.5` の更新と境界外エラー、ならびに `voxid profile presets` と `voxid profile set --help` の出力を検証する（`I3`, `A4`）。

## トレードオフ

- **ケプストラムリフタリング（2 回 FFT）対 反復型 True Envelope（3〜4 回 FFT）**: Röbel & Rodet の True Envelope は極大包絡の追従精度がさらに高い反面、毎ホップ 3〜4 回の反復 FFT が必要になり、OBS 等との同時配信を想定した CPU 予算を圧迫する懸念がある。Raised-Cosine テーパと F0 適応上限を備えた単発ケプストラムリフタリングは追加 FFT 2 回のみで F1 と F2 のピークを十分に保持でき、CPU 負荷と品質の均衡が最も良い。
- **固定アルゴリズム遅延の維持（デシメーション YIN のみ）対 FFT 長拡大（1024 点化）**: 48 kHz 時の STFT ウィンドウ長を 1024 点へ増やすと周波数分解能（`46.9 Hz/bin`）と低域 F0 検出の双方を向上できるが、アルゴリズム遅延が `21.33 ms` へ倍増して `15 ms` 予算に違反する。YIN 解析経路のみを 2 倍デシメーションすることで音声遅延を `10.67 ms` のまま `47 Hz` 帯までカバーでき、リアルタイム通話と配信の即応性を損なわない。
- **既存 `MoeVoice` への新表現パラメータ適用 対 別プリセット新設**: `MoeVoice` を据え置いて「萌え声 v2」を別プリセットとして増やす案は旧来の音色を完全に残せる一方、利用者がどちらを選ぶべきか迷う。既存の `pitch_semitones = 5.0` と `formant_shift_st = 3.5` を維持したまま穏当な `breathiness_pct = 10.0` と `spectral_tilt_db = 1.5` を重ねることで、既存ユーザーの設定契約を壊さず標準プリセットの完成度を自然に底上げできる。

## 参考文献

- [イケボおよび萌え声向けボイスチェンジャーの DSP 構成と voxid 現行実装との比較調査](../research/2026-12-18-voice-changer-ikemen-moe-dsp-survey.md)
- [ADR 0038: 声変換エンジンとプロファイル管理](0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0046: 右ペインの Voice Conversion パネル独立と左インスペクタの責務分離](0046-right-pane-voice-conversion-panel.md)
- [ADR 0059: オーディオストリームを停止しない音声プロファイル切替](0059-glitch-free-voice-profile-switching.md)
- [ADR 0066: DSP パラメータ行へのインタラクティブスライダーとノードエディタ詳細の整理](0066-dsp-param-row-interactive-sliders.md)
- [ADR 0069: 声変換プリセット「萌え声（Moe Voice）」の追加と非破壊プロファイル導入](0069-voice-profile-moe-preset.md)
- [ADR 0083: 声変換プリセット「イケボ（Ikemen Voice）」の追加と非破壊プロファイル導入](0083-voice-profile-ikemen-preset.md)
