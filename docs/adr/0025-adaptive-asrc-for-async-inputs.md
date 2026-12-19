# ADR 0025: 異種クロック入力間の適応型サンプルレート追従 (ASRC) と最小リング充填量の維持

Status: superseded-pending [{"part":"無フェード discard_frames と xrun 時ゼロクリア","by":["docs/adr/0183-capture-ring-crossfade-and-asrc-burst-smoothing.md"],"kind":"replace"}]

## 文脈

[ADR 0013](0013-physical-device-app-and-system-audio-capture.md) と [ADR 0015](0015-realtime-audio-io-and-file-sources.md) により、物理入力デバイス（`PhysicalDevice`）、アプリケーション音声（`Application`）、およびシステム音声（`SystemAudio`）を `CaptureProducer` とロックフリー SPSC リングバッファ（`OwnedSharedRing`）経由で `CaptureBridgePool` へ渡し、`AudioEngineRuntime` で処理する構造が導入された。

しかし、入力デバイスとモニター出力デバイスが別々のハードウェアクロックを持つ場合、各機器の水晶発振子には数十 ppm 程度の周波数差（クロックドリフト）が存在する。
たとえば、`Steinberg UR22mkII`（44.1 kHz）で音声を入力し、`FOSTEX USB AUDIO HP-A4`（44.1 kHz または 48 kHz）でモニター出力する場合、両デバイスのクロックは同期していない。
現在の `CaptureProducer` は固定の公称比率のみで線形リサンプリングを行い、リングバッファの充填残量を監視していない。

その結果、入力側クロックが出力側より速い場合はリング残量が時間とともに増えて遅延が肥大化し、やがてオーバーラン（バッファ溢れによる xrun）を起こす。
逆に、入力側クロックが出力側より遅い場合はリング残量が枯渇し、定期的なアンダーラン（バッファ不足による xrun）で音切れが発生する。
さらに、起動直後やオーバーラン直後にリング内へ過剰なフレームが滞留した場合、その余剰遅延が定常運転中も解消されない。

したがって本 ADR は、異種クロック入力間のクロックドリフトを吸収してリング残量を最小限の目標充填レベル付近に保ち、遅延の肥大化と xrun を防ぐ適応型サンプルレート追従（ASRC: Asynchronous Sample Rate Conversion）の仕様を定める。

## 調査した事項

現在のワークツリー内のコードと調査文書を確認し、以下の事実を把握した。

- [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs) の `CaptureProducer`（48 行目）は `ring`、`source_sample_rate_hz`、`phase`、および `prev_frame` のみを保持している。`push_stereo_frames`（65 行目）は `source_sample_rate_hz == 48_000` のときリサンプリングを行わず、異なる場合のみ固定ステップ `source_sample_rate_hz / 48_000` で線形補間する。そのため、48,000 Hz の異種クロック機器間ではドリフトを補正できず、44.1 kHz の機器でも公称値からのずれを補正できない。
- [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs) の `CaptureSlotConfig`（25 行目）は `id`、`source_sample_rate_hz`、および `ring_capacity_frames` のみを持ち、目標充填フレーム数の設定を持たない。`CaptureBridgePool::process_graph_block`（242 行目）と `process_runtime_block`（277 行目）も、リング残量の監視や過剰滞留の破棄を行わない。
- [crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs) の `SharedRingHeader`（16 行目）は `write_pos`、`read_pos`、および `xrun_count` をアトミック変数として持つ。`SharedRing`（36 行目）は `write_pos - read_pos` で充填フレーム数を O(1) かつロックフリーで計算できるが、現在の充填量を返す公開メソッドや、コンシューマ側が過剰滞留分を読み捨てるメソッドを持たない。
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) の `PlatformAudioIoDriver::start_with_config`（254〜265 行目）は、各入力スロットに `ring_capacity_frames = n * 16`（`n` はブロックフレーム数、既定 `128` のとき `2048` フレーム）を割り当てている。
- [docs/research/2026-12-17-latency-reduction.md](../research/2026-12-17-latency-reduction.md) は、異種クロック間の非同期リングにおいて目標充填レベル（例: 2 ブロック分）を設定し、微小なリサンプリング率調整で滞留を抑制する手法を優先課題として挙げている。

