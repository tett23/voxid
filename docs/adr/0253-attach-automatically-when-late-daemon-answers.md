# ADR 0253: 起動時につながらなかったデーモンが応答したら、GUI が自動でつなぐ

Status: accepted-pending {"depends":["docs/adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md","docs/adr/0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md","docs/adr/0226-gui-always-attaches-to-daemon.md","docs/adr/0240-split-voxid-app-state-by-responsibility.md","docs/adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md","docs/adr/0243-poll-daemon-off-ui-thread.md"]}

## 文脈

GUI は、起動時に常駐デーモンの応答を 5 秒待ち、つながらなければ未接続のまま開く。
その後にデーモンが応答できるようになっても、GUI は気づかない。
利用者が `Restart Daemon` か `Reconnect Audio Service` を押すか、GUI を開き直すまで、未接続のままである。

この状態は、デーモンの起動が遅いだけで起きる。
マシンの負荷が高いとき、GUI は `Resource temporarily unavailable (os error 35)` と `DEGRADED` を示し、デーモンが動き出した後も 30 秒以上つながらなかった。
GUI を開き直すと、つながった。
[root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md) は、権限の確認のためにデーモンの待ち受けまで 46 秒かかった事例を記録している。

一方、一度つながったデーモンが止まって戻ったときは、操作なしでつながり直す（[root ADR 0243](0243-poll-daemon-off-ui-thread.md)）。
起動時だけ手動なのは、問い合わせのスレッドを持つ `GuiEngineBridge` が、つながった後にしか無いためである。

本 ADR は、最初の接続に失敗した後の自動の接続を決める。
サーバーではデーモンと GUI の起動の順が決まらず、画面の前に人がいるとも限らないので、操作なしでつながる必要がある。

本 ADR では、次の語を使う。

- 未接続: `VoxidApp::bridge` が `None` である状態。製品のコードでは、起動時の接続に失敗してから最初につながるまでの間だけである。
- 自動の接続: 本 ADR で足す、操作によらない接続。
- 手動の再接続: `start_bridge_reinit` による接続。`Restart Daemon`、`Reconnect Audio Service`、`Retry` から始まる。

## 判断項目

次の 2 点は、指示者が決める。
本文は、推す案で書いている。

1. 未接続の GUI を、どうつなぐか。
   - 案 A（推す）: UI スレッドの外で 2 秒おきに `Hello` を試し、応答があればつなぐ。デーモンは起動しない。
   - 案 B: 起動時の待ちを延ばす。待つ間は画面が出ず、46 秒の事例に合わせると 1 分近く止まる。延ばした時間を超えれば、同じ問題が残る。
   - 案 C: 今のまま、手動だけにする。変更は要らないが、利用者は、デーモンが応答できるようになった時を自分で見つけて押す必要がある。
2. 未接続の間に GUI で変えた設定を、つながったときにどうするか。
   - 案 A（推す）: デーモンの設定に置き換え、残らなかったことを知らせる。今も置き換えるが、知らせない。
   - 案 B: 未接続の間は設定の変更を断る。止まったデーモンでの扱いと揃い、失うものが無い。ただし、設定を変えるすべての入口と、`bridge` なしで設定を変える今のテストを直す必要がある。
   - 案 C: 変更をデーモンの設定に重ねる。未接続の画面は利用者の設定ではなく既定の設定を示すので、別の設定への変更を重ねることになり、意図しない結果になりうる。

## 調査した事項

`origin/main` の `b2807b3` に、起動時の `Hello` をやり直す修正（ブランチ `fix/gui-attach-retry`、作成時は未コミット）を加えたコードを読んだ。
行番号は、このコードのものである。
ビルドとテストは動かしていない。
文脈に書いた高負荷での現象は、本 ADR の依頼に書かれた報告による。
以下の `app/` と `bridge/` は `crates/voxid-gui/src/` の下、`ipc/` は `crates/voxid/src/engine/ipc/` を指す。

