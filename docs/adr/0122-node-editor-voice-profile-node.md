# ADR 0122: ノードエディタへの Voice Profile ノード追加

Status: accepted

## 文脈

現行の voxid では、ボイスプロファイル（`VoiceProfileConfig`）の切り替えをアプリ上部の `Profile:` 表示および右ペインのプリセットおよびプロファイル一覧から行う設計になっている。
この方式では、`config.active_profile` を切り替えるとグラフ内のすべての `VoiceConversion` ノードへ一括でパラメータが同期される。
しかし、ノードエディタ上でノード単体としてプロファイルを配置したり、複数のプロファイルを別々の信号経路に割り当てて比較や併用を行ったりする手段がない。

さらに、利用者がノードエディタのツールバーやエッジ挿入メニューからボイスプリセット（萌え声、イケボ、イケボ (男声化)）やカスタムプロファイルを直接 1 つの DSP ノードとして組み込む手段がない。
本 ADR では、1 入力 1 出力（`1-in/1-out`）の新しいノード種別 `GraphNodeKind::VoiceProfile` を導入し、ノードエディタ上での配置、インスペクタでのプロファイル選択、ノードバッジ表示、グループ化、Undo/Redo、およびグリッチのないライブパラメータ更新の仕様を定める。

## 調査した事項

`adr-proposals`（コミット `192e8b3`）の関連ファイルを調査し、以下の事実を確認した。

### 1. グラフモデルとグループ互換性

- **`GraphNodeKind` の定義**: [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L52-L131) の `GraphNodeKind` は `#[serde(rename_all = "snake_case")]` でシリアライズされ、`display_name()`、`ports()`、および `intermediate_kinds()` を持つ。
- **`1-in/1-out` 判定**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L409-L412) の `is_group_compatible_node_kind` は `kind.ports()` が `(&["in"], &["out"])` であるかでグループ挿入可否を判定する。
- **パラメータ検証**: [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L945-L970) のノードパラメータ検証は種別ごとに `node.params` の値を検査する。

### 2. ボイスプロファイルと `VoiceConversionProcessor` の実行

- **組み込みプリセットとカスタムプロファイル**: [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1696-L1845) に `VoiceProfileConfig`、`is_valid_profile_id`、`BuiltInVoicePreset`（`MoeVoice` / `moe-voice`、`IkemenVoice` / `ikemen-voice`、`IkemenSampled` / `ikemen-sampled`）、および `BUILT_IN_VOICE_PRESETS` が定義されている。
- **プロファイル同期**: [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L1461-L1515) の `apply_voice_profile_to_config` は `config.active_profile` を更新し、グラフ内の `GraphNodeKind::VoiceConversion` ノードのみへ `voice_tuning_mode`、`pitch_semitones`、`formant_shift_st`、`stereo_width_pct`、`mix_pct`、`breathiness_pct`、`spectral_tilt_db`、および任意の `target_f0_hz` と `baseline_f0_hz` を書き込む。
- **グラフコンパイルと遅延補償**: [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1108-L1115) は `GraphNodeKind::VoiceConversion` のみに `VoiceConversionProcessor::from_params` を生成し、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1337-L1347) の遅延補償（PDC）と [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1970-L1989) の `process_block` でも `VoiceConversion` のみを処理している。
- **ロックフリーのライブ更新**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4137-L4210) の `set_graph_node_param` および [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1507-L1511) の `set_node_param` は `EngineCommand::SetGraphNodeParam` を通じてヒープ割り当てなしに `VoiceConversionProcessor::set_param` を呼び出す。

### 3. ノードエディタ UI と Undo/Redo

- **ツールバーとエッジ挿入**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2180-L2209) が `kind_slug(kind)` を使ってツールバーの `+` ボタンを生成し、[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L628-L637) の `INSERTABLE_EDGE_NODE_KINDS` がエッジ右クリックからの挿入対象を列挙している。
- **ノードバッジとインスペクタ**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L4719-L4781) の `dsp_node_param_summary` がノードカードのバッジ文字列を返し、[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L3603-L3639) の `render_node_param_controls` がキャンバス内インラインと右ペイン（`render_graph_inspector`）の両方のパラメータ UI を描画する。
- **Undo/Redo**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L3817-L3877) の `undo_graph` と `redo_graph` は `AudioGraphConfig` のスナップショットを `bridge.set_graph` で復元する。

## 実装すること

### 1. `GraphNodeKind::VoiceProfile` の追加と `1-in/1-out` 互換性

`GraphNodeKind` に `VoiceProfile` バリアントを追加し、TOML シリアライズ名を `"voice_profile"`、表示名を `"Voice Profile"` とする。
`ports()` は `(&["in"], &["out"])` を返し、`intermediate_kinds()` および `INSERTABLE_EDGE_NODE_KINDS` に `VoiceProfile` を含めることで、通常の `1-in/1-out` DSP ノードと同様に配線、エッジ挿入、およびノードグループへの追加・削除ができるようにする。

