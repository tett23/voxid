# ADR 0113: ドライバ更新後の音声ドライバ再起動と macOS CoreAudio HAL 仮想入出力認識の修正

Status: accepted

## 文脈

voxid でドライバの更新を実行した直後に GUI の波形表示が停止する事象と、macOS のシステム設定および外部アプリケーションが `Voxid.driver` の仮想入出力デバイスを認識しない事象が報告された。
前者は、ドライバ導入処理が `coreaudiod` を再起動した際に、GUI がインプロセスで保持する音声入出力ドライバを再起動していないことに起因する。
後者は、`Voxid.driver` のバンドル署名、COM インタフェース照合、CoreAudio プロパティ応答、および共有メモリ接続経路の欠陥に起因する。

本 ADR では、[ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) の波形非停止原則に従った非ブロッキングな `io_driver` 再起動経路を定める。
あわせて、[ADR 0106](0106-sync-virtual-devices-to-macos-hal-driver.md) で導入した `Voxid.driver` が macOS `coreaudiod` により確実にロードされ、仮想入出力デバイスとして列挙されるための修正仕様を定める。

## 調査した事項

`main` ブランチ（コミット `82ae6b2`）の関連コード、ビルドスクリプト、macOS SDK ヘッダ、および実機 `/Library/Audio/Plug-Ins/HAL/Voxid.driver` を調査し、以下の事実を確認した。

### 1. ドライバ更新後の波形フリーズ

`VoxidApp::apply_driver_install_outcome`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1844-L1868)）は、`GuiDriverInstallOutcome::Installed(_)` を受信した際に `preflight_status_message` と `last_error` を消去し、`self.refresh_preflight()` のみを呼び出している。
しかし、ドライバ導入を実行する `voxid driver install`（[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L245)、[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L648)）は `killall coreaudiod` で `coreaudiod` を再起動する。
そのため、GUI がインプロセスで保持している `GuiEngineBridge::io_driver`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L302)）の CoreAudio AUHAL 接続が無効化されたまま残り、波形バケットの供給が停止する。

一方で、`GuiEngineBridge` には既に非ブロッキングのドライバ再起動機構が実装されている。
`spawn_monitor_driver_restart`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2463-L2485)）は `io_driver` を `std::thread::spawn` 上のワーカースレッドへ移して `AudioIoDriver::stop` と `start_driver_with_fallback` を実行し、`tick_ui()` 内の `poll_monitor_device_switch`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2424-L2460)）が結果を回収して `io_driver` と `AudioGraph` を復元する。

### 2. `Voxid.driver` バンドル署名の欠如

