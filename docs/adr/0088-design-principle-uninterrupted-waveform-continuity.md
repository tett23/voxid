# ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）

Status: accepted

## 文脈

voxid は、リアルタイムの声変換とミキシングの状態を視覚的に確かめながら操作する音声処理アプリケーションである。
利用者は、左サイドバー、ノードエディタ、インスペクタ、および右ペインで音質やルーティングを調整しながら、中央ペインの 2D 波形ビュー（および将来の [ADR 0042](0042-3d-spectrum-waterfall-panel-and-detached-window.md) による 3D スペクトラムウォーターフォールパネル）で入力、変換後、および出力の音声波形が連続的に動く様子を常に監視できる必要がある。

これまでの設計原則として、[ADR 0016](0016-ui-empty-state-design-principle.md) が Empty State 原則を、[ADR 0018](0018-non-blocking-ui-and-loading-threshold.md) が非ブロッキング UI 原則と 500 ms ローディング表示しきい値を、[ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) が SVG ベクターアイコン原則をそれぞれ定めた。
しかし、[ADR 0018](0018-non-blocking-ui-and-loading-threshold.md) は主に「モーダルオーバーレイで入力を遮断しないこと」と「500 ms 以上待機のローディング表示」を規定したものであり、メインスレッド上の同期処理や不要な `AudioIoDriver` 再起動による波形描画と波形データ供給の停止を防ぐ原則までは明文化していなかった。

その結果、個別の機能実装において、メインスレッドの 33 ms 描画ループ停止またはオーディオストリーム停止による波形途切れが繰り返し発生した。
具体的には、音声プロファイル切替（[ADR 0059](0059-glitch-free-voice-profile-switching.md)）、ドライバ導入の `Command::output()` 待機（[ADR 0062](0062-async-driver-install-nonblocking-ui.md)）、3 秒分の声質キャリブレーション解析（[ADR 0067](0067-async-voice-calibration-nonblocking-ui.md)）、連続ドラッグ中の高頻度 `File::sync_all`（[ADR 0072](0072-immediate-config-save-on-edit.md)）、ダッキング有効化切替（[ADR 0080](0080-glitch-free-ducking-toggle.md)）、およびバッファサイズ切替（[ADR 0087](0087-nonblocking-buffer-frame-switch.md)）のそれぞれで個別修正が必要になった。

したがって本 ADR では、これら一連の非停止化対応を単発のバグ修正にとどめず、voxid の恒久的な設計原則である「波形非停止原則（Waveform Continuity Principle）」として明文化する。
あわせて、実装上の禁止事項と必須パターン、`docs/specifications.md`（および `docs/mockups/README.md`）への追記内容、新規 UI 操作レビュー時の検証基準、ならびに不変条件 `I1`〜`I3` と自動検査テストを定める。

## 調査した事項

`main` ブランチ（コミット `b808a95`）および `.worktrees/adr-proposals`（コミット `2e37d03`）の関連実装と文書を調査し、以下の事実を確認した。
なお、以下の行番号と [ADR 0062](0062-async-driver-install-nonblocking-ui.md)、[ADR 0067](0067-async-voice-calibration-nonblocking-ui.md)、[ADR 0072](0072-immediate-config-save-on-edit.md)、[ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md)、ならびに [ADR 0080](0080-glitch-free-ducking-toggle.md) の存在は `main`（`b808a95`）を基準とし、[ADR 0042](0042-3d-spectrum-waterfall-panel-and-detached-window.md) と [ADR 0087](0087-nonblocking-buffer-frame-switch.md) は `.worktrees/adr-proposals` の提案中 ADR を基準としている。

