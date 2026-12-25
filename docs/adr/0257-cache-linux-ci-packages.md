# ADR 0257: 通常 CI の Linux パッケージを GitHub のキャッシュから入れる

Status: accepted-pending {"depends":["docs/adr/0027-standard-ci-duration-budget.md","docs/adr/0236-save-windows-rust-cache-outside-ci-budget.md","docs/adr/0245-shard-slow-ci-test-jobs.md"]}

## 文脈

通常 CI (`.github/workflows/ci.yml`) の `build-and-test` と `test-gui` は、テストの前に `apt-get` で PipeWire などを入れる。
パッケージの配布元からのダウンロードが遅いと、この段だけで数分かかり、ジョブが 5 分の上限で打ち切られる。
打ち切られると必須のチェックの `ci` が失敗し、テストに問題がなくても PR をマージできない。

上限を延ばして避けることはできない。
[ADR 0027](0027-standard-ci-duration-budget.md) I1 は全ジョブの上限を 5 分以下と定め、[ADR 0245](0245-shard-slow-ci-test-jobs.md) も `timeout-minutes: 5` を変えない。
そこで本 ADR は、ふだんの実行で配布元からダウンロードしないようにする。

Rust の更新直後のキャッシュは [ADR 0256](0256-pin-rust-and-warm-ci-caches.md)、夜間ビルドは [ADR 0258](0258-align-nightly-tests-with-ci-and-report-failures.md) が扱い、本 ADR では扱わない。

## 判断項目

次の 3 点は、指示者が決める。
本文は、どれも推す案 A で書いている。

1. 遅いダウンロードをどう避けるか。
   - 案 A（推す）: ダウンロードしたパッケージ (`.deb`) を GitHub のキャッシュに置く。遅かったジョブでも、GitHub のキャッシュは 100 MB/s 以上で届いていた。代償は、手順が増えることと、約 71 MB の容量である。キャッシュに当たらない実行は、今と同じく打ち切られうる。
   - 案 B: 遅いときに打ち切り、別のミラーで再試行する。容量は要らない。しかし、遅いと見切るまでの時間が毎回むだになり、別のミラーがその時に速いかは未確認である。
   - 案 C: 準備済みのコンテナイメージでジョブを動かす。ダウンロードと展開の両方が要らなくなる。しかし、イメージを作って公開し、更新し続けるワークフローが要る。
   - 案 D: 入れるパッケージを減らす。`libasound2-plugins` をやめると約 30 MB 減る見込みだが、`build-and-test` には約 41 MB が残り、最も遅かった速さ (154 kB/s) では 4 分を超える。
   - 案 E: 上限時間を延ばす。[ADR 0027](0027-standard-ci-duration-budget.md) と [ADR 0245](0245-shard-slow-ci-test-jobs.md) に反する。遅さには上限が無いので、打ち切りも無くならない。
2. キャッシュの鍵をどう決めるか。
   - 案 A（推す）: ランナーのイメージの版とパッケージの一覧を鍵に入れる。版だけが違うときは古い版のキャッシュを試し、入らなければ配布元から入れる。
   - 案 B: 版を入れない。保存の回数は減るが、イメージが変わっても古いパッケージを使い続ける。
   - 案 C: 版が一致するときだけ使う。最も単純だが、イメージの更新から次の `main` への push までの間、すべての PR が配布元から入れる。
3. 外部の action に頼るか。
   - 案 A（推す）: GitHub の `actions/cache` と、自前の短いスクリプトを使う。代償は、スクリプトとテストを保守することである。
   - 案 B: `awalsh128/cache-apt-pkgs-action` を使う。記述は短いが、復元はファイルの展開だけで、dpkg のデータベースを更新しない。鍵にイメージの版も入らない [1]。

## 調査した事項

コードは `origin/main` の `f323005`、CI の値は 2026-12-26 (JST) に `gh` で取った。

### apt を使う場所

apt を使うのは、三つのワークフローのうち二つ、合わせて 3 か所である (`git grep -nE "apt-get|apt install" origin/main`)。
`windows-cache.yml` は使わない。

| 場所 | ジョブ | ダウンロード | 上限 |
| --- | --- | --- | --- |
| `ci.yml:99-100` | `build-and-test` | 64 個、71.1 MB | 5 分 |
| `ci.yml:157-158` | `test-gui` (2 組) | 60 個、40.5 MB | 5 分 |
| `release-and-nightly.yml:47-48` | `build-and-test` の Linux の 2 組 | 未確認 | 指定なし |

`build-and-test` の一覧は、`test-gui` の一覧に `libpipewire-0.3-dev`、`libclang-dev`、`pkg-config` を加えたものである。

