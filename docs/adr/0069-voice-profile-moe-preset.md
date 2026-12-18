# ADR 0069: 声変換プリセット「萌え声（Moe Voice）」の追加と非破壊プロファイル導入

Status: superseded [{"part":"実装しないこと / 1. ビルトイン声変換プリセット「萌え声」の定義","by":["docs/adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md"],"kind":"replace","note":"MoeVoice の default_params と表現パラメータを更新"}]

## 文脈

[ADR 0038](0038-voice-conversion-engine-and-profile-management.md) により、voxid は `VoiceProfileConfig` と `profiles/<id>.toml` を用いた複数声プロファイル管理を備えている。
しかし、現在の voxid には組み込みの声変換プリセットが一つも存在しない。
そのため、利用者が「萌え声」のような典型的な変換設定を試したい場合でも、空のプロファイルを作成してピッチやフォルマントを毎回手動で調整する必要がある。

一方で、組み込みプリセットをアプリ起動時に設定ディレクトリへ無条件で書き出す設計には既存の起動時動作を壊す危険がある。
既存の `VoxidConfig::default()` は `active_profile = None` であり、プロファイル一覧は ID の辞書順で並ぶため、起動時に `moe-voice.toml` を自動生成すると既存ユーザーの先頭プロファイル順や既存のテスト前提が崩れる。
そこで本 ADR では、`moe-voice`（表示名「萌え声」）の純粋なプリセット定義を追加しつつ、起動時の既存設定やテストを壊さずにワンクリックと CLI から追加および復元できる仕組みを定める。

## 調査した事項

