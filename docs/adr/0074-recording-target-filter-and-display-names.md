# ADR 0074: Settings - Audio Recording の録音ターゲット候補フィルタリングと表示名表示

Status: superseded [{"part":"OFF デバイス（enabled == false および node.enabled == false）の Recording Target 除外、フォールバック、および録音拒否","by":["docs/adr/0090-off-device-mutes-only-not-removed.md"]}]

## 文脈

[ADR 0026](0026-audio-recording-and-output-directory.md) により、利用者は `Settings - Audio Recording` パネルから録音先ディレクトリと録音対象（`Recording Target`）を選択できるようになった。
しかし、現在の `Recording Target` 候補には、無効化されたチャンネルやオーディオグラフから外れたチャンネルが含まれ、さらに各ボタンのラベルに内部識別子が表示される問題がある。

具体的には、無効化（`enabled == false`）された入力や出力バス、およびノードエディタ上で削除または切断された入出力が依然として候補に並ぶ。
加えて、ボタンの表記が利用者の付けたチャンネル名ではなく `in-3` や `out-2` のような内部 ID になっているため、利用者はどのチャンネルを録音対象に選ぶべきかを画面上で判断できない。

さらに、保存済みの `recording.target` が後に削除、無効化、またはグラフ未接続となったターゲットを指している場合、一覧表示や録音開始時の扱いに一貫した保護が欠けている。
したがって本 ADR では、無効化されていない有効な入出力とグラフに接続済みの入出力だけを候補へ抽出し、チャンネル表示名で選択でき、無効な保存済みターゲットを安全に処理する設計を定める。

## 調査した事項

