# ADR 0006: コアライブラリのレベルメーターとラウドネスメーターの DSP

Status: accepted-pending

## 文脈

[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) は、縦並び 2D 波形ビューの各トラックに L と R の Peak と RMS、True Peak（dBTP）、LUFS、および CLIP 表示を描くことを決めた。
そのために、オーディオスレッドは約 10 ms ごとに固定サイズの `WaveformBucket` を SPSC リングバッファへ書き込む。
しかし、[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) は音声 DSP の詳細を別 ADR に回しており、`WaveformBucket` の各値をどの式で計算するかは決まっていない。

一方、計測の処理は GUI だけでなく CLI や外部プログラムからも使う。
[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) は、コアライブラリ `crates/voxid` が OS 固有 API に依存せず、`wasm32-unknown-unknown` と `wasm32-wasip2` でもビルドとテストができることを求めている。
また、[ADR 0002](0002-virtual-audio-device-backend.md) は音声フォーマットを 48 kHz のステレオに限り、リアルタイムコールバック中のヒープ確保を禁じている。

そのため、本 ADR では、`crates/voxid` に置くレベルとラウドネスの計測処理について、計測値の定義、規格に従う係数、バケットの周期、dB 変換の下限、およびオーディオスレッドでの制約を決める。

本 ADR で使う語を次のように定義する。

- サンプルピーク: 48 kHz のサンプル値の絶対値の最大。
- True Peak: サンプルの間を含む連続時間の波形の絶対値の最大の推定値。単位は dBTP（フルスケールを 0 dB とする True Peak の dB 値）。
- dBFS: フルスケール 1.0 を 0 dB とする振幅の dB 値。
- K 特性: ITU-R BS.1770 が定める 2 段の前置フィルタ（シェルビングフィルタとハイパスフィルタ）による周波数重み付け。
- LUFS: K 特性で重み付けした平均二乗から求めるラウドネスの絶対値の単位。ITU-R BS.1770-4 では LKFS と書く。
- Momentary ラウドネス: 400 ms の矩形窓で求めるラウドネス。
- Short-term ラウドネス: 3 s の矩形窓で求めるラウドネス。
- バケット: 計測値を一つにまとめる 480 フレーム（48 kHz で 10 ms）の区間。

## 調査した事項

