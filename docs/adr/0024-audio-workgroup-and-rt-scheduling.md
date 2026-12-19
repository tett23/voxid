# ADR 0024: AudioWorkgroup とリアルタイムスレッド優先度制御によるスケジューリングジッタ抑制

Status: superseded-pending [{"part":"Windows MMCSS および Linux RTKit 制御と CI 自動受けいれ条件","by":["docs/adr/0184-windows-linux-rt-scheduling-and-ci-acceptance.md"],"kind":"supplement"}]

## 文脈

[ADR 0022](0022-callback-driven-low-latency-audio-io.md) により、音声入出力の主経路はハードウェアコールバック直接駆動へ移行し、`64` フレームや `128` フレームといった低バッファ長での運用が可能になる。
48 kHz 環境で `64` フレーム駆動を行う場合、1 ブロックあたりの時間予算は `1.333 ms` に縮まるため、OS スケジューラの割り当て遅延（スケジューリングジッタ）が数ミリ秒発生しただけで音切れ（xrun）に直結する。

しかし、現在の `voxid` のネイティブ音声スレッドおよび補助入出力スレッドは通常の優先度で動作しており、OS に対してリアルタイム実行ドメインや周期制約を伝えていない。
macOS の Apple Silicon 環境では通常スレッドが高効率コア（E コア）へ配置されて遅延スパイクを招きやすく、Linux 環境でも非特権プロセスが通常スケジューラ（`SCHED_OTHER`）のままだと他プロセスの負荷に影響される。

したがって本 ADR では、macOS の `AudioWorkgroup`（`kAudioDevicePropertyIOThreadOSWorkgroup`）および `THREAD_TIME_CONSTRAINT_POLICY`、ならびに Linux PipeWire クライアントスレッドのリアルタイム優先度制御を、テスト可能で安全なフォールバックを備えた共通抽象として設計する。

## 調査した事項

現在の `.worktrees/adr-proposals` ワークツリーにおける調査資料、既存 ADR、およびソースコードを確認し、以下の事実を把握した。

- [voxid のオーディオ遅延削減方法に関する調査](../../docs/research/2026-12-17-latency-reduction.md) の施策 3 では、通常スレッドでの実行による数ミリ秒から十数ミリ秒のスケジューリングジッタを抑制するため、macOS の `kAudioDevicePropertyIOThreadOSWorkgroup` 参加、`THREAD_TIME_CONSTRAINT_POLICY` 適用、および [ADR 0017](0017-embedded-profiler-and-telemetry.md) の 32 バケットブロック時間ヒストグラムによる `p99` 監視が提案されている。
- [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) には CoreAudio `AUHAL` の基本定義があるが、`kAudioDevicePropertyIOThreadOSWorkgroup`（`os_workgroup_t` / `os_workgroup_join` / `os_workgroup_leave`）および Mach の `thread_policy_set` 呼び出しはまだ実装されていない。
- [crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs) の `PipeWireBackend` は `MemoryAudioBackend` を内包するスタブ実装であり、実 PipeWire スレッドへのリアルタイム優先度付与機構はまだ存在しない。
- [crates/voxid/src/lib.rs](../../crates/voxid/src/lib.rs) は `wasm32-unknown-unknown` および `wasm32-wasip2` でのビルドを要求しており、OS 固有のスレッドスケジューリング API は `cfg` で分離する必要がある。
- [crates/voxid/src/profiler/mod.rs](../../crates/voxid/src/profiler/mod.rs) および [crates/voxid/src/profiler/report.rs](../../crates/voxid/src/profiler/report.rs) には 32 バケットの対数ヒストグラム `BlockTimeHistogram` が実装されており、各バケット `b` は `leading_zeros` に基づいて 2 の累乗ナノ秒区間を集計し、`budget_ns` 超過時に `overrun_count` を加算する。

プラットフォームのリアルタイムスケジューリング仕様について、一次資料から以下の事項を確認した。

