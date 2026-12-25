# ADR 0015: リアルタイム音声入出力ランタイムとファイル音源入力（ループおよびワンショット）

Status: superseded-pending {"changes":[{"part":"実装すること / 2.（LoopAudio と OneShotAudio の入力の種別）、3. と 4. のファイルスロットと TriggerOneShot / SetLoopPlaying、CLI の devices add --kind loop_audio / one_shot_audio と devices trigger / stop / play、I4〜I6、A2","by":["docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md"],"kind":"replace"},{"part":"デーモンが音声ファイルを展開すること","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 で、デッキの曲の展開をプレーヤーのプロセスへ移す。"}]}

## 文脈

[ADR 0002](0002-virtual-audio-device-backend.md)、[ADR 0005](0005-audio-engine-runtime-and-control-plane.md)、[ADR 0009](0009-gui-engine-and-metering-integration.md)、および [ADR 0013](0013-physical-device-app-and-system-audio-capture.md) により、仮想デバイスバックエンド、6 段階の音声グラフ `AudioGraph`、共有メモリ `ShmArena`、SPSC キャプチャブリッジ `CaptureBridgePool`、および入力ソース種別 `InputSourceKind` が定義された。

しかし、現在の `voxid run` および `voxid-gui` には、OS の実オーディオハードウェアや仮想ドライバに対してリアルタイム音声スレッドを起動し、`AudioEngineRuntime::process_block` を周期駆動する入出力ドライバ層が欠けている。
そのため、物理マイクやアプリケーション音声を実際に拾って処理し、物理スピーカーや OBS Studio などの仮想出力先へ音を鳴らす実機経路が未接続のままである。

さらに、配信やフォーリー収録の現場では、外部デバイスや他アプリケーションの音声に加えて、BGM のように常時ループ再生する音源と、効果音のように操作をトリガーとして先頭から 1 回だけ再生する音源を入力チャンネルとして扱いたい要求がある。

したがって本 ADR では、実オーディオ入出力を駆動する `AudioIoDriver` のランタイム構造と、事前デコード済み PCM をゼロアロケーションで再生するループ音源およびワンショット音源の仕様を定める。

## 調査した事項

現在のワークツリー内のコードと既存 ADR を調査し、以下の事実を確認した。

- [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs) の `run_daemon`（91 行目）は `AudioEngineRuntime::new_in_process` を初期化するが、IPC ソケットと設定ファイルの変更監視をポーリングするループのみを実行しており、OS の音声コールバックから `AudioEngineRuntime::process_block` を周期実行する仕組みを持たない。
- [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs) には `CaptureProducer`（45 行目）と `CaptureBridgePool`（136 行目）が実装されており、生産者側での 48,000 Hz 線形リサンプリングと非有限値サニタイズを経て `OwnedSharedRing` 経由でエンジンへ音声を供給できる。ただし、実際の CoreAudio IOProc や PipeWire ストリームを `CaptureProducer` へ接続する OS ドライバ層はまだ存在しない。
- [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) には `ShmArena`（147 行目）および 64 スロット分の `ShmSlotRegion`（48 行目）が定義されており、[crates/voxid-hal-driver/src/lib.rs](../../crates/voxid-hal-driver/src/lib.rs) が `ShmArena::open_existing`（59 行目）で共有メモリへ接続する構造が整っている。一方で、`voxid` 本体側のプロセスが `ShmArena` の各スロットへ入出力フレームを定期的に読み書きするスレッドはまだ存在しない。
- [crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs) の `PipeWireBackend`（25 行目）は `MemoryAudioBackend` 上のスタブ実装（6 行目）であり、実 PipeWire デーモンとの `pw_stream` 入出力は未接続である。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `InputSourceKind`（82 行目）は `Virtual`、`PhysicalDevice`、`Application`、`SystemAudio` の 4 種別のみを定義しており、音声ファイルのループ再生やワンショット再生を表す種別を持たない。
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) の `EngineCommand`（83 行目）および `IpcRequest`（186 行目）には、ファイル音源のトリガー再生や停止を指示するバリアントが存在しない。

プラットフォームの音声 I/O およびファイルデコード方式について、以下の仕様を確認した。

