# ADR 0050: 仮想入出力デバイス名の OS（CoreAudio HAL / PipeWire）同期

Status: accepted-pending

## 文脈

voxid は、仮想入力デバイス（`InputSourceKind::Virtual`）および仮想出力デバイス（`OutputTargetKind::Virtual`）を通じて OBS Studio などの外部クライアントと音声を入出力する。利用者は GUI または設定編集によって各デバイスにわかりやすい名前（例: `Main Mic`、`Stream Out`）を付ける。

しかし現状では、デバイス名を変更（Rename）しても `VoxidConfig` 内の `name` フィールドと voxid GUI 上の表示が変わるだけで、OS 側に公開されている仮想デバイスの名前は更新されない。その結果、macOS のシステム設定や OBS Studio の音声デバイス一覧にはドライバ側の固定名または古い名前が残り続け、voxid 上の名前と外部アプリの選択対象が一致しない。

そのため、本 ADR では仮想入出力デバイスの名前変更を macOS CoreAudio HAL ドライバ（`Voxid.driver`）および Linux PipeWire 仮想ノードへ即時同期する設計と、エンジン・GUI・CLI 経路での非ブロッキング実行および障害時の整合性保証を定める。

## 調査した事項

`.worktrees/adr-proposals` のコードベースを調査し、以下の事実を確認した。

- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L291-L327) の `rename_device` は、`VoxidConfig` の `inputs` / `outputs` の `name` と `config.graph` の対応ノードの `label` を書き換えて `validated(next)` を返す純粋関数であり、OS 側の仮想デバイスバックエンドへの通知を行わない。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1760-L1772) の `Bridge::rename_device` は `edit::rename_device` の結果を [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2213-L2261) の `apply_structural_config` に渡している。`apply_structural_config` は `vfs::save_config` による設定保存、`runtime.reload_config`（または `AttachedClient` 時の `IpcRequest::ReloadConfig`）、および `io_driver` の再起動を行うが、OS 側仮想デバイス名の同期処理を持たない。
- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L148-L244) の `DevicesCommand` には `List`・`Add`・`Remove` 等が定義されているが、`Rename` サブコマンドはまだ存在しない。また、[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L469-L477) の `IpcRequest::ReloadConfig` ハンドラは `reload_from_disk` のみを実行する。
- [crates/voxid/src/backend/mod.rs](../../crates/voxid/src/backend/mod.rs#L144-L151) の `AudioBackend` トレイトには既存デバイスの表示名を更新するメソッドがなく、[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L36-L51) の `ShmArenaHeader` および `ShmSlotRegion` にもデバイス表示名や変更世代を共有するフィールドがない。
- [crates/voxid-hal-driver/src/lib.rs](../../crates/voxid-hal-driver/src/lib.rs#L24-L30) の `HalDriverState` は `MemoryAudioBackend` と `Option<ShmArena>` を保持するが、メタデータ同期機能を持たない。さらに、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L274-L276) の `initialize` は `AudioServerPlugInHostRef`（`host` 引数）を破棄しており、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L369-L386) の `get_property_data` は常に `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返すため、`kAudioObjectPropertyName` / `kAudioDevicePropertyDeviceNameCFString` に応答しない。
- [crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs#L25-L78) の `PipeWireBackend` は `MemoryAudioBackend` 上のスタブ実装であり、PipeWire デーモンへの仮想ノード登録および `node.description` / `node.nick` の更新処理は未実装である。
- [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L213-L232) には `CFStringGetLength` / `CFStringGetCString` による読み取りヘルパーが存在するが、HAL ドライバへのデバイス名同期経路は存在しない。

## 実装すること

### 1. `AudioBackend` トレイトと仮想デバイス判定の拡張

[crates/voxid/src/backend/mod.rs](../../crates/voxid/src/backend/mod.rs#L144-L151) の `AudioBackend` に、既存仮想デバイスの表示名を更新する `rename_device(&mut self, id: DeviceId, new_name: &str) -> Result<(), AudioBackendError>` を追加する。このメソッドは非リアルタイムの制御スレッドからのみ呼び出す。

OS 側デバイス名同期の対象は、`InputSourceKind::Virtual` および `OutputTargetKind::Virtual` のデバイスに限定する。`PhysicalDevice`、`Application`、`SystemAudio`、`LoopAudio`、`OneShotAudio` の名前変更では `VoxidConfig` 上の表示名のみを更新し、OS 側バックエンドへのリネーム要求は発行しない。

### 2. macOS CoreAudio HAL ドライバ（`Voxid.driver`）でのデバイス名同期

共有メモリ（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)）またはドライバ向け制御 IPC に、スロットごとの UTF-8 表示名（固定長バッファ）と原子的な世代番号（`AtomicU64`）を持つメタデータ領域を追加する。共有メモリレイアウトを変更する場合は `SHM_PROTOCOL_VERSION` を更新し、[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) の互換性検査と整合させる。

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L274-L276) の `VoxidHalDriverInstance` は、`initialize` で受け取る `AudioServerPlugInHostRef` を保持する。また、`get_property_data` および `get_property_data_size` / `has_property` が `kAudioObjectPropertyName` と `kAudioDevicePropertyDeviceNameCFString` を処理し、現在のスロット表示名を `CFStringRef` として返すようにする。

名前変更を検知したドライバ側の非リアルタイム監視スレッドは、`AudioServerPlugInHostInterface::PropertiesChanged` を `kAudioObjectPropertyName` および `kAudioDevicePropertyDeviceNameCFString`（グローバルスコープ・メインエレメント）に対して発火する。これにより、OBS Studio や macOS システム設定が `coreaudiod` やアプリの再開を待たずに新しいデバイス名を認識する。なお、リアルタイム音声コールバック（`do_io_operation` / `process_io_block`）はメタデータ文字列やロックに一切触れない。

### 3. Linux PipeWire 仮想ノード（`crates/voxid-pipewire/`）の名前同期

[crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs) の `PipeWireBackend::rename_device` で、対象仮想ノード（入力は `Audio/Source`、出力は `Audio/Sink`）の `node.description` および `node.nick` を更新する。PipeWire の接続状態で動的プロパティ更新が不可能な場合は、同一の安定ノード識別子を保ったまま非オーディオスレッドで仮想ノードを安全に再登録する。

これにより、PipeWire ネイティブクライアントおよび PipeWire-Pulse 互換クライアント（OBS Studio 等）へ新しいデバイス名が即時反映される。`process_audio_block` はリングバッファの読み書きのみを行い、文字列操作やロックを行わない。

### 4. エンジン / GUI / CLI 経路での非オーディオスレッド同期とエラー耐性

[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L148-L244) に `voxid devices rename` サブコマンドを追加する。`voxid devices rename` は `edit::rename_device` で `config.toml` を更新した後、稼働中のエンジンへ `IpcRequest::ReloadConfig` を送信する。

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1760-L1772) の `Bridge::rename_device`、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L473-L506) の `EngineRuntime::reload_config`、および [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L471) のリロード経路では、設定適用後に非オーディオスレッドで各仮想デバイスの表示名を OS バックエンドへ同期する。

OS 側同期が失敗した場合（例: HAL ドライバ未インストール、プロトコル不一致、PipeWire デーモン未接続）でも、保存済みの `VoxidConfig` とエンジン内部状態の整合性はロールバックせず維持する。同期失敗は呼び出し元へ警告または非致命的エラーとして通知し、音声処理を停止させない。

## 実装しないこと

- 物理デバイス、`Application`、`SystemAudio`、`LoopAudio`、`OneShotAudio` に対する OS 側デバイス名の書き換え。
- `do_io_operation`・`process_io_block`・`process_audio_block` などリアルタイムオーディオスレッド上での文字列生成、ヒープアロケーション、ロック取得、および `PropertiesChanged` 呼び出し。
- 仮想デバイスの安定識別子（`VoxidConfig` の `id` や CoreAudio の `kAudioDevicePropertyDeviceUID`）の変更。

