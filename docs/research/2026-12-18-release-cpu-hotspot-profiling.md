# voxid-gui リリースビルド CPU ホットスポット性能調査（2026-12-18）

## 概要

[ADR 0033](../adr/0033-gui-conditional-redraw-and-30fps-throttle.md)（30 fps スロットリングおよび条件付き再描画）適用後の `voxid-gui` リリースビルド（PID `20008`、コミット `ffbdec5`）において、実機オーディオ稼働時の CPU 使用率（`ps` 上で `10.3%`）の主な消費箇所を `sample` により計測した。

非アイドル時のスタック上位は、[crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs) の BS.1770 / True Peak メータリング（`ChannelMeterState::process_sample` 46 サンプル、`LevelMeter::process_frames` 8 サンプル、計 54 サンプル）と、GPUI の CPU パスラスタイザ（`Binner::find_spans` 9 サンプル、`Binner::merge_cells` 8 サンプル、`BoundsTree::insert` 6 サンプル、計 23 サンプル）であった [P1][P2]。

一方、無音ブロック入力時の最適化後ベンチマークおよび `quad` 化後の実測値はまだ取得しておらず、削減効果の見積もりは仮説にとどまる。

## 測定経路

```mermaid
flowchart TD
  Live["実機オーディオ稼働中の voxid-gui"] --> Debug["ベースライン: debug ビルド (PID 17142 / 7936)"]
  Live --> Release["比較対象: release ビルド (PID 20008, ADR 0033 適用済み)"]
  Debug --> SampleD["ps / sample (1s, 1ms 間隔)"]
  Release --> SampleR["ps / sample (2s, 1ms 間隔)"]
  SampleR --> Hyp["仮説: メータリング無音スキップ・波形 GPU quad 化で数%台へ削減"]
```

## 環境と方法

- **基準コミット**: `ffbdec5`（`main`）
- **OS**: macOS（Apple Silicon `aarch64-apple-darwin`）
- **対象バイナリ**:
  - ベースライン（debug, [ADR 0033](../adr/0033-gui-conditional-redraw-and-30fps-throttle.md) 前）: `./target/debug/voxid-gui`（PID `17142`）
  - ベースライン（debug, [ADR 0033](../adr/0033-gui-conditional-redraw-and-30fps-throttle.md) 後）: `./target/debug/voxid-gui`（PID `7936`）
  - 比較対象（release, [ADR 0033](../adr/0033-gui-conditional-redraw-and-30fps-throttle.md) 後）: `cargo build --release -p voxid-gui --features native-window` でビルドした `./target/release/voxid-gui`（PID `20008`）
- **入力・稼働条件**: `config.toml` 上で `System Audio`、`Steinberg UR22mkII`、および `FOSTEX USB AUDIO HP-A4` が有効（48,000 Hz、256 フレーム）
- **計測コマンド**:
  - `sleep 3 && ps -o pid,%cpu,%mem,command -p 20008`
  - `sample 20008 2 -mayDie -file /private/tmp/voxid_release_sample.txt`

## 結果

| ケース | 指標と単位 | 反復数 | ベースライン (debug) | 比較対象 (release) | 差 | 生ログ |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| プロセス全体 CPU 使用率 | `%CPU`（`ps`） | 1 | `82.7%`（PID `17142`） | `10.3%`（PID `20008`） | `-72.4 pt` | セッション内 `ps` 出力 |
| メータリング処理 (`process_sample` + `process_frames`) | サンプル数（`sample` 2s） | 1 | — | `54`（`46 + 8`） | — | `/private/tmp/voxid_release_sample.txt` |
| GPUI パスラスタイザ (`Binner` + `BoundsTree`) | サンプル数（`sample` 2s） | 1 | — | `23`（`9 + 8 + 6`） | — | `/private/tmp/voxid_release_sample.txt` |

## 詳細と再現

### 1. 観察事実: BS.1770 / True Peak メータリング（54 サンプル）

`sample 20008 2` の `Sort by top of stack, same collapsed` において、`voxid::metering::ChannelMeterState::process_sample` が 46 サンプル、`LevelMeter::process_frames` が 8 サンプルを占めた [P1]。

ソースコードを確認したところ、[crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs#L169-L235) では、入力サンプルごとに K-weighting 2 段 Biquad（`f64`）と 4×12 タップ FIR による 4 倍オーバーサンプリング True Peak 検出（毎回 `% 12` 剰余演算を含む）を無音フレームかどうかにかかわらず実行している [P2]。

### 2. 観察事実: GPUI CPU パスラスタイザ（23 サンプル）

同じく `Sort by top of stack, same collapsed` において、`gpui::path_winding::Binner::find_spans` が 9 サンプル、`Binner::merge_cells` が 8 サンプル、`gpui::bounds_tree::BoundsTree::insert` が 6 サンプルを占めた [P1]。

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `paint_waveform_canvas` が `PathBuilder` による多角形エンベロープ塗りつぶしと輪郭描画を毎更新フレームで生成しているため、GPUI が CPU 上でパス分割およびバウンズツリー挿入を行っている [P3]。

### 3. 解釈と削減案（仮説）

1. **メータリングの無音スキップ・FIR リング最適化**: ブロック内の最大絶対値が無音しきい値以下（例: `== 0.0`）または低振幅域のとき 4×12 タップ True Peak FIR を省略し、FIR リングも `% 12` 剰余なしの二重バッファまたはアンロール化することで、オーディオスレッドおよびメータリング負荷を大幅に削減できると見込まれる。
2. **波形エンベロープの GPU `quad` 化**: `paint_waveform_canvas` の `PathBuilder` 多角形塗りを `window.paint_quad` によるバケット単位の縦帯描画へ置き換えることで、GPUI の CPU `path_winding` 負荷をほぼゼロにできると見込まれる。

## 限界

- debug ビルド（1 秒サンプリング）と release ビルド（2 秒サンプリング）は計測時間が異なり、音声入力の瞬時有無も完全には固定していない。
- 上記 2 つの最適化案を適用した場合の実測値は未計測であり、実際に着手する場合は [ADR](../adr/) 策定後に `docs/benchmarks/` へ前後比較を記録する必要がある。

## 参考文献

- [P1] Apple Inc., `sample` コマンド出力（PID `20008`, `./target/release/voxid-gui`, 2 秒, 1 ms 間隔）, `/private/tmp/voxid_release_sample.txt`, 2026-12-18 参照.
- [P2] voxid リポジトリ, `ChannelMeterState::process_sample` および `TruePeakDetector::process_sample`, コミット `ffbdec5`, [crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs#L169-L235), 2026-12-18 参照.
- [P3] voxid リポジトリ, `paint_waveform_canvas` および [ADR 0033](../adr/0033-gui-conditional-redraw-and-30fps-throttle.md), コミット `ffbdec5`, [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs), 2026-12-18 参照.
