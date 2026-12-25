# ADR 0260: 起動中のデーモンを見分け、止めずに起動が終わるのを待つ

Status: accepted-pending {"depends":["docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0242-service-daemon-waits-for-engine-lock.md","docs/adr/0243-poll-daemon-off-ui-thread.md","docs/adr/0244-restart-daemon-without-config-file.md","docs/adr/0253-attach-automatically-when-late-daemon-answers.md"]}

## 文脈

負荷の高いマシンで `Restart Daemon` を押すと、GUI が `NOT RESPONDING` になり、もう一度押すと、起動が初めからやり直しになる。
デーモンは固まっておらず、起動に時間がかかっていただけである。
デーモンは起動を終えるまで IPC に応答しないので、GUI と CLI からは、固まったデーモンと区別できない。
GUI の案内は `Restart Daemon` を勧め、送った `Shutdown` は起動を終えた直後に効くので、案内に従うほど復旧が遅れる。

本 ADR は、起動中のデーモンを見分け、再起動の要求と表示を直す。
固まったデーモンの強制終了は [root ADR 0255](0255-force-restart-unresponsive-daemon.md) で扱う。本 ADR は、それが無くても実装できる。

本 ADR では、次の語を使う。

- 持ち主: `engine.lock` のロックを持つプロセス。
- 起動中: 持ち主になってから、メインループに入って IPC に応答し始めるまでの間。
- サービス: OS がデーモンを起動する登録（[root ADR 0242](0242-service-daemon-waits-for-engine-lock.md) と同じ）。

## 判断項目

次の 4 点は、指示者が決める。
本文は、すべて推す案で書いている。

1. 起動中と固まった状態を、どう見分けるか。
   - 案 A（推す）: デーモンが、起動の段階を実行時ディレクトリの `engine.state` に書く。起動中と書かれていて、120 秒以内なら起動中とみなす。どの OS でも、IPC に頼らずに読める。代償は、ファイルが一つ増えることと、起動の途中で固まったデーモンも 120 秒は起動中と示すことである。
   - 案 B: 持ち主になってからの時間だけを見る。デーモンを変えずに済むが、起動を終えてすぐに固まったデーモンも、起動中とみなす。
   - 案 C: `engine.lock` に段階を書く。Windows ではロックの間に読めず、中身を PID だけと決めて読む今の CLI と GUI も壊れる。
   - 案 D: 別のスレッドが、起動中も IPC に答える。最も正確だが、IPC の処理と起動の順序を変えることになる。
2. 起動中に再起動を頼まれたら、どうするか。
   - 案 A（推す）: `Shutdown` を送らず、起動が終わるのを待ち、終われば起動し直さずに成功とする。代償は、最長で 120 秒待つことと、起動中に `voxid` を更新して再起動を頼んでも、古い版のまま動くことである。
   - 案 B: 今と同じく `Shutdown` を送る。起動を終えた直後に止まり、同じ時間をかけて起動し直す。
3. 起動中の表示を変えるか。
   - 案 A（推す）: `NOT RESPONDING` の代わりに `STARTING` と示し、待つように案内する。代償は、GUI の状態が一つ増えることである。
   - 案 B: 変えない。2 の案 A だけでも起動のやり直しは防げるが、誤った案内が残る。
4. 起動中に変わった設定ファイルを、起動の後に読むか。
   - 案 A（推す）: 読む。今は読まれず、2 の案 A では、再起動を頼んでも反映されないためである。代償は、起動の直後に再読みこみが一度入ることである。
   - 案 B: 範囲外とする。設定の変更は、次に保存するか、起動を終えてから再起動するまで反映されない。

## 調査した事項

コードは `origin/main` の `f323005` で読んだ。
以下の `cli/` は `crates/voxid-cli/src/`、`gui/` は `crates/voxid-gui/src/`、`core/` は `crates/voxid/src/` を指す。

### 1. 実例

負荷平均が 273 の macOS で `Restart Daemon` を押したときの、`daemon.log` の時刻（UTC）は次のとおりである。

| 時刻 | 記録 |
| --- | --- |
| 18:44:07.391 | 前のデーモンが `stopped reason=shutdown` |
| 18:44:58.758 | PID 99531 が `running headless` |
| 18:44:58.833 | PID 99531 が `stopped reason=shutdown callbacks=0` |
| 18:45:43.893 | PID 17622 が `running headless` |

