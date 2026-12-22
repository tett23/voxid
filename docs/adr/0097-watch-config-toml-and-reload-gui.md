# ADR 0097: OS ネイティブ監視による `config.toml` の外部変更検知と GUI への非ブロッキング反映

Status: superseded [{"part":"実装すること / 5. の第 1 段落（保存待ちの取り消しと、書き戻しをしないこと）","by":["docs/adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md"],"kind":"replace"},{"part":"実装すること / 3.（last_written_toml に記録する文面）","by":["docs/adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md"],"kind":"supplement"}]

## 文脈

voxid の設定ファイルである `config.toml` は、GUI 操作によって更新されるだけでなく、利用者がテキストエディタで直接編集したり、`voxid` CLI や外部スクリプトが書き換えたりすることがある。
[ADR 0094](0094-persist-and-restore-ui-state.md) で手編集耐性のある UI 状態の復元が導入され、[ADR 0095](0095-migrate-legacy-adr0061-input-node-groups.md) で旧形式グラフの自動マイグレーションが整ったことで、外部から `config.toml` を編集する運用上の土台はすでに揃っている。

しかし、現在の `voxid-gui` には起動時以外に `config.toml` の変更を検知して画面へ反映する仕組みがない。
そのため、GUI を起動したまま `config.toml` を外部で書き換えても、入出力設定、オーディオグラフ、および UI レイアウトは一切更新されず、利用者は手動でアプリを再起動しなければならない。

一方で、自前のポーリングスレッドで `sleep` を繰り返して更新時刻を巡回する方式や、メインスレッドで毎ティックファイルを読み取る方式は、不要な定期 I/O や [ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) が禁止するメインスレッド上の停止を招く恐れがある。
さらに、[ADR 0072](0072-immediate-config-save-on-edit.md) により GUI 自身が 5 秒デバウンスで `config.toml` を書き出すため、自己書き出しを外部変更として再読み込みする無限ループや、編集中状態の巻き戻りを防ぐ仕組みも欠かせない。

そこで本 ADR では、各 OS ネイティブのファイルシステム監視機構（`notify::RecommendedWatcher`）を用いて `config.toml` の外部変更をイベント駆動で検知し、自己書き出しの抑止とパースエラー時の安全な継続を保ったまま、有効な差分だけをエンジンおよび GUI 状態へ反映する仕様を定める。

## 調査した事項

`main`（コミット `484e2cca`）の関連ファイルを確認し、以下の事実を確かめた。

### 1. ワークスペース依存と `wasm32` 分離構成

- [Cargo.toml](../../Cargo.toml) の `[workspace.dependencies]` には `voxid`、`serde`、`toml`、`clap`、および `ctrlc` のみが定義されており、`notify` クレートはまだ含まれていない。
- [crates/voxid-gui/Cargo.toml](../../crates/voxid-gui/Cargo.toml)（26〜31 行目）は `[target.'cfg(not(target_family = "wasm"))'.dependencies]` と `[target.'cfg(target_family = "wasm")'.dependencies]` でネイティブ向けと `wasm32` 向けの依存を明確に分離している。

### 2. 設定の読み込み、マイグレーション、および保存経路

- [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs)（104〜142 行目）の `load_config` は `fs::read_to_string` の後、`VoxidConfig::from_toml_str` と `config.validate()` を順に実行する。
- 同ファイルの `save_config` は `config.validate()` と `config.to_toml_string()` を実行し、`write_atomic` によって一時ファイルへの書き込み、`sync_all`、および `fs::rename` による原子的置換を行う。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)（2285〜2291 行目）の `VoxidConfig::from_toml_str` は、[ADR 0094](0094-persist-and-restore-ui-state.md) のフィールド単位の安全側デシリアライズと、[ADR 0095](0095-migrate-legacy-adr0061-input-node-groups.md) の `migrate_legacy_node_groups()` を含む読み込み経路である。

