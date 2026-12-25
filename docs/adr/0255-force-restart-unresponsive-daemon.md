# ADR 0255: 応答しないデーモンを、確認のうえで強制終了して起動し直せるようにする

Status: accepted-pending {"depends":["docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md","docs/adr/0233-crash-safe-recording-wav-header.md","docs/adr/0242-service-daemon-waits-for-engine-lock.md","docs/adr/0243-poll-daemon-off-ui-thread.md","docs/adr/0253-attach-automatically-when-late-daemon-answers.md","docs/adr/0260-wait-for-starting-daemon.md"]}

## 文脈

プロセスは生きているが固まったデーモンは、`Restart Daemon` を押しても入れ替わらない。
再起動は IPC の `Shutdown` を送り、デーモンが自分で終わるのを待つ手順なので、要求を読まないデーモンは終わらない。
古いデーモンが `engine.lock` を持ち続けるため、新しいデーモンも起動できない。
GUI の案内は `Restart Daemon` を勧めるが、利用者に残る手段は、OS の道具でプロセスを探して終わらせることだけである。

[root ADR 0243](0243-poll-daemon-off-ui-thread.md) は、録音中のファイルを壊すおそれを理由に、応答しないデーモンの強制終了を「実装しないこと」にした。
本 ADR は、録音への影響を調べ直し、この項目を変える。

本 ADR は [root ADR 0260](0260-wait-for-starting-daemon.md) に依存し、その後に実装する。
起動中のデーモンを固まったものと取り違えないための見分けと、相手を確かめるための `engine.state` を、そちらで決めている。

本 ADR では、`起動中`、`持ち主`、`サービス` を [root ADR 0260](0260-wait-for-starting-daemon.md) と同じ意味で使い、ほかに次の語を使う。

- 普通の再起動: `--force` を付けない `voxid daemon restart`。
- 強制終了: デーモンの協力なしに、OS がプロセスを終わらせること。Unix では `SIGKILL`、Windows では `TerminateProcess` を使う。
- 強制の再起動: 普通の再起動で終わらなかったデーモンを強制終了し、新しいデーモンを起動すること。
- 残ったデーモン: `Shutdown` を送って待った後も持ち主である、送る前と同じプロセス。

## 判断項目

次の 5 点は、指示者が決める。
本文は、すべて推す案で書いている。

1. 応答しないデーモンを強制終了する道を設けるか。
   - 案 A（推す）: 普通の再起動が失敗した後に、確認を出して強制終了する。GUI だけで復旧でき、応答できるデーモンは今までどおり自分で終わる。代償は、復旧までに操作が 2 回と 16 秒以上（待ちの上限からの見積もり）要ることである。
   - 案 B: 強制終了はせず、案内文だけを正す。変更は小さいが、利用者がプロセスを自分で探す必要があり、相手を間違える危険も残る。
   - 案 C: `NOT RESPONDING` の時点で、強制の再起動をすぐに選べるようにする。早いが、機器の切り替えなどで忙しいだけのデーモンも消してしまう。
   - 案 D: 応答が無い時間が続いたら、自動で強制終了する。人がいなくても戻るが、忙しいだけのデーモンと録音を、確認なしに止める。
2. 終わらせる相手を、どう確かめるか。
   - 案 A（推す）: ロックが今も握られていることと、持ち主の利用者、名前、開始時刻が `engine.state` と合うことを確かめる。一つでも合わなければ終わらせない。代償は、OS ごとの処理が要ることと、`engine.state` を書かない古い版は終わらせられないことである。
   - 案 B: `engine.lock` の PID だけを使う。簡単だが、残ったファイルの PID が使いまわされていると、無関係のプロセスを消しうる。Windows では読めない。
   - 案 C: 名前が `voxid` のプロセスを終わらせる。待機中のサービスや、別の実行時ディレクトリのデーモンまで消す。
3. 録音中のときの扱い。
   - 案 A（推す）: 失う長さを確認の画面に書き、利用者が選べば進む。代償は、録音の終わりの最大で約 5 秒が欠けうることである。
   - 案 B: 録音中なら断る。応答しないデーモンでは録音を止められないので、復旧できないままになる。
