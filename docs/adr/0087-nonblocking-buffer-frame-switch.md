# ADR 0087: Buf ボタン押下時のバッファサイズ切替の非同期化とエラー復帰

Status: proposed

## 文脈

[ADR 0023](0023-hardware-buffer-size-and-latency-metrics.md) により、voxid の GUI は `64`、`128`、`256`、および `512` フレームのバッファサイズプリセット切替ボタン（`Buf:`）を備えている。
続いて [ADR 0082](0082-top-bar-buf-and-show-voice-layout.md) が `Buf:` ボタン群を波形ツールバー（`waveform-toolbar`）へ移し、利用者が 2D 波形と遅延表示を見ながらバッファサイズを切り替えられる導線を整えた。

しかし、現在の `Buf:` ボタン押下経路は、重いオーディオドライバの停止と再構築を GPUI のメインスレッド上で同期実行している。
具体的には、クリックハンドラから呼ばれる `GuiEngineBridge::set_buffer_frames` が `PlatformAudioIoDriver::stop()`、CoreAudio AUHAL や Process Tap の破棄と再生成、`kAudioDevicePropertyBufferFrameSize` の設定、および `save_config_now()` のディスク同期を同じスレッドで完了まで待機する。

この同期実行により、切替中は GPUI のイベントループと 33 ms 周期の `tick_ui()` タイマが停止し、2D 波形描画の一時停止や画面の固まりが発生する。
加えて、現在の `start_with_config` は失敗時に所有する `AudioGraph` を破棄し、`set_buffer_frames` もその戻り値を無視しているため、デバイス未接続時や再初期化失敗時にエラー通知が出ず波形処理も復旧できない。

そのため本 ADR では、重いドライバ停止と再構築処理をバックグラウンドスレッドへ分離し、`tick_loading()` による結果回収、二重押下防止、事前確保済みバッファ範囲でのゼロアロケーション保証、および失敗時の安全な復帰手順を定める。

## 調査した事項

`main` ブランチ（コミット `3cb8091`）および `.worktrees/adr-proposals`（コミット `2e37d03`）の関連実装を調査し、以下の事実を確かめた。
なお、以下の行番号および [ADR 0062](0062-async-driver-install-nonblocking-ui.md)、[ADR 0067](0067-async-voice-calibration-nonblocking-ui.md)、[ADR 0072](0072-immediate-config-save-on-edit.md)、ならびに [ADR 0082](0082-top-bar-buf-and-show-voice-layout.md) の存在は `main` ブランチ（`3cb8091`）を基準としている。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8164-L8180) の `render_center_pane` は、`waveform-buffer-presets` 内に `buffer-preset-{64,128,256,512}` ボタンを描画し、クリック時に `this.apply_buffer_frames(preset)` と `cx.notify()` を呼んでいる。進行中のボタン無効化や二重クリック防止ガードは存在しない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L3777-L3783) の `VoxidApp::apply_buffer_frames` は非公開メソッドであり、`bridge.set_buffer_frames(buffer_frames)` を同期呼び出しして `Ok(status)` のときだけ `self.state.audio_status = status` を更新し、`Err` を `self.last_error` へ記録していない。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L518-L560) の `GuiEngineBridge::set_buffer_frames` は、設定検証と無変更判定の後、ネイティブ Unix 環境で `self.io_driver.take()` から `driver.stop()?` を呼び、`self.config.audio.buffer_frames` と `AudioEngineRuntime::update_buffer_frames` を更新し、`graph.set_max_block_frames(buffer_frames as usize)` の後に `PlatformAudioIoDriver::new(buffer_frames as usize)` と `let _ = new_driver.start_with_config(graph, &self.config)` を同期実行し、最後に `let _ = self.save_config_now()`（`vfs::save_config` 内の `File::sync_all`）を実行している。
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L627-L958) の `PlatformAudioIoDriver` は `Send` を実装する。`stop()` は `TimerThread` の `JoinHandle::join()`、または `MacOsDirectOutputDriver::stop` と `MacOsFullDuplexStream::stop` を実行しつつ `_keep_inputs`（`MacOsInputStream` と `MacOsProcessTapStream`）および `_keep_extra_outputs`（`MacOsOutputStream`）をドロップする。
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L769-L911) の `PlatformAudioIoDriver::start_with_config` は `graph: AudioGraph` を値渡しで受け取る。`IoClockMode::OutputCallbackDirect` または `IoClockMode::FullDuplexCallback` の macOS 経路（827〜897 行目）では、`graph` を `DirectCallbackProcessor::from_plan` へ移した後に `MacOsFullDuplexStream::open` または `MacOsDirectOutputDriver::open` を呼ぶため、デバイス未接続などで `open` が `Err` を返すと `graph` がそのまま破棄される。
- [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L362-L408) の `configure_device_buffer_and_query_metrics` は、ストリーム開始時に `AudioObjectSetPropertyData` で `kAudioDevicePropertyBufferFrameSize` を設定し、`AudioObjectGetPropertyData` で実適用フレーム数、デバイス遅延、およびセーフティオフセットを取得する。一方、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L150-L227) の `DirectCallbackProcessor` と [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L294-L327) の `CaptureBridgePool` は、構築時の `block_frames` に合わせて `out_bufs`、`monitor_buf`、`out_interleaved`、`read_scratch`、`stereo_scratch`、`AsrcConfig`、および SPSC リング容量を確保しており、実行中の `block_frames` 動的拡張経路を持たない。
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L331-L565) の `AudioGraph::from_config` および `from_snapshot` は、作業バッファ群（`file_scratch`、`bgm_scratch`、`se_scratch_per_queue`、`scratch`、`monitor_buffer`、`recording_scratch`、`bus.buffer`、`inp.compiled_scratch`、`input_duck_gains`、`output_duck_gains`）を起動時の `max_block_frames.max(128)` 長で確保している。そのため、`set_max_block_frames`（672〜708 行目）および [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1234-L1255) の `CompiledAudioGraph::set_max_block_frames` は、より大きいブロックサイズへの変更時に `Vec::resize` によるヒープ再割り当てを行う。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1318-L1333) の `tick_loading()` は `UI_TICK_INTERVAL_MS`（33 ms）周期の `tick_ui()` から呼ばれ、`std::sync::mpsc::Receiver` の `try_recv()` で非同期処理の結果を回収し、`LoadingTracker`（500 ms しきい値、[ADR 0018](0018-non-blocking-ui-and-loading-threshold.md)）の完了処理と `cx.notify()` 用フラグ返却を行っている。
- [ADR 0072](0072-immediate-config-save-on-edit.md)（70 行目、143 行目）は、`set_buffer_frames` を明示的確定操作として即時保存（`save_config_now()` により先行の `pending_save` もまとめて永続化し `pending_save == false` へ戻す）の対象に定めており、また `GuiEngineBridge::shutdown` と `Drop` で未保存状態を失わないことを要求している。

