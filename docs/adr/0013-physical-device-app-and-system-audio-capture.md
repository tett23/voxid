# ADR 0013: 物理入出力デバイス、アプリケーション音声、およびシステム音声の列挙と取り込み

Status: accepted-pending

## 文脈

[ADR 0002](0002-virtual-audio-device-backend.md) と [ADR 0008](0008-native-driver-install-and-permissions.md) は、macOS の `Voxid.driver` と Linux の PipeWire 仮想ノードによる仮想音声デバイスの枠組みを定めた。
[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) と [ADR 0009](0009-gui-engine-and-metering-integration.md) も、設定の `InputDevice` と `OutputDevice` に `driver_device` フィールドを設け、GUI とエンジンを接続する統合境界を定義した。

しかし、現在の設計と実装には、利用者が実際のハードウェア入出力デバイス、特定アプリケーションの音声、および OS システム全体の音声（ループバック）を選んで取り込む機能が欠けている。
`config.toml` は仮想デバイスと実デバイスの区別を持たず、実行中のアプリケーションや接続中の物理デバイスを列挙するトレイトも存在しない。
さらに、GUI の `+ Input` と `+ Output` は押下と同時に空の仮想チャンネルを作るだけであり、一覧から接続先を選ぶ導線を持たない。

したがって本 ADR は、仮想デバイスに加えて物理入出力デバイス、アプリケーション音声、および OS システム音声を統一的に表現する設定形式、列挙カタログ、OS ごとのキャプチャとリアルタイム分離、および GUI ピッカー UI の仕様を定める。

## 調査した事項

現在のワークツリー内のコードと既存 ADR を調査し、以下の事実を確認した。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `InputDevice`（80 行目）と `OutputDevice`（100 行目）は `driver_device: Option<String>` のみを持ち、仮想デバイス、物理デバイス、アプリケーション音声、およびシステム音声を区別する種別フィールドを持たない。
- [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) の `evaluate_input_states`（469 行目）は `input.driver_device.is_some()` の有無だけでマイク権限の検査対象を判定しており、`PreflightReport`（593 行目）は `MicrophonePermission` のみを保持してシステム音声録音権限を扱わない。
- [crates/voxid/src/backend/mod.rs](../../crates/voxid/src/backend/mod.rs) の `AudioBackend` トレイト（144 行目）は仮想デバイスの追加、削除、および有効化のみを担当し、物理デバイスや実行中アプリの列挙機能を持たない。
- [crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs) には、SPSC ロックフリーリングバッファ `SharedRing`（36 行目）が既に実装されている。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) のサイドバーでは、`+ Input`（872 行目）と `+ Output`（880 行目）が `add_new_channel`（241 行目）を直接呼び出して仮想チャンネルを生成し、`Monitor Out:`（792 行目）は初期値 `["System Default"]` の固定配列（141 行目）を順に切り替えるだけである。

次に、macOS と Linux における音声キャプチャの一次仕様を調査した。

macOS 14.2 以降の CoreAudio は、`CATapDescription` と `AudioHardwareCreateProcessTap` により、特定プロセスまたはシステム全体の音声をキャプチャするプロセスタップ（Audio Process Tap）を提供する `[1]`。
生成したタップの UUID（`kAudioSubTapUIDKey`）を `AudioHardwareCreateAggregateDevice` で集約デバイスへ組み込み、`AudioDeviceCreateIOProcID` で通常の入力デバイスと同様に IOProc コールバックから音声を読み出せる `[1]`。
この機能を使うアプリは `Info.plist` に `NSAudioCaptureUsageDescription` を持つ必要があり、初回開始時にシステム音声録音（System Audio Recording）の許可プロンプトが表示される `[1]`。
ただし、`AudioHardwareCreateProcessTap` は利用者が許可を拒否した場合でもエラーを返さず `noErr`（`0`）を返し、無音（`0.0_f32`）のバッファを流し続ける振る舞いをする `[1]`。

Linux の PipeWire は、ユーザー空間のクライアントが `pw_registry` で物理ノード（`Audio/Source` および `Audio/Sink`）とアプリケーションストリームノード（`Stream/Output/Audio`）を列挙できる `[2]`。
キャプチャを行うクライアントは、`PW_DIRECTION_INPUT`、メディア種別 `Audio`、カテゴリ `Capture` を指定した `pw_stream` を作成し、`PW_KEY_TARGET_OBJECT` に対象の `object.serial` または `node.name` を渡すことで特定ノードへ接続できる `[2]`。

