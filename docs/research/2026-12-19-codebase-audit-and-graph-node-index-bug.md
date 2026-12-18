# コードベース全体監査およびグラフ `node_index` ズレによる出力無音・急変バグ調査

- 調査日: 2026-12-19
- 読んだコミット: `11c9493f0d0c2a9afbe4aab0f62af643f0ff8ad9` (`main`)
- 調査範囲: リポジトリ全体（音声エンジン、グラフ実行、GUI / Bridge、HAL ドライバ、ADR・予算適合性、セキュリティ）
- 使用モデル: `tier1`
- 指定した推論の強さ: 指定なし
- `tier1` 報告の推論の強さ: `0.50`（バグ調査担当 `2128b7e2`、コードベース監査担当 `19caf3d8`）
- 監査前後の作業ツリー変化: ソースコード・ADR・追跡対象ファイルへの `tier1` による変更なし（起動中の `voxid-gui` によるローカル `config.toml` のみ更新あり）

## 概要

- **問い**:
  1. `Virtual Out 2` には音声と波形が出ているのに `FOSTEX USB AUDIO HP-A4` だけ `-60.0 dBTP | -120.0 LUFS`（無音）となり、無関係な `BGM-SE` グループの `ON`/`OFF` を操作すると急に音が大きくなり `FOSTEX` に波形が出始める原因は何か。
  2. リポジトリ全体のコードベース（設計バグ、ADR・予算適合性、セキュリティ）に同様の構造的リスクや逸脱はないか。
- **結論**:
  - 主因は、`node_groups` を含むグラフで `AudioGraphConfig::validate_and_sort` が返すトポロジカル順 `sorted` から `CompiledAudioGraph::compile` はグループをスキップして `nodes` を詰める一方、`build_graph_node_index_map` と `resolve_graph_node_index` がグループを除外せず `sorted` の添字をそのまま使っているため、`node_index` が `+N` 個ズレていたことである。さらに、ノードエディタのグループ `ON`/`OFF`・`BYP` が軽量な `SetNodeGroupEnabled` / `SetNodeGroupBypass` ではなく全グラフ再コンパイル＋`SwapCompiledGraph` を発火していた。
  - コードベース全体監査では、設計バグ（高 3・中 5・低 2）、ADR・予算適合性（中 3・低 1、4 予算と `adr-guard` はすべて PASS）、セキュリティ（高 3・中 3・低 1）を検出した。

---

## 第 1 部: `FOSTEX` 無音および `BGM-SE` ON/OFF 急変バグ調査（`tier1` 指摘原文）

### 1. 特定した根本原因（`file:line`）

#### 原因 A（主因・致命的）: `node_groups` 混在による `node_index` ズレ（+N オフセット）
- `AudioGraphConfig::validate_and_sort`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L571-L658)）は `node_map` と `group_map` を同一の `sorted: Vec<String>` にトポロジカルソートして返す。
- しかし `CompiledAudioGraph::compile`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1135-L1208)）は `sorted_ids` から `node_groups` をスキップ（`else { continue; }`）し、`nodes: Vec<CompiledNode>` に実ノードだけを詰める。
- 一方、`build_graph_node_index_map`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L941-L953)）と `resolve_graph_node_index`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4342-L4351)）は **`node_groups` を除外せず `sorted` の添字をそのまま `node_index` として登録・解決**している。
- 結果、`node_groups` が 1 件以上あるグラフでは、トポロジカル順でグループより後ろの全ノードに対し `SetGraphNodeEnabled` / `SetGraphNodeBypass` / `SetGraphNodeGainPan` / `SetGraphNodeDelayMs` / `SetGraphNodeParam` が **誤ったノード（または範囲外）** を書き換える。
- 実設定 `config.toml`（`grp-1` が `sorted[5]`、`grp-2` が `sorted[7]`）でのズレ:
  - `node-lim-3`: `sorted[11]` → `cg.nodes[11]`（`node-split-1`）を誤操作（実体は `cg.nodes[9]`）
  - `node-split-1`: `sorted[13]` → `cg.nodes[13]`（`node-vp-1`）を誤操作（実体は `cg.nodes[11]`）
  - `out-out-2`（FOSTEX）: `sorted[16]` → **`cg.nodes[16]`（`out-out-4` Virtual Out 2）** を誤操作（実体は `cg.nodes[14]`）
  - `out-out-3`（Virtual Out 1）: `sorted[17]` → `cg.nodes[17]`（`out-out-5` AirPods Pro）を誤操作（実体は `cg.nodes[15]`）
  - `out-out-4`（Virtual Out 2）: `sorted[18]` → `cg.nodes.len() == 18` 範囲外で無視（実体は `cg.nodes[16]`）
  - `out-out-5`（AirPods Pro）: `sorted[19]` → 範囲外で無視（実体は `cg.nodes[17]`）

