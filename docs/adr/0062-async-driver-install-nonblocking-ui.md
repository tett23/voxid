# ADR 0062: ドライバ導入処理のバックグラウンドスレッド化による非ブロッキング UI 維持

Status: accepted

## 文脈

[ADR 0014](0014-gui-driver-install-and-permission-actions.md) で導入した `Install Driver` と `Update Driver` 操作は、現在の `voxid-gui` においてメインスレッドを停止させる問題を抱えている。
`VoxidApp::handle_install_or_update_driver` が `GuiEngineBridge::install_or_update_driver` を同期呼び出ししており、内部の `OsascriptDriverInstaller::install_driver` がバンドル生成スクリプトの実行や macOS の管理者権限ダイアログを `Command::output` で待機するためである。

しかし、この同期待機は GPUI のイベントループ全体を停止させる。
その結果、利用者が認証ダイアログを操作しているあいだやビルド中にウィンドウの描画と入力応答が完全に止まり、[ADR 0018](0018-non-blocking-ui-and-loading-threshold.md) で定めた 500 ms しきい値付きの `LoadingTracker` スピナーも描画されない。

したがって本 ADR では、ドライバ導入処理の実行をバックグラウンドスレッドへ移し、非同期チャネル受信と `tick_loading` ポーリングによって非ブロッキング UI と多重起動防止を実現する設計を定める。

## 調査した事項

`main` ブランチ（コミット `aa942d0`）の実装を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（962〜995 行目）の `VoxidApp::handle_install_or_update_driver` は、`self.state.loading_tracker.start("Installing driver", now_ms, false)` を呼んだ直後に `bridge.install_or_update_driver()` を同期呼び出ししている。結果の `GuiDriverInstallOutcome` に応じて `self.preflight_status_message` と `self.last_error` を更新し、最後に `loading_tracker.finish(op_id)` と `self.refresh_preflight()` を実行する構造である。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（1078〜1092 行目）の `render_preflight_banner` は、`PreflightWarning::DriverNotInstalled` に `Install Driver` ボタンを、`PreflightWarning::DriverProtocolMismatch` に `Update Driver` ボタンを `pill_button` で描画し、どちらも `.on_click` から `this.handle_install_or_update_driver()` と `cx.notify()` を呼んでいる。実行中のボタン無効化や二重クリック防止ガードは存在しない。
- [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs)（464〜536 行目）の `OsascriptDriverInstaller::install_driver` は、未ビルドの開発環境で `Command::new("sh").arg(&script).output()`（475 行目）を同期実行し、続いて `Command::new("osascript").args(["-e", &script]).output()`（509 行目）で認証ダイアログの終了を同期待機する。また `OsascriptDriverInstaller` はフィールドを持たないユニット構造体である。
- [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs)（345〜356 行目）の `GuiDriverInstallOutcome` は `PathBuf` と `String` のみを保持し `Send` を満たす一方、`GuiDriverInstaller` トレイトには `Send` 境界がない。実際、[crates/voxid-gui/tests/adr0014_gui_driver_actions.rs](../../crates/voxid-gui/tests/adr0014_gui_driver_actions.rs)（75〜91 行目）の `MockDriverInstaller` は `!Send` である `Rc<RefCell<usize>>` を保持し、`GuiEngineBridge::set_preflight_environment`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) 311〜326 行目）と `bridge.install_or_update_driver()`（356〜358 行目）を用いた単体テストで使われている。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（682〜697 行目、924〜954 行目）は、`UI_TICK_INTERVAL_MS`（33 ms、521 行目）の定期タイマで `app.tick_ui()` を呼び、戻り値が `true` のときに `cx.notify()` を発行している。同ファイルの `start_asset_scan` と `poll_asset_scan`（1544〜1591 行目）および `start_external_asset_import` と `poll_external_asset_import`（1593〜1671 行目）は、`OperationId`、`std::sync::mpsc::Receiver`、`std::thread::spawn` を組み合わせ、`tick_loading`（924〜937 行目）内で `try_recv()` による結果回収を行っている。

