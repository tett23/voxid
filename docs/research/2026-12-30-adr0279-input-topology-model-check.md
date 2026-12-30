# 入力の差し替えの手順のモデル検査

## 概要

[root ADR 0279](../adr/0279-add-inputs-without-stopping-other-streams.md) の入力の差し替えの手順を、[root ADR 0286](../adr/0286-model-check-input-topology-swap.md) が定める有限の TLA+ モデルで検査した。設計の構成の 37 個に反例は無かった。決まりを一つ変えた 62 個の変種では、すべてで狙った性質が破れた。到達の確認の 31 個も、すべて反例が出た。

待つシーンがいつか無くなること（`SceneEnds`）は、出力が動く間はブロックが始まり続け、ほかの要求と指令がいつか途切れるという仮定の下で成り立った。前者を外すと反例が出た（`v38_no_block_begins`）。後者は、モデルの回数の上限が置いている。

## 範囲と方法

対象は、2026-12-30 の、コミットしていない次の決まりである。

- [root ADR 0279](../adr/0279-add-inputs-without-stopping-other-streams.md) の手順 1 から 7、停止の後の片付け、復旧と閉じ待ちの間の変更。
- [root ADR 0287](../adr/0287-apply-changes-made-during-io-recovery.md) の当て直し、待つシーン、待つ取り込み、止める指令の空き、GUI の待ちかた。取り込みに重ねる OFF は、同じ日に直した後の本文（`StopsOverFile`）に合わせた。直す前の本文の形は、変種 `i03` に残した。
- [root ADR 0289](../adr/0289-rebuild-audio-after-lost-recovery.md) の `CommandOnlyStops`。

時計の計画が変わるときに全体を一度だけ開き直すことと、待つ上限を 3 秒に延ばすことは写していない。性質、抽象化、公平性は 0286 に書いた。

| モデル | SHA-256 |
| --- | --- |
| [InputTopology.tla](adr0279-input-topology/InputTopology.tla) | `7283478b44e576b0174e95744c21108fcc92680524e5f18ca13db2a84ef57652` |
| [HeldStops.tla](adr0279-input-topology/HeldStops.tla) | `6541555a90769b8d501824b49bd5506b9e3fabbb2fc79c01bb1a73f14e93e4d6` |
| [WaitingImport.tla](adr0279-input-topology/WaitingImport.tla) | `e5404faf8515b352db18242e047123725672dd565ea714eb200450e49f15fb34` |
| [GuiEdits.tla](adr0279-input-topology/GuiEdits.tla) | `c7fe983429f4742d7f75b5423aa8456e5a83f30115fe44f97ee60dc2c6e18501` |

入力は、`InputTopology` で三つまで、ほかで二つまでとした。変更、指令、録音の開始、機器の消失、復旧の回数の上限は、構成ごとに違い、`.cfg` の `MaxChg`、`MaxCmd`、`MaxRec`、`MaxLost`、`MaxRecov` に書いた。変更が二回の構成では、番号で指す指令は一つまでで、変更の進行（`ChangeEnds`）は調べていない。指令が二つの構成は、変更が一回のものだけである。`h01` の要求は、五回では状態が 180 万を超えても終わらなかったので、四回に減らした。`g01` の要求も四回、`i01` は五回までとした。`RecoveryEnds` は公平性の仮定だけから真になるので、復旧が終わることの証拠にはならない。

| 項目 | 値 |
| --- | --- |
| TLC | 2.19（2024-08-08、`5a47802`） |
| 入手元 | 指示者が入れた nix の `/nix/store/lw5vsi13w4bqk4w1wnyxaxr0n5zn986w-tlaplus-1.7.4` |
| JAR | 上の `share/java/tla2tools.jar`。SHA-256 `936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88` |
| 環境 | macOS 27.0、OpenJDK 27.0.1.1、`-Xmx2g`、`-workers 2` |

## 詳細

構文の検査（SANY）の終了コードは、四つのモデルとも 0 だった。TLC の終了コードは、0 が反例なし、12 が不変条件の反例、13 が進行の反例である。設計の構成は、どれも調べ残しが 0 で終わったので、状態数は何度動かしても同じになる。反例が出た構成の状態数は、反例を見つけて止まった時点の数で、二つのスレッドの進み方によって実行ごとに変わる。所要時間は、二つの構成を同時に動かした値である。0287 を直した後、変わった `WaitingImport` の 10 個の構成をすべて動かし直した。ほかの三つのモデルと構成ファイルは変わっていないので（SHA-256 は上の表）、直す前の結果をそのまま載せる。

