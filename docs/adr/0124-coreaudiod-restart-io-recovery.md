# ADR 0124: coreaudiod 再起動時の音声入出力および波形描画の非ブロッキング自動回復

Status: superseded {"changes":[{"part":"実装しないこと（TimerFallback からの自動の復帰を作らない項目）","by":["docs/adr/0259-mute-and-reopen-lost-audio-devices.md"],"kind":"replace","note":"消えた機器が戻ったら、自動で開き直す。"},{"part":"実装すること / 2.（500 ms の停止で復旧を始める条件）","by":["docs/adr/0259-mute-and-reopen-lost-audio-devices.md"],"kind":"supplement","note":"喪失を閉じるのを待つ間は、復旧を始めない。"},{"part":"実装すること / 3. 非ブロッキングな回復と `TimerFallback` へのフォールバック","by":["docs/adr/0287-apply-changes-made-during-io-recovery.md"],"kind":"supplement","note":"結果を受け取った後に、復旧の間に変わった ON/OFF をドライバーに当て直す。"},{"part":"実装すること / 3. 非ブロッキングな回復と `TimerFallback` へのフォールバック","by":["docs/adr/0289-rebuild-audio-after-lost-recovery.md"],"kind":"supplement","note":"作業スレッドが戻らないか、ドライバーが動かずに戻ったときは、今の設定からグラフとドライバーを作り直す。"}]}

## 文脈

voxid は macOS 上で CoreAudio AUHAL を用いて音声の入出力と波形生成を行っている。
しかし、外部から `killall coreaudiod` が実行された場合や、`coreaudiod` デーモンが再起動した場合に、GUI の波形表示と音声出力が停止したまま回復しない事象が確認された。

[ADR 0113](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md) は、GUI 内のドライバ更新完了時に `GuiEngineBridge::restart_io_driver_async` を呼ぶ経路を導入した。
しかし、CLI からの `voxid driver install` 実行や OS による `coreaudiod` の再起動は GUI 内のドライバ更新経路を通らないため、既存の AUHAL インスタンスが無効化されたまま放置される。

本 ADR では、[ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) の波形非停止原則および [ADR 0087](0087-nonblocking-buffer-frame-switch.md) の回復保証に従い、`coreaudiod` 再起動の自動検知と非ブロッキングな `io_driver` 再起動およびフォールバックの仕様を定める。

## 調査した事項

現在のコードベースを調査し、以下の事実を確認した。

### 1. `coreaudiod` 再起動による AUHAL コールバック停止と波形フリーズ

`voxid driver install` の実行ステップ `InstallStep::RestartCoreAudio`（[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L638-L659)）は、`killall coreaudiod`（642 行目）を実行して `coreaudiod` を再起動する。
`coreaudiod` が終了して再起動すると、プロセスが保持している既存の CoreAudio AUHAL インスタンスはすべて無効化される。

AUHAL インスタンスが無効化されると、`direct_output_render_callback`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1076-L1105)）および `full_duplex_render_callback`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1294-L1350)）が CoreAudio から呼ばれなくなる。
その結果、`DirectCallbackProcessor::process_single_chunk`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L290-L328)）が実行されず、`AudioGraph` 内の `WaveformProducer::push`（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L144) および 896〜933 行目、1020〜1143 行目）への波形バケット供給が停止する。

### 2. 現在の監視および回復経路の欠落

`DirectCallbackProcessor::process_single_chunk`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L326)）は呼び出しごとに `callbacks_processed` を 1 加算し、`PlatformAudioIoDriver::stats`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1160-L1169)）がその値を返している。
しかし、`GuiEngineBridge::poll_ipc`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1050-L1060)）も `voxid-cli` のエンジンメインループ（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L164-L217)）も、`callbacks_processed` の停滞や `coreaudiod` の再起動イベントを監視していない。

### 3. 既存の非ブロッキング再起動と待機プリミティブ

