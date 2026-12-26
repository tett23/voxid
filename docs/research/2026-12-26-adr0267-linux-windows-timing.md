# Linux と Windows の高負荷時の流れ供給スレッド試作

## 概要

[root ADR 0262](../adr/0262-move-audio-file-playback-out-of-daemon.md) と [root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) の実装前試作を、指示者の指定に従い Linux と Windows の GitHub Actions ランナーで実行した。各 OS で通常利用者から常時 runnable の負荷スレッドを 250 本起動し、別スレッドの起床間隔を 600 秒間測定した。最大間隔は Linux で 131.081 ms、Windows で 5.842 ms だった。両 OS とも通常利用者ではメモリ全量の固定が失敗した。

## 計測結果

| 条件 | Linux x86_64 | Windows x86_64 |
| --- | ---: | ---: |
| 論理 CPU 数 | 4 | 4 |
| 利用者 | ランナーの通常ユーザー UID 1001 | 測定用に作成した標準ユーザー |
| 負荷生成 | 250 スレッド | 250 スレッド |
| 最大の起床間隔 | 131.081 ms | 5.842 ms |
| 測定間隔の数 | 112,156 | 113,433 |
| 実時間優先度 | `SCHED_FIFO` が EPERM | MMCSS の `Pro Audio` が成功 |
| 共有メモリ 49,152,000 bytes の固定 | `mlock` が ENOMEM | `VirtualLock` が 1453 |
| 曲用メモリ 536,870,912 bytes の固定 | `mlock` が ENOMEM | `VirtualLock` が 1453 |

Linux の測定開始直後は 258 タスクが runnable で、終了直後の 1 分負荷平均は 255.89 だった。Windows は POSIX の負荷平均を使えないため、同じコードで 250 個の runnable スレッドを作ったことを条件とした。[実行ログ](https://github.com/tett23/voxid/actions/runs/51891172250)

起床間隔は両 OS で 1 秒以下の条件を満たした。Linux のスレッドは実時間優先度を得られなかったが、起床間隔は条件内だった。メモリ全量の固定が失敗したため、Linux と Windows では流れ、鳴っている曲、ほかの曲の順で固定できる範囲を使い、残余を診断に示す分岐を実装する。macOS の結果は[別の実機記録](2026-12-26-adr0267-macos-timing.md)にある。

## 再現条件

[試作コード](adr0267-platform/ci-probe.rs)を `rustc --edition 2024 -O` でビルドし、引数 `250 600` で実行する。Windows では実行時に作った標準ユーザーの資格情報で測定プロセスを起動した。CI では [検証ブランチの 0842835](https://github.com/tett23/voxid/commit/0842835) にあるワークフローを使った。測定対象はホスト型ランナー上での試作スレッドの起床間隔である。

## 参考文献

- [root ADR 0262](../adr/0262-move-audio-file-playback-out-of-daemon.md) の「段階 1 の始めに確かめること」。
- [root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) の A2。
