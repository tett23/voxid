# Linux の RTKit による起床間隔と音切れの比較

## 概要

Colima 上の Linux コンテナで、capability を持たない通常ユーザーの生成スレッドに RTKit 経由で実時間優先度を付与できた。
高負荷の各 30 秒の比較 2 組では、起床間隔の p99 が通常優先度の 58.995〜78.238 ms から RTKit の 8.711〜9.335 ms に、録音 PCM の欠落合計が 14.895〜16.105 秒から 0.320〜0.360 秒に減った。
無負荷の各 1 試行では同じ改善は見られなかった。
結果は仮想出力へ試験音を送ったプローブのもので、Voxid の製品経路では未確認である。

## 調査の範囲

Linux の通常ユーザーから、自分の音声処理スレッドに実時間優先度を取得できる条件を調べる。
既存の [Linux 起床間隔の調査](https://github.com/tett23/voxid/blob/3acc5488b486115a257ebcb7e3b8622c029978ff/docs/research/2026-12-26-linux-stream-wakeup-latency.md)では、直接設定した `SCHED_FIFO` でタイマーの起床間隔が改善した。
今回は、D-Bus 経由で RTKit に昇格を依頼し、起床間隔と出力 PCM の欠落を別々に計測する。

## RTKit と Voxid の接続点

| 項目 | 確認した事実 | 根拠 |
| --- | --- | --- |
| 対象スレッド | system bus の `org.freedesktop.RealtimeKit1` に、対象スレッドのカーネル TID と要求優先度を渡す。優先度の上限は `MaxRealtimePriority` で取得する。 | [P1] |
| 許可条件 | RTKit は Polkit で呼び出し元の許可を検査する。ヘッドレスコンテナの試行では、この許可がない状態で拒否された。 | [P1] [P7] |
| CPU 時間の上限 | RTKit 0.14 の `verify_process_rttime` は、`RLIMIT_RTTIME` の hard limit が有限で、`RTTimeUSecMax` 以下であることを調べる。リソース上限はプロセスの全スレッドで共有される。 | [P2] [P3] |
| 優先度の適用と終了 | RTKit 0.14 は設定された実時間ポリシーに `SCHED_RESET_ON_FORK` を加えて適用する。通常ユーザーが後からポリシーを戻す場合も、このフラグを維持する必要がある。 | [P2] [P4] |
| Voxid の現状 | Linux の `TimerFallback` は RTKit クライアントを渡さずに `LinuxAudioWorkgroup::new()` を呼ぶ。既存アダプターは RTKit を差し込めるが、CPU 時間の上限を調整する処理は soft limit だけを変える。 | [P5] |
| PipeWire との関係 | PipeWire の RT モジュールは自分が管理する処理スレッドを昇格させる。Voxid のタイマースレッドを対象とするには、そのスレッドへの要求が別途必要となる。 | [P5] [P6] |

RTKit を利用するプロセスには、起動時から有限の hard limit を持たせる構成が使える。
通常ユーザーは hard limit を下げられるが、下げた値を後で引き上げるには権限が要る。
したがって、ライブラリのスレッド参加処理からプロセス全体の hard limit を暗黙に下げると、その影響はスレッド終了後にも残る。[P3]

## RTKit の付与を確認した試行

Colima の Linux 6.8.0-117 aarch64 上で、Debian 13.8 コンテナに RTKit 0.13-5.1+b1、D-Bus 1.16.6、PulseAudio 17.0 を入れた。
専用の system bus 上で RTKit を起動し、ヘッドレス環境の Polkit には試験ユーザーと実時間付与アクションに限った許可を設定した。
試験クライアントは UID 1000 で起動し、有効・許可・境界 capability がすべて 0、`NoNewPrivs=1`、`RLIMIT_RTPRIO=0:0` を確認した。

同じ試験ユーザーの直接の `SCHED_FIFO` 要求は `EPERM` だった。
`RLIMIT_RTTIME` が soft 100,000 µs、hard 無限の場合、RTKit は `AccessDenied` を返した。
soft と hard をともに 100,000 µs にすると、同じサービスと許可の下で RTKit が優先度 1 を付与した。
カーネルが返したポリシーは `SCHED_FIFO | SCHED_RESET_ON_FORK` だった。
この予備試行ではサービスを FIFO に設定した。
最終比較は RTKit の既定ポリシーで実施し、生成スレッドが開始から終了まで `SCHED_RR | SCHED_RESET_ON_FORK` の優先度 1 であることを確かめた。
libpulse の補助スレッドは通常優先度のままだった。
クライアントとサービスのログは `/private/tmp/voxid-rtkit-measure-final/` にある。

## 測定経路

```mermaid
flowchart LR
    T["5 ms 周期の試験音生成スレッド"] --> P["PulseAudio 仮想出力"]
    P --> C["モニターの PCM を録音"]
    T --> W["起床間隔を記録"]
    C --> D["試験音区間の無音を集計"]
    R["RTKit"] -.-> T
```

### 条件

再生スレッドは 48,000 Hz、モノラル、S16LE の 1 kHz 方形波を 240 フレームずつ出力する。
開始と終了には振幅の異なる目印ブロックを送り、録音の前後に入る無音を集計から外す。
無音の計測には PulseAudio の `module-null-sink` のモニターを `parec` で録音した PCM を使う。
起床間隔は、単調時計の 5 ms の絶対期限で動く生成スレッドが記録した実起床時刻の差とした。
録音に含まれる連続したゼロサンプルが 48 フレーム（1 ms）以上続いたときを、無音による欠落 1 回と数えた。
入力の振幅は常に非ゼロであるため、この判定は試験音のゼロ交差と欠落を区別できる。

コンテナの cpuset は 2 vCPU、CPU クォータはなし、メモリ上限は 768 MiB とした。
生成スレッドと負荷スレッドを CPU 1、libpulse の補助スレッドと PulseAudio、録音を CPU 0 に配置した。
再生先は rewind を無効にした null sink とし、再生バッファの要求値を 20 ms、プリバッファを 10 ms とした。
負荷時には CPU 1 で通常優先度の runnable スレッドを 63 本動かした。
通常優先度と RTKit の試行で、同じ生成処理、録音経路、バッファ設定、有限の `RLIMIT_RTTIME` を使った。
無負荷の対照を各 30 秒、高負荷を 30 秒ずつ 2 組測り、2 組目では順序を反転した。
別の対照では生成を意図的に一時停止し、録音 PCM が欠落を検出できることを確かめた。

## 結果

| 条件 | 起床間隔の標本数 | 起床間隔 p99 | 最大起床間隔 | PCM 欠落回数 | PCM 欠落合計 | 最長の PCM 欠落 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 無負荷、通常 | 5,758 | 11.972 ms | 53.273 ms | 126 | 1,200 ms | 55 ms |
| 無負荷、RTKit | 5,663 | 13.215 ms | 60.791 ms | 151 | 1,675 ms | 60 ms |
| 高負荷 1、通常 | 3,010 | 58.995 ms | 1,217.935 ms | 475 | 14,895 ms | 1,235 ms |
| 高負荷 1、RTKit | 5,935 | 9.335 ms | 23.523 ms | 40 | 320 ms | 30 ms |
| 高負荷 2、RTKit | 5,928 | 8.711 ms | 60.078 ms | 30 | 360 ms | 65 ms |
| 高負荷 2、通常 | 2,772 | 78.238 ms | 252.522 ms | 601 | 16,105 ms | 265 ms |
| 無負荷、75 ms の意図的な停止 | 917 | 15.288 ms | 80.508 ms | 35 | 390 ms | 75 ms |

高負荷では、RTKit を使った両方の試行で起床間隔の p99 と、録音された無音の回数、合計、最長が小さかった。
高負荷試行の録音の目印間は 29.945〜30.000 秒であり、区間内の PCM は期待した振幅 ±9,000 または 0 だった。
起床が遅れた場合は過ぎた周期を飛ばすため、通常優先度の試行では起床間隔の標本数が少ない。
p99 にはこの欠測周期を補わず、録音 PCM の無音時間で出力への影響を別に数えた。

無負荷では RTKit の試行のほうが無音が長かった。
各条件 1 回の観測であり、負荷のない環境での効果は確定できない。
意図的に約 2.5 秒の位置で生成を止めた試行では、録音でも開始から 2.475 秒の位置に最長 75 ms の無音が現れた。

生ログは `/private/tmp/voxid-rtkit-measure-final/` の `*.ns`、`*.pcm`、`*.log` に、集計は同じディレクトリの `summary.tsv` にある。

## 再現

試験用ソース、起動と集計のスクリプト、コンテナ内だけに適用する Polkit ルールを `/private/tmp/voxid-rtkit-trial/` に置いた。
ソース一式のアーカイブは `/private/tmp/voxid-rtkit-repro-source.tar.gz`、linux/arm64 のイメージアーカイブは `/private/tmp/voxid-rtkit-trial-linux-arm64.tar.gz` にある。
イメージアーカイブは 589,961,639 bytes、SHA-256 は `b92aaa889f72ae4dfee5a0ef0cc6c6f9672ccdce7ee7b1904638631a1f74f591` である。
ソースアーカイブの SHA-256 は `83e799d79e4f6f6a8a337bb54805e23ac23c21c91ca2fadfd2d3508a3793193a` である。
コンテナは外部ネットワークを無効にして起動する。
RTKit デーモンに昇格を行う権限を与え、音声クライアントと負荷スレッドからは capability を除いた。
バッファ条件は `probe.c` と `run.sh` にある。

```sh
mkdir -p /private/tmp/voxid-rtkit-trial
tar -xzf /private/tmp/voxid-rtkit-repro-source.tar.gz -C /private/tmp/voxid-rtkit-trial
gzip -dc /private/tmp/voxid-rtkit-trial-linux-arm64.tar.gz | docker --context colima load
sh /private/tmp/voxid-rtkit-trial/launch.sh replay
sh /private/tmp/voxid-rtkit-trial/score.sh /private/tmp/voxid-rtkit-measure-replay
```

## 限界

録音は仮想出力に現れた音切れを測る。
この試験は Voxid デーモン、物理オーディオ機器、実機の PipeWire グラフを通らない。
集計対象は連続無音であり、無音を伴わない波形の重複や位相の不連続は別の観測を要する。
ホストでの vCPU の停止や、同じ CPU 上で動くデバイス処理が音に及ぼす影響は、この比較から切り分けられない。
Voxid の実装後は、同じ入力と判定を製品の仮想出力で再実行する。

## 参考文献

- [P1] RTKit 0.14、[README の Advanced clients](https://sources.debian.org/src/rtkit/0.14-1/README)。
- [P2] RTKit 0.14、[`rtkit-daemon.c` の `verify_process_rttime` と `process_set_realtime`](https://sources.debian.org/src/rtkit/0.14-1/rtkit-daemon.c/)。
- [P3] Linux man-pages、[getrlimit(2) の `RLIMIT_RTTIME` と NOTES](https://man7.org/linux/man-pages/man2/getrlimit.2.html)。
- [P4] Linux man-pages、[sched(7) の Resetting scheduling policy for child processes](https://man7.org/linux/man-pages/man7/sched.7.html)。
- [P5] Voxid のコミット `3acc5488b486115a257ebcb7e3b8622c029978ff`、[`io.rs` の Linux タイマースレッド](https://github.com/tett23/voxid/blob/3acc5488b486115a257ebcb7e3b8622c029978ff/crates/voxid/src/io.rs#L2359) と [`rt_workgroup.rs` の RTKit 適用処理](https://github.com/tett23/voxid/blob/3acc5488b486115a257ebcb7e3b8622c029978ff/crates/voxid/src/rt_workgroup.rs#L1251)。
- [P6] PipeWire 1.6.12、[RT module](https://docs.pipewire.org/page_module_rt.html)。
- [P7] RTKit 0.14、[Polkit アクション定義](https://sources.debian.org/src/rtkit/0.14-1/org.freedesktop.RealtimeKit1.policy) の `org.freedesktop.RealtimeKit1.acquire-real-time`。

## Voxid 本体での比較

### 測定経路と比較条件

独立プローブに加えて、[RTKit の接続を実装した Voxid](../adr/0268-linux-rtkit-system-bus.md) の `TimerFallback` を測った。
`voxid run --foreground` で仮想出力を持つデーモンを起動し、`voxid foley play tone on` で既知の連続試験音を流した。
出力は PipeWire の `Audio/Source` ノードを通り、`pw-record` で録音した。

```mermaid
flowchart LR
    F["既知の PCM 試験音"] --> V["Voxid の Foley 再生と TimerFallback"]
    V --> D["Voxid の仮想出力"]
    D --> P["PipeWire で録音"]
    V --> W["処理ブロック開始時刻を採取"]
    P --> C["録音 PCM の連続無音を集計"]
```

通常優先度と RTKit を、同じ試験用バイナリ、Voxid 設定、録音経路で比較した。
通常優先度の試行では Voxid だけに存在しない system bus のソケットを指定して、RTKit の昇格要求が成立しないようにした。
RTKit の試行ではコンテナ内の system bus を使い、試験用ユーザーにだけ昇格を許可した。
どちらも UID 1000、capability なし、`RLIMIT_RTPRIO=0:0`、`RLIMIT_RTTIME=100000:100000` とした。
Voxid と PipeWire のその他のスレッドで昇格の有無が変わらないよう、今回のコンテナでは PipeWire の RT モジュールを停止した。

サンプルレートを 48 kHz、Voxid のブロックと PipeWire の quantum と上限を 256 フレームに揃えた。
Voxid のタイマースレッドと CPU 負荷を CPU 1 に、PipeWire と録音および Voxid のほかのスレッドを CPU 0 に置いた。
起床間隔を測るため、別コピーの Voxid のタイマーループに、ブロックごとの単調時計時刻を事前確保したメモリへ記録する処理だけを足した。
時刻はデーモン停止時に書き出す。

`pw-record` で得た 48 kHz、ステレオの PCM は、30 秒試行では前後各 1 秒を含む 32 秒分を記録した。
前後各 1 秒を除き、両チャンネルがともに 0 の区間が連続 48 フレーム（1 ms）以上続く場合を、録音上の音切れ 1 回と数えた。
起床間隔は、先頭の PCM チャンクが録音側に届いた時点から 1 秒後を始点とする、単調時計上の同じ長さの区間で集計した。
PCM のサンプル時計と単調時計のずれ、および最初のチャンクの配送遅延があるため、個別の起床遅延と無音の照合には使っていない。

### 結果

Colima の Debian 13.8 arm64 コンテナで、無負荷の試行を各条件 1 回、高負荷の試行を各条件 2 回行った。
高負荷時は通常優先度の runnable スレッドを CPU 1 で 63 本動かした。
各試行は 30 秒、2 組目の高負荷試行では通常優先度と RTKit の実行順を逆にした。
通常優先度側は `SCHED_OTHER`、nice 0、RTKit 側は `SCHED_RR | SCHED_RESET_ON_FORK`、優先度 20 であることをカーネルから確認した。

| 条件 | 起床間隔の標本数 | 起床間隔 p99 | 最大起床間隔 | PCM 欠落回数 | PCM 欠落合計 | 最長の PCM 欠落 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 無負荷、通常 | 5,284 | 14.069 ms | 47.234 ms | 340 | 1,669.333 ms | 13.333 ms |
| 無負荷、RTKit | 5,289 | 13.483 ms | 27.946 ms | 350 | 1,706.667 ms | 21.333 ms |
| 高負荷 1、通常 | 1,641 | 79.730 ms | 179.956 ms | 830 | 21,218.667 ms | 162.667 ms |
| 高負荷 1、RTKit | 5,583 | 5.739 ms | 42.581 ms | 12 | 74.667 ms | 10.667 ms |
| 高負荷 2、RTKit | 5,617 | 5.377 ms | 26.727 ms | 3 | 16.000 ms | 5.333 ms |
| 高負荷 2、通常 | 1,605 | 74.649 ms | 978.122 ms | 818 | 21,410.667 ms | 997.333 ms |

高負荷の両試行で、RTKit を使うと起床間隔の p99 と、録音上の音切れの回数、合計、最長が減った。
高負荷の集計対象は全試行で 1,440,000 フレームで、PCM は期待した ±12,000 または両チャンネルが 0 だった。
通常優先度の高負荷時は処理できたブロックが少ないため、起床間隔の標本数には差がある。
無負荷の各 1 試行では、RTKit 側の起床間隔の最大値は小さく、録音の無音合計はわずかに長かった。
無負荷の通常優先度側では、期待振幅とゼロのどちらでもないフレームが 1,360 個あり、両方の無負荷試行で 32 秒分の PCM を受け取るまでに実時間で約 34 秒かかった。
無負荷での効果をこの試行数から判断することはできない。

### フォールバックの対照試験

Polkit が実時間要求と nice 補助の両方を拒否したとき、Voxid は通常優先度へフォールバックした。
別の試行では、D-Bus の Unix ソケットが認証データを受信した後に応答を止めた。
Voxid は起動診断に `stage=system_bus error=deadline_exceeded` を記録し、通常優先度で最初のブロックを処理した。
認証データを試験側が受信してから最初のタイマーブロックまでの区間は 249.881 ms だった。
この二つの対照ではそれぞれ 5 秒、240,000 フレームを集計し、1 ms 以上の無音は 0 回だった。
system bus が存在しない場合と、`RLIMIT_RTTIME` のハード上限が無限の場合にも、通常優先度で音声処理が続くことを確認した。
対照試験の録音とログは `/private/tmp/voxid-0268-product/final-controls/` と `/private/tmp/voxid-0268-product/monotonic-smoke/` にある。

### 再現と限界

計測スクリプトと設定は `/private/tmp/voxid-0268-product/reproduce.tar.gz`、手順は同じディレクトリの `reproduce.txt` にある。
コンテナは Linux 6.8.0-117、PipeWire 1.4.2、WirePlumber 0.5.8、RTKit 0.13 を使用した。
Rust 1.101.0 で `cargo build --locked -j2 -p voxid-cli --features native-pipewire` を実行した。
計測時のソースと最終実装の差分は、タイマーの時刻採取と、D-Bus の型の再公開先の表記、単体テストの変更である。
計測バイナリの SHA-256 は `387bae6c52b097805eba566e7360e7dabf12f54605bff4a6eeb67960fdf20e8e` である。
波形、時刻列、カーネルから読んだ優先度、Voxid と RTKit のログは `/private/tmp/voxid-0268-product/full-product/` に、集計は同じディレクトリの `summary.tsv` にある。
これらの録音はコンテナ内の仮想出力までを検査したもので、物理デバイスの音切れや一般的な負荷条件での改善量を確定するものではない。
