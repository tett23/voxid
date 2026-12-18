# ADR 0138: 萌え声プリセット（BuiltInVoicePreset::MoeVoice）の既定変換強度の引き上げ

Status: accepted

## 文脈

[ADR 0069](0069-voice-profile-moe-preset.md) はビルトイン声変換プリセット `BuiltInVoicePreset::MoeVoice`（ID `moe-voice`、表示名「萌え声」）を導入し、続いて [ADR 0085](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md) がケプストラムリフタリング、垂直位相ロック、無声子音保護、および表現パラメータ（`breathiness_pct` と `spectral_tilt_db`）を追加した。
しかし、現行の `BuiltInVoicePreset::MoeVoice::default_params()` は `pitch_semitones = 5.0`、`formant_shift_st = 3.5`、`breathiness_pct = 10.0`、`spectral_tilt_db = 1.5` に留まっており、利用者から「萌え声としての声質変化（萌え萌え力）が弱い」との報告が寄せられている。

[ADR 0085](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md) の時点でこれらを抑えめにしていたのは、旧 13 ビン移動平均によるフォルマント潰れや無声子音の金属音化を避けるためであった。
現在はケプストラムリフタリングと無声子音保護が実装済みであるため、声質破綻を抑えたままピッチ、フォルマント、気息成分、および高域の明るさを一段引き上げられる。
そこで本 ADR では、`BuiltInVoicePreset::MoeVoice::default_params()` の既定値をより明確な萌え声向けの値へ更新する方針を定める。

## 調査した事項

`.worktrees/adr-proposals`（コミット `c737ecd0ff8a5368bd5acb3bf464d29fddb1d046`）を調査し、以下の事実を確かめた。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1692-L1723) の `VoiceConversionParams::validate` は、`pitch_semitones` を `[-12.0, 12.0]`、`formant_shift_st` を `[-12.0, 12.0]`、`stereo_width_pct` を `[0.0, 200.0]`、`mix_pct` を `[0.0, 100.0]`、`breathiness_pct` を `[0.0, 100.0]`、`spectral_tilt_db` を `[-6.0, 6.0]` の有限値として検証している。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1869-L1879) の `BuiltInVoicePreset::MoeVoice::default_params()` は現在、`pitch_semitones = 5.0`、`formant_shift_st = 3.5`、`stereo_width_pct = 100.0`、`mix_pct = 100.0`、`breathiness_pct = 10.0`、`spectral_tilt_db = 1.5`、および `latency_mode = VoiceConversionLatencyMode::Standard` を返している。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3969-L3999) の `GuiEngineBridge::ensure_preset_profile` は、メモリ上またはディスク上の `profiles/moe-voice.toml` が既に存在する場合にその既存プロファイルをそのまま返し、上書きしない。
- `BuiltInVoicePreset::MoeVoice` の旧既定値（`5.0`、`3.5`、`10.0`、`1.5`）を直接アサートしている既存テストが、[adr0069_moe_preset.rs](../../crates/voxid/tests/adr0069_moe_preset.rs)、[adr0085_voice_conversion_dsp.rs](../../crates/voxid/tests/adr0085_voice_conversion_dsp.rs)、[adr0133_click_free_dsp.rs](../../crates/voxid/tests/adr0133_click_free_dsp.rs)、[adr0069_cli_moe_preset.rs](../../crates/voxid-cli/tests/adr0069_cli_moe_preset.rs)、[adr0085_cli_vc_expression.rs](../../crates/voxid-cli/tests/adr0085_cli_vc_expression.rs)、[adr0069_gui_moe_preset.rs](../../crates/voxid-gui/tests/adr0069_gui_moe_preset.rs)、および [adr0085_gui_vc_expression.rs](../../crates/voxid-gui/tests/adr0085_gui_vc_expression.rs) に存在する。

## 実装すること

本 ADR では、`BuiltInVoicePreset::MoeVoice::default_params()` の既定値を更新し、関連する既存テストおよび仕様書を新既定値へ追従させる。