### 設計の構成

| 構成 | 終了コード | 生成した状態 | 異なる状態 | 深さ | 進行 | 所要時間 |
| --- | --- | --- | --- | --- | --- | --- |
| [01_two_changes](adr0279-input-topology/01_two_changes.cfg) | 0 | 888,319 | 315,075 | 66 | 調べていない | 05min 05s |
| [02_loss_front](adr0279-input-topology/02_loss_front.cfg) | 0 | 200,043 | 66,324 | 46 | 調べた | 08min 55s |
| [03_loss_front_off](adr0279-input-topology/03_loss_front_off.cfg) | 0 | 253,602 | 81,997 | 43 | 調べた | 05min 44s |
| [04_loss_reselect](adr0279-input-topology/04_loss_reselect.cfg) | 0 | 154,535 | 49,614 | 44 | 調べた | 02min 42s |
| [05_loss_two_changes](adr0279-input-topology/05_loss_two_changes.cfg) | 0 | 191,213 | 67,218 | 70 | 調べていない | 58s |
| [06_edge_mixed](adr0279-input-topology/06_edge_mixed.cfg) | 0 | 102,753 | 34,986 | 43 | 調べた | 01min 14s |
| [07_edge_nothing](adr0279-input-topology/07_edge_nothing.cfg) | 0 | 38,654 | 13,661 | 42 | 調べた | 01min 12s |
| [08_planned_rebuild](adr0279-input-topology/08_planned_rebuild.cfg) | 0 | 216,879 | 79,242 | 65 | 調べていない | 01min 10s |
| [09_rest_error](adr0279-input-topology/09_rest_error.cfg) | 0 | 274,870 | 92,271 | 42 | 調べた | 07min 46s |
| [10_recovery_front](adr0279-input-topology/10_recovery_front.cfg) | 0 | 245,701 | 80,058 | 55 | 調べた | 04min 06s |
| [11_recovery_front_off](adr0279-input-topology/11_recovery_front_off.cfg) | 0 | 40,025 | 13,284 | 47 | 調べた | 01min 13s |
| [12_recovery_toggle](adr0279-input-topology/12_recovery_toggle.cfg) | 0 | 78,293 | 24,688 | 30 | 調べた | 01min 24s |
| [13_recovery_two_changes](adr0279-input-topology/13_recovery_two_changes.cfg) | 0 | 926,362 | 311,758 | 81 | 調べていない | 02min 19s |
| [14_recovery_loss](adr0279-input-topology/14_recovery_loss.cfg) | 0 | 214,143 | 69,037 | 57 | 調べた | 04min 42s |
| [15_recovery_scene](adr0279-input-topology/15_recovery_scene.cfg) | 0 | 937,200 | 322,597 | 82 | 調べていない | 02min 26s |
| [16_toggle_two_changes](adr0279-input-topology/16_toggle_two_changes.cfg) | 0 | 158,499 | 54,707 | 64 | 調べていない | 33s |
| [17_toggle_loss](adr0279-input-topology/17_toggle_loss.cfg) | 0 | 74,167 | 24,252 | 22 | 調べた | 01min 25s |
| [18_toggle_on_loss](adr0279-input-topology/18_toggle_on_loss.cfg) | 0 | 182,968 | 62,523 | 46 | 調べた | 04min 10s |
| [19_recovery_scene_rebuild](adr0279-input-topology/19_recovery_scene_rebuild.cfg) | 0 | 225,404 | 76,492 | 50 | 調べていない | 01min 13s |
| [20_recovery_queue_full](adr0279-input-topology/20_recovery_queue_full.cfg) | 0 | 122,723 | 38,379 | 52 | 調べていない | 56s |
| [21_rest_two_offs](adr0279-input-topology/21_rest_two_offs.cfg) | 0 | 14,670 | 5,351 | 36 | 調べた | 29s |
| [22_scene_retry](adr0279-input-topology/22_scene_retry.cfg) | 0 | 306,607 | 105,057 | 81 | 調べていない | 43s |
| [23_scene_replaced](adr0279-input-topology/23_scene_replaced.cfg) | 0 | 652,470 | 220,999 | 77 | 調べていない | 01min 25s |
| [24_scene_carried](adr0279-input-topology/24_scene_carried.cfg) | 0 | 100,890 | 34,498 | 65 | 調べていない | 21s |
| [25_scene_ends](adr0279-input-topology/25_scene_ends.cfg) | 0 | 41,432 | 14,266 | 53 | `SceneEnds` | 25s |
| [26_scene_ends_carried](adr0279-input-topology/26_scene_ends_carried.cfg) | 0 | 100,890 | 34,498 | 65 | `SceneEnds` | 54s |
| [27_scene_ends_dropped](adr0279-input-topology/27_scene_ends_dropped.cfg) | 0 | 14,129 | 4,584 | 29 | `SceneEnds` | 20s |
| [28_scene_ends_replaced](adr0279-input-topology/28_scene_ends_replaced.cfg) | 0 | 156,786 | 54,123 | 55 | `SceneEnds` | 01min 55s |
| [29_scene_later](adr0279-input-topology/29_scene_later.cfg) | 0 | 395,509 | 138,452 | 81 | 調べていない | 01min 07s |
| [30_loss_reopen](adr0279-input-topology/30_loss_reopen.cfg) | 0 | 15,242 | 5,169 | 37 | 調べた | 36s |
| [31_loss_reopen_toggle](adr0279-input-topology/31_loss_reopen_toggle.cfg) | 0 | 200,981 | 70,199 | 69 | 調べていない | 39s |
| [32_hold_changes](adr0279-input-topology/32_hold_changes.cfg) | 0 | 78,452 | 28,390 | 68 | 調べていない | 24s |
| [33_hold_then_recovery](adr0279-input-topology/33_hold_then_recovery.cfg) | 0 | 115,661 | 39,849 | 55 | 調べていない | 25s |
| [34_hold_turned_on](adr0279-input-topology/34_hold_turned_on.cfg) | 0 | 248,143 | 89,080 | 72 | 調べていない | 37s |
| [h01_held_stops](adr0279-input-topology/h01_held_stops.cfg) | 0 | 807,866 | 307,798 | 11 | 調べていない | 01min 49s |
| [i01_waiting_import](adr0279-input-topology/i01_waiting_import.cfg) | 0 | 643,554 | 51,956 | 8 | 調べていない | 17s |
| [g01_gui_edits](adr0279-input-topology/g01_gui_edits.cfg) | 0 | 1,186 | 492 | 13 | `EditsEnd` | 14s |

