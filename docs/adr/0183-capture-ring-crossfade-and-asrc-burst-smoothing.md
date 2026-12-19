# ADR 0183: キャプチャリング境界クロスフェードおよび ASRC バースト平滑化

Status: accepted-pending {"depends":["docs/adr/0002-virtual-audio-device-backend.md","docs/adr/0022-callback-driven-low-latency-audio-io.md","docs/adr/0025-adaptive-asrc-for-async-inputs.md","docs/adr/0123-fix-buf-512-crackling-and-low-latency.md","docs/adr/0134-startup-master-and-bus-fade-in-ramp.md"]}

## 文脈

[ADR 0025](0025-adaptive-asrc-for-async-inputs.md) は、異種クロック入力の遅延肥大化と xrun を抑えるため、適応型サンプルレート追従（ASRC）と `high_watermark_frames` 超過時のフレーム破棄を導入した。
さらに [ADR 0134](0134-startup-master-and-bus-fade-in-ramp.md) は、起動直後、停止時、グラフ更新時、およびプライミング待機後の立ち上がりにフェードを適用してポップノイズを抑えた。

しかし、定常稼働中にプチノイズが発生する要因をコード上で調べたところ、キャプチャリングのオーバーラン破棄、アンダーラン時の無音埋めと復帰、および ASRC 制御更新の 3 箇所に波形または周波数比率の不連続が残っていることが判明した。
具体的には、高水位超過時の無フェード破棄、アンダーラン時の無フェードゼロ埋めと急峻な復帰、および `push_interleaved_frames` での複数回制御更新と xrun 時の即ゼロリセットが該当する。

そのため、本 ADR では低レベル SPSC リングの契約を保ったまま、コンシューマ側の境界クロスフェードとフェードアウトおよびフェードイン、ならびにプロデューサ側のバーストあたり 1 回更新とソフトリセットおよび変化率制限を定める。
あわせて、`SystemAudio` タップにおける `DEFAULT_CAPTURE_BLOCK_FRAMES = 128` クランプと出力バッファ要求 `512` の関係を確認し、本 ADR のスコープ境界を明確にする。

## 調査した事項

`main`（`5bf6f91`）のソースコードおよび既存テストを確認し、以下の事実を裏取りした。

### 1. 高水位超過時の無フェード破棄

[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L597-L603) の `CaptureBridgePool::consume_slots` は、初期化済みスロットで `avail > slot.asrc.high_watermark_frames && avail > target_before_read` を満たしたとき、`view.discard_frames(avail - target_before_read)` を無フェードで呼び出している。
[crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L143-L157) の `SharedRing::discard_frames` は `read_pos` を直接進めるだけであるため、前ブロック末尾サンプルと破棄後先頭サンプルの間で波形が不連続になり、プチノイズが発生する。
なお、初回初期化時（[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L582-L584)）にも同様の `discard_frames` 呼び出しが存在するが、`prime_wait == true` の場合は直後に `prime_fade` が `0.0` から `1.0` へ立ち上がる。

### 2. アンダーラン時の無フェードゼロ埋めと急峻な復帰

[crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L231-L234) の `SharedRing::read_frames` は、`to_read < frames` のとき不足区間 `out[to_read * ch..]` を無フェードで `0.0_f32` 埋めし、`xrun_count` をインクリメントする。
[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L604) の `consume_slots` は `let _read = view.read_frames(...)` と戻り値を無視しているため、不足区間の急峻なゼロへの落下も、次ブロックでのゼロから非ゼロへの復帰も平滑化されない。

一方、[crates/voxid/tests/adr0002_backend.rs](../../crates/voxid/tests/adr0002_backend.rs#L227-L237) は `SharedRing::read_frames` 単体で空読み時に全サンプルが `0.0_f32` となり `xrun_count` が増える契約を直接検証しているため、低レベル `SharedRing::read_frames` の振る舞いは維持する必要がある。

なお、追加物理出力用の `PrimedOutputRingReader::read_interleaved`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1307-L1311)）も `SharedRing::read_frames` を呼び出したうえで、不足区間 `dst[read_samples..]` を同様にゼロ埋めしている。

