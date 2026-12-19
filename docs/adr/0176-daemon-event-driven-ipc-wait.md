# ADR 0176: デーモン制御ループのイベント駆動 IPC 待機への移行

Status: accepted-pending {"depends":["docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0166-binary-ipc-and-live-diff-commit.md"]}

## 文脈

[root ADR 0166](0166-binary-ipc-and-live-diff-commit.md) は、永続 Unix ドメインソケット上のバイナリ IPC フレーミングと差分ライブコミットを導入し、`A2` として往復レイテンシ `p99 <= 1.0 ms` の予算を定めた。
しかし、[2026-12-19 のベンチマーク記録](../benchmarks/2026-12-19-adr0166-binary-ipc-latency.md) では、`IpcServer` の処理自体は `p99 = 0.066 ms` で予算を満たした一方、実稼働の `run_daemon` 周期（`std::thread::sleep(Duration::from_millis(10))`）では `p99 = 12.637 ms` となり予算を大幅に超過した。

この遅延の原因は、ソケットへの到着イベントと無関係に固定 `10 ms` のスリープを毎回挟む制御ループ構造にある。
[root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) が常駐デーモンを音声処理の主所有者として位置づけている以上、GUI からの連続フェーダー操作や CLI からの即時制御は `run_daemon` のループを必ず通過する。

そのため、本 ADR では `run_daemon` の無条件スリープを OS ネイティブの読み取り可能待機（Unix では `libc::poll`）へ置き換える。
この変更により、新規の外部クレートを追加せず、非 Unix ターゲットの安全性を保ったまま、実デーモン経路で `root ADR 0166 A2`（`p99 <= 1.0 ms`）を達成する。

## 調査した事項

作業ツリー（`adr/proposal-0176`、`776c486`）のソースコードおよびベンチマーク記録を確認し、以下の事実を確かめた。

### 1. ベンチマーク記録によるベースライン

[docs/benchmarks/2026-12-19-adr0166-binary-ipc-latency.md](../benchmarks/2026-12-19-adr0166-binary-ipc-latency.md) は、対象コミット `2c28d9f`（`main`）、macOS 27.0（Build 26A428）、Apple M1 Max、`rustc 1.100.1 (20ddd0171 2026-11-25)`、`cargo 1.100.1 (3acc79c0c 2026-11-05)` の `--release` ビルドで計測した結果である。
測定ペイロードは単一の `SetInputGainDb` コマンドとドライバトグル 0 件の `LiveCommitReq`（41 B）および `AckResp`（20 B）であり、往復合計は 61 B で `root ADR 0166 A1`（`<= 128 B`）を満たしていた。

| モード | ウォームアップ | サンプル数 | `accept` / 再接続 | min | p50 | p95 | p99 | p99.9 | max | mean | 判定 |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `tight-poll`（サーバースリープなし） | 500 | 10,000 | 1 / 0 | 6.58 µs | 17.96 µs | 55.00 µs | 66.00 µs (0.066 ms) | 164.79 µs | 306.79 µs | 23.56 µs | PASS |
| `run_daemon` 周期（`sleep(10 ms)`） | 20 | 200 | 1 / 0 | 10.116 ms | 12.511 ms | 12.593 ms | 12.637 ms | 12.690 ms | 12.690 ms | 11.969 ms | FAIL |

`tight-poll` の総経過時間は `239.119 ms`、`run_daemon` 周期の総経過時間は `2394.035 ms` であった。
両者の差はほぼすべて `run_daemon` 末尾の固定スリープと OS タイマージッタに由来する。

同ベンチマークで使用した一時クレート `/private/tmp/voxid-ipc-bench/Cargo.toml` は計測後に削除されており、リポジトリ内への常設は未実施である。

### 2. `run_daemon` ループの構造と周期処理

