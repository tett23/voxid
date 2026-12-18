# ADR 0143: 波形カードヘッダの dBTP と LUFS 数値表示の等幅固定幅化

Status: accepted-pending

## 文脈

波形トラックカードのヘッダは、各トラックのトゥルーピーク値（`dBTP`）とラウドネス値（`LUFS`）をリアルタイムに数値表示している。
しかし、現行の描画実装ではプロポーショナルフォントと可変長の数値フォーマットをそのまま使用しているため、桁数や符号の有無が変わるたびに文字列全体の横幅が変化する。

その結果、数値が更新されるたびに `dBTP`、区切り記号 `|`、および `LUFS` の表示位置が左右に揺れ、視認性が低下している。
本 ADR では、値域 `-120.0..=+6.0` の範囲で値が変化しても文字列の横幅と各ラベルの位置が一切移動しない表示方式を定める。

## 調査した事項

`.worktrees/adr-proposals` の関連コードを調査し、以下の事実を確認した。

- **波形カードヘッダの現行描画**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L9960-L10035) の `render_waveform_track` は、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L10011-L10015) で `div().text_xs().text_color(rgb(TEXT_MUTED)).child(format!("{true_peak:.1} dBTP | {lufs:.1} LUFS"))` を描画している。フォントファミリーの指定はなく、GPUI の既定プロポーショナルフォントが使われている。
- **値のデータ元と初期値**: [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L377-L413) の `TrackWaveformHistory` は `true_peak_hold_dbtp: f32` と `lufs_display: f32` を保持し、既定値は `-60.0` である。履歴が存在しないトラックでも [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L9982) により `(-60.0, -60.0)` が渡される。
- **既存の等幅フォント指定の有無**: `crates/voxid-gui/src/` 配下で `font_family`、`Menlo`、および `monospace` を検索したところ、既存の指定は 0 件であった。

## 実装すること

### 1. 固定幅フォーマットと等幅フォントの適用

波形カードヘッダの `dBTP` と `LUFS` の数値表示を、固定桁幅の右揃えフォーマットと等幅フォントの組み合わせへ改める。
具体的には、フォーマットヘルパー関数 `format_meter_readout(true_peak: f32, lufs: f32) -> String` を導入し、`format!("{true_peak:>6.1} dBTP | {lufs:>6.1} LUFS")` によって両数値をそれぞれ 6 文字幅で右揃えする。

この文字列を保持する `div` 要素には `.font_family("Menlo")` を指定し、数字、符号 `-`、小数点 `.`、および空白文字の送り幅を完全に一致させる。
6 文字幅の右揃えと等幅フォントを併用することで、`-120.0`（6 文字）から `6.0`（先頭空白 3 文字 + 3 文字）までの全値域で文字列長が常に 25 文字に固定され、`dBTP`、`|`、および `LUFS` の水平座標が変動しなくなる。

### 2. GUI テストおよび単体テストの追加

フォーマット結果の文字数と区切り位置の不変性を検証する単体テストと、GPUI のテキストレイアウト幅が値変化に対して不変であることを検証する GUI テストを追加する。
テスト対象の値域は `-120.0..=+6.0` とし、符号変化、桁数変化（1 桁から 3 桁）、および境界値を含める。

## 実装しないこと

- 縦型メーターやノードエディタなど、波形カードヘッダ以外の数値表示に対するフォント変更（本 ADR の対象は波形カードヘッダの `dBTP` / `LUFS` 表示に限定する）。
- カスタム等幅フォントファイルのバイナリ同梱（OS 標準の `"Menlo"` を使用する）。

## 型とデータ構造

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に、波形カードヘッダの数値文字列を生成する純粋関数を追加する。

```rust
// crates/voxid-gui/src/app.rs
pub(crate) fn format_meter_readout(true_peak: f32, lufs: f32) -> String {
    format!("{true_peak:>6.1} dBTP | {lufs:>6.1} LUFS")
}
```

## 不変条件

- I1: `-120.0..=+6.0` の範囲にある任意の `true_peak` と `lufs` に対して、`format_meter_readout(true_peak, lufs)` が返す文字列の長さは常に 25 バイトである。
- I2: `-120.0..=+6.0` の範囲にある任意の `true_peak` と `lufs` に対して、`format_meter_readout(true_peak, lufs)` 内の `"dBTP"`、`"|"`、および `"LUFS"` の開始バイト位置は常に一定である（それぞれインデックス 7、12、21）。
- I3: 波形カードヘッダの `dBTP` / `LUFS` 表示要素は等幅フォント（`"Menlo"`）で描画され、`-120.0..=+6.0` の範囲で異なる値を渡したときのレイアウト横幅の差は 0.0 px（浮動小数点誤差 1e-3 px 未満）である。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `(-120.0, -120.0)` | `"-120.0 dBTP \| -120.0 LUFS"`（25 バイト） | I1, I2 |
| `(-60.0, -60.0)` | `" -60.0 dBTP \|  -60.0 LUFS"`（25 バイト） | I1, I2 |
| `(-19.8, -14.2)` | `" -19.8 dBTP \|  -14.2 LUFS"`（25 バイト） | I1, I2 |
| `(-1.0, 0.0)` | `"  -1.0 dBTP \|    0.0 LUFS"`（25 バイト） | I1, I2 |
| `(6.0, 6.0)` | `"   6.0 dBTP \|    6.0 LUFS"`（25 バイト） | I1, I2 |
| `(-120.0, -60.0)` と `(6.0, 0.0)` の描画幅比較 | 横幅の差が `1e-3` px 未満 | I3 |

## 受けいれ条件

- A1: `render_waveform_track` の `dBTP | LUFS` 表示要素が `.font_family("Menlo")` と `format_meter_readout(true_peak, lufs)` を用いて描画される。
- A2: `-120.0`、`-60.0`、`-19.8`、`0.0`、および `6.0` の各値で `dBTP`、`|`、および `LUFS` の水平位置が一致することを検証する単体テストおよび GUI テストがすべて通過する。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0143_i<番号>_<内容>` および `adr0143_a<番号>_<内容>` とする。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（単体テスト）:
  - `adr0143_i1_i2_format_meter_readout_fixed_width_and_label_offsets`: `-120.0`、`-60.0`、`-19.8`、`-1.0`、`0.0`、`6.0` の組み合わせに対して、文字列長 25 バイトと `"dBTP"`（位置 7）、`"|"`（位置 12）、`"LUFS"`（位置 21）の不変性を検証する。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) または `crates/voxid-gui/tests/`（GUI テスト）:
  - `adr0143_i3_a1_a2_waveform_header_meter_readout_monospace_width_stable`: GPUI ウィンドウ上で波形カードの `dBTP | LUFS` 要素を描画またはテキストレイアウト計測し、`-120.0` から `6.0` までの値変化で横幅が変化しないことを検証する。

## トレードオフ

`"Menlo"` を直接指定する方式は macOS 環境で確実に等幅フォントを適用でき、実装が最小限で済む。
一方で、将来 Windows や Linux を主要ターゲットに含める場合は、プラットフォーム別の等幅フォントフォールバック列（例: `"Consolas"` や `"DejaVu Sans Mono"`）へ拡張する必要がある。

## 参考文献

なし