### 3. `push_interleaved_frames` の複数回 `update_rate_adjust` と PI 即ゼロリセット

[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L378-L403) の `CaptureProducer::push_interleaved_frames` は、入力を `256` フレームごとのチャンクへ分割し、ループ内（399 行目）で毎回 `push_stereo_frames` を呼び出している。
[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L287-L374) の `push_stereo_frames` は毎回 `update_rate_adjust`（300 行目）を実行するため、macOS CoreAudio Process Tap（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2400)）などから `512` フレームや `1024` フレームのバーストが届くと、コンシューマが読み出す前に増加途中の充填量で `update_rate_adjust` が複数回走る。

さらに、[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L254-L281) の `update_rate_adjust` は、`xrun_count` の変化を検出したとき（256〜260 行目）に `smoothed_error` と `integral` を即座に `0.0` へリセットする。
その結果、定常ドリフト補償として `integral` に蓄積されていた補正量が一気に失われ、`rate_adjust` が急変してピッチ揺れや波形不連続の要因になる。

### 4. `SystemAudio` タップの `128` クランプと出力 `512` 要求の関係

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L110-L115) は `DEFAULT_CAPTURE_BLOCK_FRAMES = 128` と `capture_block_frames` を定義し、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1491-L1492) で `SystemAudio` を含む非ダイレクト入力の要求バッファ長を `128` にクランプしている。
[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2654-L2656) の `MacOsProcessTapStream::open_tap_in_pool` は、集約デバイスに対して `configure_device_buffer_and_query_metrics(agg_device_id, frames, true)` を呼ぶが、戻り値を破棄しており実際のバッファ長を記録していない。
一方、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1661-L1665) の `MacOsDirectOutputDriver` は、出力デバイスの入出力両スコープに `requested_buffer_frames`（例: `512`）を要求する。
この `128` クランプは [ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) の不変条件 `I3` で定められた仕様であり、Process Tap 集約デバイスが実機で `128` と `512` のどちらを実際に採用しているかは本コード調査では未確認である。

## 実装すること

本 ADR では、キャプチャブリッジ層でのゼロアロケーションおよびロックフリー制約を守りながら、次の 4 点を実装する。
以下の定数と関数はいずれも `crates/voxid/src/capture.rs` に定義する。

### 1. 共通の短時間クロスフェード長ヘルパと事前確保バッファ

`crates/voxid/src/capture.rs` に、`RING_CROSSFADE_MS: f32 = 3.0` および `ring_crossfade_samples_for_rate(sample_rate_hz: u32) -> usize` を追加する。
この関数は `((sample_rate_hz as f32) * RING_CROSSFADE_MS / 1000.0).round().max(1.0) as usize` を返し、`48,000 Hz` では `144` フレーム（`3.0 ms`、2〜4 ms の範囲内）となる。

`CaptureBridgePool::new` の初期化時には `let crossfade_frames = ring_crossfade_samples_for_rate(SAMPLE_RATE_HZ);` を呼び出す。
そのうえで各 `CaptureSlot` へ固定長 `crossfade_frames * 2` の `discard_tail_interleaved: Vec<f32>` を事前確保し、コールバック中のヒープ確保を完全に防ぐ。

### 2. 定常時の `high_watermark_frames` 超過破棄におけるクロスフェード

`CaptureBridgePool::consume_slots` の定常分岐（`slot.initialized && slot.asrc.enabled`）で当ブロックの要求フレーム数を `n`、`target_before_read = slot.asrc.target_fill_frames.saturating_add(n)` とする。
このとき `avail > slot.asrc.high_watermark_frames && avail > target_before_read` を検出したら、破棄予定フレーム数 `excess = avail - target_before_read` の除去とクロスフェードを次のように行う。

