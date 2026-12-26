# ADR 0184: Windows MMCSS および Linux RTKit のリアルタイム優先度制御と CI 自動受けいれ検査

Status: superseded-pending {"changes":[{"part":"デーモン所有 Linux タイマースレッドの RTKit 接続と RLIMIT_RTTIME 調整","by":["docs/adr/0268-linux-rtkit-system-bus.md"],"kind":"replace"}],"depends":["docs/adr/0024-audio-workgroup-and-rt-scheduling.md","docs/adr/0107-sync-virtual-devices-linux-and-windows-ci.md","docs/adr/0173-daemon-realtime-audio-io-startup.md"]}

## 文脈

[ADR 0024](0024-audio-workgroup-and-rt-scheduling.md) は、音声スレッドのスケジューリングジッタを抑制するための共通抽象 `AudioWorkgroup` トレイト、`RtWorkgroupGuard` RAII ガード、および `BlockTimeHistogram::p99_upper_ns` との連携を導入した。
しかし、現行リポジトリ（`main` `4c98283`）では macOS 向けの `MacOsAudioWorkgroup` のみが完全実装されており、Linux 向けの `LinuxAudioWorkgroup` は `SCHED_FIFO` の直接試行にとどまり、Windows 向けの MMCSS 実装は対象外として未実装のまま残っている。

加えて、[ADR 0024](0024-audio-workgroup-and-rt-scheduling.md) のステータスは `accepted-pending` であり、実機確認に依存する受けいれ条件 `A4` が残っている。
本 ADR の CI 自動受けいれ検査（`A3`、`A4`）は、`ADR 0024` の `A4`（macOS 実機または Linux PipeWire 実機での低バッファ実測による人手確認）を代替・消化するものではなく、それとは別枠の自動検証として追加する。
本 ADR の実装完了後も、`ADR 0024` の `A4` は引き続き実機確認待ちとして残る。
そのため、Windows と Linux のネイティブ実装を追加すると同時に、既存の GitHub Actions ワークフロー（`windows-latest` の `windows-test` および `ubuntu-latest` の `build-and-test`）上で自動的にライフサイクル、フォールバック、およびプロファイラ連携を検証できる受けいれ条件を整備する。

したがって本 ADR では、Windows の MMCSS（`avrt.dll`）、Linux の `RTKit` 段階的エスカレーションと `voxid-pipewire` 接続点、および `windows-latest` と `ubuntu-latest` の CI 自動受けいれ検査を定義する。
なお、既存の [ADR 0024](0024-audio-workgroup-and-rt-scheduling.md) の本文は変更せず、本 ADR はその補足として位置付ける。
[ADR 0024](0024-audio-workgroup-and-rt-scheduling.md) は現在 `accepted-pending` であるため、本 ADR を採択して関連付ける際は、`adr-guard` の状態遷移規則に従いステータス行のみを `Status: superseded-pending {"changes":[{"part":"Windows MMCSS・Linux RTKit 段階制御・CI 自動受けいれ検査","by":["docs/adr/0184-windows-linux-rt-scheduling-and-ci-acceptance.md"],"kind":"supplement"}]}` へ更新する（本提案段階では変更しない）。

## 調査した事項

現行リポジトリ（`main` `4c98283`）のソースコード、マニフェスト、および CI 設定を確認し、以下の事実を把握した。

- **既存の `rt_workgroup` モジュール**: [crates/voxid/src/lib.rs](../../crates/voxid/src/lib.rs)（33 行目）は `pub mod rt_workgroup;` を無条件に公開している。
  [crates/voxid/src/rt_workgroup.rs](../../crates/voxid/src/rt_workgroup.rs)（18〜157 行目）は、`RtScheduleMode`（`WorkgroupJoined`、`TimeConstraint`、`RtPriority`、`Standard`）、`RtScheduleError`、`RtScheduleConfig`、`RtScheduleOutcome`、`AudioWorkgroup`、`RtWorkgroupGuard` を定義している。
  macOS 実装 `MacOsAudioWorkgroup`（292〜576 行目）は、`#[link(name = "CoreAudio", kind = "framework")]` および `#[link(name = "CoreFoundation", kind = "framework")]` による最小限の直接 FFI を用い、外部の Apple バインディングクレートには依存していない。
  Linux 実装 `LinuxAudioWorkgroup`（578〜670 行目）は、`libc::pthread_getschedparam` と `libc::pthread_setschedparam(..., libc::SCHED_FIFO, ...)` のみを試行し、`RTKit` 呼び出しおよび `RLIMIT_RTTIME` の確認は未実装である。
  Windows 向けの `AudioWorkgroup` 実装は存在しない。

- **I/O スレッドでのガード利用箇所**: [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)（1323〜1403 行目）の `run_timer_loop` は、`target_os = "macos"` で `MacOsAudioWorkgroup::new(None)`、`target_os = "linux"` で `LinuxAudioWorkgroup::new()`、それ以外のターゲット（Windows を含む）で `NoopAudioWorkgroup::new()` を `RtWorkgroupGuard::enter` へ渡している。
  [crates/voxid-cli/src/perf_cmd.rs](../../crates/voxid-cli/src/perf_cmd.rs)（250〜258 行目）は `NoopAudioWorkgroup::new()` を用いて `agg.set_rt_schedule(Some(_rt_guard.outcome()))` を呼んでいる。
  [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)（1199〜1244 行目）の Windows 版 `run_daemon` は [ADR 0173](0173-daemon-realtime-audio-io-startup.md) で対象外とされた構成であり、`WindowsVirtualAudioBackend` を接続している。

- **依存クレートの現状**: [crates/voxid/Cargo.toml](../../crates/voxid/Cargo.toml)（20〜28 行目）の直接依存は `serde`、`serde_json`（optional）、`toml`、`symphonia`、`flacenc`、および `[target.'cfg(unix)'.dependencies]` の `libc = "0.2"` のみであり、`windows-sys` と `zbus` のいずれも含まない。
  一方で [Cargo.lock](../../Cargo.lock) には、`anstyle-wincon`、`ctrlc`、`dirs-sys`、`mio`、`muda`、`notify`、`polling`、`rustix`、`zbus` などの推移依存として `windows-sys` の 2 バージョン（`0.61.2` が 6609〜6616 行目、`0.101.0` が 6618〜6624 行目）が含まれている。
  同様に `zbus` の 2 バージョン（`5.19.0` が 6853〜6886 行目、`6.6.0` が 6888 行目以降）も `ashpd`、`ksni`、`notify-rust` などの推移依存として含まれている。