macOS では、CoreAudio の HAL API（`AudioDeviceCreateIOProcID` と `AudioDeviceStart`）により物理入力デバイスおよび物理出力デバイスのリアルタイムコールバックへ接続でき、`CATapDescription` と `AudioHardwareCreateProcessTap` により特定プロセスまたはシステム全体の音声を集約デバイス経由で読み出せる`[1]` `[2]`。
Linux では、PipeWire の `pw_stream`（`PW_DIRECTION_INPUT` および `PW_DIRECTION_OUTPUT`）により物理ノード、仮想ノード、およびアプリ出力ストリームへ接続し、`process` コールバック内で音声バッファを交換できる`[3]`。

なお、実機における複数 USB オーディオ機器混在時のクロックドリフトによる xrun 発生頻度、最小安定バッファ長、および長時間連続稼働時の遅延特性は本ワークツリーでは未確認である。
これらは実機検証の受けいれ条件で確かめる。

## 実装すること

本 ADR では、実オーディオ入出力ランタイムとファイル音源入力を実現するために次の 5 点を実装する。

### 1. 実オーディオ I/O ランタイム (`AudioIoDriver`) とクロック駆動

OS ごとの音声入出力ライフサイクルを `AudioEngineRuntime` から分離するため、`crates/voxid/src/io.rs` に `AudioIoDriver` トレイトおよび共通の入出力ブリッジ構造を定義する。
`AudioIoDriver` は `voxid run` および組み込みモードの `voxid-gui` 起動時に制御スレッドから開始され、リアルタイム音声グラフのブロック処理を周期駆動する。

リアルタイム音声処理のマスタークロックは、選択された物理モニター出力デバイス（`monitor_device`）の音声出力コールバックとする。
モニター出力が未設定または仮想専用構成のときはシステム既定出力デバイスのコールバックを使用し、それすら存在しないヘッドレス環境やテスト環境では 128 フレーム（48 kHz で約 2.667 ms）周期の駆動ループまたは手動ブロック駆動を用いる。

入力側の取り込みは、ソース種別ごとに次の経路で 48 kHz ステレオ `f32` フレームへ揃えて `AudioEngineRuntime::process_block` へ渡す。

| 入力ソース種別 | macOS 実装経路 | Linux (PipeWire) 実装経路 | エンジンへの受け渡し |
| --- | --- | --- | --- |
| `Virtual` | `ShmArena` 入力スロット読み出し | 仮想 `Audio/Sink` の `pw_stream` 読み出し | オーディオスレッドが非ブロッキング読み出し |
| `PhysicalDevice` | `AudioDeviceCreateIOProcID` 入力コールバック | 物理 `Audio/Source` への `pw_stream` 接続 | `CaptureProducer` 経由で SPSC リングへ書込 |
| `Application` | `AudioHardwareCreateProcessTap` 集約デバイス | `Stream/Output/Audio` への `pw_stream` 接続 | `CaptureProducer` 経由で SPSC リングへ書込 |
| `SystemAudio` | グローバル `CATapDescription` タップ | 既定シンクのモニターポート接続 | `CaptureProducer` 経由で SPSC リングへ書込 |
| `LoopAudio` / `OneShotAudio` | 制御スレッドで事前デコード | 制御スレッドで事前デコード | 事前確保済み `DecodedAudioClip` から直接読出 |

出力側の書き出しは、マスターコールバック内で `AudioEngineRuntime::process_block` を実行した直後に、各出力先へ非ブロッキングで反映する。
`OutputTargetKind::Virtual` の出力バスは `ShmArena` の出力スロット（macOS）または PipeWire 仮想 `Audio/Source` ノードの SPSC リング（Linux）へ書き込む。
`OutputTargetKind::PhysicalDevice` の出力バスは各出力デバイス専用の SPSC リングへ書き込み、モニター出力（`monitor`）はマスター出力コールバックの再生バッファへ直接書き込んで物理スピーカー等から発音する。

異種サンプルレートとチャンネル数の差異は、SPSC リングバッファの前段（生産者側または出力消費側）にあるスタック領域で吸収する。
モノラル（1 チャンネル）入力は左右同一値へ複製し、3 チャンネル以上の入力は先頭 2 チャンネルを採用し、44.1 kHz や 96 kHz などのサンプルレートは線形リサンプリングで 48,000 Hz へ変換する。
リングバッファのアンダーラン（データ不足）発生時は不足フレームを無音（`0.0_f32`）で補完して `xrun_count` を増加させ、物理デバイスの抜線や対象アプリの終了を検知した際は該当スロットのみを `DeviceLifecycleState::Faulted` へ遷移させてエンジン全体の稼働を継続する。