### この段にかかった時間

`ci.yml` の直近 60 回の実行のうち、この段が動いたのは 51 回、157 ジョブである (2026-12-22T19:47Z から 2026-12-24T20:46Z、再実行を含む)。
値は `Start headless audio daemon and virtual devices (Linux)` の段の秒数で、PipeWire の起動も含む。
最小から最大までは、この段が終わったジョブの値である。

| ジョブ | 件数 | 最小 | 中央値 | 最大 | 60 秒超で終わった | この段で打ち切り |
| --- | --- | --- | --- | --- | --- | --- |
| `build-and-test` | 53 | 14 | 22 | 136 | 2 | 2 |
| `test-gui` (2 組の合計) | 104 | 12 | 20 前後 | 276 | 5 | 1 |

60 秒を超えて終わった 7 件のうち 5 件は、後の段で打ち切られた。
この段の中の 3 件と合わせて、51 回のうち 8 回の実行で 1 ジョブずつ打ち切られた。
夜間ビルドの同じ種類の段は、直近の 10 回、20 ジョブで最大 35 秒である。

成功したジョブ全体の中央値は、`build-and-test` が 192 秒、`test-gui` の二つの組が 197 秒と 180 秒である。
この段が通常より約 100 秒延びると、5 分に届く。

### 遅さの中身

遅いのは配布元 `azure.archive.ubuntu.com` からのパッケージのダウンロードである。
同じジョブの中で、GitHub のキャッシュ (Rust のキャッシュ) は速く届いていた。

| ジョブ | apt のダウンロード | GitHub のキャッシュ |
| --- | --- | --- |
| 158043745138 (`test-gui`) | 40.5 MB に 262 秒 (154 kB/s) | 497 MB を 221 MB/s |
| 157841841169 (`build-and-test`) | 71.1 MB が 5 分で終わらず | 327 MB を 239 MB/s |
| 159252625105 (通常の `build-and-test`) | 71.1 MB に 6 秒 (12.5 MB/s) | 327 MB を 211 MB/s |

- `apt-get update` も遅くなる。ジョブ 159396426884 では 6.9 MB に 23 秒かかった。
- 通常の `build-and-test` では、パッケージの展開と設定に約 9 秒かかった (ジョブ 159252625105)。この時間はキャッシュを使っても残る。
- ランナーのイメージには、すでに 3 段のミラーの一覧と、15 秒のタイムアウトがある (`runner-images` の `80e71e2` の `images/ubuntu/scripts/build/configure-apt-sources.sh`、`configure-apt.sh`)。それでも、遅いジョブは `azure.archive.ubuntu.com` から取り続けた。タイムアウトはデータが届かない時間を数えるので、遅いだけの転送では切り替わらない (推測)。

### ランナーのイメージの版

ランナーは、環境変数 `ImageOS` と `ImageVersion` でイメージの種類と版を示す (`runner-images` の `images/ubuntu/scripts/build/configure-environment.sh:12-13`)。
この値はワークフローの `env` コンテキストからは読めず、ステップの中で読む必要がある [1]。
イメージは、ふつう毎週更新される (`runner-images` の `README.md:107`)。
調べたジョブの版は、どれも `ubuntu-26.04` の `20261214.36.1` だった。

### キャッシュの決まり

- PR の実行は `main` のキャッシュを復元できるが、`main` には書けない [2]。
- 今の使用量は 12.4 GB で、既定の上限 10 GB を超えている。超えると、最後に読まれた時が古いものから消える [2]。[ADR 0256](0256-pin-rust-and-warm-ci-caches.md) の見積もりでは、マージ済みの PR の 4.45 GB が 2026-12-28 までに消え、その後は上限に収まる。パッケージのキャッシュは CI のたびに読まれるので、消える順は最後のほうである。
- `actions/cache` は、復元の一区切りの待ち時間を `SEGMENT_DOWNLOAD_TIMEOUT_MINS` で分の単位で変えられる。既定は 10 分である (`actions/cache` の `tips-and-workarounds.md:5-7`)。

## 実装すること

[ADR 0256](0256-pin-rust-and-warm-ci-caches.md) と [ADR 0258](0258-align-nightly-tests-with-ci-and-report-failures.md) とは、どの順でも実装できる。
0256 の実装の直後に Rust のキャッシュを復元できないと、apt の遅さに耐える余裕が小さくなるので、本 ADR を先にすることを勧める。
0258 が先にあるときは、`ci.yml` でパッケージを入れる 2 行に加えて、夜間の `test` に書かれた同じ一覧も、本 ADR のスクリプトに替える。

