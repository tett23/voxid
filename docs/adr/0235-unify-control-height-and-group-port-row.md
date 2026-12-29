# ADR 0235: 操作できるコントロールの高さを一つの値からそろえ、グループのポートをヘッダーの下に置く

Status: superseded-pending {"changes":[{"part":"実装すること / 4. (枠を伸ばす量を 66 × zoom と比べる規則)、5. (ノードの線の端 42 × zoom)、境界の入力 (zoom 0.5、text_scale 2.0 の伸ばす量 32 px)、トレードオフ (文字の倍率 2.0 で枠が 59 px 伸びること、画面でのカードの位置を保つ優先)","by":["docs/adr/0239-scale-node-positions-with-text-size.md"],"kind":"replace"},{"part":"実装することのグループ枠の上方拡張とポートの通常表示（簡略表示を使う縮小時）","by":["docs/adr/0273-keep-node-editor-cards-disjoint-when-zoomed-out.md"],"kind":"replace"}],"depends":["docs/adr/0047-prominent-foley-rec-button-and-recorded-category.md","docs/adr/0098-node-editor-drag-move-group.md","docs/adr/0181-gui-view-switch-cpu-optimization.md","docs/adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md","docs/adr/0206-node-editor-context-menu-flip-and-dynamic-height.md","docs/adr/0231-node-frame-on-state-and-meter-label-clipping.md"]}

## 文脈

指示者が、画面の 3 つの問題を報告した。

1. 左サイドバーの `×` ボタンが、同じ行の `S`、`D`、`Play` より小さい。
2. ノードエディタのグループの枠で、`out` のポートが上の `Ungroup` ボタンに重なる。
3. 波形エディタ（Foley Editor）で、`<` と `>` のボタンと、`0.000` などの数値の入力欄が、隣の `Zoom +` や `-100ms` より低い。

指示者は、1 と 3 について「UIのコントロール系はサイズそろえて」と決めた。

3 つとも、大きさと位置を部品ごとに決め、隣の部品の実際の高さを見ていないことから起きている。
本 ADR は、操作できるコントロールの高さを一つの値から決め、グループのポートの位置を直す。
音声の処理と設定の形式は変えない。

## 調査した事項

`origin/main` のコミット `8dbbdf2` のソースコードを読み、報告の画像の画素を測った。
ビルドと実機での計測はしていない。
行番号は `crates/voxid-gui/src/` の下のファイルのものである。

### 1. コントロールの高さは 23 px から 35 px まで分かれている

高さが分かれる原因は、どの部品も「文字の行、余白、枠線の和」で高さが決まり、文字の大きさと余白を部品ごとに選んでいることである。
GPUI 0.3.0 の行の高さの既定は文字の 1.618 倍を丸めた値なので（`gpui-0.3.0/src/style.rs:494`、`:554-556`）、14 px の文字の行は 23 px、12 px の文字の行は 19 px になる。

画面のコード（`app/` の下、テストを除く）が部品を呼ぶ箇所と、倍率 1.0 での高さは次の表のとおりである。
高さは、ソースの値から計算した。

| 部品 | 定義（`ui/controls.rs`） | 高さ (px) | 呼び出し |
| --- | --- | --- | --- |
| `small_toggle`、`on_off_toggle` と `_scaled` | `:550` | 31 | 148 |
| `small_toggle_with_icon` | `:741` | 31 | 7 |
| `small_toggle_disabled` | `:839` | 23 | 9 |
| `small_icon_toggle`（中身は `icon_button`） | `:482` | 24 | 20 |
| `pill_button` と、`_scaled`、`_danger`、`_menu_item`、`_disabled`、`_with_icon`、`button` | `:397` | 33 | 245 |
| `pill_icon_button`（ほかにズームの操作 3 か所の中で使う） | `:797` | 28 | 2 |
| `route_column_toggle` | `:1121` | 27 | 4 |
| `overflow_menu_trigger`（メニューの見出し） | `:1266` | 29 | 7 |
| `add_node_palette_trigger`（メニューの見出し） | `:1365` | 29 | 1 |

`small_toggle_disabled` は、[root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) の下限の 24 px も満たしていない。
使えないときだけ低くなるので、デッキでは同じボタンの高さが状態によって変わる。

`pill_button` のうち 4 か所は、呼び出し側で高さと余白を上書きし、24 px か 25 px にしている（`app/views/node_editor/inspector.rs:1071`、`:1151`、`:1197`、`:1223`）。
`small_toggle_disabled` のうち 1 か所（1 行の SE パッド）も、呼び出し側で最小の高さを 24 px に上書きしている（`app/views/bgm_se.rs:1684`）。

部品のうち `collapsible_details_toggle`（`ui/controls.rs:1306`、29 px）は、`app/` から呼ばれておらず、UI パーツカタログだけで使うので、表に入れていない。

部品を通さず、`div` で直に作ったコントロールは 28 か所ある。

