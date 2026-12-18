# ADR 0129: デバイスミュート、MON 音声途絶、および波形ドロップの修正

Status: accepted

## 文脈

デバイスのミュート解除やモニター（MON）切り替え、およびノードやサイドバーでのチャネル有効化を行った際に、音声出力の途絶や波形表示のドロップが発生する問題が報告されている。
これらの不具合は単一のバグではなく、オーディオグラフのゲイン状態管理、I/O ドライバのストリーム事前確保、コンパイル済みグラフのソロ出力処理、および組み込み IPC のコマンド経路の 4 箇所にまたがる構造的な欠陥に起因する。

本 ADR では、`tier1` 監査で特定された 4 箇所の欠陥を同時に解消し、ライブ操作中に他チャネルのストリームや波形計測を途切れさせない設計を定める。
既存の `config.toml` スキーマや UI レイアウトは変更せず、エンジン内部の状態保持と I/O 接続経路、および IPC ディスパッチ経路のみを修正対象とする。

## 調査した事項

`.worktrees/adr-proposals` の現行コードを調査し、以下の事実を確認した。

- **バスミュート解除時のゲイン未復元**: [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L264-L273) の `GraphBus` には `GraphInput` と異なり `master_gain_linear: f32` フィールドが存在しない。そのため、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1243-L1249) の `EngineCommand::SetBusMute` は `muted == true` のときに `bus.master_gain.set_target(0.0, ramp)` を呼ぶだけで、`muted == false` のときに元のゲインへ戻す処理を持たない。
- **無効チャネルに対する I/O ストリーム未確保**: [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L96) の `select_clock_plan_with_resolver`、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L121) のダイレクト入力判定、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L183) と [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L200) の `VirtualShmIo::new`、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L259-L266) の `open_default_virtual_shm`、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L346) の `extra_output_rings`、ならびに [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1063)、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1097)、および [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1198) のキャプチャおよび追加出力ストリーム生成は、いずれも起動時または構造再読み込み時点で `enabled == true` のチャネルのみを対象としている。その結果、初期状態で `enabled == false` だったチャネルを後から有効化してもストリームやリングが存在せず、音声と波形が流れない。
- **コンパイル済みグラフ経路のソロモニター欠落**: [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L957-L1127) の非コンパイル経路では `any_solo` を計算し、`input.solo`（`SoloMode::Pfl` および `SoloMode::Afl`）と `group_solo` を `monitor_buffer` へ加算したうえで `!any_solo` のときのみ `bus.monitor` を加算している。一方、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L842-L942) のコンパイル済みグラフ経路では `input.solo` および `any_solo` の処理が欠落しており、`bus.monitor` または `group_monitor` のみが `monitor` へ出力される。
- **組み込み IPC の不要な構造再構築**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1130-L1156) の `handle_embedded_ipc` は `IpcRequest::DevicesMute`、`IpcRequest::BusMute`、および `IpcRequest::GroupEnabled` などを `ReloadConfig` と同じ分岐にまとめ、`vfs::load_config` と `apply_structural_config` を呼び出している。この呼び出しにより音声エンジン全体が再構築され、実行中の全ストリームと波形リングが一時停止する。

## 実装すること

### 1. GraphBus でのゲイン保持とミュート解除時の復元

`GraphBus` 構造体に `master_gain_linear: f32` を追加し、スナップショット構築時に `db_to_linear(b.master_gain_db)` で初期化する。
`EngineCommand::SetBusGainDb` を処理するときは `master_gain_linear` を新しいリニア値へ更新し、ミュート中でなければ `bus.master_gain.set_target` へその値を渡す。

さらに、`EngineCommand::SetBusMute` で `muted == false` を受けたときは `bus.master_gain.set_target(bus.master_gain_linear, ramp)` を実行する。
これにより、ミュート前またはミュート中に変更されたバスゲインがミュート解除と同時に滑らかに復元される。

### 2. 無効チャネルを含む I/O スロットおよびストリームの確保

`PlatformAudioIoDriver` および `IoClockPlan` は、設定ファイルに定義された物理チャネルおよび仮想チャネルについて、初期の `enabled` 状態にかかわらず必要なスロットとリングを確保する。
具体的には、`select_clock_plan_with_resolver`、`VirtualShmIo::new`、`open_default_virtual_shm`、および `DirectCallbackProcessor::from_plan` の `extra_output_rings` から `enabled` による除外条件を取り除く。

