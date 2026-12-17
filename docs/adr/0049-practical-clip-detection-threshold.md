# ADR 0049: 実用的なクリップ検出閾値（-0.1 dBFS および True Peak 0.0 dBTP）への引き下げ

Status: accepted-pending

## 文脈

[ADR 0006](0006-level-and-loudness-metering.md) は、レベルメーターのクリップ検出をサンプル絶対値 `1.0`（厳密な `0.0 dBFS`）以上と定め、サンプル間の True Peak が `0.0 dBTP` を超えてもサンプル値が `1.0` 未満であればクリップとしない規則を採用した。

しかし、実機のオーディオインタフェースは整数 PCM 表現の上限により `1.0` に到達しない。16-bit PCM の最大正値は `32767 / 32768 ≈ 0.9999695`、24-bit PCM の最大正値は `8388607 / 8388608 ≈ 0.99999988` であるため、ハードウェア入力がフルスケールでクリップしても `sample.abs() >= 1.0` を満たさず `CLIP` が点灯しない。また、4x オーバーサンプリングによる True Peak が `0.0 dBTP`（線形値 `1.0`）以上となるインターサンプルクリップも無視されるため、DA コンバータ段や出力段で歪みが生じる大音量入力でも警告が出ない。

そのため、本 ADR では [ADR 0006](0006-level-and-loudness-metering.md) のクリップ検出閾値および GUI 縦メーターのクリップ判定を上書きし、`-0.1 dBFS` のサンプル閾値と `0.0 dBTP` の True Peak 閾値による実用的なクリップ検出へ改める。

## 調査した事項

`.worktrees/adr-proposals` のコードベースを調査し、以下の事実を確認した。