| コントロール | 場所（`app/views/` の下） | 高さ (px) | 数 |
| --- | --- | --- | --- |
| 波形エディタの始点と終点の入力欄 | `foley_editor.rs:875`、`:951` | 24 | 2 |
| EQ の周波数の値（押すと入力欄になる） | `eq.rs:873` | 24 | 1 |
| 診断の詳細の開閉 | `degraded_modal.rs:822` | 24 | 1 |
| アセットの取り込みの通知の `×` | `assets_sidebar.rs:248` | 24 | 1 |
| EQ の周波数の入力欄 | `eq.rs:847` | 25 | 1 |
| 音声の状態、グループの不一致 | `top_bar.rs:703`、`:785` | 25 | 2 |
| グループの名前の変更（ノードエディタ） | `node_editor/render.rs:196` | 25 | 1 |
| `CLIP`（押すと消える） | `waveform.rs:1750` | 27 | 1 |
| 検索欄（アセット、選択パネル） | `assets_sidebar.rs:136`、`:671` | 29 | 2 |
| アセットの名前とパスの入力欄 | `assets_sidebar.rs:293`、`:323` | 29 | 2 |
| 名前の変更（サイドバーとインスペクター、プロファイル） | `sidebar.rs:1244`、`right_pane.rs:145` | 29 | 2 |
| 設定の入力欄（録音先、アセット、OBS） | `settings.rs:612`、`:863`、`:1079`、`:1130`、`:1179`、`:1239`、`:1310`、`:1359`、`:1391`、`:1425` | 29 | 10 |
| 録音先のリンク | `top_bar.rs:577` | 29 | 1 |
| 録音の開始と停止 | `top_bar.rs:517` | 35 | 1 |

録音のボタンが高いのは、[root ADR 0047](0047-prominent-foley-rec-button-and-recorded-category.md) が「録音ボタン自体は `pill_button` より大きいクリック領域」を持つと決めたためである。

タブは専用の部品を持たず、`pill_button` か `small_toggle` で描かれている。
検索欄のうち SE の検索は `small_toggle_with_icon` である（`app/views/bgm_se.rs:1432`）。

数えた方法は、ソースの走査である。
`ui/controls.rs` の部品の呼び出しと、`on_click`、`on_mouse_down`、`on_key_down`、`on_drag`、`track_focus` を持つ `div()` を、括弧の対応をたどって拾い、後から変数に付けた `on_click` などは目で確かめた。

画像の実測は、計算と一致する。

| 画像 | 高いボタン (px) | 低いコントロール (px) |
| --- | --- | --- |
| 左サイドバーのグループの行 | `S` は 31 | `×` は 24 |
| 波形エディタ | `Zoom +`、`-100ms` は 31 | `<`、`0.000` は 24 |

右クリックのメニューの項目は `pill_button` の仲間なので、計算では 33 px である。
[root ADR 0206](0206-node-editor-context-menu-flip-and-dynamic-height.md) は実測の 30 px と書いており、計算と合わない。
原因は調べていない。

文字サイズの倍率を 2.0 にすると、差は広がる。
`small_toggle` は 53 px になるが、`small_icon_toggle` は 24 px のままである（計算）。

### 2. ポートの位置が、ヘッダーの実際の高さより上にある

原因は、ポートの上端が定数 `NODE_HEADER_HEIGHT`（30 px）から決まり、ヘッダーの実際の高さを見ていないことである。
ポートの上端は、枠線の内側から `(30 + 2) × zoom` である（`app/views/node_editor/render.rs:1017`、`:1033`）。
ヘッダーの高さは、`zoom` が 1.0 のとき、`Ungroup` の 33 px に上下の余白 4 px ずつを足した 41 px である。
`in` のポートも同じ高さにあるが、上にあるのは題名なので、ボタンとは重ならない。

報告の画像の座標では、`Ungroup` の下端が 40 px、`out` の上端が 35 px で、5 px 重なっている。
枠の幅は 241 px で、最小の幅 260 px の約 0.926 倍（1 / 1.08）なので、ホイールで 1 段縮小した画面である。

`zoom` を下げるか文字を大きくすると、重なりは増える。
`zoom` を下げると、ポートの上端は `zoom` に比例して上がるが、`Ungroup` は [root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) により 24 px より低くならない。
文字を大きくすると、`Ungroup` の下端は下がるが、ポートの上端は変わらない。

ポートを下げるだけでは、グループの先頭のカードに重なる。
枠の上端から先頭のカードまでは `GROUP_PAD_TOP` の 66 px である（`features/node_editor/mod.rs:119`）。
ヘッダーを 40 px（下の「実装すること」の高さ）、ポートを 29 px、枠線を 2 px とすると、縦に 71 px が要る。

### 3. エッジの線の端は、ポートの中心からずれている

エッジの線の端の高さは、ノードでもグループでも、上端から `(30 + 12) × zoom` である（`features/node_editor/geometry.rs:177-179`）。
この値も、ポートの実際の位置を見ていない。
[root ADR 0098](0098-node-editor-drag-move-group.md) は、ポートの高さを 24 px とみて、ポートを 32 px から 56 px、線の端をその中央付近の 42 px と決めた。
実際のポートは 29 px なので、この前提は今の画面と合わない。
報告の画像の座標では、線の中心は 42 px、`out` のポートの中心は 48.5 px である。

