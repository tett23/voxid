# ADR 0156: CompiledNode のクリックレスランプとバイパス統一、BinauralPanner 状態リセット、および Bridge/IPC 状態同期の修正

Status: proposed {"depends":["docs/adr/0155-fix-graph-node-index-offset-and-group-live-ops.md"]}

## 文脈

[ADR 0133](0133-click-free-dsp-node-enable-and-bypass-crossfade.md) では、`SmoothedParam` と共通ヘルパ `crossfade_wet_dry` を用いて、DSP ノードの `enabled` および `bypass` の遷移を 5〜10 ms の滑らかなランプへ統一する設計を定めた。
しかし、[ADR 0133](0133-click-free-dsp-node-enable-and-bypass-crossfade.md) では `Input`、`Output`、`Splitter`、`Mixer` ノードへのランプ適用を実装対象外としていたため、これらのノードでは依然として `node.enabled` による 1 サンプルでの即時遮断と即時復帰が発生し、クリックノイズや波形の不連続を引き起こしている。
さらに、これらのノードは `node.bypass` および `wet_mix` を参照していないため、通常時とグループ所属時（`node.group_index.is_some()`）で `bypass` や無効化の挙動が食い違い、波形と音声の振る舞いが一貫しない。

あわせて、コードベース全体の監査（[調査記録](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md)）により、音声エンジンと GUI ブリッジの間で 3 つの状態不整合が確認された。
第 1 に、`reset_compiled_node_state` が `BinauralPannerProcessor::reset_dsp_state` を呼び出していないため、グループバイパス完了後の状態リセットでバイノーラル処理の内部状態が残留する。
第 2 に、`GuiEngineBridge` の `dispatch_graph_nodes_enabled` と `set_graph_node_bypass` が `self.runtime` の存在を前提にノード添字を解決しているため、`RuntimeMode::AttachedClient` モードで IPC コマンドが送信されない。
第 3 に、`GuiEngineBridge` のライブ操作が `bridge.config` のみを更新して `AudioEngineRuntime::config` を更新しないため、録音タップ解決やファイル再生判定が古い設定を参照する。

本 ADR では、[ADR 0133](0133-click-free-dsp-node-enable-and-bypass-crossfade.md) の対象外であった `Input`、`Output`、`Splitter`、`Mixer` ノードへクリックレスランプと一貫した `bypass` 意味論を導入し、あわせて上記 3 件の状態リセットおよび状態同期の欠陥を修正する仕様を定める。

## 調査した事項

`.worktrees/adr-proposals` の現行コードを調査し、以下の事実を確認した。

- **`Input`、`Output`、`Splitter`、`Mixer` における無ランプ切断と `bypass` 無視**:
  [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1208-L1230) の `CompiledAudioGraph::compile` は全ノード種別に `enable_gain`、`wet_mix`、`ramp_samples` を確保し、`set_node_enabled`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1489-L1510)）と `set_node_bypass`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1513-L1534)）は全ノードでこれらを更新する。
  しかし、`fill_compiled_input_node`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L39-L74)）および `process_compiled_node` 内の `GraphNodeKind::Output`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1928-L1941)）、`GraphNodeKind::Splitter`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1999-L2011)）、`GraphNodeKind::Mixer`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L2012-L2024)）は `enable_gain` と `wet_mix` を一切参照せず、`node.enabled` だけで出力を切り替えている。
  そのため、`enabled` 切替時にランプが効かないだけでなく、ノードグループ所属時に `set_node_enabled(false)` が `enable_gain = 1.0` かつ `wet_mix -> 0.0`（実効バイパス）へ変換されても、`node.enabled == false` により無音化され、逆に `bypass == true` は無視される。
