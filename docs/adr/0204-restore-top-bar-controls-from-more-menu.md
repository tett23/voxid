# ADR 0204: トップバーの汎用 More メニュー廃止と各コントロールの元配置への復帰

Status: superseded-pending {"changes":[{"part":"調査した事項 (BgmDeckHeader: 2), 実装すること / 2. (BgmDeckHeader: 2 と他 7 リージョン不変宣言), 実装しないこと (BgmDeckHeader 上限緩和抑止および OverflowMenuFrame 継続使用対象への BgmDeckHeader 記載), 不変条件 / I3 (他 7 リージョン上限), 受けいれ条件 / A3 (他 7 リージョン予算不変前提), テスト設計 (adr0204_i3_a3_top_bar_density_budget_11_normal_and_14_with_bonus の BgmDeckHeader == 2 前提)","by":["docs/adr/0212-restore-bgm-deck-transition-controls.md"],"kind":"replace"}],"depends":["docs/adr/0047-prominent-foley-rec-button-and-recorded-category.md","docs/adr/0096-top-bar-right-align-recording-transport.md","docs/adr/0167-multiple-configuration-profiles.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md"]}

## 文脈

[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) は、トップバーの常時表示要素数を `8` 件以下に抑えるため、`snapshot-cycle`、`config-profile-selector`、`howling-guard-mode`、`recording-target-link`、`rec-edit-latest`、および `demo-source-toggle` を汎用オーバーフローメニュー `top-bar-more`（`More (...)` ボタン）配下の `top-bar-more-menu` へ格納した。
しかし、汎用的な `"More"` というラベルだけではメニュー内にどの機能や状態表示が入っているかを画面から推測できず、現在のスナップショット名、構成プロファイル名、ハウリングガードの動作モード、および録音ターゲット先を常時視認できなくなった。

指示者は、`"More"` だけでは中身を推測できないため、これらの項目をトップバーの元の場所へ戻す判断を下した。
一方で、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) が導入した `audio-status-label` の簡潔表記（`ACTIVE | 48 kHz | 14 ms | CPU: X.X%`、内部メトリクスのホバーおよび `Details / Advanced` への段階開示）と、トップバー以外の 7 リージョンの常時表示上限および段階的開示の方針には問題がなく、維持すべきである。

そのため本 ADR では、`top-bar-more` および `top-bar-more-menu` を廃止して 6 項目をトップバーの左側コントロール群 `left_controls` および右寄せの録音操作群 `recording-transport` の元の位置へ戻し、`recording-transport` の無枠コンテナ（PR #71 導入済み）を維持しつつ `REGION_DENSITY_BUDGETS` の `TopBar` 上限のみを実態に合わせて改定する設計を定める。

## 調査した事項

`main`（コミット `65c29df`、PR #71 マージ済み）作業ツリーの `crates/voxid-gui/`、関連 ADR、および文書を調査し、現行実装とテストの依存箇所を確認した。

### 1. 現行 `top_bar.rs` と `top-bar-more-menu` の実装構造

`crates/voxid-gui/src/app/views/top_bar.rs:250-749` の `render_top_bar` は、上段 `top-bar-controls`（`left_controls` と `recording-transport`）と下段 `top-bar-status-row` の 2 段で構成されている。
現在 `left_controls`（`top_bar.rs:306-460`）には、非対話のロゴ（`render_vox_monogram_icon` と `"voxid"`）に続いて `profile-cycle`、`master-bypass`、`os-output-mute-toggle`、条件付きの `guard_badge`（非対話 `div`）および `howling-guard-reset`、`settings-toggle`、`toggle-right-pane`、ならびに `top-bar-more` が並び、`BrowserDemo` 時には非対話の `"ブラウザ試用モード"` と `banner_notice` が追加される。

右寄せの `recording-transport`（`top_bar.rs:467-556`）は、PR #71（`65c29df`）により `.px_2().py(px(3.0)).rounded_md().border_1().border_color(rgb(BORDER_SUBTLE)).bg(rgb(BG_TRACK))` がすでに除去された無枠コンテナ（`top_bar.rs:467-473`）であり、内部に `recording-toggle`（`BrowserDemo` 時は `demo-audio-toggle` へ置換）と条件付き非対話の `recording_status_notice` を含む。
この無枠コンテナ構成を維持したまま内側へボーダー付きの `recording-target-link` や条件付きボタン群を戻せば、外枠と内枠が二重に重なる問題を再発させずに配置できる。

