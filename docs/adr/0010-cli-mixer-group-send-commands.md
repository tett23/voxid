# ADR 0010: CLI ミキサー、グループ、センド、およびスナップショット操作の拡充

Status: accepted-pending

## 文脈

[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) と [ADR 0005](0005-audio-engine-runtime-and-control-plane.md) により、`voxid` CLI にはデバイスの追加や削除、ゲイン変更、スナップショット適用、物理モニター設定、および出力バスのモニター切り替えが導入された。
しかし、[ロードマップ](../roadmap.md) の `v1.0.0-rc.1` が求めるミキサー機能のうち、ステレオ定位、ミュート、ソロ、位相反転、ディレイ補正、変換バイパス、チャンネルグループ操作、センドルーティング、出力バスのゲインおよびミュート、ならびにスナップショットの一覧表示と保存は CLI からまだ操作できない。

その結果、スクリプトによる配信環境の自動構築やヘッドレス運用において、ミキサーの全機能を設定ファイルの直接編集なしで完結させることができない状態にある。
本 ADR では、`v1.0.0-rc.1` でコアライブラリおよび GUI が扱うすべてのミキサー操作を `voxid` CLI から実行でき、かつ稼働中のオーディオエンジンへローカル IPC 経由で安全に同期する設計を定める。

## 調査した事項

現在のワークスペース（`.worktrees/adr-proposals`）のソースコードを確認したところ、設定モデル、編集関数、エンジン指令、および CLI 実装の間に次の差分が存在する。

まず、`crates/voxid/src/config.rs` の `InputDevice` には `gain_db`、`pan`、`mute`、`solo`、`phase_invert`、`delay_ms`、`bypass` の各フィールドが定義されているものの、`solo` の型が `bool` であり、`crates/voxid/src/mixer/`（[ADR 0003](0003-stereo-mixer-routing-and-snapshots.md)）が採用している `SoloMode`（`Off`、`Pfl`、`Afl`）を区別して永続化できない。
同クレートの `crates/voxid/src/engine/runtime.rs` の `config_to_snapshot` では、暫定的に `if d.solo { SoloMode::Afl } else { SoloMode::Off }` へ変換しており、`d.pan` には `100.0` を掛けてミキサー側の `[-100.0, 100.0]` へ変換している。

次に、`crates/voxid/src/config.rs` の `ChannelGroup` は `id`、`name`、`kind`、`member_ids`、`gain_db`、`mute` のみを持ち、`enabled` と `solo` フィールドが欠落している。
そのため、`runtime.rs` の `config_to_snapshot` では `DcaGroupConfig` へ変換する際に `enabled: true` と `solo: false` を固定値として補っている。

さらに、`crates/voxid/src/edit.rs` には `add_device`、`remove_device`、`set_enabled`、`set_gain`、`apply_snapshot` のみが実装されており、残りの入力パラメータ、グループ操作、センド操作、および出力バス操作に対応する純粋編集関数が未実装である。
同様に、`crates/voxid/src/fs.rs` には `load_snapshot` のみが存在し、スナップショットの一覧取得と保存を行う関数が未定義である。

最後に、`crates/voxid/src/engine/mod.rs` の `EngineCommand` には `SetInputSolo`、`SetInputPhaseInvert`、`SetInputDelayMs`、`SetGroupEnabled`、`SetGroupSolo` が定義されていない。
また、`IpcRequest` と `crates/voxid-cli/src/engine_cmd.rs` には、新規コマンドに対応するリクエストと、IPC 同期失敗時に設定ファイルを元の状態へ戻すロールバック機構がまだ無い。

## 実装すること

本 ADR では、CLI からミキサーの全操作を完結させるために次の 5 点を実装する。

第一に、`voxid::config` と `voxid::edit` を拡張し、`InputDevice` のソロモード表現と `ChannelGroup` の有効無効およびソロの永続化に対応する。
あわせて、すべての入力パラメータ、チャンネルグループ、センド、出力バス、およびスナップショットを検証付きで編集および保存する純粋関数とファイル操作関数を追加する。

第二に、`voxid devices` サブコマンドへ `pan`、`mute`、`unmute`、`solo`、`phase`、`delay`、`bypass` を追加する。
このうち `mute` と `unmute` は入力と出力の双方を対象とし、入力専用の `pan`、`solo`、`phase`、`delay`、`bypass` は対象が出力デバイスの場合に明確なエラーを返す。

