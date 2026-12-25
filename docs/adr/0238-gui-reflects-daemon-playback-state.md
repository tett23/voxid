# ADR 0238: BGM デッキとフォーリーループの再生状態をデーモンから読み、GUI に映す

Status: superseded-pending {"changes":[{"part":"実装すること / 6. GUI が状態を読む手順","by":["docs/adr/0243-poll-daemon-off-ui-thread.md"],"kind":"supplement","note":"接続したデーモンには、ティックの中ではなく問い合わせのスレッドから尋ね、届いた応答を同じ規則で表示に入れる。"},{"part":"実装すること / 7. 操作の直後の表示","by":["docs/adr/0243-poll-daemon-off-ui-thread.md"],"kind":"replace","note":"同じスレッドから順に送るという前提を、操作の番号で置き換える。操作より前の番号を持つ応答は捨てる。"},{"part":"実装すること / 3. 音声スレッドからの読み出し","by":["docs/adr/0252-swap-track-lists-without-reopening-audio-devices.md"],"kind":"supplement","note":"曲の一覧だけが変わるときは、開き直さずに差し替え、再生の状態を新しい一覧へ引き継ぐ。"},{"part":"デーモンが再生状態を答えること","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 でプレーヤーへ移す。"}],"depends":["docs/adr/0166-binary-ipc-and-live-diff-commit.md","docs/adr/0181-gui-view-switch-cpu-optimization.md","docs/adr/0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md","docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md","docs/adr/0226-gui-always-attaches-to-daemon.md"]}

## 文脈

GUI の下のパネルは、BGM Deck（BGM を一曲ずつ流すデッキ）、Foley Loops（フォーリーループを同時に流すデッキ）、SE のパッドを並べる。
このパネルが、鳴っている BGM を `STOPPED` と表示することがある。
隔離した環境で BGM を再生したまま GUI だけを起動し直すと、常駐デーモンは鳴らし続け、`BGM Deck` のメーターも約 -14.7 dBTP で振れる。
しかし、下のパネルの BGM Deck は `STOPPED`、ボタンは `Play` になる。
反対に、アセットのファイルを読めないトラックを再生すると、音が出ないのに `PLAYING` と出る。

原因は、GUI が再生状態を自分の操作の記録として持ち、デーモンに尋ねていないことである。
デーモンは再生状態を答える手段を持たない。
そのため、CLI（`voxid bgm play` など）やローカルの HTTP の口から再生したときも、GUI の表示は変わらないはずである（コードからの推測で、画面では確かめていない）。

そこで本 ADR は、デーモンの音声グラフの再生状態を正とし、GUI はそれを映すだけにする。
決めるのは、状態の運び方、運ぶ中身、音声スレッドからの読み出し、操作の直後の表示、描き直しの条件である。

## 調査した事項

`origin/main`（`a9b4784`）のコードを読んで、次の事実を確かめた。

### 1. GUI の再生状態

GUI の再生状態は、`VoxidApp` の `bgm_playing`、`bgm_playing_track_id`、`foley_playing` の 3 つである（`crates/voxid-gui/src/app/mod.rs:411`、`496`、`498`）。

- 起動時の値は `false`、`None`、空である（同 1573、1652〜1653 行目）。
- 値を変えるのは、GUI の再生、停止、切り替えの要求が成功したとき（`app/views/bgm_se.rs:297-366`、`app/driver_assets.rs:1797-1813`）と、トラックか入力が無くなったとき（`app/channels.rs:1068-1082`）だけである。
- BGM のトラックを押すと、選択と切り替えが同時に起きる（`app/views/bgm_se.rs:346-361`）。下の行の `Active: … (Loop)` は、再生中のトラックではなく、選択中の `bgm_selected_track_id` の名前である（同 695〜699 行目）。

### 2. 状態の応答の形式

`Status` の応答は JSON ではなく、固定の配置のバイナリで送られる。
[root ADR 0166](0166-binary-ipc-and-live-diff-commit.md) の 4 節がこの配置を決めている。

