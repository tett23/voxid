# ADR 0134: 起動、停止、グラフ更新、グループ遷移、およびキャプチャプライミングにおけるクリックレスフェードとストリーム維持

Status: accepted

## 文脈

`voxid` および `voxid-gui` の起動直後、ドライバ再起動時、停止時、グラフ編集時、ならびに DSP グループやボイスチェンジャーの切り替え時に、スピーカーや仮想出力から急峻なポップノイズやクリックノイズが発生する。
このノイズは、単一の箇所ではなく、起動時の出力ランプ欠如、停止時の即時ユニット停止、ノード単位のグラフ編集に伴うオーディオドライバの再起動、グループ内の状態遷移とバイパス処理、STFT バッファ未充填状態でのウェット信号立ち上げ、および CoreAudio バースト到着時のリング破棄サイクルが重なって生じる。

本 ADR では、これら 4 つの経路を含むオーディオ出力の立ち上がり、遷移、および立ち下がりを一貫して連続化するための仕様を定める。
具体的には、`DirectCallbackProcessor` と `CaptureProducer` の起動 20 ms フェードインに加えて、`CompiledStep::Group` および `CompiledNodeGroup` の `ADR 0133` 準拠、`VoiceConversionProcessor` の `fft_size` ウォームアップとピークガード、ストリームを維持した `SwapCompiledGraph` と起動/停止/スワップ時のフェード、ならびに `CaptureBridgePool` および `MacOsOutputStream` のプライミング待機とバースト対応リング設計を導入する。
既存の `config.toml` スキーマおよび UI レイアウトは変更しない。

## 調査した事項

`.worktrees/adr-proposals` の現行コードを調査し、以下の事実を確認した。

- **`DirectCallbackProcessor` と `CaptureProducer` の未スムージング**: [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L526-L632) の `DirectCallbackProcessor::process_single_chunk` は、`self.pool.process_graph_block_with_direct` で `self.out_bufs` と `self.monitor_buf` を生成した後、フェードインを掛けずに `virtual_shm.write_outputs_from_slices` と `extra_output_rings` へ書き込む。さらに [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L240-L310) の `CaptureProducer::push_stereo_frames` も立ち上がりゲインを持たない。
- **既存の `SmoothedParam` の挙動**: [crates/voxid/src/engine/smoothing.rs](../../crates/voxid/src/engine/smoothing.rs#L11-L75) の `SmoothedParam` はヒープ確保を行わない `Copy` 型の線形スムーザである。ただし、`next_sample` は呼び出し時に `self.current + self.step_per_sample` を返すため、`SmoothedParam::new(0.0)` へ目標値 `1.0` を設定した直後に `next_sample()` を呼ぶと、最初の戻り値は `0.0` ではなく `step_per_sample` になる。
- **`CompiledStep::Group` と `CompiledNodeGroup` の即時切り替え**: [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1028-L1035) の `CompiledNodeGroup` は `enabled` と `bypass` のブール値のみを持ち、`SmoothedParam` を持たない。そのため、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1707-L1772) の `CompiledStep::Group` は、`!group_enabled || group_bypass` のときメンバーの `output_buffer` をゼロ埋めして `scratch` をそのままコピーし、グループ内の `!node.enabled || node.bypass` でも `process_compiled_node` を呼ばずに `scratch` を直結している。
- **`VoiceConversionProcessor` の未充填ウォームアップと出力振幅**: [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L547-L677) の `VoiceConversionProcessor::process_block` は、`bypass: true -> false` または `enabled: false -> true` に遷移した直後のサンプル 0 から `self.wet_mix` と `self.enable_gain` のランプを開始する。このとき `in_ring`、`dry_ring_l`、`dry_ring_r`、`side_ring`、および `ola_ring` は `reset_dsp_state` によりゼロのまま残っているため、最初の `fft_size` サンプル間に無音や過渡的な合成歪み（位相ボコーダ由来の過大ピークを含む）がクロスフェードへ混入する。
- **グラフ編集およびスナップショット切り替え時のドライバ再起動**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3881-L3910) の `switch_snapshot` は同一スナップショットへの重複要求でも `apply_structural_config` を呼び出し、`set_graph` も同様に `apply_structural_config` を経由する。[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4605-L4650) の `apply_structural_config_impl` は常に `AudioIoDriver::stop` で `PlatformAudioIoDriver` を停止してから `reload_config` とドライバ再起動を実行する。一方、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L571-L586) には、`self.graph` をオーディオ側へ移譲した状態で `EngineCommand::SwapCompiledGraph` を送信する経路が既に存在するが、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1382-L1388) の `SwapCompiledGraph` 処理は `self.compiled_graph.replace(new_graph)` を無フェードで即時適用している。
- **ドライバ停止時の即時 `AudioOutputUnitStop`**: [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1604-L1615) の `MacOsDirectOutputDriver::stop` および [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1923-L1934) の `MacOsFullDuplexStream::stop` は、`state.stop.store(true, Ordering::Release)` の直後に `AudioOutputUnitStop` を呼び出して出力を即座に打ち切る。
- **CoreAudio バースト時の `CaptureBridgePool` 破棄サイクルと無待機読み出し**: [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L112-L131) の `build_asrc_slot_configs` は `ring_capacity = block_frames * 16` でリングを確保しており、`block_frames = 64` のとき容量が `1024` フレームとなる。さらに [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L59-L81) の `AsrcConfig::for_io_block_frames` は `high_watermark_frames` を小ブロック基準で算出するため、macOS CoreAudio で `480`〜`512` フレームのバーストが到着すると [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L479-L488) の `consume_slots` が `avail > high_watermark_frames` により `discard_frames` を発動し、続く小コールバックでアンダーランを起こす。また、`consume_slots` は `!slot.initialized` 時も充足量を待たずに `slot.initialized = true` として `read_frames` を呼び出し、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1288-L1292) の `output_render_callback`（`extra_output_rings` の読み出し）もプライミング待機を持たない。