- **`reset_compiled_node_state` における `BinauralPannerProcessor` のリセット漏れ**:
  `BinauralPannerProcessor::reset_dsp_state`（[crates/voxid/src/engine/binaural.rs](../../crates/voxid/src/engine/binaural.rs#L236-L247)）は private メソッドとして定義されており、モジュール外から呼び出せない。
  `reset_compiled_node_state`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L2212-L2225)）は `voice_conversion` や各組み込み DSP をリセットする一方、`node.binaural` をリセットしていない。
  その結果、`CompiledStep::Group`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1790-L1809)、[L1847-L1858](../../crates/voxid/src/engine/compiled_graph.rs#L1847-L1858)）がグループバイパス整定後に `process_compiled_node` を呼ばず `reset_compiled_node_state` のみを実行する経路で、`BinauralPannerProcessor` の `delay_ring_l`、`delay_ring_r`、`hrir_history`、`air_lpf_z1`、およびフィルタ状態が消去されない。
- **`AttachedClient` モードにおけるグラフノード `enabled` / `bypass` の IPC 送信漏れ**:
  `GuiEngineBridge::dispatch_command`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4879-L4892)）は `self.runtime` が `None` かつ `self.mode == RuntimeMode::AttachedClient` のとき `IpcRequest::SendCommand` を送信する。
  `set_graph_node_param`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4697)）などは `self.resolve_graph_node_index`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4342-L4351)）経由で添字を取得し `dispatch_command` を呼ぶが、`dispatch_graph_nodes_enabled`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2151-L2173)）と `set_graph_node_bypass`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4641-L4658)）は `self.runtime.as_ref()` を直接参照して添字を解決している。
  そのため、`AttachedClient` モード（`self.runtime == None`）では設定のみが書き換わり、稼働中エンジンへ `SetGraphNodeEnabled` および `SetGraphNodeBypass` が送信されない。
- **`bridge.config` と `AudioEngineRuntime::config` の不整合**:
  `AudioEngineRuntime` は独自の `config: VoxidConfig`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L281-L283)）を保持し、`resolve_recording_tap`（[L808](../../crates/voxid/src/engine/runtime.rs#L808), [L818](../../crates/voxid/src/engine/runtime.rs#L818)）、`load_file_sources`（[L446](../../crates/voxid/src/engine/runtime.rs#L446), [L487](../../crates/voxid/src/engine/runtime.rs#L487)）、および `bgm_*` / `se_*` 制御（[L1017-L1182](../../crates/voxid/src/engine/runtime.rs#L1017-L1182)）で参照している。
  しかし、`GuiEngineBridge` のライブ変更メソッドは `self.config` を更新した後に `rt.config` を同期する手段を持たず、`reload_config`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L569-L611)）を伴わない操作では `rt.config` が古いまま残る。
  逆に、`rt` 側が `config` を更新した際の `bridge.config` への書き戻しも、`bgm_deck` に対する個別代入（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1243), [L3491](../../crates/voxid-gui/src/bridge.rs#L3491), [L3556](../../crates/voxid-gui/src/bridge.rs#L3556), [L3586](../../crates/voxid-gui/src/bridge.rs#L3586)）にとどまっている。

## 実装すること

### 1. `Input`、`Output`、`Splitter`、`Mixer` ノードへのクリックレスランプと `bypass` 意味論の適用

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `fill_compiled_input_node`、および `process_compiled_node` の `GraphNodeKind::Output`、`GraphNodeKind::Splitter`、`GraphNodeKind::Mixer` 分岐に対し、`enable_gain` と `wet_mix` によるクリックレスランプおよび一貫した `bypass` 意味論を適用する。
これら 4 種別のノードにおける `bypass` の意味は次のとおり定義する。

- **`Splitter` と `Mixer`**: 入力信号をそのまま通過または合算するルーティングノードであるため、アクティブ時の出力（`wet`）とバイパス時の出力（`dry`）はともに `scratch[i]` とする。
  `try_output_settled_node` を先頭で呼び出した上で、遷移中は `crossfade_wet_dry(dry, dry, w, g)`（`g = node.enable_gain.next_sample()`、`w = node.wet_mix.next_sample()`）を出力する。
  これにより、非グループ時の無効化では `enable_gain` が 5〜10 ms で `0.0` へランプしてクリックを防ぎ、`bypass` 時およびグループ内の実効バイパス時（`eff_bypass`）には `dry * g` がそのまま通過する。
- **`Input`**: `in_buf` から読み出した未加工ステレオサンプルを `dry` とし、`channel_mode.route_frame`、入力ダッキングゲイン（`input_duck_gains`）、および入力 EQ（`input_eqs`）を適用した結果を `wet` とする。
  グループ所属有無に応じた実効有効状態 `eff_enabled`（グループ所属時は `true`、非所属時は `node.enabled`）が `false` かつ `enable_gain` が `0.0` に整定している場合、または `device_index` と `in_buf` が解決できない場合は、入力処理と `input_eqs` をスキップして `node.output_buffer[..n]` を `[0.0, 0.0]` で埋める。
  それ以外の場合はサンプルごとに `g = node.enable_gain.next_sample()` と `w = node.wet_mix.next_sample()` を進め、`crossfade_wet_dry(dry, wet, w, g)` を `node.output_buffer[i]` へ書き込む。
  この設計により、`enabled` 切替は `enable_gain` で滑らかにフェードし、`bypass` 切替は加工済み入力と生入力の間を滑らかにクロスフェードする。
- **`Output`**: `scratch[i]` を物理または仮想出力バス `outputs[dev_idx]` へ加算するシンクノードであるため、バイパス時は入力信号を出力バスへそのまま送出し（`wet == dry == scratch[i]`）、無効化時は `enable_gain` で出力バスへの加算量を滑らかに `0.0` へ減衰させる。
  `!eff_enabled && node.enable_gain.is_settled() && node.enable_gain.current <= 0.0` のときは `outputs[dev_idx]` への加算をスキップする。
  それ以外の場合はブロック長 `n` に対して `enable_gain.next_sample()` と `wet_mix.next_sample()` を進め、`out_n = n.min(out_buf.len())` の範囲で `crossfade_wet_dry(dry, dry, w, g)` を `out_buf[i]` へ加算し、`node.output_buffer[..n]` は `[0.0, 0.0]` で埋める。

本決定により、[ADR 0133](0133-click-free-dsp-node-enable-and-bypass-crossfade.md) の「実装しないこと」にあった `Input`、`Output`、`Splitter`、`Mixer` の除外規定は、本 ADR によって上書きされる。

### 2. `reset_compiled_node_state` における `BinauralPannerProcessor` の状態リセット

[crates/voxid/src/engine/binaural.rs](../../crates/voxid/src/engine/binaural.rs#L236-L247) の `BinauralPannerProcessor::reset_dsp_state` の可視性を `pub fn reset_dsp_state(&mut self)` に変更する。

その上で、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L2212-L2225) の `reset_compiled_node_state` に以下を追加し、`CompiledStep::Group` の整定後リセット経路からも `BinauralPannerProcessor` の `delay_ring_l`、`delay_ring_r`、`hrir_history`、`air_lpf_z1`、および各 `BiquadState` が確実にゼロクリアされるようにする。

```rust
if let Some(ref mut bin) = node.binaural {
    bin.reset_dsp_state();
}
```

### 3. `AttachedClient` モードにおけるグラフノード制御コマンドの IPC 転送統一

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2151-L2173) の `dispatch_graph_nodes_enabled` および [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4641-L4658) の `set_graph_node_bypass` を変更し、`self.runtime.as_ref()` を直接参照する代わりに既存の `self.resolve_graph_node_index` を呼び出して `node_index` を解決する。

