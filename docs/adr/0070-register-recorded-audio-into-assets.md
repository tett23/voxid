# ADR 0070: REC 録音音声の自動アセット登録と Recorded 一覧への即時反映

Status: proposed

## 文脈

Voxid はトップバーの録音ボタンから 32-bit IEEE float WAV を録音し、録音済み音声を `Recorded` カテゴリのオーディオアセットとしてアセットブラウザへ取り込む体験を掲げている（[ADR 0026](0026-audio-recording-and-output-directory.md)、[ADR 0047](0047-prominent-foley-rec-button-and-recorded-category.md)）。
これに加えて、[ADR 0063](0063-foley-waveform-editor-trim-and-eq.md) は `Recorded` アセットを波形エディタでトリムおよび EQ 加工して再利用する導線を定めている。

しかし、現在の実装ではトップバーの `● REC` から `■ Stop` で録音を停止しても、録音された WAV ファイルがアセットブラウザの `Recorded` 一覧に表示されない、あるいは表示されても他の操作や環境条件で欠落する経路が複数存在する。
そのため、利用者はアプリの再起動や手動での `Rescan` 操作、またはファイルパスを指定した手動登録を行わなければ、録音直後の音声をアセットブラウザから試聴再生、ドラッグ＆ドロップ追加、および編集できない。

そこで本 ADR では、録音先ディレクトリとアセットスキャン基準パスの不整合、録音停止時の即時登録と非同期スキャン競合、IPC 停止時の同期漏れ、および `Recorded` タブへの反映導線を特定したうえで、録音停止完了と同時に再起動や手動再スキャンなしで再生、ドラッグ、編集できる仕組みを定める。

## 調査した事項