## 実装すること

### 1. 共通のフェードランプ長ヘルパと起動時フェードイン

[crates/voxid/src/engine/smoothing.rs](../../crates/voxid/src/engine/smoothing.rs) に、起動フェード時間定数 `STARTUP_FADE_MS: f32 = 20.0`、48 kHz 既定値 `DEFAULT_STARTUP_FADE_SAMPLES: usize = 960`、およびサンプルレートに応じたランプ長を算出する `startup_fade_samples_for_rate(sample_rate_hz: u32) -> usize` を追加する。
この関数は `((sample_rate_hz as f32) * STARTUP_FADE_MS / 1000.0).round().max(1.0) as usize` を返し、48 kHz で `960` サンプルとなる。
起動、停止、グラフスワップ、およびプライミングのフェードゲイン計算には、独自の補間器を追加せず既存の `SmoothedParam` を共有する。

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L372-L387) の `DirectCallbackProcessor` には `startup_fade: SmoothedParam` を追加し、`from_plan` 内で `SmoothedParam::new(0.0)` として初期化した後に `set_target(1.0, startup_fade_samples_for_rate(SAMPLE_RATE_HZ))` を設定する。
`process_single_chunk` では、`self.pool.process_graph_block_with_direct` の直後、かつ `virtual_shm.write_outputs_from_slices` および `extra_output_rings` への書き込みの前に、`!self.startup_fade.is_settled()` の間だけフレームごとに `let gain = self.startup_fade.current;` を `self.out_bufs` と `self.monitor_buf` の全バスへ乗算してから `self.startup_fade.next_sample()` で進める。
さらに [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L182-L193) の `CaptureProducer` にも `startup_fade: Cell<SmoothedParam>` を追加し、`push_stereo_frames` が書き込む初期フレームへ同様に `0.0` から `1.0` の 20 ms ランプを適用する。

### 2. `CompiledStep::Group` および `CompiledNodeGroup` の [ADR 0133](0133-click-free-dsp-node-enable-and-bypass-crossfade.md) 準拠

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1028-L1035) の `CompiledNodeGroup` に `enable_gain: SmoothedParam`、`wet_mix: SmoothedParam`、`ramp_samples: usize`、および `needs_state_reset: bool` を追加する。
あわせて [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L105) の `EngineCommand` に `SetNodeGroupEnabled { group_index: usize, enabled: bool }` および `SetNodeGroupBypass { group_index: usize, bypass: bool }` を追加し、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs) と [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) からグループの状態遷移をロックフリーに送信できるようにする。

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1707-L1772) の `CompiledStep::Group` では、グループメンバーに対して常に `process_compiled_node` を呼び出す。
その際、メンバー単体の `!node.enabled` はノード内部の `effective_enabled = true`、`effective_bypass = !node.enabled || node.bypass` として扱い、グループ内で直列接続されたノードであっても `SmoothedParam` のクロスフェードランプと `reset_dsp_state()` が必ず実行されるようにする。