キャプチャストリームおよび追加出力ストリームの生成でも、設定済みチャネルに対してストリームを事前確保するか、有効化時に他チャネルのストリームを停止せずに動的接続する。
無音制御は `AudioGraph` 側の `enabled` および `active_gain` ゲートに一元化し、ドライバ層でチャネルを欠落させない。

### 3. コンパイル済みグラフ経路のソロモニター対応

`AudioGraph::process_block` のコンパイル済みグラフ経路（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L842-L942)）に、非コンパイル経路と同等の `any_solo` 判定と入力ソロ加算を実装する。
具体的には、入力処理ループ内で `SoloMode::Pfl` のときはフェーダ前信号、`SoloMode::Afl` または `group_solo` のときはフェーダ後信号を `monitor` へ加算する。

バス出力ループでは `!any_solo && (bus.monitor || group_monitor)` を満たす場合のみバス出力を `monitor` へ加算する。
これにより、コンパイル済みグラフ有効時でも入力ソロおよび MON 切り替えでモニター音声が失われない。

### 4. 組み込み IPC のライブコマンド化

`handle_embedded_ipc` において、`IpcRequest::DevicesMute`、`IpcRequest::BusMute`、および `IpcRequest::GroupEnabled` を `apply_structural_config` の分岐から分離する。
各リクエストは `GuiEngineBridge` の既存ライブ更新経路（`EngineCommand::SetInputMute`、`EngineCommand::SetBusMute`、および `EngineCommand::SetGroupEnabled` のディスパッチとメタデータ永続化）へ接続する。

同じ分岐に並ぶ他のライブパラメータ操作（`DevicesPan`、`DevicesSolo`、`DevicesPhase`、`DevicesDelay`、`DevicesBypass`、`GroupGain`、`GroupSolo`、`BusGain`、`SendSet`）についても、対応する `EngineCommand` が存在するものは同様にライブ更新経路へ切り替える。
`apply_structural_config` は `ReloadConfig`、`ProfileUse`、および `SnapshotApply` のような構造変更時のみ実行する。

## 実装しないこと

- `config.toml` のスキーマ変更や設定項目の追加。
- オーディオグラフのトポロジ変更を伴う `ReloadConfig`、`ProfileUse`、および `SnapshotApply` での `apply_structural_config` 呼び出しの廃止。
- UI 側のノード配置やサイドバー表示仕様の変更。

## 型とデータ構造

[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L264-L273) の `GraphBus` に `master_gain_linear` フィールドを追加する。

```rust
#[derive(Debug, Clone)]
struct GraphBus {
    id: BusId,
    group_idx: Option<usize>,
    master_gain_linear: f32,
    master_gain: SmoothedParam,
    muted: bool,
    monitor: bool,
    buffer: Vec<StereoFrame>,
    eq: ParametricEqProcessor,
    master_eq: ParametricEqProcessor,
}
```

## 不変条件

- `I1`: 任意の `BusId` に対して `SetBusMute { id, muted: true }` を適用した後に `SetBusMute { id, muted: false }` を適用すると、`GraphBus.master_gain` の目標値は直前に設定された `master_gain_linear`（`SetBusGainDb` による変更後を含む）と一致する。
- `I2`: 設定に存在する物理または仮想の入力チャネルおよび出力チャネルが初期状態で `enabled == false` であっても、`IoClockPlan`、`VirtualShmIo`、`extra_output_rings`、およびキャプチャスロットは確保され、実行中に有効化しても他チャネルのストリームを停止せずに音声と波形が通過する。
- `I3`: `compiled_graph` が有効な `AudioGraph::process_block` で `any_solo` が真のとき、`monitor` 出力には `SoloMode::Pfl`、`SoloMode::Afl`、または `group_solo` に該当する入力信号のみが加算され、非ソロのバスモニター出力は加算されない。
- `I4`: `handle_embedded_ipc` が `IpcRequest::DevicesMute`、`IpcRequest::BusMute`、または `IpcRequest::GroupEnabled` を処理するとき、`apply_structural_config` を呼び出さずに対応 `EngineCommand` を直接ディスパッチする。
- `I5`: ミュート解除、チャネル有効化、ソロ切り替え、および IPC ライブ操作の前後で `metering_tap` から `waveform_tx` への波形フレーム供給は継続し、非ゼロ入力に対してゼロ以外のピーク値が観測される。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| バスをミュート後に解除する | `master_gain` が元の `master_gain_linear` に戻る | `I1` |
| バスをミュート中に `SetBusGainDb` を送り解除する | `master_gain` が新しい `master_gain_linear` に戻る | `I1` |
| 初期状態 `enabled == false` の仮想または物理チャネルを含む設定 | スロットとリングが確保され、後から有効化しても音と波形が出る | `I2, I5` |
| コンパイル済みグラフ有効時に `SoloMode::Pfl` を設定する | 対象入力のみが `monitor` に出力される | `I3` |
| IPC で `DevicesMute`、`BusMute`、`GroupEnabled` を送る | エンジン再構築なしで状態が切り替わり他ストリームが止まらない | `I4, I5` |

