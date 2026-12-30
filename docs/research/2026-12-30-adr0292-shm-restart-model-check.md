# デーモンの起動で共有メモリを引き継ぐ手順のモデル検査

## 概要

[root ADR 0292](../adr/0292-keep-ring-positions-across-daemon-starts.md) の起動の手順を、有限の TLA+ モデルで検査した。

- 今のコードの初期化では、仮想出力の長い無音、仮想入力の残りの破れ、古い音の繰り返しの反例が出た。
- 一つのデーモンが起動を繰り返す 0292 の手順では、10 個の構成のすべてで反例が無かった。
- 生きている別のデーモンがいるときの 0292 の手順にも、反例は無かった。持ち主を見分けない変種と、名前の欄を初期化する変種では、反例が出た。
- 0292 の決まりを一つずつ外すと、`present` を先に偽にする決まりを除いて、すべてで反例が出た。

結果は、下の有限の構成についてのものである。リングの長さ 8,192 や、多くの機器については証明していない。

## 範囲と方法

対象は、2026-12-30 の、コミットしていない 0292 の手順と、`origin/main` の `5dc84ad` のコードである。モデルは [ShmRestart.tla](adr0292-shm-restart/ShmRestart.tla)（SHA-256 `7ff7317cb5d02aeb0b3d9f22209dbcdc7ec187b04fbe4a3178f4445907a707cc`）である。

| 項目 | 値 |
| --- | --- |
| TLC | 2.19（2024-08-08、`5a47802`） |
| JAR | `/nix/store/lw5vsi13w4bqk4w1wnyxaxr0n5zn986w-tlaplus-1.7.4/share/java/tla2tools.jar` |
| 環境 | macOS 27.0、OpenJDK 27.0.1.1、負荷平均 420 から 590 |

コマンドは、モデルのディレクトリで次のとおりである。

```sh
nice java -XX:+UseParallelGC -Xmx2g -jar <JAR> -workers 2 -config <構成>.cfg ShmRestart.tla
```

終了コードは、0 が反例なし、12 が不変条件の反例、13 が、遷移か進行の性質の反例である。反例が出た構成の状態数は、見つけて止まった時点の数で、実行ごとに変わる。デッドロックの検査は有効にした。

### モデルと実装の対応

| 遷移 | 実装 |
| --- | --- |
| `Crash`、`Exit` | 異常終了（どの手順の途中でも起きる）、正常な終了（`peer_alive` だけを偽にする） |
| `Header` から `Names` | `initialize_arena`。`write_pos` と `read_pos` の 0 は別の遷移である |
| `Look1` から `Unlink` | 0292 の、領域を調べて作り直す手順 |
| `Hide` から `Alive` | 0292 の、引き継ぐ手順 |
| `VCheck` から `VStore` | ドライバーの 1 回の操作。確認、自分の位置の読み、相手の位置の読み、サンプル、自分の位置の書きを分けた |
| `DOwn` から `DStore` | デーモンの 1 回の読み書き。同じく分けた |
| `Detach`、`Attach` | 監視スレッドのつなぎ直し。`peer_alive` が偽か、版が違うと離れる |

次のとおり簡単にした。

- リングは一つで、向きは構成ごとに決める。長さは 2、1 回分は 1 フレームとする。
- 位置は 100 から始める。書く音の数は、起動か終了の間ごとに 1 つか 2 つまでとする。
- デーモンの起動は、初めの分を含めて 2 回か 3 回までとする。
- 操作は一つの順に並ぶとみなす。メモリの順序の弱さは扱わない。
- 途中の操作は、つなぎ直しの後も古い領域を使い続けられるとする。外した番地に触れる問題は、[別のモデル](2026-12-30-adr0293-detach-model-check.md)で扱う。
- 二つ目のデーモンは、起動と終了を一度だけ行う。その後の読み書きは扱わない。

公平性は、動いているデーモン、起動の手順、ドライバーの操作、監視スレッドに、弱い公平性だけを置いた。どれも、止まらずに動くスレッドである。異常終了、終了、起動の始まりには置かない。

