# ADR 0032: サイドバーのチャンネルコンテキストメニューとダブルクリックによるインライン名前変更

Status: accepted-pending

## 文脈

[ADR 0012](0012-gui-drag-group-and-device-rename.md) により、Voxid の GPUI サイドバーは入力・出力チャンネル行（`ch-row-{cid}`）およびグループ行（`group-row-{gid}`）を表示し、`InlineRenameState` と `render_inline_rename_row` を用いてチャンネルおよびグループの名前をインライン編集できるようになった。

しかし、現在の [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) では、サイドバー上のチャンネル（`ChannelMixerState`）の名前変更は下部のインスペクタにある独立した `Rename` ボタン（`insp-rename-dev`）またはインスペクタタイトル（`insp-title-dev`）のダブルクリックからしか開始できない。また、サイドバーのチャンネル行には右クリックによるコンテキストメニューが存在せず、有効化・ミュート・ソロ・モニター・名前変更・削除といった操作をカーソル位置から即座に呼び出せない。

利用者がインスペクタへ視線やポインタを移動させずにサイドバー上でチャンネル操作と名前変更を完結できるようにするため、サイドバーチャンネルの右クリックコンテキストメニューと、サイドバーのチャンネル名・グループ名ラベルのダブルクリックによるインライン名前変更を定義する。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_channel_row`（3617〜3755 行目付近）は `ch-row-{cid}` を描画し、左クリック（`on_click`）による `select_target(SelectionTarget::Channel(cid))`、`on_drag` によるドラッグ開始、`small_toggle` による `ON`（`apply_channel_enabled`）・`S`（`apply_channel_solo`、入力のみ）・`MON`（`apply_output_monitor`、出力のみ）、および `ch-del-{cid}`（`request_delete_channel_consent`）を持つが、`MouseButton::Right` のハンドラを持たない。
- 同メソッド内のチャンネル名ラベル（3678〜3686 行目）は静的な `div()` であり、要素 ID やクリックハンドラを持たない。同様に `group-row-{gid}`（2232〜2273 行目）のグループ名ラベルも静的な `div()` として描画されている。
- 同ファイルの `begin_inline_rename`（1509〜1529 行目）は `SelectionTarget::Channel(cid)` または `SelectionTarget::Group(gid)` を受け取って `self.inline_rename = Some(InlineRenameState { target, buffer, focus_handle })` を設定してフォーカスを移すが、`render_inline_rename_row`（3792〜3832 行目付近）は現在 `render_inspector`（3871〜3872 行目）からのみ呼び出されている。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `ChannelMixerState`（66〜82 行目）は `enabled: bool` と `solo: bool` を保持し、独立した `muted` フィールドは持たない。また、`VoxidApp` はノードエディタ向けに `node_context_menu: Option<(String, f32, f32)>` を保持している（198 行目）。

## 実装すること

本 ADR では、サイドバーにおける操作性を向上させる以下 2 つの機能を実装する。

### 1. サイドバーチャンネルのコンテキストメニュー（`MouseButton::Right`）

サイドバーの各チャンネル行（`ch-row-{cid}`）に `MouseButton::Right` のマウスダウンハンドラを追加する。右クリックされたときは対象チャンネルを選択し、カーソル位置 `(x, y)` にフローティングのコンテキストメニュー（`channel-context-menu`）を開く。

コンテキストメニューには以下の項目を配置する。

- `Rename`: メニューを閉じ、対象チャンネルに対して `begin_inline_rename(SelectionTarget::Channel(cid), window, cx)` を呼び出す。
- `Enable` / `Disable`: `ch.enabled` に応じて表示を切り替え、`apply_channel_enabled(cid, !ch.enabled)` を呼び出す。
- `Mute` / `Unmute`: `ChannelMixerState` の有効状態（`enabled`）の反転操作として `apply_channel_enabled(cid, !ch.enabled)` を呼び出し、現在の消音状態に応じたラベル（有効時は `Mute`、無効時は `Unmute`）を表示する。
- `Solo`: `apply_channel_solo(cid, !ch.solo)` を呼び出す。
- `Monitor`: `ch.direction == IoDirection::Output` のときのみ表示し、`apply_output_monitor(cid, !is_mon)` を呼び出す。
- `Delete`: メニューを閉じ、`request_delete_channel_consent(cid)` を呼び出して削除確認ダイアログを開く。

コンテキストメニューが開いている間にメニュー領域外で左クリック（`MouseButton::Left`）を行うか、`Esc` キーを押下した場合はメニューを閉じる（`None` へ戻す）。別のチャンネル行を右クリックした場合は、新しいチャンネルとカーソル位置でメニューを上書きする。

### 2. サイドバーでのダブルクリックによるインライン名前変更（`event.click_count >= 2`）

サイドバーのチャンネル行（`render_channel_row`）内のチャンネル名ラベル、およびグループ行（`group-row-{gid}`）内のグループ名ラベルに要素 ID とクリックハンドラを付与する。クリックイベントの `click_count() >= 2`（または `event.click_count >= 2`）を検出したとき、直ちに `begin_inline_rename(target, window, cx)` を呼び出す。

対象チャンネルまたはグループに対して `self.inline_rename` が有効である間は、インスペクタだけでなくサイドバー上の該当行にも `render_inline_rename_row(rename, cx)` を描画し、その場でテキスト入力、`Enter` / `Save` による確定、および `Esc` によるキャンセルを完結できるようにする。`click_count == 1` のシングルクリック時は名前変更を開始せず、従来どおり行の選択のみを行う。

## 実装しないこと

- グループ行（`group-row-{gid}`）に対する右クリックコンテキストメニューの追加。
- `ChannelMixerState` への `enabled` とは独立した新規 `muted` フィールドの追加（既存の `enabled` 状態と整合させる）。
- コンテキストメニュー項目に対する新規キーボードショートカットの割り当て。

## 型とデータ構造

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` に以下の状態フィールドを追加する。

