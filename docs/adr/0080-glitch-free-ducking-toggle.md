# ADR 0080: オーディオストリームを停止しないダッキング有効化のライブ切替

Status: proposed

## 文脈

現状の `voxid-gui` では、チャンネル行の `D` ボタン（`ch-duck-{cid}`）またはインスペクタのダッキング有効化スイッチ（`insp-duck-en-{rule_id}`）を切り替えるたびに、オーディオストリームと 2D 波形描画が一瞬停止する。
これは、ダッキングルールの有効フラグ `enabled` を切り替える操作がトポロジや入出力デバイス構成を変えないにもかかわらず、構造変更用の設定適用パス `apply_structural_config` を通過しているためである。

特に、チャンネル行の `D` ボタンを素早く連打した場合や、同一チャンネルへ複数のダッキングルールが紐づいている状態で `toggle_channel_ducking_strip` を実行した場合は、停止と再構築が連続で走る。
その結果、`AudioIoDriver` の停止と再起動、ファイル音源の再デコード、および同期設定保存が何度も繰り返され、音声の途切れと波形描画の停止を引き起こす。

同じ種類の問題は音声プロファイル切替でも発生し、[ADR 0059](0059-glitch-free-voice-profile-switching.md) によって `apply_structural_config` から `EngineCommand` と `mark_dirty()` による非構造更新へ置き換えられた。
さらに [ADR 0072](0072-immediate-config-save-on-edit.md) により、すべての非構造編集はメモリ上の設定更新と `mark_dirty()` による 5 秒末尾デバウンス保存および終了時フラッシュへ統一されている。

そこで本 ADR では、既存ダッキングルールの `enabled` 切替を `EngineCommand` によるリアルタイムオーディオグラフへのライブ反映と `mark_dirty()` による非同期保存へ移行する。
これにより、チャンネル行の `D` ボタン連打および複数ルールの一括切替でも、`AudioIoDriver` の停止や再起動を起こさず、音声と波形描画を途切れさせない。

## 調査した事項

`main`（コミット `e2fd53f`）および `.worktrees/adr-proposals`（コミット `2e37d03`）の関連実装を調査し、以下の事実を確かめた。

- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（`main` `e2fd53f` の 1532〜1536 行目、`.worktrees/adr-proposals` の 1461〜1465 行目）の `GuiEngineBridge::set_ducking_rule_enabled` は、`edit::set_ducking_rule_enabled(&self.config, id, enabled)` で次の設定を作った後、`self.apply_structural_config(next)` を呼び出している。
- 同ファイルの `apply_structural_config`（`main` の 2821〜2871 行目）は、`vfs::save_config` で `config.toml` を同期保存した後、`self.runtime` 保持時は `AudioIoDriver::stop`（2836 行目）、`rt.reload_config`（2840 行目）、`rt.load_file_sources`（2844 行目）、および `driver.start_with_config`（2848 行目）を実行してドライバを停止および再起動し、`RuntimeMode::AttachedClient` 時は `IpcRequest::ReloadConfig`（2854 行目）を送信する。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（`main` の 5701〜5709 行目）のチャンネル行 `D` ボタン（`ch-duck-{cid}`）は、クリック時に `VoxidApp::toggle_channel_ducking_strip(cid)`（3442〜3452 行目）を呼び出す。`toggle_channel_ducking_strip` は、対象チャンネルにルールが存在しないときは `add_ducking_rule_for_channel(cid)` を呼び、1 件以上のルールが存在するときは各ルールに対して `self.toggle_ducking_rule_enabled(&rule.id, !any_enabled)`（3398〜3402 行目）経由で `bridge.set_ducking_rule_enabled` を順次呼び出している。
- 同ファイルのインスペクタ内ダッキング有効化スイッチ（`insp-duck-en-{rule_id}`、`main` の 6670〜6681 行目）も、クリック時に `this.toggle_ducking_rule_enabled(&r_toggle, !enabled)` を経由して `bridge.set_ducking_rule_enabled` を呼び出している。
- 同ファイルの `tick_waveform`（`main` の 1760〜1793 行目）は `bridge.flush_debounced_save()` と `bridge.drain_waveform_buckets(...)` を呼び出し、`AudioIoDriver` が動いているあいだオーディオスレッドの `WaveformProducer` から供給される `WaveformBucket` を 2D 波形履歴へ蓄積する。
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)（`main` の 224〜230 行目）の `EngineCommand` には、`#[serde(skip)] ClearDuckingRules` と `#[serde(skip)] SetDuckingRule { index: usize, rule: CompiledDuckingRule }` が定義されているものの、単一ルールの `enabled` だけをライブで切り替えるバリアントは存在しない。なお、非構造パラメータ更新用の既存コマンド（`SetInputEnabled`、`SetGraphNodeEnabled`、`SetGraphNodeBypass` など）は、いずれも `String` を持たず固定長の整数識別子やインデックスのみを受け渡し、`Serialize` と `Deserialize` を導出している。
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)（`main` の 698〜722 行目および 820〜893 行目）の `CompiledDuckingRule` は `Copy` を実装する固定長構造体であり、`enabled: bool`、`envelope: f32`、`hold_remaining: u32`、および `current_gain: f32` を持つ。`compile_ducking_rules` は `VoxidConfig::normalized()`（`id` 昇順に正規化済み）の `norm.ducking` を先頭から最大 `MAX_DUCKING_RULES`（`64`）件までコンパイルし、`compute_ducking_gains` は `!rule.enabled` のルールをスキップして対象ゲインを `1.0` のまま保つ。
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)（`main` の 316 行目、552 行目、847 行目、および 1334〜1345 行目）の `AudioGraph` は、レガシーミキサー経路用に事前確保済み `ducking_rules: Vec<CompiledDuckingRule>`（容量 `MAX_DUCKING_RULES`）を持ち、ノードグラフ有効時は `self.compiled_graph` 内の `CompiledAudioGraph::ducking_rules` を `cg.process_block`（`compiled_graph.rs` の 1370 行目）で実行している。しかし `drain_commands` は `ClearDuckingRules` と `SetDuckingRule` を処理するものの、`self.compiled_graph` 側の `ducking_rules` を部分更新する手段を持たない。
- [crates/voxid-gui/tests/adr0039_gui_ducking.rs](../../crates/voxid-gui/tests/adr0039_gui_ducking.rs)（80〜87 行目）の `adr0039_a3_gui_ducking_controls_persist_and_sync` は、`bridge.set_ducking_rule_enabled(&rule_id, false)` の直後にフラッシュなしで `load_config(&cfg_path)` を読み取り、`!saved.ducking[0].enabled` を検証している。

