# ADR 0188: macOS Process Tap バッファ指標観測、二重設定整理、および追加出力リングフェード

Status: superseded-pending {"changes":[{"part":"4. CaptureBlockPolicy（#[default] を MatchOutput へ変更）および実装しないこと（Settings -> Audio 露出先送り解除）","by":["docs/adr/0203-capture-xrun-isolation-block-policy-and-startup-priming.md"],"kind":"replace"},{"part":"macOS MatchOutput の入力ブロック長と ASRC 目標","by":["docs/adr/0285-match-macos-capture-to-physical-output-period.md"],"kind":"replace"}],"depends":["docs/adr/0002-virtual-audio-device-backend.md","docs/adr/0013-physical-device-app-and-system-audio-capture.md","docs/adr/0022-callback-driven-low-latency-audio-io.md","docs/adr/0023-hardware-buffer-size-and-latency-metrics.md","docs/adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md","docs/adr/0123-fix-buf-512-crackling-and-low-latency.md","docs/adr/0134-startup-master-and-bus-fade-in-ramp.md","docs/adr/0180-buffer-size-switch-crackling-and-degraded-io.md"]}

## 文脈

2026 年 12 月 19 日の実機調査（[YouTube 再生停止とプチノイズの実機調査記録](../research/2026-12-19-youtube-stall-and-pop-noise-investigation.md)）では、macOS 実機で稼働中の `voxid`（`48,000 Hz`、`buffer_frames = 512`）に対し、`io_cycle_budget = 3,354,166 ns`（約 `3.35 ms`）の I/O サイクル予算と `HAL_client_IO_duration = 3,703,916` から `3,709,791 ns` の予算超過、ならびに時折のプチノイズが観測された。
このうち、ログ消失は [ADR 0182](0182-daemon-diagnostics-log-output.md)（提案中）、キャプチャリングの無フェード破棄や ASRC 過渡挙動は [ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md)（提案中）、Windows と Linux の RT スケジューリングは [ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md)（提案中）でそれぞれ対象化された。

しかし、macOS のオーディオ I/O 層には上記 ADR および [ADR 0173](0173-daemon-realtime-audio-io-startup.md)、[ADR 0176](0176-daemon-event-driven-ipc-wait.md)、[ADR 0180](0180-buffer-size-switch-crackling-and-degraded-io.md)、[ADR 0181](0181-gui-view-switch-cpu-optimization.md) のいずれにも含まれない 4 つの残課題が残っている。
第一に、`MacOsProcessTapStream::open_tap_in_pool` が集約デバイスへ設定したバッファ長と遅延指標を破棄しているため、実機で `128` と `512` のどちらが採用されたかを観測できない。
第二に、`MacOsDirectOutputDriver` と `MacOsFullDuplexStream` が同一の `dev_id` に対して `configure_device_buffer_and_query_metrics` を二重に呼び出している。
第三に、追加物理出力用の `PrimedOutputRingReader::read_interleaved`（[ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) で対象外と明示）がアンダーラン時に無フェードでゼロ埋めしている。
第四に、[ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) `I3` の `DEFAULT_CAPTURE_BLOCK_FRAMES = 128` クランプと出力 `512` 要求の間で、低遅延維持を優先するか出力周期整合を許可するかの方針と観測が定まっていない。

そのため、本 ADR では Process Tap と入力ストリームの実測バッファ指標の保持および警告記録、同一 `dev_id` への二重バッファ書き込み解消、追加物理出力リングのクリックレスなフェードアウトと復帰フェードイン、ならびに既定 `128` クランプを維持しつつ設定条件付きで出力整合を選べる RT セーフな構成を定める。

## 調査した事項

`main`（`dc08c2a`）の実コードを確認し、以下の事実を裏取りした。

### 1. `MacOsProcessTapStream` と `MacOsInputStream` におけるバッファ指標の破棄と `0` 固定

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2654-L2656) の `MacOsProcessTapStream::open_tap_in_pool` は、`requested_buffer_frames` が `Some(frames)` のとき `let _ = configure_device_buffer_and_query_metrics(agg_device_id, frames, true);` を実行して戻り値を破棄している。
さらに、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2405-L2411) の `MacOsProcessTapStream` 構造体自体が `DeviceLatencyMetrics` フィールドを持たない。
同様に [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1129-L1160) の `MacOsInputStream` も `device_latency_frames: u32` のみを保持し、`configure_device_buffer_and_query_metrics` が返す `actual_buffer_frames` と `safety_offset_frames` を捨てている。

加えて、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2689-L2698) の `MacOsCaptureStream::device_latency_frames` は `Self::AuHal(s)` だけ `s.device_latency_frames` を返し、`Self::ProcessTap(_)` を無条件に `0` として返している。
その結果、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1571-L1576)、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1608-L1612)、および [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1733-L1747) で集計される `input_device_latency_frames` には Process Tap 集約デバイスの遅延が反映されず、集約デバイスの `actual_buffer_frames` を取得する経路も存在しない。

### 2. 同一 `dev_id` に対する `configure_device_buffer_and_query_metrics` 二重呼び出し

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L878-L926) の `configure_device_buffer_and_query_metrics` は、第 3 引数 `is_input` の値にかかわらず [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L893) で `set_device_buffer_frame_size(dev_id, requested)` を実行する。
`set_device_buffer_frame_size`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L844-L872)）は `K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL` に対して `AudioObjectSetPropertyData` で `K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE` を書き込む。

