# ADR 0187: 残存する音声エンジン、I/O ドライバ、および状態同期バグの修正

Status: accepted-pending {"depends":["docs/adr/0022-callback-driven-low-latency-audio-io.md","docs/adr/0025-adaptive-asrc-for-async-inputs.md","docs/adr/0039-sidechain-ducking-routing-and-dsp.md","docs/adr/0088-design-principle-uninterrupted-waveform-continuity.md","docs/adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md","docs/adr/0145-fix-bridge-shm-isolation-and-io-arena-wiring.md","docs/adr/0155-fix-graph-node-index-offset-and-group-live-ops.md","docs/adr/0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md","docs/adr/0158-declarative-state-reconciler-architecture.md","docs/adr/0160-prevent-duplicate-master-output-stream.md","docs/adr/0180-buffer-size-switch-crackling-and-degraded-io.md"]}

## 文脈

[コードベース全体監査の調査報告](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md) では、音声エンジン、ノードグラフ実行、オーディオ I/O ドライバ、および GUI ブリッジにまたがる複数の設計上の不具合が指摘された。
その後の開発により、[ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md)、[ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)、および [ADR 0158](0158-declarative-state-reconciler-architecture.md) が採択および実装され、グラフ添字のズレ、DCA グループゲインの未乗算、コンパイル済みルーティングノードの無ランプ切替、および GUI ブリッジとランタイム間の状態不整合は解消された。

しかし、`main` ブランチの最新コミット `dc08c2a` を実コードで精査したところ、同調査報告の指摘のうち 5 件の不具合が依然として未修正のまま残っていることが判明した。
具体的には、32 デバイス固定上限によるサイレントな入出力切り捨て、サイドチェインダッキングの検出位置におけるレガシー経路とコンパイル済み経路の非対称性、`VirtualShmIo` による無効入力の読み出しとリアルタイムコールバック内でのプロデューサ遅延解決、`set_output_enabled` のエラー無視と出力リング未リセット、ならびに `set_input_enabled` の旧 `CaptureProducer` 再利用と `FullDuplexCallback` 再構成漏れである。

そのため、本 ADR では修正済みの指摘を明示的に除外したうえで、残存する上記 5 件の実残課題に対する設計、不変条件、受けいれ条件、およびテスト仕様を定める。

## 調査した事項

### 1. `main`（`dc08c2a`）で修正済みの項目（本 ADR の対象外）

`main`（`dc08c2a`）のソースコードを確認し、以下の 9 件の指摘が既存の採択済み ADR によって修正済みであることを裏取りした。

- **`compiled_graph` 経路の DCA グループゲイン未乗算とステップ変化**: [ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md) で修正済みである。
  [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L898-L1003) では、`self.group_gain_scratch` へサンプル単位の `group.gain.next_sample()` を展開し、入力側の `post_l` と `post_r` ならびに各出力バスの双方へサンプル単位で乗算している。
- **`ApplySnapshot` の `master_gain_linear`、グループ、センド、および `group_idx` 更新漏れ**: [ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md) で修正済みである。
  [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1443-L1516) では、`snapshot.groups`、`input.group_idx`、`input.sends`、`bus.master_gain_linear`、および `bus.group_idx` をすべて更新している。
- **`ClearDuckingRules` の `compiled_graph` 同期漏れ**: [ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md) で修正済みである。
  [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1643-L1648) では、`self.ducking_rules.clear()` と同時に `cg.clear_ducking_rules()` を呼び出している。
- **`Input`、`Output`、`Splitter`、および `Mixer` のランプとバイパス無視**: [ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md) で修正済みである。
  [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L49-L118) および [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L2074-L2173) では、`enable_gain`、`wet_mix`、`crossfade_wet_dry`、`try_output_settled_node`、および `maybe_reset_settled_node_state` を適用している。
- **`BinauralPanner` の状態リセット漏れ**: [ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md) で修正済みである。
  [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L2393-L2395) の `reset_compiled_node_state` が `bin.reset_dsp_state()` を呼び出している。
- **`GuiEngineBridge::config` と `AudioEngineRuntime::config` の不整合**: [ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md) および [ADR 0158](0158-declarative-state-reconciler-architecture.md) で修正済みである。
  [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L6843-L6855) の `sync_runtime_config` が `mark_dirty`、`commit`、および `persist_metadata_only` など設定更新経路から呼ばれて `rt.sync_config` を実行している。
- **`AttachedClient` モードでの `set_graph_node_enabled` と `set_graph_node_bypass` の IPC 未送信**: [ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md) および [ADR 0158](0158-declarative-state-reconciler-architecture.md) で修正済みである。
  [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3516-L3532)、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L6600-L6602)、および [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L6828-L6841) では、`resolve_graph_node_index` 経由で `dispatch_command` から IPC リクエストを送信し、GUI 本体の操作も `commit` 経由へ移行している。
- **`set_bus_enabled` と `set_graph_node_enabled` 間の物理出力ストリーム制御不整合**: [ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md) および [ADR 0158](0158-declarative-state-reconciler-architecture.md) で修正済みである。
  [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3945-L3948) の `set_bus_enabled` が `driver.set_output_enabled` を呼び、`commit` の `output_driver_toggles` でも同一の制御へ統合されている。
- **ノードエディタでのグループ有効化とバイパス切替による `SwapCompiledGraph` 発火**: [ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md) および [ADR 0158](0158-declarative-state-reconciler-architecture.md) で修正済みである。
  [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2879-L2891) では、`set_node_group_enabled_with_undo` と `set_node_group_bypass_with_undo` が `StateAction::SetNodeGroupEnabled` と `StateAction::SetNodeGroupBypass` を発火し、`EngineReconciler::diff` が `LiveCommands` へ分類している。

### 2. `main`（`dc08c2a`）で未修正の実残課題

同コミットのコードを調査し、以下の 5 件の実残課題を確認した。

