# ADR 0011: ノードエディタおよび編集可能オーディオグラフの設計

Status: accepted-pending

## 文脈

`voxid` は [ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) および [ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) により、入力チャンネル、出力バス、DCA グループ、および出力バスへのセンド（`sends`）を用いた固定的なミキサールーティングを採用している。
また、[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) と [ADR 0005](0005-audio-engine-runtime-and-control-plane.md) により、GPUI を用いた 3 ペイン構成の GUI シェルと、6 段階の固定順序で動作するリアルタイム音声グラフ `AudioGraph` が定義されている。

しかし、現在の設計では入力から変換ステージを経由して出力バスへ至る経路が固定されており、利用者が入出力の間へ任意の処理ノードを挟み込んだり、分岐や合流を含む接続構造を自由に組み替えたりできない。
今後 `v1.0.0-rc.2` 以降で声変換、ノイズゲート、ノイズ抑制、EQ、コンプレッサー、リミッターなどを組み合わせて運用するには、入力と出力およびその中間に配置する処理要素を有向グラフとして扱い、GUI 上のノードエディタで視覚的に編集できる仕組みが必要である。

そのため、既存のプレーンテキスト設定方針、GPUI 3 ペイン構成、およびリアルタイム音声スレッドのゼロアロケーション制約と両立するノードエディタと編集可能オーディオグラフの設計を本 ADR で定める。

## 調査した事項

現在の設定モデルとランタイム実装を `.worktrees/adr-proposals` で確認したところ、以下の構造が既に実装されている。

まず、`crates/voxid/src/config.rs` の `VoxidConfig`（13 行目）は、`schema_version`、`audio`、`active_snapshot`、`active_profile`、`monitor_device`、`inputs`、`outputs`、`groups`、および `sends` を保持している。
同ファイルには `VoiceProfile`（169 行目）と `PipelineStageConfig`（181 行目）も定義されているが、`VoxidConfig` 自体はノード座標や有向エッジの配列を持たず、入出力の接続は `MixerSend`（143 行目）のみで表現されている。

次に、`crates/voxid/src/engine/graph.rs` の `AudioGraph` は、入力チャンネルごとに固定順序の 6 段階処理を実行しており、任意ノード間の有向非巡回グラフ（DAG）を解釈する機構はまだ存在しない。
また、`crates/voxid-gui/src/bridge.rs` の `GuiEngineBridge`（70 行目）は、`VoxidShellState` の変更を `EngineCommand` または `IpcRequest` へ変換し、`config.toml` を 50 ms デバウンスまたは即時アトミック保存する責務を担っている。

