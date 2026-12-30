# ADR 0106: 仮想入出力デバイスの macOS CoreAudio HAL ドライバおよび共有メモリ同期の統合

Status: superseded {"changes":[{"part":"実装すること / 2. エンジン側の `MacOsShmAudioBackend` 実装と自動接続（スロットの選び方）","by":["docs/adr/0288-pin-virtual-device-shared-memory-slots.md"],"kind":"supplement","note":"スロットを機器の id ごとに一度だけ決め、再起動の後も使う。"},{"part":"実装すること / 2. エンジン側の `MacOsShmAudioBackend` 実装と自動接続（ON/OFF の反映）","by":["docs/adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md"],"kind":"supplement","note":"ON はすぐに、OFF は 1 秒後に、有効の印へ反映する。"},{"part":"実装すること / 2. エンジン側の `MacOsShmAudioBackend` 実装と自動接続（起動のときの初期化）","by":["docs/adr/0292-keep-ring-positions-across-daemon-starts.md"],"kind":"supplement","note":"使える共有メモリが既にあれば、位置を戻さずに引き継ぐ。"}]}

## 文脈

利用者が `voxid` で仮想入力デバイス（`InputSourceKind::Virtual`）または仮想出力デバイス（`OutputTargetKind::Virtual`）を作成しても、macOS の「システム設定 > サウンド」および OBS Studio などの外部アプリケーションにそのデバイスが表示されない事象が発生している。

[ADR 0002](0002-virtual-audio-device-backend.md) は `Voxid.driver` と共有メモリ（`ShmArena`）による仮想デバイス公開を定め、[ADR 0050](0050-sync-virtual-device-name-to-os.md) は共有メモリ経由のデバイス名同期を定めた。
しかし、エンジンと共有メモリの接続、異なるユーザー間で動く `coreaudiod` との共有メモリ共有、および CoreAudio HAL ドライバ側のオブジェクト公開とプロパティ応答が未完成のまま残っている。

そのため本 ADR では、作成した仮想入出力デバイスが macOS のシステム設定および外部アプリへ動的に反映され、追加、削除、名前変更、および音声入出力が一貫して動作するよう、エンジン、共有メモリ、および HAL ドライバ間の統合仕様を定める。

## 調査した事項

`main`（コミット `bf7d054`）の `voxid`、`voxid-gui`、`voxid-cli`、および `voxid-hal-driver` を調査し、仮想デバイスが macOS に反映されない原因として以下の事実を確認した。

### 1. エンジン、GUI、および CLI が共有メモリバックエンドを接続していない

- `AudioEngineRuntime::new_in_process`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L266)）は `virtual_backend: None` で初期化され、`sync_virtual_device_names_to_backend`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L648-L650)）は `self.virtual_backend.is_none()` の場合に即座にリターンする。
- `GuiEngineBridge::new`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L363-L364)）および `voxid run` の `run_daemon`（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L129)）のいずれも、`attach_virtual_backend` を呼び出していない。`attach_virtual_backend` の呼び出し箇所は結合テスト（[crates/voxid/tests/adr0050_virtual_device_name_sync.rs](../../crates/voxid/tests/adr0050_virtual_device_name_sync.rs#L74)）のみに存在する。
- `ShmArena::create_or_open`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L249-L296)）を呼び出して `AudioBackend` トレイトを実装するバックエンド構造体はプロダクションコードに存在しない。

### 2. 共有メモリの権限、命名、および存在状態が別プロセス共有に対応していない

- `ShmArena::create_or_open`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L258-L262)）は `libc::S_IRUSR | libc::S_IWUSR`（`0600`）で `shm_open` を実行する。macOS の `coreaudiod` は `_coreaudiod` ユーザーで動作し、`voxid` 本体はログインユーザーで動作するため、`0600` ではドライバ側の `ShmArena::open_existing`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L308)）が `O_RDWR` で開けず権限エラーになる。
- `shm_name_for_uid`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L116-L118)）はログインユーザーの UID に依存した名前 `/voxid-shm-{uid}-v1` を生成するため、別 UID で動作する `_coreaudiod` 側から対象名を決定できない。
- `ShmDeviceNameSlot`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L57-L61)）は `generation`、`name_len`、`name_utf8` のみを持ち、スロットが「登録済み（OS へ公開すべき状態）」か「削除済みまたは未使用」かを表す状態フラグを持たない。また、`SharedRingHeader::active`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L147)）も初期化時に `false` が設定された後は更新されない。

