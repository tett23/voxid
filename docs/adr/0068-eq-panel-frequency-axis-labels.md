# ADR 0068: EQ パネル横軸への対数周波数目盛り線とラベルの表示

Status: superseded [{"part":"実装すること / 2. および 3. (eq-freq-axis の固定高 EQ_FREQ_AXIS_HEIGHT_PX = 16.0 と overflow_hidden、ならびにスケール無考慮の plan_eq_freq_axis_labels), 型とデータ構造 (EQ_FREQ_AXIS_HEIGHT_PX, plan_eq_freq_axis_labels)","by":["docs/adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md"]}]

## 文脈

voxid のメイン画面にある EQ パネルは `20 Hz`〜`20 kHz` の対数周波数軸でカーブを描画しているが、現状は `100 Hz`、`1 kHz`、`10 kHz` の縦線のみで数値ラベルを持たない。
そのため、利用者がカーブ上の点やバンドハンドルから対応する周波数を直感的に読み取れない。

加えて、EQ パネルの幅はウィンドウサイズや左右ペインの開閉に応じて変化するため、目盛りラベルを固定配置すると狭幅時に重なりや端の途切れが生じる。
全表示可能な幅では主要周波数をすべて見やすく並べつつ、幅が足りない場合は優先度に応じて安全に間引く規則が必要である。

さらに、カーブ領域は `eq_curve_bounds` を基準にバンドハンドルの選択とドラッグを行うため、横軸ラベルの追加で操作座標をずらしてはならない。
そこで本 ADR では、対数周波数変換を純粋関数へ集約したうえで、目盛り線とラベルの狭幅間引き規則および `eq_curve_bounds` を維持するレイアウトを定める。

## 調査した事項