#### 原因 B: ノードエディタのグループ ON/OFF が全グラフ再コンパイル＋`SwapCompiledGraph` を発火
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1915-L1916) → `set_node_group_enabled_with_undo`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2715-L2724)）は既存の軽量コマンド `EngineCommand::SetNodeGroupEnabled`（[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L210), [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1466-L1473)）を使わず、`apply_graph_mutation_with_undo` → `bridge.set_graph`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4014-L4034)）を呼ぶ。
- 出力デバイス設定が変わらない場合 `can_swap_compiled_graph_in_place`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4746-L4766)）が `true` となり、`rt.reload_config`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L582-L596)）が `CompiledAudioGraph::compile(&norm, ...)` を再生成して `EngineCommand::SwapCompiledGraph` を送信する。

#### 原因 C（副因）: サイドバー `set_bus_enabled` の OS 出力ストリーム未起動
- `bridge.set_graph_node_enabled`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4623-L4626)）は `driver.set_output_enabled(idx, enabled)` を呼ぶが、サイドバー経路の `bridge.set_bus_enabled`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2459-L2481)）はこれを呼ばない。
- `out-2`（FOSTEX）が `enabled = false` で起動した状態（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1471-L1473) で `keep_extra_outputs[0] = None`）からサイドバーで ON にしても `MacOsOutputStream` が開かない（ただし `metering_tap` 自体は [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L952-L958) なので無波形化の直接原因は原因 A）。

#### 原因 D（副因）: `compiled_graph` 経路における入力 DCA グループゲイン未適用と `ApplySnapshot` の取りこぼし
- `AudioGraph::process_block` の `compiled_graph` 経路（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L859-L911)）は `group_gain_target`（863-866）を `monitor` の AFL/group solo（906-909）にしか使わず、`input.compiled_scratch`（897-901）に乗算していない（レガシー経路 1083-1084 や出力バス 937-946 とは不整合）。そのためサイドバーの DCA グループ `BGM-SE`（`grp-2`）を OFF にしてもメンバー入力の `compiled_scratch` は無音化しない。
- `EngineCommand::ApplySnapshot`（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1368-L1410)）は `bus.master_gain_linear` と `self.groups` を更新しない（1398-1409）。

### 2. 症状の因果関係（ステップバイステップ）

```mermaid
flowchart TD
    G["node_groups を含むグラフ"] --> Sort["validate_and_sort: node + group を同一 sorted に格納"]
    Sort --> Compile["CompiledAudioGraph::compile: group をスキップして nodes に格納"]
    Sort --> Map["build_graph_node_index_map / resolve_graph_node_index: group を除外せず添字を付与"]
    Map --> Mis["out-out-2 (FOSTEX) の ON 操作が cg.nodes[16] (Virtual Out 2) を更新"]
    Mis --> MuteFostex["実体の cg.nodes[14] (FOSTEX) は enabled=false のまま無音 (-60 dBTP)"]
    BgmToggle["BGM-SE グループ ON/OFF"] --> Swap["set_graph -> SwapCompiledGraph 発火"]
    Swap --> Recompile["config.toml から全ノード再構築 -> cg.nodes[14] が enabled=true に復帰し音量が急変"]
```

---

## 第 2 部: コードベース全体監査（`tier1` 指摘原文）

### 1. 設計バグ（音声エンジン・グラフ・ON/OFF・ライブ更新・GUI/Bridge）

