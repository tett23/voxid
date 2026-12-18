# ADR 0103: Input/Output ピッカーのスクロール分離

Status: proposed

## 文脈

voxid の左サイドバー（`render_sidebar`）は、`Devices` タブの一覧表示領域である `sidebar-scroll` の内部に、`+ Input`、`+ Output`、および `Monitor Out:` から開くピッカーパネル（`picker-panel-container`）を配置している（[ADR 0029](0029-gui-fader-snap-picker-search-and-vector-icons.md)、[ADR 0084](0084-draggable-sidebar-inspector-height.md)）。
ピッカーパネルは内部に `max_h(px(260.0))` と縦スクロールを持つ候補一覧 `picker-scroll-list` を備える。

しかし、現在の実装では `picker-scroll-list` 上でホイールやトラックパッドによるスクロール操作を行うと、ピッカー内部だけでなく親要素の `sidebar-scroll` も同時にスクロールする。
候補一覧の端に達したときや、検索バーなどピッカー内の非スクロール領域上でスクロール操作を行ったときも、背後のチャンネル一覧やグループ一覧が動くため、利用者はピッカーとサイドバーを独立に操作できない。

そこで本 ADR では、ピッカーパネル（`picker-panel-container` および `picker-scroll-list`）上で発生した `ScrollEvent` が親の `sidebar-scroll` へ伝播しないよう遮断し、かつテストでスクロールオフセットを検証できるようにする設計を定める。

## 調査した事項

`main`（`bf7d054`）の実装および依存クレート `gpui` `0.3.0` のイベント配送を確認し、以下の事実を把握した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5504-L5510) の `render_sidebar` は、縦並びコンテナ `list` の先頭付近に `self.render_picker_panel(picker, cx)` を子要素として追加している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5760-L5791) では、その `list` を `scroll_content` として `.id("sidebar-scroll").debug_selector(|| "sidebar-scroll".to_string()).flex_1().min_h(px(0.0)).overflow_y_scroll()` に渡しており、`sidebar-scroll` は `ScrollHandle` を保持していない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6488-L6494) の `render_picker_panel` は、`picker-scroll-list` に `.id("picker-scroll-list").max_h(px(260.0)).overflow_y_scroll()` を設定しているが、`ScrollHandle` と `.on_scroll` を持たない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6891-L6924) の `picker-panel-container` は `.on_scroll(cx.listener(|this, _, _, cx| { if this.dismiss_tooltip() { cx.notify(); } }))` を登録しているものの、`cx.stop_propagation()` を呼んでいない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12037-L12049) の `settings-panel-overlay` および `crates/voxid-gui/src/node_editor.rs` のモーダルオーバーレイでは、`.on_scroll(|_, _, cx| cx.stop_propagation())` によって背後の要素へのスクロール伝播を止めている。
- `gpui` `0.3.0` では旧名 `ScrollWheelEvent` および `on_scroll_wheel` が非推奨とされ、`ScrollEvent` と `on_scroll` に統一されている。
- `gpui` `0.3.0` の `Div::overflow_y_scroll()` は、要素の `paint` 処理の後半で `Bubble` フェーズの `ScrollEvent` リスナを登録し、自身のオフセットを更新したあとも `cx.stop_propagation()` を呼ばない。また、`Div::on_scroll` のリスナは `overflow_y_scroll()` の内部リスナより先に登録されるため、`Bubble` フェーズ（登録の逆順実行）では子要素 `picker-scroll-list` のスクロール更新が先に走り、その後に親要素 `picker-panel-container` の `.on_scroll` が実行される。

## 実装すること

### 1. ピッカーパネルでの `ScrollEvent` 伝播遮断