- **残課題 1（32 デバイス固定上限のサイレント切り捨て）**:
  [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L897) は `self.inputs.len().min(32)` で打ち切り、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L970) は固定長配列 `[&[]; 32]` を使用する。
  [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L21)（`MAX_CAPTURE_SLOTS = 32`）および [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L107)（`MAX_IO_SLOTS = 32`）も同様に、33 件目以降の入出力スロットを無警告で切り捨てる。
  一方で、[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L3550-L3651) の `check_mixer_state` および [crates/voxid/src/mixer/snapshot.rs](../../crates/voxid/src/mixer/snapshot.rs#L9-L65) の `mixer::MixerSnapshot::validate` には入出力件数上限の検査がなく、`VoxidConfig::validate`、`config::MixerSnapshot::validate`、`mixer::MixerSnapshot::validate`、および `ConfigProfile::validate` が 33 件以上の設定をそのまま受理する。
- **残課題 2（サイドチェインダッキング検出位置の非対称性）**:
  [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L945-L975) の `compiled_graph` 経路は、`active_gain`、`fader_gain`、`pan`、および `group_gain` を適用した後の `input.compiled_scratch` を `cg.process_block_pre_routed` へ渡す。
  その結果、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1904-L1910) の `compute_ducking_gains` は加工後のトリガー信号でダッキングを検出する。
  対照的に、レガシー経路（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1032-L1038)）は `process_block` 引数の未加工 `inputs` を直接 `compute_ducking_gains` へ渡しており、同じ設定でも経路間でトリガー感度が食い違う。
- **残課題 3（`VirtualShmIo` の無効入力読込および RT 経路での `pool.producer` 呼び出し）**:
  [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L304-L341) の `VirtualShmIo::new` は `inp.enabled` を確認せず、かつ `producer: None` で初期化する。
  そのため、リアルタイム処理経路から毎ブロック呼ばれる `VirtualShmIo::pump_inputs`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L343-L360)）が、`if route.producer.is_none() { route.producer = pool.producer(route.bus_idx); }` をオーディオコールバック内で実行し、さらに `inp.enabled == false` のスロットからも共有メモリ読み出しとリング書き込みを続ける。
- **残課題 4（`set_output_enabled` のエラー無視と出力リング未リセット）**:
  [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1315-L1325) の `PlatformAudioIoDriver::set_output_enabled` は、`MacOsOutputStream::open` の失敗を `if let Ok(...)` で握りつぶして警告記録もエラー返却も行わない。
  加えて、停止中に [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L693-L703) の `process_single_chunk` が `extra_output_rings` へ書き込み続けてリングが満杯および `xrun_count` 増加状態になり、再有効化時にも `ring.reset(true)` が呼ばれないため古い残留サンプルが再生される。
- **残課題 5（`set_input_enabled` の旧 `CaptureProducer` 再利用と `FullDuplexCallback` 再構成漏れ）**:
  [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1223-L1264) の `PlatformAudioIoDriver::set_input_enabled` は、起動時に生成した `self.input_producers[input_idx]` のクローンをそのまま再利用する。
  [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L228-L240) の `CaptureProducer` は `phase`、`integral`、`smoothed_error`、`last_xrun_count`、および `startup_fade` を `Cell` で保持し、さらに起動時や失敗時の `mark_faulted`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1250)）が `SharedRingHeader::peer_alive` を `false` にしたまま戻さないため、再有効化時に古い ASRC 状態や永続的な無音を引き起こす。
  同時に、コンシューマ側の `CaptureSlot`（[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L423-L426)）も `initialized` と `prime_fade` がリセットされない。
  また、`direct_input_slots[input_idx]` が `true` の `FullDuplexCallback` 動作中に入力を無効化しても、また逆に同一物理デバイスの入力を後から有効化しても、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1205-L1275) はクロックプランを再評価して `FullDuplexCallback` と `OutputCallbackDirect` の間でストリームを再構成しない。

### 3. 他の提案中および採択済み ADR との境界確認

[ADR 0180](0180-buffer-size-switch-crackling-and-degraded-io.md) は `set_block_frames` とバッファサイズ切替時のブロック長整合を扱うものであり、本 ADR の動的有効化切替とは重複しない。
提案中の [ADR 0182](0182-daemon-diagnostics-log-output.md) は `SharedRingHeader` の `#[repr(C)]` レイアウトを変更せずプロセス内 `AtomicU64` で統計を扱う方針を採っており、本 ADR でも同じ制約を共有して `SharedRingHeader` を変更しない。
提案中の [ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) は定常稼働中のリング境界クロスフェードとバーストあたり 1 回の ASRC 更新を定めており、本 ADR が定める再接続時の `CaptureProducer` と `CaptureSlot` の初期化リセットとは役割が直交する。

## 実装すること

### 1. 32 デバイス上限の明示的検証とサイレント切り捨ての解消

ゼロアロケーションの固定長スライステーブルおよび共有メモリアリーナの ABI 上限（`SHM_ARENA_INPUT_SLOTS = 32` および `SHM_ARENA_OUTPUT_SLOTS = 32`）と整合させるため、エンジンおよび I/O が受理する入出力数の上限を `MAX_MIXER_INPUTS = 32` および `MAX_MIXER_OUTPUTS = 32` として明示的に契約化する。

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L3550-L3651) の `check_mixer_state` で `inputs.len() > MAX_MIXER_INPUTS` および `outputs.len() > MAX_MIXER_OUTPUTS` を検証し、超過時は `ValidationError::TooManyDevices` を返す。
あわせて [crates/voxid/src/mixer/snapshot.rs](../../crates/voxid/src/mixer/snapshot.rs#L9-L65) の `mixer::MixerSnapshot::validate` でも `self.inputs.len() > MAX_MIXER_INPUTS` および `self.buses.len() > MAX_MIXER_OUTPUTS` を検証し、超過時は `MixerError::TooManyDevices` を返す。
これにより、`VoxidConfig::validate`、`config::MixerSnapshot::validate`、`mixer::MixerSnapshot::validate`、`ConfigProfile::validate`、`AudioGraph::from_config`、`AudioGraph::from_snapshot`、および `EngineReconciler::diff` のすべてで 33 件以上の入出力が明確に拒否される。

加えて、I/O 層で直接設定を受け取る [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1454-L1643) の `PlatformAudioIoDriver::start_with_config_recoverable` および `PlatformAudioIoDriver::start_timer_fallback` でも、`config.inputs.len() > MAX_IO_SLOTS || config.outputs.len() > MAX_IO_SLOTS` の場合に `Err((graph, EngineError::InvalidConfig(...)))` を返してサイレント無視を禁止する。

また、`VirtualShmIo::new`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L304-L334)）が `SHM_ARENA_INPUT_SLOTS` または `SHM_ARENA_OUTPUT_SLOTS` 超過により仮想入出力ルートを登録できない場合は、切り捨てられた入力および出力の件数を呼び出し元（`DirectCallbackProcessor` および `PlatformAudioIoDriver::start_timer_fallback_inner`）へ返して `self.warnings` へ記録する。

