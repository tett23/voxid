# ADR 0228: エンジンの IO のポンプを UI の tick から外し、独自のタイマーで回す

Status: accepted

## 文脈

本 ADR は、[root ADR 0225](0225-module-responsibilities-and-layering.md) の「指示者が決める点」の 2（監査 `F02` の残り）を決着させる。
`F02` は、IPC、OBS、IO の停止回復、遅延保存のポンプが波形の tick（`tick_waveform`）に載っていることを指す（モジュール責務監査、`docs/research/2026-12-21-module-responsibility-audit.md`、コミット `5b07fb0`）。
0225 は、このポンプを `app/lifecycle.rs` の `pump_engine_io` という一つの入口に切り出したが、呼ぶ周期と呼び出し元は変えなかった（0225 の 4 節）。
以下、`pump_engine_io` が行う処理のまとまりを「ポンプ」と呼ぶ。

今のポンプは、ウィンドウが見えないときに止まる。
ポンプを呼ぶのは `tick_waveform` だけで、`tick_ui` はウィンドウが見えないときに `tick_waveform` を呼ばずに戻るためである（「調査した事項」の 2）。
その間、GUI の埋め込みの IPC サーバー（`EmbeddedInGui`）は CLI の要求に応えず、OBS のイベント、モニタの切り替えの結果、IO の停止回復も処理されない。

指示者は、二つの案のうち「ポンプを `tick_ui` から外し、独自のタイマーで回す」を選んだ。
もう一つの案は、`tick_ui` のウィンドウが見えないときの分岐でも `pump_engine_io` を呼ぶものだった。
独自のタイマーを選んだので、本 ADR はタイマーの周期の値を決める。

本 ADR は、二つの関連する決定との前後を問わずに実装できるように書く。
一つは、波形の更新間隔を変える [root ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md)（ブランチ `feat/adr-0222-waveform-redraw-isolation` の `docs/adr/0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md`）である。
もう一つは、GUI が常に常駐デーモンへ接続し、`EmbeddedInGui` の IPC の処理を GUI から消す [root ADR 0226](0226-gui-always-attaches-to-daemon.md)（ブランチ `docs/adr-0226-gui-always-attach` の `docs/adr/0226-gui-always-attaches-to-daemon.md`）である。

## 調査した事項

本節のコードの行番号は、ブランチ `refactor/module-responsibilities` のコミット `8bb69a1` の作業ツリーで `rg` と `sed -n` を動かして確かめた。

1. UI の tick の周期は 33 ms である。
   定数は `crates/voxid-gui/src/app/mod.rs:299` の `pub const UI_TICK_INTERVAL_MS: u64 = 33;` である。
   タイマーは `crates/voxid-gui/src/app/mod.rs:1288-1302` にあり、`cx.spawn(async move |this, cx| { loop { cx.background_executor().timer(Duration::from_millis(UI_TICK_INTERVAL_MS)).await; let updated = this.update(cx, |app, cx| { if app.tick_ui() { cx.notify(); } }); if updated.is_err() { break; } } }).detach();` の形をとる。
   GPUI で周期の処理を回す書き方は、このほかに `crates/voxid-gui/src/main.rs:620-623` のトレイのループ（`background_executor().timer(Duration::from_millis(100))`）がある。
   `rg -n 'background_executor\(\)\.timer|\.timer\(' crates/voxid-gui/src` が返すのはこの 2 か所だけである。
2. ポンプを呼ぶのは `tick_waveform` だけで、ウィンドウが見えないときは呼ばれない。
   `rg -n 'pump_engine_io' crates/voxid-gui/src` は、定義（`app/lifecycle.rs:63`）と呼び出し（`app/driver_assets.rs:1036`、`tick_waveform` の冒頭）の 2 行を返す。
   `tick_ui`（`app/mod.rs:2280`）は、`!self.window_visible` のとき `poll_bridge_reinit`、`poll_daemon_restart`、`poll_config_watch`、`BridgeEffect::FlushDebouncedSave` だけを行って `false` を返す（`app/mod.rs:2281-2287`）。
   この分岐は [root ADR 0185](0185-keep-tray-visible-on-gui-close-while-daemon-running.md) `I4` が決めたものである。