macOS CoreAudio では、出力または入力デバイスの `AudioObjectGetPropertyData` で `kAudioDevicePropertyIOThreadOSWorkgroup` から `os_workgroup_t` を取得できる。
補助オーディオスレッドや入力処理スレッドが `os_workgroup_join` でこのワークグループへ参加し、終了時に `os_workgroup_leave` で離脱すると、OS スケジューラがハードウェア I/O スレッドと同一の実行ドメインでスレッドを優先スケジュールする。
また、ワークグループを取得できない場合やタイマー駆動フォールバック時には、Mach カーネルの `thread_policy_set` に `THREAD_TIME_CONSTRAINT_POLICY`（周期、計算時間、制約時間、プリエンプト可否）を設定してリアルタイム優先度を与えることができる。

Linux 環境では、非特権プロセスが `SCHED_FIFO` を直接設定しようとすると `EPERM` で失敗することが多い。
そのため、PipeWire や D-Bus の `RTKit`（`org.freedesktop.RealtimeKit1`）経由でリアルタイム優先度を要求し、失敗時のみプロセス権限に応じた `sched_setscheduler`（`SCHED_FIFO`）または通常優先度（`SCHED_OTHER`）へフォールバックするのが標準的な手順である。

なお、macOS 実機および Linux 実機における `WorkgroupJoined` 適用前後での `p99` 処理時間と `overrun_count` の実測比較は、本 ADR 起案時点で未計測である。

## 実装すること

本 ADR では、プラットフォーム差異を吸収しつつジッタを抑制するため、次の 4 点を実装する。

### 1. AudioWorkgroup 抽象トレイトとライフサイクル設計

`crates/voxid/src/rt_schedule.rs` を新設し、OS 固有 API に依存しない `AudioWorkgroup` トレイト、設定構造体 `RtScheduleConfig`、および適用結果 `RtScheduleOutcome` を定義する。
`AudioWorkgroup` トレイトは `join(&mut self) -> Result<RtScheduleMode, RtScheduleError>` と `leave(&mut self) -> Result<(), RtScheduleError>` を持ち、参加したスレッドの終了前に必ず対になる離脱を実行する。

スレッド初期化経路から呼び出す際は、`RtWorkgroupGuard`（RAII ガード）で `AudioWorkgroup` を包む。
`RtWorkgroupGuard::enter` は `join` を試行し、OS 権限不足や非対応デバイスでエラーが返った場合でもパニックやストリーム起動失敗にはせず、記録用の `RtScheduleOutcome` にフォールバック理由を格納して `RtScheduleMode::Standard` で処理を継続する。
`RtWorkgroupGuard` が `Drop` されるときは、現在参加状態である場合に限り `leave` を 1 回だけ呼び出し、二重離脱や未離脱を防ぐ。

WASM ターゲット（`wasm32-unknown-unknown` および `wasm32-wasip2`）向けには `NoopAudioWorkgroup` を提供し、OS API を一切呼ばずに `RtScheduleMode::Standard` を返す。
自動テスト向けには呼び出し回数と失敗注入を制御できる `MockAudioWorkgroup` を提供し、実ハードウェアや OS 特権なしでライフサイクル対称性を検証できるようにする。

### 2. macOS における AudioWorkgroup 参加と Time-Constraint フォールバック

macOS 実装（`#[cfg(all(target_os = "macos", not(target_family = "wasm")))]`）は、`AudioObjectGetPropertyData` を用いてマスター出力デバイス（または指定デバイス ID）から `kAudioDevicePropertyIOThreadOSWorkgroup`（セレクタ `"oswg"`）の取得を試みる。
取得に成功した場合、スレッド開始時のコールバック外経路で `os_workgroup_join` を呼び出してトークン（`os_workgroup_join_token_opaque_t` に相当する固定長バイト配列）をスタックまたは事前確保領域に保持し、終了時に `os_workgroup_leave` を呼び出して `CFRelease` 相当の解放を行う。

