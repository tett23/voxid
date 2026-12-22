# ADR 0242: OS のサービスが起動したデーモンは、ロックが空くまで待つ

Status: accepted-pending {"depends":["docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0164-system-tray-menubar-status-and-bypass.md","docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0218-bootstrap-default-config-on-clean-install.md","docs/adr/0224-test-isolation-from-resident-daemon.md","docs/adr/0226-gui-always-attaches-to-daemon.md"]}

## 文脈

macOS で、LaunchAgent `com.voxid.engine` が約 10 秒おきに起動と失敗を繰り返す。
音は出ているが、プロセスの起動が無駄に続き、`daemon-bootstrap.log` に `audio engine is already running` が増え続ける。
デーモンが落ちたときに launchd がすぐ起動し直す役目も、最大で約 10 秒遅れる。

原因は、デーモンを起動するものが二つあることである。
ログインの直後に GUI が先にデーモンを起動し、`engine.lock` を取る。
後から launchd が起動したデーモンは、ロックを取れずに終了コード 1 で終わる。
LaunchAgent は `config.toml` がある限り動かし続ける設定なので（[root ADR 0218](0218-bootstrap-default-config-on-clean-install.md)）、launchd はこれを繰り返す。

本 ADR では、次の語を使う。

- サービス: OS がデーモンを起動する登録。macOS の LaunchAgent、Linux の `systemd --user` のユニット、Windows のタスク `VoxidEngine`（登録できないときは `HKCU\...\Run`）を指す。
- 待機: サービスが起動したデーモンが、`engine.lock` を取れるまで、音声を扱わずに待つこと。

## 決定済みのこと

指示者は、次の二つを決めた。

1. 空振りは、サービスのデーモンが待機することで止める。
   GUI のデーモンが終わると、1 秒ほどで引き継ぐ。
   GUI がサービスに起動を頼む案は、`config.toml` が無いときと、手で `voxid run` を動かしたときの空振りが残るので採らない。
   ロックを取れなければ終了コード 0 で終わる案は、GUI が起動したデーモンが落ちても誰も起動し直さないので採らない。
2. トレイの `Stop Engine & Quit` は、次のログインまでサービスも止める。
   変えなければ、今も最大で約 10 秒後にエンジンが動き出し、待機を入れると約 1 秒後になるためである。

## 調査した事項

`origin/main` の `4045864` のコードと、指示者の Mac を読み取りだけで調べた。ビルドとテストは動かしていない。

### 1. ログインの直後の順序

2026-12-22 のログインでは、GUI が launchd より 19 秒早かった。
時刻は `/usr/bin/log show` の launchd の記録と、`ps` の `lstart` による。

| 時刻 | できごと |
| --- | --- |
| 20:10:05 | launchd が `voxid-gui`（pid 1198）を起動する |
| 20:10:11 | GUI がデーモン（pid 1385、親は 1198）を起動する |
| 20:10:24.458 | launchd が `com.voxid.engine` を初めて起動する |
| 20:10:24.727 | `exited due to exit(1), ran for 267ms` |

その後も失敗が続き、21:30 には `runs = 458`、`last exit code = 1` だった。

### 2. GUI はサービスを見ない

GUI は、応答が無くロックも空いていれば、`voxid run --foreground` を直接起動する（`crates/voxid-gui/src/bridge/startup.rs:400-402`）。
[root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) の 4 節の手順 2（87 行目）は、サービスがあればそれを起動すると決めていた。
しかし、[root ADR 0226](0226-gui-always-attaches-to-daemon.md) の「実装しないこと」（204 行目）は、これを行わないと明記した。
このため、既存の決定に戻すだけでは直せない。

### 3. 終了コードでは止まらない

`man launchd.plist` の `PathState` は、`the job will be kept alive as long as the path exists` と書く。終了コードは条件に無い。
`KeepAlive` に複数のキーを書くと OR で評価されるので、`SuccessfulExit` を足しても止まらない。
`ThrottleInterval` の既定は 10 秒で、上の間隔と合う。

### 4. ロックのファイルは、放すときに消える

`RuntimeLock` の `Drop` は、`engine.lock` を消してからファイルを閉じる（`crates/voxid/src/engine/lock.rs:187-191`）。
このため、消える前のファイルを開いたプロセスは、消えたファイルのロックを取れる。
その間に別のプロセスが新しい `engine.lock` を作ると、二つのデーモンがどちらもロックを持つ。
待つプロセスを置くと、この隙間に当たりやすくなる。

### 5. ほかの OS

Linux のユニットは `Restart=on-failure`、`RestartSec=2` で、同じ形の失敗では起動し直す（`crates/voxid/src/daemon.rs:279-280`）。
Windows のタスクは、5 秒おきに 3 回までである（同 `:349-352`）。3 回で空振りは止まるが、その後は GUI のデーモンが落ちても起動し直さない。
どちらも定義を読んだだけで、実機では確かめていない。

