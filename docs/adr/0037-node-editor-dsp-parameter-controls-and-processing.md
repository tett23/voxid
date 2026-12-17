# ADR 0037: ノードエディタの DSP パラメータ制御とリアルタイム DSP 処理

Status: accepted-pending

## 文脈

[ADR 0011](0011-node-editor-audio-graph.md) により、Voxid の GPUI ノードエディタとオーディオエンジンは `GainPan`、`Delay`、`Compressor`、`Limiter`、`NoiseGate`、`Equalizer` を含む有向音声グラフを扱えるようになった。しかし、現在の実装では `GainPan` と `Delay` を除く DSP ノードのパラメータ編集 UI とオーディオ処理が未完成のまま残っている。

具体的には、[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `render_node_params_controls` は `GainPan` と `Delay` のみ専用コントロールを持ち、`Compressor`、`Limiter`、`NoiseGate`、`Equalizer` はすべて単一の `threshold_db` 操作にフォールバックしている。さらに、オーディオ側の [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)（370〜387 行目）ではこれらのノード種別がパススルーのスタブとなっており、パラメータを変更しても音声出力に反映されない。

加えて、右インスペクタペインが折りたたまれている状態（`right_pane_collapsed == true`）では、キャンバス上のノードをダブルクリックまたは右クリックしてもインスペクタが開かず、パラメータをすぐ編集できない。これらを解消するため、4 種の DSP ノードに対するゼロアロケーションのリアルタイム DSP 処理、専用パラメータ UI、およびノードカードからの直接アクセス手段を定義する。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `render_node_params_controls`（1285〜1510 行目）は `GraphNodeKind::GainPan`（`gain_db`, `pan`）と `GraphNodeKind::Delay`（`delay_ms`）を個別分岐で描画し、それ以外は `_ =>` で `threshold_db` の `-5 dB` / `+5 dB` ボタンのみを描画している。
- 同ファイルのノードカード描画（872〜930 行目）では、左クリック（`on_mouse_down(MouseButton::Left, ...)`）で選択とドラッグ開始を行い、右クリックで `node-context-menu`（1032 行目、`Enable/Disable Node`・`Bypass/Unbypass Node`・`Delete Node`）を開くが、`click_count >= 2` によるダブルクリック展開や `Edit Parameters` メニュー項目は存在しない。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `UiState`（367, 425 行目）は `pub right_pane_collapsed: bool` を保持し、既定値は `true` である。
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `CompiledNode`（31〜44 行目）は `gain_db`、`pan`、`delay_samples`、`delay_ring`、`delay_write_pos` のみを保持し、370〜387 行目では `NoiseGate`、`Equalizer`、`Compressor`、`Limiter` を `VoiceConversion`・`NoiseSuppressor` と同じく入力をサニタイズしてそのままコピーするスタブとして実行している。
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)（473〜497 行目）は `reload_config` 時に `CompiledAudioGraph::compile` を呼び、`EngineCommand::SwapCompiledGraph` でグラフを差し替えており、GUI 側からは [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（1787 行目）の `set_graph_node_param` 経由でパラメータ変更が送られる。

## 実装すること

本 ADR では、以下 2 領域の振る舞いを定める。

### 1. ゼロアロケーション DSP 処理とリアルタイムパラメータ更新（`crates/voxid/src/engine/compiled_graph.rs`, `runtime.rs`）

`CompiledNode` に 4 種の DSP ノードごとの事前割り当て済み（ヒープ割り当て 0 回）状態を保持させ、`CompiledAudioGraph::compile` 時に初期化する。各ノードは `enabled == false` で無音、`bypass == true` でサニタイズ済みパススルーを行い、通常時は次のパラメータ範囲にクランプした上でステレオサンプルを処理する。

- `Compressor`: `threshold_db`（`-60.0..=0.0` dB）、`ratio`（`1.0..=20.0`）、`attack_ms`（`0.1..=200.0` ms）、`release_ms`（`5.0..=1000.0` ms）、`makeup_db`（`-12.0..=24.0` dB）。リンクされたステレオエンベロープフォロワにより、しきい値超過分へ `1.0 - 1.0 / ratio` のゲインリダクションとメイクアップゲインを適用する。
- `Limiter`: `ceiling_db`（`-24.0..=0.0` dB）、`release_ms`（`5.0..=500.0` ms）。ピークエンベロープに基づくリミッティングにより、定常および過渡信号の振幅を `ceiling_db` 相当の線形値以下に抑える。
- `NoiseGate`: `threshold_db`（`-90.0..=0.0` dB）、`attack_ms`（`0.1..=100.0` ms）、`release_ms`（`5.0..=1000.0` ms）。入力レベルが `threshold_db` 未満の区間ではアタック／リリース時定数で平滑化した減衰ゲインを掛けてノイズを抑圧し、しきい値以上ではユニティゲインへ開く。
- `Equalizer`: 3 バンド固定周波数（ローシェルフ・ミッドピーキング・ハイシェルフ）のステレオ Biquad フィルタ群として `low_gain_db`、`mid_gain_db`、`high_gain_db`（各 `-18.0..=18.0` dB）を保持し、チャネルごとの 2 次遅延状態（`[f32; 2]` または直接形状態変数）を `CompiledNode` 内に固定長で持つ。

`set_graph_node_param` によるパラメータ変更時は、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) からオーディオスレッド上でヒープ割り当てを行わずに `CompiledNode` の該当パラメータと事前計算係数（Biquad 係数やアタック／リリース係数）をリアルタイム反映できるようにする。既存の `SwapCompiledGraph` による構造変更と併用する場合でも、オーディオスレッド内の処理関数（`process_block`）およびライブパラメータ適用経路では一切のヒープ割り当て・ロックを行わない。