- `encode_status_resp` は項目を一つずつ書き、`decode_status_resp` は最後に `expect_eof()` で余りのバイトを拒む（`crates/voxid/src/engine/ipc_wire.rs:369-406`、`409-437`）。
- `AudioEngineStatus` の `#[serde(default)]`（`crates/voxid/src/telemetry/mod.rs:70-96`）は、この経路では使われない。項目を足して `serde` の既定値を付けても、IPC では運ばれない。
- バイナリの末尾に項目を足すと、古い GUI は新しいデーモンの `Status` をすべて読めなくなる。
- 専用のフレームを持たない要求と応答は、JSON（`LegacyJsonReq`、`LegacyJsonResp`）で送られる（`engine/ipc/mod.rs:494-498`、`589-593`）。デーモンは、知らない要求に `invalid_request` を返す（同 392〜395 行目）。
- `IPC_PROTOCOL_VERSION` は `1` で（`engine/mod.rs:47`）、版が違うと GUI は接続しない（`crates/voxid-gui/src/bridge/startup.rs:162-171`）。[root ADR 0230](0230-daemon-asset-preview-over-ipc.md) は、版を上げずに JSON の要求を足した。

### 3. 音声グラフの再生状態

再生状態の実体は、音声スレッドが動かす `AudioGraph` の中にある。

- BGM は `BgmDeckProcessor`、フォーリーループはトラックごとの `FilePlaybackSlot` が持つ（`engine/graph.rs:330`、`340`）。
- デーモンの主ループのスレッドは、再生の要求を `EngineCommand` としてキューに積むと、すぐに `Ok` を返す（`engine/runtime.rs:931-935`、`1581-1656`）。音声スレッドは、次のブロックの頭でキューを空にする（`engine/graph.rs:914-929`）。そのため、`Ok` の直後の状態は、まだ操作の前のものでありうる。
- `BgmDeckProcessor::is_playing` は、フェードアウトの間も真である（`crates/voxid/src/file_source.rs:987-989`）。フェードの切り替えの間、`active_track_idx` は元のトラックを指し、終わったときに次のトラックになる（同 1079〜1090、1145〜1155 行目）。
- 音のデータを読めなかったトラックの再生は、何も起きずに終わる（BGM は同 1063〜1065 行目、フォーリーループは同 676 行目）。要求は成功するので、GUI は `PLAYING` と表示する。
- 読めなかったトラックは、`IoDiagnostics` の `faulted_devices` に `BgmTrack` か `FoleyTrack` として入る（`engine/runtime.rs:804-812`）。
- トラックの一覧が変わるときは、ストリームを止めて `rebuild_from_config` でグラフを作り直し、鳴っているトラックの状態を引き継ぐ（`engine/reconciler.rs:293-303`、`engine/graph.rs:641-692`）。

### 4. SE の状態と、音声スレッドから読む前例

SE のキューの状態は、すでにデーモンのものを GUI に映している。
音声スレッドが `Arc<SeQueueTelemetry>` のアトミックな値に書き（`engine/graph.rs:314-320`、`954-957`）、主ループが `SeQueueStatus` の要求に答える。
GUI は 250 ms ごとに尋ね、変わったときだけ描き直す（`app/views/bgm_se.rs:546-559`、[root ADR 0181](0181-gui-view-switch-cpu-optimization.md) `I2`）。

### 5. エンジンを GUI の中で動かす構成

ネイティブの GUI がエンジンを自分の中で動かす構成は、残っていない。
[root ADR 0226](0226-gui-always-attaches-to-daemon.md) の実装で `RuntimeMode::EmbeddedInGui` は消え、残るのは `HeadlessDaemon`、`AttachedClient`、ブラウザの試用版の `WasmInProcess` である（`engine/mod.rs:753-765`）。
`WasmInProcess` では、GUI の `bridge.runtime` が `AudioEngineRuntime` を直接持つ（`bridge/startup.rs` の `new_wasm`）。

### 6. 描き直しの範囲

[root ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md) の `tick_ui_outcome` は、ルートを描き直す `app_dirty` と、波形だけを描き直す `waveform_dirty` を分けて返す（`app/mod.rs:2245-2318`）。
再生状態を読むたびに `app_dirty` を真にすると、この分離の効果が無くなる。
描画の中で同期の IPC を送ることは、[root ADR 0181](0181-gui-view-switch-cpu-optimization.md) の `I1` が禁じている。

## 実装すること

### 1. 要求 `PlaybackStatus` を足す

`IpcRequest::PlaybackStatus` と `IpcResponse::Playback(PlaybackSnapshot)` を足し、既存の JSON のフレームで送る。
`AudioEngineStatus`、`StatusResp` の配置、テレメトリの共有メモリの配置、`IPC_PROTOCOL_VERSION` は変えない。