#### [設計バグ][高] `AudioGraph::process_block` の `compiled_graph` 経路における DCA グループゲイン無視とステップ変化
- **根拠**: [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L863-L946)
- **問題**: `compiled_graph` 使用時、入力ループは `group_gain_target`（863-866）を取得するものの、`compiled_scratch` へ書き込む `post_l` / `post_r`（897-901）には乗算せず、AFL モニタ合算（907-908）のみに適用している。さらに `group.gain.next_sample()`（930-934）が出力バス合算ループ（935-951）より前にブロック全サンプル分進められ、940 行目は確定後の `gr.gain.current` のみを参照するため、`SetGroupEnabled` / `SetGroupMute` / `SetGroupGainDb` による DCA グループゲインはオーディオ出力に反映されず、Out グループ側もサンプル単位のスムージングではなくブロック末尾値へのステップ変化になる。

#### [設計バグ][高] GUI のノードグループ `ON`/`OFF`・`BYP` 切替が `SwapCompiledGraph` を起動し全出力無音ディップと全ノード状態リセットを起こす
- **根拠**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2715-L2735), [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L210-L214), [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1411-L1482), [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1537-L1564), [ADR 0088](../adr/0088-design-principle-uninterrupted-waveform-continuity.md), [ADR 0134](../adr/0134-startup-master-and-bus-fade-in-ramp.md)
- **問題**: `EngineCommand::SetNodeGroupEnabled` / `SetNodeGroupBypass` と `CompiledAudioGraph::set_node_group_enabled` / `set_node_group_bypass` がエンジン側には実装されているにもかかわらず、GUI（`set_node_group_enabled_with_undo` / `set_node_group_bypass_with_undo`）はこれらを呼ばず `apply_graph_mutation_with_undo` -> `bridge.set_graph` -> `apply_structural_config` -> `SwapCompiledGraph` を実行する（`crates/voxid-gui/` 内に `SetNodeGroupEnabled` / `SetNodeGroupBypass` の送信箇所なし）。`SwapCompiledGraph`（graph.rs:1417）は `graph_swap_fade` を `0.0` にリセットしてランプするため、グループ 1 個の `ON`/`OFF` で無関係な全出力・モニタが瞬間無音化＋再フェードインし、グラフ内全ノード（`VoiceConversion` / `BinauralPanner` / `Delay` / ダッカー等）の DSP 状態も再構築される。

#### [設計バグ][高] `EngineCommand::ApplySnapshot` / `ClearDuckingRules` におけるライブ状態更新漏れ
- **根拠**: [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1296-L1539), [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L591-L595)
- **問題**:
  1. `ApplySnapshot`（1368-1409）は `self.inputs` と `self.buses` の一部フィールドのみ更新し、`self.groups`・`self.inputs[..].sends`・`group_idx` を更新しない。また 1400-1407 で `bus.master_gain` のみ更新して `bus.master_gain_linear` を更新しないため、後続の `SetBusMute { muted: false }`（1296）で旧スナップショット以前の `master_gain_linear` へ戻る。
  2. `ClearDuckingRules`（1537-1539）は `self.ducking_rules.clear()` のみ実行し、`self.compiled_graph` 側のダッキングルールを消去しない（runtime.rs:591-595 は `SwapCompiledGraph` と組み合わせて利用しているが、単体コマンドとしては不整合）。

#### [設計バグ][中] `GuiEngineBridge` における `self.config` と `AudioEngineRuntime::config` の不整合
- **根拠**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2175-L5142), [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L808-L1041)
- **問題**: `GuiEngineBridge` のライブ操作（`set_input_enabled`・`set_bus_enabled`・`set_graph_node_enabled`・`switch_profile` 等）は `bridge.config` のみを更新し、`self.runtime` 内の `AudioEngineRuntime::config` を更新しない。一方、`AudioEngineRuntime::resolve_recording_tap`（808, 818）・`bgm_*` / `se_*`（1016-1041）・`save_edited_foley_audio` 内の `rt.load_file_sources`（bridge.rs:5142）は `rt.config` を参照するため、ライブ変更後の録音・ファイル再生設定に古い状態が残る。