### 変種

| 構成 | 終了コード | 生成した状態 | 異なる状態 | 結果 |
| --- | --- | --- | --- | --- |
| [v01_commands_left](adr0279-input-topology/v01_commands_left.cfg) | 12 | 27,871 | 9,407 | `RightTarget` の反例 |
| [v02_commands_left_planned](adr0279-input-topology/v02_commands_left_planned.cfg) | 12 | 6,824 | 2,827 | `RightTarget` の反例 |
| [v03_swap_command_left](adr0279-input-topology/v03_swap_command_left.cfg) | 12 | 852,632 | 306,702 | `RightTarget` の反例 |
| [v04_swap_left](adr0279-input-topology/v04_swap_left.cfg) | 12 | 34,383 | 12,310 | `NoLateSwap` の反例 |
| [v05_no_place_for_mute](adr0279-input-topology/v05_no_place_for_mute.cfg) | 12 | 39,033 | 12,257 | `MuteUndone` の反例 |
| [v06_no_place_for_swap](adr0279-input-topology/v06_no_place_for_swap.cfg) | 12 | 30,804 | 10,477 | `NoLeak` の反例 |
| [v07_two_in_flight](adr0279-input-topology/v07_two_in_flight.cfg) | 12 | 85,010 | 29,521 | `AudioNeverFrees` の反例 |
| [v08_table_early](adr0279-input-topology/v08_table_early.cfg) | 12 | 3,278 | 1,416 | `RightTarget` の反例 |
| [v09_table_late](adr0279-input-topology/v09_table_late.cfg) | 12 | 24,608 | 8,090 | `RightTarget` の反例 |
| [v10_record_by_index](adr0279-input-topology/v10_record_by_index.cfg) | 12 | 22,278 | 7,234 | `RightRecord` の反例 |
| [v11_record_by_plan](adr0279-input-topology/v11_record_by_plan.cfg) | 12 | 54,047 | 18,419 | `RightRecord` の反例 |
| [v12_record_by_plan_lost](adr0279-input-topology/v12_record_by_plan_lost.cfg) | 12 | 54,117 | 18,437 | `RecordGoesOn` の反例 |
| [v13_free_before_close](adr0279-input-topology/v13_free_before_close.cfg) | 12 | 28,511 | 9,589 | `MemorySafe` の反例 |
| [v14_open_failure_stops](adr0279-input-topology/v14_open_failure_stops.cfg) | 12 | 28,540 | 9,600 | `OutputRuns` の反例 |
| [v15_driver_not_reindexed](adr0279-input-topology/v15_driver_not_reindexed.cfg) | 12 | 25,069 | 8,252 | `KeptStreams` の反例 |
| [v16_stop_without_join](adr0279-input-topology/v16_stop_without_join.cfg) | 12 | 21,569 | 7,172 | `NoLateSwap` の反例 |
| [v17_no_timeout](adr0279-input-topology/v17_no_timeout.cfg) | 13 | 31,459 | 9,879 | `ChangeEnds` の反例 |
| [v18_mute_not_awaited](adr0279-input-topology/v18_mute_not_awaited.cfg) | 12 | 17,707 | 5,850 | `NoCut` の反例 |
| [v19_old_serial_accepted](adr0279-input-topology/v19_old_serial_accepted.cfg) | 12 | 545,143 | 191,834 | `NoCut` の反例 |
| [v20_serial_on_every_mute](adr0279-input-topology/v20_serial_on_every_mute.cfg) | 12 | 23,335 | 8,000 | `NoCut` の反例 |
| [v21_new_state_not_freed](adr0279-input-topology/v21_new_state_not_freed.cfg) | 12 | 29,110 | 9,822 | `NoLeak` の反例 |
| [v22_error_keeps_goal](adr0279-input-topology/v22_error_keeps_goal.cfg) | 12 | 7,414 | 2,953 | `SlotsMatch` の反例 |
| [v23_one_failure_marks_all](adr0279-input-topology/v23_one_failure_marks_all.cfg) | 12 | 30,496 | 10,412 | `FaultsAreReal` の反例 |
| [v24_rest_skipped](adr0279-input-topology/v24_rest_skipped.cfg) | 12 | 27,045 | 8,993 | `GoalReached` の反例 |
| [v25_numbers_change_in_recovery](adr0279-input-topology/v25_numbers_change_in_recovery.cfg) | 12 | 3,605 | 1,624 | `RightTarget` の反例 |
| [v26_off_applied_last](adr0279-input-topology/v26_off_applied_last.cfg) | 12 | 82,105 | 27,450 | `OffFirst` の反例 |
| [v27_on_from_old_diff](adr0279-input-topology/v27_on_from_old_diff.cfg) | 12 | 150,473 | 52,915 | `OpenedOnce` の反例 |
| [v28_on_by_old_number](adr0279-input-topology/v28_on_by_old_number.cfg) | 12 | 389,445 | 137,189 | `SlotsMatch` の反例 |
| [v29_scene_undoes_off](adr0279-input-topology/v29_scene_undoes_off.cfg) | 12 | 233,271 | 79,112 | `OffStays` の反例 |
| [v30_scene_merged_by_diff](adr0279-input-topology/v30_scene_merged_by_diff.cfg) | 12 | 323,828 | 113,287 | `OffStays` の反例 |
| [v31_no_reserve](adr0279-input-topology/v31_no_reserve.cfg) | 12 | 94 | 63 | `StopsAccepted` の反例 |
| [v32_refused_with_its_offs](adr0279-input-topology/v32_refused_with_its_offs.cfg) | 12 | 79 | 75 | `StopsAccepted` の反例 |
| [v33_rest_not_counted](adr0279-input-topology/v33_rest_not_counted.cfg) | 12 | 3,014 | 1,196 | `RoomKnown` の反例 |
| [v34_toggle_not_counted](adr0279-input-topology/v34_toggle_not_counted.cfg) | 12 | 385 | 211 | `SlotsMatch` の反例 |
| [v35_scene_not_retried](adr0279-input-topology/v35_scene_not_retried.cfg) | 13 | 38,934 | 13,260 | `SceneEnds` の反例 |
| [v36_later_not_kept](adr0279-input-topology/v36_later_not_kept.cfg) | 12 | 261,883 | 88,952 | `OffStays` の反例 |
| [v37_older_scene_kept](adr0279-input-topology/v37_older_scene_kept.cfg) | 12 | 201 | 118 | `NewestWaits` の反例 |
| [v38_no_block_begins](adr0279-input-topology/v38_no_block_begins.cfg) | 13 | 41,432 | 14,266 | `SceneEnds` の反例 |
| [v39_scene_stops_wait](adr0279-input-topology/v39_scene_stops_wait.cfg) | 12 | 51 | 36 | `StopsAccepted` の反例 |
| [v40_change_while_waiting](adr0279-input-topology/v40_change_while_waiting.cfg) | 12 | 1,615 | 590 | `HoldStill` の反例 |
| [v41_devices_while_waiting](adr0279-input-topology/v41_devices_while_waiting.cfg) | 12 | 7,998 | 2,829 | `HoldTouchesNothing` の反例 |
| [v42_added_called_on](adr0279-input-topology/v42_added_called_on.cfg) | 12 | 10,979 | 3,859 | `TogglesReachDriver` の反例 |
| [v43_removal_not_off](adr0279-input-topology/v43_removal_not_off.cfg) | 12 | 49 | 34 | `StopsAccepted` の反例 |
| [t1_reapply_removed](adr0279-input-topology/t1_reapply_removed.cfg) | 12 | 70,364 | 22,931 | `TogglesReachDriver` の反例 |
| [h02_not_over_reopen](adr0279-input-topology/h02_not_over_reopen.cfg) | 12 | 138 | 125 | `StopsHold` の反例 |
| [h03_not_over_rebuild](adr0279-input-topology/h03_not_over_rebuild.cfg) | 12 | 2,383 | 1,772 | `StopsHold` の反例 |
| [h04_not_over_snap](adr0279-input-topology/h04_not_over_snap.cfg) | 12 | 145 | 132 | `StopsHold` の反例 |
| [h05_not_over_swap](adr0279-input-topology/h05_not_over_swap.cfg) | 12 | 112 | 102 | `StopsHold` の反例 |
| [h06_not_over_scene](adr0279-input-topology/h06_not_over_scene.cfg) | 12 | 7,437 | 5,118 | `StopsHold` の反例 |
| [h07_never_dropped](adr0279-input-topology/h07_never_dropped.cfg) | 12 | 13,351 | 9,144 | `StopsEnd` の反例 |
| [h08_refused_on_drops](adr0279-input-topology/h08_refused_on_drops.cfg) | 12 | 1,697 | 1,318 | `StopsHold` の反例 |
| [i02_offs_not_kept](adr0279-input-topology/i02_offs_not_kept.cfg) | 12 | 16,793 | 3,224 | `StopsSurvive` の反例 |
| [i03_only_waiting_scene_kept](adr0279-input-topology/i03_only_waiting_scene_kept.cfg) | 12 | 20,232 | 3,674 | `StopsSurvive` の反例 |
| [i04_client_offs_not_kept](adr0279-input-topology/i04_client_offs_not_kept.cfg) | 12 | 29,220 | 6,787 | `StopsSurvive` の反例 |
| [i05_on_does_not_release](adr0279-input-topology/i05_on_does_not_release.cfg) | 12 | 185,921 | 28,210 | `OnWins` の反例 |
| [i06_scene_before_import](adr0279-input-topology/i06_scene_before_import.cfg) | 12 | 208,124 | 27,085 | `OnWins` の反例 |
| [i10_resave_forgets](adr0279-input-topology/i10_resave_forgets.cfg) | 12 | 203,438 | 29,272 | `StopsSurvive` の反例 |
| [g02_taken_back_at_once](adr0279-input-topology/g02_taken_back_at_once.cfg) | 12 | 11 | 10 | `NotTakenBackEarly` の反例 |
| [g03_compared_with_sent](adr0279-input-topology/g03_compared_with_sent.cfg) | 12 | 11 | 10 | `EditsKept` の反例 |
| [g04_sent_again_and_again](adr0279-input-topology/g04_sent_again_and_again.cfg) | 12 | 835 | 400 | `SentOnce` の反例 |
| [g05_never_sent_again](adr0279-input-topology/g05_never_sent_again.cfg) | 13 | 685 | 297 | `EditsEnd` の反例 |
| [g06_taking_back_turns_on](adr0279-input-topology/g06_taking_back_turns_on.cfg) | 12 | 170 | 100 | `StaysOff` の反例 |

