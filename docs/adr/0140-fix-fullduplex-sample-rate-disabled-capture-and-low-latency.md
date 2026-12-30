# ADR 0140: 無効入力の非オープン化、FullDuplex 異レート修正、低遅延 VC 配線、および [ADR 0134](0134-startup-master-and-bus-fade-in-ramp.md) と既存音声不変条件の整合

Status: superseded {"changes":[{"part":"実装すること / 1. 無効入力の非オープン化と `SetInputEnabled` による動的開閉（枠を起動時に確保する決定）","by":["docs/adr/0279-add-inputs-without-stopping-other-streams.md"],"kind":"supplement","note":"動いている間に足した入力の枠は、差し替えの前に制御スレッドで確保する。"}]}

## 文脈

`Buf = 512` 構成の実機計測において、総遅延 `29.5 ms` の発生、特定機器の無波形および停止、ならびに未接続の無効デバイスによる `DEGRADED` 表示の 3 問題が観測された。
これらは単一の不具合ではなく、無効入力に対する OS ストリームの事前オープン、`MacOsFullDuplexStream` の異サンプルレート構成、`VoiceConversionLatencyMode::LowLatency` の操作経路欠落、および `ADR 0134` のフェード実装と既存音声不変条件との衝突が重なって発生している。

本 ADR では、実機環境での低遅延運用（`<= 16 ms` および `<= 5 ms` の達成条件の明確化を含む）、オーディオ入出力の安定性回復、ならびに `ADR 0134` と [ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md) および [ADR 0015](0015-realtime-audio-io-and-file-sources.md) 等の決定論的契約の両立を定める。

## 調査した事項

`main`（コミット `1c3e46c22397f0332a293fb93f3317fb194d5bbe`）および実機調査レポート（`docs/research/2026-12-18-buf512-latency-waveform-and-disconnect.md`）を調査し、以下の 4 点を確認した。

- **無効入力の無条件オープンと遅延および `DEGRADED` への波及**: [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1211-L1240) の `PlatformAudioIoDriver::start_with_config_recoverable` および [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1344-L1372) の `start_timer_fallback_inner` は `inp.enabled` を検査せず、`enabled = false` の物理入力（`in-7`: AirPods Pro）に対しても `open_macos_capture_stream` を呼び出している。
  その結果、切断時は `faulted_slots` が増加してトップバーが `DEGRADED` 表示になり、接続時は `BluetoothHALPlugIn_StartIO` が発火して AirPods Pro が `24,000 Hz` HFP モードへ遷移し、`in_dev:240` が総遅延へ加算される。
  さらに [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L211-L230) の `select_clock_plan_with_resolver` および [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L459-L471) の `CaptureBridgePool::asrc_buffer_frames` も `inp.enabled` を除外していない。

- **`MacOsFullDuplexStream` の異サンプルレート失敗**: [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1842-L1851) の `build_full_duplex_auhal_setup_steps` は、Bus 1（入力側）を `dev_rate_hz`（例として Steinberg UR22mkII の `44,100 Hz`）、Bus 0（出力側）を `SAMPLE_RATE_HZ`（`48,000 Hz`）に設定する。
  実機 CoreAudio AUHAL プローブにより、`bus1=44100.0` かつ `bus0=48000.0` の構成では初期化は成功するものの、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1754-L1766) の `AudioUnitRender` が全コールバックで `OSStatus = -10863`（`kAudioUnitErr_CannotDoInCurrentContext`）を返し、`input_scratch` が `[0.0, 0.0]` でゼロ埋めされることを確認した。