なお、実機（`Steinberg UR22mkII` と `FOSTEX USB AUDIO HP-A4`）における実際のクロックドリフト量（ppm）、長時間連続稼働時の xrun 発生率、および微小ピッチ変化の聴感上の影響は本ワークツリーでは未確認である。
これらは受けいれ条件の実機検証で確認する。

## 実装すること

本 ADR では、異種クロック入力の遅延肥大化と xrun を防ぐため、次の 4 点を実装する。

### 1. 目標充填レベル (`target_fill_frames`) とリング操作の拡張

各キャプチャスロットに目標充填レベル `target_fill_frames`（単位: フレーム）を導入する。
既定値は出力ブロック長の 2 倍（`2 * block_frames`）とし、1 ブロック分の OS スケジューリングジッタとコールバック位相ずれを吸収しつつ遅延を最小限に抑える。
安全のため、`target_fill_frames` は `block_frames` 以上かつ `ring_capacity_frames / 2` 以下にクランプし、`high_watermark_frames` も `ring_capacity_frames` 以下にクランプする。

`SharedRing`（および `OwnedSharedRing`）には、現在のリング充填量を返す `available_frames(&self) -> usize` と、コンシューマ側が過剰滞留分を破棄して `read_pos` を進める `discard_frames(&self, frames: usize) -> usize` を追加する。
`discard_frames` はコンシューマスレッドからのみ呼び出し、`read_pos` のみを更新するため、SPSC リングの単一書き込み制約（プロデューサが `write_pos`、コンシューマが `read_pos` を管理する制約）を保つ。

### 2. 適応型サンプルレート追従 (ASRC) と PI 制御

`CaptureProducer` は `push_stereo_frames` の呼び出しごとに `view.available_frames()` から現在の充填量 `fill_frames` を観測し、目標との誤差 `error` を算出する。
コールバック周期のジッタによる過剰な周波数揺れを防ぐため、誤差は指数移動平均（EMA）で平滑化したうえで比例積分（PI）制御へ入力する。

```text
error          = fill_frames as f64 - target_fill_frames as f64
smoothed_error = ema_alpha * error + (1.0 - ema_alpha) * smoothed_error
integral       = clamp(integral + smoothed_error, -max_integral, +max_integral)
raw_adjust     = kp * smoothed_error + ki * integral
rate_adjust    = clamp(raw_adjust, -max_rate_adjust, +max_rate_adjust)
step           = (source_sample_rate_hz as f64 / 48_000.0) * (1.0 + rate_adjust)
```

ここで `fill_frames` が `target_fill_frames` より大きい場合（入力側が速くリングが溜まっている場合）、`rate_adjust` は正になる。
`step` が大きくなると線形補間の読み出し進み幅が増え、同じ入力フレーム数から生成される 48,000 Hz 側への書き込みフレーム数が減少するため、リング残量は目標値へ引き戻される。
逆に `fill_frames` が小さい場合、`rate_adjust` は負になり、書き込みフレーム数が増加して枯渇を防ぐ。

ASRC が有効（`enabled = true`）な場合、`CaptureProducer` は `source_sample_rate_hz == 48_000` のときも固定コピー経路を使わず、上記の `step` を用いた線形補間経路を通る。
補正幅の上限 `max_rate_adjust` の既定値は `0.0005`（`±0.05%`、すなわち `±500 ppm`）とし、一般的な USB オーディオ機器の水晶発振子誤差（±20〜100 ppm）を十分に吸収しつつ、音程変化を約 0.86 セント以内に抑える。
また、積分項 `integral` は `[-max_integral, +max_integral]` でクランプし、積分器の過大な蓄積を防ぐアンチワインドアップを行う。

### 3. 初期起動時およびオーバーラン時の過剰滞留リセット

起動直後に OS キャプチャスレッドがコンシューマより先に複数ブロックを書き込んだ場合や、一時的なシステム負荷によりオーバーランが発生した場合は、PI 制御だけでは過剰滞留の解消に時間がかかる。
そのため、`CaptureBridgePool` のコンシューマ側（`process_graph_block` および `process_runtime_block`）に過剰滞留リセットを導入する。

コンシューマ側は各スロットの初回読み出し時、または `avail > high_watermark_frames`（既定値: `target_fill_frames + 2 * block_frames`）を検知したとき、`avail - target_fill_frames` フレームを `SharedRing::discard_frames` で読み捨ててから当ブロックの `n` フレームを読み出す。
これにより、初期起動時やオーバーラン復帰時であっても、次ブロックの時点でリング残量は `target_fill_frames` 付近へ即座に戻る。
また、プロデューサ側も `xrun_count` の増加を検知した際は、平滑化誤差 `smoothed_error` と積分器 `integral` の過剰な蓄積をリセット（ゼロクリア）し、復帰直後の逆方向オーバーシュートを防ぐ。

