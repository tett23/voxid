# ADR 0179: UI コントロールのホバーとアクティブの視覚フィードバック統一

Status: superseded-pending {"changes":[{"part":"実装すること 1、不変条件 I3（SmallToggle { active: true } の 0110 互換配色制約）","by":["docs/adr/0198-wcag-contrast-color-independence-and-password-paste.md"],"kind":"replace"},{"part":"実装すること 1、不変条件 I3（ハイライト中 render_graph_port_chip の文字色と枠線色）","by":["docs/adr/0198-wcag-contrast-color-independence-and-password-paste.md"],"kind":"replace"},{"part":"実装すること 1、実装しないこと（RecordingTogglePresentation::RecordingFilled の録音中配色）","by":["docs/adr/0198-wcag-contrast-color-independence-and-password-paste.md"],"kind":"replace"}],"depends":["docs/adr/0056-wcag-target-size-typography-and-se-filter-layout.md","docs/adr/0075-design-principle-svg-icons-no-text-fallback.md","docs/adr/0102-center-pane-toggle-buttons-and-split-right.md","docs/adr/0110-unify-on-off-toggle-presentation-and-active-color.md","docs/adr/0151-unify-zoom-controls-between-waveform-and-node-editor.md"]}

## 文脈

voxid の GUI（`voxid-gui`）は GPUI で実装されており、ツールバーボタン、トグル、タブ、アイコンボタン、コンテキストメニュー項目、および確認モーダルの操作ボタンを備えている。
しかし現状では、多くの操作部品がポインタをホバーした際や押下した際に色、枠線、およびカーソル形状を変えず、操作可能かどうかが視覚的に分かりにくい。

