# ADR 0001: クレート分割構成、プレーンテキスト TOML 設定管理、および CLI 基盤

Status: accepted-pending

## 文脈

`voxid` は現在、単一の Rust クレートとして構成されており、`src/main.rs` に最小限のエントリポイントのみが存在する。
しかし、今後の開発では GPUI を用いたデスクトップアプリケーションに加えて、外部の Rust プログラムから音声処理とデバイス制御を利用できるライブラリ API と、ヘッドレス環境やスクリプトから操作できる CLI を同時に提供する必要がある。

単一クレートのまま GPUI や CLI パーサの依存関係を追加すると、ライブラリとして `voxid` を利用したい外部プログラムにも GUI ツールキットのビルド依存が強制される。
また、音声ミキサーの状態、仮想デバイス構成、および変換プロファイルをバイナリ形式や不透明なデータベースで保存すると、Git による差分管理やテキストエディタでの直接編集が困難になる。

そのため、コアライブラリとバイナリ群の責務を明確に分離し、Git で差分管理できる決定論的なプレーンテキスト設定形式と、それを操作する CLI の仕様を実装に先立って定義する。

## 調査した事項

`.worktrees/adr-proposals/Cargo.toml` を確認したところ、パッケージ名 `voxid`、バージョン `0.1.0`、Rust edition `2024`、ライセンス `MIT` の単一クレートとして定義されており、外部依存クレートはまだ追加されていない。

`.worktrees/adr-proposals/src/main.rs` および `docs/specifications.md` を確認したところ、現在は標準出力へ `voxid` を出力して終了する最小構成であり、ライブラリクレート `src/lib.rs` や設定ファイル読み込み処理は未実装である。

`docs/roadmap.md` を確認したところ、`v1.0.0-rc.1` の項目としてライブラリとバイナリの分離構成、プレーンテキストによる設定管理、CLI 版の実装、および GPUI アプリケーションの骨格が挙げられており、プレーンテキスト設定フォーマットの選定が未決事項として残されている。

## 実装すること

リポジトリルートを Cargo ワークスペースへ移行し、責務ごとに 3 つのクレートへ分割する。
コアライブラリを `crates/voxid`（クレート名 `voxid`）に配置し、設定モデル、TOML の読み書き、整合性検証、ミキサー状態操作、および仮想デバイス制御の抽象化を提供する。
`crates/voxid` は OS 固有のファイルシステムやオーディオ API に直接依存せず、`wasm32-unknown-unknown`（ブラウザ試用向け）および `wasm32-wasip2`（WASI 向け）ターゲットでビルドおよびテストできる構成とする。
CLI バイナリを `crates/voxid-cli`（クレート名 `voxid-cli`、生成バイナリ名 `voxid`）に配置し、`voxid` ライブラリのみに依存してサブコマンドを実装する。
GUI バイナリの受け皿として `crates/voxid-gui`（クレート名 `voxid-gui`、生成バイナリ名 `voxid-gui`）を配置し、`voxid` ライブラリと GPUI に依存する構成とする。

設定形式には TOML を採用し、メイン設定ファイル `config.toml`、スナップショットファイル `snapshots/<id>.toml`、およびプロファイルファイル `profiles/<id>.toml` として保存する。
シリアライズ時には各エンティティを安定した識別子の昇順に整列し、同一の論理状態から常にバイト単位で同一の TOML 文字列を生成する。
ファイルへの書き出しは同一ディレクトリ内の一時ファイルへ書き込んだ後にアトミックなリネームを行い、書き込み途中の破損を防ぐ。

CLI にはグローバルオプション `--config <PATH>`（環境変数 `VOXID_CONFIG` 対応）を設け、`status`、`devices`（`list`、`add`、`remove`、`enable`、`disable`、`gain`）、`snapshot`（`apply`）、および `run` サブコマンドを実装する。

## 実装しないこと

本 ADR では、実音声ドライバ（CoreAudio や仮想オーディオドライバ）への接続実装やリアルタイム音声信号処理アルゴリズムの詳細は実装しない。
GUI 画面の具体的なレイアウトや波形描画の実装も対象外とし、`voxid-gui` はワークスペース構成上の最小限のスケルトンに留める。
設定ファイルのマイグレーション機能は `schema_version = 1` の検証のみを実装し、旧バージョンからの自動変換は対象外とする。

## 型とデータ構造

コアライブラリ `crates/voxid` に定義する設定およびドメインモデルの主要な型は次のとおりである。

