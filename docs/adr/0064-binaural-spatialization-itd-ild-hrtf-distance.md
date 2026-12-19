# ADR 0064: バイノーラル定位ノードと空間音響処理（ITD、ILD、HRTF、および距離モデル）

Status: superseded [{"part":"reset_compiled_node_state での BinauralPannerProcessor::reset_dsp_state 呼び出し","by":["docs/adr/0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md"],"kind":"supplement"}]

## 文脈

voxid の音声処理グラフは [ADR 0011](0011-node-editor-audio-graph.md) および [ADR 0037](0037-node-editor-dsp-parameter-controls-and-processing.md) によって中間 DSP ノード群を備えている。
しかし、現状の定位手段は `GainPan` ノードおよびミキサー入力の等パワーパンニングだけである。
等パワーパンニングは左右チャネル間の振幅比しか変えないため、ヘッドホン聴取時に音が頭内に張り付いてしまい、斜め前、斜め後ろ、上下、および遠近の立体的な位置関係を表現できない。

立体的で自然なヘッドホン向け空間定位を実現するには、人間の聴覚手掛かりを段階的または統合的に再現する必要がある。
具体的には、両耳間時間差（以下 ITD と呼ぶ）、両耳間強度差（以下 ILD と呼ぶ）、頭部伝達関数（以下 HRTF と呼ぶ）、および距離減衰と空気吸収を 1 つのグラフノードとして提供すると、配信音声や効果音を任意の 3 次元方向へ配置できる。
本 ADR では、これらをリアルタイム音声スレッド上でヒープ割り当てなしに処理する `BinauralPanner` ノードの空間座標モデル、DSP アルゴリズム、ノードエディタ UI、および不変条件を定める。

## 調査した事項

`.worktrees/adr-proposals` ワークツリーの関連ソースコードを調査し、以下の事実を確認した。