## 実装すること

本 ADR では、メインスレッドを一切ブロックせずにバッファサイズを切り替え、失敗時も波形と UI が固まらずにエラー通知へ復帰するため、以下の 4 点を実装する。

### 1. バックグラウンドスレッドでの非同期ドライバ切替と `tick_loading()` 回収

ネイティブ Unix 環境（`#[cfg(not(target_family = "wasm"))]`）かつ `RuntimeMode::EmbeddedInGui` で `sync_buffer_switch == false` の場合、重い `PlatformAudioIoDriver` の停止と再起動を専用のバックグラウンドスレッド（ワーカースレッド）へ移す。
既存の [ADR 0062](0062-async-driver-install-nonblocking-ui.md) および [ADR 0067](0067-async-voice-calibration-nonblocking-ui.md) と同じ単一スレッド回収モデルを採用することで、メインスレッド側の 33 ms タイマ（`tick_ui` と `tick_waveform`）と操作応答を保ったまま `LoadingTracker` の 500 ms スピナー表示も機能させる。

`VoxidApp::apply_buffer_frames(buffer_frames)`（外部テストからも呼べるよう `pub` 化する）は、先頭で `self.is_buffer_switch_in_progress()` と `self.bridge.is_none()` を検査し、該当する場合は早期リターンする。
次に `AudioSettings::is_valid_buffer_frames(buffer_frames)` と `VoxidConfig::validate` で設定上の目標フレーム数 `buffer_frames`（`VoxidConfig.audio.buffer_frames`）を検証し、不正値であればワーカースレッドを起動せず `self.last_error = Some(...)` を設定して戻る。
現在の `bridge.config().audio.buffer_frames == buffer_frames` かつ待機中でない場合は、無変更として即座に戻る。

有効な新規値が指定されたとき、`VoxidApp` は `self.state.loading_tracker.start(format!("Switching buffer to {buffer_frames}"), now_ms, false)` で `buffer_switch_op_id` を開始し、`buffer_switch_target_frames = Some(buffer_frames)` を記録する。
続いて `GuiEngineBridge::begin_buffer_frames_switch(buffer_frames)` が `self.io_driver.take()`（および未開始で `runtime` 側に残っている場合は `rt.take_graph()`）と `self.config` の複製を取り出し、`std::sync::mpsc::channel` を用いてワーカースレッドを起動する。
`GuiEngineBridge` は結果受信端 `rx` とスレッドハンドル `join_handle` を `self.pending_buffer_switch` に保持したうえで `Ok(true)` を返して即座にメインスレッドを解放し、他方で `RuntimeMode::AttachedClient`、`wasm32`、または `sync_buffer_switch == true` の場合は同一呼び出し内で同期 `set_buffer_frames` を完了させて `Ok(false)` を返す。