### 1. パッケージを入れるスクリプト

`scripts/ci-linux-packages.sh` を作り、二つのジョブのパッケージの一覧を一つにまとめる。
一覧は、今の `build-and-test` のものとする。
`test-gui` には使わない 3 個が加わるが、キャッシュが一つで済む。

`key` は、鍵を `$GITHUB_OUTPUT` の形で出力する。

- `prefix`: `linux-packages-<RUNNER_ARCH>-<ImageOS>-<スクリプトの SHA-256>-`
- `key`: `prefix` の後に `ImageVersion` を付けたもの

`ImageOS` か `ImageVersion` が空なら、その部分を `unknown` とする。
鍵が実際のイメージと合わなくても、次の `install` が確かめるので、壊れた状態では進まない。

`install <ディレクトリ>` は、次の順に動く。
キャッシュを使わないワークフローは、空のディレクトリを渡せば、同じ一覧を配布元から入れられる。
0258 の夜間の `test` は、この形で使う。

1. ディレクトリに `.deb` があれば、`apt-get install --no-download` にそのファイルを渡し、ネットワークを使わずに入れる。
2. 一覧のパッケージがすべて入ったことを `dpkg-query` で確かめる。入っていれば終わる。
3. `.deb` が無いとき、または 1 か 2 に失敗したときは、ディレクトリを空にし、今と同じ `apt-get update` と `apt-get install` で配布元から入れる。ダウンロードした `.deb` はディレクトリに残す。
4. 配布元からも入らなければ、0 でない終了コードで終わる。

`dpkg -i` ではなく `apt-get` を使うのは、依存が合わないときに、何も変えずに失敗させるためである。
終わる前に、ディレクトリを実行ユーザーの所有にし、apt の作業用の `partial` を消す。
root だけが読めるものが残ると、保存に失敗するからである。

### 2. `ci.yml` の二つのジョブ

`build-and-test` と `test-gui` の `apt-get` の 2 行を、次のステップに置き換え、PipeWire を起動する段の前に置く。

```yaml
- id: packages
  run: bash scripts/ci-linux-packages.sh key >> "$GITHUB_OUTPUT"
- uses: actions/cache/restore@v6
  id: package-cache
  env:
    SEGMENT_DOWNLOAD_TIMEOUT_MINS: 1
  with:
    path: ~/linux-packages
    key: ${{ steps.packages.outputs.key }}
    restore-keys: ${{ steps.packages.outputs.prefix }}
- name: Install Linux packages
  run: bash scripts/ci-linux-packages.sh install ~/linux-packages
```

保存は、`main` の `build-and-test` だけが行う。
`Install Linux packages` の直後に置くので、後のテストが失敗しても保存は残る。

```yaml
- uses: actions/cache/save@v6
  if: github.ref == 'refs/heads/main' && steps.package-cache.outputs.cache-hit != 'true'
  with:
    path: ~/linux-packages
    key: ${{ steps.packages.outputs.key }}
```

`main` の `build-and-test` だけは、`restore-keys` を空にする。
古い版のパッケージを新しい鍵で保存し直すことを防ぎ、イメージが変わるたびに新しいパッケージを取るためである。

### 3. テストと仕様書

`crates/voxid/tests/adr0121_audio_ci_verification.rs` は、`ci.yml` に文字列 `pulseaudio` があることを確かめている。
この文字列は `pulseaudio-utils` としてスクリプトに移るので、スクリプトを読む形に直す。
`docs/specifications.md` の `ci.yml` の行にキャッシュの説明を足し、スクリプトの行を加える。

## 実装しないこと

- `timeout-minutes` と `docs/budgets.md` の予算は変えない。
- `release-and-nightly.yml` には、パッケージのキャッシュを足さない。上限が無く、直近の 20 ジョブは 35 秒以下である。
- `libasound2-plugins` は外さず、ミラーの切り替えも足さない。キャッシュを入れても打ち切りが続くなら、別の ADR で扱う。
- Rust のキャッシュの鍵と保存、キャッシュの容量の上限は変えない。今あるキャッシュも手で消さない。

## 不変条件

