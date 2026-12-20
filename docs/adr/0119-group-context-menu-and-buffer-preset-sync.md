# ADR 0119: ノードエディタのグループコンテキストメニュー追加とバッファプリセット選択表示の同期

Status: superseded [{"part":"型とデータ構造 / GROUP_CONTEXT_MENU_HEIGHT","by":["docs/adr/0206-node-editor-context-menu-flip-and-dynamic-height.md"],"kind":"supplement","note":"項目寸法定数からの算出値（278.0 px）へ更新"}]

## 文脈

現行のノードエディタには、ノード右クリック時の `node-context-menu` とエッジ右クリック時の `edge-context-menu` が実装されている。
しかし、グループ枠（`node-group-frame-{id}`）に対する右クリックハンドラが存在せず、グループに対する編集、有効化と無効化、グループ解除の操作をコンテキストメニューから直接実行できない。

一方、波形ツールバーのバッファサイズプリセット（`Buf: 64 | 128 | 256 | 512`）では、現在選択中のプリセット判定に `self.state.audio_status.block_size_frames` のみを使用している。
そのため、オーディオデバイスが設定値と異なる `actual_buffer_frames` を報告したとき、設定済みのプリセットではなく実測値に近い別のプリセットがハイライトされたり、設定値と実測値が食い違った状態で同じプリセットを再適用できなくなったりする事象が生じる。

本 ADR では、グループ枠の右クリックから開く `group-context-menu` の状態管理、開閉条件、およびメニュー項目を定める。
あわせて、バッファプリセットのアクティブ判定基準と `apply_buffer_frames` の短絡条件を改め、設定値と実測値の乖離時にも正しく表示と再適用が行える仕様を定める。

## 調査した事項

`adr-proposals`（コミット `192e8b3`）の [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) を調査し、以下の事実を確認した。

### 1. グループ枠とコンテキストメニューの現状

- **`VoxidApp` のコンテキストメニュー状態**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1120-L1121) には `node_context_menu: Option<(String, f32, f32)>` と `edge_context_menu: Option<(GraphPortRef, GraphPortRef, f32, f32)>` があり、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1461-L1462) で `None` に初期化されているが、グループ用の状態フィールドは存在しない。
- **グループ枠のマウスイベント**: `node-group-frame-{id}`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2762-L2805)）には `MouseButton::Left` のハンドラのみがあり、`MouseButton::Right` のハンドラが存在しない。左クリック時は `cx.stop_propagation()`、`this.dismiss_tooltip()`、`this.node_context_menu = None`、および `this.select_graph_group_on_left_click(&gid_sel)` を呼んでいる。
- **ノードのコンテキストメニュー実装**: ノード右クリック（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2958-L2977)）は `cx.stop_propagation()` と `this.dismiss_tooltip()` の後、`canvas_bounds` と `graph_canvas_origin` を用いて `clamp_context_menu_position` で座標をクランプし、`node-context-menu`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L3084-L3205)）を描画している。
- **グループ操作メソッド**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2021-L2075) に `set_node_group_enabled_with_undo(&mut self, group_id: &str, enabled: bool) -> bool` と `ungroup_node_group_with_undo(&mut self, group_id: &str) -> bool` が実装されている。
- **メニューのクリア経路**: キャンバスの左右クリック（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2533-L2574)）および `clear_graph_selection`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1408-L1415)）は `node_context_menu` と `edge_context_menu` を `None` に戻している。一方、ノードの左クリック（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2930-L2939)）と右クリック（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2958-L2977)）、および `app.rs` の `"escape"` キー処理（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L10751-L10770)）にはグループメニューのクリア処理がまだない。

### 2. バッファプリセットと切替処理の現状

- **アクティブプリセットの判定**: `waveform_toolbar`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L9276)）は `let current_frames = self.state.audio_status.block_size_frames;` を参照し、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L9416-L9417) で `current_frames == preset` によりアクティブ表示を判定している。
- **非同期切替中のターゲット保持**: `VoxidApp` は `buffer_switch_target_frames: Option<u32>`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1145)）を持ち、[ADR 0087](0087-nonblocking-buffer-frame-switch.md) に従う非同期切替の開始時（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4470)）にターゲット値を設定し、`poll_buffer_switch`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4485-L4534)）の完了時または中断時に `None` へ戻している。
- **`apply_buffer_frames` の短絡条件**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4436-L4438) は `if bridge.config().audio.buffer_frames == buffer_frames { return; }` のみで早期リターンしているため、`config` と実行中の `audio_status.block_size_frames` が一致していない場合でも同一プリセットへの再適用が行われない。

## 実装すること

### 1. グループコンテキストメニュー（`group-context-menu`）

`VoxidApp` にグループ専用のコンテキストメニュー状態を追加し、グループ枠の右クリック操作でグループ単位の操作メニューを開閉できるようにする。

