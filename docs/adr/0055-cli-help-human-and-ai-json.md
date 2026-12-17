# ADR 0055: `voxid help` コマンドによる人間向け・AI 向け構造化 JSON ヘルプ出力

Status: accepted-pending

## 文脈

現状、`voxid` CLI（[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs)）は `clap` の自動生成 `--help` および組み込み `help` サブコマンドのみに依存しており、出力は人間向けのプレーンテキストに限られる。そのため、AI エージェントや自動化スクリプトがサブコマンドの階層、引数、オプション、および使用例を取得するには、非構造化テキストをパースする脆弱な処理が必要になる。

さらに、ネストしたサブコマンド（例: `voxid devices gain` や `voxid perf report`）の仕様を、設定ファイルやデーモン起動状態に依存せず機械可読な形式で取得する手段がない。そこで本 ADR では、`voxid help [<SUBCOMMAND>...] [--human | --ai]` を独立した明示コマンドとして実装し、人間向けヘルプテキストと AI 向け構造化 JSON を切り替えて標準出力へ返す仕様を定める。

## 調査した事項

`.worktrees/adr-proposals` のコードベースを調査し、以下の事実を確認した。

- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L27-L45) の `Cli` 構造体は `#[derive(Debug, Parser)]` で定義され、フィールドは `config: Option<PathBuf>` と `#[command(subcommand)] command: Command` のみである。独自の `help` サブコマンドや `--human` / `--ai` フラグは定義されていない。
- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L47-L119) の `Command` 列挙型は `#[derive(Debug, Subcommand)]` で定義され、`Status`、`Devices`、`Group`、`Send`、`Bus`、`Snapshot`、`Profile`、`Monitor`、`Run`、`Driver`、`Service`、`Perf`、`Record`、`Ducking` の 14 個のバリアントを持つ。`Help` バリアントが存在しないため、`clap` の自動生成 `help` サブコマンドのみに依存している。
- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L121-L244) には `RecordCommand` や `DevicesCommand`（`Gain` 等）のネストしたサブコマンドが定義されており、他モジュールにも `perf_cmd::PerfCommand`（[crates/voxid-cli/src/perf_cmd.rs](../../crates/voxid-cli/src/perf_cmd.rs#L49-L59) の `Report` 等）、`driver_cmd::{DriverCommand, ServiceCommand}`、`engine_cmd::{BusCommand, MonitorCommand}`、`mixer_cmd::{GroupCommand, SendCommand, SnapshotCommand, DuckingCommand}`、`profile_cmd::ProfileCommand` が定義されている。
- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L299-L316) の `main` 関数は `Cli::parse()` で引数を解釈し、`Command::Driver`・`Command::Service` 以外を `run_command(&path, other)` に渡して、失敗時に `eprintln!("voxid: error: {error}")` と `ExitCode::FAILURE` を返す。
- [crates/voxid-cli/Cargo.toml](../../crates/voxid-cli/Cargo.toml#L13-L21) では `serde_json = "1.0"` が `[dev-dependencies]` のみに置かれている。本番バイナリで JSON を出力するには、ルート [Cargo.toml](../../Cargo.toml#L19) に定義済みの `serde` と `serde_json` を `[dependencies]` に追加する必要がある。

## 実装すること

### 1. 独立した明示的 `help` サブコマンドの追加

`Cli` に `#[command(disable_help_subcommand = true)]` を付与して `clap` 自動生成の `help` を無効化し、`Command` 列挙型に `Help(HelpArgs)` バリアントを追加する。`HelpArgs` は任意の深さのサブコマンドパスを受け取る位置引数 `subcommands: Vec<String>` と、互いに排他なフラグ `--human` および `--ai`（`conflicts_with` 指定）を持つ。

`--human` と `--ai` のどちらも指定しない場合は、`--human` が指定されたものとして扱う。また、`voxid help` の実行では `config.toml` の読み込みやオーディオエンジンへの IPC 接続を行わない。

### 2. サブコマンドパスの解決とエラー処理

`Cli::command()` から `clap::Command` のメタデータ木を取得し、`subcommands` の各要素を先頭から順に `find_subcommand` で辿る。`subcommands` が空の場合はルートコマンド `voxid` を対象とする。

指定されたパスの途中に存在しないサブコマンド名が含まれる場合は、標準出力へ何も出力せず、不明なサブコマンド名とパスを含むエラーメッセージを標準エラー出力へ出して `ExitCode::FAILURE`（非ゼロ終了コード）を返す。

### 3. `--human` モードと `--ai` モードの出力

`--human` 時は、解決した対象 `clap::Command` から `clap` の人間向けヘルプ文字列（サブコマンド一覧・引数・オプション・使用例を含む）を生成して標準出力へ出し、`ExitCode::SUCCESS` を返す。

`--ai` 時は、解決した対象 `clap::Command` のメタデータとサブコマンドパス別の使用例から `HelpAiDocument` を構築し、単一の JSON オブジェクトとして標準出力へ出力して `ExitCode::SUCCESS` を返す。JSON には `schema_version`（`"1"`）、`command`、`path`、`about`、`usage`、`args`、`options`、`subcommands`、`examples` の各フィールドを含める。

## 実装しないこと

- `help` 以外の通常コマンドへ `--ai` 出力オプションを一括導入すること（本 ADR は `voxid help` のみを対象とする）。
- `voxid --help` や `voxid <subcommand> --help` の出力形式を変更すること（`--help` フラグは引き続き `clap` 標準の人間向けヘルプを返す）。
- 外部配布用の独立した JSON Schema ファイルの自動生成。

## 型とデータ構造

[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs)（または新設するヘルプモジュール）に追加する引数型および JSON 出力型を以下に示す。

```rust
#[derive(Debug, Args)]
struct HelpArgs {
    /// Target subcommand path (e.g. `devices gain` or `perf report`)
    #[arg(value_name = "SUBCOMMAND")]
    subcommands: Vec<String>,

    /// Output human-readable help text (default)
    #[arg(long, conflicts_with = "ai")]
    human: bool,

    /// Output machine-readable JSON for AI agents
    #[arg(long, conflicts_with = "human")]
    ai: bool,
}

#[derive(Debug, serde::Serialize, PartialEq, Eq)]
struct HelpAiDocument {
    schema_version: &'static str,
    command: String,
    path: Vec<String>,
    about: Option<String>,
    usage: String,
    args: Vec<HelpAiArg>,
    options: Vec<HelpAiOption>,
    subcommands: Vec<HelpAiSubcommand>,
    examples: Vec<String>,
}

#[derive(Debug, serde::Serialize, PartialEq, Eq)]
struct HelpAiArg {
    name: String,
    value_name: Option<String>,
    required: bool,
    multiple: bool,
    help: Option<String>,
    possible_values: Vec<String>,
}

#[derive(Debug, serde::Serialize, PartialEq, Eq)]
struct HelpAiOption {
    long: Option<String>,
    short: Option<String>,
    value_name: Option<String>,
    required: bool,
    takes_value: bool,
    help: Option<String>,
    possible_values: Vec<String>,
    env: Option<String>,
}

#[derive(Debug, serde::Serialize, PartialEq, Eq)]
struct HelpAiSubcommand {
    name: String,
    about: Option<String>,
}
```

## CLI の呼び出しとヘルプ

呼び出し構文は `voxid help [<SUBCOMMAND>...] [--human | --ai]` とする。主な実行例は以下のとおりである。

- `voxid help`（ルート `voxid` の人間向けヘルプ）
- `voxid help --human`（同上）
- `voxid help --ai`（ルート `voxid` の構造化 JSON ヘルプ）
- `voxid help devices gain --ai`（ネストした `devices gain` の構造化 JSON ヘルプ）
- `voxid help perf report --ai`（ネストした `perf report` の構造化 JSON ヘルプ）

`voxid help --help` の出力イメージを以下に示す。

```text
Show human-readable or AI-structured help for voxid commands

Usage: voxid help [OPTIONS] [SUBCOMMAND]...

Arguments:
  [SUBCOMMAND]...  Target subcommand path (e.g. `devices gain` or `perf report`)

Options:
      --human      Output human-readable help text (default)
      --ai         Output machine-readable JSON for AI agents
  -h, --help       Print help
```

`voxid help devices gain --ai` の標準出力 JSON イメージを以下に示す。

```json
{
  "schema_version": "1",
  "command": "gain",
  "path": ["voxid", "devices", "gain"],
  "about": "Set device volume gain in dB",
  "usage": "voxid devices gain --id <ID> --db <DB>",
  "args": [],
  "options": [
    {
      "long": "id",
      "short": null,
      "value_name": "ID",
      "required": true,
      "takes_value": true,
      "help": "Device id",
      "possible_values": [],
      "env": null
    }
  ],
  "subcommands": [],
  "examples": [
    "voxid devices gain --id mic --db -3.0"
  ]
}
```

## 不変条件

- `I1`: `voxid help` は `--human` と `--ai` の同時指定を排他エラーとして拒否し、どちらも指定しない場合は `--human` 指定時と同一の人間向けヘルプを標準出力へ出力して終了コード `0` で終了する。
- `I2`: `voxid help [<SUBCOMMAND>...] --ai` は、存在する任意の深さのサブコマンドパスに対して、`schema_version`、`command`、`path`、`about`、`usage`、`args`、`options`、`subcommands`、`examples` を含む単一の有効な JSON オブジェクトのみを標準出力へ出力して終了コード `0` で終了する。
- `I3`: `voxid help <SUBCOMMAND>...` に存在しないサブコマンド名が含まれる場合、`--human` と `--ai` のいずれを指定しても標準出力へヘルプや JSON を出力せず、標準エラー出力へエラーを出力して非ゼロ終了コードで終了する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `voxid help`（フラグなし） | ルートの人間向けヘルプを標準出力へ出し、終了コード `0` | `I1` |
| `voxid help --human --ai` | フラグ排他エラーとなり、非ゼロ終了コード | `I1` |
| `voxid help --ai` | `path: ["voxid"]` かつ `subcommands` に全トップレベルコマンドを含む有効な JSON を出力し、終了コード `0` | `I2` |
| `voxid help devices gain --ai` | `path: ["voxid", "devices", "gain"]` かつ `options` に `id`・`kind`・`db` を含む有効な JSON を出力し、終了コード `0` | `I2` |
| `voxid help perf report --ai` | `path: ["voxid", "perf", "report"]` の有効な JSON を出力し、終了コード `0` | `I2` |
| `voxid help unknown-cmd --ai` | 標準出力は空、標準エラーへエラーを出力し、非ゼロ終了コード | `I3` |
| `voxid help devices unknown-sub --ai` | 2 段目が不明なため標準出力は空、標準エラーへエラーを出力し、非ゼロ終了コード | `I3` |

## 受けいれ条件

- `A1`: `cargo test -p voxid-cli` で、`voxid help` の `--human` 既定動作・`--human --ai` 排他・`--ai` 構造化 JSON 出力・ネストしたサブコマンド解決・不明サブコマンド時の非ゼロ終了を検証するユニットテストがすべてパスする。
- `A2`: `voxid help` が `config.toml` の不在時やエンジン未起動時にも成功することがテストで検証される。

## テスト設計

- `adr0055_i1_help_defaults_to_human_and_rejects_conflicting_flags`: 引数なしの `voxid help` が `--human` と同じ出力を返すこと、および `--human --ai` 同時指定が引数パースエラーになることを検証する。
- `adr0055_i2_help_ai_outputs_valid_json_for_root_and_nested_subcommands`: `voxid help --ai`、`voxid help devices gain --ai`、`voxid help perf report --ai` の出力を JSON パースし、`schema_version == "1"`・`path`・`options`・`subcommands`・`examples` が含まれることを検証する。
- `adr0055_i3_help_unknown_subcommand_fails_with_nonzero_exit`: `voxid help unknown-cmd` および `voxid help devices unknown-sub --ai` がエラーとなり、標準出力が空で非ゼロ終了コードになることを検証する。

## トレードオフ

`clap` の組み込み `help` を使い続ける方式は実装が不要な反面、`--ai` フラグを受け取ってサブコマンドごとの構造化 JSON を返すことができない。`disable_help_subcommand = true` で明示的な `Command::Help(HelpArgs)` へ置き換える方式は、通常のサブコマンドと同様に引数検証と排他制御を `clap` に委ねられる。

また、`examples` を `clap` の属性から完全自動生成する案は表現力が不足するため、サブコマンドパスに対応する静的テーブルから使用例を引く方式を採る。新しいサブコマンドを追加した際に使用例テーブルの追従が必要になるが、テストで不整合を検出できる。

## 参考文献

なし
