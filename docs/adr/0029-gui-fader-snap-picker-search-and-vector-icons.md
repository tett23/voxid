# ADR 0029: GUI フェーダースナップ、ピッカー検索・閉じる操作、およびベクターアイコン化

Status: accepted-pending

## 文脈

[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) に基づく GPUI シェルのミキサーおよび I/O ピッカーには、日々の操作性に関する 3 つの課題があった。ボリュームバーのドラッグ時に `0.0 dB`（ユニティゲイン）へ合わせにくく、計算誤差により `-0.0 dB` と表示される場合があったこと、I/O ピッカー（`+ Input` / `+ Output` / `Monitor Out:`）がリスト長大化時にスクロール・絞り込みできずパネル外クリックや `Esc` で閉じにくかったこと、および閉じる・折りたたみボタンが ASCII 文字（`"x"` / `"v"` / `">"`）で描画されていたことである。

本 ADR は、これらの課題を解消するために [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に先行実装された GUI UX 改善（0.0 dB スナップ、ピッカーの検索・閉じる操作・スクロール対応、および `gpui::canvas` によるベクターアイコン描画）の設計と不変条件を事後記録として確定する。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs)（21〜23 行目）は `MIN_GAIN_DB = -60.0`、`MAX_GAIN_DB = 12.0` を定義している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `gain_db_from_bar_x`（5769〜5781 行目）は、バー上の相対座標 `x_rel` と幅 `width` から `raw` 値を算出し、`raw.abs() <= 1.5` のとき `0.0` へスナップし、それ以外は `0.5 dB` 刻みに丸めた上で `if snapped == 0.0 { 0.0 } else { snapped }` により `-0.0` の符号ビットを除去している。また同ファイル末尾のユニットテスト `gain_bar_mapping_roundtrips_endpoints_and_unity`（6350〜6362 行目）で端点・`0.0`・`-1.0 dB` 付近のスナップと `!snapped.is_sign_negative()` を検証している。
- 同ファイルの `render_picker_panel`（3168〜3615 行目）は、`+ Input`（`PickerKind::InputSource`）、`+ Output`（`PickerKind::OutputTarget`）、および `Monitor Out:`（`PickerKind::MonitorDevice`）の 3 種のピッカーを描画し、上部に固定のインクリメンタル検索バー `picker-search-bar`（3176〜3222 行目）、その下に `max_h(px(260.0)).overflow_y_scroll()` を持つ `picker-scroll-list`（3224〜3230 行目）を配置している。パネルコンテナ `picker-panel-container`（3576〜3588 行目）は左クリックで `cx.stop_propagation()` を呼び、ルート要素（5008〜5024 行目）はパネル外クリックおよび `escape` キーで `active_picker = None` と `picker_search_query.clear()` を実行する。また `handle_picker_key_down`（761〜791 行目）は `escape`・`backspace`・`space`・印字可能文字を処理する。
- 同ファイルの `small_icon_toggle`（5634〜5649 行目）、`render_close_icon`（5651〜5673 行目）、および `render_chevron_icon`（5675〜5701 行目）は、`gpui::canvas` と `gpui::PathBuilder::stroke(px(1.5))` を用いて閉じる（×）と折りたたみ（`collapsed` に応じた右向き・下向きシェブロン）のベクターアイコンを描画している。一方、`ON`、`S`、`MON`、`Play`、`Stop`、`Trigger` などの単語ラベルを持つボタンは引き続きテキスト表記を維持している。

## 実装すること

以下の 3 点を [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の標準振る舞いとして規定する。

### 1. ボリュームバーの `0.0 dB` スナップと `-0.0 dB` 抑止

`gain_db_from_bar_x(x_rel, width)` は、`width <= 1.0` または非有限入力に対して `0.0` を返す。有効な入力に対しては `[MIN_GAIN_DB, MAX_GAIN_DB]`（`-60.0..=12.0` dB）に線形写像した値 `raw` の絶対値が `1.5 dB` 以下（`±1.5 dB`）であれば正の `0.0` にスナップする。スナップ範囲外は `0.5 dB` 単位に丸め、値が `0.0` と等しい場合も負のゼロ（`-0.0`）を返さず正の `0.0` を返すことで、UI 上の `-0.0 dB` 表示を防ぐ。

### 2. I/O ピッカーの検索・スクロールおよび閉じる操作

`+ Input`、`+ Output`、`Monitor Out:` の各ピッカーパネルは、上部に固定の検索バー（`picker-search-bar`）と `picker-close` ボタンを持ち、その下に `max_h(px(260.0))`・縦スクロール可能（`overflow_y_scroll()`）な候補リスト（`picker-scroll-list`）を配置する。検索クエリ `picker_search_query` は前後の空白を除去して小文字化し、候補ラベルの部分一致（空クエリ時は全件表示）でリストを絞り込む。

ピッカー開錠中はパネル本体および検索バーの左クリックでイベント伝播を止め（`cx.stop_propagation()`）、パネル外クリックまたは `escape` キー押下で `active_picker` を閉じて `picker_search_query` をクリアする。

### 3. 記号テキストの `gpui::canvas` ベクターアイコン化

従来の `"x"`、`"v"`、`">"` といった記号テキストによるボタン表示を廃止し、`render_close_icon` および `render_chevron_icon` が `gpui::canvas` と `gpui::PathBuilder::stroke(px(1.5))` で描画するベクターアイコンを `small_icon_toggle` へ渡す。ただし、`ON`、`S`、`MON`、`Play`、`Stop`、`Trigger` のように意味を単語・略語で示す操作ラベルはベクターアイコンへ置き換えずテキストのまま維持する。

## 実装しないこと

- 外部 SVG ローダーや追加のアイコンフォントクレートの導入。
- `ON`、`S`、`MON`、`Play`、`Stop`、`Trigger` などの単語ラベルのアイコン化。
- ピッカー検索へのあいまい検索（fuzzy matching）や正規表現の導入（大文字小文字を区別しない部分一致に限定する）。

## 型とデータ構造

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) における主要な関数・状態フィールドの構成は次のとおりである。