なお、macOS 実機における `AudioHardwareCreateProcessTap` の最小安定遅延、44.1 kHz 等の異種サンプルレートを出力するアプリを接続した際の変換負荷、および単体 CLI バイナリにおける `NSAudioCaptureUsageDescription` の適用挙動は現時点で未確認である。
これらは実機検証の受けいれ条件で確かめる。

## 実装すること

本 ADR では、実デバイス、アプリケーション音声、およびシステム音声を扱うために次の 5 点を実装する。

### 1. 設定スキーマとソース種別の拡張

`crates/voxid/src/config.rs` の `InputDevice` と `OutputDevice` に、音声ソースおよび出力先の種別を表すフィールドを追加する。
入力には `InputSourceKind`（`Virtual`、`PhysicalDevice`、`Application`、`SystemAudio`）を、出力には `OutputTargetKind`（`Virtual`、`PhysicalDevice`）を定義する。

既存の `config.toml` との後方互換性を保つため、種別フィールドは `#[serde(default)]` とし、省略時は `Virtual` として読み込む。
`InputSourceKind::Application` を指定した入力は、対象アプリケーションを特定する `AppAudioSelector`（`bundle_id` または `process_name`）を必須とし、どちらも空の場合は `VoxidConfig::validate` で検証エラーを返す。
`InputSourceKind::PhysicalDevice` と `OutputTargetKind::PhysicalDevice` は、OS の安定したデバイス識別子またはデバイス名を既存の `driver_device` フィールドへプレーンテキストで保存する。

### 2. 列挙カタログトレイトとテスト分離

OS に依存するデバイスとアプリケーションの一覧取得をコアロジックおよび GUI から分離するため、`crates/voxid/src/catalog.rs` に `AudioSourceCatalog` トレイトを定義する。
`AudioSourceCatalog` は非リアルタイムの制御スレッドからのみ呼び出し、物理入力デバイス一覧、物理出力デバイス一覧、実行中アプリケーション一覧、および OS システム音声キャプチャの可否を `CatalogSnapshot` として返す。

テストおよび CI 環境で OS 実機なしに検証できるよう、インメモリで任意のデバイスとアプリ一覧を返せる `MockAudioSourceCatalog` をコアライブラリに実装する。
WASM ブラウザデモ（`wasm32-unknown-unknown`）では、ブラウザの権限境界により OS の物理出力、他アプリケーション音声、および OS システム音声を列挙できないため、`CatalogCapabilities` で非対応を明示し、ブラウザ用入力のみを返す。

### 3. プラットフォームごとの列挙とキャプチャ方式

各プラットフォームにおける列挙と音声ストリームの取り込みは、次の方式で行う。

| 対象 | macOS (14.2+) | Linux (PipeWire) | WASM ブラウザデモ |
| --- | --- | --- | --- |
| 物理入力と物理出力 | CoreAudio HAL (`AudioObjectGetPropertyData`) | `pw_registry` の `Audio/Source` と `Audio/Sink` | ブラウザ許可入力のみ（物理出力は非対応） |
| 物理モニター出力 | 選択された物理出力デバイスへの `AudioDeviceCreateIOProcID` 出力 | 選択された `Audio/Sink` への `pw_stream` (`PW_DIRECTION_OUTPUT`) | 非対応 |
| アプリケーション音声 | `CATapDescription` と `AudioHardwareCreateProcessTap` によるプロセス指定タップ | `pw_stream` (`PW_DIRECTION_INPUT`) と `PW_KEY_TARGET_OBJECT` による対象接続 | 非対応 |
| OS システム音声 | `CATapDescription` のグローバルステレオタップ | 既定シンクのモニターポートへの `pw_stream` 接続 | 非対応 |

macOS 14.1 以前の環境でアプリ音声またはシステム音声が設定されている場合、プラットフォーム側は非対応エラーを返して該当入力だけを `DeviceLifecycleState::Faulted` にし、他の仮想入出力および物理マイク入力の動作は維持する。

### 4. リアルタイムスレッドとの分離と障害縮退