- **低遅延構成の数学的限界と `LowLatency` 未配線**: `48,000 Hz` 基準で `Buf = 512` は出力バッファ単体で `10.667 ms` を消費するため、他要素がすべて `0` でも `<= 5 ms`（`240 frames`）は数学的に達成できない。
  `<= 5 ms` には `Buf <= 128` かつ VC 無効またはバイパスが必要であり、VC 有効のまま `<= 16 ms`（`768 frames`）を満たすには `Buf = 128` または `Buf = 256` と `VoiceConversionLatencyMode::LowLatency`（`fft_size = 256`、`5.333 ms`）の組み合わせが必要となる。
  しかし、`VoiceConversionLatencyMode::LowLatency` は `config.rs` と `voice_conversion.rs` に実装済みである一方、[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L1521-L1565) の `write_voice_profile_dsp_params`、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L78-L106) の `GraphNodeParamKey`、および `voxid-gui` のインスペクタおよびノード操作 UI に配線されていない。

- **`ADR 0134` と既存音声不変条件の衝突**: [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1787-L1801) の `CompiledStep::Group` は、`!group_enabled` かつ整定済みの `settled_off` 分岐で `output_buffer` を `[0.0, 0.0]` で埋めており、[ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md) の「グループ `OFF` はバイパス（素通り）」の契約を破壊している。
  また、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L578-L580) の `AudioGraph` が起動時から `graph_swap_fade` を `0.0 -> 1.0` に設定し、[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L517-L560) の `CaptureBridgePool::consume_slots` が非 ASRC かつ決定論的経路でも `MAX_PRIME_WAIT_FRAMES` 待機と `prime_fade` を適用するため、1 ブロック単位の決定論的テスト（[ADR 0015](0015-realtime-audio-io-and-file-sources.md)、[ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md)、および [ADR 0129](0129-fix-device-mute-mon-audio-and-waveform-drop.md)）が失敗または減衰する。

## 実装すること

### 1. 無効入力の非オープン化と `SetInputEnabled` による動的開閉

`PlatformAudioIoDriver::start_with_config_recoverable`、`start_timer_fallback_inner`、`select_clock_plan_with_resolver`、および `CaptureBridgePool::asrc_buffer_frames` は、`inp.enabled == false` の入力を OS キャプチャストリームのオープン対象、クロック計画の直接入力判定、および `asrc_buffer_frames` 集計対象から除外する。
ただし、将来 `SetInputEnabled` で有効化される場合に備え、`CaptureSlot` と `OwnedSharedRing` 自体は起動時に事前確保して無音状態を維持し、オーディオスレッドの再構成を不要とする。

ライブ動作中に `SetInputEnabled { id, enabled }` を受信したとき、制御スレッド（`PlatformAudioIoDriver` または GUI ブリッジ）は対象の OS キャプチャストリームを動的に開閉する。
`enabled: false -> true` では対応スロットの `MacOsCaptureStream` を新規オープンして `CaptureProducer` へ接続し、`enabled: true -> false` ではストリームを停止して閉じ、リングへの書き込みを止める。
これにより、無効な Bluetooth マイクの HFP 24 kHz 強制遷移、`in_dev:240` の混入、および切断時の `DEGRADED` 誤報を解消する。

### 2. `MacOsFullDuplexStream` の異サンプルレート対応とフォールバック

`select_clock_plan_with_resolver` および `MacOsFullDuplexStream::open_recoverable` では、単一物理デバイスの入出力ネイティブサンプルレートが `SAMPLE_RATE_HZ`（`48,000 Hz`）と一致しない場合（例として `44,100 Hz`）に、`Bus 1` と `Bus 0` で異なるサンプルレートを設定しない。
具体的には、デバイス実測レートが `48,000 Hz` と異なる場合、`MacOsFullDuplexStream` は Bus 0 と Bus 1 の双方をデバイスのネイティブサンプルレートで構成して AUHAL 外部（ソフトウェア側）で `48,000 Hz` と相互リサンプリングするか、または `OutputCallbackDirect` 相当の分離経路（`MacOsDirectOutputDriver` と `MacOsInputStream` ＋ `CaptureBridgePool` のソフトウェア ASRC）へフォールバックする。

実機 AUHAL での単体フルデュプレックスと分離経路の安定性は、`AudioUnitRender` が `OSStatus == 0` を返し続けることを条件に選択し、`OSStatus != 0` が発生した場合は無音を握りつぶさず異常カウンタまたはフォールバック経路で回復可能にする。
この変更により、Steinberg UR22mkII（`44,100 Hz`）が OS 既定出力かつ入力として選ばれた場合でも `OSStatus = -10863` による無音化を防ぐ。