下段の `top-bar-status-row`（`top_bar.rs:585-748`）は、条件付きの `render_loading_indicator`（`top_bar.rs:879-926`、500 ms 超のキャンセル可能待機時のみ過渡的に `loading-cancel-btn` を含む）、`audio-status-label`（`top_bar.rs:597-695`）、条件付きの `group-sync-conflict-badge`（`top_bar.rs:696-727`）、ならびに非対話の `top-bar-high-latency-warning`（`top_bar.rs:728-737`）と `top-bar-error-banner`（`top_bar.rs:738-747`）を持つ。
`audio-status-label` は `format_compact_audio_status_label`（`top_bar.rs:270-274`）と `format_audio_status_details`（`top_bar.rs:275`）により平時簡潔表示を維持している。

`render_top_bar_more_menu`（`top_bar.rs:931-1053`）と `crates/voxid-gui/src/app/mod.rs:905-907` は `top-bar-more-menu` の描画を受け持ち、次の 6 個の対話要素を格納している。

- `snapshot-cycle`（`Snapshot: ...`、`top_bar.rs:955-961`）
- `config-profile-selector`（`Config: ...`、`top_bar.rs:964-969`）
- `howling-guard-mode`（`Guard: ...`、`top_bar.rs:972-985`）
- `recording-target-link`（`Target: ...`、`Role::Link`、`Settings -> Recording` 遷移、`top_bar.rs:987-1020`）
- `rec-edit-latest`（条件付き: `!recording_active && recording_output_path.is_some()`、現行ラベル `"Edit Latest Recording"`、`top_bar.rs:947-949, 1022-1032`）
- `demo-source-toggle`（条件付き: `is_browser_demo`、`top_bar.rs:1034-1050`）

また、`top_bar.rs:331-346` の `master-bypass` は `pill_button`（`crates/voxid-gui/src/ui/controls.rs:433-454` の `button_scaled` 経由）を呼び出しているが `.debug_selector(...)` を付けていないため、`adr0201_ia_density_budgets.rs` の `debug_bounds` 集計では `master-bypass` が 1 件欠落する状態にあることを確認した。

### 2. 復帰後の `TopBar` 対話要素数の実描画内訳

`top-bar-more` を廃止して上記 6 項目を元の場所へ戻した場合の `TopBar` 対話要素数は、各状態において次のとおり確定する（500 ms 超のキャンセル可能待機中にのみ過渡的に出現する `loading-cancel-btn` を除く静的候補 16 種のうち実描画される件数）。

| 状態 | `left_controls` 内訳 | `recording-transport` 内訳 | `top-bar-status-row` 内訳 | 合計 |
| --- | --- | --- | --- | --- |
| 通常時（デスクトップ、正常、録音後パスなし、齟齬なし） | `snapshot-cycle`, `profile-cycle`, `config-profile-selector`, `master-bypass`, `os-output-mute-toggle`, `howling-guard-mode`, `settings-toggle`, `toggle-right-pane`（**8** 件） | `recording-toggle`, `recording-target-link`（**2** 件） | `audio-status-label`（**1** 件） | **11** 件 |
| 録音直後（デスクトップ、停止中かつ `recording_output_path` あり） | 通常と同じ（**8** 件） | 通常 2 件 + `rec-edit-latest`（**3** 件） | `audio-status-label`（**1** 件） | **12** 件 |
| `BrowserDemo` 通常時 | 通常と同じ（**8** 件） | `demo-audio-toggle`（`recording-toggle` 枠を置換）, `recording-target-link`, `demo-source-toggle`（**3** 件） | `audio-status-label`（**1** 件） | **12** 件 |
| 2 条件重畳時（デスクトップで `howling-guard-reset` + `rec-edit-latest` または `group-sync-conflict-badge`、あるいは `BrowserDemo` + `howling-guard-reset` または `group-sync-conflict-badge`） | `8` + 条件付き `howling-guard-reset` あり時 **9** 件 | `2` + `rec-edit-latest` または `demo-source-toggle` で最大 **3** 件 | `1` + 条件付き `group-sync-conflict-badge` あり時 **2** 件 | **13** 件 |
| 最大 3 条件重畳時（デスクトップで `howling-guard-reset` + `rec-edit-latest` + `group-sync-conflict-badge`、または `BrowserDemo` で `howling-guard-reset` + `demo-source-toggle` + `group-sync-conflict-badge`） | `8` + `howling-guard-reset`（**9** 件） | `2` + 排他的な `rec-edit-latest` または `demo-source-toggle`（**3** 件） | `1` + `group-sync-conflict-badge`（**2** 件） | 最大 **14** 件 |

