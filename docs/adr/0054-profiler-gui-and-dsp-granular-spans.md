# ADR 0054: プロファイラの GUI 描画パスおよび詳細 DSP ステージへの拡張

Status: accepted-pending

## 文脈

voxid は OBS などの配信ソフトウェアと共存する環境を前提としており、配信中の CPU 使用率を低く抑える必要がある。しかし、実機環境では voxid の CPU 使用率が約 20% に達しており、Audio スレッドの DSP 処理と `voxid-gui` の GPUI 描画処理のどちらが支配的なボトルネックになっているかを切り分けられていない。

現状の組み込みプロファイラ（[ADR 0017](0017-embedded-profiler-and-telemetry.md)）は、Audio スレッドのブロック処理大枠とグラフノード単位の 16 スパンのみを計測している。そのため、`ParametricEqProcessor` や `NoiseSuppressor`、音声変換の YIN/STFT 処理、サイドチェインダッキングといった個別 DSP ステージの内訳と、`voxid-gui` のフレーム描画および波形タイマー処理の負荷を `voxid perf report` で同時に観測できない。

したがって本 ADR では、既存のゼロアロケーション・非ブロッキングなスパン計測基盤を維持したまま、GUI 描画パス 6 スパンと詳細 DSP ステージ 5 スパンを追加し、`voxid perf report` で Audio と GUI のホットスポットおよびフレーム・ブロック当たりの呼び出し回数を同時に出力できるようにする。

## 調査した事項

`.worktrees/adr-proposals` のコードベースを調査し、プロファイラ基盤と GUI・DSP 実装について以下の事実を確認した。