`.worktrees/adr-proposals` ワークツリー（`2e37d03`）のソースコードおよび関連 ADR を確認し、以下の事実を確かめた。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L553-L576) の `AudioAssetDirsConfig::default` は `recorded` の既定値を `vec!["recordings".to_string()]` としている。一方、[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L404-L470) の `resolve_recording_dir` は `recording.output_dir` が `None` のときプラットフォーム既定ディレクトリ（macOS では `$HOME/Downloads`、Windows では `%USERPROFILE%\Downloads`、Linux では `$XDG_DOWNLOAD_DIR` または `$HOME/Downloads`、フォールバックは `recordings`）を返し、`Some(rel)` の相対パスは `base_dir(config_path)` を基準に結合する。
- [crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs#L47-L94) の `AudioAssetCatalog::scan` は `config_path` を受け取らず、各カテゴリディレクトリをそのまま `Path::new(dir)` として `scan_wav_dir`（[L194-L229](../../crates/voxid/src/asset_catalog.rs#L194-L229)）へ渡している。そのため、`asset_dirs.recorded` の既定値 `"recordings"` や相対パス設定は `base_dir(config_path)` ではなくプロセスのカレントワーキングディレクトリ基準で解決され、外部ドロップ取込の `resolve_import_dest_dir`（[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L506-L531)）が `base_dir(config_path)` を基準にする設計と食い違っている。
- [crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs#L194-L208) の `scan_wav_dir` は `std::fs::read_dir` 失敗時にエラーを返さず黙って終了し、ディレクトリ内のすべてのサブディレクトリを再帰走査する。そのため、`recording.output_dir` が `None` の状態で `$HOME/Downloads` を `asset_dirs.recorded` へ追加して走査すると、大量のサブディレクトリ走査による遅延や OS 権限による走査失敗が生じる。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2606-L2613) の `GuiEngineBridge::asset_library_with_recording_dir` は `effective_recording_dir()` を `asset_dirs.recorded` へ一時追加するが、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1497-L1528) の `start_external_asset_import` は `bridge.config().assets.clone()` をそのまま使ってスキャンを実行し、`poll_external_asset_import` で `self.asset_catalog` を上書きしている。その結果、外部ドロップのたびに `effective_recording_dir()` の録音済みファイルが一覧から脱落する。
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L690-L700) の `AudioEngineRuntime::stop_recording` は、`RecordingWriter::stop`（[crates/voxid/src/recording.rs](../../crates/voxid/src/recording.rs#L358-L448)）の完了後に `self.recording_output_path = Some(summary.path.display().to_string())` を記録し、`AudioEngineRuntime::status`（[L276-L308](../../crates/voxid/src/engine/runtime.rs#L276-L308)）が `AudioEngineStatus.recording_output_path` として返す。この時点でヘッダ確定と `sync_all()` およびファイルクローズは完了しており、`WavFileDecoder` で即座にデコードできる。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2662-L2694) の `VoxidApp::toggle_recording` は録音停止成功時に `self.asset_catalog = bridge.scan_audio_assets()` を同期実行するだけで、返却された `status.recording_output_path` を直接 `AudioAssetCatalog` へ登録していない。さらに、進行中の非同期スキャン受信端 `self.asset_scan_rx`（[app.rs](../../crates/voxid-gui/src/app.rs#L1437-L1464)）を破棄しないため、直後の `tick_loading` 内 `poll_asset_scan` が録音開始前の古いスキャン結果で `self.asset_catalog` を上書きする競合が発生する。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L733-L735) の初期状態は `sidebar_tab = SidebarTab::Devices` かつ `asset_filter.category = None` であり、`toggle_recording` 完了後も `Assets` タブおよび `Recorded` カテゴリへの切替を行わない。加えて、`AudioAssetCatalog::scan`（[asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs#L86-L91)）は名前昇順で並べるため、`Recorded` 内では最新の `voxid-rec-YYYYMMDD-HHMMSS` ファイルが最下段に送られる。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L814-L827) の `VoxidApp::tick_ui` は `bridge.status()` をポーリングしておらず、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L705-L756) の `handle_embedded_ipc` が CLI（`voxid record stop`）等からの `IpcRequest::StopRecording` を処理しても、`VoxidApp` 側へ `recording_output_path` の登録、アセットスキャン、および `cx.notify()` が伝播しない。また、`RuntimeMode::AttachedClient`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2650-L2654)、[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L606-L609)）では録音先がデーモン側の `config_path` で決まるため、GUI 側の `effective_recording_dir()` とずれる場合にディレクトリスキャンだけでは新規ファイルを拾えない。
- [crates/voxid-gui/tests/adr0033_conditional_redraw.rs](../../crates/voxid-gui/tests/adr0033_conditional_redraw.rs#L161-L178) の `adr0033_i1_i3_a3_ipc_save_and_loading_or_recording_dirty_flag` は、`bridge` が接続された状態のテスト内で `this.state.audio_status.recording_active` と `recording_elapsed_ms` を直接書き換えて `tick_ui()` の再描画判定を検証している。

## 実装すること

本 ADR では、録音先パス解決とスキャン対象の統一、録音停止時の即時登録と競合防止、ならびに `Recorded` 一覧への即時反映と IPC 同期の 3 点を実装する。

### 1. 録音保存先とアセットスキャン基準パスの統一

[crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs) に、設定基準ディレクトリと走査深さを受け取る `AudioAssetCatalog::scan_from_config_dir(base_dir: Option<&Path>, library: &AudioAssetLibraryConfig, options: &AssetScanOptions)` を新設する。
既存の `AudioAssetCatalog::scan(library)` は後方互換のため維持し、`scan_from_config_dir(None, library, &AssetScanOptions::default())` へ委譲する。
`base_dir` が `Some(root)` の場合、`asset_dirs.bgm`、`asset_dirs.sfx`、および `asset_dirs.recorded` に含まれる相対パスは `root.join(dir)` に解決してから走査する。
これにより、カレントワーキングディレクトリに依存せず、`config.toml` の親ディレクトリ基準で書き出された `recordings` や相対パスの `recording.output_dir` を確実にスキャンできる。

さらに、録音ファイルの保存先解決は [ADR 0026](0026-audio-recording-and-output-directory.md) の `I2`（`output_dir = None` 時の OS 既定ダウンロードフォルダまたは `recordings`）を維持したまま、スキャン対象との整合を次の規則で保証する。

- `GuiEngineBridge::asset_scan_spec(&self) -> (Option<PathBuf>, AudioAssetLibraryConfig, AssetScanOptions)` を設け、`base_dir` として `vfs::base_dir(&self.config_path)` を返し、`library` として `self.asset_library_with_recording_dir()` を返す。
- `recording.output_dir` が `None` であり、かつ解決された `effective_recording_dir()` が `config.assets.asset_dirs.recorded` に明示登録されていない暗黙の OS ダウンロードフォルダである場合は、その追加ディレクトリを `AssetScanOptions::shallow_recorded_dirs` に登録して直下（深さ 1）のみを非再帰で走査する。これにより、`~/Downloads` 配下の無関係な巨大サブディレクトリ走査による UI 遅延や権限エラーを回避しつつ、`RecordingWriter` が直下へ作成する `voxid-rec-*.wav` を確実に収集できる。
- `recording.output_dir` が `Some(...)` で明示されている場合、および `config.assets.asset_dirs.recorded` に明示記載されているディレクトリは従来どおり再帰走査を維持する。
- `VoxidApp::start_asset_scan`、`VoxidApp::start_external_asset_import`、および `GuiEngineBridge::scan_audio_assets` はすべて同一の `asset_scan_spec` を使用し、外部ファイルドロップ完了後に `effective_recording_dir()` の `Recorded` エントリが欠落する不整合をなくす。

一方、`AudioAssetCatalog` の整列規則は、`Bgm` と `Sfx` について従来の名前昇順を維持しつつ、`AudioAssetCategory::Recorded` については `name.to_lowercase()` の降順（同名は `path` 降順）とする。
`RecordingWriter` はファイル名を `voxid-rec-YYYYMMDD-HHMMSS.wav` で採番するため、降順にすることで最新の録音テイクが常に `Recorded` 一覧の先頭に現れる。

### 2. 録音停止時の即時アセット登録と非同期スキャン競合の防止

[crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs) に `AudioAssetEntry::from_recorded_path(path: &Path) -> Option<Self>` と `AudioAssetCatalog::upsert_recorded_path(&mut self, path: &Path) -> Option<AudioAssetEntry>` を追加する。
`from_recorded_path` は、ファイルシステムを参照せずに `path` の拡張子が `.wav`（大文字と小文字を区別しない）かつファイル名幹部が非空であることを検査し、`AudioAssetCategory::Recorded`、`is_manual: false` の `AudioAssetEntry` を返す純粋関数である。
`upsert_recorded_path` は、非 `wasm32` 環境において `path.is_file()` で実ファイル存在を確認したうえで `from_recorded_path` と `normalize_asset_path` によって正規化エントリを生成し、同一正規化パスのエントリが既に `self.entries` に存在すればその既存エントリを複製して返し（重複追加しない）、存在しなければ `self.entries` へ追加して上記の整列規則で並べ直したうえで返す（`wasm32` 環境および存在しないパスでは `None` を返す）。

これと連動して、`VoxidApp`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)）には `asset_scan_generation: u64` と `pending_recorded_paths: Vec<PathBuf>`（上限 `PENDING_RECORDED_PATHS_LIMIT = 32` 件で、重複を省きつつ超過時は最古のエントリから破棄する）を追加する。
録音停止完了時（`stop_recording` 成功時、および後述の IPC 停止検知時）には、次の 3 段階の手順を必ず実行する。

1. 返却された `AudioEngineStatus.recording_output_path` が `Some(path_str)` のとき、`self.asset_catalog.upsert_recorded_path(Path::new(&path_str))` を即座に呼んで `self.asset_catalog` へ登録する。登録に成功したパスは `self.pending_recorded_paths` にも追加し、非同期スキャン完了時の補完に備える。
2. `self.asset_scan_generation = self.asset_scan_generation.wrapping_add(1)` とし、進行中だった古い `self.asset_scan_rx` を破棄し、古い `self.asset_scan_op_id` があれば `self.state.loading_tracker.finish(op_id)` で終了させる。これにより、録音前に走っていた古いバックグラウンドスキャン結果で新規録音が上書き消去されるレースを防ぐ。
3. 現在の `self.asset_scan_generation` をキャプチャした非同期の `self.start_asset_scan()` を開始する。`poll_asset_scan` は受信した `(generation, catalog)` の `generation == self.asset_scan_generation` を検証したうえで適用し、かつ `self.pending_recorded_paths` に残る実在ファイルを `upsert_recorded_path` で補完してから新しいカタログを確定する。

この 2 段階方式（`recording_output_path` からの即時登録と非同期ディレクトリ再スキャン）により、`RuntimeMode::AttachedClient` でデーモン側と保存先基準が異なる場合、または OS のダウンロードフォルダに権限制限や大量のファイルがある場合でも、録音停止完了と同時に 0 ms でアセット一覧へ登録される。
また、`RecordingWriter::stop` がヘッダ更新、`sync_all()`、およびファイルクローズを完了した後に `stop_recording` が返るため、登録直後のエントリに対して GUI の `Play`（`toggle_asset_preview`）、`+` 追加および `DraggedAsset` ドラッグ＆ドロップ（`add_asset_to_input`）、さらに [ADR 0063](0063-foley-waveform-editor-trim-and-eq.md) の `Edit` 操作（`asset-edit-{id}`）を即座に実行できる。

### 3. `Recorded` タブと一覧への自動反映、IPC 同期、および `cx.notify()`

GUI 上の録音ボタン（`toggle_recording`）で録音停止が完了したときは、利用者が再起動、タブ切替、および `Rescan` を手動で行わなくても録音結果をすぐ確認して操作できるよう、次の UI 更新と `cx.notify()` を行う。

- `self.sidebar_tab = SidebarTab::Assets` に切り替える。
- `self.asset_filter.category = Some(AudioAssetCategory::Recorded)` に切り替え、録音ファイルを隠す古い検索文字列を消すため `self.asset_filter.query.clear()` を実行する。
- `self.recording_status_notice = None` とし、`on_click` リスナーと `tick_ui` の双方から確実に `cx.notify()` が発火する状態を保証する。

さらに、CLI（`voxid record stop`）やローカル HTTP ブリッジなど IPC 経由の録音開始と停止を GUI へ確実に反映するため、`GuiEngineBridge`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)）に `ipc_recording_dirty: bool` と `take_ipc_recording_update(&mut self) -> Option<AudioEngineStatus>`、および `is_runtime_recording_active(&self) -> bool` を追加する。

- `handle_embedded_ipc` が `IpcRequest::StartRecording`、`IpcRequest::StopRecording`、または `IpcRequest::SetRecordingOutputDir` を正常処理したとき、`self.ipc_recording_dirty = true` を立てる。
- `VoxidApp::tick_ui`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L814-L827)）は、`bridge.take_ipc_recording_update()` が `Some(status)` を返したとき、`self.state.audio_status` を更新し、`!status.recording_active` であれば `recording_output_path` の即時登録とバックグラウンド再スキャンおよび `Recorded` カテゴリ反映を行い、`dirty = true` を返して `cx.notify()` を発火させる。
- また、`bridge.is_runtime_recording_active()` が `true` の間は `tick_ui` で `bridge.status().recording_elapsed_ms` を `self.state.audio_status` へ同期し、経過秒が変わったフレームで `cx.notify()` を発火させる。一方、`bridge.is_runtime_recording_active()` が `false` かつ IPC イベントもないアイドル時には `self.state.audio_status` を上書きしないことで、[ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md) のテスト（`adr0033_i1_i3_a3_ipc_save_and_loading_or_recording_dirty_flag`）が `state.audio_status` を直接操作して検証する挙動を壊さない。

