# ADR 0215: BGM トラックの右クリックメニューおよびキーボード操作による削除

Status: superseded [{"part":"BGM トラックの削除を入力の削除（StateAction::RemoveInput）として行うこと（実装すること / 1.、2.、I1 の active_track_id の部分、I2、A1、A2）","by":["docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md"],"kind":"replace"}]

## 文脈

現在の `voxid` および `voxid-gui` には、登録済み BGM トラック（`InputSourceKind::LoopAudio`）を画面下部の BGM デッキから直接削除する手段が存在しない。
利用者は左サイドバーの `Assets` タブやピッカー、およびドラッグ＆ドロップ（[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md)）によって BGM デッキへトラックを追加できるが、不要になったトラックを取り除くには左サイドバーやインスペクタまで視線を移動させなければならない。

一方で、既存のチャンネル削除導線（左サイドバーの `ch-del-{cid}`、チャンネルコンテキストメニューの `ctx-ch-delete`、およびインスペクタの `insp-remove-dev`）は、誤削除防止の同意モーダル（`ConsentPromptState`）を経由して `remove_channel`（`bridge.remove_device`）を直接呼ぶ設計であり、Undo 履歴に積まれない。
これに対し、SE パッドについてはすでに [ADR 0208](0208-se-pad-removal-empty-clip-guard-and-queue-index-sync.md) が、右クリックコンテキストメニュー、フォーカス時の `Delete`/`Backspace` キー操作、`dispatch_with_undo` による 1 ステップ Undo、および常時表示ボタン 0 件増を両立した削除パターンを確立している。

したがって本 ADR では、この [ADR 0208](0208-se-pad-removal-empty-clip-guard-and-queue-index-sync.md) の削除パターンを `bgm-track-{tid}` へ一貫して横展開し、`edit::remove_device` でのアクティブトラック参照クリア、`StateAction::RemoveInput` による Undo 対応と再生状態同期、ならびに右クリックメニューおよびキーボード削除導線を定める。

## 調査した事項

`main`（コミット `3a8314a`）の `crates/voxid`、`crates/voxid-gui`、および関連 ADR（[ADR 0086](0086-bottom-deck-two-column-mockup-layout.md)、[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md)、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)、[ADR 0208](0208-se-pad-removal-empty-clip-guard-and-queue-index-sync.md)、[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md)）に加え、`.worktrees/adr-proposals` に起案中の [ADR 0212](0212-restore-bgm-deck-transition-controls.md) と [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) を調査し、以下の事実を確認した。

### 1. 設定編集 API と `bgm_deck.active_track_id` の残留

`crates/voxid/src/edit.rs:358-404` の `remove_device(config: &VoxidConfig, kind: Option<DeviceKind>, id: &str) -> Result<VoxidConfig, EditError>` は、指定された入出力デバイスを `VoxidConfig` から削除して関連参照を掃除する関数である。
具体的には、`DeviceKind::Input` の分岐（`:366-380`）で `inputs`、`input_order`、`sends`、`ducking`、`graph` の `GraphNodeKind::Input` エンドポイントノード、および `recording.target`（`RecordingTarget::Input` を `MonitorOutput` へリセット）を除去し、さらに `:396-402` で `groups.member_ids` から当該 ID を取り除いたうえで `validated(next)`（`:403`）を返す。
また、第 2 引数に `Some(DeviceKind::Input)` を渡した場合、`resolve_kind`（`:1098-1116`）は `inputs` に存在しない ID（出力デバイス専用の ID を含む）に対して `Err(EditError::DeviceNotFound { kind: Some(DeviceKind::Input), id })` を返す。

しかし、現行の `remove_device` は `next.bgm_deck.active_track_id` をクリアしていない。
あわせて `crates/voxid/src/config.rs:3850-3890` の `check_bgm_and_se_config` も `bgm_deck.active_track_id` が `inputs` に実在するかを検査していないため、選択中だった `LoopAudio` 入力を削除しても `bgm_deck.active_track_id` に削除済み ID が残存する。

### 2. `StateAction`、`bridge.commit`、エンジン再構築、および `project_desired_config_into_state`

`crates/voxid-gui/src/state_actions.rs:16-79` の `StateAction` には `RemoveSeButton { id: String }`（`:76-78`）のみが定義されており、入力デバイスを削除するバリアントおよび `reduce`（`:294-405`）の分岐が存在しない。
なお、同ファイル `:9` ではすでに `voxid::edit::{self, ChannelReorderTarget, DeviceKind, EditError}` がインポートされている。