- [crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs#L21) では `pub const CLIP_THRESHOLD_LINEAR: f32 = 1.0;` と定義されており、厳密な `0.0 dBFS` を閾値としている。
- [crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs#L496) の `LevelMeter::push_frame` は `!sample.is_finite() || sample.abs() >= CLIP_THRESHOLD_LINEAR` のみを判定して `self.clip_in_bucket` と `self.clip_latched` を立てており、[crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs#L513-L546) の `finish_bucket` で算出する `tp_l` / `tp_r`（4x オーバーサンプリング True Peak）は `clipped` の判定に使われていない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8056) の `TrackMeterLevels::from_channel_and_history` は `let in_clipped = latched || in_peak_l_db >= 0.0 || in_peak_r_db >= 0.0;` と判定し、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8083) は `let out_clipped = (ch.enabled && latched) || out_peak_l_db >= 0.0 || out_peak_r_db >= 0.0;` と判定しているため、GUI 縦メーターの赤表示閾値も `0.0 dB` に固定されている。
- [crates/voxid/tests/adr0006_metering.rs](../../crates/voxid/tests/adr0006_metering.rs#L153-L170) の `adr0006_i4_i5_clip_threshold_and_latch` は、`0.9999` を非クリップ、`1.0` をクリップかつラッチとして検証している。

## 実装すること

### 1. `LevelMeter` のクリップ検出閾値と True Peak 判定の追加

[crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs#L21) の `CLIP_THRESHOLD_LINEAR` を `-0.1 dBFS` 相当の `0.9885531`（`10.0_f32.powf(-0.1 / 20.0)`）へ引き下げる。あわせて、True Peak の線形クリップ閾値 `TRUE_PEAK_CLIP_THRESHOLD_LINEAR: f32 = 1.0`（`0.0 dBTP`）を定義する。

`push_frame` での `!sample.is_finite() || sample.abs() >= CLIP_THRESHOLD_LINEAR` の判定に加え、`finish_bucket` で算出したチャンネルごとの 4x オーバーサンプリング True Peak `tp_l` または `tp_r` が `1.0`（`0.0 dBTP`）以上に達した場合も `clip_in_bucket` および `clip_latched` を `true` にする。これにより、16-bit/24-bit PCM のフルスケール飽和とインターサンプルクリップの両方を確実に検出する。

### 2. GUI 縦メーターのクリップ表示閾値の統一

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8046-L8096) の `TrackMeterLevels::from_channel_and_history` における `in_clipped` および `out_clipped` の判定閾値を `-0.1 dB` へ引き下げ、True Peak ホールド値も含めて統一する。

具体的には、`in_clipped` は `latched`、入力サンプルピーク（`in_peak_l_db` / `in_peak_r_db`）が `-0.1` 以上、または入力 True Peak ホールド値（`history.true_peak_hold_dbtp`）が `-0.1` 以上のときに `true` とする。`out_clipped` は `ch.enabled && latched`、出力サンプルピーク（`out_peak_l_db` / `out_peak_r_db`）が `-0.1` 以上、または出力 True Peak ホールド値（`out_peak_hold_db`）が `-0.1` 以上のときに `true` とする。

### 3. 既存テストの更新と [ADR 0006](0006-level-and-loudness-metering.md) の部分上書き

[crates/voxid/tests/adr0006_metering.rs](../../crates/voxid/tests/adr0006_metering.rs#L153-L170) のクリップ閾値テストを新仕様に合わせて更新する。`0.98` を非クリップ境界とし、`-0.1 dBFS` 相当（`0.9885531` 以上）のサンプル入力、負側（`-0.9885531` 以下）、非有限値（`NaN`・無限大）、およびサンプル値が `0.98` 未満でも 4x True Peak が `0.0 dBTP`（`1.0`）以上になる入力で `clipped` と `clip_latched()` が真になることを検証する。

本 ADR の採択時、[ADR 0006](0006-level-and-loudness-metering.md) のステータスを `superseded`（クリップ閾値規則の部分上書き：`Supersedes clip threshold rule in ADR 0006`）として記録する。

## 実装しないこと

- クリップを検出した際に音声信号自体をソフトクリップまたはリミッターで減衰させる処理（計測と表示の閾値変更のみを行う）。
- `LevelMeter` の RMS、LUFS（Momentary / Short-term）、K 特性フィルタ係数、およびバケット長（480 フレーム / 10 ms）の変更。
- ユーザー設定によるクリップ閾値の可変化（`-0.1 dBFS` / `0.0 dBTP` を固定の既定仕様とする）。

## 型とデータ構造

[crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs#L20-L22) の定数を次のように変更・追加する。

```rust
/// Sample magnitude at or above which clipping is reported (-0.1 dBFS).
pub const CLIP_THRESHOLD_LINEAR: f32 = 0.988_553_1;
/// 4x oversampled True Peak magnitude at or above which clipping is reported (0.0 dBTP).
pub const TRUE_PEAK_CLIP_THRESHOLD_LINEAR: f32 = 1.0;
```

## 不変条件

- `I1`: `LevelFrame::clipped` および `LevelMeter::clip_latched()` は、バケット内に絶対値が `CLIP_THRESHOLD_LINEAR`（`0.9885531`、`-0.1 dBFS`）以上のサンプル、非有限（`NaN`・無限大）のサンプル、または 4x オーバーサンプリング True Peak が `1.0`（`0.0 dBTP`）以上となる信号が一つ以上あるときに限り真になり、`clip_latched()` は `reset_clip` または `reset` を呼ぶまで真を保持する。
- `I2`: `TrackMeterLevels::from_channel_and_history` は、`in_clipped` を `clip_latched`、入力サンプルピークが `-0.1 dBFS` 以上、または `true_peak_hold_dbtp` が `-0.1 dBTP` 以上のときに限り真とし、`out_clipped` を `ch.enabled && clip_latched`、出力サンプルピークが `-0.1 dBFS` 以上、または `out_peak_hold_db` が `-0.1 dBTP` 以上のときに限り真とする。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 最大サンプル絶対値 `0.98`、True Peak `< 0.0 dBTP` のバケット | `clipped == false`、`clip_latched() == false` | `I1` |
| 最大サンプル絶対値 `0.9885531`（`-0.1 dBFS`）または `-0.9885531` のバケット | `clipped == true`、`clip_latched() == true` | `I1` |
| 16-bit PCM 最大値 `32767.0 / 32768.0` のサンプルを含むバケット | `clipped == true`、`clip_latched() == true` | `I1` |
| サンプル絶対値 `< 0.9885531` かつ 4x True Peak `>= 1.0`（`0.0 dBTP`）のバケット | `clipped == true`、`clip_latched() == true` | `I1` |
| `NaN` または `±inf` を含むバケット | `clipped == true`、`clip_latched() == true` | `I1` |
| クリップ後に `reset_clip()` を呼ばず無音バケットを処理 | `clipped == false`、`clip_latched() == true` | `I1` |
| `latched == false`、`in_peak_l_db == -0.2`、`true_peak_hold_dbtp == -0.1` | `in_clipped == true` | `I2` |
| `ch.enabled == true`、`latched == false`、`out_peak_l_db == -0.1` | `out_clipped == true` | `I2` |
| `ch.enabled == false`、`latched == true`、出力ピーク `< -0.1` | `in_clipped == true`、`out_clipped == false` | `I2` |

## 受けいれ条件

- `A1`: `CLIP_THRESHOLD_LINEAR` が `0.9885531`（`-0.1 dBFS`）に更新され、`LevelMeter` が `-0.1 dBFS` 以上のサンプル、非有限値、および `0.0 dBTP` 以上の 4x True Peak で `clip_in_bucket` と `clip_latched` を立てる。
- `A2`: `TrackMeterLevels::from_channel_and_history` の `in_clipped` / `out_clipped` が `-0.1 dB` 閾値および True Peak ホールド値と `clip_latched` で統一して赤表示判定を行う。
- `A3`: 更新後の [crates/voxid/tests/adr0006_metering.rs](../../crates/voxid/tests/adr0006_metering.rs) および `cargo test -p voxid -p voxid-gui` がパスする。

## テスト設計

`crates/voxid` および `crates/voxid-gui` のテストで以下を検証する。

- `ADR 0049 I1, A1`: [crates/voxid/tests/adr0006_metering.rs](../../crates/voxid/tests/adr0006_metering.rs) の `adr0006_i4_i5_clip_threshold_and_latch` を `adr0049_i1_clip_threshold_and_true_peak_latch` へ更新（または新テスト追加）し、`0.98` で非クリップ、`0.9885531`・`-0.9885531`・`32767.0 / 32768.0`・`NaN`・およびサンプル値 `< 0.98` かつ True Peak `>= 0.0 dBTP` となる高周波/位相シフト正弦波で `clipped` と `clip_latched()` が真になることを検証する。
- `ADR 0049 I2, A2`: `crates/voxid-gui` の単体テストで `TrackMeterLevels::from_channel_and_history` に `-0.2 dB`（非クリップ）、`-0.1 dB`（クリップ）、`true_peak_hold_dbtp == -0.1`（クリップ）、および `ch.enabled == false` の境界ケースを与え、`in_clipped` と `out_clipped` の期待値を検証する。
- `ADR 0049 A3`: 実装後に `cargo test -p voxid -p voxid-gui` を実行し、全テストがパスすることを確認する。

## トレードオフ

サンプル閾値を `0.0 dBFS` から `-0.1 dBFS` へ引き下げることで、デジタル上で歪みなく `-0.05 dBFS` 程度に正規化された既成音源を再生した場合にもクリップ表示が点灯する。しかし、実機マイク入力やオーディオインタフェースのフルスケール飽和を見逃して収録が破綻するリスクを防ぐ実用上の利益が上回る。また、True Peak `0.0 dBTP` をクリップ判定に含めることで、サンプル間のアナログ再構成歪みも早期に検知できる。

## 参考文献

- [ADR 0006: コアライブラリのレベルメーターとラウドネスメーターの DSP](0006-level-and-loudness-metering.md)
- [ADR 0028: 縦型レベルメーターとピークホールド表示](0028-waveform-vertical-level-meters.md)
