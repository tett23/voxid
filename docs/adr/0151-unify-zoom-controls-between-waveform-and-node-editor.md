# ADR 0151: 波形ツールバーとノードエディタのズーム操作 UI の統一

Status: superseded [{"part":"I1","by":["docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md"]}]

## 文脈

現行の GUI では、波形ツールバーとノードエディタツールバーの双方にズーム操作用のボタン群（縮小、倍率表示、拡大、`100%` リセット）を配置している。
しかし、両者の実装が個別に書かれているため、ボタンの見た目、サイズ、およびクリック時の振る舞いに不整合が生じている。

具体的には、ノードエディタが SVG アイコン付きの `pill_icon_button` を採用しているのに対し、波形ツールバーは文字ラベル `"-"` と `"+"` の `pill_button` を使用している。
その結果、両ツールバーで拡大縮小ボタンの幅と高さが異なり、同じアプリケーション内でありながら操作部品の統一感が損なわれている。

また、現在の倍率を表示するラベル（`waveform-zoom-label` と `zoom-level-label`）はプロポーショナルフォントかつ最小幅未指定で描画されている。
そのため、倍率が `75%` から `100%` へ変わる際にラベル幅がわずかに変動し、隣接するボタンの位置が横にずれる。

本 ADR では、両ツールバーのズーム操作 UI を共通ビルダー関数へ抽出し、ボタン部品、ラベル幅、カーソル表示、およびイベント伝播抑止を統一する仕様を定める。

## 調査した事項

`.worktrees/adr-proposals` の関連コードを調査し、以下の事実を確認した。

- **波形ツールバーのズーム UI**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L10042-L10091) の `waveform_toolbar` は、`div().max_w_full().flex().flex_wrap().items_center().gap_1()` の中に 4 要素を並べている。
  縮小ボタン `waveform-zoom-out`（`"-"`）と拡大ボタン `waveform-zoom-in`（`"+"`）は `pill_button` で、リセットボタン `waveform-zoom-reset`（`"100%"`）も `pill_button` で構築され、いずれも `.flex_shrink_0()` を持つが `.cursor_pointer()` と `cx.stop_propagation()` は持たない。
- **ノードエディタのズーム UI**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2996-L3042) の `render_node_editor` は、縮小ボタン `zoom-out` と拡大ボタン `zoom-in` に `pill_icon_button` と `render_svg_icon(IconKind::ZoomOut / IconKind::ZoomIn, ICON_SIZE_MD_PX, TEXT_PRIMARY)` を使用している。
  リセットボタン `zoom-reset` は `pill_button("zoom-reset", "100%", false)` で構築され、`.flex_shrink_0()`、`.cursor_pointer()`、および `cx.stop_propagation()` を持たない。