### 3. `VoiceConversionLatencyMode::LowLatency` の全経路配線と低遅延案内

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L1521-L1565) の `write_voice_profile_dsp_params` に `latency_mode` の出力を追加し、プロファイル設定と `VoiceProfile` ノードのパラメータを同期する。
あわせて、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L78-L106) の `GraphNodeParamKey` に `LatencyMode` バリアントを追加し、ライブ更新およびコンパイル済みグラフ構築で `VoiceConversionLatencyMode::LowLatency`（`fft_size = 256`、`5.333 ms`）を即時反映できるようにする。

`crates/voxid-gui` のノードインスペクタおよびボイスプロファイル操作 UI には、`Standard`（`512`）と `LowLatency`（`256`）を切り替えるコントロールを追加する。
これにより、利用者は `Buf = 128` または `256` と `LowLatency` の組み合わせで VC 有効のまま `<= 16 ms` を達成できる。
なお、`Buf = 512` 単体で `10.67 ms` を消費するため `<= 5 ms` には `Buf <= 128` かつ VC バイパスが必要である点は仕様書に明記する。

### 4. `ADR 0134` と `ADR 0104` および決定論的オーディオ不変条件の整合

本節は `ADR 0134` の不変条件および実装の衝突箇所を次のように修正し、[ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md) および既存テスト契約を回復する。

- **グループ `OFF` のバイパス復帰（[ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md) 準拠）**: `CompiledStep::Group` において、`!group_enabled || group_bypass` の整定状態および遷移中は、無音（`[0.0, 0.0]`）ではなく入力信号（`self.scratch`）をグループ `out` へバイパス（素通り）させる。
  メンバーノードの `output_buffer` のみリセット整定後にゼロ化し、グループ出口は常にドライ入力とウェット処理結果のクロスフェードまたは素通りを保つ。
  これにより、`ADR 0104` の `I1` および `I2` と `ADR 0134` のクリックレス遷移を両立させる。

- **`AudioGraph` の決定論的 1 ブロック契約の保護**: `AudioGraph::new` 直後の `graph_swap_fade` は初期値 `1.0`（整定済み）とし、起動時フェードインは `DirectCallbackProcessor`（実 I/O ドライバ層）のみが担う。
  `AudioGraph` 側の `graph_swap_fade` は `EngineCommand::SwapCompiledGraph` を受信したときにのみ `0.0 -> 1.0` のフェードインを開始する。
  これにより、`AudioGraph::process_block` を直接呼び出す決定論的 1 ブロック単体テストおよび統合テスト（[ADR 0015](0015-realtime-audio-io-and-file-sources.md)、[ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md)、[ADR 0129](0129-fix-device-mute-mon-audio-and-waveform-drop.md)）のサンプル 0 以降の期待値を維持する。

- **`CaptureBridgePool` のプライミング待機およびフェードの限定**: `CaptureBridgePool::consume_slots` における `MAX_PRIME_WAIT_FRAMES` 待機および `prime_fade` は、`slot.asrc.enabled == true` の実機 ASRC スロットに限定して適用する。
  `asrc.enabled == false` の同期または決定論的テストスロットでは、プライミング待機と `0.0 -> 1.0` フェードを掛けずに即座に `read_frames` して決定論的出力を保証する。

## 実装しないこと

- `VoiceConversion` の STFT サイズを `256` 未満（例として `128`）へ縮小すること（周波数分解能低下により `47-600 Hz` 音声変換が破綻するため）。
- `Buf = 512` のまま総遅延 `<= 5 ms` を達成するためのバッファ欺瞞や遅延メトリクス算出式の改変。
- 非物理入力（`LoopAudio` や `OneShotAudio`）に対する `SetInputEnabled` 時の OS デバイスストリーム生成。

## 型とデータ構造

[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L78-L106) の `GraphNodeParamKey` に `LatencyMode` を追加する。

