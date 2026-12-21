# ADR 0209: アセットブラウザから BGM デッキおよび SE キューへのドラッグ＆ドロップ追加

Status: superseded {"changes":[{"part":"調査した事項 / 5. (BgmDeckHeader <= 2 と bgm-more-trigger), 実装すること / 5. (UiRegionId::BgmDeckHeader 上限 2 件), 実装しないこと (BgmDeckHeader への新規常時表示ボタン追加抑止), 不変条件 / I6 (BgmDeckHeader 2 件以下前提), 境界表 (BgmDeckHeader 2 件以下), テスト設計 (adr0209_i6_a4_deck_drop_preserves_header_density_and_hover_constraints の BgmDeckHeader <= 2 前提)","by":["docs/adr/0212-restore-bgm-deck-transition-controls.md"],"kind":"replace"},{"part":"実装すること / 5. および トレードオフ（Recorded を BGM デッキへ送る単一ポインタ代替を + 後の insp-loop-role へ変更）","by":["docs/adr/0213-separate-foley-loops-from-bgm-deck.md"],"kind":"replace"},{"part":"実装すること / 2. と I1、I5 のうち、BGM デッキへのドロップで LoopAudio 入力を作る部分","by":["docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md"],"kind":"replace"}]}

## 文脈

voxid の GUI（`voxid-gui`）では、左サイドバーの `Assets` タブから音声アセットをドラッグし、左サイドバーの入力一覧や中央のノードエディタへドロップしてファイル音源入力を追加できる（[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md)）。
しかし、画面下部に常設された BGM デッキ（`bgm-deck-card`）および SE キュー領域（`se-queues-card` と各キューピル `se-queue-pill-{qid}`）には `DraggedAsset` を受け取るドロップハンドラが存在しない。
そのため、配信準備時にアセット一覧から BGM トラックや特定キュー向けの SE パッドを直感的にドラッグ＆ドロップで追加できない。

