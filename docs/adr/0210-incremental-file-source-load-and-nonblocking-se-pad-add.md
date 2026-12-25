# ADR 0210: ファイルソースの増分ロードキャッシュおよび SE パッド追加の非ブロック化

Status: superseded {"changes":[{"part":"I1〜I3 のうち LoopAudio と OneShotAudio の入力をキャッシュの対象とする部分、I5 の start_add_oneshot_input_as_se_button","by":["docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md"],"kind":"replace"},{"part":"実装すること / 3. と I5 のうち、関数の名前、表示の文、展開した曲を GUI の中で渡す部分、同期の関数を残す部分","by":["docs/adr/0251-prepare-dropped-audio-off-ui-thread.md"],"kind":"replace"},{"part":"デーモンが展開とキャッシュを持つこと","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 で、キャッシュの鍵と読めないときの扱いを保って、プレーヤーへ移す。"}]}

## 文脈

現在、`voxid-gui` で `+ Pad`、`+ SE`、または `Add to SE Pad` をクリックして SE パッドを 1 件追加すると、UI スレッドが一瞬から数秒固まる問題が発生している。
この遅延は、既存の SE パッド数やファイルオーディオ入力数（`LoopAudio` / `OneShotAudio`）が増えるほど線形に増大する。

原因は単一箇所ではなく、UI スレッド上の同期事前デコード、`EngineReconciler` によるグラフ再構築の強制、`AudioEngineRuntime::load_file_sources` におけるキャッシュなしの全件同期再デコード、および設定保存時の同期ディスクフラッシュが重なっている点にある。
そのため本 ADR では、`AudioEngineRuntime` におけるファイルソースの `O(1)` 増分ロードキャッシュおよび事前デコード結果の再利用、`se_buttons` 変更時の軽量反映、ならびに UI スレッドをブロックしないバックグラウンド SE パッド追加設計を定める。

## 調査した事項

`main`（コミット `bea58ad`）の `crates/voxid` および `crates/voxid-gui` を調査し、以下の事実を確認した。

### 1. UI スレッドでの同期デコードと構造反映経路

下部 SE デッキの `+ Pad`（`crates/voxid-gui/src/app/views/bgm_se.rs:1396-1400`）、インスペクタの `Add to SE Pad`（`crates/voxid-gui/src/app/views/inspector.rs:424-435`）、およびアセットブラウザの `+ SE`（`crates/voxid-gui/src/app/views/assets_sidebar.rs:588-595`）は、すべて UI スレッドのクリックハンドラから同期的におのおのの追加処理を呼び出している。
具体的には、`+ Pad` と `Add to SE Pad` は `VoxidApp::add_oneshot_input_as_se_button`（`crates/voxid-gui/src/app/driver_assets.rs:1938-1968`）経由で `VoxidApp::add_asset_as_se_button`（`crates/voxid-gui/src/app/driver_assets.rs:1919-1935`）を呼び、`+ SE` は直接 `add_asset_as_se_button` を呼ぶ。

`add_asset_as_se_button` は `GuiEngineBridge::add_se_button_from_asset`（`crates/voxid-gui/src/bridge/assets.rs:290-346`）を同期的に呼び出している。
同メソッドは冒頭（`crates/voxid-gui/src/bridge/assets.rs:297`）で `SymphoniaAudioDecoder.decode_stereo_48khz(Path::new(&asset.path))?` を UI スレッド上で同期実行し、対象ファイルの読み込みと 48 kHz ステレオへのデコードおよびリサンプルを行っている。

### 2. `ReconcilePlan::Structural` 判定と `AudioGraph` 再構築

事前デコードに続いて、`add_se_button_from_asset`（`crates/voxid-gui/src/bridge/assets.rs:344`）は `self.apply_structural_config(next)`（`crates/voxid-gui/src/bridge/mod.rs:927-1044`）を呼び出している。
`EngineReconciler::diff` 内の `requires_graph_or_topology_rebuild`（`crates/voxid/src/engine/reconciler.rs:378-386`）は、`se_buttons` の長さおよび要素（`id`、`queue_id`、`asset_path`）の変化を検知すると無条件に `ReconcilePlan::Structural` を返す。

このとき、すでに有効な `SeQueue` 入力が存在する場合、`requires_stream_rebuild`（`crates/voxid/src/engine/reconciler.rs:284-333`）は `false` となるため、`io_driver` の停止と再起動は走らない（初回 SE パッド登録で `se_queues` と `InputSourceKind::SeQueue` 入力を新規作成する場合のみ `reconciler.rs:288, 303-318` により `requires_stream_rebuild == true` となり、`bridge/mod.rs:984-1022` で `io_driver` の停止と再起動が実行される）。
しかし、`requires_stream_rebuild == false` の `stream_preserving_swap` 経路（`crates/voxid-gui/src/bridge/mod.rs:955-979`）であっても、In-process 時には `rt.reload_config(norm)`（`crates/voxid/src/engine/runtime.rs:662-707`）が呼ばれる。
`reload_config` は `self.graph` を保持している場合に `AudioGraph::rebuild_from_config`（`crates/voxid/src/engine/graph.rs:632-656`）を実行して `AudioGraph::from_config`（`crates/voxid/src/engine/graph.rs:378-457`）から全スロット（`se_clips` は `graph.rs:434` で `norm.se_buttons.len().max(256)` 枠を事前確保）を再生成し、`self.graph` が `None`（`io_driver` 稼働中）の場合にも `SwapCompiledGraph` と `ApplySnapshot` 等を送出する。