### 1. 起動時の待ち

- 待ちの期限は 5 秒で（`bridge/startup.rs:19` の `DAEMON_AUTOSTART_TIMEOUT`）、一つの読み書きの時間切れも 5 秒である（`ipc/mod.rs:39` の `CLIENT_IO_TIMEOUT`）。端点が開いていて返事が無いときは、1 回の `Hello` が期限を使い切る。
- `fix/gui-attach-retry` は、返事の無い `Hello` を期限までやり直し、期限が来れば `NotRunning` か `AlreadyRunning` を返す（`bridge/startup.rs:412-424`）。期限は延びないので、5 秒より遅いデーモンにはつながらない。
- この待ちは、`VoxidApp` を作る関数の中で UI スレッドを止める（`app/mod.rs:1157-1181`）。
- `bridge` に `None` を入れるのは、この起動の失敗のほかには、テスト用の `detach_bridge_for_test` だけである（`app/driver_assets.rs`）。

### 2. 起動に失敗した後

- `follow_daemon` は、未接続なら何もしない（`app/bridge_link_adapter.rs:171-173`）。
- 手動の再接続は、別のスレッドで `prepare_reinit` を動かす（`app/bridge_link.rs:115-136`）。ロックが握られていなければ、デーモンを起動する（`bridge/startup.rs:409-411`）。
- 手動の再接続の間、トレイは `Restarting` を示し、`Restart Daemon` を押せない（`app/tray_controller.rs:60-61`）。
- 結果は、ウィンドウが見えるときも見えないときも受け取る（`app/mod.rs:1663`、`:1706`、`app/tray_controller.rs:511`）。
- 接続済みの GUI の問い合わせは、版の不一致の後も止まらない。止めるのは、GUI が頼んだ再起動の間と終了の後だけである（`bridge/daemon_poll.rs:257-261`）。

### 3. 接続の仕上げ

接続の仕上げは UI スレッドで行い、デーモンに要求を送って応答を待つ。

- `Status` と `IoDiagnostics`（`bridge/startup.rs:581-587`）
- 画面の状態を作るときの、2 回目の `Status`（`app/mod.rs:1584`、`bridge/mod.rs:549`、`:769`）
- `CatalogList`（`app/mod.rs:1593`、`bridge/assets.rs:100`）
- SE キューが変わるときの `SeQueueStatus`（`app/actions.rs:40-42`、`app/views/bgm_se.rs:749-754`）
- 診断を開いているときの、2 回目の `IoDiagnostics`（`app/views/degraded_modal.rs:193`）

応答が無いと、一つの要求で最長 10 秒待つ（[root ADR 0243](0243-poll-daemon-off-ui-thread.md) の「調査した事項」）。

### 4. 未接続の間の編集

- 未接続の `desired_config` は `VoxidConfig::default()` から始まる（`app/mod.rs:1271-1273`）。設定の変更は `desired_config` に入るだけで、保存も送信もされない（`app/actions.rs:116-118`）。
- つながると、`desired_config` はデーモンの設定に置き換わる（`app/mod.rs:1588`、`app/actions.rs:36-38`）。
- `undo_stack` と `redo_stack` は、つながっても消えない（`app/mod.rs:1583-1646`）。このため、未接続の間に設定を変え、つながった後に `Undo` を押すと、既定の設定をもとにした内容が `bridge.commit` でデーモンに送られる（`app/actions.rs:220-231`）。コードから読み取った経路で、実機では確かめていない。

### 5. デーモンの側

- デーモンは、一度に受け付ける接続を 16 までとし、超えた接続を閉じる（`ipc/mod.rs:31`、`:229-231`）。相手が閉じた接続は、読み取りのときに捨てる（同 `:272-289`）。
- 端点が無いか接続を拒むとき、接続はすぐに `NotRunning` で失敗する（Unix は `ipc/transport/unix.rs:215-224`、Windows は `ipc/transport/windows.rs:616-618`）。Windows のパイプが埋まっているときは、最長 5 秒待つ（同 `:619-628`）。

