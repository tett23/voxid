# ADR 0109: 左サイドバーとノードエディタの入出力デバイス ON/OFF 状態の双方向同期

Status: superseded [{"part":"Reducer と Reconciler での双方向同期および未変更エンドポイントの既存不整合許容","by":["docs/adr/0158-declarative-state-reconciler-architecture.md"],"kind":"supplement"}]

## 文脈

voxid の GUI では、入力および出力デバイスの有効化状態（`enabled`）を左サイドバーとノードエディタの双方から切り替えられる。
左サイドバーの `Devices` タブにはチャンネル行のトグルボタンと右クリックメニューがあり、ノードエディタには `Input` ノードおよび `Output` ノードのヘッダボタン、右クリックメニュー、インラインパラメータパネル、およびインスペクタがある。
さらに、中央ペインの 2D 波形表示は `WaveformScope::EnabledOnly` モードにおいて、有効なチャンネルとグループのみを表示する（[ADR 0100](0100-enabled-only-waveform-excludes-muted-group.md)）。

しかし、現在の実装では左サイドバーとノードエディタの間で `enabled` 状態が同期していない。
左サイドバーでチャンネルを OFF にしてもノードエディタ上の `Input` ノードや `Output` ノードは `ON` のまま残り、逆にノードエディタで `Input` ノードや `Output` ノードを OFF にしても左サイドバーの表示と `Enabled Only` 波形表示が追従しない。

そのため本 ADR では、左サイドバー、ノードエディタ、Undo/Redo、およびオーディオエンジン間で入出力デバイスの `enabled` 状態を即座に双方向同期する設計を定める。
あわせて、この操作を [ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) の波形非停止原則に準拠した非構造ライブ操作として扱うことを規定する。

## 調査した事項

`main` ブランチ（コミット `dec6562`）の実装を確認し、以下の事実を把握した。

### 1. 左サイドバーからの ON/OFF 更新経路

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L7088-L7094) のチャンネル行トグルボタン（`ch-en-{cid.0}`）および同ファイル（7429〜7448 行目）のコンテキストメニュー項目（`ctx-ch-enable` および `ctx-ch-mute`）は、`VoxidApp::apply_channel_enabled`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4104-L4113)）を呼び出す。
`apply_channel_enabled` は `self.state.set_channel_enabled(cid, enabled)` で `VoxidShellState` を更新したのち、`cid.0 >= OUTPUT_CHANNEL_ID_OFFSET` の場合は `bridge.set_bus_enabled(cid, enabled)` を、それ以外の場合は `bridge.set_input_enabled(cid, enabled)` を呼び出す。

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1739-L1753) の `GuiEngineBridge::set_input_enabled` は `self.config.inputs[idx].enabled` を書き換え、`self.mark_dirty()` と `EngineCommand::SetInputEnabled { id: InputId(id.0), enabled }` の送信だけを行う。
このとき、`self.config.graph` 内の `GraphNodeKind::Input` ノードの `enabled` は更新されず、`EngineCommand::SetGraphNodeEnabled` も送信されない。

同様に、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1941-L1955) の `GuiEngineBridge::set_bus_enabled` は `self.config.outputs[bus_idx].enabled` を書き換え、`self.mark_dirty()` と `EngineCommand::SetBusMute { id: EngineBusId(bus_idx), muted: !enabled || dev.mute }` の送信だけを行う。
このとき、`self.config.graph` 内の `GraphNodeKind::Output` ノードの `enabled` は更新されず、`EngineCommand::SetGraphNodeEnabled` も送信されない。

### 2. ノードエディタからの ON/OFF 更新経路

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1040-L1052) のノードヘッダートグル、同ファイル（2759〜2773 行目）のコンテキストメニュー項目（`ctx-node-enable`）、同ファイル（2944〜2951 行目）のインラインパネルトグル（`inline-node-en`）、および同ファイル（3041〜3048 行目）のインスペクタトグル（`node-en`）は、単一ノードの操作時に `VoxidApp::set_graph_node_enabled_with_undo`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L3803-L3821)）を呼び出す。
`set_graph_node_enabled_with_undo` は `bridge.set_graph_node_enabled(node_id, enabled)` を呼び出し、成功時に `push_graph_undo` を実行するが、`bridge.sync_into_shell_state` と `self.state.set_channel_enabled` のいずれも呼び出さない。

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3729-L3749) の `GuiEngineBridge::set_graph_node_enabled` は `edit::set_graph_node_enabled(&self.config, node_id, enabled)` の結果で `self.config` を更新し、`self.mark_dirty()` と対象 1 ノードへの `EngineCommand::SetGraphNodeEnabled` 送信だけを行う。
[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L1268-L1274) の `edit::set_graph_node_enabled` は `update_graph_node`（1297〜1314 行目）で指定された `node_id` 1 つだけの `n.enabled` を書き換え、`GraphNodeKind::Input` または `GraphNodeKind::Output` であっても `config.inputs`、`config.outputs`、および同じ `device_id` を持つ他のエンドポイントノードを更新しない。