### 1. `BuiltInVoicePreset::MoeVoice::default_params()` の既定値更新

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1869-L1879) の `BuiltInVoicePreset::MoeVoice` 分岐が返す `VoiceConversionParams` を次の表のとおり更新する。
すべての値は [ADR 0038](0038-voice-conversion-engine-and-profile-management.md)、[ADR 0085](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)、および [ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) が定める許容範囲と既定遅延モードに収まる。

| フィールド | 旧既定値 | 新既定値 | 許容範囲 | 更新の意図 |
| --- | --- | --- | --- | --- |
| `pitch_semitones` | `5.0` | `8.5` | `[-12.0, 12.0]` | 高音域へのピッチ引き上げ量を増やし、女性的かつアニメ調の基本周波数帯へ明確に移行させる |
| `formant_shift_st` | `3.5` | `5.5` | `[-12.0, 12.0]` | 声道長を短く響かせるフォルマントシフトを強め、ピッチ上昇に見合う可愛い声質を作る |
| `stereo_width_pct` | `100.0` | `100.0` | `[0.0, 200.0]` | モノラルマイク入力や配信音声のセンター定位を保つため維持する |
| `mix_pct` | `100.0` | `100.0` | `[0.0, 100.0]` | 原音との混在による二重声やコーラス感を防ぐため維持する |
| `breathiness_pct` | `10.0` | `18.0` | `[0.0, 100.0]` | 息漏れ感と柔らかさを増し、高ピッチ時の硬さを和らげる |
| `spectral_tilt_db` | `1.5` | `3.0` | `[-6.0, 6.0]` | 高域の明るさと抜けを強め、声の輪郭を華やかにする |
| `latency_mode` | `Standard` | `Standard` | `Standard` / `LowLatency` | 15 ms 以下の予算内で位相ロックと包絡精度を優先するため維持する |

この変更は [ADR 0069](0069-voice-profile-moe-preset.md) および [ADR 0085](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md) で定めた `BuiltInVoicePreset::MoeVoice` の既定パラメータ値のみを上書きし、他のプリセット（`IkemenVoice`、`IkemenSampled`）や DSP アルゴリズム自体は変更しない。
また、[ADR 0069](0069-voice-profile-moe-preset.md) の非上書き不変条件はそのまま維持するため、利用者がカスタマイズしてディスク上に保存済みの `profiles/moe-voice.toml` を `ensure_preset_profile` が自動上書きすることはない。

### 2. 既存テストおよび仕様書の追従

旧既定値（`5.0`、`3.5`、`10.0`、`1.5`）を期待する既存テスト（`adr0069_moe_preset.rs`、`adr0069_cli_moe_preset.rs`、`adr0069_gui_moe_preset.rs`、`adr0085_voice_conversion_dsp.rs`、`adr0085_cli_vc_expression.rs`、`adr0085_gui_vc_expression.rs`、`adr0133_click_free_dsp.rs` 等）を新既定値（`8.5`、`5.5`、`18.0`、`3.0`）へ更新する。
あわせて、[docs/specifications.md](../specifications.md) に記載された `MoeVoice` の初期値記述を新既定値へ更新し、本 ADR へのリンクを追加する。

## 実装しないこと

- `VoiceConversionParams` のフィールド追加や許容範囲（`validate` および `clamped`）の変更。
- `VoiceConversionProcessor` の信号処理アルゴリズムや遅延モード既定値の変更。
- `BuiltInVoicePreset::IkemenVoice` および `BuiltInVoicePreset::IkemenSampled` の既定パラメータ変更。
- ディスク上に既存の `profiles/moe-voice.toml` がある環境に対する自動上書きや強制リセット機能の追加。

## 型とデータ構造

`VoiceConversionParams` および `BuiltInVoicePreset` の型定義は変更しない。
[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1869-L1879) の `BuiltInVoicePreset::default_params` における `Self::MoeVoice` アームの定数リテラルのみを変更する。

## 不変条件