`.worktrees/adr-proposals`（コミット `2e37d03`）の関連実装および既存 ADR を調査し、以下の事実を確認した。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L897-L950) の `VoiceConversionParams` は `pitch_semitones`（`[-12.0, 12.0]`、既定値 `0.0`）、`formant_shift_st`（`[-12.0, 12.0]`、既定値 `0.0`）、`stereo_width_pct`（`[0.0, 200.0]`、既定値 `100.0`）、および `mix_pct`（`[0.0, 100.0]`、既定値 `100.0`）の 4 項目のみを定義しており、ブレシネス（breathiness）を表すフィールドは存在しない。
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L28-L74) の `VoiceConversionProcessor` もこれら 4 パラメータと F0、およびフォルマント包絡シフトのみを処理しており、気息雑音の合成や混合を行う DSP 経路は持たない。
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L294-L327) の `recompute_effective_params` は、`VoiceTuningMode::Manual` では `params` をそのまま適用し、`Sampled` では `target_f0_hz` と `baseline_f0_hz` が共に正値のとき `12.0 * (target_f0_hz / baseline_f0_hz).log2()` を `params.pitch_semitones` に加算する。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L987-L1013) の `VoiceProfileConfig` と `is_valid_profile_id` は、空でなく先頭が `.` でない ASCII 英数字と `-`、`_`、`.` から成る ID を受け入れ、[L1379](../../crates/voxid/src/config.rs#L1379) の `VoxidConfig::default()` は `active_profile` を `None` に初期化している。
- [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L272-L337) の `list_profiles` は `profiles/*.toml` を ID の昇順で返却し、`delete_profile` は `active_profile` と一致しない非アクティブなプロファイルのみ削除を許可する。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L152-L283) の `GuiEngineBridge::startup` と `GuiEngineBridge::new_wasm` は、既存ファイルをそのまま読み込むか空の一覧で初期化しており、起動時にプリセット TOML を自動生成しない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1162-L1179) の `cycle_profile` は `active_profile` が `None` のときに `profiles()` の先頭要素（インデックス `0`）を選択し、[L7058-L7332](../../crates/voxid-gui/src/app.rs#L7058-L7332) の `render_right_pane` は `Voice Profiles` ヘッダと `+ New` ボタン（`prof-add-btn`）のみを描画している。
- [crates/voxid-gui/tests/adr0038_gui_voice_profiles.rs](../../crates/voxid-gui/tests/adr0038_gui_voice_profiles.rs#L267-L335) の `adr0038_a4_gpui_inspector_and_profile_cycle` は、事前に `p1` と `p2` のみを配置し、`active_profile = None` の状態で `profile-cycle` を押下した際に `"p1"` が選択されることを検証している。
- [crates/voxid-cli/src/profile_cmd.rs](../../crates/voxid-cli/src/profile_cmd.rs#L33-L97) の `ProfileCommand` は `list`、`show`、`create`、`use`、`set`、`calibrate`、`delete` の 7 サブコマンドを持ち、プリセット一覧やプリセットからの作成オプションは未定義である。

## 実装すること

本 ADR では、ビルトイン声変換プリセットのカタログ定義、既存環境を壊さない永続化ルール、GUI ワンクリック追加と復元操作、および CLI プリセット対応の 4 点を実装する。

### 1. ビルトイン声変換プリセット「萌え声」の定義

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) にビルトインプリセットを表す列挙型 `BuiltInVoicePreset` と定数カタログ `BUILT_IN_VOICE_PRESETS` を追加し、最初のプリセットとして `BuiltInVoicePreset::MoeVoice` を定義する。
`BuiltInVoicePreset::to_profile_config()` は `BuiltInVoicePreset::MoeVoice` を `VoiceProfileConfig` へ変換し、既存の設定検証（`VoiceProfileConfig::validate()`）および [ADR 0038](0038-voice-conversion-engine-and-profile-management.md) の TOML 形式にそのまま適合する値を返す。

「萌え声」プリセットの初期パラメータは次の表のとおり定める。

| 項目 | 値 | 設定の根拠 |
| --- | --- | --- |
| `id` | `"moe-voice"` | `is_valid_profile_id` を満たす固定識別子（`profiles/moe-voice.toml`） |
| `name` | `"萌え声"` | 幅 `280 px` の右ペインで `Rename` と `Del` ボタンと並んでも省略されにくい日本語表示名 |
| `description` | `Some("Moe Voice: bright high-pitch and formant-shifted voice preset")` | 英語検索や `voxid profile show` での用途判別を助ける説明文 |
| `mode` | `VoiceTuningMode::Manual` | キャリブレーション未実施でも切り替え直後から即時に変換が効く既定モード |
| `pitch_semitones` | `5.0` | `[-12.0, 12.0]` の範囲内で、明瞭な高音化と位相ボコーダ破綻の抑制を両立する `+5.0` 半音 |
| `formant_shift_st` | `3.5` | `[-12.0, 12.0]` の範囲内で、ピッチ上昇に合わせて声道長を短く響かせる `+3.5` 半音 |
| `stereo_width_pct` | `100.0` | `[0.0, 200.0]` の既定値であり、モノラルマイク入力や配信音声のセンター定位を崩さない値 |
| `mix_pct` | `100.0` | `[0.0, 100.0]` の上限であり、原音との混合による二重声やコーラス感を防ぐ完全ウェット値 |
| `target_f0_hz` | `None` | 後から `Calibrate 3s` で `Sampled` へ切り替えた際に `pitch_semitones` との二重加算を防ぐため未設定 |

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) には純粋関数 `create_voice_profile_from_preset` を追加し、指定された `BuiltInVoicePreset` を基盤に任意の `id` と `name` の上書きを検証して `VoiceProfileConfig` を生成できるようにする。

### 2. 起動時非破壊ルールと既存ユーザー環境での追加および復元

`GuiEngineBridge::startup`、`GuiEngineBridge::new_wasm`、および `VoxidConfig::default()` は、起動時に `profiles/moe-voice.toml` を自動生成せず、`VoxidConfig::active_profile` も変更しない。
この方針により、[ADR 0016](0016-ui-empty-state-design-principle.md) の空状態原則（サンプルプリセットの自動生成を行わない方針）と整合し、既存の `profiles/*.toml` の並び順や `profile-cycle` の既定選択に一切影響を与えない。

一方で、既存ユーザーが設定ディレクトリを保持したまま後から「萌え声」を導入したり、一度削除した後に復元したりできるよう、`GuiEngineBridge` に `ensure_preset_profile(&mut self, preset: BuiltInVoicePreset) -> Result<VoiceProfileConfig, EngineError>` と `activate_preset_profile(&mut self, preset: BuiltInVoicePreset) -> Result<VoiceProfileConfig, EngineError>` を設ける。
`ensure_preset_profile` は、対象 ID（`"moe-voice"`）が `self.profiles` またはネイティブ環境ディスク上の `profiles/moe-voice.toml` に既に存在する場合は上書きせず既存プロファイルを返す。
対象 ID が存在しない場合のみ、`edit::create_voice_profile_from_preset` で生成したプロファイルをネイティブ環境では `vfs::save_profile` で `profiles/moe-voice.toml` へ原子的に保存し、`wasm32` 環境ではメモリ上の `self.profiles` へ追加して、双方で ID 順に並べ替える。
`activate_preset_profile` は `ensure_preset_profile` の実行後に `switch_profile(preset.id())` を呼び出して `active_profile` とグラフ内の `VoiceConversion` ノードを更新する。

### 3. GUI 右ペインからのワンクリック追加と切り替え

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_right_pane` 内にある `Voice Profiles` セクションへ、ビルトインプリセット行 `right-pane-profile-presets` を追加する。
この行は `+ New` ボタン（`prof-add-btn`）の既存の空プロファイル作成動作を変えずに、`Voice Profiles` ヘッダ直下かつ `profiles_list` の上へ配置するため、プロファイルが 0 件の空状態でも既存プロファイルがある状態でも常に表示される。

`BuiltInVoicePreset::MoeVoice` には `small_toggle` ボタン（要素 ID とデバッグセレクタ `prof-preset-moe-voice`）を割り当てる。
`profiles` 内に `"moe-voice"` が存在しないときはボタン文言を `"+ 萌え声"` とし、クリック時に `activate_preset_profile(BuiltInVoicePreset::MoeVoice)` を実行して、既存プロファイルの有無にかかわらず 1 クリックでファイル作成、キャッシュ追加、およびアクティブ化を完了する。
`profiles` 内に `"moe-voice"` が既に存在するときはボタン文言を `"萌え声"`（選択中のみアクティブ表示）とし、クリック時に `switch_profile("moe-voice")` のみを呼ぶことでユーザーのカスタマイズ内容を保護する。
利用者が別のプロファイルへ切り替えた後に `Del` ボタンで `"moe-voice"` を削除した場合は、一覧から消えるとともにボタン文言が `"+ 萌え声"` へ戻り、いつでも 1 クリックで再作成できる。

### 4. CLI でのプリセット一覧表示と作成対応

[crates/voxid-cli/src/profile_cmd.rs](../../crates/voxid-cli/src/profile_cmd.rs) に `voxid profile presets` サブコマンドを追加し、利用可能なビルトインプリセットの ID、表示名、モード、および初期パラメータを表示できるようにする。
また、`voxid profile create` に `--preset <PRESET>` オプションを追加し、`id` 引数を `Option<String>` とすることで、`voxid profile create --preset moe-voice`（`id` 省略時は `"moe-voice"`）と `voxid profile create my-moe --preset moe-voice --name "My Moe"` の双方に対応する。
対象 `profiles/<id>.toml` が既に存在するときは `FsError::ProfileAlreadyExists` を返して既存ファイルを保護し、`id` と `--preset` の双方を省略したときは引数エラーを返す。
`--preset` を省略し `id` を指定した従来の `voxid profile create <id> [--name <NAME>] [--mode <MODE>]` の呼び出し形式（`mode` 省略時は `VoiceTuningMode::Manual`）と既存テストの互換性はそのまま維持する。

## 実装しないこと

- `VoiceConversionParams`、`GraphNodeParamKey`、および `VoiceConversionProcessor` へのブレシネス（breathiness）等新規 DSP パラメータの追加や DSP アルゴリズムの変更。
- 起動時（`GuiEngineBridge::startup` や `VoxidApp::new`）における `profiles/moe-voice.toml` の自動生成および `VoxidConfig::active_profile` の自動設定。
- 既存の `profiles/moe-voice.toml` を警告や同意確認なしで工場出荷時の初期値へ強制リセットする上書き機能。
- 萌え声以外の追加ビルトインプリセット（男声変換やロボット声等）の同時定義。

## 型とデータ構造

### `crates/voxid/src/config.rs`

ビルトインプリセットの識別子と定義を以下に示す。

```rust
/// Built-in voice conversion preset catalog (ADR 0069).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltInVoicePreset {
    /// Bright high-pitch and formant-shifted vocal preset ("萌え声").
    MoeVoice,
}

