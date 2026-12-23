# ADR 0038: 声変換エンジンとプロファイル管理

Status: superseded-pending {"changes":[{"part":"実装すること / 3.（声プロファイルの更新の手順）","by":["docs/adr/0247-lock-config-read-modify-write.md"],"kind":"supplement"}]}

## 文脈

[ロードマップ](../roadmap.md) の `v1.0.0-rc.2` では、声の変換エンジン、手動パラメータ調整、サンプリングからの動的調整、発話中のリアルタイム動的調整、および複数プロファイルのプレーンテキスト保存と切り替えが計画されている。しかし、現在の `voxid` では [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `GraphNodeKind::VoiceConversion` が入力をサニタイズしてそのまま返すパススルー実装のまま残っている。

加えて、同ロードマップの未決事項では声変換アルゴリズムの方式が未定とされており、[技術調査レポート](../research/2026-12-16-technical-research.md) で検討した低遅延 DSP 方式を踏まえた設計確定が求められている。プロファイル面でも、`VoxidConfig` には `active_profile` フィールドと `VoiceProfile` 型が先行定義されているものの、`profiles/*.toml` の読み書き・検証・切り替え、および GUI と CLI からの操作経路が未実装である。

本 ADR では、`VoiceConversionProcessor` によるゼロアロケーションの実時間声変換エンジン、`Manual`・`Sampled`・`LiveDynamic` の 3 つの調整モード、および `VoiceProfileConfig` を用いた複数プレーンテキストプロファイル管理の仕様を定める。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)（817〜829 行目）では、`GraphNodeKind::VoiceConversion` が `GraphNodeKind::NoiseSuppressor` と同じ分岐で `enabled == false` 時に無音、それ以外は入力サンプルを `sanitize_sample` で有限値化してコピーするパススルーとなっている。同箇所では `SPAN_COMPILED_NODE_CONVERSION` スパンが既に計測対象として計装されている。
- 同ファイルの `GraphNodeParamKey`（33〜46 行目）は [ADR 0037](0037-node-editor-dsp-parameter-controls-and-processing.md) で追加された 12 種類のパラメータキーのみを持ち、声変換用のピッチ・フォルマント・ステレオ幅・ミックス・調整モードのキーは定義されていない。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)（24 行目、467〜485 行目、787〜798 行目）では、`VoxidConfig` が `active_profile: Option<String>` を保持し、`VoiceProfile`（`schema_version`, `id`, `name`, `description`, `stages: Vec<PipelineStageConfig>`）および `from_toml_str` / `to_toml_string` が定義されているが、`profiles/*.toml` の解決・検証・CRUD を行う `voxid::edit` または `voxid::fs` の関数は存在しない。
- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs)（578〜579 行目）では `voxid status` が `active_profile` を表示するのみで、プロファイルを操作するサブコマンドは存在しない。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs)（1727 行目）では `GraphNodeKind::VoiceConversion` に `"vc"` の短縮表記が割り当てられているのみで、専用のパラメータ調整 UI やプロファイル切り替え UI は未実装である。

## 実装すること

本 ADR では、以下 3 領域の振る舞いを定める。

### 1. ゼロアロケーション実時間声変換エンジン（`VoiceConversionProcessor`）

`CompiledNode` に事前割り当て済みの `VoiceConversionProcessor` を持たせ、`CompiledAudioGraph::compile` 時にすべての内部バッファを確保する。オーディオスレッドの `process_block` およびライブパラメータ更新経路では、ヒープ割り当て・解放・ロックを一切行わない。

声変換の DSP パイプラインは、[技術調査レポート](../research/2026-12-16-technical-research.md) の比較結果を踏まえ、基本周波数（F0）とスペクトル包絡（フォルマント）を分離して操作できる方式を採用する。具体的には、低遅延 YIN による F0 推定および有声・無声判定、事前割り当て済みリングバッファと STFT（短時間フーリエ変換）／位相ボコーダおよび TD-PSOLA 互換のオーバーラップ加算再合成、ならびにケプストラム／フォルマントフィルタによるスペクトル包絡シフトを組み合わせる。

アルゴリズム遅延は 44.1 kHz および 48 kHz の実時間処理において `15 ms` 以下（例: 48 kHz 時に 512 サンプルウィンドウ・128 サンプルホップで 10.67 ms 相当）に抑える。CPU 使用率は OBS Studio 等との同時配信を想定した予算内に収めるものとし、プロファイラ（`SPAN_COMPILED_NODE_CONVERSION`）で計測可能とする。

手動および基底パラメータは次の範囲にクランプして適用する。