線の描画と当たり判定は、同じ値を使っている。
`GraphRenderCache` が線を一度だけ計算し（`geometry.rs:67-122`）、描画（`render.rs:578`）とクリックの判定（`:709`、`:746`）がそれを読む。
したがって、キャッシュの計算を直せば両方が直る。
ただし、キャッシュのキーは改訂番号、`zoom`、表示位置だけで（`geometry.rs:42-57`）、文字サイズの倍率を含まない。

グループに属さないノードでも、同じずれがあると計算できる。
パラメータの要約が無いノードでは、`zoom` が 1.0 のとき、ポートは上端から 45 px と 74 px の間にあり、線の端は 42 px にある。
画面では確かめていない。

## 実装すること

### 1. コントロールの高さを、一つの値から決める

操作できるコントロールの高さは、文字サイズの倍率 1.0 で 32 px とし、倍率に比例させる。
値は `ui/tokens.rs` の `CONTROL_HEIGHT_BASE_PX` だけに置く。
32 px は、今の `small_toggle` の 31 px と `pill_button` の 33 px の間で、`2rem` にあたる。

高さと上下の余白を付ける処理は、`ui/controls.rs` の関数 `apply_control_height` だけに置く。
「調査した事項」の 1 の表の部品と `collapsible_details_toggle` は、すべてこの関数を通し、部品ごとの高さと上下の余白を持たない。
`ScaledButtonMetrics` の `min_height_px` と `pad_y_px` も同じ値から求める。

高さは下限（`min_h`）として付ける。
1 行の文字は 32 px に収まる。
狭い画面で文字が折り返したときは、今と同じく縦に伸びる。

ノードエディタのカードとグループのヘッダーのボタンは、`zoom` にも比例させる。
比例させるのは `zoom` が 1.0 以下のときで、1.0 を超えても、今と同じく大きくしない。
縮小しても、24 px より低くしない。

### 2. 部品ごとに、次のとおり直す

- `icon_button` の左右の余白を、`small_toggle` と同じ 8 px にする。倍率 1.0 の大きさは幅 28 px、高さ 32 px になる。アイコンの大きさは変えない。直す範囲は、`×` に限らず `icon_button` を使うすべてのボタンである。
- `small_toggle_disabled` の文字の大きさと左右の余白を、`small_toggle` にそろえる。使えるときと使えないときで大きさが変わらないようにする。
- `pill_button` の高さと上下の余白を上書きしている 4 か所と、`small_toggle_disabled` の最小の高さを上書きしている 1 か所は、上書きをやめる。文字の大きさ、幅、左右の余白の上書きは残す。
- 部品を通さない 28 か所のうち、`asset-import-status-dismiss` は `icon_button` に替え、残りの 27 か所は `apply_control_height` を通す。`id`、`debug_selector`、色、文字の大きさは変えない。
- 選択パネルの検索欄の中の `×`（`picker-search-clear`）は、24 px のままにする。`small_icon_toggle` の呼び出し側で高さを上書きし、例外の一覧に置く。欄の余白を上下 3 px にし、24 px の `×` が 32 px の欄に収まるようにする。

録音のボタン（`recording-toggle`）も、ほかと同じ 32 px にする。
[root ADR 0047](0047-prominent-foley-rec-button-and-recorded-category.md) の「`pill_button` より大きいクリック領域」は、本 ADR で取り消す。
録音のボタンは、赤い枠と文字、録音中の赤い塗りつぶし、`REC` と `Stop (MM:SS)` の文字とアイコン、独立した置き場所で見分ける。
これらは 0047 のまま変えない。

右クリックのメニューの項目も 32 px になる。
メニューの高さの見積もりに使う `CONTEXT_MENU_ITEM_HEIGHT_PX`（30 px）は、`CONTROL_HEIGHT_BASE_PX` から求める。
見積もりは、グループのメニューで 278 px から 294 px に、エッジのメニューで 301 px から 303 px に変わる。

### 3. 高さをそろえないものを、例外の一覧に置く

次のものは、わざと違う大きさにする。
一覧は、`ui/controls.rs` の `CONTROL_HEIGHT_EXCEPTIONS` に、要素を指す文字列と理由の組で置く。
識別子は変数で渡されることがあるので、要素は `.id(` の引数のソースに含まれる文字列（`grp_name_id`、`asset-row-` など）で指す。
一覧に足すときは、本 ADR を変える新しい ADR を要する。

| 例外 | 高さ | 理由 |
| --- | --- | --- |
| ノードとグループのポートのチップ | 24 px 以上 | 縦に並べてカードの高さを抑える。線の端の位置と一緒に決める |
| 選択パネルの検索欄の中の `×`（`picker-search-clear`） | 24 px | 欄の高さの中に収める |
| スライダー、フェーダー、つまみ、ペインの仕切り | 24 px | 引いて動かす。見た目の線は細く、当たり判定だけを広げている |
| 2 行の SE パッド | 中身の高さ | 名前とキューの名前の 2 行を示すカードである |
| 説明の文が付くチェック欄（アンインストールの確認、初回の案内） | 中身の高さ | 文が折り返す |
| 一覧の行（グループ、チャンネル、アセット、プロファイル、波形エディタの EQ のバンド） | 中身の高さ | 行を選ぶための枠で、中にコントロールを並べる |
| 2 回押すと変えられる名前（一覧の行の中と、インスペクターの見出しの `insp-title-dev`、`insp-title-grp`） | 中身の高さ | 文字だけで、ボタンの形をしていない |
| キーの入力を受けるパネルの枠（`assets-panel-drop-target`、`picker-panel-container`） | 中身の高さ | 中の入力欄のために焦点を持つ枠で、押すものではない |
| 波形、EQ の曲線、方位のパッド、ノードエディタのキャンバス、カードと枠 | 中身の高さ | 図であり、引いて操作する |