### 性質

| 性質 | 意味 | 0292 |
| --- | --- | --- |
| `RangeOK` | 残りは 0 以上、リングの長さ以下。`RangeRunning` は、起動が終わった後だけを見る | `I1` |
| `NeverBack` | 位置は戻らない | `I2` |
| `OwnSide` | 起動の手順は、ドライバーの側の位置を変えない | `I2` |
| `NoStale` | 起動の後に始まる読み出しで、起動の前の音を読まない。起動と重なった 1 回の書き込みは除く | `I3` |
| `NoReplay` | 同じ音を二度読まない | `I3` |
| `OldUntouched` | 作り直した後、古い領域は、`peer_alive` とドライバーの操作のほかで変わらない | `I4` |
| `NoNeedless` | 正しい領域を作り直さない | — |
| `Sounds` | 起動が終わると、また終わらない限り、いつか新しい音が届く | `A1` |

`I5` は、異常終了がどの手順の途中でも起きることで調べた。

## 詳細

### 0292 の手順

`d1` は動作中から、`d2` は領域が無い所から、`d3` は古い版から、`d4` は壊れた残りから始まる。`d5` は再起動が 2 回で、進行（`Sounds`）は調べていない。

| 構成 | 終了コード | 生成した状態 | 異なる状態 | 深さ | 所要時間 |
| --- | --- | --- | --- | --- | --- |
| [d1_run_in](adr0292-shm-restart/d1_run_in.cfg) | 0 | 49,284 | 23,850 | 77 | 47 秒 |
| [d1_run_out](adr0292-shm-restart/d1_run_out.cfg) | 0 | 17,694 | 8,023 | 64 | 24 秒 |
| [d2_none_in](adr0292-shm-restart/d2_none_in.cfg) | 0 | 35,776 | 17,452 | 78 | 51 秒 |
| [d2_none_out](adr0292-shm-restart/d2_none_out.cfg) | 0 | 13,417 | 6,136 | 63 | 81 秒 |
| [d3_bad_in](adr0292-shm-restart/d3_bad_in.cfg) | 0 | 415 | 213 | 39 | 21 秒 |
| [d3_bad_out](adr0292-shm-restart/d3_bad_out.cfg) | 0 | 431 | 221 | 39 | 14 秒 |
| [d4_broken_in](adr0292-shm-restart/d4_broken_in.cfg) | 0 | 57,318 | 27,352 | 87 | 34 秒 |
| [d4_broken_out](adr0292-shm-restart/d4_broken_out.cfg) | 0 | 20,860 | 8,826 | 68 | 22 秒 |
| [d5_two_restarts_in](adr0292-shm-restart/d5_two_restarts_in.cfg) | 0 | 113,582 | 48,398 | 67 | 20 秒 |
| [d5_two_restarts_out](adr0292-shm-restart/d5_two_restarts_out.cfg) | 0 | 73,132 | 29,486 | 61 | 16 秒 |

### 今のコード

| 構成 | 内容 | 終了コード | 異なる状態 | 結果 |
| --- | --- | --- | --- | --- |
| [t1_today_range_in](adr0292-shm-restart/t1_today_range_in.cfg) | 今の初期化 | 12 | 802 | `RangeRunning` の反例 |
| [t1_today_range_out](adr0292-shm-restart/t1_today_range_out.cfg) | 今の初期化 | 12 | 451 | `RangeRunning` の反例 |
| [t2_today_sound_out](adr0292-shm-restart/t2_today_sound_out.cfg) | 今の初期化 | 13 | 10,453 | `Sounds` の反例 |
| [t3_today_replay_in](adr0292-shm-restart/t3_today_replay_in.cfg) | 今の初期化 | 12 | 3,810 | `NoReplay` の反例 |

仮想出力の反例の一つ（`t1_today_range_out`）は、次の順である。デーモンが異常終了し、次の起動が始まる。`peer_alive` と `present` が真のままなので、ドライバーが操作を始め、100 の `read_pos` を読む。起動が二つの位置を 0 にして終わる。その後、ドライバーが 100 を書き戻す。