### 3. `GuiEngineBridge` の保存管理と構造変更

- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（163〜173 行目）の `GuiEngineBridge` は `config_path: PathBuf`、`config: VoxidConfig`、`pending_save: bool`、`last_dirty_at: Option<Instant>`、および `config_save_count: u64` を保持する。
- 同ファイルの `flush_debounced_save`（1112〜1127 行目）および `flush_pending_save`（1130〜1142 行目）は、`SAVE_DEBOUNCE`（5 秒、[ADR 0072](0072-immediate-config-save-on-edit.md)）の機構で `vfs::save_config` を呼び出す。
- 同ファイルの `apply_structural_config`（3569〜3622 行目）は `vfs::save_config` によるディスク保存に加え、`AudioIoDriver::stop`、`rt.reload_config`、`rt.load_file_sources`、および `driver.start_with_config`（または `AttachedClient` 時の `IpcRequest::ReloadConfig`）を実行する。
- [crates/voxid-gui/tests/adr0088_waveform_continuity.rs](../../crates/voxid-gui/tests/adr0088_waveform_continuity.rs)（38〜67 行目）は `bridge.rs` 内の `apply_structural_config(` 呼び出し元を `ALLOWED_STRUCTURAL_CALLERS` で静的検査しており、許可リスト外の呼び出しや非構造パスでの `AudioIoDriver::stop` を禁止している。

### 4. `VoxidApp` の描画ループと UI 状態復元

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（1552〜1605 行目）の `VoxidApp::tick_ui` は 33 ms 周期で `tick_waveform()` と `tick_loading()` を呼び出し、戻り値が `true` のときに `cx.notify()` で画面を再描画する。
- 同ファイルの `VoxidApp::new_with_config_and_runtime_dir`（1375〜1505 行目）は、`bridge.config().ui_layout.clamped()` から `state.center_pane_mode`、`state.right_pane_collapsed`、`state.waveform_scope`、`state.timebase`、`se_selected_queue_id`、`graph_pan`、`graph_zoom`、`sidebar_tab`、`show_eq_panel`、`se_panel_collapsed`、および各ペイン分割比率と高さを初期化している。
- 同ファイルの `sync_into_shell_state`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs) 1224 行目）は `VoxidConfig` から `VoxidShellState` のチャンネル、グループ、およびセンド一覧を再構築している。
- 同ファイルの `last_error: Option<String>`（[app.rs](../../crates/voxid-gui/src/app.rs) 1069 行目）は、画面上部に非致命エラーを表示するフィールドとして使われている。

## 実装すること

本 ADR では、各 OS ネイティブのファイル監視機構を用いて `config.toml` の外部更新を安全かつ非ブロッキングに GUI へ反映するため、以下の 5 点を実装する。

### 1. OS ネイティブウォッチャ（`notify::RecommendedWatcher`）の導入

[Cargo.toml](../../Cargo.toml) の `[workspace.dependencies]` に `notify` クレートを追加し、[crates/voxid-gui/Cargo.toml](../../crates/voxid-gui/Cargo.toml) の `[target.'cfg(not(target_family = "wasm"))'.dependencies]` へ `notify.workspace = true` を追加する。
`wasm32` ターゲットの依存には追加せず、`wasm32` 環境の監視処理は常に変更なし（`false`）を返す no-op とする。

ネイティブ環境（`#[cfg(not(target_family = "wasm"))]`）では、自前のポーリングループスレッド（`sleep` による `modified()` 巡回）を一切立てず、`notify::RecommendedWatcher`（macOS では FSEvents、Linux では inotify、Windows では ReadDirectoryChangesW を使用）を起動する。
エディタや `write_atomic` による原子的保存（一時ファイル作成とリネーム）でもイベントを取りこぼさないよう、監視対象は `config_path` 単体ではなく `config_path` の親ディレクトリとし、`RecursiveMode::NonRecursive` で監視する。

