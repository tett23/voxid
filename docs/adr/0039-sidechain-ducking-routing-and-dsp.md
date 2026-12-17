# ADR 0039: サイドチェインダッキングのルーティングとリアルタイム DSP

Status: accepted-pending

## 文脈

[docs/roadmap.md](../roadmap.md) の `v1.0.0-rc.2` では、マイク入力などの指定チャンネルの発話をトリガーとして、BGM やゲーム音声など他の入力チャンネルまたは出力バスの音量を自動的に下げるサイドチェインダッキングが求められている。配信や通話の現場では、発話が始まった瞬間に背景音を素早く減衰させ、発話が終わった後に一定のホールド時間を経て滑らかに元の音量へ戻す自動制御が不可欠である。

現在の `voxid` には手動フェーダー、センドルーティング、および単一ノード内での `Compressor`・`Limiter`・`NoiseGate`・`Equalizer` 処理は存在するが、別チャンネルまたは別バスの音声レベルを参照してターゲット側のゲインを動的に減衰させるクロスチャンネル制御の仕組みがない。本 ADR では、プレーンテキスト設定 `config.toml` への永続化、`AudioGraph` および `CompiledAudioGraph` におけるゼロアロケーションのエンベロープ追従とゲインリダクション、ならびに GUI インスペクタ／ミキサー操作と `voxid ducking` CLI コマンドの仕様を定める。

## 調査した事項

`.worktrees/adr-proposals` の現在の実装を確認し、以下の事実を把握した。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoxidConfig`（18〜45 行目）は `inputs`、`outputs`、`groups`、`sends`、`graph`、`howling_guard`、`recording` などを `config.toml` としてシリアライズ・デシリアライズするが、サイドチェインダッキング用の設定フィールドは存在しない。
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)（531 行目）の `AudioGraph::process_block` および [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)（540 行目）の `CompiledAudioGraph::process_block` はトポロジカルソート済みのノードを順次実行し、各入力デバイスと出力バスのステレオフレーム列をブロック単位で処理している。
- [crates/voxid/src/profiler/alloc.rs](../../crates/voxid/src/profiler/alloc.rs)（32 行目）の `CountingAllocator` は、オーディオスレッド（`ThreadKind::AudioRealtime`）およびスレッドローカル計測中のヒープ割り当て・解放回数をロックなしで記録できる。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（4153 行目）の `render_inspector` とミキサー画面では選択中チャンネルや出力バスの詳細パラメータを編集でき、[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs)（46 行目）の `Command` enum は `status`、`devices`、`group`、`send`、`bus`、`snapshot`、`monitor` などのサブコマンドを `clap` で定義している。

## 実装すること

本 ADR では、設定モデル、リアルタイム DSP 処理、および GUI／CLI 操作の 3 領域を実装する。

### 1. 設定モデルと `config.toml` 永続化（`crates/voxid/src/config.rs`）

`VoxidConfig` に `#[serde(default)] pub ducking: Vec<SidechainDuckingConfig>` を追加し、複数のダッキングルールを `[[ducking]]` テーブル配列として `config.toml` へ平文保存する。各ルールは一意な `id`、有効フラグ `enabled`、トリガー入力 ID `trigger_source_id`、減衰対象 `target_id`（入力チャンネル ID または出力バス ID を表す `DuckingTarget`）、しきい値 `threshold_db`、減衰量または圧縮比を表す `range_db` および `ratio`、ならびに `attack_ms`、`hold_ms`、`release_ms` を保持する。

設定検証（`VoxidConfig::validate`）では、`id` の重複禁止、`trigger_source_id` が有効な `inputs` に存在すること、`target_id` が有効な `inputs` または `outputs` に存在すること、自己参照（`trigger_source_id == target_id` が同一入力を指す場合）の禁止、および各数値パラメータが定義範囲内であることを検証する。

### 2. ゼロアロケーションのエンベロープ追従とゲインリダクション（`AudioGraph` / `CompiledAudioGraph`）

`AudioGraph::process_block` と `CompiledAudioGraph::process_block` の双方において、トリガーチャンネルのブロック内信号をターゲット側の最終ゲイン適用より前に検出し、ステレオ RMS またはピークレベルからエンベロープフォロワを更新する。トリガーレベルが `threshold_db` を上回ると `attack_ms` に従う係数で目標ゲインリダクション量へ追従し、下回った後は `hold_ms` に相当するサンプル数だけ減衰を維持してから `release_ms` に従ってユニティゲイン（`1.0`）へ復帰する。