```text
apply_buffer_frames(next_frames)
  ├─ 検証NG / bridgeなし / 進行中 / 同一値 ──► 即座に復帰（不正時は last_error 設定）
  ├─ 同期経路（AttachedClient / wasm / sync_buffer_switch）──► set_buffer_frames 完了
  └─ 非同期開始: io_driver.take() + config複製をワーカースレッドへ移動
       │
       ├─ Worker: old_driver.stop() ──► set_max_block_frames(next_frames)
       │          ──► new_driver.start_with_config_recoverable(graph, next_cfg)
       │          └─ 失敗時: prev_frames または TimerFallback へ graph を復旧しエラー付で返却
       ▼ (mpsc::channel)
tick_loading() ──► poll_buffer_switch() ──► bridge.poll_buffer_frames_switch()
                     ├─ Pending       ──► false (500ms超過ならスピナー表示は true)
                     ├─ Switched      ──► save_config_now + audio_status 更新 + last_error = None ──► true
                     ├─ RolledBack    ──► 復旧ドライバ装着 + config は前値維持 + last_error 設定 ──► true
                     └─ Disconnected  ──► 進行中解除 + last_error = Some(...) ──► true
```

ワーカースレッドの完了後、`tick_loading()` の先頭で呼ばれる `VoxidApp::poll_buffer_switch(&mut self) -> bool` が `bridge.poll_buffer_frames_switch()` を通じて `try_recv()` で結果を回収する。
未完了（`BufferSwitchPoll::Pending`）の間は何も変更せず `false` を返し、結果受信またはチャネル切断（`TryRecvError::Disconnected`）を検知した時点で `buffer_switch_op_id` を `loading_tracker.finish(op_id)` で終了し、`buffer_switch_target_frames` を `None` へ戻し、`self.state.audio_status` と `self.last_error` を更新して `true` を返す（`cx.notify()` を誘発する）。

### 2. 事前確保済みバッファ範囲での動作と RT ゼロアロケーション保証

[ADR 0023](0023-hardware-buffer-size-and-latency-metrics.md) の `MAX_BUFFER_FRAMES`（`4096`）まで任意の有効値へ切り替えてもヒープ再割り当てを起こさないよう、`AudioGraph::from_snapshot`、`AudioGraph::from_config`（`se_scratch_per_queue` を含む）、および `CompiledAudioGraph::compile` は、内部作業バッファの確保長を `MAX_BUFFER_FRAMES as usize`（`4096` フレーム）で事前確保する。
このとき、グラフの稼働ブロック上限 `self.max_block_frames`（`AudioGraph::max_block_frames`）自体は要求値（`MIN_BUFFER_FRAMES..=MAX_BUFFER_FRAMES` の範囲へクランプした値）に設定し、実際の処理フレーム数だけを `self.max_block_frames` で制御する。

あわせて `AudioGraph::set_max_block_frames` と `CompiledAudioGraph::set_max_block_frames` は、渡された `max_block_frames` を `MIN_BUFFER_FRAMES as usize`（`64`）以上かつ確保済み全作業バッファ長の最小値以下にクランプして `self.max_block_frames` を更新する。
これにより、`64` で起動したエンジンを後から `512` や `4096` へ切り替えても `Vec::resize` による再確保が発生せず、万一テスト等で小容量バッファのグラフが渡された場合も境界外アクセスを防げる。
また `AudioGraph` のコマンド列にも `EngineCommand::SetMaxBlockFrames(u32)` を定義し、RT オーディオスレッド上の `drain_commands()` でもヒープ再割り当てを行わず事前確保範囲内にクランプする無割り当て更新を行えるようにする。

`PlatformAudioIoDriver::new(buffer_frames)` と `DirectCallbackProcessor::from_plan` は、ワーカースレッド上（CoreAudio ストリームが停止している間かつ RT コールバック開始前）で構築される。
そのため、オーディオコールバック開始後の RT オーディオスレッド上ではヒープ割り当て、ロック、およびファイル I/O を一切発生させない。

### 3. 設定の保存（[ADR 0072](0072-immediate-config-save-on-edit.md) 整合）と終了時回収

