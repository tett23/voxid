# ADR 0028: 波形モニター右側の縦型ステレオレベルメーター

Status: accepted-pending

## 文脈

[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) と [ADR 0006](0006-level-and-loudness-metering.md) により、中央ペインの 2D 波形ビューには各チャンネルの L/R Peak・RMS 波形、True Peak（dBTP）、Momentary LUFS、および CLIP 表示が実装されている。

しかし、現在の [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_waveform_track` は、横長の波形キャンバスとヘッダーの数値テキスト（`dBTP | LUFS` および `CLIP` バッジ）のみを描画しており、UI モックアップ（`voxid_ui_mockup`）で波形モニターの右側に配置されている縦型ステレオレベルメーター対（`In L/R` と `Out L/R`）が欠けている。

利用者がミキサー調整中に瞬時の左右バランス、ヘッドルーム、ピークホールド、およびクリップ発生を直感的に視認できるようにするため、波形キャンバスの右隣にコンパクトな縦型ステレオレベルメーター対と dBFS スケールを追加する方針を本 ADR で定める。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_waveform_track`（4422〜4610 行目）は、トラックヘッダーに `true_peak_hold_dbtp`、`lufs_display`、および `clip_latched` の `CLIP` ボタンを表示し、その下に `w_full().h(px(72.0))` の `gpui::canvas` で波形のみを描画している。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `WaveformBucket`（263〜273 行目）は、`peak_l_linear`、`peak_r_linear`、`rms_l_linear`、`rms_r_linear`、`true_peak_dbtp`、`lufs_momentary`、および `clipped` を保持している。
- 同ファイルの `TrackWaveformHistory`（276〜283 行目）は、直近最大 1000 バケットの履歴とともに `true_peak_hold_dbtp`（初期値 `-60.0`）、`lufs_display`、および `clip_latched` を保持している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) には `ACCENT_GREEN`（`0x22c55e`）、`ACCENT_AMBER`（`0xf59e0b`）、`ACCENT_RED`（`0xef4444`）、および `WAVE_PEAK_L`（`0x38bdf8`）などの色定数が定義されており、`window.paint_quad(quad(...))` による描画は Native と WASM の両ターゲットで共通に動作する。

## 実装すること

本 ADR では、波形モニター右側の縦型ステレオレベルメーター描画と、dBFS 値からメーター高さ比率への純粋変換ヘルパーの 2 点を実装する。

### 1. 縦型ステレオレベルメーター対の描画

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_waveform_track` において、波形キャンバスを左側の `flex_1()` 領域に配置し、その右側にコンパクトな縦型ステレオレベルメーター領域を横並び（`flex().flex_row()`）で配置する。

メーター領域は、`In L/R` と `Out L/R`（チャンネルの入力/プリフェーダー側とポスト/出力側、または選択トラック L/R とマスター出力 L/R）のステレオペアを表示し、各バーは `gpui::canvas` と `quad` を用いて Native と WASM で同一に描画する。

各メーターには以下の要素を含める。

- **dBFS 目盛り**: `0`, `-3`, `-6`, `-12`, `-18`, `-24`, `-36`, `-48` dBFS の目盛り線とラベルを配置する。
- **RMS / Peak バー**: 下端（`-48.0 dBFS`）から現在レベルまでのバーを描画し、安全域（緑、`ACCENT_GREEN` 系）、注意域（黄、`ACCENT_AMBER` 系）、および高レベル域（赤、`ACCENT_RED` 系）の段階色分けまたはグラデーションで視認性を確保する。
- **ピークホールドティック**: `true_peak_hold_dbtp` または保持中のピーク値に対応する高さへ 1〜2 px の水平ティックを描画する。
- **クリップインジケーター**: `clip_latched` が `true` または `db >= 0.0` のとき、メーター上端のクリップ領域を赤色（`ACCENT_RED`）で点灯させる。

### 2. 純粋な dBFS 比率変換ヘルパー

`crates/voxid-gui/src/` に純粋関数 `meter_db_to_ratio(db: f32) -> f32` を追加する。

この関数は、入力 `db` を `[-48.0, 0.0]` dBFS の範囲にクランプし、`-48.0` を `0.0`、`0.0` を `1.0` とする `[0.0, 1.0]` の正規化比率へ線形またはセグメント補間なしで単調写像する（`((db.clamp(-48.0, 0.0) + 48.0) / 48.0)`、ただし `NaN` や `-inf` に対しても安全に `0.0` を返す）。

リニア振幅値からの変換が必要な場合は、`20.0 * linear.max(1e-6).log10()` により dBFS へ変換したうえで `meter_db_to_ratio` を適用する。

## 実装しないこと

- オーディオスレッド側の DSP 計算式（[ADR 0006](0006-level-and-loudness-metering.md)）や `WaveformBucket` のバイナリレイアウトの変更。
- 物理デバイスやサードパーティ製ハードウェアメーターの正確な弾道（PPM/VU）エミュレーション。本 ADR では dBFS ベースのピーク・RMS 表示に限定する。
- マスター出力専用ウィンドウの別新規作成。

## 型とデータ構造

`crates/voxid-gui/src/` に追加する純粋関数と表示用パラメータの最小構成は次のとおりである。

```rust
/// メーター表示下限 (dBFS)
pub const METER_MIN_DB: f32 = -48.0;
/// メーター表示上限 (dBFS)
pub const METER_MAX_DB: f32 = 0.0;
/// dBFS 目盛り位置
pub const METER_SCALE_TICKS_DB: [f32; 8] = [0.0, -3.0, -6.0, -12.0, -18.0, -24.0, -36.0, -48.0];

