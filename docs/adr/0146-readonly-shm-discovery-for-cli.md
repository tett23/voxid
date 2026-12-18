# ADR 0146: `voxid devices discover` の非破壊 read-only SHM 観測化

Status: accepted-pending

## 文脈

macOS 上で `voxid-gui` を起動した状態で `voxid devices discover` を実行すると、`virtual_backend macos-shm attached=true devices=0` と報告され、稼働中の共有メモリ（SHM）が破壊される事象が発生していた。
原因調査（[2026-12-18 実機調査レポート](../research/2026-12-18-virtual-device-not-exposed-to-os.md)）により、`voxid devices discover` が読み取り専用検査ではなく `MacOsShmAudioBackend::open_default()` を呼んでいることが判明した。

`MacOsShmAudioBackend::open_default()` は、`ShmArena::initialize_arena` で全スロットをゼロ初期化した上で空のプロセス内配列から `devices=0` を返し、`Drop` 時に `peer_alive = false` と全スロットの `active = false` を書き込む。
そのため、観測コマンドであるはずの `voxid devices discover` が、実行のたびに稼働中エンジンの仮想デバイス状態を破壊していた。

本 ADR では、`crates/voxid/src/backend/shm.rs` に非破壊 read-only SHM 検査 API を追加し、`voxid devices discover` をこの API へ切り替える。
あわせて、`driver_attached` の判定をハードコードの `true` から、`inspect_installed_bundle` と SHM ヘッダ（`peer_alive`、`magic`、およびプロトコル版）の検証に基づく判定へ改める。

## 調査した事項

`.worktrees/adr-proposals` の対象ソースコードを調査し、以下の 5 点を確認した。

- **`voxid devices discover` の SHM 破壊経路**: [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L964-L985) の `target_os = "macos"` 分岐は、`VOXID_TEST_SHM_FILE` 設定時は `MacOsShmAudioBackend::open_file(path)`、未設定時は `MacOsShmAudioBackend::open_default()` を呼び出す。
  結果が `Ok(_)` であれば常に `driver_attached: true` を返し、`backend.list_devices()` でデバイス一覧を取得する。
- **`open_default` の初期化と `Drop` 時の破壊**: [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L712-L741) の `MacOsShmAudioBackend::open_default`、`open_named`、および `open_file` はすべて `ShmArena::initialize_arena`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L614-L634)）を呼び出し、`header` と全 64 スロットの `slots` および `device_names` を初期化する。
  さらに、[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L874-L886) の `Drop for MacOsShmAudioBackend` は `peer_alive` を `false` に、全 64 スロットの `header.active` を `false` に書き換える。
- **`list_devices` が常に空を返す理由**: [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L858-L870) の `MacOsShmAudioBackend::list_devices` はプロセスローカルの `self.slots` のみを参照する。
  `open_named` と `open_file` は `self.slots` を `[None; 64]` で初期化するため、他プロセスが SHM へ書き込んだ仮想デバイスを観測できない。
- **既存の非破壊オープンとスロットメタデータ読み出し**: [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L535-L594) の `ShmArena::open_existing` と `ShmArena::open_existing_file` は既存 SHM を `initialize_arena` なしで `mmap` し、`Drop for ShmArena`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L686-L695)）は `libc::munmap` のみを行って SHM 内容を変更しない。
  また、[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L119-L145) の `ShmDeviceNameSlot::read_device_meta` は偶数世代の整合性を確認して `(generation, present, enabled, name)` を読み出せる。
- **HAL ドライババンドルの検査 API**: [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L139-L148) の `inspect_installed_bundle(hal_dir)` は `hal_dir/Voxid.driver` を読み取り専用で検査し、`DriverInstallState::Installed(DriverBundleInfo)` または `DriverInstallState::NotInstalled` を返す。
  CLI 側の `hal_dir` 解決は [crates/voxid-cli/src/driver_cmd.rs](../../crates/voxid-cli/src/driver_cmd.rs#L99-L104) が `VOXID_HAL_DIR` と既定の `HAL_PLUGIN_DIR` で行っている。

## 実装すること

### 1. 非破壊 read-only SHM 検査 API の追加

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) に、SHM を一切書き換えずに状態を観測する `ShmDiscoverySnapshot` と、`MacOsShmAudioBackend::inspect_arena`、`inspect_named`、`inspect_file`、および `inspect_default` を追加する。