4. サービスがあるときの手順。
   - 案 A（推す）: 残ったデーモンを CLI が終わらせる。その後、macOS では、launchd か待機中のデーモンが引き継げばそのまま使い、引き継がなければサービスに起動を頼む。起動し始めたデーモンを止めずに済む。代償は、待機中のデーモンが更新の前の版なら、古い版のまま動くことである。
   - 案 B: 引き継いだかを見ずに、いつもサービスに起動を頼む。手順は一つになるが、`kickstart -k` が起動中のデーモンを止め、起動の時間が二重にかかる。
   - 案 C: サービスの停止に任せる。GUI や手で起動したデーモンには効かない。
5. CLI にも付けるか。
   - 案 A（推す）: `voxid daemon restart --force` を足し、GUI もこれを呼ぶ。SSH で入ったサーバーでも戻せる。代償は、確認を尋ねず、指定したことを同意とみなすことである。
   - 案 B: GUI だけに置く。手順が分かれ、再起動を CLI に一本化した [root ADR 0174](0174-tray-daemon-status-and-restart.md) に反する。

## 調査した事項

コードは `origin/main` の `f323005` で読んだ。
以下の `cli/` は `crates/voxid-cli/src/`、`gui/` は `crates/voxid-gui/src/`、`core/` は `crates/voxid/src/` を指す。

### 1. 再現

macOS の隔離した環境で、デーモンを `SIGSTOP` で止め、GUI の診断から `Restart Daemon` を押して観察した。
再起動は `daemon did not respond to IPC Hello within 5s` で失敗し、古いプロセスが残った。
`SIGCONT` で動かすと、古いデーモンは終了し、`Reconnect Audio Service` で復旧した。
実際の利用で、デーモンが固まる頻度と原因は未確認である。

### 2. 今の再起動の手順

- `Shutdown` は、メインループが見る `stop_flag` を立てるだけである（`core/host/dispatch.rs:176-177`、`core/host/mod.rs:429`）。`SIGTERM` も、同じく穏やかな停止として扱われる（`docs/specifications.md:337`）。
- 終わるのを 3 秒待ち、過ぎても次の段へ進む（`cli/daemon_cmd.rs:429`、`:474-489`）。
- Windows だけは、起動の前にロックを見て、残っていれば失敗する（同 `:448-454`）。Unix は見ないので、原因と違う `Hello` の時間切れが表示される。
- サービスには、macOS で `launchctl kickstart -k`、Linux で `systemctl --user restart`、Windows で `schtasks /End` と `/Run` を呼ぶ（`core/daemon.rs:500-551`）。`-k` と `/End` は動いているものを止めるので、サービスが動かすデーモンは、今も強制終了されうる。道が無いのは、GUI や手で起動したデーモンである。
- GUI は `voxid daemon restart` を子プロセスで動かし、失敗を標準エラーの文字列で受け取る（`gui/bridge/ipc.rs:87-117`）。

### 3. 録音中のファイル

強制終了しても、録音のファイルは壊れず、終わりの部分だけが欠ける。
[root ADR 0233](0233-crash-safe-recording-wav-header.md) が、異常終了に備えた書きこみ方をすでに入れている。

| 部分 | 長さの上限 | 強制終了の後 |
| --- | --- | --- |
| ヘッダーに入れた録音 | 上限なし | そのまま再生できる |
| ファイルに書いたが、ヘッダーに入れていない録音 | 52,095 フレーム（約 1.09 秒） | `voxid record repair --write` で戻る |
| 書き出しのスレッドが取り出し、まだ書き終えていない録音 | 4,096 フレーム（約 0.09 秒） | 失う |
| メモリのリングにある録音 | 192,000 フレーム（4 秒） | 失う |

上限の合計は約 5.2 秒で、本 ADR の「約 5 秒」はこれを指す（`core/recording.rs:16`、`:35`、`:323`、`:453-455`）。
書き出しが追いついていれば、リングはほぼ空で、欠けるのは約 1 秒までになる。
書き出しのスレッドが保存先の応答を待って止まっているときは、リングがあふれ、5 秒より長く欠けうる（コードからの推測）。
`SIGKILL` の後のファイルを読めることと、ファイルにある分が修復で全部戻ることは、今あるテストが確かめている（`crates/voxid-cli/tests/adr0233_record_repair.rs:232`）。

## 実装すること

### 1. `voxid daemon restart` の失敗を見分ける

残ったデーモンがいるために失敗したことを、`--force` が無いときも、終了コード 75（`EXIT_TEMPFAIL`）と文で示す。

