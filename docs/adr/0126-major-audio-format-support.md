# ADR 0126: 主要オーディオフォーマット（FLAC、MP3、Ogg Vorbis、AAC/M4A）のデコード、波形編集、および書き出し対応

Status: accepted

## 文脈

現行の voxid は、BGM、SE、フォーリー波形編集、アセットブラウザ、および外部ファイルドロップのすべてにおいて非圧縮 RIFF WAVE（`.wav`）のみを扱っている。
そのため、利用者が配布されている FLAC、MP3、Ogg Vorbis、または AAC/M4A の音源をそのまま取り込んで再生、波形表示、編集、および書き出しに使うことができず、事前の外部変換を強いられている。

[ロードマップ](../roadmap.md#v100-rc2) の `v1.0.0-rc.2` には「主要なオーディオフォーマットへの対応」が計画されている。
本 ADR では、リアルタイムオーディオスレッドのゼロアロケーション制約と `wasm32` / WASI / macOS / Windows / Linux のマルチプラットフォーム互換性を保ったまま、WAV に加えて FLAC、MP3、Ogg Vorbis、および AAC/M4A のデコード、再生、波形編集、アセット取り込み、およびエクスポートに対応する設計を定める。

## 調査した事項

`adr-proposals`（コミット `80d19ca`）の関連コードを調査し、以下の事実を確認した。

### 1. デコードと再生経路

- **デコーダトレイトと実装**: [crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs#L22-L114) に `DecodedAudioClip`（`sample_rate_hz: u32`、`frames: Arc<[StereoFrame]>`）、`AudioFileDecoder` トレイト、および `WavFileDecoder` が定義されている。
- **リサンプリング**: [crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs#L230-L255) の `resample_stereo_linear` が入力サンプルレートから `SAMPLE_RATE_HZ`（48 kHz）へ線形補間で変換している。
- **エンジン読み込み**: [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L432-L485) の `load_file_sources` が制御スレッドで `AudioFileDecoder::decode_stereo_48khz` を呼び、`EngineCommand::LoadFileClip` と `EngineCommand::BgmLoadClip` でオーディオスレッドへ `Arc<[StereoFrame]>` を渡している。
- **CLI と GUI からの呼び出し**: [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L160) および [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4271) が `WavFileDecoder` を直接渡している。

### 2. アセットブラウザと外部ファイルドロップ

- **アセットスキャン**: [crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs#L55-L78) の `AudioAssetEntry::from_recorded_path` および [crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs#L335-L373) の `scan_wav_dir` は、拡張子が `.wav`（大文字小文字無視）のファイルのみを列挙している。
- **外部ファイルドロップ**: [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs#L584-L669) の `import_external_assets` は拡張子が `.wav` 以外のファイルを `AssetImportSkipReason::UnsupportedExtension` としてスキップしている。
- **ドロップ時の事前検証**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2780-L2783) および [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2844-L2847) は `cfg(all(unix, not(target_family = "wasm")))` の下でのみ `WavFileDecoder` を呼んで検証しており、Windows ではこの検証がスキップされている。

### 3. 波形編集と書き出し、および依存クレート

- **波形編集と書き出し**: [crates/voxid/src/engine/audio_edit.rs](../../crates/voxid/src/engine/audio_edit.rs#L347-L385) の `encode_wav_f32_stereo` が 32-bit IEEE float WAV のみを生成し、[crates/voxid-gui/src/foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L433-L440) の `encode_export_wav` と [crates/voxid-gui/src/foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L552-L580) の `save_foley_editor` がそれをファイルへ保存している。
- **OS 制限**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4487-L4579) の `decode_audio_file_for_editor` と `save_edited_foley_wav` は `cfg(all(unix, not(target_family = "wasm")))` でゲートされており、Windows ネイティブビルドでも「ブラウザ試用モードでは利用できません」というエラーを返す状態になっている。
- **依存クレート**: [Cargo.toml](../../Cargo.toml) および [crates/voxid/Cargo.toml](../../crates/voxid/Cargo.toml) には、`hound` や `symphonia` などの外部オーディオコーデッククレートはまだ含まれていない。

## 実装すること

### 1. 対応フォーマットと拡張子

デコード、再生、波形表示、波形編集、アセットスキャン、および外部ファイルドロップで扱う主要フォーマットとして、WAV、FLAC、MP3、Ogg Vorbis、および AAC/M4A を正式対応とする。
これに伴い、[ADR 0015](0015-realtime-audio-io-and-file-sources.md)、[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md)、[ADR 0020](0020-external-file-drop-copy-to-assets.md)、および [ADR 0063](0063-foley-waveform-editor.md) における `.wav` のみを受け入れる拡張子制限を更新し、対応拡張子の一覧を `SUPPORTED_AUDIO_EXTENSIONS`（`wav`、`flac`、`mp3`、`ogg`、`m4a`、`aac`）として一元管理する。

アセットブラウザの空状態テキストと手動登録プレースホルダ（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6217-L6384)）も `.wav` 固定の文言から対応フォーマット全般を示す表現へ改める。
一方、リアルタイム録音出力（[ADR 0026](0026-audio-recording-and-output-directory.md)）の録音形式は引き続き 32-bit IEEE float WAV を維持し、`from_recorded_path` の録音一覧スキャンは `.wav` を対象とする。

### 2. Pure-Rust デコードとリアルタイムスレッドのゼロアロケーション

デコード基盤には `symphonia` を `default-features = false` で導入し、pure-Rust のデマルチプレクサとコーデック機能（`wav`、`flac`、`mp3`、`ogg`、`vorbis`、`aac`、`isomp4`、`pcm`）を明示的に有効化する。
C/FFI 依存を持たない構成とすることで、`wasm32-unknown-unknown`、WASI（`wasm32-wasip1`）、macOS、Windows、および Linux の全ターゲットで同一のデコード経路を利用できるようにする。

デコード処理と 48 kHz ステレオへのリサンプリングは、必ず制御スレッドまたはバックグラウンドスレッドなどの非リアルタイムスレッドで実行する。
デコード結果は `DecodedAudioClip`（`Arc<[StereoFrame]>`）として構築し、`EngineCommand::LoadFileClip`、`EngineCommand::BgmLoadClip`、および `EngineCommand::LoadPreviewClip` 経由でオーディオスレッドへ所有権を受け渡す。
そのため、リアルタイムオーディオスレッド上ではヒープ確保、ファイル I/O、およびコーデックのデコード処理を一切行わない。

ファイルパスからのデコードに加えて、ブラウザのファイルピッカーやドロップから渡されるインメモリバイト列をデコードするため、`AudioFileDecoder` トレイトに拡張子ヒント付きバイト列デコード `decode_bytes(&self, bytes: &[u8], format_hint: Option<AudioFormat>) -> Result<DecodedAudioClip, EngineError>` を追加する。
従来の `WavFileDecoder` は軽量な互換ラッパとして残しつつ、エンジン、CLI、および GUI の既定デコーダは全フォーマット対応の `SymphoniaAudioDecoder` へ切り替える。

### 3. 波形編集、マルチフォーマット書き出し、およびフォールバック

波形編集とエクスポートでは `AudioExportFormat`（`Wav`、`Flac`、`OggVorbis`、`Mp3`、`M4a`）を定義し、編集済みバッファの書き出し形式を選択できるようにする。
WAV は既存の `encode_wav_f32_stereo`（32-bit IEEE float）、FLAC は pure-Rust エンコーダ（`flacenc` など外部 C ライブラリ不要な実装）を用いることで、全ターゲット（`wasm32` / WASI を含む）で決定論的なロスレス書き出しを保証する。

Ogg Vorbis、MP3、および M4A の書き出しは、pure-Rust エンコーダが利用可能な形式または対象 OS のネイティブエンコーダ（例として macOS の `AudioConverter`、Windows の Media Foundation）が有効なターゲットで対応し、非対応ターゲット（例として `wasm32` 上で OS エンコーダが存在しない形式）では `AudioExportError::UnsupportedExportFormat` を返す。
GUI のフォーリーエディタでは、選択された形式が現在のターゲットで利用できない場合に明示的なエラー通知を表示し、WAV または FLAC へのフォールバック保存を案内して編集内容を失わないようにする。

`save_edited_foley_audio`（旧 `save_edited_foley_wav`）の `SaveAsNew` は選択フォーマットの拡張子で `<stem>-edited.<ext>` を生成し、`OverwriteWithBackup` は元の拡張子と一致する場合のみ上書きとバックアップを行い、別フォーマットへの書き出し時は `SaveAsNew` 相当として別ファイルへ保存する。

### 4. クロスプラットフォーム互換性（`wasm32`、WASI、macOS、Windows、Linux）

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) に残っている `cfg(all(unix, not(target_family = "wasm")))` を、ファイルシステムアクセスを要する箇所について `cfg(not(target_family = "wasm"))` へ改め、Windows ネイティブビルドでもデスクトップ GUI からのデコード、波形編集、および保存が動作するようにする。
`wasm32` ターゲットではファイルシステム I/O を行わず、インメモリの `decode_bytes` と `encode_bytes` を通じてブラウザ試用モードでも WAV と FLAC のデコード、波形表示、および書き出しを行えるようにする。

## 実装しないこと

- リアルタイムオーディオスレッド上でのストリーミングデコード（全クリップを事前に非リアルタイムスレッドで `DecodedAudioClip` へ展開する設計を維持する）。
- FFmpeg や GStreamer などの外部実行バイナリや動的リンク C ライブラリへの依存。
- 録音機能（[ADR 0026](0026-audio-recording-and-output-directory.md)）の録音中リアルタイム圧縮書き出し（録音中は引き続きロックフリーの 32-bit float WAV 書き出しを使う）。
- タグおよびメタデータ（ID3v2、Vorbis Comment、cover art）の編集および書き戻し。

## 型とデータ構造

[crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs) および [crates/voxid/src/engine/audio_edit.rs](../../crates/voxid/src/engine/audio_edit.rs) に以下の型とトレイトを追加または拡張する。

```rust
/// 対応するオーディオコンテナおよびコーデック形式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioFormat {
    Wav,
    Flac,
    Mp3,
    OggVorbis,
    M4a,
}

impl AudioFormat {
    /// ファイル拡張子（大文字小文字無視）からフォーマットを判定する。
    pub fn from_extension(ext: &str) -> Option<Self>;
    /// 正規拡張子（`"wav"`, `"flac"`, `"mp3"`, `"ogg"`, `"m4a"`）を返す。
    pub const fn extension(self) -> &'static str;
}

/// 非リアルタイムスレッドで動作するオーディオデコーダ。
pub trait AudioFileDecoder: Send + Sync {
    fn decode_stereo_48khz(&self, path: &Path) -> Result<DecodedAudioClip, EngineError>;
    fn decode_bytes(
        &self,
        bytes: &[u8],
        format_hint: Option<AudioFormat>,
    ) -> Result<DecodedAudioClip, EngineError>;
}

/// 書き出し先のオーディオフォーマット。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AudioExportFormat {
    #[default]
    WavF32,
    Flac,
    OggVorbis,
    Mp3,
    M4a,
}

/// ターゲット環境で書き出し可能なフォーマットの判定とエラー。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioExportError {
    UnsupportedExportFormat {
        format: AudioExportFormat,
        target: &'static str,
    },
    EncodingFailed(String),
    BufferTooLarge { bytes: usize },
}
```

## 不変条件

- `I1`: すべての対応拡張子（`wav`、`flac`、`mp3`、`ogg`、`m4a`、`aac`）の有効なオーディオデータに対し、デコーダは `sample_rate_hz == 48_000` かつ有限値（`is_finite()`）のみを含む `Arc<[StereoFrame]>` を返し、デコード完了後にオーディオスレッドでのヒープ確保を必要としない。
- `I2`: 破損ヘッダ、空バイト列、未対応コーデック、または非オーディオファイルを入力したとき、デコーダはパニックせず `Err(EngineError::...)` を返す。
- `I3`: ロスレス書き出し（`AudioExportFormat::WavF32` および `AudioExportFormat::Flac`）でエンコードしたバイト列を同一デコーダで再デコードしたとき、出力フレーム数と各サンプル値が量子化誤差（WAV f32 は誤差 `0.0`、FLAC 16/24-bit PCM は量子化ステップ以下）の範囲内で一致する。
- `I4`: `import_external_assets` および `AudioAssetCatalog::scan` は `SUPPORTED_AUDIO_EXTENSIONS` に含まれる全拡張子（大文字小文字不問）を取り込み対象とし、それ以外の拡張子（`.txt`、`.png` 等）およびディレクトリのみをスキップする。
- `I5`: 現在のターゲットで非対応の `AudioExportFormat` が指定された場合、`encode_export_audio` はパニックや無言の別形式書き出しを行わず `Err(AudioExportError::UnsupportedExportFormat { .. })` を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空バイト列（`&[]`）のデコード | パニックせず `Err` を返す | `I2` |
| 有効な 44.1 kHz モノラル FLAC / MP3 / Ogg / M4A | 48 kHz ステレオ `DecodedAudioClip` へ変換される | `I1` |
| 1 フレーム以上の有限 `f32` ステレオバッファを `WavF32` / `Flac` へ書き出し後に再デコード | フレーム数が一致し、サンプル誤差が許容範囲内 | `I3` |
| `.wav`, `.FLAC`, `.mp3`, `.ogg`, `.m4a`, `.txt` を含む外部ファイルドロップ | `.txt` のみ `UnsupportedExtension` でスキップされ、他は取り込まれる | `I4` |
| 非対応ターゲットでの `OggVorbis` / `Mp3` / `M4a` 書き出し要求 | `Err(AudioExportError::UnsupportedExportFormat)` を返す | `I5` |

## 受けいれ条件

- `A1`: BGM（`LoopAudio`）、SE（`OneShotAudio` および `SeButton`）、フォーリー波形エディタ、アセットスキャン、および外部ファイルドロップにおいて、WAV に加えて FLAC、MP3、Ogg Vorbis、AAC/M4A ファイルをデコードして再生、波形表示、および編集できる。
- `A2`: フォーリー波形エディタおよびエクスポート API から、少なくとも WAV（32-bit float）と FLAC（pure-Rust）を全ターゲットで書き出しでき、利用可能なプラットフォームでは Ogg Vorbis / MP3 / M4A も書き出せる。非対応形式では明確なエラーメッセージと代替形式の案内を返す。
- `A3`: `wasm32` / WASI / macOS / Windows / Linux のすべてでビルドが通り、デコードおよび書き出しのラウンドトリップテストを含む全テストがスキップなし（`#[ignore]` ゼロ）で通過する。
- `A4`: 既存の [ADR 0020](0020-external-file-drop-copy-to-assets.md) テスト（`adr0020_i4_a2_import_skips_directories_and_non_wav_files` 等）は本 ADR の `I4` に合わせて更新し、非オーディオ拡張子（`.txt` 等）のスキップを検証する形に付け替える。

## テスト設計

単体テストおよび結合テストは `crates/voxid/tests/adr0126_major_audio_formats.rs` に配置し、外部フィクスチャファイルに依存しない決定論的なメモリ生成テストデータ（および最小有効ヘッダとフレームデータ）を用いて全プラットフォームでスキップなしに実行する。

- `adr0126_i1_a1_decodes_major_formats_to_48khz_stereo`: WAV、FLAC、MP3、Ogg Vorbis、M4A(AAC) の各バイト列をデコードし、`sample_rate_hz == 48_000` かつ全サンプルが有限値であることを検証する。
- `adr0126_i2_corrupt_or_empty_input_returns_err`: 空入力、不正マジックバイト、切り詰められたフレームでパニックせず `Err` を返すことを検証する。
- `adr0126_i3_a2_roundtrip_wav_and_flac_deterministic`: 正弦波バッファを `WavF32` および `Flac` へエンコード後に再デコードし、フレーム数と量子化誤差境界の一致を検証する。
- `adr0126_i4_a1_import_and_catalog_accept_all_supported_extensions`: `.wav`、`.flac`、`.mp3`、`.ogg`、`.m4a`、`.aac` が取り込みおよびスキャンされ、`.txt` がスキップされることを検証する。
- `adr0126_i5_a2_unsupported_export_format_reports_explicit_error`: 非対応フォーマット指定時に `AudioExportError::UnsupportedExportFormat` が返ることを検証する。
- `adr0126_a3_wasm_and_native_compile_and_no_ignored_tests`: `cargo test` および `cargo check --target wasm32-unknown-unknown` / `wasm32-wasip1`（CI マトリクス）でスキップなしに通過することを確認する。

## トレードオフ

- **Pure-Rust デコード（`symphonia`）の採用 vs OS ネイティブデコーダ / C バインディング**: `symphonia` の pure-Rust 機能のみを有効化することで `wasm32` / WASI を含む全ターゲットで同一挙動とビルド容易性を得られる。一方、AAC の一部プロファイル（HE-AACv2 等）や DRM 保護付き M4A は対象外となるため、未対応プロファイル時は明示的なデコードエラーを返す。
- **事前全展開（`Arc<[StereoFrame]>`） vs ストリーミングデコード**: リアルタイムスレッドのロックフリーおよびゼロアロケーションを保証するため、ファイル読み込み時に非リアルタイムスレッドで全フレームを展開する。長時間の BGM ではメモリ消費が増えるが、現行エンジン設計（[ADR 0015](0015-realtime-audio-io-and-file-sources.md)）と完全に整合する。

## 参考文献

- [Symphonia: Pure Rust Audio Decoding](https://github.com/pdeljanov/Symphonia)
- [ADR 0015: リアルタイムオーディオ I/O とファイル音源](0015-realtime-audio-io-and-file-sources.md)
- [ADR 0019: オーディオアセットブラウザと入力へのドラッグ＆ドロップ](0019-audio-asset-browser-and-drag-to-input.md)
- [ADR 0020: 外部ファイルドロップによるアセット取り込み](0020-external-file-drop-copy-to-assets.md)
- [ADR 0063: フォーリー波形エディタ](0063-foley-waveform-editor.md)
