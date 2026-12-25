# ADR 0213: フォーリーループの BGM デッキからの分離と同時再生専用 UI（Foley Loops）

Status: superseded {"changes":[{"part":"実装すること / 4.2（foley-loops-card の無条件 .overflow_y_scroll() および deck-left-stacked-col の .h_full()）","by":["docs/adr/0219-bottom-deck-card-scroll-and-overflow-clipping.md"],"kind":"replace"},{"part":"フォーリーループを role = Foley の LoopAudio 入力として表すこと（実装すること / 1.〜3.）と insp-loop-role、I1〜I5、A1、A2 のうち LoopAudio の入力に依る部分","by":["docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md"],"kind":"replace"},{"part":"実装すること / 4. (foley-loops-header の状態テキスト。0 件なら \"STOPPED\")","by":["docs/adr/0238-gui-reflects-daemon-playback-state.md"],"kind":"replace"},{"part":"デーモンがフォーリーループの再生位置とループを持つこと","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 でプレーヤーへ移す。"}],"depends":["docs/adr/0019-audio-asset-browser-and-drag-to-input.md","docs/adr/0041-bgm-deck-se-queues-and-stream-deck-control.md","docs/adr/0058-disable-bgm-se-when-no-matching-input.md","docs/adr/0086-bottom-deck-two-column-mockup-layout.md","docs/adr/0179-ui-control-hover-and-active-feedback.md","docs/adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md","docs/adr/0200-wcag-focus-accesskit-and-dragging-alternatives.md","docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md","docs/adr/0209-asset-drag-drop-to-bgm-and-se-decks.md","docs/adr/0211-recorded-foley-default-loop-playback.md","docs/adr/0212-restore-bgm-deck-transition-controls.md"]}

## 文脈

[ADR 0211](0211-recorded-foley-default-loop-playback.md) により、アセット一覧の `Recorded`（フォーリー）音声を入力チャンネルへ追加する際の既定種別は `InputSourceKind::LoopAudio`（`auto_play = true`）になった。
しかし、現行の `voxid` および `voxid-gui` はすべての `LoopAudio` 入力を一律に BGM デッキのトラック候補として扱っている。

この一元化には 2 つの運用上の問題がある。
第 1 に、BGM デッキ（`BgmDeckProcessor`）はアクティブトラック 1 本だけを排他再生（またはクロスフェード遷移）する設計であるため、環境音や足音などのフォーリーを 2 つ以上同時にループ再生する運用と相容れない。
第 2 に、フォーリー用の `LoopAudio` 入力が BGM デッキのトラック一覧（`bgm-track-*`）や有効判定（`is_bgm_deck_enabled`）に混入するため、BGM の切替や停止の操作対象とフォーリーの並列再生管理が混線する。

したがって本 ADR では、`AudioFileSourceConfig` に最小かつ後方互換なロール識別子 `LoopAudioRole`（`Bgm` | `Foley`）を導入し、音声エンジンと BGM フィルタから `Foley` を完全に分離した上で、複数トラックを同時に ON/OFF できる専用カード `foley-loops-card`（`Foley Loops`）を画面下部デッキへ追加する設計を定める。

## 調査した事項

`main`（コミット `3a8314a`）の実コードと既存 ADR（`0019`、`0041`、`0058`、`0086`、`0201`、`0209`、`0211`）、ならびに `.worktrees/adr-proposals` に起案中の [ADR 0212](0212-restore-bgm-deck-transition-controls.md) を調査し、以下の事実を確認した。

### 1. 設定データモデルと `LoopAudio` 参照範囲

`crates/voxid/src/config.rs` の `InputSourceKind`（1601〜1610 行目）は `Virtual`、`PhysicalDevice`、`Application`、`SystemAudio`、`LoopAudio`、`OneShotAudio`、`SeQueue` の 7 バリアントを持ち、`AudioFileSourceConfig`（1613〜1618 行目）は `path: String` と `auto_play: bool` の 2 フィールドのみを保持している。
`VoxidConfig::has_enabled_loop_audio_input`（3333〜3337 行目）と `VoxidConfig::is_loop_audio_input_enabled`（3341〜3345 行目）は、`d.source_kind == InputSourceKind::LoopAudio` かつ `d.enabled` の入力有無で BGM デッキ有効性とトラック有効性を判定している。

全クレートで `InputSourceKind::LoopAudio` および `AudioFileSourceConfig` の利用箇所を検索した結果、以下の点を確認した。

- `crates/voxid/src/io.rs`（149、1554 行目）、`crates/voxid/src/catalog.rs`（46 行目）、`crates/voxid/src/driver/mod.rs`（702 行目）、および `crates/voxid/src/config.rs`（3962 行目の空パス検証）は、`LoopAudio` と `OneShotAudio` をファイル音源として扱うだけでロールを区別しない。
- 一方、`AudioFileSourceConfig { path, auto_play }` の構造体リテラルは `crates/voxid/src/edit.rs`（294 行目）、`crates/voxid-gui/src/state_actions.rs`（386 行目）、および統合テスト 17 ファイル（28 箇所）の計 19 ファイル 30 箇所で直接構築されている。

### 2. 音声エンジンの二重再生経路と BGM デッキ分離点

`crates/voxid/src/engine/runtime.rs` の `build_runtime_index_maps`（1520〜1526 行目）と `crates/voxid/src/engine/graph.rs` の `AudioGraph::from_config`（395〜405 行目）は、いずれも `d.source_kind == InputSourceKind::LoopAudio` の全入力を `bgm_track_index_map` と `bgm_track_input_indices` へ順番に収集している。
そのため、すべての `LoopAudio` 入力に対して `BgmDeckProcessor` のスロットが割り当てられ、`ensure_bgm_deck_enabled`（`runtime.rs:1556-1563`）、`bgm_play`（`runtime.rs:1584-1621`）、`bgm_switch`（`runtime.rs:1641-1664`）、および `crates/voxid-cli/src/main.rs`（529〜615 行目）の対象に含まれる。

特に重要である点は、`load_file_sources_with_options`（`crates/voxid/src/engine/runtime.rs:640-814`）と `AudioGraph::process_block`（`crates/voxid/src/engine/graph.rs:849-1130`）のクリップ配送とミックスの仕組みである。

