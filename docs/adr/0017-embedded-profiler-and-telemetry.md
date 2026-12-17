# ADR 0017: 組み込みプロファイラおよびテレメトリ基盤の設計

Status: accepted-pending

## 文脈

`voxid` は 48 kHz ステレオ、既定 128 フレーム（約 2.67 ms）の周期でリアルタイム音声処理を実行する。
[ADR 0002](0002-virtual-audio-device-backend.md)、[ADR 0005](0005-audio-engine-runtime-and-control-plane.md)、[ADR 0006](0006-level-and-loudness-metering.md)、および [ADR 0011](0011-node-editor-audio-graph.md) は、オーディオスレッドにおけるゼロアロケーション、ロックフリー実行、およびブロック処理時間予算の遵守を要求している。

しかし、現在の計測手段はテストコードごとに個別定義された `CountingAllocator` と `AudioEngineStatus` の `xrun_count` に限られる。
そのため、関数やグラフノードごとの呼び出し回数、実行時間、自己時間、ヒープ確保回数、ライブメモリ消費量、プロセス RSS、および処理時間の分布を実行時に計測し、ホットスポットを特定する統合的な基盤が存在しない。

本 ADR では、`voxid` 本体に組み込む軽量プロファイラとテレメトリ基盤（`voxid::profiler`）の設計を定める。
あわせて、リアルタイムスレッドの制約を損なわないデータ転送方式、Wasm ターゲットとの両立、および CLI からの計測とレポート出力の仕様を定義する。

## 調査した事項

最初に、`crates/voxid/Cargo.toml`（10 行目から 24 行目）を確認したところ、`voxid` は `default = []` のもとで `fs`、`ipc`、`web-audio` の機能フラグを持ち、外部プロファイリングクレートへの依存を持たない。
必要な機能は固定長テーブル、原子カウンタ、SPSC リングバッファ、および JSON 整形であり、再実装が容易であるため、外部クレートを追加せず自前で実装する方針が適している。

次に、既存のリアルタイムアロケーション計測手法として、`crates/voxid/tests/adr0002_realtime_alloc.rs`（9 行目から 38 行目）を含む複数の結合テストで `GlobalAlloc` を実装した `CountingAllocator` と `thread_local!` カウンタが重複定義されていることを確認した。
このパターンを `voxid::profiler` へ統合すれば、テスト専用の監視だけでなくアプリケーション全体の確保回数、解放回数、確保バイト数、および最大使用量を一元的に計測できる。

さらに、`crates/voxid/src/engine/queue.rs`（13 行目から 118 行目）および `crates/voxid/src/ui_state/ring.rs`（11 行目から 110 行目）を確認したところ、`UnsafeCell<MaybeUninit<T>>` と `AtomicUsize`（`Acquire` と `Release`）を用いた事前確保済みロックフリー SPSC リングバッファの実装がすでに確立されている。
プロファイラのサンプル送出にも同じ設計を踏襲できる。

一方、CLI のコマンド体系については、`crates/voxid-cli/src/main.rs`（45 行目から 96 行目）にプロファイラ用コマンドがまだ存在せず、[ADR 0010](0010-cli-mixer-group-send-commands.md)（50 行目）で `voxid profile` が音声変換プロファイル（`profiles/<id>.toml`）向けの将来コマンドとして言及されていることを確認した。
名前の衝突を避けるため、本 ADR で追加するプロファイラ用 CLI サブコマンドは `voxid perf` とする。

また、[ADR 0007](0007-wasm-browser-trial-and-wasi-build.md) および `crates/voxid/src/lib.rs`（6 行目から 7 行目）は、`crates/voxid` が `wasm32-unknown-unknown` と `wasm32-wasip2` の双方でビルドできることを求めている。
`std::time::Instant` は `wasm32-unknown-unknown` 環境でパニックするため、時刻取得とプロセス RSS 取得は `cfg(target_arch = "wasm32")` で分離する必要がある。

## 実装すること

### 1. 4 つの計測軸の統合 (`voxid::profiler`)