版の違う組み合わせでは、次のようになる。

| デーモン | GUI | 結果 |
| --- | --- | --- |
| 新 | 新 | デーモンの再生状態を映す |
| 古 | 新 | 要求が `invalid_request` になる。GUI は接続したまま、再生状態を「不明」と表示する（5 節） |
| 新 | 古 | GUI は新しい要求を送らない。今と同じ振る舞いになる |

### 2. 運ぶ中身

`PlaybackSnapshot` は、BGM の段階、BGM のトラックの id、再生中のフォーリーループの id、操作の反映が済んだかどうか（`settled`、4 節）を運ぶ。

「再生中」は、音のデータを持つトラックを音声グラフが読み進めていることをいう。
入力のミュートや音量は含めない。それらはミキサーの表示とメーターが示す。

BGM の段階とトラックは、次の表で決める。上の行から順に当てはめる。

| `BgmDeckProcessor` の状態 | `bgm_phase` | `bgm_track_id` |
| --- | --- | --- |
| フェードアウトの途中（`fading_out_only`） | `FadingOut` | 消えていくトラック |
| 切り替えのフェードの途中で、切り替え先の音のデータが空でない | `Playing` | 切り替え先のトラック |
| 今のスロットが再生中で、音のデータが空でない | `Playing` | 今のトラック |
| そのほか（音のデータが無いときを含む） | `Stopped` | `None` |

切り替えの間に切り替え先を返すのは、指示された結果を示すためである。
音のデータを読めないトラックへの切り替えでは、エンジンは前の状態を続けるので、前のトラックか `Stopped` を返す。

フォーリーループは、`playing` が真で、音のデータが空でないスロットの id を、設定の順に返す。
フォーリーループにはフェードが無いので、段階は持たない。

SE パッドは対象に入れない。
SE のキューは、すでにデーモンの状態を `SeQueueStatus` で映しており、GUI を起動し直しても次の問い合わせで正しくなるからである。

### 3. 音声スレッドからの読み出し

正の状態は音声スレッドの `AudioGraph` が持ち、主ループのスレッドはその写しをアトミックな値で読む。
`SeQueueTelemetry` と同じ作りで、`Arc<DeckPlaybackTelemetry>` を `AudioGraph` と `AudioEngineRuntime` が共有する。

- **トラックの id**: グラフを作るときに、トラックの id の一覧を `DeckPlaybackTelemetry` に入れ、その後は変えない。音声スレッドは番号だけを書き、主ループが番号を id に直す。id の一覧と番号が同じ `Arc` にあるので、一覧の変更と食い違わない。
- **BGM**: 段階とトラックの番号を一つの `AtomicU64` に詰める。二つの値が別の時点のものになることを防ぐ。
- **フォーリーループ**: トラックごとに一つの `AtomicBool` を持つ。
- **書く時点**: `process_block` で、デッキの音を作った直後に毎ブロック書く。フェードが終わるブロックで `Stopped` になる。
- **作り直し**: `rebuild_from_config` は、再生状態を引き継いだ後に新しい `DeckPlaybackTelemetry` へ一度書く。`reload_config` は、`se_queue_telemetry` と同じ所で `Arc` を取り替える。最初のブロックを待つ間に `Stopped` と答えることを防ぐ。

音声スレッドは、ヒープの確保も、ロックも、文字列の操作もしない。
id の `String` を作るのは、要求に答える主ループのスレッドだけである。

### 4. 操作の反映を数える

デーモンは、再生の指令を積んだ数と、音声スレッドが処理した数を比べ、等しいときに `settled` を真にする。
数えるのは、`BgmPlay`、`BgmStop`、`BgmSwitch`、`FoleyLoopPlay` の 4 つである。
対象かどうかは `EngineCommand::is_deck_playback()` の一か所で決め、積む側と処理する側の両方が使う。

- 積む側は、`AudioEngineRuntime::send_command` がキューに積めたときに 1 を足す。
- 処理する側は、`drain_commands` で 1 を足し、3 節の状態を書いた後に、その数を `Release` で書く。
- 読む側は、処理した数を `Acquire` で先に読み、その後に状態を読む。数が等しければ、読んだ状態は積んだ指令をすべて反映している。
- `rebuild_from_config` は、処理した数を引き継ぐ。キューも引き継がれるので、数はずれない。