#### [設計バグ][中] `AttachedClient` モードで `set_graph_node_enabled` / `set_graph_node_bypass` が IPC 送信されない
- **根拠**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2151-L2173), [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4569-L4656)
- **問題**: `dispatch_graph_nodes_enabled`（2151-2173）および `set_graph_node_bypass`（4650-4656）が `self.runtime.as_ref()` の有無を条件にコマンド配送を行っているため、`RuntimeMode::AttachedClient`（`self.runtime == None`）では設定だけ変わり、稼働中エンジンへ `SetGraphNodeEnabled` / `SetGraphNodeBypass` の IPC が送られない。

#### [設計バグ][中] `set_bus_enabled` と `set_graph_node_enabled` 間の物理出力ストリーム制御不整合
- **根拠**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2459-L2481), [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4624-L4626), [ADR 0109](../adr/0109-sync-device-enabled-between-sidebar-and-node-editor.md), [ADR 0140](../adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)
- **問題**: `set_graph_node_enabled`（4624-4626）は `driver.set_output_enabled(idx, enabled)` を呼ぶが、サイドバー等から呼ばれる `set_bus_enabled`（2459-2481）は呼ばないため、macOS の追加物理出力バスにおける有効/無効切替時のドライバ挙動が操作経路により食い違う。

