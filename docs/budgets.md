# 予算の一覧

リポジトリで定める性能および実行時間の予算一覧である。各予算の根拠と受けいれ条件は対応する ADR を参照する。

| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |
| --- | --- | --- | --- | --- | --- |
| 通常 CI 実行時間 | 所要時間 (s) | <= | 300 | `gh run list --workflow ci.yml --branch main --status completed --limit 1 --json createdAt,updatedAt --jq '.[0] | ((.updatedAt | fromdateiso8601) - (.createdAt | fromdateiso8601))'` | [ADR 0027](adr/0027-standard-ci-duration-budget.md) A1 |