### 到達の確認

| 構成 | 終了コード | 生成した状態 | 異なる状態 | 結果 |
| --- | --- | --- | --- | --- |
| [w01_Swapped](adr0279-input-topology/w01_Swapped.cfg) | 12 | 38,199 | 12,484 | `NeverSwapped` の反例 |
| [w02_AppliedThenStopped](adr0279-input-topology/w02_AppliedThenStopped.cfg) | 12 | 72,130 | 24,101 | `NeverAppliedThenStopped` の反例 |
| [w03_Discarded](adr0279-input-topology/w03_Discarded.cfg) | 12 | 54,252 | 17,588 | `NeverDiscarded` の反例 |
| [w04_Full](adr0279-input-topology/w04_Full.cfg) | 12 | 1,979 | 887 | `NeverFull` の反例 |
| [w05_RestError](adr0279-input-topology/w05_RestError.cfg) | 12 | 7,675 | 3,069 | `NeverRestError` の反例 |
| [w06_Fault](adr0279-input-topology/w06_Fault.cfg) | 12 | 30,764 | 10,511 | `NeverFault` の反例 |
| [w07_RecordedAcross](adr0279-input-topology/w07_RecordedAcross.cfg) | 12 | 57,938 | 18,808 | `NeverRecordedAcross` の反例 |
| [w08_MuteTimedOut](adr0279-input-topology/w08_MuteTimedOut.cfg) | 12 | 55,279 | 17,939 | `NeverMuteTimedOut` の反例 |
| [w09_SecondAck](adr0279-input-topology/w09_SecondAck.cfg) | 12 | 42,257 | 13,769 | `NeverSecondAck` の反例 |
| [w10_LostInChange](adr0279-input-topology/w10_LostInChange.cfg) | 12 | 36,499 | 14,319 | `NeverLostInChange` の反例 |
| [w11_TurnedOn](adr0279-input-topology/w11_TurnedOn.cfg) | 12 | 35,328 | 11,621 | `NeverTurnedOn` の反例 |
| [w12_Refused](adr0279-input-topology/w12_Refused.cfg) | 12 | 132 | 101 | `NeverRefused` の反例 |
| [w13_ChangedAfterRecovery](adr0279-input-topology/w13_ChangedAfterRecovery.cfg) | 12 | 445,898 | 145,891 | `NeverChangedAfterRecovery` の反例 |
| [w14_OnAfterScene](adr0279-input-topology/w14_OnAfterScene.cfg) | 12 | 334,271 | 117,830 | `NeverOnAfterScene` の反例 |
| [w15_OffThenScene](adr0279-input-topology/w15_OffThenScene.cfg) | 12 | 248,473 | 84,465 | `NeverOffThenScene` の反例 |
| [w16_SceneFullAfter](adr0279-input-topology/w16_SceneFullAfter.cfg) | 12 | 14,302 | 5,066 | `NeverSceneFullAfter` の反例 |
| [w17_StopInReserve](adr0279-input-topology/w17_StopInReserve.cfg) | 12 | 71 | 54 | `NeverStopInReserve` の反例 |
| [w18_Retried](adr0279-input-topology/w18_Retried.cfg) | 12 | 36,424 | 12,790 | `NeverRetried` の反例 |
| [w19_Carried](adr0279-input-topology/w19_Carried.cfg) | 12 | 35,033 | 12,247 | `NeverCarried` の反例 |
| [w20_Dropped](adr0279-input-topology/w20_Dropped.cfg) | 12 | 6,768 | 2,440 | `NeverDropped` の反例 |
| [w21_Reopened](adr0279-input-topology/w21_Reopened.cfg) | 12 | 2,913 | 1,011 | `NeverReopened` の反例 |
| [w22_StopWhileLost](adr0279-input-topology/w22_StopWhileLost.cfg) | 12 | 1,368 | 520 | `NeverStopWhileLost` の反例 |
| [w23_SceneAfterHold](adr0279-input-topology/w23_SceneAfterHold.cfg) | 12 | 1,527 | 564 | `NeverSceneAfterHold` の反例 |
| [w24_LossInSwap](adr0279-input-topology/w24_LossInSwap.cfg) | 12 | 7,679 | 2,705 | `NeverLossInSwap` の反例 |
| [w25_OffThenRemoved](adr0279-input-topology/w25_OffThenRemoved.cfg) | 12 | 25,193 | 9,191 | `NeverOffThenRemoved` の反例 |
| [i07_LaidOver](adr0279-input-topology/i07_LaidOver.cfg) | 12 | 3,092 | 1,166 | `NeverLaidOver` の反例 |
| [i08_TurnedOnBetween](adr0279-input-topology/i08_TurnedOnBetween.cfg) | 12 | 39,424 | 8,387 | `NeverTurnedOnBetween` の反例 |
| [i09_SceneFirst](adr0279-input-topology/i09_SceneFirst.cfg) | 12 | 6,783 | 2,073 | `NeverSceneFirst` の反例 |
| [g07_AcceptedAgain](adr0279-input-topology/g07_AcceptedAgain.cfg) | 12 | 92 | 60 | `NeverAcceptedAgain` の反例 |
| [g08_RefusedAgain](adr0279-input-topology/g08_RefusedAgain.cfg) | 12 | 242 | 138 | `NeverRefusedAgain` の反例 |
| [g09_Merged](adr0279-input-topology/g09_Merged.cfg) | 12 | 33 | 24 | `NeverMerged` の反例 |

