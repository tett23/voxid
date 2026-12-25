# ADR 0236: Windows の Rust キャッシュを通常 CI の 5 分の外で保存する

Status: superseded {"changes":[{"part":"不変条件 / I4","by":["docs/adr/0245-shard-slow-ci-test-jobs.md"],"kind":"replace"},{"part":"不変条件 / I1","by":["docs/adr/0256-pin-rust-and-warm-ci-caches.md"],"kind":"replace"},{"part":"不変条件 / I2","by":["docs/adr/0256-pin-rust-and-warm-ci-caches.md"],"kind":"replace"}]}

## 文脈

`.github/workflows/ci.yml` の `windows-test` ジョブは、テストに成功した後、キャッシュを保存する途中で 5 分の上限 ([ADR 0027](0027-standard-ci-duration-budget.md) I1) に達して打ち切られる。
打ち切られたジョブの結果は `cancelled` になり、必須のチェックの `ci` が失敗するので、PR をマージできない。

打ち切りは、一度始まると自然には直らない。
`main` の実行も保存の途中で打ち切られるので、新しいキーのキャッシュが `main` に残らない。
PR が作ったキャッシュは、ほかの PR から読めない。
そのため、どの PR も自分で保存を試み、同じ所で打ち切られる。

## 調査した事項

コードは `origin/main` の `cd59cb0`、CI の値は 2026-12-22 (JST) の `gh api` の結果である。

### ジョブの時間

`gh api repos/tett23/voxid/actions/runs/<run>/attempts/<n>/jobs` で、直近の `windows-test` の各ステップの時間を調べた。

| `windows-test` の実行 | 件数 | 保存の前まで | 保存 (Post) | ジョブ全体 |
| --- | --- | --- | --- | --- |
| キーが一致せず保存し、打ち切られた | 8 | 202〜244 秒 | 58〜100 秒で中断 | 304〜305 秒 |
| キーが一致せず保存し、間に合った | 2 | 184、218 秒 | 77、76 秒 | 263、297 秒 |
| キーが一致し、保存しなかった | 4 | 168〜243 秒 | 0〜2 秒 | 169〜247 秒 |

- 打ち切られた 8 件には、`main` の run 50908324469 の 1 回目と 2 回目、`main` の run 50910635332、PR 93 の run 50908410456 の 1 回目 (ジョブ 157146644313) と 2 回目が入る。
- ジョブ 157146644313 の注釈は `The job has exceeded the maximum execution time of 5m0s` である (`gh api repos/tett23/voxid/check-runs/157146644313/annotations`)。
- 保存が間に合ったジョブ 157149133855 のログでは、保存の 76 秒のうち、`target` の掃除を始める前が約 35 秒、掃除が約 10 秒、圧縮と送信が約 32 秒である。rust-cache は、掃除の前に `cargo metadata --all-features` を実行する (`src/workspace.ts`)。
- `main` のジョブ 157146328890 は、古いキー (末尾 `050a901d`) のキャッシュを復元した (`full match: false`)。その後にコンパイルしたのは、ワークスペースの `voxid` と `voxid-cli` だけである。

### キャッシュの状態

- `gh api 'repos/tett23/voxid/actions/caches?key=v0-rust-windows-test'` では、`main` にあるのは古いキーだけである。新しいキー (末尾 `e695fd3a`) は、PR 98 と PR 100 の ref にだけある。
- `gh api repos/tett23/voxid/actions/cache/usage` は 38 件、15,318,810,600 バイトを返す。同じ時の一覧 (`actions/caches`) は 27 件、10,664,667,056 バイトで、そのうち PR の ref が 5,442,640,473 バイトである。二つの値が違う理由は未確認である。

### GitHub と rust-cache の決まり