## 実装すること

### 1. 接続を試すスレッド

`BridgeLink` は、未接続の間だけ、接続を試すスレッドを一つ持つ。
このスレッドは次を繰り返し、つながるか、止められると終わる。

1. エンジンの端点に接続し、`Hello` を送る。
2. 応答があれば、`config.toml` を読んで検証し、同じ接続で `GetConfig` を送る。
3. `GetConfig` にも応答があれば、`Status`、`IoDiagnostics`、`CatalogList` を送り、結果をまとめて UI スレッドに渡して終わる。この三つは、失敗しても接続の失敗とは扱わない。
4. つながらなければ、試みが終わってから 2 秒待ち、1 に戻る。

このスレッドは、デーモンを起動せず、設定や録音を変える要求を送らない。
デーモンを起動しないのは、利用者が意図して止めたデーモンを動かさないためである（[root ADR 0243](0243-poll-daemon-off-ui-thread.md) の「実装しないこと」）。

手順 2 で `config.toml` を `GetConfig` より先に読むのは、その文面を、外の変更と GUI の変更を重ねるときの基準にするためである（[root ADR 0241](0241-merge-unsaved-gui-edits-with-external-config-changes.md) の 2 節）。

一回の時間切れは、今の 5 秒のままにする。
応答に 5 秒を超えるデーモンにつないでも、GUI はすぐに `NOT RESPONDING` になり、操作を断るためである。

### 2. 始めるときと止めるとき

UI スレッドは、手動の再接続の結果を受け取る `poll_bridge_reinit` で、自動の接続も扱う。
この関数は、ウィンドウが見えるときも、トレイに隠れているときも呼ばれる。

| 状態 | 自動の接続 |
| --- | --- |
| 未接続で、手動の再接続も終了の処理も進んでいない | 動かす |
| 手動の再接続が始まった | 止め、届いていた結果も捨てる |
| 手動の再接続が失敗した | また動かす |
| つながった | 止める。その後は [root ADR 0243](0243-poll-daemon-off-ui-thread.md) の問い合わせが追う |
| GUI の終了が決まった | 止め、届いた結果も使わない |

手動の再接続を優先するのは、デーモンの起動も行うためである。
止めるときは、スレッドの終わりを待たない。
2 秒の待ちの間ならすぐに終わり、応答を待っている間なら、その応答か時間切れの後に終わる。
また動かすのは、止めたスレッドが終わった後にする。試みが重ならないようにするためである。

### 3. 失敗の扱い

自動の接続は、失敗の理由によらず続ける。
版の不一致や `config.toml` の誤りも、デーモンの更新やファイルの修正で直り、接続済みの GUI も版の不一致の後に問い合わせを続けるためである。

表示は、デーモンが応答したのにつながらなかったときだけ、新しい理由に替える。
応答が無いだけの試みで替えると、版の不一致のような役に立つ理由が `NotRunning` で隠れるためである。

| 試みの結果 | `disconnected_daemon_lifecycle` | `last_error` |
| --- | --- | --- |
| 端点が無い、時間切れ、途中で切れた | 変えない | 変えない |
| `ProtocolMismatch` | `Error { message }` | 失敗の文 |
| `config.toml` の誤り、誤った形の応答 | `Disconnected` | 失敗の文 |

状態の決め方は、起動時の `startup_failure_lifecycle` と同じである。
`last_error` は、空か、前の接続の失敗の文であるときだけ替える。
同じ理由が続く間は、何も変えず、再描画もしない。

### 4. つながったとき

つながったときの処理は、手動の再接続と同じ `apply_reinitialized_bridge` を使い、次を変える。
2 から 4 は、手動の再接続にも当てはまる。

