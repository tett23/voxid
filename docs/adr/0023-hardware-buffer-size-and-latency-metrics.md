# ADR 0023: ハードウェアバッファサイズ制御と実測推定遅延の可視化

Status: accepted-pending

## 文脈

現在の `voxid` では、設定ファイル上のバッファサイズ指定がネイティブのオーディオ I/O 層へ正しく伝播しておらず、実デバイスの遅延も可視化されていない。
[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `AudioSettings::buffer_frames` は既定値 `256` を持つが、`VoxidConfig::validate` は範囲や 2 の累乗制約を検査していない。
さらに、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) は `PlatformAudioIoDriver::new(128)` のように固定値 `128` でドライバを初期化しており、利用者が `config.toml` で `64` や `256` を指定しても無視される。

また、macOS CoreAudio や Linux PipeWire のハードウェアバッファサイズを設定し読み戻す処理と、デバイス固有の遅延指標を取得する仕組みが未実装である。
そのため、GUI 上部バーの推定遅延表示は設定上のフレーム数のみをサンプルレートで割った理論値にとどまり、ドライバやハードウェアの実際の遅延が反映されていない。
加えて、GUI からバッファサイズを切り替えて安全にオーディオエンジンを再初期化する手段も存在しない。

したがって本 ADR では、[調査記録](../research/2026-12-17-latency-reduction.md) の施策 2 を独立した機能単位として切り出し、`AudioSettings::buffer_frames` の検証とプラットフォーム適用、`DeviceLatencyMetrics` による実測推定遅延の算出と GUI 表示、および変更時の安全な再初期化手順を定める。

## 調査した事項

