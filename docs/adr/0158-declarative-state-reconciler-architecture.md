# ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行

Status: superseded {"changes":[{"part":"実装すること / 3. 最小差分コミット（`EngineReconciler::diff`）","by":["docs/adr/0252-swap-track-lists-without-reopening-audio-devices.md"],"kind":"supplement","note":"BGM とフォーリーの曲の一覧だけが変わるときは、requires_stream_rebuild を偽にし、音声機器を開き直さずに一覧を差し替える。"},{"part":"取り消しの履歴が VoxidConfig の控えだけを持つこと","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 で、逆向きの PlayerEdit の列も持つ。"},{"part":"実装すること / 3. 最小差分コミット（`EngineReconciler::diff`）","by":["docs/adr/0279-add-inputs-without-stopping-other-streams.md"],"kind":"supplement","note":"機器の入力の追加、削除、選び直しでは、計画 InputTopology を返す。"}],"depends":["docs/adr/0155-fix-graph-node-index-offset-and-group-live-ops.md","docs/adr/0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md"]}

## 文脈

従来の voxid は、ミキサーおよびオーディオグラフの状態を 3 箇所に重複して保持し、個別の UI ハンドラから命令的な `EngineCommand` を発火して同期していた。
この命令的かつ分散した同期構造が、[ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md)、[ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)、および [ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) で個別に対処した添字ズレ、出力ドライバ通知漏れ、`AttachedClient` モードの IPC 送信漏れ、および意図しない `SwapCompiledGraph` 再コンパイルの根本原因となっていた。

しかし、個別のバグ修正だけでは、UI 操作ごとに命令的コマンドを書き並べる設計が残るため、将来の機能追加で同様の同期漏れと状態乖離が再発する。
そのため、本 ADR では [ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md)（波形非停止原則）を満たしつつ、単一の目標状態（Single Source of Truth）と差分計算器（Reconciler）によってエンジン状態を宣言的に同期するアーキテクチャへの段階的移行を定める。

## 調査した事項

`.worktrees/poc` のコードベースを調査し、以下の構造と制約を確認した。

- **UI 状態の重複保持と射影の現状**:
  `VoxidApp`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1122)）は `state: VoxidShellState` と `bridge: Option<GuiEngineBridge>` を保持する。
  `VoxidShellState`（[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L430)）は `channels` や `groups` などのオーディオ設定の複製と、選択対象、波形履歴、およびテレメトリを同一構造体に混在させている。
  `sync_config_into_shell_state`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L392)）と `VoxidApp::project_desired_config_into_state`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4268)）で設定を射影する構成にした。
- **Bridge と Runtime の `VoxidConfig` 二重保持**:
  `GuiEngineBridge`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L330)）と `AudioEngineRuntime`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L175-L178)）はそれぞれ `VoxidConfig` を保持する。
  従来の `set_bus_gain_db`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2643)）などの個別メソッドは `dispatch_command`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L5092)）経由で単発の `EngineCommand` を送っており、`AudioEngineRuntime::config` は自動更新されなかった。
  一方、`set_graph`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4156)）は `apply_structural_config`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4953)）経由で構造更新を行っていた。
- **命令的 `EngineCommand` と `IpcRequest` の経路分岐**:
  `EngineCommand`（[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L107)）と `IpcRequest`（[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L328)）は時点ごとの命令イベントとして定義されている。
  そのため、`IoDriver::set_input_enabled`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1163)）および `IoDriver::set_output_enabled`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1249)）の呼び出し欠落や、`RuntimeMode::AttachedClient` での送信漏れが起きやすい構造であった。
- **`RuntimeMode` の実バリアントと `InputDevice::pan` の値域**:
  `RuntimeMode`（[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L484-L493)）のバリアントは `HeadlessDaemon`、`EmbeddedInGui`、`AttachedClient`、`WasmInProcess` である。
  `InputDevice::pan`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1248)）は正規化範囲 `[-1.0, 1.0]` で定義されているが、`EngineCommand::SetInputPan` はパーセント表現（`-100.0..=100.0`）を期待する。