進行中の破棄クロスフェードが無い場合（`discard_xfade_pos >= discard_xfade_len`）、先頭 `xfade_frames = slot.crossfade_frames.min(excess).min(avail)` フレームを `old_read = view.read_frames(&mut slot.discard_tail_interleaved[..xfade_frames * 2])` で退避する。
続いて `skip = excess.saturating_sub(old_read)` が `0` より大きい場合のみ `view.discard_frames(skip)` を実行し、リングから除去される合計フレーム数が `excess` に一致するように保つ。
退避に成功した（`old_read > 0`）場合、クロスフェード状態（`discard_xfade_len = old_read`、`discard_xfade_pos = 0`）を開始する。

前回の破棄クロスフェードが完了する前に再び高水位超過が発生した場合（多重破棄、`discard_xfade_pos < discard_xfade_len`）、退避バッファの途中上書きによる不連続を避けるため進行中のクロスフェードを破棄（`discard_xfade_len = 0`、`discard_xfade_pos = 0`）し、`view.discard_frames(excess)` で全量 `excess` を除去する。
同時に、直前出力の `last_output_frame` を `recovery_anchor` としてフェードイン状態（`in_recovery = true`、`recovery_fade_in_pos = 0`）へ遷移し、旧出力から新ストリーム先頭へ滑らかに接続する。

破棄クロスフェードの進行中は、当ブロックおよび `n < discard_xfade_len` のときは後続ブロックにまたがって、出力の各フレームに半余弦（raised-cosine）重みで旧ストリーム末尾と新ストリーム先頭を合成する。
ここで `pos = discard_xfade_pos`、`old[pos]` は `slot.discard_tail_interleaved[pos * 2..pos * 2 + 2]` のステレオフレームを表す。

```text
t     = (pos as f32) / (discard_xfade_len as f32)
w_new = 0.5 * (1.0 - cos(pi * t))
w_old = 1.0 - w_new
out   = old[pos] * w_old + new_frame * w_new
```

`pos = 0` では `w_old = 1.0` かつ `w_new = 0.0` となり、出力先頭は前ブロック末尾の厳密な次サンプル `old[0]` に一致する。
重みの微分係数も両端で `0` になるため、傾きの不連続も抑えられる。
`read_frames` がブロック途中でアンダーランを起こした場合は進行中の破棄クロスフェードを打ち切り（`discard_xfade_len = 0`、`discard_xfade_pos = 0`）、後述のアンダーランフェードアウトへ遷移する。

### 3. アンダーラン時の短時間フェードアウトと復帰時の短時間フェードイン

`SharedRing::read_frames`（[crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L199-L237)）の振る舞いは変更しない。
代わりに `CaptureBridgePool::consume_slots` が `read = view.read_frames(&mut slot.read_scratch[..sample_len])` の戻り値を使用し、`CaptureSlot` に `last_output_frame`、`in_underrun`、`underrun_fade_out_pos`、`underrun_anchor`、`in_recovery`、`recovery_fade_in_pos`、および `recovery_anchor` を保持する。

このアンダーランフェードアウトおよび復帰フェードインは、第 2 節と同じく定常状態の ASRC スロット（`slot.initialized && slot.asrc.enabled`）にのみ適用する。
`slot.asrc.enabled == false` のスロットでは [ADR 0140](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md) の `I6` に従い、フェードを掛けない決定論的な読み出しを維持する。

適用対象スロットで `read < n` を検出したとき、欠落区間 `read..n` を直ちにゼロ埋めせず、`underrun_anchor`（部分読み出し `read > 0` なら直前の有効出力フレーム、全欠落 `read == 0` なら初回突入時の `last_output_frame`）から `[0.0, 0.0]` へ半余弦減衰する。

```text
// フェードアウト（fade_len = slot.crossfade_frames）
env = 0.5 * (1.0 + cos(pi * ((pos + 1) as f32) / (fade_len as f32))) // pos < fade_len のとき
out = underrun_anchor * env                                          // pos >= fade_len のときは [0.0, 0.0]
```