GUI からの設定更新では、`crates/voxid-gui/src/app/actions.rs:150-152` の `dispatch_with_undo` が `commit_config_with_action(..., true)`（`:87-141`）を実行し、`reduce_with_session`、変更時の `bridge.commit(next_cfg)`、`push_config_undo`、および `project_desired_config_into_state()` を順に処理する。
ここで `GuiEngineBridge::commit`（`crates/voxid-gui/src/bridge/mod.rs:819-925`）は `EngineReconciler::diff` を評価し、`crates/voxid/src/engine/reconciler.rs:303-318` により `inputs` の長さまたは `id` が変化したときは `ReconcilePlan::Structural { requires_stream_rebuild: true, .. }` を返す。
その結果、`commit_config_on_runtime`（`crates/voxid/src/engine/runtime.rs:1804-1810, 1877-1883`）等を通じて `AudioGraph::rebuild_from_config`（`crates/voxid/src/engine/graph.rs:632-656`）が実行され、内部の `AudioGraph::from_config`（`graph.rs:402`）が `BgmDeckProcessor::new` を初期停止状態で新規生成するため、エンジン側の BGM デッキ再生は停止する。
同時に `bridge.commit` は `self.mark_dirty()`（`SAVE_DEBOUNCE` 5 秒の保存予約）を実行するため、`flush_pending_save()` またはデバウンス経過後に `config.toml` へ永続化される。

一方、`crates/voxid-gui/src/app/channels.rs:1047-1078` の `project_desired_config_into_state()` は、`:1058-1075` で `if let Some(selected) = self.bgm_selected_track_id.as_deref()` を条件に無効または消失した `bgm_selected_track_id` を先頭有効トラックまたは `None` へ補正し、`:1076-1077` で `file_loop_playing` の孤立キーを除去している。
しかし、現行実装には次の二つの不整合がある。第一に、`:1058-1059` が `bgm_selected_track_id.is_none()` を処理しないため、最後のトラック削除で `bgm_selected_track_id` が `None` になった後に `undo_config()`（`actions.rs:239-268`）でトラックを復元しても `bgm_selected_track_id` が `None` のまま未復元となる。第二に、`project_desired_config_into_state()`、`undo_config()`、`redo_config()`（`actions.rs:271-300`）、および `remove_channel`（`channels.rs:289-309`）のいずれも `self.bgm_playing` を更新しないため、構造再構築で `BgmDeckProcessor::new` が停止再生成された場合や `!self.is_bgm_deck_enabled()` となった場合に、UI 側の `self.bgm_playing == true` が実態と食い違う。

### 3. BGM トラック描画、排他コンテキストメニュー、フォーカス、および既存削除経路

`crates/voxid-gui/src/app/views/bgm_se.rs:564-589` の `render_bgm_deck_card` は、`bgm_tracks()`（`:186-198`、`InputSourceKind::LoopAudio` を列挙）で得た各トラックを `track_row` 内に描画している。
`bgm_enabled && track_enabled` が真のトラックは `small_toggle(format!("bgm-track-{tid}"), tname, selected)`（`:575`）で描画され、偽のトラックは `small_toggle_disabled(format!("bgm-track-{tid}"), tname)`（`:585`）で描画される。
`crates/voxid-gui/src/ui/controls.rs:722-728` の `small_toggle` は内部で `toggle_button`（`ui/controls.rs:550-588`）を呼び出し、`apply_focus_ring(..., true, true)` による `.focusable().tab_stop(true)` と `.focus_visible(...)`、および AccessKit ロール（`Role::Switch`）をすでに備えている。
同様に `ui/controls.rs:839-862` の `small_toggle_disabled` は `.tab_stop(false)` と `apply_disabled_feedback` を備えている。
しかし、現行の `bgm-track-{tid}` は有効・無効のいずれにも右クリックの `.on_mouse_down(MouseButton::Right, ...)` と `.on_key_down(...)` が配線されていない。

排他メニュー管理については、`crates/voxid-gui/src/app/state.rs:260-300` の `ContextMenuState` が現在 8 バリアント（`ConfigProfileMenu`, `Channel`, `Node`, `Edge`, `Group`, `SePad`, `Overflow`, `AddNodePalette`）を定義し、`crates/voxid-gui/src/app/overlay_state.rs:94-282` および `crates/voxid-gui/src/app/mod.rs:336-342, 915-963` で単一アクティブメニューとして排他制御されている。
さらに `crates/voxid-gui/tests/adr0178_overlay_and_focus.rs:154-189` が `ContextMenuState` の排他性を検証し、`crates/voxid-gui/tests/adr0179_control_feedback.rs:260-272` が `.hover(` の直接呼び出し総数を `ui/controls.rs` の 1 箇所のみに制限している。

