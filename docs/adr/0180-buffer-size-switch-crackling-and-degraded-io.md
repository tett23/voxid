# ADR 0180: バッファサイズ切替時のノイズ発生、`DEGRADED` 誤表示、および遅延指標ゼロ化の修正

Status: superseded-pending {"changes":[{"part":"I6, A4, テスト設計 (adr0180_i6_a4_attached_status_formats_latency_breakdown_in_top_bar)","by":["docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md"]},{"part":"遅延の表示名と詳細表示の内訳","by":["docs/adr/0275-label-estimated-audio-latency.md"],"kind":"replace"}],"depends":["docs/adr/0022-callback-driven-low-latency-audio-io.md","docs/adr/0023-hardware-buffer-size-and-latency-metrics.md","docs/adr/0025-adaptive-asrc-for-async-inputs.md","docs/adr/0087-nonblocking-buffer-frame-switch.md","docs/adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md","docs/adr/0145-fix-bridge-shm-isolation-and-io-arena-wiring.md","docs/adr/0166-binary-ipc-and-live-diff-commit.md","docs/adr/0173-daemon-realtime-audio-io-startup.md"]}

## 文脈

指示者から、`voxid-gui` のバッファサイズ切替ボタン群（`Buf`）で値を `512` から変更すると音声がばりばりになり、トップバーが異常表示へ切り替わるとの報告があった。
報告に添付されたスクリーンショットのトップバーには、次の文面が表示されていた。

```text
DEGRADED | 48000 Hz | 256 frames | 5.3 ms (buf:256 dev:0 safe:0 graph:0 in_dev:0 asrc:0) | CPU: 1.3%
```

この表示には、二つの不自然な特徴が同時に現れている。
第一に、`buffer_frames` を `256` に変更した直後から `DEGRADED` が点灯している。
第二に、`buf:256` と `5.3 ms`（`256 * 1000 / 48000 = 5.333 ms`）だけが表示され、`dev`、`safe`、`graph`、`in_dev`、`asrc` の五つの遅延内訳がすべて `0` になっている。

さらに、報告時点で稼働していた実プロセスは `main`（`d4002a7`）より前の `2c28d9f` からビルドされたものであった。
したがって、旧ビルド（`2c28d9f`）固有の現象と、現在の `main`（`d4002a7`）でも解消していない実バグを切り分けて記録し、後者を恒久的に修正する方針を定める。

## 調査した事項

### 稼働中プロセスとリポジトリ基準の切り分け

報告時点の実機観測として、プロセス一覧とバイナリ更新時刻を照合した結果、当時稼働していた `voxid` と `voxid-gui` はいずれも `2c28d9f` 時点のリリースビルドであることが分かった。
`git log` の時刻は `2c28d9f` が `2026-12-19 19:55:10 +0900` であり、報告時点の `target/release/voxid-gui` の更新時刻は `Dec 19 19:56:02 2026`、`target/release/voxid` の更新時刻は `Dec 19 19:56:30 2026` であった。
同じ報告時点の実機観測で、プロセス PID `6242` の `voxid --config config.toml run --foreground` は `19:56` に起動され、プロセス PID `25878` の `./target/release/voxid-gui` は `20:49` に起動されていた。
これらは [ADR 0173](0173-daemon-realtime-audio-io-startup.md)（`8701d26`、`21:17:44 +0900`）および [ADR 0174](0174-tray-daemon-status-and-restart.md)（`a26bb63`、`21:26:54 +0900`）より前のバイナリである。

旧ビルド（`2c28d9f`）の `voxid` デーモンでは、起動時に設定なしの `io_driver.start(graph)`（`TimerFallback`、物理出力ストリームなし）が呼ばれていた。
`config.toml` の `buffer_frames` を `512` から `256` へ書き換えた最初のタイミングで、デーモンのホットリロード（`reload_from_disk`）が `commit_config_on_runtime_with_crossfade` を経由して `driver.start_with_config_recoverable(graph, &norm)` を呼び出し、そのとき初めて `OutputCallbackDirect` へ遷移した。
ただし、この遷移時に起きたノイズ、`DEGRADED` 表示、および遅延指標ゼロ化の直接原因は [ADR 0173](0173-daemon-realtime-audio-io-startup.md) では修正されておらず、現在の `main`（`d4002a7`）にもすべて残存している。

### 根本原因 1: デーモン再構築時に `PlatformAudioIoDriver::block_frames` が更新されない

現在の `main`（`d4002a7`）の `commit_config_on_runtime_with_crossfade`（`crates/voxid/src/engine/runtime.rs:1348-1377`）は、`requires_stream_rebuild == true` のときに既存 `io_driver` を `stop` して再利用するが、`driver.block_frames` を新しい `norm.audio.buffer_frames` へ更新しない。
`EngineReconciler::diff_with_crossfade`（`crates/voxid/src/engine/reconciler.rs:82-87`）は自由関数 `requires_stream_rebuild`（`crates/voxid/src/engine/reconciler.rs:284-291`）の `committed.audio != desired.audio` 判定を受けて `ReconcilePlan::Structural { requires_stream_rebuild: true, .. }` を返す。
しかし、`PlatformAudioIoDriver`（`crates/voxid/src/io.rs:1049-1791`）には `self.block_frames` を更新するメソッド自体が存在しない。

