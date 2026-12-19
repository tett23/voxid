# ADR 0003: ステレオ音声ミキサー、ルーティングエンジンおよびスナップショットの設計

Status: superseded [{"part":"不変条件 I3（等電力ステレオ定位）","by":["docs/adr/0168-unity-gain-center-pan-balance-law.md"],"kind":"replace"}]

## 文脈

`voxid` は OBS Studio の音声ミキサー機能を代替し、配信や収録における音声のルーティングと管理を一元化する目標を持つ。
[ロードマップ](../roadmap.md)の `v1.0.0-rc.1` では、10 個以上の入力チャンネルと 10 個以上の出力バスを同時に扱うステレオ前提のミキサーとルーティングが求められている。

さらに、複数の入力チャンネルを束ねる OBS スタイルの折りたたみ可能な DCA グループと、ミキサー全体を一括で切り替えるプレーンテキストのスナップショットが必要である。
これらを UI や CLI から独立した `voxid` コアライブラリとして設計し、リアルタイム音声処理と設定の再現性を両立させる必要がある。

## 調査した事項

[仕様書](../specifications.md)によれば、現在の `voxid` は単一の Rust クレート（edition 2024）であり、最小限のスケルトンのみが存在する。
音声処理は OBS Studio などの配信ソフトウェアとの接続を想定した 48 kHz のステレオを前提としている。

また、設定やプロファイルは Git で差分管理できるプレーンテキスト形式で保存する方針が定まっている。
ただし、プレーンテキストの具体的なシリアライズ形式（TOML や JSON など）は[ロードマップ](../roadmap.md)の未決事項として残されている。

## 実装すること

`voxid` コアライブラリに、ステレオ前提の音声ミキサーおよびルーティングエンジンを実装する。
入力チャンネルは 10 個以上を同時に扱える構成とし、各入力にゲイン（dB）、有効化とミュート、ソロ（PFL および AFL モニター）、位相反転（φ）、ディレイ補正（ms）、変換バイパス、および等電力ステレオ定位（-100 から +100）を備える。

次に、複数入力を論理的に束ねる OBS スタイルの DCA グループを実装する。
DCA グループは UI 向けの折りたたみ状態を保持し、グループの有効化とミュート、グループソロ、およびメンバー入力のフェーダー位置を変えずに合算されるグループマスターゲインを提供する。

さらに、10 個以上の出力バスと、各入力から任意の出力バスへのセンドルーティングを実装する。
各センドはセンド量（dB）と Pre Fader または Post Fader のタップ切り替えを持ち、各出力バスはマスターゲイン、ミュート、および物理モニターデバイスへ聴取信号を送るモニター切り替えを持つ。

最後に、入力、DCA グループ、出力バス、およびセンドを含むミキサー全体の状態をプレーンテキストへ保存し、任意の状態へ一括で適用できるスナップショット機能を実装する。

## 実装しないこと

声の変換アルゴリズム本体、EQ、ダイナミクス処理、およびサイドチェインダッキングの実装は本 ADR の対象外とする。
これらは `v1.0.0-rc.2` 以降の別 ADR で設計し、本 ADR では変換ステージをバイパスまたは通過させるフックのみを定義する。

また、GPUI を用いたミキサー画面の描画や CLI サブコマンドの実装、および仮想音声デバイスドライバのバックエンド接続も本 ADR には含めない。
プレーンテキスト設定フォーマットの最終選定（TOML か JSON かの確定）も未決事項のままとし、本 ADR では `serde` 互換のプレーンテキスト表現を前提とする。

## 型とデータ構造

ミキサーの構成要素を型安全に識別するため、入力、DCA グループ、および出力バスに専用の識別子型を定義する。
設定データとリアルタイム音声処理の状態を分離し、設定変更やスナップショット適用がオーディオスレッドのロックを伴わずに反映できる構造とする。