### 主な反例

遷移の名前と 0279 の手順の対応は、0286 の表にある。

- `v01_commands_left`: 無音の指令を積んだ後（`CMute`）、時間切れで止める（`CTimeout`、`CStop`）。指令を残したまま作り直し（`CRebuild`）、次のブロックの `ACmd` が、古い番号の指令を別の入力に働かせる。
- `v05_no_place_for_mute`: クライアントの指令が二つ残る列に、一つ目の無音の指令を積むと満ちる。二つ目を積めずに誤りを返し（`CNoPlace`）、一つ目の入力が無音のまま残る。
- `v11_record_by_plan`: 時間切れの後、止まる前のブロックが差し替えを適用する（`CTimeout`、`CStop`、`ASwap`、`CStopped`）。`CRebuild` が計画の対応をもう一度当て、別の入力を録音する。
- `v19_old_serial_accepted`: 一回目の変更が時間切れになった後、止まる前のブロックがその通し番号を書く（`AAck`）。二回目の変更の `CMuteWait` がその値を完了とみなし、下がりきる前に差し替える。
- `v20_serial_on_every_mute`: 一つ目の無音の指令を積んだところで、ブロックがそれを受け取る。二つ目を積む間に一つ目が 0 に着き、`AAck` が完了を知らせる。二つ目の入力は、鳴ったまま差し替えで消える。
- `v25_numbers_change_in_recovery`: 復旧の間に入力を足すと、番号の表だけが新しくなる（`CDuring`）。続けて積んだ指令は新しい番号を持ち、古い番号のグラフで別の入力に働く。番号の表とグラフも食い違うので、`TableMatches` だけを調べても反例が出る。
- `t1_reapply_removed`: 復旧のスレッドが設定の写しを取った後に、入力を OFF にする（`CRecover`、`CDuring`）。写しで開いた機器のまま、ドライバーが戻る（`CRecovered`）。
- `v30_scene_merged_by_diff`: 入力が OFF のときに、それを ON にするシーンが待つ。その後の ON と OFF（`CDuring` を二回）で設定が元に戻り、`CSyncScene` は差を見つけられずに ON にする。
- `v35_scene_not_retried`: 復旧の間の指令が列に残るうちにドライバーが戻り、待つシーンが空き不足で断られる（`CSyncScene`）。やり直す遷移が無いので、列が空いてもシーンが残る。
- `v36_later_not_kept`: 同じく断られた後、やり直す前に、シーンが ON にする入力を OFF にする（`CBegin`、`CLive`）。控えないので、やり直し（`CRetry`）が ON に戻す。
- `v40_change_while_waiting`: 機器を失った後、閉じる前に変更を始める（`Lose`、`CBegin`）。無音の完了が知らされず、時間切れで全体を止める（`CTimeout`、`CStop`）。
- `v42_added_called_on`: 手順 6 の途中で、残る入力の機器を失う（`CRest`、`Lose`）。足した入力は開かずに当て直しへ任せるが、ドライバーの設定ではもう ON なので差が出ない。当て直し（`CSyncOff` から `CSyncOn`）が済んでも、機器は閉じたままである。
- `v43_removal_not_off`: 復旧の間に、入力を足して別の入力を消す変更を断る（`CRecover`、`CDuring`）。消す入力が ON のまま残る。
- `h06_not_over_scene`: ある入力を ON とするシーンが断られ、待つ間に、その入力を指令だけで OFF にする（`Refused`、`Send`）。シーンのやり直し（`Retry`）が ON に戻す。
- `h08_refused_on_drops`: 指令だけで OFF にした後の ON が断られ、控えが消える（`Send`、`RefusedOn`）。次の入力の変更（`Topology`）で作ったグラフは、設定のとおり ON で鳴る。
- `i03_only_waiting_scene_kept`: ON とするファイルが待つ間に、OFF にするシーンが断られずに適用される（`FileCome`、`SceneDone`）。待つシーンは無いので、何も重ねずに取り込み（`Import`）、ON に戻る。
- `i04_client_offs_not_kept`: 同じファイルが待つ間に、クライアントが OFF にする（`Client`）。60 秒を過ぎてから取り込むと、すべてファイルの値になり、ON に戻る。
- `i10_resave_forgets`: ON とするファイルが待つ間に OFF を受け、同じ入力を ON としたまま、別の入力を変えたファイルが保存される（`FileCome`、`Client`、`FileAgain`）。控えが消えるので、取り込みが ON に戻す。
- `g03_compared_with_sent`: 入力を消す編集が断られる（`Edit`、`Refused`）。送った設定と比べると編集に差が無く、消したはずの入力が画面に戻る。
- `g04_sent_again_and_again`: 送り直しの返事の前に次の復旧が始まり、また断られて持ち続け、二度目を送る（`SendAgain`、`Recover`、`Refused`、`SendAgain`）。
- `v27_on_from_old_diff`: 復旧の間に入力を ON にし、別のシーンが待つ（`CDuring` を二回）。シーンの適用で全体を開き直し（`CSyncScene`、`CStop` から `CStartIn` まで）、その入力の機器が開けずに故障となる。前に求めた差のまま ON を当てると、同じ機器をもう一度開こうとする。
- `v33_rest_not_counted`: 差し替えの分だけを数えて始め、手順 6 で指令を積めない（`CRoom`、`CRest`）。入力を足した後で、残りが断られる。
- `v31_no_reserve`: 復旧の間、指令を取り出す者がいない。音量の指令が列を埋めた後の OFF が断られる（`DSet`、`CDuring`）。
- `v34_toggle_not_counted`: 指令が列を埋めた後の ON で、`CLive` が機器を開き、`CLiveCmd` が指令を積めずに誤りを返す。設定は OFF のまま、機器だけが開いている。

