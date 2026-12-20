# ADR 0212: BGM Deck の汎用 More メニュー廃止と遷移 4 操作の常時表示への復帰

Status: superseded-pending {"changes":[{"part":"実装すること / 1.4 および境界表（bgm-deck-card 外枠の無条件 .overflow_y_scroll() 維持）","by":["docs/adr/0219-bottom-deck-card-scroll-and-overflow-clipping.md"],"kind":"replace"}],"depends":["docs/adr/0041-bgm-deck-se-queues-and-stream-deck-control.md","docs/adr/0058-disable-bgm-se-when-no-matching-input.md","docs/adr/0086-bottom-deck-two-column-mockup-layout.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md","docs/adr/0204-restore-top-bar-controls-from-more-menu.md"]}

## 文脈

[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) は、`UiRegionId::BgmDeckHeader` の常時表示対話要素数を `2` 件以下に抑えるため、`bgm-deck-card` から遷移モードとフェード秒数の 4 操作（`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc`）と秒数表示（`{fade_sec:.1}s`）を外し、汎用オーバーフローメニュー `bgm-more-trigger`（`"..."`）配下の `bgm-more-menu` へ格納した。
しかし、汎用的な `"..."` メニューの中に `Instant` と `Fade` のどちらが選択中か、および現在のフェード秒数が何秒かが隠れるため、利用者が生配信中に遷移方法を確認または即座に変更したい場面でクリック数が増え、設定状態の視認性も損なわれる。

さらに、現行の `render_bgm_more_menu` の中身は遷移 4 操作と `{fade_sec:.1}s` 表示のみであり、仮に `Instant` と `Fade` のみを `bgm-deck-card` へ戻すと、`±0.5s` のためだけに `"..."` メニューが残る不自然な構造になる。
[ADR 0204](0204-restore-top-bar-controls-from-more-menu.md) がトップバーで定めたとおり、中身を推測できない汎用 `More` へ現在の状態と直結する操作を隠すべきではない。

そのため本 ADR では、`bgm-more-trigger` および `bgm-more-menu` を廃止し、遷移 4 操作と `{fade_sec:.1}s` 表示を `bgm-deck-card` の常時表示操作行へ戻す。
あわせて、`REGION_DENSITY_BUDGETS` における `UiRegionId::BgmDeckHeader` の上限のみを実態の `5` 件へ改定し、他の 7 リージョンの上限および段階的開示の方針は維持する。

## 調査した事項

`main`（コミット `3a8314a`）の作業ツリーを対象に、`crates/voxid-gui/`、関連 ADR、テスト、および仕様書を調査し、現行実装と依存箇所を確認した。

### 1. 現行 `bgm_se.rs` と `bgm-more-menu` の実装構造

`crates/voxid-gui/src/app/views/bgm_se.rs:546-757` の `render_bgm_deck_card` は、現在 `header_row`（`bgm-deck-header`、`620-687` 行目）、`track_row`（`564-589` 行目）、および `status_row`（`689-730` 行目）の 3 段で描画されている。
`header_row` は左側に `"BGM Deck"` と `"PLAYING"` / `"STOPPED"`（再生中かつ有効時は `TEXT_INFO`、それ以外は `TEXT_MUTED`）を置き、右側に `play_control`（`bgm-deck-play`）と `overflow_menu_trigger`（`trigger_id: "bgm-more-trigger"`、`menu_id: "bgm-more-menu"`）を並べている。

一方で、`bgm_se.rs:591` には未使用変数抑止の `let _ = (mode, fade_sec);` が残っており、実際の遷移 4 操作と `{fade_sec:.1}s` 表示は `render_bgm_more_menu`（`bgm_se.rs:1555-1669`）および `crates/voxid-gui/src/app/mod.rs:943-945` の `"bgm-more-menu"` 分岐へ隔離されている。
`render_bgm_more_menu` は `bgm_enabled == true` 時に `small_toggle`、無効時に `small_toggle_disabled` を用いて `bgm-mode-instant`（`"Instant"`）、`bgm-mode-fade`（`"Fade"`）、`bgm-fade-dec`（`"-0.5s"`）、`{fade_sec:.1}s`、および `bgm-fade-inc`（`"+0.5s"`）のみを描画しており、これ以外の項目を含まない。