`Sounds` の反例は、モデルで書く音の数が 100 より少ないために、永久の無音として出る。実装では、`write_pos` が前の位置に届けば直る。

仮想入力では、進行を調べていない。読む側が古い音を読み進めて前の位置に届くと直るので、`NoReplay` で調べた。

### 決まりを外した変種

| 構成 | 外した決まり、変えた所 | 終了コード | 異なる状態 | 結果 |
| --- | --- | --- | --- | --- |
| [v1_reset_after_hide_in](adr0292-shm-restart/v1_reset_after_hide_in.cfg) | 先に `peer_alive` と `present` を偽にしてから、0 に戻す（0292 の案 2） | 12 | 885 | `RangeRunning` の反例 |
| [v1_reset_after_hide_out](adr0292-shm-restart/v1_reset_after_hide_out.cfg) | 先に `peer_alive` と `present` を偽にしてから、0 に戻す（0292 の案 2） | 12 | 594 | `RangeRunning` の反例 |
| [v2_owner_out](adr0292-shm-restart/v2_owner_out.cfg) | デーモンが、仮想出力の `read_pos` を進める | 13 | 353 | `NeverBack` の反例 |
| [v2b_owner_range_out](adr0292-shm-restart/v2b_owner_range_out.cfg) | デーモンが、仮想出力の `read_pos` を進める | 12 | 1,753 | `RangeRunning` の反例 |
| [v3_not_silenced_out](adr0292-shm-restart/v3_not_silenced_out.cfg) | 仮想出力の古い音を消さない | 12 | 521 | `NoStale` の反例 |
| [v4_not_skipped_in](adr0292-shm-restart/v4_not_skipped_in.cfg) | 仮想入力の `read_pos` を合わせない | 12 | 724 | `NoStale` の反例 |
| [v5_no_position_check_out](adr0292-shm-restart/v5_no_position_check_out.cfg) | 仮想出力の残りを確かめない | 13 | 201 | `Sounds` の反例 |
| [v6_zero_in_place_in](adr0292-shm-restart/v6_zero_in_place_in.cfg) | 使えない領域を、作り直さずにその場で 0 に戻す | 12 | 166 | `RangeRunning` の反例 |
| [v6_zero_in_place_out](adr0292-shm-restart/v6_zero_in_place_out.cfg) | 使えない領域を、作り直さずにその場で 0 に戻す | 13 | 579 | `Sounds` の反例 |
| [v7_old_not_told_out](adr0292-shm-restart/v7_old_not_told_out.cfg) | 古い領域の `peer_alive` を偽にしない | 13 | 168 | `Sounds` の反例 |
| [v8_no_slot_check_in](adr0292-shm-restart/v8_no_slot_check_in.cfg) | 作りかけの領域を確かめない | 13 | 17,335 | `Sounds` の反例 |
| [v8_no_slot_check_out](adr0292-shm-restart/v8_no_slot_check_out.cfg) | 作りかけの領域を確かめない | 13 | 6,005 | `Sounds` の反例 |
| [v9_not_hidden_in](adr0292-shm-restart/v9_not_hidden_in.cfg) | `present` を先に偽にしない | 0 | 29,995 | 反例なし |
| [v9_not_hidden_out](adr0292-shm-restart/v9_not_hidden_out.cfg) | `present` を先に偽にしない | 0 | 9,636 | 反例なし |

`v9` で反例が出ないのは、位置を戻さなければ、起動の間にドライバーが読み書きを続けても、普段の操作と同じだからである。0292 では、名前の欄の今の手順を保つためだけに残す。

仮想入力の残りが壊れた領域は、`read_pos` を合わせるだけで直った（`d4_broken_in`）。このため 0292 は、仮想入力の残りを作り直しの条件にしない。

### 二つ目のデーモン

一つ目のデーモンが動いている間に、二つ目が起動して終わる。二つ目は、どの手順の途中で止まってもよい。`OwnerKept` は、領域が作り直されず `peer_alive` が真のままであること、`NotSilenced` は、まだ読まれていない音が 0 にならないことである（0292 の `I6`）。

