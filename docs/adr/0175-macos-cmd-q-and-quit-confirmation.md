# ADR 0175: macOS の Cmd+Q 終了対応と録音中および送出中の確認ダイアログ

Status: superseded-pending {"changes":[{"part":"DetachKeepDaemon 時の終了挙動（トレイ常駐維持）","by":["docs/adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md"],"kind":"replace"},{"part":"実装すること / 2. 終了入口の統一とモード別の後始末","by":["docs/adr/0263-send-audio-file-changes-off-ui-thread.md"],"kind":"supplement","note":"溜めた録音の停止を待ってから終了する。"},{"part":"実装すること / 2. 終了入口の統一とモード別の後始末","by":["docs/adr/0278-apply-device-changes-off-ui-thread.md"],"kind":"supplement","note":"音を止める変更が認められるのを待ってから終了し、待つ間も Quit Anyway を選べる。"}],"depends":["docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0164-system-tray-menubar-status-and-bypass.md"]}

## 文脈

voxid はデスクトップ常駐オーディオルーターとして動作し、GUI（`voxid-gui`）のライフサイクルは [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) で定義された 2 つのモード（常駐デーモン接続の `RuntimeMode::AttachedClient` とインプロセス実行の `RuntimeMode::EmbeddedInGui`）で異なる意味を持つ。
しかし、現状の `voxid-gui` は macOS の標準終了操作である `Cmd+Q` およびネイティブアプリケーションメニューの `Quit voxid` を登録していない。
そのため、macOS 上で `Cmd+Q` を押しても期待どおりに終了処理へ入れず、未保存の設定フラッシュや終了時の後始末が一貫して動作しない。

さらに、現状の終了経路（ウィンドウ閉鎖および [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) のシステムトレイ終了メニュー）は、録音中（`recording_active == true`）であっても確認なしで終了を実行する。
特に `EmbeddedInGui` や `Stop Engine & Quit` の経路では、WAV ヘッダーの確定や利用者の意図確認を行わないまま終了してしまい、収録中の音声損失を招くおそれがある。
また `on_app_quit` と `Drop` は `AttachedClient` モードでも無条件に OS 出力ミュートを復元しており、常駐デーモンが継続稼働している状態でミュート状態を崩す不整合が残っている。

一方で、次期フェーズ（rc3）では [ADR 0169](0169-network-audio-server-and-remote-sources.md) のネットワーク音声送信（`voxid server send` 相当のローカル送出）および [ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) のミックスマイナス配信および送出機能が加わる予定である。
そこで本 ADR では、macOS の `Cmd+Q` 終了経路を整備するとともに、録音中の確認ダイアログを統一フローとして導入し、rc3 のネットワーク音声送出中確認も同じダイアログ機構へ差し込める拡張点（`QuitGuardReason`）を定義する。

## 調査した事項

`.worktrees/adr-proposals-rc2` の GUI 実装と依存中の `gpui 0.3.0` / `gpui_platform_macos 0.3.0` を調査し、以下の事実を確認した。