- **既存テストにおける端点 `enabled` 不一致の前提**:
  [crates/voxid-gui/tests/adr0074_gui_recording_target.rs](../../crates/voxid-gui/tests/adr0074_gui_recording_target.rs) のように、変更前の設定自体にデバイス側とグラフノード側の `enabled` 不一致を含むケースが存在する。
  したがって、差分計算器は触れていない既存の不一致まで一律に拒否してはいけない。

## 実装すること

### 1. 単一の目標状態（Single Source of Truth）の確立

オーディオ設定およびグラフ構成の唯一の正本（Single Source of Truth）を `VoxidConfig` として定義し、これを `desired_config` と呼ぶ。
`VoxidApp` は `desired_config` と読み取り専用のオーディオテレメトリ（メーター値、波形履歴、`AudioEngineStatus`、CPU 使用率）、および描画専用のローカル UI 状態から `project_desired_config_into_state` と `sync_config_into_shell_state` で `VoxidShellState` へ射影する。

さらに、`InputDevice::pan` の値域を `[-1.0, 1.0]` に統一する。
`VoxidConfig`、`StateAction::SetInputPan`、`apply_channel_pan`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4734-L4738)）、`GuiEngineBridge::set_input_pan`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2395-L2414)）、および `sync_config_into_shell_state`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L477-L481)）はいずれも `[-1.0, 1.0]` を扱う。
`100.0` 倍の変換は、`EngineCommand::SetInputPan` を送出する境界（[crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs#L453-L458) と [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2410-L2413)）でのみ行う。

### 2. 単方向状態遷移と統一 Undo/Redo 履歴

UI 操作は [crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs) に定義した型付きの `StateAction` を発火し、純粋関数 `reduce(&VoxidConfig, StateAction) -> Result<VoxidConfig, EngineError>` で次の検証済みかつ正規化済みの `desired_config` を生成する。
`reduce` は [ADR 0109](0109-sync-device-enabled-between-sidebar-and-node-editor.md) の不変条件を保ち、デバイスまたは入力出力ノードの `enabled` 変更時に対応する相手側も同時に更新する。

`VoxidApp` の履歴は `undo_stack` および `redo_stack`（`VecDeque<VoxidConfig>`）へ一元化し、旧来の `graph_undo_stack` と `graph_redo_stack` を廃止する。
これにより、ミキサー操作とグラフ編集が同一のタイムライン上で整合して Undo と Redo される。

連続ドラッグ操作は `drag_start_config_snapshot: Option<VoxidConfig>` と `finish_config_drag()`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4341-L4349)）で 1 件の Undo エントリへ集約する。
`vc-mode-*` ボタン、`latency_mode` 切替、バイノーラルパッドおよび標高バーのドラッグも `desired_config` 経由の `dispatch_with_undo` または `set_graph_node_param_live` に統一する。
ダブルクリックによるフェーダーリセットは `apply_channel_gain_db_with_undo` で Undo 可能とし、フェーダー、DSP パラメータ、EQ カーブ、およびバイノーラルパッドのドラッグ移動ハンドラは `event.pressed_button != Some(MouseButton::Left)` ガードでドラッグ取りこぼしを防ぐ。

さらに、`apply_buffer_frames` と `poll_buffer_switch`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5004-L5132)）は完了または回復後に `sync_desired_from_bridge()` を呼び出し、`desired_config` を `bridge.committed_config()` へ同期させる。
一方、明示的確定操作での即時保存維持と整合する [ADR 0072](0072-immediate-config-save-on-edit.md) に合わせ、`commit_group_rename`（[ADR 0136](0136-node-editor-group-rename.md)）とノードグループおよびノードのドラッグ終了 `mouse_up`（[ADR 0098](0098-node-editor-drag-move-group.md)）では `bridge.save_config_now()` の即時保存を維持する。

### 3. 最小差分コミット（`EngineReconciler::diff`）

