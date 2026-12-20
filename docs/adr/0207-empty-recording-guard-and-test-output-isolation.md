# ADR 0207: 0 フレーム録音 WAV の UI 非露出と明示エラー化、および統合テストの `~/Downloads` 汚染防止

Status: proposed

## 文脈

現在、`cargo test -p voxid-gui` を実行するたびに、統合テストが利用者の実 `~/Downloads` ディレクトリへ 44 バイトの空 WAV ファイルを生成して残す問題が発生している。
具体的には、[crates/voxid-gui/tests/adr0156_ipc_and_config_sync.rs](../../crates/voxid-gui/tests/adr0156_ipc_and_config_sync.rs#L223-L253) のテスト `adr0156_a5_i5_bridge_and_runtime_config_stay_synchronized` が保存先に `None`（プラットフォーム既定値）を指定して録音を開始直後に停止しており、テスト終了時の `fs::remove_dir_all(&dir)` で削除されない空の `voxid-rec-*.wav` が実 `~/Downloads` に残留する。

加えて、実運用でも録音開始直後に停止して音声フレームが 0 件のまま終了した場合（以下「0 フレーム録音」、生成ファイルを「0 フレーム WAV」と呼ぶ）に、空の WAV が直近録音として UI へ露出する問題がある。
[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L994-L1004) の `AudioEngineRuntime::stop_recording` は書き込まれたフレーム数 `summary.frames_written` を検査せず `self.recording_output_path` を更新するため、トップバーに `Edit Latest` ボタン（`rec-edit-latest`）が表示され、アセット登録処理も空 WAV を登録対象として扱う。
さらに、利用者がその 0 フレーム WAV を波形エディタで開くと、`SymphoniaAudioDecoder` が `failed to probe audio format: end of stream` という原因不明の生エラーを返す。

そのため本 ADR では、次の 3 点を定める。
第 1 に、統合テスト `adr0156_a5_i5_bridge_and_runtime_config_stay_synchronized` の録音出力先を一時ディレクトリ配下へ隔離し、実 `~/Downloads` への書き出しを防止する。
第 2 に、[ADR 0026](0026-audio-recording-and-output-directory.md) の 0 フレーム WAV 正常クローズ契約を維持したまま、`stop_recording` 完了時の `recording_output_path` 非更新と GUI 側の自動登録スキップにより 0 フレーム録音を UI に露出させない。
第 3 に、0 フレーム WAV を波形エディタまたは `SymphoniaAudioDecoder` で開いた場合に、`end of stream` の生エラーではなく音声データが 0 フレームである旨の明示的なエラー文言を返す。

## 調査した事項

`main`（`4049a76`）のソースコード、テスト、および関連 ADR を照合し、以下の事実を確認した。

### 1. 統合テストによる `~/Downloads` 汚染の経路

[crates/voxid-gui/tests/adr0156_ipc_and_config_sync.rs](../../crates/voxid-gui/tests/adr0156_ipc_and_config_sync.rs#L223-L231) は、`bridge.save_recording_settings(None, RecordingTarget::OutputBus { id: "stream".to_string() })` を呼び出し、`recording.output_dir` を `None` に設定している。
[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L935-L947) の `resolve_recording_dir` は `output_dir` が `None` の場合に `default_recording_dir`（[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L920-L930)）を呼び出し、macOS では `$HOME/Downloads`（[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L891-L894)）を返す。

続いて同テストは [crates/voxid-gui/tests/adr0156_ipc_and_config_sync.rs](../../crates/voxid-gui/tests/adr0156_ipc_and_config_sync.rs#L247-L253) で `bridge.start_recording()` の直後に `bridge.stop_recording()` を呼び出している。
この間、オーディオコールバックが 1 回も走る前に停止コマンドが到達するため `RecordingWriter`（[crates/voxid/src/recording.rs](../../crates/voxid/src/recording.rs#L323-L447)）は `frames_written == 0` の 44 バイト WAV ファイルを実 `$HOME/Downloads` に作成して終了し、`fs::remove_dir_all(&dir)` は一時ディレクトリ `dir` のみを削除して `$HOME/Downloads` 上のファイルを残す。
他の録音テスト（`adr0026_recording.rs`、`adr0026_gui_recording.rs`、`adr0070_gui_recorded_asset_sync.rs`、`adr0074_recording_target_filter.rs`、`adr0090_off_device_mutes_only.rs`）はいずれもテスト用一時ディレクトリ配下を `output_dir` に指定しており、`adr0156_a5_i5` のみが `None` で `start_recording()` を呼んでいた。

### 2. 0 フレーム録音の `recording_output_path` 更新と UI 露出の経路

[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L974-L976) の `start_recording` は、録音開始時に `self.recording_output_path = Some(path_str.clone())` を設定する（録音中ステータスの確認を検証する [crates/voxid-gui/tests/adr0026_gui_recording.rs](../../crates/voxid-gui/tests/adr0026_gui_recording.rs#L47-L49) がこの挙動に依存する）。
一方、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L994-L1004) の `stop_recording` は `let (consumer, summary) = writer.stop()?;` の後、`summary.frames_written == 0` か否かを判定せず `self.recording_output_path = Some(summary.path.display().to_string());` を無条件に代入している。
そのため、録音開始前に `recording_output_path` が `None` だった場合でも直前録音が別ファイルだった場合でも、録音停止後の `AudioEngineStatus.recording_output_path`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L361)）が 0 フレーム WAV のパスを指す状態になる。

その結果、GUI の 2 箇所で 0 フレーム WAV が露出する。
第 1 に、[crates/voxid-gui/src/app/views/top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L485-L487) および [608-619](../../crates/voxid-gui/src/app/views/top_bar.rs#L608-L619) が `!is_browser_demo && !status.recording_active` かつ `status.recording_output_path.is_some()` の条件で `Edit Latest` ボタン（`rec-edit-latest`）を描画する。
第 2 に、[crates/voxid-gui/src/app/channels.rs](../../crates/voxid-gui/src/app/channels.rs#L1790-L1798) の `handle_recording_stopped` が `recording_output_path` を検証せず `self.asset_catalog.upsert_recorded_path(&path)` と `self.push_pending_recorded_path(path)` を実行し、空 WAV を即座に `Recorded` 一覧へ自動登録する。

なお、[crates/voxid/tests/adr0026_recording.rs](../../crates/voxid/tests/adr0026_recording.rs#L297-L312) の `adr0026_i4_wav_roundtrip_and_zero_frame_recording` は、`start_recording` 直後の `stop_recording` で `zero_summary.frames_written == 0` となる 44 バイト WAV ファイルが正常に閉じられ、`WavFileDecoder::decode_stereo_48khz` が `frames.len() == 0` として読めることを検証している。
したがって、`RecordingWriter::stop` 自体は 0 フレームでもエラーにせず 44 バイト WAV を正常クローズする既存の契約を維持する必要がある。

### 3. 0 フレーム WAV デコード時のエラー挙動

[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs#L226-L253) の `SymphoniaAudioDecoder::decode_bytes` は、先頭で `bytes.is_empty()` のみを確認し、非空バイト列はそのまま `symphonia::default::get_probe().format(...)` へ渡している。
44 バイトの 0 フレーム WAV（`RIFF` + `WAVE` + `fmt ` + サイズ 0 の `data` チャンク）を渡すと、`symphonia` のプローブが `UnexpectedEof` を返し、`EngineError::InvalidConfig("failed to probe audio format: end of stream")` に変換される。
また、[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs#L343-L356) のデコードループ後でも `raw_stereo.is_empty()` を検査していない。

GUI 側の [crates/voxid-gui/src/bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L818-L843) は `decode_audio_file_for_editor` と `decode_audio_bytes_for_editor` の双方で `SymphoniaAudioDecoder` を呼び出す。
これを呼ぶ [crates/voxid-gui/src/foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L619-L649) の `open_foley_editor_for_path` は、`Err(err)` を `self.recording_status_notice = Some(format!("波形エディタを開けません: {err}"))` として表示するため、利用者には `波形エディタを開けません: invalid engine configuration: failed to probe audio format: end of stream` が表示される。

### 4. 既存テストおよび関連 ADR との整合確認

[crates/voxid/tests/adr0019_asset_catalog.rs](../../crates/voxid/tests/adr0019_asset_catalog.rs#L44-L48) および [crates/voxid/tests/adr0070_recorded_asset_registration.rs](../../crates/voxid/tests/adr0070_recorded_asset_registration.rs#L36-L38) は 4 バイトのダミーデータ `b"RIFF"` を `.wav` ファイルとして書き出して `AudioAssetCatalog::scan` と `upsert_recorded_path` を検証しており、[ADR 0126](0126-major-audio-format-support.md) の `I4` は `AudioAssetCatalog::scan` が拡張子とディレクトリ以外をスキップしないことを定めている。

一方で、[crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs](../../crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs#L150-L318) の `adr0070_i4`、`adr0070_i5_a2`、`adr0070_i6_a3` および [crates/voxid-gui/tests/adr0026_gui_recording.rs](../../crates/voxid-gui/tests/adr0026_gui_recording.rs#L34-L64) の `adr0026_gui_a1` は、テスト用ランタイムの開始と停止の間に音声フレームの書き込み完了を明示的には待機していない。
0 フレーム録音の `recording_output_path` 非更新を導入すると、これらのテストがオーディオコールバックの到達前に停止して `frames_written == 0` になった場合に競合失敗する可能性があるため、1 ブロック以上の録音フレーム到達を待つ必要があるかを実装時に確認する対象となる。

## 実装すること

### 1. 統合テスト `adr0156_ipc_and_config_sync.rs` の録音出力先隔離

[crates/voxid-gui/tests/adr0156_ipc_and_config_sync.rs](../../crates/voxid-gui/tests/adr0156_ipc_and_config_sync.rs#L223-L253) の `adr0156_a5_i5_bridge_and_runtime_config_stay_synchronized` において、`save_recording_settings` に渡す `output_dir` を `None` から一時ディレクトリ配下の `Some(rec_dir.display().to_string())`（`rec_dir = dir.join("rec")`）へ変更する。
あわせて、`bridge.start_recording()` の戻り値 `started.recording_output_path` が `rec_dir` 配下（`Path::new(&path).starts_with(&rec_dir)`）であり、かつプラットフォームの `default_recording_dir()`（実 `~/Downloads` 等）配下に新規ファイルを作成しないことをアサートする。
`dir` はテスト末尾の `fs::remove_dir_all(&dir)` で確実に後片付けする。

### 2. 0 フレーム録音の `recording_output_path` 非更新と `channels.rs` 非登録

[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L202) の `AudioEngineRuntime` に、録音開始前の直近有効パスを退避するプライベートフィールド `prev_recording_output_path: Option<String>`（初期値 `None`）を追加する。
`AudioEngineRuntime::start_recording`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L974-L976)）では `send_command(EngineCommand::StartRecording { tap })` が成功した後に `self.prev_recording_output_path = self.recording_output_path.replace(path_str.clone());` を実行し、録音中のステータス照会には従来どおり進行中のパスを返す（`adr0026_gui_a1` との互換維持）。

次に、`AudioEngineRuntime::stop_recording`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L994-L1004)）では `writer.stop()?` が返した `summary.frames_written` を検査する。
`summary.frames_written == 0` のときは `self.recording_output_path` を新しい 0 フレーム WAV へ更新せず、`self.recording_output_path = self.prev_recording_output_path.take();` により録音開始前の状態（初回なら `None`、既存の有効録音があればそのパス）へ戻す。
`summary.frames_written > 0` のときに限り、`self.prev_recording_output_path = None;` と `self.recording_output_path = Some(summary.path.display().to_string());` で更新する。
いずれの場合も `RecordingWriter::stop` による 44 バイト WAV ファイルの正常クローズと `Ok(summary)` の返却は維持し、[ADR 0026](0026-audio-recording-and-output-directory.md) の `I4` を壊さない。

GUI 側の [crates/voxid-gui/src/app/channels.rs](../../crates/voxid-gui/src/app/channels.rs#L1790-L1812) `handle_recording_stopped` でも防御的な二重チェックを行う。
`self.state.audio_status.recording_output_path` が `Some(path_str)` の場合、`#[cfg(not(target_family = "wasm"))]` 下で後述の `is_zero_frame_wav_file` を呼び出し、そのファイルが 0 フレーム WAV（有効な RIFF WAVE ヘッダを備え `data` チャンク内の完全フレーム数が 0）と判定されたときは、`upsert_recorded_path` および `push_pending_recorded_path` を実行せず、`self.state.audio_status.recording_output_path` も開始前の値または `None` へ戻して `I4` と [top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L485-L487) の `rec-edit-latest` 非表示要件を満たす。
これにより、0 フレーム録音完了直後の `rec-edit-latest` ボタン露出と `channels.rs` による空 WAV の自動アセット登録の双方を確実に抑止する。

### 3. 0 フレーム WAV オープン時の明示エラー文言

[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs) に、RIFF WAVE バイト列（またはファイル）が「`fmt ` チャンクとサイズ 0（または 1 フレーム未満）の `data` チャンクを備える 0 フレーム WAV」かを判定する公開関数 `is_zero_frame_wav_bytes(bytes: &[u8]) -> bool` および `is_zero_frame_wav_file(path: &Path) -> bool`（`#[cfg(feature = "fs")]`）を追加する。
判定対象は有効な `RIFF` / `WAVE` コンテナかつ `fmt ` チャンクが解析でき、`data` チャンクのバイト長が `frame_bytes`（`channels * (bits_per_sample / 8)`）未満（典型的には 0 バイト）のものに限定し、4 バイトのテスト用スタブ `b"RIFF"` や破損ヘッダには `false` を返す。

[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs#L226-L357) の `SymphoniaAudioDecoder::decode_bytes` は、次の 2 箇所で 0 フレームを検出し、`symphonia` の生エラー `failed to probe audio format: end of stream` ではなく `EngineError::InvalidConfig("audio file contains 0 frames of audio data".to_string())` を返す。

1. プローブ呼び出し前: `format_hint` が `None` または `Some(AudioFormat::Wav)` であり、かつ `is_zero_frame_wav_bytes(bytes)` が `true` のとき即座に返す。
2. デコードループ完了後: `raw_stereo.is_empty()` のときに返す（他コンテナや 0 パケットのストリームも包含）。

一方、`WavFileDecoder::decode_bytes`（[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs#L125-L177)）は [ADR 0026](0026-audio-recording-and-output-directory.md) の `I4` 互換のため変更せず、0 フレーム WAV に対して引き続き `Ok(DecodedAudioClip { frames: [] })` を返す。

さらに、GUI 側の [crates/voxid-gui/src/foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L619-L649) `open_foley_editor_for_path` では、次のとおり明示的なエラー通知を行う。
`bridge.decode_audio_file_for_editor(path)` が `Ok(clip)` かつ `clip.frames.is_empty()` を返した場合、または `Err(err)` のメッセージが 0 フレームを示す（`"0 frames"` を含む）場合、および `#[cfg(not(target_family = "wasm"))]` 下で `is_zero_frame_wav_file(path)` が `true` を返した場合は、`WaveformEditorSession` を開かずに `self.recording_status_notice = Some("波形エディタを開けません: 音声データが 0 フレームの空 WAV ファイルです".to_string())` を設定して戻る。
その他のデコードエラーは従来どおり `Some(format!("波形エディタを開けません: {err}"))` を設定する。

### 4. `ADR 0201` 増築防止チェックおよび既存 ADR の `superseded` 確認

[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節の増築防止チェック項目に対する確認結果は次のとおりである。

- **(1) 追加要素の `UiTier`**: 新規 UI 要素は追加しない。既存の `recording_status_notice`（`UiTier::Primary` の非対話テキスト領域、[top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L640-L642)）へエラー文言を表示するのみであり、`rec-edit-latest` は 0 フレーム録音時に非表示側へ制御する。
- **(2) 対象リージョンの常時表示上限**: `TopBar`（[ADR 0204](0204-restore-top-bar-controls-from-more-menu.md) 改定後の上限 `11`、条件付きボーナス込み最大 `14`）ほか全 8 リージョンへの対話要素追加は **0 件** である。
- **(3) 収容先または削減対象**: 新規ボタンや設定項目を増設せず、既存の `recording_status_notice` を再利用する。

既存 ADR に対する `superseded` / `superseded-pending` の要否を確認した結果は次のとおりであり、既存のいずれの ADR にも `superseded` 記録は不要である。

| 対象 ADR | 現ステータス | 判断と理由 |
| --- | --- | --- |
| [ADR 0026](0026-audio-recording-and-output-directory.md) | `accepted-pending` | `I4`（0 フレーム WAV の正常クローズと `WavFileDecoder` による再読込）を維持し、本 ADR が定める `recording_output_path` 非更新は `ADR 0026` のいずれの不変条件とも矛盾しない |
| [ADR 0063](0063-foley-waveform-editor-trim-and-eq.md) | `accepted` | `rec-edit-latest` 表示条件（`recording_output_path` 取得時）を維持し、空バッファをエディタで開かない点も `encode_wav_f32_stereo` 等の空データ拒否方針と整合する |
| [ADR 0070](0070-register-recorded-audio-into-assets.md) | `accepted` | `I3` は「`recording_output_path` が有効な `.wav` ファイルを指す場合」を前提としており、`I2`（`upsert_recorded_path` 単体契約）も変更しない（実装時に `adr0070_i4` / `i5_a2` / `i6_a3` が 0 フレーム競合しないことを確かめる） |
| [ADR 0126](0126-major-audio-format-support.md) | `accepted` | `I2`（不正入力や空入力でパニックせず `Err` 返却）および `I4`（`AudioAssetCatalog::scan` の拡張子判定）と両立する |
| [ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md) | `accepted` | ADR 本文は `save_recording_settings(None, ...)` を要求しておらず、テスト実装（`adr0156_ipc_and_config_sync.rs:225`）のディレクトリ指定のみを修正するため `superseded` 不要 |
| [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) / [ADR 0204](0204-restore-top-bar-controls-from-more-menu.md) | `superseded-pending` / `accepted-pending` | UI 追加 0 件のため上限や構成に変更なし |

## 実装しないこと

- `RecordingWriter::stop`（[crates/voxid/src/recording.rs](../../crates/voxid/src/recording.rs#L358-L448)）における 0 フレーム録音時のエラー返却や生成済み 44 バイト WAV ファイルの自動削除（[ADR 0026](0026-audio-recording-and-output-directory.md) `I4` 維持のため）。
- `WavFileDecoder::decode_bytes`（[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs#L125-L177)）の 0 フレーム WAV 許容仕様の変更。
- `AudioAssetCatalog::scan` / `scan_from_config_dir` / `upsert_recorded_path`（[crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs#L87-L190)）におけるファイル内容パースの追加（[ADR 0126](0126-major-audio-format-support.md) `I4` および `b"RIFF"` スタブテスト互換維持のため）。
- `AudioEngineStatus` の IPC バイナリレイアウト（[crates/voxid/src/engine/ipc_wire.rs](../../crates/voxid/src/engine/ipc_wire.rs#L369-L454)）への新規フィールド追加。
- 0 フレーム競合回避のための待機補強を除き、既存録音テストの検証仕様や設定ファイルは変更しない。

## 型とデータ構造

[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L190-L208) の `AudioEngineRuntime` にプライベート退避フィールドを追加し、[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs) に 0 フレーム WAV 判定の公開純粋関数を追加する（既存の公開設定スキーマ、IPC ワイヤ形式、および `AudioEngineStatus` の型定義は変更しない）。

```rust
// crates/voxid/src/engine/runtime.rs
pub struct AudioEngineRuntime {
    // 既存フィールドは維持する
    recording_output_path: Option<String>,
    /// 録音開始前に保持していた直近の有効録音パス（0 フレーム停止時の復元用、ADR 0207）。
    prev_recording_output_path: Option<String>,
    // ...
}

// crates/voxid/src/file_source.rs
/// 有効な RIFF WAVE コンテナおよび `fmt ` チャンクを持ち、`data` チャンクに
/// 1 フレーム分のサンプルも含まれない場合に `true` を返す（ADR 0207）。
/// 破損ヘッダや非 WAV バイト列に対しては `false` を返す。
#[must_use]
pub fn is_zero_frame_wav_bytes(bytes: &[u8]) -> bool;

/// 指定パスのファイルを読み込み、`is_zero_frame_wav_bytes` で 0 フレーム WAV か判定する。
/// 読み取り失敗時は `false` を返す（ADR 0207）。
#[cfg(feature = "fs")]
#[must_use]
pub fn is_zero_frame_wav_file(path: &Path) -> bool;
```

## 不変条件

- `I1`: `adr0156_a5_i5_bridge_and_runtime_config_stay_synchronized` の実行中、録音設定と録音ファイル出力先は常にテスト固有の一時ディレクトリ配下に閉じ、プラットフォームの `default_recording_dir()`（実 `$HOME/Downloads` 等）へファイルを生成しない。
- `I2`: `AudioEngineRuntime::stop_recording` が `summary.frames_written == 0` で完了したとき、終了後の `AudioEngineRuntime::status().recording_output_path` は当該 0 フレーム WAV のパスへ更新されず（開始前の値が `None` なら `None`、既存の有効録音パス `P` なら `P` を維持）、`summary.frames_written > 0` で完了したときのみ `Some(summary.path)` へ更新される。
- `I3`: [ADR 0026](0026-audio-recording-and-output-directory.md) `I4` に基づき、0 フレーム録音の停止時でも `RecordingWriter::stop` はエラーを返さず `data` サイズ 0 バイトの 44 バイト RIFF WAVE ファイルを正常クローズし、`WavFileDecoder` で `frames.len() == 0` として再デコードできる。
- `I4`: `VoxidApp::handle_recording_stopped` に渡された `recording_output_path` が `None` または 0 フレーム WAV ファイル（`is_zero_frame_wav_file(path) == true`）である場合、そのパスを `self.asset_catalog` へ自動登録せず、`pending_recorded_paths` へも積まず、0 フレーム録音直後の状態ではトップバーの `rec-edit-latest`（`Edit Latest`）も描画しない。
- `I5`: `SymphoniaAudioDecoder::decode_bytes`（および `decode_stereo_48khz`）に `data` サイズ 0 バイト（または 1 フレーム未満）の 0 フレーム WAV または 0 フレームの音声ストリームを入力した場合、パニックせず、`"end of stream"` を含まず `"0 frames"` を含む明示的な `Err(EngineError::InvalidConfig(...))` を返し、`VoxidApp::open_foley_editor_for_path` は `WaveformEditorSession` を開かずに `recording_status_notice` へ 0 フレームである旨の日本語メッセージを設定する。

境界の入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `adr0156_a5_i5` で `rec_dir = dir.join("rec")` を保存先にして録音開始と即時停止を実行 | 録音ファイルが `rec_dir` 配下に生成され、`default_recording_dir()` 配下に新規ファイルが存在しない | `I1` |
| 初回録音（`recording_output_path == None`）で 0 フレーム録音を開始し即時停止 | 44 バイト WAV は正常クローズされ `WavFileDecoder` で 0 フレームとして読める一方、`status().recording_output_path == None` となり `rec-edit-latest` が非表示かつ空 WAV が自動登録されない | `I2, I3, I4` |
| 有効な録音 `valid.wav`（`frames_written > 0`）完了後に 2 回目で 0 フレーム録音を実行し停止 | 2 回目の停止後、`status().recording_output_path` は `Some(".../valid.wav")` のまま維持され、2 回目の空 WAV へ差し替わらない | `I2, I3` |
| `frames_written >= 1`（例: 256 フレーム）の録音を開始し停止 | `status().recording_output_path` が新規 WAV パスへ更新され、`handle_recording_stopped` で `Recorded` カタログへ即座に登録される | `I2, I4` |
| 44 バイト 0 フレーム WAV（`data` サイズ 0 バイト）を `SymphoniaAudioDecoder::decode_bytes` と `open_foley_editor_for_path` へ渡す | デコーダは `"0 frames"` を含み `"end of stream"` を含まない `Err` を返し、GUI は `foley_editor == None` のまま `recording_status_notice` に 0 フレームエラーを表示する | `I5` |
| 1 フレーム（8 バイト）の有効 32-bit float ステレオ WAV を `SymphoniaAudioDecoder::decode_bytes` へ渡す | 境界の最小有音クリップとして `Ok`（`frames.len() == 1`）を返す | `I5` |
| 4 バイトのテスト用スタブ `b"RIFF"` または破損ヘッダを `is_zero_frame_wav_bytes` および `SymphoniaAudioDecoder` へ渡す | `is_zero_frame_wav_bytes` は `false` を返し、`AudioAssetCatalog` の既存テスト互換を維持する（デコーダはパニックせず `Err` を返す） | `I3, I5` |

## 受けいれ条件

- `A1`: `cargo test -p voxid-gui --test adr0156_ipc_and_config_sync` 実行後に実 `~/Downloads`（`default_recording_dir()`）へ新規ファイルが作成されず、テスト内で `rec_dir` 隔離アサーションが通過する。
- `A2`: `crates/voxid` および `crates/voxid-gui` の自動テストで、初回 0 フレーム録音後の `recording_output_path == None`、既存有効録音後の 0 フレーム録音における直前パス維持、44 バイト WAV の `WavFileDecoder` 互換維持、ならびに GUI での `rec-edit-latest` 非表示および `handle_recording_stopped` での空 WAV 非登録が検証される。
- `A3`: 44 バイトの 0 フレーム WAV を `SymphoniaAudioDecoder` および `VoxidApp::open_foley_editor_for_path` で開いたときに、`"end of stream"` ではなく 0 フレームである旨の明示的エラーが返り、1 フレーム WAV は正常にデコードおよび編集開始できることが自動テストで検証される。
- `A4`: `cargo test -p voxid` および `cargo test -p voxid-gui`（既存の [adr0026_recording.rs](../../crates/voxid/tests/adr0026_recording.rs)、[adr0026_gui_recording.rs](../../crates/voxid-gui/tests/adr0026_gui_recording.rs)、[adr0070_gui_recorded_asset_sync.rs](../../crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs)、[adr0126_major_audio_formats.rs](../../crates/voxid/tests/adr0126_major_audio_formats.rs) を含む）がスキップなし（`#[ignore]` なし）で全件パスする。

## テスト設計

テスト名は本リポジトリの規約に従い、`adr0207_i<番号>_...` および `adr0207_a<番号>_...` の形式で実装する。

- `crates/voxid/tests/adr0207_empty_recording_guard.rs`（新規結合テスト）:
  - `adr0207_i2_i3_a2_zero_frame_stop_preserves_recording_output_path_and_wav_close`: 初回 0 フレーム録音停止で `status().recording_output_path == None` かつ 44 バイト WAV が `WavFileDecoder` で読めること（`I2`, `I3`）、続く有音（256 フレーム）録音で `recording_output_path` が更新されること（`I2`）、さらに直後の 0 フレーム録音停止で直前の有効パスが保持されること（`I2`, `A2`）を検証する。
  - `adr0207_i5_a3_symphonia_rejects_zero_frame_wav_with_explicit_error`: `write_wav_header_bytes(0)` の 44 バイト WAV を `SymphoniaAudioDecoder::decode_bytes` および `decode_stereo_48khz` へ渡し、`Err` メッセージが `"0 frames"` を含み `"end of stream"` を含まないこと、1 フレーム有効 WAV は `Ok` で `frames.len() == 1` になること、および 4 バイトの `b"RIFF"` に対して `is_zero_frame_wav_bytes` が `false` を返すことを検証する（`I5`, `A3`）。
- `crates/voxid-gui/tests/adr0156_ipc_and_config_sync.rs`（既存テスト更新および隔離検証、`I1`, `A1`）:
  - `adr0156_a5_i5_bridge_and_runtime_config_stay_synchronized` の `save_recording_settings` に `Some(rec_dir.display().to_string())`（`rec_dir = dir.join("rec")`）を指定し、`start_recording()` のパスが `rec_dir` 配下であり `default_recording_dir()` 配下へ出力されないことを検証する。
  - `adr0207_i1_a1_adr0156_test_config_isolates_recording_output_from_downloads`: `adr0156_a5_i5` の録音経路が一時ディレクトリ配下のみへ出力し、実 `default_recording_dir()` 配下にファイルが増えないことを独立して検証する。
- `crates/voxid-gui/tests/adr0207_gui_empty_recording_guard.rs`（新規 GUI 結合テスト）:
  - `adr0207_i2_i4_a2_zero_frame_stop_hides_edit_latest_and_skips_catalog_registration`: `#[gpui::test]` 上で `recording_output_path == None` かつ `frames_written == 0` の停止状態と、0 フレーム WAV パスを直接与えた `handle_recording_stopped` の双方を検証し、`asset_catalog.entries` へ空 WAV が自動登録されないことおよびトップバーに `rec-edit-latest` が描画されないことを確かめる（`I2`, `I4`, `A2`）。
  - `adr0207_i5_a3_open_foley_editor_on_zero_frame_wav_shows_explicit_notice`: 44 バイトの 0 フレーム WAV を `open_foley_editor_for_path` で開いたとき、`foley_editor.is_none()` のまま `recording_status_notice` に `"0 フレーム"` を含み `"end of stream"` を含まないエラー文言が設定されることを検証する（`I5`, `A3`）。
- 既存テストの競合確認（`A4`）:
  - 実装時に `cargo test -p voxid` および `cargo test -p voxid-gui` を実行し、特に [adr0026_gui_recording.rs](../../crates/voxid-gui/tests/adr0026_gui_recording.rs)（`adr0026_gui_a1`）と [adr0070_gui_recorded_asset_sync.rs](../../crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs)（`adr0070_i4`, `i5_a2`, `i6_a3`）が 0 フレーム競合を起こす場合は、テスト内で少なくとも 1 ブロックの音声フレームが録音されるまで短時間待機してから停止する形へ補強して決定論的にする。

## トレードオフ

`AudioEngineRuntime::stop_recording` で 0 フレーム時に生成済みの 44 バイト WAV ファイルを自動削除せず残す方針には、ディスク上に空ファイルが 1 本残る欠点がある。
しかし、[ADR 0026](0026-audio-recording-and-output-directory.md) の `I4`（`adr0026_i4_wav_roundtrip_and_zero_frame_recording`）が「0 フレーム録音でも有効な 44 バイト WAV を閉じて `WavFileDecoder` で読めること」を明示的に不変条件としており、かつバックグラウンドディスク走査（`AudioAssetCatalog::scan`）でファイル内容パースを行わない方針（[ADR 0126](0126-major-audio-format-support.md) `I4`）を保つ利点が大きい。
代わりに `recording_output_path` の非更新と `channels.rs` での自動登録スキップにより UI 露出を止め、万一空 WAV を開いた場合も `SymphoniaAudioDecoder` と `foley_editor.rs` が明確な 0 フレームエラーを返す二段防御とすることで、既存仕様を壊さず利用者体験の不具合を解消できる。

また、`AudioEngineRuntime` に `prev_recording_output_path` を持たせる代わりに `start_recording` で `recording_output_path` を更新しない選択肢も考えられる。
しかし、[crates/voxid-gui/tests/adr0026_gui_recording.rs](../../crates/voxid-gui/tests/adr0026_gui_recording.rs#L48) が録音開始直後の `started.recording_output_path.is_some()` を検証しているため、録音中のみ進行中パスを保持し、0 フレーム停止時に限り開始前の値へ戻す設計の方が既存テストおよび進行中パス参照との互換性が高い。

## 参考文献

- [ADR 0026: 録音パイプラインと保存先ディレクトリ設定および管理 UI](0026-audio-recording-and-output-directory.md)
- [ADR 0063: フォーリー録音済み音声の波形エディタとトリムおよびオフライン EQ 書き出し](0063-foley-waveform-editor-trim-and-eq.md)
- [ADR 0070: REC 録音音声の自動アセット登録と Recorded 一覧への即時反映](0070-register-recorded-audio-into-assets.md)
- [ADR 0126: 主要オーディオフォーマット（FLAC、MP3、Ogg Vorbis、AAC/M4A）のデコード、波形編集、および書き出し対応](0126-major-audio-format-support.md)
- [ADR 0156: CompiledNode のクリックレスランプとバイパス統一、BinauralPanner 状態リセット、および Bridge/IPC 状態同期の修正](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [ADR 0204: トップバーの汎用 More メニュー廃止と各コントロールの元配置への復帰](0204-restore-top-bar-controls-from-more-menu.md)