- **ネイティブメニューと終了アクションの未登録**: [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L346-L371) の `application().run(...)` は `cx.set_menus(...)`、`cx.bind_keys(...)`、および終了用アクションハンドラを一切呼び出していない。そのため、macOS のメニューバーに `Quit voxid`（`Cmd+Q`）が存在しない。
- **GPUI 0.3.0 の終了キャンセル制約**: `gpui-0.3.0/src/app.rs:3105-3118` の `App::on_app_quit` はコメントに `"It is not possible to cancel the quit event at this point."` と明記しており、`gpui_platform_macos-0.3.0/src/platform.rs:94-95,1439-1447` は `applicationWillTerminate:` のみを登録し、`applicationShouldTerminate:` を登録していない。一方で、`App::set_menus`（`gpui-0.3.0/src/app.rs:3164-3167`）と `App::bind_keys`（`gpui-0.3.0/src/app.rs:2995`）を組み合わせると、`gpui_platform_macos-0.3.0/src/platform.rs:380-415,1180-1191` が `NSMenuItem` に `keyEquivalent` と `NSEventModifierFlags::Command` を設定し、`terminate:` ではなく `handleGPUIMenuItem:` 経由で GPUI の `on_action`（`gpui-0.3.0/src/app.rs:3014`）へ配送する。したがって、確認ダイアログによる終了キャンセルを確実に成立させるには、`on_app_quit` ではなく終了アクションおよび `on_key_down` の手前で判定する必要がある。
- **ウィンドウ閉鎖とトレイ終了の現状**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12270-L12277) の `window.on_window_should_close` は `this.flush_pending_save()` を呼ぶだけで常に `true` を返す。[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4845-L4880) の `dispatch_tray_action` は、`QuitGuiKeepDaemon`（L4860-L4871）では OS ミュートを復元せずに `bridge.shutdown()` を呼び、`StopEngineAndQuit`（L4872-L4878）では `restore_os_output_mute_on_exit()` を呼んで `bridge.stop_engine_and_shutdown()` を呼ぶが、どちらも `recording_active` を検査しない。[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L423-L432) の `start_system_tray_loop` は上記 outcome を受けて即座に `cx.update(|cx| cx.quit())` を実行する。
- **終了時の OS ミュート復元の不整合**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1576-L1583) の `cx.on_app_quit` と [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12255-L12262) の `impl Drop for VoxidApp` は、`RuntimeMode` を判定せずに `self.restore_os_output_mute_on_exit()`（L3115-L3119）を呼んでいる。そのため、`AttachedClient` でデーモンを残す終了でも GUI 側が OS ミュートを解除してしまう。
- **録音状態の取得経路の非対称性**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L6420-L6424) の `is_runtime_recording_active` は `self.runtime` のみを参照するため、`AttachedClient` では常に `false` になる。一方、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1371-L1452) の `GuiEngineBridge::status` は、`EmbeddedInGui` では `rt.status()`、`AttachedClient` では `IpcRequest::Status` を送って `AudioEngineStatus`（[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L351-L376) の `recording_active` L367、`recording_elapsed_ms` L369）を返すが、IPC 失敗時は `recording_active: false` の既定値（L1446）を返す。録音停止は [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L6462-L6484) の `stop_recording` が両モードに対応している。
- **既存ショートカットおよびモーダルの規約**: [ADR 0052](0052-os-standard-settings-shortcut.md) は [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L17294-L17307) の純粋関数 `is_settings_shortcut` を定義し、ルート `.on_key_down`（L12348-L12354）と Settings モーダルの `.on_key_down`（L14821-L14827）で判定している。既存の同意確認モーダルは `UiBlockingReason::UserConsentRequired` と `ConsentPromptState`（[crates/voxid/src/ui_state/loading.rs](../../crates/voxid/src/ui_state/loading.rs#L14-L38)）を使い、`render_consent_modal`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L15590-L15671)）で 2 ボタン（Cancel / Confirm）を描画する。
- **bridge の基本 API**: `GuiEngineBridge::mode`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1231-L1233)）、`is_connected`（L1237-L1239）、`flush_pending_save`（L2555-L2566）、`stop_engine_and_shutdown`（L2801-L2807）、`shutdown`（L2815-L2873）が既に実装されている。

## 実装すること

### 1. macOS のネイティブメニューと `Cmd+Q` ショートカットの登録

macOS ビルド（`#[cfg(all(target_os = "macos", feature = "native-window"))]`）では、起動時に [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L346-L371) で `QuitVoxid` アクションを定義して `cx.bind_keys` で `cmd-q` を割り当て、`cx.set_menus` でアプリケーションメニュー（`voxid` 配下の `Quit voxid`）を登録する。
`Quit voxid` 選択時は `cx.on_action` 経由で `VoxidApp::request_quit(QuitRequestSource::MenuQuit)` を呼び出す。
なお、`cx.set_menus` で `MenuItem::action("Quit voxid", QuitVoxid)` を渡すと、GPUI が `handleGPUIMenuItem:` へルーティングするため、`NSApplication::terminate:` が直接呼ばれて確認ダイアログをバイパスする事態を防げる。