### 2. ループ音源（BGM）とワンショット音源（効果音）のソース種別

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `InputSourceKind` に、BGM 用の `LoopAudio`（TOML 表記 `"loop_audio"`）と効果音用の `OneShotAudio`（TOML 表記 `"one_shot_audio"`）を追加する。
あわせて、`InputDevice` にオプショナルフィールド `audio_file: Option<AudioFileSourceConfig>`（`#[serde(default, skip_serializing_if = "Option::is_none")]`）を追加し、ファイルパス `path` と自動再生フラグ `auto_play` を `config.toml` にプレーンテキストで保存する。

設定検証 `VoxidConfig::validate` は、`source_kind` が `LoopAudio` または `OneShotAudio` の入力について、`audio_file` が存在し、かつ `path` が空白のみでないことを検査する。
要件を満たさない場合は `ValidationError::EmptyAudioFilePath` を返し、不正な設定の適用と保存を防ぐ。
従来の `config.toml` との後方互換性は `#[serde(default)]` により維持する。

### 3. 事前デコードとゼロアロケーション再生状態機械

音声ファイルの読み込みおよびデコード処理は非リアルタイムの制御スレッドでのみ実行し、`crates/voxid/src/file_source.rs` に `AudioFileDecoder` トレイトと標準 WAV デコーダ `WavFileDecoder` を実装する。
`WavFileDecoder` は非圧縮 RIFF WAVE 形式（16 bit 整数、24 bit 整数、32 bit 整数、および 32 bit 浮動小数点 PCM）を読み込み、モノラルからステレオへの複製および 48,000 Hz へのリサンプリングを制御スレッド上で完了させて、不変スライス `Arc<[StereoFrame]>` を保持する `DecodedAudioClip` を生成する。

デコードされた `DecodedAudioClip` は、`EngineCommand::LoadFileClip` によりロックフリーの SPSC コマンドキュー経由でオーディオスレッドへ渡される。
オーディオスレッドは起動時に事前確保された固定数の `FilePlaybackSlot` 上で再生カーソル `cursor` と状態（`Playing` または `Stopped`）のみを更新し、ブロック処理中にヒープの確保と解放、ファイル I/O、およびロック取得を一切行わない。

- `LoopAudio` は、`Playing` 状態のあいだ `cursor` を進め、クリップ末尾に達した際はブロックの途中であっても先頭（`cursor = 0`）へシームレスに折り返して連続読み出しを行う。`Stopped` 状態のときは無音（`0.0_f32`）を出力する。
- `OneShotAudio` は、`TriggerOneShot` コマンドを受け取ると即座に `cursor = 0` かつ `Playing` へ遷移して先頭から再生し、クリップ末尾へ到達したブロックで自動的に `Stopped` へ戻って残余フレームを無音で埋める。再生中に再度 `TriggerOneShot` を受け取った場合は、`cursor = 0` へ巻き戻して先頭から再生し直す。

ファイルの差し替えや入力削除によって不要になった古い `DecodedAudioClip` は、オーディオスレッド上でドロップせず、既存の `GraphReturnQueue` と同様のロックフリー返却リング（`FileClipReturnQueue`）経由で制御スレッドへ返却して解放する。
指定されたファイルが存在しない場合や形式が不正な場合、制御スレッドはエラーを報告して該当入力を `DeviceLifecycleState::Faulted`（無音出力）として扱い、他のチャンネルやエンジンの稼働を妨げない。

### 4. `EngineCommand`、IPC、CLI、および GUI の拡張

ファイル音源を動的に操作できるよう、`EngineCommand` と `IpcRequest` に再生制御コマンドを追加する。
具体的には、`EngineCommand` に `LoadFileClip`、`TriggerOneShot`、`StopFileSource`、および `SetLoopPlaying` を追加し、`IpcRequest` に `InputTrigger`、`InputStop`、および `InputLoopPlay` を追加する。

`crates/voxid-cli` では、`voxid devices add` が `--kind loop_audio` と `--kind one_shot_audio` および `--file <PATH>`（任意で `--auto-play`）を受け付けるよう拡張し、新たに `voxid devices trigger`、`voxid devices stop`、および `voxid devices play` サブコマンドを追加する。

