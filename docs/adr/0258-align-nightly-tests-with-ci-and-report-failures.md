# ADR 0258: 夜間のテストの条件を通常 CI とそろえ、失敗を issue で知らせる

Status: accepted-pending {"depends":["docs/adr/0027-standard-ci-duration-budget.md","docs/adr/0121-ci-verify-windows-linux-audio-devices.md"]}

## 文脈

`Release and Nightly` (`.github/workflows/release-and-nightly.yml`) は、導入した 2026-12-17 から一度も成功していない。
2026-12-24T22:30Z までの 10 回の実行で、4 環境のジョブが 40 件すべて失敗した。
一方、`main` の通常 CI (`.github/workflows/ci.yml`) には、同じ頃に成功した実行がいくつもある (run 51529595410 など)。

二つの結果が食い違うのは、通常 CI が、夜間に落ちるテストをその環境で動かしていないためである。
通常 CI には macOS のジョブが無く、Windows では `voxid-hal-driver` のテストをビルドしない。
Linux では、夜間だけが音声デーモンを起動せずにテストを動かす。

失敗は 1 週間以上、記録されずに続いた。
このリポジトリには、失敗を issue に書く仕組みが無い。

そこで本 ADR は、夜間と通常 CI の条件のそろえかた、環境に依存するテストの書きかた、失敗の知らせかたを決める。
個々のテストの直しは、そのために要る範囲だけを書く。

## 指示者が決める点

本文は、どれも推す案 A で書いている。

1. 夜間で動かす対象と条件。
   - A (推す案): 4 環境で全パッケージを動かし続け、環境の準備と設定を通常 CI とそろえる。違いは表に理由を書いたものだけにする。代償は、ジョブが 4 つから 8 つに増えることと、隠れていた失敗の数だけ実装が増えることである。macOS だけの失敗に気づくのは、マージの後の夜になる。
   - B: 夜間の対象を通常 CI と同じ範囲に減らす。すぐに通るが、macOS でテストを動かす場所が無くなる。
   - C: A に加えて、通常 CI に macOS の全テストのジョブを足す。マージの前に気づけるが、直近の夜間ではテストのビルドだけで 4 分 35 秒かかり、5 分の上限 ([ADR 0027](0027-standard-ci-duration-budget.md) I1) に収まる見込みが無い。
2. ドライバーのテストの条件コンパイル。
   - A (推す案): テストの条件を、使う API の条件 (`cfg(unix)`) に合わせる。Linux の通常 CI でも動き続ける。
   - B: すべて `cfg(target_os = "macos")` にする。規則は単純だが、通常 CI では一つも動かなくなる。
   - C: Windows の夜間から `voxid-hal-driver` を除く。テストは直さずに済むが、条件のずれが残る。
3. 環境と時間に依存するテストの書きかた。
   - A (推す案): 前提が崩れたらその場で失敗させ、時間の上限は止まったことを見つけるためだけに使う。代償は、いまは通っているテストの一部も直すことになる点である。
   - B: 待つ時間を延ばす。今回の macOS の失敗は、何秒待っても直らない。
4. 夜間の失敗に気づく仕組み。
   - A (推す案): 報告のワークフローを一つ足し、dotfiles の `bin/report-ci-failure --run` で、失敗したジョブごとに issue を書く。直るまで毎晩、失敗したジョブの数だけコメントが付く。
   - B: GitHub の通知に頼る。足すものは無いが、今と同じである。
5. `release-and-nightly.yml` の `! grep` が失敗してもジョブが止まらない点。
   - A (推す案): 本 ADR で直す。夜間が通ったことの意味に関わり、直しは 3 行である。
   - B: 別の ADR に分ける。夜間が通っても、パッケージの確かめに抜けが残る。

## 調査した事項

コードは `origin/main` の `f3230050`、ログは `gh api repos/tett23/voxid/actions/jobs/<job>/logs` の結果である。
リポジトリのテストは、ビルドも実行もしていない。

### 実行の履歴

`gh run list --workflow release-and-nightly.yml` は 10 件を返し、すべて `failure` である。
内訳は、`v1.0.0-rc.1` のタグとリリースの 2 件と、定期の 8 件である。