その結果、`buffer_frames` を `512` から `256`、`128`、または `64` に下げると、ドライバ層とグラフ層のブロック上限が食い違う。
具体的には、`runtime.reload_config(norm.clone())`（`crates/voxid/src/engine/runtime.rs:1354`）が `AudioGraph::rebuild_from_config`（`crates/voxid/src/engine/graph.rs:633-636`）と `AudioGraph::from_config`（`crates/voxid/src/engine/graph.rs:378-393`）を呼び、新しい `AudioGraph` の `max_block_frames` を `256` に設定する。
一方で、再利用される `PlatformAudioIoDriver` の `self.block_frames` は起動時の `512` のままである。
そのため、`DirectCallbackProcessor::from_plan`（`crates/voxid/src/io.rs:1453-1461`）、`CaptureBridgePool`（`crates/voxid/src/io.rs:484-485`）、および `open_recoverable` 経由の `set_device_buffer_frame_size`（`crates/voxid/src/io_macos.rs:844-872`）はすべて `512` フレームのまま開かれる。

この食い違いが、ばりばりという周期的なノイズを直接発生させる。
CoreAudio コールバックが `512` フレームを要求すると、`CaptureBridgePool::process_graph_block_with_direct`（`crates/voxid/src/capture.rs:637-663`）は `self.max_block_frames`（`512`）に基づいてリングバッファから `512` フレームを読み出し、`graph.process_block(..., 512)` を呼び出す。
ところが `AudioGraph::process_block`（`crates/voxid/src/engine/graph.rs:852`）は `let n = frames.min(self.max_block_frames).min(monitor.len());` により `n = min(512, 256, 512) = 256` フレームしか処理しない。
`config.toml` は 18 個の `[[graph.nodes]]` を持つため `compiled_graph` 経路（`crates/voxid/src/engine/graph.rs:891-1025`、`crates/voxid/src/engine/compiled_graph.rs:1895-1899`）を通るが、出力バッファと `monitor` は `0..256` しか書き換えられず、`256..512` は初期ゼロ値または過去コールバックの残留値のままになる。
同時に、非コンパイル経路（`crates/voxid/src/engine/graph.rs:1212-1238`）も `0..n` しか書かない。
加えて、読み出された入力 `512` フレームのうち後半 `256` フレームは毎コールバックで捨てられる。

また、`buffer_frames` を `512` から `1024` や `2048` へ上げた場合も、`driver.block_frames` が `512` のまま固定されるため、ハードウェアのバッファサイズは要求値へ更新されない。

### 根本原因 2: `DirectCallbackProcessor` が `processed` の戻り値を無視している

`DirectCallbackProcessor::process_single_chunk`（`crates/voxid/src/io.rs:624-700`）は `process_graph_block_with_direct` が返した処理済みフレーム数 `processed` を出力書き込みに反映していない。
フェード処理（`crates/voxid/src/io.rs:655`）、仮想共有メモリへの書き込み（`crates/voxid/src/io.rs:683`）、および追加出力リングへの書き込み（`crates/voxid/src/io.rs:688-694`）はすべて `frames`（`512`）分をそのまま転送する。
同様に `process_callback`（`crates/voxid/src/io.rs:704-729`）と `process_callback_interleaved`（`crates/voxid/src/io.rs:733-757`）も、`total_processed` へ加算するだけで `offset` を `chunk` ずつ進めて `0..chunk`（`512` フレーム）を出力先へコピーする。

物理出力のルーティング構成にかかわらず、この不具合は周期的なノイズとして現れる。
`config.toml` では `monitor_device = "System Default"` のため `select_clock_plan_with_resolver`（`crates/voxid/src/io.rs:187-193`）が `master_output_bus = None` を返す。
その結果、出力元は `self.monitor_buf[..chunk]` となり、`256` 切替時には `0..256` に新規音声、`256..512` に無音が周期的に並ぶ。
`48000 Hz` において `512` フレームは `10.67 ms` 周期であるため、毎秒 `93.75 Hz` の強制的な断続と入力半分欠落が生じ、激しいばりばり音として聴こえる。
`master_output_bus = Some(idx)` の構成では、`out_bufs[idx][256..512]` に以前の処理の残留サンプルが残るため、同様の周期的ノイズになる。

### 根本原因 3: `AttachedClient` モードの `set_buffer_frames` がアイドル状態の `TimerFallback` ドライバを装着して `DEGRADED` にする

