# ADR 0090: デザイン原則: デバイス OFF（enabled = false）は削除ではなくミュートとして扱い Recording Target から除外しない

Status: proposed

## 文脈

[ADR 0074](0074-recording-target-filter-and-display-names.md) により、`Settings - Audio Recording` パネルの録音ターゲット（`Recording Target`）候補から無効化または未接続のチャンネルを除外し、保存済みターゲットが非アクティブな場合に `MonitorOutput` へフォールバックする仕組みが導入された。
しかし、この設計は `enabled == false`（GUI 上の `OFF` 状態）のデバイスおよびエンドポイントノードを削除や切断と同等に扱い、候補一覧と録音対象から消し去ってしまう。

voxid におけるデバイスの `OFF`（`enabled = false`）は、デバイス自体の削除ではなく一時的なミュート（無音化）を表す操作である。
実際、左サイドバーのチャンネル一覧、ミキサー、ノードエディタ、CLI、および仮想オーディオドライバ管理では、`OFF` のデバイスも設定と管理対象に残り続け、いつでも `ON` へ戻して音声を再開できる。

それにもかかわらず `Recording Target` だけが `OFF` のデバイスを除外して `MonitorOutput` へ書き戻すと、利用者が一時的にチャンネルをミュートして録音設定を開いただけで選択対象が失われ、事前に `OFF` 状態のチャンネルへ録音先を合わせておいて録音中に `ON` へ戻す運用も行えない。
そのため本 ADR では、`OFF`（`enabled = false`）はデバイスの削除ではなくミュートとして扱うデザイン原則を明確化し、[ADR 0074](0074-recording-target-filter-and-display-names.md) の `is_recording_target_active` と `eligible_recording_targets` を改定するとともに、[ADR 0074](0074-recording-target-filter-and-display-names.md) とのステータス整合方針、不変条件、およびテストを定める。

## 調査した事項

`main` ブランチ（コミット `b808a95`）および提案用ワークツリー `.worktrees/adr-proposals`（コミット `2e37d03`）を調査し、以下の事実を確かめた。

### 1. `Recording Target` 判定と表示の現行実装

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `RecordingTarget`（581〜592 行目）および `RecordingTargetCandidate`（605〜611 行目）周辺の関連関数を調べ、次の挙動を確認した。

- `is_graph_endpoint_active`（613〜631 行目）は、`config.graph` 上で `node.kind == kind && node.device_id.as_deref() == Some(device_id)` を満たすノードに対して、`node.enabled`（621 行目）と 1 本以上の `edge.enabled == true` の接続エッジ（622〜629 行目）の両方を要求している。
- `is_device_active`（633〜646 行目）は、先頭の `if !device_enabled { return false; }`（639〜641 行目）によって `InputDevice::enabled == false` または `OutputDevice::enabled == false` を即座に除外している。
- `is_recording_target_active`（650〜664 行目）、`resolve_effective_recording_target`（669〜675 行目）、および `eligible_recording_targets`（713〜739 行目）はいずれも `is_device_active` を呼び出しており、`d.enabled == false` または `node.enabled == false` のデバイスを候補除外と `MonitorOutput` フォールバックの対象にしている。
- 一方、同ファイルの `check_recording_config`（2291〜2335 行目）は `recording.target` の ID が `inputs` または `outputs` に存在するかだけを検証しており（2320〜2332 行目）、`d.enabled == false` を検証エラーにしていない。
- さらに、`InputDevice`（1037〜1063 行目）および `OutputDevice`（1067〜1081 行目）は `enabled: bool` とは別に `mute: bool` を保持している。

### 2. GUI、編集操作、ドライバ検査、およびエンジンにおける `OFF` の扱い