### 3. HAL ドライバが共有メモリへ自動接続せず CoreAudio 必須プロパティを実装していない

- `initialize`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L481-L511)）は `voxid-hal-name-monitor` スレッドを起動して `poll_shm_names_once` を 50 ms 周期で呼ぶが、`attach_shm_monitor`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L416-L440)）および `HalDriverState::attach_shm`（[crates/voxid-hal-driver/src/lib.rs](../../crates/voxid-hal-driver/src/lib.rs#L60-L70)）を呼び出す箇所がプロダクション経路にない。そのため `non_rt.shm_arena` と `state.shm_arena` は常に `None` のままである。
- `has_property`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L560-L584)）、`get_property_data_size`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L601-L632)）、および `get_property_data`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L634-L704)）は `kAudioObjectPropertyName` と `kAudioDevicePropertyDeviceNameCFString`（`lnam`）のみに応答し、その他のプロパティにはすべて `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返す。CoreAudio がデバイスとストリームを認識するための `kAudioPlugInPropertyDeviceList`（`dev#`）、`kAudioObjectPropertyOwnedObjects`（`ownd`）、`kAudioDevicePropertyStreams`（`stm#`）、`kAudioDevicePropertyDeviceUID`（`uid `）、`kAudioStreamPropertyVirtualFormat`（`sfmt`）等は未実装である。
- `notify_properties_changed`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L382-L409)）はデバイス名プロパティのみを通知し、デバイスの追加および削除時にプラグインオブジェクトへ `kAudioPlugInPropertyDeviceList` と `kAudioObjectPropertyOwnedObjects` の変更通知を送らない。
- `poll_shm_updates`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L259-L263)）は入力スロット 0 に対して `object_id = 1` を割り当てているが、`K_AUDIO_OBJECT_PLUGIN_OBJECT` も `1`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L38)）であるため、プラグインオブジェクトと最初の入力デバイスの ID が衝突している。

## 実装すること

### 1. 共有メモリプロトコルとクロスユーザー共有の拡張

`SHM_PROTOCOL_VERSION`（[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L16)）および `scripts/macos/build-driver-bundle.sh` の `VoxidShmProtocolVersion` を `2` から `3` へ更新する。
これにより、旧版の `Voxid.driver` が導入された環境では [ADR 0008](0008-native-driver-install-and-permissions.md) に従ってプロトコル不一致として検出される。

共有メモリの標準名として、macOS の `shm_open` 上限（31 バイト未満）を満たす固定名定数 `SHM_ARENA_NAME`（`"/voxid-shm-v1"`）を [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) に追加する。
既存の `shm_name_for_uid` およびテスト用の任意名指定インタフェースは維持し、自動テストが互いに干渉しないようにする。

`ShmArena::create_or_open` は `shm_open` に `0o666` を指定した上で、作成に成功したファイルディスクリプタへ `libc::fchmod(fd, 0o666)` を実行する。
これにより、プロセスの `umask` によらず `_coreaudiod` ユーザーが `ShmArena::open_existing`（`O_RDWR`）で共有メモリへ接続できるようにする。
なお、既存の共有メモリを他ユーザーが所有していて `fchmod` が `EPERM` になった場合は無視せず、`AudioBackendError::PermissionDenied` を返す。

`ShmDeviceNameSlot`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L57-L61)）を拡張し、スロットが現在 OS へ公開すべき登録済みデバイスかを示す `present: AtomicBool` と、有効状態を示す `enabled: AtomicBool` を追加する。
`write_device_meta(&mut self, present: bool, enabled: bool, name: &str)` は奇数世代を書き込んでから `present`、`enabled`、`name_len`、`name_utf8` を更新し、最後に偶数世代を書き込むことで非リアルタイム読取側の一貫したスナップショット取得を保証する。

### 2. エンジン側の `MacOsShmAudioBackend` 実装と自動接続

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)（または専用モジュール `crates/voxid/src/backend/macos_shm.rs`）に `AudioBackend` トレイトを実装する `MacOsShmAudioBackend` を追加する。
`MacOsShmAudioBackend` は `ShmArena::create_or_open(name)` と `initialize_arena(SHM_PROTOCOL_VERSION, std::process::id())` を行い、最大入力 32 スロットと最大出力 32 スロットの登録状態を管理する。