- **`voxid-pipewire` の現状**: [crates/voxid-pipewire/Cargo.toml](../../crates/voxid-pipewire/Cargo.toml)（9〜13 行目）は `target_os = "linux"` でのみ `voxid` に依存している。
  [crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs)（40〜46 行目、54〜123 行目）の `voxid_pipewire::linux::PipeWireBackend`（`pub mod linux` 内）は `MemoryAudioBackend` 上のスタブ実装であり、実 PipeWire デーモン登録および `RTKit` 接続はまだ行われていない。

- **プロファイラ連携の現状**: [crates/voxid/src/profiler/mod.rs](../../crates/voxid/src/profiler/mod.rs)（11 行目、107 行目）は `ProfilerReport::rt_schedule: Option<RtScheduleOutcome>` を保持している。
  [crates/voxid/src/profiler/report.rs](../../crates/voxid/src/profiler/report.rs)（351〜365 行目、451〜478 行目）は、`rt.mode.as_str()` と `rt.fallback_reason` をテキスト出力および JSON 出力へ書き出している。
  そのため、`RtScheduleMode` の既存バリアントを再利用すれば、`ProfilerReport` の JSON 形式と既存パーサーの互換性を保てる。

- **CI ワークフローの現状**: [.github/workflows/ci.yml](../../.github/workflows/ci.yml) の `build-and-test` ジョブ（76〜111 行目）は `ubuntu-latest` 上でヘッドレスの `pipewire` と `pipewire-pulse` を起動した後に `cargo test --workspace --exclude voxid-gui` を実行する。
  `windows-test` ジョブ（204〜222 行目）は `windows-latest` 上で `cargo check -p voxid -p voxid-cli`、`cargo check -p voxid-gui --features system-tray`、および `cargo test -p voxid -p voxid-cli` を実行する。
  `test-gui` ジョブ（113〜150 行目）は `ubuntu-latest` 上で `cargo test -p voxid-gui -- --test-threads=1` を実行し、`wasi-test` ジョブ（180〜202 行目）は `wasm32-wasip2` 上で `cargo test -p voxid --target wasm32-wasip2` を実行する。

- **未確認事項**: GitHub Actions の `windows-latest` ランナー上で `AvSetMmThreadCharacteristicsW("Pro Audio", ...)` が成功するか、あるいは権限やサービス状態により失敗して `Standard` へフォールバックするかは未確認である。
  同様に、`ubuntu-latest` の `build-and-test` コンテナ環境で `rtkit-daemon` がシステム D-Bus 上に起動しているか、および `SCHED_FIFO` が許可されるかは未確認である。
  Windows 実機および Linux 実機における `p99_upper_ns` と `overrun_count` の実測改善幅も未確認である。

## 実装すること

本 ADR では、Windows MMCSS 統合、Linux `RTKit` 段階制御と `voxid-pipewire` 接続点、および CI 自動受けいれ検査の 3 点を実装する。

### 1. Windows MMCSS 統合と最小 FFI の選定

Windows 実装（`#[cfg(all(target_os = "windows", not(target_family = "wasm")))]`）では、`crates/voxid/src/rt_workgroup.rs` に `WindowsAudioWorkgroup` を追加する。
`windows-sys` を `crates/voxid/Cargo.toml` へ追加する案と、`avrt.dll` および `kernel32.dll` への最小限の直接 FFI を書く案を比較した結果を次の表に示す。

| 比較項目 | `windows-sys` 直接依存 | 最小限の直接 FFI（`avrt` と `kernel32`） |
| --- | --- | --- |
| `crates/voxid/Cargo.toml` の変更 | Windows 向け依存と機能フラグの追加が必要 | 変更なし |
| `Cargo.lock` への影響 | `0.61.2` と `0.101.0` のどちらに揃えるかの選定と保守が必要 | 変更なし |
| ビルド時間と依存解決 | `Win32_System_Threading` と `Win32_Media_Audio` 機能展開が増える | 増えない |
| 必要なシンボル数 | 4 関数のみ（過剰な API 面） | 4 関数のみ（`AvSetMmThreadCharacteristicsW`、`AvRevertMmThreadCharacteristics`、`AvSetMmThreadPriority`、`GetLastError`） |
| 既存コードとの一貫性 | `voxid` に前例なし | 同ファイルの `MacOsAudioWorkgroup`（355〜383 行目）と同じ最小直接 FFI 方針 |

この比較に基づき、本 ADR では最小限の直接 FFI（`#[link(name = "avrt")]` および `#[link(name = "kernel32")]`）を採用する。
将来の別 ADR で WASAPI などの広範な Win32 API を `voxid` に導入する場合にのみ、`windows-sys` への移行を再検討する。

`WindowsAudioWorkgroup::join` は、すでに登録済みなら `Err(RtScheduleError::AlreadyJoined)` を返す。
未登録であれば、FFI 呼び出しを差し替え可能にする `MmcssApi` トレイト（本番用の `Win32MmcssApi` とテスト用の `MockMmcssApi`）を通じて、UTF-16 ヌル終端文字列 `"Pro Audio\0"` と初期値 `task_index: u32 = 0` を用いて `AvSetMmThreadCharacteristicsW` を呼び出す。
`WindowsAudioWorkgroup::new()` は `Self::with_api(Box::new(Win32MmcssApi))` を呼び、`MockMmcssApi` を注入する単体テストおよび統合テストは `WindowsAudioWorkgroup::with_api` を使う。
戻り値がヌルハンドルであった場合は、`GetLastError()` の値を取り出し、`ERROR_ACCESS_DENIED`（`5`）なら `RtScheduleError::PermissionDenied`、それ以外なら `RtScheduleError::OsError(code as i32)` を返す（各フィールドは初期値のまま変更しない）。
登録に成功した場合は、任意ステップとして `AvSetMmThreadPriority(handle, AVRT_PRIORITY_HIGH)` を試行するが、この優先度微調整呼び出しの失敗は MMCSS 登録の取り消し理由にせず、登録ハンドルを保持したまま `Ok(RtScheduleMode::RtPriority)` を返す。