`inspect_named` は `ShmArena::open_existing` を、`inspect_file` は `ShmArena::open_existing_file` を呼び出し、`inspect_default` は現在の環境に応じて `SHM_FILE_FALLBACK_PATH` と `SHM_ARENA_NAME` を順に開く。
いずれの関数も `initialize_arena` を呼ばず、`ShmArena` の `Drop` 時にも `munmap` 以外の操作を行わないため、`peer_alive` や `slots` を書き換えない。

`inspect_arena` はまず `arena.header()` から `magic`、`protocol_version`、`engine_pid`、および `peer_alive.load(Ordering::Acquire)` を読み取る。
`magic == SHM_ARENA_MAGIC` かつ `protocol_version == crate::driver::SHM_PROTOCOL_VERSION` であるときに `header_valid = true` とする。

`header_valid && peer_alive` が成り立つ場合にかぎり、`0..SHM_ARENA_TOTAL_SLOTS` の各 `device_name_slot(idx)` に対して `read_device_meta()` を呼び出す。
`present == true` のスロットは、`idx < SHM_ARENA_INPUT_SLOTS` を `DeviceDirection::Input`（`DeviceId(idx as u32)`）、`idx >= SHM_ARENA_INPUT_SLOTS` を `DeviceDirection::Output`（`DeviceId((idx - SHM_ARENA_INPUT_SLOTS) as u32)`）として `VirtualDeviceSpec` へ変換し、`devices` に格納する。

### 2. `voxid devices discover` の read-only 化と `driver_attached` 判定

[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L964-L985) の `target_os = "macos"` 分岐を、`MacOsShmAudioBackend::open_default()` および `open_file()` から `MacOsShmAudioBackend::inspect_default()` および `inspect_file(path)` へ置き換える。
`VOXID_TEST_SHM_FILE` が設定されている場合は `inspect_file(path)` を呼び出し、未設定の場合は `inspect_default()` を呼び出す。

あわせて、`VOXID_HAL_DIR`（未設定または空文字のときは `voxid::driver::HAL_PLUGIN_DIR`）から `hal_dir` を解決し、`voxid::driver::inspect_installed_bundle(&hal_dir)` でドライバのインストール状態とプロトコル版を確認する。
`driver_attached` は次の条件をすべて満たすときのみ `true` とし、それ以外は `false` とする。

- `inspect_installed_bundle(&hal_dir)` が `DriverInstallState::Installed(bundle)` を返し、かつ `bundle.protocol_version == voxid::driver::SHM_PROTOCOL_VERSION` であること。
- SHM 検査が `Ok(snapshot)` を返し、かつ `snapshot.header_valid && snapshot.peer_alive` であること。

SHM 検査が `Err(err)` を返した場合（エンジン未起動で SHM が存在しない場合など）も、`voxid devices discover` 自体は終了コード `0` で完了し、`driver_attached: false`、`devices: Vec::new()`、および `warning: Some(err.to_string())` を報告する。
SHM を開けたもののバンドル未導入、プロトコル不一致、または `peer_alive == false` 等で `driver_attached` が `false` となった場合は、理由を示すメッセージを `warning` に設定する。

## 実装しないこと

- `MacOsShmAudioBackend::open_default()` における `SHM_FILE_FALLBACK_PATH` の参照廃止や POSIX `/voxid-shm-v1` への経路統一（別 ADR で扱う）。
- `GuiEngineBridge` のテスト用隔離 SHM 誤判定の修正および `io_driver.set_virtual_shm_arena` の接続（別 ADR で扱う）。
- `voxid devices discover` の CLI 引数、`--json` 出力の JSON フィールド名、および平文タブ区切り出力形式の変更（[ADR 0121](0121-ci-verify-windows-linux-audio-devices.md) の契約を維持する）。

## 型とデータ構造

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) に次の構造体とメソッドを追加する。