### 6. エンジンを止める操作

`Stop Engine & Quit` は IPC の `Shutdown` だけを送る（`crates/voxid-gui/src/bridge/mod.rs:651-659`）。
サービスは登録されたままなので、launchd がデーモンをまた起動する。
[root ADR 0218](0218-bootstrap-default-config-on-clean-install.md) のトレードオフは、意図して止めるときは `voxid daemon stop` を必ず使うと決めたが、この操作は使っていない。
`voxid daemon stop` は、`Shutdown` を送った後に `launchctl bootout` を呼ぶ（`crates/voxid-cli/src/daemon_cmd.rs:301-325`）。

## 実装すること

### 1. `voxid run --wait-for-lock`

`voxid run` に `--wait-for-lock` を足す。指定が無いときの振る舞いは変えない。
指定があるとき、デーモンは次の順に進む。

1. 停止のシグナルの処理を入れる。
2. ロックを試す。ほかのプロセスが持っていれば、標準エラー出力に一度だけ知らせ、1 秒おきに試す。
3. 停止を求められたら、終了コード 0 で終わる。
4. ロックを取れたら、`config.toml` を読み、ログを開き、今と同じ手順で起動する。

`config.toml` とログは、ロックを取った後に扱う。待つ間に設定が変わりうることと、動作中のデーモンのログに触れないためである。
ロックを持つプロセスがいること以外の失敗では、待たずに今と同じく失敗する。
ただし、Windows で `engine.lock` を開けない `PermissionDenied` は、削除の途中でも起きうるので、待つ対象に含める。

### 2. ロックを取った後の確かめ

`RuntimeLock::acquire` は、Unix では、ロックを取った後に、開いたファイルと `engine.lock` のパスが同じファイル（デバイス番号と inode が同じ）かを確かめる。
違うか、パスにファイルが無ければ、閉じて開き直す。
この確かめは、`--wait-for-lock` が無いときも行う。

### 3. サービスの定義

三つの OS のサービスの定義と、Windows の `HKCU\...\Run` の登録は、`run --foreground --wait-for-lock` を渡す。
`KeepAlive`、`Restart`、`RestartOnFailure` は変えない。
GUI の自動起動と `voxid daemon start` のデタッチした起動は、この指定を渡さない。

今ある登録は、`voxid daemon install` で書き換わる。macOS の `.pkg` は、更新のときにこれを呼ぶ（`scripts/macos/build-macos-pkg.sh:162`）。
ほかの方法で更新した人のために、README に、更新の後で `voxid daemon install` を実行することを書く。

### 4. `Stop Engine & Quit` と `voxid daemon stop`

`Stop Engine & Quit` は、`voxid daemon stop` を呼んでから終了する。3 秒で終わらなければ、待たずに GUI を終了する。
コマンドを起動できないか失敗したときは、今と同じく `Shutdown` を送る。
GUI の実行時ディレクトリが、`VOXID_RUNTIME_DIR` を除いて決めた既定と違うときは、`voxid daemon stop` を呼ばず、`Shutdown` だけを送る。開発用やテストの GUI が、本物のサービスを止めないためである。

`voxid daemon stop` は、macOS と Linux では、サービスを止めてから `Shutdown` を送る順に変える。逆の順では、待機中のデーモンが一瞬エンジンを引き継ぐためである。
Windows では、`Shutdown` を送ってから `schtasks /End` を呼ぶ。`/End` は猶予なく止めるためである。Windows の `Shutdown` の送信は、今は無いので足す。

止めたサービスは、次のログインか、`voxid daemon start` か `Restart Daemon` で戻る。
それまでに GUI を開くと、今と同じく GUI がデーモンを起動する。このデーモンが落ちても、OS は起動し直さない。

### 5. 文書

`docs/specifications.md` の `run`、サービスの定義、`daemon stop`、終了の説明を直す。
537 行目は、macOS の定義を `RunAtLoad` と `SuccessfulExit = false` と書いたままで、root [ADR 0218](0218-bootstrap-default-config-on-clean-install.md) と食い違う。あわせて直す。

## 実装しないこと

- GUI がサービスを起動すること。root [ADR 0226](0226-gui-always-attaches-to-daemon.md) の決定を保つ。
- `config.toml` が壊れているときの繰り返し。ロックとは別の原因である。
- 旧ユニット `voxid.service`（[root ADR 0008](0008-native-driver-install-and-permissions.md)）の変更。

## CLI の呼び出しとヘルプ

```
$ voxid --config <path> run --foreground --wait-for-lock
voxid: audio engine is already running; waiting for it to exit
$ voxid run --help    # 次の行を足す
      --wait-for-lock  Wait until no other audio engine is running instead of failing (used by the OS service)
```

## 不変条件

