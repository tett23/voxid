# ADR 0208: SE パッドの削除導線、0 フレーム SE クリップの拒否と診断、および SE キュー入力インデックスの正規化順統一

Status: accepted

## 文脈

現在、`voxid` および `voxid-gui` には SE パッド運用と音声デコードに関する 3 つの不備が存在する。
第 1 に、SE パッドの追加導線は存在するが、登録済み SE パッドを UI および設定編集 API から削除する手段が存在しない。
第 2 に、`SymphoniaAudioDecoder::decode_bytes` がリサンプル後の空クリップを拒否しないため、0 フレーム音声が SE パッドへ登録され、無音再生として通り抜ける経路が残っている。
第 3 に、`AudioGraph::from_config` が `se_queue_input_indices` を未正規化 `config.inputs` の添字で解決しているため、入力 ID が辞書順と異なる設定では SE 音声が誤った入力チャンネルへ加算される。

一方、0 フレーム WAV 録音に関する基本ガードは別提案の [ADR 0207](0207-empty-recording-guard-and-test-output-isolation.md) が定義している。
具体的には、[ADR 0207](0207-empty-recording-guard-and-test-output-isolation.md) は録音停止時の `recording_output_path` 非更新、プローブ前 0 フレーム WAV 検出（`is_zero_frame_wav_bytes`）、デコードループ直後の `raw_stereo.is_empty()` 拒否、および波形エディタのエラー通知を定める。
しかし、リサンプル後の最終出力 `resampled.is_empty()` に対する出口検査、および SE パッド登録、読み込み、および再生経路での拒否と診断は未規定のままである。

さらに、GUI へ SE パッド削除操作を追加するにあたっては、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の増築防止ルールと [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) のキーボード代替要件の双方を満たす必要がある。
すなわち、`SeQueuesHeader` の常時表示上限（`2` 件）を増やさずに各パッドから削除でき、かつポインタだけでなくキーボードフォーカスからの削除操作を提供しなければならない。
そのため本 ADR では、SE パッド削除バックエンドと状態遷移、`SePad` 右クリックメニューおよび `Delete`/`Backspace` 導線、0 フレーム SE クリップの最終出口ガードと診断露出、ならびに `se_queue_input_indices` の正規化順統一を一括して定める。

## 調査した事項

`main`（`4049a76`）のソースコード、テスト、および関連 ADR を調査し、以下の事実を確認した。