/// All built-in voice conversion presets exposed to GUI and CLI (ADR 0069).
pub const BUILT_IN_VOICE_PRESETS: &[BuiltInVoicePreset] = &[BuiltInVoicePreset::MoeVoice];

impl BuiltInVoicePreset {
    /// Parses a preset identifier (`moe-voice`, `moe_voice`, or `moe`).
    #[must_use]
    pub fn parse(value: &str) -> Option<Self>;

    /// Canonical profile identifier (`"moe-voice"`).
    #[must_use]
    pub const fn id(self) -> &'static str;

    /// Default human-readable display name (`"萌え声"`).
    #[must_use]
    pub const fn display_name(self) -> &'static str;

    /// Default optional description stored in TOML.
    #[must_use]
    pub const fn description(self) -> &'static str;

    /// Default tuning mode (`VoiceTuningMode::Manual`).
    #[must_use]
    pub const fn default_mode(self) -> VoiceTuningMode;

    /// Default DSP parameters within ADR 0038 bounds.
    #[must_use]
    pub const fn default_params(self) -> VoiceConversionParams;

    /// Materializes a validated [`VoiceProfileConfig`] with default metadata and parameters.
    #[must_use]
    pub fn to_profile_config(self) -> VoiceProfileConfig;
}
```

### `crates/voxid/src/edit.rs` と `crates/voxid-gui/src/bridge.rs`

プロファイル生成と非破壊マージのための関数およびメソッドを以下に示す。

```rust
// crates/voxid/src/edit.rs
/// Creates a validated [`VoiceProfileConfig`] initialized from a built-in preset (ADR 0069).
pub fn create_voice_profile_from_preset(
    preset: BuiltInVoicePreset,
    id_override: Option<&str>,
    name_override: Option<&str>,
) -> Result<VoiceProfileConfig, EditError>;