現在の `.worktrees/adr-proposals` ワークツリーにおけるソースコードと関連 ADR を確認し、以下の事実を把握した。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)（181 行目から 184 行目、576 行目から 584 行目、633 行目から 643 行目）では、`AudioSettings::buffer_frames` の既定値が `256` であり、[crates/voxid/tests/config.rs](../../crates/voxid/tests/config.rs)（18 行目）も `256` を前提にテストしている。`ValidationError`（422 行目から 438 行目）には `buffer_frames` 用のバリアントが存在しない。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（191 行目）は `PlatformAudioIoDriver::new(128)` を呼び出している。一方、[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs)（122 行目から 123 行目）は `runtime.config().audio.buffer_frames.max(64)` を渡している。
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)（217 行目から 368 行目）の `PlatformAudioIoDriver` は `block_frames` を受け取るが、`MacOsInputStream::open` と `MacOsOutputStream::open` へ `block_frames` を渡していない。
- [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)（15 行目から 45 行目、406 行目から 642 行目）は `AUHAL` ユニットを開くものの、`kAudioDevicePropertyBufferFrameSize` の設定および `kAudioDevicePropertyLatency` と `kAudioDevicePropertySafetyOffset` の取得を行っていない。
- [crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs)（25 行目から 70 行目）の `PipeWireBackend` は `MemoryAudioBackend` 上のスタブ実装であり、実 PipeWire のストリーム生成および `clock.quantum` や `PW_KEY_NODE_LATENCY` の設定はまだ存在しない。
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)（227 行目から 239 行目）と [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（349 行目から 371 行目）は `AudioEngineStatus::estimated_latency_ms` を `(frames as f32) * 1000.0 / (sr as f32)` のみで計算している。[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（1661 行目から 1671 行目）の `render_top_bar` はその値を `ACTIVE | 48000 Hz | 256 frames | 5.3 ms` の形式で表示している。
- [ADR 0022](0022-callback-driven-low-latency-audio-io.md)（`Status: proposed`）は、コールバック直接駆動や `AudioWorkgroup` と合わせて `DeviceLatencyMetrics` の導入を提案している。本 ADR は、そのうちバッファサイズ制御と実測遅延可視化の部分を単独でも実装および検証できる単位として定義する。

なお、実機（`Steinberg UR22mkII` と `FOSTEX USB AUDIO HP-A4`）における `kAudioDevicePropertyLatency` と `kAudioDevicePropertySafetyOffset` の実数値は本 ADR 起案時点で未計測である。

## 実装すること

本 ADR では、ハードウェアバッファサイズの最適化と実測推定遅延の可視化のため、次の 4 点を実装する。

### 1. `AudioSettings::buffer_frames` の検証と GUI からの切替

`AudioSettings::buffer_frames` の有効範囲を `64` 以上 `4096` 以下の 2 の累乗値（`64`、`128`、`256`、`512`、`1024`、`2048`、`4096`）に制限し、`VoxidConfig::validate` で検証する。
既存の設定ファイルと [crates/voxid/tests/config.rs](../../crates/voxid/tests/config.rs) との互換性を保つため、`AudioSettings::default()` の既定値は `256` を維持する。
範囲外または 2 の累乗でない値が指定された場合は、`ValidationError::InvalidBufferFrames { buffer_frames }` を返して拒否する。

`GuiEngineBridge` の初期化経路にある固定値 `128` を廃止し、`config.audio.buffer_frames` を `PlatformAudioIoDriver` へ渡す。
GUI 上部バー（`render_top_bar`）には、プリセット（`64`、`128`、`256`、`512` フレーム）からバッファサイズを選択できるコントロールを追加する。

### 2. プラットフォーム層のバッファサイズ適用と遅延指標取得

macOS CoreAudio 実装（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)）では、ストリーム開始時に `AudioObjectSetPropertyData` で対象デバイスの `kAudioDevicePropertyBufferFrameSize` に要求フレーム数を設定する。
設定直後に `AudioObjectGetPropertyData` で実際の適用フレーム数（`actual_buffer_frames`）を読み戻し、ドライバによる丸めやクランプを検知する。
さらに、`kAudioDevicePropertyLatency`（`device_latency_frames`）と `kAudioDevicePropertySafetyOffset`（`safety_offset_frames`）を取得する。
入力側と出力側の双方が存在する構成では、出力側（モニター出力先）の値を基準としつつ、全二重または入出力それぞれの遅延を `DeviceLatencyMetrics` へ格納する。

Linux PipeWire 実装（`crates/voxid-pipewire` および Linux 向け `PlatformAudioIoDriver` 経路）では、ストリーム接続時に `clock.quantum` または `PW_KEY_NODE_LATENCY`（例: `"64/48000"`）で要求バッファサイズを指定し、ネゴシエートされた実クオンタムとノード遅延を `DeviceLatencyMetrics` へマップする契約を定める。
現時点で実 PipeWire デーモン接続はスタブ実装であるため、実ストリーム導入までの間は要求値を `actual_buffer_frames` とし、デバイス遅延およびセーフティオフセットを `0` として扱う。

### 3. `DeviceLatencyMetrics` による実測推定遅延の算出と GUI 表示

`DeviceLatencyMetrics` の各フィールドを合算し、`AudioEngineStatus::estimated_latency_ms` を `(actual_buffer_frames + device_latency_frames + safety_offset_frames + graph_latency_frames) * 1000.0 / sample_rate_hz.max(1)` で算出する。
`IoDriverStats` および `AudioEngineStatus` に `latency_metrics: DeviceLatencyMetrics` を追加し、GUI の `render_top_bar` は `estimated_latency_ms` を表示するとともに、ツールチップまたは詳細ラベルで `buffer`、`device`、`safety`、`graph` のフレーム内訳を確認できるようにする。

### 4. リアルタイムスレッド外での安全な再初期化

GUI からバッファサイズが変更されたとき、実行中のオーディオコールバック内でバッファの再確保やデバイスの再オープンを行ってはならない。
`GuiEngineBridge`（または制御プレーン）は、UI イベントを契機としてリアルタイムスレッド外の制御スレッド上で以下の順序で再初期化を行う。

1. 新しい `buffer_frames` を `VoxidConfig::validate` で検証する。
2. `AudioIoDriver::stop` を呼び出してプラットフォームストリームとドライバスレッドを停止し、所有する `AudioGraph` を回収する。
3. 回収した `AudioGraph` のブロックサイズと `config.audio.buffer_frames` を更新し、設定ファイルを保存する。
4. `PlatformAudioIoDriver::new(buffer_frames)` と `start_with_config` により新しいハードウェアバッファサイズでストリームを再開し、`AudioEngineStatus` を更新する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- 中間スリープスレッドの廃止およびハードウェアコールバック直接駆動への移行、ならびに `AudioWorkgroup` 参加は、[ADR 0022](0022-callback-driven-low-latency-audio-io.md) で扱う。
- 異種クロック間の適応型リサンプリング（ASRC）は、[ADR 0025](0025-adaptive-asrc-for-async-inputs.md) で扱う。
- オーディオストリームを停止せずに稼働中のバッファサイズをホットスワップする機能は実装しない。
- WASM ブラウザデモの Web Audio Worklet 固定クオンタム（`128` サンプル）の変更は対象外とする。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)、および [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) に追加または拡張する型を以下に定義する。

```rust
/// ハードウェアおよびグラフから収集した遅延内訳（フレーム単位）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct DeviceLatencyMetrics {
    pub actual_buffer_frames: u32,
    pub device_latency_frames: u32,
    pub safety_offset_frames: u32,
    pub graph_latency_frames: u32,
}

impl DeviceLatencyMetrics {
    /// 指定されたサンプルレート（Hz）から総推定遅延（ms）を算出する。
    #[must_use]
    pub fn total_latency_ms(self, sample_rate_hz: u32) -> f32 {
        let sr = sample_rate_hz.max(1) as f64;
        let total_frames = u64::from(self.actual_buffer_frames)
            + u64::from(self.device_latency_frames)
            + u64::from(self.safety_offset_frames)
            + u64::from(self.graph_latency_frames);
        ((total_frames as f64) * 1000.0 / sr) as f32
    }
}
```