- `I1`: `BuiltInVoicePreset::MoeVoice.default_params()` は、`pitch_semitones == 8.5`、`formant_shift_st == 5.5`、`stereo_width_pct == 100.0`、`mix_pct == 100.0`、`breathiness_pct == 18.0`、`spectral_tilt_db == 3.0`、および `latency_mode == VoiceConversionLatencyMode::Standard` を返し、`to_profile_config().validate()` が `Ok(())` を返す。
- `I2`: ディスク上の `profiles/moe-voice.toml` が既に存在する場合、`GuiEngineBridge::ensure_preset_profile(BuiltInVoicePreset::MoeVoice)` は既存ファイルの内容を上書きせず、既存の値をそのまま返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `BuiltInVoicePreset::MoeVoice.default_params()` | `8.5 / 5.5 / 100.0 / 100.0 / 18.0 / 3.0 / Standard` を返し `validate()` が成功する | `I1` |
| 任意のカスタム値を持つ `profiles/moe-voice.toml` が存在する状態で `ensure_preset_profile(MoeVoice)` を呼ぶ | 既存ファイルのパラメータが保持され、新既定値で上書きされない | `I2` |

## 受けいれ条件

- `A1`: `BuiltInVoicePreset::MoeVoice.to_profile_config()`、`voxid profile presets`、および GUI の `prof-preset-moe-voice` 新規作成時において、生成されるプロファイルとノードパラメータが新既定値（`pitch_semitones = 8.5`、`formant_shift_st = 5.5`、`stereo_width_pct = 100.0`、`mix_pct = 100.0`、`breathiness_pct = 18.0`、`spectral_tilt_db = 3.0`、`latency_mode = Standard`）になる。
- `A2`: `cargo test --workspace`（`adr0069_*`、`adr0085_*`、`adr0133_*`、および本 ADR の追加テストを含む）がすべて成功する。
- `A3`: [docs/specifications.md](../specifications.md) の `MoeVoice` 初期値記述が新既定値と一致する。

## テスト設計

新規および更新するテストは次のとおり構成する。

- **単体および結合テスト（`crates/voxid/tests/adr0069_moe_preset.rs` 等）**: `BuiltInVoicePreset::MoeVoice` の既定パラメータおよび `VoiceConversionProcessor` 適用後の `effective_params()` が `8.5`、`5.5`、`18.0`、`3.0` となること、さらに `ensure_preset_profile` が既存の `profiles/moe-voice.toml` を上書きしないことを検証する（`adr0138_i1_*`、`adr0138_i2_*` 相当の検証を既存テスト更新とあわせて実施する）。
- **CLI 結合テスト（`crates/voxid-cli/tests/adr0069_cli_moe_preset.rs`、`adr0085_cli_vc_expression.rs`）**: `voxid profile presets` の出力および `voxid profile create --preset moe-voice` で生成される TOML のパラメータが新既定値と一致することを検証する（`A1`、`A2`）。
- **GUI 結合テスト（`crates/voxid-gui/tests/adr0069_gui_moe_preset.rs`、`adr0085_gui_vc_expression.rs`）**: `prof-preset-moe-voice` クリック時に作成および同期されるノードパラメータが新既定値と一致すること、および既存カスタマイズ済み `moe-voice.toml` が上書きされないことを検証する（`I2`、`A1`、`A2`）。

## トレードオフ

- **強めの設定による入力声質への依存**: `pitch_semitones = 8.5` と `formant_shift_st = 5.5` は旧値（`5.0` と `3.5`）より変化が明確である一方、もともと高めの声を持つ話者では過剰に高く聴こえる場合がある。ただし、プロファイルは作成後にスライダーと TOML で自由に微調整でき、既存の `profiles/moe-voice.toml` は自動上書きしないため、既存環境への破壊的影響はない。

## 参考文献

- [ADR 0038: 声変換エンジンと声プロファイル管理の導入](0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0069: 声変換プリセット「萌え声（Moe Voice）」の追加と非破壊プロファイル導入](0069-voice-profile-moe-preset.md)
- [ADR 0085: 声変換 DSP 品質の拡張と萌え声およびイケボ向けチューニング](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)
- [ADR 0123: 512 バッファ時の音割れ修正と低遅延モードの導入](0123-fix-buf-512-crackling-and-low-latency.md)