ITU-R BS.1770-4 の PDF を ITU の配布 URL から取得して読んだ（[参考文献](#参考文献) の 1）。
K 特性の 1 段目（頭部の音響効果を表すシェルビングフィルタ）の 48 kHz での係数は、Table 1 で `b0 = 1.53512485958697`、`b1 = -2.69169618940638`、`b2 = 1.19839281085285`、`a1 = -1.69065929318241`、`a2 = 0.73248077421585` である。
2 段目（RLB 特性のハイパスフィルタ）の係数は、Table 2 で `b0 = 1.0`、`b1 = -2.0`、`b2 = 1.0`、`a1 = -1.99004745483398`、`a2 = 0.99007225036621` である。
両表の係数は 48 kHz 用であり、ほかのサンプリングレートでは同じ周波数特性になる係数を選ぶよう書かれている。

同じく ITU-R BS.1770-4 の Annex 1 では、チャンネルごとの平均二乗 `z_i` から、ラウドネスを `-0.691 + 10 log10(Σ G_i z_i)` で求める（式 (2)）。
L と R の重み `G_L` と `G_R` は、どちらも 1.0 である（Table 3）。
0 dBFS で 997 Hz の正弦波を L、C、R のいずれか一つのチャンネルに入れると、-3.01 LKFS を示すと書かれている。
Integrated ラウドネスのゲートは、75% ずつ重なる 400 ms のブロックに、-70 LKFS の絶対しきい値と、絶対しきい値で求めた値から 10 を引いた相対しきい値を順に当てる方式である（式 (5) から式 (7)）。

ITU-R BS.1770-4 の Annex 2 は、True Peak の推定を、4 倍オーバーサンプリング、ローパスフィルタ、絶対値、dB TP への変換の順で行う。
12.04 dB の減衰は整数演算の余裕のためであり、浮動小数点で計算するときは要らないと書かれている。
要件を満たす一例として、次数 48、4 位相の補間 FIR の係数表（位相ごとに 12 個）が載っている。
付録（informative）には、4 倍オーバーサンプリングでの最大の読み落としが、正規化周波数 0.45 で 0.554 dB、0.5 で 0.688 dB であるという表がある。

EBU Tech 3341（2023 年 11 月の V4）の PDF を EBU の配布 URL から取得して読んだ（[参考文献](#参考文献) の 2）。
'EBU Mode' の Momentary ラウドネスは長さ 0.4 s のスライドする矩形窓でゲートなし、Short-term ラウドネスは長さ 3 s のスライドする矩形窓でゲートなしである。
'live meter' での Short-term の更新は 10 Hz 以上、Integrated の更新は 1 Hz 以上と定められている。
'live meter' では Momentary、Short-term、Integrated の三つの時間尺度をすべて使えなければならず、Momentary と Short-term の最大値も表示できなければならない。
また、矩形窓の後でアタックやリリースをさらに遅くすることを 'EBU Mode' では禁じている。

EBU Tech 3341 の Table 1 は、48 kHz の最小要件の試験信号と許容差を定めている。
本 ADR の不変条件で使う試験と期待値は次のとおりである。

| 試験 | 信号 | 期待値と許容差 |
| --- | --- | --- |
| 1 | ステレオ同相の 1000 Hz 正弦波、各チャンネルのピーク -23.0 dBFS、20 s | M と S が -23.0 ±0.1 LUFS |
| 2 | 試験 1 と同じ信号を -33.0 dBFS で | M と S が -33.0 ±0.1 LUFS |
| 9 | -20.0 dBFS で 1.34 s と -30.0 dBFS で 1.66 s の組を 5 回 | S が -23.0 ±0.1 LUFS、3 s 以降は一定 |
| 11 | live meter 向け。i = 0 から 19 で、無音 i × 0.15 s、-38.0 + i dBFS で 3 s、無音 3 - i × 0.15 s | S の最大値が順に -38.0 から -19.0 ±0.1 LUFS |
| 12 | -20.0 dBFS で 0.18 s と -30.0 dBFS で 0.22 s の組を 25 回 | M が -23.0 ±0.1 LUFS、1 s 以降は一定 |
| 14 | live meter 向け。i = 0 から 19 で、無音 i × 20 ms、-38.0 + i dBFS で 400 ms、無音 400 - i × 20 ms | M の最大値が順に -38.0 から -19.0 ±0.1 LUFS |
| 15 | 周波数 fs/4、振幅 0.50 FFS、位相 0.0 度、10 ms のフェードインとフェードアウト | True Peak の最大が -6.0 +0.2/-0.4 dBTP |
| 16 | fs/4、0.50 FFS、位相 45.0 度 | -6.0 +0.2/-0.4 dBTP |
| 17 | fs/6、0.50 FFS、位相 60.0 度 | -6.0 +0.2/-0.4 dBTP |
| 18 | fs/8、0.50 FFS、位相 67.5 度 | -6.0 +0.2/-0.4 dBTP |
| 19 | fs/4、1.41 FFS、位相 45.0 度 | +3.0 +0.2/-0.4 dBTP |

試験 20 から 23 は、4 fs で合成した信号をローパスフィルタで帯域制限してから fs へ間引いた信号であり、期待値は 0.0 +0.2/-0.4 dBTP である。
EBU Tech 3341 は、各計測の前にメーターをリセットすることも求めている。
また、校正の確認には、両チャンネル同相でピーク -18 dBFS の 1 kHz 正弦波を使い、メーターが -18.0 LUFS を示すことを勧めている。

ITU-R BS.1770 の最新版として、ITU-R BS.1770-5（2023 年 11 月）の PDF も ITU から取得できた（[参考文献](#参考文献) の 3）。
ただし、BS.1770-5 の本文は読んでおらず、BS.1770-4 からの係数や True Peak の手順の変更の有無は未確認である。
EBU Tech 3341 の試験信号のファイル（tech.ebu.ch/loudness で配布と書かれている）は取得しておらず、配布条件も未確認である。

リポジトリ内では、[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の `WaveformBucket` が `channel_id`、`seq`、`peak_l_linear`、`peak_r_linear`、`rms_l_linear`、`rms_r_linear`、`true_peak_dbtp`、`lufs_momentary`、`clipped` の 9 フィールドを持つことを確かめた。
同 ADR の `Timebase::visible_bucket_count` は、1 バケットを 10 ms として 500 ms で 50 個、10 s で 1000 個を返す。
[ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) は、ステレオ 1 フレームを `StereoFrame = [f32; 2]` と定めている。
[ADR 0002](0002-virtual-audio-device-backend.md) の `RealtimeAudioSlice` は、長さ `frames_per_buffer * 2` のインターリーブされた `f32` のバッファを渡す。

## 実装すること

`crates/voxid` に `metering` モジュールを追加し、ステレオ信号 1 系統ぶんの計測器 `LevelMeter` を実装する。
`LevelMeter` は標準ライブラリの OS 依存の機能（スレッド、時刻、ファイル）を使わず、四則演算と `log10` などの数学関数だけで計算する。
そのため、`wasm32-unknown-unknown` と `wasm32-wasip2` でもネイティブと同じ結果を返す。

### サンプリングレートとバケット

`LevelMeter` は 48 kHz だけを受け付け、ほかのレートを指定すると生成時にエラーを返す。
この制限は [ADR 0002](0002-virtual-audio-device-backend.md) の `AudioFormat` が 48 kHz だけを許すことに合わせたものであり、K 特性の係数も ITU-R BS.1770-4 の 48 kHz の表の値をそのまま定数として持つ。

計測値は 480 フレーム（10 ms）のバケットごとに一つの `LevelFrame` にまとめる。
バケットの境界はコールバックのバッファ長と無関係に、`LevelMeter` の生成またはリセットからの累計フレーム数で決める。
バッファ長が 480 の倍数でないときは、余ったフレームを次の呼び出しへ持ち越す。
したがって、同じ信号をどのような長さに分けて渡しても、出てくる `LevelFrame` の列は同じになる。
この周期は [ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の「1 バケットを 10 ms」とする前提と一致し、EBU Tech 3341 の Short-term の更新 10 Hz 以上も満たす。

### Peak と RMS

Peak は、バケット内の L と R それぞれのサンプルピーク（サンプルの絶対値の最大）を線形値で求める。
RMS は、バケット内の L と R それぞれの 480 サンプルの二乗平均の平方根を、周波数重み付けなしの線形値で求める。
RMS を dBFS にするときは `20 log10(rms)` とし、正弦波の RMS を 0 dBFS に合わせる +3.01 dB の補正は行わない。
そのため、ピーク 0 dBFS の正弦波の RMS は約 -3.01 dBFS を示す。

### クリップ検出とラッチ

クリップは、サンプルの絶対値が `1.0`（0 dBFS）以上になったこととする。
`f32` の処理系では 1.0 を超える値も途中で表せるが、出力デバイスへ渡すときに切り詰められるため、1.0 以上をすべてクリップとして扱う。
NaN と無限大のサンプルもクリップとして扱い、計測の計算にはそのサンプルを 0.0 として入れる。
これにより、一つの異常なサンプルで K 特性フィルタの内部状態が NaN になり、以後の計測値がすべて壊れることを防ぐ。

`LevelFrame::clipped` は、そのバケットの中でクリップが起きたかどうかだけを示し、ラッチしない。
画面の CLIP 表示のラッチは、[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の `TrackWaveformHistory::clip_latched` が受け持つ。
一方、GUI を持たない CLI やライブラリの利用者のために、`LevelMeter` 自身もクリップのラッチを持つ。
このラッチはクリップが起きると真になり、`reset_clip` か `reset` を呼ぶまで偽に戻らない。

True Peak がサンプルの間で 0 dBTP を超えても、サンプル値が 1.0 未満であればクリップとはしない。
サンプル間のオーバーは、`true_peak_dbtp` が 0 を超えることで示す。

### True Peak

True Peak は、ITU-R BS.1770-4 Annex 2 の手順に従い、チャンネルごとに 4 倍オーバーサンプリングの補間 FIR で求める。
FIR の係数は Annex 2 の表の 4 位相 × 12 個の値をそのまま使う。
計算は浮動小数点で行うため、12.04 dB の減衰とその補償は行わない。
各サンプルを入れるたびに 4 位相の出力の絶対値を求め、バケット内の最大を保持する。
さらに、そのバケットのサンプルピークとも比べて大きいほうを採り、True Peak がサンプルピークより小さくならないようにする。
バケットの `true_peak_dbtp` は L と R の大きいほうを `20 log10` で dBTP にした値とする。
FIR の遅延線（位相ごとに 12 サンプル）は生成時に確保した固定長配列であり、バケットをまたいで保持する。

### K 特性と Momentary と Short-term のラウドネス

K 特性は、ITU-R BS.1770-4 の Table 1 と Table 2 の係数を使った 2 段の双二次フィルタを、L と R それぞれに直列につないで実装する。
フィルタの状態と二乗和の累算は、長い窓での丸め誤差を抑えるため `f64` で持つ。

ラウドネスの窓はバケット単位で作る。
バケットごとに、K 特性を通した L と R の二乗和 `e_b = Σ (y_L² + y_R²)` を求める。
L と R の重みは ITU-R BS.1770-4 の Table 3 のとおり 1.0 であるため、二乗和をそのまま足す。
`e_b` は、40 個（400 ms）と 300 個（3 s）の固定長リング配列に入れる。

Momentary ラウドネスは、直近 40 バケットの `e_b` の和を 19200 で割った値 `z` から、`-0.691 + 10 log10(z)` で求める。
Short-term ラウドネスは、直近 300 バケットの `e_b` の和を 144000 で割った値から同じ式で求める。
どちらも矩形窓であり、ゲートも、窓の後の平滑化も行わない。
窓の和は、浮動小数点の誤差がたまらないよう、移動和の差分更新ではなく、バケットごとにリング配列全体を足し直して求める。
生成やリセットの直後で窓が埋まっていない間は、まだ来ていないバケットを 0 として扱い、窓の長さで割る。
そのため、計測を始めてから 400 ms（Short-term は 3 s）の間は値が下から立ち上がる。

窓は 10 ms ごとにずれるため、サンプル単位でずれる窓と比べると、窓の位置が最大 10 ms 粗い。
それでも、EBU Tech 3341 の試験 9、11、12、14 は信号の区切りがすべて 10 ms の倍数であるため、バケット単位の窓でも期待値どおりの値になる。

### dB 変換の下限

dBFS、dBTP、LUFS へ変換するときの下限 `METER_FLOOR_DB` を -120.0 dB とする。
入力が 0 のときの `log10(0)` は負の無限大になるため、変換結果が -120.0 を下回るときは -120.0 にする。
これにより、無音を入れたときの計測値はすべて -120.0 になり、`LevelFrame` は NaN や無限大を含まない。
-120.0 dB は、[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の dBFS グリッドの最下段 -48 dBFS より十分に低い。

### オーディオスレッドでの制約

`LevelMeter` の状態（フィルタの状態、FIR の遅延線、リング配列、バケットの累算）はすべて固定長であり、`LevelMeter` 自体を生成するときに確保が終わる。
`process_frames` と `process_interleaved` は、ヒープの確保と解放、ロック、ブロックする呼び出しを行わない。
計測結果は、呼び出し側が渡すクロージャへ `&LevelFrame` として渡す。
呼び出し側は、そのクロージャの中で `WaveformBucket` に詰め替え、SPSC リングバッファへ書き込む。

### `WaveformBucket` への詰め替え

`LevelFrame` から [ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の `WaveformBucket` へは、次の表のとおりにフィールドを写す。
`WaveformBucket` と `ChannelId` を定義するクレートは [ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) で決まっていないため、詰め替えの関数は `WaveformBucket` を定義する側に置く。
本 ADR は `WaveformBucket` のフィールドを変えない。

| `WaveformBucket` のフィールド | 写す値 |
| --- | --- |
| `channel_id` | 呼び出し側が持つ計測対象の `ChannelId` |
| `seq` | `LevelFrame::seq` |
| `peak_l_linear`、`peak_r_linear` | `LevelFrame::peak_linear[0]`、`[1]` |
| `rms_l_linear`、`rms_r_linear` | `LevelFrame::rms_linear[0]`、`[1]` |
| `true_peak_dbtp` | `LevelFrame::true_peak_dbtp` |
| `lufs_momentary` | `LevelFrame::lufs_momentary` |
| `clipped` | `LevelFrame::clipped` |

`LevelFrame::lufs_short_term` に当たるフィールドは `WaveformBucket` に無いため、GUI へは渡らない。
GUI で Short-term ラウドネスを表示するには、`WaveformBucket` を変える別の ADR が要る。

`LevelFrame::seq` は `LevelMeter` ごとに 0 から始まり、バケットごとに 1 ずつ増える。
`seq` は `reset` でも 0 に戻さず、UI 側の履歴で順序が逆転しないようにする。

## 実装しないこと

Integrated ラウドネスは本 ADR では実装しない。
Integrated ラウドネスは、計測開始からのすべての 400 ms ブロックのラウドネスを保存し、更新のたびにしきい値を計算し直す必要があり、保存量が計測時間に比例して増える。
これをオーディオスレッドでヒープ確保なしに扱う方式は、本 ADR の範囲を超えるため、必要になったときに別の ADR で決める。

同じ理由で、Loudness Range（LRA）、Momentary と Short-term の最大値の保持、および計測の一時停止と再開も実装しない。
そのため、本 ADR の `LevelMeter` は、EBU Tech 3341 の 'EBU Mode' の 'live meter' に準拠するとは称さない。
本 ADR が保証するのは、Momentary、Short-term、True Peak の値が、[調査した事項](#調査した事項) に挙げた EBU Tech 3341 の試験の許容差に収まることだけである。

48 kHz 以外のサンプリングレート用の係数の計算、5.1 チャンネルなどのステレオ以外のチャンネル構成、および LFE の扱いは実装しない。
ITU-R BS.1771 が定める IIR による Momentary ラウドネスも実装しない。

EBU Tech 3341 の試験 20 から 23 の信号は、4 fs での合成と帯域制限が要り、テストの中で作るには別の高精度なリサンプラーが要る。
そのため、本 ADR の自動テストには含めない。

どの信号点（変換前、変換後、出力バス）に `LevelMeter` を置くか、および `WaveformBucket` を SPSC リングバッファへ書く処理は、[ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) と [ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の実装の範囲とする。

## 型とデータ構造

`crates/voxid` の `metering` モジュールに次の定数と型を定義する。
`StereoFrame` は [ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) の定義を使う。

```rust
use crate::StereoFrame; // ADR 0003 の `pub type StereoFrame = [f32; 2];`

/// 計測器が受け付ける唯一のサンプリングレート。
pub const METER_SAMPLE_RATE_HZ: u32 = 48_000;
/// 1 バケットのフレーム数（48 kHz で 10 ms）。
pub const BUCKET_FRAMES: usize = 480;
/// Momentary ラウドネスの窓のバケット数（400 ms）。
pub const MOMENTARY_BUCKETS: usize = 40;
/// Short-term ラウドネスの窓のバケット数（3 s）。
pub const SHORT_TERM_BUCKETS: usize = 300;
/// dBFS、dBTP、LUFS へ変換するときの下限。
pub const METER_FLOOR_DB: f32 = -120.0;
/// これ以上の絶対値のサンプルをクリップとする。
pub const CLIP_THRESHOLD_LINEAR: f32 = 1.0;
/// ITU-R BS.1770-4 の式 (2) の定数。
pub const LOUDNESS_OFFSET_DB: f64 = -0.691;

/// 双二次フィルタの係数（a0 を 1 に正規化した形）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoefficients {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

/// ITU-R BS.1770-4 Table 1（K 特性の 1 段目、48 kHz）。
pub const K_WEIGHTING_STAGE1_48K: BiquadCoefficients = BiquadCoefficients {
    b0: 1.53512485958697,
    b1: -2.69169618940638,
    b2: 1.19839281085285,
    a1: -1.69065929318241,
    a2: 0.73248077421585,
};

/// ITU-R BS.1770-4 Table 2（K 特性の 2 段目、48 kHz）。
pub const K_WEIGHTING_STAGE2_48K: BiquadCoefficients = BiquadCoefficients {
    b0: 1.0,
    b1: -2.0,
    b2: 1.0,
    a1: -1.99004745483398,
    a2: 0.99007225036621,
};

/// ITU-R BS.1770-4 Annex 2 の 4 位相、位相ごとに 12 タップの補間 FIR の係数。
/// 値は Annex 2 の表の Phase 0 から Phase 3 の列をそのまま写す。
pub const TRUE_PEAK_FIR_48K: [[f32; 12]; 4] = [/* Annex 2 の表の 48 個の値 */];

/// Transposed Direct Form II の双二次フィルタ。
#[derive(Debug, Clone, Copy)]
struct Biquad {
    coefficients: BiquadCoefficients,
    s1: f64,
    s2: f64,
}

/// 1 チャンネルぶんの True Peak 推定器。
#[derive(Debug, Clone, Copy)]
struct TruePeakDetector {
    /// 直近 12 サンプルの遅延線（固定長）。
    history: [f32; 12],
    position: usize,
    /// 現在のバケットでの補間値の絶対値の最大。
    bucket_max: f32,
}

/// 1 チャンネルぶんの計測状態。
#[derive(Debug, Clone, Copy)]
struct ChannelMeterState {
    k_stage1: Biquad,
    k_stage2: Biquad,
    true_peak: TruePeakDetector,
    /// 現在のバケットでのサンプルピーク。
    bucket_peak: f32,
    /// 現在のバケットでの重み付けなしの二乗和。
    bucket_sum_squares: f64,
    /// 現在のバケットでの K 特性を通した二乗和。
    bucket_k_energy: f64,
}

/// ステレオ 1 系統の計測器。すべての状態は固定長で、生成後にヒープを使わない。
pub struct LevelMeter {
    channels: [ChannelMeterState; 2],
    frames_in_bucket: usize,
    momentary_energies: [f64; MOMENTARY_BUCKETS],
    short_term_energies: [f64; SHORT_TERM_BUCKETS],
    /// 次に書くリング配列の位置（バケットの累計数を窓の長さで割った余り）。
    buckets_written: u64,
    next_seq: u64,
    clip_in_bucket: bool,
    clip_latched: bool,
}

/// 1 バケット（10 ms）ぶんの計測結果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelFrame {
    /// 計測器ごとに 0 から始まり、バケットごとに 1 増える。`reset` では戻さない。
    pub seq: u64,
    /// L と R のサンプルピーク（線形値、0.0 以上）。
    pub peak_linear: [f32; 2],
    /// L と R の重み付けなしの RMS（線形値、0.0 以上）。
    pub rms_linear: [f32; 2],
    /// L と R の True Peak の大きいほう（dBTP、METER_FLOOR_DB 以上）。
    pub true_peak_dbtp: f32,
    /// Momentary ラウドネス（LUFS、METER_FLOOR_DB 以上）。
    pub lufs_momentary: f32,
    /// Short-term ラウドネス（LUFS、METER_FLOOR_DB 以上）。
    pub lufs_short_term: f32,
    /// このバケットでクリップが起きたか（ラッチしない）。
    pub clipped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeterError {
    /// 48_000 以外のサンプリングレートを指定した。
    UnsupportedSampleRate(u32),
    /// インターリーブされたバッファの長さが 2 の倍数でない。
    OddInterleavedLength(usize),
}

impl LevelMeter {
    /// 48 kHz 以外では `MeterError::UnsupportedSampleRate` を返す。
    pub fn new(sample_rate_hz: u32) -> Result<Self, MeterError>;

    /// フレーム列を計測し、バケットが埋まるたびに `emit` を呼ぶ。
    pub fn process_frames<F: FnMut(&LevelFrame)>(&mut self, frames: &[StereoFrame], emit: F);

    /// インターリーブされた L と R のサンプル列を計測する。
    /// 長さが奇数のときは何も計測せず `MeterError::OddInterleavedLength` を返す。
    pub fn process_interleaved<F: FnMut(&LevelFrame)>(
        &mut self,
        samples: &[f32],
        emit: F,
    ) -> Result<(), MeterError>;

    /// 前回の `reset_clip` または `reset` からクリップが起きたか。
    pub fn clip_latched(&self) -> bool;

    /// クリップのラッチだけを解除する。
    pub fn reset_clip(&mut self);

    /// `seq` を除くすべての状態（フィルタ、遅延線、窓、持ち越し、ラッチ）を生成直後に戻す。
    pub fn reset(&mut self);
}

/// 線形の振幅を dBFS に変換する。結果は METER_FLOOR_DB 以上の有限値になる。
pub fn linear_to_dbfs(linear: f32) -> f32;
```

## CLI の呼び出しとヘルプ

本 ADR は CLI のコマンドとオプションを追加も変更もしない。
CLI から計測値を表示する機能は、必要になったときに別の ADR で決める。

## 不変条件

- I1: 0.0 だけのフレームを入れたとき、各 `LevelFrame` の `peak_linear` と `rms_linear` はすべて 0.0、`true_peak_dbtp`、`lufs_momentary`、`lufs_short_term` はすべて `METER_FLOOR_DB`（-120.0）、`clipped` は偽である。
- I2: 生成またはリセットの後に累計 `n` フレームを入れたとき、`emit` が呼ばれる回数は `n / 480`（切り捨て）であり、同じフレーム列をどのように分けて `process_frames` に渡しても、出てくる `LevelFrame` の列はビット単位で同じである。
- I3: どの `LevelFrame` でも、チャンネルごとに `0.0 <= rms_linear[c] <= peak_linear[c]` が成り立ち、`true_peak_dbtp >= linear_to_dbfs(max(peak_linear[0], peak_linear[1]))` が成り立つ。
- I4: `LevelFrame::clipped` は、そのバケットに絶対値が 1.0 以上のサンプルか、NaN か無限大のサンプルが一つ以上あるときに限り真である。
- I5: `clip_latched` は、クリップのあるバケットを処理した後は、`reset_clip` か `reset` を呼ぶまで真のままである。
- I6: NaN や無限大のサンプルを含む入力を入れても、それ以降のすべての `LevelFrame` の数値フィールドは有限であり、dB の値は `METER_FLOOR_DB` 以上である。
- I7: `process_frames` と `process_interleaved` の実行中に、ヒープの確保と解放の回数は 0 である。
- I8: EBU Tech 3341 の試験 1 と試験 2 の信号を 48 kHz で入れたとき、信号の開始から 3 s 以降のすべてのバケットで、`lufs_momentary` と `lufs_short_term` は、それぞれ -23.0 ±0.1 LUFS と -33.0 ±0.1 LUFS に収まる。
- I9: EBU Tech 3341 の試験 9 の信号では開始から 3 s 以降の `lufs_short_term` が、試験 12 の信号では開始から 1 s 以降の `lufs_momentary` が、どのバケットでも -23.0 ±0.1 LUFS に収まる。
- I10: EBU Tech 3341 の試験 11 と試験 14 の信号を一続きで入れたとき、i 番目（i = 0 から 19）の区間での `lufs_short_term`（試験 11）と `lufs_momentary`（試験 14）の最大値は、-38.0 + i ±0.1 LUFS に収まる。
- I11: EBU Tech 3341 の試験 15 から 18 の信号では `true_peak_dbtp` の最大値が -6.4 以上 -5.8 以下、試験 19 の信号では +2.6 以上 +3.2 以下に収まる。
- I12: `reset` を呼んだ後に入れた信号に対する `LevelFrame` の列は、`seq` を除き、新しく生成した `LevelMeter` に同じ信号を入れたときの列と同じである。
- I13: `LevelMeter::new` は、48000 のときに限り `Ok` を返し、それ以外の値では `Err(MeterError::UnsupportedSampleRate(rate))` を返す。
- I14: `LevelFrame::seq` は、同じ `LevelMeter` から出る列の中で、`reset` をはさんでも、直前の値に 1 を足した値になる。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空のスライス | `emit` は呼ばれず、状態は変わらない | I2 |
| 479 フレーム | `emit` は呼ばれず、479 フレームを持ち越す | I2 |
| 480 フレーム | `emit` がちょうど 1 回呼ばれる | I2 |
| 481 フレーム | `emit` が 1 回呼ばれ、1 フレームを持ち越す | I2 |
| 960 フレームを 1 と 959 に分けて渡す | 一度に渡したときと同じ 2 個の `LevelFrame` が出る | I2 |
| 長さ 3 のインターリーブされたスライス | 何も計測せず `Err(MeterError::OddInterleavedLength(3))` を返す | I2 |
| 480 フレームの無音 | すべての dB 値が -120.0、線形値が 0.0、`clipped` が偽 | I1, I6 |
| L に 0.9999 のサンプルが一つだけあるバケット | `clipped` が偽 | I4 |
| L に 1.0 のサンプルが一つだけあるバケット | `clipped` が真、`clip_latched` が真 | I4, I5 |
| クリップの後に無音のバケットを 100 個入れる | 無音のバケットの `clipped` は偽、`clip_latched` は真のまま | I4, I5 |
| R に NaN のサンプルが一つだけあるバケット | `clipped` が真、以後のすべての値が有限 | I4, I6 |
| 生成直後に試験 1 の信号を 390 ms だけ入れる | Momentary の窓が埋まっておらず、`lufs_momentary` が -23.0 より低い | I8 |
| 試験 19（振幅 1.41、サンプル値の最大は 1.0 未満）の信号 | `clipped` は偽のまま、`true_peak_dbtp` は 0 を超える | I4, I11 |
| `LevelMeter::new(44_100)` | `Err(MeterError::UnsupportedSampleRate(44100))` | I13 |

## 受けいれ条件

- A1: `metering` モジュールのテストが、ネイティブのターゲットと `wasm32-wasip2` で通り、`crates/voxid` が `wasm32-unknown-unknown` でビルドできる。
- A2: `LevelFrame` を [ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の `WaveformBucket` へ詰め替える関数が、表のとおりにフィールドを写し、ヒープを確保しない。
- A3: GUI で、両チャンネル同相でピーク -18 dBFS の 1 kHz 正弦波を入れたトラックの LUFS 表示が、3 s 以降に -18.0 LUFS（±0.1）を示す。

## テスト設計

不変条件 I1 から I14 と受けいれ条件 A1、A2 は、`crates/voxid` の単体テストで自動で確かめる。
試験信号は、テストの中で 48 kHz の `f32` として合成し、ファイルには頼らない。
EBU Tech 3341 の試験は各計測の前にメーターをリセットすることを求めているため、試験ごとに新しい `LevelMeter` を使う。

- `adr0006_i1_silence_yields_floor_and_zero`: 無音 1 s を入れ、すべての `LevelFrame` が I1 を満たすことを確かめる。
- `adr0006_i2_bucket_count_and_split_invariance`: 境界の表の 0、479、480、481 フレームと、960 フレームの分け方を変えた入力で、呼ばれる回数と列の一致を確かめる。奇数長のインターリーブされた入力のエラーもここで確かめる。
- `adr0006_i3_rms_peak_true_peak_ordering`: 正弦波、白色雑音、インパルス列で I3 を確かめる。
- `adr0006_i4_i5_clip_threshold_and_latch`: 0.9999、1.0、-1.0、NaN のサンプルを入れ、`clipped` とラッチ、`reset_clip` による解除を確かめる。
- `adr0006_i6_non_finite_input_keeps_outputs_finite`: NaN と無限大を混ぜた後に正弦波を入れ、以後の値が有限であることを確かめる。
- `adr0006_i7_a2_processing_performs_zero_heap_allocations`: [ADR 0002](0002-virtual-audio-device-backend.md) のテストと同じく、確保の回数を数えるグローバルアロケータを使い、`process_frames`、`process_interleaved`、詰め替えの関数の実行中の確保が 0 回であることを確かめる。
- `adr0006_i8_ebu3341_cases_1_2_momentary_short_term`: 試験 1 と試験 2 の信号で I8 を確かめる。
- `adr0006_i9_ebu3341_cases_9_12_window_lengths`: 試験 9 と試験 12 の信号で I9 を確かめる。
- `adr0006_i10_ebu3341_cases_11_14_live_maxima`: 試験 11 と試験 14 の信号を一続きで入れ、区間ごとの最大値で I10 を確かめる。
- `adr0006_i11_ebu3341_cases_15_to_19_true_peak`: 10 ms のフェードインとフェードアウトをつけた試験 15 から 19 の信号で I11 を確かめる。
- `adr0006_i12_reset_matches_fresh_meter`: 任意の信号を入れた後に `reset` し、新しい計測器と列が一致することを確かめる。
- `adr0006_i13_rejects_non_48k_sample_rates`: 0、44100、47999、48000、48001、96000 で I13 を確かめる。
- `adr0006_i14_seq_increments_across_reset`: `reset` をはさんで `seq` が 1 ずつ増えることを確かめる。
- `adr0006_a2_level_frame_to_waveform_bucket_mapping`: 各フィールドに異なる値を入れた `LevelFrame` を詰め替え、表のとおりに写ることを確かめる。

A1 は CI で `cargo test -p voxid`、`cargo build -p voxid --target wasm32-unknown-unknown`、および `wasm32-wasip2` 向けのテストの実行で確かめる。
`wasm32-wasip2` でテストを動かすランナー（wasmtime など）の設定は、[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) の実装で決めるものに従う。

A3 は手で確かめる。
GUI を起動し、両チャンネル同相でピーク -18 dBFS の 1 kHz 正弦波を流す入力を一つ登録し、3 s 以上たった後のトラックの LUFS 表示が -18.0 であることを目視で確かめる。

## トレードオフ

ラウドネスの窓をサンプル単位ではなく 10 ms のバケット単位で動かす設計は、窓の位置が最大 10 ms 粗くなる代わりに、窓の状態を 340 個の `f64` の固定長配列に収められる。
サンプル単位で窓を動かすと、3 s の窓には 1 チャンネルあたり 144000 サンプルの遅延線が要り、計測対象が 20 系統を超えると数十 MB の事前確保になる。
EBU Tech 3341 の Short-term の更新は 10 Hz 以上であり、100 Hz のバケットはこれを満たす。

True Peak に ITU-R BS.1770-4 の例の FIR をそのまま使う設計は、自前でフィルタを設計しない分だけ規格との照合が容易になる。
代わりに、1 サンプルあたり 1 チャンネルで 48 回の積和が要り、K 特性の 2 段の双二次フィルタより重い。
計測対象の数に対する処理時間は未計測であり、予算は実装後のベンチマークで決める。

Integrated ラウドネスを見送る設計は、配信の音量を番組全体で合わせる用途には足りない。
しかし、[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の `WaveformBucket` は Momentary ラウドネスしか持たず、`v1.0.0-rc.1` の画面に Integrated の表示は無い。
そのため、計測時間に比例して増えるブロックの保存をオーディオスレッドで扱う設計は、必要になった時点に回す。

クリップをサンプル値で判定し、True Peak の 0 dBTP 超えを含めない設計は、サンプル間のオーバーを CLIP 表示で見落とす。
代わりに、CLIP 表示はデジタルのフルスケールに実際に達したことだけを示す意味を保ち、サンプル間のオーバーは dBTP の数値で読み取れる。

## 参考文献

1. ITU-R, "Recommendation ITU-R BS.1770-4 (10/2015): Algorithms to measure audio programme loudness and true-peak audio level". https://www.itu.int/dms_pubrec/itu-r/rec/bs/R-REC-BS.1770-4-201510-S!!PDF-E.pdf （2026-12-17 に取得。Annex 1 の Table 1 から Table 3 と式 (1) から式 (7)、Annex 2 と Appendix 1 to Annex 2 を参照）
2. EBU, "Tech 3341: Loudness Metering: 'EBU Mode' metering to supplement EBU R 128 loudness normalization", V4, November 2023. https://tech.ebu.ch/docs/tech/tech3341.pdf （2026-12-17 に取得。2.1、2.2、2.3、2.6、2.9 節と Table 1 を参照）
3. ITU-R, "Recommendation ITU-R BS.1770-5 (11/2023): Algorithms to measure audio programme loudness and true-peak audio level". https://www.itu.int/dms_pubrec/itu-r/rec/bs/R-REC-BS.1770-5-202311-I!!PDF-E.pdf （2026-12-17 に取得。本文は未読）
4. [ADR 0001](0001-crate-layout-cli-and-plaintext-config.md)
5. [ADR 0002](0002-virtual-audio-device-backend.md)
6. [ADR 0003](0003-stereo-mixer-routing-and-snapshots.md)
7. [ADR 0004](0004-gpui-shell-and-2d-waveform-view.md)
8. [docs/roadmap.md](../roadmap.md)
9. [docs/mockups/README.md](../mockups/README.md)