`self.dispatch_command` は既に `self.runtime` の有無に応じてインプロセス送信と `RuntimeMode::AttachedClient` 時の `IpcRequest::SendCommand` 送信を振り分けているため、添字解決を `self.resolve_graph_node_index` へ統一することで、`SetGraphNodeEnabled` と `SetGraphNodeBypass` が他のノード操作（`SetGraphNodeParam`、`SetGraphNodeGainPan`、`SetGraphNodeDelayMs`）と同様に IPC 経由で稼働中エンジンへ配送される。
他のグラフノード関連のライブコマンド経路についても、`self.runtime.as_ref()` を直接条件にして添字解決や `dispatch_command` 呼び出しをスキップしている箇所がないことを統一的に維持する。

### 4. `GuiEngineBridge::config` と `AudioEngineRuntime::config` の双方向同期

[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) の `AudioEngineRuntime` に、グラフ再構築やオーディオコマンド送信を伴わず制御スレッド上の `self.config` のみを更新する `pub fn sync_config(&mut self, config: VoxidConfig)` を追加する。

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) には、インプロセスランタイムが存在する場合に `self.config` のクローンを `rt.sync_config(...)` へ渡すヘルパ `sync_runtime_config(&mut self)` を設ける。
`GuiEngineBridge` で `self.config` を更新するすべてのライブ操作（`set_input_enabled`、`set_input_gain`、`set_input_mute`、`set_input_channel_mode`、`set_bus_enabled`、`set_bus_gain`、`set_bus_mute`、`set_graph_node_enabled`、`set_graph_node_bypass`、`set_graph_node_param`、`set_input_eq`、`set_bus_eq`、`set_master_eq`、`set_ducking_rule_enabled`、`update_ducking_rule`、`switch_profile`、`set_recording_target`、`set_recording_output_dir` 等）は、`self.config` 更新後に `self.sync_runtime_config()` を呼ぶ。
逆に、`GuiEngineBridge` が `rt` 側の状態変化メソッド（`bgm_*`、`se_*`、録音出力先更新など）を呼び出した直後は、該当する `rt.config()` の内容を `self.config` へ同期し、双方向で設定状態が一致した状態を保つ。

## 実装しないこと

