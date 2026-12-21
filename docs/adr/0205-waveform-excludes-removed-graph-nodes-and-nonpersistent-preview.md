# ADR 0205: ノード削除後の波形一覧残留の解消と Assets 試聴の非永続プレビュースロット化

Status: superseded-pending [{"part":"実装すること / 3 の手順 3、実装しないこと（IPC と自然終了の 2 項目）、I4 の再生の開始の部分と境界の表の AttachedClient の行、A2 の AttachedClient の部分、トレードオフ（第二の自動クリアと第三）","by":["docs/adr/0230-daemon-asset-preview-over-ipc.md"],"kind":"replace"}]

## 文脈

現在の `voxid-gui` では、2 つの独立した経路から 2D 波形一覧および設定配列へ意図しないチャンネル残留や混入が生じている。

第一の問題は、ノードエディタ上で入力ノードまたは出力ノードを削除しても、対応するトラックが中央ペインの 2D 波形一覧に残り続ける点である。
[ADR 0090](0090-off-device-mutes-only-not-removed.md) のデザイン原則により、グラフノード削除時に `config.inputs` と `config.outputs` からデバイス定義を自動削除してはならないが、UI 状態モデル `ChannelMixerState` がグラフノードの存在有無を持たないため、`visible_waveform_channels()` がノード削除済みのチャンネルまで描画対象に含めてしまう。

第二の問題は、`Assets` タブの一覧で音声アセットの `Play` ボタン（試聴）を押すたびに、設定配列 `config.inputs` へ新規の `OneShotAudio` 入力が永続追加される点である。
これにより、利用者が効果音や録音済みアセットを試し聞きしただけで左サイドバー、`config.toml`、および波形一覧に試聴専用チャンネルが蓄積し続ける。

一方で、[ADR 0063](0063-foley-waveform-editor-trim-and-eq.md) によって `AudioGraph` には設定非永続かつ録音タップへ混入しない専用のプレビュースロットがすでに実装されている。
そのため本 ADR では、グラフノードの有無を `ChannelMixerState::has_graph_node` として波形フィルタへ反映する仕様と、`Assets` 試聴を既存の非永続プレビュースロットへ切り替える仕様を定める。

## 調査した事項

`main` ブランチ（コミット `4049a76`）および `.worktrees/adr-proposals`（コミット `f4c20a3`）の関連コードと ADR を調査し、以下の事実を確かめた。

### 1. ノード削除、シェル状態同期、および波形一覧描画の現行実装

ノードエディタでのノード削除と `ChannelMixerState` への同期経路では、デバイス定義の保持と波形フィルタの間で情報が欠落している。