### 5. GUI の表示の状態

GUI は、`bgm_playing`、`bgm_playing_track_id`、`foley_playing` の 3 つをやめ、`DeckPlaybackView` に置き換える。
`DeckPlaybackView` は「不明」を「停止」と別の値で表す。

表示は次のとおりとする。

| 状態 | 見出しの右 | ボタン |
| --- | --- | --- |
| BGM が `Playing` | `PLAYING` | `Stop` |
| BGM が `FadingOut` | `FADING OUT` | `Play` |
| BGM が `Stopped` | `STOPPED` | `Play` |
| BGM が不明 | `UNKNOWN` | `Play` |
| フォーリーループが n 件（1 件以上）再生中 | `n PLAYING` | 行ごとに、再生中なら `Stop`、違えば `Play` |
| フォーリーループが 0 件で、不明の行が無い | `STOPPED` | `Play` |
| フォーリーループが 0 件で、不明の行がある | `UNKNOWN` | `Play` |

フォーリーループの行の状態の文字も、再生中は `PLAYING LOOP`、不明は `UNKNOWN` とし、停止は今の文字のままにする。
有効な入力が無いデッキは、今と同じく、操作できない `Play` と理由を出し、見出しは `STOPPED` とする。

デーモンの状態を取り入れて BGM が別のトラックの `Playing` に変わったとき、GUI は `bgm_selected_track_id` をそのトラックに合わせる。
CLI が別のトラックを再生したときに、`PLAYING` の下に違う曲名が出ることを防ぐためである。
この変更は表示だけのもので、設定には書かない。

### 6. GUI が状態を読む手順

GUI は、33 ms ごとの定期処理（以下「ティック」）の中で、デーモンに再生状態を尋ねる。
`VoxidApp::poll_playback_state(now_ms) -> bool` を足し、ティックの本体である `tick_ui_outcome` の `poll_se_queue_statuses` の隣で呼ぶ。
戻り値は `app_dirty` に加える。
間隔は `PLAYBACK_POLL_INTERVAL_MS = 250` とする。

応答は、次の規則で `DeckPlaybackView` に入れる。

1. `Playback` の応答で、GUI の操作の反映を待っていないか、`settled` が真なら、応答の中身に置き換え、待ちを終える。
2. `Playback` の応答で、GUI の操作の反映を待っていて、`settled` が偽なら、何も変えない。
3. `Playback` ではない応答（古いデーモンの `invalid_request` など）なら、待ちを終える。直前までデーモンの状態を映していたときは、すべてを不明に戻す。違うときは、GUI の操作の結果だけを残す。
4. 送受信に失敗したら、待ちを終え、すべてを不明に戻す。

`poll_playback_state` は、置き換えの前と後で表示の中身が違うときだけ `true` を返す。
`settled` や待ちの有無だけの変化では `true` を返さない。

GUI は、次の時点では間隔を待たずに読む。

- 起動して接続したとき。最初の描画の前に読む。
- デーモンとの接続を持つ `GuiEngineBridge` を作り直したときと、`Restart Daemon` でつなぎ直したとき。表示をいったん不明に戻してから読む。
- GUI の操作が成功した後の、次のティック。

ウィンドウが見えない間は読まない（`tick_ui_outcome` の今の早い戻りのとおり）。
デーモンの再起動の途中（`DaemonLifecycleState::Restarting`）も読まない。

### 7. 操作の直後の表示

GUI は、再生の操作が成功したら、求めた結果をすぐに表示し、反映待ちにする。
求めた結果は、再生と切り替えなら `Playing`、停止なら、`Fade` のとき `FadingOut`、`Instant` のとき `Stopped` である。

反映待ちの間は、6 節の規則 2 が古い状態を退ける。
GUI の要求とその後の `PlaybackStatus` は同じスレッドから順に送られるので、`settled` が真の応答は、その操作の結果を必ず含む。
時間を決めて応答を無視する方法は使わない。

トラックの削除や入力の無効化で GUI が再生中の表示を消すとき（`app/channels.rs:1068-1082`）も、反映待ちにする。

反映が済んだ状態が、求めた再生と違うことがある。
求めたトラックが再生中でなければ、`last_error` に ``Could not start `<トラック名>`. Its audio file may be missing or unreadable.`` を出し、表示はデーモンの状態に合わせる。