欠落がブロックをまたぐ場合（`in_underrun == true` かつ `read == 0`）は `in_underrun` を維持したまま `underrun_fade_out_pos` を継続し、減衰完了後は厳密な無音 `[0.0, 0.0]` を出力する。
逆に `in_underrun == true` の状態から `read > 0` で復帰したときは、`in_underrun = false` かつ `in_recovery = true` へ遷移し、`recovery_fade_in_pos = 0` および `recovery_anchor = last_output_frame`（減衰完了後なら `[0.0, 0.0]`、減衰途中ならその時点の減衰値）から新データへ半余弦フェードインする。

```text
t_in = (pos as f32) / (fade_len as f32)
w_in = 0.5 * (1.0 - cos(pi * t_in))
out  = recovery_anchor * (1.0 - w_in) + new_frame * w_in
```

復帰継続状態 `in_recovery` は `in_underrun` と分離して保持し、`n < fade_len` のときは後続ブロックにまたがって `recovery_fade_in_pos` を進める。
`recovery_fade_in_pos >= fade_len` に達したら `in_recovery = false` および `recovery_fade_in_pos = 0` に戻す。
復帰ブロックの途中で再び不足（`read < n`）が起きた場合は、`in_recovery = false` および `recovery_fade_in_pos = 0` としたうえで、`0..read` で更新した `last_output_frame` を次の `underrun_anchor` としてフェードアウト（`in_underrun = true`）へ再突入する。

なお、`prime_fade` が有効なスロットでは、各フレームの `slot.stereo_scratch[f]` に `prime_fade` のゲインを適用し終えた後に `slot.last_output_frame = slot.stereo_scratch[f]` を記録する。
すべての遷移が `prime_fade` 適用後の実際の直前出力サンプル `last_output_frame` に接続されるため、連続 xrun 中でも隣接サンプル差が有界に保たれる。

### 4. バーストあたり 1 回の `update_rate_adjust` と `xrun_count` ソフトリセットおよび変化率制限

`CaptureProducer` の内部に `push_stereo_frames_with_step(&self, frames: &[StereoFrame], step: Option<f64>) -> usize` を切り出し、`push_interleaved_frames` では空入力チェックの直後に `peer_alive` 確認、`active` 更新、および `self.asrc.enabled` 時の `update_rate_adjust` 呼び出しを `256` フレーム分割ループの前で 1 回だけ行う。
分割された全チャンクには同一の `step`（`self.asrc.enabled` なら `Some(nominal_step * (1.0 + rate_adjust))`、無効なら `None`）を渡す。
`push_stereo_frames_with_step` では `step` が `None` かつ `self.source_sample_rate_hz == SAMPLE_RATE_HZ` のとき（すなわち `!self.asrc.enabled && self.source_sample_rate_hz == SAMPLE_RATE_HZ`）の直接コピー分岐を維持し、`step` が `None` かつ異レートのときは `nominal_step`、`Some(s)` のときは `s` でリサンプリングする。
`push_stereo_frames` を直接呼ぶ場合も、同様に `1` 回の呼び出しにつき `update_rate_adjust` を高々 `1` 回だけ実行して `push_stereo_frames_with_step` へ委譲する。

`update_rate_adjust` では、`xrun_count` 変化時の即ゼロクリアを廃止し、更新計算前に `smoothed_error` と `integral` を `ASRC_XRUN_SOFT_RESET_FACTOR: f64 = 0.5` 倍へ減衰させた上で当該コールバックの誤差を更新するソフトリセットへ変更する。
あわせて、1 回の更新あたりの `rate_adjust` 変化量を `ASRC_MAX_RATE_ADJUST_SLEW_PER_UPDATE: f64 = 2.0e-5`（`±20 ppm`、約 `0.035` セント）以内に制限する変化率リミッタを適用し、結果を `[-max_rate_adjust, +max_rate_adjust]` へクランプする。
これにより、定常ドリフト補償の積分状態を大きく失わずに過渡誤差だけを抑えつつ、単一コールバックで `rate_adjust` が急変することを防ぐ。
採択時には、コミット済み ADR の本文を変更不可とする決まりに従い、[ADR 0025](0025-adaptive-asrc-for-async-inputs.md) の `Status:` 行のみを `superseded-pending`（実装完了時に `superseded`）へ更新し、`part` に「実装すること」第 3 節の無フェード破棄と `xrun_count` 増加時のゼロクリアの両方を記録する（本提案段階では変更しない）。