第三に、新規のトップレベルサブコマンド `voxid group` と `voxid send` を追加する。
`voxid group` には `list`、`create`、`delete`、`add-member`、`remove-member`、`enable`、`disable`、`gain`、`solo` を実装し、`voxid send` には `list`、`set`、`remove` を実装する。

第四に、既存の `voxid bus` と `voxid snapshot` を拡張する。
`voxid bus` には [ADR 0005](0005-audio-engine-runtime-and-control-plane.md) の `monitor` に加えて `gain`、`mute`、`unmute` を追加し、`voxid snapshot` には [ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) の `apply` に加えて `list` と `save` を追加する。

第五に、設定ファイルのアトミック更新、稼働中エンジンへの IPC 同期、およびエラー時のロールバック手順を全変更系コマンドへ統一的に適用する。
`EngineCommand` と `IpcRequest` に不足しているバリアントを追加し、稼働中エンジンが設定またはコマンドの適用を拒否した場合は、直前の `config.toml` または `snapshots/<id>.toml` の状態を復元してから終了コード 1 で失敗する。

## 実装しないこと

`v1.0.0-rc.2` 以降の対象である変換パイプラインステージの編集、EQ バンド操作、サイドチェインダッキング設定、録音制御、および `voxid profile` サブコマンドは本 ADR の対象外とする。
また、出力デバイス個別の `pan`、`solo`、`phase`、`delay`、`bypass` の追加や、Wasm 環境向けの CLI バイナリ提供も本 ADR では実装しない。

## 型とデータ構造

既存の `VoxidConfig` との後方互換性を保ちながら PFL と AFL のソロモードおよびグループの有効無効とソロを永続化するため、`crates/voxid/src/config.rs` の型を次のとおり拡張する。

```rust
/// 入力チャンネルのソロモニター方式。
/// 既存の `solo = true` は `Afl`、`solo = false` は `Off` として読み込む。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSoloMode {
    #[default]
    Off,
    Pfl,
    Afl,
}

/// 入力デバイスの設定とミキサーパラメータ（変更箇所）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputDevice {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub driver_device: Option<String>,
    pub gain_db: f32,
    /// 正規化ステレオ定位（-1.0 が左端、0.0 が中央、+1.0 が右端）。
    pub pan: f32,
    pub mute: bool,
    #[serde(default, deserialize_with = "deserialize_solo_compat")]
    pub solo: InputSoloMode,
    pub phase_invert: bool,
    /// ディレイ補正（0.0 以上 500.0 以下、単位は ms）。
    pub delay_ms: f32,
    pub bypass: bool,
}

/// 複数チャンネルを束ねるグループ定義（変更箇所）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelGroup {
    pub id: String,
    pub name: String,
    pub kind: GroupKind,
    #[serde(default)]
    pub member_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub gain_db: f32,
    pub mute: bool,
    #[serde(default)]
    pub solo: bool,
}
```

設定の検証規則には、`InputDevice::pan` が有限かつ `-1.0..=1.0` の範囲であること、および `InputDevice::delay_ms` が有限かつ `0.0..=500.0` の範囲であることを追加する。
さらに、`gain_db` と `level_db` はすべて有限値（`is_finite()`）であることを検証し、非有限値や範囲外が渡された場合は `EditError` または `ValidationError` を返す。

`crates/voxid/src/edit.rs` には、既存関数に加えて次の純粋編集関数とエラーバリアントを追加する。

