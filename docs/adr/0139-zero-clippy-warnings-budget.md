# ADR 0139: Clippy warning 数ゼロの予算

Status: accepted

## 文脈

voxid は継続的インテグレーション（[.github/workflows/ci.yml](../../.github/workflows/ci.yml#L86)）で `cargo clippy --workspace --all-targets -- -D warnings` を実行し、静的解析の警告を許可しない運用を採っている。しかし、CI の成否は履歴や傾向として残りにくく、警告件数を定量的な予算として追跡する仕組みがまだない。

現在、[docs/budgets.md](../budgets.md) には `通常 CI 実行時間`（[ADR 0027](0027-standard-ci-duration-budget.md) A1）と `テストスキップ数`（[ADR 0079](0079-zero-skipped-tests-budget.md) A1）が登録されているが、Clippy の warning 件数を監視する行は存在しない。予算の一覧に組み込むことで、`bin/budget-check` による定期的な計測と違反の Issue 記録の対象に含められる。

そのため本 ADR では、ワークスペース全ターゲットに対する Clippy の warning 件数を `0` 件以下（`<= 0`）とする予算を定める。あわせて、採択実装時に [docs/budgets.md](../budgets.md) へ `Clippy warning 数` 行を追加し、計測コマンドと検証テストの仕様を定義する。

## 調査した事項

現在のワークツリー（`.worktrees/adr-proposals`、コミット `c737ecd`）を調査し、以下の事実を確かめた。

### 既存の予算一覧と CI の Clippy 実行

- [docs/budgets.md](../budgets.md)（1〜8 行目）は標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持ち、現時点では `通常 CI 実行時間`（[ADR 0027](0027-standard-ci-duration-budget.md) A1）と `テストスキップ数`（[ADR 0079](0079-zero-skipped-tests-budget.md) A1）の 2 行を含む。
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml#L86) の `build-and-test` ジョブは `cargo clippy --workspace --all-targets -- -D warnings` を実行している。
- ワークツリー上で `cargo clippy --workspace --all-targets -- -D warnings` を実行したところ、終了コード `0` で完了した。
- ワークツリー上で `cargo clippy --workspace --all-targets --message-format=json` を実行し、`reason == "compiler-message"` かつ `message.level == "warning"` を数えたところ、終了コード `0`、件数 `0` であった。

### `bin/budget-check` の計測要件

- [ADR 0079](0079-zero-skipped-tests-budget.md) で確認されているとおり、`bin/budget-check` は表の各行を `|` で 6 列に分割するため、計測コマンドにエスケープされていない `|` を含められない。
- また、`bin/budget-check` はリポジトリルートで `sh -c "$cmd" 2>/dev/null` を実行し、終了コードが非ゼロなら計測エラーとし、終了コード `0` のときに標準出力の最後の空でない行を数値として読み取る。
- `cargo clippy --workspace --all-targets -- -D warnings` は成否（0 か非ゼロ）のみを返すが、`--message-format=json` を用いて `compiler-message` のうち `message.level == "warning"` を数えると、コンパイル失敗時は非ゼロ終了しつつ、成功時は正確な warning 件数を整数として出力できる。

## 実装すること

本 ADR が採択された際、次の 2 点を実装する。

### 1. `docs/budgets.md` への「Clippy warning 数」行の追加

[docs/budgets.md](../budgets.md) の標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持つ表に、`Clippy warning 数` の行を追加する。表の各列の値は次のとおりとする。

- 名前: `Clippy warning 数`
- 指標と単位: `warning 件数 (件)`
- 比較: `<=`
- 値: `0`
- 計測のコマンド: `python3 -c 'import json, subprocess, sys; p = subprocess.run(["cargo", "clippy", "--workspace", "--all-targets", "--message-format=json"], capture_output=True, text=True); sys.exit(p.returncode) if p.returncode else print(sum(1 for line in p.stdout.splitlines() if line.strip() and (m := json.loads(line)).get("reason") == "compiler-message" and m.get("message", {}).get("level") == "warning"))'`
- ADR: `[ADR 0139](adr/0139-zero-clippy-warnings-budget.md) A1`

```markdown
| Clippy warning 数 | warning 件数 (件) | <= | 0 | `python3 -c 'import json, subprocess, sys; p = subprocess.run(["cargo", "clippy", "--workspace", "--all-targets", "--message-format=json"], capture_output=True, text=True); sys.exit(p.returncode) if p.returncode else print(sum(1 for line in p.stdout.splitlines() if line.strip() and (m := json.loads(line)).get("reason") == "compiler-message" and m.get("message", {}).get("level") == "warning"))'` | [ADR 0139](adr/0139-zero-clippy-warnings-budget.md) A1 |
```

計測コマンドでは、まず `cargo clippy --workspace --all-targets --message-format=json` を実行し、コンパイルエラーなどで終了コードが非ゼロになった場合は数値を出力せず同じ終了コードで終了する。終了コードが `0` の場合は標準出力の各 JSON 行を解析し、`reason` が `"compiler-message"` かつ `message.level` が `"warning"` である要素の合計件数を単一の整数として標準出力の最終行へ出力する。コマンド文字列にはパイプ記号 `|` を含めないことで `bin/budget-check` のセル分割を保つ。

### 2. 構造検証および集計ロジック検査テストの追加

`crates/voxid/tests/adr0139_zero_clippy_warnings_budget.rs` を新設し、次の 2 点を検証する自動テストを実装する。

- `docs/budgets.md` に標準見出しと `Clippy warning 数` 行（比較 `<=`、値 `0`、インラインコードの計測のコマンド、および `ADR 0139 A1`）が 6 列の正しい表形式（セル内に未エスケープの `|` を含まない形）で記載されていること。
- 計測コマンドと同じ JSON 解析ルールが、warning 0 件の入力で `0`、複数 warning を含む入力でその件数、warning 以外の `reason` や `level`（`note`、`help`、`compiler-artifact` など）を除外した正確な件数を返すこと。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- 既存コードに存在する `#[allow(clippy::...)]` 属性の撤廃、および新規 `allow` 属性を禁止する静的検査の追加。
- `wasm32-unknown-unknown`、`wasm32-wasip2` などのクロスターゲットや `--all-features` を計測コマンドへ含める変更。
- `bin/budget-check` を定期実行して GitHub Issue へ記録するための新しい CI ワークフローファイルの追加。

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `docs/budgets.md` は標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持つ表を含み、`Clippy warning 数` 行は 6 列から成り、比較 `<=`、値 `0`、インラインコードの計測のコマンド、および ADR 参照 `ADR 0139 A1` を持つ。
- `I2`: `Clippy warning 数` 行の計測のコマンドは、リポジトリルートで `sh -c` から実行したとき、`cargo clippy --workspace --all-targets --message-format=json` が終了コード 0 で完了した場合に限り、標準出力の最終行へ `reason == "compiler-message"` かつ `message.level == "warning"` の件数の合計を表す単一の非負整数を出力して終了コード 0 で終了する。
- `I3`: `cargo clippy --workspace --all-targets -- -D warnings` をリポジトリルートで実行したときの終了コードが `0` であることと、計測のコマンドが出力する warning 件数が `0` であることは一致する。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `docs/budgets.md` の `Clippy warning 数` 行 | 標準見出しの表に 6 列（`<=`、`0`、計測のコマンド、`ADR 0139 A1`）として存在し、セル内に未エスケープの `|` を含まない | I1 |
| ワークスペース全ターゲットで Clippy warning が 0 件の状態 | 計測のコマンドが標準出力の最終行に `0` を出力して終了コード 0 で終わり、`cargo clippy --workspace --all-targets -- -D warnings` も終了コード 0 で終わる | I2, I3 |
| ワークスペース全ターゲットで Clippy warning が 1 件以上ある状態 | 計測のコマンドが `1` 以上の整数を出力して予算違反（`> 0`）として検知され、`cargo clippy --workspace --all-targets -- -D warnings` は非ゼロ終了する | I2, I3 |
| `cargo clippy --workspace --all-targets --message-format=json` がコンパイル失敗する状態 | 計測のコマンドが数値を出力せず非ゼロ終了コードで失敗する | I2 |

## 受けいれ条件

- `A1`: ワークスペース全ターゲット（`--workspace --all-targets`）に対する Clippy の warning 件数が `0` 件以下（`<= 0`）であり、`cargo clippy --workspace --all-targets -- -D warnings` が終了コード 0 で完了すること。
- `A2`: `docs/budgets.md` に標準見出しの表形式で `Clippy warning 数` 行（比較 `<=`、値 `0`、計測のコマンド、および `ADR 0139 A1`）が追加され、`bin/budget-check` の仕様に従って解釈および計測できること。

## テスト設計

自動テストは `crates/voxid/tests/adr0139_zero_clippy_warnings_budget.rs` に配置し、次のテスト名を付ける。

- `adr0139_i1_a2_budgets_md_has_zero_clippy_warnings_row`: `docs/budgets.md` を解析し、標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持つ表に、`Clippy warning 数`、`<=`、`0`、インラインコードの計測のコマンド、および `ADR 0139 A1` を含む 6 列の行が存在することを検証する。
- `adr0139_i2_i3_clippy_json_warning_count_matches_diagnostics`: 計測コマンドと同じ JSON 行集計ルールにより、warning 0 件のストリームで `0`、warning 診断を含むストリームでその件数、`compiler-artifact` や `note`・`help` レベルを除外した件数が得られることを検証する。

`A1` および `A2` の運用環境での確かめは、`docs/budgets.md` 更新後にリポジトリルートで以下の手順を実行して行う。

1. `Clippy warning 数` 行に記載された計測のコマンドをリポジトリルートから `sh -c` で実行し、標準出力の最終行が `0` かつ終了コードが `0` であることを確認する。
2. `cargo clippy --workspace --all-targets -- -D warnings` を実行し、終了コードが `0` であることを確認する。
3. `bin/budget-check --measure-to <結果のファイル>` で `docs/budgets.md` を計測し、`Clippy warning 数` の計測値が `0` として記録されエラー行（`E`）が出ないことを確認する。

## トレードオフ

Clippy warning 件数を `0` に固定することで、警告を出しながらのリファクタリングや段階的な機能追加を `main` に残すことはできなくなる。警告を解消できない正当な理由がある場合でも、局所的な `#[allow(clippy::...)]` と理由の明記を伴って対処する必要がある。

また、計測コマンドで `-- -D warnings` の成否（`0` か `1`）だけを見るのではなく `--message-format=json` の診断件数を集計する方式を採ることで、万一警告が混入した際にも増加件数を定量的に追跡できる。一方で、JSON 行のパースを伴うため `python3` に依存するが、`docs/budgets.md` の既存行（[ADR 0079](0079-zero-skipped-tests-budget.md)）でも `python3` を前提としており、追加の環境要件にはならない。

## 参考文献

- [docs/budgets.md](../budgets.md)
- [ADR 0027](0027-standard-ci-duration-budget.md)
- [ADR 0079](0079-zero-skipped-tests-budget.md)
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
