# ADR 0026: 録音パイプラインと保存先ディレクトリ設定および管理 UI

Status: superseded-pending [{"part":"実装すること / 2.（サイズを録音の停止時だけ書く部分）","by":["docs/adr/0233-crash-safe-recording-wav-header.md"],"kind":"replace"},{"part":"CLI の呼び出しとヘルプ","by":["docs/adr/0233-crash-safe-recording-wav-header.md"],"kind":"supplement"}]

## 文脈

[ADR 0015](0015-realtime-audio-io-and-file-sources.md) と [ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) により、WAV ファイルの事前デコード再生と、BGM、効果音、および録音済み音声（`Recorded`）を扱うアセット一覧ブラウザが導入された。
しかし、現在の `voxid` には、モニター出力や指定チャンネルの音声をリアルタイム処理から分離してローカル WAV ファイルへ録音する機能が存在しない。

また、macOS、Windows、および Linux のデスクトップ利用者は、録音した音声をすぐに他のアプリや編集ソフトで扱えるよう、OS ごとの標準的なダウンロードフォルダを既定の保存先として期待する。
一方で、プロジェクト単位や用途ごとに保存先を切り替えたい要求もあるため、GUI の管理画面からディレクトリを指定して `config.toml` に永続化できる仕組みが求められる。

さらに、[ADR 0005](0005-audio-engine-runtime-and-control-plane.md) はオーディオスレッド内でのヒープ確保と解放およびブロッキング I/O を禁止している。
したがって本 ADR では、GUI 上部バーの録音ボタン、リアルタイム分離された SPSC 録音パイプライン、OS 別既定保存先と管理画面でのディレクトリ指定、ならびに CLI と WASM での扱いを統一的に定義する。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装と既存 ADR を調査し、以下の事実を確認した。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoxidConfig`（18 行目）は `audio`、`monitor_device`、`inputs`、`outputs`、`groups`、`sends`、`graph`、`assets`、および `howling_guard` を保持するが、録音設定を保持するフィールドを持たない。また、`ValidationError`（422 行目）にも録音保存先や録音対象を検証するバリアントが存在しない。
- [crates/voxid/Cargo.toml](../../crates/voxid/Cargo.toml) の依存関係には `dirs` クレートが含まれていない。そのため、既定ディレクトリ解決には環境変数 `HOME` の参照または依存追加のいずれかを選択する必要がある。
- [crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs) の `WavFileDecoder`（31 行目）は、非圧縮 RIFF WAVE 形式（16/24/32-bit PCM および 32-bit IEEE float）を 48,000 Hz ステレオへデコードできる。
- [crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs) の `AudioAssetCatalog::scan`（47 行目）は、`library.asset_dirs.recorded`（既定 `["recordings"]`）配下の `.wav` ファイルを `AudioAssetCategory::Recorded` として収集する。ただし、`target_family = "wasm"` ではディレクトリスキャンをスキップする。
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) の `EngineCommand`（86 行目）および `IpcRequest`（208 行目）には録音開始と停止のコマンドがなく、[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `AudioEngineStatus`（246 行目）にも録音状態や経過時間のフィールドがない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_top_bar`（1662 行目）は左側にスナップショット切替、Master Bypass、およびハウリング保護ボタンを配置しており、右側にエンジン状態ラベルと右ペイン切替ボタンを配置している。一方、録音ボタンとアプリ設定用の管理画面パネルは未実装である。
- [crates/voxid/src/profiler/alloc.rs](../../crates/voxid/src/profiler/alloc.rs) の `CountingAllocator`（32 行目）により、オーディオスレッドのヒープ確保と解放回数を自動テストで検証できる。

なお、macOS のサンドボックス環境や外部ドライブ上での長時間連続録音時のディスク書き込み遅延の実測値は、本ワークツリーでは未確認である。
実機環境での長時間録音とフォルダ選択ダイアログの動作は受けいれ条件で確かめる。

## 実装すること