```rust
/// Non-destructive read-only snapshot of an existing shared memory arena.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShmDiscoverySnapshot {
    pub header_valid: bool,
    pub peer_alive: bool,
    pub protocol_version: u32,
    pub engine_pid: u32,
    pub devices: Vec<VirtualDeviceSpec>,
}

impl MacOsShmAudioBackend {
    pub fn inspect_arena(arena: &ShmArena) -> ShmDiscoverySnapshot { /* ... */ }
    pub fn inspect_named(name: &str) -> Result<ShmDiscoverySnapshot, AudioBackendError> { /* ... */ }
    pub fn inspect_file(path: impl AsRef<std::path::Path>) -> Result<ShmDiscoverySnapshot, AudioBackendError> { /* ... */ }
    pub fn inspect_default() -> Result<ShmDiscoverySnapshot, AudioBackendError> { /* ... */ }
}
```

## 不変条件

- `I1`: `MacOsShmAudioBackend::inspect_file` および `inspect_default` は、呼び出し前後で対象 SHM の `ShmArenaHeader`（`magic`、`protocol_version`、`engine_pid`、`peer_alive`、`reserved`）および全 64 スロットの `slots` と `device_names` を 1 バイトも変更せず、`Drop` 時にも `peer_alive` や `active` を書き換えない。
- `I2`: `magic == SHM_ARENA_MAGIC`、`protocol_version == SHM_PROTOCOL_VERSION`、かつ `peer_alive == true` である SHM を `inspect_file` または `inspect_default` で観測したとき、`device_names` の `present == true` スロットが入力（`0..32`）および出力（`32..64`）の `VirtualDeviceSpec` として漏れなく返される。
- `I3`: `peer_alive == false`、`magic != SHM_ARENA_MAGIC`、または `protocol_version != SHM_PROTOCOL_VERSION` の SHM を観測したとき、`ShmDiscoverySnapshot::devices` は空であり、`driver_attached` は `false` となる。
- `I4`: macOS 版 `voxid devices discover` の `driver_attached` は、`inspect_installed_bundle` がプロトコル一致の `Installed` を返し、かつ SHM ヘッダの `magic`、プロトコル版、および `peer_alive` がすべて有効な場合にかぎり `true` となる。
- `I5`: 対象の SHM が存在しない状態で `voxid devices discover` を実行しても終了コード `0` で完了し、`driver_attached` が `false`、`devices` が空、かつ `warning` が非空文字列となる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `peer_alive == true` かつ入力 1 台と出力 2 台が登録された SHM を `inspect_file` で読む | `devices` が 3 台を返し、呼び出し前後で SHM の `header`、`slots`、および `device_names` が不変である | `I1, I2` |
| `peer_alive == false` の SHM を `inspect_file` で読む | `peer_alive == false` かつ `devices` が空となり、SHM 内容は不変である | `I1, I3` |
| `magic` または `protocol_version` が不一致の SHM を `inspect_file` で読む | `header_valid == false` かつ `devices` が空となる | `I3` |
| 一致する `Voxid.driver` バンドルと有効な SHM が揃った状態で `voxid devices discover --json` を実行する | `driver_attached == true` となり、登録デバイスが列挙され、SHM の `peer_alive` は `true` のまま残る | `I1, I2, I4` |
| `Voxid.driver` 未導入またはプロトコル不一致の状態で有効な SHM に対し `voxid devices discover --json` を実行する | `driver_attached == false` となり、理由が `warning` に出力される | `I4` |
| SHM ファイルが存在しないパスを `VOXID_TEST_SHM_FILE` に渡して `voxid devices discover --json` を実行する | 終了コード `0` で完了し、`driver_attached == false`、`devices == []`、および `warning` を返す | `I5` |

## 受けいれ条件

- `A1`: `crates/voxid` の結合テストで、`inspect_file` の非破壊性（ヘッダ、スロット、および `peer_alive` の不変性）と `device_names` スロットからの入出力デバイス復元が検証される。
- `A2`: `crates/voxid-cli` の結合テストで、`VOXID_TEST_SHM_FILE` と `VOXID_HAL_DIR` を用いて `voxid devices discover --json` が稼働中 SHM を破壊せず、`driver_attached` と `devices` を正しく返すことが検証される。
- `A3`: 既存の回帰テスト `adr0121_a3_cli_devices_discover_reports_os_and_virtual_devices` がパスする。
- `A4`: macOS 実機で `voxid-gui` 稼働中に `voxid devices discover` を実行したとき、SHM の `peer_alive` が `true` のまま維持され、登録済みの仮想デバイスが報告されることが確認される。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、不変条件および受けいれ条件の番号を含める。