ウォッチャのコールバックでは、`event.kind` が作成、変更、またはリネーム（`Create`、`Modify`、または `Remove` 以外の名前変更を含む）に該当し、かつ `event.paths` のいずれかが `config_path` とファイル名一致する場合のみ、`std::sync::mpsc::Sender` で `ConfigWatchEvent::PathModified` を送出する。
また、`GuiEngineBridge` に `RecommendedWatcher` インスタンスを保持し、`shutdown` および `Drop` 時にドロップすることで監視を確実に停止する。

### 2. デバウンスと非ブロッキング受信（[ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) 準拠）

`VoxidApp::tick_loading()` から呼ばれる `poll_config_watch()` は、`mpsc::Receiver::try_recv()` で保留中の `ConfigWatchEvent` をすべて非ブロッキングで吸い上げる。
イベントを 1 件でも受信したときは、`pending_config_reload_at: Option<Instant>` を現在時刻（`Instant::now()`）で更新し、即座にファイルを読み取らずに復帰する。

前回のイベント受信から 150 ms（`CONFIG_WATCH_DEBOUNCE`）が経過したティックにおいてのみ、`pending_config_reload_at` を消費して `config_path` の読み取りを実行する。
これにより、通常の `tick_ui()` ループではファイルシステム I/O が一切発生せず、さらにテキストエディタの 2 段階保存や原子的リネーム中の不完全な状態を避けられる。
また、デバウンス満了時の読み取りは数 KB 程度の単一ファイル読み取りにとどめ、オーディオ処理スレッド（`AudioGraph::process_block`）および定期的な波形供給には一切干渉しない。

ファイルの読み取り時に `NotFound` が返った場合（エディタによる一時退避や削除の瞬間）は、パニックや既存状態の変更を行わず、次のイベントを待つ。

### 3. 自己書き出しループの防止

`GuiEngineBridge` は、自身が `vfs::save_config` を実行するすべての経路（`flush_debounced_save`、`flush_pending_save`、`apply_structural_config`、`persist_metadata_only`、`save_config_now`、および録音設定やプロファイル連携に伴う設定保存）において、書き出した正規化済み TOML 文字列を `last_written_toml` として記録する。

デバウンス満了後に `config_path` から `raw_text` を読み取った際、`raw_text` が `last_written_toml` とバイト一致する場合（またはデシリアライズして正規化した `next.to_toml_string()` が現在保持中の `self.config.to_toml_string()` と一致する場合）は、自己書き出しまたは意味のある差分がない変更とみなしてイベントを破棄する。
これにより、GUI 編集時の 5 秒デバウンス保存や構造保存の直後に再読み込みが走る無限ループと、操作中の状態巻き戻りを防ぐ。

### 4. パースエラーと検証エラーに対する耐性

読み取った `raw_text` に対して `VoxidConfig::from_toml_str(&raw_text)`（[ADR 0094](0094-persist-and-restore-ui-state.md) の安全側デシリアライズと [ADR 0095](0095-migrate-legacy-adr0061-input-node-groups.md) のマイグレーションを含む）と `next.validate()` を実行し、どちらかが失敗した場合は現在稼働中の `self.config`、オーディオエンジン、および `VoxidShellState` を一切変更しない。
代わりに、`VoxidApp::last_error` へ `config.toml` の再読み込み失敗メッセージを設定して画面に警告を表示し、`tick_ui()` から `true` を返してエラー表示を更新する。

その後、利用者がエディタで構文や値を修正して有効な `config.toml` を再保存すると、次の `RecommendedWatcher` 通知とデバウンス満了後の読み込み成功時に `self.last_error = None` へ戻し、自動的に通常状態へ復旧する。

### 5. 差分に応じたエンジンおよび GUI 状態への反映とテスト用注入

有効な `next: VoxidConfig` を得て `next.normalized() != self.config.normalized()` が成り立つ場合、外部変更を優先するため `self.pending_save = false` および `self.last_dirty_at = None` とし、ディスクへの書き戻し（`vfs::save_config`）は行わない。