| 起動の方法 | 残ったデーモンがいるときの扱い |
| --- | --- |
| デタッチして起動 | 起動せず、すぐに 75 で終わる |
| macOS と Linux のサービス | 今と同じくサービスのコマンドを呼ぶ。`Hello` の時間切れの後も残っていれば、75 で終わる |
| Windows のサービス | 今と同じく `/End` の後に確かめ、残っていれば 75 で終わる |

持ち主が替わっていれば、待機中のデーモンが引き継いだとみて、残ったデーモンとはみなさない。

### 2. `voxid daemon restart --force`

起動中のデーモンは、`--force` があっても、[root ADR 0260](0260-wait-for-starting-daemon.md) のとおり最長 120 秒待つ。
その後の手順は、次の順とする。

1. `Shutdown` を送り、終わるのを待つ。待ちは 3 秒とし、`Ok` が返ったときは、録音を閉じる時間を与えるために 10 秒とする。
2. Windows では、サービスがあれば `schtasks /End` を呼ぶ。待機中のタスクがロックを引き継ぐと、起動の前の確かめで失敗するためである。
3. 残ったデーモンがいれば、3 節の確かめをして、強制終了する。`SIGTERM` は、`Shutdown` と同じ働きなので送らない。
4. そのプロセスが終わり、ロックが空くか持ち主が替わるのを、最長 3 秒待つ。どちらも起きなければ、起動せずに失敗する。
5. macOS のサービスに起動を頼む計画のときは、新しい持ち主が現れるのを最長 3 秒待つ。現れれば、サービスのコマンドを呼ばない。待機中のデーモンは、1 秒おきにロックを試す（[root ADR 0242](0242-service-daemon-waits-for-engine-lock.md)）。
6. それ以外では、今と同じ方法で起動する。
7. [root ADR 0260](0260-wait-for-starting-daemon.md) のとおり `Hello` を待つ。

手順 3 で強制終了しなかったときは、手順 5 を飛ばし、普通の再起動と同じ計画に従う。
どの場合も、新しいデーモンはロックを取れなければ動かないので、二つのデーモンが同時に音声を扱うことは無い。

### 3. 相手の確かめ

CLI は、`Shutdown` を送る前に `engine.state` を読み、持ち主の PID と開始時刻を覚える。
強制終了の直前に、次をすべて確かめる。
一つでも満たさないか、調べられなければ、終わらせずに失敗し、理由を示す。

| 確かめること | macOS | Linux | Windows |
| --- | --- | --- | --- |
| ロックが今も握られ、`engine.state` の PID と開始時刻が、覚えたものと同じ | 確かめる | 確かめる | 確かめる |
| `engine.lock` の PID も同じ | 確かめる | 確かめる | ロックの間は読めないので、確かめない |
| プロセスの開始時刻が `engine.state` と等しい | `proc_bsdinfo` | `/proc/<pid>/stat` | `GetProcessTimes` |
| 利用者が自分と同じ | `pbi_uid` | `/proc/<pid>` の所有者 | プロセスの SID |
| 名前が `voxid` | `pbi_comm` | `/proc/<pid>/comm` | 実行ファイルの名前が `voxid.exe` |
| 確かめた相手だけを終わらせる | 確かめの直後に `kill` を呼ぶ | 確かめる前に `pidfd` を開き、それに送る | 確かめる前にハンドルを開き、それを終わらせる |

使いまわされた PID のプロセスは、開始時刻が違うので外れる。
Linux と Windows では、`pidfd` とハンドルが、開いた時のプロセスだけを指すので、確かめた後に PID が使いまわされても、別のプロセスには届かない。

対象は、`VOXID_RUNTIME_DIR` で決まる一つの実行時ディレクトリの持ち主に限る。

### 4. GUI

GUI は、普通の再起動が終了コード 75 で失敗したときだけ、強制の再起動の確認を出す。
ほかの失敗では、今と同じく失敗の文だけを出す。
確認は、録音中の再起動の確認と同じ形の画面で出し、トレイと診断には項目もボタンも足さない。

応答しないデーモンに今の状態は聞けないので、文言は、GUI が最後に受け取った `Status` で選ぶ。

| 状態 | 本文 |
| --- | --- |
| 録音中だった | `The daemon (PID 1234) did not stop. It was recording (12:34) when it last answered. Force Restart ends the daemon and the recording now. The file is kept, but up to about 5 seconds at its end can be missing. voxid record repair can recover part of them.` |
| 録音中でなかった | `The daemon (PID 1234) did not stop. Force Restart ends it now, and audio stops until the new daemon starts. If a recording started after the last answer, up to about 5 seconds at its end can be missing.` |
| 一度もつながっていない | `The daemon (PID 1234) is running but does not answer. Force Restart ends it now. If it is recording, up to about 5 seconds at the end of the file can be missing.` |