3. ポンプの中身は次のとおりである。
   `pump_engine_io`（`app/lifecycle.rs:63-71`）は、Unix で `bridge.poll_ipc()` を呼び、続けて `bridge.flush_debounced_save()` を呼ぶ。
   `poll_ipc`（`crates/voxid-gui/src/bridge/ipc.rs:506-518`）は、`poll_monitor_device_switch`、`poll_io_stall_recovery`、埋め込みの IPC サーバーと `local_bridge` の要求の処理（`handle_embedded_ipc`）、`poll_obs_events` を順に呼ぶ。
   `flush_debounced_save`（`bridge/config_store.rs:268`）は、最後の変更から `SAVE_DEBOUNCE`（`bridge/config_store.rs:7`、5 秒）が過ぎたときだけ保存する。
   IO の停止の判定の閾値は `DEFAULT_IO_STALL_THRESHOLD`（`crates/voxid/src/io.rs:3101`、500 ms）である。
4. 常駐デーモンの同じ処理は、最大 10 ms ごとに回る。
   デーモンは IPC のサーバーの `wait_for_readiness` を `compute_daemon_wait_timeout` の時間だけ待ち（`crates/voxid/src/host/mod.rs:472`、`518-525`）、その上限は `DEFAULT_DAEMON_WAIT_TIMEOUT`（`crates/voxid/src/engine/ipc.rs:39`、10 ms）である。
   そのため、GUI の埋め込みの IPC サーバーの要求は、今は最大で UI の tick の 1 周期（33 ms）待ってから処理される（コードから導いたことで、計測はしていない）。
5. デーモンに接続したとき（`AttachedClient`）、GUI のブリッジは IO ドライバと OBS のクライアントを持たない。
   接続のときの `GuiEngineBridge` の組み立て（`crates/voxid-gui/src/bridge/startup.rs:492-530`）は、`ipc_server: None`、`local_bridge: None`、`obs_ws_client: None`、`io_driver: None`、`monitor_switch_rx: None` とする。
   [root ADR 0226](0226-gui-always-attaches-to-daemon.md) の 8 節は、`poll_ipc` から `ipc_server` と `local_bridge` を処理する部分を消し、`poll_monitor_device_switch`、`poll_io_stall_recovery`、`poll_obs_events` と、`pump_engine_io` からの呼び出しを残すと決めている（0226 の 150 行目）。
   したがって 0226 の後は、接続したときのポンプの仕事は実質的に遅延保存だけになる（上の組み立てから導いたことで、0226 の実装後のコードでは確かめていない）。
6. 33 ms ごとの tick とポンプを合わせた CPU 使用率は、0222 の計測で平均 0.6% である。
   計測の記録（ブランチ `feat/adr-0222-waveform-redraw-isolation` の `docs/benchmarks/2026-12-22-waveform-redraw-isolation-cpu.md`、0222 を実装したブランチのリリースビルド、Apple M1 Max、`AttachedClient`）は、`Waveform2D` で `Freeze` を有効にした状態の平均を `0.6%`（最小 `0.2%`、最大 `0.7%`）、`NodeEditor` の平均を `1.3%` とする。
   `Freeze` の状態では波形を描かないので、この値は 33 ms ごとのタイマーの起床、`tick_ui`、ポンプ、メインスレッドの残りの処理を合わせたものである。
   ポンプだけの CPU 使用率は計測していない。
7. 既存の決定が、ポンプを tick の中で呼ぶことを決めている。
   [root ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md) の 3 節と `I3` は、`tick_waveform()` の冒頭の `bridge.poll_ipc()` と `bridge.flush_debounced_save()` を毎ティック実行すると決める。
   [root ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md) の 3 節（同ブランチの ADR の 175 行目）は、波形の更新間隔を下げても「IPC のポーリング、デバウンス保存、波形の履歴への蓄積は毎ティック続け」ると書く。
   [root ADR 0225](0225-module-responsibilities-and-layering.md) の 4 節は、ポンプの「呼ぶ順序と周期は `main` と同じで、`tick_waveform` が波形のバケットを取り出す前に呼ぶ」と書く。