- `GraphNodeKind`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L31-L103)、[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L8-L11) で再公開）は `Input`、`Output`、`GainPan`、`Delay`、`VoiceConversion`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`Splitter`、および `Mixer` の 12 バリアントのみを持ち、空間定位用バリアントを持たない。
- 既存の定位処理である `pan_gains`（[crates/voxid/src/mixer/gain.rs](../../crates/voxid/src/mixer/gain.rs#L18-L27)）は `[-100.0, 100.0]` のパン値を `cos` と `sin` の等パワーゲインへ変換するだけであり、遅延差、頭部陰影フィルタ、仰角、および距離減衰を扱わない。
- `validate_node_params`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L482-L552)）は `node.params` 内の全数値が有限値（`is_finite()`）であるかを検証し、`GainPan` と `Delay` の個別範囲をチェックしている。
- `VoiceTuningMode`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L835-L886)）は列挙型の文字列設定値を `to_param_f32` と `from_param_f32` で `f32` へ符号化し、`EngineCommand::SetGraphNodeParam`（[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L190-L194)）経由でロックフリーかつヒープ割り当てなしに音声スレッドへ反映する枠組みを提供している。
- `CompiledNode` と `CompiledAudioGraph`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L827-L1552)）は、`CompiledAudioGraph::compile` 時にノード状態を事前割り当てし、`process_block` と `set_node_param` の実行中にヒープ割り当てを行わない。また、`BiquadState`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L110-L265)）が 2 次 IIR フィルタを実装している。
- `SPAN_ID_COUNT`（[crates/voxid/src/profiler/span.rs](../../crates/voxid/src/profiler/span.rs#L51)）は `28` に固定されており、[ADR 0054](0054-profiler-gui-and-dsp-granular-spans.md) のテストが `SPAN_ID_COUNT == 28` を検証している。また、`Compressor`、`Limiter`、`NoiseGate`、および `VoiceConversion` は `SPAN_COMPILED_NODE_CONVERSION`（[crates/voxid/src/profiler/span.rs](../../crates/voxid/src/profiler/span.rs#L37)）を計測スパンとして共用している。
- `GuiEngineBridge::set_graph_node_param`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2424-L2494)）は `GraphNodeParamKey::parse` に一致したパラメータを `EngineCommand::SetGraphNodeParam` として音声スレッドへ送る。
- `crates/voxid-gui/src/node_editor.rs` は `sub_toolbar` の `add_bar`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L529-L553)）から `add_intermediate_node`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L312-L376)）を呼び、選択ノードのパラメータを `render_inline_graph_param_panel`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1403-L1515)、幅 `268.0` px、最大高 `360.0` px）および `render_graph_inspector`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1517-L1607)）共通の `render_node_params_controls`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1609-L1841)）で描画する。
- `VoxidApp`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L492-L509)）は EQ カーブの 2 次元ドラッグ操作において `Rc<RefCell<Option<Bounds<Pixels>>>>` に描画領域を保持し（[app.rs](../../crates/voxid-gui/src/app.rs#L6784-L6885)）、[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) の `drag_start_graph_snapshot` と `push_graph_undo` でドラッグ単位の Undo を記録している。
- [crates/voxid/Cargo.toml](../../crates/voxid/Cargo.toml) は最小限の依存（`serde`、`toml`、任意の `serde_json`）のみを持ち、`wasm32` 向けの `web-audio` フィーチャを備えているため、外部のネイティブ専用 HRTF ライブラリに依存しない純粋 Rust 実装が求められる。

## 実装すること

### 1. `GraphNodeKind::BinauralPanner` と 3D 空間座標モデル

`GraphNodeKind` に `BinauralPanner` バリアント（`#[serde(rename_all = "snake_case")]` により TOML 識別子は `binaural_panner`、表示名は `"Binaural Panner"`、スラグは `"binaural"`）を追加する。
入出力ポートは他の中間 DSP ノードと同じく `(&["in"], &["out"])`（`1-in / 1-out`）とし、`GraphNodeKind::intermediate_kinds()` に含める。

音源位置は、マイクの向きを基準とした聴取者頭部中心原点の球面座標系で表し、位置 3 パラメータ、基準向き 1 パラメータ、および動作モード 1 パラメータを定義する。
パラメータ名、型、有効範囲、既定値、および座標軸の向きは次の表のとおりとする。

| パラメータキー | 型 | 有効範囲 | 既定値 | 意味と座標規約 |
| --- | --- | --- | --- | --- |
| `azimuth_deg` | 数値（`f32`） | `-180.0..=180.0` | `0.0` | 水平面の方位角（度）。既定基準では `0.0` がマイク正面、`+90.0` が右、`-90.0` が左、`+180.0` および `-180.0` が真後ろを表す |
| `elevation_deg` | 数値（`f32`） | `-90.0..=90.0` | `0.0` | 仰角（度）。`0.0` が水平面、`+90.0` が天頂（真上）、`-90.0` が天底（真下）を表す |
| `distance_m` | 数値（`f32`） | `0.2..=20.0` | `1.0` | 聴取者中心から音源までの距離（メートル）。参照距離 $d_{\text{ref}} = 1.0\,\text{m}$ を基準（ゲイン `0.0 dB`）とする |
| `reference_yaw_deg` | 数値（`f32`） | `-180.0..=180.0` | `0.0` | マイクまたは聴取者の正面基準オフセット（度）。空間化には実効方位角 `wrap_azimuth_deg(azimuth_deg - reference_yaw_deg)` を用いる |
| `binaural_mode` | 文字列または数値 | `"itd_ild"` / `"hrtf"` | `"itd_ild"` | 空間化方式を表す `BinauralMode`。数値エンコード時は `0.0` が `ItdIld`、`1.0` が `Hrtf` を表す |

`validate_node_params` は `BinauralPanner` ノードについて上記 4 数値パラメータの範囲外および非有限値、ならびに `binaural_mode` の未知文字列または非有限数値を `GraphValidationError::InvalidParameter` として拒否する。
一方で、実行時およびライブ更新経路（`CompiledAudioGraph::compile`、`set_node_param`、`clamp_dsp_node_param`）は、範囲外値を有効範囲へクランプし、非有限値（`NaN`、`±Inf`）を直前の有効値保持または既定値へのフォールバックで無害化する。
なお、`GraphNodeConfig::params` に `binaural_mode`、座標パラメータ、または `reference_yaw_deg` が省略されている場合は、各パラメータの既定値（`0.0`°、`0.0`°、`1.0` m、`0.0`°、`BinauralMode::ItdIld`）として扱う。
本ノードはステレオ入力 `[l, r]` を点音源のモノラル成分 $x = 0.5 (l + r)$ へ畳み込んでバイノーラル 2 チャネル出力 `[out_l, out_r]` を生成し、`enabled == false` 時は `[0.0, 0.0]`、`bypass == true` 時はサニタイズ済みステレオ入力 `[l, r]` をそのまま通過させる。

### 2. ITD、ILD、および距離モデルのリアルタイム DSP

`BinauralPanner` は、選択された `BinauralMode` にかかわらず共通の距離モデル（距離減衰、近接効果、および空気吸収フィルタ）を適用する。
距離モデルは参照距離 $d_{\text{ref}} = 1.0\,\text{m}$ で振幅比 `1.0`（`0.0 dB`）かつフィルタ変化なし（フラット）となるよう設計し、$d < 1.0\,\text{m}$ の近距離では逆距離則によるゲイン増大（最大 `+6.0 dB` に制限）と 150 Hz ローシェルフによる穏やかな近接低域増強（最大 `+4.0 dB`）を適用する。
逆に $d > 1.0\,\text{m}$ の遠距離では、逆距離則 $d_{\text{ref}} / d$ に従って音圧を単調減衰させるとともに、1 次ローパスフィルタ（または 2 次高域減衰フィルタ）のカットオフ周波数を距離に応じて `20000.0 Hz` から `2500.0 Hz` へ向けて単調低下させ、空気吸収による高域減衰を模擬する。

`BinauralMode::ItdIld` では、球面頭部モデルに基づく ITD と周波数依存の頭部陰影 ILD を組み合わせて両耳信号を生成する。
ITD には頭半径 $a = 0.0875\,\text{m}$、音速 $c = 343.0\,\text{m/s}$ の Woodworth 式に仰角 $\phi$ の水平射影を組み合わせた遅延量を与え、正面から真横で最大約 `0.655 ms` の到着時間差を対側耳（音源と反対側の耳）へ付与する。
小数サンプル遅延には `MAX_BINAURAL_DELAY_SAMPLES = 512` の固定長リングバッファと 4 点 3 次ラグランジュ補間を用い、パラメータ変更時のクリック音を防ぐため遅延サンプル数、ゲイン、およびフィルタ係数に 1 次指数スムージングを適用する。

同モードの ILD には、側面入射角に応じた周波数依存ローパスシェルフフィルタ（`BiquadState` の `HighShelf`、カットオフ `1800.0 Hz`、対側耳最大 `-12.0 dB`）と広帯域レベル差（最大 `±4.0 dB` 相当の対側耳減衰および等パワー正規化）、さらに背面（$|\alpha| > 90^\circ$）での耳介高域減衰シェルフ（`4500.0 Hz`、最大 `-3.0 dB`）を適用する。
これにより、正面（`azimuth_deg = 0.0`）および真上や真下（`elevation_deg = ±90.0`）では左右の遅延差とレベル差が完全にゼロとなり、左右対称性が保たれる。

### 3. 内蔵軽量 HRTF と将来の外部 HRIR 拡張分離

`BinauralMode::Hrtf` では、外部アセットファイルやネットワーク取得に依存せず `wasm32` でも動作する内蔵の軽量バイノーラル HRTF/HRIR テーブルを使用する。
各グリッド点の HRIR は、MIT KEMAR 等の標準頭部計測特性に基づく最小位相（Minimum-Phase）64 タップ FIR 係数（`HRIR_TAPS = 64`）と、それに分離して付随する純粋遅延（ITD）の組としてコンパイル時定数テーブルに格納する。

任意の `(azimuth_deg, elevation_deg)` に対しては、方位角と仰角のグリッド上の近傍 4 点から最小位相 FIR 係数および純粋遅延 ITD をそれぞれ双線形補間する。
線形位相や生 HRIR を直接補間すると位相ずれによるコムフィルタリング（高域打ち消し）が生じるが、最小位相フィルタと純粋遅延を分離して補間することで補間時の音色劣化を防ぎつつ、任意角度での滑らかな音像移動を実現する。
さらに、左右反転対称性および正面 `0°` 対称性を構造的に保証するため、基準 HRIR テーブルは片側半球（または対称マッピング）から左右耳を厳密に対称導出し、正面 `azimuth_deg = 0.0` では左右 HRIR タップ列と遅延が厳密に一致するように構成する。

リアルタイム処理スレッドにおけるメモリ確保を完全にゼロにするため、64 タップ FIR の畳み込み履歴リングバッファ、補間タップ配列、小数遅延リングバッファ、および距離減衰と空気吸収のフィルタ状態はすべて `BinauralPannerProcessor` 内の固定長配列として事前確保する。
計測スパンには既存の `SPAN_COMPILED_NODE_CONVERSION` を共用し、[ADR 0054](0054-profiler-gui-and-dsp-granular-spans.md) の `SPAN_ID_COUNT == 28` 契約を維持する。
また、将来の外部 SOFA/WAV インパルスロードへ拡張できるよう、補間および畳み込みのカーネルは固定サイズの `HrirTable` 参照を受け取る構造に分離しておき、将来コントロールスレッド側でリサンプルと最小位相変換を行った固定長構造体を `CompiledAudioGraph` コンパイルまたは SPSC キューで差し替えられる余地を残す。

### 4. `GraphNodeParamKey`、`EngineCommand`、および GUI 統合

ライブパラメータ更新には既存の `EngineCommand::SetGraphNodeParam` 経路を拡張して用いる。
`GraphNodeParamKey`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L39-L86)）に `AzimuthDeg`（`"azimuth_deg"`）、`ElevationDeg`（`"elevation_deg"`）、`DistanceM`（`"distance_m"`）、`ReferenceYawDeg`（`"reference_yaw_deg"`）、および `BinauralMode`（`"binaural_mode"`）を追加する。
`GuiEngineBridge::set_graph_node_param`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2424-L2494)）は `VoiceTuningMode` と同じ仕組みで `binaural_mode` 文字列を `BinauralMode::to_param_f32` で `f32` へ変換し、`GraphNodeKind::BinauralPanner` について `EngineCommand::SetGraphNodeParam` を送信する。