`crates/voxid/src/profiler/` モジュールを新設し、関数呼び出しと実行時間スパン、アロケーションとメモリ消費、ブロック処理時間分布、およびホットスポット分析を統合する。

第一の軸である関数呼び出し回数と実行時間スパンは、RAII スパンガード `ProfileScopeGuard` と `profile_scope!` マクロで計測する。
各計測対象は事前登録された固定長スパンテーブル（最大 `MAX_SPANS = 256`）に `SpanId` として割り当て、`AudioGraph` の 6 段階、`CompiledAudioGraph` の各ノード種別、およびミキサーや制御プレーンの主要関数を識別する。
スレッドローカルのコールスタック（深さ上限 `MAX_CALL_DEPTH = 32`）で親子の入れ子関係を追跡し、親スパンの自己時間 `self_ns` は自身の経過時間から直下の子スパンの合計時間を差し引いて算出する。

第二の軸であるアロケーション回数、バイト数、およびメモリ消費は、`voxid::profiler::alloc::CountingAllocator` で計測する。
グローバル原子カウンタでプロセス全体の `alloc_count`、`dealloc_count`、`realloc_count`、`alloc_bytes`、`dealloc_bytes`、`live_bytes`、および `peak_bytes` を更新する。
あわせてスレッドローカルカウンタでスレッド別の確保と解放を記録し、スパン開始時と終了時の差分を `SpanSample` に格納するとともに、オーディオスレッドの確保回数 `audio_thread_alloc_count` と解放回数 `audio_thread_dealloc_count` を独立して監視する。
さらに、プロセス RSS を取得する `read_process_rss_bytes()` を設け、macOS では `libc` の `mach_task_basic_info`、Linux では `/proc/self/statm` から現在の常駐メモリ量を取得する。

第三の軸および第四の軸であるブロック処理時間分布とホットスポット発見は、制御スレッド側の集計器 `ProfilerAggregator` で行う。
`ProfilerAggregator` はスパン別の `call_count`、`total_ns`、`self_ns`、`min_ns`、`max_ns`、および固定容量リングバッファから算出した `p95_ns` と `p99_ns` を集計し、`self_ns` 降順のホットスポットランキングを構築する。
同時に、オーディオスレッドの 1 ブロック処理時間を 32 バケットの対数ヒストグラム（`BlockTimeHistogram`）に記録し、設定されたサンプルレートとフレーム長から決まる処理時間予算（48 kHz かつ 128 フレームの既定値で 2,666,667 ns）を超過した回数を `overrun_count` として計数する。
集計結果はテキストのランキング表、構造化 JSON（`ProfilerReport`）、および Chrome Trace 形式（`traceEvents` JSON 配列の Complete イベント `ph: "X"`）として出力する。

### 2. リアルタイムスレッドのゼロアロケーションとロックフリー保証

オーディオスレッド上でプロファイラが動作するときも、ヒープ確保、ヒープ解放、およびブロッキングロックの取得は一切行わない。
スパン終了時に生成される `SpanSample`（`Copy` を実装した固定長構造体）は、起動時に事前確保した SPSC リングバッファ `ProfilerSampleRing`（既定容量 4,096 件）を通じて制御スレッドへ送出する。
リングバッファが満杯のときは、オーディオスレッドを待たせず新しいサンプルを破棄し、原子カウンタ `dropped_samples` のみを 1 加算する。

プロファイラのオーバーヘッドを制御するため、Cargo feature `profiling`（`default = []`）とランタイム有効化フラグ `AtomicBool` の二段階制御を導入する。
`profiling` feature が無効のビルドでは、`profile_scope!` マクロが空ブロックに展開され、ガードやリング生成を含む計測処理がゼロコスト抽象化によりコンパイル時に除去される。
`profiling` feature が有効なビルドでも、ランタイムフラグが `false` の間は `Ordering::Relaxed` の 1 回のロードのみで計測をスキップする。

### 3. プラットフォーム抽象化と Wasm ターゲット両立