```rust
pub enum GraphNodeParamKey {
    // 既存バリアント省略
    VoiceTuningMode,
    LatencyMode,
    TargetF0Hz,
    // ...
}
```

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L1521-L1565) の `write_voice_profile_dsp_params` は `profile.latency_mode` を `"latency_mode"` キーとして TOML マップへ書き込む。

## 不変条件

- `I1`: `PlatformAudioIoDriver` 起動時およびタイマーフォールバック起動時、`inp.enabled == false` の入力に対して OS キャプチャストリームは開かれず、`faulted_slots` および `asrc_buffer_frames` に計上されない。
- `I2`: `SetInputEnabled { id, enabled }` を実行すると、対象が物理入力、システム音声、またはアプリ音声である場合にかぎり、`enabled == true` で OS キャプチャストリームが開かれ、`enabled == false` で閉じられる。
- `I3`: `MacOsFullDuplexStream` またはフォールバック経路は、入出力同一物理デバイスのネイティブサンプルレートが `48,000 Hz` 以外のとき（例として `44,100 Hz`）も `OSStatus = -10863` を起こさず、有効な入力フレームをグラフへ供給する。
- `I4`: `GraphNodeParamKey::parse("latency_mode")` は `Some(GraphNodeParamKey::LatencyMode)` を返し、`VoiceConversionLatencyMode::LowLatency` 適用時の `graph_latency_frames` は `256`（`48,000 Hz` で `5.333 ms`）となる。
- `I5`: `CompiledStep::Group` は、`!group.enabled || group.bypass` のとき無音出力ではなくグループ `in` の信号をグループ `out` へバイパスし（[ADR 0104](0104-node-group-off-bypasses-remove-byp-button.md) `I1, I2` 準拠）、状態遷移時はクリックレスなクロスフェードを保つ。
- `I6`: `AudioGraph::new` 直後の `process_block` および `asrc.enabled == false` スロットの `CaptureBridgePool::consume_slots` は、起動フェードやプライミング待機による減衰を行わず、1 ブロック目から決定論的なゲイン `1.0` の出力を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `enabled = false` かつ未接続の物理入力を含む構成でドライバを起動する | キャプチャストリームが開かれず、`faulted_slots == 0` かつ `asrc_buffer_frames == 0` となる | `I1` |
| 無効な物理入力に対して `SetInputEnabled { enabled: true }` と `false` を順に送る | `true` でストリームが開き、`false` で閉じて他スロットに影響しない | `I2` |
| ネイティブレート `44,100 Hz` の同一デバイスを入出力に指定して起動する | `OSStatus = -10863` が発生せず、非ゼロ入力信号がグラフへ到達する | `I3` |
| `VoiceConversion` / `VoiceProfile` ノードへ `LatencyMode = LowLatency` を設定する | `graph_latency_frames == 256` となり、`Buf = 128` 時に `<= 16 ms` を満たす | `I4` |
| 非空グループを `enabled = false` にして非ゼロ信号を入力する | 無音にならず入力信号がそのままグループ `out` へ素通りする | `I5` |
| `AudioGraph::new` 直後に 1 ブロック処理と `asrc.enabled == false` 読み出しを行う | サンプル 0 から減衰なしの期待値が出力される | `I6` |

## 受けいれ条件

- `A1`: `crates/voxid` のテストで、無効入力の非オープン、`SetInputEnabled` の動的開閉、`LowLatency` の `edit.rs` / `GraphNodeParamKey` 配線、グループ `OFF` のバイパス維持、および 1 ブロック決定論的処理が検証される。
- `A2`: `crates/voxid-gui` のテストで、`VoiceConversion` / `VoiceProfile` の `LatencyMode` 切替 UI が描画され、変更がエンジンへ反映されることが検証される。
- `A3`: 既存の回帰テスト `adr0015`、`adr0104`、`adr0123`、および `adr0129` がすべてパスする。
- `A4`: macOS 実機（Steinberg UR22mkII `44,100 Hz` および AirPods Pro 切断状態）で、Steinberg 入力波形が正常動作し、かつトップバーが `DEGRADED` にならないことが確認される。
- `A5`: `docs/specifications.md` に本 ADR の変更（無効入力の動的オープン、`LowLatency` 設定、および `Buf <= 128` と `<= 5 ms` / `<= 16 ms` の遅延条件）が反映される。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、不変条件および受けいれ条件の番号を接頭辞に含める。