## 実装すること

本 ADR では、ダッキングルールの有効化と無効化を音声停止なしで即時反映するため、以下の 4 点を実装する。

### 1. ゼロアロケーションのライブ切替コマンド `EngineCommand::SetDuckingRuleEnabled` (`crates/voxid`)

[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) の `EngineCommand` に、インデックス指定によるライブ切替コマンド `SetDuckingRuleEnabled { index: usize, enabled: bool }` を追加する。
コマンド本体に `id: String` を持たせず `index: usize` を採用する理由は、オーディオスレッド上の `AudioGraph::drain_commands` がコマンドを破棄する際にヒープ解放（`dealloc`）を発生させないため、および `IpcRequest::SendCommand` 経由の JSON 直列化と互換性を保つためである。

ルールのインデックス解決は制御スレッド側で行う。
[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) の `AudioEngineRuntime` に `ducking_rule_index(&self, id: &str) -> Option<usize>` を追加し、正規化済み `self.config.ducking` の先頭 `MAX_DUCKING_RULES` 件から `id` の位置を返す。
`VoxidConfig::normalized()` が `ducking` を `id` 昇順へ並べて `compile_ducking_rules(&norm)` が同じ順で `CompiledDuckingRule` を生成するため、検証済み設定における `norm.ducking` のインデックスは `AudioGraph::ducking_rules` および `CompiledAudioGraph::ducking_rules` のインデックスと一致する。

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) では、`CompiledDuckingRule` に `set_enabled(&mut self, enabled: bool)` メソッドを追加する。
このメソッドは `self.enabled = enabled` を設定し、`!enabled` のときは `self.envelope = 0.0`、`self.hold_remaining = 0`、および `self.current_gain = 1.0` をリセットして、再有効化時に以前の減衰状態が残らないようにする。
あわせて `CompiledAudioGraph` に `set_ducking_rule_enabled(&mut self, index: usize, enabled: bool)` を追加し、`self.ducking_rules.get_mut(index)` が存在する場合のみ `rule.set_enabled(enabled)` を呼ぶ。