```rust
pub enum EditError {
    // 既存のバリアントに加えて以下を追加する
    InputOnlyOperation { id: String },
    InvalidPan { pan: f32 },
    InvalidDelayMs { ms: f32 },
    GroupNotFound { id: String },
    MemberAlreadyInGroup { group_id: String, member_id: String },
    MemberNotInGroup { group_id: String, member_id: String },
    SendNotFound { input_id: String, output_id: String },
}

pub fn set_mute(config: &VoxidConfig, kind: Option<DeviceKind>, id: &str, muted: bool) -> Result<VoxidConfig, EditError>;
pub fn set_input_pan(config: &VoxidConfig, id: &str, pan: f32) -> Result<VoxidConfig, EditError>;
pub fn set_input_solo(config: &VoxidConfig, id: &str, solo: InputSoloMode) -> Result<VoxidConfig, EditError>;
pub fn set_input_phase(config: &VoxidConfig, id: &str, phase_invert: bool) -> Result<VoxidConfig, EditError>;
pub fn set_input_delay(config: &VoxidConfig, id: &str, delay_ms: f32) -> Result<VoxidConfig, EditError>;
pub fn set_input_bypass(config: &VoxidConfig, id: &str, bypass: bool) -> Result<VoxidConfig, EditError>;

pub fn create_group(config: &VoxidConfig, id: &str, name: &str, kind: GroupKind) -> Result<VoxidConfig, EditError>;
pub fn delete_group(config: &VoxidConfig, id: &str) -> Result<VoxidConfig, EditError>;
pub fn add_group_member(config: &VoxidConfig, group_id: &str, member_id: &str) -> Result<VoxidConfig, EditError>;
pub fn remove_group_member(config: &VoxidConfig, group_id: &str, member_id: &str) -> Result<VoxidConfig, EditError>;
pub fn set_group_enabled(config: &VoxidConfig, id: &str, enabled: bool) -> Result<VoxidConfig, EditError>;
pub fn set_group_gain(config: &VoxidConfig, id: &str, db: f32) -> Result<VoxidConfig, EditError>;
pub fn set_group_solo(config: &VoxidConfig, id: &str, solo: bool) -> Result<VoxidConfig, EditError>;

pub fn set_send(config: &VoxidConfig, input_id: &str, output_id: &str, level_db: f32, tap: Option<SendTap>) -> Result<VoxidConfig, EditError>;
pub fn remove_send(config: &VoxidConfig, input_id: &str, output_id: &str) -> Result<VoxidConfig, EditError>;

pub fn set_bus_gain(config: &VoxidConfig, id: &str, db: f32) -> Result<VoxidConfig, EditError>;
pub fn set_bus_mute(config: &VoxidConfig, id: &str, muted: bool) -> Result<VoxidConfig, EditError>;
pub fn capture_snapshot(config: &VoxidConfig, id: &str, name: &str) -> Result<MixerSnapshot, EditError>;
```

`crates/voxid/src/fs.rs` には、スナップショットの一覧と保存のために `list_snapshots(config_path: &Path) -> Result<Vec<MixerSnapshot>, FsError>` と `save_snapshot(config_path: &Path, snapshot: &MixerSnapshot) -> Result<(), FsError>` を追加する。
`save_snapshot` は `snapshots/` ディレクトリが無ければ作成したうえで、同一ディレクトリ内の一時ファイルへの書き込み、`sync_all`、およびリネームによるアトミック更新を行う。

`crates/voxid/src/engine/mod.rs` の `EngineCommand` と `IpcRequest` には、すべての操作をリアルタイムエンジンへ即時反映するためのバリアントを追加する。

```rust
pub enum EngineCommand {
    // 既存のバリアントに加えて以下を追加する
    SetInputSolo { id: InputId, solo: SoloMode },
    SetInputPhaseInvert { id: InputId, phase_invert: bool },
    SetInputDelayMs { id: InputId, delay_ms: f32 },
    SetGroupEnabled { id: GroupId, enabled: bool },
    SetGroupSolo { id: GroupId, solo: bool },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum IpcRequest {
    Status,
    DevicesList { kind: Option<String> },
    DevicesGain { id: String, db: f32 },
    DevicesPan { id: String, pan: f32 },
    DevicesMute { id: String, kind: Option<String>, muted: bool },
    DevicesSolo { id: String, solo: InputSoloMode },
    DevicesPhase { id: String, phase_invert: bool },
    DevicesDelay { id: String, ms: f32 },
    DevicesBypass { id: String, bypass: bool },
    GroupGain { id: String, db: f32 },
    GroupEnabled { id: String, enabled: bool },
    GroupSolo { id: String, solo: bool },
    SendSet { input_id: String, output_id: String, level_db: f32, tap: Option<SendTap> },
    BusGain { id: String, db: f32 },
    BusMute { id: String, muted: bool },
    BusMonitor { id: String, enabled: bool },
    SnapshotApply { id: String },
    MonitorSet { device: Option<String> },
    ReloadConfig,
    Shutdown,
}
```