### 3. Undo/Redo、波形表示、およびオーディオエンジン

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L3745-L3801) の `VoxidApp::undo_graph` および `VoxidApp::redo_graph` は `bridge.set_graph`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3220-L3224)）を呼び出す。
しかし、`bridge.set_graph` も `undo_graph` と `redo_graph` も、グラフから `config.inputs` と `config.outputs` への `enabled` 反映と `bridge.sync_into_shell_state` の呼び出しを行わない。

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1435-L1593) の `GuiEngineBridge::sync_into_shell_state` は `self.config.inputs[idx].enabled`（1522 行目）と `self.config.outputs[idx].enabled`（1559 行目）から `ChannelMixerState::enabled` を構築する。
そして、[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L926) の `WaveformScope::EnabledOnly` は `ChannelMixerState::enabled` を参照して表示対象チャンネルを判定する。

オーディオエンジン側では、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L46) の `fill_compiled_input_node` と同ファイル（1690 行目）の `GraphNodeKind::Output` 処理が、いずれも `node.enabled` が `true` のときだけ音声を取り込み、または出力する。
また、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1156-L1166) は `EngineCommand::SetInputEnabled` を、同ファイル（1235〜1242 行目）は `EngineCommand::SetBusMute` を、同ファイル（1368〜1375 行目）は `EngineCommand::SetGraphNodeEnabled` をそれぞれロックフリーで処理する。

## 実装すること

### 1. 左サイドバーからノードエディタへの同期

`GuiEngineBridge::set_input_enabled` は `self.config.inputs[idx].enabled` を更新したのち、`self.config.graph` が `Some(graph)` であれば、`kind == GraphNodeKind::Input` かつ `device_id.as_deref() == Some(device_id)` に一致するすべてのノードについて `node.enabled = enabled` を設定する。
同様に `GuiEngineBridge::set_bus_enabled` は `self.config.outputs[bus_idx].enabled` を更新したのち、`self.config.graph` が `Some(graph)` であれば、`kind == GraphNodeKind::Output` かつ `device_id.as_deref() == Some(device_id)` に一致するすべてのノードについて `node.enabled = enabled` を設定する。

どちらのメソッドも、更新した各ノードの ID について `runtime.graph_node_index(&node.id)` が取得できれば `EngineCommand::SetGraphNodeEnabled { node_index, enabled }` を送信する。
これにより、従来の `SetInputEnabled` または `SetBusMute` の送信とあわせて、ノードエディタの `ON/OFF` 表示とコンパイル済みグラフのノード状態を即座に同期する。
なお、`self.config.graph` が `None` の場合は、従来どおり `config.inputs` または `config.outputs` の更新と既存の `EngineCommand` 送信だけを行う。

### 2. ノードエディタから左サイドバーと波形表示への同期

`edit::set_graph_node_enabled` は、対象ノードが `GraphNodeKind::Input` であり `device_id: Some(dev_id)` を持つ場合、`graph.nodes` 内の同じ `kind` と同じ `device_id` を持つすべてのノードの `enabled` を同じ値へ更新し、あわせて `next.inputs` の該当 `dev_id` の `enabled` を同じ値へ更新する。
対象ノードが `GraphNodeKind::Output` であり `device_id: Some(dev_id)` を持つ場合も同様に、`graph.nodes` 内の同じ `kind` と同じ `device_id` を持つすべてのノードの `enabled` と `next.outputs` の該当 `dev_id` の `enabled` を同じ値へ更新する。

`GuiEngineBridge::set_graph_node_enabled` は `edit::set_graph_node_enabled` の適用後、更新対象となったすべてのノード ID に対して `runtime.graph_node_index` が存在すれば `EngineCommand::SetGraphNodeEnabled` を送信する。
さらに、対象ノードが `GraphNodeKind::Input` または `GraphNodeKind::Output` で `device_id` を持つ場合は、それぞれ対応するデバイス配列インデックスを解決したうえで `EngineCommand::SetInputEnabled { id: InputId(idx), enabled }` または `EngineCommand::SetBusMute { id: EngineBusId(bus_idx), muted: !enabled || dev.mute }` も送信する。

`VoxidApp::set_graph_node_enabled_with_undo` は `bridge.set_graph_node_enabled` が成功したあと、`bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled)` を呼び出す。
これにより、左サイドバーのチャンネル行の `ON/OFF` 表示と `WaveformScope::EnabledOnly` による波形表示を即座に同期する。

### 3. Undo/Redo での同期