## 実装しないこと

以下の項目は本 ADR の対象外とする。

- `DEFAULT_CAPTURE_BLOCK_FRAMES = 128` クランプ（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L110-L115)）の `SystemAudio` 向け変更、および Process Tap 集約デバイスの `actual_buffer_frames` 取得と検証。これは [ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md) の不変条件 `I3` を変更し、遅延とバッファ長のトレードオフに及ぶため、実機での `actual_buffer_frames` 計測後に別 ADR で扱う。
- `SharedRing::read_frames`（[crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L199-L237)）自体のアンダーラン時フェード実装。低レベル SPSC 契約（[ADR 0002](0002-virtual-audio-device-backend.md)）と既存テストを維持するため実装しない。
- `PrimedOutputRingReader`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1307-L1311)）の追加物理出力アンダーラン時フェード。本 ADR はキャプチャブリッジ層に限定し、必要であれば別 ADR で拡張する。
- `peer_alive == false`（`DeviceLifecycleState::Faulted`）遷移時のフェードアウト、および初回初期化時（`!slot.initialized && !slot.prime_wait`）の破棄時フェード。前者は Faulted 時の即時無音契約を維持するため、後者は既存 [ADR 0134](0134-startup-master-and-bus-fade-in-ramp.md) の非 `prime_wait` スロット挙動を維持するため対象外とする。
- `config.toml` スキーマ変更、UI 設定追加、および高次補間（Sinc や Hermite）への置換。

## 型とデータ構造

`AsrcConfig` の公開フィールドは増やさず、既存の構造体リテラルおよび [ADR 0025](0025-adaptive-asrc-for-async-inputs.md)、[ADR 0123](0123-fix-buf-512-crackling-and-low-latency.md)、[ADR 0134](0134-startup-master-and-bus-fade-in-ramp.md)、および [ADR 0140](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md) との互換性を保つ。
`crates/voxid/src/capture.rs` に以下の定数と関数を追加する。

```rust
/// Default short crossfade and underrun fade duration in milliseconds (3.0 ms).
pub const RING_CROSSFADE_MS: f32 = 3.0;

/// Soft-reset attenuation factor applied to ASRC PI state when `xrun_count` changes.
pub const ASRC_XRUN_SOFT_RESET_FACTOR: f64 = 0.5;

/// Maximum allowed absolute change in `rate_adjust` per `update_rate_adjust` call (±20 ppm).
pub const ASRC_MAX_RATE_ADJUST_SLEW_PER_UPDATE: f64 = 2.0e-5;

/// Computes the ring boundary crossfade and fade-out/in length in frames for `sample_rate_hz`.
#[must_use]
pub fn ring_crossfade_samples_for_rate(sample_rate_hz: u32) -> usize;
```

`CaptureSlot`（[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L413-L427)）には、事前確保バッファと固定サイズ状態として以下のフィールドを追加する。

```rust
crossfade_frames: usize,              // ring_crossfade_samples_for_rate(SAMPLE_RATE_HZ)
discard_tail_interleaved: Vec<f32>,   // vec![0.0_f32; crossfade_frames * 2]
discard_xfade_len: usize,             // 0
discard_xfade_pos: usize,             // 0
last_output_frame: StereoFrame,       // [0.0, 0.0]
in_underrun: bool,                    // false
underrun_fade_out_pos: usize,         // 0
underrun_anchor: StereoFrame,         // [0.0, 0.0]
in_recovery: bool,                    // false
recovery_fade_in_pos: usize,          // 0
recovery_anchor: StereoFrame,         // [0.0, 0.0]
```

`CaptureProducer`（[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L228-L240)）のフィールド構成は変更しない。