## 実装すること

本 ADR では、既存テストとの互換性を保ちつつドライバ導入時の UI 停止と多重起動を防ぐため、以下の 4 点を実装する。

### 1. バックグラウンドスレッドによる非同期ドライバ導入

`GuiDriverInstaller` トレイト（[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs)）に、非 `wasm` 環境向けの既定メソッド `spawn_install` を追加する。
既定実装は `None` を返し、同期呼び出しへフォールバックする設計とする。

`OsascriptDriverInstaller`（[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs)）はこの `spawn_install` を上書き実装する。
呼び出されると `std::sync::mpsc::channel()` を生成し、`std::thread::spawn` 内の新しいスレッドで `OsascriptDriverInstaller.install_driver()` を実行して結果を `tx.send(outcome)` で送り、受信端を `Some(rx)` として返す。

`GuiEngineBridge`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)）は既存の同期メソッド `install_or_update_driver` を残したまま、非 `wasm` 環境向けに `spawn_install_or_update_driver` を追加し、`self.driver_installer.spawn_install()` へ委譲する。

一方、`VoxidApp::handle_install_or_update_driver`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)）は `spawn_install_or_update_driver()` から `Some(rx)` を受け取った場合に `self.driver_install_rx` へ受信端を保存して即座に復帰し、GPUI のメインスレッドを解放する。

### 2. `loading_tracker` による進行中状態の保持と `tick_loading` ポーリング

`VoxidApp` に実行中操作 ID `driver_install_op_id: Option<OperationId>` と、非 `wasm` 環境向けの結果受信チャネル `driver_install_rx: Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>>` を追加する。
`handle_install_or_update_driver` は開始時に `self.state.loading_tracker.start("Installing driver", now_ms, false)` を呼び、返された `OperationId` を `driver_install_op_id` に保存することで、500 ms 経過後に `render_loading_indicator`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) 8929 行目）が上部バーへスピナーを描画できるようにする。

`tick_loading()` の先頭では既存の `poll_asset_scan()` と `poll_external_asset_import()` に加えて `poll_driver_install(&mut self) -> bool` を呼び出す。
`poll_driver_install` は `driver_install_rx` に `try_recv()` を実行し、受信待ち（`TryRecvError::Empty`）の間は何も変更せず `false` を返し、完了結果を受信したときに `driver_install_op_id` を取り出して `loading_tracker.finish(op_id)` を呼び出し、`driver_install_rx` を `None` に戻す。

結果適用時は共通ヘルパ `apply_driver_install_outcome(&mut self, outcome: GuiDriverInstallOutcome)` を実行し、既存の分岐と同じ規則で `preflight_status_message` と `last_error` を更新した上で `self.refresh_preflight()` を呼ぶ。
また、背景スレッドがパニック等により結果を送信せず終了したとき（`TryRecvError::Disconnected`）も、`loading_tracker.finish(op_id)` と `driver_install_rx = None` を実行し、失敗メッセージを `preflight_status_message` に設定して `self.refresh_preflight()` を呼ぶ。
完了または切断を検知したとき `poll_driver_install` は `true` を返すため、`tick_loading()` と `tick_ui()` も `true` となり、定期 tick ループが `cx.notify()` を呼んで警告バナーとスピナー表示を更新する。

### 3. 多重起動防止ガードと導入ボタンの無効化

`VoxidApp` に状態判定メソッド `is_driver_install_in_progress(&self) -> bool` を追加し、`driver_install_op_id.is_some()`（非 `wasm` 環境では `|| driver_install_rx.is_some()`）のあいだ `true` を返すようにする。
`handle_install_or_update_driver` は先頭で `self.is_driver_install_in_progress()` を検査し、`true` の場合は何もせず早期リターンすることで、二重クリックやプログラムからの再呼び出しによる多重起動を防ぐ。
あわせて、`self.bridge.is_none()` の場合も `loading_tracker` を開始せずに早期リターンする。