グループ全体の `!group_enabled || group_bypass` 遷移は、`CompiledNodeGroup` の `enable_gain` と `wet_mix` によるドライ/ウェットまたは無音へのクロスフェードで滑らかに処理する。
グループメンバーの DSP 状態リセット（`reset_dsp_state` 相当）は、グループ遷移の開始時ではなく、`enable_gain` または `wet_mix` が目標値 `0.0` に整定した後にのみ実行する。

### 3. `VoiceConversionProcessor` のウォームアッププライミングとピークガード

[crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L567-L677) の `VoiceConversionProcessor::process_block` では、`bypass: true -> false` または `enabled: false -> true` への遷移を検出したとき、`fft_size` サンプル分のウォームアップカウンタを開始する。
ウォームアップ期間中も `in_ring`、`dry_ring_l`、`dry_ring_r`、`side_ring`、および `ola_ring`（ならびに YIN 解析バッファとホップ処理）へ入力フレームを連続投入し、`wet_mix`（`bypass: true -> false` の場合）または `enable_gain`（`enabled: false -> true` の場合）のランプ開始を `fft_size` フレームの充填完了まで遅延させる。
ウォームアップ中の出力は、`bypass: true -> false` ではドライ入力をそのまま返し、`enabled: false -> true` では無音（`0.0`）を返す。

さらに、STFT 合成出力（`ola_ring` から取り出される `wet_mid` およびステレオ合成結果）に対して安全なピークガード（ソフトクリップ）を適用する。
これにより、ウォームアップ完了後の位相ボコーダ出力で急峻な過渡ピークが発生しても、`[-1.0, 1.0]` 近傍の安全なヘッドルーム内に振幅を制限する。

### 4. ストリームを維持したグラフ更新と起動/停止/スワップフェード

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3881-L3910) の `switch_snapshot` は、対象 `snapshot_id` が現在の `active_snapshot` と一致し、かつ適用後の設定が現行 `self.config` と同一である場合は何もせず早期リターン（no-op）する。

`set_graph` ならびにノードやエッジの編集（`apply_structural_config_impl`）では、I/O デバイス構成、サンプルレート、`buffer_frames`、`monitor_device`、および `bgm`/`se`/ハウリングガード構成が変化せず、`graph` または `ducking` のみが変化したかを判定する。
`graph` または `ducking` のみが変化した場合は、`PlatformAudioIoDriver` を停止せず、`rt.reload_config(norm.clone())` を介して `EngineCommand::SwapCompiledGraph` を送信し、オーディオストリームを維持したままコンパイル済みグラフを差し替える。

さらに、グラフのスワップ、起動、およびドライバ停止の 3 箇所すべてにフェードを適用する。
`AudioGraph` は起動時に `DirectCallbackProcessor`（20 ms、サンプル 0 が `0.0`）および `AudioGraph` 側の初期フェードインを行い、`EngineCommand::SwapCompiledGraph` の適用時には 10 ms のクロスフェードまたはフェードインを実行する。
また、`PlatformAudioIoDriver::stop`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) の `MacOsDirectOutputDriver::stop` および `MacOsFullDuplexStream::stop`）では、`AudioOutputUnitStop` を呼び出す前にオーディオスレッド側で 10 ms のフェードアウトを完了させてからユニットを停止する。

### 5. `CaptureBridgePool` および `MacOsOutputStream` のプライミング待機とバースト対応

[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs) に `DEFAULT_MAX_CAPTURE_BURST: usize = 512` を定義し、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L112-L131) の `build_asrc_slot_configs` および [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L59-L81) の `AsrcConfig::for_io_block_frames` で実バースト長（`DEFAULT_MAX_CAPTURE_BURST` または `actual_buffer_frames`）を考慮する。
具体的には、`ring_capacity >= max(block_frames * 16, actual_in_block * 8, 4096)` を満たすリング容量を確保し、`high_watermark_frames` を `target_fill_frames + 512 * 2` より大きく設定する。
これにより、`buffer_frames = 64` の環境で macOS CoreAudio から `480`〜`512` フレームのバーストが到着しても、`discard_frames` の発動と直後のアンダーラン連鎖を防ぐ。