物理デバイス、アプリケーション音声、およびシステム音声のキャプチャが動く OS コールバック（CoreAudio IOProc または PipeWire `process` コールバック）は、`AudioEngineRuntime` のオーディオスレッドと直接共有ロックを持たない。
各入力ソースには起動時またはソース追加時に固定容量の SPSC ロックフリーリングバッファ（`SharedRing` または同等の事前確保済みリングバッファ）を割り当て、OS コールバック側が書き込み、オーディオスレッド側が第 2 段階の入力取得で非ブロッキング読み出しを行う。

物理デバイスやアプリ音声のサンプリングレートが 48,000 Hz と異なる場合や、コールバックのブロック長がエンジンの固定フレーム長と一致しない場合は、SPSC リングバッファの前段（OS コールバック側または事前確保済みリサンプラ領域）で吸収し、オーディオスレッド内でのヒープ確保、解放、およびロック取得を 0 回に保つ。
対象アプリケーションの終了や物理デバイスの抜線を検知した場合、制御スレッドが該当スロットの接続を閉じて `DeviceLifecycleState::Faulted` へ遷移させ、オーディオスレッドはその入力に対して無音（`0.0_f32`）を読み出してエンジン全体の稼働を継続する。

あわせて、[ADR 0009](0009-gui-engine-and-metering-integration.md) の `PreflightReport` を拡張し、`MicrophonePermission` に加えて `SystemAudioPermission` を保持する。
macOS で `AudioHardwareCreateProcessTap` の許可が拒否された場合、OS API 自体は `noErr` で無音を返し続けるため、GUI と CLI のプリフライト診断では権限状態または設定状態を利用者へ通知し、仮想ルーティングの起動自体はブロックしない。

### 5. GUI ピッカー導線

`crates/voxid-gui/src/app.rs` のサイドバー操作を刷新し、利用者が実デバイス、アプリ、およびシステム音声を一覧から選んで追加できるピッカー UI を実装する。

- `+ Input` を押下したときは、直ちに仮想入力を作るのではなく、ソース選択ピッカーを開き、「Virtual Input（仮想入力）」「Physical Input（物理入力）」「Application Audio（アプリ音声）」「System Audio（OS システム音声）」の 4 カテゴリから選択できるようにする。
- `+ Output` を押下したときは、出力選択ピッカーを開き、「Virtual Output（仮想出力）」と「Physical Output（物理出力）」を選択できるようにする。
- `Monitor Out:` ボタンは、固定配列の循環切り替えを廃止し、`AudioSourceCatalog` から取得した物理出力デバイス一覧と「System Default」および「None」を選べるピッカーを開く。
- ブラウザデモ実行時は、非対応のカテゴリ（「Physical Output」「Application Audio」「System Audio」）を選択不可とし、ネイティブ版専用である旨を表示する。

選択が確定すると、`GuiEngineBridge` が `VoxidConfig` を構築して検証し、成功時のみ `config.toml` のアトミック保存と稼働中エンジンへの反映を行う。

## 実装しないこと

本 ADR のスコープを明確にするため、次の項目は実装しない。

- Windows の WASAPI 物理デバイス列挙とプロセスループバックキャプチャは実装しない。
- macOS 14.1 以前を対象とした ScreenCaptureKit ベースの音声キャプチャフォールバックは実装しない。
- 同一バンドル ID を持つ複数プロセスの個別分離、および起動前アプリに対する自動待機フックの高度なルールエンジンは実装しない。
- GUI 上でのサンプリングレート変換品質（補間フィルタ次数）の詳細設定画面は実装しない。

## 型とデータ構造

`crates/voxid/src/config.rs`、`crates/voxid/src/catalog.rs`、`crates/voxid/src/driver/mod.rs`、および `crates/voxid-gui/src/bridge.rs` に追加または拡張する型を以下に定義する。

```rust
/// 入力チャンネルの音声ソース種別。
/// 既存 config.toml との後方互換性のため既定値は Virtual とする。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSourceKind {
    #[default]
    Virtual,
    PhysicalDevice,
    Application,
    SystemAudio,
}

/// 出力チャンネルの接続先種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputTargetKind {
    #[default]
    Virtual,
    PhysicalDevice,
}

/// アプリケーション音声を特定するための識別子。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AppAudioSelector {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

/// 既存の InputDevice へ追加するフィールド。
pub struct InputDevice {
    // 既存フィールドは維持する
    #[serde(default)]
    pub source_kind: InputSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_selector: Option<AppAudioSelector>,
}

/// 既存の OutputDevice へ追加するフィールド。
pub struct OutputDevice {
    // 既存フィールドは維持する
    #[serde(default)]
    pub target_kind: OutputTargetKind,
}
```