`EngineReconciler::diff(&committed, &desired)`（[crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs#L42-L107)）は、正規化済みの 2 つの `VoxidConfig` を比較して `ReconcilePlan` を返す。
差分分類と検証の規則は次のとおりである。

- **端点 `enabled` の正規化と競合拒否（`sync_endpoint_group`）**:
  デバイスと対応グラフノードの `enabled` 変更を検査する（[crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs#L146-L204)）。
  同一端点に対する相反する編集（`dev_changed` と逆方向のノード変更、または複数ノード間での `saw_true && saw_false`）は `Err(EngineError::InvalidConfig(_))` で拒否する。
  一方で、変更が加わっていない既存の不一致はエラーにせず通過させ、`adr0074_gui_recording_target` のような既存設定との互換性を保つ。
- **構造差分（`ReconcilePlan::Structural`）**:
  `requires_stream_rebuild` が真となる変更（`schema_version`、`audio`、`monitor_device`、`se_queues`、ハウリングガード閾値系、入出力デバイスの追加削除やソース種別変更）は `requires_stream_rebuild: true` を返す。
  それ以外のグラフ構造変更（ノードやエッジや `node_groups` の追加削除と接続変更、デバイス名、グループ構成、センドの追加削除または無効から有効への変更、ダッキングや SE ボタンの追加削除）と、`node.params` から既存キーが削除された場合は、`requires_stream_rebuild: false` へフォールバックする。
  `input_driver_toggles` と `output_driver_toggles` も同時に算出し、物理入出力ストリームの開閉同期に用いる。
- **パラメータおよびトグル差分（`ReconcilePlan::LiveCommands`）**:
  ハウリング保護モード、マスター EQ、入力および出力パラメータ、グループパラメータ、既存センド、ダッキングルール、BGM フェード、ノード `enabled` と `bypass`、ノードパラメータ追加または更新、およびノードグループ `enabled` と `bypass` のみ変化した場合に選択する。
  この計画は `SwapCompiledGraph` と `ClearCompiledGraph` を一切発行せず、`AudioGraphConfig::sorted_node_ids()`（[ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md)）で解決した添字を用いて `EngineCommand` 列と `input_driver_toggles`、`output_driver_toggles` を返す。

`GuiEngineBridge::commit`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2226-L2307)）と `VoxidApp::commit_config_with_action`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4298-L4328)）は、コミット成功時にのみ `committed_config` と `desired_config` を更新する。
失敗時は `desired_config` を直前の値へ巻き戻し、`undo_stack` への追加も行わない。

### 4. ローカルおよび IPC 経路の統一

`commit_config_on_runtime`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L1268-L1353)）を共通の適用関数として抽出し、`RuntimeMode::EmbeddedInGui`（`GuiEngineBridge::commit` 経由）と `RuntimeMode::HeadlessDaemon`（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs) 経由）で共有する。
この関数は `EngineReconciler::diff` を実行し、`NoOp` では `sync_config` のみ、`LiveCommands` では `io_driver` の入出力トグルとコマンド送信および `sync_config`、`Structural` ではストリーム再構築または `reload_config` を適用する。

`RuntimeMode::AttachedClient` では、`GuiEngineBridge::commit` が `IpcRequest::CommitConfig { config: Box<VoxidConfig> }` をデーモンへ送信する。
`config` を `Box` 化しているのは、`clippy::large_enum_variant` を回避しつつ既存の `IpcRequest` バリアントのメモリフットプリントを抑えるためである。
デーモン側の `IpcRequest::CommitConfig` ハンドラ（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L660-L674)）およびディスク再読込の `reload_from_disk`（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L815-L828)）はいずれも `commit_config_on_runtime` を経由し、`EngineReconciler::diff` を通る。

### 5. [ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md)、[ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)、および [ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) との関係と段階的移行

本 ADR は [ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md) と [ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md) を前提とし、[ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) と並行して既存の CLI および IPC 契約を壊さずに 4 段階で移行する。

