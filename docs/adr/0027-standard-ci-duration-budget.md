# ADR 0027: 通常 CI の実行時間予算（300 秒上限）と Nightly・Release の除外

Status: accepted-pending

## 文脈

voxid の通常 CI（`.github/workflows/ci.yml`）は `main` ブランチへの `push` および `pull_request` ごとに実行され、ADR 検証、Rust ワークスペースの fmt・clippy・テスト、WASM ブラウザビルド、および WASI テストを担っている。
プルリクエストの反復速度と開発者の待機時間を保つため、通常 CI の実行時間には明確な上限を設ける必要がある。

一方、Nightly ビルド（`schedule`）やリリースビルド（`release: [published]` および `push: tags: ["v*"]`）は、複数プラットフォーム向けバイナリのビルド、最適化付きパッケージング、長期テストなど時間のかかる処理を含むため、通常 CI と同じ短い制限時間を課すと完了できなくなる。
したがって本 ADR は、通常 CI の実行時間予算を 300 秒（5 分）以下と定め、Nightly および Release ワークフローをその制限から除外する方針と、採択後の実装範囲を定める。

## 調査した事項

現在のワークツリー（`.worktrees/adr-proposals`）を確認し、以下の事実を把握した。

- [.github/workflows/ci.yml](../../.github/workflows/ci.yml) は `push`（`branches: [main]`）および `pull_request`（`branches: [main]`）をトリガーとし、`changes`、`adr`、`build-and-test`、`wasm-web`、`wasi-test`、`ci` の 6 ジョブを定義している。現時点ではいずれのジョブにも `timeout-minutes` が設定されていない。
- `.github/workflows/release-and-nightly.yml` は現在のワークツリーにはまだ存在しない（今後導入される Nightly および Release 用ワークフローとして本 ADR で対象に含める）。
- `docs/budgets.md` は現在のワークツリーにはまだ存在しない。
- `ci.yml` の現在の実測実行時間（キャッシュ有無ごとの所要秒数）は、本ワークツリーでは未確認である。

## 実装すること

本 ADR が採択された際、次の 3 点を実装する。

### 1. 予算一覧（`docs/budgets.md`）の作成

リポジトリのルートに `docs/budgets.md` を作成し、標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持つ表に通常 CI 実行時間予算（`<= 300` 秒）を記載する。
表の「ADR」列には `ADR 0027 A1` を記載し、「計測のコマンド」にはリポジトリルートから実行して最新の `ci.yml` 完了ランの所要秒数を標準出力の最終行へ単一の数値として出力するコマンドをインラインコードで記載する。

```markdown
| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |
| --- | --- | --- | --- | --- | --- |
| 通常 CI 実行時間 | 所要時間 (s) | <= | 300 | `gh run list --workflow ci.yml --branch main --status completed --limit 1 --json createdAt,updatedAt --jq '.[0] | ((.updatedAt | fromdateiso8601) - (.createdAt | fromdateiso8601))'` | ADR 0027 A1 |
```

### 2. `.github/workflows/ci.yml` への 5 分上限設定

`.github/workflows/ci.yml` に定義されたすべてのジョブ（`changes`、`adr`、`build-and-test`、`wasm-web`、`wasi-test`、`ci`）に `timeout-minutes: 5` を設定する。
これにより、個別のジョブが 300 秒を超えてハングまたは遅延した場合に GitHub Actions 側で確実に中断される。
あわせて、`bin/budget-check` 等による CI 実行時間の定期計測・issue 記録と連携できるよう、`docs/budgets.md` の定義を正として維持する。

### 3. `.github/workflows/release-and-nightly.yml` の対象外扱い

