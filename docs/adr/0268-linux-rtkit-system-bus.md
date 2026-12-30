# ADR 0268: Linux のタイマースレッドに RTKit で実時間優先度を付ける

Status: accepted-pending

## 文脈

Linux の仮想デバイスまたはヘッドレス構成では、Voxid デーモンがタイマースレッドでオーディオグラフを進める。
[ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md) は RTKit、直接の `SCHED_FIFO`、RTKit による nice の補助という順を定めた。
具象 D-Bus クライアントは後続の ADR に委ね、現在のタイマースレッドでは直接の `SCHED_FIFO` だけを試す。
通常ユーザーが直接の `SCHED_FIFO` を取得できない環境でも、システムの RTKit が許可する範囲で実時間優先度を利用したい。

## 調査した事項

既存の `LinuxAudioWorkgroup` は `RtKitClient` を受け取れる。
実行経路の `run_timer_loop` はクライアントを渡さず、初回ブロック処理の後でガードを取得する。
アダプターが調整する `RLIMIT_RTTIME` はソフト上限だけである。[R1]

RTKit はシステム D-Bus にある優先度仲介サービスであり、送信元と対象スレッドを照合する。
`MakeThreadRealtime` は呼び出し元プロセス内の Linux カーネル TID と優先度を受け取る。
サーバーは `RLIMIT_RTTIME` のハード上限が公開値 `RTTimeUSecMax` 以下であることを検査する。
また、実時間優先度には Polkit の `org.freedesktop.RealtimeKit1.acquire-real-time` の許可が要る。
上流の既定ポリシーはローカルセッションの要求を許可し、任意の呼び出し元からの要求を拒否するため、セッションのないヘッドレス環境でも許可されるとは限らない。[R5]
通常ユーザーが下げたハード上限は同じプロセスから戻せず、その上限はプロセス内で共有される。
既定の RTKit は `SCHED_RR` と `SCHED_RESET_ON_FORK` を付ける。
解除時に通常ユーザーが `SCHED_RESET_ON_FORK` を消すとカーネルが拒否する。[R2] [R3]

ローカルコンテナの RTKit 0.13 では、UID 1000、実効 capability なし、`RLIMIT_RTPRIO=0:0` の試作スレッドが、100,000 µs のハード上限と Polkit の許可を得た条件で `SCHED_RR` の優先度 1 を取得した。
同じ通常ユーザーの直接の `SCHED_FIFO` は `EPERM` となり、ハード上限が無限のままソフト上限だけを下げた試行では RTKit も要求を拒否した。

PulseAudio の仮想出力を使った独立試作では、負荷ありで各優先度を 30 秒ずつ 2 回測った。
通常優先度から `SCHED_RR` に切り替えると、起床間隔の p99 は 58.995〜78.238 ms から 8.711〜9.335 ms に下がり、仮想出力からキャプチャした PCM の欠落は 475〜601 回から 30〜40 回に減った。
欠落の合計も 14,895〜16,105 ms から 320〜360 ms に減った。
負荷なしの各 1 回では、RTKit を使った試行の方が欠落が多かった。
Voxid 本体や物理オーディオデバイスはこの比較の対象外である。
負荷、PCM の判定方法、欠落の最大値は[コンテナでの音切れ調査](../research/linux-rtkit-audio-dropouts.md)に記録した。

## 実装すること

### D-Bus クライアントと対象スレッド

Linux の `voxid` クレートに、既存の `RtKitClient` を実装する具象クライアントを置く。
システムバスの `org.freedesktop.RealtimeKit1` に接続し、`/org/freedesktop/RealtimeKit1` の `org.freedesktop.DBus.Properties.Get` で `MaxRealtimePriority`、`RTTimeUSecMax`、`MinNiceLevel` を読む。
各値の D-Bus variant は順に `i`、`x`、`i` として検証する。
実時間優先度には設定値とサーバー上限の小さい方を使う。
D-Bus 通信には Linux ターゲットだけで既存の依存関係と揃えた `zbus` を使う。

要求先は、Voxid デーモンの `TimerFallback` インスタンスごとに一つあるタイマースレッドである。
対象スレッド自身が `gettid()` で得た TID を指定し、同じプロセスのシステムバス接続から要求する。
スレッドは作業バッファの確保後、最初のオーディオブロックの処理前に、一度だけ接続、プロパティ取得、優先度の設定を行う。
最初のタイマー期限はこの初期化を終えた時刻から計算する。
バスへの接続と認証、プロパティ取得、昇格要求の非同期処理には、全体で単調時計の 250 ms を上限とする一つの期限を適用する。
期限は接続前に定め、RPC ごとに延ばさない。
期限切れ以降は追加の D-Bus 要求を送らない。
ブロック処理に入ってからは D-Bus 通信を行わない。