## 実装しないこと

- 録音ファイル形式（48 kHz ステレオ 32-bit IEEE float WAV）やファイル命名規則（`voxid-rec-YYYYMMDD-HHMMSS.wav`）の変更（[ADR 0026](0026-audio-recording-and-output-directory.md) の領域）。
- OS 既定の録音保存先（macOS `$HOME/Downloads` 等）の解決仕様変更（[ADR 0026](0026-audio-recording-and-output-directory.md) `I2` を維持する）。
- 録音ファイルを自動的に `config.toml` の `[[assets.manual_assets]]` へ永続追記する処理（`config.toml` の肥大化を防ぐため、ディレクトリ走査とメモリ上カタログ即時登録で扱う）。
- トップバーの `● REC` / `■ Stop (MM:SS)` ボタンおよび `"Recorded"` 表記の見た目変更（[ADR 0047](0047-prominent-foley-rec-button-and-recorded-category.md) を維持する）。
- ブラウザ試用モード（`wasm32`）でのローカル WAV 録音とディレクトリ走査の有効化。

## 型とデータ構造

[crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs) に追加および拡張する型とメソッドは次のとおりである。

```rust
/// ディレクトリ走査時の走査深さと動作オプション（ADR 0070）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssetScanOptions {
    /// 直下（深さ 1）のみ非再帰で走査する `Recorded` 側の絶対または正規化済みパス集合。
    pub shallow_recorded_dirs: Vec<String>,
}

impl AudioAssetEntry {
    /// 録音済み WAV ファイルパスから `Recorded` カテゴリのエントリを純粋に組み立てる。
    /// 拡張子が `.wav`（大文字と小文字を区別しない）でない場合、またはファイル名が空の場合は `None` を返す。
    #[must_use]
    pub fn from_recorded_path(path: &Path) -> Option<Self>;
}

impl AudioAssetCatalog {
    /// `config.toml` の親ディレクトリ `base_dir` を基準に相対 `asset_dirs` を解決して走査する。
    #[must_use]
    pub fn scan_from_config_dir(
        base_dir: Option<&Path>,
        library: &AudioAssetLibraryConfig,
        options: &AssetScanOptions,
    ) -> Self;

    /// 既存カタログへ録音済み WAV パスを重複なく即時登録（または既存エントリ返却）する。
    /// 非 `wasm32` 環境で実ファイルが存在しない場合、または `wasm32` 環境では `None` を返す。
    pub fn upsert_recorded_path(&mut self, path: &Path) -> Option<AudioAssetEntry>;
}
```

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に追加する定数、メソッド、および状態フィールドは次のとおりである。