`kAudioDevicePropertyIOThreadOSWorkgroup` の取得または参加が失敗した場合、および仮想専用構成で対象デバイスが存在しない場合は、代替手段として `mach_thread_self` に対し `thread_policy_set` で `THREAD_TIME_CONSTRAINT_POLICY` を適用する。
`period` は `block_frames / sample_rate_hz` に相当する Mach 絶対時間ティック数、`computation` はその 50%、`constraint` はその 85%、`preemptible` は `1` に設定する。
Mach ポリシー設定も失敗した場合は、`RtScheduleMode::Standard` へ安全にフォールバックする。

### 3. Linux における PipeWire クライアントスレッドの RT 優先度付与

Linux 実装（`#[cfg(target_os = "linux")]`）は、PipeWire クライアントスレッドおよびネイティブ音声スレッドの初期化時に次の順序でリアルタイム優先度の付与を試みる。

1. `RTKit`（D-Bus `org.freedesktop.RealtimeKit1` の `MakeThreadRealtime`）が利用可能な環境では、設定された `rt_priority`（既定 `70`、範囲 `1..=99`、または `RTKit` 上限値でクランプ）の付与を要求する。
2. `RTKit` が利用できないか拒否された場合は、`libc::pthread_setschedparam` で `SCHED_FIFO` の設定を試行する。
3. `EPERM` や D-Bus 未接続などで双方とも失敗した場合は、警告ログ用の診断情報を `RtScheduleOutcome` に記録したうえで `RtScheduleMode::Standard`（`SCHED_OTHER`）へ安全にフォールバックし、音声処理の開始自体は妨げない。

### 4. プロファイラ（voxid perf）とのジッタ監視連携

[ADR 0017](0017-embedded-profiler-and-telemetry.md) の `BlockTimeHistogram` に、32 バケットの累積度数から 99 パーセンタイルが属するバケットの上限ナノ秒値をヒープ確保なしで算出するメソッド `p99_upper_ns(&self) -> u64` を追加する。
また、`ProfilerReport` に現在のスケジューリング状態を表す `rt_schedule: Option<RtScheduleOutcome>`（後方互換のため `#[serde(default)]`）を追加する。

`voxid perf report` のテキスト出力および JSON 出力では、`BlockTimeHistogram` から算出した `p99_upper_ns`、`budget_ns`、`overrun_count`、および `rt_schedule` の適用モードを表示する。
これにより、利用者と開発者は `AudioWorkgroup` や `RTKit` が実際に有効化されているかと、`p99` 処理時間がバッファ周期予算内に収まっているかを一目で確認できる。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- 複数の独立した `os_workgroup_t` を動的に結合や再構成するマルチワークグループ間同期は実装せず、マスター出力デバイスの単一ワークグループへの参加のみを扱う。
- Linux カーネルへの `CAP_SYS_NICE` 付与や `/etc/security/limits.conf` の自動書き換えなど、システム全体の権限設定変更は行わない。
- オーディオ処理の実行中にリアルタイム優先度やワークグループを動的に切り替える機能は実装せず、設定変更時はストリーム再起動時に適用する。
- Windows（MMCSS `AvSetMmThreadCharacteristicsW`）向けの実装は対象外とする。

## 型とデータ構造

`crates/voxid/src/rt_schedule.rs` および `crates/voxid/src/profiler/mod.rs` に追加または拡張する型を以下に定義する。