## 不変条件

- `I1`: `ring_crossfade_samples_for_rate(rate)` は任意のサンプルレートに対して `1` 以上を返し、`48,000 Hz` では `144` フレーム（`3.0 ms`）を返す。
- `I2`: 定常状態（`slot.initialized && slot.asrc.enabled`）で `avail > high_watermark_frames && avail > target_before_read` が発生したとき、退避読み出しと `discard_frames` の合計除去フレーム数は `excess = avail - target_before_read` に一致し、`old_read >= 1`（非多重破棄時）であればクロスフェード先頭サンプルが旧ストリーム末尾の次サンプル `old[0]` に一致し、全出力サンプルが有限値であり、`old_read >= 144`（`48,000 Hz` 時）では半余弦重みによりステップ不連続を起こさない。
- `I3`: 定常状態の ASRC スロット（`slot.initialized && slot.asrc.enabled`）で `read < n`（部分または全アンダーラン）が発生したとき、欠落区間は `prime_fade` 適用後の `last_output_frame` から `[0.0, 0.0]` へ半余弦減衰し、完了後は厳密な `[0.0, 0.0]` を出力し、復帰ブロック先頭は減衰後の `last_output_frame` から新データへ半余弦フェードインする（`asrc.enabled == false` のスロットは [ADR 0140](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md) `I6` のとおりフェードしない）。
- `I4`: `CaptureProducer::push_interleaved_frames` は、任意の入力長（`256` フレーム超を含む）の単一呼び出しに対して `update_rate_adjust` を高々 1 回しか実行せず、`peer_alive == false` または空入力では 0 回とする。
- `I5`: `update_rate_adjust` は、`xrun_count` が変化した場合も含めて、1 回の更新あたりの `|new_rate_adjust - prev_rate_adjust|` を `ASRC_MAX_RATE_ADJUST_SLEW_PER_UPDATE`（`2.0e-5`）以下に保ち、かつ `new_rate_adjust` を `[-max_rate_adjust, +max_rate_adjust]` の範囲内に保つ。
- `I6`: クロスフェード、アンダーランフェードアウト、復帰フェードイン、およびバーストあたり 1 回更新の全実行経路において、ヒープ確保回数、ヒープ解放回数、およびブロッキングロック取得回数はすべて `0` 回である。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `ring_crossfade_samples_for_rate` に `48_000` と `0` を渡す | `48_000` で `144`、`0` で `1` を返す | `I1` |
| 定常再生中（振幅 `0.8` 直流または連続正弦波）に `avail > high_watermark_frames` かつ `excess >= 144` を起こす | 合計除去量が `excess` に一致し、境界前後の最大隣接サンプル差 `|s[i] - s[i-1]|` がステップ幅（`0.8` 以上）を大きく下回る | `I2` |
| 定常再生中に `excess == 1` を起こす | `xfade_frames == 1`、`skip == 0` としてゼロ除算せず処理し、合計除去量が `1` になる | `I2` |
| 定常再生中（振幅 `0.8`）に `0 < read < n` の部分アンダーランを起こし、次ブロックで復帰する | 欠落区間は `0.8` から半余弦減衰し、復帰時は直前出力値から立ち上がり、全区間の最大隣接サンプル差が有界に収まる | `I3` |
| 定常再生中に `read == 0` の完全アンダーランが `crossfade_frames` を超えて継続した後に復帰する | 減衰完了後は厳密な `[0.0, 0.0]` を返し、復帰サンプル 0 は `[0.0, 0.0]` から滑らかに立ち上がる | `I3` |
| `n = 64`（`n < crossfade_frames`）で破棄クロスフェードまたはアンダーラン減衰が発生する | クロスフェードまたは減衰が複数ブロックにまたがって継続し、ブロック境界で不連続を起こさない | `I2, I3` |
| `push_interleaved_frames` に `512` または `1024` フレームのステレオ配列を 1 回渡す | `update_rate_adjust` が 1 回だけ実行され、全チャンクに同じ `step` が適用される | `I4` |
| 定常収束状態（例: `+100 ppm` 相当）で `xrun_count` を増加させて `update_rate_adjust` を呼ぶ | 更新計算前に `smoothed_error` と `integral` を `0.5` 倍へ減衰させた上で当該コールバックの誤差を更新し、`|new - prev| <= 2.0e-5` かつ `[-max_rate_adjust, +max_rate_adjust]` に収まる | `I5` |
| クロスフェード、アンダーラン減衰と復帰、および `1024` フレームバースト投入を `CountingAllocator` 下で実行する | `thread_alloc_count() == 0` かつ `thread_dealloc_count() == 0` である | `I6` |

