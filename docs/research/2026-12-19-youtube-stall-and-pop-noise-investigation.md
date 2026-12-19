# YouTube 再生停止（スピナー）とプチノイズの実機調査記録（2026-12-19）

## 概要

本調査では、macOS 実機（Apple M1 Max、10 cores）で同時に報告された 2 つの症状（YouTube 動画の再生が止まりスピナーが回る現象と、音声に時折プチノイズが混入する現象）について、原因の切り分けを行った `[P9]`。
あわせて、[ADR 0180](../adr/0180-buffer-size-switch-crackling-and-degraded-io.md) `[P3]` および [ADR 0181](../adr/0181-gui-view-switch-cpu-optimization.md) `[P4]` の調査で取得した実測値とソースコード根拠 `[P8]` を照合した。

本調査における切り分けの結論は、2 つの症状で大きく異なる。
第一の症状である YouTube 再生停止（スピナー）は、ICMP 疎通、DNS 解決、および Cloudflare へのスループットが健全であり、現時点のログだけでは原因を特定できない（判定不能、追加採取が必要）。
第二の症状である時折のプチノイズは、物理オーディオデバイスのサンプルレート不一致（`44100 Hz` と `48000 Hz` の混在）に伴う CoreAudio リサンプル介入（`Resampler2`）、`voxid` の非同期サンプルレート変換（ASRC）とリングバッファ境界の無フェード処理、およびホスト高負荷が重なった音声系由来である可能性が濃厚である。

なお、本記録では実際に計測またはコード確認した事実と、推測および未確認事項を厳密に区別する。
未確認のまま残っている事項は全 9 項目あり、YouTube スピナー発生時の Stats for nerds（`Buffer Health`、`Dropped Frames`、`Connection Speed`、`Network Activity`）、`en1` オフおよび Chrome `--disable-quic` 実施時の改善有無、物理 USB オーディオインターフェースを `48000 Hz` に統一した際の CoreAudio リサンプル介入（`Resampler2`）解消とプチノイズ変化、`bench_direct` および `emet` の用途と停止時の `HAL_client_IO_duration` 変化、`HAL_client_IO_duration` の予算超過総回数と発生周期、`22:13:42` の `HALS_OverloadMessage` 2 件が `sample 3401 2` 以外の要因でも発生していたか、Process Tap 集約デバイスの実バッファ長（`128` か `512` か）、`voxid` デーモン起動警告や xrun 発生ログ（FD `1/2` が `/dev/null` のため消失）、および `netstat -s -p udp` の `27` 件ドロップの発生プロセスと時刻である。

## 範囲と方法

本調査の対象は、macOS 実機（Apple M1 Max、10 cores）上で稼働中の `voxid`、`voxid-gui`、`coreaudiod`、`usbaudiod`、Chrome、およびホストのネットワーク経路である。
ソースコードと採択済み ADR の照合基準は `main`（`4c98283`）とする。
なお、提案中の `ADR 0182`、`ADR 0183`、`ADR 0184` は `main` 未収録であり、本リポジトリの別 worktree（`.worktrees/adr-proposals`）で管理されているため、本記録では相対リンクを貼らず未収録である旨を明記して参照する。

対象外は、`voxid` 本体のコード修正、実機設定の変更、ネットワーク機器の設定変更、および YouTube サーバー側の内部障害調査である。
調査方法は、読み取り専用のシステム計測（ホスト負荷、プロセス負荷、音声デバイス構成、`/usr/bin/log show`、`sample`、`lsof`、`ping`、`ping6`、`dig`、`curl`、`netstat`）と、リポジトリ内ソースコードおよび関連 ADR の照合である。
生ログファイルはリポジトリへ保存しておらず、本記録の数値は実測時に採取された出力値に基づく。

## 処理経路と問題候補

実測で確認できた経路と、仮説段階の問題箇所を区別して次の図に示す。
実線は計測またはソースコードで確認済みの経路であり、点線は現時点で因果関係が未確定の仮説経路を表す。

