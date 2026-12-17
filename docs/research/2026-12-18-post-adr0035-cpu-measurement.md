# [ADR 0035](../adr/0035-waveform-column-decimation-and-true-peak-threshold.md) 適用後の CPU 使用率・プロファイラ実測調査（2026-12-18）

## 概要

[ADR 0035](../adr/0035-waveform-column-decimation-and-true-peak-threshold.md) 適用後の `./target/release/voxid-gui`（PID `44569`、コミット `21f658f`）について、`top` と `sample` で現在の CPU 消費を再計測した。

- `top -l 2 -s 1 -pid 44569` の実測値は **2.0% CPU**（メモリ `74M`）であった [P1]。
- `sample 44569 2` の `Sort by top of stack, same collapsed` では、`ChannelMeterState::process_sample` が 5 サンプル未満となり上位から消滅し、残存サンプルの大部分（49 サンプル中 41 サンプル）は GPUI の `paint_quad` / `BoundsTree::insert` / `Scene` 挿入であった [P1]。

## 測定経路

```mermaid
flowchart TD
  App["./target/release/voxid-gui (PID 44569)"] --> Top["top -l 2 -s 1: 2.0% CPU, 74M"]
  App --> Sample["sample 44569 2: 計 49 アクティブサンプル"]
  Sample --> Gpui["GPUI BoundsTree/paint_quad/Scene: 41 samples"]
  Sample --> Meter["LevelMeter::process_frames: 8 samples (process_sample < 5)"]
```

## 環境と方法

- **基準コミット**: `21f658f`（`main`）
- **対象プロセス**: `./target/release/voxid-gui`（PID `44569`）
- **計測コマンド**:
  - `top -l 2 -s 1 -pid 44569 -stats pid,cpu,mem`
  - `sample 44569 2 -mayDie -file /private/tmp/voxid_10pct_sample.txt`

## 結果

| 項目 | 指標と単位 | [ADR 0034](../adr/0034-metering-silence-skip-and-waveform-quad-rendering.md) 後 (PID `79008`) | [ADR 0035](../adr/0035-waveform-column-decimation-and-true-peak-threshold.md) 後 (PID `44569`) | 差 | 生ログ |
| --- | --- | ---: | ---: | ---: | --- |
| 定常 CPU 使用率 | `%CPU` | `9.7%`（`ps`） | `2.0%`（`top`） | `-7.7 pt` | セッション内 `top` 出力 |
| `ChannelMeterState::process_sample` | サンプル数（2s） | `25` | `< 5`（上位圏外） | `-20+` | `/private/tmp/voxid_10pct_sample.txt` |
| GPUI `BoundsTree` / `paint_quad` / `Scene` | サンプル数（2s） | `36` | `41`（`15 + 12 + 9 + 5`） | `+5` | `/private/tmp/voxid_10pct_sample.txt` |

## 詳細と考察

1. **メータリング負荷の解消**: [ADR 0035](../adr/0035-waveform-column-decimation-and-waveform-quad-rendering.md)（[正: ADR 0035](../adr/0035-waveform-column-decimation-and-true-peak-threshold.md)）により、`ChannelMeterState::process_sample` は 25 サンプルから 5 サンプル未満へ減少し、定常 CPU 使用率は `2.0%` まで低下した [P1]。
2. **アクティビティモニタ等との差異要因**: もしアクティビティモニタ上で 10% 近く表示される瞬間がある場合、ウィンドウ操作・マウス移動・複数トラック同時表示で `paint_waveform_canvas` が列あたり最大 6 個の `quad`（L/R の塗り + ピークキャップ + ブリッジ）を生成して `BoundsTree::insert`（15 サンプル）が走る区間、または `-12 dBFS` 以上の音声入力中の集計窓が影響していると考えられる。さらに下げる余地としては、`WAVEFORM_COLUMN_STEP_PX` を `4.0 px` へ広げ、列あたり L/R 各 1 個の `quad` のみに簡素化する施策が有効である。

## 限界

- `sample` は 2 秒間のサンプリングであり、ユーザが 10% を観測した瞬間の操作（リサイズ、ノードエディタ操作、大音量入力など）とは条件が異なる可能性がある。

## 参考文献

- [P1] Apple Inc., `top` および `sample` コマンド出力（PID `44569`, `./target/release/voxid-gui`, 2 秒）, `/private/tmp/voxid_10pct_sample.txt`, 2026-12-18 参照.
