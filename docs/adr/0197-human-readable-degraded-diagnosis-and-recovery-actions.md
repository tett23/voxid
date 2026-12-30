# ADR 0197: 非 IT ユーザー向けの DEGRADED 診断表示とワンクリック復旧アクションおよびトップバー発見性改善

Status: superseded-pending {"changes":[{"part":"実装すること / 3.（BufferOrSampleRateMismatch 導出条件から capture_block_policy 短周期通知を除外し Details / Advanced 案内へ整理）","by":["docs/adr/0203-capture-xrun-isolation-block-policy-and-startup-priming.md"],"kind":"supplement"},{"part":"実装すること / 1.（主出力の display_name）","by":["docs/adr/0254-show-monitor-device-by-name.md"],"kind":"supplement","note":"last_monitor_device の UID が一致すれば、その名前を display_name にする。"},{"part":"実装すること / 1.（DeviceNotFound の説明の文言）","by":["docs/adr/0259-mute-and-reopen-lost-audio-devices.md"],"kind":"replace"},{"part":"実装すること / 1.（FileMissing の推奨アクションの表）","by":["docs/adr/0261-relink-moved-audio-files.md"],"kind":"supplement","note":"移したファイルのつなぎ直しと、登録を外す操作を足す。"},{"part":"I5 のうち、SE パッドの操作を ChooseAudioFile か Retry に限る部分","by":["docs/adr/0261-relink-moved-audio-files.md"],"kind":"replace"},{"part":"実装すること / 1.（FileMissing を出す側）","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 で、デーモンからプレーヤーに替える。"},{"part":"実装すること / 3.（Choose Audio File）","by":["docs/adr/0263-send-audio-file-changes-off-ui-thread.md"],"kind":"supplement","note":"待たずに選び、取り消せる形にする。"},{"part":"実装すること / 3（Turn Off と Choose Another Device の結果の表示）","by":["docs/adr/0278-apply-device-changes-off-ui-thread.md"],"kind":"supplement","note":"結果は、返事待ちが終わってから示す。"}],"depends":["docs/adr/0056-wcag-target-size-typography-and-se-filter-layout.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0182-daemon-diagnostics-log-output.md","docs/adr/0192-degraded-status-diagnosis-and-recovery-ui.md"]}

## 文脈

`root ADR 0192` によって、トップバーの状態ピルをクリックして `DEGRADED` 原因診断モーダルを開く導線と基本アクションが導入された。
しかし、実際の利用者報告から、トップバーの `DEGRADED | 48000 Hz | 512 frames | ...` ピルがクリック可能なボタンに見えず「ここから直す方法がわからない」という発見性の問題が判明した。
さらに、WCAG 2.2 AA 調査（[2026-12-20-wcag-2-2-aa.md](../research/2026-12-20-wcag-2-2-aa.md) の `A-11`）でも、同ピル `audio-status-label` は最小高さ `min_h` が未設定で約 `18`〜`20 px` にとどまり、基準 `2.5.8` の `24 px` を満たしていないと指摘された。

一方、診断モーダルを開いた後の体験にも、非 IT 利用者を完全に行き止まりにする構造上の問題が残っている。
実際の障害では `daemon.log` に未接続デバイスのエラー（例: `capture stream open failed for input in-7 (30-A7-F5-2A-AD-E3:input): no macOS input device found`）が記録されているにもかかわらず、現行モーダルはどのデバイスやファイルが失敗したかを示さない。
加えて、モーダルヘッダとカード内で `"Audio Capture Slot Faulted"` が 2 回重複表示され、`Capture Slot`、`Daemon`、`Safe Buffer`、`Driver Settings`、および `Logs` といった開発者用語が前面に並ぶ上に、既にバッファ `512` なのに無効化された `Switch to Safe Buffer (512)` と効かない `Restart Daemon` だけが提示される。

そのため本 ADR では、失敗デバイスとファイルソースを構造化して IPC 転送する拡張、トップバー `DEGRADED` ピルの視覚的アフォーダンスと `24 px` ターゲット確保、ならびに原因別ワンクリック復旧と開発者向け詳細の折りたたみを含む `root ADR 0192` の部分的置換（実装完了後に該当仕様を置換する `superseded` 予定範囲を含む）を定める。

## 調査した事項

`main`（コミット `7d80546`）の実コードを読み、以下の事実を確認した。

### 1. トップバー `audio-status-label` の実装と WCAG 2.5.8 未達