1. 自動の接続は、`last_error` を、起動か再接続の失敗の文であるとき、または `NotRunning` の文であるときだけ消す。ほかの失敗は、利用者がまだ読んでいないことがあるので残す。手動の再接続は、今と同じくすべて消す。
2. UI スレッドは、デーモンに要求を送って待たない。`Status`、`IoDiagnostics`、`CatalogList` は 1 節のスレッドの結果を使い、SE キューの状態は定期の問い合わせに任せる。手動の再接続でも、この三つは `prepare_reinit` のスレッドで受け取る。仕上げの中の 2 回目の `Status` と `IoDiagnostics` は送らない。`Status` と `IoDiagnostics` を受け取れなかったときは定期の問い合わせで後から取り、`CatalogList` を受け取れなかったときは、今と同じく GUI のプロセスで一覧を作る。
3. `undo_stack` と `redo_stack` を空にする。既定の設定をもとにした内容を、利用者の設定に書かないためである。
4. 未接続の間に `desired_config` が変わっていれば、デーモンの設定に置き換えた後、`last_error` に "Changes made before the audio service connected were not kept." と出す（判断項目 2 の案 A）。

仕上げは、録音を始めることも止めることもない。
デーモンが録音中なら、受け取った `Status` で録音中と表示する。
`config.toml` が旧形式なら、起動時と同じく、つながった後に GUI が移行した内容を保存する。

### 5. GUI の表示

画面の要素は足さない。
自動の接続の間、トレイは `Restarting` にせず、今の `Daemon: Disconnected` か `Daemon: Error` のままにする。
`Restart Daemon` と `Reconnect Audio Service` は押せるままにし、読み込み中の印も出さない。
いつ応答するか分からない待ちで操作を止めると、デーモンが動いていないときに起動できなくなるためである。

つながると、`last_error` にほかの文が無ければ、状態の表示は操作なしで普段のものに変わる。
診断を開いていれば、手動の再接続と同じ結果の文を出す。

### 6. 費用

2 秒の間隔は、つながるまでの遅れと費用の兼ね合いで選んだ。
デーモンが応答できるようになってから試みるまでの遅れは、最長 2 秒である。

- デーモンが無いとき: 2 秒に 1 回、すぐに失敗する接続を行う。要求は送らない。接続済みの GUI がトレイに隠れているときの、1 秒ごとの `Status` より少ない。
- 端点は開いているが応答が無いとき: 5 秒の時間切れと 2 秒の待ちで、約 7 秒に 1 回の `Hello` になる。同時に開く接続は一つである。
- UI スレッド: ティックごとに、届いた結果があるかを待たずに見る。

応答が無い状態が約 2 分続くと、閉じた接続が 16 を超えてデーモンの待ち行列に残りうる。
そのときは、動き出したデーモンが新しい接続を一度断ることがあるが、次の試みでつながると推測する。

CPU の使用率は計測していないので、受けいれ条件で記録する。

### 7. OS ごとの扱いとサーバー

macOS、Linux、Windows は、同じコードで動かす。
`wasm32` は、プロセスの中のエンジンを使い、待つデーモンが無いので対象にしない。

サーバーでは、GUI をサーバーの上で動かし、画面を外から操作する使い方で働く。
別のマシンのデーモンにつなぐリモート GUI は、まだ無い（[root ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md)）。
自動の接続は `Hello` と読み取りの要求だけを使うが、`config.toml` を同じマシンで読む点は、[root ADR 0241](0241-merge-unsaved-gui-edits-with-external-config-changes.md) と同じくリモート GUI を作るときに見直す。

### 8. ほかの ADR と文書

採択するときに、次の ADR の `Status` 行に本 ADR による変更を足す。
どれも `kind` は `supplement` で、置き換える決定は無い。