時刻取得は `profiler::clock::now_ns() -> u64` として抽象化し、`wasm32-unknown-unknown` ターゲットでのビルドとテストがパニックしない構成とする。
ネイティブ環境および `wasm32-wasip2` では単調増加クロック（`std::time::Instant` の起動基準差分）を使用する。
`wasm32-unknown-unknown` では OS クロックが存在しないため、既定では `0` を返すノーオペレーション実装とし、`web-audio` などの呼び出し元から単調時刻プロバイダ関数を登録できるフックを設ける。
`read_process_rss_bytes()` は `#[cfg(any(target_os = "macos", target_os = "linux"))]` のみを実装対象とし、`wasm32` およびその他プラットフォームでは常に `None` を返す。

### 4. IPC、CLI、およびベンチマーク連携

稼働中のヘッドレスデーモン（[ADR 0005](0005-audio-engine-runtime-and-control-plane.md)）から計測結果を取得するため、`IpcRequest` に `ProfilerStatus`、`ProfilerControl { enabled: bool, reset: bool }`、`ProfilerReport { top_n: usize }`、および `ProfilerTrace` を追加する。
対応する `IpcResponse` には `ProfilerReport(ProfilerReport)` と `ProfilerTraceJson(String)` を追加する。

CLI には `voxid perf` サブコマンドを追加し、`status`、`enable`、`disable`、`reset`、`report`、および `bench` を提供する。
`voxid perf report` は出力形式（`text`、`json`、`chrome-trace`）と上位件数 `--top` を指定でき、`--snapshot` オプション指定時は `docs/benchmarks/` 配下にタイムスタンプ付きファイルとして保存する。
`voxid perf bench` はオーディオデバイスを開かずに `MemoryAudioBackend` と `CompiledAudioGraph` を指定ブロック数実行し、オフラインのホットスポットとアロケーション検査を行う。
既存の結合テスト（`crates/voxid/tests/adr0002_realtime_alloc.rs` など）に個別定義された `CountingAllocator` は、本 ADR の実装時に `voxid::profiler::alloc::CountingAllocator` へ一括移行する。

## 実装しないこと

外部のテレメトリコレクタ（OpenTelemetry や StatsD など）へのネットワーク送信機能は実装しない。
`voxid-gui` 上でのフレームグラフやタイムライン描画パネルの UI 実装は本 ADR の対象外とし、後続の GUI 専用 ADR で扱う。
OS カーネルやハードウェア割り込みを用いるサンプリングプロファイラ（`perf_event_open` や Mach スレッドサンプラ）は導入しない。

## 型とデータ構造

`crates/voxid/src/profiler/` に追加する主要な型は次のとおりである。