### 4. ゼロアロケーションおよびロックフリー保証

ASRC の状態（`smoothed_error`、`integral`、`rate_adjust`、`last_xrun_count`、`phase`、`prev_frame`）と設定（`target_fill_frames`、`max_rate_adjust` 等）は、すべて固定サイズのプリミティブ型として `CaptureProducer` および `CaptureSlot` 内に保持する。
これにより、プロデューサ側（OS キャプチャコールバック）とコンシューマ側（オーディオスレッド）の双方で、ヒープ確保、ヒープ解放、およびブロッキングロックを 0 回に保つ。
この保証は `voxid::profiler::alloc::CountingAllocator` を用いた自動テストで検証する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- 高次多項式補間（Sinc 補間、Hermite 補間等）や補間フィルタ次数の GUI 設定は実装しない（既存の線形補間を拡張し、将来の補間カーネル差し替えを妨げない構成にとどめる）。
- 出力側デバイス（`OutputTargetKind::PhysicalDevice`）の非同期出力リングに対する ASRC は実装しない。
- 単一デバイスの全二重 `AUHAL` 統合や出力ハードウェアコールバックによる `AudioGraph` 直接駆動は、別 ADR で設計する。

## 型とデータ構造

`crates/voxid/src/capture.rs` および `crates/voxid/src/backend/ring.rs` に追加および拡張する型とメソッドを以下に定義する。

```rust
/// 適応型サンプルレート追従 (ASRC) の制御パラメータ。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AsrcConfig {
    /// ASRC を有効にするか（既定値: true）。
    pub enabled: bool,
    /// 目標リング充填フレーム数（既定値: 2 * block_frames）。
    pub target_fill_frames: usize,
    /// 過剰滞留リセットを発動する上限しきい値（既定値: target_fill_frames + 2 * block_frames）。
    pub high_watermark_frames: usize,
    /// 充填誤差の平滑化に用いる EMA 係数（既定値: 0.05）。
    pub ema_alpha: f64,
    /// PI 制御の比例ゲイン（既定値: 1.0e-6）。
    pub kp: f64,
    /// PI 制御の積分ゲイン（既定値: 2.0e-8）。
    pub ki: f64,
    /// 積分項の絶対値上限（アンチワインドアップ用、既定値: 25_000.0）。
    pub max_integral: f64,
    /// レート補正幅の絶対値上限（既定値: 0.0005 = ±0.05%）。
    pub max_rate_adjust: f64,
}

impl AsrcConfig {
    /// ブロックフレーム数とリング容量から安全な既定設定を生成する。
    #[must_use]
    pub fn for_block_frames(block_frames: usize, ring_capacity_frames: usize) -> Self;
}

/// CaptureSlotConfig に ASRC 設定を追加する。
#[derive(Debug, Clone, PartialEq)]
pub struct CaptureSlotConfig {
    pub id: String,
    pub source_sample_rate_hz: u32,
    pub ring_capacity_frames: usize,
    pub asrc: AsrcConfig,
}
```

`AsrcConfig` の各既定値において、`max_integral * ki = 25_000.0 * 2.0e-8 = 0.0005` となり、積分項単体でも補正上限 `±0.05%` に整合する。
`CaptureProducer` は固定サイズフィールドとして以下を保持し、`current_rate_adjust(&self) -> f64` で現在の補正率を観測可能にする。

```rust
pub struct CaptureProducer {
    ring: Arc<OwnedSharedRing>,
    source_sample_rate_hz: u32,
    asrc: AsrcConfig,
    phase: Cell<f64>,
    prev_frame: Cell<StereoFrame>,
    smoothed_error: Cell<f64>,
    integral: Cell<f64>,
    rate_adjust: Cell<f64>,
    last_xrun_count: Cell<u64>,
}
```

`SharedRing`（`crates/voxid/src/backend/ring.rs`）には次の 2 メソッドを追加する。

```rust
impl<'a> SharedRing<'a> {
    /// 現在リング内に蓄積されている読み出し可能フレーム数を返す。
    #[must_use]
    pub fn available_frames(&self) -> usize;

    /// コンシューマ側で先頭から最大 `frames` フレームを読み捨て、実際に破棄した数を返す。
    pub fn discard_frames(&self, frames: usize) -> usize;
}
```