- `pitch_semitones`: `[-12.0, 12.0]` 半音（既定値 `0.0`）。
- `formant_shift_st`: `[-12.0, 12.0]` 半音（既定値 `0.0`）。
- `stereo_width_pct`: `[0.0, 200.0]` %（既定値 `100.0`、ミッド／サイド処理によるステレオ広がり制御）。
- `mix_pct`: `[0.0, 100.0]` %（既定値 `100.0`、原音と変換音のドライ／ウェット混合比）。

ノードの `enabled == false` 時は無音を出力し、`bypass == true` 時は内部状態を更新または無音化しつつ入力をサニタイズ済みパススルーで出力する。

### 2. 3 つの調整モード（`Manual`、`Sampled`、`LiveDynamic`）

`VoiceConversionProcessor` は `VoiceTuningMode` により次の 3 モードを切り替えて動作する。

1. **`Manual`（パラメータの手動調整）**: ユーザーが設定した `pitch_semitones`、`formant_shift_st`、`stereo_width_pct`、`mix_pct` をそのまま目標値として適用する。
2. **`Sampled`（サンプリングからの動的調整）**: マイク入力等から短時間（例: 2〜5 秒）の音声サンプルを事前確保済みの非リアルタイム捕捉リング経由でバックグラウンド解析し、話者の基準 F0（中央値 `f0_median_hz`、四分位範囲 `f0_iqr_hz`）と平均スペクトル包絡特徴量（フォルマント比）を計測する。計測した `SpeakerBaseline` とプロファイルの目標 F0・フォルマント特性との差分から `pitch_semitones` と `formant_shift_st` のキャリブレーション値を算出し、プロファイルへ保存した上で手動補正値と合成して適用する。
3. **`LiveDynamic`（発話中の動的調整）**: 発話中にオーディオスレッド上のリアルタイム YIN 検出器でフレームごとの F0 と有声確率を追従する。有声区間では、話者の瞬時 F0 の揺らぎと目標ピッチ帯域との偏差に応じてピッチ・フォルマント補正量を指数移動平均で滑らかに安定化させ、無声子音区間（有声確率がしきい値未満）ではピッチシフト量を抑制して金属音や過渡音の劣化を防ぐ。動的補正後の実効パラメータも常に定義範囲内にクランプする。

### 3. 複数プレーンテキスト声プロファイル管理（`VoiceProfileConfig`、GUI、CLI、`VoxidConfig`）

`config.toml` と同じディレクトリ配下の `profiles/<id>.toml` に複数の声プロファイルをプレーンテキスト TOML として保存する。`VoxidConfig::active_profile` は現在有効なプロファイルの `id` を保持し、プロファイル切り替え時には `VoxidConfig` とエンジン内の `VoiceConversionProcessor` 状態を原子的に更新する。

`VoiceProfileConfig` は既存の `VoiceProfile` と整合させつつ、声変換モード・手動パラメータ・サンプリング基準値（`SpeakerBaseline`）・処理ステージ一覧を型安全に保持する。`voxid::edit` および `voxid::fs` にプロファイルの作成（Create）、一覧・読込（Read）、更新（Update）、削除（Delete）、および `active_profile` 切り替えの純粋検証・アトミック保存関数を設ける。

GUI（`voxid-gui`）では、プロファイルの作成・複製・リネーム・削除・切り替え UI、および `VoiceConversion` ノードのモード切替（`Manual` / `Sampled` / `LiveDynamic`）、キャリブレーション開始ボタン、4 パラメータの調整コントロールを提供する。CLI（`voxid`）では `voxid profile` サブコマンド群を提供し、設定編集と稼働中エンジンへの IPC 同期を行えるようにする。

## 実装しないこと

- `<= 15 ms` の遅延予算および CPU 予算を超えるニューラルネットワーク／GPU 推論ベースの声質変換（RVC 等）の組み込み。
- `v1.0.0-rc.4` で扱う VST3 プラグインの声変換パイプラインへの統合。
- `v1.0.0-rc.3` で扱う 3D 波形表示の実装。
- `GraphNodeKind::NoiseSuppressor` の DSP アルゴリズム実装（別 ADR で扱う）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) および新規の声変換モジュールに以下の型を追加する。

