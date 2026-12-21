# ADR 0230: Assets の試聴を常駐デーモンに IPC で頼む

Status: accepted-pending {"depends":["docs/adr/0063-foley-waveform-editor-trim-and-eq.md","docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0166-binary-ipc-and-live-diff-commit.md","docs/adr/0205-waveform-excludes-removed-graph-nodes-and-nonpersistent-preview.md","docs/adr/0226-gui-always-attaches-to-daemon.md"]}

## 文脈

`voxid-gui` の `Assets` タブの試聴は、ネイティブの GUI ではまったく使えない。
[root ADR 0205](0205-waveform-excludes-removed-graph-nodes-and-nonpersistent-preview.md) は、試聴を設定に残らない専用のスロット（以下「試聴スロット」）で鳴らすと決めたが、GUI がデーモンに接続しているとき（`RuntimeMode::AttachedClient`）は拒否すると決め、IPC の対応を別の ADR に回した。
その後、[root ADR 0226](0226-gui-always-attaches-to-daemon.md) で GUI は常にデーモンへ接続するようになり、拒否の分岐だけが残った。

そこで、指示者は、試聴を常駐デーモン経由で使えるようにすると決めた。
本 ADR は、IPC の要求、音声データの渡し方、デーモンの中の処理、GUI が落ちたときの止め方、終わりの知り方を決める。
試聴スロットを共有するフォーリー波形エディタの試聴も、同じ理由で音が出ないため、あわせて直す。

## 調査した事項

コミット `163f5ed`（[root ADR 0226](0226-gui-always-attaches-to-daemon.md) の実装）の作業ツリーを `rg`、`sed`、`git show` で読み、次のことを確かめた。
コードを読んで確かめたものであり、アプリを動かした結果ではない。

### 1. 試聴スロット

試聴スロットは、録音にも出力バスにも混ざらず、モニターだけに足される。

- `crates/voxid/src/engine/graph.rs:329-331` の `AudioGraph` は、`preview_slot`、`preview_cursor_frames`、`preview_playing` を持つ。`EngineCommand::LoadPreviewClip` と `StopPreview`（`crates/voxid/src/engine/mod.rs:406-411`）が、これを操作する。
- `graph.rs:1026-1027` と `1240-1241` は、録音へ送った後に `mix_preview_to_monitor` を呼ぶ。`mix_preview_to_monitor`（1792〜1807 行目）は `monitor` だけに加算する。
- 再生は `FilePlaybackMode::OneShot` で、末尾に達すると `playing` が偽になり、カーソルは 0 に戻る（`crates/voxid/src/file_source.rs:710-725`）。
- `StopPreview` は再生を止めるだけで、クリップをスロットに残す（`graph.rs:1783-1787`、`file_source.rs:669-672`）。
- 差し替えた古いクリップは返却のキューへ送られ、`AudioEngineRuntime::send_command` と `reload_config` が制御スレッドで解放する（`crates/voxid/src/engine/runtime.rs:943-947`、`1056-1058`）。
- 設定の変更でグラフを組み直しても、試聴スロットは引き継がれる（`graph.rs:641-646`）。

### 2. GUI の呼び出し元

GUI で試聴スロットを使うのは、`Assets` タブの `Play` とフォーリー波形エディタの試聴の二つである。

- `Assets` タブの `Play`（`crates/voxid-gui/src/app/views/assets_sidebar.rs:559`）は `toggle_asset_preview`（`app/driver_assets.rs:2386-2424`）を呼ぶ。2396〜2403 行目が、`AttachedClient` のときに「デーモン接続モード（AttachedClient）では Assets 試聴は未対応です」と出して終わる。その後ろのデコードは、GUI のスレッドで行う作りである。
- フォーリー波形エディタの試聴（`app/views/foley_editor.rs:104-132`）は、編集中のサンプルから `build_preview_clip`（`features/foley_editor.rs:512-533`）で一時のクリップを作る。選んだ範囲の切り出しと EQ を反映した音であり、ファイルにはなっていない。
- フォーリー波形エディタの側には拒否の分岐が無い。`load_foley_preview_clip` と `stop_foley_preview`（`bridge/assets.rs:1061-1078`）は、`self.runtime` が無いと何もせずに `Ok(())` を返す。[root ADR 0226](0226-gui-always-attaches-to-daemon.md) の後のネイティブの GUI には `runtime` が無いので、エラーを出さずに無音になる。
- 終わりの検知は、エディタの `sync_foley_preview_state`（`app/views/foley_editor.rs:193-208`）だけが行い、GUI のプロセスの中の `preview_playing` を読む。`Assets` タブの側は、[root ADR 0205](0205-waveform-excludes-removed-graph-nodes-and-nonpersistent-preview.md) の決定のとおり、自然に終わっても `Stop` の表示を戻さない。

