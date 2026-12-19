# ADR 0173: 常駐デーモン起動時のリアルタイム音声 I/O 初期化と共有メモリ接続

Status: accepted-pending {"depends":["docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md"]}

## 文脈

[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) は、非特権ユーザーレベルの常駐デーモン（`voxid run --foreground`、`RuntimeMode::HeadlessDaemon`）を音声処理の主所有者として位置づけ、`voxid-gui` が既定で常駐デーモンを自動起動して `RuntimeMode::AttachedClient` として接続する構成を導入した。
しかし、この既定経路で `voxid-gui` を起動すると、YouTube などのシステム音声や物理マイクの音が取り込まれず、出力デバイスにも音声が供給されず、GUI の波形とメーターが平坦なまま動かない。

この無音状態の直接の原因は、常駐デーモン本体（`run_daemon`）が `voxid-gui` の `RuntimeMode::EmbeddedInGui` 経路と異なる簡易 I/O 起動経路を呼び出していることにある。
加えて、`TelemetryShmReader` のドレイン処理にも、書き込みが読み出しと並行して進んだ場合に未読バケットを読み飛ばす競合が潜んでいる。

そのため本 ADR では、`run_daemon` の音声 I/O 初期化を `EmbeddedInGui` と同じ設定駆動、回復可能、かつ仮想共有メモリ接続済みの経路へ統一し、あわせて `TelemetryShmReader::drain_into` のカーソル更新競合を修正する。

## 調査した事項

`.worktrees/adr-proposals-rc2` の現行ソースコードを調査し、以下の事実を確認した。

- **デーモン起動時の `io_driver.start(graph)` 呼び出し（主原因）**:
  [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)（200〜204 行目）の `run_daemon` は、`PlatformAudioIoDriver::new(block_frames)` の直後にトレイトメソッド `io_driver.start(graph)?` を呼んでいる。
  [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)（1766〜1783 行目）の `impl AudioIoDriver for PlatformAudioIoDriver` における `start` は、`self.clock_mode = IoClockMode::TimerFallback` を固定し、`spawn_timer_loop(graph, None, 4, Vec::new())` を呼ぶ。
  その結果、`pool_opt` が `None`、`out_count` が固定値 `4`、macOS の `keep_inputs` が空の `Vec::new()`、`virtual_shm` が `None`（1293〜1310 行目）となる。
  `run_timer_loop`（1352〜1355 行目）は `pool_opt` が `None` のとき `graph.process_block(&[], &mut out_slices[..out_count], &mut monitor[..n], n)` を呼び、入力スライス `&[]` のみを処理し続ける。
  したがって、CoreAudio の物理入力、`SystemAudio`、および `Application` のキャプチャストリームも、物理出力およびモニターストリームも一つも開かれず、波形バケットは無音になり続ける。

- **デーモン起動時の `virtual_shm_arena` 未配線（主原因のもう半分）**:
  [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)（171〜184 行目）では、`MacOsShmAudioBackend::open_default()` が返した `backend` から `backend.shared_arena()` を取り出さず、そのまま `runtime.attach_virtual_backend(Box::new(backend))` に渡して所有権を手放している。
  201 行目の `PlatformAudioIoDriver::new(block_frames)` には `set_virtual_shm_arena` が呼ばれていない。
  このため、`DirectCallbackProcessor`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) 1452〜1454 行目）は `virtual_shm_arena` を受け取れず、仮に後から I/O を再構築しても仮想オーディオ共有メモリ（`/voxid-shm-v1`）と接続されない。

- **起動失敗時のフォールバック欠落とストール監視の挙動**:
  [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)（203 行目）は `?` で即時終了するため、物理出力デバイスが存在しない、または開けない環境でも `TimerFallback` へ退避しない。
  また、`IoStallMonitor::evaluate`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) 1880〜1887 行目）は `IoClockMode::TimerFallback` のときに常に `false` を返すため、`coreaudiod` 再起動で `current_generation` が進むか、構造変更を含む設定リロードが走るまで `TimerFallback` から自力復帰しない。