- **ピルボタンの寸法計算**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L13730-L13801) の `pill_button` は水平パディング `12.0` px と文字サイズ `14.0` px を用いるのに対し、`pill_icon_button` は `.px_2()`（`8.0` px）と `.flex_shrink_0()` を適用し、アイコンサイズ `ICON_SIZE_MD_PX`（`14.0` px）の子要素を配置する。
- **倍率ラベルの描画**: `waveform-zoom-label`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L10061-L10069)）と `zoom-level-label`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L3010-L3018)）は、いずれも `div().flex_shrink_0().px_1().text_xs().text_color(rgb(TEXT_MUTED)).child(format!("{:.0}%", zoom * 100.0))` であり、最小幅や等幅フォントを指定していない。
- **既存の関連テスト**: [crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs#L72-L82) はソース文字列に `pill_button("zoom-reset", "100%", false)` が含まれるかを検査しており、[crates/voxid-gui/tests/adr0075_svg_icons.rs](../../crates/voxid-gui/tests/adr0075_svg_icons.rs#L59-L64) は `node_editor.rs` に文字ベースの `pill_button("zoom-out", "-")` が残っていないことを検査している。

## 実装すること

### 1. 共通ズーム操作ビルダー `render_zoom_controls` の抽出

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に共通ヘルパー関数 `render_zoom_controls` と識別子構造体 `ZoomControlIds` を新設し、`waveform_toolbar` と `node_editor.rs` の `render_node_editor` の双方から呼び出す。
`render_zoom_controls` は `div().max_w_full().flex().flex_wrap().items_center().gap_1()` をコンテナとして返し、縮小ボタン、倍率ラベル、拡大ボタン、リセットボタンの 4 要素をこの順に配置する。

既存の要素 ID と `debug_selector` は変更せず、波形ツールバーでは `waveform-zoom-out`、`waveform-zoom-label`、`waveform-zoom-in`、`waveform-zoom-reset` を、ノードエディタでは `zoom-out`、`zoom-level-label`、`zoom-in`、`zoom-reset` をそのまま渡す。
各ズーム倍率の更新ロジック（波形は `step_waveform_zoom` による `0.25` 刻みおよび `0.25..=4.0`、ノードエディタは `0.1` 刻みおよび `0.5..=2.0` とパン位置リセット）は呼び出し側がクロージャで渡し、ビルダー内部の UI 構造だけを共通化する。

### 2. アイコンボタン、カーソル、およびイベント伝播の統一

縮小ボタンと拡大ボタンは、両ツールバーともに `pill_icon_button` と `render_svg_icon(IconKind::ZoomOut / IconKind::ZoomIn, ICON_SIZE_MD_PX, TEXT_PRIMARY)` で構築する。
リセットボタンは、両ツールバーともに `pill_button(ids.reset, "100%", false)` で構築する。

3 つのボタンすべてに `.flex_shrink_0()` と `.cursor_pointer()` を付与し、クリックハンドラの末尾で `cx.stop_propagation()` を必ず呼び出す。
これにより、ボタン寸法の統一、ホバー時のポインタカーソル表示、および親コンテナへのクリックイベント漏洩防止を両ツールバーで同一に保つ。

### 3. 倍率ラベルの幅固定化

倍率ラベル（`waveform-zoom-label` および `zoom-level-label`）には `.min_w(px(36.0))`、`.font_family("Menlo")`、および `.text_center()` を指定する。
表示形式は従来どおり `format!("{:.0}%", zoom * 100.0)` とし、最小値 `25%`（3 文字）から最大値 `400%`（4 文字）まで変化してもラベル要素の横幅が変動しないようにする。

### 4. 既存 ADR との関係

[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) で定めた要素 ID の割り当てとズーム倍率範囲はすべて維持する。
一方で、波形ツールバーのボタン表記がテキスト `"-"` と `"+"` から `IconKind::ZoomOut` と `IconKind::ZoomIn` へ変わる点と、クリック応答改善を共通ビルダーへ統合する点は、[ADR 0149](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md) のボタンクリック改善を包含して本 ADR で規定する。

## 実装しないこと

- 波形ズーム（`0.25..=4.0`）とノードエディタズーム（`0.5..=2.0`）の倍率範囲や刻み幅の統一。
- フォーリーエディタ（[crates/voxid-gui/src/foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L1148-L1160)）の `small_toggle` ベースズーム UI の変更。
- `pill_button` 汎用関数自体への `.cursor_pointer()` 一括付与（本 ADR ではズーム操作ボタン群に限定する）。

## 型とデータ構造

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に追加する識別子構造体と共通ビルダー関数のシグネチャを以下に示す。

```rust
pub(crate) struct ZoomControlIds {
    pub zoom_out: &'static str,
    pub label: &'static str,
    pub zoom_in: &'static str,
    pub reset: &'static str,
}

pub(crate) fn render_zoom_controls(
    ids: ZoomControlIds,
    zoom: f32,
    cx: &mut Context<VoxidApp>,
    on_zoom_out: impl Fn(&mut VoxidApp, &mut Window, &mut Context<VoxidApp>) + 'static,
    on_zoom_in: impl Fn(&mut VoxidApp, &mut Window, &mut Context<VoxidApp>) + 'static,
    on_reset: impl Fn(&mut VoxidApp, &mut Window, &mut Context<VoxidApp>) + 'static,
) -> gpui::Div
```

## 不変条件

- I1: 波形ツールバーとノードエディタのズーム操作グループは、同一の要素構成（`pill_icon_button` による縮小と拡大、`.min_w(px(36.0))` と `.font_family("Menlo")` を持つ倍率ラベル、`pill_button(..., "100%", false)` によるリセット）と同一のボタン寸法（幅と高さ）を持つ。
- I2: ズーム倍率 `zoom` が有効範囲（波形 `0.25..=4.0`、ノードエディタ `0.5..=2.0`）で変化しても、倍率ラベル要素のレイアウト横幅は一定である。
- I3: 3 つのズームボタン（縮小、拡大、リセット）は `.cursor_pointer()` を持ち、クリック時に親要素へイベントを伝播させない。
- I4: 既存の 8 つの要素 ID および `debug_selector`（`waveform-zoom-out`、`waveform-zoom-label`、`waveform-zoom-in`、`waveform-zoom-reset`、`zoom-out`、`zoom-level-label`、`zoom-in`、`zoom-reset`）はすべて保持される。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Waveform2D` モードと `NodeEditor` モードの縮小、拡大、リセットボタンの描画境界比較 | 対応するボタン同士の幅と高さが `1e-3` px 以内で一致する | I1 |
| 倍率ラベルへ `0.25`（`25%`）、`0.75`（`75%`）、`1.0`（`100%`）、`4.0`（`400%`）を順に適用 | 倍率ラベル要素の横幅の差が `1e-3` px 未満である | I2 |
| 縮小、拡大、リセットボタンのクリックおよび親コンテナのクリック監視 | 各ボタンの操作だけが発火し、親コンテナのクリックハンドラは発火しない | I3 |
| 両モードで要素境界を取得 | 8 つすべての `debug_selector` で空でない境界が取得できる | I4 |

## 受けいれ条件

- A1: `waveform_toolbar` と `render_node_editor` の双方が `render_zoom_controls` を呼び出してズーム操作 UI を描画している。
- A2: GPUI ウィンドウ上で波形モードの `waveform-zoom-out`、`waveform-zoom-in`、`waveform-zoom-reset` とノードエディタモードの `zoom-out`、`zoom-in`、`zoom-reset` の幅と高さがそれぞれ一致する。
- A3: 倍率を `75%` から `100%` や `400%` へ変更しても、`waveform-zoom-label` と `zoom-level-label` の横幅および後続ボタンの水平位置が変化しない。
- A4: 8 つの要素 ID に対するクリック操作（拡大、縮小、リセット）が両モードで正常に動作する。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0151_i<番号>_<内容>` および `adr0151_a<番号>_<内容>` とする。
既存の [crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs) が `node_editor.rs` 内のリテラル文字列 `pill_button("zoom-reset", "100%", false)` を検査している場合は、共通ビルダー `render_zoom_controls` への移行に合わせて検査対象を更新する。

- `crates/voxid-gui/tests/adr0151_unify_zoom_controls.rs`（新規 GUI 結合テスト）:
  - `adr0151_i1_i4_a1_a2_zoom_button_dimensions_match_across_modes`: `Waveform2D` モードと `NodeEditor` モードを順に描画し、`waveform-zoom-out` と `zoom-out`、`waveform-zoom-in` と `zoom-in`、`waveform-zoom-reset` と `zoom-reset` の幅と高さが一致し、8 つの要素すべてが存在することを検証する。
  - `adr0151_i2_a3_zoom_label_width_stable_across_percentages`: 波形およびノードエディタの倍率を `75%`、`100%`、および最大値へ変更した前後で、`waveform-zoom-label` と `zoom-level-label` の横幅およびリセットボタンの X 座標が変化しないことを検証する。
  - `adr0151_i3_a4_zoom_buttons_click_and_stop_propagation`: 両モードの縮小、拡大、リセットボタンをクリックして期待どおりズーム値が変化し、親コンテナへのクリック伝播が起きないことを検証する。

## トレードオフ

`render_zoom_controls` を [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に配置して両ツールバーから共有することで、UI 部品やスタイルの変更時に片方だけ取り残されるリスクをなくせる。
一方で、呼び出し側はズーム更新ロジックを 3 つのクロージャとして渡す必要があり、クリック時の分岐が少し増える。
ただし、ズーム倍率の定義域と刻み幅が波形とノードエディタで異なる以上、状態更新をクロージャで注入する構成は自然な分離である。

また、ラベルに `.min_w(px(36.0))` と `"Menlo"` を指定する方式は macOS 環境で確実に横幅を固定でき、実装も単純である。
将来他 OS へ展開する場合は、[ADR 0143](0143-monospace-fixed-width-meter-readouts.md) と同様にプラットフォーム別の等幅フォントフォールバックを検討する必要がある。

## 参考文献

- [ADR 0143: 波形カードヘッダの dBTP と LUFS 数値表示の等幅固定幅化](0143-monospace-fixed-width-meter-readouts.md)
- [ADR 0144: 波形ペインの水平ズーム操作とノードエディタの 100% リセットボタンの明示化](0144-waveform-zoom-and-node-editor-reset-button.md)
- [ADR 0149: 波形キャンバス上のスクロールズームとツールバーボタンのクリック応答改善](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md)