ターゲット側のゲインリダクション計算は、しきい値超過量と `ratio` および最大減衰量 `range_db`（`-60.0..=0.0` dB のクランプ範囲）を用いてサンプルごとに平滑化した線形ゲインをターゲットのバッファへ乗算することで行う。これらの状態変数（エンベロープ値、ホールド残サンプル数、現在適用ゲイン、事前計算済みアタック／リリース係数）はすべてグラフコンパイル時または初期化時に固定長フィールドとして確保し、`process_block` 実行中は `CountingAllocator` による計測でヒープ割り当て・解放が 0 回であることを保証する。

### 3. GUI 操作と `voxid ducking` CLI（`crates/voxid-gui`, `crates/voxid-cli`）

GUI では、左サイドバーまたはミキサーで選択されたターゲット（入力チャンネルまたは出力バス）のインスペクタ（`render_inspector`）およびミキサーストリップ上にサイドチェインダッキング設定セクションを設ける。ユーザーは GUI からダッキングルールの追加・削除、有効／無効切り替え、トリガー入力の選択、ならびに `threshold_db`、`range_db`、`ratio`、`attack_ms`、`hold_ms`、`release_ms` の調整を行え、変更は即座に `config.toml` 保存とオーディオスレッドへの反映（グラフ再コンパイルまたはライブパラメータ更新）に結びつく。

CLI では、`crates/voxid-cli/src/main.rs` に `ducking` サブコマンドを追加し、ルール一覧表示（`list`）、追加（`add`）、パラメータ更新（`set`）、有効化／無効化（`enable` / `disable`）、および削除（`remove`）を提供する。各変更コマンドは既存の `modify_and_sync` 経路を通じて `config.toml` を更新し、稼働中のエンジンへ同期する。

## 実装しないこと

- サイドチェイン検出段へのバンドパス／ハイパスフィルタ（サイドチェイン EQ）の組み込み（将来の拡張とする）。
- ルックアヘッド遅延バッファを用いた先読みダッキング（ゼロレイテンシのリアルタイムエンベロープ追従のみを対象とする）。
- 複数トリガーの論理 OR／加重和による単一ルール内マルチトリガー合成（複数ルールを独立して適用する）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) にダッキング対象と設定構造体を追加する。

```rust
/// Attenuation target for a sidechain ducking rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum DuckingTarget {
    Input(String),
    OutputBus(String),
}

/// Sidechain ducking rule persisted in `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SidechainDuckingConfig {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub trigger_source_id: String,
    pub target_id: DuckingTarget,
    pub threshold_db: f32,
    pub range_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
}
```

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) および [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs) では、コンパイル済みルール状態 `CompiledDuckingRule` を固定長プリミティブのみで保持し、ブロック処理中に動的コレクションを操作しない。

```rust
/// Precomputed, zero-allocation runtime state for one sidechain ducking rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompiledDuckingRule {
    pub trigger_input_index: usize,
    pub target_kind: CompiledDuckingTarget,
    pub enabled: bool,
    pub threshold_linear: f32,
    pub min_gain_linear: f32,
    pub ratio: f32,
    pub attack_coeff: f32,
    pub release_coeff: f32,
    pub hold_samples: u32,
    pub envelope: f32,
    pub hold_remaining: u32,
    pub current_gain: f32,
}
```

## CLI の呼び出しとヘルプ

`voxid ducking` サブコマンドを追加する。主な呼び出し構文と実行例は以下の通りである。

```text
voxid ducking list
voxid ducking add --id mic-ducks-bgm --trigger mic-1 --target bus:bgm --threshold-db -30 --range-db -18 --ratio 4.0 --attack-ms 10 --hold-ms 150 --release-ms 300
voxid ducking set mic-ducks-bgm --threshold-db -26 --range-db -12
voxid ducking enable mic-ducks-bgm
voxid ducking disable mic-ducks-bgm
voxid ducking remove mic-ducks-bgm
```

`voxid ducking --help` の出力は次の形式とする。

```text
Manage sidechain ducking rules

Usage: voxid ducking <COMMAND>

Commands:
  list     List configured sidechain ducking rules
  add      Add a new sidechain ducking rule
  set      Update parameters of an existing ducking rule
  enable   Enable a sidechain ducking rule
  disable  Disable a sidechain ducking rule
  remove   Remove a sidechain ducking rule
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## 不変条件

