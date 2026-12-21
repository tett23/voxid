# ADR 0063: フォーリー録音済み音声の波形エディタとトリムおよびオフライン EQ 書き出し

Status: superseded [{"part":"実装すること / 3 の GUI が LoadPreviewClip を送りカーソルを直接読む部分、4 の 3 番の再生位置を preview_cursor_frames から求める部分","by":["docs/adr/0230-daemon-asset-preview-over-ipc.md"],"kind":"replace"}]

## 文脈

Voxid はフォーリー収録の用途において、トップバーの録音ボタンから 32-bit IEEE float WAV を録音し、`Recorded` カテゴリのオーディオアセットとしてアセットブラウザへ取り込む機能を持つ（[ADR 0026](0026-audio-recording-and-output-directory.md)、[ADR 0047](0047-prominent-foley-rec-button-and-recorded-category.md)）。
しかし現在の構成では、録音済み WAV ファイルの前後に入った無音区間や不要なノイズ部分をアプリ内で切り落とす手段がない。
また、録音した素材に対してローカットや音質補正のイコライザー（EQ）をオフラインで適用し、プレビュー確認したうえで保存する手段も存在しない。

そのため現状では、録音後に外部の波形編集ソフトウェアを起動してトリミングや EQ 加工を行い、再び保存先ディレクトリへ配置し直す手間が発生する。
さらに、録音直後の素材を安全に試聴しながら加工するには、確定保存まで元の録音ファイルを書き換えない非破壊編集と、試行錯誤をやり直せる Undo/Redo 履歴が不可欠である。

そこで本 ADR では、`voxid` コアエンジンへの純粋な音声バッファ編集と WAV 書き出し関数の切り出し、および `voxid-gui` 上の非破壊波形エディタモーダルの仕様を定める。

## 調査した事項

`.worktrees/adr-proposals` ワークツリーのソースコードを調査し、以下の事実を確認した。