`GuiEngineBridge` には、バックグラウンドスレッドで `AudioIoDriver::stop` と `start_driver_with_fallback`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L252-L271)）を実行する `spawn_monitor_driver_restart`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2463-L2485)）および `restart_io_driver_async`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2519-L2530)）が存在する。
`start_driver_with_fallback` は `start_with_config_recoverable` に失敗した場合、`PlatformAudioIoDriver::start_timer_fallback`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L977-L988)）へ即座にフォールバックし、波形更新（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2323) の `VoxidApp::tick_waveform`）を継続させる設計になっている。

また、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L461-L478) には、`coreaudiod` 再起動後の復旧待ちとして 100 ms 間隔で最大 50 回ポーリングするパターン（`wait_and_restore_os_audio_defaults`）と、OS の既定デバイス UID を取得する `default_device_uid(is_input: bool)` が既に存在する。
一方、システムオブジェクトに対する `kAudioHardwarePropertyServiceRestarted`（`'srst'`）の `AudioObjectAddPropertyListener` 登録は未実装である。

## 実装すること

### 1. CoreAudio サービス再起動リスナーの登録と世代カウンタ

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) に `AudioObjectAddPropertyListener` の FFI 宣言と `kAudioHardwarePropertyServiceRestarted`（`'srst'`）定数を追加する。
初期化関数 `ensure_service_restarted_listener_registered()` を一度だけ実行し、`K_AUDIO_OBJECT_SYSTEM_OBJECT` に対して `'srst'` リスナーを登録する。

リスナーコールバックが発火したときは、`AtomicU64` の世代カウンタ `COREAUDIO_SERVICE_RESTART_GENERATION` を `Ordering::Release` で 1 加算し、次回の再起動も検知できるようリスナーを再登録する。
`GuiEngineBridge` および `voxid-cli` からロックなしで参照できるよう、`pub fn coreaudio_service_restart_generation() -> u64` を公開する。

### 2. コールバック停滞と再起動イベントの監視

`GuiEngineBridge`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)）および `voxid-cli`（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)）に、`coreaudiod` 再起動検知用の監視状態 `IoStallMonitor` を導入する。
`GuiEngineBridge::poll_ipc` および `voxid-cli` のメインループでは、毎回次の 2 条件を評価する。

1. `coreaudio_service_restart_generation()` の値が前回観測値から増加していること。
2. `io_driver` の `clock_mode` が `IoClockMode::FullDuplexCallback` または `IoClockMode::OutputCallbackDirect` であり、かつ `stats().callbacks_processed` が前回変化時刻から 500 ms 以上増加していないこと。

いずれかの条件を満たし、かつ再起動処理が進行中でない場合に非同期回復を開始する。
なお、`AudioIoDriver` の初期起動直後や再起動完了直後は変化時刻を現在時刻へリセットし、起動直後の誤検知を防ぐ。

### 3. 非ブロッキングな回復と `TimerFallback` へのフォールバック

`GuiEngineBridge` が回復を検知したときは、`restart_io_driver_async` を呼び出して `spawn_monitor_driver_restart` をバックグラウンドスレッドで起動する。
バックグラウンドスレッドでは、`AudioIoDriver::stop` を実行して無効化された AUHAL ユニットを解放し、`AudioGraph` を取り出す。

続いて、macOS 上では `default_device_uid(false)` が `Some(_)` を返すまで 100 ms 間隔で最大 50 回（最大 5 秒間）ポーリングし、`coreaudiod` の再起動完了を待つ。
その後、`start_driver_with_fallback` を呼び出してハードウェアコールバック駆動での再開を試み、50 回以内にデバイスが戻らない場合または再起動に失敗した場合は即座に `start_timer_fallback` へフォールバックする。

`voxid-cli` のメインループでも同様に、回復スレッドを `std::thread::spawn` で起動し、`mpsc::Receiver` をノンブロッキングにポーリングして結果を回収する。
これにより、IPC 処理、`tick_waveform`、および GUI 描画スレッドをブロックせずに音声入出力と波形生成を継続させる。