本 ADR では、設定スキーマと保存先解決、リアルタイム分離録音パイプライン、GUI の録音ボタンと管理画面、および CLI と WASM 互換の 4 点を実装する。

### 1. 設定スキーマ (`RecordingConfig`) と既定保存先の解決

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoxidConfig` に `recording: RecordingConfig`（`#[serde(default)]`）を追加する。
`RecordingConfig` は、保存先ディレクトリを指定する `output_dir: Option<String>` と、録音対象を指定する `target: RecordingTarget` を持つ。

`RecordingTarget` は、物理モニター出力を録音する `MonitorOutput`（既定値）、特定の入力チャンネルを録音する `Input { id: String }`、および特定の出力バスを録音する `OutputBus { id: String }` の 3 バリアントとする。
`VoxidConfig::validate` は、`output_dir` が `Some(path)` の場合に空白のみ、NUL 文字（`\0`）、および親ディレクトリ参照（`..` コンポーネント）を含むパスを `ValidationError::InvalidRecordingOutputDir` で拒否する。
あわせて、`target` が `Input { id }` または `OutputBus { id }` の場合に、空 ID または存在しないデバイス ID を `ValidationError::DanglingRecordingTarget` で拒否する。

未指定時（`output_dir == None`）の既定保存先を返す純粋関数 `default_recording_dir` と、設定ファイル基準で実効パスを返す `resolve_recording_dir` を [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs) に実装する。
プラットフォームごとの既定保存先は以下の優先順で解決し、いずれも取得できない場合のフォールバックは相対パス `recordings` とする。

- macOS（`target_os = "macos"`）: 環境変数 `HOME` が非空であれば `$HOME/Downloads`。
- Windows（`target_os = "windows"`）: 環境変数 `USERPROFILE` が非空であれば `%USERPROFILE%\Downloads`（または Known Folder Downloads 相当）。
- Linux（`target_os = "linux"`）: 環境変数 `XDG_DOWNLOAD_DIR` が非空であればそのパス、未設定または空であれば環境変数 `HOME` から `$HOME/Downloads`。
- その他のプラットフォーム: 相対パス `recordings`。

決定論的な単体テストを可能にするため、環境変数を引数で注入できる純粋関数 `default_recording_dir_for` を内部に設ける。
`output_dir` が `Some(dir)` の場合、絶対パスはそのまま使用し、相対パスは `config.toml` の親ディレクトリを基準に結合する。

### 2. 録音ボタンとリアルタイム分離録音パイプライン

[crates/voxid/src/recording.rs](../../crates/voxid/src/recording.rs) を新設し、事前確保済みのロックフリー SPSC リングバッファ `RecordingRing` とバックグラウンドライター `RecordingWriter` を実装する。
`RecordingRing` は起動時に固定容量（既定は 48,000 Hz で 4 秒相当の `192_000` ステレオフレーム）を事前確保し、原子変数 `write_pos`、`read_pos`、および `dropped_frames` で状態を管理する。

```text
[Audio Thread (48 kHz)]                  [Background Writer Thread]
  AudioEngineRuntime::process_block         RecordingWriter loop
    |                                         |
    +--> push_frames(RecordingTap slice)      +--> pop_chunk (<= 4096 frames)
    |    (0 alloc, 0 lock, 0 file I/O)        |    write_all(f32 LE samples)
    v                                         v
  RecordingRing (SPSC, preallocated)        voxid-rec-YYYYMMDD-HHMMSS.wav
                                              (on stop: seek & patch RIFF/data sizes)
```

オーディオスレッドは `AudioEngineRuntime::process_block` の末尾で、`recording_active` が真のときだけ選択中の録音タップ（`MonitorOutput`、`Input(InputId)`、または `OutputBus(BusId)`）から 48 kHz ステレオ `f32` フレームを `RecordingRing` へ書き込む。
リングに空きがない場合、オーディオスレッドは待機せず溢れたフレームを破棄し、`dropped_frames` を加算してリアルタイム音声処理を継続する。
オーディオスレッド上ではヒープの確保と解放、ミューテックス取得、およびファイル I/O を一切行わない。

