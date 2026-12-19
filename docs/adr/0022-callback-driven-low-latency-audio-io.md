# ADR 0022: ハードウェアコールバック直接駆動と同一デバイス全二重 AUHAL による低遅延オーディオ I/O

Status: superseded-pending [{"part":"マスター出力と同一デバイスへの追加出力ストリーム抑止","by":["docs/adr/0160-prevent-duplicate-master-output-stream.md"],"kind":"supplement"}]

## 文脈

現在のネイティブ音声入出力ランタイムは、入力ハードウェアコールバック、中間タイマースレッド、および出力ハードウェアコールバックを非同期の SPSC リングバッファで直列に接続している。
[ADR 0015](0015-realtime-audio-io-and-file-sources.md) により `AudioIoDriver` トレイトと `PlatformAudioIoDriver` が導入されたが、実オーディオ処理は `std::thread::sleep` による中間ループから実行されている。
汎用 OS のスリープには数ミリ秒単位の起床ジッタが伴うため、音切れを防ぐには出力リングバッファに余裕を持たせる必要があり、これが往復遅延を増大させる主因となっている。

また、入力と出力に同一の物理オーディオインターフェースを用いる構成であっても、現在は入力用と出力用に別々の CoreAudio `AUHAL` ストリームを開いている。
そのため、単一のハードウェアクロックで同期できるはずの経路にも非同期の入力 SPSC リングバッファが介在し、不要なバッファリング遅延が発生している。

したがって本 ADR では、出力ハードウェアコールバックによる `AudioGraph::process_block` の直接駆動（`OutputCallbackDirect`）と、同一物理デバイス UID 時の単一全二重 `AUHAL` 同期処理（`FullDuplexCallback`）への移行を定める。

## 調査した事項

現在の `.worktrees/adr-proposals` ワークツリーにおける調査資料、既存 ADR、およびソースコードを確認し、以下の事実を把握した。

- [調査記録](../research/2026-12-17-latency-reduction.md) では、`PlatformAudioIoDriver` の `std::thread::sleep` 中間スレッドと二重 SPSC リングバッファが主要な遅延要因として特定されており、出力ハードウェアコールバック直接駆動および同一デバイス全二重 `AUHAL` への移行が最優先策とされている。
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)（217 行目から 368 行目）の `PlatformAudioIoDriver::start_with_config` は、`voxid-audio-io` スレッドを生成し、`std::thread::sleep` 周期で `pool.process_graph_block` を呼び出し、結果を `monitor_ring` および `phys_output_rings` へ書き込んでいる。
- [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)（398 行目から 652 行目）では、`MacOsInputStream` と `MacOsOutputStream` がそれぞれ独立した `AUHAL` ユニット（`K_AUDIO_UNIT_SUBTYPE_HAL_OUTPUT`）を生成して SPSC リングと接続しており、同一ユニットで入出力双方を有効化する全二重構成はまだ実装されていない。
- [ADR 0017](0017-embedded-profiler-and-telemetry.md) の `voxid::profiler` には、`CountingAllocator` によるスレッド別の確保および解放の回数計測がすでに実装されている。
- [crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs)（25 行目）の `PipeWireBackend` は `MemoryAudioBackend` 上のスタブ実装であり、実 PipeWire の `pw_stream` 接続はまだ存在しない。

プラットフォームのリアルタイム音声 I/O 仕様について、一次資料から以下の事項を確認した。

macOS CoreAudio の `AUHAL`（`kAudioUnitSubType_HALOutput`）では、同一のオーディオユニットに対して入力バス（要素 `1`）と出力バス（要素 `0`）の双方で `kAudioOutputUnitProperty_EnableIO` を有効化することで、単一のレンダーコールバック内で `AudioUnitRender` による入力取得と出力バッファ生成を同期実行できる。
Linux PipeWire では、`pw_stream` の `process` コールバック内で音声バッファの入出力を直接処理できる。

なお、実機（`Steinberg UR22mkII` と `FOSTEX USB AUDIO HP-A4`）において `OutputCallbackDirect` および `FullDuplexCallback` へ切り替えた際の `xrun` 発生率と安定性は、本 ADR 起案時点で未計測である。

## 実装すること

本 ADR では、中間スリープスレッドと不要なリングバッファを排除するために次の 3 点を実装する。

### 1. 駆動モード切替と出力ハードウェアコールバック直接駆動

`PlatformAudioIoDriver` の駆動モデルを、構成に応じた 3 つのモード（`IoClockMode`）へ再編する。