反映処理は変更の範囲に応じて 2 段階に分ける。

1. **UI レイアウトおよびメタデータのみの変更**（`ui_layout`、`window_bounds`、`recording`、および `assets` 等のオーディオ処理に影響しないフィールドのみが異なる場合）: `AudioIoDriver` や `AudioEngineRuntime` には一切触れず、`self.config` を更新して波形更新の継続を保つ。
2. **オーディオ設定または構造の変更を含む場合**: 構造やパラメータの差分を反映するため、ディスク保存を伴わない外部設定再適用処理（`apply_external_config`）を実行する。`apply_external_config` が `AudioIoDriver::stop` および `start_with_config` による構造再構築を行う場合は、[ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) に準拠してメインスレッドで同期停止を行わず、既存の非同期再構成パターンまたは構造更新専用経路として許可リストと整合させる。

`GuiEngineBridge` の反映結果を受け取った `VoxidApp` は、`bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled)` を実行し、さらに `apply_ui_layout_config(&bridge.config().ui_layout.clamped(), &bridge.config().se_queues)` を呼んで `state.center_pane_mode`、`state.right_pane_collapsed`、`state.waveform_scope`、`state.timebase`、`sidebar_tab`、`show_eq_panel`、`se_panel_collapsed`、`se_selected_queue_id`、`split_ratio`、`eq_panel_height_px`、`deck_height_px`、`inspector_height_px`、`graph_zoom`、および `graph_pan` を更新する。

あわせて、結合テストから OS イベントの実待機なしに外部変更イベントまたは設定テキストを投入できるよう、`GuiEngineBridge::inject_config_watch_rx_for_test` と `apply_external_config_str` を提供する。

## 実装しないこと

- `std::thread::spawn` と `sleep` を用いた自前のファイル更新時刻ポーリングスレッド。
- `profiles/*.toml` や `snapshots/*.toml` など、`config.toml` 以外の補助ファイルの自動監視とホットリロード。
- 外部編集された `config.toml` を読み込み直した直後に `vfs::save_config` で自動的に上書き整形すること（利用者のコメントや書式を無断で消さないため）。
- `wasm32` ターゲットにおける擬似的な `config.toml` 監視や `notify` クレートの取り込み。

## 型とデータ構造

`crates/voxid-gui/src/bridge.rs` に監視イベント型、デバウンス定数、および反映結果型を追加する。

```rust
/// 外部ファイル変更検知後のデバウンス時間（エディタの原子的保存や連続書き込みの安定待ち）。
pub const CONFIG_WATCH_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(150);

/// OS ネイティブウォッチャ（notify::RecommendedWatcher）からメインスレッドへ送るイベント。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigWatchEvent {
    /// `config_path` に関わる作成、変更、またはリネームを検知した。
    PathModified,
}

/// 外部設定反映の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigReloadOutcome {
    /// 自己書き出しまたは論理差分なしのため無視した。
    Ignored,
    /// 有効な変更を反映した。
    Applied { ui_layout_changed: bool },
    /// パースまたは検証に失敗したため既存状態を維持した。
    Rejected(String),
}
```

`GuiEngineBridge` には、OS ウォッチャ本体 `config_watcher: Option<notify::RecommendedWatcher>`、受信チャネル `config_watch_rx: Option<std::sync::mpsc::Receiver<ConfigWatchEvent>>`、デバウンス時刻 `pending_config_reload_at: Option<std::time::Instant>`、および直近の自己書き出し内容 `last_written_toml: Option<String>` を追加する（`config_watcher` と `config_watch_rx` と `pending_config_reload_at` は `#[cfg(not(target_family = "wasm"))]` でガードする）。
また、`VoxidApp` には現在の `UiLayoutConfig` を反映するヘルパーメソッド `apply_ui_layout_config(&mut self, layout: &UiLayoutConfig, se_queues: &[voxid::config::SeQueueConfig])` を抽出し、起動時の初期化と外部リロード時の双方で同じ復元ロジックを共有する。