なお、既存のチャンネル削除導線である左サイドバーの `ch-del-{cid}`（`crates/voxid-gui/src/app/views/sidebar.rs:1149-1163`）、チャンネルコンテキストメニューの `ctx-ch-delete`（`sidebar.rs:1412-1418`）、およびインスペクタの `insp-remove-dev`（`crates/voxid-gui/src/app/views/inspector.rs:265-270`）は、いずれも `request_delete_channel_consent(cid)`（`crates/voxid-gui/src/app/channels.rs:198-210`）で同意モーダルを開き、確認後に `remove_channel`（`channels.rs:289-309`）経由で `bridge.remove_device`（Undo 非対応）を実行する別系統の操作である。

### 4. `ADR 0201` 予算と起案中 ADR（`0212`、`0213`）との整合

`crates/voxid-gui/src/ui/ia.rs:110-116` は `UiRegionId::BgmDeckHeader` の `max_always_visible_controls` を現行 `2` 件と定めており、起案中の [ADR 0212](0212-restore-bgm-deck-transition-controls.md) は同上限を `5` 件へ改定する計画である。
また、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)（`103` 行目）はデータ行のピルを常時表示上限の集計から除外しており、`bgm-track-{tid}` の右クリックメニュー収容はヘッダの常時表示要素を増やさない。
一方、起案中の [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) は `LoopAudioRole::Foley` を BGM デッキから分離して `foley-loops-card`（`foley-row-{id}`）を設ける計画であるため、本 ADR では BGM デッキ上の `bgm-track-{tid}` のみを対象とし、`foley-row-{id}` の削除導線は独立して扱える構造にする。

## 実装すること

### 1. バックエンド整理（`edit::remove_device`）と `StateAction::RemoveInput`

`crates/voxid/src/edit.rs:358-404` の `remove_device` における `DeviceKind::Input` 分岐（`inputs`, `input_order`, `sends`, `ducking`, `graph`, `recording.target` の除去後、`validated(next)` の前）で、削除対象 ID が `next.bgm_deck.active_track_id` と一致するときに `None` へクリアする処理を追加する。
具体的には、`if next.bgm_deck.active_track_id.as_deref() == Some(id) { next.bgm_deck.active_track_id = None; }` を実行し、既存の関連参照除去（`inputs`, `input_order`, `sends`, `ducking`, `graph`, `recording.target`, `groups.member_ids`）に続けて検証および正規化済み設定を返す。

続いて、`crates/voxid-gui/src/state_actions.rs:16-79` の `StateAction` に `RemoveInput { id: String }` を追加し、`reduce`（`:294-405`）へ次の分岐を実装する。
`StateAction::RemoveInput { id } => edit::remove_device(current, Some(DeviceKind::Input), &id).map_err(map_edit_err)`。
これにより、実在しない ID や出力デバイス ID を渡した場合は `Err(EngineError::InvalidConfig(...))` が返され、状態は一切変化しない。

### 2. `VoxidApp::remove_bgm_track` と再生状態同期および永続化

`crates/voxid-gui/src/app/views/bgm_se.rs:318-336` 付近（`remove_se_button` の近傍）の `VoxidApp` に `pub fn remove_bgm_track(&mut self, track_id: &str) -> bool` を追加する。
同メソッドは `self.dispatch_with_undo(StateAction::RemoveInput { id: track_id.to_string() })` を呼び出し、`false` が返ったときは `false` を返す（`last_error` の設定と `desired_config` / `undo_stack` の不変維持は `dispatch_with_undo` が担う）。
`true` が返ったときは、次の 2 点を実行して `true` を返す。

1. 開いているコンテキストメニューが `ContextMenuState::BgmTrack { track_id: ref open_id, .. }` かつ `open_id == track_id` であれば `self.close_all_context_menus()` を呼ぶ。
2. `self.bgm_playing = false` を設定する（`inputs` 削減に伴う構造再構築によりエンジン側 `AudioGraph::rebuild_from_config` で `BgmDeckProcessor` が停止状態で再生成されるため、残余トラックの有無にかかわらず UI 表示を停止へ揃える）。

また、`dispatch_with_undo` 経由で `bridge.commit` が呼ばれるため、`mark_dirty()`（`SAVE_DEBOUNCE` 5 秒、`has_pending_save() == true`）によってデバウンス保存が予約され、`flush_pending_save()`（またはデバウンス経過後）で `config.toml` に永続化され、`undo_config()` によって 1 ステップで削除前状態へ復元できる。