PID 99531 は、起動を終えた 0.075 秒後に終わった。起動中に届いた `Shutdown` を、メインループの初めに処理したとみられる。
PID 17622 のプロセスは 18:44:58 に始まり、`running` まで約 45 秒かかった。その後の `status` には 0.2 秒で応答した。

### 2. 起動中に応答しない理由

デーモンは、IPC の要求をメインループの中だけで読む（`core/host/mod.rs:429`、`:550` の `server.poll`）。
ロックを取ってからメインループまでに、次の二つの区間がある。

- 端点が無い区間: サービスのデーモンは、ロックを取った後に、設定の読みこみと、ドライバーと権限の検査をしてから、IPC の端点を開く（同 `:188-216`）。この間は、つながらない。サービスでないデーモンは、検査の後にロックを取るので、この区間はごく短い。
- 端点があり、応答が無い区間: 共有メモリ、音声ファイルの読みこみ、音声の入出力の開始が続く（同 `:225-373`）。この間に届いた要求は溜まり、メインループに入ってから処理される。

### 3. 今の CLI と GUI

- `voxid daemon restart` は、`Shutdown` の応答を最長 5 秒待ち（`core/engine/ipc/mod.rs:39`）、終わるのを 3 秒、起動の後の `Hello` を 5 秒待つ（`cli/daemon_cmd.rs:429-430`）。起動に 5 秒より長くかかると、起動できていても失敗を返す。
- GUI は、応答が 3 秒無いと `NOT RESPONDING` とする（`gui/bridge/daemon_poll.rs:18`）。診断の案内は `If it does not recover, press Restart Daemon.` である（`gui/degraded.rs:437`）。
- まだつながっていない GUI は、5 秒待ってもロックが握られていれば `AlreadyRunning` で失敗する（`gui/bridge/startup.rs:504-505`）。その後は、デーモンが応答すれば自動でつながる（[root ADR 0253](0253-attach-automatically-when-late-daemon-answers.md)）。

### 4. 起動中に変わった設定

ホットリロードは、メインループに入る時の更新時刻を基準にする（`core/host/mod.rs:424`、`core/host/config_watch.rs:68-71`）。
設定を読むのは起動の初めなので（`core/host/mod.rs:195`）、その間に保存された `config.toml` は、変わったと判断されない。

## 実装すること

### 1. `engine.state`

デーモンは、実行時ディレクトリの `engine.state` に、次の JSON を書く。

| 項目 | 内容 |
| --- | --- |
| `pid` | 自分の PID |
| `process_started` | OS が答える、自分のプロセスの開始時刻。単位は OS のままとし、等しいかだけを比べる（macOS は `proc_bsdinfo`、Linux は `/proc/self/stat` の `starttime`、Windows は `GetProcessTimes`） |
| `phase` | `starting` または `ready` |

ロックを取った直後に `starting` を、メインループに入る直前に `ready` を書く。
正常に終わるときは、ロックを放す前に消す。
途中の内容を読まれないように、別の名前で書いてから置き換える。
書けないときは、警告を標準エラー出力に出して動き続ける。

`process_started` は、強制終了で残ったファイルの PID が、別のプロセスに使いまわされたことを見分けるためにある。

### 2. 状態の決めかた

読む側は、上から順に当てはめる。

| 条件 | 状態 |
| --- | --- |
| ロックが握られていない | 動いていない |
| `engine.state` が無いか、読めないか、持ち主のものでない | 不明 |
| `phase` が `ready` | 起動を終えた |
| `phase` が `starting` で、ファイルの更新時刻から 120 秒たっていない | 起動中 |
| 上のどれでもない | 起動が長すぎる |

持ち主のものとは、`pid` のプロセスが生きていて、その開始時刻が `process_started` と等しく、`engine.lock` の PID を読めるならそれとも等しいことをいう。
ロックを取ってから書くまでの短い間も「不明」になるので、1 秒おいて一度だけ読み直す。
更新時刻が今より後のときは、時計が戻されたとみて、「起動が長すぎる」とする。