```rust
// GuiEngineBridge (bridge.rs)
impl GuiEngineBridge {
    /// `base_dir(&self.config_path)`、録音先を含めた `AudioAssetLibraryConfig`、および `AssetScanOptions` を返す。
    #[must_use]
    pub fn asset_scan_spec(&self) -> (Option<PathBuf>, AudioAssetLibraryConfig, AssetScanOptions);

    /// 内蔵ランタイムで録音中かどうかを返す（テストの合成状態と区別する）。
    #[must_use]
    pub fn is_runtime_recording_active(&self) -> bool;

    /// IPC 経由で録音開始、停止、または設定変更が処理された場合に最新ステータスを 1 回だけ返す。
    pub fn take_ipc_recording_update(&mut self) -> Option<AudioEngineStatus>;
}

// VoxidApp (app.rs)
pub const PENDING_RECORDED_PATHS_LIMIT: usize = 32;

pub struct VoxidApp {
    // 既存フィールドは維持する
    pub asset_scan_generation: u64,
    pub pending_recorded_paths: Vec<PathBuf>,
    #[cfg(not(target_family = "wasm"))]
    pub asset_scan_rx: Option<std::sync::mpsc::Receiver<(u64, AudioAssetCatalog)>>,
    // ...
}
```

## 不変条件

