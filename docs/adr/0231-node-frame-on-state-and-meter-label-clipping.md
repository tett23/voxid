# ADR 0231: ノードの枠で ON を示し、グループの OFF バッジをやめ、メーターの In/Out の欠けを直す

Status: superseded {"changes":[{"part":"実装すること / 2.、不変条件、境界、A5 のノードとグループの選択中 SEL バッジ","by":["docs/adr/0273-keep-node-editor-cards-disjoint-when-zoomed-out.md"],"kind":"replace"},{"part":"実装すること 2 と 3、境界の入力の表（グループの BYP のバッジを残す決定）","by":["docs/adr/0281-drop-group-bypass-badge.md"],"kind":"replace"}],"depends":["docs/adr/0104-node-group-off-bypasses-remove-byp-button.md","docs/adr/0198-wcag-contrast-color-independence-and-password-paste.md","docs/adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md"]}

## 文脈

指示者が、画面の 3 つの問題を報告した。

1. 波形ビューのメーターの `In` と `Out` の文字の下が、わずかに欠ける。
2. グループの上部に、押せない `OFF` の表示があり、何を示すのか分からない。
3. グループは ON のとき枠が青くなるが、ノードは ON でも青くならない。ノードも ON のときは青い枠にしたい。

本 ADR は、この 3 つの表示を直す。
音声の処理と設定の形式は変えない。

## 調査した事項

コミット `e4033fe` のソースコードを読んで、次のことを確かめた。
ビルドと実機での計測はしていない。

### 1. メーターの行の高さが中身より小さい

原因は、メーターを置く行の高さが `px(84.0)` に固定され（`crates/voxid-gui/src/app/views/waveform.rs:1718`）、中身の最小の高さがそれを超えることである。
中身は、上の「バーと目盛り」と、下の `In`/`Out` の行の 2 段である（同 808-1000 行）。
上の段は `flex_1()` だが、最小の高さが自動なので、目盛りの文字 5 行の高さより縮まない。
目盛りは 10 px、`In`/`Out` は 11 px で、行の高さはどちらも文字の 1.5 倍である（同 977-978 行、995-996 行）。

文字サイズの倍率が 1.0 のとき、中身は次の表の高さを要る。
合計は 101.5 px で、84 px を 17.5 px 超える。

| 部分 | 高さ (px) |
| --- | --- |
| 上下の枠線（1 px × 2） | 2 |
| 上下の余白（3 px × 2） | 6 |
| 目盛りの文字（10 × 1.5 × 5 行） | 75 |
| 段の間 | 2 |
| `In`/`Out` の行（11 × 1.5） | 16.5 |

はみ出した `In`/`Out` の行は、トラックの下の枠線と重なる。
行の下には `p_2()` の 8 px の余白しかなく（同 1653-1654 行）、GPUI 0.3.0 は枠線を子要素の後に描く（`gpui-0.3.0/src/style.rs:742-756`）。
報告の画像でも、`In`/`Out` はメーターの枠の外にあり、トラックの下の枠線の位置で切れて見える。

文字サイズの倍率を上げると、欠けは大きくなる。
[root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) は倍率を 1.0 から 2.0 までとし、メーターの文字を `rems` にしたが、行の高さは 84 px のまま残った。
倍率 2.0 では、中身は 193 px を要る。

### 2. `OFF` は表示だけのバッジで、トグルと重複する

押せない `OFF` は、`group_frame_state_badge`（`crates/voxid-gui/src/features/node_editor/layout.rs:679`）が返す状態バッジである。
[root ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md) が、状態を色だけで示さないために加えた。
しかし、グループのヘッダーのトグルにも `ON` か `OFF` の文字がある（`crates/voxid-gui/src/app/views/node_editor/render.rs:116-119`）。
バッジの `OFF` は、同じ情報を押せない形でもう一度示している。

`BYP` のバッジは、トグルと重複しない。
[root ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md) はグループの `BYP` ボタンをなくし、描画も `show_bypass` に `false` を渡す（`render.rs:980-987`）。
一方で、設定ファイルの `bypass = true` は今も有効である。
この状態を画面で示すものは、`BYP` のバッジと枠の色だけである。

### 3. ノードの枠は選択だけを示す

ノードの枠の色は、選択中なら `ACCENT_BLUE`、そうでなければ `BORDER_SUBTLE` である（`render.rs:1122-1128`）。
ON と OFF は枠に出ない。

グループの枠とエッジの線は、別の規則で色を決めている。
選択中のノードだけが、ほかでは ON を表す青を使っている。