さらに、[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L466-L495) の `CaptureBridgePool::consume_slots` および [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1261-L1294) の `MacOsOutputStream`（`extra_output_rings` 読み出し側）では、初回プライミング時に `avail >= target_fill_frames + n` に達するまで（起動プライムタイムアウトを上限として）`slot.initialized = true` への遷移と `read_frames` の実行を待機する。
待機中およびタイムアウト前の無音出力を経て、プライミング完了後の最初の読み出しブロックに対して 5〜20 ms の `0.0` からのフェードインを適用する。

### 6. オーディオスレッドでのゼロアロケーション保証

すべての `SmoothedParam`、ウォームアップカウンタ、およびフェード状態は固定サイズの `Copy` 値型として各プロセッサおよびストリーム構造体内にインライン配置する。
したがって、オーディオコールバックおよびキャプチャコールバックの実行中にヒープ確保、解放、またはブロッキングロックは一切発生しない。

## 実装しないこと

- 出力バスごとの個別フェード時間設定や `config.toml` スキーマの変更。
- UI へのフェード時間スライダーまたはトグルの追加。
- オーディオデバイスの変更やサンプルレート変更時にまでドライバ再起動を省くこと（ハードウェア構成が変わる場合は従来どおり再起動する）。

## 型とデータ構造

[crates/voxid/src/engine/smoothing.rs](../../crates/voxid/src/engine/smoothing.rs) に以下の定数と関数を追加する。

```rust
/// Startup fade-in ramp duration in milliseconds (20 ms).
pub const STARTUP_FADE_MS: f32 = 20.0;

/// Startup fade-in ramp length at 48 kHz (960 samples).
pub const DEFAULT_STARTUP_FADE_SAMPLES: usize = 960;

/// Computes the startup fade-in ramp length in samples for `sample_rate_hz`.
#[must_use]
pub fn startup_fade_samples_for_rate(sample_rate_hz: u32) -> usize
```

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1028-L1035) の `CompiledNodeGroup` および [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L105) の `EngineCommand` に以下のフィールドとバリアントを追加する。

```rust
// CompiledNodeGroup 内のフィールド追加
enable_gain: SmoothedParam,
wet_mix: SmoothedParam,
ramp_samples: usize,
needs_state_reset: bool,

// EngineCommand 内のバリアント追加
SetNodeGroupEnabled {
    group_index: usize,
    enabled: bool,
},
SetNodeGroupBypass {
    group_index: usize,
    bypass: bool,
},
```

[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs) および [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L372-L387) に以下の定数とインラインフィールドを追加する。

```rust
// crates/voxid/src/capture.rs
pub const DEFAULT_MAX_CAPTURE_BURST: usize = 512;

// DirectCallbackProcessor 内のインラインフィールド
startup_fade: SmoothedParam,

// CaptureProducer 内のインラインフィールド
startup_fade: Cell<SmoothedParam>,
```

## 不変条件

