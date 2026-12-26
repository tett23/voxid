# 流れの共有メモリの公開順序と読了確認

## 概要

[root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) と [root ADR 0267](../adr/0267-protect-old-face-and-append-current-face.md) に従い、公開と読了確認に必要な原子操作の順序を定めた。Rust の二つのプロセスを使う [共有メモリ試作](adr0267-platform/order-probe.rs) は、macOS arm64、Linux x86_64、Windows x86_64 で通過した。各試行はサンプル値、リング容量境界、読了確認、旧起動番号での接続拒否を確かめる。

## 公開と取得の順序

| 順序 | 書き手または読み手の操作 | 相手が確認する値 |
| --- | --- | --- |
| 1 | プレーヤーは未書き込みのスロットにサンプルを置いた後、その面の `write_pos` を Release で公開する。 | デーモンは `write_pos` を Acquire で取得し、その位置より前だけを読む。 |
| 2 | 切り替える場合、プレーヤーは新しい面の先頭と `write_pos` を公開した後に、面と位置を含む `switch` を Release で公開する。 | デーモンはブロックで使う `switch` を Acquire で取得し、面と位置を一緒に固定する。 |
| 3 | デーモンはブロックの読み取り後に `read_pos` を Release で公開する。 | プレーヤーは `read_pos` を Acquire で取得し、現在面の補充を `read_pos + Cap` 未満に制限する。 |
| 4 | デーモンは読み取りと `read_pos` の公開後に、そのブロックで使った `switch` を `ack_switch` に Release で公開する。 | プレーヤーは `ack_switch` を Acquire で取得し、最後の `switch` との完全一致と `read_pos` の到達を確認してから旧面を再利用する。 |

サンプルを原子値として置く場合、個々の読み書きは Relaxed でよい。デーモンが公開済みの位置を取得してからその範囲を読むことと、プレーヤーが読了位置を取得してからスロットを使い直すことが、両方向の順序を与える。共有メモリ上のヘッダーを参照する前に、マッピングの長さと `AtomicU64` の整列を検査する。[P1]

起動し直したデーモンは、起動番号ごとに別の共有マッピングを使う。古いプロセスが引き続き古いマッピングを保持しても、新しいデーモン側の記憶域とは重ならない。読み手と書き手がマッピングの識別値と起動番号を確かめてから接続することが、面と位置を持つ同じ数値を別の起動に持ち越さないための条件になる。

## 試作結果

| 環境 | 結果 |
| --- | --- |
| macOS 27.0 arm64 実機 | `MAP_SHARED`。1,000 回を完了。 |
| Linux x86_64 の GitHub Actions ランナー | `MAP_SHARED`。1,000 回を完了。 |
| Windows x86_64 の GitHub Actions ランナー | `Local\\` 名前付きファイルマッピング。1,000 回を完了。 |

Linux と Windows の試作は同じ Rust ソースで、別プロセスによる公開と読了確認を実行した。[CI ログ](https://github.com/tett23/voxid/actions/runs/51891303698)

試作は縮小した容量で順序を観測する。製品のリングのメモリ配置、切り替え途中の音声コールバック、実際のフェードは、製品実装を対象とする三つの OS のテストで確認する。

## 参考文献

- [P1] Rust Project、[Ordering の Release と Acquire](https://doc.rust-lang.org/std/sync/atomic/enum.Ordering.html)、[AtomicU64 のメモリ配置](https://doc.rust-lang.org/stable/core/sync/atomic/type.AtomicU64.html)。
- Microsoft、[Interlocked Variable Access](https://learn.microsoft.com/en-us/windows/win32/sync/interlocked-variable-access) と [MapViewOfFile](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-mapviewoffile)。
- Linux man-pages project、[mmap(2)](https://www.man7.org/linux/man-pages/man2/mmap.2.html) の `MAP_SHARED`。