GUI の `Buf` ボタン押下は `apply_buffer_frames`（`crates/voxid-gui/src/app.rs:5513-5587`、`crates/voxid-gui/src/app.rs:11170`）から `GuiEngineBridge::begin_buffer_frames_switch`（`crates/voxid-gui/src/bridge.rs:1958-2066`）を呼ぶ。
`begin_buffer_frames_switch` は、`EmbeddedInGui`（GUI プロセス内で音声エンジンを直接駆動するモード）のときだけバックグラウンドスレッドで新ドライバを生成する（`crates/voxid-gui/src/bridge.rs:1973-2062`）。
`AttachedClient`（別プロセスの常駐 `voxid` デーモンへ Unix ソケット IPC で接続するモード）では `crates/voxid-gui/src/bridge.rs:2064` から同期版の `GuiEngineBridge::set_buffer_frames`（`crates/voxid-gui/src/bridge.rs:1888-1940`）へ落ちる。

しかし、`GuiEngineBridge::set_buffer_frames` は `self.mode == RuntimeMode::AttachedClient` であるかどうかを確認せずに `PlatformAudioIoDriver` を新規作成して `self.io_driver` へ格納する（`crates/voxid-gui/src/bridge.rs:1914-1936`）。
`AttachedClient` では `self.runtime` も元の `self.io_driver` も `None` であるため `graph_opt` は `None` になり、起動処理は走らない。
それでも `self.io_driver = Some(new_driver)`（`crates/voxid-gui/src/bridge.rs:1935`）が実行される。
`PlatformAudioIoDriver::new`（`crates/voxid/src/io.rs:1077-1092`）は初期値として `clock_mode: IoClockMode::TimerFallback`（`crates/voxid/src/io.rs:1087`）を設定する。

その結果、直後の描画フレームから `GuiEngineBridge::is_audio_degraded`（`crates/voxid-gui/src/bridge.rs:5232-5248`）が誤って `true` を返す。
`self.io_driver` が `Some` になり、`stats.clock_mode == IoClockMode::TimerFallback` である一方、設定には物理出力（`monitor_device = "System Default"` および `out-2`）が存在するため `planned.mode != IoClockMode::TimerFallback` が成り立つ。
これにより、`VoxidApp::is_top_bar_degraded`（`crates/voxid-gui/src/app.rs:2982-2987`）が `true` となり、トップバーが `DEGRADED`（`crates/voxid-gui/src/app.rs:6140-6141`）へ切り替わる。

さらに、`AttachedClient` モードの `set_buffer_frames` は `self.save_config_now()`（`crates/voxid-gui/src/bridge.rs:1938`、`crates/voxid-gui/src/bridge.rs:6435-6438`）経由で `persist_metadata_only`（`crates/voxid-gui/src/bridge.rs:6777-6793`）を呼ぶだけである。
`persist_metadata_only` は `config.toml` を書き換えるだけで IPC リクエストを送らないため、デーモンへの反映は 10 ms 周期の `file_mtime` ポーリングと 50 ms デバウンス（`crates/voxid-cli/src/engine_cmd.rs:353-367`）に依存し、デーモン側の切替失敗を GUI が同期的に受け取れない。

### 根本原因 4: デーモンの `IpcRequest::Status` が `io_driver.stats()` を反映しない

デーモンの `handle_ipc_request`（`crates/voxid-cli/src/engine_cmd.rs:497`）は `IpcRequest::Status` に対して `IpcResponse::Status(runtime.status())` をそのまま返し、`io_driver_opt` の統計をマージしていない。
`AudioEngineRuntime::status`（`crates/voxid/src/engine/runtime.rs:327-362`）は `self.config.audio.buffer_frames` と `self.graph` だけを参照し、`latency_metrics` の `device_latency_frames`、`safety_offset_frames`、`input_device_latency_frames`、`asrc_buffer_frames` を `..Default::default()`（すべて `0`）で埋める（`crates/voxid/src/engine/runtime.rs:331-335`）。
さらに、`clock_mode` も `IoClockMode::default()`（`TimerFallback`）に固定されている（`crates/voxid/src/engine/runtime.rs:352`）。
実運用では `AudioGraph` が `io_driver` へ移譲されている（`runtime.take_graph()`）ため `self.graph` は `None` であり、`graph_latency_frames` も常に `0` になる。

一方で、`GuiEngineBridge::status`（`crates/voxid-gui/src/bridge.rs:1795-1824`）は `EmbeddedInGui` では `self.io_driver` の `stats()` をマージする（`crates/voxid-gui/src/bridge.rs:1800-1813`）が、`AttachedClient` では `IpcRequest::Status` の応答をそのまま返す（`crates/voxid-gui/src/bridge.rs:1820-1824`）。

ただし、IPC バイナリワイヤ形式（`crates/voxid/src/engine/ipc_wire.rs:379-423`）は既に `DeviceLatencyMetrics` の全 6 フィールドと `clock_mode` をエンコードおよびデコードしている。
そのため、デーモン側でマージするだけでワイヤ形式を変更せずに実測値を GUI へ返せる。

### 副次的な確認事項

`MacOsDirectOutputDriver::open_recoverable`（`crates/voxid/src/io_macos.rs:1661-1665`）および `MacOsFullDuplexStream::open_recoverable`（`crates/voxid/src/io_macos.rs:2010-2014`）は、同一の `dev_id` に対して出力スコープと入力スコープの 2 回 `configure_device_buffer_and_query_metrics` を呼び出している。
この呼び出しは `set_device_buffer_frame_size`（`crates/voxid/src/io_macos.rs:844-872`）を同じデバイスへ二重に発行するため冗長であるが、実バグの主因ではない。