| ADR | `part` | 足す内容 |
| --- | --- | --- |
| [root ADR 0226](0226-gui-always-attaches-to-daemon.md) | 実装すること / 3. 起動に失敗したときに GUI が見せるもの | 失敗の後も自動の接続を試し、応答があればつなぐ |
| [root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md) | 実装すること / 1. 非同期ブリッジ再初期化ヘルパ `start_bridge_reinit` の共通化と全入口ガード | 手動の再接続は自動の接続を止めて始まり、つながると取り消しの履歴を消す |
| [root ADR 0185](0185-keep-tray-visible-on-gui-close-while-daemon-running.md) | 実装すること / 3. 非表示（トレイ常駐）中の CPU 使用率最小化 | 未接続のときは 2 秒おきに接続を試す |
| [root ADR 0240](0240-split-voxid-app-state-by-responsibility.md) | 実装すること / 2. 境界 | `BridgeLink` が `GuiEngineBridge` を呼ぶ例外に、自動の接続の関数を足す |

[docs/specifications.md](../specifications.md) の、起動時の接続の段落と、起動の時点で接続に失敗したときの段落に、自動の接続を足す。
`.github/workflows/ci.yml` の `windows-gui-test` には、本 ADR のテストの実行を足す。

## 実装しないこと

- 起動時に UI スレッドを最長 5 秒止める待ちをやめること。自動の接続があれば、待たずに画面を出してから後でつなぐ形にもできる。ただし、普段の起動でも未接続の画面が一度出るので、別の ADR で決める。
- `DAEMON_AUTOSTART_TIMEOUT` と `CLIENT_IO_TIMEOUT` の変更。
- 自動の接続によるデーモンの起動、停止、再起動。
- つながった後にデーモンが止まったときの扱いの変更。
- 未接続の画面が既定の設定を示すことと、`STOPPED` ではなく `DEGRADED` と示すことの変更。
- トレイを含めて GUI のプロセスが終わった後の接続。

## 型とデータ構造

`app/bridge_link.rs` に、次の型を足す。

```rust
/// 未接続の間、接続を試すスレッドとのやりとり。
#[cfg(not(target_family = "wasm"))]
struct AutoAttach {
    events: Receiver<AutoAttachEvent>,
    /// 捨てると、待ちの途中のスレッドがすぐに終わる。
    stop: Option<Sender<()>>,
    /// 終わったかを見るために持つ。UI スレッドは `join` で待たない。
    thread: JoinHandle<()>,
}

#[cfg(not(target_family = "wasm"))]
enum AutoAttachEvent {
    Attached(Box<PreparedBridgeReinit>),
    /// デーモンは応答したが、つながらなかった。理由が前と違うときだけ送る。
    Refused(EngineError),
}
```

`BridgeLink` には、`auto_attach: Option<AutoAttach>` と、`last_error` に出した接続の失敗の文 `attach_error: Option<String>` を足す。
スレッドは、2 秒の待ちに `stop` の受け口の `recv_timeout` を使う。
間隔は引数で受け取り、テストでは短くする。

`AttachedDaemonInfo` には、`status`、`io_diagnostics`、`catalog` を `Option` で足す。
`try_attach_daemon` は、`Hello` を送る部分と、`GetConfig` から先の部分に分ける。
起動時、手動の再接続、自動の接続は、この二つを共に使う。

[root ADR 0240](0240-split-voxid-app-state-by-responsibility.md) の境界のとおり、`BridgeLink` は `VoxidApp` を参照せず、`last_error` と `bridge` を変えるのは `app/bridge_link_adapter.rs` である。

テスト用の `detach_bridge_for_test` は、自動の接続も無効にする。
無効にしないと、`bridge` を外したテストが、動いているテスト用のデーモンに次のティックでつながるためである。

## 不変条件

