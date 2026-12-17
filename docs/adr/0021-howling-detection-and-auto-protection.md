# ADR 0021: ハウリング検出および自動保護（減衰と一時無効化）の設計

Status: accepted-pending

## 文脈

ライブ音声ミキシングや仮想オーディオデバイス経由のモニタリングでは、マイク入力とスピーカー出力のあいだで音響フィードバックが発生すると、急激かつ持続的なハウリングやクリップが生じる。
[ADR 0005](0005-audio-engine-runtime-and-control-plane.md) および [ADR 0015](0015-realtime-audio-io-and-file-sources.md) により、リアルタイムオーディオスレッド上での 6 段階ミキシング処理と `CompiledAudioGraph` 実行経路が確立されている。
しかし、現在の `AudioGraph::process_block` は最終出力段およびモニター段にフィードバック発振の自動検出や過大信号の自動保護を持たない。

そのため、ハウリングが発生した際に利用者が手動でミュートやフェーダー操作を行うまでのあいだ、過大な音量がスピーカーや出力バスへ流れ続ける問題がある。
また、自動保護を導入する場合でも、通常の会話における短い子音や破裂音のトランジェントで誤発動すると音声が途切れてしまう。
さらに、保護処理はオーディオスレッド上で動くため、ヒープ確保、解放、およびロックを一切行わずに完結させなければならない。

したがって、本 ADR ではリアルタイムオーディオスレッド上で動作するゼロアロケーションのハウリング検出と自動保護の機構（`HowlingGuard`）を定義する。
あわせて、保護モード（自動音調節、一時無効化、無効）の `config.toml` 永続化、制御プレーン連携、および GUI 上部バーからの切替とリセット操作を定める。

## 調査した事項

現在の `.worktrees/adr-proposals` における既存 ADR とソースコードを調査し、以下の事実を確認した。

- [ADR 0005](0005-audio-engine-runtime-and-control-plane.md) では、オーディオスレッド上でのヒープ確保、解放、およびロックを禁止しており、`EngineCommand`（SPSC ロックフリーキュー）で制御プレーンからコマンドを受け取る構成を定めている。
- [ADR 0006](0006-level-and-loudness-metering.md) および [crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs)（443 行目）では、リニア振幅から dBFS への変換（`linear_to_dbfs`）および絶対値 1.0 以上をクリップとする基準が定義されている。
- [ADR 0011](0011-node-editor-audio-graph.md) および [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)（488 行目から 526 行目）では、`compiled_graph` が有効な場合は標準の 6 段階ミキサー経路とは別の分岐で `cg.process_block` を呼び出して `outputs` と `monitor` を生成している。
- [ADR 0015](0015-realtime-audio-io-and-file-sources.md) および [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)（222 行目から 244 行目）では、`AudioEngineRuntime::take_graph` によって `AudioGraph` の所有権がオーディオドライバスレッドへ移譲され、`AudioEngineRuntime::status` が `AudioEngineStatus` を返す構成となっている。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)（18 行目から 39 行目、561 行目から 600 行目）では、`VoxidConfig` が `#[serde(default)]` によるフィールド省略互換と `validate` メソッドによる設定値検証を備えている。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（1638 行目から 1765 行目）では、`render_top_bar` が左側のコントロール群（スナップショット切替および `Master Bypass` ボタン）と右側のエンジンステータス表示を描画している。
- [crates/voxid/src/profiler/alloc.rs](../../crates/voxid/src/profiler/alloc.rs)（32 行目から 38 行目）および既存テスト群では、`CountingAllocator` をグローバルアロケータとして登録し、`set_thread_counting` と `thread_alloc_count` によってリアルタイム処理中のヒープ確保回数が 0 回であることを検証している。

## 実装すること

本 ADR では、保護モードと設定永続化、ゼロアロケーションのリアルタイム検出・保護処理、制御プレーン連携、および GUI 上部バー操作の 4 点を実装する。

### 1. 保護モード (`HowlingProtectionMode`) と設定 (`config.toml`)

ハウリング保護の振る舞いを制御するため、`crates/voxid/src/config.rs` に `HowlingProtectionMode` 列挙型と `HowlingGuardConfig` 構造体を追加し、`VoxidConfig` の `howling_guard` フィールドとしてプレーンテキストの `config.toml` に保存する。
既存の `config.toml` との後方互換性を保つため、`howling_guard` セクションが省略された場合は `#[serde(default)]` によって安全既定値へフォールバックする。