8. tick がポンプを呼ぶことに頼るテストがある。
   `crates/voxid-gui/tests/adr0033_conditional_redraw.rs:134` の `adr0033_i1_i3_a3_ipc_save_and_loading_or_recording_dirty_flag` は、`tick_waveform()` を呼んで遅延保存が書かれたことを確かめる（同 152-154 行目）。
   `crates/voxid-gui/tests/adr0072_debounced_save_and_flush.rs:514`、`524`、`529` も `tick_waveform()` を呼んだ後に保存の回数を確かめる（514 行目と 524 行目は 0 回、529 行目は 1 回）。
   `crates/voxid-gui/tests/adr0124_coreaudiod_recovery.rs` は `poll_ipc()` を直接呼ぶので、本 ADR の影響を受けない。
9. gpui 0.3.0 のテストは、仮想の時計を進められる。
   `gpui-0.3.0/src/executor.rs:215` に `pub fn advance_clock(&self, duration: Duration)` がある。

## 実装すること

### 1. ポンプのタイマー

`app/lifecycle.rs` に、ポンプの周期の定数 `ENGINE_IO_PUMP_INTERVAL_MS: u64 = 33` と、ポンプのタイマーを起こす `VoxidApp::spawn_engine_io_pump(cx: &mut Context<Self>)` を置く。
`spawn_engine_io_pump` は、UI の tick のタイマー（「調査した事項」の 1）と同じ形で `cx.spawn` のループを作り、`ENGINE_IO_PUMP_INTERVAL_MS` ごとに `this.update(cx, |app, _| app.pump_engine_io())` を呼ぶ。
`this.update` が `Err` を返したら、ループを抜ける。
UI の tick のタイマーを起こす `new_with_config_and_runtime_dir_inner`（`app/mod.rs:1245` から）は、そのタイマーと同じ箇所（`app/mod.rs:1288` の付近）で `spawn_engine_io_pump` を呼ぶ。
タイマーはすべての対象で起こす。
`poll_ipc` は `cfg(all(unix, not(target_family = "wasm")))` の対象にだけあるので、Windows のポンプは遅延保存だけを行う。
`target_family = "wasm"` では、加えて `flush_debounced_save` が何もしないので、ポンプは何もしない。

ポンプのタイマーは `window_visible` を見ない。
そのため、ウィンドウが見えないときも、ポンプは `ENGINE_IO_PUMP_INTERVAL_MS` ごとに回る。

ポンプのタイマーは `cx.notify()` を呼ばない。
ポンプが変えた状態のうち表示にかかわるもの（IPC による録音の開始と停止など）は、今と同じく次の `tick_ui` が拾う。

### 2. tick からポンプを外す

`tick_waveform`（`app/driver_assets.rs:1032`）の冒頭の `self.pump_engine_io();` を消す。
`tick_ui` のウィンドウが見えないときの分岐（[root ADR 0185](0185-keep-tray-visible-on-gui-close-while-daemon-running.md) `I4`）は変えない。
この分岐の `FlushDebouncedSave` はポンプの遅延保存と重なるが、`flush_debounced_save` は保存すべき変更が無ければ何もしないので、重なっても二度は保存しない。

### 3. 周期の値

`ENGINE_IO_PUMP_INTERVAL_MS` の既定値は 33 ms とし、`UI_TICK_INTERVAL_MS` とは別の定数にする。
値を今の UI の tick と同じにするのは、次の理由による。

- IPC の応答の遅延: [root ADR 0226](0226-gui-always-attaches-to-daemon.md) を実装するまで、ポンプは埋め込みの IPC サーバーの要求を処理する。33 ms にすれば、要求の待ち時間の上限は今と変わらない（「調査した事項」の 4）。これより長くすると、0226 の前の CLI の応答が遅くなる。
- CPU の負荷: タイマーを分けると、ウィンドウが見えるときの起床は 33 ms ごとに 2 回になる。0222 の計測では、33 ms ごとの tick とポンプを合わせた CPU 使用率が平均 `0.6%` であり（「調査した事項」の 6）、起床が 1 回増える分はこの値の範囲で収まる見込みである（推測、計測していない）。
- ほかの処理の時間: 遅延保存の 5 秒と IO の停止の閾値 500 ms は、33 ms より十分長い（「調査した事項」の 3）。