`scripts/macos/build-driver-bundle.sh`（[scripts/macos/build-driver-bundle.sh](../../scripts/macos/build-driver-bundle.sh#L125-L128)）は `Voxid.driver` のディレクトリ構成と `Info.plist` を生成するが、`codesign` を実行していない。
実機に導入された `/Library/Audio/Plug-Ins/HAL/Voxid.driver` に対して `codesign -dvvv` を実行した結果、`Identifier=libvoxid_hal_driver.dylib`、`Signature=adhoc`、`Info.plist=not bound`、`Sealed Resources=none` と出力された。
比較として実機上の `ParrotAudioPlugin.driver` および `VBCable.driver` を確認したところ、いずれもバンドル単位で署名されており、`Info.plist` が署名にバインドされている。

### 3. COM インタフェースと CoreAudio プロパティの不整合

`crates/voxid-hal-driver/src/macos.rs` を macOS SDK の `AudioServerPlugIn.h` および `AudioHardwareBase.h` と照合した結果、以下の欠陥を確認した。

- **UUID 未照合**: `voxid_hal_plugin_factory`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L591-L606)）は `_type_uuid` を確認せず、`query_interface`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L608-L621)）は `_iid` を確認せずに無条件で `S_OK` を返す。
- **ワイルドカード要素の拒否**: `has_property`（1080 行目）、`get_property_data_size`（1209 行目）、および `get_property_data`（1388 行目）は `addr.element != 0` をすべて拒否しており、`AudioHardwareBase.h`（237 行目）が定義する `kAudioObjectPropertyElementWildcard`（`0xFFFFFFFF`）に応答しない。
- **Plugin の製造元プロパティ欠落**: `HalObjectKind::Plugin` に対するディスパッチ（1088〜1097 行目、1220〜1247 行目、1399〜1463 行目）に `kAudioObjectPropertyManufacturer`（`lmak`）がない。
- **Device の制御一覧と所有オブジェクトのスコープ不備**: `Device` に `kAudioObjectPropertyControlList`（`ctrl`）がなく、`kAudioObjectPropertyOwnedObjects`（`ownd`）が `SCOPE_GLOBAL` 以外を拒否している（1112 行目、1128 行目）。
- **`kAudioDevicePropertyStreamConfiguration` の空スコープ時サイズ不整合**: ストリームを持たないスコープに対して `get_property_data_size`（1294〜1299 行目）が `size_of::<UInt32>()`（4 バイト）を返し、`get_property_data`（1560 行目）が `write_u32(0, ...)` を返す。64-bit 環境の `AudioBufferList` は `mNumberBuffers`（`UInt32`）の直後に 8-byte 境界の `mBuffers` が配置されるため、構造体オフセットと一致しない。
- **`is_property_settable` の無条件成功**: `is_property_settable`（1181〜1194 行目）は存在しないプロパティに対しても `K_AUDIO_HARDWARE_NO_ERROR` を返す。
- **初期化時同期とタイムスタンプの固定値**: `initialize`（841〜883 行目）は初回同期を行わず、`get_zero_time_stamp`（1733〜1752 行目）は常に `sample_time = 0.0`、`host_time = 0`、`seed = 1` を返す。

### 4. 共有メモリ接続経路の限定と診断の欠如

`ShmArena::create_or_open`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L286)）および `ShmArena::open_existing`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L352)）は、POSIX `shm_open(SHM_ARENA_NAME, ...)` のみを呼び出している。
また、`poll_shm_names_once`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L797)）は `open_existing` の失敗理由を記録せずに無視するため、`coreaudiod` サンドボックス内で `shm_open` が拒否されても原因を観測できない。
なお、`coreaudiod` サンドボックスが実際に `shm_open("/voxid-shm-v1")` を拒否しているか否かは、特権プロセスのログまたは実機デバッグが未実施のため未確認である。

## 実装すること

### 1. ドライバ導入完了後の非ブロッキング `io_driver` 再起動

`GuiEngineBridge`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)）に `pub fn restart_io_driver_async(&mut self)` を追加する。
このメソッドは、`self.runtime.is_some()`（`EmbeddedInGui` モード）のときに `self.io_driver.take()` を行い、既存の `spawn_monitor_driver_restart` を呼び出してバックグラウンドスレッドで音声ドライバを停止および再起動する。
既に `monitor_switch_rx` が進行中の場合は `self.monitor_switch_pending_restart = true` を設定し、進行中の再起動完了後に連続して再起動する。
`AttachedClient` モードの場合は `IpcRequest::ReloadConfig` を送信してデーモン側の再構成を促す。

`VoxidApp::apply_driver_install_outcome`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1846-L1849)）の `GuiDriverInstallOutcome::Installed(_)` 分岐では、`self.bridge` に対して `restart_io_driver_async()` を呼び出す。
結果の回収と `AudioGraph` 復元は、既存の `tick_ui()` 内の `poll_monitor_device_switch` に委ねることで、メインスレッドをブロックせずに波形供給を再開する。

### 2. `Voxid.driver` のバンドル署名

