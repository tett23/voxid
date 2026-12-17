# ADR 0067: 声質キャリブレーション処理のバックグラウンドスレッド化による非ブロッキング UI 維持

Status: accepted

## 文脈

[ADR 0038](0038-voice-conversion-engine-and-profile-management.md) および [ADR 0046](0046-right-pane-voice-conversion-panel.md) により、voxid の GUI は `VoiceConversion` ノードの `Calibrate 3s` ボタンを備えている。
しかし、現在の `Calibrate 3s` クリックハンドラは、3 秒分の音声サンプル生成、重い YIN 基本周波数（F0）推定、およびプロファイル保存をすべてメインスレッド上で同期実行している。

この同期実行は GPUI のイベントループ全体を停止させる。
その結果、キャリブレーション中は 33 ms 周期の波形更新タイマが動かず 2D 波形描画が一瞬止まり、[ADR 0018](0018-non-blocking-ui-and-loading-threshold.md) で定めた 500 ms しきい値付きの `LoadingTracker` スピナーも機能しない。

したがって本 ADR では、重い 3 秒分サンプルの YIN F0 解析をバックグラウンドスレッドへ移し、`tick_loading()` のポーリングによるライブパラメータ更新と実行中ボタンの無効化および二重起動防止を備えた非ブロッキング設計を定める。

## 調査した事項