| 構成条件 | 駆動モード | 音声処理の実行場所 | 入力および出力リングの扱い |
| --- | --- | --- | --- |
| 有効な物理入力とマスター出力が同一物理デバイス UID | `FullDuplexCallback` | 単一の全二重 `AUHAL`（または同期コールバック） | 同一デバイス入力と出力のリング不使用（異種入力のみ SPSC リング併用） |
| 物理出力またはモニター出力あり（異種 UID 構成） | `OutputCallbackDirect` | マスター出力デバイスのハードウェアコールバック | 出力およびモニターリング廃止（異種入力のみ SPSC リング使用） |
| 物理出力を持たない仮想出力専用またはヘッドレス環境 | `TimerFallback` | `std::thread::sleep` 駆動スレッド | 従来どおり周期タイマーで処理 |

`OutputCallbackDirect` および `FullDuplexCallback` では、`std::thread::sleep` を行う中間スレッドを起動せず、ハードウェアコールバック内で直接 `AudioGraph::process_block` を呼び出す。
マスター出力デバイスは、設定された `monitor_device`（`"System Default"` 指定時は OS 既定出力デバイス）を優先し、未設定の場合は有効な最初の `OutputTargetKind::PhysicalDevice` を選択する。
追加の物理出力バス（マスター以外の `PhysicalDevice`）や `Virtual` 出力（macOS `ShmArena`、Linux PipeWire）への書き出しは、マスターコールバック内で `process_block` の直後に非ブロッキングで行う。

### 2. 同一物理デバイス UID 時の単一全二重 `AUHAL` 同期処理

有効な物理入力とマスター物理出力に同一の物理デバイス UID が指定された場合、macOS では 1 つの `AUHAL` ユニットで入力バス（要素 `1`）と出力バス（要素 `0`）の双方を有効化する全二重構成をとる。
レンダーコールバック先頭で `AudioUnitRender` により入力フレームを事前確保済みスクラッチバッファへ取得し、入力 SPSC リングを介さず即座に `AudioGraph::process_block` へ渡して出力バッファを生成する。

`FullDuplexCallback` 構成において、同一デバイス UID 以外の入力（別 UID の物理入力、アプリ音声、システム音声）が同時に有効な場合は、同一デバイス入力のみをコールバック内で直接供給し、他の入力は従来の SPSC リング経由で同じブロックへ統合する。

### 3. ゼロアロケーション保証とテスト分離

コールバック直接駆動へ移行しても、オーディオコールバック内部でのヒープ確保、ヒープ解放、ブロッキングロック取得、システムコールによるスレッド生成、およびファイル I/O は一切行わない。
`AudioGraph`、入出力スクラッチバッファ、および出力スライステーブルは `start_with_config` の初期化経路で事前確保し、所有権をコールバック状態構造体へ移譲する。

CI および自動テストでは実オーディオハードウェアを開かず、`MemoryIoDriver` および駆動モード切替を模擬するテストハーネスを用いて、出力コールバック直接駆動、同一デバイス全二重同期処理、およびタイマーフォールバックの振る舞いを決定論的に検証する。
すべてのリアルタイム処理経路は `voxid::profiler::alloc::CountingAllocator` でヒープ確保および解放が 0 回であることを検証する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- ハードウェアバッファ長（`kAudioDevicePropertyBufferFrameSize` や `clock.quantum`）の制御、`kAudioDevicePropertyLatency` と `kAudioDevicePropertySafetyOffset` を用いた実測推定遅延の計算、および GUI 上部バーへの表示は本 ADR では実装せず、別の ADR で扱う。
- macOS `AudioWorkgroup`（`kAudioDevicePropertyIOThreadOSWorkgroup`）への参加および `THREAD_TIME_CONSTRAINT_POLICY` によるリアルタイムスレッドスケジューリング設定は本 ADR では実装せず、別の ADR で扱う。
- 異種 USB デバイス間のクロックドリフトを動的に補正する適応型非同期サンプルレート変換（ASRC）は本 ADR では実装せず、[ADR 0025](0025-adaptive-asrc-for-async-inputs.md) で扱う。
- Windows（WASAPI / ASIO）向けの低遅延ドライバ実装、および WASM ブラウザデモの Web Audio Worklet 固定クオンタム（128 サンプル）制約の変更は対象外とする。

## 型とデータ構造

`crates/voxid/src/io.rs` および `crates/voxid/src/ui_state/mod.rs` に追加または拡張する型を以下に定義する。