`render_preflight_banner` は、`self.is_driver_install_in_progress()` が `true` のあいだ `Install Driver` ボタンと `Update Driver` ボタンを無効ヘルパ `pill_button_disabled` で描画し、`.on_click` ハンドラを付与しない。
`pill_button_disabled` は [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) が定めた `InteractiveButtonKind::PillButton` の最小ターゲット寸法を維持したまま、ミュート色と `opacity(0.5)` を適用して無効状態を示す。

### 4. 同期 `GuiDriverInstaller` モックとの互換性維持

`GuiDriverInstaller` には `Send` 境界を課さず、`spawn_install` の既定実装が `None` を返す形とする。
この構成により、`Rc<RefCell<usize>>` などの `!Send` フィールドを持つ既存の同期モック（`MockDriverInstaller`）および `WasmNoopDriverInstaller` はコードを変更せずコンパイルできる。

`handle_install_or_update_driver` は `spawn_install_or_update_driver()` が `None` を返したとき、および `wasm` ターゲットのときは、同期的に `bridge.install_or_update_driver()` を実行し、同じ呼び出しの中で `loading_tracker.finish(op_id)` と `apply_driver_install_outcome(outcome)` を完了させる。
そのため、`bridge.install_or_update_driver()` を直接呼ぶ既存テストに加え、`VoxidApp` 経由で同期モックを使うテストも `tick_loading()` のポーリングなしで即時に結果を検証できる。

## 実装しないこと

本 ADR では `handle_install_or_update_driver` の非同期化に範囲を限定し、以下は対象外とする。

- `handle_request_microphone_access`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) 997〜1011 行目）および `handle_request_system_audio_access`（1013〜1027 行目）のバックグラウンドスレッド化は実装しない。
- 実行中の `sh` ビルドプロセスや `osascript` ダイアログを GUI 側から強制終了するキャンセル機能（`loading_tracker.start` の `cancellable = true` 化）は実装しない。
- `OsascriptDriverInstaller` のバンドル解決順序や AppleScript の組み立て仕様の変更は行わない。

## 型とデータ構造

### `crates/voxid/src/driver/mod.rs`

`GuiDriverInstaller` トレイトに非 `wasm` 環境向けの既定メソッドを追加する。

```rust
pub trait GuiDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome;

    /// バックグラウンドスレッドで導入処理を起動できる場合は結果受信チャネルを返す。
    /// `None` を返す場合は呼び出し元が同期の `install_driver` にフォールバックする。
    #[cfg(not(target_family = "wasm"))]
    fn spawn_install(&mut self) -> Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>> {
        None
    }
}
```

### `crates/voxid-gui/src/bridge.rs`

`GuiEngineBridge` に非 `wasm` 環境向けの非同期起動メソッドを追加する。

```rust
#[cfg(not(target_family = "wasm"))]
pub fn spawn_install_or_update_driver(
    &mut self,
) -> Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>> {
    self.driver_installer.spawn_install()
}
```

### `crates/voxid-gui/src/app.rs`

`VoxidApp` に以下のフィールドおよびメソッドを追加する。

```rust
pub struct VoxidApp {
    // 既存フィールドは省略
    pub driver_install_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    pub driver_install_rx: Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>>,
}
```

```rust
impl VoxidApp {
    /// ドライバ導入または更新の非同期処理が進行中であるとき `true` を返す。
    #[must_use]
    pub fn is_driver_install_in_progress(&self) -> bool;

    /// 完了した非同期ドライバ導入の結果を回収し、UI 更新が必要なら `true` を返す。
    pub(crate) fn poll_driver_install(&mut self) -> bool;

    /// `GuiDriverInstallOutcome` に応じて `preflight_status_message`、`last_error`、
    /// および `preflight_report` を更新する。
    fn apply_driver_install_outcome(&mut self, outcome: GuiDriverInstallOutcome);
}

pub(crate) fn pill_button_disabled(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div>;
```