さらに、`crates/voxid-gui/src/app/channels.rs:1058-1077` の `project_desired_config_into_state()`、ならびに構造再構築を伴う各操作（`actions.rs:239-300` の `undo_config()` と `redo_config()`、および `channels.rs:289-309` の `remove_channel`）では、次のとおり選択トラックと `self.bgm_playing` を同期する。

1. `project_desired_config_into_state()`（`channels.rs:1058-1059`）の条件を `self.bgm_selected_track_id.as_deref().is_none_or(|selected| !self.desired_config.is_loop_audio_input_enabled(selected))` へ拡張する。これにより、選択中トラックの消失・無効化時に加え、`bgm_selected_track_id.is_none()`（最後のトラック削除後に `undo_config()` でトラックを復元した場合など）でも、`desired_config.bgm_deck.active_track_id`（`is_loop_audio_input_enabled` を満たす有効なもの）または先頭の有効な `InputSourceKind::LoopAudio` から `self.bgm_selected_track_id` を再設定する（該当なしなら `None`）。あわせて、選択中トラックが消失・無効化された場合および `!self.is_bgm_deck_enabled()` の場合に `self.bgm_playing = false;` を設定する。
2. `undo_config()` および `redo_config()` で `inputs` にストリーム再構築を伴う変化（`reconciler.rs:303-318` 相当の要素数や `id`・構成の変更）が生じた場合、ならびに `remove_channel`（`channels.rs:289-309`）で `inputs` が変化した場合（削除対象が入力デバイスであった場合）は、いずれもエンジン側で `AudioGraph::rebuild_from_config` により `BgmDeckProcessor::new` が初期停止状態で新規生成されるため、`self.bgm_playing = false;` を設定して UI 表示をエンジン実態へ揃える。

### 3. BGM トラック削除 UI（右クリックメニューと `Delete`/`Backspace`）

`crates/voxid-gui/src/app/state.rs:260-300` の `ContextMenuState` に `BgmTrack { track_id: String, x: f32, y: f32 }` バリアントを追加し、`crates/voxid-gui/src/app/mod.rs:336-342` および `:1442-1448` の `VoxidApp` に `pub(crate) bgm_track_context_menu: Option<(String, f32, f32)>`（初期値 `None`）を追加する。
同時に、`crates/voxid-gui/src/app/overlay_state.rs:94-282` の `active_context_menu`、`close_all_context_menus`、および `open_context_menu` へ `BgmTrack` 分岐を追加し、排他制御用の公開メソッド `pub(crate) fn open_bgm_track_context_menu(&mut self, track_id: String, x: f32, y: f32) -> bool` を新設する。

メニューの描画については、`crates/voxid-gui/src/app/mod.rs:915-963` の `match self.active_context_menu()` に `Some(ContextMenuState::BgmTrack { track_id, x, y }) => root = root.child(self.render_bgm_track_context_menu(track_id, x, y, window, cx))` を追加する。
`crates/voxid-gui/src/app/views/bgm_se.rs:1671-1701` 付近に新設する `render_bgm_track_context_menu` は、`window.viewport_size()` でクランプした座標に `ContextMenuFrame::new("bgm-track-context-menu", mx, my).width_px(180.0)` を配置し、その内部に `pill_button_danger("ctx-bgm-track-remove", "Remove BGM Track")`（[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) 準拠の `.role(gpui::Role::MenuItem)` と `.debug_selector(|| "ctx-bgm-track-remove".to_string())` を明示付与、直接 `.hover(` 不使用）を置く。
同ボタンの `.on_click` では `this.remove_bgm_track(&tid)`、`this.close_all_context_menus()`、および `cx.notify()` を実行する。

`crates/voxid-gui/src/app/views/bgm_se.rs:564-589` の各 `bgm-track-{tid}` 描画では、`bgm_enabled && track_enabled` の真偽を問わず、右クリック（`MouseButton::Right` の `.on_mouse_down`）を付与して `cx.stop_propagation()`、`this.root_focus.focus(window, cx)`、`this.open_bgm_track_context_menu(tid_ctx.clone(), x, y)`、および `cx.notify()` を呼ぶ。
これにより、デッキ全体または個別トラックが無効化されている状態でも右クリックメニューから削除できる。
さらに、有効な `bgm-track-{tid}`（`small_toggle` により `.focusable().tab_stop(true)` とフォーカスリングを備える）へは `.on_key_down` を付与し、`!this.is_text_input_focused()` かつ `this.active_overlay_kind() == OverlayKind::None` かつ非修飾（`!mods.control && !mods.platform && !mods.alt && !mods.shift && !mods.function`）の `"delete"` または `"backspace"` 押下時に `this.remove_bgm_track(&tid_key)`、`cx.stop_propagation()`、および `cx.notify()` を実行する。
無効な `bgm-track-{tid}` は [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) に従い `small_toggle_disabled` の `.tab_stop(false)` を維持し、キーボードタブ移動の対象から外したまま右クリックメニューでの削除に対応する。

