# ADR 0079: テストスキップ数ゼロの予算

Status: proposed

## 文脈

ソフトウェア開発では、修正を先送りしたテストや環境依存のテストに `#[ignore]` を付けたまま放置すると、テストが実行されなくてもテストスイート全体が成功して見える。
Rust の `cargo test` は `#[ignore]` が付いたテストおよび `ignore` 指定の doc-test をスキップし、`test result:` 行の `<N> ignored;` として数えるため、終了コード 0 だけではテストが実際に実行されたことを保証できない。

現在、voxid の [docs/budgets.md](../budgets.md) には [ADR 0027](0027-standard-ci-duration-budget.md) が定めた `通常 CI 実行時間` のみが登録されており、テストのスキップ件数を監視する予算は存在しない。
このまま機能追加と環境対応が進むと、一時的に追加された `#[ignore]` がそのまま残り、品質劣化を見逃す恐れがある。

そのため本 ADR では、ワークスペース全テストにおけるスキップ（`ignored`）件数を `0` 件以下（`<= 0`）とする予算を定める。
あわせて、採択実装時に [docs/budgets.md](../budgets.md) へ `テストスキップ数` 行を追加し、計測コマンドと静的検証テストの仕様を定義する。

## 調査した事項

現在のワークツリー（`.worktrees/adr-proposals`、コミット `2e37d03`）および `bin/budget-check`（`dotfiles ADR 0128`）を調査し、以下の事実を確かめた。

### 既存の予算一覧と CI 設定