`WindowsAudioWorkgroup::leave` は、未登録状態なら何もせず `Ok(())` を返す。
登録状態ならハンドルを先に `ptr::null_mut()`、`task_index` を `0`、`priority_adjusted` を `false` へ退避・リセットしたうえで `AvRevertMmThreadCharacteristics(handle)` を 1 回だけ呼び出し、戻り値が `0` であれば `GetLastError()` を `RtScheduleError::OsError(code as i32)` として返す。
`Drop` 実装は、ハンドルが非ヌルである場合のみ `leave()` を呼ぶ。

また、`crates/voxid/src/io.rs` の `run_timer_loop`（1386〜1392 行目）にある既存の `#[cfg(not(any(target_os = "macos", target_os = "linux")))]` を `#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]` へ変更したうえで、新たに `#[cfg(target_os = "windows")]` 分岐を追加し、`NoopAudioWorkgroup` の代わりに `WindowsAudioWorkgroup::new()` を `RtWorkgroupGuard::enter` へ渡す。
あわせて、`crates/voxid/src/rt_workgroup.rs`（23 行目）の `RtScheduleMode::RtPriority` の doc コメントを Windows MMCSS、Linux `RTKit`、および `SCHED_FIFO` のいずれも含む記述へ更新する。

### 2. Linux の RTKit 段階的優先度制御と PipeWire 接続点

`crates/voxid/src/rt_workgroup.rs` の `linux` モジュールに、D-Bus 通信、`RLIMIT_RTTIME` 取得・ソフトリミット設定、および `nice` 値の取得・復帰を差し替え可能にする同期トレイト `RtKitClient` と、テスト用の `MockRtKitClient` を追加する。
さらに、`AudioWorkgroup` トレイトへ既定実装 `fn fallback_reason(&self) -> Option<RtScheduleError> { None }` を追加し、`RtWorkgroupGuard::enter` は `workgroup.join(config)` が `Ok(mode)` を返したときに `outcome = RtScheduleOutcome { mode, fallback_reason: workgroup.fallback_reason() }` と `active = true` を設定する。
これにより、第 3 段階（`MakeThreadHighPriority`）成功時に `mode == RtScheduleMode::Standard` と `fallback_reason == Some(stage2_err)` を報告しつつ、`active == true` を保って `RtWorkgroupGuard::leave` および `Drop` による `nice` 値復帰を確実に 1 回だけ実行できる。
また、`crates/voxid/Cargo.toml` へ `zbus` や非同期ランタイム（`tokio`、`async-io`）を追加せずに、段階的エスカレーションとフォールバックの論理を単体テストおよび Linux CI で決定論的に検証できる。

`LinuxAudioWorkgroup::new()` は `rtkit: None` として構築し、第 1 段階と第 3 段階をスキップして第 2 段階（`SCHED_FIFO`）のみを試行する。
`LinuxAudioWorkgroup::with_rtkit(client)` を用いた場合、`join` 呼び出し時に次の 3 段階で優先度付与を試行する。
なお、`RTKit` 呼び出しに使うカーネルスレッド ID（`kernel_tid: u64`）は `libc::syscall(libc::SYS_gettid) as u64` で取得し、`pthread_getschedparam` / `pthread_setschedparam` に使う `libc::pthread_t`（`libc::pthread_self()`）とは明確に区別する。

1. **第 1 段階（`RTKit::MakeThreadRealtime`）**: `self.rtkit` が `Some(client)` である場合、`client.limits()` で `MaxRealtimePriority` と `RTTimeUSecMax` を取得する。
   `limits.max_realtime_priority == 0` または `limits.rttime_usec_max == 0` の場合はクランプでパニックさせず第 1 段階失敗（`RtScheduleError::UnsupportedPlatform`）として第 2 段階へ進む。
   `RLIMIT_RTTIME` の扱いは**ソフトリミットのみを変更する**方針とし、ハードリミットは変更しない。
   `client.get_rlimit_rttime()` で得た現在の `soft_usec` が `None`（`RLIM_INFINITY`）または `limits.rttime_usec_max` を超える場合、`target = current.hard_usec.map_or(limits.rttime_usec_max, |h| h.min(limits.rttime_usec_max))` を用いて `client.set_rlimit_rttime_soft(target)` を呼び出す（すでに `Some(s)` かつ `s <= limits.rttime_usec_max` なら変更しない）。
   `set_rlimit_rttime_soft` が失敗した場合は `MakeThreadRealtime` を呼ばず第 1 段階失敗として第 2 段階へ進む。
   `limits.max_realtime_priority >= 1` であれば `clamped_priority = u32::from(config.rt_priority).clamp(1, limits.max_realtime_priority)` を計算し、`client.make_thread_realtime(kernel_tid, clamped_priority)` を呼ぶ。
   成功した場合は `self.mode = Some(LinuxAppliedMode::RtKitRealtime)`、`self.fallback_reason = None` を記録して `Ok(RtScheduleMode::RtPriority)` を返す。
2. **第 2 段階（`SCHED_FIFO` 直接試行）**: 第 1 段階が未接続（`rtkit: None`）、上限 0、ソフトリミット設定失敗、または拒否で失敗した場合は、既存と同様に `pthread_id = libc::pthread_self()`（`libc::pthread_t`）を用いて `libc::pthread_getschedparam` で既存ポリシーを退避したうえで `libc::pthread_setschedparam(pthread_id, libc::SCHED_FIFO, &rt_param)` を試行する。
   成功した場合は `self.mode = Some(LinuxAppliedMode::SchedFifo)`、`self.fallback_reason = None` を記録して `Ok(RtScheduleMode::RtPriority)` を返す。