- キャッシュの合計の上限は、既定でリポジトリごとに 10 GB である。超えると、新しいキャッシュを保存したうえで、上限を下回るまで既存のものを追い出す。7 日を超えて読まれないものも消える [1]。
- PR の実行が作ったキャッシュは `refs/pull/<番号>/merge` に属し、その PR の再実行だけが復元できる。PR の実行は、既定のブランチのキャッシュを復元できる [1]。
- 既定のブランチのキャッシュは、`push`、`schedule`、`workflow_dispatch` などの限られたトリガーだけが書ける [1]。
- 再実行は、元の実行と同じ `GITHUB_SHA` と `GITHUB_REF` を使う [2]。
- rust-cache の `save-if` が `false` のとき、復元だけを行う [3]。`src/save.ts` は、この値を見て、`cargo metadata` より前に終わる。
- rust-cache のキーは、`shared-key` があればそれを、なければジョブの ID を使う。ほかに、OS、Rust のバージョン、`CARGO` などで始まる環境変数、`Cargo.toml` と `Cargo.lock` の内容が入る (`src/config.ts`)。

### 時間切れのジョブの再実行

再実行は、多くの場合同じ所で打ち切られる。
新しいキーが保存されていないので、再実行も古いキーを復元し、テストの後に保存を始めからやり直すからである。
実際に、run 50908324469 と run 50908410456 は、2 回目も打ち切られた。
実行の速さしだいで保存が間に合えば成功するが、そのキャッシュを使えるのは同じ ref の実行だけである。

## 実装すること

### 1. `ci.yml` の保存を絞る

`ci.yml` の `Swatinem/rust-cache@v2` の 7 か所すべてに `save-if` を書く。

- `windows-test`: `save-if: false` とし、`shared-key: windows-test` を加える。`main` への push でも保存しない。
- ほかの 6 ジョブ: `save-if: ${{ github.ref == 'refs/heads/main' }}` とする。PR では復元だけを行う。

`shared-key` を加えてもキーの文字列は今と同じなので、`main` にある今のキャッシュを引き続き復元できる。

### 2. Windows のキャッシュを保存するワークフローを足す

`save-if` を `main` に絞るだけでは、`main` の `windows-test` の保存が打ち切られる問題が残る。
そこで、保存だけを行う `.github/workflows/windows-cache.yml` を作り、必須のチェックには加えない。

```yaml
on:
  push: { branches: [main] }
  schedule: [{ cron: "0 17 * * *" }]
  workflow_dispatch:
jobs:
  save:
    runs-on: windows-latest
    timeout-minutes: 20
    steps:
      # checkout、rust-toolchain は windows-test と同じ
      - uses: Swatinem/rust-cache@v2
        id: cache
        with:
          shared-key: windows-test
          save-if: ${{ github.ref == 'refs/heads/main' }}
      - if: steps.cache.outputs.cache-hit != 'true'
        run: cargo check -p voxid -p voxid-cli
      - if: steps.cache.outputs.cache-hit != 'true'
        run: cargo test -p voxid -p voxid-cli --no-run
```

`permissions` は `windows-test` と同じ `contents: read` とする。
キーが一致したときは、ビルドも保存もせずに終わる。
毎日の実行は、Rust の stable の更新でキーが変わったときに、push を待たずに保存するためである。

### 3. 仕様書

`docs/specifications.md` のファイルの表に、`windows-cache.yml` の行を足す。

## 実装しないこと

- `ci.yml` の `timeout-minutes` と、`docs/budgets.md` の 300 秒の予算は変えない。
- `windows-test` のテストは分けず、減らさない。
- 今あるキャッシュは手で消さない。

## 不変条件

- `I1`: `ci.yml` の rust-cache のステップは、すべて `save-if` を持つ。値は、`windows-test` では `false`、ほかのジョブでは `${{ github.ref == 'refs/heads/main' }}` である。
- `I2`: `windows-cache.yml` の `save` と `ci.yml` の `windows-test` は、`runs-on` と `shared-key` の値が同じで、どちらも `env` を持たない。
- `I3`: `windows-cache.yml` のトリガーは、`main` への `push`、`schedule`、`workflow_dispatch` だけである。
- `I4`: `windows-cache.yml` と `windows-test` の cargo のコマンドは、`--no-run` の有無を除いて同じである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `ci.yml` に `save-if` のない rust-cache が一つある | テストが失敗する | I1 |
| `windows-test` の `save-if` が `main` で真になる式である | テストが失敗する | I1 |
| 片方だけ `shared-key` か `env` を変える | テストが失敗する | I2 |
| `windows-cache.yml` に `pull_request` を足す | テストが失敗する | I3 |
| `windows-test` だけにパッケージを足す | テストが失敗する | I4 |