### 実時間 CPU 時間の上限

Voxid 本体は `RLIMIT_RTTIME` のハード上限を変更しない。
RTKit を使うデーモンの起動元で、有限かつ正のハード上限を `RTTimeUSecMax` 以下に設定する。
systemd では `voxid-engine.service` のユーザーサービスへのドロップインで `LimitRTTIME=` を指定する。
単独起動時は通常ユーザーが `prlimit --rttime=<soft>:<hard> -- …` で指定する。
両方の手順と、RTKit の公開値、現在の上限、設定値の単位を README と仕様に記す。
既存の起動環境が課す厳しい上限は保つ。
`LimitRTTIME=` と `prlimit --rttime` の単位なしの設定は µs とする。
ユーザーサービスは管理プロセスから引き継いだハード上限を超えられないため、配布ユニットに固定値を入れない。[R4]
ハード上限が無限、0 または RTKit の上限を超える場合と、ソフト上限が 0 の場合は、`MakeThreadRealtime` を送らず、現在のフォールバック手順に進む。
この呼び出し経路では、[ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md) が定めた実時間要求前のソフト上限調整を、起動元が設定した上限の検査に置き換える。
ライブラリは `RLIMIT_RTTIME` を書き換えず、起動元で設定されたソフト上限とハード上限を使う。
この条件で失敗した場合の起動診断には、必要なハード上限と現在の上限を記録する。
サービスの導入手順では、通常ユーザーの実行環境で Polkit が実時間優先度の要求を許可することを確認する。
拒否された場合の起動診断には、失敗したサービスとアクション、許可条件の確認先を記録し、既存のフォールバックで処理を続ける。
稼働先の Polkit ポリシーは Voxid から変更しない。

### フォールバックと終了

RTKit を利用できないときは直接の `SCHED_FIFO`、利用可能な RTKit の nice 補助、通常優先度の順に進む。
nice 補助を使った場合は、実時間優先度の取得として報告しない。
起動診断には取得経路、失敗段階、**取得確認済み**、**フォールバック**、または**返信待ちの期限切れ**を記録する。
昇格要求の送信後に期限切れとなった場合は、サービスが処理を終えている可能性がある。
この場合はそのインスタンスへ別の昇格要求を送らず、通常のグラフ処理を継続する。
RTKit の実時間要求または直接の `SCHED_FIFO` の成功時は、対象スレッドのカーネルポリシーと優先度を読んで付与を確認する。
優先度の再取得をブロック周期で行わない。

ガードは同じスレッドで破棄する。
RTKit による昇格を解除するときは、`SCHED_RESET_ON_FORK` を保持したまま開始時の非実時間ポリシーへ戻す。
復帰に失敗した場合も、通常の停止手順の最後に専用タイマースレッドが終了する。
昇格の返信待ちが期限切れとなった場合も同じスレッドで通常の停止まで処理を続け、停止手順の最後のスレッド終了で優先度の有効範囲を閉じる。
後続の処理で同じスレッドを再利用しない。

## 実装しないこと

CPAL や PipeWire が所有するコールバックスレッドは、それらのバックエンドが優先度を管理する。
この ADR の接続先はデーモン所有のタイマースレッドに限る。

## 不変条件

- `I1`: 一つのタイマースレッドへの RTKit 初期化は最初のブロック前の 1 回であり、各要求の対象 TID はそのタイマースレッド自身の TID である。
- `I2`: RTKit 初期化の 250 ms の期限が過ぎた後、当該インスタンスは新しい D-Bus 要求を送らない。
- `I3`: タイマースレッドの初期化はデーモンの `RLIMIT_RTTIME` を変更せず、ソフト上限が正かつハード上限が RTKit の上限以下のときにだけ `MakeThreadRealtime` を送る。
- `I4`: 実時間優先度を報告するのは、対象スレッドのカーネルポリシーと優先度から取得を確認したときである。
- `I5`: 初期化を終えたタイマースレッドはブロック処理中に D-Bus を呼ばず、終了後は再利用されない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| グラフのワーカースレッドとタイマースレッドが同時に起動する | タイマースレッドの TID だけを要求する | I1 |
| ハード上限が無限または公開値より 1 µs 大きい、あるいはソフト上限が 0 | RTKit の実時間要求を送らず、元の上限を保つ | I3 |
| ソフト上限が正で、ハード上限が公開値と同じか 1 µs 小さい | 元の上限のまま実時間要求に進む | I3 |
| 返信が期限を超える | D-Bus の追加要求を止め、タイマーループを開始する | I2, I5 |
| 返信成功で対象のポリシーが通常優先度 | 起動診断は取得確認済みと扱わない | I4 |