### 8. 古いデーモンにつないだとき

デーモンが `PlaybackStatus` を知らないとき、GUI は再生状態を不明と表示し、停止中とは表示しない。
デッキの説明の行には、`Playback state is unavailable. Restart the daemon from the tray menu.` を出す。

GUI からの操作は、今と同じくできる。
成功した操作の結果は、BGM と、操作したフォーリーループの行だけに表示し、ほかの行は不明のままにする。
GUI は問い合わせを続けるので、デーモンが新しいものに替わると、次の応答から正しい状態になる。

### 9. ブラウザの試用版

`WasmInProcess` では、`GuiEngineBridge` が `AudioEngineRuntime::playback_snapshot()` を直接呼ぶ。
デーモンの `PlaybackStatus` も同じ関数で答えるので、二つの構成は 6 節と 7 節の同じ規則で表示する。

### 10. 文書と関係する ADR

`docs/specifications.md` に、`PlaybackStatus` の要求と応答、再生中の定義、デッキの表示の表、不明の扱いを書く。

採択のときに、[root ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) の `changes` へ、4 節の `foley-loops-header` の文字（0 件なら `"STOPPED"`）を本 ADR が置き換えたことを足す。
ほかの ADR との関係は次のとおりである。

| ADR | 関係 |
| --- | --- |
| [root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) | 変えない。版の折衝をそのまま使う |
| [root ADR 0166](0166-binary-ipc-and-live-diff-commit.md) | 変えない。`StatusResp` の配置を保つ |
| [root ADR 0181](0181-gui-view-switch-cpu-optimization.md) | 変えない。描画の中で IPC を送らない決まりと、250 ms の間隔に合わせる |
| [root ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md) | 変えない。`app_dirty` に入る判定を一つ足す |
| [root ADR 0223](0223-bgm-and-se-assets-play-through-deck-inputs.md) | 補う。デッキの再生の仕組みに、状態を読む手段を足す |
| [root ADR 0226](0226-gui-always-attaches-to-daemon.md) | 補う。接続した GUI が映すデーモンの状態を増やす |
| [root ADR 0230](0230-daemon-asset-preview-over-ipc.md) | 変えない。試聴の状態は `PreviewStatus` のままとする |
| root [ADR 0237](0237-live-recording-waveform-row.md)（ブランチ `feat/adr-0237-live-recording-waveform`、`origin/main` には未統合） | 変えない。同 ADR は録音中の波形の表示を決めるもので、IPC と共有メモリの版を変えない点も本 ADR と同じである |

## 実装しないこと

- SE パッドの表示と `SeQueueStatus` の変更。
- 再生位置と残り時間の表示。
- 再生状態の保存と、デーモンを起動し直した後の再生の再開。
- 再生状態を表示する CLI のサブコマンドと、HTTP の専用のパス。
- 音のデータを読めないトラックの再生の要求を、デーモンがエラーで断ること。
- 状態の変化をデーモンから GUI へ押し出す通知。

## 型とデータ構造

IPC の型は次のとおりである。

```rust
// crates/voxid/src/engine/mod.rs
pub enum IpcRequest {
    // ...
    /// Reads what the BGM deck and the foley loops are playing (root ADR 0238).
    PlaybackStatus,
}

pub enum IpcResponse {
    // ...
    Playback(PlaybackSnapshot),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BgmPlaybackPhase {
    Stopped,
    Playing,
    FadingOut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackSnapshot {
    /// Every deck command accepted so far has reached the audio thread.
    pub settled: bool,
    pub bgm_phase: BgmPlaybackPhase,
    /// `None` exactly when `bgm_phase` is `Stopped`.
    pub bgm_track_id: Option<String>,
    /// Ids of the playing foley loops, in config order.
    pub foley_playing: Vec<String>,
}
```

音声スレッドと主ループが共有する型は次のとおりである。

```rust
// crates/voxid/src/engine/graph.rs
pub struct DeckPlaybackTelemetry {
    bgm_track_ids: Box<[String]>,
    foley_track_ids: Box<[String]>,
    /// Phase in the high 32 bits, track index in the low 32 bits.
    bgm: AtomicU64,
    /// One flag per entry of `foley_track_ids`.
    foley: Box<[AtomicBool]>,
    /// Deck commands processed by the audio thread. Written last, read first.
    applied_commands: AtomicU64,
}
```

