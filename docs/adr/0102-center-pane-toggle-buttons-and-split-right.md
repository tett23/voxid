# ADR 0102: センターペイン上部ボタンのトグル一貫性と Split の右端配置

Status: superseded [{"part":"実装すること / 1.、I1、A1（ボタンを 4 つとする並び）","by":["docs/adr/0232-toggle-bottom-deck-from-center-toolbar.md"],"kind":"replace"}]

## 文脈

現在の `voxid-gui` では、センターペイン最上部のモードツールバー `center-toolbar` に `Waveform`、`Node Editor`、`Split`、`EQ` の 4 つのピルボタンが並んでいる。
しかし、このツールバーには操作の一貫性を損なう 2 つの問題がある。

第一に、表示モードボタンの並び順と機能が混在している。
`Waveform`、`Node Editor`、`Split` の 3 つの表示モードボタンの右側に、独立したパネル開閉トグルである `EQ` が置かれており、すべてのペインを同時に開く `Split` ボタンが左側の 3 番目に挟まっている。
直感的な配置としては、個別の主要ペイン（`Waveform` と `Node Editor`）とパネル（`EQ`）のトグルボタンが左から並び、全開モードである `Split` が一番右にあるべきである。

第二に、`Waveform` と `Node Editor` のボタンがトグルとして振る舞わず、アクティブ表示も実際のペイン表示と食い違っている。
現状では、`Split` モードを選択すると `Waveform` と `Node Editor` の両ペインが画面に表示されているにもかかわらず、`Waveform` ボタンと `Node Editor` ボタンの両方が消灯する。
また、`Split` モードの状態で `Waveform` や `Node Editor` をクリックすると、もう一方を閉じるトグル動作ではなくその単一モードへの直接切り替えになり、逆に `NodeEditor` モードで `Waveform` をオンにして `Split` へ合流させることもできない。

そこで本 ADR では、`center-toolbar` のボタン順序を `[Waveform] [Node Editor] [EQ] [Split]` へ改めるとともに、`Waveform` と `Node Editor` のアクティブ表示およびクリック遷移をトグル動作として一貫させる仕様を定める。

## 調査した事項

`main` ブランチ（コミット `62272ea` および最新の `da2c1e7`）の関連ソースコードとテストを調査し、以下の事実を確かめた。

- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L105-L113) の `CenterPaneMode` は `Waveform2D`（既定値）、`NodeEditor`、`Split` の 3 バリアントを定義している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L9078-L9118)（コミット `62272ea` では 9070〜9120 行目）の `center-toolbar` は、`mode-wf`（`Waveform`）、`mode-ne`（`Node Editor`）、`mode-split`（`Split`）、`toggle-eq-panel`（`EQ`）の順に `pill_button` を配置している。
- 同箇所において、`mode-wf` の `active` 引数は `mode == CenterPaneMode::Waveform2D`、`mode-ne` の `active` 引数は `mode == CenterPaneMode::NodeEditor`、`mode-split` の `active` 引数は `mode == CenterPaneMode::Split`、`toggle-eq-panel` の `active` 引数は `self.show_eq_panel` となっている。そのため、`CenterPaneMode::Split` のときは `mode-wf` と `mode-ne` がともに `false`（消灯）になる。
- 同箇所のクリックハンドラは、`mode-wf` が無条件に `CenterPaneMode::Waveform2D` へ、`mode-ne` が `ensure_graph_initialized()` の後に無条件に `CenterPaneMode::NodeEditor` へ、`mode-split` が `ensure_graph_initialized()` の後に無条件に `CenterPaneMode::Split` へ設定し、`persist_ui_layout()` と `cx.notify()` を呼んでいる。一方、`toggle-eq-panel` は `this.show_eq_panel = !this.show_eq_panel;` で反転し、`persist_ui_layout()` と `cx.notify()` を呼んでいる。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2271-L2276) の `tick_waveform` は `matches!(self.state.center_pane_mode, CenterPaneMode::Waveform2D | CenterPaneMode::Split)` によって波形表示の有無を判定している。
- [crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs](../../crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs#L184-L215) および [crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs#L264-L315) は、`Split` 状態で `mode-ne` をクリックして `CenterPaneMode::NodeEditor` へ遷移し、続けて `mode-wf` をクリックして `CenterPaneMode::Waveform2D` へ遷移することを前提としている。

## 実装すること

本 ADR では、ボタン配置の変更、アクティブ表示とトグル遷移規則の導入、および既存テストの更新の 3 点を実装する。

### 1. ボタン配置の変更

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `center-toolbar` における 4 つの `pill_button` の並び順を、左から次の順序へ変更する。

1. `mode-wf`（ラベル `"Waveform"`）
2. `mode-ne`（ラベル `"Node Editor"`）
3. `toggle-eq-panel`（ラベル `"EQ"`）
4. `mode-split`（ラベル `"Split"`）

各ボタンの `id`、`debug_selector`、`flex_shrink_0()`、およびツールバーの `flex_wrap()` による折り返し動作（[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md)、[ADR 0082](0082-top-bar-buf-and-show-voice-layout.md)）は維持する。

### 2. アクティブ表示とトグル遷移規則

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `CenterPaneMode` に表示判定およびトグル遷移の純粋メソッドを追加し、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `center-toolbar` と `tick_waveform` から共通して利用する。

各ボタンのアクティブ表示（`pill_button` の `active` 引数）は、画面上にそのペインまたはパネルが表示されているかどうかと一致させる。

| セレクタ | ラベル | アクティブ条件 |
| --- | --- | --- |
| `mode-wf` | `Waveform` | `matches!(mode, CenterPaneMode::Waveform2D \| CenterPaneMode::Split)` |
| `mode-ne` | `Node Editor` | `matches!(mode, CenterPaneMode::NodeEditor \| CenterPaneMode::Split)` |
| `toggle-eq-panel` | `EQ` | `self.show_eq_panel` |
| `mode-split` | `Split` | `mode == CenterPaneMode::Split` |

センターペインが空の空白状態になることを防ぐため、`Waveform` と `Node Editor` の少なくとも一方を表示し続ける最低 1 ペイン維持の規則を置いたうえで、各ボタンのクリック遷移を次のとおり定める。

| 現在の `CenterPaneMode` | `Waveform`（`mode-wf`）クリック後 | `Node Editor`（`mode-ne`）クリック後 | `Split`（`mode-split`）クリック後 |
| --- | --- | --- | --- |
| `Waveform2D` | `Waveform2D`（維持） | `Split`（Node Editor をオン） | `Split` |
| `NodeEditor` | `Split`（Waveform をオン） | `NodeEditor`（維持） | `Split` |
| `Split` | `NodeEditor`（Waveform をオフ） | `Waveform2D`（Node Editor をオフ） | `Split`（維持） |

クリック時の処理では、`Node Editor` または `Split` がオンになって `NodeEditor` または `Split` へ遷移するときに `this.ensure_graph_initialized()` を呼ぶ。
また、`CenterPaneMode` が変化したとき、および `EQ`（`toggle-eq-panel`）で `self.show_eq_panel` を反転したときは、`this.persist_ui_layout()`（[ADR 0094](0094-persist-and-restore-ui-state.md)）で永続化し、`cx.notify()` で再描画する。
遷移前後で `CenterPaneMode` が変わらない場合（`Waveform2D` で `mode-wf`、`NodeEditor` で `mode-ne`、`Split` で `mode-split` をクリックした場合）は、no-op として `persist_ui_layout()` を呼ばない。

### 3. 既存結合テストの更新

[crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs](../../crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs) および [crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs](../../crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs) のうち、`Split` 状態から `mode-ne` をクリックして `NodeEditor` へ、`NodeEditor` 状態から `mode-wf` をクリックして `Waveform2D` へ切り替える手順を、新しいトグル遷移規則に沿ったクリック手順（例：`Split` から `mode-wf` をクリックして `NodeEditor` へ遷移し、さらに `mode-wf` と `mode-ne` で `Waveform2D` へ戻す、または状態に応じたトグル操作）へ更新する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- `CenterPaneMode` への「両方オフ（空白ペイン）」バリアントの追加および `config.toml` スキーマの変更。
- `Waveform` と `Node Editor` を切り替える新しいキーボードショートカットの追加。
- `EQ` パネルを独立ウィンドウへ切り離す機能や、センターペイン内部の分割比率（`split_ratio`）計算ロジックの変更。

## 型とデータ構造

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `CenterPaneMode` に次の純粋メソッドを追加する。

```rust
impl CenterPaneMode {
    pub fn is_waveform_visible(self) -> bool {
        matches!(self, Self::Waveform2D | Self::Split)
    }

    pub fn is_node_editor_visible(self) -> bool {
        matches!(self, Self::NodeEditor | Self::Split)
    }

    pub fn toggle_waveform(self) -> Self {
        match self {
            Self::Waveform2D => Self::Waveform2D,
            Self::NodeEditor => Self::Split,
            Self::Split => Self::NodeEditor,
        }
    }

    pub fn toggle_node_editor(self) -> Self {
        match self {
            Self::Waveform2D => Self::Split,
            Self::NodeEditor => Self::NodeEditor,
            Self::Split => Self::Waveform2D,
        }
    }
}
```

## 不変条件

- `I1`: `center-toolbar` 内のボタンは左から `mode-wf`、`mode-ne`、`toggle-eq-panel`、`mode-split` の順に描画され、どの表示幅でも `Split` ボタンが論理順序および折り返し前の水平配置で一番右に位置する。
- `I2`: 任意の `CenterPaneMode` に対して、`mode-wf` のアクティブ状態は `is_waveform_visible()` と、`mode-ne` のアクティブ状態は `is_node_editor_visible()` と、`mode-split` のアクティブ状態は `mode == CenterPaneMode::Split` と、`toggle-eq-panel` のアクティブ状態は `self.show_eq_panel` と常に一致する。
- `I3`: `mode-wf`、`mode-ne`、`mode-split` のどのクリック操作でも、`CenterPaneMode` は `Waveform2D`、`NodeEditor`、`Split` のいずれかを保って両方非表示にならず、単一表示（`Waveform2D` または `NodeEditor`）で対応するボタンを再度クリックしたときおよび `Split` で `mode-split` をクリックしたときは状態が不変かつ `persist_ui_layout()` を呼び出さない。
- `I4`: `mode-wf`、`mode-ne`、`mode-split`、または `toggle-eq-panel` のクリックによって状態が変化したときは、必ず `persist_ui_layout()` が呼ばれて `GuiEngineBridge` へ保存が予約される。

境界の入力に対する期待動作を次の表に示す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Waveform2D` 状態で `mode-wf` をクリック | `Waveform2D` を維持し、`mode-wf` のみ点灯、永続化保存は増えない | I2, I3 |
| `Waveform2D` 状態で `mode-ne` をクリック | `Split` へ遷移し、`mode-wf`、`mode-ne`、`mode-split` の 3 つが点灯、`persist_ui_layout()` が呼ばれる | I2, I3, I4 |
| `NodeEditor` 状態で `mode-wf` をクリック | `Split` へ遷移し、`mode-wf`、`mode-ne`、`mode-split` の 3 つが点灯、`persist_ui_layout()` が呼ばれる | I2, I3, I4 |
| `NodeEditor` 状態で `mode-ne` をクリック | `NodeEditor` を維持し、`mode-ne` のみ点灯、永続化保存は増えない | I2, I3 |
| `Split` 状態で `mode-wf` をクリック | `NodeEditor` へ遷移し、`mode-ne` のみ点灯、`mode-wf` と `mode-split` は消灯、`persist_ui_layout()` が呼ばれる | I2, I3, I4 |
| `Split` 状態で `mode-ne` をクリック | `Waveform2D` へ遷移し、`mode-wf` のみ点灯、`mode-ne` と `mode-split` は消灯、`persist_ui_layout()` が呼ばれる | I2, I3, I4 |
| `Split` 状態で `mode-split` をクリック | `Split` を維持し、永続化保存は増えない | I2, I3 |
| 任意の状態で `toggle-eq-panel` をクリック | `CenterPaneMode` を変えずに `show_eq_panel` が反転し、`persist_ui_layout()` が呼ばれる | I2, I4 |
| `center-toolbar` の通常幅（単一行）レイアウト境界計測 | `mode-wf.left < mode-ne.left < toggle-eq-panel.left < mode-split.left` が成り立つ | I1 |

## 受けいれ条件

- `A1`: `center-toolbar` に `Waveform`、`Node Editor`、`EQ`、`Split` の順でボタンが配置され、狭幅折り返し時を含めて `Split` が末尾（通常幅では一番右）に置かれる。
- `A2`: `Split` モード時に `Waveform`、`Node Editor`、`Split` の 3 ボタンが同時にアクティブ表示となり、`Waveform` と `Node Editor` のクリックでそれぞれ反対側の表示を保ったままオンとオフを切り替えられ、最低 1 ペインが維持される。
- `A3`: すべての遷移結果が [ADR 0094](0094-persist-and-restore-ui-state.md) の `persist_ui_layout()` により保存および復元され、`cargo test -p voxid` と `cargo test -p voxid-gui` がすべてパスする。

## テスト設計

単体テストおよび GUI 結合テストを実装に先立って追加し、既存の関連テストを更新する。

- `crates/voxid/tests/adr0102_center_pane_toggle.rs` に `adr0102_i2_i3_center_pane_mode_toggle_invariants` を追加し、`CenterPaneMode` の全 3 状態に対する `toggle_waveform`、`toggle_node_editor`、`is_waveform_visible`、`is_node_editor_visible` の全組み合わせを検証する（`I2`, `I3`）。
- `crates/voxid-gui/tests/adr0102_center_pane_toolbar.rs` に `adr0102_i1_i2_i3_i4_a1_a2_a3_toolbar_order_toggle_and_persist` を追加し、`#[gpui::test]` 上で `mode-wf`、`mode-ne`、`toggle-eq-panel`、`mode-split` の水平座標順、`Split` 状態でのアクティブ状態（`pill_button` の背景色または塗り状態）、各クリック遷移表の全経路、no-op 時に保存回数が増えないこと、および遷移後の `persist_ui_layout()` による保存を検証する（`I1`, `I2`, `I3`, `I4`, `A1`, `A2`, `A3`）。
- `crates/voxid-gui/tests/adr0071_enabled_only_waveform_toolbar.rs` と `crates/voxid-gui/tests/adr0082_top_bar_and_waveform_buffer_layout.rs` のモード切り替えクリック手順を新トグル規則に合わせて更新し、全スイートがパスすることを確かめる（`A3`）。

手作業での確認手順として、`voxid-gui` を起動し、センターペイン上部のボタンが左から `Waveform`、`Node Editor`、`EQ`、`Split` の順に並んでいること、`Split` を押すと `Waveform`、`Node Editor`、`Split` の 3 つが点灯すること、`Split` 中に `Waveform` を押すと `Node Editor` のみになり、`Node Editor` 中に `Waveform` を押すと再び `Split` になること、およびアプリ再起動後に最後のモードが復元されることを確認する。

## トレードオフ

`Waveform` または `Node Editor` を単一表示中に同じボタンをもう一度押したときの挙動として、もう一方のペインへ切り替える案と、現状を維持する（no-op）案を比較した。
たとえば `Waveform2D` 中に `Waveform` を押して `NodeEditor` へ切り替えると、「`Waveform` ボタンをオフにしたのに勝手に `Node Editor` が開く」という予測しにくい挙動になり、誤操作で再クリックしたときも画面全体が入れ替わってしまう。
そのため、単一表示中の再クリックは最低 1 ペイン維持の原則のもとで現状維持とし、別のペインへ移りたい場合は他方のボタンでオンにしてから元をオフにするか、明示的に切り替える設計を選んだ。

また、`Split` ボタンをすでに `Split` 状態のときに再度押したときの挙動として、「直前の単一モードへ戻す」案と「`Split` を維持する」案を比較した。
直前の単一モードを記憶して戻す設計は、「両方開いている状態から片方を閉じる」操作の意図が `Waveform` と `Node Editor` のどちらを閉じたいのかを `Split` ボタンだけでは表現できず、UI 上に表現されない隠れた履歴状態（直前モード）を増やす。
すでに `Waveform` と `Node Editor` の各ボタンが明示的なオンとオフのトグルになったため、片方を閉じたい場合は閉じたい側のボタンを押す方が直感的であり、`Split` ボタンは「全表示モードへ入る（すでに `Split` なら維持）」という単純な責務に留めた。

## 参考文献

- [ADR 0011: ノードエディタおよび編集可能オーディオグラフの設計](0011-node-editor-audio-graph.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0071: Enabled Only トグルの波形ペイン上部への移動と波形スコープ統合](0071-move-enabled-only-toggle-above-waveform.md)
- [ADR 0082: トップバーの Buf 切替の波形ツールバー移動と左寄せ配置への整理](0082-top-bar-buf-and-show-voice-layout.md)
- [ADR 0094: UI レイアウトと表示状態の永続化および復元](0094-persist-and-restore-ui-state.md)