最後に、[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の `VoxidShellState` は、中央ペインの表示対象として縦並び 2D 波形ビューのみを想定しており、ノードエディタとの切り替えや併用を表す状態、ノード座標、および配線選択状態を持たない。

## 実装すること

本 ADR では、GUI のノードエディタ、プレーンテキストによるグラフ永続化、グラフ検証、およびリアルタイム音声スレッドでのゼロアロケーション実行を統合するため、次の 4 点を実装する。

### 1. 中央ペインの GPUI ノードエディタとインスペクタ連携

中央ペインの上部ツールバーに表示モード切替（`Waveform2D`、`NodeEditor`、および上下または左右分割の `Split`）を追加し、2D 波形ビューとノードエディタを切り替えまたは併用できる構成にする。
ノードエディタは `gpui::canvas` を用いて無限キャンバスを描画し、キャンバスのパン移動とズーム倍率変更を提供する。

各ノードはタイトル、有効無効トグル、入力ポート群、および出力ポート群を持つ矩形カードとして描画する。
利用者はキャンバス上でノードをドラッグ移動して座標を更新でき、ツールバーまたはコンテキストメニューから中間処理ノードを追加および削除できる。

ポート間の配線は、出力ポートから入力ポートへのドラッグ操作でベジェ曲線（または直交線）として追加でき、接続線（エッジ）を選択して削除操作を実行することで配線を解除できる。
ノードまたはエッジが選択された状態では、既存の `SelectionTarget` を拡張して左サイドバー下部のインスペクタと連動させ、選択ノードの種別に応じたパラメータ（ゲイン、パン、遅延時間、閾値など）やバイパス状態を編集できるようにする。

### 2. 中間処理ノードと `config.toml` でのプレーンテキスト永続化

入出力デバイスと仮想出力ポートの間に配置する処理要素を統一的なグラフノードとして定義する。
ノード種別（`GraphNodeKind`）には、入力端点（`Input`）、仮想出力端点（`Output`）、および中間処理ノードとして `GainPan`、`Delay`、`VoiceConversion`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`Splitter`、および `Mixer` を設ける。

`VoxidConfig` にはオプショナルな `[graph]` セクション（`graph: Option<AudioGraphConfig>`）を追加し、ノード一覧（`nodes`）と接続一覧（`edges`）を `config.toml` に保存する。
各ノードには一意な識別子 `id`、種別 `kind`、有効状態 `enabled`、バイパス状態 `bypass`、キャンバス上の 2 次元座標 `position`（`x`、`y`）、および種別固有のパラメータマップ `params` を持たせる。
シリアライズ時は [ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) の決定論的出力規則に従い、`nodes` を `id` の昇順、`edges` を `(from_node, from_port, to_node, to_port)` の昇順に整列して書き出すことで、Git での差分確認を容易にする。

### 3. グラフ検証の不変条件と既存 `sends` との互換性

音声グラフは常に 48 kHz ステレオ信号（[ADR 0002](0002-virtual-audio-device-backend.md)）を流す有向非巡回グラフ（DAG）でなければならない。
1 つの入力ポートに複数のエッジが接続された場合は、接続されたすべての入力信号をサンプル単位で加算合算してノードへ渡す。
設定読み込み時および GUI 上での編集時には、自己ループの禁止、循環接続の禁止、存在しないノードまたはポートの参照禁止、出力ポートから入力ポートへの接続方向の強制、およびノード座標とパラメータ値の有限値検査を実行する。

既存の `config.toml`（`graph` セクションを持たない設定）との互換性を保つため、`graph` が `None` の場合は従来の `sends` に基づく固定ルーティングで動作し、GUI で初めてノードエディタ編集を行った時点で現在の `inputs`、`outputs`、および `sends` から等価な `AudioGraphConfig` を自動生成する。
`graph` が `Some` として存在する場合は `AudioGraphConfig` をルーティングの唯一の正（Single Source of Truth）として扱い、`Input` ノードは `inputs` の定義、`Output` ノードは `outputs` の定義と ID で紐づける。
ただし、`Input` ノードと `Output` ノード自体の追加および削除は既存の `inputs` および `outputs` 管理と同期し、孤立したデバイス参照を残さない。

### 4. `GuiEngineBridge` 経由の構造更新とゼロアロケーション実行

GUI 上のノード操作はすべて `GuiEngineBridge` を経由して処理する。
ノードの座標移動など音声グラフの構造や DSP パラメータに影響しない UI 変更は、`VoxidConfig` の更新と 50 ms デバウンスによる `config.toml` 保存のみを行い、オーディオスレッドへ不要なコマンドを送らない。

一方で、ノードの追加および削除、ならびにエッジの接続および解除といったトポロジ変更は、`voxid::edit` 相当の純粋関数で新しい `VoxidConfig` を構築して検証する。
検証に成功した場合のみ即座に `config.toml` へアトミック保存した上で、制御スレッド側でグラフをトポロジカルソートし、事前確保済みのステレオワークバッファと処理命令列を含む `CompiledAudioGraph` を生成する。

生成した `CompiledAudioGraph` は `EngineCommand`（または `AttachedClient` 時の IPC）を介してオーディオスレッドへ渡す。
オーディオスレッドは受け取った `CompiledAudioGraph` へ参照を切り替えて処理を実行し、不要になった旧グラフはオーディオスレッド内で解放（`drop`）せず、返却用 SPSC キューを通じて制御スレッドへ戻して解放することで、リアルタイムスレッドのヒープ確保、ヒープ解放、およびロックを完全にゼロに保つ。
単一ノードのパラメータ変更（ゲインやバイパスなど）はグラフ全体の再コンパイルを行わず、ノード ID を指定した軽量なパラメータ更新コマンドで即時反映する。

## 実装しないこと

各中間処理ノード（`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`VoiceConversion`）の具体的な DSP アルゴリズム本体やフィルター係数設計は本 ADR の対象外とし、`v1.0.0-rc.2` 以降の個別 ADR で定義する。
本 ADR では、これらの中間ノードがグラフ上で 48 kHz ステレオの `StereoFrame` スライスを受け取り、有効かつ非バイパス時に処理フックを実行して次段へ渡す実行境界のみを確定する。

また、VST プラグインノードの読み込みとホスト UI（`v1.0.0-rc.4` 対象）、3D 波形パネルや別ウィンドウ分離（`v1.0.0-rc.3` 対象）、および 48 kHz ステレオ以外のマルチチャンネルや可変サンプルレート対応は実装しない。

## 型とデータ構造

`crates/voxid/src/config.rs` の `VoxidConfig` および新規グラフモジュールに追加する主要な型は次のとおりである。

```rust
use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};