`HowlingProtectionMode` は次の 3 つのバリアントを持つ。

- `AutoAttenuate`（既定値、設定値 `auto_attenuate`）：危険な持続的過大信号または発振を検出した際、即座に減衰ゲイン（既定値 `-18.0 dB`）を適用し、出力とモニターの振幅を `safety_ceiling_dbfs`（既定値 `-1.0 dBFS`）以下に抑える。
- `AutoDisable`（設定値 `auto_disable`）：検出時に保護状態をトリップ（`tripped = true`）させ、出力バスとモニター出力を即座に無音（`0.0`）へ遮断する。
- `Off`（設定値 `off`）：ハウリング検出および自動保護を無効化し、信号をそのまま通過させる。

設定値の範囲不正による発散や誤動作を防ぐため、`VoxidConfig::validate` に `HowlingGuardConfig` の検証を追加する。
具体的には、`threshold_dbfs` が有限かつ `-60.0..=0.0` の範囲内であること、`sustain_ms` が `10..=5000` の範囲内であること、`attenuation_db` が有限かつ `-60.0..=0.0` の範囲内であること、および `safety_ceiling_dbfs` が有限かつ `-24.0..=0.0` の範囲内であることを検証し、範囲外の値は `ValidationError` として拒否する。

### 2. リアルタイム検出と保護のアルゴリズム (`HowlingGuard`)

標準の 6 段階ミキサー経路と `CompiledAudioGraph` 経路の双方を統一的に保護するため、`AudioGraph::process_block` の最終出力およびモニター書き込み段に `HowlingGuard` を組み込む。
`HowlingGuard` は、固定長プリミティブフィールドのみで構成し、ヒープ確保、解放、およびロックを一切行わない。

検出アルゴリズムは、通常の短い会話トランジェントでの誤発動を避けつつ、フィードバック発振と持続クリップを確実に捉えるため、次の 2 条件が `sustain_ms` に相当するサンプル数（`sustain_samples`）以上連続したときに `tripped = true` へ遷移する。

1. ブロック内の最大絶対振幅 `peak = max(|l|, |r|)` が `db_to_linear(threshold_dbfs)` 以上である（`NaN` や無限大を含む非有限サンプルは `0.0` へサニタイズした上で保護対象から除外しない）。
2. 狭帯域連続性または持続高エネルギーの条件を満たす。具体的には、ブロック内のゼロ交差周期（サンプル数あたりの符号反転回数から求める推定基本周波数 `zcr_hz`）が直前ブロックの移動平均に対して ±15 % 以内に留まり、かつ 60 Hz 以上である場合を狭帯域発振と判定する。あわせて、矩形波状の持続クリップなどでゼロ交差が不規則になる場合にも漏れなく保護できるよう、ブロック RMS が `threshold_dbfs - 3.0 dB` 以上である状態も連続性条件として扱う。

`sustain_samples` に達する前に信号が閾値を下回った場合は、連続カウンタを減衰（ブロック長分を減算し下限 `0`）させることで、単発の破裂音や短い叫び声による誤発動を防ぐ。

トリップ後の動作は、現在の `HowlingProtectionMode` に従って決定する。
`AutoAttenuate` では、約 2 ms の高速アタックでゲインを `db_to_linear(attenuation_db)` へ引き下げ、さらに各サンプルを `±db_to_linear(safety_ceiling_dbfs)` の範囲へクランプする。
`AutoDisable` では、検出したブロックから直ちに出力スライス `outputs` とモニタースライス `monitor` の全サンプルを `0.0` に書き換える。
フィードバックループが物理的に残った状態で音量が自動復帰して発振を繰り返す現象（ポンピング）を防ぐため、両モードとも `tripped = true` の状態をラッチ保持し、制御プレーンからの解除コマンドを受けるまで保護状態を維持する。
`Off` モードへ切り替えられた場合、または解除コマンドを受けた場合は、直ちに `tripped = false` へ戻し、`AutoAttenuate` のゲインを `1.0`（`0.0 dB`）へ滑らかに復帰させる。

### 3. 制御プレーンとテレメトリの連携

オーディオスレッド所有権の移譲後も GUI や CLI から保護状態を参照および操作できるよう、`EngineCommand`、`AudioEngineStatus`、および `IpcRequest` を拡張する。