```rust
/// オーディオ I/O ドライバのクロック駆動モード。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IoClockMode {
    /// 入力と出力が同一物理デバイス UID のときに使用する全二重コールバック直接駆動。
    FullDuplexCallback,
    /// マスター出力デバイスのハードウェアコールバックから直接グラフを駆動するモード。
    OutputCallbackDirect,
    /// 物理出力が存在しない仮想専用またはヘッドレス環境向けのタイマー駆動フォールバック。
    #[default]
    TimerFallback,
}
```

`IoDriverStats` および `AudioEngineStatus` には、現在稼働中の駆動モードを識別するための `clock_mode` フィールドを追加する。
既存の `config.toml` や IPC との後方互換性を維持するため、`AudioEngineStatus` の新規フィールドには `#[serde(default)]` を付与する。

```rust
/// 既存の IoDriverStats に駆動モードを追加する。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoDriverStats {
    pub callbacks_processed: u64,
    pub input_xruns: u64,
    pub output_xruns: u64,
    pub faulted_slots: u32,
    pub clock_mode: IoClockMode,
}

/// 既存の AudioEngineStatus に駆動モードを追加する。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AudioEngineStatus {
    pub running: bool,
    pub sample_rate_hz: u32,
    pub block_size_frames: u32,
    pub estimated_latency_ms: f32,
    #[serde(default)]
    pub clock_mode: IoClockMode,
    #[serde(default)]
    pub howling_mode: HowlingProtectionMode,
    #[serde(default)]
    pub howling_tripped: bool,
    #[serde(default)]
    pub current_attenuation_db: f32,
}
```

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: マスター出力デバイスが利用可能な構成では、`PlatformAudioIoDriver` は `std::thread::sleep` 中間スレッドを起動せず、出力ハードウェアコールバック（または全二重コールバック）が直接 `AudioGraph::process_block` を駆動する。
- `I2`: マスター出力デバイスが存在しない仮想出力専用構成またはヘッドレス構成に限り、`PlatformAudioIoDriver` は `TimerFallback` モードを選択して周期駆動ループで `AudioGraph::process_block` を実行する。
- `I3`: 有効な物理入力とマスター物理出力に同一のデバイス UID が指定された場合、ドライバは `FullDuplexCallback` モードを選択し、その入力チャンネルに対して非同期入力 SPSC リングバッファを介さずに同一コールバック内で直接フレームを供給する。
- `I4`: `FullDuplexCallback` モードで同一デバイス入力以外の非同期入力（異種 UID 物理入力やアプリ音声など）が併用される場合、同一デバイス入力は直接渡しとしつつ、非同期入力は既存の SPSC リングバッファ経由で同じブロックへ統合される。
- `I5`: `OutputCallbackDirect` および `FullDuplexCallback` のオーディオコールバック内部で `AudioGraph::process_block` を実行する際、ヒープメモリの確保回数、解放回数、およびブロッキングロック取得回数はすべて 0 回である。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 物理モニター出力あり、かつ別 UID の物理入力ありで起動 | `OutputCallbackDirect` が選択され、中間スリープスレッドは起動しない | I1, I5 |
| 物理出力なし（仮想出力のみ）で起動 | `TimerFallback` が選択され、周期ループでブロック処理が進む | I2 |
| 物理入力とモニター出力が同一物理デバイス UID のみで起動 | `FullDuplexCallback` が選択され、入力 SPSC リングを経由せず同期処理される | I1, I3, I5 |
| 同一デバイス UID の入出力に加えて異種 UID 物理入力が有効 | `FullDuplexCallback` が選択され、同一デバイス入力は直接渡し、異種入力は SPSC リング経由で統合される | I3, I4, I5 |
| 直接駆動および全二重コールバックで 1 ブロック処理を実行 | `CountingAllocator` の確保回数、解放回数、およびロック取得回数がすべて 0 回である | I5 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: 自動テストにおいて、`OutputCallbackDirect`、`FullDuplexCallback`、および `TimerFallback` の 3 つの駆動モードが構成に応じて正しく選択され、`AudioGraph::process_block` が駆動されること。
- `A2`: `OutputCallbackDirect` および `FullDuplexCallback` のブロック処理において、ヒープ確保、ヒープ解放、およびブロッキングロック取得が 0 回であることを `CountingAllocator` で自動検証できること。
- `A3`: macOS CoreAudio 実装（`crates/voxid/src/io_macos.rs`）において、出力コールバック直接駆動ストリームおよび同一デバイス UID 時の全二重 `AUHAL` ストリームが実装され、全ターゲットのビルドと自動テストが成功すること。
- `A4`: macOS 実機（例: `Steinberg UR22mkII` 単体での全二重構成、および `UR22mkII` 入力と `FOSTEX USB AUDIO HP-A4` 出力の異種構成）において、音声入出力がクリックノイズや途切れなく動作することを人が確認できること。