```rust
// VoxidGuiApp のピッカー関連状態
pub active_picker: Option<PickerKind>,
pub picker_search_query: String,
pub picker_focus: gpui::FocusHandle,

// ベクターアイコンおよびスナップ変換関数
pub(crate) fn small_icon_toggle(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    active: bool,
) -> gpui::Stateful<gpui::Div>;

pub(crate) fn render_close_icon(color: u32) -> impl IntoElement;
pub(crate) fn render_chevron_icon(collapsed: bool, color: u32) -> impl IntoElement;
fn gain_db_from_bar_x(x_rel: f32, width: f32) -> f32;
```

## 不変条件

- `I1`: `gain_db_from_bar_x(x_rel, width)` は任意の入力に対して `[MIN_GAIN_DB, MAX_GAIN_DB]` 内の有限値を返し、`|raw| <= 1.5` のときかつ結果が `0.0` に等しいときは必ず `!result.is_sign_negative()`（正の `0.0`）を返す。
- `I2`: `active_picker` が `Some(_)` の状態でパネル外（ルート要素）を左クリックするか `escape` キーを押下すると、`active_picker` は `None` になり `picker_search_query` は空文字列になる。
- `I3`: `render_close_icon` および `render_chevron_icon` は `gpui::canvas` を用いてベクターパスを描画し、`small_icon_toggle` を経由する閉じる・折りたたみ操作から `"x"` / `"v"` / `">"` のテキスト要素を排除する一方、`ON`・`S`・`MON`・`Play`・`Stop`・`Trigger` の単語ラベルはテキストとして保持される。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `x_rel` が `-1.0 dB` 相当（`width = 120.0`） | `0.0` を返し、`!result.is_sign_negative()` が成り立つ | `I1` |
| `x_rel = 0.0` または `width <= 1.0` または `NaN` | `x_rel = 0.0, width = 120.0` で `MIN_GAIN_DB`、無効幅・`NaN` で `0.0` を返す | `I1` |
| `active_picker = Some(...)`, `picker_search_query = "mic"` でパネル外クリックまたは `escape` | `active_picker == None` かつ `picker_search_query.is_empty()` | `I2` |
| `picker_search_query = "  USB "` かつ候補 `"USB Mic (48000 Hz)"` | トリム・小文字化後の部分一致で候補が残り、リストが `max_h(260px)` でスクロール表示される | `I2` |
| `collapsed = true` / `false` のシェブロンと閉じるアイコン | `gpui::canvas` で右向き/下向きシェブロンおよび × パスを描画し、単語ラベルは維持される | `I3` |

## 受けいれ条件

- `A1`: `cargo test -p voxid-gui` において `gain_bar_mapping_roundtrips_endpoints_and_unity` を含むユニットテストが通り、`±1.5 dB` 以内のスナップと `-0.0` 非発生が検証される。
- `A2`: `+ Input`、`+ Output`、`Monitor Out:` の各ピッカーで上部固定の検索バーによるリアルタイム絞り込み、最大高さ `260px` の縦スクロール、およびパネル外クリック・`Esc` キーによるクローズと検索語リセットが動作する。
- `A3`: 閉じるボタンと折りたたみボタンが `render_close_icon` / `render_chevron_icon` によるベクターアイコンで描画され、`ON`・`S`・`MON`・`Play`・`Stop`・`Trigger` の単語ラベルが維持される。

## テスト設計

- `gain_bar_mapping_roundtrips_endpoints_and_unity`（既存ユニットテスト、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6350-L6362)）により、`MIN_GAIN_DB`・`MAX_GAIN_DB`・`0.0`・`-1.0 dB` 付近のスナップと `!snapped.is_sign_negative()` を検証する（`I1`, `A1`）。
- 手動または GUI 結合確認として、ピッカーを開いて検索語入力→候補絞り込み・スクロール→パネル外クリックおよび `Esc` キーで閉じる手順を実施し、`active_picker` と検索語がリセットされることを確認する（`I2`, `A2`）。
- 目視および `rg` 検査として、閉じる・折りたたみ操作が `render_close_icon` / `render_chevron_icon` を使用し、単語ラベル（`ON`, `S`, `MON`, `Play`, `Stop`, `Trigger`）が維持されていることを確認する（`I3`, `A3`）。

## トレードオフ

`0.0 dB` 付近のデッドゾーンを `±1.5 dB` としたことで、ユニティゲインへの復帰は容易になる一方、`-1.5 dB` から `+1.5 dB` の間の微小な手動ゲイン設定はボリュームバーのドラッグでは指定できない。微調整が必要な場合はテキスト入力や将来の数値編集機能で補う前提とする。

ピッカーの検索を単純な部分一致（`contains`）とし、アイコンを外部アセットではなく `gpui::canvas` の `PathBuilder` で直接描画することで、依存クレートの増加や Native / WASM 間のアセット読み込み差異を回避している。

## 参考文献

- [ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