`add_device`、`remove_device`、`rename_device`、および `set_device_enabled` は、対象スロットの `ShmDeviceNameSlot` の世代と `present`、`enabled`、`name` を更新し、あわせて `ShmSlotRegion::header.active` を更新する。
`Drop` 実装では `header_mut().peer_alive.store(false, Ordering::Release)` を実行し、エンジン終了時にドライバ側が無音へ縮退できるようにする。

`GuiEngineBridge::new`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L363-L364)、`RuntimeMode::EmbeddedInGui` 経路）および `run_daemon`（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L129)、`RuntimeMode::HeadlessDaemon` 経路）は、macOS 上での起動時に `MacOsShmAudioBackend::open_default()` を生成して `runtime.attach_virtual_backend(...)` を呼び出す。
接続に失敗した場合（権限エラーや `shm_open` 失敗など）は [ADR 0050](0050-sync-virtual-device-name-to-os.md) `I3` に従いエンジン起動を停止せず、`backend_warnings` へ警告を記録して動作を継続する。

### 3. macOS HAL ドライバの共有メモリ自動接続と CoreAudio オブジェクト公開

`VoxidHalDriverInstance` の非リアルタイム監視スレッド（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L498-L506)）は、`non_rt.shm_arena` が未接続の場合に 500 ms 周期で `ShmArena::open_existing(SHM_ARENA_NAME)` を試みる。
ヘッダの `magic == SHM_ARENA_MAGIC` および `protocol_version == SHM_PROTOCOL_VERSION` を確認して接続に成功した後は、50 ms 周期で全 64 スロットの世代を監視する。
また、`engine_pid` が変化した場合や `peer_alive` が偽になった後に再び真になった場合も、全スロットの `observed_generations` をリセットして再同期する。

`AudioObjectID` の衝突を防ぐため、各オブジェクト種別の ID 空間を以下のとおり互いに素な範囲に固定する。

| オブジェクト種別 | `AudioObjectID` 範囲 | 備考 |
| --- | --- | --- |
| プラグインオブジェクト | `1` | `K_AUDIO_OBJECT_PLUGIN_OBJECT` |
| 仮想入力デバイス（`voxid` 入力） | `100..=131` | スロット `0..32` に対応（`100 + slot`） |
| 仮想入力ストリーム | `200..=231` | 仮想入力デバイスのストリーム（`200 + slot`） |
| 仮想出力デバイス（`voxid` 出力） | `1000..=1031` | スロット `32..64` に対応（`1000 + (slot - 32)`） |
| 仮想出力ストリーム | `1100..=1131` | 仮想出力デバイスのストリーム（`1100 + (slot - 32)`） |

CoreAudio のプロパティディスパッチ（`has_property`、`get_property_data_size`、`get_property_data`、および `is_property_settable`）を拡張し、プラグインオブジェクト、デバイスオブジェクト、およびストリームオブジェクトが以下の必須プロパティに応答するようにする。

