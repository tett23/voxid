# ADR 0072: 全編集操作の 5 秒デバウンス保存統合と終了時確実フラッシュ

Status: superseded [{"part":"グループ名確定・グループ枠ドラッグ確定時の即時保存 (save_config_now)","by":["docs/adr/0158-declarative-state-reconciler-architecture.md"],"kind":"supplement"},{"part":"実装すること / 1. と 4.（書く前にファイルを確かめること）","by":["docs/adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md"],"kind":"supplement"}]

## 文脈

現状の `voxid-gui` は、[ADR 0009](0009-gui-engine-and-metering-integration.md) で導入された `SAVE_DEBOUNCE`（50 ms）、`pending_save`、および `last_dirty_at` を用いて、単一パラメータやレイアウト等の編集内容を遅延保存している。
具体的には、編集メソッドが `mark_dirty()` でフラグを立て、[ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md) の 33 ms 周期タイマー内の `tick_waveform()` が `flush_debounced_save()` を呼ぶことで `config.toml` へ書き出している。

しかし、この 50 ms デバウンスには二つの課題がある。
第一に、50 ms は連続的なスライダー操作やノブドラッグの合間よりも短すぎるため、`write_atomic` が内部で実行する同期 `File::sync_all` が編集のたびに高頻度で発生し、UI スレッドの描画負荷やディスク I/O 負荷を増やしている。
第二に、変更後の保存漏れを防ぐ仕組みが不完全である。
実際、`set_group_enabled` と `set_group_solo` は `self.config.groups` を更新しないまま `mark_dirty()` を呼んでおり、`GuiEngineBridge::shutdown()` の `RuntimeMode::AttachedClient` 経路は `pending_save` を保存せず破棄しているうえ、ウィンドウクローズ時とアプリ終了時に `flush_pending_save()` を確実に呼ぶフックも存在しない。

一方で、編集のたびに 50 ms 待機をさらに短縮または廃止して即時 `write_atomic` へ切り替えると、連続ドラッグ中の過剰な `sync_all()` を避けられない。
逆にデバウンス時間を 5 秒へ延ばすだけでは、利用者が編集直後にアプリを閉じた場合に変更が失われる危険が高まる。

そこで本 ADR では、`SAVE_DEBOUNCE` を 5 秒（`Duration::from_secs(5)`）へ延長して連続編集やドラッグ中の過剰な `sync_all()` を抑えつつ、すべての編集操作での `mark_dirty()` 網羅、終了時とウィンドウクローズ時の確実な `flush_pending_save()`、および明示的保存操作の即時永続化を定める。
これにより、[ADR 0009](0009-gui-engine-and-metering-integration.md) と [ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md) の 50 ms 保存デバウンスを 5 秒末尾デバウンスへ改め、[ADR 0059](0059-glitch-free-voice-profile-switching.md) と [ADR 0060](0060-draggable-main-pane-height-splitters.md) が前提とする `pending_save` 基盤の保存確実性を補完する。

## 調査した事項

`main` ブランチ（`77633c0`）および `.worktrees/adr-proposals`（`2e37d03`）の関連実装を調査し、以下の事実を確かめた。