0226 の後は、ポンプの仕事は接続したときに実質的に遅延保存だけになる（「調査した事項」の 5）。
そのときに周期を延ばすか（たとえばトレイのループと同じ 100 ms）は、「指示者が決める点」に置く。

### 4. 計数とテスト用の入口

`VoxidApp` に、`pump_engine_io` を呼んだ回数を数える欄 `engine_io_pump_count: u64` と、読み出す `pub fn engine_io_pump_count(&self) -> u64` を足す。
`pump_engine_io` は、`bridge` が `None` のときも含めて、呼ばれるたびにこの欄を 1 増やす。
結合テストから呼べるように、`pump_engine_io` を `pub(crate)` から `pub` にする。

### 5. 既存のテストを直す

`tick_waveform()` がポンプを呼ぶことに頼るテスト（「調査した事項」の 8）は、遅延保存を確かめる箇所で `tick_waveform()` の代わりに `pump_engine_io()` を呼ぶ。
`adr0033_i1_i3_a3_ipc_save_and_loading_or_recording_dirty_flag` が確かめる性質のうち、`I3`（ポンプを毎ティック呼ぶ）は本 ADR が置き換えるので、テストの名前のその番号を本 ADR の番号に付け直す（「テスト設計」）。
ほかに落ちるテストがあれば、同じ方針で直す。

### 6. 仕様書

[docs/specifications.md](../specifications.md) の GUI の周期処理の記述を、ポンプが独自のタイマーで回り、ウィンドウが見えないときも止まらないことに合わせて直す。

### 7. 既存の ADR との関係

本 ADR は、ポンプを tick の中で呼ぶと決めた次の部分を置き換える（「調査した事項」の 7）。
採択するときに、各 ADR の `Status` 行に置き換えを記す。

| ADR | 置き換える部分 | `Status` 行の変更 |
| --- | --- | --- |
| [root ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md) | 3 節と `I3`（ポンプを `tick_waveform()` の中で毎ティック呼ぶ） | `accepted-pending` から `superseded-pending [...]`。変更の配列に、`part` が `実装すること / 3.` と `不変条件 / I3` の 2 つの要素を並べる |
| [root ADR 0225](0225-module-responsibilities-and-layering.md) | 4 節の「呼ぶ順序と周期」の文と、「指示者が決める点」の 2 | `accepted-pending` から `superseded-pending {"changes":[...],"depends":[...]}`。`depends` は今の値を保ち、`changes` に `part` が `実装すること / 4.` と `指示者が決める点 / 2` の 2 つの要素を並べる。[root ADR 0229](0229-allow-features-to-depend-on-bridge-facade.md) も 0225 を一部置き換えるときは、その要素も同じ配列に並べる |
| [root ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md) | 3 節の「IPC のポーリング、デバウンス保存」を毎ティック続けるという文。波形の履歴への蓄積を毎ティック続けることは置き換えない | 0222 が `main` に入った後に、そのときの状態から `superseded` か `superseded-pending`（今の `accepted-pending` なら両方を選べ、`accepted` なら `superseded` だけ）。0225 と同じく `{"changes":[...],"depends":[...]}` の形で `depends` の今の値を保ち、`part` は `実装すること / 3.` |

0033 の残りの決定（33 ms の UI の tick、条件付きの `cx.notify()`、`tick_waveform()` の戻り値）は変えない。

## 実装しないこと

- [root ADR 0226](0226-gui-always-attaches-to-daemon.md) の IPC の処理の削除。本 ADR は、0226 の前でも後でも同じ形で動く。
- ポンプの周期を設定で変えられるようにすること。
- ポンプをイベント駆動（IPC のソケットの読み取りの準備で起きる形など）にすること。
- `tick_ui` の見えないときの分岐から `FlushDebouncedSave` を消すこと。[root ADR 0185](0185-keep-tray-visible-on-gui-close-while-daemon-running.md) `I4` を変えることになるためである。
- UI の tick の周期（`UI_TICK_INTERVAL_MS`）と、0222 の波形の更新間隔の設定。
- ポンプを GUI のメインスレッドの外（バックグラウンドのスレッド）で回すこと。`pump_engine_io` は `VoxidApp` の `bridge` を変えるので、今と同じく `this.update` の中で呼ぶ。

