# ADR 0245: 通常 CI の遅いテストのジョブを二つの組に分ける

Status: superseded {"changes":[{"part":"不変条件 / I4","by":["docs/adr/0256-pin-rust-and-warm-ci-caches.md"],"kind":"replace"}],"depends":["docs/adr/0027-standard-ci-duration-budget.md","docs/adr/0236-save-windows-rust-cache-outside-ci-budget.md"]}

## 文脈

通常 CI (`.github/workflows/ci.yml`) の `test-gui` が、テストの失敗なしに 5 分の上限 ([ADR 0027](0027-standard-ci-duration-budget.md) I1) で打ち切られた (PR 114 の run 51081127390)。
打ち切られると必須のチェックの `ci` が失敗し、PR をマージできない。

原因は、テストのファイルが増えるたびに、ビルドする実行ファイルと実行時間が増えることである。
準備中のほかの ADR の実装でもテストが増えるので、このままでは打ち切りが続く。
[ADR 0027](0027-standard-ci-duration-budget.md) は、上限を緩める前にジョブの並列化を検討し、分割は別の ADR で扱うと定める。本 ADR がその分割を決める。

## 指示者が決める点

1. 分ける範囲。
   - A (推す案): `test-gui`、`windows-test`、`wasi-test` の三つ。どれも直近の最長が 260 秒を超える。
   - B: `test-gui` だけ。変更は小さいが、[ADR 0236](0236-save-windows-rust-cache-outside-ci-budget.md) の実装の後にも一度打ち切られた `windows-test` が、そのまま残る。

## 調査した事項

コードは `origin/main` の `eb80cc0`、CI の値は 2026-12-22 の `gh api` の結果である。

### ジョブの時間

直近 30 回の CI の実行で、成功したのに 240 秒を超えたことがあるのは三つのジョブだけである。
値は `gh api repos/tett23/voxid/actions/runs/<run>/jobs` による、成功したジョブの秒数である。

| ジョブ | 中央値 | 最長 | 240 秒を超えた件数 |
| --- | --- | --- | --- |
| `test-gui` | 258 | 289 | 27 件中 21 件 (ほかに打ち切りが、`main` の 2 件と PR 114 の 1 件) |
| `windows-test` | 250 | 282 | 29 件中 19 件 (ほかに打ち切りが、`main` の run 50936450073 の 1 件) |
| `wasi-test` | 211 | 263 | 30 件中 10 件 |
| ほかの 7 ジョブ | 145 以下 | 164 以下 | なし |

CI の実行の全体は、前後に `changes` と `ci` が動くので、最長のジョブより 24〜42 秒長い (成功した直近の 10 回)。
そのうち 8 回は、全体で 300 秒を超えた。最長のジョブが 240 秒以下なら、全体は 282 秒以下になる見込みである。

### 時間の内訳

三つのジョブはどれもキャッシュに当たっていた。残る時間の多くは、テストの実行ファイルの数に応じて増える。

| ジョブ (ログ) | 準備と後始末 | ビルド | テストの実行 | 実行ファイル |
| --- | --- | --- | --- | --- |
| `test-gui` (157726662117、打ち切り) | 37 秒 (うち PipeWire の用意が 24 秒) | 103 秒 | 164 秒 | 160 個 |
| `windows-test` (157741374778、281 秒) | 約 40 秒 | `cargo check` 25 秒、`cargo test` 165 秒 | 45 秒 | 158 個 |
| `wasi-test` (157712131195、258 秒) | 約 12 秒 | 44 秒と、CLI の 21 秒 | 180 秒 | 133 個 |

- `windows-test` のビルドのうち 132 秒は、`voxid` 本体の後の、`voxid-cli` とテストの実行ファイルのビルドである。打ち切られた回 (157241551464) もキャッシュに当たっていたが、この部分に 203 秒かかった。
- `wasi-test` のテストの中の時間は合計 40 秒である。残りの約 140 秒は、実行ファイルごとの wasmtime の起動と変換にかかる (推測)。

### 分割に使う仕組み