### 3. IPC

試聴のクリップを送る要求は、今の IPC には無い。

- `LoadPreviewClip` には `#[serde(skip)]` が付いていて（`engine/mod.rs:406`）、`IpcRequest::SendCommand` では送れない。`StopPreview` は送れる。
- 一つのフレームの中身の上限は 16 MiB である（`crates/voxid/src/engine/ipc_wire.rs:29`）。48 kHz ステレオの `f32` は 1 秒で 384,000 バイトなので、生のサンプルでも約 43.7 秒で上限に達する（計算による）。
- 専用のフレームを持たない要求は、`LegacyJsonReq` の JSON で送られる（`engine/ipc/mod.rs:494-498`）。デーモンは、読めない要求に `invalid_request` のエラーを返し、接続を保つ（同 392〜395、413 行目）。
- `IPC_PROTOCOL_VERSION` は `1` である（`engine/mod.rs:47`）。版が違うと `Hello` が `protocol_mismatch` になり（同 74〜81 行目）、GUI は接続できない。
- 前例として、[root ADR 0192](0192-degraded-status-diagnosis-and-recovery-ui.md) は、版を上げずに `IpcRequest::IoDiagnostics` を JSON の要求として足した（同 ADR の 143 行目）。
- GUI は要求を同期で送り、応答を待つ（`crates/voxid-gui/src/bridge/ipc.rs:520-534`）。待ちの上限は 5 秒である（`engine/ipc/mod.rs:39`）。
- クライアントは、切れた接続を一度だけ自動でつなぎ直し、同じ要求を送り直す（`engine/ipc/mod.rs:860-888`）。要求の処理（`crates/voxid/src/host/dispatch.rs:27`）は、どの接続から来た要求かを知らない。
- `poll_ipc` を呼ぶのは `tick_waveform` だけで（`app/lifecycle.rs:64-67`、`app/driver_assets.rs:1036`）、`tick_ui` はウィンドウが見えないときに `tick_waveform` を呼ばない（`app/mod.rs:2207-2213`）。この周期に試聴の問い合わせを載せるだけでは、ウィンドウを隠すと問い合わせが止まる。
- ローカルの HTTP と WebSocket の口も、認証を通った JSON を同じ処理へ渡す（`engine/local_bridge.rs:507-522`、`589`、`host/mod.rs:514-526`）。

### 4. デーモンの主ループ

デーモンの主ループは、IPC、テレメトリ、設定の読み直しを一つのスレッドで順に行う（`host/mod.rs:384-583`）。
要求の処理の中でファイルをデコードすると、その間はほかの要求とメーターも止まる。
音声のコールバックは別のスレッドで動き、主ループとはキューでつながっている。
主ループの待ちは最長 10 ms である（`engine/ipc/mod.rs:43`、`host/mod.rs:624-631`）。

`SymphoniaAudioDecoder` は、ファイルをすべてメモリに読み、すべてのサンプルを展開する（`file_source.rs:443-452`）。
長さの上限は無い。
対応する拡張子は `wav`、`flac`、`mp3`、`ogg`、`m4a`、`aac` である（同 28 行目）。

### 5. モニターが聞こえる条件

モニターの音が機器に出るのは、macOS で `monitor_device` を設定しているときだけである。

- `monitor_device` が無く、物理の出力があるときは、その出力のバスが機器に送られ、モニターは送られない（`crates/voxid/src/io.rs:281-297`、`1253-1256`）。
- どちらも無いときと機器を開けないときは、タイマーで駆動する `IoClockMode::TimerFallback` になる。このときモニターのバッファはどこにも送られない（同 2286〜2325 行目）。グラフの処理は進むので、試聴のカーソルも進む。
- 機器のコールバックで駆動するバックエンドは macOS のものだけである（同 1500〜1520 行目）。Windows と Linux は `TimerThread` だけなので、試聴は聞こえない。これは [root ADR 0226](0226-gui-always-attaches-to-daemon.md) の前からの制約である。

### 6. テスト

[root ADR 0226](0226-gui-always-attaches-to-daemon.md) の実装（コミット `1fa98c6`）は、二つのテストから試聴の成功を確かめる部分を外した。

- `crates/voxid-gui/tests/adr0205_waveform_and_preview.rs:376-382` は、拒否を確かめる形になった。`49ce28c` では、再生、切り替え、停止と、エディタとの排他を確かめていた。
- `crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs:146-148` は、試聴の確かめを外した。`49ce28c` では、録音した直後のアセットの `toggle_asset_preview` が成功することを確かめていた。

