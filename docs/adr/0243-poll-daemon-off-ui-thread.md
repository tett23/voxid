# ADR 0243: デーモンへの定期の問い合わせを UI スレッドから外す

Status: superseded {"changes":[{"part":"実装すること / 1. 問い合わせのスレッド","by":["docs/adr/0254-show-monitor-device-by-name.md"],"kind":"supplement","note":"送る要求に、機器の一覧の取得を足す。"},{"part":"実装しないこと（「応答しないデーモンの強制終了」の項目だけ）","by":["docs/adr/0255-force-restart-unresponsive-daemon.md"],"kind":"replace","note":"普通の再起動が失敗し、利用者が確認したときに限り、強制終了する。"},{"part":"実装すること / 3. 応答が無いときの表示と操作","by":["docs/adr/0260-wait-for-starting-daemon.md"],"kind":"supplement","note":"起動中のデーモンは、起動中と示す。"},{"part":"不変条件 / I2","by":["docs/adr/0263-send-audio-file-changes-off-ui-thread.md"],"kind":"supplement","note":"デッキの変更の返事待ちの間は、3 秒ではなく 60 秒とする。"},{"part":"実装しないこと（操作の送信を UI スレッドから外さない項目）","by":["docs/adr/0263-send-audio-file-changes-off-ui-thread.md"],"kind":"replace","note":"デッキの変更に限って外す。"},{"part":"実装しないこと（操作の送信を UI スレッドの外に出さない項目）","by":["docs/adr/0278-apply-device-changes-off-ui-thread.md"],"kind":"replace","note":"音声機器を開くか閉じる変更に限り、裏で送る。"},{"part":"不変条件 I2","by":["docs/adr/0278-apply-device-changes-off-ui-thread.md"],"kind":"supplement","note":"返事待ちの間の 60 秒の例外は、機器の変更にも及ぶ。"}],"depends":["docs/adr/0166-binary-ipc-and-live-diff-commit.md","docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0226-gui-always-attaches-to-daemon.md","docs/adr/0238-gui-reflects-daemon-playback-state.md"]}

## 文脈

接続は保たれているのにデーモンが応答しないと、GUI の画面が固まる。
GUI は、録音、再生、SE キュー、I/O の状態を UI スレッドで問い合わせ、応答を一つにつき最長 5 秒待つ。
待つ間は、描画も操作の受け付けも止まる。

デーモンのプロセスが止まったときは、この問題は起きない。
端点への接続がすぐに失敗するので、GUI は待たずに `STOPPED` と表示する（[ADR 0174](0174-tray-daemon-status-and-restart.md)）。
残るのは、プロセスは生きているが応答しないときの扱いで、これを決めた ADR は無い。

## 決定済みのこと

1. 応答が無い間の操作は、送らずに「応答が無い」と伝え、値を変えない。
   送って待つ案では、固まるのは操作したときだけになるが、一回の操作で最長 10 秒止まり、結果も分からない。
2. 「応答が無い」と表示するまでの時間は、3 秒とする。
   1 秒にすると早く気づけるが、機器の切り替えなどでデーモンが忙しいだけのときにも出やすい。

## 調査した事項

コミット `aa457cb` を macOS で調べた。

- 応答しない模擬デーモンにつないだ GUI で `tick_ui_outcome()` を一回呼ぶと、戻るまでに 30.0 秒かかった。模擬デーモンは、端点を開いたまま要求を読まない。
- 一つの要求の待ち時間の上限は 5 秒である（`crates/voxid/src/engine/ipc/mod.rs:39` の `CLIENT_IO_TIMEOUT`）。時間切れのときは、接続と `Hello` を一回やり直す（同 `is_reconnectable_io_error` と `send`）ので、一つの要求で最長 10 秒待つ。
- 一回のティックは、`Status`、`SeQueueStatus`、`PlaybackStatus`、`IoDiagnostics` を順に送りうる（`crates/voxid-gui/src/app/mod.rs` の `tick_ui_outcome`）。
- デーモンは、IPC の要求、設定の読み直し、OBS の受信を一つのループで順に処理する（`crates/voxid/src/host/mod.rs:504-564`）。一つの処理が長引くと、その間はどの要求にも応答しない。
- 端点が受け付ける接続の上限は 16 である（`crates/voxid/src/engine/ipc/mod.rs:31` の `MAX_IPC_CONNECTIONS`）。

実際のデーモンが何秒も応答しなくなる頻度と条件は、未確認である。

## 実装すること

### 1. 問い合わせのスレッド

`AttachedClient` の GUI は、問い合わせのためのスレッドを一つ持つ。
このスレッドは、操作の送信とは別の `PersistentIpcClient` を持ち、今と同じ間隔で同じ要求を送る。
UI スレッドは、届いた結果をティックごとに待たずに受け取り、今と同じ規則で表示へ写す。

要求の種類と間隔は変えないので、デーモンの負荷は接続が一つ増えるだけである。
前の要求の応答を待つ間は、次の要求を送らない。

### 2. 操作と問い合わせの順序

GUI の操作の後に古い応答で表示が戻らないように、操作に番号を付ける。
UI スレッドは、操作が成功するたびに番号を一つ進め、問い合わせに今の番号を添える。
番号が今より古い応答は捨てる。
[root ADR 0238](0238-gui-reflects-daemon-playback-state.md) の「同じスレッドから順に送るので、`settled` が真の応答は操作の結果を含む」という前提は、この番号で置き換える。