```rust
/// 声変換の調整モード。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceTuningMode {
    #[default]
    Manual,
    Sampled,
    LiveDynamic,
}

/// 声変換の基本 DSP パラメータ。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceConversionParams {
    pub pitch_semitones: f32,
    pub formant_shift_st: f32,
    pub stereo_width_pct: f32,
    pub mix_pct: f32,
}

/// サンプリングキャリブレーションで抽出した話者の基準特徴量。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpeakerBaseline {
    pub f0_median_hz: f32,
    pub f0_iqr_hz: f32,
    pub formant_ratios: [f32; 3],
    pub sample_duration_ms: u32,
}

/// `profiles/<id>.toml` に保存されるプレーンテキスト声プロファイル設定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceProfileConfig {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub mode: VoiceTuningMode,
    #[serde(default)]
    pub params: VoiceConversionParams,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_f0_hz: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<SpeakerBaseline>,
    #[serde(default)]
    pub stages: Vec<PipelineStageConfig>,
}
```

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `GraphNodeParamKey` には、`PitchSemitones`、`FormantShiftSt`、`StereoWidthPct`、`MixPct`、`VoiceTuningMode` を追加する。`VoiceConversionProcessor` は `CompiledAudioGraph::compile` 時に `sample_rate` と最大ブロック長に応じてリングバッファ・STFT 作業領域・YIN 相関バッファ・フォルマントフィルタ状態を事前確保し、`process_block` 内では固定長スライスのみを参照する。

## CLI の呼び出しとヘルプ

`voxid` CLI に `profile` サブコマンドを追加し、プロファイルの管理・パラメータ設定・サンプリングキャリブレーションを実行できるようにする。

```text
voxid profile list
voxid profile show <id>
voxid profile create <id> [--name <NAME>] [--mode <manual|sampled|live_dynamic>]
voxid profile use <id>
voxid profile set <id> [--mode <MODE>] [--pitch <ST>] [--formant <ST>] [--width <PCT>] [--mix <PCT>]
voxid profile calibrate <id> --input <INPUT_ID> [--duration-ms <MS>]
voxid profile delete <id>
```

`voxid profile --help` の出力は次の形式とする。