`crates/voxid-cli/src/engine_cmd.rs` の `run_daemon`（98〜371 行目、ループ本体は 240〜351 行目）は、`#[cfg(all(unix, not(target_arch = "wasm32")))]` で保護されている。
終了制御には `ctrlc::set_handler` から設定される `stop_flag: Arc<AtomicBool>`（217〜221 行目）を用い、ループ継続条件 `!stop_flag.load(Ordering::SeqCst)`（240 行目）で判定する。
また、設定リロードのデバウンス期限は `pending_reload_at: Option<Instant>`（238 行目）で管理する。
1 回のループ反復で実行される処理は以下のとおりである。

- `io_restart_rx` の非ブロッキング受信確認と復旧完了時のグラフ復元（241〜263 行目）。
- `io_stall_monitor.evaluate` による音声コールバック停止検知（265〜279 行目）。
  閾値 `DEFAULT_IO_STALL_THRESHOLD` は `500 ms` である（`crates/voxid/src/io.rs:1830`）。
- `runtime.drain_waveform_buckets` による `WaveformRing`（容量 `WAVEFORM_RING_CAPACITY = 8_192`、`crates/voxid/src/ui_state/mod.rs:20`）から共有メモリリング `TelemetryShmRing` へのライター `TelemetryShmWriter`（容量 `TELEMETRY_SHM_CAPACITY = 4096`、`crates/voxid/src/engine/telemetry_shm.rs:21`）および `telemetry_history` への転送（281〜287 行目）。
- `server.poll(...)` による `engine.sock` の接続受理およびフレーム処理（293〜302 行目）。
- `local_bridge` が有効な場合の `bridge.poll(...)`（303〜314 行目）。
- `obs_client` が有効な場合の `client.poll(...)`（315〜321 行目）。
- `config.toml` およびアクティブスナップショットの `mtime` 監視と、`pending_reload_at`（329 行目で現在時刻 + `50 ms` に設定、332 行目で期限判定）による `reload_from_disk`（323〜348 行目）。
- 末尾の無条件待機 `std::thread::sleep(Duration::from_millis(10))`（350 行目）。

`LocalBridgeServer`（`crates/voxid/src/engine/local_bridge.rs:38-44`）と `ObsWebSocketClient`（`crates/voxid/src/engine/obs_ws.rs:410-415`）は、いずれも専用ワーカースレッドから `std::sync::mpsc::Receiver` 経由で制御スレッドへ要求やイベントを渡しており、現時点では制御スレッドが直接待機できるファイルディスクリプタ（fd）を持たない。

### 3. `IpcServer` の内部構造と依存クレート

`crates/voxid/src/engine/ipc.rs` は `#[cfg(all(unix, feature = "ipc"))]`（`crates/voxid/src/engine/mod.rs:10-11`）でコンパイル対象が Unix のみに限定されている。
`IpcServer`（176〜181 行目）は、非ブロッキング設定済みの `listener: UnixListener` と、`state: Mutex<ServerState>` 内の `connections: Vec<ClientConnection>` を保持し、現在の接続数を `active_connection_count()`（230〜232 行目）で公開する。
同時接続の上限は `MAX_IPC_CONNECTIONS = 16`（27 行目）であるため、監視対象の IPC fd 数はリスナーを含めて最大 17 個に収まる。
また、`write_all_with_timeout`（497 行目）には応答書き込みが `WouldBlock` を返した際の `100 µs` スリープがあるが、通常のローカルソケットでは発生しない。

依存クレートの面では、`crates/voxid/Cargo.toml:27-28` が `[target.'cfg(unix)'.dependencies]` として既に `libc = "0.2"` を含んでいる。
一方、`crates/voxid-cli/Cargo.toml` には `libc` への直接依存が存在しない。
そのため、`libc::poll` による待機ロジックを `crates/voxid/src/engine/ipc.rs` 内の `IpcServer` メソッドとして閉じ込めれば、ワークスペースおよび各クレートの `Cargo.toml` と `Cargo.lock` の変更は一切不要になる。