ノードエディタの `sub_toolbar` には `+ Binaural Panner`（ボタン ID `add-node-binaural`）を追加し、クリックで既定パラメータ（`azimuth_deg = 0.0`、`elevation_deg = 0.0`、`distance_m = 1.0`、`reference_yaw_deg = 0.0`、`binaural_mode = "itd_ild"`）を設定した `BinauralPanner` ノードをキャンバスへ配置する。
ノードカード上には `dsp_node_param_summary` により方向ラベルを含む短縮サマリ（例: `ITD Front 1.0m` や `HRTF FR +45° 2.5m`）を表示する。

インラインパラメータ編集パネル（`render_inline_graph_param_panel`、幅 `268.0` px）および右インスペクタ（`render_graph_inspector`）から呼ばれる `render_node_params_controls` には、次の操作群を実装する。

1. **モード切替とバイパス**: `ITD+ILD`（`{id_prefix}bin-mode-itd`）と `HRTF`（`{id_prefix}bin-mode-hrtf`）のピルボタンで `binaural_mode` を切り替え、既存のヘッダーにある `EN` / `BYP` トグルで有効無効およびバイパスを切り替える。
2. **マイク正面基準の方向ラベル表示**: 現在の実効方位角 `effective_binaural_azimuth_deg(azimuth_deg, reference_yaw_deg)` がマイク正面に対してどの向きに近いかを示す 8 方向ラベル（`Front`、`Front-Right`、`Right`、`Back-Right`、`Back`、`Back-Left`、`Left`、`Front-Left`）を `Mic Dir: {label} ({effective_deg:+.0}°)` として上部に常時表示する。
3. **ワンクリック方向プリセットコンパス**: `FL`（`-45°`、`{id_prefix}bin-dir-fl`）、`Front`（`0°`、`{id_prefix}bin-dir-front`）、`FR`（`+45°`、`{id_prefix}bin-dir-fr`）、`Left`（`-90°`、`{id_prefix}bin-dir-left`）、`Right`（`+90°`、`{id_prefix}bin-dir-right`）、`BL`（`-135°`、`{id_prefix}bin-dir-bl`）、`Back`（`180°`、`{id_prefix}bin-dir-back`）、および `BR`（`+135°`、`{id_prefix}bin-dir-br`）の 8 方向ピルボタンを 3 行のコンパス配置（中央セルは `Mic 0°` の基準リセット `{id_prefix}bin-mic-reset`）で並べる。各プリセットボタンをクリックすると `binaural_preset_target_azimuth(preset, reference_yaw_deg)` を `azimuth_deg` へ設定し、マイク正面を基準とした所望の方向へ 1 クリックで定位できる。
4. **極座標／トップダウン 2D 空間パッド**: 中央にリスナー頭部アイコンとマイク正面方向（`reference_yaw_deg == 0°` のとき上 `0°`、オフセット設定時は `reference_yaw_deg` 方向）の基準線、同心円（例: `1 m`、`5 m`、`20 m` の目盛円）、および対角ガイド線を描画する 2D キャンバス（`144 × 144` px）を配置する。ユーザーがパッド上の任意位置をクリックまたはドラッグすると、中心からの角度（上 `0°`、右 `+90°`、左 `-90°`、下 `±180°`）を `azimuth_deg` に、中心からの正規化半径（`0.0..=1.0`）を対数スケール（`0.2..=20.0` m）の `distance_m` に変換して即時反映し、斜め前や斜め後ろの定位を直感的に操作できる。
5. **仰角バー、マイク基準向き調整、および数値微調整行**: 2D 空間パッドの右隣に配置する縦型バー（`24 × 144` px）で仰角（`elevation_deg`、`-90°..=+90°`）を上下ドラッグまたはクリック操作でき、さらにその下へ `Azimuth`（ステップ `15.0°`）、`Elevation`（ステップ `15.0°`）、`Distance`（ステップ `0.5 m`）、および `Mic Yaw`（`reference_yaw_deg`、ステップ `15.0°`）の `-` / `+` / `Reset` ボタン行と、現在の `azimuth_deg` をマイク正面へ登録する `Set Mic Front` ボタン（`{id_prefix}bin-set-mic-front`）を配置する。
6. **ドラッグ操作と Undo/Redo 連携**: 2D 空間パッドや仰角バーのドラッグ中は `set_graph_node_param` 相当のライブ更新のみを行って滑らかに試聴でき、`on_mouse_down` で退避した `drag_start_graph_snapshot` と `on_mouse_up` 時の構成を比較し、変化があれば 1 ステップとして `push_graph_undo` へ積む。方向プリセット、数値微調整、および `Set Mic Front` のクリック操作も `set_graph_node_param_with_undo` で Undo 履歴へ記録する。

## 実装しないこと