| 状態 | グループの枠（`layout.rs:721-744`） | エッジの線（`render.rs:584-590`） | ノードの枠 |
| --- | --- | --- | --- |
| 選択中 | `ACCENT_AMBER` | `ACCENT_AMBER` | `ACCENT_BLUE` |
| ON | `ACCENT_BLUE` | `ACCENT_BLUE` | `BORDER_SUBTLE` |
| OFF | `TEXT_MUTED` | `TEXT_MUTED` | `BORDER_SUBTLE` |
| バイパス中 | `ACCENT_AMBER` | なし | `BORDER_SUBTLE` |

枠に使う色は、どの背景でも非文字のコントラスト 3:1 を満たす。
次の表は、`ui/tokens.rs` の値から WCAG 2.2 の相対輝度の式で計算した。
「グループの内側」は、`BG_WINDOW` に枠の塗り `0x1f263344` を重ねた色 `0x15181f` である。

| 色 | `BG_WINDOW` | グループの内側 | `BG_CARD` |
| --- | --- | --- | --- |
| `ACCENT_BLUE` | 5.05 | 4.83 | 4.22 |
| `ACCENT_AMBER` | 8.65 | 8.27 | 7.23 |
| `BORDER_SUBTLE` | 4.04 | 3.87 | 3.38 |
| `TEXT_MUTED` | 7.81 | 7.46 | 6.52 |

`TEXT_MUTED` は、ON の青より明るい。
OFF のグループの枠は、報告の画像でも ON の枠より目立っている。

## 実装すること

### 1. メーターの行の高さを文字サイズの倍率から決める

`render_waveform_track` の `px(84.0)` を、純粋関数 `waveform_meter_row_height_px(text_scale)` の値に替える。
関数は、上の表の部分を足した高さを返す。
行の高さは 1 行ごとに切り上げ、画素への丸めで足りなくなることを防ぐ。
倍率 1.0 で 102 px、2.0 で 193 px になる。

波形のキャンバスは同じ行にあるので、同じ高さに伸びる。
波形の列数と quad の数は幅とトラックの数から決まり、高さに依らない（`plan_waveform_render_budget`）。

`In`/`Out` の行は `flex_shrink_0()` とし、テストで位置を測れるように `meter-io-labels-{cid}` の `debug_selector` を付ける。
メーターの外枠には `meter-box-{cid}` を付ける。

### 2. グループの `OFF` のバッジをやめる

`group_frame_state_badge` は、グループが OFF のときに `None` を返す。
OFF を色以外で示す役は、ヘッダーのトグルの `OFF` の文字が担う。
`DROP OK`、`INCOMPATIBLE`、`SEL` は、ほかに文字の表示が無いので残す。

`BYP` も残す。
グループが ON で `bypass = true` のとき、それを示すものがほかに無いためである。
OFF と `bypass = true` が重なるときは、今と同じく `BYP` を出さない。

### 3. ノードとグループの枠を一つの規則で決める

枠の色と太さを、純粋関数 `endpoint_frame_border` で決め、ノードとグループの両方で使う。
規則は次の表のとおりで、上の行を優先する。

| 優先 | 状態 | 色 | 太さ (px) |
| --- | --- | --- | --- |
| 1 | ドロップできる（グループだけ） | `ACCENT_GREEN` | 2 |
| 2 | ドロップできない（グループだけ） | `ACCENT_RED` | 2 |
| 3 | 選択中 | `ACCENT_AMBER` | 2 |
| 4 | ON | `ACCENT_BLUE` | 1 |
| 5 | OFF | `BORDER_SUBTLE` | 1 |

この規則で、次の 3 点が今と変わる。

- 選択中のノードの枠は、青から `ACCENT_AMBER` に変わる。青を ON に使うので、選択はグループやエッジと同じ色にする。
- OFF のグループの枠は、`TEXT_MUTED` から `BORDER_SUBTLE` に変わる。OFF が ON より目立つことを防ぐ。OFF のノードの枠は今と同じである。
- バイパスは枠の色に出さない。`ACCENT_AMBER` を選択だけに使い、バイパスはノードの `BYP` ボタンとグループの `BYP` のバッジで示す。

ON と OFF は、そのノードやグループ自身の `enabled` だけで決める。
`Input` と `Output` のノードも、グループの中のノードも、同じ規則に従う。
親のグループが OFF でも、自分が ON のノードの枠は青い。
枠の色は、同じカードのトグルの `ON`/`OFF` と常に一致する。

### 4. 文書を直す

`docs/specifications.md` の次の 2 か所を、実装と同じ変更で直し、本 ADR へのリンクを添える。

- 波形のトラックの段落に、メーターの行の高さが文字サイズの倍率に従うことを書く。
- 色だけの識別を避ける段落（`group_frame_state_badge` の文）から `OFF` のバッジを除き、枠の規則を書く。

### 5. 採択するときに [root ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md) のステータス行を変える