### 4. 非 Unix CI ターゲットの制約

CI（`.github/workflows/ci.yml:152-220`）は `wasm-web`（`wasm32-unknown-unknown`）、`wasi-test`（`wasm32-wasip2`）、および `windows-test`（`windows-latest`）を必須ジョブとして実行している。

## 実装すること

本 ADR では、外部クレートを追加せず `run_daemon` の IPC 応答性を `tight-poll` 水準に近づけるため、以下の 3 点を実装する。

### 1. `IpcServer::wait_for_readiness` の追加（Unix 限定）

`crates/voxid/src/engine/ipc.rs` に、`IpcServer` のリスナー fd、接続中の全永続クライアント fd、および呼び出し元が任意で渡す起床用 fd（`wakeup_fd: Option<RawFd>`）を `libc::poll` で一括監視するメソッドを追加する。
監視対象の fd 数はリスナー 1 個、クライアント上限 `MAX_IPC_CONNECTIONS`（16 個）、起床用 fd 最大 1 個の合計 18 個以下であるため、`pollfd` 配列はスタック上に確保し、ループごとのヒープ確保を避ける。

ただし、`libc::poll` のブロッキング待機中は `self.state` の `MutexGuard` を絶対に保持しない。
メソッドは最初にロックを短時間だけ取得して全 `ClientConnection.stream.as_raw_fd()` をスタック配列へコピーし、ロックを解放してから `libc::poll` を呼び出す。
`libc::poll` へ渡す `events` は `libc::POLLIN` とし、戻り値の `revents` に `POLLIN`、`POLLHUP`、`POLLERR`、`POLLNVAL` のいずれかが立った場合に即時復帰する。

また、`libc::poll` が `-1` を返し `errno` が `EINTR` であった場合、メソッドはエラーにせず `IpcWaitOutcome::Interrupted`（詳細は「型とデータ構造」節）を返す。
これにより、待機中に POSIX シグナルを受信しても異常終了せずループ先頭で `stop_flag` を再検査できる。

### 2. `run_daemon` 待機部の置換と上限タイムアウト

`crates/voxid-cli/src/engine_cmd.rs:350` の `std::thread::sleep(Duration::from_millis(10))` を、`server.wait_for_readiness(wait_timeout, None)` へ置き換える。
既定の上限タイムアウト `DEFAULT_DAEMON_WAIT_TIMEOUT` は `Duration::from_millis(10)` とし、既存の `TelemetryShmRing` ドレイン周期、`obs_client.poll` 周期、`io_stall_monitor.evaluate` 周期（閾値 `500 ms`）、および `config.toml` ホットリロード監視周期（デバウンス `50 ms`）を退行させない。

`pending_reload_at` が `Some(deadline)` のときは、`wait_timeout` を `deadline.saturating_duration_since(Instant::now()).min(DEFAULT_DAEMON_WAIT_TIMEOUT)` に切り詰め、デバウンス期限を遅らせない。

### 3. 将来の外部起床向け `WakeupPipe` プリミティブの提供

将来の `LocalBridgeServer`、`ObsWebSocketClient`、または終了通知からの即時起床に備えた再利用可能なプリミティブとして、`IpcServer::wait_for_readiness` は `wakeup_fd: Option<RawFd>` を受け取り、`WakeupPipe`（`O_NONBLOCK` かつ `O_CLOEXEC` の非ブロッキング自己パイプ）を併せて定義する。
ただし、本 ADR では `LocalBridgeServer` と `ObsWebSocketClient` の API を変更せず、`run_daemon` は `wakeup_fd = None` を渡して上限タイムアウト `10 ms` の範囲で `bridge.poll` と `obs_client.poll` を処理する。

## 実装しないこと