// crates/voxid-gui/src/bridge.rs
impl GuiEngineBridge {
    /// Creates `profiles/<preset.id>.toml` if absent without overwriting an existing profile (ADR 0069).
    pub fn ensure_preset_profile(
        &mut self,
        preset: BuiltInVoicePreset,
    ) -> Result<VoiceProfileConfig, EngineError>;

    /// Ensures the built-in preset exists and switches `active_profile` to it (ADR 0069).
    pub fn activate_preset_profile(
        &mut self,
        preset: BuiltInVoicePreset,
    ) -> Result<VoiceProfileConfig, EngineError>;
}
```

## CLI の呼び出しとヘルプ

[crates/voxid-cli/src/profile_cmd.rs](../../crates/voxid-cli/src/profile_cmd.rs) の `create` を拡張し、`presets` サブコマンドを追加する。

```text
voxid profile presets
voxid profile create --preset moe-voice
voxid profile create custom-moe --preset moe-voice --name "My Moe"
voxid profile use moe-voice
```

`voxid profile --help` および `voxid profile create --help` の出力は次の形式とする。

```text
Manage voice conversion profiles (profiles/<id>.toml)

Usage: voxid profile <COMMAND>

Commands:
  list       List available voice profiles and mark the active profile
  presets    List built-in voice profile presets
  show       Show details of a voice profile
  create     Create a new plain-text voice profile
  use        Switch the active voice profile
  set        Update tuning mode and voice conversion parameters of a profile
  calibrate  Capture a short speech sample and calibrate speaker baseline
  delete     Delete an inactive voice profile
  help       Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

```text
Create a new plain-text voice profile

Usage: voxid profile create [OPTIONS] [ID]

Arguments:
  [ID]  Profile identifier (optional when --preset is specified)

Options:
      --name <NAME>      Human-readable profile name
      --mode <MODE>      Initial tuning mode [possible values: manual, sampled, live_dynamic]
      --preset <PRESET>  Built-in preset identifier [possible values: moe-voice]
  -h, --help             Print help
```

## 不変条件

