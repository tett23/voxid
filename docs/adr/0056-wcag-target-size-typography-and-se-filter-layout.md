# ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理

Status: accepted-pending

## 文脈

voxid の GUI（`voxid-gui`）は GPUI で構築されており、トグルボタン、アイコンボタン、ノードカードのスイッチ、および SE パッドなどの操作部品を高密度に配置している。しかし現状では、上下パディングが極端に小さいボタンや `text_xs()` を用いた微小なテキストが多く、操作性と可読性が低い。

WCAG 2.2 の達成基準 2.5.8（Target Size (Minimum)）は、ポインタ入力のターゲット領域に対して最小 `24×24` CSS px を求める。現状の `small_toggle` や `small_icon_toggle` は最小サイズの制約を持たないため高さが `18` px 未満になりやすく、マウスやトラックパッドでの誤操作を招く。加えて、`TEXT_MUTED` の輝度やボタン間の余白も、長時間の音声編集作業における視認性を下げる要因になっている。

さらに、画面下部の BGM・SE デッキでは、キュー絞り込みタブと `Filter SE` 検索ボックス（`se-search-box`）およびページ送り操作が一つの横並び行に詰め込まれている。そのため、ウィンドウ幅が狭い環境やキュー数が多い状態では横幅不足により要素が押し潰され、検索ボックスの段崩れや操作不能が発生する。

そのため本 ADR では、WCAG 2.2 基準に基づくインタラクティブ部品の最小ターゲットサイズおよびテキスト可読性・コントラスト比の引き上げと、下部 SE パネルにおけるキュー絞り込み・検索領域の 2 領域分割レイアウトを定める。

## 調査した事項

`main` ブランチ（`2d1a0e5`）の `crates/voxid-gui/src/` を調査し、以下の事実を確認した。

- `small_toggle`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8511-L8529)）は `.px(px(5.0))`、`.py(px(1.0))`、`.border_1()`、`.text_xs()` で構築されており、最小幅・最小高さの制約を持たないため高さが `18` px 未満となる。
- `small_icon_toggle`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8442-L8457)）は `.px_1()`、`.py(px(3.0))` の中に `10.0×10.0` px のアイコン（[render_close_icon](../../crates/voxid-gui/src/app.rs#L8459-L8481) など）を配置しており、最小サイズ制約がないため幅・高さともに `24` px を下回る。
- `pill_button`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8424-L8440)）は `.px_2()`、`.py_1()`、`.border_1()`、`.text_xs()` で描画され、最小幅・最小高さの制約を持たない。
- `render_bottom_bgm_se_deck`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L7590-L7873)）の `queue_header`（[app.rs](../../crates/voxid-gui/src/app.rs#L7710-L7825)）は、`SE Queues` 見出し、`All` ボタン、各キューの選択・`Clear` ボタン群、`compact_mode` 時の `se-search-box`（[app.rs](../../crates/voxid-gui/src/app.rs#L7779)）とページ送り（`<` / `>`）、および `Expand`/`Collapse` ボタンを単一の `flex().items_center().justify_between()` 行へ並べており、折り返し指定や検索ボックスの固定最小幅を持たない。
- `TEXT_MUTED`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L104)）は `0x8b93a7` に定義されており、`BG_CARD`（`0x20242e`）に対する相対輝度比は約 `5.05:1`、`BG_PANEL`（`0x181b22`）に対しては約 `5.60:1`、`BG_WINDOW`（`0x111318`）に対しては約 `6.04:1` である。
- ノードエディタのノードカード `ON`/`BYP` ボタン（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1125-L1143)）およびインスペクタの `EN`/`BYP` ボタン（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1459-L1465)）は `small_toggle` を共用し、ツールバーやコンテキストメニューのボタン（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L542-L629)）は `pill_button` を共用している。

## 実装すること

### 1. インタラクティブボタンの最小ターゲットサイズ引き上げ

すべてのインタラクティブボタン部品（`small_toggle`、`small_icon_toggle`、`pill_button`、SE パッド、およびノードカードの `ON`/`BYP` トグル等）に最小クリック領域として `min_h(px(24.0))` と `min_w(px(24.0))` を適用する。各部品は `flex().items_center().justify_center()` を備え、ラベルやアイコンを中央に揃える。

横長のトグル・ボタンでは最低高さ `24.0` px 以上を保証し、主要操作ボタン（ツールバーの実行・削除・保存・モーダル確定など、`pill_button` 相当の主要アクション）では最小高さ `28.0` px 以上（`min_h(px(28.0))`）を設定する。あわせて `small_toggle` のパディングを `px(px(8.0))`・`py(px(3.0))` 以上へ引き上げ、`small_icon_toggle` には `flex_shrink_0()` を付与して狭幅時の縮小を防ぐ。

### 2. タイポグラフィ・余白・コントラストの改善

ボタンおよび主要ラベルでの過度な `text_xs()` 多用を見直し、操作ラベル・入力フィールド・本文テキストの標準サイズを `text_sm()`（14 px 相当）へ引き上げる。密度制約上 `text_xs()` を残す補助表示についても、隣接要素との余白（`gap_2` 以上）を確保して視認性を損なわないようにする。

`TEXT_MUTED` の色定数を現在の `0x8b93a7` からより高輝度な値（例: `0xa0a8bc`、対 `BG_CARD` で約 `6.52:1`、対 `BG_PANEL` で約 `7.24:1`、対 `BG_WINDOW` で約 `7.81:1`）へ引き上げる。これにより、すべての通常テキストおよび補助ラベルが WCAG 2.2 AA 基準（コントラスト比 `4.5:1` 以上）を余裕をもって満たす。