同時に、[ADR 0052](0052-os-standard-settings-shortcut.md) の `is_settings_shortcut` と同じパターンで純粋関数 `is_quit_shortcut(keystroke: &gpui::Keystroke) -> bool` を [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に追加する。
macOS では `key.eq_ignore_ascii_case("q")` かつ `modifiers.platform && !modifiers.control && !modifiers.alt && !modifiers.shift` のみを `true` とし、他 OS では常に `false` を返す。
ルート `.on_key_down`（L12348-L12354）および Settings モーダルの `.on_key_down`（L14821-L14827）は `is_quit_shortcut` を評価し、一致時はテキスト入力フォーカス中であっても文字入力や伝播を止めて `request_quit(QuitRequestSource::CmdQ)` を呼ぶ。
ただし、確認ダイアログが既に開いている間は再度の `Cmd+Q` でダイアログを二重表示したり即時終了したりせず、現在の確認ダイアログを維持する。

### 2. 終了入口の統一とモード別の後始末

すべての終了入口（`CmdQ`、`MenuQuit`、`WindowClose`、`TrayQuitGui`、`TrayStopEngineAndQuit`）を `VoxidApp::request_quit(&mut self, source: QuitRequestSource) -> QuitRequestOutcome` へ集約する。
`resolve_quit_target_mode(source, runtime_mode, daemon_connected)` は、`daemon_connected` に `GuiEngineBridge::is_connected()`（[ADR 0174](0174-tray-daemon-status-and-restart.md) で `!self.shut_down && self.daemon_lifecycle_state.is_connected()` へ更新される）を渡し、停止済みデーモンを `AttachedClient` 接続中と誤認して `DetachKeepDaemon` へ倒さないよう次の規則で終了種別 `QuitTargetMode` を決定する。

- `TrayStopEngineAndQuit`: 常に `QuitTargetMode::StopEngine` とする。
- `CmdQ` / `MenuQuit` / `WindowClose` / `TrayQuitGui`: `runtime_mode == RuntimeMode::AttachedClient && daemon_connected` のときは `QuitTargetMode::DetachKeepDaemon` とし、それ以外（`EmbeddedInGui` など）は `QuitTargetMode::StopEngine` とする。ただし `TrayQuitGui` で `DetachKeepDaemon` できない場合は [ADR 0164](0164-system-tray-menubar-status-and-bypass.md) に従い操作を無視する（`QuitRequestOutcome::Ignored`）。

終了を確定して `execute_quit(&mut self, mode: QuitTargetMode, stop_guards_first: bool)` を呼ぶときは、まずガード停止（rc2 では `stop_guards_first == true` かつ録音中なら `bridge.stop_recording()` で WAV ヘッダーを確定）を実行し、続いて `bridge.flush_pending_save()` で未保存の `config.toml` 変更を原子的に書き出す。
OS 出力ミュート復元（`restore_os_output_mute_on_exit()`）は `mode == QuitTargetMode::StopEngine` のときのみ実行し、`QuitTargetMode::DetachKeepDaemon` では実行しない。
`cx.on_app_quit` と `impl Drop for VoxidApp` も同じ条件（`self.stop_engine_on_exit || self.bridge_mode() == Some(RuntimeMode::EmbeddedInGui)`）でのみ OS ミュートを復元するように修正し、`AttachedClient` での強制終了やシグナル終了時でも稼働中のデーモンのミュート状態を保護する。

`window.on_window_should_close`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12270-L12277)）は `request_quit(QuitRequestSource::WindowClose)` を呼び、`QuitRequestOutcome::ProceedQuit` のときだけ `true` を返し、`ShowConfirmation` のときは `false` を返してウィンドウを閉じずに確認ダイアログを表示する。
同様に `dispatch_tray_action`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4843-L4880)）は `bridge.shutdown()` を直接呼ぶ代わりに `request_quit` へ委譲し、`QuitRequestOutcome::ShowConfirmation` を新しい `TrayDispatchOutcome::ShowQuitConfirmation` へ写像する。
`start_system_tray_loop`（[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L411-L428)）は `QuitGuiKeepDaemon` または `StopEngineAndQuit` を受け取ったときだけ `cx.quit()` を呼び、`TrayDispatchOutcome::ShowQuitConfirmation` を受け取ったときはウィンドウを前面化して確認ダイアログを表示する。