各ジョブが示すのは、最初の失敗だけである。
`cargo test` は、失敗したテストの実行ファイルで止まり、後ろを動かさないためである。
macOS では、最初に落ちるテストが `adr0010_cli`、`adr0032_sidebar_context_rename`、`adr0013_picker_bridge`、`adr0240_file_check_…` と 3 回替わった。
`crates/voxid-gui/tests/` の今の 170 ファイルのうち、macOS でこれまでに動いたのは多い日でも 13 ファイルである。
したがって、後ろに隠れた失敗がある見込みは高い。

### 最新の実行 (run 51678735863) の 4 つの原因

| 環境 | 原因 | 確かさ |
| --- | --- | --- |
| macOS arm64 | ソケットのパスが長すぎて、テスト用のデーモンが起動しない | コードと値から導いた |
| Windows x64 | テストの条件が製品のコードとずれ、コンパイルできない | ログで確かめた |
| Linux arm64 | 音声デーモンが無い | ログで確かめた |
| Linux x64 | ディスクの不足で、リンカーが異常終了する | 推測 |

**macOS arm64: ソケットのパスが長すぎる。**
`adr0240_file_check_that_disappears_lets_the_next_addition_run` は、2 晩続けて `crates/voxid-gui/src/app/tests.rs:1469` で `timed out` になった。

- `engine.sock` のパスは、一時ディレクトリの 49 バイトと、`voxid-adr0181-adr0251-lost-check-<PID>-<番号>/run/engine.sock` の 56 バイト (PID が 5 桁、番号が 1 桁のとき) で、105 バイトになる。49 バイトは、同じジョブのログにある `/var/folders/td/609dj45d7gl546wl1mn7dsbh0000gn/T/` の長さである。PID が 4 桁でも 104 バイトになる。
- macOS の `sun_path` は 104 バイトで (SDK の `sys/un.h:79`)、Rust の標準ライブラリは 104 バイト以上のパスを断る (`std/src/os/unix/net/addr.rs`)。指示者の Mac でも、`UnixListener::bind` は 104 バイトと 105 バイトのパスを `path must be shorter than SUN_LEN` で断った。
- デーモンが起動できないと、`VoxidApp` は `bridge` を `None` にして続ける (`app/mod.rs:1187-1190`)。`start_add_asset` は、`bridge` が無ければ何もせずに戻る (`app/driver_assets.rs:1238`)。
- 始まっていない追加は終わらないので、テストは 10 秒待って落ちる。待つ前に `last_error` を消すので (`app/tests.rs:1467`)、起動の失敗はログに出ない。

ほかのテストの結果も、この説明と食い違わない。
同じファイルの `adr0251_i1_i2_a1_bgm_drop_…` は、パスが 99 バイトで、macOS でも通った。
`adr0240_scan_worker_that_disappears_keeps_the_operation` は、パスが 106 バイトだが、デーモンの要らない操作だけを確かめるので通った。
つまり、デーモンが起動しないまま通るテストもある。

**Windows x64: テストの条件が製品のコードとずれている。**
`attach_shm`、`sync_names_from_shm`、`ShmArena` は `cfg(unix)` のときだけある (`crates/voxid-hal-driver/src/lib.rs:24-28`、`:63-64`、`:78-79`)。
一方、`tests/adr0050_hal_name_sync.rs:1-7` と `tests/adr0009_shm_and_bundle.rs:6-15` は、それらを条件なしで使う。

**Linux arm64: 音声デーモンが無い。**
`adr0121_i1_linux_headless_catalog_enumerates_virtual_sink_and_source` は、`expected at least one Linux audio input device …, got none` で落ちる。
[ADR 0121](0121-ci-verify-windows-linux-audio-devices.md) は、テストの前に PipeWire と仮想デバイスを用意すると決めたが、対象を `ci.yml` に限った。
夜間のワークフローには、この準備が無い。

**Linux x64: テストが始まる前に、リンクが落ちる。**
失敗したテスト名は無い。
`cargo test --workspace` のビルド中に、`voxid-gui` の 4 つのテスト (`adr0021_gui_howling_guard`、`adr0100_enabled_only_muted_group`、`adr0178_overlay_frames`、`adr0223_bgm_se_deck_inputs`) のリンクで、`ld terminated with signal 7 [Bus error]` が出た。

