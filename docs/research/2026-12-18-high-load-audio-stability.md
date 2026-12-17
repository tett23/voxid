# 高負荷時の音声安定性および [ADR 0034](../adr/0034-metering-silence-skip-and-waveform-quad-rendering.md) 適用後性能検証（2026-12-18）

## 概要

[ADR 0034](../adr/0034-metering-silence-skip-and-waveform-quad-rendering.md)（メータリング無音スキップ・24 要素二重リングおよび波形 GPU `quad` 描画）を適用した `voxid-gui` リリースビルド（PID `79008`、コミット `ce6a9b6`）について、実機オーディオ稼働中の CPU 使用率と高負荷時の音声処理安定性を計測した。

- `./target/release/voxid-gui`（PID `79008`）の CPU 使用率は **9.7%**（メモリ `0.2%`、RSS `116,031,488 B`）であった（適用前のリリースビルドは `10.3%`）。
- 4 コア CPU 負荷（`yes >/dev/null` × 4 プロセス）を並行実行した状態での `voxid perf report` では `overruns=0`、`dropped_samples=0`、`audio_rt_allocs=0` であった。ただし、ライブ実機コールバック経路（`DirectCallbackProcessor`）では `Blocks: total=0` と表示され、実機コールバックのブロック別ヒストグラムはオフラインの `voxid perf bench` で補完した。
- `./target/release/voxid perf bench --blocks 20000`（48,000 Hz / 128 フレーム）では、`total=20000`、`budget=2666667 ns` に対して `p99_upper=2047 ns`、`overruns=0`、`audio_rt_allocs=0` であった [P1]。

## 測定経路

```mermaid
flowchart TD
  App["./target/release/voxid-gui (PID 79008)"] --> Ps["ps 計測: 9.7% CPU"]
  Stress["4 コア CPU 負荷 (yes x 4)"] --> Ipc["./target/release/voxid perf report"]
  Bench["./target/release/voxid perf bench --blocks 20000"] --> Hist["BlockTimeHistogram: p99_upper=2047 ns, overruns=0"]
```

## 環境と方法

- **基準コミット**: `ce6a9b6`（`main`）
- **OS**: macOS（Apple Silicon `aarch64-apple-darwin`）
- **ビルド**: `cargo build --release -p voxid-gui --features native-window` および `cargo build --release -p voxid-cli`
- **実機オーディオ構成**: `config.toml` 上で `System Audio`、`Steinberg UR22mkII`、および `FOSTEX USB AUDIO HP-A4` が有効（48,000 Hz、256 フレーム）
- **計測コマンド**:
  - `sleep 3 && ps -o pid,%cpu,%mem,command -p 79008`
  - `./target/release/voxid perf reset && ./target/release/voxid perf enable` 後に `yes >/dev/null` を 4 プロセス並列実行し、`./target/release/voxid perf report` を取得
  - `./target/release/voxid perf bench --blocks 20000`

## 結果

| ケース | 指標と単位 | 反復数 | ベースライン ([ADR 0034](../adr/0034-metering-silence-skip-and-waveform-quad-rendering.md) 前) | 比較対象 ([ADR 0034](../adr/0034-metering-silence-skip-and-waveform-quad-rendering.md) 後) | 差 | 生ログ |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| リリースビルド CPU 使用率 | `%CPU`（`ps`） | 1 | `10.3%`（PID `20008`） | `9.7%`（PID `79008`） | `-0.6 pt` | セッション内 `ps` 出力 |
| 4 コア高負荷時 `voxid perf report` | `overruns` / `audio_rt_allocs` | 1 | — | `0` / `0`（`Blocks: total=0`） | — | セッション内 `perf report` 出力 |
| `perf bench --blocks 20000` | `p99_upper`（ns） / `overruns` | 20000 | — | `2047 ns` / `0`（予算 `2666667 ns`） | — | セッション内 `perf bench` 出力 |

## 詳細と再現

1. **CPU 使用率の推移**:
   - debug ビルド（[ADR 0033](../adr/0033-gui-conditional-redraw-and-30fps-throttle.md) 適用前）: `82.7%`
   - release ビルド（[ADR 0033](../adr/0033-gui-conditional-redraw-and-30fps-throttle.md) 適用後）: `10.3%`
   - release ビルド（[ADR 0034](../adr/0034-metering-silence-skip-and-waveform-quad-rendering.md) 適用後）: `9.7%`
2. **高負荷耐性**:
   - `voxid perf bench --blocks 20000` では、128 フレーム（48,000 Hz、予算 `2,666,667 ns`）の 20,000 ブロック処理において `p99_upper` が `2,047 ns`（約 `2.05 µs`、予算比約 0.08%）に収まり、`overruns=0` かつ `audio_rt_allocs=0` を維持した [P1]。
   - 4 コア分の CPU 負荷を並列実行した状態でも `voxid-gui` デーモンはクラッシュや IPC タイムアウトを起こさず `perf report` に応答し、`dropped_samples=0`・`audio_rt_allocs=0` を維持した [P1]。

## 限界

- 現在の `DirectCallbackProcessor` 経路では `AudioEngineRuntime` 側の `BlockTimeHistogram` が直接更新されないため、実機 4 コア負荷中の `perf report` は `Blocks: total=0` となった。実機 CoreAudio コールバック内の実測ヒストグラム取得および聴感上の音切れ確認は、今後の実機検証課題として残る。

## 参考文献

- [P1] voxid CLI 実行結果, `./target/release/voxid perf report` および `./target/release/voxid perf bench --blocks 20000`, コミット `ce6a9b6`, 2026-12-18 参照.
- [P2] voxid リポジトリ, [2026-12-18-release-cpu-hotspot-profiling.md](2026-12-18-release-cpu-hotspot-profiling.md), コミット `bb19f14`, 2026-12-18 参照.