#### [設計バグ][中] `CompiledNode` 一部ノードの無ランプ切断および `BinauralPanner` 状態リセット漏れ
- **根拠**: [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L47-L2225), [crates/voxid/src/engine/binaural.rs](../../crates/voxid/src/engine/binaural.rs#L236-L247), [ADR 0133](../adr/0133-click-free-dsp-node-enable-and-bypass-crossfade.md)
- **問題**:
  1. `Input`（47）・`Output`（1930）・`Splitter`（2001）・`Mixer`（2014）は `enable_gain` / `wet_mix` のランプを参照せず `node.enabled` で即時に無音化・切断するため、`set_node_enabled` でランプを設定してもクリックノイズ抑止が効かない（また `Splitter`/`Mixer` は `bypass` を無視する）。
  2. `reset_compiled_node_state`（2212-2225）が `node.binaural` をリセット対象に含めておらず、`BinauralPannerProcessor::reset_dsp_state`（binaural.rs:236-247）は private のため `BinauralPannerProcessor::process_block` 内からしか呼ばれない。その結果、`CompiledStep::Group` でグループ全体のバイパス/無効化ランプ完了後に `process_compiled_node` をスキップして `reset_compiled_node_state` のみを呼ぶ経路（1793-1809, 1847-1859）において、`BinauralPanner` のディレイリング・HRIR・Biquad 状態がリセットされない（[ADR 0133](../adr/0133-click-free-dsp-node-enable-and-bypass-crossfade.md) のグループ/バイパス時状態クリア設計からの逸脱）。

#### [設計バグ][中] 32 チャンネル固定上限と I/O ドライバの無効チャンネル・エラー処理不備
- **根拠**: [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L851), [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L21), [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L107-L1246)
- **問題**:
  1. `AudioGraph::process_block`（graph.rs:851）が `self.inputs.len().min(32)` で打ち切り、`capture.rs:21`（`MAX_CAPTURE_SLOTS = 32`）や `io.rs:107`（`MAX_IO_SLOTS = 32`）と合わせて 32 番目以降の入力がサイレントに無視される。
  2. `VirtualShmIo`（io.rs:280-291, 316-333）は `inp.enabled == false` でも SHM スロットを読み続け、かつ 323 行目でオーディオコールバック経路（`pump_inputs`）から `pool.producer(route.bus_idx)` を遅延呼び出ししている。
  3. `set_output_enabled`（1236-1246）は `MacOsOutputStream::open` のエラーを無視し `extra_output_rings[bus_idx]` をリセットせず再開する。`set_input_enabled`（1164-1193）は旧 ASRC・立ち上がりフェード状態を持つ `CaptureProducer` を再接続で使い回し、`FullDuplexCallback` で入力を無効化してもストリーム停止・クロックプラン再構成を行わない。

#### [設計バグ][低] サイドチェインダッキングの検出信号位置のレガシー経路との非対称性
- **根拠**: [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L918-L981), [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1747-L1753)
- **問題**: `compiled_graph` 経路は `active_gain`・`fader_gain`・`pan` 適用後の `compiled_scratch` をダッキング検出に渡し、レガシー経路は加工前 `inputs` を渡す。

#### [設計バグ][低] macOS Dock アイコン設定における `CGDataProviderCreateWithData` の解放コールバック欠如
- **根拠**: [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L448-L506)
- **問題**: スタック上の `rgba` Vec バッファを解放コールバック `ptr::null()` で `CGDataProviderCreateWithData` へ渡し、`setApplicationIconImage:` の直後に関数終了で `rgba` を破棄している。CoreGraphics が画像デコードを遅延させる場合の挙動はローカルで実機描画未確認（未確認）。

---

### 2. ADR・予算適合性（`conformance-audit` 観点）

#### [ADR・予算適合性][中] [ADR 0088](../adr/0088-design-principle-uninterrupted-waveform-continuity.md)（波形非停止原則）違反：非構造操作への `apply_structural_config` 適用
- **根拠**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2715-L2735), [docs/specifications.md](../specifications.md#L340), [ADR 0088](../adr/0088-design-principle-uninterrupted-waveform-continuity.md)
- **問題**: `docs/specifications.md:340`（[ADR 0088](../adr/0088-design-principle-uninterrupted-waveform-continuity.md)）は ON/OFF・バイパス等への `apply_structural_config` 適用を明示的に禁止しているが、ノードグループの `ON`/`OFF`・`BYP` 切替は `bridge.set_graph` 経由で `apply_structural_config`（`SwapCompiledGraph`）を呼び続けている。

#### [ADR・予算適合性][中] `docs/specifications.md` と [ADR 0147](../adr/0147-unify-macos-shm-default-path-to-posix.md) 間の矛盾・旧 `superseded` ADR 参照の残存
- **根拠**: [docs/specifications.md](../specifications.md#L136), [docs/specifications.md](../specifications.md#L146), [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs)
- **問題**:
  1. `docs/specifications.md:136` の `voxid-hal-driver` 表に旧 [ADR 0115](../adr/0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md)/0117 由来の `/Library/Preferences/Audio/Data/voxid-shm-v1` 記述が残っている一方、同ファイル 146 行目および現行 `voxid-hal-driver` 実装は [ADR 0147](../adr/0147-unify-macos-shm-default-path-to-posix.md) により同パスを既定生成先から除外して POSIX `/voxid-shm-v1` に統一済みであり、仕様書内で矛盾している。
  2. `docs/specifications.md:152, 245, 246, 280` は [ADR 0085](../adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md) で `superseded` 済みの [ADR 0069](../adr/0069-voice-profile-moe-preset.md) を、284 行目は [ADR 0096](../adr/0096-top-bar-right-align-recording-transport.md) で `superseded` 済みの [ADR 0082](../adr/0082-top-bar-buf-and-show-voice-layout.md) を、それぞれ現行仕様の根拠リンクとして併記し続けている。

#### [ADR・予算適合性][中] `docs/roadmap.md` に実装済み項目および `accepted-pending` 一覧の欠落が残存
- **根拠**: [docs/roadmap.md](../roadmap.md#L18-L56)
- **問題**: `v1.0.0-rc.2` 節（18-30）に既に実装・仕様書化済みの機能（GUI での変換パイプライン編集、サイドチェインダッキング、メイン画面のマスター EQ パネル、複数プロファイルの管理）が未実装予定として残っている。また「手で確かめる項目」（50-56）には [ADR 0027](../adr/0027-standard-ci-duration-budget.md) までしか記載がなく、同じく `accepted-pending` 状態にある [ADR 0028](../adr/0028-waveform-vertical-level-meters.md)〜0060（49 件の `accepted-pending` と `superseded-pending` の [ADR 0040](../adr/0040-device-and-master-eq-panel-and-denoiser.md)）が反映されていない。

#### [ADR・予算適合性][低] `docs/budgets.md` の 4 予算はすべて PASS・`adr-guard` 検査は 0・ただし CI での `bin/budget-check` / `bin/report-ci-failure` 連携は未導入
- **根拠**: [docs/budgets.md](../budgets.md#L7-L10), [.github/workflows/ci.yml](../../.github/workflows/ci.yml#L1-L255), [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml#L1-L72), [scripts/ci-docs-only.sh](../../scripts/ci-docs-only.sh#L34-L46)
- **計測コマンド・出力**:
  - `通常 CI 実行時間 <= 300`: `{"conclusion": "success", "databaseId": 50329697660, "duration_s": 181, "headSha": "11c9493f0d0c2a9afbe4aab0f62af643f0ff8ad9"}`（PASS: `181 <= 300`）
  - `テストスキップ数 <= 0`: `rc= 0 ignored= 0 failed= 0 suites= 206`（PASS: `0 <= 0`）
  - `Clippy warning 数 <= 0`: `clippy_rc= 0 warns= 0`（PASS: `0 <= 0`）
  - `rustfmt 差分件数 <= 0`: `fmt_rc=0`（PASS: `0 <= 0`）
  - ADR 整合検査: `adr-guard check-status` (`0`), `adr-guard check-numbers` (`0`), `adr-guard proposed` (`0`), `accepted: 95`, `accepted-pending: 50`, `superseded-pending: 1` ([ADR 0040](../adr/0040-device-and-master-eq-panel-and-denoiser.md)), `superseded: 5` ([ADR 0061](../adr/0061-node-editor-node-grouping-and-arity.md), [0069](../adr/0069-voice-profile-moe-preset.md), [0074](../adr/0074-recording-target-filter-and-display-names.md), [0082](../adr/0082-top-bar-buf-and-show-voice-layout.md), [0091](../adr/0091-node-editor-empty-group-button.md))
- **問題/確認結果**: 4 予算および主要 ADR のテスト存在・実行は確認済み（`tests/` 配下は `#[ignore]` 0 件）。一方、`.github/workflows/` 配下に `bin/budget-check` / `bin/report-ci-failure` を定期・失敗記録実行するジョブはまだ存在しない。なお、実機 CoreAudio HAL（`Voxid.driver` の `coreaudiod` ロード）、Linux PipeWire 実デーモン、Windows 実機、Wasm 実ブラウザ動作はローカル単体テスト範囲外のため **未確認**。

---

### 3. セキュリティ・堅牢性（`security-audit` 観点）

#### [セキュリティ][高] macOS ドライバ導入（管理者権限昇格 `osascript` / root 実行）におけるスクリプト・バイナリ・コマンド探索の信頼境界不備
- **根拠**: [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L411-L695)
- **問題**:
  1. `find_dev_build_driver_script`（431-452）は `cwd.ancestors()` を辿って `scripts/macos/build-driver-bundle.sh` を探し、見つかると検証なしで `Command::new("sh").arg(&script)`（479）を実行する。攻撃者が制御可能な上位ディレクトリ下に同名ファイルを置かれた場合に任意スクリプト実行に繋がる。
  2. `resolve_voxid_cli_bin`（455-465）は実行ファイル横に `voxid` がない場合、裸の `"voxid"` にフォールバックし、そのまま `osascript -e 'do shell script ... with administrator privileges'`（511-513）で管理者権限実行する（`PATH` ハイジャックリスク）。`VOXID_DRIVER_BUNDLE` も未署名・未検証パスを特権インストーラへ渡せる。
  3. `applescript_escape`（411-413）は `\` と `"` のみエスケープし `\n`/`\r` 等の制御文字をエスケープしない。
  4. root 権限で動作する `RealPrivilegedOps` が `Command::new("killall")`（642）と `Command::new("chown")`（695）を絶対パス（`/usr/bin/killall`, `/usr/sbin/chown`）でなく `PATH` 依存で実行する。

#### [セキュリティ][高] `LocalBridgeServer`（有効化時）の無認証 CSRF / Cross-Site WebSocket Hijacking および DoS リスク
- **根拠**: [crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs#L104-L230), [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L156-L170)
- **問題**: 既定値は `local_bridge.enabled = false`（config.rs:166）だが、有効化時は `127.0.0.1` 待ち受けに対して認証トークン検査も `Host` / `Origin` 検査も一切行わない（182-199）。そのためブラウザ上の悪意あるページから CSRF・Cross-Site WebSocket Hijacking・DNS リバインディングで任意の `IpcRequest`（`StartRecording`・`SetRecordingOutputDir`・`ReloadConfig` 等）を送信可能。さらに `accept_loop`（104-106）は接続ごとに上限なくスレッドを生成し、`handle_client`（150-193）の `read_line` にヘッダ長・ヘッダ行数の上限がない（HTTP ボディのみ `64 * 1024` 制限）。

#### [セキュリティ][高] macOS CoreAudio コールバックおよび HAL ドライバの `AudioBufferList` / ポインタ長・境界検証不足（`unsafe` UB リスク）
- **根拠**: [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1353-L1744), [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1932-L2489)
- **問題**:
  1. `output_render_callback`（1353-1355）・`direct_output_render_callback`（1511-1513）・`full_duplex_render_callback`（1742-1744）は、`buf.data_byte_size >= total_samples * 4` や `buf.number_channels == 2` を検査せず `(in_number_frames as usize) * 2` で `slice::from_raw_parts_mut` を作る。特に `full_duplex_render_callback` は `frames` を `MAX_CAPTURE_FRAMES` でクランプしつつ `total_samples` はクランプしない。
  2. `voxid-hal-driver/src/macos.rs:2487-2489`（`do_io_operation`）も `io_buffer_frame_size * CHANNELS` を無検証で `from_raw_parts_mut` し、1932-1937（`TRANSLATE_UID_TO_DEVICE`）は `qualifier_data` のアライメント等を検証せず `*const *const c_void` として参照外しする。

#### [セキュリティ][中] 共有メモリのプロセス全体 `umask(0)` / `0o666` / `O_NOFOLLOW` 欠如、およびランタイムディレクトリ権限未強制
- **根拠**: [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L381-L534), [crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs#L62)
- **問題**:
  1. `shm.rs:381-400` はプロセス全体の `libc::umask(0)` を変更するため、同一プロセス内の別スレッドと競合して意図しない緩い権限ファイルを生む可能性がある。また `0o666` 作成により同一ホストの他ユーザが音声 PCM・制御フラグ・デバイス名を改ざん可能で、既存パス開通時（500, 530）に `O_NOFOLLOW` が指定されていない。
  2. `lock.rs:62` は `runtime_dir` に `0o700` パーミッションを強制せず、`engine.sock` や `engine.lock` が環境 `umask` に依存する。

#### [セキュリティ][中] macOS TCC 許可取得の `Arc::into_raw` メモリリークと Objective-C スタックブロック渡し
- **根拠**: [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L247-L325)
- **問題**: `request_microphone_access` は `Arc::into_raw(Arc::clone(&tx_arc))`（305）を呼び出すが対応する `Arc::from_raw` による回収がなく強参照がリークする。また `_NSConcreteStackBlock` を `flags: 0`・copy/dispose ヘルパなし（256-259, 307-314）で非同期 ObjC API へ渡している。

#### [セキュリティ][中] Unix Domain Socket IPC の無制限行読込によるメモリ DoS リスク
- **根拠**: [crates/voxid/src/engine/ipc.rs](../../crates/voxid/src/engine/ipc.rs#L78-L84)
- **問題**: `handle_connection` の `reader.read_line(&mut line)` に最大長制限がなく、ローカル接続者が改行なしで大容量データを送ると 2 秒タイムアウトまでの間に無制限にヒープ確保される。

#### [セキュリティ][低] GUI フォルダ選択の `PATH` 依存コマンド呼出し・CI Actions のタグ指定（秘密情報・パストラバーサルは良好）
- **根拠**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5222-L5343), [.github/workflows/ci.yml](../../.github/workflows/ci.yml), [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml), [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L830-L842)
- **問題・確認結果**: GUI フォルダ選択は `Command::new("osascript")` / `Command::new("zenity")` を `PATH` 経由で呼び出し、CI ワークフローは主要 Actions をメジャーバージョンタグ（`actions/checkout@v7` 等）で指定している。一方、秘密情報パターンの漏洩はなく、エンティティ名検証は `..`・`/` を適切に拒否し、Web 試用資産にも危険な動的コード評価は見当たらなかった。

## 参考文献

1. [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L571-L658)
2. [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1135-L2225)
3. [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L851-L1539)
4. [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L582-L1041)
5. [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2151-L5142)
6. [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1915-L2735)
7. [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L247-L695)
8. [crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs#L104-L230)
9. [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1353-L1744)
10. [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1932-L2489)