- **`EmbeddedInGui` および再起動経路との対比**:
  [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（949〜992 行目）の `startup_embedded_inner` は、`virtual_shm_arena = Some(backend.shared_arena())` を保持したうえで `new_io_driver_with_shm`（300〜309 行目）によって `driver.set_virtual_shm_arena(Arc::clone(arena))` を呼び、`start_driver_with_fallback`（312〜331 行目）で `driver.start_with_config_recoverable(graph, config)` を実行し、失敗時のみ `driver.start_timer_fallback(graph, config)` へ退避して警告を集める。
  [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)（1785〜1801 行目）の `PlatformAudioIoDriver::stop` は `self.backend` のみを `Idle` へ置き換え、`self.virtual_shm_arena` を保持する。
  そのため、`spawn_cli_io_restart`（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs) 391〜434 行目）と `reload_from_disk` 経由の `commit_config_on_runtime_with_crossfade`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) 1363〜1376 行目）は、起動時に一度 `virtual_shm_arena` を設定しておけば再起動後もそのアリーナを引き継ぐ。

- **テレメトリ共有メモリ（`telemetry_shm.rs`）と転送経路の監査結果**:
  [crates/voxid/src/engine/telemetry_shm.rs](../../crates/voxid/src/engine/telemetry_shm.rs)（43〜45 行目、333〜353 行目、153〜184 行目）を確認した。
  Unix の共有メモリ名は `/voxid-telemetry-{uid}-v1`（最大 30 バイトで macOS の `shm_open` 上限 31 バイト未満）であり、作成時は `shm_open(..., O_CREAT | O_RDWR, 0o600)` と `fchmod(fd, 0o600)` を実行し、`init_header_and_slots` が `write_seq = 0` と全スロットの `guard = 0` を初期化してから `epoch` を公開する。
  [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)（129〜145 行目、281〜287 行目）でも、`telemetry_writer` と `telemetry_history` は同じ `initial_epoch` で初期化され、双方のシーケンスは `0` から始まる。
  [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（645〜648 行目、2767〜2770 行目）は `TelemetryShmReader::open_from_spec` に成功したときに `drain_into` を呼び、失敗したときだけ `PollTelemetry` へフォールバックする。
  一方で、以下の二次的な問題を 1 件、仕様上の留意点を 1 件確認した。
  1. **カーソル飛び競合（不具合）**: [crates/voxid/src/engine/telemetry_shm.rs](../../crates/voxid/src/engine/telemetry_shm.rs)（742〜769 行目）の `TelemetryShmReader::drain_into` は、ループ開始前に読んだ `write_seq` までしか処理しないにもかかわらず、768 行目で `self.last_seq = write_seq.max(self.region.header().write_seq.load(Ordering::Acquire));` と更新する。
     ループ実行中にライターが新しいバケットを書き込んだ場合、その差分 `[write_seq, latest)` のバケットを一度もコールバック `f` に渡さずに `last_seq` だけが進み、該当バケットが永続的に欠落する。
  2. **既存デーモン接続時の `last_seq = 0`（留意点、本 ADR では変更しない）**: `TelemetryShmReader::from_region`（676〜691 行目）は `last_seq` を常に `0` に初期化する。
     長時間稼働して `write_seq > 4096` となったデーモンへ新規 GUI が接続した場合、最初の `drain_into` で最大 `TELEMETRY_SHM_CAPACITY`（4096）件の過去バケットが再生されるが、波形が平坦になる原因ではない。
     なお、既存の `adr0162_i4_telemetry_shm_empty_single_exact_and_overflow`（[crates/voxid/tests/adr0162_ipc_and_telemetry_shm.rs](../../crates/voxid/tests/adr0162_ipc_and_telemetry_shm.rs) 199, 223, 240 行目）はいずれもプッシュ前にリーダーを開くため、本 ADR では `last_seq: 0` の初期仕様は維持する。

## 実装すること

本 ADR では、常駐デーモンが `EmbeddedInGui` と同等のリアルタイム音声 I/O を起動し、かつテレメトリ読み出しでバケット欠落を起こさないために、以下の 3 点を実装する。

### 1. 回復可能な音声 I/O 起動ヘルパーの共通化

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) の `PlatformAudioIoDriver` に、設定駆動起動、`TimerFallback` への自動退避、および警告収集を一括で行うメソッド（または自由関数）を追加し、`run_daemon`（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)）と `start_driver_with_fallback`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)）の重複を防ぐ。
このメソッドは最初に `start_with_config_recoverable(graph, config)` を呼び出し、失敗した場合のみ警告を記録して `start_timer_fallback(graph, config)` を試みる。
`start_timer_fallback` さえ失敗した場合は、所有権を保持した `AudioGraph` を呼び出し元へ返して `runtime.restore_graph(graph)` で失わずに回収する。
いずれの経路でも内部で `take_warnings()` を収集して `IoStartupOutcome::warnings` に格納して返し、呼び出し元は `take_warnings()` を改めて呼ばずに `IoStartupOutcome::warnings` を参照する。これにより、デバイスオープン失敗やキャプチャストリーム起動失敗を沈黙させない。