[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L897) の `self.inputs.len().min(32)` は固定長スタック配列の安全境界として残すが、通常経路では構築時検証によって 32 デバイス以下が保証される構成とする。

### 2. サイドチェインダッキングの検出信号位置の統一

`AudioGraph::process_block` の `compiled_graph` 経路とレガシー経路の双方で、サイドチェインダッキングのトリガー検出位置を「加工前の入力信号（`process_block` 引数の `inputs`）」へ統一する。

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1878-L1911) の `CompiledAudioGraph` に、音声経路用のプリルーテッド入力 `inputs` とは別にダッキングトリガー検出用スライス `ducking_inputs: &[&[StereoFrame]]` を受け取る `process_block_pre_routed_with_ducking` を設ける。
既存の `CompiledAudioGraph::process_block` は単体利用時の契約（[ADR 0039](0039-sidechain-ducking-routing-and-dsp.md)）を保つため `ducking_inputs` にそのまま `inputs` を渡し、`CompiledAudioGraph::process_block_pre_routed` は後方互換ラッパとして維持する。

そのうえで、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L970-L975) の `compiled_graph` 経路では、出力およびノード処理用の `input_refs`（`input.compiled_scratch`）とは別に、生引数 `inputs` を `ducking_inputs` として `CompiledAudioGraph::process_block_pre_routed_with_ducking` へ渡す。
これにより、`compiled_graph` 経路でもレガシー経路（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1032-L1038)）と同じく、トリガー入力のフェーダー、パン、および DCA グループゲインの影響を受けずにサイドチェイン検出が行われる。
この変更は参照スライスの受け渡しのみを用いるため、オーディオスレッドでのヒープ確保を増やさない。

### 3. `VirtualShmIo` の無効入力読込停止および構築時解決

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L287-L360) の `VirtualShmIo` で、`VirtualShmRoute` に `enabled: Arc<AtomicBool>`、`reset_generation: Arc<AtomicU64>`、および `observed_generation: u64` を持たせ、`VirtualShmIo::new` の引数に `&CaptureBridgePool`、共有 `Arc<AtomicBool>` 配列、および `enable_fades: bool` を受け取る設計へ改める。

`VirtualShmIo::new` は非リアルタイムスレッド上の初期化時（`DirectCallbackProcessor::from_plan_with_fade`、`DirectCallbackProcessor::set_virtual_shm_arena`、および `start_timer_fallback_inner`）に呼び出され、各仮想入力ルートに対して `inp.enabled` に基づく `Arc<AtomicBool>`、`pool.slot_reset_handle(route.bus_idx)` から得た `reset_generation`、および `pool.producer(route.bus_idx)` を事前に解決して保持する。
そのため、`VirtualShmIo::pump_inputs(&mut self, frames: usize)` から `pool` 引数と `if route.producer.is_none() { route.producer = pool.producer(route.bus_idx); }` の分岐を削除する。

リアルタイムスレッド上の `VirtualShmIo::pump_inputs(&mut self, frames: usize)` は、各ルートについて `route.enabled.load(Ordering::Acquire)` が `false` の場合に `slot.read_frames_or_silence` および `producer.push_interleaved_frames` をスキップする。
また、`route.enabled` が `true` のときに `route.reset_generation.load(Ordering::Acquire) != route.observed_generation` を検知した場合は、`route.observed_generation` を更新したうえで自身の `route.producer.reset_for_reconnect(self.enable_fades)` をリアルタイムスレッド上で直接実行する。

さらに、`PlatformAudioIoDriver` は `#[cfg(unix)]` で仮想入力スロットごとの `virtual_input_enabled: Vec<Option<Arc<AtomicBool>>>` ハンドルを、`#[cfg(not(target_arch = "wasm32"))]` で `input_configs` および `slot_reset_handles: Vec<Option<Arc<AtomicU64>>>` を保持する。
`set_input_enabled(input_idx, enabled)` の呼び出し時には非 macOS Unix 環境を含めてロックフリーで `virtual_input_enabled` を更新し、OS キャプチャストリーム開閉と `FullDuplexCallback` 再構成のみを `#[cfg(target_os = "macos")]` に限定する。

有効化（`false -> true`）時は後述の `reset_generation` 通知を行い、リアルタイムコンシューマ側の世代検知による残留フレーム破棄と `VirtualShmIo::pump_inputs` 内の `route.producer.reset_for_reconnect` によって、無効期間中の古い共有メモリ残存データや ASRC 状態が流入しないようにする。

### 4. `set_output_enabled` のエラー返却、警告記録、停止中書込抑止、およびリングリセット

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L420) の `DirectCallbackProcessor` および [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1085) の `PlatformAudioIoDriver` に、各追加物理出力バスごとの共有フラグ `extra_output_enabled: Vec<Arc<AtomicBool>>`（初期値は `out.enabled`）を追加する。

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L693-L703) の `DirectCallbackProcessor::process_single_chunk` は、`self.extra_output_enabled.get(idx).is_some_and(|e| e.load(Ordering::Acquire))` が `true` のときに限り `ring.as_view().write_frames(...)` を実行する。
これにより、出力バスが無効化されている間にリングへ古い音声を書き込み続けて満杯および `xrun_count` 増加を引き起こす問題を解消する。

また、`PlatformAudioIoDriver::start_with_config_recoverable`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1549-L1568)）の起動時において、追加物理出力バスの `MacOsOutputStream::open` に失敗した場合（または `!out.enabled` および `extra_output_ring` 不在の場合）は、`extra_output_enabled[idx].store(false, Ordering::Release)` を設定してコールバック側からの書き込みを止め、開通失敗時は `self.warnings` にデバイス情報とエラー内容を追加する。

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1291-L1333) の `PlatformAudioIoDriver::set_output_enabled` は、次の手順で動作する。

