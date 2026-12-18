# ADR 0111: 物理デバイスの波形キャプチャ失敗時の回復と AUHAL 接続および選択チャンネル整合の修正

Status: proposed

## 文脈

voxid では、物理入力デバイスを追加して録音やモニタリングを行う際、中央ペインの 2D 波形ビューへ入力および出力の波形を継続的に描画する必要がある。
しかし、指示者から「物理デバイスの波形出てない」との報告があり、`main` ブランチのオーディオ駆動経路および GUI 入力追加経路を調査した結果、無波形または別チャンネル選択を引き起こす 4 つの不具合が特定された。

第一に、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) のドライバ起動および再起動経路が `PlatformAudioIoDriver::start_with_config` の失敗を無視しており、失敗時に `AudioGraph` が破棄されて `PlatformAudioIoDriver` が `IoDriverBackend::Idle` のまま停止し、波形生成が止まる。
第二に、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) の `open_macos_capture_stream` が macOS 入力ストリームのオープン失敗を `Option` で握りつぶしているため、キャプチャ失敗の原因が GUI へ伝わらずサイレントに無波形になる。
第三に、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) の `MacOsFullDuplexStream::open_recoverable` が `K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE` の設定前に Bus 1 の `K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT` を `SAMPLE_RATE_HZ` 固定で設定しており、物理デバイスとの `FullDuplexCallback` 接続に失敗または無波形化しうる。
第四に、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp::add_picked_input` が、正規化ソート後の `inputs` 長から末尾インデックスを計算して `ChannelId` を選択しているため、`VoxidConfig::normalized` による `id` 順ソート後に別チャンネルが選択されうる。

これらはいずれも [ADR 0087](0087-nonblocking-buffer-frame-switch.md) の回復保証および [ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) の波形非停止原則に反するため、本 ADR では 4 箇所すべての修正方針と不変条件を定める。

## 調査した事項

`main` ブランチ（コミット `36073d4`）のコードを調査し、以下の事実を確かめた。

### 1. `GuiEngineBridge` における `start_with_config` 失敗時の `AudioGraph` 破棄

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) では、非同期バッファ切替ワーカーの `begin_buffer_frames_switch`（866〜893 行目）だけが `PlatformAudioIoDriver::start_with_config_recoverable` と `start_timer_fallback` を用いている。
一方で、残りの以下 4 つのドライバ起動および再起動経路は `start_with_config` を呼び出してエラーを破棄している。

- `GuiEngineBridge::startup`（381〜385 行目）は `runtime.take_graph()` で取り出した `AudioGraph` を `io_driver.start_with_config(graph, &config)` へ渡し、`Err(_err)` を無視している。
- `GuiEngineBridge::update_buffer_frames`（787〜789 行目）は `let _ = new_driver.start_with_config(graph, &self.config);` としてエラーを無視している。
- `GuiEngineBridge::spawn_monitor_driver_restart`（2411〜2413 行目）は別スレッド内で `let _ = driver.start_with_config(graph, &config_snapshot);` を実行し、`poll_monitor_device_switch`（2373〜2403 行目）へエラーや警告を返していない。
- `GuiEngineBridge::apply_structural_config_impl`（4077〜4081 行目）は `let _ = driver.start_with_config(graph, &norm);` としてエラーを無視している。

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)（786〜805 行目）の `start_with_config` は `start_with_config_recoverable(graph, config).map_err(|(_, err)| err)` であり、失敗時に所有権を受け取った `AudioGraph` をそのままドロップする。
そのため、物理デバイスオープンに失敗すると `io_driver` は `IoDriverBackend::Idle` のままになり、`AudioGraph::process_block` が駆動されず波形バケットが生成されなくなる。

### 2. `open_macos_capture_stream` による入力キャプチャエラーの握りつぶし

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)（604〜636 行目）の `open_macos_capture_stream` は戻り値型が `Option<crate::io_macos::MacOsCaptureStream>` である。
`InputSourceKind::PhysicalDevice`、`InputSourceKind::SystemAudio`、および `InputSourceKind::Application` の各分岐では、`MacOsInputStream::open` や `MacOsProcessTapStream::open_system_audio`、および `open_application` が返した `Result<_, EngineError>` に対して `.ok()` を呼び出し、エラー内容を破棄している。

呼び出し元である `PlatformAudioIoDriver::start_with_config_recoverable`（841〜849 行目）および `start_timer_fallback_inner`（964〜971 行目）は、`None` を受け取ると `producer.mark_faulted()` と `self.faulted_slots` のインクリメントのみを行う。
[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（3189〜3194 行目）には `backend_warnings` を排出する `GuiEngineBridge::take_warnings` が存在するものの、キャプチャオープン失敗の理由は記録も通知もされない。

### 3. `MacOsFullDuplexStream::open_recoverable` における AUHAL 設定順序とサンプルレート固定

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)（1199〜1264 行目）の `MacOsFullDuplexStream::open_recoverable` は、`new_hal_unit()` で AUHAL ユニットを生成した後、1223〜1233 行目で以下の順にプロパティを設定している。

1. `set_hal_io_enable(unit, K_AUDIO_UNIT_SCOPE_INPUT, 1, true)`
2. `set_hal_io_enable(unit, K_AUDIO_UNIT_SCOPE_OUTPUT, 0, true)`
3. `AudioUnitSetProperty(unit, K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT, K_AUDIO_UNIT_SCOPE_OUTPUT, 1, ...)` に `stereo_f32_asbd(SAMPLE_RATE_HZ)` を設定

この時点では `K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE` がまだユニットへ割り当てられていない。
`CURRENT_DEVICE` の設定は後続の 1253 行目で呼ばれる `set_hal_device_and_render_callback`（945〜990 行目）内で行われている。
一方で、正常に入力キャプチャを行っている `MacOsInputStream::open`（645〜690 行目）は、先に `device_sample_rate(dev_id)` でデバイス実サンプルレート `dev_rate` を取得し、`CURRENT_DEVICE` を設定した後に `stereo_f32_asbd(dev_rate)` で Bus 1（Scope `K_AUDIO_UNIT_SCOPE_OUTPUT`）の `STREAM_FORMAT` を設定している。

### 4. `add_picked_input` における選択 `ChannelId` の計算誤り

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)（2321〜2346 行目）の `VoxidConfig::normalized` は、`inputs` を `d.id` の昇順にソートする。
しかし、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（2472〜2507 行目）の `VoxidApp::add_picked_input` は、2480 行目で `let (str_id, _) = bridge.next_unique_input_id();` を生成して入力を追加したにもかかわらず、2492〜2500 行目で `bridge.config().inputs.len().checked_sub(1)` を選択チャンネルのインデックスとして使っている。
対照的に、同ファイルの `add_se_queue_input_inner`（2557〜2560 行目）は `bridge.config().inputs.iter().position(|d| d.id == new_id)` で正規化後の位置を検索している。

## 実装すること

本 ADR では、物理デバイスの波形生成停止と無波形化およびチャンネル選択ずれを根本から解消するため、以下の 4 点を実装する。

### 1. `GuiEngineBridge` 全ドライバ起動経路での回復とエラー通知

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の `startup`、`update_buffer_frames`、`spawn_monitor_driver_restart`、および `apply_structural_config_impl` の 4 経路すべてで、`start_with_config` ではなく `PlatformAudioIoDriver::start_with_config_recoverable` を使用する。

起動が `Err((graph, err))` を返したときは、エラーメッセージを `GuiEngineBridge` の警告キュー（`backend_warnings`）または非同期完了チャネル経由で `last_error` と警告表示へ記録し、返却された `graph` を破棄せずに `start_timer_fallback(&config)` へフォールバックする。
万一 `start_timer_fallback` も `Err((graph, fb_err))` となった場合は、両方のエラーを記録したうえで、同期経路では `rt.restore_graph(graph)` により `AudioGraph` を `AudioEngineRuntime` へ戻し、`spawn_monitor_driver_restart` 経路では `poll_monitor_device_switch` 受信時に `AudioEngineRuntime` へ戻せるよう `graph` を結果に含めて返却する。
このフォールバックにより、[ADR 0087](0087-nonblocking-buffer-frame-switch.md) および [ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) に従い、物理出力デバイスが開けない状態でも `AudioGraph` と `TimerFallback` によるメータリングと波形更新を止めない。

### 2. `open_macos_capture_stream` のエラー伝播と GUI 警告記録

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) の `open_macos_capture_stream` の戻り値型を `Result<Option<crate::io_macos::MacOsCaptureStream>, EngineError>` に変更する。
`PhysicalDevice`、`SystemAudio`、および `Application` の各分岐では `.ok()` を廃止し、バックエンドの `open` が返した `Err(err)` をそのまま呼び出し元へ返す。
`Application` 分岐で `inp.app_selector` が `None` の場合は、`EngineError::InvalidConfig` として欠落理由を返す。
`Virtual`、`LoopAudio`、`OneShotAudio`、および `SeQueue` の分岐はキャプチャストリーム不要のため `Ok(None)` を返す。

呼び出し元の `start_with_config_recoverable` および `start_timer_fallback_inner` は、`Err(err)` を受け取った際に `mark_faulted()` と `faulted_slots` 加算に加えて、入力 ID やデバイス名とエラー理由を含む警告文字列を `PlatformAudioIoDriver` 内の警告バッファへ記録する。
`PlatformAudioIoDriver` に `take_warnings(&mut self) -> Vec<String>` を追加し、`GuiEngineBridge` の各起動およびポーリング経路（`startup`、`update_buffer_frames`、`poll_buffer_frames_switch`、`poll_monitor_device_switch`、`apply_structural_config_impl`）がこれを回収して `backend_warnings`（および `VoxidApp` 側の `last_error` または警告通知）へ渡すことで、サイレントな無波形をなくす。

### 3. `MacOsFullDuplexStream::open_recoverable` の設定順序とサンプルレート是正

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) の `MacOsFullDuplexStream::open_recoverable` では、まず `set_hal_io_enable` で Bus 1 入力と Bus 0 出力を有効化した後、Bus 1 の `K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT` を設定する前に `K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE`（Scope `K_AUDIO_UNIT_SCOPE_GLOBAL`、Bus 0）へ `dev_id` を設定する。

そのうえで、`device_sample_rate(dev_id)` で取得したデバイス実サンプルレート `dev_rate`（取得値が 0 の場合は `SAMPLE_RATE_HZ` にフォールバック）を用いて `stereo_f32_asbd(dev_rate)` を構築し、Bus 1（Scope `K_AUDIO_UNIT_SCOPE_OUTPUT`）の `K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT` を設定する。
続いて、Bus 0（Scope `K_AUDIO_UNIT_SCOPE_INPUT`）の `K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT`（`SAMPLE_RATE_HZ` またはデバイスとの整合設定）および `K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK`（`full_duplex_render_callback`）を設定し、CoreAudio AUHAL の物理デバイス接続後に適切なフォーマットでコールバックが駆動されるようにする。

### 4. `add_picked_input` での `str_id` による `ChannelId` 確定

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp::add_picked_input` では、`bridge.config().inputs.len().checked_sub(1)` を廃止し、`add_se_queue_input_inner` と同様に `bridge.config().inputs.iter().position(|d| d.id == str_id)` で正規化ソート後のインデックスを取得して `ChannelId(idx as u32)` を確定する。
同じ問題を持つ `VoxidApp::add_picked_file_input`（2528〜2536 行目）も同様に `str_id` 検索へ揃える。