- [crates/voxid/src/profiler/span.rs](../../crates/voxid/src/profiler/span.rs#L13-L37) は `MAX_SPANS = 256` の固定長テーブルを持ち、`SPAN_ENGINE_PROCESS_BLOCK`（`SpanId(1)`）から `SPAN_COMPILED_NODE_CONVERSION`（`SpanId(16)`）までの 16 個の組み込みスパンを定義している。
- [crates/voxid/src/profiler/span.rs](../../crates/voxid/src/profiler/span.rs#L70-L125) の `init_span_table` は `const fn` で `SPAN_TABLE` を静的初期化しており、未登録スロット（17 番目以降）は `SLOT_EMPTY` になっている。
- [crates/voxid/src/profiler/span.rs](../../crates/voxid/src/profiler/span.rs#L285-L337) の `StaticSampleRing`（`GLOBAL_SAMPLE_RING`）は、`head` と `tail` のアトミック操作で待機なしにサンプルを積むが、`push` が単一プロデューサ（Audio スレッド）を前提として `tail` を非 CAS で更新している。
- [crates/voxid/src/profiler/span.rs](../../crates/voxid/src/profiler/span.rs#L405-L493) の `enter_span` と `ProfileScopeGuard::drop` は、スレッドローカルな固定長配列 `CALL_STACK`（`MAX_CALL_DEPTH = 32`）を用いてヒープ割り当てを行わずに `duration_ns` と `self_ns` を計測する。
- [crates/voxid/src/profiler/mod.rs](../../crates/voxid/src/profiler/mod.rs#L35-L40) の `ThreadKind` には `AudioRealtime`、`Control`、`Ui`、`Other` が定義されており、[crates/voxid/src/profiler/alloc.rs](../../crates/voxid/src/profiler/alloc.rs#L23) と [alloc.rs](../../crates/voxid/src/profiler/alloc.rs#L119-L120) の `set_thread_kind` でスレッド種別を設定できる。
- [crates/voxid/src/profiler/mod.rs](../../crates/voxid/src/profiler/mod.rs#L56-L120) は `SpanStats`、`ProfilerReport`、および `profiling` feature 無効時に no-op へ展開される `profile_scope!` マクロを提供している。
- [crates/voxid/src/profiler/report.rs](../../crates/voxid/src/profiler/report.rs#L252-L384) の `ProfilerAggregator::report` と `ProfilerReport::to_text_table` は、`self_ns` 降順でホットスポットを出力するが、Audio ブロック数または GUI フレーム数当たりの呼び出し回数や全体の時間割合は集計・出力していない。
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1463-L1525) では `Equalizer`、`VoiceConversion`、`NoiseSuppressor` がすべて `SPAN_COMPILED_NODE_CONVERSION` を共有しており、[compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1211-L1215) の `compute_ducking_gains` 呼び出しにはスパンが設定されていない。
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L392-L420) の `VoiceConversionProcessor::process_hop` は YIN 基本周波数推定と STFT 位相ボコーダ処理を実行するが、専用の計測スパンを持たない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L810-L845) の `tick_waveform`、[app.rs](../../crates/voxid-gui/src/app.rs#L5878) の `render_waveform_track`、[app.rs](../../crates/voxid-gui/src/app.rs#L6337) の `render_eq_panel`、[app.rs](../../crates/voxid-gui/src/app.rs#L7150-L7185) の `VoxidApp::render`、および [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L395) の `render_node_editor` には `profile_scope!` が接続されていない。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L499-L665) はアプリ内埋め込み IPC サーバーとして `IpcRequest::ProfilerReport` を処理し、`AudioEngineRuntime::profiler_report` の結果を返す。そのため、[crates/voxid-cli/src/perf_cmd.rs](../../crates/voxid-cli/src/perf_cmd.rs#L181-L204) の `voxid perf report` は稼働中の `voxid-gui` プロセスから直接レポートを取得できる。
- なお、`BgmDeck` および `render_bgm_se_deck` は [ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) で提案中の機能であり、現時点のコードベースには未実装である。

## 実装すること

### 1. スパン定義と `SPAN_ID_COUNT` の拡張

[crates/voxid/src/profiler/span.rs](../../crates/voxid/src/profiler/span.rs) に、GUI 描画パス用 6 スパンと詳細 DSP ステージ用 5 スパンの計 11 スパンを `SpanId(17)` から `SpanId(27)` として追加し、組み込みスパン総数を表す `pub const SPAN_ID_COUNT: usize = 28;`（`SpanId(0)` 予約 + `1..=27`）を定義する。すべての新規スパンは `init_span_table` 内で `SpanSlot::builtin` によりコンパイル時に静的登録し、実行時のヒープ割り当てを発生させない。

| SpanId | 定数名 | 名前 | カテゴリ |
| --- | --- | --- | --- |
| `SpanId(17)` | `SPAN_GUI_RENDER_FRAME` | `VoxidApp::render` | `gui` |
| `SpanId(18)` | `SPAN_GUI_TICK_WAVEFORM` | `VoxidApp::tick_waveform` | `gui` |
| `SpanId(19)` | `SPAN_GUI_RENDER_NODE_EDITOR` | `VoxidApp::render_node_editor` | `gui` |
| `SpanId(20)` | `SPAN_GUI_RENDER_WAVEFORM` | `VoxidApp::render_waveform_track` | `gui` |
| `SpanId(21)` | `SPAN_GUI_RENDER_EQ_PANEL` | `VoxidApp::render_eq_panel` | `gui` |
| `SpanId(22)` | `SPAN_GUI_RENDER_BGM_SE_DECK` | `VoxidApp::render_bgm_se_deck` | `gui` |
| `SpanId(23)` | `SPAN_DSP_PARAMETRIC_EQ` | `DSP::ParametricEq` | `dsp` |
| `SpanId(24)` | `SPAN_DSP_NOISE_SUPPRESSOR` | `DSP::NoiseSuppressor` | `dsp` |
| `SpanId(25)` | `SPAN_DSP_DUCKING` | `DSP::SidechainDucking` | `dsp` |
| `SpanId(26)` | `SPAN_DSP_VOICE_CONVERSION_STFT` | `DSP::VoiceConversionStft` | `dsp` |
| `SpanId(27)` | `SPAN_DSP_BGM_SE_DECK` | `DSP::BgmSeDeck` | `dsp` |

### 2. GUI スレッドと Audio スレッドの非ブロッキング・ゼロロック集約

Audio リアルタイムスレッドと GUI スレッドが同一プロセス内で同時に `profile_scope!` を呼んでもデータ競合が起きないようにするため、GUI スレッド側のサンプル収集は Audio スレッドの SPSC リングと干渉しない独立したロックフリー経路で行う。具体的には、`StaticSampleRing` とは別に UI スレッド専用の固定長 SPSC リング（`UI_SAMPLE_RING`）を設けるか、`ThreadKind::Ui` のスレッドが自分の固定長リングへ書き込み、`ProfilerAggregator` が `drain_global_samples` の中で Audio 用リングと UI 用リングの双方を順番にドレインする。

`voxid-gui` の起動時および UI スレッド初期化時に `set_thread_kind(ThreadKind::Ui)` を設定し、Audio スレッドの `AUDIO_THREAD_ALLOC_COUNT` 計測に影響を与えずに UI スレッドのサンプルを `ThreadKind::Ui` として識別できるようにする。UI 側リングが満杯になった場合は既存と同様にサンプルを破棄して `DROPPED_SAMPLES` を加算し、描画スレッドおよび Audio スレッドを一切ブロックしない。

### 3. GUI 描画パスと詳細 DSP への `profile_scope!` 接続

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp::render`（`SPAN_GUI_RENDER_FRAME`）、`tick_waveform`（`SPAN_GUI_TICK_WAVEFORM`）、`render_waveform_track`（`SPAN_GUI_RENDER_WAVEFORM`）、`render_eq_panel`（`SPAN_GUI_RENDER_EQ_PANEL`）、および [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `render_node_editor`（`SPAN_GUI_RENDER_NODE_EDITOR`）の先頭に `profile_scope!` を配置する。`render_bgm_se_deck`（`SPAN_GUI_RENDER_BGM_SE_DECK`）は [ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) の実装時に同様に接続する。

DSP 側では、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `GraphNodeKind::Equalizer` に `SPAN_DSP_PARAMETRIC_EQ`、`GraphNodeKind::NoiseSuppressor` に `SPAN_DSP_NOISE_SUPPRESSOR`、`compute_ducking_gains` 周辺に `SPAN_DSP_DUCKING` を接続する。さらに [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs) の `VoiceConversionProcessor::process_hop` に `SPAN_DSP_VOICE_CONVERSION_STFT` を接続し、`BgmDeck` の処理関数には [ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) 実装時に `SPAN_DSP_BGM_SE_DECK` を接続する。

### 4. `voxid perf report` の Audio/GUI 同時出力拡張

[crates/voxid/src/profiler/report.rs](../../crates/voxid/src/profiler/report.rs) の `ProfilerAggregator` と `ProfilerReport` を拡張し、全ホットスポットランキングにおいて Audio スパンと GUI スパンを同時に集計・出力する。テキスト表および JSON 出力では、従来の `Calls`、`Self(ns)`、`Total(ns)`、`p95(ns)`、`p99(ns)` に加えて、対象領域内の時間占有率（`Share(%)`）と、GUI フレーム（`SPAN_GUI_RENDER_FRAME` の呼び出し回数）または Audio ブロック（`total_blocks`）当たりの平均呼び出し回数（`Calls/Unit`）を算出して表示する。

## 実装しないこと

- 外部プロファイラ（Tracy や `tracing-tracy` 等）への依存追加（既存のゼロアロケーション基盤のみで完結させる）。
- 動的文字列をスパン名に割り当てる任意のラベル計測（`&'static str` 固定メタデータと `SpanId` テーブル方式を維持する）。
- `voxid perf bench` のオフラインベンチマークに GPUI ウィンドウ描画を組み込むこと（GUI スパンは実働中の `voxid-gui` に対する `voxid perf report` で計測する）。

## 型とデータ構造

`crates/voxid/src/profiler/span.rs` に組み込みスパン数定数と新規 `SpanId` 定数を追加し、`crates/voxid/src/profiler/mod.rs` の `ProfilerReport` に GUI フレーム総数を保持するフィールドを追加する。

```rust
// crates/voxid/src/profiler/span.rs
pub const SPAN_ID_COUNT: usize = 28;

pub const SPAN_GUI_RENDER_FRAME: SpanId = SpanId(17);
pub const SPAN_GUI_TICK_WAVEFORM: SpanId = SpanId(18);
pub const SPAN_GUI_RENDER_NODE_EDITOR: SpanId = SpanId(19);
pub const SPAN_GUI_RENDER_WAVEFORM: SpanId = SpanId(20);
pub const SPAN_GUI_RENDER_EQ_PANEL: SpanId = SpanId(21);
pub const SPAN_GUI_RENDER_BGM_SE_DECK: SpanId = SpanId(22);

pub const SPAN_DSP_PARAMETRIC_EQ: SpanId = SpanId(23);
pub const SPAN_DSP_NOISE_SUPPRESSOR: SpanId = SpanId(24);
pub const SPAN_DSP_DUCKING: SpanId = SpanId(25);
pub const SPAN_DSP_VOICE_CONVERSION_STFT: SpanId = SpanId(26);
pub const SPAN_DSP_BGM_SE_DECK: SpanId = SpanId(27);

// crates/voxid/src/profiler/mod.rs
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilerReport {
    pub enabled: bool,
    pub dropped_samples: u64,
    pub memory: MemorySnapshot,
    pub block_histogram: BlockTimeHistogram,
    #[serde(default)]
    pub gui_frame_count: u64,
    pub hotspots: Vec<SpanStats>,
    #[serde(default)]
    pub rt_schedule: Option<RtScheduleOutcome>,
}
```

## CLI の呼び出しとヘルプ

`voxid perf report` の CLI 構文とオプション（`--format`、`--top`、`--out`、`--snapshot`、`--snapshot-dir`）は変更しない。テキスト出力テーブルに `Calls/Unit` 列と `Share(%)` 列を追加し、Audio と GUI のホットスポットを単一のランキングまたはカテゴリ別に同時出力する。

```text
$ voxid perf report --top 20
Profiler: enabled=true, dropped_samples=0
...
Blocks: total=3750, budget=2666667 ns, p99_upper=524288 ns, overruns=0
GuiFrames: total=600
Span                             Category        Calls  Calls/Unit   Share(%)     Self(ns)    Total(ns)    p95(ns)    p99(ns)   Allocs
VoxidApp::render                 gui               600        1.00      62.4%    180000000    240000000     420000     510000        0
DSP::VoiceConversionStft         dsp              1875        0.50      18.1%     52000000     52000000      32000      41000        0
```

## 不変条件

- `I1`: `profiling` feature 有効時・無効時を問わず、Audio リアルタイムスレッドおよび GUI スレッドの `enter_span` / `ProfileScopeGuard::drop` はヒープ割り当て・解放を 0 回行い、ロックによる待機を一切行わない。
- `I2`: `SPAN_TABLE` に登録された組み込みスパン（`SpanId(1)` 〜 `SpanId(SPAN_ID_COUNT - 1)`）はすべて `lookup_span` で `Some(SpanMeta)` を返し、Audio スレッドと GUI スレッドが同時にスパンを記録してもサンプル破損やデータ競合を起こさず `ProfilerReport` に Audio・GUI 双方の集計結果が含まれる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `profiling` 無効で Audio / GUI スパンを実行 | 割り当て 0 回、オーバーヘッドなし | `I1` |
| `profiling` 有効で Audio スレッドと GUI スレッドから並行して `enter_span` を連続実行 | Audio 側ヒープ割り当て 0 回、データ競合なし、双方の `SpanStats` を取得 | `I1, I2` |
| `id` が `1..SPAN_ID_COUNT` の各 `SpanId` に対して `lookup_span(id)` を呼び出し | 全 27 スパンが `Some(SpanMeta)`（重複なし）を返す | `I2` |
| `id` が `SpanId(0)` または `SpanId(MAX_SPANS as u16)` で `lookup_span(id)` を呼び出し | パニックせず `None` を返す | `I2` |
| GUI/Audio サンプルリングが満杯の状態で `enter_span` を実行 | ブロックせず `DROPPED_SAMPLES` が増加する | `I1` |

## 受けいれ条件

- `A1`: `crates/voxid/src/profiler/span.rs` に 11 個の新規スパン定数と `SPAN_ID_COUNT = 28` が定義され、`lookup_span` が全 27 組み込みスパンのメタデータを返す。
- `A2`: `crates/voxid-gui` の描画パスと `crates/voxid` の詳細 DSP ステージに `profile_scope!` が接続され、`CountingAllocator` 下で Audio スレッドおよびスパン計測のヒープ割り当て・解放が 0 回である。
- `A3`: `voxid perf report --format text` および `--format json` が Audio スパンと GUI スパンの双方のホットスポット、時間割合、および単位当たり呼び出し回数を同時出力する。

## テスト設計

1. `adr0054_i2_builtin_span_table_covers_gui_and_dsp_spans`: `1..SPAN_ID_COUNT` のすべての `SpanId` について `lookup_span` が `Some` を返し、名前とカテゴリの重複がないことを検証する。
2. `adr0054_i1_i2_concurrent_audio_and_gui_spans_zero_alloc_and_lock_free`: `CountingAllocator` 有効下で、Audio スレッド（`ThreadKind::AudioRealtime`）と GUI スレッド（`ThreadKind::Ui`）から同時に `profile_scope!` を数千回実行し、Audio スレッド割り当てが 0 回であることと、`ProfilerAggregator::report` に Audio・GUI 双方のスパンが集計されることを検証する。
3. `adr0054_a3_report_includes_audio_gui_hotspots_and_calls_per_unit`: Audio スパンと GUI スパンのサンプルを投入した `ProfilerAggregator` から `to_text_table` と `to_json_string` を生成し、双方のカテゴリ、時間割合、および `Calls/Unit` が正しく出力されることを検証する。

## トレードオフ

GUI 専用の固定長リングを追加すると静的メモリ消費が約 200 KB（`4096 * sizeof(SpanSample)`）増えるが、Audio スレッドの SPSC 経路と完全に分離できるため、CAS 競合や Audio スレッドでのサンプル欠落リスクをゼロに抑えられる。また、`BgmDeck` と `render_bgm_se_deck` は [ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) で未実装であるため、スパン ID の予約と登録だけを先行させ、呼び出し箇所への `profile_scope!` 接続は [ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) の実装時に行う。

## 参考文献

- [ADR 0017: 組み込みプロファイラとテレメトリ基盤](0017-embedded-profiler-and-telemetry.md)
- [ADR 0041: BGM デッキ・SE キュー・Stream Deck 連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