## 実装しないこと

- `coreaudiod` を再起動する外部プロセスや OS 権限の制御。
- Linux PipeWire や Windows WASAPI 向けのデーモン再起動リスナーの追加（コールバック停滞監視の枠組みは共通利用できるが、`'srst'` リスナーは macOS 限定とする）。
- ハードウェア出力復旧後の `TimerFallback` からの自動復帰タイマーの新設（`'srst'` 発火時の再試行で代替する）。

## 型とデータ構造

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) に以下の定数と関数を追加する。

```rust
const K_AUDIO_HARDWARE_PROPERTY_SERVICE_RESTARTED: u32 = u32::from_be_bytes(*b"srst");
static COREAUDIO_SERVICE_RESTART_GENERATION: AtomicU64 = AtomicU64::new(0);

/// `kAudioHardwarePropertyServiceRestarted` (`'srst'`) の発火世代を返す。
#[must_use]
pub fn coreaudio_service_restart_generation() -> u64;

/// システムオブジェクトへ `'srst'` リスナーを登録する（冪等）。
pub fn ensure_service_restarted_listener_registered();
```

`GuiEngineBridge` および `voxid-cli` で共有または同等の構造で用いる監視状態は次のとおりである。

```rust
pub struct IoStallMonitor {
    pub last_generation: u64,
    pub last_callbacks_processed: u64,
    pub last_progress_at: Instant,
    pub stall_threshold: Duration, // 既定値 500 ms
}
```

## 不変条件

- `I1`: `kAudioHardwarePropertyServiceRestarted`（`'srst'`）リスナーが発火したとき、`coreaudio_service_restart_generation()` の戻り値は単調に 1 以上増加し、メインスレッドをブロックしない。
- `I2`: `clock_mode` が `FullDuplexCallback` または `OutputCallbackDirect` の状態で `callbacks_processed` が 500 ms 以上増加しないとき、あるいは `coreaudio_service_restart_generation()` が増加したとき、`IoStallMonitor` は回復トリガーを 1 回だけ発行する。
- `I3`: `clock_mode` が `TimerFallback` であり、かつ `coreaudio_service_restart_generation()` が変化していないとき、`IoStallMonitor` は `callbacks_processed` の停滞を理由とした AUHAL 再起動を発火しない。
- `I4`: バックグラウンド再起動スレッドは、`AudioIoDriver::stop` 後に `default_device_uid(false)` を最大 50 回（100 ms 間隔）待機し、デバイス取得不能または `start_with_config_recoverable` 失敗時は `AudioGraph` を破棄せず `TimerFallback` へフォールバックする。
- `I5`: 回復処理の実行中および `TimerFallback` へのフォールバック後も、`poll_ipc` および `tick_waveform` はバックグラウンドスレッドの完了を待機してブロックしない。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `'srst'` リスナーが 1 回発火する | `coreaudio_service_restart_generation()` が 1 増加する | I1 |
| `OutputCallbackDirect` で `callbacks_processed` が 499 ms 停滞する | 回復トリガーを発火しない | I2 |
| `OutputCallbackDirect` で `callbacks_processed` が 500 ms 停滞する | 回復トリガーを 1 回発火し、進行中フラグで重複を防ぐ | I2, I5 |
| `TimerFallback` で `'srst'` 世代が不変のまま 500 ms 経過する | AUHAL 再起動を発火しない | I3 |
| `TimerFallback` で `'srst'` 世代が増加する | 回復トリガーを 1 回発火する | I2, I3 |
| `default_device_uid(false)` が 50 回連続で `None` を返す | 待機終了後に `start_driver_with_fallback` が `TimerFallback` を起動し `AudioGraph` を保持する | I4 |
| `default_device_uid(false)` が 3 回目で `Some(uid)` を返す | 3 回目で待機を終了し `start_with_config_recoverable` を試行する | I4 |