- `I1`: `AudioAssetCatalog::scan_from_config_dir(Some(base_dir), library, options)` は、`library.asset_dirs` 内の相対パスをプロセスのカレントワーキングディレクトリではなく `base_dir` 基準で解決し、`shallow_recorded_dirs` に一致するディレクトリは直下（深さ 1）のみを走査する。
- `I2`: `AudioAssetCatalog::upsert_recorded_path(path)` は、`.wav`（大文字と小文字を区別しない）の実在ファイルを正規化パスで重複排除してちょうど 1 件の `AudioAssetCategory::Recorded` エントリとして保持し、同一正規化パスに対する複数回の呼び出しや直後の再スキャンによって重複も欠落も起こさない。
- `I3`: `VoxidApp::toggle_recording` で録音を停止した直後、`AudioEngineStatus.recording_output_path` が有効な `.wav` ファイルを指す場合、GUI の再起動や手動再スキャンなしで `self.asset_catalog` に該当エントリが含まれ、`self.sidebar_tab == SidebarTab::Assets` かつ `self.asset_filter.category == Some(AudioAssetCategory::Recorded)` となり、`AudioAssetCategory::Recorded` 内のエントリは名前降順（最新録音優先）で整列する。
- `I4`: 録音前に開始された非同期アセットスキャンが録音停止後に完了しても、`asset_scan_generation` の不一致により古いスキャン結果で `self.asset_catalog` は上書きされず、`pending_recorded_paths` の録音済みファイルは最新の確定カタログに維持される。
- `I5`: 外部ファイルドロップ取込（`start_external_asset_import`）が完了した際も `asset_scan_spec`（`effective_recording_dir()` を含む）が使用され、既存の録音済みファイルは一覧から脱落しない。
- `I6`: IPC 経由で録音停止（`IpcRequest::StopRecording`）が実行された場合、次の `VoxidApp::tick_ui` は `true` を返して `self.state.audio_status.recording_active == false` へ更新し、新規録音ファイルを `self.asset_catalog` へ登録して再描画を通知する一方、録音非稼働かつ IPC イベントなしのアイドル時は `self.state.audio_status` を上書きしない。
- `I7`: [ADR 0026](0026-audio-recording-and-output-directory.md) の `I2`（`output_dir` 未指定時の既定録音ディレクトリ）および [ADR 0047](0047-prominent-foley-rec-button-and-recorded-category.md) の `I1` と `I2`（`"Recorded"` ラベル統一と `● REC` / `■ Stop (MM:SS)` トランスポート領域）は変更されない。