- `runtime.rs:754-784` は、`input.source_kind == InputSourceKind::LoopAudio` に対して `self.bgm_track_index(&input.id)` が `Some(track_idx)` を返すと `EngineCommand::BgmLoadClip` を送信し、**続けて同じクリップを** `EngineCommand::LoadFileClip { id: input_id, mode: FilePlaybackMode::Loop, clip, auto_play: file_cfg.auto_play }` でも送信している。
- `graph.rs:913-943`（コンパイル済みグラフ経路）および `graph.rs:1055-1076`（非コンパイル経路）では、各入力 `i` について `self.file_slots[i]` が `clip.is_some()` かつ再生中なら `file_scratch` を加算し、**さらに同じループ内で** `bgm_active && bgm_target_input == Some(i)` が真であれば `bgm_scratch` も同じ入力 `i` へ加算する。
- この構造により、`Bgm` 用 `LoopAudio` で `file_slots[i]`（`auto_play = true` または `SetLoopPlaying`）と `bgm_deck`（`BgmPlay`）の両方が同時に再生状態になると二重発音が生じる。
- 一方で、既存テスト `crates/voxid/tests/adr0015_audio_io_and_sources.rs:325`、`crates/voxid-gui/tests/adr0015_file_sources.rs:78-79`、および `crates/voxid-gui/tests/adr0019_gui_asset_browser.rs:135-136` は `Bgm` カテゴリの `LoopAudio` 入力に対して `set_loop_playing`（`EngineCommand::SetLoopPlaying` による `file_slots` 制御）を直接検証しており、サイドバー行の `ch-play-{cid}`（`crates/voxid-gui/src/app/views/sidebar.rs:1034-1053`）およびインスペクタの `insp-loop-play`（`crates/voxid-gui/src/app/views/inspector.rs:336-371`）も同じ `toggle_loop_channel`（`crates/voxid-gui/src/app/driver_assets.rs:1681-1694`）を呼び出している。

### 3. アセット追加経路と GUI 状態同期

アセットの追加とドラッグ＆ドロップ経路は次のとおりに分岐している。

- `resolve_drop_source_kind`（`crates/voxid/src/asset_catalog.rs:240-256`）は `(InputSourceKind, bool)` を返し、`Bgm` と `Recorded` に対して `(InputSourceKind::LoopAudio, true)`、`Sfx` に対して `(InputSourceKind::OneShotAudio, false)` を返す。
- `GuiEngineBridge::add_file_audio_input_from_asset`（`crates/voxid-gui/src/bridge/assets.rs:253-264`）は `resolve_drop_source_kind` を呼び、`VoxidApp::add_asset_to_input`（`driver_assets.rs:1884-1918`）と `VoxidApp::drop_asset_on_node_editor`（`crates/voxid-gui/src/node_editor/interaction.rs:1236-1283`）から利用されている。
- `GuiEngineBridge::add_bgm_track_from_asset`（`bridge/assets.rs:267-279`）および `VoxidApp::add_asset_to_bgm_deck`（`driver_assets.rs:1922-1941`）は [ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) に基づき `auto_play = false` 固定で `LoopAudio` を生成し、`bgm_selected_track_id` を更新して Undo 履歴を積む。
- `edit::set_file_playback_loop_enabled`（`crates/voxid/src/edit.rs:1492-1516`）は `LoopAudio` と `OneShotAudio` を切り替える際、`dev.audio_file` の既存インスタンスの `auto_play` のみを更新している。

GUI の BGM 選択状態は 3 箇所で `InputSourceKind::LoopAudio` を参照している。
`VoxidApp::is_bgm_deck_enabled`（`crates/voxid-gui/src/app/views/bgm_se.rs:150-154`）は `has_enabled_loop_audio_input()` を呼び、`VoxidApp::bgm_tracks`（`bgm_se.rs:186-198`）は全 `LoopAudio` 入力を返す。
また、起動時初期選択（`crates/voxid-gui/src/app/mod.rs:1369-1377`）と Undo/Redo 後の補正 `project_desired_config_into_state`（`crates/voxid-gui/src/app/channels.rs:1058-1078`）が最初の `LoopAudio` 入力へフォールバックする。

### 4. 下部デッキレイアウト、WCAG、および IA 密度予算の既存制約

下部デッキ（`bottom-bgm-se-deck`）と情報設計（IA）の既存コードおよびテストは次の制約を課している。

- `crates/voxid-gui/src/app/views/bgm_se.rs` の `plan_bottom_deck_layout`（57〜78 行目）は `DECK_TWO_COLUMN_MIN_WIDTH_PX = 920.0` px 以上で `1.05 : 1.65` の 2 カラムを返し、`crates/voxid-gui/src/app/tests.rs:368-407` がこの比率と `920.0` px 境界を直接検査している。
- `crates/voxid-gui/tests/adr0086_bottom_deck_layout.rs:189-254` は、`1280x800` で `bgm_card.right() <= se_card.left()` かつ `bgm_card.size.width < se_card.size.width` を、`760x800` で `narrow_bgm.bottom() <= narrow_se.top()` をそれぞれ検査している。
- `crates/voxid-gui/tests/adr0199_wcag_reflow_scaling_and_targets.rs:526-536` は、`320x640` の `NarrowReflowPane::Deck` で `bottom-bgm-se-deck` が幅 `320.0` px 以内に収まることを検査している。
- `crates/voxid-gui/tests/adr0179_control_feedback.rs:260-268` は、`.hover(` の直接呼び出し総数が `crates/voxid-gui/src/ui/controls.rs` の 1 箇所のみであることをソース文字列検査で強制している。
- `crates/voxid-gui/src/ui/ia.rs:18-131` は 8 つの `UiRegionId`（`UiRegionId::ALL`）を定義し、`BgmDeckHeader` と `SeQueuesHeader` の `max_always_visible_controls` を `2` としており、`ui/ia.rs:254` の単体テストはすべての登録リージョンに `max_always_visible_controls > 0` を要求している。なお、起案中の [ADR 0212](0212-restore-bgm-deck-transition-controls.md) では `bgm-more-trigger` / `bgm-more-menu` を廃止して遷移 4 操作を `bgm-deck-card` 内の `bgm_controls` 行（`.flex().flex_wrap()`）へ戻し、`BgmDeckHeader` の `max_always_visible_controls` を `5`、`overflow_target` を `"bgm-deck-card"` へ改定し、他 7 リージョンを変更しない計画となっている。

## 仮置きした設計方針と根拠

指示者からの逐一確認を待たずに提案を完結させるため、調査結果に基づき次の 4 点を仮置きした。

