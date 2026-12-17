# ADR 0059: オーディオストリームを停止しない音声プロファイル切替

Status: accepted-pending

## 文脈

現状の `voxid-gui` では、音声プロファイルを切り替えるたびにオーディオストリームと波形描画が一瞬停止する。
プロファイル切替は `VoiceConversion` ノードのパラメータ変更のみを伴い、入出力デバイスやグラフのトポロジを変更しない。
それにもかかわらず、構造変更用の設定適用パスを通過しているためである。

特に GUI のプロファイル一覧では、行要素（`prof-row-*`）の単一クリック時に `switch_profile` が発火する。
そのため、すでに選択中のプロファイルを誤ってクリックした場合や、ダブルクリックでリネーム操作を開始する際の 1 クリック目でも `switch_profile` が実行され、毎回波形描画が途切れる問題が生じている。

## 調査した事項

現在のリポジトリにおける関連実装を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（2219〜2241 行目）の `switch_profile` は、プロファイルを読み込んだ後に `edit::apply_voice_profile_to_config(&self.config, &profile)` で `next` を構築し、2233 行目で `self.apply_structural_config(next)` を呼び出している。すでに同じプロファイルが適用済みであるかを判定する早期リターンは存在しない。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（2496〜2544 行目）の `apply_structural_config` は、`next.normalized()`（2499 行目）と `vfs::save_config`（2503 行目）による同期保存を行った後、`self.runtime` が存在する場合は `AudioIoDriver::stop`（2510 行目）、`rt.reload_config`（2514 行目）、`driver.start_with_config`（2521 行目）を順に実行し、オーディオストリームを一度停止して再構築・再起動する。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（2424〜2494 行目・2564〜2585 行目）の `set_graph_node_param`、`dispatch_command`、および `mark_dirty` は、ノードのパラメータ変更時に `AudioIoDriver` を停止しない。`dispatch_command`（2564〜2577 行目）はローカルランタイムへの `rt.send_command(cmd)` または `RuntimeMode::AttachedClient` 時の `IpcRequest::SendCommand(cmd)` 経由で `EngineCommand::SetGraphNodeParam` を送信し、`mark_dirty`（2579〜2585 行目）が `pending_save = true` を設定して非同期保存へ委ねる。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（7171〜7195 行目）の `prof-row-*` は、`.on_click` ハンドラ（7181〜7195 行目）で `event.click_count() >= 2` のときに `begin_profile_rename` を呼び出し、それ以外のクリックで `b.switch_profile(&pid_sel)` を呼び出している。
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs)（1102〜1148 行目）の `apply_voice_profile_to_config` は、`next.active_profile` を更新し、`config.graph` 内の全 `GraphNodeKind::VoiceConversion` ノードに `voice_tuning_mode`、`pitch_semitones`、`formant_shift_st`、`stereo_width_pct`、`mix_pct` を反映する。さらに 1132〜1143 行目では、プロファイルに値がある場合に `target_f0_hz` と `baseline_f0_hz` も反映する。
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs)（299〜300 行目・405〜408 行目）の `VoiceConversionProcessor` は、`Sampled` モードと `LiveDynamic` モードで `target_f0_hz` と `baseline_f0_hz` を用いてピッチ補正量を計算している。
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)（39〜86 行目）の `GraphNodeParamKey` は、`VoiceTuningMode`、`PitchSemitones`、`FormantShiftSt`、`StereoWidthPct`、`MixPct` を定義しているが、`TargetF0Hz` と `BaselineF0Hz` のバリアントは未定義である。

## 実装すること

本 ADR では、プロファイル切替時の音切れと波形停止を解消するため、以下の 3 点を実装する。

### 1. `GraphNodeParamKey` への F0 パラメータ追加

`crates/voxid/src/engine/compiled_graph.rs` の `GraphNodeParamKey` に `TargetF0Hz`（`"target_f0_hz"`）と `BaselineF0Hz`（`"baseline_f0_hz"`）を追加する。
あわせて `VoiceConversionProcessor` およびグラフのパラメータ適用処理が、コマンドキュー経由の `SetGraphNodeParam` でこの 2 項目を受理して即時反映できるようにする。

### 2. 同一プロファイルかつパラメータ一致時の早期リターン

`crates/voxid-gui/src/bridge.rs` の `switch_profile` でプロファイルを読み込んだ後、`self.config.active_profile.as_deref() == Some(id)` が成り立ち、かつ `self.config.graph` 内のすべての `GraphNodeKind::VoiceConversion` ノードの対象パラメータが当該プロファイルの値と一致している場合は、`Ok(profile)` を返して早期リターンする。
比較対象は以下の 7 項目とし、`target_f0_hz` と `baseline_f0_hz` はプロファイル側に値が存在する場合に一致を検証する。

- `voice_tuning_mode`
- `pitch_semitones`
- `formant_shift_st`
- `stereo_width_pct`
- `mix_pct`
- `target_f0_hz`
- `baseline_f0_hz`

早期リターンの場合、設定の更新、`EngineCommand` の送信、および `pending_save = true` の設定（`mark_dirty`）はいずれも行わない。

### 3. コマンドキュー経由の即時パラメータ更新と非同期保存

早期リターンに該当しない場合は、`apply_structural_config` を呼び出さずに `edit::apply_voice_profile_to_config` の結果を `next.normalized()` で正規化し、`self.config` を更新する。
続いて、グラフ内の各 `GraphNodeKind::VoiceConversion` ノードに対して、`dispatch_command` 経由で `EngineCommand::SetGraphNodeParam` を即時送信する。
送信対象は基本 5 項目（`VoiceTuningMode`、`PitchSemitones`、`FormantShiftSt`、`StereoWidthPct`、`MixPct`）に加え、プロファイルが保持する `TargetF0Hz` と `BaselineF0Hz` とする。