一方で、ドロップ受け入れを足すだけでは [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) が求める単一ポインタ代替および [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の増築防止ルール、ならびに [ADR 0179](0179-ui-control-hover-and-active-feedback.md) の視覚フィードバック制約を満たせなくなるおそれがある。
したがって本 ADR では、既存の `DraggedAsset` ペイロードとブリッジ API を再利用しつつ、新規の常時表示ボタンを増やさずに BGM デッキおよび SE キューへのドラッグ＆ドロップ追加、Undo 統合、および単一ポインタ代替の整合を定める。

## 調査した事項

`main`（`bea58ad`）の `crates/voxid`、`crates/voxid-gui`、および依存クレート `gpui 0.3.0` のソースコードを調査し、以下の事実を確認した。

### 1. ドラッグ元と既存の `DraggedAsset` ドロップ経路

ドラッグペイロード `DraggedAsset` は [crates/voxid-gui/src/node_editor/mod.rs](../../crates/voxid-gui/src/node_editor/mod.rs#L109-L116) に `asset_id`、`name`、`path`、および `category: AudioAssetCategory` を持つ構造体として定義され、[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L109) で `app` モジュール配下へ再エクスポートされている。
[crates/voxid-gui/src/app/views/assets_sidebar.rs](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L487-L520) の各アセット行は `.id(SharedString::from(format!("asset-row-{}", entry.id)))`（`:503`）に `.on_drag(drag_payload, ...)`（`:515-520`）を設定しているが、`.debug_selector(...)` はまだ付与されていない。

既存の `DraggedAsset` ドロップ先は、同じ [assets_sidebar.rs](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L624-L650) の `assets-input-drop-zone`、[crates/voxid-gui/src/app/views/sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L139-L154) の入力グループ枠および [L458-L473](../../crates/voxid-gui/src/app/views/sidebar.rs#L458-L473) の未割当入力領域、ならびに [crates/voxid-gui/src/node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L685-L692) のノードエディタキャンバスの 4 箇所に限られる。
これらの既存ドロップ領域はいずれも `.drag_over::<DraggedAsset>(|style, _, _, _| style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN)))`（[tokens.rs](../../crates/voxid-gui/src/ui/tokens.rs#L43-L49)）の形式でスタイルのみを上書きし、`.hover(` を呼び出していないため [adr0179_control_feedback.rs](../../crates/voxid-gui/tests/adr0179_control_feedback.rs#L260-L268) の `.hover(` 総数 1 箇所制約と競合しない。

### 2. BGM デッキと `add_file_audio_input_from_asset` の設定および保存挙動

[crates/voxid-gui/src/app/views/bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L546-L743) の `render_bgm_deck_card` は、`Self::deck_card_container("bgm-deck-card")`（`:529-544, 732`）で `.id("bgm-deck-card")` と `.debug_selector(|| "bgm-deck-card".to_string())` を備えるカードを生成しているが、`.drag_over::<DraggedAsset>` も `.on_drop` も持たない。
同カードは `self.bgm_tracks()`（`:186-198`）で `InputSourceKind::LoopAudio` の入力を列挙し、`self.bgm_selected_track_id`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L448, L1353-L1361)）で選択中のトラックを示し、`is_bgm_deck_enabled()` が偽のときは `bgm-deck-disabled-reason` を表示したままカード自体は描画する（`:689-696`）。

ファイル音源入力の追加を受け持つ `GuiEngineBridge::add_file_audio_input_from_asset`（[crates/voxid-gui/src/bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L225-L252)）は、設定変更前に `SymphoniaAudioDecoder.decode_stereo_48khz`（`:233`）を実行し、未存在、破損、および 0 フレーム音声（[ADR 0208](0208-se-pad-removal-empty-clip-guard-and-queue-index-sync.md)）を拒否する。
続いて同関数は `resolve_drop_source_kind(asset.category, loop_override)`（[crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs#L240-L253)）を呼び出しており、`loop_override = Some(true)` を渡すとアセットのカテゴリが `Bgm`、`Sfx`、および `Recorded` のいずれであっても `(InputSourceKind::LoopAudio, true)` を返す。
その後 `edit::add_file_audio_input` で新規 `InputDevice` と対応する `GraphNodeKind::Input` ノードを追加し（[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L283-L306)）、`self.apply_structural_config(next)?`（[bridge/mod.rs](../../crates/voxid-gui/src/bridge/mod.rs#L927-L1044)）を呼び出す。

ここで、`apply_structural_config` と `bridge.commit`、および `auto_play` については次の実挙動を確認した。
第 1 に、`apply_structural_config` は内部で `self.save_config_and_record(&norm)?` を即時実行し（[bridge/mod.rs](../../crates/voxid-gui/src/bridge/mod.rs#L951-L953)）、`stream_preserving_swap == true`（`requires_stream_rebuild == false`）の分岐では `self.pending_save = false` のみを設定して返り（`:977`）、`requires_stream_rebuild == true` の分岐では `self.pending_save = false` に加えて `self.last_dirty_at = None` を設定する（`:1038-1042`）。
これに対し、`VoxidApp::undo_config` および `redo_config`（[crates/voxid-gui/src/app/actions.rs](../../crates/voxid-gui/src/app/actions.rs#L239-L280)）は `bridge.commit`（[bridge/mod.rs](../../crates/voxid-gui/src/bridge/mod.rs#L819-L925)）を呼び出し、`mark_dirty()` により `pending_save = true` のデバウンス保存を予約する。
ただし、`undo_config` および `redo_config` の末尾で呼ばれる `project_desired_config_into_state()`（[crates/voxid-gui/src/app/channels.rs](../../crates/voxid-gui/src/app/channels.rs#L1047-L1058)）は現在 `bgm_selected_track_id` と `file_loop_playing` を更新せず、削除済み ID が残ると `bgm_play` 内の `ensure_loop_audio_track_enabled`（[bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L419-L429, L448-L450)）が失敗する。
第 2 に、`VoxidApp::add_asset_to_input`（[driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1884-L1916)）は `sync_desired_from_bridge()` のみを呼び `undo_stack` へ積まない一方、ノードエディタへのドロップ `drop_asset_on_node_editor`（[node_editor/interaction.rs](../../crates/voxid-gui/src/node_editor/interaction.rs#L1236-L1285)）は事前に `prev = self.desired_config.clone()` を控え、成功後に `self.push_config_undo(prev)` を実行している。
第 3 に、`resolve_drop_source_kind(..., Some(true))` は `auto_play = true` を返すため、`add_file_audio_input_from_asset`（[bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L235, L243)）で `AudioFileSourceConfig.auto_play` が `true` のまま保存されると、`apply_structural_config` や `commit_config_on_runtime`（[runtime.rs](../../crates/voxid/src/engine/runtime.rs#L1455)）から呼ばれる `load_file_sources`（[runtime.rs](../../crates/voxid/src/engine/runtime.rs#L494-L535)）が全有効 `LoopAudio` 入力へ `LoadFileClip { auto_play: file_cfg.auto_play }` を送信し、2 曲目追加や `undo_config` 等の構造変更のたびに停止済みの既存トラックまで再再生される。
なお、既存の `StateAction::SetInputAudioFile`（[state_actions.rs](../../crates/voxid-gui/src/state_actions.rs#L66-L69, L378-L393)）は [degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L336) での欠損ファイル差し替え専用である。

### 3. SE キューカード、キューピル、および `add_se_button_from_asset` の挙動

[crates/voxid-gui/src/app/views/bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L745-L1280) の `render_se_queues_card` は、`Self::deck_card_container("se-queues-card")`（`:865`）を最外殻とし、その内部に `se-queues-header`（`:778`）、`se-queues-status-row`（`:880`）、`se-pads-toolbar`（`:1092`）、および状態に応じた空状態（`se-deck-empty-no-queue`、`:1120` / `se-deck-empty-no-pads`、`:1151` / `se-deck-empty-no-matches`、`:1179`）または `se-pad-list`（`:1207`）を含む。
`se-queues-status-row` 内には、各キューに対して `se-queue-pill-{qid}`（`:904-905`、`.debug_selector` あり）が描画され、`q_enabled = self.is_se_queue_enabled(&q.queue_id)`（`:891`）が偽の無効キューであってもピル自体は表示される。

SE パッドの登録を担う `VoxidApp::add_asset_as_se_button`（[driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1919-L1935)）は、`self.se_selected_queue_id.clone()` を `preferred` として `bridge.add_se_button_from_asset(entry, preferred.as_deref())` を呼び出し、成功時に `sync_desired_from_bridge()`、`self.se_panel_collapsed = false`、`self.persist_ui_layout()`、および `self.last_error = None` を実行し、失敗時は `self.last_error = Some(err.to_string())` を設定する。
`GuiEngineBridge::add_se_button_from_asset`（[bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L290-L346)）は、事前デコード（`:297`）で 0 フレームや不正ファイルを拒否した後、優先キュー `preferred_queue_id` が `self.config.se_queues` に存在し、かつ `self.config.is_se_queue_input_enabled(qid)` が真のときのみそのキューを選択する（`:301-305`）。
もし `preferred_queue_id` が `None`、未存在、または無効な `SeQueue` であった場合、同関数は他の有効な `SeQueue`（`:306-312`）、未接続の `SeQueue` の有効化（`:313-321`）、新規 `se-queue-N` 作成（`:322-327`）の順に自動フォールバックし、最後に `self.apply_structural_config(next)?`（`:344`）で反映および保存する。

### 4. `gpui 0.3.0` における `on_drop`、伝搬停止、およびテスト上の検証制約

依存中の `gpui-0.3.0` のイベント配送を調査し、入れ子のドロップハンドラとテスト挙動を確認した。
描画時に `Div`（`gpui-0.3.0/src/elements/div.rs:3024-3055`）は親要素から子要素の順で `MouseUpEvent` リスナを `rendered_frame.mouse_listeners` へ登録し、`Window::dispatch_mouse_event`（`gpui-0.3.0/src/window.rs:6976-6984`）のバブルフェーズは `mouse_listeners.iter_mut().rev()` で逆順、すなわち子要素から親要素の順に実行し、`!cx.propagate_event` で走査を打ち切る。
さらに `div.rs:3035-3049` は、ホバー中の要素で型 `T` が一致すると `cx.active_drag.take()` でドラッグ状態を消費し、コールバック呼び出し後に `window.refresh()` と `cx.stop_propagation()` を自動実行する。
そのため、`se-queue-pill-{qid}`（子）と `se-queues-card`（親）の双方に `.on_drop::<DraggedAsset>` を付けた場合、`se-queue-pill-{qid}` 上のドロップは子リスナが先に発火して親の二重発火を防ぐ（明示的に `cx.stop_propagation()` を併記しても無害かつ意図を明確化できる）。

また、`#[gpui::test]` の `VisualTestContext` で D&D を発火する条件として、`div.rs:51, 3077-3135` は左 `MouseDown` 後の `MouseMove` 移動量が `DRAG_THRESHOLD`（`2.0` px）を超えたときに `cx.active_drag` を生成し、`hitbox.is_hovered(window)`（`gpui-0.3.0/src/window.rs:800-809`）は最終入力がキーボードでなく、かつ直近の `window.mouse_position()` がヒットボックス内にあるかで判定する。
したがって、`asset-row-{id}` の左側ラベル領域（子ボタンに重ならない位置）で `simulate_mouse_down` し、2 px 超移動した `simulate_mouse_move` で `active_drag` を開始してターゲット上へ移動し、`simulate_mouse_up` を送ることで `on_drop` と `drag_over` の結合テストが可能である。

### 5. 単一ポインタ代替導線と情報設計上の制約

[crates/voxid-gui/src/ui/ia.rs](../../crates/voxid-gui/src/ui/ia.rs#L111-L123) は、`UiRegionId::BgmDeckHeader` および `UiRegionId::SeQueuesHeader` の `max_always_visible_controls` をいずれも `2` と定めている。
現在 [bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L620-L687) の `bgm-deck-header` は `bgm-deck-play` と `bgm-more-trigger` の 2 件をすでに占有しており、[L778-L863](../../crates/voxid-gui/src/app/views/bgm_se.rs#L778-L863) の `se-queues-header` も `se-panel-collapse` と `se-queues-more-trigger` の 2 件をすでに占有しているため、両ヘッダには常時表示ボタンを追加できない。

既存の単一ポインタ代替操作としては、SE 側にはアセット行の `asset-add-se-{id}`（`+ SE`、[assets_sidebar.rs](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L578-L598)、`Sfx | Recorded` 向け）および `OneShotAudio` インスペクタの `insp-add-to-se-pad`（[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L424-L436)）が存在し、選択先キューは `se-q-{qid}` ボタン（[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L989-L1003)）で事前に切り替えられる。
BGM 側には、アセット行の `asset-add-{id}`（`+`、[assets_sidebar.rs](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L599-L616)）が存在し、`Bgm` および `Recorded` カテゴリ（[ADR 0211](0211-recorded-foley-default-loop-playback.md)）ではそのまま `LoopAudio` 入力として BGM デッキへ現れる一方、`Sfx` カテゴリでは `OneShotAudio` 入力として追加された上で自動選択状態（[driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1908)）になるため、直後に表示されるインスペクタの `insp-oneshot-loop`（`Loop` トグル、[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L438-L451)）をクリックして `LoopAudio` へ切り替える経路がすでに存在する。

## 仮置きした設計方針と根拠

指示者からの明確化を待たずに提案を進めるため、調査結果に基づき次の 4 点を仮置きした。

- **BGM デッキドロップ時の `auto_play = false` 専用ブリッジメソッド追加**: 既存の `add_file_audio_input_from_asset` が持つ `resolve_drop_source_kind` 契約（[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md)）と既存テストを壊さずに `AudioFileSourceConfig.auto_play = false` を保存するため、`GuiEngineBridge` の内部共通ヘルパを切り出した上で専用メソッド `add_bgm_track_from_asset` を新設する方針を仮置きした。これにより、`load_file_sources`（[runtime.rs](../../crates/voxid/src/engine/runtime.rs#L494-L535)）が 2 曲目追加や `undo_config` 等の後続構造変更で再走しても `LoadFileClip { auto_play: false }` が送信され、停止済みトラックの無断再発火を防げる。
- **ドロップ時の Undo 履歴記録**: `add_asset_to_input` および `add_asset_as_se_button` の既存呼び出し（サイドバーボタン等）との差異を抑えつつ操作性を揃えるため、デッキへのドロップと `add_asset_as_se_button` 共通経路（または新規 BGM/SE ドロップ専用メソッド）では `drop_asset_on_node_editor` と同様に `prev = self.desired_config.clone()` を記録し、変更があれば `self.push_config_undo(prev)` を積む方針を仮置きした。これにより `undo_config()` 実行時に `bridge.commit` と `mark_dirty()` によるデバウンス保存予約へ整合して戻る。
- **無効 `SeQueue` ピルへのドロップ動作**: 無効な `SeQueue` の `se-queue-pill-{qid}` 上で誤解を招くドロップ強調を出さないよう、`.drag_over::<DraggedAsset>` とピル固有 `.on_drop` は `q_enabled == true` のときのみ付与し、無効ピル上へのドロップは親 `se-queues-card` の `add_asset_as_se_button` へバブルさせて `add_se_button_from_asset` の有効キュー自動フォールバック（[bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L306-L327)）へ委ねる設計を仮置きした。
- **全カテゴリ向け単一ポインタ代替の既存導線活用**: アセット行の操作ボタン密度を増やす `+ BGM` ボタンや `bgm-more-menu` 内フォームを新設せず、BGM への追加代替は `Bgm` および `Recorded` カテゴリなら `asset-add-{id}`（`+`、[ADR 0211](0211-recorded-foley-default-loop-playback.md)）、`Sfx` カテゴリなら `asset-add-{id}` 後のインスペクタ `insp-oneshot-loop` とし、SE への追加代替は既存の `se-q-{qid}` + `asset-add-se-{id}` および `insp-add-to-se-pad` とする方針を仮置きした。

## 実装すること

### 1. ドラッグ元 `asset-row-{id}` への `.debug_selector` 付与

[crates/voxid-gui/src/app/views/assets_sidebar.rs](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L502-L520) の各アセット行 `asset-row-{id}` に `.debug_selector(move || format!("asset-row-{row_dbg}"))` を追加し、`#[gpui::test]` の `VisualTestContext::debug_bounds` からアセット行の描画矩形を取得できるようにする。
ドラッグペイロードには既存の `DraggedAsset { asset_id, name, path, category }` をそのまま使用する。

### 2. BGM デッキ（`bgm-deck-card`）へのドロップ受け入れと選択同期

[crates/voxid-gui/src/bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L225-L252) の `GuiEngineBridge` では、既存の `add_file_audio_input_from_asset` のシグネチャと `resolve_drop_source_kind` 契約を維持したまま、事前デコード、`edit::add_file_audio_input`、および `apply_structural_config` を担う内部ヘルパを切り出し、新たに `pub fn add_bgm_track_from_asset(&mut self, asset: &AudioAssetEntry) -> Result<String, EngineError>` を追加する。
同メソッドは `source_kind = InputSourceKind::LoopAudio` かつ `auto_play = false` を明示指定して `AudioFileSourceConfig` を生成し、`apply_structural_config` を通じて `auto_play: false` のまま `config.toml` へ保存する。

[crates/voxid-gui/src/app/driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1884) 付近の `VoxidApp` には `pub fn add_asset_to_bgm_deck(&mut self, entry: &AudioAssetEntry)` を新設する。
同メソッドは変更前の `let prev = self.desired_config.clone()` を控え、`bridge.add_bgm_track_from_asset(entry)` を呼び出して `Bgm`、`Sfx`、および `Recorded` のいずれのカテゴリでも `auto_play: false` の `InputSourceKind::LoopAudio` 入力を作成する。
追加に成功して `created_id` が返った場合、同メソッドは次の処理を順に実行する。

1. `self.file_loop_playing.insert(created_id.clone(), false)` を記録する（`AudioFileSourceConfig.auto_play == false` で保存済みのため、`load_file_sources` は `LoadFileClip { auto_play: false }` を送り、後追いの `set_loop_playing` 呼び出しを要しない）。
2. `self.sync_desired_from_bridge()` を呼んで `desired_config` と投影状態 `self.state` を同期する。
3. `if prev != self.desired_config { self.push_config_undo(prev); }` で Undo 履歴を 1 ステップ記録する。
4. `self.bgm_selected_track_id = Some(created_id)` を設定し、デッキ上のアクティブ選択状態へ切り替える（`undo_config()` 等で同トラックが削除された場合は第 4 節の `project_desired_config_into_state()` により整合する値へ補正される）。
5. `self.bgm_play()` および `self.bgm_switch_track(...)` は一切呼ばず、`self.bgm_playing` の値を変更しない（停止中なら停止を維持し、他のトラックが再生中なら再生トラックを勝手に切り替えない）。
6. `self.last_error = None` にする。

一方、事前デコードの失敗（破損、未存在、または [ADR 0208](0208-se-pad-removal-empty-clip-guard-and-queue-index-sync.md) の 0 フレーム音声）等により `Err(err)` が返った場合は、`self.last_error = Some(err.to_string())` を設定し、`desired_config`、`bgm_selected_track_id`、`bgm_playing`、および `undo_stack` を変更しない。

描画側では [crates/voxid-gui/src/app/views/bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L732-L742) の `bgm-deck-card` に対して、`is_bgm_deck_enabled()` の真偽を問わず次のスタイルおよびドロップハンドラを付与する。
`drag_over::<DraggedAsset>` では `style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN))` のスタイル関数のみを返し、`.hover(` は使わない。
`on_drop` では `DraggedAsset` から `AudioAssetEntry`（`is_manual: false`）を組み立てて `this.add_asset_to_bgm_deck(&entry)` と `cx.notify()` を実行する。

### 3. SE キューカード（`se-queues-card`）およびキューピル（`se-queue-pill-{qid}`）へのドロップ受け入れ

[crates/voxid-gui/src/app/driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1919-L1935) に `pub fn add_asset_as_se_button_in_queue(&mut self, entry: &AudioAssetEntry, preferred_queue_id: Option<&str>)` を追加し、既存の `add_asset_as_se_button(&mut self, entry: &AudioAssetEntry)` は `let preferred = self.se_selected_queue_id.clone(); self.add_asset_as_se_button_in_queue(entry, preferred.as_deref());` へ委譲する。
`add_asset_as_se_button_in_queue` は変更前の `let prev = self.desired_config.clone()` を控え、`bridge.add_se_button_from_asset(entry, preferred_queue_id)` を呼ぶ。
成功時は `self.sync_desired_from_bridge()`、`self.se_panel_collapsed = false`、`self.persist_ui_layout()`、`if prev != self.desired_config { self.push_config_undo(prev); }`、および `self.last_error = None` を実行し、自動発音（`trigger_se_button`）は行わない。
失敗時は `self.last_error = Some(err.to_string())` を設定し、`desired_config`、`se_panel_collapsed`、および `undo_stack` を変更しない。

描画側の [crates/voxid-gui/src/app/views/bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L865) の `se-queues-card` には、カードの折りたたみ有無やキュー数に関わらず `.drag_over::<DraggedAsset>(|style, _, _, _| style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN)))` と `.on_drop`（`this.add_asset_as_se_button(&entry)` と `cx.notify()`）を付与する。
また、[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L903-L963) の各 `se-queue-pill-{qid}` には、`q_enabled == true` のときに限り次のハンドラを付与し、`.on_drop` 内で `cx.stop_propagation()` の明示呼出し、`AudioAssetEntry`（`is_manual: false`）の構築、`this.add_asset_as_se_button_in_queue(&entry, Some(&qid_drop))`、および `cx.notify()` を実行する。

```rust
.when(q_enabled, |el| {
    let qid_drop = q.queue_id.clone();
    el.drag_over::<DraggedAsset>(|style, _, _, _| {
        style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN))
    })
    .on_drop(cx.listener(move |this, dragged: &DraggedAsset, _, cx| {
        cx.stop_propagation();
        let entry = AudioAssetEntry {
            id: dragged.asset_id.clone(),
            name: dragged.name.clone(),
            path: dragged.path.clone(),
            category: dragged.category,
            is_manual: false,
        };
        this.add_asset_as_se_button_in_queue(&entry, Some(&qid_drop));
        cx.notify();
    }))
})
```
`q_enabled == false` の無効キューピルには `.drag_over` を付けず、ピル上へのドロップは `se-queues-card` 側の `add_asset_as_se_button` へ委譲し、`add_se_button_from_asset` の既存仕様どおり有効キュー、未接続キュー、または新規キューへ安全にフォールバックさせる。

### 4. Undo 履歴記録と永続化および状態投影の整合

BGM デッキおよび SE キューへのドロップは、いずれも `GuiEngineBridge::add_bgm_track_from_asset`（既存の `add_file_audio_input_from_asset` は `ADR 0019` 契約のまま維持）と `add_se_button_from_asset` を通じて `apply_structural_config` による事前デコード検証と `config.toml` 永続化を実行する。
加えて、ドロップ成功時に `prev != self.desired_config` なら `self.push_config_undo(prev)` を積むことで、直後に `undo_config()`（`Cmd/Ctrl+Z`）を実行した際は `bridge.commit(prev)` 経由でデバウンス保存予約（`mark_dirty()`、`pending_save == true`）とロールバックが整合して動作する。

さらに、`undo_config()` と `redo_config()` が呼び出す `VoxidApp::project_desired_config_into_state()`（[crates/voxid-gui/src/app/channels.rs](../../crates/voxid-gui/src/app/channels.rs#L1047-L1058)）へ次の補正を追加し、Undo 後に削除済み ID が残り続けて `bgm_play()` が失敗する不整合を防ぐ。

1. `self.bgm_selected_track_id` が `Some(id)` であっても `self.desired_config.is_loop_audio_input_enabled(id)` が偽のときは、`self.desired_config.bgm_deck.active_track_id` が有効な `LoopAudio` 入力であればその ID へ、それも無ければ `self.desired_config.inputs` 内の先頭の有効な `LoopAudio` 入力の ID へ補正し、有効な `LoopAudio` 入力が 0 件なら `None` とする。
2. `self.file_loop_playing.retain(|id, _| self.desired_config.inputs.iter().any(|d| d.id == *id))` を実行し、`desired_config.inputs` から削除された入力の孤立キーを除去する。

### 5. 単一ポインタ代替（`ADR 0200`）と増築防止（`ADR 0201`）の適合確認

[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節の増築防止チェックに対する確認結果は次のとおりである。

- **(1) 追加要素の `UiTier`**: `bgm-deck-card`、`se-queues-card`、および `se-queue-pill-{qid}` のドロップ受け入れは既存カードの拡張であり、常設ボタンを追加しない。
- **(2) 対象リージョンの常時表示上限**: `UiRegionId::BgmDeckHeader`（上限 `2` 件）および `UiRegionId::SeQueuesHeader`（上限 `2` 件）、ならびに他 6 リージョンへの常時表示ボタン追加は **0 件** である。
- **(3) 単一ポインタ代替導線（[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) 2.5.7）**: SE パッド追加の単一ポインタ代替は既存の `se-q-{qid}` 選択 + `asset-add-se-{id}`（`+ SE`）および `insp-add-to-se-pad` を用い、BGM トラック追加の単一ポインタ代替は `Bgm` および `Recorded` カテゴリ向けの `asset-add-{id}`（`+`、[ADR 0211](0211-recorded-foley-default-loop-playback.md)）と `Sfx` カテゴリ向けの `asset-add-{id}` 後のインスペクタ `insp-oneshot-loop` を用いる。

## 実装しないこと

- OS からの `gpui::ExternalPaths` を `bgm-deck-card` および `se-queues-card` へ直接ドロップして取り込む機能（外部ファイル取り込みは [ADR 0020](0020-external-file-drop-copy-to-assets.md) に従い `Assets` タブの `assets-panel-drop-target` およびカテゴリピルへ統一する）。
- 既存 BGM トラック（`LoopAudio` 入力）のインプレース音声ファイル差し替え（`StateAction::SetInputAudioFile` は [degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L336) での欠損修復専用として維持する）。
- `SymphoniaAudioDecoder::decode_stereo_48khz` の非同期化およびデコード待機中の UI フリーズ解消（[ADR 0210](0210-incremental-file-source-load-and-nonblocking-se-pad-add.md) で切り分け、非ブロック化時は `add_asset_as_se_button_in_queue` に対応する非同期版 `start_add_asset_as_se_button_in_queue` を用いる）。
- `BgmDeckHeader`、`SeQueuesHeader`、およびアセット行 `asset-row-{id}` への新規常時表示ボタン追加。

## 型とデータ構造

新規の構造体および列挙型バリアントは追加せず、既存の `DraggedAsset`（[node_editor/mod.rs](../../crates/voxid-gui/src/node_editor/mod.rs#L111-L116)）および `AudioAssetEntry` を再利用し、`GuiEngineBridge`（[crates/voxid-gui/src/bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs)）および `VoxidApp`（[crates/voxid-gui/src/app/driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs)）へ次の公開メソッドを追加および拡張する。

```rust
// crates/voxid-gui/src/bridge/assets.rs (impl GuiEngineBridge)
impl GuiEngineBridge {
    /// Adds an asset as a `LoopAudio` input with `auto_play = false` for the BGM deck (ADR 0209).
    pub fn add_bgm_track_from_asset(&mut self, asset: &AudioAssetEntry) -> Result<String, EngineError>;
}

// crates/voxid-gui/src/app/driver_assets.rs (impl VoxidApp)
impl VoxidApp {
    /// Adds an asset as a `LoopAudio` input, selects it on the BGM deck without auto-play,
    /// and pushes an undo snapshot on success (ADR 0209).
    pub fn add_asset_to_bgm_deck(&mut self, entry: &AudioAssetEntry);

    /// Registers an asset as an SE pad button targeting `preferred_queue_id` when enabled,
    /// expanding the SE deck without triggering playback and pushing an undo snapshot (ADR 0209).
    pub fn add_asset_as_se_button_in_queue(
        &mut self,
        entry: &AudioAssetEntry,
        preferred_queue_id: Option<&str>,
    );
}
```

## 不変条件

- `I1`: `DraggedAsset`（`Bgm`、`Sfx`、および `Recorded` のいずれのカテゴリでも）が有効音声ファイルとして `bgm-deck-card` にドロップされた場合、既存の `LoopAudio` 入力ファイルを差し替えるのではなく `AudioFileSourceConfig.auto_play == false` の新しい `InputSourceKind::LoopAudio` 入力が 1 件追加され、`bgm_selected_track_id` がその新規 ID に更新され、`bgm_play()` と `bgm_switch_track()` は呼ばれないため `bgm_playing` が変化せず `file_loop_playing` も `false` に保たれ、かつ 2 曲目追加や `undo_config()` 等の後続構造変更で `load_file_sources` が再走しても停止済みトラックが再再生されない。
- `I2`: `DraggedAsset` が `se-queue-pill-{qid}`（有効な `SeQueue`）にドロップされた場合、子要素の `on_drop` と `cx.stop_propagation()` により親 `se-queues-card` の `on_drop` と二重発火せず、`se_buttons` には `queue_id == qid` の SE パッドが **1 件だけ** 追加され、折りたたみ中なら `se_panel_collapsed == false` へ展開され、自動発音は実行されない。
- `I3`: `DraggedAsset` が `se-queues-card`（`se-pad-list`、空状態、および無効な `se-queue-pill-{qid}` 領域を含む）にドロップされた場合、`se_selected_queue_id` が有効なキューを指していれば同キューを、無効、未一致、またはキュー 0 件であれば既存の有効キュー、未接続キュー、または新規 `se-queue-N` を選択して SE パッドを 1 件追加し、自動発音は実行されない。
- `I4`: 未存在、破損、または [ADR 0208](0208-se-pad-removal-empty-clip-guard-and-queue-index-sync.md) の 0 フレーム音声を指す `DraggedAsset` が `bgm-deck-card`、`se-queues-card`、および `se-queue-pill-{qid}` のいずれかにドロップされた場合、設定（`inputs`、`se_queues`、`se_buttons`）、`bgm_selected_track_id`、および `undo_stack` は一切変更されず、`last_error` に `Some(...)` が設定される。
- `I5`: BGM デッキおよび SE キューへの有効ドロップ成功後は `config.toml` に即時反映され、かつ `undo_stack` へ 1 ステップ積まれるため、続く `undo_config()` 実行により追加前の構成へ戻って `bridge.commit` 経由で `pending_save() == true`（デバウンス保存予約）が設定され、さらに `project_desired_config_into_state()` により `desired_config` に存在しない（または無効な）`bgm_selected_track_id` が先頭有効 `LoopAudio` または `None` へ補正されるとともに `file_loop_playing` から削除済み入力の孤立キーが除去される。
- `I6`: `BgmDeckHeader` および `SeQueuesHeader` の常時表示対話要素数はいずれも `2` 件以下（`0` 件増）を維持し、`.hover(` の直接呼び出しは [ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs) の 1 箇所のみを維持する。

境界の入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空状態（`LoopAudio` 0 件）の `bgm-deck-card` へ 1 曲目をドロップし、続けて停止状態または再生中の既存トラックがある状態へ 2 曲目をドロップ | 双方で `auto_play == false` の新規 `LoopAudio` 入力が 1 件追加されて `bgm_selected_track_id` が新規 ID になり、空状態時は `bgm_playing == false`、再生中時は元の再生状態を変えず、構造更新後も既存停止トラックが再再生されない | `I1` |
| 有効な 2 個のキュー `q-a` と `q-b` があり `se_selected_queue_id == Some("q-a")` の状態で、`se-queue-pill-q-b` へ `Sfx` アセットをドロップ | 子リスナのみが発火し、`se_buttons` は 1 件だけ増加してその `queue_id` は `"q-b"` となる | `I2` |
| `se_queues` が空の状態、全 `SeQueue` 無効の状態、および `se-panel-collapse` で折りたたみ中の `se-queues-card` へ `DraggedAsset` をドロップ | 空時と全無効時は新規 `se-queue-N`（未接続 `SeQueue` があればそれ）を自動確保してパッドを 1 件追加し、折りたたみ時は `se_panel_collapsed == false` へ展開する | `I3` |
| 0 フレーム WAV または破損ファイルを指す `DraggedAsset` を `bgm-deck-card` および `se-queues-card` へドロップ | `inputs`、`se_buttons`、`bgm_selected_track_id`、および `undo_stack` は不変で、`last_error` に `"0 frames"` 等を含むエラー文字列が設定される | `I4` |
| 0 件状態からの 1 曲目ドロップ後と、既存有効 `LoopAudio` がある状態からの 2 曲目ドロップ後に、`config.toml` 確認と `undo_config()`、`flush_pending_save()`、および後続 `bgm_play()` を実行 | ドロップ直後に `config.toml` へ追加内容が保存され、`undo_config()` で `desired_config` が元に戻り `pending_save() == true` となり、`file_loop_playing` の孤立キーが除去され、`bgm_selected_track_id` は 1 曲目 Undo 時 `None`、2 曲目 Undo 時先頭有効トラックへ補正されて後続 `bgm_play()` が成功し、`flush_pending_save()` で元に戻る | `I5` |
| 既定画面および `drag_over` 中に `BgmDeckHeader` と `SeQueuesHeader` の対話要素数および `.hover(` 件数を検証 | 両ヘッダとも `2` 件以下を保ち、`drag_over::<DraggedAsset>` はスタイル関数のみで動作して `.hover(` 制約に違反しない | `I6` |

## 受けいれ条件

- `A1`: `#[gpui::test]` の `VisualTestContext` 上で `asset-row-{id}` から `bgm-deck-card` への実 D&D（`MouseDown`、`MouseMove`、`MouseUp`）を実行し、`Bgm`、`Sfx`、および `Recorded` のいずれでも `auto_play == false` の新規 `LoopAudio` 入力が追加されて `bgm_selected_track_id` が更新され、2 曲目追加等の構造更新後も自動再生されないことが確認できる。
- `A2`: `#[gpui::test]` 上で `asset-row-{id}` から `se-queue-pill-{qid}` および `se-queues-card`（空状態および折りたたみ状態を含む）への実 D&D を実行し、ピル上ドロップでは二重追加が起きず対象キュー `qid` にのみ 1 件追加され、カード上ドロップでは選択中キュー優先およびフォールバックと自動展開が動作することが確認できる。
- `A3`: 0 フレーム音声および破損ファイルのドロップが `last_error` を設定して状態を変えないこと、ならびに有効ドロップ後の `undo_config()` が `bridge.commit` によるデバウンス保存予約と復元、`bgm_selected_track_id` 補正後の `bgm_play()` 成功、および `file_loop_playing` 孤立キー除去を行うことが自動テストで確認できる。
- `A4`: `cargo test -p voxid-gui`（[adr0179_control_feedback.rs](../../crates/voxid-gui/tests/adr0179_control_feedback.rs)、[adr0200_focus_accesskit_dragging.rs](../../crates/voxid-gui/tests/adr0200_focus_accesskit_dragging.rs)、[adr0201_ia_density_budgets.rs](../../crates/voxid-gui/tests/adr0201_ia_density_budgets.rs)、[adr0208_gui_se_pad_removal_and_empty_clip.rs](../../crates/voxid-gui/tests/adr0208_gui_se_pad_removal_and_empty_clip.rs)、および新規テストを含む）がスキップなしで全件パスする。

## テスト設計

テストは `crates/voxid-gui/tests/adr0209_gui_asset_drop_bgm_se.rs` を新設し、既存の [adr0208_gui_se_pad_removal_and_empty_clip.rs](../../crates/voxid-gui/tests/adr0208_gui_se_pad_removal_and_empty_clip.rs) および [adr0076_gui_se_queue_and_deck.rs](../../crates/voxid-gui/tests/adr0076_gui_se_queue_and_deck.rs) と同じ `#[gpui::test]` 構成で次のケースを実装する。
`VisualTestContext` での D&D 発火は、`asset-row-{id}` の `debug_bounds` 左端ラベル領域で `simulate_mouse_down` し、2 px 超ずらした座標へ `simulate_mouse_move(..., Some(MouseButton::Left), ...)` を送って `DraggedAsset` を開始し、ターゲットの `debug_bounds` 中央へ移動して `simulate_mouse_up` を送る手順で E2E 検証する。

- `adr0209_i1_i5_a1_a3_drag_drop_asset_to_bgm_deck_adds_loop_without_autoplay_and_supports_undo`: `asset-row-{id}`（`Sfx` および `Bgm`）から `bgm-deck-card` への実 D&D で `auto_play == false` の新規 `LoopAudio` 入力が追加され、`bgm_selected_track_id` が新規 ID になり、`bgm_playing` が変化せず `file_loop_playing.get(&created_id) == Some(&false)` であること、ならびに 2 曲目の D&D 後も既存停止トラックが再再生されないことを検証する。あわせて 1 曲目追加後の `undo_config()` で `bgm_selected_track_id == None` に戻ること、既存有効 `LoopAudio` がある状態で 2 曲目を追加して `undo_config()` すると残存する先頭有効 `LoopAudio` へ補正されて `bgm_play()` が成功すること、`file_loop_playing` から削除済み ID が除去されること、および `pending_save() == true` から `flush_pending_save()` 後に元の構成へ戻ることを検証する（`I1, I5, A1, A3`）。
- `adr0209_i2_a2_drag_drop_asset_to_se_queue_pill_targets_queue_without_double_drop`: 2 つの有効キュー `q-a`（選択中）と `q-b` を持つ構成で、`asset-row-{id}` から `se-queue-pill-q-b` へ実 D&D した際、親 `se-queues-card` との二重発火が起きず `se_buttons` が 1 件のみ増え、その `queue_id` が `"q-b"` であることを検証する（`I2, A2`）。
- `adr0209_i3_i5_a2_a3_drag_drop_asset_to_se_card_expands_falls_back_and_supports_undo`: キュー 0 件状態、全キュー無効状態、および折りたたみ状態（`se_panel_collapsed == true`）の `se-queues-card` へ実 D&D した際、自動展開とキュー解決が行われて 1 件追加され、自動発音されず、`undo_config()` で復元できることを検証する（`I3, I5, A2, A3`）。
- `adr0209_i4_a3_invalid_and_zero_frame_asset_drop_sets_last_error_without_mutation`: 0 フレーム WAV および破損ファイルを指すアセットを `bgm-deck-card` と `se-queues-card` へドロップした際、双方とも状態および `undo_stack` を変更せず `last_error` にエラー文言を設定することを検証する（`I4, A3`）。
- `adr0209_i6_a4_deck_drop_preserves_header_density_and_hover_constraints`: `BgmDeckHeader` および `SeQueuesHeader` の常時可視要素数が上限 `2` 件以下であることを検証する（`I6, A4`）。

## トレードオフ

第 1 に、BGM デッキへのドロップ向けに `GuiEngineBridge::add_bgm_track_from_asset` を新設し、既存の `add_file_audio_input_from_asset` と内部ヘルパを共有して `auto_play = false` を保存する方針を採った。
既存の `add_file_audio_input_from_asset` に引数変更を加えずに [ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) の `resolve_drop_source_kind` 契約と既存テストを保てる一方、`GuiEngineBridge` の公開メソッドが 1 件増える点はトレードオフである。
しかし、`AudioFileSourceConfig.auto_play` を `false` として永続化することで、2 曲目追加や `undo_config` 等の後続構造変更で `load_file_sources` が再走した際や再起動時の再読込でも停止済みトラックが無断で再発火する不具合を根本から防げるため、専用メソッドを分ける利点が上回る。

第 2 に、無効な `SeQueue` の `se-queue-pill-{qid}` にドロップ強調を付けず親の `se-queues-card` へフォールバックさせる仮置き方針は、無効キューへそのまま追加できそうな誤解を防ぎつつ、`add_se_button_from_asset` の既存フォールバック仕様（有効キュー、未接続キュー、または新規キュー作成）と完全に一致する。
一方で、利用者が無効キューを明示的に有効化したい場合は、従来どおりサイドバーまたはノードエディタから対象 `SeQueue` 入力を有効にする操作が要る。

第 3 に、アセット行へ全カテゴリ共通の `+ BGM` ボタンを増設せず、`Bgm` と `Recorded` カテゴリは既存の `+`（[ADR 0211](0211-recorded-foley-default-loop-playback.md)）、`Sfx` カテゴリは `+` 後のインスペクタ `insp-oneshot-loop` で代替する仮置き方針は、アセット行の視認性と横幅密度を保ちながら [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) 2.5.7 を満たせる。
`Sfx` アセットをドロップなしで BGM デッキへ入れる手順が 2 クリックになる点はトレードオフであるが、通常運用で `Bgm` と `Recorded` カテゴリを使う場合は 1 クリックで完結し、運用実績に応じて後からオーバーフローメニュー等へ 1 クリック導線を足すことも妨げない。

## 参考文献

- [ADR 0019: 音声アセット一覧ブラウザとドラッグ＆ドロップによる入力追加およびループ再生統合](0019-audio-asset-browser-and-drag-to-input.md)
- [ADR 0020: 外部アプリケーションからのファイルドロップによるアセットコピー取り込み](0020-external-file-drop-copy-to-assets.md)
- [ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
- [ADR 0076: インプット追加欄へのフォーリーと SE キュー導線および下部 SE デッキの常時表示とパッド生成](0076-input-picker-foley-se-queue-and-deck-visibility.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [ADR 0179: UI コントロールのホバーとアクティブの視覚フィードバック統一](0179-ui-control-hover-and-active-feedback.md)
- [ADR 0200: WCAG 2.2 AA キーボードフォーカス、AccessKit 連携、およびドラッグ代替操作の実装](0200-wcag-focus-accesskit-and-dragging-alternatives.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [ADR 0208: SE パッドの削除導線、0 フレーム SE クリップの拒否と診断、および SE キュー入力インデックスの正規化順統一](0208-se-pad-removal-empty-clip-guard-and-queue-index-sync.md)
- [ADR 0210: ファイルソースの増分ロードキャッシュおよび SE パッド追加の非ブロック化](0210-incremental-file-source-load-and-nonblocking-se-pad-add.md)
- [ADR 0211: Recorded（フォーリー）アセットの入力追加時における既定のループ再生化](0211-recorded-foley-default-loop-playback.md)