```rust
use serde::{Deserialize, Serialize};

/// 設定ファイル全体のルート構造体。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoxidConfig {
    pub schema_version: u32,
    pub audio: AudioSettings,
    #[serde(default)]
    pub active_snapshot: Option<String>,
    #[serde(default)]
    pub active_profile: Option<String>,
    #[serde(default)]
    pub inputs: Vec<InputDevice>,
    #[serde(default)]
    pub outputs: Vec<OutputDevice>,
    #[serde(default)]
    pub groups: Vec<ChannelGroup>,
    #[serde(default)]
    pub sends: Vec<MixerSend>,
}

/// 音声処理の基本設定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioSettings {
    pub sample_rate: u32,
    pub buffer_frames: u32,
}

/// 入力デバイスの設定とミキサーパラメータ。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputDevice {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub driver_device: Option<String>,
    pub gain_db: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub phase_invert: bool,
    pub delay_ms: f32,
    pub bypass: bool,
}

/// 出力バスまたは出力デバイスの設定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputDevice {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub driver_device: Option<String>,
    pub gain_db: f32,
    pub mute: bool,
}

/// 複数チャンネルを束ねるグループの種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    Dca,
    Link,
}

/// 複数チャンネルを束ねるグループ定義。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelGroup {
    pub id: String,
    pub name: String,
    pub kind: GroupKind,
    #[serde(default)]
    pub member_ids: Vec<String>,
    pub gain_db: f32,
    pub mute: bool,
}

/// センドのフェーダー位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendTap {
    PreFader,
    PostFader,
}

/// 入力から出力バスへのセンド設定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerSend {
    pub input_id: String,
    pub output_id: String,
    pub level_db: f32,
    pub tap: SendTap,
    pub enabled: bool,
}

/// ミキサー状態を一括で切り替えるスナップショット定義。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerSnapshot {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub inputs: Vec<InputDevice>,
    #[serde(default)]
    pub outputs: Vec<OutputDevice>,
    #[serde(default)]
    pub groups: Vec<ChannelGroup>,
    #[serde(default)]
    pub sends: Vec<MixerSend>,
}

/// 声変換パラメータを保持するプロファイル定義。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceProfile {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub stages: Vec<PipelineStageConfig>,
}

/// パイプライン内の処理ステージ設定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineStageConfig {
    pub id: String,
    pub kind: String,
    pub enabled: bool,
    #[serde(default)]
    pub params: std::collections::BTreeMap<String, toml::Value>,
}
```

## CLI の呼び出しとヘルプ

CLI バイナリ `voxid` の呼び出し構文と実行例は次のとおりである。

```text
voxid [--config <PATH>] <COMMAND>

実行例:
  voxid status
  voxid --config ./config.toml devices list --kind input
  voxid devices add --kind input --id mic-main --name "Main Mic"
  voxid devices disable --id mic-main
  voxid devices enable --id mic-main
  voxid devices gain --id mic-main --db -6.0
  voxid devices remove --id mic-main
  voxid snapshot apply stream-default
  voxid run
```

`voxid --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Virtual audio device and mixer CLI for voxid

Usage: voxid [OPTIONS] <COMMAND>

Commands:
  status    Show current configuration and device status
  devices   Manage input and output devices
  snapshot  Manage and apply mixer snapshots
  run       Run the headless audio routing daemon
  help      Print this message or the help of the given subcommand(s)

Options:
  -c, --config <PATH>  Path to config.toml [env: VOXID_CONFIG=]
  -h, --help           Print help
  -V, --version        Print version
```