- `mio`、`polling`、`tokio`、`nix` などの新規外部クレートの追加。
- `kqueue`（macOS）と `epoll`（Linux）への個別バックエンド分岐。
  監視対象が最大 18 fd であるため、`O(n)` の `libc::poll` で十分な性能が得られ、単一の Unix 実装で保守コストを最小化できる。
- `wasi-test`、`wasm-web`、および `windows-test` 向けコード経路への `libc::poll` 混入や挙動変更（Windows 名前付きパイプ待機は将来の別 ADR で扱う）。
- `IpcServer` のワイヤフォーマット（`VXIP` v1）および `PersistentIpcClient` のプロトコル変更。
- `TelemetryShmRing`、`WaveformRing`、またはリアルタイムオーディオスレッドのバッファ構造および処理変更。
- `docs/budgets.md` の変更（本 ADR は `proposed` であり、採択時に判断する）。
- `LocalBridgeServer` および `ObsWebSocketClient` の API 変更と `WakeupPipe` 配線（本 ADR では `WakeupPipe` プリミティブの提供のみにとどめ、`run_daemon` は `wakeup_fd = None` を渡す）。
- `write_all_with_timeout`（`crates/voxid/src/engine/ipc.rs:497`）内の `WouldBlock` 時 `100 µs` スリープの置換。

## 型とデータ構造

`crates/voxid/src/engine/ipc.rs`（`#[cfg(all(unix, feature = "ipc"))]`）に、以下の定数、戻り値型、およびメソッドシグネチャを追加する。
併せて `crates/voxid/src/engine/mod.rs`（`#[cfg(all(unix, feature = "ipc"))]` 配下）から `DEFAULT_DAEMON_WAIT_TIMEOUT`、`IpcWaitOutcome`、および `WakeupPipe` を再エクスポートする。

```rust
use std::os::unix::io::RawFd;

/// Default upper bound for `run_daemon` event-driven wait timeout.
pub const DEFAULT_DAEMON_WAIT_TIMEOUT: Duration = Duration::from_millis(10);

/// Maximum `pollfd` entries on the stack: listener + clients + optional wakeup fd.
const MAX_WAIT_POLL_FDS: usize = 1 + MAX_IPC_CONNECTIONS + 1;

/// Outcome of a single [`IpcServer::wait_for_readiness`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcWaitOutcome {
    /// Listener, at least one client socket, or `wakeup_fd` became ready.
    Ready { wakeup_ready: bool },
    /// The timeout elapsed with no readable fd events.
    TimedOut,
    /// Interrupted by a POSIX signal (`EINTR`); caller should re-check stop flags.
    Interrupted,
}

impl IpcServer {
    /// Waits up to `timeout` using `libc::poll` until the listener, any active
    /// client socket, or the optional `wakeup_fd` is readable (or hangs up/errors).
    ///
    /// Releases the internal connection mutex before calling `poll(2)`.
    /// Precondition: must be called from the single thread owning `IpcServer`
    /// polling so snapshotted client fds are not closed concurrently, and any
    /// `Some(fd)` passed as `wakeup_fd` must be a valid open fd with `fd >= 0`.
    /// Passing a negative `wakeup_fd` returns `Err(EngineError::Ipc(...))`.
    pub fn wait_for_readiness(
        &self,
        timeout: Duration,
        wakeup_fd: Option<RawFd>,
    ) -> Result<IpcWaitOutcome, EngineError> { /* ... */ }
}
```

タイムアウト変換は `i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX)` ではなく、サブミリ秒の切り捨てでビジーループが起きないよう、`timeout > Duration::ZERO && timeout.as_millis() == 0` の場合に `1 ms` へ切り上げる。
`timeout == Duration::ZERO` のときは `0` をそのまま `libc::poll` へ渡してノンブロッキング確認として動作させる。

将来の `local_bridge` 統合や終了通知向けに再利用する起床パイプ補助型は最小構成とする。