「起動中」のほかは、すべて今と同じに扱う。
`engine.state` を書かない古い版のデーモンは「不明」になり、今までどおり再起動できる。

120 秒は、実例の約 45 秒に余裕を足した値で、これより遅い起動が無いことは確かめていない。

### 3. `voxid daemon restart`

設定ファイルの有無を確かめた後（[root ADR 0244](0244-restart-daemon-without-config-file.md)）、`Shutdown` を送る前に状態を見る。
起動中なら、`Shutdown` もサービスのコマンドも送らず、起動中でなくなるまで待つ。

- 起動を終え、`Hello` に応答したら、起動し直さずに終了コード 0 で終わり、その旨を示す。
- 起動が長すぎるか、持ち主がいなくなったら、今の再起動の手順に進む。

今の手順の最後に、起動した新しいデーモンの `Hello` を待つときも、持ち主が起動中の間は失敗にしない。
持ち主がいない間の待ちは今と同じ 5 秒とし、macOS のサービスだけは 15 秒とする。
launchd は、既定では同じジョブを 10 秒に 1 回より多く起動しない（`man launchd.plist` の `ThrottleInterval`）ためである。

### 4. GUI の表示

応答が 3 秒無いとき、GUI は状態を 1 秒おきに見て、起動中なら次のように示す。

| 場所 | 起動中の表示 |
| --- | --- |
| `audio-status-label` | `STARTING` |
| トレイの行 | `Daemon: Starting...` |
| 診断 | 題 `Audio service is starting`、本文 `The audio service is still starting and does not answer yet. This can take a minute on a busy computer, or longer if the system is asking for a permission. Wait for it to finish.` |
| 操作を断る文 | `the audio daemon is still starting, so nothing was changed; try again when it is ready` |

操作を断ること、つながっている扱いにすること、応答が届けば元に戻ることは、`NOT RESPONDING` と同じである（[root ADR 0243](0243-poll-daemon-off-ui-thread.md)）。
起動中でなくなっても応答が無ければ、`NOT RESPONDING` に変わる。
`Restart Daemon` は押せるままにする。押しても 3 節のとおり待つだけで、その間、トレイは今と同じく `Restarting` を示す。

まだつながっていない GUI の再接続が `AlreadyRunning` で失敗したときは、起動中なら、上の診断の本文を理由として示す。
接続は、[root ADR 0253](0253-attach-automatically-when-late-daemon-answers.md) の自動の接続に任せる。

### 5. 起動中に変わった設定

ホットリロードの基準にする `config.toml` の更新時刻を、起動の初めに設定を読む直前に取る。
使用中のプロファイルのファイルの更新時刻は、設定を読んだ直後に取る。どのファイルかは、設定を読むまで分からないためである。
起動中に変わっていれば、メインループの初めの確かめが、今のホットリロードと同じ手順で読む。

### 6. ほかの ADR と文書

採択するときに、次の ADR の `Status` 行に本 ADR による変更を足す。
`kind` は、どちらも `supplement` とする。

| ADR | `part` | 内容 |
| --- | --- | --- |
| [root ADR 0174](0174-tray-daemon-status-and-restart.md) | 実装すること / 3. 共通 voxid daemon restart CLI ヘルパーと OS 別手順 | 起動中のデーモンは止めずに待つ |
| [root ADR 0243](0243-poll-daemon-off-ui-thread.md) | 実装すること / 3. 応答が無いときの表示と操作 | 起動中のデーモンは、起動中と示す |

`docs/specifications.md` の、実行時ディレクトリ、ホットリロード、`daemon restart`、応答が無いときの節を直す。
README の `NOT RESPONDING` の段落に、`STARTING` を足す。

## 実装しないこと

- 起動中に溜まった `Shutdown` の扱いの変更。`voxid daemon stop` や `Stop Engine & Quit` は止めることを頼む操作なので、起動の直後に効くのが正しい。`voxid daemon restart` は、起動中には送らなくなる。
- 起動を速くすることと、起動の順序の変更。
- 固まったデーモンの強制終了。

## 型とデータ構造

