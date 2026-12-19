# バイナリ IPC レイテンシベンチマーク記録（2026-12-19）

本記録は [root ADR 0166](../adr/0166-binary-ipc-and-live-diff-commit.md) の受けいれ条件 `A1`（往復バイト予算 `<= 128` バイト）および `A2`（永続 Unix ドメインソケット上の `LiveCommitReq` 往復レイテンシ `p99 <= 1.0 ms`）を実機リリースビルドで計測したスナップショットである。

## 計測環境と再現条件

| 項目 | 値 |
| --- | --- |
| 対象コミット | `2c28d9f` (`main`) |
| OS | macOS 27.0 (Build 26A428) |
| CPU | Apple M1 Max |
| ツールチェーン | `rustc 1.100.1 (20ddd0171 2026-11-25)` / `cargo 1.100.1 (3acc79c0c 2026-11-05)` |
| ビルドプロファイル | `--release`（`voxid` features: `["fs", "ipc"]`） |
| 実行コマンド | `cargo run --release --manifest-path /private/tmp/voxid-ipc-bench/Cargo.toml`（計測専用の一時クレート。計測完了後に削除済みであり、リポジトリ内 `crates/voxid/benches/` への常設は未実施） |
| 構成 | 入力 1（`mic`）、出力 1（`main`）、センド 1、2 ノードグラフ（`n-in -> n-out`）。`take_graph()` で取り出したグラフを別スレッドで `process_block(&[], &mut [], &mut [], 0)` + `yield_now()` して SPSC コマンドキューをドレイン |
| 測定ペイロード | `LiveCommitReq`（`EngineCommand::SetInputGainDb` 1 件、ドライバトグル 0 件）と `AckResp` |

## 計測結果

### A1: バイト予算（`<= 128 B`）

| 方向 | バイト数 | 判定 |
| --- | ---: | --- |
| `LiveCommitReq` | 41 B | — |
| `AckResp` | 20 B | — |
| **往復合計** | **61 B** | **PASS（`<= 128 B`）** |

### A2: 往復レイテンシ（`p99 <= 1.0 ms`）

| モード | ウォームアップ | サンプル数 | `accept` / 再接続 | min | p50 | p95 | **p99** | p99.9 | max | mean | 判定 |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `tight-poll`（サーバースリープなし） | 500 | 10,000 | 1 / 0 | 6.58 µs | 17.96 µs | 55.00 µs | **66.00 µs (0.066 ms)** | 164.79 µs | 306.79 µs | 23.56 µs | **PASS** |
| `run_daemon` 周期（`sleep(10 ms)`、`engine_cmd.rs:350`） | 20 | 200 | 1 / 0 | 10.116 ms | 12.511 ms | 12.593 ms | **12.637 ms** | 12.690 ms | 12.690 ms | 11.969 ms | **FAIL** |

- `tight-poll` の総経過時間は `239.119 ms`（`live_commits = 10,500`, `full_commits = 0`）であった。
- `run_daemon` 周期の総経過時間は `2394.035 ms`（`live_commits = 220`, `full_commits = 0`）であった。時間超過を避けるためサンプル数は `200` とした。

## 結論

バイナリフレーミング（`VXIP` v1）、永続接続（`PersistentIpcClient` / `IpcServer`）、および `apply_live_commit_on_runtime` 自体の性能は `A1`（61 B `<= 128 B`）と `A2`（`p99 = 0.066 ms <= 1.0 ms`）を大幅に満たしている。
一方、実稼働の `run_daemon`（`crates/voxid-cli/src/engine_cmd.rs:350`）はポーリングループごとに `sleep(10 ms)` を挟むため、macOS タイマージッタを含めて `p99 = 12.637 ms` となり、予算 `1.0 ms` を超過している。
実デーモン経路で `p99 <= 1.0 ms` を達成するには、固定 `sleep(10 ms)` をソケット待機（`poll` / `kqueue` / `epoll`）または短い待機戦略へ置き換える follow-up ADR が必要である。