- matrix の `strategy.job-index` は 0 から始まる組の番号、`strategy.job-total` は組の数である [1]。
- rust-cache の自動のキーは、`shared-key` かジョブの ID で決まり、matrix の値は入らない (`src/config.ts`)。
- `cargo test` に `--lib`、`--bin`、`--test` を渡すと、doctest は動かない。今のリポジトリに doctest は無い。
- `cargo metadata --no-deps` と `jq` で対象を分ける試作を手元で動かし、三つのジョブの対象 (162、158、133 個) が、漏れも重なりもなく二つに分かれることを確かめた。`jq` は今のランナーのイメージに入っている [2]。
- このリポジトリには、予算の違反を issue で追う仕組みが無い。`docs/budgets.md` の一覧はあり、手元の `budget-check` (dotfiles) で確かめられる。

## 実装すること

### 1. 組の対象を選ぶスクリプト

`scripts/ci-test-shard.sh <組の番号> <組の数> <パッケージ>...` を作る。
`cargo metadata --no-deps` から、指定したパッケージの対象を読み、lib、bin、test の順、同じ種類の中では名前の順に並べて重複を除く。
並びの位置を組の数で割った余りが組の番号と等しいものを、`--lib`、`--bin <名前>`、`--test <名前>` の形で出力する。
対象の一覧をファイルに書かないので、新しいテストのファイルは自動でどれか一つの組に入る。

知らない種類の対象、無いパッケージ、範囲の外の組の番号、対象が一つも無い組があれば、何も出力せずに失敗する。
Windows の `jq` は改行を CRLF で出すことがあるので、CR を除く。

### 2. `ci.yml` の三つのジョブ

三つのジョブに次の matrix を加え、`cargo test` に組の対象を渡す。例は `test-gui` である。

```yaml
strategy:
  fail-fast: false
  matrix:
    shard: [1, 2]
steps: # 準備は今と同じ
  - shell: bash
    run: |
      targets=$(bash scripts/ci-test-shard.sh ${{ strategy.job-index }} ${{ strategy.job-total }} voxid-gui)
      cargo test -p voxid-gui $targets -- --test-threads=1
```

- `strategy.job-index == 0` の組だけで、lib を持つパッケージの `cargo test --doc` も動かす。後で doctest が加わっても漏らさないためである。`wasi-test` の `voxid-cli` のビルドと確認も、この組だけで動かす。
- `voxid-tray-snapshots` のアップロードは `if-no-files-found: ignore` にする。画像を書くテストは片方の組にしか入らないからである。画像が書けたことは `adr0164_tray_snapshots` が確かめる。
- ジョブの ID、`timeout-minutes: 5`、`shared-key`、`save-if`、`ci` ジョブは変えない。

### 3. 予算と仕様書

`docs/budgets.md` に「通常 CI の最長のジョブ」(秒、`<=`、240、ADR 0245 A1) を足す。計測のコマンドは次のもので、今の値は 316 である。

```sh
gh run list --workflow ci.yml --status completed --limit 10 --json databaseId --jq '.[].databaseId' | xargs -I{} gh api 'repos/tett23/voxid/actions/runs/{}/jobs?per_page=100' --jq '.jobs[] | select(.conclusion != "skipped") | (.completed_at | fromdateiso8601) - (.started_at | fromdateiso8601)' | sort -n | tail -1
```

`docs/specifications.md` の `ci.yml` の行と `test-gui` の説明に、分割を書く。

## 実装しないこと

- テストを減らさず、`#[ignore]` を付けず、`--test-threads=1` も外さない。
- `windows-cache.yml` は変えない。二つの組は同じ依存を使うので、キャッシュの鍵と数は変わらない。
- 予算を定期に計測する仕組みは作らない。240 秒を超えても CI は失敗せず、気づくのは `budget-check` を動かしたときである。

## 不変条件

- `I1`: 組の数が 1 以上で対象の数以下なら、すべての組の対象を合わせると、パッケージの lib、bin、test の対象の全体と等しく、二つの組に入る対象は無い。
- `I2`: 三つのジョブは、組の番号と数を `strategy.job-index` と `strategy.job-total` だけから渡し、`cargo test` と同じパッケージをスクリプトに渡す。
- `I3`: 対象を決められないとき、スクリプトは何も出力せず、0 でない終了コードで終わる。
- `I4`: `windows-cache.yml` と `windows-test` の cargo のコマンドは、`--no-run`、組の対象、`--doc` のコマンドを除いて同じである。[ADR 0236](0236-save-windows-rust-cache-outside-ci-budget.md) I4 をこれに改める。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 組の数が 1、2、3 (対象の数が割り切れないときを含む) | 漏れも重なりも無い | I1 |
| `ci.yml` で組の数を `2` と直に書く | テストが失敗する | I2 |
| 無いパッケージ、組の数と同じ組の番号、対象の数より一つ多い組の数 | スクリプトが失敗する | I3 |
| `windows-test` だけにパッケージを足す | テストが失敗する | I4 |

