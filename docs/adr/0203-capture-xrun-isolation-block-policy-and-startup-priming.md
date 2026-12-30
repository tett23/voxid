# ADR 0203: 非稼働キャプチャスロットの xrun 分離、capture_block_policy 安全側既定化、および起動直後 ASRC 破棄の抑止と観測分離

Status: superseded-pending {"depends":["docs/adr/0002-virtual-audio-device-backend.md","docs/adr/0025-adaptive-asrc-for-async-inputs.md","docs/adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md","docs/adr/0180-buffer-size-switch-crackling-and-degraded-io.md","docs/adr/0182-daemon-diagnostics-log-output.md","docs/adr/0183-capture-ring-crossfade-and-asrc-burst-smoothing.md","docs/adr/0188-macos-tap-buffer-metrics-and-output-ring-fade.md","docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md","docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md"],"changes":[{"part":"高レート物理出力での MatchOutput の入力ブロック長と ASRC 目標","by":["docs/adr/0285-match-macos-capture-to-physical-output-period.md"],"kind":"replace"},{"part":"`VirtualShmIo::pump_inputs` の読み出し","by":["docs/adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md"],"kind":"supplement","note":"経路を作った時と ON に戻した時より前の音は、グラフに無音を渡す。"},{"part":"`VirtualShmIo::pump_inputs` の、仮想入力から読む数","by":["docs/adr/0291-compensate-virtual-device-clock-drift.md"],"kind":"supplement","note":"実機の計測が条件を満たしたときだけ、残りが目標に達した後の読む数を変える。"},{"part":"不変条件 / I2（`VirtualShmIo::pump_inputs` の未書き込みの判定）","by":["docs/adr/0292-keep-ring-positions-across-daemon-starts.md"],"kind":"supplement","note":"起動で write_pos を 0 に戻さないので、経路を作った時の write_pos のままで残りが 0 のときを、未書き込みとみなす。"}]}

## 文脈

[ADR 0182](0182-daemon-diagnostics-log-output.md) により常駐デーモンの診断ログ出力が導入され、macOS 実機で稼働中の `~/Library/Logs/voxid/daemon.log` を確認できるようになった。
しかし、実際の `daemon.log` を観測したところ、毎秒 `WARN metrics: ... delta_capture_xruns=870` が出力され続け、さらに起動直後の 1 秒目に `delta_discard_events=1 delta_discard_frames=1536`（直前の実行終了時には累積 `capture_discard_frames=7552`）、起動時に `WARN io: capture input \`in-3\` runs shorter cycle than output: actual_buffer_frames=128, block_frames=512; consider capture_block_policy = "match_output"` が記録されていることが判明した。

このままでは、非稼働スロットの空読みが `delta_capture_xruns` を埋め尽くし、稼働中入力の本物のドロップアウトを診断ログから見分けられない。
あわせて、`buffer_frames = 512` の環境で `capture_block_policy` の既定値が `decoupled128` のまま残っているため、macOS Process Tap が意図せず `128` フレームの短周期で動作し、起動直後の出力開始待ちでリングに溜まった数千フレームの一括破棄が `WARN metrics` として通知されている。