### 2. `run_daemon` における `virtual_shm_arena` 配線と設定駆動 I/O 起動

[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs) の `run_daemon` を次のように修正する。

- macOS ブロック（171〜184 行目）で `MacOsShmAudioBackend::open_default()` が成功した際、`runtime.attach_virtual_backend(Box::new(backend))` の前に `virtual_shm_arena = Some(backend.shared_arena())` を保持する。
- `PlatformAudioIoDriver::new(block_frames)`（201 行目）の直後に、`virtual_shm_arena` が `Some` であれば `io_driver.set_virtual_shm_arena(arena)` を呼ぶ。
- `io_driver.start(graph)?`（202〜204 行目）を削除し、上記 1. の回復可能な設定駆動起動ヘルパーを呼び出して `runtime.config()` を渡す。
- 返された警告をすべて `eprintln!("voxid: warning: {warning}")` で出力し、未回復の `AudioGraph` が返った場合は `runtime.restore_graph(graph)` を実行する。
- 起動ログ（225〜231 行目）に `io_driver.stats().clock_mode` を含め、運用時および障害調査時に `FullDuplexCallback`、`OutputCallbackDirect`、または `TimerFallback` のいずれで起動したかを即座に識別できるようにする。

なお、`io_stall_monitor` の初期化（209〜215 行目）、`spawn_cli_io_restart`（391〜434 行目）、および `reload_from_disk`（1055〜1068 行目）は、`io_driver` が起動時点で `virtual_shm_arena` と正しい `clock_mode` を保持するため、追加の配線変更なしでそのまま回復および再構築時にも動作する。
あわせて、`impl AudioIoDriver for PlatformAudioIoDriver` の `start`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) 1766 行目）の doc コメントに、設定なしの `TimerFallback` 起動専用であり実運用では `start_with_config_recoverable`（または本 ADR のヘルパー）を使うべき旨を明記する。

### 3. `TelemetryShmReader::drain_into` のカーソル飛び修正

[crates/voxid/src/engine/telemetry_shm.rs](../../crates/voxid/src/engine/telemetry_shm.rs)（768 行目）のカーソル更新を修正する。
具体的には、`self.last_seq = write_seq.max(self.region.header().write_seq.load(Ordering::Acquire));` を `self.last_seq = seq;` に変更する。
これにより、ドレイン中にライターが新しいバケットを追記しても、`last_seq` は実際に読み出しループで処理（またはオーバーフロー回避でスキップ）した `seq` までに留まり、新規バケットは次の `drain_into` 呼び出しで漏れなく取得される。

## 実装しないこと