`voxid devices --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Manage input and output devices

Usage: voxid devices <COMMAND>

Commands:
  list     List configured input and output devices
  add      Add an input or output device
  remove   Remove a configured device
  enable   Enable a configured device
  disable  Disable a configured device
  gain     Set device volume gain in dB
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid snapshot --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Manage and apply mixer snapshots

Usage: voxid snapshot <COMMAND>

Commands:
  apply  Apply a saved snapshot to the current configuration
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## 不変条件

- `I1`: 妥当な `VoxidConfig` を TOML へシリアライズして再度デシリアライズした結果は、元の `VoxidConfig` と等しい。
- `I2`: 同一のエンティティ集合を持つ `VoxidConfig` は、内部配列の登録順序に関わらずシリアライズ結果の文字列が完全に一致する。
- `I3`: `VoxidConfig` 内のすべての `InputDevice` と `OutputDevice` の `id` は空文字列ではなく、入力デバイス集合および出力デバイス集合のそれぞれにおいて一意である。
- `I4`: すべての `MixerSend` が持つ `input_id` と `output_id` は、同一 `VoxidConfig` 内の `inputs` と `outputs` に存在する。
- `I5`: すべての `ChannelGroup` が持つ `member_ids` の各要素は、同一 `VoxidConfig` 内の `inputs` または `outputs` に存在する。
- `I6`: 存在しないデバイス `id` に対する `devices remove`、`devices enable`、`devices disable`、および存在しないスナップショット `id` に対する `snapshot apply` はエラーを返し、対象の設定ファイルを変更しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空のデバイス配列とセンド配列を持つ最小の `VoxidConfig` | シリアライズとデシリアライズが成功し元の値と一致する | I1, I2 |
| 1 件の `InputDevice` と 1 件の `OutputDevice` を逆順で追加した 2 つの `VoxidConfig` | シリアライズ結果の TOML 文字列がバイト単位で一致する | I2 |
| `id` が空文字列の `InputDevice` を含む `VoxidConfig` | 検証がエラーを返す | I3 |
| 同じ `id` を持つ 2 件の `InputDevice` を含む `VoxidConfig` | 検証がエラーを返す | I3 |
| 存在しない `output_id` を参照する `MixerSend` を含む `VoxidConfig` | 検証がエラーを返す | I4 |
| 存在しないメンバー `id` を参照する `ChannelGroup` を含む `VoxidConfig` | 検証がエラーを返す | I5 |
| 存在しない `id` を指定した `devices enable` または `snapshot apply` | 非ゼロ終了コードでエラーを返し `config.toml` の内容を変更しない | I6 |

## 受けいれ条件

- `A1`: `cargo test --workspace` が成功し、`voxid`、`voxid-cli`、`voxid-gui` の 3 クレートがビルドできる。
- `A2`: `voxid` クレートが GPUI および `clap` に依存せず、外部の Rust プログラムから設定読み込み、検証、シリアライズ API を呼び出せる。
- `A3`: `voxid --help`、`voxid devices --help`、`voxid snapshot --help` が定義どおりのサブコマンドとオプションを含むヘルプを出力し、終了コード 0 で終了する。
- `A4`: `voxid devices add`、`list`、`disable`、`enable`、`remove`、`status`、および `snapshot apply` を実行したとき、設定ファイルが TOML 形式で決定論的に更新される。
- `A5`: `voxid run` が設定ファイルを読み込んで検証したうえでヘッドレス実行ループを開始し、終了シグナル受信時に正常終了する。

## テスト設計

単体テストおよび結合テストでは、不変条件 `I1` から `I6` と受けいれ条件 `A1` から `A5` に対応するテスト関数を次の命名規則で実装する。

- `adr0001_i1_config_toml_roundtrip`: 空構成および複数デバイスを含む `VoxidConfig` の TOML 往復変換を検証する。
- `adr0001_i2_deterministic_serialization_order`: `inputs`、`outputs`、`groups`、`sends` の並び順を入れ替えた 2 つの構成から同一の TOML 出力が得られることを検証する。
- `adr0001_i3_rejects_empty_or_duplicate_device_ids`: 空の `id` および重複した `id` を持つデバイス定義が検証で拒否されることを検証する。
- `adr0001_i4_rejects_dangling_mixer_send_references`: 存在しない `input_id` または `output_id` を参照する `MixerSend` が検証で拒否されることを検証する。
- `adr0001_i5_rejects_dangling_group_member_references`: 存在しないデバイス `id` を参照する `ChannelGroup` が検証で拒否されることを検証する。
- `adr0001_i6_unknown_target_preserves_config_file`: 存在しないデバイスやスナップショットを指定した操作がエラーとなり、一時ディレクトリ上の `config.toml` が変更されないことを検証する。
- `adr0001_a1_a2_core_library_without_gui_dependencies`: `voxid` クレート単体での設定操作および依存グラフに GUI クレートが含まれないことを検証する。
- `adr0001_a3_cli_help_outputs`: `voxid --help`、`voxid devices --help`、`voxid snapshot --help` の出力文字列と終了コードを検証する。
- `adr0001_a4_cli_device_and_snapshot_lifecycle`: 一時ディレクトリ上で `devices add`、`list`、`disable`、`enable`、`remove`、`status`、および `snapshot apply` を連続実行し、出力と `config.toml` の更新内容を検証する。
- `adr0001_a5_cli_run_validates_config`: 不正な設定ファイルでは `voxid run` が起動せずエラー終了し、正常な設定ファイルでは起動フェーズを通過することを検証する。

## トレードオフ

単一クレート構成を維持する案と比較すると、Cargo ワークスペースによる 3 クレート分割は初期のディレクトリ構成がやや増える。
しかし、ライブラリ利用者が GPUI や CLI パーサの依存を引き込まずに済み、ビルド時間とバイナリサイズの増大を防げるため、ワークスペース分割を採用する。

設定フォーマットとして JSON や YAML を採用する案と比較すると、JSON はコメントを書けず末尾カンマも許容されないため人手での編集や Git の差分確認に向かない。
また、YAML は暗黙の型変換やインデント依存による記述ミスが起きやすい。
TOML はコメントと明確なセクション構造を持ち、Rust エコシステムで標準的に使われているため、プレーンテキスト設定形式として TOML を採用する。

## 参考文献

なし