- `WavFileDecoder`（[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs#L35-L114)）は、16/24/32-bit PCM および 32-bit IEEE float の RIFF WAVE ファイルを解析し（[file_source.rs](../../crates/voxid/src/file_source.rs#L124-L228)）、線形補間リサンプリングを経て（[file_source.rs](../../crates/voxid/src/file_source.rs#L230-L257)）48,000 Hz ステレオの `DecodedAudioClip`（[file_source.rs](../../crates/voxid/src/file_source.rs#L22-L26)）へ変換する。
- `write_wav_header_bytes`（[crates/voxid/src/recording.rs](../../crates/voxid/src/recording.rs#L32-L54)）は、48,000 Hz、2 チャンネル、32-bit IEEE float（`WAV_FORMAT_IEEE_FLOAT = 3`）の 44 バイトヘッダを生成するが、`crates/voxid` 内にメモリ上の `StereoFrame` スライスから WAV バイト列全体を生成して保存する汎用関数およびバッファ編集関数はない。
- `EqBandConfig`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L278-L325)）および `ParametricEqConfig`（[config.rs](../../crates/voxid/src/config.rs#L329-L395)）は、`LowShelf`、`Peaking`、`HighShelf`、`LowPass`、`HighPass` の 5 種類の `EqFilterType`（[config.rs](../../crates/voxid/src/config.rs#L242-L248)）を最大 `MAX_EQ_BANDS = 8` バンドまで保持する。
- `ParametricEqProcessor`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L307-L394)）は `ParametricEqConfig` から係数を計算して `process_frame` および `process_block` でステレオフレームを処理でき、`eq_magnitude_db`（[compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L398-L436)）は任意の周波数での合成ゲイン特性を dB で算出できる。
- `AudioGraph`（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L280-L316)）は、設定済み入力チャンネルに紐づく `file_slots: Vec<FilePlaybackSlot>`（[graph.rs](../../crates/voxid/src/engine/graph.rs#L286)）と、旧クリップを返却する `file_return_tx`（[graph.rs](../../crates/voxid/src/engine/graph.rs#L306)）を持つが、設定へ永続化せずに一時クリップを試聴するための独立したプレビュースロットを持たない。
- `VoxidApp::toggle_asset_preview`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1601-L1644)）は、アセットブラウザでの再生ボタン押下時に該当パスが未登録であれば `bridge.add_file_audio_input_from_asset`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1642-L1669)）を呼んで `VoxidConfig` へ新規 `OneShotAudio` 入力を追加する。
- `VoxidApp::toggle_recording`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2662-L2694)）は録音停止後に `bridge.scan_audio_assets()` を呼んで `asset_catalog` を更新し、`AudioEngineStatus.recording_output_path`（[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L290)）が最後の録音パスを保持する。
- `render_settings_panel`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8019-L8120)）は全画面オーバーレイ要素（`settings-panel-overlay`）としてモーダルパネルを描画し、`paint_waveform_canvas`（[app.rs](../../crates/voxid-gui/src/app.rs#L9057-L9151)）は `decimate_waveform_buckets` と `shape_waveform_sample` を用いて L/R 2 レーンの波形を描画している。
- `crates/voxid/src/fs.rs` は `#[cfg(feature = "fs")]` 配下に配置され、一時ファイル作成と `sync_all` 後のリネームで原子的書き込みを行う `write_atomic`（[fs.rs](../../crates/voxid/src/fs.rs#L671-L691)）を提供する。

## 実装すること

### 1. コアエンジンの純粋オーディオバッファ編集と WAV エンコード

コアライブラリ `crates/voxid` の `engine::audio_edit` モジュール（[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) から公開）に、ファイルシステムや GUI に依存しない純粋関数群として音声バッファ編集および WAV バイト列生成機能を実装する。
OS 非依存の純粋モジュールとして切り出すことで、`wasm32` ターゲットのビルド互換性を保ったまま決定論的な単体テストを実行できる。

編集対象の基本データ形式は、既存の `WavFileDecoder` および `AudioGraph` と同じ 48,000 Hz ステレオ `StereoFrame`（`[f32; 2]`）配列とする。
これにより、16-bit PCM、24-bit PCM、32-bit PCM、および 32-bit IEEE float のいずれの入力 WAV ファイルであってもデコード後は均一な `f32` ステレオバッファとして処理できる。

提供する純粋関数と振る舞いは次のとおりである。

- **選択範囲の正規化（`FrameRange::normalized`）**: 開始フレーム `start` と終了フレーム `end` を受け取り、バッファ長 `total_frames` 以内にクランプしたうえで `start > end` なら入れ替えを行い、半開区間 `[start, end)` を返す。
- **前後トリム（`trim_to_range`）**: 指定した選択範囲 `[start, end)` のみを残し、範囲外の前方および後方フレームを切り落とした新しい `Vec<StereoFrame>` を返す。有効範囲長が `0` の場合（空バッファ、または `start == end`）は `AudioEditError::EmptyResult` を返し、空データを生成しない。
- **選択区間カット（`cut_range`）**: 選択範囲 `[start, end)` を削除し、`[0..start)` と `[end..len)` を連結した新しい `Vec<StereoFrame>` を返す。`start == end` の場合は変更なしのコピーを返し、全区間が削除されて残りフレーム数が `0` になる場合は `AudioEditError::EmptyResult` を返す。
- **無音区間の自動検出（`detect_non_silent_range`）**: 先頭および末尾から振幅 `max(|L|, |R|)` を走査し、指定した閾値（既定 `-48.0 dBFS`）以上の最初のフレームと最後のフレームを検出したうえで、前後に余白フレーム数 `pad_frames`（既定は 48,000 Hz で 10 ms に相当する `480` フレーム）を付与した `FrameRange` を返す。すべてのフレームが閾値未満または非有限値のみで構成される場合は `None` を返し、無音録音に対する誤った全削除を防ぐ。
- **フェードインとフェードアウト（`apply_fade_in` / `apply_fade_out`）**: 指定した対象区間 `[start, end)` に対し、フェード種別 `FadeCurve`（`Linear` または `SmoothCosine`）に応じたゲイン係数を乗算した新しい `Vec<StereoFrame>` を返す。`FadeCurve::Linear` では正規化進行度 `t`（`0.0..=1.0`）をそのまま使い、`FadeCurve::SmoothCosine` では `0.5 * (1.0 - (PI * t).cos())` を用いる。フェードインの進行度 `t` は区間内の要素番号 `i`（`0..len`）に対して `len == 1` のとき `0.0`、それ以外は `i as f32 / (len - 1) as f32` とし、フェードアウトでは `1.0 - t` とする。
- **オフライン EQ 適用（`apply_parametric_eq_offline`）**: 既存の `ParametricEqConfig` と `ParametricEqProcessor` を用いて、入力フレーム列に対して先頭から末尾まで `ParametricEqProcessor::process_frame` を順に適用した新しい `Vec<StereoFrame>` を返す。入力の `eq.bypass` が `true`、または `eq.bands` が空もしくは全バンド無効の場合は、各サンプルの有限値サニタイズ（非有限値を `0.0` へ置換）のみを行った複製を返す。
- **フォーリー向け EQ プリセット（`FoleyEqPreset::to_config`）**: `Flat`、`FoleyRumbleCut`（100 Hz `HighPass`）、`VoicePresence`（100 Hz `HighPass` と 3.2 kHz `+3.0 dB` `Peaking`）、`CrispFoley`（80 Hz `HighPass` と 5.0 kHz `+2.5 dB` `HighShelf`）の各プリセットを `ParametricEqConfig` として生成する。既存の `EqBandConfig` 型をそのまま用いるため、将来 [ADR 0057](0057-eq-steep-hpf-lpf-slope-and-direct-controls.md) のスロープ拡張が実装された際も同一経路で互換を保てる。
- **波形表示列デシメーション（`compute_waveform_columns`）**: 表示開始フレーム `view_start` から終了フレーム `view_end` までの区間を最大列数 `max_cols` に集約し、各列の L/R 最大ピーク振幅（`peak_l`、`peak_r`）を返す。区間が空、または `max_cols == 0` の場合は空の `Vec` を返す。
- **32-bit IEEE float WAV エンコード（`encode_wav_f32_stereo`）**: `frames: &[StereoFrame]` と `sample_rate_hz: u32` を受け取り、先頭に 44 バイトの RIFF WAVE ヘッダ（`format_tag = 3`、2 チャンネル、`bits_per_sample = 32`）を置き、後続に各フレームの L/R `f32` サンプルをリトルエンディアンで書き込んだ `Vec<u8>` を返す。非有限サンプル（`NaN` や無限大）は `0.0` へ正規化してから書き込み、`frames` が空の場合やデータバイト長が `u32::MAX - 36` を超える場合は `AudioEditError` を返す。

### 2. ファイル書き出しとバックアップ保護およびアセット再読込

ファイルシステムへの永続化処理は `crates/voxid/src/fs.rs`（`#[cfg(feature = "fs")]`）に `save_edited_wav` として実装し、保存完了まで元の WAV ファイルを保護する。
ブラウザ試用モード（`wasm32`）など `fs` 機能が無効な環境では、保存操作は非致命のエラーメッセージを返して安全に縮退する。

書き出しモード `SaveEditedWavMode` は次の 2 種類とし、バックアップを作らない破壊的直接上書きは提供しない。

- **新規ファイル保存（`SaveAsNew`）**: 元のファイルパス `<dir>/<stem>.wav` に対して `<dir>/<stem>-edited.wav`（既に存在する場合は `-edited-1.wav`、`-edited-2.wav` と連番を探索）を生成し、`write_atomic` で書き込む。元ファイルには一切触れない。
- **バックアップ付き上書き保存（`OverwriteWithBackup`）**: まず元ファイルのバイト列を `<dir>/<filename>.bak`（既に存在する場合は `<filename>.bak.1`、`<filename>.bak.2` と非衝突名を生成）へ書き出して `sync_all` で確定させた後、元ファイルパスに対して `write_atomic` で編集済み WAV バイト列を原子的に上書きする。バックアップの作成に失敗した場合は、元ファイルの上書きを実行せずエラーを返す。

書き出し完了後、GUI 側のブリッジ（`crates/voxid-gui/src/bridge.rs`）は直ちに `scan_audio_assets()` を再実行してアセットブラウザの一覧を更新する。
さらに、`OverwriteWithBackup` で保存されたパスを参照している `LoopAudio`、`OneShotAudio`、または `SeButton` が現在の構成に存在する場合には、該当ファイルソースの再デコードとクリップ差し替え（`load_file_sources` 相当）を実行し、ミキサーや SE パッド上の音声も最新状態へ同期する。

### 3. 非破壊プレビュー再生と編集履歴（Undo/Redo）

波形エディタの編集セッション `WaveformEditorSession` は、元のデコード済みクリップ `original_frames: Arc<[StereoFrame]>`、時間軸およびフェードの編集結果を保持する作業バッファ `working_frames: Vec<StereoFrame>`、非破壊で適用する `eq_config: ParametricEqConfig`、および `eq_preview_enabled: bool` を保持する。
開いた時点の WAV ファイルや `original_frames` はセッション中に変更せず、確定保存操作が実行されるまでディスク上の元ファイルへ一切書き込まない。

Undo/Redo 履歴は `undo_stack: VecDeque<WaveformEditSnapshot>` と `redo_stack: VecDeque<WaveformEditSnapshot>` で管理し、既存のノードエディタ（[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)）と揃えて上限を `FOLEY_EDIT_UNDO_LIMIT = 64` 件とする。
各スナップショット `WaveformEditSnapshot` は `working_frames: Vec<StereoFrame>`、`selection: Option<FrameRange>`、および `eq_config: ParametricEqConfig` を保持する。
時間軸編集（トリム、カット、無音自動トリム、フェード適用）および EQ の確定変更（プリセット適用やバンド編集確定）を実行するたびに現在の状態を `undo_stack` へ積み、`redo_stack` を空にする。
スライダの連続ドラッグなど高頻度に発生する EQ パラメータ操作では、ドラッグ開始時に 1 回だけスナップショットを保存して履歴の肥大を防ぐ。

試聴再生の非破壊性を保つため、`AudioGraph`（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)）へ設定非永続の専用プレビュースロット `preview_slot: FilePlaybackSlot` と、再生中カーソル位置をロックフリーで読み取れる共有原子カウンタ `preview_cursor_frames: Arc<AtomicU64>` を追加する。
`EngineCommand`（[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)）には `LoadPreviewClip { clip: DecodedAudioClip, auto_play: bool }` と `StopPreview` を追加する。

GUI からプレビュー再生（`Play Selection` または `Play All`）が指示されると、制御スレッド上で `working_frames` の対象区間（選択範囲または全体）を切り出し、`eq_preview_enabled` が有効であれば `apply_parametric_eq_offline` を適用した一時 `DecodedAudioClip` を生成し、`LoadPreviewClip` でオーディオスレッドへ送る。
このとき `WaveformEditorSession.preview_range_offset` に再生開始フレーム位置を記録するため、GUI は `preview_range_offset + preview_cursor_frames` から編集バッファ上の絶対プレイヘッド位置を算出できる。
この経路を用いることで、`VoxidApp::toggle_asset_preview` のように `config.toml` へ一時的な `OneShotAudio` 入力を自動追加せずに試聴でき、交換後の古い `DecodedAudioClip` は既存の `file_return_tx` を介して制御スレッドで解放されるためオーディオスレッドでの解放やヒープ確保が発生しない。
また、`AudioGraph` において `preview_slot` の出力は録音タップ（`push_compiled_recording_tap` および `push_standard_recording_tap`）の後に `monitor` バッファへ直接加算するため、エディタの試聴音声が出力バスや録音ファイルへ混入しない。

### 4. GUI 波形エディタモーダルと操作導線

`VoxidApp`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)）に波形エディタモーダル `render_foley_editor_modal` を追加し、開く導線を 2 箇所に設ける。