- `enabled == false` の場合、まず `extra_output_enabled[bus_idx].store(false, Ordering::Release)` を設定してコールバック側からの書込を止め、続けて `outputs[bus_idx].take()` で `MacOsOutputStream` を閉じ、`self.output_configs[bus_idx].enabled`（および `active_config` 上の該当出力）を `false` に更新する。
- `enabled == true` の場合、`outputs[bus_idx]` が `None` かつ `ring_opt` が `Some(ring)` であれば、書込側が `extra_output_enabled[bus_idx] == false` で停止し読込側ストリームも不在の状態を確認したうえで `ring.reset(true)` でリングの読み書き位置と `xrun_count` を初期化し、`MacOsOutputStream::open(uid_opt, ring, Some(n))` を呼び出す。
- `MacOsOutputStream::open` が成功した場合は `outputs[bus_idx] = Some(stream)` を設定し、`self.output_configs[bus_idx].enabled`（および `active_config`）を `true` に更新したうえで `extra_output_enabled[bus_idx].store(true, Ordering::Release)` を有効化し、`Ok(())` を返す。
- `MacOsOutputStream::open` が失敗した場合は `extra_output_enabled[bus_idx]` および `self.output_configs[bus_idx].enabled`（ならびに `active_config`）を `false` に保ち、`self.warnings.push(...)` にデバイス情報とエラー内容を追加したうえで `Err(err)` を返す。

### 5. `set_input_enabled` の再接続リセットおよび `FullDuplexCallback` 再構成

再接続時の古い状態残留を絶つため、[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) および `SharedRingHeader` の ABI レイアウトを変更せず、プロセスローカルの世代通知によってプロデューサとコンシューマの双方を安全にリセットする。

[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L228-L240) の `CaptureProducer` に `pub fn reset_for_reconnect(&self, startup_fade: bool)` を追加し、`phase`、`prev_frame`、`has_prev`、`smoothed_error`、`integral`、`rate_adjust` を初期値へ戻し、`view.header().peer_alive.store(true, Ordering::Release)` を復元して `last_xrun_count` を現在の `view.header().xrun_count` に同期したうえで `startup_fade` を引数に応じて再設定する。

同時に、[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L413-L427) の `CaptureSlot` へプロセスローカルの `reset_generation: Arc<AtomicU64>` と `observed_generation: u64` を追加し、`CaptureBridgePool` から各スロットの `Arc<AtomicU64>` を取得できるアクセサ `slot_reset_handle(&self, index: usize) -> Option<Arc<AtomicU64>>` を用意する。

稼働中のコンシューマ（オーディオコールバック）とリング位置で競合しないよう、制御スレッドは `ring.reset(true)` を直接呼び出さない。
代わりに制御スレッドが入力を再有効化する際は、旧 OS キャプチャストリームを閉じた状態（または仮想入力フラグ更新前）で `reset_generation.fetch_add(1, Ordering::Release)` を通知し、OS キャプチャ入力の場合は新規ストリームを開く前の単一プロデューサ所有者として `producer.reset_for_reconnect(enable_fades)` を実行し、仮想入力の場合は同一リアルタイムスレッド上の `VirtualShmIo::pump_inputs` が世代変化を検知して `route.producer.reset_for_reconnect(self.enable_fades)` を実行する。

リアルタイムコンシューマ側の `CaptureBridgePool::sync_reset_generations`（`DirectCallbackProcessor::process_single_chunk` と `run_timer_loop` では `vshm.pump_inputs` の直前に呼び出し、`CaptureBridgePool::consume_slots` 冒頭でも冪等に確認）は、`reset_generation.load(Ordering::Acquire) != slot.observed_generation` を検出したときだけ、`slot.observed_generation` を更新してコンシューマ専用操作 `view.discard_frames(view.available_frames())` でリング内の残留未読フレームを待避破棄する。
あわせて `slot.initialized = false`、`slot.primed_frames_waited = 0`、`slot.state = DeviceLifecycleState::Enabled`、および `slot.prime_fade = SmoothedParam::new(1.0)` を初期化し、さらに [ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) で導入される遷移状態（`discard_xfade_len`、`discard_xfade_pos`、`last_output_frame`、`in_underrun`、`underrun_fade_out_pos`、`underrun_anchor`、`in_recovery`、`recovery_fade_in_pos`、`recovery_anchor`）も初期値へ戻す。

これにより、前段で `mark_faulted` が発生した後でも、また有効、無効、再有効を繰り返した後でも、稼働中コンシューマとの競合、ロック、およびヒープ確保なしで確実にプライミングと立ち上がりフェードが再開される。

次に、`FullDuplexCallback` の再構成漏れを解消するため、`PlatformAudioIoDriver` は `#[cfg(not(target_arch = "wasm32"))]` で最後に開始した設定の複製 `active_config: Option<VoxidConfig>` と現在のクロック計画 `active_clock_plan: Option<IoClockPlan>` を保持する。
`set_input_enabled(input_idx, enabled)` では `self.input_configs[input_idx]` の複製と `active_config` に基づく更新後設定 `next_cfg` を作成し、純粋ヘルパ `compute_updated_clock_plan` で新しい `IoClockPlan`（48 kHz サンプルレート制約フォールバックを含む）を算出する。
さらに、純粋関数 `should_reconfigure_clock_plan(old: &IoClockPlan, new: &IoClockPlan) -> bool` が `old.mode != new.mode || old.direct_input_slots != new.direct_input_slots` により再構成要否を判定する。

なお、`self.backend` が `IoDriverBackend::TimerThread { .. }` または `IoDriverBackend::Idle` で運転中の場合（および非 macOS 環境）は、ハードウェアストリームが存在しないため、`compute_updated_clock_plan` の結果にかかわらずハードウェア再構成（`stop` および `start_with_config_recoverable`）を行わず、設定、仮想入力フラグと世代通知、および（macOS `TimerThread` 時の）`keep_inputs` 開閉のみを実施する。

