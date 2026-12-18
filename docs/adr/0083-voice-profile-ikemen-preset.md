# ADR 0083: 声変換プリセット「イケボ（Ikemen Voice）」の追加と非破壊プロファイル導入

Status: proposed

## 文脈

[ADR 0069](0069-voice-profile-moe-preset.md) により、voxid はビルトイン声変換プリセットの枠組み `BuiltInVoicePreset` と最初のプリセット「萌え声（`moe-voice`）」を備えている。
しかし、組み込みプリセットは現在「萌え声」の 1 種類のみであり、配信や通話で需要が高い低音方向かつ落ち着いた男性的声質（「イケボ」）をワンクリックまたは CLI から試す手段が存在しない。

[イケボおよび萌え声向けボイスチェンジャーの DSP 構成と voxid 現行実装との比較調査](../research/2026-12-18-voice-changer-ikemen-moe-dsp-survey.md) の 3.3 節は、voxid 向けの推奨プロファイルとして「萌え声（既存 `MoeVoice` 基準）」に加えて、話者の地声に応じた 2 種類のイケボ構成を提案している。
1 つ目は元々声が低い、あるいは中性の話者が声の艶出しと微低下を行う手動モード構成（`Manual`、`pitch_semitones = -2.0`、`formant_shift_st = -2.0`）である。
2 つ目は高めまたは中性の声の話者がキャリブレーションによって目標 F0 へ男声化するサンプリングモード構成（`Sampled`、`target_f0_hz = 110.0`、`pitch_semitones = 0.0`、`formant_shift_st = -2.5`）である。

一方で、同調査が示すケプストラムや True Envelope によるスペクトル包絡の精密化、無声子音保護、YIN 低域追従下限の拡張、`breathiness_pct`、および `spectral_tilt_db` といった中期 DSP 拡張は、[ADR 0085](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md) など独立した DSP 拡張 ADR で段階導入する方が責務の分離に適する。
そのため本 ADR では、既存の 4 パラメータ（`pitch_semitones`、`formant_shift_st`、`stereo_width_pct`、`mix_pct`）と既存の `Sampled` / `target_f0_hz` 基盤および [ADR 0069](0069-voice-profile-moe-preset.md) の非破壊導入基盤のみを用いて、`BuiltInVoicePreset::IkemenVoice`（`id = "ikemen-voice"`、表示名「イケボ」）と `BuiltInVoicePreset::IkemenSampled`（`id = "ikemen-sampled"`、表示名「イケボ (男声化)」）の 2 つを同時に追加する。

## 調査した事項