`voxid`、`voxid-gui`、および `voxid-cli` の各モジュールで `enabled == false` がどのように扱われているかを調べ、次の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) のサイドバーチャンネル行では、`ch-en-{cid}`（6516〜6526 行目）、右クリックメニューの `ctx-ch-enable`（6851〜6862 行目）、および `ctx-ch-mute`（6864〜6877 行目）のすべてが `apply_channel_enabled`（3870〜3879 行目）を呼び出しており、GUI 上でもチャンネルの無効化とミュートが同一操作として扱われている。また、[ADR 0071](0071-move-enabled-only-toggle-above-waveform.md)（`docs/specifications.md` 270 行目）により、`enabled == false` のチャンネルはサイドバー一覧から消えず `TEXT_MUTED`（6544〜6548 行目）で残る。
- 同ファイルの設定画面関連処理である `new_with_config_and_runtime_dir`（1342〜1344 行目）、`current_recording_target`（4171〜4176 行目）、`toggle_settings_panel`（4178〜4194 行目）、`persist_recording_settings`（4230〜4255 行目）、および `render_settings_panel`（11347〜11395 行目）は、すべて `is_recording_target_active`、`resolve_effective_recording_target`、および `eligible_recording_targets` を介して候補構築とフォールバックを行っている。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の `set_input_enabled`（1215〜1229 行目）は `EngineCommand::SetInputEnabled` を送り、`set_bus_enabled`（1417〜1431 行目）は `EngineCommand::SetBusMute { muted: !enabled || dev.mute }` を送っている。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) のノードカード描画（1881〜1930 行目）は、`node.enabled` に応じて `"ON"` と `"OFF"` を切り替え、タイトル色を `TEXT_MUTED` にするだけでノードを削除しない。
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) の `set_enabled`（392〜405 行目）と `set_graph_node_enabled`（1118〜1124 行目）は `enabled` だけを書き換えてデバイスと接続を保持する一方、`remove_device`（303〜348 行目）はデバイス削除時に `next.recording.target` を `MonitorOutput` へリセットし、`remove_graph_node`（1055〜1074 行目）はノードと接続辺を削除する。
- [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs)（1〜711 行目）は `resolve_driver_bundle_path`、`inspect_installed_bundle`、`collect_status`、`inspect_pipewire_status`、および macOS TCC 権限検査を担っており、`enabled == false` のデバイスを除外または削除する処理を持たない。また、[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) の `evaluate_input_states_with_permissions`（563〜595 行目）は `input.enabled == false` を `DeviceLifecycleState::Disabled` として状態配列に保持する。
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) では、`build_mixer_snapshot`（88〜152 行目）が `OutputBusConfig::muted` へ `o.mute || !o.enabled` を設定し、`sync_virtual_device_names_to_backend`（638〜710 行目）が `norm.inputs` と `norm.outputs` から削除されたデバイスだけを `virtual_backend` から外して `enabled == false` の仮想デバイスは保持し、`build_id_maps`（891〜909 行目）が `enabled` を問わず全入出力へ `InputId` と `BusId` を割り当てる。にもかかわらず、`resolve_recording_tap`（779〜806 行目）および `start_recording`（823〜853 行目）は `is_recording_target_active` の結果により `OFF` デバイスの録音を `Err(EngineError::InvalidConfig(...))` で拒否している。
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)（892〜908 行目、941〜943 行目、1072〜1081 行目、1513〜1578 行目）および [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)（38〜73 行目、1569〜1582 行目）では、`input.enabled == false` または `node.enabled == false` のときに無音（`[0.0, 0.0]`）を出力するだけで、`compiled_scratch`、`outputs`、および `recording_tap` のスロットは維持される。
- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs) の `render_devices`（930〜949 行目）は `enabled == false` のデバイスも `"disabled"` として一覧へ出力する。

### 3. 既存の `ADR 0074` 文書とテストスイート

[docs/adr/0074-recording-target-filter-and-display-names.md](0074-recording-target-filter-and-display-names.md)、[docs/specifications.md](../specifications.md)（270 行目、285 行目）、[crates/voxid/tests/adr0074_recording_target_filter.rs](../../crates/voxid/tests/adr0074_recording_target_filter.rs)、および [crates/voxid-gui/tests/adr0074_gui_recording_target.rs](../../crates/voxid-gui/tests/adr0074_gui_recording_target.rs) を確認した。
`adr0074_recording_target_filter.rs` の 3 つのテストと `adr0074_gui_recording_target.rs` の 1 つのテストは、いずれも `enabled == false` のデバイスおよび `node.enabled == false` のノードが `eligible_recording_targets` から除外され、`resolve_effective_recording_target` でフォールバックされ、`resolve_recording_tap` で拒否されることを直接アサートしている。

## 実装すること

### 1. デザイン原則の明文化: `OFF`（`enabled = false`）は削除ではなくミュート