それにもかかわらず、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1661-L1665) の `MacOsDirectOutputDriver::open_recoverable` と [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2010-L2014) の `MacOsFullDuplexStream::open_recoverable` は、同じ `dev_id` に対して `is_input = false` と `is_input = true` で 2 回連続して `configure_device_buffer_and_query_metrics` を呼び出している。
さらに、`MacOsDirectOutputDriver::open_recoverable` は [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1672) で入力バス（要素 1）を無効化しており、しかも呼び出し元の [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1611) が `lm.input_device_latency_frames = extra_in_latency_frames;` で上書きするため、2 回目の入力問い合わせ自体が不要である。
なお、[ADR 0180](0180-buffer-size-switch-crackling-and-degraded-io.md) はこの二重呼び出しを副次的な確認事項として記録し、スコープ外に残していた。

### 3. `PrimedOutputRingReader::read_interleaved` の無フェードゼロ埋め

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1263-L1326) の `PrimedOutputRingReader` は、[ADR 0134](0134-startup-master-and-bus-fade-in-ramp.md) によって追加された初回プライミング待機と 10 ms の `prime_fade` を持つ。
しかし、`self.primed == true` に遷移した後の `read_interleaved`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1307-L1311)）は、`read_frames = self.ring.as_view().read_frames(dst)` の戻り値が不足したとき `dst[read_samples..].fill(0.0)` で即座にゼロ埋めしている。

追加物理出力（`MacOsOutputStream`）はマスター出力とは別クロックのハードウェア（例として USB DAC や別出力デバイス）へ接続される場合があり、クロックドリフトや CPU 負荷によるアンダーラン時には信号から `0.0` への段差および復帰時の `0.0` から信号への段差によってプチノイズが生じる。
この箇所は [ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) の「実装しないこと」で明確に対象外とされていた。
一方で、[crates/voxid/tests/adr0134_click_free_fades.rs](../../crates/voxid/tests/adr0134_click_free_fades.rs#L503-L539) は `PrimedOutputRingReader` の初回プライミング待機と 10 ms `prime_fade`（480 サンプル到達）を検証しており、この既存契約は維持する必要がある。

### 4. `SystemAudio` の `128` クランプと出力 `512` 構成の境界

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L110-L115) は `DEFAULT_CAPTURE_BLOCK_FRAMES = 128` と `capture_block_frames` を定義し、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L122)、[L1224](../../crates/voxid/src/io.rs#L1224)、[L1523](../../crates/voxid/src/io.rs#L1523)、および [L1708](../../crates/voxid/src/io.rs#L1708) で非ダイレクト入力の要求バッファ長と ASRC 入力ブロック長を `1..=128` に固定している。
また、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1486-L1524) では `DirectCallbackProcessor::from_plan` が `CaptureBridgePool` と `CaptureSlotConfig` を構築した後に `open_macos_capture_stream` が呼ばれるため、ストリーム開通時に OS が返した実バッファ長は `AsrcConfig` にも `IoDriverStats` にも反映されない。
加えて、[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L68-L96) の `AsrcConfig::for_io_block_frames` は `target_fill_frames` を `DEFAULT_MAX_TARGET_FILL_FRAMES = 256`（[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L27)）で上限キャップしているため、仮に `512` フレームの入力コールバックが来た場合に `for_io_block_frames` のままでは目標滞留量 `256 < 512` となってアンダーランを起こす。

なお、実機調査で観測された `io_cycle_budget = 3,354,166 ns` が `voxid` の Process Tap（`128` 要求）に直接由来するか、他のオーディオプロセスや集約デバイスの制約に由来するか、また Process Tap 集約デバイスが実際に `128` と `512` のどちらを適用したかは、現行コードが戻り値を破棄しているため未確認である。

## 案の比較

`SystemAudio` を含む非ダイレクト入力の `DEFAULT_CAPTURE_BLOCK_FRAMES = 128` クランプ（[ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) `I3`）と出力 `512` 要求時の不整合への対処について、3 つの案を比較した。

| 比較観点 | 案 A: 常に出力 `block_frames` へ統一（`128` クランプ廃止） | 案 B: `128` 維持＋観測のみ | 案 C: 既定 `128` 維持＋観測＋条件付き `MatchOutput` 選択（採用） |
| --- | --- | --- | --- |
| [ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) `I3` 互換 | 破壊する（`Buf = 512` で `target_fill_frames = 128` が崩れる） | 維持する | 既定設定（`Decoupled128`）で完全に維持する |
| ASRC 遅延（`Buf = 512` 時） | 常時 `10.67 ms` 相当へ悪化する | `2.67 ms` を維持する | 既定は `2.67 ms`、高負荷対策の `MatchOutput` 選択時のみ `10.67 ms` |
| `io_cycle_budget` 短縮への対処 | 全環境で一律に `512` 化する | 実機観測はできるが `128` による短周期化を回避する手段が無い | 実機観測値と不一致警告を出した上で、必要時に設定で `512` へ整合できる |
| RT 安全性 | 問題なし | 問題なし | 起動時および設定再構築時のみ構成し、RT コールバックは非変更 |

[ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) `I3` の低遅延契約を守りつつ、実機で短周期 `io_cycle_budget` が問題となった利用者にも安全な逃げ道を提供するため、本 ADR では **案 C** を採用する。

## 実装すること

本 ADR では、RT コールバック内のゼロアロケーションとロックフリー制約を維持したまま、次の 4 点を実装する。

### 1. 読み取り専用デバイス指標問い合わせと二重呼び出し解消

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L878-L926) において、プロパティ書き込みを伴わない読み取り専用の補助関数 `query_device_latency_for_scope(dev_id: AudioObjectID, is_input: bool) -> (u32, u32)` と `query_device_buffer_and_latency_metrics(dev_id: AudioObjectID, is_input: bool) -> DeviceLatencyMetrics` を切り出す。
`configure_device_buffer_and_query_metrics` は `set_device_buffer_frame_size` を 1 回だけ実行した後に `query_device_latency_for_scope` を呼ぶ形に整理する。

