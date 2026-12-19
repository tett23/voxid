# イベント駆動 IPC 待機ベンチマーク記録（2026-12-19）

本記録は [root ADR 0176](../adr/0176-daemon-event-driven-ipc-wait.md) の受けいれ条件 `A1`（実デーモン経路の `LiveCommitReq` 往復レイテンシ `p99 <= 1.0 ms`）および `A2`（アイドル時 `run_daemon` の 10 秒間平均 CPU 使用率 `<= 1.0 %`）を実機リリースビルドで計測したスナップショットである。
ベースラインである [2026-12-19 の ADR 0166 ベンチマーク記録](2026-12-19-adr0166-binary-ipc-latency.md)（`run_daemon` 周期 `p99 = 12.637 ms`）からの改善結果を併記する。

## 計測環境と再現条件

| 項目 | 値 |
| --- | --- |
| ベースコミット | `5bf6f91`（ブランチ `feat/adr-0176-event-ipc` 上の [ADR 0176](../adr/0176-daemon-event-driven-ipc-wait.md) 実装） |
| OS | macOS 27.0 (Build 26A428) |
| CPU | Apple M1 Max |
| ツールチェーン | `rustc 1.100.1 (20ddd0171 2026-11-25)` / `cargo 1.100.1 (3acc79c0c 2026-11-05)` |
| ビルドプロファイル | `--release`（`voxid` features: `["fs", "ipc"]`） |
| `A1` 実行コマンド | `cargo run --release --manifest-path /private/tmp/voxid-adr0176-bench/Cargo.toml`（計測専用の一時クレート。計測完了後に削除済み） |
| `A1` 構成 | 入力 1（`mic`）、出力 1（`main`）、センド 1（`AudioGraphConfig::from_legacy_sends`）。`take_graph()` で取り出したグラフを別スレッドで `process_block(&[], &mut [], &mut [], 0)` + `yield_now()` して SPSC コマンドキューをドレインし、サーバースレッドは `server.poll(...)` の後に `server.wait_for_readiness(DEFAULT_DAEMON_WAIT_TIMEOUT, None)` で待機 |
| `A1` 測定ペイロード | `LiveCommitReq`（`EngineCommand::SetInputGainDb` 1 件、ドライバトグル 0 件、41 B）および `AckResp`（20 B）、往復合計 61 B |
| `A2` 構成 | `target/release/voxid --config <tmp>/config.toml run --foreground`（`schema_version = 1`、`sample_rate = 48000`、`buffer_frames = 256`、入力 0、出力 0、接続クライアント 0、`clock_mode=TimerFallback`）。起動後 1.0 秒待機し、10 秒間のプロセス CPU 時間を計測 |

## 計測結果

### A1: 往復レイテンシ（`p99 <= 1.0 ms`）

| モード | ウォームアップ | サンプル数 | `accept` / 再接続 | min | p50 | p95 | **p99** | p99.9 | max | mean | 判定 |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| 変更前 `run_daemon` 周期（`sleep(10 ms)`、参考） | 20 | 200 | 1 / 0 | 10.116 ms | 12.511 ms | 12.593 ms | **12.637 ms** | 12.690 ms | 12.690 ms | 11.969 ms | FAIL |
| 変更後 `wait_for_readiness(10 ms, None)` | 500 | 10,000 | 1 / 0 | 8.29 µs | 12.79 µs | 46.29 µs | **129.12 µs (0.129 ms)** | 632.71 µs | 3552.42 µs | 21.18 µs | **PASS** |

- 往復バイト数は `LiveCommitReq = 41 B`、`AckResp = 20 B`、合計 `61 B` で、`root ADR 0166 A1`（`<= 128 B`）を引き続き満たした。
- 変更後の総経過時間は `213.286 ms`（`live_commits = 10,500`, `full_commits = 0`）であり、変更前の `12.637 ms` から `0.129 ms` へ約 98 分の 1 に短縮した。

### A2: アイドル時 CPU 使用率（`<= 1.0 %`）

| 計測手法 | 経過時間 | CPU 時間合計 | user | system | スレッド数 | コンテキストスイッチ増分 | **平均 CPU 使用率** | 判定 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `ps -o cputime=`（10 ms 刻み） | 10.017 s | 0.110 s | — | — | — | — | **1.098 %** | FAIL |
| `proc_pidinfo(PROC_PIDTASKINFO)` | 10.001 s | 0.1026 s | 0.0371 s | 0.0655 s | 4 | 3,318 | **1.026 %** | FAIL |

## 結論

`IpcServer::wait_for_readiness(DEFAULT_DAEMON_WAIT_TIMEOUT, None)` への移行により、`A1` は `p99 = 0.129 ms`（予算 `<= 1.0 ms`）を達成し、ベースラインの `12.637 ms` から大幅に改善した。
一方、`A2` のアイドル時プロセス全体 CPU 使用率は `TimerFallback` 音声スレッド（`buffer_frames = 256`、`48 kHz`、4 スレッド、10 秒間で 3,318 回コンテキストスイッチ）を含む状態で `1.026 %`（`proc_pidinfo`、`ps` では `1.098 %`）となり、予算 `<= 1.0 %` をわずかに超過した。
そのため、`A2` の要因切り分け（`run_daemon` 制御ループ単体と `TimerFallback` スレッドの分離計測および改善要否の判断）と `docs/budgets.md` への配線が完了するまで、[root ADR 0176](../adr/0176-daemon-event-driven-ipc-wait.md) のステータスは `accepted-pending` のまま維持する。