```rust
use serde::{Deserialize, Serialize};

/// 事前登録された計測スパンの識別子。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SpanId(pub u16);

/// 静的メタデータを持つスパン定義。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanMeta {
    pub id: SpanId,
    pub name: &'static str,
    pub category: &'static str,
}

/// サンプルを発生させたスレッドの種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreadKind {
    AudioRealtime,
    Control,
    Ui,
    Other,
}

/// オーディオスレッドから SPSC リング経由で送出される固定長サンプル。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanSample {
    pub span_id: SpanId,
    pub thread_kind: ThreadKind,
    pub start_ns: u64,
    pub duration_ns: u64,
    pub self_ns: u64,
    pub alloc_count: u32,
    pub alloc_bytes: u64,
}

/// スパン単位の集計結果とパーセンタイル統計。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpanStats {
    pub span_id: SpanId,
    pub name: String,
    pub category: String,
    pub call_count: u64,
    pub total_ns: u64,
    pub self_ns: u64,
    pub min_ns: u64,
    pub max_ns: u64,
    pub p95_ns: u64,
    pub p99_ns: u64,
    pub alloc_count: u64,
    pub alloc_bytes: u64,
}

/// オーディオスレッド 1 ブロック処理時間の 32 バケット対数ヒストグラム。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockTimeHistogram {
    pub buckets: [u64; 32],
    pub total_blocks: u64,
    pub budget_ns: u64,
    pub overrun_count: u64,
}

/// アロケータおよび OS から採取したメモリ消費スナップショット。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySnapshot {
    pub alloc_count: u64,
    pub dealloc_count: u64,
    pub realloc_count: u64,
    pub alloc_bytes: u64,
    pub dealloc_bytes: u64,
    pub live_bytes: u64,
    pub peak_bytes: u64,
    pub audio_thread_alloc_count: u64,
    pub audio_thread_dealloc_count: u64,
    pub rss_bytes: Option<u64>,
}

/// テキスト表、JSON、およびスナップショット保存に用いる統合レポート。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilerReport {
    pub enabled: bool,
    pub dropped_samples: u64,
    pub memory: MemorySnapshot,
    pub block_histogram: BlockTimeHistogram,
    pub hotspots: Vec<SpanStats>,
}

/// 事前確保済み SPSC サンプルリングとプロデューサ、コンシューマ、および公開関数群。
pub struct ProfilerSampleRing;
pub struct ProfilerSampleProducer { /* SPSC write half */ }
pub struct ProfilerSampleConsumer { /* SPSC read half */ }

impl ProfilerSampleRing {
    pub fn new(requested_capacity: usize) -> (ProfilerSampleProducer, ProfilerSampleConsumer);
}

impl ProfilerSampleProducer {
    /// ブロックおよびヒープ確保を行わずにサンプルを送出する。満杯時は false を返す。
    pub fn push(&mut self, sample: SpanSample) -> bool;
}

impl ProfilerSampleConsumer {
    /// 制御スレッド側で最古のサンプルを 1 件取り出す。
    pub fn pop(&mut self) -> Option<SpanSample>;
}

/// プラットフォーム抽象化された単調増加クロック（ナノ秒）とプロセス RSS 取得。
pub fn now_ns() -> u64;
pub fn read_process_rss_bytes() -> Option<u64>;
```

`crates/voxid/Cargo.toml` には次の feature を追加する。

```toml
[features]
default = []
fs = []
ipc = ["fs", "dep:serde_json"]
web-audio = []
profiling = []
```

## CLI の呼び出しとヘルプ

`voxid perf` サブコマンドの呼び出し構文と `--help` の出力は次のとおりである。

```text
$ voxid perf --help
Inspect embedded profiler metrics, hotspots, and run offline benchmarks

Usage: voxid perf <COMMAND>

Commands:
  status   Show profiler state, memory counters, and overrun summary
  enable   Enable runtime profiler sampling on the running engine
  disable  Disable runtime profiler sampling on the running engine
  reset    Reset accumulated profiler counters and histograms
  report   Export hotspot ranking, JSON report, or Chrome Trace events
  bench    Run an offline MemoryAudioBackend benchmark and print hotspots
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`report` および `bench` の代表的な呼び出し例は次のとおりである。

```sh
# 上位 15 件のホットスポットとメモリ消費を人間可読な表で表示する
$ voxid perf report --top 15 --format text

# Chrome Trace 形式をファイルへ出力する
$ voxid perf report --format chrome-trace --out trace.json

# docs/benchmarks/ へ JSON スナップショットを保存する
$ voxid perf report --format json --snapshot