[ADR 0027](0027-standard-ci-duration-budget.md) の不変条件は変わらない。
構成検証テスト `adr0027_i1_ci_workflow_has_300s_timeout` が読むのは `ci.yml` だけで、`windows-cache.yml` の 20 分は対象に入らない。

## 受けいれ条件

- `A1`: マージ後の `main` で `windows-cache.yml` が成功し、`refs/heads/main` に、その時点のキーの `windows-test` のキャッシュがある。
- `A2`: その後の PR の `windows-test` が、`main` のキャッシュを復元し、保存せずに 300 秒以内で成功する。
- `A3`: 実装の後に始まった PR の実行は、`refs/pull/` の ref に rust-cache のキャッシュを作らない。

## テスト設計

`crates/voxid/tests/adr0236_ci_cache_policy.rs` を作り、[ADR 0027](0027-standard-ci-duration-budget.md) のテストと同じく `include_str!` でワークフローを読む。

- `adr0236_i1_ci_rust_cache_steps_restrict_saving`
- `adr0236_i2_windows_cache_key_inputs_match`
- `adr0236_i3_windows_cache_triggers_are_trusted`
- `adr0236_i4_windows_cache_builds_same_packages`

`A1` から `A3` は、マージ後に「調査した事項」の `gh api` のコマンドで確かめる。

## トレードオフ

この設計では、`windows-test` から 58〜100 秒の保存がなくなる。
打ち切られた 8 件も、保存がなければ 202〜244 秒で終わっていたので、56 秒以上の余裕が残る。
代わりに、次の負担が生じる。

- 依存を変える PR は、`main` のキャッシュとの差分を push のたびにビルドする。差分が大きい PR が 5 分に収まるかは未確認である。
- `main` に復元できるキャッシュがないとき (Rust の更新の直後など) は、全部の依存をビルドする。その時間は未計測で、5 分を超えるおそれがある (推測)。そのときは `windows-cache.yml` を手で起動する。
- `main` への push ごとに Windows のランナーを 1 台多く使う。

ほかの案は、次の理由で採らない。

| 案 | 採らない理由 |
| --- | --- |
| `save-if` だけで `main` に絞る | PR は通るが、`main` の保存は打ち切られ続け、キャッシュが古くなる |
| `ci.yml` の中の別のジョブで保存する | 5 分の上限がかかる。ジョブ 157146328890 ではテストのビルドの完了までに 201 秒かかった。保存の 76〜100 秒を足すと約 280〜304 秒になる (推測) |
| `windows-test` のテストを分ける | ジョブごとに準備とビルドと保存がかかり、テストが増えればまた上限に近づく |
| 保存する中身を減らす | 保存の約半分は掃除の前の処理で、中身を減らしても短くならない (推測) |
| 上限を延ばす | [ADR 0027](0027-standard-ci-duration-budget.md) の予算を変えることになり、PR の待ち時間も延びる。同じ ADR は、予算を緩める前にキャッシュと並列化を検討すると定める |

## 指示者が決める点

1. `main` の保存の場所。推す案は、上限 20 分の別のワークフローである。代案は、既存の `release-and-nightly.yml` に毎日の保存を足すことである。ファイルは増えないが、依存を変えた後の最長 1 日は、PR が差分をビルドする。
2. PR で保存を止める範囲。推す案は、7 ジョブすべてである。PR のキャッシュ約 5.4 GB がなくなり、10 GB の上限による追い出しが減る。代案は `windows-test` だけである。依存を変える PR のほかのジョブは速いままだが、合計は上限を超えたままになる。

## 参考文献

- [1] GitHub Docs, [Dependency caching reference](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching)
- [2] GitHub Docs, [Re-running workflows and jobs](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs)
- [3] Swatinem/rust-cache v2, [README](https://github.com/Swatinem/rust-cache/blob/v2/README.md)、[action.yml](https://github.com/Swatinem/rust-cache/blob/v2/action.yml)、[src](https://github.com/Swatinem/rust-cache/tree/v2/src)