切替中の設定整合を保つため、ワーカースレッドは `config.toml` へ書き込まない。
切替が成功してメインスレッドの `poll_buffer_frames_switch()` が新しい `PlatformAudioIoDriver` を回収したときにのみ、`complete_buffer_frames_switch` が `self.config.audio.buffer_frames` と `AudioEngineRuntime::update_buffer_frames` を更新したうえで `self.save_config_now()` を実行する。

この順序により、切替待機中に他のパラメータ編集で `pending_save == true` が立っていた場合も、メインスレッド上の最新の `self.config` を失わずにまとめて `config.toml` へアトミック保存し、`pending_save == false` へ確定できる（[ADR 0072](0072-immediate-config-save-on-edit.md) `I3` 整合）。
逆に切替が失敗した場合は `save_config_now()` を呼ばず、未保存の他編集の `pending_save` を消さずに `buffer_frames` だけを失敗前の値へ保つ。

また、非同期切替の進行中にウィンドウクローズまたはアプリ終了が発生した場合に備え、`GuiEngineBridge` 自身が `pending_buffer_switch`（`rx` と `join_handle`）を所有する。
これにより、`VoxidApp::drop` を経由しない直接の `GuiEngineBridge::shutdown()` や `Drop for GuiEngineBridge` の呼び出し時でも、進行中ワーカースレッドの終了を待機して回収した `io_driver` と `AudioGraph` を安全に停止してから `flush_pending_save()` を実行でき、孤立した CoreAudio ストリームや未保存設定を残さない。

### 4. 二重押下防止、エラー通知復帰、および回復可能 `start_with_config`

`VoxidApp` に `is_buffer_switch_in_progress(&self) -> bool` を追加し、`self.buffer_switch_op_id.is_some()` または `self.bridge.as_ref().is_some_and(GuiEngineBridge::has_pending_buffer_switch)` が真である間は `true` を返す。
`waveform-buffer-presets` の描画では、`self.is_buffer_switch_in_progress()` が `true` の間、すべてのプリセットボタン（`buffer-preset-{64,128,256,512}`）を `pill_button_disabled`（`.on_click` なし、最小ターゲットサイズ維持）で描画して二重押下を防ぐ。

さらに、`PlatformAudioIoDriver` に `start_with_config_recoverable(&mut self, graph: AudioGraph, config: &VoxidConfig) -> Result<(), (AudioGraph, EngineError)>` を追加し、デバイス未接続や CoreAudio `open` エラー時にも消費した `AudioGraph` を `Err((graph, err))` として呼び出し元へ返却できるようにする（既存の `start_with_config` は互換ラッパーとして維持する）。
切替ワーカースレッドで `new_driver.start_with_config_recoverable(graph, &next_config)` が失敗した場合は、まず直前の設定（`prev_frames`）での再起動を試み、物理出力デバイス自体が抜去されてそれも失敗した場合は `TimerFallback` モードで `AudioGraph` を継続駆動するフォールバックドライバを起動したうえで、元の失敗理由 `EngineError` を伴う復旧結果（`RolledBack`）を返す。

メインスレッドの `poll_buffer_switch()` は、成功時に `self.last_error = None` を設定し、失敗、ロールバック、およびチャネル切断時には `self.last_error = Some(err_msg)` を設定して `self.state.audio_status` を最新化する。
あわせて、`render_top_bar` の `top-bar-status-row`（`audio-status-label` より後方の位置、`.when_some` 条件付き）にエラー通知バッジ `top-bar-error-banner` を表示できるようにし、エラー未発生時は [ADR 0082](0082-top-bar-buf-and-show-voice-layout.md) の `audio-status-label` 左端配置を崩さず、失敗時は利用者が画面上でもエラー復帰を視認できるようにする。

## 実装しないこと

- 既存の同期 `GuiEngineBridge::set_buffer_frames` シグネチャの削除（[crates/voxid-gui/tests/adr0023_gui_buffer_latency.rs](../../crates/voxid-gui/tests/adr0023_gui_buffer_latency.rs) との互換および `wasm32` / `AttachedClient` / 同期テストフォールバック経路として維持する）。
- CoreAudio ストリーム（`MacOsDirectOutputDriver`、`MacOsFullDuplexStream`、および `MacOsProcessTapStream`）を停止せずに稼働中のまま `kAudioDevicePropertyBufferFrameSize` と `DirectCallbackProcessor` のリング群を動的に組み替えるホットスワップ実装（後述のトレードオフ参照）。
- バッファサイズ変更の途中キャンセル機能（`loading_tracker.start` の `cancellable` は `false` とする）。
- `RuntimeMode::AttachedClient` から別プロセスデーモンへ IPC 経由でバッファサイズ変更を要求する新規 `IpcRequest` の追加。

