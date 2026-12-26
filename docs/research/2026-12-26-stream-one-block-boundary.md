# 切り替えまで残り 1 ブロックの境界

[root ADR 0262](../adr/0262-move-audio-file-playback-out-of-daemon.md) の「1 ブロック前まで」を等号を含む条件として実装した。古い面にサンプルが残っていれば、読了位置に 1 ブロックを足した値が切り替え位置と等しい場合も準備からやり直す。古い面の末尾で切り替える場合は公開を進める。

[有限モデル](2026-12-26-stream-face-and-envelope-model-check.md)の `PCheck` を同じ境界にした[差分](adr0267-stream-switch/one-block-boundary.patch)を使い、TLC 2.19 で再検査した。

| 構成 | Generated states | Distinct states | 深さ | 結果 |
| --- | ---: | ---: | ---: | --- |
| 面の正例 | 442,786 | 180,645 | 101 | 反例なし |
| フェードの小構成 | 9,042 | 4,407 | 56 | 反例なし |
| 空き開始と再起動 | 22,679 | 9,340 | 61 | 反例なし |
| 連続する二回の切り替え | 28,293 | 16,110 | 69 | 反例なし |

モデルの実行手順と検査の範囲は、[有限モデルの記録](2026-12-26-stream-face-and-envelope-model-check.md)と同じである。Rust の単体テスト [`late_head_retries_at_one_block_boundary`](../../crates/voxid/src/stream_shm/protocol.rs) は等号のケースを直接確かめる。