`MacOsDirectOutputDriver::open_recoverable`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1661-L1665)）は、`configure_device_buffer_and_query_metrics(dev_id, requested_buffer_frames, false)` の 1 回だけを呼び出し、出力無効バスに対する `is_input = true` 呼び出しを削除する。

一方、`MacOsFullDuplexStream::open_recoverable`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2010-L2014)）は、出力側で `configure_device_buffer_and_query_metrics(dev_id, requested_buffer_frames, false)` を 1 回だけ呼び出し、入力側の遅延は `query_device_latency_for_scope(dev_id, true).0` で読み取り専用に取得して `latency_metrics.input_device_latency_frames` へ格納する。

この全二重構成で「同一 `dev_id` に対しバッファサイズ設定が最大 1 回しか走らないこと」を単体テストで決定論的に検証するため、`io_macos.rs` 内に純粋構成ヘルパ `fn configure_full_duplex_metrics_with<F, G>(dev_id: AudioObjectID, requested_frames: u32, mut configure_output: F, mut query_input_latency: G) -> DeviceLatencyMetrics`（`F: FnMut(AudioObjectID, u32, bool) -> DeviceLatencyMetrics`、`G: FnMut(AudioObjectID, bool) -> (u32, u32)`）を定義する。`configure_full_duplex_metrics_with` は `configure_output(dev_id, requested_frames, false)` の戻り値に `query_input_latency(dev_id, true).0` を `input_device_latency_frames` として設定して返し、`MacOsFullDuplexStream::open_recoverable` は実関数 `configure_device_buffer_and_query_metrics` と `query_device_latency_for_scope` を渡して呼び出す。

### 2. Process Tap と入力ストリームのバッファ指標保持および不整合観測

`MacOsProcessTapStream`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2405-L2411)）および `MacOsInputStream`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1129-L1133)）に `latency_metrics: DeviceLatencyMetrics` と `requested_buffer_frames: Option<u32>` フィールドを追加する。`MacOsProcessTapStream::open_tap_in_pool`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2522-L2662)）の戻り値を `Result<(AudioObjectID, AudioObjectID, DeviceLatencyMetrics), EngineError>` へ変更し、`requested_buffer_frames` が `Some(frames)` のときは `configure_device_buffer_and_query_metrics(agg_device_id, frames, true)` の戻り値、`None` のときは `query_device_buffer_and_latency_metrics(agg_device_id, true)` の戻り値を返して、呼び出し元の `MacOsProcessTapStream::open_tap`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2448-L2520)）が `latency_metrics` と `requested_buffer_frames` を構造体へ格納する。同様に `MacOsInputStream::open` でも `Some(frames)` 時は `configure_device_buffer_and_query_metrics`、`None` 時は `query_device_buffer_and_latency_metrics` の結果を `latency_metrics` へ保持し、`device_latency_frames` にも同じ遅延値を設定する。

あわせて、`MacOsCaptureStream`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2684-L2698)）に `pub const fn latency_metrics(&self) -> DeviceLatencyMetrics` と `pub const fn actual_buffer_frames(&self) -> u32` を追加し、`Self::AuHal(s)` と `Self::ProcessTap(s)` の双方から `s.latency_metrics`（およびその `actual_buffer_frames`）を返すようにする。`MacOsCaptureStream::device_latency_frames(&self)` も `Self::ProcessTap(s)` で `0` を返さず、`s.latency_metrics.device_latency_frames` を返すように変更する。

`PlatformAudioIoDriver`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1066-L1088)）には `capture_block_policy: CaptureBlockPolicy`、`capture_stream_metrics: Vec<CaptureStreamLatencyReport>`、および公開参照メソッド `pub fn capture_stream_metrics(&self) -> &[CaptureStreamLatencyReport]` と `pub fn capture_actual_buffer_frames(&self) -> u32`（稼働中キャプチャストリームの `actual_buffer_frames` 最大値、該当なし時は `0`）を追加する。`PlatformAudioIoDriver::new`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1094-L1120)）は `capture_block_policy` を既定値 `CaptureBlockPolicy::Decoupled128`（`CaptureBlockPolicy::default()`）、`capture_stream_metrics` を空の `Vec::new()` で初期化する。なお、既存の `IoDriverStats` および [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) のバイナリ IPC `StatusResp` レイアウトは変更しない。

非 RT 制御スレッド経路では、起動時と入力切替時、および停止時に `capture_block_policy` と `capture_stream_metrics` を同期・更新する。具体的には、`start_with_config_recoverable`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1455-L1577)）と `start_timer_fallback_inner`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1672-L1739)）の冒頭で `self.capture_block_policy = config.audio.capture_block_policy` を同期し、`self.capture_stream_metrics.clear()` の上で各オープン済みキャプチャストリームの `CaptureStreamLatencyReport` を格納する（キャプチャストリーム開設の要求サイズも `capture_block_frames_for_policy(n, self.capture_block_policy) as u32` へ統一する）。動的な `set_input_enabled`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1205-L1282)）では、`enabled == false` でストリームを閉じた際に `inp.id` に対応するエントリを `self.capture_stream_metrics` から削除し、`enabled == true` で新規開設した際に `CaptureStreamLatencyReport` を追加・更新する。また、`stop`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1857-L1873)）では `self.capture_stream_metrics.clear()` を実行して停止後の古い指標残存を防ぐ。

上記の起動および `set_input_enabled` による `CaptureStreamLatencyReport` 格納時には、次の条件を評価して非致命の診断メッセージを `self.warnings` へ記録する。なお、本 ADR における診断出力の完了条件は `self.warnings` への格納（および `take_warnings()` で取得できること）までとし、提案中の [ADR 0182](0182-daemon-diagnostics-log-output.md) による診断ログ回収は本 ADR の完了条件に含めない。