## 型とデータ構造

### `crates/voxid/src/io.rs`

`PlatformAudioIoDriver` に、起動失敗時に `AudioGraph` を失わない回復可能メソッドと `TimerFallback` 復旧メソッドを追加する。

```rust
impl PlatformAudioIoDriver {
    /// `config` に従って音声 I/O を開始する。
    /// 失敗時は所有していた `AudioGraph` を返却する。
    pub fn start_with_config_recoverable(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
    ) -> Result<(), (AudioGraph, EngineError)>;

    /// 物理出力デバイスのオープンに失敗した際、`TimerFallback` のみで `AudioGraph` の
    /// メータリングと内部処理を継続させる。
    pub fn start_timer_fallback(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
    ) -> Result<(), (AudioGraph, EngineError)>;
}
```

### `crates/voxid/src/engine/mod.rs`

`EngineCommand` にブロックサイズ上限の無割り当て更新用コマンドを追加する。

```rust
pub enum EngineCommand {
    // 既存バリアントは省略
    SetMaxBlockFrames(u32),
}
```

### `crates/voxid-gui/src/bridge.rs`

`GuiEngineBridge` に非同期バッファ切替の開始、ポーリング回収、および終了時回収のための型とメソッドを追加する。

```rust
/// バックグラウンドスレッドで実行したバッファサイズ切替の結果。
pub enum BufferSwitchOutcome {
    /// 新しい `buffer_frames` での再起動に成功した。
    Switched {
        buffer_frames: u32,
        driver: voxid::io::PlatformAudioIoDriver,
    },
    /// 新設定の起動に失敗したため、`restored_frames`（または `TimerFallback`）へ復旧した。
    RolledBack {
        restored_frames: u32,
        driver: Option<voxid::io::PlatformAudioIoDriver>,
        error: String,
    },
}

/// 進行中の非同期バッファサイズ切替を回収するためのハンドル。
pub struct PendingBufferSwitch {
    pub target_frames: u32,
    pub rx: std::sync::mpsc::Receiver<BufferSwitchOutcome>,
    pub join_handle: Option<std::thread::JoinHandle<()>>,
}

/// `GuiEngineBridge::poll_buffer_frames_switch` の結果。
pub enum BufferSwitchPoll {
    /// ワーカースレッドがまだ実行中である。
    Pending,
    /// 切替に成功し、`config.toml` の即時保存まで完了した。
    Completed(AudioEngineStatus),
    /// 起動失敗から元設定または `TimerFallback` へ復旧した。
    FailedRecovered {
        status: AudioEngineStatus,
        error: String,
    },
    /// ワーカースレッドが結果を送信せずに切断された。
    Disconnected(String),
}

pub struct GuiEngineBridge {
    // 既存フィールドは省略
    #[cfg(all(unix, not(target_family = "wasm")))]
    pending_buffer_switch: Option<PendingBufferSwitch>,
}

impl GuiEngineBridge {
    /// 非同期バッファサイズ切替が進行中であれば `true` を返す。
    #[must_use]
    pub fn has_pending_buffer_switch(&self) -> bool;

    /// 非同期で `PlatformAudioIoDriver` の停止と再構築を開始したときは `Ok(true)`、
    /// `AttachedClient` や `wasm32` で同期完了したときは `Ok(false)` を返す。
    pub fn begin_buffer_frames_switch(
        &mut self,
        buffer_frames: u32,
    ) -> Result<bool, EngineError>;

    /// 進行中の非同期切替を非ブロッキングで確認し、完了時はブリッジ状態と設定へ反映する。
    pub fn poll_buffer_frames_switch(&mut self) -> Option<BufferSwitchPoll>;

    /// テスト向けに非同期バッファ切替の待機チャネルを注入する。
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn inject_buffer_switch_rx_for_test(
        &mut self,
        target_frames: u32,
        rx: std::sync::mpsc::Receiver<BufferSwitchOutcome>,
    );
}
```

### `crates/voxid-gui/src/app.rs`

`VoxidApp` に非同期バッファ切替の公開ハンドラ、UI 側の進行中状態、およびテスト用補助メソッドを追加する。