- **1. `Recorded` の `+`、サイドバー、およびノードエディタ追加時における `auto_play` の扱い**: `foley-loops-card` へのドロップ追加（`add_foley_loop_from_asset`）は他のデッキカード（[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) の `add_bgm_track_from_asset`）に合わせて誤爆防止の `auto_play = false` とする一方、`Recorded` アセットを `+` ボタン、サイドバー、またはノードエディタから追加する場合（`resolve_drop_source_kind`）は [ADR 0211](0211-recorded-foley-default-loop-playback.md) が定めた `auto_play = true` を維持しつつ `role = LoopAudioRole::Foley` へ振り分ける方針を仮置きした。これにより、`Recorded` 入力追加直後の試聴性を保ちながら BGM デッキへの混入だけを断てる。
- **2. 既存 `Bgm` ロールの `LoadFileClip` 送信の維持**: `Bgm` ロールに対して `LoadFileClip` を完全に送らなくすると、`adr0015_file_sources`、`adr0019_gui_asset_browser`、およびサイドバー `ch-play-{cid}` による `set_loop_playing` の既存テストが破綻する。そのため、`Bgm` ロールへの `LoadFileClip` 送信は既存互換として維持し（`add_bgm_track_from_asset` では `auto_play = false` のため二重発音しない）、`Foley` ロールのみを `bgm_track_index_map`、`bgm_track_input_indices`、および `BgmLoadClip` から完全に除外して `file_slots` 専用にする方針を仮置きした。
- **3. インスペクタにおける `Bgm` ↔ `Foley` ロール切替トグルの配置**: 誤ったカードまたは導線で追加した `LoopAudio` 入力を後から切り替えられ、かつ [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) 2.5.7 のドラッグ代替操作（`Recorded` や `Sfx` を単一ポインタのみで BGM デッキ側または Foley Loops 側へ送る導線）を全カテゴリで満たすため、選択時のみ描画されるインスペクタの `LoopAudio` 行（`inspector.rs:355-388`、`UiTier::Studio`）にロール切替トグル `insp-loop-role` を 1 つ追加する方針を仮置きした。
- **4. 3 カードレイアウト閾値と `UiRegionId::ALL` 不変方針**: 下部デッキに `foley-loops-card` を追加する際、`1120.0` px 以上を 3 カラム横並び（左から `bgm-deck-card` | `foley-loops-card` | `se-queues-card`）、`920.0..1120.0` px を 2 列（左列に `bgm-deck-card` と `foley-loops-card` の縦積み、右列に `se-queues-card`）、`920.0` px 未満を 1 列縦積み（`bgm-deck-card` → `foley-loops-card` → `se-queues-card`）として `adr0086` および `adr0199` の幾何不変条件を維持する。あわせて、`foley-loops-card` のヘッダには常時表示の固定対話コントロールを 0 件（タイトルと再生中件数ラベルのみ）とし、トラック行は `bgm-track-*` や `se-pad-*` と同じくデータ行として扱うことで、`UiRegionId::ALL`（8 リージョン）および既存予算を変更しない方針を仮置きした。

## 実装すること

### 1. データモデルと設定ヘルパの追加（`crates/voxid/src/config.rs`, `edit.rs`）

`crates/voxid/src/config.rs`（1613〜1618 行目付近）に `LoopAudioRole` 列挙型（`Bgm` | `Foley`、既定値 `Bgm`）を新設し、`AudioFileSourceConfig` に `#[serde(default, skip_serializing_if = "LoopAudioRole::is_default")] pub role: LoopAudioRole` を追加する。
`#[serde(default)]` により、既存の `config.toml` に保存されたすべての `LoopAudio` 入力は `role = LoopAudioRole::Bgm` として後方互換を保ったまま読み込まれる。
`InputSourceKind::OneShotAudio` の入力では `role` フィールドを再生や表示の制御に使用せず無視する（既定値 `Bgm` のまま保持してもよい）。

既存の構造体リテラル構築箇所（`crates/voxid/src/edit.rs:294`、`crates/voxid-gui/src/state_actions.rs:386`、および統合テスト 17 ファイル 28 箇所の計 19 ファイル 30 箇所）のコンパイル互換と明確性を保つため、`AudioFileSourceConfig::new(path, auto_play)`（`role = LoopAudioRole::Bgm`）を補助コンストラクタとして用意し、既存リテラルへ `role: LoopAudioRole::Bgm`（または `..Default::default()`）を補う。

さらに、`InputDevice` と `VoxidConfig` にロール分離用の純粋ヘルパを定義する。

- `InputDevice::loop_audio_role(&self) -> Option<LoopAudioRole>`: `self.source_kind == InputSourceKind::LoopAudio` のとき `Some(self.audio_file.as_ref().map_or(LoopAudioRole::Bgm, |f| f.role))`、それ以外は `None` を返す。
- `InputDevice::is_bgm_loop_audio(&self) -> bool`: `self.loop_audio_role() == Some(LoopAudioRole::Bgm)` を返す。
- `InputDevice::is_foley_loop_audio(&self) -> bool`: `self.loop_audio_role() == Some(LoopAudioRole::Foley)` を返す。
- `VoxidConfig::has_enabled_loop_audio_input`（`config.rs:3333`）および `VoxidConfig::is_loop_audio_input_enabled`（`config.rs:3341`）は BGM デッキ専用の判定として維持し、条件を `d.is_bgm_loop_audio()`（`role == LoopAudioRole::Bgm`）へ限定する。
- 対応する Foley 判定として `VoxidConfig::has_enabled_foley_loop_audio_input(&self) -> bool` と `VoxidConfig::is_foley_loop_audio_input_enabled(&self, id: &str) -> bool` を新設する。

### 2. 音声エンジンと BGM フィルタからの完全分離（`crates/voxid`, `crates/voxid-cli`, `crates/voxid-gui`）

`role == LoopAudioRole::Foley` の `LoopAudio` 入力を BGM デッキのトラック候補、インデックス、および有効判定から完全に除外する。

1. **インデックス構築とコマンド配送（`runtime.rs`, `graph.rs`）**:
   - `build_runtime_index_maps`（`crates/voxid/src/engine/runtime.rs:1520-1526`）および `AudioGraph::from_config`（`crates/voxid/src/engine/graph.rs:395-401`）の `bgm_track_index_map` と `bgm_track_input_indices` のフィルタ条件を `d.source_kind == InputSourceKind::LoopAudio` から **`d.is_bgm_loop_audio()`** へ改める。
   - `load_file_sources_with_options`（`runtime.rs:754-784`）では、`input.is_bgm_loop_audio()` のときのみ `self.bgm_track_index(&input.id)` を参照して `EngineCommand::BgmLoadClip` を送信し、`Foley` ロールの入力には `BgmLoadClip` を一切送信せず `EngineCommand::LoadFileClip` のみを送信する。これにより、`Foley` トラックは各入力の `file_slots[i]` のみで再生され、複数トラックの同時再生が `AudioGraph::process_block` で混音され、かつ `BgmPlay` / `BgmSwitch` / `BgmStop` による影響を受けない。
   - `Bgm` ロールの入力に対する `LoadFileClip` 送信は、`adr0015` / `adr0019` の `set_loop_playing` 互換テストとサイドバー `ch-play-{cid}` を壊さないために従来どおり維持し、`add_bgm_track_from_asset` 経由では `auto_play = false` を保つことで `bgm_deck` との二重発音を防ぐ。
2. **BGM 操作の入口検証（`runtime.rs`, `voxid-cli`, `bridge/assets.rs`）**:
   - `ensure_bgm_deck_enabled`、`ensure_loop_audio_track_enabled`、`bgm_play`、`bgm_switch`、`bgm_stop`、`bgm_set_fade`（`runtime.rs:1556-1679`、`bridge/assets.rs:464-626`、および `crates/voxid-cli/src/main.rs:529-615`）は更新後の `has_enabled_loop_audio_input()` と `is_loop_audio_input_enabled()` を通じて `Bgm` ロールのみを受け付ける。`Foley` のみが設定された構成では BGM デッキは無効扱いとなり、`Foley` 入力 ID を指定した `bgm_play` と `bgm_switch`（GUI、CLI、IPC、および Local Bridge のすべて）は `EngineError::InvalidConfig` で拒否される。