/// VoxidConfig への追加フィールド。
/// 既存の config.toml との互換性のため Option とする。
pub struct VoxidConfigGraphExtension {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<AudioGraphConfig>,
}

/// プレーンテキストで永続化するオーディオグラフ全体。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioGraphConfig {
    #[serde(default)]
    pub nodes: Vec<GraphNodeConfig>,
    #[serde(default)]
    pub edges: Vec<GraphEdgeConfig>,
}

/// ノードエディタ上の 2 次元座標。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NodePosition {
    pub x: f32,
    pub y: f32,
}

/// グラフ内で扱うノードの種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphNodeKind {
    /// 仮想または物理入力デバイスに対応するソース端点。
    Input,
    /// 仮想または物理出力バスに対応するシンク端点。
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
}

/// グラフ上の 1 ノード定義。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNodeConfig {
    pub id: String,
    pub kind: GraphNodeKind,
    #[serde(default)]
    pub label: Option<String>,
    /// Input または Output ノードが参照する config.inputs / config.outputs の ID。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    pub enabled: bool,
    #[serde(default)]
    pub bypass: bool,
    pub position: NodePosition,
    #[serde(default)]
    pub params: BTreeMap<String, toml::Value>,
}

/// ノード上のポート識別子。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GraphPortRef {
    pub node_id: String,
    pub port: String,
}

/// 出力ポートから入力ポートへの有向エッジ。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GraphEdgeConfig {
    pub from: GraphPortRef,
    pub to: GraphPortRef,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}
```

グラフ検証エラーおよび GUI 状態モデルの拡張は次のとおり定義する。

```rust
/// オーディオグラフ検証の失敗理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphValidationError {
    EmptyNodeId,
    DuplicateNodeId(String),
    UnknownNodeReference(String),
    UnknownPortReference { node_id: String, port: String },
    InvalidPortDirection { node_id: String, port: String, expected: PortDirection },
    SelfLoop { node_id: String },
    CycleDetected { involved_nodes: Vec<String> },
    DuplicateEdge { from: GraphPortRef, to: GraphPortRef },
    MissingDeviceReference { node_id: String, device_id: String },
    NonFinitePosition { node_id: String },
    InvalidParameter { node_id: String, key: String, reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortDirection {
    Input,
    Output,
}

/// 中央ペインの表示モード（VoxidShellState へ追加）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CenterPaneMode {
    #[default]
    Waveform2D,
    NodeEditor,
    Split,
}

/// インスペクタと連動する選択対象（SelectionTarget の拡張）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphSelectionTarget {
    Channel(ChannelId),
    Group(GroupId),
    GraphNode(String),
    GraphEdge { from: GraphPortRef, to: GraphPortRef },
}
```

`AudioGraphConfig` を `config.toml` に保存する際の TOML 表現例は次のとおりである。

```toml
[graph]
[[graph.nodes]]
id = "node-mic"
kind = "input"
device_id = "mic-main"
enabled = true
bypass = false
position = { x = 80.0, y = 160.0 }

[[graph.nodes]]
id = "node-gate"
kind = "noise_gate"
enabled = true
bypass = false
position = { x = 320.0, y = 160.0 }
params = { threshold_db = -45.0, release_ms = 120.0 }

[[graph.nodes]]
id = "node-out"
kind = "output"
device_id = "bus-stream"
enabled = true
bypass = false
position = { x = 580.0, y = 160.0 }

[[graph.edges]]
enabled = true
from = { node_id = "node-mic", port = "out" }
to = { node_id = "node-gate", port = "in" }

