# ADR 0149: 波形キャンバス上のスクロールズームとツールバーボタンのクリック応答改善

Status: superseded [{"part":null,"by":["docs/adr/0165-high-resolution-waveform-zoom-and-detail.md"],"kind":"supplement","note":"Shift+scroll adjusts vertical amplitude zoom; unmodified scroll adjusts horizontal time zoom"},{"part":"実装すること / 1.・実装すること / 3.・I1・I2 (キャンバス外限定前提)・A1・A2 (キャンバス外限定縦スクロール前提)・adr0149_i1_a1_* / adr0149_i2_a2_*","by":["docs/adr/0214-restore-waveform-vertical-scroll-and-modifier-zoom.md"],"kind":"replace"}]

## 文脈

[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) で波形ペインの水平ズーム機能とツールバーのズームボタンを導入したが、利用者から二つの操作上の問題が報告された。
一つ目は、波形表示の上でホイールやトラックパッドをスクロールしても波形がズームせず、トラック一覧の縦スクロールに吸われてしまう問題である。
二つ目は、波形ツールバーのズームボタン（`-`、`+`、`100%`）をクリックしても反応が安定しない問題である。

前者の原因は、`waveform-tracks` の `on_scroll` ハンドラが `Cmd` または `Ctrl` の同時押しを必須としており、通常のスクロールイベントをすべて親の縦スクロールコンテナへ流しているためである。
後者の原因は、ズームボタンに `.cursor_pointer()` が設定されておらず操作可能であることが視覚的に分かりにくい点と、クリックハンドラで `cx.stop_propagation()` を呼ばず親要素へイベントが伝播しうる点にある。

本 ADR は [ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) の「3. 修飾キー付きスクロールによるズームと縦スクロールの両立」と「2. 波形ツールバーへのズーム操作 UI の追加」の振る舞いを一部改定する。
具体的には、波形キャンバス上の通常スクロールで水平ズームを実行し、キャンバス外でのみ縦スクロールを効かせる仕様と、ズームボタンへの `.cursor_pointer()` および `cx.stop_propagation()` の付与を定める。

## 調査した事項

`.worktrees/adr-proposals` の [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) および [crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs) を調査し、以下の事実を確認した。