- [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs) の `save_config` は、`config.validate()` と TOML 直列化の後、同ファイル内の `write_atomic` を呼び出す。`write_atomic` は同一ディレクトリに `.config.toml.tmp-<pid>` を作成して `write_all` と `sync_all` を実行し、`fs::rename` で原子的に置き換える。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（`main` の `77633c0` 基準）の `GuiEngineBridge` は、`SAVE_DEBOUNCE = Duration::from_millis(50)`、`pending_save: bool`、`last_dirty_at: Option<Instant>`、`mark_dirty()`、`flush_debounced_save()`、および `flush_pending_save()` を保持している。`mark_dirty()` は `pending_save = true` に加えて `last_dirty_at = Some(Instant::now())` を毎回上書きするため、末尾デバウンスとして動作する。
- 同ファイルでは、`apply_structural_config`、`persist_metadata_only`、`save_config_now`、`set_window_bounds`、`set_buffer_frames`、`save_recording_settings`、およびプロファイルファイル CRUD（`create_profile`、`ensure_preset_profile`、`duplicate_profile`、`rename_profile`、`delete_profile`）が即時保存を行う。これに対し、`save_recording_settings` は `self.config = next` の更新後に `self.pending_save = false` と `self.last_dirty_at = None` を解除していない。また、`set_window_bounds` は `cx.observe_window_bounds` からウィンドウリサイズ中に毎フレーム呼ばれているが `persist_metadata_only` で毎回同期書き込みを行っている。
- 同ファイルの `set_group_enabled` と `set_group_solo` は、`ChannelGroup` に `enabled` と `solo` フィールドが存在するにもかかわらず `self.config.groups` を更新せずに `mark_dirty()` のみを呼んでおり、`sync_into_shell_state` も `enabled: true` と `solo: false` を固定値で設定している。
- 同ファイルの `shutdown()` は、`RuntimeMode::EmbeddedInGui` でのみ `pending_save` をフラッシュし、`RuntimeMode::AttachedClient` では `pending_save = false` に戻すだけで `config.toml` へ書き出さない。また、`GuiEngineBridge` と `VoxidApp` のいずれにも `Drop` 実装はなく、[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs) や [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) にも `window.on_window_should_close` や `cx.on_app_quit` による終了時フラッシュは登録されていない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（`main` の `77633c0` 基準）は、`tick_waveform()` で毎ティック `bridge.poll_ipc()` と `bridge.flush_debounced_save()` を呼び、`VoxidApp::set_graph_node_param_live`（`dragging_dsp_param` 用）と `apply_channel_gain_db` と `update_active_eq_band`、および [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `dragging_node` ドラッグハンドラから `GuiEngineBridge` のライブ更新メソッド（いずれも `mark_dirty()` と `EngineCommand` 送出のみを行いディスク書き込みを行わない）を呼んでいる。
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)、および [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs) のリアルタイム音声処理（`AudioGraph::process_block`）は、SPSC キュー `EngineCommandQueue` から非ブロッキングでコマンドを受信して処理しており、オーディオスレッド上でファイル I/O やロックを行わない。

## 実装すること

本 ADR では、ディスク I/O 頻度を抑えつつすべての編集内容を確実に永続化するため、以下の 5 点を実装する。

### 1. 保存デバウンス間隔の 5 秒への延長とテスト用ヘルパ

`crates/voxid-gui/src/bridge.rs` の `SAVE_DEBOUNCE` を `Duration::from_millis(50)` から `Duration::from_secs(5)`（`pub const SAVE_DEBOUNCE: Duration = Duration::from_secs(5)`）へ変更する。
`mark_dirty()` は引き続き `self.pending_save = true` と `self.last_dirty_at = Some(Instant::now())` を設定し、連続編集やドラッグ中はタイマーを延長し続けて `flush_debounced_save()` による `write_atomic` 呼び出しを最後の変更から 5 秒経過後まで抑制する。

あわせて、自動保存や明示保存の実行回数を観測できるカウンタ `config_save_count: u64`（`pub const fn config_save_count(&self) -> u64`）およびテスト時に 5 秒実待機なしでデバウンス期限到達を再現できる `backdate_dirty_for_test(&mut self, elapsed: Duration)` を `GuiEngineBridge` に追加する。

### 2. 全編集操作の `mark_dirty()` 網羅とグループ状態永続化の修正

`GuiEngineBridge` 上のすべての非構造設定編集パスが、メモリ上の `self.config` を更新したうえで漏れなく `mark_dirty()` を呼び出す状態を保証する。