## 受けいれ条件

- `A1`: `crates/voxid/tests/` の単体テストで、`IoStallMonitor` が `'srst'` 世代増加および 500 ms 以上の `callbacks_processed` 停滞を検知し、499 ms 未満や `TimerFallback` 定常状態では発火しないことが検証されること。
- `A2`: `crates/voxid-gui/tests/` の結合テストで、`coreaudiod` 再起動を模擬した停滞または世代増加の後に `GuiEngineBridge::poll_ipc` が非ブロッキングで再起動を開始し、デバイス復旧失敗時でも `TimerFallback` により波形バケット生成が継続することが検証されること。
- `A3`: `crates/voxid/src/io_macos.rs` の待機ヘルパー単体テストで、`default_device_uid` ポーリングの上限（50 回）到達時に `TimerFallback` へフォールバックし、途中復帰時に即座に待機を終了することが検証されること。
- `A4`: macOS 実機で GUI または `voxid-cli` の稼働中に `sudo killall coreaudiod` を実行した際、UI がフリーズせず、数秒以内に音声出力と波形描画が自動再開すること。

## テスト設計

不変条件 `I1`〜`I5` および受けいれ条件 `A1`〜`A3` は自動テストとして実装し、テスト名に `ADR 0124 I<番号>` または `ADR 0124 A<番号>` を含める。

- `crates/voxid` に `IoStallMonitor` の状態遷移を検証する単体テストを追加し、経過時間 499 ms と 500 ms、`TimerFallback` 時の抑制、および世代カウンタ増加時のトリガーを検証する（`I1`, `I2`, `I3`, `A1`）。
- `crates/voxid/src/io_macos.rs` のデバイス待機ロジックをクロージャ注入可能なヘルパーとして実装し、50 回失敗時および途中成功時の挙動を単体テストで検証する（`I4`, `A3`）。
- `crates/voxid-gui/tests/` にテストを追加し、模擬ドライバまたは `GuiEngineBridge` に対して `callbacks_processed` 停滞と再起動完了を再現し、`poll_ipc` がブロックせず `TimerFallback` で波形が継続することを検証する（`I4`, `I5`, `A2`）。
- 実機確認（`A4`）では、GUI および `voxid-cli` を起動した状態で `killall coreaudiod` を実行し、UI 操作の応答性と波形および音声の再開を目視および聴覚で確認する。

## トレードオフ

`'srst'` リスナーと `callbacks_processed` の 500 ms 停滞監視の両方を併用することで、`'srst'` 通知が届かない環境やリスナー再登録の隙間で起きた再起動も確実に捕捉できる。
一方で、物理デバイス側の要因でコールバックが一時的に 500 ms 以上遅延した場合にも再起動が走る可能性があるが、音声出力が 500 ms 停止している時点で再初期化と `TimerFallback` 退避を行う方が波形非停止原則に適う。

`default_device_uid(false)` のポーリング待機（最大 50 回 × 100 ms = 5 秒）をバックグラウンドスレッドに閉じ込めることで、メインスレッドおよび `tick_waveform` は一切ブロックされない。
ただし、最大 5 秒間の再起動中はハードウェア出力が一時停止し、デバイスが 5 秒以内に戻らない場合はユーザーが再度デバイスを切り替えるか次の `'srst'` まで `TimerFallback` で動作を継続する。

## 参考文献

- Apple macOS SDK CoreAudio Headers: `AudioHardware.h` (`kAudioHardwarePropertyServiceRestarted`)
- [ADR 0087: 非ブロッキングなバッファフレーム数切替と起動・切替失敗時の TimerFallback 保証](0087-nonblocking-buffer-frame-switch.md)
- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0113: ドライバ更新後の音声ドライバ再起動と macOS CoreAudio HAL 仮想入出力認識の修正](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md)