### 4. 既存削除経路、増築防止（`ADR 0201`）、および関連 ADR との整合

既存のチャンネル削除経路であるサイドバーの `ch-del-{cid}`、`ctx-ch-delete`、およびインスペクタの `insp-remove-dev`（同意モーダル経由、`remove_channel`）の導線や確認フロー自体は本 ADR では変更せず、`remove_channel` における `inputs` 変化時の `self.bgm_playing = false` 同期のみを追加する。
また、`crates/voxid-gui/tests/adr0178_overlay_and_focus.rs:154-189` の排他 `ContextMenuState` 列挙テストへ `ContextMenuState::BgmTrack` を追加し、他メニューとの排他性を保つ。

[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節の増築防止チェックに対する確認結果は次のとおりである。

- **(1) 追加要素の `UiTier`**: `Remove BGM Track`（`ctx-bgm-track-remove`）は右クリックメニュー内に収容する `Studio` 操作に分類する。
- **(2) 対象リージョンの常時表示上限**: `UiRegionId::BgmDeckHeader` の常時表示追加は **0 件**（現行 `2` 件、起案中 [ADR 0212](0212-restore-bgm-deck-transition-controls.md) 改定予定 `5` 件を維持）であり、他の 7 リージョンの上限および表示要素数も一切増やさない。
- **(3) 収容先とキーボード代替**: 各 `bgm-track-{tid}` の右クリックコンテキストメニュー（`bgm-track-context-menu`）へ収容し、[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) のキーボード操作としてフォーカス中トラックでの非修飾 `Delete`/`Backspace` 削除を提供する。

起案中の [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md)（フォーリーループの分離）との関係については、本 ADR は BGM デッキの `bgm-track-{tid}` のみを対象とし、`ADR 0213` で新設される `foley-row-{id}` の削除導線は別対応（`ADR 0213` のスコープ外）とする。
ただし、本 ADR で追加する `StateAction::RemoveInput` ならびに右クリックとキーボードによる削除パターンは汎用的な入力削除基盤として設計するため、後から `foley-row-{id}` へも同一パターンで無理なく横展開できる。

既存 ADR（[ADR 0086](0086-bottom-deck-two-column-mockup-layout.md)、[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md)、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)、[ADR 0208](0208-se-pad-removal-empty-clip-guard-and-queue-index-sync.md)、[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md)、[ADR 0212](0212-restore-bgm-deck-transition-controls.md)、[ADR 0213](0213-separate-foley-loops-from-bgm-deck.md)）はいずれも契約の維持または非破壊拡張であるため、`superseded` / `superseded-pending` のステータス変更は不要である（`docs/specifications.md:309` には本 ADR の実装 PR 時に BGM トラック削除導線とリンクを追記する）。

## 実装しないこと

- 既存のサイドバー `ch-del-{cid}`、`ctx-ch-delete`、およびインスペクタ `insp-remove-dev` の同意モーダル導線および Undo 非対応設計の変更（`remove_channel` の `inputs` 変化時 `bgm_playing = false` 同期のみ対象とする）。
- BGM トラック削除時の確認モーダル（`ConsentPromptState`）表示（`Undo` 可能な単一アクションとして即時削除し、`Cmd/Ctrl+Z` で復元できる方針とする）。
- `ADR 0213` で分離される `LoopAudioRole::Foley`（`foley-row-{id}`）向けの削除導線の実装（本パターンを後から横展開する余地を残し、本 ADR では `bgm-track-{tid}` のみを扱う）。
- `BgmDeckHeader` や各 `bgm-track-{tid}` 横への常時表示 `×` 削除ボタンの追加。
- 提案段階での既存 ADR、仕様書、およびソースコードの変更。

## 型とデータ構造

`crates/voxid-gui/src/state_actions.rs`、`crates/voxid-gui/src/app/state.rs`、`crates/voxid-gui/src/app/mod.rs`、`crates/voxid-gui/src/app/overlay_state.rs`、および `crates/voxid-gui/src/app/views/bgm_se.rs` に次のバリアント、フィールド、およびメソッドを追加する。