3. **第 3 段階（`RTKit::MakeThreadHighPriority` による任意の nice 補助と安全なフォールバック）**: 第 1 段階と第 2 段階の双方が失敗し、かつ `self.rtkit` が `Some(client)` である場合は、`nice_level` を算出して `MakeThreadHighPriority` を試行する。
   目標値は `HIGH_PRIORITY_NICE_TARGET = -11` とし、`limits.min_nice_level < 0` のときに `nice_level = HIGH_PRIORITY_NICE_TARGET.max(limits.min_nice_level).clamp(-20, 19)` を算出する（`limits.min_nice_level >= 0` の場合は高優先度化できないため第 3 段階をスキップして `Err(stage2_err)` を返す）。
   `MakeThreadHighPriority` を呼ぶ前に `client.get_thread_nice()` で元の `nice` 値を退避する（本番実装では `errno` を `0` にリセットしたうえで `libc::getpriority(libc::PRIO_PROCESS, 0)` を呼ぶ）。退避に失敗した場合は `MakeThreadHighPriority` を呼ばず `Err(stage2_err)` を返す。
   `client.make_thread_high_priority(kernel_tid, nice_level)` が成功した場合は、`self.mode = Some(LinuxAppliedMode::RtKitHighPriority { prev_nice })` および `self.fallback_reason = Some(stage2_err)` を記録したうえで `Ok(RtScheduleMode::Standard)` を返す。
   これにより、`MakeThreadHighPriority` はリアルタイムスケジューラ（`SCHED_FIFO` や `SCHED_RR`）ではないため `RtScheduleMode::RtPriority` と偽って報告せず、かつ `RtWorkgroupGuard::enter` が `outcome = { mode: Standard, fallback_reason: Some(stage2_err) }` と `active = true` を設定するため、`leave()` と `Drop` で元の `nice` 値（`client.set_thread_nice(prev_nice)`、本番実装では `libc::setpriority(libc::PRIO_PROCESS, 0, prev_nice)`）への復帰が保証される。

`LinuxAudioWorkgroup::leave` は、適用された内部状態（`RtKitRealtime`、`SchedFifo`、`RtKitHighPriority`）に応じて元の `SCHED_OTHER`（退避済みポリシーとパラメータ）または元の `nice` 値へ 1 回だけ復帰し、`self.mode` と `self.fallback_reason` をともに `None` へ戻す。
第 1 段階と第 2 段階が失敗した後に第 3 段階の `MakeThreadHighPriority` も失敗した場合（または `rtkit: None` や `limits.min_nice_level >= 0` でスキップした場合）は、`self.mode = None`、`self.fallback_reason = None` のまま `join` 自身が `Err(stage2_err)` を返し、`RtWorkgroupGuard::enter` が `mode: RtScheduleMode::Standard`、`fallback_reason: Some(stage2_err)`、`active: false` を記録する。

さらに、[crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs) の `voxid_pipewire::linux::PipeWireBackend` に、`enter_rt_thread(&self, config: &RtScheduleConfig) -> RtWorkgroupGuard<LinuxAudioWorkgroup>`（およびテストと注入用の `enter_rt_thread_with(&self, workgroup, config)`）を接続点として追加する。
将来 `pipewire-rs` のワーカースレッド処理へ移行する際は、そのコールバック開始経路からこの接続点を呼び出す。
`enter_rt_thread` は内部で `LinuxAudioWorkgroup::new()`（`rtkit: None`）を呼び出すため、第 1 段階と第 3 段階をスキップして第 2 段階（`SCHED_FIFO`）を試行し、権限不足のコンテナ環境および CI 環境では `RtScheduleMode::Standard` へ安全にフォールバックする。
`RtKitClient` 経由の第 1 段階・第 3 段階は、`LinuxAudioWorkgroup::with_rtkit(client)` を `enter_rt_thread_with` へ渡した場合（将来の具象 D-Bus クライアント注入時および `MockRtKitClient` テスト時）に動作する。

### 3. CI 自動受けいれ検査（`windows-latest` および `ubuntu-latest`）

既存の [.github/workflows/ci.yml](../../.github/workflows/ci.yml) の実行コマンドを変更せずに、`windows-test` と `build-and-test` の双方で本 ADR の受けいれ条件を自動検証する。
具体的には、次の 3 つのテストファイルを追加する。

- **`crates/voxid/tests/adr0184_windows_mmcss.rs`（`#[cfg(target_os = "windows")]`）**: `windows-latest` の `cargo test -p voxid -p voxid-cli`（222 行目）で自動実行される。
  実際の `WindowsAudioWorkgroup::new()` を `RtWorkgroupGuard::enter` へ渡して `Drop` まで実行し、成功時は `mode == RtScheduleMode::RtPriority && fallback_reason.is_none()`、失敗時は `mode == RtScheduleMode::Standard` かつ `fallback_reason` が権限不足・MMCSS サービス未起動系であること（引数不備エラーは失敗）がパニックなしで成立すること、明示的な `leave()` の連続呼び出しと `Drop` が二重解放を起こさないこと、および `outcome` を `ProfilerAggregator::set_rt_schedule` へ渡したレポートに `mode` と `p99_upper_ns` が出力されることを検証する。
- **`crates/voxid/tests/adr0184_linux_rtkit.rs`（`#[cfg(target_os = "linux")]`）**: `ubuntu-latest` の `cargo test --workspace --exclude voxid-gui`（111 行目）で自動実行される。
  実機の `LinuxAudioWorkgroup::new()` による `join()` と `leave()` の対称性と非特権時の安全な `Standard` フォールバック、`MockRtKitClient` を用いた第 1 段階から第 3 段階の遷移と `RLIMIT_RTTIME` ソフトリミット調整、および `BlockTimeHistogram::p99_upper_ns` と `ProfilerReport::rt_schedule` の連携を検証する。
- **`crates/voxid-pipewire/tests/adr0184_pipewire_rt_hook.rs`（`#[cfg(target_os = "linux")]`）**: `ubuntu-latest` の `cargo test --workspace --exclude voxid-gui`（111 行目）で自動実行される。
  `voxid_pipewire::linux::PipeWireBackend::enter_rt_thread` がコンテナ CI 環境でパニックせず、`RtPriority` または権限・サービス未起動系の理由を伴う `Standard` を返すことを検証する。

`RtScheduleMode` の既存バリアントを維持するため、`windows-test` と `build-and-test` のいずれでも `RtScheduleOutcome` の JSON 形式（`"mode":"rt_priority"` または `"mode":"standard"`）が既存テストと完全に互換である。
また、`NoopAudioWorkgroup` を使う `wasi-test`（180〜202 行目）および macOS ビルドには一切のプラットフォーム依存クレートを追加しない。

## 実装しないこと

本 ADR のスコープを限定するため、次の項目は実装しない。