1. **第 1 段階（`EngineReconciler` 導入）**: `crates/voxid/src/engine/reconciler.rs` に `EngineReconciler::diff`、`ReconcilePlan`、および `commit_config_on_runtime` を実装し、差分分類と競合検出を単体テストで検証する。
2. **第 2 段階（`GuiEngineBridge` の `commit` とデーモン経路の統合）**: `GuiEngineBridge::commit`、`IpcRequest::CommitConfig`、および `voxid-cli` の `reload_from_disk` を共通パイプラインへ統一する。
3. **第 3 段階（`VoxidApp` のアクション化と Undo 統合）**: `crates/voxid-gui/src/state_actions.rs` の `StateAction` と `reduce`、統一 `undo_stack` および `redo_stack`、`drag_start_config_snapshot`、および `sync_desired_from_bridge` を導入する。
4. **第 4 段階（二重状態 `VoxidShellState` の整理）**: `VoxidShellState` から重複したミキサー配列とグループ配列を順次除去し、`desired_config` からの純粋な射影ビューへ移行する。

## 実装しないこと

- 既存の CLI サブコマンドおよび既存 `IpcRequest` バリアント（`DevicesGain`、`BusMute`、`SendCommand` など）の即時廃止や後方非互換な変更。
- オーディオスレッド上での設定比較、ヒープメモリ確保、またはロックを伴う処理の実行（差分計算と検証はすべて制御スレッドおよび UI スレッド上で完結させる）。
- [ADR 0155](0155-fix-graph-node-index-offset-and-group-live-ops.md)、[ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)、および [ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) で定義済みの単体バグ修正の再定義。

## 型とデータ構造

`crates/voxid/src/engine/reconciler.rs` に以下の型と関数を定義する。

```rust
/// Outcome of diffing `committed` and `desired` [`VoxidConfig`] trees.
#[derive(Debug, Clone, PartialEq)]
pub enum ReconcilePlan {
    /// No audio-relevant difference; only persistence or UI layout changed.
    NoOp,
    /// Parameter or toggle changes that can be applied with clickless live commands.
    LiveCommands {
        commands: Vec<EngineCommand>,
        output_driver_toggles: Vec<(usize, bool)>,
        input_driver_toggles: Vec<(usize, bool)>,
    },
    /// Topology, device list, or audio format changes requiring graph swap or stream rebuild.
    Structural {
        requires_stream_rebuild: bool,
        output_driver_toggles: Vec<(usize, bool)>,
        input_driver_toggles: Vec<(usize, bool)>,
    },
}

/// Pure diff engine between committed and desired [`VoxidConfig`].
pub struct EngineReconciler;

impl EngineReconciler {
    /// Computes the minimal [`ReconcilePlan`] to transition from `committed` to `desired`.
    pub fn diff(
        committed: &VoxidConfig,
        desired: &VoxidConfig,
    ) -> Result<ReconcilePlan, EngineError>;
}
```

`crates/voxid/src/engine/mod.rs` の `IpcRequest` には、大きな列挙型バリアントの警告（`clippy::large_enum_variant`）を避けるために `Box<VoxidConfig>` を持つバリアントを追加する。
さらに、`crates/voxid/src/engine/runtime.rs` に `EmbeddedInGui` と `HeadlessDaemon` で共有する `commit_config_on_runtime` を定義する。

```rust
pub enum IpcRequest {
    // 既存のバリアントは変更しない
    CommitConfig {
        config: Box<VoxidConfig>,
    },
}

pub fn commit_config_on_runtime(
    runtime: &mut AudioEngineRuntime,
    desired: VoxidConfig,
    io_driver: Option<&mut crate::io::PlatformAudioIoDriver>,
) -> Result<ReconcilePlan, EngineError>;
```