また、`io.rs` の `capture_block_frames`（`crates/voxid/src/io.rs:113-115`）は非ダイレクト入力のキャプチャ要求サイズを `1..=128` にクランプしている。
`config.toml` の `in-3`（`system_audio`）は `MacOsProcessTapStream` 経由で `128` フレーム単位で開き、非同期サンプルレート変換（`ASRC`、`crates/voxid/src/capture.rs:68-96`）が `input_block_frames`（`128`）と `output_block_frames`（`256` や `512`）の周期差を、のこぎり波状の読み出しオフセット（`sawtooth_offset_frames`）とリング高水位上限（`high_watermark_frames`）で吸収する設計になっている。
したがって、今回報告された `512 -> 256` のノイズ主因は `capture_block_frames` のクランプではなく、根本原因 1 と根本原因 2 による出力ブロック長の不一致である。

なお、`EmbeddedInGui` モードで `begin_buffer_frames_switch`（`crates/voxid-gui/src/bridge.rs:1973-2062`）を使う経路は新規に `new_io_driver_with_shm(buffer_frames as usize, ...)` を構築するため、根本原因 1 および 3 は発生しない。

### 関連 ADR との整合性

調査した関連 ADR との整合状況は次のとおりである。

| ADR | 該当条項 | 現状（`d4002a7`）の評価 |
| --- | --- | --- |
| [ADR 0022](0022-callback-driven-low-latency-audio-io.md) | `I1`, `I5` | `I1`（直接コールバック駆動）と `I5`（コールバック内のヒープ確保なしおよびブロッキングロックなし）は保たれているが、`block_frames` 未更新により出力ブロック長が食い違っている。 |
| [ADR 0023](0023-hardware-buffer-size-and-latency-metrics.md) | `I2`, `I3`, `I5` | 違反。デーモン再構築時に `driver.block_frames` が新 `buffer_frames` に追従せず（`I2`, `I5` 違反）、`IpcRequest::Status` が実測 `DeviceLatencyMetrics` を返さない（`I3` 違反）。 |
| [ADR 0025](0025-adaptive-asrc-for-async-inputs.md) | `I2`, `I4` | 間接影響。`driver.block_frames = 512` のまま `graph.max_block_frames = 256` になると、`pool` が毎回 `512` フレームを吸い上げて後半 `256` フレームを破棄し続ける。 |
| [ADR 0087](0087-nonblocking-buffer-frame-switch.md) | `I3` | 違反。`AttachedClient` の `set_buffer_frames` がアイドル状態の `PlatformAudioIoDriver` を装着し、失敗時も `config.toml` を直接書き換えてエラー復帰できない。 |
| [ADR 0140](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md) | `I1`, `I4` | 整合。`FullDuplex` サンプルレート分岐や無効入力スキップに直接の違反はない。 |
| [ADR 0145](0145-fix-bridge-shm-isolation-and-io-arena-wiring.md) | `I3`, `I4` | 整合。`virtual_shm_arena` の引き継ぎ経路は保たれている。 |
| [ADR 0173](0173-daemon-realtime-audio-io-startup.md) | `I1`, `I2`, `I3` | 起動経路は改善済みだが、起動後の `buffer_frames` 変更と `IpcRequest::Status` の統計反映が未対処である。 |

## 実装すること

1. **`PlatformAudioIoDriver::set_block_frames` の追加と再構築時の追従**
   `crates/voxid/src/io.rs` の `PlatformAudioIoDriver` に `pub fn set_block_frames(&mut self, block_frames: usize) -> Result<(), EngineError>` を追加する。
   稼働中（`!matches!(self.backend, IoDriverBackend::Idle)`）に呼ばれた場合は `Err(EngineError::AlreadyRunning)` を返す。
   停止中は `block_frames` を `MIN_BUFFER_FRAMES..=MAX_BUFFER_FRAMES`（`64..=4096`）へクランプして `self.block_frames` を更新し、`self.latency_metrics.actual_buffer_frames` も同期する。
   `commit_config_on_runtime_with_crossfade`（`crates/voxid/src/engine/runtime.rs:1348-1377`）の `requires_stream_rebuild == true` 経路では、`AudioIoDriver::stop(driver)` の直後かつ `driver.start_with_config_recoverable(graph, &norm)` の前に `driver.set_block_frames(norm.audio.buffer_frames as usize)` を呼び出す。
   `start_with_config_recoverable` が失敗して `start_timer_fallback` へ退避する際にも、同じ更新済み `block_frames` が使われるようにする。