- `I1`: 未接続で、手動の再接続も終了の処理も進んでいないとき、デーモンが `Hello` と `GetConfig` に応答できるようになれば、操作なしで `AttachedClient` としてつながる。
- `I2`: 自動の接続は、デーモンを起動する関数を呼ばず、`Hello`、`GetConfig`、`Status`、`IoDiagnostics`、`CatalogList` のほかの要求を送らない。
- `I3`: 自動の接続の試みは同時に一つまでで、前の試みの終わりから次の始まりまでは、決めた間隔より短くならない。
- `I4`: 自動の接続の間も、結果を受け取って仕上げるときも、UI スレッドはデーモンの応答を待たない。
- `I5`: 自動の接続の間、`is_bridge_reinit_in_progress()` は偽で、`Restart Daemon` は押せる。
- `I6`: 手動の再接続が始まった後と、終了が決まった後は、それより前の自動の接続の結果を使わない。
- `I7`: 応答が無かった試みは、`disconnected_daemon_lifecycle` と `last_error` を変えない。
- `I8`: 自動の接続が成功したとき、`last_error` のうち消すのは、接続の失敗の文と `NotRunning` の文だけである。
- `I9`: つながった直後の `desired_config` はデーモンの設定と等しく、`undo_stack` と `redo_stack` は空である。未接続の間に設定が変わっていたときに限り、残らなかったことを知らせる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 起動の失敗の後に、デーモンが初めて端点を開く | 次の試みでつながる | `I1`, `I2` |
| 端点は開いているが応答が無く、後で応答する | 時間切れの後の試みでつながる | `I1`, `I3`, `I4` |
| デーモンがいつまでも無い | 間隔をあけて試し続け、起動はせず、表示も変わらない | `I2`, `I3`, `I7` |
| `Hello` には応答し、`GetConfig` には応答しない | つながらず、表示は変わらない | `I1`, `I7` |
| 仕上げに要る応答を返した直後に、デーモンが応答しなくなる | ティックは待たずに戻る | `I4` |
| 版の違うデーモンが、版の合うデーモンに替わる | 版の不一致を示した後、つながって消える | `I1`, `I8` |
| 版の違うデーモンが止まり、応答が無くなる | 版の不一致の表示のまま | `I7` |
| `config.toml` が誤っていて、後で直る | 直した後の試みでつながる | `I1`, `I8` |
| 自動の接続の結果が届いた後、受け取る前に `Restart Daemon` を押す | 自動の結果を捨て、手動の再接続だけがつなぐ | `I5`, `I6` |
| 手動の再接続が失敗し、その後にデーモンが応答する | 自動でつながる | `I1`, `I3`, `I6` |
| トレイに隠れている間に、デーモンが応答する | つながり、トレイが `Running` になる | `I1` |
| 録音中のデーモンにつながる | 録音は続き、録音中と示す | `I2` |
| 未接続の間に編集が 0 回 | 知らせは出ない | `I9` |
| 未接続の間に編集が 1 回あり、つながった後に `Undo` を押す | 残らなかったことを知らせ、デーモンの設定は変わらない | `I9` |
| 接続と関係の無い `last_error` がある | つながっても残る | `I8` |

## 受けいれ条件

- `A1`: `cargo test --workspace` と `cargo clippy --workspace --all-targets -- -D warnings` が通る。今ある 0174、0220、0226、0243 のテストは、期待する値を変えずに通る。
- `A2`: Windows の CI（`windows-gui-test`）で、本 ADR のテストのうち、模擬デーモンを使う `I1` から `I3` のものが通る。
- `A3`: macOS の実機で、「テスト設計」の手順 1 から 4 が期待どおりになる。
- `A4`: macOS の実機で、デーモンが無いまま未接続でトレイに隠した GUI の CPU 時間を 60 秒測り、変更の前と後の値を PR に書く。
- `A5`: [docs/specifications.md](../specifications.md) が、自動の接続の振る舞いと一致する。

## テスト設計

次のテストを `crates/voxid-gui/tests/adr0253_auto_attach.rs` に置く。
一時ディレクトリの端点と模擬デーモンを使い、本物のデーモンは起動しない。
デーモンを起動する関数には、呼ばれた回数を数えるものを渡す。