境界の入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `base_dir = Some("/proj")`、`asset_dirs.recorded = ["recordings"]`、CWD が別ディレクトリ `/tmp` | `/proj/recordings/*.wav` が `Recorded` として収集される | `I1` |
| `shallow_recorded_dirs` に指定されたディレクトリ直下に `take.wav`、サブディレクトリ `sub/nested.wav` が存在 | `take.wav` のみ収集され、`sub/nested.wav` は走査されない | `I1` |
| 存在しないパス、または `.txt` 拡張子のパスを `upsert_recorded_path` へ渡す | `None` を返し、`entries` は変化しない | `I2` |
| 同一の `voxid-rec-20261217-203000.wav` に対して `upsert_recorded_path` を 2 回実行 | `entries` 内の該当パス件数はちょうど `1` 件にとどまる | `I2` |
| `voxid-rec-20261217-100000.wav` と `voxid-rec-20261217-203000.wav` が `Recorded` に存在 | `203000` が `100000` より前に並ぶ | `I3` |
| 録音開始前に `start_asset_scan` を起動し、録音停止後に古いスキャン結果を送信 | 古い結果は破棄され、新規録音エントリが `asset_catalog` に残る | `I4` |
| 録音済みファイルが存在する状態で `start_external_asset_import` を完了 | `effective_recording_dir()` 配下の録音エントリと新規インポートの双方が一覧に残る | `I5` |
| `EmbeddedInGui` に対し `IpcRequest::StopRecording` を実行後に `tick_ui()` を呼ぶ | `tick_ui()` が `true` を返し、`asset_catalog` に録音ファイルが登録される | `I6` |
| アイドル状態のテストで `state.audio_status.recording_active = true` を直接設定し `tick_ui()` を呼ぶ | `bridge` は上書きせず、`tick_ui()` が `true` を返す（[ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md) 互換） | `I6` |
| デスクトップ環境で録音停止後に新規 `Recorded` 行の `Play` または `+`（`add_asset_to_input`）を実行 | エラーなく `WavFileDecoder` でデコードされ、プレビュー再生または入力追加が完了する | `I2, I3, I7` |