`PlatformAudioIoDriver::start_with_config`（`crates/voxid/src/io.rs`）では、各入力の `CaptureSlotConfig` 構築時に `AsrcConfig::for_block_frames(n, ring_capacity)` を設定し、`target_fill_frames = 2 * n` を与える。

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `CaptureProducer::current_rate_adjust()` が返す補正率 `rate_adjust` は、任意のリング充填量および誤差履歴に対して常に閉区間 `[-asrc.max_rate_adjust, +asrc.max_rate_adjust]` の範囲内に収まる。
- `I2`: 同一クロック（0 ppm ドリフト）の入力が定常周期で供給されるとき、リング残量は `target_fill_frames ± block_frames` の範囲に維持され、`xrun_count` は `0` のままである。
- `I3`: ±100 ppm のクロックドリフトを含む入力を連続供給した場合、PI 制御の追従によりリング残量は `target_fill_frames ± block_frames` の範囲に収束して維持され、定常運転中の `xrun_count` は増加しない。
- `I4`: 初期起動時またはオーバーラン発生後にリング残量が `high_watermark_frames` を超えた場合、コンシューマ側の次のブロック読み出し時に過剰滞留フレームが `discard_frames` で破棄され、読み出し後のリング残量は `target_fill_frames ± block_frames` の範囲へ復帰する。
- `I5`: `CaptureProducer::push_stereo_frames`、`CaptureProducer::push_interleaved_frames`、`CaptureBridgePool::process_graph_block`、および `CaptureBridgePool::process_runtime_block` の呼び出し中、ヒープ確保回数、ヒープ解放回数、およびブロッキングロック取得回数はすべて `0` 回である。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 同一クロック（0 ppm ドリフト）で 48,000 Hz 入力を定常供給 | `rate_adjust` は 0 付近に保たれ、リング残量は `target_fill_frames ± block_frames` に維持され、`xrun_count == 0` である | I1, I2 |
| +100 ppm ドリフト（入力側が速い）で 44,100 Hz または 48,000 Hz 入力を長時間連続供給 | `rate_adjust` が正側（`+0.0001` 前後）へ追従し、リング残量は `target_fill_frames ± block_frames` に収束して `xrun_count` は増加しない | I1, I3 |
| -100 ppm ドリフト（入力側が遅い）で 44,100 Hz または 48,000 Hz 入力を長時間連続供給 | `rate_adjust` が負側（`-0.0001` 前後）へ追従し、リング残量は `target_fill_frames ± block_frames` に収束して `xrun_count` は増加しない | I1, I3 |
| 過大なドリフトまたは極端な充填誤差（例: +2000 ppm 相当の連続蓄積） | `rate_adjust` は `+max_rate_adjust`（`+0.0005`）でクランプされ、上限を超えない | I1 |
| 初期起動時にコンシューマ開始前へ `8 * block_frames` 分を先行蓄積してから読み出し | 初回読み出し時に過剰滞留分が破棄され、リング残量が `target_fill_frames ± block_frames` へリセットされる | I4 |
| オーバーラン発生により `avail > high_watermark_frames` となった状態からの次ブロック読み出し | `discard_frames` により過剰分が破棄され、次ブロック処理後の残量が `target_fill_frames ± block_frames` へ復帰する | I4 |
| ASRC 有効状態で 44,100 Hz と 48,000 Hz の両スロットを `CountingAllocator` 計測下で処理 | プロデューサ側とコンシューマ側の双方で `thread_alloc_count() == 0` かつ `thread_dealloc_count() == 0` である | I5 |

## 受けいれ条件

- `A1`: 合成入力を用いた長時間シミュレーションテスト（0 ppm、+100 ppm、-100 ppm の各条件で 60 秒相当以上のブロックを処理）において、収束後のリング残量が `target_fill_frames ± block_frames` 以内に維持され、定常区間の `xrun_count` 増分が `0` であること。
- `A2`: `CountingAllocator` をグローバルアロケータとして有効化した単体テストにおいて、ASRC 稼働中のプロデューサ側およびコンシューマ側のヒープ確保回数と解放回数がともに `0` 回であることが確認できること。
- `A3`: macOS 実機（`Steinberg UR22mkII` を入力、`FOSTEX USB AUDIO HP-A4` をモニター出力に設定）で 10 分以上連続稼働させ、遅延の増加や定期的な xrun が発生しないこと（実機手動確認）。