`voxid` の全機能において、入出力デバイスおよびグラフノードの `OFF`（`enabled = false`）はデバイスの削除や切断ではなくミュート（一時的な無音化）として扱うことをデザイン原則として定める。
`OFF` のデバイスは設定配列（`config.inputs`、`config.outputs`）、管理一覧（GUI サイドバー、CLI の `devices list`、ドライバ状態評価、仮想オーディオバックエンド登録）、および接続済みである限り `Recording Target` 候補から消えず、保存済みの `config.recording.target` も保持される。

あわせて、本 ADR の実装完了時に [docs/specifications.md](../specifications.md)（285 行目付近の録音ターゲット選択の記述）および [docs/mockups/README.md](../mockups/README.md) のデザイン原則節へこの原則と改定後の振る舞いを反映する。

### 2. `is_recording_target_active` と `eligible_recording_targets` の改定

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `is_recording_target_active`、`eligible_recording_targets`、およびその内部補助関数 `is_device_active` と `is_graph_endpoint_active` を次のように改定する。

1. **デバイスおよびノードの `enabled` 条件の撤廃**: `is_device_active` から `!device_enabled` による早期 `false` 返却を取り除き、`is_graph_endpoint_active` から `node.enabled` 条件を取り除く。これにより、`InputDevice::enabled == false`、`OutputDevice::enabled == false`、および `GraphNodeConfig::enabled == false` のいずれも `Recording Target` からの除外、フォールバック、および録音拒否の理由にしない。
2. **削除および未接続デバイスの除外維持**: 対象 ID が `config.inputs` または `config.outputs` に存在しない削除済みデバイス（`edit::remove_device` 後や不正な設定参照）は引き続き除外する。また、`config.graph` が `Some(graph)` のときは、対象デバイスを参照するエンドポイントノード（`node.kind == kind && node.device_id.as_deref() == Some(device_id)`）が存在し、かつ 1 本以上の有効なエッジ（`edge.enabled == true`、入力ノードでは `edge.from.node_id == node.id`、出力ノードでは `edge.to.node_id == node.id`）が接続されている場合のみ選択可能とし、ノード削除済みまたは有効エッジ 0 本の未接続デバイスは引き続き除外する。`config.graph` が `None` のときは、`config.inputs` と `config.outputs` に存在する全デバイスを選択可能とする。
3. **通常表示ラベルの維持**: `eligible_recording_targets` のラベル形式は [ADR 0074](0074-recording-target-filter-and-display-names.md) の通常表示（`Input: {display_name}` および `Bus: {display_name}`、空白のみの名称は内部 `id` へフォールバック）を維持し、`(Muted)` 等の状態接尾辞を付けない。候補集合に `OFF` デバイスが含まれるようになるため、同じ `display_name` を持つ候補が 2 件以上存在するかどうかの判定には、接続済みで選択可能な `OFF` デバイスも算入し、重複時のみ末尾へ ` ({id})` を併記する。
4. **設定保持と録音の許可**: `resolve_effective_recording_target`、GUI 設定パネル（`toggle_settings_panel`、`persist_recording_settings`、`render_settings_panel`、`current_recording_target`）、および `AudioEngineRuntime::resolve_recording_tap` / `start_recording` は、接続済みの `OFF` デバイスをそのまま選択および保持し、録音開始時は無音から録音して実行中に `ON` へ戻された時点から実音声を録音する。実際に削除されたデバイスまたは `config.graph` 上で未接続のデバイスのみ、GUI と設定解決では `RecordingTarget::MonitorOutput` へフォールバックし、エンジンでは `Err(EngineError::InvalidConfig(_))` で録音を拒否する。

### 3. `ADR 0074` および既存テストとのステータス整合方針

本 ADR の採択および実装に際し、[docs/adr/0074-recording-target-filter-and-display-names.md](0074-recording-target-filter-and-display-names.md) のステータス行と既存テストを次の方針で整合させる。