## 受けいれ条件

- `A1`: 実装をマージした後の 10 回の CI の実行で、最長のジョブが 240 秒以下である。
- `A2`: 実装の PR で、二つの組が動かした実行ファイルを合わせると、三つのジョブとも、分ける前と同じである。
- `A3`: 片方の組だけを失敗させた試しの実行で、`ci` が失敗する。

## テスト設計

`crates/voxid/tests/adr0245_ci_test_shards.rs` を作る。スクリプトを動かすテストは Unix だけで動かす。

- `adr0245_i1_shards_cover_every_target_once`: 出力の和を、`crates/*/tests/` と `src/` のファイルから別に求めた全体と比べる。
- `adr0245_i2_sharded_jobs_use_strategy_context`
- `adr0245_i3_undecidable_selection_fails`
- `adr0245_i4_windows_cache_builds_same_packages`: `adr0236_ci_cache_policy.rs` の I4 のテストを改名して直す。

`A1` は `docs/budgets.md` のコマンドで、`A2` と `A3` は CI のログで確かめる。

## トレードオフ

分けた後の遅い方の組は、ふだんは三つとも 200 秒ほどかそれ以下になる見込みである。
次の表は、上の内訳のログのテストの実行時間を、スクリプトの並びで二つに分けた計算である。「上限」はビルドがまったく減らない場合、「見込み」は実行ファイルのビルドが半分になる場合で、どちらも CI では未確認である。

| ジョブ | 元の時間 | 上限 | 見込み |
| --- | --- | --- | --- |
| `test-gui` | 約 308 秒 | 約 231 秒 | 約 190 秒 |
| `windows-test` | 281 秒 | 約 266 秒 | 約 200 秒 |
| `wasi-test` | 258 秒 | 約 176 秒 | 約 155 秒 |

`windows-test` は遅い回の揺れが大きい。打ち切られた回に「見込み」と同じ計算を当てはめると、約 225 秒になる。
240 秒を超えたジョブは、matrix の一行を変えて組の数を 3 にする。
代わりに、次の負担が生じる。

- 1 回の実行のジョブが 10 個から 13 個に増える。同時に動かせるのは Free プランで 20 個なので [3]、二つの実行が重なると待つことがある。今のプランは未確認である。
- `main` でキャッシュの鍵が変わった直後は、`test-gui` と `wasi-test` の二つの組が同じ鍵で保存を試み、片方が無駄になる。

ほかの案は、次の理由で採らない。

| 案 | 採らない理由 |
| --- | --- |
| `cargo nextest archive` で一度だけビルドして渡す | 依存が増える。ビルドの後にテストのジョブが続くので、全体の待ち時間も延びる (推測) |
| `--test-threads=1` を外す | コミット `5135af5` が意図して入れた。外せる範囲は未確認で、ビルドの 103 秒は減らない |
| 遅いテストを速くする | 最も遅い `adr0038_gui_voice_profiles` でも 24.5 秒で、テストが増えればまた近づく。遅い原因は未調査である |
| `windows-test` の `cargo check` をやめる | 減るのは 17〜31 秒で、最長の 282 秒は 240 秒以下にならない |

[ADR 0236](0236-save-windows-rust-cache-outside-ci-budget.md) は、準備とビルドと保存がジョブごとにかかるとして、`windows-test` の分割を採らなかった。
今は `windows-test` が保存をせず、残る時間の多くは実行ファイルの数に応じるので、分割が効く。

## 参考文献

- [1] GitHub Docs, [Contexts reference](https://docs.github.com/en/actions/reference/workflows-and-actions/contexts)
- [2] actions/runner-images, [Ubuntu2604-Readme.md](https://github.com/actions/runner-images/blob/main/images/ubuntu/Ubuntu2604-Readme.md)、[Windows2025-VS2026-Readme.md](https://github.com/actions/runner-images/blob/main/images/windows/Windows2025-VS2026-Readme.md)
- [3] GitHub Docs, [Actions limits](https://docs.github.com/en/actions/reference/limits)
