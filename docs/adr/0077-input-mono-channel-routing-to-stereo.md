# ADR 0077: モノラル入力チャンネルの L/R ステレオルーティング（InputChannelMode）

Status: proposed

## 文脈

現状の `voxid` は、1 チャンネルの入力ストリームだけを左右両チャンネルへ複製しており、2 チャンネルオーディオインタフェースの片側入力のみにモノラルマイクを接続した環境を正しく扱えない。
具体的には、`Steinberg UR22mkII` のような 2 チャンネル以上のインタフェースにおいて Input 1 のみにマイクを接続すると、OS およびオーディオドライバは 2 チャンネルのステレオフレーム `[L, 0.0]` をアプリへ渡す。
その結果、右チャンネルが無音のまま下流へ流れるため、音声出力が片耳のみになるだけでなく、2D 波形の表示も上半分（L チャンネル側）しか描画されない問題が起きている。

この問題は、入力チャンネルごとにパン（`pan`）を中央へ戻すだけでは解決しない。
なぜなら、パンの演算は左右の入力サンプルそれぞれに定数を掛ける処理であるため、右チャンネルの入力サンプルが `0.0` のままでは右チャンネルの出力も常に `0.0` になるからである。
そのため、オーディオ処理の前段で左右のどちらのチャンネル、または左右の和をモノラル信号として両チャンネルへ複製するかを明示的に選べる入力チャンネルモードが必要になる。

そこで本 ADR では、入力デバイス設定に `InputChannelMode`（`Stereo`、`MonoL`、`MonoR`、および `MonoSum`）を導入し、既存の `config.toml` との後方互換性を保ちながら、インスペクタと入力ノード設定からワンクリックで即時切り替えできる設計を定める。

## 調査した事項

`.worktrees/adr-proposals`（コミット `2e37d03`）の関連実装を調査し、以下の事実を確かめた。