[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs) の `AudioGraph::drain_commands` では、`EngineCommand::SetDuckingRuleEnabled { index, enabled }` を受け取った際に `self.ducking_rules.get_mut(index)` と `self.compiled_graph` 内の `cg.set_ducking_rule_enabled(index, enabled)` の双方を更新する。
いずれの更新も既存の固定長フィールドを書き換えるだけであり、範囲外の `index` を受け取った場合もパニックやヒープ確保を行わずに無視する。

### 2. `GuiEngineBridge::set_ducking_rule_enabled` のライブ経路への変更 (`crates/voxid-gui/src/bridge.rs`)

`GuiEngineBridge` に `resolve_ducking_rule_index(&self, id: &str) -> Option<usize>` を追加し、`self.runtime` が存在すれば `rt.ducking_rule_index(id)` を、存在しない場合（`RuntimeMode::AttachedClient` など）は `self.config.ducking.iter().take(MAX_DUCKING_RULES).position(|r| r.id == id)` を返す。

`GuiEngineBridge::set_ducking_rule_enabled(&mut self, id: &str, enabled: bool)` は `self.apply_structural_config(next)` の呼び出しを廃止し、次の手順のみを実行する。

1. `edit::set_ducking_rule_enabled(&self.config, id, enabled)` を呼び出して対象ルールの存在と設定の妥当性を検証し、正規化済み設定 `next` を得る（存在しない `id` の場合は `Err(EngineError::InvalidConfig(_))` を返して状態を一切変更しない）。
2. `resolve_ducking_rule_index(id)`（未取得時は `next.ducking.iter().take(MAX_DUCKING_RULES).position(|r| r.id == id)`）で対象インデックスを解決する。
3. `self.config = next` でメモリ上の設定を更新し、[ADR 0072](0072-immediate-config-save-on-edit.md) に従って `self.mark_dirty()` を呼び出して `pending_save = true` と最新の `last_dirty_at` を設定する。
4. 解決した `index` が存在すれば `self.dispatch_command(EngineCommand::SetDuckingRuleEnabled { index, enabled })?` を呼び出し、`EmbeddedInGui` と `WasmInProcess` ではランタイムの SPSC キューへ、`AttachedClient` では `IpcRequest::SendCommand` 経由でデーモンへライブコマンドを送出する。

これにより、`AudioIoDriver::stop`、`rt.reload_config`、`rt.load_file_sources`、`driver.start_with_config`、`IpcRequest::ReloadConfig`、および同期 `vfs::save_config` のいずれも実行されない。

### 3. 複数ルール一括切替 `toggle_channel_ducking_strip` でのライブ送出保証 (`crates/voxid-gui/src/app.rs`)

`VoxidApp::toggle_channel_ducking_strip(&mut self, cid: ChannelId)` は、対象チャンネルに 1 件以上のダッキングルールが存在する場合に全ルールへ `!any_enabled` を適用するため、各ルールに対して `self.toggle_ducking_rule_enabled(&rule.id, !any_enabled)` を呼び出す。
この呼び出し連鎖がすべて新方式の `GuiEngineBridge::set_ducking_rule_enabled` を通るため、複数ルールを持つチャンネルの `D` ボタンをクリックした場合でも、`IpcRequest::ReloadConfig` や `AudioIoDriver` 再起動を伴わずにルール数分の `EngineCommand::SetDuckingRuleEnabled` が連続で SPSC キューへ積まれる。

SPSC キュー上の複数コマンドは次回の `AudioGraph::process_block` 先頭の `drain_commands` でまとめて消費されるため、複数ルールの有効化または無効化は同一オーディオブロック内で波形描画と音声を途切れさせずに反映される。
あわせて、`D` ボタンの連続連打時は各クリックが `mark_dirty()` で `last_dirty_at` を更新するだけなので、[ADR 0072](0072-immediate-config-save-on-edit.md) の 5 秒末尾デバウンスにより UI スレッド上の同期 `sync_all()` ブロックも発生しない。

### 4. 既存テストの非同期保存仕様への整合 (`crates/voxid-gui/tests/adr0039_gui_ducking.rs`)

[crates/voxid-gui/tests/adr0039_gui_ducking.rs](../../crates/voxid-gui/tests/adr0039_gui_ducking.rs) の `adr0039_a3_gui_ducking_controls_persist_and_sync` は、`set_ducking_rule_enabled(&rule_id, false)` の直後にディスク上の `config.toml` が更新済みであることを前提としている。
本 ADR の適用により `set_ducking_rule_enabled` は [ADR 0072](0072-immediate-config-save-on-edit.md) の 5 秒デバウンス保存経路へ移行するため、同テストでは `set_ducking_rule_enabled` 呼び出し後に `bridge.pending_save()` が `true` であることを確認したうえで `bridge.flush_pending_save()` を実行し、永続化後の `config.toml` を検証するよう更新する。