GUI 層では、[crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs) に以下の `StateAction` と純粋関数 `reduce` を定義する。

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum StateAction {
    // Input channel operations
    SetInputEnabled { id: String, enabled: bool },
    SetInputGainDb { id: String, gain_db: f32 },
    /// Sets input pan in config range `[-1.0, 1.0]`.
    SetInputPan { id: String, pan: f32 },
    SetInputMute { id: String, muted: bool },
    SetInputSolo { id: String, solo: InputSoloMode },
    SetInputPhaseInvert { id: String, phase_invert: bool },
    SetInputDelayMs { id: String, delay_ms: f32 },
    SetInputBypass { id: String, bypass: bool },
    SetInputChannelMode { id: String, channel_mode: InputChannelMode },
    SetInputEq { id: String, eq: ParametricEqConfig },

    // Output bus operations
    SetBusEnabled { id: String, enabled: bool },
    SetBusGainDb { id: String, gain_db: f32 },
    SetBusMute { id: String, muted: bool },
    SetBusMonitor { id: String, monitor: bool },
    SetBusEq { id: String, eq: ParametricEqConfig },

    // Channel group operations
    SetGroupEnabled { id: String, enabled: bool },
    SetGroupMute { id: String, muted: bool },
    SetGroupSolo { id: String, solo: bool },
    SetGroupMonitor { id: String, monitor: bool },
    SetGroupGainDb { id: String, gain_db: f32 },

    // Audio graph operations
    SetGraph { graph: AudioGraphConfig },
    SetGraphNodeEnabled { node_id: String, enabled: bool },
    SetGraphNodeBypass { node_id: String, bypass: bool },
    SetGraphNodeParam { node_id: String, key: String, value: toml::Value },
    SetNodeGroupEnabled { group_id: String, enabled: bool },
    SetNodeGroupBypass { group_id: String, bypass: bool },

    // Master EQ, howling protection, and sends
    SetMasterEq { eq: ParametricEqConfig },
    SetHowlingProtectionMode { mode: HowlingProtectionMode },
    SetSend {
        input_id: String,
        output_id: String,
        level_db: f32,
        tap: ConfigSendTap,
        enabled: bool,
    },
}