`scripts/macos/build-driver-bundle.sh`（[scripts/macos/build-driver-bundle.sh](../../scripts/macos/build-driver-bundle.sh#L125-L128)）において、`$STAGING_DIR` を `$FINAL_DIR` へ移動する直前に `codesign --force --deep --sign - "$STAGING_DIR"` を実行する。
署名後、`codesign --verify --deep --strict "$STAGING_DIR"` で検証し、`Info.plist` がバンドルにバインドされていることを保証する。

### 3. 共有メモリのファイルバックドフォールバックと診断

`crates/voxid/src/backend/shm.rs` の `ShmArena` に、POSIX `shm_open` に加えてファイルバックド共有メモリ（`SHM_FILE_FALLBACK_PATH = "/tmp/voxid-shm-v1"`、`0o666`）を `mmap` する経路を追加する。
`MacOsShmAudioBackend::open_default()` は、まず `shm_open(SHM_ARENA_NAME)` を試行し、失敗した場合に `SHM_FILE_FALLBACK_PATH` でファイルバックド共有メモリを作成する。
`Voxid.driver` の `poll_shm_names_once` も同様に、`ShmArena::open_existing(SHM_ARENA_NAME)` が失敗した場合に `SHM_FILE_FALLBACK_PATH` からの接続を試行する。

また、`poll_shm_names_once`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L789-L821)）は、接続失敗時にエラー種別が変わった場合のみ診断ログを出力し、ログの洪水化を防ぎつつ失敗理由を観測可能にする。

### 4. `crates/voxid-hal-driver/src/macos.rs` の COM および CoreAudio プロパティ修正

`voxid_hal_plugin_factory` は `_type_uuid` を `K_AUDIO_SERVER_PLUGIN_TYPE_UUID`（`443ABAB8-E7B3-491A-B985-BEB9187030DB`）と照合し、不一致の場合はヌルポインタを返す。
`query_interface` は `_iid` を `I_UNKNOWN_UUID`（`00000000-0000-0000-C000-000000000046`）または `K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID`（`EEA5773D-CC43-49F1-8E00-8F96E7D23B17`）と照合し、不一致の場合は `E_NOINTERFACE` を返す。

プロパティディスパッチ（`has_property`、`is_property_settable`、`get_property_data_size`、`get_property_data`）は次のとおり修正する。

- `element` の判定を `addr.element == K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN || addr.element == K_AUDIO_OBJECT_PROPERTY_ELEMENT_WILDCARD`（`0xFFFF_FFFF`）に拡張する。
- `HalObjectKind::Plugin` に `kAudioObjectPropertyManufacturer`（`"voxid"`）を追加する。
- `Device` に `kAudioObjectPropertyControlList`（空の `AudioObjectID` 配列、サイズ 0）を追加する。
- `Device` の `kAudioObjectPropertyOwnedObjects` が `SCOPE_INPUT` および `SCOPE_OUTPUT` でも `device_has_stream_in_scope(slot, addr.scope)` に応じてストリーム ID または空配列を返すようにする。
- `Device` の `kAudioDevicePropertyStreamConfiguration` が空スコープ時に 0 バッファを表す `AudioBufferList` ヘッダサイズ（`offset_of!(AudioBufferList, m_buffers)` に相当するサイズ、0 埋め）を返すように修正する。
- `is_property_settable` が `has_property == 0` のプロパティに対して `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返すように修正する。
- `initialize` 内で非リアルタイムの初回 `poll_shm_names_once` 相当を実行し、起動時点で既に共有メモリが存在する場合は即座にデバイス一覧を公開する。
- `get_zero_time_stamp` が `mach_absolute_time()` と `mach_timebase_info`（またはホストクロック経過）に基づく単調増加のサンプル時刻とホスト時刻を返すように修正する。

## 実装しないこと

- 有償の Apple Developer ID 証明書によるコード署名および公証（Notarization）。
- XPC や Mach ポートを用いた新規 IPC 機構への全面移行。
- 48 kHz・2 チャンネル・32-bit float 以外のオーディオフォーマット対応。

## 型とデータ構造

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) および [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) に以下の定数を追加し、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) にメソッドを追加する。

```rust
// crates/voxid-hal-driver/src/macos.rs
pub const K_AUDIO_OBJECT_PROPERTY_ELEMENT_WILDCARD: UInt32 = 0xFFFF_FFFF;
pub const K_AUDIO_OBJECT_PROPERTY_CONTROL_LIST: UInt32 = u32::from_be_bytes(*b"ctrl");