GUI の表示の状態は次のとおりである。

```rust
// crates/voxid-gui/src/features/deck_playback.rs
pub struct BgmPlayback {
    pub phase: BgmPlaybackPhase,
    /// `None` also when the GUI started playback without choosing a track.
    pub track_id: Option<String>,
}

pub struct DeckPlaybackView {
    /// `None` while unknown.
    bgm: Option<BgmPlayback>,
    /// Known loops. A loop without an entry is stopped if `from_daemon`, unknown otherwise.
    foley: BTreeMap<String, bool>,
    /// The contents come from a `PlaybackSnapshot`.
    from_daemon: bool,
    /// Results the GUI asked for and has not seen confirmed. `None` when not waiting.
    pending: Option<PendingPlayback>,
}

/// The latest request per deck; used to tell that a track did not start.
#[derive(Default)]
struct PendingPlayback {
    bgm_track_id: Option<String>,
    foley_started: BTreeSet<String>,
}
```

GUI の操作は、`from_daemon` を変えずに `bgm` か `foley` の項目を書き、`pending` を `Some` にする。
同じトラックを止める操作は、`pending` からそのトラックを外す。

## 不変条件

- `I1`: `process_block` の後の `playback_snapshot()` の `bgm_phase` と `bgm_track_id` は、`BgmDeckProcessor` の状態を 2 節の表に当てはめた結果と等しく、`bgm_track_id` が `None` なのは `bgm_phase` が `Stopped` のときに限る。
- `I2`: `process_block` の後の `foley_playing` は、`playing` が真で音のデータが空でないスロットの id を設定の順に並べたものと等しい。
- `I3`: 再生状態を書く `process_block` は、ヒープの確保を 0 回行い、ロックを取らない。
- `I4`: `settled` が真の `PlaybackSnapshot` は、それまでに `send_command` が受け付けたすべてのデッキの再生の指令を反映している。
- `I5`: `rebuild_from_config` の直後、`process_block` を呼ぶ前の `playback_snapshot()` は、引き継いだ再生状態と等しく、引き継がれなかったトラックの id を含まない。
- `I6`: `Playback` ではない応答と送受信の失敗は、不明だったデッキと行の表示を停止に変えない。
- `I7`: GUI の操作が成功してから、`settled` が真の応答か、`Playback` ではない応答か、送受信の失敗が来るまで、`settled` が偽の応答は表示を変えない。
- `I8`: `poll_playback_state` は、`DeckPlaybackView` の表示の中身が変わったときに限り `true` を返す。
- `I9`: 描画の関数は `PlaybackStatus` を送らず、`poll_playback_state` は、読み直しの指定が無ければ 250 ms 未満の間隔で送らない。
- `I10`: `StatusResp` のバイト列と `IPC_PROTOCOL_VERSION` は、本 ADR の前と等しい。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| トラックが 0 件のデッキ | `Stopped`、`None`、空 | `I1`, `I2` |
| 1 曲を `Instant` で再生して 1 ブロック | `Playing` と、その id | `I1` |
| フェードアウトの最後の 1 サンプルが残るブロックと、ちょうど終わるブロック | 前者は `FadingOut`、後者は `Stopped` | `I1` |
| A の再生中に B へフェードで切り替え、途中と終わりの後に読む | どちらも `Playing` と B | `I1` |
| 停止中と A の再生中に、音のデータが無い B を再生 | 停止中は `Stopped`、A の再生中は `Playing` と A | `I1` |
| フォーリーループを 0 件、1 件、全件再生 | 0 件、1 件、全件の id | `I2`, `I3` |
| 再生を積み、`process_block` の前と後に読む | 前は `settled` が偽、後は真で `Playing` | `I4` |
| 指令が 1 件残ったままグラフを作り直す | 次の `process_block` まで `settled` が偽、その後は真 | `I4`, `I5` |
| 再生中のトラックの前に 1 曲足す、再生中のトラックを消す | 前者は同じ id で `Playing`、後者は `Stopped` | `I5` |
| 接続の直後に `invalid_request`、`Ok`、送受信の失敗が返る | 表示は `UNKNOWN` | `I6` |
| 再生の操作の後に、`settled` が偽の `Stopped`、続けて真の `Playing` が返る | 表示は `PLAYING` のまま変わらない | `I7`, `I8` |
| 同じ応答が続けて 2 回返る | 2 回目は `false` | `I8` |
| 前の問い合わせから 0 ms、249 ms、250 ms | 250 ms のときだけ送る | `I9` |