- `adr0253_i1_i2_late_daemon_is_attached_without_an_operation`: 失敗の後に模擬デーモンを開き、ティックだけでつながることと、起動の回数が増えないこと、届いた要求の種類を確かめる。録音中と答える模擬デーモンでも行う。
- `adr0253_i1_i3_silent_endpoint_is_retried_one_at_a_time`: 最初の `Hello` に答えない模擬デーモンで、試みの間隔と、重ならないことを確かめる。
- `adr0253_i1_hidden_window_attaches`: ウィンドウを隠し、`poll_tray_backend` だけでつながることと、トレイの表示を確かめる。
- `adr0253_i4_attaching_does_not_block_the_tick`: 仕上げに要る応答を返した後に黙る模擬デーモンで、受け取るティックが 100 ms 以内に戻ることを確かめる。診断を開いた場合も確かめる。
- `adr0253_i5_i6_manual_reconnect_replaces_auto_attach`: 自動の接続の間に `Restart Daemon` を押せること、押した後に古い結果を使わないこと、手動の失敗の後に自動の接続が続くことを確かめる。
- `adr0253_i6_exit_drops_a_finished_attach`: 結果が届いた後に終了を決め、つながらないことを確かめる。
- `adr0253_i7_unanswered_attempts_keep_the_reason`: 版の不一致の後に端点を閉じ、表示が変わらないことを確かめる。
- `adr0253_i1_i8_refused_daemon_is_attached_after_a_fix`: 版の不一致と `config.toml` の誤りのそれぞれで、直した後につながり、失敗の文だけが消えることを確かめる。関係の無い `last_error` が残ることも確かめる。
- `adr0253_i9_edits_before_attaching_are_reported_and_not_undone`: 編集が 0 回と 1 回の場合に、設定、知らせ、つながった後の `Undo` を確かめる。

`A3` は、開発ビルドの GUI と CLI を、試験用の実行時ディレクトリ、共有メモリ、`config.toml` で動かして確かめる。
普段使うデーモンと設定には触らない。

1. デーモンを起動して `SIGSTOP` で止め、GUI を起動する。未接続の表示になる。10 秒以上たってから `SIGCONT` を送ると、操作なしでつながり、波形とメーターが動く。
2. 手順 1 の `SIGCONT` の前に、ウィンドウをトレイに隠す。つながると、トレイが `Daemon: Running` になる。
3. 手順 1 の `SIGCONT` の前に、`Restart Daemon` を押す。つながった後、デーモンのプロセスは一つで、PID は変わっていない。
4. デーモンを終わらせ、GUI の実行ファイルの隣に、すぐに失敗して終わる `voxid` を置いて、GUI を起動する。60 秒待ってもデーモンのプロセスは現れない。別の場所の `voxid` でデーモンを手で起動すると、操作なしでつながる。

## トレードオフ

つながると、画面が操作なしで利用者の設定に切り替わる。
未接続の間に開いていた設定パネルの入力中の文字も、読み直した値に替わりうる。
未接続の画面は既定の設定を示すだけなので、そのまま使い続けるより早く切り替えるほうがよい。

未接続の間の編集は失われる。
知らせるだけでは防げないが、断る案（判断項目 2 の案 B）は変更の範囲が広く、つながらない問題の解消を遅らせる。

`last_error` に文があると、状態は `DEGRADED` と示される。
そのため、残らなかった編集の知らせが出ると、つながった後も、次の操作で文が消えるまで `DEGRADED` のままになる。

接続を試すスレッドは、接続済みの問い合わせのスレッドとは別に作る。
問い合わせのスレッドは `GuiEngineBridge` の一部で、デーモンの設定が無いと作れないためである。
空の設定で `GuiEngineBridge` を先に作る案もあるが、既定の設定を `config.toml` に保存する経路ができるので採らない。

## 参考文献

なし