[[graph.edges]]
enabled = true
from = { node_id = "node-gate", port = "out" }
to = { node_id = "node-out", port = "in" }
```

## 不変条件

- `I1`: 有効な `AudioGraphConfig` は自己ループおよび閉路を持たない DAG であり、トポロジカルソート結果のノード数は `nodes.len()` と常に一致する。
- `I2`: すべての `GraphEdgeConfig` は `nodes` に存在する出力ポートから存在する入力ポートへ向かい、存在しないノードまたはポートの参照、および同一方向ポート間の接続は `GraphValidationError` で拒否される。
- `I3`: すべての `GraphNodeConfig` の `position.x` と `position.y` は有限値（`NaN` および無限大を含まない）であり、座標のみの変更は `CompiledAudioGraph` の再構築と音声信号の出力値を変化させない。
- `I4`: `AudioGraphConfig` の正規化シリアライズ（`to_toml_string`）とデシリアライズ（`from_toml_str`）の往復変換は、論理的に同一のグラフから常にバイト単位で同一の TOML 文字列を生成し、全ノードと全エッジを欠落なく復元する。
- `I5`: `graph` が `None` の `VoxidConfig` は従来の `sends` ルーティングと等価なグラフへ決定論的に変換でき、`graph` が `Some` のときに無効なグラフ編集を行っても直前の有効な `VoxidConfig`、`config.toml`、および稼働中エンジン状態は変更されない。
- `I6`: オーディオスレッドが `CompiledAudioGraph` を実行している間、および `EngineCommand` によるグラフ切り替えまたはノードパラメータ更新を受信する際、オーディオスレッドでのヒープ確保回数、ヒープ解放回数、およびロック取得回数は常に 0 回である。
- `I7`: 中間ノードが `bypass == true` または `enabled == false` のとき、あるいは 1 つの入力ポートに複数エッジが接続されて加算合算されるときにおいても、出力されるすべてのステレオフレームは 48 kHz ステレオの有限値であり、`NaN` および無限大を含まない。

境界となる入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| ノード 0 件、エッジ 0 件の空グラフ | 検証に成功し、全出力バスが無音 `0.0_f32` でパニックしない | I1, I4, I7 |
| `Input` ノード 1 件から `Output` ノード 1 件への直接接続 | トポロジカル順 `[Input, Output]` で実行され、入力信号が出力へ届く | I1, I2, I7 |
| 自己ループ（`A.out -> A.in`）を含むエッジ追加 | `GraphValidationError::SelfLoop` で拒否され、既存グラフは不変 | I1, I5 |
| 2 ノード以上を経由する閉路（`A -> B -> C -> A`）を含むエッジ追加 | `GraphValidationError::CycleDetected` で拒否され、既存グラフは不変 | I1, I5 |
| 存在しないノードまたはポートを指すエッジ、および `in -> out` の逆接続 | `UnknownNodeReference`、`UnknownPortReference`、または `InvalidPortDirection` で拒否される | I2, I5 |
| 10 ノード以上かつ分岐と合流を含むグラフの TOML 往復変換 | 座標、パラメータ、エッジを含めてバイト単位で同一の TOML に再シリアライズされる | I3, I4 |
| 再生中のグラフ切り替えと旧グラフ破棄 | オーディオスレッドでの確保と解放が 0 回で実行され、旧グラフは制御スレッドで解放される | I6 |

## 受けいれ条件

- `A1`: 中央ペインで 2D 波形ビューとノードエディタを切り替えおよび分割併用でき、ノードの追加、削除、ドラッグ移動、ポート配線追加、配線削除、およびインスペクタでのパラメータ編集を操作できる。
- `A2`: `Input` と `Output` の間に `GainPan` や `Delay` などの中間ノードを挿入したグラフをコンパイルして実行し、中間ノードの有効化、バイパス、およびパラメータ変更がリアルタイム出力信号へ反映される。
- `A3`: ノード構成、接続エッジ、およびノード座標を `config.toml` にプレーンテキストで保存し、再読み込み後に同一の配置と接続で復元できる。
- `A4`: 循環接続、自己ループ、および不正ポート参照を含む操作が `GuiEngineBridge` で拒否され、エラー通知のみを行い稼働中オーディオと `config.toml` を壊さない。
- `A5`: グラフ構造更新と再生中の連続ブロック処理において、オーディオスレッドでのヒープ確保と解放およびロックが発生しない。

## テスト設計

すべての検証テストは `crates/voxid` および `crates/voxid-gui` の単体テストと結合テストとして実装し、実装に先立って失敗するテストを作成する。

- `adr0011_i1_rejects_self_loop_and_cycle_and_sorts_dag`: 空グラフ、直列グラフ、分岐合流グラフでトポロジカルソート長が `nodes.len()` と一致し、自己ループと 3 ノード閉路が拒否されることを検証する。
- `adr0011_i2_validates_node_port_existence_and_direction`: 存在しないノード、存在しないポート、および出力ポート同士または入力ポート同士の接続が `GraphValidationError` を返すことを検証する。
- `adr0011_i3_position_only_update_preserves_audio_output`: 座標 `x`、`y` に `NaN` や無限大を渡すと拒否され、有効な座標移動の前後でオーディオ出力サンプルが完全に一致することを検証する。
- `adr0011_i4_toml_roundtrip_is_deterministic`: 中間ノード、パラメータ、座標、およびエッジを含む `AudioGraphConfig` の正規化シリアライズが入力順によらずバイト同一になり、往復変換で完全一致することを検証する。
- `adr0011_i5_legacy_sends_conversion_and_atomic_rollback`: `graph = None` の `VoxidConfig` から等価な `AudioGraphConfig` が生成され、不正なグラフ編集時に直前の `VoxidConfig` とエンジン状態が維持されることを検証する。
- `adr0011_i6_audio_thread_graph_swap_zero_alloc`: カスタムアロケータカウンタを用いた環境下で、`CompiledAudioGraph` のブロック処理とスワップ時にオーディオスレッドで確保と解放が 0 回であることを検証する。
- `adr0011_i7_bypass_and_multi_input_produce_finite_stereo`: 中間ノードのバイパス切り替えと複数入力の合流処理で常に有限の 48 kHz ステレオフレームが出力されることを検証する。
- `adr0011_a1_a2_a3_a4_a5_gui_bridge_node_editor_workflow`: `GuiEngineBridge` を介してノード追加、エッジ接続、座標移動、パラメータ変更、保存と再読込、および不正接続拒否を一連のシナリオとして検証する。

## トレードオフ

既存の `sends` を即座に廃止して `[graph]` のみを必須にすると、既存の `config.toml` と CLI（[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md)、[ADR 0010](0010-cli-mixer-group-send-commands.md)）の互換性が失われる。
そのため、`graph` をオプショナルなフィールドとして追加し、未指定時は `sends` で動作し、ノードエディタ使用時に自動変換する方式を採用した。
これにより既存設定を壊さずに段階的な移行が可能になる一方、`graph` が有効な間は `sends` との二重管理を避けるため `graph` を唯一の正として扱う制約が生じる。

また、中間ノードのパラメータを固定構造体の巨大な列挙型ではなく `BTreeMap<String, toml::Value>` として保持する設計は、既存の `PipelineStageConfig` と一貫性があり新しいノード種別の追加時に TOML スキーマの破壊的変更を抑えられる。
ただし、文字列キーによる型安全性低下を補うため、制御スレッドの検証段階（`validate` およびグラフコンパイル時）でノード種別ごとの必須キーと値域を厳格に検査し、オーディオスレッドには型解決済みの `CompiledAudioGraph` のみを渡すことで安全性を確保する。

最後に、`CompiledAudioGraph` の切り替え時に旧グラフをオーディオスレッド内で破棄するとメモリアロケータのロックや解放処理が走るため、旧グラフのポインタを返却用 SPSC キュー経由で制御スレッドへ戻して解放する方式を採用した。
返却キューという追加経路が必要になるものの、リアルタイム音声スレッドのゼロアロケーション不変条件を確実に維持できる。

## 参考文献

- [ADR 0001: クレート分割構成、プレーンテキスト TOML 設定管理、および CLI 基盤](0001-crate-layout-cli-and-plaintext-config.md)
- [ADR 0003: ステレオ音声ミキサー、ルーティングエンジンおよびスナップショットの設計](0003-stereo-mixer-routing-and-snapshots.md)
- [ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
- [ADR 0005: オーディオエンジンランタイムと制御プレーンの設計](0005-audio-engine-runtime-and-control-plane.md)
- [ADR 0009: GUI、オーディオエンジン、BS.1770-4 計測、およびネイティブドライバ接続の統合](0009-gui-engine-and-metering-integration.md)
