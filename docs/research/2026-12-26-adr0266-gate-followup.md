# 流れの面の切り替えに関する追加検証

## 概要

[root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) の採択後、切り替え値全体の読了確認と位置の単調増加を有限モデルに足して検査した。調べた構成では `Clean` と `ReadWithinWritten` の反例が出ず、二つの進行性の性質も通過した。一方、稼働中の面全体への書き込みを禁じる `I1` を字面どおりに検査すると、同じ面の別スロットへの補充で反例が出た。`A1` と実装前の条件は未達である。

## 範囲と方法

対象は [StreamSwitch.tla](adr0266-stream-switch/StreamSwitch.tla) と [5_ack_clamp_idle.cfg](adr0266-stream-switch/5_ack_clamp_idle.cfg) である。前のモデルの世代番号による読了確認を、面と位置の組の完全一致に替えた。二度目以降の切り替え位置が前回以下なら `Clean` を破る条件も足した。容量 5 フレーム、ブロック 2 フレーム、最大 3 操作、プレーヤーのクラッシュ 1 回、デーモンの再起動 1 回、初期状態は空きの有限構成である。

## 詳細

TLC 2.19 を `java -DTLA-Library=/private/tmp/claude-501/s/504766308673/scratchpad/adr0262s1/std -XX:+UseParallelGC -Xmx2g -jar /private/tmp/claude-501/s/504766308673/scratchpad/adr0262s1/jar/t.jar -workers 2 -config 5_ack_clamp_idle.cfg StreamSwitch.tla` で動かした。結果は 775,138 states generated、317,109 distinct states、queue 0、`Model checking completed. No error has been found.` である。ログは `/private/tmp/voxid-0266-model/5_ack_clamp_idle.log` に保存した。

このモデルの `Clean` は、読まれる位置と世代のサンプルが一致することと、未読のスロットに書かないことと、読んでいる古い面を切り替えに再利用しないことを確かめる。`ReadWithinWritten` は読了位置がいずれかの書き込み位置を超えないことだけを確かめる。5 ms のフェード、先頭欠けの計数の過不足、実際の `AtomicU64` のメモリ順序は表していない。有限の 5 フレーム構成で通過しても、96,000 フレームのリングの全状態は確かめていない。

macOS 27.0 の通常利用者 `uid=501` で既存の短い試作 `t 3` を再実行した。共有メモリ 49,152,000 bytes と曲用メモリ 536,870,912 bytes の `mlock` は同時に成功した。実時間優先度の要求は `kr=0` で成功し、3 秒間の 600 間隔で最大停止は 5.0 ms だった。負荷平均は開始時と終了時ともに 17 であり、指定された負荷平均 250 相当の 10 分の条件は未確認である。

### 面全体を対象にした I1 の検査

元のモデルでは、`Put` はすべての面で未読スロットへの上書きを禁じる。面全体への書き込みを禁じるのは、`f # sw.face`、すなわち切り替えに使う旧い面を再利用するときに限る。稼働中の面の別スロットへの補充は許す。

[root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) の `I1` を字面どおりに検査するため、`Put` の `FaceCheck` 分岐から `f # sw.face` の条件を削除した。ほかの式と構成は同じまま TLC 2.19 を実行した。結果は終了コード 12、741 states generated、334 distinct states、74 states left on queue、`Invariant Clean is violated` であった。

反例では、デーモンが面 1 のスロット 0 と 1 を読むブロックを始めた後、プレーヤーの `PFill` が同じ面のスロット 2 に次のサンプルを補充した。この書き込みはブロックが読むスロットを上書きしないが、読み終わるまで面全体に書かないと定める `I1` に違反する。追跡ログは `/private/tmp/voxid-0266-face.wadKII/tlc.log` に保存した。

## 残る問い

`I1` では、面を切り替える際の再利用と稼働中の面への補充に、それぞれ適用する制約を確定する必要がある。`A1` には、フェードと先頭欠けの計数をモデル化した再検査が必要である。`A2` には負荷平均 250 相当の 10 分の測定と Linux、Windows の通常利用者による実機試作が必要である。実装前には、サンプルと `write_pos` と `switch` の公開、`read_pos` と `ack_switch` の確認について、Rust の Acquire と Release による順序、共有メモリ上の整列、および三つの OS におけるプロセス間の動作を確定する必要がある。

## 参考文献

- [root ADR 0262](../adr/0262-move-audio-file-playback-out-of-daemon.md) の「流れの受け渡し」「段階 1 の始めに確かめること」。
- [root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) の「実装すること」「受けいれ条件」。
- 本調査の TLA+ モデルと TLC 2.19 の出力。2026 年 12 月 26 日。
- Rust Project、[Atomic のメモリ順序](https://doc.rust-lang.org/std/sync/atomic/enum.Ordering.html) と [AtomicU64 の整列条件](https://doc.rust-lang.org/stable/core/sync/atomic/type.AtomicU64.html)。2026 年 12 月 26 日参照。
