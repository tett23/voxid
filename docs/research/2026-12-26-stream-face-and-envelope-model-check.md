# 流れの面とフェードの有限モデル検査

## 概要

[root ADR 0267](../adr/0267-protect-old-face-and-append-current-face.md) の古い面の保護と現在面の補充を、TLA+ の有限モデルで調べた。古い面だけを全面保護する構成では、三つの操作とプレーヤーおよびデーモンの各一回の再起動を含む探索が反例なしで完了した。現在面も全面保護する構成では、別スロットへの補充が `Clean` に反する期待どおりの反例が出た。

また、[root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) の不足時のフェードと先頭欠けの計数を有限抽象に加えた。空き中の不足カウンター不変、フェードアウト、復帰、先頭欠けの到達性を調べた。空き中に始まったブロックの途中で新しい切り替えが公開される場合も到達し、ブロック開始時の稼働状態で不足を判定するよう直した。240 段のゲインと無音中の不足計数は別のモデルで調べた。プロセス間の原子メモリ順序は、これらの状態遷移モデルの結論に含まれない。

## 範囲と方法

対象は [面のモデル](adr0267-stream-switch/core/StreamSwitch.tla) と [フェードを加えたモデル](adr0267-stream-switch/envelope/StreamSwitch.tla) である。どちらも各サンプルの書き込み、`write_pos` の公開、切り替え、ブロック内の読み込み、`read_pos` と `ack_switch` の公開を別の遷移とする。現在面への補充は、読まれている同一スロットへの書き込みと `p < readPos` を違反とし、別のスロットへの補充を認める。古い面は `ack_switch` と `readPos` による読了確認まで全面的に保護する。

前者は容量 5 フレーム、ブロック 2 フレーム、先頭 2 フレーム、最大 3 操作、プレーヤーのクラッシュとデーモンの再起動を各 1 回、初期状態を空きとした。両モデルの正例は、待機中の操作があり古い面が再利用可能になったとき、`PFill` を止めて `PBegin` を優先する。古い面の読了待ちを外した負例では、優先ガードも外して先行モデルの反例を確認した。容量の境界と旧 epoch の書き手の停止・再接続は、別の小構成で到達性と安全性を確かめた。後者はフェードの長さを 2 段に縮め、不足カウンターを 2 で飽和させて、より小さい複数の構成に分けた。[240 段のゲインモデル](adr0267-stream-switch/envelope240/Envelope.tla) は面の切り替えと独立している。実装予定の面は 96,000 フレーム、5 ms のフェードは 240 フレームである。

## 結果

| モデルと構成 | generated states | distinct states | 深さ | 結果 |
| --- | ---: | ---: | ---: | --- |
| [面の正例](adr0267-stream-switch/core/5_ack_clamp_idle.cfg) | 435,751 | 177,901 | 101 | `Clean`、`ReadWithinWritten`、二つの進行性の性質に反例なし。 |
| [現在面も全面保護](adr0267-stream-switch/core/all-face-baseline.cfg) | 753 | 330 | 12 | `bad="face"`。現在面の別スロットへの補充で破れた。 |
| [現在面の補充の到達性](adr0267-stream-switch/core/active-fill-witness.cfg) | 754 | 333 | 12 | `bad="active-fill"`。読み取り中の別スロット補充が到達した。 |
| [フェードの小構成](adr0267-stream-switch/envelope/fade-small.cfg) | 7,804 | 3,786 | 56 | `FadeCompletes`、`ClipExact`、`IdleNoUnderrun`、安全性と進行性に反例なし。 |
| [空き開始と再起動](adr0267-stream-switch/envelope/fade-restarts.cfg) | 22,679 | 9,340 | 61 | 同じ性質に反例なし。 |
| [連続する二回の切り替え](adr0267-stream-switch/envelope/fade-two.cfg) | 26,486 | 15,120 | 69 | 同じ性質に反例なし。 |
| [古い面の読了待ちなし](adr0267-stream-switch/envelope/no-old-face-wait.cfg) | 274 | 177 | 12 | `bad="face"` の反例。 |
| [フェードアウト到達性](adr0267-stream-switch/envelope/witness-fade-out.cfg) | 1,742 | 870 | 24 | `NoFadeOut` が破れ、フェード完了へ到達した。 |
| [フェードイン到達性](adr0267-stream-switch/envelope/witness-fade-in.cfg) | 81 | 56 | 9 | `NoFadeIn` が破れ、復帰へ到達した。 |
| [先頭欠け到達性](adr0267-stream-switch/envelope/witness-clip.cfg) | 1,674 | 843 | 24 | `NoClip` が破れ、先頭欠けの計数へ到達した。 |
| [240 段のゲインと無音](adr0267-stream-switch/envelope240/Envelope.cfg) | 4,351 | 4,347 | 1,209 | ゲインの端点、線形変化、空きの無音と不足計数不変に反例なし。 |
| [240 段からの復帰](adr0267-stream-switch/envelope240/recovery-witness.cfg) | 2,891 | 2,889 | 724 | `NoDone` が破れ、復帰の完了に到達した。 |
| [優先なしの無限補充](adr0267-stream-switch/scheduler/no-priority.cfg) | 13 | 8 | 5 | 弱公平性の下でも `EventuallySwitched` に循環反例。 |
| [操作優先の無限補充](adr0267-stream-switch/scheduler/priority.cfg) | 9 | 8 | 5 | 同じ進行性に反例なし。 |
| [容量上限の安全性](adr0267-stream-switch/core/cap-boundary.cfg) | 733 | 424 | 56 | `write_pos >= read_pos + Cap` なら `PFill` が無効。反例なし。 |
| [容量上限への到達](adr0267-stream-switch/core/cap-boundary-witness.cfg) | 15 | 13 | 8 | `NoCapBoundary` が破れ、境界へ到達した。 |
| [旧 epoch の遮断](adr0267-stream-switch/core/stale-writer-safe.cfg) | 21 | 12 | 6 | 旧 epoch の `Player` は無効。反例なし。 |
| [旧 epoch への遷移](adr0267-stream-switch/core/stale-writer-witness.cfg) | 9 | 5 | 4 | `NoStaleWriter` が破れ、再起動直後の旧 epoch に到達した。 |
| [再接続への遷移](adr0267-stream-switch/core/reattached-writer-witness.cfg) | 13 | 9 | 4 | `NoReattachedWriter` が破れ、`Attach` 後の新 epoch に到達した。 |
| [空きブロック中の公開](adr0267-stream-switch/envelope/idle-block-publish-witness.cfg) | 111 | 70 | 11 | `NoIdleBlockPublish` が破れ、空きブロック中の新しい切り替えに到達した。 |