- **プラグインオブジェクト（ID `1`）**: `kAudioObjectPropertyBaseClass`、`kAudioObjectPropertyClass`（`'aplg'`）、`kAudioObjectPropertyName`（`"Voxid"`）、`kAudioPlugInPropertyDeviceList`（`dev#`）、`kAudioObjectPropertyOwnedObjects`（`ownd`）、`kAudioPlugInPropertyTranslateUIDToDevice`（`uidd`）、および `kAudioPlugInPropertyResourceBundle`（`rsrc`）。`dev#` と `ownd` は現在 `present == true` のデバイス ID のみを返す。
- **デバイスオブジェクト**: `kAudioObjectPropertyBaseClass`、`kAudioObjectPropertyClass`（`'adev'`）、`kAudioObjectPropertyOwner`（`1`）、`kAudioObjectPropertyOwnedObjects`（対応ストリーム ID のみ）、`kAudioObjectPropertyName` / `kAudioDevicePropertyDeviceNameCFString`、`kAudioDevicePropertyDeviceUID`（`"voxid-in-{slot}"` / `"voxid-out-{slot}"`）、`kAudioDevicePropertyModelUID`、および `kAudioDevicePropertyManufacturer`（`"voxid"`）。加えて、`kAudioDevicePropertyTransportType`（`kAudioDeviceTransportTypeVirtual`）、`kAudioDevicePropertyDeviceIsAlive`（`1`）、`kAudioDevicePropertyDeviceIsRunning`、`kAudioDevicePropertyDeviceCanBeDefaultDevice`、`kAudioDevicePropertyDeviceCanBeDefaultSystemDevice`、`kAudioDevicePropertyStreams`、`kAudioDevicePropertyStreamConfiguration`、`kAudioDevicePropertyNominalSampleRate`（`48000.0`）、`kAudioDevicePropertyAvailableNominalSampleRates`（`48000.0..=48000.0`）、`kAudioDevicePropertySafetyOffset`、`kAudioDevicePropertyLatency`、`kAudioDevicePropertyBufferFrameSize`、`kAudioDevicePropertyBufferFrameSizeRange`、`kAudioDevicePropertyZeroTimeStampPeriod`、および `kAudioDevicePropertyClockDomain` を返す。
- **ストリームオブジェクト**: `kAudioObjectPropertyBaseClass`、`kAudioObjectPropertyClass`（`'astr'`）、`kAudioObjectPropertyOwner`（親デバイス ID）、`kAudioStreamPropertyIsActive`（`1`）、`kAudioStreamPropertyDirection`、`kAudioStreamPropertyTerminalType`、`kAudioStreamPropertyStartingChannel`（`1`）、`kAudioStreamPropertyLatency`、`kAudioStreamPropertyVirtualFormat`、`kAudioStreamPropertyPhysicalFormat`、`kAudioStreamPropertyAvailableVirtualFormats`、および `kAudioStreamPropertyAvailablePhysicalFormats`（48 kHz、2 チャンネル、および 32-bit float インターリーブ）。

ここで、ストリーム方向 `kAudioStreamPropertyDirection` は CoreAudio 側の入出力（外部アプリから見た向き）を表す。
`voxid` の仮想出力デバイス（`OutputTargetKind::Virtual`）は OBS Studio や macOS システム設定の「入力（マイク）」として音声を供給するため `kAudioStreamPropertyDirection = 1`（Input）を返し、`voxid` の仮想入力デバイス（`InputSourceKind::Virtual`）は外部アプリやシステム設定の「出力（スピーカー）」として音声を受け取るため `kAudioStreamPropertyDirection = 0`（Output）を返す。

監視スレッドがスロットの `present` の変化（追加または削除）を検知したときは、`K_AUDIO_OBJECT_PLUGIN_OBJECT` に対して `kAudioPlugInPropertyDeviceList` と `kAudioObjectPropertyOwnedObjects` の `PropertiesChanged` を発火する。
`present == true` のまま表示名が変化したときは、対象デバイスの `AudioObjectID` に対して `kAudioObjectPropertyName` と `kAudioDevicePropertyDeviceNameCFString` の `PropertiesChanged` を発火する。

リアルタイム音声コールバック `do_io_operation`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L785-L811)）は、`non_rt` の `Mutex` を一切取得せず、非リアルタイム側が更新するロックフリーの共有メモリスロット参照とアトミック操作のみを用いて音声フレームを読み書きする。

## 実装しないこと

- Windows 向け WDK ドライバおよび Linux PipeWire ノード登録の実機接続（Linux PipeWire は別 ADR で扱う）。
- 48 kHz ステレオ以外のフォーマット（モノラル、マルチチャンネル、可変サンプリングレート）の公開。
- ハードウェアボリュームおよびミュートの CoreAudio コントロールオブジェクト（`kAudioLevelControlClassID` / `kAudioMuteControlClassID`）の実装。

## 型とデータ構造

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) の `ShmDeviceNameSlot` と `SHM_ARENA_NAME` を以下の形に拡張する。