### 3. `load_file_sources` における全件同期再デコードと同期保存、および同期 IPC

`AudioEngineRuntime::load_file_sources`（`crates/voxid/src/engine/runtime.rs:487-596`）にはキャッシュおよび差分判定が存在しない。
そのため、有効な全 `LoopAudio` / `OneShotAudio` 入力（`runtime.rs:494-561`、件数 `M`）と全 `se_buttons`（`runtime.rs:563-594`、件数 `N`）を毎回最初から同期的に再デコードし、計算量は `O(M + N)` となる。
さらに、新規追加したファイルは `add_se_button_from_asset` の事前デコード（`bridge/assets.rs:297`）と `load_file_sources`（`runtime.rs:564`）で 2 重にデコードされる。

加えて、この再デコードは In-process 時には UI スレッドを直接ブロックし、`AttachedClient` 時には同期 IPC `IpcRequest::ReloadConfig`（`bridge/mod.rs:967, 1026`）を経由してデーモン側の `reload_from_disk`（`crates/voxid-cli/src/engine_cmd.rs:1557-1572`）、`commit_config_on_runtime`（`crates/voxid/src/engine/runtime.rs:1375-1381`）、および `commit_config_on_runtime_with_crossfade`（`crates/voxid/src/engine/runtime.rs:1386-1521`）が完了するまで UI スレッドを停止させる。
また、`apply_structural_config_impl`（`crates/voxid-gui/src/bridge/mod.rs:952`）は `save_config_and_record` を呼び出し、内部の `write_atomic`（`crates/voxid/src/fs.rs:1144-1164`、`:1157`）が同期的に `file.sync_all()` を実行している。

### 4. 既存の非同期機構、密度制約、および既存テストの境界

`voxid-gui` には、`std::thread::spawn` と `std::sync::mpsc::channel` でバックグラウンド処理を行い、`VoxidApp::tick_loading`（`crates/voxid-gui/src/app/mod.rs:1842-1864`）内の `poll_*` で回収しつつ `state.loading_tracker` を進める既存パターンが存在する（`crates/voxid-gui/src/app/driver_assets.rs:1712-1861`）。
進行中インジケータは `render_loading_indicator`（`crates/voxid-gui/src/app/views/top_bar.rs:965-1012`）が `loading_tracker` の状態を参照して描画するため、他リージョンへ要素を追加せずにフィードバックを提示できる。

他方、`UiRegionId::SeQueuesHeader`（`crates/voxid-gui/src/ui/ia.rs:118-123`）は常時表示対話要素の上限を `2` 件と定めており、現在の `bgm_se.rs:778-863` が `se-panel-collapse` と `se-queues-more-trigger` で上限の 2 件を占めている。
また、既存の統合テスト `crates/voxid-gui/tests/adr0076_gui_se_queue_and_deck.rs:278-325` および `crates/voxid-gui/tests/adr0208_gui_se_pad_removal_and_empty_clip.rs:109-127` は、`GuiEngineBridge::add_se_button_from_asset` と `VoxidApp::add_asset_as_se_button` を同期呼び出しした直後に設定や `last_error` を検査している。

## 実装すること

本 ADR では、`AudioEngineRuntime` 側の `O(1)` 増分ロードと `voxid-gui` 側の非ブロック UI 導線の二段構えで問題を解消する。

### 1. `AudioEngineRuntime` のファイルソース増分ロードキャッシュと事前デコード再利用（`crates/voxid`、`crates/voxid-gui`）

`crates/voxid/src/engine/runtime.rs` の `AudioEngineRuntime` に、ファイルオーディオ入力用と SE ボタン用のキャッシュ（`input_file_cache` と `se_button_cache`）および一時事前デコードステージ（`predecoded_clips`）を導入する。
各キャッシュエントリは `FileSourceCacheKey`（`canonical_path`、`file_size`、`modified_time_ns: u128`）とデコード成功済みの `DecodedAudioClip`（`crates/voxid/src/file_source.rs:102-106` の `Arc<[StereoFrame]>`）を保持する。
パス照合規則は `std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())` による正規化パスで統一し、`load_file_sources`、`stage_predecoded_clip`、および `invalidate_file_source_cache` のすべてで共有する。
`std::fs::metadata` の取得または `metadata.modified()`（および `UNIX_EPOCH` 基準の `u128` ナノ秒変換）に失敗したファイル、ならびにデコードに失敗したファイルは、同一サイズ別内容とのキー衝突を防ぐためキャッシュへ格納せず、`input_file_cache` と `se_button_cache` から削除した上で `decoder.decode_stereo_48khz` を実行して `file_source_faults` へ記録する。

`load_file_sources(&mut self, decoder: &dyn AudioFileDecoder) -> Vec<(String, EngineError)>` の既存シグネチャと戻り値契約は維持し、内部で増分キャッシュを適用する。
あわせて、`force_reload: bool` を指定できる `load_file_sources_with_options` と特定パスまたは全件のキャッシュを無効化する `invalidate_file_source_cache(&mut self, path: Option<&Path>)` を追加する。
`FoleyEditor` の上書き保存経路（`crates/voxid-gui/src/bridge/assets.rs:914-919`、`self.runtime` を保持する In-process 時）では、`rt.invalidate_file_source_cache(Some(source_path))` を呼んだ後に `rt.load_file_sources` を呼び、タイムスタンプ粒度が粗い環境でも確実に最新ファイルを再デコードさせる。
一方、`AttachedClient` モード（`self.runtime` が `None`）では、デーモン側 `reload_from_disk`（`crates/voxid-cli/src/engine_cmd.rs:1557-1572`）経由の `load_file_sources` が `file_size` および `modified_time_ns` の変化を検知して自然に再デコードする（タイムスタンプ粒度が粗く同一バイト長になる環境向けの `IpcRequest::InvalidateFileSourceCache` は本 ADR の対象外）。

