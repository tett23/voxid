# ADR 0057: EQ の急峻な HPF/LPF スロープ対応および直接操作 UI の導入

Status: accepted-pending

## 文脈

voxid のパラメトリック EQ は、デバイス段およびマスター段の不要な低域・高域のカットや音色補正に用いられる。しかし現状の `HighPass`（HPF）および `LowPass`（LPF）は 1 段の 2 次 Biquad フィルタ（12 dB/oct）に固定されており、「200 Hz 以下の環境ノイズやポップノイズをしっかり切る」といった用途では減衰が緩やかすぎる。急峻な遮断を得るためにユーザーが手動で同じ周波数の HPF バンドを複数並べる運用は、最大バンド数（`MAX_EQ_BANDS = 8`）を浪費するうえに設定も煩雑になる。

さらに、GUI の EQ パネル（`render_eq_panel`）には操作性の課題がある。バンドタイプの変更は単一ボタンの巡回クリックのみであり、目的の `HPF` や `LPF` へ直接切り替えられない。周波数の調整も `Freq-` / `Freq+` の相対ステップボタンとカーブドラッグに限られ、特定のカットオフ周波数（例: 80 Hz、120 Hz、200 Hz）へ素早く設定する手段がない。加えて、カーブ上で `HPF` / `LPF` の点を上下にドラッグすると `gain_db` が変更されるため、実際には無効なパラメータが動き、レゾナンス（`Q`）を直感的に調整できない。

そのため本 ADR では、1 バンド内で 12 / 24 / 48 dB/oct のカスケード Biquad スロープを選択可能にする設定・DSP 拡張と、`render_eq_panel` におけるタイプ直接選択・スロープ切替・周波数プリセット/数値入力・HPF/LPF カーブドラッグ改善を定める。

## 調査した事項

`.worktrees/adr-proposals` ワークツリーのソースコードを調査し、以下の事実を確認した。