`AudioSettings` の検証失敗を表すため、`ValidationError` に次のバリアントを追加する。

```rust
pub enum ValidationError {
    // 既存のバリアントは省略
    InvalidBufferFrames { buffer_frames: u32 },
}
```

`IoDriverStats` と `AudioEngineStatus` には、`latency_metrics` フィールドを追加する。
IPC および設定データの後方互換性を保つため、`AudioEngineStatus::latency_metrics` には `#[serde(default)]` を付与する。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoDriverStats {
    pub callbacks_processed: u64,
    pub input_xruns: u64,
    pub output_xruns: u64,
    pub faulted_slots: u32,
    pub latency_metrics: DeviceLatencyMetrics,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AudioEngineStatus {
    pub running: bool,
    pub sample_rate_hz: u32,
    pub block_size_frames: u32,
    pub estimated_latency_ms: f32,
    #[serde(default)]
    pub latency_metrics: DeviceLatencyMetrics,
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

- `I1`: `AudioSettings::buffer_frames` は `64` 以上 `4096` 以下の 2 の累乗値（`64`、`128`、`256`、`512`、`1024`、`2048`、`4096`）のみが `VoxidConfig::validate` で受理され、それ以外の値は `ValidationError::InvalidBufferFrames` として拒否される。
- `I2`: `GuiEngineBridge` および `voxid run` が `PlatformAudioIoDriver` を起動するときは、固定値ではなく `VoxidConfig::audio.buffer_frames` の値をブロックフレーム数として渡す。
- `I3`: ハードウェアストリームの開始後、`DeviceLatencyMetrics::actual_buffer_frames` は要求値ではなくデバイスから読み戻した実適用フレーム数を保持し、読み戻しまたは遅延プロパティの取得に失敗した場合でもパニックせず安全なフォールバック値（要求フレーム数、`device_latency_frames = 0`、`safety_offset_frames = 0`）を返す。
- `I4`: `AudioEngineStatus::estimated_latency_ms` は `DeviceLatencyMetrics::total_latency_ms(sample_rate_hz)` の式に従って算出される非負の有限値である。
- `I5`: 稼働中に `buffer_frames` を変更するときは、リアルタイムオーディオスレッド外の制御プレーンで `AudioIoDriver::stop` によりストリームを停止して `AudioGraph` を回収した後に新設定で再起動し、稼働中のオーディオコールバック内でバッファの再確保を行わない。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `buffer_frames = 64` および `4096` を検証する | `VoxidConfig::validate` が `Ok(())` を返す | I1 |
| `buffer_frames = 0`、`32`、`100`、`8192` を検証する | `Err(ValidationError::InvalidBufferFrames { buffer_frames })` が返る | I1 |
| `config.audio.buffer_frames = 64` で `GuiEngineBridge` または `voxid run` を起動する | `PlatformAudioIoDriver` のブロックフレーム数が `64` になる | I2 |
| デバイスが要求 `64` に対して `128` フレームを適用して返した場合 | `DeviceLatencyMetrics::actual_buffer_frames` が `128` になる | I3 |
| 不正なデバイス ID やプロパティ未対応環境で遅延指標を取得した場合 | パニックせず、要求フレーム数および遅延 `0` のフォールバック値が返る | I3 |
| `sample_rate_hz = 48000`、`actual_buffer = 64`、`device_latency = 48`、`safety_offset = 16`、`graph_latency = 0` | `estimated_latency_ms` が `2.6666...` ms（合計 `128` フレーム換算）になる | I4 |
| `sample_rate_hz = 0` が渡された場合 | ゼロ除算を起こさず非負の有限値が返る | I4 |
| 稼働中に GUI から `buffer_frames` を `256` から `64` へ切り替えた場合 | 制御スレッドで `stop` 後に `64` フレームで再起動し、コールバック内の再確保が発生しない | I5 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: `VoxidConfig::validate` が `64..=4096` の 2 の累乗値のみを受理し、不正値を `ValidationError::InvalidBufferFrames` で拒否すること。
- `A2`: `GuiEngineBridge` および `voxid run` が `config.audio.buffer_frames` を使用してドライバを起動し、GUI 上部バーの切替操作（`64` / `128` / `256` / `512`）によりリアルタイムスレッド外で安全にストリームを再初期化できること。
- `A3`: macOS CoreAudio 実装（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)）で `kAudioDevicePropertyBufferFrameSize` の設定と読み戻しおよび `kAudioDevicePropertyLatency` と `kAudioDevicePropertySafetyOffset` の取得が行われ、Linux PipeWire 経路の `clock.quantum` / `PW_KEY_NODE_LATENCY` 契約とあわせて `DeviceLatencyMetrics` 経由で `AudioEngineStatus::estimated_latency_ms` が更新されること。
- `A4`: macOS 実機（例: `Steinberg UR22mkII` または `FOSTEX USB AUDIO HP-A4`）上で GUI 上部バーからバッファサイズを `64`、`128`、`256`、`512` に切り替え、実測推定遅延の表示値が追従すること、および `64` / `128` フレーム時に意図しないクラッシュや著しい音切れが起きないことを人が確認できること。

## テスト設計

不変条件 `I1` から `I5` および受けいれ条件 `A1` から `A3` は、実ハードウェアに依存しない単体テストおよび統合テストとして実装し、次のテスト名を付ける。

- `adr0023_i1_a1_validates_power_of_two_buffer_frames_in_range`: `64`、`128`、`256`、`512`、`1024`、`2048`、`4096` が受理され、`0`、`32`、`63`、`100`、`5000`、`8192` が `ValidationError::InvalidBufferFrames` で拒否されることを検証する。
- `adr0023_i2_a2_bridge_and_driver_respect_config_buffer_frames`: `config.audio.buffer_frames = 64` の設定で `GuiEngineBridge`（またはテスト用ドライバ起動経路）を実行し、ハードコード値 `128` ではなく `64` フレームで初期化されることを検証する。
- `adr0023_i3_a3_device_latency_metrics_clamps_and_handles_invalid_device`: デバイスが要求値と異なるバッファサイズを返した場合に実適用値が採用されること、および不正デバイス ID に対してパニックせずフォールバック値を返すことを検証する。
- `adr0023_i4_a3_estimated_latency_ms_sums_device_safety_and_graph_frames`: `DeviceLatencyMetrics::total_latency_ms` および `AudioEngineStatus::estimated_latency_ms` が `actual_buffer_frames`、`device_latency_frames`、`safety_offset_frames`、`graph_latency_frames` を合算し、`sample_rate_hz = 0` でも非負有限値を返すことを検証する。
- `adr0023_i5_a2_buffer_size_change_reinitializes_outside_rt_thread`: 稼働中のドライバに対して `buffer_frames` を `256` から `64` へ変更したとき、制御スレッド上で `stop` と `start` が順に完了し、処理中のブロックに途中変更やパニックが起きないことを検証する。

実機に依存する受けいれ条件 `A4` は、以下の手順で人が検証する。

1. macOS 実機にオーディオインターフェースを接続し、`voxid-gui` を起動する。
2. GUI 上部バーのバッファサイズ切替 UI から `512`、`256`、`128`、`64` を順に選択し、各設定で上部バーに表示されるフレーム数と `estimated_latency_ms`（および詳細内訳）が更新されることを確かめる。
3. `64` および `128` フレーム設定で音声を入力およびモニター出力し、音切れやノイズが許容範囲内であることを確かめる。

## トレードオフ

バッファサイズを `64` フレームや `128` フレームへ下げると片道遅延を `1.33 ms`〜`2.67 ms` まで短縮できる一方で、1 ブロックあたりの CPU 処理時間予算が厳しくなり、音切れ（xrun）のリスクが高まる。
そのため、`AudioSettings::default()` は安全な `256` フレームを維持し、利用者が環境と用途に応じて GUI から `64` / `128` / `256` / `512` を選択できる構成とした。

また、バッファサイズ変更時のホットスワップを見送り、ストリームの停止と再起動によって切り替える方式を選んだ。
再起動方式では切り替えの瞬間に数十ミリ秒の無音区間が生じるものの、オーディオコールバック内部での動的メモリ再確保や状態遷移の複雑さを排除し、ゼロアロケーション保証を保てる。

## 参考文献

- [1] Apple Inc., *Core Audio Properties* (`kAudioDevicePropertyBufferFrameSize`, `kAudioDevicePropertyLatency`, `kAudioDevicePropertySafetyOffset`), Apple Developer Documentation, https://developer.apple.com/documentation/coreaudio
- [2] PipeWire Project, *PipeWire Documentation — Performance & Latency* (`clock.quantum`, `PW_KEY_NODE_LATENCY`), https://docs.pipewire.org/page_performance.html
- [voxid のオーディオ遅延削減方法に関する調査](../../docs/research/2026-12-17-latency-reduction.md)
- [ADR 0022: ハードウェアコールバック直接駆動とリアルタイムスケジューリングによる低遅延オーディオ I/O](0022-callback-driven-low-latency-audio-io.md)
- [ADR 0025: 異種クロック入力間の適応型サンプルレート追従 (ASRC) と最小リング充填量の維持](0025-adaptive-asrc-for-async-inputs.md)