## テスト設計

不変条件 `I1` から `I5` および受けいれ条件 `A1` から `A3` は、実ハードウェアに依存しないテストハーネスおよび `CountingAllocator` を用いた自動テストとして実装し、次のテスト名を付ける。

- `adr0022_i1_i5_a1_a2_direct_callback_drives_graph_without_sleep_or_alloc`: 模擬出力コールバックが `AudioGraph::process_block` を直接駆動し、中間スリープスレッドを生成せず、コールバック内のヒープ確保および解放が 0 回であることを検証する。
- `adr0022_i2_a1_virtual_only_uses_timer_fallback`: 物理出力が存在しない構成では `IoClockMode::TimerFallback` が選択され、周期ループでブロック処理が進行することを検証する。
- `adr0022_i3_i5_a1_a2_same_device_full_duplex_bypasses_input_ring_zero_alloc`: 入出力に同一物理デバイス UID を指定した場合に `IoClockMode::FullDuplexCallback` が選択され、入力 SPSC リングを経由せずに同期処理され、ヒープ確保および解放が 0 回であることを検証する。
- `adr0022_i4_a1_mixed_same_and_async_inputs_merge_in_full_duplex`: `FullDuplexCallback` 構成で同一デバイス入力と異種 UID 入力が混在する場合、双方の音声が同じ出力ブロックへ正しくミキシングされることを検証する。
- `adr0022_a3_macos_direct_and_full_duplex_stream_handles_missing_device`: macOS 向け直接駆動および全二重ストリームの初期化経路が不正または未接続のデバイス UID に対してパニックせず安全にエラーを返すことを検証する。

実機に依存する受けいれ条件 `A4` は、以下の手順で人が検証する。

1. macOS 実機にオーディオインターフェース（`Steinberg UR22mkII` 単体での全二重構成、および `UR22mkII` 入力と `FOSTEX USB AUDIO HP-A4` 出力の異種構成）を接続し、`voxid-gui` または `voxid run` を起動する。
2. `FullDuplexCallback` および `OutputCallbackDirect` の各構成において、マイク入力音声がモニター出力からクリックノイズや音途切れなく再生されることを確かめる。

## トレードオフ

出力ハードウェアコールバック内で直接 `AudioGraph::process_block` を実行する方式は、中間スレッドと出力リングバッファを廃止できるため最小遅延を達成できる一方で、コールバックの実行時間予算がハードウェア周期に厳格に縛られる。
しかし、ゼロアロケーションとロックフリーの原則をコールバック内で徹底することで、後続のバッファ長制御やリアルタイムスケジューリング施策を安全に積み上げられる基盤を先に確立する。

また、同一物理デバイス UID の場合にのみ入力 SPSC リングを省略して全二重 `AUHAL` で処理する設計は、異なる USB デバイスを組み合わせた場合の柔軟性を保ちながら、単一インターフェース使用時の遅延を最小化できる。
異種デバイス混在時に生じる長期的なクロックドリフトへの動的補正は本 ADR では扱わず、[ADR 0025](0025-adaptive-asrc-for-async-inputs.md) の適応型 ASRC へ委ねる。

## 参考文献

- `[1]` Apple Inc., *Audio Unit Hosting Guide for iOS / Core Audio HAL* (`kAudioUnitSubType_HALOutput`, `kAudioOutputUnitProperty_EnableIO`, `AudioUnitRender`), Apple Developer Documentation, https://developer.apple.com/documentation/audiotoolbox
- `[2]` PipeWire Project, *PipeWire Documentation — Streams* (`pw_stream`), https://docs.pipewire.org/page_streams.html
- [voxid のオーディオ遅延削減方法に関する調査](../research/2026-12-17-latency-reduction.md)
- [ADR 0015: リアルタイム音声入出力ランタイムとファイル音源入力（ループおよびワンショット）](0015-realtime-audio-io-and-file-sources.md)
- [ADR 0017: 組み込みプロファイラおよびテレメトリ基盤の設計](0017-embedded-profiler-and-telemetry.md)
- [ADR 0025: 非同期入力のクロックドリフトに対する適応型 ASRC 制御](0025-adaptive-asrc-for-async-inputs.md)
