# 共有メモリの対応づけを外す手順のモデル検査

## 概要

[root ADR 0293](../adr/0293-wait-for-audio-before-unmapping-shared-memory.md) の、HAL ドライバーが古い対応づけを外す手順を、有限の TLA+ モデルで検査した。今のコードの手順では、外した対応づけに触れる反例が出た。0293 の手順では、七つの構成のすべてで反例は無かった。決まりを一つずつ外した五つの変種では、すべて反例が出た。

結果は、同時の処理が三つ、対応づけが四つ、残す数の上限が 2 までの構成についてのものである。0293 の上限の 8 では調べていない。すべての操作が一つの順に並ぶとみなすので、実装の `SeqCst` を弱めた場合には当てはまらない。

## 範囲と方法

モデルは [Detach.tla](adr0293-detach/Detach.tla)（SHA-256 `5181819d63992c8d424163920e07765f33853531ab72df8ee38ccf29034444ab`）である。音声の処理と機器を分け、機器ごとの数を整数にした。時間切れと、残す数の上限も含む。音声の処理は、数を増やす、番地を読む、使う、減らすの四つの遷移に分けた。監視スレッドは、番地を空にする、機器ごとに数を見る、外す、開くの四つに分けた。

| 項目 | 値 |
| --- | --- |
| TLC | 2.19（2024-08-08、`5a47802`） |
| JAR | `/nix/store/lw5vsi13w4bqk4w1wnyxaxr0n5zn986w-tlaplus-1.7.4/share/java/tla2tools.jar` |
| 環境 | macOS 27.0、OpenJDK 27.0.1.1、負荷平均 420 から 590 |

コマンドは、モデルのディレクトリで次のとおりである。

```sh
nice java -XX:+UseParallelGC -Xmx2g -jar <JAR> -workers 2 -config <構成>.cfg Detach.tla
```

終了コードは、0 が反例なし、12 が不変条件の反例、13 が、遷移か進行の性質の反例である。反例が出た構成の状態数は、見つけて止まった時点の数で、実行ごとに変わる。デッドロックの検査は有効にした。

性質は次のとおりである。

- `Safe`: 音声の処理が使う対応づけは、外れていない（0293 の `I1`）。
- `Bounded`: 対応づけは、残す数の上限に 1 を足した数までである（`I2`）。
- `GoesOn`: つなぎ直しは、残す数が上限に達しない限り、いつか進む（`I6`）。
- `Freed`: 待っている対応づけは、いつか外れる（`I3`）。音声の処理が進み続けることと、数が繰り返し 0 になる機器を監視スレッドがいつか見ることを仮定した。

## 詳細

### 0293 の手順

すべての構成で `Safe` と `Bounded` を調べた。

| 構成 | 内容 | 終了コード | 異なる状態 | 所要時間 |
| --- | --- | --- | --- | --- |
| [d1_two_devices](adr0293-detach/d1_two_devices.cfg) | 機器二つ、上限 2、対応づけ三つまで。`Freed` と `GoesOn` も調べる | 0 | 8,024 | 94 秒 |
| [d2_same_device](adr0293-detach/d2_same_device.cfg) | 同じ機器に処理が二つ。`GoesOn` も調べる | 0 | 3,040 | 17 秒 |
| [d3_stuck](adr0293-detach/d3_stuck.cfg) | 一つの処理が止まったままになりうる。`GoesOn` も調べる | 0 | 8,024 | 44 秒 |
| [d4_three_operations](adr0293-detach/d4_three_operations.cfg) | 同じ機器に処理が二つと、別の機器に一つ | 0 | 52,720 | 17 秒 |
| [d5_limit_one](adr0293-detach/d5_limit_one.cfg) | 上限 1。`Freed` と `GoesOn` も調べる | 0 | 2,236 | 32 秒 |
| [d6_four_maps](adr0293-detach/d6_four_maps.cfg) | 機器二つ、対応づけ四つまで | 0 | 18,484 | 15 秒 |
| [d7_four_maps_same_device](adr0293-detach/d7_four_maps_same_device.cfg) | 同じ機器に処理が二つ、対応づけ四つまで | 0 | 6,428 | 13 秒 |

進行の性質（`Freed`、`GoesOn`）は、対応づけを三つまでに減らして調べた。四つでは、状態の探索（18,484 個）は終わったが、進行の検査が約 5 分で終わらなかったので、止めた。四つの構成は、`Safe` と `Bounded` だけを調べた。

三つまでで上限が 2 だと、上限に達した後のつなぎ直しの要求は起きない。その状態の進行は、上限を 1 にした `d5` で調べた。

### 今のコード、決まりを外した変種、到達の確認

| 構成 | 内容 | 終了コード | 異なる状態 | 結果 |
| --- | --- | --- | --- | --- |
| [t1_today](adr0293-detach/t1_today.cfg) | 待たずに外す（今のコード） | 12 | 123 | `Safe` の反例 |
| [v1_count_after_load](adr0293-detach/v1_count_after_load.cfg) | 番地を読んだ後に数える | 12 | 861 | `Safe` の反例 |
| [v2_hide_last](adr0293-detach/v2_hide_last.cfg) | 番地を空にする前に、数を見る | 12 | 157 | `Safe` の反例 |
| [v3_no_time_limit](adr0293-detach/v3_no_time_limit.cfg) | 待ちに上限を置かず、一つの処理が止まったままになる | 13 | 999 | `GoesOn` の反例 |
| [v4_unmap_when_late](adr0293-detach/v4_unmap_when_late.cfg) | 時間が過ぎたら、0 を見ずに外す | 12 | 428 | `Safe` の反例 |
| [v5_no_limit](adr0293-detach/v5_no_limit.cfg) | 残す数に上限を置かない | 12 | 1,505 | `Bounded` の反例 |
| [r1_overlap](adr0293-detach/r1_overlap.cfg) | 古い番地を使う処理が残る間に、新しい対応づけが使える（到達の確認） | 12 | 90 | `NeverOverlap` の反例 |
| [r2_full](adr0293-detach/r2_full.cfg) | 残す数が上限に達する（到達の確認） | 12 | 100 | `NeverFull` の反例 |
| [r3_same_device_never_free](adr0293-detach/r3_same_device_never_free.cfg) | 同じ機器の処理が重なり続け、数が 0 にならない（到達の確認） | 13 | 564 | `Freed` の反例 |

`r3` のとおり、同じ機器の処理が切れ目なく重なると、対応づけは外れないことがある。0293 の `I3` は、数が繰り返し 0 になることを条件にしている。

今のコードの反例は、次の順である。音声の処理が番地を読む。監視スレッドが番地を空にし、対応づけを外す。音声の処理が、読んだ番地を使う。

## 再現と残る問い

- 実機での異常終了は、再現していない。
- 番地を外した直後の `mmap` が、同じ番地を使うかは調べていない。モデルでは、常に別の番地とした。

## 参考文献

- [P1] 一次資料。voxid、コミット `5dc84ad`、`crates/voxid-hal-driver/src/macos.rs:1029-1085`、`:2504-2583`、`crates/voxid-shm/src/shm.rs:932-943`。