1. `actual_buffer_frames != requested_buffer_frames` となった場合、OS ドライバが要求サイズを丸めまたは上書きしたことを通知する。警告メッセージには入力 ID（`inp.id`）、`requested_buffer_frames`、および `actual_buffer_frames` を必須トークンとして含める。
2. `self.capture_block_policy == CaptureBlockPolicy::Decoupled128 && actual_buffer_frames > 0 && actual_buffer_frames < self.block_frames as u32` となった場合、入力側が主出力バッファ長より短いブロック周期で動作していることを通知する。警告メッセージには入力 ID（`inp.id`）、`actual_buffer_frames`、`block_frames`、および `capture_block_policy = "match_output"` を必須トークンとして含める（既に `MatchOutput` を選択中の環境では条件 1 の不一致通知のみを行い、本条件は発火させない）。

### 3. `PrimedOutputRingReader::read_interleaved` のアンダーランフェードと復帰フェード

[crates/voxid/src/engine/smoothing.rs](../../crates/voxid/src/engine/smoothing.rs) に定数 `pub const RING_BOUNDARY_FADE_MS: f32 = 3.0;` と関数 `pub fn ring_boundary_fade_frames_for_rate(sample_rate_hz: u32) -> usize`（`((sample_rate_hz as f32) * RING_BOUNDARY_FADE_MS / 1000.0).round().max(1.0) as usize`、`48,000 Hz` で `144` フレーム、`0 Hz` で `1` フレーム）を追加する。

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1263-L1326) の `PrimedOutputRingReader` には、固定サイズの状態フィールド `fade_frames: usize`、`last_output_frame: StereoFrame`、`in_underrun: bool`、`underrun_fade_out_pos: usize`、`underrun_anchor: StereoFrame`、`in_recovery: bool`、`recovery_fade_in_pos: usize`、および `recovery_anchor: StereoFrame` を追加する。`PrimedOutputRingReader::new` は `fade_frames = ring_boundary_fade_frames_for_rate(SAMPLE_RATE_HZ)`（`144`）を設定し、ヒープ確保なしで初期化する。

一方で、`SharedRing::read_frames`（[crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L199-L237)）の契約と振る舞いは変更せず、[ADR 0002](0002-virtual-audio-device-backend.md) テスト互換を保つ。

`PrimedOutputRingReader::read_interleaved` は、既存の `!self.primed` 待機分岐（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1290-L1305)）を維持した上で、`self.primed == true` のときに次のように動作する。

1. `frames = dst.len() / 2` とし、`frames` の値にかかわらず余剰末尾サンプルを無音化するため `dst[frames * 2..].fill(0.0)` を実行し、`frames == 0` ならそのまま戻る。
2. `read_frames = self.ring.as_view().read_frames(&mut dst[..frames * 2])` を実行する。
3. 読み出せた先頭区間 `0..read_frames` では、`read_frames > 0 && self.in_underrun` を満たす場合にのみ `self.in_underrun = false`、`self.underrun_fade_out_pos = 0`、`self.in_recovery = true`、`self.recovery_fade_in_pos = 0`、および `self.recovery_anchor = self.last_output_frame` へ遷移する。
4. `0..read_frames` の各フレーム `f` について、まず `raw = [dst[f * 2], dst[f * 2 + 1]]` へ `prime_fade` ゲインを乗算して `primed_raw` を求める。`!self.prime_fade.is_settled()` の間は、先に `self.prime_fade.current` を取得して乗算し、その後に `self.prime_fade.next_sample()` を進める（`self.prime_fade.is_settled()` 時はゲイン `1.0` を用い、初回プライミング完了直後の `out_samples[0] == 0.0` を維持する）。
5. 続いて `self.in_recovery == true` の間は、`pos = self.recovery_fade_in_pos`、`t_in = (pos as f32) / (self.fade_frames.max(1) as f32)`、および半余弦重み `w_in = 0.5 * (1.0 - cos(pi * t_in))` を用いて `out = recovery_anchor * (1.0 - w_in) + primed_raw * w_in` を算出し（`prime_fade` を `recovery_anchor` へ二重掛けしない）、`self.recovery_fade_in_pos += 1` として `pos + 1 >= self.fade_frames` で `self.in_recovery = false` かつ `self.recovery_fade_in_pos = 0` へ戻す（`!self.in_recovery` 時は `out = primed_raw`）。この最終フレーム `out` を `dst[f * 2..f * 2 + 2]` へ書き込み、`self.last_output_frame = out` を更新する。
6. 続く不足区間 `read_frames..frames`（`read_frames < frames`）では、`!self.in_underrun` なら `self.in_underrun = true`、`self.underrun_fade_out_pos = 0`、`self.underrun_anchor = self.last_output_frame`、`self.in_recovery = false`、`self.recovery_fade_in_pos = 0` を設定する。
7. 不足区間の各フレームでは、`prime_fade` を出力へ乗算せず、`!self.prime_fade.is_settled()` の間だけ `self.prime_fade.next_sample()` を進めて立ち上がり時間を同期する。出力は `pos < self.fade_frames` の間 `env = 0.5 * (1.0 + cos(pi * ((pos + 1) as f32) / (self.fade_frames.max(1) as f32)))` による `underrun_anchor * env`、`pos >= self.fade_frames` では厳密な `[0.0, 0.0]` を書き込み、同様に `self.last_output_frame` を更新する。