## 受けいれ条件

- `A1`: `SetBusMute` でバスをミュートした後にミュート解除したとき、出力ゲインが元の `master_gain_linear`（ミュート中の `SetBusGainDb` 変更を含む）へ復帰することを自動テストで確認する。
- `A2`: 初期状態で `enabled == false` の物理および仮想チャネルを含む構成でドライバおよびプロセッサを初期化し、実行中に有効化したときに音声と波形データが通過し他チャネルが途切れないことを自動テストで確認する。
- `A3`: コンパイル済みグラフ経路の `AudioGraph::process_block` で `SoloMode::Pfl` および `SoloMode::Afl` を切り替えたとき、非コンパイル経路と同一の `monitor` 出力と波形計測が得られることを自動テストで確認する。
- `A4`: `handle_embedded_ipc` へ `IpcRequest::DevicesMute`、`IpcRequest::BusMute`、および `IpcRequest::GroupEnabled` を送信したとき、`apply_structural_config` を実行せずにライブ状態が更新されることを、スキップなしの自動テストで確認する。

## テスト設計

すべての受けいれ条件は、`cargo test` でスキップなし（`#[ignore]` なし）の自動テストとして実装する。
テスト関数名は `adr0129_i<番号>_<内容>` および `adr0129_a<番号>_<内容>` の形式に従う。

- `adr0129_a1_bus_mute_unmute_restores_master_gain_linear`: `AudioGraph` に `SetBusGainDb`、`SetBusMute { muted: true }`、および `SetBusMute { muted: false }` を順に送り、出力バッファと `GraphBus.master_gain` が元の線形ゲインへ戻ることを検証する。
- `adr0129_a2_disabled_channels_preallocate_slots_and_resume_waveform`: 初期状態で `enabled == false` の物理入出力と仮想入出力を含む `VoxidConfig` に対し、`select_clock_plan_with_resolver`、`VirtualShmIo::new`、および `DirectCallbackProcessor::from_plan` がスロットとリングを確保し、実行中の有効化で波形ピークが非ゼロになることを検証する。
- `adr0129_a3_compiled_graph_solo_routes_only_solo_to_monitor`: コンパイル済みグラフ有効状態の `AudioGraph` に対して `SetInputSolo`（`Pfl` および `Afl`）と `SetBusMonitor` を組み合わせ、`monitor` にソロ入力のみが現れることを検証する。
- `adr0129_a4_embedded_ipc_mute_and_group_enabled_use_live_commands`: `handle_embedded_ipc` に `DevicesMute`、`BusMute`、および `GroupEnabled` を送信し、構造再構築カウンタを増やさずにエンジン状態が更新されることを検証する。

## トレードオフ

無効チャネルに対してもスロットとリングを事前確保する設計は、初期状態で使われていないチャネル分のメモリ（リングバッファとスクラッチ領域）を消費する。
しかし、チャネル数の上限は `MAX_IO_SLOTS`（32）で抑えられており、動的なストリーム再生成による音切れや波形ドロップを防ぐ利点の方が大きい。

物理デバイスが OS 側で未接続または権限未取得の場合、事前オープンに失敗したスロットは既存の `faulted_slots` 記録として扱う。
そのため、物理デバイスを後から有効化した際に接続回復が必要になるケースでは、既存のデバイス回復機構と組み合わせて動作する。

## 参考文献

- [ADR 0109: サイドバーとノードエディタのデバイス有効状態の同期](0109-sync-device-enabled-between-sidebar-and-node-editor.md)
- [ADR 0111: 物理デバイス波形キャプチャと回復処理の修正](0111-fix-physical-device-waveform-capture-and-recovery.md)
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