`main` ブランチ（コミット `9e6379a`）の実装を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2220-L2237) の `render_voice_conversion_controls` は、`Calibrate 3s` ボタン（要素 ID `{id_prefix}vc-calibrate-sample`）の `.on_click` ハンドラ内で `n = (sr as usize) * 3`（48 kHz 時は 144,000 サンプル）の正弦波 `sample: Vec<f32>` を生成し、`b.calibrate_voice_conversion_node(&cal_nid, &sample, sr)` を同期呼び出ししている。
- `render_voice_conversion_controls` は、ノードエディタ内のインラインパネル（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2117-L2122)、`id_prefix = "inline-"`）と右ペイン（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L7780-L7782)、`id_prefix = ""`）の 2 箇所から呼ばれている。現状では実行中のボタン無効化や二重クリック防止ガードが存在せず、インポート行（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L21-L25)）には `pill_button_disabled` が含まれていない。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2395-L2429) の `GuiEngineBridge::calibrate_voice_conversion_node` は、`voxid::engine::calibrate_speaker_baseline(samples, sample_rate_hz)` を同期実行した後、`self.set_graph_node_param` で `"baseline_f0_hz"` と `"voice_tuning_mode"`（`"sampled"`）を設定し、さらに `active_profile` が存在する場合は `edit::set_voice_profile_baseline`、モード更新、`vfs::save_profile`、および `self.profiles` キャッシュ更新を同期実行している。
- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L528-L724) の `calibrate_speaker_baseline` は外部状態を持たない純粋関数であり、`YIN_WINDOW_SIZE = 1024`、`hop = 256` で約 559 フレームの `estimate_yin_f0`（最大ラグ 511 とウィンドウ半幅 512 の二重ループ）および 512 点 FFT を実行するため、計算負荷が高い。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2591-L2661) の `set_graph_node_param` は、`edit::set_graph_node_param` で `self.config` を更新して `self.mark_dirty()` を設定し、`GraphNodeKind::VoiceConversion` に対して `EngineCommand::SetGraphNodeParam` を送信する。受信側の `VoiceConversionProcessor::set_param`（[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L241-L270)）は `BaselineF0Hz` と `VoiceTuningMode` をヒープ割り当てやグラフ再構築なしで即時反映する。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L521)（`UI_TICK_INTERVAL_MS = 33`）および [685〜700 行目](../../crates/voxid-gui/src/app.rs#L685-L700) は 33 ms 周期タイマで `app.tick_ui()` を呼び、戻り値が `true` のときに `cx.notify()` を発行している。同ファイルの `tick_loading`（[930〜944 行目](../../crates/voxid-gui/src/app.rs#L930-L944)）は `poll_asset_scan`、`poll_external_asset_import`、および `poll_driver_install`（[983〜1015 行目](../../crates/voxid-gui/src/app.rs#L983-L1015)）を呼び出し、`std::sync::mpsc::Receiver` の `try_recv()` で結果を回収している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L9318-L9323) には `pill_button_disabled` が定義されており、`render_preflight_banner`（[1159〜1178 行目](../../crates/voxid-gui/src/app.rs#L1159-L1178)）で非同期処理進行中のボタン無効化に使われている。
- 既存テストのうち、[crates/voxid-gui/tests/adr0038_gui_voice_profiles.rs](../../crates/voxid-gui/tests/adr0038_gui_voice_profiles.rs#L256-L258) は `bridge.calibrate_voice_conversion_node` を直接同期呼び出ししている。また、[crates/voxid-gui/tests/adr0046_right_pane_vc.rs](../../crates/voxid-gui/tests/adr0046_right_pane_vc.rs#L220-L233) は `vc-calibrate-sample` クリック直後に `run_until_parked()` のみで `baseline_f0_hz > 100.0` を検証している。

なお、提案作業用ブランチ `.worktrees/adr-proposals`（コミット `2e37d03`）は `main`（コミット `9e6379a`）より前の版から分岐しているため、上記の行番号と `docs/adr/0062-async-driver-install-nonblocking-ui.md` の存在は `main` ブランチを基準としている。

## 実装すること

本 ADR では、波形描画を止めずにキャリブレーションを実行し、進行中の二重起動とテスト互換性の課題もあわせて解消するため、以下の 4 点を実装する。

### 1. バックグラウンドスレッドによる非同期 F0 解析

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` に非同期キャリブレーション開始メソッド `start_voice_calibration(&mut self, node_id: String)` を追加し、`node_editor.rs` の `Calibrate 3s` クリックハンドラは直接 `bridge` を呼ばずこのメソッドを呼び出す。
`start_voice_calibration` は先頭で `self.is_voice_calibration_in_progress()` と `self.bridge.is_none()` を検査し、いずれかが真であれば `loading_tracker` を開始せずに早期リターンする。

非 `wasm` 環境かつ同期テストフォールバックが無効な場合、`start_voice_calibration` は `bridge.config().audio.sample_rate.max(8_000)` からサンプルレート `sr` を取得し、`self.state.loading_tracker.start("Calibrating voice baseline", now_ms, false)` を呼んで `OperationId` を取得し、`voice_calibration_op_id` と `voice_calibration_node_id` へ保存する。
続いて `std::sync::mpsc::channel::<VoiceCalibrationOutcome>()` を生成し、`std::thread::spawn` で起動したワーカースレッド内で 3 秒分のサンプル生成（`(sr as usize) * 3`）および `voxid::engine::calibrate_speaker_baseline(&sample, sr)` を実行し、結果を `tx.send(...)` で送信する。
呼び出し元スレッドには `self.voice_calibration_rx = Some(rx)` を保存した時点で即座に復帰し、33 ms 周期の波形更新ループ（`tick_ui` および `tick_waveform`）を一切ブロックしない。

### 2. `tick_loading()` ポーリングによる結果回収とライブ適用

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) に、解析済みの `SpeakerBaseline` を受け取るメソッド `apply_voice_conversion_calibration(&mut self, node_id: &str, baseline: SpeakerBaseline) -> Result<SpeakerBaseline, EngineError>` を切り出す。
このメソッドは既存の `calibrate_voice_conversion_node` から解析部分だけを除いた処理を担い、`self.set_graph_node_param` による `"baseline_f0_hz"` と `"voice_tuning_mode"`（`"sampled"`）の更新、ならびに `active_profile` 存在時の `edit::set_voice_profile_baseline`、`vfs::save_profile`、および `self.profiles` の更新を行う。
`set_graph_node_param` は `EngineCommand::SetGraphNodeParam` を送信するため、オーディオグラフの再構築や音声ストリームの停止を発生させずに音声スレッドへライブ反映する。
既存の `calibrate_voice_conversion_node` は `calibrate_speaker_baseline` 実行後に `apply_voice_conversion_calibration` を呼ぶ形へ整理し、外部仕様を維持する。

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) には回収メソッド `poll_voice_calibration(&mut self) -> bool` を追加し、`tick_loading()` から `poll_driver_install()` に続けて呼び出す。
`poll_voice_calibration` は `voice_calibration_rx` に `try_recv()` を実行し、`TryRecvError::Empty` の間は何も変更せず `false` を返す。
結果（`Ok(outcome)`）を受信した場合は、`voice_calibration_rx`、`voice_calibration_node_id`、および `voice_calibration_op_id` を回収して `loading_tracker.finish(op_id)` を呼び、結果の成否に応じて適用を行う。

```text
start_voice_calibration(node_id)
  └─ std::thread::spawn: サンプル生成 + calibrate_speaker_baseline
       │
       ▼ (mpsc::channel)
tick_loading() ──► poll_voice_calibration()
                     ├─ Empty        ──► false (進行中を維持)
                     ├─ Ok(Ok(base)) ──► apply_voice_conversion_calibration
                     │                   ──► SetGraphNodeParam + save_profile ──► true (cx.notify)
                     ├─ Ok(Err(e))   ──► last_error = Some(e) ──► true (cx.notify)
                     └─ Disconnected ──► last_error = Some(...) ──► true (cx.notify)
```

`outcome.result` が `Ok(baseline)` のときは `bridge.apply_voice_conversion_calibration(&outcome.node_id, baseline)` を呼び、成功時は `self.last_error = None`、失敗時は `self.last_error = Some(err.to_string())` を設定する。
`outcome.result` が `Err(msg)` のときは `self.last_error = Some(msg)` を設定する。
また `TryRecvError::Disconnected` を検知したときも進行中状態と `loading_tracker` を解除し、`self.last_error` へワーカー切断メッセージを設定する。
結果受信またはチャネル切断を処理したときは `poll_voice_calibration` が `true` を返すため、`tick_loading()` と `tick_ui()` も `true` となり、33 ms 周期ループが `cx.notify()` を呼んで UI を再描画する。

### 3. 実行中のボタン無効化、二重起動防止、および状態表示

`VoxidApp` に状態判定メソッド `is_voice_calibration_in_progress(&self) -> bool` を追加し、`voice_calibration_op_id.is_some()`（非 `wasm` 環境では `|| self.voice_calibration_rx.is_some()`）のあいだ `true` を返す。
`start_voice_calibration` 先頭のガードとあわせ、クリック連打や他パネルからの二重起動を防ぐ。

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `render_voice_conversion_controls` は、`self.is_voice_calibration_in_progress()` が `true` のあいだ `pill_button_disabled(cal_id, "Calibrating...")` を用いてボタンを描画し、`.on_click` ハンドラを付与しない。
右ペインとノードエディタ内インラインパネルの双方が `render_voice_conversion_controls` を共有しているため、片方でキャリブレーションを開始すると双方のボタン（`vc-calibrate-sample` および `inline-vc-calibrate-sample`）が同時に無効化される。
さらに、進行中の状態表示として `self.voice_calibration_node_id.as_deref() == Some(node.id.as_str())` を満たすノードの `live_label` には `"Calibrating baseline..."` を表示し、処理が 500 ms 以上継続した場合は `loading_tracker` により上部バーのローディングスピナーも表示される。
完了して `cx.notify()` が呼ばれると、ボタンは有効な `pill_button`（ラベル `calibrate_label`、既定 `"Calibrate 3s"`）へ戻り、`live_label` は新しい `Baseline: {baseline_f0:.1} Hz | Mode: {current_mode}` を表示する。

### 4. `wasm32` および同期テスト環境向けのフォールバック

`wasm32` ターゲット（`#[cfg(target_family = "wasm")]`）では `std::thread::spawn` を使用できないため、`start_voice_calibration` は `bridge.config().audio.sample_rate.max(8_000)` からサンプルレート `sr` を取得して同じ呼び出し内で 3 秒分サンプル生成と `bridge.calibrate_voice_conversion_node(&node_id, &sample, sr)` を同期実行し、直ちに `loading_tracker.finish(op_id)` と `last_error` 更新を完了する。
`poll_voice_calibration` は `#[cfg(target_family = "wasm")]` 下で常に `false` を返す。

非 `wasm` 環境における同期テストおよび決定的テストへの対応として、`VoxidApp` に `sync_voice_calibration: bool`（既定 `false`）とテスト用メソッド `set_sync_voice_calibration_for_test(&mut self, enabled: bool)`、および非同期チャネル注入メソッド `inject_voice_calibration_rx_for_test` を設ける。
`sync_voice_calibration == true` の場合、`start_voice_calibration` はワーカースレッドを起動せず `wasm32` と同一の同期フォールバック経路を通る。
また `GuiEngineBridge::calibrate_voice_conversion_node` は既存のシグネチャのまま残し、同期ブリッジテストとの互換性を保つ。

## 実装しないこと

本 ADR では `Calibrate 3s` 実行時のメインスレッド停止解消に範囲を限定し、以下は対象外とする。

- 合成正弦波サンプルの代わりにマイク入力リングバッファから実音声を 3 秒間録音して解析する機能。
- キャリブレーション実行中のキャンセルボタンおよびバックグラウンドスレッドの途中中断（`loading_tracker.start` の `cancellable` は `false` とする）。
- `calibrate_speaker_baseline` の YIN アルゴリズムや FFT ウィンドウ長の変更による解析時間自体の短縮。
- `vfs::save_profile` による数 KB のプロファイル TOML ファイル書き込み自体の別スレッド化。

## 型とデータ構造

### `crates/voxid-gui/src/app.rs`

非同期キャリブレーションの結果型、および `VoxidApp` の追加フィールドとメソッドを以下のように定義する。

```rust
/// バックグラウンドスレッドで実行した声質キャリブレーションの結果。
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceCalibrationOutcome {
    pub node_id: String,
    pub result: Result<voxid::config::SpeakerBaseline, String>,
}

pub struct VoxidApp {
    // 既存フィールドは省略
    pub voice_calibration_op_id: Option<OperationId>,
    pub voice_calibration_node_id: Option<String>,
    #[cfg(not(target_family = "wasm"))]
    pub voice_calibration_rx: Option<std::sync::mpsc::Receiver<VoiceCalibrationOutcome>>,
    sync_voice_calibration: bool,
}
```

```rust
impl VoxidApp {
    /// 声質キャリブレーションが進行中であるとき `true` を返す。
    #[must_use]
    pub fn is_voice_calibration_in_progress(&self) -> bool;

    /// `node_id` を対象に声質キャリブレーションを開始する（非同期、またはフォールバック時は同期）。
    pub fn start_voice_calibration(&mut self, node_id: String);

    /// 完了した非同期声質キャリブレーションの結果を回収し、UI 更新が必要なら `true` を返す。
    pub(crate) fn poll_voice_calibration(&mut self) -> bool;

    /// テスト向けに同期フォールバック実行を切り替える。
    pub fn set_sync_voice_calibration_for_test(&mut self, enabled: bool);

    /// テスト向けに非同期キャリブレーションの開始状態と受信チャネルを注入する。
    #[cfg(not(target_family = "wasm"))]
    pub fn inject_voice_calibration_rx_for_test(
        &mut self,
        node_id: String,
        rx: std::sync::mpsc::Receiver<VoiceCalibrationOutcome>,
    );
}
```

### `crates/voxid-gui/src/bridge.rs`

`GuiEngineBridge` に解析済みベースラインの適用メソッドを追加する。

```rust
impl GuiEngineBridge {
    /// 抽出済みの `SpeakerBaseline` を対象ノード（`SetGraphNodeParam` 経由）と
    /// アクティブプロファイルへ適用して保存する。
    pub fn apply_voice_conversion_calibration(
        &mut self,
        node_id: &str,
        baseline: SpeakerBaseline,
    ) -> Result<SpeakerBaseline, EngineError>;
}
```

## 不変条件

- `I1`: 非 `wasm` 環境かつ `sync_voice_calibration == false` かつ `bridge` が `Some(_)` の状態で `start_voice_calibration(node_id)` を呼ぶと、呼び出し元スレッドは `calibrate_speaker_baseline` の完了を待たずに即座に復帰し、`is_voice_calibration_in_progress() == true`、`voice_calibration_node_id == Some(node_id)`、および `loading_tracker.active_count() >= 1` となる。
- `I2`: `is_voice_calibration_in_progress() == true` の状態で `start_voice_calibration` を再度呼び出しても、新規スレッド起動および新規 `OperationId` 発行は行われず、`render_voice_conversion_controls` は対象ボタン（`vc-calibrate-sample` および `inline-vc-calibrate-sample`）を無効状態（ラベル `"Calibrating..."`、`.on_click` なし）として描画し、対象ノード（`voice_calibration_node_id == Some(node.id)`）の状態ラベルに `"Calibrating baseline..."` を表示する。
- `I3`: `poll_voice_calibration()` は未完了（`TryRecvError::Empty`）の間は `false` を返して進行中状態を保ち、結果受信（`Ok(VoiceCalibrationOutcome)`）またはチャネル切断（`TryRecvError::Disconnected`）後に `tick_loading()` を呼ぶと、`loading_tracker` の該当 `OperationId` が除去されて `is_voice_calibration_in_progress() == false` となり、`Ok(baseline)` 時はオーディオグラフを再構築せずに `SetGraphNodeParam`（`BaselineF0Hz` と `VoiceTuningMode`）でノードパラメータとアクティブプロファイルを更新し、`tick_loading()` が `true` を返す。
- `I4`: `wasm` ターゲットまたは `sync_voice_calibration == true` の状態で `start_voice_calibration(node_id)` を呼ぶと、同一呼び出し内で `calibrate_voice_conversion_node` と `loading_tracker.finish` が完了して `is_voice_calibration_in_progress() == false` となり、`bridge == None` の場合は `loading_tracker` を開始せず `is_voice_calibration_in_progress() == false` のまま早期リターンする。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 非同期モードかつ `bridge` が `Some(_)` の状態で `start_voice_calibration("vc-1")` を 1 回実行 | 即座に復帰し `is_voice_calibration_in_progress() == true` となり、500 ms 未満の `tick_loading()` は `false`、500 ms 以上経過後の `tick_loading()` は `true` を返す | I1, I3 |
| 進行中（`is_voice_calibration_in_progress() == true`）の状態で `start_voice_calibration("vc-1")` を再実行、およびボタン描画 | 再実行は無視され `loading_tracker.active_count()` が増えず、右ペインとインライン双方のボタンが `"Calibrating..."` かつ `.on_click` なしになる | I2 |
| 有効な `SpeakerBaseline`（例: `f0_median_hz = 165.0`）を送信した直後に `tick_loading()` を実行 | `tick_loading()` が `true` を返し、`is_voice_calibration_in_progress() == false`、ノードの `baseline_f0_hz` と `voice_tuning_mode = "sampled"` がライブ更新され、アクティブプロファイルが保存される | I3 |
| 失敗結果 `Err(...)` または存在しない `node_id` への適用結果を受信、あるいは送信側が切断された状態で `tick_loading()` を実行 | `tick_loading()` が `true` を返し、`is_voice_calibration_in_progress() == false`、かつ `last_error` に `Some(...)` のエラーが記録される | I3 |
| `sync_voice_calibration == true`（または `wasm32`）の状態で `start_voice_calibration("vc-1")` を実行 | 呼び出し終了時点で即座にキャリブレーションと `loading_tracker.finish` が完了し、`is_voice_calibration_in_progress() == false` となる | I4 |
| `bridge == None` の状態で `start_voice_calibration("vc-1")` を実行 | `loading_tracker` に操作を追加せず、`is_voice_calibration_in_progress() == false` のまま戻る | I1, I4 |

## 受けいれ条件

- `A1` (`adr0067_a1_async_calibration_nonblocking_and_applies_on_tick`): 非同期キャリブレーション開始がメインスレッドをブロックせずに即座に復帰し、500 ms 経過後の `tick_loading()` でスピナー表示が進み、完了結果回収時の `tick_loading()` と `tick_ui()` が `true` を返して `SetGraphNodeParam` 経由のライブ更新（オーディオグラフ再構築なし）とプロファイル保存を完了し、エラーおよびチャネル切断時も安全に進行中状態を解除することを検証する。
- `A2` (`adr0067_a2_calibration_guards_reentry_and_disables_buttons`): キャリブレーション進行中に `start_voice_calibration` を再呼び出ししても多重起動されず、右ペイン（`vc-calibrate-sample`）とインラインパネル（`inline-vc-calibrate-sample`）の双方でボタンが無効状態（`"Calibrating..."` 表示、クリック不可）となり、完了後に通常状態（`"Calibrate 3s"`）へ復帰することを検証する。
- `A3` (`adr0067_a3_sync_fallback_and_bridge_compat`): `sync_voice_calibration == true` のフォールバック経路で `start_voice_calibration` が同一呼び出し内に完了すること、既存の `GuiEngineBridge::calibrate_voice_conversion_node` テストおよび `adr0046_right_pane_vc` テストが通過することを検証する。

## テスト設計

自動テストは新規ファイル `crates/voxid-gui/tests/adr0067_async_voice_calibration.rs`（`#[gpui::test]`）および既存テストスイートで構成する。
あわせて、既存の [crates/voxid-gui/tests/adr0046_right_pane_vc.rs](../../crates/voxid-gui/tests/adr0046_right_pane_vc.rs#L220-L233) は `vc-calibrate-sample` クリック直後に同期完了を期待しているため、実装時に完了ポーリング（`tick_loading()` の呼び出し）または同期フォールバックを用いる形へ更新し、既存の [crates/voxid-gui/tests/adr0038_gui_voice_profiles.rs](../../crates/voxid-gui/tests/adr0038_gui_voice_profiles.rs#L256-L258) は `GuiEngineBridge::calibrate_voice_conversion_node` の互換テストとしてそのまま維持する。

- `adr0067_i1_i3_a1_async_calibration_polls_and_applies_live`: `inject_voice_calibration_rx_for_test` を用いて未完了チャネルを注入し、500 ms 未満での `tick_loading() == false`、500 ms 経過後の `tick_loading() == true`、結果送信後の `tick_loading() == true` による `baseline_f0_hz` と `voice_tuning_mode == "sampled"` の更新および `profiles/<id>.toml` 保存を検証する（`I1`, `I3`, `A1`）。同テスト内で `Err(...)`、削除済みノード ID、チャネル切断、および `AttachedClient` またはランタイム経由の `EngineCommand::SetGraphNodeParam` 送出（`ReloadConfig` 非発生）も検証する。
- `adr0067_i1_i3_a1_real_thread_calibration_completes_nonblocking`: 実際の `Calibrate 3s` ボタン押下により `start_voice_calibration` が即座に復帰して `is_voice_calibration_in_progress() == true` となること、バックグラウンドスレッド完了後に `tick_loading()` で `baseline_f0_hz > 100.0` が反映されることを検証する（`I1`, `I3`, `A1`）。
- `adr0067_i2_a2_reentry_guard_and_disabled_button_ui`: 進行中に `start_voice_calibration` を再実行しても `loading_tracker.active_count()` が増えないこと、右ペイン（`vc-calibrate-sample`）とインラインパネル（`inline-vc-calibrate-sample`）の描画でボタンが `"Calibrating..."` 無効状態となりクリックしても再起動しないこと、および完了後に再実行可能へ戻ることを検証する（`I2`, `A2`）。
- `adr0067_i4_a3_sync_fallback_and_missing_bridge`: `set_sync_voice_calibration_for_test(true)` 有効時に `start_voice_calibration` が同一呼び出し内で `baseline_f0_hz` 更新と `loading_tracker.finish` を完了すること、および `bridge == None`（`detach_bridge_for_test`）時の早期リターンを検証する（`I4`, `A3`）。

手動確認として、ネイティブウィンドウ（`cargo run -p voxid-gui`）で音声入力を有効にして 2D 波形を表示した状態で `Calibrate 3s` をクリックし、解析中も波形描画が停止せず滑らかに更新され続けること、ボタンが `"Calibrating..."` に変わって連続クリックできないこと、および完了後に `"Calibrate 3s"` と `Baseline: ... Hz | Mode: sampled` へ切り替わることを確かめる。

## トレードオフ

結果回収に既存の 33 ms 定期 tick（`UI_TICK_INTERVAL_MS`）の `tick_loading()` ポーリングを用いるため、バックグラウンドスレッドの解析終了から UI 反映まで最大約 33 ms の遅延が生じる。
しかし、すでに `poll_asset_scan`、`poll_external_asset_import`、および `poll_driver_install` で採用している単一スレッド回収モデルと統一でき、ワーカースレッドから GPUI の `AsyncApp` へ直接通知するための追加のライフタイム管理やコールバック構造を持ち込まずに済む。

また、`apply_voice_conversion_calibration` 内の `vfs::save_profile` はメインスレッド側の結果適用フェーズに残している。
プロファイル 1 件の TOML 保存は数 KB 規模で計算コストが小さく、ここで同期保存することで `self.profiles` と `self.config` とディスク上プロファイルとの整合性を単純に保てる利点がある。
ただし将来ディスク I/O の待機も分離したくなった場合は、保存処理自体をバックグラウンド側へ移す拡張余地がある。

## 参考文献

- [ADR 0018: 非ブロッキング UI 原則と 500 ms ローディング表示しきい値](0018-non-blocking-ui-and-loading-threshold.md)
- [ADR 0038: 声変換エンジンとプロファイル管理](0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0046: 右ペインの Voice Conversion パネル独立と左インスペクタの責務分離](0046-right-pane-voice-conversion-panel.md)
- [ADR 0059: オーディオストリームを停止しない音声プロファイル切替](0059-glitch-free-voice-profile-switching.md)
- [ADR 0062: ドライバ導入処理のバックグラウンドスレッド化による非ブロッキング UI 維持](0062-async-driver-install-nonblocking-ui.md)