## 実装しないこと

- ダッキングルールの新規追加（`add_ducking_rule`）、削除（`remove_ducking_rule`）、およびトリガーやターゲットや DSP しきい値群の変更（`update_ducking_rule`）における `apply_structural_config` の廃止。
- `toggle_channel_ducking_strip` で対象チャンネルのルールが 0 件のときに実行される初回作成経路（`add_ducking_rule_for_channel`）の非構造化。
- `voxid-cli` の `voxid ducking enable` と `voxid ducking disable`（`crates/voxid-cli/src/mixer_cmd.rs` の 569〜578 行目）が用いる `modify_and_sync(..., IpcRequest::ReloadConfig)` 経路の変更。
- `AudioGraph::ducking_rules` の上限 `MAX_DUCKING_RULES`（`64`）の拡張、または動的ヒープ再確保を伴うルール配列の拡張。

## 型とデータ構造

[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) の `EngineCommand` に、`Serialize` および `Deserialize` 可能なライブ切替コマンドを追加する。

```rust
pub enum EngineCommand {
    // ... 既存バリアント
    #[serde(skip)]
    ClearDuckingRules,
    #[serde(skip)]
    SetDuckingRule {
        index: usize,
        rule: CompiledDuckingRule,
    },
    SetDuckingRuleEnabled {
        index: usize,
        enabled: bool,
    },
    // ... 既存バリアント
}
```

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs) の `CompiledDuckingRule` および `CompiledAudioGraph` には、状態リセット付きの非アロケーション更新メソッドを追加する。

```rust
impl CompiledDuckingRule {
    /// Updates `enabled` in place and resets envelope/hold state when disabled.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.envelope = 0.0;
            self.hold_remaining = 0;
            self.current_gain = 1.0;
        }
    }
}

impl CompiledAudioGraph {
    /// Updates `enabled` on compiled ducking rule `index` without allocating.
    pub fn set_ducking_rule_enabled(&mut self, index: usize, enabled: bool) {
        if let Some(rule) = self.ducking_rules.get_mut(index) {
            rule.set_enabled(enabled);
        }
    }
}
```

## 不変条件