- **クロック計画が変化し、かつ `MacOsDirect` または `MacOsFullDuplex` で運転中の場合（`#[cfg(target_os = "macos")]`、同一物理デバイスの直接入力が有効化または無効化された場合）**:
  現在のバックエンドを `self.stop()` で停止して `AudioGraph` を回収し、更新済み `next_cfg` を用いて `start_with_config_recoverable(graph, &next_cfg)` を再実行する。
  これにより、`FullDuplexCallback` 動作中の直接入力を無効化した際は `OutputCallbackDirect` へ移行して AUHAL 入力バスを閉じ、逆に `OutputCallbackDirect` 動作中に同一物理デバイスの入力を有効化した際は `FullDuplexCallback` へ移行する。
  なお、`start_with_config_recoverable` が失敗した場合は既存の `start_timer_fallback` へ退避し、取得した `AudioGraph` を失わず、`active_config` と `active_clock_plan` をフォールバック後の状態へ同期する（`start_timer_fallback` も失敗した場合は `None` へ戻す）。
- **クロック計画が変化しない場合、または `TimerThread` 運転中の場合（非ダイレクト入力、システム音声、アプリ音声、および仮想入力）**:
  マスター出力ストリームを停止せず（[ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) 準拠）、仮想入力であれば共有 `AtomicBool` と上記世代リセットを実行する。
  `#[cfg(target_os = "macos")]` の OS キャプチャ入力であれば `slots[input_idx]` のみを開閉し、再有効化前に `reset_generation` 通知および `producer.reset_for_reconnect` を実行する。
  `open_macos_capture_stream` が失敗した場合は `producer.mark_faulted()`、`self.faulted_slots` 加算、および `self.warnings.push(...)` を行ったうえで、`self.input_configs[input_idx].enabled` および `active_config` 上の該当入力を `false` へ巻き戻し、`Err(err)` を返す。

なお、各入力がどの接続種別で開閉されるかを示すため、`capture` と `io` の境界は次のとおり整理する。

| 入力状態の変化 | クロック計画変化 | 実行するドライバ操作 |
| --- | --- | --- |
| 非ダイレクト入力または仮想入力の有効化と無効化 | なし | マスター出力を維持し、対象スロットの開閉、共有 `enabled` フラグ更新、および再接続リセットのみ実施する |
| マスター出力と同一物理デバイスの入力の有効化または無効化 | あり | `stop` で `AudioGraph` を回収し、新 `IoClockPlan` で `FullDuplexCallback` または `OutputCallbackDirect` を再構築する |

## 実装しないこと

- 33 デバイス以上の入出力スロットを扱うための固定長配列の動的確保化や共有メモリフォーマット（`SHM_ARENA_INPUT_SLOTS` および `SHM_ARENA_OUTPUT_SLOTS`）の拡張。
- `SharedRingHeader` の `#[repr(C)]` 構造変更（[ADR 0182](0182-daemon-diagnostics-log-output.md) と同様、HAL ドライバとの ABI 互換を維持する）。
- [ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) の対象である定常稼働時のリング境界クロスフェード、アンダーランフェード、およびバーストあたり 1 回の ASRC スルーレート制御の変更。
- 既に [ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md)、[ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)、および [ADR 0158](0158-declarative-state-reconciler-architecture.md) で修正済みの項目（`node_index` ズレ、DCA グループゲイン、`ApplySnapshot`、`ClearDuckingRules`、ルーティングノードランプ、`BinauralPanner` リセット、および GUI ブリッジ同期）の再実装。
- サイドチェインダッキングの検出信号をフェーダー後や `channel_mode` 適用後へ変更すること（加工前生入力の検出へ統一し、[ADR 0039](0039-sidechain-ducking-routing-and-dsp.md) との一貫性を保つ）。
- 上位呼び出し元（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L1330-L1337) および [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3664-L3667) など）で現在 `let _ = driver.set_output_enabled(...)` および `let _ = driver.set_input_enabled(...)` として返り値エラーを無視している呼び出し経路の変更（本 ADR では `PlatformAudioIoDriver` 自身の `Err` 返却、状態整合、および `self.warnings` 記録までを対象とし、上位呼び出し元でのエラー伝播や UI 通知は対象外とする）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) および [crates/voxid/src/mixer/types.rs](../../crates/voxid/src/mixer/types.rs) に上限公開定数と検証エラーバリアントを追加する。

```rust
// crates/voxid/src/config.rs
pub const MAX_MIXER_INPUTS: usize = crate::backend::DEFAULT_MAX_INPUTS;
pub const MAX_MIXER_OUTPUTS: usize = crate::backend::DEFAULT_MAX_OUTPUTS;

pub enum ValidationError {
    // 既存バリアントは変更しない
    TooManyDevices {
        collection: Collection,
        count: usize,
        max: usize,
    },
}

// crates/voxid/src/mixer/types.rs
pub enum MixerError {
    // 既存バリアントは変更しない
    TooManyDevices {
        collection: crate::config::Collection,
        count: usize,
        max: usize,
    },
}
```

[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs) の `CaptureProducer`、`CaptureSlot`、および `CaptureBridgePool` に再接続リセット機能を追加する。

```rust
struct CaptureSlot {
    // 既存フィールドは変更しない
    reset_generation: Arc<AtomicU64>,
    observed_generation: u64,
}

impl CaptureProducer {
    /// Resets ASRC phase, PI integrator, xrun baseline, peer_alive, and startup fade before stream reconnect.
    pub fn reset_for_reconnect(&self, startup_fade: bool);
}

impl CaptureBridgePool {
    /// Returns the process-local reset epoch handle for capture slot `index`.
    #[must_use]
    pub fn slot_reset_handle(&self, index: usize) -> Option<Arc<AtomicU64>>;

    /// Applies pending reconnect resets on the consumer RT thread before reading from rings.
    pub fn sync_reset_generations(&mut self);
}
```

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) には、ダッキングトリガー検出用のスライスを分離して渡す内部メソッドを追加する。

```rust
impl CompiledAudioGraph {
    /// Executes one pre-routed block while detecting sidechain ducking from `ducking_inputs`.
    pub(crate) fn process_block_pre_routed_with_ducking(
        &mut self,
        inputs: &[&[StereoFrame]],
        ducking_inputs: &[&[StereoFrame]],
        outputs: &mut [&mut [StereoFrame]],
        frames: usize,
    ) -> usize;
}
```

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) では、`VirtualShmRoute` と `VirtualShmIo`、`DirectCallbackProcessor` の出力有効フラグ、`PlatformAudioIoDriver` の状態保持フィールド、ならびにクロック計画ヘルパを追加および更新する。