`dispatch_command` を使うことで、ローカルランタイム保持時だけでなく `RuntimeMode::AttachedClient` 時も IPC（`IpcRequest::SendCommand`）経由でオーディオストリームを止めずにパラメータを反映できる。
その後、`self.profiles` キャッシュの該当エントリを更新（未登録時は追加して `id` 順ソート）し、`self.mark_dirty()` を呼び出して `pending_save = true` を設定することで、設定ファイルの永続化を非同期デバウンス保存へ委ねる。

## 実装しないこと

- 入出力デバイスの変更やグラフ構造の変更など、再構築が本来必要な操作における `apply_structural_config` の廃止。
- `crates/voxid-gui/src/app.rs` における `prof-row-*` のクリック・ダブルクリックイベント構造やリネーム UI の変更。

## 不変条件

- `I1`: `self.config.active_profile.as_deref() == Some(id)` かつ `self.config.graph` 内のすべての `VoiceConversion` ノードの対象 7 パラメータ（`voice_tuning_mode`、`pitch_semitones`、`formant_shift_st`、`stereo_width_pct`、`mix_pct`、およびプロファイルに設定された `target_f0_hz` と `baseline_f0_hz`）が対象プロファイルと一致している状態で `switch_profile(id)` を呼び出した場合、`AudioIoDriver` の停止・再起動、`EngineCommand` の送信、および `pending_save = true` の設定はいずれも行われない。
- `I2`: 異なるプロファイルへの `switch_profile(id)`、または対象 7 パラメータのいずれかが一致しない状態での `switch_profile(id)` を実行した場合、`AudioIoDriver::stop` および `start_with_config` は呼ばれず、グラフ内の各 `VoiceConversion` ノードに対して一致する `EngineCommand::SetGraphNodeParam` が送信され、`self.config` の正規化・更新と `self.profiles` キャッシュ更新後に `pending_save == true` となる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| アクティブプロファイル `A` とグラフ内 `VoiceConversion` の 7 パラメータが一致した状態で `switch_profile("A")` を実行 | コマンド送信、`pending_save` 設定、ドライバ再起動のいずれも発生せず `Ok(A)` を返す | I1 |
| アクティブプロファイル `A` の状態で `switch_profile("A")` を実行するが、グラフ内の `target_f0_hz` 等 7 パラメータの 1 つ以上が `A` と不一致 | `AudioIoDriver` を停止せず、各 `VoiceConversion` ノードへ必要な `SetGraphNodeParam` が送信され `pending_save == true` となる | I2 |
| アクティブプロファイル `A`（または `None`）の状態で別プロファイル `B` へ `switch_profile("B")` を実行 | `AudioIoDriver` を停止せず、各 `VoiceConversion` ノードへ `SetGraphNodeParam` が送信され、`active_profile == Some("B")`、`self.profiles` 更新、および `pending_save == true` となる | I2 |
| グラフ内に `VoiceConversion` ノードが 0 個の状態で別プロファイル `B` へ `switch_profile("B")` を実行 | `AudioIoDriver` を停止せず、`SetGraphNodeParam` は 0 件送信され、`active_profile == Some("B")` かつ `pending_save == true` となる | I2 |

## 受けいれ条件

- `A1` (`adr0059_a1_switch_profile_noop_does_not_mark_dirty_or_restart`): すでにアクティブかつ対象 7 パラメータが一致するプロファイルへの `switch_profile` 呼び出しが no-op となり、オーディオ停止も `pending_save = true` も発生しないことを検証する。
- `A2` (`adr0059_a2_switch_profile_applies_params_without_stopping_audio`): 異なるプロファイルへの `switch_profile` 呼び出しが `AudioIoDriver` を停止・再起動せずに `SetGraphNodeParam` コマンド（`TargetF0Hz` と `BaselineF0Hz` を含む）と `pending_save = true` のみでパラメータを反映することを検証する。

## テスト設計

`crates/voxid-gui` および `crates/voxid` のテストスイートに以下のテストを追加し、状態遷移、コマンド送信、および保存フラグを検証する。

- `adr0059_i1_a1_switch_profile_noop_when_active_and_synced`: アクティブプロファイル `A` と一致するグラフパラメータの状態で `switch_profile("A")` を呼び出し、`pending_save` が `false` のままであり、`EngineCommand` が送信されず、ランタイムとドライバの状態が維持されることを検証する（`I1`, `A1`）。
- `adr0059_i2_a2_switch_profile_updates_voice_conversion_without_stop`: プロファイル `A` から `B` へ切り替えた際（および `A` とパラメータ不一致の状態で `A` を再選択した際）に、`AudioIoDriver` の停止・再構築が発生せず、全 `VoiceConversion` ノードへ `VoiceTuningMode`、`PitchSemitones`、`FormantShiftSt`、`StereoWidthPct`、`MixPct`、`TargetF0Hz`、および `BaselineF0Hz` の `SetGraphNodeParam` が送信され、`self.config` の正規化更新、`self.profiles` キャッシュ更新、および `pending_save == true` が成り立つことを検証する（`I2`, `A2`）。

## トレードオフ

プロファイル切替時の設定保存を `apply_structural_config` による同期保存（`vfs::save_config`）から `pending_save = true` による非同期デバウンス保存へ変更するため、切替操作直後のファイル I/O ブロッキングを回避できる。
一方で、切替直後にデバウンス完了および終了時フラッシュ（`flush_pending_save`）を待たずプロセスが強制終了した場合は、直近の `active_profile` 変更がディスク上の設定ファイルに残らない可能性がある。

## 参考文献

なし