### 1. 波形更新ループと音声側波形供給の仕組み

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（846 行目、1046〜1061 行目）は、`UI_TICK_INTERVAL_MS = 33`（約 30 fps）の定期タイマーでメインスレッド上の `VoxidApp::tick_ui`（1337〜1363 行目）を呼び出し、戻り値が `true` のときに `cx.notify()` で GPUI 画面を再描画している。
- `tick_ui` は先頭で `tick_waveform`（1830〜1863 行目）と `tick_loading`（1318〜1333 行目）を順に実行し、`tick_waveform` が `bridge.poll_ipc()`、`bridge.flush_debounced_save()`、および `bridge.drain_waveform_buckets(...)` を呼んで `WaveformRing`（`self.producer` と `self.consumer`）経由で `self.state.histories`（`TrackWaveformHistory`）へ波形バケットを蓄積している。
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)（717〜731 行目）の `AudioGraph::process_block` は、ブロック先頭の `drain_commands`（1065 行目）で SPSC コマンドキューからロックフリーに `EngineCommand` を消費し、オーディオスレッド上で動的メモリ確保もロックも行わずに `WaveformProducer`（`WaveformRing`）へ `WaveformBucket` を送出している。
- [ADR 0042](0042-3d-spectrum-waterfall-panel-and-detached-window.md)（提案中）は、この同じ 33 ms の `tick_ui()` ループへ `tick_spectrum()` を統合し、ロックフリー SPSC リング `SpectrumRing` 経由で 3D スペクトラムウォーターフォールを更新する設計をとっている。

### 2. 既存の非停止化 ADR とデザイン原則文書

- [docs/specifications.md](../specifications.md)（`main` `b808a95` の 310〜317 行目）および [docs/mockups/README.md](../mockups/README.md)（`main` `b808a95` の 17〜44 行目）には、[ADR 0016](0016-ui-empty-state-design-principle.md)、[ADR 0018](0018-non-blocking-ui-and-loading-threshold.md)、および [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) のデザイン原則が記録されているが、波形非停止原則は記載されていない。
- [ADR 0059](0059-glitch-free-voice-profile-switching.md) は `switch_profile` を `apply_structural_config` 経路から `EngineCommand::SetGraphNodeParam`（`dispatch_command`）と `mark_dirty()` へ移行し、プロファイル一致時の早期リターンを加えた。
- [ADR 0062](0062-async-driver-install-nonblocking-ui.md) はドライバ導入の `sh` と `osascript` の実行を `GuiDriverInstaller::spawn_install`（`std::thread::spawn` と `mpsc` チャネル）へ移し、`tick_loading` 内の `poll_driver_install` による非ブロッキング回収を導入した。
- [ADR 0067](0067-async-voice-calibration-nonblocking-ui.md) は 3 秒分の `calibrate_speaker_baseline`（YIN F0 解析）を `std::thread::spawn` と `mpsc` チャネルへ移し、`tick_loading` 内の `poll_voice_calibration` で回収して `EngineCommand::SetGraphNodeParam` でライブ反映する構成とした。
- [ADR 0072](0072-immediate-config-save-on-edit.md) は `SAVE_DEBOUNCE`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs) 74 行目）を `Duration::from_secs(5)` の末尾デバウンスへ統合し、ライブ編集時の `mark_dirty()` と、ウィンドウクローズ時およびアプリ終了時の `flush_pending_save()` により、ドラッグ中の同期 `File::sync_all` を排除した。
- [ADR 0080](0080-glitch-free-ducking-toggle.md) は `set_ducking_rule_enabled`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs) 1666〜1681 行目）を `apply_structural_config` 経路から `EngineCommand::SetDuckingRuleEnabled` と `mark_dirty()` へ移行した。
- [ADR 0087](0087-nonblocking-buffer-frame-switch.md)（提案中）は、バッファサイズ切替時の `AudioIoDriver::stop`、再構築、および `save_config_now` をワーカースレッドと `poll_buffer_switch()` へ移す設計を提案している。

### 3. `main` に残存する同期ブロッキングと `apply_structural_config` 呼び出し状況

- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（3151〜3201 行目）の `apply_structural_config` は、`vfs::save_config`（同期 `File::sync_all`）を実行したうえで、`AudioIoDriver::stop`、`rt.reload_config`、`rt.load_file_sources`、および `driver.start_with_config`（または `IpcRequest::ReloadConfig`）を同期実行する。
- 同ファイルの既存のライブ操作メソッド（`set_input_enabled`、`set_input_bypass`、`set_bus_enabled`、`set_group_enabled`、`set_graph_node_enabled`、`set_graph_node_bypass`、`set_graph_node_param`、`set_ducking_rule_enabled`、および `switch_profile`）は `apply_structural_config` を呼ばず `dispatch_command` と `mark_dirty()` を用いている。他方で、同ファイル内で `apply_structural_config` を呼んでいるのは `poll_ipc`、デバイスとグループの追加や削除やリネームや所属変更、SE キューとボタン追加、`set_file_playback_loop_enabled`（`LoopAudio` と `OneShotAudio` の種別切替）、スナップショット切替、グラフ構造変更、およびダッキングルール追加や削除や構造変更の 27 メソッド（およびテスト用ラッパー `apply_structural_config_for_test`）に限られる。
- 一方で、`main`（`b808a95`）の非テスト GUI コードにはまだ以下の 3 つの同期停止箇所が残っている。
  1. [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（3895〜3927 行目）の `VoxidApp::choose_recording_folder` は、メインスレッド上で `Command::new("osascript").output()`（macOS）および `Command::new("zenity").output()`（Linux）を同期実行している。
  2. [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（518〜560 行目）の `GuiEngineBridge::set_buffer_frames` は、[ADR 0087](0087-nonblocking-buffer-frame-switch.md) の実装前であるため、メインスレッドで `AudioIoDriver::stop` と `start_with_config` と `save_config_now` を同期実行している。
  3. [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（1689〜1703 行目）の `GuiEngineBridge::set_monitor_device` は、ネイティブ環境で `AudioIoDriver::stop` と `start_with_config` をメインスレッド上で同期実行している。

## 実装すること

本 ADR では、波形非停止原則の確立、禁止事項と必須パターンの強制、`docs/specifications.md` への反映、残存同期箇所の是正方針、および自動検査テストの追加を以下の 4 点で定める。

### 1. 波形非停止原則（Waveform Continuity Principle）の明文化

voxid の GUI およびオーディオ制御における設計原則として、「2D 波形および将来の 3D スペクトラムウォーターフォール（[ADR 0042](0042-3d-spectrum-waterfall-panel-and-detached-window.md)）について、UI 上のボタン操作、パラメータ変更、プロファイル切替、ダッキング切替、キャリブレーション、ドライバ導入、バッファサイズ変更、および設定保存（[ADR 0072](0072-immediate-config-save-on-edit.md)）によってメインスレッドの 33 ms 描画ループおよびオーディオからの波形データ供給を停止させてはならない」を定める。
ユーザーが意図的に再生や入力を停止した場合、または `Freeze` トグルを有効にした場合を除き、UI 操作やバックグラウンド処理が波形表示のフリーズやドロップアウトを起こしてはならない。

### 2. 実装上の禁止事項と必須パターン

すべての GUI ハンドラおよび `GuiEngineBridge` の実装は、次の禁止事項と必須パターンに従わなければならない。

1. **メインスレッドの同期ブロッキング禁止**: GPUI メインスレッドのイベントハンドラおよび `tick_ui()` 経路上で、同期的な重い CPU 計算（3 秒分の YIN F0 解析 `calibrate_speaker_baseline`、音声ファイルの同期デコードやエンコード等）、同期的な外部プロセス待機（`std::process::Command::output()` や `.status()`）、ならびに同期的な `AudioIoDriver::stop` および `start_with_config` を実行してはならない。また、連続ドラッグ中および単一パラメータやトグル操作のたびに同期的な `File::sync_all`（`save_config_now` や `persist_metadata_only`）を実行してはならない。
2. **非同期ワーカー + `tick_loading()` パターンの強制**: OS ダイアログや特権コマンドの起動、重いオフライン DSP 解析、外部ファイル取り込みやディレクトリ走査、およびハードウェアストリームの再構成を伴う操作は、`std::thread::spawn` と `std::sync::mpsc::channel` でバックグラウンドスレッドへ分離する。メインスレッドは即座に復帰し、[ADR 0018](0018-non-blocking-ui-and-loading-threshold.md) の `LoadingTracker`（500 ms しきい値）および二重起動防止ガードを有効化したうえで、33 ms 周期の `tick_loading()` 内での `try_recv()` ポーリングにより結果を回収して状態を更新する。同期実行へのフォールバックは、スレッドを起動できない `wasm32` 環境およびテスト用の明示的同期フラグが有効な場合のみに限定する。
3. **ロックフリー `EngineCommand` + `mark_dirty()` の強制**: 入出力およびグループの ON/OFF、ミュート、ソロ、バイパス、ゲイン、パン、遅延補正、位相反転、EQ バンドおよびマスター EQ、ノードグラフ各パラメータ、ダッキングルールの有効化と無効化、ならびに音声プロファイル切替は、オーディオスレッドにヒープ確保とロックを生じさせない `EngineCommand`（`dispatch_command`）でライブ反映し、設定永続化は `mark_dirty()` による 5 秒末尾デバウンス保存（[ADR 0072](0072-immediate-config-save-on-edit.md)）へ委ねる。
4. **`apply_structural_config` の構造変更限定**: `AudioIoDriver` の停止、設定再読込、および再起動を行う `apply_structural_config` の呼び出しは、真にオーディオグラフの構造または入出力デバイス構成が変わる操作のみに限定する。具体的には、入出力デバイスの追加と削除、グループの追加と削除と所属変更、デバイスとグループのリネーム、SE キューとボタン追加、`set_file_playback_loop_enabled` によるファイル入力種別切替、スナップショット切替、ノードおよびエッジの追加と削除と接続変更（`set_graph` と `ensure_graph` を含む）、ダッキングルールの追加と削除と構造更新（`add_ducking_rule`、`update_ducking_rule`、`remove_ducking_rule`）、ならびに外部 IPC 経由の `ReloadConfig` に限る。ON/OFF、バイパス、パラメータ変更、ダッキング有効化切替、およびプロファイル切替に `apply_structural_config` を使ってはならない。

なお、調査で確認した `main`（`b808a95`）に残存する 3 つの同期停止箇所（`choose_recording_folder` の同期 `Command::output()`、`set_buffer_frames` の同期ドライバ再構築、および `set_monitor_device` の同期 `AudioIoDriver::stop`）について、`set_buffer_frames` は [ADR 0087](0087-nonblocking-buffer-frame-switch.md) で非同期化され、`choose_recording_folder` と `set_monitor_device` は本 ADR の実装時（または先行する解消コミット）に `std::thread::spawn` + `mpsc` + `tick_loading()` 方式へ移行し、例外を残さない状態を達成する。

### 3. 文書への反映（`docs/specifications.md` および `docs/mockups/README.md`）

本 ADR の採択および実装時に、[docs/specifications.md](../specifications.md) の `## GUI` 節のデザイン原則記述群（[ADR 0016](0016-ui-empty-state-design-principle.md)、[ADR 0018](0018-non-blocking-ui-and-loading-threshold.md)、および [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) の段落群の直後）および [docs/mockups/README.md](../mockups/README.md) の `## デザイン原則` 節へ、波形非停止原則（`ADR 0088` へのリンク付き）を追記する。
追記文には、対象範囲（2D 波形および 3D スペクトラムウォーターフォール）、影響を受けてはならない 2 系統（メインスレッドの 33 ms 描画ループおよびオーディオからの波形データ供給）、禁止パターン（メインスレッドの同期計算、同期 `Command::output()`、同期 `AudioIoDriver` 停止と再起動、非構造操作への `apply_structural_config` 適用）、ならびに必須パターン（`std::thread::spawn` + `mpsc` + `tick_loading()` とロックフリー `EngineCommand` + `mark_dirty()`）を含める。

### 4. 新規 UI 操作および PR レビュー時の検証基準

新たに UI ボタン、スライダー、トグル、ショートカット、またはバックグラウンド処理を追加または変更する際は、コードレビューおよび自動検査テストで以下の 4 項目（`I3` 検証チェックリスト）を確認する。

| 項目 | 確認内容 | 合格条件 |
| --- | --- | --- |
| メインスレッド非ブロッキング | クリックおよびドラッグハンドラ、または `tick_ui()` 経路に重い同期計算、同期 `Command::output()`、同期 `AudioIoDriver::stop`、ドラッグ中の `save_config_now` が含まれないか | 0 件である（`wasm32` フォールバックとテスト用同期フラグを除く） |
| 構造変更の限定 | 変更対象が ON/OFF、バイパス、パラメータ、ダッキング切替、またはプロファイル切替のとき、`apply_structural_config` を呼んでいないか | `dispatch_command` と `mark_dirty()` のみを用いている |
| 非同期ワーカーと多重起動防止 | OS 呼び出し、重い解析、外部 I/O、またはハードウェア再構成を伴う操作が `std::thread::spawn` + `mpsc` + `tick_loading()` になっているか | 即時復帰、500 ms `LoadingTracker` 連携、進行中ガード、およびチャネル切断回復を備える |
| 波形供給と 33 ms 描画の継続 | 操作実行中および完了後にオーディオ側の `WaveformBucket` 供給とメインスレッドの `tick_ui()` が停止しないか | 自動テストで波形バケット蓄積と 0 回 `ReloadConfig`（または非同期完了）が確かめられている |

## 実装しないこと

- 既存の構造変更操作（入出力デバイスの追加や削除、グループの追加や削除や所属変更、グラフのノードやエッジの追加や削除、スナップショット切替）に対する `apply_structural_config` の廃止や、ロックフリー動的グラフトポロジ差替エンジンへの全面刷新。
- 設定ダイアログの「Save」ボタン（`save_recording_settings`）やファイルドロップ後の明示的確定操作など、[ADR 0072](0072-immediate-config-save-on-edit.md) が明示的即時保存として許容した単発操作における `persist_metadata_only` の禁止。
- `wasm32` 単一スレッド環境（`target_family = "wasm"`）における `std::thread::spawn` の強制（Web ブラウザ試用版では `AudioWorklet` と `#[cfg(target_family = "wasm")]` のフォールバックを維持する）。
- 既存の全非構造メソッドおよびテスト群に対する新規リファクタリング以外の機能追加（[ADR 0042](0042-3d-spectrum-waterfall-panel-and-detached-window.md) の 3D 描画本体や [ADR 0087](0087-nonblocking-buffer-frame-switch.md) のバッファ切替実装自体はそれぞれの ADR で実装する）。

## 型とデータ構造

本 ADR は設計原則と適合性検証を定めるものであり、コアライブラリ（`voxid`）の公開設定スキーマや `EngineCommand` の新しいバリアントは追加しない。
ただし、静的検査テスト（`crates/voxid-gui/tests/adr0088_waveform_continuity.rs`）では、`crates/voxid-gui/src/bridge.rs` 内の `apply_structural_config` 呼び出し元を分類して許可リスト照合を行うため、許可対象となる真の構造変更メソッド一覧をテスト定数 `ALLOWED_STRUCTURAL_CALLERS: &[&str]` として定義する。

```rust
// crates/voxid-gui/tests/adr0088_waveform_continuity.rs（検査用許可リスト）
const ALLOWED_STRUCTURAL_CALLERS: &[&str] = &[
    "poll_ipc",
    "add_ducking_rule",
    "update_ducking_rule",
    "remove_ducking_rule",
    "add_input_from_source",
    "add_output_from_target",
    "add_input_device",
    "add_file_audio_input",
    "add_file_audio_input_from_asset",
    "add_se_queue_input",
    "add_se_button_from_asset",
    "apply_structural_config_for_test",
    "set_file_playback_loop_enabled",
    "add_output_device",
    "remove_device",
    "add_group",
    "remove_group",
    "rename_device",
    "rename_group",
    "assign_device_group",
    "reorder_input_channel",
    "switch_snapshot",
    "set_graph",
    "ensure_graph",
    "add_graph_node",
    "remove_graph_node",
    "add_graph_edge",
    "remove_graph_edge",
];
```

`crates/voxid-gui/src/bridge.rs` の非テストコードで `apply_structural_config(` が新たに呼ばれた場合、その呼び出し元関数名が `ALLOWED_STRUCTURAL_CALLERS` に含まれていなければ静的検査テストが失敗し、レビュー時の見落としを機械的に防ぐ。

## 不変条件

- `I1`: `crates/voxid-gui/src/` の非テストコード（`wasm32` 専用分岐、`#[cfg(test)]` 以降、テスト専用メソッド、および `apply_structural_config` と `shutdown` の内部を除く）において、UI ハンドラおよび非構造設定変更メソッドによる同期的な `Command::output()` 呼び出し、同期的な `calibrate_speaker_baseline` 呼び出し、同期的な `AudioIoDriver::stop` 呼び出し、および許可リスト外の `apply_structural_config` 呼び出しが 0 件である。
- `I2`: ライブ操作（`set_input_enabled`、`set_input_bypass`、`set_bus_enabled`、`set_group_enabled`、`set_graph_node_enabled`、`set_graph_node_bypass`、`set_graph_node_param`、`set_ducking_rule_enabled`、`switch_profile`、および連続ドラッグ）と非同期バックグラウンド操作（ドライバ導入、声質キャリブレーション、アセットスキャン、および非同期バッファ切替）を実行するあいだ、`apply_structural_config` と `IpcRequest::ReloadConfig` の発生回数は 0 回であり、オーディオ側 `WaveformRing` への `WaveformBucket` 供給とメインスレッドの `tick_ui()` による波形履歴更新が途切れずに継続する。
- `I3`: [docs/specifications.md](../specifications.md) の `## GUI` 節と [docs/mockups/README.md](../mockups/README.md) の `## デザイン原則` 節に本 ADR へのリンクを含む波形非停止原則が記載されており、かつ `crates/voxid-gui/src/bridge.rs` 内のすべての `apply_structural_config` 呼び出し元が `ALLOWED_STRUCTURAL_CALLERS` に収まり、新規 UI 操作レビュー時の 4 つの検証基準と一致する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `crates/voxid-gui/src/app.rs`、`node_editor.rs`、および `bridge.rs` の非テストソース全文（違反 0 件の状態） | `Command::output()`、UI 経路の `calibrate_speaker_baseline`、構造変更と終了時以外の `AudioIoDriver::stop`、および未許可の `apply_structural_config` 呼び出しがいずれも 0 件となる | `I1` |
| 非構造メソッド群に `apply_structural_config` 呼び出しを 1 件追加した仮想ソース、または未許可関数名から呼び出したソース | 許可リスト照合が不一致を検出し、検査が失敗する | `I1, I3` |
| 稼働中の `AudioGraph` と `VoxidApp` に対し、ライブ操作（ON/OFF 1 回、連続パラメータ更新、プロファイル切替、ダッキング切替）を連続実行 | `ReloadConfig` が 0 件、`config_save_count()` が増えず（デバウンス前）、各 `tick_ui()` で `histories` へ `WaveformBucket` が継続蓄積される | `I2` |
| 非同期操作（`start_voice_calibration`、ドライバ導入、`start_asset_scan`）を開始し完了待機中の状態で `tick_ui()` と `tick_waveform()` を連続実行 | 呼び出しは即座に復帰し、完了前も `WaveformBucket` 受信と 33 ms 周期の `tick_ui()` 更新が継続し、完了後に `tick_loading()` が `true` を返して状態を反映する | `I2` |
| `ALLOWED_STRUCTURAL_CALLERS` の全 28 関数（境界ちょうど）と 29 個目の新規関数、および `docs/specifications.md` と `docs/mockups/README.md` | 文書双方に波形非停止原則と `ADR 0088` リンクが存在し、28 関数以内は通過し、29 個目の未承認呼び出しは拒否される | `I3` |

## 受けいれ条件

- `A1` (`adr0088_a1_no_main_thread_blocking_or_unapproved_structural_calls`): 静的ソース検査により、`crates/voxid-gui/src/` の非テストコードにメインスレッドの同期 `Command::output()`、同期重い解析、非構造パスの `AudioIoDriver::stop`、および `ALLOWED_STRUCTURAL_CALLERS` 外の `apply_structural_config` 呼び出しが存在しないことを検証する。
- `A2` (`adr0088_a2_waveform_continuity_across_live_and_async_operations`): 結合テストにより、ライブパラメータ変更、ON/OFF、バイパス、ダッキング切替、プロファイル切替、および非同期バックグラウンド操作の実行中も `WaveformBucket` の供給と `VoxidApp::tick_ui()` による波形更新が停止しないことを検証する。
- `A3` (`adr0088_a3_specifications_and_review_checklist_documented`): [docs/specifications.md](../specifications.md) の `## GUI` 節および [docs/mockups/README.md](../mockups/README.md) の `## デザイン原則` 節に波形非停止原則が反映され、新規 UI 操作レビュー時の検証基準とテストが整合していることを検証する。

## テスト設計

新規の適合性検査テストファイル `crates/voxid-gui/tests/adr0088_waveform_continuity.rs` を作成し、静的検査、動的結合検査、および文書整合検査を実装する。
あわせて、テスト実行時にスキップを作らない（[ADR 0079](0079-zero-skipped-tests-budget.md) 準拠）。

- `adr0088_i1_a1_no_sync_blocking_in_gui_sources`: `include_str!("../src/app.rs")`、`include_str!("../src/node_editor.rs")`、および `include_str!("../src/bridge.rs")` から `#[cfg(test)]` 以降を除いた非テスト領域を読み取り、同期 `Command::new(...).output()`、同期 `calibrate_speaker_baseline`、および許可されていない `AudioIoDriver::stop`（`apply_structural_config`、`shutdown`、および `ADR 0087` 実装後はワーカースレッド内を除く）が 0 件であることをアサートする（`I1, A1`）。なお、[ADR 0087](0087-nonblocking-buffer-frame-switch.md) による `set_buffer_frames` の非同期化と、既存の `choose_recording_folder` および `set_monitor_device` の非同期化を完了したうえで、暫定例外リストを持たない厳格検査としてパスさせる。
- `adr0088_i1_i3_a1_structural_config_callers_match_allowlist`: `crates/voxid-gui/src/bridge.rs` の非テスト領域におけるすべての `apply_structural_config(` 呼び出し位置を走査し、直近の包含関数名 `fn <name>` がすべて `ALLOWED_STRUCTURAL_CALLERS` に含まれること、かつ `set_input_enabled`、`set_input_bypass`、`set_bus_enabled`、`set_group_enabled`、`set_graph_node_enabled`、`set_graph_node_bypass`、`set_graph_node_param`、`set_ducking_rule_enabled`、および `switch_profile` が含まれないことを検証する（`I1, I3, A1`）。
- `adr0088_i2_a2_live_operations_keep_waveform_flowing`: `EmbeddedInGui` ランタイムと `VoxidApp`（`#[gpui::test]` または統合ブリッジハーネス）上で、`set_input_enabled`、`set_input_bypass`、`set_graph_node_param`（連続更新）、`set_ducking_rule_enabled`、および `switch_profile` を実行した前後および実行中に `AudioEngineRuntime::process_block` と `VoxidApp::tick_ui()` を回し、`histories` 内の `WaveformBucket` 総数（または最終サンプルタイムスタンプ）が停滞せず単調に前進し、`config_save_count()` が変化しないことを検証する（`I2, A2`）。
- `adr0088_i2_a2_async_background_tasks_do_not_stall_tick_ui`: 非同期モックまたは注入受信チャネルを用いたドライバ導入（[ADR 0062](0062-async-driver-install-nonblocking-ui.md)）と声質キャリブレーション（[ADR 0067](0067-async-voice-calibration-nonblocking-ui.md)）の実行開始直後から完了前後の複数ティックにわたって `VoxidApp::tick_ui()` を呼び出し、待機中も `tick_waveform()` による `histories` 更新が途切れず、完了後の `tick_loading()` が `true` を返して反映を完了することを検証する（`I2, A2`）。
- `adr0088_i3_a3_docs_contain_waveform_continuity_principle`: `include_str!("../../../docs/specifications.md")` と `include_str!("../../../docs/mockups/README.md")` を検査し、双方に波形非停止原則の記述および `0088-design-principle-uninterrupted-waveform-continuity.md` へのリンクが含まれることをアサートする（`I3, A3`）。

## トレードオフ

`apply_structural_config` の呼び出し元を静的許可リスト `ALLOWED_STRUCTURAL_CALLERS` で制限する方式は、真に新しい構造変更メソッドを追加した際に開発者へ許可リスト更新の手間を課す。
しかし、誤ってパラメータ変更やトグル操作から `apply_structural_config` を呼び出して音声と波形を止めてしまう回帰バグを CI 上で即座に検知できる利点が上回る。

また、非構造操作をすべて `EngineCommand` と `mark_dirty()` へ寄せることで、操作直後のクラッシュ時には最大 5 秒間の変更がディスク上の `config.toml` に未反映となる可能性がある。
この点は [ADR 0072](0072-immediate-config-save-on-edit.md) が定めるウィンドウクローズ時フック、アプリ終了フック、および `Drop` 時の確実な `flush_pending_save()` によって補完し、通常終了時の保存漏れを防ぐ。

さらに、`choose_recording_folder` や `set_monitor_device` のように OS モーダルダイアログやデバイス切替を伴う既存操作を非同期化すると、進行中状態と多重起動防止ガードのボイラープレートが増える。
それでも、すべての非ブロッキング操作を `std::thread::spawn` + `mpsc` + `tick_loading()` の単一パターンへ統一することで、`LoadingTracker`（500 ms しきい値）と 33 ms 波形描画ループとの整合性を一貫して保てる。

## 参考文献

- [ADR 0016: UI のデザイン原則と Empty State の仕様](0016-ui-empty-state-design-principle.md)
- [ADR 0018: 非ブロッキング UI 原則と 500 ms ローディング表示しきい値](0018-non-blocking-ui-and-loading-threshold.md)
- [ADR 0042: 3D スペクトラム・ウォーターフォールパネルと独立ウィンドウ分離](0042-3d-spectrum-waterfall-panel-and-detached-window.md)
- [ADR 0059: オーディオストリームを停止しない音声プロファイル切替](0059-glitch-free-voice-profile-switching.md)
- [ADR 0062: ドライバ導入処理のバックグラウンドスレッド化による非ブロッキング UI 維持](0062-async-driver-install-nonblocking-ui.md)
- [ADR 0067: 声質キャリブレーション処理のバックグラウンドスレッド化による非ブロッキング UI 維持](0067-async-voice-calibration-nonblocking-ui.md)
- [ADR 0072: 全編集操作の 5 秒デバウンス保存統合と終了時確実フラッシュ](0072-immediate-config-save-on-edit.md)
- [ADR 0075: デザイン原則: アイコンを文字や Unicode 記号で代替せず SVG ベクターアイコンで描画する](0075-design-principle-svg-icons-no-text-fallback.md)
- [ADR 0079: スキップされたテスト 0 件の予算](0079-zero-skipped-tests-budget.md)
- [ADR 0080: オーディオストリームを停止しないダッキング有効化のライブ切替](0080-glitch-free-ducking-toggle.md)
- [ADR 0087: Buf ボタン押下時のバッファサイズ切替の非同期化とエラー復帰](0087-nonblocking-buffer-frame-switch.md)