## 実装しないこと

- AUHAL 以外のオーディオバックエンド（Linux PipeWire や Windows WASAPI）に対する新規フルデュプレックス実装の追加は行わない。
- 物理デバイスのサンプルレートを OS 側へ強制変更する処理は行わない。

## 不変条件

- `I1`: `GuiEngineBridge` のすべてのドライバ起動および再起動経路（`startup`、`update_buffer_frames`、`spawn_monitor_driver_restart`、`apply_structural_config_impl`）は、`start_with_config_recoverable` が失敗したとき `AudioGraph` を破棄せず `start_timer_fallback` または `AudioEngineRuntime::restore_graph` へ引き渡し、警告またはエラーメッセージを記録する。
- `I2`: `open_macos_capture_stream` はキャプチャ対象ソース（`PhysicalDevice`、`SystemAudio`、`Application`）のストリーム生成に失敗したとき `Err(EngineError)` を返し、呼び出し元の `PlatformAudioIoDriver` は `faulted_slots` を加算するとともに警告文字列を保持する。
- `I3`: `MacOsFullDuplexStream::open_recoverable` は、AUHAL ユニットへ `K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE` を設定した後に Bus 1 の `K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT` を `device_sample_rate(dev_id)`（0 の場合は `SAMPLE_RATE_HZ`）をサンプルレートとする `stereo_f32_asbd` で設定する。
- `I4`: `VoxidApp::add_picked_input`（および `add_picked_file_input`）は、正規化後の `bridge.config().inputs` から追加時の `str_id` に一致する要素の位置を検索して `SelectionTarget::Channel(ChannelId(pos as u32))` を設定する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 存在しない出力デバイス UID を指定した設定での起動や再起動 | `start_with_config_recoverable` が `AudioGraph` を返却し、`TimerFallback` 起動または `restore_graph` とエラー記録が行われる | `I1` |
| 存在しない入力デバイス UID を指定した物理入力キャプチャ起動 | `open_macos_capture_stream` が `Err` を返し、`faulted_slots >= 1` かつ `take_warnings()` が非空になる | `I2` |
| `LoopAudio` などの非キャプチャ入力ソース指定 | `open_macos_capture_stream` が `Ok(None)` を返し、`faulted_slots == 0` かつ警告は追加されない | `I2` |
| 物理デバイス UID を指定した `MacOsFullDuplexStream::open_recoverable` の設定手順 | `CURRENT_DEVICE` 設定が Bus 1 `STREAM_FORMAT` 設定より先行し、Bus 1 レートが `device_sample_rate` と一致する | `I3` |
| 既存の入力 ID（例 `in-2`）より辞書順で前の ID（例 `in-1`）を持つ入力の追加 | `inputs` 末尾ではなく `str_id == "in-1"` の正規化後インデックス（`0`）が `selected_target` になる | `I4` |