なお、`rec-edit-latest`（`!is_browser_demo` 時のみ）と `demo-source-toggle`（`is_browser_demo` 時のみ）は描画条件が互いに排他であるため、両者が同一フレームに同時出現することはない。
一方、`howling-guard-reset`、`group-sync-conflict-badge`、および排他的な `rec-edit-latest` または `demo-source-toggle` の 3 条件はそれぞれ独立した状態フラグで決まるため、同一フレームで最大 `+3` 件重畳し得る。
したがって、`TopBar` の既定予算は通常時 `11` 件、条件付きボーナス `max_abnormal_bonus = 3` で最大 `14` 件（`11 + 3`）として確定するのが実装と矛盾しない。

### 3. 関連モジュール、ADR、および既存テストへの影響

`crates/voxid-gui/src/ui/ia.rs:74-131` の `REGION_DENSITY_BUDGETS` では、`TopBar`（`75-81` 行目）が `max_always_visible_controls: 8`、`max_abnormal_bonus: 2`、`overflow_target: "top-bar-more"` に設定されており、同ファイルの単体テスト `adr0201_density_budgets_cover_all_regions`（`256-263` 行目）が `8` と `2` を検証している。
他の 7 リージョン（`SidebarHeader: 4`, `CenterToolbar: 4`, `WaveformToolbar: 8`, `NodeEditorToolbar: 8 + 3`, `BgmDeckHeader: 2`, `SeQueuesHeader: 2`, `ModalPrimaryActions: 3 + 1`、`ia.rs:82-130`）には `More` に隠した状態ラベルの問題がなく、変更は不要である。

既存テストでは、次の 6 箇所が `top-bar-more` または `TopBar` 上限 `8` を直接前提としていることを確認した。

- `crates/voxid-gui/tests/adr0201_ia_density_budgets.rs:116-134, 245-249, 309-321, 675-690`: `TOP_BAR_CANDIDATES` に `"top-bar-more"` を含み、`BrowserDemo` 時も `<= max_always_visible_controls` を検証し、`I5` 排他テストが `"top-bar-more"` をクリックしている。
- `crates/voxid-gui/tests/adr0203_settings_capture_policy.rs:32-50, 93-96`: ローカルの `TOP_BAR_CANDIDATES` に `"top-bar-more"` を含み、`TopBar` 上限以下を検証している。
- `crates/voxid-gui/tests/adr0047_rec_button_and_category.rs:183-211`: `recording-target-link` が初期状態で非表示であり `"top-bar-more"` 経由で開くことを検証している。
- `crates/voxid-gui/tests/adr0167_config_profile_selector.rs:53-62`: `config-profile-selector` が初期状態で非表示であり `"top-bar-more"` 経由で開くことを検証している。
- `crates/voxid-gui/tests/adr0178_overlay_frames.rs:463-653`: モーダル背景の入力遮断を確かめる対象要素として `"top-bar-more"` を参照している。
- `crates/voxid-gui/src/app/state.rs:257`: `ContextMenuState::Overflow` のドキュメントコメントに `top-bar-more` の例示がある。

文書側では、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)（`28`, `88`, `107`, `124`, `265`, `275-277`, `289`, `300`, `304` 行目）、`main` の [docs/specifications.md](../specifications.md)（`296` 行目）の上部バー節、および `main` の [docs/mockups/README.md](../mockups/README.md)（`57-67` 行目）の「情報設計と段階的開示（増築防止原則）」節が `top-bar-more` と `TopBar` 上限 `8` を前提としている。

## 実装すること

### 1. `top-bar-more` 廃止とトップバー元の配置への復帰

`crates/voxid-gui/src/app/views/top_bar.rs` および `crates/voxid-gui/src/app/mod.rs` から `top-bar-more` トリガー、`top-bar-more-menu` 分岐（`app/mod.rs:905-907`）、および `render_top_bar_more_menu`（`top_bar.rs:931-1053`）を削除し、格納していた 6 項目をトップバーの元の場所へ戻す。
同時に、`app/state.rs:257` のコメントから `top-bar-more` の言及を除く。

`left_controls` には、ロゴ（`render_vox_monogram_icon(24.0)` と `"voxid"`）に続けて次の 8 個の常時表示コントロール（および 1 個の異常時コントロール）を [ADR 0096](0096-top-bar-right-align-recording-transport.md) および [ADR 0167](0167-multiple-configuration-profiles.md) 準拠の元の並びで配置する。