pub const K_AUDIO_SERVER_PLUGIN_TYPE_UUID: [u8; 16] = [
    0x44, 0x3A, 0xBA, 0xB8, 0xE7, 0xB3, 0x49, 0x1A,
    0xB9, 0x85, 0xBE, 0xB9, 0x18, 0x70, 0x30, 0xDB,
];
pub const K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID: [u8; 16] = [
    0xEE, 0xA5, 0x77, 0x3D, 0xCC, 0x43, 0x49, 0xF1,
    0x8E, 0x00, 0x8F, 0x96, 0xE7, 0xD2, 0x3B, 0x17,
];
pub const I_UNKNOWN_UUID: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
```

```rust
// crates/voxid/src/backend/shm.rs
pub const SHM_FILE_FALLBACK_PATH: &str = "/tmp/voxid-shm-v1";
```

```rust
// crates/voxid-gui/src/bridge.rs
impl GuiEngineBridge {
    /// ドライバ導入または更新後に、メインスレッドをブロックせず `io_driver` を再起動する。
    pub fn restart_io_driver_async(&mut self);
}
```

## 不変条件

- `I1`: `apply_driver_install_outcome` が `GuiDriverInstallOutcome::Installed(_)` を受信したとき、`bridge.restart_io_driver_async()` が呼ばれ、`EmbeddedInGui` モードでは `io_driver` の再起動が完了した後に `AudioGraph` と `io_driver` が復元される。
- `I2`: `voxid_hal_plugin_factory` は `K_AUDIO_SERVER_PLUGIN_TYPE_UUID` 以外の UUID に対してヌルを返し、`query_interface` は `I_UNKNOWN_UUID` および `K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID` 以外の UUID に対して `E_NOINTERFACE` を返す。
- `I3`: `Voxid.driver` のプロパティディスパッチは、`K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN`（`0`）および `K_AUDIO_OBJECT_PROPERTY_ELEMENT_WILDCARD`（`0xFFFF_FFFF`）の両方に対して同一のプロパティ応答を返し、`has_property == 0` のプロパティに対する `is_property_settable` は `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返す。
- `I4`: `Device` の `kAudioDevicePropertyStreamConfiguration` は、ストリームが存在しないスコープに対して `mNumberBuffers = 0` を示す `AudioBufferList` ヘッダサイズとゼロ初期化データを返す。
- `I5`: `ShmArena` は POSIX `shm_open` が利用できない場合でも `SHM_FILE_FALLBACK_PATH`（ファイルバックド共有メモリ）を介して作成および接続できる。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Installed` 受信時に `io_driver` が稼働中 | `io_driver` を取り出して非同期再起動し、`poll_monitor_device_switch` 後に `io_driver` とグラフが戻る | I1 |
| `Installed` 受信時に既に別スレッドで再起動中 | `monitor_switch_pending_restart` が立ち、完了後に再起動が継続される | I1 |
| 未知の `type_uuid` でファクトリを呼ぶ | ヌルポインタを返し、インスタンスを生成しない | I2 |
| 未知の `iid` で `query_interface` を呼ぶ | `E_NOINTERFACE` を返し、`out` を変更しない | I2 |
| `element = 0xFFFF_FFFF` で `Plugin` の `lmak` を照会 | `has_property` が `1` を返し、`"voxid"` を取得できる | I3 |
| 未定義セレクタに対して `is_property_settable` を呼ぶ | `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返す | I3 |
| 入力デバイスに対して `SCOPE_INPUT` で `slay` を照会 | `mNumberBuffers = 0` の `AudioBufferList` ヘッダが返る | I4 |
| `shm_open` が失敗する環境で `ShmArena` を開く | `/tmp/voxid-shm-v1` 経由で読み書き共有できる | I5 |