`crates/voxid-gui` では、サイドバーの `+ Input` ピッカーに「Loop Audio (BGM)」と「One-Shot Audio (SFX)」のカテゴリを追加する。
さらに、チャンネルストリップ、インスペクタ、およびノードエディタの該当入力ノードに、`OneShotAudio` 用のトリガーボタン（`Trigger`）と `LoopAudio` 用の再生停止トグル（`Play` / `Stop`）を配置し、`GuiEngineBridge` 経由で稼働中エンジンへコマンドを送れるようにする。

### 5. テスト分離（合成 I/O ドライバとモックデコーダ）

CI および単体テストでは実 OS のオーディオハードウェアや PipeWire デーモンを開かず、合成入力フレームの注入と出力フレームの回収を行う `MemoryIoDriver` と、メモリ上のバイト列またはモックデータを返す `AudioFileDecoder` 実装を用いる。
これにより、実機環境に依存しない決定論的なテストとして、フォーマット正規化、アンダーラン無音補完、障害縮退、ループ折り返し、ワンショット再トリガー、およびゼロアロケーションを検証する。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- Windows の WASAPI や ASIO を用いた実オーディオ入出力ドライバは実装しない。
- MP3、AAC、FLAC、Ogg Vorbis などの圧縮音声フォーマット向けデコーダの内蔵は本 ADR では実装せず、`AudioFileDecoder` トレイトによる将来拡張の余地のみを残す。
- オーディオファイルのタイムストレッチ、ピッチシフト、およびループ開始終了マーカーを編集する波形エディタ UI は実装しない。
- 再生中のオーディオファイルに対する録音や上書き保存機能は実装しない。

## 型とデータ構造

`crates/voxid/src/config.rs`、`crates/voxid/src/io.rs`、`crates/voxid/src/file_source.rs`、および `crates/voxid/src/engine/mod.rs` に追加または拡張する型を以下に定義する。

```rust
/// 入力チャンネルの音声ソース種別（ADR 0013 を拡張）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSourceKind {
    #[default]
    Virtual,
    PhysicalDevice,
    Application,
    SystemAudio,
    LoopAudio,
    OneShotAudio,
}

/// ループ音源およびワンショット音源のファイル設定。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AudioFileSourceConfig {
    pub path: String,
    #[serde(default)]
    pub auto_play: bool,
}

/// 既存の InputDevice へ追加するフィールド。
pub struct InputDevice {
    // 既存フィールドは維持する
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_file: Option<AudioFileSourceConfig>,
}
```

`config.toml` におけるループ音源（BGM）およびワンショット音源（効果音）のプレーンテキスト表現の例を以下に示す。

```toml
[[inputs]]
id = "bgm-main"
name = "Stream BGM"
enabled = true
source_kind = "loop_audio"
gain_db = -12.0
pan = 0.0
mute = false
solo = "off"
phase_invert = false
delay_ms = 0.0
bypass = false

[inputs.audio_file]
path = "assets/bgm_loop.wav"
auto_play = true

[[inputs]]
id = "sfx-chime"
name = "Alert Chime"
enabled = true
source_kind = "one_shot_audio"
gain_db = -3.0
pan = 0.0
mute = false
solo = "off"
phase_invert = false
delay_ms = 0.0
bypass = false

[inputs.audio_file]
path = "assets/chime.wav"
auto_play = false
```

ファイル音源の事前デコードとリアルタイム再生状態、および `AudioIoDriver` の型を次に定義する。

```rust
/// 制御スレッドで 48 kHz ステレオ PCM へ事前デコード済みの不変音声クリップ。
#[derive(Debug, Clone)]
pub struct DecodedAudioClip {
    pub sample_rate_hz: u32,
    pub frames: Arc<[StereoFrame]>,
}

/// 非リアルタイム制御スレッドで音声ファイルをデコードするトレイト。
pub trait AudioFileDecoder: Send + Sync {
    fn decode_stereo_48khz(&self, path: &Path) -> Result<DecodedAudioClip, EngineError>;
}

/// オーディオスレッドが保持するファイル音源 1 スロット分の再生状態。
#[derive(Debug, Clone)]
pub struct FilePlaybackSlot {
    pub mode: FilePlaybackMode,
    pub playing: bool,
    pub cursor: usize,
    pub clip: Option<DecodedAudioClip>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePlaybackMode {
    Loop,
    OneShot,
}

/// オーディオ I/O ドライバの起動状態および統計情報。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoDriverStats {
    pub callbacks_processed: u64,
    pub input_xruns: u64,
    pub output_xruns: u64,
    pub faulted_slots: u32,
}

/// OS 実オーディオ入出力（またはテスト用合成 I/O）を駆動する制御プレーントレイト。
pub trait AudioIoDriver: Send {
    fn start(&mut self, graph: AudioGraph) -> Result<(), EngineError>;
    fn stop(&mut self) -> Result<Option<AudioGraph>, EngineError>;
    fn stats(&self) -> IoDriverStats;
}
```