## 不変条件

- `I1`: `spawn_install_or_update_driver()` が `Some(rx)` を返すとき、`handle_install_or_update_driver()` はバックグラウンドスレッドの完了を待たずに呼び出し元スレッドへ即座に復帰し、`is_driver_install_in_progress() == true` かつ `loading_tracker.active_count() >= 1` となる。
- `I2`: `is_driver_install_in_progress() == true` の状態で `handle_install_or_update_driver()` を再度呼び出しても、`spawn_install` と `install_driver` は再実行されず、`loading_tracker.active_count()` も増加せず、`render_preflight_banner` は導入ボタンを無効状態（`.on_click` なし）として描画する。
- `I3`: `poll_driver_install()` は未完了（`TryRecvError::Empty`）の間は `false` を返して進行中状態を維持し、バックグラウンドスレッドが `GuiDriverInstallOutcome` を送信した（または送信チャネルが切断された）後に `tick_loading()` を呼ぶと、`loading_tracker` から該当 `OperationId` が除去されて `is_driver_install_in_progress() == false` となり、`preflight_status_message` と `preflight_report` を更新して `tick_loading()` が `true` を返す。
- `I4`: `spawn_install()` が `None` を返す同期 `GuiDriverInstaller`（`!Send` モックを含む）が設定されている場合、`handle_install_or_update_driver()` は同一呼び出し内で `install_driver()`、`apply_driver_install_outcome`、および `loading_tracker.finish` を完了し、`is_driver_install_in_progress() == false` となる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 非同期インストーラが待機中の状態で `handle_install_or_update_driver()` を 1 回実行 | 呼び出しは即座に復帰し、`is_driver_install_in_progress() == true` となる。経過時間が 500 ms 未満では `is_spinner_visible` が `false` であり、500 ms 以上経過した後の `tick_loading()` は `true` を返しスピナーが表示される | I1, I3 |
| 進行中（`is_driver_install_in_progress() == true`）の状態で `handle_install_or_update_driver()` を 2 回目実行 | 2 回目は無視され、インストーラ起動回数は 1 回のまま保たれ、操作 ID も増えない | I2 |
| 非同期結果 `Installed(_)` を受信した直後に `tick_loading()` を実行 | `tick_loading()` が `true` を返し、`is_driver_install_in_progress() == false`、`preflight_status_message == None`、`last_error == None` となり `preflight_report` が再評価される | I3 |
| 非同期結果 `Cancelled`、`BundleMissing`、`Failed(_)` を受信した直後に `tick_loading()` を実行、またはチャネル切断時に実行 | `tick_loading()` が `true` を返し、`is_driver_install_in_progress() == false` となり、対応するエラーまたはキャンセル文言が `preflight_status_message` に設定される | I3 |
| `spawn_install()` が `None` を返す同期モック（`!Send`）で `handle_install_or_update_driver()` を実行 | 呼び出し完了時点で即座に結果適用と `loading_tracker.finish` が終わり、`is_driver_install_in_progress() == false` となる | I4 |
| `bridge == None` の状態で `handle_install_or_update_driver()` を実行 | `loading_tracker` に操作を追加せず、`is_driver_install_in_progress() == false` のまま早期リターンする | I1, I4 |

## 受けいれ条件