### 1. SE パッド管理の現状（`edit.rs`、`state_actions.rs`、`bgm_se.rs`、`state.rs`）

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L333-L341) には `add_se_button` のみが実装されており、SE ボタンを削除する関数および対応する `EditError` バリアント（[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L29-L90)）が存在しない。
同様に、[crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs#L16-L75) には `SetSeButtonAudioFile` のみが定義されており、SE パッド削除用の `StateAction` バリアントも `reduce` 分岐も存在しない。

GUI の描画側では、[crates/voxid-gui/src/app/views/bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L1187-L1278) が `se-pad-list` 内に `se-pad-{btn.id}` を描画している。
コンパクトモード（[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L1201-L1221)）は有効時に `small_toggle`（内部の `apply_focus_ring` により `.focusable().tab_stop(true)`）を、無効時に `small_toggle_disabled`（`.tab_stop(false)`）を用いる一方、標準モード（[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L1222-L1275)）は `apply_interactive_feedback` のみを呼び出しており、`.focusable().tab_stop(true)` と `.focus_visible` を持たない。
また、両モードとも左クリックの `trigger_se_button` のみが配線されており、右クリックメニューおよび `Delete`/`Backspace` による削除ハンドラを持たない。

排他メニューと情報設計の制約については、次の構造を確認した。
[crates/voxid-gui/src/app/state.rs](../../crates/voxid-gui/src/app/state.rs#L260-L294) の `ContextMenuState` は `ConfigProfileMenu`、`Channel`、`Node`、`Edge`、`Group`、`Overflow`、`AddNodePalette` の 7 バリアントのみを持ち、[crates/voxid-gui/src/app/overlay_state.rs](../../crates/voxid-gui/src/app/overlay_state.rs#L94-L265) と [crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L897-L942) で排他管理されている。
また、[crates/voxid-gui/src/ui/ia.rs](../../crates/voxid-gui/src/ui/ia.rs#L118-L123) は `UiRegionId::SeQueuesHeader` の `max_always_visible_controls` を `2` 件と定めており、現行の [bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L801-L844) がすでに `se-panel-collapse` と `se-queues-more-trigger` の 2 件を占有している。
なお、[crates/voxid-gui/tests/adr0179_control_feedback.rs](../../crates/voxid-gui/tests/adr0179_control_feedback.rs#L265-L272) は `.hover(` の直接呼び出しが `ui/controls.rs` の `apply_button_feedback`（1 箇所）のみであることを検査しているため、新規コンテキストメニュー項目には `pill_button_danger` などの `ui/controls.rs` ヘルパを用いる必要がある。

### 2. 0 フレーム音声クリップと SE パッド登録および再生経路

[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs#L226-L357) の `SymphoniaAudioDecoder::decode_bytes` は、`:347-351` で `resample_stereo_linear(&raw_stereo, src_rate, SAMPLE_RATE_HZ)` を実行した後、`resampled.is_empty()` を検査せずに `Ok(DecodedAudioClip { sample_rate_hz: SAMPLE_RATE_HZ, frames: Arc::from(resampled) })` を返している。
一方、SE キュー再生側の `SeQueueSlot::fill_block`（[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs#L1129-L1156)）は、`self.active_cursor < frames.len()` が偽になると即座に `self.pop_next()` へ移るため、空クリップがロードされていてもエラーを出さず無音でスキップする。

SE パッド登録経路の [crates/voxid-gui/src/bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L290-L298)（`add_se_button_from_asset`）は、設定変更の前に `SymphoniaAudioDecoder.decode_stereo_48khz(Path::new(&asset.path))?` を呼び出し、失敗時は `VoxidApp::add_asset_as_se_button`（[crates/voxid-gui/src/app/driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1919-L1935)）が `self.last_error` へエラー文言を設定する。
さらに、既存の `config.toml` に不備な SE ボタンが含まれる場合は、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L559-L586) の `AudioEngineRuntime::load_file_sources` が `decoder.decode_stereo_48khz` の `Err` を捕捉し、`self.file_source_faults` へ `FaultedSourceKind::SeButton` として記録する。
また、`VoxidConfig` の構造変更時は [crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs#L378-L386) が `se_buttons` の長さおよび要素の変化を検知して `ReconcilePlan::Structural` を返し、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L1492-L1498) が `reload_config` と `load_file_sources` を再実行する。

### 3. `AudioGraph::from_config` における `se_queue_input_indices` の不整合

[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L378-L458) の `AudioGraph::from_config` は、`:386` で `super::runtime::config_to_snapshot(config)?` を呼び出して `graph.inputs` を生成する。
[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L46-L57) の `config_to_snapshot` は内部で `let norm = config.normalized();` を取り、[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L2594-L2618) の規則に従って `inputs`、`outputs`、`se_queues`、および `se_buttons` を ID 辞書順に並べ替えた添字で `InputId` を割り振る。

しかし、`AudioGraph::from_config` は `let norm = config.normalized();` を `:440` まで計算しておらず、その手前の `:409-428` で未正規化の `config.se_queues` と `config.inputs` を直接参照して `graph.se_queues`、`graph.se_queue_input_indices`、および `graph.se_queue_telemetry` を構築している。
そのため、たとえば `config.toml` で `inputs` が `["mic-z", "se-q-a"]` の順に並んでいる未正規化設定を `AudioGraph::from_config` へ直接渡すと、`graph.inputs` は `norm.inputs` 順（`"se-q-a"` が index `0`、`"mic-z"` が index `1`）となる一方、`se_queue_input_indices[0]` は未正規化 `config.inputs` の index `1` を指す。
結果として、ミキシングループ（[graph.rs](../../crates/voxid/src/engine/graph.rs#L945-L950) および [L1079-L1085](../../crates/voxid/src/engine/graph.rs#L1079-L1085)）が `se_scratch_per_queue[0]` を誤って `"mic-z"`（または範囲外インデックスで無音）へ加算する不具合が生じる。
なお、[graph.rs](../../crates/voxid/src/engine/graph.rs#L434) は `vec![None; config.se_buttons.len().max(256)]` とし、[graph.rs](../../crates/voxid/src/engine/graph.rs#L584) の `from_snapshot` は固定長 `256` を確保しているが、256 個超 `se_clips` のスケーリング再設計は本 ADR の対象外とする。

## 実装すること

### 1. 0 フレーム音声クリップの拒否と診断露出（`ADR 0207` との境界連携）

[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs#L347-L357) の `SymphoniaAudioDecoder::decode_bytes` で、`resampled` を生成した直後かつ `Ok(DecodedAudioClip { ... })` を返す前に `if resampled.is_empty()` を検査する。
`resampled.is_empty()` が真のときは、`EngineError::InvalidConfig("audio file contains 0 frames of audio data".to_string())` を返し、0 フレームの `DecodedAudioClip` を一切返却しない。

ここで、[ADR 0207](0207-empty-recording-guard-and-test-output-isolation.md) との責務境界は次のとおり切り分け、仕様を重複させない。
[ADR 0207](0207-empty-recording-guard-and-test-output-isolation.md) は録音停止時の `recording_output_path` 非更新、プローブ前 0 フレーム WAV 検出（`is_zero_frame_wav_bytes`）、および波形エディタ（`foley_editor.rs`）のエラー通知を規定する。
これに対し本 ADR は、非 WAV コンテナや 0 パケットストリームおよびリサンプル後を含むデコーダ最終出口での `resampled.is_empty()` 絶対拒否（エラー文言は [ADR 0207](0207-empty-recording-guard-and-test-output-isolation.md) `I5` と整合する `"0 frames"` を含み `"end of stream"` を含まない形式に統一）と、SE パッド登録およびエンジン読み込みでの診断露出を規定する。

この最終出口ガードにより、SE パッド登録経路では [crates/voxid-gui/src/bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L297) の `add_se_button_from_asset` が 0 フレーム音声を事前デコード段階で拒否し、`config.se_buttons` への登録を阻止する。
そのエラーは [crates/voxid-gui/src/app/driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1931-L1933)（および `add_oneshot_input_as_se_button` 経由）で `self.last_error` に設定され、UI に診断理由を提示する。
また、すでに設定ファイルに 0 フレーム音声を指す SE ボタンが存在した場合は、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L559-L586) の `load_file_sources` が `Err` を捕捉して `file_source_faults` へ `FaultedSourceKind::SeButton` として記録し、`se_clips` には `None` を保つため `SeQueueSlot::fill_block` は無音スキップで安全に継続する。

### 2. SE パッド削除バックエンドと状態遷移

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L29-L90) の `EditError` に `SeButtonNotFound { id: String }`（`Display` は `"no SE button with id `{id}`"`）を追加し、`add_se_button` の直後に公開関数 `remove_se_button(config: &VoxidConfig, id: &str) -> Result<VoxidConfig, EditError>` を新設する。
`remove_se_button` は `config.se_buttons.iter().any(|b| b.id == id)` が偽なら `Err(EditError::SeButtonNotFound { id: id.to_string() })` を返し、真なら `next.se_buttons.retain(|b| b.id != id)` を実行した上で `validated(next)`（検証および正規化済み）を返す。

続いて、[crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs#L16-L75) の `StateAction` に `RemoveSeButton { id: String }` バリアントを追加し、`reduce`（[state_actions.rs](../../crates/voxid-gui/src/state_actions.rs#L290)）に `StateAction::RemoveSeButton { id } => edit::remove_se_button(current, &id).map_err(map_edit_err)` を実装する。

さらに、[crates/voxid-gui/src/app/views/bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L318-L350) 付近の `VoxidApp` に `pub fn remove_se_button(&mut self, button_id: &str) -> bool` を追加する。
同メソッドは `self.dispatch_with_undo(StateAction::RemoveSeButton { id: button_id.to_string() })` を呼び出し、`true` が返った場合は開いている `ContextMenuState::SePad` が対象 `button_id` を指していれば閉じ、`visible_se_buttons`（[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L500-L507)）の算出条件に合わせてフィルタ後件数 `total` が非コンパクト時（`!self.is_se_compact_mode() && total <= SE_COMPACT_LIST_THRESHOLD`）は `se_page_index = 0`、それ以外は `total_pages = total.div_ceil(SE_PAGE_SIZE).max(1)` として `self.se_page_index.min(total_pages.saturating_sub(1))` へクランプする。
`dispatch_with_undo` 経由で実行されるため、削除操作は `undo_stack` へ 1 ステップ記録されて `Cmd/Ctrl+Z`（`undo_config`）で復元でき、`bridge.commit` により `EngineReconciler::diff`（`se_buttons` 変更による構造更新）と `mark_dirty()`（`SAVE_DEBOUNCE` 5 秒のデバウンス保存予約）が実行され、`flush_pending_save()`（またはデバウンス経過後）で `config.toml` へ永続化される。

### 3. SE パッド削除 UI（`SePad` 右クリックメニューと `Delete`/`Backspace` 代替）

[crates/voxid-gui/src/app/state.rs](../../crates/voxid-gui/src/app/state.rs#L260-L294) の `ContextMenuState` に `SePad { button_id: String, x: f32, y: f32 }` を追加し、[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L325-L331) の `VoxidApp` に `pub(crate) se_pad_context_menu: Option<(String, f32, f32)>` を追加する。
あわせて [crates/voxid-gui/src/app/overlay_state.rs](../../crates/voxid-gui/src/app/overlay_state.rs#L94-L265) の `active_context_menu`、`close_all_context_menus`、`open_context_menu` へ `SePad` 分岐と `open_se_pad_context_menu` ヘルパを追加し、他の全コンテキストメニューとの排他性を保つ。

[crates/voxid-gui/src/app/views/bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L1197-L1276) の各 `se-pad-{btn.id}` 描画では、コンパクトモードと標準モード、ならびに対象キューの有効と無効を問わず、右クリック（`MouseButton::Right` の `.on_mouse_down`）で `cx.stop_propagation()`、`this.root_focus.focus(window, cx)`、および `this.open_se_pad_context_menu(bid_ctx.clone(), x, y)` を呼び出す。
これにより、参照先のキューが無効化された SE パッドであってもコンテキストメニューから削除できる。
[crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L897-L942) のメニュー描画分岐では `ContextMenuState::SePad { button_id, x, y }` に対して `render_se_pad_context_menu` を呼び出し、`ContextMenuFrame::new("se-pad-context-menu", mx, my)`（`window.viewport_size()` に収まるよう座標クランプ）内に `pill_button_danger("ctx-se-pad-remove", "Remove SE Pad")` を配置し、[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) に従い `.role(gpui::Role::MenuItem)` と `.debug_selector(|| "ctx-se-pad-remove".to_string())` を明示付与する（`pill_button_danger` 自体は [ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L666-L671) で `Role::Button` を設定するため）。
同ボタンのクリック時は `this.remove_se_button(&btn_id)` と `this.close_all_context_menus()` を実行する。

キーボード代替導線（[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) 準拠）については、標準モードの有効な `se-pad-{btn.id}`（[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L1262-L1271)）へも `apply_focus_ring(..., true, true)`、`.role(gpui::Role::Button)`、`.accessibility_id(...)`、および `.aria_label(...)` を適用し、コンパクトモード（`small_toggle`）と同じく `Tab` / `Shift+Tab` でフォーカス到達可能にする（無効時は [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) に従い `.tab_stop(false)`）。
そして、フォーカス可能な `se-pad-{btn.id}` 要素自体に `.on_key_down` リスナを付与し、`!this.is_text_input_focused()` かつ `this.active_overlay_kind() == OverlayKind::None` かつ非修飾の `"delete"` または `"backspace"` キーが押された場合に `this.remove_se_button(&bid_key)` を実行して `cx.stop_propagation()` と `cx.notify()` を呼ぶ。
要素自身で `stop_propagation()` するため、`SeSearch` 等への文字入力中や、ノードエディタ側の選択ターゲット削除（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L668-L676)）と競合しない。

### 4. `AudioGraph::from_config` における `se_queue_input_indices` の正規化順統一

[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L386-L445) の `AudioGraph::from_config` で、`let norm = config.normalized();` を `:440` から `se_queues` 構築前（`:409` より前）へ移動する。
その上で、`graph.se_queues`、`graph.se_queue_input_indices`、`graph.se_queue_telemetry`、および `graph.se_clips` の算出には未正規化 `config` ではなく `norm.se_queues`、`norm.inputs`、および `norm.se_buttons` を使用する。

具体的には、`graph.se_queue_input_indices` を次のとおり解決する。
`norm.se_queues.iter().map(|q| norm.inputs.iter().position(|d| d.id == q.id && d.source_kind == InputSourceKind::SeQueue)).collect()` とする。
これにより、未正規化 `VoxidConfig` の `inputs` や `se_queues` が ID 辞書順と異なる順序で記述されていても、`graph.inputs`（`config_to_snapshot` 内の `norm.inputs` 順）と `se_queue_input_indices` の添字系が常に一致し、正しい入力チャンネルへ SE キュー出力が加算される。
なお、256 個を超える `se_clips` の固定サイズ制限や動的スケーリング再設計（`graph.rs:434, 584`）は本 ADR の範囲外とし、現状の `norm.se_buttons.len().max(256)` を維持する。

### 5. `ADR 0201` 増築防止チェックおよび既存 ADR の `superseded` 確認

[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節の増築防止チェック項目に対する確認結果は次のとおりである。

- **(1) 追加要素の `UiTier`**: `Remove SE Pad`（`ctx-se-pad-remove`）は `Studio`（コンテキスト編集操作）に分類する。
- **(2) 対象リージョンの常時表示上限**: `UiRegionId::SeQueuesHeader`（`max_always_visible_controls = 2`）への追加は **0 件** であり、既存の `se-panel-collapse` と `se-queues-more-trigger` の 2 件を維持する。他 7 リージョンの常時表示数も増加しない。
- **(3) 収容先または削減対象**: 各 `se-pad-{id}` の右クリックコンテキストメニュー（`se-pad-context-menu`）へ収容し、キーボード代替としてフォーカス中パッドの `Delete`/`Backspace` 削除を提供する。

既存 ADR のステータス変更要否を確認した結果、[ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md)、[ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md)、[ADR 0086](0086-bottom-deck-two-column-mockup-layout.md)、[ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)、[ADR 0179](0179-ui-control-hover-and-active-feedback.md)、[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md)、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)、および [ADR 0207](0207-empty-recording-guard-and-test-output-isolation.md) のいずれに対しても `superseded` / `superseded-pending` の記録は不要である（いずれも既存契約の維持と非破壊拡張であるため）。

## 実装しないこと

- `se_buttons` を削除した際に、対応する `se_queues` エントリや `InputSourceKind::SeQueue` 入力チャンネルを自動削除する処理（他パッドや後続追加のため保持する）。
- SE パッド削除時の確認モーダル（`ConsentPromptState`）表示（`Undo` 可能な単一アクションとして即時削除し、`Cmd/Ctrl+Z` で復元できる方針とする）。
- `se_clips` の 256 個上限や固定スロット設計（[graph.rs:434](../../crates/voxid/src/engine/graph.rs#L434) および [L584](../../crates/voxid/src/engine/graph.rs#L584)）の拡張および再設計。
- `AudioGraph::from_config` の `bgm_track_input_indices`（[graph.rs](../../crates/voxid/src/engine/graph.rs#L395-L401)）や `AudioGraph::from_snapshot` の見直し（別課題として扱う）。
- [ADR 0207](0207-empty-recording-guard-and-test-output-isolation.md) が所管する 0 フレーム WAV 録音の `recording_output_path` 非更新、`is_zero_frame_wav_bytes` 実装、および `foley_editor.rs` 通知文言の変更。
- `WavFileDecoder::decode_bytes`（[file_source.rs](../../crates/voxid/src/file_source.rs#L125-L177)）の 0 フレーム WAV 許容仕様の変更（[ADR 0026](0026-audio-recording-and-output-directory.md) `I4` 維持）。

## 型とデータ構造

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs)、[crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs)、および [crates/voxid-gui/src/app/state.rs](../../crates/voxid-gui/src/app/state.rs) に次のバリアントと関数を追加する。

```rust
// crates/voxid/src/edit.rs
pub enum EditError {
    // 既存バリアントは維持する
    SeButtonNotFound { id: String },
}

pub fn remove_se_button(config: &VoxidConfig, id: &str) -> Result<VoxidConfig, EditError>;

// crates/voxid-gui/src/state_actions.rs
pub enum StateAction {
    // 既存バリアントは維持する
    RemoveSeButton { id: String },
}

// crates/voxid-gui/src/app/state.rs
pub enum ContextMenuState {
    // 既存バリアントは維持する
    SePad {
        button_id: String,
        x: f32,
        y: f32,
    },
}
```

## 不変条件

- `I1`: `SymphoniaAudioDecoder::decode_bytes`（および `decode_stereo_48khz`）は、デコードおよびリサンプル後の `resampled` が空（`resampled.is_empty()`）となる任意の入力に対して `Ok` を返さず、`"0 frames"` を含む `Err(EngineError::InvalidConfig(...))` を返す。
- `I2`: `GuiEngineBridge::add_se_button_from_asset` に 0 フレーム音声アセットを渡した場合、`config.se_buttons` は変更されず `Err` を返し、`VoxidApp::add_asset_as_se_button` は `last_error` にエラー文字列を設定する。また、既存設定上の 0 フレーム SE パッドが `AudioEngineRuntime::load_file_sources` を通過したときは、`file_source_faults` へ `FaultedSourceKind::SeButton` として記録され、`SeQueueSlot::fill_block` はパニックせず無音スキップする。
- `I3`: `edit::remove_se_button(config, id)` は、`id` が `config.se_buttons` に存在するとき当該ボタンのみを除去し `se_queues` と `inputs` を保持した検証および正規化済み `Ok(next)` を返し、存在しないときは `Err(EditError::SeButtonNotFound { id })` を返す。
- `I4`: `StateAction::RemoveSeButton { id }` および `VoxidApp::remove_se_button` は `dispatch_with_undo` と `bridge.commit` により `desired_config.se_buttons` から対象ボタンを削除して `mark_dirty()`（`SAVE_DEBOUNCE` 5 秒、`pending_save() == true`）でデバウンス保存を予約し、`flush_pending_save()`（またはデバウンス経過後）で `config.toml` へ永続化し、続く `undo_config()` により削除前の `se_buttons` を復元する。
- `I5`: `SeQueuesHeader` の常時表示対話要素数は `2` 件以下（`0` 件増）を維持し、任意の `se-pad-{id}` の右クリックメニュー（`ContextMenuState::SePad` / `se-pad-context-menu` / `ctx-se-pad-remove`）およびフォーカス中の有効 `se-pad-{id}` 上での非修飾 `Delete`/`Backspace` 押下（テキスト入力非フォーカスかつモーダル非表示時）により対象パッドのみが削除される。
- `I6`: `AudioGraph::from_config` は `norm = config.normalized()` の `norm.se_queues` および `norm.inputs` の位置を用いて `se_queue_input_indices` を解決するため、ID 辞書順と異なる `config.inputs` を持つ未正規化 `VoxidConfig` であっても、各 `se_queue_input_indices[q]` が `graph.inputs` 上の正しい `SeQueue` 入力インデックスと一致する。

境界の入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| デコード後またはリサンプル後に `resampled.is_empty()` となる 0 フレーム音声を `SymphoniaAudioDecoder::decode_bytes`、`add_se_button_from_asset`、および `load_file_sources` へ渡す | デコーダと `add_se_button_from_asset` は `"0 frames"` を含む `Err` を返して `se_buttons` へ追加せず、`VoxidApp` は `last_error` を設定し、`load_file_sources` は `FaultedSourceKind::SeButton` を記録する | `I1, I2` |
| 最小有音（1 フレーム）の有効音声を `SymphoniaAudioDecoder::decode_bytes` および `add_se_button_from_asset` へ渡す | `Ok(DecodedAudioClip)`（`frames.len() >= 1`）を返し、SE パッドとして登録およびキュー再生できる | `I1, I2` |
| 空 `DecodedAudioClip` または `None` が `clip_table` にある状態で `SeQueueSlot::fill_block` を呼ぶ | パニックせず無音出力または次アイテムへスキップし、オーディオコールバックを停止させない | `I2` |
| `se_buttons` に 1 件以上ある構成で実在 `id` に対し `edit::remove_se_button` / `VoxidApp::remove_se_button` を実行し、`flush_pending_save()` 後に続けて `undo_config()` を呼ぶ | 対象ボタンのみ除去されて `se_queues` と `SeQueue` 入力は保持され、`mark_dirty()`（`pending_save() == true`）後の `flush_pending_save()` で `config.toml` へ永続化され、`undo_config()` で元のボタンが復元される | `I3, I4` |
| `se_buttons` が空、または未存在 `id` で `edit::remove_se_button` / `reduce(StateAction::RemoveSeButton)` / `VoxidApp::remove_se_button` を呼ぶ | `edit::remove_se_button` は `Err(EditError::SeButtonNotFound)`、`reduce` は `Err(EngineError::InvalidConfig)` を返し、`VoxidApp::remove_se_button` は `false` を返して `last_error` を設定し、`desired_config` と `undo_stack`（Undo 履歴）を変更しない | `I3, I4` |
| 有効および無効の各 `se-pad-{id}` の右クリックから `ctx-se-pad-remove` をクリック、またはフォーカス中の `se-pad-{id}` で `Delete`/`Backspace` を押下（対照として `SeSearch` フォーカス中の `Backspace` も入力） | 右クリックおよびパッドフォーカス時の `Delete`/`Backspace` は対象パッドを削除し、`SeSearch` フォーカス中の `Backspace` はパッドを削除せず検索文字のみ消し、`SeQueuesHeader` 常時要素は `2` 件以下を保つ | `I5` |
| `inputs` が `["mic-z", "se-q-a"]` の未正規化順で並ぶ `VoxidConfig` から `AudioGraph::from_config` を構築し、`"se-q-a"` へ SE クリップをエンキューしてブロック処理する | `se_queue_input_indices[0] == Some(0)`（`norm.inputs` の `"se-q-a"`）となり、SE 出力が `"mic-z"`（index 1）ではなく `"se-q-a"`（index 0）に加算される | `I6` |

## 受けいれ条件

- `A1`: `SymphoniaAudioDecoder::decode_bytes` が `resampled.is_empty()` を `"0 frames"` を含む `EngineError::InvalidConfig` で拒否し、0 フレーム音声での `GuiEngineBridge::add_se_button_from_asset` 拒否、`VoxidApp::last_error` 設定、ならびに `AudioEngineRuntime::load_file_sources` の `FaultedSourceKind::SeButton` 診断記録および `SeQueueSlot::fill_block` の安全スキップが自動テストで検証される。
- `A2`: `edit::remove_se_button`、`StateAction::RemoveSeButton`、および `VoxidApp::remove_se_button` による SE パッド削除、未存在 ID のエラー、関連 `se_queues` 保持、`undo_config()` による復元、ならびに `bridge.commit` による `mark_dirty()` 予約と `flush_pending_save()` 後の `config.toml` 永続化が自動テストで検証される。
- `A3`: GUI 結合テストで、`SeQueuesHeader` 常時対話要素数が `2` 件以下であること、有効と無効双方の `se-pad-{id}` の右クリックメニュー（`se-pad-context-menu` / `ctx-se-pad-remove`）による削除、標準およびコンパクトモードでフォーカス中 `se-pad-{id}` への `Delete`/`Backspace` による削除、ならびに `SeSearch` フォーカス中の誤削除防止が検証される。
- `A4`: ID 辞書順と異なる未正規化 `VoxidConfig` から構築した `AudioGraph` で、`se_queue_input_indices` が `norm.inputs` の添字と一致し、SE 再生出力が正しい `SeQueue` 入力チャンネルへ加算されることが自動テストで検証される。
- `A5`: `cargo test -p voxid` および `cargo test -p voxid-gui`（[adr0041_gui_bgm_se_deck.rs](../../crates/voxid-gui/tests/adr0041_gui_bgm_se_deck.rs)、[adr0076_gui_se_queue_and_deck.rs](../../crates/voxid-gui/tests/adr0076_gui_se_queue_and_deck.rs)、[adr0178_overlay_and_focus.rs](../../crates/voxid-gui/tests/adr0178_overlay_and_focus.rs)、[adr0179_control_feedback.rs](../../crates/voxid-gui/tests/adr0179_control_feedback.rs)、[adr0200_focus_accesskit_dragging.rs](../../crates/voxid-gui/tests/adr0200_focus_accesskit_dragging.rs)、[adr0201_ia_density_budgets.rs](../../crates/voxid-gui/tests/adr0201_ia_density_budgets.rs) を含む）がスキップなしで全件パスする。

## テスト設計

テスト名は本リポジトリの規約に従い、`adr0208_i<番号>_...` および `adr0208_a<番号>_...` の形式で実装する。

- `crates/voxid/tests/adr0208_se_removal_clip_guard_and_queue_index.rs`（新規結合テスト）:
  - `adr0208_i1_i2_a1_symphonia_rejects_empty_resampled_clip_and_faults_se_load`: 0 フレーム入力に対する `SymphoniaAudioDecoder::decode_bytes` の `Err`（`"0 frames"` を含み `"end of stream"` を含まない）、1 フレーム有効クリップの `Ok`、0 フレーム SE ボタンを含む構成での `AudioEngineRuntime::load_file_sources` の `FaultedSourceKind::SeButton` 記録、ならびに空クリップに対する `SeQueueSlot::fill_block` の無音スキップを検証する（`I1`, `I2`, `A1`）。
  - `adr0208_i3_a2_edit_remove_se_button_removes_target_and_rejects_missing`: `edit::remove_se_button` による対象ボタン削除と `se_queues` / `inputs` 保持、および未存在 ID に対する `EditError::SeButtonNotFound` 返却を検証する（`I3`, `A2`）。
  - `adr0208_i6_a4_audio_graph_resolves_se_queue_input_indices_in_normalized_order`: `inputs = ["mic-z", "se-q-a"]` の未正規化 `VoxidConfig` から `AudioGraph::from_config` を構築し、`se_queue_input_indices()` が `vec![Some(0)]` であること、および非ゼロ SE クリップのエンキュー時に出力が `"mic-z"`（index 1）ではなく `"se-q-a"`（index 0）側へ加算されることを検証する（`I6`, `A4`）。
- `crates/voxid-gui/tests/adr0208_gui_se_pad_removal_and_empty_clip.rs`（新規 GUI 結合テスト）:
  - `adr0208_i2_a1_bridge_rejects_zero_frame_se_asset_and_sets_last_error`: 0 フレーム音声ファイルでの `bridge.add_se_button_from_asset` 拒否と `VoxidApp::add_asset_as_se_button` 後の `last_error` 設定および `se_buttons` 非増加を検証する（`I2`, `A1`）。
  - `adr0208_i4_a2_remove_se_button_action_supports_undo_and_persistence`: `VoxidApp::remove_se_button` による削除と `pending_save() == true` の確認、`flush_pending_save()` 実行後の一時ディレクトリ `config.toml` 再読込での永続化確認、および `undo_config()` による復元の双方を検証する（`I4`, `A2`）。
  - `adr0208_i5_a3_se_pad_context_menu_and_keyboard_delete_preserve_header_budget`: `#[gpui::test]` 上で `se-queues-header` の常時対話要素が 2 件以下であること、有効と無効双方の `se-pad-{id}` 右クリックで `se-pad-context-menu` が開き `ctx-se-pad-remove` クリックで削除されること、標準およびコンパクトモードで `Tab` フォーカスした `se-pad-{id}` への `Delete`/`Backspace` で削除されること、ならびに `SeSearch` フォーカス時の `Backspace` で誤削除されないことを検証する（`I5`, `A3`）。
- `crates/voxid-gui/tests/adr0178_overlay_and_focus.rs`（既存テスト拡張、`A5`）:
  - 排他 `ContextMenuState` 列挙テスト（`:154-184`）へ `ContextMenuState::SePad` を追加し、他メニューとの排他性を検証する。

## トレードオフ

SE パッドの削除導線を `SeQueuesHeader` や各パッド上の常設 `×` ボタンではなく、`se-pad-{id}` の右クリックコンテキストメニューとフォーカス中パッドの `Delete`/`Backspace` へ限定する方針は、視覚的な削除ボタンが常に見えない点では発見性がやや下がる。
しかし、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の `SeQueuesHeader` 上限（`2` 件）を順守できるだけでなく、配信中に多数の SE パッドを誤クリックして削除してしまう事故を防ぎつつ、[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) が求めるキーボードのみの削除手段を両立できる利点が大きい。

また、削除時に確認モーダルを挟まず `dispatch_with_undo` による即時削除と `Cmd/Ctrl+Z` の Undo 復元を採用する点についても、1 クリック削除の軽快さと誤削除からの即座の回復を両立できる。
同様に、0 フレーム音声クリップの最終出口ガードを `WavFileDecoder` ではなく `SymphoniaAudioDecoder::decode_bytes` の `resampled.is_empty()` へ置くことで、[ADR 0026](0026-audio-recording-and-output-directory.md) `I4` と [ADR 0207](0207-empty-recording-guard-and-test-output-isolation.md) の 44 バイト空 WAV 読込契約を一切壊さずに全フォーマットの 0 フレーム SE クリップを防げる。

## 参考文献

- [ADR 0026: 録音パイプラインと保存先ディレクトリ設定および管理 UI](0026-audio-recording-and-output-directory.md)
- [ADR 0041: BGM デッキ、SE キュー、および Stream Deck ローカル制御](0041-bgm-deck-se-queues-and-stream-deck-control.md)
- [ADR 0076: 入力ピッカー・Foley 操作・SE キュー常設導線の可視性改善](0076-input-picker-foley-se-queue-and-deck-visibility.md)
- [ADR 0086: 下部 BGM/SE デッキのモック準拠左右 2 カラムカードレイアウト](0086-bottom-deck-two-column-mockup-layout.md)
- [ADR 0178: GUI アーキテクチャ統合と UI コンポーネントカタログ](0178-gui-architecture-and-ui-component-catalog.md)
- [ADR 0179: UI コントロールのホバー・アクティブフィードバック統一](0179-ui-control-hover-and-active-feedback.md)
- [ADR 0200: WCAG 2.2 AA キーボードフォーカス、AccessKit 連携、およびドラッグ代替操作の実装](0200-wcag-focus-accesskit-and-dragging-alternatives.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [ADR 0207: 0 フレーム録音 WAV の UI 非露出・明示エラー化、および統合テストの `~/Downloads` 汚染防止](0207-empty-recording-guard-and-test-output-isolation.md)