`config.toml` におけるプレーンテキスト表現の例を以下に示す。

```toml
monitor_device = "BuiltInSpeakerDevice"

[[inputs]]
id = "mic-1"
name = "USB Mic"
enabled = true
source_kind = "physical_device"
driver_device = "AppleUSBAudioEngine:..."
gain_db = 0.0
pan = 0.0
mute = false
solo = "off"
phase_invert = false
delay_ms = 0.0
bypass = false

[[inputs]]
id = "app-discord"
name = "Discord"
enabled = true
source_kind = "application"
gain_db = 0.0
pan = 0.0
mute = false
solo = "off"
phase_invert = false
delay_ms = 0.0
bypass = false

[inputs.app_selector]
bundle_id = "com.hnc.Discord"
process_name = "Discord"

[[inputs]]
id = "sys-audio"
name = "System Audio"
enabled = true
source_kind = "system_audio"
gain_db = -3.0
pan = 0.0
mute = false
solo = "off"
phase_invert = false
delay_ms = 0.0
bypass = false
```

デバイスおよびアプリケーションの列挙カタログと権限拡張の型は次のとおり定義する。

```rust
/// カタログ上で列挙される物理入出力デバイス。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogDeviceEntry {
    pub uid: String,
    pub name: String,
    pub channels: u16,
    pub sample_rate_hz: u32,
    pub is_default: bool,
}

/// カタログ上で列挙される実行中アプリケーション。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogAppEntry {
    pub pid: u32,
    pub name: String,
    pub bundle_id: Option<String>,
}

/// 現在の環境で利用可能なソース列挙機能。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogCapabilities {
    pub supports_physical_inputs: bool,
    pub supports_physical_outputs: bool,
    pub supports_application_audio: bool,
    pub supports_system_audio: bool,
}

/// カタログから取得した列挙スナップショット。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogSnapshot {
    pub capabilities: CatalogCapabilities,
    pub physical_inputs: Vec<CatalogDeviceEntry>,
    pub physical_outputs: Vec<CatalogDeviceEntry>,
    pub applications: Vec<CatalogAppEntry>,
    pub system_audio_available: bool,
}

/// プラットフォーム非依存のソース列挙トレイト（非リアルタイム制御スレッドで使用）。
pub trait AudioSourceCatalog: Send {
    fn snapshot(&mut self) -> Result<CatalogSnapshot, AudioBackendError>;
}

/// システム音声録音権限の状態（macOS 14.2+ TCC に対応）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemAudioPermission {
    NotDetermined,
    Denied,
    Authorized,
    NotApplicable,
}

/// 既存の PreflightReport（ADR 0009）へシステム音声権限を追加する。
pub struct PreflightReport {
    pub compatibility: Compatibility,
    pub microphone: MicrophonePermission,
    pub system_audio: SystemAudioPermission,
    pub warnings: Vec<PreflightWarning>,
    pub virtual_routing_ready: bool,
}
```