### 2. ノードエディタのパラメータ UI とインスペクタ直接展開（`crates/voxid-gui/src/node_editor.rs`）

`render_node_params_controls` の `_ =>` フォールバックを置き換え、`Compressor`（`threshold_db`, `ratio`, `attack_ms`, `release_ms`, `makeup_db`）、`Limiter`（`ceiling_db`, `release_ms`）、`NoiseGate`（`threshold_db`, `attack_ms`, `release_ms`）、および `Equalizer`（`low_gain_db`, `mid_gain_db`, `high_gain_db`）の専用コントロールを段階調整ボタン（`pill_button`）として実装する。各操作は上のクランプ範囲内で `set_graph_node_param` を呼び出す。

キャンバス上のノードカードには、選択中または通常時でも現在の主要設定をひと目で把握できる簡潔なパラメータ要約バッジ（例: Compressor は `-18dB 4:1`、Limiter は `-1dB`、NoiseGate は `-40dB`、Equalizer は `L0/M0/H0` のような短縮表記）を表示する。また、ノードカードをダブルクリック（`ev.click_count >= 2`）した場合、または右クリックメニュー `node-context-menu` で `Edit Parameters` を選択した場合には、対象ノードを選択状態にした上で `self.state.right_pane_collapsed = false` として右インスペクタペインを開く。

## 実装しないこと

- ノブ／スライダーの連続ドラッグ UI ウィジェットの新規導入（本 ADR では既存の `pill_button` による段階操作を拡張する）。
- `Equalizer` のバンド数可変追加や周波数・Q 値のユーザー編集 UI（3 バンド固定周波数とする）。
- `VoiceConversion` および `NoiseSuppressor` の DSP アルゴリズム実装（別 ADR の範囲とする）。

## 型とデータ構造

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `CompiledNode` に、各 DSP ノードの事前割り当て状態（すべて固定サイズフィールドであり、ブロック処理中の `Vec` 再割り当てを行わない）を追加する。

```rust
#[derive(Debug, Clone, Copy, PartialEq)]
struct BiquadState {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; 2],
    z2: [f32; 2],
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct DspNodeParams {
    // Compressor
    comp_threshold_db: f32,
    comp_ratio: f32,
    comp_attack_ms: f32,
    comp_release_ms: f32,
    comp_makeup_db: f32,
    comp_envelope: f32,
    // Limiter
    limiter_ceiling_db: f32,
    limiter_release_ms: f32,
    limiter_envelope: f32,
    // NoiseGate
    gate_threshold_db: f32,
    gate_attack_ms: f32,
    gate_release_ms: f32,
    gate_envelope: f32,
    // Equalizer (3-band biquad)
    eq_low_gain_db: f32,
    eq_mid_gain_db: f32,
    eq_high_gain_db: f32,
    eq_bands: [BiquadState; 3],
}
```

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) には、DSP パラメータ要約バッジの文字列生成と、ノード種別ごとのパラメータ範囲クランプを行う純粋関数ヘルパーを切り出し、単体テストから直接検証できるようにする。

## 不変条件