```rust
/// macOS `shm_open` の 31 バイト未満制限を満たす標準共有メモリ名。
pub const SHM_ARENA_NAME: &str = "/voxid-shm-v1";

/// 非リアルタイム制御スレッド間で仮想デバイスの存在、有効状態、および表示名を同期するスロット。
#[repr(C)]
pub struct ShmDeviceNameSlot {
    pub generation: AtomicU64,
    pub present: AtomicBool,
    pub enabled: AtomicBool,
    pub _pad: [u8; 2],
    pub name_len: AtomicU32,
    pub name_utf8: [u8; SHM_DEVICE_NAME_MAX_BYTES],
}
```

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) に追加する `MacOsShmAudioBackend` の基本構造は以下のとおりである。

```rust
#[cfg(unix)]
pub struct MacOsShmAudioBackend {
    arena: ShmArena,
    slots: [Option<(DeviceDirection, DeviceId, String, bool)>; SHM_ARENA_TOTAL_SLOTS],
}
```

## 不変条件

- `I1`: `MacOsShmAudioBackend` に仮想デバイスを追加、削除、または名前変更したとき、対応する `ShmDeviceNameSlot` の `generation` は偶数へ単調増加し、`present`、`enabled`、および `name_utf8` が操作後の状態と一致する。
- `I2`: `ShmArena::create_or_open` で作成された共有メモリの POSIX パーミッションは `0o666` であり、`umask` が `0o022` の環境でも別ユーザーが `ShmArena::open_existing`（`O_RDWR`）で開ける。
- `I3`: `Voxid.driver` のどの仮想入力、仮想出力、およびストリームの `AudioObjectID` も、`K_AUDIO_OBJECT_PLUGIN_OBJECT`（`1`）および他のオブジェクトと重複しない。
- `I4`: `Voxid.driver` の `kAudioPlugInPropertyDeviceList` と `kAudioObjectPropertyOwnedObjects`（スコープグローバル、オブジェクト `1`）は、`ShmArena` 上で `present == true` のスロットに対応する `AudioObjectID` のみを返し、削除されたスロット（`present == false`）を含めない。
- `I5`: `Voxid.driver` は、仮想出力デバイス（`OutputTargetKind::Virtual`）のストリームに対して `kAudioStreamPropertyDirection = 1`（CoreAudio Input）を、仮想入力デバイス（`InputSourceKind::Virtual`）のストリームに対して `kAudioStreamPropertyDirection = 0`（CoreAudio Output）を返す。
- `I6`: `Voxid.driver` の `do_io_operation` 実行中は、ヒープメモリの確保、解放、および `non_rt` を含むミューテックスの取得を行わない。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 登録デバイスが 0 件の初期状態 | `kAudioPlugInPropertyDeviceList` は空配列（サイズ 0）を返し、システムに仮想デバイスを公開しない | I3, I4 |
| 仮想入力 1 件と仮想出力 1 件を追加 | 入力デバイス（ID `100`、CoreAudio Output）と出力デバイス（ID `1000`、CoreAudio Input）が公開され、`1` と重複しない | I1, I3, I4, I5 |
| 入力 32 件と出力 32 件の上限まで追加し、33 件目を追加 | 32 件目までは公開され、33 件目は `CapacityExceeded` を返して既存スロットを壊さない | I1, I3, I4 |
| 登録済みデバイスをリネームし、続けて削除 | リネーム時は `lnam` 変更通知が発火し、削除時は `present == false` となって `dev#` 一覧から消える | I1, I4 |
| `umask 022` 環境で `ShmArena::create_or_open` を実行 | 作成された共有メモリのモードが `0o666` になり、`open_existing` が成功する | I2 |
| `ShmArena` 未作成の状態で `Voxid.driver` を `initialize` し、後からエンジンを起動 | `initialize` 時は 0 件のままエラーにならず、エンジン起動後に監視スレッドが自動接続してデバイス一覧を通知する | I4, I6 |
| `do_io_operation` 実行中に別スレッドからデバイス追加またはリネームを実行 | 音声コールバックのヒープ確保回数とミューテックス取得回数が 0 回である | I6 |

## 受けいれ条件