3. **GUI 状態投影と選択補正（`bgm_se.rs`, `app/mod.rs`, `app/channels.rs`）**:
   - `VoxidApp::bgm_tracks`（`bgm_se.rs:186-198`）のフィルタを `d.is_bgm_loop_audio()` に変更する。
   - `VoxidApp::new` 系の初期 `bgm_selected_track_id` 算出（`app/mod.rs:1369-1377`）では `active_track_id` が `b.config().is_loop_audio_input_enabled(id)` を満たす場合のみ採用し、フォールバックも `.find(|d| d.enabled && d.is_bgm_loop_audio())`（無ければ無効含む `.find(|d| d.is_bgm_loop_audio())`）へ限定する。
   - `VoxidApp::project_desired_config_into_state`（`app/channels.rs:1058-1075`）のフォールバックも `.find(|d| d.enabled && d.is_bgm_loop_audio())` へ改め、`Foley` 入力 ID が `bgm_selected_track_id` へ紛れ込むのを防ぐ。

### 3. 作成および追加経路の棲み分けとインスペクタでのロール切替

4 つの入力追加および編集経路の挙動を次の表のとおり明確に分離する。

| 経路および操作 | 対象カテゴリ | 生成種別と `role` | `auto_play` | 反映先カード |
| --- | --- | --- | --- | --- |
| `bgm-deck-card` へのドロップ（`add_bgm_track_from_asset` / `add_asset_to_bgm_deck`） | 全カテゴリ（`Bgm`, `Sfx`, `Recorded`） | `LoopAudio` / `LoopAudioRole::Bgm` | `false`（即再生しない） | `bgm-deck-card` |
| `foley-loops-card` へのドロップ（`add_foley_loop_from_asset` / `add_asset_to_foley_loops`） | 全カテゴリ（`Bgm`, `Sfx`, `Recorded`） | `LoopAudio` / `LoopAudioRole::Foley` | `false`（誤爆防止のため即再生しない） | `foley-loops-card` |
| `+` ボタン（`add_asset_to_input`）、サイドバー D&D、またはノードエディタ D&D（`drop_asset_on_node_editor`） | `Bgm` | `LoopAudio` / `LoopAudioRole::Bgm` | `true`（`ADR 0019` 維持） | `bgm-deck-card` |
| 同上（`add_file_audio_input_from_asset` + `resolve_drop_loop_role`） | `Recorded` | `LoopAudio` / `LoopAudioRole::Foley` | `true`（`ADR 0211` 維持） | `foley-loops-card` |
| 同上 | `Sfx` | `OneShotAudio`（`role` 無視） | `false` | `se-oneshot-strip` |

この構成を実現するため、次の関数と UI を追加および更新する。

- **`asset_catalog.rs` と `edit.rs`**: 既存の `resolve_drop_source_kind`（`asset_catalog.rs:240`）のシグネチャは `adr0019` テスト互換のため維持し、新たに `resolve_drop_loop_role(category: AudioAssetCategory) -> LoopAudioRole`（`Recorded => Foley`, `Bgm | Sfx => Bgm`）を追加する。また `edit.rs` に `add_file_audio_input_with_role` と `set_loop_audio_role` を追加し、既存の `add_file_audio_input` は `LoopAudioRole::Bgm` を渡すラッパーとする。`edit::set_file_playback_loop_enabled`（`edit.rs:1492`）は既存の `audio_file.role` を変更せずそのまま保持する。
- **`bridge/assets.rs` と `driver_assets.rs`**: `prepare_file_audio_input_from_asset` へ `role: LoopAudioRole` 引数を追加し、`add_file_audio_input_from_asset` は `resolve_drop_loop_role(asset.category)` を、`add_bgm_track_from_asset` は `LoopAudioRole::Bgm` を渡し、新たに `pub fn add_foley_loop_from_asset(&mut self, asset: &AudioAssetEntry) -> Result<String, EngineError>`（`LoopAudio` + `LoopAudioRole::Foley` + `auto_play = false`）を実装する。`VoxidApp` には `pub fn add_asset_to_foley_loops(&mut self, entry: &AudioAssetEntry)` を新設し、事前デコード検証、`file_loop_playing.insert(created_id, false)`、`sync_desired_from_bridge()`、Undo 履歴記録（`push_config_undo(prev)`）、`bgm_selected_track_id` 非変更、および失敗時の状態不変と `last_error` 設定を `add_asset_to_bgm_deck` と同じ契約で実装する。
- **インスペクタのロール切替（`inspector.rs`, `driver_assets.rs`, `bridge/assets.rs`）**: `inspector.rs:355-388`（`InputSourceKind::LoopAudio` 選択時）に `insp-loop-role`（現在 `Bgm` なら `"Role: BGM"`、現在 `Foley` なら `"Role: Foley"`、クリックで `toggle_loop_audio_role(cid)` を呼び出し `Bgm` ↔ `Foley` を反転）を 1 個追加する。`toggle_loop_audio_role(cid)` は変更前の `prev = self.desired_config.clone()` を退避した上で `bridge.set_loop_audio_role(&id, next_role)`（`edit::set_loop_audio_role` により `audio_file.role` を更新し、二重発音や孤立選択を防ぐため `audio_file.auto_play = false` へ揃えるとともに、`Bgm` → `Foley` 時は `bgm_deck.active_track_id` を残余有効 BGM または `None` へ補正する）を呼び出し、成功時に `bridge.set_loop_playing(&id, false)`、`self.file_loop_playing.insert(id, false)`、`self.sync_desired_from_bridge()`、および `if prev != self.desired_config { self.push_config_undo(prev); }` を実行して `last_error = None` とする（失敗時は状態を変えず `last_error` のみを設定）。さらに `Foley` → `Bgm` で `bgm_selected_track_id` が空なら新規 ID を設定し、`Bgm` → `Foley` では `AudioGraph::rebuild_from_config`（`graph.rs:632-655`）が `bgm_deck` を停止状態で再生成する挙動に合わせて、残余 BGM トラックの有無にかかわらず常に `self.bgm_playing = false` へ同期する。

### 4. 専用 UI「Foley Loops」（`foley-loops-card`）と増築防止チェック

`bottom-bgm-se-deck`（`crates/voxid-gui/src/app/views/bgm_se.rs:1467-1553`）に `bgm-deck-card` および `se-queues-card` と独立した **`foley-loops-card`** を新設する。