## 受けいれ条件

- `A1`: `GuiEngineBridge::restart_io_driver_async` と `apply_driver_install_outcome` の結合テストが成功し、ドライバ導入完了後に `io_driver` と `AudioGraph` が非同期に再起動・復元されること。
- `A2`: `voxid-hal-driver` の単体テストで、UUID 照合、`kAudioObjectPropertyElementWildcard`、Plugin の `lmak`、Device の `ctrl` / `ownd` / 空スコープ `slay`、および `is_property_settable` のエラー応答がすべて検証されること。
- `A3`: `scripts/macos/build-driver-bundle.sh` が生成した `Voxid.driver` に対して `codesign --verify --deep --strict` が成功し、`codesign -dvvv` で `Info.plist` がバインドされていること。
- `A4`: macOS 実機に署名済み `Voxid.driver` を導入した状態で、`system_profiler SPAudioDataType` に `Voxid` 仮想入出力デバイスが表示され、GUI 上でドライバを更新しても波形表示が継続すること。

## テスト設計

不変条件 `I1`〜`I5` および受けいれ条件 `A1`〜`A3` は自動テストとして実装し、それぞれテスト名に `ADR 0113 I<番号>` または `ADR 0113 A<番号>` を含める。

- `crates/voxid-gui/tests/` に `adr0113_driver_update_reload.rs` を追加し、モックまたは実体 `GuiEngineBridge` で `apply_driver_install_outcome(Installed)` 後に `poll_monitor_device_switch` によって `io_driver` とグラフが復元されることを検証する（`I1`, `A1`）。
- `crates/voxid-hal-driver/tests/` に `adr0113_coreaudio_properties.rs` を追加し、`voxid_hal_plugin_factory` / `query_interface` の UUID 照合、ワイルドカード要素、`Plugin` の `lmak`、Device の `ctrl` / `ownd` / `slay`、`is_property_settable` のエラー返却を検証する（`I2`, `I3`, `I4`, `A2`）。
- `crates/voxid/tests/` にファイルバックド共有メモリの読み書き検証を追加する（`I5`）。
- `crates/voxid-hal-driver/tests/adr0009_shm_and_bundle.rs` を拡張し、`build-driver-bundle.sh` 実行後に `codesign --verify --deep --strict` が通ることを検証する（`A3`）。
- 実機確認（`A4`）では、ビルド・再インストール後に `system_profiler SPAudioDataType` で仮想デバイスの表示を確認し、GUI からドライバ更新を実行して波形が止まらないことを目視確認する。

## トレードオフ

ファイルバックド共有メモリ（`/tmp/voxid-shm-v1`）をフォールバックとして許容すると、POSIX `shm_open` のみを使う構成に比べて `/tmp` 上に共有ファイルが残る可能性がある。
しかし、`coreaudiod` サンドボックス下での到達性を確実に確保するためには、単一経路の失敗で沈黙するよりファイルバックド経路を備える方が現実的であり、将来の XPC 移行までの間の確実な回避策となる。

アドホックバンドル署名（`codesign --force --deep --sign -`）は公証済み Developer ID 署名ではないが、`Info.plist` をバンドルにバインドしてローカルの `coreaudiod` にプラグインを認識させる要件を外部証明書なしで満たせる。

## 参考文献

- Apple macOS SDK CoreAudio Headers: `AudioServerPlugIn.h`, `AudioHardwareBase.h`
- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0106: 仮想入出力デバイスの macOS CoreAudio HAL ドライバおよび共有メモリ同期の統合](0106-sync-virtual-devices-to-macos-hal-driver.md)