- 外部 SOFA ファイルやカスタム WAV HRIR ファイルの読み込みパーサおよびファイル選択 UI（将来の拡張用インタフェース分離のみ行い、今回は内蔵テーブルのみを扱う）。
- 5.1ch や 7.1.4ch など多チャネルスピーカー配列向けのマルチチャネル出力パンナー（出力はヘッドホン向け 2ch ステレオに限定する）。
- 室内の初期反射や残響（リバーブ／ルームシミュレーション）の追加。
- 複数音源の位置を一括俯瞰する専用の全画面 3D ビューポート。

## 型とデータ構造

`crates/voxid/src/graph.rs`（および再公開元の `crates/voxid/src/config.rs`）にノード種別とモード列挙型、定数を追加する。

```rust
// crates/voxid/src/graph.rs
pub enum GraphNodeKind {
    Input,
    Output,
    GainPan,
    Delay,
    VoiceConversion,
    NoiseGate,
    NoiseSuppressor,
    Equalizer,
    Compressor,
    Limiter,
    Splitter,
    Mixer,
    BinauralPanner,
}

// crates/voxid/src/config.rs
pub const BINAURAL_MIN_AZIMUTH_DEG: f32 = -180.0;
pub const BINAURAL_MAX_AZIMUTH_DEG: f32 = 180.0;
pub const BINAURAL_MIN_ELEVATION_DEG: f32 = -90.0;
pub const BINAURAL_MAX_ELEVATION_DEG: f32 = 90.0;
pub const BINAURAL_MIN_DISTANCE_M: f32 = 0.2;
pub const BINAURAL_MAX_DISTANCE_M: f32 = 20.0;
pub const BINAURAL_REF_DISTANCE_M: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinauralMode {
    #[default]
    ItdIld,
    Hrtf,
}

impl BinauralMode {
    pub fn parse(value: &str) -> Option<Self>;
    pub const fn as_str(self) -> &'static str; // "itd_ild" | "hrtf"
    pub const fn to_param_f32(self) -> f32;   // 0.0 | 1.0
    pub fn from_param_f32(value: f32) -> Self;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinauralDirectionPreset {
    Front,
    FrontRight,
    Right,
    BackRight,
    Back,
    BackLeft,
    Left,
    FrontLeft,
}

impl BinauralDirectionPreset {
    pub const fn offset_deg(self) -> f32; // 0.0, 45.0, 90.0, 135.0, 180.0, -135.0, -90.0, -45.0
    pub const fn label(self) -> &'static str; // "Front", "Front-Right", ...
    pub const fn short_label(self) -> &'static str; // "Front", "FR", "Right", "BR", "Back", "BL", "Left", "FL"
    pub fn from_effective_azimuth(effective_azimuth_deg: f32) -> Self;
}

pub fn wrap_azimuth_deg(deg: f32) -> f32;
pub fn effective_binaural_azimuth_deg(azimuth_deg: f32, reference_yaw_deg: f32) -> f32;
pub fn binaural_preset_target_azimuth(
    preset: BinauralDirectionPreset,
    reference_yaw_deg: f32,
) -> f32;
```

`crates/voxid/src/engine/compiled_graph.rs`（および新規サブモジュール `crates/voxid/src/engine/binaural.rs`）にライブパラメータキーとゼロアロケーションのプロセッサ状態を追加する。

```rust
// crates/voxid/src/engine/compiled_graph.rs
pub enum GraphNodeParamKey {
    // 既存バリアント...
    AzimuthDeg,
    ElevationDeg,
    DistanceM,
    ReferenceYawDeg,
    BinauralMode,
}

// crates/voxid/src/engine/binaural.rs
pub const MAX_BINAURAL_DELAY_SAMPLES: usize = 512;
pub const HRIR_TAPS: usize = 64;
pub const HRIR_AZIMUTH_POINTS: usize = 13; // 0°..=180° (15° 刻み)
pub const HRIR_ELEVATION_POINTS: usize = 5; // -90°, -45°, 0°, +45°, +90°

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HrirGridPoint {
    pub ipsi_taps: [f32; HRIR_TAPS],
    pub contra_taps: [f32; HRIR_TAPS],
    pub itd_seconds: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HrirTable {
    pub sample_rate_hz: u32,
    pub grid: [[HrirGridPoint; HRIR_AZIMUTH_POINTS]; HRIR_ELEVATION_POINTS],
}

#[derive(Debug, Clone, PartialEq)]
pub struct BinauralPannerProcessor {
    sample_rate_hz: u32,
    mode: BinauralMode,
    azimuth_deg: f32,
    elevation_deg: f32,
    distance_m: f32,
    reference_yaw_deg: f32,
    hrir_table: HrirTable,
    // スムージング済み現在値と目標値
    current_delay_l: f32,
    target_delay_l: f32,
    current_delay_r: f32,
    target_delay_r: f32,
    current_gain_l: f32,
    target_gain_l: f32,
    current_gain_r: f32,
    target_gain_r: f32,
    smooth_coeff: f32,
    // 固定長リングバッファ（RT 非割り当て）
    delay_ring_l: [f32; MAX_BINAURAL_DELAY_SAMPLES],
    delay_ring_r: [f32; MAX_BINAURAL_DELAY_SAMPLES],
    delay_write_pos: usize,
    // HRIR 最小位相 FIR 状態（モノラル点音源履歴＋補間済み左右係数）
    hrir_history: [f32; HRIR_TAPS],
    hrir_write_pos: usize,
    hrir_taps_l: [f32; HRIR_TAPS],
    hrir_taps_r: [f32; HRIR_TAPS],
    // 空気吸収（1次 LPF）、近接効果（低域シェルフ）、ILD 頭部陰影と前後シェルフ
    air_lpf_z1: [f32; 2],
    air_lpf_alpha: f32,
    proximity_shelf: BiquadState,
    ild_shadow_l: BiquadState,
    ild_shadow_r: BiquadState,
    rear_pinna_shelf: BiquadState,
}
```

`CompiledNode` には `binaural: Option<Box<BinauralPannerProcessor>>`（または `Option<BinauralPannerProcessor>`）を保持し、`CompiledAudioGraph::compile` 時に `GraphNodeKind::BinauralPanner` のノードだけ事前生成する。
`Box<BinauralPannerProcessor>` としてコンパイル時に 1 度だけヒープへ逃がすことで、他種別の `CompiledNode` サイズ肥大化を防ぎつつ、音声スレッド上の `process_block` と `set_node_param` では一切のアロケーションを行わない。