/// dBFS 値を [0.0, 1.0] の縦型メーター高さ比率へ写像する。
pub fn meter_db_to_ratio(db: f32) -> f32 {
    if db.is_nan() {
        return 0.0;
    }
    let clamped = db.clamp(METER_MIN_DB, METER_MAX_DB);
    ((clamped - METER_MIN_DB) / (METER_MAX_DB - METER_MIN_DB)).clamp(0.0, 1.0)
}
```

## 不変条件

- `I1`: `meter_db_to_ratio(db)` は任意の有限浮動小数点数、`±inf`、および `NaN` に対して常に `[0.0, 1.0]` の有限値を返し、`-48.0` 以下では `0.0`、`0.0` 以上では `1.0` を返す。
- `I2`: 任意の `a <= b`（どちらも有限値）に対して `meter_db_to_ratio(a) <= meter_db_to_ratio(b)` が成り立つ（単調非減少性）。
- `I3`: `METER_SCALE_TICKS_DB` の各目盛り値 `0, -3, -6, -12, -18, -24, -36, -48` dBFS は `meter_db_to_ratio` により厳密に狭義単調減少の比率（`1.0 > ... > 0.0`）へ写像され、`clip_latched == true` のときはクリップインジケーター状態が有効になる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `db = f32::NAN` または `f32::NEG_INFINITY` または `-60.0` | `0.0` を返す | `I1` |
| `db = -48.0` | `0.0` を返す | `I1, I3` |
| `db = -24.0` | `0.5` を返す | `I1, I2` |
| `db = 0.0` または `+3.0` または `f32::INFINITY` | `1.0` を返す | `I1` |
| `a = -36.0, b = -12.0` | `ratio(a) < ratio(b)` が成り立つ | `I2, I3` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで `meter_db_to_ratio` の境界値（`NaN`, `-inf`, `-48.0`, `-24.0`, `0.0`, `+6.0`, `+inf`）および単調性が検証される。
- `A2`: `render_waveform_track` において、波形キャンバスの右隣に `In L/R` と `Out L/R` の縦型ステレオレベルメーター対、dBFS 目盛り（`0, -3, -6, -12, -18, -24, -36, -48`）、ピークホールドティック、およびクリップインジケーターが `gpui::canvas` / `quad` で描画される。
- `A3`: `cargo check --workspace` および `cargo test -p voxid-gui` が通り、WASM ビルドターゲット（`wasm32-unknown-unknown`）でも条件コンパイルの破綻なくコンパイルできる。

## テスト設計

- `adr0028_i1_meter_db_to_ratio_clamps_bounds_and_handles_non_finite`: `-60.0`, `-48.0`, `-24.0`, `0.0`, `+6.0`, `f32::NEG_INFINITY`, `f32::INFINITY`, `f32::NAN` の各入力で `I1` を検証する。
- `adr0028_i2_i3_meter_db_to_ratio_is_monotonic_across_scale_ticks`: `METER_SCALE_TICKS_DB` の全 8 点を順に評価し、比率が `[0.0, 1.0]` に収まりかつ狭義単調減少であることを検証する（`I2`, `I3`）。
- `adr0028_a1_a2_a3_gui_compile_and_meter_unit_tests`: `cargo test -p voxid-gui` によりユニットテストを実行し、Native/WASM 双方でコンパイルと目視確認（ピークホールドティックとクリップ点灯）を行う。

## トレードオフ

dBFS 比率変換を対数 dB 軸上の線形写像（`-48.0..=0.0` を `0.0..=1.0` に均等割り）とすることで、実装が単純かつ目盛り計算が予測可能になる一方、`-48` dB 未満の微小信号はメーター上で非表示（`0.0`）となる。
ただし、波形本体がリニア振幅で低レベルまで可視化しているため、実用上の視認性は損なわれない。

`gpui::canvas` と `quad` のみでメーターを描画するため、外部描画クレートへの依存を増やさず Native と WASM で同一の描画コードを維持できる。

## 参考文献

- [ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
- [ADR 0006: コアライブラリのレベルメーターとラウドネスメーターの DSP](0006-level-and-loudness-metering.md)