- グループ制御の修正: `set_group_enabled` と `set_group_solo` で `self.config.groups.get_mut(id.0 as usize)` の存在を検証し（存在しない ID は `Err(EngineError::InvalidConfig(...))` を返して `mark_dirty()` を行わない）、`grp.enabled` と `grp.solo` を更新して `mark_dirty()` と `EngineCommand` 送出を実行する。あわせて `sync_into_shell_state` でも `enabled: g.enabled` と `solo: g.solo` を復元するよう改める。
- ウィンドウ位置のデバウンス統合: `set_window_bounds` もウィンドウリサイズドラッグ中の過剰な `sync_all()` を避けるため、`self.config.window_bounds` を更新して `mark_dirty()` を呼ぶ方式へ統一する（5 秒後またはウィンドウクローズ時に保存される）。
- 既存 `mark_dirty()` 経路の維持と確認: `handle_embedded_ipc` 内の BGM デッキ更新、`set_howling_protection_mode`、`set_input_enabled`、`set_input_gain_db`、`set_input_pan`、`set_input_delay_ms`、`set_input_phase_invert`、`set_input_solo`、`set_input_bypass`、`set_input_eq`、`set_bus_eq`、`set_master_eq`、`set_bus_enabled`、`set_bus_gain_db`、`set_bus_monitor`、`set_send`、`set_group_gain_db`、`set_monitor_device`、`bgm_play`、`bgm_switch`、`bgm_set_fade`、`bgm_set_transition_mode`、`switch_profile`、`activate_preset_profile`（内部で `switch_profile` を呼ぶ）、`move_graph_node`、`set_ui_layout`、`set_graph_node_enabled`、`set_graph_node_bypass`、`set_graph_node_param`、および `apply_voice_conversion_calibration`（内部で `set_graph_node_param` を呼ぶ）のすべてで、無変更（no-op）または検証失敗時を除き `self.config` 更新と `mark_dirty()` を実行する。

### 3. 連続ドラッグ中の `*_live` 追従と RT オーディオスレッドの I/O 非干渉

連続ドラッグ（チャンネルフェーダードラッグ `dragging_fader`、2D EQ カーブドラッグ `eq_dragging_band`、ノード座標ドラッグ `dragging_node`、ペイン高さスプリッタドラッグ `pane_height_drag`、および DSP パラメータスライダードラッグ `dragging_dsp_param`）では、`on_mouse_move` 中の各フレームで `*_live` 経路（`VoxidApp::set_graph_node_param_live` や、`apply_channel_gain_db`、`update_active_eq_band`、`bridge.move_graph_node` 等の `EngineCommand` 送出と `mark_dirty()` のみを行う非ディスク I/O メソッド）を使用する。
これにより、ドラッグ中は UI と音声がリアルタイムに追従しつつ `last_dirty_at` が更新され続け、最後の変更から 5 秒経過後の `tick_waveform()` により 1 回の `write_atomic` で自動保存される。

また、`node_editor.rs` のノード座標ドラッグ要素に `on_mouse_up_out(MouseButton::Left, ...)` を補い（さらにスプリッタ完了時の `bridge.set_ui_layout(...)` が `mark_dirty()` を行うため）、ドラッグ中の `vfs::save_config` 実行ゼロと RT オーディオスレッド（`AudioGraph::process_block` と `AudioIoDriver`）への I/O 非持ち込みを維持する。

### 4. アプリ終了時およびウィンドウクローズ時の確実な `flush_pending_save()`

5 秒のデバウンス待機中にアプリを終了またはウィンドウを閉じた場合でも未保存変更を失わないよう、以下の 4 経路すべてで `flush_pending_save()` を実行する。