テストのためのデーモン `TestDaemon` は `crates/voxid-gui/src/bridge/startup.rs:49` にあり、本物の `run_headless_daemon_with` をテストのプロセスのスレッドで動かす。

### 7. root [ADR 0223](0223-bgm-and-se-assets-play-through-deck-inputs.md) との関係

root [ADR 0223](0223-bgm-and-se-assets-play-through-deck-inputs.md)（ブランチ `docs/adr-0223-bgm-se-deck-inputs`、`proposed`）は、BGM と SE のアセットを入力にせずにデッキから流す提案である。
同 ADR は「実装しないこと」で、試聴スロットとフォーリー波形エディタを変えないと書いている（262 行目）。
本 ADR も入力とデッキを変えないので、二つはどちらを先に採択してもよい。

## 実装すること

### 1. IPC の要求と応答

`IpcRequest` に `PreviewPlay`、`PreviewStop`、`PreviewStatus` を、`IpcResponse` に `Preview(PreviewSnapshot)` を足す。
三つの要求への成功の応答は、どれも `Preview` とする。

- `PreviewPlay { path }`: 今の試聴を止め、`path` のファイルの試聴を始める。デコードを待たず、`phase` が `Loading` の応答をすぐに返す。
- `PreviewStop { preview_id }`: `preview_id` が今の試聴のときだけ止める。違うときは何も変えない。
- `PreviewStatus { preview_id }`: 試聴の状態を返す。今の試聴であれば、期限（3 節）を延ばす。

`preview_id` は、デーモンが試聴ごとに付ける番号である。
最初の番号はデーモンの起動の時点の Unix 時刻（ミリ秒）とし、試聴ごとに 1 を足す。
こうすると、デーモンが再起動した後に、古い番号が別の試聴を指すことを避けられる。

三つの要求と応答は、既存の `LegacyJsonReq` と `LegacyJsonResp` のフレームで送る。
[root ADR 0166](0166-binary-ipc-and-live-diff-commit.md) のバイナリの形式は変えない。

`IPC_PROTOCOL_VERSION` は `1` のままとする。
要求を足すだけなので、今ある要求の意味は変わらない。
更新の直後に古いデーモンが残っていると、試聴の要求だけが `invalid_request` になり、ほかの操作は使える。
GUI はこのとき、`last_error` に「デーモンが古いため試聴できません。トレイの Restart Daemon でデーモンを再起動してください」と出す。

### 2. 音声データはファイルのパスで渡す

GUI は、サンプルではなくファイルの絶対パスを送り、デーモンがファイルを読む。
アセットの試聴では、GUI はデコードをせず、`entry.path` を絶対パスにして送る。

フォーリー波形エディタの試聴では、GUI が一時のクリップを 32 ビット浮動小数点の WAV に書き、そのパスを送る。
書き出しには既存の `encode_wav_f32_stereo` を使う。
一時のファイルは次のように扱う。

- 置き場所は、GUI が使う実行時ディレクトリの下の `preview/` とする。Unix では、ディレクトリを `0o700`、ファイルを `0o600` で作る。
- 名前は `<GUI のプロセス ID>-<連番>.wav` とし、既存のファイルを上書きしない。
- エンコードと書き込みは GUI のスレッドで行わず、別のスレッドで行う。書き終わる前に停止や別の試聴が指示されたら、書いたファイルを送らずに消す。
- GUI は、`phase` が `Loading` でなくなったとき、停止か切り替えをしたとき、`PreviewPlay` か `PreviewStatus` が失敗したときに消す。`Loading` の後のデーモンは読み終えた音をメモリに持つので、消しても再生は続く。
- GUI が落ちて残ったファイルは、次に `preview/` を使う GUI が、更新から 1 時間を過ぎたものだけを消す。消せなくても試聴は続ける。

デーモンは、パスを二段で確かめる。
要求の処理では、ファイルに触れずに、絶対パスであることと対応する拡張子であることを確かめる。
違反には `preview_invalid_path` か `preview_unsupported_format` のエラーを返し、今の試聴を変えない。
ファイルがあることと通常のファイルであることは、次の節のデコードのスレッドで確かめ、違えば `Failed` とする。
パイプや機器のファイルを開いて待ち続けることを避けるためである。