```text
Manage voice conversion profiles (profiles/<id>.toml)

Usage: voxid profile <COMMAND>

Commands:
  list       List available voice profiles and mark the active profile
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

## 不変条件

- `I1`: `VoiceConversionProcessor::process_block` およびライブパラメータ適用経路は、任意の有効入力に対してヒープ割り当て・解放・ロックを一切行わず、非有限値（`NaN`・`±inf`）を含む入力を受けても常に有限値（`is_finite()`）のみを出力する。
- `I2`: `VoiceConversionProcessor` のアルゴリズム遅延は 44.1 kHz および 48 kHz の各サンプルレートで `15 ms` 以下であり、`enabled == false` で無音、`bypass == true` でサニタイズ済みパススルーを出力する。
- `I3`: `Manual`、`Sampled`、`LiveDynamic` の各モードにおいて実効パラメータは定義範囲（`pitch_semitones` ∈ `[-12.0, 12.0]`、`formant_shift_st` ∈ `[-12.0, 12.0]`、`stereo_width_pct` ∈ `[0.0, 200.0]`、`mix_pct` ∈ `[0.0, 100.0]`）にクランプされ、`LiveDynamic` は無声区間でのピッチシフト量を抑制し、`Sampled` は有声サンプルから有限な正の `f0_median_hz` を算出する。
- `I4`: `VoiceProfileConfig` の作成・更新・削除および `active_profile` 切り替えは `profiles/<id>.toml` のプレーンテキスト TOML として検証後にアトミック保存され、不正なプロファイル ID、使用中プロファイルの削除、または範囲外／非有限パラメータを含む操作が失敗したときは直前の `VoxidConfig`、`profiles/*.toml`、および稼働中エンジン状態を変更しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `VoiceConversion` ノードを含むグラフへ `NaN` と通常音声を混ぜて `process_block` を反復実行する | ヒープ割り当て 0 回で完了し、全出力サンプルが有限値となる | `I1` |
| 44.1 kHz / 48 kHz で `VoiceConversionProcessor` を初期化してインパルスまたはステップ信号を入力する | 報告されるアルゴリズム遅延が `15 ms` 以下であり、`enabled = false` で無音、`bypass = true` でパススルーとなる | `I2` |
| `pitch_semitones = 24.0`・`mix_pct = 150.0` 等の範囲外設定、有声／無声混在信号、およびキャリブレーション用母音サンプルを入力する | パラメータが上限値へクランプされ、`LiveDynamic` は無声区間でシフトを抑え、`Sampled` は正の有限 `f0_median_hz` を得る | `I3` |
| 空文字 ID・存在しない ID への `use`・使用中プロファイルの `delete`・破損 TOML の読込を行う | 検証エラーを返し、直前の `VoxidConfig`、`profiles/*.toml`、およびエンジン状態を維持する | `I4` |

## 受けいれ条件

- `A1` (`adr0038_a1_zero_alloc_voice_conversion_latency_budget`): `VoiceConversionProcessor` がヒープ割り当て 0 回・ロックなしでステレオ声変換を実行し、44.1 kHz / 48 kHz におけるアルゴリズム遅延 `<= 15 ms` および連続処理時の CPU 負荷予算を満たすことが自動テストおよび計測スパンで確認される。
- `A2` (`adr0038_a2_manual_sampled_and_live_dynamic_modes`): `Manual` での `pitch_semitones`・`formant_shift_st`・`stereo_width_pct`・`mix_pct` 反映、`Sampled` でのサンプル音声からの `SpeakerBaseline` 抽出とキャリブレーション、および `LiveDynamic` でのリアルタイム F0 追従と無声区間抑制が単体テストで検証される。
- `A3` (`adr0038_a3_voice_profile_crud_and_atomic_switch`): `VoiceProfileConfig` の TOML ラウンドトリップ、`profiles/<id>.toml` の CRUD、`VoxidConfig::active_profile` のアトミック切り替え、および異常系ロールバックが自動テストで検証される。
- `A4` (`adr0038_a4_gui_and_cli_profile_and_tuning_controls`): `voxid profile` CLI サブコマンド群の動作・ヘルプ出力と、GUI 上でのプロファイル管理・モード切替・パラメータ調整 UI の操作が自動テストで検証される。

## テスト設計

- `adr0038_i1_a1_zero_alloc_processing_and_non_finite_sanitization`: カスタムアロケータ計測下で `VoiceConversionProcessor::process_block` とライブパラメータ更新を連続実行し、割り当て回数 0 回と `NaN`/`inf` 入力時の出力有限性を検証する（`I1`, `A1`）。
- `adr0038_i2_a1_algorithmic_latency_within_15ms_and_bypass`: 44.1 kHz と 48 kHz で `VoiceConversionProcessor::latency_samples()` が `15 ms` 以下であること、および `enabled = false` / `bypass = true` の応答を検証する（`I2`, `A1`）。
- `adr0038_i3_a2_manual_clamping_sampled_calibration_and_live_dynamic`: 範囲外パラメータのクランプ、既知の基本周波数（例: 120 Hz / 220 Hz 合成音声）に対する `Sampled` キャリブレーション精度、および `LiveDynamic` の有声追従・無声抑制を検証する（`I3`, `A2`）。
- `adr0038_i4_a3_profile_toml_crud_and_atomic_rollback`: `profiles/<id>.toml` の作成・更新・切り替え・削除と、不正 ID・使用中プロファイル削除・範囲外パラメータ時の非破壊ロールバックを検証する（`I4`, `A3`）。
- `adr0038_a4_cli_profile_commands_and_gui_controls`: `voxid profile --help` および各サブコマンドの動作と、GUI のプロファイル切替・チューニングモード操作を検証する（`A4`）。

## トレードオフ

- **純粋 Rust DSP（YIN + 位相ボコーダ／包絡シフト）対 外部 C++ ライブラリ（Rubber Band FFI）**: Rubber Band は実績がある一方、FFI 境界管理とライセンス確認、およびクロスプラットフォーム配布の複雑さが増す。純粋 Rust 実装は過渡音や金属音を抑える位相ロック・有声無声制御の調整が必要になるものの、ゼロアロケーション検証・Wasm ビルド互換性・単一クレート保守性の点で `voxid` の方針と一致するため純粋 Rust 実装を選択した。
- **独立ファイル `profiles/<id>.toml` 対 `config.toml` への全埋め込み**: プロファイルを `config.toml` 内にすべて配列埋め込みする案はファイル数を減らせるが、複数プロファイルの共有・差分管理・ロードマップが求めるプレーンテキスト管理の可読性が低下する。`profiles/<id>.toml` へ分離しつつ `VoxidConfig::active_profile` で参照する構成により、既存の `VoiceProfile` 設計とも整合し、プロファイル単位の保存と切り替えを簡潔に保てる。

## 参考文献

- [voxid ロードマップ](../roadmap.md)
- [voxid 技術調査レポート](../research/2026-12-16-technical-research.md)
- [ADR 0011: ノードエディタと有向音声グラフ](0011-node-editor-audio-graph.md)
- [ADR 0017: 組み込みプロファイラとテレメトリ](0017-embedded-profiler-and-telemetry.md)
- [ADR 0037: ノードエディタの DSP パラメータ制御とリアルタイム DSP 処理](0037-node-editor-dsp-parameter-controls-and-processing.md)