1. `snapshot-cycle`（`"Snapshot: <name>"`、`pill_button`、`debug_selector("snapshot-cycle")`、`cycle_snapshot()`）
2. `profile-cycle`（`"Profile: <name>"`、`pill_button`、`debug_selector("profile-cycle")`、`cycle_profile()`）
3. `config-profile-selector`（`"Config: <name>"`、`pill_button`、アクティブ判定 `self.config_profile_menu_open`、`debug_selector("config-profile-selector")`、`toggle_config_profile_menu()`）
4. `master-bypass`（`"Bypass: ON"` / `"Bypass: OFF"`、`pill_button`、アクティブ判定 `bypass_active`、`debug_selector("master-bypass")` を付与、`apply_master_bypass()`）
5. `os-output-mute-toggle`（`os_mute_label`、`pill_button`、`debug_selector("os-output-mute-toggle")`、`toggle_os_output_mute()`）
6. `howling-guard-mode`（`guard_label`、`pill_button`、アクティブ判定 `guard_tripped`、`debug_selector("howling-guard-mode")`、`apply_howling_protection_mode()`）
7. 条件付き（`guard_badge` 存在時のみ）: 非対話の `guard_badge` と `howling-guard-reset`（`"Reset"`、`pill_button`、`debug_selector("howling-guard-reset")`、`apply_reset_howling_guard()`）
8. `settings-toggle`（`"Settings"`、`pill_button_with_icon`、`debug_selector("settings-toggle")`、`toggle_settings_panel()`）
9. `toggle-right-pane`（`right_label`、`pill_button_with_icon`、`debug_selector("toggle-right-pane")`、`state.toggle_right_pane()`）

右寄せの `recording-transport` は、`top-bar-controls` の `.justify_between()`（[ADR 0096](0096-top-bar-right-align-recording-transport.md)）および PR #71（`65c29df`）で導入済みの無枠コンテナ構成（`.id("recording-transport").debug_selector(|| "recording-transport".to_string()).flex_shrink_0().flex().items_center().gap_2()`、`top_bar.rs:467-473`）を維持し、外枠二重化を招く `.border_1()`、`.border_color(rgb(BORDER_SUBTLE))`、`.bg(rgb(BG_TRACK))`、`.rounded_md()`、およびコンテナ余白（`.px_2().py(px(3.0))`）を再追加しない。
その内部には次の要素を左から順に配置する。

1. `recording-toggle`（デスクトップ時、`"REC"` / `"Stop (...)"`）または `demo-audio-toggle`（`BrowserDemo` 時、`"Start Audio"` / `"Audio Running"`、`ADR 0201` の置換枠を維持）
2. `recording-target-link`（`"Target: Monitor"` / `"Target: In <id>"` / `"Target: Bus <id>"`、`Role::Link`、`accessibility_id("recording-target-link")`、`debug_selector("recording-target-link")`、`WCAG_TARGET_MIN_PX` 最小寸法、フォーカスリングおよびインタラクティブフィードバック付き、`.w_full()` なしのインライン配置でクリック時に `set_settings_tab(SettingsTab::Recording); open_settings_panel()`）
3. 条件付き（`!is_browser_demo && !status.recording_active` かつ `status.recording_output_path.is_some()` のとき）: `rec-edit-latest`（ラベルは現行 `top-bar-more-menu` 内 `top_bar.rs:1024` の `"Edit Latest Recording"` から `"Edit Latest"` へ短縮、`pill_button`、`debug_selector("rec-edit-latest")`、`open_foley_editor_for_path(...)`）。`recording-transport` 内で `recording-toggle` と `recording-target-link` に隣接配置されるため録音対象であることが文脈から自明であり、旧仕様（[ADR 0096](0096-top-bar-right-align-recording-transport.md) および `docs/specifications.md:321`）の `"Edit Latest"` 表記と一致させつつ狭幅ウィンドウでの折り返しおよび横幅圧迫を抑えるために短縮を採用する。
4. 条件付き（`is_browser_demo` のとき）: `demo-source-toggle`（`"Source: Mic"` / `"Source: Sample"`、`pill_button`、`debug_selector("demo-source-toggle")`）
5. 条件付き: `recording_status_notice`（非対話テキスト）

下段 `top-bar-status-row` の `audio-status-label` は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の簡潔表記（`format_compact_audio_status_label` による `"ACTIVE | 48 kHz | 14 ms | CPU: X.X%"`、`None` や非有限値時は `"CPU:"` 省略）および `Details / Advanced` とホバーへの詳細移動（`format_audio_status_details`）を一切変更せずに維持する。