pub fn reduce(current: &VoxidConfig, action: StateAction) -> Result<VoxidConfig, EngineError>;
```

## 不変条件

- `I1`: `committed == desired` または UI レイアウト設定のみが異なる入力に対して、`EngineReconciler::diff(&committed, &desired)` は `ReconcilePlan::NoOp` を返し、`SwapCompiledGraph` および `EngineCommand` を一切生成しない。
- `I2`: トポロジ、デバイス数、オーディオ設定（`sample_rate`、`buffer_frames`）、および `node.params` のキー集合を変更しないパラメータ変更とトグル変更に対して、`EngineReconciler::diff` は常に `ReconcilePlan::LiveCommands` を返し、`SwapCompiledGraph` を生成しない。
- `I3`: `ReconcilePlan::LiveCommands` 内で入出力デバイスの `enabled` または対応グラフノードの `enabled` が変化した場合、`input_driver_toggles` または `output_driver_toggles` に対象添字と新しい `enabled` 値が含まれ、`commit_config_on_runtime` が `IoDriver::set_input_enabled` または `IoDriver::set_output_enabled` へ伝搬する。
- `I4`: `RuntimeMode::EmbeddedInGui`、`RuntimeMode::HeadlessDaemon`、および `RuntimeMode::AttachedClient` で `commit(desired)` または `commit_config_on_runtime` が成功した直後、`committed_config` と稼働中 `AudioEngineRuntime::config` は `desired.normalized()` と一致する。
- `I5`: `VoxidApp` の `reduce` と統一 `undo_stack` および `redo_stack` 経路で Undo または Redo を実行したとき、直前の `desired_config` が復元され、コミット失敗時は `desired_config` と `undo_stack` がロールバックされる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 同一の `VoxidConfig`、または `window_bounds` のみ異なる `VoxidConfig` の組 | `ReconcilePlan::NoOp` が返り、オーディオコマンドは 0 件になる | `I1` |
| 入力ゲイン、パン、ノード `enabled`、ノードグループ `bypass` のみを変更した `VoxidConfig` | `ReconcilePlan::LiveCommands` が返り、`sorted_node_ids()` 基準の添字と `pan * 100.0` でコマンド列が生成され `SwapCompiledGraph` は発行されない | `I2` |
| `node.params` から既存キーを削除した `VoxidConfig`、または同一端点の相反する `enabled` 変更 | 前者は `ReconcilePlan::Structural { requires_stream_rebuild: false, .. }` にフォールバックし、後者は `Err(EngineError::InvalidConfig(_))` で拒否される | `I2, I3` |
| 入出力デバイスまたは入出力ノードの `enabled` を変更した `VoxidConfig` | `LiveCommands` 内の `input_driver_toggles` または `output_driver_toggles` に対象添字と新値が含まれ、ドライバ通知が行われる | `I3` |
| `EmbeddedInGui`、`HeadlessDaemon`、および `AttachedClient` モードでゲインとトポロジを連続コミットする | 全モードで `committed_config` と `runtime.config()` が一致する | `I4` |
| 複数回の `StateAction` 適用とグラフ編集の後に Undo と Redo を実行し、またはコミットを失敗させる | 過去の `desired_config` が再現され、失敗時は直前の状態と `undo_stack` が保持される | `I5` |

## 受けいれ条件

- `A1`: `EngineReconciler::diff` がレイアウト変更で `NoOp`、ライブパラメータおよびグループトグル変更で `LiveCommands`、トポロジやサンプルレート変更および `node.params` キー削除で `Structural`、相反する端点 `enabled` 編集で `InvalidConfig` を返すことを単体テストで確認する。
- `A2`: `GuiEngineBridge::commit` 経由でライブパラメータ、出力バス `enabled`、およびノードグループ `enabled` と `bypass` を更新したとき、`structural_graph_swap_count()` が増加せず、かつ `IoDriver::set_output_enabled` が呼ばれることをテストで確認する。
- `A3`: `RuntimeMode::AttachedClient` と `RuntimeMode::EmbeddedInGui`（およびデーモン側の `commit_config_on_runtime`）の両方で同一の遷移をコミットしたとき、両モードでエンジン状態および `runtime.config()` が一致することを結合テストで確認する。
- `A4`: `VoxidApp` の `StateAction` ディスパッチ、統一 `undo_stack` および `redo_stack`、およびコミット失敗時のロールバックにより、ミキサー操作とグラフ編集が混在しても UI 表示とオーディオエンジン状態が一致することをテストで確認する。
- `A5`: 第 1 段階から第 4 段階の各移行ステップ完了時点で、既存の CLI サブコマンドおよび既存 `cargo test` スイートがすべてスキップなしで通過することを確認する。

## テスト設計

テスト関数名は `adr` スキルの命名規則に従い、`adr0158_i<番号>_<内容>` および `adr0158_a<番号>_<内容>` とする。
すべての受けいれ条件は `cargo test` で `#[ignore]` なしの自動テストとして実装する。

- [crates/voxid/tests/adr0158_reconciler_diff.rs](../../crates/voxid/tests/adr0158_reconciler_diff.rs):
  - `adr0158_i1_a1_noop_on_identical_or_ui_only_config`: 同一設定および UI レイアウトのみ変更した設定で `NoOp` を返すことを検証する。
  - `adr0158_i2_a1_live_commands_without_swap_on_param_and_group_toggles`: 入力ゲイン、パン（`pan * 100.0` 変換を含む）、ノード `enabled` と `bypass`、およびグループ `enabled` と `bypass` の変更時に `LiveCommands` が返り、`sorted_node_ids()` 基準の添字が生成されることを検証する。
  - `adr0158_i2_a1_structural_classification_for_topology_and_audio_format`: トポロジおよびオーディオ形式変更が `Structural` に分類されることを検証する。
  - `adr0158_i3_a2_output_and_input_enable_diff_emits_driver_toggle`: 出力バスおよび入力デバイスの `enabled` 変更時に `output_driver_toggles` と `input_driver_toggles` が出力されることを検証する。
  - `adr0158_prop_live_diff_matches_structural_rebuild_audio_output`: ライブ差分適用後の出力波形が構造再構築後の出力波形と一致することを検証する。
  - `adr0158_diff_covers_sends_ducking_eq_bgm_inputs_outputs_groups_and_nodes`: センド、ダッキング、EQ、BGM、入出力、グループ、およびノードの差分網羅性を検証する。
  - `adr0158_removed_node_param_triggers_structural_and_endpoint_conflict_errors`: `node.params` キー削除が `Structural { requires_stream_rebuild: false, .. }` へフォールバックし、端点 `enabled` の相反編集が `Err(EngineError::InvalidConfig(_))` となることを検証する。