題は `Force Restart Daemon?`、ボタンは `Cancel` と `Force Restart` とする。
`Force Restart` を押すと、GUI は今の再起動の引数に `--force` を足し、同じ裏のスレッドで動かす。
確認の間にデーモンが応答したか終わったときは、確認を閉じる。

一度もつながっていないときは、利用者が押した再接続が `AlreadyRunning` で失敗し、起動中でもない場合に、同じ確認を出す。
確認の後は、CLI を動かしてからつなぎ直す。
[root ADR 0253](0253-attach-automatically-when-late-daemon-answers.md) の自動の接続は、この確認を出さず、強制の再起動の間は止める。

`NOT RESPONDING` の診断の案内は、`If it does not recover, press Restart Daemon. If the daemon does not stop, you can then force it. Restarting stops the audio and any recording.` に変える。

### 5. サーバーで動かす場合

GUI の画面を外から操作するときは、GUI、CLI、デーモンが同じマシンにあるので、上の手順がそのまま働く。
画面に入れないときは、SSH でデーモンと同じ利用者として入り、同じ `VOXID_RUNTIME_DIR` で `voxid daemon restart --force` を実行する。

### 6. ほかの ADR と文書

採択するときに、次の ADR の `Status` 行に本 ADR による変更を足す。

| ADR | `part` | `kind` | 内容 |
| --- | --- | --- | --- |
| [root ADR 0243](0243-poll-daemon-off-ui-thread.md) | 実装しないこと（「応答しないデーモンの強制終了」の項目だけ） | `replace` | 普通の再起動が失敗し、利用者が確認したときに限り、強制終了する |
| [root ADR 0174](0174-tray-daemon-status-and-restart.md) | 実装すること / 3. 共通 voxid daemon restart CLI ヘルパーと OS 別手順 | `supplement` | 終了コード 75 と `--force` を足す |
| [root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md) | 実装しないこと（`self.bridge == None` で CLI を呼ばない項目） | `supplement` | 利用者が強制の再起動を確認したときだけ、CLI を呼ぶ |

`docs/specifications.md` の `daemon restart` と応答が無いときの節、README の `NOT RESPONDING` の段落を直す。

## 実装しないこと

- 自動の強制終了と、応答を見張って再起動する仕組み。
- `voxid daemon stop`、`Stop Engine & Quit`、`Cmd+Q` での強制終了。
- Linux で、引き継いだデーモンを残して `systemctl --user restart` を省くこと。
- デーモンが固まる原因の調査と修正。
- 強制終了の後の、録音の自動の修復と再開。

## 型とデータ構造

```rust
// crates/voxid/src/driver/mod.rs
pub const EXIT_TEMPFAIL: u8 = 75;

// crates/voxid/src/daemon.rs
pub enum DaemonRestartStep {
    // 今ある段に足す。`--force` のときだけ、起動の段の直前に置く。
    ForceStop,
}

// crates/voxid-gui/src/bridge/ipc.rs
pub enum DaemonRestartError {
    /// CLI が終了コード 75 で終わった。
    StillRunning { message: String },
    Other { message: String },
}
```

`DaemonRestartController::restart_and_wait` に `force: bool` を足し、失敗を `DaemonRestartError` で返す。
相手の確かめは、集めた値を受け取って可否を返す純粋関数にする。

## CLI の呼び出しとヘルプ

```
$ voxid daemon restart             # 終了コード 75
error: the running daemon (PID 1234) did not exit; run `voxid daemon restart --force` to end it (a running recording can lose up to about 5 seconds at its end)
$ voxid daemon restart --force
voxid: the daemon (PID 1234) did not exit; ending it
restarted
$ voxid daemon restart --force     # 相手を確かめられないとき。終了コード 74
error: did not end process 1234: it does not look like the voxid daemon of this runtime directory
$ voxid daemon restart --help      # 次の行を足す
      --force  End the running daemon if it does not exit when asked; a running recording can lose up to about 5 seconds at its end
```

## 不変条件