1. **`GuiEngineBridge::shutdown` の `AttachedClient` 対応**: `RuntimeMode::EmbeddedInGui` に加え、`RuntimeMode::AttachedClient` 分岐でも `self.flush_pending_save()?` を実行してから終了する（単なるフラグ破棄を削除する）。また、二重停止を防ぐため `shut_down: bool` を保持する。
2. **`Drop for GuiEngineBridge`**: `GuiEngineBridge` のドロップ時に未終了かつ `self.pending_save` が残っている場合は `let _ = self.flush_pending_save();`（または未 `shutdown()` なら `let _ = self.shutdown();`）を必ず実行する。
3. **ウィンドウクローズフック（`window.on_window_should_close`）**: `VoxidApp::render` 初期化時に `window.on_window_should_close` を登録し、ウィンドウを閉じる直前に `this.flush_pending_save()` を実行してから `true` を返す。
4. **アプリケーション終了フック（`cx.on_app_quit`）と `Drop for VoxidApp`**: `crates/voxid-gui/src/main.rs`（または `VoxidApp` 初期化部）で `cx.on_app_quit` を登録して `bridge.shutdown()` を実行し、さらに `impl Drop for VoxidApp` でも `if let Some(bridge) = &mut self.bridge { let _ = bridge.shutdown(); }` を実行する。

### 5. 明示的保存と即時確定操作の維持、および既存テストと仕様書の整合

Settings パネルからの録音設定保存（`save_recording_settings`）、手動アセット登録と解除（`register_manual_asset`、`unregister_manual_asset`）、構造変更（`apply_structural_config`: ノードの追加、削除、接続、切断、Auto-Align、Undo、Redo、デバイスとグループの追加、削除、リネーム、割当、スナップショット切替、およびダッキングルール変更）、`set_buffer_frames`、`rename_graph_node`、`save_config_now`、ならびにプロファイルファイル CRUD（`create_profile`、`ensure_preset_profile`、`duplicate_profile`、`rename_profile`、`delete_profile`、および `apply_voice_conversion_calibration` 内の `vfs::save_profile`）は従来どおり即時保存を維持する。
あわせて、`save_recording_settings` の保存成功時にも `self.pending_save = false` と `self.last_dirty_at = None` を設定し、待機中だった他設定も `next` に含めて確定済みとして扱う。

既存のテストと文書については、50 ms 前提の箇所を 5 秒仕様へ整合させる。

- [crates/voxid-gui/tests/adr0033_conditional_redraw.rs](../../crates/voxid-gui/tests/adr0033_conditional_redraw.rs): `adr0033_i1_i3_a3_ipc_save_and_loading_or_recording_dirty_flag` が `520 ms` 待機のみで `tick_waveform()` による `flush_debounced_save()` 完了を期待しているため、500 ms ローディングしきい値確認の後に `backdate_dirty_for_test(SAVE_DEBOUNCE)` を呼んでから `tick_waveform()` でのフラッシュを検証する形へ更新する。
- [crates/voxid-gui/tests/adr0009_gui_bridge.rs](../../crates/voxid-gui/tests/adr0009_gui_bridge.rs): コメントの `50ms` 表記を `5s` へ更新する（即座に `shutdown()` してフラッシュを確かめる既存アサーションはそのまま有効である）。
- [docs/specifications.md](../../docs/specifications.md): GUI 節にある「50 ms デバウンスで `config.toml` へアトミック保存し」を「5 秒デバウンスで `config.toml` へアトミック保存し（ウィンドウクローズおよびアプリ終了時は即座にフラッシュし）」へ更新する。

## 実装しないこと

- 保存デバウンスの完全廃止、または 1 秒未満への短縮（`write_atomic` の `File::sync_all` を連続ドラッグ中に高頻度実行して描画負荷とディスク負荷を増やさないため）。
- `crates/voxid/src/fs.rs` の `write_atomic` における `File::sync_all` の削除（クラッシュ時の破損やゼロ長ファイル化を防ぐ耐障害性を維持するため）。
- `crates/voxid-cli/src/engine_cmd.rs` のヘッドレスデーモン側 `config.toml` ファイル監視における 50 ms デバウンスの変更（外部編集の読み取り安定化機構であり、GUI 側の保存デバウンスとは別責務であるため）。
- `AudioEngineRuntime` や `VoxidConfig` に存在しない一時状態（`master_bypass`、再生中シーケンス位置、UI の選択ターゲットなど）の `config.toml` への新規永続化。