## 不変条件

- `I1`: `crates/voxid-gui/src/` の非テストコードは自前のポーリングスレッド（`sleep` によるファイル更新時刻の定期巡回）を持たず、`notify::RecommendedWatcher` で `config_path` の親ディレクトリを `RecursiveMode::NonRecursive` 監視し、`VoxidApp::tick_loading()` は `mpsc::Receiver::try_recv()` でイベントを回収して `CONFIG_WATCH_DEBOUNCE`（150 ms）満了時以外はファイル読み取りを行わない。
- `I2`: GUI 自身が `vfs::save_config` で書き出した内容と一致する内容を外部変更として読み込んだ場合、`apply_external_config_str` は `ConfigReloadOutcome::Ignored` を返し、`self.config` の巻き戻りおよび追加の `vfs::save_config` 呼び出し（`config_save_count` の増加）を起こさない。
- `I3`: 構文エラーまたは検証エラーを含む `raw_text` を読み込んだ場合、`apply_external_config_str` は `ConfigReloadOutcome::Rejected` を返し、既存の `self.config` と稼働中のオーディオ状態を維持したまま `last_error` を設定し、続く有効な `raw_text` 読み込み時に `ConfigReloadOutcome::Applied` へ移行して `last_error` を解除する。
- `I4`: `ui_layout` のみが変更された有効な外部 `config.toml` を読み込んだ場合、`AudioIoDriver::stop` および `AudioEngineRuntime::reload_config` を実行せずに `VoxidApp` の対応する UI 状態（`center_pane_mode`、`right_pane_collapsed`、`waveform_scope`、`timebase`、`graph_zoom`、`graph_pan` 等）を更新する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 外部イベント未着または 150 ms デバウンス未経過の状態で `tick_loading()` を実行 | `config_path` のファイル読み取りを行わず `false` を返す | I1 |
| 空文字または構文エラーの TOML 文字列 | `Rejected` を返し、既存の `config` とオーディオ状態を保持して `last_error` を設定する | I3 |
| GUI 自身が保存した直後と同一の TOML 文字列 | `Ignored` を返し、`config_save_count` と `self.config` を変えない | I2 |
| `ui_layout` の 1 項目（例: `graph_zoom = 1.5`）だけを変えた有効な TOML | エンジンを停止せず `Applied` となり、`VoxidApp::graph_zoom` が `1.5` に更新される | I1, I4 |
| 不正 TOML の直後に正しい TOML を連続で反映 | 1 回目で `Rejected`（`last_error` 設定）、2 回目で `Applied`（`last_error` 解除）となる | I3 |

## 受けいれ条件

- `A1`: `notify::RecommendedWatcher`（`RecursiveMode::NonRecursive` で親ディレクトリを監視）が通常の書き込みと原子的リネーム保存の双方を検知して `mpsc` 経由で通知し、メインスレッドの `tick_loading()` がデバウンス後に非ブロッキング回収できる。
- `A2`: GUI での編集保存（[ADR 0072](0072-immediate-config-save-on-edit.md)）の直後に自己書き出しによる再読み込みや状態巻き戻りが発生しない。
- `A3`: 外部エディタによる途中保存や不正な TOML の保存でクラッシュせず、`last_error` 表示を経て次回の有効な保存で自動復旧する。
- `A4`: 外部で `config.toml` の `ui_layout` や入出力設定を書き換えると、[ADR 0094](0094-persist-and-restore-ui-state.md) と [ADR 0095](0095-migrate-legacy-adr0061-input-node-groups.md) に従って読み込まれ、`VoxidShellState` と `VoxidApp` の表示に反映される。
- `A5`: `notify` クレートは `[target.'cfg(not(target_family = "wasm"))'.dependencies]` のみに配置され、`wasm32` ターゲットのビルドを妨げない。