2. **`DirectCallbackProcessor` と `CaptureBridgePool` のブロック長整合**
   `CaptureBridgePool::process_graph_block_with_direct`（`crates/voxid/src/capture.rs:646`）の消費フレーム数 `n` を `frames.min(self.max_block_frames).min(monitor.len()).min(graph.max_block_frames())` に制限し、グラフが処理できないフレームをリングから過剰消費しないようにする。
   `process_callback`（`crates/voxid/src/io.rs:704-729`）と `process_callback_interleaved`（`crates/voxid/src/io.rs:733-757`）では、チャンク上限を `chunk_limit = self.max_block_frames.min(self.graph.max_block_frames())` とする。
   `chunk_limit == 0` の場合は無限ループを避けるため、残りの出力先範囲（`master_output[offset..total]` または `master_output_interleaved[offset * 2..total_frames * 2]`）をゼロ埋めして処理を打ち切る。
   `chunk_limit > 0` の場合は `chunk = (total - offset).min(chunk_limit)` として `process_single_chunk(direct_chunk, chunk)` を呼び、`offset += chunk` で要求フレーム数まで進める。
   `DirectCallbackProcessor::process_single_chunk`（`crates/voxid/src/io.rs:644-700`）では、`processed < frames` となった場合の安全ガードとして、フェード処理・仮想共有メモリ書き込み・追加出力リング書き込みの前に `self.out_bufs[..self.out_count]` 各バスと `self.monitor_buf` の `processed..frames` を `[0.0, 0.0]` でゼロ埋めする。
   これら全経路でヒープ確保なしおよびブロッキングロックなしの契約を維持する。

3. **`GuiEngineBridge::set_buffer_frames` の `AttachedClient` 経路の修正**
   `crates/voxid-gui/src/bridge.rs:1888-1940` において、`self.mode == RuntimeMode::AttachedClient` の場合は `self.config` の先行書き換え（`1909`）および `self.io_driver` の操作（`1901-1907`、`1914-1936`）をいずれも実行せず、先に `IpcRequest::CommitConfig { config: Box::new(next) }` をデーモンへ送信して早期リターンする。
   `CommitConfig` が成功した場合のみ、`self.config` を更新し、`send_full_config_commit`（`crates/voxid-gui/src/bridge.rs:3061-3073`）と同様に `IpcRequest::Status` で `self.config_revision` を同期したうえで、`self.save_config_now()` で `config.toml` を永続化する。
   `CommitConfig` がエラーを返した場合は `self.config`、`self.config_revision`、および `config.toml` を変更せずに `Err(...)` を返し、呼び出し元の `VoxidApp::apply_buffer_frames`（`crates/voxid-gui/src/app.rs:5551-5554`、`5583-5585`）がそのエラーを `self.last_error` に格納する。
   一方、`self.io_driver` の停止・再構築・代入（`1901-1907`、`1914-1936`）は `self.mode == RuntimeMode::EmbeddedInGui` のときに限定し、`WasmInProcess` における `self.config` および `self.runtime` 更新（`1909-1912`）は従来どおり維持する。

4. **デーモン `IpcRequest::Status` への `io_driver.stats()` マージ**
   `crates/voxid-cli/src/engine_cmd.rs` に純粋関数 `merge_io_driver_stats(status: AudioEngineStatus, io_driver_state: Option<(IoDriverStats, bool)>) -> AudioEngineStatus` を追加する（タプルの第 2 要素は `driver.is_running()`）。
   `io_driver_state` が `Some((stats, is_running))` のときは `status.clock_mode = stats.clock_mode` を設定し、`!is_running` のときは `status.running = false` を設定し、さらに `stats.latency_metrics.actual_buffer_frames > 0` のときは `status.latency_metrics = stats.latency_metrics`、`status.block_size_frames = stats.latency_metrics.actual_buffer_frames`、`status.estimated_latency_ms = stats.latency_metrics.total_latency_ms(status.sample_rate_hz)` を設定する。
   `handle_ipc_request`（`crates/voxid-cli/src/engine_cmd.rs:497`）は、`io_driver.as_ref().map(|d| (d.stats(), d.is_running()))` を渡して `runtime.status()` にこの関数を適用した結果を返す。
   これにより、`GuiEngineBridge::status`（`crates/voxid-gui/src/bridge.rs:1800-1813`）とデーモン応答の仕様を一致させる。

## 実装しないこと

- [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) のバイナリ IPC ワイヤ形式（`StatusResp`）の変更は行わない（`latency_metrics` と `clock_mode` は既にワイヤ上に存在するため、異常終了した入力キャプチャスロット数を示す `IoDriverStats::faulted_slots` の追加は本 ADR の範囲外とする）。
- `capture_block_frames` の上限（`DEFAULT_CAPTURE_BLOCK_FRAMES = 128`）および ASRC の基本アルゴリズム（[ADR 0025](0025-adaptive-asrc-for-async-inputs.md)）は変更しない。
- `MacOsDirectOutputDriver` および `MacOsFullDuplexStream` の `configure_device_buffer_and_query_metrics` 二重呼び出しの整理は、実害を伴わないリファクタリングとして本 ADR では実施しない。
- `EmbeddedInGui` における非同期切替（[ADR 0087](0087-nonblocking-buffer-frame-switch.md)）の設計自体は変更しない。
- 既に稼働中の `voxid` および `voxid-gui` プロセスの強制終了や自動再起動は行わない（再ビルドと再起動はメンテナーが手元で実施する）。