`.github/workflows/release-and-nightly.yml` に含まれる Nightly（`schedule`）および Release（`release: [published]`、`push: tags: ["v*"]`）の各ジョブには、通常 CI の 300 秒上限（`timeout-minutes: 5`）を適用しない。
リリース成果物の生成や長時間ベンチマーク・網羅テストは、300 秒を超える実行を許容する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- 通常 CI のジョブ自体を分割・キャッシュ最適化して実行時間を短縮する具体的な高速化施策（必要になった場合は別 ADR で扱う）。
- `.github/workflows/release-and-nightly.yml` 内の Nightly・Release ジョブに対する独自の長時間タイムアウト値（例: 60 分など）の設計。
- オーディオ処理やアプリ本体のランタイム性能予算の定義（`docs/budgets.md` への追記はそれぞれの機能 ADR で行う）。

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `.github/workflows/ci.yml` に定義されたすべてのジョブは `timeout-minutes` を持ち、その整数値は `1` 以上 `5` 以下（`<= 300` 秒）である。
- `I2`: `.github/workflows/release-and-nightly.yml` に定義された `schedule`、`release`（`published`）、および `push`（`tags: ["v*"]`）をトリガーとするワークフローのジョブには、通常 CI の `timeout-minutes: 5` 上限を強制しない。
- `I3`: `docs/budgets.md` は見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` を持つ表を含み、通常 CI 実行時間の行は比較 `<=`、値 `300`、および ADR 参照 `ADR 0027 A1` を持つ。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `.github/workflows/ci.yml` の全ジョブ（`changes`、`adr`、`build-and-test`、`wasm-web`、`wasi-test`、`ci`） | すべてのジョブに `timeout-minutes: 5` 以下が設定されている | I1 |
| `.github/workflows/ci.yml` のいずれかのジョブで `timeout-minutes` が未設定または `6` 以上 | 構成検証テストが失敗する | I1 |
| `.github/workflows/release-and-nightly.yml` の Nightly（`schedule`）および Release（`release: [published]`、`push: tags: ["v*"]`）ジョブ | `timeout-minutes: 5` 以下という制約を受けない | I2 |
| `docs/budgets.md` の通常 CI 実行時間行 | 標準見出しの表に比較 `<=`・値 `300`・参照 `ADR 0027 A1` として存在する | I3 |

## 受けいれ条件

- `A1`: `main` への `push` および `pull_request` で起動する `.github/workflows/ci.yml` の各実行が 300 秒以内に完了し、超過したジョブは `timeout-minutes: 5` により中断されること。
- `A2`: `docs/budgets.md` が作成され、標準見出しと通常 CI 実行時間予算行（`<= 300` 秒、`ADR 0027 A1`）が `bin/budget-check` の仕様に従って解釈できること。
- `A3`: `.github/workflows/release-and-nightly.yml` の Nightly および Release ワークフローに 300 秒上限が課されず、300 秒を超える処理が通常 CI 予算違反として扱われないこと。

## テスト設計

自動テストでは `.github/workflows/ci.yml`、`.github/workflows/release-and-nightly.yml`（存在時）、および `docs/budgets.md` の構文と設定値を検証し、次のテスト名を付ける。

- `adr0027_i1_ci_jobs_have_timeout_at_most_five_minutes`: `.github/workflows/ci.yml` を解析し、全ジョブに `timeout-minutes` が設定され、かつ `<= 5` であることを検証する。
- `adr0027_i2_release_and_nightly_not_restricted_to_300s`: `.github/workflows/release-and-nightly.yml` が存在する場合、そのワークフローの `schedule`・`release`・`push`（`v*` タグ）ジョブに `timeout-minutes <= 5` の制限が強制されていないことを検証する。
- `adr0027_i3_a2_budgets_md_contains_standard_ci_row`: `docs/budgets.md` に標準見出し `| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |` があり、比較 `<=`・値 `300`・参照 `ADR 0027 A1` を持つ行が含まれることを検証する。

`A1` および `A3` の実環境での振る舞いは、GitHub Actions 上での実行結果により確かめる。

1. `main` 向け PR で `.github/workflows/ci.yml` を実行し、全体の所要時間が 300 秒以内であること、および各ジョブのタイムアウト上限が 5 分に設定されていることを GitHub Actions の実行ログで確認する。
2. `.github/workflows/release-and-nightly.yml` の導入後、`schedule` または `v*` タグの実行で 300 秒上限による中断が起きないことを確認する。

## トレードオフ

通常 CI の上限を 300 秒（5 分）に固定することで、PR ごとのフィードバックを高速に保ち、ハングしたビルドや過剰に重い依存追加を早期に検知できる。
一方で、Rust のクリーンビルドや `trunk`・`wasm-bindgen-cli` のビルドをキャッシュなしで毎回実行する場合、5 分の余裕が小さくなる可能性がある。
その場合は本予算を緩める前に、キャッシュ導入やジョブの並列化を優先して検討する。

## 参考文献

- [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