1. **状態フィールドの追加**: `VoxidApp` に `pub(crate) group_context_menu: Option<(String, f32, f32)>` を追加し、初期化時に `None` を設定する。
2. **右クリックによるメニュー表示**: `node-group-frame-{id}` に `MouseButton::Right` の `on_mouse_down` ハンドラを追加する。ハンドラは `cx.stop_propagation()` と `this.dismiss_tooltip()` を呼び、`this.node_context_menu = None` と `this.edge_context_menu = None` で他メニューを閉じたうえで `this.select_graph_group_on_left_click(&gid)` を実行し、`canvas_bounds` と `graph_canvas_origin` を用いて `clamp_context_menu_position` で座標をクランプして `this.group_context_menu = Some((gid, cx_pos, cy_pos))` を設定する。
3. **メニューの描画と項目**: `self.group_context_menu` が `Some((ctx_group_id, mx, my))` で対象グループが `graph.node_groups` に存在するとき、`div().id("group-context-menu")` を `(mx, my)` に描画する。メニュー内には左クリック伝播を止める `on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())` を設定し、以下の 3 項目を配置する。
   - `ctx-group-edit`: ラベル `"Edit Group"` のボタン。クリック時に `this.select_graph_group_on_left_click(&id_edit)` を呼んでグループを選択し、`this.state.right_pane_collapsed = false` と `this.persist_ui_layout()` で右ペインインスペクタを開き、`this.group_context_menu = None` を設定する。
   - `ctx-group-enable`: グループが有効なときは `"Disable Group"`、無効なときは `"Enable Group"` を表示するボタン。クリック時に `this.set_node_group_enabled_with_undo(&id_en, !cur_enabled)` を実行し、`this.group_context_menu = None` を設定する。
   - `ctx-group-ungroup`: ラベル `"Ungroup"` の破壊的操作ボタン。クリック時に `this.ungroup_node_group_with_undo(&id_ungroup)` を実行し、`this.group_context_menu = None` を設定する。
4. **メニューの自動クローズ**: キャンバスの左クリックと右クリック、ノードカードの左クリックと右クリック、グループ枠の左クリック、`clear_graph_selection()`、および `app.rs` の `"escape"` キー押下時に `group_context_menu` を `None` にクリアする。あわせてグループ左クリック時には `edge_context_menu` も `None` にクリアし、ノード左右クリック時には `edge_context_menu` と `group_context_menu` の両方を整合的にクリアする。

### 2. バッファプリセット選択表示と再適用判定の同期

`waveform_toolbar` のアクティブプリセット判定と `apply_buffer_frames` の短絡条件を、`buffer_frames` の設定値と切替中ターゲット値に同期させる。

1. **アクティブプリセット判定の変更**: `waveform_toolbar` 内の `current_frames` を、以下の優先順位で決定する。
   - `self.buffer_switch_target_frames` が `Some(frames)` であればその値。
   - 次に `self.bridge.as_ref()` が存在すれば `bridge.config().audio.buffer_frames`。
   - `bridge` が `None` の場合のみ `self.state.audio_status.block_size_frames` にフォールバックする。
   これにより、ハードウェアが報告する `actual_buffer_frames` が設定値と異なっていても、別のプリセットが誤ってハイライトされない。
2. **`apply_buffer_frames` の短絡条件変更**: `apply_buffer_frames` 内の早期リターン条件を、`bridge.config().audio.buffer_frames == buffer_frames && self.state.audio_status.block_size_frames == buffer_frames` の両方の一致に変更する。これにより、`config` 上の `buffer_frames` と実行中の `audio_status.block_size_frames` が異なるときは、現在設定中のプリセットボタンをクリックして再適用できる。

## 実装しないこと

- グループコンテキストメニューへのグループ新規作成、グループ複製、グループ名インラインリネーム機能の追加。
- ノード右クリックメニュー（`node-context-menu`）およびエッジ右クリックメニュー（`edge-context-menu`）の項目構成の変更。
- オーディオドライバまたはバックエンドが報告する `actual_buffer_frames` の算出ロジック自体の変更。
- `BUFFER_FRAME_PRESETS` のプリセット値一覧（`64 | 128 | 256 | 512`）の変更。

## 型とデータ構造