```rust
pub struct VoxidApp {
    // 既存フィールドは省略
    pub buffer_switch_op_id: Option<OperationId>,
    pub buffer_switch_target_frames: Option<u32>,
    sync_buffer_switch: bool,
}

impl VoxidApp {
    /// `Buf:` プリセットまたは設定変更から `buffer_frames` への切替を開始する。
    pub fn apply_buffer_frames(&mut self, buffer_frames: u32);

    /// バッファサイズの非同期切替が進行中であるとき `true` を返す。
    #[must_use]
    pub fn is_buffer_switch_in_progress(&self) -> bool;

    /// 完了した非同期バッファサイズ切替の結果を回収し、UI 更新が必要なら `true` を返す。
    pub(crate) fn poll_buffer_switch(&mut self) -> bool;

    /// テスト向けに同期フォールバック実行を切り替える。
    pub fn set_sync_buffer_switch_for_test(&mut self, enabled: bool);

    /// テスト向けに非同期バッファ切替の開始状態と受信チャネルを注入する。
    #[cfg(not(target_family = "wasm"))]
    pub fn inject_buffer_switch_rx_for_test(
        &mut self,
        target_frames: u32,
        rx: std::sync::mpsc::Receiver<crate::bridge::BufferSwitchOutcome>,
    );
}
```

## 不変条件

- `I1`: 非 `wasm` 環境かつ `sync_buffer_switch == false` で有効かつ現在値と異なる `buffer_frames` に対して `apply_buffer_frames(buffer_frames)` を呼ぶと、ドライバの停止と再起動完了を待たずに呼び出し元スレッドへ即座に復帰して `is_buffer_switch_in_progress() == true` かつ `loading_tracker.active_count() >= 1` となり、進行中の再呼び出しは無視され、`waveform-buffer-presets` 内の `buffer-preset-{64,128,256,512}` はすべて `pill_button_disabled`（`.on_click` なし）として描画される。
- `I2`: `AudioGraph` と `CompiledAudioGraph` の作業バッファは構築時に `MAX_BUFFER_FRAMES`（`4096`）フレーム分が事前確保され、`set_max_block_frames(frames)` は任意の有効値（`64..=4096` の 2 の累乗値）に対して内部バッファ容量を増やさず事前確保済み範囲内でブロック上限を更新し（RT オーディオスレッド上のヒープ割り当ても 0 回）、非同期切替成功時の `tick_loading()` 回収で新しい `PlatformAudioIoDriver` を装着して先行の `pending_save` とともに `config.toml` へ即時保存し `pending_save == false` を確定する。
- `I3`: 不正な `buffer_frames`（`64..=4096` 範囲外や非 2 の累乗値）、`bridge == None`、同一値指定、ドライバ起動失敗（物理出力デバイス未接続や OSStatus エラーを含む）、およびワーカースレッド切断（`TryRecvError::Disconnected`）のいずれにおいても、`is_buffer_switch_in_progress()` と `loading_tracker` の進行中状態は必ず解除され、失敗時は `AudioGraph` を破棄せず元の設定または `TimerFallback` で駆動可能な状態へ復旧しつつ失敗値を `config.toml` へ保存せず `last_error = Some(...)`（および `top-bar-error-banner` 表示）へ復帰して UI と波形更新が固まったままにならない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 非同期モードで現在値 `256` に対して `apply_buffer_frames(128)` を 1 回実行し、500 ms 未満および 500 ms 以上で `tick_loading()` を呼ぶ | 呼び出しは即座に復帰し `is_buffer_switch_in_progress() == true` となる。500 ms 未満はスピナー非表示（`false`）、500 ms 以上経過後の `tick_loading()` は `true` を返してスピナーを表示する | `I1` |
| `is_buffer_switch_in_progress() == true` の状態で `apply_buffer_frames(64)` を再実行し、`waveform-toolbar` を描画する | 再実行は無視されて `loading_tracker.active_count()` が増えず、`buffer-preset-{64,128,256,512}` はすべて `pill_button_disabled` かつ `.on_click` なしで描画される | `I1` |
| `buffer_frames = 64` で構築した `AudioGraph`（`CompiledAudioGraph` を含む）に `set_max_block_frames(64)`、`128`、`512`、および境界上限 `4096` を適用して `process_block` を呼ぶ | どの変更でも作業バッファの capacity が増加せず、事前確保長 `4096` の範囲内で要求フレーム数ぶんをゼロアロケーションで処理する | `I2` |
| 先行変更により `pending_save == true` の状態で切替成功結果 `Switched` を受信し `tick_loading()` を実行する | `tick_loading()` が `true` を返し、`is_buffer_switch_in_progress() == false`、`audio_status.block_size_frames` と `io_block_frames()` が新値になり、先行変更と新 `buffer_frames` が即座に `config.toml` へ保存されて `pending_save == false` かつ `last_error == None` になる | `I1`, `I2` |
| 不正値（`0`、`100`、`8192`）、現在と同一値、または `bridge == None` で `apply_buffer_frames` を実行する | ワーカースレッド起動も `loading_tracker` 開始も行わず `is_buffer_switch_in_progress() == false` のまま戻り、不正値時のみ `last_error = Some(...)` が記録される | `I1`, `I3` |
| 存在しない物理出力デバイス UID（未接続状態）で切替を実行するか、`RolledBack` または `TryRecvError::Disconnected` を受けて `tick_loading()` を呼ぶ | `tick_loading()` が `true` を返し、`is_buffer_switch_in_progress() == false`、`AudioGraph` は元設定または `TimerFallback` で稼働維持され、`config.toml` は失敗値へ更新されず `last_error = Some(...)` と `top-bar-error-banner` 表示へ復帰する | `I2`, `I3` |
| `is_buffer_switch_in_progress() == true` かつ `pending_save == true` の状態で `GuiEngineBridge::shutdown()` または `Drop` を呼ぶ | 進行中ワーカースレッドを回収して孤立ドライバを残さず停止し、`pending_save` の変更を `config.toml` へフラッシュする | `I2`, `I3` |