```rust
/// Non-blocking self-pipe used to wake `IpcServer::wait_for_readiness` from
/// background threads (e.g. `LocalBridgeServer`).
#[cfg(all(unix, feature = "ipc"))]
pub struct WakeupPipe {
    read_fd: RawFd,
    write_fd: RawFd,
}

impl WakeupPipe {
    pub fn new() -> Result<Self, EngineError>;
    pub fn read_fd(&self) -> RawFd;
    /// Coalescing, non-blocking 1-byte signal (`EAGAIN` is ignored).
    pub fn notify(&self);
    /// Drains all pending wakeup bytes non-blockingly.
    pub fn drain(&self);
}
```

`WakeupPipe` は `Drop` で両 fd を `libc::close` で閉じ、生成時に `O_NONBLOCK` および `O_CLOEXEC` を設定する（Linux では `pipe2`、macOS/BSD では `pipe` + `fcntl`）。

## アルゴリズム

`IpcServer::wait_for_readiness` の処理手順は以下のとおりである。

1. スタック上に `[libc::pollfd; MAX_WAIT_POLL_FDS]` を初期化する。
2. 先頭要素に `self.listener.as_raw_fd()`（`events = POLLIN`）を登録する。
3. `self.state.lock()` を取得し、各 `ClientConnection.stream.as_raw_fd()` を最大 `MAX_IPC_CONNECTIONS` 個までコピーして即座にロックを解放する。
4. `wakeup_fd` が `Some(fd)` のとき、`fd < 0` であれば `Err(EngineError::Ipc(...))` を返し、`fd >= 0` であれば末尾に `fd`（`events = POLLIN`）を登録してそのインデックスを記録する。
5. `timeout` をミリ秒整数 `timeout_ms: libc::c_int` へ変換する（`0` は `0`、正かつ `1 ms` 未満は `1`、`i32::MAX` 超は `i32::MAX`）。
6. `libc::poll(fds.as_mut_ptr(), nfds, timeout_ms)` を呼び出す。
7. 戻り値が `0` なら `Ok(IpcWaitOutcome::TimedOut)` を返す。
8. 戻り値が `-1` の場合、`io::Error::last_os_error()` の `raw_os_error()` が `Some(libc::EINTR)` なら `Ok(IpcWaitOutcome::Interrupted)` を返し、それ以外は `Err(EngineError::Ipc(...))` を返す。
9. 戻り値が正の場合、`wakeup_fd` の `revents != 0` かどうかを `wakeup_ready` に入れて `Ok(IpcWaitOutcome::Ready { wakeup_ready })` を返す。

`run_daemon` 側の待機計算では、最初に `pending_reload_at` が存在するなら残り時間を上限として `wait_timeout` を切り詰める。
本 ADR では `server.wait_for_readiness(wait_timeout, None)` を呼び出し、即時起床時（`IpcWaitOutcome::Ready`）または中断時（`IpcWaitOutcome::Interrupted`）に次のループ先頭へ戻る。

## 不変条件