読めるファイルの範囲は、アセットのディレクトリに限らない。
IPC で頼めるのは、デーモンと同じユーザーだけである。
デーモンは、接続元の UID（Windows では SID）が自分と違う接続を、要求を読む前に切る（[root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) の 3 節、`engine/ipc/mod.rs:225-243`）。
ローカルの HTTP と WebSocket の口は UID を確かめないが、`127.0.0.1` だけで待ち、Bearer トークンを求める（`engine/local_bridge.rs:392-429`）。
どちらの口からも、今の `CommitConfig`（`host/dispatch.rs:361`）で任意のパスの音声ファイルを読ませられるので、読める範囲は広がらない。
試聴の応答は、状態、長さ、エラーの文だけを返し、ファイルの中身を返さない。

### 3. デーモンの中の処理

`crates/voxid/src/host/preview.rs` に、試聴を受け持つ `PreviewHost` を作る。
デーモンの主ループが一つ持ち、`handle_ipc_request` に渡す。
`tick` は、ループごとに、IPC とローカルの口の要求を処理した後に呼ぶ。
主ループが長く止まった後でも、待っていた `PreviewStatus` が期限を延ばしてから、期限を確かめるためである。
同時に鳴る試聴は、デーモン全体で一つだけとする。

**デコード。**
デコードは、専用のスレッドで `SymphoniaAudioDecoder` を使って行う。
同時に動かすデコードは一つとし、その間に来た要求は最新の一つだけを残す。
デコードが終わった時点で、その試聴が止められているか別の試聴に替わっていたら、結果を捨てる。
対応する形式は `SUPPORTED_AUDIO_EXTENSIONS` のままとし、長さの上限は設けない。

**再生の始まりと終わり。**
デコードが終わったら、`tick` が `LoadPreviewClip` を送り、`phase` を `Playing` にする。
音声のスレッドがこのコマンドを受け取るまでは `preview_playing` が偽なので、偽であるだけでは終わりと判断できない。
そこで、`AudioGraph` に `preview_load_seq: Arc<AtomicU64>` を足す。
音声のスレッドは、`LoadPreviewClip` を処理して `preview_playing` を書いた後に、この値へ 1 を足す（`Release`）。
`PreviewHost` は、自分が送った回数までこの値が進み（`Acquire`）、かつ `preview_playing` が偽のときに `Ended` とする。
`rebuild_from_config` は、ほかの試聴の状態と同じく、この値も引き継ぐ。

**解放。**
試聴が終わるか止まったら、`PreviewHost` は、空のクリップを `auto_play: false` の `LoadPreviewClip` で送る。
これで音が止まり、長いクリップが常駐するデーモンのメモリに残らない。
`tick` は `drain_returned_clips` を呼び、返された古いクリップを解放する。
コマンドのキューが一杯で送れなければ、次の `tick` で送り直す。

**期限。**
今の試聴に `PreviewPlay` か `PreviewStatus` が最後に来てから 5 秒（`PREVIEW_LEASE`）を過ぎたら、デーモンは試聴を止める。
`Loading` の間も同じとする。
GUI が落ちたときも、固まったときも、接続が切れたときも、この一つの決まりで音が止まる。

**二つ以上のクライアント。**
後から来た `PreviewPlay` が、前の試聴に替わる。
前のクライアントの `PreviewStatus` には `Stopped` を返す。
前のクライアントの `PreviewStop` は、後の試聴を止めない。

### 4. 出力先

試聴は、今と同じくモニターだけに流す。
仮想出力、物理の出力バス、録音には混ぜず、`mix_preview_to_monitor` の位置を変えない。

デーモンは、モニターの音が機器に出る状態かを `monitor_audible` で返す。
値は、ドライバーが動いていて、`clock_mode` が `TimerFallback` でなく、`monitor_device` が空でないときに真とする。
偽のとき、デーモンは再生を拒まず、GUI が `last_error` に「モニターの出力先が使えないため、試聴の音は聞こえません。モニターのデバイスを確かめてください」と出す。
この案内は、一つの試聴につき一度だけ出す。

### 5. GUI

`GuiEngineBridge` の試聴の関数を、ネイティブでは IPC を使う形に替える。
`wasm32` はデーモンを持たないので、今のとおり `self.runtime` に `LoadPreviewClip` と `StopPreview` を送る。