### 4. 設定条件付きの `CaptureBlockPolicy` と ASRC 整合

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1395-L1408) の `AudioSettings` に `#[serde(default)] pub capture_block_policy: CaptureBlockPolicy` を追加する。
`CaptureBlockPolicy` は `Decoupled128`（`#[default]`）と `MatchOutput` の 2 バリアントとする。
`#[serde(default)]` により、既存の `config.toml` は変更なしで `Decoupled128` として読み込まれ、[ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) `I3` の挙動を完全に保つ。

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L110-L144) では、`capture_block_frames_for_policy(block_frames: usize, policy: CaptureBlockPolicy) -> usize` を導入する。
既存の `capture_block_frames(block_frames)` は `CaptureBlockPolicy::Decoupled128` として `block_frames.clamp(1, DEFAULT_CAPTURE_BLOCK_FRAMES)` を返す互換ラッパとして残す。
一方、`CaptureBlockPolicy::MatchOutput` では `block_frames.clamp(MIN_BUFFER_FRAMES as usize, MAX_BUFFER_FRAMES as usize)` を返し、出力の `block_frames` と同じサイズを非ダイレクト入力ストリームへ要求する。

[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L68-L96) には、`AsrcConfig::for_io_block_frames` と並べて `AsrcConfig::for_matched_io_block_frames(input_block_frames: usize, output_block_frames: usize, ring_capacity_frames: usize) -> Self` を追加する。`for_matched_io_block_frames` は `in_block = input_block_frames.max(1)` と `out_block = output_block_frames.max(in_block)` を取り、`DEFAULT_MAX_TARGET_FILL_FRAMES`（`256`）による上限キャップを掛けずに `target_fill_frames = in_block.clamp(1, max_target)`（`ring_capacity_frames >= 2 * input_block_frames` で `target_fill_frames >= input_block_frames`、`Buf = 512` かつ `ring_capacity = 8192` 時は `512` フレーム）とし、`high_watermark_frames` は `for_io_block_frames` と同じく `target_fill_frames + out_block + in_block * 2` 以上かつ `burst_margin` 以上へ、`sawtooth_offset_frames` は `out_block.saturating_sub(in_block) / 2`（`in_block == out_block` 時は `0`）へ設定する。

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L117-L144) では、`fn build_asrc_slot_configs_for_policy(config: &VoxidConfig, block_frames: usize, enable_fades: bool, policy: CaptureBlockPolicy) -> Vec<CaptureSlotConfig>` を追加し、既存の `build_asrc_slot_configs(config: &VoxidConfig, block_frames: usize, enable_fades: bool) -> Vec<CaptureSlotConfig>` は `build_asrc_slot_configs_for_policy(config, block_frames, enable_fades, config.audio.capture_block_policy)` へ委譲する。`build_asrc_slot_configs_for_policy` は、`Decoupled128` で既存の `AsrcConfig::for_io_block_frames` を、`MatchOutput` で `AsrcConfig::for_matched_io_block_frames` を呼び出す。