`render_picker_panel` 内の `picker-panel-container` に登録されている `.on_scroll` ハンドラ内で `cx.stop_propagation()` を呼び出す。
これにより、`Bubble` フェーズで子要素 `picker-scroll-list` の `overflow_y_scroll()` が自身のオフセットを更新したあと、親要素 `picker-panel-container` がイベントの伝播を止めるため、さらに祖先の `sidebar-scroll` へは `ScrollEvent` が届かない。

また、検索バー（`picker-search-bar`）、パネル見出し、余白などの非スクロール領域上でスクロール操作が行われた場合や、`picker-scroll-list` がすでに上端または下端に到達している場合でも、`picker-panel-container` のヒットボックスがパネル全体を覆うため、同様に `sidebar-scroll` への伝播が遮断される。
`render_picker_panel` は `PickerKind::InputSource`、`PickerKind::OutputTarget`、`PickerKind::MonitorDevice` で共通して使われるため、3 種類のピッカーすべてで同じ分離が適用される。

### 2. `ScrollHandle` の明示管理とピッカー開閉時の振る舞い

`VoxidApp` に `sidebar_scroll_handle: gpui::ScrollHandle` と `picker_scroll_handle: gpui::ScrollHandle` を追加し、`sidebar-scroll` に `.track_scroll(&self.sidebar_scroll_handle)`、`picker-scroll-list` に `.track_scroll(&self.picker_scroll_handle)` をそれぞれ紐づける。
また、GPUI 結合テストから座標を取得できるよう、`picker-scroll-list` と `picker-search-bar` にも `.debug_selector` を付与する。
`open_picker` でピッカーを開く際は `self.picker_scroll_handle.set_offset(point(px(0.0), px(0.0)))` を呼び出し、前回のスクロール位置が残らないように初期化する。

一方で、`active_picker` を閉じたとき（`picker-close` のクリック、パネル外クリックの `on_mouse_down_out`、`escape` キー押下、または候補選択後の自動クローズ）は `picker-panel-container` が描画されないため、`sidebar-scroll` は遮断を受けず通常どおりスクロールできる。

### 3. `sidebar-scroll` 側の追加ガード

`sidebar-scroll` が将来ピッカー以外の別レイヤから誤って操作されることを防ぐため、`sidebar-scroll` のスクロール可否は `picker-panel-container` による `cx.stop_propagation()` を主たる防御とし、ピッカー外（通常のチャンネル一覧やグループ行の上）をスクロールしたときはピッカーが開いていてもいなくても `sidebar-scroll` の動作を妨げない。

## 実装しないこと

- ピッカーパネルを `sidebar-scroll` の外（フローティングオーバーレイや独立ウィンドウ）へ移設するレイアウト変更。
- `picker-scroll-list` 以外のスクロール領域（インスペクタ内の `inspector-scroll` や設定モーダル等）のスクロール仕様変更。
- ピッカー開閉時の `sidebar-scroll` の強制スクロールや位置リセット。