`IpcRequest` には稼働中のヘッドレスエンジンからカタログ一覧を取得する `CatalogList` を追加し、`AttachedClient` モードの GUI でも実デバイスとアプリ一覧をピッカーへ表示できるようにする。

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `source_kind` と `target_kind` を省略した従来の `config.toml` を読み込んだ場合、それぞれ `InputSourceKind::Virtual` と `OutputTargetKind::Virtual` として解釈され、従来の検証規則をすべて満たす。
- `I2`: `InputSourceKind::Application` を持つ `InputDevice` は、`app_selector` の `bundle_id` または `process_name` の少なくとも一方が非空の文字列でない限り `VoxidConfig::validate` で拒否される。
- `I3`: `CatalogCapabilities` が特定のソース種別を非対応（`false`）としている環境では、その種別の列挙結果は空であり、その種別のソースを追加する操作はエラーを返して `VoxidConfig` を変更しない。
- `I4`: 物理入力、アプリケーション音声、およびシステム音声のキャプチャから `AudioEngineRuntime` へのデータ受け渡しは事前確保済みの SPSC ロックフリーリングバッファ経由でのみ行われ、オーディオスレッドの 1 ブロック処理中のヒープ確保回数およびロック取得回数は 0 回である。
- `I5`: 接続中の物理デバイスが抜線された場合、または対象アプリケーションが終了した場合、該当入力の状態は `DeviceLifecycleState::Faulted` へ遷移して無音（`0.0_f32`）を出力し、他の入力、仮想出力、およびエンジン本体は停止しない。
- `I6`: macOS で `MicrophonePermission` または `SystemAudioPermission` が非許可のとき、`PreflightReport` は警告を含みつつ仮想ルーティングの起動を許可し、該当する実入力のみを `DeviceLifecycleState::Faulted` として扱う。
- `I7`: GUI ピッカー経由の入力追加、出力追加、およびモニター出力先変更は、設定検証に成功した場合のみ `VoxidConfig`、`config.toml`、および稼働中エンジンへ反映され、失敗時は変更前の状態を保持する。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `source_kind` と `target_kind` を含まない旧 `config.toml` の読み込み | すべて `Virtual` として読み込まれ、検証に成功する | I1 |
| `source_kind = "application"` かつ `app_selector` 未設定または空の `InputDevice` の検証 | `ValidationError` を返し、設定を受理しない | I2 |
| `bundle_id` のみ設定され `process_name` が `None` の `Application` 入力の検証 | 検証に成功し、TOML 往復シリアライズで一致する | I2 |
| `supports_system_audio == false`（WASM 相当）のカタログでシステム音声追加を実行 | エラーを返し、`VoxidConfig` の入力数は変わらない | I3 |
| 物理入力とアプリ音声を各 1 チャンネル有効化して 128 フレーム処理 | SPSC ロックフリーリングバッファ経由で音声が混ざるが、オーディオスレッドのヒープ確保は 0 回である | I4 |
| 2 入力稼働中に片方のアプリ終了（または抜線）イベントを発生させて次のブロックを処理 | 終了した入力のみ `Faulted` かつ無音になり、もう一方の入力とエンジンは継続する | I5 |
| `MicrophonePermission::Denied` かつ `SystemAudioPermission::Denied` でプリフライト実行 | 警告が 2 件生成されるが `virtual_routing_ready` は `true` である | I6 |
| ピッカーで上限超過（33 個目）の物理入力追加、または重複 ID 追加を実行 | エラー通知を出し、`config.toml` と稼働中エンジンは変更前のまま維持される | I7 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: 仮想、物理入力、物理出力、アプリケーション音声、およびシステム音声のすべてを `config.toml` にプレーンテキストで保存、読み込み、および検証でき、旧形式との後方互換性があること。
- `A2`: `MockAudioSourceCatalog` を用いたテストと GUI 統合テストにおいて、ピッカー操作により実デバイス、アプリ音声、システム音声、およびモニター出力先を選択して追加と変更ができること。
- `A3`: SPSC ロックフリーリングバッファを介した物理入力、アプリ音声、およびシステム音声のエンジン取り込みと、デバイス抜線またはアプリ終了時の `Faulted` 無音縮退がヒープ確保 0 回かつパニック 0 回で動作すること。
- `A4`: `wasm32-unknown-unknown` ターゲットでは物理出力、アプリ音声、および OS 音声が非対応として扱われ、ブラウザ用入力のみを追加できること。
- `A5`: macOS 14.2 以降の実機および Linux PipeWire 実機において、物理マイク入力、特定アプリの音声、OS 全体のシステム音声の取り込みと物理モニター出力が動作し、権限拒否時もエンジンが落ちずに無音縮退すること。

## テスト設計

不変条件 `I1` から `I7` および受けいれ条件 `A1` から `A4` は、`MockAudioSourceCatalog`、一時ディレクトリ上の `config.toml`、およびカスタムアロケータを用いた自動テストとして実装し、次のテスト名を付ける。