`EngineCommand` には、モード変更を行う `SetHowlingProtectionMode(HowlingProtectionMode)` と、トリップ状態を解除する `ResetHowlingGuard` の 2 バリアントを追加する。
`AudioGraph::drain_commands` はブロック境界でこれらを処理し、`AudioGraph` 内の `HowlingGuard` 状態を即座に更新する。

オーディオスレッドから制御スレッドへの状態通知には、`Arc<HowlingGuardTelemetry>`（`AtomicBool` と `AtomicU32` のみで構成）を用いる。
`AudioGraph` は各ブロック処理の末尾で `howling_tripped`、`current_attenuation_db`（`f32::to_bits`）、および現在の `HowlingProtectionMode` を `Ordering::Relaxed` で原子的に書き込み、`AudioEngineRuntime::status` がそれを読み取って `AudioEngineStatus` へ格納する。
さらに、`AttachedClient` モードの GUI からも操作できるよう、`IpcRequest` に `SetHowlingProtectionMode` と `ResetHowlingGuard` を追加する。

### 4. GUI 上部バー連携 (`crates/voxid-gui/src/app.rs`)

利用者が保護状態を一目で把握し、即座に復帰できるよう、`render_top_bar` の左側コントロール群（`Master Bypass` ボタンの隣）に保護モード切替とリセット導線を追加する。

保護モード切替は、クリックごとに `Attenuate`、`Mute`、および `Off` を循環するピルボタンとして配置し、現在のモードに応じて `Guard: Attenuate`、`Guard: Mute`、または `Guard: Off` と表示する。
`AudioEngineStatus::howling_tripped` が `true` のあいだは、モード切替ボタンの隣に警告色の発動中バッジ（`AutoAttenuate` 時は `GUARD -18.0 dB`、`AutoDisable` 時は `GUARD MUTED`）とワンクリックの `Reset` ボタンを表示する。
利用者が `Reset` ボタンをクリックすると、`GuiBridge` 経由で `EngineCommand::ResetHowlingGuard` を送信し、保護状態を解除する。

## 実装しないこと

本 ADR のスコープを明確にするため、以下の項目は実装しない。

- FFT やマルチバンドノッチフィルタを用いた特定周波数帯域だけの自動減衰（適応型フィードバックサプレッサー）は実装しない。
- 入力チャンネル単位または出力バス単位での個別 `HowlingGuard` インスタンス分割は実装しない（最終出力とモニター段の全体保護のみを対象とする）。
- ハウリング発生後に一定時間の経過で自動的に `tripped` を解除する自動復帰タイマーは実装しない（発振の再発を防ぐため、手動リセットのみとする）。

## 型とデータ構造

`crates/voxid/src/config.rs` に追加する保護モードおよび設定の型は次のとおりである。

```rust
/// ハウリング・過大信号に対する自動保護モード。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HowlingProtectionMode {
    #[default]
    AutoAttenuate,
    AutoDisable,
    Off,
}

/// `config.toml` に保存するハウリング保護設定。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HowlingGuardConfig {
    pub mode: HowlingProtectionMode,
    pub threshold_dbfs: f32,
    pub sustain_ms: u32,
    pub attenuation_db: f32,
    pub safety_ceiling_dbfs: f32,
}
```

`HowlingGuardConfig::default()` は `mode: AutoAttenuate`、`threshold_dbfs: -3.0`、`sustain_ms: 80`、`attenuation_db: -18.0`、`safety_ceiling_dbfs: -1.0` を返す。
また、`VoxidConfig` に `#[serde(default)] pub howling_guard: HowlingGuardConfig` を追加し、`ValidationError` に `InvalidHowlingGuardConfig { field: &'static str }` を追加する。

`crates/voxid/src/engine/mod.rs` および `crates/voxid/src/ui_state/mod.rs` に追加するコマンド・テレメトリ・ステータス型は次のとおりである。

```rust
// EngineCommand に追加
SetHowlingProtectionMode(HowlingProtectionMode),
ResetHowlingGuard,

// IpcRequest に追加
SetHowlingProtectionMode { mode: HowlingProtectionMode },
ResetHowlingGuard,

// AudioEngineStatus に追加（#[serde(default)] 付き）
#[serde(default)]
pub howling_mode: HowlingProtectionMode,
#[serde(default)]
pub howling_tripped: bool,
#[serde(default)]
pub current_attenuation_db: f32,
```