```rust
#[cfg(unix)]
struct VirtualShmRoute {
    bus_idx: usize,
    shm_slot_idx: usize,
    producer: Option<CaptureProducer>,
    enabled: Arc<AtomicBool>,
    reset_generation: Arc<AtomicU64>,
    observed_generation: u64,
}

#[cfg(unix)]
struct VirtualShmIo {
    // 既存フィールドに加え、再接続フェード設定と切り捨て警告返却を備える
    enable_fades: bool,
}

#[cfg(unix)]
impl VirtualShmIo {
    fn new(
        arena: Arc<crate::backend::ShmArena>,
        config: &VoxidConfig,
        max_frames: usize,
        pool: &CaptureBridgePool,
        input_enabled_flags: &[Option<Arc<AtomicBool>>],
        enable_fades: bool,
    ) -> (Self, usize);

    fn pump_inputs(&mut self, frames: usize);
}

pub struct DirectCallbackProcessor {
    // 既存フィールドは変更しない
    extra_output_enabled: Vec<Arc<AtomicBool>>,
}

#[cfg(not(target_arch = "wasm32"))]
pub struct PlatformAudioIoDriver {
    // 既存フィールド（input_configs は #[cfg(not(target_arch = "wasm32"))] へ拡張）に加え、以下を追加
    active_config: Option<VoxidConfig>,
    active_clock_plan: Option<IoClockPlan>,
    slot_reset_handles: Vec<Option<Arc<AtomicU64>>>,
    #[cfg(unix)]
    virtual_input_enabled: Vec<Option<Arc<AtomicBool>>>,
    #[cfg(target_os = "macos")]
    extra_output_enabled: Vec<Arc<AtomicBool>>,
}

/// Computes the next [`IoClockPlan`] using `select_clock_plan_with_resolver` and
/// applying the full-duplex sample-rate fallback predicate.
#[must_use]
pub fn compute_updated_clock_plan<F, G>(
    config: &VoxidConfig,
    resolve_default_uid: F,
    should_fallback_sample_rate: G,
) -> IoClockPlan
where
    F: FnMut(bool) -> Option<String>,
    G: FnOnce(Option<&str>) -> bool;

/// Returns `true` when changing `old` to `new` requires rebuilding the audio stream
/// between `FullDuplexCallback` and `OutputCallbackDirect` or changing direct input slots.
#[must_use]
pub fn should_reconfigure_clock_plan(old: &IoClockPlan, new: &IoClockPlan) -> bool {
    old.mode != new.mode || old.direct_input_slots != new.direct_input_slots
}
```

## 不変条件

- `I1`: `inputs.len() > MAX_MIXER_INPUTS` または `outputs.len() > MAX_MIXER_OUTPUTS`（`mixer::MixerSnapshot` では `buses.len()`）を含む設定に対して、`VoxidConfig::validate`、`config::MixerSnapshot::validate`、`mixer::MixerSnapshot::validate`、`ConfigProfile::validate`、`AudioGraph::from_config`、`AudioGraph::from_snapshot`、`EngineReconciler::diff`、`PlatformAudioIoDriver::start_with_config_recoverable`、および `PlatformAudioIoDriver::start_timer_fallback` はいずれもサイレント切り捨てを行わず明示的エラーを返し、`VirtualShmIo::new` が `SHM_ARENA_INPUT_SLOTS` または `SHM_ARENA_OUTPUT_SLOTS` 超過でルートを登録できない場合は切り捨て件数を `self.warnings` に記録する。
- `I2`: 同一の `VoxidConfig`（有効な `ducking` ルールとフェーダー減衰またはパン設定を含む）を `AudioGraph` のレガシー経路と `compiled_graph` 経路で処理したとき、両経路のダッキングゲイン減衰量は一致し、トリガー入力のフェーダーやグループゲインを変更してもダッキング検出感度が変化しない。
- `I3`: `VirtualShmIo::pump_inputs(&mut self, frames: usize)` はリアルタイム処理中に `pool.producer` を呼び出さず、`enabled == false`（起動時無効および `set_input_enabled(idx, false)` 後）の仮想入力スロットに対して共有メモリ読込および `push_interleaved_frames` を一切実行せず、`set_input_enabled(idx, true)` による再有効化時には `reset_generation` 検知によって `route.producer.reset_for_reconnect` とコンシューマ側残留破棄を経て新しい共有メモリ音声のみを通過させる。
- `I4`: `PlatformAudioIoDriver::set_output_enabled(bus_idx, enabled)` は、`enabled == false` 中に `extra_output_rings[bus_idx]` への書き込みと `xrun_count` 増加を停止し、再有効化時に `ring.reset(true)` を実行してから `MacOsOutputStream::open` を呼び出し、開通失敗時は `extra_output_enabled[bus_idx]` および `output_configs[bus_idx].enabled` を `false` に維持し `self.warnings` へ記録したうえで `Err` を返し、`start_with_config_recoverable` での初期開通失敗時も `extra_output_enabled[bus_idx]` を `false` に設定する。
- `I5`: `PlatformAudioIoDriver::set_input_enabled(input_idx, true)` の再有効化では、制御スレッドから稼働中リングへ直接 `ring.reset(true)` を行わず、`reset_generation` 通知を受けたリアルタイムコンシューマ側の `discard_frames` とスロット再初期化（[ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) の遷移状態を含む）、およびプロデューサ側の `CaptureProducer::reset_for_reconnect` により、前回の `mark_faulted`、ASRC 積分値、およびフェード状態を残留させずにプライミングと立ち上がりフェードを開始し、オーディオコールバック内でヒープ確保とロックを行わない。
- `I6`: `should_reconfigure_clock_plan` および `PlatformAudioIoDriver::set_input_enabled` は、`MacOsDirect` または `MacOsFullDuplex` で運転中にマスター出力と同一物理デバイスの直接入力が有効化または無効化されたときのみクロック計画変更として `FullDuplexCallback` と `OutputCallbackDirect` の再構成を行い、`TimerThread` 運転中および非ダイレクト入力ではハードウェア再構成を行わず既存ストリームを継続する。