- `AudioIoDriver` トレイト定義および `PlatformAudioIoDriver::start` シグネチャの変更または削除（既存テストおよびトレイト互換性を維持する）。
- Windows 版 `run_daemon`（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs) 1162〜1206 行目）への `PlatformAudioIoDriver` および `IpcServer` 導入（別 ADR で扱う）。
- `run_daemon` への `VOXID_TEST_SHM_FILE` 分離オプション追加（必要になった時点で別 ADR で扱う）。
- `TelemetryShmReader::from_region` の初期 `last_seq: 0` からライブ末尾開始（`last_seq = write_seq`）への意味変更（既存テストおよび初回表示方針への影響を切り分けるため別 ADR とする）。
- `IoStallMonitor::evaluate` が `IoClockMode::TimerFallback` をストール対象に含めるかどうかの再設計（本 ADR により、正常時は最初から `FullDuplexCallback` または `OutputCallbackDirect` で起動するため）。

## 型とデータ構造

既存の公開型（`AudioGraph`、`VoxidConfig`、`IoClockMode`、`PlatformAudioIoDriver`、`TelemetryShmReader`）のレイアウトは変更しない。
[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) に以下のヘルパー関数（または `PlatformAudioIoDriver` のメソッド）を追加する。

```rust
/// Result of starting a [`PlatformAudioIoDriver`] with config-driven selection
/// and automatic `TimerFallback` recovery (ADR 0173).
pub struct IoStartupOutcome {
    /// Returned only when both config-driven startup and timer fallback failed.
    pub unrecovered_graph: Option<AudioGraph>,
    /// Non-fatal warnings collected during startup, fallback, and capture open.
    pub warnings: Vec<String>,
}

impl PlatformAudioIoDriver {
    /// Starts the driver using `config` (`start_with_config_recoverable`), falling
    /// back to `start_timer_fallback` with warning capture if hardware output open fails.
    pub fn start_with_config_and_fallback(
        &mut self,
        graph: AudioGraph,
        config: &VoxidConfig,
        context_label: &str,
    ) -> IoStartupOutcome { ... }
}
```

[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs) では、`run_daemon` から切り出した小さなヘルパー `prepare_daemon_io_driver` を置いて単体テスト可能にしてよい。

```rust
#[cfg(all(unix, not(target_arch = "wasm32")))]
fn prepare_daemon_io_driver(
    block_frames: usize,
    virtual_shm_arena: Option<&Arc<voxid::backend::ShmArena>>,
) -> PlatformAudioIoDriver { ... }
```

## 不変条件