- `I1`: `IpcServer::wait_for_readiness` は、`self.state` のロックを保持したまま `libc::poll` を呼び出さない。
- `I2`: `wait_for_readiness` が組み立てる `pollfd` の件数 `nfds` は常に `1 <= nfds <= MAX_WAIT_POLL_FDS`（18 件）であり、クライアント数と `wakeup_fd` の有無にかかわらずヒープ確保および配列境界外アクセスを起こさない。
- `I3`: `wait_for_readiness` は、`listener` または接続中クライアント fd が読み取り可能（`POLLIN`）または切断状態（`POLLHUP` / `POLLERR` / `POLLNVAL`）になったとき、あるいは `wakeup_fd` が通知されたとき、`timeout` の満了を待たずに `IpcWaitOutcome::Ready` を返す。
- `I4`: `libc::poll` が `EINTR` で中断されたとき、`wait_for_readiness` はエラーを返さず `IpcWaitOutcome::Interrupted` を返し、呼び出し元が `stop_flag` を再検査できる。
- `I5`: `timeout` が正かつ `1 ms` 未満のとき `libc::poll` に渡されるミリ秒値は `1` に切り上げられ、`timeout == Duration::ZERO` のときは `0`、`timeout.as_millis() > i32::MAX` のときは `i32::MAX` に飽和する。
- `I6`: 接続中クライアントが EOF で切断された場合、起床後の `IpcServer::poll` が該当接続を `swap_remove` で除去し、以後の `wait_for_readiness` がその fd を監視対象に含めないためビジーループを起こさない。
- `I7`: `libc::poll` および `WakeupPipe` は `#[cfg(all(unix, feature = "ipc"))]` 配下に閉じ込められ、非 Unix ターゲット（`wasm32-unknown-unknown`、`wasm32-wasip2`、`windows`）のコンパイルおよびテストへ影響を与えない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 接続クライアント 0 件、`wakeup_fd = None`、`timeout = 10 ms` | `nfds == 1`（リスナーのみ）で約 `10 ms` 後に `TimedOut` を返す | I1, I2 |
| 接続クライアント 16 件（`MAX_IPC_CONNECTIONS` ちょうど）、`wakeup_fd = Some(fd)` | `nfds == 18`（`MAX_WAIT_POLL_FDS` ちょうど）で境界外なく待機する | I2 |
| 待機中にクライアントから `LiveCommitReq` 1 フレーム送信 | `timeout` 満了前に `Ready { wakeup_ready: false }` を返し直後に処理される | I1, I3 |
| 待機中に `WakeupPipe::notify()` を 10 回連続呼び出し | `Ready { wakeup_ready: true }` を返し、1 回の `drain()` で全通知を消費する | I2, I3 |
| 待機中にクライアントがソケットを `close()` | `POLLHUP` 等で即起床し、`server.poll()` 後に `active_connection_count()` が 1 減って次回以降ビジーループしない | I3, I6 |
| `libc::poll` 待機中に `SIGINT`（`EINTR`） | `Interrupted` を返し、ループが `stop_flag` を確認して終了する | I4 |
| `timeout = Duration::ZERO` | `timeout_ms == 0` で即時復帰する | I5 |
| `timeout = Duration::from_micros(200)` | `timeout_ms == 1` へ切り上げてスピンを防ぐ | I5 |
| `timeout = Duration::from_secs(10_000_000)` | `timeout_ms == i32::MAX` へ飽和してオーバーフローしない | I5 |
| `wasm32-unknown-unknown` / `wasm32-wasip2` / `windows` ビルド | `libc::poll` がコンパイル対象外となり成功する | I7 |

## 受けいれ条件

- `A1`（数の条件 / 実デーモン経路 IPC レイテンシ予算）: `run_daemon` と同じ `IpcServer::wait_for_readiness(DEFAULT_DAEMON_WAIT_TIMEOUT, ...)` 待機ループ（既定タイムアウト `10 ms`）を備えたリリースビルド計測において、永続接続上の `LiveCommitReq`（`SetInputGainDb` 1 件、ドライバトグル 0 件、10,000 サンプル）往復レイテンシ `p99 <= 1.0 ms` を満たすこと（[ベンチマーク記録](../benchmarks/2026-12-19-adr0166-binary-ipc-latency.md) の `12.637 ms` から改善した結果を新しい `docs/benchmarks/` ファイルへ記録する）。
- `A2`（数の条件 / アイドル時 CPU 使用率予算）: 接続クライアント 0 件かつ音声 I/O 無音アイドルの `run_daemon` が既定タイムアウト `10 ms` で待機しているとき、10 秒間の平均 CPU 使用率が `<= 1.0 %`（シングルコア換算）であること。
- `A3`（数の条件 / 外部クレート追加ゼロ）: `Cargo.toml` および `Cargo.lock` に新規の外部クレート依存が 0 件であること（`crates/voxid/Cargo.toml` 既存の `libc = "0.2"` を再利用する）。
- `A4`（機能条件 / 即時起床と異常系安全性）: 待機中の新規接続、既存永続接続からのフレーム到着、およびオプションの `WakeupPipe::notify()` が `timeout`（`10 ms`）を待たずに復帰すること、クライアント切断後にビジーループが発生しないこと、ならびに `EINTR` 時に `IpcWaitOutcome::Interrupted` を返すこと。
- `A5`（機能条件 / 周期処理維持と非 Unix 安全性）: `TelemetryShmRing` ドレイン、`obs_client.poll`、`io_stall_monitor.evaluate`、および `config.toml` ホットリロード（50 ms デバウンス）が維持され、CI の `wasm-web`、`wasi-test`、および `windows-test` ジョブが成功すること。