- [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs)（245〜272 行目）の `CaptureProducer::push_interleaved_frames` は、`channels == 1` のときのみ `let r = if ch == 1 { l } else { samples[base + 1] };` として左サンプルを右へ複製し、`channels >= 2` の場合は先頭 2 チャンネルをそのまま `StereoFrame`（`[f32; 2]`）として SPSC リングへ書き込んでいる。
- [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)（548〜560 行目、666〜674 行目、および 1170〜1178 行目）の `MacOsInputStream::open` と `MacOsFullDuplexStream::open` は、`stereo_f32_asbd(dev_rate)`（`channels_per_frame = 2`）で CoreAudio AUHAL を構成するため、2 チャンネルオーディオインタフェースの Input 1 のみにマイクを接続した場合も `push_stereo_frames` 経由で `[L, 0.0]` のステレオフレームがエンジンへ供給される。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)（713〜738 行目および 1306〜1327 行目）の `InputDevice` および `InputDevice::new` には、ステレオとモノラルの入力チャンネルルーティングを表すフィールドが存在しない。また、`InputDevice` を構造体リテラルで直接構築する箇所が [crates/voxid/src/catalog.rs](../../crates/voxid/src/catalog.rs)（165 行目）、[crates/voxid-gui/src/web_bridge.rs](../../crates/voxid-gui/src/web_bridge.rs)（121 行目）、および各テストに存在する。
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)（725〜814 行目、832〜960 行目、および 1410〜1475 行目）の `AudioGraph::process_block` は、コンパイル済みグラフ経路と従来経路の 2 系統を持つ。コンパイル済みグラフ経路（728〜786 行目）では、`inputs` から読んだ生サンプルにファイル、BGM、および SE の音声を合成し、`active_gain`、`fader_gain`、`pan_left`、`pan_right`、および `phase_sign` を掛けて `input.compiled_scratch` へ書き込み、その配列を `CompiledAudioGraph::process_block`（774 行目）、`metering_tap.process_channel`（779〜785 行目）、および `push_compiled_recording_tap`（810 行目および 1426〜1430 行目）へ渡している。一方、従来経路（832〜960 行目）では Stage 2 で `scratch` を作り、Stage 3 の `conversion_stage` と `input.eq`、Stage 6 の `metering_tap.process_channel`（893〜899 行目）、`recording_scratch`（901〜903 行目）、および Stage 4 の送信とモニター処理へ渡している。
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)（827〜858 行目および 1237〜1261 行目）の `CompiledNode`（`GraphNodeKind::Input`）は、`inputs.get(dev_idx)` へ `input_duck_gains` と `input_eqs` を適用して `node.output_buffer` へ出力する。`AudioGraph` 経路ではすでに `pan_left` と `pan_right` を掛けた後の `compiled_scratch` が `inputs` に渡されるため、仮に `AudioGraph` でパンを掛けた後に `CompiledNode::Input` で再度 `MonoL` や `MonoR` 複製を行うと、左右へ振ったパン定位が上書きされて失われる。
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)（99〜280 行目）の `EngineCommand` には、`SetInputPhaseInvert` や `SetInputBypass` と並ぶライブ更新コマンドが存在するが、チャンネルモードを更新するバリアントはまだない。また、[crates/voxid/src/mixer/types.rs](../../crates/voxid/src/mixer/types.rs)（64〜81 行目および 179〜197 行目）の `InputChannelConfig` と [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)（99〜163 行目および 511〜549 行目）の `reload_config` は、`AudioIoDriver` 稼働中の設定再読込時に `MixerSnapshot` 経由で `ApplySnapshot` を送出する。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs)（66〜82 行目および 548〜558 行目）の `ChannelMixerState` と [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（905〜945 行目、1127〜1182 行目、および 2564〜2577 行目）の `GuiEngineBridge` は、入力パラメータを `config.inputs` と `state.channels` の間で同期し、`dispatch_command` で `EmbeddedInGui` と `AttachedClient` の双方へ `EngineCommand` を送る。なお、現状の `bridge.rs` は `mark_dirty()` による 50 ms デバウンス保存を残しており、提案中の [ADR 0072](0072-immediate-config-save-on-edit.md) がこれを即時保存へ置き換える設計である。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（5273〜5379 行目および 9122〜9149 行目）の `render_inspector` には入力チャンネル用の Gain、Pan、Delay、Phase φ、および Bypass 操作があるが、入力チャンネルモードの UI はない。また、`paint_waveform_canvas`（9122〜9149 行目）は上レーンに `peak_l_linear`、下レーンに `peak_r_linear` を描画する。さらに [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs)（1403〜1607 行目および 1609〜1841 行目）の `render_node_params_controls` は、ノードインスペクタとフローティングパラメータパネルの双方から呼ばれるが、`GraphNodeKind::Input` の分岐が未実装で `_ => {}`（1838 行目）に落ちている。

## 実装すること

本 ADR では、モノラル入力のステレオ複製処理、リアルタイムコマンドおよび設定永続化、ならびに GUI 切り替え操作について、以下の 3 点を実装する。

### 1. `InputChannelMode` の定義と設定ファイルの後方互換維持

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に、入力チャンネルの L/R ルーティング方式を表す列挙型 `InputChannelMode` を追加する。
バリアントは既定値の `Stereo`、左チャンネルを左右へ複製する `MonoL`、右チャンネルを左右へ複製する `MonoR`、および左右の平均を両チャンネルへ複製する `MonoSum` の 4 種とし、`#[serde(rename_all = "snake_case")]` で TOML 上は `"stereo"`、`"mono_l"`、`"mono_r"`、および `"mono_sum"` として表現する。

`InputDevice` には `#[serde(default, skip_serializing_if = "InputChannelMode::is_default")] pub channel_mode: InputChannelMode` を追加し、`InputDevice::new` および構造体リテラル構築箇所では既定値 `InputChannelMode::Stereo` を設定する。
既存の `config.toml` に `channel_mode` キーが存在しない場合は、`#[serde(default)]` によりエラーを出さずに `InputChannelMode::Stereo` として読み込み、従来のステレオ入力動作を完全に保つ。
なお、`MixerSnapshot` 経由のライブ設定同期と整合を保つため、[crates/voxid/src/mixer/types.rs](../../crates/voxid/src/mixer/types.rs) の `InputChannelConfig` にも同じ `#[serde(default, skip_serializing_if = "InputChannelMode::is_default")] pub channel_mode: InputChannelMode` を追加し、`config_to_snapshot` で転記する。

### 2. RT 非割り当てな L/R 変換と即時エンジン反映

`InputChannelMode` には、1 フレーム `[l, r]` をヒープ割り当てなしで変換する純粋メソッド `route_frame(self, frame: StereoFrame) -> StereoFrame` を実装する。
変換処理では先に入力の `l` と `r` について非有限値（`NaN`、`+Inf`、および `-Inf`）を `0.0` へサニタイズし、`Stereo` では `[l, r]`、`MonoL` では `[l, l]`、`MonoR` では `[r, r]`、`MonoSum` では `m = 0.5 * (l + r)` を計算したうえで再度有限値検査を行い `[m, m]` を返す。

オーディオエンジン側では、`AudioGraph::process_block`（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)）のコンパイル済みグラフ経路と従来経路の双方において、入力サンプル読込直後かつパン（`pan_left` と `pan_right`）、位相反転、ディレイ、入力メータリング（`metering_tap.process_channel`）、および入力録音タップ（`recording_tap`）の**前段**で `input.channel_mode.route_frame(...)` を適用する。
これにより、2 チャンネルオーディオインタフェースの Input 1 のみに接続した `[L, 0.0]` 信号に対して `MonoL` を選んだ場合、後段のパン定位が維持されたまま左右両チャンネルへ同じ音声が流れ、2D 波形の両側（上下）および縦型 L/R メーターの両方が正しく反応する。