```rust
// crates/voxid/src/engine/lock.rs
/// `starting` のデーモンを、起動中とみなす時間の上限。
pub const STARTUP_GRACE: Duration = Duration::from_secs(120);

#[derive(Serialize, Deserialize)]
pub struct EngineState {
    pub pid: u32,
    pub process_started: u64,
    pub phase: EnginePhase,
}

#[serde(rename_all = "snake_case")]
pub enum EnginePhase {
    Starting,
    Ready,
}

pub enum DaemonPhase {
    NotRunning,
    Unknown,
    Ready,
    Starting,
    StartupOverdue,
}

// crates/voxid/src/daemon.rs
pub enum DaemonRestartStep {
    // 今ある段に足す。計画の最初に置く。
    WaitForStartup,
}

// crates/voxid-gui/src/tray.rs
pub enum DaemonLifecycleState {
    // 今ある状態に足す。
    Starting { pid: Option<u32> },
}
```

状態の決めかたは、集めた値と今の時刻を受け取って `DaemonPhase` を返す純粋関数にする。

## CLI の呼び出しとヘルプ

引数は変わらない。

```
$ voxid daemon restart             # 起動中のとき。終了コード 0
voxid: the daemon (PID 1234) is still starting; waiting for it
already started; not restarted
```

## 不変条件

- `I1`: 起動中のデーモンに、`voxid daemon restart` は `Shutdown` もサービスのコマンドも送らない。
- `I2`: 前のデーモンが残した `engine.state` によって、新しい持ち主を「起動を終えた」とも「起動中」とも判断しない。
- `I3`: 起動中のほかの状態では、`voxid daemon restart` は今と同じ計画を実行する。
- `I4`: 起動中の間、GUI は `NOT RESPONDING` を示さない。
- `I5`: 起動の初めに設定を読んだ後に保存された `config.toml` は、起動の後に読まれる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `starting` で、120 秒の直前、ちょうど 120 秒 | 直前は起動中、ちょうどは「起動が長すぎる」 | I1, I3 |
| 更新時刻が今より後 | 「起動が長すぎる」 | I3 |
| `engine.state` が無い、空、途中で切れている | 不明 | I3 |
| `pid` のプロセスがいない、開始時刻が違う、`engine.lock` の PID と違う | 不明 | I2 |
| `engine.state` は残っているが、ロックが握られていない | 動いていない | I2 |
| 待っている間に、起動中のデーモンが終わった | 今の手順で起動する | I3 |
| 起動中に `config.toml` が変わらない、変わる | 読み直さない、一度読む | I5 |

## 受けいれ条件

- `A1`: `cargo test --workspace` と `cargo clippy --workspace --all-targets -- -D warnings` が通る。
- `A2`: 起動に 10 秒以上かかるようにしたデーモンに GUI の `Restart Daemon` を押すと、`STARTING` を経て、同じ PID のままつながる。
- `A3`: 起動に 10 秒以上かかるデーモンを `voxid daemon restart` で起動すると、失敗せずに `restarted` と示す。

## テスト設計

- `crates/voxid/src/engine/lock.rs` の単体テスト: `I2` と `I3`。純粋関数に、表の境界の値を渡す。
- `crates/voxid/src/host/config_watch.rs` の単体テスト: `I5`。
- `crates/voxid-cli/tests/adr0260_wait_for_starting_daemon.rs`: `I1`、`I3`、`A3`。隔離した実行時ディレクトリで、起動を遅らせたデーモンを動かす。サービスのコマンドは `VOXID_SERVICE_COMMAND_LOG` で記録だけにする。起動を遅らせる方法は、実装のときに決める。
- `crates/voxid-gui/tests/adr0260_starting_daemon_status.rs`: `I4`。
- `A2` は、隔離した環境で手で確かめる。普段使うデーモンとサービスには触らない。

## トレードオフ

120 秒の上限は、遅い起動と、起動の途中で固まった状態を、確実には分けない。
権限の確認を待つデーモンや、さらに遅いマシンでは、120 秒を過ぎると今の表示と再起動に戻り、起動をやり直させることがある。

`kickstart -k` が `ThrottleInterval` の 10 秒を待つかどうかは、確かめていない。
待たないなら、15 秒の待ちは、サービスが起動に失敗したときの報告を遅らせるだけになる。

## 参考文献

- `man launchd.plist`（macOS 27.0）