## テスト設計

テスト名はプロジェクトの命名規則に従い、`adr0176_i<番号>_<内容>` および `adr0176_a<番号>_<内容>` とする。

- `crates/voxid/tests/adr0176_ipc_wait.rs`（`#![cfg(all(unix, feature = "ipc"))]`、新規の単体テストおよび結合テスト）:
  - `adr0176_i1_i2_wait_timeout_with_zero_and_max_clients`: クライアント 0 件および 16 件（`MAX_IPC_CONNECTIONS`）+ `WakeupPipe` の境界で、`timeout = 10 ms` が `TimedOut` を返し、ロック解放下（別スレッドからの `active_connection_count()` 呼び出しが待機中にブロックされないこと）で動作することを検証する。
  - `adr0176_i3_a4_wait_wakes_on_connect_frame_and_wakeup_pipe`: 別スレッドが `5 ms` 後に接続、フレーム送信、および `WakeupPipe::notify()` を行う各ケースで、`timeout = 500 ms` の `wait_for_readiness` が `50 ms` 以内に `Ready` で復帰することを検証する。
  - `adr0176_i3_i6_a4_client_eof_wakes_and_does_not_spin`: クライアント切断後に `wait_for_readiness` が即座に `Ready` を返し、`server.poll()` で接続が除去された後、次の `wait_for_readiness(20 ms, None)` が `TimedOut` で正常に待機することを検証する。
  - `adr0176_i5_timeout_conversion_boundaries`: `Duration::ZERO`、`Duration::from_micros(200)`、`Duration::from_millis(10)`、`Duration::from_secs(10_000_000)` のミリ秒変換境界を単体テストで検証する。
  - `adr0176_i4_eintr_handling`: シグナル（例: `SIGALRM` を非 `SA_RESTART` で短時間配送）または単体フックにより、`EINTR` 時に `IpcWaitOutcome::Interrupted` が返ることを検証する。
- `crates/voxid/tests/` または `docs/benchmarks/`（`A1` と `A2` の実測検証）:
  - `run_daemon` 周期ベンチマークを `IpcServer::wait_for_readiness(DEFAULT_DAEMON_WAIT_TIMEOUT, None)` 版で再実行し、ウォームアップ 500 回、計測 10,000 サンプルで `min`、`p50`、`p95`、`p99`、`p99.9`、`max`、`mean` を採取して `docs/benchmarks/` に新記録を追加する（`p99 <= 1.0 ms` の確認）。
  - アイドル時の `run_daemon`（接続 0 件）に対して 10 秒間の CPU 時間（`getrusage` または `ps -o cputime`）を計測し、平均 CPU 使用率 `<= 1.0 %` を確認して同じ記録へ追記する。
- `A3` および `A5` の検証:
  - `git diff Cargo.toml crates/*/Cargo.toml Cargo.lock` で新規外部依存が 0 件であることを確かめる。
  - CI（`.github/workflows/ci.yml`）の `wasm-web`、`wasi-test`、`windows-test`、`build-and-test`、`lint` ジョブが成功することを確かめる。

