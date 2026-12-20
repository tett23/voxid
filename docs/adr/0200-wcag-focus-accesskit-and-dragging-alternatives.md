# ADR 0200: WCAG 2.2 AA キーボードフォーカス、AccessKit 連携、およびドラッグ代替操作の実装

Status: accepted-pending {"depends":["docs/adr/0056-wcag-target-size-typography-and-se-filter-layout.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0179-ui-control-hover-and-active-feedback.md","docs/adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md","docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md"]}

## 文脈

2026-12-20 に実施した WCAG 2.2 Level AA 監査（[2026-12-20-wcag-2-2-aa.md](../research/2026-12-20-wcag-2-2-aa.md)）により、`voxid-gui` にはスクリーンリーダー向けツリー露出、キーボードフォーカス移動、およびドラッグ操作の単一ポインタ代替に重大な欠落があることが判明した。
具体的には、macOS 実機のアクセシビリティツリー（AX）でウィンドウタイトルが空（`""`）かつアプリ内操作要素が 0 件であり、`Tab` と `Shift+Tab` によるフォーカス移動は `VoxidApp`、`Settings`、および `DegradedDiagnosis` の 3 画面すべてで 0 回であった。

加えて、ドラッグ操作に単一ポインタ代替を求める WCAG 2.2 達成基準 2.5.7（Dragging Movements）については、既存の DSP スライダーや Binaural パッドが代替手段を備える一方、4 領域に代替操作が存在しない。
該当する 4 領域は、Foley 波形範囲選択、ペイン分割ハンドル 4 箇所、サイドバーのチャンネル並び替えおよびグループ移動、ならびにノードエディタのキャンバス手動パン、ノードとグループの移動、およびグループ編入である。
また、既存の `-3` と `+3` のゲインボタン、`eq-{freq,gain,q}-{dn,up}`、および `asset-add-se-*` についても、実クリックを伴う自動結合テストが不足している。

そこで本 ADR では、`main`（`bfa64c7`）および依存中の `gpui 0.3.0` が実際に提供するアクセシビリティ API とフォーカス API を基盤とし、[root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) と [root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) に整合する形で、ウィンドウタイトルと AccessKit 連携、WCAG 2.4.11（Focus Not Obscured）準拠のフォーカス制御と `ToastBanner` 非被覆配置、および WCAG 2.5.7 の単一ポインタ代替操作を一括で規定する。

## 調査した事項

`main`（コミット `bfa64c7`、`crates/voxid-gui/src/` の実装内容は `1fd1af8` と同一）、[2026-12-20-wcag-2-2-aa.md](../research/2026-12-20-wcag-2-2-aa.md)、[root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)、[root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)、ならびに依存クレート `gpui 0.3.0` と `accesskit 0.24.1` の実ソースを調査し、以下の事実を確認した。

### 1. ウィンドウタイトルと `gpui 0.3.0` の AccessKit およびフォーカス API