| 構成 | 内容 | 終了コード | 異なる状態 | 結果 |
| --- | --- | --- | --- | --- |
| [d6_second_daemon_in](adr0292-shm-restart/d6_second_daemon_in.cfg) | 0292 の手順 | 0 | 13,980 | 反例なし |
| [d6_second_daemon_out](adr0292-shm-restart/d6_second_daemon_out.cfg) | 0292 の手順 | 0 | 19,152 | 反例なし |
| [d7_pid_reused_in](adr0292-shm-restart/d7_pid_reused_in.cfg) | 番号の使い回しで、死んだ持ち主を生きているとみなす | 0 | 24,750 | 反例なし |
| [d7_pid_reused_out](adr0292-shm-restart/d7_pid_reused_out.cfg) | 番号の使い回しで、死んだ持ち主を生きているとみなす | 0 | 7,093 | 反例なし |
| [v10_owner_replaced_out](adr0292-shm-restart/v10_owner_replaced_out.cfg) | 持ち主を見分けない | 12 | 4,241 | `OwnerKept` の反例 |
| [v11_owner_silenced_out](adr0292-shm-restart/v11_owner_silenced_out.cfg) | 持ち主を見分けない | 13 | 27 | `NotSilenced` の反例 |
| [v11_owner_moved_in](adr0292-shm-restart/v11_owner_moved_in.cfg) | 持ち主を見分けない | 13 | 153 | `NeverBack` の反例 |
| [v12_second_exit_in](adr0292-shm-restart/v12_second_exit_in.cfg) | 終了で `peer_alive` を偽にする | 12 | 53 | `OwnerKept` の反例 |
| [v12_second_exit_out](adr0292-shm-restart/v12_second_exit_out.cfg) | 終了で `peer_alive` を偽にする | 12 | 50 | `OwnerKept` の反例 |
| [v13_second_hides_out](adr0292-shm-restart/v13_second_hides_out.cfg) | 持ち主を見分けるが、名前の欄を初期化する | 13 | 951 | `Sounds` の反例 |

`d7` は、異常終了の後の起動で、位置、音、名前の欄に触れない。`NoStale` は性質から外した。起動の前の音が残ることは、0292 が受け入れた害である。

`v13` の反例は、二つ目のデーモンが `present` を偽にした後に止まり、一つ目の機器が公開されないまま、音が届かなくなる。前の案は、この手順だった。この反例を受けて、0292 は、名前の欄を初期化しないと決めた。

### 到達の確認

次の構成は、調べたい状況がモデルの中で起きることを、反例で確かめる。

| 構成 | 起きた状況 | 終了コード |
| --- | --- | --- |
| [r1_fresh_in](adr0292-shm-restart/r1_fresh_in.cfg) | 最後の起動の後に、新しい音が届く | 12 |
| [r1_fresh_out](adr0292-shm-restart/r1_fresh_out.cfg) | 最後の起動の後に、新しい音が届く | 12 |
| [r2_in_flight_in](adr0292-shm-restart/r2_in_flight_in.cfg) | 起動の前に始まったドライバーの操作が、起動の後まで残る | 12 |
| [r2_in_flight_out](adr0292-shm-restart/r2_in_flight_out.cfg) | 起動の前に始まったドライバーの操作が、起動の後まで残る | 12 |
| [r3_replaced_out](adr0292-shm-restart/r3_replaced_out.cfg) | 領域を作り直す | 12 |

## 再現と残る問い

- 起動が 3 回の構成（`d5`）では、進行を調べていない。
- 実機で、この競合が起きるかは確かめていない。
- 0292 の実装はまだ無い。実装がモデルの順に書くことは、0292 のテストで確かめる。

## 参考文献

- [P1] 一次資料。voxid、コミット `5dc84ad`、`crates/voxid-shm/src/shm.rs:189-254`、`:818-838`、`crates/voxid/src/backend/shm.rs:123-141`、`:273-287`、`crates/voxid-hal-driver/src/macos.rs:640-672`、`:1029-1085`、`:2504-2583`。