設定変更時の再構築について、`EngineReconciler::requires_stream_rebuild`（[crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs#L286)）は既に `committed.audio != desired.audio` を比較しているため、`capture_block_policy` の変更時は自動的にストリーム再構築が走る。なお、本 ADR の採択時には [ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) のステータスを `superseded-pending`（`kind: "supplement"`）へ更新する方針とする（ただし `ADR 0123` は既に `Status: accepted` であるため、`adr-guard` が `accepted -> superseded-pending` 遷移を拒否する場合は `Status: superseded [{"part":"I3（非ダイレクト入力 128 クランプおよび ASRC 整合）","by":["docs/adr/0188-macos-tap-buffer-metrics-and-output-ring-fade.md"],"kind":"supplement","note":"ADR 0188 実装待ち"}]` または実装完了時の `superseded` 更新を用いる）。

## 実装しないこと

以下の項目は本 ADR の対象外とする。

- [ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) `I3` の既定値（`CaptureBlockPolicy::Decoupled128` における `128` クランプ）の廃止（実機での `actual_buffer_frames` 測定結果が揃う前に既定遅延を悪化させないため対象外とする）。
- [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) のバイナリ IPC `StatusResp` レイアウトや `IoDriverStats` フィールドの変更（ワイヤ形式互換を保つため対象外とする）。
- `SharedRing::read_frames`（[crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L199-L237)）自体のフェード実装（低レベル SPSC 契約である [ADR 0002](0002-virtual-audio-device-backend.md) を守るため変更しない）。
- `capture_block_policy` 切り替え用の新しい GUI コントロール追加（まずは `config.toml` 設定と診断警告の整備に限定し、UI 露出は実機検証後に別 ADR で判断する）。
- 実機切り分け記録の未カバー要素のうち、別の構成要素に属する以下の課題（いずれも本 ADR では扱わず、該当する別 ADR またはメンテナンス PR で扱う）。
  - ネットワークおよび YouTube スピナー関連（`en0` と `en1` の二重接続、Chrome QUIC、UDP ドロップ、`Stats for nerds` 採取）はネットワーク環境切り分けであり、`voxid` コード変更対象外とする。
  - [2026-12-19 コードベース監査記録](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md) に残る I/O ドライバの 32 チャンネル上限と `set_output_enabled` / `set_input_enabled` エラー復帰不備、サイドチェインダッキング検出位置の非対称性、`CGDataProviderCreateWithData` 解放コールバック欠如、およびセキュリティ中低項目（`backend/shm.rs` の `umask(0)` と `O_NOFOLLOW`、`engine/ipc.rs` の行長制限、`Arc::into_raw` リーク、`osascript` / `zenity` の `PATH` 依存）は主題が異なるため別 ADR で扱う。
  - [仕様書](../specifications.md#L139) に残存するファイルバックド共有メモリ記述の整理と `superseded` 済み [ADR 0069](0069-voice-profile-moe-preset.md) および [ADR 0082](0082-top-bar-buf-and-show-voice-layout.md) 参照、ならびにロードマップの未反映項目は、仕様書および文書メンテナンス PR で是正する。

## 型とデータ構造

`crates/voxid/src/config.rs` の `AudioSettings` に `CaptureBlockPolicy` を追加し、`#[serde(default)]` で後方互換を保つ。

```rust
/// Policy for non-direct capture callback block size relative to output `buffer_frames` (ADR 0188).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureBlockPolicy {
    /// Decouple non-direct capture requests to `<= 128` frames (ADR 0123 I3).
    #[default]
    Decoupled128,
    /// Request the same block size as `AudioSettings::buffer_frames` and scale ASRC target fill.
    MatchOutput,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AudioSettings {
    pub sample_rate: u32,
    pub buffer_frames: u32,
    #[serde(default)]
    pub capture_block_policy: CaptureBlockPolicy,
}

impl Default for AudioSettings {
    fn default() -> Self {
        AudioSettings {
            sample_rate: 48_000,
            buffer_frames: 256,
            capture_block_policy: CaptureBlockPolicy::default(),
        }
    }
}
```

`crates/voxid/src/io.rs` に、稼働中キャプチャストリームの実測バッファ指標を保持する構造体を追加する。

```rust
/// Observed hardware buffer and latency metrics for an open OS capture stream (ADR 0188).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureStreamLatencyReport {
    pub input_id: String,
    pub source_kind: InputSourceKind,
    pub requested_buffer_frames: u32,
    pub latency_metrics: DeviceLatencyMetrics,
}
```

`crates/voxid/src/io_macos.rs` の `PrimedOutputRingReader`、`MacOsInputStream`、`MacOsProcessTapStream`、および `MacOsCaptureStream` の拡張は次のとおりである（`MacOsCaptureStream` は `AuHal` と `ProcessTap` の双方から `latency_metrics`・`actual_buffer_frames`・`device_latency_frames` を返す）。

```rust
pub struct PrimedOutputRingReader {
    ring: Arc<OwnedSharedRing>,
    primed: bool,
    prime_waited_frames: usize,
    prime_fade: crate::engine::smoothing::SmoothedParam,
    fade_frames: usize,
    last_output_frame: StereoFrame,
    in_underrun: bool,
    underrun_fade_out_pos: usize,
    underrun_anchor: StereoFrame,
    in_recovery: bool,
    recovery_fade_in_pos: usize,
    recovery_anchor: StereoFrame,
}

pub struct MacOsInputStream {
    unit: AudioUnit,
    state: Box<InputCallbackState>,
    device_latency_frames: u32,
    latency_metrics: DeviceLatencyMetrics,
    requested_buffer_frames: Option<u32>,
}

pub struct MacOsProcessTapStream {
    tap_id: AudioObjectID,
    aggregate_device_id: AudioObjectID,
    ioproc_id: Option<AudioDeviceIOProcID>,
    state: Box<ProcessTapCallbackState>,
    fns: ProcessTapSymbols,
    latency_metrics: DeviceLatencyMetrics,
    requested_buffer_frames: Option<u32>,
}
```

## 不変条件

- `I1`: 同一の `dev_id` を開く `MacOsDirectOutputDriver` および `MacOsFullDuplexStream` の構成パスは、`set_device_buffer_frame_size`（`AudioObjectSetPropertyData`）を多くとも 1 回しか呼ばず、全二重時の入力遅延は読み取り専用の `query_device_latency_for_scope` で取得する。
- `I2`: `MacOsProcessTapStream` と `MacOsInputStream` は開通時の `DeviceLatencyMetrics`（`actual_buffer_frames`、`device_latency_frames`、`safety_offset_frames`）を破棄せず保持し、`MacOsCaptureStream::latency_metrics`・`device_latency_frames`・`actual_buffer_frames` が `AuHal` と `ProcessTap` の双方から実測値を返し、`PlatformAudioIoDriver` は `actual_buffer_frames != requested_buffer_frames` または `capture_block_policy == CaptureBlockPolicy::Decoupled128 && 0 < actual_buffer_frames < block_frames` のとき非 RT 警告を `warnings` に記録する。
- `I3`: `PrimedOutputRingReader::read_interleaved` は、`self.primed == true` の状態で `read_frames < frames` が起きたとき `fade_frames`（`48,000 Hz` 時 `144` フレーム、`3.0 ms`）かけて直前出力フレームから `[0.0, 0.0]` へ半余弦減衰し、減衰完了後は厳密な `[0.0, 0.0]` を出力し、復帰時は減衰後フレームから新データへ半余弦フェードインし、既存の初回プライミング待機と `prime_fade` 契約を維持し、ヒープ確保とブロッキングロックを行わない。
- `I4`: `capture_block_frames_for_policy(block_frames, policy)` は `CaptureBlockPolicy::Decoupled128` で常に `block_frames.clamp(1, 128)`（[ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) `I3`）を返し、`CaptureBlockPolicy::MatchOutput` で `block_frames.clamp(64, 4096)` を返し、`AsrcConfig::for_matched_io_block_frames(in_b, out_b, cap)` は `cap >= 2 * in_b` のとき `target_fill_frames >= in_b` と `high_watermark_frames >= (target_fill_frames + out_b + in_b * 2).min(cap)` を満たす。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `configure_full_duplex_metrics_with` で出力指標と入力指標を取得する | バッファ設定クロージャ呼び出し回数が `1` 回、入力遅延問い合わせ回数が `1` 回であり、両方の遅延値がマージされる | `I1` |
| `Decoupled128`（`requested = 128`、`output = 512`）で `actual = 512` または `actual = 128`、あるいは `MatchOutput`（`requested = 512`、`output = 512`）で `actual = 128` を返す | `capture_stream_metrics()` と `capture_actual_buffer_frames()` に実測値が保持され、`Decoupled128` では `actual = 512` で不一致警告、`actual = 128` で `capture_block_policy = "match_output"` 案内警告が `take_warnings()` に積まれ、`MatchOutput` では不一致警告のみが積まれる | `I2` |
| `PrimedOutputRingReader` に十分なデータを投入してプライミング完了後に `0 < read_frames < frames` の部分アンダーランと `read_frames == 0` の継続アンダーランを起こし、続けて復帰する | 初回プライミング待機と 480 サンプル `prime_fade` が維持され、アンダーランと復帰の全境界で隣接サンプル差が緩やかに収束し、減衰完了後は厳密な `0.0` となり、`CountingAllocator` で確保と解放が `0` 回である | `I3` |
| `PrimedOutputRingReader::read_interleaved` に空スライス（`len == 0`）または奇数長スライス（`len == 3`）を渡す | パニックせず、空では即座に戻り、奇数末尾サンプルは `0.0` 埋めされる | `I3` |
| `capture_block_frames_for_policy(512, Decoupled128)` と `capture_block_frames_for_policy(512, MatchOutput)`、および `for_matched_io_block_frames(512, 512, 8192)` を呼ぶ | `Decoupled128` は `128`、`MatchOutput` は `512` を返し、`for_matched_io_block_frames` は `target_fill_frames == 512` かつ `high_watermark_frames >= 2048` となり、2,000 ブロック ASRC シミュレーションで `xruns == 0` である | `I4` |

## 受けいれ条件

- `A1`: `configure_full_duplex_metrics_with` の単体テストで、同一 `dev_id` に対する `set_device_buffer_frame_size` 呼び出しが最大 `1` 回であることを確認し、あわせて `AudioObjectID = 0` および `u32::MAX` を入力した際の `query_device_latency_for_scope`・`query_device_buffer_and_latency_metrics`・`configure_device_buffer_and_query_metrics`・`configure_full_duplex_metrics_with` の既存安全性契約（[ADR 0023](0023-hardware-buffer-size-and-latency-metrics.md)、パニックせず安全なフォールバック値を返すこと）が保たれることを確認する。
- `A2`: `PlatformAudioIoDriver` のユニットテストまたは結合テストで、`capture_stream_metrics()` と `capture_actual_buffer_frames()` による実測 `DeviceLatencyMetrics` 保持、`Decoupled128` 下での `actual < block_frames` 時警告および `actual != requested` 時警告（必須トークン含む、`MatchOutput` 下で条件 2 が発火しないことを含む）を確認する。なお、実機 CoreAudio 集約デバイス生成を伴わない自動テストにおける `ProcessTap` の検証範囲は、`MacOsProcessTapStream` フィールド保持および `MacOsCaptureStream::ProcessTap` 経由のメトリクス参照契約までとし、実機集約デバイス全体の疎通は `A5` で確認する。
- `A3`: `PrimedOutputRingReader::read_interleaved` の自動テストで、直流信号 `0.8` に対する部分アンダーラン、完全アンダーラン継続後の厳密な `0.0` 到達、減衰途中および完了後の復帰、空と奇数長入力の安全性、ならびに `CountingAllocator` 下での確保回数および解放回数 `0` 回（境界隣接サンプル差 `|s[i] - s[i-1]| <= 0.02`）を確認する。
- `A4`: `AudioSettings` 変更に伴う既存構造体リテラル（`AudioSettings { sample_rate, buffer_frames, .. }`）の追従更新を前提として、`CaptureBlockPolicy` の設定デシリアライズ後方互換（未指定時 `Decoupled128`）、`MatchOutput` 指定時の `512` 要求と `for_matched_io_block_frames(512, 512, 8192)` の 2,000 ブロック `xrun_count() == 0`、および既存回帰テスト（`adr0023_buffer_latency`、`adr0123_buf512_crackling_and_low_latency`、`adr0134_click_free_fades`、`adr0180_buffer_switch_and_status`）の全通過を確認する。
- `A5`: macOS 実機（`SystemAudio` 有効かつ `buffer_frames = 512`）で `Decoupled128` と `MatchOutput` のそれぞれを起動し、`take_warnings()` または診断ログから Process Tap 集約デバイスの実測 `actual_buffer_frames`、`io_cycle_budget`、およびプチノイズ発生有無を人が確認できること。

## テスト設計

自動テストは `adr` スキルの命名規則に従い、すべて `#[ignore]` なしで決定論的に実行できる構成で追加する。

- `crates/voxid/src/io_macos.rs`（`#[cfg(test)]` モジュール内単体テスト）:
  - `adr0188_i1_a1_full_duplex_configures_buffer_size_once_per_device`: `configure_full_duplex_metrics_with` へモッククロージャを渡し、出力バッファ設定がちょうど `1` 回、入力遅延問い合わせが `1` 回のみ呼ばれて両方の `device_latency_frames` がマージされること、ならびに `AudioObjectID = 0` および `u32::MAX` 入力時にパニックせず安全なフォールバック値を返すことを検証する。
  - `adr0188_i3_a3_primed_output_ring_reader_underrun_fade_and_odd_len`: `PrimedOutputRingReader::read_interleaved` に対し、プライミング後部分アンダーラン、完全アンダーラン継続（厳密な `0.0` 到達）、減衰途中復帰、完了後復帰、ならびに奇数長およびゼロ長スライスでの最大隣接サンプル差 `<= 0.02` と安全性を検証する。
- `crates/voxid/tests/adr0188_tap_metrics_and_capture_policy.rs`（新規結合テスト）:
  - `adr0188_i2_a2_capture_latency_report_warns_on_mismatch_and_short_cycle`: 非 RT のレポート集計ヘルパおよびモック `CaptureStreamLatencyReport`・`MacOsCaptureStream` 経路を用いて、`capture_stream_metrics()` 保持値、`capture_actual_buffer_frames()` の最大値返却、`actual != requested` 時と `Decoupled128` かつ `actual < output_block_frames` 時の必須トークンを含む警告文生成、および `MatchOutput` 時に条件 2 が発火しないことを検証する（実機 CoreAudio Process Tap 集約デバイスの生成は含めず、構造体・列挙型保持契約までを対象とする）。
  - `adr0188_i4_a4_capture_block_policy_toml_compat_and_match_output_asrc`: `capture_block_policy` 未指定 TOML が `Decoupled128` になること、`MatchOutput` 指定時に `capture_block_frames_for_policy(512, MatchOutput) == 512` となること、および `for_matched_io_block_frames(512, 512, 8192)` を用いた `CaptureBridgePool` の 2,000 ブロック ASRC シミュレーション（`consumer_first = true` と `false`）で `xrun_count() == 0` となることを検証する。
- `crates/voxid/tests/adr0188_realtime_alloc.rs`（`CountingAllocator` 専用結合テスト、macOS 対象）:
  - `adr0188_i3_a3_primed_output_ring_reader_zero_alloc`: `PrimedOutputRingReader::read_interleaved` のプライミング中、フェードイン中、アンダーラン減衰中、および復帰中のヒープ確保回数と解放回数がともに `0` 回であることを検証する。

実機に依存する受けいれ条件 `A5` は、以下の手順で人が検証する。

1. `SystemAudio` を有効にし `buffer_frames = 512`、既定 `capture_block_policy = "decoupled_128"` で `voxid` を起動し、診断出力に記録された Process Tap 集約デバイスの `requested_buffer_frames` と実測 `actual_buffer_frames` を確認する。
2. `config.toml` の `[audio]` に `capture_block_policy = "match_output"` を設定して再起動し、実測 `actual_buffer_frames`、`/usr/bin/log show` の `io_cycle_budget`、および `HAL_client_IO_duration` の変化を比較確認する。

## トレードオフ

`AudioSettings` に `capture_block_policy` を追加すると、既存テストおよび内部構造体リテラル（`AudioSettings { sample_rate, buffer_frames }`）の更新が必要になる。
しかし、`VoxidConfig` の最上位キーを増やす代わりに `[audio]` 配下へ置くことで設定構造の一貫性と `requires_stream_rebuild` による自動再構築判定をそのまま利用でき、将来の設定画面露出も容易になる。

また、`CaptureBlockPolicy::MatchOutput` を選択して `Buf = 512` に揃えると、`asrc_buffer_frames` が `128` フレーム（`2.67 ms`）から `512` フレーム（`10.67 ms`）へ `8.0 ms` 増加する。
そのため、既定値はあくまで [ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) `I3` の `Decoupled128` を維持し、短周期 `io_cycle_budget` の超過が実機で問題になった環境のみが明示的に `MatchOutput` を選べる設計とする。

さらに、`PrimedOutputRingReader` のアンダーランフェードは固定フィールド 8 個（64 ビット環境で `56` バイト）の追加のみで実現でき、別個の事前確保スライスを増やさずに RT 安全性を保てる。

## 参考文献

- [YouTube 再生停止（スピナー）とプチノイズの実機調査記録（2026-12-19）](../research/2026-12-19-youtube-stall-and-pop-noise-investigation.md)
- [コードベース全体監査およびグラフ `node_index` ズレによる出力無音および急変バグ調査](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md)
- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0013: 物理デバイス、アプリケーション音声、およびシステム音声のキャプチャ](0013-physical-device-app-and-system-audio-capture.md)
- [ADR 0022: ハードウェアコールバック直接駆動と同一デバイス全二重 AUHAL による低遅延オーディオ I/O](0022-callback-driven-low-latency-audio-io.md)
- [ADR 0023: ハードウェアバッファサイズ制御と実測推定遅延の可視化](0023-hardware-buffer-size-and-latency-metrics.md)
- [ADR 0108: 低遅延化と DSP ボトルネック最適化](0108-latency-reduction-and-dsp-bottleneck-optimization.md)
- [ADR 0123: Buf = 512 音切れ修正および 16 ms 以下低遅延モード](0123-fix-buf-512-crackling-and-low-latency.md)
- [ADR 0134: 起動、停止、グラフ更新、グループ遷移、およびキャプチャプライミングにおけるクリックレスフェードとストリーム維持](0134-startup-master-and-bus-fade-in-ramp.md)
- [ADR 0166: バイナリ IPC とライブ差分コミット](0166-binary-ipc-and-live-diff-commit.md)
- [ADR 0173: 常駐デーモン起動時のリアルタイム音声 I/O 初期化と共有メモリ接続](0173-daemon-realtime-audio-io-startup.md)
- [ADR 0176: 常駐デーモン制御ループのイベント駆動 IPC 待機](0176-daemon-event-driven-ipc-wait.md)
- [ADR 0180: バッファサイズ切替時のノイズ発生、`DEGRADED` 誤表示、および遅延指標ゼロ化の修正](0180-buffer-size-switch-crackling-and-degraded-io.md)
- [ADR 0181: GUI 表示切替時の CPU スパイク解消と描画ホットパス最適化](0181-gui-view-switch-cpu-optimization.md)
- [ADR 0182: 常駐デーモンの診断ログ出力、ローテーション、および参照コマンド](0182-daemon-diagnostics-log-output.md)
- [ADR 0183: キャプチャリング境界クロスフェードおよび ASRC バースト平滑化](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md)
- [ADR 0184: Windows MMCSS および Linux RTKit のリアルタイム優先度制御と CI 自動受けいれ検査](0184-windows-linux-rt-scheduling-and-ci-acceptance.md)