この異常終了の原因は、ディスクの不足と推測する。
12-22T22:46Z の実行では、同じ `signal 7` の直後に `No space left on device` が出て、12-23 の実行でもこの文が出た。
12-24 のログにはこの文が無いので、確かめてはいない。
ディスクが足りても、12-18 から 12-22T00:05Z までの実行と同じく、`adr0121_i1_…` で落ちる見込みである。

### 夜間と通常 CI の違い

| 条件 | 通常 CI | 夜間 |
| --- | --- | --- |
| macOS のテスト | 無い | 全パッケージ |
| Windows のテスト | `voxid`、`voxid-cli`、`voxid-shm` と、`voxid-gui` の 4 ファイル | 全パッケージ |
| Linux の音声デーモン | 起動する | 起動しない |
| テストのデバッグ情報 | Linux は `CARGO_PROFILE_TEST_DEBUG: 0` | 既定 (あり) |
| `voxid-gui` のテストの並列 | Linux は `--test-threads=1` | 既定 (並列) |
| リリースビルドとの同居 | 無い | 同じジョブで、リリースビルドを 2 回か 3 回した後にテストをビルドする |

### 失敗を記録する仕組み

- `bin/report-ci-failure` と `bin/budget-check` は、voxid には無い (`git ls-tree -r origin/main`)。どちらも公開リポジトリの dotfiles にある。
- [dotfiles ADR 0166](https://github.com/tett23/dotfiles/blob/main/docs/adr/0166-accept-adrs-with-measured-conditions.md) は、各リポジトリに報告のワークフローを一つ置き、固定した dotfiles のコミットの `bin/report-ci-failure --run` を動かすと決めている。emet の `.github/workflows/ci-failure.yml` が、この形の実例である。
- voxid の定期のワークフローは、`Release and Nightly` と `Windows Cache` の二つである。

### 止まらない確かめ

`run` の既定のシェルは `bash -e` で (ログの `shell: /bin/bash -e {0}`)、`-e` は `!` を付けたコマンドの失敗では止まらない。
`bash -e -c '! echo hit | grep hit; echo continued'` は、`continued` まで進む。
そのため、`release-and-nightly.yml:103`、`:112`、`:124` は、不要な `._*` のファイルや `hdiutil` の警告を見つけてもジョブを止めない。
これまでに見逃した失敗があるかは、`:103` と `:112` では該当する行がログに無く、`:124` は何も出さないので分からない。

## 実装すること

[ADR 0256](0256-pin-rust-and-warm-ci-caches.md) と [ADR 0257](0257-cache-linux-ci-packages.md) とは、どの順でも実装できる。
勧める順は 0257、0256、0258 である。
先に実装されたものに合わせる点は、次の二つである。

| 相手 | 相手が先にあるとき | 本 ADR が先のとき |
| --- | --- | --- |
| 0256 (`windows-cache.yml` を改名する) | 報告のワークフローは `Rust Cache` を見張る | `Windows Cache` を見張り、0256 の PR が名前を変える。変え忘れは I6 のテストが見つける |
| 0257 (パッケージを入れるスクリプトを作る) | 夜間の `test` は `scripts/ci-linux-packages.sh install` に空のディレクトリを渡す | 夜間の `test` に `ci.yml` と同じ `apt-get` の一覧を書き、0257 の PR がスクリプトに替える |

0256 の `rust-toolchain.toml` は、夜間の二つのジョブにもそのまま効く。
本 ADR のワークフローで、版を別に固定することはしない。

### 1. 夜間のジョブを二つに分ける

`build-and-test` を、4 環境それぞれの `build` と `test` に分ける。
`build` は、リリースビルド、パッケージ、トレイのプレビューを受け持つ。
`test` は、テストだけを受け持つ。
二つの間に `needs` は置かない。
片方が落ちても、もう片方の結果が出る。
リリースビルドの生成物がテストのジョブに残らないので、Linux x64 のディスクの使用も減る。

`test` の条件は、次のように通常 CI とそろえる。

- `CARGO_PROFILE_TEST_DEBUG: 0` と `VOXID_TEST_DEFAULT_SHM: 1` を、ジョブの `env` に置く。
- `cargo test --workspace --exclude voxid-gui` と `cargo test -p voxid-gui -- --test-threads=1` を、別のステップで動かす。Linux では、`native-pipewire` の二つのコマンドも別のステップにする。
- どのコマンドにも `--no-fail-fast` を付け、前のステップが落ちても次を動かす (`if: ${{ !cancelled() }}`)。一晩で、すべての失敗が分かる。

残る違いは次の二つで、理由をワークフローのコメントに書く。

| 違い | 理由 |
| --- | --- |
| 夜間だけが macOS と、Windows の全パッケージを動かす | 5 分の上限に収まらない |
| 夜間だけが `--no-fail-fast` を付ける | 次に動くのが翌日なので、一度で全部を知る必要がある |

### 2. Linux の音声デーモンの準備を一つのスクリプトにする

`ci.yml` の `build-and-test` と `test-gui` にある、PipeWire の起動から仮想デバイスの作成までを `scripts/ci-headless-audio.sh` に移す。
この二つと夜間の Linux の `test` は、同じスクリプトを呼ぶ。
スクリプトはパッケージを入れない。
夜間の `test` では、今の GUI 用の一覧に加えて、`build-and-test` と同じ音声のパッケージを、呼ぶ前に入れる。
Linux arm64 のランナーは `ubuntu-24.04-arm` で、通常 CI の `ubuntu-latest` とは版が違う。
同じ準備がそこで動くかは未確認で、`A1` で確かめる。

`crates/voxid/tests/adr0121_audio_ci_verification.rs:202-204` は、`ci.yml` に `pulseaudio`、`module-null-sink`、`module-virtual-source` があることを確かめている。
移した文字列は、スクリプトを読んで確かめる形に直す。

### 3. ドライバーのテストの条件

`adr0009_shm_and_bundle.rs` と `adr0050_hal_name_sync.rs` の先頭に `#![cfg(unix)]` を置く。
今後も、テストの条件は使う API の条件に合わせ、それより狭めない。

### 4. 環境と時間に依存するテスト

`TestDaemon::start` (`crates/voxid-gui/src/bridge/startup.rs:67`) は、Unix で `engine.sock` のパスが長すぎるときに、パスと長さを示して panic する。
パスが一時ディレクトリの下にあるときは、一時ディレクトリを macOS の 49 バイトとして数える。
これで、macOS で長すぎるパスの多くは、Linux の通常 CI でも落ちる。
PID の桁数で長さが変わるので、上限の近くでは結果が分かれる。
この検査で落ちるテストは、一時ディレクトリの名前を短くして直す。
該当するのは、少なくとも上の `adr0240` の二つである。
全体の数は未確認である。

テストの書きかたの次の規則と、夜間のジョブの構成、報告のワークフローを、`docs/specifications.md` に書く。

- 待つときは、起きるはずのことを条件にする。時間の上限は、止まったことを見つけるためだけに置く。
- 上限に達したら、待っていた条件と `last_error` などの状態を示して落とす。
- 経過時間の上限を確かめるのは、時間そのものが ADR の条件であるときだけにする。

`adr0240_file_check_…` は、待つ前に追加が始まったことを確かめ、時間切れのときに `last_error` を示すように直す。

### 5. 報告のワークフロー

`.github/workflows/ci-failure.yml` を足す。
`Release and Nightly` と `Windows Cache` (0256 の後は `Rust Cache`) の完了 (`workflow_run`) で動き、実行の番号を `bin/report-ci-failure --run <番号> scheduled` に渡す。
dotfiles は、コミットを固定してチェックアウトする。
権限は `actions: read`、`contents: read`、`issues: write` だけにし、voxid のコードはチェックアウトしない。

issue は自動では閉じない。
直した人が、夜間が通ったことを見て閉じる。

### 6. 止まらない確かめ

`release-and-nightly.yml` の 3 行を、`if …; then echo "error: …" >&2; exit 1; fi` の形に直す。

### 7. 隠れていた失敗

実装の PR のブランチで夜間のワークフローを `workflow_dispatch` で動かし、出てきた失敗を同じ PR で直す。
テストを消すことと `#[ignore]` は使わない。
設計を変えないと直らない失敗は、別の ADR に分ける。

## 実装しないこと

- 通常 CI への macOS のジョブの追加。報告の issue で、macOS だけの失敗が何度も出ると分かったときに、別の ADR で扱う。
- 夜間への Rust とパッケージのキャッシュの追加。時間の上限が無いので要らず、足すと通常 CI のキャッシュの容量 ([ADR 0256](0256-pin-rust-and-warm-ci-caches.md) の「キャッシュの容量」) を圧迫する。
- `bin/budget-check` の導入。夜間の成否は、数の予算ではない。
- タグとリリースの実行の失敗の issue 化。人が起動して結果を待つ実行であり、[dotfiles ADR 0166](https://github.com/tett23/dotfiles/blob/main/docs/adr/0166-accept-adrs-with-measured-conditions.md) の対象にも入らない。

## 不変条件

- `I1`: 夜間の `test` は 4 環境のすべてで動き、そのテストのコマンドを合わせるとワークスペースの全パッケージを含み、どのコマンドも `--no-fail-fast` を持つ。
- `I2`: `build` と `test` は、互いを `needs` に持たない。
- `I3`: `ci.yml` の `build-and-test` と `test-gui`、夜間の Linux の `test` は、テストの前に `scripts/ci-headless-audio.sh` を呼ぶ。
- `I4`: `.github/workflows/` のどの `run` にも、`!` で始まるコマンドの行は無い。
- `I5`: `TestDaemon::start` は、一時ディレクトリを 49 バイトと数えた `engine.sock` のパスが 103 バイト以下なら受けいれ、104 バイト以上なら panic する。
- `I6`: 報告のワークフローが動くのは、見張る実行が `main` の `schedule` か `workflow_dispatch` で、結論が `cancelled` でないときだけである。見張る名前は、どれも実在するワークフローの `name` と一致する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 夜間の `test` から 1 環境か 1 パッケージを除く | テストが失敗する | I1 |
| `test` に `needs: build` を足す | テストが失敗する | I2 |
| 夜間からスクリプトの呼び出しを消す | テストが失敗する | I3 |
| `run` に `! grep x y` の行を足す | テストが失敗する | I4 |
| パスが 103 バイト、104 バイト | 受けいれる、panic する | I5 |
| 見張る名前の一つが、どのワークフローの `name` とも違う | テストが失敗する | I6 |
| `main` の定期の実行が失敗、PR のブランチの手動の実行が失敗、タグの実行が失敗 | 動く、動かない、動かない | I6 |

## 受けいれ条件

- `A1`: 実装の PR のブランチで動かした夜間のワークフローで、`build` と `test` の 8 つのジョブがすべて成功する。
- `A2`: マージの後の最初の定期の実行が成功する。失敗したときは、失敗したジョブごとに、ラベル `ci-failure` の issue ができる。
- `A3`: 4 環境の `test` で、`#[ignore]` のテストが実装の前より増えない。

## テスト設計

`crates/voxid/tests/adr0258_nightly_policy.rs` を足し、ワークフローを `include_str!` で読む。
`adr0236_ci_cache_policy.rs` と同じ方法である。

- `adr0258_i1_nightly_tests_every_package_on_every_target`
- `adr0258_i2_build_and_test_are_independent`
- `adr0258_i3_linux_test_jobs_start_headless_audio`
- `adr0258_i4_no_negated_command_in_workflows`
- `adr0258_i6_reporter_runs_only_for_main_schedule_and_dispatch`

どのテストも、境界の表のとおりに書き換えた文字列が断られることも確かめる。
`I5` は、`crates/voxid-gui/src/bridge/startup.rs` の単体テスト `adr0258_i5_socket_path_limit` で確かめる。
`default_shm_guard.rs` が見る夜間のジョブの名前は、`build-and-test` から `test` に変える。

`A1` から `A3` は、Actions のログと issue で確かめる。

## トレードオフ

- 夜間の環境の準備が二度になる。代わりに、パッケージの失敗とテストの失敗が互いを隠さない。
- macOS と Windows だけの失敗は、マージの後に見つかる。`I5` のように Linux で前もって落とせるものだけを、通常 CI に寄せる。
- テストの失敗は `--no-fail-fast` で一度に分かるが、コンパイルの失敗は、同じコマンドのほかのテストを隠し続ける。
- 実装の量は、隠れていた失敗の数で変わる。数は、`A1` の最初の実行まで分からない。

## 参考文献

- [dotfiles ADR 0166](https://github.com/tett23/dotfiles/blob/main/docs/adr/0166-accept-adrs-with-measured-conditions.md)
- 失敗の履歴の最初と最後: <https://github.com/tett23/voxid/actions/runs/50104940097>、<https://github.com/tett23/voxid/actions/runs/51678735863>