### 3. 録音中の確認判定と `QuitGuardReason` による拡張設計

終了時の録音判定は `is_runtime_recording_active`（`AttachedClient` で常に `false`）を使わず、新しいヘルパー `GuiEngineBridge::is_recording_active_for_quit(&self, cached_status: &AudioEngineStatus) -> (bool, u64)` で取得する。
このヘルパーは `EmbeddedInGui` では `self.runtime.status()` を、`AttachedClient` では `IpcRequest::Status` の結果を返し、IPC 失敗時または `bridge == None` のときだけ UI キャッシュ `cached_status` へフォールバックする。

終了を保留すべき理由は、拡張可能な列挙型 `#[non_exhaustive] pub enum QuitGuardReason` で表す。
rc2 では `RecordingActive { elapsed_ms: u64 }` のみをアクティブなバリアントとして実装し、純粋関数 `evaluate_quit_guards` が現在有効なガード一覧を返す。
rc3（[ADR 0169](0169-network-audio-server-and-remote-sources.md) / [ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md)）では、同じフローを変更せずにネットワーク送出ガード（例: `NetworkTransmitActive { stream_count: usize, total_egress_kbps: u32 }`）を述語リストへ追加するだけで確認ダイアログと停止経路へ組み込める。

確認ダイアログの選択肢は `QuitTargetMode` とガード一覧から `build_quit_confirmation_plan` で生成する。

- **`DetachKeepDaemon`（`AttachedClient` の `Cmd+Q` / ウィンドウ閉鎖 / トレイ `Quit GUI`）**:
  `Cancel`（中止、既定選択）、`Quit GUI (Keep Recording)`（録音とデーモンを維持して GUI のみ終了）、および `Stop Recording & Quit`（録音を停止して WAV を確定し、デーモンは維持したまま GUI を終了）の 3 択を表示する。
  `AttachedClient` では GUI を閉じてもデーモンが録音および配信を継続できるのが [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) の設計意図であるため、継続終了と停止終了の両方を選べるようにする。
- **`StopEngine`（`EmbeddedInGui` の全終了入口、およびトレイ `Stop Engine & Quit`）**:
  エンジン停止時は録音や送出を継続できないため、`Cancel`（中止）と `Stop Recording & Quit`（録音を停止して WAV を確定し、OS ミュートを復元してエンジンと GUI を停止）の 2 択のみを表示し、実行不可能な「継続して終了」ボタンは表示しない。

複数のガードが同時に有効になる rc3 では、`build_quit_confirmation_plan` が全ガード理由をメッセージに列挙し、ボタン文言を `Quit GUI (Keep Running)` および `Stop All & Quit` に切り替える。
停止処理で `stop_recording()` 等がエラーを返した場合は終了を中止し、`self.last_error` にエラー詳細を保持して確認ダイアログを閉じた状態で UI へ通知する（利用者が明示的に再試行または別操作を選べるようにする）。

### 4. 確認ダイアログの描画とキーボード操作

既存の `ConsentPromptState`（[crates/voxid/src/ui_state/loading.rs](../../crates/voxid/src/ui_state/loading.rs#L31-L38)）は 2 ボタン固定（`confirm_label` / `cancel_label`）であるため、3 択を扱えるよう `VoxidApp` に `quit_confirmation: Option<QuitConfirmationState>` を保持し、専用の `render_quit_confirmation_modal` で描画する。
スタイルとバックドロップの操作ブロック規約は既存の `render_consent_modal`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L15590-L15671)）に揃え、モーダル表示中は `Escape` キーで `Cancel` を実行する。
また `Escape` は他のピッカーやコンテキストメニューより優先して確認ダイアログを閉じる。

## 実装しないこと