制御スレッドが録音開始指示を受けると、実効保存先ディレクトリを `create_dir_all` で作成し、`voxid-rec-YYYYMMDD-HHMMSS.wav`（同名ファイルが既に存在する場合は `-1`、`-2` の連番を付与）を開いて 44 バイトの RIFF WAVE ヘッダ（32-bit IEEE float、`format_tag = 3`、2 チャンネル、48,000 Hz）を書き込んだうえで `EngineCommand::StartRecording` を送信する。
録音停止時は `EngineCommand::StopRecording` を送信してオーディオスレッドの書き込み完了とリング内の残余フレームの排出を待ち、確定したサンプルバイト数で `RIFF` チャンクサイズと `data` チャンクサイズを先頭ヘッダへ上書きし、`sync_all` 後にファイルを閉じる。
ファイルが閉じた直後、制御スレッドおよび GUI は `Recorded` カテゴリの再スキャンを実行し、実効保存先ディレクトリにある新規ファイルをアセット一覧へ即座に表示する。

### 3. GUI 上部バーの録音ボタンと管理画面の保存先指定

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_top_bar` に録音ボタンを配置する。
録音停止中は `REC` ボタンを表示し、クリックで現在の `config.recording.target` を対象に録音を開始する。
録音中は経過時間（`recording_elapsed_ms` を `MM:SS` 形式で整形）と `Stop` ボタンを表示し、クリックで録音を停止して `Recorded` アセット一覧を再スキャンする。

あわせて、上部バーに管理画面（`Settings` パネル）を開くトグルボタンを配置する。
管理画面内の録音設定セクションには、現在の実効保存先パス表示、ディレクトリ入力欄、ネイティブフォルダ選択ダイアログを開く `Choose Folder...` ボタン、録音対象（`Monitor Output`、入力チャンネル、または出力バス）の選択、既定値へ戻す `Reset Default` ボタン、および `Save` ボタンを設ける。
`Save` 時に空文字や不正なパスが入力された場合は `VoxidConfig::validate` に従ってインラインエラーを表示し、`config.toml` への保存と設定適用を拒否する。

### 4. CLI、IPC、および WASM ターゲットでの扱い

[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) の `EngineCommand` に `StartRecording { tap: RecordingTap }` と `StopRecording` を追加し、`IpcRequest` に `StartRecording { target: Option<RecordingTarget> }`、`StopRecording`、および `SetRecordingOutputDir { output_dir: Option<String> }` を追加する。
また、[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `AudioEngineStatus` に `recording_active: bool`、`recording_elapsed_ms: u64`、`recording_dropped_frames: u64`、および `recording_output_path: Option<String>`（すべて `#[serde(default)]`）を追加する。

[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs) には `voxid record` サブコマンドを追加し、CLI から録音開始、停止、および保存先ディレクトリの参照と変更を実行できるようにする。
一方、`wasm32-unknown-unknown` ターゲット（ブラウザ試用モード）ではローカルファイルシステムへの直接書き出しができないため、`fs` 機能無効時は `EngineError::UnsupportedTarget`（または `Ipc` エラー相当の非致命エラー）を返し、GUI 上の録音ボタンにはローカル書き出し不可の案内を表示して安全に縮退する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- MP3、FLAC、Ogg Vorbis などの圧縮フォーマットでの録音エンコードは実装しない。
- ブラウザ試用モード（WASM）における `MediaRecorder` や OPFS、またはブラウザダウンロードダイアログ経由の録音書き出しは本 ADR では実装しない。
- 録音中のリアルタイム一時停止（ポーズ）機能、および録音済み WAV ファイルのトリミングやノーマライズなどの波形編集 UI は実装しない。
- 複数チャンネルの同時マルチトラック個別ファイル書き出し（パラ録音）は実装せず、1 回の録音につき 1 本のステレオ WAV ファイルを書き出す。

## 型とデータ構造