```rust
// crates/voxid-gui/src/state_actions.rs
pub enum StateAction {
    // 既存バリアントは維持する
    /// Removes an input channel by `id` via `edit::remove_device(..., Some(DeviceKind::Input), ...)` (ADR 0215).
    RemoveInput { id: String },
}

// crates/voxid-gui/src/app/state.rs
pub enum ContextMenuState {
    // 既存バリアントは維持する
    /// Context menu for a BGM deck track pill (`bgm-track-{tid}`) (ADR 0215).
    BgmTrack {
        track_id: String,
        x: f32,
        y: f32,
    },
}

// crates/voxid-gui/src/app/mod.rs (VoxidApp fields)
pub(crate) bgm_track_context_menu: Option<(String, f32, f32)>,

// crates/voxid-gui/src/app/overlay_state.rs (impl VoxidApp)
pub(crate) fn open_bgm_track_context_menu(&mut self, track_id: String, x: f32, y: f32) -> bool;

// crates/voxid-gui/src/app/views/bgm_se.rs (impl VoxidApp)
pub fn remove_bgm_track(&mut self, track_id: &str) -> bool;
```

## 不変条件

- `I1`: `edit::remove_device(config, Some(DeviceKind::Input), id)` は、`id` が `config.inputs` に存在するとき当該入力とすべての関連参照（`input_order`、`sends`、`ducking`、`graph` の入力ノード、`recording.target`、`groups.member_ids`）を除去するとともに、`config.bgm_deck.active_track_id.as_deref() == Some(id)` であれば `next.bgm_deck.active_track_id = None` とした検証・正規化済み `Ok(next)` を返し、存在しないときは `Err(EditError::DeviceNotFound { kind: Some(DeviceKind::Input), id })` を返す。
- `I2`: `StateAction::RemoveInput { id }` の `reduce` は `edit::remove_device(current, Some(DeviceKind::Input), &id)` を実行し、`VoxidApp::remove_bgm_track(track_id)` は `dispatch_with_undo` と `bridge.commit` により `desired_config.inputs` から対象トラックを削除して `mark_dirty()`（`SAVE_DEBOUNCE` 5 秒、`has_pending_save() == true`）でデバウンス保存を予約し、`flush_pending_save()` で `config.toml` へ永続化し、続く `undo_config()` により削除前のトラックと関連設定を復元する。
- `I3`: `remove_bgm_track` が `true` を返したとき、`undo_config()`、`redo_config()`、もしくは `remove_channel` が `inputs` の構造変化（`BgmDeckProcessor::new` の停止再生成）を引き起こしたとき、または `project_desired_config_into_state()` が `!self.is_bgm_deck_enabled()` もしくは `bgm_selected_track_id` の消失・無効化を検知したときは `self.bgm_playing == false` に同期され（`remove_bgm_track` 成功時および `inputs` 変化を伴う再構築時は残余トラックの有無にかかわらず `self.bgm_playing = false`）、さらに `project_desired_config_into_state()` は `bgm_selected_track_id.is_none()` 時を含め有効な `desired_config.bgm_deck.active_track_id` または先頭有効 `LoopAudio` から `bgm_selected_track_id` を再設定し、`bgm_selected_track_id` と `file_loop_playing` に削除済み ID を残存させない。
- `I4`: `BgmDeckHeader` への常時表示対話要素追加は `0` 件（現行 `2` 件、起案中 `ADR 0212` 改定予定 `5` 件以下を維持、他 7 リージョン不変）であり、有効および無効双方の `bgm-track-{tid}` の右クリックメニュー（`bgm-track-context-menu` / `ctx-bgm-track-remove`）およびフォーカス中の有効 `bgm-track-{tid}` 上での非修飾 `Delete`/`Backspace` 押下（テキスト入力非フォーカスかつモーダル非表示時）により対象トラックのみが削除され、無効トラックは `.tab_stop(false)` のままキーボードフォーカス対象外に保たれる。
- `I5`: `ContextMenuState::BgmTrack` は他の全 `ContextMenuState` バリアントと相互排他であり、高優先度確認モーダル表示中は開けない。