ノードのパラメータ検証では、`VoiceProfile` ノードの `params["profile_id"]` が存在する場合に文字列であり、かつ `is_valid_profile_id` を満たすことを要求する。
`profile_id` が存在しない場合、そのノードはニュートラルなパススルー（`VoiceConversionParams::default()`）として正当に扱う。

### 2. ノードごとのプロファイル保持と TOML 後方互換性

`VoiceProfile` ノードは `GraphNodeConfig::params` 内に `profile_id`（文字列）と任意の表示名キャッシュ `profile_name`（文字列）を保持し、さらに選択中プロファイルの DSP パラメータ（`voice_tuning_mode`、`pitch_semitones`、`formant_shift_st`、`stereo_width_pct`、`mix_pct`、`breathiness_pct`、`spectral_tilt_db`、および存在すれば `target_f0_hz` と `baseline_f0_hz`）を同期して保存する。
この構成により、`CompiledGraph::compile` がファイルシステム上の `profiles/<id>.toml` に依存せず純粋関数としてコンパイルでき、かつ古い `config.toml`（`voice_profile` ノードを持たない設定）および数値パラメータのみ、または組み込みプリセットの `profile_id` のみを持つ設定も後方互換を保って読み込める。

さらに、`CompiledGraph::compile` で `VoiceProfile` ノードの `params` に数値 DSP パラメータが未設定で `profile_id` が `BuiltInVoicePreset::parse` に一致する場合は、その組み込みプリセットの既定値で `VoiceConversionProcessor` を初期化する。
一方、既存の `apply_voice_profile_to_config` およびトップバーの `Profile:` 切り替え（`switch_profile`）は従来どおり `GraphNodeKind::VoiceConversion` のみを同期対象とし、個別にプロファイルを選択した `VoiceProfile` ノードは上書きしない。

### 3. DSP 実行、PDC、およびグリッチのないライブ更新

`CompiledGraph::compile` は `GraphNodeKind::VoiceProfile` に対しても `CompiledNode::voice_conversion` に `VoiceConversionProcessor` を確保し、`process_block` と遅延補償（`own_latency`）で `VoiceConversion` と同一の経路を通す。
これにより、オーディオブロック処理中のヒープ割り当てをゼロに保ち、レイテンシ補償も正確に機能する。

インスペクタから `VoiceProfile` ノードのプロファイルを切り替えたときは、オーディオ I/O を再起動する `set_graph` ではなく、設定上の `node.params` を更新した上で `EngineCommand::SetGraphNodeParam` を各 DSP パラメータキーに対して連続発行する。
`VoiceConversionProcessor` 内のパラメータスムージングがそのまま働くため、プロファイル切り替え時のクリックノイズや音切れを防ぐ。

### 4. ノードエディタ UI、バッジ表示、および Undo/Redo

ツールバーには `kind_slug(GraphNodeKind::VoiceProfile)`（`"vp"`、ボタン ID `"add-node-vp"`）で `+ Voice Profile` ボタンを追加する。
新規作成時、`bridge.active_profile_id()` が設定されており該当プロファイルが取得できる場合はそのプロファイルを初期選択し、未設定の場合は `profile_id` 未設定のニュートラル状態（表示 `(none)`）で生成する。

`dsp_node_param_summary` は `VoiceProfile` ノードに対して、選択中プロファイルの表示名を返す。
表示名の解決順は `node.params["profile_name"]`、次に `profile_id` に対する `BuiltInVoicePreset::parse` の `display_name()`、次に `profile_id` 本体、未設定時は `"(none)"` とする。

`render_node_param_controls` は `VoiceProfile` ノード向けにプロファイルセレクタを描画し、組み込みプリセット（`BUILT_IN_VOICE_PRESETS`）およびカスタムプロファイル一覧から選択する UI を提供する。
未生成の組み込みプリセットが選択された場合は `ensure_preset_profile` 相当の初期化を行った上でノードへ適用する。

ノードのプロファイル切り替え操作は、変更前の `AudioGraphConfig` スナップショットを `graph_undo_stack` へ 1 回積む専用メソッド（`set_voice_profile_node_with_undo`）として実装する。
したがって、プロファイル切り替えに伴う `profile_id`、`profile_name`、および複数 DSP パラメータの更新は 1 回の Undo/Redo で元の状態へ戻る。

## 実装しないこと