第一に、本 ADR を `accepted-pending` として採択する時点では、[ADR 0074](0074-recording-target-filter-and-display-names.md) のステータス行を `Status: superseded-pending [{"part":"OFF デバイス（enabled == false および node.enabled == false）の Recording Target 除外、フォールバック、および録音拒否","by":["docs/adr/0090-off-device-mutes-only-not-removed.md"]}]` に更新する。
本 ADR の実装完了時に本 ADR を `accepted` へ遷移させるときは、あわせて [ADR 0074](0074-recording-target-filter-and-display-names.md) のステータス行を `Status: superseded [{"part":"OFF デバイス（enabled == false および node.enabled == false）の Recording Target 除外、フォールバック、および録音拒否","by":["docs/adr/0090-off-device-mutes-only-not-removed.md"]}]` へ更新する。
なお、[ADR 0074](0074-recording-target-filter-and-display-names.md) が定めた表示名ラベル規約、同名重複時の ` ({id})` 併記、削除済みおよび未接続デバイスの除外、ならびに `remove_device` 時の `MonitorOutput` リセットは変更せず維持する。

第二に、既存の [crates/voxid/tests/adr0074_recording_target_filter.rs](../../crates/voxid/tests/adr0074_recording_target_filter.rs) および [crates/voxid-gui/tests/adr0074_gui_recording_target.rs](../../crates/voxid-gui/tests/adr0074_gui_recording_target.rs) のうち、本 ADR により不変条件の期待動作が変わるテスト関数は、変更後の仕様に合わせてアサーションを更新し、テスト名を `adr0090_` を含む名前へ付け替える（既存の削除および未接続デバイス除外を検証するテストは維持する）。
あわせて、本 ADR の原則と `I1`〜`I3` および `A1`〜`A3` を網羅する新規テストファイルとして `crates/voxid/tests/adr0090_off_device_mutes_only.rs` と `crates/voxid-gui/tests/adr0090_gui_off_device_recording_target.rs` を追加する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- `RecordingTargetCandidate::label` や `Settings - Audio Recording` のボタンラベルへの `"(Muted)"` 等の状態接尾辞の追加（表示名規則を純粋に保ち、`enabled` と `mute` の二通りの状態をラベル文字列へ混在させないため）。
- `config.graph` 上でエンドポイントノードが存在しない、または有効エッジ（`edge.enabled == true`）が 0 本である未接続デバイスの `Recording Target` 候補への復帰（未接続やエッジ切断はミュートではなく配線欠如であるため）。
- `remove_graph_node` 呼び出し時に `config.inputs` や `config.outputs` からデバイス定義を自動削除する仕様変更。
- `WaveformScope::EnabledOnly`（[ADR 0071](0071-move-enabled-only-toggle-above-waveform.md)）による波形表示のみの絞り込みや、`InputDevice::mute` / `OutputDevice::mute` フィールド自体の変更。
- `recording_target_summary`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) 909 行目）のシグネチャ変更。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の公開型 `RecordingTargetCandidate` および公開関数 `is_recording_target_active`、`resolve_effective_recording_target`、`eligible_recording_targets` のシグネチャは変更しない。
内部の有効性判定ヘルパーのみを、デバイスの `enabled` とノードの `enabled` を問わずに存在と配線接続性だけを検査する形へ改定する。

```rust
fn is_graph_endpoint_connected(
    graph: &AudioGraphConfig,
    kind: GraphNodeKind,
    device_id: &str,
) -> bool {
    graph.nodes.iter().any(|node| {
        node.kind == kind
            && node.device_id.as_deref() == Some(device_id)
            && graph.edges.iter().any(|edge| {
                edge.enabled
                    && match kind {
                        GraphNodeKind::Input => edge.from.node_id == node.id,
                        GraphNodeKind::Output => edge.to.node_id == node.id,
                        _ => false,
                    }
            })
    })
}

fn is_device_recording_selectable(
    config: &VoxidConfig,
    kind: GraphNodeKind,
    device_id: &str,
) -> bool {
    config
        .graph
        .as_ref()
        .is_none_or(|graph| is_graph_endpoint_connected(graph, kind, device_id))
}
```

## 不変条件