- `crates/voxid/tests/adr0146_readonly_shm_discovery.rs` に以下のテストを追加する。
  - `adr0146_i1_a1_inspect_file_does_not_modify_header_or_peer_alive`: `MacOsShmAudioBackend::open_file` で仮想デバイスを登録した SHM に対し `inspect_file` を実行し、呼び出し前後で `ShmArenaHeader` の全フィールド、`peer_alive`、および `active` が変化しないことを検証する。
  - `adr0146_i2_a1_inspect_file_reads_present_input_and_output_slots`: 入力スロットと出力スロットに複数の仮想デバイス（有効と無効の両方）を登録した SHM から `inspect_file` が `id`、`direction`、`name`、および `enabled` を正確に復元することを検証する。
  - `adr0146_i3_a1_inspect_file_returns_empty_when_peer_dead_or_invalid_header`: `peer_alive == false`、`magic` 不一致、および `protocol_version` 不一致の 3 条件で `devices` が空になることを検証する。
- `crates/voxid-cli/tests/adr0146_cli_devices_discover.rs` に以下のテストを追加する。
  - `adr0146_i1_i2_i4_a2_discover_preserves_shm_and_reports_attached_when_bundle_and_shm_valid`: 一時 SHM ファイルとプロトコル一致のダミー `Voxid.driver` バンドルを `VOXID_TEST_SHM_FILE` と `VOXID_HAL_DIR` に与えて `voxid devices discover --json` を実行し、`driver_attached == true` と登録デバイスが返り、終了後も SHM の `peer_alive` が `true` であることを検証する。
  - `adr0146_i3_i4_a2_discover_reports_detached_when_bundle_missing_or_peer_dead`: バンドル未配置時および `peer_alive == false` 時に `driver_attached == false` と `warning` が出力されることを検証する。
  - `adr0146_i5_a2_a3_discover_succeeds_with_warning_when_shm_missing`: 存在しない SHM パスを指定して `voxid devices discover --json` が終了コード `0` で成功し、`driver_attached == false` と `devices == []` と `warning` を返すことを検証する。
- 実機確認手順（`A4`）として、仮想デバイスを 1 台以上登録した `voxid-gui` の稼働中に `voxid devices discover` を 2 回連続で実行し、1 回目と 2 回目の双方で `attached=true` かつ登録デバイスが報告されることを目視確認する。

## トレードオフ

`device_names` スロットだけから `VirtualDeviceSpec` を復元する設計では、プロデューサ側のバッファフレーム数を共有メモリから取得しないため、`VirtualDeviceSpec::format` に固定値 `AudioFormat::stereo_48khz(128)` を設定することになる。
しかし、既存の `MacOsShmAudioBackend::list_devices` も同じく `AudioFormat::stereo_48khz(128)` を固定で返しており、仮想デバイスの SHM 契約自体が 48 kHz ステレオ固定であるため、観測情報としての欠落はない。

また、`voxid devices discover` の実行ごとに `inspect_installed_bundle` が `hal_dir/Voxid.driver/Contents/Info.plist` を読み取るため、わずかなファイル I/O が増える。
しかし、`discover` は非リアルタイムの診断コマンドであり、この検査によって「ドライバ未導入またはエンジン停止中でも `attached=true` と誤報告する問題」を防げる利点のほうが大きい。

## 参考文献

- [macOS 上で仮想入出力デバイスが OS に露出しない原因調査](../research/2026-12-18-virtual-device-not-exposed-to-os.md)
- [ADR 0106: macOS HAL ドライバへの仮想デバイス同期](0106-sync-virtual-devices-to-macos-hal-driver.md)
- [ADR 0113: HAL ドライバの更新リロードおよび CoreAudio プロパティ修正](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md)
- [ADR 0115: HAL サンドボックス SHM vtable 修正および OS 既定オーディオ設定の保持](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md)
- [ADR 0121: Windows および Linux オーディオデバイスの CI 検証](0121-ci-verify-windows-linux-audio-devices.md)