TLC 2.19 を各構成のディレクトリから `java -DTLA-Library=<標準モジュールのディレクトリ> -XX:+UseParallelGC -Xmx1g -jar <tla2tools.jar> -workers 2 -config <構成>.cfg StreamSwitch.tla` で実行した。面の正例は `-Xmx2g` を使い、240 段とスケジューラの二つのモデルでは最後のファイル名を各モデル名に変えた。優先ガードを加えた再検査のログは `/private/tmp/voxid-0267-priority-core/` と `/private/tmp/voxid-0267-priority-envelope/` に、追加の境界と旧 epoch とブロックのログは `/private/tmp/voxid-0267-a1-witness-core/` と `/private/tmp/voxid-0267-a1-snapshot/` に、240 段とスケジューラのログは `/private/tmp/voxid-0267-envelope240-park-*.log` と `/private/tmp/voxid-0267-scheduler-*.log` にある。`Model checking completed. No error has been found.` は正例の各ログで確認した。

## 残る検査

フェードの `FadeCompletes` は、連続した二つの不足または充足の後に抽象ゲインが端へ達することだけを確かめる。別モデルで 240 段の整数ゲインと空きの流れの不足計数不変を調べたが、実際の PCM 振幅列と聴感は確かめていない。統合モデルの不足カウンターは 2 で飽和するため、正確な総不足数を証明しない。`DLoad` で `dactive` を保存し、`DStore` はその値で不足を計数する。グローバルな `sw` で判定した旧式では、空きで始まったブロック中の公開を不足と誤計数する。`ClipExact` の期待値は切り替え位置、読了位置、先頭を書いた位置から求める。

進行性は有限の書き込み上限 `FillTo` と `WF_vars(Player)` などの弱公平性の下で調べた。無限補充の小さな循環モデルでは、操作優先なしに進行性が破れ、操作優先で反例が消えた。ただし、無限補充と面・フェードを一体にしたモデルではなく、実装のスケジューラの公平性まで証明しない。旧 epoch の書き手は、新しい共有メモリから排除する抽象であり、古いマッピング上の実際の書き込みはモデル化しない。[root ADR 0267](../adr/0267-protect-old-face-and-append-current-face.md) `A1` の四入力は有限モデル内で到達性と不変条件を検査したが、この抽象の範囲内の結果である。[root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) `A1` のフェード長と正確な不足数を面の切り替えと一体には検査していない。三つの OS の実装テストと原子メモリ順序の検証は、有限モデルと別の受けいれ条件である。

## 参考文献

- [root ADR 0262](../adr/0262-move-audio-file-playback-out-of-daemon.md) の「流れの受け渡し」。
- [root ADR 0266](../adr/0266-acknowledge-stream-switch-and-bound-position.md) の「不変条件」「受けいれ条件」。
- [root ADR 0267](../adr/0267-protect-old-face-and-append-current-face.md) の「実装すること」「不変条件」「受けいれ条件」。
- 本調査の TLA+ モデルと TLC 2.19 の出力。2026 年 12 月 26 日。