## 受けいれ条件

- `A1`: `ring_crossfade_samples_for_rate` が `44_100`、`48_000`（`144` フレーム）、`96_000`、および `0`（`1` フレーム）で期待値を返すこと、ならびに定常破棄（`excess >= 144`、`excess == 1`、`n = 64` のブロックまたぎを含む）の自動テストで、合計除去量が `excess` に一致し、`old_read >= 1`（非多重破棄時）のクロスフェード先頭サンプルが `old[0]` に一致し、全出力が有限値であり、`excess >= 144` かつ直流入力振幅 `0.8`（逆符号 `+0.8 -> -0.8` を含む）の破棄境界で `|s[i] - s[i-1]| <= 0.02` であることを確認する。
- `A2`: 部分アンダーラン、完全アンダーラン継続後の無音到達、および復帰（再アンダーランを含む）の自動テストで、直流入力振幅 `0.8` の全遷移区間で `|s[i] - s[i-1]| <= 0.02` かつ減衰完了後の無音区間が厳密に `0.0` であることを確認する。
- `A3`: `push_interleaved_frames` に `512` および `1024` フレームを渡したとき `update_rate_adjust` がちょうど 1 回、空入力時および `peer_alive == false` 時に 0 回実行されること、更新計算前に `smoothed_error` と `integral` が `0.5` 倍へ減衰した上で当該コールバックの誤差が更新されること、ならびに非 xrun 時と `xrun_count` 増加時の双方で `|new_rate_adjust - prev_rate_adjust| <= 2.0e-5` と `[-max_rate_adjust, +max_rate_adjust]` 制約が成り立つことを自動テストで確認する。
- `A4`: `CountingAllocator` を用いた自動テストで、破棄クロスフェード、アンダーラン減衰と復帰、および `1024` フレーム `push_interleaved_frames` 実行中のヒープ確保回数と解放回数がともに `0` 回であることを確認する。
- `A5`: 既存の統合テスト `adr0002_backend`、`adr0025_adaptive_asrc`、`adr0025_realtime_alloc`、`adr0123_buf512_crackling_and_low_latency`、`adr0134_click_free_fades`、および `adr0140_io_and_latency` が無修正ですべて通過することを確認する。

## テスト設計

`crates/voxid/tests/adr0183_capture_ring_crossfade_and_asrc.rs`、`crates/voxid/tests/adr0183_realtime_alloc.rs`、および `crates/voxid/src/capture.rs` 内ユニットテストに、以下のテストを実装する。
`update_rate_adjust` の呼び出し回数は、公開 API を増やさずに [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs) 内の `#[cfg(test)]` ユニットテストで直接検証する。
いずれも `#[ignore]` なしで決定論的に実行できる構成とする。