## 受けいれ条件

- `A1` (`adr0087_a1_nonblocking_buffer_switch_and_double_click_guard`): `apply_buffer_frames` がバックグラウンドスレッドで `stop()` と `start_with_config_recoverable()` を実行してメインスレッドを止めず即座に復帰し、500 ms 超過時に `LoadingTracker` スピナーが表示され、進行中は二重押下ガードと `buffer-preset-{64,128,256,512}` の無効化が機能することを検証する。
- `A2` (`adr0087_a2_preallocated_max_block_frames_and_adr0072_persistence`): `AudioGraph` と `CompiledAudioGraph` が `MAX_BUFFER_FRAMES`（`4096`）で事前確保され、`64` から `4096` までの `set_max_block_frames` 変更と `process_block` で再割り当てが発生しないこと、ならびに切替完了時と進行中終了時の保存動作が [ADR 0072](0072-immediate-config-save-on-edit.md) と整合することを検証する。
- `A3` (`adr0087_a3_failure_and_disconnected_device_recovery`): 不正値、存在しないデバイス UID（未接続）、およびワーカースレッド切断時にも `AudioGraph` が破棄されずに復旧し、UI と波形更新が固まらず `last_error` へ通知され、既存の [crates/voxid-gui/tests/adr0023_gui_buffer_latency.rs](../../crates/voxid-gui/tests/adr0023_gui_buffer_latency.rs) と [crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs) が通過することを検証する。

## テスト設計

自動テストは `crates/voxid` 側の単体テストおよび結合テストと、`crates/voxid-gui/tests/adr0087_nonblocking_buffer_switch.rs`（`#[gpui::test]`）で構成し、あわせて既存テストの整合を確認する。

- `adr0087_i2_a2_audio_graph_preallocates_max_buffer_frames_zero_realloc`: [crates/voxid/tests/adr0023_buffer_latency.rs](../../crates/voxid/tests/adr0023_buffer_latency.rs) で `buffer_frames = 64` の `VoxidConfig`（`CompiledAudioGraph` 有効時を含む）から `AudioGraph::from_config` を生成し、内部作業バッファの容量およびポインタ位置を記録したうえで `set_max_block_frames` を `64`、`128`、`512`、`4096` へ順次変更して `process_block` を実行し、全バッファの容量変化ゼロおよびパニックなしの動作を検証する（`I2`, `A2`）。
- `adr0087_i3_a3_start_with_config_recoverable_preserves_graph_on_missing_device`: `crates/voxid` で存在しない `monitor_device` UID を指定して `PlatformAudioIoDriver::start_with_config_recoverable` を呼び、`Err((recovered_graph, err))` で `AudioGraph` が返却され `start_timer_fallback` で引き続き `callbacks_processed` が増えることを検証する（`I3`, `A3`）。
- `adr0087_i1_a1_async_buffer_switch_nonblocking_and_double_click_guard`: `#[gpui::test]` と `inject_buffer_switch_rx_for_test` を用い、`apply_buffer_frames` 後の即座復帰、`is_buffer_switch_in_progress() == true`、500 ms 未満の `tick_loading() == false`、500 ms 経過後の `tick_loading() == true`、進行中の再呼び出し無視、および `VisualTestContext` 描画で `buffer-preset-{64,128,256,512}` が `pill_button_disabled`（クリック不能）になることを検証する（`I1`, `A1`）。
- `adr0087_i1_i2_a1_a2_real_worker_switch_and_adr0072_persistence`: `#[gpui::test]` で実ワーカースレッドによる `buffer-preset-128` 押下を実行し、切替進行中に他設定を変更して `pending_save == true` とした状態から完了時の `tick_loading()` が `true` を返し、`audio_status.block_size_frames == 128`、`io_block_frames() == Some(128)`、`pending_save == false`、`last_error == None`、および `config.toml` への先行変更と `buffer_frames = 128` の即時保存が成立することを検証する（`I1`, `I2`, `A1`, `A2`）。
- `adr0087_i3_a3_error_disconnected_device_and_disconnect_recovery`: 不正値（`100`、`0`、`8192`）、`RolledBack` 結果（未接続デバイス相当）、チャネル切断（`Disconnected`）、および切替進行中の `shutdown()` を検証し、全ケースで進行中フラグと `loading_tracker` が解除され、`RolledBack` と切断時は `last_error.is_some()` と `top-bar-error-banner` 表示へ復帰し、失敗値が `config.toml` へ書かれないことを確かめる（`I2`, `I3`, `A3`）。
- 既存テストの整合確認: [crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs) は `buffer-preset-64` と `buffer-preset-128` クリック直後に同期で `block_size_frames` 更新を期待しているため、実装時は `set_sync_buffer_switch_for_test(true)` または `tick_loading()` ポーリング完了待ちへ更新し、`cargo test -p voxid` と `cargo test -p voxid-gui` を実行する（`A3`）。