- `I1`: `BuiltInVoicePreset::MoeVoice.to_profile_config()` は `id == "moe-voice"`、`name == "萌え声"`、`mode == VoiceTuningMode::Manual`、`pitch_semitones == 5.0`、`formant_shift_st == 3.5`、`stereo_width_pct == 100.0`、`mix_pct == 100.0`、`target_f0_hz == None` を返し、`VoiceProfileConfig::validate()` が成功し、`to_toml_string()` と `from_toml_str()` の往復で元の値と一致する。
- `I2`: `GuiEngineBridge::startup`、`GuiEngineBridge::new_wasm`、および `VoxidApp` の初期化は `profiles/moe-voice.toml` を自動作成せず、`VoxidConfig::active_profile` と既存 `profiles/*.toml` の内容および並び順を変更せず、また既に `profiles/moe-voice.toml` が存在する状態での `ensure_preset_profile(BuiltInVoicePreset::MoeVoice)` と `prof-preset-moe-voice` クリックも既存ファイルの内容を上書きしない。
- `I3`: `"moe-voice"` が存在しない設定ディレクトリ（空ディレクトリまたは他のプロファイルが存在するディレクトリ）で GUI の `prof-preset-moe-voice` または CLI の `voxid profile create --preset moe-voice` を実行すると `profiles/moe-voice.toml` が原子的に保存され、切り替え後（`activate_preset_profile` または `voxid profile use moe-voice`）は `active_profile == Some("moe-voice")` かつグラフ内 `VoiceConversion` ノードの `pitch_semitones == 5.0` と `formant_shift_st == 3.5` が一致し、削除後も同一手順で再作成できる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `BuiltInVoicePreset::MoeVoice.to_profile_config()` に対して `validate()` と TOML 往復を実行する | 検証が通り、デシリアライズ結果が元の `VoiceProfileConfig` と一致する | `I1` |
| 空の `profiles/` ディレクトリかつ `active_profile = None` で `GuiEngineBridge::startup` と `VoxidApp` を起動する | `profiles/moe-voice.toml` は作成されず、`profiles()` は空かつ `active_profile` は `None` のままとなる | `I2` |
| `p1` と `p2` のみが存在し `active_profile = None` の状態で起動して `profile-cycle` を 1 回クリックする | `active_profile` が `"p1"` になり、`moe-voice` が先頭へ割り込むことはない | `I2` |
| `pitch_semitones = 7.0` へ変更済みの `profiles/moe-voice.toml` がある状態で `ensure_preset_profile` または `prof-preset-moe-voice` を実行する | ディスク上の `pitch_semitones = 7.0` が上書きされず保持され、`active_profile` が `"moe-voice"` になる | `I2` |
| `warm` のみが存在する設定ディレクトリで `prof-preset-moe-voice` をクリックし、別プロファイルへ戻して削除後に再び `prof-preset-moe-voice` をクリックする | 1 回目で `moe-voice.toml` が追加されてアクティブになり、削除後に 2 回目で同内容が復元される | `I3` |
| `voxid profile create --preset moe-voice`、不正 ID `voxid profile create ../bad --preset moe-voice`、および引数不足 `voxid profile create` を実行する | 1 番目は `profiles/moe-voice.toml` を作成し、2 番目と 3 番目は検証エラーまたは引数エラーを返してファイルを書き込まない | `I1, I3` |

## 受けいれ条件

- `A1` (`adr0069_a1_moe_preset_spec_and_toml_roundtrip`): `BuiltInVoicePreset::MoeVoice` と `create_voice_profile_from_preset` が規定の初期パラメータを返し、`VoiceProfileConfig::validate()`、TOML 往復、および `VoiceConversionProcessor::from_params` 適用を満たすことが単体テストで確認される。
- `A2` (`adr0069_a2_startup_preserves_existing_profiles_and_cycle_order`): 空環境および既存プロファイル環境での起動時に `moe-voice.toml` が自動作成されず、既存の `adr0038_a4_gpui_inspector_and_profile_cycle` を含む起動時テストとカスタマイズ済み `moe-voice.toml` が維持されることが結合テストで確認される。
- `A3` (`adr0069_a3_gui_one_click_restore_and_cli_preset_create`): GUI の `prof-preset-moe-voice` による既存環境への追加、削除後の復元、およびノード反映に加えて、CLI の `voxid profile presets` と `voxid profile create --preset moe-voice` の動作が自動テストで確認される。

