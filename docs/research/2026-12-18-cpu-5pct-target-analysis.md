# リリースビルド 9.7% → 5% 以下削減に向けた詳細ホットスポット調査（2026-12-18）

## 概要

[ADR 0034](../adr/0034-metering-silence-skip-and-waveform-quad-rendering.md) 適用後の `./target/release/voxid-gui`（PID `79008`、コミット `ce6a9b6`）は `ps` 上で **9.7% CPU** であった。目標である **5% 程度以下** へ削減するため、`sample 79008 2` により残存ホットスポットを計測した。

残存 CPU 負荷の大半は以下の 2 点に集中していた [P1]。

1. **GPUI シーン構築負荷（計 36 サンプル）**: `BoundsTree::insert`（14）、`Window::paint_quad`（9）、`Scene::try_insert_primitive`（8）、`Primitive::clipped_bounds`（5）。波形キャンバスがバケット数そのまま（1 秒あたり数千個の `quad`）を `BoundsTree` へ挿入しているためである [P2]。
2. **メータリング 4×12 FIR（25 サンプル）**: `ChannelMeterState::process_sample`。[ADR 0034](../adr/0034-metering-silence-skip-and-waveform-quad-rendering.md) の無音しきい値（`1e-7` = -140 dBFS）では実機マイクの環境ノイズ（-70〜-40 dBFS）で高速パスに入らず、全サンプルで 4×12 FIR が動き続けている [P3]。

## 測定経路

```mermaid
flowchart TD
  App["./target/release/voxid-gui (PID 79008, 9.7% CPU)"] --> Sample["sample 79008 2 (2s, 1ms)"]
  Sample --> Gpu["GPUI BoundsTree/Scene: 36 samples"]
  Sample --> Meter["ChannelMeterState::process_sample: 25 samples"]
  Gpu -.-> Opt1["削減案1: 波形バケットを 2-3px 列単位へ間引き集約 + 非表示タブ時は描画スキップ"]
  Meter -.-> Opt2["削減案2: True Peak FIR をブロック最大振幅 >= 0.25 (-12 dBFS) 時のみ実行"]
```

## 環境と方法

- **基準コミット**: `ce6a9b6`（`main`）
- **対象プロセス**: `./target/release/voxid-gui`（PID `79008`、`9.7%` CPU）
- **計測コマンド**: `sample 79008 2 -mayDie -file /private/tmp/voxid_after_0034_sample.txt`

## 結果

| ホットスポット | サンプル数（2s） | 主因 | 削減案 |
| --- | ---: | --- | --- |
| `BoundsTree::insert` + `paint_quad` + `try_insert_primitive` + `clipped_bounds` | `36` | バケット全件（最大数千個/トラック）を個別 `quad` として毎フレーム挿入 | 描画幅 `w` に応じた 2〜3 px 列単位への min/max 集約（`<= ~300` 列）＋非波形タブ時は再描画スキップ |
| `ChannelMeterState::process_sample` | `25` | 環境ノイズ（`> 1e-7`）で 4×12 True Peak FIR が常時実行 | ブロック最大振幅 `< 0.25`（-12 dBFS 未満）時は True Peak FIR を省略し `sample_peak` を採用 |

## 限界

- 上記 2 施策適用後の CPU 使用率実測値（5% 前後への低下確認）は実装・リリースビルド再計測後に確定する。

## 参考文献

- [P1] Apple Inc., `sample` コマンド出力（PID `79008`, `./target/release/voxid-gui`, 2 秒）, `/private/tmp/voxid_after_0034_sample.txt`, 2026-12-18 参照.
- [P2] voxid リポジトリ, `paint_waveform_canvas`, コミット `ce6a9b6`, [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs), 2026-12-18 参照.
- [P3] voxid リポジトリ, `ChannelMeterState::process_sample`, コミット `ce6a9b6`, [crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs), 2026-12-18 参照.