## トレードオフ

### 上限タイムアウト値の選択

`wait_for_readiness` に渡す上限タイムアウトは、IPC の往復レイテンシには原則として影響しない（`engine.sock` への到着で即時起床するため）。
一方で、fd を持たない周期処理（`TelemetryShmRing` ドレイン、`obs_client.poll`、`io_stall_monitor.evaluate`、`config.toml` `mtime` 監視）の最悪遅延と、アイドル時の起床回数（CPU 消費）には直接影響する。

| タイムアウト | `TelemetryShmRing` 最悪遅延 | アイドル起床頻度 | `io_stall_monitor`（500 ms）粒度 | `config.toml`（50 ms）粒度 | IPC `LiveCommitReq` `p99` |
| --- | ---: | ---: | ---: | ---: | --- |
| `5 ms` | 約 5 ms | 約 200 回/秒 | 1% | 10% | イベント起床のため依存しない |
| **`10 ms`（採用）** | 約 10 ms（現行維持） | 約 100 回/秒（現行維持） | 2% | 20% | イベント起床のため依存しない |
| `16 ms` | 約 16 ms（60 Hz 付近） | 約 62.5 回/秒 | 3.2% | 32% | イベント起床のため依存しない |

現行の `sleep(10 ms)` と同等の `10 ms` を既定値として採用することで、`TelemetryShmRing` の波形更新滑らかさとアイドル CPU 消費のいずれにも退行を起こさず、IPC レイテンシだけを抜本的に改善できる。
将来、GUI の高フレームレート表示（120 Hz など）で `TelemetryShmRing` の遅延短縮が必要になった場合は、`DEFAULT_DAEMON_WAIT_TIMEOUT` を `5 ms` または `8 ms` へ見直す余地がある。

### `libc::poll` vs `kqueue` / `epoll` vs 外部クレート

`kqueue` や `epoll` は数千 fd を扱うサーバーで有利だが、`voxid` の `IpcServer` はユーザー限定のローカルソケットであり、監視対象が最大 18 fd に固定されている。
そのため、`libc::poll` によるスタック配列監視は OS 別の分岐と fd の登録および解除に伴う同期バグを避けられ、既存の `libc = "0.2"` だけで完結する。

### 単一呼び出しスレッド前提の安全性

`wait_for_readiness` はロック解放後にコピー済み fd 配列へ `poll(2)` を呼ぶため、別スレッドが同時に `disconnect_all_clients()` を呼んで fd を閉じると、再利用済み fd や `EBADF` を観測する可能性がある。
実運用の `run_daemon` では制御スレッドが `server` の全操作を直列実行するためこの競合は起きない。
本 ADR ではこの前提をメソッドの事前条件として明記し、不変条件 `I1`（ロック保持中の `poll` 禁止）と両立させる。

### `local_bridge` / `obs_client` との即時起床トレードオフ

`WakeupPipe` を `LocalBridgeServer` に配線すると HTTP/WebSocket ブリッジ経由の要求も即起床できるが、チャネル送信ごとに `write(2)` が 1 回増える（ただし `EAGAIN` 無視のためノンブロッキング）。
本 ADR では最小差分として `run_daemon` から `server.wait_for_readiness(wait_timeout, None)` を呼び出して `root ADR 0166 A2`（`engine.sock`）を達成しつつ、型設計では最初から `wakeup_fd: Option<RawFd>` と `WakeupPipe` を用意して将来の拡張でも API 破壊を起こさない。

## 参考文献

- [root ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [root ADR 0166: バイナリ IPC フレーミングと差分ライブコミットの導入](0166-binary-ipc-and-live-diff-commit.md)
- [バイナリ IPC レイテンシベンチマーク記録（2026-12-19）](../benchmarks/2026-12-19-adr0166-binary-ipc-latency.md)
- POSIX `poll(2)` 仕様（IEEE Std 1003.1）