- `I1`: `VoxidConfig` 上で入力、出力、またはエンドポイントノードを `OFF`（`InputDevice::enabled == false`、`OutputDevice::enabled == false`、または `GraphNodeConfig::enabled == false`）にしても、デバイス定義（`config.inputs` と `config.outputs`）、`config.recording.target`、`AudioEngineRuntime` の ID 対応（`input_id` と `bus_id`）、および仮想バックエンド登録から削除されず、DSP 処理は無音（ミュート）を出力する。
- `I2`: `eligible_recording_targets` および `is_recording_target_active` は、削除済みデバイスおよび `config.graph` 上で対応エンドポイントノードまたは `edge.enabled == true` の接続エッジを欠く未接続デバイスだけを除外し、`InputDevice::enabled == false`、`OutputDevice::enabled == false`、または `GraphNodeConfig::enabled == false` の接続済みデバイスは通常表示ラベル（`Input: {display_name}` または `Bus: {display_name}`、全選択可能候補内の同名重複時のみ ` ({id})` 併記）のまま候補へ含める。
- `I3`: `config.recording.target` または `recording_target_draft` が接続済みの `OFF`（`InputDevice::enabled == false`、`OutputDevice::enabled == false`、または `GraphNodeConfig::enabled == false`）デバイスを指す場合、`resolve_effective_recording_target`、GUI 設定パネルの開閉と保存、および `AudioEngineRuntime::resolve_recording_tap`（ならびに `start_recording`）は `MonitorOutput` へフォールバックせず録音も拒否せずに対象を保持し、実際に削除済みまたは未接続のターゲットだけを `MonitorOutput` へフォールバックして `EngineError::InvalidConfig(_)` で拒否する。

境界の入力に対する期待動作を次の表に示す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `inputs` と `outputs` がともに空の構成 | `eligible_recording_targets` は `Monitor Output` のみ 1 件を返す | `I2` |
| `enabled == false` の入力と出力だけが存在する構成（`config.graph == None`） | デバイス定義は削除されず、`eligible_recording_targets` は `Monitor Output` と全 `OFF` デバイスを返す | `I1, I2` |
| `config.graph == Some` でデバイスの `enabled == false` またはエンドポイントノードの `enabled == false` かつ有効エッジ 1 本以上のデバイス | `is_recording_target_active` が `true` になり、`eligible_recording_targets` が通常ラベル `Input: {display_name}` または `Bus: {display_name}` で候補に含める | `I1, I2` |
| `config.graph == Some` でデバイス削除済み、ノード削除済み（`remove_graph_node`）、または有効エッジ 0 本（無配線または `edge.enabled == false` のみ）のデバイス | 候補から除外され、`resolve_effective_recording_target` は `MonitorOutput` へフォールバックし、`resolve_recording_tap` は `Err(EngineError::InvalidConfig(_))` を返す | `I2, I3` |
| `OFF` の入力 `id = "in-5", name = "Solo Mic"` と `ON` の入力 `id = "in-6", name = "Solo Mic"` がともに選択可能 | 双方が候補に含まれるため重複と判定され、ラベルが `"Input: Solo Mic (in-5)"` と `"Input: Solo Mic (in-6)"` になる | `I2` |
| 保存済み `recording.target` が接続済みの `OFF` デバイスを指す状態で設定パネルを開閉および保存、または `start_recording` を実行 | 設定パネルは対象を選択状態のまま保持して保存し、`resolve_recording_tap` と `start_recording` は成功して無音を録音し、途中で `ON` へ戻すと実音声が録音される | `I1, I3` |

## 受けいれ条件

- `A1`: 入力、出力、またはグラフエンドポイントノードを `OFF`（`enabled = false`）にした状態で `Settings - Audio Recording` パネルを開いたとき、接続済みの `OFF` デバイスが `Input: {display_name}` または `Bus: {display_name}`（重複時は ` ({id})` 併記）として選択候補に残り、デバイス削除済みまたはグラフ未接続のデバイスだけが候補から除外される。
- `A2`: 接続済みの `OFF` デバイスを `recording.target` として選択、保存、または維持したまま設定パネルを再表示および保存しても `MonitorOutput` へフォールバックせず、`AudioEngineRuntime::resolve_recording_tap` および `start_recording` もエラーにならず録音を開始でき、録音中にデバイスを `ON` へ戻すと音声が記録される。
- `A3`: 既存の `adr0074_*` 更新テストおよび新規 `adr0090_*` テストを含め、`cargo test -p voxid` と `cargo test -p voxid-gui` がすべてパスする。

## テスト設計

### 1. 既存テストの更新（`adr0074` から `adr0090` への整合）