## 型とデータ構造

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` に以下のフィールドを追加し、`new_with_config_and_runtime_dir` で `gpui::ScrollHandle::new()` により初期化する。

```rust
pub struct VoxidApp {
    // ...
    pub sidebar_scroll_handle: gpui::ScrollHandle,
    pub picker_scroll_handle: gpui::ScrollHandle,
}
```

## 不変条件

- `I1`: `active_picker` が `Some(_)` の状態で、`picker-scroll-list` または `picker-panel-container` の境界内の任意の座標に対して `ScrollEvent` を送出したとき、`sidebar_scroll_handle.offset()` は送出前後で変化しない。
- `I2`: `active_picker` が `Some(_)` かつ `picker-scroll-list` にスクロール可能な余白がある状態で、`picker-scroll-list` の境界内に縦スクロールの `ScrollEvent` を送出したとき、`picker_scroll_handle.offset().y` はスクロール方向に応じて変化する。
- `I3`: `picker-scroll-list` がすでに上端または下端のスクロール限界に到達している状態でさらに同方向の `ScrollEvent` を送出しても、`sidebar_scroll_handle.offset()` は変化しない。
- `I4`: `active_picker` が `None` の状態（初期状態およびピッカーを閉じた直後）で、`sidebar-scroll` にスクロール可能な余白があるときに `sidebar-scroll` の境界内に縦スクロールの `ScrollEvent` を送出すると、`sidebar_scroll_handle.offset().y` が変化する。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `active_picker = Some(InputSource)` で `picker-scroll-list` 中央に下スクロール送出 | `picker_scroll_handle.offset().y` が減少し、`sidebar_scroll_handle.offset()` は不変 | I1, I2 |
| `active_picker = Some(OutputTarget)` で `picker-search-bar` 上に下スクロール送出 | `sidebar_scroll_handle.offset()` は不変 | I1 |
| `picker-scroll-list` が下端到達済みの状態でさらに下スクロール送出 | `picker_scroll_handle.offset()` も `sidebar_scroll_handle.offset()` も不変 | I1, I3 |
| `active_picker` を `None` に戻したあとに `sidebar-scroll` 上で下スクロール送出 | `sidebar_scroll_handle.offset().y` が減少する | I4 |

## 受けいれ条件

- `A1`: Input ピッカー、Output ピッカー、および Monitor ピッカーのいずれも、ピッカー内の候補リストをスクロールした際に `picker-scroll-list` だけがスクロールし、左サイドバー本体（`sidebar-scroll`）がスクロールしない。
- `A2`: ピッカー内の検索バーやヘッダなどの非スクロール領域、およびリスト端到達後の追加スクロール操作でも `sidebar-scroll` が動かない。
- `A3`: ピッカーを閉じた後は、`sidebar-scroll` が従来どおりスクロールできる。

## テスト設計

`crates/voxid-gui/tests/` に GPUI 結合テスト（`#[gpui::test]` と `VisualTestContext`）を追加し、`debug_bounds` と `simulate_scroll` を使って以下の検証を行う。

- `adr0103_i1_i2_i3_a1_a2_picker_scroll_does_not_scroll_sidebar`: 多数の入力チャンネルを登録して `sidebar-scroll` をスクロール可能な状態にし、`open_picker(PickerKind::InputSource)`（および `PickerKind::OutputTarget`）でピッカーを開いて描画する。`debug_bounds("picker-scroll-list")` の中心座標へ `simulate_scroll` で縦スクロールを送出し、`picker_scroll_handle.offset().y` が変化することと `sidebar_scroll_handle.offset()` が変化しないことを確かめる。続けてリスト端までスクロールさせた後の追加送出、および `debug_bounds("picker-search-bar")` 上への送出でも `sidebar_scroll_handle.offset()` が変化しないことを確かめる（`I1`, `I2`, `I3`, `A1`, `A2`）。
- `adr0103_i4_a3_sidebar_scroll_works_after_closing_picker`: ピッカーを閉じた状態（`active_picker = None`）で `debug_bounds("sidebar-scroll")` の範囲内へ `simulate_scroll` を送出し、`sidebar_scroll_handle.offset().y` が変化することを確かめる（`I4`, `A3`）。

## トレードオフ

`picker-panel-container` で `cx.stop_propagation()` を呼ぶ方式は、既存の `settings-panel-overlay` と同じ GPUI 標準のイベント遮断であり、最小の変更で確実に `sidebar-scroll` への伝播を止められる。
一方で、`active_picker` が開いている間はピッカーパネル領域上でのスクロールでサイドバー全体を動かすことができなくなるが、利用者はピッカーをスクロールしようとしてカーソルをパネル上に置いているため、背後のサイドバーが動かない方が意図に沿う。

代替案として、ピッカーパネルを `sidebar-scroll` の外に `absolute` 配置してオーバーレイ化する案もあったが、スクロール位置やサイドバー幅との追従計算が増えて変更範囲が拡大するため採用しなかった。

## 参考文献

- なし