```mermaid
flowchart TD
  subgraph AudioPath["音声経路 (プチノイズ調査)"]
    YT["Chrome / YouTube 音声"] --> Sys["macOS SystemAudio / CoreAudio (48000 Hz)"]
    Sys --> Tap["MacOsProcessTapStream / CaptureProducer"]
    Tap --> Ring["SharedRing (無フェード discard / ゼロ埋め)"]
    Ring --> Pool["CaptureBridgePool"]
    Pool --> Graph["voxid グラフ処理 (48000 Hz, buffer_frames = 512)"]
    Graph --> Out48["Virtual Out 1/2 / Mac Studio スピーカー (48000 Hz)"]
    Graph --> Resamp["CoreAudio Resampler2 (SmallIntegerRatio)"]
    Resamp --> Dac44["FOSTEX HP-A4 / Steinberg UR22mkII (44100 Hz)"]
    Load["ホスト高負荷 (load avg 10.22-31.92)"] -.-> Resamp
    Load -.-> Ring
    Ring -.-> Pop["時折のプチノイズ (濃厚候補)"]
    Resamp -.-> Pop
  end

  subgraph GuiPath["GUI と IPC 経路"]
    Gui["voxid-gui"] --> Recv["se_queue_status -> __recvfrom 同期待機"]
    Recv --> Daemon["voxid デーモン"]
    Daemon -.-> NullLog["FD 1/2 = /dev/null (起動警告・xrun ログ消失)"]
  end

  subgraph NetPath["ネットワーク経路 (スピナー調査)"]
    Chrome["Chrome (IPv6 UDP:443 QUIC)"] --> En0["en0 10.0.1.10/16"]
    Chrome -.-> En1["en1 10.0.1.2/24 (二重接続とマスク不一致)"]
    En0 --> Net["外部疎通 (ping 0.0% loss, curl 9.27 MB/s)"]
    En1 -.-> Stall["YouTube スピナー (判定不能)"]
    UdpDrop["netstat UDP 27 dropped"] -.-> Stall
  end
```

この図のとおり、音声経路ではサンプルレート変換の常時介入とリングバッファ境界の無フェードが観測とコード根拠の両方で裏付けられている。
一方で、ネットワーク経路では二重接続と UDP バッファドロップの存在自体は確認できたものの、それが YouTube のスピナーを直接引き起こしたかは未確認である。

## 詳細

### 1. ホストとプロセスの負荷実測

計測時のホストは Apple M1 Max（10 cores）であり、空きメモリは `74%` と余裕がある一方で、CPU 負荷は高い状態にあった `[P9]`。
Load average は `10.22 / 19.36 / 31.92`（1 分 / 5 分 / 15 分）であり、10 コア環境で直近 15 分にわたり飽和を上回る実行待ちが発生していた。

各プロセスの CPU 使用率と補足情報を次の表にまとめる。

| プロセス | CPU 使用率 | PID / 補足 | 確認範囲 |
| --- | ---: | --- | --- |
| `bench_direct` | `97.2%` | 外部または別作業プロセス（詳細用途は未確認） | 実測 |
| `emet` | `94.4%` | 外部または別作業プロセス（詳細用途は未確認） | 実測 |
| `WindowServer` | `56.6–64.5%` | macOS 描画コンポジタ | 実測 |
| `OBS` | `27.4–27.9%` | 配信 / 録画プロセス | 実測 |
| `coreaudiod` | `13.9–17.6%` | macOS 音声デーモン | 実測 |
| Chrome Renderer | `16.0%` | ブラウザレンダラプロセス | 実測 |
| `replayd` | `9.7–10.7%` | macOS 画面収録関連デーモン | 実測 |
| `usbaudiod` | `8.9–10.6%` | USB オーディオデーモン | 実測 |
| `voxid-gui` | `7.7–15.7%` | PID `3159`（本調査時）、旧ビルド比較は PID `25878` | 実測 |
| `voxid` | `0.4–0.6%` | PID `3401`、RSS `28MB` | 実測 |