`.worktrees/adr-proposals`（コミット `2e37d03`）および対応する `main`（コミット `e37050a`）の実装を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_settings_panel`（`.worktrees/adr-proposals` では 8019〜8077 行目、`main` では 8726〜8785 行目）は、`bridge.config().inputs` と `bridge.config().outputs` の全要素から無条件に `id` のみを収集している。
  そのため、`enabled == false` のデバイスも除外されず、ボタンのラベルにも `format!("Input: {id}")` と `format!("Bus: {id}")` として内部 ID をそのまま表示している。
- 同ファイルの `toggle_settings_panel`（`.worktrees/adr-proposals` では 2709〜2725 行目）、`reset_recording_dir_default`（同 2761〜2775 行目）、`save_recording_settings`（同 2777〜2792 行目）、および `current_recording_target`（同 2702〜2707 行目）は、`config.recording.target` が現在有効かを確認せずに `recording_target_draft` へ転写または保存している。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の `next_unique_input_id`（1004〜1015 行目）と `next_unique_output_id`（1018〜1029 行目）は、内部 ID として `in-{n}` や `out-{n}` を採番し、既定の表示名として `Input {n:02}` や `Virtual Out {n:02}` を生成している。
  また、同ファイルの `sync_into_shell_state`（870〜984 行目）は、`config.inputs` と `config.outputs` から `name` と `enabled` をそのまま `state.channels` へ同期している。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `delete_selected_graph_target`（`.worktrees/adr-proposals` では 378〜401 行目、`main` では 631〜675 行目）は、選択中のグラフノードを削除するとき `bridge.remove_graph_node`（または再配線付き `bridge.set_graph`）を呼び出す。
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) の `remove_graph_node`（893〜908 行目）は、`config.graph.nodes` と接続辺を削除するが、`config.inputs` と `config.outputs` のエントリは削除しない。
  そのため、グラフから入力または出力のノードを削除しても `config.inputs` と `config.outputs` にデバイスが残り、設定パネルの候補に表示され続ける。
- 一方、同ファイルの `remove_device`（250〜286 行目）は、`config.inputs` または `config.outputs` からデバイスを削除して `validated(next)` を呼ぶ際、`next.recording.target` が削除対象 ID を指していても更新しない。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `InputDevice`（714〜738 行目）と `OutputDevice`（742〜756 行目）は、それぞれ `id`、`name`、および `enabled` を保持している。
  また、同ファイルの `check_recording_config`（1633〜1677 行目）は、`recording.target` の ID が `inputs` または `outputs` に存在するかのみを検査し、`enabled` や `config.graph` の状態は検査していない。
- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) の `GraphNodeConfig`（107〜121 行目）は、`kind`（`GraphNodeKind::Input` または `GraphNodeKind::Output`）、`device_id: Option<String>`、および `enabled: bool` を保持し、`GraphEdgeConfig`（132〜137 行目）は `from`、`to`、および `enabled: bool` を保持する。
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) の `resolve_recording_tap`（609〜626 行目）は、`build_id_maps`（711〜737 行目）が構築した `input_id_map` と `bus_id_map` のみを参照する。
  これらのマップは `enabled == false` のデバイスとグラフ未接続のデバイスも含むため、無効化されたターゲットやグラフから外れたターゲットでも録音を開始できる状態になっている。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `recording_target_summary`（288〜294 行目）は、`VoxidConfig` を受け取らず `RecordingTarget` 単体から `"Target: Monitor"`、`"Target: In {id}"`、または `"Target: Bus {id}"` を返す関数であり、[crates/voxid-gui/tests/adr0047_rec_button_and_category.rs](../../crates/voxid-gui/tests/adr0047_rec_button_and_category.rs)（130〜145 行目）で直接テストされている。

## 実装すること

本 ADR では、録音ターゲット候補の抽出と表示名の解決、無効または未接続ターゲットの扱い、および設定編集と録音開始時の整合性について、以下の 3 点を実装する。
以下の説明では、有効かつグラフ接続済みの状態を「アクティブ」、それ以外を「非アクティブ」と呼ぶ。

### 1. 有効かつアクティブな録音ターゲット候補の抽出

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に、現在の `VoxidConfig` から選択可能な録音ターゲット候補を抽出する純粋関数 `eligible_recording_targets` と、個別ターゲットの有効性を判定する純粋関数 `is_recording_target_active` を追加する。

`eligible_recording_targets` は、先頭に常に `RecordingTarget::MonitorOutput`（表示ラベル `"Monitor Output"`）を含める。
続いて、`config.inputs` と `config.outputs` を設定配列の順に走査し、以下のすべての条件を満たす入出力だけを候補に含める。

1. **デバイスの有効性**: `InputDevice::enabled == true`（入力）または `OutputDevice::enabled == true`（出力）であること。
   なお、`GuiEngineBridge::sync_into_shell_state` が `config.inputs` と `config.outputs` の `enabled` をそのまま `state.channels` へ反映するため、この条件はミキサー上のチャンネル有効状態と一致する。
2. **グラフ設定存在時のエンドポイント有効性と接続性**: `config.graph` が `Some(graph)` の場合、当該デバイスを参照する `GraphNodeKind::Input`（入力）または `GraphNodeKind::Output`（出力）のノード（以下、エンドポイントノード）が `graph.nodes` に少なくとも 1 つ存在し、かつ `node.device_id.as_deref() == Some(device.id.as_str())` であって次の両方を満たすこと。
   - そのノードの `node.enabled == true` であること。
   - そのノードに少なくとも 1 本の有効なエッジ（`edge.enabled == true`、かつ入力ノードでは `edge.from.node_id == node.id`、出力ノードでは `edge.to.node_id == node.id`）が接続されていること。

一方、`config.graph` が `None`（[ADR 0011](0011-node-editor-audio-graph.md) 導入前の `sends` ベースまたは最小構成）の場合は、グラフノードが存在しないため上記 1 のデバイス有効性のみを条件とする。
これにより、レガシー構成および `graph: None` の既存テスト構成での入力または出力バス指定を壊さずに、`config.graph` が有効な環境でのノード削除（[ADR 0053](0053-node-delete-auto-reconnect-and-context-menu-clamp.md) の `delete_selected_graph_target` を含む）、ノード無効化、および配線切断を即座に候補一覧へ反映する。

### 2. チャンネル表示名を用いたボタンラベル整形と同名時の補足 ID 併記

`render_settings_panel`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)）は、内部 ID（`in-3`、`out-2` 等）をそのまま表示する処理を廃止し、`eligible_recording_targets` が生成した表示ラベルを用いてボタンを描画する。

各入出力候補の表示名には、`InputDevice::name` または `OutputDevice::name` の前後の空白を除去した文字列（`display_name`）を用いる。
ただし、空白を除去した文字列が空である場合は、表示不能を防ぐため内部 `id` へフォールバックする。

表示ラベルの基本形は、入力チャンネルでは `Input: {display_name}`、出力バスでは `Bus: {display_name}` とする。
もし同一種別（有効な入力候補の集合内、または有効な出力候補の集合内）において同じ `display_name` を持つ候補が 2 件以上存在する場合に限り、その重複した候補には末尾に内部 ID を添えて `Input: {display_name} ({id})` または `Bus: {display_name} ({id})` とする。
無効化やグラフ未接続で候補から除外された別チャンネルと同名であっても、有効候補内で一意であれば補足 ID は付けない。

各ボタンの要素 ID は、従来の `rec-target-monitor` に加えて、フィルタ後の候補順に従う `rec-target-in-{idx}` および `rec-target-bus-{idx}` を維持する。

### 3. 無効または存在しない保存済みターゲットに対するフォールバックと録音抑止

保存済みの `config.recording.target`（または編集中の `recording_target_draft`）が、現在の構成において `is_recording_target_active(config, target)` を満たさない場合、設定 UI、編集操作、および録音実行の 3 箇所で無効ターゲットへの録音を防止する。

第一に、設定パネルを開くとき（`toggle_settings_panel`）および一覧を描画するとき（`render_settings_panel`）、`recording_target_draft` が `is_recording_target_active` を満たさない場合は自動的に `RecordingTarget::MonitorOutput` へフォールバックして選択状態にする。
あわせて、設定パネル保存時（`save_recording_settings` と `reset_recording_dir_default`）でも、保存対象のターゲットが非アクティブであれば `RecordingTarget::MonitorOutput` へフォールバックした値を保存する。
これにより、すでに無効化またはグラフから外れた古いターゲットが設定一覧上で無選択または幽霊選択のまま残ることと、`config.toml` に無効なターゲットが再保存されることを防ぐ。

第二に、トップバーが現在のターゲットを取得する `current_recording_target`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)）でも、`resolve_effective_recording_target(config)` を用いて非アクティブ時は実効値として `RecordingTarget::MonitorOutput` を返すようにし、`start_recording` が無効ターゲットで起動しないようにする。
さらに、`edit::remove_device`（[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs)）は、削除対象デバイスを `next.recording.target` が参照していた場合に `RecordingTarget::MonitorOutput` へリセットし、デバイス削除自体が `ValidationError::DanglingRecordingTarget` で失敗する不整合を防ぐ。

第三に、バックエンドの `AudioEngineRuntime::resolve_recording_tap`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)）は、`Input { id }` または `OutputBus { id }` を解決する際に `is_recording_target_active(&self.config, target)` を検証する。
対象デバイスが存在しない場合だけでなく、`enabled == false` または `config.graph` 上で削除、無効化、もしくは未接続である場合も `Err(EngineError::InvalidConfig(...))` を返して録音を拒否し、CLI や IPC から無効ターゲットへの録音を開始させない。

なお、`VoxidConfig::validate` の `check_recording_config`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)）が未知のデバイス ID を `ValidationError::DanglingRecordingTarget` で拒否する既存の契約（[ADR 0026](0026-audio-recording-and-output-directory.md) I3）は変更しない。
また、`enabled == false` やグラフ未接続のデバイスは `config.inputs` または `config.outputs` 上に ID 自体が存在するため、`VoxidConfig::validate` はこれらをエラーにせず、再生中や設定編集中に利用者が入力を無効化またはグラフから一時削除する運用を妨げない。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- [ADR 0047](0047-prominent-foley-rec-button-and-recorded-category.md) で定義された `recording_target_summary(target: &RecordingTarget) -> String` のシグネチャと返却文字列の変更。
- グラフからエンドポイントノードを削除した際に `config.inputs` または `config.outputs` のデバイス定義自体を自動削除する仕様変更。
- `AudioEngineRuntime::start_recording` における `MonitorOutput` への無言自動フォールバック（バックエンド API や CLI で明示的または設定上の無効ターゲットへ録音しようとした場合は、誤った音声の録音を避けるため明示エラーで停止する）。
- グラフ上のノードに中間ノードだけを介して出力に届かない場合などの到達可能性解析（本 ADR ではエンドポイントノード自身の有効性と直接接続エッジの有無を判定基準とする）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に、録音ターゲット候補と有効性判定およびフォールバックを表す型と純粋関数を追加する。

```rust
/// `Settings - Audio Recording` で提示する選択可能な録音ターゲット候補。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingTargetCandidate {
    /// 設定保存および録音開始に用いるターゲット値。
    pub target: RecordingTarget,
    /// GUI ボタンへ表示する利用者向けラベル（例: `"Monitor Output"`, `"Input: Mic 1"`, `"Bus: Main"`）。
    pub label: String,
}