`EngineCommand` および `IpcRequest` に追加するバリアントを次に定義する。

```rust
pub enum EngineCommand {
    // 既存バリアントは維持する
    #[serde(skip)]
    LoadFileClip { id: InputId, mode: FilePlaybackMode, clip: DecodedAudioClip, auto_play: bool },
    TriggerOneShot { id: InputId },
    StopFileSource { id: InputId },
    SetLoopPlaying { id: InputId, playing: bool },
}

pub enum IpcRequest {
    // 既存バリアントは維持する
    InputTrigger { id: String },
    InputStop { id: String },
    InputLoopPlay { id: String, playing: bool },
}
```

`AudioEngineRuntime` は制御プレーン側のハンドルとリアルタイム処理部（`AudioGraph`）へ分離可能とし、`AudioIoDriver::start` が `AudioGraph` の所有権を受け取ってオーディオスレッドへ移動させることで、コールバック内の排他ロックを構造的に排除する。
また、`CatalogCapabilities::supports_input_kind` は、`LoopAudio` と `OneShotAudio` が OS キャプチャ権限に依存しないため常に `true` を返す。

## CLI の呼び出しとヘルプ

本 ADR で追加および拡張する CLI の呼び出し構文と実行例は次のとおりである。

```text
voxid devices add --kind <virtual|physical|application|system_audio|loop_audio|one_shot_audio> --id <ID> --name <NAME> [--file <PATH>] [--auto-play]
voxid devices trigger --id <ID>
voxid devices stop --id <ID>
voxid devices play --id <ID> <on|off>

実行例:
  voxid devices add --kind loop_audio --id bgm-main --name "Stream BGM" --file assets/bgm_loop.wav --auto-play
  voxid devices add --kind one_shot_audio --id sfx-chime --name "Alert Chime" --file assets/chime.wav
  voxid devices trigger --id sfx-chime
  voxid devices play --id bgm-main off
  voxid devices stop --id bgm-main
```

