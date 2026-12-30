# 高負荷時の macOS の流れ供給スレッド試作

## 概要

[root ADR 0262](../adr/0262-move-audio-file-playback-out-of-daemon.md) と [root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) の実装前条件に沿い、macOS 27.0 arm64 の実機で通常利用者として 10 分間測定した。1 分負荷平均は測定区間の 61 標本で 274.2〜417.0 だった。実時間優先度の要求は成功し、測定間隔は最大 5.1 ms だった。[計測ログ](adr0267-platform/trial-600.txt) [負荷ログ](adr0267-platform/load.txt)

## 詳細

| 項目 | 結果 |
| --- | --- |
| 論理 CPU 数 | 10 |
| 負荷生成 | 260 スレッド、nice 10 |
| 測定時間と周期 | 600 秒、5 ms の待機 |
| 実時間スレッド | 119,884 間隔、最大 5.1 ms、10 ms 超は 0 回 |
| 通常優先度スレッド | 91,380 間隔、最大 69.6 ms、10 ms 超は 2,381 回 |
| メモリ固定 | 共有メモリ 49,152,000 bytes と曲用メモリ 536,870,912 bytes を同時に固定 |

[計測コード](adr0267-platform/legacy-macos-trial.c)は `mach_wait_until` で待ち、前回の起床からの間隔を記録する。実時間優先度は Mach の time constraint policy で要求した。メモリ固定の成否は起床間隔の測定前に確認し、曲用メモリは測定開始前に解放した。測定対象は試作スレッドの起床間隔である。

## 再現条件

[負荷生成コード](adr0267-platform/load.c)と計測コードをそれぞれ `clang -std=c11 -O2 -pthread` でビルドする。負荷生成を 260 スレッドで開始し、負荷プロセスの優先度を `renice 10` で下げる。1 分負荷平均が 250 に達した後に計測コードを引数 `600` で実行する。終了後は負荷生成のプロセスを停止する。

## 参考文献

- [root ADR 0262](../adr/0262-move-audio-file-playback-out-of-daemon.md) の「段階 1 の始めに確かめること」。
- [root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) の A2。
- [root ADR 0267](../adr/0267-protect-old-face-and-append-current-face.md) の「実装すること」。