既存の [crates/voxid/tests/adr0074_recording_target_filter.rs](../../crates/voxid/tests/adr0074_recording_target_filter.rs) および [crates/voxid-gui/tests/adr0074_gui_recording_target.rs](../../crates/voxid-gui/tests/adr0074_gui_recording_target.rs) は次のように更新する。

- `adr0074_i1_eligible_targets_filter_disabled_and_unconnected`: テスト名を `adr0090_i2_eligible_targets_keep_off_and_filter_unconnected` へ改名し、`all_disabled`、`legacy`（`graph: None`）、および `cfg`（`in-node-disabled` と `in-dev-disabled`）で `OFF` デバイスが候補に含まれる一方、`in-edge-disabled`、`in-unconnected`、および `out-removed`（`remove_graph_node` 済み）は引き続き除外されることを検証する（`I2`）。
- `adr0074_i2_target_labels_use_display_names_and_disambiguate_duplicates`: テスト名を `adr0074_i2_adr0090_i2_target_labels_use_display_names_and_disambiguate_duplicates` へ改名し、`in-5`（`enabled = false`、`Solo Mic`）と `in-6`（`enabled = true`、`Solo Mic`）がともに選択可能となって `"Input: Solo Mic (in-5)"` と `"Input: Solo Mic (in-6)"` のように補足 ID `({id})` で区別されること、および未接続デバイスと同名であっても補足 ID を付けないことを検証する（`ADR 0074 I2`, `ADR 0090 I2`）。
- `adr0074_i3_inactive_target_fallback_and_runtime_rejection`: テスト名を `adr0074_i3_adr0090_i3_unconnected_fallback_and_off_target_retained` へ改名し、`edit::remove_device` とグラフ未接続デバイスに対する `MonitorOutput` フォールバックおよび `resolve_recording_tap` / `start_recording` の `EngineError::InvalidConfig` 拒否を維持したまま、`cfg_disabled`（`enabled = false`）では `is_recording_target_active == true`、`resolve_effective_recording_target` の保持（`fallback == false`）、および `resolve_recording_tap` / `start_recording` の成功を検証する（`ADR 0074 I3`, `ADR 0090 I3`）。
- `adr0074_i1_i2_i3_a1_a2_gui_settings_panel_filters_and_falls_back`: テスト名を `adr0074_i1_i2_i3_adr0090_i2_i3_gui_settings_panel_retains_off_and_falls_back_unconnected` へ改名し、接続済みの `disabled_in`（`in-2`、`enabled = false`）が `rec-target-in-1` として描画され（`candidates.len() == 4`）、未接続の `out-9`（`rec-target-bus-1`）が除外されること、ならびに `n-in-3` を `delete_selected_graph_target` で削除した後の `MonitorOutput` フォールバックと保存を検証する（`ADR 0074 I1, I2, I3`, `ADR 0090 I2, I3`, `A1`）。

### 2. 新規単体および結合テスト（`ADR 0090`）

新規テストを `crates/voxid/tests/adr0090_off_device_mutes_only.rs` および `crates/voxid-gui/tests/adr0090_gui_off_device_recording_target.rs` に以下の名前で実装する。

- `adr0090_i1_off_device_retains_config_id_maps_and_mutes_dsp_only`（`crates/voxid/tests/adr0090_off_device_mutes_only.rs`）: `edit::set_enabled` および `edit::set_graph_node_enabled` で入出力やノードを `false`（`OFF`）にしても `config.inputs`、`config.outputs`、`config.recording.target`、`AudioEngineRuntime::input_id` / `bus_id`、および `Virtual` デバイスのバックエンド登録が失われず、`AudioGraph` と `CompiledAudioGraph` が無音のみを出力して再有効化後に実音声へ復帰することを検証する（`I1`）。
- `adr0090_i2_i3_a1_a2_off_input_and_node_stay_selectable_and_recordable`（`crates/voxid/tests/adr0090_off_device_mutes_only.rs`）: `d.enabled == false` の入力および出力、`node.enabled == false` のエンドポイントノード、およびそれらの組み合わせが `eligible_recording_targets` に通常表示ラベルで含まれ、`resolve_effective_recording_target` がフォールバックせず、`AudioEngineRuntime::start_recording` が無音を録音開始した後に `SetInputEnabled { enabled: true }` / `SetBusMute { muted: false }` で実音声を WAV へ記録できる一方、ノード削除や `edge.enabled == false` のみへ変更した未接続デバイスは除外かつ拒否されることを検証する（`I2, I3, A1, A2`）。
- `adr0090_i1_i2_i3_a1_a2_gui_off_device_remains_in_settings_and_persists`（`crates/voxid-gui/tests/adr0090_gui_off_device_recording_target.rs`）: GPUI テストコンテキスト上で入力または出力を `ch-en-*`（`apply_channel_enabled(..., false)`）またはノードカードの `OFF` でミュートした後も、サイドバー一覧から消えず、`Settings - Audio Recording` パネルに通常ラベルで候補が表示されて選択および `config.toml` へ保存でき、さらに保存済み `OFF` ターゲットのままパネルを再び開いて保存しても `MonitorOutput` へフォールバックせず録音が開始できることを検証する（`I1, I2, I3, A1, A2`）。