`crates/voxid-gui/src/app.rs` および `crates/voxid-gui/src/node_editor.rs` には、2D 空間パッドの境界キャッシュ、ドラッグ状態、および座標変換用の純粋関数を追加する。

```rust
// VoxidApp (crates/voxid-gui/src/app.rs)
pub(crate) binaural_pad_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
pub(crate) binaural_dragging_node: Option<String>,
pub(crate) binaural_elev_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
pub(crate) binaural_elev_dragging_node: Option<String>,

// crates/voxid-gui/src/node_editor.rs の純粋関数
pub fn binaural_pad_pos_to_polar(
    local_x: f32,
    local_y: f32,
    width: f32,
    height: f32,
) -> (f32, f32); // -> (azimuth_deg, distance_m)

pub fn binaural_polar_to_pad_norm(
    azimuth_deg: f32,
    distance_m: f32,
) -> (f32, f32); // -> (norm_x in 0..=1, norm_y in 0..=1)
```

## アルゴリズム

### 1. 空間座標の正規化と対側角の算出

`azimuth_deg`（$[-180^\circ, 180^\circ]$）、`reference_yaw_deg`（$[-180^\circ, 180^\circ]$）、`elevation_deg`（$\phi \in [-90^\circ, 90^\circ]$）、および `distance_m`（$d \in [0.2, 20.0]\,\text{m}$）をクランプし、マイク正面を基準とした実効方位角 $\alpha = \text{effective\_binaural\_azimuth\_deg}(\text{azimuth\_deg}, \text{reference\_yaw\_deg}) \in [-180^\circ, 180^\circ]$ を算出する。
次にラジアン角 $\alpha_{\text{rad}} = \alpha \pi / 180$ および $\phi_{\text{rad}} = \phi \pi / 180$ を計算する。
聴取者の左右耳を結ぶ耳軸単位ベクトル $(1, 0, 0)$ と音源方向ベクトル $(\sin\alpha_{\text{rad}}\cos\phi_{\text{rad}},\ \cos\alpha_{\text{rad}}\cos\phi_{\text{rad}},\ \sin\phi_{\text{rad}})$ の内積から、耳軸に対する入射側面角 $\theta = \arcsin(|\sin\alpha_{\text{rad}}| \cdot \cos\phi_{\text{rad}}) \in [0, \pi/2]$ を求める。
符号 $s = \sin\alpha_{\text{rad}}$ が正（マイク正面から見て音源が右側）のときは左耳が対側耳、負（マイク正面から見て音源が左側）のときは右耳が対側耳となる。

### 2. Woodworth 式 ITD と 4 点ラグランジュ小数遅延補間

球面頭部モデルの頭半径 $a = 0.0875\,\text{m}$、音速 $c = 343.0\,\text{m/s}$ を用いて、両耳間時間差を次式で求める。

$$\Delta t_{\text{ITD}}(\theta) = \frac{a}{c} (\theta + \sin\theta)$$

サンプル単位の遅延量 $D_{\text{itd}} = \Delta t_{\text{ITD}}(\theta) \cdot f_s$（$f_s$ はサンプリング周波数）を算出し、音源が右側（$\sin\alpha_{\text{rad}} > 0$）なら左耳目標遅延を $D_{\text{itd}}$、右耳目標遅延を $0.0$、音源が左側なら逆、$\sin\alpha_{\text{rad}} = 0$（正面、真後ろ、天頂、天底）なら両耳とも $0.0$ とする。
ただし、4 点 3 次ラグランジュ補間の前後参照に必要な因果的マージンとして、両耳の読み出し基準位置に固定 `1.0` サンプルのオフセットを加え（`d_total = 1.0 + d_smoothed`）、整数部 $n = \lfloor d_{\text{total}} \rfloor$ と小数部 $\mu = d_{\text{total}} - n \in [0, 1)$ から時刻 $t - n + 1, t - n, t - n - 1, t - n - 2$ の 4 点をラグランジュ係数で補間する。
両耳へ共通の `+1.0` サンプル基準オフセットを加えるため、正面 `0°` では左右ともに `d_total = 1.0, \mu = 0.0` となり、相対時間差は厳密に `0.0` サンプルを保つ。

### 3. ILD 頭部陰影、前後シェルフ、および距離と空気吸収のモデル

`BinauralMode::ItdIld` における ILD は、側方度 $u = \sin\theta \in [0, 1]$ に比例した広帯域減衰と高域シェルフ減衰の 2 要素で構成する。
対側耳には高域シェルフ（`BiquadKind::HighShelf`, $f_c = 1800.0\,\text{Hz}$, ゲイン $-12.0 \cdot u\,\text{dB}$）と広帯域減衰（$-4.0 \cdot u\,\text{dB}$ 相当）を適用し、同側耳にはシェルフゲイン `0.0 dB` と補償ゲイン（$+1.5 \cdot u\,\text{dB}$ 相当）を与えることで、低域はほぼ両耳同レベルのまま中高域の頭部陰影が自然に生じる。
前後方向の手掛かりとして、背面係数 $r = \max(0.0, -\cos\alpha_{\text{rad}}) \cdot \cos\phi_{\text{rad}} \in [0, 1]$ に応じて耳介の背後減衰シェルフ（`HighShelf`, $f_c = 4500.0\,\text{Hz}$, ゲイン $-3.0 \cdot r\,\text{dB}$）を両耳共通で掛ける。

距離モデルでは、まず近接効果（$d < 1.0\,\text{m}$）として近接比 $p = \operatorname{clamp}((1.0 - d) / (1.0 - 0.2),\ 0.0,\ 1.0)$ に応じた低域シェルフ（`LowShelf`, $f_c = 150.0\,\text{Hz}$, ゲイン $+4.0 \cdot p\,\text{dB}$）を適用し、次に距離ゲイン $g_{\text{dist}}(d) = \min(2.0,\ 1.0 / d)$（`0.2 m` 時上限 `+6.02 dB`、`1.0 m` 時 `0.0 dB`、`20.0 m` 時 `-26.02 dB`）を掛ける。
空気吸収には 1 次ローパスフィルタ $y[n] = y[n-1] + \alpha_{\text{air}} (x[n] - y[n-1])$ を用い、$d \le 1.0\,\text{m}$ では $\alpha_{\text{air}} = 1.0$（バイパス相当）、$d > 1.0\,\text{m}$ ではカットオフ $f_c(d) = \operatorname{clamp}(20000.0 / (1.0 + 0.15 (d - 1.0)),\ 2500.0,\ 20000.0)\,\text{Hz}$ に対する係数 $\alpha_{\text{air}} = 1 - e^{-2\pi f_c(d) / f_s}$ を計算する。