## 受けいれ条件

- `A1`: GUI で `● REC` をクリックして録音を開始し、`■ Stop` をクリックして停止した直後、GUI の再起動や `Rescan` ボタン押下なしで左サイドバーが `Assets` タブの `Recorded` フィルタへ切り替わり、新規録音ファイルが先頭に表示され、その行から即座に試聴再生（`Play`）および入力チャンネルへの追加とドラッグ＆ドロップ（`add_asset_to_input`）ができる。
- `A2`: `config.toml` がカレントディレクトリ以外の場所に置かれ、`asset_dirs.recorded` が相対パス `"recordings"`、かつ `recording.output_dir` が `None`（OS 既定ダウンロードフォルダ）または相対パスであっても、録音ファイルと既存 `recordings` 配下の双方が `Recorded` 一覧に正しく収集され、外部ファイルドロップ取込を実行しても録音済みファイルが一覧から消えない。
- `A3`: 録音前に走っていた非同期アセットスキャンが遅れて完了した場合でも、停止直後に登録された新規録音ファイルが一覧から消えず、CLI 等の IPC 経由で `StopRecording` を実行した場合も `tick_ui` で自動反映される。
- `A4`: `cargo test -p voxid` および `cargo test -p voxid-gui` が [ADR 0026](0026-audio-recording-and-output-directory.md)、[ADR 0047](0047-prominent-foley-rec-button-and-recorded-category.md)、および [ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md) の既存テストを含めてすべてパスする。

## テスト設計

単体テストは `crates/voxid/tests/adr0070_recorded_asset_registration.rs`、GUI 統合テストは `crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs` に次の名前で実装する。

- `adr0070_i1_scan_from_config_dir_resolves_relative_and_shallow_dirs`: `base_dir` を指定したときに CWD と無関係に相対 `asset_dirs.recorded` が解決されること、および `shallow_recorded_dirs` では直下の `.wav` のみ収集してサブディレクトリを再帰しないことを検証する（`I1`）。
- `adr0070_i2_upsert_recorded_path_deduplicates_and_orders_newest_first`: `upsert_recorded_path` が `.wav` 以外や非存在パスを無視し、同一正規化パスの重複を許さず、複数テイクが新しい順（名前降順）で並ぶことを検証する（`I2`, `I3`）。
- `adr0070_i3_a1_stop_recording_immediately_populates_recorded_tab_and_allows_playback_and_add`: `gpui::TestAppContext` 上で `VoxidApp` を起動し、`recording-toggle` をクリックして録音開始および停止を行うと、再スキャン押下や再起動なしで `sidebar_tab == SidebarTab::Assets`、`asset_filter.category == Some(AudioAssetCategory::Recorded)` となり、`asset_catalog` に録音ファイルが登録され、そのエントリに対して `toggle_asset_preview` と `add_asset_to_input` が成功することを検証する（`I2`, `I3`, `I7`, `A1`）。
- `adr0070_i4_stale_async_scan_does_not_overwrite_new_recording`: 録音開始前に古いバックグラウンドスキャン（`asset_scan_rx`）を仕込んだ状態で録音を停止し、その後 `poll_asset_scan` を呼んでも古い結果が破棄されて新規録音エントリが保持されることを検証する（`I4`, `A3`）。
- `adr0070_i5_a2_external_drop_import_preserves_recording_output_dir_assets`: `recording.output_dir` が `asset_dirs.recorded` と別ディレクトリにある状態で録音し、その後外部ファイルドロップ取込を実行しても録音済みアセットが一覧に残ることを検証する（`I5`, `A2`）。
- `adr0070_i6_a3_ipc_stop_recording_updates_app_catalog_on_tick`: `bridge.handle_ipc_request_for_test(IpcRequest::StopRecording)` による停止後、`tick_ui()` が `true` を返して `state.audio_status.recording_active` を `false` に更新し、`asset_catalog` へ新規録音が登録されること、およびアイドル時の [ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md) 互換性を検証する（`I6`, `A3`）。