### 2. `REGION_DENSITY_BUDGETS` の `TopBar` 上限改定と 7 リージョンの維持

`crates/voxid-gui/src/ui/ia.rs` の `REGION_DENSITY_BUDGETS` において、`UiRegionId::TopBar` のエントリのみを次のとおり改定する。

- `max_always_visible_controls`: `8` → **`11`**
- `max_abnormal_bonus`: `2` → **`3`**（異常状態の `howling-guard-reset` と `group-sync-conflict-badge`、および互いに排他な録音直後の `rec-edit-latest` または `BrowserDemo` の `demo-source-toggle` の最大 3 条件重畳を含め最大 **`14`** 件、`11 + 3`）
- `max_selection_bonus`: `0` を維持
- `overflow_target`: `"top-bar-more"` → **`"settings-toggle"`**（汎用 `More` メニューを廃止したため、低頻度設定の収容先を `Settings` モーダルおよび `Audio Status` モーダルとする）

他の 7 リージョン（`SidebarHeader: 4`, `CenterToolbar: 4`, `WaveformToolbar: 8`, `NodeEditorToolbar: 8 + 3`, `BgmDeckHeader: 2`, `SeQueuesHeader: 2`, `ModalPrimaryActions: 3 + 1`）の上限値、`overflow_target`、および [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の段階的開示方針は一切変更しない。

### 3. [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 増築防止チェックへの適合

本 ADR は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節が必須とする増築防止チェック項目を以下のとおり記録する。

1. **追加要素の `UiTier`**: トップバーへ復帰する `snapshot-cycle`、`profile-cycle` と対になる `config-profile-selector`、`howling-guard-mode`、`recording-target-link`、`rec-edit-latest`、および `demo-source-toggle` は、いずれも配信中および収録中に現在の状態と対象を一目で識別する必要のある状態付き操作として `Primary` へ再分類する。
2. **対象リージョンの常時表示上限**: 本 ADR で `TopBar` の `max_always_visible_controls` を `11`（`max_abnormal_bonus = 3` 込み最大 `14`）へ改定し、復帰後の実描画件数（通常 `11` 件、録音直後および `BrowserDemo` 通常 `12` 件、2 条件重畳 `13` 件、3 条件重畳最大 `14` 件）は改定後上限に収まる。残り 7 リージョンは **0 件増** である。
3. **収容先または削減対象**: 中身を推測できない `top-bar-more` トリガー 1 件と `top-bar-more-menu` を削除し、状態付き 6 項目はトップバーの元の場所へ直接戻す一方、内部メトリクス（`buf:`..`asrc:`）や詳細設定は引き続き `audio-status-label` ホバー、`Details / Advanced`、および `Settings` タブへ収容する。

### 4. [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の部分 `superseded` 予定と関連文書の最小更新

本 ADR の実装 PR 時に、`docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md` のステータス行へ次の部分置換（`superseded` / `superseded-pending`）を適用する予定である（本提案時点では既存 ADR を変更しない）。

| 対象 ADR | 現ステータス（`main`） | 置換予定の `part` | 維持する部分 |
| --- | --- | --- | --- |
| [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) | `accepted-pending` | `実装すること / 2. 「1 つの設定と状態につき 1 つの正本 UI」原則（重複の引き算） (recording-target-link の top-bar-more 収容), 実装すること / 3. 常時表示の密度上限（Budget / Guardrail、増築防止ルール） (TopBar 上限 8->11, 最大 10->14, top-bar-more 廃止), 実装すること / 4. 主要画面の引き算および再配置プラン（段階移行 PR 分割） (PR 2 の top-bar-more 整理と 8 件以下), 不変条件 (I1 の TopBar <= 8 および異常時 <= 10), 境界表 (TopBar 上限 8 および 10), 受けいれ条件 (A1 の TopBar 上限前提), テスト設計 (adr0201_i1_a1 および adr0201_i5_a4 の TopBar と top-bar-more 前提)` | `UiTier` 3 階層、単一正本原則（`I2`）、`audio-status-label` 簡潔表記（`I3`, `A3`）、`NodeEditorToolbar` `+ Add Node ▾`（`I4`）、`OverflowMenu`、`CollapsibleDetails`、および `AddNodePaletteMenu` の共通部品と排他規則（`I5`）、ならびに `TopBar` 以外の 7 リージョンの上限値すべて |

あわせて、実装 PR 時に次の 2 つのドキュメントを更新する。

- [docs/mockups/README.md](../mockups/README.md)（`main` `65-67` 行目、情報設計と段階的開示節）: `Overflow / More` への収容ルールに対して、**「中身を推測できない汎用 `More` へ、現在の状態（スナップショット名、構成プロファイル、ガード状態、録音対象等）を常時確認したい操作を隠さず、用途が分かるラベル付きトリガー（`+ Add`、`View` 等）または直接配置を優先する」** という最小注記を追加する。
- [docs/specifications.md](../specifications.md)（`main` `296` 行目、GUI 上部バー節）: `top-bar-more` / `top-bar-more-menu` の記述を削除し、`left_controls` 8 件と無枠 `recording-transport` 2 件および `audio-status-label` 1 件（通常 `11` 件、異常時、録音直後、および `BrowserDemo` 時の条件付きボーナス最大 `+3` で最大 `14` 件、過渡的な `loading-cancel-btn` を除く）へ更新し、本 ADR へのリンクを添える。

## 実装しないこと

- `audio-status-label` の簡潔表記（`"ACTIVE | 48 kHz | 14 ms | CPU: X.X%"`）を [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 以前の長い生メトリクス表記（`buf:.. dev:.. safe:.. graph:.. in_dev:.. asrc:..`）へ戻すこと。
- `TopBar` 以外の 7 リージョン（`SidebarHeader`、`CenterToolbar`、`WaveformToolbar`、`NodeEditorToolbar`、`BgmDeckHeader`、`SeQueuesHeader`、`ModalPrimaryActions`）の密度上限の緩和や `OverflowMenu` / `+ Add Node ▾` の廃止。
- `OverflowMenuFrame`、`overflow_menu_trigger`、および `ui/catalog.rs` の `overflow-menu` エントリ自体の削除（`WaveformToolbar`、`NodeEditorToolbar`、`BgmDeckHeader`、`SeQueuesHeader`、`SidebarHeader` では引き続き使用する）。
- `top-bar-controls` の `.justify_between()` 右寄せ配置（[ADR 0096](0096-top-bar-right-align-recording-transport.md)）や `BrowserDemo` における `recording-toggle` の `demo-audio-toggle` 置換（[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)）の変更。
- 提案段階での既存 ADR ファイル（`docs/adr/0201-*.md` 等）の書き換え。

## 型とデータ構造

`crates/voxid-gui/src/ui/ia.rs` の `REGION_DENSITY_BUDGETS` において、`UiRegionId::TopBar` エントリのみを次のとおり更新する（他 7 エントリおよび `RegionDensityBudget` 構造体定義は不変）。

```rust
// crates/voxid-gui/src/ui/ia.rs
    RegionDensityBudget {
        region: UiRegionId::TopBar,
        max_always_visible_controls: 11,
        max_abnormal_bonus: 3,
        max_selection_bonus: 0,
        overflow_target: "settings-toggle",
    },
```

## 不変条件

- `I1`: トップバー（`top-bar`）に `top-bar-more` および `top-bar-more-menu` は一切描画されず、`left_controls` に `snapshot-cycle`、`profile-cycle`、`config-profile-selector`、`master-bypass`、`os-output-mute-toggle`、`howling-guard-mode`、`settings-toggle`、`toggle-right-pane` の 8 要素がこの順で常時可視であり、かつ `recording-transport` に `recording-toggle`（`BrowserDemo` 時は `demo-audio-toggle`）および `recording-target-link` が常時可視である。
- `I2`: `recording-transport` は `top-bar-controls`（`justify_between()`）の右端へ配置される無枠の配置コンテナであり、`recording-target-link`（最小寸法 `WCAG_TARGET_MIN_PX = 24.0` px 以上、`Settings -> Recording` へ遷移）と条件付きの `rec-edit-latest`（ラベル `"Edit Latest"`）および `demo-source-toggle` を内包しつつ、外枠二重化の原因となるボーダーおよび背景スタイルを持たない。
- `I3`: `REGION_DENSITY_BUDGETS` における `TopBar` の既定常時可視対話要素数は `max_always_visible_controls`（`11`）以下であり、異常時、録音直後、および `BrowserDemo` 時の条件付き要素（`howling-guard-reset`、`group-sync-conflict-badge`、および互いに排他な `rec-edit-latest` または `demo-source-toggle` の最大 3 条件重畳）適用時は `max_always_visible_controls + max_abnormal_bonus`（`11 + 3 = 14`）以下である（ただし 500 ms 超のキャンセル可能待機中にのみ過渡的に描画される `loading-cancel-btn` は本集計対象から除外する）。他の 7 `UiRegionId` は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の上限値（`4 / 4 / 8 / 8(+3) / 2 / 2 / 3(+1)`）を厳守し、かつ `audio-status-label` は [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) `I3` の簡潔表記（`buf:`..`asrc:` 非含有）を維持する。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| デスクトップ標準 `1360x860`、正常稼働、録音後パスなし、齟齬なし | `top-bar-more` 不在、`left_controls` 8 件と `recording-transport` 2 件と `audio-status-label` 1 件の計 `11` 件（`<= 11`）が可視、`audio-status-label` に `buf:` 等が含まれない、他 7 リージョンも既存上限以下 | `I1, I2, I3` |
| デスクトップ狭幅（`680x720` および `960x640`、正常稼働、録音後パスなし、齟齬なし） | `top-bar-controls` と `top-bar-status-row` が水平はみ出しや要素クリップなしに折り返し、`TopBar` 合計 `11` 件（`<= 11`）が可視で操作可能である | `I1, I2, I3` |
| デスクトップ停止中かつ `recording_output_path = Some(...)`（録音直後） | `recording-transport` に `recording-toggle`、`recording-target-link`、`rec-edit-latest`（`"Edit Latest"`）の 3 件が並び、`TopBar` 合計 `12` 件（`<= 14`） | `I2, I3` |
| `BrowserDemo` モード（`960x640` および `2200x860`） | `demo-audio-toggle`、`recording-target-link`、`demo-source-toggle` が `recording-transport` に並び（`recording-toggle` と `rec-edit-latest` は不在）、`TopBar` 合計 `12` 件（`<= 14`）かつ水平はみ出し 0 件 | `I1, I2, I3` |
| 3 条件重畳状態（デスクトップで `howling_tripped == true`、録音直後 `rec-edit-latest` あり、かつ `group_sync_conflict_count() > 0`、または `BrowserDemo` で `howling_tripped == true` かつ `group_sync_conflict_count() > 0`） | `howling-guard-reset`（`+1`）、排他的な `rec-edit-latest` または `demo-source-toggle`（`+1`）、および `group-sync-conflict-badge`（`+1`）がすべて重畳しても `TopBar` 合計 `14` 件（`<= 11 + 3`）以内に収まる（過渡的な `loading-cancel-btn` は集計除外） | `I3` |
| `recording-target-link` または `config-profile-selector` を直接クリック | `top-bar-more` を開かずにそれぞれ `Settings -> Recording` パネルと `config-profile-menu` が直ちに開く | `I1, I2` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` の GPUI テストで、`top-bar-more` および `top-bar-more-menu` が存在せず、`left_controls` 8 項目（`snapshot-cycle`〜`toggle-right-pane`）と `recording-transport`（`recording-toggle` / `demo-audio-toggle`、`recording-target-link`、条件付き `rec-edit-latest` / `demo-source-toggle`）が常時視認可能かつ直接クリックで機能することを自動検証できる。
- `A2`: 構造検査およびレイアウトテストで、`recording-transport` が外枠ボーダーや背景を持たない無枠コンテナとして右寄せ（`justify_between`）を維持し、狭幅（`680x720` / `960x640`）でもはみ出さずに折り返すことを自動検証できる。
- `A3`: 単体テストおよび GPUI テストで、`TopBar` 予算が `11`（`max_abnormal_bonus = 3` 込み `14`、過渡的な `loading-cancel-btn` 除外）、他 7 リージョン予算が [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) から不変、かつ `audio-status-label` 簡潔表記（`ADR 0201 I3`）が維持されることを自動検証でき、`cargo test -p voxid-gui` が全件通過する。
- `A4`: メンテナーが実機 GUI を起動し、トップバー上でスナップショット、構成プロファイル、ハウリングガード、および録音ターゲットが `More` なしで直接読み取れること、ならびに `recording-transport` が外枠の二重罫線のない無枠コンテナとして維持されていることを目視確認する。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0204_i<番号>_<内容>` および `adr0204_a<番号>_<内容>` とする。

- `crates/voxid-gui/tests/adr0204_restore_top_bar_controls.rs`（新規結合テスト）:
  - `adr0204_i1_i2_a1_a2_top_bar_controls_restored_without_more_or_double_border`: `top_bar.rs` 内の `render_top_bar` 構造検査（`top-bar-more` / `render_top_bar_more_menu` 不在、`recording-transport` の無枠コンテナ維持として `border_1` / `BG_TRACK` の再追加がないこと）と、`1360x860` における `left_controls` 8 項目の左から右の `x` 座標順、`recording-transport` の右寄せ、`680x720` と `960x640` での水平はみ出しなし折り返し、`recording-target-link` 直接クリックでの `SettingsTab::Recording` 遷移、`config-profile-selector` 直接クリックでの `config-profile-menu` 展開、ならびに `rec-edit-latest`（`"Edit Latest"`）と `BrowserDemo` 時の `demo-audio-toggle` / `demo-source-toggle` 表示を検証する。
  - `adr0204_i3_a3_top_bar_density_budget_11_normal_and_14_with_bonus`: デスクトップ通常 `11` 件、録音直後 `12` 件、`BrowserDemo` `12` 件、3 条件重畳（デスクトップおよび `BrowserDemo` の最大 `14` 件）が `REGION_DENSITY_BUDGETS`（`11` / `14`）を満たすこと、過渡的な `loading-cancel-btn` を除外して集計すること、ならびに `audio-status-label` が `buf:` 等を含まない簡潔表記を維持することを検証する。
- 既存テストの追従（実装 PR 内で実施）:
  - `crates/voxid-gui/src/ui/ia.rs`: `adr0201_density_budgets_cover_all_regions` の `TopBar` 期待値を `max_always_visible_controls` `8` → `11` および `max_abnormal_bonus` `2` → `3` へ更新し、他 7 リージョンの値不変を維持する。
  - `crates/voxid-gui/tests/adr0201_ia_density_budgets.rs`: `TOP_BAR_CANDIDATES` から `"top-bar-more"` を除き、`adr0201_i1_a1_default_regions_stay_within_density_budgets` で通常時 `<= max_always_visible_controls`（`11`）、`browser_demo == true` および異常重畳時は `<= max_always_visible_controls + max_abnormal_bonus`（`14`）を検証し、`adr0201_i5_a4_overflow_and_palette_catalog_and_exclusivity` の `OverflowMenu` 排他確認対象を `"top-bar-more"` から `CenterPaneMode::NodeEditor` 下で描画される `"node-editor-view-trigger"`（または `"node-editor-chain-trigger"`）のみへ切り替える。
  - `crates/voxid-gui/tests/adr0203_settings_capture_policy.rs`: `TOP_BAR_CANDIDATES` から `"top-bar-more"` を除く。
  - `crates/voxid-gui/tests/adr0047_rec_button_and_category.rs` および `crates/voxid-gui/tests/adr0167_config_profile_selector.rs`: `top-bar-more` を開く手順を削除し、`recording-target-link` と `config-profile-selector` を直接クリックする検証へ更新する。
  - `crates/voxid-gui/tests/adr0178_overlay_frames.rs`: バックドロップ遮断検証の対象セレクタを `"top-bar-more"` から `"settings-toggle"` 等の常時表示トップバーボタンへ変更する。
- 手動確認（`A4`）: メンテナーが実機 GUI ウィンドウを開き、トップバーの可読性と `recording-transport` の無枠コンテナ維持を確認する。

## トレードオフ

`top-bar-more` を廃止して 6 項目をトップバーへ戻すと、通常時の `TopBar` 対話要素数は `8` 件から `11` 件へ増え、狭幅ウィンドウでは `top-bar-controls` の折り返しが起きやすくなる。
しかし、中身を推測できない汎用 `"More"` の中へ「現在どのスナップショットや構成プロファイルが有効か」「ハウリングガードと録音ターゲットがどう設定されているか」を隠す認知負荷と視認性低下のコストの方が大きい。
さらに、`TopBar` 以外の 7 リージョンの上限と `audio-status-label` の簡潔表記はそのまま維持し、`TopBar` のみ実態の `11`（最大 `14`）に限定することで、段階的開示の枠組みを崩さずに状態把握の即応性を回復できる。

## 参考文献

- `voxid` [ADR 0047: フォーリー録音用の目立つ REC ボタンと Recorded カテゴリの追加](0047-prominent-foley-rec-button-and-recorded-category.md)
- `voxid` [ADR 0096: トップバーの録音操作群の右寄せ配置への復帰](0096-top-bar-right-align-recording-transport.md)
- `voxid` [ADR 0167: 複数の構成プロファイル管理と宣言的切替](0167-multiple-configuration-profiles.md)
- `voxid` [ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- `voxid` [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- `voxid` [docs/mockups/README.md](../mockups/README.md)
- `voxid` [docs/specifications.md](../specifications.md)