```rust
/// スレッドへ適用されたリアルタイムスケジューリングの最終モード。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RtScheduleMode {
    /// macOS AudioWorkgroup (os_workgroup_join) への参加が完了した状態。
    WorkgroupJoined,
    /// macOS Mach の THREAD_TIME_CONSTRAINT_POLICY が適用された状態。
    TimeConstraint,
    /// Linux の RTKit または SCHED_FIFO によるリアルタイム優先度が適用された状態。
    RtPriority,
    /// 権限不足、非対応環境、またはテスト用の通常優先度フォールバック状態。
    #[default]
    Standard,
}

/// リアルタイムスケジューリング適用時に発生した回復可能なエラー種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RtScheduleError {
    UnsupportedPlatform,
    DeviceUnavailable,
    PermissionDenied,
    AlreadyJoined,
    OsError(i32),
}

/// スケジューリング適用パラメータ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtScheduleConfig {
    pub sample_rate_hz: u32,
    pub block_frames: u32,
    pub rt_priority: u8,
}

/// join 試行の結果とフォールバック有無を表すサマリ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct RtScheduleOutcome {
    pub mode: RtScheduleMode,
    pub fallback_reason: Option<RtScheduleError>,
}

/// プラットフォーム差異を抽象化する AudioWorkgroup トレイト。
pub trait AudioWorkgroup: Send {
    /// 現在のスレッドをワークグループまたは RT 優先度ドメインへ参加させる。
    fn join(&mut self, config: &RtScheduleConfig) -> Result<RtScheduleMode, RtScheduleError>;
    /// 現在のスレッドをワークグループまたは RT 優先度ドメインから離脱させる。
    fn leave(&mut self) -> Result<(), RtScheduleError>;
    /// 現在参加状態であるかを返す。
    fn is_joined(&self) -> bool;
}

/// 参加と離脱の対称性を保証する RAII ガード。
pub struct RtWorkgroupGuard<W: AudioWorkgroup> {
    workgroup: W,
    outcome: RtScheduleOutcome,
    active: bool,
}

impl<W: AudioWorkgroup> RtWorkgroupGuard<W> {
    /// join を試行し、失敗時は Standard へフォールバックしてガードを構築する。
    pub fn enter(mut workgroup: W, config: &RtScheduleConfig) -> Self;
    /// 適用されたモードとフォールバック理由のサマリを返す。
    pub const fn outcome(&self) -> RtScheduleOutcome;
    /// 明示的に離脱を実行する（Drop 時の二重離脱は抑止する）。
    pub fn leave(&mut self) -> Result<(), RtScheduleError>;
}
```

`BlockTimeHistogram`（[crates/voxid/src/profiler/mod.rs](../../crates/voxid/src/profiler/mod.rs)）には次のメソッドを追加し、`ProfilerReport` に `rt_schedule` フィールドを追加する。