## 型とデータ構造

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の `SAVE_DEBOUNCE` を 5 秒へ変更し、`GuiEngineBridge` に保存回数カウンタ、二重停止防止フラグ、およびテスト用バックデート補助メソッドを追加する。

```rust
#[cfg(all(unix, not(target_family = "wasm")))]
pub const SAVE_DEBOUNCE: Duration = Duration::from_secs(5);

pub struct GuiEngineBridge {
    mode: RuntimeMode,
    config_path: PathBuf,
    config: VoxidConfig,
    pending_save: bool,
    #[cfg(all(unix, not(target_family = "wasm")))]
    last_dirty_at: Option<Instant>,
    config_save_count: u64,
    shut_down: bool,
    // ... 既存フィールド
}

impl GuiEngineBridge {
    #[must_use]
    pub const fn config_save_count(&self) -> u64 {
        self.config_save_count
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn backdate_dirty_for_test(&mut self, elapsed: Duration) {
        if self.pending_save {
            self.last_dirty_at = Instant::now().checked_sub(elapsed);
        }
    }
}

impl Drop for GuiEngineBridge {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}
```

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` には `Drop` 実装と `window.on_window_should_close` 登録を追加し、終了時に必ず `bridge.shutdown()` または `flush_pending_save()` が走るようにする。

```rust
impl Drop for VoxidApp {
    fn drop(&mut self) {
        if let Some(bridge) = &mut self.bridge {
            let _ = bridge.shutdown();
        }
    }
}
```

## 不変条件

- `I1`: `GuiEngineBridge` のすべての非構造設定編集パス（`set_group_enabled` と `set_group_solo` による `self.config.groups` 更新、`set_ui_layout`、`set_window_bounds`、チャンネル、Send、EQ、BGM デッキ、プロファイル切替、グラフ非構造編集、および `handle_embedded_ipc` 内の BGM 更新）は、有効な変更があるとき漏れなく `pending_save == true` と最新の `last_dirty_at` を設定し、最後の変更から `SAVE_DEBOUNCE`（5 秒）未満では `flush_debounced_save()` が `config.toml` を書き換えず、5 秒経過後の `flush_debounced_save()` で 1 回だけ `vfs::save_config` を実行して `pending_save == false` へ戻す。
- `I2`: 連続ドラッグ操作（チャンネルフェーダー、2D EQ カーブ、ノード座標、ペイン高さスプリッタ、および `set_graph_node_param_live` を含む DSP スライダー）では、ドラッグ中のフレームは `EngineCommand` 送出とメモリ状態更新および `mark_dirty()` によるタイマー延長のみを行い、ディスク書き込み回数を増やさず RT オーディオスレッド（`AudioGraph::process_block` と `AudioIoDriver`）へファイル I/O を持ち込まずに最後の変更から 5 秒後に集約保存する。
- `I3`: アプリ終了およびウィンドウクローズの経路（`GuiEngineBridge::shutdown` の `EmbeddedInGui` と `AttachedClient` の双方、GPUI の `on_window_should_close` と `on_app_quit`、および `Drop`）は `pending_save == true` のとき必ず `flush_pending_save()` を実行して未保存変更を `config.toml` に永続化し、また明示的保存と構造変更（`save_recording_settings`、`register_manual_asset`、`unregister_manual_asset`、`apply_structural_config`、`save_config_now`、`set_buffer_frames`、`rename_graph_node`）は 5 秒を待たず即座に保存して `pending_save == false` を確定する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| チャンネル、グループ（`set_group_enabled`、`set_group_solo`）、Send、EQ、BGM デッキ、レイアウト（`set_ui_layout`）、ウィンドウ位置、プロファイル切替、またはグラフ非構造編集を実行し、5 秒未満で `flush_debounced_save()` を呼ぶ | `pending_save == true` が保たれ、`config_save_count` は増えず、`config.toml` はまだ更新されない | I1 |
| 上記編集から 4 秒時点で追加の編集（または連続ドラッグ更新）を行い、最初の編集から 5 秒後（2 回目から 1 秒後）に `flush_debounced_save()` を呼ぶ | 末尾デバウンスによりタイマーが延長されているためまだ保存されず、最後の変更から 5 秒経過後の `flush_debounced_save()` で最新値が 1 回だけ `config.toml` に保存される | I1, I2 |
| フェーダー、EQ バンド、ノード座標、または DSP パラメータスライダーを 20 フレーム連続ドラッグし、各フレーム後に `flush_debounced_save()` を呼ぶ | 音声と UI はリアルタイム追従するがドラッグ中の `config_save_count` は 0 のままであり、最後の変更から 5 秒後に 1 回だけ保存される | I2 |
| 存在しない ID や不正な設定で編集を実行するか、すでに適用済みの同一値で `set_ui_layout` や `switch_profile` を呼ぶ | `Err(...)` または無変更早期リターンとなり、`pending_save` は `false` のまま `config.toml` も変更されない | I1 |
| `pending_save == true` かつ 5 秒未満の状態で `EmbeddedInGui` または `AttachedClient` の `shutdown()`、ウィンドウクローズ、`on_app_quit`、あるいは `Drop` を実行する | `flush_pending_save()` が実行され、待機中の最新設定が `config.toml` に書き出されて `pending_save == false` になる | I3 |
| `pending_save == true` の状態で `save_recording_settings` や `apply_structural_config` や `save_config_now` を実行する | 待機中の変更と合わせて即座に `config.toml` へ書き出され、`pending_save == false` になる | I3 |

## 受けいれ条件

- `A1` (`adr0072_a1_five_second_trailing_debounce_covers_all_edits`): `SAVE_DEBOUNCE` が `Duration::from_secs(5)` であり、`set_group_enabled` と `set_group_solo` の `config.toml` 反映を含むすべての非構造設定編集で `mark_dirty()` が呼ばれて 5 秒未満は保存されず、連続変更時は最後の変更から 5 秒後に 1 回だけ保存されることを検証する。
- `A2` (`adr0072_a2_continuous_drag_live_updates_without_io_and_coalesces_save`): フェーダー、EQ カーブ、ノード座標、および DSP パラメータスライダー（`set_graph_node_param_live`）の連続ドラッグ中も音声処理スレッドに I/O を持ち込まずリアルタイム追従しつつディスク保存回数を増やさず、最後の変更から 5 秒後に集約保存されることを検証する。
- `A3` (`adr0072_a3_exit_flush_and_explicit_immediate_saves_preserve_changes`): `EmbeddedInGui` と `AttachedClient` の `shutdown()`、ウィンドウクローズ（`on_window_should_close`）、アプリ終了（`on_app_quit`）、および `Drop` で 5 秒未満の未保存変更が必ず永続化されること、ならびに `save_recording_settings` 等の明示的保存と構造変更が即時に永続化して `pending_save` を解除することを検証する。

## テスト設計

単体テストおよび結合テストを `crates/voxid-gui/tests/adr0072_debounced_save_and_flush.rs`（`#[test]` および `#[gpui::test]`）へ追加し、あわせて既存テストの整合を更新する。