`crates/voxid/src/config.rs`、`crates/voxid/src/recording.rs`、`crates/voxid/src/engine/mod.rs`、および `crates/voxid/src/ui_state/mod.rs` に追加または拡張する型を以下に定義する。

```rust
/// 録音対象ソースの種別（config.toml 永続化用）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecordingTarget {
    #[default]
    MonitorOutput,
    Input { id: String },
    OutputBus { id: String },
}

/// `config.toml` に保存する録音設定。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    #[serde(default)]
    pub target: RecordingTarget,
}

/// `VoxidConfig` へ追加するフィールド。
pub struct VoxidConfig {
    // 既存フィールドは維持する
    #[serde(default)]
    pub recording: RecordingConfig,
}

/// `ValidationError` へ追加するバリアント。
pub enum ValidationError {
    // 既存バリアントは維持する
    InvalidRecordingOutputDir { reason: String },
    DanglingRecordingTarget { target: String },
}
```

`config.toml` における設定表現の例を以下に示す。

```toml
[recording]
output_dir = "/Users/alice/Downloads"

[recording.target]
kind = "monitor_output"
```

リアルタイム録音パイプライン、コマンド、およびステータス型を以下に示す。

```rust
/// オーディオスレッドがコピーのみで参照する解決済み録音タップ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RecordingTap {
    #[default]
    MonitorOutput,
    Input(InputId),
    OutputBus(BusId),
}

/// `EngineCommand` へ追加するバリアント。
pub enum EngineCommand {
    // 既存バリアントは維持する
    StartRecording { tap: RecordingTap },
    StopRecording,
}

/// `IpcRequest` へ追加するバリアント。
pub enum IpcRequest {
    // 既存バリアントは維持する
    StartRecording { target: Option<RecordingTarget> },
    StopRecording,
    SetRecordingOutputDir { output_dir: Option<String> },
}

/// `AudioEngineStatus` へ追加するフィールド。
pub struct AudioEngineStatus {
    // 既存フィールドは維持する
    #[serde(default)]
    pub recording_active: bool,
    #[serde(default)]
    pub recording_elapsed_ms: u64,
    #[serde(default)]
    pub recording_dropped_frames: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_output_path: Option<String>,
}
```

既定保存先解決で用いるプラットフォーム種別と環境変数注入関数のシグネチャを以下に示す。

```rust
/// 既定保存先解決で扱う対象プラットフォーム。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingPlatform {
    MacOs,
    Windows,
    Linux,
    Other,
}

/// 環境変数参照を差し替え可能な既定保存先解決関数（テスト用）。
pub fn default_recording_dir_for(
    platform: RecordingPlatform,
    home: Option<&str>,
    user_profile: Option<&str>,
    xdg_download_dir: Option<&str>,
) -> PathBuf
```

## CLI の呼び出しとヘルプ

[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs) に `voxid record` サブコマンドを追加する。
呼び出し構文と実行例は以下のとおりである。

```text
voxid record start [--target <monitor|input:<id>|bus:<id>>]
voxid record stop
voxid record dir [<PATH> | --reset]
```

`voxid record --help` の出力は以下の形式とする。

```text
Manage audio recording and output directory

Usage: voxid record <COMMAND>

Commands:
  start  Start recording to a WAV file in the configured output directory
  stop   Stop the active recording and finalize the WAV header
  dir    Show, set, or reset the recording output directory
  help   Print this message or the given subcommand(s)

Options:
  -h, --help  Print help
```

## 不変条件