- [ADR 0024](0024-audio-workgroup-and-rt-scheduling.md) 本文の書き換え（コミット済み ADR の変更不可規則を維持する）。
- `crates/voxid/Cargo.toml` への `windows-sys` または `zbus` の直接依存追加（最小 FFI と `RtKitClient` トレイトにより依存増加を避ける）。
- `zbus` を用いた本番 D-Bus `RtKit` クライアント具象実装の `crates/voxid` 本体への同梱（`voxid-pipewire` での実 `pipewire-rs` 統合と合わせて別 ADR で扱う）。
- Windows 版 `run_daemon`（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs) 1199〜1244 行目）への `PlatformAudioIoDriver` や IPC サーバー導入（[ADR 0173](0173-daemon-realtime-audio-io-startup.md) と同様、別 ADR の範囲とする）。
- `crates/voxid-cli/src/perf_cmd.rs`（250〜258 行目）の `NoopAudioWorkgroup` 置換（CLI ベンチマークテストの決定論性を保つため現状を維持する）。
- `RtScheduleMode` 列挙型への `Mmcss` バリアント追加（既存 JSON 形式と網羅マッチの互換性を維持するため `RtPriority` を再利用する）。

## 型とデータ構造

`crates/voxid/src/rt_workgroup.rs` に追加する Windows および Linux 向けの型とトレイト、ならびに `AudioWorkgroup` への拡張を以下に示す。

```rust
pub trait AudioWorkgroup: Send {
    fn join(&mut self, config: &RtScheduleConfig) -> Result<RtScheduleMode, RtScheduleError>;
    fn leave(&mut self) -> Result<(), RtScheduleError>;
    fn is_joined(&self) -> bool;
    fn fallback_reason(&self) -> Option<RtScheduleError> {
        None
    }
}

#[cfg(all(target_os = "windows", not(target_family = "wasm")))]
const AVRT_PRIORITY_HIGH: i32 = 1;
#[cfg(all(target_os = "windows", not(target_family = "wasm")))]
const ERROR_ACCESS_DENIED: u32 = 5;

#[cfg(all(target_os = "windows", not(target_family = "wasm")))]
pub trait MmcssApi: Send {
    fn set_mm_thread_characteristics(
        &mut self,
        task_name: &'static [u16],
        task_index: &mut u32,
    ) -> Result<*mut std::ffi::c_void, u32>;
    fn revert_mm_thread_characteristics(
        &mut self,
        handle: *mut std::ffi::c_void,
    ) -> Result<(), u32>;
    fn set_mm_thread_priority(
        &mut self,
        handle: *mut std::ffi::c_void,
        priority: i32,
    ) -> Result<(), u32>;
}

#[cfg(all(target_os = "windows", not(target_family = "wasm")))]
pub struct Win32MmcssApi;

#[cfg(all(target_os = "windows", not(target_family = "wasm")))]
pub struct MockMmcssApi { /* 戻り値・エラーコード・呼び出し回数を記録するテスト用スタブ */ }

#[cfg(all(target_os = "windows", not(target_family = "wasm")))]
pub struct WindowsAudioWorkgroup {
    api: Box<dyn MmcssApi>,
    task_name: &'static [u16], // UTF-16 null-terminated "Pro Audio\0"
    handle: *mut std::ffi::c_void,
    task_index: u32,
    priority_adjusted: bool,
}

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
const HIGH_PRIORITY_NICE_TARGET: i32 = -11;

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RttimeLimit {
    pub soft_usec: Option<u64>, // None は RLIM_INFINITY
    pub hard_usec: Option<u64>, // None は RLIM_INFINITY
}

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtKitLimits {
    pub max_realtime_priority: u32,
    pub min_nice_level: i32,
    pub rttime_usec_max: u64,
}

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
pub trait RtKitClient: Send {
    fn limits(&mut self) -> Result<RtKitLimits, RtScheduleError>;
    fn get_rlimit_rttime(&self) -> Result<RttimeLimit, RtScheduleError>;
    fn set_rlimit_rttime_soft(&mut self, soft_usec: u64) -> Result<(), RtScheduleError>;
    fn get_thread_nice(&self) -> Result<i32, RtScheduleError>;
    fn set_thread_nice(&mut self, nice_level: i32) -> Result<(), RtScheduleError>;
    fn make_thread_realtime(
        &mut self,
        kernel_tid: u64,
        priority: u32,
    ) -> Result<(), RtScheduleError>;
    fn make_thread_high_priority(
        &mut self,
        kernel_tid: u64,
        nice_level: i32,
    ) -> Result<(), RtScheduleError>;
}

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
pub struct MockRtKitClient { /* 上限値・RLIMIT_RTTIME・nice 値・各段階の成否と呼び出し履歴を保持 */ }

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinuxAppliedMode {
    RtKitRealtime,
    SchedFifo,
    RtKitHighPriority { prev_nice: i32 },
}

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
pub struct LinuxAudioWorkgroup {
    mode: Option<LinuxAppliedMode>,
    fallback_reason: Option<RtScheduleError>,
    prev_policy: libc::c_int,
    prev_param: libc::sched_param,
    rtkit: Option<Box<dyn RtKitClient>>,
}
```

`WindowsAudioWorkgroup` には `new() -> Self`（`Self::with_api(Box::new(Win32MmcssApi))` を呼ぶ）と `with_api(api: Box<dyn MmcssApi>) -> Self` を用意する。
各フィールドの初期値は、`task_name` が `"Pro Audio\0"` の UTF-16 静的スライス、`handle` が `std::ptr::null_mut()`、`task_index` が `0`、`priority_adjusted` が `false` とする。
`join()` が失敗したときはこれらを変更せず、`leave()` を呼んだときは `revert_mm_thread_characteristics` の成否にかかわらず `handle` を `std::ptr::null_mut()`、`task_index` を `0`、`priority_adjusted` を `false` へリセットする。

`RtWorkgroupGuard::enter` の `Ok(mode)` 分岐は、`outcome: RtScheduleOutcome { mode, fallback_reason: workgroup.fallback_reason() }` および `active: true` を設定する。
`MockMmcssApi` と `MockRtKitClient` は統合テスト（`crates/voxid/tests/`）から参照できるよう、既存の `MockAudioWorkgroup` と同様に `#[cfg(test)]` を付けず各 OS の `cfg` の下で公開する。

