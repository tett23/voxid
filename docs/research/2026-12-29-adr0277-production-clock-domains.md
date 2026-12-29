# 本番の物理 512 フレームと AUHAL のコールバック

## 観測

本番相当の設定で現行版を動かすと、FOSTEX HP-A4 は 44.1 kHz・512 フレーム、Voxid は 48 kHz だった。[P1]
ベンチマークのタップ入力は 512 フレームで、CoreAudio のサンプル時刻とホスト時刻の差は 48,000 Hz に対応した。
出力側は 557 または 558 フレームで、同じ方法で求めたレートは約 48,001 Hz、連続するホスト時刻の差の中央値は 11.610 ms だった。

```mermaid
flowchart LR
  tap["システム音声タップ<br/>48 kHz・512 フレーム"] --> ring["Voxid の入力リング"]
  ring --> graph["48 kHz のグラフ"]
  graph --> auhal["AUHAL の出力コールバック<br/>557 / 558 フレーム"]
  auhal --> fostex["FOSTEX HP-A4<br/>44.1 kHz・物理 512 フレーム"]
```

## 512 フレームの測定箇所

物理出力の 512 フレームは 44.1 kHz では 11.610 ms で、同じ時間に 48 kHz では約 557.279 フレームを処理する。
この換算は観測した AUHAL 出力の 557／558 フレームと整合する。
Voxid の状態表示の 512 は物理デバイスの値と一致するが、48 kHz 側の一回の処理フレーム数とは一致しない。

現行版の無負荷の予備測定で、入力と出力のマーカーのサンプル時刻差は p95 40.124 ms だった。[P1]
入力公開から出力要求までを別に数えると p95 は 22.467 ms だった。
この差があるため、候補の評価には同一コールバックの処理時間に加えて、出力と入力の両方のサンプル時刻が必要である。

## 共用レートを保持する候補

CoreAudio はタップを再生用 Aggregate Device の入力にできる。[P2]
FOSTEX を主デバイスのまま使う場合は、物理 I/O が 44.1 kHz のままでも 48 kHz のグラフを同じ速度で処理する必要がある。
Aggregate Device のコールバックから物理サンプルを 48 kHz のグラフに無変換で渡すと処理の時間基準が変わる。
候補の測定には、入出力の各レート、変換も含むマーカーのサンプル時刻と録音、実デバイスの試験前後の値が必要である。

## 参考文献

- [P1] [現行経路の予備測定](../benchmarks/2026-12-29-adr0277-production-512-smoke.md) と同記録の `input.tsv`、`output.tsv`。
- [P2] Apple, [Capturing system audio with Core Audio taps](https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps) のタップと Aggregate Device の節。