- `adr0183_i1_crossfade_samples_for_rate`: `44_100`、`48_000`、`96_000`、および `0` に対して期待サンプル数（`48_000` で `144`、`0` で `1`）を検証する。
- `adr0183_i2_a1_discard_crossfade_preserves_removal_count_and_continuity`: `high_watermark_frames` 超過（`excess >= 144`、`excess == 1`、`n = 64` でのブロックまたぎ）を起こし、合計除去量が `excess` に一致すること、`old_read >= 1` のクロスフェード先頭サンプルが旧ストリーム末尾の次サンプル `old[0]` に一致すること、全出力が有限値であること、および `excess >= 144` かつ直流逆符号（`+0.8 -> -0.8`）入力で最大隣接サンプル差 `|s[i] - s[i-1]| <= 0.02` であることを検証する。
- `adr0183_i3_a2_underrun_fade_out_silence_and_recovery_fade_in`: 部分アンダーラン、完全アンダーラン継続、減衰途中復帰、減衰完了後復帰、および復帰直後の再アンダーランを順に発生させ、全境界で `|s[i] - s[i-1]| <= 0.02` と減衰完了後の厳密な `0.0` を検証する。
- `adr0183_i4_a3_push_interleaved_updates_asrc_once_per_burst`: `crates/voxid/src/capture.rs` 内の `#[cfg(test)]` ユニットテストとして、`512` フレームおよび `1024` フレームの `push_interleaved_frames` 呼び出し 1 回で ASRC 更新が 1 回しか起きないこと、ならびに空入力時および `peer_alive == false` 時に 0 回であることを検証する。
- `adr0183_i5_a3_xrun_soft_reset_and_slew_limit`: `integral` に定常ドリフト補償量を蓄積させた後に `xrun_count` を増やして `update_rate_adjust` を呼び、更新計算前に `smoothed_error` と `integral` が `0.5` 倍へ減衰した上で当該コールバックの誤差が更新されること、および非 xrun 時と `xrun_count` 増加時の双方で `|new - prev| <= 2.0e-5` かつ `[-max_rate_adjust, +max_rate_adjust]` に収まることを検証する。
- `adr0183_i6_a4_crossfade_and_burst_zero_alloc`: `CountingAllocator` をグローバルアロケータとした別テストバイナリ `crates/voxid/tests/adr0183_realtime_alloc.rs` で、破棄クロスフェード、アンダーラン減衰と復帰、および `1024` フレームバースト処理中の確保回数と解放回数が `0` 回であることを検証する。

## トレードオフ

定常破棄時のクロスフェード用に各 `CaptureSlot` へ `crossfade_frames * 2` 個の `f32`（`48,000 Hz` 時 `144 * 2 * 4 = 1,152` バイト）を事前確保するため、最大 32 スロットで合計約 `36 KB` のメモリを消費する。
しかし、リアルタイム時のヒープ確保を完全に避けて聴感上のプチノイズを解消できる利点の方がはるかに大きい。

半余弦クロスフェードおよびフェードアウトとフェードインの適用時間 `3.0 ms` は、フルスケール振幅 `1.0` のステップ不連続に対する最大傾きを `pi / (2 * 144) ≈ 0.011` に抑えつつ、音切れの知覚を短時間に留める均衡値である。

変化率リミッタ `2.0e-5`（`±20 ppm` / 更新）は、`128` フレーム周期（`375 Hz`）では片側上限 `500 ppm` までの掃引に約 `67 ms`（`-500 ppm` から `+500 ppm` の全範囲では約 `133 ms`）を要する。
ただし、通常のクロックドリフト追跡速度（更新あたり数 ppm）より十分速いため、定常収束性能を損なわない。

## 参考文献

- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0022: ハードウェアコールバック直接駆動と同一デバイス全二重 AUHAL による低遅延オーディオ I/O](0022-callback-driven-low-latency-audio-io.md)
- [ADR 0025: 異種クロック入力間の適応型サンプルレート追従 (ASRC) と最小リング充填量の維持](0025-adaptive-asrc-for-async-inputs.md)
- [ADR 0123: Buf = 512 音切れ修正および 16 ms 以下低遅延モード](0123-fix-buf-512-crackling-and-low-latency.md)
- [ADR 0134: 起動、停止、グラフ更新、グループ遷移、およびキャプチャプライミングにおけるクリックレスフェードとストリーム維持](0134-startup-master-and-bus-fade-in-ramp.md)
- [ADR 0140: 無効入力の非オープン化、FullDuplex 異レート修正、低遅延 VC 配線、および ADR 0134 と既存音声不変条件の整合](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)