- `delete_selected_graph_target`（[interaction.rs#L514-L558](../../crates/voxid-gui/src/node_editor/interaction.rs#L514-L558)）は、`GraphSelectionTarget::GraphNode(id)` に対して `build_graph_after_node_delete_with_reconnect` を呼び出し、`StateAction::SetGraph` で `config.graph` だけを更新する。この際、`config.inputs` と `config.outputs` は [ADR 0090](0090-off-device-mutes-only-not-removed.md) の方針に従い削除されない。
- `sync_config_into_shell_state`（[bridge/mod.rs#L238-L395](../../crates/voxid-gui/src/bridge/mod.rs#L238-L395)）は、`config.inputs`（288〜334 行目）と `config.outputs`（343〜369 行目）を走査して `ChannelMixerState` を生成しているが、`config.graph` 上に対応する `GraphNodeKind::Input` または `GraphNodeKind::Output` ノードが存在するかを確認していない。
- `ChannelMixerState`（[ui_state/mod.rs#L68-L85](../../crates/voxid/src/ui_state/mod.rs#L68-L85)）は `id`、`name`、`direction`、`group_id`、`enabled`、`solo`、および DSP 値を保持するものの、グラフノードの有無を表すフィールドを持たない。
- `visible_waveform_channels()`（[ui_state/mod.rs#L958-L978](../../crates/voxid/src/ui_state/mod.rs#L958-L978)）は、`WaveformScope::All` で `self.channels` 全件を、`EnabledOnly` で `is_channel_effectively_enabled(c)` を、`SelectedOnly` で `selected_target` 一致チャンネルを返している。
- 波形ビュー描画（[waveform.rs#L1070-L1115](../../crates/voxid-gui/src/app/views/waveform.rs#L1070-L1115)）は、`self.state.visible_waveform_channels()` と `self.state.waveform_empty_state()`（[ui_state/mod.rs#L1039-L1051](../../crates/voxid/src/ui_state/mod.rs#L1039-L1051)）の戻り値に従ってトラックを描画する。
- なお、`ChannelMixerState` の構造体リテラルを直接構築する箇所は、`sync_config_into_shell_state` 内の 2 箇所（[bridge/mod.rs#L315, L354](../../crates/voxid-gui/src/bridge/mod.rs#L315-L354)）を除き、本番コードとテストを合わせて 6 箇所（合計 8 箇所）存在する（`crates/voxid/src/ui_state/mod.rs:1132`、`crates/voxid-gui/src/app/channels.rs:179`、`crates/voxid/tests/adr0004_ui_state.rs:20`、`crates/voxid/tests/adr0009_metering_and_preflight.rs:125`、`crates/voxid-gui/tests/adr0028_vertical_meters.rs:76`、`crates/voxid-gui/tests/adr0049_gui_clip.rs:9`）。

### 2. Assets 試聴と非永続プレビュースロットの現行実装

`Assets` タブの試聴機能は永続入力追加を用いている一方、`AudioGraph` とブリッジには非永続の試聴基盤がすでに存在する。

- `VoxidApp::toggle_asset_preview`（[driver_assets.rs#L1980-L2022](../../crates/voxid-gui/src/app/driver_assets.rs#L1980-L2022)）は、既存の再生停止に `BridgeEffect::StopFileSource` を呼び、対象パスの入力が `config.inputs` に無ければ `bridge.add_file_audio_input_from_asset(entry, None, Some(false))`（[bridge/assets.rs#L225-L252](../../crates/voxid-gui/src/bridge/assets.rs#L225-L252)）を呼んで新規 `OneShotAudio` 入力を永続追加した上で `trigger_one_shot` を実行している。
- アセット行の UI（[assets_sidebar.rs#L491-L563](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L491-L563)）と状態フィールド（[app/mod.rs#L390](../../crates/voxid-gui/src/app/mod.rs#L390)）は、`previewing_asset_input: Option<(String, String)>` の有無および先頭要素のアセット ID によって `asset-prev-{id}` ボタンの `"Play"` と `"Stop"` 表示を切り替えている。
- 一方、`AudioGraph`（[graph.rs#L329, L1763-L1800](../../crates/voxid/src/engine/graph.rs#L1763-L1800)）は `preview_slot: FilePlaybackSlot` を持ち、`EngineCommand::LoadPreviewClip` と `EngineCommand::StopPreview` を受けて録音タップの後に `monitor` バッファへ直接加算するため、`config.inputs`、出力バス、および録音ファイルへ一切混入しない。
- `GuiEngineBridge`（[bridge/assets.rs#L818-L879](../../crates/voxid-gui/src/bridge/assets.rs#L818-L879)）には、`decode_audio_file_for_editor`、`load_foley_preview_clip`、`stop_foley_preview`、および `is_foley_preview_playing` が実装されており、`BridgeEffect::StopFoleyPreview`（[actions.rs#L23, L216-L224](../../crates/voxid-gui/src/app/actions.rs#L216-L224)）もすでに存在する。
- ただし、`load_foley_preview_clip` と `stop_foley_preview` は `if let Some(rt) = &mut self.runtime` のみを対象としている。`IpcRequest`（[engine/mod.rs#L414-L564](../../crates/voxid/src/engine/mod.rs#L414-L564)）には `IpcRequest::SendCommand(EngineCommand)`（514 行目）が存在するものの、`EngineCommand::LoadPreviewClip` に `#[serde(skip)]`（385 行目）が付与されていてシリアライズできず、ブリッジ側も `self.runtime` 限定実装のため `RuntimeMode::AttachedClient` では IPC 転送できない。そのため、`RuntimeMode::AttachedClient` で `load_foley_preview_clip` をそのまま呼ぶと `Ok(())` を返して無音となるのが現行基盤の仕様である。

### 3. 関連 ADR および既存テストの制約

関連する既存 ADR とテストには、保持すべき原則と影響確認が必要な箇所がある。

- [ADR 0090](0090-off-device-mutes-only-not-removed.md) は、デバイスとノードの `OFF`（`enabled = false`）をミュートとして扱い、`remove_graph_node` 時に `config.inputs` と `config.outputs` を自動削除しないことを定めている。
- [ADR 0100](0100-enabled-only-waveform-excludes-muted-group.md) は、`WaveformScope::EnabledOnly` でグループ実効有効を判定する一方、`I3` で `All` 時は全登録チャンネルを、`SelectedOnly` 時は `selected_target` 一致チャンネルを返すとしている。
- [ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) は、`FileMissing` などの異常時に確認なくチャンネルを無効化または削除しない原則（178 行目）を定めている。
- 既存テスト [adr0070_gui_recorded_asset_sync.rs#L131-L140](../../crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs#L131-L140) は、`toggle_asset_preview(&entry)` 直後に `assert!(this.previewing_asset_input.is_some())` を検査し、続けて `add_asset_to_input(&entry, None)` で `state.channels.len()` が `+1` 増えることを検査している。また [adr0088_waveform_continuity.rs#L47](../../crates/voxid-gui/tests/adr0088_waveform_continuity.rs#L47) は `ALLOWED_STRUCTURAL_CALLERS` に `"add_file_audio_input_from_asset"` を含んでいる。

## 実装すること

### 1. `ChannelMixerState::has_graph_node` の追加と `sync_config_into_shell_state` での転記

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `ChannelMixerState` に `pub has_graph_node: bool` を追加し、生成時の既定値を `true` として扱う。
`ChannelMixerState` 構造体リテラルを直接構築する箇所のうち、`sync_config_into_shell_state` 内の 2 箇所を除く既存 6 箇所（`make_channel`、`app/channels.rs` のフォールバック経路、および既存テスト 4 ファイル）にも `has_graph_node: true` を補う（合計 8 箇所すべてを更新する）。

あわせて、[crates/voxid-gui/src/bridge/mod.rs](../../crates/voxid-gui/src/bridge/mod.rs) の `sync_config_into_shell_state` で `config.graph` の状態から `has_graph_node` を算出して転記する。
`config.graph` が `None`（レガシー構成やテスト構成）のときはすべての入力と出力に `has_graph_node: true` を設定する。
`config.graph` が `Some(graph)` のときは、入力には `graph.nodes.iter().any(|n| n.kind == GraphNodeKind::Input && n.device_id.as_deref() == Some(inp.id.as_str()))` の結果を、出力には `graph.nodes.iter().any(|n| n.kind == GraphNodeKind::Output && n.device_id.as_deref() == Some(out.id.as_str()))` の結果を設定する。

### 2. `visible_waveform_channels()` からのノード欠落チャンネル除外と既存原則の維持

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `visible_waveform_channels()` を更新し、`WaveformScope::All`、`WaveformScope::EnabledOnly`、および `WaveformScope::SelectedOnly` のすべての分岐で `c.has_graph_node` が `true` のチャンネルだけを残す。
これにより、`delete_selected_graph_target` や `edit::remove_graph_node` でエンドポイントノードを削除すると即座に波形一覧から対象トラックが消え、ノードエディタの `Undo` やノード再配置で対応ノードが戻ると波形一覧へ即座に復帰する。

この変更において、[ADR 0090](0090-off-device-mutes-only-not-removed.md) と [ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) の原則は完全に維持する。
すなわち、ノード削除時も `config.inputs` と `config.outputs` および左サイドバー一覧（`self.state.channels` / `filtered_channels()`）からデバイスを削除せず、デバイスまたはノードを `OFF`（`enabled = false`）にしただけでは `has_graph_node` は `true` のまま保つ。
同様に、`FileMissing` 発生時もチャンネルの無断削除や無断無効化を行わないため、ノードが残っている限り波形一覧や設定から消えない。

### 3. `toggle_asset_preview` の非永続プレビュースロット化

[crates/voxid-gui/src/app/driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs) の `VoxidApp::toggle_asset_preview` から、`add_file_audio_input_from_asset` による新規 `OneShotAudio` 入力の永続追加、既存入力への `trigger_one_shot` 混用、および `BridgeEffect::StopFileSource` 呼び出しを取り除く。
代わりに、既存の `decode_audio_file_for_editor`、`load_foley_preview_clip`、および `stop_foley_preview`（または `BridgeEffect::StopFoleyPreview`）による非永続プレビュースロットを使用する。

状態管理と操作遷移は次の規則に従う。

1. **試聴状態の保持型簡素化**: `VoxidApp::previewing_asset_input`（[app/mod.rs#L390](../../crates/voxid-gui/src/app/mod.rs#L390)）を `Option<String>`（現在試聴中の `entry.id` のみを保持）へ更新し、[assets_sidebar.rs#L491-L494](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L491-L494) の `is_previewing` 判定をこれに合わせて更新する。フィールド名自体は維持するため、[adr0070_gui_recorded_asset_sync.rs#L134](../../crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs#L134) の `is_some()` アサーションはそのまま機能する。
2. **停止および切替手順**: `toggle_asset_preview` 呼び出し時に `self.previewing_asset_input.take()` が `Some(prev_id)` であれば `self.dispatch_effect(BridgeEffect::StopFoleyPreview)` を実行する。`prev_id == entry.id` の場合は再生停止のみ行って終了する。
3. **再生開始手順**: 別のアセットまたは非試聴状態から開始する場合は、まず `bridge.mode() == RuntimeMode::AttachedClient` を検査する。`AttachedClient` の場合は `load_foley_preview_clip` を呼ばず、`self.previewing_asset_input = None` を維持したまま `self.last_error` に非対応案内（IPC 拡張対象外のためローカル再生モードでのみ試聴可能である旨）を設定し、`config.inputs` と `config.toml` を変更せず終了する。それ以外のモードでは、`self.foley_editor` 側の `preview_playing` 表示が `true` であれば `false` に揃えた上で、`bridge.decode_audio_file_for_editor(Path::new(&entry.path))` で 48 kHz ステレオへデコードし、`bridge.load_foley_preview_clip(clip, true)` を実行する。成功時のみ `self.previewing_asset_input = Some(entry.id.clone())` と `self.last_error = None` を設定し、デコード失敗や未対応環境エラー時は `self.previewing_asset_input = None` のまま `self.last_error` へエラーを記録し、`config.inputs` と `config.toml` を一切変更しない。
4. **`FoleyEditor` とのスロット共有整合**: `FoleyEditor` 側で `toggle_foley_editor_preview`（再生開始または停止）または `close_foley_editor_force`（`StopFoleyPreview`）を実行した際は `self.previewing_asset_input = None` にクリアし、同一 `preview_slot` を共有する双方の UI 表示が食い違わないようにする。

### 4. `ADR 0201` 増築防止チェックと既存 ADR との境界整理

[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節の増築防止チェック 3 項目に対する本 ADR の適合性は次のとおりである。

- **(1) 階層分類（`Primary` / `Studio` / `Diagnostics`）**: 新規 UI 要素の追加がないため該当しない（既存の波形リスト描画フィルタおよび既存の `asset-prev-{id}` ボタンの内部動作だけを変更する）。
- **(2) 対象リージョンの常時表示上限**: 新規のボタン、トグル、タブ、バッジ、およびモーダルを追加しないため（**UI 要素追加 0 件**）、いずれの `UiRegionId`（`WaveformToolbar`、`SidebarHeader` 等）の常時表示対話要素数も増加せず上限を超えない。
- **(3) 超過時の収容先または削減・折りたたみ**: 上限超過がないため該当しない（試聴失敗および `AttachedClient` 非対応案内も既存の `last_error` 表示領域を用い、新規バナーやモーダルを追加しない）。

既存 ADR との境界とステータス整合方針は次のとおりとする。
[ADR 0090](0090-off-device-mutes-only-not-removed.md)（`accepted`）および [ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md)（`superseded-pending`）とは完全に整合し、改定は不要である。
[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md)（`accepted-pending`）、[ADR 0063](0063-foley-waveform-editor-trim-and-eq.md)（`accepted`）、および [ADR 0070](0070-register-recorded-audio-into-assets.md)（`accepted`）が定めるアセット試聴と `+` 追加の契約は本 ADR の非永続プレビュースロット化によっても満たされるため、これらのステータス変更は不要である（`add_file_audio_input_from_asset` は `+` ボタンおよびドラッグ＆ドロップ追加専用として存続する）。
一方、[ADR 0100](0100-enabled-only-waveform-excludes-muted-group.md)（`accepted`）は `I1` と `I3` で `visible_waveform_channels()` の返却対象に `has_graph_node` 条件を含んでいないため、本 ADR の実装完了時に [ADR 0100](0100-enabled-only-waveform-excludes-muted-group.md) のステータス行を `Status: superseded [{"part":"不変条件 / I1, I3（visible_waveform_channels に !c.has_graph_node の除外条件を追加）","by":["docs/adr/0205-waveform-excludes-removed-graph-nodes-and-nonpersistent-preview.md"],"kind":"supplement"}]` へ更新する（関連元である [ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) `I7` および [ADR 0071](0071-move-enabled-only-toggle-above-waveform.md) `I3` も同様に `has_graph_node == true` を前提条件として補完される）。
なお、本提案起案時点では `.worktrees/adr-proposals/docs/adr/` の既存 ADR ファイルは変更しない。

## 実装しないこと

本 ADR のスコープを明確にするため、次の事項は実装しない。

- ノード削除時の `config.inputs`、`config.outputs`、および `ChannelGroup::member_ids` からの自動削除（[ADR 0090](0090-off-device-mutes-only-not-removed.md) を維持するため）。
- `FileMissing` 発生時の無断チャンネル無効化または削除（[ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) を維持するため）。
- `WaveformEmptyState` の新規バリアント追加（既存の `NoDevicesConfigured`、`NoEnabledChannels`、`NoSelectedChannel` をそのまま用いる）。
- `IpcRequest` へのプレビュー音声 PCM 転送コマンド追加（または `EngineCommand::LoadPreviewClip` の `#[serde(skip)]` 解除）による `RuntimeMode::AttachedClient` 向けプレビュー音声送出（`toggle_asset_preview` では `bridge.mode() == RuntimeMode::AttachedClient` を検査して `previewing_asset_input = None` を維持したまま `last_error` に非対応案内を出し、IPC 拡張による `AttachedClient` 対応は別 ADR で扱う）。
- オーディオ再生の自然終了をポーリング監視して `previewing_asset_input` を自動クリアするタイマー機構の追加（無音環境や短尺ファイルでの誤判定を避け、明示操作と相互排他クリアで整合を保つ）。

## 型とデータ構造

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `ChannelMixerState` および [crates/voxid-gui/src/app/mod.rs](../../crates/voxid-gui/src/app/mod.rs) の `VoxidApp::previewing_asset_input` を次のように変更する。

```rust
// crates/voxid/src/ui_state/mod.rs
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelMixerState {
    pub id: ChannelId,
    pub name: String,
    pub direction: IoDirection,
    pub group_id: Option<GroupId>,
    pub enabled: bool,
    /// Whether a corresponding `GraphNodeKind::Input` or `Output` node exists
    /// in `config.graph` (defaults to `true` when `config.graph` is `None`, ADR 0205).
    pub has_graph_node: bool,
    pub solo: bool,
    /// Allowed range: -60.0 to 12.0 dB.
    pub gain_db: f32,
    /// Allowed range: -1.0 (L) to 1.0 (R).
    pub pan: f32,
    /// Allowed range: 0.0 to 500.0 ms.
    pub delay_ms: f32,
    pub phase_inverted: bool,
    pub conversion_bypass: bool,
    pub channel_mode: InputChannelMode,
    pub bus_sends: Vec<BusSend>,
}

// crates/voxid-gui/src/app/mod.rs
pub struct VoxidApp {
    // ...
    /// Asset ID currently loaded for non-persistent preview in the preview slot (ADR 0205).
    pub previewing_asset_input: Option<String>,
    // ...
}
```

## 不変条件

- `I1`: `sync_config_into_shell_state` は、`config.graph` が `None` のときすべての `ChannelMixerState` に `has_graph_node == true` を設定し、`Some(graph)` のときは `graph.nodes` に対応する `GraphNodeKind::Input`（入力時）または `GraphNodeKind::Output`（出力時）で `device_id == Some(id)` のノードが存在する場合に限り `has_graph_node == true`、存在しない場合に `has_graph_node == false` を設定し、デバイスおよびノードの `enabled` 値や `FileMissing` の有無に関わらず `config.inputs` と `config.outputs` を変更しない。
- `I2`: `visible_waveform_channels()` は、`WaveformScope::All`、`WaveformScope::EnabledOnly`、および `WaveformScope::SelectedOnly` のいずれにおいても `c.has_graph_node == true` を満たすチャンネルだけを返し、ノード削除済み（`has_graph_node == false`）のチャンネルを含めない一方、左サイドバー（`self.state.channels` および `filtered_channels()`）からは除外しない。
- `I3`: `VoxidApp::toggle_asset_preview` を任意の回数呼び出しても、`config.inputs`、`config.outputs`、`config.graph`、`state.channels`、および保存済み `config.toml` の要素数と内容は一切変化せず、`OneShotAudio` 入力が新規追加されない。
- `I4`: `VoxidApp::toggle_asset_preview` による再生開始は、`bridge.mode() == RuntimeMode::AttachedClient` のとき `load_foley_preview_clip` を呼ばずに `previewing_asset_input == None` を維持したまま `last_error.is_some()` の非対応案内を出し、それ以外のモードでは `load_foley_preview_clip` を用いて非永続プレビュースロットを自動再生してデコード失敗時は `previewing_asset_input == None` かつ `last_error.is_some()` とする。同一アセットの再押下、`FoleyEditor` のプレビュー開始・停止、または `close_foley_editor_force` 時は `stop_foley_preview` と `previewing_asset_input = None` により試聴状態を相互排他に解除する。

境界の入力と期待する振る舞いを次の表に示す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `config.graph == None` で入力 1 件と出力 1 件を `sync_config_into_shell_state` へ渡す | 両チャンネルとも `has_graph_node == true` となり、`WaveformScope::All` で 2 件が返る | `I1, I2` |
| `config.graph == Some` で `in-1` に対応するノードを `delete_selected_graph_target` で削除 | `config.inputs` と `state.channels` には `in-1` が残るが `has_graph_node == false` となり、`All` / `EnabledOnly` / `SelectedOnly` のすべてで `visible_waveform_channels()` から除外される | `I1, I2` |
| 削除直後に `undo_config()` またはノード再配置を実行 | `in-1` の `has_graph_node` が `true` に戻り、`visible_waveform_channels()` に即座に復帰する | `I1, I2` |
| `in-1` のノードを残したまま `enabled = false`（[ADR 0090](0090-off-device-mutes-only-not-removed.md)）または `FileMissing`（[ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md)）状態にする | `has_graph_node == true` が維持され、`WaveformScope::All` の波形一覧および設定配列に残る | `I1, I2` |
| 登録済み全チャンネルのノードを削除し、`visible_waveform_channels()` が空になる | `visible_waveform_channels().is_empty() == true` となり、`waveform_empty_state()` が `WaveformScope::All` で `NoDevicesConfigured`、`EnabledOnly` で `NoEnabledChannels`、`SelectedOnly` で `NoSelectedChannel` を返してパニックしない | `I2` |
| `Assets` タブで未登録 WAV に対し `toggle_asset_preview` を再生→別アセット切替→再押下停止の順で実行 | 再生時は `previewing_asset_input == Some(id)` かつ録音タップ非混入のプレビュースロットが有効になり、停止時は `None` に戻り、全操作を通じて `config.inputs` と `config.toml` は不変である | `I3, I4` |
| `Assets` 試聴中（`previewing_asset_input == Some(id)`）に `toggle_foley_editor_preview` または `close_foley_editor_force` を実行、または `FoleyEditor` 試聴中に `toggle_asset_preview` を実行 | 先行側の状態（`previewing_asset_input` または `foley_editor.preview_playing`）が相互排他に解除され、双方のプレビュー表示が競合しない | `I4` |
| `bridge.mode() == RuntimeMode::AttachedClient` で `toggle_asset_preview` を実行 | `load_foley_preview_clip` を呼ばずに `previewing_asset_input == None` を維持し、`last_error` に非対応案内（IPC 拡張対象外）を設定して `config.inputs` と `config.toml` を変更しない | `I3, I4` |
| 欠損または破損 WAV エントリに対し `toggle_asset_preview` を実行 | `previewing_asset_input` は `None`、`last_error` は `Some` になり、`config.inputs` と既存再生中チャンネルに影響しない | `I3, I4` |

## 受けいれ条件

- `A1`: ノードエディタで入力または出力のエンドポイントノードを削除したとき、そのチャンネルは左サイドバーおよび `config.toml` に残りつつ 2D 波形一覧から即座に消え、`Undo` またはノード再配置で波形一覧に復帰し、かつデバイス `OFF` や `FileMissing` では波形一覧や設定から消えない。
- `A2`: `Assets` タブの `Play` / `Stop` ボタンで音声アセットを試聴しても、`config.inputs`、左サイドバー、波形一覧、および `config.toml` に新規 `OneShotAudio` チャンネルが追加されず、`load_foley_preview_clip` と `stop_foley_preview` で再生と停止が切り替わる（`RuntimeMode::AttachedClient` 時は再生せず `previewing_asset_input = None` を維持して `last_error` に非対応案内を出す）。
- `A3`: 既存テストの影響箇所の更新および新規テスト `adr0205_*` の追加を含め、`cargo test -p voxid` と `cargo test -p voxid-gui` がすべてパスする。

## テスト設計

### 1. 単体テスト（`crates/voxid/src/ui_state/mod.rs`）

`crates/voxid/src/ui_state/mod.rs` の `#[cfg(test)]` モジュールに次のテストを追加する。

- `adr0205_i2_visible_waveform_channels_excludes_missing_graph_node`: `has_graph_node = true` のチャンネルと `has_graph_node = false` のチャンネル（個別 `enabled = true`、`enabled = false`、グループ所属あり）を用意し、`WaveformScope::All`、`EnabledOnly`、`SelectedOnly`（単体選択およびグループ選択）のすべてで `!c.has_graph_node` のチャンネルが `visible_waveform_channels()` から除外される一方、`self.channels` と `filtered_channels()` には残ること、さらに `has_graph_node = true` への復帰で再び含まれること、および全件除外時の `waveform_empty_state()` のスコープ別戻り値を検証する（`I2`）。

### 2. GUI 結合テスト（`crates/voxid-gui/tests/adr0205_waveform_and_preview.rs`）

GPUI `VisualTestContext` および `GuiEngineBridge` を用いる新規テストファイルを作成する。

- `adr0205_i1_sync_config_into_shell_state_sets_has_graph_node`: `config.graph == None` 時に全チャンネルへ `has_graph_node == true` が転記されること、`Some(graph)` 時にノード削除済みデバイスのみ `false` となること、ならびに `enabled == false`（[ADR 0090](0090-off-device-mutes-only-not-removed.md)）とファイル欠損相当の `LoopAudio` 入力（[ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md)）はノードが残る限り `has_graph_node == true` を維持することを検証する（`I1`）。
- `adr0205_i1_i2_a1_node_delete_excludes_from_waveform_and_undo_restores`: `VoxidApp` 上で `delete_selected_graph_target` により入力ノードおよび出力ノードを削除すると、`desired_config.inputs` / `outputs` と左サイドバーは維持されたまま `visible_waveform_channels()`（`All`、`EnabledOnly`、`SelectedOnly`）から除外され、`undo_config()` で波形一覧へ復帰すること、さらにノードを残したまま `apply_channel_enabled(..., false)` を実行しても `WaveformScope::All` の波形一覧から除外されないことを検証する（`I1, I2, A1`）。
- `adr0205_i3_i4_a2_asset_preview_uses_nonpersistent_slot_without_adding_input`: `VoxidApp` で `Assets` タブの有効 WAV エントリに対し `toggle_asset_preview` で再生開始、別 WAV エントリへ切替、同一エントリ再押下で停止、`FoleyEditor` の `toggle_foley_editor_preview` / `close_foley_editor_force` との相互排他、欠損 WAV エントリへの試聴失敗、および `RuntimeMode::AttachedClient` での試聴非対応案内を実行する。オーディオドライバの非同期スレッド進捗に依存する `bridge.is_foley_preview_playing()` の直接アサートはフレーキーになるため避け、全操作を通じて `desired_config.inputs`、`desired_config.graph`、`state.channels`、および保存済み `config.toml` が変化しないこと、`previewing_asset_input` / `foley_editor.preview_playing` の状態遷移と `last_error` の遷移、ならびに `load_foley_preview_clip` / `stop_foley_preview` による `EngineCommand::LoadPreviewClip` / `StopPreview` の無エラー受理（確定検証が必要な場合は `AudioGraph::process_block` 等でコマンドを確定消化した後のプレビュースロット状態）を検証する（`I3, I4, A2`）。

### 3. 既存テストへの影響確認と更新計画

本 ADR の実装時に確認および最小更新が必要な既存箇所は次のとおりである。

- `ChannelMixerState` フィールド追加に伴う構造体リテラル更新（`sync_config_into_shell_state` 内の 2 箇所を除く既存 6 箇所へ `has_graph_node: true` を追記し、合計 8 箇所を更新）: `crates/voxid/src/ui_state/mod.rs:1132`、`crates/voxid-gui/src/app/channels.rs:179`、`crates/voxid/tests/adr0004_ui_state.rs:20`、`crates/voxid/tests/adr0009_metering_and_preflight.rs:125`、`crates/voxid-gui/tests/adr0028_vertical_meters.rs:76`、`crates/voxid-gui/tests/adr0049_gui_clip.rs:9`。
- `crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs:132-140`: `toggle_asset_preview(&entry)` の後に `assert!(this.previewing_asset_input.is_some())` と `add_asset_to_input(&entry, None)` による `channels.len()` の `+1` 増加を検証している。`previewing_asset_input` のフィールド名を維持したまま `Option<String>` へ変更すればコンパイルが通り、さらに `toggle_asset_preview` が `channels` を増やさなくなるため後続の `inputs_before + 1` 検証もより純粋に成立する。
- `crates/voxid-gui/tests/adr0088_waveform_continuity.rs:47`: `ALLOWED_STRUCTURAL_CALLERS` の `"add_file_audio_input_from_asset"` は `+` 追加や D&D で引き続き使用するため維持する（変更不要）。
- `crates/voxid-gui/tests/adr0100_enabled_only_muted_group.rs` および `crates/voxid-gui/tests/adr0109_sync_device_enabled.rs`: それぞれ `config.graph == None` またはノード存在状態で波形一覧を検証しているため既存期待動作のまま通過する。

### 4. 手動確認

デスクトップ版 `voxid-gui` を起動し、入力チャンネルと出力バスをノードエディタに配置した状態で一方のノードを選択削除したとき、左サイドバーには残ったまま 2D 波形ペインから該当トラックが即座に消え、`Cmd/Ctrl+Z` の `Undo` で波形へ復帰することを確認する（`A1`）。
続いて `Assets` タブで未登録の効果音または録音済み WAV の `Play` を押して試聴し、`Stop` で停止した後も左サイドバーの `Devices` 一覧、波形一覧、および `config.toml` に新規チャンネルが増えないことを確認する（`A2`）。

## トレードオフ

第一に、`ChannelMixerState` へ `has_graph_node: bool` を追加する設計では、`sync_config_into_shell_state` 内の 2 箇所を除く既存 6 箇所（合計 8 箇所）の構造体リテラルへのフィールド追記が必要になる。
しかし、波形描画時に `visible_waveform_channels()` へ毎回 `AudioGraphConfig` を参照渡して結合する方式と比べると、UI 状態モデル `VoxidShellState` の単体テスト容易性と既存メソッドシグネチャを保てるため、設計の単純さが上回る。

第二に、`VoxidApp::previewing_asset_input` の型を `Option<String>` へ変更しつつフィールド名を維持し、再生終了のタイマーポーリング自動クリアを行わない設計とした。
これにより、短い効果音の末尾到達後に `"Stop"` 表示が自動では戻らない場合がある一方、オーディオドライバを持たないテスト環境や長尺でないテスト用 WAV でタイミング依存のフレーキーな失敗が起きず、既存の [adr0070_gui_recorded_asset_sync.rs#L134](../../crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs#L134) との互換性も保てる。

第三に、`AttachedClient` モードでの試聴は、既存の `load_foley_preview_clip` が `self.runtime` のみを対象とする制約を受け入れ、`last_error` に非対応案内（IPC 拡張対象外）を出して `previewing_asset_input = None` を維持する方針とした。
これにより、標準起動のデーモン接続構成では試聴再生が行われないものの、無音のまま `"Stop"` 表示になる誤認を防ぎつつ、デーモン IPC 拡張が必要になった段階で別 ADR として独立に設計できる。

## 参考文献

- [ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
- [ADR 0019: 音声アセット一覧ブラウザとドラッグ＆ドロップによる入力追加およびループ再生統合](0019-audio-asset-browser-and-drag-to-input.md)
- [ADR 0063: フォーリー録音済み音声の波形エディタとトリムおよびオフライン EQ 書き出し](0063-foley-waveform-editor-trim-and-eq.md)
- [ADR 0070: REC 録音音声の自動アセット登録と Recorded 一覧への即時反映](0070-register-recorded-audio-into-assets.md)
- [ADR 0071: Enabled Only トグルの波形ペイン上部への移動と波形スコープ統合](0071-move-enabled-only-toggle-above-waveform.md)
- [ADR 0090: デザイン原則: デバイス OFF（enabled = false）は削除ではなくミュートとして扱い Recording Target から除外しない](0090-off-device-mutes-only-not-removed.md)
- [ADR 0100: Enabled Only 時の波形リストからのミュート済みグループ除外](0100-enabled-only-waveform-excludes-muted-group.md)
- [ADR 0197: 非 IT ユーザー向けの DEGRADED 診断表示とワンクリック復旧アクションおよびトップバー発見性改善](0197-human-readable-degraded-diagnosis-and-recovery-actions.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