状態を示すだけのラベル（`badge`、`status_badge`、倍率と時間の数値、メーター）と、ドロップ先の帯は、押すものではないので対象に入れない。
押せる `audio-status-label`、`group-sync-conflict-badge`、`CLIP` は、対象に入れる。

### 4. グループのポートを、ヘッダーの下の行に置く

ヘッダーの高さ、ポートの上端と高さ、線の端の高さを、純粋関数 `group_chrome_metrics(zoom, text_scale)` で決める。
ヘッダーの高さは、1 のコントロールの高さから求める。
グループのヘッダーとポートの描画は、この値を `h` と `top` に使う。
`in` と `out` は同じ高さに置く。

グループのヘッダーは折り返さず、1 行に収める。
幅が足りないときは、題名を縮めて省略記号で示す。
画像の文字の幅から計算すると、最も狭い `zoom` 0.5、文字の倍率 2.0 でも、`OFF` と `Ungroup` の幅の和は約 110 px で、使える幅の 120 px（選択中は 118 px）に収まる。
ノードのヘッダーの折り返しは変えない。

必要な高さが `66 × zoom` を超えるときは、超えた分だけ枠を上へ伸ばす。
伸ばす量は画面の座標で足し、ノードの位置、`compute_group_bounds`、`GROUP_PAD_TOP` は変えない。
保存した配置はそのまま使え、カードは動かない。
空のグループの枠も、同じ規則で伸ばす。
倍率がどちらも 1.0 のとき、枠は 5 px 上へ伸びる。

状態バッジ（`SEL`、`BYP`、`DROP OK`、`INCOMPATIBLE`）は、今と同じくヘッダーの下の中央に置く。
ポートの行の左右の端が `in` と `out`、中央がバッジになる。

### 5. 線の端を、同じ関数から決める

`GraphRenderCache::build` に文字サイズの倍率を渡し、グループの端の高さを `group_chrome_metrics` から取る。
グループの障害物の矩形も、伸ばした後の枠にそろえる。
枠の矩形は、描画とキャッシュの両方が `group_frame_rect_px` で求める。

`NodeGraphCacheKey` に文字サイズの倍率を足し、倍率を変えたときに線を計算し直す。
[root ADR 0181](0181-gui-view-switch-cpu-optimization.md) が決めたキーの 4 項目（`graph_revision`、`zoom_bits`、`pan_x_bits`、`pan_y_bits`）は残し、5 つ目を加える。
キーが同じなら再計算せず、変わったら再計算する決まり（0181 の I5）は変えない。

グループに属さないノードの線の端は、今の `42 × zoom` を保つ。
指示者は、ノードの線の端を本 ADR で直さず、画面で確かめてから別の ADR で決めることにした。

### 6. 文書を直す

`docs/specifications.md` の次の 5 か所を、実装と同じ変更で直し、本 ADR へのリンクを添える。

- UI パーツカタログの節に、コントロールの高さの値、`apply_control_height`、例外の一覧を書く。
- `audio-status-label` の段落の最小高さ 24.0 px を、コントロールの高さに直す。
- アイコン専用ボタンの段落に、高さを `small_toggle` にそろえることを書く。
- グループの種別に応じたポートの段落に、ポートの行の位置と、枠を上へ伸ばす規則を書く。
- 自動整列とエッジの経路の段落に、グループの線の端がポートの中心であることを書く。

### 7. 採択するときに 5 つの ADR のステータス行を変える