なお、`ADR 0201` 適用直前の `ce32da0^` における `render_bgm_deck_card` は、`header_row`（左に `"BGM Deck"`、右に `"PLAYING"` / `"STOPPED"`）、`track_row`（`bgm-track-{tid}`）、`bgm_controls` 行（`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`{fade_sec:.1}s`、`bgm-fade-inc`）、および `status_row` の 4 段構成であった。
`main`（`3a8314a`）の [docs/specifications.md](../specifications.md#L309) も現在なお、左カード `bgm-deck-card` が「ヘッダ・トラック選択（`bgm-track-*`）・再生および遷移操作（`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc`）・有効時概要または無効理由 `bgm-deck-disabled-reason`」を上から詰めて配置すると記述しており、同 [docs/specifications.md](../specifications.md#L538) の `BgmDeckHeader <= 2`（`Play`/`Stop` と `...` メニュー）と文書内で食い違っていることを確認した。

また、`crates/voxid-gui/src/app/state.rs:290-294` の `ContextMenuState::Overflow { menu_id: &'static str, x: f32, y: f32 }` および `crates/voxid-gui/src/app/overlay_state.rs:98-100, 175, 211-213, 237-247` の `overflow_menu` 状態は汎用 `&'static str` 識別子で管理されており、`BgmMore` 専用の enum バリアントや状態フィールドは存在しない。
他の 7 種類のオーバーフローメニュー（`node-editor-chain-menu`、`node-editor-view-menu`、`waveform-channels-menu`、`waveform-range-menu`、`waveform-view-menu`、`sidebar-add-menu`、`se-queues-more-menu`）が同機構を引き続き利用するため、`state.rs` と `overlay_state.rs` の型定義および状態遷移には変更を要しない。

### 2. `UiRegionId::BgmDeckHeader` と `overflow_target` の構造

`crates/voxid-gui/src/ui/ia.rs:62-71` の `RegionDensityBudget` 構造体は、`overflow_target` フィールドを `&'static str` 型（`Option` ではない必須文字列）として定義している。
同ファイルの `REGION_DENSITY_BUDGETS`（`ia.rs:74-131`）を確認すると、`UiRegionId::BgmDeckHeader`（`110-116` 行目）は現在 `max_always_visible_controls: 2`、`max_abnormal_bonus: 0`、`max_selection_bonus: 0`、`overflow_target: "bgm-more-menu"` となっている。

同時に、独立したオーバーフローメニューを持たない `UiRegionId::CenterToolbar`（`ia.rs:90-95`）は、`overflow_target` へ自身のリージョンセレクタ文字列である `"center-toolbar"`（`UiRegionId::CenterToolbar.selector()`）を設定している。
したがって、`RegionDensityBudget` 構造体のフィールド型を変更しなくても、`BgmDeckHeader` の `overflow_target` を `UiRegionId::BgmDeckHeader.selector()` と一致する `"bgm-deck-card"` へ改めることで、構造体互換を保ちつつ専用オーバーフローメニュー不在を表現できる。

### 3. 関連モジュール、既存テスト、および文書への影響

`crates/voxid-gui/tests/` 配下を検索し、次の 5 つの結合テストファイルと 1 つの単体テストが `bgm-more-trigger` または `BgmDeckHeader` 上限 `2` を直接前提としていることを確認した。

- `crates/voxid-gui/src/ui/ia.rs:249-276`: `adr0201_density_budgets_cover_all_regions` は全 8 リージョンが `> 0` であることを検証しており、ここに `BgmDeckHeader == 5` の検証を整合させる必要がある。
- `crates/voxid-gui/tests/adr0086_bottom_deck_layout.rs:209-227`: `adr0086_i1_i2_a1_a2_two_column_geometry_and_narrow_wrap_in_gpui` が WCAG 24×24 ターゲット寸法検査対象に `"bgm-more-trigger"` を含めている。
- `crates/voxid-gui/tests/adr0201_ia_density_budgets.rs:201-208, 266-269`: `BGM_DECK_HEADER_CANDIDATES` に `"bgm-more-trigger"` を含む 6 件を列挙し、`adr0201_i1_a1_default_regions_stay_within_density_budgets` で `<= region_density_budget(UiRegionId::BgmDeckHeader).max_always_visible_controls` を検証している。
- `crates/voxid-gui/tests/adr0204_restore_top_bar_controls.rs:452-455`: `adr0204_i3_a3_top_bar_density_budget_11_normal_and_14_with_bonus` 内の他 7 リージョン不変検査が `UiRegionId::BgmDeckHeader` の `max_always_visible_controls == 2` を直接アサートしている。
- `crates/voxid-gui/tests/adr0209_gui_asset_drop_bgm_se.rs:690-695, 703-715`: `adr0209_i6_a4_deck_drop_preserves_header_density_and_hover_constraints` の `bgm_header_candidates` が `"bgm-more-trigger"` を含み、`BgmDeckHeader` 上限以下を検証している。
- `crates/voxid-gui/tests/adr0211_gui_recorded_default_loop.rs:351-366`: `adr0211_i3_i5_a3_existing_oneshot_config_and_se_pad_remain_unchanged` が `expected_limits` の 357 行目で `(UiRegionId::BgmDeckHeader, 2, 0, 0)` を直接アサートしている。

一方で、`crates/voxid-gui/tests/adr0178_overlay_and_focus.rs`、`crates/voxid-gui/tests/adr0041_gui_bgm_se_deck.rs`、および `crates/voxid-gui/tests/adr0058_gui_disabled_bgm_se.rs` には `bgm-more-trigger`、`bgm-more-menu`、および `BgmDeckHeader` 予算値への参照が存在しないことを確認した。
文書側では、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)（`33`, `72`, `112`, `126`, `265`, `275` 行目）および [docs/specifications.md](../specifications.md#L538) が `BgmDeckHeader <= 2` と `...` メニューを記載しており、[docs/mockups/README.md](../mockups/README.md#L67) には `BgmDeckHeader` 固有の記載はない。

## 実装すること

### 1. `bgm-more-trigger` / `bgm-more-menu` の廃止と `bgm_controls` 行への復帰

`crates/voxid-gui/src/app/views/bgm_se.rs` から `bgm_more_open` 判定（`592-598` 行目）、`bgm-more-trigger`（`666-686` 行目）、および `render_bgm_more_menu`（`1555-1669` 行目）を削除し、`crates/voxid-gui/src/app/mod.rs:943-945` の `"bgm-more-menu"` マッチ分岐を削除する。
`state.rs` および `overlay_state.rs` の汎用 `Overflow` 機構は他の 7 メニューで継続使用するため変更しない。

`render_bgm_deck_card` の内部構成は、`ce32da0^` の [ADR 0086](0086-bottom-deck-two-column-mockup-layout.md) 構造および [docs/specifications.md](../specifications.md#L309) 記述と一致する次の 4 行を伸長スペーサなしで上から順に配置する構成へ戻す。
なお、`bgm-deck-play` を `header_row` へ残して 3 行目に遷移 4 操作だけを分離すると、同じ再生制御が 2 行に分断されてカード高さも 1 行分増えるため、`bgm-deck-play` も `bgm_controls` 行へ統一して 1 行にまとめる。

1. **ヘッダ行（`header_row`）**: `.id("bgm-deck-header").debug_selector(|| "bgm-deck-header".to_string()).w_full().flex().items_center().justify_between().gap_2()` を維持し、左端に `"BGM Deck"`（`text_sm()`、太字、`bgm_enabled` 時は `TEXT_PRIMARY`、無効時は `TEXT_MUTED`）、右端に再生状態表示（`is_playing && bgm_enabled` 時は [ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md) 準拠の `TEXT_INFO` で `"PLAYING"`、それ以外は `TEXT_MUTED` で `"STOPPED"`）を配置する。
2. **トラック選択行（`track_row`）**: 現行の `.w_full().flex().flex_wrap().items_center().gap_1()` と `bgm-track-{tid}` ボタン群を維持する。
3. **再生および遷移操作行（`bgm_controls`）**: `.w_full().flex().flex_wrap().items_center().gap_1()` の行に、`bgm-deck-play`（`Play` / `Stop`）、`bgm-mode-instant`（`Instant`）、`bgm-mode-fade`（`Fade`）、`bgm-fade-dec`（`-0.5s`）、`{fade_sec:.1}s` テキスト表示、および `bgm-fade-inc`（`+0.5s`）をこの順で配置する。`bgm_enabled == true` 時は `small_toggle` と既存のクリックハンドラ（`bgm_play` / `bgm_stop`、`bgm_set_transition_mode`、`bgm_set_fade_seconds`）を用い、`!bgm_enabled` 時はすべて `small_toggle_disabled` と同 `{fade_sec:.1}s` 表示を用いる。
4. **状態および無効案内行（`status_row`）**: 現行の `bgm-deck-disabled-reason` および `bgm-deck-track-summary` を維持し、カード外枠の `.overflow_y_scroll()` と `DraggedAsset` ドロップ処理も変更しない。

### 2. `REGION_DENSITY_BUDGETS` の `BgmDeckHeader` 上限改定と他 7 リージョンの維持

`crates/voxid-gui/src/ui/ia.rs` の `REGION_DENSITY_BUDGETS` において、`UiRegionId::BgmDeckHeader` のエントリのみを次のとおり改定する。

- `max_always_visible_controls`: `2` → **`5`**（`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc` の固定 5 操作。トラック選択行 `bgm-track-*` は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の規定どおりデータ行として集計除外を維持する）
- `max_abnormal_bonus`: `0` を維持
- `max_selection_bonus`: `0` を維持
- `overflow_target`: `"bgm-more-menu"` → **`"bgm-deck-card"`**（`CenterToolbar` の `"center-toolbar"` と同じ方式により、構造体定義を変えずに専用オーバーフローメニューを持たないことを示す）

他の 7 リージョン（`TopBar: 11 (+3)`, `SidebarHeader: 4`, `CenterToolbar: 4`, `WaveformToolbar: 8`, `NodeEditorToolbar: 8 (+3)`, `SeQueuesHeader: 2`, `ModalPrimaryActions: 3 (+1)`）の上限値、`overflow_target`、および段階的開示方針は一切変更しない。

### 3. [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 増築防止チェックへの適合

本 ADR は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節が定める増築防止チェック項目を以下のとおり満たす。

1. **追加要素の `UiTier`**: `bgm-deck-card` へ常時表示として戻す遷移 4 操作（`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc`）と `{fade_sec:.1}s` 表示は、ライブ配信中に BGM の即時停止とクロスフェードを 1 クリックで切り替え、現在値を目視確認する必要のある状態付き高頻度操作として `Studio` から `Primary` へ再分類する。これは新規機能の増設ではなく、[ADR 0204](0204-restore-top-bar-controls-from-more-menu.md) と同一の「汎用 `More` に隠した状態付き操作の復帰」である。
2. **対象リージョンの常時表示上限**: `UiRegionId::BgmDeckHeader` の `max_always_visible_controls` を `2` → `5` へ改定し、復帰後の固定操作 5 件は有効時および無効時ともに改定後上限 `5` 件以下に収まる。他の 7 リージョンは **0 件増** である。
3. **収容先または削減対象**: 空になる汎用オーバーフローメニューのトリガー `bgm-more-trigger`（1 件）とポップオーバー `bgm-more-menu`（`render_bgm_more_menu`）を削除し、遷移 4 操作と `{fade_sec:.1}s` 表示を `bgm-deck-card` 内の `bgm_controls` 行へ直接配置する。

### 4. 既存 ADR の `superseded` 予定と関連文書の最小更新

本 ADR の実装 PR 時に、次の既存 ADR ステータス行および関連文書を更新する（本提案時点では既存 ADR と文書を変更しない）。

| 対象 ADR | 現ステータス（`main`） | 変更予定と対象 `part` | 維持する部分 |
| --- | --- | --- | --- |
| [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) | `superseded-pending` | `changes` 配列へ本 ADR による部分置換を追加（対象: `実装すること / 1. 利用者操作の 3 階層` の BGM 遷移モードとフェード秒数、`実装すること / 3. 常時表示の密度上限` の `BgmDeckHeader <= 2` と `...` メニュー、`実装すること / 4.` の PR 4 における BGM 遷移設定移動、`不変条件 / I1` の `BgmDeckHeader <= 2`、境界表の `BgmDeckHeader` 上限 `2`） | `UiTier` 3 階層枠組み、単一正本原則（`I2`）、`audio-status-label`（`I3`）、`AddNodePaletteMenu`（`I4`）、`OverflowMenuFrame` 共通部品と排他規則（`I5`）、および `BgmDeckHeader` 以外の 7 リージョン上限（`TopBar` は [ADR 0204](0204-restore-top-bar-controls-from-more-menu.md) 準拠） |
| [ADR 0086](0086-bottom-deck-two-column-mockup-layout.md) | `superseded`（`by: ADR 0201`） | 変更不要（本 ADR で `ce32da0^` の `BGM Deck` 4 行配置へ戻すため、2 カラム配置、狭幅折り返し、および `bgm_controls` 行契約は現行のまま有効。ヘッダ色の `TEXT_INFO` 化と `bgm-deck-header` ID 付与のみ後続 ADR による現行拡張として扱う） | 左右 2 カラム比率 `1.05 : 1.65`、狭幅折り返し、下部黒空白抑止、および `bgm-deck-card` 要素契約 |
| [ADR 0204](0204-restore-top-bar-controls-from-more-menu.md) | `accepted-pending` | `superseded-pending` 予定（`changes` 配列へ本 ADR による部分置換を追加。対象: `調査した事項` (`60` 行目) および `実装すること / 2.` (`112` 行目) の `BgmDeckHeader: 2` と他 7 リージョン不変宣言、`実装しないこと` (`138-139` 行目) の `BgmDeckHeader` 上限緩和抑止および `OverflowMenuFrame` 継続使用対象への `BgmDeckHeader` 記載、`不変条件 / I3` (`162` 行目) の他 7 リージョン上限 `4 / 4 / 8 / 8(+3) / 2 / 2 / 3(+1)`、`受けいれ条件 / A3` (`179` 行目) の他 7 リージョン予算不変前提、ならびに `adr0204_i3_a3_top_bar_density_budget_11_normal_and_14_with_bonus` の `BgmDeckHeader == 2` 前提） | `TopBar` の `11 (+3)` 上限と元配置復帰、`top-bar-more` 廃止、`audio-status-label` 簡潔表記維持、および `BgmDeckHeader` 以外の 6 リージョン上限 |
| `ADR 0209`（`docs/adr/0209-asset-drag-drop-to-bgm-and-se-decks.md`） | `accepted` | `superseded` 予定（`changes` 配列へ本 ADR による部分置換を追加。対象: `調査した事項 / 5.` (`64-65` 行目) の `BgmDeckHeader <= 2` と `bgm-more-trigger`、`実装すること / 5.` (`155` 行目) の `UiRegionId::BgmDeckHeader` 上限 `2` 件、`実装しないこと` (`163` 行目) の `BgmDeckHeader` への新規常時表示ボタン追加抑止、`不変条件 / I6` (`199` 行目) および境界表 (`210` 行目) の `BgmDeckHeader` `2` 件以下前提、ならびに `テスト設計` (`228` 行目) の `adr0209_i6_a4_deck_drop_preserves_header_density_and_hover_constraints` における `BgmDeckHeader <= 2` 前提） | `DraggedAsset` による `bgm-deck-card`、`se-queues-card`、および `se-queue-pill-{qid}` へのドロップ追加、`auto_play = false` 契約、Undo/Redo 統合、`SeQueuesHeader <= 2`、および `.hover(` 1 箇所制約 |

あわせて、実装 PR 時に [docs/specifications.md](../specifications.md#L309)（`309` 行目の現行 4 段構造の末尾へ本 ADR リンクを追記し、`538` 行目の `BgmDeckHeader <= 2` を `BgmDeckHeader <= 5`、`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc` へ更新）のみを更新する（[docs/mockups/README.md](../mockups/README.md#L67) には `BgmDeckHeader` 固有の記載がないため更新不要）。

## 実装しないこと

- `SeQueuesHeader`（`se-queues-more-trigger`、`se-queues-more-menu`）や他の 6 リージョンにおけるオーバーフローメニューの廃止および密度上限の緩和。
- `OverflowMenuFrame`、`overflow_menu_trigger`、`ContextMenuState::Overflow`、`overlay_state::overflow_menu`、および `ui/catalog.rs` の `overflow-menu` エントリの削除。
- `BgmTransitionMode`、フェード秒数範囲（`0.1..=10.0`、`0.5` 秒刻み）、`bgm_play` / `bgm_stop` / `bgm_switch_track` / `bgm_set_transition_mode` / `bgm_set_fade_seconds` のエンジンおよび保存仕様の変更。
- `bgm-track-*` のドロップダウン化、垂直スプリッタの追加、およびプログレスバーアニメーションの追加。
- 提案段階での既存 ADR ファイルやソースコードの変更。

## 型とデータ構造

`crates/voxid-gui/src/ui/ia.rs` の `REGION_DENSITY_BUDGETS` において、`UiRegionId::BgmDeckHeader` エントリのみを次のとおり更新する（`RegionDensityBudget` 構造体および他 7 エントリは不変）。

```rust
// crates/voxid-gui/src/ui/ia.rs
    RegionDensityBudget {
        region: UiRegionId::BgmDeckHeader,
        max_always_visible_controls: 5,
        max_abnormal_bonus: 0,
        max_selection_bonus: 0,
        overflow_target: "bgm-deck-card",
    },
```

## 不変条件

- `I1`: `bgm-deck-card` に `bgm-more-trigger` および `bgm-more-menu` は一切描画されず、`bgm-deck-header`（`"BGM Deck"` と `"PLAYING"` / `"STOPPED"`）、`track_row`（`bgm-track-*`）、`bgm_controls`（`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`{fade_sec:.1}s`、`bgm-fade-inc`）、および `status_row`（`bgm-deck-disabled-reason` または `bgm-deck-track-summary`）の 4 行が伸長スペーサなしで上から順に配置され、有効時は遷移 4 操作と `bgm-deck-play` が `bgm-more-trigger` を開かずに直接クリックで機能し、無効時は操作抑止状態（`small_toggle_disabled`）で可視である。
- `I2`: `REGION_DENSITY_BUDGETS` における `UiRegionId::BgmDeckHeader` の `max_always_visible_controls` は `5`、`max_abnormal_bonus` は `0`、`max_selection_bonus` は `0`、`overflow_target` は `"bgm-deck-card"` であり、トラック選択行 `bgm-track-*` を除いた常時可視対話要素数（`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc`）は常に `5` 以下であり、かつ他の 7 `UiRegionId`（`TopBar: 11(+3)`, `SidebarHeader: 4`, `CenterToolbar: 4`, `WaveformToolbar: 8`, `NodeEditorToolbar: 8(+3)`, `SeQueuesHeader: 2`, `ModalPrimaryActions: 3(+1)`）の上限値は不変である。
- `I3`: `bgm_controls` 内の操作ボタン（`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc`）およびトラックピルは、2 カラム幅（`1280×800`、`960×640`、および 2 カラム最小境界 `920×640`）、1 カラム折り返し幅（`919×640`、`760×800`、および最小幅 `320×640`）、ならびに最小デッキ高さ `deck_height_px = 96.0`（`DECK_HEIGHT_MIN_PX`）下（カードの縦スクロールによる到達を含む）でも重なりと操作不能を起こさず、有効時の各ボタンが `WCAG_TARGET_MIN_PX`（`24.0` px）以上のターゲット寸法を満たし、かつ `bgm-deck-card` への `DraggedAsset` ドロップおよび `se-queues-card` の動作へ影響しない。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 有効な `LoopAudio` 2 件、`1360×860`、既定（`Fade`, `2.0s`, 停止中） | `bgm-more-trigger` と `bgm-more-menu` 不在、`bgm-deck-header` に `"BGM Deck"` と `"STOPPED"`、`bgm_controls` に 5 操作と `"2.0s"` が常時可視（固定操作数 `5 <= 5`）、他 7 リージョンも予算内 | `I1, I2` |
| 有効な `LoopAudio` ありで `bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-inc`、`bgm-fade-dec` を直接クリック | ポップオーバーを開かずに `bgm_transition_mode` と `bgm_fade_seconds`（`0.5` 秒刻み、`0.1..=10.0` クランプ）が即時更新される | `I1` |
| `LoopAudio` 0 件またはすべて無効（`!is_bgm_deck_enabled()`） | `bgm-more-trigger` 不在、`bgm-deck-play` と遷移 4 操作が `small_toggle_disabled` で可視、`bgm-deck-disabled-reason` が表示され、クリックしても状態が変わらない | `I1, I2` |
| 1 カラム折り返し幅（`320×640`、`760×800`、`919×640`）および 2 カラム幅（`920×640`、`960×640`、`1280×800`） | `DECK_TWO_COLUMN_MIN_WIDTH_PX`（`920.0`）未満は縦積み 1 カラム、以上は左右 2 カラムとなり、`bgm-deck-play` と遷移 4 操作がすべて `24.0` px 以上の寸法を持ち、重なりなく操作できる | `I3` |
| `se-queues-more-trigger` や `node-editor-view-trigger` の既存オーバーフローメニュー操作 | 他リージョンのオーバーフローメニュー開閉と排他制御（`ContextMenuState::Overflow`）が従来どおり機能する | `I2` |
| 最小デッキ高さ `deck_height_px = 96.0`（`DECK_HEIGHT_MIN_PX`） | `bgm-deck-card` の `.overflow_y_scroll()` による縦スクロールを含めて `bgm-deck-play` と遷移 4 操作へ重なりなく到達・操作でき、各ボタンが `24.0` px 以上を保つ | `I3` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` の GPUI 結合テストで、`bgm-more-trigger` および `bgm-more-menu` が存在せず、`bgm-deck-play` と遷移 4 操作（`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc`）が常時可視で直接クリックにより `bgm_transition_mode` および `bgm_fade_seconds` を更新し、無効時も `bgm-deck-disabled-reason` とともに操作抑止状態で描画されることを自動検証できる。
- `A2`: 単体テストおよび GPUI 結合テストで、`UiRegionId::BgmDeckHeader` の予算が `5`（`overflow_target == "bgm-deck-card"`、異常枠と選択枠 `0`）であること、他 7 リージョンの予算値が不変であること、ならびに狭幅折り返しおよび最小デッキ高さ `deck_height_px = 96.0` 下でも全 5 操作が `WCAG_TARGET_MIN_PX`（`24.0` px）以上、重なりなし、かつ縦スクロールを含めて到達・操作可能であることを自動検証でき、`cargo test -p voxid-gui` が全件通過する。
- `A3`: メンテナーが実機 GUI を起動し、`bgm-deck-card` 上で `Instant` / `Fade` の切替状態と現在のフェード秒数が `"..."` メニューを開かずに視認および 1 クリック変更できること、ならびに `se-queues-card` や他領域のレイアウト崩れがないことを目視確認する。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0212_i<番号>_<内容>` および `adr0212_a<番号>_<内容>` とする。

- `crates/voxid-gui/tests/adr0212_restore_bgm_deck_transition_controls.rs`（新規結合テスト）:
  - `adr0212_i1_a1_bgm_transition_controls_visible_clickable_and_no_more_menu`: `bgm_se.rs` 内の `bgm-more-trigger` / `render_bgm_more_menu` 不在検査（`include_str!`）に加え、`VisualTestContext` 上で `bgm-more-trigger` と `bgm-more-menu` が `debug_bounds` で `None` であること、`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc` が常時可視かつ直接クリックで `bgm_transition_mode`（`Instant` ↔ `Fade`）と `bgm_fade_seconds`（`+0.5s` / `-0.5s`）を更新すること、`se-queues-more-trigger` が引き続き可視でクリックにより `se-queues-more-menu` を開けること、ならびに `LoopAudio` 不在時（無効状態）に `bgm-deck-disabled-reason` が描画され遷移 4 操作クリックが状態を変化させないことを検証する。
  - `adr0212_i2_i3_a2_bgm_deck_budget_5_other_regions_unchanged_and_wcag_targets`: `UiRegionId::BgmDeckHeader` の `max_always_visible_controls == 5`、`max_abnormal_bonus == 0`、`max_selection_bonus == 0`、`overflow_target == "bgm-deck-card"`、他 7 リージョンの予算値不変、2 カラム幅（`1360×860` / `1280×800` / `960×640` / `920×640`）および 1 カラム折り返し幅（`919×640` / `760×800` / `320×640`）での `BgmDeckHeader` 可視数 `<= 5`、全 5 ボタンの `WCAG_TARGET_MIN_PX`（`24.0` px）以上と非重複配置、ならびに最小デッキ高さ `deck_height_px = 96.0`（`DECK_HEIGHT_MIN_PX`）下での縦スクロールを含む全 5 操作への到達性とクリック操作性を検証する。
- 既存テストの追従（実装 PR 内で実施）:
  - `crates/voxid-gui/src/ui/ia.rs`: `adr0201_density_budgets_cover_all_regions` へ `BgmDeckHeader` の `max_always_visible_controls == 5` と `overflow_target == "bgm-deck-card"` 検証を追加する。
  - `crates/voxid-gui/tests/adr0086_bottom_deck_layout.rs`: `adr0086_i1_i2_a1_a2_two_column_geometry_and_narrow_wrap_in_gpui` の検査対象から `"bgm-more-trigger"` を外し、`"bgm-mode-instant"`、`"bgm-mode-fade"`、`"bgm-fade-dec"`、`"bgm-fade-inc"` を追加する。
  - `crates/voxid-gui/tests/adr0201_ia_density_budgets.rs`: `BGM_DECK_HEADER_CANDIDATES` から `"bgm-more-trigger"` を削除する（残り 5 件、`<= 5` を検証）。
  - `crates/voxid-gui/tests/adr0204_restore_top_bar_controls.rs`: `adr0204_i3_a3_top_bar_density_budget_11_normal_and_14_with_bonus` の `BgmDeckHeader` 期待値を `2` → `5` へ更新する。
  - `crates/voxid-gui/tests/adr0209_gui_asset_drop_bgm_se.rs`: `adr0209_i6_a4_deck_drop_preserves_header_density_and_hover_constraints` の `bgm_header_candidates` から `"bgm-more-trigger"` を除き、復帰 4 操作を含めた `<= 5` 検証へ更新する。
  - `crates/voxid-gui/tests/adr0211_gui_recorded_default_loop.rs`: `adr0211_i3_i5_a3_existing_oneshot_config_and_se_pad_remain_unchanged` の `expected_limits` で `(UiRegionId::BgmDeckHeader, 2, 0, 0)` を `(UiRegionId::BgmDeckHeader, 5, 0, 0)` へ更新する。
- 手動確認（`A3`）: メンテナーが実機 GUI ウィンドウで `bgm-deck-card` の視認性と 1 クリック操作を確認する。

## トレードオフ

`bgm-more-trigger` と `bgm-more-menu` を廃止して遷移 4 操作と `{fade_sec:.1}s` 表示を `bgm-deck-card` に戻すと、左カードの固定ボタン数は `2` 件から `5` 件へ増え、カード縦幅も操作行 `1` 行分だけ高くなる。
しかし、配信中に頻繁に参照および変更する `Instant` / `Fade` 状態とフェード秒数を `"..."` の中に隠す認知負荷と操作手数の増大の方が大きい。
さらに、`bgm-deck-play` を `bgm_controls` 行に統合して `4` 段構成（`ce32da0^` 構造）へ揃えることで、操作行の分離による縦幅増と視線移動を抑えつつ、他の 7 リージョンの段階的開示ルールも維持できる。

## 参考文献

- `voxid` [ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
- `voxid` [ADR 0058: 対応する LoopAudio / SeQueue 入力がない場合の BGM デッキ・SE パッド無効化](0058-disable-bgm-se-when-no-matching-input.md)
- `voxid` [ADR 0086: 下部 BGM/SE デッキのモック準拠左右 2 カラムカードレイアウト](0086-bottom-deck-two-column-mockup-layout.md)
- `voxid` [ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- `voxid` [ADR 0198: WCAG 2.2 コントラスト比および非色依存表現と OBS パスワード貼り付け対応](0198-wcag-contrast-color-independence-and-password-paste.md)
- `voxid` [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- `voxid` [ADR 0204: トップバーの汎用 More メニュー廃止と各コントロールの元配置への復帰](0204-restore-top-bar-controls-from-more-menu.md)
- `voxid` [docs/specifications.md](../specifications.md)
- `voxid` [docs/mockups/README.md](../mockups/README.md)