`main` ブランチ（コミット `735e286`）および `.worktrees/adr-proposals`（提案中の [ADR 0085](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md) を含む）の関連実装と調査文書を確認し、以下の事実を確かめた。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1384-L1436) の `VoiceConversionParams` は `pitch_semitones`（`[-12.0, 12.0]`、既定値 `0.0`）、`formant_shift_st`（`[-12.0, 12.0]`、既定値 `0.0`）、`stereo_width_pct`（`[0.0, 200.0]`、既定値 `100.0`）、および `mix_pct`（`[0.0, 100.0]`、既定値 `100.0`）の 4 項目のみを持ち、`breathiness_pct` や `spectral_tilt_db` は未定義である。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1504-L1582) の `BuiltInVoicePreset` は `MoeVoice` のみを定義し、`BUILT_IN_VOICE_PRESETS` は `&[BuiltInVoicePreset::MoeVoice]` となっている。また、`to_profile_config()` は `target_f0_hz: None`（[L1577](../../crates/voxid/src/config.rs#L1577)）を固定で設定しており、プリセット固有の `target_f0_hz` を返すメソッドは未定義である。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1942-L1970) の `VoxidConfig::default()` は `active_profile = None` を初期値とし、[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L272-L300) の `list_profiles` は `profiles/*.toml` を `id` の昇順で返却する。
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L1268-L1314) の `apply_voice_profile_to_config` は `VoiceConversion` ノードへ `voice_tuning_mode` と 4 パラメータに加えて `target_f0_hz`（設定時）と `baseline_f0_hz`（設定時）を書き込む。また [L1334-L1348](../../crates/voxid/src/edit.rs#L1334-L1348) の `create_voice_profile_from_preset` は任意の `BuiltInVoicePreset` から `VoiceProfileConfig` を生成し、[L1395-L1407](../../crates/voxid/src/edit.rs#L1395-L1407) の `set_voice_profile_baseline` は第 3 引数が `None` のときにプロファイル側の既存 `target_f0_hz` を保持したまま `baseline` を更新する。
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L14-L19) および [L294-L327](../../crates/voxid/src/engine/voice_conversion.rs#L294-L327) の `recompute_effective_params` は、`VoiceTuningMode::Sampled` において `baseline_f0_hz > 0.0` かつ `target_f0_hz > 0.0` のとき `12.0 * (target_f0_hz / baseline_f0_hz).log2()` を `pitch_semitones` へ加算し、未キャリブレーション時（`baseline_f0_hz == 0.0`）は補正量を `0.0` に保つ。加えて [L450-L485](../../crates/voxid/src/engine/voice_conversion.rs#L450-L485) の 13 ビン移動平均（約 1,219 Hz 幅）および [L655-L659](../../crates/voxid/src/engine/voice_conversion.rs#L655-L659) の YIN 低域限界（48 kHz 時約 `93.9 Hz`）が現行の DSP 特性となっている。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L168-L311) の `GuiEngineBridge::startup` と `GuiEngineBridge::new_wasm` は起動時にプリセット TOML を自動生成しない。また [L2611-L2650](../../crates/voxid-gui/src/bridge.rs#L2611-L2650) の `ensure_preset_profile` と `activate_preset_profile` は任意の `BuiltInVoicePreset` を非破壊で作成し、`switch_profile`（[L2730-L2820](../../crates/voxid-gui/src/bridge.rs#L2730-L2820)）経由で `TargetF0Hz` を含むノードパラメータを同期し、`calibrate_voice_profile`（[L2867](../../crates/voxid-gui/src/bridge.rs#L2867)）は `set_voice_profile_baseline(..., None)` で既存 `target_f0_hz` を保持する。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8890-L8937) の `render_right_pane` 内 `right-pane-profile-presets` 行は `BUILT_IN_VOICE_PRESETS` を反復し、幅 `280 px`（[L9178](../../crates/voxid-gui/src/app.rs#L9178)）の右ペイン上で `.flex().flex_wrap().items_center().gap_1()` により要素 ID `prof-preset-{preset_id}` のボタンを描画する（未作成時は `IconKind::Plus` 付きの `small_toggle_with_icon` で `activate_preset_profile`、既存時は `small_toggle` で `switch_profile` を呼ぶ）。また非アクティブ行には `prof-del-{id}`（[L9091-L9107](../../crates/voxid-gui/src/app.rs#L9091-L9107)）を表示する。
- [crates/voxid-cli/src/profile_cmd.rs](../../crates/voxid-cli/src/profile_cmd.rs#L36-L47) の `PresetArg` は `MoeVoice`（`moe-voice`）のみを持ち、`voxid profile presets`（[L136-L151](../../crates/voxid-cli/src/profile_cmd.rs#L136-L151)）は `BUILT_IN_VOICE_PRESETS` を反復して `id`、`display_name`、`default_mode`、および 4 パラメータを表示する（`target_f0_hz` は未出力）。
- [crates/voxid/tests/adr0069_moe_preset.rs](../../crates/voxid/tests/adr0069_moe_preset.rs#L79) は `assert_eq!(BUILT_IN_VOICE_PRESETS, &[BuiltInVoicePreset::MoeVoice]);` として要素数 1 の厳密一致を検証しており、プリセット追加時に包含検証へ更新する必要がある。

## 実装すること

本 ADR では、調査レポート 3.3 節の残り 2 つの推奨構成（「イケボ」と「イケボ (男声化)」）を既存の 4 パラメータおよび `Sampled` 基盤で提供するため、以下の 4 点を実装する。

### 1. ビルトイン声変換プリセット `IkemenVoice` と `IkemenSampled` の定義

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `BuiltInVoicePreset` にバリアント `IkemenVoice` と `IkemenSampled` を追加し、`BUILT_IN_VOICE_PRESETS` を `&[BuiltInVoicePreset::MoeVoice, BuiltInVoicePreset::IkemenVoice, BuiltInVoicePreset::IkemenSampled]` へ拡張する。
`BuiltInVoicePreset::parse` は `IkemenVoice` に対して `"ikemen-voice"`、`"ikemen_voice"`、および `"ikemen"` を、また `IkemenSampled` に対して `"ikemen-sampled"` および `"ikemen_sampled"` をそれぞれ大文字小文字を区別せず受け付ける。
さらに `BuiltInVoicePreset::default_target_f0_hz(self) -> Option<f32>` を追加し、`to_profile_config()` が `target_f0_hz: self.default_target_f0_hz()` を設定するように改める。

追加する 2 つのプリセットの初期パラメータは次の表のとおり定める。

| 項目 | `IkemenVoice` の値 | `IkemenSampled` の値 | 設定の根拠 |
| --- | --- | --- | --- |
| `id` | `"ikemen-voice"` | `"ikemen-sampled"` | `is_valid_profile_id` を満たす固定識別子（`profiles/<id>.toml`） |
| `name` | `"イケボ"` | `"イケボ (男声化)"` | 幅 `280 px` の右ペインで用途を区別でき、`Rename` や `Del` ボタンと並んでも判読できる日本語表示名 |
| `description` | `Some("Ikemen Voice: deep low-pitch and formant-shifted voice preset")` | `Some("Ikemen Sampled: target-F0 calibrated male-shift voice preset")` | `MoeVoice` と対を成す英語説明文であり、`voxid profile show` での用途判別を助ける値 |
| `mode` | `VoiceTuningMode::Manual` | `VoiceTuningMode::Sampled` | `IkemenVoice` は即時手動変換向け、`IkemenSampled` は話者キャリブレーションによる目標 F0 追従向け |
| `pitch_semitones` | `-2.0` | `0.0` | `IkemenVoice` は控えめな `-2.0` 半音低下、`IkemenSampled` は `target_f0_hz` との二重加算を防ぐため基準値 `0.0` |
| `formant_shift_st` | `-2.0` | `-2.5` | 男声の艶出しは `-2.0` 半音、高めまたは中性声からの男声化は声道長をより長く見せる `-2.5` 半音 |
| `stereo_width_pct` | `100.0` | `100.0` | `[0.0, 200.0]` の既定値であり、モノラルマイク入力や配信音声のセンター定位を崩さない値 |
| `mix_pct` | `100.0` | `100.0` | `[0.0, 100.0]` の上限であり、原音との混合による二重声やコーラス感を防ぐ完全ウェット値 |
| `target_f0_hz` | `None` | `Some(110.0)` | 調査レポート 3.3 節の推奨目標帯域（`105.0–115.0 Hz`）の中央値である `110.0 Hz` |

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) の `create_voice_profile_from_preset` は変更せずそのまま再利用し、両バリアントに対しても `id_override` と `name_override` を検証付きで適用できるようにする。
また、[crates/voxid/tests/adr0069_moe_preset.rs](../../crates/voxid/tests/adr0069_moe_preset.rs) の 79 行目にある `BUILT_IN_VOICE_PRESETS` の厳密一致アサーションは、`BUILT_IN_VOICE_PRESETS.contains(&BuiltInVoicePreset::MoeVoice)` の包含検証へ更新する。

### 2. 起動時非破壊ルール、GUI ワンクリック導入、およびキャリブレーション連携

[ADR 0069](0069-voice-profile-moe-preset.md) と同じく、`GuiEngineBridge::startup`、`GuiEngineBridge::new_wasm`、および `VoxidApp` の初期化は起動時に `profiles/ikemen-voice.toml` と `profiles/ikemen-sampled.toml` のいずれも自動生成せず、`VoxidConfig::active_profile` や既存プロファイルの並び順を変更しない。
これにより、`"ikemen-sampled"` や `"ikemen-voice"` が既存の `"p1"` や `"warm"` より辞書順で前に割り込んでトップバーの `profile-cycle` ボタンの既定選択先を変えることを防ぐ。

GUI 右ペインの `right-pane-profile-presets` 行は既に `BUILT_IN_VOICE_PRESETS` を反復して `flex_wrap()` で折り返し描画するため、`IkemenVoice` と `IkemenSampled` の追加により `prof-preset-ikemen-voice`（`"イケボ"`）および `prof-preset-ikemen-sampled`（`"イケボ (男声化)"`）ボタンが自動で描画される。
対象プロファイルが存在しないときは `IconKind::Plus` アイコン付きのボタンが表示され、クリック時に `activate_preset_profile` を実行して `profiles/<id>.toml` を原子的に保存し、`active_profile` を切り替えてグラフ内の `VoiceConversion` ノードへ初期パラメータ（`ikemen-sampled` では `target_f0_hz = 110.0` を含む）を反映する。
既にプロファイルが存在するときは通常トグルとして表示され、クリック時は `switch_profile` のみを呼んでディスク上の既存カスタマイズ内容や取得済み `baseline` を保護する。

また、`ikemen-sampled` は導入直後（`baseline = None`）ではピッチ補正が `0.0`（`effective_params().pitch_semitones == 0.0`）のまま安全に動作し、利用者が右ペインまたはインラインインスペクタの `Calibrate 3s` を実行すると `set_voice_profile_baseline(..., None)` によって `target_f0_hz = Some(110.0)` を維持したまま話者 `baseline` が保存され、話者固有のピッチ補正が有効になる。
利用者が別プロファイルへ切り替えた後に `prof-del-ikemen-voice` または `prof-del-ikemen-sampled` で削除した場合は一覧から消えてボタンが `IconKind::Plus` 付きへ戻り、再クリックで初期値が復元される。

### 3. CLI でのプリセット一覧表示と作成対応

[crates/voxid-cli/src/profile_cmd.rs](../../crates/voxid-cli/src/profile_cmd.rs) の `PresetArg` 列挙型に `#[value(name = "ikemen-voice")] IkemenVoice` と `#[value(name = "ikemen-sampled")] IkemenSampled` を追加し、`From<PresetArg> for BuiltInVoicePreset` で対応するバリアントへ変換する。
あわせて `ProfileCommand::Presets` では、`preset.default_target_f0_hz()` が `Some(f0)` の場合に限り出力行末尾へ `\ttarget_f0={f0:.1}Hz` を追記し、`moe-voice` および `ikemen-voice` の既存出力形式を保ちつつ `ikemen-sampled` の `target_f0=110.0Hz` を明示する。
`voxid profile create --preset ikemen-voice` および `voxid profile create --preset ikemen-sampled` は `id` 省略時にそれぞれ `profiles/ikemen-voice.toml` と `profiles/ikemen-sampled.toml` を作成し、別名作成、重複作成時の `FsError::ProfileAlreadyExists` 返却、および不正 ID 拒否も `moe-voice` と同一経路で動作する。

### 4. 仕様書への反映

本 ADR の実装時は [docs/specifications.md](../specifications.md) を更新し、ビルトイン声変換プリセットおよび GUI `right-pane-profile-presets` の一覧に `BuiltInVoicePreset::IkemenVoice`（`ikemen-voice`、表示名「イケボ」、ボタン `prof-preset-ikemen-voice`）と `BuiltInVoicePreset::IkemenSampled`（`ikemen-sampled`、表示名「イケボ (男声化)」、ボタン `prof-preset-ikemen-sampled`）を追記する。

## 実装しないこと

[イケボおよび萌え声向けボイスチェンジャーの DSP 構成と voxid 現行実装との比較調査](../research/2026-12-18-voice-changer-ikemen-moe-dsp-survey.md) で特定した以下の中期 DSP 拡張は本 ADR のスコープ外とし、[ADR 0085](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md) をはじめとする後続の独立した ADR で段階導入する。

- 13 ビン固定移動平均を置き換えるケプストラム・リフタリングまたは軽量 True Envelope によるスペクトル包絡推定の精密化。
- `Manual` と `Sampled` を含む全モード共通の無声子音保護（`unvoiced_protect`）およびピーク位相ロックの導入。
- `YIN` ウィンドウ長の拡大または 2 倍デシメーションによる 48 kHz 時の低域 F0 探索下限（現行約 `93.9 Hz`）の拡張。
- `VoiceConversionParams`、`GraphNodeParamKey`、および `VoiceConversionProcessor` への `breathiness_pct`、チェスト倍音付加、および `spectral_tilt_db`（または `warmth_pct`）等の新規 DSP パラメータ追加。
- `GraphNodeKind::Equalizer` の可変多バンド化および `VoiceProfileConfig::stages` のグラフ連動。

また、[ADR 0069](0069-voice-profile-moe-preset.md) と同じく以下も実装しない。

- 起動時（`GuiEngineBridge::startup`、`GuiEngineBridge::new_wasm`、および `VoxidApp` 初期化）における `profiles/ikemen-voice.toml` と `profiles/ikemen-sampled.toml` の自動生成および `VoxidConfig::active_profile` の自動変更。
- 既存の `profiles/ikemen-voice.toml` および `profiles/ikemen-sampled.toml` を確認なしで初期値へ強制リセットする上書き機能。

## 型とデータ構造

### `crates/voxid/src/config.rs`

`BuiltInVoicePreset` と `BUILT_IN_VOICE_PRESETS` を以下のとおり拡張する。

```rust
/// Built-in voice conversion preset catalog (ADR 0069, ADR 0083).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltInVoicePreset {
    /// Bright high-pitch and formant-shifted vocal preset ("萌え声").
    MoeVoice,
    /// Deep low-pitch and formant-shifted vocal preset ("イケボ").
    IkemenVoice,
    /// Target-F0 calibrated male-shift vocal preset ("イケボ (男声化)").
    IkemenSampled,
}

/// All built-in voice conversion presets exposed to GUI and CLI (ADR 0069, ADR 0083).
pub const BUILT_IN_VOICE_PRESETS: &[BuiltInVoicePreset] = &[
    BuiltInVoicePreset::MoeVoice,
    BuiltInVoicePreset::IkemenVoice,
    BuiltInVoicePreset::IkemenSampled,
];
```

`BuiltInVoicePreset` に `default_target_f0_hz(self) -> Option<f32>` を追加し、`to_profile_config()` で `target_f0_hz: self.default_target_f0_hz()` を設定する。
追加する 2 バリアントの各メソッド返却値は次のとおり定める。

- `Self::IkemenVoice`: `parse` は `"ikemen-voice" | "ikemen_voice" | "ikemen"`、`id` は `"ikemen-voice"`、`display_name` は `"イケボ"`、`description` は `"Ikemen Voice: deep low-pitch and formant-shifted voice preset"`、`default_mode` は `VoiceTuningMode::Manual`、`default_target_f0_hz` は `None`、`default_params` は `VoiceConversionParams { pitch_semitones: -2.0, formant_shift_st: -2.0, stereo_width_pct: 100.0, mix_pct: 100.0 }`
- `Self::IkemenSampled`: `parse` は `"ikemen-sampled" | "ikemen_sampled"`、`id` は `"ikemen-sampled"`、`display_name` は `"イケボ (男声化)"`、`description` は `"Ikemen Sampled: target-F0 calibrated male-shift voice preset"`、`default_mode` は `VoiceTuningMode::Sampled`、`default_target_f0_hz` は `Some(110.0)`、`default_params` は `VoiceConversionParams { pitch_semitones: 0.0, formant_shift_st: -2.5, stereo_width_pct: 100.0, mix_pct: 100.0 }`

### `crates/voxid-cli/src/profile_cmd.rs`

CLI 引数用の `PresetArg` を以下のとおり拡張する。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PresetArg {
    #[value(name = "moe-voice")]
    MoeVoice,
    #[value(name = "ikemen-voice")]
    IkemenVoice,
    #[value(name = "ikemen-sampled")]
    IkemenSampled,
}

impl From<PresetArg> for BuiltInVoicePreset {
    fn from(value: PresetArg) -> Self {
        match value {
            PresetArg::MoeVoice => Self::MoeVoice,
            PresetArg::IkemenVoice => Self::IkemenVoice,
            PresetArg::IkemenSampled => Self::IkemenSampled,
        }
    }
}
```

## CLI の呼び出しとヘルプ

[crates/voxid-cli/src/profile_cmd.rs](../../crates/voxid-cli/src/profile_cmd.rs) の `--preset` 引数に `ikemen-voice` と `ikemen-sampled` を追加する。

```text
voxid profile presets
voxid profile create --preset ikemen-voice
voxid profile create --preset ikemen-sampled
voxid profile create custom-ikemen --preset ikemen-sampled --name "My Ikemen"
voxid profile use ikemen-sampled
```

`voxid profile create --help` の出力は次の形式とする。

```text
Create a new plain-text voice profile

Usage: voxid profile create [OPTIONS] [ID]

Arguments:
  [ID]  Profile identifier (optional when --preset is specified)

Options:
      --name <NAME>      Human-readable profile name
      --mode <MODE>      Initial tuning mode [possible values: manual, sampled, live_dynamic]
      --preset <PRESET>  Built-in preset identifier [possible values: moe-voice, ikemen-voice, ikemen-sampled]
  -h, --help             Print help
```

## 不変条件

- `I1`: `BuiltInVoicePreset::IkemenVoice.to_profile_config()` は `id == "ikemen-voice"`、`name == "イケボ"`、`mode == VoiceTuningMode::Manual`、`pitch_semitones == -2.0`、`formant_shift_st == -2.0`、`stereo_width_pct == 100.0`、`mix_pct == 100.0`、`target_f0_hz == None` を返し、`BuiltInVoicePreset::IkemenSampled.to_profile_config()` は `id == "ikemen-sampled"`、`name == "イケボ (男声化)"`、`mode == VoiceTuningMode::Sampled`、`pitch_semitones == 0.0`、`formant_shift_st == -2.5`、`stereo_width_pct == 100.0`、`mix_pct == 100.0`、`target_f0_hz == Some(110.0)` を返し、双方が `VoiceProfileConfig::validate()` および `to_toml_string()` と `from_toml_str()` の往復一致を満たし、かつ `BUILT_IN_VOICE_PRESETS` が `MoeVoice`、`IkemenVoice`、および `IkemenSampled` の 3 要素を含む。
- `I2`: `GuiEngineBridge::startup`、`GuiEngineBridge::new_wasm`、および `VoxidApp` の初期化は `profiles/ikemen-voice.toml` と `profiles/ikemen-sampled.toml` のいずれも自動作成せず、`VoxidConfig::active_profile` と既存 `profiles/*.toml` の内容および並び順を変更せず、また既存ファイルが存在する状態での `ensure_preset_profile` と `prof-preset-ikemen-voice` / `prof-preset-ikemen-sampled` クリックも既存ファイルの内容を上書きしない。
- `I3`: 対象プリセットが存在しない設定ディレクトリ（空ディレクトリまたは他のプロファイルが存在するディレクトリ）で GUI の `prof-preset-ikemen-voice` もしくは `prof-preset-ikemen-sampled` または CLI の `voxid profile create --preset <ikemen-voice|ikemen-sampled>` を実行すると対応する `profiles/<id>.toml` が原子的に保存され、切り替え後（`activate_preset_profile` または `voxid profile use <id>`）は `active_profile == Some(id)` かつグラフ内 `VoiceConversion` ノードと `VoiceConversionProcessor::from_params` が各規定値（`ikemen-sampled` では `target_f0_hz == 110.0`、キャリブレーション前は `effective_params.pitch_semitones == 0.0`、`baseline` 付与時は `target_f0_hz = 110.0` 保持で F0 補正算出）を反映し、削除後も同一手順で再作成できる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `IkemenVoice` と `IkemenSampled` の `to_profile_config()` に対して `validate()` と TOML 往復を実行する | 検証が通り、デシリアライズ結果が元の `VoiceProfileConfig`（`target_f0_hz = None` および `Some(110.0)` を含む）と一致する | `I1` |
| `IkemenSampled` へ `baseline`（`f0_median_hz = 220.0`）を `set_voice_profile_baseline(..., None)` で付与して `VoiceConversionProcessor::from_params` へ渡す | `target_f0_hz = Some(110.0)` が保持され、`effective_params().pitch_semitones` が `-12.0`、`formant_shift_st` が `-2.5` になる | `I1, I3` |
| 空の `profiles/` ディレクトリかつ `active_profile = None` で `GuiEngineBridge::startup` と `VoxidApp` を起動する | `profiles/ikemen-voice.toml` と `profiles/ikemen-sampled.toml` は作成されず、`profiles()` は空かつ `active_profile` は `None` のままとなる | `I2` |
| `p1` と `p2` のみが存在し `active_profile = None` の状態で起動して `profile-cycle` を 1 回クリックする | `active_profile` が `"p1"` になり、`ikemen-sampled` や `ikemen-voice` が先頭へ割り込むことはない | `I2` |
| `pitch_semitones = -3.5` へ変更済みの `profiles/ikemen-voice.toml` または `target_f0_hz = 105.0` へ変更済みの `profiles/ikemen-sampled.toml` がある状態で対応プリセットをクリックする | ディスク上のカスタマイズ値が上書きされず保持され、`active_profile` が対象プロファイルになる | `I2` |
| `warm` のみが存在する設定ディレクトリで `prof-preset-ikemen-voice` と `prof-preset-ikemen-sampled` を順に導入し、別プロファイルへ戻して削除後に再びクリックする | 初回クリックで各 TOML が作成されてアクティブになり、削除後の再クリックで各初期値が復元される | `I3` |
| `voxid profile create --preset ikemen-sampled`、重複実行、不正 ID `voxid profile create ../bad --preset ikemen-sampled`、および `voxid profile create` を実行する | 1 番目は `profiles/ikemen-sampled.toml` を作成し、2 番目の重複作成、3 番目の不正 ID、および 4 番目の引数不足はいずれもエラーを返してファイルを書き込まない | `I1, I3` |

## 受けいれ条件

- `A1` (`adr0083_a1_ikemen_preset_spec_and_toml_roundtrip`): `BuiltInVoicePreset::IkemenVoice`、`BuiltInVoicePreset::IkemenSampled`、および `create_voice_profile_from_preset` が規定の初期パラメータと `target_f0_hz` を返し、`BUILT_IN_VOICE_PRESETS` に `MoeVoice`、`IkemenVoice`、および `IkemenSampled` が含まれ、`VoiceProfileConfig::validate()`、TOML 往復、ならびに `VoiceConversionProcessor::from_params` 適用（`Sampled` 補正を含む）を満たすことが単体テストで確認される。
- `A2` (`adr0083_a2_startup_preserves_existing_profiles_and_cycle_order`): 空環境および既存プロファイル環境での起動時に `ikemen-voice.toml` と `ikemen-sampled.toml` が自動作成されず、既存の `adr0038_a4_gpui_inspector_and_profile_cycle` を含む起動時テストとカスタマイズ済み各 TOML が維持されることが結合テストで確認される。
- `A3` (`adr0083_a3_gui_one_click_restore_and_cli_preset_create`): GUI の `prof-preset-ikemen-voice` と `prof-preset-ikemen-sampled` による既存環境への追加、削除後の復元、およびノード反映に加えて、CLI の `voxid profile presets`、`voxid profile create --preset ikemen-voice`、および `voxid profile create --preset ikemen-sampled` の動作が自動テストで確認される。

## テスト設計

自動テストは `crates/voxid/tests/adr0083_ikemen_preset.rs`、`crates/voxid-gui/tests/adr0083_gui_ikemen_preset.rs`、および `crates/voxid-cli/tests/adr0083_cli_ikemen_preset.rs` に追加し、既存の `adr0038_gui_voice_profiles` および `adr0069` スイートとあわせて検証する。

- `adr0083_i1_a1_ikemen_preset_validation_toml_roundtrip_and_dsp_apply`（`crates/voxid/tests/adr0083_ikemen_preset.rs`）: `BUILT_IN_VOICE_PRESETS` が `MoeVoice`、`IkemenVoice`、および `IkemenSampled` の 3 つを含むこと、`BuiltInVoicePreset::parse` の各別名受理、`IkemenVoice` と `IkemenSampled` の全フィールド（`target_f0_hz = None` と `Some(110.0)`）、`validate()`、TOML 往復、ならびに `apply_voice_profile_to_config` 後の `VoiceConversionProcessor::from_params` が `IkemenVoice` で `-2.0` / `-2.0`、`IkemenSampled` でキャリブレーション前 `0.0` / `-2.5`、および `set_voice_profile_baseline`（`220.0 Hz`）後に `target_f0_hz == Some(110.0)` 保持かつ `effective_params().pitch_semitones == -12.0` となることを検証する（`I1`, `A1`）。
- `adr0083_i2_a2_startup_non_destructive_and_custom_ikemen_preserved`（`crates/voxid-gui/tests/adr0083_gui_ikemen_preset.rs`）: 空ディレクトリと `p1` および `p2` を配置済みのディレクトリでの `GuiEngineBridge::startup` と `VoxidApp` 起動が `ikemen-voice.toml` と `ikemen-sampled.toml` のいずれも自動生成せず `profile-cycle` が `"p1"` を選ぶこと、ならびに変更済み `ikemen-voice.toml`（`pitch_semitones = -3.5`）および `ikemen-sampled.toml`（`target_f0_hz = 105.0`）に対する `ensure_preset_profile` と GUI クリックが既存内容を上書きしないことを検証する（`I2`, `A2`）。
- `adr0083_i3_a3_gui_one_click_add_switch_delete_and_restore`（`crates/voxid-gui/tests/adr0083_gui_ikemen_preset.rs`）: `warm` が存在する設定ディレクトリで `VoxidApp` を起動し、右ペインで `prof-preset-moe-voice`、`prof-preset-ikemen-voice`、および `prof-preset-ikemen-sampled` の `debug_bounds` が重ならずに共存表示されること、`prof-preset-ikemen-voice` と `prof-preset-ikemen-sampled` のクリックで各 TOML 作成、`active_profile` 更新、および `VoiceConversion` ノードパラメータ同期（`target_f0_hz = 110.0` を含む）が行われること、`warm` へ戻して `prof-del-ikemen-voice` と `prof-del-ikemen-sampled` で削除した後に再クリックで双方を復元できることを検証する（`I3`, `A3`）。
- `adr0083_i1_i3_a3_cli_profile_presets_and_create_from_preset`（`crates/voxid-cli/tests/adr0083_cli_ikemen_preset.rs`）: `voxid profile presets` が `ikemen-voice`（`-2.0st`）および `ikemen-sampled`（`mode=sampled`、`formant=-2.5st`、`target_f0=110.0Hz`）を表示すること、`voxid profile create --preset ikemen-voice`、`voxid profile create --preset ikemen-sampled`、`voxid profile create custom-ikemen --preset ikemen-sampled --name "My Ikemen"`、重複作成エラー、および不正 ID 拒否を検証する（`I1`, `I3`, `A3`）。

## トレードオフ

- **既存 4 パラメータおよび `Sampled` 基盤での先行導入 対 中期 DSP 拡張との一括導入**: スペクトル包絡のケプストラム化、無声子音保護、`YIN` 下限拡張、`breathiness_pct`、および `spectral_tilt_db` をすべて同時に抱え込むと検証範囲が広がる。既存の 4 パラメータと `Sampled` / `target_f0_hz` 基盤のみで「イケボ」と「イケボ (男声化)」を先に提供することで [ADR 0038](0038-voice-conversion-engine-and-profile-management.md) と [ADR 0059](0059-glitch-free-voice-profile-switching.md) の契約を壊さず即座に利用でき、DSP 品質向上は [ADR 0085](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md) で既存プリセットへそのまま重ねられる。
- **`Manual` 版と `Sampled` 版の 2 プリセット併設 対 単一プリセットのみ**: 地声が既に低い話者にとって強制的な `110 Hz` 追従は不要であり、逆に高い地声の話者にとって固定 `-2.0` 半音だけでは男声域へ届きにくい。`IkemenVoice`（`Manual` `-2.0` / `-2.0`）と `IkemenSampled`（`Sampled` `target_f0_hz = 110.0` / `formant = -2.5`）の双方をワンクリック選択肢として並べることで、キャリブレーションの有無に応じた最適な出発点を迷わず選べる。
- **起動時非生成と明示的ワンクリック導入 対 起動時の自動マージ生成**: 起動時に `profiles/ikemen-voice.toml` や `profiles/ikemen-sampled.toml` を自動生成すると既存ユーザーの辞書順プロファイル先頭に割り込み、`profile-cycle` や既存テストの決定性を壊す。明示的な `prof-preset-ikemen-voice` と `prof-preset-ikemen-sampled` ボタンおよび CLI `--preset` オプションに限定することで非破壊性を保てる。

## 参考文献

- [ADR 0016: UI Empty State の設計原則](0016-ui-empty-state-design-principle.md)
- [ADR 0038: 声変換エンジンとプロファイル管理](0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0046: 右ペインの Voice Conversion パネル独立と左インスペクタの責務分離](0046-right-pane-voice-conversion-panel.md)
- [ADR 0059: オーディオストリームを停止しない音声プロファイル切替](0059-glitch-free-voice-profile-switching.md)
- [ADR 0069: 声変換プリセット「萌え声（Moe Voice）」の追加と非破壊プロファイル導入](0069-voice-profile-moe-preset.md)
- [ADR 0085: 声変換 DSP 品質の拡張と萌え声およびイケボ向けチューニング](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)
- [イケボおよび萌え声向けボイスチェンジャーの DSP 構成と voxid 現行実装との比較調査](../research/2026-12-18-voice-changer-ikemen-moe-dsp-survey.md)
