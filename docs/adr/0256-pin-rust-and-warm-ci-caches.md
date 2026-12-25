# ADR 0256: Rust の版を固定し、`wasm-web` のキャッシュを通常 CI の外で作る

Status: accepted-pending {"depends":["docs/adr/0027-standard-ci-duration-budget.md","docs/adr/0236-save-windows-rust-cache-outside-ci-budget.md","docs/adr/0245-shard-slow-ci-test-jobs.md"]}

## 文脈

Rust 1.101.0 が 2026-12-24 に公開された直後、通常 CI が二つの理由で落ち、関係のない [PR 148](https://github.com/tett23/voxid/pull/148) のマージが止まった。

- 新しい版のキャッシュが無く、`wasm-web` と `windows-gui-test` が 5 分の上限 ([ADR 0027](0027-standard-ci-duration-budget.md) I1) で打ち切られた。
- 新しい clippy が、変えていないコードの 11 か所を拒んだ。

原因は、CI が `dtolnay/rust-toolchain@stable` を使い、公開された日から新しい版に替わることである。
Rust の stable は、2026 年 9 月から 12 月に 6 回公開された。

本 ADR は、PR 148 が `windows-gui-test` を検査とテストの二つに分けた後の `main` に残る問題だけを扱う。
apt の遅さは [ADR 0257](0257-cache-linux-ci-packages.md)、夜間ビルドの失敗は [ADR 0258](0258-align-nightly-tests-with-ci-and-report-failures.md) で扱う。

本 ADR では、復元できるキャッシュが一つも無い状態を「冷えた状態」と呼ぶ。

## 決めてほしいこと

1. 冷えた状態のキャッシュをどこで作るか。
   - A (推す案): [ADR 0236](0236-save-windows-rust-cache-outside-ci-budget.md) の仕組みを `wasm-web` にだけ広げる。
   - B: A に `windows-gui-test` の `test` も加える。余裕は増えるが、Windows のジョブが push ごとに一つ増える。
   - C: 今の形のまま。`main` の `wasm-web` が偶然 5 分に収まるまで、どの PR も冷えた状態で動く。
2. Rust の版を固定するか。
   - A (推す案): `rust-toolchain.toml` で固定し、Dependabot が週に一度、更新の PR を作る。lint の修正は、その PR で行う。代償は、その PR を誰かがマージすることと、手元と夜間ビルドも固定した版に替わることである。
   - B: 固定しない。作業は増えないが、公開のたびに、そのとき開いている PR が lint で落ちる。
   - C: 固定し、更新は人かエージェントが思い出したときに行う。Dependabot は要らないが、きっかけが無いので古い版が残る。

以下は、二つとも A を採ったときの内容である。

## 調査した事項

コードは `origin/main` の `f323005`、CI の値は 2026-12-26 (JST) の `gh api` の結果である。

### 分割の後の `main`

PR 148 をマージした `main` の実行 (run 51663219621) は、すべての Rust のジョブが冷えた状態で動き、`wasm-web` だけが打ち切られた。
「対策」の列は、本 ADR で手を入れるかを示す。

| ジョブ | 全体 | `main` のキャッシュ | 対策 |
| --- | --- | --- | --- |
| `wasm-web` | 302 秒で打ち切り | 無い | 要る |
| `windows-gui-test (test)` | 271 秒 (うち保存 41 秒) | ある | 要らない |
| `windows-test` (1、2) | 228、193 秒 (保存しない) | ある | 済み ([ADR 0236](0236-save-windows-rust-cache-outside-ci-budget.md)) |
| ほかの Rust のジョブ | 78 秒から 255 秒 | ある | 要らない |

- `windows-test` のキャッシュは `windows-cache.yml` (run 51663219539) が 312 秒かけて保存した。
- `windows-gui-test (test)` の余裕は 29 秒しかない。ただし、保存しない PR では冷えた状態でも 198 秒で終わる (run 51660632212)。`main` の計測は 1 回だけである。

### `wasm-web`

冷えた状態の `wasm-web` は、6 回のうち 3 回打ち切られた。

| 結果 | 実行 | 全体 | `trunk build --release` |
| --- | --- | --- | --- |
| 成功 | 51646726491、51652871280 (2 回目)、51660632212 | 218、209、202 秒 | 196、189、182 秒 |
| 打ち切り | 51650425101、51652871280 (1 回目)、51663219621 | 302、303、302 秒 | 281、279、277 秒 |

- 同じコマンドの時間が、ランナーによって約 100 秒違う。違いの理由は未確認である。
- `main` の回 (ジョブ 159698512878) は、ビルドを終え、キャッシュの保存を始めた直後に打ち切られた。
- キャッシュがあるときの全体は 119 秒である (run 51529595410)。

### lint

1.101.0 の公開は 12-24 14:03 UTC で、同じ日の 18:46 UTC に始まった PR 148 の実行から `lint` が落ちた (run 51646726491、51650425101)。
修正は `4c6472d` と `f0a534d` で行い、どちらも PR 148 の変更とは関係がない。
指示者の手元の Rust は 1.100.1 なので (`rustup show`)、手元の clippy では push の前に気づけない。

### キャッシュのキー

rust-cache のキーの前半には、`rustup toolchain list` が返すすべての版と、`CARGO` や `RUST` などで始まる環境変数の値が入る (`src/config.ts:105-134`)。
前半が一致すれば、`rust-toolchain.toml` や `Cargo.lock` が違っても、前のキャッシュを復元できる。

- ランナーのイメージには `stable` が最初から入っている (上のジョブのログでは 1.100.1)。固定した版を足すだけでは、イメージの `stable` が替わるたびにキーも変わり、冷えた状態に戻る。
- `dtolnay/rust-toolchain` は `CARGO_HOME`、`CARGO_INCREMENTAL`、`CARGO_TERM_COLOR` を設定し、いまのキーにはこの三つが入っている (同じログ)。この action をやめて三つを設定しないと、版が同じでもキーの前半が変わる。

### キャッシュの容量

保存されているキャッシュは 34 件、12.4 GB で、既定の上限の 10 GB を超えている (`gh api repos/tett23/voxid/actions/cache/usage`)。
それでも、使っているキャッシュが追い出される見込みは低い。
Rust の版か `Cargo.lock` などが替わるたびにできる、全ジョブのキャッシュの一組を「世代」と呼ぶ。

| 内訳 | 大きさ | 今後 |
| --- | --- | --- |
| マージ済みの PR 93 と 94 | 4.45 GB (12 件) | 増えない。[ADR 0236](0236-save-windows-rust-cache-outside-ci-budget.md) I1 で PR は保存をやめた。最後に読まれたのは 2026-12-21 で、7 日の期限により 12-28 までに消える |
| `main` の古い世代 | 5.66 GB (15 件) | 新しいものに替わると読まれなくなり、消える |
| `main` の今の世代 | 2.28 GB (7 件) | CI のたびに読まれる |

- GitHub は、上限を超えると、最後に読まれた時が古いものから消す [4]。
- 今の世代に `wasm-web` (約 0.5 GB) と [ADR 0257](0257-cache-linux-ci-packages.md) のパッケージ (約 0.07 GB) を足すと、一世代は約 2.9 GB になる。三世代と、次の版の先回りの分 (約 0.7 GB) を合わせても約 9.3 GB で、上限に収まる。四世代目ができても、先に消えるのは読まれなくなった世代である。

### Dependabot と rustup

- Dependabot は `rust-toolchain.toml` の `channel = "1.xx.yy"` を更新できる [1]。`.github/dependabot.yml` をコミットすると有効になる [2]。このリポジトリでは未確認である。
- rustup は、ディレクトリの上書き (`rustup override set`) を、同じ場所の `rust-toolchain.toml` より優先する [3]。
- 引数の無い `rustup toolchain install` は、`rust-toolchain.toml` の版と components を入れる (rustup の `src/config.rs` の `ensure_active_toolchain`)。ランナーの rustup は 1.29.3 である。

## 実装すること

次の四つを一つの PR で行う。
固定する版が `main` のキャッシュを作った版と同じで、下のスクリプトが環境変数を今と同じ値にすれば、キーの前半は変わらず、この PR でも今のキャッシュを復元できる見込みである (推測)。
`main` に 1.101.0 のキャッシュが無い `wasm-web` は、この PR では冷えた状態で動くので、打ち切られたら再実行する。

この見込みは、実装の PR の `lint` のログで確かめる。
`Cache Configuration` の `Restore Key` が、直前の `main` の `lint` と同じで (今は `v0-rust-lint-Linux-x64-15d7adf4`)、`No cache found.` が出なければよい。
違うときは、同じログの `Environment considered` を `main` と比べ、違う変数を直す。

[ADR 0257](0257-cache-linux-ci-packages.md) と [ADR 0258](0258-align-nightly-tests-with-ci-and-report-failures.md) とは、どの順でも実装できる。
勧める順は 0257、0256、0258 である。
`wasm-web` のほかのジョブも、見込みが外れると冷えた状態で動き、apt の遅さに耐える余裕が小さくなるので、0257 を先にすると打ち切りが減る。
0258 の `ci-failure.yml` が先にあるときは、見張る名前の `Windows Cache` を、同じ PR で `Rust Cache` に変える。

### 1. 版の固定

リポジトリのルートに `rust-toolchain.toml` を置く。

```toml
[toolchain]
channel = "1.101.0"
profile = "minimal"
components = ["rustfmt", "clippy"]
```

`scripts/ci-rust-toolchain.sh [--latest] [<target>...]` を作り、`ci.yml` の 7 か所と `windows-cache.yml` の `dtolnay/rust-toolchain@stable` をこれに置き換える。
スクリプトは次の順に動く。

1. 入っているツールチェーンをすべて消す。
2. 引数の無い `rustup toolchain install` で、固定した版を入れる。`--latest` のときは、代わりに最新の `stable` を入れ、`rustup override set stable` で選ぶ。
3. 渡された target を `rustup target add` で足す。
4. ツールチェーンがちょうど一つでなければ失敗する。
5. `CARGO_HOME`、`CARGO_INCREMENTAL`、`CARGO_TERM_COLOR` を `$GITHUB_ENV` に書く。値は `dtolnay/rust-toolchain` と同じで、すでにあればその値、無ければ順に、ホームディレクトリの `.cargo` (Windows では `$USERPROFILE\.cargo`)、`0`、`always` である。

### 2. キャッシュを作るワークフロー

`windows-cache.yml` を `rust-cache.yml` に、ワークフローの `name` を `Rust Cache` に改名し、`wasm-web` のキャッシュを保存するジョブを足す。
トリガー、20 分の上限、必須のチェックに含めないことは変えない。

- 足すジョブは `ubuntu-latest` で動き、`ci.yml` の `wasm-web` と同じ target、`trunk` の導入、`trunk build --release` を使う。`shared-key` は `wasm-web` とする。
- どちらのジョブも、キーが一致したときはビルドと保存をしない。
- `schedule` の実行だけが `--latest` を渡す。固定した版より新しい stable があれば、更新の PR より前に、その版のキャッシュが `main` にできる。

`ci.yml` の `wasm-web` は `shared-key: wasm-web` と `save-if: false` にし、復元だけを行う。

### 3. 更新のきっかけと手順

`.github/dependabot.yml` に `rust-toolchain` を `weekly`、月曜で登録する。
ほかの依存は登録しない。

更新の PR は次のように扱う。

1. CI が通れば、そのままマージする。
2. lint かテストが落ちれば、修正をその PR のブランチに足す。
3. すぐに直せなければ、PR を開いたままにする。`main` とほかの PR は、固定した版で動き続ける。

月曜より前に更新が要るとき (rustc の不具合の修正など) は、`channel` を書き換える PR を手で作る。

### 4. 文書とテスト

- `docs/specifications.md` の二つのワークフローの行を直し、`rust-toolchain.toml` と `dependabot.yml` の行を足す。
- 本 ADR の I1 と I2 は [ADR 0236](0236-save-windows-rust-cache-outside-ci-budget.md) の I1 と I2 を、I3 は [ADR 0245](0245-shard-slow-ci-test-jobs.md) の I4 を改める。採択のときに、それぞれのステータスに記録する。

## 実装しないこと

- `timeout-minutes: 5` と `docs/budgets.md` の値は変えない。
- `windows-gui-test` は変えない。`main` で保存の途中に打ち切られたら、案 1-B を次の ADR で起案する。
- `-D warnings` は外さない。
- `release-and-nightly.yml` は変えない。`dtolnay/rust-toolchain@stable` は残るが、cargo は `rust-toolchain.toml` の版を優先し、無ければ自動で入れる [3]。4 環境の `--target` はどれもランナー自身の環境なので、target を足す必要も無い。夜間も、固定した版で動くことになる。
- 今あるキャッシュは手で消さず、容量の上限も変えない。理由は「キャッシュの容量」に書いた。

## 不変条件

- `I1`: `ci.yml` の rust-cache のステップは、すべて `save-if` を持つ。値は、`windows-test` と `wasm-web` では `false`、ほかのジョブでは `${{ github.ref == 'refs/heads/main' }}` である。
- `I2`: `rust-cache.yml` の各ジョブと、それを復元する `ci.yml` のジョブは、`runs-on`、`shared-key`、スクリプトに渡す target が同じで、どちらも `env` を持たない。
- `I3`: 同じ組のジョブのビルドのコマンドは、`--no-run`、組の対象、`--doc` のコマンドを除いて同じである。
- `I4`: `ci.yml` と `rust-cache.yml` で rust-cache を使うジョブは、その前に `scripts/ci-rust-toolchain.sh` を一度だけ動かし、`dtolnay/rust-toolchain` を使わない。`--latest` を渡すのは、`rust-cache.yml` の `schedule` のときだけである。
- `I5`: `rust-toolchain.toml` の `channel` は `1.<数>.<数>` の形で、`components` に `rustfmt` と `clippy` がある。
- `I6`: スクリプトが成功したとき、ツールチェーンはちょうど一つで、`$GITHUB_ENV` に上の三つの変数がある。すでに値のある変数は、その値を変えない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `wasm-web` の `save-if` が `main` で真になる式である | テストが失敗する | I1 |
| 片方だけ `shared-key` か target を変える | テストが失敗する | I2 |
| 片方だけ `--release` を外す | テストが失敗する | I3 |
| `ci.yml` のジョブに `--latest` を渡す | テストが失敗する | I4 |
| `channel` が `stable` か `1.101` である | テストが失敗する | I5 |
| 始めのツールチェーンが 0、1、2 個 | 終わりは 1 個 | I6 |
| 三つの変数がどれも無い、`CARGO_INCREMENTAL` だけが `1` である | 既定の値を書く、`1` のまま残りを書く | I6 |

## 受けいれ条件

- `A1`: マージの後の `rust-cache.yml` が成功し、`refs/heads/main` に、固定した版の `wasm-web` と `windows-test` のキャッシュがある。
- `A2`: その後の PR で、`wasm-web` がキャッシュを復元し、240 秒以内に成功する。
- `A3`: 次の stable が公開された後、毎日の実行がその版の二つのキャッシュを `main` に作る。Dependabot の PR の `wasm-web` と `windows-test` が、それを復元する。
- `A4`: 次の stable の公開から更新の PR のマージまで、ほかの PR の `lint` は固定した版で動く。
- `A5`: マージの 7 日後に、固定した版の 8 種類のキャッシュ (`lint`、`build-and-test`、`test-gui`、`wasm-web`、`wasi-test`、`windows-test`、`windows-gui-test` の二つ) がすべて `main` にあり、`refs/pull/` のキャッシュは無い。

`A3` から `A5` は時間がたつのを待つので、それまでステータスは `accepted-pending` とする。

## テスト設計

`crates/voxid/tests/adr0236_ci_cache_policy.rs` に I1 から I5 のテストを置く。
今の I1、I2、I4 のテストは、本 ADR の番号に改名して直す。

- `adr0256_i1_ci_rust_cache_steps_restrict_saving`
- `adr0256_i2_cache_key_inputs_match`
- `adr0256_i3_cache_jobs_build_the_same_things`
- `adr0256_i4_toolchain_comes_from_the_script`
- `adr0256_i5_toolchain_file_pins_a_full_version`
- `adr0256_i6_script_leaves_one_toolchain_and_sets_env`: 偽の `rustup` を `PATH` に置き、Unix だけで動かす。

`A1` から `A5` は、`gh api` のキャッシュの一覧とジョブのログで確かめる。

## トレードオフ

更新の PR を放置すると古い版に留まるが、開いた PR が残るので気づける。

残る弱点は次のとおりである。

- 更新の PR と、それをマージした直後の `main` では、`wasm-web` と `windows-test` のほかのジョブが冷えた状態で動く。冷えた状態の `test-gui` は 275 秒かかった回があり (run 51650425101)、apt のダウンロードに 54 秒かかった回は打ち切られた (run 51646726491)。再実行が要ることがある。
- `push` ごとに、`wasm-web` のキーを確かめる短いジョブが一つ増える。

手元への影響は次のとおりである。

- 指示者の手元の既定は 1.100.1 で、1.101.0 は入っていない (`rustup toolchain list`)。マージの後、このリポジトリで最初に cargo を動かすと、rustup が 1.101.0 を自動でダウンロードする [3]。更新の PR をマージするたびに同じことが起き、`target` も作り直しになる。ダウンロードが済むまで、このリポジトリの cargo は動かない。
- 入るのは `rustfmt` と `clippy` を含む最小の構成である。手元の 1.100.1 にある `rust-src` と Wasm の target は引き継がれないので、エディターの補完や Wasm のビルドに使うなら、版が替わるたびに `rustup component add rust-src` と `rustup target add` が要る。
- 古い版は消えず、手で消すまでディスクに残る。手元にある安定版は、一つ 0.6 GB から 2.3 GB である (`du -sh ~/.rustup/toolchains/*`)。
- `rust-toolchain.toml` の無い古いブランチとほかのリポジトリは、これまでどおり既定の版を使う。

ほかの案は、次の理由で採らない。

| 案 | 採らない理由 |
| --- | --- |
| 固定だけ行い、`wasm-web` の保存は今のまま | 更新のたびに `main` の保存が半分ほど失敗し、その間はどの PR も冷えた状態になる |
| `wasm-web` の保存だけ直し、版は固定しない | 公開から毎日の実行による保存までの数時間と、lint の失敗が残る |
| `dtolnay/rust-toolchain@1.101.0` と各所に書く | 版が 8 か所に散り、手元の版とそろわない |
| lint だけ固定する | テストとビルドは、公開の直後に冷えた状態になる |

## 参考文献

- [1] GitHub Docs, [Dependabot supported ecosystems and repositories](https://docs.github.com/en/code-security/reference/supply-chain-security/supported-ecosystems-and-repositories) (原文 `data/reusables/dependabot/supported-package-managers.md` を確認)
- [2] GitHub Docs, Configuring Dependabot version updates (原文 `configure-version-updates.md` を確認)
- [3] rustup, [Overrides](https://rust-lang.github.io/rustup/overrides.html)、[Environment variables](https://rust-lang.github.io/rustup/environment-variables.html) (`RUSTUP_AUTO_INSTALL` の既定は 1)
- [4] GitHub Docs, [Dependency caching reference](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching)
- Swatinem/rust-cache, `src/config.ts` (`d1527c8f67ef9af357290475d4af4b0fab8f12e0`)