`GuiEngineBridge::set_graph` は渡された `AudioGraphConfig` を `next.graph` へ設定する際、グラフ内の `GraphNodeKind::Input` ノードおよび `GraphNodeKind::Output` ノードの `device_id` と `enabled` を参照し、対応する `next.inputs[i].enabled` と `next.outputs[j].enabled` をグラフ上の状態へ揃える。
同一 `device_id` を持つ複数の `Input` ノードまたは `Output` ノードはすべて同じ `enabled` に揃えられるため、最初に一致したノードの `enabled` を採用する。

`VoxidApp::undo_graph` および `VoxidApp::redo_graph` は `bridge.set_graph` が成功したあと、`bridge.sync_into_shell_state(&mut self.state, &mut self.output_monitor_enabled)` を呼び出す。
これにより、Undo または Redo で `Input` ノードや `Output` ノードの `enabled` が以前の状態へ戻った際も、左サイドバーと `Enabled Only` 波形表示が即座に整合する。

### 4. 非構造ライブ操作の維持

`set_input_enabled`、`set_bus_enabled`、および `set_graph_node_enabled` のいずれも `apply_structural_config` を呼び出さず、`mark_dirty()` による 5 秒末尾デバウンス保存とロックフリーの `EngineCommand` 送信のみで完結させる。
これにより、[ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) に従って `AudioIoDriver` の停止や 33 ms 波形描画ループの停止を起こさない。

## 実装しないこと

- 左サイドバーからの `apply_channel_enabled` 操作を `graph_undo_stack` へ積むこと（チャンネル行の ON/OFF トグルは従来どおりグラフの Undo 履歴には積まない）。
- グラフノードの `bypass` 状態と左サイドバー入力チャンネルの `conversion_bypass` 状態の同期。
- チャンネルグループ（`GroupKind::Input` と `GroupKind::Output`）およびノードエディタのノードグループ（`node_groups`）の `enabled` 同期仕様の変更。
- `EngineCommand::SetBusMute` によるオーディオエンジン内部のミュート解除時ゲイン復元仕様の変更。

## 型とデータ構造

本 ADR では新しい永続設定フィールド、UI 状態フィールド、および `EngineCommand` バリアントを追加しない。
既存の `VoxidConfig::inputs`、`VoxidConfig::outputs`、`GraphNodeConfig`（`kind: GraphNodeKind`、`device_id: Option<String>`、`enabled: bool`）、および `EngineCommand`（`SetInputEnabled`、`SetBusMute`、`SetGraphNodeEnabled`）を用いて双方向同期を実現する。

## 不変条件

- `I1`: `set_input_enabled` または `set_bus_enabled` でデバイス `D` の `enabled` を値 `E` へ変更したとき、`config.inputs`（または `config.outputs`）の `D` の `enabled` と、`config.graph` 内の `device_id == Some(D)` を持つすべての対応エンドポイントノード（`GraphNodeKind::Input` または `GraphNodeKind::Output`）の `enabled` がともに `E` になる。
- `I2`: `set_graph_node_enabled` で `device_id == Some(D)` を持つ `GraphNodeKind::Input`（または `GraphNodeKind::Output`）ノードの `enabled` を値 `E` へ変更したとき、`config.inputs`（または `config.outputs`）の `D` の `enabled` と、`config.graph` 内の同じ `kind` および同じ `device_id == Some(D)` を持つすべてのノードの `enabled` がともに `E` になり、`sync_into_shell_state` 後の `VoxidShellState` 上の該当チャンネルの `enabled` も `E` になる。
- `I3`: `set_graph_node_enabled_with_undo` で `Input` ノードまたは `Output` ノードの `enabled` を変更したあとに `undo_graph` と `redo_graph` を実行したとき、各ステップ後の `config.inputs`（または `config.outputs`）、`config.graph` 上の該当エンドポイントノード、および `VoxidShellState` 上の該当チャンネルの `enabled` がすべて同じ値で一致する。
- `I4`: `set_input_enabled`、`set_bus_enabled`、および `set_graph_node_enabled` の実行中に `apply_structural_config` が呼ばれず、`AudioIoDriver` の停止および再起動が発生しない。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `config.graph` が `None` の状態で `set_input_enabled` または `set_bus_enabled` を呼ぶ | `config.inputs` または `config.outputs` の `enabled` のみ更新され、エラーにならない | I1, I4 |
| 同一 `device_id` を持つ `Input` ノードが 1 つある状態で左サイドバーから OFF にする | `config.inputs` の該当要素と `Input` ノードの両方が `enabled = false` になる | I1, I4 |
| 同一 `device_id` を持つ `Input` ノードが 2 つある状態で片方のノードを OFF にする | 2 つの `Input` ノード、対応する `config.inputs` 要素、および `VoxidShellState` チャンネルのすべてが `enabled = false` になる | I2, I4 |
| `Output` ノードをノードエディタで OFF にしてから `undo_graph`、続けて `redo_graph` を呼ぶ | `undo_graph` 後はすべて `true` に戻り、`redo_graph` 後はすべて `false` になる | I3 |
| `device_id` が `None` の中間ノード（例: `GainPan`）で `set_graph_node_enabled` を呼ぶ | 対象ノードの `enabled` のみ更新され、`config.inputs` と `config.outputs` は変化しない | I2, I4 |