この表から、`voxid` デーモン本体の CPU 使用率（`0.4–0.6%`）とメモリ消費（RSS `28MB`）は小さいことが分かる。
しかし、ホスト全体では `bench_direct` と `emet` を筆頭に多数の高負荷プロセスが同時稼働しており、オーディオ関連の `coreaudiod`（`13.9–17.6%`）と `usbaudiod`（`8.9–10.6%`）にも高い負荷がかかっていた。

### 2. 音声デバイス構成とサンプルレート不一致

実機の音声デバイス構成を確認したところ、`44100 Hz` と `48000 Hz` のデバイスが混在していた `[P9]`。
`voxid` の設定値は `48000 Hz` かつ `buffer_frames = 512` である。

| デバイス / 設定 | サンプルレート / 設定値 | 一致状況（対 `voxid` `48000 Hz`） |
| --- | --- | --- |
| `FOSTEX USB AUDIO HP-A4` | `44100 Hz` | 不一致（CoreAudio リサンプル介入（`Resampler2`）） |
| `Steinberg UR22mkII` | `44100 Hz` | 不一致（CoreAudio リサンプル介入（`Resampler2`）） |
| `Mac Studioのスピーカー` | `48000 Hz` | 一致 |
| `Virtual Out 1/2` | `48000 Hz` | 一致 |
| `VB-Cable*` | `48000 Hz` | 一致 |
| `voxid` 設定 | `48000 Hz` / `buffer_frames = 512` | 基準設定 |