## 型とデータ構造

既存型への破壊的変更は行わない。
追加または利用するシグネチャは次のとおりである。

```rust
// crates/voxid/src/io.rs
impl PlatformAudioIoDriver {
    /// Updates `block_frames` while the driver is `Idle`, clamping to
    /// `MIN_BUFFER_FRAMES..=MAX_BUFFER_FRAMES` and syncing `latency_metrics.actual_buffer_frames`.
    pub fn set_block_frames(&mut self, block_frames: usize) -> Result<(), EngineError>;
}

// crates/voxid-cli/src/engine_cmd.rs
fn merge_io_driver_stats(
    mut status: AudioEngineStatus,
    io_driver_state: Option<(voxid::io::IoDriverStats, bool)>,
) -> AudioEngineStatus;
```

## 不変条件

- `I1`: `PlatformAudioIoDriver::set_block_frames(frames)` は `Idle` 状態のとき `self.block_frames` を `frames.clamp(MIN_BUFFER_FRAMES, MAX_BUFFER_FRAMES)` に更新し、`self.latency_metrics.actual_buffer_frames` を同じ値に同期し、稼働中（非 `Idle`）のときは状態を変更せず `Err(EngineError::AlreadyRunning)` を返す。
- `I2`: `commit_config_on_runtime_with_crossfade` が `requires_stream_rebuild == true` で `io_driver` を再起動するとき、再起動後の `driver.block_frames()` は `desired.normalized().audio.buffer_frames as usize` と一致し、直後に `graph.max_block_frames()` とも一致する。
- `I3`: `DirectCallbackProcessor::process_callback` および `process_callback_interleaved` は、`graph.max_block_frames()` が要求出力フレーム数（`master_output.len()` または `master_output_interleaved.len() / 2`）より小さい状況でもリングバッファから `graph.max_block_frames()` を超える入力を過剰消費せず、処理できなかった末尾 `processed..frames` に過去コールバックの残留サンプルを出力せず（ゼロ埋め）、無限ループせず、ヒープ確保とブロッキングロックを行わない。
- `I4`: `GuiEngineBridge` が `RuntimeMode::AttachedClient` モードのとき、`set_buffer_frames` および `begin_buffer_frames_switch` の前後を通じて `has_io_driver() == false` であり、アイドル状態の `TimerFallback` ドライバに起因する `is_audio_degraded() == true` が発生しない。
- `I5`: `AttachedClient` モードの `set_buffer_frames(frames)` は先行して `self.config` を書き換えずに `IpcRequest::CommitConfig` をデーモンへ送信し、成功時のみ `self.config.audio.buffer_frames`・`self.config_revision`・`config.toml` を更新し、失敗時はこれらを変更せず `Err(...)` を返す（呼び出し元 `VoxidApp::apply_buffer_frames` は `Err(...)` を `self.last_error` に格納する）。
- `I6`: デーモンが `IpcRequest::Status` に返す `AudioEngineStatus` は、`io_driver` が存在するとき `io_driver.stats().clock_mode` を反映し、`!driver.is_running()` のときは `running == false` とし、`actual_buffer_frames > 0` のときは `latency_metrics` 全 6 フィールド、`block_size_frames`、および `total_latency_ms(sample_rate_hz)` による `estimated_latency_ms` を反映する。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Idle` の `PlatformAudioIoDriver::new(512)` へ `set_block_frames(256)` を呼ぶ | `Ok(())` となり、`block_frames() == 256`、`latency_metrics.actual_buffer_frames == 256` になる | `I1` |
| `Idle` のドライバへ境界外の `set_block_frames(1)` または `set_block_frames(16384)` を呼ぶ | `Ok(())` となり、`block_frames()` がそれぞれ `64` と `4096` にクランプされる | `I1` |
| 稼働中（`TimerFallback` 起動中）のドライバへ `set_block_frames(256)` を呼ぶ | `Err(EngineError::AlreadyRunning)` を返し、`block_frames()` は変更前のまま維持される | `I1` |
| `buffer_frames = 512` で起動済みの `runtime` と `io_driver` に `buffer_frames = 256`、`128`、`64`、`1024` の設定を `commit_config_on_runtime_with_crossfade` で適用する | 再起動後の `driver.block_frames()` が要求値と一致し、`TimerFallback` へ不要にフォールバックしない構成では同じ値で動作する | `I2` |
| `driver.block_frames = 512` かつ `graph.max_block_frames = 256` の不整合状態で `process_callback_interleaved` に `512` フレームを渡す | `256` フレーム単位の 2 チャンクへ分割して `512` フレームすべてを処理し、過去コールバックの残留サンプル出力、入力リング過剰消費、および無限ループが起きない | `I3` |
| `process_single_chunk` の内部で `processed == 0` となる境界（または `chunk_limit == 0`）をモジュール内単体テストで模擬する | 無限ループせず対象範囲をゼロ埋めして正常終了する | `I3` |
| `AttachedClient` モードの `GuiEngineBridge` で `set_buffer_frames(256)` を呼ぶ（IPC 成功時） | `IpcRequest::CommitConfig` が送信され、`has_io_driver() == false`、`is_audio_degraded() == false`、`self.config_revision` 同期、かつ `config.toml` が `256` に更新される | `I4`, `I5` |
| `AttachedClient` モードの `GuiEngineBridge` で `set_buffer_frames(256)` を呼ぶ（IPC エラー返却時） | `Err(...)` が返り、`has_io_driver() == false`、`config.audio.buffer_frames`・`self.config_revision`・`config.toml` は変更前のまま保たれ、`VoxidApp::apply_buffer_frames` 経由では `last_error` に格納される | `I4`, `I5` |
| `io_driver` が `OutputCallbackDirect`、`is_running() == true`、かつ `latency_metrics = { actual_buffer_frames: 256, device_latency_frames: 48, safety_offset_frames: 16, graph_latency_frames: 128, input_device_latency_frames: 32, asrc_buffer_frames: 128 }` の状態で `merge_io_driver_stats` を呼ぶ | 全 6 フィールド、`clock_mode == OutputCallbackDirect`、`running` 維持、`block_size_frames == 256`、および合計 `608` フレーム換算の `estimated_latency_ms`（`48000 Hz` で `12.666... ms`）が返る | `I6` |
| `io_driver` が `Some((stats, false))`（停止済み）、`None`、または `actual_buffer_frames == 0` の状態で `merge_io_driver_stats` を呼ぶ | `Some((_, false))` では `running == false` となり、`None` または `actual_buffer_frames == 0` では元の `runtime.status()` の `block_size_frames` と `latency_metrics` が維持される（`Some` の場合は `clock_mode` のみ更新される） | `I6` |

## 受けいれ条件

- `A1`: `commit_config_on_runtime_with_crossfade` で `audio.buffer_frames` を `512` から `256`、`128`、`64`、`1024` へ変更したとき、`PlatformAudioIoDriver::block_frames()` と `AudioGraph::max_block_frames()` が一致して更新されること。
- `A2`: `DirectCallbackProcessor` が `graph.max_block_frames() < frames` の状況でも残留サンプル混入や入力過剰消費や無限ループを起こさず、ヒープ確保なしおよびブロッキングロックなしを維持すること。
- `A3`: `AttachedClient` モードで `set_buffer_frames` を実行しても `has_io_driver() == false` および `is_audio_degraded() == false` が維持され、`IpcRequest::CommitConfig` 経由でデーモンへ反映されること。
- `A4`: デーモンの `IpcRequest::Status` が `io_driver.stats()` の `clock_mode` および `latency_metrics` 全 6 フィールドを返し、トップバー表示の `dev`、`safe`、`graph`、`in_dev`、`asrc` が実測値に追従すること。
- `A5`: macOS 実機で最新ビルドの `voxid` デーモンと `voxid-gui` を起動し、`Buf` を `512` から `256`、`128`、`64`、`512` へ切り替えても、音声がばりばりにならず、`DEGRADED` に誤遷移せず、遅延内訳（`dev`、`safe`、`graph`、`in_dev`、`asrc`）が非ゼロの妥当な値を表示することを人が確認できること。

## テスト設計

自動テストは `adr` スキルの命名規則に従い、以下のテスト名で追加する。

- `crates/voxid/tests/adr0180_buffer_switch_and_status.rs`（新規結合テスト）:
  - `adr0180_i1_set_block_frames_clamps_when_idle_and_rejects_while_running`: `Idle` 状態での `64`、`256`、`1`（`64` へクランプ）、`16384`（`4096` へクランプ）と `latency_metrics.actual_buffer_frames` の同期、および稼働中の `Err(EngineError::AlreadyRunning)` を検証する（`I1`）。
  - `adr0180_i2_a1_commit_config_updates_driver_block_frames_across_sizes`: `buffer_frames = 512` で起動した `AudioEngineRuntime` と `PlatformAudioIoDriver`（`TimerFallback` 構成）に `256`、`128`、`64`、`1024`、`512` を順に `commit_config_on_runtime_with_crossfade` で適用し、各段階で `driver.block_frames()` と `stats().latency_metrics.actual_buffer_frames` が新値と一致すること、さらに `driver.stop()` で回収した `AudioGraph` の `graph.max_block_frames()` も同じ新値と一致することを検証する（`I2`, `A1`）。
  - `adr0180_i3_a2_direct_callback_processor_handles_smaller_graph_max_block_without_stale_tail`: `AudioGraph` に `graph.set_max_block_frames(256)` を設定したうえで `DirectCallbackProcessor::from_config(graph, &config, 512, IoClockMode::OutputCallbackDirect)` を構築し、`CountingAllocator` でヒープ確保回数が `0` 回であることを検証しながら `process_callback_interleaved` へ `512` フレームを渡し、全 `512` フレームが有効信号となり残留データ・入力リング過剰消費・無限ループが発生しないことを検証する（`I3`, `A2`）。
- `crates/voxid/src/io.rs`（モジュール内単体テスト）:
  - `adr0180_i3_zero_processed_and_zero_chunk_limit_zero_fills_without_loop`: 非公開フィールドや `process_single_chunk` へ直接アクセスできるモジュール内単体テストとして、`processed == 0`（および `chunk_limit == 0`）境界で無限ループせず出力バッファと `monitor_buf` がゼロ埋めされることを検証する（`I3`, `A2`）。
- `crates/voxid-cli/src/engine_cmd.rs`（モジュール内単体テスト）:
  - `adr0180_i6_a4_merge_io_driver_stats_propagates_latency_and_clock_mode`: 6 フィールドすべてが非ゼロの `IoDriverStats`（`is_running == true` および `false`）、`actual_buffer_frames == 0` の場合、および `None` の場合の `merge_io_driver_stats` の振る舞いを検証する（`I6`, `A4`）。
- `crates/voxid-gui/tests/adr0180_attached_buffer_switch.rs`（新規結合テスト）:
  - `adr0180_i4_i5_a3_attached_set_buffer_frames_sends_commit_and_keeps_io_driver_none`: モック Unix ソケットのデーモンへ接続した `AttachedClient` モードの `GuiEngineBridge` で `set_buffer_frames(256)` を呼び、成功時は `IpcRequest::CommitConfig` 受信、`has_io_driver() == false`、`is_audio_degraded() == false`、`config_revision` 同期、および `config.toml` 更新が成立すること、失敗時は `Err` 返却かつ `has_io_driver() == false` と `config`・`config_revision`・`config.toml` 未更新が保たれること（および `VoxidApp::apply_buffer_frames` 経由で `last_error` に格納されること）を検証する（`I4`, `I5`, `A3`）。
  - `adr0180_i6_a4_attached_status_formats_latency_breakdown_in_top_bar`: モックデーモンの `IpcRequest::Status` が返した非ゼロの `latency_metrics` 全 6 フィールドと `OutputCallbackDirect` を `GuiEngineBridge::status` 経由で受け取り、トップバー整形結果の `dev`、`safe`、`graph`、`in_dev`、`asrc` が実測値と一致することを検証する（`I6`, `A4`）。
- 既存テストの回帰確認: `cargo test -p voxid`、`cargo test -p voxid-cli`、および `cargo test -p voxid-gui` を実行し、[ADR 0023](0023-hardware-buffer-size-and-latency-metrics.md)、[ADR 0087](0087-nonblocking-buffer-frame-switch.md)、[ADR 0145](0145-fix-bridge-shm-isolation-and-io-arena-wiring.md)、および [ADR 0173](0173-daemon-realtime-audio-io-startup.md) のテストが通過することを確認する。

実機に依存する受けいれ条件 `A5` は、以下の手順で人が検証する。

1. 既存の `voxid` および `voxid-gui` を停止し、修正後のコードでリリースビルドを作成する。
2. 既定モード（常駐デーモン + `AttachedClient`）で `voxid-gui` を起動し、トップバーが `ACTIVE` であり、`dev`、`safe`、`graph`、`in_dev`、`asrc` が実測値を表示することを確認する。
3. 音声を再生した状態で `Buf` を `512` から `256`、`128`、`64`、`512` へ順に切り替え、ばりばり音が発生しないこと、`DEGRADED` に切り替わらないこと、およびトップバーの `frames`、`ms`、遅延内訳が更新されることを確認する。

## トレードオフ

`commit_config_on_runtime_with_crossfade` で `PlatformAudioIoDriver` を破棄して `PlatformAudioIoDriver::new(new_frames)` で作り直す案も考えられる。
しかし、`io_driver` は呼び出し元（`engine_cmd.rs` や `bridge.rs`）が `Option<&mut PlatformAudioIoDriver>` で借用しており、`virtual_shm_arena` や `callbacks_processed` などの状態を保持している（[ADR 0173](0173-daemon-realtime-audio-io-startup.md) `I2`）。
そのため、`Idle` 時に限定して `block_frames` を更新する `set_block_frames` を設ける方が、既存 API の借用構造を崩さず、`virtual_shm_arena` の引き継ぎも確実に維持できる。

`AttachedClient` の `set_buffer_frames` について、`save_config_now()` だけにとどめてデーモン側ホットリロードに委ねる案は変更量が少ない。
しかし、その方式では切替の成否を GUI が同期的に知ることができず、失敗時にも `config.toml` に不正または未反映の値が残ってしまう。
そのため、`IpcRequest::CommitConfig` を明示的に送信して成功後にのみ永続化する方針の方が、UI 表示と実機状態の一貫性を確実に保てる。

`DirectCallbackProcessor` の防御的ガードは `commit_config_on_runtime_with_crossfade` の修正だけでも今回の経路は直るため、一見すると重複に見える。
しかし、ブロック長不一致が将来別の再起動経路で再発したときに無警告の残留サンプルノイズや入力欠落へ直結するのは危険であるため、`CaptureBridgePool` のクランプ、呼び出し側の `chunk_limit` 分割、および `process_single_chunk` のゼロ埋めを多層防御として残す価値がある。

## 参考文献

なし