設定変更系 CLI コマンドのトランザクション手順は、まず現在の `config.toml` の元データ（存在有無と生バイト列）を控え、次に `edit` 関数で検証済み `VoxidConfig` を生成し、次に `save_config` でアトミックに書き出し、最後に `engine.sock` へ対応する `IpcRequest` を送信する順序に統一する。
`group create`、`group delete`、`group add-member`、`group remove-member`、および `send remove` のように構成要素の増減を伴う操作では `IpcRequest::ReloadConfig` を送り、連続パラメータやトグルの変更では対応する個別 `IpcRequest` を送って `AudioEngineRuntime` 側で平滑化コマンドの発行と内部設定の同期を行う。
もし IPC 送信先から `IpcResponse::Error` または通信エラー（`EngineError::NotRunning` を除く）が返った場合、CLI は控えていた元データを用いて `config.toml` を元の状態へアトミックに書き戻し、エラーメッセージを標準エラー出力へ出して終了コード 1 で終了する。

## CLI の呼び出しとヘルプ

本 ADR で追加および拡張する CLI の呼び出し構文と実行例は次のとおりである。

```text
voxid devices pan --id <ID> [--kind <input|output>] --value <PAN>
voxid devices mute --id <ID> [--kind <input|output>]
voxid devices unmute --id <ID> [--kind <input|output>]
voxid devices solo --id <ID> [--kind <input|output>] <off|pfl|afl>
voxid devices phase --id <ID> [--kind <input|output>] <on|off>
voxid devices delay --id <ID> [--kind <input|output>] --ms <MS>
voxid devices bypass --id <ID> [--kind <input|output>] <on|off>

voxid group list
voxid group create --id <ID> [--name <NAME>] [--kind <dca|link>]
voxid group delete --id <ID>
voxid group add-member --id <ID> --member <DEVICE_ID>
voxid group remove-member --id <ID> --member <DEVICE_ID>
voxid group enable --id <ID>
voxid group disable --id <ID>
voxid group gain --id <ID> --db <DB>
voxid group solo --id <ID> <on|off>

voxid send list [--input <ID>] [--output <ID>]
voxid send set --input <ID> --output <ID> --db <DB> [--tap <pre|post>]
voxid send remove --input <ID> --output <ID>

voxid bus gain --id <ID> --db <DB>
voxid bus mute --id <ID>
voxid bus unmute --id <ID>
voxid bus monitor --id <ID> <on|off>

voxid snapshot list
voxid snapshot save <ID> [--name <NAME>]
voxid snapshot apply <ID>

実行例:
  voxid devices pan --id mic-main --value -0.25
  voxid devices mute --id mic-main
  voxid devices unmute --id mic-main
  voxid devices solo --id mic-main pfl
  voxid devices phase --id mic-main on
  voxid devices delay --id mic-main --ms 12.5
  voxid devices bypass --id mic-main on
  voxid group create --id dca-voice --name "Voice DCA" --kind dca
  voxid group add-member --id dca-voice --member mic-main
  voxid group gain --id dca-voice --db -3.0
  voxid group solo --id dca-voice on
  voxid send set --input mic-main --output bus-stream --db 0.0 --tap post
  voxid bus gain --id bus-stream --db -1.5
  voxid bus mute --id bus-stream
  voxid snapshot save stream-default --name "Stream Default"
  voxid snapshot list
```

`voxid --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Virtual audio device and mixer CLI for voxid

Usage: voxid [OPTIONS] <COMMAND>

Commands:
  status    Show current configuration and device status
  devices   Manage input and output devices
  group     Manage channel groups
  send      Manage sends from inputs to output buses
  bus       Manage output bus routing and monitoring
  snapshot  Manage and apply mixer snapshots
  monitor   Manage physical monitor output device
  run       Run the headless audio routing daemon
  driver    Install, update, and remove the native virtual audio driver
  service   Manage the systemd user unit for `voxid run` (Linux)
  help      Print this message or the help of the given subcommand(s)

Options:
  -c, --config <PATH>  Path to config.toml [env: VOXID_CONFIG=]
  -h, --help           Print help
  -V, --version        Print version
```

`voxid devices --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Manage input and output devices

Usage: voxid devices <COMMAND>

Commands:
  list     List configured input and output devices
  add      Add an input or output device
  remove   Remove a configured device
  enable   Enable a configured device
  disable  Disable a configured device
  gain     Set device volume gain in dB
  pan      Set input stereo pan (-1.0 to 1.0)
  mute     Mute a configured device
  unmute   Unmute a configured device
  solo     Set input solo monitor mode
  phase    Toggle input phase inversion
  delay    Set input delay compensation in milliseconds
  bypass   Toggle input voice conversion bypass
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid group --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Manage channel groups

Usage: voxid group <COMMAND>

Commands:
  list           List configured channel groups
  create         Create a new channel group
  delete         Delete a channel group
  add-member     Add a device member to a channel group
  remove-member  Remove a device member from a channel group
  enable         Enable a channel group
  disable        Disable a channel group
  gain           Set channel group master gain in dB
  solo           Toggle channel group solo
  help           Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid send --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Manage sends from inputs to output buses

Usage: voxid send <COMMAND>

Commands:
  list    List configured mixer sends
  set     Create or update a send from an input to an output bus
  remove  Remove a send between an input and an output bus
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid bus --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Manage output bus routing and monitoring

Usage: voxid bus <COMMAND>

Commands:
  gain     Set output bus master gain in dB
  mute     Mute an output bus
  unmute   Unmute an output bus
  monitor  Toggle monitor routing for an output bus
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid snapshot --help` を実行したときに表示するヘルプ文面は次のとおりである。