トップバーのステータス要素 `audio-status-label` は、文字表現のみで構成されており、最小ターゲット寸法が設定されていない。
`render_top_bar`（[top_bar.rs#L265-L276](../../crates/voxid-gui/src/app/views/top_bar.rs#L265-L276)）は `status_state_label`（`"STOPPED"` / `"DEGRADED"` / `"ACTIVE"`）を `format_audio_status_label`（[cpu_usage.rs#L115-L138](../../crates/voxid-gui/src/cpu_usage.rs#L115-L138)）へ渡し、生成文字列をそのまま `div().id("audio-status-label")`（[top_bar.rs#L689-L734](../../crates/voxid-gui/src/app/views/top_bar.rs#L689-L734)）へ入れている。
同要素は `px_1p5().py_0p5().text_xs().border_1()` のみで `min_h` を指定していないため、高さが約 `18`〜`20 px` となり、`WCAG_TARGET_MIN_PX = 24.0`（[tokens.rs#L86](../../crates/voxid-gui/src/ui/tokens.rs#L86)）を下回る。
また、親の `top-bar-status-row`（[top_bar.rs#L658-L666](../../crates/voxid-gui/src/app/views/top_bar.rs#L658-L666)）には `.flex_wrap()` があるものの、`audio-status-label` 自身には折り返し制御がなく、狭幅ビューポート（`adr0082_i3_a3_narrow_viewport_top_bar_and_waveform_toolbar_wrap` [adr0082_top_bar_and_waveform_buffer_layout.rs#L323-L335](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs#L323-L335) の `680x720` 等）でアイコンや誘導ラベルを追加すると横方向のはみ出しや要素潰れが起き得る。

アイコン資源と既存テストには、警告アイコンの未追加とアイコン総数アサーションの制約がある。
`IconKind`（[icons.rs#L8-L45](../../crates/voxid-gui/src/icons.rs#L8-L45)）には現在 16 種類の SVG アイコンがあり、警告三角アイコンは存在しない。
`IconKind::ALL`（[icons.rs#L28](../../crates/voxid-gui/src/icons.rs#L28)）、単体テスト（[icons.rs#L117](../../crates/voxid-gui/src/icons.rs#L117)）、ならびに結合テスト [adr0075_svg_icons.rs#L134](../../crates/voxid-gui/tests/adr0075_svg_icons.rs#L134) および [adr0178_ui_catalog.rs#L118](../../crates/voxid-gui/tests/adr0178_ui_catalog.rs#L118) は要素数 `16` を固定検証しており、トップバー関連テスト（[adr0082_top_bar_and_waveform_buffer_layout.rs#L154-L190](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs#L154-L190)、[adr0096_top_bar_right_align_recording_transport.rs#L113-L130](../../crates/voxid-gui/tests/adr0096_top_bar_right_align_recording_transport.rs#L113-L130)、[adr0141_obs_style_cpu_usage_display.rs#L53-L75](../../crates/voxid-gui/tests/adr0141_obs_style_cpu_usage_display.rs#L53-L75)）は `debug_bounds("audio-status-label")` の左寄せ配置と `CPU:` 付加時の幅増加を検査している。

### 2. モーダルの見出し重複と専門用語および無効ボタン残存

現行の診断モデルとモーダル描画は、同じ見出しを 2 回表示する構造になっている。
`diagnose_degraded_status`（[degraded.rs#L407-L422](../../crates/voxid-gui/src/degraded.rs#L407-L422)）は `reasons.len() == 1` のときに `summary_line` へ `reasons[0].title.clone()` をそのまま代入する。
続く `render_degraded_diagnosis_modal`（[degraded_modal.rs#L486-L551](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L486-L551)）がヘッダで `diagnosis.summary_line` を描き、直下の理由カード内で `entry.title` を再度描くため、単一原因時に `"Audio Capture Slot Faulted"` が連続重複する。
さらに、`DegradedAction`（[degraded.rs#L240](../../crates/voxid-gui/src/degraded.rs#L240)）は `Copy` を導出しており、`degraded_modal.rs#L586`（[degraded_modal.rs#L586](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L586)）が `let action = spec.action;` で値コピーに依存しているほか、`DegradedActionSpec.label` も `&'static str` 固定のためデバイス名を埋め込んだ動的ボタンラベルを表せない。

さらに、現行モーダルは利用者に不要な専門用語と効かない無効化ボタンを無条件に露出させている。
`build_actions`（[degraded.rs#L563-L791](../../crates/voxid-gui/src/degraded.rs#L563-L791)）は `configured_buffer_frames >= SAFE_BUFFER_FRAMES`（`512`）のときも `Switch to Safe Buffer (512)` を `enabled: false` で配列へ残し、`render_degraded_diagnosis_modal`（[degraded_modal.rs#L608-L619](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L608-L619)）がその `disabled_reason` を並べている。
同時に、`Restart Daemon` / `Retry Audio I/O`、`Open Driver Settings`、`Open Logs`、および `Copy Diagnostic Summary` が主ボタン列に常時並び、非 IT ユーザー向けの復旧手段である対象チャンネル無効化や再選択のボタンは存在しない。

### 3. 失敗デバイスおよびファイル情報の欠落と既存制御経路

キャプチャ開通失敗と出力開通失敗の情報は、現在構造化されておらず一部は破棄されている。
`PlatformAudioIoDriver`（[io.rs#L1564-L1602](../../crates/voxid/src/io.rs#L1564-L1602)）は `set_input_enabled`（[io.rs#L1963-L1984](../../crates/voxid/src/io.rs#L1963-L1984)）および起動経路（[io.rs#L2378-L2394](../../crates/voxid/src/io.rs#L2378-L2394)、[io.rs#L2620-L2636](../../crates/voxid/src/io.rs#L2620-L2636)）で `self.faulted_slots` を加算する際、`driver_device` を優先した `dev_label` のみを文字列警告へ埋め込むため、表示名 `inp.name` が失われる。
一方、出力側では `set_output_enabled`（[io.rs#L2016, L2105-L2110](../../crates/voxid/src/io.rs#L2105-L2110)）と起動時の追加出力（[io.rs#L2417-L2427](../../crates/voxid/src/io.rs#L2417-L2427)）およびマスター出力（[io.rs#L2450-L2454, L2473-L2477](../../crates/voxid/src/io.rs#L2450-L2454)）の開通失敗が `faulted_slots` に入らない。
macOS の実機未接続エラー（`MacOsInputStream::open` [io_macos.rs#L1201-L1206](../../crates/voxid/src/io_macos.rs#L1201-L1206)、`MacOsOutputStream::open` [io_macos.rs#L1533-L1538](../../crates/voxid/src/io_macos.rs#L1533-L1538)）や ProcessTap エラー（[io_macos.rs#L2625-L2747](../../crates/voxid/src/io_macos.rs#L2625-L2747)）もすべて `EngineError::Ipc(String)` に丸められる。

ファイルソースの失敗も、入力チャンネルと SE ボタンで構造が異なる上に経路ごとに分断されている。
`AudioEngineRuntime::load_file_sources`（[runtime.rs#L469-L531](../../crates/voxid/src/engine/runtime.rs#L469-L531)）は、`LoopAudio` および `OneShotAudio` 入力（[runtime.rs#L475-L514](../../crates/voxid/src/engine/runtime.rs#L475-L514)）と `SeButtonConfig`（[runtime.rs#L515-L529](../../crates/voxid/src/engine/runtime.rs#L515-L529)）の読み込み失敗を区別なく `(id, EngineError)` で返すが、`SeButtonConfig`（[config.rs#L240-L247](../../crates/voxid/src/config.rs#L240-L247)）には `enabled` フィールドがなく `SetInputEnabled` の対象にできない。
さらに、`GuiEngineBridge::apply_structural_config_impl`（[bridge/mod.rs#L976](../../crates/voxid-gui/src/bridge/mod.rs#L976)）と [bridge/assets.rs#L915](../../crates/voxid-gui/src/bridge/assets.rs#L915) は戻り値を捨てており、`commit_config_on_runtime_with_crossfade`（[runtime.rs#L1316-L1413](../../crates/voxid/src/engine/runtime.rs#L1316-L1413)）は `requires_stream_rebuild == true` のときのみ `load_file_sources` を呼ぶため、`se_buttons` の `asset_path` 変更など `requires_graph_or_topology_rebuild`（[reconciler.rs#L378-L385](../../crates/voxid/src/engine/reconciler.rs#L378-L385)）では再ロードが走らない。
加えて、`voxid-cli` デーモン起動時（[engine_cmd.rs#L366-L371](../../crates/voxid-cli/src/engine_cmd.rs#L366-L371)、[engine_cmd.rs#L1659-L1664](../../crates/voxid-cli/src/engine_cmd.rs#L1659-L1664)）は `logger.warn("file_source", ...)` へ書くのみであり、`build_io_diagnostics_snapshot`（[engine_cmd.rs#L865-L886](../../crates/voxid-cli/src/engine_cmd.rs#L865-L886)）には `runtime` 引数がなく `IoDiagnosticsSnapshot`（[engine/mod.rs#L568-L575](../../crates/voxid/src/engine/mod.rs#L568-L575)）へ載らないため、GUI 側の `is_audio_degraded`（[audio_io.rs#L1110-L1158](../../crates/voxid-gui/src/bridge/audio_io.rs#L1110-L1158)）でもファイル欠損や追加出力失敗を検知できない。

一方で、復旧ボタンが呼び出すべき制御基盤とプラットフォーム抽象には再利用できるものと不足しているものが混在する。
チャンネルの有効および無効化には `StateAction::SetInputEnabled` と `SetBusEnabled`（[state_actions.rs#L16-L19, L59-L62](../../crates/voxid-gui/src/state_actions.rs#L16-L19)）と `VoxidApp::dispatch_action`（[actions.rs#L145-L147](../../crates/voxid-gui/src/app/actions.rs#L145-L147)）があり、出力の `ChannelId` は `OUTPUT_CHANNEL_ID_OFFSET = 10_000`（[bridge/mod.rs#L132](../../crates/voxid-gui/src/bridge/mod.rs#L132)）を加算して解決する規約が揃っている。
また OS 権限設定画面には `SystemSettingsOpener`（[driver/mod.rs#L421-L423](../../crates/voxid/src/driver/mod.rs#L421-L423)、macOS 実装 [inspect.rs#L1151-L1173](../../crates/voxid/src/driver/inspect.rs#L1151-L1173)、Windows 実装 [windows.rs#L52-L64](../../crates/voxid-gui/src/bridge/platform/windows.rs#L52-L64)）があるものの、[unix.rs#L125](../../crates/voxid-gui/src/bridge/platform/unix.rs#L125) が Linux でも `MacOsSystemSettingsOpener` を注入するため、設定画面を開ける OS かを判定するフラグが存在しない。
他方、既存チャンネルの物理デバイス差し替え用ピッカー（現行 `PickerKind` [sidebar.rs#L96](../../crates/voxid-gui/src/app/views/sidebar.rs#L96) は新規追加専用であり、`open_picker` [driver_assets.rs#L905](../../crates/voxid-gui/src/app/driver_assets.rs#L905) は `can_open_non_confirmation_overlay()` で拒否し得る）と、音声ファイル再選択用のファイルダイアログ抽象（ディレクトリ選択 `pick_directory_via_system_dialog` [driver_assets.rs#L76-L112](../../crates/voxid-gui/src/app/driver_assets.rs#L76-L112) のみ存在）は未実装である。

## 実装すること

### 1. 構造化された失敗デバイスおよびファイル診断データの追加（IPC 拡張と後方互換）

`crates/voxid/src/engine/mod.rs` および `crates/voxid/src/io.rs` に、失敗スロットごとの構造化データ型 `FaultedDeviceEntry`、`FaultedSourceKind`、`FaultedDeviceDirection`、および `FaultReasonKind` を新設し、`IoDiagnosticsSnapshot` へ `#[serde(default)] pub faulted_devices: Vec<FaultedDeviceEntry>` を追加する。
`FaultedSourceKind` は `Input`（`inputs` 由来）、`OutputBus`（`outputs` 由来）、`MasterOutput`（マスター物理出力由来）、および `SeButton`（`se_buttons` 由来、`enabled` フィールドなし）を区別し、`FaultedDeviceEntry.direction` は `Option<FaultedDeviceDirection>`（`Input` は `Some(Input)`、`OutputBus` と `MasterOutput` は `Some(Output)`、`SeButton` は `None`）とする。
この拡張は既存のコールド JSON IPC（`IpcRequest::IoDiagnostics` および `IpcResponse::IoDiagnostics`）のみを用い、`StatusResp` 70 バイト固定バイナリレイアウト（`root ADR 0166`）と `TelemetryShmHeader`（[telemetry_shm.rs#L49](../../crates/voxid/src/engine/telemetry_shm.rs#L49)）は変更しない。
旧バージョンのデーモンが `faulted_devices` フィールドを含まない JSON を返した場合も、`#[serde(default)]` によりデシリアライズは失敗せず空ベクタへフォールバックする。

`PlatformAudioIoDriver`（`crates/voxid/src/io.rs`）は、障害発生時に表示名、デバイス ID、発生元種別、方向、設定値、生エラー、および原因分類を欠落なく記録し、回復または無効化時に除去する。
具体的には、起動時に `self.faulted_devices` を初期化した上で、キャプチャ開通失敗（`io.rs#L1963, L2378, L2620`、`FaultedSourceKind::Input`）、`set_output_enabled` での追加出力開通失敗（`io.rs#L2016, L2105-L2110`、`FaultedSourceKind::OutputBus`）、起動時追加出力開通失敗（`io.rs#L2417-L2427`、`FaultedSourceKind::OutputBus`）、および物理マスター出力開通失敗（`io.rs#L2450-L2454, L2473-L2477`、`FaultedSourceKind::MasterOutput`）時に `FaultedDeviceEntry` を追加する。
反対に、`set_input_enabled`（`io.rs#L1822`）で `enabled == false` にしたときまたはキャプチャ開通が成功したとき（`io.rs#L1952`）は対象 `inp.id` を `self.faulted_devices` から除去し、`set_output_enabled`（`io.rs#L2016`）で `enabled == false` にしたとき（`io.rs#L2028`）または追加出力開通が成功したとき（`io.rs#L2083`）は対象 `out.id` を `self.faulted_devices` から除去する。

`AudioEngineRuntime`（`crates/voxid/src/engine/runtime.rs`）は、`file_source_faults: Vec<FaultedDeviceEntry>` とアクセサ `file_source_faults(&self) -> &[FaultedDeviceEntry]` を持ち、読み込み成功や無効化時に確実に故障を解除する。
`AudioEngineRuntime::load_file_sources`（`runtime.rs#L469`）は先頭で `self.file_source_faults.clear()` を実行し、無効状態の入力（`!inp.enabled`）はデコードを試行せず、失敗した `LoopAudio` および `OneShotAudio` は `FaultedSourceKind::Input`（`direction: Some(Input)`、`FaultReasonKind::FileMissing`）、失敗した `SeButton`（`runtime.rs#L515-L529`）は `FaultedSourceKind::SeButton`（`direction: None`、`FaultReasonKind::FileMissing`）として `self.file_source_faults` へ保持する。
呼び出し側では、`bridge/mod.rs#L976`、`bridge/assets.rs#L915`、`engine_cmd.rs#L366, L1659`、および `commit_config_on_runtime_with_crossfade`（`runtime.rs#L1316`）の `Structural` 経路すべて（`requires_stream_rebuild == false` となる `SetSeButtonAudioFile` を含む）で `load_file_sources(&SymphoniaAudioDecoder)` を実行して `file_source_faults` を最新化し、失敗を `backend_warnings`（または `logger.warn`）へ残す。
さらに `AttachedClient` 側の `IpcRequest::CommitConfig`（`engine_cmd.rs#L1212`）および `reload_from_disk`（`engine_cmd.rs#L1533`）もこの `commit_config_on_runtime` 経路を通じて `load_file_sources` を再実行し、`SetInputAudioFile` や `SetSeButtonAudioFile` で有効なファイルが指定された際に `file_source_faults` を解除して `maybe_clear_recent_io_warnings_after_commit` で過去警告を浄化する。
加えて、`LiveCommands` および `apply_live_commit_on_runtime`（`runtime.rs#L1424`）で `SetInputEnabled { enabled: false }` になった入力は `file_source_faults` から除去し、`enabled: true` に戻されたファイル入力は `load_file_sources` を再実行して状態を同期する。

`IoDiagnosticsSnapshot` の組み立てと劣化判定は、Unix と非 Unix を含めて `faulted_devices`（追加出力失敗とファイル欠損を含む）を一貫して反映する。
デーモン側の `build_io_diagnostics_snapshot`（`engine_cmd.rs#L865-L886`）へ引数 `runtime: &AudioEngineRuntime` を追加し（`engine_cmd.rs#L1371` の呼び出し元も更新）、`io_driver` の `faulted_devices` と `runtime.file_source_faults()` を統合して `IoDiagnosticsSnapshot.faulted_devices` へ載せる。
GUI 側の `GuiEngineBridge::local_io_diagnostics_snapshot`（`audio_io.rs#L1014-L1049`）は、Unix と非 Unix の共通処理として `self.runtime` の `file_source_faults()`、ローカルドライバの `faulted_devices`、および `self.recent_io_warnings` を統合して返し、`bridge/ipc.rs#L827` の `IoDiagnostics` 応答にも同一データを利用する。
`GuiEngineBridge::is_audio_degraded`（`audio_io.rs#L1110-L1158`）は、`stats.faulted_slots > 0` と期待外 `TimerFallback` に加えて、ローカルの `driver.faulted_devices()` が非空であること、ローカル `self.runtime` の `file_source_faults()` が非空であること（Unix と非 Unix のインプロセス実行双方）、および `AttachedClient` のキャッシュ済み `last_attached_io_diagnostics.faulted_devices` が非空であることも劣化として `true` を返すように拡張する。

`classify_fault_reason(raw_error: &str, is_file_source: bool) -> FaultReasonKind` と `describe_faulted_device(entry: &FaultedDeviceEntry, secrets: &[String]) -> HumanFaultDescription` を純粋関数として実装し、`raw_error` をそのまま主画面に表示しない。
すべての表示文言と `raw_error` のサニタイズには `redact_diagnostic_text`（`voxid::diagnostics::redact_log_message` へ委譲、`root ADR 0182`）を通し、`MIN_SECRET_REDACTION_LEN = 4`（[diagnostics.rs#L26](../../crates/voxid/src/diagnostics.rs#L26)）に基づき長さ `4` 文字以上の登録済み秘密値を長い順に完全一致で `[REDACTED]` へ置換するとともに、大文字小文字を区別しない構造化キー値（`Authorization: Bearer`、`password=`、`auth_token=`、および `token=`）の値部分も `[REDACTED]` へ置換する。
`FaultReasonKind` の分類規則、平易な説明、および推奨アクションの導出規則は下表のとおりとする。

| `FaultReasonKind` | 分類条件（`raw_error` と発生元） | 主画面に示す平易な説明の要点 | 推奨アクション（主画面） |
| --- | --- | --- | --- |
| `DeviceNotFound` | `is_file_source == false` かつ `no macos input/output/full-duplex device found`、`no coreaudio process object found`、または `not found` | `"<name>"` が見つかりません（未接続または電源オフ）。接続するか、使わない場合はオフにしてください | `Turn Off "<name>"`（`Input` と `OutputBus` のみ）、`Choose Another Device`、`Retry` |
| `PermissionDenied` | 権限拒否、`not authorized`、`permission denied`、または `not allowed` | OS のマイクまたはシステム音声録音権限が許可されていません | 4 権限アクション分岐（`os_settings_supported` 対応時は設定ボタンまたは許可要求、非対応時は案内文）と `Retry` |
| `FileMissing` | `is_file_source == true` かつファイル不在、オープン失敗、またはデコード失敗 | `"<name>"` の音声ファイルが見つからないか読み込めません | `Choose Audio File`（ダイアログ対応 OS 時）、`Turn Off "<name>"`（`FaultedSourceKind::Input` のみ、**`SeButton` には出さない**）、`Retry` |
| `SampleRateMismatch` | `sample rate` 不一致または `outputcallbackdirect` フォールバック警告 | `"<name>"` のサンプルレートが現在の設定と合いません | `Choose Another Device`、`Turn Off "<name>"`（`Input` と `OutputBus` のみ）、`Retry` |
| `StreamOpenFailed` | 上記以外でオーディオストリーム開始に失敗（ハードウェアビジー、`OSStatus` 等） | `"<name>"` の音声ストリームを開始できませんでした | `Retry`、`Turn Off "<name>"`（`Input` と `OutputBus` のみ）、`Choose Another Device` |
| `Unknown` | 上記のいずれにも該当しない未知のエラー | `"<name>"` で予期しないエラーが発生しました | `Retry`、`Turn Off "<name>"`（`Input` と `OutputBus` のみ） |

### 2. トップバー `DEGRADED` ピルの発見性改善と WCAG 2.5.8 準拠

`crates/voxid-gui/src/icons.rs` と `assets/icons/warning.svg` にモノクロ警告 SVG アイコン `IconKind::Warning` を追加し（`root ADR 0075` 準拠で文字や絵文字による代替を禁止）、`IconKind::ALL`（[icons.rs#L28](../../crates/voxid-gui/src/icons.rs#L28) の 16 を 17 へ）、単体テスト（[icons.rs#L117](../../crates/voxid-gui/src/icons.rs#L117) の 16 を 17 へ）、ならびに結合テスト [adr0075_svg_icons.rs#L134](../../crates/voxid-gui/tests/adr0075_svg_icons.rs#L134) および [adr0178_ui_catalog.rs#L118](../../crates/voxid-gui/tests/adr0178_ui_catalog.rs#L118) を 17 へ更新する。

トップバーの `"audio-status-label"`（[top_bar.rs#L689-L734](../../crates/voxid-gui/src/app/views/top_bar.rs#L689-L734)）には最小ターゲット寸法と狭幅時のラップ制御を適用し、全状態で WCAG 2.2 AA `2.5.8 Target Size (Minimum)`（`24.0 px`）とビューポート内収容を満たす。
具体的には、`audio-status-label` 自身へ `.min_h(px(WCAG_TARGET_MIN_PX))`（`24.0 px`）および `.flex().flex_wrap().items_center().gap_1().max_w_full()` を付与し、親 `top-bar-status-row`（[top_bar.rs#L658-L666](../../crates/voxid-gui/src/app/views/top_bar.rs#L658-L666)）の `.flex_wrap()` と連携して `adr0082_i3_a3`（`680x720`）等の狭幅ウィンドウでも横溢れを起こさないようにする。
ピル内部では、アイコンへ `.flex_shrink_0()`（`render_svg_icon` 既定）を適用し、中央ラベルテキストへ `.min_w_0()`、右端の `Fix` と矢印グループへ `.flex().items_center().gap_0p5().flex_shrink_0()` を設定することで、折り返し発生時も操作誘導が潰れない配置を保つ。

状態ごとの視覚表現は、`ACTIVE` では静かな表示を維持し、`DEGRADED` と `STOPPED` のみ警告アイコンとクリック誘導を付与する。
`ACTIVE` 状態では従来どおり背景 `BG_TRACK`、枠線 `BORDER_SUBTLE`、文字 `ACCENT_GREEN`、および `format_audio_status_label` の文字列のみを描画し、アイコンや誘導ラベルを追加しない。
一方、`DEGRADED` または `STOPPED` 状態では左端に `render_svg_icon(IconKind::Warning, ICON_SIZE_SM_PX, pill_palette.default.text_color)`、中央に `format_audio_status_label` の文字列、右端に `Fix`（`STOPPED` 時も同様に押せることを示す短い誘導ラベル）と `render_svg_icon(IconKind::ChevronRight, ICON_SIZE_XS_PX, pill_palette.default.text_color)` を配置し、クリックで直せることが初見で分かる見た目にする。

さらに、既存テストとの互換性を維持した上で `UiCatalog` 契約検査へ登録する。
`status_label` 部分の幅変化を検査する既存テスト（`adr0082`、`adr0096`、`adr0141`）との互換性を維持しつつ、`UiCatalog`（[catalog.rs#L418](../../crates/voxid-gui/src/ui/catalog.rs#L418)）へトップバーステータスピルと診断モーダルを登録し、コントラスト比 `4.5:1` 以上と `min_h >= 24.0 px` を契約検査へ組み込む。

### 3. 非 IT ユーザー向けの診断および復旧モーダルへの刷新

`crates/voxid-gui/src/degraded.rs` と `crates/voxid-gui/src/app/views/degraded_modal.rs` を刷新し、見出しの重複排除、平易なカード表示、原因別 1 クリック復旧ボタン、および開発者向け詳細の折りたたみを実装する。
第一に、モーダルヘッダには状態ごとの簡潔な見出し（`DEGRADED`: `"Audio needs attention"`、`STOPPED`: `"Audio is stopped"`、`ACTIVE`: `"Audio is working normally"`）と 1 行の件数要約（例: `"1 audio source needs your attention."`）だけを置き、理由カードの見出しと同一文字列を繰り返さない。
第二に、主画面（折りたたみ外）から `Capture Slot`、`Daemon`、`Safe Buffer`、`Driver Settings`、`Logs`、および生のエラー文字列 `raw_error` を排除し、すべて `Details / Advanced` トグル（初期状態 `details_expanded = false`）の内部へ移動する。
なお、`DegradedAction` から `Copy` 導出を外して `Clone` とし、`DegradedActionSpec.label` を `String` に改めるため、[degraded_modal.rs#L586](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L586) の `let action = spec.action;` は `let action = spec.action.clone();` へ更新する。

第三に、原因別カードと 1 クリック復旧ボタンは次のルールで構築し、すべての状態変更と副作用を `VoxidApp::dispatch_action` または `VoxidApp::dispatch_effect`（`root ADR 0178` 準拠）経由で実行する。

- **失敗デバイスおよびファイルソースごとのカード（`faulted_devices` 非空時）**: 各 `FaultedDeviceEntry` ごとに 1 枚カードを生成し、対象名と方向（`direction` が `Some(Input)` または `Some(Output)` のときは `"AirPods Pro (Mic)"` 等、`SeButton` 等で `None` のときは `"SE Button: <name>"` 等）および平易な案内文を表示する。
  - `DeviceNotFound`、`SampleRateMismatch`、`StreamOpenFailed`、および `Unknown`: `FaultedSourceKind::Input` または `OutputBus` には **`Turn Off "<name>"`**（`Input` なら `StateAction::SetInputEnabled { id, enabled: false }`、`OutputBus` なら `StateAction::SetBusEnabled { id, enabled: false }` を即時コミットと `SaveConfigNow` 効果で反映し即座に `ACTIVE` へ戻す）を配置し、`MasterOutput` には `Turn Off` を出さない。あわせて **`Choose Another Device`** と **`Retry`** を配置する。
  - **`Choose Another Device` のピッカー解決とキャンセル制御**: 実行時は先に `can_open_non_confirmation_overlay()`（[driver_assets.rs#L905](../../crates/voxid-gui/src/app/driver_assets.rs#L905)）が `true` であることを確認してから診断モーダルを閉じ、`FaultedSourceKind::Input` なら `config.inputs` の位置 `idx` から `ChannelId(idx as u32)` と `PickerKind::InputSource` を、`FaultedSourceKind::OutputBus` なら `config.outputs` の位置 `idx` から `ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32)` と `PickerKind::OutputTarget` を、`FaultedSourceKind::MasterOutput` なら `active_picker_replace_channel = None` と `PickerKind::MonitorDevice` を解決し、`Input` および `OutputBus` では `SelectionTarget::Channel(cid)` と `active_picker_replace_channel = Some(cid)` を設定して `open_picker(kind)` を呼ぶ。ピッカーのキャンセル、Escape 押下、トグル閉鎖、外側クリック、および選択確定のすべての閉鎖経路（[driver_assets.rs#L922, L952, L1050](../../crates/voxid-gui/src/app/driver_assets.rs#L922)、[overlay_state.rs#L172, L272, L371, L387](../../crates/voxid-gui/src/app/overlay_state.rs#L172)、[app/mod.rs#L528](../../crates/voxid-gui/src/app/mod.rs#L528)）で共通ヘルパにより `active_picker_replace_channel` を `None` にリセットする。
  - `FileMissing`: 抽象トレイト `AudioFilePicker`（本番は macOS `osascript` や Linux `zenity` 等のファイル選択ダイアログ、テストはモック差し替え可能）が対応していれば **`Choose Audio File`** を出し、選択されたパスを `FaultedSourceKind::Input` なら `StateAction::SetInputAudioFile { id, path }`、`FaultedSourceKind::SeButton` なら `StateAction::SetSeButtonAudioFile { id, path }` へ `dispatch_action` と `SaveConfigNow` で反映して `load_file_sources` により `file_source_faults` を解除する（ダイアログ非対応環境ではボタンを出さず手順案内文を表示する）。加えて `FaultedSourceKind::Input` に限り **`Turn Off "<name>"`** を出し、**`FaultedSourceKind::SeButton`（`enabled` なし、`direction == None`）には `Turn Off` を出さず `Choose Audio File`（または非対応環境時の案内文）と `Retry` のみを出す**。

- **OS 権限とドライバおよび切断（`os_settings_supported` 分岐と 4 権限アクション）**: `SystemSettingsOpener` に既定実装 `fn is_supported(&self) -> bool { false }` を追加（`MacOsSystemSettingsOpener` のみ `#[cfg(target_os = "macos")]` で `true`）し、`GuiEngineBridge::os_settings_supported(&self) -> bool`（`self.platform == Platform::MacOs && self.mode != RuntimeMode::WasmInProcess && self.settings_opener.is_supported()`、テスト用オーバーライド可）の値を `DegradedDiagnosisInput.os_settings_supported` へ渡す。
  `FaultReasonKind::PermissionDenied` または `PreflightReport` の権限不足では、対象入力が `SystemAudio` または `Application` の場合はシステム音声権限、物理入力等の場合はマイク権限を優先照合し、`PreflightReport`（`resolve_permission_issue`）と組み合わせて 4 権限アクションへ次のとおり分岐する。
  1. `preflight.microphone == NotDetermined` かつ `os_settings_supported == true` のときは **`Allow Microphone Access`**（`RequestMicrophoneAccess`）を提示する。
  2. `preflight.microphone` が `Denied` または `Restricted`（もしくはマイク由来 `FaultReasonKind::PermissionDenied`）のときは、`os_settings_supported == true`（macOS）に限り **`Open System Mic Settings`**（`OpenMicrophoneSettings`）を提示し、`os_settings_supported == false`（Linux、Windows、Wasm、その他 OS）では設定ボタンを出さずシステム設定からマイク権限を許可する案内テキストを表示する。
  3. `preflight.system_audio == NotDetermined` かつ `os_settings_supported == true` のときは **`Allow System Audio Access`**（`RequestSystemAudioAccess`）を提示する。
  4. `preflight.system_audio == Denied`（もしくは `SystemAudio` / `Application` 由来 `FaultReasonKind::PermissionDenied`）のときは、`os_settings_supported == true`（macOS）に限り **`Open System Sound Settings`**（`OpenSystemAudioSettings`）を提示し、`os_settings_supported == false` では設定ボタンを出さずシステム音声録音権限の案内テキストを表示する。
  いずれの場合も **`Retry`**（`RetryAudioIo` または `RestartDaemon`）を併置する。また、`DriverNotInstalled` と `ProtocolMismatch` には環境対応時のみ **`Install Audio Driver`** または **`Update Audio Driver`** を出し、`DaemonDisconnected` には **`Reconnect Audio Service`**（内部で `request_daemon_restart()`）を出す。

- **安全バッファ提案条件の統一（`SwitchToSafeBuffer`）**: `configured_buffer_frames < SAFE_BUFFER_FRAMES`（`512`）であり、かつ `TimerFallback`、`BufferOrSampleRateMismatch`、または `FaultReasonKind::StreamOpenFailed` がある場合に限り **`Use Safer Buffer (512)`**（`DegradedAction::SwitchToSafeBuffer { target_frames: 512 }`）を提示する。既に `configured_buffer_frames >= 512` のときは無効化ボタンと長い理由説明を一切生成せず、完全に**非表示**とする。

- **旧デーモン互換フォールバック**: `faulted_devices` が空のまま `faulted_slots > 0`（旧バージョンのデーモン接続または `io_diagnostics_unavailable_over_ipc`）である場合も、平易な案内カード（例: `"An audio device could not start. Check that your microphone or speakers are connected, then press Retry."`）と有効な **`Retry`** ボタンを提示し、`Details / Advanced` 展開を促す注記を添える。

UI 表示ラベル、`DegradedAction` バリアント、配置場所、および実行先の対応表は次のとおりである。

| UI 表示ラベル | `DegradedAction` バリアント | 配置場所 | 実行先 |
| --- | --- | --- | --- |
| `Turn Off "<name>"` | `TurnOffChannel { device_id, direction, display_name }` | 主画面（デバイスカード） | `dispatch_action`（`SetInputEnabled` / `SetBusEnabled`）と `SaveConfigNow` |
| `Choose Another Device` | `ChooseAnotherDevice { device_id, source_kind, direction }` | 主画面（デバイスカード） | モーダルを閉じて対象ピッカーを開き `SetInputDriverDevice` / `SetBusDriverDevice` / `select_monitor_device` |
| `Choose Audio File` | `ChooseAudioFile { source_id, source_kind }` | 主画面（デバイスカード） | `AudioFilePicker` から `dispatch_action`（`SetInputAudioFile` / `SetSeButtonAudioFile`）と `SaveConfigNow` |
| `Retry` | `RetryAudioIo` / `RestartDaemon` | 主画面（カードまたは全般） | `EmbeddedInGui` は `restart_io_driver_async()`、`AttachedClient` は `request_daemon_restart()` |
| `Reconnect Audio Service` | `RestartDaemon` | 主画面（切断時） | `request_daemon_restart()` |
| `Use Safer Buffer (512)` | `SwitchToSafeBuffer { target_frames: 512 }` | 主画面（低バッファ劣化時のみ） | `apply_buffer_frames(512)` |
| `Allow Microphone Access` | `RequestMicrophoneAccess` | 主画面（権限不足時） | `handle_request_microphone_access()` |
| `Open System Mic Settings` | `OpenMicrophoneSettings` | 主画面（権限不足かつ `os_settings_supported == true` 時のみ） | `handle_open_microphone_settings()` |
| `Allow System Audio Access` | `RequestSystemAudioAccess` | 主画面（権限不足時） | `handle_request_system_audio_access()` |
| `Open System Sound Settings` | `OpenSystemAudioSettings` | 主画面（権限不足かつ `os_settings_supported == true` 時のみ） | `handle_open_system_audio_settings()` |
| `Install Audio Driver` | `InstallDriver` | 主画面（未導入かつ対応環境時） | `handle_install_or_update_driver()` |
| `Update Audio Driver` | `UpdateDriver` | 主画面（版不一致かつ対応環境時） | `handle_install_or_update_driver()` |
| `Restart Daemon` / `Retry Audio I/O` | `RestartDaemon` / `RetryAudioIo` | `Details / Advanced` | `request_daemon_restart()` / `restart_io_driver_async()` |
| `Open Driver Settings` | `OpenDriverSettings` | `Details / Advanced` | `open_driver_settings_from_diagnosis()` |
| `Open Logs` | `OpenLogs` | `Details / Advanced` | `open_degraded_logs()` |
| `Copy Diagnostic Summary` | `CopyDiagnosticSummary` | `Details / Advanced` | `cx.write_to_clipboard(redacted_summary)` |

第四に、開発者向けの操作と技術情報をすべて **`Details / Advanced`** トグル（初期状態 `details_expanded = false`）の中へ移動する。
この折りたたみ領域には、上の表の `Details / Advanced` 側ボタン（`Restart Daemon` または `Retry Audio I/O` の強制実行、`Open Driver Settings`、`Open Logs`、`Copy Diagnostic Summary`）ならびにマスク済み `raw_error`、`device_id`、`driver_device`、`clock_mode`、`buffer_frames`、および `recent_warnings` を格納する。

### 4. `root ADR 0192` の部分置換予定と関連文書の更新

本 ADR の採択および実装完了時に、`root ADR 0192`（現在 `Status: accepted-pending {"depends":[...]}`）を `Status: superseded-pending {"changes":[...],"depends":[...]}`（本 ADR の実装完了後は `superseded`）へ遷移する。
遷移時のステータス行は、既存の `"depends"` 配列 10 件を維持した上で `Status: superseded-pending ` に続けて次の正確な JSON（1 行）を設定し、置換対象となる節、型定義、および不変条件 `I3`、`I4`、`I8` の一部を `"part"` として明示する。

```json
{"changes":[{"part":"実装すること / 1. 純粋な原因診断モデルと機密マスキング（単一原因時の summary_line 重複仕様）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"実装すること / 2. クリック可能なトップバー状態ピルと視覚フィードバック（min_h と Warning・Fix・ChevronRight 誘導の付加）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"実装すること / 3. 診断および復旧モーダルと単方向操作制御（主画面からの技術ボタン・raw_error・512以上無効ボタン排除および原因別復旧アクション追加）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"型とデータ構造（IoDiagnosticsSnapshot, DegradedDiagnosisInput, DegradedAction, DegradedActionSpec, DegradedDiagnosis, DegradedDiagnosisModalState）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"不変条件 / I3（単一原因時の見出し非重複と初期折りたたみ時の技術情報非表示）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"不変条件 / I4（configured_buffer_frames >= 512 時の SwitchToSafeBuffer 非表示化）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"replace"},{"part":"不変条件 / I8（audio-status-label の最小高さ 24.0 px および DEGRADED と STOPPED 時のアイコン誘導）","by":["docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"],"kind":"supplement"}],"depends":["docs/adr/0173-daemon-realtime-audio-io-startup.md","docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0179-ui-control-hover-and-active-feedback.md","docs/adr/0180-buffer-size-switch-crackling-and-degraded-io.md","docs/adr/0182-daemon-diagnostics-log-output.md","docs/adr/0188-macos-tap-buffer-metrics-and-output-ring-fade.md","docs/adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md","docs/adr/0190-linux-pipewire-native-dynamic-virtual-nodes.md","docs/adr/0191-windows-virtual-audio-driver-and-terminal-free-installer.md"]}
```

一方で、`root ADR 0192` 4 節の IPC `IoDiagnostics` 拡張基盤、`StatusResp` 70 バイト固定長不変（`root ADR 0166`）、および秘密情報マスキング（`root ADR 0182` 委譲）は本 ADR でもそのまま継承する。
本 ADR の実装 PR では、`docs/specifications.md`（本 ADR へのリンク付き）および `README.md` の診断モーダルとトップバーバッジ記述を最新仕様へ更新する。

## 実装しないこと

- `root ADR 0166` 4 節のホットパスバイナリ `StatusResp`（70 バイト固定長）および `IPC_PROTOCOL_VERSION = 1` の変更。
- `TelemetryShmHeader`（`crates/voxid/src/engine/telemetry_shm.rs`）への可変長エラー文字列やデバイス名の埋め込み。
- ユーザー確認なしでの無断チャンネル無効化や無断バッファ変更（常に利用者の 1 クリック操作で実行する）。
- OS ネイティブメニューバーやトレイメニュー（`tray_native.rs`）への個別デバイス操作項目の追加。
- `docs/research/2026-12-20-wcag-2-2-aa.md` の他箇所（`A-01`〜`A-10` や `audio-status-label` 以外の `A-11` 指摘）の同時修正（別 ADR の範囲とする）。

## 型とデータ構造

### `crates/voxid/src/engine/mod.rs` および `crates/voxid/src/engine/runtime.rs`

```rust
/// Source category of a faulted audio device or file entry (ADR 0197).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FaultedSourceKind {
    #[default]
    Input,
    OutputBus,
    MasterOutput,
    SeButton,
}

/// Direction of a faulted audio device or source entry (ADR 0197).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaultedDeviceDirection {
    Input,
    Output,
}

/// Normalized failure category for user-facing diagnosis and recovery routing (ADR 0197).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaultReasonKind {
    DeviceNotFound,
    PermissionDenied,
    FileMissing,
    SampleRateMismatch,
    StreamOpenFailed,
    Unknown,
}

/// Structured record of a single faulted device or file source returned in `IoDiagnosticsSnapshot` (ADR 0197).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultedDeviceEntry {
    pub device_id: String,
    pub display_name: String,
    #[serde(default)]
    pub source_kind: FaultedSourceKind,
    #[serde(default)]
    pub direction: Option<FaultedDeviceDirection>,
    #[serde(default)]
    pub driver_device: Option<String>,
    pub reason_kind: FaultReasonKind,
    #[serde(default)]
    pub raw_error: String,
}

/// Non-destructive I/O diagnostics snapshot returned by `IpcRequest::IoDiagnostics` (ADR 0192, ADR 0197).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IoDiagnosticsSnapshot {
    pub clock_mode: crate::ui_state::IoClockMode,
    pub faulted_slots: u32,
    #[serde(default)]
    pub recent_warnings: Vec<String>,
    #[serde(default)]
    pub capture_stream_metrics: Vec<crate::io::CaptureStreamLatencyReport>,
    #[serde(default)]
    pub faulted_devices: Vec<FaultedDeviceEntry>,
}

#[must_use]
pub fn classify_fault_reason(raw_error: &str, is_file_source: bool) -> FaultReasonKind;

// crates/voxid/src/engine/runtime.rs (`AudioEngineRuntime`)
// フィールド追加: file_source_faults: Vec<FaultedDeviceEntry>
// メソッド追加:
//   #[must_use] pub fn file_source_faults(&self) -> &[FaultedDeviceEntry]
```

### `crates/voxid/src/driver/mod.rs`、`crates/voxid-gui/src/state_actions.rs`、および `crates/voxid-gui/src/app/driver_assets.rs`

```rust
// crates/voxid/src/driver/mod.rs (`SystemSettingsOpener` 拡張)
pub trait SystemSettingsOpener {
    fn open_pane(&mut self, pane: SystemSettingsPane) -> Result<(), String>;
    fn is_supported(&self) -> bool {
        false
    }
}

// crates/voxid-gui/src/state_actions.rs (`StateAction` 追加バリアント)
pub enum StateAction {
    // ... 既存バリアント ...
    /// Replaces `driver_device` (and display name if requested) of an existing input channel (ADR 0197).
    SetInputDriverDevice {
        id: String,
        name: Option<String>,
        driver_device: Option<String>,
    },
    /// Replaces `driver_device` of an existing output bus (ADR 0197).
    SetBusDriverDevice {
        id: String,
        name: Option<String>,
        driver_device: Option<String>,
    },
    /// Replaces `audio_file.path` of an existing file-source input channel (ADR 0197).
    SetInputAudioFile {
        id: String,
        path: String,
    },
    /// Replaces `asset_path` of an existing SE button (ADR 0197).
    SetSeButtonAudioFile {
        id: String,
        path: String,
    },
}

// crates/voxid-gui/src/app/driver_assets.rs (`AudioFilePicker` 抽象とテストモック)
pub trait AudioFilePicker {
    fn is_supported(&self) -> bool;
    fn pick_audio_file(&mut self, prompt: &str) -> Option<String>;
}

// `active_picker_replace_channel: Option<ChannelId>` を `VoxidApp` に保持し、
// `Choose Another Device` から開いたピッカー選択時に新規追加ではなく既存チャンネルを更新する。
// すべてのピッカー閉鎖およびキャンセル経路で `active_picker_replace_channel` を `None` に戻す。
```

### `crates/voxid-gui/src/degraded.rs` および `crates/voxid-gui/src/app/views/degraded_modal.rs`

```rust
// crates/voxid-gui/src/degraded.rs
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaultedDeviceCard {
    pub entry: FaultedDeviceEntry,
    pub friendly_title: String,
    pub friendly_explanation: String,
    pub technical_detail: String,
    pub actions: Vec<DegradedActionSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DegradedAction {
    TurnOffChannel {
        device_id: String,
        direction: FaultedDeviceDirection,
        display_name: String,
    },
    ChooseAnotherDevice {
        device_id: String,
        source_kind: FaultedSourceKind,
        direction: FaultedDeviceDirection,
    },
    ChooseAudioFile {
        source_id: String,
        source_kind: FaultedSourceKind,
    },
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
pub struct DegradedActionSpec {
    pub action: DegradedAction,
    pub label: String,
    pub is_primary: bool,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
}

// `DegradedDiagnosisInput<'a>` へ追加:
//   pub os_settings_supported: bool,
//
// `DegradedDiagnosis` へ追加:
//   pub device_cards: Vec<FaultedDeviceCard>,
//   pub advanced_actions: Vec<DegradedActionSpec>,
//   pub os_settings_supported: bool,

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanFaultDescription {
    pub title: String,
    pub explanation: String,
    pub technical_detail: String,
}

#[must_use]
pub fn describe_faulted_device(
    entry: &FaultedDeviceEntry,
    secrets: &[String],
) -> HumanFaultDescription;

// crates/voxid-gui/src/app/views/degraded_modal.rs
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DegradedDiagnosisModalState {
    pub open: bool,
    pub active_action: Option<DegradedAction>,
    pub feedback: Option<DegradedRecoveryFeedback>,
    pub details_expanded: bool,
}
// degraded_modal.rs#L586: `let action = spec.action;` を `let action = spec.action.clone();` へ更新。
```

### `crates/voxid-gui/src/icons.rs`

```rust
pub enum IconKind {
    // ... 既存の 16 バリアント ...
    Warning, // assets/icons/warning.svg (IconKind::ALL は 17 要素)
}
```

## 不変条件

- `I1`: `IoDiagnosticsSnapshot` は `#[serde(default)]` 付き `faulted_devices: Vec<FaultedDeviceEntry>` を持ち、`faulted_devices` キーを欠く JSON 文字列をデシリアライズしてもエラーにならず空ベクタになり、かつ `describe_faulted_device` と `redacted_summary` は長さ `4` 文字以上の登録済み秘密値および構造化キー値を含まない。
- `I2`: トップバーの `"audio-status-label"` ピルは全状態（`ACTIVE`、`DEGRADED`、および `STOPPED`）で高さ `>= 24.0 px`（`WCAG_TARGET_MIN_PX`）を満たし、`680x720` の狭幅ビューポートでも `top-bar-status-row` から横にはみ出さず、`DEGRADED` または `STOPPED` 状態では必ず `IconKind::Warning` SVG アイコンとクリック誘導（`Fix` および `IconKind::ChevronRight`）を含み、`ACTIVE` 状態ではそれらを含まない。
- `I3`: `diagnose_degraded_status` が生成する `headline` と `summary_line` と各カードの `friendly_title` / `title` は互いに同一文字列を持たず、初期状態（`details_expanded == false`）のモーダルでは開発者向け要素（`raw_error`、`Restart Daemon`、`Open Driver Settings`、`Open Logs`、および `Copy Diagnostic Summary`）を非表示にする。
- `I4`: `DegradedAction::SwitchToSafeBuffer { target_frames: 512 }`（`"Use Safer Buffer (512)"`）は `configured_buffer_frames < 512` かつバッファ関連劣化（`TimerFallback`、`BufferOrSampleRateMismatch`、または `FaultReasonKind::StreamOpenFailed`）がある場合に限り `actions` へ含まれ、`configured_buffer_frames >= 512` のときは無効状態でも `actions` に含まれない。
- `I5`: `severity != DiagnosisSeverity::Healthy` のとき、モーダル主領域には少なくとも 1 つの有効（`enabled == true`）な 1 クリック復旧アクションが存在し、`FaultedSourceKind::SeButton` には `TurnOffChannel` を生成せず（`ChooseAudioFile` または `Retry` のみ）、`os_settings_supported == false` 時の `PermissionDenied` には設定ボタンを出さず手順テキストと `Retry` を提示し、`faulted_devices` が空のまま `faulted_slots > 0`（旧デーモン接続時等）である場合は平易な案内と有効な `Retry` アクションを提示する。
- `I6`: `DegradedAction::TurnOffChannel` は `FaultedSourceKind::Input` または `OutputBus` に対して `VoxidApp::dispatch_action`（`StateAction::SetInputEnabled` または `SetBusEnabled`）経由で `enabled = false` にし、`ChooseAudioFile` は `SetInputAudioFile` または `SetSeButtonAudioFile` 経由でファイル再ロード後に `file_source_faults` を解除して、対象が唯一の劣化原因であれば `faulted_devices` 空かつ `DiagnosisSeverity::Healthy`（`ACTIVE`）へ復帰する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `faulted_devices` 欠落 JSON + 秘密値入り `raw_error` | 旧 JSON は `faulted_devices == []` で成功、`describe_faulted_device` と `redacted_summary` は秘密値を `[REDACTED]` へ置換 | `I1` |
| `audio_status` が `ACTIVE` / `DEGRADED` / `STOPPED`（`680x720` 狭幅含む） | 全状態でピル高さ `>= 24.0 px` かつ横溢れなし、`DEGRADED` と `STOPPED` のみ `Warning` + `Fix` + `ChevronRight` を描画 | `I2` |
| 単一障害（`AirPods Pro` `DeviceNotFound`）、`details_expanded = false` | `headline` != `summary_line` != `friendly_title`、かつ `raw_error` / `Open Logs` / `Open Driver Settings` / `Restart Daemon` が非表示 | `I3` |
| `TimerFallback` で `configured_buffer_frames = 511` / `512` / `1024` | `511` では `Use Safer Buffer (512)` が有効で提示、`512` および `1024` では完全に非表示 | `I4` |
| `SeButton` `FileMissing`、非 macOS `PermissionDenied`、および旧デーモン（`faulted_slots = 1`） | `SeButton` に `TurnOffChannel` なし、非対応 OS に設定ボタンなし、いずれも有効な 1 クリック復旧アクションが 1 件以上存在 | `I5` |
| 未接続 `in-7` (`AirPods Pro`) 1 件で `Turn Off`、または欠損ファイル再選択で `Choose Audio File` 実行 | `dispatch_action` 経由で `faulted_devices` が空になり、`is_audio_degraded() == false` かつ `ACTIVE` へ復帰 | `I6` |

## 受けいれ条件

- `A1`: トップバー `audio-status-label` の実描画高さが `ACTIVE`、`DEGRADED`、および `STOPPED` のすべてで `24.0 px` 以上であり、`DEGRADED` および `STOPPED` 時に警告 SVG アイコン（`IconKind::Warning`）と `Fix` 誘導および `IconKind::ChevronRight` が表示され、`680x720` 狭幅でも横溢れせず、`ACTIVE` 時は従来どおり静かな表示（`CPU:` 追加で幅増加および左寄せ維持）であること。
- `A2`: `IoDiagnosticsSnapshot` が `faulted_devices`（`device_id`、`display_name`、`source_kind`、`direction`、`driver_device`、`reason_kind`、`raw_error`）を IPC 経由で返却し、`faulted_devices` を欠く旧デーモン応答でもエラーにならず、`assets/bgm_loop.wav` 等の `Input` 欠損と `SeButton` 欠損、ならびに出力失敗も `faulted_devices` へ記録され、`is_audio_degraded()` がそれを検知すること。
- `A3`: 未接続デバイス（`DeviceNotFound`、例: `AirPods Pro`）が原因の `DEGRADED` モーダルで重複見出しが出ず、平易な説明と `Turn Off "AirPods Pro"` が提示され、1 クリックで `enabled = false` になり `ACTIVE` へ復帰すること。また `Choose Audio File`（モックダイアログ経由）で `SetInputAudioFile` または `SetSeButtonAudioFile` を実行すると `EmbeddedInGui` および `AttachedClient` の双方で `file_source_faults` が解除され、`buffer_frames >= 512` 時に `Use Safer Buffer (512)` が表示されないこと。
- `A4`: `Details / Advanced` トグルの初期状態が折りたたみ（`false`）であり、展開時のみ `Restart Daemon`、`Open Driver Settings`、`Open Logs`、`Copy Diagnostic Summary`、およびマスク済み `raw_error` が表示されること。また `os_settings_supported == false` 環境の `PermissionDenied` では設定ボタンではなく手順案内と `Retry` が表示され、旧デーモン互換フォールバック（`faulted_devices` 空かつ `faulted_slots > 0`）で平易な案内と有効な `Retry` が提示されること。
- `A5`: **実機目視確認**: macOS 実機で未接続 Bluetooth マイク、欠損音声ファイル、および低バッファ `128` などの実障害を起こした状態で `voxid-gui` を起動し、トップバー `DEGRADED` ピルの視認性とクリック発見性、モーダルの重複なしと非 IT 用語、ならびに `Turn Off "<name>"` による 1 クリック復旧を目視確認する。

## テスト設計

単体テストおよび GPUI 結合テストは以下の命名規則で実装する。

- `adr0197_i1_a2_faulted_device_snapshot_compat_file_missing_and_redaction`: `FaultedDeviceEntry`（`Input`、`OutputBus`、`MasterOutput`、および `SeButton`）を含むスナップショット往復、`faulted_devices` 欠落 JSON の後方互換デシリアライズ、`load_file_sources` 欠損（`assets/bgm_loop.wav` と `SeButton`）の `FileMissing` 記録、`set_output_enabled` 失敗と回復時の追加および除去、`is_audio_degraded()` の `faulted_devices` 検知、ならびに長さ 4 文字以上の秘密値の `[REDACTED]` 置換を検証する。
- `adr0197_i2_a1_top_bar_status_pill_min_height_and_affordance`: `#[gpui::test]` で `ACTIVE`、`DEGRADED`、および `STOPPED` の `audio-status-label` 実測 `height >= 24.0 px`、`DEGRADED` および `STOPPED` 双方での `Warning` SVG と `Fix` と `ChevronRight` 表示、`680x720` 狭幅時の横溢れなし、ならびに `ACTIVE` 時の静粛表示と左寄せおよび幅変化を検証する。
- `adr0197_i3_a4_modal_no_duplicate_title_and_advanced_collapsed`: `#[gpui::test]` で単一障害時にヘッダ見出し、要約、およびカード見出しが重複しないこと、ならびに `Details / Advanced` 折りたたみ時に技術ボタンと `raw_error` が描画されず、クリック展開時のみ描画されることを検証する。
- `adr0197_i4_a3_safe_buffer_hidden_when_at_or_above_512`: `configured_buffer_frames` が `256`、`511`、`512`、および `1024` の各境界で `Use Safer Buffer (512)` の出現と非表示を検証する。
- `adr0197_i5_a4_reason_specific_actions_and_legacy_daemon_fallback`: `DeviceNotFound`、`PermissionDenied`（`os_settings_supported == true` と `false` および 4 権限アクション分岐）、`FileMissing`（`Input` 対 `SeButton` の `Turn Off` 有無）、`SampleRateMismatch` の原因別アクション生成、ならびに `faulted_devices` 空かつ `faulted_slots == 1` の旧デーモン互換フォールバックを検証する。
- `adr0197_i6_a3_turn_off_and_file_reselect_restores_active_via_dispatch_action`: `#[gpui::test]` で未接続 `in-7`（`AirPods Pro`）への `Turn Off "AirPods Pro"` 実行、`Choose Another Device` 実行時の `ChannelId`（`OUTPUT_CHANNEL_ID_OFFSET` 分岐）とピッカーキャンセル時の `active_picker_replace_channel` 解除、ならびにモック `AudioFilePicker` 経由の `SetInputAudioFile` および `SetSeButtonAudioFile`（`AttachedClient` の `CommitConfig` 再ロード含む）による `file_source_faults` 解除と `ACTIVE` 復帰を検証する。
- **既存ソースおよびテストの更新**: `IconKind::Warning` 追加に合わせて [icons.rs#L28, L117](../../crates/voxid-gui/src/icons.rs#L28)、[adr0075_svg_icons.rs#L134](../../crates/voxid-gui/tests/adr0075_svg_icons.rs#L134)、および [adr0178_ui_catalog.rs#L118](../../crates/voxid-gui/tests/adr0178_ui_catalog.rs#L118) の期待値 `16` を `17` へ更新する。あわせて [degraded_modal.rs#L586](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L586) を `spec.action.clone()` へ変更し、[adr0192_degraded_diagnosis_ui.rs#L362, L399, L742](../../crates/voxid-gui/tests/adr0192_degraded_diagnosis_ui.rs#L362) の `IoDiagnosticsSnapshot` 初期化へ `faulted_devices: Vec::new()` を追加するとともに、`DegradedDiagnosisInput` 初期化への `os_settings_supported` 追加、`512` フレーム時に無効ボタン残存を検査する箇所、および `summary_line` が `reasons[0].title` と一致することを前提とする箇所を本 ADR の仕様に合わせて更新する。
- **手動検証 (`A5`)**: macOS 実機で `voxid-gui` を起動し、未接続の Bluetooth 入力（例: AirPods Pro）を有効にした状態でトップバーの警告アイコン付き `DEGRADED` ピルをクリックし、重複見出しや開発者用語のないモーダルから `Turn Off` 1 クリックで `ACTIVE` に戻ることを目視確認する。

## トレードオフ

`IoDiagnosticsSnapshot` を拡張する案と、`TelemetryShmHeader`（共有メモリ）や `StatusResp`（70 バイト固定バイナリ）を拡張する案を比較し、前者のコールド JSON IPC 拡張を選んだ。
ホットパスである SHM や `StatusResp` へ可変長のデバイス名やエラー文字列を入れると固定長レイアウト互換性とゼロアロケーション性を壊すが、`IpcRequest::IoDiagnostics` への `#[serde(default)]` フィールド追加なら旧デーモン互換とホットパス無負荷を両立できる。

また、`Switch to Safe Buffer (512)` を既定値 `>= 512` 時に無効ボタンとして残す案と完全に非表示にする案を比較し、非表示にする案を選んだ。
既に `512` フレームで動作している利用者に押せないボタンと長い言い訳を見せても混乱を増やすだけであるため、有効な手順（デバイスのオフや再選択）だけに視線を集中させる方が復旧成功率が高い。

さらに、`Restart Daemon`、`Open Driver Settings`、`Open Logs`、`Copy Diagnostic Summary`、および `raw_error` を折りたたみの `Details / Advanced` へ移したため、開発者がログへ到達するには 1 クリック増える。
それでも、主たる利用者である非 IT ユーザーが初見で迷わずに復旧できることを優先し、詳細展開トグルをモーダル最下部に常設することで開発者導線も 1 クリックの距離に保った。

## 参考文献

- `root ADR 0056`: [0056-wcag-target-size-typography-and-se-filter-layout.md](0056-wcag-target-size-typography-and-se-filter-layout.md)
- `root ADR 0075`: [0075-design-principle-svg-icons-no-text-fallback.md](0075-design-principle-svg-icons-no-text-fallback.md)
- `root ADR 0166`: [0166-binary-ipc-and-live-diff-commit.md](0166-binary-ipc-and-live-diff-commit.md)
- `root ADR 0178`: [0178-gui-architecture-and-ui-component-catalog.md](0178-gui-architecture-and-ui-component-catalog.md)
- `root ADR 0179`: [0179-ui-control-hover-and-active-feedback.md](0179-ui-control-hover-and-active-feedback.md)
- `root ADR 0182`: [0182-daemon-diagnostics-log-output.md](0182-daemon-diagnostics-log-output.md)
- `root ADR 0188`: [0188-macos-tap-buffer-metrics-and-output-ring-fade.md](0188-macos-tap-buffer-metrics-and-output-ring-fade.md)
- `root ADR 0189`: [0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)
- `root ADR 0190`: [0190-linux-pipewire-native-dynamic-virtual-nodes.md](0190-linux-pipewire-native-dynamic-virtual-nodes.md)
- `root ADR 0191`: [0191-windows-virtual-audio-driver-and-terminal-free-installer.md](0191-windows-virtual-audio-driver-and-terminal-free-installer.md)
- `root ADR 0192`: [0192-degraded-status-diagnosis-and-recovery-ui.md](0192-degraded-status-diagnosis-and-recovery-ui.md)
- WCAG 2.2 AA 調査レポート: [2026-12-20-wcag-2-2-aa.md](../research/2026-12-20-wcag-2-2-aa.md)
- 関連実装（`main` `7d80546`）: `crates/voxid-gui/src/degraded.rs`、`crates/voxid-gui/src/app/views/degraded_modal.rs`、`crates/voxid-gui/src/app/views/top_bar.rs`、`crates/voxid-gui/src/app/driver_assets.rs`、`crates/voxid-gui/src/ui/controls.rs`、`crates/voxid-gui/src/icons.rs`、`crates/voxid-gui/src/bridge/audio_io.rs`、`crates/voxid/src/io.rs`、`crates/voxid/src/engine/mod.rs`、`crates/voxid/src/engine/runtime.rs`、`crates/voxid-cli/src/engine_cmd.rs`