### 4. HRTF モードのグリッド双線形補間と畳み込み

`BinauralMode::Hrtf` では、仰角 5 点（$\phi \in \{-90^\circ, -45^\circ, 0^\circ, +45^\circ, +90^\circ\}$）と方位角 13 点（$\alpha \in [0^\circ, 180^\circ]$、`15°` 刻み）で構成した片側対称の最小位相 `HrirTable` を保持する。
任意の方位角 $\alpha$ については絶対値 $|\alpha|$ を用いてテーブル上の同側耳（`ipsi`）および対側耳（`contra`）の係数を引き、$\alpha \ge 0$ なら `(ipsi -> R, contra -> L)`、$\alpha < 0$ なら `(ipsi -> L, contra -> R)` へ割り当てることで左右反転対称性を保証する。
補間時は隣接する 4 グリッド点（方位角 2 点 × 仰角 2 点）の重み $w_{ij}$ を用いて、64 タップ最小位相 FIR 係数 $h[k] = \sum w_{ij} h_{ij}[k]$ と純粋遅延 $\Delta t_{\text{ITD}} = \sum w_{ij} \Delta t_{ij}$ を算出し、モノラル化した入力に対して各チャネルの FIR 畳み込み、ラグランジュ小数遅延、および共通距離モデルの順に処理を行う。
なお、HRIR テーブルのサンプリングレートは基準 `48000 Hz` で設計し、`compile` 時に実サンプルレートが `48000 Hz` と異なる場合のみ事前補間リサンプルを 1 回実行して `CompiledNode` 内部テーブルへ格納する（RT 実行中のリサンプルとメモリ確保は行わない）。

### 5. 2D 空間パッドの座標変換

GUI の 2D 空間パッド（幅 $W$、高さ $H$）では、中心 $(c_x, c_y) = (W/2, H/2)$、有効半径 $R = 0.44 \min(W, H)$ とする。
ローカル座標 $(x, y)$ からのベクトル $(dx, dy) = (x - c_x, c_y - y)$（上方向が正）に対し、方位角は $\alpha = \operatorname{atan2}(dx, dy) \cdot 180 / \pi$（上 `0°`、右 `+90°`、左 `-90°`、下 `±180°`）として求める。
正規化半径 $r_{\text{norm}} = \operatorname{clamp}(\sqrt{dx^2 + dy^2} / R,\ 0.0,\ 1.0)$ からは対数距離写像 $d = 0.2 \cdot (20.0 / 0.2)^{r_{\text{norm}}}$ によって距離 `0.2..=20.0 m` を算出し、参照距離 `1.0 m` は $r_{\text{norm}} = \ln(1.0 / 0.2) / \ln(100.0) \approx 0.349$ の同心円上に位置づける。

### 6. マイク正面基準の角度折り返しと 8 方向ラベル判定

`wrap_azimuth_deg(deg)` は、非有限値を `0.0` とした上で、`[-180.0, 180.0]` の範囲内の値をそのまま返し、範囲外の有限角度については `(deg + 180.0).rem_euclid(360.0) - 180.0`（`deg > 0.0` かつ結果が `-180.0` になる境界は `+180.0` に保持）によって `[-180.0, 180.0]` へ折り返す。
実効方位角は `effective_binaural_azimuth_deg(azimuth_deg, reference_yaw_deg) = wrap_azimuth_deg(az - ref_yaw)` とし、各方向プリセットの目標方位角は `binaural_preset_target_azimuth(preset, reference_yaw_deg) = wrap_azimuth_deg(ref_yaw + preset.offset_deg())` とする。

`BinauralDirectionPreset::from_effective_azimuth(a)` は、折り返し後の実効方位角 $a \in [-180.0, 180.0]$ を幅 `45°` ずつの 8 区間へ隙間なく対応づける。

| 実効方位角 $a$ の区間（度） | プリセット列挙子 | 方向ラベル | 短縮ラベル |
| --- | --- | --- | --- |
| `[-22.5, 22.5]` | `Front` | `"Front"` | `"Front"` |
| `(22.5, 67.5)` | `FrontRight` | `"Front-Right"` | `"FR"` |
| `[67.5, 112.5]` | `Right` | `"Right"` | `"Right"` |
| `(112.5, 157.5)` | `BackRight` | `"Back-Right"` | `"BR"` |
| `[157.5, 180.0]` または `[-180.0, -157.5]` | `Back` | `"Back"` | `"Back"` |
| `(-157.5, -112.5)` | `BackLeft` | `"Back-Left"` | `"BL"` |
| `[-112.5, -67.5]` | `Left` | `"Left"` | `"Left"` |
| `(-67.5, -22.5)` | `FrontLeft` | `"Front-Left"` | `"FL"` |

## 不変条件