- macOS 以外の OS における `Ctrl+Q` / `Alt+F4` キーバインドの独自追加（本 ADR のショートカット追加は macOS の `Cmd+Q` のみを対象とする。ただし、既存ウィンドウ閉鎖とトレイ終了における録音中確認ダイアログは全 OS で有効とする）。
- ユーザーによる終了ショートカットや確認ダイアログ抑止オプション（`don't ask again`）の設定 UI および `config.toml` 永続化。
- rc3 で定義されるネットワーク音声送出の実装そのもの、および送信停止 IPC コマンドの追加（本 ADR では `QuitGuardReason` と述語合成の契約のみを定義する）。
- OS 強制終了（`SIGKILL`、`Force Quit`）時の確認ダイアログ表示。

## 型とデータ構造

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（または新設の純粋モジュール `crates/voxid-gui/src/quit_guard.rs`）に以下の型と純粋関数を追加する。

```rust
/// 終了要求の発生元。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitRequestSource {
    CmdQ,
    MenuQuit,
    WindowClose,
    TrayQuitGui,
    TrayStopEngineAndQuit,
}

/// 終了時のエンジンライフサイクル方針。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitTargetMode {
    /// AttachedClient で常駐デーモンを生かしたまま GUI だけ終了する。
    DetachKeepDaemon,
    /// EmbeddedInGui または明示的な Stop Engine & Quit でエンジンごと停止する。
    StopEngine,
}

/// 確認なし終了を阻止する理由（rc3 でネットワーク送出ガードを追加するため non_exhaustive）。
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuitGuardReason {
    /// ローカル WAV 録音が進行中。
    RecordingActive { elapsed_ms: u64 },
    // rc3 extension contract (ADRs 0169 / 0172):
    // NetworkTransmitActive { stream_count: usize, total_egress_kbps: u32 },
}

/// 終了ガード判定に渡すスナップショット。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QuitGuardContext {
    pub recording_active: bool,
    pub recording_elapsed_ms: u64,
}

/// 拡張可能なガード述語。rc3 では送出中判定の関数を同じスライスへ登録する。
pub type QuitGuardPredicate = fn(&QuitGuardContext) -> Option<QuitGuardReason>;

/// ダイアログ内の各ボタンに対応する確定操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitConfirmationChoice {
    Cancel,
    QuitKeepDaemonRunning,
    StopActiveAndQuit,
}

/// 確認ダイアログの表示計画（純粋モデル）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuitConfirmationPlan {
    pub target_mode: QuitTargetMode,
    pub reasons: Vec<QuitGuardReason>,
    pub title: String,
    pub message: String,
    pub cancel_label: &'static str,
    pub keep_running_label: Option<&'static str>,
    pub stop_and_quit_label: &'static str,
}

/// VoxidApp が保持する表示中の終了確認状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuitConfirmationState {
    pub source: QuitRequestSource,
    pub plan: QuitConfirmationPlan,
}

/// request_quit の結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitRequestOutcome {
    Ignored,
    ProceedQuit(QuitTargetMode),
    ShowConfirmation(QuitTargetMode),
}

/// OS 標準の終了ショートカット判定（macOS: Cmd+Q のみ、他 OS: 常に false）。
pub fn is_quit_shortcut(keystroke: &gpui::Keystroke) -> bool;

/// 発生元とランタイム状態から終了方針を決定する。
pub fn resolve_quit_target_mode(
    source: QuitRequestSource,
    runtime_mode: RuntimeMode,
    daemon_connected: bool,
) -> Option<QuitTargetMode>;

/// 登録済み述語群から有効な終了ガード理由を収集する。
pub fn evaluate_quit_guards(
    predicates: &[QuitGuardPredicate],
    ctx: &QuitGuardContext,
) -> Vec<QuitGuardReason>;

/// 終了方針とガード理由一覧から確認ダイアログ計画を組み立てる。
pub fn build_quit_confirmation_plan(
    target_mode: QuitTargetMode,
    reasons: Vec<QuitGuardReason>,
) -> Option<QuitConfirmationPlan>;

// VoxidApp に追加するフィールドとヘルパー（crates/voxid-gui/src/app.rs）。
pub struct VoxidApp {
    // ... 既存フィールド ...
    quit_confirmation: Option<QuitConfirmationState>,
    stop_engine_on_exit: bool,
}

impl VoxidApp {
    /// 接続中の bridge があればその RuntimeMode を返す。
    fn bridge_mode(&self) -> Option<RuntimeMode>;
}

// TrayDispatchOutcome（crates/voxid-gui/src/tray.rs）に追加するバリアント。
pub enum TrayDispatchOutcome {
    // ... 既存バリアント ...
    ShowQuitConfirmation,
}
```