- `I1`: 既存のダッキングルールを持つ状態での `GuiEngineBridge::set_ducking_rule_enabled`、および既存ルールを 1 件以上持つチャンネルへの `VoxidApp::toggle_channel_ducking_strip`（連続連打を含む）を実行したとき、`apply_structural_config`、`AudioIoDriver::stop`、`AudioIoDriver::start_with_config`、および `IpcRequest::ReloadConfig` のいずれも実行されず、オーディオ処理と `WaveformBucket` の供給が継続する。
- `I2`: `AudioGraph::drain_commands` および `CompiledAudioGraph::set_ducking_rule_enabled` が `EngineCommand::SetDuckingRuleEnabled { index, enabled }` を処理して後続の `AudioGraph::process_block` と `CompiledAudioGraph::process_block` を実行するあいだ、オーディオスレッドのヒープ割り当て回数（`thread_alloc_count()`）および解放回数（`thread_dealloc_count()`）はいずれも `0` であり、範囲外の `index` もパニックや動的確保なしで無視される。
- `I3`: 存在するルール ID に対して `set_ducking_rule_enabled(id, enabled)` または複数ルールを持つチャンネルへの `toggle_channel_ducking_strip` を実行すると、`self.config.ducking` の対象ルールの `enabled` が即時更新されて `pending_save == true` となり、後続オーディオブロックでは `enabled == false` で内部状態（`envelope == 0.0`、`hold_remaining == 0`、`current_gain == 1.0`）がリセットされて対象ゲインが `1.0` に戻り、`enabled == true` かつトリガー入力がしきい値を超えた状態でダッキング減衰が再開し、`SAVE_DEBOUNCE`（5 秒）経過後の `flush_debounced_save()` または `flush_pending_save()` で `config.toml` に保存される一方、存在しないルール ID の場合は `Err(EngineError::InvalidConfig(_))` を返して設定と保存状態を変更せずコマンドも送信しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 存在しないルール ID `"missing-rule"` で `set_ducking_rule_enabled("missing-rule", false)` を実行する | `Err(EngineError::InvalidConfig(_))` を返し、`pending_save == false` のままコマンド送信もドライバ再起動も行わない | I1, I3 |
| 既存ルールが 0 件のチャンネルで `toggle_channel_ducking_strip` を 1 回実行した後、同じチャンネルで 2 回目以降の `D` ボタン切替を連続実行する | 1 回目のみ `add_ducking_rule_for_channel` でルールを作成し、2 回目以降は `apply_structural_config` と `ReloadConfig` を呼ばずライブコマンドと `pending_save == true` のみで切り替わる | I1, I3 |
| 1 件のルールを持つチャンネルで `toggle_channel_ducking_strip` を 10 回連続実行する | 10 回すべてで `AudioIoDriver` 停止、再起動、`ReloadConfig`、および同期 `vfs::save_config` が発生せず、最後の状態が `self.config.ducking` と `pending_save == true` に反映される | I1, I3 |
| 同一チャンネルに複数ルール（例：2 件）が存在する状態で `toggle_channel_ducking_strip` を実行する | 有効ルールが 1 件以上なら全件へ `enabled = false`、全件無効なら全件へ `enabled = true` の `SetDuckingRuleEnabled` が個別に送出され、同一ブロック内で全ルールが切り替わる | I1, I2, I3 |
| `AudioGraph` と `CompiledAudioGraph` へ `index == 0`、`index == MAX_DUCKING_RULES - 1`（上限ちょうど）、および `index == MAX_DUCKING_RULES`（上限超過）の `SetDuckingRuleEnabled` を送り `process_block` を実行する | 範囲内のルールは即時切替（`false` で状態リセットとゲイン `1.0`）され、範囲外は無視され、すべてで `thread_alloc_count() == 0` かつ `thread_dealloc_count() == 0` となる | I2, I3 |
| `set_ducking_rule_enabled` 後に `SAVE_DEBOUNCE` 未満で `flush_debounced_save()` を呼び、続いて `SAVE_DEBOUNCE` 経過後または `flush_pending_save()` を呼ぶ | 5 秒未満では `config.toml` が書き換わらず、5 秒経過後または明示フラッシュで最新の `enabled` が保存され `pending_save == false` となる | I3 |

## 受けいれ条件

- `A1` (`adr0080_a1_ducking_toggle_never_restarts_audio_driver_or_stops_waveform`): 既存ルールに対する `GuiEngineBridge::set_ducking_rule_enabled` および複数ルールを持つチャンネルの `VoxidApp::toggle_channel_ducking_strip` の連続実行において、`AudioIoDriver` の停止と再起動、`IpcRequest::ReloadConfig` の送信、および `WaveformBucket` 生成の中断がいずれも発生しないことを検証する。
- `A2` (`adr0080_a2_set_ducking_rule_enabled_zero_alloc_and_live_dsp_toggle`): `AudioGraph` と `CompiledAudioGraph` の双方で `EngineCommand::SetDuckingRuleEnabled` の処理と `process_block` が `CountingAllocator` 計測下でヒープ割り当て 0 回かつ解放 0 回で動作し、無効化時の状態リセットとユニティゲイン復帰および再有効化時のダッキング再開が即時に反映されることを検証する。
- `A3` (`adr0080_a3_ducking_toggle_updates_config_marks_dirty_and_persists`): `set_ducking_rule_enabled` と `toggle_channel_ducking_strip` が `self.config.ducking` の更新と `pending_save == true` 設定を行い、5 秒デバウンス満了後または `flush_pending_save()` で `config.toml` へ永続化され、存在しない ID は `Err` となり状態を汚さないことを検証する。

## テスト設計

単体テストおよび結合テストを `crates/voxid/tests/adr0080_live_ducking_toggle.rs` と `crates/voxid-gui/tests/adr0080_glitch_free_ducking_toggle.rs` に追加し、あわせて既存の `crates/voxid-gui/tests/adr0039_gui_ducking.rs` を更新する。