`crates/voxid/src/engine/graph.rs`（または `engine/howling_guard.rs`）に配置するリアルタイム状態構造体は次のとおりである。

```rust
/// オーディオスレッドからロックフリーで参照されるハウリング保護テレメトリ。
#[derive(Debug)]
pub struct HowlingGuardTelemetry {
    mode: AtomicU8,
    tripped: AtomicBool,
    current_attenuation_bits: AtomicU32,
}

/// ゼロアロケーションのリアルタイムハウリング検出および保護器。
#[derive(Debug)]
pub struct HowlingGuard {
    mode: HowlingProtectionMode,
    threshold_linear: f32,
    rms_threshold_linear: f32,
    sustain_samples: u64,
    attenuation_linear: f32,
    attenuation_db: f32,
    safety_ceiling_linear: f32,
    over_threshold_samples: u64,
    prev_zcr_hz: f32,
    prev_sample_mono: f32,
    tripped: bool,
    current_gain: f32,
    attack_coeff: f32,
    release_coeff: f32,
    telemetry: Arc<HowlingGuardTelemetry>,
}
```

## 不変条件

本設計では、次の 6 つの不変条件をテストの述語として定義する。

- `I1`: `HowlingGuard` の検出、減衰、遮断、コマンド反映、およびテレメトリ更新を含む `AudioGraph::process_block` の実行中、`CountingAllocator` で計測するオーディオスレッドのヒープ確保回数は常に `0` 回である。
- `I2`: `sustain_ms` 未満の短い会話トランジェントまたは単発の過大ピークのみを入力した場合、`HowlingGuard` は `tripped == false` を維持し、出力ゲインを減衰させない。
- `I3`: `AutoAttenuate` モードにおいて、閾値 `threshold_dbfs` 以上の狭帯域連続発振または持続高エネルギーが `sustain_ms` 以上続いた場合、トリップ後の出力およびモニターの全サンプルの絶対値は `db_to_linear(safety_ceiling_dbfs)` 以下に抑えられ、かつ `current_attenuation_db` は `attenuation_db`（負値）となる。
- `I4`: `AutoDisable` モードにおいて、検出条件を満たしてトリップした場合、そのブロック以降の出力およびモニターの全サンプルは `ResetHowlingGuard` を受け取るまで `0.0` となる。
- `I5`: `Off` モードでは検出および保護動作を一切行わず（`tripped == false` かつ `current_attenuation_db == 0.0`）、また発動中の `ResetHowlingGuard` コマンドにより `tripped == false` かつ定常ゲイン `1.0`（`0.0 dB`）へ復帰する。
- `I6`: `howling_guard` セクションを省略した `config.toml` は `HowlingGuardConfig::default()` としてロードされ、全フィールドを変更した保存と再読込で値が一致し、定義範囲外の値は `VoxidConfig::validate` で `Err` を返す。

境界条件における入力と期待される振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 無音ブロック（`[0.0, 0.0]` 連続） | `tripped == false`、ゲイン `1.0`、確保 `0` 回 | `I1, I2` |
| 短時間トランジェント（`sustain_ms - 1 ms` だけ `-1.0 dBFS`） | `tripped == false`、出力減衰なし | `I2` |
| ちょうど閾値および持続時間（`threshold_dbfs` の正弦波を `sustain_ms` 連続） | `tripped == true`、モードに応じて減衰または無音化 | `I3, I4` |
| 超過クリップ（`+6.0 dBFS` 相当の `2.0` を `sustain_ms` 連続） | `AutoAttenuate` は `safety_ceiling_dbfs` 以下へ抑制、`AutoDisable` は `0.0` | `I3, I4` |
| 非有限サンプル（`NaN` および `f32::INFINITY` を含むブロック） | `0.0` へサニタイズされ、パニックせず確保 `0` 回 | `I1` |
| 設定省略または範囲外値（`sustain_ms = 0` や `threshold_dbfs = 1.0`） | 省略時は既定値適用、範囲外値は `validate` が拒否 | `I6` |

## 受けいれ条件

本 ADR の実装完了は、次の 4 つの受けいれ条件によって確認する。