`main` ブランチ（`9e6379a`）のソースコードおよび既存 ADR を確認し、以下の事実を確かめた。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L229-L231) は `EQ_MIN_FREQ_HZ = 20.0` と `EQ_MAX_FREQ_HZ = 20_000.0` を定義し、[L472-L476](../../crates/voxid/src/config.rs#L472-L476) は EQ パネル高さ定数 `EQ_PANEL_HEIGHT_MIN_PX = 160.0`、`EQ_PANEL_HEIGHT_MAX_PX = 420.0`、`EQ_PANEL_HEIGHT_DEFAULT_PX = 220.0` を定義している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L177-L195) の `sample_eq_curve_columns`、[L9692-L9718](../../crates/voxid-gui/src/app.rs#L9692-L9718) の `eq_curve_drag_params_from_norm`、[L9722-L9735](../../crates/voxid-gui/src/app.rs#L9722-L9735) の `eq_band_handle_norm_pos`、および [L9790-L9794](../../crates/voxid-gui/src/app.rs#L9790-L9794) の `paint_eq_curve_canvas` は、それぞれ独立して `EQ_MIN_FREQ_HZ.ln()` と `EQ_MAX_FREQ_HZ.ln()` による対数周波数変換を重複計算している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L202-L208) の配色定数は `BG_WINDOW = 0x111318`、`BG_PANEL = 0x181b22`、`BORDER_SUBTLE = 0x2c3240`、`TEXT_MUTED = 0xa0a8bc` である。`TEXT_MUTED` と `BG_PANEL` の WCAG 2.2 相対輝度コントラスト比は `7.24:1` であり、[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) が定める `4.5:1` 以上を満たす。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L7110-L7566) の `render_eq_panel` は、`eq-curve-box`（[L7195-L7313](../../crates/voxid-gui/src/app.rs#L7195-L7313)）の内部に `canvas(...).size_full()` のみを配置し、ペイントコールバック（[L7308](../../crates/voxid-gui/src/app.rs#L7308)）で `self.eq_curve_bounds`（[L603](../../crates/voxid-gui/src/app.rs#L603)）を記録する。`on_mouse_down`（[L7205-L7256](../../crates/voxid-gui/src/app.rs#L7205-L7256)）と `on_mouse_move`（[L7258-L7288](../../crates/voxid-gui/src/app.rs#L7258-L7288)）はこの `eq_curve_bounds` と `Self::eq_curve_norm_from_pos`（[L2265-L2281](../../crates/voxid-gui/src/app.rs#L2265-L2281)）を用いてバンド選択とドラッグ更新を行う。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L9751-L9806) の `paint_eq_curve_canvas` は、`+12.0` / `0.0` / `-12.0` dB の水平グリッド線（`0.0` dB は `BORDER_SUBTLE`、他は `0x202530`）と、`100.0` / `1000.0` / `10_000.0` Hz の 3 本の垂直グリッド線（`0x202530`）のみを `window.paint_quad` で描画している。
- [crates/voxid-gui/tests/adr0040_gui_eq_panel.rs](../../crates/voxid-gui/tests/adr0040_gui_eq_panel.rs#L56-L66) の `adr0040_i3_a3_gui_device_master_eq_switch_and_pipeline_reorder` は、`paint_eq_curve_canvas` が `window.paint_quad(` を呼び出し、`PathBuilder` と `paint_path` を含まないことを検査している。

## 実装すること

### 1. 対数周波数マッピング純粋関数の共通化

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に、周波数（Hz）と正規化 X 座標比率（`0.0..=1.0`）を相互変換する純粋関数 `eq_freq_to_norm_x` と `eq_norm_x_to_freq` を定義する。
`eq_freq_to_norm_x(freq_hz)` は、非有限入力に対して `0.0` を返し、有限入力は `[EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ]` へクランプしたうえで自然対数比 `((clamped.ln() - min_log) / (max_log - min_log)).clamp(0.0, 1.0)` を返す。
`eq_norm_x_to_freq(tx)` は、非有限入力に対して `EQ_MIN_FREQ_HZ` を返し、有限入力は `[0.0, 1.0]` へクランプしたうえで `(min_log + t * (max_log - min_log)).exp().clamp(EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ)` を返す。

既存の `sample_eq_curve_columns`、`eq_curve_drag_params_from_norm`、`eq_band_handle_norm_pos`、および `paint_eq_curve_canvas` の重複した対数計算をこれら二つの純粋関数へ置き換える。
これにより、周波数グリッド線、横軸ラベル、カーブサンプリング、ハンドル位置、およびドラッグ座標変換が同一の対数写像を共有する。

### 2. 主要周波数グリッド線と目盛りラベルの生成および間引き規則

EQ カーブ領域の対数横軸（`20.0`〜`20_000.0` Hz）における主要目盛りとして、次の 10 点（`EQ_FREQ_AXIS_TICKS`）を定義する。

| 周波数（Hz） | 表示ラベル | 種別 | 優先順位 | 配置基準 |
| --- | --- | --- | --- | --- |
| `20.0` | `20` | 主目盛り（左端） | `0` | 左端寄せ（`Left`） |
| `50.0` | `50` | 補助目盛り | `2` | 中央揃え（`Center`） |
| `100.0` | `100` | 主目盛り（10 の累乗） | `1` | 中央揃え（`Center`） |
| `200.0` | `200` | 補助目盛り | `3` | 中央揃え（`Center`） |
| `500.0` | `500` | 補助目盛り | `2` | 中央揃え（`Center`） |
| `1000.0` | `1k` | 主目盛り（10 の累乗） | `1` | 中央揃え（`Center`） |
| `2000.0` | `2k` | 補助目盛り | `3` | 中央揃え（`Center`） |
| `5000.0` | `5k` | 補助目盛り | `2` | 中央揃え（`Center`） |
| `10_000.0` | `10k` | 主目盛り（10 の累乗） | `1` | 中央揃え（`Center`） |
| `20_000.0` | `20k` | 主目盛り（右端） | `0` | 右端寄せ（`Right`） |

`paint_eq_curve_canvas` では、両端枠線と重なる `20.0` Hz と `20_000.0` Hz を除く 8 本の内部目盛り（`50`、`100`、`200`、`500`、`1k`、`2k`、`5k`、`10k` Hz）について、`gx = x0 + eq_freq_to_norm_x(freq) * w` の位置に幅 `1.0` px の垂直グリッド線を `window.paint_quad` で描画する。
主目盛り（`100`、`1k`、`10k` Hz）のグリッド線は `BORDER_SUBTLE`（`0x2c3240`）、補助目盛り（`50`、`200`、`500`、`2k`、`5k` Hz）のグリッド線は `0x202530` とし、既存の水平 dB グリッド線と同じ視認階層へ揃える。

一方、横軸ラベルの配置計画は純粋関数 `plan_eq_freq_axis_labels(axis_width_px: f32) -> Vec<EqAxisTickPlacement>` として切り出す。
各ラベルの推定描画幅は `label.len() as f32 * EQ_AXIS_CHAR_WIDTH_PX`（`EQ_AXIS_CHAR_WIDTH_PX = 7.0` px）とし、隣接する可視ラベル間の最小余白を `EQ_AXIS_LABEL_MIN_GAP_PX = 8.0` px（[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の補助表示余白基準 `gap_2` 相当）と定める。
判定手順は次のとおりとする。

1. `axis_width_px` が非有限または `<= 0.0` のときは空の `Vec` を返す。
2. 優先順位 `0` の両端ラベル（`"20"` と `"20k"`）を先に評価する。`"20"` は `[0.0, w_20]`、`"20k"` は `[axis_width_px - w_20k, axis_width_px]` に配置し、両端とも枠外へはみ出さないようにする。もし `"20"` すら収まらない場合は空の `Vec` を返し、`"20"` のみ収まり `"20k"` と最小余白 `8.0` px を保てない場合は `["20"]` のみを返して内部目盛りを置かない。
3. 続いて優先順位 `1`、`2`、`3` の順に（同一優先順位内は周波数昇順で）内部目盛りを評価する。各候補は `cx = eq_freq_to_norm_x(freq_hz) * axis_width_px` を中心として `[cx - lw * 0.5, cx + lw * 0.5]` の区間を取り、`left_px >= 0.0` かつ `right_px <= axis_width_px` であり、かつ既に採用済みの全区間と `EQ_AXIS_LABEL_MIN_GAP_PX` 以上の間隔を保つ場合のみ採用する。
4. 最後に採用済み要素を `freq_hz` 昇順へ並べて返す。

### 3. `eq_curve_bounds` 座標系を維持する横軸ラベル配置と配色

`render_eq_panel` では、`eq-curve-box` の内部へラベルを重ねるのではなく、`eq-curve-box` と新設の横軸帯 `eq-freq-axis` を縦積みするラッパー `curve_section` を設ける。
`curve_section` は `.w_full().flex_1().min_h(px(64.0)).flex().flex_col().gap(px(2.0))` とし、その上段に `eq-curve-box`（`.flex_1().min_h(px(EQ_CURVE_MIN_HEIGHT_PX))`、`EQ_CURVE_MIN_HEIGHT_PX = 48.0`）、下段に `eq-freq-axis`（`.w_full().h(px(EQ_FREQ_AXIS_HEIGHT_PX)).flex_shrink_0().px(px(1.0)).overflow_hidden()`、`EQ_FREQ_AXIS_HEIGHT_PX = 16.0`）を置く。

この構造により、`eq-curve-box` の内側にある `canvas` 矩形だけを記録する `self.eq_curve_bounds` は従来と完全に同じ座標系を保つ。
横軸ラベル帯へのクリックやホバーは `eq-curve-box` の外側に位置するため、ポインタ操作によるバンド選択とドラッグ判定が上下にずれたり誤反応したりしない。
また、`eq-freq-axis` に左右 `1.0` px のパディングを設けることで、`eq-curve-box` の `.border_1()` を除いた描画領域幅と横軸帯の内部幅が水平方向に一致する。

`render_eq_panel` 内で `plan_eq_freq_axis_labels` へ渡す `axis_width_px` は、`self.eq_curve_bounds` が記録済みのときはその `size.width` を用い、初回描画前の未記録時は `self.center_pane_bounds` の幅からパネル余白と枠線（`18.0` px）を引いた値、それも未記録のときは既定値 `320.0` px を用いる。
各ラベルは `eq-freq-axis` 内部の `.relative().w_full().h_full()` コンテナに `.text_xs().text_color(rgb(TEXT_MUTED))` で描画し、`Left` は `.absolute().left(px(0.0)).top_0()`、`Right` は `.absolute().right(px(0.0)).top_0()`、`Center` は `.absolute().left(px(p.left_px)).top_0().w(px(p.right_px - p.left_px)).flex().justify_center()` で配置する。
背景色 `BG_PANEL`（`0x181b22`）に対する `TEXT_MUTED`（`0xa0a8bc`）のコントラスト比は `7.24:1` であり、狭幅でも可読性を損なわない。

## 実装しないこと

- 縦軸（`-24 dB`〜`+24 dB` や HPF / LPF の `Q` 値）の数値ラベル追加。
- `EQ_MIN_FREQ_HZ`（`20.0`）、`EQ_MAX_FREQ_HZ`（`20_000.0`）、および `EQ_PANEL_HEIGHT_MIN_PX`（`160.0`）など既存定数範囲の変更。
- 横軸ラベルのクリックやドラッグによる周波数移動とバンド追加操作（`eq-freq-axis` は表示専用とする）。
- リアルタイム FFT スペクトラムアナライザの背景重畳描画。

## 型とデータ構造

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に次の定数、型、および純粋関数を追加する。

```rust
/// Minimum height of the EQ curve canvas container when paired with the frequency axis strip (ADR 0068).
pub const EQ_CURVE_MIN_HEIGHT_PX: f32 = 48.0;
/// Fixed height of the logarithmic frequency axis label strip below `eq-curve-box` (ADR 0068).
pub const EQ_FREQ_AXIS_HEIGHT_PX: f32 = 16.0;
/// Estimated character advance in CSS px for `text_xs()` EQ axis labels (ADR 0068).
pub const EQ_AXIS_CHAR_WIDTH_PX: f32 = 7.0;
/// Minimum horizontal gap in CSS px between adjacent visible EQ axis labels (ADR 0068).
pub const EQ_AXIS_LABEL_MIN_GAP_PX: f32 = 8.0;

/// Horizontal anchor alignment for an EQ frequency axis label (ADR 0068).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqAxisLabelAlign {
    Left,
    Center,
    Right,
}

/// Static specification of a logarithmic EQ frequency tick (ADR 0068).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqFreqTickSpec {
    pub freq_hz: f32,
    pub label: &'static str,
    pub is_major: bool,
    pub priority: u8,
    pub align: EqAxisLabelAlign,
}

/// Visible EQ frequency axis label placement for a given axis pixel width (ADR 0068).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqAxisTickPlacement {
    pub freq_hz: f32,
    pub label: &'static str,
    pub norm_x: f32,
    pub align: EqAxisLabelAlign,
    pub left_px: f32,
    pub right_px: f32,
    pub is_major: bool,
}

/// Canonical 1-2-5 logarithmic frequency ticks across `20 Hz..=20 kHz` (ADR 0068).
pub const EQ_FREQ_AXIS_TICKS: [EqFreqTickSpec; 10] = [
    EqFreqTickSpec { freq_hz: 20.0, label: "20", is_major: true, priority: 0, align: EqAxisLabelAlign::Left },
    EqFreqTickSpec { freq_hz: 50.0, label: "50", is_major: false, priority: 2, align: EqAxisLabelAlign::Center },
    EqFreqTickSpec { freq_hz: 100.0, label: "100", is_major: true, priority: 1, align: EqAxisLabelAlign::Center },
    EqFreqTickSpec { freq_hz: 200.0, label: "200", is_major: false, priority: 3, align: EqAxisLabelAlign::Center },
    EqFreqTickSpec { freq_hz: 500.0, label: "500", is_major: false, priority: 2, align: EqAxisLabelAlign::Center },
    EqFreqTickSpec { freq_hz: 1000.0, label: "1k", is_major: true, priority: 1, align: EqAxisLabelAlign::Center },
    EqFreqTickSpec { freq_hz: 2000.0, label: "2k", is_major: false, priority: 3, align: EqAxisLabelAlign::Center },
    EqFreqTickSpec { freq_hz: 5000.0, label: "5k", is_major: false, priority: 2, align: EqAxisLabelAlign::Center },
    EqFreqTickSpec { freq_hz: 10_000.0, label: "10k", is_major: true, priority: 1, align: EqAxisLabelAlign::Center },
    EqFreqTickSpec { freq_hz: 20_000.0, label: "20k", is_major: true, priority: 0, align: EqAxisLabelAlign::Right },
];

pub fn eq_freq_to_norm_x(freq_hz: f32) -> f32;
pub fn eq_norm_x_to_freq(tx: f32) -> f32;
pub fn plan_eq_freq_axis_labels(axis_width_px: f32) -> Vec<EqAxisTickPlacement>;
```

## 不変条件

- `I1`: `eq_freq_to_norm_x` と `eq_norm_x_to_freq` は、任意の入力に対してパニックせず有限値を返し、`[EQ_MIN_FREQ_HZ, EQ_MAX_FREQ_HZ]` と `[0.0, 1.0]` の間で狭義単調増加かつ互いに逆写像となる。
- `I2`: `plan_eq_freq_axis_labels(axis_width_px)` が返す要素集合は、`left_px >= 0.0` かつ `right_px <= axis_width_px` の範囲内に収まり、任意の連続する 2 要素間で `prev.right_px + EQ_AXIS_LABEL_MIN_GAP_PX <= next.left_px` を満たし、`freq_hz` の昇順に並ぶ。
- `I3`: `render_eq_panel` において `eq-freq-axis` は `eq-curve-box` の外側に配置されて `eq_curve_bounds` の座標系を変更せず、`paint_eq_curve_canvas` は `window.paint_quad` のみを使用して `PathBuilder` や `paint_path` を使わない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `freq_hz = 20.0`, `200.0`, `2000.0`, `20_000.0`, `f32::NAN` | `eq_freq_to_norm_x` は `0.0`, `1/3`, `2/3`, `1.0`, `0.0` を返し、有限値は `eq_norm_x_to_freq` で往復一致する | `I1` |
| `axis_width_px = 0.0`, `-10.0`, `f32::NAN` | `plan_eq_freq_axis_labels` は空の `Vec` を返しパニックしない | `I2` |
| `axis_width_px = 10.0`（`"20"` の幅 `14.0` px 未満） | `plan_eq_freq_axis_labels` は空の `Vec` を返しはみ出さない | `I2` |
| `axis_width_px = 36.0`（`"20"` と `"20k"` と余白の合計 `43.0` px 未満） | `"20"` のみ返り、`"20k"` や内部目盛りは追加されない | `I2` |
| `axis_width_px = 160.0`（狭幅） | `"20"`, `"100"`, `"1k"`, `"20k"` 等の優先目盛りのみが重なりなし、余白 `8.0` px 以上で返る | `I2` |
| `axis_width_px = 640.0`（通常幅） | 10 個の目盛りすべてが重複とクリップなしで昇順に返り、先頭は `Left`、末尾は `Right` 揃えとなる | `I2` |
| `eq-curve-box` 上でのポインタ座標 `(tx, ty)` | `eq_curve_norm_from_pos` と `eq_curve_drag_params_from_norm` および `eq_band_handle_norm_pos` が同一座標で往復一致し、`paint_eq_curve_canvas` は `paint_quad` のみを使う | `I3` |

## 受けいれ条件

- `A1`: `eq_freq_to_norm_x` と `eq_norm_x_to_freq` が境界値、非有限値、対数等間隔点（`20` / `200` / `2k` / `20k`）および既存の `sample_eq_curve_columns` / `eq_band_handle_norm_pos` / `eq_curve_drag_params_from_norm` と一致することを単体テストで確認できる。
- `A2`: `plan_eq_freq_axis_labels` がゼロ幅、極小幅、狭幅、通常幅で端のクリップ防止（`20` 左寄せと `20k` 右寄せ）と最小余白 `8.0` px 以上の間引きを維持することを単体テストで確認できる。
- `A3`: `render_eq_panel` が `eq-freq-axis` を `eq-curve-box` の外側下段へ備え、`eq_curve_bounds` のドラッグ判定をずらさず、`paint_eq_curve_canvas` が `window.paint_quad` のみで 8 本の内部周波数グリッド線を描画することを結合テストおよび GUI 実機操作で確認できる。

## テスト設計

単体テストは [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `#[cfg(test)]` モジュールへ追加し、結合テストは新規ファイル `crates/voxid-gui/tests/adr0068_eq_freq_axis.rs` に作成する。

- `adr0068_i1_a1_log_freq_mapping_roundtrip_and_clamping`: `eq_freq_to_norm_x` と `eq_norm_x_to_freq` について、端点（`20.0`, `20_000.0`）、等比中点（`200.0` -> `1/3`, `2000.0` -> `2/3`）、範囲外値、および `NaN` / `±Inf` のクランプ挙動を検証する。あわせて `eq_band_handle_norm_pos` と `eq_curve_drag_params_from_norm` の X 座標がこの変換と一致することを検証する（`I1`, `A1`）。
- `adr0068_i2_a2_freq_axis_labels_thinning_and_edge_clamping`: `plan_eq_freq_axis_labels` に対し、`0.0`, `-50.0`, `f32::NAN`, `10.0`, `36.0`, `160.0`, `320.0`, `480.0`, `640.0`, `1200.0` px の各幅で、昇順性、境界内収まり、最小余白 `EQ_AXIS_LABEL_MIN_GAP_PX` 以上の非重複、`20` 左寄せ、および `20k` 右寄せを検証する（`I2`, `A2`）。
- `adr0068_i3_a3_eq_panel_axis_strip_preserves_curve_bounds_and_paint_quad`: `include_str!("../src/app.rs")` で `render_eq_panel` が `eq-freq-axis` と `plan_eq_freq_axis_labels` を含み、`eq-curve-box` の外に `eq-freq-axis` を配置すること、および `paint_eq_curve_canvas` が `EQ_FREQ_AXIS_TICKS` と `eq_freq_to_norm_x` を参照して `window.paint_quad` のみ（`PathBuilder` / `paint_path` なし）で描画することを検証する。また `gpui::TestAppContext` 上で `eq_curve_norm_from_pos` と `eq_band_handle_norm_pos` の座標往復が従来の `Bounds<Pixels>` とズレなく一致することを検証する（`I3`, `A3`）。
- 手動確認（`A3`）: 実機 GUI を起動し、EQ パネルの幅を広くした状態（全 10 ラベル表示）とウィンドウを狭めた状態（`100` / `1k` 等へ間引きされ、`20` と `20k` が左右端で途切れない状態）を目視で確認する。あわせて、カーブ上のバンド点をドラッグした際にポインタ位置とハンドル位置が一致し、横軸ラベル領域のクリックでバンドが誤移動しないことを確認する。

## トレードオフ

横軸ラベルを `eq-curve-box` の内部ではなく外側の専用帯 `eq-freq-axis`（高さ `16.0` px）として分離するため、同じ EQ パネル全体の高さではカーブキャンバスの縦幅が `16.0` px 分だけわずかに狭くなる。
しかし、カーブ下端付近のバンドハンドル（`-24 dB` 付近や低 Q の HPF / LPF ハンドル）と周波数ラベルが重なって視認性とドラッグ操作性を損なう問題を防ぎ、既存の `eq_curve_bounds` 座標系を一切変更せずに済む利点が上回る。

また、各目盛りラベルから `"Hz"` 単位表記を省いて `"20"`〜`"20k"` の短縮表記とすることで、一般的な中央ペイン幅（`400`〜`500` px）でも `"10k"` と `"20k"` を同時に表示できる情報密度を優先している。
ラベル幅の算出にはフォント計測コールバックではなく固定の近似文字幅 `EQ_AXIS_CHAR_WIDTH_PX = 7.0` px を用いるため、レイアウト確定前の純粋関数単体で間引きロジックを決定論的にテストできる一方、極端に大きなフォント倍率環境では最小余白 `8.0` px が緩衝材として機能する前提となる。

## 参考文献

- [ADR 0040: デバイス別・マスターパラメトリック EQ パネルとノイズ抑制・パイプライン管理](0040-device-and-master-eq-panel-and-denoiser.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0057: EQ の急峻な HPF/LPF スロープ対応および直接操作 UI の導入](0057-eq-steep-hpf-lpf-slope-and-direct-controls.md)
- [ADR 0060: メインペイン・EQ パネル・下部 BGM/SE デッキの高さドラッグ調整スプリッタ](0060-draggable-main-pane-height-splitters.md)