- `crates/voxid/tests/adr0080_live_ducking_toggle.rs` の `adr0080_i2_i3_a2_zero_alloc_live_ducking_toggle_in_graph_and_compiled`: `CountingAllocator` を有効にした状態で、`AudioGraph`（レガシーミキサー経路）および `CompiledAudioGraph`（ノードグラフ経路）の双方に対して `EngineCommand::SetDuckingRuleEnabled` を送り、`index == 0`、`index == MAX_DUCKING_RULES - 1`、および範囲外 `index == MAX_DUCKING_RULES` を含む境界で `thread_alloc_count() == 0` と `thread_dealloc_count() == 0` が保たれること、`enabled = false` で即座に出力ゲインが `1.0` に戻り `envelope == 0.0` と `hold_remaining == 0` と `current_gain == 1.0` にリセットされること、および `enabled = true` でダッキング減衰が即座に再開することを検証する（`I2`, `I3`, `A2`）。
- `crates/voxid-gui/tests/adr0080_glitch_free_ducking_toggle.rs` の `adr0080_i1_i3_a1_a3_set_ducking_rule_enabled_live_and_debounced_save`: `EmbeddedInGui`（ランタイム処理継続と `WaveformBucket` 出力確認）および `AttachedClient`（モック `IpcServer` による `IpcRequest` 記録）の双方で `GuiEngineBridge::set_ducking_rule_enabled` を 10 回連続で交互実行し、`IpcRequest::ReloadConfig` が 0 件で `IpcRequest::SendCommand(EngineCommand::SetDuckingRuleEnabled { .. })` のみが送出されること、波形生成が途切れないこと、`self.config.ducking` の更新と `pending_save() == true` が成り立つこと、`backdate_dirty_for_test(Duration::from_millis(4900))` 後の `flush_debounced_save()` では保存されず `backdate_dirty_for_test(SAVE_DEBOUNCE)` 後に 1 回だけ `config.toml` へ保存されること、および存在しない ID に対して `Err` を返し `pending_save` もコマンド送信も行われないことを検証する（`I1`, `I3`, `A1`, `A3`）。
- `crates/voxid-gui/tests/adr0080_glitch_free_ducking_toggle.rs` の `adr0080_i1_i3_a1_a3_toggle_channel_ducking_strip_multi_rule_gpui`: `#[gpui::test]` 上で、ルール 0 件のチャンネルと複数ルール（2 件）を持つチャンネルに対して `VoxidApp::toggle_channel_ducking_strip` を連続実行し、0 件からの初回作成後は 2 回目以降の連打でも `config_save_count()` が増えず、対象チャンネルの全ルールにライブコマンドが送られ、`tick_waveform()` による波形履歴更新が中断しないこと、ならびに `flush_pending_save()` 後に全ルールの `enabled` が `config.toml` へ保存されることを検証する（`I1`, `I3`, `A1`, `A3`）。
- 既存テストの更新（[crates/voxid-gui/tests/adr0039_gui_ducking.rs](../../crates/voxid-gui/tests/adr0039_gui_ducking.rs)）: `adr0039_a3_gui_ducking_controls_persist_and_sync` 内の `set_ducking_rule_enabled(&rule_id, false)` の直後で `bridge.pending_save()` を確認してから `bridge.flush_pending_save()` を呼び出し、ディスク上の `!saved.ducking[0].enabled` を検証する（`ADR 0072` 準拠）。

## トレードオフ

`EngineCommand::SetDuckingRuleEnabled` に `id: String` ではなく `index: usize` を持たせることで、オーディオスレッド上での文字列照合と `Drop` に伴うヒープ解放を完全に排除し、`IpcRequest::SendCommand` の直列化にも対応できる。
一方で、制御スレッド側（`GuiEngineBridge` と `AudioEngineRuntime`）が保持する `self.config.ducking` の並び順がオーディオスレッド側の `ducking_rules` と一致している前提に依存する。

この前提は、`VoxidConfig::normalized()` による `id` 昇順正規化と、構造変更（ルール追加、削除、または他項目更新）時の `apply_structural_config` による `reload_config` 同期によって保たれる。
また、`set_ducking_rule_enabled` による設定保存を同期保存から `mark_dirty()` による 5 秒末尾デバウンス保存へ移すため、直後の強制終了時の保存欠落リスクは [ADR 0072](0072-immediate-config-save-on-edit.md) のウィンドウクローズ時およびアプリ終了時フラッシュで補う。

## 参考文献

- [ADR 0039: サイドチェインダッキングのルーティングとリアルタイム DSP](0039-sidechain-ducking-routing-and-dsp.md)
- [ADR 0059: オーディオストリームを停止しない音声プロファイル切替](0059-glitch-free-voice-profile-switching.md)
- [ADR 0072: 全編集操作の 5 秒デバウンス保存統合と終了時確実フラッシュ](0072-immediate-config-save-on-edit.md)