- **アセットブラウザ行**: `Assets` タブの各アセット行 `asset-row-{id}`（[app.rs](../../crates/voxid-gui/src/app.rs#L4075-L4141)）に `Edit` ボタン（要素 ID `asset-edit-{id}`）を追加する。
- **録音停止後の通知導線**: 録音停止が成功し、`AudioEngineStatus.recording_output_path` が取得できたときに、直近録音のパスを保持してトップバー近傍の通知またはステータス領域からワンクリックで波形エディタを開けるボタン（要素 ID `rec-edit-latest`）を表示する。

モーダルの構成要素と操作仕様は次のとおりである。

1. **ヘッダ領域**: 編集対象ファイル名、サンプルレートと長さ（`MM:SS.mmm`）、未保存変更インジケータ（`* Modified`）、および閉じるボタン（`foley-editor-close`）を配置する。未保存変更がある状態で閉じる操作が行われた場合は、破棄の確認状態（`Discard & Close` / `Cancel`）をモーダル内に表示して意図しない編集破棄を防ぐ。
2. **全体オーバービューとメイン波形キャンバス**: 上部にクリップ全体の波形と現在の表示ウィンドウ範囲 `[view_start, view_end)` を示すオーバービューバーを配置し、その下にズームおよびスクロール可能なメイン波形キャンバス（要素 ID `foley-editor-waveform`）を配置する。ズーム倍率は `1.0x`（全体表示）から最大ズーム（1 画面 `128` フレーム表示相当）まで変更でき、`Zoom +`、`Zoom -`、`Fit` ボタン、水平スクロールバー、およびマウスホイール操作で表示ウィンドウを移動できる。
3. **範囲選択と再生プレビュー**: メイン波形キャンバス上の左ドラッグで選択範囲 `[sel_start, sel_end)` を指定し、開始、終了、および選択長を `MM:SS.mmm` 形式で表示する。再生プレビュー時は `preview_range_offset + preview_cursor_frames` に基づく縦線プレイヘッドを波形上へ描画し、選択範囲があれば選択区間のみ、選択がなければ全体を再生する（`Play` / `Stop`）。
4. **波形編集ツールバー**: `Trim`（選択範囲を残して前後切り落とし）、`Cut`（選択区間を中抜き削除）、`Auto Trim Silence`（`detect_non_silent_range` で検出した範囲で即座に前後トリムを実行し、全区間無音時は変更せず通知を表示）、`Fade In`（選択範囲があれば選択範囲へ、なければ先頭 100 ms 相当の `4,800` フレームへ `FadeCurve::SmoothCosine` を適用）、`Fade Out`（選択範囲があれば選択範囲へ、なければ末尾 100 ms 相当の `4,800` フレームへ適用）、`Undo`、`Redo` の各ボタンを配置する。
5. **EQ プレビューパネル**: 既存の `EqBandConfig` を操作する簡易バンド編集（最大 `MAX_EQ_BANDS` である 8 バンドまでのオンとオフ、フィルタタイプ選択、`Freq`、`Gain`、`Q` の調整）に加え、フォーリープリセット選択ボタン（`Flat`、`Rumble Cut`、`Voice Presence`、`Crisp`）、`EQ Preview` バイパストグル、および `eq_magnitude_db` を用いた周波数特性カーブ表示を備える。
6. **書き出しコントロール**: `Save New`（新規ファイル保存）、`Overwrite (Backup)`（`.bak` 作成後に上書き保存）の各ボタンと、書き出し結果またはエラーメッセージを表示するステータス欄を配置する。

## 実装しないこと

- 複数クリップを並べるマルチトラックのタイムライン編集やミキシング機能。
- バックアップを作成しない破壊的な上書き保存モード。
- 録音実行中のリアルタイム波形に対する追従編集、および MP3、FLAC、16-bit PCM などの別フォーマットでの書き出し。
- サードパーティ VST3 プラグインを通したオフラインバウンス処理。

## 型とデータ構造

### `crates/voxid/src/engine/audio_edit.rs`

コアエンジンの純粋編集関数群と型を次のように定義する。

```rust
use crate::config::{EqBandConfig, EqFilterType, ParametricEqConfig};
use crate::mixer::StereoFrame;

/// Default silence threshold in dBFS used by `detect_non_silent_range`.
pub const DEFAULT_SILENCE_THRESHOLD_DB: f32 = -48.0;

/// Default padding in frames (10 ms at 48 kHz) kept around non-silent audio.
pub const DEFAULT_SILENCE_PAD_FRAMES: usize = 480;

/// Closed-open frame range `[start, end)` within a stereo frame buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRange {
    pub start: usize,
    pub end: usize,
}

impl FrameRange {
    /// Clamps `start` and `end` to `total_frames` and swaps them if `start > end`.
    #[must_use]
    pub fn normalized(self, total_frames: usize) -> Self;

    /// Returns `end.saturating_sub(start)`.
    #[must_use]
    pub const fn len(self) -> usize;

    /// Returns `true` when `start >= end`.
    #[must_use]
    pub const fn is_empty(self) -> bool;
}

/// Fade envelope shape for `apply_fade_in` and `apply_fade_out`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FadeCurve {
    Linear,
    SmoothCosine,
}

/// Built-in EQ presets tailored for foley recordings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoleyEqPreset {
    Flat,
    FoleyRumbleCut,
    VoicePresence,
    CrispFoley,
}

impl FoleyEqPreset {
    #[must_use]
    pub fn to_config(self) -> ParametricEqConfig;
}

/// Aggregated L/R peak bin for a single horizontal display column.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveformDisplayColumn {
    pub start_frame: usize,
    pub end_frame: usize,
    pub peak_l: f32,
    pub peak_r: f32,
}

/// Errors returned by pure audio editing and WAV encoding operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioEditError {
    EmptyResult,
    InvalidSampleRate(u32),
    DataTooLarge(usize),
}

pub fn trim_to_range(
    frames: &[StereoFrame],
    range: FrameRange,
) -> Result<Vec<StereoFrame>, AudioEditError>;

pub fn cut_range(
    frames: &[StereoFrame],
    range: FrameRange,
) -> Result<Vec<StereoFrame>, AudioEditError>;

pub fn detect_non_silent_range(
    frames: &[StereoFrame],
    threshold_db: f32,
    pad_frames: usize,
) -> Option<FrameRange>;

pub fn apply_fade_in(
    frames: &[StereoFrame],
    range: FrameRange,
    curve: FadeCurve,
) -> Vec<StereoFrame>;

pub fn apply_fade_out(
    frames: &[StereoFrame],
    range: FrameRange,
    curve: FadeCurve,
) -> Vec<StereoFrame>;

pub fn apply_parametric_eq_offline(
    frames: &[StereoFrame],
    eq: &ParametricEqConfig,
    sample_rate_hz: u32,
) -> Vec<StereoFrame>;

pub fn compute_waveform_columns(
    frames: &[StereoFrame],
    view_start: usize,
    view_end: usize,
    max_cols: usize,
) -> Vec<WaveformDisplayColumn>;

pub fn encode_wav_f32_stereo(
    frames: &[StereoFrame],
    sample_rate_hz: u32,
) -> Result<Vec<u8>, AudioEditError>;
```

### `crates/voxid/src/engine/mod.rs` および `crates/voxid/src/fs.rs`

`EngineCommand` へ非永続プレビュー用のコマンドを追加し、`fs` モジュールへ書き出しモードと結果を定義する。

```rust
// crates/voxid/src/engine/mod.rs (EngineCommand の追加バリアント)
#[serde(skip)]
LoadPreviewClip {
    clip: DecodedAudioClip,
    auto_play: bool,
},
StopPreview,

// crates/voxid/src/fs.rs (#[cfg(feature = "fs")])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveEditedWavMode {
    SaveAsNew,
    OverwriteWithBackup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedWavSaveReport {
    pub output_path: PathBuf,
    pub backup_path: Option<PathBuf>,
}

pub fn save_edited_wav(
    source_path: &Path,
    wav_bytes: &[u8],
    mode: SaveEditedWavMode,
) -> Result<EditedWavSaveReport, FsError>;
```

### `crates/voxid-gui/src/app.rs`

GUI 側の波形エディタ状態と Undo/Redo 履歴を次のように定義する。

```rust
pub const FOLEY_EDIT_UNDO_LIMIT: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct WaveformEditSnapshot {
    pub working_frames: Vec<StereoFrame>,
    pub selection: Option<FrameRange>,
    pub eq_config: ParametricEqConfig,
}

#[derive(Debug, Clone)]
pub struct WaveformEditorSession {
    pub source_path: PathBuf,
    pub asset_name: String,
    pub sample_rate_hz: u32,
    pub original_frames: Arc<[StereoFrame]>,
    pub working_frames: Vec<StereoFrame>,
    pub view_start: usize,
    pub view_end: usize,
    pub selection: Option<FrameRange>,
    pub eq_config: ParametricEqConfig,
    pub eq_preview_enabled: bool,
    pub selected_eq_band: usize,
    pub undo_stack: VecDeque<WaveformEditSnapshot>,
    pub redo_stack: VecDeque<WaveformEditSnapshot>,
    pub dirty: bool,
    pub confirm_discard_on_close: bool,
    pub preview_playing: bool,
    pub preview_range_offset: usize,
    pub status_message: Option<String>,
}
```

## 不変条件

- `I1`: `trim_to_range` および `cut_range` が成功を返したとき、結果バッファ長は常に `1` 以上かつ `frames.len()` 以下であり、`trim_to_range` では正規化済み選択範囲 `r.len()` に等しく、`cut_range` では `frames.len() - r.len()` に等しく、残余長が `0` となる場合は常に `Err(AudioEditError::EmptyResult)` を返して呼び出し元の状態を変更しない。
- `I2`: `apply_fade_in` と `apply_fade_out` は入力と同一のフレーム数を保ち、対象範囲 `r` 外のすべてのフレームをビット単位で無変更のまま返し、`r.len() >= 2` のときに `apply_fade_in` の先頭フレーム `r.start` の振幅は `0.0`、`apply_fade_out` の末尾フレーム `r.end - 1` の振幅は `0.0` となる。
- `I3`: `apply_parametric_eq_offline` は常に入力と同一のフレーム数および有限値サンプルのみを返し、`eq.bypass == true` または有効バンド数 `0` の場合は入力のサニタイズ済み複製と一致する。
- `I4`: `encode_wav_f32_stereo` は非空の入力と有効なサンプルレートに対して先頭 44 バイトの RIFF WAVE ヘッダ（`format_tag = 3`、2 チャンネル、32-bit float、指定サンプルレート）と後続 `frames.len() * 8` バイトのリトルエンディアンサンプル列（計 `44 + frames.len() * 8` バイト）を返し、そのバイト列を `WavFileDecoder::decode_bytes`（`sample_rate_hz == 48_000`）で再読込したフレームは非有限値を `0.0` にサニタイズした元データと一致する。
- `I5`: `WaveformEditorSession` の `undo_stack` および `redo_stack` の要素数は常に `FOLEY_EDIT_UNDO_LIMIT`（`64`）以下であり、編集操作後に `undo` を実行して直後に `redo` を実行すると操作直後の `working_frames` および `eq_config` に一致し、`save_edited_wav` の `SaveAsNew` は元ファイルの内容を変更せず、`OverwriteWithBackup` は元ファイル内容と同一のバックアップファイルを確定生成した後にのみ元パスを置換する。
- `I6`: `detect_non_silent_range` は非有限値を無音として扱い、閾値以上の有限フレームが存在しない場合は常に `None` を返し、`Some(r)` を返す場合は常に `0 <= r.start < r.end <= frames.len()` を満たす。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空のフレーム列に対する `trim_to_range` または `cut_range` | `Err(AudioEditError::EmptyResult)` を返す | `I1` |
| 全区間を選択した `cut_range`（`start = 0, end = len`） | `Err(AudioEditError::EmptyResult)` を返す | `I1` |
| 100 フレームに対する `trim_to_range(20..50)` | 長さ 30 で元スライス `[20..50]` と一致するバッファを返す | `I1` |
| 100 フレームに対する `cut_range(20..50)` | 長さ 70 で元スライス `[0..20]` と `[50..100]` の連結を返す | `I1` |
| 長さ 1 フレーム区間 `[10..11)` への `apply_fade_in` / `apply_fade_out` | 長さ不変で区間外 `[0..10)` と `[11..len)` は変化せずパニックしない | `I2` |
| `bypass = true` または全バンド無効の `ParametricEqConfig` での `apply_parametric_eq_offline` | 入力フレーム数と同一でサニタイズ後の各サンプル値が元と一致する | `I3` |
| 空フレーム列または `sample_rate_hz = 0` での `encode_wav_f32_stereo` | `Err(AudioEditError::EmptyResult)` または `Err(AudioEditError::InvalidSampleRate(0))` を返す | `I4` |
| `48_000 Hz` 4 フレームでの `encode_wav_f32_stereo` → `WavFileDecoder::decode_bytes` ラウンドトリップ | 総バイト数 `76` バイトとなり、デコード結果が元フレームと一致する | `I4` |
| 65 回連続で編集を積んだ `WaveformEditorSession` | `undo_stack.len() == 64` となり最古の 1 件が破棄される | `I5` |
| 既に `take.wav.bak` が存在する状態での `OverwriteWithBackup` | 元ファイルを `take.wav.bak.1` へ退避した後に `take.wav` を原子的に置換する | `I5` |
| `NaN` と `+inf` を含むフレーム列への `detect_non_silent_range` | 非有限値を無音扱いとしてパニックせず、有限の有音区間がなければ `None` を返す | `I6` |

## 受けいれ条件

- `A1`: `voxid::engine::audio_edit` に切り出されたトリム、区間カット、無音区間検出、フェードインとフェードアウト、オフライン EQ 適用、波形表示列デシメーション、および 32-bit IEEE float WAV エンコードの各純粋関数が、`cargo test -p voxid` で単体テストをパスする。
- `A2`: `voxid::fs::save_edited_wav` の `SaveAsNew`（`-edited.wav` 重複回避）および `OverwriteWithBackup`（`.bak` バックアップ作成と原子的置換）、ならびに `WavFileDecoder` とのラウンドトリップがテストで検証されている。
- `A3`: `WaveformEditorSession` のズームおよびスクロール計算、選択範囲操作、64 段 Undo/Redo、非破壊 EQ プレビュー、ならびに `AudioGraph` の独立 `preview_slot` を介した設定非汚染プレビュー再生が自動テストで検証されている。
- `A4`: `voxid-gui` 実機アプリケーションにおいて、`Assets` タブの `Recorded` アセットの `Edit` ボタンから波形エディタモーダルを開き、16/24/32-bit float WAV の波形全体表示、ズームとスクロール、選択範囲プレビュー再生、トリム、カット、無音自動トリム、フェード、EQ プリセットまたはバンド調整プレビュー、Undo/Redo、および新規保存とバックアップ付き上書き保存が一通り動作することを手動で確認できる。

## テスト設計

`crates/voxid/tests/adr0063_foley_audio_edit.rs` を新設し、純粋関数群とファイル保存の単体テストおよび結合テストを実装する。
テスト名は `adr0063_i1_...` から `adr0063_i6_...` および `adr0063_a1_...`、`adr0063_a2_...` の規則に従い、以下の項目を検証する。

- `adr0063_i1_trim_and_cut_preserve_bounds_and_reject_empty_result`: 100 フレームへのトリムと中抜きカット、逆転範囲の正規化、および空結果のエラー返却。
- `adr0063_i2_fade_in_and_out_keep_outer_samples_unchanged`: リニアおよびコサインフェードの端値（`0.0` と `1.0`）および対象範囲外サンプルの不変性、1 フレーム境界。
- `adr0063_i3_offline_eq_matches_realtime_processor_and_handles_bypass`: 既知の正弦波入力に対し、`ParametricEqProcessor` の直接処理と `apply_parametric_eq_offline` の出力が一致すること、およびバイパス時に元データが保たれること。
- `adr0063_i4_wav_encode_roundtrip_16_24_32f`: 16-bit PCM、24-bit PCM、32-bit IEEE float の各 WAV バイト列を `WavFileDecoder::decode_bytes` で読み込み、トリムと EQ 適用後に `encode_wav_f32_stereo` でエンコードした出力を再度 `WavFileDecoder::decode_bytes` で読み戻せること。
- `adr0063_i5_save_edited_wav_preserves_original_and_creates_unique_backup`: `SaveAsNew` での元ファイル不変と連番衝突回避、および `OverwriteWithBackup` での `.bak` または `.bak.1` バックアップ作成と原子的置換。
- `adr0063_i6_detect_non_silent_range_ignores_non_finite_and_empty`: `NaN` や `+inf` を含むフレーム列や全区間無音に対して `None` を返し、有音区間には余白付きで有効範囲を返すこと。
- `adr0063_a3_audio_graph_preview_slot_does_not_leak_to_recording_or_config`: `AudioGraph` へ `LoadPreviewClip` を送信して `monitor` 出力に音声が現れる一方、出力バス、設定ファイル、および録音タップには混入しないこと、ならびに旧クリップが `file_return_tx` へ返却されること。

`crates/voxid-gui/tests/adr0063_gui_waveform_editor.rs` を新設し、GUI 状態、Undo/Redo、およびズーム計算を検証する。

- `adr0063_i5_session_undo_redo_limit_and_non_destructive_preview`: 65 回の編集に対する上限 64 件の維持、Undo/Redo 往復一致、および保存前までディスク上の元ファイルが変更されないこと。
- `adr0063_a3_gui_foley_editor_open_zoom_select_and_eq_preset`: `VoxidApp` 上でアセットから波形エディタセッションを開き、ズーム、スクロール、選択範囲更新、`Trim` と `Cut` 操作、`FoleyEqPreset` 切替、および `confirm_discard_on_close` 動作が期待どおり遷移すること。

実機手動確認（`A4`）では、デスクトップ版 `voxid-gui` を起動して実際に数秒間のフォーリー音声を録音し、録音停止直後の導線および `Assets` タブの `Recorded` 一覧から波形エディタモーダルを開いて、全体表示、拡大縮小、スクロール、無音トリム、カット、フェード、`Voice Presence` プリセット適用、A/B バイパス聴き比べ、Undo/Redo、および `Save New` と `Overwrite (Backup)` を順に操作して期待どおりの WAV ファイルが生成されることを確認する。

## トレードオフ

デコード済みのクリップ全量を `WaveformEditorSession` のメモリ上に `Vec<StereoFrame>` として展開し、Undo スナップショットごとにフレーム配列を複製する方式は、数時間におよぶ長尺録音ファイルの編集ではメモリ消費が増大する。
しかし、フォーリー録音素材は数秒から数分程度が中心であり（48,000 Hz ステレオは毎秒約 384 KB のため、5 秒の効果音なら 64 履歴をすべて保持しても約 123 MB に収まる）、ディスク上のテンポラリファイル管理や部分キャッシュを持たずに純粋関数だけで決定論的かつ高速に編集およびテストできる利点が上回る。
将来的に長尺編集が必要になった場合は、イミュータブルなチャンク分割（ピーステーブル）へ内部表現を差し替えることで公開不変条件を保ったまま拡張できる。

また、試聴再生を既存の `OneShotAudio` 入力追加（`toggle_asset_preview`）で代用せず `AudioGraph` に専用の `preview_slot` を設ける設計は、コマンドとスロットを 1 つ増やす必要がある。
しかし、編集中の一時試聴のために `config.toml` やミキサーチャンネル構成を書き換えてしまう副作用や、録音テスト中に試聴音が録音ファイルへ混ざる問題を完全に防げるため、専用スロットを設ける方が非破壊エディタの責務として一貫している。

## 参考文献

- [ADR 0015: リアルタイム音声入出力ランタイムとファイル音源入力（ループおよびワンショット）](0015-realtime-audio-io-and-file-sources.md)
- [ADR 0019: 音声アセット一覧ブラウザとドラッグ＆ドロップによる入力追加およびループ再生統合](0019-audio-asset-browser-and-drag-to-input.md)
- [ADR 0026: 録音パイプラインと保存先ディレクトリ設定および管理 UI](0026-audio-recording-and-output-directory.md)
- [ADR 0035: 波形の列間引き描画と True Peak FIR しきい値ゲート](0035-waveform-column-decimation-and-true-peak-threshold.md)
- [ADR 0040: デバイス別・マスターパラメトリック EQ パネルとノイズ抑制・パイプライン管理](0040-device-and-master-eq-panel-and-denoiser.md)
- [ADR 0045: ノードエディタの Undo/Redo・自動整列・インラインパラメータ編集と UI 拡張](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)
- [ADR 0047: フォーリー録音ボタンの独立強調配置と Recorded カテゴリ表記の統一](0047-prominent-foley-rec-button-and-recorded-category.md)
- [ADR 0057: EQ の急峻な HPF/LPF スロープ対応および直接操作 UI の導入](0057-eq-steep-hpf-lpf-slope-and-direct-controls.md)