本 ADR は、[root ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md) のうち、グループの状態バッジの `OFF` だけを置き換える。
`depends` は今の値を保つ。
状態は、採択のときに 0198 が `accepted-pending` なら `superseded-pending`、`accepted` なら `superseded` とする。
今の状態から変えるときの値は次のとおりである。

- 0198 の `Status` 行: `superseded-pending {"changes":[{"part":"実装すること 4 の 4、不変条件 I3（group_frame_state_badge が無効なグループに返す OFF のバッジ）","by":["docs/adr/0231-node-frame-on-state-and-meter-label-clipping.md"],"kind":"replace"}],"depends":["docs/adr/0056-wcag-target-size-typography-and-se-filter-layout.md","docs/adr/0110-unify-on-off-toggle-presentation-and-active-color.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0179-ui-control-hover-and-active-feedback.md"]}`

ほかの ADR のステータス行は変えない。
[root ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md) は `BYP` ボタンをなくす決定で、本 ADR はそれを保つ。
[root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md) は行の高さ 84 px を決めていない。

## 指示者が決めた点

指示者は 2026-12-22 に、次の 3 点を決めた。

1. OFF のグループの枠の色は `BORDER_SUBTLE` とし、今より暗くする。今の `TEXT_MUTED` を保つ案は、OFF の枠が ON より明るくなるので採らない。
2. トラックの高さは、倍率 1.0 で 1 本あたり 18 px 高くし、目盛りを 5 つとも残す。高さを 84 px に保って目盛りを 3 つに減らす案は採らない。
3. OFF のグループの中にある ON のノードの枠は、トグルの表示に合わせて青とする。グループに合わせて灰色にする案は採らない。

## 実装しないこと

- エッジの線の色、ノードのヘッダーの下線、トグルの配色は変えない。
- 状態バッジの位置と大きさは変えない。`SEL` などのバッジの下端がグループの先頭のノードに隠れることがあっても、本 ADR では扱わない。
- `NodeGroupConfig::bypass` と、OFF やバイパスのときの音声の処理は変えない。
- メーターの目盛りの文字とバーの目盛り線の縦の位置は合わせない。

## 型とデータ構造

メーターの高さは `app/views/waveform.rs` に置く。

```rust
pub const METER_SCALE_LABEL_COUNT: usize = 5;
pub const METER_SCALE_LABEL_FONT_PX: f32 = 10.0;
pub const METER_IO_LABEL_FONT_PX: f32 = 11.0;
/// 枠線 2 + 余白 6 + 段の間 2。
pub const METER_FIXED_CHROME_PX: f32 = 10.0;

/// メーターの中身がすべて収まる行の高さ。倍率は `normalize_text_scale` で整える。
#[must_use]
pub fn waveform_meter_row_height_px(text_scale: f32) -> f32 {
    let scale = normalize_text_scale(text_scale);
    let line = |font_px: f32| (font_px * LINE_HEIGHT_MIN_RATIO * scale).ceil();
    METER_FIXED_CHROME_PX
        + METER_SCALE_LABEL_COUNT as f32 * line(METER_SCALE_LABEL_FONT_PX)
        + line(METER_IO_LABEL_FONT_PX)
}
```