- `I1`: 任意の有効および不正なパラメータ（範囲外数値ならびに `NaN` や `±Inf`）を与えて `CompiledAudioGraph::compile`、`set_node_param`、または `clamp_dsp_node_param` を実行しても、各パラメータは規定範囲（`azimuth_deg` $\in [-180.0, 180.0]$、`elevation_deg` $\in [-90.0, 90.0]$、`distance_m` $\in [0.2, 20.0]$、`reference_yaw_deg` $\in [-180.0, 180.0]$、`binaural_mode` $\in \{\text{ItdIld}, \text{Hrtf}\}$）に収まり、`validate_node_params` は範囲外および非有限値に対して `GraphValidationError::InvalidParameter` を返す。
- `I2`: `CompiledAudioGraph::process_block` および `set_node_param`（`EngineCommand::SetGraphNodeParam` 経由を含む）は、`BinauralPanner` ノードを含むグラフの実行中にヒープの割り当て、解放、およびロックを一切行わない。
- `I3`: `BinauralPanner` ノードは、入力サンプルまたは内部パラメータに `NaN` や `±Inf` が混入しても、すべての出力サンプルを有限値（`is_finite()`）に保ち、内部フィルタ状態やリングバッファを発散させない。
- `I4`: 実効方位角 `effective_binaural_azimuth_deg(azimuth_deg, reference_yaw_deg) == 0.0`（例: `azimuth_deg == reference_yaw_deg`）、`elevation_deg = 0.0`、かつ `distance_m = 1.0` のとき、`ItdIld` および `Hrtf` の両モードにおいて両耳間時間差および両耳間強度差はゼロとなり、任意の有限入力に対する左右チャネル出力サンプルは許容誤差 `1e-5` 以内で一致する。
- `I5`: 任意の角度オフセット $\alpha \in (0.0, 180.0)$ と同一の `elevation_deg`、`distance_m`、`reference_yaw_deg`、および `binaural_mode` について、`wrap_azimuth_deg(reference_yaw_deg + alpha)` 設定時の出力 `[l_pos, r_pos]` と `wrap_azimuth_deg(reference_yaw_deg - alpha)` 設定時の出力 `[l_neg, r_neg]` は左右反転対称性（$|l_{\text{pos}} - r_{\text{neg}}| \le 10^{-5}$ かつ $|r_{\text{pos}} - l_{\text{neg}}| \le 10^{-5}$）を満たす。
- `I6`: 同一の方位角と仰角かつ `1.0 <= d1 < d2 <= 20.0` のとき、定常正弦波に対する出力実効値（RMS）は `d2` のほうが `d1` より厳密に小さく、さらに高域正弦波（`8000 Hz`）の減衰比は低域正弦波（`250 Hz`）の減衰比より大きい（空気吸収効果）。
- `I7`: `enabled == false` 時は全出力サンプルが `[0.0, 0.0]` になり、`enabled == true` かつ `bypass == true` 時はサニタイズ済み入力 `[l, r]` が変更されずに出力へ通過する。
- `I8`: `binaural_pad_pos_to_polar` と `binaural_polar_to_pad_norm` は定義域内の任意の `(azimuth_deg, distance_m)` に対して往復変換誤差 `0.5°` および `0.02 m` 以内で可逆であり、2D 空間パッドおよび仰角バーの操作結果は `GraphSelectionTarget::GraphNode` の対象ノードへ反映されて Undo/Redo で元に戻る。
- `I9`: `wrap_azimuth_deg` は任意の有限実数を `[-180.0, 180.0]` へ折り返し、非有限値を `0.0` に正規化し、`BinauralDirectionPreset::from_effective_azimuth` は `[-180.0, 180.0]` の全方位角を隙間なく 8 方向ラベルへ写像するとともに、任意のプリセット `p` と任意の有効基準角 `r` に対して `BinauralDirectionPreset::from_effective_azimuth(effective_binaural_azimuth_deg(binaural_preset_target_azimuth(p, r), r)) == p` を満たす。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `azimuth_deg = 0.0, reference_yaw_deg = 0.0, elevation_deg = 0.0, distance_m = 1.0`, 正弦波入力 | `ItdIld` と `Hrtf` とも左右出力が `1e-5` 以内で一致し、`distance_m = 1.0` の低域近接ゲインも 0 dB | I4 |
| `azimuth_deg = +30.0, reference_yaw_deg = +30.0, elevation_deg = 0.0, distance_m = 1.0` | 実効方位角が `0.0°`（`"Front"`）となり、ITD と ILD がゼロかつ左右出力が `1e-5` 以内で一致する | I4, I9 |
| `azimuth_deg = +90.0` と `-90.0`（`reference_yaw_deg = 0.0`）、`elevation_deg = 0.0`、インパルス入力 | 対側耳のピーク遅延が約 `0.65 ms`（48 kHz で約 `31` サンプル）遅れ、かつ左右出力が `1e-5` 以内で反転一致する | I5 |
| `azimuth_deg = +45.0, elevation_deg = +30.0`（斜め前上）と `-135.0, -30.0`（斜め後下） | 左右非対称出力が生成され、かつ背面時は高域成分が前面時より減衰する | I3, I5 |
| `distance_m = 1.0` と `10.0`（`250 Hz` および `8000 Hz` 正弦波） | `10.0 m` で出力 RMS が約 `-20 dB` 減衰し、`8000 Hz` は空気吸収によりさらに大きく減衰する | I6 |
| `distance_m = 0.1`（下限未満）、`azimuth_deg = 270.0`、`NaN` サンプル入力 | `validate_node_params` はエラーを返し、DSP 実行時はクランプとサニタイズが行われて全出力が `is_finite()` かつ alloc=0 | I1, I2, I3 |
| `enabled = false` / `bypass = true` | `enabled = false` で `[0.0, 0.0]`、`bypass = true` でステレオ入力そのまま通過 | I7 |
| `effective_azimuth_deg` の境界値 `-22.5`, `22.5`, `67.5`, `157.5`, `-180.0` | それぞれ `"Front"`, `"Front"`, `"Right"`, `"Back"`, `"Back"` へ写像され、`±α` で左右対称なラベルになる | I9 |
| 2D パッドの右端、上端、および中央クリックとドラッグ確定 | 右端で `azimuth_deg ≈ +90°` かつ `distance_m ≈ 20.0 m`、上端で `0°`、ドラッグ確定で Undo 1 ステップ記録 | I8 |

## 受けいれ条件

- `A1`: `GraphNodeKind::BinauralPanner` が TOML のシリアライズおよびデシリアライズと `validate_node_params` に対応し、不正パラメータ拒否と既存コンフィグへの後方互換性が単体テストで確認できる。
- `A2`: `BinauralMode::ItdIld` において Woodworth 式小数遅延 ITD（真横約 `0.655 ms`）、頭部陰影と前後 ILD、ならびに共通の距離減衰、近接効果、および空気吸収が動作し、正面対称性、左右反転対称性、距離減衰、および NaN 防御が単体テストで確認できる。
- `A3`: `BinauralMode::Hrtf` において最小位相 64 タップ HRIR と分離 ITD の双線形補間畳み込みが動作し、全方位角と全仰角で有限出力かつ正面対称性と左右反転対称性を満たすことが単体テストで確認できる。
- `A4`: `CountingAllocator` を用いた結合テストで、`CompiledAudioGraph::process_block` および `AudioEngineRuntime` 経由の `EngineCommand::SetGraphNodeParam`（`AzimuthDeg`, `ElevationDeg`, `DistanceM`, `ReferenceYawDeg`, `BinauralMode`）実行時のヒープ割り当て数および解放数がともに `0` であることを確認できる。
- `A5`: GPUI ノードエディタの統合テストおよび実機 GUI 操作により、`+ Binaural Panner` ボタンでのノード追加、インラインパネルおよびインスペクタでの `ITD+ILD` / `HRTF` モード切替、8 方向ワンクリックプリセット（`Front`, `Left`, `Right`, `Back`, `FL`, `FR`, `BL`, `BR`）と方向ラベル表示、`Mic Yaw` / `Set Mic Front` 操作、2D 空間パッドと仰角および距離の操作、バイパス切替、ならびに Undo/Redo が動作することを確認できる。