また、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `CompiledNode`（`kind == GraphNodeKind::Input`）にも `channel_mode: InputChannelMode` を持たせ、`CompiledAudioGraph` に更新メソッド `set_input_channel_mode(&mut self, device_index: usize, channel_mode: InputChannelMode)` を設ける。
`CompiledAudioGraph::process_block` を単体で呼び出した場合は `GraphNodeKind::Input` 段で `route_frame` を適用し、`AudioGraph::process_block` から呼び出す場合はパン適用後の二重上書きを防ぐため入力ルーティング済み専用の内部メソッド `process_block_pre_routed` を経由する。

ライブ切り替えのため、[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) の `EngineCommand` に `SetInputChannelMode { id: InputId, channel_mode: InputChannelMode }` を追加する。
`AudioGraph::drain_commands` はこのコマンドおよび `ApplySnapshot` を受信したとき、`GraphInput::channel_mode` と `CompiledAudioGraph` 内の対応入力モードをその場で書き換えるため、`AudioIoDriver` の停止やグラフ再コンパイルを伴わずに即時反映される。

### 3. インスペクタと入力ノード設定のワンクリック切り替えと即時保存

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `ChannelMixerState` に `pub channel_mode: InputChannelMode` と `MixerShellState::set_channel_mode` を追加し、`GuiEngineBridge::sync_into_shell_state` で `InputDevice::channel_mode` と同期する。
あわせて、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) に `GuiEngineBridge::set_input_channel_mode(&mut self, id: ChannelId, channel_mode: InputChannelMode) -> Result<(), EngineError>` を実装する。

`set_input_channel_mode` は、対象 `id` の存在を確認して `self.config.inputs[idx].channel_mode` を更新した後、[ADR 0072](0072-immediate-config-save-on-edit.md) の方針に従ってデバウンス待機を行わず即座に `config.toml` へ原子的保存を実行する（値が現在と同一の no-op 時はディスク書き込みをスキップする）。
同時に `self.dispatch_command(EngineCommand::SetInputChannelMode { id: InputId(id.0), channel_mode })` を呼び出し、`EmbeddedInGui` モードと `AttachedClient` モードの双方で音声エンジンへ即時反映する。