## 受けいれ条件

- `A1`: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の `startup`、`update_buffer_frames`、`spawn_monitor_driver_restart`、および `apply_structural_config_impl` で物理出力デバイスオープンが失敗しても、`AudioGraph` が維持されて `TimerFallback` で波形バケット供給が継続し、`take_warnings()` または `last_error` に失敗理由が現れる。
- `A2`: 物理入力デバイス、システム音声、またはアプリ音声のキャプチャオープンに失敗したとき、理由を含む警告メッセージが `PlatformAudioIoDriver::take_warnings()` から `GuiEngineBridge::take_warnings()` へ伝播する。
- `A3`: `MacOsFullDuplexStream::open_recoverable` が `CURRENT_DEVICE` 設定後に `device_sample_rate(dev_id)` を使って Bus 1 `STREAM_FORMAT` を設定する構造になっており、単体テストまたは設定順序検証で回帰しないことを確認できる。
- `A4`: `VoxidApp::add_picked_input` で既存の入力より辞書順で前になる ID を追加したとき、追加した入力自身が `selected_target` として選択される。

## テスト設計

- `adr0111_i1_bridge_driver_start_failure_recovers_graph_and_records_warning`: 存在しない出力デバイス UID を設定した状態で `GuiEngineBridge::startup`、`update_buffer_frames`、`spawn_monitor_driver_restart`（ポーリング完了まで）、および `apply_structural_config_impl` を実行し、`io_driver` が `TimerFallback` で稼働継続して波形供給が止まらず、`take_warnings()` または `last_error` に失敗理由が記録されることを検証する（`I1`、`A1`）。
- `adr0111_i2_capture_open_failure_surfaces_warning`: 存在しない入力デバイス UID を持つ物理入力で `PlatformAudioIoDriver::start_timer_fallback`（および `start_with_config_recoverable`）を呼び出し、`faulted_slots == 1` かつ `take_warnings()` にエラー理由が含まれ、非キャプチャ入力では警告が空であることを検証する（`I2`、`A2`）。
- `adr0111_i3_fullduplex_sets_current_device_before_bus1_stream_format`: `MacOsFullDuplexStream::open_recoverable`（または抽出した AUHAL 設定シーケンス関数）に対し、プロパティ設定呼び出し列において `K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE` が Bus 1 の `K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT` より前にあり、レートが `device_sample_rate`（0 の場合は `SAMPLE_RATE_HZ`）になることを検証する（`I3`、`A3`）。
- `adr0111_i4_add_picked_input_selects_normalized_index_by_str_id`: `inputs` に `"in-2"` が存在する状態で `"in-1"` として追加するシナリオで、`add_picked_input` 後の `selected_target` が末尾インデックス `1` ではなく `"in-1"` の正規化後インデックス `ChannelId(0)` になることを検証する（`I4`、`A4`）。