## 受けいれ条件

- `A1`: ローカル Linux コンテナで、通常ユーザーかつ `CAP_SYS_NICE` を持たない Voxid デーモンのタイマースレッドに、実際の RTKit を介して実時間優先度が付く。
- `A2`: RTKit が存在しない、要求を拒否する、または応答しない環境でも、タイマースレッドが期限付きの初期化を終え、音声ブロックの出力を続ける。
- `A3`: 同じ負荷、バッファ周期、音声入力および出力先で、通常優先度と RTKit 付与後の起床間隔およびキャプチャ音声の欠落を比較して記録する。

## テスト設計

I1〜I5 と A2 は、モックバスと制御可能な単調時計を使って検査する。
接続、認証、プロパティ取得、返信のいずれが止まっても、初期化全体の期限が増えないことを確かめる。
サービスなし、拒否、型の違うプロパティ、上限ちょうど、ソフト上限 0、優先度 0、返信なしの各経路で、タイマースレッドの出力開始と診断を検査する。
Linux のほか、既存の Windows、macOS、WASM のビルドで D-Bus クライアントが対象外となることを確かめる。

A1 は、隔離したコンテナのシステムバスで RTKit を起動し、Voxid を通常ユーザーで動かして確認する。
RTKit と Voxid の権限を分け、Voxid の有効 capability、TID、カーネルが報告するポリシーと優先度、親から引き継いだリミットを採取する。
対象外のスレッドの優先度も取得する。
コンテナでは RTKit、専用システムバス、Voxid が同じ PID 名前空間を使う。
終了時にリセットフラグのある実時間ポリシーから非実時間ポリシーへ戻るか、専用スレッドが消えたことを観測する。

A3 は、[コンテナでの音切れ調査](../research/linux-rtkit-audio-dropouts.md)の比較を Voxid の実装で繰り返す。
周期ごとの起床間隔を記録し、同じ試行でキャプチャした PCM の既知入力に対する欠落を数える。
欠落の回数、合計時間、最長時間を通常優先度と RTKit で報告し、デバイス構成と負荷を添える。
特定の VM で得た遅延や欠落の数値は、各 Linux 環境の保証値にしない。

## トレードオフ

起動元でハード上限を設定すると、デーモンにプロセス全体の不可逆な設定変更を委ねずに済む。
上限を設定しない環境では RTKit による実時間昇格をスキップするため、導入手順には RTKit と起動環境の両方を含める必要がある。
D-Bus の往復を最初のブロック前に置くと、開始待ちが増える代わりに稼働中の音声処理から通信を外せる。

## 参考文献

- [R1] Voxid `3acc548`、[`LinuxAudioWorkgroup`](https://github.com/tett23/voxid/blob/3acc5488b486115a257ebcb7e3b8622c029978ff/crates/voxid/src/rt_workgroup.rs#L1242) と [`run_timer_loop`](https://github.com/tett23/voxid/blob/3acc5488b486115a257ebcb7e3b8622c029978ff/crates/voxid/src/io.rs#L2300)。
- [R2] RealtimeKit、[D-Bus インターフェース](https://raw.githubusercontent.com/heftig/rtkit/master/org.freedesktop.RealtimeKit1.xml) と 0.14 の [`rtkit-daemon.c`](https://sources.debian.org/src/rtkit/0.14-1/rtkit-daemon.c/) の `verify_process_rttime`、`process_set_realtime`、`dbus_handler`。
- [R3] Linux man-pages、[`getrlimit(2)`](https://man7.org/linux/man-pages/man2/getrlimit.2.html) の `RLIMIT_RTTIME`、[`sched(7)`](https://man7.org/linux/man-pages/man7/sched.7.html) の reset-on-fork。
- [R4] systemd、[`systemd.exec(5)`](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html#LimitCPU=) の `LimitRTTIME=` とユーザーサービスの上限。
- [R5] RealtimeKit、[既定の Polkit ポリシー](https://raw.githubusercontent.com/heftig/rtkit/master/org.freedesktop.RealtimeKit1.policy) の `acquire-real-time` と `acquire-high-priority`。