- `toggle_asset_preview` から、`AttachedClient` の分岐と GUI の中のデコードを消す。`PreviewPlay` が受け付けられたら `previewing_asset_input = Some(entry.id)` とする。同じアセットをもう一度押したら止め、別のアセットなら切り替える。
- `load_foley_preview_clip` は、2 節の一時のファイルの書き込みを別のスレッドで始める。`poll_ipc` が、書き終わったことを見て `PreviewPlay` を送る。書き込みに失敗したら、試聴の状態を消し、`last_error` に出す。
- 書き込みの間と `Loading` の間も、エディタは試聴中として扱う。`sync_foley_preview_state` は、この間に `preview_playing` を戻さない。
- `stop_foley_preview` は、`preview_id` を持たないときは要求を送らない。書き込みの途中なら、それを取り消す。
- `Assets` タブとエディタの排他は、[root ADR 0205](0205-waveform-excludes-removed-graph-nodes-and-nonpersistent-preview.md) の 3 節の手順 4 のまま保つ。
- 試聴の間だけ、`poll_ipc` から 100 ms（`PREVIEW_POLL_INTERVAL`）以上の間隔で `PreviewStatus` を送る。試聴していないときは送らない。
- 試聴の間は、ウィンドウが見えないときも `poll_ipc` を呼ぶ。隠しただけで期限が切れ、試聴が止まることを避けるためである。[root ADR 0228](0228-engine-io-pump-on-its-own-timer.md) の独自のタイマーが `poll_ipc` を呼ぶので、何も足さない。
- `Ended` か `Stopped` を受けたら、`previewing_asset_input` と `preview_playing` を戻し、`Play` の表示に戻す。`Failed` なら、あわせて `error` を `last_error` に出す。
- `PreviewStatus` を送れなかったときは、試聴の状態を消し、`last_error` にエラーを出す。
- エディタの再生位置は、最後に受けた `cursor_frames` に、受けてからの経過時間のぶんを足し、`total_frames` を超えない値とする。`Playing` でないときは足さない。
- `shutdown` では、試聴中なら `PreviewStop` を送り、一時のファイルを消す。

`IpcRequest` の値は、行頭に置かない形で組み立てる。
[root ADR 0226](0226-gui-always-attaches-to-daemon.md) の `I1` の検索が、行頭の `IpcRequest::` を 0 件と決めているためである。

UI の要素は増やさない。

### 6. 文書

`docs/specifications.md` の次の箇所を直す。

- 69 行目の IPC の段落に、三つの要求と `Preview` の応答を足す。
- 307 行目の、`AttachedClient` では試聴に対応しないという記述を、デーモンでの試聴の記述に直す。
- 324 行目のフォーリー波形エディタの試聴の記述に、一時の WAV とデーモンでの再生を足す。

README には試聴の記述が無い（`rg -i 'preview|試聴|Assets' README.md` は 0 件）ので、変えない。

## 置き換える既存の ADR

本 ADR を採択するコミットで、次の二つのステータスの行を変える。
置き換える先は、どちらも本 ADR である。

| ADR | 今の値 | 変えた後の値 | 置き換える部分 |
| --- | --- | --- | --- |
| [root ADR 0205](0205-waveform-excludes-removed-graph-nodes-and-nonpersistent-preview.md) | `accepted-pending` | `superseded-pending [...]` | 「実装すること」の 3 の手順 3、「実装しないこと」の IPC と自然終了の 2 項目、不変条件 `I4` の再生の開始の部分と、境界の表の `AttachedClient` の行、`A2` の `AttachedClient` の部分、「トレードオフ」の第二の自動クリアと第三 |
| [root ADR 0063](0063-foley-waveform-editor-trim-and-eq.md) | `accepted` | `superseded [...]` | 「実装すること」の 3 の、GUI が `LoadPreviewClip` を送り、カーソルを直接読む部分と、4 の 3 番の、再生位置を `preview_cursor_frames` から求める部分 |

[root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)、[root ADR 0166](0166-binary-ipc-and-live-diff-commit.md)、[root ADR 0226](0226-gui-always-attaches-to-daemon.md) の決定は変えない。

## 実装しないこと

- Windows と Linux で、モニターの音を機器に出すこと。
- 試聴を、モニターのほかの出力先へ流すこと。
- 試聴の一時停止、途中からの再生、音量の調整、二つ以上の同時の試聴。
- 展開しながら再生すること（ストリーミング）。
- CLI からの試聴。
- BGM、SE、フォーリーループの再生の経路の変更。

## 型とデータ構造