rc3 の拡張時は、`QuitGuardReason` へのバリアント追加、`QuitGuardContext` への送出状態フィールド追加、`DEFAULT_QUIT_GUARD_PREDICATES` への述語追加、および `stop_active_guards` 内の停止呼び出し追加のみを行い、`request_quit`、`execute_quit`、および `render_quit_confirmation_modal` の制御フローは変更しない。

## 不変条件

- `I1`: `is_quit_shortcut` は macOS で `key.eq_ignore_ascii_case("q")` かつ `modifiers.platform == true` かつ `control == false && alt == false && shift == false` のときに限り `true` を返し、macOS 以外では常に `false` を返す。
- `I2`: `resolve_quit_target_mode` は `TrayStopEngineAndQuit` で常に `Some(StopEngine)`、`TrayQuitGui` かつ `!(AttachedClient && daemon_connected)` で `None`、その他の入口では `AttachedClient && daemon_connected` のときだけ `Some(DetachKeepDaemon)`、それ以外で `Some(StopEngine)` を返す。
- `I3`: `evaluate_quit_guards` が非空の `Vec<QuitGuardReason>` を返すとき、`request_quit` はどの `QuitRequestSource` であっても終了実行（`shutdown` / `stop_engine_and_shutdown` / `cx.quit`）を行わず `ShowConfirmation(mode)` を返し、`build_quit_confirmation_plan` の `keep_running_label` は `DetachKeepDaemon` のときだけ `Some(...)`、`StopEngine` のとき `None` になる。
- `I4`: `execute_quit` は `flush_pending_save()` を必ず実行し、`StopEngine` のときだけ `restore_os_output_mute_on_exit()` を呼び、`DetachKeepDaemon` では `restore_os_output_mute_on_exit()` と `IpcRequest::Shutdown` を呼ばずに常駐デーモンを生かしたまま終了する。`on_app_quit` と `Drop` も同じ条件で OS ミュート復元を制限する。
- `I5`: 確認ダイアログ表示中に再度 `request_quit`（`Cmd+Q` 等）が呼ばれても、ダイアログの二重生成や無確認終了は起きず、`Escape` または `Cancel` 選択で `quit_confirmation` は `None` に戻り録音状態は継続する。
- `I6`: `StopActiveAndQuit` 選択時に `stop_recording()` が失敗した場合、`execute_quit` は `shutdown` / `cx.quit` を呼ばずに終了を中止し、`last_error` に失敗理由を記録する。
- `I7`: `evaluate_quit_guards` は空の述語スライスなら常に空を返し、任意のカスタム述語（rc3 のネットワーク送出ガードを含む）を追加すると、同一の `QuitConfirmationPlan` 生成と確認フローを通じて無確認終了を阻止する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| macOS で `Cmd+Q`（`platform=true`, 他修飾キー `false`、`q` または `Q`）を押下 | `is_quit_shortcut == true` となり `request_quit(CmdQ)` が呼ばれる | `I1` |
| macOS で `q` 単独、`Cmd+Shift+Q`、`Cmd+Alt+Q`、`Ctrl+Q` を押下、または非 macOS で `Cmd+Q` を押下 | `is_quit_shortcut == false` となり終了しない | `I1` |
| `AttachedClient` 接続中かつ非録音で `Cmd+Q` / `WindowClose` / `TrayQuitGui` | `DetachKeepDaemon` で即時終了し、未保存設定をフラッシュし、OS ミュート復元とデーモン停止は行わない | `I2, I4` |
| `AttachedClient` 接続中で `TrayStopEngineAndQuit` | `StopEngine` となり、OS ミュートを復元した上で `IpcRequest::Shutdown` を送る | `I2, I4` |
| `EmbeddedInGui` で `TrayQuitGui` | `None`（`QuitRequestOutcome::Ignored`）となり終了しない | `I2` |
| 録音中（`recording_active == true`、`elapsed_ms == 0` を含む）に `AttachedClient` で `Cmd+Q` | `ShowConfirmation(DetachKeepDaemon)` を返し、`Cancel` / `Quit GUI (Keep Recording)` / `Stop Recording & Quit` の 3 択を表示 | `I3` |
| 録音中に `EmbeddedInGui` で `Cmd+Q` / `WindowClose`、または `AttachedClient` で `TrayStopEngineAndQuit` | `ShowConfirmation(StopEngine)` を返し、`keep_running_label == None` の 2 択のみ表示 | `I3` |
| 確認ダイアログ表示中に再度 `Cmd+Q` を押下 | 終了せず既存のダイアログ状態を維持する | `I5` |
| 確認ダイアログ表示中に `Escape` または `Cancel` を実行 | `quit_confirmation == None` となり、録音とアプリ稼働が継続する | `I5` |
| `StopActiveAndQuit` 時に `stop_recording()` が `Err` を返す | 終了を中止し、`last_error` にエラー文字列を格納する | `I6` |
| 空の述語一覧 `[]` / 単一のカスタム送出中述語（rc3 模擬）を渡す | 空なら `[]` で即時終了、カスタム述語が `Some(_)` を返せば `ShowConfirmation` を返す | `I7` |