- `VoiceProfile` ノードのインスペクタ内に `pitch_semitones` などの個別スライダーを並べる機能（個別調整は `VoiceConversion` ノードの責務に留める）。
- `VoiceProfile` ノード上での新規プロファイル作成、リネーム、削除、または 3 秒キャリブレーション UI（これらは既存の右ペインプロファイル管理に留める）。
- `profiles/<id>.toml` のスキーマ（`VoiceProfileConfig`）自体の変更。
- `VoiceProfile` ノードと `VoiceConversion` ノードの自動統合や既存 `VoiceConversion` ノードの自動マイグレーション。

## 型とデータ構造

[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) の `GraphNodeKind` にバリアントを追加する。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphNodeKind {
    Input,
    Output,
    GainPan,
    Delay,
    VoiceConversion,
    VoiceProfile,
    NoiseGate,
    NoiseSuppressor,
    Equalizer,
    Compressor,
    Limiter,
    Splitter,
    Mixer,
    BinauralPanner,
}
```

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) には、単一の `VoiceProfile` ノードへ検証済み `VoiceProfileConfig` を適用する純粋関数を追加する。

```rust
/// Applies a validated [`VoiceProfileConfig`] to a single `VoiceProfile` node
/// without modifying `config.active_profile` or other nodes.
pub fn apply_voice_profile_to_node(
    config: &VoxidConfig,
    node_id: &str,
    profile: &VoiceProfileConfig,
) -> Result<VoxidConfig, EditError>;
```

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) には、オーディオ I/O を再起動せずに `EngineCommand::SetGraphNodeParam` でライブ更新し、Undo スタックへ 1 ステップとして積むメソッドを追加する。

## 不変条件

- `I1`: `GraphNodeKind::VoiceProfile.ports()` は `(&["in"], &["out"])` を返し、`is_group_compatible_node_kind(GraphNodeKind::VoiceProfile)` は常に `true` である。
- `I2`: `GraphNodeKind::VoiceProfile` は `"voice_profile"` として TOML へ往復シリアライズでき、`VoiceProfile` ノードを含まない従来の `AudioGraphConfig` は変更前と同一にデシリアライズおよび検証される。
- `I3`: `VoiceProfile` ノードの `params["profile_id"]` が存在するとき、その値は文字列かつ `is_valid_profile_id` を満たさなければならず、不正な値（空文字列や `../` を含む値など）を含むグラフは検証で拒否される。
- `I4`: `apply_voice_profile_to_node` で特定の `VoiceProfile` ノードへプロファイルを適用したとき、対象ノードの `profile_id` と同期 DSP パラメータのみが更新され、`config.active_profile`、他の `VoiceProfile` ノード、および `VoiceConversion` ノードは変化しない。
- `I5`: `dsp_node_param_summary` は `VoiceProfile` ノードに対して、設定されたプロファイル名（`profile_name`、組み込みプリセットの `display_name()`、または `profile_id`）を返し、未設定時は `"(none)"` を返す。
- `I6`: `CompiledGraph::compile` は `VoiceProfile` ノードに対して `VoiceConversionProcessor` を割り当て、`enabled = true` かつ `bypass = false` のときに遅延補償（`own_latency`）へそのレイテンシを含め、`process_block` 中にヒープ割り当てを行わない。
- `I7`: `VoiceProfile` ノードのプロファイル変更を `set_voice_profile_node_with_undo` で実行したとき、変更前の `profile_id` と同期 DSP パラメータが 1 回の `undo_graph` で復元され、1 回の `redo_graph` で再適用される。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `GraphNodeKind::VoiceProfile` を含む空または既存のノードグループへ挿入 | `(&["in"], &["out"])` として受け入れられ、グループ構成が検証を通過する | `I1` |
| `VoiceProfile` ノードを持たない従来の `config.toml` を読み込み | 既存のノード構成とパラメータが欠落なく復元される | `I2` |
| `params["profile_id"] = "../secret"` を持つ `VoiceProfile` ノードを検証 | `GraphValidationError::InvalidParameter` で拒否される | `I3` |
| 2 つの `VoiceProfile` ノードがある状態で一方のみを `ikemen-voice` へ変更 | 他方の `VoiceProfile` ノードと `config.active_profile` は変更されない | `I4` |
| `profile_id = "moe-voice"` で `profile_name` 未設定のノードを `dsp_node_param_summary` へ渡す | `Some("萌え声")` を返す | `I5` |
| `VoiceProfile` ノードを `enabled = true` かつ `bypass = false` で `CompiledGraph::compile` へ渡す | `own_latency` が `VoiceConversionProcessor::latency_samples` と一致する | `I6` |
| `VoiceProfile` ノードのプロファイルを変更した直後に `undo_graph` を 1 回呼ぶ | 変更前の `profile_id` と DSP パラメータが 1 ステップで戻る | `I7` |

## 受けいれ条件

- `A1`: ノードエディタのツールバーに `+ Voice Profile` ボタン（`add-node-vp`）が表示され、クリックで `VoiceProfile` ノードをキャンバスへ追加でき、エッジのコンテキストメニューからも挿入できる。
- `A2`: `VoiceProfile` ノードのインラインインスペクタおよび右ペインインスペクタに組み込みプリセットとカスタムプロファイルの一覧が表示され、選択するとノードバッジに選択中のプロファイル名が表示される。
- `A3`: `VoiceProfile` ノードを他の `1-in/1-out` ノードと同様に配線およびノードグループへドラッグ＆ドロップで組み込める。
- `A4`: オーディオエンジン稼働中に `VoiceProfile` ノードのプロファイルを切り替えてもオーディオ I/O が再起動せず、音切れやクリックノイズなしに DSP パラメータが切り替わる。
- `A5`: プロファイル切り替え後に `Undo` および `Redo` を実行すると、プロファイル選択状態と DSP パラメータが 1 ステップで往復する。

## テスト設計

- **ユニットテスト（`voxid`）**:
  - `adr0122_i1_i2_voice_profile_kind_ports_and_toml_roundtrip`: `GraphNodeKind::VoiceProfile` の `ports()`、グループ互換性、TOML 往復、およびレガシー設定読み込みを検証する。
  - `adr0122_i3_rejects_invalid_profile_id`: 不正な `profile_id`（空文字、パストラバーサル、非文字列）が `GraphValidationError::InvalidParameter` で拒否されることを検証する。
  - `adr0122_i4_apply_profile_to_node_is_isolated`: 複数 `VoiceProfile` ノードと `VoiceConversion` ノード混在時に 1 ノードのみ更新されることを検証する。
  - `adr0122_i6_compiled_graph_latency_and_live_param`: `VoiceProfile` ノードの遅延補償と `set_node_param` による更新を検証する。
- **GUI テスト（`voxid-gui`）**:
  - `adr0122_i5_a1_a2_toolbar_add_and_badge_display`: `+ Voice Profile` ボタンによる追加、インスペクタでのプロファイル選択、および `dsp_node_param_summary` のバッジ表示を検証する。
  - `adr0122_i7_a5_undo_redo_voice_profile_selection`: プロファイル選択変更に対する `undo_graph` / `redo_graph` の 1 ステップ復元を検証する。
  - `adr0122_a3_group_drop_voice_profile_node`: `VoiceProfile` ノードのグループ挿入と解除を検証する。
- **手動確認（`A4`）**:
  - オーディオエンジン稼働中に `VoiceProfile` ノードを `萌え声` と `イケボ` の間で切り替え、オーディオ I/O 再起動が発生せず音切れなく音質が切り替わることを確認する。

## トレードオフ

`VoiceConversion` ノードに `profile_id` 選択 UI を追加する案ではなく、独立した `GraphNodeKind::VoiceProfile` ノードを設ける設計を選んだ。
`VoiceConversion` はトップバーの `Profile:` と同期し、さらに全パラメータの個別スライダーとキャリブレーション UI を持つノードであるため、プロファイル適用専用の軽量ノードを分ける方がインスペクタの責務とツールバーからの発見性が明確になる。
一方で、`GraphNodeKind` のバリアントが増えるため `graph.rs`、`compiled_graph.rs`、および `node_editor.rs` の網羅分岐に `VoiceProfile` を追加する保守コストが生じる。

また、ノードの `params` に `profile_id` だけでなく解決済みの DSP パラメータも同期保存する設計を選んだ。
これにより `CompiledGraph::compile` がディスク I/O なしの純粋な変換に留まり、リアルタイムの `SetGraphNodeParam` 経路を再利用できる一方、外部で `profiles/<id>.toml` を編集した際に既存ノードへ自動反映されない制約が残る（再選択で同期する）。

## 参考文献

- [ADR 0038](0038-voice-conversion-engine-and-profile-management.md): ボイスプロファイル（`VoiceProfileConfig`）と `VoiceConversionParams` の仕様
- [ADR 0051](0051-insert-node-on-edge-context-menu.md): エッジコンテキストメニューからの `1-in/1-out` ノード挿入（`INSERTABLE_EDGE_NODE_KINDS`）
- [ADR 0059](0059-glitch-free-voice-profile-switching.md): オーディオ I/O 無停止でのライブパラメータ更新（`SetGraphNodeParam`）
- [ADR 0069](0069-voice-profile-moe-preset.md): 組み込みボイス変換プリセット（`BuiltInVoicePreset`）
- [ADR 0083](0083-voice-profile-ikemen-preset.md): `IkemenSampled` プリセットとターゲット F0 仕様
- [ADR 0085](0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md): ボイス変換表現パラメータ仕様