`voxid devices --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Manage input and output devices

Usage: voxid devices <COMMAND>

Commands:
  list     List configured input and output devices
  add      Add an input or output device
  remove   Remove an input or output device
  enable   Enable a device
  disable  Disable a device
  gain     Set device gain in dB
  trigger  Trigger playback from the beginning of a file audio source
  stop     Stop playback of a file audio source
  play     Start or stop a loop audio source
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid devices trigger --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Trigger playback from the beginning of a file audio source

Usage: voxid devices trigger --id <ID>

Options:
      --id <ID>  Input device id
  -h, --help     Print help
```

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: 48,000 Hz 以外のサンプルレートまたはモノラルもしくはマルチチャンネルの入力フレームが実 I/O プロデューサへ渡された場合、SPSC リングバッファへ書き込まれるフレームは常に 48,000 Hz ステレオ `f32` に正規化され、非有限値は `0.0_f32` に置換される。
- `I2`: 入力 SPSC リングバッファの読み出し可能フレーム数が要求ブロック長 `N` 未満のとき、不足フレームは `0.0_f32` で補完され、`xrun_count` が増加し、他のチャンネルおよび出力処理は停止しない。
- `I3`: 接続中の実デバイス抜線、対象アプリ終了、または音源ファイル読み込み失敗が発生した場合、該当入力スロットのみが `DeviceLifecycleState::Faulted` へ遷移して無音（`0.0_f32`）を出力し、エンジン本体と他チャンネルは稼働を継続する。
- `I4`: `InputSourceKind::LoopAudio` または `InputSourceKind::OneShotAudio` を持つ `InputDevice` は、`audio_file` が `Some` かつ `path` が非空の文字列でない限り `VoxidConfig::validate` で拒否される。
- `I5`: `LoopAudio` ソースが再生状態（`Playing`）のとき、ブロック末尾を超える読み出しはクリップの先頭インデックス `0` へシームレスに折り返して連続出力し、停止状態（`Stopped`）のときは `0.0_f32` のみを出力する。
- `I6`: `OneShotAudio` ソースは `TriggerOneShot` によりインデックス `0` から 1 回だけ再生され、末尾到達後は自動的に `Stopped` へ遷移して残余フレームと後続ブロックで `0.0_f32` を出力し、再生中または停止後の再度の `TriggerOneShot` で即座にインデックス `0` から再生を再開する。
- `I7`: `AudioIoDriver` からの入力取得、ファイル音源の再生とループおよびトリガー処理、ならびに仮想出力およびモニター出力への書き出しを実行するオーディオスレッドの 1 ブロック処理において、ヒープメモリの確保回数、解放回数、およびブロッキングロック取得回数は 0 回である。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 44.1 kHz モノラル入力（NaN サンプル含む）をプロデューサへ投入 | 48 kHz ステレオに変換され、NaN は `0.0_f32` になる | I1 |
| 要求 128 フレームに対しリングバッファ残量が 64 フレームの状態で処理 | 先頭 64 フレームは実データ、後半 64 フレームは `0.0_f32` になり `xrun_count` が増える | I2 |
| 2 入力稼働中に片方のデバイス抜線または存在しない WAV パスを設定 | 該当スロットのみ `Faulted` かつ無音になり、もう一方の入力と出力は継続する | I3 |
| `source_kind = "loop_audio"` で `audio_file` 未設定または `path = "  "` を検証 | `ValidationError::EmptyAudioFilePath` を返し、設定を受理しない | I4 |
| 長さ 100 フレームの `LoopAudio` を 128 フレームブロックで再生 | 前半 100 フレームに続けて先頭 28 フレームが出力され、次ブロックはインデックス 28 から始まる | I5 |
| 長さ 100 フレームの `OneShotAudio` をトリガーし、50 フレーム目で再トリガー | 1 回目末尾到達時は後半 28 フレームが無音で停止し、再トリガー時は即座にインデックス 0 へ戻る | I6 |
| ファイル音源再生を含む 128 フレームのオーディオブロック処理を計測 | ヒープ確保回数、ヒープ解放回数、およびロック取得回数がすべて 0 回である | I7 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: `MemoryIoDriver` を用いた自動テストにおいて、仮想、物理、アプリ、およびシステム音声の入力取り込み、仮想出力とモニター出力への書き出し、異種サンプルレートとモノラル変換、アンダーラン無音補完、および `Faulted` 縮退が動作すること。
- `A2`: `LoopAudio` と `OneShotAudio` の設定を `config.toml` に保存、読み込み、および検証でき、`WavFileDecoder` で事前デコードした PCM クリップをシームレスにループ再生およびワンショット再生（再トリガーと停止を含む）できること。
- `A3`: リアルタイムオーディオスレッドのブロック処理（I/O 読み書きとファイル音源再生を含む）において、ヒープ確保、ヒープ解放、およびロック取得が 0 回であることをカスタムアロケータで自動検証できること。
- `A4`: `voxid` CLI（`devices add`、`trigger`、`stop`、`play`）および `voxid-gui`（`+ Input` ピッカー、チャンネルストリップとノード上のトリガーおよび再生停止操作）からファイル音源を追加して再生制御できること。
- `A5`: macOS 実機（CoreAudio + `Voxid.driver`）および Linux PipeWire 実機において、物理マイク、アプリ音声、ループ音源、およびワンショット音源をミキシングし、物理モニター出力と仮想出力デバイス（OBS Studio 等）から実際に音が聞こえて収録できること。

## テスト設計

不変条件 `I1` から `I7` および受けいれ条件 `A1` から `A4` は、`MemoryIoDriver`、インメモリ WAV バイト列、一時ディレクトリ上の `config.toml`、およびカスタムアロケータを用いた自動テストとして実装し、次のテスト名を付ける。