## 受けいれ条件

- `A1`（自動テスト）: macOS の `Cmd+Q` 判定（大文字小文字、余分な修飾キー拒否、非 macOS での `false`）および `resolve_quit_target_mode` の全入口 × `RuntimeMode` 分岐が自動テストで検証される。
- `A2`（自動テスト）: 録音中（`AttachedClient` / `EmbeddedInGui` とも）にすべての終了入口で無確認終了が阻止され、`DetachKeepDaemon` では 3 択、`StopEngine` では 2 択の `QuitConfirmationPlan` が生成され、再 `Cmd+Q` が安全に無視され、`Escape` / `Cancel` で状態が維持されることが自動テストで検証される。
- `A3`（自動テスト）: 終了確定時に `flush_pending_save()` が実行され、`DetachKeepDaemon`（および `AttachedClient` の `on_app_quit` / `Drop`）では OS ミュートが復元されず、`StopEngine` では復元されること、また `stop_recording()` 失敗時に終了が中止されることが自動テストで検証される。
- `A4`（自動テスト）: `evaluate_quit_guards` に任意のカスタム述語（rc3 ネットワーク送出ガード模擬）を差し込んだ場合に、同一の `build_quit_confirmation_plan` フローで確認ダイアログ計画が生成されることが自動テストで検証される。
- `A5`（実機確認 / macOS）: 実機の macOS で `--features native-window,system-tray` ビルドを起動し、ネイティブメニューバーの `voxid > Quit voxid (Cmd+Q)` とキーボード `Cmd+Q` の両方で、非録音時は即座に終了（`AttachedClient` でデーモン生存および OS ミュート維持）、録音中は確認ダイアログ表示と `Cancel` / `Quit GUI (Keep Recording)` / `Stop Recording & Quit` の全分岐が動作すること、さらにテキスト入力フォーカス中および Settings パネル表示中でも `Cmd+Q` が効くことを確認する。

## テスト設計

自動テストは `crates/voxid-gui/src/app.rs`（または `quit_guard.rs`）の `mod tests` に追加する。