```rust
use std::collections::BTreeMap;

/// 推奨最小入力チャンネル数および出力バス数。
pub const MIN_MIXER_CHANNELS: usize = 10;

/// ステレオ 1 フレーム（左チャンネル、右チャンネル）。
pub type StereoFrame = [f32; 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InputId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GroupId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BusId(pub u32);

/// ソロモニターのタップ位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoloMode {
    #[default]
    Off,
    /// Pre-Fader Listen（フェーダーおよびパンの前段をモニター出力へ送る）。
    Pfl,
    /// After-Fader Listen（フェーダーおよびパンの後段をモニター出力へ送る）。
    Afl,
}

/// 出力バスへのセンドタップ位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SendTap {
    PreFader,
    #[default]
    PostFader,
}

/// 出力バスごとのセンド設定。
#[derive(Debug, Clone, PartialEq)]
pub struct BusSendConfig {
    pub bus_id: BusId,
    pub level_db: f32,
    pub tap: SendTap,
}

/// 入力チャンネルの設定。
#[derive(Debug, Clone, PartialEq)]
pub struct InputChannelConfig {
    pub id: InputId,
    pub name: String,
    pub gain_db: f32,
    pub enabled: bool,
    pub muted: bool,
    pub solo: SoloMode,
    pub phase_invert: bool,
    pub delay_ms: f32,
    pub conversion_bypass: bool,
    /// 等電力ステレオ定位（-100.0 が左端、0.0 が中央、+100.0 が右端）。
    pub pan: f32,
    pub group_id: Option<GroupId>,
    pub sends: BTreeMap<BusId, BusSendConfig>,
}

/// OBS スタイルの折りたたみ可能な DCA グループ設定。
#[derive(Debug, Clone, PartialEq)]
pub struct DcaGroupConfig {
    pub id: GroupId,
    pub name: String,
    pub collapsed: bool,
    pub enabled: bool,
    pub muted: bool,
    pub solo: bool,
    pub master_gain_db: f32,
}

/// 出力バスの設定。
#[derive(Debug, Clone, PartialEq)]
pub struct OutputBusConfig {
    pub id: BusId,
    pub name: String,
    pub master_gain_db: f32,
    pub muted: bool,
    pub monitor: bool,
}

/// プレーンテキストとして保存および復元可能なミキサー全体のスナップショット。
#[derive(Debug, Clone, PartialEq)]
pub struct MixerSnapshot {
    pub version: u32,
    pub name: String,
    pub monitor_device: Option<String>,
    pub inputs: Vec<InputChannelConfig>,
    pub groups: Vec<DcaGroupConfig>,
    pub buses: Vec<OutputBusConfig>,
}

/// スナップショット検証および処理時のエラー。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MixerError {
    DuplicateInputId(InputId),
    DuplicateGroupId(GroupId),
    DuplicateBusId(BusId),
    UnknownGroupReference { input_id: InputId, group_id: GroupId },
    UnknownBusReference { input_id: InputId, bus_id: BusId },
    InvalidSampleRate(u32),
    InvalidDelayMs(String),
    SerializationError(String),
}
```

リアルタイム処理を担当する `MixerEngine` は、起動時に指定されたサンプルレート（既定 48,000 Hz）と最大ディレイ時間（例として 500.0 ms）に基づき、各入力のディレイ用リングバッファを事前確保する。
音声ブロック処理では、各入力を「有効化とミュート判定、位相反転（φ）、ディレイ補正、変換ステージ（バイパス時は素通し）、Pre-Fader 分岐（PFL モニターおよび `SendTap::PreFader`）、フェーダーゲイン（`input.gain_db + group.master_gain_db`）と等電力パン、Post-Fader 分岐（AFL モニターおよび `SendTap::PostFader`）」の順に処理し、各出力バスおよびモニター出力へ加算する。

等電力パンの係数計算は、入力値 `pan` を `[-100.0, 100.0]` にクランプして正規化位置 `p = (pan + 100.0) / 200.0` を求め、角度 `theta = p * std::f32::consts::FRAC_PI_2` から `left_gain = theta.cos()` と `right_gain = theta.sin()` を算出する。
これにより、定位を左右へ移動させても総電力 `left_gain^2 + right_gain^2` が常に `1.0` に保たれる。

スナップショットの保存と読み込みには、`MixerSnapshot::to_plaintext` および `MixerSnapshot::from_plaintext` を提供し、読み込み時および `MixerEngine::apply_snapshot` 呼び出し時に参照整合性（重複 ID や存在しない `GroupId` および `BusId` の不在）を検証する。

