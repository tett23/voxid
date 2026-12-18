# 予算の一覧

リポジトリで定める性能および実行時間の予算一覧である。各予算の根拠と受けいれ条件は対応する ADR を参照する。

| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |
| --- | --- | --- | --- | --- | --- |
| 通常 CI 実行時間 | 所要時間 (s) | <= | 300 | `gh run list --workflow ci.yml --branch main --status completed --limit 1 --json createdAt,updatedAt --jq '.[0] | ((.updatedAt | fromdateiso8601) - (.createdAt | fromdateiso8601))'` | [ADR 0027](adr/0027-standard-ci-duration-budget.md) A1 |
| テストスキップ数 | スキップ件数 (件) | <= | 0 | `python3 -c 'import re, subprocess, sys; p0 = subprocess.run(["cargo", "test", "--workspace", "--no-run"], capture_output=True, text=True); sys.exit(p0.returncode) if p0.returncode else None; p = subprocess.run(["cargo", "test", "--workspace", "--no-fail-fast", "--", "--format=terse"], capture_output=True, text=True); ms = re.findall(r"^test result:.*?(\d+) ignored;", p.stdout, re.M); sys.exit(1) if not ms else print(sum(int(m) for m in ms))'` | [ADR 0079](adr/0079-zero-skipped-tests-budget.md) A1 |
| Clippy warning 数 | warning 件数 (件) | <= | 0 | `python3 -c 'import json, subprocess, sys; p = subprocess.run(["cargo", "clippy", "--workspace", "--all-targets", "--message-format=json"], capture_output=True, text=True); sys.exit(p.returncode) if p.returncode else print(sum(1 for line in p.stdout.splitlines() if line.strip() and (m := json.loads(line)).get("reason") == "compiler-message" and m.get("message", {}).get("level") == "warning"))'` | [ADR 0139](adr/0139-zero-clippy-warnings-budget.md) A1 |
| rustfmt 差分件数 | 差分件数 (件) | <= | 0 | `python3 -c 'import subprocess, sys; p = subprocess.run(["cargo", "fmt", "--check"], capture_output=True, text=True); c = sum(1 for l in p.stdout.splitlines() if l.startswith("Diff in ")); print(0) if p.returncode == 0 else (print(c) if p.returncode == 1 and c > 0 else sys.exit(p.returncode or 1))'` | [ADR 0142](adr/0142-zero-rustfmt-diff-budget.md) A1 |