1. `adr0175_i1_a1_quit_shortcut_matches_macos_cmd_q_only`: macOS での `cmd-q` / `cmd-Q` が `true`、修飾なし `q`、`cmd-shift-q`、`cmd-alt-q`、および `ctrl-q` と非 macOS が `false` であることを検証する（`I1, A1`）。
2. `adr0175_i2_a1_resolve_quit_target_mode_matrix`: 全 5 種の `QuitRequestSource` × (`AttachedClient` 接続中 / 切断 / `EmbeddedInGui`) の組合せで `resolve_quit_target_mode` の戻り値を網羅検証する（`I2, A1`）。
3. `adr0175_i3_a2_recording_guard_blocks_all_sources_and_plans_buttons`: `recording_active == true`（`elapsed_ms == 0` を含む）のときに全終了入口が `ShowConfirmation` を返し、`DetachKeepDaemon` は 3 択、`StopEngine` は `keep_running_label == None` の 2 択になることを検証する（`I3, A2`）。
4. `adr0175_i4_a3_flush_and_os_mute_restore_follow_target_mode`: 未保存設定がある状態で `DetachKeepDaemon` と `StopEngine` を実行し、`config.toml` がフラッシュされること、`DetachKeepDaemon`（および `on_app_quit` / `Drop`）で OS ミュート復元回数が 0、`StopEngine` で 1 になることを検証する（`I4, A3`）。
5. `adr0175_i5_a2_repeat_cmd_q_and_escape_cancel_preserve_state`: 確認ダイアログ表示中の再 `request_quit` がダイアログを維持し、`Escape` / `Cancel` で `quit_confirmation` が `None` になって録音が継続することを検証する（`I5, A2`）。
6. `adr0175_i6_a3_stop_recording_failure_aborts_quit`: `stop_recording()` が失敗するテスト条件で `StopActiveAndQuit` が終了せず、`last_error` にエラー文字列が設定されることを検証する（`I6, A3`）。
7. `adr0175_i7_a4_extensible_quit_guard_predicates`: 空スライスで `[]` になること、および模擬 `QuitGuardPredicate` を追加して rc3 相当の確認ダイアログ計画が生成されることを検証する（`I7, A4`）。
8. 手動確認（`A5`）: macOS 実機で `voxid-gui --features native-window,system-tray` を起動し、非録音時の `Cmd+Q` / メニュー `Quit voxid`、録音中の各ボタン操作（`AttachedClient` および `--embedded` の両方）、テキスト入力中および Settings パネル表示中の `Cmd+Q`、終了後の `config.toml` 永続化とデーモン生存を確認する。

## トレードオフ

- **ネイティブメニュー（`cx.set_menus` + `on_action`）と `on_key_down` の併用**: `cx.set_menus` だけでも `Cmd+Q` は `on_action` へ届くが、フォーカス状態や `native-window` 以外の単体テスト（`keystroke` を直接流す経路）との互換性を保つため、[ADR 0052](0052-os-standard-settings-shortcut.md) と同様の `is_quit_shortcut` 判定を `on_key_down` 側にも残す。同じ `request_quit` を呼ぶため二重実行の害はない（確認ダイアログ表示中の再押下は `I5` で冪等に扱う）。
- **専用 `quit_confirmation` モーダル vs 既存 `ConsentPromptState` の拡張**: 既存 `ConsentPromptState` は 2 ボタン固定であり、`AttachedClient` での「キャンセル / 録音継続して GUI 終了 / 録音停止して終了」の 3 択を表現できない。`ConsentPromptState` を破壊的に書き換えると既存の削除確認テストや UI コード全体に影響が波及するため、専用状態 `quit_confirmation` と `render_quit_confirmation_modal` を用意し、見た目とバックドロップの規約のみ共通化する。
- **`#[non_exhaustive]` な `QuitGuardReason` と述語スライス**: 既存の `bool` フラグだけで分岐する方が rc2 単体のコード量は少ないが、rc3 でネットワーク音声送出ガードを追加する際に全終了入口とダイアログ構造を作り直す必要がある。最小限の `QuitGuardReason` + `QuitGuardPredicate` を先行して置くことで、rc3 の差分をバリアントと述語の追加だけに限定できる。

## 参考文献

- [ADR 0052: OS 標準のキーボードショートカットによる管理画面の開閉](0052-os-standard-settings-shortcut.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0164: クロスプラットフォームのメニューバーとシステムトレイによる状態表示とバイパス切替](0164-system-tray-menubar-status-and-bypass.md)
- [ADR 0169: ネットワーク音声受信サーバーとリモート入力ソース](0169-network-audio-server-and-remote-sources.md)
- [ADR 0172: ヘッドレスサーバー音声配信、ミックスマイナス送出、およびリモート制御プレーン](0172-headless-server-audio-distribution-and-mix-minus.md)