境界となる入力と期待動作の対応は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `inputs.len() == 32` および `inputs.len() == 33`（または出力 `33` 件）を各 `validate`、`AudioGraph::from_config`、`AudioGraph::from_snapshot`、`EngineReconciler::diff` へ渡す | `32` は通過し、`33` は `TooManyDevices`（または `EngineError::InvalidConfig`）で拒否される | `I1` |
| `outputs.len() == 33` で `PlatformAudioIoDriver::start_with_config_recoverable` または `start_timer_fallback` を呼び、`VirtualShmIo::new` に超過仮想ルートを渡す | 起動はいずれも `Err((_, EngineError::InvalidConfig(_)))` を返し、`VirtualShmIo::new` は切り捨て件数を返して `warnings` に記録される | `I1` |
| トリガー入力の `gain_db = -24.0` を設定し、レガシー経路と `compiled_graph` 経路で同一入力を処理する | 両経路でダッキング減衰量が一致し、トリガーフェーダー `0.0 dB` 時とも等しくなる | `I2` |
| 仮想入力を `enabled = false` で起動し、`set_input_enabled(idx, false)` 中に SHM へ非ゼロ波形を書いて `pump_inputs` を呼び、その後 `set_input_enabled(idx, true)` で再有効化して新波形を書く | 無効中は `write_pos` が進まず無音が保たれ、再有効化後は無効期間中の残留データが破棄されて再有効化後の新波形のみが出力へ通過する | `I3` |
| 追加物理出力を `set_output_enabled(idx, false)` 中に複数ブロック処理し、存在しない UID で `set_output_enabled(idx, true)` または `start_with_config_recoverable` を呼ぶ | 無効中は出力リング `write_pos` と `xrun_count` が増えず、開通失敗時は `extra_output_enabled[idx] == false` を維持し `Err` を返し `warnings` に記録される | `I4` |
| `mark_faulted` 済みかつ未読サンプルと非ゼロ `integral`（および [ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) の遷移状態）を持つ入力スロットへ `reset_generation` 通知と `reset_for_reconnect` を行う | 制御スレッドの `ring.reset` なしでコンシューマ側が残留フレームを破棄し、`peer_alive == true`、`integral == 0.0`、初期遷移状態に復帰して次ブロックで再プライミングが走る | `I5` |
| 同一デバイス入力の有効化または無効化前後で `compute_updated_clock_plan` と `should_reconfigure_clock_plan` を評価する（`TimerThread` 運転中を含む） | `MacOsDirect` / `MacOsFullDuplex` 間では再構成ありと判定され、`TimerThread` 運転中および非ダイレクト入力では再構成なしとしてストリームを継続する | `I6` |

## 受けいれ条件

- `A1`: `32` 件の入出力が受理され、`33` 件目の入力または出力を含む `VoxidConfig`、`config::MixerSnapshot`、`mixer::MixerSnapshot`、`ConfigProfile`、`AudioGraph::from_config`、`AudioGraph::from_snapshot`、`EngineReconciler::diff`、`PlatformAudioIoDriver::start_with_config_recoverable`、および `PlatformAudioIoDriver::start_timer_fallback` がいずれも明示的エラーを返すこと、ならびに `VirtualShmIo::new` の超過ルート切り捨て件数が `warnings` へ記録されることを自動テストで確認する。
- `A2`: `AudioGraph` のレガシー経路と `compiled_graph` 経路で、トリガー入力にフェーダー減衰や DCA グループゲインを設定した状態でも同一のダッキング減衰曲線になることを自動テストで確認する。
- `A3`: `VirtualShmIo` が非 RT の初期化時にプロデューサを解決し、無効状態の仮想入力から SHM 読み出しおよびリング書込を行わないこと、かつ有効化後に `reset_generation` 通知と `pump_inputs` 内リセットを経て音声が通ることを自動テストで確認する。
- `A4`: `PlatformAudioIoDriver::set_output_enabled` が無効中の出力リング書込停止、再開前のリングリセット、ならびに `set_output_enabled` および `start_with_config_recoverable` での `MacOsOutputStream::open` 失敗時に `extra_output_enabled[idx] == false` を維持し `Err` 返却と `warnings` 記録を満たすことを自動テストで確認する。
- `A5`: `CaptureProducer::reset_for_reconnect` と RT コンシューマ側の `reset_generation` 検知によるリング残留破棄および `CaptureSlot` 初期化（[ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) の遷移状態を含む）により、`mark_faulted` や ASRC 積分値蓄積の後でも競合やヒープ確保なしで正常に再プライミングおよびフェード復帰することを `CountingAllocator` 下の自動テストで確認する。
- `A6`: 同一物理デバイス入力の有効化と無効化で `compute_updated_clock_plan` と `should_reconfigure_clock_plan` が `true` を返し、非ダイレクト入力では `false` を返すこと、および `PlatformAudioIoDriver::set_input_enabled` が `TimerThread` 運転中や非ダイレクト入力時に既存ストリームを維持し `MacOsDirect` / `MacOsFullDuplex` のダイレクト入力変化時にのみ再構成経路へ入ることを自動テストで確認する。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0187_i<番号>_a<番号>_<内容>` の形式で `#[ignore]` なしに実装する。