- `I1`: `DirectCallbackProcessor` の最初の処理ブロックのサンプル 0 において、`master_output`（および `master_output_interleaved`）、すべての `extra_output_rings`、ならびに `virtual_shm` の出力サンプル値は厳密に `0.0` である。
- `I2`: 48 kHz 環境で振幅 `0.8` の連続入力を与えた状態で `DirectCallbackProcessor` を起動したとき、出力は 960 サンプル（20 ms）以内に `1.0` の定常ゲインへ到達し、立ち上がり区間の隣接サンプル差がステップ不連続を起こさない。
- `I3`: `CaptureProducer` へ最初の非ゼロフレーム（振幅 `0.8`）を投入したとき、リングへ書き込まれるサンプル 0 は `0.0` であり、960 サンプル以内に `1.0` へ滑らかに立ち上がる。
- `I4`: `startup_fade_samples_for_rate(rate)` は任意のサンプルレートに対して `1` 以上を返し、48 kHz で `960`、96 kHz で `1920` を返す。
- `I5`: `CompiledStep::Group` において、グループ全体の有効/バイパス遷移およびグループ内ノードの有効/バイパス遷移は `SmoothedParam` によりクロスフェードされ、メンバーの DSP 状態リセットはランプ整定後にのみ実行される。
- `I6`: `VoiceConversionProcessor` で `bypass: true -> false` または `enabled: false -> true` に遷移したとき、`fft_size` サンプルのウォームアップ完了までランプ開始が遅延し、その後に `wet_mix` または `enable_gain` が立ち上がり、STFT 合成出力のピークが安全なソフトクリップ範囲内に収まる。
- `I7`: `switch_snapshot` は同一 `snapshot_id` かつ同一設定に対して構造的再構築を行わず、`set_graph` で `graph` または `ducking` のみが変化した場合は `PlatformAudioIoDriver` を停止せず `EngineCommand::SwapCompiledGraph` で 10 ms フェード付きに差し替える。
- `I8`: `PlatformAudioIoDriver::stop` は `AudioOutputUnitStop` の前に 10 ms のフェードアウトを完了する。
- `I9`: `build_asrc_slot_configs` は `ring_capacity >= max(block_frames * 16, actual_in_block * 8, 4096)` かつ `high_watermark_frames > target_fill_frames + 512 * 2` を満たし、`CaptureBridgePool::consume_slots` および `MacOsOutputStream` は `avail >= target_fill_frames + n`（タイムアウト上限付き）を満たしてから読み出しと 5〜20 ms のフェードインを開始する。
- `I10`: すべてのオーディオコールバック、キャプチャコールバック、グループ処理、およびボイスチェンジャー処理の実行経路でヒープ確保、解放、およびブロッキングロックが発生しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 起動直後のフレーム 0 に振幅 `0.8` の入力を与える | 全出力バスと `virtual_shm` のサンプル 0 が `0.0` になり、960 フレーム以内に `1.0` 倍へ整定する | `I1, I2` |
| `CaptureProducer` へ振幅 `0.8` の矩形入力を投入する | サンプル 0 が `0.0` になり、960 フレーム以内に `1.0` へ立ち上がる | `I3` |
| `startup_fade_samples_for_rate` に `48_000` と `96_000` を渡す | それぞれ `960` と `1920` を返す | `I4` |
| グループおよびグループ内 `VoiceConversion` ノードの `bypass` を `true -> false` に切り替える | グループ内外ともにクロスフェードし、ウォームアップ後の隣接サンプル差 `max_diff` が有界に収まる | `I5, I6` |
| 同一スナップショットへの `switch_snapshot` およびグラフのみの `set_graph` を実行する | ドライバを停止せず、前者は no-op、後者は `SwapCompiledGraph` と 10 ms フェードで更新される | `I7` |
| 再生中に `PlatformAudioIoDriver::stop` を呼ぶ | `AudioOutputUnitStop` 前に 10 ms フェードアウトで `0.0` 近傍へ減衰する | `I8` |
| `block_frames = 64` のスロットへ `512` フレームのバーストを投入する | `discard_frames` を発動せず、`avail >= target_fill_frames + n` 後に 5〜20 ms フェードインで読み出す | `I9` |
| 全コールバック経路を連続実行する | ヒープ確保やブロッキングロックが発生しない | `I10` |

## 受けいれ条件

- `A1`: `DirectCallbackProcessor` へ振幅 `0.8` の入力を与えて `process_callback` および `process_callback_interleaved` を実行したとき、`master_output`、有効な `extra_output_rings`、および `virtual_shm` のサンプル 0 が `0.0` であり、約 20 ms（48 kHz で 960 サンプル）以内に `1.0` 倍の定常出力へ滑らかに到達することを自動テストで確認する。
- `A2`: 立ち上がり区間において、フルスケール近傍の入力（`0.8`）に対しても隣接サンプル間の差分が急峻なステップを起こさないことを自動テストで確認する。
- `A3`: `CaptureProducer::push_stereo_frames` へ最初に振幅 `0.8` の定数フレームを投入したとき、リングへ書き込まれる最初のサンプルが `0.0` であり、約 20 ms（960 サンプル）以内に `0.8` へ滑らかに立ち上がることを自動テストで確認する。
- `A4`: `startup_fade_samples_for_rate` がサンプルレートに応じて正しくスケーリングされることを自動テストで確認する。
- `A5`: `CompiledNodeGroup` の有効/バイパス切り替えおよびグループ内の `VoiceConversionProcessor` `unbypass` において、`fft_size` ウォームアップ後のクロスフェード区間の隣接サンプル差 `max_diff` がしきい値未満に収まり、ピークガードが過大振幅を抑制することを `adr0133` / `adr0134` テストで確認する。
- `A6`: `switch_snapshot` の同一スナップショット no-op、グラフのみ変更時の `SwapCompiledGraph` によるストリーム維持更新（10 ms フェード付き）、およびドライバ `stop()` 時の 10 ms フェードアウトを自動テストで確認する。
- `A7`: `block_frames = 64` に対する `512` フレームバースト投入で `discard_frames` が発生しないこと、および `CaptureBridgePool::consume_slots` と `MacOsOutputStream` のプライミング待機および初回ブロックフェードインを自動テストで確認する。