## テスト設計

新規の統合テストファイル `crates/voxid-gui/tests/adr0097_config_watch.rs` を作成し、以下のテストを実装する（[ADR 0079](0079-zero-skipped-tests-budget.md) に従いスキップを作らない）。

- `adr0097_i1_a1_a5_os_watcher_handles_atomic_rename_without_polling_thread`: 一時ディレクトリ上の `config.toml` に対して `RecommendedWatcher` による監視を開始し、通常書き込みおよび一時ファイルからの原子的リネーム保存の双方で `ConfigWatchEvent::PathModified` が届き、150 ms デバウンス後に `VoxidApp` の状態が更新されること、ならびに `crates/voxid-gui/src/` に自前ポーリングループがないことを検証する（`I1, A1, A5`）。
- `adr0097_i2_a2_self_write_is_ignored_without_reload_loop`: `GuiEngineBridge` が `flush_pending_save` または `save_config_now` で `config.toml` を保存した直後に同一内容を読み込んでも `ConfigReloadOutcome::Ignored` となり、`config_save_count` が増えず編集値が巻き戻らないことを検証する（`I2, A2`）。
- `adr0097_i3_a3_invalid_toml_preserves_state_and_recovers`: 壊れた TOML 文字列を受信した際に `last_error` が `Some(...)` になり既存の `config` が維持されること、続いて有効な TOML 文字列を受信すると `last_error` が `None` に戻って設定が反映されることを検証する（`I3, A3`）。
- `adr0097_i4_a4_ui_layout_and_legacy_migration_reload`: `ui_layout`（`graph_zoom`、`graph_pan`、`center_pane_mode` 等）および旧 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) 形式グループを含む外部 TOML を注入したとき、波形供給が止まらずに `VoxidApp` と `VoxidShellState` へ反映されることを検証する（`I4, A4`）。

## トレードオフ

- **OS ネイティブ監視（`notify::RecommendedWatcher`）と自前ポーリングスレッドの比較**: `notify` クレートはワークスペースへの新規依存追加とプラットフォームごとのイベント形式の違い（親ディレクトリ監視とファイル名フィルタ）の吸収を必要とする。しかし、自前のポーリングスレッドで `sleep` を回す方式に比べて無編集時の定常的なファイルシステム stat と CPU 起床をなくし、変更を即時かつ OS 標準の仕組みで受け取れる利点が上回る。
- **デバウンス位置（`tick_loading()` 側での 150 ms 待機）**: 別スレッドで `notify-debouncer-mini` 等を動かす案に比べ、既存の 33 ms 周期 `tick_loading()` で `pending_config_reload_at: Option<Instant>` を管理する方式は、追加のスレッドや依存を増やさずテストからの時刻制御も容易である。
- **自己書き出し判定の方式**: 更新時刻だけで自己書き出しを除外する方式は、ファイルシステムの時刻分解能が粗い環境で直後の外部編集を見落とす恐れがある。書き出した正規化済み TOML 内容との一致比較を併用することで、時刻分解能に依存せず確実に自己書き出しだけを除外できる。

## 参考文献

- [ADR 0061: ノードエディタにおけるノードグループ化とポートアリティ](0061-node-editor-node-grouping-and-arity.md)
- [ADR 0072: 全編集操作の 5 秒デバウンス保存統合と終了時確実フラッシュ](0072-immediate-config-save-on-edit.md)
- [ADR 0079: スキップされたテスト 0 件の予算](0079-zero-skipped-tests-budget.md)
- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0094: UI レイアウトと表示状態の永続化および復元](0094-persist-and-restore-ui-state.md)
- [ADR 0095: 旧 ADR 0061 形式の Input 所属グループと直接エッジの読み込み時マイグレーション](0095-migrate-legacy-adr0061-input-node-groups.md)