## 型とデータ構造

[crates/voxid/src/backend/mod.rs](../../crates/voxid/src/backend/mod.rs#L144-L151) の `AudioBackend` に次のメソッドを追加する。

```rust
pub trait AudioBackend: Send {
    // 既存メソッド...
    fn rename_device(&mut self, id: DeviceId, new_name: &str) -> Result<(), AudioBackendError>;
}
```

共有メモリ経由で仮想デバイス名を伝達するスロットメタデータの基本構造を以下に示す（固定長 UTF-8 と原子的世代番号により非リアルタイム側のみで読み書きする）。

```rust
pub const SHM_DEVICE_NAME_MAX_BYTES: usize = 128;

#[repr(C)]
pub struct ShmDeviceNameSlot {
    pub generation: AtomicU64,
    pub name_len: AtomicU32,
    pub name_utf8: [u8; SHM_DEVICE_NAME_MAX_BYTES],
}
```

## CLI の呼び出しとヘルプ

[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs) の `DevicesCommand` に `Rename` サブコマンドを追加する。

```text
voxid devices rename --id <ID> [--kind <input|output>] --name <NAME>
```

実行例:

```text
$ voxid devices rename --id mic-virtual --kind input --name "Main Mic"
Renamed input device `mic-virtual` to "Main Mic"
```

`voxid devices rename --help` の出力:

```text
Rename a configured device

Usage: voxid devices rename [OPTIONS] --id <ID> --name <NAME>

Options:
      --id <ID>        Device id
      --kind <KIND>    Device kind when id is ambiguous [possible values: input, output]
      --name <NAME>    New display name
  -h, --help           Print help
```

## 不変条件

- `I1`: 仮想入出力デバイス（`InputSourceKind::Virtual` / `OutputTargetKind::Virtual`）の名前を空でない文字列へ変更したとき、非オーディオスレッドで OS 側バックエンドへ名前同期が実行され、成功時は `VoxidConfig` の `name` と OS 側の表示名（macOS CoreAudio プロパティおよび Linux PipeWire `node.description` / `node.nick`）が一致し、かつデバイス `id`（および UID）は不変に保たれる。
- `I2`: 仮想デバイス名の同期および OS 通知処理（`PropertiesChanged` や PipeWire ノード更新）はリアルタイムオーディオスレッド（`do_io_operation` / `process_io_block` / `process_audio_block`）上で実行されず、オーディオスレッドのゼロアロケーション・非ブロッキング性が維持される。
- `I3`: OS 側デバイス名同期が失敗した場合（ドライバ未インストール、PipeWire 未接続、IPC 失敗等）でも、`VoxidConfig` の保存とエンジン内部状態の整合性は維持され、同期失敗の警告またはエラーが呼び出し元へ通知される。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空または空白のみの名前（`""` / `"   "`） | `EditError::EmptyName` で拒否され、`VoxidConfig` と OS 側は変更されない | `I1, I3` |
| 仮想入出力デバイスを `"Main Mic"` へ変更（バックエンド接続済み） | `VoxidConfig` と OS 側表示名が `"Main Mic"` に一致し、`id` は不変でオーディオコールバックは非ブロッキングのまま動作する | `I1, I2` |
| 非仮想デバイス（`PhysicalDevice` / `Application` / `SystemAudio` / `LoopAudio` / `OneShotAudio`）の名称変更 | `VoxidConfig` の表示名のみ更新され、OS 側仮想デバイス名同期はスキップされる | `I1` |
| 固定長上限（`SHM_DEVICE_NAME_MAX_BYTES`）を超える長い名前 | UTF-8 文字境界で安全に切り詰め（または拒否）され、バッファ境界外アクセスやパニックを起こさない | `I1, I3` |
| OS バックエンド未接続またはドライバ未インストール時の仮想デバイス名称変更 | `VoxidConfig` の保存とエンジン内部状態は維持され、OS 同期失敗の警告が通知される | `I3` |

## 受けいれ条件

- `A1`: `AudioBackend::rename_device` が定義され、`MemoryAudioBackend`、`HalDriverState`、および `PipeWireBackend` でデバイス名の更新と `list_devices` への反映がテストで確認できる。
- `A2`: macOS `Voxid.driver` のプロパティディスパッチ（`kAudioObjectPropertyName` / `kAudioDevicePropertyDeviceNameCFString`）および `PropertiesChanged` 通知、ならびに Linux PipeWire 仮想ノードの `node.description` / `node.nick` 更新が実装され、リアルタイムオーディオ経路にアロケーションやロックが追加されない。
- `A3`: `Bridge::rename_device`、`voxid devices rename`、および `IpcRequest::ReloadConfig` 経路で非オーディオスレッド同期と失敗時の警告通知および `VoxidConfig` 整合性維持が自動テストで検証される。

## テスト設計

- 単体・結合テスト:
  - `adr0050_i1_rename_syncs_virtual_device_name_and_preserves_id`: モックまたはメモリバックエンド上で仮想デバイスのリネーム後に `list_devices()` の表示名が一致し `id` が不変であること、および非仮想デバイスではバックエンドの `rename_device` が呼ばれないことを検証する。
  - `adr0050_i1_utf8_name_truncation_respects_char_boundary`: `SHM_DEVICE_NAME_MAX_BYTES` を超えるマルチバイト UTF-8 文字列を渡しても境界外アクセスや不正な UTF-8 にならず安全に処理されることを検証する。
  - `adr0050_i2_realtime_audio_callback_does_not_alloc_or_lock_during_rename`: 名前更新と並行して `process_io_block` / `process_audio_block` を実行し、ゼロアロケーション・非ブロッキングで音声フレームを処理できることを検証する。
  - `adr0050_i3_backend_sync_failure_preserves_config_and_reports_warning`: バックエンドが `BackendUnavailable` または `IpcError` を返した際に、`VoxidConfig` とエンジン内部名が更新されたまま維持され、警告/エラーが返ることを検証する。
- 手動確認（実機）:
  - macOS 上で `Voxid.driver` をロードした状態で voxid から仮想デバイス名を変更し、OBS Studio および macOS「システム設定 > サウンド」で再起動なしに表示名が切り替わることを確認する（`A2`）。
  - Linux PipeWire 環境で `voxid run` 起動中に仮想デバイス名を変更し、`pw-cli ls Node` / `pactl list` および OBS Studio で `node.description` / `node.nick` が更新されることを確認する（`A2`）。

## トレードオフ

- 共有メモリ（`ShmArena`）へ固定長メタデータ領域を追加する方式は、`coreaudiod` サンドボックス内でもファイル I/O や新規ソケット接続を増やさずに済む利点がある一方、`SHM_PROTOCOL_VERSION` の更新とインストール済み `Voxid.driver` の再インストールが必要になる。
- 共有メモリではなく設定ファイル監視や別 IPC を用いる方式は `SHM_PROTOCOL_VERSION` を維持できるが、`coreaudiod` 側のサンドボックス権限やファイル監視遅延の影響を受けやすい。本 ADR では、既存の共有メモリ基盤を拡張し非リアルタイム監視スレッドから `PropertiesChanged` を発火する構成を第一選択とする。

## 参考文献

- [ADR 0002: 仮想オーディオデバイスバックエンド](0002-virtual-audio-device-backend.md)
- [ADR 0008: ネイティブドライバのインストールと権限](0008-native-driver-install-and-permissions.md)
- [ADR 0009: GUI・エンジン・メータリング統合](0009-gui-engine-and-metering-integration.md)
- [ADR 0012: GUI ドラッグ・グループ化・デバイスリネーム](0012-gui-drag-group-and-device-rename.md)