```rust
impl BlockTimeHistogram {
    /// 32 バケットの累積度数から 99 パーセンタイルが属するバケット上限 (ns) を返す。
    /// ヒープ確保を行わず、total_blocks == 0 のときは 0 を返す。
    #[must_use]
    pub fn p99_upper_ns(&self) -> u64 {
        if self.total_blocks == 0 {
            return 0;
        }
        let target_rank = ((self.total_blocks - 1) * 99) / 100 + 1;
        let mut cumulative = 0_u64;
        for (bucket, &count) in self.buckets.iter().enumerate() {
            cumulative = cumulative.saturating_add(count);
            if cumulative >= target_rank {
                if bucket >= 31 {
                    return 1_u64 << 32;
                }
                return (1_u64 << (bucket + 1)) - 1;
            }
        }
        1_u64 << 32
    }
}
```

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `AudioWorkgroup::join` が成功して参加状態になった `RtWorkgroupGuard` は、`leave` の明示呼び出しまたは `Drop` 時に必ず 1 回だけ `AudioWorkgroup::leave` を実行し、離脱後の `is_joined()` は `false` に戻る。
- `I2`: macOS でワークグループ取得と `THREAD_TIME_CONSTRAINT_POLICY` の双方が失敗した場合、および Linux で `RTKit` と `SCHED_FIFO` の双方が権限不足や未接続で失敗した場合でも、`RtWorkgroupGuard::enter` はパニックせず `RtScheduleMode::Standard` へフォールバックし、フォールバック理由を `RtScheduleOutcome::fallback_reason` に保持する。
- `I3`: `RtWorkgroupGuard::enter` 完了後のオーディオ処理ループ内における `BlockTimeHistogram::record` および `BlockTimeHistogram::p99_upper_ns` の呼び出しは、オーディオスレッド上のヒープ確保回数および解放回数が 0 回である。
- `I4`: `wasm32-unknown-unknown` および `wasm32-wasip2` ターゲットでは `NoopAudioWorkgroup` が OS 固有システムコールを呼ばずにコンパイルおよび実行でき、`RtScheduleMode::Standard` で正常に参加および離脱を完了する。
- `I5`: `BlockTimeHistogram::p99_upper_ns` は `total_blocks == 0` のとき `0` を返し、`total_blocks > 0` のときは 32 バケットの累積度数が `((total_blocks - 1) * 99) / 100 + 1` 以上となる最初のバケット上限ナノ秒値を決定論的に返す。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `MockAudioWorkgroup` で `enter` 成功後にガードを `Drop` する | `join` が 1 回、`leave` が 1 回呼ばれ、`is_joined()` が `false` になる | I1 |
| `MockAudioWorkgroup` で `leave` を手動実行した後にガードを `Drop` する | 2 回目の `leave` は呼ばれない（対称性維持） | I1 |
| macOS 失敗注入または Linux `PermissionDenied` で `enter` する | パニックせず `mode == Standard` かつ `fallback_reason == Some(...)` になる | I2 |
| 参加済み状態でブロック処理と `BlockTimeHistogram::record` / `p99_upper_ns` を実行する | `CountingAllocator` の確保回数と解放回数が 0 回である | I3 |
| `NoopAudioWorkgroup` で `enter` と `Drop` を実行する | `mode == Standard` かつ `fallback_reason == None` で正常終了する | I4 |
| 空の `BlockTimeHistogram`（`total_blocks = 0`）で `p99_upper_ns` を呼ぶ | `0` を返す | I5 |
| `BlockTimeHistogram` に 1 件だけ記録（バケット 10 に 1 件）して `p99_upper_ns` を呼ぶ | バケット 10 の上限値 `2047` ns を返す | I5 |
| `BlockTimeHistogram` に 100 件記録（バケット 10 に 99 件、バケット 20 に 1 件）して `p99_upper_ns` を呼ぶ | 99 番目のランクが属するバケット 10 の上限 `2047` ns を返し、バケット 20 が 2 件以上ならバケット 20 の上限 `2097151` ns を返す | I5 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: `AudioWorkgroup` トレイト、`RtWorkgroupGuard`、`MockAudioWorkgroup`、および `NoopAudioWorkgroup` が実装され、`join` と `leave` の対称性、失敗時安全フォールバック、および `CountingAllocator` によるオーディオスレッド上のヒープ確保 0 回が自動テストで検証できること。
- `A2`: macOS 実装（`kAudioDevicePropertyIOThreadOSWorkgroup` の取得、参加、離脱、および `THREAD_TIME_CONSTRAINT_POLICY` フォールバック）と Linux 実装（`RTKit` と `SCHED_FIFO` 試行、および権限不足時の `Standard` フォールバック）が実装され、通常権限の CI 環境および WASM ターゲットを含む全ターゲットでビルドとテストが成功すること。
- `A3`: `BlockTimeHistogram::p99_upper_ns` と `ProfilerReport::rt_schedule` が実装され、`voxid perf report` のテキスト出力および JSON 出力に `p99` 上限時間と適用された `RtScheduleMode` が含まれること。
- `A4`: macOS 実機（例: `Steinberg UR22mkII` または `FOSTEX USB AUDIO HP-A4`）または Linux PipeWire 実機において、`buffer_frames = 64` 駆動中に `voxid perf report` を実行し、適用モードが `WorkgroupJoined`（または `RtPriority`）であること、および通常優先度時と比べて `p99` 処理時間と `overrun_count` が抑制されることを人が確認できること。

## テスト設計

不変条件 `I1` から `I5` および受けいれ条件 `A1` から `A3` は、実ハードウェアおよび OS 特権に依存しない自動テストとして実装し、次のテスト名を付ける。