### 3. 手作業での確認手順

`voxid-gui` を起動し、入力チャンネルまたは出力バスを 1 つ作成してノードエディタ上で配線した状態で左サイドバーの `ON` ボタンを `OFF` へ切り替える。
続いて `Settings` パネルを開き、`OFF` にしたチャンネルが `Input: ...` または `Bus: ...` として候補に残り選択および保存できること、ノードエディタからそのエンドポイントノードを削除またはエッジを切断した場合だけ候補から外れて `Monitor Output` へフォールバックすること、ならびに `OFF` ターゲットを選んだまま録音を開始して途中で `ON` に戻すと音声が録音されることを確認する（`A1, A2`）。

## トレードオフ

第一に、`RecordingTargetCandidate::label` に `"(Muted)"` 等の状態表示を付けず通常表示を維持した理由は、候補の識別子（チャンネル表示名）と一時的なミュート状態（`InputDevice::enabled`、`OutputDevice::enabled`、`InputDevice::mute`、および `GraphNodeConfig::enabled`）をラベル文字列へ混在させないためである。
もし設定パネル上で `OFF` 状態を識別したくなった場合でも、表示名フォーマットや同名重複判定（`I2`）を壊さずにボタンのスタイル色など直交する視覚表現として後付けできる。

第二に、`OFF` のデバイスをターゲットに選んだ状態での `start_recording` をエラーにせず無音から録音開始できるようにした理由は、「これから録音したいチャンネルを待機中は `OFF` にしておき、録音開始後に `ON` へ切り替える」操作や「一時ミュート中に録音設定が勝手に `Monitor Output` へ切り替わらないこと」を保証するためである。
利用者が誤って `OFF` のまま録音を開始した場合は無音が録音されるが、トップバーやサイドバー上で `OFF` 状態が明示されているため、設定値を破壊して別の音声を録音してしまう不整合より安全で予測しやすい。

第三に、`config.graph` が `Some` のときにエンドポイントノードの存在と 1 本以上の有効エッジ（`edge.enabled == true`）を要件として残した理由は、意図的にノードを削除したデバイスや未配線の孤立デバイスまで候補に並べてしまう混乱を避けるためである。
デバイスやノードの `OFF`（`enabled = false`）は「配線されたデバイスの一時ミュート」であり、配線自体の切断や削除とは明確に区別される。

## 参考文献

- [ADR 0011: ノードエディタとオーディオグラフの永続化設計](0011-node-editor-audio-graph.md)
- [ADR 0026: 録音パイプラインと保存先ディレクトリ設定および管理 UI](0026-audio-recording-and-output-directory.md)
- [ADR 0047: フォーリー録音ボタンの独立強調配置と Recorded カテゴリ表記の統一](0047-prominent-foley-rec-button-and-recorded-category.md)
- [ADR 0053: ノード削除時の自動再接続とコンテキストメニュー位置クランプ](0053-node-delete-auto-reconnect-and-context-menu-clamp.md)
- [ADR 0071: Enabled Only トグルの波形ペイン上部への移動と波形スコープ統合](0071-move-enabled-only-toggle-above-waveform.md)
- [ADR 0074: Settings - Audio Recording の録音ターゲット候補フィルタリングと表示名表示](0074-recording-target-filter-and-display-names.md)
- [docs/specifications.md](../specifications.md)
- [docs/mockups/README.md](../mockups/README.md)