## 不変条件

- I1: ミキサーエンジンは 10 個以上の入力チャンネルと 10 個以上の出力バスを持つ有効なスナップショットを受け入れて処理でき、すべての出力バスおよびモニター出力に有限値（`NaN` および無限大を含まない）のステレオフレームを出力する。
- I2: 位相反転（`phase_invert == true`）を有効にした入力チャンネルの出力は、無効時（`phase_invert == false`）の同一条件出力に `-1.0` を乗じた値と一致する。
- I3: 等電力ステレオ定位の左右ゲイン係数 `left_gain` と `right_gain` は、任意の実数入力 `pan` に対して `left_gain^2 + right_gain^2 == 1.0`（許容誤差 `1e-6` 以内）を満たし、`pan <= -100.0` で `right_gain == 0.0`、`pan >= 100.0` で `left_gain == 0.0` となる（許容誤差 `1e-6` 以内）。
- I4: `enabled == false` または `muted == true` の入力チャンネル、あるいは `enabled == false` または `muted == true` の DCA グループに属する入力チャンネルは、Post-Fader センドおよび出力バスへ `0.0` のみを寄与する。
- I5: `conversion_bypass == true` の入力チャンネルは変換ステージをスキップし、位相、ディレイ、ゲイン、およびパン以外の波形加工を受けない。
- I6: ディレイ補正 `delay_ms >= 0.0` を設定した入力チャンネルへ単位インパルスを入力したとき、出力にインパルスが現れる位置は `round(delay_ms * sample_rate / 1000.0)` サンプルだけ遅延する。
- I7: DCA グループに属する入力チャンネルの Post-Fader 実行時ゲインは `input.gain_db + group.master_gain_db` と等価であり、グループのマスターゲイン変更によってメンバーの `input.gain_db` 設定値は変化しない。
- I8: `SendTap::PreFader` のセンド出力はフェーダーゲイン（`input.gain_db` および `group.master_gain_db`）の変更に依存せず、`SendTap::PostFader` のセンド出力はフェーダーゲインとミュートの変更に追従する。
- I9: 有効な `MixerSnapshot` をプレーンテキストへ変換し再びデシリアライズしたとき、入力、DCA グループ、出力バス、およびセンドの全フィールドが元の値と等価に復元される。
- I10: `apply_snapshot` で別のスナップショットを適用したとき、適用後のミキサー構成は新しいスナップショットと完全に一致し、適用前の入力、グループ、またはセンドの残留状態を持たない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 入力 0 チャンネルかつ出力 0 バスの空構成 | エラーにならず無音の空出力を返す | I1, I9 |
| 入力 1 チャンネルかつ出力 1 バスの最小構成 | 正常に処理され有限値の出力を返す | I1, I2, I5 |
| 入力 10 チャンネルかつ出力 10 バスの境界構成 | すべてのチャンネルとバスが独立してルーティングされる | I1, I8 |
| 入力 16 チャンネルかつ出力 12 バスの超過構成 | 10 個を超える構成でも欠落なく処理される | I1 |
| `pan = -100.0`, `0.0`, `100.0`, `-150.0`, `150.0` | クランプおよび等電力則を満たし、両端で反対側が `0.0` になる | I3 |
| `delay_ms = 0.0`, `10.0`, 最大値超過または負値 | 0 以上は指定サンプル数遅延し、負値や不正値はエラーになる | I6 |
| `group.muted == true` または `group.enabled == false` | メンバー入力の Post-Fader 出力とセンドが `0.0` になる | I4, I7 |
| `PreFader` と `PostFader` の混在状態で `gain_db` を変更 | `PreFader` センドは不変で、`PostFader` センドのみ追従する | I8 |
| 存在しない `GroupId` または `BusId` を参照するスナップショット | `UnknownGroupReference` または `UnknownBusReference` で拒否される | I10 |
| 異なる 2 つのスナップショットの連続適用 | 2 つ目の状態のみが残り、1 つ目の設定が残留しない | I9, I10 |

## 受けいれ条件