この問題を [v1.0.0-rc.2](../roadmap.md#v100-rc2) で解消するため、ボタンとインタラクティブ要素に対する共通の視覚フィードバック規約を定める必要がある。
あわせて、最小ターゲットサイズとコントラスト基準を定めた [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md)、SVG アイコン原則を定めた [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md)、および `ON`/`OFF` トグルのホバー挙動を定めた [ADR 0110](0110-unify-on-off-toggle-presentation-and-active-color.md) と矛盾しない配色契約を維持しなければならない。

本 ADR は `v1.0.0-rc.2` で先行実装する状態トークンと共通スタイルヘルパを規定する。
定義する定数、型、および関数は、提案中の [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) が計画する `ui/tokens.rs`、`ui/controls.rs`、および `ui/catalog.rs` へそのまま移動できる構成にする。

また、[ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の `ButtonVariant`（`Primary`、`Secondary`、`Danger`、`Ghost`）への移行を容易にするため、本 ADR の `ControlVisualKind` との対応を固定する。
具体的には、`Selected` を `Primary`、`Secondary` を `Secondary`、`Danger` を `Danger`、`SmallIconToggle` を `Ghost` に対応づける。

なお、[ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) は `proposed` 状態である。
そのため、`Status` 行の `depends` には含めず、コミット済みの ADR のみを依存先とする。

## 調査した事項

`main`（`d4002a7`）の `crates/voxid-gui/src/` および依存クレート `gpui 0.3.0` を調査し、以下の事実を確認した。

### 1. ホバー、アクティブ、およびカーソル指定の出現件数

`crates/voxid-gui/src/` の主要 4 ファイルにおける出現件数は次の表のとおりである。

| ファイル | 行数 | `.hover(` | `.active(` | `.cursor_pointer(` | `.cursor_default(` | `.on_click(` | `.on_mouse_down(` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `app.rs` | 18,426 | 5 | 0 | 8 | 0 | 263 | 23 |
| `node_editor.rs` | 9,344 | 1 | 0 | 3 | 0 | 48 | 22 |
| `chain_ui.rs` | 1,075 | 0 | 0 | 0 | 0 | 16 | 6 |
| `foley_editor.rs` | 1,640 | 0 | 0 | 0 | 0 | 34 | 2 |
| 合計 | 30,485 | 6 | 0 | 11 | 0 | 361 | 53 |

4 ファイル合計で `.on_click(` が 361 箇所、`.on_mouse_down(` が 53 箇所存在するのに対し、`.hover(` は 6 箇所、`.cursor_pointer(` は 11 箇所にとどまり、`.active(` と `.cursor_default(` は 0 箇所であった。

`.hover(` の 6 箇所はすべて次のとおりである。

- [app.rs](../../crates/voxid-gui/src/app.rs#L6408-L6412): `recording-toggle`（`hover_bg_color` と `hover_border_color` を適用するが、`.cursor_pointer()` を持たない）。
- [app.rs](../../crates/voxid-gui/src/app.rs#L6441-L6445): `recording-target-link`（枠線と文字色を変えるが、`.cursor_pointer()` を持たない）。
- [app.rs](../../crates/voxid-gui/src/app.rs#L10499): ペイン境界の水平スプリッタ（`.cursor_row_resize()` を持つ）。
- [app.rs](../../crates/voxid-gui/src/app.rs#L13780): 通常 SE パッドの有効時（`.cursor_pointer()` とホバー時の背景色と枠線色を持つが、`.active(...)` を持たない）。
- [app.rs](../../crates/voxid-gui/src/app.rs#L16243-L16246): `small_toggle_container_scaled`（`.cursor_pointer()` と [ADR 0110](0110-unify-on-off-toggle-presentation-and-active-color.md) 準拠のホバー色を持つが、`.active(...)` を持たない）。
- [node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L4221): `inline-graph-param-close`（`.cursor_pointer()` とホバー背景色 `BG_CARD` を持つが、`.active(...)` を持たない）。

`.cursor_pointer(` の 11 箇所は、上記のうち [app.rs](../../crates/voxid-gui/src/app.rs#L13779)、[app.rs](../../crates/voxid-gui/src/app.rs#L16242)、および [node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L4218) に加え、`render_zoom_controls` の 3 ボタン（[app.rs](../../crates/voxid-gui/src/app.rs#L16065)、[L16091](../../crates/voxid-gui/src/app.rs#L16091)、[L16101](../../crates/voxid-gui/src/app.rs#L16101)）、ならびに [app.rs](../../crates/voxid-gui/src/app.rs#L11544)、[L11749](../../crates/voxid-gui/src/app.rs#L11749)、[L12156](../../crates/voxid-gui/src/app.rs#L12156) とバイノーラルパッド操作領域（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L4997)、[L5075](../../crates/voxid-gui/src/node_editor.rs#L5075)）である。

### 2. 共通ボタンヘルパの呼び出し件数と欠落箇所

主要 4 ファイルにおける共通ボタンヘルパの呼び出し件数（`fn` 定義行を除く）は次のとおりである。

| ヘルパ関数 | `app.rs` | `node_editor.rs` | `chain_ui.rs` | `foley_editor.rs` | 合計 | `.hover(` | `.active(` | `.cursor_pointer(` |
| --- | ---: | ---: | ---: | ---: | ---: | :---: | :---: | :---: |
| `pill_button(` | 105 | 34 | 16 | 0 | 155 | なし | なし | なし |
| `pill_button_scaled(` | 1 | 1 | 0 | 0 | 2 | なし | なし | なし |
| `pill_button_with_icon(` | 15 | 2 | 0 | 0 | 17 | なし | なし | なし |
| `pill_icon_button(` | 2 | 0 | 0 | 0 | 2 | なし | なし | 呼び出し側のみ |
| `pill_button_disabled(` | 4 | 1 | 1 | 0 | 6 | なし | なし | なし |
| `small_toggle(` | 94 | 4 | 0 | 33 | 131 | あり | なし | あり |
| `small_toggle_scaled(` | 2 | 1 | 0 | 0 | 3 | あり | なし | あり |
| `small_toggle_with_icon(` | 6 | 0 | 0 | 0 | 6 | あり | なし | あり |
| `small_toggle_disabled(` | 8 | 0 | 0 | 0 | 8 | なし | なし | なし |
| `small_icon_toggle(` | 12 | 0 | 0 | 0 | 12 | なし | なし | なし |
| `on_off_toggle(` | 3 | 2 | 0 | 0 | 5 | あり | なし | あり |
| `on_off_toggle_scaled(` | 1 | 1 | 0 | 0 | 2 | あり | なし | あり |

`app.rs` の `pill_button_scaled(` 1 件、`on_off_toggle_scaled(` 1 件、および `small_toggle_scaled(` 2 件はそれぞれ `pill_button`、`on_off_toggle`、`small_toggle`、および `on_off_toggle_scaled` の内部からの委譲呼び出しである。
`node_editor.rs` では `on_off_toggle_scaled`、`small_toggle_scaled`、および `pill_button_scaled` が [L1919](../../crates/voxid-gui/src/node_editor.rs#L1919)、[L1942](../../crates/voxid-gui/src/node_editor.rs#L1942)、[L1962](../../crates/voxid-gui/src/node_editor.rs#L1962) で直接呼ばれており、`pill_button_disabled` は [L4736](../../crates/voxid-gui/src/node_editor.rs#L4736) で呼ばれている。

`pill_button_container_scaled`（[app.rs](../../crates/voxid-gui/src/app.rs#L15964-L15988)）と `small_icon_toggle`（[app.rs](../../crates/voxid-gui/src/app.rs#L16131-L16150)）は `.hover(`、`.active(`、および `.cursor_pointer(` のいずれも設定していない。
また、`render_svg_icon`（[icons.rs](../../crates/voxid-gui/src/icons.rs#L93-L99)）は SVG 要素自身に `.text_color(rgb(color))` を直接設定するため、親ボタンの `.text_color(...)` を変更してもアイコン色は自動で追従しない。
さらに、`small_icon_toggle` は通常時に `.border_1()` を持たず、選択時背景色も `ACCENT_BLUE`（`0x3b82f6`）である。

このため、次の代表箇所でホバーと押下の視覚フィードバックやカーソル指定が欠落している。

- **トップバーとタブ**: `settings-toggle`（[app.rs](../../crates/voxid-gui/src/app.rs#L6283)）、`toggle-right-pane`（[app.rs](../../crates/voxid-gui/src/app.rs#L6298)）、`sidebar-tab-devices` / `sidebar-tab-assets`（[app.rs](../../crates/voxid-gui/src/app.rs#L7085-L7103)）、`settings-nav-recording` / `settings-nav-assets` / `settings-nav-obs`（[app.rs](../../crates/voxid-gui/src/app.rs#L14854-L14885)）。
- **アイコンボタンと閉じるボタン**: `se-page-prev` / `se-page-next`（[app.rs](../../crates/voxid-gui/src/app.rs#L13558-L13580)）、`settings-close`（[app.rs](../../crates/voxid-gui/src/app.rs#L14942)）、`loading-cancel-btn`（[app.rs](../../crates/voxid-gui/src/app.rs#L15108)）。
- **ズーム操作（[ADR 0151](0151-unify-zoom-controls-between-waveform-and-node-editor.md)）**: `render_zoom_controls`（[app.rs](../../crates/voxid-gui/src/app.rs#L16044-L16108)）の 3 ボタンは `.cursor_pointer()` のみを呼び出し側で個別に付与しており、`.hover(` と `.active(` を持たない。
  なお、既存テスト [adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs#L475-L479) と [adr0151_unify_zoom_controls.rs](../../crates/voxid-gui/tests/adr0151_unify_zoom_controls.rs#L244-L248) は `render_zoom_controls` の関数本体に `.cursor_pointer()` が 3 個含まれることを文字列検査している。
- **コンテキストメニュー項目**: チャンネルメニュー `ctx-ch-rename` / `ctx-ch-enable` / `ctx-ch-mute` / `ctx-ch-solo` / `ctx-ch-monitor` / `ctx-ch-delete`（[app.rs](../../crates/voxid-gui/src/app.rs#L8870-L8938)）、ノードエディタメニュー `ctx-edge-delete`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L3853)）、`ctx-node-edit-params` / `ctx-node-enable` / `ctx-node-bypass` / `ctx-node-delete`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L3910-L3980)）、`ctx-group-edit` / `ctx-group-rename` / `ctx-group-enable` / `ctx-group-ungroup`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L4021-L4059)）。
- **確認モーダルとチェーン入出力モーダル**: `restart-confirm-cancel-btn` / `restart-confirm-proceed-btn`（[app.rs](../../crates/voxid-gui/src/app.rs#L15730-L15742)）、`consent-cancel-btn`（[app.rs](../../crates/voxid-gui/src/app.rs#L15797-L15807)）、`chain-export-close` / `chain-import-close` / `chain-preview-cancel` / `chain-preview-apply`（[chain_ui.rs](../../crates/voxid-gui/src/chain_ui.rs#L473-L998)）。
- **生 `div()` ベースのクリック可能要素**: `consent-confirm-btn`（[app.rs](../../crates/voxid-gui/src/app.rs#L15810-L15825)）は `bg(rgb(0x991b1b))` を直書きし、`.hover(`、`.active(`、`.cursor_pointer()`、および [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の最小ターゲットサイズを欠く。
  通常 SE パッド（[app.rs](../../crates/voxid-gui/src/app.rs#L13747-L13788)）は有効時に `.active(...)` を欠き、無効時に `.opacity(0.5)` のみで `.cursor_default()` を欠く。
  同様に、`foley-eq-band-{idx}`（[foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L714-L731)）と `render_graph_port_chip`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1833-L1888)）も生 `div()` に `.on_click(` やポインタ処理を持つがフィードバックを持たない。
- **無効状態のボタン**: `pill_button_disabled`（[app.rs](../../crates/voxid-gui/src/app.rs#L16122-L16129)）と `small_toggle_disabled`（[app.rs](../../crates/voxid-gui/src/app.rs#L16281-L16297)）は `.opacity(0.5)` を設定するのみで `.cursor_default()` を明示していない。
  また、`recording-toggle` の `BrowserDemoDisabled`（[app.rs](../../crates/voxid-gui/src/app.rs#L914-L925)）は無効状態にもかかわらず `hover_bg_color` と `hover_border_color` に通常時とは異なる色を設定している。

### 3. `gpui 0.3.0` のインタラクティブスタイル仕様

依存中の `gpui-0.3.0` および `gpui-macros-0.3.0` のソースを確認し、次の制約と挙動を確かめた。

- `hover`（`gpui-0.3.0/src/elements/div.rs:865-872`）は `debug_assert!(self.interactivity().hover_style.is_none(), "hover style already set")` を持つ。
  そのため、共通ヘルパ内部で `.hover(...)` を設定した要素へ呼び出し側が再び `.hover(...)` を付けると、デバッグビルドでパニックする。
- `active`（`gpui-0.3.0/src/elements/div.rs:1607-1613`）は `self.interactivity().active_style` を設定し、`src/elements/div.rs:3644-3648` で `hover_style`（`L3596-L3598`）の後に `style.refine(active_style)` される。
  したがって、ホバーしながら押下したときは `active` スタイルが `hover` スタイルを上書きして反映される。
- `cursor_pointer()` および `cursor_default()`（`gpui-macros-0.3.0/src/styles.rs:171-181`）は `self.style().mouse_cursor = Some(...)` への単なる代入であり、`debug_assert!` を持たない。
  そのため、ヘルパ内部で `.cursor_pointer()` を呼んだ要素に対して `render_zoom_controls` 側でも `.cursor_pointer()` を呼ぶ重複指定は冪等に動作する。
- `Div` に汎用の `.disabled(...)` メソッドは存在しない（`disabled` は `src/platform/app_menu.rs` のメニュー項目のみ）。
  そのため、無効状態の見た目は共通ヘルパの明示分岐で `.cursor_default()` と `.opacity(0.5)` を適用し、`.hover(...)` と `.active(...)` を登録しないことで実現する。

### 4. 既存色トークンとテストにおける WCAG コントラスト比

`wcag_contrast_ratio` と同一の式（sRGB 相対輝度）で主要ペアのコントラスト比を算出した。

- `TEXT_PRIMARY`（`0xe6eaf2`）対 `BG_TRACK`（`0x14171d`）は `14.88:1`、対 `BG_CARD`（`0x20242e`）は `12.87:1`、対 `0x2a303d` は `10.96:1`、対 `0x1a1e27` は `13.83:1`、対 `0x262c38` は `11.61:1`、対 `0x2d3544` は `10.22:1`、対 `0x1f2530` は `12.75:1`、対 `0x1e232d` は `13.06:1` である。
- `TEXT_ON_ACCENT`（`0xffffff`）対 `0x1d4ed8` は `6.70:1`、対 `0x2563eb` は `5.17:1`、対 `0x1e40af` は `8.72:1` である。
  一方で `TEXT_PRIMARY`（`0xe6eaf2`）対 `0x2563eb` は `4.29:1` と `4.5:1` を下回る。
- `TEXT_ON_ACCENT`（`0xffffff`）対 `0x991b1b` は `8.31:1`、対 `0xb91c1c` は `6.47:1`、対 `0x7f1d1d` は `10.02:1` である。
- `0xfca5a5` 対 `BG_CARD`（`0x20242e`）は `8.18:1`、対 `0x3b1820` は `8.27:1`、対 `0x2a1016` は `9.34:1` である。
- `TEXT_ON_ACCENT`（`0xffffff`）対 `ACCENT_BLUE`（`0x3b82f6`）は `3.68:1`、対 `ACCENT_RED`（`0xef4444`）は `3.76:1` である。
  また `TEXT_PRIMARY`（`0xe6eaf2`）対 `ACCENT_GREEN`（`0x22c55e`）は `1.89:1`、対 `ACCENT_AMBER`（`0xf59e0b`）は `1.78:1` である。
- 既存テスト [adr0110_i1_i2_on_off_toggle_presentation_matches_enabled_state](../../crates/voxid-gui/src/app.rs#L17903-L17921) および [adr0110_i3_active_toggle_hover_preserves_accent_blue](../../crates/voxid-gui/src/app.rs#L17924-L17930) は `on_off_toggle_presentation(true)` の `bg_color` と `hover_bg_color` が `ACCENT_BLUE` であることを直接検証している。
  また、[adr0102_center_pane_toolbar.rs](../../crates/voxid-gui/tests/adr0102_center_pane_toolbar.rs#L90-L93) は `pill_button_colors(true).1 == 0x1d4ed8` を直接検証している。

## 実装すること

### 1. コントロール種別ごとの状態トークンと配色規約

全インタラクティブ部品に共通の種別 `ControlVisualKind` と、各状態（`default`、`hover`、`active`）の配色パレット `ControlVisualPalette` を導入する。
新規に定義する色トークンの前景と背景の組み合わせはすべて WCAG AA（`4.5:1` 以上）を満たすものとする。

表の各列は「背景 / 枠線 / 文字」の 3 項目を明記する。

| `ControlVisualKind` | `default`（背景 / 枠線 / 文字） | `hover`（背景 / 枠線 / 文字） | `active`（押下時: 背景 / 枠線 / 文字） | カーソル |
| --- | --- | --- | --- | --- |
| `Secondary` | `BG_CARD` (`0x20242e`) / `BORDER_SUBTLE` (`0x2c3240`) / `TEXT_PRIMARY` | `0x2a303d` / `ACCENT_BLUE` / `TEXT_PRIMARY` (`10.96:1`) | `0x1a1e27` / `ACCENT_BLUE` / `TEXT_PRIMARY` (`13.83:1`) | `cursor_pointer` |
| `Selected` | `0x1d4ed8` / `ACCENT_BLUE` / `TEXT_ON_ACCENT` (`6.70:1`) | `0x2563eb` / `0x60a5fa` / `TEXT_ON_ACCENT` (`5.17:1`) | `0x1e40af` / `ACCENT_BLUE` / `TEXT_ON_ACCENT` (`8.72:1`) | `cursor_pointer` |
| `Danger` | `0x991b1b` / `ACCENT_RED` / `TEXT_ON_ACCENT` (`8.31:1`) | `0xb91c1c` / `0xf87171` / `TEXT_ON_ACCENT` (`6.47:1`) | `0x7f1d1d` / `ACCENT_RED` / `TEXT_ON_ACCENT` (`10.02:1`) | `cursor_pointer` |
| `SmallIconToggle { active: false }` | `BG_CARD` (`0x20242e`) / `BORDER_SUBTLE` (`0x2c3240`) / `TEXT_PRIMARY` (`12.87:1`) | `0x2a303d` / `BORDER_HOVER` (`0x4b5563`) / `TEXT_PRIMARY` (`10.96:1`) | `0x1a1e27` / `ACCENT_BLUE` / `TEXT_PRIMARY` (`13.83:1`) | `cursor_pointer` |
| `SmallIconToggle { active: true }` | `0x1d4ed8` / `ACCENT_BLUE` / `TEXT_ON_ACCENT` (`6.70:1`) | `0x2563eb` / `0x60a5fa` / `TEXT_ON_ACCENT` (`5.17:1`) | `0x1e40af` / `ACCENT_BLUE` / `TEXT_ON_ACCENT` (`8.72:1`) | `cursor_pointer` |
| `SmallToggle { active: false }` | `0x262c38` / `BORDER_SUBTLE` (`0x2c3240`) / `TEXT_PRIMARY` (`11.61:1`) | `0x2d3544` / `ACCENT_BLUE` / `TEXT_PRIMARY` (`10.22:1`) | `0x1f2530` / `ACCENT_BLUE` / `TEXT_PRIMARY` (`12.75:1`) | `cursor_pointer` |
| `SmallToggle { active: true }` | `ACCENT_BLUE` / `ACCENT_BLUE` / `TEXT_ON_ACCENT` (`3.68:1`) | `ACCENT_BLUE` / `ACCENT_BLUE` / `TEXT_ON_ACCENT` (`3.68:1`) | `0x2563eb` / `0x60a5fa` / `TEXT_ON_ACCENT` (`5.17:1`) | `cursor_pointer` |
| `MenuItem` | `BG_TRACK` (`0x14171d`) / `BORDER_SUBTLE` (`0x2c3240`) / `TEXT_PRIMARY` (`14.88:1`) | `0x262c38` / `ACCENT_BLUE` / `TEXT_PRIMARY` (`11.61:1`) | `0x1e232d` / `ACCENT_BLUE` / `TEXT_PRIMARY` (`13.06:1`) | `cursor_pointer` |
| `Disabled` | `BG_CARD` (`0x20242e`) / `BORDER_SUBTLE` (`0x2c3240`) / `TEXT_MUTED` + `opacity(0.5)` | 変化なし（`.hover()` 未登録） | 変化なし（`.active()` 未登録） | `cursor_default` |

`Selected` の文字色は、`0x2563eb` 上で `TEXT_PRIMARY` が `4.29:1` と基準を下回るのを避けるため、`TEXT_ON_ACCENT`（`0xffffff`）に統一する。
`pill_button_colors(true)` の背景色は [ADR 0102](0102-center-pane-toggle-buttons-and-split-right.md) の既存テスト互換を保つため `0x1d4ed8` を維持する。

また、`pill_button_with_icon`、`pill_icon_button`、および `small_icon_toggle` を含むアクティブ時のアイコン描画では、呼び出し側で `active` に応じた色（`active == true` なら `TEXT_ON_ACCENT`、`active == false` なら `TEXT_PRIMARY` または既存非選択色）を `render_svg_icon` へ渡す。
`render_svg_icon` は SVG 要素自身に `.text_color(rgb(color))` を持つため、親ボタンのテキスト色変更だけでは `settings-toggle` 等のアイコン色が白に変わらないからである。

同様に、`SmallIconToggle { active: true }` の背景色は `ACCENT_BLUE`（`0x3b82f6`）から `BG_SELECTED`（`0x1d4ed8`）へ変更する。
`TEXT_ON_ACCENT` 対 `ACCENT_BLUE` は `3.68:1` と WCAG AA（`4.5:1`）を下回るが、`0x1d4ed8` なら `6.70:1`（ホバー `0x2563eb` で `5.17:1`、押下 `0x1e40af` で `8.72:1`）を満たすためである。
あわせて、`small_icon_toggle` には通常時から `.border_1()` を付与し（非選択時は `BORDER_SUBTLE`、選択時は `ACCENT_BLUE`）、ホバーや押下時の枠線変化で要素寸法が 2px シフトするのを防ぐ。

一方、`SmallToggle { active: true }`（`on_off_toggle_presentation(true)`）の通常時とホバー時の背景色は、[ADR 0110](0110-unify-on-off-toggle-presentation-and-active-color.md) の不変条件 `I1` と `I3` を維持するため `ACCENT_BLUE` とし、押下時（`.active(...)`）にのみ `0x2563eb` へ変化させる。

コンテキストメニューの非破壊項目（`ctx-ch-rename`、`ctx-ch-enable`、`ctx-ch-mute`、`ctx-ch-solo`、`ctx-ch-monitor`、`ctx-node-edit-params`、`ctx-node-enable`、`ctx-node-bypass`、`ctx-group-edit`、`ctx-group-rename`、`ctx-group-enable`）は `MenuItem` に統一する。
破壊項目（`ctx-ch-delete`、`ctx-edge-delete`、`ctx-node-delete`、`ctx-group-ungroup`）のみ `Danger`（`pill_button_danger`）を使用する。
`foley-eq-band-{idx}`、`recording-target-link`、通常 SE パッド（有効時）、および `render_graph_port_chip`（`is_highlighted == false`）も `MenuItem` パレットを適用する。

`render_graph_port_chip`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1833-L1888)）には通常時から `.border_1()` を追加し、ホバーや押下時の寸法 2px シフトを防ぐ。
`is_highlighted == true` のときは既存の背景色（入力は `ACCENT_GREEN`、出力は `ACCENT_AMBER`）と文字色（`TEXT_PRIMARY`）を維持し、通常時の枠線を `BORDER_SUBTLE`、ホバー時の枠線を `TEXT_ON_ACCENT`（`0xffffff`）、押下時の枠線を `ACCENT_BLUE`（`0x3b82f6`）とする専用パレットを渡す。

`RecordingTogglePresentation`（[app.rs](../../crates/voxid-gui/src/app.rs#L896-L905)）には `active_bg_color: u32` と `active_border_color: u32` の 2 フィールドを追加し、状態ごとのモデル値を次のように更新する。

- `IdleOutlined`: `active_bg_color = 0x2a1016`、`active_border_color = ACCENT_RED`（文字色 `0xfca5a5` 対 `0x2a1016` は `9.34:1`）。
- `RecordingFilled`: `active_bg_color = BG_DANGER_HOVER`（`0xb91c1c`）、`active_border_color = ACCENT_RED`（文字色 `TEXT_ON_ACCENT` 対 `0xb91c1c` は `6.47:1`）。
- `BrowserDemoDisabled`: `hover_bg_color` と `active_bg_color` を `default` と同一の `BG_CARD`、`hover_border_color` と `active_border_color` を `default` と同一の `0x9f1239` にする。
  描画時は `apply_disabled_feedback` を適用し、`.cursor_default()` と `.opacity(0.5)` を付与して `.hover(...)` と `.active(...)` を登録しない。

### 2. 共通スタイル適用ヘルパの導入

`crates/voxid-gui/src/app.rs` のボタンヘルパ群の直近に、状態パレットとスタイル適用ヘルパを配置する。
将来 [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) で `ui/tokens.rs` と `ui/controls.rs` を切り出す際は、この定義と関数群をそのまま移動し、`app.rs` から互換 `pub use` する。

- `apply_disabled_feedback(el: Stateful<Div>) -> Stateful<Div>` は `.cursor_default()` と `.opacity(0.5)` を適用し、`.hover(...)` と `.active(...)` を登録しない。
- `apply_interactive_feedback(el: Stateful<Div>, palette: ControlVisualPalette) -> Stateful<Div>` は `palette.is_disabled` が `true` の場合に `apply_disabled_feedback(el)` へ委譲し、`false` の場合のみ `.cursor_pointer()`、`.hover(...)`、および `.active(...)` を登録する。
- `pill_button_danger(id, label)` は新規に定義し、内部で `pill_button_container`（[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の `min_w >= 24.0` px および `min_h >= 28.0` px を継承）と `control_visual_palette(ControlVisualKind::Danger)` を用いる。
- `pill_button_container_scaled`、`small_icon_toggle`、および `small_toggle_container_scaled` は `apply_interactive_feedback` を呼び出す。
  `pill_button_disabled` と `small_toggle_disabled` は `apply_disabled_feedback` を直接呼び出す。
- `gpui 0.3.0` の `debug_assert!` による二重 `.hover(...)` パニックを防ぐため、ヘルパ経由で構築した要素に対して呼び出し側で `.hover(...)` を重ね掛けしない。
- `render_zoom_controls` の 3 ボタンにある `.cursor_pointer()` は、既存テスト [adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs#L475-L479) および [adr0151_unify_zoom_controls.rs](../../crates/voxid-gui/tests/adr0151_unify_zoom_controls.rs#L244-L248) を無変更で通すために残す。
  `gpui-macros-0.3.0` の `.cursor_pointer()` は単なる代入で冪等なため、ヘルパ側と重ねてもパニックしない。

### 3. 対象 4 ファイルの全インタラクティブ要素への適用

次の 4 ファイルに含まれるすべてのクリック可能および押下可能な UI パーツへ規約を適用する。

1. `crates/voxid-gui/src/app.rs`:
   - `pill_button`（105 箇所）、`pill_button_scaled`（内部委譲 1 箇所）、`pill_button_with_icon`（15 箇所）、`pill_icon_button`（2 箇所）を `pill_button_container_scaled` 経由で自動適用する。
   - `small_icon_toggle`（12 箇所）は `BG_SELECTED`、`TEXT_ON_ACCENT`、`.border_1()`、および `apply_interactive_feedback` を適用する。
   - `pill_button_with_icon`、`pill_icon_button`、および `small_icon_toggle` のアクティブ時のアイコン呼び出し（`settings-toggle` 等）へ `TEXT_ON_ACCENT` を渡す。
   - `small_toggle`（94 箇所）、`small_toggle_scaled`（内部委譲 2 箇所）、`small_toggle_with_icon`（6 箇所）、`on_off_toggle`（3 箇所）、`on_off_toggle_scaled`（内部委譲 1 箇所）を `small_toggle_container_scaled` 経由で `.active(...)` まで自動適用する。
   - `render_zoom_controls` はヘルパ経由で `.hover(...)` と `.active(...)` を付与しつつ、既存テスト互換のため呼び出し側の `.cursor_pointer()` 3 箇所を維持する。
   - `recording-toggle` は `active_bg_color` と `active_border_color` を適用し、通常時は `.cursor_pointer()`、`.hover(...)`、および `.active(...)`、`BrowserDemoDisabled` 時は `apply_disabled_feedback` へ分岐する。
   - `recording-target-link` は `apply_interactive_feedback` で `.cursor_pointer()` と `.active(...)` を追加する。
   - 通常 SE パッド（[L13747-L13788](../../crates/voxid-gui/src/app.rs#L13747-L13788)）は有効時に `apply_interactive_feedback`（`MenuItem`）、無効時に `apply_disabled_feedback` を適用する。
   - `consent-confirm-btn` と `ctx-ch-delete` は `pill_button_danger` へ置換し、他のチャンネルメニュー非破壊項目は `MenuItem` を適用する。
   - `pill_button_disabled`（4 箇所）と `small_toggle_disabled`（8 箇所）は `apply_disabled_feedback` 経由で `.cursor_default()` を自動適用する。
2. `crates/voxid-gui/src/node_editor.rs`:
   - `pill_button`（34 箇所）、`pill_button_scaled`（1 箇所、`L1962`）、`pill_button_with_icon`（2 箇所）を `app.rs` のヘルパ経由で自動適用する。
   - `small_toggle`（4 箇所）、`small_toggle_scaled`（1 箇所、`L1942`）、`on_off_toggle`（2 箇所）、`on_off_toggle_scaled`（1 箇所、`L1919`）をヘルパ経由で自動適用する。
   - `pill_button_disabled`（1 箇所、`L4736`）をヘルパ経由で `.cursor_default()` 自動適用とする。
   - `inline-graph-param-close`（[L4216-L4227](../../crates/voxid-gui/src/node_editor.rs#L4216-L4227)）は `small_icon_toggle` へ置換する。
   - `ctx-edge-delete`、`ctx-node-delete`、および `ctx-group-ungroup` は `pill_button_danger` へ置換し、他のノードおよびグループメニュー非破壊項目は `MenuItem` を適用する。
   - `render_graph_port_chip`（[L1833-L1888](../../crates/voxid-gui/src/node_editor.rs#L1833-L1888)）は `.border_1()` を追加し、非ハイライト時は `MenuItem`、ハイライト時は枠線のみ変化させる専用パレットで `apply_interactive_feedback` を適用する。
3. `crates/voxid-gui/src/chain_ui.rs`:
   - `pill_button`（16 箇所）および `pill_button_disabled`（1 箇所）を `app.rs` のヘルパ経由で自動適用する。
4. `crates/voxid-gui/src/foley_editor.rs`:
   - `small_toggle`（33 箇所）を `app.rs` のヘルパ経由で `.active(...)` まで自動適用する。
   - `foley-eq-band-{idx}` へ `apply_interactive_feedback`（`MenuItem`）を適用する。

## 実装しないこと

- [ADR 0110](0110-unify-on-off-toggle-presentation-and-active-color.md) が定める `on_off_toggle_presentation(true)` の通常時とホバー時の背景色（`ACCENT_BLUE`）の変更。
  `TEXT_ON_ACCENT` 対 `ACCENT_BLUE` は `3.68:1` だが、既存不変条件の変更は別 ADR の範囲とする。
- `recording-toggle` の録音中背景色を `ACCENT_RED`（`3.76:1`）から別色相やより暗い赤色へ置き換えること。
  ホバーと押下時の視覚変化とカーソル修正、および `BrowserDemoDisabled` の無効化に留める。
- `render_graph_port_chip` のハイライト時背景色（`ACCENT_GREEN` / `ACCENT_AMBER`）の変更。
- `small_toggle_disabled`（[app.rs](../../crates/voxid-gui/src/app.rs#L16281-L16297)）の最小ターゲットサイズ変更（本 ADR では `.cursor_default()` の追加のみとする）。
- キーボードフォーカスのタブ巡回設計や `:focus-visible` リングの新規導入。
- [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) で計画している `app.rs` のモジュール分割と `--catalog` ビュー自体の実装。
- オーディオ DSP、IPC、およびボタンの要素 ID（`debug_selector`）の変更。

## 型とデータ構造

`crates/voxid-gui/src/app.rs` に追加および更新する定数、型、および関数を以下に示す。

```rust
pub const BG_CONTROL_HOVER: u32 = 0x2a303d;
pub const BG_CONTROL_ACTIVE: u32 = 0x1a1e27;
pub const BG_SELECTED: u32 = 0x1d4ed8;
pub const BG_SELECTED_HOVER: u32 = 0x2563eb;
pub const BG_SELECTED_ACTIVE: u32 = 0x1e40af;
pub const BG_DANGER: u32 = 0x991b1b;
pub const BG_DANGER_HOVER: u32 = 0xb91c1c;
pub const BG_DANGER_ACTIVE: u32 = 0x7f1d1d;
pub const BG_GHOST_HOVER: u32 = 0x262c38;
pub const BG_GHOST_ACTIVE: u32 = 0x1e232d;
pub const BG_TOGGLE_OFF: u32 = 0x262c38;
pub const BG_TOGGLE_OFF_HOVER: u32 = 0x2d3544;
pub const BG_TOGGLE_OFF_ACTIVE: u32 = 0x1f2530;
pub const BG_REC_IDLE_ACTIVE: u32 = 0x2a1016;
pub const BORDER_HOVER: u32 = 0x4b5563;
pub const BORDER_SELECTED_HOVER: u32 = 0x60a5fa;
pub const BORDER_DANGER_HOVER: u32 = 0xf87171;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlVisualKind {
    Secondary,
    Selected,
    Danger,
    SmallIconToggle { active: bool },
    SmallToggle { active: bool },
    MenuItem,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlVisualStyle {
    pub bg_color: u32,
    pub border_color: Option<u32>,
    pub text_color: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlVisualPalette {
    pub default: ControlVisualStyle,
    pub hover: ControlVisualStyle,
    pub active: ControlVisualStyle,
    pub is_disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingTogglePresentation {
    pub icon: Option<IconKind>,
    pub label: String,
    pub style: RecordingToggleStyle,
    pub bg_color: u32,
    pub border_color: u32,
    pub text_color: u32,
    pub hover_bg_color: u32,
    pub hover_border_color: u32,
    pub active_bg_color: u32,
    pub active_border_color: u32,
}

#[must_use]
pub const fn control_visual_palette(kind: ControlVisualKind) -> ControlVisualPalette { /* ... */ }

pub(crate) fn apply_disabled_feedback(
    el: gpui::Stateful<gpui::Div>,
) -> gpui::Stateful<gpui::Div> { /* ... */ }

pub(crate) fn apply_interactive_feedback(
    el: gpui::Stateful<gpui::Div>,
    palette: ControlVisualPalette,
) -> gpui::Stateful<gpui::Div> { /* ... */ }

pub(crate) fn pill_button_danger(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> { /* ... */ }
```

## 不変条件

- `I1`: `ControlVisualKind` の `Disabled` を除く全バリアントは、`control_visual_palette` が返す `default`、`hover`、および `active` の間で背景色または枠線色の少なくとも一方が互いに異なり、`default` と `active` の背景色は必ず異なる（[ADR 0110](0110-unify-on-off-toggle-presentation-and-active-color.md) の `SmallToggle { active: true }` は `default` と `hover` の一致を許容する）。
- `I2`: `ControlVisualKind::Disabled` および無効状態のボタン（`pill_button_disabled`、`small_toggle_disabled`、無効通常 SE パッド、`recording-toggle` の `BrowserDemoDisabled`）は `is_disabled == true` かつ `hover` と `active` の色が `default` と同一であり、描画要素は `cursor_default()` と `opacity(0.5)` を持ち、`.hover(...)` と `.active(...)` を登録しない。
- `I3`: `SmallToggle { active: true }` およびハイライト中の `render_graph_port_chip`（`ACCENT_GREEN` / `ACCENT_AMBER`）を除く全バリアントの各状態（`default`、`hover`、`active`）において、`wcag_contrast_ratio(text_color, bg_color) >= 4.5` が成り立つ。
- `I4`: `pill_button_container_scaled`、`pill_button_danger`、`small_icon_toggle`、`small_toggle_container_scaled`、および `apply_interactive_feedback` を経由する全有効ボタンは、`.hover(...)` と `.active(...)` をちょうど 1 回ずつ登録し、`.cursor_pointer()` を 1 回以上登録する（二重 `.hover(...)` による `gpui 0.3.0` デバッグパニックを起こさない）。
- `I5`: `consent-confirm-btn` は `pill_button_danger` を経由して [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の最小ターゲットサイズ（幅 `>= 24.0` px、高さ `>= 28.0` px）を満たし、`pill_button_colors(true).1 == 0x1d4ed8`（[ADR 0102](0102-center-pane-toggle-buttons-and-split-right.md)）と `on_off_toggle_presentation`（[ADR 0110](0110-unify-on-off-toggle-presentation-and-active-color.md)）の既存値を維持する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Secondary` / `Selected` / `Danger` / `MenuItem` | `default`、`hover`、`active` が視覚的に識別でき、全状態でコントラスト比 `>= 4.5` | `I1, I3, I4` |
| `SmallIconToggle { active: false }` | `default` は `BG_CARD`、`hover` は `0x2a303d`、`active` は `0x1a1e27`、通常時から `.border_1()` あり | `I1, I3, I4` |
| `SmallIconToggle { active: true }` | `default` は `0x1d4ed8`、`hover` は `0x2563eb`、`active` は `0x1e40af`、文字とアイコンは `TEXT_ON_ACCENT` | `I1, I3, I4` |
| `SmallToggle { active: true }` | `default` と `hover` の背景は `ACCENT_BLUE`、`active` は `0x2563eb`（`5.17:1`） | `I1, I5` |
| `SmallToggle { active: false }` | `default` は `0x262c38`、`hover` は `0x2d3544`、`active` は `0x1f2530` | `I1, I3, I5` |
| `Disabled`、`pill_button_disabled`、`small_toggle_disabled`、無効通常 SE パッド、`BrowserDemoDisabled` | `hover` と `active` で変化せず、`cursor_default()` と `opacity(0.5)` を持つ | `I2` |
| `pill_button` へ呼び出し側で `.hover(...)` を追加しない全箇所 | デバッグビルドでパニックせず、`.hover(...)` と `.active(...)` が各 1 回、`.cursor_pointer()` が 1 回以上適用される | `I4` |
| `consent-confirm-btn` | `pill_button_danger` の最小幅 `24.0` px と最小高さ `28.0` px、`hover` (`0xb91c1c`)、`active` (`0x7f1d1d`) を持つ | `I1, I3, I5` |

## 受けいれ条件

- `A1`（自動テスト）: `control_visual_palette` の全バリアントに対する状態差別化、コントラスト比（`>= 4.5`）、および無効状態の無変化を単体テストで検証できる。
- `A2`（自動テスト）: 共通ヘルパ（`pill_button`、`pill_button_scaled`、`pill_button_with_icon`、`pill_icon_button`、`pill_button_danger`、`small_icon_toggle`、`small_toggle`、`small_toggle_scaled`、`small_toggle_with_icon`、`on_off_toggle`、`on_off_toggle_scaled`、`render_zoom_controls`）および代表修正箇所（`consent-confirm-btn`、`foley-eq-band-*`、`render_graph_port_chip`、`recording-toggle`、`recording-target-link`、通常 SE パッド、`inline-graph-param-close`）にフィードバック欠落と二重 `.hover(...)` がないことを静的検査テストと `#[gpui::test]` で検証できる。
- `A3`（自動テスト）: 既存の [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md)、[ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md)、[ADR 0102](0102-center-pane-toggle-buttons-and-split-right.md)、[ADR 0110](0110-unify-on-off-toggle-presentation-and-active-color.md)、および [ADR 0151](0151-unify-zoom-controls-between-waveform-and-node-editor.md) のテストを含め `cargo test -p voxid-gui` が全件通過する。
- `A4`（実機確認）: `native-window` ビルドの GUI 上で、`app.rs`、`node_editor.rs`、`chain_ui.rs`、および `foley_editor.rs` の各ボタン、トグル、タブ、アイコンボタン、コンテキストメニュー項目、確認モーダル、ズームボタン、通常 SE パッド、および無効ボタンへマウスをホバーおよび押下し、色変化とカーソル形状（有効時はポインタ、無効時はデフォルト）が意図どおりに動作することを目視確認する。

## テスト設計

新規テストファイル `crates/voxid-gui/tests/adr0179_control_feedback.rs` に次のテストを追加する。

- `adr0179_i1_i2_palettes_distinguish_states_and_freeze_disabled`: `ControlVisualKind` の全バリアントに対して、有効バリアントの状態間差異と `Disabled` の無変化、および `recording_toggle_presentation` の `active_bg_color` / `active_border_color` と `BrowserDemoDisabled` の無変化を検証する（`I1, I2`）。
- `adr0179_i3_palettes_meet_wcag_aa_contrast`: `SmallToggle { active: true }` を除く全バリアントと全状態で `wcag_contrast_ratio(style.text_color, style.bg_color) >= 4.5` を検証する（`I3`）。
- `adr0179_i4_a2_helpers_and_interactive_sites_apply_single_feedback`: 対象 4 ファイルのソースと共通ヘルパを検査し、ヘルパ呼び出し側での二重 `.hover(` が 0 件であること、ヘルパ本体に `.cursor_pointer()`、`.hover(`、および `.active(` が各 1 回ずつ登録されていること、および生 `div()` ベースの修正対象箇所（`consent-confirm-btn`、`foley-eq-band-*`、`render_graph_port_chip`、`recording-target-link`、通常 SE パッド、`inline-graph-param-close`）が `apply_interactive_feedback`、`apply_disabled_feedback`、`small_icon_toggle`、または `pill_button_danger` を呼んでいることを検証する（`I4, A2`）。
- `adr0179_i5_a2_consent_confirm_and_disabled_buttons_render`（`#[gpui::test]`）: `consent-confirm-btn` が最小幅 `24.0` px 以上と最小高さ `28.0` px 以上を持つこと、`recording-toggle` の `BrowserDemoDisabled` にホバーおよび押下変化が発生しないこと、および通常 SE パッドの無効時に `.cursor_default()` と `.opacity(0.5)` が適用されることを検証する（`I2, I5, A2`）。

既存テスト（`adr0144_waveform_zoom_and_reset.rs`、`adr0151_unify_zoom_controls.rs` 等を含む）は変更せずに `cargo test -p voxid-gui` を実行して `A3` を確認する。

実機目視確認（`A4`）では次の操作を順に確認する。

1. トップバーの `Settings`、`Show Voice` / `Hide Voice`、`REC`（通常時とブラウザデモ無効時）、および `recording-target-link` をホバーと押下する。
2. サイドバータブ、設定モーダルのタブと閉じるボタン、SE ページ送りと通常 SE パッド（有効と無効）、およびズームボタン（`-` / `+` / `100%`）をホバーと押下する。
3. チャンネルとノードとエッジとグループのコンテキストメニュー（特に `Delete` / `Ungroup`）、確認モーダルの `Cancel` と `Delete`、チェーン入出力モーダル、ノードエディタの `inline-graph-param-close` とポートチップ、およびフォーリーエディタのボタンと EQ バンド行をホバーと押下する。

## トレードオフ

- **全ボタンのホバーとアクティブの処理をヘルパへ集約する方式**: 呼び出し側で個別のホバー色を指定する柔軟性は下がり、二重 `.hover(...)` を避ける規律が必要になる。
  しかし、360 箇所を超える `.on_click(` の大半へ個別実装するコストと漏れを防ぎ、[ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の `ui/controls.rs` と `ui/catalog.rs` へそのまま移行できる利点が上回る。
- **`render_zoom_controls` の `.cursor_pointer()` を残す判断**: ヘルパ側にも `.cursor_pointer()` があるためソース上は重複するが、既存テスト 2 本を無変更で維持でき、`gpui-macros-0.3.0` 上では単なる代入のため実行時の不整合も生じない。
- **`SmallToggle { active: true }` のホバー維持**: [ADR 0110](0110-unify-on-off-toggle-presentation-and-active-color.md) の互換性を守るため、`ON` トグルではホバー時に背景色が変化せず押下時（`.active(...)`）に変化する。
  これにより既存テストとクリック直後の状態視認性を損なわずに `v1.0.0-rc.2` へ導入できる。

## 参考文献

- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0075: デザイン原則: アイコンを文字や Unicode 記号で代替せず SVG ベクターアイコンで描画する](0075-design-principle-svg-icons-no-text-fallback.md)
- [ADR 0102: センターペイン上部ボタンのトグル一貫性と Split の右端配置](0102-center-pane-toggle-buttons-and-split-right.md)
- [ADR 0110: 入出力とノードエディタの ON/OFF トグル表示とアクティブ色の統一](0110-unify-on-off-toggle-presentation-and-active-color.md)
- [ADR 0151: 波形ツールバーとノードエディタのズーム操作 UI の統一](0151-unify-zoom-controls-between-waveform-and-node-editor.md)
- [ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- [voxid ロードマップ (v1.0.0-rc.2)](../roadmap.md#v100-rc2)
- W3C WCAG 2.2 Understanding Success Criterion 1.4.3: Contrast (Minimum)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid-gui/src/icons.rs](../../crates/voxid-gui/src/icons.rs)
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs)
- [crates/voxid-gui/src/chain_ui.rs](../../crates/voxid-gui/src/chain_ui.rs)
- [crates/voxid-gui/src/foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs)