手動確認（`A1`, `A4`）として、デスクトップ版 `voxid-gui` を起動して `Devices` タブが表示された状態からトップバーの `● REC` を押し、発声後に `■ Stop` を押したとき、即座に左サイドバーが `Assets` タブの `Recorded` 一覧へ切り替わって最新テイクが先頭に表示され、そのまま `Play` での試聴、タイムラインやノードエディタへのドラッグ追加、および編集画面への遷移ができることを実機で確認する。

## トレードオフ

録音停止の完了時に `AudioEngineStatus.recording_output_path` をメモリ上の `AudioAssetCatalog` へ即時登録し、同時に非同期のディレクトリ再スキャンを走らせる二段構えを採用した理由は、応答速度と OS 環境差異への耐性を両立するためである。
別の案として `[[assets.manual_assets]]` へ毎回追記する方法もあるが、録音のたびに `config.toml` が肥大化してファイル移動や削除のたびに不整合エントリが残る欠点がある。
また、既定保存先である OS ダウンロードフォルダを非再帰走査とする案は、サブディレクトリに整理した過去の録音を手動で移動した場合に既定では拾えなくなる制約を伴うが、そのような用途では設定画面または `config.toml` の `assets.asset_dirs.recorded` に明示ディレクトリを指定することで再帰走査の対象にできるため、安全性と応答性の利点が上回る。

録音停止時に左サイドバーを自動的に `Assets` タブの `Recorded` フィルタへ切り替える判断は、フォリー収録の主用途である「録音してすぐ確認、編集、配置する」一連の作業手順を最短にするためである。
デバイス設定作業の途中で録音を停止した場合でも 1 クリックで `Devices` タブへ戻れるため、録音直後にどこへ保存されたか分からなくなる問題を解消する利点が大きい。

## 参考文献

- [ADR 0019: 音声アセット一覧ブラウザとドラッグ＆ドロップによる入力追加およびループ再生統合](0019-audio-asset-browser-and-drag-to-input.md)
- [ADR 0020: 外部アプリケーションからのファイルドロップによるアセットコピー取り込み](0020-external-file-drop-copy-to-assets.md)
- [ADR 0026: 録音パイプラインと保存先ディレクトリ設定および管理 UI](0026-audio-recording-and-output-directory.md)
- [ADR 0033: GUI の条件付き再描画と 30 fps スロットリング](0033-gui-conditional-redraw-and-30fps-throttle.md)
- [ADR 0047: フォーリー録音ボタンの独立強調配置と Recorded カテゴリ表記の統一](0047-prominent-foley-rec-button-and-recorded-category.md)
- [ADR 0063: フォーリー録音済み音声の波形エディタとトリムおよびオフライン EQ 書き出し](0063-foley-waveform-editor-trim-and-eq.md)