## 再現と残る問い

モデルのディレクトリで、構成ごとに次を動かした。`$TLA2TOOLS_JAR` は上の JAR である。

```sh
java -XX:+UseParallelGC -Xmx2g -jar "$TLA2TOOLS_JAR" -workers 2 -metadir "$(mktemp -d)" -config 01_two_changes.cfg InputTopology.tla
```

`h` で始まる構成は `HeldStops.tla`、`i` は `WaitingImport.tla`、`g` は `GuiEdits.tla` を最後の引数にする。

残る問いは次のとおりである。

- 四つ以上の入力、三回以上の変更、変更が二回のときの進行は、調べていない。
- 機器の消失、復旧、二回の変更を、すべて同時に起こす構成は無い。
- 復旧そのものの失敗と、作り直しの手順は、モデルに無い。
- 取り込みとシーンの順、`CommandOnlyStops`、GUI の送り直しは、別のモデルで一つの要求を一つの遷移として調べた。差し替えの途中の段との組み合わせは調べていない。
- ほかの指令が列を埋め続ける間は、待つシーンの適用が延びる。モデルは、指令がいつか途切れるものとしている。
- 音のサンプル、処理時間、ASRC、メーターは、モデルに無い。0279 のテストで確かめる。
- 停止の呼び出しが、走っているコールバックの終わりを待つことは、仮定である。待たない変種（`v16_stop_without_join`）では反例が出るので、手順の正しさはこの仮定に依る。
- 実装はまだ無い。モデルのとおりに実装されることは、この検査では示せない。

## 参考文献

- [P1] tett23、[root ADR 0279](../adr/0279-add-inputs-without-stopping-other-streams.md)、「実装すること」と「不変条件」。2026-12-30 の、コミット前の本文。
- [P2] tett23、[root ADR 0286](../adr/0286-model-check-input-topology-swap.md)。
- [P3] tett23、[root ADR 0287](../adr/0287-apply-changes-made-during-io-recovery.md)、「実装すること」と「不変条件」。2026-12-30 の、コミット前の本文。
- [P4] tett23、[root ADR 0289](../adr/0289-rebuild-audio-after-lost-recovery.md)、「実装すること」と「不変条件」。2026-12-30 の、コミット前の本文。
- [P5] 本調査の TLA+ モデル（[InputTopology](adr0279-input-topology/InputTopology.tla)、[HeldStops](adr0279-input-topology/HeldStops.tla)、[WaitingImport](adr0279-input-topology/WaitingImport.tla)、[GuiEdits](adr0279-input-topology/GuiEdits.tla)）と構成ファイル、TLC 2.19 の出力。2026-12-30。