- [crates/voxid-gui/tests/adr0158_declarative_commit.rs](../../crates/voxid-gui/tests/adr0158_declarative_commit.rs):
  - `adr0158_a2_bridge_commit_live_preserves_stream_and_notifies_drivers`: `GuiEngineBridge::commit` のライブ更新で `structural_graph_swap_count()` が増えず、ドライバ通知が行われることを検証する。
  - `adr0158_i4_a3_in_process_and_attached_client_converge_to_same_config`: `EmbeddedInGui` と `AttachedClient`（`HeadlessDaemon` 側 `commit_config_on_runtime`）の双方で同一遷移をコミットし、`runtime.config()` と `committed_config` が一致することを検証する。
  - `adr0158_i5_a4_state_action_undo_redo_reconciles_engine`: `StateAction` の適用と Undo および Redo を繰り返し、UI 射影とエンジン状態が常に一致することを検証する。
  - `adr0158_bridge_commit_failure_rollback_and_mixed_graph_mixer_undo`: IPC コミット失敗時の `desired_config` と `undo_stack` のロールバック、およびミキサーとグラフ編集が混在する統一 Undo と Redo を検証する。

## トレードオフ

`EngineReconciler::diff` を導入することで、各 UI 操作のたびに `VoxidConfig` のクローンと比較が発生する。
しかし、`VoxidConfig` の規模は数キロバイト程度であり、比較は UI スレッドおよび制御スレッド上で完結するため、オーディオスレッドのリアルタイム性には影響しない。

`node.params` のキー削除を `LiveCommands` ではなく `Structural { requires_stream_rebuild: false, .. }` へフォールバックさせることで、キー削除時は一度グラフのスワップが発生する。
それでも、削除されたパラメータを既定値へ戻すための未定義な逆コマンド推測を避け、状態の一致を確実に優先できる。

既存の `GuiEngineBridge::set_*` メソッドを一括削除すると影響範囲が広くなるため、第 2 段階では既存メソッドを残したまま内部で `commit()` と統一 API へ委譲し、段階的に `StateAction` へ移行する。
また、`IpcRequest::CommitConfig` の `config` を `Box<VoxidConfig>` にすることで 1 回のヒープ確保が増えるが、すべての IPC リクエストに対するスタックおよび列挙型サイズの肥大化を防げる。

## 参考文献

- [ADR 0072: 全編集操作の 5 秒デバウンス保存統合と終了時確実フラッシュ](0072-immediate-config-save-on-edit.md)
- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0098: ノードエディタのグループ枠ドラッグ移動とグループ枠レイアウト修正](0098-node-editor-drag-move-group.md)
- [ADR 0109: 左サイドバーとノードエディタの入出力デバイス ON/OFF 状態の双方向同期](0109-sync-device-enabled-between-sidebar-and-node-editor.md)
- [ADR 0136: ノードエディタでのグループ名インライン変更](0136-node-editor-group-rename.md)
- [ADR 0155: グラフ `node_index` ズレ解消とグループおよびスナップショットのライブ更新整合化](0155-fix-graph-node-index-offset-and-group-live-ops.md)
- [ADR 0156: CompiledNode のクリックレスランプとバイパス統一、BinauralPanner 状態リセット、および Bridge/IPC 状態同期の修正](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)
- [ADR 0157: macOS ドライバ導入、LocalBridgeServer、および CoreAudio 境界検証のセキュリティ強化](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md)
- [コードベース全体監査およびグラフ `node_index` ズレによる出力無音・急変バグ調査](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md)
- [crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs)
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs)
- [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)
- [crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs)