## 受けいれ条件

- `A1`: 左サイドバーの `Devices` タブ（トグルボタンおよび右クリックメニュー）で入力または出力チャンネルを ON/OFF すると、ノードエディタ上の対応する `Input` ノードまたは `Output` ノードの ON/OFF 表示が即座に同じ状態へ切り替わる。
- `A2`: ノードエディタ（ノードカード、右クリックメニュー、インラインパラメータパネル、およびインスペクタ）で `Input` ノードまたは `Output` ノードを ON/OFF すると、左サイドバーの対応チャンネルの ON/OFF 表示と `Enabled Only` モードの波形表示が即座に同じ状態へ切り替わる。
- `A3`: 同一 `device_id` を持つ `Input` ノードが複数存在する場合でも、すべての同一デバイスノードと左サイドバーの状態が一致する。
- `A4`: ノードエディタで `Input` ノードまたは `Output` ノードを ON/OFF したあとに Undo（`undo_graph`）および Redo（`redo_graph`）を実行すると、ノードエディタ、左サイドバー、および `Enabled Only` 波形表示のすべてが整合した状態へ戻る。
- `A5`: これらの操作は非構造ライブ操作として動作し、操作の前後で音声処理と波形描画が途切れない。

## テスト設計

- `crates/voxid/src/edit.rs`（単体テスト）:
  - `adr0109_i2_edit_set_graph_node_enabled_syncs_device_and_duplicate_endpoints`: 同一 `device_id` を 2 つ持つ `Input` ノードと `Output` ノードそれぞれで `edit::set_graph_node_enabled` を呼び、対応する `config.inputs` と `config.outputs` の `enabled` および同一 `device_id` の全ノードの `enabled` が揃うこと、さらに中間ノード（`GainPan`）ではデバイス側が変化しないことを確かめる（`I2`）。
- `crates/voxid-gui/tests/adr0109_sync_device_enabled.rs`（結合テスト）:
  - `adr0109_i1_i4_a1_a5_sidebar_toggle_syncs_node_editor_live`: `apply_channel_enabled` で入力および出力チャンネルを OFF と ON へ切り替えたとき、`bridge.config().graph` 内の対応する `Input` ノードと `Output` ノードの `enabled` が更新されること、`bridge.has_pending_save()` が `true` であり構造再構築が走らないことを確かめる（`I1`, `I4`, `A1`, `A5`）。
  - `adr0109_i2_a2_a3_node_toggle_syncs_sidebar_and_enabled_only_waveform`: `set_graph_node_enabled_with_undo` で `Input` ノード（同一 `device_id` が 2 つある構成）と `Output` ノードを OFF と ON へ切り替えたとき、`VoxidShellState` 上の該当チャンネルの `enabled`、同一 `device_id` の全ノード、および `WaveformScope::EnabledOnly` で可視となるチャンネル一覧が即座に同期することを確かめる（`I2`, `A2`, `A3`）。
  - `adr0109_i3_a4_undo_redo_syncs_sidebar_and_waveform`: `set_graph_node_enabled_with_undo` の後に `undo_graph` と `redo_graph` を実行し、`config.inputs` と `config.outputs`、`config.graph` 上のノード、および `VoxidShellState` 上のチャンネルの `enabled` がすべて一致した状態で元に戻り、再適用されることを確かめる（`I3`, `A4`）。

## トレードオフ

`set_graph_node_enabled_with_undo`、および `undo_graph` と `redo_graph` で `bridge.sync_into_shell_state` を呼び出す方式は、`VoxidShellState` の `channels` と `groups` を `self.config` から再構築するため、単一チャンネルの `enabled` だけを書き換える方式より処理量が増える。
しかし、`sync_into_shell_state` は選択状態と波形履歴（`histories`）を保持したまま `VoxidConfig` と完全に一致させる既存関数であり、入力と出力の整合漏れや Undo/Redo 時の不整合を防げる。

また、同一 `device_id` の複数 `Input` ノードがすべて同じ `enabled` を持つ仕様としたため、ノードごとに独立した有効化状態を持たせることはできない。
一方で、左サイドバーのデバイス行と 1 対 1 に対応させることで、デバイスが ON か OFF かの利用者の認識を一貫させられる。

## 参考文献

- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0100: Enabled Only 波形表示からミュートされたグループに属するチャンネルを除外する](0100-enabled-only-waveform-excludes-muted-group.md)