- `I1`: `run_daemon`（および `prepare_daemon_io_driver`）は `PlatformAudioIoDriver` の起動時に `io_driver.start(graph)` を呼ばず、`start_with_config_and_fallback` を用いて `runtime.config()` に基づく `IoClockPlan`（`FullDuplexCallback`、`OutputCallbackDirect`、または物理出力なし時の `TimerFallback`）を選択する。
- `I2`: `MacOsShmAudioBackend` の接続に成功した場合、`run_daemon` が構築した `PlatformAudioIoDriver` は `backend.shared_arena()` と同一の `Arc<ShmArena>` を `virtual_shm_arena()` に保持し、`stop()` および再起動（`spawn_cli_io_restart` および `commit_config_on_runtime_with_crossfade`）の後も同じアリーナを保持し続ける。
- `I3`: `start_with_config_and_fallback` は、物理出力デバイスのオープン失敗時にパニックや即終了せず `IoClockMode::TimerFallback` へ退避して警告を `warnings` に記録し、`start_timer_fallback` も失敗した場合は渡された `AudioGraph` を `unrecovered_graph` として欠損なく返却する。
- `I4`: 仮想入力または仮想出力のみを持つ `VoxidConfig` で `start_with_config_and_fallback` を起動した場合（`TimerFallback` 選択時）、`pool_opt` が構築され `virtual_shm_arena` 経由で仮想スロットの PCM 入出力と `WaveformBucket` 生成が継続する。
- `I5`: `TelemetryShmReader::drain_into` が `[initial_last_seq, write_seq)` を処理している最中にライターが `write_seq` を進めた場合でも、更新後の `self.last_seq` は実際にループで処理またはオーバーフロー回避で進めた `seq` を超えず、並行して書き込まれたバケットは次の `drain_into` 呼び出しでコールバック `f` に渡される。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 物理出力デバイス未設定（仮想入出力のみ）の `VoxidConfig` で `start_with_config_and_fallback` を呼ぶ | `clock_mode == IoClockMode::TimerFallback`、`unrecovered_graph.is_none()` であり、仮想 SHM 経由で非ゼロ PCM が入出力される | `I1, I4` |
| 存在しない物理出力デバイス UID を指定して `start_with_config_and_fallback` を呼ぶ | 警告が 1 件以上返り、`clock_mode == IoClockMode::TimerFallback` へ退避し、デーモンは終了しない | `I1, I3` |
| 既に稼働中（非 `Idle`）のドライバに `start_with_config_and_fallback` を呼ぶ | 両方の起動が `AlreadyRunning` で失敗し、`unrecovered_graph` に元の `AudioGraph` がそのまま返る | `I3` |
| `virtual_shm_arena` に `Arc<ShmArena>` を渡してドライバを作成し、`stop()` と再起動を実行する | 起動前、停止後、および再起動後のすべてで `driver.virtual_shm_arena().is_some_and(|a| Arc::ptr_eq(a, &arena))` が成り立つ | `I2` |
| `virtual_shm_arena` が `None`（SHM バックエンド接続失敗時）でドライバを作成する | パニックせず `virtual_shm_arena().is_none()` のまま起動処理へ進む | `I2` |
| `drain_into` のコールバック実行中にライターが 1 件追加プッシュする（容量内） | 1 回目の `drain_into` 後の `last_seq` は追加前の `write_seq` と一致し、2 回目の `drain_into` で追加された 1 件を受け取る | `I5` |
| `drain_into` のコールバック実行中にライターが `4096` 件ちょうど（または `4097` 件）書き込む | パニックやデータ破損を起こさず、オーバーフロー時は最新 `4096` 件の範囲へ追従する | `I5` |

## 受けいれ条件

- `A1`: `crates/voxid-cli/src/engine_cmd.rs` の `run_daemon` が `io_driver.start(graph)` を一切呼ばず、`start_with_config_and_fallback` と `set_virtual_shm_arena` を使用していることが静的確認および自動テストで確かめられる。
- `A2`: `start_with_config_and_fallback` が `TimerFallback` フォールバック、警告収集、および `AudioGraph` 返却を正しく行い、`voxid-gui` の `start_driver_with_fallback` と同一の契約を共有する。
- `A3`: `TelemetryShmReader::drain_into` がドレイン中の並行プッシュに対して未読バケットを読み飛ばさないことが自動テストで通過する。
- `A4`: macOS 実機で `voxid-gui` を既定モード（常駐デーモン自動起動および `AttachedClient`）で起動したとき、`SystemAudio`（例: YouTube 再生）と物理マイクの音声がキャプチャされて出力デバイスへ流れ、GUI の波形とメーターがリアルタイムに動作することを手動確認する。

## テスト設計

テスト関数名は `adr` スキルの命名規則に従い、`adr0173_i<番号>_<内容>` および `adr0173_a<番号>_<内容>` とする。