そのため本 ADR では、非稼働、リング不使用、および未供給スロットを実アクティブドロップから分離する設計、`capture_block_policy` の安全側既定値変更と設定導線（[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 準拠）、起動プライミングゲートによる初回高水位破棄の抑止と起動および定常ログの分離、ならびに既存 ADR との境界整理を定める。

## 調査した事項

`main`（コミット `4269c9f`）の実装コード、ライブ `~/Library/Logs/voxid/daemon.log`、および `config.toml` を照合し、以下の事実を確認した（参照しているコードファイルのパスと行番号は `main` `4269c9f` 時点のものである）。

### 1. 毎秒 `delta_capture_xruns=870` が発生する直接原因

`~/Library/Logs/voxid/daemon.log`（6006〜6008 行目以降）では、起動後に毎秒以下のログが出力されている。

```text
2026-12-20T02:10:28.010Z WARN metrics: clock_mode=OutputCallbackDirect delta_callbacks=172 delta_input_xruns=0 delta_output_xruns=0 delta_capture_xruns=775 delta_discard_events=1 delta_discard_frames=1536 faulted_slots=0 last_render_status=0
2026-12-20T02:10:29.020Z WARN metrics: clock_mode=OutputCallbackDirect delta_callbacks=174 delta_input_xruns=0 delta_output_xruns=0 delta_capture_xruns=870 delta_discard_events=0 delta_discard_frames=0 faulted_slots=0 last_render_status=0
```

直前のセッション（同ログ 5995〜6005 行目）では `faulted_slots=1` の下で `delta_callbacks=174` に対して `delta_capture_xruns=696`（`174 * 4`）、再起動後は `faulted_slots=0` の下で `delta_callbacks=174` に対して `delta_capture_xruns=870`（`174 * 5`）、`172` に対して `860`（`172 * 5`）が記録されている。

この `5` 倍（`faulted_slots=1` 時は `4` 倍）の数値は、`config.toml` の 6 入力スロットのうち実際にリングへ供給される 1 スロット以外の全スロットが空読みされているために生じる。
`config.toml`（13〜101 行目）には `in-3`（`system_audio`, `enabled = true`）、`in-4`（`physical_device`, `enabled = false`）、`in-5`（`loop_audio`, `enabled = false`）、`in-6`（`one_shot_audio`, `enabled = false`）、`in-7`（`physical_device`, `enabled = false`）、および `se-queue-1`（`se_queue`, `enabled = true`）の 6 入力が定義されている。
しかし、`build_asrc_slot_configs_for_policy`（`crates/voxid/src/io.rs:134-174`）は全 6 入力に `CaptureSlotConfig`（`prime_wait = enable_fades = true`）を生成し、`CaptureBridgePool::new_with_counters`（`crates/voxid/src/capture.rs:572-625`）は全スロットの `OwnedSharedRing` を `ring.reset(true)`（`active = true`、`peer_alive = true`）で初期化する。

一方で、プロデューサ側の実態は入力種別ごとに異なる。
`open_macos_capture_stream`（`crates/voxid/src/io.rs:1495-1531`）は `!inp.enabled` の 4 入力を開かず、`Virtual | LoopAudio | OneShotAudio | SeQueue` に対しても `Ok(None)` を返す。
`LoopAudio`、`OneShotAudio`、および `SeQueue` の音声データは `AudioGraph::process_block` 内（`crates/voxid/src/engine/graph.rs:869-893, 914-950, 1056-1085`）で `bgm_deck`、`file_slots`、および `se_queues` から直接生成されており、`CaptureBridgePool` の SPSC リングには一度も書き込まれない。

それにもかかわらず、`CaptureBridgePool::consume_slots`（`crates/voxid/src/capture.rs:756-949`）は `direct_slots`（760 行目）と `!peer_alive`（765 行目、`mark_faulted()` が呼ばれたスロットのみ `false`）だけをスキップし、`slot.enabled` も「SPSC リングを使用する入力種別か」も確認せずに `view.read_frames`（833 行目）を呼び出している。
さらに、`CaptureSlot.enabled` フィールドは `asrc_buffer_frames`（`crates/voxid/src/capture.rs:715`）でのみ参照されており、`set_input_enabled`（`crates/voxid/src/io.rs:1857`）からオーディオスレッドへ動的反映する手段もない。
そのため、空の 5 スロットは起動後の `prime_wait` 猶予（`MAX_PRIME_WAIT_FRAMES = 4800`、`crates/voxid/src/capture.rs:33`）を抜けた直後から毎コールバック `SharedRing::read_frames`（`crates/voxid/src/backend/ring.rs:199-237`）の 233 行目で `xrun_count.fetch_add(1)` を実行し、`consume_slots`（947〜948 行目）がそれを合算して `CaptureDiagnosticCounters::store_xruns` へ書き込んでいる。
なお、起動 1 秒目の `delta_callbacks=172` に対して `delta_capture_xruns=775`（`155 * 5`）である点は、約 `100 ms` の `prime_wait` 期間に相当する先頭 17 コールバック分で `read_frames` が保留されたためと整合する（実機 AUHAL コールバックあたりの実フレーム数 `in_number_frames` 自体は `daemon.log` に記録されていないため、17 回で `4800` 到達した内訳は計算上の推測である）。

加えて、仮想共有メモリ入力経路 `VirtualShmIo::pump_inputs`（`crates/voxid/src/io.rs:531-553`）も、`route.enabled == true` であれば仮想ピアからフレームがまだ書き込まれていなくても `ShmSlotRegion::read_frames_or_silence`（`crates/voxid/src/backend/shm.rs:194-227`）を呼び出して 220 行目の `xrun_count` を加算し、無音を `CaptureProducer` へ押し込む構造になっている。
一方で、低レベルの `SharedRing::read_frames`（`crates/voxid/src/backend/ring.rs:231-234`）の空読み `xrun_count` 加算自体は [ADR 0002](0002-virtual-audio-device-backend.md) の契約（`adr0002_backend` テスト）で直接検査されているため、上位の呼び出し側で非稼働スロットを除外する必要がある。

### 2. `in-3` が `actual_buffer_frames=128` になる理由と影響

`daemon.log`（6006 行目）には起動時に次の警告が記録されている。

```text
2026-12-20T02:10:27.005Z WARN io: capture input `in-3` runs shorter cycle than output: actual_buffer_frames=128, block_frames=512; consider capture_block_policy = "match_output"
```

これは、`config.toml`（10〜11 行目）が `buffer_frames = 512` かつ `capture_block_policy = "decoupled128"` であり、また `crates/voxid/src/config.rs:1500-1505` の `CaptureBlockPolicy` 既定値（`#[default]`）も `Decoupled128`（[ADR 0188](0188-macos-tap-buffer-metrics-and-output-ring-fade.md)）であるためである。
起動時、`capture_block_frames_for_policy(512, CaptureBlockPolicy::Decoupled128)`（`crates/voxid/src/io.rs:115-123`）が `128` を返し、呼び出し元 `start_with_config_recoverable`（`crates/voxid/src/io.rs:2428-2431`、`open_macos_capture_stream` の定義は `1495-1531`）と `MacOsProcessTapStream::open_tap_in_pool`（`crates/voxid/src/io_macos.rs:2785-2786`）が集約デバイスへ `128` フレームを要求して適用したため、Process Tap は出力 `512` フレーム（`10.67 ms`）の 1/4 周期である `128` フレーム（`2.67 ms`）で走行している。

[ADR 0188](0188-macos-tap-buffer-metrics-and-output-ring-fade.md) 策定時は Process Tap 集約デバイスが実機で `128` と `512` のどちらを採用するか未確認であったため `Decoupled128` を暫定既定値とし、GUI 設定露出も先送りしていた。
今回、`daemon.log` により Process Tap が実際に `128` を採用して短周期警告を発火させること、ならびに `crates/voxid-gui/src/degraded.rs:747-755` が `runs shorter cycle than output` と `capture_block_policy` を拾って一般利用者向けモーダルへバッファ不一致理由として表示し得る状態を確認した。
また、`crates/voxid-gui/src/app/views/settings.rs:5-12` には `SettingsTab::Audio` がまだ存在せず、GUI から `capture_block_policy` を切り替える手段がない。

### 3. 起動直後の ASRC 高水位破棄の発生要因とログ区分

`daemon.log`（6008 行目）では起動後最初のメトリクス行にだけ `delta_discard_events=1 delta_discard_frames=1536` が出力され、直前の実行終了時（6005 行目）にも全稼働期間で `capture_discard_events=1 capture_discard_frames=7552` と `1` 回だけ記録されていた。

この原因は、`PlatformAudioIoDriver::start_with_config_recoverable`（`crates/voxid/src/io.rs:2415-2639`）の開通順序と起動直後の初期化判定にある。
同関数は `2415〜2479` 行目で先に入力ストリーム（`MacOsProcessTapStream::open_tap`、`crates/voxid/src/io_macos.rs:2630` の `AudioDeviceStart`）を開始し、続いて追加出力を開いた後、`2541` または `2590` 行目で最後にマスター出力ストリームを開始する。
マスター出力の最初のコールバックが `DirectCallbackProcessor::process_single_chunk`（`crates/voxid/src/io.rs:1122`）に到達するまでの間、入力側の `tap_ioproc_callback`（`crates/voxid/src/io_macos.rs:2493-2529`）が停止なくリングへ書き込み続けるため、初回 `consume_slots` 到達時点で `avail` が `high_watermark_frames`（`Decoupled128` 時 `1153` フレーム）を大きく超えて `2176` フレーム（`target_before_read = 640` を差し引くと `1536`、リング満杯 `8192` 時は `8192 - 640 = 7552`）に達する。

さらに、`CaptureBridgePool::consume_slots`（`crates/voxid/src/capture.rs:785-788`）は `!slot.initialized` の初回整列破棄でも `self.counters.record_discard(discarded)` を呼び出し、`DiagnosticMetricsTracker::evaluate`（`crates/voxid/src/diagnostics.rs:201-245`）も初回トリミングと定常稼働中の継続破棄を区別せず `DiagLogLevel::Warn` として記録している。

## 実装すること

### 1. 実ドロップと非稼働スロットの分離

`crates/voxid/src/capture.rs` の `CaptureSlotConfig` に `pub uses_capture_ring: bool`（既定 `true`、ビルダー `with_uses_capture_ring(mut self, uses: bool)` を提供）を追加し、`build_asrc_slot_configs_for_policy`（`crates/voxid/src/io.rs:134-174`）は `InputSourceKind::LoopAudio | InputSourceKind::OneShotAudio | InputSourceKind::SeQueue` のスロットを `uses_capture_ring = false`（かつ `startup_fade = false`、`prime_wait = false`）として構成する。
`PhysicalDevice`、`SystemAudio`、`Application`、および `Virtual` の各入力は `uses_capture_ring = true` とする。

同時に、`CaptureSlot` にロックフリー動的同期用の `enabled_flag: Arc<AtomicBool>` と供給検知ラッチ `has_streamed: bool` を持たせ、`CaptureBridgePool::slot_enabled_handle(&self, index: usize) -> Option<Arc<AtomicBool>>` を公開する。
`CaptureBridgePool::new_with_counters` はリングを `ring.reset(false)`（`active = false`、`peer_alive = true`）で初期化し、`PlatformAudioIoDriver`（起動時および `set_input_enabled`）が `enabled_flag` を `Ordering::Release` で更新する。
あわせて、`CaptureBridgePool::asrc_buffer_frames`（`crates/voxid/src/capture.rs:709-723`）のフィルタ条件を `slot.uses_capture_ring && slot.enabled_flag.load(Ordering::Acquire) && slot.asrc.enabled && !direct_slots.get(*idx).copied().unwrap_or(false)` へ更新し、リング不使用の内部ソース（`!uses_capture_ring`）および動的 `enabled_flag` で無効化されたスロットを除外する。

`CaptureBridgePool::consume_slots`（`crates/voxid/src/capture.rs:756-949`）の各スロット処理では、RT コールバックのゼロアロケーションかつロックフリーな契約を保ったまま次の順で判定する。

1. `has_direct && direct_slots[i]`: 従来どおり `slot.state = Enabled` としてスキップする。
2. `!slot.uses_capture_ring`: SPSC リング不使用の内部ソースであるため `view.read_frames` を呼ばず、`slot.stereo_scratch[..n]` を無音のまま `slot.state = Enabled` でスキップする。
3. 最初に `let prev_enabled = slot.enabled;` を退避してから `let now_enabled = slot.enabled_flag.load(Ordering::Acquire);` を読み出し、`slot.enabled = now_enabled;` へ更新する。`!now_enabled` であれば無効化状態（`slot.enabled == false`）として `view.read_frames` を呼ばず、`slot.stereo_scratch[..n]` を `[0.0, 0.0]` で無音化し、`slot.has_streamed = false` と `slot.initialized = false` に戻してスキップする。
   反対に無効から有効（`!prev_enabled && now_enabled`）へ遷移した瞬間、および `sync_reset_generations`（`crates/voxid/src/capture.rs:674`）では、残留フレームを `discard_frames` で捨て、`view.header().active.store(false, Ordering::Release)` と `slot.has_streamed = false` へリセットする。
4. `!view.header().peer_alive.load(Ordering::Acquire)`: 従来どおり `Faulted` として無音化しスキップする。
5. 未供給アイドル判定: `let avail = view.available_frames();` と `let active = view.header().active.load(Ordering::Acquire);` を参照し、一度も供給されていない状態（`!slot.has_streamed && !active && avail == 0`）であれば、`slot.prime_wait` による待機期間中および待機タイムアウト後を問わず `view.read_frames` を呼ばず無音出力し、`self.counters.record_inactive_skip()` のみをインクリメントしてスキップする。
6. 一度でも `active || avail > 0` を観測したら `slot.has_streamed = true` にラッチし、以降は稼働中スロットとして `view.read_frames`（アンダーラン時は `xrun_count` 加算と [ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) フェード）を実行する。

あわせて、`VirtualShmIo::pump_inputs`（`crates/voxid/src/io.rs:531-553`）でも、対象 SHM スロットの `!slot.header.peer_alive.load(Ordering::Acquire)` または未供給初期状態（`slot.header.write_pos.load(Ordering::Acquire) == 0`）のときは `read_frames_or_silence` と `CaptureProducer::push_interleaved_frames` の呼び出しをスキップし、未接続仮想入力の偽 xrun と無音押し込みを止める。
なお、低レベル `SharedRing::read_frames`（`crates/voxid/src/backend/ring.rs:199-237`）および `ShmSlotRegion::read_frames_or_silence`（`crates/voxid/src/backend/shm.rs:194-227`）自体の振る舞いは変更しない。

### 2. `capture_block_policy` の安全側既定値化と設定導線

`crates/voxid/src/config.rs:1500-1505` の `CaptureBlockPolicy` において、`#[default]` 属性を `Decoupled128` から **`MatchOutput`** へ変更する。
これにより、`capture_block_policy` を明示しない新規設定および既定構築では出力 `block_frames` と同じ周期（`512` 時 `512`、`256` 時 `256`、`128` 時 `128`）で非ダイレクト入力が開かれ、macOS Process Tap の不要な短周期化（`actual_buffer_frames=128, block_frames=512`）とノコギリ波補償負荷を抑える。

一方で、既存の `config.toml` に明示的に `capture_block_policy = "decoupled128"` が記述されている場合はそのまま `Decoupled128` として読み込み、`128` クランプおよび起動時の周期不一致警告（`WARN io: ... consider capture_block_policy = "match_output"`）を維持する。
あわせて、起動時警告の文面および GUI 導線を整備するため、GUI の `Settings` モーダル（`crates/voxid-gui/src/app/views/settings.rs`）に `SettingsTab::Audio`（[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の `UiTier::Diagnostics` 枠、常時表示領域 0 件増）を設け、`Capture Block Policy`（`Match Output (Safe Default)` / `Low Latency (128 frames)`）を切り替えられるようにする。
現在の `crates/voxid-gui/src/state_actions.rs:16-199` には `audio.capture_block_policy` を更新する `StateAction` バリアントが存在しないため、`StateAction::SetCaptureBlockPolicy { policy: CaptureBlockPolicy }` の追加を必要とし、切り替え時は `VoxidApp::dispatch_action` と `BridgeEffect::SaveConfigNow` 経由でストリーム再構築および設定保存を行う。
`ADR 0201` の増築防止チェック項目に対する適合は以下のとおりである。

- **(1) 階層**: `UiTier::Diagnostics`（`Settings -> Audio` タブ内および `DegradedDiagnosisModal` の `Details / Advanced` 折りたたみ内）。
- **(2) 常時表示上限**: `TopBar`、`SidebarHeader`、`CenterToolbar`、`WaveformToolbar`、`NodeEditorToolbar`、`BgmDeckHeader`、`SeQueuesHeader`、`ModalPrimaryActions` の常時表示要素数はすべて **0 件増**。
- **(3) 収容先**: `Settings -> Audio` タブ（[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節の優先順位 5）。

さらに、`crates/voxid-gui/src/degraded.rs:747-755` において、`capture_block_policy` に起因する短周期通知（`runs shorter cycle than output`）だけは主画面の汎用デバイスエラーではなく `Details / Advanced` の案内または `MatchOutput` 推奨設定へ誘導し、すでに `buffer_frames >= 512` である利用者を混乱させないようにする。

### 3. 起動直後の ASRC 高水位破棄の抑止と観測分離

起動時のおよそ数十〜百数十ミリ秒間に生じる出力開始前バーストを抑止するため、`CaptureBridgePool` に共有の起動ゲートフラグ `consumer_ready: Arc<AtomicBool>` を導入する。
`CaptureBridgePool::new` および `new_with_counters` の既定値では `consumer_ready` を `true`（ゲート無効）として既存の単体テスト（および `DirectCallbackProcessor::from_config` や `from_plan` を使うテスト）との互換を保ちつつ、`PlatformAudioIoDriver::start_with_config_recoverable`（`crates/voxid/src/io.rs:2373`）および `start_timer_fallback_inner`（`crates/voxid/src/io.rs:2720`）が構築する実機用プールに対してのみ `enable_startup_gate()` を呼び、`consumer_ready` を `false` に初期化する。

すべての `CaptureProducer` は同じ `Arc<AtomicBool>` を共有し、`push_stereo_frames`（`crates/voxid/src/capture.rs:362`）および `push_interleaved_frames`（`crates/voxid/src/capture.rs:458`）の冒頭で `!self.consumer_ready.load(Ordering::Acquire)` であれば SPSC リングの `write_pos` へ書き込まず `0` を返して待機する（`read_pos` へ一切触れない SPSC 安全な待機）。
そして、出力コールバック側（`CaptureBridgePool::consume_slots` の冒頭）が最初の 1 回目で `self.consumer_ready.store(true, Ordering::Release)` を立てることで、入力側はその瞬間からプライミングに必要な最小限のフレームだけをリングへ供給し始め、出力開始前遅延による `1536`〜`7552` フレームもの過剰蓄積を根本から防ぐ。

万が一、起動中のバースト等で初回初期化時（`!slot.initialized`、`crates/voxid/src/capture.rs:785-788`）に `high_watermark_frames` を超えた場合に備え、観測側の分離も行う。
`CaptureDiagnosticCounters`（`crates/voxid/src/diagnostics.rs:116-148`）に `startup_discard_events: AtomicU64`、`startup_discard_frames: AtomicU64`、および `inactive_skips: AtomicU64` を追加し、初回初期化破棄は `record_startup_discard`（`discard_events`/`discard_frames` の総計と `startup_discard_*` の双方を加算）、初期化完了後（`slot.initialized == true`）の破棄は `record_steady_discard`（既存の `discard_events`/`discard_frames` のみを加算）を呼び分ける。
`IoDriverStats`（`crates/voxid/src/io.rs:228-239`）および `IoDiagnosticSnapshot`（`crates/voxid/src/diagnostics.rs:152-162`）にも `startup_capture_discard_events`、`startup_capture_discard_frames`、および `inactive_capture_skips` を持たせる。

`DiagnosticMetricsTracker::evaluate`（`crates/voxid/src/diagnostics.rs:201-245`）は、定常破棄差分を `d_steady_discard_events = d_discard_events.saturating_sub(d_startup_discard_events)` および `d_steady_discard_frames = d_discard_frames.saturating_sub(d_startup_discard_frames)` として算出する。
その上で、出力レベルと行内容の規則を次のように定める。

- 実 xrun（`d_input_xruns > 0 || d_output_xruns > 0 || d_capture_xruns > 0`）、定常稼働中の高水位破棄（`d_steady_discard_events > 0 || d_steady_discard_frames > 0`）、または `faulted_slots` 増加が発生した周期は `DiagLogLevel::Warn` を出力する（既存の `delta_discard_events={d_steady_discard_events}` 形式を維持）。
- 上記の定常異常がなく起動直後のプライミング破棄（`d_startup_discard_events > 0 || d_startup_discard_frames > 0`）のみが発生した周期は `DiagLogLevel::Info` を出力し、`startup_discard_events={d_startup_discard_events} startup_discard_frames={d_startup_discard_frames}` を含めて定常ドロップの `WARN` と区別する。
- `inactive_capture_skips` のみが増えた定常周期では、他の変化（`clock_mode`、`faulted_slots`、`last_render_status`）がなければ `None` を返し、ログを出さない（[ADR 0182](0182-daemon-diagnostics-log-output.md) `I7` 維持）。

### 4. 既存 ADR との境界および `superseded` 予定表

本 ADR の実装完了時（本提案段階では既存 ADR を書き換えない）に更新する既存 ADR と維持範囲は次の表のとおりである。

| 既存 ADR | 現ステータス（`.worktrees/adr-proposals`） | 本 ADR との関係と置換予定 `part` | 変更予定ステータス |
| --- | --- | --- | --- |
| [ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) | `superseded`（`0188`） | `I3` の既定値 `128` クランプを `MatchOutput` 既定へ変更（`by` へ本 ADR を追記） | `superseded`（`by` 追記） |
| [ADR 0140](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md) | `accepted` | 無効入力非オープンと非 ASRC 即時読出（`I6`）を維持し、非稼働スキップを補強 | `accepted` 維持 |
| [ADR 0180](0180-buffer-size-switch-crackling-and-degraded-io.md) | `accepted-pending` | `set_block_frames`、ブロック長整合、`AttachedClient` 切替、`Status` マージを維持 | `accepted-pending` 維持 |
| [ADR 0182](0182-daemon-diagnostics-log-output.md) | `accepted-pending` | `実装すること / 3.` の `CaptureDiagnosticCounters` および `DiagnosticMetricsTracker` へ起動破棄 `INFO` 分離を `supplement` し、`不変条件 / I7` へ `inactive_capture_skips` 単独増加時の出力抑止を `supplement` | `superseded-pending` 予定 |
| [ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) | `accepted` | 稼働中スロットのクロスフェード、アンダーランフェード、および ASRC スルー制限を維持 | `accepted` 維持 |
| [ADR 0188](0188-macos-tap-buffer-metrics-and-output-ring-fade.md) | `accepted-pending` | `4. CaptureBlockPolicy` の `#[default]` を `MatchOutput` へ置換、および「実装しないこと」の `Settings -> Audio` 露出先送りを解除（`1.`〜`3.` は維持） | `superseded-pending` 予定 |
| [ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) | `proposed`（`main` では `accepted-pending`） | `実装すること / 3.` の `BufferOrSampleRateMismatch` 導出条件（実装コード `crates/voxid-gui/src/degraded.rs:747-755` の `is_buffer_or_rate_mismatch_text` がコード根拠であり ADR 本文には詳細未記載）における `capture_block_policy` 短周期警告の主画面露出を整理（`Details / Advanced` 収容原則と整合） | 実装時に調整（`supplement` または同仕様反映） |
| [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) | `proposed` | `Settings -> Audio` タブ（`UiTier::Diagnostics`）収容と常時表示 0 件増を厳守 | `proposed` 維持 |

## 実装しないこと

- 低レベル `SharedRing::read_frames`（`crates/voxid/src/backend/ring.rs:199-237`）および `ShmSlotRegion::read_frames_or_silence`（`crates/voxid/src/backend/shm.rs:194-227`）の空読み `xrun_count` 加算契約の変更（[ADR 0002](0002-virtual-audio-device-backend.md) 互換を維持するため）。
- `SharedRingHeader`（`crates/voxid/src/backend/ring.rs:16-32`）の `#[repr(C)]` メモリレイアウトおよび [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) の 70 バイト固定バイナリ `StatusResp` の変更。
- ユーザーのローカル `config.toml` や `profiles/` 内の既存ファイルに対する自動上書きマイグレーション（明示指定された `"decoupled128"` は尊重し、UI と警告で切替案内を行う）。
- 稼働中スロットで実際に発生したアンダーラン（`slot.has_streamed == true` 後の `read < n`）の隠蔽。

## 型とデータ構造

`crates/voxid/src/capture.rs`、`crates/voxid/src/diagnostics.rs`、`crates/voxid/src/config.rs`、および `crates/voxid/src/io.rs` の拡張は次のとおりである。

```rust
// crates/voxid/src/config.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureBlockPolicy {
    Decoupled128,
    #[default]
    MatchOutput,
}

// crates/voxid/src/capture.rs
pub struct CaptureSlotConfig {
    pub id: String,
    pub source_sample_rate_hz: u32,
    pub ring_capacity_frames: usize,
    pub asrc: AsrcConfig,
    pub enabled: bool,
    pub startup_fade: bool,
    pub prime_wait: bool,
    pub uses_capture_ring: bool, // default: true
}

// CaptureBridgePool に追加する制御ハンドルおよびメソッド:
//   pub fn enable_startup_gate(&self)
//   pub fn is_consumer_ready(&self) -> bool
//   pub fn slot_enabled_handle(&self, index: usize) -> Option<Arc<AtomicBool>>

// crates/voxid/src/diagnostics.rs
#[derive(Debug, Default)]
pub struct CaptureDiagnosticCounters {
    pub discard_events: AtomicU64,
    pub discard_frames: AtomicU64,
    pub startup_discard_events: AtomicU64,
    pub startup_discard_frames: AtomicU64,
    pub xruns: AtomicU64,
    pub inactive_skips: AtomicU64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoDiagnosticSnapshot {
    pub callbacks_processed: u64,
    pub input_xruns: u64,
    pub output_xruns: u64,
    pub capture_xruns: u64,
    pub capture_discard_events: u64,
    pub capture_discard_frames: u64,
    pub startup_capture_discard_events: u64,
    pub startup_capture_discard_frames: u64,
    pub inactive_capture_skips: u64,
    pub faulted_slots: u32,
    pub last_render_status: i32,
    pub clock_mode: IoClockMode,
}
```

GUI 側では、`crates/voxid-gui/src/app/views/settings.rs` に `SettingsTab::Audio` を追加（`#[default]` は引き続き `SettingsTab::Recording`）する。`crates/voxid-gui/src/state_actions.rs:16-199` の `StateAction` には `audio.capture_block_policy` を更新するバリアントが未定義であるため、`StateAction::SetCaptureBlockPolicy { policy: CaptureBlockPolicy }` を追加（`reduce_with_session` で `next.audio.capture_block_policy = policy` を適用し `validate_and_normalize` を通す）し、`Settings -> Audio` タブから `VoxidApp::dispatch_action` と `BridgeEffect::SaveConfigNow` 経由で更新できるようにする。

## 不変条件

- `I1`: `CaptureSlot` が `!uses_capture_ring` または `enabled_flag == false` の場合、`CaptureBridgePool::consume_slots` は該当スロットの `SharedRing::read_frames` を呼び出さず、`stereo_scratch[..n]` を `[0.0, 0.0]` とし、`ring.header().xrun_count` および `CaptureDiagnosticCounters::xruns` を増加させない。
- `I2`: `uses_capture_ring == true`、`enabled == true`、かつ `peer_alive == true` のスロットであっても、一度もフレーム供給を受けていない状態（`!has_streamed && !active && avail == 0`）では、`prime_wait` 期間内外を問わず `read_frames` を呼び出さず無音出力し、`CaptureDiagnosticCounters::xruns` を増加させない（`inactive_skips` のみを加算する）。また、`VirtualShmIo::pump_inputs` は `ShmSlotRegion` が `!peer_alive` または未書き込み（`write_pos == 0`）のとき `read_frames_or_silence` とプロデューサ書き込みを実行しない。
- `I3`: `CaptureBlockPolicy::default()`（および `capture_block_policy` 未指定 TOML）は `CaptureBlockPolicy::MatchOutput` であり、`capture_block_frames_for_policy(block_frames, MatchOutput)` は `block_frames.clamp(64, 4096)` を返す。一方、明示的に `Decoupled128` が指定された場合は `block_frames.clamp(1, 128)` と短周期警告（`actual_buffer_frames < block_frames` 時）を返す。
- `I4`: `CaptureBridgePool::enable_startup_gate()` が有効化されたプールに紐づく `CaptureProducer` は、`consume_slots` が最初に実行されて `consumer_ready` が `true` になるまで `push_stereo_frames` と `push_interleaved_frames` によるリング書き込みを行わず `0` を返す。`enable_startup_gate()` を呼ばない既定のプールでは `consumer_ready == true` である。
- `I5`: `DiagnosticMetricsTracker::evaluate` は、実 xrun（`d_input_xruns > 0 || d_output_xruns > 0 || d_capture_xruns > 0`）、定常破棄（`d_steady_discard_events > 0 || d_steady_discard_frames > 0`）、または `faulted_slots` 増加（`current.faulted_slots > prev.faulted_slots`）が発生した周期では `DiagLogLevel::Warn` を返し、それらの定常異常がなく起動直後のプライミング破棄（`d_startup_discard_events > 0 || d_startup_discard_frames > 0`）のみ（あるいは `clock_mode` や `last_render_status` の変化、または `faulted_slots` の減少のみ）が発生した周期では `DiagLogLevel::Info` を返し、`d_inactive_skips` のみが増え他のカウンタ差分および状態変化がない定常周期では `None` を返す。
- `I6`: `consume_slots`、`CaptureProducer` 書き込みゲート、および `VirtualShmIo::pump_inputs` の全経路でヒープ確保回数、ヒープ解放回数、およびブロッキングロック取得回数はすべて `0` 回であり、GUI への設定追加は `Settings -> Audio` 内のみとして常時表示 8 リージョン（[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)）の要素数を増やさない。

境界の入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `in-4`（`PhysicalDevice`, `enabled=false`）、`in-5`（`LoopAudio`, `enabled=true`）、`se-queue-1`（`SeQueue`, `enabled=true`）を含む `CaptureBridgePool` で 1,000 ブロック処理 | 全スロットの `xrun_count() == 0` かつ `CaptureDiagnosticCounters::xruns == 0` であり、空読みによる xrun 加算が一切起きない | `I1` |
| `enabled=true` の `PhysicalDevice` を無供給のまま `MAX_PRIME_WAIT_FRAMES` 超のブロック数処理し、途中からフレーム供給を開始してさらに途中から供給停止（アンダーラン）させる | 供給開始前は `xrun_count() == 0` かつ `inactive_skips > 0`、供給開始後の途切れ（`read < n`）のみ `xrun_count() > 0` として計上される | `I2` |
| `set_input_enabled(idx, false)` 後に 200 ブロック処理し、再度 `set_input_enabled(idx, true)` へ戻す | 無効化中は `xrun_count` が増えず無音出力となり、再有効化時は残留データが破棄され `has_streamed = false` から再プライミングされる | `I1, I2` |
| `VirtualShmIo::pump_inputs` に対し、`write_pos == 0` の未接続 SHM スロットと `write_pos > 0` の稼働中 SHM スロットを渡す | `write_pos == 0` のスロットは `ShmSlotRegion::xrun_count` を増やさず `CaptureProducer` へ無音注入しない | `I2` |
| `capture_block_policy` 未指定 TOML と `"decoupled128"` 明示 TOML を `buffer_frames = 512` で読み込む | 未指定は `MatchOutput`（要求 `512`、周期不一致警告なし）、`"decoupled128"` 明示時は `Decoupled128`（要求 `128`、短周期警告あり）になる | `I3` |
| `enable_startup_gate()` 有効プールで、初回 `consume_slots` 前に `push_stereo_frames`（`4096` フレーム）を複数回呼び、その後に `consume_slots` を呼ぶ | 初回 `consume_slots` 前の書き込みは `0` を返し `avail == 0` であり、`consume_slots` 到達後は `consumer_ready == true` となって以降正常書き込みでき `startup_discard_events == 0` になる | `I4` |
| 全フィールド `0` の初期スナップショットに続き、`IoDiagnosticSnapshot` へ順に (1) `startup_capture_discard_events = 1`、`capture_discard_events = 1`、`startup_capture_discard_frames = 128`、`capture_discard_frames = 128`、(2) 前回までの単調累積値を引き継ぎ `inactive_capture_skips = 174` のみを加算、(3) 前回までの単調累積値を引き継ぎ `capture_xruns = 1`、または総計側の `capture_discard_events = 2` および `capture_discard_frames = 256`（`startup_capture_discard_events = 1` および `startup_capture_discard_frames = 128` は据え置きで定常破棄 `1` 回加算）を渡す | 順に `Some((Info, ...))`、`None`、`Some((Warn, ...))` を返す | `I5` |
| 上記全処理経路を `CountingAllocator` 下で実行し、`Settings -> Audio` 描画時に常時表示 8 リージョン数を検査する | 確保および解放回数ともに `0` 回であり、常時表示 8 リージョンの要素数増加は `0` 件である | `I6` |

## 受けいれ条件

- `A1`: 無効スロット、内部生成ソース（`LoopAudio`, `OneShotAudio`, `SeQueue`）、および未供給アイドルスロットを混在させた決定論的テストで、非稼働スロットの空読みによる `capture_xruns` 加算が `0` 回になり、稼働中スロットの実アンダーランのみが `capture_xruns` に計上されること。
- `A2`: `VirtualShmIo::pump_inputs` が未書き込み（`write_pos == 0`）の SHM スロットに対して `ShmSlotRegion::xrun_count` 加算および無音注入を行わないことをテストで確認できること。
- `A3`: `CaptureBlockPolicy::default()` および未指定 TOML が `MatchOutput` になること、`"decoupled128"` 明示時の後方互換が維持されること、ならびに `Settings -> Audio` で `CaptureBlockPolicy` を切り替えられること（常時表示 8 リージョン 0 件増）。
- `A4`: `enable_startup_gate()` により出力開始前の過剰蓄積が抑止されること、および `DiagnosticMetricsTracker` が起動破棄のみを `INFO`、非稼働スキップのみを非出力（`None`）、実ドロップおよび定常破棄を `WARN` に分類することをテストで確認できること。
- `A5`: `CountingAllocator` テストで `consume_slots`、起動ゲート、および `VirtualShmIo::pump_inputs` のヒープ確保および解放が `0` 回であること、ならびに既存の `adr0002`, `adr0108`, `adr0112`, `adr0123`, `adr0140`, `adr0180`, `adr0182`, `adr0183`, `adr0188`（追従更新箇所を除く）テストが通過すること。
- `A6`: macOS 実機（`config.toml` に `in-3` のみ有効かつ `in-4..in-7` 無効、`se-queue-1` 有効、`buffer_frames = 512`、`capture_block_policy = "match_output"`）で `voxid` デーモンを起動し、`daemon.log` に定常時の `WARN metrics: ... delta_capture_xruns=870`、`WARN io: ... runs shorter cycle`、および起動 1 秒目の `WARN metrics: ... delta_discard_events=1` が出力されないことを人が確認できること。

## テスト設計

自動テストは `crates/voxid/tests/adr0203_capture_xrun_and_priming.rs`、`crates/voxid/tests/adr0203_realtime_alloc.rs`、および `crates/voxid-gui/tests/adr0203_settings_capture_policy.rs` に追加し、すべて `#[ignore]` なしで決定論的に実行する。

- `crates/voxid/tests/adr0203_capture_xrun_and_priming.rs`:
  - `adr0203_i1_a1_disabled_and_non_ring_inputs_never_increment_xruns`: `enabled = false`、`LoopAudio`、`OneShotAudio`、`SeQueue`、および動的 `set_input_enabled` 無効化を含む `CaptureBridgePool` で 1,000 ブロック処理し、`xrun_count() == 0` と `counters.xruns == 0` を検証する（`I1`, `A1`）。
  - `adr0203_i2_a1_unfed_idle_slot_separated_from_active_underrun`: 未供給スロットが `MAX_PRIME_WAIT_FRAMES` 超過後も `xrun_count() == 0` かつ `inactive_skips > 0` であり、フレーム供給開始後に発生させた実アンダーランのみが `xrun_count() > 0` になることを検証する（`I2`, `A1`）。
  - `adr0203_i2_a2_virtual_shm_skips_unfed_slot_without_xrun`: `ShmArena` の `write_pos == 0` スロットに対して `VirtualShmIo::pump_inputs` が `ShmSlotRegion::xrun_count` を増やさず `CaptureProducer` へ無音を流さないこと、`write_pos > 0` の供給済みスロットは正常に転送されることを検証する（`I2`, `A2`）。
  - `adr0203_i3_a3_match_output_default_policy_and_explicit_decoupled_compat`: 未指定 TOML が `MatchOutput`、`"decoupled128"` 明示 TOML が `Decoupled128` になること、`512` フレーム設定時の `capture_block_frames_for_policy` と短周期警告条件を検証する（`I3`, `A3`）。
  - `adr0203_i4_a4_startup_gate_prevents_pre_output_ring_overflow`: `enable_startup_gate()` 有効時の初回 `consume_slots` 前書き込み無視、初回 `consume_slots` 後の正常受付および `startup_discard_events == 0` を検証する（`I4`, `A4`）。
  - `adr0203_i5_a4_metrics_tracker_separates_startup_info_inactive_none_and_steady_warn`: `DiagnosticMetricsTracker::evaluate` の `Info`（起動破棄のみ）、`None`（`inactive_capture_skips` のみ）、および `Warn`（定常破棄および実 xrun）分岐を検証する（`I5`, `A4`）。
- `crates/voxid/tests/adr0203_realtime_alloc.rs`:
  - `adr0203_i6_a5_rt_xrun_isolation_and_startup_gate_zero_alloc`: `CountingAllocator` 下で `consume_slots`（非稼働スキップ、未供給スキップ、実アンダーラン）、起動ゲート開閉、および `VirtualShmIo::pump_inputs` の確保および解放 `0` 回を検証する（`I6`, `A5`）。
- `crates/voxid-gui/tests/adr0203_settings_capture_policy.rs`:
  - `adr0203_i3_i6_a3_settings_audio_tab_switches_capture_block_policy`: `Settings -> Audio` タブで `CaptureBlockPolicy` を切り替えられること、および常時表示 8 リージョンの要素数が増加しないことを検証する（`I3`, `I6`, `A3`）。
- 既存追従テストの更新（実装 PR 時）:
  - `crates/voxid/tests/adr0108_latency_and_dsp_opt.rs:357-365` の `adr0108_a3_audio_graph_latency_and_asrc_buffer_frames_reflected` は `VoxidConfig::default()` 前提で `asrc_buffer_frames == 128` を検証しているため、明示的に `cfg_vc.audio.capture_block_policy = CaptureBlockPolicy::Decoupled128` を指定する形へ更新する。
  - `crates/voxid/tests/adr0112_asrc_cap_and_vc_burst.rs:228-236` の `adr0112_i1_i2_a1_asrc_config_caps_target_fill_frames_at_256` は `make_non_direct_config(512)`（`VoxidConfig::default()` 由来）前提で `asrc_buffer_frames == 128` を検証しているため、明示的に `cfg.audio.capture_block_policy = CaptureBlockPolicy::Decoupled128` を指定する形へ更新する。
  - `crates/voxid/tests/adr0123_buf512_crackling_and_low_latency.rs` の `adr0123_i3_capture_block_decoupled_to_128_at_buf_512` は明示的に `capture_block_policy = Decoupled128` を指定する形へ更新する。
  - `crates/voxid/tests/adr0188_tap_metrics_and_capture_policy.rs` の `adr0188_i4_a4_capture_block_policy_toml_compat_and_match_output_asrc` は未指定 TOML が `MatchOutput`、`"decoupled128"` 明示で `Decoupled128` になるよう更新する。
  - `crates/voxid/tests/adr0182_diagnostics_log.rs` の `IoDiagnosticSnapshot` リテラル初期化に `..Default::default()` を補う。

実機受けいれ条件 `A6` は、以下の手順で人が検証する。

1. 本 ADR の実装を含むバイナリをビルドし、`config.toml` で `capture_block_policy = "match_output"`（または未指定）として `voxid` デーモンを起動する。
2. `voxid daemon logs --follow` で起動直後と 10 秒間のログを確認し、`WARN io: ... runs shorter cycle`、起動 1 秒目の `WARN metrics: ... delta_discard_events=1`、および定常時の `WARN metrics: ... delta_capture_xruns=870` が出力されないことを確認する。
3. `in-3` でシステム音声再生中に意図的なドロップ（または実デバイス切断テスト）のみが `WARN` に記録され、定常無障害時はメトリクスログが静穏に保たれることを確認する。

## トレードオフ

非供給スロット（`!has_streamed && !active && avail == 0`）の `xrun_count` 加算を抑止すると、仮に OS キャプチャストリームが開通成功したにもかかわらず OS 側からコールバックが 1 回も発火しないサイレント障害が起きた場合、`capture_xruns` の増加だけでは即座に見えなくなる。
ただし、実デバイス未接続や権限拒否の開通失敗は既に `faulted_slots` と `FaultedDeviceEntry`（[ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md)）で検知されており、全無効および未供給スロットの毎秒 870 回というノイズによって稼働中入力の実ドロップアウトが完全に埋もれる現状の方が実運用上の損失が大きい。
必要であれば将来の別 ADR で「ストリーム開通済みかつ 1 秒以上 `has_streamed == false`」を非 RT 側で診断表示する拡張を行える。

また、`CaptureBlockPolicy` の既定値を `MatchOutput` へ変更すると、`buffer_frames = 512` における非ダイレクト入力の ASRC 目標バッファ遅延は `128` フレーム（`2.67 ms`）から `512` フレーム（`10.67 ms`）へ `8.0 ms` 増加する。
しかし、実機ログで確認されたとおり `Decoupled128` では Process Tap が実際に `128` フレームで走り出力と 4 倍の周期ミスマッチと短周期警告を起こすため、途切れ防止と I/O サイクル安定性を優先する安全側を既定とし、超低遅延が必要な環境だけが `Settings -> Audio` または `config.toml` で `decoupled128` を明示選択できる設計が合理的である。

さらに、起動ゲート（`consumer_ready`）は出力コールバック開始までの最初の数十ミリ秒間の入力を捨てるため、起動直後の先頭 1 回だけ無音立ち上がり（既存の `prime_fade` と整合）となるが、起動時の不自然な `1536`〜`7552` フレーム一括破棄と波形不連続を完全に抑止できる利点が上回る。

## 参考文献

- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0025: 異種クロック入力間の適応型サンプルレート追従 (ASRC) と最小リング充填量の維持](0025-adaptive-asrc-for-async-inputs.md)
- [ADR 0123: Buf = 512 音切れ修正および 16 ms 以下低遅延モード](0123-fix-buf-512-crackling-and-low-latency.md)
- [ADR 0140: 無効入力の非オープン化、FullDuplex 異レート修正、低遅延 VC 配線、および ADR 0134 と既存音声不変条件の整合](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)
- [ADR 0166: バイナリ IPC フレーミングと差分ライブコミットの導入](0166-binary-ipc-and-live-diff-commit.md)
- [ADR 0180: バッファサイズ切替時のノイズ発生、`DEGRADED` 誤表示、および遅延指標ゼロ化の修正](0180-buffer-size-switch-crackling-and-degraded-io.md)
- [ADR 0182: 常駐デーモンの診断ログ出力、ローテーション、および参照コマンド](0182-daemon-diagnostics-log-output.md)
- [ADR 0183: キャプチャリング境界クロスフェードおよび ASRC バースト平滑化](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md)
- [ADR 0188: macOS Process Tap バッファ指標観測、二重設定整理、および追加出力リングフェード](0188-macos-tap-buffer-metrics-and-output-ring-fade.md)
- [ADR 0197: 非 IT ユーザー向けの DEGRADED 診断表示とワンクリック復旧アクションおよびトップバー発見性改善](0197-human-readable-degraded-diagnosis-and-recovery-actions.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