キャッシュ同期と `file_source_faults` の整合は次の手順で保つ。
まず `load_file_sources` 実行時に `self.file_source_faults.clear()` を行い、現在の有効な `LoopAudio` / `OneShotAudio` 入力 ID と `se_buttons` ID に含まれないエントリを `input_file_cache` と `se_button_cache` から `retain` で除去する。
次に各要素について、キャッシュキーが取得でき、キャッシュにキー一致のエントリが存在し、かつ `force_reload == false` であればデコーダを呼ばずにキャッシュ済み `DecodedAudioClip` を再利用する。
ここで `AudioEngineRuntime` はグラフ生成番号（`graph_generation`、初期化時および `AudioGraph::rebuild_from_config` 実行ごとに加算）とスロット送信済み状態（入力の `InputId`、モード、および `auto_play`、ならびに SE の `clip_idx`、ボタン ID、およびキー）を追跡する。
`graph_generation` が不変かつ同一スロットに同一キーがロード済みであれば `EngineCommand::LoadFileClip`、`BgmLoadClip`、および `SeLoadClip` の再送も省略する。
逆に、`AudioGraph::rebuild_from_config` によって `graph_generation` が進んだ場合、または新規追加やキー変更があった場合は、デコードを行わずキャッシュ済み `DecodedAudioClip` の `Arc` クローン（`O(1)`）で該当する全クリップコマンドを再送し、グラフ再構築後も即座に再生可能な状態を保証する（SE ボタンの読み込みが失敗した場合は対応する `clip_idx` へ `EngineCommand::SeClearClip` を送出して古いクリップを残留させない）。

さらに、新規ファイルの 2 重デコードをなくすため、`AudioEngineRuntime::stage_predecoded_clip(&mut self, path: &Path, clip: DecodedAudioClip)` を新設する。
同メソッドは正規化パスから `FileSourceCacheKey` を算出し、`std::fs::metadata` または `modified()` の取得に失敗した場合は `predecoded_clips` へ格納せず終了する（後続の `load_file_sources` が通常のデコード経路へ安全にフォールバックする）。
In-process モードで `add_se_button_from_asset`（およびバックグラウンド追加用の `apply_predecoded_se_button`）を実行するときは、事前検証で得た `DecodedAudioClip` を設定反映前に `rt.stage_predecoded_clip` へ渡す。
`load_file_sources` は未キャッシュまたはキー不一致のソースを処理する際、`predecoded_clips` に同一 `FileSourceCacheKey` のクリップがあればそれを取り出してキャッシュとオーディオスレッドへ反映し、`decoder.decode_stereo_48khz` の 2 回目の呼び出しを省く（`AttachedClient` 時はデーモン側の増分キャッシュにより既存全件の再デコードを省き、新規 1 件のみをデーモン側でデコードする）。
また、実行計測とテスト検証のために `last_file_source_load_stats(&self) -> FileSourceLoadStats`（デコード回数やキャッシュヒット数）を提供する。

### 2. `se_buttons` 変更時の安定スロット表と軽量反映（`crates/voxid/src/engine/mod.rs`、`graph.rs`、`runtime.rs`、`reconciler.rs`）

`se_buttons` だけを追加、削除、または更新し、かつ `self.config.se_buttons.len() <= 256` および `norm.se_buttons.len() <= 256`（`crates/voxid/src/engine/graph.rs:434, 583` の事前確保枠内）を満たす場合、`se_queues`、`inputs`、`outputs`、`groups`、`sends`、`ducking`、および `graph` 等は一切変わっていない。
このケースでは `crates/voxid/src/engine/reconciler.rs:284-333` の判定どおり `requires_stream_rebuild == false` であり、`io_driver` の停止および再起動を行わない。

ただし `VoxidConfig::normalized()`（`crates/voxid/src/config.rs:2616`）は `se_buttons` を `id` の辞書順に並べ替えるため、単純に配列添字を `clip_idx` として軽量反映すると、途中の ID 挿入や削除に伴って既存ボタンの `clip_idx` がずれ、`SeQueueSlot`（`crates/voxid/src/file_source.rs:1119, 1218-1224`）の `active_clip_index` と `ring` が別クリップを再生するすり替わりや、縮小時の末尾スロット残留が起きる。
これを根本的に防ぐため、`crates/voxid/src/engine/mod.rs:374-377` の `EngineCommand::SeLoadClip` に並べて `EngineCommand::SeClearClip { clip_idx: usize }` を追加し、`AudioGraph`（`crates/voxid/src/engine/graph.rs:1731`）では `self.se_clips.get_mut(clip_idx)` から `take()` した旧クリップを `file_return_tx` へ返却してスロットを `None` に戻す。

あわせて、`AudioEngineRuntime` は 256 枠の安定スロット割当表（`se_slot_assignments: Vec<Option<String>>`）でボタン ID ごとの `clip_idx` を管理する。
`AudioEngineRuntime::reload_config`（`crates/voxid/src/engine/runtime.rs:662-707`）において、正規化済み設定の差分が `se_buttons` のみかつ双方の `se_buttons.len() <= 256` の場合は、`AudioGraph::rebuild_from_config`、`SwapCompiledGraph`、`ClearCompiledGraph`、`ApplySnapshot`、および `ClearDuckingRules` を実行せず（`graph_generation` も進めない）、次の規則でスロット表、`self.se_button_clip_map`、`self.config`、および `self.config_revision` のみを更新する。