- `crates/voxid/tests/adr0140_io_and_latency.rs` に以下のテストを追加する。
  - `adr0140_i1_a1_disabled_input_skips_capture_and_asrc`: `enabled = false` の物理入力が `select_clock_plan_with_resolver` と `asrc_buffer_frames` から除外されることを検証する。
  - `adr0140_i2_a1_set_input_enabled_toggles_capture_stream`: `SetInputEnabled` により無効スロットが動的に開閉されることを検証する。
  - `adr0140_i3_a1_fullduplex_non_48k_plan_avoids_mismatched_rates`: `44,100 Hz` 同一デバイス構成で異レート AUHAL 設定またはエラー握りつぶしを避け、リサンプリング経路へ乗ることを検証する。
  - `adr0140_i4_a1_low_latency_param_and_edit_sync`: `write_voice_profile_dsp_params` と `GraphNodeParamKey::LatencyMode` が `fft_size = 256`（`256 frames`）へ反映されることを検証する。
  - `adr0140_i5_a1_group_off_bypasses_without_silence`: `ADR 0134` のクロスフェード導入後もグループ `OFF` がバイパスになることを検証する。
  - `adr0140_i6_a1_deterministic_one_block_without_startup_attenuation`: `AudioGraph::new` 直後および非 ASRC `CaptureBridgePool` の 1 ブロック出力が減衰しないことを検証する。
- `crates/voxid-gui/tests/` に `adr0140_i4_a2_low_latency_mode_selector` を追加し、UI から `LowLatency` を選択できることを検証する。
- 実機確認手順（`A4`）として、Steinberg UR22mkII を OS 既定出力に設定し、AirPods Pro を切断した状態で `voxid-gui` を起動し、トップバーが `DEGRADED` でないことと `in-4` 波形が動作することを目視確認する。

## トレードオフ

無効な物理入力を起動時に開かない設計にすると、利用者が後からその入力を `ON` に切り替えた瞬間にデバイスオープンの処理遅延（数ミリ秒〜数十ミリ秒）が制御スレッド上で発生する。
しかし、事前オープンによる Bluetooth 機器の HFP 強制遷移と切断時の `DEGRADED` 誤報という実害のほうが大きいため、リングバッファのみ事前確保して OS ストリームは `SetInputEnabled` 時に開く方式を採る。

また、`AudioGraph` の初期フェードインを `DirectCallbackProcessor` 側へ限定すると、単体で `AudioGraph` を直接駆動するテストでは起動フェードが掛からない。
これは実機出力経路（`DirectCallbackProcessor`）でのクリックレス起動を維持しつつ、テストおよびオフライン処理での決定論的 1 ブロック契約を守るための意図的な分離である。

## 参考文献

- `docs/research/2026-12-18-buf512-latency-waveform-and-disconnect.md`（`main` 上の実機調査レポート）
- [ADR 0015: リアルタイム音声入出力ランタイムとファイル音源入力（ループおよびワンショット）](0015-realtime-audio-io-and-file-sources.md)
- [ADR 0104: グループおよびグループ内ノードの OFF 自動バイパス化とグループ内 BYP ボタン削除](0104-node-group-off-bypasses-remove-byp-button.md)
- [ADR 0111: 物理デバイス波形キャプチャおよび復帰の修正](0111-physical-device-waveform-capture-and-recovery.md)
- [ADR 0123: Buf = 512 音割れおよび低遅延の修正](0123-fix-buf-512-crackling-and-low-latency.md)
- [ADR 0129: デバイスミュート・モニター音声・波形欠落の修正](0129-fix-device-mute-mon-audio-and-waveform-drop.md)