## 受けいれ条件

自動で確かめるものは次のとおりである。

- `A1`: デーモンで BGM とフォーリーループを再生したまま新しい `VoxidApp` を接続すると、最初の描画で BGM が `PLAYING`、ボタンが `Stop`、再生中のフォーリーループの件数が `n PLAYING` になる。
- `A2`: 別の IPC クライアントが再生、切り替え、停止をすると、間隔が過ぎた後の最初のティックで GUI の表示が追従し、BGM の曲名も再生中のトラックになる。
- `A3`: 音のデータを読めないトラックを GUI で再生すると、反映が済んだ応答の後に表示が `STOPPED` になり、`last_error` にそのトラック名を含む文が出る。
- `A4`: `PlaybackStatus` に `invalid_request` を返すデーモンに接続すると、GUI は接続を保ち、`UNKNOWN` と説明を表示する。
- `A5`: 再生状態が変わらないティックでは、`tick_ui_outcome()` の `app_dirty` が、この問い合わせを理由に真にならない。
- `A6`: `cargo test --workspace` が成功する。

画面で確かめるものは次のとおりである。

- `A7`: 隔離した環境で BGM を再生したまま GUI だけを起動し直すと、音が途切れず、BGM Deck が `PLAYING`、ボタンが `Stop` と表示され、押すと音が止まる。
- `A8`: GUI を開いたまま、`voxid bgm play`、`voxid bgm stop --mode fade`、`voxid foley play <TRACK_ID> on` を実行すると、下のパネルが 1 秒以内に追従し、フェードの間は `FADING OUT` と表示される。
- `A9`: GUI で再生、停止、切り替えを続けて押したとき、表示が前の状態へ一瞬戻ることが無い。

## テスト設計

自動のテストは次のとおりである。
エンジンのテストは `crates/voxid/tests/adr0238_playback_state.rs` に、GUI のテストは `crates/voxid-gui/tests/adr0238_gui_playback_state.rs` に置く。

- `adr0238_i1_bgm_snapshot_follows_deck`: 境界の表の BGM の行を `process_block` で進め、段階と id を確かめる。
- `adr0238_i2_foley_snapshot_lists_playing_loops`: 0 件、1 件、全件の再生と、音のデータが無いスロットを確かめる。
- `adr0238_i3_publishing_does_not_allocate`: 割り当てを数えるアロケータで、再生、フェード、停止を含む `process_block` の確保が 0 回であることを確かめる。ロックを取らないことは、`DeckPlaybackTelemetry` の可変の項目がアトミックな型だけであることをレビューで確かめる。
- `adr0238_i4_settled_only_after_commands_applied`: 4 種類の指令のそれぞれで、`process_block` の前後の `settled` と状態を確かめる。
- `adr0238_i4_concurrent_reads_see_applied_state`: 別のスレッドで `process_block` を回しながら再生と停止を繰り返し、`settled` が真の応答がいつも最後の指令の結果であることを確かめる。
- `adr0238_i5_rebuild_keeps_published_state`: 曲の追加、削除、並べ替えの直後の応答と、指令が残っているときの `settled` を確かめる。
- `adr0238_i6_non_playback_answer_is_unknown`: `DeckPlaybackView` に、`Playback` ではない応答と失敗を入れ、不明のままであることを確かめる。
- `adr0238_i7_unsettled_answer_keeps_requested_state`: 再生、停止、切り替え、フォーリーループの開始と停止、トラックの削除のそれぞれで確かめる。
- `adr0238_i8_a5_poll_is_dirty_only_on_change`: 同じ応答、`settled` だけが違う応答、中身の違う応答で、戻り値と `app_dirty` を確かめる。
- `adr0238_i9_poll_interval_and_no_ipc_in_render`: 要求を数え、間隔の境界と、描画で 0 回であることを確かめる。
- `adr0238_i10_status_wire_layout_unchanged`: 既知の `AudioEngineStatus` の符号化の結果を、固定したバイト列と比べる。版が `1` であることも確かめる。
- `adr0238_a1_attach_shows_running_playback`: `TestDaemon` に IPC で再生を頼み、後から接続した `VoxidApp` の最初の表示を確かめる。
- `adr0238_a2_external_client_changes_are_shown`: 接続した GUI のほかに IPC クライアントを作り、再生、切り替え、停止を順に送る。
- `adr0238_a3_unreadable_track_is_not_playing`: 存在しないファイルのトラックで確かめる。
- `adr0238_a4_old_daemon_shows_unknown`: `adr0226_gui_always_attach.rs` の `spawn_mock_daemon` と同じ作りの模擬のデーモンが `invalid_request` を返す。