- `EqFilterType`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L129-L161)）は `LowShelf`、`Peaking`、`HighShelf`、`LowPass`、`HighPass` の 5 バリアントを持ち、`label()` で表示文字列を、`all()` で巡回順序のスライスを返す。
- `EqBandConfig`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L165-L212)）は `enabled: bool`、`filter_type: EqFilterType`、`freq_hz: f32`、`gain_db: f32`、`q: f32` の 5 フィールドを持ち、スロープや次数を表すフィールドを持たない。`clamped()`（[config.rs](../../crates/voxid/src/config.rs#L188-L211)）は `freq_hz`（`20.0..=20_000.0`）、`gain_db`（`-24.0..=24.0`）、`q`（`0.1..=18.0`）のみを正規化する。
- `ParametricEqProcessor`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L306-L392)）は `bands: [BiquadState; MAX_EQ_BANDS]` の固定配列（`MAX_EQ_BANDS = 8`）を保持し、1 バンドにつき 1 つの `BiquadState`（2 次 IIR、12 dB/oct 相当）のみを処理する。
- `eq_magnitude_db`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L396-L434)）も各バンドにつき 1 回だけ `BiquadState::set_coefficients` と `magnitude_sq` を計算して乗算しており、多段カスケードによる減衰特性を反映できない。
- `render_eq_panel`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6337-L6690)）は `small_toggle("eq-band-type", band.filter_type.label(), false)`（[app.rs](../../crates/voxid-gui/src/app.rs#L6576-L6585)）で `EqFilterType::all()` を順に巡回させており、直接選択ボタンやスロープ切替 UI を持たない。周波数操作は `Freq-`（`0.85` 倍）と `Freq+`（`1.18` 倍）のボタン（[app.rs](../../crates/voxid-gui/src/app.rs#L6591-L6614)）のみで、数値入力やカットオフプリセットを持たない。カーブ上のドラッグ処理（[app.rs](../../crates/voxid-gui/src/app.rs#L6430-L6501)）はフィルタ種別を問わず `eq_curve_freq_gain_from_pos` で `freq_hz` と `gain_db` を更新する。

## 実装すること

### 1. 設定スキーマ拡張と後方互換性

`EqBandConfig` に `slope_db_oct: u8` フィールドを追加し、許可値を `12`、`24`、`48`、既定値を `12` とする。既存の JSON / TOML 設定ファイルに `slope_db_oct` が含まれない場合でも読み込みが失敗しないよう、`#[serde(default = "default_eq_slope")]`（`12` を返す関数）を付与して後方互換性を維持する。

`EqBandConfig::clamped()` は、`slope_db_oct` が許可値（`12`、`24`、`48`）以外の値であった場合にも安全な値へ正規化する（例: `<= 18` は `12`、`<= 36` は `24`、それ以外は `48`、または不正値を既定 `12` へフォールバック）。`LowShelf`、`Peaking`、`HighShelf` では内部処理上つねに 1 段（12 dB/oct 相当）として扱うが、フィルタタイプを一時的に切り替えた後に `HPF` / `LPF` へ戻してもユーザーが選んだスロープ設定が失われないよう `slope_db_oct` 自体は保持する。

### 2. ゼロアロケーション多段カスケード DSP と特性描画

`ParametricEqProcessor` の内部状態を、1 バンドあたり最大 4 段の 2 次 Biquad を保持できる固定長配列（`[[BiquadState; MAX_EQ_SLOPE_STAGES]; MAX_EQ_BANDS]`、ここで `MAX_EQ_SLOPE_STAGES = 4`）へ拡張する。オーディオ処理スレッドおよびスナップショット更新（`update_from_snapshot`）におけるヒープアロケーションは引き続き一切行わない。

`HighPass` / `LowPass` バンドの段数と Q 配分は次のとおりとする。

| `slope_db_oct` | カスケード段数 | フィルタ特性の設計 |
| --- | --- | --- |
| `12` | 1 段 | 2 次 Biquad（ユーザー設定の `q` をそのまま使用） |
| `24` | 2 段 | 4 次 Linkwitz-Riley / Butterworth カスケード相当（各段 `Q` を Butterworth/LR 配置とし、最終段または全体スケーリングでユーザー `q` のレゾナンスを反映） |
| `48` | 4 段 | 8 次 Linkwitz-Riley / Butterworth カスケード相当（4 段の極配置または対称 Q 係数を適用し、急峻な減衰と発振しない安定性を両立） |

`eq_magnitude_db` も `ParametricEqProcessor` と同一の段数・係数計算ロジックを用いて各段の `magnitude_sq` を乗算する。これにより、GUI の周波数特性カーブ描画と実際のオーディオ DSP の周波数応答がつねに一致する。

### 3. `render_eq_panel` の直接操作 UI と HPF/LPF ドラッグ改善

`render_eq_panel` のバンド操作領域を次の構成へ更新する。

1. **タイプ直接選択ボタン**: 巡回トグルボタンを廃止し、`HPF` / `Low` / `Peak` / `High` / `LPF` の 5 つの選択ボタンを並べる。現在選択中バンドの `filter_type` に対応するボタンをアクティブ表示する。
2. **スロープ切替ボタン**: 選択中バンドの `filter_type` が `HighPass` または `LowPass` の場合に限り、`12dB` / `24dB` / `48dB` のスロープ選択ボタンを表示・有効化する。
3. **周波数ダイレクト操作**: 既存の `Freq-` / `Freq+` 微調整に加え、数値直接入力フィールド（またはクリック編集可能な周波数表示）およびよく使うカットオフプリセットボタン（`80Hz` / `120Hz` / `200Hz`）を配置し、1 クリックで定型ハイパス・ローパス設定を行えるようにする。
4. **HPF/LPF カーブドラッグの改善**: カーブキャンバス上で `HighPass` または `LowPass` バンドのハンドルをドラッグした場合、横軸は従来どおり対数スケールの `freq_hz`（`EQ_MIN_FREQ_HZ..=EQ_MAX_FREQ_HZ`）を更新し、縦軸は `gain_db` ではなく `q`（`EQ_MIN_Q..=EQ_MAX_Q`、上方向でレゾナンス増加、下方向で減少）を更新する。キャンバスのハンドル描画位置も、`HighPass` / `LowPass` バンドについては縦位置を `q`（または 0 dB 基準＋Q マッピング）に対応させて視覚と操作を一致させる。

## 実装しないこと

- 6 dB/oct（1 次フィルタ）や 36 dB/oct・96 dB/oct など `12` / `24` / `48` 以外のスロープ追加。
- `LowShelf` / `HighShelf` / `Peaking` に対する多段スロープ対応。
- バンドごとの位相応答（Phase）や群遅延グラフの描画。
- `MAX_EQ_BANDS`（`8`）の上限変更。

## 型とデータ構造

`crates/voxid/src/config.rs` の `EqBandConfig` および関連定数・ヘルパーを次のように変更・追加する。

```rust
pub const EQ_DEFAULT_SLOPE_DB_OCT: u8 = 12;

pub const fn default_eq_slope() -> u8 {
    EQ_DEFAULT_SLOPE_DB_OCT
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqBandConfig {
    pub enabled: bool,
    pub filter_type: EqFilterType,
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
    #[serde(default = "default_eq_slope")]
    pub slope_db_oct: u8,
}
```

`crates/voxid/src/engine/compiled_graph.rs` の `ParametricEqProcessor` は、バンドごとに最大 4 段の `BiquadState` と有効段数（`1`、`2`、`4`）を固定配列で保持する。

```rust
pub const MAX_EQ_SLOPE_STAGES: usize = 4;

pub struct ParametricEqProcessor {
    bypass: bool,
    band_count: usize,
    stages: [[BiquadState; MAX_EQ_SLOPE_STAGES]; MAX_EQ_BANDS],
    stage_counts: [u8; MAX_EQ_BANDS],
    band_enabled: [bool; MAX_EQ_BANDS],
}
```

## 不変条件

- `I1`: 任意の `EqBandConfig` に対して `clamped()` 後の `slope_db_oct` は `{12, 24, 48}` のいずれかに正規化され、`ParametricEqProcessor` と `eq_magnitude_db` は `HighPass` / `LowPass` 時に `slope_db_oct` に応じた `1` / `2` / `4` 段の Biquad カスケードをヒープアロケーションなしで同一の係数・伝達関数として処理・評価する。
- `I2`: `render_eq_panel` の操作変換ロジックにおいて、`HighPass` / `LowPass` バンドのカーブドラッグは横軸を `freq_hz`（`EQ_MIN_FREQ_HZ..=EQ_MAX_FREQ_HZ`）、縦軸を `q`（`EQ_MIN_Q..=EQ_MAX_Q`）へマップし、`gain_db` を変更しない。また、タイプ直接選択・スロープ選択・プリセット操作はそれぞれ対応する `filter_type`、`slope_db_oct`（`{12, 24, 48}`）、`freq_hz` を単一操作で設定値へ反映する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `slope_db_oct` が省略された旧 JSON の `EqBandConfig` | `slope_db_oct == 12` としてデシリアライズされ 1 段 Biquad（12 dB/oct）で動作する | I1 |
| `slope_db_oct` に不正値（例: `0`、`18`、`96`）を含む `EqBandConfig` | `clamped()` で `{12, 24, 48}` に正規化されパニックしない | I1 |
| `HighPass(200 Hz, slope=12 / 24 / 48)` の 50 Hz 減衰量 | 段数 `1 / 2 / 4` に応じて `48 dB/oct` が `24 dB/oct` より、`24 dB/oct` が `12 dB/oct` より大きく減衰し、`eq_magnitude_db` と実処理の振幅比が一致する | I1 |
| `HighPass` バンドをカーブ中央から上端・右端へドラッグ | `freq_hz` が増加し、`q` が `EQ_MAX_Q` 方向へ増加する一方で `gain_db` は変化しない | I2 |
| `Peaking` バンドをカーブ中央から上端へドラッグ | 従来どおり `gain_db` が増加し、`q` は変化しない | I2 |
| `HPF` / `LPF` 以外のバンド選択時 | スロープ切替ボタンは非表示または無効化され、`slope_db_oct` の値にかかわらず 1 段のみ処理される | I1, I2 |

## 受けいれ条件

- `A1`: `EqBandConfig` の後方互換デシリアライズ（`slope_db_oct` 省略時に `12`）および `clamped()` による許可値 `{12, 24, 48}` への正規化を単体テストで確認できる。
- `A2`: `HighPass` / `LowPass` の `12` / `24` / `48` dB/oct において、停止域の減衰傾きがそれぞれ段数（1 / 2 / 4 段）に一致し、`ParametricEqProcessor` のインパルス応答または正弦波測定結果と `eq_magnitude_db` の評価値が一致することをテストで確認できる。
- `A3`: `render_eq_panel` において、`HPF` / `Low` / `Peak` / `High` / `LPF` の直接選択、`12dB` / `24dB` / `48dB` のスロープ切替、`80Hz` / `120Hz` / `200Hz` プリセットと `Freq` 数値入力、および `HPF` / `LPF` カーブドラッグでの `freq_hz`・`q` 更新が動作することを単体テストおよび GUI 実機操作で確認できる。

## テスト設計

`crates/voxid/tests/adr0040_eq_and_denoiser.rs` または新規テストファイル `crates/voxid/tests/adr0057_eq_slope.rs` に、`adr0057_i1_...`、`adr0057_a1_...`、`adr0057_a2_...` の命名規則に従った単体・結合テストを追加する。具体的には、旧 JSON 文字列からのデシリアライズ検証、不正スロープ値のクランプ検証、12 / 24 / 48 dB/oct それぞれの遮断域（例: 200 Hz HPF に対する 50 Hz・100 Hz の減衰量）の `eq_magnitude_db` および `ParametricEqProcessor::process_block` の実測比較を行う。

`crates/voxid-gui` 側では、カーブ座標と `freq_hz` / `q` / `gain_db` の相互変換ヘルパーを純粋関数として切り出し、`adr0057_i2_...` の単体テストで `HighPass` / `LowPass` と `Peaking` / `Shelf` のドラッグ挙動分岐およびプリセット・スロープ状態更新を検証する。手動確認（`A3`）では、実機ウィンドウで `HPF` を選び `200Hz`・`48dB` をクリックしてカーブが急峻に変化することと、点のドラッグで周波数とレゾナンスが追従することを確認する。

## トレードオフ

1 バンドあたり固定 4 段分の `BiquadState`（ステレオ状態変数を含むため 1 バンドあたり 4 倍のメモリサイズ）を `ParametricEqProcessor` に確保する設計は、プロセッサ構造体のスタックサイズをわずかに増やす。しかし、`MAX_EQ_BANDS = 8` に対して計 32 段の Biquad 状態は数 KB 未満に収まり、ヒープアロケーションや動的ディスパッチを避けてオーディオリアルタイムスレッドの決定論性を維持できる利点が上回る。

また、HPF / LPF のカーブ縦軸ドラッグを `gain_db` ではなく `q` に割り当てることで、シェルフ・ピーキングバンドと縦軸の意味が異なることになる。しかし、HPF / LPF において `gain_db` は音声処理に一切作用しない無効パラメータであるため、レゾナンス制御へ割り当てる方がユーザーの視覚的期待（カットオフ肩の持ち上がり）と直感的に一致する。

## 参考文献

- なし（既存の [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) および [ADR 0040](0040-device-and-master-eq-panel-and-denoiser.md) に基づく）