本 ADR は、次の 5 つの ADR の一部を置き換えるか補う。
ほかの ADR のステータス行は変えない。
[root ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の 24 px と 28 px は下限なので、32 px はそれを満たす。
採択のときまでに対象の行が変わっていれば、変わった後の `changes` と `depends` を保って、本 ADR の要素だけを末尾に足す。

[root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) のうち、グループのヘッダーの折り返しを置き換える。
状態は今の `superseded-pending` を保ち、`changes` の末尾に次の要素を足す。

```json
{"part":"実装すること / 1. (render_endpoint_header の .flex_wrap() のうちグループのヘッダー)、境界の入力 (graph_zoom = 0.5 かつ ui_text_scale = 2.0 のグループの折り返し)","by":["docs/adr/0235-unify-control-height-and-group-port-row.md"],"kind":"replace"}
```

[root ADR 0098](0098-node-editor-drag-move-group.md) のうち、グループのポートの位置、グループの線の端の位置、I5 を置き換える。
0098 の I5 は、本 ADR の I2 に替わる。
枠の最小の幅 260 px、`GROUP_PAD_TOP` の 66 px、題名の省略と、ノードの線の端は、0098 のまま変えない。
状態は今の `superseded` を保つ。
`Status:` の後に続く値は、次のとおりにする。

```text
superseded [{"part":"グループ枠ドラッグ確定時の StateAction::SetGraph と即時保存","by":["docs/adr/0158-declarative-state-reconciler-architecture.md"],"kind":"supplement"},{"part":"実装すること / 5. (in / out ポートの上端 32.0 * zoom と下端 56.0 px、グループのエッジ端点 +42.0 px)、不変条件 I5","by":["docs/adr/0235-unify-control-height-and-group-port-row.md"],"kind":"replace"}]
```

[root ADR 0181](0181-gui-view-switch-cpu-optimization.md) には、キャッシュのキーの項目を補う。
0181 の決まりを取り消さないので、種類は `supplement` とする。
状態は `accepted-pending` から `superseded-pending` に変える。
採択のときまでに 0181 が `accepted` になっていれば、`superseded` とする。
`Status:` の後に続く値は、次のとおりにする。

```text
superseded-pending {"changes":[{"part":"実装すること / P2 (NodeGraphCacheKey の項目)、型とデータ構造 (NodeGraphCacheKey)","by":["docs/adr/0235-unify-control-height-and-group-port-row.md"],"kind":"supplement"}],"depends":["docs/adr/0033-gui-conditional-redraw-and-30fps-throttle.md","docs/adr/0034-metering-silence-skip-and-waveform-quad-rendering.md","docs/adr/0035-waveform-column-decimation-and-true-peak-threshold.md","docs/adr/0141-obs-style-cpu-usage-display.md","docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0165-high-resolution-waveform-zoom-and-detail.md","docs/adr/0166-binary-ipc-and-live-diff-commit.md"]}
```

[root ADR 0206](0206-node-editor-context-menu-flip-and-dynamic-height.md) のうち、メニューの項目の高さ 30 px と、そこから求めた数値を置き換える。
メニューを上や左へ開く規則と、高さの計算の式は変えない。
状態は `accepted` から `superseded` に変える。
`Status:` の後に続く値は、次のとおりにする。

```text
superseded [{"part":"CONTEXT_MENU_ITEM_HEIGHT_PX = 30.0 と、そこから求めた高さの数値 (GROUP_CONTEXT_MENU_HEIGHT 278.0 px、EDGE_CONTEXT_MENU_HEIGHT 301.0 px など)","by":["docs/adr/0235-unify-control-height-and-group-port-row.md"],"kind":"replace"}]
```

[root ADR 0047](0047-prominent-foley-rec-button-and-recorded-category.md) のうち、録音のボタンを `pill_button` より大きくする決まりを置き換える。
ホバーのときの変化、状態ごとの色と文字、録音先の表示は変えない。
状態は `accepted-pending` から `superseded-pending` に変える。
採択のときまでに 0047 が `accepted` になっていれば、`superseded` とする。
`Status:` の後に続く値は、次のとおりにする。

```text
superseded-pending [{"part":"実装すること / 2. (録音ボタン自体は pill_button より大きいクリック領域)","by":["docs/adr/0235-unify-control-height-and-group-port-row.md"],"kind":"replace"}]
```

本 ADR は、採択のとき `accepted-pending` とし、`depends` に 0047、0098、0181、0199、0206、[root ADR 0231](0231-node-frame-on-state-and-meter-label-clipping.md) を書く。

## 指示者が決める点

本文は、次の 2 点とも推す案で書いている。

1 点目は、コントロールの高さの基準を何 px にするかである。

- 推す案: 32 px。今いちばん多い 31 px と 33 px の間なので、多くの画面で行の高さがほとんど変わらない。
- 代案: 28 px。一覧に入る行は増えるが、14 px の文字の行 23 px に上下 1.5 px ずつの余白しか残らず、今のボタンより 3 px から 5 px 低くなる。

2 点目は、録音のボタンもほかと同じ高さにそろえるかである。

- 推す案: そろえる。今の 35 px から 32 px になる。録音は色と文字で見分ける。0047 の一部を置き換える。
- 代案: 例外の一覧に足し、大きいまま残す。押しやすさは今のまま保てるが、上部バーの同じ行で録音だけが高くなる。0047 は変えない。

## 実装しないこと

- 文字の大きさ（12 px と 14 px）、角の丸み、色はそろえない。`small_toggle_disabled` だけは、2 のとおり文字の大きさを直す。
- コントロールの幅はそろえない。
- グループに属さないノードの、ポートと線の端のずれは直さない。
- 自動整列が線の通り道を空けるときに使う高さ（`layout.rs:1453` の 42 px）と、カードの高さの見積もり（`node_card_height`）は変えない。
- 状態バッジの大きさと、ヘッダーから見た位置は変えない。
- `zoom` を下げたときの、カードどうしの重なりは扱わない。
- 文字を大きくしたときの、右クリックのメニューの高さの見積もりは扱わない。

## 型とデータ構造

コントロールの高さは `ui/` に置く。

```rust
// ui/tokens.rs
/// 操作できるコントロールの高さ。文字サイズの倍率 1.0 のときの値。
pub const CONTROL_HEIGHT_BASE_PX: f32 = 32.0;
pub const CONTROL_PAD_Y_PX: f32 = 3.0;

// ui/accessibility.rs
/// 画面での高さ。`scale` はノードエディタの `zoom` で、ほかの画面では 1.0。
#[must_use]
pub fn control_height_px(scale: f32, text_scale: f32) -> f32 {
    (CONTROL_HEIGHT_BASE_PX * normalize_layout_scale(scale) * normalize_text_scale(text_scale))
        .max(WCAG_TARGET_MIN_PX)
}

// ui/controls.rs
/// 高さと上下の余白を付ける、ただ一つの場所。
pub fn apply_control_height<E: Styled>(el: E, scale: f32) -> E {
    let s = normalize_layout_scale(scale);
    let height = rems(CONTROL_HEIGHT_BASE_PX * s / BASE_REM_SIZE_PX);
    let el = el.py(px(CONTROL_PAD_Y_PX * s));
    if s < 1.0 {
        // ノードエディタの縮小。文字は 1 行なので高さを固定し、下限の 24 px を別に付ける。
        el.h(height).min_h(px(WCAG_TARGET_MIN_PX))
    } else {
        el.min_h(height)
    }
}

pub struct ControlHeightException {
    /// `.id(` の引数のソースに含まれる文字列。
    pub id_source: &'static str,
    pub reason: &'static str,
}
pub const CONTROL_HEIGHT_EXCEPTIONS: &[ControlHeightException] = &[/* 「例外の一覧」の表 */];
```

グループの寸法は `features/node_editor/layout.rs` に置く。
値はすべて画面の px である。

```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GroupChromeMetrics {
    /// ヘッダーの高さ。ポートの上端（枠線の内側から）と同じ。
    pub header_h: f32,
    pub port_h: f32,
    /// 枠の上端からポートの中心まで。線の端に使う。枠線は 1 px と 2 px の中間とみる。
    pub port_center_y: f32,
    /// 枠を上へ伸ばす量。0 以上。
    pub extra_top: f32,
}

#[must_use]
pub(crate) fn group_chrome_metrics(zoom: f32, text_scale: f32) -> GroupChromeMetrics {
    let layout = EndpointZoomLayout::from_zoom(zoom);
    let header_h =
        (control_height_px(layout.scale, text_scale) + 2.0 * layout.header_pad_y).ceil();
    let line = (layout.port_chip_font_size * normalize_text_scale(text_scale) * GOLDEN_RATIO)
        .round();
    let port_h = (line + 2.0 * layout.port_chip_pad_y + 2.0)
        .max(layout.port_chip_min_h)
        .ceil();
    GroupChromeMetrics {
        header_h,
        port_h,
        port_center_y: 1.5 + header_h + port_h / 2.0,
        // 枠線は最大 2 px。
        extra_top: (2.0 + header_h + port_h - GROUP_PAD_TOP * zoom).max(0.0),
    }
}

/// `compute_group_bounds` の矩形を画面へ写し、上端を `extra_top` だけ伸ばす。
#[must_use]
pub(crate) fn group_frame_rect_px(
    bounds_world: RectF32,
    pan: (f32, f32),
    zoom: f32,
    text_scale: f32,
) -> RectF32 { /* ... */ }
```

枠線は、選択中とドロップの対象のときに 2 px、ほかのときに 1 px である。
キャッシュは選択の状態を知らないので、`port_center_y` は中間の 1.5 px を使い、どちらの状態でも差を 0.5 px にする。
ヘッダーとポートの高さは整数に切り上げ、画素への丸めで差が増えることを防ぐ。
GPUI 0.3.0 は要素の端を画素に丸めるので（`gpui-0.3.0/src/taffy.rs:626-627`）、差はさらに最大 0.5 px 増える。
I3 の上限の 1.5 px は、この和の 1.0 px に 0.5 px の余裕を足した値である。

`NodeGraphCacheKey` には `text_scale_bits: u32` を足す。
`edge_bezier_geometry_with_width` と `edge_routed_segments` は、両端の高さの差分を引数で受け取り、`NODE_HEADER_HEIGHT + 12.0` を中に持たない。

## 不変条件

「すべての倍率」は、`zoom` が 0.5 から 2.0、`text_scale` が 1.0 から 2.0 の範囲を指す。

- `I1`: すべての倍率で、グループの `in` と `out` の矩形は、同じグループのヘッダーのトグルと `Ungroup` の矩形と重ならない。
- `I2`: すべての倍率で、グループの `in` と `out`、ヘッダーのトグルと `Ungroup` の矩形は枠の中にある。`in` と `out` は、そのグループのカードの矩形と 1 px を超えて重ならない。
- `I3`: すべての倍率で、グループにつながる線の端の高さと、描画したポートの中心の高さの差は 1.5 px 以下である。
- `I4`: すべての倍率で、例外の一覧に無いコントロールの高さは、文字が 1 行のとき、`control_height_px` の値との差が 1 px 以下である。
- `I5`: 倍率を変えても、設定に保存するノードとグループの位置と、`compute_group_bounds` の値は変わらない。
- `I6`: `app/` と `features/` のソースで、押せるか入力を受ける `div()` は、`apply_control_height` を通るか、例外の一覧にある。例外の一覧に無い部品の呼び出しは、高さと上下の余白を上書きしない。
- `I7`: すべての倍率で、例外を含むすべてのボタン、入力欄、ポートのチップの幅と高さは 24 px 以上である。

境界の入力と期待は次のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `text_scale` 1.0、1.5、2.0 のコントロール | 順に 32 px、48 px、64 px | I4, I7 |
| `text_scale` が 0.5、3.0、NaN | 順に 1.0、2.0、1.0 のときと同じ | I4 |
| 使えない `small_toggle_disabled` | 使えるときと同じ高さ | I4, I7 |
| 折り返して 2 行になったボタン | 文字が欠けず、縦に伸びる | I7 |
| 検索欄に 1 文字入れて `×` が出る | 欄は 32 px のまま、`×` は 24 px | I4, I7 |
| `zoom` 0.5、`text_scale` 1.0 のノードのトグル | 下限の 24 px | I4, I7 |
| `zoom` 1.0、`text_scale` 1.0 のグループ | ヘッダー 40 px、ポート 29 px、中心 56 px、伸ばす量 5 px | I1, I2, I3 |
| `zoom` 1 / 1.08（報告の画面）のグループ | ヘッダー 38 px、ポート 27 px。`out` と `Ungroup` が重ならない | I1, I2 |
| `zoom` 0.5、`text_scale` 1.0 のグループ | ヘッダー 28 px、ポート 24 px、伸ばす量 21 px | I1, I2, I3 |
| `zoom` 0.5、`text_scale` 2.0 のグループ（最も狭い） | ヘッダー 36 px（1 行）、ポート 27 px、伸ばす量 32 px | I1, I2, I3 |
| `zoom` 2.0、`text_scale` 1.0 のグループ | 伸ばす量は 0 px | I2, I3 |
| 空のグループ（`in` と `out` の両方） | ポートが枠の中に収まる | I1, I2 |
| 選択中のグループ（枠線 2 px） | 線の端とポートの中心の差が 1.5 px 以下 | I2, I3 |
| 同じ `zoom` で `text_scale` だけを変える | 線を計算し直す | I3, I5 |
| `on_click` を持ち、高さを `min_h(px(24.0))` で決めた `div()` | 走査のテストが違反として示す | I6 |

## 受けいれ条件

- `A1`（自動）: `cargo test -p voxid-gui` が、下のテスト設計のテストを含めて通る。
- `A2`（画面）: 波形エディタで、`<`、`>`、始点と終点の入力欄、`×` の上端と下端が、同じ行のボタンとそろう。
- `A3`（画面）: 左サイドバーの入力、出力、グループの行とアセットのタブで、同じ行のコントロールがそろう。名前を変えている間もそろう。
- `A4`（画面）: インスペクターのルーティング、ダッキング、EQ の行で、同じ行のコントロールがそろう。
- `A5`（画面）: 設定の録音、アセット、OBS の各タブで、入力欄とボタンがそろう。
- `A6`（画面）: デッキの BGM、フォーリー、SE で、使えるボタンと使えないボタンがそろい、カードの中のボタンに届く。デッキが既定の高さと最小の高さのときに見る。
- `A7`（画面）: 入力、出力、`Series`、空のグループで、ポートがヘッダーのボタンにもカードにも重ならず、線がポートの中心の高さから出る。`zoom` が 0.5、1.0、2.0 のときに見る。
- `A8`（画面）: グループにつながる線をクリックすると、その線が選ばれる。

`A2` から `A6` は、文字サイズの倍率が 1.0 と 2.0 のときに見る。

## テスト設計

描画のテストは `VisualTestContext` を使い、`debug_bounds` の矩形を比べる。
位置を測るコントロールに `debug_selector` が無ければ、付ける。

`crates/voxid-gui/tests/adr0235_control_height.rs` に、次のテストを置く。

- `adr0235_i4_a1_control_height_px_boundaries`: 境界の表の数値を、純粋関数で確かめる。
- `adr0235_i4_i7_a1_every_component_has_control_height`: 1 の部品をすべて並べて描画し、`text_scale` 1.0、1.5、2.0 で高さを比べる。
- `adr0235_i4_i7_a1_screens_have_control_height`: 波形エディタ、左サイドバー、インスペクター、設定、デッキ、上部バー、波形のツールバーを描画し、28 か所の独自のコントロールと、同じ行のボタンの高さを確かめる。
- `adr0235_i6_a1_controls_go_through_apply_control_height`: ソースを走査する。`on_click`、`track_focus`、`cursor_text`、または `Button`、`Switch`、`Link`、`TextInput`、`SearchInput`、`MenuItem` の役割を持つ `div()` を拾い、`apply_control_height` を通らず、例外の一覧にも無いものを、ファイルと行で示して失敗する。`div()` を `apply_interactive_feedback` や `apply_focus_ring` で包み、その外側に `on_click` を付けた書きかた（`foley_editor.rs:271`）も、包みをたどって拾う。
- `adr0235_i6_a1_component_calls_do_not_override_height`: 部品の呼び出しに続く `h`、`min_h`、`max_h`、`p`、`py` とその仲間を拾い、例外の一覧に無ければ失敗する。
- `adr0235_i6_a1_scanner_detects_violations`: 違反を含む短いソースと含まないソースを走査に渡し、走査そのものを確かめる。
- `adr0235_i6_a1_exceptions_match_existing_ids`: 例外の一覧の文字列が、すべて今のソースにあることを確かめ、使われない例外を残さない。

走査は、テストのコード、コメント、文字列の中身を除いて読む。
`id` の無い `div()` は対象にしない。
今のソースでこれにあたるのは、画面全体の枠（`app/mod.rs:615`、`track_focus` を持つ）だけである。

走査は、`div()` を変数に入れてから後で付けた `on_click` と、`on_mouse_down` だけを持つ `div()`（選択パネルの検索欄 `picker-search-bar`）を拾えない。
`on_mouse_down` を条件に入れないのは、カード、枠、パネルが、ドラッグの開始やクリックの伝わりを止めるために使っているからである。
拾えないコントロールは、描画のテストで確かめる。

`crates/voxid-gui/src/features/node_editor/tests.rs` に、次のテストを足す。

- `adr0235_i1_i2_a1_group_ports_clear_header_and_cards`: `zoom` を 0.5、1 / 1.08、1.0、2.0、`text_scale` を 1.0 と 2.0 に変え、`Series`、空、選択中のグループで、矩形が重ならないことと枠の中にあることを確かめる。
- `adr0235_i3_a1_group_edge_ends_at_port_center`: 同じ倍率と、選択中と選択していない状態で、`routed_edges` の端と描画したポートの中心を比べる。
- `adr0235_i3_i5_a1_text_scale_rebuilds_edges_without_moving_nodes`: `text_scale` だけを変え、キャッシュを作り直すことと、設定の位置と `compute_group_bounds` の値が変わらないことを確かめる。
- `adr0235_i2_i3_a1_group_chrome_metrics_boundaries`: 境界の表の数値を、純粋関数で確かめる。

今あるテストは、次のとおり直す。

- `crates/voxid-gui/tests/adr0098_node_group_drag.rs:300` の `adr0098_i5_a5_group_ports_do_not_overlap_first_member` は、名前を `adr0235_i2_a1_group_ports_do_not_overlap_first_member` に変える。0098 の I5 を本 ADR の I2 が置き換えるためである。描画した矩形を比べるテストで、56 px などの値を持たないので、中身は変えない。
- `features/node_editor/tests.rs:3867` の `adr0206_i2_a2_dynamic_context_menu_heights_match_item_counts` は、期待値を変える。1 項目は 40 px から 42 px、8 項目は 278 px から 294 px、11 項目は 380 px から 402 px、12 項目は 414 px から 438 px、1 項目ごとの差は 34 px から 36 px、エッジのメニューは 301 px から 303 px になる。
- `crates/voxid-gui/tests/adr0047_rec_button_and_category.rs:175-180` は、`recording-toggle` が `profile-cycle` より高いことを確かめている。どちらも 32 px になるので、同じ高さであることの確認に変える。
- `edge_bezier_geometry_with_width` と `edge_routed_segments` を呼ぶテスト（`crates/voxid-gui/tests/adr0101_share_node_group_edge_code.rs:175` など）は、増えた引数だけを足す。

`A2` から `A8` は、実装の後に画面を操作して確かめる。

## トレードオフ

- 今 24 px から 29 px のコントロールだけが並ぶ行は、3 px から 8 px 高くなる。上部バーの状態の行、波形のトラックの見出し、方位のボタンの格子がこれにあたる。行ごとに大きさを変えないことを優先する。
- 左サイドバーの行では、`×` が 4 px 広がる分だけ名前の幅が減る。
- 文字の倍率 2.0 では、ボタンは 53 px か 55 px から 64 px になる。余白も文字と一緒に大きくなるためで、一つの値で決めることを優先する。
- デッキの使えないボタンは、文字と余白が大きくなるので、行の折り返しが増えることがある。使えるようになったときの並びとは一致する。
- グループの枠が上へ伸びるので、縮小したり文字を大きくしたりすると、上にあるグループやノードに枠が重なることがある。伸びる量は `zoom` 1.0 では 5 px（文字の倍率 2.0 では 59 px）である。カードの位置を保つことを優先する。
- 伸びた部分は、カードを落とす先の判定と矩形選択に含まれない。どちらも `compute_group_bounds` を使うためである。
- 行の中のいちばん高いコントロールに、ほかを引き伸ばして合わせる案は採らない。行ごとに高さが変わり、行の外と比べるとそろわないためである。
- `GROUP_PAD_TOP` を増やす案は、計算が簡単になるが採らない。縮小したときと文字を大きくしたときに、ポートがカードに重なるためである。
- ポートをヘッダーの中に置く案は採らない。最も狭い枠では、ボタンと合わせて 1 行に収まらないためである。

## 参考文献

- [WCAG 2.2 達成基準 2.5.8 Target Size (Minimum)](https://www.w3.org/TR/WCAG22/#target-size-minimum)
- `gpui` 0.3.0 のソースコード（`src/style.rs`、`src/geometry.rs`、`src/taffy.rs`）