1. 削除されたボタン ID が占めていた `clip_idx` は割当表から解放し、`EngineCommand::SeClearClip { clip_idx }` を送出して `AudioGraph::se_clips[clip_idx]` を `None` にする（`SeQueueSlot::fill_block` は `file_source.rs:1218-1222` により `None` を無害にスキップするため安全に停止する）。
2. 存続するボタン ID には既存の `clip_idx` を移動せずそのまま維持する（辞書順ソート位置が変わっても再生中または待機中の `clip_idx` がすり替わらない）。
3. 新規追加されたボタン ID には空きスロット（同一更新内で解放した直後のスロットより未使用スロットを優先）を割り当て、続く `load_file_sources` が新規またはキー変更された `clip_idx` へ `SeLoadClip` を送る。

これにより、SE パッドの追加、削除、または更新を行っても再生中の `LoopAudio` / `OneShotAudio` クリップ、既存 SE の再生中およびキュー待機中のインデックス、ならびにミキサー状態が破壊されない。
`EngineReconciler::diff`（`reconciler.rs:378-386`）が `ReconcilePlan::Structural { requires_stream_rebuild: false, .. }` を返す契約自体は維持するため、`AttachedClient` 側の IPC 同期（`CommitConfig` / `ReloadConfig`）および既存の [ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md)、[ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md)、[ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md)、[ADR 0158](0158-declarative-state-reconciler-architecture.md)、および root [ADR 0208](0208-se-pad-removal-empty-clip-guard-and-queue-index-sync.md) のテスト契約を崩さずにデーモン側でも同じ軽量反映が有効になる（`se_buttons.len() > 256` の場合のみ従来の `rebuild_from_config` へフォールバックし、`graph_generation` を進めてスロットを `0..norm.se_buttons.len()` に再配置した上でキャッシュ済み `Arc` クリップから全件を再送する）。

### 3. UI スレッド非ブロック化と進行中フィードバック（`crates/voxid-gui`）

UI スレッドをブロックしないよう、GUI クリック導線および将来のドロップ導線から呼ばれる非同期エントリ `VoxidApp::start_add_asset_as_se_button`、`VoxidApp::start_add_asset_as_se_button_in_queue`、および `VoxidApp::start_add_oneshot_input_as_se_button` を追加する。
`bgm_se.rs:1398`（`+ Pad`）、`inspector.rs:430`（`Add to SE Pad`）、`assets_sidebar.rs:592`（`+ SE`）、および [ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) のドロップ追加経路（カード上ドロップは `start_add_asset_as_se_button`、キューピル `se-queue-pill-{qid}` 上ドロップは `preferred_queue_id = Some(qid)` を渡す `start_add_asset_as_se_button_in_queue`）は、この非同期メソッドを呼び出す構成に改める。

非同期処理は既存の `std::thread::spawn` + `std::sync::mpsc::channel` + `loading_tracker` + `tick_loading()` パターンを踏襲する。
`start_add_asset_as_se_button` は `self.se_selected_queue_id.clone()` を添えて `start_add_asset_as_se_button_in_queue(entry, preferred)` へ委譲し、同メソッドが要求をバックグラウンドへ投入してワーカースレッドで `SymphoniaAudioDecoder::decode_stereo_48khz` を実行し、`Result<DecodedAudioClip, String>` を `mpsc::Sender<SeAddDecodeOutcome>` へ送信する（`target_family = "wasm"` では同期フォールバック）。
`VoxidApp::tick_loading()` から呼ばれる `poll_se_add(&mut self) -> bool` が `try_recv()` で結果を受理し、成功時は直前の `let prev = self.desired_config.clone()` を控えた上で `GuiEngineBridge::apply_predecoded_se_button`（最新の `bridge.config()` を基に `SeButtonConfig` を生成し、`apply_structural_config` 直前に `stage_predecoded_clip` へ事前デコード済みクリップを注入して適用）を実行し、成功後に `self.sync_desired_from_bridge()`、`self.se_panel_collapsed = false`、`self.persist_ui_layout()`、`if prev != self.desired_config { self.push_config_undo(prev); }`（[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) の `add_asset_as_se_button_in_queue` と Undo 記録方針を整合）、および `self.last_error = None` を反映し、失敗時（0 フレーム拒否を含む）は設定と `undo_stack` を変えずに `self.last_error` へエラー文字列を設定する。

進行中フィードバック、重複防止、および順序保証は次のとおり規定する。
まず、投入時に `self.se_add_op_id` が `None` であれば `state.loading_tracker.start("Adding SE Pad...", now_ms, false)` を呼んで `se_add_op_id` を保持し、`render_loading_indicator`（`top_bar.rs:964-1012`）および `LOADING_THRESHOLD_MS = 500`（`crates/voxid/src/ui_state/loading.rs:7`）の 500 ms 閾値により短時間完了時のちらつきを防ぎつつ、長期化時のみ上部バースピナーを表示する。
待機キューに後続ジョブが残っている間に `poll_se_add` が 1 件を完了した場合は `se_add_op_id` を終了せず維持したまま次のジョブを開始し、`se_add_in_flight` と `se_add_queue` の双方が空になった時点で初めて `loading_tracker.finish(op_id)` を呼んで `SeQueuesHeader` に新規ボタンやモーダルを増やさずに経過時間を連続計測する。
次に、連打および連続クリックに対処するため、`VoxidApp` に進行中ジョブ（`se_add_in_flight`）と FIFO 待機キュー（`se_add_queue: VecDeque<PendingSeAddRequest>`）を持たせる。
同一正規化アセットパス（および同一対象キュー条件）のリクエストが進行中または待機キューにすでに存在する間の連打クリックは無視して二重登録を防止し、異なるパスの連続追加は FIFO キューから 1 件ずつ投入順にデコードおよび確定して決定的なユニーク ID 採番を保証する（設定上の `se_buttons` 配列自体は `config.rs:2616` に従い `id` 辞書順へ正規化され、処理完了後は同一パスの再登録を許可する）。