```rust
// crates/voxid/src/engine/mod.rs
pub enum IpcRequest {
    // ...
    PreviewPlay { path: String },
    PreviewStop { preview_id: u64 },
    PreviewStatus { preview_id: u64 },
}

pub enum IpcResponse {
    // ...
    Preview(PreviewSnapshot),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewPhase {
    /// デコードの待ちか、デコードの途中。
    Loading,
    /// クリップを音声のスレッドへ送った。
    Playing,
    /// 末尾まで鳴り終えた。ほかのクライアントが `SendCommand(StopPreview)` で止めたときも含む。
    Ended,
    /// 停止の要求、期限切れ、別の試聴への交代で止まった。知らない番号も含む。
    Stopped,
    /// ファイルを読めないか、デコードできない。
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewSnapshot {
    pub preview_id: u64,
    pub phase: PreviewPhase,
    /// `Playing` のほかと、音声のスレッドがクリップを受け取る前は 0。
    pub cursor_frames: u64,
    /// デコードが終わるまでは 0。
    pub total_frames: u64,
    pub monitor_audible: bool,
    /// `Failed` のときだけ `Some`。
    #[serde(default)]
    pub error: Option<String>,
}

// crates/voxid/src/host/preview.rs
pub(super) const PREVIEW_LEASE: Duration = Duration::from_secs(5);

// crates/voxid-gui/src/bridge/assets.rs
pub const PREVIEW_POLL_INTERVAL: Duration = Duration::from_millis(100);
```

`PreviewHost` は、最後の試聴の終わりの状態（`Ended`、`Stopped`、`Failed`）を、次の `PreviewPlay` まで覚えておく。
GUI が問い合わせる前に終わっても、結果を知れるようにするためである。

## 不変条件

- `I1`: 試聴の開始、切り替え、停止、終了、失敗のどれでも、デーモンと GUI の `config`、`config_revision`、`config.toml` は変わらない。
- `I2`: 試聴の音は `monitor` だけに足され、出力バスと録音のサンプルは、試聴の有無で変わらない。
- `I3`: 今の試聴は多くても一つで、最後に受け付けた `PreviewPlay` のものである。前の試聴のデコードが後から終わっても、鳴らない。
- `I4`: 今の試聴のものでない `preview_id` の `PreviewStop` と `PreviewStatus` は、今の試聴の状態も期限も変えない。応答の `phase` は、最後の試聴の番号ならその終わりの状態、ほかの番号なら `Stopped` である。
- `I5`: 今の試聴に `PreviewPlay` も `PreviewStatus` も来ないまま `PREVIEW_LEASE` を過ぎた後の `tick` で、試聴は止まる。
- `I6`: `PreviewPlay` の処理は、ファイルを開かず、デコードを待たずに返る。
- `I7`: `Ended` になるのは、音声のスレッドがクリップを受け取り、その再生が止まった後だけである。
- `I8`: 試聴が終わるか止まり、音声のスレッドが解放のコマンドを処理した後の `tick` の後では、デーモンはそのクリップへの参照を持たない。
- `I9`: 絶対パスでないか、対応しない拡張子の `PreviewPlay` は、エラーを返し、今の試聴を変えない。
- `I10`: GUI は、試聴していないとき、`PreviewStatus` と `PreviewStop` を送らない。試聴中の `PreviewStatus` の間隔は `PREVIEW_POLL_INTERVAL` 以上である。
- `I11`: GUI が書いた一時のファイルは、その試聴の `phase` が `Loading` でなくなった後、停止か切り替えの後、要求の失敗の後に残らない。GUI が落ちたときと、削除に失敗したときを除く。
- `I12`: GUI の再生位置は、0 以上 `total_frames` 以下である。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 0 フレームの WAV | `Failed`。`error` がある | `I1`, `I3` |
| 1 フレームの WAV | `Playing` の後に `Ended`。受け取る前に `Ended` にならない | `I7` |
| 1 ブロックとちょうど同じ長さと、1 フレーム長い WAV | それぞれ 1 ブロックと 2 ブロックの処理の後に `Ended` | `I7` |
| 無いファイル、ディレクトリ、名前付きパイプ | `Failed`。デコードのスレッドは待ち続けない | `I6` |
| 相対パス、拡張子の無いパス、`.txt` | エラー。鳴っている試聴は続く | `I9` |
| A のデコードの途中で B、続けて C を再生 | A と B は鳴らず、C だけが鳴る | `I3` |
| 期限のちょうど前と、過ぎた後の `tick` | 前では続き、後では止まる | `I5` |
| クライアント 1 の試聴中に、クライアント 2 が再生し、1 が停止を送る | 2 の試聴が続き、1 には `Stopped` が返る | `I3`, `I4` |
| 主ループが 5 秒を超えて止まり、その間に `PreviewStatus` が届いていた | 要求を先に処理するので、試聴は続く | `I5` |
| 試聴中にウィンドウを隠す | 問い合わせが続き、試聴は止まらない | `I5`, `I10` |
| フォーリーの書き込みの途中か `Loading` の間に停止する | 鳴らず、一時のファイルが残らない | `I3`, `I11` |
| 試聴中の設定の変更によるグラフの組み直し | 続きから鳴り、最後に `Ended` になる | `I7` |
| 古いデーモンが `invalid_request` を返す | 試聴は始まらず、再起動の案内が出る。設定は変わらない | `I1` |
| モニターの出力先が無い | 再生は進み、`monitor_audible` は偽で、案内が一度出る | `I2` |