- `I1`: `--wait-for-lock` のデーモンは、ほかのプロセスがロックを持つ間、停止を求められない限り終了せず、エンジンの端点、ログ、音声デバイスを開かない。
- `I2`: ロックが空くと、待機中のデーモンは 2 秒以内にロックを取り、その時点の `config.toml` で起動を始める。
- `I3`: 同じ実行時ディレクトリで、`RuntimeLock` を同時に持つプロセスは一つ以下である。
- `I4`: 三つの OS のサービスの定義は `--wait-for-lock` を含み、GUI の自動起動の引数は含まない。
- `I5`: 既定の実行時ディレクトリの GUI で `Stop Engine & Quit` が成功した後、次のログインか、GUI か CLI による起動まで、エンジンは動かない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| ロックが空いている | 待たずに起動する | I2 |
| GUI のデーモンが動作中 | 待機し、知らせは 1 行だけ | I1 |
| GUI のデーモンが正常に終わる、強制終了される | 引き継ぐ | I2 |
| 待機中に停止のシグナルを受ける | 終了コード 0 で終わる | I1 |
| 待機中に `config.toml` が変わる | 引き継いだ後は新しい内容で動く | I2 |
| 待機中に `config.toml` が消え、ロックが空く | 失敗して終わる。ファイルは作らない | I2 |
| 開いた後、ロックを取る前に `engine.lock` が消える、作り直される | 開き直す | I3 |
| 待機中のデーモンが二つある | 一つだけが引き継ぐ | I3 |
| `--wait-for-lock` が無く、ロックを取れない | 今と同じく失敗する | I4 |
| サービスが無い状態、待機中、エンジンとして動作中の `Stop Engine & Quit` | どれもエンジンが止まる | I5 |

## 受けいれ条件

- `A1`: `cargo test --workspace` と `cargo clippy --workspace --all-targets -- -D warnings` が通る。
- `A2`: macOS の実機でログインし直し、GUI が先にデーモンを起動した状態で 5 分待っても、`launchctl print` の `runs` が増えない。
- `A3`: `A2` の状態から `Stop Engine & Quit` を選び、30 秒後に `voxid` のプロセスが無い。

## テスト設計

- `crates/voxid-cli/tests/adr0242_wait_for_lock.rs`: `I1` と `I2`。分離した実行時ディレクトリで二つの `voxid run` を動かし、先の一つを正常終了と強制終了の両方で止める。
- `crates/voxid/src/engine/lock.rs` のテスト: `I3`。開いてからロックを取るまでの間に、ファイルを消す処理と作り直す処理を挟む。
- `crates/voxid/tests/adr0242_service_definition.rs`: `I4`。三つの定義と `Run` の引数を確かめる。
- `crates/voxid-cli/tests/adr0242_daemon_stop.rs` と `crates/voxid-gui/tests/adr0242_stop_engine.rs`: `I5`。`VOXID_SERVICE_COMMAND_LOG` で OS のコマンドを記録だけにし、呼ぶ順序を確かめる。GUI は、呼び出しを差し替えて、既定と違う実行時ディレクトリでは呼ばないことも確かめる。

`A2` と `A3` は、更新版を入れた Mac で手で確かめる。

## トレードオフ

待機中は、何もしない `voxid` のプロセスが一つ残る。
空振りのたびにプロセスを作る今の状態より軽いと考えるが、メモリの量は計測していない。

引き継いだ後のデーモンは、GUI の子ではなく launchd の子になる。
macOS のマイクの許可の扱いが変わるかは、確かめていない。今も launchd が先に起動すれば同じ状態になる。

待機中に実行ファイルを手で置き換えると、古い版が引き継ぐ。
`.pkg` の更新と `Restart Daemon` は、サービスを起動し直すので当たらない。

各案を、起こりうる場面ごとに比べた。

| 場面 | A 待機 | B サービスに頼む | C 終了コード 0 |
| --- | --- | --- | --- |
| ログインの直後に GUI が先に動く | 待機する | 登録の読み込み前なので、GUI が読み込みも行う必要がある | launchd の側は終わる |
| GUI が落ちる | 変わらない | 変わらない | 変わらない |
| デーモンが落ちる | 引き継ぐ | launchd が起動し直す | GUI のデーモンなら戻らない |
| `config.toml` が無い状態で始め、後で保存する | 待機する | GUI が直接起動するので、空振りが残る | launchd の側は終わる |
| サービスが古い実行ファイルを指す | 古い版が待機しうる。`daemon install` で直る | 古い版が動くか、起動できない | 古い版は今のまま失敗を続ける |

`ThrottleInterval` を延ばす案も採らない。
空振りの回数が減るだけで、デーモンが落ちたときの復帰が遅くなる。

## 参考文献

- `man launchd.plist`（macOS）
- [root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md)（GUI がロックを見て二重の起動を避ける決定）
