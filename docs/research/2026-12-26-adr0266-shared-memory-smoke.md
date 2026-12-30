# 流れの切り替えに使う共有メモリの予備試験

## 概要

[root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) の公開と読了確認を、Linux arm64 の Colima 上で二つのプロセスに分けて試した。面と位置を一つにした 64 ビット値の公開と読了確認が 100,000 回成功した。共有メモリと曲用メモリの全量固定は、コンテナの普通の利用者の権限でともに失敗した。

## 対象と結果

[試作](adr0266-stream-switch/linux-shm-smoke.c) は `MAP_SHARED | MAP_ANONYMOUS` のマッピングを `fork` で共有する。書き手は面のサンプル値を書き、面と位置を含む値を Release で公開する。読み手は公開値を Acquire で取得し、サンプルを読んでから同じ値を Release で返す。書き手は返った値を Acquire で取得してから次の値を書く。

| 測った項目 | 実測値 |
| --- | --- |
| 利用者と固定上限 | UID 65534、`RLIMIT_MEMLOCK` は 8,388,608 bytes |
| 共有メモリの固定 | 49,152,000 bytes の `mlock` は ENOMEM |
| 曲用メモリの固定 | 536,870,912 bytes の `mlock` は ENOMEM |
| 公開と読了確認 | 64 ビットの原子値はロックフリー。100,000 回成功、終了コード 0 |

Rust の Release と Acquire の定義は、この往復の公開関係を設計する根拠になる。既存の共有リングでは、サンプルを書いた後に `write_pos` を Release で公開し、読み手が Acquire で取得する。[root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) の実装では、面を再利用する前の読了確認と、共有メモリを作り直す際の起動番号の確認も必要になる。[P2] [P3]

## 再現条件

既存の `gcc:14` イメージを Linux arm64 の Colima で使用した。コンテナは CPU 1 個、メモリ 768 MiB、ネットワークなし、追加の権限なしで実行した。

```sh
docker run --rm -i --pull never --network none --cap-drop ALL \
  --security-opt no-new-privileges --user 65534:65534 --memory 768m \
  --cpus 1 --pids-limit 32 gcc:14 sh -c \
  'set -e; cc -x c -O2 -pthread -o /tmp/voxid-probe -; timeout 10 /tmp/voxid-probe' \
  < docs/research/adr0266-stream-switch/linux-shm-smoke.c
```

試作の範囲は、仮想環境での C11 の公開と読了確認、およびそのコンテナでのメモリ固定に限られる。Rust の製品コード、実機のスケジューリング、負荷平均 250 相当での 10 分測定、macOS と Windows の結果は、この試作の測定範囲外である。[P1]

## 参考文献

- [P1] tett23、[root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md)、「実装すること」と「受けいれ条件」。
- [P2] Rust Project、[`std::sync::atomic::Ordering`](https://doc.rust-lang.org/std/sync/atomic/enum.Ordering.html)、「Release」と「Acquire」。
- [P3] tett23、[`crates/voxid-shm/src/ring.rs`](../../crates/voxid-shm/src/ring.rs)、コミット `4562b71`、サンプルとカーソルの公開と取得。