- `node_groups` 混在時の `resolve_graph_node_index` および `build_graph_node_index_map` の添字ズレ修正（別 ADR で扱うため本 ADR の対象外とする）。
- ノードグループの `ON`/`OFF` および `BYP` 操作が `SwapCompiledGraph` を発火する問題の修正（別 ADR で扱う）。
- `set_bus_enabled` と `set_graph_node_enabled` 間の物理出力ストリーム制御の統一（別 ADR で扱う）。
- オーディオコールバック内でのヒープメモリ確保やロックを伴う処理の追加。

## 型とデータ構造

[crates/voxid/src/engine/binaural.rs](../../crates/voxid/src/engine/binaural.rs#L236-L247) のメソッド可視性を以下のように変更する。

```rust
pub fn reset_dsp_state(&mut self) {
    // 既存実装と同一
}
```

[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L281-L284) の `AudioEngineRuntime` に以下の同期メソッドを追加する。

```rust
/// Replaces the control-thread snapshot of `config` without rebuilding the audio graph.
pub fn sync_config(&mut self, config: VoxidConfig) {
    self.config = config;
}
```

## 不変条件

- `I1`: `CompiledAudioGraph` 内の `Input`、`Output`、`Splitter`、`Mixer` ノードに対して `set_node_enabled` を切り替えたとき、非グループ所属時は `enable_gain` の `ramp_samples` 長の線形ランプによって出力振幅が遷移し、隣接サンプル間の振幅跳躍（ステップ不連続）が発生しない。
- `I2`: `Input`、`Output`、`Splitter`、`Mixer` ノードに対して `set_node_bypass` を切り替えたとき、`Input` は処理済み入力と未加工入力の間を `wet_mix` で滑らかにクロスフェードし、`Output`、`Splitter`、`Mixer` は無音化せずに入力信号をそのまま出力へ通過させる。
- `I3`: `BinauralPanner` ノードを含む `NodeGroup` が無効化またはバイパスへフェード完了して `reset_compiled_node_state` が呼ばれたとき、`BinauralPannerProcessor` の `delay_ring_l`、`delay_ring_r`、`hrir_history`、`air_lpf_z1`、およびフィルタ状態がすべてゼロクリアされる。
- `I4`: `RuntimeMode::AttachedClient` モードの `GuiEngineBridge` で `set_graph_node_enabled` または `set_graph_node_bypass` を呼び出したとき、`resolve_graph_node_index` が返す対象ノード添字に対して `IpcRequest::SendCommand(EngineCommand::SetGraphNodeEnabled { .. })` または `IpcRequest::SendCommand(EngineCommand::SetGraphNodeBypass { .. })` が IPC サーバへ送信される。
- `I5`: インプロセスモードの `GuiEngineBridge` でライブ操作（入力や出力の有効化、グラフノードの有効化、プロファイル切替など）を実行した直後、`bridge.config()` と `runtime.config()` の値が一致する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 48 kHz で正弦波入力中に `Input`、`Output`、`Splitter`、`Mixer` の `enabled` を `false` へ切り替える | `ramp_samples` にわたって出力振幅が `1.0` から `0.0` へ滑らかに減衰し、隣接サンプル差が有界になる | `I1` |
| `Input` に `channel_mode = LeftOnly` または入力 EQ を設定して `bypass = true` にする | `wet_mix` に従って処理済み入力から未加工ステレオ入力へ滑らかに遷移する | `I2` |
| `Output`、`Splitter`、`Mixer` の `bypass` を `true` にする | 無音化せずに入力信号がそのまま出力へ通過する | `I2` |
| `BinauralPanner` を含むグループを `bypass = true` にして整定させる | `reset_compiled_node_state` により `BinauralPannerProcessor` の内部状態がクリアされ、再有効化時に残響が混入しない | `I3` |
| `AttachedClient` 接続中の `GuiEngineBridge` でノードの `enabled` と `bypass` を切り替える | `SetGraphNodeEnabled` と `SetGraphNodeBypass` が IPC 経由で受信され、エンジン状態が更新される | `I4` |
| インプロセス `GuiEngineBridge` で `set_input_enabled` や `set_graph_node_enabled` を呼ぶ | `bridge.config()` と `runtime.config()` が同一の状態を保持し、`resolve_recording_tap` が最新状態を反映する | `I5` |

## 受けいれ条件

- `A1`: 48 kHz で連続 440 Hz 正弦波を入力した状態で `CompiledAudioGraph` の `Input`、`Output`、`Splitter`、`Mixer` ノードの `enabled` を切り替えたとき、隣接サンプル差が有界で 1 サンプルのステップ不連続が起きないことを自動テストで確認する。
- `A2`: `Input`、`Output`、`Splitter`、`Mixer` ノードで `bypass = true` を設定したとき、`Input` は未加工入力を出力し、`Output`、`Splitter`、`Mixer` は信号を通過させることを自動テストで確認する。
- `A3`: `BinauralPanner` を含む `NodeGroup` をバイパス整定させて `reset_compiled_node_state` を経由した後に無音入力でバイパス解除したとき、過去のディレイおよび HRIR 残存波形が出力されないことを自動テストで確認する。
- `A4`: `RuntimeMode::AttachedClient` で起動した `GuiEngineBridge` に対して `set_graph_node_enabled` と `set_graph_node_bypass` を呼び出したとき、テスト用 IPC サーバに `SetGraphNodeEnabled` と `SetGraphNodeBypass` コマンドが到達することを自動テストで確認する。
- `A5`: インプロセス `GuiEngineBridge` で `set_input_enabled`、`set_bus_enabled`、`set_graph_node_enabled` を実行した直後に `runtime.config()` を参照する操作（`resolve_recording_tap` など）が更新後の `enabled` 状態に従って動作することを自動テストで確認する。

## テスト設計

すべての受けいれ条件は、`cargo test` でスキップなし（`#[ignore]` なし）の自動テストとして実装する。
テスト関数名は `adr0156_a<番号>_i<番号>_<内容>` の形式に従う。

- `adr0156_a1_i1_compiled_routing_nodes_ramp_smoothly_on_enable_toggle`（`crates/voxid/tests/` または `crates/voxid/src/engine/compiled_graph.rs` 内の単体テスト）: `Input`、`Output`、`Splitter`、`Mixer` の各ノードに振幅 `0.5` の 440 Hz 正弦波を入力し、`set_node_enabled` による ON/OFF 切替時に隣接サンプル差が有界かつステップ跳躍が発生しないことを検証する。
- `adr0156_a2_i2_compiled_routing_nodes_bypass_semantics`: `Input`（`LeftOnly` ルーティング有効）は `bypass = true` で生のステレオ入力へクロスフェードし、`Output`、`Splitter`、`Mixer` は `bypass = true` でも信号を通過させることを検証する。
- `adr0156_a3_i3_group_bypass_resets_binaural_dsp_state`: `BinauralPanner` をメンバーに含む `NodeGroup` でインパルスまたは正弦波を処理した後にグループをバイパスして整定させ、無音入力に切り替えてバイパス解除した直後の出力がゼロであることを検証する。
- `adr0156_a4_i4_attached_client_forwards_node_enabled_and_bypass_via_ipc`（`crates/voxid-gui/tests/`）: モックまたはローカル UDS IPC サーバへ接続した `RuntimeMode::AttachedClient` の `GuiEngineBridge` で `set_graph_node_enabled` と `set_graph_node_bypass` を呼び出し、サーバ側で `SetGraphNodeEnabled` と `SetGraphNodeBypass` を受信することを検証する。
- `adr0156_a5_i5_bridge_and_runtime_config_stay_synchronized`（`crates/voxid-gui/tests/`）: インプロセス `GuiEngineBridge` で入力と出力バスの `enabled` を無効化および再有効化し、`runtime.config()` と `resolve_recording_tap` の判定が即座に追従することを検証する。

## トレードオフ

`Input`、`Output`、`Splitter`、`Mixer` の 4 種別にも `SmoothedParam` と `crossfade_wet_dry` を適用することで、全サンプルで定数回の乗加算が追加される。
しかし、これら 4 種別でも非有効かつ整定済みの状態（`!eff_enabled && enable_gain.is_settled() && enable_gain.current <= 0.0`）では早期リターン経路を通るため、無効ノードに対する定常負荷は増加しない。
また、`Input` の `bypass` を未加工入力へのクロスフェードと定義したことで、将来 `Input` ノードにゲインや位相反転を追加した場合もバイパス意味論が一貫する。

`GuiEngineBridge` と `AudioEngineRuntime` の `config` 同期は、構造変更時の `reload_config` ではなく制御スレッド上の `VoxidConfig` クローン代入で行う。
クローンコストはミリ秒未満であり UI 操作時にのみ発生するため、オーディオスレッドのリアルタイム性には一切影響しない。

## 参考文献

- [ADR 0133: DSP ノード、ダッキング、およびハウリング保護のクリックレスクロスフェードとライブ更新](0133-click-free-dsp-node-enable-and-bypass-crossfade.md)
- [コードベース全体監査およびグラフ `node_index` ズレによる出力無音・急変バグ調査](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md)
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)
- [crates/voxid/src/engine/binaural.rs](../../crates/voxid/src/engine/binaural.rs)
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