1. **レスポンシブ 3 カードレイアウトと `adr0086` / `adr0199` 維持**:
   - 既存の `plan_bottom_deck_layout`（`bgm_se.rs:57-78`）は `app/tests.rs:368` の単体テスト互換のため維持し、新たに 3 カード用の純粋レイアウト関数 `plan_bottom_deck_cards_layout(available_width_px: f32) -> BottomDeckCardsLayoutPlan` を設ける。
   - **広幅（`available_width_px >= 1120.0` px）**: `deck-cards-grid` を横 3 カラム（左から `bgm-deck-card`、`foley-loops-card`、`se-queues-card`）とし、左右外側余白 `12.0 * 2` px および列間ギャップ `12.0 * 2` px（計 `48.0` px）を差し引いた有効幅を重み比 `1.00 : 1.00 : 1.70` で按分する。`1120.0` px 時の `se-queues-card` 幅は約 `493` px（`bgm-deck-card` と `foley-loops-card` は約 `290` px）、`1280.0` px 時は約 `566` px（`bgm-deck-card` と `foley-loops-card` は約 `333` px）となり、`bgm_card.right() <= se_card.left()` と `bgm_card.size.width < se_card.size.width` を満たす。あわせて、`plan_se_header_layout`（`bgm_se.rs:109-136`）の内部参照先を `plan_bottom_deck_layout` から `plan_bottom_deck_cards_layout` へ更新し、`ThreeColumns` と `TwoColumnsStackedLeft` の双方で `se_card_width_px` を基準に検索ボックス折り返し幅を算出する。また、[ADR 0212](0212-restore-bgm-deck-transition-controls.md) で復帰する `bgm_controls` 行は `.w_full().flex().flex_wrap().items_center().gap_1()` と `.overflow_y_scroll()` を備えるため、`bgm-deck-card` 幅約 `290`〜`333` px でも折り返しにより重なりや `24.0` px 未満への縮小を起こさない。
   - **中幅（`920.0 <= available_width_px < 1120.0` px）**: 左カラム（比率 `1.05fr`、`overflow_y_scroll()`）に `bgm-deck-card` と `foley-loops-card` を縦積みし、右カラム（比率 `1.65fr`）に `se-queues-card` を配置する。これにより `920..1120` px でも横幅の窮屈さと `adr0086` の左右関係を同時に維持する。
   - **狭幅（`available_width_px < 920.0` px または非有限幅、および `320x640` `NarrowReflowPane::Deck`）**: 1 カラム縦積み（上から `bgm-deck-card` → `foley-loops-card` → `se-queues-card`、`overflow_y_scroll()`、各カード `.w_full().flex_shrink_0()`）とし、横溢れゼロ（`right() <= 320.0`）と `narrow_bgm.bottom() <= narrow_se.top()` を保つ。
2. **`foley-loops-card` 内部構成と操作**:
   - 外枠は `Self::deck_card_container("foley-loops-card").overflow_y_scroll()` とする。
   - **ヘッダ行（`foley-loops-header`）**: 左に `"Foley Loops"`（`text_sm()`、太字）、右に非対話の状態テキスト（再生中の有効 `Foley` トラックが 1 件以上あれば `TEXT_INFO` で `format!("{playing_count} PLAYING")`、0 件なら `TEXT_MUTED` で `"STOPPED"`）のみを置く。
   - **トラック一覧（`foley-loops-list`）**: `foley_loop_tracks()`（`d.is_foley_loop_audio()` の全入力を列挙）が 0 件なら `foley-loops-empty`（案内文言）を表示する。1 件以上ある場合は各トラックごとに `foley-row-{id}`（`.debug_selector(...)`）を描画し、左から順に **トラック選択ボタン `foley-select-{id}`**（最小高さ `24.0` px、クリックで `state.selected_target = Some(SelectionTarget::Channel(cid))` を設定し既存インスペクタで音量、EQ、DSP、およびロール切替を実行）、**状態バッジ**（有効かつ再生中なら `PLAYING`、それ以外は `STOPPED` + `LOOP`）、**再生/停止トグル `foley-play-{id}`**（有効時は `small_toggle` で `toggle_loop_channel(cid)` を呼び出し、無効時は `small_toggle_disabled` で抑止）を配置する。各行の `foley-play-{id}` は互いに独立して `SetLoopPlaying` を送るため、2 トラック以上を同時に `PLAYING` にできる。
   - **ドロップ受入**: `foley-loops-card` 自体に `.drag_over::<DraggedAsset>(|style, _, _, _| style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN)))`（直接 `.hover(` 禁止）と `.on_drop::<DraggedAsset>`（`this.add_asset_to_foley_loops(&entry)`）を実装する。
