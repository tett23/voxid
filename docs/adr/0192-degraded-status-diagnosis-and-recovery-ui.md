# ADR 0192: DEGRADED 状態の原因診断およびワンクリック復旧 UI

Status: superseded-pending {"changes":[{"part":"実装すること / 1. 純粋な原因診断モデルと機密マスキング（単一原因時の summary_line 重複仕様）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"実装すること / 2. クリック可能なトップバー状態ピルと視覚フィードバック（min_h と Warning・Fix・ChevronRight 誘導の付加）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"実装すること / 3. 診断および復旧モーダルと単方向操作制御（主画面からの技術ボタン・raw_error・512以上無効ボタン排除および原因別復旧アクション追加）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"型とデータ構造（IoDiagnosticsSnapshot, DegradedDiagnosisInput, DegradedAction, DegradedActionSpec, DegradedDiagnosis, DegradedDiagnosisModalState）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"不変条件 / I3（単一原因時の見出し非重複と初期折りたたみ時の技術情報非表示）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"不変条件 / I4（configured_buffer_frames >= 512 時の SwitchToSafeBuffer 非表示化）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"不変条件 / I8（audio-status-label の最小高さ 24.0 px および DEGRADED と STOPPED 時のアイコン誘導）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"supplement"},{"part":"実装すること / 1. 純粋な原因診断モデルと機密マスキング（`NoActiveIoDriver` の行）","by":["docs/adr/0226-gui-always-attaches-to-daemon.md"],"kind":"replace"},{"part":"型とデータ構造（`DegradedReason::NoActiveIoDriver`）","by":["docs/adr/0226-gui-always-attaches-to-daemon.md"],"kind":"replace"}],"depends":["docs/adr/0173-daemon-realtime-audio-io-startup.md","docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0179-ui-control-hover-and-active-feedback.md","docs/adr/0180-buffer-size-switch-crackling-and-degraded-io.md","docs/adr/0182-daemon-diagnostics-log-output.md","docs/adr/0188-macos-tap-buffer-metrics-and-output-ring-fade.md","docs/adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md","docs/adr/0190-linux-pipewire-native-dynamic-virtual-nodes.md","docs/adr/0191-windows-virtual-audio-driver-and-terminal-free-installer.md"]}

## 文脈

voxid の GUI トップバーは、オーディオ I/O がタイマー駆動フォールバックへ落ちた場合や入力キャプチャスロットに障害が起きた場合に `DEGRADED` を表示する。
しかし現状のステータス表示（[app.rs#L7173-L7183](../../crates/voxid-gui/src/app.rs#L7173-L7183)）はクリック不可能な文字列にとどまり、利用者が「なぜ `DEGRADED` になったのか」と「どうすれば回復するのか」を画面上から把握できない。

一方で、[ADR 0180](0180-buffer-size-switch-crackling-and-degraded-io.md) によって `AttachedClient` モードでのバッファサイズ切替時にアイドル状態の `TimerFallback` ドライバが誤装着される偽陽性の `DEGRADED` 表示は既に修正された。
それでも、実機で物理出力オープン失敗やキャプチャストリーム障害、未導入ドライバ、権限不足、または常駐デーモン側のフォールバックが発生した際には、正当な `DEGRADED` および `STOPPED` 状態が現れる。

さらに、[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)、[ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md)、および [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) によって GUI から `sudo` やターミナルコマンドの案内を除去し、アプリ内で完結する運用へ移行する方針が定まっている。
そのため本 ADR では、トップバーの状態表示から 1 クリックで原因診断モーダルを開き、構造化された平易な原因説明と端末不要のワンクリック復旧操作を提供する設計を定める。

## 調査した事項

`.worktrees/adr-proposals`（コミット `6d004f8`）の実コードを調査し、以下の事実を確認した。

### 1. GUI 側の `DEGRADED` 判定とトップバー表示

- `VoxidApp::is_top_bar_degraded`（[app.rs#L3371-L3376](../../crates/voxid-gui/src/app.rs#L3371-L3376)）は、`bridge.is_audio_degraded()` が `true` であるか、または `self.state.audio_status.running && self.last_error.is_some()` のときに `true` を返す。
- `GuiEngineBridge::is_audio_degraded`（[bridge.rs#L5306-L5322](../../crates/voxid-gui/src/bridge.rs#L5306-L5322)）は `self.io_driver` のみを参照し、`stats.faulted_slots > 0`、または `stats.clock_mode == IoClockMode::TimerFallback` かつ `select_clock_plan_with_resolver(&self.config, |_| None).mode != IoClockMode::TimerFallback` のときに `true` を返す。
  `AttachedClient` モードでは `self.io_driver` が常に `None`（[bridge.rs#L1083](../../crates/voxid-gui/src/bridge.rs#L1083)）であるため、常駐デーモンが実際に `TimerFallback` へ落ちていても `is_audio_degraded()` は常に `false` を返す。
- `GuiEngineBridge::is_timer_fallback_active`（[bridge.rs#L5326-L5337](../../crates/voxid-gui/src/bridge.rs#L5326-L5337)）も `self.io_driver` のみを参照しており、`AttachedClient` モードでは常に `false` を返す。
- `VoxidApp::drain_bridge_warnings`（[app.rs#L4058-L4068](../../crates/voxid-gui/src/app.rs#L4058-L4068)）および起動時初期化（[app.rs#L1809-L1812](../../crates/voxid-gui/src/app.rs#L1809-L1812)）は `bridge.take_warnings()`（[bridge.rs#L5292-L5301](../../crates/voxid-gui/src/bridge.rs#L5292-L5301)）で警告を回収し、`" | "` で連結して `self.last_error` に格納する。
  この処理により、既存の `driver.warnings` が空になり、`last_error` は次の警告到着で上書きされるほか、復旧成功後に自動で `None` へ戻す仕組みがない。
- トップバー描画 `render_top_bar`（[app.rs#L6765-L6778](../../crates/voxid-gui/src/app.rs#L6765-L6778)、[app.rs#L7160-L7204](../../crates/voxid-gui/src/app.rs#L7160-L7204)）は `status_state_label` を `"STOPPED"`、`"DEGRADED"`、または `"ACTIVE"` に切り替え、`format_audio_status_label`（[cpu_usage.rs#L115-L138](../../crates/voxid-gui/src/cpu_usage.rs#L115-L138)）で整形した文字列を受動的な `div().id("audio-status-label")` に表示する。
  既存テスト（`adr0082_top_bar_and_waveform_buffer_layout.rs`、`adr0096_top_bar_right_align_recording_transport.rs`、`adr0141_obs_style_cpu_usage_display.rs`）は `top-bar-status-row` 内の左寄せ配置と文字列幅変化を `debug_bounds("audio-status-label")` で検査している。

### 2. I/O ドライバと `PreflightWarning` が生む実障害原因

- `PlatformAudioIoDriver`（[io.rs#L1146-L1279](../../crates/voxid/src/io.rs#L1146-L1279)）は `faulted_slots: u32`、`clock_mode: IoClockMode`、`warnings: Vec<String>`、および `capture_stream_metrics: Vec<CaptureStreamLatencyReport>` を保持する。
- キャプチャ開通失敗時は `faulted_slots` が加算され、`"capture stream open failed for input ..."` が `warnings` に積まれる（[io.rs#L1381-L1394](../../crates/voxid/src/io.rs#L1381-L1394)、[io.rs#L1684-L1699](../../crates/voxid/src/io.rs#L1684-L1699)、[io.rs#L1882-L1897](../../crates/voxid/src/io.rs#L1882-L1897)）。
- 物理出力の開通失敗時は `start_with_config_and_fallback`（[io.rs#L1805-L1827](../../crates/voxid/src/io.rs#L1805-L1827)）および `spawn_monitor_driver_restart`（[bridge.rs#L4401-L4445](../../crates/voxid-gui/src/bridge.rs#L4401-L4445)）が `TimerFallback` へ退避し、理由を警告へ記録する。
- [ADR 0188](0188-macos-tap-buffer-metrics-and-output-ring-fade.md) の `capture_latency_warnings`（[io.rs#L200-L224](../../crates/voxid/src/io.rs#L200-L224)）は `actual_buffer_frames != requested_buffer_frames` と `Decoupled128` での短周期キャプチャを検出し、`warnings` へ記録する。
- `start_with_config_recoverable`（[io.rs#L1611-L1617](../../crates/voxid/src/io.rs#L1611-L1617)）はサンプルレート不整合時に `FullDuplexCallback` から `OutputCallbackDirect` へ切り替える。
- `evaluate_preflight`（[driver/mod.rs#L723-L755](../../crates/voxid/src/driver/mod.rs#L723-L755)）と `render_preflight_banner`（[app.rs#L2700-L2822](../../crates/voxid-gui/src/app.rs#L2700-L2822)）は `DriverNotInstalled`、`DriverProtocolMismatch`、`MicrophonePermissionNotAuthorized`、および `SystemAudioPermissionNotAuthorized` を検出して操作ボタンを出す。
  ただし、現行コードの `format_preflight_warning`（[driver/mod.rs#L759-L775](../../crates/voxid/src/driver/mod.rs#L759-L775)）には `sudo voxid driver install --bundle <PATH>` の案内が残っており、[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) が `format_preflight_warning_for_gui` と `SettingsTab::Driver` の導入を予定している。

### 3. `AttachedClient` モードの IPC 制約と既存の復旧経路

- `StatusResp`（[ipc_wire.rs#L38](../../crates/voxid/src/engine/ipc_wire.rs#L38)、[ipc_wire.rs#L368-L459](../../crates/voxid/src/engine/ipc_wire.rs#L368-L459)）は [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) 4 節の厳密な 70 バイト固定長（と任意の `recording_output_path`）で符号化されており、`clock_mode` と `latency_metrics` は運ぶが、`faulted_slots`、`warnings`、および `capture_stream_metrics` は含まない。
- デーモン側の `merge_io_driver_stats`（[engine_cmd.rs#L481-L499](../../crates/voxid-cli/src/engine_cmd.rs#L481-L499)）は `clock_mode`、`is_running`、および `latency_metrics` のみを `AudioEngineStatus` へ反映しており、同じ理由で `faulted_slots` と警告文字列をクライアントへ伝えていない。
- 一方で、非ホットパスの `IpcRequest` と `IpcResponse`（[engine/mod.rs#L410-L591](../../crates/voxid/src/engine/mod.rs#L410-L591)）は、`IPC_PROTOCOL_VERSION = 1`（[engine/mod.rs#L46](../../crates/voxid/src/engine/mod.rs#L46)）を変えずに `IpcFrameKind::LegacyJsonReq`（`0x01F0`）と `LegacyJsonResp`（`0x01F1`）経由で送受信される（[ipc.rs#L794-L798](../../crates/voxid/src/engine/ipc.rs#L794-L798)、[ipc.rs#L889-L893](../../crates/voxid/src/engine/ipc.rs#L889-L893)）。
- 復旧操作のうち、I/O ドライバ再起動 `restart_io_driver_async`（[bridge.rs#L4487-L4498](../../crates/voxid-gui/src/bridge.rs#L4487-L4498)）は `EmbeddedInGui` でバックグラウンド再起動を実行するが、`AttachedClient` では `let _ = self.send_attached_request(&IpcRequest::ReloadConfig)` のみを送って結果を確認しない。
  `AttachedClient` での非同期デーモン再起動は `begin_daemon_restart`（[bridge.rs#L1583-L1640](../../crates/voxid-gui/src/bridge.rs#L1583-L1640)）と `poll_daemon_restart`（[bridge.rs#L1650-L1712](../../crates/voxid-gui/src/bridge.rs#L1650-L1712)）が既に提供しており、録音中の確認フローも `TrayAction::RestartDaemon`（[app.rs#L5578-L5599](../../crates/voxid-gui/src/app.rs#L5578-L5599)）および `confirm_restart_daemon`（[app.rs#L5352-L5355](../../crates/voxid-gui/src/app.rs#L5352-L5355)）に存在する。
- バッファサイズ変更は `apply_buffer_frames`（[app.rs#L6007-L6081](../../crates/voxid-gui/src/app.rs#L6007-L6081)）と `set_buffer_frames`（[bridge.rs#L1937-L1999](../../crates/voxid-gui/src/bridge.rs#L1937-L1999)）および `begin_buffer_frames_switch`（[bridge.rs#L2017-L2190](../../crates/voxid-gui/src/bridge.rs#L2017-L2190)）が存在し、`512` フレーム切替にそのまま再利用できる。
- クリップボード書き込みは `chain_ui.rs#L195`（[chain_ui.rs#L195](../../crates/voxid-gui/src/chain_ui.rs#L195)）で `cx.write_to_clipboard(ClipboardItem::new_string(...))` を利用している。
- 既存の `ControlVisualKind` と `control_visual_palette` / `apply_interactive_feedback`（[app.rs#L673-L867](../../crates/voxid-gui/src/app.rs#L673-L867)、[app.rs#L16897-L16928](../../crates/voxid-gui/src/app.rs#L16897-L16928)）、モーダルバックドロップ `rgba(0x090d16cc)`（[app.rs#L16515](../../crates/voxid-gui/src/app.rs#L16515)）、および `.occlude()` とイベント遮断（[app.rs#L15692-L15740](../../crates/voxid-gui/src/app.rs#L15692-L15740)）は再利用可能である。
- なお、`.worktrees/adr-proposals`（コミット `6d004f8`）時点では [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)、[ADR 0180](0180-buffer-size-switch-crackling-and-degraded-io.md)、[ADR 0182](0182-daemon-diagnostics-log-output.md)、[ADR 0188](0188-macos-tap-buffer-metrics-and-output-ring-fade.md)、[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)、[ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md)、および [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) はいずれも `Status: accepted-pending` である。
  このうち [ADR 0180](0180-buffer-size-switch-crackling-and-degraded-io.md) と [ADR 0188](0188-macos-tap-buffer-metrics-and-output-ring-fade.md) のコードは `6d004f8` にマージ済みである一方、[ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)、[ADR 0182](0182-daemon-diagnostics-log-output.md)、[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)、[ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md)、および [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) の実装（`ModalFrame`、`open_daemon_logs`、`redact_log_message`、`SettingsTab::Driver`、`PipeWireUnavailable` など）は未マージである。

## 実装すること

### 1. 純粋な原因診断モデルと機密マスキング

`crates/voxid-gui/src/degraded.rs` を新設し、GPUI 非依存の純粋な診断モデル `DegradedDiagnosis`、`DegradedReason`、`DegradedAction`、および診断関数 `diagnose_degraded_status` を実装する。
入力 `DegradedDiagnosisInput` には、起動モード（`RuntimeMode`）、`AudioEngineStatus`、設定上の期待クロックモード（`select_clock_plan_with_resolver(&config, |_| None).mode`）、設定バッファ長（`config.audio.buffer_frames`）、接続済みまたは取得済みの `IoDiagnosticsSnapshot`、`DaemonLifecycleState`、`PreflightReport`、現在の `last_error`、ならびに進行中フラグ（`io_driver_restarting`、`buffer_switch_in_progress`、`driver_operation_in_progress`）を集約する。

`diagnose_degraded_status` は、`DEGRADED` または停止状態を引き起こす現実の全要因を漏れなく分類し、重複を除いた上で優先度順に `reasons: Vec<DegradedReasonEntry>` へ格納する。
各バリアントの分類条件と利用者に示す平易な説明および推奨操作は次の表のとおりとし、すべての表示文言に `sudo` やターミナルコマンドを含めない。

| `DegradedReason` バリアント | 分類条件 | 利用者向け説明の要点 | 対応する主要復旧アクション |
| --- | --- | --- | --- |
| `DaemonDisconnected` | `AttachedClient` かつ `DaemonLifecycleState::Disconnected`、または `!status.running` で接続先不在 | バックグラウンドの音声デーモンとの接続が切れています | `RestartDaemon` |
| `ProtocolMismatch { details }` | `DaemonLifecycleState::Error` がプロトコル不一致を示す、または `Compatibility::ProtocolMismatch` | 仮想オーディオドライバまたはデーモンの版がアプリと一致しません | `UpdateDriver` または `RestartDaemon` |
| `DriverNotInstalled` | `Compatibility::NotInstalled` | 仮想オーディオドライバが未導入のため仮想デバイスを利用できません | `InstallDriver`、`OpenDriverSettings` |
| `PermissionDenied { microphone, system_audio }` | macOS で `MicrophonePermission` が `Denied`、`Restricted`、または `NotDetermined`、あるいは `SystemAudioPermission` が `Denied` または `NotDetermined`（`SystemAudioPermission` に `Restricted` バリアントは存在しない） | OS のマイクまたはシステム音声録音権限が許可されていません | `RequestMicrophoneAccess` / `RequestSystemAudioAccess` / `OpenMicrophoneSettings` / `OpenSystemAudioSettings` |
| `PipeWireUnavailable { reason }` | Linux で [ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md) の `PreflightWarning::PipeWireUnavailable { reason }` を検出 | PipeWire 音声セッションに接続できないため、仮想デバイスはアプリ内モードのみで動作しています | `OpenLogs`、`CopyDiagnosticSummary` |
| `TimerFallback { planned_mode }` | `status.running` かつ `status.clock_mode == TimerFallback` かつ `planned_mode != TimerFallback` | 物理出力デバイスを開けずソフトウェアタイマーで動作しており、遅延と音切れが増えやすい状態です | `RetryAudioIo` / `RestartDaemon`、`SwitchToSafeBuffer { target_frames: 512 }` |
| `FaultedCaptureSlots { faulted_slots, details }` | `faulted_slots > 0` または `capture stream open failed` 警告を検出 | 1 つ以上の音声入力またはシステム音声キャプチャを開始できませんでした | `RetryAudioIo` / `RestartDaemon`、`SwitchToSafeBuffer`、`OpenLogs` |
| `BufferOrSampleRateMismatch { configured_buffer_frames, actual_buffer_frames, warnings }` | `actual_buffer_frames != configured_buffer_frames`、`capture_latency_warnings` 警告、またはサンプルレートフォールバック警告を検出 | ハードウェアのバッファサイズまたはサンプルレートが設定と一致していません | `SwitchToSafeBuffer { target_frames: 512 }`、`RetryAudioIo` |
| `NoActiveIoDriver` | `EmbeddedInGui` で `!status.running` かつ `has_io_driver == false`（進行中の再起動とバッファ切替を除く） | 音声入出力ドライバが現在停止しています | `RetryAudioIo` |
| `UnknownDegraded { summary }` | 上記のいずれにも分類されないが `is_degraded == true` または `last_error` / `DaemonLifecycleState::Error` が存在 | 音声エンジンで非致命の警告またはエラーが報告されています | `RetryAudioIo` / `RestartDaemon`、`OpenLogs`、`CopyDiagnosticSummary` |

一方、`audio_status.running && !is_degraded && !preflight.warnings.is_empty()` のときは（`PipeWireUnavailable`、`DriverNotInstalled`、`DriverProtocolMismatch`、または `PermissionDenied` のいずれかが該当）、オーディオエンジン自体は停止していなくても仮想デバイスまたはキャプチャ経路が機能縮退しているため、`severity = DiagnosisSeverity::Degraded` として対応する `DegradedReason` を分類する。
異常が見つからない通常稼働時（`audio_status.running && !is_degraded && preflight.warnings.is_empty() && last_error.is_none() && !matches!(daemon_lifecycle, DaemonLifecycleState::Error { .. })`）のみ、`severity = DiagnosisSeverity::Healthy`、空の `reasons`、および現在のクロックモードとバッファ設定を示す健全メッセージを含む `DegradedDiagnosis` を返す。
この設計により、トップバーの `ACTIVE` クリック時にも同じモデルをそのまま表示に利用できる。

あわせて、`DegradedDiagnosis` 構造体に `redacted_summary: String` フィールドを持たせ、`degraded.rs` モジュールの自由関数としてサニタイズ関数 `redact_diagnostic_text(text: &str, secrets: &[String]) -> String` を実装する。
マスキング規則は [ADR 0182](0182-daemon-diagnostics-log-output.md) の `redact_log_message`（`I6`）と完全に一致させ、登録済み秘密値（`obs_websocket.password`、`obs_websocket.password_env` の解決値、`local_bridge.auth_token`、および実行時に自動生成された `local_bridge` トークン）のうち長さ `4` 文字以上のものを**長い順に完全一致で検索して `[REDACTED]` に置換**した上で、大文字小文字を区別しない構造化キー一致として `Authorization: Bearer <value>`、`password=<value>`、`auth_token=<value>`、および `token=<value>`（空白、カンマ、セミコロン、または引用符で区切られる長さ `1` 以上の `<value>`）の値部分のみを `[REDACTED]` へ置換する。
また、[ADR 0182](0182-daemon-diagnostics-log-output.md) がマージされた後は、`redact_diagnostic_text` の内部実装を `voxid::diagnostics::redact_log_message(text, secrets)` への直接委譲へ置き換え、同一ロジックの二重実装を持たない。
診断テキストの詳細行と `DegradedDiagnosis.redacted_summary` の双方は必ず `redact_diagnostic_text` を通した上で生成し、秘密情報が UI とクリップボードへ漏洩することを防ぐ。

### 2. クリック可能なトップバー状態ピルと視覚フィードバック

トップバーのステータス要素 `audio-status-label`（[app.rs#L7173-L7183](../../crates/voxid-gui/src/app.rs#L7173-L7183)）を、全状態（`ACTIVE`、`DEGRADED`、および `STOPPED`）でクリック可能なインタラクティブピルボタンへ変更する。
`ACTIVE` 状態も含めて常にクリック可能にする理由は、利用者が現在のクロックモード（`FullDuplexCallback` や `OutputCallbackDirect`）やドライバ整合状態、診断ログへの導線、および診断サマリコピーを同一の場所からいつでも確認できるようにするためである。

要素 ID と `debug_selector` は既存の `"audio-status-label"` を維持し、表示テキストも既存の `format_audio_status_label` をそのまま使用する。
また、テキスト長に応じて幅が自然に伸縮するレイアウトを保ち、`top-bar-status-row` 内での左寄せと幅変化を検証する既存テスト（`adr0082`、`adr0096`、`adr0141`）との互換性を維持する。

視覚フィードバックは [ADR 0179](0179-ui-control-hover-and-active-feedback.md) の規約に従い、`apply_interactive_feedback` を経由して `.cursor_pointer()`、`.hover(...)`、および `.active(...)` を二重登録なしで 1 回だけ適用する。
配色パレットは状態ごとに次を厳密に用いる。

- `DEGRADED` / `STOPPED`: 通常時は背景 `BG_TRACK`（`0x14171d`）、枠線 `ACCENT_AMBER`（`0xf59e0b`）、文字色 `ACCENT_AMBER`（対 `BG_TRACK` で `8.36:1`、表記 `8.4:1`）。ホバー時は背景 `BG_CONTROL_HOVER`（`0x2a303d`）、枠線 `ACCENT_AMBER`（`0xf59e0b`）、文字色 `ACCENT_AMBER`（`6.16:1`）。押下時は背景 `BG_CONTROL_ACTIVE`（`0x1a1e27`）、枠線 `ACCENT_AMBER`（`0xf59e0b`）、文字色 `ACCENT_AMBER`（`7.77:1`）。
- `ACTIVE`: 通常時は `ControlVisualKind::MenuItem`（[app.rs#L830-L847](../../crates/voxid-gui/src/app.rs#L830-L847)）の背景と枠線に `ACCENT_GREEN` 文字色を組み合わせ、背景 `BG_TRACK`（`0x14171d`）、枠線 `BORDER_SUBTLE`（`0x2c3240`）、文字色 `ACCENT_GREEN`（`0x22c55e`、対 `BG_TRACK` で `7.88:1`、表記 `7.9:1`）とする。ホバー時は背景 `BG_GHOST_HOVER`（`0x262c38`）、枠線 `ACCENT_BLUE`（`0x3b82f6`）、文字色 `ACCENT_GREEN`（`6.14:1`）。押下時は背景 `BG_GHOST_ACTIVE`（`0x1e232d`）、枠線 `ACCENT_BLUE`（`0x3b82f6`）、文字色 `ACCENT_GREEN`（`6.91:1`）。

ホバー時のツールチップは既存の `TooltipState`（[tooltip.rs#L50](../../crates/voxid-gui/src/tooltip.rs#L50)、`.on_hover(...)`）に接続し、450 ms 遅延で表示する。
`DEGRADED` 時はタイトル `"Audio Status: Degraded"` と本文 `"Click to inspect why audio I/O is degraded and run recovery actions."`、`STOPPED` 時は `"Audio Status: Stopped"` と `"Click to inspect status and restart audio I/O."`、`ACTIVE` 時は `"Audio Status: Active"` と `"Click to inspect audio I/O mode, driver status, and diagnostic summary."` を表示する。

### 3. 診断および復旧モーダルと単方向操作制御

トップバーの `"audio-status-label"` をクリックすると `VoxidApp::open_degraded_diagnosis_modal(&mut self)` が呼ばれ、モーダルオーバーレイ（要素 ID `"degraded-diagnosis-modal"`、バックドロップ ID `"degraded-diagnosis-backdrop"`）を開く。
モーダルの土台は [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の `ModalFrame` 方針（`.occlude()`、バックドロップ色 `rgba(0x090d16cc)`、カード外の左右中ボタンの `mouse_down` / `mouse_up` / `mouse_move` および `on_scroll` での `stop_propagation()`）に準拠し、カード内部クリックのイベント伝播遮断を備える。
あわせてモーダル要素へ `.track_focus(&self.degraded_diagnosis_focus)` と `.on_key_down(...)` を接続し、`open_degraded_diagnosis_modal` 呼び出し時にフォーカスを設定して（およびルートビュー [app.rs#L13136-L13245](../../crates/voxid-gui/src/app.rs#L13136-L13245) の `on_key_down` 側 `Escape` 判定とも連携して）`Escape` キーで確実に閉じられるようにする。

閉じる操作は、右上の閉じるボタン（`"degraded-diagnosis-close"`、`small_icon_toggle` と `IconKind::Close`）、バックドロップの左クリック、`Escape` キー押下、ならびに `OpenDriverSettings` 遷移時に確定する。
さらに `VoxidApp::dispatch_tray_action`（[app.rs#L5549-L5633](../../crates/voxid-gui/src/app.rs#L5549-L5633)）で `RestartConfirmation` が開いたとき、および `VoxidApp::request_quit_with_predicates`（[app.rs#L5472-L5512](../../crates/voxid-gui/src/app.rs#L5472-L5512)）で `QuitConfirmation` が確定したときは `close_degraded_diagnosis_modal()` を呼び出し、確認モーダルと診断モーダルの重なりを防ぐ（描画順も確認モーダルより手前に配置する）。
進行中のバックグラウンド処理がある場合でもモーダルを閉じても UI ロックを残さず、再起動完了は既存のポーリングが回収する。

モーダル内の操作ボタンはすべて `pill_button` または `pill_button_disabled`（[ADR 0179](0179-ui-control-hover-and-active-feedback.md) 準拠）で構成し、次の安全なワンクリック操作を提供する。

- **`Retry Audio I/O` / `Restart Daemon`**: `RuntimeMode::EmbeddedInGui` では `DegradedAction::RetryAudioIo` として `bridge.restart_io_driver_async()` を起動する。
  `RuntimeMode::AttachedClient` では `DegradedAction::RestartDaemon` として、`TrayAction::RestartDaemon`（[app.rs#L5578-L5599](../../crates/voxid-gui/src/app.rs#L5578-L5599)）から共通抽出した `VoxidApp::request_daemon_restart(&mut self) -> crate::tray::TrayDispatchOutcome` を呼び出す（`can_restart` を検証し、録音中なら `RestartConfirmationState` と `restore_window_from_hidden()` を設定して確認モーダルを表示し、録音中でなければ `start_daemon_restart_now()` を即開始する）。
  再起動やバッファ切替が進行中の間は二重クリックを防ぐため操作ボタンを無効化し、モーダル内の状態表示欄に進行中と成否結果を表示する。
- **`Switch to Safe Buffer (512)`**: `TimerFallback`、`FaultedCaptureSlots`、または `BufferOrSampleRateMismatch` が検出されている場合に提示する。
  現在の `config.audio.buffer_frames < 512` のときはボタンを有効にし、クリックで `apply_buffer_frames(SAFE_BUFFER_FRAMES)`（`512`、[app.rs#L6007-L6081](../../crates/voxid-gui/src/app.rs#L6007-L6081)）を実行する。
  `apply_buffer_frames` は `()` を返すため、`trigger_degraded_action` は呼び出し直前に `self.last_error` を退避またはクリアした上で実行し、呼び出し後に `self.buffer_switch_op_id.is_some()` であれば非同期進行中（`active_action = Some(...)`、`InProgress`）として `poll_buffer_switch` へ引き継ぎ、`self.buffer_switch_op_id.is_none()` であれば同期経路（`AttachedClient` の `Ok(false)` または `sync_buffer_switch`）として直後の `self.last_error` を検査して即座に成否を確定する（成功時は `AttachedClient` で `refresh_io_diagnostics()` を更新し、劣化解消かつ `last_error.is_none()` なら `bridge.clear_recent_io_warnings()` と `Succeeded` フィードバックを設定する）。
  既に `512` 以上である場合はボタンを無効状態とし、その理由（`"Already using 512 frames (or larger); switching to 512 frames is unnecessary."`）を明示表示する。
- **`Install Driver` / `Update Driver` / `Open Driver Settings`**: [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)、[ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md)、および [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) と整合させ、`Compatibility::NotInstalled` 時は `Install Driver`、`Compatibility::ProtocolMismatch` 時は `Update Driver` を直接起動できるボタンとして提示する。
  `Open Driver Settings` は [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) のマージを前提に `VoxidApp::open_driver_settings_from_diagnosis(&mut self) -> Result<(), String>` の薄いフックを経由して診断モーダルを閉じて `SettingsTab::Driver` を開く。
  仮に [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) より先行して実装される場合は同フックを既存の `open_settings_panel()` へ接続するか、または `SettingsTab::Driver` 不在時に無効理由をフィードバックへ表示し、`Compatibility::NotApplicable` の環境（Linux 等）では導入と更新ボタンを出さず、`Open Driver Settings` も無効化して理由（`"No separate system driver is required on this platform."`）を表示する。
- **権限回復操作**: macOS の TCC 権限不足時は `PreflightReport` に応じて、マイク権限（`MicrophonePermission`）では `NotDetermined` 時に `Request Access`、`Denied` または `Restricted` 時に `Open System Settings` を提示し、システム音声権限（`SystemAudioPermission`）では `NotDetermined` 時に `Request Access`、`Denied` 時に `Open System Settings` を提示して既存の `handle_request_*` と `handle_open_*_settings` を呼ぶ。
- **`Open Logs`**: [ADR 0182](0182-daemon-diagnostics-log-output.md) のマージを前提に `VoxidApp::open_degraded_logs(&mut self) -> Result<(), String>` の薄いフックを経由して `open_daemon_logs`（`DaemonLogOpener`）を呼び出す。
  `WasmInProcess` モードおよび [ADR 0182](0182-daemon-diagnostics-log-output.md) 未マージの暫定接続でオープナーが利用できない場合はボタンを無効化（または `disabled_reason` を付与）し、実行時に `Err(msg)` が返った場合やオープナー未接続時もクラッシュや沈黙を避け、失敗理由をモーダル内の `DegradedRecoveryFeedback::Failed` へ表示する。
- **`Copy Diagnostic Summary`**: `diagnosis.redacted_summary` を `cx.write_to_clipboard(ClipboardItem::new_string(...))` でコピーし、モーダル内に確認メッセージ（`"Copied diagnostic summary to clipboard."`）を表示する。

### 4. `EmbeddedInGui` および `AttachedClient` の整合と IPC 診断拡張

第一に、`GuiEngineBridge::is_audio_degraded(&self)`（[bridge.rs#L5306-L5322](../../crates/voxid-gui/src/bridge.rs#L5306-L5322)）を修正し、`AttachedClient` モードでも正当な `DEGRADED` を検出できるようにする。
描画パス（`&self`）から同期 IPC を発行して UI スレッドをブロックしないよう、`GuiEngineBridge` に内部可変性を持つ `last_attached_status: std::sync::Mutex<Option<AudioEngineStatus>>` と `last_attached_io_diagnostics: Option<IoDiagnosticsSnapshot>` のキャッシュを持たせる。
これにより `status(&self)` は `&self` シグネチャを変えずに取得した `AudioEngineStatus` を `last_attached_status` へ格納でき、`new_attached`（[bridge.rs#L1055-L1110](../../crates/voxid-gui/src/bridge.rs#L1055-L1110)）でも初期 `status` と `refresh_io_diagnostics` により初回キャッシュを投入する。
`last_attached_io_diagnostics` は次の 5 契機で `refresh_io_diagnostics(&mut self)` により更新し、`is_audio_degraded(&self)` はキャッシュされた `clock_mode` と `faulted_slots` を読み取って純粋に判定する。

- `GuiEngineBridge::new_attached` での初回アタッチ時（起動直後からトップバーの `FaultedCaptureSlots` 等を検出するため）
- `poll_daemon_restart` 完了時（再起動後の最新 `IoDiagnosticsSnapshot` を同期するため）
- `set_buffer_frames` 実行直後（`AttachedClient` でのバッファ変更後の回復可否を即反映するため）
- 低頻度ポーリング（既存の `1000 ms` 周期のトレイ/バックエンドポーリング経路で `AttachedClient` 稼働中に定期更新し、モーダルを開く前からトップバーへ `DEGRADED` を反映できるようにする）
- `open_degraded_diagnosis_modal` 呼び出し時（モーダル表示前に最新の警告とキャプチャ指標を取得するため）

第二に、`AttachedClient` モードでも `faulted_slots`、最近の I/O 警告、および `capture_stream_metrics` を診断モーダルへ表示できるようにするため、[ADR 0166](0166-binary-ipc-and-live-diff-commit.md) 4 節の `StatusResp`（70 バイトバイナリ形式）と `IPC_PROTOCOL_VERSION = 1` を変更せずに、オンデマンドのコールド IPC 要求 `IpcRequest::IoDiagnostics` と応答 `IpcResponse::IoDiagnostics(IoDiagnosticsSnapshot)` を追加する。
この新規バリアントは既存の `IpcFrameKind::LegacyJsonReq`（`0x01F0`）と `LegacyJsonResp`（`0x01F1`）を通じて送受信されるため、ホットパスの `StatusReq` / `StatusResp` には一切オーバーヘッドを加えない。

デーモン側（`crates/voxid-cli/src/engine_cmd.rs`）は、直近の I/O 警告を最大 `32` 件保持する非破壊のリングバッファ（`recent_io_warnings: VecDeque<String>`）を持ち、`IpcRequest::IoDiagnostics` に対して `faulted_slots`、`clock_mode`、`recent_warnings`、および `capture_stream_metrics` のスナップショットを返す。
`run_daemon` ループ（[engine_cmd.rs#L270-L385](../../crates/voxid-cli/src/engine_cmd.rs#L270-L385)）における `io_driver.take_warnings()` の回収タイミングは、毎ループ反復で `io_restart_rx` 完了処理の後かつ `server.poll(...)` 処理の前（あわせて終了前や周期メトリクス更新時、[ADR 0182](0182-daemon-diagnostics-log-output.md) の `daemon.log` 出力と同一経路）とし、回収した警告と `io_restart_rx` 完了時の `outcome.warnings` を `recent_io_warnings` の末尾へ追加して上限超過時は先頭から破棄する。
`recent_io_warnings` のクリア規則は次のとおりとし、正常復旧後は古い警告を `IoDiagnostics` へ残さない。

- `io_restart_rx` による再構築完了時（[engine_cmd.rs#L273-L287](../../crates/voxid-cli/src/engine_cmd.rs#L273-L287)）: `outcome.warnings` が空であり、かつ再構築後 `outcome.driver.take_warnings()` が空かつ `stats.faulted_slots == 0` かつ期待外 `TimerFallback` でない場合に限り `recent_io_warnings` をクリアする。
- `IpcRequest::CommitConfig` 成功時（[engine_cmd.rs#L822-L836](../../crates/voxid-cli/src/engine_cmd.rs#L822-L836)）: `runtime.take_backend_warnings()` と `io_driver.take_warnings()` を回収してともに空であり、かつアクティブな `io_driver` の `faulted_slots == 0` および期待外 `TimerFallback` なしを確認できた場合に `recent_io_warnings` をクリアする（警告が残る場合はクリアせず追記する）。

`IoDiagnostics` が旧バージョンのデーモン等により `Error` を返した場合、または切断中の場合は、GUI は失敗でクラッシュせず `None` にフォールバックし、既に取得済みの `StatusResp`、`DaemonLifecycleState`、`PreflightReport`、および `last_error` の範囲で診断を表示して、詳細が限定的である旨を注記する。

第三に、`EmbeddedInGui` 側でも `GuiEngineBridge` に最大 `32` 件の `recent_io_warnings: VecDeque<String>` を保持し、`take_warnings()` で回収した警告を消失させずに保持する。
非同期および同期の復旧完了フックは `VoxidApp::poll_monitor_device_switch`（[app.rs#L4070-L4092](../../crates/voxid-gui/src/app.rs#L4070-L4092)）、`VoxidApp::poll_buffer_switch`（[app.rs#L6084-L6135](../../crates/voxid-gui/src/app.rs#L6084-L6135)）、`VoxidApp::poll_daemon_restart`（[app.rs#L5318-L5332](../../crates/voxid-gui/src/app.rs#L5318-L5332)）、および `apply_buffer_frames` 同期完了分岐のすべてに統一接続する。
これらの完了フックは終端状態（成功、失敗、切断）到達時に必ず `degraded_diagnosis_modal.active_action` を `None` へ戻し、`AttachedClient` では `bridge.refresh_io_diagnostics()` を再取得した上で、最終状態が `!is_audio_degraded()` かつ新規警告ゼロかつ `last_error.is_none()` であれば `GuiEngineBridge::clear_recent_io_warnings(&mut self)` と `VoxidApp::last_error = None` を実行し、`degraded_diagnosis_modal.feedback` を `DegradedRecoveryFeedback::Succeeded` に更新してトップバーを `ACTIVE` へ復帰させる。
逆に復旧操作が失敗するか再起動後も `DEGRADED` が残る場合は、新しいエラーと警告を `DegradedRecoveryFeedback::Failed` および診断リストへ即座に反映し、操作中フラグの解除漏れを残さない。

### 5. 関連 ADR との整合および文書更新

本 ADR を実装して `accepted` へ遷移するプルリクエストでは、`docs/specifications.md`（本 ADR へのリンク付き）および `README.md` に、トップバーのステータス表示クリックによる原因診断モーダルと端末不要の復旧アクションを追記する。
本 ADR は実装順序として [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)（`ModalFrame`）、[ADR 0182](0182-daemon-diagnostics-log-output.md)（`open_daemon_logs` / `DaemonLogOpener` / `redact_log_message`）、[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)（`SettingsTab::Driver` / `format_preflight_warning_for_gui`）、[ADR 0190](0190-linux-pipewire-native-dynamic-virtual-nodes.md)（`PreflightWarning::PipeWireUnavailable`）、および [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md)（Windows ドライバ導入と更新）のマージ後を正系とする。
先行マージが揃う前に実装ブランチへ着手する場合でも、`VoxidApp::open_degraded_logs` と `VoxidApp::open_driver_settings_from_diagnosis`、および `redact_diagnostic_text` の薄い境界関数だけに依存を集約し、先行 ADR のマージ時点で既存のモーダル描画と暫定フォールバックを `ModalFrame`、`open_daemon_logs`、`voxid::diagnostics::redact_log_message`、および `SettingsTab::Driver` へ 1 箇所で差し替えられる構成とする。

## 実装しないこと

- [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) 4 節のホットパスバイナリフレーム `StatusResp`（70 バイト固定レイアウト）および `IPC_PROTOCOL_VERSION = 1` の変更。
- `capture_block_policy` の UI 露出（[ADR 0188](0188-macos-tap-buffer-metrics-and-output-ring-fade.md) で既定のまま対象外とされた設定 UI の追加）。
- オーディオドライバ起動失敗や `coreaudiod` 停止に対するユーザー確認なしのサイレント自動バッファ変更（安全バッファ 512 への変更は利用者の 1 クリック明示操作に限定する）。
- OS ネイティブメニューバー / トレイメニュー（`tray_native.rs`）への項目追加（メニューバーからの再起動とログ参照は既に [ADR 0174](0174-tray-daemon-status-and-restart.md) および [ADR 0182](0182-daemon-diagnostics-log-output.md) で定義されている）。

## 型とデータ構造

### `crates/voxid/src/engine/mod.rs`

`IpcRequest`、`IpcResponse`、およびオンデマンド診断スナップショット型を追加する。

```rust
/// Non-destructive I/O diagnostics snapshot returned by `IpcRequest::IoDiagnostics` (ADR 0192).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IoDiagnosticsSnapshot {
    pub clock_mode: IoClockMode,
    pub faulted_slots: u32,
    #[serde(default)]
    pub recent_warnings: Vec<String>,
    #[serde(default)]
    pub capture_stream_metrics: Vec<crate::io::CaptureStreamLatencyReport>,
}

// `CaptureStreamLatencyReport` に `#[derive(Serialize, Deserialize)]` を付与して IPC 転送可能とする。

pub enum IpcRequest {
    // ... 既存バリアント ...
    IoDiagnostics,
}

pub enum IpcResponse {
    // ... 既存バリアント ...
    IoDiagnostics(IoDiagnosticsSnapshot),
}
```

### `crates/voxid-gui/src/degraded.rs`

純粋な診断入力、分類結果、および復旧アクション仕様を定義する。

```rust
pub const SAFE_BUFFER_FRAMES: u32 = 512;
pub const MAX_RECENT_IO_WARNINGS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosisSeverity {
    Healthy,
    Degraded,
    StoppedOrDisconnected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DegradedReason {
    TimerFallback { planned_mode: IoClockMode },
    FaultedCaptureSlots { faulted_slots: u32, details: Vec<String> },
    NoActiveIoDriver,
    DaemonDisconnected,
    ProtocolMismatch { details: String },
    DriverNotInstalled,
    PermissionDenied {
        microphone: MicrophonePermission,
        system_audio: SystemAudioPermission,
    },
    PipeWireUnavailable { reason: String },
    BufferOrSampleRateMismatch {
        configured_buffer_frames: u32,
        actual_buffer_frames: u32,
        warnings: Vec<String>,
    },
    UnknownDegraded { summary: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DegradedAction {
    RetryAudioIo,
    RestartDaemon,
    SwitchToSafeBuffer { target_frames: u32 },
    InstallDriver,
    UpdateDriver,
    OpenDriverSettings,
    RequestMicrophoneAccess,
    OpenMicrophoneSettings,
    RequestSystemAudioAccess,
    OpenSystemAudioSettings,
    OpenLogs,
    CopyDiagnosticSummary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DegradedReasonEntry {
    pub reason: DegradedReason,
    pub title: String,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DegradedActionSpec {
    pub action: DegradedAction,
    pub label: &'static str,
    pub is_primary: bool,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DegradedDiagnosis {
    pub severity: DiagnosisSeverity,
    pub headline: String,
    pub summary_line: String,
    pub reasons: Vec<DegradedReasonEntry>,
    pub actions: Vec<DegradedActionSpec>,
    pub details_limited_over_ipc: bool,
    pub redacted_summary: String,
}

#[derive(Debug, Clone)]
pub struct DegradedDiagnosisInput<'a> {
    pub runtime_mode: Option<RuntimeMode>,
    pub audio_status: &'a AudioEngineStatus,
    pub planned_clock_mode: IoClockMode,
    pub configured_buffer_frames: u32,
    pub is_degraded: bool,
    pub has_io_driver: bool,
    pub io_diagnostics: Option<&'a IoDiagnosticsSnapshot>,
    pub io_diagnostics_unavailable_over_ipc: bool,
    pub daemon_lifecycle: &'a DaemonLifecycleState,
    pub preflight: &'a PreflightReport,
    pub last_error: Option<&'a str>,
    pub secrets: &'a [String],
    pub io_driver_restarting: bool,
    pub buffer_switch_in_progress: bool,
    pub driver_operation_in_progress: bool,
}

#[must_use]
pub fn redact_diagnostic_text(text: &str, secrets: &[String]) -> String;

#[must_use]
pub fn diagnose_degraded_status(input: &DegradedDiagnosisInput<'_>) -> DegradedDiagnosis;
```

### `crates/voxid-gui/src/app.rs` および `crates/voxid-gui/src/bridge.rs`

モーダル内の進行状態と `GuiEngineBridge` のキャッシュ拡張を追加する。

```rust
// crates/voxid-gui/src/app.rs
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DegradedRecoveryFeedback {
    InProgress { message: String },
    Succeeded { message: String },
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DegradedDiagnosisModalState {
    pub open: bool,
    pub active_action: Option<DegradedAction>,
    pub feedback: Option<DegradedRecoveryFeedback>,
}

// VoxidApp 追加フィールド:
//   degraded_diagnosis_modal: DegradedDiagnosisModalState,
//   degraded_diagnosis_focus: gpui::FocusHandle,
impl VoxidApp {
    pub fn open_degraded_diagnosis_modal(&mut self);
    pub fn close_degraded_diagnosis_modal(&mut self);
    #[must_use]
    pub fn current_degraded_diagnosis(&self) -> DegradedDiagnosis;
    pub fn trigger_degraded_action(&mut self, action: DegradedAction) -> bool;
    pub(crate) fn request_daemon_restart(&mut self) -> crate::tray::TrayDispatchOutcome;
    pub(crate) fn open_degraded_logs(&mut self) -> Result<(), String>;
    pub(crate) fn open_driver_settings_from_diagnosis(&mut self) -> Result<(), String>;
}

// crates/voxid-gui/src/bridge.rs
// 追加フィールド:
//   last_attached_status: std::sync::Mutex<Option<AudioEngineStatus>>,
//   last_attached_io_diagnostics: Option<IoDiagnosticsSnapshot>,
//   recent_io_warnings: std::collections::VecDeque<String>,
impl GuiEngineBridge {
    #[must_use]
    pub fn cached_io_diagnostics(&self) -> Option<&IoDiagnosticsSnapshot>;
    pub fn refresh_io_diagnostics(&mut self) -> Option<IoDiagnosticsSnapshot>;
    pub fn clear_recent_io_warnings(&mut self);
    #[must_use]
    pub fn diagnostic_redaction_secrets(&self) -> Vec<String>;
}
```

## 不変条件

- `I1`: `diagnose_degraded_status` が生成するすべての `headline`、`title`、`explanation`、`disabled_reason`、およびアクション `label` には `"sudo"`、`"voxid daemon"`、`"voxid driver"`、および `"killall"` が含まれない。
- `I2`: `redact_diagnostic_text` および `diagnose_degraded_status` の出力（`redacted_summary` とすべての詳細文字列）には、長さ `4` 文字以上の登録済み秘密値（自動生成 `local_bridge` トークンを含む）ならびに大文字小文字を区別しない `Authorization: Bearer`、`password=`、`auth_token=`、および `token=` の生の値部分が含まれない。
- `I3`: `is_degraded == true`、`!audio_status.running`、`!preflight.warnings.is_empty()`、`last_error.is_some()`、または `matches!(daemon_lifecycle, DaemonLifecycleState::Error { .. })` の入力に対して `diagnose_degraded_status` は必ず `severity != DiagnosisSeverity::Healthy` かつ `reasons.is_empty() == false` を返し、一方で健全稼働入力（`audio_status.running && !is_degraded && preflight.warnings.is_empty() && last_error.is_none() && !matches!(daemon_lifecycle, DaemonLifecycleState::Error { .. })`）に対しては `severity == DiagnosisSeverity::Healthy` かつ `reasons.is_empty()` を返す。
- `I4`: `SwitchToSafeBuffer { target_frames: 512 }` は、`TimerFallback`、`FaultedCaptureSlots`、または `BufferOrSampleRateMismatch` が存在しかつ `configured_buffer_frames < 512` かつ切替非進行中のときのみ `enabled == true` となり、`configured_buffer_frames >= 512` のときは `enabled == false` かつ `disabled_reason.is_some()` となる。
- `I5`: `Compatibility::NotApplicable` の環境では、`actions` に `InstallDriver` および `UpdateDriver` を含まず、`OpenDriverSettings` は無効化（`enabled == false` かつ `disabled_reason.is_some()`）される。
- `I6`: `AttachedClient` モードにおいて `GuiEngineBridge::is_audio_degraded(&self)` は同期 IPC を行わず `last_attached_status` と `last_attached_io_diagnostics` のキャッシュのみを参照して `TimerFallback` フォールバックまたは `faulted_slots > 0` を検出して `true` を返し、`IpcRequest::IoDiagnostics` がエラーまたは切断状態であってもパニックせず `None` へフォールバックする。
- `I7`: `trigger_degraded_action` は `RetryAudioIo`、`RestartDaemon`、または `SwitchToSafeBuffer` が既に進行中である間に同一系アクションの再実行を拒否して `false` を返し、二重起動を発生させない。
- `I8`: トップバーの `"audio-status-label"` は `apply_interactive_feedback` を一度だけ適用したクリック可能ピルであり、`DEGRADED` 時も `ACTIVE` 時も `STOPPED` 時もクリックで診断モーダルを開き、`Escape`、`degraded-diagnosis-close`、`degraded-diagnosis-backdrop` クリック、または確認モーダル（`RestartConfirmation` / `QuitConfirmation`）起動で閉じる。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 健全稼働（`OutputCallbackDirect`、`running: true`、警告・`last_error`・デーモンエラーなし） | `DiagnosisSeverity::Healthy`、`reasons` は空 | `I3` |
| `running: true`、`!is_degraded`、かつ `PipeWireUnavailable` 警告あり | `DiagnosisSeverity::Degraded`、`PipeWireUnavailable` を分類 | `I1, I3` |
| `TimerFallback` かつ `planned_mode: OutputCallbackDirect`、`configured_buffer_frames: 256` | `TimerFallback` を分類し、`SwitchToSafeBuffer(512)` が有効、`sudo` 文言なし | `I1, I3, I4` |
| `TimerFallback` かつ `configured_buffer_frames: 512` | `TimerFallback` を分類し、`SwitchToSafeBuffer(512)` は無効かつ理由付き | `I4` |
| `faulted_slots: 1`、警告に `auth_token=secret1234` を含む | `FaultedCaptureSlots` を分類し、`secret1234` は `[REDACTED]` に置換 | `I2, I3` |
| `preflight.compatibility == Compatibility::NotApplicable` | `InstallDriver` と `UpdateDriver` なし、`OpenDriverSettings` は無効かつ理由付き | `I5` |
| `AttachedClient` かつキャッシュ `StatusResp.clock_mode == TimerFallback`（物理出力あり） | `is_audio_degraded()` が同期 I/O なしで `true`、`RestartDaemon` を提示 | `I6` |
| `AttachedClient` で `IoDiagnostics` が `Error` 応答（旧デーモン互換） | `details_limited_over_ipc == true`、クラッシュせず `StatusResp` 基準で診断 | `I6` |
| `io_driver_restarting == true` の状態で `RetryAudioIo` 再実行 | `trigger_degraded_action` が `false` を返し二重起動しない | `I7` |
| モーダル開状態で `Escape` キーまたはバックドロップクリック | `degraded_diagnosis_modal.open` が `false` へ戻る | `I8` |

## 受けいれ条件

- `A1`: `diagnose_degraded_status` がすべての `DegradedReason` バリアントを純粋関数として正しく分類し、全説明文とアクションに `sudo` と端末コマンドが含まれず、秘密値が `[REDACTED]` でマスクされることが単体テストで検証される。
- `A2`: `EmbeddedInGui` と `AttachedClient` の双方で、モーダルを開く前の定常・低頻度ポーリング状態でも正当な `DEGRADED`（`TimerFallback`、`FaultedCaptureSlots`、および `last_error`）と `STOPPED` のトップバー表示が `DEGRADED` / `STOPPED` になり、`AttachedClient` での `IoDiagnostics` 取得失敗時も安全にフォールバックすることが統合テストで検証される。
- `A3`: トップバーの `"audio-status-label"` がクリック可能であり、ホバーフィードバックとカーソル指定を持ち、`ACTIVE`、`DEGRADED`、および `STOPPED` の全状態からモーダルが開き、`Escape`、閉じるボタン、およびバックドロップクリックで閉じること、ならびに既存のトップバー位置と幅のテスト（`adr0082`、`adr0096`、`adr0141`）が引き続き通過することが GPUI テストで検証される。
- `A4`: モーダルからの `RetryAudioIo`、`RestartDaemon`、および `SwitchToSafeBuffer(512)` が二重実行を抑止しつつ正常完了時に `last_error` と `recent_io_warnings` を浄化してトップバーを `ACTIVE` へ戻し、失敗時はモーダル内にエラーを残すことがテストで検証される。
- `A5`: `OpenLogs`、`CopyDiagnosticSummary`、およびドライバや権限のアクションが各環境（`Compatibility::NotInstalled`、`ProtocolMismatch`、`NotApplicable`、`WasmInProcess`、およびログオープナーエラー時）でクラッシュせずに動作し、コピー内容がマスク済みであることがテストで検証される。
- `A6`: `StatusResp` の 70 バイトバイナリレイアウト（[ADR 0166](0166-binary-ipc-and-live-diff-commit.md)）と既存の `adr0180` テストが一切壊れないことが検証される。

## テスト設計

テストは `crates/voxid-gui/tests/adr0192_degraded_diagnosis_ui.rs`（または `degraded.rs` 内単体テストと GPUI 結合テスト）に配置し、識別子命名規則 `adr0192_i<番号>_...` および `adr0192_a<番号>_...` に従う。

1. `adr0192_i1_i2_a1_diagnosis_reasons_redaction_and_no_sudo`: 全 10 バリアントの `DegradedReason` 分類（`PipeWireUnavailable` および `MicrophonePermission` / `SystemAudioPermission` の権限バリアント差を含む）、全出力文字列に `sudo`、`voxid daemon`、`voxid driver`、および `killall` が含まれないこと、ならびに `redact_diagnostic_text` が長い順完全一致の登録秘密値（自動生成トークン含む）と大文字小文字を区別しない `Bearer`、`password=`、`auth_token=`、および `token=` を `[REDACTED]` にすることを検証する。
2. `adr0192_i3_healthy_vs_degraded_and_stopped_classification`: 健全稼働時は `Healthy` と空 `reasons`、任意の劣化（`running && !is_degraded && !preflight.warnings.is_empty()` や `last_error.is_some()` を含む）または停止時は非空 `reasons` となることを境界値で検証する。
3. `adr0192_i4_safe_buffer_512_boundary_and_disabled_reason`: `buffer_frames` が `64`、`256`、`512`、および `1024` の各境界で `SwitchToSafeBuffer(512)` の有効無効と `disabled_reason` を検証する。
4. `adr0192_i5_driver_compatibility_and_not_applicable_alignment`: `NotInstalled`、`ProtocolMismatch`、`Compatible`、および `NotApplicable` で提示されるドライバアクションの整合を検証する。
5. `adr0192_i6_a2_a6_attached_client_cached_degraded_and_ipc_diagnostics_fallback`: `AttachedClient` で `new_attached` / 低頻度ポーリング / `StatusResp`（70 バイト形式不変）を通じたモーダル展開前の `TimerFallback` と `FaultedCaptureSlots` 検出、`IpcRequest::IoDiagnostics` による警告取得および `CommitConfig` / `io_restart_rx` 完了時の `recent_io_warnings` クリア規則、ならびに旧デーモン応答 `Error` 時のグレースフルフォールバックを検証する。
6. `adr0192_i7_a4_recovery_actions_prevent_double_trigger_and_clear_on_success`: `RetryAudioIo`、`RestartDaemon`（`request_daemon_restart` 経由の録音中確認分岐を含む）、および `SwitchToSafeBuffer(512)`（非同期 `poll_buffer_switch` と同期 `AttachedClient` の双方）の二重実行ガード、完了フックによる `active_action` 解除と `clear_recent_io_warnings` / `last_error` クリア、ならびに失敗時のモーダル内フィードバック更新を検証する。
7. `adr0192_i8_a3_a5_top_bar_pill_modal_lifecycle_logs_and_clipboard`: `#[gpui::test]` で `"audio-status-label"` クリックによるモーダル開閉（`ACTIVE`、`DEGRADED`、および `STOPPED`）、`Escape`、閉じるボタン、バックドロップ、および `RestartConfirmation` / `QuitConfirmation` 起動による閉鎖、オープナー失敗時の非クラッシュフォールバック、ならびにクリップボードへのマスク済みサマリコピーを検証する。

## トレードオフ

### `AttachedClient` の診断詳細取得方式

| 案 | 利点 | 欠点 | 採否と理由 |
| --- | --- | --- | --- |
| 案 1: `StatusResp` バイナリ拡張 | 1 回の `StatusReq` で全情報が揃う | [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) 4 節の 70 バイト形式と `adr0180` / `adr0188` の互換方針を破る | 不採用 |
| 案 2: IPC を一切拡張しない | デーモン側変更が不要 | `AttachedClient` で `faulted_slots` と `warnings` を一切表示できない | 不採用 |
| 案 3: コールド `IpcRequest::IoDiagnostics` を `LegacyJsonReq` 経由で追加し失敗時はフォールバック | 70 バイト `StatusResp` と `IPC_PROTOCOL_VERSION = 1` を維持し、最新デーモンでは詳細表示、旧デーモンでは安全に縮退できる | デーモン側で直近警告の軽量リング保持が必要 | 採用 |

### トップバー状態ピルのクリック対象状態

`DEGRADED` と `STOPPED` のみをクリック可能にする案は実装がわずかに単純だが、通常稼働中に利用者が現在のクロックモード確認や診断サマリコピー、ログ参照を行いたいときに導線が消える。
一方、全状態（`ACTIVE`、`DEGRADED`、および `STOPPED`）でクリック可能とする案は、要素のインタラクティブ性が状態によって突然失われる違和感を避けられ、かつ `ACTIVE` 時は健全状態表示のみを出すため誤操作リスクもない。
したがって、全状態でクリック可能とし、視覚スタイルとツールチップだけで緊急度を区別する方式を採用する。

### 診断結果の表示場所（モーダル対トップバー内展開）

トップバーやバナーを縦に拡張する案は、常時占有高さが増えて波形領域とノードエディタ領域を圧迫し、既存の `render_preflight_banner`（[app.rs#L2700](../../crates/voxid-gui/src/app.rs#L2700)）とも縦スペースを取り合う。
そのため、[ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の `ModalFrame` 規約（`.occlude()` とバックドロップ遮断）に従った専用モーダルを開閉する方式を採用する。

## 参考文献

- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid-gui/src/tray.rs](../../crates/voxid-gui/src/tray.rs)
- [crates/voxid-gui/src/chain_ui.rs](../../crates/voxid-gui/src/chain_ui.rs)
- [crates/voxid-gui/src/cpu_usage.rs](../../crates/voxid-gui/src/cpu_usage.rs)
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)
- [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs)
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)
- [crates/voxid/src/engine/ipc.rs](../../crates/voxid/src/engine/ipc.rs)
- [crates/voxid/src/engine/ipc_wire.rs](../../crates/voxid/src/engine/ipc_wire.rs)
- [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)
- [ADR 0166: バイナリ IPC とライブ差分コミット](0166-binary-ipc-and-live-diff-commit.md)
- [ADR 0173: 常駐デーモン起動時のリアルタイム音声 I/O 初期化と共有メモリ接続](0173-daemon-realtime-audio-io-startup.md)
- [ADR 0174: メニューバーとシステムトレイへの常駐デーモン状態表示と再起動操作の追加](0174-tray-daemon-status-and-restart.md)
- [ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- [ADR 0179: UI コントロールのホバーとアクティブの視覚フィードバック統一](0179-ui-control-hover-and-active-feedback.md)
- [ADR 0180: バッファサイズ切替時のノイズ発生、`DEGRADED` 誤表示、および遅延指標ゼロ化の修正](0180-buffer-size-switch-crackling-and-degraded-io.md)
- [ADR 0182: 常駐デーモンの診断ログ出力、ローテーション、および参照コマンド](0182-daemon-diagnostics-log-output.md)
- [ADR 0188: macOS Process Tap バッファ指標観測、二重設定整理、および追加出力リングフェード](0188-macos-tap-buffer-metrics-and-output-ring-fade.md)
- [ADR 0189: macOS .app バンドルパッケージング、GUI ドライバ更新および削除、および sudo 案内除去](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)
- [ADR 0190: Linux PipeWire ネイティブ動的仮想ノード生成とリアルタイム音声ブリッジ](0190-linux-pipewire-native-dynamic-virtual-nodes.md)
- [ADR 0191: Windows 仮想オーディオドライバおよびターミナル非表示インストーラの設計](0191-windows-virtual-audio-driver-and-terminal-free-installer.md)