GUI では、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` に `apply_channel_mode(&mut self, cid: ChannelId, mode: InputChannelMode)` を設け、次の 2 箇所へ `Stereo`、`Mono L`、`Mono R`、および `Mono Sum` の 4 つのワンクリック切り替えボタン（現在選択中のモードをアクティブ強調）を配置する。

- **左ペインのインスペクタ**: `render_inspector` の入力チャンネル領域（`!is_output` 分岐内の `Phase φ` / `Bypass` ボタン付近）に `Input Mode` 行を設け、`insp-chmode-stereo`、`insp-chmode-monol`、`insp-chmode-monor`、および `insp-chmode-monosum` の各ボタンを配置する。
- **ノードエディタの入力ノード設定**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `render_node_params_controls` に `GraphNodeKind::Input` 分岐を追加し、`node.device_id` から対応する `InputDevice` の `ChannelId` と現在モードを引いて同じ 4 ボタン（要素 ID 接頭辞 `{id_prefix}in-chmode-*`）を描画する。これにより、下部インラインインスペクタと右上のフローティングパラメータパネルの両方からワンクリックで同じ設定を切り替えられる。

なお、将来他の箇所からも編集 API を再利用できるよう、[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) にも純粋な設定編集関数 `set_input_channel_mode(config: &VoxidConfig, id: &str, channel_mode: InputChannelMode) -> Result<VoxidConfig, EditError>` を追加する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs) の `CaptureProducer::push_interleaved_frames` への `InputChannelMode` 持ち込み（OS キャプチャコールバック側スレッドは `EngineCommandQueue` を持たず、`MacOsInputStream` などは `push_stereo_frames` を直接呼ぶため、ルーティングを `AudioGraph` 段へ置くほうがドライバ再起動なしで即時切り替えでき、ファイルソースや `MemoryIoDriver` でも均一に動作する。既存の `channels == 1` 時 `r = l` 複製はそのまま維持する）。
- CLI サブコマンド（`voxid devices channel-mode` 等）および専用 `IpcRequest` バリアントの追加（`AttachedClient` モードの GUI からは既存の `IpcRequest::SendCommand` と `config.toml` 即時保存で即時反映できるため、CLI 操作の追加は別 ADR に分離する）。
- 3 チャンネル以上のマルチチャンネルオーディオインタフェースにおけるチャンネル番号指定ルーティング（Ch 3 以降の任意選択は対象外とし、L と R の 2 チャンネルを対象とする）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に `InputChannelMode` を定義し、`InputDevice` へ追加する。

```rust
/// Input stereo/mono channel routing applied before panning and metering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputChannelMode {
    /// Keep L and R channels as captured (`[L, R]`).
    #[default]
    Stereo,
    /// Duplicate the left channel to both L and R (`[L, L]`).
    MonoL,
    /// Duplicate the right channel to both L and R (`[R, R]`).
    MonoR,
    /// Sum L and R equally into both L and R (`[0.5 * (L + R), 0.5 * (L + R)]`).
    MonoSum,
}

impl InputChannelMode {
    /// Returns `true` when this mode is the backward-compatible default (`Stereo`).
    #[must_use]
    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Stereo)
    }

    /// Routes one stereo frame without heap allocations and clamps non-finite values to `0.0`.
    #[must_use]
    #[inline]
    pub fn route_frame(self, frame: [f32; 2]) -> [f32; 2] {
        let l = if frame[0].is_finite() { frame[0] } else { 0.0 };
        let r = if frame[1].is_finite() { frame[1] } else { 0.0 };
        match self {
            Self::Stereo => [l, r],
            Self::MonoL => [l, l],
            Self::MonoR => [r, r],
            Self::MonoSum => {
                let m = 0.5 * (l + r);
                let safe = if m.is_finite() { m } else { 0.0 };
                [safe, safe]
            }
        }
    }
}

pub struct InputDevice {
    // ... 既存フィールド
    #[serde(default, skip_serializing_if = "InputChannelMode::is_default")]
    pub channel_mode: InputChannelMode,
}
```

あわせて、[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) の `EngineCommand`、[crates/voxid/src/mixer/types.rs](../../crates/voxid/src/mixer/types.rs) の `InputChannelConfig`、および [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `ChannelMixerState` を以下のとおり拡張する。

```rust
// crates/voxid/src/engine/mod.rs
pub enum EngineCommand {
    // ... 既存バリアント
    SetInputChannelMode {
        id: InputId,
        channel_mode: InputChannelMode,
    },
}

// crates/voxid/src/mixer/types.rs
pub struct InputChannelConfig {
    // ... 既存フィールド
    #[serde(default, skip_serializing_if = "InputChannelMode::is_default")]
    pub channel_mode: InputChannelMode,
}

