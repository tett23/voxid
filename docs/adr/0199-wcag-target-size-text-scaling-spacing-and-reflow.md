# ADR 0199: WCAG 2.2 AA ターゲット寸法、テキスト拡大、文字間隔耐性、および 320px リフロー対応

Status: superseded-pending {"changes":[{"part":"実装すること / 3. (inspector.rs での常時 TextSpacingSpec::wcag_minimum() 適用前提)","by":["docs/adr/0216-fix-inspector-route-row-wrap-and-divider-chrome.md"],"kind":"replace"},{"part":"実装すること / 3. (ROUTE_LABEL_MIN_W_PX=88.0 と wrap_stacked 下段の右寄せ)","by":["docs/adr/0216-fix-inspector-route-row-wrap-and-divider-chrome.md"],"kind":"replace"},{"part":"実装すること / 1. (render_pane_height_divider 内側 BG_WINDOW 塗りと deck-height-divider 外側無背景前提)","by":["docs/adr/0216-fix-inspector-route-row-wrap-and-divider-chrome.md"],"kind":"replace"},{"part":"実装すること / 1. (render_endpoint_header の .flex_wrap() のうちグループのヘッダー)、境界の入力 (graph_zoom = 0.5 かつ ui_text_scale = 2.0 のグループの折り返し)","by":["docs/adr/0235-unify-control-height-and-group-port-row.md"],"kind":"replace"},{"part":"実装すること / 1. (graph_zoom = 0.5 かつ ui_text_scale = 2.0 のノードカードの幅 88 px とグループの枠の最小幅 130 px。それぞれ 176 px と 260 px になる)","by":["docs/adr/0239-scale-node-positions-with-text-size.md"],"kind":"supplement"}],"depends":["docs/adr/0056-wcag-target-size-typography-and-se-filter-layout.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md","docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"]}

## 文脈

[WCAG 2.2 Level AA アクセシビリティ調査（2026-12-20）](../research/2026-12-20-wcag-2-2-aa.md) の監査結果により、`voxid-gui` は操作領域の最小寸法、テキスト拡大、文字間隔耐性、および狭幅ビューポートへのリフローの 4 領域で適合基準を満たしていないことが判明した。
具体的には、同調査の指摘 `A-11`（達成基準 `2.5.8` 最小ターゲット寸法 `24 × 24 CSS px`）、`A-05`（`1.4.4` テキスト拡大 `200%`）、`A-08`（`1.4.12` 文字間隔耐性）、および `A-06`（`1.4.10` `320 × 640 CSS px` リフロー）に該当する UI 部品が、`voxid-gui` 全体のレイアウト基盤と個別ビューに散在している。

これらのうち、`2.5.8`（`A-11`）に含まれるトップバーの `audio-status-label` は [root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) で視覚的アフォーダンス改善とあわせて `24.0 px` 化するため、本 ADR では重複変更を行わない。
また、配色コントラスト（`A-01`〜`A-04`, `A-07`）、フォーカスおよび AccessKit（`A-09`, `A-12`）、ならびにドラッグ単一ポインタ代替（`A-10`）は、本 ADR の範囲から切り離して後続の独立 ADR で扱う。

したがって本 ADR では、レイアウト、座標、およびフォントスケール基盤を共有する 4 基準（`2.5.8`、`1.4.4`、`1.4.12`、`1.4.10`）の仕様を一体的に設計し、[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md)、[ADR 0068](0068-eq-panel-frequency-axis-labels.md)、[ADR 0116](0116-node-editor-pointer-group-drop-and-zoom-scaling.md)、[ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)、[ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md)、および [root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) との整合性を保ったまま適合へ導く。

## 調査した事項

`main` ブランチ（`bfa64c7`）の実コードと依存クレート `gpui 0.3.0` を調査し、4 基準それぞれについて次の事実を確認した。

### 1. WCAG 2.5.8 最小ターゲット寸法未達の箇所（`A-11`、`audio-status-label` 除く）