## テスト設計

すべての受けいれ条件は、`cargo test` でスキップなし（`#[ignore]` なし）の自動テストとして実装する。
テスト関数名は `adr0134_a<番号>_<内容>`（`ADR 0133` と共通のグループおよびボイスチェンジャー検証は `adr0133` / `adr0134` 命名規約）に従う。

- `adr0134_a1_direct_callback_startup_fade_all_outputs`: `DirectCallbackProcessor` に `master_output`、`extra_output_rings`、および `virtual_shm` を構成し、振幅 `0.8` の入力で `process_callback` と `process_callback_interleaved` を 960 サンプル以上実行して、全出力経路でサンプル 0 が `0.0`、960 サンプル後に定常振幅 `0.8` へ到達することを検証する。
- `adr0134_a2_startup_fade_no_step_discontinuity_at_full_scale`: 振幅 `0.8` の入力に対して立ち上がり区間（最初の 960 サンプル）の隣接サンプル差分 `|y[i] - y[i - 1]|` がステップ不連続のしきい値未満に収まることを検証する。
- `adr0134_a3_capture_producer_initial_frames_fade_in`: `CaptureBridgePool` から取得した `CaptureProducer` へ振幅 `0.8` のステレオフレームを投入し、SPSC リングから読み出したサンプル 0 が `0.0` であり、960 サンプル以内に `0.8` へ滑らかに立ち上がることを検証する。
- `adr0134_a4_startup_fade_samples_scaled_by_sample_rate`: `startup_fade_samples_for_rate` が `44_100`、`48_000`、`96_000` に対してそれぞれ 20 ms 相当のサンプル数（48 kHz で `960`、96 kHz で `1920`）を返すことを検証する。
- `adr0134_a5_group_and_voice_conversion_unbypass_max_diff_and_peak_guard`: `CompiledNodeGroup` 内の `VoiceConversionProcessor` を `bypass: true -> false`（およびグループ `bypass: true -> false`）へ切り替えたとき、`fft_size` ウォームアップ中はドライ出力が維持され、クロスフェード区間の隣接サンプル差 `max_diff` がしきい値未満に収まり、過大入力に対するピークガードが機能することを検証する。
- `adr0134_a6_stream_preserving_graph_swap_snapshot_noop_and_stop_fade`: `switch_snapshot` の同一スナップショット no-op、`set_graph` による `structural_rebuilds` 非増加（`SwapCompiledGraph` 経由の 10 ms フェード）、およびドライバ `stop()` 前の 10 ms フェードアウトを検証する。
- `adr0134_a7_capture_pool_burst_watermark_and_priming_fade_in`: `block_frames = 64` で `512` フレームのバースト投入時に `discard_frames` が発動しないこと、ならびに `CaptureBridgePool::consume_slots` と `MacOsOutputStream` のプライミング待機後に初回ブロックが `0.0` から 5〜20 ms で立ち上がることを検証する。

## トレードオフ

起動、スワップ、およびプライミング時に 5〜20 ms のフェードインを挿入するため、遷移直後の音声振幅が一時的に減衰し、さらに `VoiceConversionProcessor` の `unbypass` 時には `fft_size` サンプル分のウォームアップ遅延が加わる。
しかし、これらはいずれも聴感上のポップノイズや過渡歪みを防ぐ上で必要な遅延であり、定常再生中のレイテンシを増加させることはない。

また、`block_frames = 64` 環境で `ring_capacity >= 4096` および `high_watermark_frames > target_fill_frames + 1024` とすることでリングメモリ消費量がわずかに増加する。
ただし、数千フレームのステレオ `f32` バッファは数十 KB 程度に過ぎず、CoreAudio バースト時の破棄とアンダーランの連鎖を完全に回避できる利点の方が大きい。

## 参考文献

- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)
- [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)
- [crates/voxid/src/engine/smoothing.rs](../../crates/voxid/src/engine/smoothing.rs)
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs)
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)
- [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [ADR 0124: coreaudiod 再起動時の I/O リカバリ](0124-coreaudiod-restart-io-recovery.md)
- [ADR 0133: DSP ノード、ダッキング、およびハウリング保護のクリックレスクロスフェードとライブ更新](0133-click-free-dsp-node-enable-and-bypass-crossfade.md)