// crates/voxid/src/ui_state/mod.rs
pub struct ChannelMixerState {
    // ... 既存フィールド
    pub channel_mode: InputChannelMode,
}
```

## 不変条件

- `I1`: `VoxidConfig::from_toml_str` は `[[inputs]]` に `channel_mode` キーが無い従来の `config.toml` をエラーにせず `InputChannelMode::Stereo` として読み込み、`stereo`、`mono_l`、`mono_r`、および `mono_sum` の各値は TOML 往復直列化後も同一の `InputChannelMode` に保たれる。
- `I2`: `InputChannelMode::route_frame`、およびこれを使用する `AudioGraph::process_block` と `CompiledAudioGraph::process_block` の入力段は、非有限値（`NaN`、`+Inf`、`-Inf`）を `0.0` に置換したうえで、`Stereo` で `[L, R]`、`MonoL` で `[L, L]`、`MonoR` で `[R, R]`、`MonoSum` で `[0.5 * (L + R), 0.5 * (L + R)]` をヒープ割り当てなしで出力し、後段のパン、メータリング、波形バケット、および録音タップへ反映する。
- `I3`: `GuiEngineBridge::set_input_channel_mode` および GUI のインスペクタまたは入力ノード設定によるモード切り替えは、`AudioIoDriver` を停止せず即時保存で `config.toml` を更新（同一値への no-op 時は書き込みをスキップ）し、`EngineCommand::SetInputChannelMode` 経由でオーディオエンジンと双方の UI 表示へ即座に反映される。

境界の入力に対する期待動作を次の表に示す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `channel_mode` キーが欠落した従来の `config.toml` | エラーなく読み込まれ、`InputDevice::channel_mode` が `InputChannelMode::Stereo` になる | I1 |
| 未知の文字列（例: `channel_mode = "unknown"`）を含む `config.toml` | パースエラーを返し、不正なモードを受理しない | I1 |
| 2ch 片側入力 `[0.6, 0.0]` に対する `Stereo`、`MonoL`、`MonoR`、および `MonoSum` | 出力がそれぞれ `[0.6, 0.0]`、`[0.6, 0.6]`、`[0.0, 0.0]`、および `[0.3, 0.3]` になり、`MonoL` と `MonoSum` では波形バケットの `peak_l_linear` と `peak_r_linear` がともに正で一致する | I2 |
| 無音入力 `[0.0, 0.0]` に対する全モード | 4 モードすべてで `[0.0, 0.0]` が出力される | I2 |
| 非有限サンプル `[f32::NAN, 0.4]` または `[f32::INFINITY, f32::NEG_INFINITY]` | 非有限成分が `0.0` に置換され、`[f32::NAN, 0.4]` は `MonoL` で `[0.0, 0.0]`、`MonoR` で `[0.4, 0.4]`、`MonoSum` で `[0.2, 0.2]` となり、`[Inf, -Inf]` は全モードで `[0.0, 0.0]` になる | I2 |
| 最大値 `[f32::MAX, f32::MAX]` に対する `MonoSum` | `0.5 * (L + R)` が `Inf` へオーバーフローした場合も非有限値防御により `0.0` となり、`NaN` や `Inf` を出力しない | I2 |
| `MonoL` かつ `pan = +1.0`（右振り切り）で `[0.8, 0.0]` を `AudioGraph::process_block` へ入力 | 先に `[0.8, 0.8]` へ複製された後にパンが適用されるため、右チャンネルにも信号が出力され二重上書きで無音にならない | I2 |
| インスペクタまたは入力ノード設定で `Mono L` をクリックし、続けて同じ `Mono L` を再クリック | 1 回目はデバウンス待機なしで `config.toml` が `"mono_l"` に保存されてエンジンへ即反映され、2 回目の no-op クリックでは不要な保存回数増加が起きない | I3 |

## 受けいれ条件

- `A1`: `channel_mode` を持たない既存 `config.toml` が後方互換で `Stereo` として読み込まれ、`Stereo`、`MonoL`、`MonoR`、および `MonoSum` が `AudioGraph`（コンパイル済みグラフ経路と従来経路の双方）と `CompiledAudioGraph` で L/R 出力および波形バケットへ正しく反映される。
- `A2`: `VoxidApp` のチャンネルインスペクタとノードエディタの `Input` ノード設定の双方から `Stereo`、`Mono L`、`Mono R`、および `Mono Sum` をワンクリックで切り替えられ、双方の UI 状態が同期しつつ即時 `config.toml` 保存と即時エンジン反映が行われる。
- `A3`: `AudioGraph::process_block` と `CompiledAudioGraph::process_block` におけるチャンネルルーティング処理が RT スレッド上でヒープ割り当てを行わず、`NaN` と `Inf` の入力を安全に処理し、`cargo test -p voxid` と `cargo test -p voxid-gui` がすべてパスする。

## テスト設計

単体テストおよび結合テストを `crates/voxid/tests/adr0077_input_channel_mode.rs` および `crates/voxid-gui/tests/adr0077_gui_input_channel_mode.rs` に実装する。

- `adr0077_i1_a1_config_default_and_roundtrip`: `channel_mode` を省略した既存形式の `config.toml` が `InputChannelMode::Stereo` として読み込まれること、4 バリアントの TOML 往復直列化が一致すること、および未知の文字列がパースエラーになることを検証する（`I1`, `A1`）。
- `adr0077_i2_a1_a3_route_frame_and_nonfinite_sanitization`: `Stereo`、`MonoL`、`MonoR`、および `MonoSum` に対する通常値、無音、`NaN`、`+Inf`、`-Inf`、および `f32::MAX` の変換結果を検証し、すべての非有限入力が `0.0` に抑止されることを確認する（`I2`, `A1`, `A3`）。
- `adr0077_i2_a1_a3_audio_graph_and_compiled_graph_routing`: 2ch 片側入力 `[L, 0.0]`（および `[0.0, R]`、`[L, R]`）に対し、`AudioGraph`（コンパイル済みグラフ有効と `None` の双方）および `CompiledAudioGraph` 単体で `Stereo`、`MonoL`、`MonoR`、`MonoSum` の出力、パンとの併用（`MonoL` かつ `pan = +1.0`）、L/R 波形バケット生成（`peak_l_linear == peak_r_linear`）、および `EngineCommand::SetInputChannelMode` によるライブ切り替えを検証し、あわせて既存の割り当て検査パターン（`ALLOC_COUNT` 等）で `process_block` 中のヒープ割り当て 0 回を確認する（`I2`, `A1`, `A3`）。
- `adr0077_i3_a2_bridge_and_gui_inspector_and_node_editor_switch`: `GuiEngineBridge::set_input_channel_mode` および `#[gpui::test]` 上の `VoxidApp` を用い、チャンネルインスペクタ（`insp-chmode-*`）と入力ノード設定（`render_node_params_controls` の `GraphNodeKind::Input` ボタン）のそれぞれから `Mono L`、`Mono R`、`Mono Sum`、および `Stereo` へワンクリックで切り替えたとき、双方の UI 状態が同期し、デバウンス待機なしで `config.toml` へ保存され（no-op 再クリック時は保存回数不変）、かつ `AudioEngineRuntime` の出力 L/R と波形バケットへ即反映されることを検証する（`I3`, `A2`）。