/// 指定された `target` が現在の構成において有効かつアクティブかを判定する。
#[must_use]
pub fn is_recording_target_active(config: &VoxidConfig, target: &RecordingTarget) -> bool;

/// 非アクティブな `config.recording.target` を `RecordingTarget::MonitorOutput` へフォールバックして返す。
/// 返り値の 2 番目の要素はフォールバックが発生したかを示す。
#[must_use]
pub fn resolve_effective_recording_target(config: &VoxidConfig) -> (RecordingTarget, bool);

/// 現在の構成で選択可能な録音ターゲット候補一覧を、表示ラベル付きで構築する。
#[must_use]
pub fn eligible_recording_targets(config: &VoxidConfig) -> Vec<RecordingTargetCandidate>;
```

`eligible_recording_targets` が返す要素の順序は、先頭に `RecordingTarget::MonitorOutput`、続いて有効かつアクティブな `config.inputs` の出現順、最後に有効かつアクティブな `config.outputs` の出現順とする。

## 不変条件

- `I1`: `eligible_recording_targets` は常に `RecordingTarget::MonitorOutput` を先頭に含み、`config.inputs` と `config.outputs` のうち `enabled == true` であり、かつ `config.graph` が `Some` の場合には対応するエンドポイントノードがグラフに存在して `node.enabled == true` と有効エッジ 1 本以上の両方を満たす入出力だけを返す。
- `I2`: `eligible_recording_targets` の各入出力ラベルはチャンネル `name` の前後空白除去値（空の場合は内部 `id`）を用いた `Input: {display_name}` または `Bus: {display_name}` であり、有効な入力候補内または有効な出力候補内のそれぞれにおいて同じ `display_name` が複数ある場合に限り末尾へ ` ({id})` を併記する。
- `I3`: `config.recording.target` または指定ターゲットが非アクティブ（存在しない ID、`enabled == false`、または `config.graph` 上で削除、無効化、もしくは未接続）である場合、設定パネルの一覧表示時と保存時および `resolve_effective_recording_target` は `RecordingTarget::MonitorOutput` へフォールバックし、`AudioEngineRuntime::resolve_recording_tap` は非アクティブターゲットの解決を `Err(EngineError::InvalidConfig(_))` で拒否する。

境界の入力に対する期待動作を次の表に示す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `inputs` と `outputs` がともに空の構成 | `eligible_recording_targets` は `Monitor Output` のみ 1 件を返す | I1 |
| `enabled == false` の入力と出力だけが存在する構成 | `eligible_recording_targets` は `Monitor Output` のみ 1 件を返す | I1 |
| `config.graph == None` で `enabled == true` の入力 `in-1` と出力 `out-1` | `Monitor Output` に加えて `in-1` と `out-1` が候補に含まれる | I1 |
| `config.graph == Some` でノード削除済み、ノード `enabled == false`、または有効エッジ 0 本のデバイス | 該当デバイスは `eligible_recording_targets` から除外される | I1 |
| 有効入力 `id = "in-3", name = "Mic 1"` と有効出力 `id = "out-2", name = "Main"` | ラベルがそれぞれ `"Input: Mic 1"` と `"Bus: Main"` になり、内部 ID を含まない | I2 |
| 有効入力 2 件がともに `name = "Mic"`（`id = "in-1"`, `"in-3"`） | ラベルが `"Input: Mic (in-1)"` と `"Input: Mic (in-3)"` になる | I2 |
| 無効入力 `id = "in-1", name = "Mic"` と有効入力 `id = "in-3", name = "Mic"` | 有効候補は 1 件のため `"Input: Mic"` となり補足 ID を付けない | I2 |
| 有効入力 `id = "in-9", name = "   "` | 空白のみのため ID にフォールバックし `"Input: in-9"` を返す | I2 |
| 保存済み `recording.target` が `enabled == false` またはグラフ削除済みデバイスを指す | `resolve_effective_recording_target` と設定パネルは `MonitorOutput` へフォールバックし、`resolve_recording_tap` は `Err` を返す | I3 |

## 受けいれ条件

- `A1`: `Settings - Audio Recording` パネルを開いたとき、無効化チャンネルやグラフから削除または切断されたチャンネルのボタンは描画されず、有効かつグラフ接続済みのチャンネルだけが `Input: {name}` または `Bus: {name}` の表示名ラベルで描画される。
- `A2`: 保存済み `recording.target` が無効化、デバイス削除、またはグラフ削除された状態で設定パネルを開いて保存すると `Monitor Output` へフォールバックして永続化され、また `AudioEngineRuntime::resolve_recording_tap` または `start_recording` で非アクティブなターゲットに対して録音を開始しようとした場合は録音処理が実行されずエラーで停止する。
- `A3`: `cargo test -p voxid` と `cargo test -p voxid-gui` がすべてパスする。

## テスト設計

テストは `crates/voxid/tests/adr0074_recording_target_filter.rs` および `crates/voxid-gui/tests/adr0074_gui_recording_target.rs` に以下の名前で実装する。

- `adr0074_i1_eligible_targets_filter_disabled_and_unconnected`: `enabled == false` の入出力、`config.graph == None` 構成、`config.graph == Some` で `remove_graph_node` 済み、ノード無効化、無効エッジのみ、および有効エッジ接続済みの各構成に対し、`eligible_recording_targets` が有効かつアクティブなターゲットだけを返すことを検証する（`I1`）。
- `adr0074_i2_target_labels_use_display_names_and_disambiguate_duplicates`: 一意な表示名（内部 ID `in-3` / `out-2` を隠蔽して `Input: {name}` / `Bus: {name}` を返すこと）、同名重複時の `({id})` 併記、無効チャンネルとの同名非重複、および空白のみ名前の ID フォールバックを検証する（`I2`）。
- `adr0074_i3_inactive_target_fallback_and_runtime_rejection`: `edit::remove_device` による `MonitorOutput` リセット、`resolve_effective_recording_target` のフォールバック、および `AudioEngineRuntime::resolve_recording_tap` / `start_recording` が無効化またはグラフ未接続ターゲットを `EngineError::InvalidConfig` で拒否することを検証する（`I3`）。
- `adr0074_i1_i2_i3_a1_a2_gui_settings_panel_filters_and_falls_back`: GPUI テストコンテキスト上で `Settings` パネルを開き、有効かつグラフ接続済みターゲットだけが `Input: {name}` / `Bus: {name}` として `rec-target-in-*` / `rec-target-bus-*` に描画されること、無効化や `delete_selected_graph_target` 後に設定パネルを開いて保存すると `Monitor Output` へフォールバックして `config.toml` に保存されることを検証する（`I1`, `I2`, `I3`, `A1`, `A2`）。

手作業での確認手順として、`voxid-gui` を起動し、複数の入力と出力バスの有効化切り替えとノードエディタ上でのノード削除または切断を行ったうえで `Settings` パネルを開き、無効または未接続のチャンネルが一覧から消えて表示名ラベル（`Input: ...`、`Bus: ...`）のみが並び、元の選択ターゲットが無効だった場合に `Monitor Output` へフォールバックして保存および録音できることを確認する。

## トレードオフ

`config.graph` が `Some` のときに「エンドポイントノードの `enabled == true` かつ直接接続された有効エッジが 1 本以上あること」をアクティブ条件とした理由は、配線されていない孤立ノード（特に入力エッジを持たない無音の出力バス）を録音候補から確実に除外しつつ、グラフ全体に対する到達可能性探索の計算や誤判定を避けるためである。
入力ポートから中間ノードまでしか配線されていない場合や、出力ポートの手前で途切れている場合は孤立エンドポイントではないため候補に残るが、これはエンドポイント自体がグラフに接続されているかの明快な基準と引き換えに許容する。

また、トップバーの `recording_target_summary` の既存シグネチャを維持した理由は、[ADR 0047](0047-prominent-foley-rec-button-and-recorded-category.md) の契約と既存テストとの互換性を保つためである。
実効ターゲット解決（`current_recording_target`）側を本 ADR でフォールバック対応に更新することで、トップバーから無効ターゲットへ録音される不具合を確実に防ぎつつ、トップバー要約文字列自体の表示名化は後続の改善として分離できる。

## 参考文献

- [ADR 0011: ノードエディタとオーディオグラフの永続化設計](0011-node-editor-audio-graph.md)
- [ADR 0026: 録音パイプラインと保存先ディレクトリ設定および管理 UI](0026-audio-recording-and-output-directory.md)
- [ADR 0047: フォーリー録音ボタンの独立強調配置と Recorded カテゴリ表記の統一](0047-prominent-foley-rec-button-and-recorded-category.md)
- [ADR 0053: ノード削除時の自動再接続とコンテキストメニュー位置クランプ](0053-node-delete-auto-reconnect-and-context-menu-clamp.md)