- `I1`: `CompiledAudioGraph::process_block` およびライブパラメータ適用経路は、`Compressor`、`Limiter`、`NoiseGate`、`Equalizer` を含む任意の有効グラフに対してヒープ割り当て・解放・ロックを一切行わず、非有限値入力を受けても常に有限値（`is_finite()`）のみを出力する。
- `I2`: 各 DSP ノードのパラメータは定義範囲（Compressor: `threshold_db` ∈ `[-60.0, 0.0]`, `ratio` ∈ `[1.0, 20.0]`, `attack_ms` ∈ `[0.1, 200.0]`, `release_ms` ∈ `[5.0, 1000.0]`, `makeup_db` ∈ `[-12.0, 24.0]`、Limiter: `ceiling_db` ∈ `[-24.0, 0.0]`, `release_ms` ∈ `[5.0, 500.0]`、NoiseGate: `threshold_db` ∈ `[-90.0, 0.0]`, `attack_ms` ∈ `[0.1, 100.0]`, `release_ms` ∈ `[5.0, 1000.0]`、Equalizer: 各バンド `[-18.0, 18.0]`）にクランプされ、範囲外入力を与えてもクランプ後の振る舞いに一致する。
- `I3`: ノードカードのダブルクリック（`click_count >= 2`）または `node-context-menu` の `Edit Parameters` を実行すると、`state.graph_selection` が対象ノードに設定され、かつ `state.right_pane_collapsed` が `false` になる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Compressor` / `Limiter` / `NoiseGate` / `Equalizer` を含むグラフで `process_block` とパラメータ更新を実行する | ヒープ割り当て 0 回で完了し、全出力サンプルが有限値となる | `I1` |
| `Compressor` へしきい値超過（例: `0.5`、しきい値 `-18 dB`、比率 `4:1`、`makeup_db = 0`）を入力する | 出力ピークが入力より減衰し、範囲外パラメータ（例: `ratio = 100.0`）は `20.0` 相当にクランプされる | `I1, I2` |
| `Limiter`（`ceiling_db = -6.0`）へフルスケール正弦波（`1.0`）を入力する | 定常状態のピークが `-6 dBFS` 相当以下へ制限される | `I1, I2` |
| `NoiseGate`（`threshold_db = -20.0`）へ低レベル信号（`-50 dBFS`）と高レベル信号（`-6 dBFS`）を入力する | `-50 dBFS` 入力は減衰し、`-6 dBFS` 入力は通過する | `I1, I2` |
| `Equalizer`（`low_gain_db = +12.0` または `-12.0`）へ低域正弦波（`100 Hz`）を入力する | `+12 dB` で増幅、`-12 dB` で減衰する | `I1, I2` |
| `right_pane_collapsed = true` の状態でノードをダブルクリックまたは `Edit Parameters` を押す | `graph_selection == Some(GraphNode(id))` かつ `right_pane_collapsed == false` になる | `I3` |

## 受けいれ条件

- `A1` (`adr0037_a1_zero_alloc_dsp_and_live_param_updates`): `CompiledAudioGraph` が `Compressor`、`Limiter`、`NoiseGate`、`Equalizer` をヒープ割り当て 0 回で処理し、ライブパラメータ更新後も割り当てなしで係数が反映されることが検証される。
- `A2` (`adr0037_a2_dsp_clamping_attenuation_and_eq_boost`): 4 種の DSP ノードについて境界値クランプ、Compressor の減衰、Limiter のシーリング制限、NoiseGate のしきい値ゲート動作、および Equalizer の 3 バンド Biquad ブースト／カットがテストで検証される。
- `A3` (`adr0037_a3_node_editor_param_controls_badges_and_inspector_reveal`): `render_node_params_controls` が 4 種の DSP ノード専用 UI を描画し、ノードカード上にパラメータ要約バッジが表示され、ダブルクリック（`click_count >= 2`）および `node-context-menu` の `Edit Parameters` で `right_pane_collapsed = false` かつ対象ノード選択状態になることが検証される。

## テスト設計

- `adr0037_i1_a1_zero_alloc_dsp_processing_and_live_param_update`: `Compressor`、`Limiter`、`NoiseGate`、`Equalizer` を含む `CompiledAudioGraph` に対して `process_block` とライブパラメータ更新を繰り返し実行し、カスタムアロケータ計測またはテストハーネスでヒープ割り当て 0 回と出力有限性を検証する（`I1`, `A1`）。
- `adr0037_i2_a2_compressor_limiter_gate_eq_clamping_and_response`: 4 種の DSP ノードにクランプ境界外のパラメータと代表テスト信号（しきい値超過、フルスケール、無音／低レベル、`100 Hz / 1 kHz / 8 kHz` 正弦波）を入力し、クランプ結果と期待される減衰・制限・ゲート・ブースト／カット応答を検証する（`I2`, `A2`）。
- `adr0037_i3_a3_gui_param_controls_badge_and_double_click_reveal`: `voxid-gui` の GPUI テストで `Compressor`・`Limiter`・`NoiseGate`・`Equalizer` の専用コントロール描画、ノードカードの要約バッジ生成、および `right_pane_collapsed = true` からのダブルクリックと `Edit Parameters` によるインスペクタ展開を検証する（`I3`, `A3`）。

## トレードオフ

3 バンドの `Equalizer` は固定周波数・固定 Q 値のシェルフ／ピーキング Biquad として実装するため、パラメトリック EQ のような周波数スイープ操作は提供しない代わりに、ノードカードおよび右インスペクタの省スペース UI で即座に調整でき、オーディオ処理コストも定数時間かつ最小限に抑えられる。

また、ライブパラメータ更新は `CompiledNode` の固定長フィールドを直接更新する設計とするため、トポロジー変更（ノード・エッジの追加削除）のみ既存の `SwapCompiledGraph` に委ね、パラメータ調整時のクリックノイズや不要なグラフ再コンパイル・SPSC 返却待ちを回避できる。

## 参考文献

- [ADR 0011: ノードエディタと音声処理グラフの汎用化](0011-node-editor-audio-graph.md)
- [ADR 0030: ノードエディタのパン・ズーム・スナップおよびコンテキスト操作](0030-node-editor-pan-zoom-snap-and-context-actions.md)