既存 API およびテストとの互換性は次の境界で維持する。
`GuiEngineBridge::add_se_button_from_asset`（同期 API）および `VoxidApp::add_asset_as_se_button` / `VoxidApp::add_oneshot_input_as_se_button` は既存の `#[gpui::test]`（`adr0076_gui_se_queue_and_deck.rs`、`adr0208_gui_se_pad_removal_and_empty_clip.rs` 等）が直接呼び出しているため削除せず維持し、内部で `stage_predecoded_clip` を利用して 2 重デコードのみ解消する。
非同期経路の自動テスト向けに `is_se_add_in_progress(&self) -> bool` を公開し、`tick_loading()` のポーリングループで完了を待機できるようにする。

### 4. 既存 ADR 整合チェックおよび `superseded` 確認

[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節の増築防止チェック項目に対する確認結果は次のとおりである。

- **(1) 追加要素の `UiTier`**: 新規の常設操作ボタンやモーダル追加は **0 件** であり、非ブロッキング進捗表示として再利用する既存の `render_loading_indicator`（`top_bar.rs:964-1012`）は `Primary`（過渡的フィードバック表示）に属する（既存の `+ Pad`、`Add to SE Pad`、および `+ SE` は現状の `UiTier` を維持する）。
- **(2) 対象リージョンの常時表示上限**: `UiRegionId::SeQueuesHeader`（`max_always_visible_controls = 2`）および `UiRegionId::TopBar`（`ADR 0204` で改定された `max_always_visible_controls = 11`、`max_abnormal_bonus = 3`、`ui/ia.rs:75-81`、`cancellable = false` のため `loading-cancel-btn` も発生しない）への追加は **0 件** であり、既存の件数を維持する。他 6 リージョンの常時表示数も増加しない。
- **(3) 収容先または削減対象**: 新規収容先や要素追加は発生しない。

また、[ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md)、[ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md)、[ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md)、[ADR 0158](0158-declarative-state-reconciler-architecture.md)、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)、[ADR 0204](0204-restore-top-bar-controls-from-more-menu.md)、`root ADR 0208`（0 フレーム拒否と `FaultedSourceKind::SeButton`）、および今後連携するドロップ追加（[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md)）との間で既存契約を破壊する変更はないため、既存 ADR の `superseded` / `superseded-pending` 更新は不要である。

## 実装しないこと

- `IpcRequest` への PCM バイト列転送（`AttachedClient` モードで新規追加 1 件の 2 重デコードを完全にゼロ化するための IPC プロトコル拡張）。
- `IpcRequest::InvalidateFileSourceCache` 等の IPC 拡張（`AttachedClient` モードで `FoleyEditor` 上書き保存後にデーモン側キャッシュを強制無効化する機能。`AttachedClient` ではデーモン側 `load_file_sources` の `file_size` と `modified_time_ns` 比較による自然再デコードに委ね、同一バイト長かつタイムスタンプ粒度が粗い環境での強制再デコードは対象外とする）。
- `config.toml` 保存時における `write_atomic`（`crates/voxid/src/fs.rs:1157`）の `file.sync_all()` 廃止（電源断またはクラッシュ耐障害性を維持するため）。
- `256` 個を超える `se_clips` スロットの動的スケーリング再設計（`crates/voxid/src/engine/graph.rs:434, 583`）。

## 型とデータ構造

`crates/voxid/src/engine/mod.rs` および `crates/voxid/src/engine/runtime.rs` に SE クリップ解放コマンド、安定スロット割当、ファイルソースキャッシュ、およびロード統計用の型とメソッドを追加する。

```rust
// crates/voxid/src/engine/mod.rs (EngineCommand)
    SeClearClip {
        clip_idx: usize,
    },

// crates/voxid/src/engine/runtime.rs
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileSourceCacheKey {
    canonical_path: std::path::PathBuf,
    file_size: u64,
    modified_time_ns: u128,
}

#[derive(Debug, Clone)]
struct CachedFileSource {
    key: FileSourceCacheKey,
    clip: DecodedAudioClip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FileSourceLoadStats {
    pub decoded_inputs: usize,
    pub decoded_se_buttons: usize,
    pub reused_cached_clips: usize,
    pub reused_predecoded_clips: usize,
}

impl AudioEngineRuntime {
    pub fn stage_predecoded_clip(&mut self, path: &Path, clip: DecodedAudioClip);
    pub fn invalidate_file_source_cache(&mut self, path: Option<&Path>);
    pub fn load_file_sources_with_options(
        &mut self,
        decoder: &dyn AudioFileDecoder,
        force_reload: bool,
    ) -> Vec<(String, EngineError)>;
    #[must_use]
    pub const fn last_file_source_load_stats(&self) -> FileSourceLoadStats;
}
```