手動確認として、macOS 実機で音声入力を有効にして 2D 波形を表示した状態で `Buf:` の `64`、`128`、`256`、および `512` を連続クリックし、切替中も UI 操作や他ペイン描画が固まらないこと、500 ms を超えた場合に上部ステータス行にスピナーが表示されること、存在しない出力デバイス設定時にエラー通知が出てアプリが固まらないことを確かめる。

## トレードオフ

`PlatformAudioIoDriver` を停止せずに稼働中のまま `kAudioDevicePropertyBufferFrameSize` と `EngineCommand::SetMaxBlockFrames` だけで変更する案は、音声出力の瞬断を防げる利点がある。
しかし、`PlatformAudioIoDriver` は macOS コールバック駆動に加えて `TimerThread`（ヘッドレスおよび仮想構成、ならびにテスト環境）も持ち、さらに `DirectCallbackProcessor` と `CaptureBridgePool` のリング容量や `AsrcConfig` 水位は構築時の `block_frames` に依存しているため、全バックエンドと全 SPSC スロットをロックなしで一貫再構成する複雑さが大きい。
加えて、`AudioObjectSetPropertyData(kAudioDevicePropertyBufferFrameSize)` 自体も CoreAudio HAL との同期 IPC を伴うため、メインスレッドで呼べば UI 停止の根本原因が残る。

これに対し、本 ADR が採るバックグラウンドスレッドでの非同期再構築と `tick_loading()` 回収は、切替中の数ミリ秒から数十ミリ秒の音声停止を伴う一方で、既存の [ADR 0062](0062-async-driver-install-nonblocking-ui.md) および [ADR 0067](0067-async-voice-calibration-nonblocking-ui.md) と同じ回収基盤を再利用できる。
さらに、この方式であれば CoreAudio と `TimerThread` の双方でデバイス固有の遅延値（`DeviceLatencyMetrics`）と SPSC リング容量を正確に再計算でき、メインスレッドの非ブロッキング維持と失敗時ロールバックを単純かつ安全に実装できる。

## 参考文献

- [ADR 0018: 非ブロッキング UI 原則と 500 ms ローディング表示しきい値](0018-non-blocking-ui-and-loading-threshold.md)
- [ADR 0022: ハードウェアコールバック直接駆動による低遅延音声 I/O](0022-callback-driven-low-latency-audio-io.md)
- [ADR 0023: ハードウェアバッファサイズ制御と実測推定遅延の可視化](0023-hardware-buffer-size-and-latency-metrics.md)
- [ADR 0033: 条件付き再描画と 30fps スロットリング](0033-gui-conditional-redraw-and-30fps-throttle.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0062: ドライバ導入処理のバックグラウンドスレッド化による非ブロッキング UI 維持](0062-async-driver-install-nonblocking-ui.md)
- [ADR 0067: 声質キャリブレーション処理のバックグラウンドスレッド化による非ブロッキング UI 維持](0067-async-voice-calibration-nonblocking-ui.md)
- [ADR 0072: 全編集操作の 5 秒デバウンス保存統合と終了時確実フラッシュ](0072-immediate-config-save-on-edit.md)
- [ADR 0082: トップバーの Buf 切替の波形ツールバー移動と左寄せ配置への整理](0082-top-bar-buf-and-show-voice-layout.md)