## 受けいれ条件

自動で確かめるもの:

- `A1`: `cargo test -p voxid` と `cargo test -p voxid-gui -- --test-threads=1` が通り、その中で `I1`〜`I12` のテストが動く。
- `A2`: `rg -n 'Assets 試聴は未対応' crates` が 0 件である。
- `A3`: [root ADR 0226](0226-gui-always-attaches-to-daemon.md) の `I1` の `rg` が 0 件のままである。
- `A4`: `rg -c 'PreviewPlay' docs/specifications.md` が 1 以上で、`rg -n 'AttachedClient.*IPC 拡張対象外' docs/specifications.md` が 0 件である。

macOS の実機で手で確かめるもの:

- `A5`: モニターのデバイスを設定し、`Assets` タブの `Play` で音が聞こえ、もう一度押すと止まり、別のアセットへ切り替わり、鳴り終えると `Play` の表示に戻る。
- `A6`: フォーリー波形エディタで、選んだ範囲と EQ を反映した音が保存せずに聞こえ、再生位置の線が動く。
- `A7`: 長いファイルの試聴中に GUI のプロセスを強制終了すると、5 秒ほどで音が止まり、デーモンのほかの音は続く。
- `A8`: 通話や BGM を流しながら 10 分以上のファイルを試聴しても、流れている音が途切れない。録音と仮想出力に試聴の音が入らない。
- `A9`: サービスとして動くデーモンで、「ミュージック」や「書類」などの、macOS がアクセスの許可を求めるフォルダーのアセットを試聴する。鳴るか、`last_error` に読めない理由が出る。

## テスト設計

### デーモンの単体テスト（`crates/voxid/src/host/preview.rs`）

`PreviewHost` に、時刻とデコーダーを渡せるようにする。
テストは、待たせられる偽のデコーダーを使い、`AudioEngineRuntime::process_block` を自分で進めるので、音声の機器も実時間の待ちも要らない。

- `adr0230_i3_latest_play_wins_over_slow_decode`
- `adr0230_i4_stale_id_does_not_touch_current_preview`
- `adr0230_i5_lease_expiry_stops_preview`: 期限の前後と、期限を過ぎてから `tick` の前に `PreviewStatus` を処理した場合を確かめる。
- `adr0230_i6_play_returns_before_decode`
- `adr0230_i6_unreadable_files_fail_without_blocking`: 本物のデコーダーで、0 フレームの WAV、無いファイル、ディレクトリ、名前付きパイプ（Unix）を確かめる。
- `adr0230_i7_ended_only_after_audio_thread_consumed_clip`: 1 フレーム、1 ブロックちょうど、1 ブロックと 1 フレームの長さで確かめる。
- `adr0230_i8_clip_released_after_end_and_stop`（`Arc::strong_count` で確かめる）
- `adr0230_i9_rejects_relative_and_unsupported_paths`

### エンジンの結合テスト（`crates/voxid/tests/adr0230_preview.rs`）

- `adr0230_i2_preview_reaches_monitor_only`: 出力バスと録音のサンプルを、試聴の有無で比べる。
- `adr0230_i7_load_seq_survives_graph_rebuild`
- `adr0230_a1_preview_frames_roundtrip`: 三つの要求と応答が、`LegacyJsonReq` と `LegacyJsonResp` で元の値に戻る。

### GUI の結合テスト（`crates/voxid-gui/tests/adr0230_daemon_preview.rs`）

`TestDaemon` を使い、モニターのデバイスを設定せずに動かす。
この構成では音は機器に出ないが、`TimerFallback` でグラフが進むので、終わりまで確かめられる。
待ちは固定の時間にせず、条件が満たされるまで期限つきで `poll_ipc` を繰り返す。