- `A1`: `AutoAttenuate` モードで持続的な発振信号を入力した際、設定した `sustain_ms` 相当の経過後に自動減衰と `safety_ceiling_dbfs` によるクリップ抑制が働き、テスターが聴覚上および数値上で安全な音量範囲に収まることを確認できる。
- `A2`: `AutoDisable` モードで持続的な発振信号を入力した際、トリップとともに出力およびモニターが即座に無音へ遮断され、`ResetHowlingGuard` 実行後にのみ音声出力が再開する。
- `A3`: `CountingAllocator` を用いたテストにより、通常処理、トリップ発生時、モード切替時、およびリセット時のすべてにおいてオーディオスレッドのヒープ確保回数が `0` 回である。
- `A4`: `config.toml` への設定保存と再読込が正しく動作し、GUI 上部バーで `Guard: Attenuate / Mute / Off` の切替、発動中バッジの表示、およびワンクリック `Reset` 操作が機能する。

## テスト設計

自動テストは `crates/voxid/tests/adr0021_howling_guard.rs`（および GUI 状態テスト）に配置し、不変条件と受けいれ条件の番号をテスト名に含める。

- `adr0021_i1_realtime_zero_alloc_process_block`：`CountingAllocator` を有効化し、無音、発振トリップ、モード切替、および `ResetHowlingGuard` の各フェーズで `AudioGraph::process_block` の確保回数が `0` 回であることを検証する。
- `adr0021_i2_short_speech_transient_does_not_trip`：`sustain_ms` 未満の短いインパルスおよびバースト音声を入力し、`tripped == false` であることを検証する。
- `adr0021_i3_a1_auto_attenuate_reduces_gain_and_clamps_ceiling`：`AutoAttenuate` モードで `threshold_dbfs` を超える 1 kHz 正弦波および過大矩形波を `sustain_ms` 以上入力し、`tripped == true`、`current_attenuation_db == attenuation_db`、および全出力サンプルが `safety_ceiling_dbfs` 以下であることを検証する。
- `adr0021_i4_a2_auto_disable_mutes_until_reset`：`AutoDisable` モードでトリップさせた後、出力とモニターの全サンプルが `0.0` になり、`ResetHowlingGuard` 送信後に通常出力へ復帰することを検証する。
- `adr0021_i5_off_mode_bypasses_and_reset_clears_trip`：`Off` モードでは発振入力でもトリップせず、トリップ中に `Off` へ切り替えるか `ResetHowlingGuard` を送信すると `tripped == false` かつ `current_attenuation_db == 0.0` へ戻ることを検証する。
- `adr0021_i6_a4_config_defaults_roundtrip_and_validation`：省略時の既定値読み込み、TOML シリアライズとデシリアライズの往復、および範囲外パラメータの拒否を検証する。
- `adr0021_a4_gui_top_bar_mode_switch_and_reset`：GUI 状態モデルにおいて保護モード切替とトリップ時の `Reset` 操作が正しい `EngineCommand` を発行することを検証する。

## トレードオフ

ゼロアロケーションかつ O(N) の時間領域判定（ピーク振幅、RMS、およびゼロ交差周期の偏り）を採用したことで、FFT による周波数スペクトル解析に比べて CPU 負荷とメモリフットプリントを大幅に削減できる。
一方で、複数の音声が重畳する環境や低域ハムと高域発振が同時に存在する状況では、ゼロ交差周波数の推定精度が低下する可能性がある。
この限界を補うため、持続高 RMS エネルギー条件を併用して危険な過大出力を確実に捕捉しつつ、将来的に特定帯域のノッチフィルタが必要になった場合は別 ADR として拡張できる余地を残した。

また、トリップ後に自動復帰させず手動 `Reset` を必須としたことで、マイクとスピーカーの物理的な配置を直す前に音量が戻って再発振するリスクを排除できる。
利用者が意図的に大きな音を鳴らして誤トリップした場合にワンクリックで復帰できるよう、GUI 上部バーの目立つ位置に発動中バッジと `Reset` ボタンを配置することで操作性を補う。

## 参考文献

- [ADR 0005: オーディオエンジンランタイムと制御プレーンの設計](0005-audio-engine-runtime-and-control-plane.md)
- [ADR 0006: コアライブラリのレベルメーターとラウドネスメーターの DSP](0006-level-and-loudness-metering.md)
- [ADR 0011: ノードエディタおよび編集可能オーディオグラフの設計](0011-node-editor-audio-graph.md)
- [ADR 0015: リアルタイム音声入出力ランタイムとファイル音源入力（ループおよびワンショット）](0015-realtime-audio-io-and-file-sources.md)