`voxid-gui` のウィンドウ生成箇所は [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L211-L218)（`wasm_main`）、[main.rs](../../crates/voxid-gui/src/main.rs#L456-L463)（`CliOutcome::Catalog`）、および [main.rs](../../crates/voxid-gui/src/main.rs#L527-L540)（通常起動）の 3 箇所にある。
いずれの `WindowOptions`（[main.rs:212-215](../../crates/voxid-gui/src/main.rs#L212-L215)、[main.rs:457-460](../../crates/voxid-gui/src/main.rs#L457-L460)、[main.rs:528-532](../../crates/voxid-gui/src/main.rs#L528-L532)）も `..Default::default()` のみを渡しており、`titlebar` を設定していない。

`gpui-0.3.0/src/platform.rs:3020-3028` の `WindowOptions::default()` は `TitlebarOptions { title: Default::default(), .. }`（すなわち `None`）を返すため、`gpui-0.3.0/src/window.rs:1963-1965, 2049-2053` で初期 `accesskit::Role::Window` ルートノードにラベルが設定されない。
一方、`WindowOptions::titlebar` への `Some(TitlebarOptions { title: Some("Voxid".into()), ..Default::default() })` 設定および `Window::set_window_title(&mut self, title: &str)`（`gpui-0.3.0/src/window.rs:3737-3740`）は、プラットフォームウィンドウタイトルと `A11y::window_title`（`gpui-0.3.0/src/window/a11y.rs:483-486`）の両方を同時に更新する。

`gpui 0.3.0` が `StatefulInteractiveElement`（`gpui-0.3.0/src/elements/div.rs:1352-1560`）、`InteractiveElement`（`div.rs:811-849, 1341-1347`）、`TabStopMap`（`gpui-0.3.0/src/tab_stop.rs:104-127`）、および `Window`（`window.rs:3098-3117`）で公開する実在 API と制約は次のとおりである。

- **AccessKit ロールと属性（`Stateful<Div>` 必須）**: `.id(...)` により `GlobalElementId` を付与した `Stateful<Div>` 上でのみ、`.role(role: gpui::Role)`（`accesskit::Role`、ただし `Role::GenericContainer` は `debug_assert!` で禁止）、`.accessibility_id(id)`、`.aria_label(label)`、`.aria_description(desc)`、`.aria_keyshortcuts(shortcuts)`、`.aria_selected(bool)`、`.aria_expanded(bool)`、`.aria_toggled(gpui::Toggled)`、`.aria_numeric_value(f64)`、`.aria_min_numeric_value(f64)`、`.aria_max_numeric_value(f64)`、`.aria_numeric_value_step(f64)`、`.aria_value(str)`、`.aria_orientation(gpui::Orientation)`、および `.on_a11y_action(gpui::AccessibleAction, listener)` が利用できる。`Interactivity::write_a11y_info`（`div.rs:3718-3726`）は、クリックリスナを持つ要素へ `accesskit::Action::Click` を、フォーカス可能要素へ `accesskit::Action::Focus` を自動追加する。
- **フォーカスのタブ巡回とグループ折り返し API 不在**: `div().id(...)` に対して `.focusable().tab_stop(true)`（または `.tab_index(isize)`）を指定すると、`div.rs:2345-2360` で `InteractiveElementState::focus_handle` が生成および保持され、`div.rs:2673-2675` でフレームの `tab_stops` に登録される。外部から `FocusHandle` を渡す `.track_focus(&handle)` は `FocusHandle::new` 既定値 `tab_stop: false`（`window.rs:562`）をそのまま登録する。さらに `TabStopMap::next` と `TabStopMap::prev`（`tab_stop.rs:104-127`）および `Window::focus_next` と `Window::focus_prev`（`window.rs:3098-3117`）はウィンドウ全体の `nodes` 列を巡回して先頭や末尾へ折り返すだけであり、`gpui 0.3.0` には `.tab_group()` 内だけで折り返す API も、特定の `tab_group()` の先頭または末尾のタブストップを照会する API も存在しない。
- **`Tab` および `Shift+Tab` の自動バインド不在**: `gpui 0.3.0` 自体には `"tab"` や `"shift-tab"` キーを `window.focus_next(cx)` や `window.focus_prev(cx)` へ繋ぐ既定ディスパッチが存在しない。そのため、ルートビューおよびモーダル側のキーハンドラが `"tab"` を明示的に処理する必要がある。なお、`Enter` と `Space` キーによる `.on_click(...)` 発火は `div.rs:3137-3202` によりフォーカス中要素へ自動実装されている。
- **フォーカス可視リングとテスト支援**: `.focus_visible(|s| ...)`（`div.rs:1341-1347, 3553-3558`）は `focus_handle.is_focused(window) && window.last_input_was_keyboard()` のときだけスタイルを適用する。また `Styled::shadow(Vec<gpui::BoxShadow>)`（`gpui-macros-0.3.0/src/styles.rs:390`）でレイアウト寸法を変えない外周リングを描画でき、テスト時は `VisualTestContext::simulate_accessibility_activation()`（`gpui-0.3.0/src/app/test_context.rs:1068-1072`）と `Window::debug_a11y_tree_json()`（`window.rs:8046-8048`）で AccessKit ツリーを検査できる。

### 2. 現行 `voxid-gui` のフォーカス、モーダル、`ToastBanner`、および既存テスト制約

`voxid-gui` 全体で `.tab_stop`、`.focus_visible`、および `.role` の利用は 0 件であり、`VoxidApp` が持つ `FocusHandle` は `root_focus`、`picker_focus`、`asset_text_focus`、および `degraded_diagnosis_focus`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L322-L323, L372, L479)）とインラインリネーム用ハンドルに限られる。
[VoxidApp::render](../../crates/voxid-gui/src/app/mod.rs#L513-L631) は `root` へ `.track_focus(&self.root_focus)` を付けるのみで `Tab` と `Shift+Tab` を処理していない。

モーダルは全 10 箇所が [ModalFrame](../../crates/voxid-gui/src/ui/overlay.rs#L37-L202) または [ConfirmDialogFrame](../../crates/voxid-gui/src/ui/overlay.rs#L214-L300) を経由しているが、`.card_focus` または `.backdrop_focus` を渡しているのは 2 箇所のみである。
該当する 2 箇所は [render_settings_panel](../../crates/voxid-gui/src/app/views/settings.rs#L1752-L1779)（`.backdrop_focus(&self.asset_text_focus)`）と [render_degraded_diagnosis_modal](../../crates/voxid-gui/src/app/views/degraded_modal.rs#L455-L474)（`.card_focus(&self.degraded_diagnosis_focus)`）である。
残る 8 モーダル（[modals.rs](../../crates/voxid-gui/src/app/views/modals.rs#L419, L535, L577, L636)、[chain_ui.rs](../../crates/voxid-gui/src/chain_ui.rs#L476, L619, L878)、[foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L929)）にはフォーカス設定がなく、`ConfirmDialogFrame` は `card_focus` や `on_card_key_down` の転送メソッド自体を欠いている。

[ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs) では、`icon_button`（`:440-466`）と `small_toggle_disabled`（`:736-753`）に `active` 引数がなく、逆に `pill_icon_button`（`:709-733`）が `active: bool` 引数を持つ。
さらに、`icon_button`、`small_icon_toggle`（`:630-641`）、および `pill_icon_button` は現在テキストの `label` 引数を持たない。
一方、[top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L409-L446) の `settings-toggle`（`:409-430`、ラベル `"Settings"` at `:420`）と `toggle-right-pane`（`:432-446`、ラベル `right_label` at `:435`）は `pill_button_with_icon` で描画されるテキスト付きボタンであり、`RecordingToggleStyle::BrowserDemoDisabled`（[top_bar.rs:41, 556](../../crates/voxid-gui/src/app/views/top_bar.rs#L41)）は `recording-toggle` 向けの列挙値である。

[ToastBanner](../../crates/voxid-gui/src/ui/overlay.rs#L419-L501) は `.absolute().bottom(px(56.0)).right(px(20.0)).occlude()` で固定配置されており、[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L749-L751) がワークスペースの後に重ねて描画するため、右ペイン下部や `bottom-bgm-se-deck` 右端のフォーカス要素を完全に覆う恐れがある。
なお、[root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) が導入する `ReflowMode::SinglePane`（`viewport_w < 640.0` px）では `BGM / SE` がタブ化されるため、`deck-height-divider` が描画されない。

既存の回帰テストとして [adr0179_control_feedback.rs](../../crates/voxid-gui/tests/adr0179_control_feedback.rs#L274-L285) が、`ui/controls.rs`、`app/`、`node_editor/`、`chain_ui.rs`、および `foley_editor.rs` 全体で `.hover(` の直接呼び出し総数が `2` 箇所であることを文字列検査している。
そのため、新規ボタンは直接 `.hover(` を書かずに `ui/controls.rs` のヘルパを経由しなければならない。

### 3. 2.5.7 ドラッグ操作依存箇所、情報設計制約、および未テストクリック操作

監査で特定された単一ポインタ代替欠落 4 領域とクリック未検証箇所の実コード位置は次のとおりである。

1. **Foley 波形範囲選択**: [foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L1058-L1113) の `foley-editor-waveform` が `drag_anchor_frame` を用いた左ドラッグのみで `WaveformEditorSession::set_selection`（`:255`）を更新し、ボタンや数値入力での範囲指定を持たない。
2. **ペイン分割ハンドル 4 箇所**: [app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L742-L746)（`deck-height-divider`）、[app/views/waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1485-L1489)（`split-divider`）、[waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1528-L1532)（`eq-height-divider`）、および [app/views/sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L818-L822)（`inspector-height-divider`）は、`main`（`bfa64c7`）時点では [render_pane_height_divider](../../crates/voxid-gui/src/app/views/inspector.rs#L1693-L1726) により `PANE_DIVIDER_HEIGHT_PX`（`6.0` px、`:9`）と左ドラッグのみで実装されている。これに対し、[root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) は `PANE_DIVIDER_HIT_HEIGHT_PX = 24.0`（`PANE_DIVIDER_HEIGHT_PX` を `24.0` px へ一致）および `PANE_DIVIDER_VISUAL_HEIGHT_PX = 6.0` へ分離する設計を定めている。また、[root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) はペイン分割ステップ操作を常時表示ヘッダへ追加することを禁止し、分割境界のフォーカス時操作または `View ▾` メニューへ収容することを定めている。なお、[adr0084_sidebar_inspector_height.rs](../../crates/voxid-gui/tests/adr0084_sidebar_inspector_height.rs#L254) は初期 `inspector-scroll` 高さが `INSPECTOR_HEIGHT_DEFAULT_PX`（`280.0` px）± `1.5` px であることを検証し、[adr0086_bottom_deck_layout.rs](../../crates/voxid-gui/tests/adr0086_bottom_deck_layout.rs#L354-L357) は `deck-height-divider` が `bottom-bgm-se-deck` 直上にあることを検証している。
3. **サイドバーのチャンネル並び替えとグループ移動**: [app/channels.rs](../../crates/voxid-gui/src/app/channels.rs#L391-L443) に `assign_channel_group` と `reorder_channel` が実装済みであるにもかかわらず、[sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L125, L368, L440, L915) の `on_drop` からしか呼ばれておらず、[channel-context-menu](../../crates/voxid-gui/src/app/views/sidebar.rs#L1295-L1370) や [render_inspector](../../crates/voxid-gui/src/app/views/inspector.rs#L160-L216) に操作ボタンがない。
4. **ノードエディタのパン、ノード移動、およびグループ編入**: [node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L715, L761, L908, L1100) はキャンバス手動パンを左ドラッグと中ドラッグに、ノードとグループの移動を `dragging_endpoint` ドラッグに依存している。さらに [node-context-menu](../../crates/voxid-gui/src/node_editor/render.rs#L1277-L1357) は複数選択からの `Group Selected`（`:1325`）とグループからの `Remove from Group`（`:1336`）のみを持ち、[add_node_to_group_with_undo](../../crates/voxid-gui/src/node_editor/interaction.rs#L709-L718) を既存グループに対して単一クリックで呼ぶ導線がない。加えて、`insert_node_into_group`（[node_editor/layout.rs:328-370](../../crates/voxid-gui/src/node_editor/layout.rs#L328-L370)）は既存の別グループからの削除を行わない。また、グループ選択時は `selected_graph_group` が設定され `state.graph_selection` は `None` になる（`node_editor/interaction.rs:108-112`）が、[root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) は `node-inline-inspector`（`node_editor/render.rs:1448-1461`）を廃止して単一のノードインスペクタへ一本化し、`node-editor-toolbar` の常時表示上限を `8` 件以下とする。
5. **クリック自動テスト不足**: `-3` と `+3` のゲインボタン（`insp-gain-m` と `insp-gain-p` at [inspector.rs:438-479](../../crates/voxid-gui/src/app/views/inspector.rs#L438-L479)、`in-send-m-*` と `in-send-p-*` at [inspector.rs:760-793](../../crates/voxid-gui/src/app/views/inspector.rs#L760-L793)）、`eq-{freq,gain,q}-{dn,up}`（[app/views/eq.rs:845-951](../../crates/voxid-gui/src/app/views/eq.rs#L845-L951)）、および `asset-add-se-*`（[app/views/assets_sidebar.rs:582-590](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L582-L590)）は実描画後のクリック座標検証が不足している。

## 実装すること

### 1. ウィンドウタイトル設定と GPUI `0.3.0` AccessKit 連携

ウィンドウ作成時の全 3 箇所（[main.rs:212-215](../../crates/voxid-gui/src/main.rs#L212-L215)、[main.rs:457-460](../../crates/voxid-gui/src/main.rs#L457-L460)、[main.rs:528-532](../../crates/voxid-gui/src/main.rs#L528-L532)）で `WindowOptions::titlebar` に `Some(gpui::TitlebarOptions { title: Some("Voxid".into()), ..Default::default() })`（`--catalog` は `"Voxid UI Catalog"`）を設定し、あわせて [attach_window](../../crates/voxid-gui/src/app/lifecycle.rs#L11-L16) でも初回アタッチ時に `window.set_window_title("Voxid")` を呼ぶ。
これにより、実機起動と `#[gpui::test]` の双方で OS ウィンドウタイトルおよび `accesskit::Role::Window` ルートノードの `label` が `"Voxid"` となる。

共通 UI 部品（[ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs) および [ui/overlay.rs](../../crates/voxid-gui/src/ui/overlay.rs)）へ `gpui 0.3.0` の `StatefulInteractiveElement` メソッドを用いて AccessKit ロール、属性、およびアクションを配線する。

- **ボタンとトグルのロール分類（`ui/controls.rs`）**: `button_scaled`、`button_with_icon`、`button_disabled`、および `icon_button`（`active` 引数を持たない通常ボタン）には `.role(gpui::Role::Button)`、`.aria_label(...)`、および `.accessibility_id(id)` を設定する。状態値を持つ `toggle_button`、`on_off_toggle_button`、`small_toggle_with_icon`、`small_icon_toggle`、`pill_icon_button`（`active: bool` 引数を持つトグル用途）、および `route_column_toggle` には `.role(gpui::Role::Switch)`（または `Role::Button` と `.aria_toggled(gpui::Toggled::from(active))`）を付与し、現在状態を `Toggled::True` または `Toggled::False` で露出する。`active` 引数を持たない無効トグル `small_toggle_disabled(id, label)` には `.role(gpui::Role::Switch)`、`.tab_stop(false)`、および `.aria_label(label)` を設定し、`aria_toggled` は省略または `Toggled::False` とする。非ボタンの `status_badge` は `.role(gpui::Role::Status)` と `.aria_label(...)` を持つ。
- **アイコン専用部品の非空 `label` 契約（`ui/controls.rs`）**: `icon_button`、`small_icon_toggle`、および `pill_icon_button` の引数へ非空の `label: impl Into<SharedString>` を必須追加し、`debug_assert!(!label.is_empty())` で検証したうえで `.aria_label(label)` を設定する。あわせて `render_zoom_controls`（`controls.rs:957-1024`）内の `pill_icon_button` 呼び出しへ `"Zoom Out"` と `"Zoom In"` を渡す。
- **オーバーレイとメニュー（`ui/overlay.rs`）**: `ModalFrame` のカード要素には `.role(gpui::Role::Dialog)`（`ConfirmDialogFrame` は `.role(gpui::Role::AlertDialog)`）と `.aria_label(title)` を付与する。`ContextMenuFrame` には `.role(gpui::Role::Menu)` を設定し、メニュー項目ボタンへは `.role(gpui::Role::MenuItem)` を付与する。`ToastBanner` は `.role(gpui::Role::Status)` と `.aria_label(message)` を設定する。
- **ドメイン個別部品（`app/views/*`, `node_editor/*`, `foley_editor.rs`）**: アイコン専用ボタン（`loading-cancel-btn`, `se-search-clear`, `se-page-prev`, `se-page-next`, `zoom-out`, `zoom-in`, `foley-scroll-left`, `foley-scroll-right`, `asset-add-*`, 各種モーダル閉じるボタン）およびトップバーの `audio-status-label`、`recording-toggle`、`recording-target-link` へ英語の明確な `.aria_label(...)` を設定する。テキスト付き `pill_button_with_icon` である `settings-toggle`（`top_bar.rs:409-430`、`"Settings"`）と `toggle-right-pane`（`top_bar.rs:432-446`、`right_label`）は表示テキストと一致する `.aria_label(...)` を維持する。分割バー 4 箇所へは `.role(gpui::Role::Splitter)` と `.aria_orientation(gpui::Orientation::Horizontal)` を設定し、スライダー、数値ステッパー、および入力欄へも対応する `Role::Slider`（`.aria_numeric_value`, `.aria_min_numeric_value`, `.aria_max_numeric_value`, `.aria_numeric_value_step`）と `Role::TextInput` または `Role::SearchInput`（`.aria_value` と `.aria_placeholder`）を配線する。
- **AccessKit アクション応答**: `on_click` を持つ要素は GPUI が `accesskit::Action::Click` を自動登録するため、VoiceOver や NVDA の Press 操作はそのまま `on_click` に接続される。スライダーおよび数値ステッパーでは `.on_a11y_action(gpui::AccessibleAction::Increment, ...)` と `Decrement` も接続し、支援技術からの増減操作に応答する。

### 2. キーボードフォーカス（2.4.11）、フォーカストラップ、および `ToastBanner` 非被覆

`ui/tokens.rs` に高コントラストフォーカスリング定数 `FOCUS_RING_COLOR`（`0xffffff`、`TEXT_ON_ACCENT` と同値）および `FOCUS_RING_WIDTH_PX`（`2.0`）を定義し、`ui/accessibility.rs` に `WCAG_NON_TEXT_MIN_CONTRAST_RATIO: f64 = 3.0` と検証ヘルパ `meets_wcag_non_text_contrast` を追加する。
`0xffffff` は既存の全背景色トークン（`BG_WINDOW` `18.58:1`、`BG_PANEL` `17.23:1`、`BG_CARD` `15.52:1`、`BG_TRACK` `17.95:1`、`BG_TOGGLE_OFF` `14.00:1`、`BG_SELECTED` `6.70:1`、`BG_SELECTED_HOVER` `5.17:1`、`ACCENT_BLUE` `3.68:1`、`BG_DANGER` `8.31:1`）に対して最小 `3.68:1`（`>= 3.0:1`）を満たす。

`ui/controls.rs` に純粋ヘルパ `apply_focus_ring(el: Stateful<Div>, focusable: bool, tab_stop: bool) -> Stateful<Div>` を追加し、有効なインタラクティブ部品すべてに `.focusable().tab_stop(true)` と `.focus_visible(...)` を共通適用する。
`.focus_visible` 内ではレイアウト寸法を変えないため、`.border_color(rgb(FOCUS_RING_COLOR))` と `.shadow(vec![gpui::BoxShadow { color: rgb(FOCUS_RING_COLOR).into(), offset: gpui::point(gpui::px(0.0), gpui::px(0.0)), blur_radius: gpui::px(0.0), spread_radius: gpui::px(FOCUS_RING_WIDTH_PX) }])` を適用する。

一方、無効状態の部品（`button_disabled`, `small_toggle_disabled`, および `RecordingToggleStyle::BrowserDemoDisabled` 状態の `recording-toggle`）は `.tab_stop(false)` とし、キーボード到達対象から除外する。
また、直接 `.hover(` を書かずに `ui/controls.rs` の既存フィードバック経路を保ったままフォーカス装飾を追加するため、[adr0179_control_feedback.rs](../../crates/voxid-gui/tests/adr0179_control_feedback.rs#L279-L281) の `.hover(` 件数不変条件（`2` 箇所）は維持される。

`VoxidApp` のルートキーハンドラ（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L552-L631)）および `ModalFrame` には、`Tab` と `Shift+Tab` による移動およびモーダルフォーカストラップを実装する。
テキスト入力中の誤動作や `OverlayState` の二重操作を防ぐため、遷移規則は次のとおりとする。

1. **通常画面の `Tab` と `Shift+Tab`**: ルートの `.on_key_down` で `event.keystroke.key.as_str() == "tab"`（かつ `!control && !platform && !alt`）を捕捉し、`shift` が偽なら `window.focus_next(cx)`、真なら `window.focus_prev(cx)` を呼び、`cx.notify()` と `cx.stop_propagation()` を実行する。
2. **全 10 モーダルの `ModalFocusHandles` 統一と明示リングによるフォーカストラップ**: `ConfirmDialogFrame` へ `.card_focus`、`.backdrop_focus`、`.on_card_key_down`、`.on_backdrop_key_down`、および `.viewport_size` の転送メソッドを追加し、`VoxidApp` に `ModalFocusHandles` を持たせる。`ModalFrame::build()` は `card` へ `.track_focus(&card_focus)` を適用し、各モーダルは描画順に並べた操作要素の `Vec<gpui::FocusHandle>`（明示的モーダルフォーカスリング）を `ModalFocusHandles` に保持する。モーダル専用のキーハンドラ `step_modal_focus(ring, &card_focus, reverse, window, cx)` は、リング内の現在位置を基準に次要素（`reverse` 時は前要素）へ `window.focus(..., cx)` で移すか、`window.focus_next` または `focus_prev` の実行後に `!card_focus.contains_focused(window, cx)` となった場合に `ring[0]`（順方向）または `ring[ring.len() - 1]`（逆方向）へフォールバック折り返しを行う（リングが空の場合は `card_focus` に留める）。
3. **入れ子遷移を含む開閉時のフォーカス退避と復帰**: `ModalFocusHandles` は単一の `Option` ではなくスタック `focus_restore_stack: Vec<gpui::FocusHandle>` を保持する。`active_overlay_kind()` が `OverlayKind::None` から非 `None` へ遷移したとき、および `Settings ↔ Consent` のように別のモーダルへ入れ子遷移したときに、遷移前のフォーカス先（`window.focused(cx)`）を `focus_restore_stack` へ `push` し、新しいモーダルの先頭タブストップ（または `card_focus`）へフォーカスを移す。モーダルが閉じて前段のモーダルまたは `OverlayKind::None` へ戻ったフレームでは、`focus_restore_stack.pop()` を順に検証して最初に `is_rendered(window)` が真となる要素へ復帰し、すべて無効（チャンネル削除後など）の場合は `&self.root_focus` へ復帰する。

`ToastBanner` の非被覆（WCAG 2.4.11）を保証するため、[ui/overlay.rs](../../crates/voxid-gui/src/ui/overlay.rs#L419-L501) に `ToastPlacement`（`BottomRight`, `TopRight`, `BottomLeft`, `TopLeft`, `Inline`）、`.placement(ToastPlacement)`、`.viewport_size(f32, f32)`、および純粋配置計算 `resolve_toast_placement` を導入する。
`VoxidApp::render`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L749-L751)）の `render_chain_toast` は `ToastPlacement::Inline` を用い、次のとおり両リフローモードで非オーバーレイ行へ配置する。

- **`ReflowMode::ThreePane`（`viewport_w >= 640.0` px）**: メイン 3 ペインワークスペースと `deck-height-divider` のあいだの非オーバーレイ行へ配置する。
- **`ReflowMode::SinglePane`（`viewport_w < 640.0` px、`320 × 640` 含む）**: `deck-height-divider` が描画されないため、`narrow-pane-tabs` の直下かつアクティブタブのスクロール領域の上にある非オーバーレイ行へ `.w_full().max_w_full()` とテキスト折り返し付きで配置する。

一方、`UiCatalogView` 等でオーバーレイ型の `ToastBanner`（`BottomRight` 既定）を用いる場合は、`resolve_toast_placement(viewport, toast_size, focused_bounds)` が `BottomRight -> TopRight -> BottomLeft -> TopLeft` の順で `focused_bounds` と完全に非交差（`!rect.intersects(focused)`）となる最初の角を選ぶ。
狭小画面ですべての角が交差する場合は、重複面積が最小かつ `focused_bounds` を包含しない角を選択する。

### 3. ドラッグ単一ポインタ代替（2.5.7）と未テストクリック操作の自動検証

欠落 4 領域のすべてに対し、既存のデータモデル、Undo 履歴、および永続化経路を再利用し、かつ [root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の増築防止ルールに適合する単一ポインタ操作を追加する。

#### `ADR 0201` 増築防止チェックと収容先マトリクス

本 ADR で追加する全操作要素の階層、常時表示上限、および収容先は次のとおりであり、メイン画面の常時表示領域（`top-bar`, `sidebar-header`, `waveform-toolbar`, `node-editor-toolbar`, `bottom-deck-header`）への常時ボタン増設は 0 件とする。

| 追加操作 | `UiTier` | 対象リージョン上限と増減 | 収容先（`ADR 0201` 準拠） |
| --- | --- | --- | --- |
| Foley 範囲入力と `±100 ms` ステップ | `Studio` | メイン画面 **0** 件増 | `FoleyEditor` モーダル内の選択範囲バー（`foley-selection-bar`） |
| ペイン分割 4 箇所のステップとリセット | `Studio` | ヘッダ常時 **0** 件増 | `View ▾` メニュー（`OverflowMenu`）とフォーカス時分割バーのキーボード操作 |
| チャンネル並び替えとグループ移動 | `Studio` | サイドバー常時 **0** 件増 | `channel-context-menu` および選択時 `inspector` |
| キャンバス手動パン（`ne-pan-*`） | `Studio` | `node-editor-toolbar` **<= 8** 維持（**0** 件増） | `View ▾` / ノードエディタのオーバーフローメニューとフォーカス時キャンバス矢印キー |
| ノードとグループの座標ステップ、およびグループ編入 | `Studio` | キャンバス常時 **0** 件増 | `node-context-menu`、`group-context-menu`、および `ADR 0201` 統合後の単一ノードおよびグループインスペクタ |

#### 4 領域の実装仕様とクリック検証

1. **Foley 波形範囲選択（[foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L1133-L1232)）**: ズームおよびスクロールバーの直下に選択範囲バー（`foley-selection-bar`）を追加する。具体的には、開始位置および終了位置の数値入力欄（`foley-sel-start-input`, `foley-sel-end-input`、秒単位 `f64` 入力で `Enter` 確定）、`±100 ms` ステップボタン（`foley-sel-start-minus`, `foley-sel-start-plus`, `foley-sel-end-minus`, `foley-sel-end-plus`）、ならびに `[Set Start]`（`foley-set-start`）、`[Set End]`（`foley-set-end`）、`[Select All]`（`foley-sel-all`）、および `[Clear]`（`foley-sel-clear`）ボタンを配置し、`WaveformEditorSession::set_selection_bounds_frames` 経由で `[0, working_frames.len()]` へ正規化およびクランプする。
2. **ペイン分割ハンドル 4 箇所（[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L1693-L1726), [bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs), [waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs), [eq.rs](../../crates/voxid-gui/src/app/views/eq.rs)）**: 4 箇所のドラッグバーは [root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) が定める `PANE_DIVIDER_HIT_HEIGHT_PX = 24.0` px（視覚線帯 `PANE_DIVIDER_VISUAL_HEIGHT_PX = 6.0` px）を維持し、`6.0` px へ戻さない。常時表示ヘッダへ 12 個の `-`/`+`/`Reset` ボタンは追加せず、同操作群（`deck-height-{down,up,reset}`, `split-ratio-{down,up,reset}`, `eq-height-{down,up,reset}`, `inspector-height-{down,up,reset}`）は `View ▾` メニュー（`OverflowMenu` ポップオーバー）内へ配置する。ステップ幅は `BottomDeckHeight` ±`32.0` px、`EqPanelHeight` ±`32.0` px、`InspectorHeight` ±`40.0` px、`SplitRatio` ±`0.10` とし、共通純粋関数 `step_pane_height_value` で各領域の既存クランプ関数（`clamp_split_ratio`, `clamp_eq_panel_height`, `clamp_deck_height`, `clamp_inspector_height`）を適用して `persist_ui_layout()` を呼ぶ。さらに 4 つの分割バー自体へ `.focusable().tab_stop(true)` と `.focus_visible(...)` を付与し、キーボードフォーカス中の `ArrowUp`、`ArrowDown`、および `Home` でも同じ関数を呼び出せるようにする。
3. **サイドバーのチャンネル並び替えとグループ移動（[sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L1295-L1370), [inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L160-L216)）**: `channel-context-menu` および選択中チャンネルの `render_inspector` に、`Move Up`（`ctx-ch-move-up` と `insp-ch-move-up`）、`Move Down`（`ctx-ch-move-down` と `insp-ch-move-down`）、およびグループ移動ボタン群（所属中なら `ctx-ch-ungroup` と `insp-ch-ungroup`、同方向の各グループごとに `ctx-ch-group-{gid}` と `insp-ch-group-{gid}`）を追加し、既存の `VoxidApp::reorder_channel` と `VoxidApp::assign_channel_group` を呼び出す。コンテキストメニューの高さクランプ値 `menu_h`（`sidebar.rs:1290`）は動的項目数に応じて算出し、ボタンのクリップを防ぐ。
4. **ノードエディタ操作（[node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L466-L508, L1277-L1447), [node_editor/inspector.rs](../../crates/voxid-gui/src/node_editor/inspector.rs#L1-L249)）**:
   - **キャンバス手動パン**: `node-editor-toolbar` へ 5 個の常時ボタンを増設せず、`ADR 0201` の常時上限 `8` 件以内を保つため、`ne-pan-left`, `ne-pan-up`, `ne-pan-down`, `ne-pan-right`, および `ne-pan-reset`（ステップ `64.0` ワールド px、`[GRAPH_PAN_MIN, GRAPH_PAN_MAX]` クランプと `persist_ui_layout()`）を `View ▾` メニュー（またはノードエディタツールバーのオーバーフローメニュー）内に配置する。あわせてキャンバス要素 `node-editor-canvas` へ `.focusable().tab_stop(true)` と矢印キーおよび `Home` によるパンを実装する。
   - **ノードとグループの座標ステップ移動**: `ADR 0201` により廃止される下部 `node-inline-inspector` は拡張せず、ノード選択時は統一された単一ノードインスペクタと `node-context-menu`、グループ選択時は同単一インスペクタ（グループ選択対応）と `group-context-menu` に `Move Left`, `Move Right`, `Move Up`, および `Move Down`（±`20.0` ワールド px、Undo 1 回記録と永続化）を配置する。グループ内ノード選択時は親グループの移動またはグループ内順序の `Move Up` と `Move Down` を行う。
   - **グループ編入と他グループからの移動規則**: `node-context-menu` および単一ノードインスペクタに、現在所属外の互換グループごとに `Add to Group: {name}`（他グループへ既に所属中なら `Move to Group: {name}`、`ctx-node-add-to-group-{gid}` と `insp-node-add-to-group-{gid}`）を追加する。新規メソッドは作らず既存の `VoxidApp::add_node_to_group_with_undo`（[node_editor/interaction.rs:709-718](../../crates/voxid-gui/src/node_editor/interaction.rs#L709-L718)）を再利用し、クロージャ内で対象ノードが別のグループに所属している場合は先に旧グループから除去して `layout_group_members` を更新してから `insert_node_into_group` を実行する（1 回の Undo で原子的に記録し、トポロジ制約 [ADR 0061](0061-node-editor-node-grouping-and-arity.md) または [ADR 0194](0194-endpoint-node-groups-without-in-or-out.md) に反する場合はエラーを `last_error` へ記録して変更全体をロールバックする）。
5. **クリック自動検証の追加**: `insp-gain-m`（`-3`）と `insp-gain-p`（`+3`）、`in-send-m-*` と `in-send-p-*`、`eq-freq-dn` / `eq-freq-up` / `eq-gain-dn` / `eq-gain-up` / `eq-q-dn` / `eq-q-up`、および `asset-add-se-*` に対する `#[gpui::test]` 実クリック検証を追加する。

## 実装しないこと

- 監査報告書の他達成基準（`1.4.3` コントラスト色変更、`1.4.4` 200% テキスト拡大と `rems` 化、`1.4.10` `320px` 幅 Reflow、`1.4.11` ボーダーと波形色の変更、`1.4.12` 行高とテキスト間隔、`2.5.8` 最小 `24×24px` ターゲット未達 8 箇所、`3.3.8` OBS パスワード欄の貼り付け許可、`1.4.1` `clip-*` 色のみ識別）の修正。これらは [root ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md) および [root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) で設計し実装する。
- 音声 DSP エンジン（`crates/voxid/src/engine/`）および IPC バイナリプロトコルの変更。
- GitHub Actions CI ワークフロー（`.github/workflows/ci.yml`）への WCAG 計測ジョブ追加（`wcag-2-2-aa` スキルおよび `dotfiles ADR 0129` により、手動検査に留める）。
- `ui/controls.rs` や `ui/overlay.rs` の既存 `debug_selector` 名の破壊的リネーム。

## 型とデータ構造

`crates/voxid-gui/src/ui/tokens.rs`、`ui/accessibility.rs`、`ui/controls.rs`、`ui/overlay.rs`、`app/state.rs`、`app/views/inspector.rs`、および `foley_editor.rs` に追加する主要定数と型シグネチャは次のとおりである。

```rust
// crates/voxid-gui/src/ui/tokens.rs
pub const FOCUS_RING_COLOR: u32 = TEXT_ON_ACCENT; // 0xffffff (>= 3.68:1 against all control bgs)
pub const FOCUS_RING_WIDTH_PX: f32 = 2.0;

// crates/voxid-gui/src/ui/accessibility.rs
pub const WCAG_NON_TEXT_MIN_CONTRAST_RATIO: f64 = 3.0;

#[must_use]
pub fn meets_wcag_non_text_contrast(fg: u32, bg: u32) -> bool;

// crates/voxid-gui/src/ui/controls.rs
pub fn icon_button(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
) -> gpui::Stateful<gpui::Div>;

pub fn small_icon_toggle(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div>;

pub fn pill_icon_button(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div>;

pub fn apply_focus_ring(
    el: gpui::Stateful<gpui::Div>,
    focusable: bool,
    tab_stop: bool,
) -> gpui::Stateful<gpui::Div>;

// crates/voxid-gui/src/ui/overlay.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastPlacement {
    #[default]
    BottomRight,
    TopRight,
    BottomLeft,
    TopLeft,
    Inline,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF32 {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[must_use]
pub fn resolve_toast_placement(
    viewport: RectF32,
    toast_size: (f32, f32),
    focused_bounds: Option<RectF32>,
) -> ToastPlacement;

impl ToastBanner {
    #[must_use]
    pub fn placement(mut self, placement: ToastPlacement) -> Self;

    #[must_use]
    pub fn viewport_size(mut self, viewport_w: f32, viewport_h: f32) -> Self;
}

impl ConfirmDialogFrame {
    #[must_use]
    pub fn viewport_size(mut self, viewport_w: f32, viewport_h: f32) -> Self;

    #[must_use]
    pub fn backdrop_focus(mut self, focus_handle: &gpui::FocusHandle) -> Self;

    #[must_use]
    pub fn on_backdrop_key_down(
        mut self,
        handler: impl Fn(&gpui::KeyDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> Self;

    #[must_use]
    pub fn card_focus(mut self, focus_handle: &gpui::FocusHandle) -> Self;

    #[must_use]
    pub fn on_card_key_down(
        mut self,
        handler: impl Fn(&gpui::KeyDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> Self;
}

// crates/voxid-gui/src/app/state.rs
#[derive(Debug, Clone)]
pub struct ModalFocusHandles {
    pub settings: gpui::FocusHandle,
    pub config_profile_manage: gpui::FocusHandle,
    pub chain_export: gpui::FocusHandle,
    pub chain_import: gpui::FocusHandle,
    pub chain_preview: gpui::FocusHandle,
    pub foley_editor: gpui::FocusHandle,
    pub degraded_diagnosis: gpui::FocusHandle,
    pub consent: gpui::FocusHandle,
    pub restart_confirmation: gpui::FocusHandle,
    pub quit_confirmation: gpui::FocusHandle,
    pub active_focus_ring: Vec<gpui::FocusHandle>,
    pub last_active_overlay: OverlayKind,
    pub focus_restore_stack: Vec<gpui::FocusHandle>,
}

pub fn step_modal_focus(
    ring: &[gpui::FocusHandle],
    card_focus: &gpui::FocusHandle,
    reverse: bool,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
);

// crates/voxid-gui/src/app/views/inspector.rs
#[must_use]
pub fn step_pane_height_value(
    target: PaneHeightDragTarget,
    current: f32,
    delta_steps: i32,
    reset: bool,
) -> f32;

// crates/voxid-gui/src/foley_editor.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoleyRangeField {
    StartSec,
    EndSec,
}

impl WaveformEditorSession {
    pub fn set_selection_bounds_frames(&mut self, start_frame: usize, end_frame: usize);
}
```

## 不変条件

- `I1`: ウィンドウタイトルは初期化およびアタッチ後に常に非空文字列 `"Voxid"`（`--catalog` 時は `"Voxid UI Catalog"`）であり、AccessKit 有効フレームにおいて `Role::Window` ルートノードが同タイトルを `label` に持ち、描画中の全 `ui::controls` 有効ボタンおよびトグルと開いているモーダルカードは非空の `Role` と `label` を備えた AccessKit ノードを生成する。
- `I2`: `FOCUS_RING_COLOR`（`0xffffff`）とすべての UI 背景色トークン（`BG_WINDOW`, `BG_PANEL`, `BG_CARD`, `BG_TRACK`, `BG_TOGGLE_OFF`, `BG_SELECTED`, `BG_SELECTED_HOVER`, `ACCENT_BLUE`, `BG_DANGER`）との WCAG コントラスト比は `3.0:1` 以上であり、かつすべての有効インタラクティブボタンおよびトグルは `.tab_stop(true)` により `Tab` と `Shift+Tab` で到達可能（無効要素は `.tab_stop(false)` で到達対象外）である。
- `I3`: `OverlayKind != OverlayKind::None` の状態において、全 10 モーダルは `ModalFocusHandles` と明示的フォーカスリング `active_focus_ring` によるフォーカストラップを持ち、`Tab` または `Shift+Tab` を何度実行してもフォーカスがモーダルカード外（背景ワークスペースや背後のモーダル）へ漏出せず、モーダル閉鎖時（`Settings ↔ Consent` の入れ子遷移を含む）には `focus_restore_stack` からポップした直前のレンダリング済み要素（消滅時は次の有効親要素または `root_focus`）へフォーカスが復帰する。
- `I4`: `VoxidApp` 内の `ToastBanner`（`ToastPlacement::Inline`）は `ThreePane` および `SinglePane`（`320 × 640` 含む）の双方でワークスペース、タブバー、および他パネルと一切交差しない独立行へ配置され、オーバーレイ型 `ToastBanner` に対して `resolve_toast_placement` を適用した場合も既知の `focused_bounds` と非交差（全角が交差する極小ビューポートのみ重複最小かつ非包含）の角を選ぶ。
- `I5`: 欠落 4 領域（Foley 範囲選択、ペイン分割ハンドル 4 箇所、チャンネル並び替えとグループ移動、キャンバス手動パン、ノードおよびグループ移動、およびグループ編入）および既存の `-3` と `+3`、EQ、および SE 追加ボタンは、ドラッグを一切用いず、かつ [root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の常時表示上限を増やさずに単一ポインタクリックのみで状態遷移、境界クランプ、および Undo または永続化を完結できる。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 起動直後、AccessKit 有効化（操作 0 回） | ウィンドウタイトルが `"Voxid"`、ルートノード `Role::Window` と有効ボタン群が AccessKit ツリーへ露出する | I1 |
| 無効状態ボタンを含むツールバーで `Tab` / `Shift+Tab` 巡回 | 有効要素のみ順にフォーカスが移動し、無効要素（`tab_stop = false`）はスキップされ、リング比が `>= 3.0:1` である | I2 |
| `Settings` 上に `Consent` モーダルを二重表示し `Tab` 10 回と `Shift+Tab` 10 回、その後 `Consent` と `Settings` を順に閉じる | フォーカスは常に `Consent` カード内に留まり、`Consent` 閉鎖後に `Settings` 内呼び出し元要素へ、続いて `Settings` 閉鎖後にメイン画面の元要素（消滅時は `root_focus`）へ戻る | I3 |
| `800×600` および `320×240` ビューポートで右下ボタンフォーカス中にオーバーレイ `ToastBanner` を配置、ならびに `VoxidApp`（`1280×800` と `320×640`）で `chain-toast` 表示 | オーバーレイ型は `TopRight` 等へ退避してフォーカス矩形と非交差となり、`VoxidApp` の `Inline` トーストは全パネルおよび操作要素と非交差になる | I4 |
| Foley 空クリップ、単一チャンネル、グループ 0 件、およびクランプ境界（`SPLIT_RATIO_MIN/MAX`, `GRAPH_PAN_MIN/MAX`）での単一クリック操作 | 例外やパニックを起こさず、チャンネル 1 件時の `Move Up/Down` は無操作、範囲外ステップは定義域内にクランプされる | I5 |

## 受けいれ条件

- `A1`: ウィンドウタイトル `"Voxid"` 設定および AccessKit 有効化時の `Window::debug_a11y_tree_json()` に `Role::Window`（`label: "Voxid"`）、`Button` / `Switch` / `Dialog` / `AlertDialog` ノードとラベルが露出することを `#[gpui::test]` で確認できる。
- `A2`: `VoxidApp` 通常画面および全 10 モーダル（入れ子 `Settings ↔ Consent` 含む）で `Tab` と `Shift+Tab` によりフォーカスが移動し、モーダル中はフォーカストラップが維持され、閉鎖時に `focus_restore_stack` 経由で元フォーカス（または削除時は `root_focus`）へ復帰し、かつ `FOCUS_RING_COLOR` が全背景色に対して `3.0:1` 以上であることを自動テストで確認できる。
- `A3`: `VoxidApp`（`1280×800` および `320×640`）の `chain-toast` が全コントロールおよび他パネルと交差せず、オーバーレイ型 `ToastBanner` がフォーカス中要素の境界矩形と交差しない（極小サイズ時は包含しない）ことを自動テストで確認できる。
- `A4`: 欠落 4 領域（Foley 範囲選択ボタンと数値入力、ペイン分割 4 箇所の `View ▾` メニューとフォーカス時キーボード操作、チャンネル並び替えとグループ移動ボタン、ノードエディタ `View ▾` メニューパンと単一インスペクタおよびコンテキストメニューの移動とグループ編入）と `-3` と `+3`、`eq-{freq,gain,q}-{dn,up}`、および `asset-add-se-*` の実クリック操作で状態変更と境界クランプが行われることを `#[gpui::test]` で確認できる。
- `A5`: 実機 macOS において `osascript` AX ツリー検査でウィンドウタイトル `"Voxid"` およびアプリ内操作要素（`AXButton` 等）が 1 件以上露出すること、ならびに実機 VoiceOver（macOS）または NVDA（Windows）で主要ボタンの読み上げ、フォーカス順、モーダルフォーカストラップ、および単一ポインタ代替操作の実用性を手動確認できる。

## テスト設計

自動テストは `crates/voxid-gui/tests/adr0200_focus_accesskit_dragging.rs` および関連単体テストモジュールへ配置し、すべてのテスト名へ `adr0200_i<番号>` または `adr0200_a<番号>` を付与する。

1. `adr0200_i1_a1_window_title_and_accesskit_tree`: `VoxidApp` ウィンドウを開き、`vcx.window_title() == Some("Voxid".into())` を検証したのち `vcx.simulate_accessibility_activation()` と `vcx.run_until_parked()` を実行し、`window.debug_a11y_tree_json()` に `"Voxid"`、`Button` / `Switch` / `Status` 相当ロール、およびアイコンボタンの `aria_label` が含まれること、さらにモーダル開時に `Dialog` / `AlertDialog` ノードが露出することを検証する。
2. `adr0200_i2_a2_focus_ring_contrast_and_tab_traversal`: `FOCUS_RING_COLOR`（`0xffffff`）対全背景色トークンの `wcag_contrast_ratio >= 3.0` を検証する。また `VoxidApp` へ `"tab"` と `"shift-tab"` の `KeyDownEvent` を複数回送信して `window.focused(cx)` が有効ボタン間を移動し、無効ボタン（`tab_stop = false`）を飛ばすこと、`Enter` と `Space` でフォーカス中ボタンのクリックが発火することを検証する。
3. `adr0200_i3_a2_modal_focus_trap_and_restore`: 全 10 モーダル（`Settings`, `ConfigProfileManage`, `ChainExport`, `ChainImport`, `ChainPreview`, `FoleyEditor`, `DegradedDiagnosis`, `Consent`, `RestartConfirmation`, `QuitConfirmation`）のすべてについて、開いた瞬間にフォーカスがモーダル内に移り、`Tab` × 20 と `Shift+Tab` × 20 でも `card_focus.contains_focused(window, cx)` が常に真であること、および閉鎖後に元の要素（削除時は `root_focus`）へ復帰することを検証する。あわせて、`Settings ↔ Consent` 入れ子遷移で `focus_restore_stack` が 2 段階とも正しく復元することを検証する。
4. `adr0200_i4_a3_toast_banner_does_not_obscure_focused_element`: 純粋テストで `resolve_toast_placement` が右下フォーカス時に非交差の `TopRight` へ退避することを検証し、`#[gpui::test]` で `chain_toast` 表示中および `320×640`（`ReflowMode::SinglePane`）と `1280×800`（`ReflowMode::ThreePane`）画面でフォーカス可能なコントロールおよび他パネルと `chain-toast` の `debug_bounds` が交差しないことを検証する。
5. `adr0200_i5_a4_dragging_alternatives_and_untested_clicks`: `#[gpui::test]` で各操作の `debug_bounds(id).center()` へ `simulate_click` を実行する。具体的には、Foley の `foley-set-start` / `foley-set-end` / `foley-sel-*-{minus,plus}` / `foley-sel-all`、`View ▾` メニュー内の `{deck-height,split-ratio,eq-height,inspector-height}-{down,up,reset}` と分割バーフォーカス時キー操作、サイドバーの `ctx-ch-move-{up,down}` / `ctx-ch-group-*` / `insp-ch-*`、ノードエディタの `View ▾` メニュー内 `ne-pan-{left,right,up,down,reset}` / 単一インスペクタとコンテキストメニューの移動操作 / `ctx-node-add-to-group-*`（別グループからの原子移動含む）、および既存未テストの `insp-gain-m` / `insp-gain-p` / `in-send-m-*` / `in-send-p-*` / `eq-{freq,gain,q}-{dn,up}` / `asset-add-se-*` をすべて実クリックで検証する。
6. `adr0200_a5`（手動実機確認手順）: リリースまたはデバッグビルドの `Voxid.app` を起動し、① `osascript -e 'tell application "System Events" to tell (first process whose name is "voxid-gui") to {name of window 1, count of UI elements of window 1, role of UI elements of window 1}'` でタイトル `"Voxid"` と操作要素露出を確認し、② VoiceOver（`Cmd+F5`）または NVDA を有効化して `Tab` 順、ボタン読み上げ、モーダル内の移動、および Foley、ペイン、チャンネル、ノードのクリック代替が実用上機能することを確認する。

## トレードオフ

`ui/controls.rs` のすべての有効ボタンとトグルへ `.tab_stop(true)` を一律付与すると、ノードエディタや多数の SE パッドがある状態では `Tab` 巡回数が数十〜百個規模へ増える。
しかし、主要領域のコンテナ構造を保ちつつ将来のショートカット（`F6` 相当のペインジャンプ）で移動効率を補えるため、まずは全有効要素をキーボード到達可能にする設計を採る。

また、4 箇所のペイン分割操作とノードエディタのパン操作を常時表示ヘッダやツールバーへ並べる代わりに `View ▾` メニュー（`OverflowMenu`）とフォーカス時キーボード操作へ収容すると、マウス単一クリック操作ではメニューを開く 1 クリックが増える。
一方で、[root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) の `PANE_DIVIDER_HIT_HEIGHT_PX = 24.0` px と [root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の常時表示密度上限（`node-editor-toolbar <= 8`、常時ヘッダ `0` 件増）を同時に満たし、`320 × 640` 狭幅リフロー時のツールバー溢れも防げるため、段階的開示による収容を優先する。

## 参考文献

- [WCAG 2.2 AA 監査報告書（2026-12-20）](../research/2026-12-20-wcag-2-2-aa.md)
- [root ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [root ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- [root ADR 0179: UI コントロールのホバーとアクティブの視覚フィードバック統一](0179-ui-control-hover-and-active-feedback.md)
- [root ADR 0198: WCAG 2.2 AA コントラスト比改善・色以外の識別手段・パスワード欄貼り付け許可](0198-wcag-contrast-color-independence-and-password-paste.md)
- [root ADR 0199: WCAG 2.2 AA ターゲット寸法・テキスト拡大・文字間隔耐性および 320px リフロー対応](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)
- [root ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [W3C Web Content Accessibility Guidelines (WCAG) 2.2 (SC 2.4.11 Focus Not Obscured, SC 2.5.7 Dragging Movements)](https://www.w3.org/TR/WCAG22/)
- `gpui` crate `0.3.0` ソース（`src/elements/div.rs`, `src/window.rs`, `src/window/a11y.rs`, `src/platform.rs`, `src/tab_stop.rs`, `src/app/test_context.rs`）および `accesskit` crate `0.24.1`（`src/lib.rs`）