Windows 側の最小直接 FFI 宣言（`Win32MmcssApi` が内部で呼び出す）は次のとおりである。

```rust
#[cfg(all(target_os = "windows", not(target_family = "wasm")))]
#[link(name = "avrt")]
unsafe extern "system" {
    fn AvSetMmThreadCharacteristicsW(
        task_name: *const u16,
        task_index: *mut u32,
    ) -> *mut std::ffi::c_void;
    fn AvRevertMmThreadCharacteristics(avrt_handle: *mut std::ffi::c_void) -> i32;
    fn AvSetMmThreadPriority(
        avrt_handle: *mut std::ffi::c_void,
        priority: i32,
    ) -> i32;
}

#[cfg(all(target_os = "windows", not(target_family = "wasm")))]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLastError() -> u32;
}
```

`WindowsAudioWorkgroup` の `Send` 実装は、同ファイルの `MacOsAudioWorkgroup`（[crates/voxid/src/rt_workgroup.rs](../../crates/voxid/src/rt_workgroup.rs) 393〜394 行目）と同じく、`handle` が所有スレッド上の `&mut self` を通じてのみ操作される契約のもとで `unsafe impl Send` とする。
ただし、`AvSetMmThreadCharacteristicsW` と `AvRevertMmThreadCharacteristics` は同一スレッド上で対にして呼び出す前提とする。

`LinuxAudioWorkgroup` には既存の `new() -> Self`（`rtkit: None`、`mode: None`、`fallback_reason: None`）を維持し、テストと `voxid-pipewire` 注入用に `with_rtkit(client: Box<dyn RtKitClient>) -> Self` を追加する。
また、[crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs) の `voxid_pipewire::linux::PipeWireBackend` には次のメソッドを追加する。