- A1: 10 以上の入力チャンネルと 10 以上の出力バスを持つ構成で、全入力のゲイン、ミュート、有効化、位相反転、ディレイ、変換バイパス、およびパンを同時に動作させられる。
- A2: PFL と AFL のソロ切り替えにより、プログラム出力バスのルーティングを破壊せずにモニター出力へ対象チャンネルを抽出できる。
- A3: OBS スタイルの折りたたみ状態（`collapsed`）を保持する DCA グループを作成し、グループの有効化、ミュート、ソロ、およびマスターゲインで複数入力を一括制御できる。
- A4: 出力バスごとのセンド量（dB）と Pre Fader および Post Fader の切り替え、ならびに出力バスのマスターゲインとミュートが期待通りに音響信号へ反映される。
- A5: ミキサー全体の状態（入力、DCA グループ、出力バス、およびセンド）をプレーンテキストへ書き出し、読み込んでそのまま適用できる。

## テスト設計

すべてのテストは `voxid` クレートの単体テストおよび結合テストとして実装し、実装に先立って失敗するテストを作成する。
テスト関数名には ADR 番号と対象の不変条件または受けいれ条件の番号を付与する。

- `adr0003_i1_processes_ten_plus_inputs_and_buses_with_finite_output`: 0 チャンネル、1 チャンネル、10 チャンネル、および 16 チャンネルの入力と 10 以上の出力バスで有限値が出力されることを検証する。
- `adr0003_i2_phase_invert_negates_signal`: 位相反転の有効時と無効時の出力差が符号反転と一致することを検証する。
- `adr0003_i3_equal_power_pan_law_and_clamping`: `-150.0` から `+150.0` までのパン値に対して `left^2 + right^2 == 1.0` と両端のゼロ出力を検証する。
- `adr0003_i4_mute_and_disable_silence_input_and_group`: 入力および DCA グループのミュートと無効化で出力が `0.0` になることを検証する。
- `adr0003_i5_conversion_bypass_skips_stage`: 変換バイパス有効時にダミー変換ステージが呼び出されず原音が保たれることを検証する。
- `adr0003_i6_delay_offset_shifts_impulse_by_expected_samples`: 48 kHz 環境で `0.0 ms` および `10.0 ms` などのインパルス応答の遅延サンプル数を検証する。
- `adr0003_i7_dca_group_master_gain_preserves_member_fader`: DCA グループのマスターゲインが出力へ加算されつつ入力側の `gain_db` が保持されることを検証する。
- `adr0003_i8_pre_and_post_fader_sends_respond_correctly`: フェーダーゲインとミュート変更時に Pre Fader センドが不変で Post Fader センドのみ変化することを検証する。
- `adr0003_i9_snapshot_plaintext_roundtrip`: 10 以上の入力、DCA グループ、および出力バスセンドを含むスナップショットのプレーンテキスト往復変換を検証する。
- `adr0003_i10_apply_snapshot_replaces_state_atomically`: 異なるスナップショットを連続適用した際に残留状態がなく、不正な参照を含むスナップショットが拒否されることを検証する。
- `adr0003_a1_a2_a3_a4_a5_full_mixer_routing_and_solo_monitor`: 10 入力、複数 DCA グループ、10 出力バス、PFL および AFL モニター、ならびにスナップショット切り替えを組み合わせた結合シナリオを検証する。

## トレードオフ

設定構造体（`MixerSnapshot`）とリアルタイム処理状態（`MixerEngine` の内部バッファ）を分離したため、スナップショット適用時に設定の差分反映やバッファ再構築の変換処理が必要になる。
しかし、この分離によりオーディオスレッドでの動的メモリ確保やシリアライズ処理の混入を防げるため、リアルタイム性とプレーンテキスト管理の両立を優先して採用した。

また、DCA グループはオーディオを直接バスへ合算するサブミックスバスではなく、メンバー入力のゲインとミュートおよびソロを制御する制御層として設計した。
これにより、各メンバーが別々の出力バスへ異なるセンド構成を持つ場合でも、グループのマスターフェーダーやミュートを破綻なく連動させられる。

## 参考文献

- [voxid ロードマップ](../roadmap.md)
- [voxid 仕様書](../specifications.md)