- [docs/budgets.md](../budgets.md)（1〜7 行目）は標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持ち、現時点では `通常 CI 実行時間`（[ADR 0027](0027-standard-ci-duration-budget.md) A1）の 1 行のみを含む。
- [crates/voxid/tests/adr0027_ci_budget.rs](../../crates/voxid/tests/adr0027_ci_budget.rs#L124-L154) の `adr0027_i3_a2_budgets_md_matches_adr_and_schema` は、`docs/budgets.md` の標準見出しと `ADR 0027 A1` 行の存在を静的に検証している。
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml#L75) の `build-and-test` ジョブは `cargo test --workspace` を実行している。また同ファイルには `bin/budget-check` を自動実行するジョブはまだ存在しない。

### ワークスペース内の `#[ignore]` とテスト実行状況

- `rg -n '#\[ignore' crates/` および `rg -n '```.*ignore' crates/` の検索結果はともに 0 件であり、既存のコードベースに `#[ignore]` 属性および `ignore` 指定の doc-test は存在しない。また `rg -n 'ignore' crates/` で一致した箇所は、`adr0045_i4_rename_ignores_blank_input` などの関数名、ログ文言、コメント、およびテスト入力データ（`b"ignore"`）のみである。
- `cargo test --workspace --no-run` は終了コード `0` で完了し、`cargo test --workspace --no-fail-fast -- --format=terse` では全 85 件の `test result:` 行において `ignored` 件数の合計が `0` であった。
- 一方、`--no-fail-fast` を付けずに `cargo test --workspace -- --format=terse` を実行すると、[crates/voxid-cli/tests/driver_cli.rs](../../crates/voxid-cli/tests/driver_cli.rs#L326-L349) の `adr0008_a7_no_sudo_in_tests_or_ci` が [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml#L44) の `sudo apt-get update` を検出して失敗（終了コード `101`）するため、後続の `voxid-gui`、`voxid-hal-driver`、および `voxid-pipewire` のテストが実行されずに中断する。
- [crates/voxid/tests/adr0020_external_asset_drop.rs](../../crates/voxid/tests/adr0020_external_asset_drop.rs#L1) など一部のテストは `#[cfg(feature = "fs")]` や `#[cfg(target_os = "macos")]` で条件付きコンパイルされている。`cargo test --workspace` では `voxid-cli` と `voxid-gui` が `voxid` の `fs` と `ipc` の feature を有効化するためワークスペース全体としてはそれらも実行されるが、`profiling`、`web-audio`、`native-window` などの任意 feature 固有の分岐は既定の `--workspace` 実行では対象外となる。

### `bin/budget-check` の解析仕様

- `bin/budget-check` は `docs/budgets.md` の表の各行を `awk` の `split(line, arr, "|")`（`\|` のみ事前退避）で分割し、セル数が `6` でない行をエラーとして扱う。そのため、コマンド文字列にエスケープされていない `|` が含まれるとセル分割が壊れる。
- また `bin/budget-check` は計測コマンドをリポジトリルートで `sh -c "$cmd" 2>/dev/null` として実行し、終了コードが非ゼロなら計測エラーとし、終了コードが `0` の場合に標準出力の最後の空でない行を数値として読み取る。

## 実装すること

本 ADR が採択された際、次の 2 点を実装する。

### 1. `docs/budgets.md` への「テストスキップ数」行の追加

[docs/budgets.md](../budgets.md) の標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持つ表に、`テストスキップ数` の行を追加する。
表の各列の値は次のとおりとする。

- 名前: `テストスキップ数`
- 指標と単位: `スキップ件数 (件)`
- 比較: `<=`
- 値: `0`
- 計測のコマンド: `python3 -c 'import re, subprocess, sys; p0 = subprocess.run(["cargo", "test", "--workspace", "--no-run"], capture_output=True, text=True); sys.exit(p0.returncode) if p0.returncode else None; p = subprocess.run(["cargo", "test", "--workspace", "--no-fail-fast", "--", "--format=terse"], capture_output=True, text=True); ms = re.findall(r"^test result:.*?(\d+) ignored;", p.stdout, re.M); sys.exit(1) if not ms else print(sum(int(m) for m in ms))'`
- ADR: `[ADR 0079](adr/0079-zero-skipped-tests-budget.md) A1`

```markdown
| テストスキップ数 | スキップ件数 (件) | <= | 0 | `python3 -c 'import re, subprocess, sys; p0 = subprocess.run(["cargo", "test", "--workspace", "--no-run"], capture_output=True, text=True); sys.exit(p0.returncode) if p0.returncode else None; p = subprocess.run(["cargo", "test", "--workspace", "--no-fail-fast", "--", "--format=terse"], capture_output=True, text=True); ms = re.findall(r"^test result:.*?(\d+) ignored;", p.stdout, re.M); sys.exit(1) if not ms else print(sum(int(m) for m in ms))'` | [ADR 0079](adr/0079-zero-skipped-tests-budget.md) A1 |
```

計測コマンドでは、まず `cargo test --workspace --no-run` で全テストターゲットのコンパイル成否を確認し、コンパイル失敗時は数値を出力せず非ゼロ終了する。
続いて `cargo test --workspace --no-fail-fast -- --format=terse` でワークスペース内の全テストバイナリを実行し、すべての `test result:` 行の `(\d+) ignored;` を合算した単一の整数を標準出力の最終行へ出力する。
さらに、コマンド内にパイプ記号 `|` を一切含めないことで `bin/budget-check` のセル分割を保ち、`--no-fail-fast` を指定することで一部テストが失敗しても残りのクレートのスキップ件数を漏れなく集計する。

### 2. 構造検証および静的検査テストの追加

`crates/voxid/tests/adr0079_zero_skipped_tests_budget.rs` を新設し、次の 3 点を検証する自動テストを実装する。

- `docs/budgets.md` に標準見出しと `テストスキップ数` 行（比較 `<=`、値 `0`、インラインコードの計測のコマンド、および `ADR 0079 A1`）が 6 列の正しい表形式（セル内にエスケープされていない `|` を含まない形）で記載されていること。
- `crates/` 配下のすべての `.rs` ファイルに `#[ignore` 属性およびコードフェンス内の `ignore` doc-test 指定が存在しないこと。
- 計測コマンドの集計正規表現および失敗時判定ロジックが、複数スイートの `ignored` 合算、0 件出力、および `test result:` 行欠如時のエラー終了を正しく扱うこと。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- `#[cfg(target_os = ...)]`、`#[cfg(target_family = "wasm")]`、および `#[cfg(feature = ...)]` といったプラットフォーム条件や任意 feature 条件の撤廃、ならびに `--all-features` での実行強制。
- `bin/budget-check` を定期実行して GitHub Issue へ記録するための新しい CI ワークフローファイルの追加（予算チェックのワークフロー統合はリポジトリ全体の CI 運用方針に従い別途設定する）。
- 既存の [crates/voxid-cli/tests/driver_cli.rs](../../crates/voxid-cli/tests/driver_cli.rs) における `adr0008_a7_no_sudo_in_tests_or_ci` 失敗の修正。

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `docs/budgets.md` は標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持つ表を含み、`テストスキップ数` 行は 6 列から成り、比較 `<=`、値 `0`、インラインコードの計測のコマンド、および ADR 参照 `ADR 0079 A1` を持つ。
- `I2`: `crates/` 配下のすべての `.rs` ファイルにおいて、`#[ignore` 属性および doc-test の `ignore` 指定は 0 件である。
- `I3`: `テストスキップ数` 行の計測のコマンドは、リポジトリルートで `sh -c` から実行したとき、ワークスペースのコンパイルに成功して `test result:` 行を 1 件以上観測した場合に限り、標準出力の最終行へ全テストスイートの `ignored` 件数の合計を表す単一の非負整数を出力して終了コード 0 で終了する。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `docs/budgets.md` の `テストスキップ数` 行 | 標準見出しの表に 6 列（`<=`、`0`、計測のコマンド、`ADR 0079 A1`）として存在し、セル内に未エスケープの `|` を含まない | I1 |
| `crates/` 配下に `#[ignore]` および `ignore` doc-test が 0 件の状態 | 静的検査が成功し、計測のコマンドが標準出力の最終行に `0` を出力して終了コード 0 で終わる | I2, I3 |
| `crates/` 配下のいずれかのテストに `#[ignore]`（または `ignore` doc-test）が 1 件以上ある状態 | 静的検査が失敗し、計測のコマンドが `1` 以上を出力して予算違反（`> 0`）として検知される | I2, I3 |
| `cargo test --workspace --no-run` がコンパイル失敗する、または `test result:` 行が 0 件の状態 | 計測のコマンドが数値を出力せず非ゼロ終了コードで失敗する | I3 |

## 受けいれ条件

- `A1`: ワークスペース全テストにおけるスキップ（`ignored`）件数が `0` 件以下（`<= 0`）であること。
- `A2`: `docs/budgets.md` に標準見出しの表形式で `テストスキップ数` 行（比較 `<=`、値 `0`、計測のコマンド、および `ADR 0079 A1`）が追加され、`bin/budget-check` の仕様に従って解釈および計測できること。

## テスト設計

自動テストは `crates/voxid/tests/adr0079_zero_skipped_tests_budget.rs` に配置し、次のテスト名を付ける。

- `adr0079_i1_a2_budgets_md_has_zero_skipped_tests_row`: `docs/budgets.md` を解析し、標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持つ表に、`テストスキップ数`、`<=`、`0`、インラインコードの計測のコマンド、および `ADR 0079 A1` を含む 6 列の行が存在することを検証する。
- `adr0079_i2_workspace_contains_no_ignored_tests`: `crates/` 配下の全 `.rs` ファイルを走査し、`#[ignore` 属性およびコードフェンス内の `ignore` doc-test 指定が存在しないことを検証する。
- `adr0079_i3_measurement_aggregation_handles_multiple_suites_and_errors`: 計測コマンドと同じ集計ルールにより複数の `test result:` 行の `ignored` 件数が正しく合算されること、全件 `0` のときに `0` となること、および `test result:` 行が 0 件のときにエラー扱いになることを検証する。

`A1` および `A2` の運用環境での確かめは、`docs/budgets.md` 更新後にリポジトリルートで以下の手順を実行して行う。

1. `テストスキップ数` 行に記載された計測のコマンドをリポジトリルートから `sh -c` で実行し、標準出力の最終行が `0` かつ終了コードが `0` であることを確認する。
2. `bin/budget-check --measure-to <結果のファイル>` で `docs/budgets.md` を計測し、`テストスキップ数` の計測値が `0` として記録されエラー行（`E`）が出ないことを確認する。

## トレードオフ

テストのスキップ件数を `0` に固定することで、壊れたテストや不安定なテストを `#[ignore]` で一時回避して見かけ上の CI 成功を保つ運用はできなくなる。
一時的にテストを無効化したい場合でも、問題の切り分けと修正、または設計変更の ADR を優先して行う必要がある。

また、計測コマンドで全ワークスペースのテスト実行結果（`test result:` 行）を毎回集計する設計は、静的 `grep` のみの検査と比べて実行時間が増える。
しかし、実行時の結果を集計することで、`libtest` が認識する doc-test のスキップや動的に無視されたテストも含めて漏れなく検知できる。

一方で、`cargo test --workspace` 実行時に `#[cfg(feature = ...)]` や `#[cfg(target_os = ...)]` でコンパイル対象外となったテストは `ignored` には数えられない。
そのため、別ターゲットおよび任意 feature の網羅は [.github/workflows/ci.yml](../../.github/workflows/ci.yml) の `wasm-web` と `wasi-test` ジョブ、ならびに [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml) のマルチプラットフォーム実行で補う。

## 参考文献

- [docs/budgets.md](../budgets.md)
- [ADR 0027](0027-standard-ci-duration-budget.md)
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
- [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml)