`voxid-gui` は [ui/tokens.rs](../../crates/voxid-gui/src/ui/tokens.rs#L86) に `WCAG_TARGET_MIN_PX = 24.0` を定義しているが、以下の小型操作部品が最小幅または最小高さを満たしておらず、一部はテスト用 `.debug_selector(...)` も欠いている。

- **バイノーラル方向コンパスおよびリセットボタン**: [node_editor/inspector.rs](../../crates/voxid-gui/src/node_editor/inspector.rs#L971-L1042) の `bin-dir-*`（`bin-dir-fl`〜`bin-dir-br`）および `bin-mic-reset` は、`pill_button(...)` 呼び出し直後に `.min_h(px(22.0)).py_0().px_1()`（1000 行目および 1026 行目）で高さを `22.0 px` へ上書きしており、`min_w(px(0.0))` によって幅も縮小し得る。
- **トップバー録音先リンク**: [app/views/top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L588-L605) の `recording-target-link` は `.px_2().py(px(4.0)).border_1().text_xs()` のみで構成され、`min_h` と `min_w` を持たないため高さが約 `22 px` にとどまる。
- **波形クリップ解除ボタン**: [app/views/waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1603-L1619) の `clip-{cid}` は `.px_2().py(px(1.0)).text_xs()` のみで高さが約 `18 px` にとどまり、`.debug_selector(...)` も持たない。
- **EQ 周波数直接入力ボタン**: [app/views/eq.rs](../../crates/voxid-gui/src/app/views/eq.rs#L791-L803) の `eq-freq-edit-btn` は `.px_1().text_xs()` のみで高さが約 `16 px` にとどまり、`.debug_selector(...)` も持たない。
- **アセット取り込み通知の閉じるボタン**: [app/views/assets_sidebar.rs](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L248-L263) の `asset-import-status-dismiss` は `min_w` と `min_h` を持たないため高さが約 `20 px` にとどまり、`.debug_selector(...)` も持たない。
- **サイドバー先頭ドロップゾーン**: [app/views/sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L354-L358) の `top_zone_id` は `.h(px(20.0)).min_h(px(20.0))` により高さが `20.0 px` に制限されている。

一方、ゲインフェーダー（`sb-fader-*` および `insp-fader-*`）は、[app/views/sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L1176-L1183) が `height_px = 10.0`、[app/views/inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L482-L489) が `height_px = 14.0` を `render_gain_bar`（[top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L758-L863)）へ渡している。
`render_gain_bar` は `.h(px(height_px)).min_h(px(height_px))`（779〜780 行目）にクリック処理と `canvas` 描画を直接結び付けるため、ヒット領域も `10.0 px` または `14.0 px` になっており、`.debug_selector(...)` も付与されていない。
対照的に、ノードエディタ側の `DSP_SLIDER_HEIGHT_PX`（[node_editor/mod.rs](../../crates/voxid-gui/src/node_editor/mod.rs#L187-L193)）は外枠を `WCAG_TARGET_MIN_PX`（`24.0 px`）としつつ内側トラック高 `DSP_SLIDER_TRACK_HEIGHT_PX = 6.0` を描く分離構造をすでに持つ。

さらに、4 箇所のペイン高さスプリッタは視覚帯とヒット領域が分離されていない。
`split-divider`（[waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1485-L1489)）、`eq-height-divider`（[waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1528-L1532)）、`inspector-height-divider`（[sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L818-L822)）、および `deck-height-divider`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L742-L746)）は、いずれも `render_pane_height_divider`（[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L1693-L1726)）を通じて `PANE_DIVIDER_HEIGHT_PX = 6.0`（9 行目）として描画され、1709〜1710 行目の `.bg(rgb(BG_WINDOW))` と `.hover(|s| s.bg(rgb(BORDER_SUBTLE)))` がコンテナ全体に塗られている。
各スプリッタの上下にはチャンネル行、ツールバー、EQ パネル、およびデッキカードの操作部品が `0`〜`12 px` の距離に隣接するため、直径 `24 px` の `Spacing` 例外は常には成立しない。

加えて、ノードエディタのズームアウト時（`zoom < 1.0`）にはターゲット寸法が `24.0 px` を下回る。
`normalize_layout_scale`（[ui/accessibility.rs](../../crates/voxid-gui/src/ui/accessibility.rs#L65-L71)）は `scale.clamp(0.1, 1.0)` を返し、`EndpointZoomLayout::from_zoom`（[node_editor/layout.rs](../../crates/voxid-gui/src/node_editor/layout.rs#L50-L71)）の `port_chip_min_h: WCAG_TARGET_MIN_PX * scale`（63 行目）および `scaled_button_metrics`（[ui/accessibility.rs](../../crates/voxid-gui/src/ui/accessibility.rs#L75-L94)）の最小幅と最小高さが `zoom` に比例して縮小する。
そのため、`GRAPH_ZOOM_MIN = 0.5`（[config.rs](../../crates/voxid/src/config.rs#L887)）時に `render_graph_port_chip`（[node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L47)）、`on_off_toggle_scaled`（118 行目）、`small_toggle_scaled`（143 行目）、および `pill_button_scaled`（165 行目）の最小寸法が `12.0 px` まで落ちており、単体テスト `adr0116_i5_i6_a1_zoom_out_scales_interior_layout_and_preserves_wcag_at_1x`（[node_editor/tests.rs](../../crates/voxid-gui/src/node_editor/tests.rs#L2550-L2593)）がこの `12.0 px` 縮小を検証している。

なお、トップバーの `audio-status-label`（[top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L689-L734)）の `24.0 px` 化と折り返し制御は [root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) が実装範囲とする。

### 2. WCAG 1.4.4 テキスト拡大の制約（`A-05`）

`gpui 0.3.0` 自体は基準 `rem_size` として既定値 `px(16.)`（`gpui/src/window.rs:2741`）を持ち、`Window::set_rem_size(&mut self, rem_size: impl Into<Pixels>)`（`window.rs:3845-3847`）によるアプリケーション全体のフォントスケーリング機能を備えている。
実際、`text_xs()` は `rems(0.75)`、`text_sm()` は `rems(0.875)`（`gpui/src/styled.rs:545-555`）を生成するため、`rem_size` を `16.0` から `32.0 px` へ増やせば `text_xs()` と `text_sm()` は自動的に `200%` へ拡大する。

しかし、`voxid-gui` 側にはテキスト拡大を妨げる以下の制約が存在する。

- **GPUI `rem` API の未使用**: `voxid-gui` 全体で `set_rem_size` と `rems(` の呼び出しは 0 件である。
- **固定 `px` フォント指定の混在**: [ui/tokens.rs](../../crates/voxid-gui/src/ui/tokens.rs#L75-L77) の `FONT_SIZE_XS_PX`、`FONT_SIZE_SM_PX`、`FONT_SIZE_MD_PX`、および `scaled_button_metrics`（[ui/accessibility.rs](../../crates/voxid-gui/src/ui/accessibility.rs#L92)）は固定ピクセル値を返し、`ui/controls.rs#L389, L512, L686` や `node_editor/render.rs#L57, L203, L219, L1171` が `.text_size(px(...))` を直接渡している。
- **メーター領域の微小フォントと固定幅**: [waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L760, L935, L941-L942, L958-L960) は外枠 `.w(px(108.0))`、目盛り列 `.w(px(22.0))`、下段余白 `.pr(px(24.0))`、および微小固定文字 `.text_size(px(8.0))` と `.text_size(px(9.0))` を使用している。
- **ズーム倍率ラベルの固定最小幅**: [ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L990) の `render_zoom_controls` は倍率ラベルに `.min_w(px(36.0))` を指定しており、`200%` 拡大時には `"800%"` の実幅が `36.0 px` を超えて [adr0195_routing_alignment_and_labeled_toolbars.rs](../../crates/voxid-gui/tests/adr0195_routing_alignment_and_labeled_toolbars.rs#L699-L706) の幅不変契約（`< 1e-3 px`）と衝突する。
- **スケール上限と設定永続化の欠如**: `normalize_layout_scale`（[ui/accessibility.rs](../../crates/voxid-gui/src/ui/accessibility.rs#L65-L71)）は `[0.1, 1.0]` に制限され、設定型 `UiLayoutConfig`（[config.rs](../../crates/voxid/src/config.rs#L1027-L1069)）にはテキスト拡大倍率のフィールドが存在せず、`with_truncated_tooltip`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L231-L275)）も固定フォントサイズ（例: [inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L719) の `12.0`）をそのまま計測している。
- **WASM 版の `<canvas>` 描画制約**: [main.rs](../../crates/voxid-gui/src/main.rs#L201-L220) の `wasm_main` は全画面の単一 WebGPU `<canvas>` へ描画し、[index.html](../../crates/voxid-gui/index.html#L10-L19) が `html, body { width: 100%; height: 100%; overflow: hidden; }` を指定するため、ブラウザの「テキストのみ拡大」による DOM ルート `font-size` 変更が GPUI へ自動反映されない。

### 3. WCAG 1.4.12 文字間隔耐性の制約（`A-08`）

WCAG 2.2 `1.4.12` は行高 `1.5` 倍、段落後間隔 `2.0` 倍、字間 `0.12` 倍、および語間 `0.16` 倍を適用しても内容と機能が欠落しないことを求める。
依存クレート `gpui 0.3.0` では `Styled::line_height`（`gpui/src/styled.rs:740-743`）が相対倍率 `gpui::relative(f32)`（`gpui/src/geometry.rs:3818`）を受け取る一方、`TextStyle`（`gpui-0.3.0/src/style.rs:438-473`）には `line_height` のみが存在し、字間、語間、および段落後間隔のフィールドや API が公開されていない。
そのため、ネイティブ GPUI テキストレンダラは字間、語間、および段落後間隔を直接設定できないが、WASM ビルドのホスト DOM では CSS による完全な `1.4.12` 上書きが適用され得るため、両環境で欠落しないレイアウト余白と行高が求められる。

しかし現行コードでは、以下の固定値およびクリッピング指定が文字間隔拡張や行高 `1.5x` 適用時の欠落や重なりを引き起こす。

- **固定小行高**: [waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L941-L942, L959-L960) の `.line_height(px(8.0))`（`1.0x`）および `.line_height(px(10.0))`（`1.11x`）は、`1.5x` 行高で文字上下が接触または溢れる。
- **EQ 周波数軸の固定高クリッピングと `axis_inner` 構造**: [app/views/eq.rs](../../crates/voxid-gui/src/app/views/eq.rs#L9, L1007-L1013) の `eq-freq-axis` は `.h(px(EQ_FREQ_AXIS_HEIGHT_PX)).flex_shrink_0().overflow_hidden()`（`EQ_FREQ_AXIS_HEIGHT_PX = 16.0`）を指定しており、内側の `axis_inner`（`976〜1003` 行目）は子要素がすべて `.absolute()` であるため、明示的な `min_h` を持たないと親の固定高を外した際に高さ `0.0 px` へ潰れる。
- **EQ 軸の文字幅固定仮定**: [app/views/eq.rs](../../crates/voxid-gui/src/app/views/eq.rs#L12, L977) の `plan_eq_freq_axis_labels` は `EQ_AXIS_CHAR_WIDTH_PX = 7.0` を固定値で仮定しているため、文字拡大や拡張余白時に間引き閾値がずれて隣接ラベルが重なり得る。
- **固定幅ルーティング列と dB 数値表示**: [ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) 実装済みの [ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L756-L759, L844-L868, L935-L950) は `ROUTE_TOGGLE_COL_W = 40.0`、`ROUTE_TAP_COL_W = 44.0`、`ROUTE_STEP_COL_W = 30.0` の固定 `px` 幅と `.whitespace_nowrap()` で列を揃え、[sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L1186-L1199) のゲイン数値表示も `.w(px(58.0)).flex_shrink_0().whitespace_nowrap()` に固定されているため、拡張幅や `200%` 拡大時には文字列が枠を超えて切り詰められる。

### 4. WCAG 1.4.10 `320 × 640 CSS px` Reflow の破綻要因（`A-06`）

[2026-12-20-wcag-2-2-aa.md](../research/2026-12-20-wcag-2-2-aa.md#L118) の実測では、`320 × 640` 描画時に主画面とモーダル双方で深刻な崩れが確認されている。

主画面では、3 ペイン常時横並びと固定幅および固定高の指定が狭幅リフローを破綻させている。
[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L731-L740) は左サイドバー（[sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L790) で `.w(px(330.0))` 固定）、中央ペイン、および右ペイン（[right_pane.rs](../../crates/voxid-gui/src/app/views/right_pane.rs#L348-L351) で展開時 `.w(px(280.0)).flex_shrink_0()` 固定、かつ `right-pane-scroll` に `.debug_selector(...)` なし）を常に `flex_row()` で横並びに配置する。
そのため、`320 px` 幅では左サイドバーのみで幅を超過して `waveform-scroll` が `0.0 × 0.0` へ潰れ、右ペイン展開時には `right-pane` が右端 `562.0 px` へ溢れる。
さらに縦方向でも、`top-bar` の折り返しと `bottom-bgm-se-deck`（[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L1412-L1414) で `.h(px(effective_h)).flex_shrink_0().overflow_hidden()`）と `render_eq_panel`（[eq.rs](../../crates/voxid-gui/src/app/views/eq.rs#L1025-L1027) で `.h(px(effective_h)).flex_shrink_0().overflow_hidden()`）と `inspector-scroll`（`INSPECTOR_HEIGHT_MIN_PX = 280.0`、[config.rs](../../crates/voxid/src/config.rs#L880)）が縦空間を占有し、`sidebar-scroll` 高が `0.0` になる（`audio-status-label` の `648.0 px` 溢れは [root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) で解消する）。

モーダルでも、固定幅カードと非折り返しの横並び内部構造が `320 px` 幅で水平溢れを起こしている。
`ModalFrame::build`（[ui/overlay.rs](../../crates/voxid-gui/src/ui/overlay.rs#L148)）は `.w(px(self.spec.width_px))` を無条件に適用し、ビューポート幅および高さに対するクランプと内部縦スクロールを持たない。
そのため、`settings-panel-modal`（`700.0 px`、[settings.rs](../../crates/voxid-gui/src/app/views/settings.rs#L1755)）、`degraded-diagnosis-modal`（`540.0 px`、[root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) による再設計対象）、`foley-editor-modal`（幅 `920.0 px`、内部非折り返し行により約 `755 px` で溢れる、[foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L932)）、`chain-preview-modal`（`580.0 px`、[chain_ui.rs](../../crates/voxid-gui/src/chain_ui.rs#L881)）、`config-profile-manage-modal`（`560.0 px`、[modals.rs](../../crates/voxid-gui/src/app/views/modals.rs#L422)）、`quit-confirm-card`（`540.0 px`、[modals.rs](../../crates/voxid-gui/src/app/views/modals.rs#L581)）、`chain-export` と `chain-import`（`500.0 px`、[chain_ui.rs](../../crates/voxid-gui/src/chain_ui.rs#L479, L622)）、ならびに `restart-confirm-card` と `consent-modal-card`（`380.0 px`、[modals.rs](../../crates/voxid-gui/src/app/views/modals.rs#L539, L640)）がいずれも `320 px` を超過する。
加えて、`settings-panel-modal`（[settings.rs](../../crates/voxid-gui/src/app/views/settings.rs#L1692, L1804)）は `160.0 px` 固定ナビと右ペインを `flex()` で横並びにし、[foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L756-L1474) の横並び行（`756`、`770`、`806`、`939`、`1135`、`1336`、`1341`、`1373`、および `1462` 行目）は `.flex_wrap()` を欠いている。

## 実装すること

### 1. WCAG 2.5.8 最小ターゲット寸法（`>= 24 × 24 px`）の確保

[ui/tokens.rs](../../crates/voxid-gui/src/ui/tokens.rs#L86) の `WCAG_TARGET_MIN_PX`（`24.0`）をすべてのポインタ操作ターゲットの共通下限として適用し、視覚密度を損なう要素には透明ヒット領域の分離を用いる。

まず、最小寸法が `24.0 px` 未満または `.debug_selector(...)` を欠く小型ボタン 6 群を次のとおり修正する。

- `bin-dir-*` および `bin-mic-reset`（[node_editor/inspector.rs](../../crates/voxid-gui/src/node_editor/inspector.rs#L997-L1038)）は、`.min_h(px(22.0)).py_0()` を `.min_h(px(WCAG_TARGET_MIN_PX)).min_w(px(WCAG_TARGET_MIN_PX)).py(px(2.0))` へ改める。
- `recording-target-link`（[top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L588-L605)）は、`.min_w(px(WCAG_TARGET_MIN_PX)).min_h(px(WCAG_TARGET_MIN_PX)).flex().items_center()` を追加する。
- `clip-{cid}`（[waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1603-L1619)）は、`.debug_selector(move || format!("clip-{}", cid.0))` と `.min_w(px(WCAG_TARGET_MIN_PX)).min_h(px(WCAG_TARGET_MIN_PX)).py(px(3.0)).flex().items_center().justify_center()` を追加する。
- `eq-freq-edit-btn`（[eq.rs](../../crates/voxid-gui/src/app/views/eq.rs#L791-L803)）は、`.debug_selector(|| "eq-freq-edit-btn".to_string())` と `.min_w(px(WCAG_TARGET_MIN_PX)).min_h(px(WCAG_TARGET_MIN_PX)).flex().items_center().justify_center()` を追加する。
- `asset-import-status-dismiss`（[assets_sidebar.rs](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L248-L263)）は、`.debug_selector(|| "asset-import-status-dismiss".to_string())` と `.min_w(px(WCAG_TARGET_MIN_PX)).min_h(px(WCAG_TARGET_MIN_PX)).flex_shrink_0()` を追加する。
- `top_zone_id`（[sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L354-L358)）は、`.h(px(20.0)).min_h(px(20.0))` を `.min_h(px(WCAG_TARGET_MIN_PX))` 以上へ引き上げる。

次に、ゲインフェーダー（`sb-fader-*` および `insp-fader-*`）では、視覚トラック高を変えずにヒット領域だけを `24.0 px` へ分離し、`.debug_selector(...)` を追加する。
`render_gain_bar`（[top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L758-L863)）は、`height_px` 引数を `visual_track_height_px`（`sb-fader-*` は `10.0 px`、`insp-fader-*` は `14.0 px`）として維持したまま、外側コンテナへ `.debug_selector(move || dbg_bar_id.clone())`、`.h(px(visual_track_height_px.max(WCAG_TARGET_MIN_PX)))`、`.min_h(px(WCAG_TARGET_MIN_PX))`、`.min_w(px(40.0))`、および透明背景を設定する。
その上で、背景枠、`fill_w`、`0 dB` 目盛り、およびつまみハンドルは、`canvas` 描画コールバック内で垂直中央の `track_y = origin_y + (h - visual_track_height_px) * 0.5` と `track_h = visual_track_height_px` の帯域のみに描画する。

続いて、4 箇所のペインスプリッタ（`split-divider`、`eq-height-divider`、`inspector-height-divider`、`deck-height-divider`）でも、視覚線高 `6.0 px` を維持したまま `24.0 px` の透明ヒット領域を確保する。
[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L9) の `PANE_DIVIDER_HEIGHT_PX` を `PANE_DIVIDER_HIT_HEIGHT_PX`（`24.0`）と一致させ（視覚線帯は `PANE_DIVIDER_VISUAL_HEIGHT_PX = 6.0`）、`render_pane_height_divider`（[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L1693-L1726)）の外側コンテナから 1709〜1710 行目の `.bg(rgb(BG_WINDOW))` と `.hover(|s| s.bg(rgb(BORDER_SUBTLE)))` を削除して透明とする。
内側の視覚バーは中央の `6.0 px` 帯域へ `bg(rgb(BG_WINDOW))`（ホバー時 `BORDER_SUBTLE`）と `36.0 × 2.0 px` つまみピルを描画し、隣接要素を一切被覆せず単体で `bounds.size.height >= 24.0 px` を満たす。
なお、`PANE_DIVIDER_HEIGHT_PX` を `6.0 px` から `24.0 px` へ増やすことでスプリッタ 1 本あたり `+18.0 px` の縦幅を消費し、`Split` 表示と EQ パネルおよび下部デッキを同時に表示する構成では 3 本分で合計 `+54.0 px`（サイドバー側では 2 本分で `+36.0 px`）の縦方向高さが増える。
ただし、各パネルの `effective_panel_height`（[eq.rs](../../crates/voxid-gui/src/app/views/eq.rs#L963)、[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L1372)、[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L1566)、[waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1462)）はすでに `PANE_DIVIDER_HEIGHT_PX` を差し引いて算出するため、`MAIN_PANE_MIN_HEIGHT_PX`（`120.0 px`）と `SIDEBAR_LIST_MIN_HEIGHT_PX`（`120.0 px`）の保護契約は保たれる。

さらに、ノードエディタの `zoom < 1.0` 時にも操作ターゲットの最小 `24 × 24 px` を維持し、`zoom = 0.5` と `ui_text_scale = 2.0` の複合境界でのクリッピングを防ぐ。
[ui/accessibility.rs](../../crates/voxid-gui/src/ui/accessibility.rs#L75-L94) の `scaled_button_metrics` と [node_editor/layout.rs](../../crates/voxid-gui/src/node_editor/layout.rs#L50-L71) の `EndpointZoomLayout::from_zoom` では、内部パディング、アイコン、ギャップ、およびフォント相対倍率の縮小を維持しつつ、最小幅と最小高さ下限を `(spec.min_width_px * scale).max(WCAG_TARGET_MIN_PX)` および `(spec.min_height_px * scale).max(WCAG_TARGET_MIN_PX)`（`port_chip_min_w = WCAG_TARGET_MIN_PX`、`port_chip_min_h = WCAG_TARGET_MIN_PX`）へ固定し、`render_graph_port_chip`（[node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L47)）へ `.min_w(px(layout.port_chip_min_w))` を追加する。
加えて、`graph_zoom = 0.5` かつ `ui_text_scale = 2.0`（`rem_size = 32.0 px`）が重なる境界では、`node-card`（幅 `88.0 px`）内の `ON` と `BYP` や、`node-group-frame`（最小幅 `130.0 px`、`GROUP_EMPTY_WIDTH * 0.5`）内の `ON` と `Ungroup` が `.overflow_hidden()` で切り落とされるのを防ぐため、`render_endpoint_header`（[node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L131-L256)）の `controls` と `header` へ `.flex_wrap()` を追加して 2 段目へ折り返せるようにし、さらに `node-group-frame`（[node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L902)）の `.h(px(gh))` を `.min_h(px(gh))` へ改める（`node-card` は固定高を持たず自動伸長する）。
これにより、`compute_group_bounds` のワールド座標式を変えずに、`zoom = 0.5` と `ui_text_scale = 2.0` の同時適用時でも `ON`、`BYP`、および `Ungroup` が枠内で `>= 24.0 × 24.0 px` を維持し、クリップを起こさない。

### 2. WCAG 1.4.4 テキスト拡大（`100%..=200%`）の導入

アプリ全体のテキスト拡大率を `node_editor` のズーム縮小係数と分離し、`gpui::Window::set_rem_size` と `rems(...)` を全面導入する。

永続化設定と正規化については、[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1027) の `UiLayoutConfig` に `ui_text_scale: f32`（定数 `UI_TEXT_SCALE_MIN = 1.0`、`UI_TEXT_SCALE_MAX = 2.0`、`UI_TEXT_SCALE_DEFAULT = 1.0`、`UI_TEXT_SCALE_STEP = 0.1`）を追加し、`#[serde(default = "default_ui_text_scale", deserialize_with = "deserialize_ui_text_scale_or_default")]` で旧 `config.toml` 読込時に `1.0` へフォールバックする。
あわせて、[ui/accessibility.rs](../../crates/voxid-gui/src/ui/accessibility.rs#L65-L71) の `normalize_layout_scale`（`[0.1, 1.0]`）をノードエディタ縮小専用として残し、新たに `normalize_text_scale(scale: f32) -> f32`（有限値を `[1.0, 2.0]` へクランプ、非有限値は `1.0`）、`rem_size_px_for_scale(scale: f32) -> f32`（`BASE_REM_SIZE_PX * normalize_text_scale(scale)`、`BASE_REM_SIZE_PX = 16.0`）、および `rem_from_base_px(px_at_1x: f32) -> gpui::Rems` を追加する。

描画への適用では、`VoxidApp::render`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L513-L515)）の先頭で `window.set_rem_size(px(rem_size_px_for_scale(self.ui_text_scale)))` を呼び出し、固定ピクセルのフォント指定とテキスト連動コンテナ寸法を次のとおり `rems(...)` へ置き換える。

- [ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L389, L512, L686) の `.text_size(px(m.font_size_px))` は、`.text_size(rems(m.font_size_rem))`（`FONT_SIZE_MD_PX / BASE_REM_SIZE_PX * scale`）へ改める。
- [ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L990) の `render_zoom_controls` 倍率ラベルは、`.min_w(px(36.0))` を `.min_w(rems(ZOOM_LABEL_MIN_W_REM))`（`ZOOM_LABEL_MIN_W_REM = 2.25`、`1.0x` 時 `36.0 px`、`2.0x` 時 `72.0 px`）へ改め、`200%` 拡大時にも [adr0195_routing_alignment_and_labeled_toolbars.rs](../../crates/voxid-gui/tests/adr0195_routing_alignment_and_labeled_toolbars.rs#L699-L706) のラベル幅不変性とリセットボタン X 座標不変性を維持する。
- [node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L57, L203, L219, L1171) のポートチップ、カードタイトル、およびパラメータバッジの文字サイズは、`rems(...)` へ改める。
- [waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L760, L935, L941, L958, L959) のステレオメーターは、外枠 `.w(px(108.0))` を `.w(rems(6.75)).min_w(px(108.0))`、目盛り列 `.w(px(22.0))` を `.min_w(rems(1.75))`、下段余白 `.pr(px(24.0))` を `.pr(rems(1.875))`、目盛り文字サイズを `rems(10.0 / 16.0)`、および `In`/`Out` ラベルを `rems(11.0 / 16.0)` へ改め、固定 `px(8.0)` と `px(9.0)` を排除する。
- `with_truncated_tooltip`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L236, L265)）は、渡された基準フォントサイズへ `self.ui_text_scale`（または `f32::from(window.rem_size()) / BASE_REM_SIZE_PX`）を乗じて `measure_text_width_px` を計算し、`200%` 時も省略判定が破綻しないようにする。

設定 UI とショートカットについては、[app/views/settings.rs](../../crates/voxid-gui/src/app/views/settings.rs#L6-L12) に `SettingsTab::Appearance`（`settings-nav-appearance`）を追加し、テキスト拡大率操作（`ui-text-scale-out`、`ui-text-scale-label`、`ui-text-scale-in`、`ui-text-scale-reset`、および `100%`、`125%`、`150%`、`200%` クイックボタン）を提供して `UiLayoutConfig` へ即時永続化する。
加えて、[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L552-L631) の `on_key_down` に `Cmd/Ctrl + =`（`+`）、`Cmd/Ctrl + -`、および `Cmd/Ctrl + 0`（`100%` リセット）を追加し、任意画面からショートカットで `100%..=200%` を切り替えられるようにする。

WASM 版（[main.rs](../../crates/voxid-gui/src/main.rs#L201-L220)、[index.html](../../crates/voxid-gui/index.html#L10-L19)）は単一 `<canvas>` 描画でありブラウザの「テキストのみ拡大」が GPUI の `rem_size` へ自動伝達されないため、2 段の対応を行う。
第 1 に、アプリ内 `ui_text_scale`（`Settings` UI と `Cmd/Ctrl + +/-/0`）を WASM 版でも同一経路で有効化し、`window.set_rem_size` で確実に `200%` まで拡大できるようにする。
第 2 に、`wasm32` 起動時（および `web_bridge` 初期化時）にブラウザの `getComputedStyle(document.documentElement).fontSize`（基準 `16px` との比）を取得して `ui_text_scale` の初期値へ `[1.0, 2.0]` クランプで反映し、かつ内部リフローと GPUI スクロールコンテナにより `index.html` の `body { overflow: hidden }` 下でも内容が欠落しないようにする。

### 3. WCAG 1.4.12 文字間隔耐性の確保（`ADR 0195` 桁揃えとの両立）

文字間隔トークンとして [ui/tokens.rs](../../crates/voxid-gui/src/ui/tokens.rs) に `LINE_HEIGHT_MIN_RATIO: f32 = 1.5`、`TEXT_SPACING_LETTER_EM: f32 = 0.12`、`TEXT_SPACING_WORD_EM: f32 = 0.16`、および `TEXT_SPACING_PARA_RATIO: f32 = 2.0` を定義し、[ui/accessibility.rs](../../crates/voxid-gui/src/ui/accessibility.rs) に `TextSpacingSpec` を追加する。
前述のとおり `gpui 0.3.0` の `TextStyle`（`gpui-0.3.0/src/style.rs:438-473`）には字間、語間、および段落後間隔の API が存在しないため、ネイティブ描画側では `gpui::relative(LINE_HEIGHT_MIN_RATIO)`（`1.5x`）の行高と拡張レイアウト余白（`TextSpacingSpec::wcag_minimum()` の字間 `0.12 em` と語間 `0.16 em` を見込んだ柔軟なコンテナ幅と非クリップ構造）を強制し、WASM 側ではホスト DOM の CSS 上書きスタイルシートへ `1.4.12` 基準（行高 `1.5`、段落後間隔 `2.0 em`、字間 `0.12 em`、語間 `0.16 em`）を適用する設計とする。

相対行高の確保では、[waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L942, L960) の `.line_height(px(8.0))` と `.line_height(px(10.0))` を `.line_height(gpui::relative(LINE_HEIGHT_MIN_RATIO))`（`1.5x`）へ置き換え、他のテキスト領域でも固定 `.h(px(...))` ではなく `.min_h(...)` による伸縮コンテナを用いる。

EQ 周波数軸では、[app/views/eq.rs](../../crates/voxid-gui/src/app/views/eq.rs#L1007-L1013) の `eq-freq-axis` から固定 `.h(px(EQ_FREQ_AXIS_HEIGHT_PX))`（`16.0 px`）と `.overflow_hidden()` を削除して `.min_h(rems(1.5)).py(px(2.0))` へ改め、さらに同 976〜1003 行目の `axis_inner` へ明示的な `.min_h(rems(0.75 * LINE_HEIGHT_MIN_RATIO))`（`1.125 rem`、1x 時 `18.0 px`、2x 時 `36.0 px`）を付与して `.absolute()` な目盛りラベルのみでも高さ `0.0 px` に潰れないようにする。
あわせて `plan_eq_freq_axis_labels`（[eq.rs](../../crates/voxid-gui/src/app/views/eq.rs#L12, L977)）の `EQ_AXIS_CHAR_WIDTH_PX` 計算へ `ui_text_scale` と字間余白係数（`TextSpacingSpec::wcag_minimum().char_width_expansion_factor()`）を乗じる引数を追加し、文字が広がった際にも隣接ラベルが重なる前に自動で間引きされるようにする。

インスペクタ出力ルーティング行とゲイン数値表示では、固定 `px` 幅を `rems(...)` 連動幅へ移行して [ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) の桁揃えを維持する。
具体的には、[ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L756-L759, L807-L954) の `ROUTE_TOGGLE_COL_W`、`ROUTE_TAP_COL_W`、`ROUTE_STEP_COL_W`、および [sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L1186-L1199) の `.w(px(58.0))` を廃止し、基準 rem 列幅 `ROUTE_TOGGLE_COL_REM = 2.75`（`44 px` @ 16px rem）、`ROUTE_TAP_COL_REM = 3.25`（`52 px`）、`ROUTE_STEP_COL_REM = 2.25`（`36 px`）、および `GAIN_DB_READOUT_MIN_W_REM = 4.5`（`72 px`、`-120.0dB` 対応）を定義する。
ボタン、見出し行、および未接続スペーサは共通関数 `route_column_widths_px(rem_size_px, spacing)` から列幅を取得し、文字拡大や拡張余白条件下でも全行の `in-route-*`、`in-tap-*`、および `in-send-*` の X 座標差が `1e-3 px` 未満で垂直に揃う（[ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) `I1` 維持）。
さらに `aligned_route_row` は、左ラベル最小確保幅（`ROUTE_LABEL_MIN_W_PX = 88.0`）と右側列合計幅が利用可能幅を超える場合（`200%` 拡大時や `320 px` リフロー時）に自動で 2 段構成（上段は左ラベル全幅、下段は右寄せの `in-route-controls-*`）へ折り返す `aligned_route_row_responsive` へ拡張し、ラベル切詰めと右端はみ出しの双方を防ぐ。

下部デッキおよび各カード領域では、[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L1412-L1414) の `bottom-bgm-se-deck` 等で行高 `1.5x` や `200%` 拡大時に内部行が溢れないよう、カード内ヘッダおよびコントロール列に `.flex_wrap()` と `.min_h(...)` を適用し、外側スクロールコンテナ（`deck-cards-grid`、`inspector-scroll`、`sidebar-scroll`）の `.overflow_y_scroll()` で確実に縦スクロールさせる。

### 4. WCAG 1.4.10 `320 × 640 CSS px` Reflow 対応

`680×720`、`960×640`、および `1360×860` の既存 3 ペイン挙動を一切壊さずに `320 × 640 CSS px` を適合させるため、ブレークポイント `SHELL_NARROW_REFLOW_BREAKPOINT_PX: f32 = 640.0` を導入する。

```text
viewport_w >= 640.0 px ──▶ ReflowMode::ThreePane (既存 3 ペイン + 下部デッキ)
viewport_w <  640.0 px ──▶ ReflowMode::SinglePane (狭幅切替タブ + 縦スクロール)
```

主画面の狭幅切替は、純粋関数 `plan_shell_reflow_layout(viewport_w: f32, viewport_h: f32) -> ShellReflowLayoutPlan` によって `VoxidApp::render`（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L731-L747)）のレイアウトを切り替える（`viewport_w >= 640.0 px` では従来どおり `ReflowMode::ThreePane` とし、`right-pane-collapsed` 状態を含めて既存レイアウトと完全互換を保つ）。

- `top-bar` は `.w_full().flex_wrap()` を維持し、`recording-target-link` に `.max_w_full().truncate()` を付与して `320 px` 内に収める（`audio-status-label` は [root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) で `.max_w_full().flex_wrap()` 化される）。
- `narrow-pane-tabs` は `top-bar` 直下に `Channels`（`NarrowReflowPane::Channels`）、`Workspace`（`NarrowReflowPane::Workspace`）、`Voice`（`NarrowReflowPane::Voice`）、および `BGM / SE`（`NarrowReflowPane::Deck`）の 4 タブ（すべて `pill_button`、`>= 24 × 24 px`、`.flex_wrap()`）を表示する。
- `Channels` タブは `sidebar` の固定 `.w(px(330.0))` を解除して `.w_full().min_w(px(0.0))` とし、`sidebar-scroll`（`.min_h(px(SIDEBAR_LIST_MIN_HEIGHT_PX))`）と `inspector-scroll`（`.min_h(px(160.0))`）を縦スクロール可能な親へ配置して `sidebar-scroll` 高 `0.0` を解消する。
- `Workspace` タブは `center_pane` を `.w_full().min_w(px(0.0))` とし、EQ パネル表示時には [eq.rs](../../crates/voxid-gui/src/app/views/eq.rs#L1025-L1027) の固定 `.h(px(effective_h)).flex_shrink_0().overflow_hidden()` を解除して波形またはノード領域（`.min_h(px(160.0))`）と EQ パネルを単一の縦スクロール親へ配置することで `waveform-scroll` の `0.0 × 0.0` 潰れを解消する。
- `Voice` タブは [right_pane.rs](../../crates/voxid-gui/src/app/views/right_pane.rs#L349-L350) の `right-pane-scroll` に `.debug_selector(|| "right-pane-scroll".to_string())` を付与した上で固定 `.w(px(280.0))` を解除し、`.w_full().min_w(px(0.0))` として描画する。
- `BGM / SE` タブは [bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L1412-L1414) の `bottom-bgm-se-deck` から固定 `.h(px(effective_h)).flex_shrink_0().overflow_hidden()` を解除して `.flex_1().min_h(px(0.0))` へ切り替え、2 段化なしの単一縦スクロールとして表示する。

モーダルとトーストのレスポンシブ化では、[ui/overlay.rs](../../crates/voxid-gui/src/ui/overlay.rs#L14-L201) に `MODAL_VIEWPORT_MARGIN_PX: f32 = 16.0` と純粋関数 `clamp_modal_card_bounds(spec: ModalFrameSpec, viewport_w: f32, viewport_h: f32) -> (f32, f32)` を追加する。
`ModalFrame` は `.viewport_size(viewport_w, viewport_h)`（未指定時も `backdrop` 側 `.p(px(8.0))` と `card` 側 `.w(px(spec.width_px)).max_w_full().max_h_full()` の二重保護）により、カード幅を `spec.width_px.min((viewport_w - 16.0).max(240.0))`（`320 px` 時は最大 `304.0 px`）、カード最大高さを `spec.max_height_px.unwrap_or(f32::INFINITY).min((viewport_h - 16.0).max(160.0))`（`640 px` 時は最大 `624.0 px`）へ制限し、カード本体へ `.overflow_y_scroll()` を付与する。
さらに、各モーダル内部の横はみ出しを防ぐため以下の修正を行う。

- `settings-panel-modal`（[settings.rs](../../crates/voxid-gui/src/app/views/settings.rs#L1691-L1811)）は、狭幅（`viewport_w < 640.0`）でナビゲーション列を `.w_full().flex_row().flex_wrap().border_b_1().pb_2()` へ切り替え、`right_pane` を下段 `.w_full().min_w(px(0.0))` に配置する。
- `degraded-diagnosis-modal`（[degraded_modal.rs](../../crates/voxid-gui/src/app/views/degraded_modal.rs)）は [root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) による刷新対象であるため旧構造への競合編集を避け、`ui/overlay.rs` の `ModalFrame` クランプおよび縦スクロール適用によって狭幅収容を保証する（`0197` 実装のヘッダとボタン列は `.flex_wrap().min_w(px(0.0))` を備える）。
- `foley-editor-modal`（[foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L756-L1474)）は、非折り返しの横 `flex()` 行（`756`、`770`、`806`、`939`、`1135`、`1336`、`1341`、`1373`、および `1462` 行目）すべてへ `.flex_wrap().min_w(px(0.0))` を付与し、波形キャンバスを `.w_full().min_w(px(0.0))` とする。
- `ConfirmDialogFrame` と `ToastBanner`（[ui/overlay.rs](../../crates/voxid-gui/src/ui/overlay.rs#L291-L297, L472-L500)）は、アクション行へ `.flex_wrap()` を追加し、`ToastBanner` へ `.max_w(px((viewport_w - 32.0).max(200.0)))` または `.max_w_full()` とメッセージ折り返しを付与する。

### 5. `UiCatalog` 契約検査と既存 ADR およびテスト更新

[ui/catalog.rs](../../crates/voxid-gui/src/ui/catalog.rs#L661-L675) の契約検査へ「100% / 200% テキスト倍率」「行高 1.5x および拡張余白条件」「320 × 640 狭幅 Reflow」プレビュー確認状態を追加し、本 ADR 実装 PR では以下の既存 ADR、仕様書、およびテストを同時に更新する。

- **[ADR 0116](0116-node-editor-pointer-group-drop-and-zoom-scaling.md)**: ズームアウト時の最小ターゲット寸法縮小規定を本 ADR で置換するため、`Status` 行を `superseded [{"part":"実装すること / 2. ズームアウト時のノードカードおよびグループ枠の内部レイアウト縮小 (ボタンおよびポート最小寸法の 24.0 px 未満への縮小), 不変条件 / I5, 境界の入力と期待する振る舞い (graph_zoom = 0.5 行)","by":["docs/adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md"]}]` へ更新し、[node_editor/tests.rs](../../crates/voxid-gui/src/node_editor/tests.rs#L2550-L2593) の `adr0116_i5_i6_a1_...` を `24.0 px` 下限維持検証（`adr0199_i1_*` へ引き継ぎ）へ更新する。
- **[ADR 0068](0068-eq-panel-frequency-axis-labels.md)**: `eq-freq-axis` の固定高さ `EQ_FREQ_AXIS_HEIGHT_PX = 16.0` と `.overflow_hidden()` およびスケール無考慮の文字幅推定を本 ADR で置換するため、`Status` 行を `superseded [{"part":"実装すること / 2. および 3. (eq-freq-axis の固定高 EQ_FREQ_AXIS_HEIGHT_PX = 16.0 と overflow_hidden、ならびにスケール無考慮の plan_eq_freq_axis_labels), 型とデータ構造 (EQ_FREQ_AXIS_HEIGHT_PX, plan_eq_freq_axis_labels)","by":["docs/adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md"]}]` へ更新する。
- **[ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md)**: `aligned_route_row` の固定 `px` 列幅（`40.0`、`44.0`、`30.0`）およびズームラベルの `.min_w(px(36.0))` を `rems` 連動幅と狭幅 2 段折り返しへ置換するため、既存の `"depends"` 配列を保持したまま `Status` 行を `superseded-pending`（[ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) が先に `accepted` 済みの場合は `superseded`）とし、`"changes"` に `[{"part":"実装すること / 1. および 2. (固定列ルーティング行幅 40/44/30 px と単一行配置および min_w(px(36.0))), 型とデータ構造 (ROUTE_TOGGLE_COL_W, ROUTE_TAP_COL_W, ROUTE_STEP_COL_W), 不変条件 / I1 (固定列幅前提)","by":["docs/adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md"]}]` を記録する。
- **[docs/specifications.md](../specifications.md)** および **[README.md](../../README.md)**: `ui_text_scale`（設定画面と `Cmd/Ctrl + +/-/0` ショートカット）、狭幅 `320×640` 単一ペイン切替、および `ModalFrame` レスポンシブ仕様を追記し、本 ADR へのリンクを添える。

## 実装しないこと

- `audio-status-label` の `2.5.8` 最小高 `24.0 px` 化および折り返し制御と `degraded_modal.rs` 本体の再設計（[root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) の実装範囲であり、本 ADR で重複実装しない）。
- `A-01`〜`A-04` と `A-07`（配色コントラスト比）、`A-09`（`tab_stop`、`focus_visible`、フォーカストラップ）、`A-10`（ドラッグ操作の単一ポインタ代替）、および `A-12`（1.4.1 色以外の識別と AccessKit ロールおよびラベル）の修正。
- `normalize_layout_scale` の `node_editor` キャンバスズーム倍率（`0.5..=2.0`）範囲や波形ズーム範囲（`0.25..=4.0` および `0.25..=8.0`）自体の変更。
- 毎回の GitHub Actions CI（`.github/workflows/ci.yml`）への WCAG 2.2 AA 自動計測ジョブまたは自動 issue 起票の追加（`wcag-2-2-aa` スキルに従い手動指示時のみ検査する）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)、[crates/voxid-gui/src/ui/tokens.rs](../../crates/voxid-gui/src/ui/tokens.rs)、[crates/voxid-gui/src/ui/accessibility.rs](../../crates/voxid-gui/src/ui/accessibility.rs)、[crates/voxid-gui/src/ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs)、[crates/voxid-gui/src/ui/overlay.rs](../../crates/voxid-gui/src/ui/overlay.rs)、および [crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs) に追加または変更する定義を以下に示す。

```rust
// crates/voxid/src/config.rs
pub const UI_TEXT_SCALE_MIN: f32 = 1.0;
pub const UI_TEXT_SCALE_MAX: f32 = 2.0;
pub const UI_TEXT_SCALE_DEFAULT: f32 = 1.0;
pub const UI_TEXT_SCALE_STEP: f32 = 0.1;

pub struct UiLayoutConfig {
    // ... 既存フィールド ...
    #[serde(
        default = "default_ui_text_scale",
        deserialize_with = "deserialize_ui_text_scale_or_default"
    )]
    pub ui_text_scale: f32,
}

impl UiLayoutConfig {
    #[must_use]
    pub fn clamp_ui_text_scale(scale: f32) -> f32;
}

// crates/voxid-gui/src/ui/tokens.rs
pub const BASE_REM_SIZE_PX: f32 = 16.0;
pub const LINE_HEIGHT_MIN_RATIO: f32 = 1.5;
pub const TEXT_SPACING_LETTER_EM: f32 = 0.12;
pub const TEXT_SPACING_WORD_EM: f32 = 0.16;
pub const TEXT_SPACING_PARA_RATIO: f32 = 2.0;
pub const MODAL_VIEWPORT_MARGIN_PX: f32 = 16.0;
pub const SHELL_NARROW_REFLOW_BREAKPOINT_PX: f32 = 640.0;
pub const PANE_DIVIDER_VISUAL_HEIGHT_PX: f32 = 6.0;
pub const PANE_DIVIDER_HIT_HEIGHT_PX: f32 = WCAG_TARGET_MIN_PX;

// crates/voxid-gui/src/ui/accessibility.rs
#[must_use]
pub fn normalize_text_scale(scale: f32) -> f32;

#[must_use]
pub fn rem_size_px_for_scale(scale: f32) -> f32;

#[must_use]
pub fn rem_from_base_px(px_at_1x: f32) -> gpui::Rems;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextSpacingSpec {
    pub line_height_ratio: f32,
    pub paragraph_spacing_ratio: f32,
    pub letter_spacing_em: f32,
    pub word_spacing_em: f32,
}

impl TextSpacingSpec {
    #[must_use]
    pub const fn wcag_minimum() -> Self;

    /// Returns the character advance expansion multiplier for `1.4.12` layout margin budgets
    /// (while native GPUI `TextStyle` applies `line_height_ratio` directly and WASM CSS applies all 4 properties).
    #[must_use]
    pub const fn char_width_expansion_factor(self) -> f32;
}

// crates/voxid-gui/src/ui/controls.rs
pub const ROUTE_TOGGLE_COL_REM: f32 = 2.75;
pub const ROUTE_TAP_COL_REM: f32 = 3.25;
pub const ROUTE_STEP_COL_REM: f32 = 2.25;
pub const GAIN_DB_READOUT_MIN_W_REM: f32 = 4.5;
pub const ZOOM_LABEL_MIN_W_REM: f32 = 2.25;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RouteColumnWidthsPx {
    pub toggle_w: f32,
    pub tap_w: f32,
    pub step_w: f32,
    pub gap_px: f32,
    pub total_w: f32,
}

#[must_use]
pub fn route_column_widths_px(
    rem_size_px: f32,
    spacing: Option<TextSpacingSpec>,
) -> RouteColumnWidthsPx;

// crates/voxid-gui/src/ui/overlay.rs
#[must_use]
pub fn clamp_modal_card_bounds(
    spec: ModalFrameSpec,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32);

impl ModalFrame {
    #[must_use]
    pub fn viewport_size(mut self, viewport_w: f32, viewport_h: f32) -> Self;
}

// crates/voxid-gui/src/app/mod.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReflowMode {
    #[default]
    ThreePane,
    SinglePane,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NarrowReflowPane {
    Channels,
    #[default]
    Workspace,
    Voice,
    Deck,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShellReflowLayoutPlan {
    pub mode: ReflowMode,
    pub sidebar_stacks_vertically: bool,
    pub right_pane_full_width: bool,
    pub center_stacks_eq_in_scroll: bool,
}

#[must_use]
pub fn plan_shell_reflow_layout(viewport_w: f32, viewport_h: f32) -> ShellReflowLayoutPlan;
```

## 不変条件

- `I1`: `bin-dir-*`、`bin-mic-reset`、`recording-target-link`、`clip-{cid}`、`eq-freq-edit-btn`、`asset-import-status-dismiss`、`top_zone_id`、`sb-fader-*`、`insp-fader-*`、4 箇所のペインスプリッタ（`split-divider`、`eq-height-divider`、`inspector-height-divider`、`deck-height-divider`）、および `graph_zoom` 全域（`0.5..=2.0`）と `ui_text_scale` 全域（`1.0..=2.0`）におけるノードエディタ操作ボタンとポートチップは、視覚トラックや視覚バーの厚みを変えずにポインタヒット領域が常に幅 `>= 24.0 px` かつ高さ `>= 24.0 px` を満たし、`node-card` と `node-group-frame` の境界内でクリップされない（`audio-status-label` は [root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) `I8` による）。
- `I2`: `ui_text_scale` は非有限値で `1.0` へフォールバックして `[1.0, 2.0]` へクランプされ、`VoxidApp::render` は `window.set_rem_size(px(16.0 * ui_text_scale))` を適用し、UI 要素とズーム倍率ラベルおよび垂直メーターは固定微小フォントサイズを持たず `rems(...)` によって `100%..=200%` で比例拡大する。
- `I3`: ネイティブ GPUI のテキスト行高は相対倍率 `>= 1.5` を用い（WASM 側では CSS により `1.4.12` の 4 項目すべてを上書きし）、`eq-freq-axis` は `axis_inner` の `min_h` と可変高により高さ `0` 潰れや縦クリップを起こさず、`aligned_route_row` とゲイン dB 表示は `rem_size` 連動列幅（`route_column_widths_px`）および狭幅時の 2 段折り返しにより `TextSpacingSpec::wcag_minimum()` の拡張余白条件下でも切り詰められず、同一行コンテナ内の全 `in-route-*` と `in-route-controls-*` の X 座標差が `1e-3 px` 未満に揃う。
- `I4`: `viewport_w < 640.0 px`（例: `320 × 640 CSS px`）では `plan_shell_reflow_layout` が `ReflowMode::SinglePane` を返して `eq.rs` と `bgm_se.rs` の固定高さと `overflow_hidden` を解除し、4 タブ（`Channels`、`Workspace`、`Voice`、`BGM / SE`）の切替において `sidebar-scroll` 高 `> 0.0`、`waveform-scroll` 幅と高 `> 0.0`、`right-pane-scroll` 幅 `<= viewport_w` を満たして全要素が `[0.0, viewport_w]` 内に収まり、`viewport_w >= 640.0 px` では既存 `ThreePane` を維持する。
- `I5`: すべての `ModalFrame`（`settings-panel-modal`、`degraded-diagnosis-modal`、`foley-editor-modal`、`chain-*`、`config-profile-manage-modal`、`restart-confirm-card`、`quit-confirm-card`、`consent-modal-card`）および `ToastBanner` は、カード幅が `min(spec.width_px, (viewport_w - 16.0).max(240.0))` 以下（`320 px` 幅時は `<= 304.0 px`）かつ高さが `(viewport_h - 16.0)` 以下に収まり、内部縦スクロールと子要素折り返しにより水平溢れや 2 方向スクロールを起こさない。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `bin-dir-fl`、`bin-mic-reset`、`recording-target-link`、`clip-0`、`eq-freq-edit-btn`、`asset-import-status-dismiss` を標準サイズ（`1360×860`）で描画 | 各要素の `bounds.size.width >= 24.0` かつ `bounds.size.height >= 24.0` | `I1` |
| `sb-fader-0`、`insp-fader-0`、および 4 ペインスプリッタを描画 | 外側ヒット `bounds.size.height >= 24.0` を満たしつつ、スプリッタ外側背景が透明で中央に視覚トラック（`10/14 px`）と視覚スプリッタ（`6 px`）が描かれる | `I1` |
| ノードエディタ `graph_zoom = 0.5` かつ `ui_text_scale = 1.0` で描画 | `card-en-*`、`card-byp-*`、`group-ungroup-*`、`port-in-*`、`port-out-*` の `bounds` が `>= 24.0 × 24.0 px` | `I1` |
| ノードエディタ `graph_zoom = 0.5` かつ `ui_text_scale = 2.0`（`rem_size = 32.0 px`）でノードおよびグループを描画 | `render_endpoint_header` が `.flex_wrap()` で折り返し、`node-group-frame` が `.min_h(px(gh))` で縦に伸びるため `ON`、`BYP`、および `Ungroup` が `>= 24.0 × 24.0 px` のまま枠外へクリップされない | `I1, I2` |
| `ui_text_scale` に `NaN`、`0.5`、`1.0`、`1.5`、`2.0`、`3.0` を入力 | `normalize_text_scale` が順に `1.0, 1.0, 1.0, 1.5, 2.0, 2.0` を返し、`2.0` 時の `window.rem_size()` が `32.0 px` となりボタン、メーター、および `zoom-level-label`（`spread < 1e-3 px`）が比例拡大する | `I2` |
| `ui_text_scale = 2.0` と `TextSpacingSpec::wcag_minimum()`（行高 `1.5x` かつ拡張余白条件、WASM 時は CSS `1.4.12` 上書き込み）を適用 | メーター目盛り（`0`〜`-48`、`In`/`Out`）、`eq-freq-axis`（`axis_inner` 高 `> 0`）、`aligned_route_row`、および `sb-fader` dB 値がクリップせず、ルート列 X 座標差 `< 1e-3 px` を保つ | `I3` |
| `viewport = 320 × 640 px` で `VoxidApp`（右ペイン折りたたみと展開双方、4 タブ切替）を描画 | `ReflowMode::SinglePane` になり、`sidebar-scroll` 高 `> 0`、`waveform-scroll` 幅と高 `> 0`、`right-pane-scroll` 幅 `<= 320.0`、`eq` と `bottom-bgm-se-deck` が非クリップで全要素の右端 `<= 320.0` | `I4` |
| `viewport = 680 × 720 px` および `1360 × 860 px` で `VoxidApp` を描画 | `ReflowMode::ThreePane` が選ばれ、既存レイアウトと `adr0071`/`adr0082`/`adr0178` 境界契約が保たれる | `I4` |
| `viewport = 320 × 640 px` で `settings-panel-modal`（`700 px`）、`degraded-diagnosis-modal`（`540 px`）、`foley-editor-modal`（`920 px`）等を表示 | 全カード幅 `<= 304.0 px`、左端 `>= 8.0 px`、右端 `<= 312.0 px`、高さ `<= 624.0 px` となり垂直スクロールで全項目へ到達できる | `I5` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のテストで、`bin-dir-*`、`bin-mic-reset`、`recording-target-link`、`clip-{cid}`、`eq-freq-edit-btn`、`asset-import-status-dismiss`、`sb-fader-*`、`insp-fader-*`、4 箇所のペインスプリッタ、および `graph_zoom = 0.5`（`ui_text_scale = 1.0` および `2.0`）時のノードエディタ操作要素がすべて `>= 24.0 × 24.0 px` のヒット領域を持ちクリップされないことを検証できる。
- `A2`: `UiLayoutConfig.ui_text_scale` の `[1.0, 2.0]` クランプと TOML 永続化、`Settings` UI および `Cmd/Ctrl + +/-/0` による `100%..=200%` 切替、`200%` 拡大時の `window.rem_size() == 32.0 px`、ならびに `render_zoom_controls` のラベル幅不変性とメーター非クリップを自動テストで検証できる（WASM 版初期 `rem` 取得とブラウザズーム連動は手動確認で補完）。
- `A3`: ネイティブ側の相対行高 `>= 1.5` と `TextSpacingSpec::wcag_minimum()` 拡張レイアウト余白（WASM CSS `1.4.12` 上書き仕様と整合）のもとで、`waveform` メーターラベル、`eq-freq-axis`（`axis_inner` 高 `> 0`）、`aligned_route_row`、および `sb-fader` dB 数値にクリップや重なりがなく、[ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) の列縦揃え誤差 `< 1e-3 px` が保たれることを自動テストで検証できる。
- `A4`: `320 × 640 CSS px` の GPUI テストで、メイン画面 4 タブ（`Channels`、`Workspace`、`Voice`、`BGM / SE`）と全モーダル（`settings-panel-modal`、`degraded-diagnosis-modal`、`foley-editor-modal`、`chain-*`、`config-profile-manage-modal`、各種確認ダイアログ）が水平溢れ 0 件かつ 2 方向スクロール 0 件で描画され、既存の `680×720`、`960×640`、および `1360×860` テストが回帰しないことを検証できる。
- `A5`: メンテナーがネイティブ GUI および WASM ブラウザ版を幅 `320 px`、テキスト `200%`、WASM CSS `1.4.12` 上書き、および `--catalog` で起動し、視認性、操作性、およびスクロール到達性を目視確認する（毎回の CI へ WCAG 自動計測ジョブは追加しない）。

## テスト設計

結合テストは `crates/voxid-gui/tests/adr0199_wcag_reflow_scaling_and_targets.rs` に配置し、`adr` スキルの命名規則に従い `adr0199_i<番号>_a<番号>_<内容>` 形式で実装する。
あわせて、既存の [node_editor/tests.rs](../../crates/voxid-gui/src/node_editor/tests.rs#L2550-L2593)（`adr0116_i5_i6_a1_...`）、[adr0060_pane_splitters.rs](../../crates/voxid-gui/tests/adr0060_pane_splitters.rs)、[adr0068_eq_freq_axis.rs](../../crates/voxid-gui/tests/adr0068_eq_freq_axis.rs)、[adr0082_top_bar_and_waveform_buffer_layout.rs](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs)、[adr0178_ui_catalog.rs](../../crates/voxid-gui/tests/adr0178_ui_catalog.rs)、および [adr0195_routing_alignment_and_labeled_toolbars.rs](../../crates/voxid-gui/tests/adr0195_routing_alignment_and_labeled_toolbars.rs) の回帰を実行する。

- `adr0199_i1_a1_all_pointer_targets_meet_24px_minimum`: `VoxidApp` の実描画から `bin-dir-*`、`bin-mic-reset`、`recording-target-link`、`clip-0`、`eq-freq-edit-btn`、`asset-import-status-dismiss`、`sb-fader-0`、`insp-fader-0`、4 箇所のペインスプリッタ、および `graph_zoom = 0.5`（`ui_text_scale = 1.0` と `2.0` 双方）時のノードボタンとポートチップの `debug_bounds` を取得し、すべて幅と高さ `>= 24.0 px` かつカードおよびグループ枠内でクリップされないことを検証する。
- `adr0199_i2_a2_ui_text_scale_clamping_shortcuts_and_200_percent_rendering`: `UiLayoutConfig::clamp_ui_text_scale`、旧 TOML 読込フォールバック、`Settings` タブからの倍率変更、`Cmd/Ctrl + +/-/0` キー入力、および `200%` 描画時の `window.rem_size() == px(32.0)` とボタン、メーター、ならびにズーム倍率ラベルの比例拡大と幅不変性を検証する。
- `adr0199_i3_a3_text_spacing_tolerance_and_routing_column_alignment`: 相対行高 `>= 1.5` と `TextSpacingSpec::wcag_minimum()` 拡張余白および `200%` 倍率下で `route_column_widths_px`、メーターラベル、`plan_eq_freq_axis_labels`、および `axis_inner` 高さがクリップや重なりを起こさず、`aligned_route_row` 全行の `in-route-*` と `in-route-controls-*` の X 座標差が `1e-3 px` 未満であることを検証する。
- `adr0199_i4_a4_narrow_320x640_single_pane_reflow_without_collapse`: `320 × 640 px` ウィンドウで `VoxidApp` を描画し、4 タブ切替と右ペイン展開および折りたたみ双方において `sidebar-scroll` 高 `> 0.0`、`waveform-scroll` 幅と高 `> 0.0`、`right-pane-scroll` 幅 `<= 320.0`、EQ と下部デッキの非クリップ、ならびに全要素の左右端 `[0.0, 320.0]` 収容を検証する。
- `adr0199_i5_a4_modals_and_toasts_clamp_within_320x640_viewport`: `320 × 640 px` ウィンドウで `settings-panel-modal`、`degraded-diagnosis-modal`、`foley-editor-modal`、`chain-export-modal`、`chain-import-modal`、`chain-preview-modal`、`config-profile-manage-modal`、確認ダイアログ、および `ToastBanner` を順次開き、カード幅 `<= 304.0 px`、高さ `<= 624.0 px`、および内部要素の非溢れを検証する。

手動確認（`A5`）は、(1) macOS、Linux、および Windows 実機ウィンドウ幅を `320 px` まで縮小して 4 タブと各モーダルをスクロール操作できること、(2) `Cmd/Ctrl + =` で `200%` 拡大した際に文字とボタンが読めて操作できること、(3) WASM ブラウザ版でブラウザ `200%` ズーム、アプリ内 `200%` 拡大、および CSS `1.4.12` 上書き適用時に内容が欠落しないことを確認する。

## トレードオフ

ペインスプリッタ 4 箇所を `24.0 px` ヒット領域（視覚 `6.0 px`、縦方向最大 `+54.0 px` 増）とし、`zoom = 0.5` のノードボタンとポートチップへ `24.0 px` 下限を設けることで、縦空間のわずかな消費と縮小時の折り返しによるカード内密度増加が生じる。
しかし、`Spacing` 例外が成立しない隣接要素近接配置でも確実に WCAG 2.5.8 違反をゼロにでき、標準倍率（`1.0x`）時の視覚バランスと `120.0 px` 最小ペイン保護も損なわない。

狭幅 `< 640 px` では、4 ペインを縦積みせずに単一ペイン切替タブ方式を採用する。
同時視認性は下がるものの、`640 px` 高の中で波形、サイドバー、および下部デッキが潰れる問題を確実に防ぎ、`320 × 640` で全ペインを無クリップで操作できる。

また、ブレークポイントを `< 640 px` に限定して `>= 640 px` を従来の `ThreePane` とすることで、既存の `680×720`、`960×640`、および `1360×860` テストとデスクトップ通常利用時の 3 ペインワークフローへの影響を遮断できる。

## 参考文献

- [P1] W3C, *Web Content Accessibility Guidelines (WCAG) 2.2*（`1.4.4`, `1.4.10`, `1.4.12`, `2.5.8`）, W3C Recommendation, 2023-10-05, https://www.w3.org/TR/WCAG22/
- [P2] `voxid` [WCAG 2.2 Level AA アクセシビリティ調査（2026-12-20）](../research/2026-12-20-wcag-2-2-aa.md)（`A-05`, `A-06`, `A-08`, `A-11`）
- [P3] `voxid` [root ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [P4] `voxid` [root ADR 0068: EQ パネル横軸への対数周波数目盛り線とラベルの表示](0068-eq-panel-frequency-axis-labels.md)
- [P5] `voxid` [root ADR 0116: ノードエディタのポインタ接触によるグループドロップ判定とズームアウト時のレイアウト縮小](0116-node-editor-pointer-group-drop-and-zoom-scaling.md)
- [P6] `voxid` [root ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- [P7] `voxid` [root ADR 0195: インスペクタ出力ルーティング行の縦揃えとラベル付きツールバーの整理](0195-inspector-routing-alignment-and-labeled-toolbars.md)
- [P8] `voxid` [root ADR 0197: 非 IT ユーザー向けの DEGRADED 診断表示とワンクリック復旧アクションおよびトップバー発見性改善](0197-human-readable-degraded-diagnosis-and-recovery-actions.md)
- [P9] `gpui 0.3.0` (`src/window.rs:2741, 3845-3847`, `src/style.rs:438-473`, `src/styled.rs:545-555, 740-743`, `src/geometry.rs:3818, 3836`)