- `crates/voxid/tests/adr0173_io_startup_and_telemetry_race.rs`（新規結合テスト）:
  - `adr0173_i1_i3_a2_start_with_config_and_fallback_handles_missing_and_running_driver`: 存在しない物理出力 UID で `TimerFallback` へ退避し警告を返すこと、および既に起動中のドライバへ呼んだときに `unrecovered_graph` が返ることを検証する。
  - `adr0173_i2_i4_virtual_shm_arena_survives_restart_and_transfers_pcm`: ファイルバックの `ShmArena` を設定したドライバで、`TimerFallback`（仮想入出力のみ）時に非ゼロ PCM が仮想入出力スロット間で転送されること、および `stop()` 後の再起動でも `Arc::ptr_eq` で同一アリーナが保持されることを検証する。
  - `adr0173_i5_a3_telemetry_drain_into_does_not_skip_concurrent_push`: `drain_into` のコールバック `f` の内側からライターへ 1 件追加プッシュし、1 回目の戻り後の `last_seq` が追加前の `write_seq` と一致すること、および 2 回目の `drain_into` でその 1 件を受け取れることを検証する。
- `crates/voxid-cli/src/engine_cmd.rs`（モジュール内単体テスト）:
  - `adr0173_i2_a1_prepare_daemon_io_driver_attaches_shared_arena`: `prepare_daemon_io_driver` に `Some(&arena)` と `None` を渡したときの `virtual_shm_arena()` の保持を検証する。
  - 静的確認（`A1`）: レビューおよび実装完了時に `rg -n 'io_driver\.start\(' crates/voxid-cli/src/engine_cmd.rs` の出力が空であることを確認する。
- **手動確認（`A4` の macOS 実機項目）**:
  1. 既存の常駐デーモンを `voxid daemon stop`（またはプロセス終了）で停止する。
  2. `voxid-gui` を `--embedded` なしで起動し、`AttachedClient` モードで常駐デーモンが自動起動することを確認する。
  3. デーモンの起動ログの `clock_mode` が `TimerFallback` ではなく `FullDuplexCallback` または `OutputCallbackDirect` であることを確認する。
  4. YouTube 等でシステム音声を再生し、物理マイクへ音声を入力し、出力デバイス（ヘッドホン、スピーカー等）から音声が出ること、および `voxid-gui` の入力および出力波形とメーターが継続して動くことを確認する。
  5. `voxid-gui` を終了しても出力音声が継続すること、および再起動後に再び波形が復帰することを確認する（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) A3 の回帰確認）。

## トレードオフ

`PlatformAudioIoDriver::start_with_config_and_fallback` を `crates/voxid/src/io.rs` に共通化すると、`voxid` クレートの公開 API が 1 型 1 メソッド増える。
しかし、`run_daemon` と `voxid-gui` の `start_driver_with_fallback` が再び乖離するリスクを構造的に防げるため、共通化する利点が上回る。

また、`run_daemon` が起動時に CoreAudio の入出力ストリームを直接開くようになると、物理出力デバイスが存在しない CI や仮想環境では起動時に `TimerFallback` への警告ログが 1 行出るようになる。
一方で、プロセス自体は即終了せず `TimerFallback` へ退避するため、ヘッドレス環境やテスト環境での動作互換性は維持される。

## 参考文献

- [ADR 0015: リアルタイム音声 I/O とファイルソース再生](0015-realtime-audio-io-and-file-sources.md)
- [ADR 0022: コールバック駆動の低レイテンシ音声 I/O](0022-callback-driven-low-latency-audio-io.md)
- [ADR 0087: ノンブロッキングなバッファフレーム切り替え](0087-nonblocking-buffer-frame-switch.md)
- [ADR 0124: coreaudiod 再起動時の音声 I/O 自動回復](0124-coreaudiod-restart-io-recovery.md)
- [ADR 0125: HAL ドライバプロパティ修正と仮想オーディオ I/O](0125-fix-hal-driver-properties-and-virtual-audio-io.md)
- [ADR 0145: GUI ブリッジの SHM 分離と I/O アリーナ配線修正](0145-fix-bridge-shm-isolation-and-io-arena-wiring.md)
- [ADR 0147: macOS 共有メモリの既定経路を POSIX `/voxid-shm-v1` に統一](0147-unify-macos-shm-default-path-to-posix.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)
- [crates/voxid/src/engine/telemetry_shm.rs](../../crates/voxid/src/engine/telemetry_shm.rs)