### 3. 下部 SE パネルの `Filter SE` 段崩れ修正

`render_bottom_bgm_se_deck` の SE ヘッダ領域を、役割の異なる 2 つの領域へ明確に整理する。

1. **左領域（キュー絞り込み）**: `SE Queues` 見出し、`All` ボタン、および各キューの選択・`Clear` ボタン群を `flex_1()`・`min_w_0()`・`flex_wrap()` を持つコンテナに配置し、キュー数が多い場合や狭幅時に自然に折り返すようにする。
2. **右領域（検索・ページ操作・折りたたみ）**: `flex_shrink_0()` を持つ独立したコンテナとし、`se-search-box` に固定最小幅（`min_w(px(160.0))`）と `flex_shrink_0()` を設定する。その横に検索クリアボタン、ページ送り（`<` / `>`）、および `Expand`/`Collapse` ボタンを配置する。

ウィンドウ幅が極端に狭い場合は、左領域と右領域を 2 段構成（上段: キュー絞り込み、下段: 検索・ページ操作）として配置し、`se-search-box` が押し潰されたりキュータブと重なったりする段崩れを防ぐ。

## 実装しないこと

- WCAG 2.2 AAA 基準のターゲットサイズ（`44×44` CSS px）への全面拡大（音声制作画面としての情報密度と一覧性を維持するため、最小 `24×24` px・主要操作 `28` px 以上を基準とする）。
- ライトテーマの新規導入（既存のダークテーマ配色のコントラスト改善に留める）。
- BGM・SE の音声再生およびキュー制御ロジックの変更。

## 不変条件

- `I1`: `small_toggle`、`small_icon_toggle`、`pill_button`、SE パッド、およびノードカード `ON`/`BYP` を含むすべてのインタラクティブボタンは、最小幅 `24.0` px 以上・最小高さ `24.0` px 以上（主要操作ボタンは最小高さ `28.0` px 以上）を持ち、かつ `TEXT_MUTED` と各背景色（`BG_WINDOW`、`BG_PANEL`、`BG_CARD`）の相対輝度コントラスト比は `4.5:1` 以上である。
- `I2`: `render_bottom_bgm_se_deck` の SE ヘッダ領域は、左側のキュー絞り込み領域（折り返し可能）と右側の検索・操作領域（`se-search-box` に `min_w >= 160.0` px および `flex_shrink_0` を適用）の 2 領域へ分離され、任意のウィンドウ幅において `se-search-box` の幅が `160.0` px を下回らず隣接要素と重ならない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空（SE ボタン 0 件、キュー 0 件） | 各共通ボタン部品は最小サイズ `24.0×24.0` px 以上とコントラスト比 `4.5:1` 以上を満たす | I1 |
| 単一アイコンボタン（`small_icon_toggle`、10×10 px アイコン） | 最小幅 `24.0` px・最小高さ `24.0` px のクリック領域を持つ | I1 |
| 主要操作ボタン（`pill_button` ベースの主要アクション） | 最小高さ `28.0` px 以上を確保する | I1 |
| キュー 1 件・通常幅（1280 px） | キュー絞り込み領域と `se-search-box`（幅 `160.0` px 以上）が重ならず 2 領域に収まる | I2 |
| 多数キュー（8 件以上）または狭幅（800 px 未満） | キュータブ群が折り返すか別段へ分かれ、`se-search-box` は `160.0` px 以上の幅を保ち段崩れしない | I2 |

## 受けいれ条件

- `A1`: `small_toggle`、`small_icon_toggle`、`pill_button` および主要操作ボタンのレイアウト仕様定数・ヘルパーが最小幅 `24.0` px・最小高さ `24.0` px（主要操作 `28.0` px）を満たすことを単体テストで確認できる。
- `A2`: `TEXT_MUTED` と `BG_WINDOW`・`BG_PANEL`・`BG_CARD` 間の WCAG コントラスト比がすべて `4.5:1` 以上であることを単体テストで確認できる。
- `A3`: SE ヘッダのレイアウト定数および 2 領域分割が狭幅・多数キューでも `se-search-box` の最小幅 `160.0` px を維持することをテストと GUI 実機確認で検証できる。

## テスト設計

UI スタイル定数（ボタン最小サイズ定数、`TEXT_MUTED` の WCAG コントラスト比計算、SE 検索ボックス最小幅定数）を純粋関数・定数として切り出し、`crates/voxid-gui/src/app.rs` の `#[cfg(test)]` モジュールに `adr0056_i1_...`、`adr0056_i2_...`、`adr0056_a1_...`、`adr0056_a2_...` の形式で単体テストを追加する。

実機 GUI での手動確認（`A3`）では、ウィンドウ幅を `800` px 未満まで縮小した状態とキューを複数登録した状態で、SE パネルのキュータブと `Filter SE` が重ならず段崩れしないこと、ならびに各アイコンボタン・ノードカード `ON`/`BYP` が容易にクリックできることを目視で確認する。

## トレードオフ

ボタンの最小高さ引き上げと文字サイズ拡大により、同じウィンドウ面積に同時に表示できる要素数はわずかに減少する。しかし、誤クリックの防止と WCAG 2.2 準拠によるアクセシビリティ向上の効果が大きく、SE パッドの一覧性は既存のページングおよび折り返し表示で十分に補える。

## 参考文献

- W3C WCAG 2.2 Understanding Success Criterion 2.5.8: Target Size (Minimum)
- W3C WCAG 2.2 Understanding Success Criterion 1.4.3: Contrast (Minimum)