したがって、物理 USB オーディオインターフェースである `FOSTEX USB AUDIO HP-A4` または `Steinberg UR22mkII` を経由する経路では、`48000 Hz` と `44100 Hz` の間で CoreAudio リサンプル介入（`Resampler2`）が常時発生する。
一方で、`voxid` 側では非ダイレクト入力の要求ブロック長が `DEFAULT_CAPTURE_BLOCK_FRAMES = 128` にクランプされる設計（[io.rs](../../crates/voxid/src/io.rs#L110-L115) `[P8]`）になっている。
しかし、[io_macos.rs](../../crates/voxid/src/io_macos.rs#L2654-L2656) `[P8]` の `MacOsProcessTapStream::open_tap_in_pool` は集約デバイスへの `configure_device_buffer_and_query_metrics` 呼び出し結果を破棄しているため、関連調査の `ADR 0183` `[P6]`（提案中、`.worktrees/adr-proposals`、`main` 未収録）で確認したとおり、Process Tap 集約デバイスが実機で `128` と `512` のどちらを採用したかは未確認である。

### 3. CoreAudio ログ、`sample 3401 2`、および `lsof -p 3401`

`/usr/bin/log show`、`sample 3401 2`、および `lsof -p 3401` を用いて、稼働中の `voxid` デーモン（PID `3401`）と CoreAudio の挙動を調査した `[P9]`。
確認した事実を次の表に整理する。

| 項目 | 観察結果 | 解釈 / 注意 |
| --- | --- | --- |
| `lsof -p 3401` | FD `1` と FD `2` がいずれも `/dev/null` | デーモンの標準出力と標準エラーが破棄されており、起動警告や xrun ログを参照できない |
| `HALS_OverloadMessage`（`21:54–22:13:40`） | `0` 件 | 通常稼働区間では HAL オーバーロードログは記録されなかった |
| `HALS_OverloadMessage`（`22:13:42`） | `2` 件 | `sample 3401 2` の実行時刻と重複しており、採取自体が引き起こした可能性があるため単独の不具合証拠には使えない |
| `io_cycle_budget` | `3354166 ns` | 約 `3.35 ms` の I/O サイクル予算 |
| `HAL_client_IO_duration` | `3703916–3709791 ns` | 予算 `3354166 ns` を約 `0.35 ms` 超過（発生件数の全量集計は未確認） |
| `sample 3401 2` 内の変換経路 | `AudioConverterFillComplexBufferRealtimeSafe` → `Resampler2::ConvertSIMD_SmallIntegerRatio` | CoreAudio の小整数比リサンプラ（`48000/44100` 等）が常時介入している |
| `usbaudiod` の `calcError ns` | `0–2875 ns` | USB オーディオのクロック誤差計算値 |

特に重要な点は、`HAL_client_IO_duration`（`3703916–3709791 ns`）が `io_cycle_budget`（`3354166 ns`）を超過している事実と、CoreAudio リサンプル介入（`Resampler2::ConvertSIMD_SmallIntegerRatio`）が常時発生している事実である。
一方で、`21:54–22:13:40` の間に `HALS_OverloadMessage` は `0` 件であり、`22:13:42` の `2` 件は `sample 3401 2` 実行時刻と重複するため、定常時にどの頻度でオーバーロードが起きているかは未確認である。
また、FD `1/2` が `/dev/null` である制約は、[crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs#L650-L652) で `spawn_detached_daemon` が `stdin`、`stdout`、`stderr` を `Stdio::null()` に接続している実装と一致する。

### 4. `voxid-gui` のサンプリング結果（新旧プロセス比較）

`voxid-gui` のメインスレッドについては、本調査時の PID `3159` `[P9]` と、[ADR 0181](../adr/0181-gui-view-switch-cpu-optimization.md) `[P4]` 調査時の旧ビルド PID `25878` の両方で `sample` を取得した。
比較結果を次の表に示す。

| 対象 | 採取コマンド | 比率の分母（対象範囲） | 分子（`se_queue_status` → `__recvfrom` サンプル数） | 分母に対する比率 |
| --- | --- | --- | ---: | ---: |
| `voxid-gui`（本調査時） | `sample 3159 2`（詳細オプション未記録） | `main-thread` 全体（`1221` サンプル） | `664` | `54.4%` |
| `voxid-gui`（旧ビルド、`2c28d9f` 相当） | `sample 25878 3 -mayDie` `[P4]` | `VoxidApp::render` 配下（`1026` サンプル） | `991` | `96.6%` |

※ 上表の 2 行は分母の定義が異なる（PID `3159` は `main-thread` 全体比、PID `25878` は `VoxidApp::render` 配下比）ため、パーセント値同士を同一基準で直接比較することはできない。

どちらの採取結果でも、描画経路からの同期 Unix ドメインソケット IPC（`se_queue_status` → `__recvfrom`）がメインスレッドを大きく占有していた。
ただし、`voxid` 内のリアルタイム音声処理スレッドは非リアルタイム（非 RT）の IPC 制御ループ（[engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L270-L385) `[P8]`）および別プロセスの `voxid-gui` から分離されている。
そのため、`voxid-gui` 側の同期 IPC ブロッキングは UI 応答性と CPU 使用率の悪化要因であっても、バックグラウンドの `voxid` デーモン（PID `3401`、CPU `0.4–0.6%`）が直接音切れを起こす経路とは別系統であり、プチノイズの直接原因とは切り分けて扱う。

### 5. 回線とネットワーク構成の実測

YouTube の再生停止（スピナー）が回線障害によるものかを確認するため、ICMP、DNS、スループット、インターフェース構成、および UDP 統計を実測した `[P9]`。
結果を次の表にまとめる。

| 計測項目 | コマンド / 対象 / 試行回数 | 実測値 | 評価 |
| --- | --- | --- | --- |
| ICMP 疎通（単発系） | `ping`（対象: `1.1.1.1` / `8.8.8.8` / `www.youtube.com`、各試行回数とオプションは未記録） | `0.0%` loss、avg `9.251 / 8.677 / 9.052 ms` | 健全 |
| ICMP 連続疎通 | `ping`（試行回数: `50` 回、対象ホストとオプションは未記録） | `0.0%` loss | 健全 |
| IPv6 疎通 | `ping6`（対象ホスト・試行回数・オプションは未記録） | `0.0%` loss（`9.605 ms`） | 健全 |
| DNS 解決 | `dig`（照会ドメイン・リゾルバ・オプションは未記録） | `9 msec` | 健全 |
| ダウンロード速度 | `curl`（対象: Cloudflare 10MB、正確な URL・オプション・試行回数は未記録） | `9.27 MB/s`（約 `74 Mbps`） | 健全 |
| インターフェース構成 | `en0` / `en1`（確認コマンドとオプションは未記録） | `en0`: `10.0.1.10/16`、`en1`: `10.0.1.2/24` | 二重接続およびサブネットマスク不一致あり |
| Chrome 接続形態 | Chrome ソケット（確認コマンドとオプションは未記録） | IPv6 `UDP:443`（QUIC） | 観測済み（停止との因果は未確認） |
| UDP ソケットドロップ | `netstat -s -p udp` | `27 dropped due to full socket buffers` | 累積値あり（発生時刻と対象アプリは未確認） |

このように、基本的な到達性、DNS 応答、および 10MB ダウンロード速度には明確な異常は見つからなかった。
一方で、`en0`（`10.0.1.10/16`）と `en1`（`10.0.1.2/24`）の同一セグメント重複およびサブネットマスク不一致、Chrome の IPv6 `UDP:443`（QUIC）通信、および `netstat -s -p udp` の `27` 件のドロップは気になる兆候である。
しかし、これらの事象が YouTube スピナー発生時刻に一致して起きたかどうかは未確認であるため、現段階では判定不能とする。

### 6. 関連コード根拠と対応 ADR

本調査で確認した不具合候補と構造的要因に対応するコード箇所（`main` `4c98283` 基準）および ADR を次の表に整理する。

| 観点 | 主なコード箇所（`main` `4c98283`） | 確認した内容 | 対応 ADR |
| --- | --- | --- | --- |
| デーモン起動と I/O 初期化 | [engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L215-L232) | 常駐デーモン起動時のリアルタイム I/O 接続を統一済み。ただし `IpcRequest::Status`（[engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L511)）は `runtime.status()` を返し `io_driver.stats()` をマージしていない | [ADR 0173](../adr/0173-daemon-realtime-audio-io-startup.md) `[P1]`、[ADR 0180](../adr/0180-buffer-size-switch-crackling-and-degraded-io.md) `[P3]` |
| IPC 待機と応答遅延 | [engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L380-L384) | 制御ループのイベント駆動 IPC 待機化（PR #29、`4c98283` で `main` にマージ済み、`Status: accepted-pending`） | [ADR 0176](../adr/0176-daemon-event-driven-ipc-wait.md) `[P2]` |
| バッファ切替時のノイズ | [io.rs](../../crates/voxid/src/io.rs#L624-L757)、[io.rs](../../crates/voxid/src/io.rs#L1049-L1071)、[runtime.rs](../../crates/voxid/src/engine/runtime.rs#L1306-L1393)、[io_macos.rs](../../crates/voxid/src/io_macos.rs#L1662-L1664)、[io_macos.rs](../../crates/voxid/src/io_macos.rs#L2011-L2013) | `block_frames` 未更新、`processed` 戻り値無視、`commit_config_on_runtime_with_crossfade` によるストリーム再構築、および同一 `dev_id` に対する `configure_device_buffer_and_query_metrics` 二重呼び出し | [ADR 0180](../adr/0180-buffer-size-switch-crackling-and-degraded-io.md) `[P3]` |
| GUI 描画中の同期 IPC | [app.rs](../../crates/voxid-gui/src/app.rs#L8816)、[app.rs](../../crates/voxid-gui/src/app.rs#L9342)、[app.rs](../../crates/voxid-gui/src/app.rs#L13107)、[app.rs](../../crates/voxid-gui/src/app.rs#L13482-L13489) | `render_channel_row`、`render_inspector`、および `render_se_queues_card` から同期 IPC `se_queue_statuses()` を呼び出す構造 | [ADR 0181](../adr/0181-gui-view-switch-cpu-optimization.md) `[P4]` |
| デーモンログの消失 | [daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs#L650-L652)、[io.rs](../../crates/voxid/src/io.rs#L1124)、[engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L270-L385)、[capture.rs](../../crates/voxid/src/capture.rs#L582-L602)、[ring.rs](../../crates/voxid/src/backend/ring.rs#L143-L157) | `Stdio::null()` による出力破棄、制御ループでの `take_warnings()` 定期回収欠如、および `discard_frames` のカウンタ欠如 | `ADR 0182` `[P5]`（提案中、`.worktrees/adr-proposals` に配置、`main` 未収録） |
| キャプチャリング無フェードと ASRC 更新 | [capture.rs](../../crates/voxid/src/capture.rs#L254-L403)、[capture.rs](../../crates/voxid/src/capture.rs#L556-L620)、[ring.rs](../../crates/voxid/src/backend/ring.rs#L143-L157)、[ring.rs](../../crates/voxid/src/backend/ring.rs#L199-L237)、[io.rs](../../crates/voxid/src/io.rs#L110-L115)、[io_macos.rs](../../crates/voxid/src/io_macos.rs#L1307-L1311)、[io_macos.rs](../../crates/voxid/src/io_macos.rs#L2654-L2656) | 高水位超過時の無フェード `discard_frames`、アンダーラン時の無フェードゼロ埋め（`read_frames` 戻り値無視、追加物理出力の `PrimedOutputRingReader` も同様）、`push_interleaved_frames` の複数回 `update_rate_adjust`、xrun 時の PI 制御器の即ゼロリセット、`128` クランプ、および集約デバイス要求バッファ長の戻り値破棄 | `ADR 0183` `[P6]`（提案中、`.worktrees/adr-proposals` に配置、`main` 未収録） |
| OS 間 RT スケジューリング比較 | [io.rs](../../crates/voxid/src/io.rs#L1323-L1403) | `run_timer_loop` での RT 制御。Windows MMCSS および Linux RTKit の整備と CI 受けいれ検査（本件の macOS プチノイズ直接原因とは別スコープ） | `ADR 0184` `[P7]`（提案中、`.worktrees/adr-proposals` に配置、`main` 未収録） |

※ `ADR 0180`（[0180-buffer-size-switch-crackling-and-degraded-io.md](../adr/0180-buffer-size-switch-crackling-and-degraded-io.md)）と `ADR 0181`（[0181-gui-view-switch-cpu-optimization.md](../adr/0181-gui-view-switch-cpu-optimization.md)）のステータスは `main`（`4c98283`）時点で `accepted-pending` である。
※ `ADR 0182`、`ADR 0183`、`ADR 0184` は `proposed` 状態であり、`main` には未収録である。

## 再現条件と残る問い

### 再現環境と採取コマンド

本調査で確認した環境条件は次のとおりである。

- ハードウェア: Apple M1 Max（10 cores）、空きメモリ `74%`
- 負荷条件: load avg `10.22 / 19.36 / 31.92`、`bench_direct`（`97.2%`）および `emet`（`94.4%`）稼働中
- 音声設定: `voxid` `48000 Hz` / `buffer_frames = 512`、`FOSTEX USB AUDIO HP-A4` `44100 Hz`、`Steinberg UR22mkII` `44100 Hz`、`Mac Studioのスピーカー` / `Virtual Out 1/2` / `VB-Cable*` `48000 Hz`
- ネットワーク条件: `en0`（`10.0.1.10/16`）と `en1`（`10.0.1.2/24`）の二重接続、Chrome IPv6 `UDP:443`（QUIC）
- 採取手段（詳細オプションは記録に残る範囲のみ記載し、不明分は未記録とする）:
  - ホスト情報・負荷・音声デバイス一覧（`ps`、`sysctl`、`sw_vers` 等）: 正確なコマンドラインとオプションは未記録（ただし旧ビルド PID `25878` 調査 `[P4]` のみ `ps -Ao pid,pcpu,pmem,rss,comm` を確認済み）
  - `/usr/bin/log show`: 確認区間は `21:54–22:13:40` および `22:13:42`（日付指定、述語 `--predicate`、および総標本数は未記録）
  - プロセス調査: `sample 3401 2`、`lsof -p 3401`、`sample 3159 2`（以上オプション詳細未記録）、`sample 25878 3 -mayDie`（旧ビルド、`[P4]`）
  - ネットワーク調査: `ping`（`1.1.1.1` / `8.8.8.8` / `www.youtube.com`、試行回数未記録）、`ping`（50 回連続、対象ホスト・オプション未記録）、`ping6`（対象ホスト・試行回数未記録）、`dig`（照会ドメイン・リゾルバ・オプション未記録）、`curl`（Cloudflare 10MB、正確な URL・オプション・試行回数未記録）、`netstat -s -p udp`（インターフェース構成と Chrome ソケットの確認コマンドは未記録）

### 今後の追加切り分け手順

判定不能の YouTube スピナーおよび複数要因が重なったプチノイズを確定させるため、次の順で単一要因ごとの比較採取を行う必要がある。

1. **YouTube Stats for nerds の採取**: スピナー発生瞬間の `Buffer Health`、`Dropped Frames`、`Connection Speed`、および `Network Activity` を記録し、バッファ枯渇かデコード停滞か通信断かを切り分ける。
2. **`en1` オフでの比較**: `en1`（`10.0.1.2/24`）を無効化し、`en0`（`10.0.1.10/16`）単一接続で二重接続とサブネットマスク不一致の影響を排除してスピナー再発有無を確認する。
3. **Chrome `--disable-quic` での比較**: QUIC（IPv6 `UDP:443`）を無効化して TCP 経路へ切り替え、スピナー頻度および `netstat -s -p udp` のドロップ増分を比較する。
4. **Audio MIDI 設定での `48000 Hz` 統一**: `FOSTEX USB AUDIO HP-A4` および `Steinberg UR22mkII` を `48000 Hz` に揃え、CoreAudio リサンプル介入（`Resampler2::ConvertSIMD_SmallIntegerRatio`）が解消されるか、およびプチノイズ頻度が減るかを確認する。
5. **高負荷プロセス停止比較**: `bench_direct`、`emet`、`OBS` 等を停止して load average を下げ、`HAL_client_IO_duration` のサイクル予算超過およびプチノイズ再発有無を比較する。

### 未確認事項の一覧

本記録の完了時点で未確認の項目は次のとおりである。

- YouTube スピナー発生時の Stats for nerds（`Buffer Health`、`Dropped Frames`、`Connection Speed`、`Network Activity`）。
- `en1` オフおよび Chrome `--disable-quic` 実施時の改善有無。
- 物理 USB オーディオインターフェースを `48000 Hz` に統一した際の CoreAudio リサンプル介入（`Resampler2`）解消およびプチノイズ変化。
- `bench_direct` および `emet` の用途と、それらを停止した場合の `HAL_client_IO_duration` 変化。
- `HAL_client_IO_duration` が `io_cycle_budget` を超過した総回数および発生周期。
- `22:13:42` の `HALS_OverloadMessage` 2 件が `sample 3401 2` 以外の要因でも発生していたか。
- Process Tap 集約デバイスが実機で採用したバッファ長（`128` か `512` か）。
- `voxid` デーモン（PID `3401`）の起動警告や xrun 発生ログ（FD `1/2` が `/dev/null` のため採取不能）。
- `netstat -s -p udp` の `27` 件ドロップがどのプロセスでいつ発生したか。

## 参考文献

- [P1] 本リポジトリ一次資料（採択済み）: `docs/adr/0173-daemon-realtime-audio-io-startup.md`（`main` `4c98283`、[リンク](../adr/0173-daemon-realtime-audio-io-startup.md)）、参照日 2026-12-19。
- [P2] 本リポジトリ一次資料（`accepted-pending`）: `docs/adr/0176-daemon-event-driven-ipc-wait.md`（`main` `4c98283`、[リンク](../adr/0176-daemon-event-driven-ipc-wait.md)）、参照日 2026-12-19。
- [P3] 本リポジトリ一次資料（`accepted-pending`）: `docs/adr/0180-buffer-size-switch-crackling-and-degraded-io.md`（`main` `4c98283`、[リンク](../adr/0180-buffer-size-switch-crackling-and-degraded-io.md)）、参照日 2026-12-19。
- [P4] 本リポジトリ一次資料（`accepted-pending`）: `docs/adr/0181-gui-view-switch-cpu-optimization.md`（`main` `4c98283`、[リンク](../adr/0181-gui-view-switch-cpu-optimization.md)）、参照日 2026-12-19。
- [P5] 本リポジトリ一次資料（提案中、`main` 未収録）: `ADR 0182`（常駐デーモンの診断ログ出力、ローテーション、および参照コマンド、`.worktrees/adr-proposals/docs/adr/0182-daemon-diagnostics-log-output.md`）、参照日 2026-12-19。
- [P6] 本リポジトリ一次資料（提案中、`main` 未収録）: `ADR 0183`（キャプチャリング境界クロスフェードおよび ASRC バースト平滑化、`.worktrees/adr-proposals/docs/adr/0183-capture-ring-crossfade-and-asrc-burst-smoothing.md`）、参照日 2026-12-19。
- [P7] 本リポジトリ一次資料（提案中、`main` 未収録）: `ADR 0184`（Windows MMCSS および Linux RTKit のリアルタイム優先度制御と CI 自動受けいれ検査、`.worktrees/adr-proposals/docs/adr/0184-windows-linux-rt-scheduling-and-ci-acceptance.md`）、参照日 2026-12-19。
- [P8] 本リポジトリソース（`main` `4c98283`）: `crates/voxid/src/io.rs`（`L110-L115`、`L624-L757`、`L1049-L1071`、`L1124`、`L1323-L1403`）、`crates/voxid/src/io_macos.rs`（`L1307-L1311`、`L1662-L1664`、`L2011-L2013`、`L2654-L2656`）、`crates/voxid/src/capture.rs`（`L254-L403`、`L556-L620`、`L582-L602`）、`crates/voxid/src/backend/ring.rs`（`L143-L157`、`L199-L237`）、`crates/voxid/src/engine/runtime.rs`（`L1306-L1393`）、`crates/voxid-gui/src/app.rs`（`L8816`、`L9342`、`L13107`、`L13482-L13489`）、`crates/voxid-cli/src/engine_cmd.rs`（`L215-L232`、`L270-L385`、`L380-L384`、`L511`）、`crates/voxid-cli/src/daemon_cmd.rs`（`L650-L652`）、参照日 2026-12-19。
- [P9] 実機計測出力（2026-12-19 実機切り分け調査および `ADR 0180` / `ADR 0181` 調査）: `sample 3401 2`、`lsof -p 3401`、`/usr/bin/log show`（日付・述語・総標本数未記録）、`sample 3159 2`、`sample 25878 3 -mayDie`、`ping`、`ping6`、`dig`、`curl`、`netstat -s -p udp`。生ログファイルはリポジトリ外（未保存）。