- `adr0015_i1_a1_normalizes_mono_and_44100hz_to_48khz_stereo`: 44.1 kHz モノラル入力と NaN サンプルを `CaptureProducer` へ入力し、48 kHz ステレオ `f32` に変換されることを検証する。
- `adr0015_i2_a1_underrun_fills_silence_and_increments_xrun`: 要求フレーム数に満たないリングバッファから読み出した際、不足分が `0.0_f32` になり `xrun_count` が増加することを検証する。
- `adr0015_i3_a1_device_fault_or_missing_file_degrades_to_silence`: デバイス切断や存在しないファイルパスを指定した際、該当スロットのみが `Faulted` かつ無音になり他スロットが継続することを検証する。
- `adr0015_i4_a2_file_source_requires_non_empty_path`: `LoopAudio` および `OneShotAudio` で `audio_file` 欠如または空パスが `ValidationError::EmptyAudioFilePath` になり、妥当な設定が TOML 往復一致することを検証する。
- `adr0015_i5_a2_loop_audio_wraps_seamlessly_across_block_boundary`: ブロック長より短いまたは端数のある `LoopAudio` クリップが、ブロック境界を跨いで先頭へシームレスに折り返し、停止時は無音になることを検証する。
- `adr0015_i6_a2_oneshot_stops_at_end_and_retriggers_from_zero`: `OneShotAudio` が 1 回再生後に自動停止して無音になり、再生中または停止後の `TriggerOneShot` で先頭から再開することを検証する。
- `adr0015_i7_a3_audio_thread_io_and_file_playback_zero_alloc_and_free`: カスタムアロケータで計測しつつ、`MemoryIoDriver` のブロック処理とファイル音源のトリガーおよびループ再生中のヒープ確保および解放が 0 回であることを検証する。
- `adr0015_a4_cli_and_gui_bridge_control_loop_and_oneshot_sources`: CLI サブコマンドおよび `GuiEngineBridge` を経由してファイル音源を追加し、トリガー、停止、ループ再生切り替えが反映されることを検証する。

プラットフォーム実機に依存する受けいれ条件 `A5` は、以下の手順で人が検証する。

1. macOS 実機で `Voxid.driver` を導入した状態で `voxid run` または `voxid-gui` を起動し、物理マイク、アプリ音声、`LoopAudio`（BGM 用 WAV）、および `OneShotAudio`（効果音用 WAV）を追加する。
2. `LoopAudio` の再生と `OneShotAudio` のトリガーを実行し、選択した物理スピーカー（`Monitor Out:`）から実際に音声が再生され、同時に OBS Studio 上で `Voxid` 仮想出力デバイスから同じミックスを録音できることを確かめる。
3. PipeWire が稼働する Linux 実機で同様に入力ソースとファイル音源を構成し、物理出力および仮想ノード経由の音声出力と、物理入力抜線時の無音縮退を確かめる。

## トレードオフ

ファイル音源を制御スレッドで全フレーム事前デコードしてメモリ上の `Arc<[StereoFrame]>` に展開する方式は、数時間に及ぶ長尺ファイルを開いた場合にメモリ消費量が増大するという制約を伴う。
しかし、効果音（ワンショット）の連打によるゼロレイテンシな再トリガー、ブロック境界を跨ぐ正確なシームレスループ、およびディスク I/O 遅延によるオーディオスレッドの音途切れ排除を単純な状態機械で保証できるため、初期方式として事前デコードを採用する。
長尺ファイル向けのストリーミングデコードは、必要に応じて後続の ADR で拡張する。

また、マスタークロックを選択中のモニター物理出力デバイスに置き、他の物理入出力デバイスとは SPSC リングバッファ越しに非同期接続する構成は、異なるデバイス間でわずかなバッファ遅延（数ミリ秒）と時折の xrun 発生の余地を残す。
一方で、クロック同期の異なる複数の USB マイクやスピーカーをユーザーが手動で集約デバイス化することなく混在でき、1 台が抜線されてもエンジン全体のコールバックが止まらない堅牢性を優先する。

## 参考文献

- `[1]` Apple Inc., Core Audio HAL (`AudioDeviceCreateIOProcID`, `AudioDeviceStart`), Apple Developer Documentation, https://developer.apple.com/documentation/coreaudio
- `[2]` Apple Inc., Capturing system audio with Core Audio taps (`AudioHardwareCreateProcessTap`, `CATapDescription`), Apple Developer Documentation, https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps
- `[3]` PipeWire Project, PipeWire Streams (`pw_stream`), freedesktop.org, https://docs.pipewire.org/page_streams.html
- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0005: オーディオエンジンランタイムと制御プレーンの設計](0005-audio-engine-runtime-and-control-plane.md)
- [ADR 0009: GUI、オーディオエンジン、BS.1770-4 計測、およびネイティブドライバ接続の統合](0009-gui-engine-and-metering-integration.md)
- [ADR 0013: 物理入出力デバイス、アプリケーション音声、およびシステム音声の列挙と取り込み](0013-physical-device-app-and-system-audio-capture.md)
