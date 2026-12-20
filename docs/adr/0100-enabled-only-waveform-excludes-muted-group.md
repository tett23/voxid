# ADR 0100: Enabled Only 時の波形リストからのミュート済みグループ除外

Status: superseded [{"part":"不変条件 / I1, I3（visible_waveform_channels に !c.has_graph_node の除外条件を追加）","by":["docs/adr/0205-waveform-excludes-removed-graph-nodes-and-nonpersistent-preview.md"],"kind":"supplement"}]

## 文脈

voxid の中央ペインにある 2D 波形ビューでは、有効なチャンネルだけを表示対象に絞り込む `Enabled Only` トグル（`waveform-enabled-only`）が波形ツールバーに配置されている（[ADR 0071](0071-move-enabled-only-toggle-above-waveform.md)）。
このトグルがオンのあいだ、UI 状態モデル `VoxidShellState` は `WaveformScope::EnabledOnly` となり、`visible_waveform_channels()` が返すチャンネル一覧だけが波形リストに描画される。

しかし、現在の `visible_waveform_channels()` は各チャンネル自身の `enabled` フラグだけを判定しており、所属グループの有効状態やミュート状態を参照していない。
そのため、左サイドバーまたはインスペクタでグループを `OFF`（ミュート）にしても、所属チャンネル自身の `enabled` が `true` のままであれば波形リストに残り続ける。

利用者が `Enabled Only` を選択しているときは、音を出さない無効グループやミュート済みグループの波形も一覧から除外されるのが自然である。
そこで本 ADR では、`WaveformScope::EnabledOnly` 時に所属グループが無効またはミュートされているチャンネルを波形リストから即座に除外し、グループを再び有効化したときには個々のチャンネルの `enabled` 状態を保ったまま復帰させる仕様を定める。

## 調査した事項

`main`（`f522eb0`）の実装を確認し、以下の事実を把握した。

- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L66-L97) では、`ChannelMixerState` が `group_id: Option<GroupId>` と `enabled: bool` を持ち、`IoGroup` が `enabled: bool` を持つ一方で `mute` フィールドを持たない。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L710-L714) の `set_group_enabled` は対象グループの `group.enabled` だけを更新し、所属チャンネルの `c.enabled` は書き換えない。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L827-L848) の `monitored_channel_ids` は `ch.group_id.and_then(|gid| self.group(gid)).is_none_or(|g| g.enabled)` により所属グループの有効状態を参照している。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L852-L868) の `visible_waveform_channels` は、`WaveformScope::EnabledOnly` 分岐（L855）で `self.channels.iter().filter(|c| c.enabled).collect()` のみを実行しており、`c.group_id` を参照していない。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L929-L941) の `waveform_empty_state` は、`visible_waveform_channels().is_empty()` かつ登録チャンネルが存在して `WaveformScope::EnabledOnly` の場合に `WaveformEmptyState::NoEnabledChannels` を返す。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1268-L1288) の `ChannelGroup` は `enabled: bool`（L1275）と `mute: bool`（L1277）の両方を持つ。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1431-L1570) の `sync_into_shell_state` は、`ChannelGroup` から `IoGroup` を生成する際（L1449-L1465）に `enabled: g.enabled` を転記しているが、`g.mute` は転記していない。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2038-L2051) の `set_group_enabled` は `self.config.groups[id].enabled` を更新し、`EngineCommand::SetGroupEnabled` を送出する。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4260-L4265) の `apply_group_enabled` は `self.state.set_group_enabled(gid, enabled)` と `bridge.set_group_enabled(gid, enabled)` を呼び、左サイドバーの `grp-en-{gid}`（[L5229-L5234](../../crates/voxid-gui/src/app.rs#L5229-L5234)）およびインスペクタの `insp-grp-en`（[L8750-L8756](../../crates/voxid-gui/src/app.rs#L8750-L8756)）から `cx.notify()` とともに呼ばれる。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8991-L9050) の `render_center_pane` は、`self.state.visible_waveform_channels()` と `self.state.waveform_empty_state()` に基づいて波形トラック一覧または `NoEnabledChannels` カード（`wf-scope-show-all` ボタン付き）を描画する。
- [ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の `I7`（L241）および [ADR 0071](0071-move-enabled-only-toggle-above-waveform.md) の `I3`（L139）は、`WaveformScope::EnabledOnly` の対象を `enabled == true` のチャンネルのみと定義している。

## 実装すること

### 1. 実効有効判定ヘルパの導入と `visible_waveform_channels()` の更新

`VoxidShellState` にグループとチャンネルの実効有効判定ヘルパ（`is_group_effectively_enabled` と `is_channel_effectively_enabled`）を追加する。
グループの実効有効は、`g.enabled && !g.mute` が成り立つことと定義する。
チャンネルの実効有効は、チャンネル自身の `c.enabled` が `true` であり、かつ `c.group_id` が `Some(gid)` の場合は `self.group(gid)` が存在しないか、存在する場合はそのグループが実効有効であることと定義する。

そのうえで、`visible_waveform_channels()` の `WaveformScope::EnabledOnly` 分岐を `self.is_channel_effectively_enabled(c)` による絞り込みへ変更する。
あわせて、`monitored_channel_ids()` のグループ有効判定も `is_group_effectively_enabled` へ統一する。

### 2. `IoGroup::mute` の追加と `sync_into_shell_state` での同期

`IoGroup` に `pub mute: bool` フィールドを追加し、`VoxidShellState::set_group_muted(&mut self, id: GroupId, muted: bool)` を定義する。
`GuiEngineBridge::sync_into_shell_state` で `ChannelGroup` から `IoGroup` を構築する際は、`mute: g.mute` を転記して設定側のミュート状態を UI 状態へ反映する。
これにより、GUI の `ON` トグル操作（`enabled = false`）だけでなく、設定ファイルや CLI 経由で `ChannelGroup::mute = true` が設定されたグループも同様に波形リストから除外される。

### 3. 波形リストの即時除外と復帰および空状態の維持

グループを `OFF`（`enabled = false`）またはミュート（`mute = true`）にしたとき、`WaveformScope::EnabledOnly` であれば `apply_group_enabled` 後の `cx.notify()` による再描画で所属チャンネルが即座に波形リストから消える。
このとき個々のチャンネルの `c.enabled` 自体は書き換えないため、グループを `ON`（かつ非ミュート）に戻せば、元々 `c.enabled == true` であったチャンネルのみが元の個別状態を保ったまま即座に波形リストへ復帰する。

一方で、`WaveformScope::All` および `WaveformScope::SelectedOnly` では従来どおりグループの有効状態やミュート状態に関わらず対象チャンネルを表示する。
また、`WaveformScope::EnabledOnly` ですべての有効チャンネルがグループの無効化またはミュートによって非表示になった場合は、`waveform_empty_state()` が自動的に `WaveformEmptyState::NoEnabledChannels` を返し、既存の空状態カードと `Show All Channels` ボタン（`wf-scope-show-all`）がそのまま動作する。

### 4. 仕様書と既存 ADR との整合

[docs/specifications.md](../specifications.md) の波形スコープ記述を更新し、`Enabled Only` 時はチャンネル自身の有効状態に加えて所属グループが有効かつ非ミュートであることも条件となる旨を本 ADR へのリンク付きで追記する。
本 ADR は、[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) の `I7` および [ADR 0071](0071-move-enabled-only-toggle-above-waveform.md) の `I3` が定める `WaveformScope::EnabledOnly` の判定条件を実効有効判定へ拡張する。

## 実装しないこと

- グループを `OFF` またはミュートにしたときに、所属チャンネルの `ChannelMixerState::enabled`、`InputDevice::enabled`、または `OutputDevice::enabled` 自体を書き換える連動処理（元の個別 `enabled` 状態を保持するため）。
- `WaveformScope::All` および `WaveformScope::SelectedOnly` の波形リストからのグループ無効チャンネルまたはミュート済みグループチャンネルの除外。
- GUI 上のグループ行やインスペクタへの新しいグループ専用ミュートボタンの追加（既存の `grp-en-*` と `insp-grp-en` は引き続き `enabled` を切り替え、`IoGroup::mute` は `ChannelGroup::mute` の同期に用いる）。
- `SidebarFilter::enabled_only`（`filtered_channels()`）の仕様変更（[ADR 0071](0071-move-enabled-only-toggle-above-waveform.md) でサイドバーの `Enabled Only` UI は廃止済み）。

## 型とデータ構造

`crates/voxid/src/ui_state/mod.rs` の `IoGroup` と `VoxidShellState` を次のように更新する。

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct IoGroup {
    pub id: GroupId,
    pub name: String,
    pub direction: IoDirection,
    pub collapsed: bool,
    pub enabled: bool,
    pub mute: bool,
    pub solo: bool,
    pub monitor: bool,
    /// Allowed range: -60.0 to 12.0 dB.
    pub gain_db: f32,
    pub member_ids: Vec<ChannelId>,
}

impl VoxidShellState {
    pub fn set_group_muted(&mut self, id: GroupId, muted: bool) {
        if let Some(group) = self.group_mut(id) {
            group.mute = muted;
        }
    }

    #[must_use]
    pub fn is_group_effectively_enabled(&self, id: GroupId) -> bool {
        self.group(id).is_none_or(|g| g.enabled && !g.mute)
    }

    #[must_use]
    pub fn is_channel_effectively_enabled(&self, channel: &ChannelMixerState) -> bool {
        channel.enabled
            && channel
                .group_id
                .is_none_or(|gid| self.is_group_effectively_enabled(gid))
    }
}
```

## 不変条件

- `I1`: `WaveformScope::EnabledOnly` のとき、`visible_waveform_channels()` は `c.enabled == true` かつ所属グループ（`c.group_id` が `Some(gid)` で `self.group(gid)` が存在する場合）が `g.enabled == true && !g.mute` を満たすチャンネルだけを返す。
- `I2`: `set_group_enabled(gid, false)` または `set_group_muted(gid, true)` を実行しても所属チャンネルの `c.enabled` の値は変化せず、`set_group_enabled(gid, true)` かつ `set_group_muted(gid, false)` に戻したとき、元々 `c.enabled == true` であった所属チャンネルのみが `visible_waveform_channels()` に復帰する。
- `I3`: `WaveformScope::All` のときは全登録チャンネルが、`WaveformScope::SelectedOnly` のときは `selected_target` に一致するチャンネル群が、所属グループの `enabled` および `mute` の値に関わらず `visible_waveform_channels()` から返される。
- `I4`: `WaveformScope::EnabledOnly` において登録チャンネルが 1 件以上存在し、かつすべてのチャンネルが自身の `enabled == false` または所属グループの `enabled == false || mute == true` によって除外されたとき、`waveform_empty_state()` は `WaveformEmptyState::NoEnabledChannels` を返す。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 登録チャンネル 0 件で `WaveformScope::EnabledOnly` | `visible_waveform_channels()` が空になり、`waveform_empty_state()` が `NoDevicesConfigured` となる | I1 |
| 無所属チャンネル 1 件（`enabled = true`）とグループ所属チャンネル 1 件（`enabled = true`、グループ `enabled = false`）で `WaveformScope::EnabledOnly` | 無所属チャンネル 1 件だけが `visible_waveform_channels()` から返される | I1 |
| グループ所属チャンネル 2 件（A: `enabled = true`、B: `enabled = false`）でグループを `enabled = false` にしてから `enabled = true` に戻す | 無効化中は 0 件となり、再有効化後は A だけが `visible_waveform_channels()` に復帰し B は `enabled == false` のまま除外される | I1, I2 |
| グループ所属チャンネル 1 件（`enabled = true`、グループ `enabled = true` かつ `mute = true`）で `EnabledOnly`、`All`、`SelectedOnly` を切り替える | `EnabledOnly` では 0 件、`All` と（対象選択時の）`SelectedOnly` では 1 件が返される | I1, I3 |
| 唯一の有効チャンネルが所属するグループを `enabled = false` にし、`WaveformScope::EnabledOnly` で `waveform_empty_state()` を評価する | `WaveformEmptyState::NoEnabledChannels` が返される | I1, I4 |

## 受けいれ条件

- `A1`: `WaveformScope::EnabledOnly`（波形上部の `Enabled Only` がオン）の状態でグループを `OFF` またはミュートにすると、所属チャンネルが波形リストから即座に消える。
- `A2`: グループを `ON` かつ非ミュートに戻すと、チャンネル個別の `enabled` 状態が保たれたまま、元々有効だった所属チャンネルが即座に波形リストへ復帰する。
- `A3`: `WaveformScope::All` および `WaveformScope::SelectedOnly` では、グループの有効状態やミュート状態に関わらず対象チャンネルが波形リストに表示される。
- `A4`: 上記の振る舞いが単体テストと GUI 結合テストで検証でき、[docs/specifications.md](../specifications.md) に本 ADR へのリンク付きで反映されている。

## テスト設計

### 1. 単体テスト（`crates/voxid/src/ui_state/mod.rs`）

`crates/voxid/src/ui_state/mod.rs` の `#[cfg(test)]` モジュールに次のテストを追加する。

- `adr0100_i1_i2_enabled_only_excludes_disabled_or_muted_group_and_restores`: グループ所属チャンネル（個別 `enabled = true` と `false`）および無所属チャンネルを用意し、`WaveformScope::EnabledOnly` で `set_group_enabled(gid, false)` および `set_group_muted(gid, true)` により所属チャンネルが除外されること、チャンネル自身の `c.enabled` が保持されること、再有効化およびミュート解除で元々有効だったチャンネルだけが復帰することを検証する。
- `adr0100_i3_all_and_selected_only_ignore_group_enabled_and_mute`: グループが無効またはミュートの状態でも `WaveformScope::All` と `WaveformScope::SelectedOnly` では対象チャンネルが `visible_waveform_channels()` に含まれることを検証する。
- `adr0100_i4_empty_state_no_enabled_channels_when_all_groups_disabled`: すべての有効チャンネルがグループの無効化またはミュートによって除外されたとき、`waveform_empty_state()` が `WaveformEmptyState::NoEnabledChannels` を返すことを検証する。

### 2. GUI 結合テスト（`crates/voxid-gui/tests/adr0100_enabled_only_muted_group.rs`）

`VisualTestContext` を用いた `#[gpui::test]` とブリッジ同期テストを追加する。

- `adr0100_i1_sync_into_shell_state_propagates_group_mute`: `ChannelGroup::mute = true` の設定を `GuiEngineBridge::sync_into_shell_state` で同期したとき、`IoGroup::mute == true` となり `WaveformScope::EnabledOnly` の `visible_waveform_channels()` から所属チャンネルが除外されることを検証する。
- `adr0100_i1_i2_i3_a1_a2_a3_group_toggle_updates_enabled_only_waveform_list`: `VoxidApp` 上でグループに所属チャンネル（有効 1 件、無効 1 件）を登録して `WaveformScope::EnabledOnly` とし、`apply_group_enabled(gid, false)` で波形表示対象が 0 件かつ `WaveformEmptyState::NoEnabledChannels` になること、`apply_group_enabled(gid, true)` で有効 1 件のみが復帰すること、さらに `WaveformScope::All` および `WaveformScope::SelectedOnly` ではグループ無効時でも対象チャンネルが維持されることを検証する。

### 3. 手動確認

実機 GUI を起動してグループに複数の入力チャンネル（一部を個別 `OFF`）を割り当て、波形ツールバーの `Enabled Only` をオンにした状態でグループの `ON` トグルを切り替える。
グループを `OFF` にした瞬間に所属チャンネルの波形トラックが一覧から消え、再度 `ON` にすると元々有効だったチャンネルだけが即座に復帰することを目視で確認する（`A1`, `A2`, `A3`）。

## トレードオフ

グループを無効化またはミュートしたときに所属チャンネルの `c.enabled` を一括で書き換える方式と比べると、本 ADR の方式（`visible_waveform_channels()` 側での実効有効判定）では、`WaveformScope::EnabledOnly` の判定に親グループ参照が加わる。
しかし、チャンネル個別の `enabled` 状態を書き換えないため、グループを一時的にミュートしてから戻したときに利用者の個別 ON/OFF 設定が失われない利点が上回る。

また、`IoGroup` に `mute: bool` フィールドを追加するため、既存の `IoGroup` 構造体リテラル（`app.rs`、`bridge.rs`、およびテスト内）へのフィールド追記が必要になる。
既存の生成箇所は限定的であり、設定側の `ChannelGroup::mute` と UI 状態側の `IoGroup::enabled` を混同せずに分離して扱えるため、保守性の面で妥当である。

## 参考文献

- [ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
- [ADR 0016: UI Empty State 設計原則](0016-ui-empty-state-design-principle.md)
- [ADR 0071: Enabled Only トグルの波形ペイン上部への移動と波形スコープ統合](0071-move-enabled-only-toggle-above-waveform.md)