# 48 kHz 128 フレームで 10,000 ブロックをオフライン計測する
$ voxid perf bench --blocks 10000 --format text
```

## 不変条件

- `I1`: `profiling` feature が無効のビルドでは、`profile_scope!` によるヒープ確保、スパンサンプルの記録、および SPSC リングへの書き込みは一切発生しない。
- `I2`: `ThreadKind::AudioRealtime` として登録されたスレッド上で `profile_scope!` の開始と終了、`ProfilerSampleProducer::push`、およびブロック時間ヒストグラム記録を実行しても、オーディオスレッド上のヒープ確保回数、ヒープ解放回数、およびブロッキングロック取得回数は常に 0 回である。
- `I3`: 入れ子になったスパン（親スパン A の内部で子スパン B を実行する場合）において、親スパンの自己時間 `self_ns` は `A.duration_ns - B.duration_ns` 以下の非負値であり、すべての集計済み `SpanStats` について `self_ns <= total_ns` および `min_ns <= max_ns` が成り立つ。
- `I4`: コールスタック深さが上限 `MAX_CALL_DEPTH`（32）を超えた場合、および `ProfilerSampleRing` が容量上限に達した場合でもパニックやスレッドのブロックは発生せず、超過したサンプルのみが破棄されて `dropped_samples` が増加する。
- `I5`: `CountingAllocator` が有効な区間で確保したすべてのヒープメモリが同じ区間内で解放されたとき、区間終了時の `live_bytes` は区間開始前の値と一致し、`peak_bytes` は区間内の最大 `live_bytes` 以上である。
- `I6`: `BlockTimeHistogram` において、`budget_ns` を 1 ns 以上超過したブロックの回数のみが `overrun_count` に加算され、全 32 バケットのカウント合計は `total_blocks` と常に一致する。
- `I7`: `ProfilerReport` の `hotspots` は `self_ns` の降順（同値時は `SpanId` の昇順）に決定論的に整列され、Chrome Trace 出力は有効な JSON として解釈できる。
- `I8`: `wasm32-unknown-unknown` および `wasm32-wasip2` ターゲットにおいて、`profiling` feature の有効と無効を問わずビルドが成功し、`read_process_rss_bytes()` はパニックせず `None` を返す。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `profiling` feature 無効で `profile_scope!` を 1,000 回実行 | 確保回数 0、サンプル数 0 でオーバーヘッドなく終了する | I1 |
| サンプル 0 件の空状態で `ProfilerReport` を生成 | `hotspots` が空ベクタ、`total_blocks` が 0、パニックしない | I6, I7 |
| オーディオスレッドで `SpanSample` を 1 件生成して送信 | `audio_thread_alloc_count == 0` かつ `audio_thread_dealloc_count == 0` | I2 |
| 親スパン 100 ns 内で子スパン 40 ns を実行 | 親の `self_ns` が 60 ns、子の `self_ns` が 40 ns となる | I3 |
| コールスタック深さ 32 段と 33 段目の入れ子スパン | 32 段目まで記録され、33 段目はパニックせず破棄される | I4 |
| 容量 4,096 のリングへ 4,096 件と 4,097 件目を連続投入 | 4,096 件目まで保持され、4,097 件目で `dropped_samples == 1` | I4 |
| 1,024 バイト確保した直後に同一サイズを解放 | `live_bytes` が元に戻り、`peak_bytes` に増加分が残る | I5 |
| 処理時間が `budget_ns` ちょうどと `budget_ns + 1` のブロック | `budget_ns` ちょうどは非超過、`budget_ns + 1` で `overrun_count == 1` | I6 |
| `wasm32-unknown-unknown` と `wasm32-wasip2` で `read_process_rss_bytes()` を呼出 | ビルドが通り、実行時に `None` を返す | I8 |

## 受けいれ条件

- `A1`: `cargo test -p voxid --features profiling` により、関数呼び出し回数、スパンの合計時間と自己時間および `p95` と `p99`、アロケーション回数とバイト数、ホットスポットランキング表、および Chrome Trace JSON 出力が自動テストで検証できる。
- `A2`: `AudioEngineRuntime` および `CompiledAudioGraph` のブロック処理中にプロファイラを有効化しても、オーディオスレッドでのヒープ確保回数と解放回数が 0 回であることを自動テストで確認できる。
- `A3`: `voxid perf report` で `text`、`json`、および `chrome-trace` の各形式を出力でき、`--snapshot` 指定で `docs/benchmarks/` へスナップショットファイルを保存できる。
- `A4`: `voxid perf bench` により、オーディオデバイスなしで `MemoryAudioBackend` と `CompiledAudioGraph` を反復実行し、ブロック時間ヒストグラムとホットスポット一覧を取得できる。
- `A5`: `wasm32-unknown-unknown` と `wasm32-wasip2` の双方で `crates/voxid` の `cargo check` が `profiling` feature 有無の両条件で成功する。

## テスト設計

不変条件 `I1` から `I8` および受けいれ条件 `A1` から `A5` は、`crates/voxid` と `crates/voxid-cli` の自動テストとして実装する。
実装に先立って、次のテスト関数名で失敗するテストを作成する。

- `adr0017_i1_disabled_feature_performs_zero_overhead`: `profiling` feature 無効時に `profile_scope!` がスパン登録やヒープ確保を行わないことを検証する。
- `adr0017_i2_a2_audio_thread_profiling_zero_alloc_and_lock_free`: `CountingAllocator` を用いて、`AudioRealtime` スレッド上で `CompiledAudioGraph` と `profile_scope!` を実行した際の確保回数と解放回数が 0 回であることを検証する。
- `adr0017_i3_nested_spans_compute_self_and_total_time`: 親スパンと子スパンの入れ子計測で `self_ns` から子スパン時間が減算され、`self_ns <= total_ns` と `min_ns <= max_ns` が保たれることを検証する。
- `adr0017_i4_depth_and_ring_overflow_drop_without_panic`: コールスタック 33 段目およびリング容量 4,096 超過時にパニックせず `dropped_samples` が増加することを検証する。
- `adr0017_i5_counting_allocator_tracks_live_and_peak_bytes`: 1,024 バイトの確保と解放で `live_bytes` が復元し、`peak_bytes` が最大値を保持することを検証する。
- `adr0017_i6_block_histogram_counts_overruns_and_totals`: `budget_ns` 境界のブロック投入で `overrun_count` とバケット合計 `total_blocks` の一致を検証する。
- `adr0017_i7_a1_hotspot_ranking_and_chrome_trace_json`: 複数スパンの集計結果が `self_ns` 降順で整列され、テキスト表、JSON、および Chrome Trace JSON としてパース可能であることを検証する。
- `adr0017_i8_a5_wasm32_targets_build_and_rss_returns_none`: `wasm32` 条件分岐下で `read_process_rss_bytes()` が `None` を返し、ターゲットビルドが通ることを検証する。
- `adr0017_a3_a4_cli_perf_report_and_bench_workflow`: `voxid perf bench` と `voxid perf report` の実行、各種フォーマット出力、および一時ディレクトリへのスナップショット書き出しを検証する。

## トレードオフ

第一に、外部クレート（`tracing` や `puffin` など）を採用せず `voxid::profiler` を自前実装する判断は、機能拡張時の実装コストが増える反面、依存ツリーとコンパイル時間を抑え、Wasm ターゲット対応やオーディオスレッド向けの厳格なゼロアロケーション保証を完全に制御できる利点がある。

第二に、`voxid profile` ではなく `voxid perf` を採用した理由は、[ADR 0010](0010-cli-mixer-group-send-commands.md) が音声変換プロファイル操作のために `voxid profile` を予約しているためである。
両者の責務を明確に分けることで、将来の変換プロファイル機能追加時に CLI の破壊的変更を防ぐことができる。

第三に、コールスタック深さ上限を 32、スパンテーブル上限を 256、SPSC リング容量を 4,096 と固定長にした設計は、動的な深掘りや無限の履歴保持を捨てる代わりに、リアルタイムスレッドでのメモリ確保ゼロと予測可能な O(1) の計測コストを保証する。
今後さらに深いコールスタックや動的スパン登録が必要になった場合は、後続の ADR で定数拡大またはスパン登録テーブルの拡張を検討する。

## 参考文献

- `crates/voxid/tests/adr0002_realtime_alloc.rs`: 既存の `CountingAllocator` と `thread_local!` カウンタ実装
- `crates/voxid/src/engine/queue.rs`: 事前確保済み SPSC リングバッファ実装
- `crates/voxid/src/ui_state/ring.rs`: テレメトリ用 SPSC リングバッファ実装
- Chrome Trace Event Format: https://docs.google.com/document/d/1CvAClvFfyA5R-PhYUmn5OOQtYMH4h6I0nSsKchNAySU/