枠の規則は `features/node_editor/layout.rs` に置き、`group_frame_border_color` をなくす。
グループの描画は、`DropTargetEvaluation` のうち自分を指すものだけを `FrameDropState` に直して渡す。
ノードの描画は `None` を渡す。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameDropState {
    Compatible,
    Incompatible,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EndpointFrameBorder {
    pub color: u32,
    pub width_px: f32,
}

#[must_use]
pub(crate) fn group_frame_drop_state(
    drop_eval: Option<&DropTargetEvaluation>,
    group_id: &str,
) -> Option<FrameDropState> { /* ... */ }

#[must_use]
pub(crate) fn endpoint_frame_border(
    drop: Option<FrameDropState>,
    is_selected: bool,
    enabled: bool,
) -> EndpointFrameBorder { /* ... */ }
```

## 不変条件

- `I1`: すべての `text_scale` について、`waveform_meter_row_height_px` の値は、枠線、余白、段の間、目盛り 5 行、`In`/`Out` の 1 行の高さの和以上である。
- `I2`: 描画した `In`/`Out` の行の下端は、メーターの外枠の下端を超えない。
- `I3`: `group_frame_state_badge` は、選択中でもドロップの対象でもない OFF のグループに `None` を返す。どの入力でも、ラベル `OFF` を返さない。
- `I4`: ドロップの対象でも選択中でもないとき、`endpoint_frame_border` の色は、`enabled` が真なら `ACCENT_BLUE`、偽なら `BORDER_SUBTLE` である。
- `I5`: ドロップの対象でなく選択中のとき、`endpoint_frame_border` は `enabled` に依らず `ACCENT_AMBER` と 2 px を返す。
- `I6`: `endpoint_frame_border` が返すすべての色は、`BG_WINDOW`、グループの内側の色、`BG_CARD` に対して 3:1 以上のコントラストを持つ。

境界の入力と期待は次のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `text_scale` が 1.0 | 102 px | I1, I2 |
| `text_scale` が 1.1（行の高さが半端） | 114 px | I1, I2 |
| `text_scale` が 2.0（上限） | 193 px | I1, I2 |
| `text_scale` が 0.5、3.0、NaN | 順に 1.0、2.0、1.0 のときと同じ | I1 |
| OFF で `bypass = true` のグループ | バッジは `None` | I3 |
| ON で `bypass = true` のグループ | バッジは `BYP`、枠は `ACCENT_BLUE` | I3, I4 |
| OFF で選択中のグループ | バッジは `SEL`、枠は `ACCENT_AMBER` の 2 px | I3, I5 |
| ON のノード、OFF のグループの中の ON のノード | 枠は `ACCENT_BLUE` の 1 px | I4 |
| ON で選択中のノード | 枠は `ACCENT_AMBER` の 2 px | I5 |
| 選択中で、ドロップできるグループ | 枠は `ACCENT_GREEN` の 2 px | I6 |

## 受けいれ条件

- `A1`（自動）: `cargo test -p voxid-gui` が、下のテスト設計のテストを含めて通る。
- `A2`（画面）: 波形ビューで、文字サイズの倍率が 1.0、1.5、2.0 のとき、`In` と `Out` の文字が欠けず、メーターの枠の中に収まる。
- `A3`（画面）: OFF のグループに、トグルのほかの `OFF` の表示が無い。
- `A4`（画面）: ノードのトグルを切り替えると、枠が青と灰色で切り替わる。`Input`、`Output`、グループの中のノードも同じである。
- `A5`（画面）: ON のノードとエッジが並ぶ中で、選択したノードを枠の色、太さ、`SEL` のバッジで見分けられる。グレースケール表示でも、太さと `SEL` で見分けられる。

## テスト設計

`waveform_meter_row_height_px` と描画のテストは、`crates/voxid-gui/tests/adr0231_meter_label_clipping.rs` に置く。

- `adr0231_i1_a1_meter_row_height_fits_labels`: 倍率を 1.0 から 2.0 まで 0.1 刻みで変え、中身の和以上であることと、境界の表の値を確かめる。
- `adr0231_i2_a1_io_labels_stay_inside_meter_box`: `#[gpui::test]` で波形ビューを描画し、倍率 1.0、1.1、2.0 で `meter-io-labels-{cid}` の下端が `meter-box-{cid}` の下端以下であることを `debug_bounds` で確かめる。

枠とバッジの関数は `pub(crate)` なので、テストは `crates/voxid-gui/src/features/node_editor/tests.rs` に置く。

- `adr0231_i3_a1_group_badge_never_says_off`: ドロップ、選択、`enabled`、`bypass` のすべての組み合わせで、ラベルが `OFF` にならないことを確かめる。
- `adr0231_i4_i5_a1_endpoint_frame_border_rules`: 規則の表のすべての組み合わせを確かめる。
- `adr0231_i6_a1_frame_colors_meet_non_text_contrast`: 5 色と 3 つの背景の組で、`meets_wcag_aa_non_text` を確かめる。

枠の色は `debug_bounds` では測れない。
描画がこの関数を使うことは、A4 と A5 の画面での確かめで見る。

今あるテストは次のとおり直す。

- `adr0105_i6_a1_find_drop_target_group_id_highlights_compatible_target`: `group_frame_border_color` の呼び出しを、新しい関数に替える。期待する色は変えない。
- `adr0194_i6_a3_evaluate_drop_target_and_border_color`: 同じく呼び出しを替え、OFF のグループのバッジの期待を `None` に変える。

## トレードオフ

トラックは倍率 1.0 で 1 本あたり 18 px 高くなり、一画面に入るトラックの数が減る。
波形ビューは縦にスクロールでき、波形も同じだけ大きく見えるので、目盛りを減らすより情報を失わない。

ノードの選択の色が青から変わるので、今の見た目に慣れた人は一度戸惑う。
青を ON と選択の両方に使うと二つを太さだけで見分けることになるため、色を分ける。

ON のノードが多いグラフでは、青い枠が増え、エッジの青と同じ色が並ぶ。
どちらの青も「有効」を表すので、意味は食い違わない。

## 参考文献

- [root ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md)
- [root ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md)
- [root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)
- W3C, *Web Content Accessibility Guidelines (WCAG) 2.2*（達成基準 1.4.1、1.4.4、1.4.11）, https://www.w3.org/TR/WCAG22/