境界の入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `bgm_deck.active_track_id == Some("bgm-1")` の構成で `edit::remove_device(..., Some(DeviceKind::Input), "bgm-1")` と別 ID `"bgm-2"` の削除をそれぞれ実行 | `"bgm-1"` 削除時は `active_track_id == None` となり関連参照がすべて除去され、`"bgm-2"` 削除時は `active_track_id == Some("bgm-1")` が維持される | `I1` |
| `inputs` が空、または未存在 ID（もしくは出力専用 ID）に対して `edit::remove_device(..., Some(DeviceKind::Input), id)` / `reduce(RemoveInput)` / `VoxidApp::remove_bgm_track` を実行 | `edit` は `Err(EditError::DeviceNotFound)`、`reduce` は `Err(EngineError::InvalidConfig)` を返し、`VoxidApp::remove_bgm_track` は `false` を返して `last_error` を設定し、`desired_config` と `undo_stack` を変更しない | `I1, I2` |
| `bgm_playing == true`（2 曲中 1 曲または最後の 1 曲を再生中）で `remove_bgm_track` を実行し、`flush_pending_save()` 後に `undo_config()` を呼ぶ（対照として `redo_config()` および入力チャンネルの `remove_channel` も実行） | 削除直後に `bgm_playing == false`、`active_track_id` 非残留、`has_pending_save() == true` となり、`flush_pending_save()` で `config.toml` に永続化され、`undo_config()` で元のトラックと `bgm_selected_track_id`（`None` からの復元を含む）が復元されるとともに、`inputs` 変化を伴う `undo_config()`、`redo_config()`、および `remove_channel` のいずれでも `bgm_playing == false` へ同期される | `I2, I3` |
| 有効および無効の各 `bgm-track-{tid}` の右クリックから `ctx-bgm-track-remove` をクリック、またはフォーカス中の有効 `bgm-track-{tid}` で `Delete`/`Backspace` を押下（対照として `SeSearch` フォーカス中の `Backspace` も入力） | 右クリックおよびトラックフォーカス時の `Delete`/`Backspace` は対象トラックのみを削除し、`SeSearch` フォーカス中の `Backspace` はトラックを削除せず検索文字のみ消し、`BgmDeckHeader` 常時要素は増加しない | `I4` |
| `ContextMenuState::BgmTrack` と他の `ContextMenuState` バリアントを順に `open_context_menu` で開き、確認モーダル表示中にも開く | 後続のメニューが前メニューを閉じて単独でアクティブになり、確認モーダル表示中は `open_context_menu` が `false` を返す | `I5` |

## 受けいれ条件

- `A1`: `crates/voxid/tests/adr0215_bgm_track_removal.rs` により、`edit::remove_device(..., Some(DeviceKind::Input), id)` が `bgm_deck.active_track_id` を一致時のみ `None` へクリアし関連参照を除去すること、および未存在 ID へ `EditError::DeviceNotFound` を返すことが自動検証される。
- `A2`: `crates/voxid-gui/tests/adr0215_gui_bgm_track_removal.rs` により、`StateAction::RemoveInput` と `VoxidApp::remove_bgm_track` の Undo および `flush_pending_save()` 永続化、`undo_config()` 後の `bgm_selected_track_id` 復元（最後のトラック削除後の `None` からの復元を含む）、`bgm_playing = false` 同期（`remove_bgm_track` 直後、ならびに `inputs` 変化を伴う `undo_config()`、`redo_config()`、`remove_channel` および `project_desired_config_into_state` 経由時）、有効と無効双方の `bgm-track-{tid}` の右クリックメニュー（`bgm-track-context-menu` / `ctx-bgm-track-remove`）削除、フォーカス中 `bgm-track-{tid}` の非修飾 `Delete`/`Backspace` 削除、`SeSearch` フォーカス中の誤削除防止、ならびに `BgmDeckHeader` 常時要素非増加が自動検証される。
- `A3`: `crates/voxid-gui/tests/adr0178_overlay_and_focus.rs` に `ContextMenuState::BgmTrack` の排他列挙検証が追加され、`cargo test -p voxid` および `cargo test -p voxid-gui`（`adr0178_overlay_and_focus`、`adr0179_control_feedback`、`adr0200_focus_accesskit_dragging`、`adr0201_ia_density_budgets` を含む）がスキップなしで全件パスする。

## テスト設計

テスト名は本リポジトリの規約に従い、`adr0215_i<番号>_...` および `adr0215_a<番号>_...` の形式で実装する。

- `crates/voxid/tests/adr0215_bgm_track_removal.rs`（新規統合テスト）:
  - `adr0215_i1_a1_edit_remove_device_clears_matching_active_bgm_track_and_rejects_missing`: `bgm_deck.active_track_id` に設定されたトラック削除時の `None` クリアと他トラック削除時の維持、`input_order`、`sends`、`ducking`、`graph`、`recording.target`、および `groups.member_ids` の同時除去、および未存在 ID に対する `EditError::DeviceNotFound` 返却を検証する（`I1, A1`）。