## テスト設計

自動テストは `crates/voxid/tests/adr0025_adaptive_asrc.rs` および `crates/voxid/tests/adr0025_realtime_alloc.rs` に配置し、不変条件および受けいれ条件に対応する次のテストを実装する。

- `adr0025_i1_rate_adjust_clamped_within_bounds`: 極端なリング充填誤差（全満杯および完全空）を与え続けても、`CaptureProducer::current_rate_adjust()` が常に `[-max_rate_adjust, +max_rate_adjust]` に収まることを検証する。
- `adr0025_i2_a1_zero_ppm_maintains_target_fill_without_xruns`: 0 ppm ドリフトの 48,000 Hz および 44,100 Hz 入力を 60 秒相当以上供給し、リング残量が `target_fill_frames ± block_frames` 以内に保たれ `xrun_count == 0` であることを検証する。
- `adr0025_i1_i3_a1_positive_100ppm_drift_converges_within_one_block`: +100 ppm ドリフトを模擬した入力周期で 60 秒相当以上処理し、ASRC の追従によりリング残量が `target_fill_frames ± block_frames` に収束して `xrun_count` が増えないことを検証する。
- `adr0025_i1_i3_a1_negative_100ppm_drift_converges_within_one_block`: -100 ppm ドリフトを模擬した入力周期で 60 秒相当以上処理し、ASRC の追従によりリング残量が `target_fill_frames ± block_frames` に収束して `xrun_count` が増えないことを検証する。
- `adr0025_i4_initial_overfill_and_overrun_reset_to_target_fill`: 起動直後の過剰蓄積状態および意図的なオーバーラン後の状態から `CaptureBridgePool::process_graph_block` を呼び出し、過剰分が破棄されてリング残量が `target_fill_frames ± block_frames` へ即座に復帰することを検証する。
- `adr0025_i5_a2_asrc_producer_and_consumer_zero_alloc`: `CountingAllocator` を用い、44,100 Hz と 48,000 Hz の ASRC 入力を含むプロデューサ側（`push_stereo_frames`、`push_interleaved_frames`）とコンシューマ側（`process_graph_block`、`process_runtime_block`）の双方で `thread_alloc_count() == 0` かつ `thread_dealloc_count() == 0` を検証する。

実機受けいれ条件 `A3` の手動検証手順は次のとおりである。

1. `Steinberg UR22mkII` を入力デバイス、`FOSTEX USB AUDIO HP-A4` をモニター出力デバイスとして `config.toml` に設定する。
2. `voxid run` を起動し、連続音声を入力しながら 10 分間稼働させる。
3. 稼働終了時に `voxid perf` またはステータス出力で `xrun_count` が定常稼働中に増加していないこと、および入出力間の遅延が時間経過で増大しないことを確かめる。

## トレードオフ

線形補間による ASRC は演算負荷が極めて低く、ゼロアロケーションかつ遅延ゼロで動作する一方、高周波成分のエイリアシング抑制は高次 Sinc 補間より劣る。
ただし、本 ADR が対象とする補正幅は `±0.05%` 以下の微小なクロックドリフト追従であり、補間による歪みは実用上無視できる水準に収まる。
将来的に音質要件が高まった場合でも、`CaptureProducer` 内部の補間カーネルを置き換えるだけで外部 API や PI 制御則を維持できる。

また、目標充填レベル `target_fill_frames` を `2 * block_frames` とすることで、1 ブロック未満の極限設定に比べて固定遅延が 1 ブロック分（48 kHz かつ 128 フレーム時で約 2.67 ms）増える。
しかし、異種クロックの USB オーディオデバイス間では OS コールバックの位相ジッタが常に発生するため、2 ブロック分のバッファ余裕を確保することが xrun 回避の現実的な均衡点である。

## 参考文献

- [ADR 0013: 物理入出力デバイス、アプリケーション音声、およびシステム音声の列挙と取り込み](0013-physical-device-app-and-system-audio-capture.md)
- [ADR 0015: リアルタイム音声入出力ランタイムとファイル音源入力（ループおよびワンショット）](0015-realtime-audio-io-and-file-sources.md)
- [voxid のオーディオ遅延削減方法に関する調査](../research/2026-12-17-latency-reduction.md)