- `I1`: `ci.yml` は `apt-get` を直に呼ばず、Linux のパッケージは `scripts/ci-linux-packages.sh install` だけで入れる。
- `I2`: 鍵は、アーキテクチャ、`ImageOS`、`ImageVersion`、スクリプトの内容のどれが変わっても変わる。`prefix` は、`ImageVersion` だけが変わっても変わらない。
- `I3`: `install` が成功したとき、一覧のパッケージはすべて入っている。
- `I4`: 復元した `.deb` だけで入るとき、`install` はネットワークを使う `apt-get` を呼ばない。入らないときは、配布元から入れる。
- `I5`: パッケージのキャッシュを保存するのは、`main` の `build-and-test` だけである。そのジョブは、`main` では `restore-keys` を使わない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `ci.yml` に `apt-get install` を足す | テストが失敗する | I1 |
| `ImageVersion` だけが違う | `key` は違い、`prefix` は同じ | I2 |
| `ImageVersion` が空 | `unknown` を使った鍵を出し、成功する | I2 |
| ディレクトリが無い、または空 | 配布元から入れ、`.deb` を残す | I3, I4 |
| `.deb` がすべてそろう | `apt-get update` を呼ばずに終わる | I3, I4 |
| 一覧のパッケージの `.deb` が一つ足りない | 配布元から入れ直す | I3, I4 |
| 復元した `.deb` の依存がイメージと合わない | 配布元から入れ直す | I3, I4 |
| 配布元からも入らない | 0 でない終了コードで終わる | I3 |
| `test-gui` に保存のステップを足す | テストが失敗する | I5 |

## 受けいれ条件

- `A1`: 実装の PR で、キャッシュが無い状態の `build-and-test` と `test-gui` が成功する。
- `A2`: マージ後の `main` の実行で、`refs/heads/main` に `linux-packages-` で始まるキャッシュができる。
- `A3`: その後の PR で、二つのジョブがそのキャッシュを復元し、`apt-get update` を呼ばずに成功する。
- `A4`: `A2` の後の 20 回の実行で、キャッシュを復元したジョブの `Install Linux packages` が 60 秒以下である。

## テスト設計

`crates/voxid/tests/adr0257_ci_linux_packages.rs` を作る。
スクリプトのテストは Unix だけで動かし、`PATH` の先頭に偽の `sudo`、`apt-get`、`dpkg-query` を置いて、呼ばれた引数を記録する。
本物のパッケージは入れない。

- `adr0257_i1_ci_installs_linux_packages_only_through_script`: `ci.yml` を読み、`apt-get` が無いことと、二つのジョブがスクリプトを呼ぶことを確かめる。
- `adr0257_i2_key_changes_with_image_and_package_list`: 環境変数とスクリプトの内容を一つずつ変え、`key` と `prefix` を比べる。
- `adr0257_i3_i4_install_uses_cache_or_falls_back`: 表の I3 と I4 の入力ごとに、呼ばれたコマンドと終了コードを確かめる。
- `adr0257_i5_only_main_build_and_test_saves_packages`: 保存のステップの数、場所、条件と、`restore-keys` の式を確かめる。

`A1` から `A4` は、GitHub Actions のログ、`gh api repos/tett23/voxid/actions/caches?key=linux-packages-`、ジョブの各段の時間で確かめる。

## トレードオフ

キャッシュに当たれば、この段は配布元の速さに左右されない。
通常の日も、`apt-get update` とダウンロードの約 10 秒が減り、代わりに約 71 MB の復元が加わる。
復元は 1 秒ほどの見込みである (推測)。

一方、次の代償がある。

- キャッシュに当たらない実行は、今と同じく遅さで打ち切られうる。パッケージの一覧を変えた PR と、イメージの更新後に最初に動く `main` の `build-and-test` がこれに当たる。`main` で打ち切られても、PR は古い版のキャッシュを試せ、次の `main` への push が保存をやり直す。
- 容量は、イメージの版ごとに約 71 MB 増える。イメージが毎週変わり、読まれないものが 7 日で消えるなら、同時に残るのは 2、3 個 (約 0.2 GB) の見込みである。
- 鍵が一致しても入らないキャッシュは、イメージの版かスクリプトが変わるまで作り直されない。その間は、配布元から入れる動きが続く。
- 同じ版のイメージが続く間は、パッケージの更新を取り込まない。更新は、イメージの版が変わったときに入る。
- 復元した `.deb` の署名は、apt が確かめ直さない (推測)。`main` のキャッシュに書けるのは `push` や `schedule` などの限られたトリガーだけなので [2]、信頼の範囲は Rust のキャッシュと同じである。

`--no-download` で復元した `.deb` を入れる動きは、本物のランナーでは未確認である。
失敗しても配布元から入れるので CI は壊れないが、効果が出ない。
`A3` で確かめる。

## 参考文献

1. awalsh128/cache-apt-pkgs-action, "Caveats" (v2.1.0): <https://github.com/awalsh128/cache-apt-pkgs-action/blob/v2.1.0/docs/caveats.md>
2. GitHub Docs, "Dependency caching reference": <https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching>