- `I1`: `--force` が無いとき、`voxid daemon restart` は、今ある計画のサービスのコマンドのほかに、デーモンを強制終了する処理を行わない。
- `I2`: `--force` があっても、起動中のデーモンと、待ちの間に終わったデーモンには、強制終了を行わない。
- `I3`: 3 節の確かめを一つでも満たさないか、調べられないプロセスは終わらせず、新しいデーモンも起動せずに失敗する。
- `I4`: 残ったデーモンがいるために失敗した `voxid daemon restart` は、終了コード 75 で終わる。
- `I5`: GUI は、終了コード 75 か `AlreadyRunning` で終わった、利用者の操作による再起動の後にだけ確認を出し、`Force Restart` が押されるまで `--force` を渡さない。
- `I6`: 最後に受け取った `Status` が録音中なら、確認の本文は、録音が終わることと、終わりが欠けうることを含む。
- `I7`: macOS で、強制終了の後に新しい持ち主が現れたら、`launchctl` を呼ばない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 応答するデーモンに `--force`、デーモンがいない状態で `--force` | 強制終了は 0 回で、新しいデーモンが動く | I2 |
| 固まったデーモンに、指定なし | 75 で終わり、同じ PID が残る | I1, I4 |
| `engine.state` が無い、PID が別のプロセスのもの、開始時刻が一つ違う | 誰も終わらせずに失敗する | I3 |
| 強制終了の後、3 秒の直前に引き継ぐ、引き継がない | `launchctl` は 0 回、1 回 | I7 |
| 待ちの間に、待機中のデーモンが引き継いだ | 引き継いだデーモンは強制終了しない | I2 |
| 確認で `Cancel` を押す、自動の接続が続けて失敗する | `--force` は 0 回、確認は出ない | I5 |

## 受けいれ条件

- `A1`: `cargo test --workspace` と `cargo clippy --workspace --all-targets -- -D warnings` が通る。
- `A2`: Windows の CI で、止めた本物のデーモンに `--force` を使うと、新しいデーモンが応答する。
- `A3`: macOS の隔離した環境で、録音中のデーモンを `SIGSTOP` で止め、GUI の `Restart Daemon` から確認を経て復旧する。録音のファイルは再生できる。
- `A4`: サービスの試験用の環境（macOS の LaunchAgent と Linux の `systemd --user`）で、GUI が起動した固まったデーモンを `--force` で終わらせ、サービスのデーモンが動く。

## テスト設計

- `crates/voxid-cli/tests/adr0255_force_restart.rs`: `I1` から `I4`、`I7`、`A2`。隔離した実行時ディレクトリで本物のデーモンを動かし、Unix では `SIGSTOP` で止める。サービスのコマンドは `VOXID_SERVICE_COMMAND_LOG` で記録だけにする。別のプロセスには、テストが起動したものを使う。
- `crates/voxid/src/daemon.rs` の単体テスト: `I3` と、三つの OS の計画での `ForceStop` の位置。
- `crates/voxid-gui/tests/adr0255_force_restart_confirmation.rs`: `I5` と `I6`。`DaemonRestartController` を差し替える。
- `A3` と `A4` は手で確かめる。普段使うデーモンとサービスには触らない。

## トレードオフ

復旧には、普通の再起動の失敗を待つ時間がかかる。
サービスが無いとき、`Shutdown` の応答待ちの最長 5 秒と、終わるのを待つ 3 秒で、確認が出るまで約 8 秒である。強制の再起動も同じ待ちを繰り返すので、合計は約 16 秒に、起動の時間を足したものになる。
macOS と Linux のサービスがあるときは、最初の失敗に `Hello` の待ちなどが加わる。
短くすると、終わりかけのデーモンを消しやすくなる。

確認で `Cancel` を選んでも、送った `Shutdown` は取り消せない。
デーモンが後で動き出すと、そこで終わる。

macOS では、確かめてから `kill` を呼ぶまでの短い間に、デーモンが終わり、その PID が別のプロセスに使われると、別のプロセスを消しうる。
続けて呼ぶので、起こりにくいと考える（推測）。

OS の中で音声ドライバーや保存先の応答を待ち続けているプロセスは、強制終了でも終わらないことがある（推測）。
そのときは 2 節の手順 4 で失敗し、OS の再起動が要る。

全体が止まったプロセスに対する `TerminateProcess` の働きと、強制終了の後に launchd が起動し直すまでの時間は、確かめていない。
launchd が 3 秒より遅ければ、`kickstart -k` を呼ぶ今の手順に戻る。

## 参考文献

なし。