- `adr0230_i1_asset_preview_play_switch_stop_keeps_config`
- `adr0230_i3_i4_two_bridges_share_one_preview`: 二つ目の接続には `PersistentIpcClient` を使う。
- `adr0230_i7_asset_preview_returns_to_play_after_end`
- `adr0230_i10_no_preview_requests_while_idle`: 要求を数える偽のサーバーを使う。試聴の間は、ウィンドウを隠しても `PreviewStatus` が続くことも確かめる。
- `adr0230_i2_monitor_unavailable_hint_shown_once`: `monitor_audible` が偽で、再生が進み、案内が一度だけ出る。
- `adr0230_i11_foley_preview_plays_unsaved_edit_and_removes_temp_file`: 自然な終わり、書き込みの途中の停止、`Loading` の間の停止、`PreviewPlay` の失敗で確かめる。
- `adr0230_i12_playhead_is_clamped_to_total_frames`
- `adr0230_a1_old_daemon_shows_restart_hint`: `invalid_request` を返す偽のサーバーを使う。

### 既存のテスト

- `adr0205_i3_i4_a2_asset_preview_uses_nonpersistent_slot_without_adding_input` は、`49ce28c` にあった再生、切り替え、停止、エディタとの排他の確かめを `TestDaemon` の上で戻す。`last_error` は、モニターの案内が出るので、`None` ではなく失敗の文が無いことを確かめる。末尾の `AttachedClient` で拒否する確かめは消す。`I4` の再生の開始の部分は本 ADR が置き換えるので、名前を `adr0205_i3_adr0230_i1_i3_asset_preview_uses_nonpersistent_slot_without_adding_input` に変える。
- `adr0070_gui_recorded_asset_sync.rs` は、録音した直後のアセットの `toggle_asset_preview` が受け付けられ、`previewing_asset_input` が `Some` になる確かめを戻す。

### 手の確かめ

`A5`〜`A9` は、macOS の実機で上から順に行う。
画面の表示の変化は、GUI の自動操作で確かめてもよい。
音が聞こえること、止まること、途切れないことは、人が聞いて確かめる。

## 指示者が決めた点

指示者は 2026-12-22 に、次の点を本文の案のとおりに決めた。
使い勝手は、実装したものを指示者が動かして確かめる。

1. フォーリー波形エディタの試聴を範囲に含める。同じ原因で無音になっていて、エラーも出ないためである。`Assets` タブだけを直す案は採らない。
2. モニターの出力先が使えないときは、再生を進めて案内を出す。再生を拒む案は採らない。
3. 長いファイルに上限を設けず、終わったらすぐに解放する。1 時間の音は約 1.4 GB（計算による）になる。先頭の 10 分だけを試聴する案は採らない。
4. ウィンドウを隠している間も、試聴を続ける。隠したら止める案は採らない。

## トレードオフ

パスで渡す形では、デーモンがファイルを読む権限を持つ必要がある。
macOS では、GUI が読めるフォルダーをサービスのデーモンが読めないことがあり得る（推測であり、未確認。`A9` で確かめる）。
しかし、BGM と SE もデーモンが同じファイルを読むので、試聴だけが鳴って本番で鳴らないことが無い。

デコードを一つずつ行う形では、長いファイルのデコードの途中で別のアセットを押すと、前のデコードが終わるまで待つ。
その代わり、続けて押しても、長いファイルの展開がいくつも並んでメモリを使うことが無い。

期限で止める形では、GUI が 5 秒以上固まると、GUI が生きていても試聴が止まる。
試聴は押し直せばよいので、GUI が落ちた後に鳴り続けることを避けるほうを選んだ。

採らなかった案は次のとおりである。

| 案 | 採らなかった理由 |
| --- | --- |
| サンプルを IPC で送る | 一つのフレームに約 43.7 秒しか入らず、分割の手順が要る。送る間は、デーモンの主ループと GUI のスレッドを使う |
| 共有メモリでサンプルを渡す | OS ごとの確保と片付けが要る。試聴の一時のファイルで足りる |
| GUI のプロセスが直接機器へ鳴らす | GUI に音声の出力の経路をもう一つ作ることになる。[root ADR 0226](0226-gui-always-attaches-to-daemon.md) が GUI からエンジンを除いた決定に反し、モニターのデバイスの設定とも揃わない |
| 一時の入力を足して鳴らす | 設定と一覧に試聴の入力が混ざる。[root ADR 0205](0205-waveform-excludes-removed-graph-nodes-and-nonpersistent-preview.md) がやめた形である |
| 接続が切れたことで止める | 要求の処理は接続を区別せず、クライアントは自動でつなぎ直す。GUI が固まったときと、HTTP の口からの試聴も止められない |
| `IPC_PROTOCOL_VERSION` を上げる | 更新の直後に古いデーモンが残ると、試聴だけでなく GUI の全体が接続できなくなる |
| 状態を `StatusResp` に足す | 70 バイトの固定の形を変えることになり、版を上げる必要がある |

## 参考文献

なし