- `adr0013_i1_a1_legacy_config_defaults_to_virtual_source_and_target`: `source_kind` と `target_kind` を欠く旧 TOML 文字列を読み込み、`Virtual` として検証成功することを検証する。
- `adr0013_i2_a1_application_source_requires_non_empty_selector`: `Application` 種別で `app_selector` が空のとき検証失敗し、`bundle_id` または `process_name` 指定時は TOML 往復が一致することを検証する。
- `adr0013_i3_a4_unsupported_catalog_capability_rejects_app_and_system_audio`: WASM 相当の `CatalogCapabilities` でアプリ音声とシステム音声の列挙が空であり、追加操作が `VoxidConfig` を変えずエラーを返すことを検証する。
- `adr0013_i4_a3_spsc_capture_bridge_performs_zero_heap_allocations`: 物理入力とアプリ音声を模擬したプロデューサから SPSC ロックフリーリングバッファへ書き込み、オーディオスレッド側の消費処理でヒープ確保とロックが 0 回であることを検証する。
- `adr0013_i5_a3_disconnect_or_app_exit_faults_channel_without_stopping_engine`: 稼働中の 1 チャンネルを切断または終了状態へ遷移させ、そのチャンネルのみ `Faulted` かつ無音になり他チャンネルの音声処理が継続することを検証する。
- `adr0013_i6_preflight_reports_system_audio_permission_without_blocking_virtual`: `MicrophonePermission::Denied` および `SystemAudioPermission::Denied` の組み合わせで `PreflightReport` が警告を返し、`virtual_routing_ready == true` であることを検証する。
- `adr0013_i7_a2_picker_selection_updates_config_and_preserves_state_on_error`: `GuiEngineBridge` 経由で物理入出力、アプリ、OS 音声、およびモニターデバイスを選択して追加でき、不正操作時は変更前状態が維持されることを検証する。

実機に依存する受けいれ条件 `A5` は、以下の手順で人が検証する。

1. macOS 14.2 以降の実機で `voxid-gui` を起動し、`+ Input` ピッカーから物理マイク、起動中の音楽再生アプリ、およびシステム音声を追加し、それぞれの波形が 2D キャンバスに表示され `Monitor Out:` に選んだ実スピーカーから音が出ることを確かめる。
2. macOS のシステム設定でマイクおよびシステム音声録音の許可を外した状態で起動し、エンジンが終了せず警告が出て該当入力が無音になることを確かめる。
3. PipeWire が稼働する Linux 実機で同様に物理マイク、再生中アプリ（`Stream/Output/Audio`）、およびモニター出力を追加し、対象アプリの終了時に該当チャンネルのみが無音縮退してエンジンが継続することを確かめる。

## トレードオフ

macOS で ScreenCaptureKit ではなく macOS 14.2 以降の CoreAudio Audio Process Tap（`AudioHardwareCreateProcessTap`）を主方式とする設計は、macOS 14.1 以前の環境ではアプリ音声とシステム音声のキャプチャが利用できないという制約を生む。
しかし、ScreenCaptureKit は音声のみのキャプチャでも画面録画（Screen Recording）の重い権限分類を伴う場合があるのに対し、Process Tap は CoreAudio の IOProc モデルと一致し、既存の低遅延リングバッファ設計へ自然に統合できるためこの方式を採用する。

また、仮想デバイスと実デバイスやアプリ音声を単一の `AudioBackend` トレイトへ無理に押し込まず、列挙専用の `AudioSourceCatalog` トレイトと SPSC 取り込み境界へ分離した設計は、型の数を増やす。
一方で、仮想デバイスの生成削除と物理デバイスの列挙という異なる責務を分離でき、WASM 環境やモックテストでの差し替えが容易になるためこの構造を採用する。

## 参考文献

- `[1]` Apple Inc., Capturing system audio with Core Audio taps (`AudioHardwareCreateProcessTap`, `CATapDescription`, `NSAudioCaptureUsageDescription`), Apple Developer Documentation, https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps
- `[2]` PipeWire Project, PipeWire Streams (`pw_stream`, `PW_DIRECTION_INPUT`, `PW_KEY_TARGET_OBJECT`) and Audio Capture, freedesktop.org, https://docs.pipewire.org/page_streams.html
- [ADR 0001: クレート分割構成、プレーンテキスト TOML 設定管理、および CLI 基盤](0001-crate-layout-cli-and-plaintext-config.md)
- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0005: オーディオエンジンランタイムと制御プレーンの設計](0005-audio-engine-runtime-and-control-plane.md)
- [ADR 0007: Wasm ブラウザ試用版と WASI ビルド構成](0007-wasm-browser-trial-and-wasi-build.md)
- [ADR 0008: ネイティブ仮想音声コンポーネントの導入、更新、削除とマイクの権限](0008-native-driver-install-and-permissions.md)
- [ADR 0009: GUI、オーディオエンジン、BS.1770-4 計測、およびネイティブドライバ接続の統合](0009-gui-engine-and-metering-integration.md)