- `I1`: 録音開始、録音中のブロック処理、および録音停止のどの時点においても、オーディオスレッドはヒープ確保、ヒープ解放、ロック取得、およびファイル I/O を 0 回に保つ。
- `I2`: `output_dir` が `None` のとき、`default_recording_dir` は macOS では `$HOME/Downloads`、Windows では `%USERPROFILE%\Downloads`、Linux では `$XDG_DOWNLOAD_DIR`（未設定時は `$HOME/Downloads`）を返し、いずれも取得できない場合およびその他プラットフォームでは相対パス `recordings` を返す。
- `I3`: `VoxidConfig::validate` は、空白のみの `output_dir`、NUL 文字または `..` を含む `output_dir`、および存在しないデバイスを指す `target` をすべて `Err(ValidationError::...)` として拒否する。
- `I4`: 録音停止によって閉じられた WAV ファイルは、有効な RIFF WAVE 32-bit IEEE float ヘッダを持ち、ヘッダ内の `data` チャンク長が書き込まれたステレオフレーム数 × 8 バイトと一致し、`WavFileDecoder` で再デコードできる。
- `I5`: バックグラウンドライタースレッドの停止や遅延により `RecordingRing` が満杯になっても、オーディオスレッドはブロックせずに超過フレームを破棄し、`dropped_frames` を加算して音声出力を継続する。
- `I6`: `wasm32` ターゲットまたは `fs` 機能無効構成では、録音開始要求がパニックや未定義動作を起こさず安全な非致命エラーとして扱われる。

境界の入力に対する期待動作を次の表に示す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `output_dir = None`（macOS、`HOME=/Users/alice`） | `/Users/alice/Downloads` を返す | I2 |
| `output_dir = None`（Windows、`USERPROFILE=C:\Users\alice`） | `C:\Users\alice\Downloads` を返す | I2 |
| `output_dir = None`（Linux、`XDG_DOWNLOAD_DIR=/home/alice/DL`） | `/home/alice/DL` を返す | I2 |
| `output_dir = None`（Linux、`XDG_DOWNLOAD_DIR` 未設定、`HOME=/home/alice`） | `/home/alice/Downloads` を返す | I2 |
| `output_dir = None`（各 OS で該当環境変数がすべて空または未設定） | `recordings` へフォールバックする | I2 |
| `output_dir = Some("   ")` または `Some("../out")` | `ValidationError::InvalidRecordingOutputDir` で拒否する | I3 |
| 録音対象に存在しない `Input { id: "ghost" }` | `ValidationError::DanglingRecordingTarget` で拒否する | I3 |
| 0 フレーム録音（開始直後に停止） | `data` サイズ 0 バイトの有効な WAV ファイルを生成し、`WavFileDecoder` が空クリップとして読める | I4 |
| `RecordingRing` 容量ちょうど（`192_000` フレーム）の連続書込 | `dropped_frames == 0` で全フレームを書き出す | I1, I4 |
| `RecordingRing` 容量超過（ライター停止状態で `192_001` フレーム以上書込） | オーディオスレッドはブロックせず、超過分を `dropped_frames` に計上する | I1, I5 |
| `wasm32` ターゲットでの録音開始要求 | ファイル書き出しを行わず非致命エラーまたは GUI 案内を返す | I6 |

## 受けいれ条件

- `A1`: GUI 上部バーの `REC` ボタンをクリックすると録音が開始されて経過時間表示へ切り替わり、`Stop` をクリックすると保存先ディレクトリに WAV ファイルが生成され、アセットブラウザの `Recorded` 一覧へ即座に表示される。
- `A2`: GUI の管理画面から保存先ディレクトリを変更して保存すると `config.toml` に永続化され、以降の録音はそのディレクトリへ保存される。空文字や不正パスを指定した場合はエラーメッセージを表示し、設定を変更しない。
- `A3`: `voxid::profiler::alloc::CountingAllocator` を用いた自動テストで、録音アクティブ中の `AudioEngineRuntime::process_block` がヒープ確保 0 回かつヒープ解放 0 回であることを検証する。
- `A4`: `voxid record start`、`voxid record stop`、および `voxid record dir` が稼働中エンジンおよび停止中設定に対して仕様どおりに動作し、`voxid status` が録音状態と経過時間を返す。

## テスト設計

テストは [ADR 0005](0005-audio-engine-runtime-and-control-plane.md) および本リポジトリの規約に従い、`crates/voxid/tests/adr0026_recording.rs` に以下の名前で実装する。