`crates/voxid-gui/src/bridge/assets.rs` および `crates/voxid-gui/src/app/` に非同期 SE パッド追加用の型とメソッドを追加する。

```rust
// crates/voxid-gui/src/bridge/assets.rs
impl GuiEngineBridge {
    pub fn apply_predecoded_se_button(
        &mut self,
        asset: &AudioAssetEntry,
        preferred_queue_id: Option<&str>,
        clip: DecodedAudioClip,
    ) -> Result<SeButtonConfig, EngineError>;
}

// crates/voxid-gui/src/app/mod.rs (および driver_assets.rs)
#[derive(Debug, Clone)]
pub(crate) struct PendingSeAddRequest {
    pub asset: AudioAssetEntry,
    pub preferred_queue_id: Option<String>,
}

pub(crate) struct SeAddDecodeOutcome {
    pub request: PendingSeAddRequest,
    pub result: Result<DecodedAudioClip, String>,
}
```

`VoxidApp` には進行中管理用のフィールド（`se_add_op_id: Option<OperationId>`、`se_add_rx: Option<std::sync::mpsc::Receiver<SeAddDecodeOutcome>>`、`se_add_in_flight: Option<PendingSeAddRequest>`、`se_add_queue: std::collections::VecDeque<PendingSeAddRequest>`）を追加し、次の公開メソッドを設ける。

```rust
// crates/voxid-gui/src/app/driver_assets.rs (および mod.rs)
impl VoxidApp {
    pub fn start_add_asset_as_se_button(&mut self, entry: &AudioAssetEntry);
    pub fn start_add_asset_as_se_button_in_queue(
        &mut self,
        entry: &AudioAssetEntry,
        preferred_queue_id: Option<String>,
    );
    pub fn start_add_oneshot_input_as_se_button(&mut self, input_id: &str);
    pub fn poll_se_add(&mut self) -> bool;
    #[must_use]
    pub fn is_se_add_in_progress(&self) -> bool;
}
```

## 不変条件

- `I1`: `AudioEngineRuntime::load_file_sources` は、直前にデコード成功した `LoopAudio` / `OneShotAudio` 入力および `se_buttons` のうち `(canonical_path, file_size, modified_time_ns)` が不変かつ `force_reload == false` である未変更エントリに対して `AudioFileDecoder::decode_stereo_48khz` を再呼び出ししない（追加または更新された差分 `k` 件に対して `O(k)` 回のみデコードする。なお、`metadata()` または `modified()` 失敗時はキャッシュへ載せない）。また、`AudioGraph::rebuild_from_config` により `graph_generation` が進んだ場合は、デコード `0` 回のままキャッシュ済み `Arc` クリップで全有効入力と全 SE ボタンのコマンドを再送する。
- `I2`: `stage_predecoded_clip` へ有効な `DecodedAudioClip` を登録したパスが続く `load_file_sources` で新規または更新された SE ボタンあるいは入力としてロードされるとき、`FileSourceCacheKey` が一致する限り `AudioFileDecoder::decode_stereo_48khz` を再度呼ばず当該クリップをそのまま用いる（`metadata()` または `modified()` の取得に失敗した場合は `predecoded_clips` へ格納せず通常デコードへフォールバックする）。
- `I3`: 設定から削除または無効化された入力および `se_buttons` はキャッシュと `file_source_faults` から除去され（削除された SE スロットには `SeClearClip` を送出）、0 フレームまたは破損 SE ボタンのデコード失敗時はキャッシュに載らず `file_source_faults` へ `FaultedSourceKind::SeButton` として記録され、後続のファイル更新または `invalidate_file_source_cache` 後に有効ファイルへ差し替えると再デコードされて `file_source_faults` から解消する。
- `I4`: `prev` と `next` で `se_buttons` 以外が同一かつ双方の `se_buttons.len() <= 256` である場合、`AudioEngineRuntime::reload_config` は `AudioGraph::rebuild_from_config`（および `io_driver` の再起動）を実行せずに安定スロット割当表と `se_button_clip_map` と `config` のみを更新し、既存 SE ボタンの `clip_idx` を動かさず削除スロットのみ `EngineCommand::SeClearClip` で解放して、既存の `LoopAudio` / `OneShotAudio` および SE 再生状態を破壊しない。`256` 超へのフォールバック時は `rebuild_from_config` で `graph_generation` を進め、デコード `0` 回のまま全クリップコマンドを再送する。
- `I5`: `VoxidApp::start_add_asset_as_se_button`、`start_add_asset_as_se_button_in_queue`、および `start_add_oneshot_input_as_se_button` はバックグラウンドスレッドでファイル読み込みとデコードを実行するため UI スレッドをブロックせず、`loading_tracker` の実行（待機キュー継続時は `op_id` を維持）、`tick_loading()` での `sync_desired_from_bridge()` と Undo 記録（[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) 整合）、同一パス連打時の二重登録抑止、異なるパスの FIFO 処理順およびユニーク ID 採番保証（`se_buttons` は `id` 辞書順正規化）、失敗時（0 フレーム拒否含む）の `last_error` 設定と設定および `undo_stack` 不変、ならびに `SeQueuesHeader` 常時表示数 `<= 2` を満たす。