`bgm_playing` と `foley_playing` を直接読む今のテストは、`DeckPlaybackView` の読み出しの関数を使う形に直す。確かめる内容は変えない。

`WasmInProcess` の表示は、`DeckPlaybackView` の規則のテストと、`playback_snapshot()` のテストを共有する。ブラウザでの動作は、自動では確かめない。

画面での確かめ（`A7`、`A8`、`A9`）は、`VOXID_RUNTIME_DIR` と設定ファイルを分けた環境で行い、利用者の常駐デーモンには触れない。

1. BGM 2 曲とフォーリーループ 1 件の設定でデーモンと GUI を起動し、BGM を再生する。
2. GUI だけを終了して起動し直し、`A7` を確かめる。
3. 同じ環境変数を付けた CLI で `A8` の指令を順に実行し、表示を確かめる。
4. GUI で `A9` の操作を `Instant` と `Fade` のそれぞれで行い、画面を録画してコマ送りで確かめる。

## トレードオフ

### 状態の運び方

専用の JSON の要求を選ぶと、GUI のスレッドが同期の IPC を 250 ms ごとに一回増やす。
デーモンが止まると、この要求も他の要求と同じく、最長 5 秒の待ち（`engine/ipc/mod.rs:39` の `CLIENT_IO_TIMEOUT`）を受ける。
それでも選ぶのは、版を上げずに足せて、古いデーモンの「知らない」と「停止中」を応答の種類で区別できるからである。

選ばなかった案は次のとおりである。

| 案 | 選ばない理由 |
| --- | --- |
| `AudioEngineStatus` に `#[serde(default)]` の項目を足す | `Status` はバイナリで送られるので、`serde` の既定値は効かず、項目も運ばれない |
| `StatusResp` の末尾に項目を足す | 古い GUI が `Status` をすべて読めなくなる。版を上げれば読み違いは防げるが、更新の直後に古いデーモンが残ると、GUI の全体が接続できなくなる |
| テレメトリの共有メモリに載せる | IPC の往復は減る。しかし、配置の版（`TELEMETRY_SHM_VERSION`）を変え、可変長の id を固定長に収めることになる。共有メモリを開けないときの経路も別に要る |
| `IoDiagnostics` に項目を足す | 1 秒ごとの問い合わせなので表示が遅れ、デーモンの警告を取り出す処理とも結び付く |
| `SeQueueStatus` の応答を広げる | 応答が配列なので、形を変えると古い GUI が読めなくなる |

### 主ループの記録を正とする案

主ループが受け付けた操作を記録して答える案は、音声スレッドに手を加えずに済む。
しかし、フェードの終わりと、音のデータが無くて始まらなかった再生を知ることができない。
今の GUI と同じ誤りをデーモンに移すだけなので、選ばない。

### 操作の直後の表示

応答を一定の時間だけ無視する案は、作りが単純である。
しかし、音声のブロックが遅れると時間が足りず、長くすると CLI からの変更の反映が遅れる。
指令を数える方法は、音声グラフと主ループに数を一つずつ足す代わりに、時間の仮定を持たない。
音声スレッドが止まっている間は `settled` が真にならず、GUI は求めた結果を表示し続ける。エンジンが止まっていることは、トップバーの状態が示す。

操作の結果を確かめてから表示する案は、誤った `PLAYING` を一瞬も出さない。
しかし、ボタンの反応が遅れて見えるので選ばない。
その代わり、音のデータを読めないトラックでは、反映が済むまでの短い間 `PLAYING` と表示する。

### フェードアウトの表示

フェードアウトの間を `STOPPED` と表示すると、表示の種類は増えない。
しかし、音が出てメーターが振れている間に停止と表示することは、本 ADR が直す誤りと同じである。
そのため、`FADING OUT` を足す。

## 参考文献

なし