- `A1` (`adr0062_a1_async_driver_install_does_not_block_and_updates_on_tick`): 遅延を伴う非同期 `GuiDriverInstaller` モックを用いて、`handle_install_or_update_driver()` が完了を待たずに復帰し、500 ms 経過後に `tick_loading()` が `true` を返してスピナー表示を進め、結果送信後の `tick_loading()` で `preflight_status_message` の更新、`preflight_report` の警告消去、および `cx.notify()` 用の `true` 返却が行われることを検証する。
- `A2` (`adr0062_a2_driver_install_guards_reentry_while_in_progress`): 非同期導入の進行中に `handle_install_or_update_driver()` を複数回呼び出してもインストーラの起動が 1 回にとどまり、完了後に再び起動可能になることを検証する。
- `A3` (`adr0062_a3_sync_mock_installer_remains_compatible`): `Rc<RefCell<_>>` を保持する同期 `GuiDriverInstaller` モックで `VoxidApp::handle_install_or_update_driver()` を呼び出した場合に即座に状態が更新されること、および既存の `adr0014_gui_driver_actions` テストがそのまま通過することを検証する。

## テスト設計

自動テストは `crates/voxid-gui/tests/adr0062_async_driver_install.rs`（GPUI テストコンテキスト `#[gpui::test]`）および既存の `crates/voxid-gui/tests/adr0014_gui_driver_actions.rs` で構成し、以下の項目を検証する。

- `adr0062_i1_i3_a1_async_driver_install_nonblocking_and_poll`: テスト側チャネルの送信を保留する非同期モックを `set_preflight_environment` で注入し、`handle_install_or_update_driver()` が即座に復帰すること、未完了の `tick_loading()` が 500 ms 未満では `false`（500 ms 以上経過後はスピナー進行のため `true`）を返すこと、結果送信後の `tick_loading()` と `tick_ui()` が `true` を返して `loading_tracker` の解除、`preflight_status_message` の設定、および `preflight_report` の更新を完了することを検証する（`I1`, `I3`, `A1`）。なお `Cancelled`、`BundleMissing`、`Failed`、およびチャネル切断ケースも同ファイル内で検証する。
- `adr0062_i2_a2_double_click_guard_ignores_reentry_until_finished`: 進行中に `handle_install_or_update_driver()` を連続呼び出ししても起動カウンタが 1 のままで `loading_tracker.active_count()` が増えないこと、および完了後は 2 回目の起動が受け付けられることを検証する（`I2`, `A2`）。
- `adr0062_i4_a3_sync_mock_installer_completes_synchronously`: `!Send` の `Rc<RefCell<usize>>` を持つ同期 `MockDriverInstaller` を用いて `VoxidApp::handle_install_or_update_driver()` を呼び出し、同一呼び出し内で `is_driver_install_in_progress() == false` となり警告とメッセージが更新されることを検証する（`I4`, `A3`）。

加えて macOS 実機での手動確認として、`Voxid.driver` 未導入状態で `voxid-gui` を起動して `Install Driver` を押下し、Touch ID / パスワード認証ダイアログ待機中もウィンドウのスクロールや他タブ切替がフリーズしないこと、500 ms 以上経過すると上部バーにスピナーが表示されること、およびボタンが連続クリックできないことを確かめる（[ADR 0014](0014-gui-driver-install-and-permission-actions.md) A4 の運用確認を補完する）。

## トレードオフ

`GuiDriverInstaller` にオプトイン型の `spawn_install` メソッドを追加する設計にしたため、既存の `!Send` 同期モックや `GuiEngineBridge::install_or_update_driver` への破壊的変更を避けられる。
一方で、非同期動作そのものをテストする場合は `spawn_install` を実装した非同期モックを別途用意する必要がある。

また、結果の回収に既存の定期 tick（`UI_TICK_INTERVAL_MS` = 33 ms）による `try_recv()` ポーリングを用いるため、バックグラウンドスレッド終了から画面再描画まで最大約 33 ms の遅延が発生する。
ただし、すでに `poll_asset_scan` と `poll_external_asset_import` で実証済みの仕組みと統一でき、スレッドから GPUI の `AsyncApp` へ直接通知を送る追加のライフタイム管理やコールバック構造を持ち込まずに済む。

## 参考文献

なし