永続化される設定型は変更しない。
[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` と [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の定数へ以下を追加する。

```rust
// crates/voxid-gui/src/app.rs (VoxidApp)
pub(crate) group_context_menu: Option<(String, f32, f32)>,

// crates/voxid-gui/src/node_editor.rs
const GROUP_CONTEXT_MENU_WIDTH: f32 = 156.0;
const GROUP_CONTEXT_MENU_HEIGHT: f32 = 112.0;
```

## 不変条件

- `I1`: `node-group-frame-{id}` を右クリックしたとき、`group_context_menu` は `Some((id, cx_pos, cy_pos))` かつ `cx_pos` と `cy_pos` は `clamp_context_menu_position` によりキャンバス境界内に収まり、`node_context_menu` と `edge_context_menu` は `None` で、`selected_graph_group` は `Some(id)` である。
- `I2`: `ctx-group-edit`、`ctx-group-enable`、または `ctx-group-ungroup` のいずれかを実行したとき、対応する状態変更（選択と右ペイン展開、グループ有効状態の反転、またはグループ解除）が適用され、`group_context_menu` は `None` になる。
- `I3`: キャンバスの左右クリック、ノードカードの左右クリック、グループ枠の左クリック、または `escape` キー入力が発生したとき、`group_context_menu` は常に `None` になる。
- `I4`: `waveform_toolbar` のアクティブプリセット値 `current_frames` は、`buffer_switch_target_frames` が `Some(t)` なら `t`、そうでなく `bridge` が `Some(b)` なら `b.config().audio.buffer_frames`、`bridge` が `None` なら `state.audio_status.block_size_frames` に常に一致する。
- `I5`: `apply_buffer_frames(n)` は、`is_buffer_switch_in_progress()` が偽かつ `n` が有効な場合に、`bridge.config().audio.buffer_frames == n && state.audio_status.block_size_frames == n` のときのみエンジンへの切替要求を行わずに短絡する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| キャンバス端付近で `node-group-frame-grp-1` を右クリック | `group_context_menu` がキャンバス内にクランプされ、他メニューが閉じ、`grp-1` が選択される | `I1` |
| `group-context-menu` 表示中に `ctx-group-edit` をクリック | `selected_graph_group == Some("grp-1")`、`right_pane_collapsed == false`、`group_context_menu == None` | `I2` |
| `group-context-menu` 表示中に `escape` キーまたはキャンバス左クリック | `group_context_menu == None` | `I3` |
| `bridge.config().audio.buffer_frames == 256` かつ `actual_buffer_frames == 512`（切替中なし） | `waveform_toolbar` で `256` のみがアクティブ判定され、`512` は非アクティブ | `I4` |
| `bridge.config().audio.buffer_frames == 256` かつ `block_size_frames == 512` で `apply_buffer_frames(256)` | 短絡せず切替処理が実行される | `I5` |
| `bridge.config().audio.buffer_frames == 256` かつ `block_size_frames == 256` で `apply_buffer_frames(256)` | エンジンへ切替要求を出さず短絡する | `I5` |

## 受けいれ条件

- `A1`: ノードエディタで任意のグループ枠を右クリックすると `group-context-menu` が開き、`ctx-group-edit`（`"Edit Group"`）、`ctx-group-enable`（`"Disable Group"` または `"Enable Group"`）、`ctx-group-ungroup`（`"Ungroup"`）が表示されて動作する。
- `A2`: `group-context-menu` が開いている状態で、メニュー外（キャンバス、ノード、グループ枠の左クリック、または `escape` キー）を操作するとメニューが閉じる。
- `A3`: オーディオデバイスが設定値と異なる実測バッファサイズを報告している場合でも、`waveform_toolbar` の `Buf:` プリセットは設定値（切替中はターゲット値）をハイライトし、設定値と同じプリセットをクリックして再適用できる。

## テスト設計

GPUI の `TestAppContext` を用いたユニットテストおよび UI 結合テストとして、不変条件 `I1` から `I5` を検証する。

- `adr0119_i1_group_right_click_opens_clamped_menu_and_clears_others`: グループ枠の右クリック位置をキャンバス境界外寄りに設定し、`group_context_menu` の座標クランプ、`node_context_menu` と `edge_context_menu` のクリア、および `selected_graph_group` の選択を確認する。
- `adr0119_i2_group_context_menu_actions_update_state_and_close`: `ctx-group-edit`、`ctx-group-enable`、`ctx-group-ungroup` の各アクションで右ペイン展開、有効状態反転、グループ解除が行われ、`group_context_menu` が `None` に戻ることを確認する。
- `adr0119_i3_group_context_menu_clears_on_clicks_and_escape`: キャンバスクリック、ノードクリック、グループ左クリック、`clear_graph_selection`、および `escape` キーで `group_context_menu` が `None` になることを確認する。
- `adr0119_i4_waveform_toolbar_active_preset_uses_target_or_config`: `buffer_switch_target_frames`、`bridge.config().audio.buffer_frames`、`state.audio_status.block_size_frames` の組み合わせを変え、`current_frames` の選択優先順位を確認する。
- `adr0119_i5_apply_buffer_frames_short_circuits_only_when_config_and_status_match`: `config` の `buffer_frames` と `audio_status.block_size_frames` が一致するときだけ短絡し、片方が異なる場合は切替処理が走ることを確認する。

## トレードオフ

- グループ右クリック時に `select_graph_group_on_left_click` を用いてグループを選択状態にするため、右クリック直後から右ペインインスペクタの対象もそのグループへ切り替わる。選択を変えずにメニューだけを開く設計も可能であるが、既存の `node-context-menu`（右クリックで `select_graph_node_on_right_click` を呼ぶ）と操作感を揃えるため選択を伴う方式を採用する。
- `apply_buffer_frames` で `config` と `block_size_frames` の両方が一致する場合のみ短絡するため、ハードウェア側が常に別のフレーム数を強制する環境では同じプリセットを何度でも再試行できる一方、再試行のたびにエンジン再設定のコストが発生する。ただし、これはユーザーが明示的にプリセットボタンをクリックしたときのみ発生するため許容できる。

## 参考文献

- [ADR 0087: 非ブロッキングなバッファフレーム数切替](0087-nonblocking-buffer-frame-switch.md)