- `adr0024_i1_a1_workgroup_guard_enforces_symmetric_join_and_leave`: `MockAudioWorkgroup` を用いて `RtWorkgroupGuard::enter` と `Drop`（および明示的 `leave` 後の `Drop`）で `join` と `leave` が厳密に 1 対 1 で呼ばれることを検証する。
- `adr0024_i2_a1_fallback_to_standard_on_permission_or_device_error`: `PermissionDenied` および `DeviceUnavailable` を返すモックおよびネイティブ失敗経路でパニックせず `RtScheduleMode::Standard` にフォールバックし、`fallback_reason` が記録されることを検証する。
- `adr0024_i3_a1_zero_heap_alloc_during_rt_processing_and_histogram`: `CountingAllocator` を有効にした擬似オーディオスレッド上で `AudioGraph::process_block`、`BlockTimeHistogram::record`、および `p99_upper_ns` を実行し、ヒープ確保回数と解放回数が 0 回であることを検証する。
- `adr0024_i4_a1_noop_workgroup_succeeds_for_wasm_and_headless`: `NoopAudioWorkgroup` が OS システムコールなしで `RtScheduleMode::Standard` として参加および離脱を完了することを検証する（`wasm32` ターゲットのコンパイル確認を含む）。
- `adr0024_i5_a3_histogram_p99_upper_ns_boundary_cases`: 空、1 件、100 件（99 件低バケット + 1 件高バケット、98 件低バケット + 2 件高バケット）、および最大バケットの各境界で `p99_upper_ns` の返り値と `voxid perf report` 出力を検証する。

実機に依存する受けいれ条件 `A4` は、以下の手順で人が検証する。

1. macOS 実機にオーディオインターフェースを接続し、`buffer_frames = 64` の設定で `voxid-gui` または `voxid run` を起動する。
2. 別の CPU 負荷プロセスを同時に走らせた状態で `voxid perf enable` を実行し、10 秒以上の音声処理後に `voxid perf report` を確認する。
3. レポート内の `rt_schedule.mode` が `workgroup_joined`（Linux では `rt_priority`）であり、`p99_upper_ns` が `1,333,334` ns（64 フレーム / 48 kHz の予算）以下、かつ `overrun_count` が定常状態で増加しないことを確かめる。

## トレードオフ

`AudioWorkgroup` の参加と離脱を抽象トレイトとして切り出す設計は、CoreAudio や `RTKit` の FFI 呼び出しを `voxid` 本体のオーディオグラフから分離できるため、通常権限の CI 環境や WASM 環境での決定論的なテストが容易になる。
一方で、プラットフォーム実装ごとに `join` と `leave` の FFI ラッパを維持する実装コストが生じる。

また、権限不足時にエラーで停止せず `RtScheduleMode::Standard` へフォールバックする方針は、コンテナ環境や非特権の Linux 環境でもユーザーが即座に音声入出力を開始できる利点がある。
しかし、フォールバック状態のまま低バッファ設定（`64` フレームなど）を使うとジッタによる xrun が増える可能性があるため、`voxid perf report` の `rt_schedule.mode` および `fallback_reason` で利用者が状態を判別できるようにして補う。

## 参考文献

- `[1]` Apple Inc., *Audio Workgroups* (`kAudioDevicePropertyIOThreadOSWorkgroup`, `os_workgroup_join`, `os_workgroup_leave`), Apple Developer Documentation, https://developer.apple.com/documentation/audiotoolbox/audio-workgroups
- `[2]` Apple Inc., *Mach Thread Policy Reference* (`THREAD_TIME_CONSTRAINT_POLICY`), Apple Developer Documentation, https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/KernelProgramming/scheduler/scheduler.html
- `[3]` PipeWire Project, *PipeWire Documentation — Performance & Latency* / *RTKit*, https://docs.pipewire.org/page_performance.html
- [voxid のオーディオ遅延削減方法に関する調査](../../docs/research/2026-12-17-latency-reduction.md)
- [ADR 0017: 組み込みプロファイラおよびテレメトリ基盤の設計](0017-embedded-profiler-and-telemetry.md)
- [ADR 0022: ハードウェアコールバック直接駆動とリアルタイムスケジューリングによる低遅延オーディオ I/O](0022-callback-driven-low-latency-audio-io.md)