- `adr0026_i1_realtime_audio_thread_zero_alloc_during_recording`: `CountingAllocator` をグローバルアロケータとして有効化し、録音開始前、録音中の連続 `process_block`、および録音停止の各段階でオーディオスレッドの確保回数と解放回数が 0 であることを検証する。
- `adr0026_i2_default_recording_dir_resolves_per_platform`: `default_recording_dir_for` に環境変数を注入し、macOS（`$HOME/Downloads`）、Windows（`%USERPROFILE%\Downloads`）、Linux（`$XDG_DOWNLOAD_DIR` 優先と `$HOME/Downloads` フォールバック）、および環境変数未設定時の `recordings` フォールバックが返ることを検証する。
- `adr0026_i3_invalid_output_dir_and_target_rejected`: 空白文字、NUL 文字、`..` を含むパス、および存在しないデバイス ID に対して `VoxidConfig::validate` が失敗することを検証する。
- `adr0026_i4_wav_roundtrip_and_zero_frame_recording`: 合成サイン波ブロックおよび 0 フレーム録音のそれぞれで、録音停止後のファイルを `WavFileDecoder` でデコードし、サンプル値とフレーム数が一致することを検証する。
- `adr0026_i5_ring_overrun_drops_frames_without_blocking`: ライタースレッドを起動しない状態で `RecordingRing` 容量を超えるフレームを `process_block` から供給し、ブロックせずに `dropped_frames > 0` となることを検証する。
- `adr0026_i6_wasm_or_no_fs_returns_non_fatal_error`: `fs` 機能無効条件での録音開始呼び出しがパニックせずエラーを返すことを検証する。
- `adr0026_a1_a2_recording_config_persistence_and_catalog_refresh`: 保存先ディレクトリの更新と `config.toml` 永続化、録音停止後のファイル生成、および `AudioAssetCatalog` の `Recorded` 一覧への即時反映を検証する。
- `adr0026_a4_cli_record_commands_and_status`: `voxid record dir`、`start`、`stop`、および `AudioEngineStatus` の JSON シリアライズ互換性を検証する。

手作業での確認手順（GUI 実機確認）として、`voxid-gui` を起動して管理画面で保存先ディレクトリを切り替え、上部バーの `REC` と `Stop` で録音した音声が `Recorded` タブへ表示されて再生できること、ならびにブラウザ試用モードで録音ボタンが安全に無効化案内を出すことを確認する。

## トレードオフ

32-bit IEEE float WAV（`format_tag = 3`）を既定録音形式に選んだ理由は、エンジン内部の `f32` サンプルを量子化やクリッピングなしにそのまま書き出せるためである。
16-bit PCM WAV と比べるとファイルサイズが 2 倍になるが、既存の `WavFileDecoder` が 32-bit IEEE float をすでにサポートしており、変換負荷も不要であるためこの方式を採る。

既定保存先を macOS で `$HOME/Downloads`、Windows で `%USERPROFILE%\Downloads`、Linux で `$XDG_DOWNLOAD_DIR` または `$HOME/Downloads` とした理由は、各 OS の標準的なダウンロードフォルダへ保存して録音直後にファイルマネージャーから取り出しやすくするためである。
プロジェクト相対ディレクトリ `recordings` とは異なる場所になるため、録音停止時の `Recorded` アセット一覧再スキャンでは、`asset_dirs.recorded` に加えて現在の実効保存先ディレクトリもスキャン対象に含めることで整合性を保つ。

## 参考文献

- [ADR 0005: オーディオエンジンランタイムと制御プレーンの設計](0005-audio-engine-runtime-and-control-plane.md)
- [ADR 0015: リアルタイム音声入出力ランタイムとファイル音源入力（ループおよびワンショット）](0015-realtime-audio-io-and-file-sources.md)
- [ADR 0019: 音声アセット一覧ブラウザとドラッグ＆ドロップによる入力追加およびループ再生統合](0019-audio-asset-browser-and-drag-to-input.md)