- `crates/voxid-gui/tests/adr0215_gui_bgm_track_removal.rs`（新規 GUI 結合テスト）:
  - `adr0215_i2_i3_a2_remove_bgm_track_syncs_playback_supports_undo_and_persistence`: `reduce(StateAction::RemoveInput)` の未存在 ID 拒否、`VoxidApp::remove_bgm_track` による削除後の `bgm_playing == false` 同期（2 曲中 1 曲削除時および最後の 1 曲削除時）、`bgm_selected_track_id` と `file_loop_playing` の整合、`has_pending_save() == true` 後の `flush_pending_save()` による `config.toml` 永続化、`undo_config()` による最後のトラック削除後 `bgm_selected_track_id.is_none()` からの復元、ならびに `inputs` 変化に伴う `undo_config()`、`redo_config()`、および `remove_channel` 後の `bgm_playing == false` 同期を検証する（`I2, I3, A2`）。
  - `adr0215_i4_a2_bgm_track_context_menu_and_keyboard_delete_preserve_header_budget`: `#[gpui::test]` の `VisualTestContext` 上で `BgmDeckHeader` の常時対話要素数が増加しないこと、有効および無効双方の `bgm-track-{tid}` 右クリックで `bgm-track-context-menu` が開き `ctx-bgm-track-remove` クリックで対象のみ削除されること、`Tab` でフォーカスした有効 `bgm-track-{tid}` への非修飾 `Delete` と `Backspace` で削除されること、無効トラックが `.tab_stop(false)` により `Tab` で誤削除されないこと、ならびに `SeSearch` フォーカス中の `Backspace` で誤削除されないことを検証する（`I4, A2`）。
- `crates/voxid-gui/tests/adr0178_overlay_and_focus.rs`（既存テスト拡張、`I5, A3`）:
  - `:154-189` の排他 `ContextMenuState` 列挙テストへ `ContextMenuState::BgmTrack` を追加し、他バリアントとの排他性を検証する。

## トレードオフ

BGM トラックの削除導線をヘッダや各トラックピル上の常設 `×` ボタンではなく、`bgm-track-{tid}` の右クリックコンテキストメニューとフォーカス中トラックの `Delete`/`Backspace` へ限定する方針は、視覚的な削除ボタンが常に見えない点で発見性がやや下がる。
しかし、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の `BgmDeckHeader` 密度予算を増やさずに済み、配信中の誤クリックによるトラック削除を防ぎつつ、[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) が求めるキーボードのみの削除操作を両立できる利点が大きい。

また、既存のサイドバー削除（`ch-del-{cid}` / `ctx-ch-delete` / `insp-remove-dev`）が用いる確認モーダルと非 Undo 削除とは異なり、BGM デッキ上の削除には `StateAction::RemoveInput` と `dispatch_with_undo` による確認なし即時削除を採用する。
これにより [ADR 0208](0208-se-pad-removal-empty-clip-guard-and-queue-index-sync.md) の SE パッド削除と操作感が揃い、誤って削除しても `Cmd/Ctrl+Z`（`undo_config`）で直ちに復元できる一方、既存のサイドバーやインスペクタの削除経路を壊さずに段階的な一貫性を保てる。

## 参考文献

- [ADR 0086: 下部 BGM/SE デッキのモック準拠左右 2 カラムカードレイアウト](0086-bottom-deck-two-column-mockup-layout.md)
- [ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- [ADR 0179: UI コントロールのホバーとアクティブの視覚フィードバック統一](0179-ui-control-hover-and-active-feedback.md)
- [ADR 0200: WCAG 2.2 AA キーボードフォーカス、AccessKit 連携、およびドラッグ代替操作の実装](0200-wcag-focus-accesskit-and-dragging-alternatives.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [ADR 0208: SE パッドの削除導線、0 フレーム SE クリップの拒否と診断、および SE キュー入力インデックスの正規化順統一](0208-se-pad-removal-empty-clip-guard-and-queue-index-sync.md)
- [ADR 0209: アセットブラウザから BGM デッキおよび SE キューへのドラッグ＆ドロップ追加](0209-asset-drag-drop-to-bgm-and-se-decks.md)
- [ADR 0212: BGM Deck の汎用 More メニュー廃止と遷移 4 操作の常時表示への復帰](0212-restore-bgm-deck-transition-controls.md)
- [ADR 0213: フォーリーループの BGM デッキからの分離と同時再生専用 UI（Foley Loops）](0213-separate-foley-loops-from-bgm-deck.md)