```rust
#[cfg(target_os = "linux")]
impl voxid_pipewire::linux::PipeWireBackend {
    pub fn enter_rt_thread(
        &self,
        config: &voxid::rt_workgroup::RtScheduleConfig,
    ) -> voxid::rt_workgroup::RtWorkgroupGuard<voxid::rt_workgroup::LinuxAudioWorkgroup>;

    pub fn enter_rt_thread_with<W: voxid::rt_workgroup::AudioWorkgroup>(
        &self,
        workgroup: W,
        config: &voxid::rt_workgroup::RtScheduleConfig,
    ) -> voxid::rt_workgroup::RtWorkgroupGuard<W>;
}
```

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `WindowsAudioWorkgroup` が `AvSetMmThreadCharacteristicsW` に成功した場合、`leave()` の明示呼び出しまたは `Drop` 時に `AvRevertMmThreadCharacteristics` を必ず 1 回だけ呼び出し、以降は `is_joined() == false` かつ再度の `leave()` は OS API を呼ばない。
- `I2`: `WindowsAudioWorkgroup` で `AvSetMmThreadCharacteristicsW` がヌルを返した場合、`RtWorkgroupGuard::enter` はパニックせず `RtScheduleMode::Standard` を返し、`fallback_reason` に `PermissionDenied`（`ERROR_ACCESS_DENIED = 5`）または `OsError(code)` を格納する。
- `I3`: `WindowsAudioWorkgroup` で `AvSetMmThreadCharacteristicsW` が成功した後に `AvSetMmThreadPriority` が失敗した場合でも、MMCSS 登録ハンドルは破棄されず `mode == RtScheduleMode::RtPriority` かつ `fallback_reason == None` となる。
- `I4`: `LinuxAudioWorkgroup` は第 1 段階（`RTKit::MakeThreadRealtime`）呼び出し前に、`limits.max_realtime_priority == 0` または `limits.rttime_usec_max == 0` であればパニックせず第 1 段階失敗として第 2 段階へ進み、それ以外では `priority` を `1..=limits.max_realtime_priority` の範囲へクランプし、`RLIMIT_RTTIME` のソフトリミットのみを `limits.rttime_usec_max` 以下へ抑える（ハードリミットは変更しない）。
- `I5`: `LinuxAudioWorkgroup` で第 1 段階と第 2 段階（`SCHED_FIFO`）の双方が失敗した場合、第 3 段階（`MakeThreadHighPriority`）の成否にかかわらず `RtWorkgroupGuard::enter` の結果に `RtScheduleMode::RtPriority` は報告されず、`mode == RtScheduleMode::Standard` かつ `fallback_reason.is_some()` となる。第 3 段階が成功した場合は `active == true` を維持し、`leave()` または `Drop` で元の `nice` 値へ 1 回だけ復帰する。
- `I6`: `windows-latest` の `WindowsAudioWorkgroup` および `ubuntu-latest` の `LinuxAudioWorkgroup` の `RtScheduleOutcome` を `ProfilerAggregator::set_rt_schedule` に渡した場合、`ProfilerReport` のテキスト出力および JSON 出力は `mode.as_str()` と `block_histogram.p99_upper_ns()` を欠損なく含む。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| Windows で `enter()` 成功後に `leave()` を 2 回呼び、続けて `Drop` する | `AvRevertMmThreadCharacteristics` が 1 回だけ呼ばれ、`is_joined()` が `false` を返す | I1 |
| Windows で `AvSetMmThreadCharacteristicsW` がヌルかつ `GetLastError() == 5` を返す | パニックせず `mode == Standard` かつ `fallback_reason == Some(PermissionDenied)` となる | I2 |
| Windows で `AvSetMmThreadCharacteristicsW` 成功後に `AvSetMmThreadPriority` が `0` を返す | `mode == RtPriority`、`fallback_reason == None`、`is_joined() == true` を維持し、終了時に `AvRevertMmThreadCharacteristics` を 1 回呼ぶ | I1, I3 |
| Linux で `config.rt_priority == 95`、`limits.max_realtime_priority == 20`、`RLIMIT_RTTIME` の `soft_usec` が上限超過（または `None`）の状態で `join()` を呼ぶ | `MakeThreadRealtime` に渡る優先度は `20` にクランプされ、`set_rlimit_rttime_soft` でソフトリミットのみが `min(rttime_usec_max, hard_usec)` に引き下げられる | I4 |
| Linux で `limits.max_realtime_priority == 0` の状態で `join()` を呼ぶ | クランプでパニックせず第 1 段階失敗として第 2 段階（`SCHED_FIFO`）へ進む | I4 |
| Linux で `MakeThreadRealtime` が `PermissionDenied`、`SCHED_FIFO` も `EPERM`、`MakeThreadHighPriority` が成功する | `mode == Standard`、`fallback_reason == Some(PermissionDenied)`、`active == true` を記録し、`leave()` または `Drop` 時に元の `nice` 値へ 1 回だけ戻る | I5 |
| Linux で `MakeThreadRealtime`、`SCHED_FIFO`、`MakeThreadHighPriority` がすべて失敗する | パニックせず `mode == Standard`、`fallback_reason.is_some()`、`active == false` となり、`Drop` 時の復帰呼び出しは 0 回である | I5 |
| `RtScheduleMode::RtPriority`（`fallback_reason: None`）および `RtScheduleMode::Standard`（`fallback_reason: Some(PermissionDenied)`）を `ProfilerAggregator::set_rt_schedule` に渡す | テキスト出力に `RtSchedule: mode=`、JSON 出力に `"rt_schedule":{"mode":` と `"p99_upper_ns":` が含まれる | I6 |
| `RtWorkgroupGuard` を使わずに `WindowsAudioWorkgroup` へ直接 `join()` を 2 回呼ぶ | 2 回目の `join()` は `Err(RtScheduleError::AlreadyJoined)` を返し、元のハンドルを保持したまま漏らさない | I1 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: `crates/voxid/Cargo.toml` に `windows-sys` と `zbus` を追加せず、`Cargo.lock` の `voxid` パッケージの依存リストにもそれらを含めないこと。`WindowsAudioWorkgroup` が `avrt.dll` と `kernel32.dll` への最小限の直接 FFI（`MmcssApi` / `Win32MmcssApi`）で実装され、`crates/voxid/src/io.rs` の `target_os = "windows"` 分岐（および `not(any(..., target_os = "windows"))` への変更）へ接続され、`crates/voxid/src/rt_workgroup.rs`（23 行目）の doc コメントが更新されていること。
- `A2`: `LinuxAudioWorkgroup` が `RtKitClient` トレイト、`MockRtKitClient`、`RLIMIT_RTTIME` ソフトリミット調整、および第 1 段階から第 3 段階のフォールバック順序を実装し、`crates/voxid-pipewire/src/lib.rs` の `voxid_pipewire::linux::PipeWireBackend` に `enter_rt_thread` 接続点が追加されていること。
- `A3`: [.github/workflows/ci.yml](../../.github/workflows/ci.yml) の `windows-test`（`windows-latest`）で `WindowsAudioWorkgroup` の実際の `enter()` から `Drop` までのライフサイクル検証テストが自動実行され、成功または権限・サービス未起動系に限定した安全な `Standard` フォールバックと二重解放抑止が通過すること。
- `A4`: [.github/workflows/ci.yml](../../.github/workflows/ci.yml) の `build-and-test`（`ubuntu-latest`）で `LinuxAudioWorkgroup` の実呼び出しテスト、`MockRtKitClient` による段階遷移テスト、`voxid_pipewire::linux::PipeWireBackend::enter_rt_thread` テスト、および `BlockTimeHistogram` と `ProfilerReport::rt_schedule` の連携テストが自動実行されて通過すること。
- `A5`: 既存の `wasi-test`（`wasm32-wasip2`）、`lint`（`cargo fmt --check` および `cargo clippy --workspace --all-targets -- -D warnings`）、および `test-gui` を含む CI 全ジョブが引き続き通過すること。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0184_i<番号>_<内容>` および `adr0184_a<番号>_<内容>` の形式とする。
実機の特権や `rtkit-daemon` の有無に依存せず CI 上で安定して通過させるため、実 OS API テストでは「成功」と「権限不足・サービス未起動系エラーを伴う安全な `Standard` フォールバック」の両方を正当な契約として検証し、引数不備エラーはテスト失敗とする。

- `crates/voxid/tests/adr0184_windows_mmcss.rs`（`#[cfg(target_os = "windows")]`）:
  - `adr0184_i1_i2_a3_windows_mmcss_live_enter_leave_lifecycle`: 実 `WindowsAudioWorkgroup::new()` を `RtWorkgroupGuard::enter` へ渡し、`RtPriority`（`fallback_reason: None`）または `Standard`（`fallback_reason` が `PermissionDenied` または MMCSS サービス未起動・利用不可系である `OsError(1060 | 1062 | 1722)` のいずれか。`ERROR_INVALID_PARAMETER (87)` や `ERROR_INVALID_TASK_NAME (1550)` などの引数不備エラーは失敗）でパニックせずに完了すること、明示的 `leave()` の連続呼び出しが冪等であること、および `Drop` が二重解放しないことを検証する。
  - `adr0184_i1_i2_i3_windows_mmcss_error_and_priority_fallback`: `MockMmcssApi` と `WindowsAudioWorkgroup::with_api` を用い、`ERROR_ACCESS_DENIED` 時の `PermissionDenied` 変換、その他エラーコード時の `OsError` 変換、`AvSetMmThreadPriority` 失敗時の登録維持、および `RtWorkgroupGuard` を介さずに直接 `join()` を 2 回呼んだ際の `AlreadyJoined` を検証する。
  - `adr0184_i6_a3_windows_rt_schedule_profiler_report_roundtrip`: `WindowsAudioWorkgroup` から得た `RtScheduleOutcome` を `ProfilerAggregator::set_rt_schedule` へ渡し、`p99_upper_ns` と `rt_schedule` のテキストおよび JSON 出力を検証する。