手作業での確認手順として、`Steinberg UR22mkII` 等の 2 チャンネルオーディオインタフェースの Input 1 のみにマイクを接続した状態で `voxid-gui` を起動し、初期状態（`Stereo`）では波形の上半分のみが振れること、インスペクタまたはノードエディタの入力ノードから `Mono L` をワンクリックすると即座に波形の両側と L/R ステレオメーターの両方が振れて両耳から聞こえること、およびアプリ再起動後も `Mono L` 設定が維持されることを確認する。

## トレードオフ

モノラルからステレオへの変換を `capture.rs` の `CaptureProducer` ではなく `AudioGraph::process_block`（および単体呼び出し時の `CompiledAudioGraph`）へ配置した理由は、OS キャプチャコールバックの `CaptureProducer` へロックフリー指令経路を新設したりモード変更ごとに `AudioIoDriver` を再起動したりする複雑さを避けつつ、`LoopAudio`、`OneShotAudio`、`BGM`、`SE`、および `MemoryIoDriver` を含むすべての入力ソースへ統一的に適用するためである。
これにより、`AudioGraph` 側の `GraphInput` が `channel_mode` のライブ状態を保持し、`EngineCommand::SetInputChannelMode` だけで音途切れなく即時にルーティングを切り替えられる。

また、`CompiledAudioGraph` と `AudioGraph` の二重適用を避けるため、`AudioGraph` からは入力ルーティング済み向けの `process_block_pre_routed` を呼ぶ設計とした。
代替案として `AudioGraph` のパン処理を `CompiledNode::Input` の後段へ移す案もあったが、既存の入力波形とステレオメーター（`metering_tap`）および `RecordingTap::Input` が `compiled_scratch` を参照する契約を壊さずに最小変更で実現できるため、前段ルーティングと専用内部呼び出しの組み合わせを採用した。

## 参考文献

- [ADR 0009: GUI、オーディオエンジン、BS.1770-4 計測、およびネイティブドライバ接続の統合](0009-gui-engine-and-metering-integration.md)
- [ADR 0011: ノードエディタおよび編集可能オーディオグラフの設計](0011-node-editor-audio-graph.md)
- [ADR 0013: 物理入出力デバイス、アプリケーション音声、およびシステム音声の列挙と取り込み](0013-physical-device-app-and-system-audio-capture.md)
- [ADR 0072: 編集操作ごとの即時設定保存とドラッグ確定時の永続化](0072-immediate-config-save-on-edit.md)