- `crates/voxid/tests/adr0187_engine_io_remaining_bugs.rs`（新規結合テスト）:
  - `adr0187_i1_a1_rejects_more_than_32_inputs_or_outputs`: `32` 件の境界成功と `33` 件の `VoxidConfig::validate`、`config::MixerSnapshot::validate`、`mixer::MixerSnapshot::validate`、`ConfigProfile::validate`、`AudioGraph::from_config`、`AudioGraph::from_snapshot`、`EngineReconciler::diff`、`PlatformAudioIoDriver::start_with_config_recoverable`、および `PlatformAudioIoDriver::start_timer_fallback` の拒否を検証する。
  - `adr0187_i2_a2_ducking_detection_matches_between_legacy_and_compiled_graph`: トリガー入力の `gain_db = -24.0`、パン偏り、および DCA グループ減衰がある条件で、`AudioGraph` のレガシー経路と `compiled_graph` 経路のターゲット出力減衰が一致することを検証する。
  - `adr0187_i5_a5_capture_reconnect_resets_fault_asrc_and_slot_with_zero_alloc`: `mark_faulted` 実行、非ゼロ `integral` 蓄積、および未読サンプル残留（ならびに [ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) の遷移状態）を持つスロットに対して、`reset_generation` 通知、コンシューマ側 `sync_reset_generations` / `consume_slots` による残留破棄、およびプロデューサ側 `reset_for_reconnect` を行い、`CountingAllocator` 計測下でヒープ確保 `0` 回のまま `peer_alive` 復帰、再プライミング、および立ち上がりフェードが動作することを検証する。
  - `adr0187_i6_a6_clock_plan_reconfigure_detects_direct_input_transitions`: 同一物理デバイスの入力有効化および無効化で `compute_updated_clock_plan` と `should_reconfigure_clock_plan` が `true` を返し、非ダイレクト入力では `false` を返すこと、および `TimerThread`（`TimerFallback`）運転中の非ダイレクト入力および同一デバイス入力の切替がハードウェア再構成を行わずストリームを継続することを検証する。
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) 内の `#[cfg(test)]` ユニットテスト（非公開型 `VirtualShmIo`、共有フラグ、および `extra_output_enabled` へ直接アクセスして決定論的に検証）:
  - `adr0187_i1_a1_virtual_shm_records_truncation_warnings`: `VirtualShmIo::new` に `SHM_ARENA_INPUT_SLOTS` または `SHM_ARENA_OUTPUT_SLOTS` を超える仮想ルートを渡したとき、切り捨て件数が返され `warnings` に記録されることを検証する。
  - `adr0187_i3_a3_virtual_shm_skips_disabled_input_and_resolves_producer_at_init`: `VirtualShmIo::new` で無効な仮想入力の SHM 読み出しが行われず、`enabled` フラグと `reset_generation` の動的更新により無効期間中の残留データを破棄して再有効化後の新音声のみが通過し、かつ `pump_inputs(&mut self, frames)` が `pool.producer` を呼ばないことを検証する。
  - `adr0187_i4_a4_output_enabled_gates_ring_writes_resets_ring_and_reports_errors`: `extra_output_enabled` が `false` の間は `process_single_chunk` がリングへ書き込まず `xrun_count` が増えないこと、再有効化時に `ring.reset(true)` が呼ばれること、ならびに macOS で無効 UID を渡した `set_output_enabled(idx, true)` および `start_with_config_recoverable` が `extra_output_enabled[idx] == false` を維持し `Err` と `warnings` を返すことを検証する。

## トレードオフ

32 デバイスを超える設定を `check_mixer_state` および `mixer::MixerSnapshot::validate` で拒否する方式は、従来の「暗黙に無視して動く」動作と異なり 33 件目を含む構成をエラーにする。
しかし、サイレントな音声欠落は原因特定が極めて困難であり、SHM アリーナおよびゼロアロケーション配列の上限を仕様として明確に検証する方が安全性と予測可能性の面で優れる。
将来 32 デバイス超へ拡張する場合は、固定長スライスと SHM スロット数の拡張を扱う別 ADR で明示的に引き上げられる。

ダッキング検出位置を加工前 `inputs` に統一する方式では、トリガー入力のフェーダーを下げてもダッキングが作動し続け、トリガー入力のフェーダーや `channel_mode` の調整には連動しない。
一方で、追加のプリフェーダースクラッチバッファやコピー処理を増やさずに `AudioGraph` のレガシー経路、`compiled_graph` 経路、および `CompiledAudioGraph` 単体呼び出しの 3 経路を完全に一致させられる利点がある。

`set_input_enabled` で同一物理デバイスの直接入力が切り替わる場合のみストリームを再構成する方針は、その瞬間に限って短い再起動フェードを伴う。
それでも、非ダイレクト入力やシステム音声および仮想入力の切替ではマスター出力を一切止めずに [ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) を守りつつ、同一デバイス入力時のハードウェア占有と `FullDuplexCallback` 不整合を確実に解消できる。

## 参考文献

- [コードベース全体監査およびグラフ `node_index` ズレによる出力無音および急変バグ調査](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md)
- [ADR 0022: ハードウェアコールバック直接駆動と同一デバイス全二重 AUHAL による低遅延オーディオ I/O](0022-callback-driven-low-latency-audio-io.md)
- [ADR 0025: 異種クロック入力間の適応型サンプルレート追従 (ASRC) と最小リング充填量の維持](0025-adaptive-asrc-for-async-inputs.md)
- [ADR 0039: サイドチェインダッキングのルーティングとリアルタイム DSP](0039-sidechain-ducking-routing-and-dsp.md)
- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0140: 無効入力の非オープン化、FullDuplex 異レート修正、低遅延 VC 配線、および ADR 0134 と既存音声不変条件の整合](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)
- [ADR 0145: `GuiEngineBridge` の SHM 隔離誤判定の解消と `io_driver` への `ShmArena` 配線](0145-fix-bridge-shm-isolation-and-io-arena-wiring.md)
- [ADR 0155: グラフ `node_index` ズレ解消とグループおよびスナップショットのライブ更新整合化](0155-fix-graph-node-index-offset-and-group-live-ops.md)
- [ADR 0156: CompiledNode のクリックレスランプとバイパス統一、BinauralPanner 状態リセット、および Bridge/IPC 状態同期の修正](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [ADR 0160: マスター出力と同一デバイスへの重複出力ストリーム生成の防止](0160-prevent-duplicate-master-output-stream.md)
- [ADR 0180: バッファサイズ切替時のノイズ発生、`DEGRADED` 誤表示、および遅延指標ゼロ化の修正](0180-buffer-size-switch-crackling-and-degraded-io.md)
- [ADR 0182: 常駐デーモンの診断ログ出力、ローテーション、および参照コマンド](0182-daemon-diagnostics-log-output.md)
- [ADR 0183: キャプチャリング境界クロスフェードおよび ASRC バースト平滑化](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md)
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)
- [crates/voxid/src/mixer/snapshot.rs](../../crates/voxid/src/mixer/snapshot.rs)
- [crates/voxid/src/mixer/types.rs](../../crates/voxid/src/mixer/types.rs)
- [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs)
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs)