## 指示者が決める点

1. [root ADR 0226](0226-gui-always-attaches-to-daemon.md) の後のポンプの周期。
   - 案 A: 33 ms のままにする。決める ADR が要らない。0226 の後は、ほとんど仕事の無い起床が 33 ms ごとに続く。
   - 案 B: 0226 の実装と同じ変更で 100 ms にする（トレイのループと同じ）。0226 の後は IPC の要求を処理しないので、応答の遅延は増えない。遅延保存の書き込みが最大 100 ms 遅れる。0226 の ADR に書き足すことはできないので、そのときに値を変える ADR を書く。
   - 本 ADR は案 A を既定として書いた。

## 不変条件

- `I1`: `crates/voxid-gui/src` のテストでないソースで、`pump_engine_io(` を呼ぶ箇所（定義の `fn pump_engine_io(` を除く）は `app/lifecycle.rs` の `spawn_engine_io_pump` の中の 1 か所だけである。
- `I2`: `VoxidApp` を作った後、仮想の時計を `ENGINE_IO_PUMP_INTERVAL_MS` の `n` 倍（`n >= 0`）だけ進めて走らせると、`engine_io_pump_count()` はちょうど `n` 増える。`window_visible` が `true` でも `false` でも同じである。
- `I3`: `tick_ui()` と `tick_waveform()` を何回呼んでも、`engine_io_pump_count()` は変わらない。
- `I4`: `ENGINE_IO_PUMP_INTERVAL_MS == 33` であり、ポンプのタイマーの待ち時間はこの定数から作る。

[root ADR 0225](0225-module-responsibilities-and-layering.md) `I9`（`.poll_ipc(` を呼ぶのは `pump_engine_io` だけ）は、本 ADR の後も変わらない。
本 ADR は `pump_engine_io` の中身を変えず、その呼び出し元だけを変えるためである。
0226 の後も `poll_ipc` と `pump_engine_io` からの呼び出しは残る（「調査した事項」の 5）ので、`I9` は 0226 の後も成り立つ。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 時計を進めない（`n = 0`） | `engine_io_pump_count()` は 0 のまま | `I2` |
| 時計を `ENGINE_IO_PUMP_INTERVAL_MS - 1` ms 進める | 0 のまま | `I2` |
| 時計をちょうど `ENGINE_IO_PUMP_INTERVAL_MS` ms 進める | 1 増える | `I2` |
| `window_visible = false` にして時計を `10 × ENGINE_IO_PUMP_INTERVAL_MS` ms 進める | 10 増える | `I2` |
| `bridge` が `None`（起動に失敗した状態）で時計を 1 周期進める | 1 増え、パニックしない | `I2` |
| `window_visible = true` で `tick_ui()` を 10 回呼ぶ | 変わらない | `I3` |
| `window_visible = false` で `tick_ui()` を 10 回呼ぶ | 変わらない | `I3` |
| `tick_waveform()` の冒頭に `self.pump_engine_io();` を戻す | `I1` と `I3` に違反する | `I1`, `I3` |
| `tick_ui` の見えないときの分岐から `pump_engine_io()` を呼ぶ | `I1` と `I3` に違反する | `I1`, `I3` |

## 受けいれ条件

- `A1`: `I1`〜`I4` を確かめる「テスト設計」のテストとコマンドが通る。
- `A2`: `cargo test --workspace` と、CI の既存のビルドとテストが通る。
- `A3`: macOS で、埋め込みの IPC サーバーで動く GUI（[root ADR 0226](0226-gui-always-attaches-to-daemon.md) の実装の前）か、デーモンに接続した GUI（0226 の実装の後）のウィンドウをトレイに隠した状態で、GUI の設定を変える操作（トレイからのバイパスの切り替えなど）を行い、5 秒より後に `config.toml` に書かれることを確かめる。0226 の前は、あわせて別の端末の `voxid status` が 1 秒以内に応答することを確かめる。手で確かめる。

## テスト設計

`I1` は、作業ツリーのルートで次のコマンドを動かし、`app/lifecycle.rs` の 1 行だけが返ることで確かめる。

```sh
rg -n --type rust 'pump_engine_io\(' crates/voxid-gui/src -g '!*tests*' | rg -v 'fn pump_engine_io\(' | rg -v ':\s*//'
```