## テスト設計

自動テストは `crates/voxid/tests/adr0069_moe_preset.rs` および `crates/voxid-gui/tests/adr0069_gui_moe_preset.rs` に追加し、既存の `adr0038_gui_voice_profiles` スイートとあわせて検証する。

- `adr0069_i1_a1_moe_preset_validation_toml_roundtrip_and_dsp_apply`: `BuiltInVoicePreset::MoeVoice.to_profile_config()` と `edit::create_voice_profile_from_preset` の全フィールド、`validate()`、TOML 往復、および `apply_voice_profile_to_config` 後の `VoiceConversionProcessor::from_params` が `pitch_semitones == 5.0` と `formant_shift_st == 3.5`（手動モード）で動作することを検証する（`I1`, `A1`）。
- `adr0069_i2_a2_startup_non_destructive_and_custom_moe_preserved`: 空ディレクトリと `p1` および `p2` を配置済みのディレクトリでの `GuiEngineBridge::startup` と `VoxidApp` 起動が `profiles/moe-voice.toml` を自動生成せず `profile-cycle` が `"p1"` を選ぶこと、ならびに変更済み `profiles/moe-voice.toml` に対する `ensure_preset_profile` と GUI クリックが既存内容を上書きしないことを検証する（`I2`, `A2`）。
- `adr0069_i3_a3_gui_one_click_add_switch_delete_and_restore`: `warm` が存在する設定ディレクトリで `VoxidApp` を起動し、右ペインの `prof-preset-moe-voice`（`"+ 萌え声"`）クリックで `profiles/moe-voice.toml` 作成、`active_profile == Some("moe-voice")`、および `VoiceConversion` ノードパラメータ同期が行われること、`warm` へ戻して `prof-del-moe-voice` で削除した後に `prof-preset-moe-voice` が `"+ 萌え声"` へ戻って再クリックで復元できることを検証する（`I3`, `A3`）。
- `adr0069_i1_i3_a3_cli_profile_presets_and_create_from_preset`: `voxid profile presets`、`voxid profile create --preset moe-voice`（ID 省略）、`voxid profile create custom-moe --preset moe-voice --name "My Moe"`、重複作成エラー、および不正 ID 拒否を検証する（`I1`, `I3`, `A3`）。

## トレードオフ

- **起動時非生成と明示的ワンクリック導入 対 起動時の自動マージ生成**: 起動時に未登録のビルトインプリセットを `profiles/*.toml` へ自動生成する案は、右ペインの一覧へ最初から `"萌え声"` が並ぶ利点がある。しかし、既存ユーザーの `profiles/` へ事前確認なしにファイルを追加すると、辞書順ソートによる `profile-cycle` の既定選択先が変わるほか、削除したプリセットを毎回再生成する問題が生じる。明示的な `prof-preset-moe-voice` ボタンと CLI `--preset` オプションに分離することで、既存の起動挙動とテストの決定性を保ちつつ 1 クリックで導入と復元を行える。
- **既存の 4 パラメータ（ピッチ、フォルマント、幅、ミックス）のみでの構成 対 ブレシネス DSP 追加の同時実施**: ブレシネス（息漏れ成分）を同時に追加すると声質の再現幅は広がるが、`VoiceConversionParams`、`GraphNodeParamKey`、および `VoiceConversionProcessor` のオーディオ処理変更を伴い変更範囲が拡大する。既存の 4 パラメータと `Manual` モードのみで構成することで `ADR 0038` と `ADR 0059` のデータ契約を一切壊さず導入でき、ブレシネス追加は独立した DSP 拡張 ADR として後から重ねられる。

## 参考文献

- [ADR 0016: UI Empty State の設計原則](0016-ui-empty-state-design-principle.md)
- [ADR 0038: 声変換エンジンとプロファイル管理](0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0046: 右ペインの Voice Conversion パネル独立と左インスペクタの責務分離](0046-right-pane-voice-conversion-panel.md)
- [ADR 0059: オーディオストリームを停止しない音声プロファイル切替](0059-glitch-free-voice-profile-switching.md)