```rust
pub(crate) channel_context_menu: Option<(ChannelId, f32, f32)>,
```

`channel_context_menu` が `Some((cid, x, y))` のとき、ルート描画レイヤの最前面に座標 `(x, y)` を基準として `channel-context-menu` をフローティング描画する。

## 不変条件

- `I1`: `channel_context_menu` は高々 1 件の `(ChannelId, f32, f32)` のみを保持し、別のチャンネル行の右クリック時は新しい `(cid, x, y)` で置き換わり、メニュー外左クリックまたは `Esc` キー押下時は必ず `None` になる。
- `I2`: `channel-context-menu` の `Monitor` 項目は対象チャンネルが `IoDirection::Output` のときに限り表示され、`IoDirection::Input` のときは表示されない。また、`Delete` 項目はチャンネルを即座に削除せず必ず `request_delete_channel_consent(cid)` を経由する。
- `I3`: サイドバーのチャンネル名ラベルまたはグループ名ラベルで `click_count >= 2` のクリックが発生したときのみ `begin_inline_rename` が当該 `SelectionTarget` で開始されて `render_inline_rename_row` が描画され、`click_count == 1` のクリックでは `inline_rename` は開始されない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `channel_context_menu = None` で `ch-row-1` を `(120.0, 240.0)` で右クリック | `Some((ChannelId(1), 120.0, 240.0))` になる | `I1` |
| `channel_context_menu = Some((ChannelId(1), ...))` でメニュー外左クリックまたは `Esc` 押下 | `None` になる | `I1` |
| `IoDirection::Input` のチャンネルで `channel-context-menu` を開く | `Monitor` 項目は描画されず、`Rename` / `Enable / Disable` / `Mute / Unmute` / `Solo` / `Delete` が描画される | `I2` |
| `IoDirection::Output` のチャンネルで `channel-context-menu` を開く | `Monitor` 項目が描画され、クリックで `apply_output_monitor` が呼ばれる | `I2` |
| サイドバーのチャンネル名ラベルを `click_count == 1` でクリック | `select_target` のみ実行され、`inline_rename` は `None` のままになる | `I3` |
| サイドバーのチャンネル名またはグループ名ラベルを `click_count >= 2` でクリック | `inline_rename` が `Some` になり、該当行に `render_inline_rename_row` が描画される | `I3` |

## 受けいれ条件

- `A1` (`adr0032_a1_channel_context_menu_lifecycle`): サイドバーのチャンネル行右クリックでカーソル位置に `channel-context-menu` が開き、領域外左クリックまたは `Esc` キーで閉じることが検証される。
- `A2` (`adr0032_a2_channel_context_menu_actions`): `channel-context-menu` の `Rename`、`Enable / Disable`、`Mute / Unmute`、`Solo`、`Monitor`（出力チャンネルのみ）、および `Delete`（`request_delete_channel_consent` 経由）の各アクションが正しく動作することが検証される。
- `A3` (`adr0032_a3_sidebar_double_click_inline_rename`): サイドバーのチャンネル名およびグループ名のダブルクリック（`click_count >= 2`）で `begin_inline_rename` が起動し、該当行に `render_inline_rename_row` が即座に表示されることが検証される。

## テスト設計

- `adr0032_i1_a1_channel_context_menu_open_and_dismiss`: `channel_context_menu` の開始、別チャンネル右クリックによる上書き、および領域外左クリック・`Esc` キーによるクローズを検証する（`I1`, `A1`）。
- `adr0032_i2_a2_channel_context_menu_output_monitor_and_actions`: 入力チャンネルと出力チャンネルそれぞれに対するメニュー項目構成（`Monitor` の表示有無）と、`Rename`・`Enable / Disable`・`Mute / Unmute`・`Solo`・`Monitor`・`Delete`（`request_delete_channel_consent`）の動作を検証する（`I2`, `A2`）。
- `adr0032_i3_a3_sidebar_double_click_inline_rename`: チャンネル名・グループ名ラベルにおける `click_count == 1` と `click_count >= 2` の分岐、および `inline_rename` 有効時の `render_inline_rename_row` 描画を検証する（`I3`, `A3`）。

## トレードオフ

`ChannelMixerState` に独立した `muted` フィールドを追加せず既存の `enabled` を `Enable / Disable` と `Mute / Unmute` の双方から操作する設計としたことで、ミキサーコアや永続化設定フォーマットを変更せずにコンテキストメニューから即座に消音操作を提供できる一方、`Enable / Disable` と `Mute / Unmute` の状態は連動する。将来的にバイパスとミュートを分離する必要が生じた場合は、後続の ADR で `ChannelMixerState` を拡張する。

また、サイドバーとインスペクタの双方から同じ `VoxidApp::inline_rename` 状態を参照して `render_inline_rename_row` を描画するため、編集状態の単一ソースを維持できるが、同時に編集できる対象は常に 1 件に限定される。

## 参考文献

- [ADR 0012: サイドバーのドラッグ＆ドロップによるグループ管理および入出力とグループ名のインライン編集](0012-gui-drag-group-and-device-rename.md)
- [ADR 0030: ノードエディタのパン・ズーム・スナップおよびコンテキスト操作](0030-node-editor-pan-zoom-snap-and-context-actions.md)