`I2` と `I3` は、`crates/voxid-gui/tests/adr0228_engine_io_pump_timer.rs` に `#[gpui::test]` のテストとして書く。
テストは `VoxidApp::new_with_config_and_runtime_dir_for_test` で `VoxidApp` を作り、`cx.executor().advance_clock(..)` と `cx.run_until_parked()` で時計を進める。

- `adr0228_i2_pump_runs_every_interval_while_visible`: 境界の表の `n = 0`、`ENGINE_IO_PUMP_INTERVAL_MS - 1` ms、ちょうど 1 周期の行を確かめる。
- `adr0228_i2_pump_runs_while_window_hidden`: `window_visible = false` にして 10 周期進め、10 増えることを確かめる。`bridge` が `None` の行も同じテストで確かめる。
- `adr0228_i3_ticks_do_not_pump`: `window_visible` が `true` と `false` のそれぞれで、時計を進めずに `tick_ui()` と `tick_waveform()` を 10 回ずつ呼び、`engine_io_pump_count()` が変わらないことを確かめる。
- `adr0228_i4_pump_interval_is_33ms`: `ENGINE_IO_PUMP_INTERVAL_MS == 33` を確かめ、`app/lifecycle.rs` の `spawn_engine_io_pump` の本体が `ENGINE_IO_PUMP_INTERVAL_MS` を含み `UI_TICK_INTERVAL_MS` を含まないことをソースを読んで確かめる。

既存のテスト `adr0033_i1_i3_a3_ipc_save_and_loading_or_recording_dirty_flag` は、遅延保存を `pump_engine_io()` で確かめる形に直し、名前を `adr0033_i1_a3_adr0228_i2_ipc_save_and_loading_or_recording_dirty_flag` に付け直す。
`A3` は、上の手順で手で確かめる。

## トレードオフ

タイマーを分けたので、ウィンドウが見えるときの起床が 33 ms ごとに 1 回から 2 回に増える。
その代わり、ポンプはウィンドウの表示と波形の更新間隔にかかわらず同じ周期で回り、`F02` の停止の経路が消える。
二つのタイマーを一つのループにまとめて順に呼ぶ形にもできるが、それは UI の tick とポンプを同じ周期に結びつけたままにするので、`F02` が求める切り離しにならない。

ポンプが状態を変えてから表示に出るまでに、最大で UI の tick の 1 周期（33 ms）の遅れが加わる。
今はポンプと表示の判定が同じ tick の中で続けて走るので、この遅れは無い。
録音の開始と停止の表示は、もともと秒の単位で更新するので、この遅れは見えない見込みである（推測）。

ウィンドウが見えないときもポンプが回るので、隠したときの起床が増える。
0226 の前は、この起床が埋め込みの IPC サーバーの応答を保つ。
0226 の後は、接続したときのポンプはほとんど仕事をしないので、起床の費用だけが残る（「指示者が決める点」の 1）。

## 参考文献

- [root ADR 0225](0225-module-responsibilities-and-layering.md): 4 節、「指示者が決める点」の 2、`I9`。
- [root ADR 0226](0226-gui-always-attaches-to-daemon.md)（ブランチ `docs/adr-0226-gui-always-attach` の `docs/adr/0226-gui-always-attaches-to-daemon.md`）: 8 節。
- [root ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md)（ブランチ `feat/adr-0222-waveform-redraw-isolation` の `docs/adr/0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md`）: 3 節。
- 波形の再描画を分けた後の GUI CPU 使用率の計測記録（ブランチ `feat/adr-0222-waveform-redraw-isolation` の `docs/benchmarks/2026-12-22-waveform-redraw-isolation-cpu.md`）。
- [root ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md): GUI の条件付き再描画と 30 fps スロットリング（3 節、`I3`）。
- [root ADR 0185](0185-keep-tray-visible-on-gui-close-while-daemon-running.md): GUI を閉じたときのトレイ常駐（`I4`）。
- モジュール責務監査: `docs/research/2026-12-21-module-responsibility-audit.md`（ブランチ `docs/module-responsibility-audit`、コミット `5b07fb0`）、指摘 `F02`。