- `crates/voxid/tests/adr0184_linux_rtkit.rs`（`#[cfg(target_os = "linux")]`）:
  - `adr0184_i5_a4_linux_live_join_leave_and_safe_fallback`: 実 `LinuxAudioWorkgroup::new()`（`rtkit: None` で第 2 段階 `SCHED_FIFO` のみ試行）を `RtWorkgroupGuard::enter` へ渡し、CI コンテナ環境で `RtPriority`（`fallback_reason: None`）または権限不足・利用不可系（`PermissionDenied`、`DeviceUnavailable`）の理由付き `Standard` フォールバックがパニックせずに完了し（`OsError(libc::EINVAL)` や `OsError(libc::ESRCH)` などの引数不備エラーは失敗）、`leave()` と `Drop` が対称であることを検証する。
  - `adr0184_i4_a2_a4_linux_rtkit_stage1_clamps_priority_and_rttime`: `MockRtKitClient` を注入し、`config.rt_priority` が `limits.max_realtime_priority` を超える境界でクランプされること、`limits.max_realtime_priority == 0` でパニックせず第 2 段階へ進むこと、および `RLIMIT_RTTIME` ソフトリミットのみが `limits.rttime_usec_max` 以下へ調整されてハードリミットが変更されないことを検証する。
  - `adr0184_i5_a2_a4_linux_rtkit_stage2_and_stage3_fallback_order`: 第 1 段階失敗時に `SCHED_FIFO` が試行されること、第 1 段階と第 2 段階が失敗して第 3 段階（`MakeThreadHighPriority`）が成功しても `mode == Standard`、`fallback_reason.is_some()`、`active == true` が維持されて `leave()` または `Drop` で元の `nice` 値へ戻ること、および全段階失敗時に `leave()` 復帰が走らないことを検証する。
  - `adr0184_i6_a4_linux_rt_schedule_profiler_report_roundtrip`: `LinuxAudioWorkgroup` から得た `RtScheduleOutcome` と `BlockTimeHistogram` を組み合わせ、`ProfilerReport` のテキスト出力と JSON 出力を検証する。

- `crates/voxid-pipewire/tests/adr0184_pipewire_rt_hook.rs`（`#[cfg(target_os = "linux")]`）:
  - `adr0184_a2_a4_pipewire_enter_rt_thread_safe_in_container`: `voxid_pipewire::linux::PipeWireBackend::enter_rt_thread`（内部で `LinuxAudioWorkgroup::new()` を呼び `rtkit: None` で第 2 段階 `SCHED_FIFO` を試行）がヘッドレス PipeWire 環境でパニックせず、`RtPriority` または `PermissionDenied`・`DeviceUnavailable` を伴う `Standard` を返すことを検証する（`OsError(libc::EINVAL)` や `OsError(libc::ESRCH)` などの引数不備エラーは失敗）。

CI での自動実行結果が実環境で `RtScheduleMode::RtPriority` になったか `Standard` フォールバックになったかは、テストが失敗したときのメッセージまたは将来のレポートジョブで確認する。
ただし、本 ADR の受けいれ条件 `A3` および `A4` は、CI ランナー権限に依存しない決定論的な自動判定（ライフサイクル対称性、権限・サービス未起動系に限定した安全なフォールバック、理由記録、およびプロファイラ出力互換）を満たすことを条件とする。

## トレードオフ

Windows 向けに `windows-sys` を導入せず `avrt.dll` と `kernel32.dll` への最小限の直接 FFI を採用すると、依存管理とビルド時間を最小化でき、`Cargo.lock` 内の 2 つの `windows-sys` バージョンの整合問題に巻き込まれない。
一方で、FFI シグネチャの誤りをコンパイル時に検査できないため、`windows-latest` CI ジョブでの実リンクおよび実呼び出しテストが必須の安全網となる。

Linux 向けに `zbus` を `crates/voxid` へ直接入れず `RtKitClient` トレイトで抽象化する設計は、コアライブラリの軽量性と `wasm32-wasip2` ビルドの単純さを維持し、CI コンテナ環境での決定論的なモックテストを容易にする。
一方で、実デスクトップ Linux 環境で `rtkit-daemon` と実際に D-Bus 通信するための具象クライアントは別 ADR で `voxid-pipewire` 側へ追加する手間が残る。

また、`RtScheduleMode::RtPriority` を Windows MMCSS と Linux `RTKit`/`SCHED_FIFO` の双方で再利用すると、既存 JSON 出力や網羅マッチの互換性を壊さずに済む。
しかし、レポート単体では Linux における `RTKit` 経由と `SCHED_FIFO` 経由の区別、あるいは Windows MMCSS の `AVRT_PRIORITY_HIGH` 適用可否までは判別できないため、将来詳細な診断が必要になった場合は `RtScheduleOutcome` へ任意の補足文字列フィールドを追加する別 ADR で対応する。

## 参考文献

- `[1]` Microsoft Learn, *AvSetMmThreadCharacteristicsW function (avrt.h)*, https://learn.microsoft.com/en-us/windows/win32/api/avrt/nf-avrt-avsetmmthreadcharacteristicsw
- `[2]` Microsoft Learn, *AvRevertMmThreadCharacteristics function (avrt.h)*, https://learn.microsoft.com/en-us/windows/win32/api/avrt/nf-avrt-avrevertmmthreadcharacteristics
- `[3]` Microsoft Learn, *AvSetMmThreadPriority function (avrt.h)*, https://learn.microsoft.com/en-us/windows/win32/api/avrt/nf-avrt-avsetmmthreadpriority
- `[4]` freedesktop.org / PipeWire, *RealtimeKit (org.freedesktop.RealtimeKit1)* and *PipeWire Performance Documentation*, https://docs.pipewire.org/page_performance.html
- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0017: 組み込みプロファイラおよびテレメトリ基盤の設計](0017-embedded-profiler-and-telemetry.md)
- [ADR 0024: AudioWorkgroup とリアルタイムスレッド優先度制御によるスケジューリングジッタ抑制](0024-audio-workgroup-and-rt-scheduling.md)
- [ADR 0107: Linux および Windows 向け仮想入出力デバイスの同期統合および CI 検査](0107-sync-virtual-devices-linux-and-windows-ci.md)
- [ADR 0173: 常駐デーモン起動時のリアルタイム音声 I/O 初期化と共有メモリ接続](0173-daemon-realtime-audio-io-startup.md)
- [crates/voxid/src/rt_workgroup.rs](../../crates/voxid/src/rt_workgroup.rs)
- [crates/voxid/Cargo.toml](../../crates/voxid/Cargo.toml)
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)
- [crates/voxid/src/profiler/mod.rs](../../crates/voxid/src/profiler/mod.rs)
- [crates/voxid/src/profiler/report.rs](../../crates/voxid/src/profiler/report.rs)
- [crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs)
- [crates/voxid-pipewire/Cargo.toml](../../crates/voxid-pipewire/Cargo.toml)
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
