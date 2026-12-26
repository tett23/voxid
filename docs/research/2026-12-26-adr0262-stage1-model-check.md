# 流れ切り替えのモデル検査

## 概要

[root ADR 0262](../adr/0262-move-audio-file-playback-out-of-daemon.md) の二つの面の切り替え手順を有限の TLA+ モデルで調べた。ADR の手順に沿う構成で、読む位置に対応しないサンプルへ到達する反例と、デーモンが読む途中の面にプレーヤーが書く反例が出た。ADR は一つでも性質が成り立たなければ実装を止めて起案し直すと定めるため、段階 1 の製品コードには着手していない。

## 範囲と方法

対象はコミット `15c5caaae539a498b6d984e4dac376e17732bf67` の [root ADR 0262](../adr/0262-move-audio-file-playback-out-of-daemon.md) と、[StreamSwitch.tla](adr0262-stream-switch/StreamSwitch.tla) の有限モデルである。モデルはサンプルの書き込み、公開、デーモンの読み込み、読了位置の更新を別の遷移とし、クラッシュと再起動も遷移に含めた。`Cap=6`、`Block=2`、`Margin=4`、`Head=2`、操作は最大 2 回の構成で、実際の 96,000 フレームの容量やメモリ順序は検査していない。

## 詳細

| 構成 | 結果 | 根拠 |
| --- | --- | --- |
| [1_nowait.cfg](adr0262-stream-switch/1_nowait.cfg) | 前の面の読了を待たない構成で `Clean` が破れた。これは ADR が求める修正前の反例である。 | 前回の TLC 実行で 1,332 distinct states、`bad="mixed"`。 |
| [2_adr.cfg](adr0262-stream-switch/2_adr.cfg) | ADR の `readPos >= switch.pos` による読了待ちでも `Clean` が破れた。デーモンが古い切り替え値を保持したまま、プレーヤーが次の面の先頭を公開できる。 | 下記の再実行で 9,641 distinct states、`bad="mixed"`。 |
| [2f_adr_face.cfg](adr0262-stream-switch/2f_adr_face.cfg) | 実行中のブロックが読む面への書き込みを禁じる `FaceCheck` を足すと、同じ待ち条件が `Clean` を破る。デーモンが古い面のブロックを読み終える前に、プレーヤーがその面へ次の操作を書ける。 | 下記の再実行で 2,530 distinct states、`bad="face"`。 |
| [4_ack_clamp.cfg](adr0262-stream-switch/4_ack_clamp.cfg) と [5_ack_clamp_idle.cfg](adr0262-stream-switch/5_ack_clamp_idle.cfg) | デーモンのブロック読了確認 `ack` と、書き終えた位置で切り替え位置を制限する `Clamp` をモデルに加えた構成は前回の TLC 実行で反例が出なかった。これらの追加は ADR の手順に含まれない。 | 前回の TLC ログで、それぞれ 1,959,765 および 317,109 distinct states を探索。 |

二番目の反例では、デーモンは古い面を `dr=4` から 2 フレーム読むブロックを始め、`readPos=4` のままになる。プレーヤーは切り替え位置 `4` の公開後に `readPos >= switch.pos` を満たすと判断し、デーモンが読んでいる古い面に次の操作を書き始める。モデルの `FaceCheck` はこの書き込みを検出する。

## 再現と残る問い

macOS 27.0 の TLC 2.19 で、`docs/research/adr0262-stream-switch/` を作業ディレクトリとして `java -DTLA-Library=<TLA+ 標準モジュールのディレクトリ> -XX:+UseParallelGC -Xmx1g -jar <tla2tools.jar> -workers 2 -config 2_adr.cfg StreamSwitch.tla` を実行した。結果は `Invariant Clean is violated`、17,668 generated states、9,641 distinct states であった。`-config 2f_adr_face.cfg` では同じエラー、4,473 generated states、2,530 distinct states であった。出力は `/private/tmp/voxid-0262-2.log` と `/private/tmp/voxid-0262-2f.log` に保存した。

前回の macOS 試作は、共有メモリ 49,152,000 bytes と曲用メモリ 536,870,912 bytes の `mlock` が成功した。実時間優先度の要求は `kr=0` で成功し、最大停止は 5.1 ms、通常優先度では 40.5 ms だった。負荷平均は開始時 157、終了時 108 で、実行時間、負荷平均 250 相当の 10 分、および Linux と Windows の実機結果は満たしていない。この試作の出力は `/private/tmp/claude-501/s/504766308673/scratchpad/adr0262s1/trial/out.txt` にある。

`ack` と `Clamp` を採用する設計、実際のメモリ順序、3 OS の実機試作は未決である。モデルの小さい容量から製品の全容量への一般化も未証明である。

## 参考文献

- [P1] tett23、[root ADR 0262](../adr/0262-move-audio-file-playback-out-of-daemon.md)、コミット `15c5caaae539a498b6d984e4dac376e17732bf67`、`docs/adr/0262-move-audio-file-playback-out-of-daemon.md` の「流れの受け渡し」「段階 1 の始めに確かめること」。
- [P2] 本調査の [TLA+ モデル](adr0262-stream-switch/StreamSwitch.tla)、構成ファイル、および上記の TLC 実行ログ。2026 年 12 月 26 日。
- [P3] macOS 試作の `t.c` と `out.txt`、`/private/tmp/claude-501/s/504766308673/scratchpad/adr0262s1/trial/`。2026 年 12 月 26 日。