- `adr0072_i1_a1_all_edits_mark_dirty_and_debounce_five_seconds`: `SAVE_DEBOUNCE == Duration::from_secs(5)` を確認したうえで、`set_group_enabled`、`set_group_solo`、`set_group_gain_db`、`set_input_*`、`set_bus_*`、`set_send`、`set_howling_protection_mode`、`set_monitor_device`、`bgm_play`、`bgm_switch`、`bgm_set_fade`、`bgm_set_transition_mode`、`switch_profile`、`move_graph_node`、`set_ui_layout`、`set_window_bounds`、`set_graph_node_enabled`、`set_graph_node_bypass`、`set_graph_node_param`、および `handle_ipc_request_for_test` による BGM 更新を検証し、各操作直後に `pending_save() == true` かつ `flush_debounced_save()` が 5 秒未満（`backdate_dirty_for_test(Duration::from_millis(4900))` 時点を含む）ではディスクへ書き出さず、`backdate_dirty_for_test(Duration::from_secs(5))` 後の `flush_debounced_save()` で `config.toml` に保存されて `pending_save() == false` になること、ならびに再起動後の `sync_into_shell_state` でグループの `enabled` と `solo` が復元されることを検証する（`I1`, `A1`）。
- `adr0072_i1_i2_a2_continuous_drag_trailing_debounce_and_no_mid_drag_io`: `#[gpui::test]` でフェーダー、EQ バンド、ノード座標、および `set_graph_node_param_live` による DSP パラメータスライダーを 20 回連続移動し、途中の `tick_waveform()` 呼び出しでも `config_save_count()` が増えずインメモリ状態と音声コマンドのみが追従すること、最後の移動から 4 秒相当の時点で保存されず 5 秒経過後の `tick_waveform()` で 1 回だけ `config.toml` へ書き出されることを検証する（`I1`, `I2`, `A2`）。
- `adr0072_i3_a3_shutdown_drop_and_window_close_flush_pending_edits`: `EmbeddedInGui` の `shutdown()`、`AttachedClient` の `shutdown()`、`GuiEngineBridge` の `Drop`、`VoxidApp` の `Drop`、およびウィンドウクローズ時に、5 秒未満で `pending_save == true` のまま終了しても `config.toml` へすべての未保存変更がフラッシュされることを検証する（`I3`, `A3`）。
- `adr0072_i3_a3_explicit_saves_persist_immediately_and_clear_pending`: `pending_save == true` の状態で `save_recording_settings`、`register_manual_asset`、`apply_structural_config`（ノード追加や Undo/Redo）、および `save_config_now` を実行すると即座に `config.toml` へ先行変更と合わせて保存され、`pending_save() == false` になることを検証する（`I3`, `A3`）。
- 既存テストの更新: [crates/voxid-gui/tests/adr0033_conditional_redraw.rs](../../crates/voxid-gui/tests/adr0033_conditional_redraw.rs) の `adr0033_i1_i3_a3_ipc_save_and_loading_or_recording_dirty_flag` で 500 ms 待機後の `backdate_dirty_for_test(SAVE_DEBOUNCE)` により `tick_waveform()` のフラッシュ経路を検証し、[crates/voxid-gui/tests/adr0009_gui_bridge.rs](../../crates/voxid-gui/tests/adr0009_gui_bridge.rs) のコメントを `5s` へ更新したうえで `cargo test -p voxid-gui` を実行する（`A1`, `A3`）。

## トレードオフ

デバウンス間隔を 50 ms から 5 秒へ延長することで、連続ドラッグや複数パラメータの連続調整中に `write_atomic` の `File::sync_all` が何度も走る負荷と SSD への書き込み回数を大幅に削減できる。
一方で、編集から 5 秒経過する前に OS クラッシュや `SIGKILL` 等の強制終了が発生した場合は、最後の保存またはフラッシュ以降の変更が失われる可能性がある。

この点については、通常の終了経路（ウィンドウクローズ、アプリ終了、および `EmbeddedInGui` と `AttachedClient` 双方の `shutdown` と `Drop`）で漏れなく `flush_pending_save()` を実行し、Settings 保存や構造変更などの明示的操作は即時保存を維持することで、通常の利用における編集損失を実質的に防ぐ。

## 参考文献

なし