3. **増築防止チェック（[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節）**:
   - **(1) 追加要素の `UiTier`**: `foley-loops-card` のヘッダとカード枠に常時表示の固定対話コントロールは **0 件** とする（`foley-play-{id}` と `foley-select-{id}` はデータ行として `bgm-track-*` や `se-pad-*` と同列であり、`UiTier::Primary` のライブ操作）。インスペクタの `insp-loop-role` はチャンネル選択時のみ出現する `UiTier::Studio` 要素である。
   - **(2) 対象リージョンの常時表示上限と `UiRegionId::ALL`**: `foley-loops-header` は常時表示固定ボタン 0 件のため、既存の `UiRegionId::ALL`（8 リージョン）を変更しない（`ui/ia.rs:254` は `max_always_visible_controls > 0` を必須とし、`crates/voxid-gui/tests/adr0201_ia_density_budgets.rs` は 8 リージョン体系を検査しているため）。既存リージョンの上限である `BgmDeckHeader`（現行 `2`、[ADR 0212](0212-restore-bgm-deck-transition-controls.md) による改定予定 `5`）および `SeQueuesHeader`（`2`）も一切変更しない。
   - **(3) 収容先と単一ポインタ代替（[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) 2.5.7）**: 詳細な音量、EQ、DSP、およびロール切替は新設スライダーをカードへ並べるのではなく既存の選択時インスペクタへ収容し、ドラッグなしでの追加は `Recorded` が `+` 1 クリック、`Bgm` と `Sfx` は `+` 後のインスペクタ `insp-loop-role`（および `insp-oneshot-loop`）で完結する。

### 5. 既存 ADR 改定および `docs/specifications.md` 更新予定

本提案 ADR の起案時点では既存のコミット済み ADR、仕様書、およびコードを変更しない。
本 ADR の実装 PR を作成する際、以下の表に従って既存 ADR のステータス行および [docs/specifications.md](../specifications.md#L304-L309) を更新する。

| 対象文書 | 現ステータスと箇所 | 実装 PR 時の更新内容 | 置換および更新対象 |
| --- | --- | --- | --- |
| [ADR 0211](0211-recorded-foley-default-loop-playback.md) | `Status: accepted` | `superseded-pending`（`kind: "replace"`、`by: ["docs/adr/0213-separate-foley-loops-from-bgm-deck.md"]`） | `実装すること / 2.`（`is_bgm_deck_enabled` / `bgm_tracks` へ入る記述）、`I2`、境界表、`A2`、および `crates/voxid-gui/tests/adr0211_gui_recorded_default_loop.rs` の BGM デッキ混入アサート（`Recorded` 追加先は `foley-loops-card` へ変更） |
| [ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) | `Status: accepted` | `superseded-pending`（`kind: "replace"`、`by: ["docs/adr/0213-separate-foley-loops-from-bgm-deck.md"]`） | `実装すること / 5.` および `トレードオフ` の「`Recorded` は `+` 1 クリックで BGM デッキへ入る」前提（`Recorded` を BGM デッキへ送る単一ポインタ代替は `+` 後の `insp-loop-role` へ変更） |
| [ADR 0058](0058-disable-bgm-se-when-no-matching-input.md) | `Status: accepted-pending` | `superseded-pending`（`kind: "supplement"`、`by: ["docs/adr/0213-separate-foley-loops-from-bgm-deck.md"]`） | `LoopAudio` 判定の対象を `role == LoopAudioRole::Bgm` に限定し、`Foley` のみの構成では BGM デッキが無効のまま維持されることの補足 |
| [ADR 0086](0086-bottom-deck-two-column-mockup-layout.md) | `Status: superseded`（`0201` により一部置換済み） | `superseded` の `changes` 配列へ追記（`kind: "replace"`、`by: ["docs/adr/0213-separate-foley-loops-from-bgm-deck.md"]`） | `実装すること / 1.` の 2 カラム固定構成（`1120.0` px 以上での 3 カラムおよび `920..1120` px での左列縦積み 2 カラム構成の追加） |
| `docs/specifications.md` | 304 行目、309 行目 | `LoopAudioRole`（`Bgm` / `Foley`）、`Recorded` 追加先の `foley-loops-card` 分離、`insp-loop-role`、および 3 カードレイアウト仕様を追記して `ADR 0213` リンクを追加 | `Assets` タブのドロップ先記述（304 行目）および下部デッキ記述（309 行目） |

## 実装しないこと

- 既存の `config.toml` に含まれる `LoopAudio` 入力に対する、`role = Foley` への自動推測マイグレーション（`#[serde(default)]` により全既存 `LoopAudio` を `Bgm` として維持する）。
- SE パッド（`SeButtonConfig` / `SeQueueSlot`）および `SeQueue` 入力のループ再生化。
- `Foley Loops` 個別トラックに対するクロスフェード遷移（各トラックは独立した再生/停止トグルで制御する）。
- `foley-loops-card` 各行への個別音量スライダー常設（密度上限と誤操作防止のため、トラック行選択から既存の左サイドバー下部インスペクタのフェーダーで調整する）。
- `Bgm` ロール `LoopAudio` からの `LoadFileClip` 送信削除（`adr0015` / `adr0019` の `set_loop_playing` 契約維持のため、`Foley` のみを `BgmLoadClip` から除外して `file_slots` 専用にする）。

## 型とデータ構造

`crates/voxid/src/config.rs`、`edit.rs`、`asset_catalog.rs`、`crates/voxid-gui/src/bridge/assets.rs`、`driver_assets.rs`、および `bgm_se.rs` に追加および変更する主要な型とシグネチャを示す。

```rust
// crates/voxid/src/config.rs

/// Role separating single-active BGM deck tracks from concurrently playable foley loops (ADR 0213).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopAudioRole {
    #[default]
    Bgm,
    Foley,
}

impl LoopAudioRole {
    #[must_use]
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Bgm)
    }
}

/// Configuration for a pre-decoded loop or one-shot audio file source (ADR 0015, ADR 0213).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AudioFileSourceConfig {
    pub path: String,
    #[serde(default)]
    pub auto_play: bool,
    #[serde(default, skip_serializing_if = "LoopAudioRole::is_default")]
    pub role: LoopAudioRole,
}

impl InputDevice {
    #[must_use]
    pub fn loop_audio_role(&self) -> Option<LoopAudioRole>;
    #[must_use]
    pub fn is_bgm_loop_audio(&self) -> bool;
    #[must_use]
    pub fn is_foley_loop_audio(&self) -> bool;
}

impl VoxidConfig {
    #[must_use]
    pub fn has_enabled_foley_loop_audio_input(&self) -> bool;
    #[must_use]
    pub fn is_foley_loop_audio_input_enabled(&self, id: &str) -> bool;
}

// crates/voxid/src/asset_catalog.rs
#[must_use]
pub const fn resolve_drop_loop_role(category: AudioAssetCategory) -> LoopAudioRole {
    match category {
        AudioAssetCategory::Recorded => LoopAudioRole::Foley,
        AudioAssetCategory::Bgm | AudioAssetCategory::Sfx => LoopAudioRole::Bgm,
    }
}

// crates/voxid/src/edit.rs
pub fn add_file_audio_input_with_role(
    config: &VoxidConfig,
    id: &str,
    name: &str,
    source_kind: InputSourceKind,
    path: &str,
    auto_play: bool,
    role: LoopAudioRole,
) -> Result<VoxidConfig, EditError>;

pub fn set_loop_audio_role(
    config: &VoxidConfig,
    id: &str,
    role: LoopAudioRole,
) -> Result<VoxidConfig, EditError>;

// crates/voxid-gui/src/bridge/assets.rs (impl GuiEngineBridge)
pub fn add_foley_loop_from_asset(&mut self, asset: &AudioAssetEntry) -> Result<String, EngineError>;
pub fn set_loop_audio_role(&mut self, id: &str, role: LoopAudioRole) -> Result<(), EngineError>;

// crates/voxid-gui/src/app/driver_assets.rs (impl VoxidApp)
pub fn add_asset_to_foley_loops(&mut self, entry: &AudioAssetEntry);
pub fn toggle_loop_audio_role(&mut self, cid: ChannelId);

// crates/voxid-gui/src/app/views/bgm_se.rs
pub const DECK_THREE_COLUMN_MIN_WIDTH_PX: f32 = 1120.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomDeckCardsMode {
    ThreeColumns,
    TwoColumnsStackedLeft,
    SingleColumn,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BottomDeckCardsLayoutPlan {
    pub mode: BottomDeckCardsMode,
    pub bgm_card_width_px: f32,
    pub foley_card_width_px: f32,
    pub se_card_width_px: f32,
    pub scrolls_outer_cards: bool,
}

#[must_use]
pub fn plan_bottom_deck_cards_layout(available_width_px: f32) -> BottomDeckCardsLayoutPlan;

/// Updated to compute `available_toolbar_width_px` from `plan_bottom_deck_cards_layout(viewport_width_px).se_card_width_px`
/// in `ThreeColumns` and `TwoColumnsStackedLeft` modes.
#[must_use]
pub fn plan_se_header_layout(
    viewport_width_px: f32,
    queue_count: usize,
    compact_mode: bool,
) -> SeHeaderLayoutPlan;

impl VoxidApp {
    #[must_use]
    pub fn foley_loop_tracks(&self) -> Vec<(String, String, bool)>;
}
```

## 不変条件

- `I1`: `role` フィールドを持たない既存 TOML の `LoopAudio` 入力を `VoxidConfig::from_toml_str` で読み込むと、すべての当該入力は `LoopAudioRole::Bgm` として解釈される。
- `I2`: `role == LoopAudioRole::Foley` の `LoopAudio` 入力は、`bgm_track_index_map`、`bgm_track_input_indices`、および `BgmLoadClip` 送信対象に一切含まれず、`Foley` 入力のみが存在する構成では `has_enabled_loop_audio_input()` と `is_bgm_deck_enabled()` が `false` を返し、`bgm_play`、`bgm_switch`、`bgm_stop`、および `bgm_set_fade` のすべての BGM 制御要求（GUI、CLI、IPC、および Local Bridge）が拒否される。
- `I3`: 有効な `Foley` ロールの `LoopAudio` 入力を 2 件以上追加し、それぞれ `SetLoopPlaying { playing: true }`（GUI の `foley-play-{id}`）を有効にした状態で `AudioGraph::process_block` を実行すると、すべての再生中 `Foley` トラックの出力が同時に加算および混音され、さらに `bgm_play`、`bgm_switch`、および `bgm_stop` を実行しても `Foley` トラックの再生状態と出力音は停止しない。
- `I4`: ドロップおよび追加経路ごとに、`bgm-deck-card` へのドロップは全カテゴリを `(LoopAudio, Bgm, auto_play = false)` に、`foley-loops-card` へのドロップは全カテゴリを `(LoopAudio, Foley, auto_play = false)` に、`Recorded` の `+` / サイドバー / ノードエディタドロップは `(LoopAudio, Foley, auto_play = true)` にそれぞれ割り当て、`foley-loops-card` への無効、破損、または 0 フレーム音声のドロップ時は設定、`undo_stack`、`bgm_selected_track_id`、および `bgm_playing` を変更せず `last_error = Some(...)` を設定する。
- `I5`: `insp-loop-role`（`toggle_loop_audio_role`）による `Bgm` ↔ `Foley` 切替後は、`auto_play = false` と `file_loop_playing` 停止状態へ安全に同期し、`sync_desired_from_bridge()` と `push_config_undo(prev)` により Undo/Redo 整合を保つとともに、`Bgm` → `Foley` 切替時は `AudioGraph::rebuild_from_config`（`graph.rs:632-655`）の挙動に合わせて残余 BGM トラックの有無にかかわらず常に `bgm_playing = false` へ同期し、二重発音や存在しない `bgm_deck.active_track_id` の残存を起こさない。
- `I6`: `plan_bottom_deck_cards_layout` による 3 カラム（`>= 1120.0` px）、2 カラム左列縦積み（`920.0..1120.0` px）、および 1 カラム縦積み（`< 920.0` px および `320x640` リフロー）はいずれも `bgm_card.right() <= se_card.left()`（横並びおよび 2 列時）または `bgm_card.bottom() <= se_card.top()`（1 列時）と幅 `<= viewport_width` を保ち、`.hover(` の直接呼び出し総数は `1` 箇所のまま、かつ `UiRegionId::ALL`（8 リージョン）、`BgmDeckHeader`（現行 `2`、[ADR 0212](0212-restore-bgm-deck-transition-controls.md) 改定予定 `5`）、および `SeQueuesHeader`（`2`）の予算を変更しない。

境界の入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `role` 未記載の `LoopAudio` 入力を持つ旧 `config.toml` を読み込む | `audio_file.role == LoopAudioRole::Bgm` として読み込まれ、`bgm_tracks()` に現れる | `I1` |
| `Foley` ロールの `LoopAudio` 入力のみ 1〜2 件存在し `Bgm` ロールが 0 件の構成で `bgm_play` / `bgm_switch` を実行 | `bgm_track_index_map` は空、`is_bgm_deck_enabled() == false`、`bgm_play` と `bgm_switch` は `EngineError::InvalidConfig` を返す | `I2` |
| `Foley` 2 トラック（定数クリップ `0.2` と `0.3`）および `Bgm` 1 トラック（`0.4`）を同時に構成し、`Foley` 2 本再生中に `bgm_play` / `bgm_stop` を実行 | `Foley` 2 本のみ再生時は `0.5`、`Bgm` も再生時は `0.9`、`bgm_stop` 後も `Foley` 2 本の `0.5` が途切れず出力される | `I3` |
| 0 フレーム WAV を `foley-loops-card` へドロップし、続けて有効 WAV を `bgm-deck-card` と `foley-loops-card` へドロップ、さらに `Recorded` の `+` を実行 | 0 フレーム時は状態不変で `last_error` 設定、`bgm-deck-card` は `Bgm` かつ `auto_play = false`、`foley-loops-card` は `Foley` かつ `auto_play = false`、`Recorded` の `+` は `Foley` かつ `auto_play = true` となる | `I4` |
| `bgm_playing == true` で `Bgm` トラック（`active_track_id` に一致、他に `Bgm` トラックあり/なし）を `toggle_loop_audio_role` で `Foley` へ切り替え、再び `Bgm` へ戻した後に Undo | `Foley` 化時は `active_track_id` が補正され `bgm_playing == false` かつ `bgm_tracks()` から外れ、`Bgm` 復帰時は `file_loop_playing == false` かつ `bgm_tracks()` へ戻り、Undo で切替前状態へ復元される | `I5` |
| `1280x800`、`1000x800`、`760x800`、および `320x640`（`NarrowReflowPane::Deck`）で `foley-loops-card` を描画 | `1280` で横 3 カラム、`1000` で左縦積み+右 SE、`760` と `320` で 1 列縦積みかつ `<= viewport_width` に収まり、`UiRegionId::ALL` 予算と `.hover(` 1 箇所制約を満たす | `I6` |

## 受けいれ条件

- `A1`: `crates/voxid/tests/adr0213_foley_loop_role_separation.rs` により、`serde(default)` 後方互換、`Foley` の `bgm_track_index_map` / `BgmLoadClip` / `bgm_play` 除外、`Foley` 2 トラック同時再生の `AudioGraph::process_block` 混音、および BGM の切替と停止からの非干渉が自動検証される。
- `A2`: `crates/voxid-gui/tests/adr0213_gui_foley_loops_deck.rs` により、`foley-loops-card` への実 D&D 追加（`auto_play = false` と Undo）、2 トラック同時 `PLAYING` 表示、`bgm-deck-card` への `Foley` 非混入、`Recorded` の `+` 追加が `foley-loops-card` へ入ること、`insp-loop-role` によるロール往復、ならびに `1280x800`、`1000x800`、`760x800`、および `320x640` のレイアウトと 24px ターゲットサイズが自動検証される。
- `A3`: 既存の `adr0015`、`adr0019`、`adr0041`、`adr0058`、`adr0086`、`adr0179`、`adr0199`、`adr0201`、`adr0209`、および `adr0211`（`Recorded` が `foley-loops-card` へ入るよう更新後）の関連テストがすべてパスする。
- `A4`: `cargo test -p voxid`、`cargo test -p voxid-gui`、`cargo test -p voxid-cli`、および `adr-guard` 検査（`check-status`、`check-numbers`、`links`）がすべてパスする。

## テスト設計

新規テスト 2 本を以下の構成で追加し、あわせて既存テストのうち `Recorded` が BGM デッキに現れる前提の箇所および `AudioFileSourceConfig` リテラルを更新する。

1. **`crates/voxid/tests/adr0213_foley_loop_role_separation.rs`**（コアおよびオーディオエンジン統合テスト、新設）
   - `adr0213_i1_a1_legacy_toml_defaults_loop_audio_role_to_bgm`: `role` 欠落 TOML の `LoopAudio` 入力が `LoopAudioRole::Bgm` として読み込まれ、シリアライズ時も既定 `Bgm` が省略可能であることを検証する（`I1, A1`）。
   - `adr0213_i2_a1_foley_loops_excluded_from_bgm_deck_and_commands`: `Foley` 入力のみ 2 件の構成で `bgm_track_index` が `None`、`has_enabled_loop_audio_input() == false`、および `bgm_play` / `bgm_switch` / `bgm_stop` / `bgm_set_fade` と対応 IPC が `EngineError::InvalidConfig` / `IpcResponse::Error` を返すことを検証する（`I2, A1`）。
   - `adr0213_i3_a1_concurrent_foley_loops_mix_in_process_block_independent_of_bgm`: クリップ値 `0.2` と `0.3` の `Foley` 2 トラックおよび `0.4` の `Bgm` 1 トラックを用意し、`load_file_sources` 後の `process_block` で `Foley` 2 本同時再生が `0.5`、`bgm_play` 追加後も `0.9`、`bgm_switch` や `bgm_stop` の実行中および停止後も `Foley` 2 本の `0.5` が途切れないことを検証する（`I3, A1`）。
2. **`crates/voxid-gui/tests/adr0213_gui_foley_loops_deck.rs`**（GUI 統合テスト、新設）
   - `adr0213_i4_a2_drag_drop_to_foley_card_and_recorded_plus_add_without_bgm_pollution`: `asset-row-{id}` から `foley-loops-card` への実 D&D（全カテゴリで `role = Foley`, `auto_play = false`, Undo 復元）、0 フレーム WAV ドロップ時の `last_error` と状態不変、`Recorded` の `+`（`add_asset_to_input`）およびノードエディタ D&D が `role = Foley`（`auto_play = true`）として `foley-loops-card` に現れ `is_bgm_deck_enabled() == false` かつ `bgm_tracks().is_empty()` を保つことを検証する（`I4, A2`）。
   - `adr0213_i3_i5_a2_concurrent_foley_playing_and_inspector_role_round_trip`: `foley-play-{id}` で 2 トラックを同時に `PLAYING`（`file_loop_playing` 双方が `true`）にできること、`foley-select-{id}` クリックでインスペクタが表示され `insp-loop-role`（`toggle_loop_audio_role`）により `Bgm` 再生中（残余 BGM トラック有無の両条件）から `Foley` へ切り替えた際に `bgm_playing == false` へ同期され、`sync_desired_from_bridge()` と `push_config_undo(prev)` により `Foley` ↔ `Bgm` 往復および Undo/Redo が整合することを検証する（`I3, I5, A2`）。
   - `adr0213_i6_a2_three_card_responsive_geometry_and_budget_constraints`: `1280x800`（3 カラム）、`1000x800`（左縦積み 2 カラム）、`760x800`（1 列縦積み）、および `320x640`（`NarrowReflowPane::Deck`）で `foley-loops-card` の重なり不在、viewport 内収容、24px 以上のターゲットサイズ、および `REGION_DENSITY_BUDGETS` 不変を検証する（`I6, A2`）。
3. **既存テストの更新（実装 PR 時）**
   - `crates/voxid-gui/tests/adr0211_gui_recorded_default_loop.rs`（165〜166 行目、247 行目）: `Recorded` 追加後の検証を `app.is_bgm_deck_enabled() == false`、`app.bgm_tracks()` 非混入、および `app.foley_loop_tracks()` 存在へ更新する。
   - `AudioFileSourceConfig { ... }` を構造体リテラルで書く既存テスト 17 ファイル（28 箇所）へ `role: LoopAudioRole::Bgm`（または `..Default::default()`）を補う。

## トレードオフ

第 1 に、`InputSourceKind` に `FoleyLoop` バリアントを追加するのではなく、`AudioFileSourceConfig` に `role: LoopAudioRole` を追加する設計を選んだ。
`InputSourceKind` を増やすと全クレートの網羅 `match`（`io.rs`、`catalog.rs`、`driver/mod.rs`、`graph.rs`、`inspector.rs`、`sidebar.rs` 等）をすべて書き換える必要があり変更範囲と回帰リスクが大きい一方、`role` フィールド追加なら後方互換な `#[serde(default)]` のまま BGM デッキとの分離境界だけを局所的に制御できる。
一方で、既存の構造体リテラル 30 箇所ほどへ `role`（または `..Default::default()`）を補う機械的修正が発生する点はトレードオフであるが、コンパイル時に漏れなく検出できるため安全性が高い。

第 2 に、`foley-loops-card` に個別音量スライダーを常設せず、トラック名クリック（`foley-select-{id}`）で選択して既存インスペクタのフェーダー、EQ、および DSP を開く構成を選んだ。
カード上から直接ボリュームを触れられない手数は増えるものの、`bottom-bgm-se-deck` の最小高さ（`96.0` px）や 3 カラム横幅、および [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の「1 つの設定につき 1 つの正本 UI」原則を守りながらフル機能のチャンネル調整をそのまま再利用できる利点が上回る。

第 3 に、選択時インスペクタへ `insp-loop-role`（`Bgm` ↔ `Foley` 切替）を配置し、`Recorded` の `+` は `auto_play = true`、`foley-loops-card` ドロップは `auto_play = false` とした。
同じ `Foley` ロールでも追加経路によって `auto_play` が異なる点は学習コスト上のトレードオフであるが、デッキカードへのドロップでは誤爆を防ぎつつ、入力追加時の試聴性（[ADR 0211](0211-recorded-foley-default-loop-playback.md)）とドラッグなしでのロール間移動（[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md)）を両立できる。

## 参考文献

- [ADR 0019: 音声アセット一覧ブラウザとドラッグ＆ドロップによる入力追加およびループ再生統合](0019-audio-asset-browser-and-drag-to-input.md)
- [ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
- [ADR 0058: 対応する LoopAudio / SeQueue 入力がない場合の BGM デッキ・SE パッド無効化](0058-disable-bgm-se-when-no-matching-input.md)
- [ADR 0086: 下部 BGM/SE デッキのモック準拠左右 2 カラムカードレイアウト](0086-bottom-deck-two-column-mockup-layout.md)
- [ADR 0179: UI コントロールのホバーとアクティブの視覚フィードバック統一](0179-ui-control-hover-and-active-feedback.md)
- [ADR 0199: WCAG 2.2 AA ターゲット寸法、テキスト拡大、文字間隔耐性、および 320px リフロー対応](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)
- [ADR 0200: WCAG 2.2 AA キーボードフォーカス、AccessKit 連携、およびドラッグ代替操作の実装](0200-wcag-focus-accesskit-and-dragging-alternatives.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [ADR 0209: アセットブラウザから BGM デッキおよび SE キューへのドラッグ＆ドロップ追加](0209-asset-drag-drop-to-bgm-and-se-decks.md)
- [ADR 0211: Recorded（フォーリー）アセットの入力追加時における既定のループ再生化](0211-recorded-foley-default-loop-playback.md)
- [ADR 0212: BGM Deck の汎用 More メニュー廃止と遷移 4 操作の常時表示への復帰](0212-restore-bgm-deck-transition-controls.md)