## テスト設計

コア機能とリアルタイム保証の検証は新規結合テストファイル `crates/voxid/tests/adr0064_binaural_spatialization.rs` に実装し、`CountingAllocator` を `#[global_allocator]` として定義する。
テスト関数名は `adr0064_i1_...`〜`adr0064_i9_...`、`adr0064_a1_...`〜`adr0064_a4_...` の規則に従い、以下のケースを網羅する。

- `adr0064_i1_a1_config_validation_and_toml_roundtrip`: 正常パラメータの TOML 往復、境界値（`-180.0`, `180.0`, `-90.0`, `90.0`, `0.2`, `20.0`、`reference_yaw_deg` 省略時の既定 `0.0`）、範囲外値や非有限値や未知モードの拒否、および `clamp_dsp_node_param` 相当の正規化を検証する。
- `adr0064_i2_i3_a4_zero_alloc_and_nan_sanitization`: `BinauralPanner` を含む `CompiledAudioGraph` と `AudioEngineRuntime` に対し、`ItdIld` と `Hrtf` 両モードで `SetGraphNodeParam`（`ReferenceYawDeg` を含む）を連続発行しながら `process_block` と非有限サンプル入力を実行し、`thread_alloc_count() == 0`、`thread_dealloc_count() == 0`、および全出力 `is_finite()` を検証する。
- `adr0064_i4_i5_a2_a3_symmetry_and_itd_delay`: 正面 `0°` および `azimuth_deg == reference_yaw_deg != 0.0` での左右完全対称性、真横 `±90°` でのインパルス応答ピーク遅延差（`48000 Hz` で約 `31` サンプル $\approx 0.65\,\text{ms}$）、および任意角度 `±30°`, `±135°` での左右反転対称性を `ItdIld` と `Hrtf` の双方で検証する。
- `adr0064_i6_distance_attenuation_and_air_absorption`: `distance_m` を `0.5`, `1.0`, `5.0`, `20.0` と変化させた際の `250 Hz` と `8000 Hz` 正弦波の RMS 減衰を比較し、距離増大に伴う単調減衰と高域の空気吸収追加減衰を検証する。
- `adr0064_i7_enabled_and_bypass_semantics`: `enabled == false` 時の無音出力および `bypass == true` 時のステレオ入力パススルーを検証する。
- `adr0064_i9_direction_presets_and_mic_reference_mapping`: `wrap_azimuth_deg` の折り返しと非有限値正規化、8 方向ラベルの全境界値（`-22.5`, `22.5`, `67.5`, `112.5`, `157.5`, `±180.0`）、および任意の `reference_yaw_deg` に対するプリセット往復一致を検証する。

GUI と座標変換の検証は `crates/voxid-gui/tests/adr0064_gui_binaural_pad.rs` に実装する。
`adr0064_i8_i9_a5_binaural_pad_mapping_and_inline_controls` として、`binaural_pad_pos_to_polar` と `binaural_polar_to_pad_norm` の境界および往復誤差の検証、GPUI `VisualTestContext` 上での `+ Binaural Panner` 追加、8 方向ワンクリックプリセット（`Front`, `FL`, `Left`, `Back` 等）のクリックによる `azimuth_deg` と方向ラベル表示の更新、`Set Mic Front` / `Mic 0°` 操作、2D 空間パッドのマウスドラッグによる `azimuth_deg` と `distance_m` の更新、`ITD+ILD` / `HRTF` モード切替、および `Cmd+Z` / `Ctrl+Z` Undo を検証する。

## トレードオフ

- **内蔵最小位相 HRIR テーブル対外部 SOFA ロード**: 初期実装で外部 SOFA ファイルを必須にすると、ライセンス、配布ファイルサイズ、`wasm32` 互換性、およびテスト再現性の負担が増える。最小位相 64 タップ HRIR テーブルをコンパイル時定数として内蔵すれば、`wasm32` を含む全ターゲットで即座に決定的かつ無依存で動作する。一方で実測頭部個人差への追従はできないため、データ参照を分離して将来の外部ロード拡張へ備える。
- **最小位相分離補間対直接 FIR 補間**: 生 HRIR をそのまま線形補間すると、左右位置の中間で両耳時間差成分が二重ピーク化して櫛形フィルタ状の音質劣化を招く。最小位相フィルタと純粋遅延を分離して別々に補間する方式はテーブル生成時の分解前処理が要るものの、実行時の補間品質と連続角度移動時の滑らかさに優れる。
- **モノラル点音源畳み込み対真のステレオ空間化**: ステレオ入力の L/R を独立した 2 つの仮想音源として扱うと、CPU 負荷とバッファ状態が 2 倍になり、単一ノードの極座標 UI で 2 点の広がり幅まで管理する必要が生じる。本 ADR では `BinauralPanner` を単一点音源として扱い、入力のステレオ幅を維持したい場合は前段の `Splitter` と 2 個の `BinauralPanner` の並列配置で対応する設計とした。
- **`Box<BinauralPannerProcessor>` の採用**: `CompiledNode` に固定長リングバッファと FIR 配列を直接値埋め込みすると、`GainPan` や `Input` など全ノードのメモリフットプリントが増加する。コンパイル時のみ `Option<Box<BinauralPannerProcessor>>` を 1 回割り当てることで、未使用ノードへのメモリ影響をなくしつつ、オーディオスレッドでのゼロアロケーション保証を損なわない。

## 参考文献

- Woodworth, R. S., & Schlosberg, H. (1954). *Experimental Psychology* (Revised ed.). Holt, Rinehart & Winston.（球面頭部モデルによる両耳間時間差 ITD 近似式）
- Gardner, W. G., & Martin, K. D. (1995). HRTF measurements of a KEMAR. *Journal of the Acoustical Society of America*, 97(6), 3907–3908.（KEMAR 頭部伝達関数計測および最小位相分解の基礎知見）
- Kulkarni, A., Isabelle, S. K., & Colburn, H. S. (1999). Sensitivity of human subjects to head-related transfer-function phase spectra. *Journal of the Acoustical Society of America*, 105(5), 2821–2840.（最小位相 HRTF と純粋 ITD 分離の知覚的妥当性）
- ANSI/ASA S1.26-2014 / ISO 9613-1:1993. *Method for Calculation of the Absorption of Sound by the Atmosphere*.（距離に応じた高域空気吸収減衰モデルの基礎）