## トレードオフ

`MacOsFullDuplexStream::open_recoverable` で Bus 1 の入力側サンプルレートを `device_sample_rate(dev_id)` に合わせた場合、デバイスが `48000 Hz` 以外のレートで動作している環境では、既存の `MacOsInputStream` と同様にコールバック側または ASRC によるレート整合を前提とすることになる。
しかし、デバイスの実レートと異なる `SAMPLE_RATE_HZ` を `CURRENT_DEVICE` 設定前に固定指定すると、AUHAL のフォーマットネゴシエーション自体が失敗または無音化するため、デバイス実レートを優先して設定する方が堅牢である。

また、ドライバ起動失敗時に `TimerFallback` へ自動フォールバックすると、物理出力からは音が出ない状態でも GUI の波形は動き続ける。
これは「無音だが波形が動く」状態を作ることで利用者が入力信号の有無を判別できるようにするためであり、無言のまま出力失敗を隠さないよう、必ず `take_warnings()` および `last_error` で失敗理由を通知する設計とした。

## 参考文献

- [ADR 0022: コールバック駆動の低遅延オーディオ I/O](0022-callback-driven-low-latency-audio-io.md)
- [ADR 0023: ハードウェアバッファサイズと遅延メトリクス](0023-hardware-buffer-size-and-latency-metrics.md)
- [ADR 0087: Buf ボタン押下時のバッファサイズ切替の非同期化とエラー復帰](0087-nonblocking-buffer-frame-switch.md)
- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