### 3. 応答が無いときの表示と操作

送った要求に 3 秒応答が無いとき、GUI は「応答が無い」状態になる。
`audio-status-label` は `NOT RESPONDING`、トレイのデーモンの行は `Daemon: Not responding`、トレイのアイコンは切断のものとする。
診断は `Restart Daemon` を案内する。

この状態の間、GUI は操作を送らず、`last_error` に理由を出し、値を変えない。
応答が一つでも届くと、元の表示に戻る。

接続は保たれているので、`is_connected()` は真のままにする。
偽にすると、`Cmd+Q` がデーモンを止める終了として扱われ、忙しいだけのデーモンまで止めてしまう（`crates/voxid-gui/src/quit_guard.rs:143-166`）。
終了の前の録音の確認には、最後に受け取った状態を使う。

### 4. 仕様書

`docs/specifications.md` の、接続していたデーモンが止まったときの節に、応答が無いときの扱いを足す。

## 実装しないこと

- 止まったデーモンの自動の起動。[root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) のとおり、利用者が `Reconnect Audio Service` を押す。GUI が起動すると、意図して止めたデーモンまで動き出す。
- 応答しないデーモンの強制終了。録音中のファイルを壊すおそれがある。
- 操作の送信を UI スレッドから外すこと。応答がある間の待ちは今のとおり残る。
- `CLIENT_IO_TIMEOUT` の変更。CLI も使う値である。機器を開き直す要求は、応答まで長くかかると推測する。

## 型とデータ構造

```rust
/// 問い合わせのスレッドへ送る要求。
struct PollRequest {
    request: IpcRequest,
    /// 送った時点で成功していた操作の数。
    generation: u64,
}

/// 問い合わせのスレッドから届く結果。
struct PollAnswer {
    generation: u64,
    result: Result<IpcResponse, EngineError>,
}

enum DaemonLifecycleState {
    // 今ある状態に足す。`is_connected()` は真を返す。
    NotResponding { pid: Option<u32> },
}
```

## 不変条件

- `I1`: デーモンが応答しない間も、`tick_ui_outcome()` は IPC の応答を待たずに戻る。
- `I2`: 応答を待つ時間が 3 秒以上のとき、かつそのときだけ、状態は `NotResponding` になる。
- `I3`: `NotResponding` の間の操作は、要求を送らず、`last_error` を設定し、設定の値を変えない。
- `I4`: `NotResponding` の間に応答が届くと、次のティックで `Running` に戻る。
- `I5`: 操作より前の番号を持つ応答は、表示を変えない。
- `I6`: 応答を待っている定期の要求は、同時に一つまでである。
- `I7`: `NotResponding` の間に `Cmd+Q` を押しても、デーモンへ `Shutdown` を送らない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| デーモンが要求を読まない | ティックは待たずに戻る | `I1, I6` |
| 応答までの時間が 2,999 ms | `Running` のまま | `I2` |
| 応答までの時間が 3,000 ms | `NotResponding` になる | `I2` |
| `NotResponding` の間に音量を変える | 値は変わらず、理由が出る | `I3` |
| `NotResponding` の後に応答が届く | `Running` に戻る | `I4` |
| `NotResponding` の間に `Cmd+Q` を押す | GUI だけが終わるか、トレイに残る | `I7` |
| 再生の操作の後に、その前に送った問い合わせの応答が届く | 表示は操作の結果のまま | `I5` |

## 受けいれ条件

- `A1`: 応答しない模擬デーモンにつないだ GUI で、`tick_ui_outcome()` が 100 ms 以内に戻る。
- `A2`: 普段の稼働で、デーモンへ送る定期の要求の数が今より増えない。
- `A3`: macOS で、隔離した環境のデーモンを `SIGSTOP` で止めると、画面が動き続け、`NOT RESPONDING` と表示する。`SIGCONT` で元に戻る。

## テスト設計

- `adr0243_i1_i6_a1_silent_daemon_does_not_block_the_tick`: 要求を読まない模擬デーモンで、ティックの時間と送った要求の数を測る。
- `adr0243_i2_i4_not_responding_boundary`: 時刻を差し替え、2,999 ms、3,000 ms、応答の後の状態を確かめる。
- `adr0243_i3_operations_are_refused_while_not_responding`: 音量の変更が送られず、値が変わらないことを確かめる。
- `adr0243_i5_stale_answer_is_dropped`: 操作の前に送った問い合わせの応答を後から渡し、表示が変わらないことを確かめる。
- `adr0243_i7_quit_keeps_a_silent_daemon`: 応答しない模擬デーモンで `Cmd+Q` の終了の種類が `DetachKeepDaemon` であることを確かめる。
- `adr0243_a2_poll_count_is_unchanged`: 模擬デーモンで、一定の時間に届く要求の数を、変更の前の値と比べる。
- `A3` は、手で確かめる。

## トレードオフ

スレッドと番号が増え、状態の流れは今より追いにくくなる。
代わりに待ち時間の上限だけを短くする案もあるが、採らない。
上限を 250 ms にしても一回のティックで何度も待つので画面は引っかかり、忙しいだけのデーモンへの問い合わせは失敗しやすくなる。

応答が無い間に操作を断ると、利用者は値を変えられない。
しかし、送っても結果は分からず、画面が固まるので、断って理由を示すほうが分かりやすい。

## 参考文献

なし