境界の入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 既存ソース `0` 件の状態で SE ボタンを `1` 件追加する（`add_se_button_from_asset` / `start_add_asset_as_se_button`） | `stage_predecoded_clip` により In-process で合計 `1` 回のみデコードされ、パニックせず登録および再生可能となり、`sync_desired_from_bridge()` と Undo 記録が反映される | `I1, I2, I5` |
| 有効な入力 `M` 件と SE ボタン `N` 件がある状態で、SE ボタンを `1` 件追加（既存 ID より辞書順で先頭になる ID 含む）、`1` 件削除、および `1` 件更新（size/mtime 変化）する | 追加時と更新時は変更対象の `1` 件のみデコードされ、既存ボタンの `clip_idx` は移動せず、削除時は `0` 回デコードかつ削除 ID がキャッシュから消えて `SeClearClip` でスロットが解放され、`M + N` 件の未変更ソースは再デコードされない | `I1, I3, I4` |
| `0` フレーム WAV を指す SE ボタンを `load_file_sources` で読み込み、その後に同じパスへ有効な WAV を上書き保存（size/mtime 変化または `invalidate_file_source_cache`）して再ロードする | 初回は `FaultedSourceKind::SeButton` に記録されてキャッシュされず、更新後は再デコードが走って `file_source_faults` が空になり正常再生できる | `I3` |
| `se_buttons` がちょうど `256` 件になる追加と、枠を `1` 件超える `257` 件目の追加を行う | `256` 件までは `rebuild_from_config` なしで軽量反映され、`257` 件目は `rebuild_from_config` へフォールバックして `graph_generation` 更新後の全クリップコマンド再送が走り、いずれでもキャッシュ済みクリップのデコードは `0` 回となる | `I1, I4` |
| `start_add_asset_as_se_button` で同一有効アセットを完了前に `2` 回連打し、続けて別の有効アセットを追加、最後に `0` フレームアセットを追加する | 同一アセット連打は `1` 件のみ登録され、別アセットは投入順に FIFO 処理されてユニーク ID が採番され（設定は `id` 辞書順正規化）、`0` フレームは `last_error` を設定して `se_buttons` と `undo_stack` を変えず、`SeQueuesHeader` は `2` 件以下を保つ | `I5` |

## 受けいれ条件

- `A1`: `crates/voxid/tests/adr0210_incremental_file_source_load.rs` において、`M` 件のファイル入力と `N` 件の SE ボタンが存在する状態で 1 件追加、1 件削除、および 1 件更新した際に、テスト用デコードカウンタにより未変更ファイルのデコード回数が `0` 回（`O(1)` 差分ロード）であることが検証される。
- `A2`: 同テストにおいて、`stage_predecoded_clip` による 2 重デコード抑止、`FoleyEditor` 上書き想定の `invalidate_file_source_cache` による強制再デコード、ならびに 0 フレーム SE ボタンの `FaultedSourceKind::SeButton` 記録とファイル更新時の自動回復が検証される。
- `A3`: 同テストにおいて、`se_buttons.len() <= 256` での `se_buttons` のみの変更時に `AudioEngineRuntime::reload_config` が `AudioGraph` を再構築せず、既存 `LoopAudio` 再生出力と既存 SE ボタンの `clip_idx` を保持したまま削除スロットへ `SeClearClip` を送ること、および `257` 件目での安全フォールバック時にデコード `0` 回で全クリップコマンドを再送して再生継続できることが検証される。
- `A4`: `crates/voxid-gui/tests/adr0210_gui_nonblocking_se_pad_add.rs` において、UI 導線（`start_add_asset_as_se_button`、`start_add_asset_as_se_button_in_queue`、および `start_add_oneshot_input_as_se_button`）が呼び出し直後に `loading_tracker` を開始して完了を待たずに制御を返し、`tick_loading()` によってバックグラウンド完了後に `desired_config` 同期と Undo 記録を伴って `se_buttons` へ反映され再生可能になること、ならびに 0 フレーム音声拒否時に `last_error` が設定され設定と `undo_stack` が不変であることが検証される。
- `A5`: 同 GUI テストにおいて、同一アセットの完了前連打で二重登録されないこと、異なるアセットの連続投入が FIFO 順で完了して一意な ID 採番と `id` 辞書順正規化を満たすこと、`UiRegionId::SeQueuesHeader` の常時表示対話要素数が `2` 件以下であること、および既存の `adr0076` / `adr0208` テストが回帰なく通過することが検証される。

## テスト設計

1. **`crates/voxid/tests/adr0210_incremental_file_source_load.rs`**（単体および統合テスト）
   - `AudioFileDecoder` を実装してパスごとの `decode_stereo_48khz` 呼び出し回数を記録し、内部で `SymphoniaAudioDecoder` へ委譲する `CountingAudioDecoder` を用意する。
   - `adr0210_i1_a1_incremental_load_skips_unchanged_inputs_and_se_buttons`: `LoopAudio` / `OneShotAudio` 各複数件と `SeButtonConfig` `N` 件（例: `N = 8`）を構成して初回ロード（合計 `M + N` 回）したのち、1 件追加（追加分 `1` 回のみ）、1 件削除（`0` 回）、および 1 件更新（mtime/size 変更分 `1` 回のみ）でカウンタを検証する。
   - `adr0210_i2_a2_stage_predecoded_clip_avoids_duplicate_decode_and_invalidation_forces_reload`: `stage_predecoded_clip` 登録後の `load_file_sources` でデコード回数 `0` 回を検証し、同一サイズかつ高速上書きシナリオで `invalidate_file_source_cache(Some(path))` により再デコードが走ることを検証する。
   - `adr0210_i3_a2_zero_frame_se_button_fault_and_recovery_on_update`: 0 フレーム WAV を含む設定で `FaultedSourceKind::SeButton` が記録されキャッシュされないことを確認し、有効 WAV へ書き換えた後に再ロードするとエラーが消えて `se_clips` へロードされることを検証する。
   - `adr0210_i4_a3_se_buttons_only_reload_preserves_graph_up_to_256_and_falls_back_above`: `LoopAudio` と既存 SE ボタンを再生開始した状態で `AudioEngineRuntime::process_block` の出力継続を確認しつつ、辞書順で先頭に並ぶ `se_buttons` 追加と削除を行っても既存 SE スロットのクリップがすり替わらず削除スロットが `SeClearClip` でクリアされて `256` 件まで無再構築で進むこと、ならびに `257` 件目のフォールバック再構築後（`graph_generation` 更新後）にデコード `0` 回のまま全 `LoadFileClip`、`BgmLoadClip`、および `SeLoadClip` が再送されて `process_block` と `se_enqueue` が引き続き再生できることを検証する。