- `I1`: `SidechainDuckingConfig` を含む `VoxidConfig` は `config.toml` へのシリアライズとデシリアライズの往復で同値性を保ち、`VoxidConfig::validate` はトリガー不在、ターゲット不在、自己参照、およびパラメータ範囲外の設定をすべて拒否する。
- `I2`: `AudioGraph::process_block` と `CompiledAudioGraph::process_block` は有効なダッキングルールを含むグラフを `CountingAllocator` 計測下でヒープ割り当て・解放 0 回で実行し、非有限値入力を受けても常に有限値（`is_finite()`）のみを出力する。
- `I3`: トリガー入力レベルが `threshold_db` 未満のときターゲット出力はユニティゲイン（減衰なし）に保たれ、`threshold_db` を超える入力では `attack_ms`・`hold_ms`・`release_ms` に従って `range_db`（`min_gain_linear`）を下限とするゲインリダクションが適用され、無音復帰後 `hold_ms + release_ms` 経過でユニティゲインへ戻る。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空の `ducking` 配列を含む `VoxidConfig` を往復変換する | デシリアライズ後の `ducking` が空配列として一致し、ターゲット出力は無変化となる | `I1, I3` |
| `trigger_source_id == target_id`（同一入力）や存在しない ID を含む `SidechainDuckingConfig` を検証する | `VoxidConfig::validate` が設定エラーを返す | `I1` |
| 1 件以上の有効なダッキングルールを含むグラフで `process_block` を連続実行する | `CountingAllocator` のオーディオ計測で alloc 0 回・dealloc 0 回、出力はすべて有限値となる | `I2` |
| トリガーが `threshold_db` 未満の定常信号を入力する | ターゲット出力の振幅が未ダッキング時と一致する（ゲイン `1.0`） | `I3` |
| トリガーに `threshold_db` 超過のバースト信号を入力した後に無音へ戻す | アタック後にターゲットが `range_db` 以上減衰せず制限範囲内で減衰し、ホールド・リリース後にユニティゲインへ復帰する | `I2, I3` |

## 受けいれ条件

- `A1` (`adr0039_a1_config_roundtrip_and_validation`): `SidechainDuckingConfig` の `config.toml` 往復永続化、必須 ID の存在検証、自己参照禁止、およびパラメータ境界検証が単体テストで検証される。
- `A2` (`adr0039_a2_zero_alloc_envelope_and_gain_reduction`): `AudioGraph` および `CompiledAudioGraph` が `CountingAllocator` 下で 0 alloc でダッキングを実行し、トリガー発話時の減衰、ホールド維持、およびリリース復帰が仕様通り動作することが検証される。
- `A3` (`adr0039_a3_gui_controls_and_cli_ducking_commands`): GUI インスペクタ／ミキサー上のダッキング操作が設定とエンジンへ反映され、`voxid ducking` CLI サブコマンド（`list`, `add`, `set`, `enable`, `disable`, `remove`）が `config.toml` を正しく更新することが検証される。

## テスト設計

- `adr0039_i1_a1_ducking_config_toml_roundtrip_and_validation`: `VoxidConfig` における `[[ducking]]` の TOML 往復、空・単一・複数ルール、存在しないトリガー／ターゲット ID、自己参照、および境界外パラメータの検証エラーを確認する（`I1`, `A1`）。
- `adr0039_i2_a2_zero_alloc_ducking_dsp_with_counting_allocator`: `CountingAllocator` を有効にしたスレッド上で `AudioGraph::process_block` と `CompiledAudioGraph::process_block` を多数ブロック実行し、ヒープ割り当て・解放 0 回と NaN／Inf 入力に対する有限値出力を検証する（`I2`, `A2`）。
- `adr0039_i3_a2_ducking_attack_hold_release_and_range_bounds`: しきい値未満信号、しきい値超過バースト信号、および後続無音区間を入力し、アタック減衰量、ホールド時間維持、`range_db` 下限クランプ、およびリリース後のユニティ復帰を検証する（`I3`, `A2`）。
- `adr0039_a3_gui_inspector_and_cli_ducking_crud`: `voxid-gui` テストでインスペクタ／ミキサーのダッキング設定変更が状態へ反映されること、および `voxid-cli` テストで `voxid ducking add/set/enable/disable/remove/list` が `config.toml` を期待通り更新することを検証する（`A3`）。

## トレードオフ

- ルックアヘッド遅延を入れないゼロレイテンシ検出を採用したため、極端な急峻トランジェントの先頭数サンプルはアタック時間に応じて通過するが、ライブ配信・通話用途で最も重要な低遅延性と既存グラフのレイテンシ予算を損なわない。
- 複数ルールが同一ターゲットを指す場合は各ルールのゲインリダクションを乗算（または最小ゲイン選択）で合成する単純なモデルとし、複雑なサイドチェインマトリクスを避けてオーディオスレッドの計算量をルール数に対して線形かつ定数メモリに抑えている。

## 参考文献

- [docs/roadmap.md](../roadmap.md)
- [ADR 0011: ノードエディタと有向音声グラフ](0011-node-editor-audio-graph.md)
- [ADR 0017: 組み込みプロファイラとテレメトリ](0017-embedded-profiler-and-telemetry.md)
- [ADR 0037: ノードエディタの DSP パラメータ制御とリアルタイム DSP 処理](0037-node-editor-dsp-parameter-controls-and-processing.md)