```text
Manage and apply mixer snapshots

Usage: voxid snapshot <COMMAND>

Commands:
  list   List saved mixer snapshots
  save   Save current mixer state as a snapshot
  apply  Apply a saved snapshot to the current configuration
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## 不変条件

本 ADR で追加および拡張する CLI と編集 API が常に満たすべき性質を以下に定める。

- `I1`: `devices pan` は有限かつ `-1.0..=1.0` の値のみを受け付け、`devices delay` は有限かつ `0.0..=500.0` の値のみを受け付け、範囲外または非有限値の指定時はエラーを返して `config.toml` を変更しない。
- `I2`: 入力専用の操作（`devices pan`、`solo`、`phase`、`delay`、`bypass`）に対して出力デバイスを指定した場合はエラーを返し、`config.toml` を変更しない。
- `I3`: `group create`、`add-member`、`remove-member`、`delete`、および `send set`、`remove` の実行後も、`VoxidConfig::validate` の参照整合性（グループおよびセンドの重複やダングリング参照が存在しないこと）が常に成り立つ。
- `I4`: `group add-member` で同一メンバーを重複追加しようとした場合、および `group remove-member` で未所属メンバーを指定した場合はエラーを返し、`config.toml` を変更しない。
- `I5`: `send set` で `--tap` を省略したとき、既存のセンドを更新する場合は既存の `tap` を維持し、新規作成する場合は `SendTap::PostFader` を設定する。
- `I6`: `snapshot save <ID>` で保存した `snapshots/<ID>.toml` を `snapshot apply <ID>` で適用すると、入力、出力、グループ、およびセンドの論理状態が保存時と一致し、不正な `<ID>`（先頭 `.` やパス区切りを含む文字列）はパストラバーサルを防いで拒否する。
- `I7`: 稼働中のエンジンに対して変更系コマンド（`devices`、`group`、`send`、`bus`、`snapshot apply`）を実行し、IPC 同期がエラーを返した場合は、`config.toml` を呼び出し前の内容へロールバックして非ゼロ終了コードで終了する。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `devices pan --id mic --value -1.0` と `1.0`、および `-1.01` と `NaN` | `-1.0` と `1.0` は成功し、`-1.01` と `NaN` はエラーとなり設定を変更しない | I1 |
| `devices delay --id mic --ms 0.0` と `500.0`、および `-0.1` と `500.1` | `0.0` と `500.0` は成功し、`-0.1` と `500.1` はエラーとなり設定を変更しない | I1 |
| 出力デバイス `bus-1` のみ存在する状態で `devices solo --id bus-1 pfl` | 入力専用操作のエラーを返し、設定を変更しない | I2 |
| 存在しない入力 ID を指定した `send set` または `group add-member` | エラーを返し、ダングリング参照を含む `config.toml` を書かない | I3 |
| 既に所属済みのメンバーに対する `group add-member` | エラーを返し、メンバー配列に重複を作らない | I4 |
| 新規センドに対する `--tap` 省略の `send set` と、PreFader センドへの `--tap` 省略の `send set` | 新規は `post_fader`、既存更新は `pre_fader` が維持される | I5 |
| `snapshot save ../evil` と `snapshot save valid-1` の後の `snapshot apply valid-1` | `../evil` は拒否され、`valid-1` は保存時と同一の構成を復元する | I6 |
| 稼働中エンジンが `IpcResponse::Error` を返す状態で `bus gain --id bus-1 --db -3.0` を実行 | `config.toml` が変更前の状態へ復元され、終了コード 1 で終了する | I7 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: `voxid --help`、`voxid devices --help`、`voxid group --help`、`voxid send --help`、`voxid bus --help`、`voxid snapshot --help` の出力が本 ADR の定義と一致し、終了コード 0 で終了する。
- `A2`: `voxid devices` の `pan`、`mute`、`unmute`、`solo`、`phase`、`delay`、`bypass` が `config.toml` を決定論的に更新し、稼働中のエンジンへ即時反映される。
- `A3`: `voxid group` の 9 つのサブコマンドと `voxid send` の 3 つのサブコマンドにより、グループのライフサイクルとセンドルーティングを CLI のみで完結できる。
- `A4`: `voxid bus` の `gain`、`mute`、`unmute`、`monitor`、および `voxid snapshot` の `list`、`save`、`apply` が期待どおりにファイル保存、適用、および一覧表示を行う。
- `A5`: すべての変更系コマンドで検証エラーまたは IPC 同期エラーが発生したとき、設定ファイルが破損または半端な更新状態で残らず、元の状態へ保たれる。

## テスト設計

不変条件 `I1` から `I7` と受けいれ条件 `A1` から `A5` に対応する単体テストおよび結合テストを `crates/voxid` と `crates/voxid-cli` に実装し、次の命名規則で定義する。

- `adr0010_i1_pan_and_delay_bounds_reject_invalid_values`: `pan` の境界値（`-1.0`、`1.0`、`-1.01`、`NaN`）と `delay_ms` の境界値（`0.0`、`500.0`、`-0.1`、`500.1`）を検証し、エラー時に設定が変化しないことを確かめる。
- `adr0010_i2_input_only_device_commands_reject_outputs`: `pan`、`solo`、`phase`、`delay`、`bypass` へ出力デバイスを指定したときに `InputOnlyOperation` エラーになることを検証する。
- `adr0010_i3_i4_group_and_send_preserve_referential_integrity`: `group` と `send` の一連の操作で参照整合性が保たれ、重複メンバー追加や未所属メンバー削除が拒否されることを検証する。
- `adr0010_i5_send_set_tap_defaults_and_preserves_existing`: `--tap` 省略時の新規作成が `PostFader` になり、既存センド更新時は元の `tap` が保持されることを検証する。
- `adr0010_i6_snapshot_save_list_apply_roundtrip_and_path_guard`: `snapshot save`、`list`、`apply` の往復で論理状態が一致し、不正な ID が拒否されることを検証する。
- `adr0010_i7_a5_ipc_error_rolls_back_config_file`: モック IPC サーバーがエラーを返した際に `config.toml` が変更前のバイト列へロールバックされ、CLI が終了コード 1 を返すことを検証する。
- `adr0010_a1_cli_help_outputs_match_spec`: 対象となるすべての `--help` 出力と終了コード 0 を検証する。
- `adr0010_a2_a3_a4_cli_full_mixer_lifecycle_with_live_engine`: 一時ディレクトリと稼働中のテスト用 IPC サーバー上で、`devices`、`group`、`send`、`bus`、`snapshot` の全サブコマンドを連続実行し、`config.toml` とエンジン状態が同期することを検証する。

## トレードオフ

ミキサーのすべてのパラメータに対して個別の `IpcRequest` バリアントを追加する設計は、`ReloadConfig` のみに一本化する案と比べて `engine/mod.rs` と `engine_cmd.rs` のコード量が増える。
しかし、稼働中エンジンへ直接 `EngineCommand` を投入することで、`SmoothedParam` による 10 ms の平滑化を保ったままジッパーノイズなしで即時反映でき、ファイル監視の 50 ms デバウンスを待たずに済むため個別バリアントを採用した。

また、IPC 同期失敗時に `config.toml` を元の状態へロールバックする設計は、変更前のファイル内容をメモリ上に保持して書き戻す手間が増える。
一方で、稼働中エンジンが拒否した設定がディスク上に残留して再起動時に不整合を起こす危険を防げるため、原子性と一貫性を優先してロールバックを採用した。

## 参考文献

- [voxid ロードマップ](../roadmap.md)
- [voxid 仕様書](../specifications.md)
- [ADR 0001: クレート分割構成、プレーンテキスト TOML 設定管理、および CLI 基盤](0001-crate-layout-cli-and-plaintext-config.md)
- [ADR 0003: ステレオ音声ミキサー、ルーティングエンジンおよびスナップショットの設計](0003-stereo-mixer-routing-and-snapshots.md)
- [ADR 0005: オーディオエンジンランタイムと制御プレーンの設計](0005-audio-engine-runtime-and-control-plane.md)