- `A1`: `MacOsShmAudioBackend` が `ShmArena::create_or_open` を通じて仮想デバイスの追加、削除、名前変更、有効無効切り替えを共有メモリへ書き出し、`GuiEngineBridge::new` および `voxid run` 起動時に macOS 環境で自動接続されること。
- `A2`: `Voxid.driver` の監視スレッドが `SHM_ARENA_NAME` へ自動接続し、`kAudioPlugInPropertyDeviceList`、`kAudioObjectPropertyOwnedObjects`、およびデバイスとストリームの必須プロパティに応答し、追加、削除、および名前変更に応じて `PropertiesChanged` を発火すること。
- `A3`: macOS 実機に `Voxid.driver` を導入した状態で `voxid-gui` または `voxid run` から仮想入力および仮想出力を作成、リネーム、削除したとき、macOS「システム設定 > サウンド」および Audio MIDI 設定に即座に反映されること。

## テスト設計

不変条件 `I1` から `I6` および受けいれ条件 `A1`、`A2` は、root 権限を使わない自動テストとして実装する。

- `adr0106_i1_shm_backend_syncs_add_rename_remove_and_generations`: `MacOsShmAudioBackend` 上で追加、リネーム、無効化、削除を行い、対応する `ShmDeviceNameSlot` の `present`、`enabled`、`name_utf8`、`generation`、および `SharedRingHeader::active` が期待どおりに更新されることを検証する。
- `adr0106_i2_shm_create_sets_0666_permissions`: `umask` を設定した状態で `ShmArena::create_or_open` を呼び出し、`fstat` で確認したモードの下位 9 ビットが `0o666` であることを検証する。
- `adr0106_i3_i4_i5_hal_plugin_exposes_distinct_ids_and_directions`: 仮想入力と仮想出力を共有メモリへ登録した状態で `voxid_hal_plugin_factory` インスタンスの `kAudioPlugInPropertyDeviceList`、`kAudioObjectPropertyOwnedObjects`、`kAudioDevicePropertyDeviceUID`、および `kAudioStreamPropertyDirection` を呼び出し、ID 重複がないことと削除後に一覧から消えることを検証する。
- `adr0106_a2_hal_monitor_auto_attaches_and_notifies_device_list`: `initialize` 後に後から `ShmArena` を作成してデバイスを追加、リネーム、および削除したとき、監視スレッドが自動接続し `kAudioPlugInPropertyDeviceList` および `kAudioObjectPropertyName` に対する `PropertiesChanged` を発火することを検証する。
- `adr0106_i6_do_io_operation_zero_alloc_and_no_mutex`: `do_io_operation` 実行中のヒープ確保回数が 0 回であり、非リアルタイム側の `non_rt` ロック保持中もブロックしないことを検証する。

macOS 実機に依存する受けいれ条件 `A3` は、以下の手順で人が確認する。

1. `A3`（macOS 実機確認）: `SHM_PROTOCOL_VERSION = 3` でビルドした `Voxid.driver` を `sudo voxid driver install --bundle <PATH>` で導入し、`voxid-gui` または `voxid run` を起動して仮想出力および仮想入力を作成、リネーム、および削除し、macOS「システム設定 > サウンド」および Audio MIDI 設定へ反映されることを確かめる。

## トレードオフ

- 共有メモリ名を固定の `SHM_ARENA_NAME`（`"/voxid-shm-v1"`）としパーミッションを `0o666` にする設計は、同一マシン上で複数ユーザーが同時に `voxid` を起動する環境では共有メモリが競合する。しかし、macOS の `coreaudiod`（`_coreaudiod` ユーザー）がログインユーザーの UID を直接知る標準的な手段がなく、デスクトップ用途では単一のコンソールユーザーが利用するため、単純さと確実性を優先して固定名と `0o666` を採る。
- 共有メモリのスロット数を入力 32、出力 32 の固定配列のままとし `present` フラグで公開デバイスを切り替える方式は、33 個以上の仮想デバイスを扱えない制約を残す。その代わり、[ADR 0002](0002-virtual-audio-device-backend.md) が要求するリアルタイムコールバックのゼロアロケーションとロックフリー性を損なわずに動的追加と削除を実現できる。

## 参考文献

- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0008: ネイティブ仮想音声コンポーネントの導入、更新、削除とマイクの権限](0008-native-driver-install-and-permissions.md)
- [ADR 0050: 仮想入出力デバイス名の OS（CoreAudio HAL / PipeWire）同期](0050-sync-virtual-device-name-to-os.md)
- Apple Inc., Audio Server Plug-In (`AudioServerPlugIn.h`), Apple Developer Documentation, https://developer.apple.com/documentation/coreaudio
