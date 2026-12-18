# ADR 0142: rustfmt 差分件数ゼロの予算

Status: proposed

## 文脈

フォーマットの不統一は差分ノイズを増やし、レビューやマージ時の競合を招く。
Rust ワークスペースの整形状態を機械的に保ち、整形漏れが蓄積するのを防ぐには、CI の成否だけでなく予算として定量的に監視できる形が必要である。

現在、voxid の [docs/budgets.md](../budgets.md) には `通常 CI 実行時間`（[ADR 0027](0027-standard-ci-duration-budget.md) A1）と `テストスキップ数`（[ADR 0079](0079-zero-skipped-tests-budget.md) A1）が登録されているが、コードフォーマットの差分件数を監視する予算は存在しない。
また、[.github/workflows/ci.yml](../../.github/workflows/ci.yml#L85) には `cargo fmt --check` が設定されているものの、`docs/budgets.md` と `bin/budget-check` による定期的な数値計測および issue 記録の対象には含まれていない。

そのため本 ADR では、ワークスペース全体の `rustfmt` 差分件数を `0` 件以下（`<= 0`）とする予算を定める。
あわせて、[docs/budgets.md](../budgets.md) へ `rustfmt 差分件数` 行を追加し、リポジトリルートから単一の整数を出力する計測コマンドを定義する。

## 調査した事項

現在のワークツリー（`.worktrees/adr-0142`）で以下の事実を確かめた。

- [docs/budgets.md](../budgets.md)（1〜8 行目）は標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持ち、`通常 CI 実行時間`（[ADR 0027](0027-standard-ci-duration-budget.md) A1）と `テストスキップ数`（[ADR 0079](0079-zero-skipped-tests-budget.md) A1）の 2 行を含む。
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml#L71-L85) の `build-and-test` ジョブは `rustfmt` コンポーネントを導入し、`cargo fmt --check` を実行している。
- 現在のワークツリーで `cargo fmt --check` を実行すると、`Diff in ` で始まる差分ブロックが 106 件出力され、終了コード `1` で終了する。
- `python3 -c 'import subprocess, sys; p = subprocess.run(["cargo", "fmt", "--check"], capture_output=True, text=True); c = sum(1 for l in p.stdout.splitlines() if l.startswith("Diff in ")); print(0) if p.returncode == 0 else (print(c) if p.returncode == 1 and c > 0 else sys.exit(p.returncode or 1))'` をリポジトリルートで実行すると、終了コード `0` で `106` を出力する。

## 実装すること

本 ADR が採択された際、[docs/budgets.md](../budgets.md) の標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持つ表に、`rustfmt 差分件数` の行を追加する。
表の各列の値は次のとおりとする。

- 名前: `rustfmt 差分件数`
- 指標と単位: `差分件数 (件)`
- 比較: `<=`
- 値: `0`
- 計測のコマンド: `python3 -c 'import subprocess, sys; p = subprocess.run(["cargo", "fmt", "--check"], capture_output=True, text=True); c = sum(1 for l in p.stdout.splitlines() if l.startswith("Diff in ")); print(0) if p.returncode == 0 else (print(c) if p.returncode == 1 and c > 0 else sys.exit(p.returncode or 1))'`
- ADR: `[ADR 0142](adr/0142-zero-rustfmt-diff-budget.md) A1`

```markdown
| rustfmt 差分件数 | 差分件数 (件) | <= | 0 | `python3 -c 'import subprocess, sys; p = subprocess.run(["cargo", "fmt", "--check"], capture_output=True, text=True); c = sum(1 for l in p.stdout.splitlines() if l.startswith("Diff in ")); print(0) if p.returncode == 0 else (print(c) if p.returncode == 1 and c > 0 else sys.exit(p.returncode or 1))'` | [ADR 0142](adr/0142-zero-rustfmt-diff-budget.md) A1 |
```

計測コマンドでは、`cargo fmt --check` を実行し、終了コードが `0` のときは `0` を出力する。
終了コードが `1` かつ標準出力に `Diff in ` で始まる行が 1 件以上あるときは、その件数を単一の整数として出力し、`bin/budget-check` が数値として読み取れるようにする。
`cargo fmt --check` がそれ以外の異常終了をした場合（`rustfmt` 未導入や構文エラー等で `Diff in ` 行が存在しない終了コード `1`、または終了コード `2` 以上）は、数値を出力せず非ゼロ終了コードで失敗する。
また、コマンド内にエスケープされていない `|` を含めないことで、`bin/budget-check` の表解析（6 列分割）を保つ。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- 既存クレート全体への `cargo fmt --all` の適用（統合ブランチ側で一括適用するため、本 ADR のブランチでは他クレートの整形変更を行わない）。
- `rustfmt.toml` の新規作成や既存フォーマット規則のカスタマイズ。
- `bin/budget-check` を自動実行する GitHub Actions ワークフローの新規追加。

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `docs/budgets.md` は標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持つ表を含み、`rustfmt 差分件数` 行は 6 列から成り、比較 `<=`、値 `0`、インラインコードの計測のコマンド、および ADR 参照 `ADR 0142 A1` を持つ。
- `I2`: `rustfmt 差分件数` 行の計測のコマンドは、リポジトリルートから実行したとき、`cargo fmt --check` が正常終了（終了コード `0`）なら `0` を出力し、整形差分あり（終了コード `1` かつ `Diff in ` 行が 1 件以上）ならその件数を出力して終了コード `0` で終了し、それ以外の失敗時は数値を出力せず非ゼロ終了コードで終了する。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `docs/budgets.md` の `rustfmt 差分件数` 行 | 標準見出しの表に 6 列（`<=`、`0`、計測のコマンド、`ADR 0142 A1`）として存在し、セル内に未エスケープの `|` を含まない | I1 |
| ワークスペース全体に整形差分が 0 件の状態（`cargo fmt --check` 終了コード `0`） | 計測のコマンドが標準出力の最終行に `0` を出力して終了コード `0` で終了する | I2 |
| ワークスペースに整形差分が 1 件以上ある状態（`cargo fmt --check` 終了コード `1`、`Diff in ` が N 件） | 計測のコマンドが標準出力の最終行に `N` を出力して終了コード `0` で終了し、予算違反（`> 0`）として検知される | I2 |
| `cargo fmt --check` がツール欠如や構文エラー等で異常終了した状態 | 計測のコマンドが数値を出力せず非ゼロ終了コードで失敗する | I2 |

## 受けいれ条件

- `A1`: ワークスペース全体に対する `cargo fmt --check` の `Diff in ` 差分件数が `0` 件以下（`<= 0`）であること。
- `A2`: `docs/budgets.md` に標準見出しの表形式で `rustfmt 差分件数` 行（比較 `<=`、値 `0`、計測のコマンド、および `ADR 0142 A1`）が追加され、`bin/budget-check` の仕様に従って解釈および計測できること。

## テスト設計

`A1` および `A2` の確かめは、`docs/budgets.md` 更新後にリポジトリルートで以下の手順を実行して行う。

1. `rustfmt 差分件数` 行に記載された計測のコマンドをリポジトリルートから `sh -c` で実行し、標準出力の最終行が単一の非負整数かつ終了コードが `0` であることを確認する。
2. `adr-guard links --fix`、`adr-guard check-status`、および `adr-guard check-numbers` を実行し、すべて終了コード `0` で通ることを確認する。
3. 統合ブランチで `cargo fmt --all` を適用した後に、同じ計測コマンドが `0` を出力し、`bin/budget-check` で予算を満たすことを確認する。

## トレードオフ

`rustfmt` 差分件数を予算として監視することで、CI 上で整形漏れが起きている件数の推移を `bin/budget-check` 経由で定量的に追跡できる。
一方で、現在は統合ブランチでの一括整形前であるため、`docs/budgets.md` への登録直後の時点では計測値が `106` となり、予算 `<= 0` を一時的に超過する。
この一時的な超過は統合ブランチでの `cargo fmt --all` 適用によって解消する前提とし、本 ADR 自体は `accepted` として予算一覧へ接続する。

## 参考文献

- [docs/budgets.md](../budgets.md)
- [ADR 0027](0027-standard-ci-duration-budget.md)
- [ADR 0079](0079-zero-skipped-tests-budget.md)
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