2. **`crates/voxid-gui/tests/adr0210_gui_nonblocking_se_pad_add.rs`**（`#[gpui::test]`）
   - `adr0210_i5_a4_async_se_pad_add_nonblocking_and_zero_frame_error`: `start_add_asset_as_se_button`、`start_add_asset_as_se_button_in_queue`、および `start_add_oneshot_input_as_se_button` 呼び出し直後に `is_se_add_in_progress() == true` かつ `loading_tracker.active_count() >= 1` であることを確認し、`tick_loading()` ループで完了を待って `desired_config.se_buttons` への反映、Undo 履歴追加（`undo_config()` 復元）、および `trigger_se_button` 成功を検証する。あわせて 0 フレーム WAV を渡した場合の `last_error` 設定と `se_buttons` および `undo_stack` 不変を検証する。
   - `adr0210_i5_a5_duplicate_click_dedup_fifo_order_and_header_budget`: 同一アセットを完了前に連続 2 回呼び出しても 1 件しか登録されないこと、別アセット 2 件および同名別パス 2 件を連続投入すると投入順の FIFO でキュー処理が完了して一意な ID が採番され `desired_config.se_buttons` が `id` 辞書順に正規化されること、ならびに `SeQueuesHeader` の常時表示要素数が `2` 件以下であることを検証する。
3. **回帰テスト実行（実装時）**:
   - `cargo test -p voxid --test adr0210_incremental_file_source_load`
   - `cargo test -p voxid --test adr0041_bgm_se_queues --test adr0076_se_queue_edit --test adr0158_reconciler_diff --test adr0208_se_removal_clip_guard_and_queue_index`
   - `cargo test -p voxid-gui --test adr0210_gui_nonblocking_se_pad_add`
   - `cargo test -p voxid-gui --test adr0076_gui_se_queue_and_deck --test adr0088_waveform_continuity --test adr0201_ia_density_budgets --test adr0208_gui_se_pad_removal_and_empty_clip`

## トレードオフ

- **`AttachedClient` で IPC に PCM バイト列を載せない設計**: `IpcRequest::ReloadConfig` / `CommitConfig` に事前デコード済み PCM を乗せる案は新規 1 件の 2 重デコードすらなくせる一方、IPC フレームサイズ上限（`MAX_IPC_PAYLOAD_BYTES`）やバイナリシリアライズ規約を大きく変更する。本 ADR では、GUI ワーカーが事前検証を担いデーモン側 `AudioEngineRuntime` の増分キャッシュで既存 `M + N` 件の再デコードを省く（新規 1 件のみデーモンでデコードする `O(1)`）構成を採り、プロトコル肥大化を避けた。
- **`config.toml` 保存時の `file.sync_all()` 維持**: `write_atomic` から `file.sync_all()` を外す案はディスク同期コストを下げられるが、クラッシュ時に `config.toml` が欠損するリスクが生じるため採用しない。デコードとグラフ再構築の解消を優先する。
- **バックグラウンドワーカーの責務をデコードに限定する構成**: `GuiEngineBridge` 全体や `VoxidConfig` のミューテーションを別スレッドへ移す案は、待機中に別操作で変更された設定を上書きロストする危険がある。デコードのみをワーカーで実行し、`poll_se_add()` が最新の `bridge.config()` 上で `apply_predecoded_se_button` を適用し、直後に `sync_desired_from_bridge()` と Undo 記録を実行する構成により、設定競合を防ぎつつ最大のボトルネックを UI スレッドから排除できる。
- **同期 API 互換の維持**: `VoxidApp::add_asset_as_se_button` を即座に非同期へ差し替える案は既存の `adr0076` / `adr0208` テスト群をすべて書き換える必要がある。既存同期 API を保持しつつ GUI クリック導線から `start_add_*` を呼ぶ分離により、既存テスト互換と実 GUI の非ブロック化を両立した。

## 参考文献

- [ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
- [ADR 0076: インプット追加欄へのフォーリーと SE キュー導線および下部 SE デッキの常時表示とパッド生成](0076-input-picker-foley-se-queue-and-deck-visibility.md)
- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [ADR 0197: 非 IT ユーザー向けの DEGRADED 診断表示とワンクリック復旧アクションおよびトップバー発見性改善](0197-human-readable-degraded-diagnosis-and-recovery-actions.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [ADR 0204: トップバーの汎用 More メニュー廃止と各コントロールの元配置への復帰](0204-restore-top-bar-controls-from-more-menu.md)
- [ADR 0209: アセットブラウザから BGM デッキおよび SE キューへのドラッグ＆ドロップ追加](0209-asset-drag-drop-to-bgm-and-se-decks.md)