- **波形トラック一覧のスクロール処理**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L9762-L9780) の `waveform-tracks` は `on_scroll` で `ev.modifiers.platform || ev.modifiers.control` が `true` のときだけ `scroll_waveform_zoom(this.waveform_zoom, delta_y, true)` と `cx.stop_propagation()` を実行する。修飾キーがない場合はイベントが親の `waveform-scroll`（10152 行）または `waveform-scroll-split`（10212 行）へ伝播する。
- **波形ツールバーのズームボタン**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L10049-L10090) の `waveform-zoom-out`、`waveform-zoom-in`、および `waveform-zoom-reset` は `pill_button` で構築されている。[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L13730-L13789) の `pill_button` は `.cursor_pointer()` を付与しておらず、各ボタンの `on_click` ハンドラも `cx.stop_propagation()` を呼んでいない。
- **波形キャンバスコンテナ**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L10339-L10356) の `render_waveform_track` は、各トラックの `canvas(...)` を `div().flex_1().h_full()` で包んでいる。このコンテナには現在 `on_scroll` ハンドラが付いておらず、トラックのヘッダ部（10285 行）や余白と同じくすべての通常スクロールが `waveform-tracks` へ抜ける。
- **既存のスクロールテスト**: [crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs#L179-L269) の `adr0144_a2_waveform_scroll_zoom_vs_vertical_scroll` は、`waveform-scroll` の中心座標へ修飾キーなしでスクロールを送り、`waveform_zoom` が変化せず縦スクロールすることを確認している。

## 実装すること

### 1. 波形キャンバスコンテナへの直接スクロールズームの付与

`render_waveform_track` 内の `canvas(...)` を包む `div().flex_1().h_full()` コンテナに、`.on_scroll(...)` ハンドラを直接追加する。
このハンドラは修飾キーの有無を問わず `ev.delta.pixel_delta(px(16.0)).y` を読み取り、`scroll_waveform_zoom(this.waveform_zoom, delta_y, true)` が `Some(new_zoom)` を返したときに `this.waveform_zoom` を更新し、`this.persist_ui_layout()` と `cx.notify()` を呼ぶ。
また、波形キャンバス上のスクロールが親の縦スクロールへ漏れないよう、ズーム値が上限や下限で変化しない場合や微小デルタの場合を含めて常に `cx.stop_propagation()` を呼ぶ。

一方で、波形キャンバス以外の領域（トラックヘッダ、トラック間の余白、空状態カードなど）での通常スクロールは、従来どおり親の `waveform-scroll` または `waveform-scroll-split` へ流して縦スクロールさせる。
さらに、`waveform-tracks` に付いている `Cmd` または `Ctrl` 押下時の `on_scroll` ハンドラはそのまま維持し、キャンバス外でも修飾キー付きスクロールでズームできるようにする。

### 2. 波形ツールバーのズームボタンのクリック応答改善

`waveform_toolbar` 内の `waveform-zoom-out`、`waveform-zoom-in`、および `waveform-zoom-reset` に `.cursor_pointer()` を追加する。
あわせて、これら 3 つのボタンの `on_click` ハンドラの末尾で `cx.stop_propagation()` を呼び、クリックイベントが親コンテナへ伝播したり取りこぼされたりすることを防ぐ。

### 3. 既存のズーム仕様との関係の整理

[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) の不変条件 `I1` から `I4` はすべて維持する。
特に `I3` は純粋関数 `scroll_waveform_zoom` の性質を定めたものであり、波形キャンバスのハンドラが第 3 引数に `true` を渡す形と両立するため変更しない。

一方で、[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) の受けいれ条件 `A2` のうち「修飾キーなしのスクロールでは `waveform_zoom` が変化せず、トラック一覧が縦スクロールする」という記述は、本 ADR により「波形キャンバス外の修飾キーなしスクロールではトラック一覧が縦スクロールし、波形キャンバス上のスクロールでは修飾キーなしで `waveform_zoom` が変化する」へ改定する。
本 ADR が採択された際は、[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) のステータスを `superseded` とし、`part` に `受けいれ条件 A2`（および「3. 修飾キー付きスクロールによるズームと縦スクロールの両立」）の改定を記録する。

## 実装しないこと

- [ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) で定めたズーム倍率範囲（`0.25..=4.0`）、加算ステップ（`0.25`）、乗算ステップ（`1.1`）、および `effective_waveform_bucket_count` の計算式の変更。
- 波形ペインにおける水平スクロールバーやドラッグによる水平パン機能の追加。
- 垂直ステレオメーター領域やトラックヘッダ領域への修飾キーなしズームの拡張。

## 不変条件

[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) の `I1` から `I4` に加え、本 ADR では以下の不変条件を定める。

- I1: 波形キャンバスコンテナ上の `on_scroll` は、修飾キーの有無にかかわらず `scroll_waveform_zoom(current, delta_y, true)` と同じ条件で `waveform_zoom` を更新し、すべてのスクロールイベントに対して親コンテナへの伝播を止める。
- I2: 波形キャンバス外の `waveform-tracks` 領域における修飾キーなしの `on_scroll` は、`waveform_zoom` を変更せず、親の縦スクロールコンテナへの伝播を止めない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 波形キャンバス上で修飾キーなし正方向スクロール（`delta_y = 24.0`） | `waveform_zoom` が増加し、`waveform-scroll` の縦位置は変化しない | I1 |
| 波形キャンバス上で最大倍率 `4.0` のまま正方向スクロール（`delta_y = 24.0`） | `waveform_zoom` は `4.0` のままで、`waveform-scroll` の縦位置も変化しない | I1 |
| トラックヘッダまたは余白上で修飾キーなし負方向スクロール（`delta_y = -120.0`） | `waveform_zoom` は変化せず、`waveform-scroll` の縦位置が変化する | I2 |
| トラックヘッダまたは余白上で `Cmd` + 正方向スクロール（`delta_y = 24.0`） | `waveform_zoom` が増加し、`waveform-scroll` の縦位置は変化しない | I2 |

## 受けいれ条件

- A1: `CenterPaneMode::Waveform2D` および `CenterPaneMode::Split` の各波形トラックのキャンバス上で修飾キーなしにスクロールすると `waveform_zoom` が変化し、`waveform-scroll` および `waveform-scroll-split` は縦スクロールしない。
- A2: 波形キャンバス外の領域（トラックヘッダや余白）で修飾キーなしにスクロールすると `waveform_zoom` は変化せず、`waveform-scroll` および `waveform-scroll-split` が縦スクロールする。また、同じ領域で `Cmd` または `Ctrl` を押しながらスクロールすると `waveform_zoom` が変化し、縦スクロールしない。
- A3: `waveform_toolbar` の `waveform-zoom-out`、`waveform-zoom-in`、および `waveform-zoom-reset` がクリックで確実に `waveform_zoom` を更新または `1.0` へリセットし、イベントが親要素へ伝播しない。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0149_i<番号>_<内容>` および `adr0149_a<番号>_<内容>` とする。
既存の [crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs) については、`adr0144_a2_waveform_scroll_zoom_vs_vertical_scroll` が波形キャンバス外の領域を基準に縦スクロールを検証するよう調整するか、本 ADR のテストへ引き継ぐ。

- [crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs)（または新規 GUI 結合テスト）:
  - `adr0149_i1_a1_waveform_canvas_scroll_zooms_without_modifier`: 波形キャンバス要素の境界上で修飾キーなしのスクロールを送り、`waveform_zoom` が変化し、`waveform-scroll` のオフセットが変化しないことを検証する。
  - `adr0149_i2_a2_non_canvas_scroll_preserves_vertical_scroll_and_modifier_zoom`: 波形キャンバス外の領域（トラックヘッダなど）で修飾キーなしスクロールが縦スクロールのみを起こし、`Cmd` または `Ctrl` 付きスクロールが `waveform_zoom` のみを更新することを検証する。
  - `adr0149_a3_waveform_toolbar_zoom_buttons_respond_to_clicks`: `waveform-zoom-in`、`waveform-zoom-out`、および `waveform-zoom-reset` のクリックで `waveform_zoom` が期待どおり変化し、`1.0` へ戻ることを検証する。

## トレードオフ

波形キャンバス上の通常スクロールを水平ズームに割り当てたことで、トラックが縦に多数並んだ状態でも、波形の上で直感的に時間軸を拡大縮小できる。
一方で、波形キャンバスの真上で縦スクロールしようとした場合は水平ズームになるため、一覧を縦に送るにはトラックヘッダ、垂直メーター側、またはトラック間の余白でスクロールする必要がある。
ただし、各トラックカードにはヘッダ行と右側のステレオメーター領域および余白が存在し、`Cmd` / `Ctrl` + スクロールも引き続き残しているため、操作の逃げ道は確保されている。

## 参考文献

- [ADR 0144: 波形ペインの水平ズーム操作とノードエディタの 100% リセットボタンの明示化](0144-waveform-zoom-and-node-editor-reset-button.md)
