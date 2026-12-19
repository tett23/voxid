# ADR 0115: macOS HAL ドライバの共有メモリ経路修正と coreaudiod 再起動時の OS 既定入出力保持

Status: superseded [{"part":"明示パス用ファイルバックド共有メモリの 0o666 権限仕様","by":["docs/adr/0186-harden-shm-ipc-tcc-and-coreaudio-safety.md"],"kind":"replace"}]

## 文脈

`sudo ./target/release/voxid driver install --bundle target/release/Voxid.driver` を実行して `Voxid.driver` を `/Library/Audio/Plug-Ins/HAL/Voxid.driver` に配置しても、`system_profiler SPAudioDataType` に `Voxid` の仮想入出力デバイスが表示されない事象が発生している。
あわせて、`voxid driver install` が `killall coreaudiod` で `coreaudiod` を再起動した際に、OS で選択中だった既定の入力デバイスおよび既定の出力デバイスが初期化され、Mac 本体スピーカーなどへ切り替わる事象が報告された。

[ADR 0113](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md) では `Voxid.driver` のバンドル署名、COM インタフェース照合、CoreAudio プロパティ応答、およびファイルバックド共有メモリフォールバック（`/tmp/voxid-shm-v1`）を導入した。
しかし、macOS XNU の POSIX 共有メモリ仕様と `coreaudiod` のサンドボックス制約により共有メモリの接続に失敗し続けており、さらに `coreaudiod` 再起動前後の OS 既定デバイス復元機構が未実装である。

本 ADR では、`Voxid.driver` が `coreaudiod` サンドボックス内で確実に共有メモリへ接続して仮想入出力デバイスを公開するための修正仕様と、`voxid driver install` / `uninstall` 実行時に OS の既定入出力デバイスを保存および復元する仕様を定める。

## 調査した事項

`main` ブランチ（コミット `ceb6bb1`）のソースコード、macOS SDK ヘッダ、macOS サンドボックスプロファイル、実機ファイルシステム、および `coreaudiod` ログを調査し、以下の事実を確認した。

### 1. `AudioServerPlugInDriverInterface` と `Info.plist` の照合

macOS SDK の `AudioServerPlugIn.h`（`/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/System/Library/Frameworks/CoreAudio.framework/Headers/AudioServerPlugIn.h` 595〜1155 行目）における `struct AudioServerPlugInDriverInterface` と、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L305-L415) の `AudioServerPlugInDriverInterface` を全 23 フィールドについて照合した。
`_reserved`、`QueryInterface`、`AddRef`、`Release`、`Initialize`、`CreateDevice`、`DestroyDevice`、`AddDeviceClient`、`RemoveDeviceClient`、`PerformDeviceConfigurationChange`、`AbortDeviceConfigurationChange`、`HasProperty`、`IsPropertySettable`、`GetPropertyDataSize`、`GetPropertyData`、`SetPropertyData`、`StartIO`、`StopIO`、`GetZeroTimeStamp`、`WillDoIOOperation`、`BeginIOOperation`、`DoIOOperation`、`EndIOOperation` の順序、引数型、および戻り値型はすべて一致している。

実機に配置された `/Library/Audio/Plug-Ins/HAL/Voxid.driver/Contents/Info.plist` を確認した結果、`CFBundlePackageType` は `BNDL`、`CFPlugInTypes` は `443ABAB8-E7B3-491A-B985-BEB9187030DB`、`CFPlugInFactories` は `4D2A1F00-7B8C-4D9E-A123-456789ABCDEF` に対して `voxid_hal_plugin_factory` を指定していた。
`nm -gU` により `_voxid_hal_plugin_factory` のエクスポートを確認し、`codesign -dvvv` により ad-hoc 署名が適用済みであることも確認した。
なお、`Voxid.driver/Contents/MacOS/Voxid` は `crate-type = ["cdylib", "rlib"]`（[crates/voxid-hal-driver/Cargo.toml](../../crates/voxid-hal-driver/Cargo.toml#L10)）のため Mach-O 種別が `dynamically linked shared library`（`ParrotAudioPlugin.driver` や `VBCable.driver` は `bundle`）となっているが、これは主因ではない。

### 2. `coreaudiod` サンドボックスと共有メモリ接続失敗の決定的原因

`/System/Library/Sandbox/Profiles/com.apple.audio.coreaudiod.sb` を確認した結果、`coreaudiod` のサンドボックスは以下の制約を課している。

- `(allow ipc-posix-shm)`（141 行目）により POSIX 共有メモリ自体は許可されている。
- `(allow file-read* ...)`（15〜49 行目）および `(allow file-write* ...)`（88〜94 行目）に `/tmp` および `/private/tmp` は含まれていないため、`SHM_FILE_FALLBACK_PATH`（`/tmp/voxid-shm-v1`）へのアクセスはサンドボックスにより拒否される。
- 両方が許可されている共有可能なディレクトリは `(subpath "/Library/Preferences/Audio")` および `(subpath "/Library/Preferences/Audio/Data")`（20 行目、91〜92 行目）である。
- 実機の `/Library/Preferences/Audio/Data` は所有者 `_coreaudiod:_coreaudiod`、パーミッション `drwxrwxrwx`（`0777`）であり、一般ユーザの `voxid` プロセスからも `_coreaudiod` からも読み書きできる。

さらに、[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L357-L376) の `ShmArena::create_or_open` を検証したところ、2 回目以降の呼び出しで必ず失敗する欠陥を確認した。
`ShmArena::create_or_open` は `shm_open(name, O_CREAT | O_RDWR, 0o666)` で記述子を取得した後に毎回 `ftruncate(fd, len)`（345 行目）を呼び出す。
macOS（XNU）上で同一の POSIX 共有メモリ名に対して 2 回 `shm_open` と `ftruncate` を実行して検証した結果、1 回目は `fd=3, ftruncate=0` で成功したが、2 回目は `fd=3, ftruncate=-1, errno=22 (EINVAL)` で失敗した。

この XNU の仕様により、`MacOsShmAudioBackend::open_default()`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L578-L580)）は 2 回目以降の起動で常に `SHM_FILE_FALLBACK_PATH`（`/tmp/voxid-shm-v1`）へフォールバックする。
実際に実機上で `/tmp/voxid-shm-v1`（`4206616` バイト、パーミッション `-rw-rw-rw-`）が作成されていることを確認した。
その結果、`Voxid.driver` は `coreaudiod` サンドボックス内で `/tmp/voxid-shm-v1` を開けず、`HalNonRtMetadata::slot_present`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L512)）が全スロット `false` のままとなり、`K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST` に空配列を返すため `system_profiler SPAudioDataType` に何も表示されない。

また、POSIX 共有メモリ `shm_open` は macOS 上で `fchmod` が `EINVAL` を返す（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L334-L336)）ため、プロセスの `umask`（通常 `0o022`）によっては `0o644` で作成され、別ユーザである `_coreaudiod` から `O_RDWR` で開けない問題も生じる。
一方、通常ファイルに対する `fchmod(fd, 0o666)` は有効であるため、`/Library/Preferences/Audio/Data/voxid-shm-v1` を用いれば `_coreaudiod` と一般ユーザの両方から読み書き可能な共有メモリ領域を確実に確保できる。

### 3. `voxid driver install` 実行時の OS 既定入出力初期化

`voxid driver install`（[crates/voxid-cli/src/driver_cmd.rs](../../crates/voxid-cli/src/driver_cmd.rs#L180-L201)）および `plan_install`（[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L434-L476)）は、`RealPrivilegedOps::apply`（[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L638-L651)）で `InstallStep::RestartCoreAudio` として `killall coreaudiod` を実行する。
この再起動前後で選択中の OS 既定入出力デバイスを保存および復元する処理は実装されていない。

一方、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) には `K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE`（27 行目）、`K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE`（28 行目）、`device_uid`（246 行目）、`default_device_uid`（299 行目）、および `resolve_exact_audio_object_id`（412 行目）が既に実装されている。
ただし、`kAudioHardwarePropertyDefaultSystemOutputDevice`（`'sOut'`）の取得と、`AudioObjectSetPropertyData` による既定入出力デバイスの書き戻し関数は未実装である。

## 実装すること

### 1. 共有メモリ経路と `ShmArena` 初期化の修正

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) の `SHM_FILE_FALLBACK_PATH` を `/tmp/voxid-shm-v1` から `/Library/Preferences/Audio/Data/voxid-shm-v1` に変更する。
あわせて、`Voxid.driver` および `voxid` 本体が同じ定数を参照するように維持する。

`ShmArena::configure_rw_fd`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L322-L354)）を修正し、`ftruncate` を呼ぶ前に `fstat` で現在のサイズを確認する。
現在のサイズが `len` 以上である場合は `ftruncate` を呼び出さずに成功扱いとし、サイズが不足している場合のみ `ftruncate` を実行する。
さらに、`MacOsShmAudioBackend::open_default()` は、`/Library/Preferences/Audio/Data/voxid-shm-v1` を優先または `shm_open` 失敗時のフォールバックとして用い、通常ファイル作成時は `fchmod(fd, 0o666)` により `_coreaudiod` からの読み書き権限を保証する。
なお、`Voxid.driver` が `coreaudiod` にロードされた直後に `voxid` が未起動であっても、一度 `voxid` が共有メモリへデバイス情報を書き込んだ後は `poll_shm_names_once` が最大 500 ms 間隔で自動接続してデバイス一覧を公開する。

### 2. `coreaudiod` 再起動前後の OS 既定入出力デバイス保存と復元

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) に、再起動前後の OS 既定デバイス状態を扱うスナップショット構造体および保存と復元の API を追加する。
保存対象は、既定入力デバイス（`kAudioHardwarePropertyDefaultInputDevice`）、既定出力デバイス（`kAudioHardwarePropertyDefaultOutputDevice`）、および既定システム出力デバイス（`kAudioHardwarePropertyDefaultSystemOutputDevice`、`'sOut'`）の 3 つの `DeviceUID` とする。

[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs) の `InstallStep::RestartCoreAudio` 実行箇所において、以下の手順を実施する。

1. `killall coreaudiod` を実行する直前に、現在の既定入力、既定出力、および既定システム出力の `DeviceUID` を取得してメモリ上に保存する。
2. `killall coreaudiod` を実行し、`coreaudiod` が再起動してハードウェアデバイスを再列挙するまで、100 ms 間隔で最大 5 秒間（50 回）ポーリングする。
3. 保存していた各 `DeviceUID` が `kAudioHardwarePropertyDevices` に再出現したことを確認できた対象についてのみ、`AudioObjectSetPropertyData` で `kAudioObjectSystemObject` の該当プロパティに元の `AudioObjectID` を書き戻す。
4. 保存していた `DeviceUID` がタイムアウトまでに再出現しない場合（仮想デバイスがアンインストール等により消滅した場合）は、その系統の復元をスキップし、エラーとせずに OS のフォールバック結果を維持する。

テスト容易性のため、保存と復元のロジックはデバイス列挙、UID 解決、および設定を抽象化した純粋な関数として切り出し、実機 CoreAudio API を呼ばない単体テストで復元、消滅スキップ、および一部消滅の挙動を検証可能にする。

## 実装しないこと

- `Voxid.driver` の Mach-O 形式を `cdylib` から `MH_BUNDLE` へ変更するリンカ設定変更（現状の `CFBundle` / `CFPlugIn` 構成でロード可能であり、別問題として切り離す）。
- `voxid` 本体が起動していない状態での常設ダミー仮想デバイスの自動生成。
- Mach ポートや XPC サービスによる共有メモリ以外の IPC への全面移行。

## 型とデータ構造

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) に以下の定数とスナップショット型を追加する。

```rust
pub const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE: u32 =
    u32::from_be_bytes(*b"sOut");

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OsAudioDefaultDeviceSnapshot {
    pub input_uid: Option<String>,
    pub output_uid: Option<String>,
    pub system_output_uid: Option<String>,
}
```

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) の定数を以下のとおり更新する。

```rust
pub const SHM_FILE_FALLBACK_PATH: &str = "/Library/Preferences/Audio/Data/voxid-shm-v1";
```

## 不変条件

- `I1`: `ShmArena::create_or_open` および `create_or_open_file` は、既に `size_of::<ShmArenaLayout>()` 以上のサイズを持つ既存領域を 2 回目以降に開いた場合でも、`ftruncate` による `EINVAL` を発生させずに成功する。
- `I2`: `SHM_FILE_FALLBACK_PATH` は `com.apple.audio.coreaudiod.sb` が `file-read*` および `file-write*` の両方を許可するディレクトリ配下にあり、作成時のファイルモードが `0o666` に設定される。
- `I3`: `RestartCoreAudio` の実行前後において、保存された `DeviceUID` が再起動後のデバイス一覧に存在する限り、既定入力、既定出力、および既定システム出力の各デバイスは元の `DeviceUID` へ復元される。
- `I4`: 保存された `DeviceUID` のいずれかが再起動後に存在しない（消滅した）場合でも、`RestartCoreAudio` はエラー終了せず、残存している他の系統の `DeviceUID` のみを復元する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 同一名の既存 `shm_open` 領域に対する 2 回目の `create_or_open` | `ftruncate` をスキップし `Ok(ShmArena)` を返す | `I1` |
| `umask=0o022` 環境での `create_or_open_file(SHM_FILE_FALLBACK_PATH)` | `/Library/Preferences/Audio/Data/voxid-shm-v1` が `0o666` で作成される | `I2` |
| 再起動前後で入力 UID `A` と出力 UID `B` が両方残存 | 入力に `A`、出力に `B` の `AudioObjectID` が再設定される | `I3` |
| 再起動後に入力 UID `A` が消滅し出力 UID `B` のみ残存 | 入力の復元をスキップし、出力のみ `B` へ復元して `Ok(())` を返す | `I4` |

## 受けいれ条件

- `A1`: `ShmArena::create_or_open` を同一プロセスまたは別プロセスから連続して 2 回呼び出してもエラーにならない。
- `A2`: `Voxid.driver` を導入し `voxid` を起動した状態で `system_profiler SPAudioDataType` を実行すると、`Voxid` が作成した仮想入出力デバイスが表示される。
- `A3`: 外部 USB オーディオインタフェースなどを既定入出力に選択した状態で `sudo voxid driver install --bundle target/release/Voxid.driver` を実行しても、再起動完了後に元の既定入出力デバイスが維持される。
- `A4`: `Voxid` 仮想デバイスが既定出力に選択された状態で `sudo voxid driver uninstall` を実行して仮想デバイスが消滅した場合でも、コマンドが失敗せず OS のフォールバック先へ安全に移行する。

## テスト設計

単体テストは [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) および [crates/voxid/src/driver/tests.rs](../../crates/voxid/src/driver/tests.rs) に追加し、モックまたは一時ファイルを用いて検証する。

- `ADR 0115 I1, A1: ShmArena create_or_open succeeds on existing region without EINVAL`: 同一名で `create_or_open` を 2 回連続実行し、2 回目も成功して既存ヘッダを維持することを検証する。
- `ADR 0115 I2: fallback path is inside coreaudiod sandbox writable directory with 0o666`: `SHM_FILE_FALLBACK_PATH` が `/Library/Preferences/Audio/Data/` 配下であることを確認し、一時ファイルでの `create_or_open_file` が `0o666` モードを設定することを検証する。
- `ADR 0115 I3: restore_os_audio_defaults restores surviving input output and system output UIDs`: 再起動後に全 UID が復帰するモック環境で、入力、出力、およびシステム出力の 3 プロパティが元のデバイスへ書き戻されることを検証する。
- `ADR 0115 I4, A4: restore_os_audio_defaults skips disappeared UID without error`: 入力 UID のみが消滅したモック環境で、エラーを返さずに出力 UID のみを復元することを検証する。

手動確認（`A2`, `A3`）では、実機で `cargo build --release` と `scripts/macos/build-driver-bundle.sh` を実行した後に、USB オーディオを既定に設定した状態で `sudo ./target/release/voxid driver install --bundle target/release/Voxid.driver` を実行し、`voxid` 起動中に `system_profiler SPAudioDataType` で `Voxid` 仮想デバイスが表示されること、および既定入出力が Mac 本体スピーカーへ切り替わらないことを確認する。

## トレードオフ

`/Library/Preferences/Audio/Data/voxid-shm-v1` を利用する設計は、`coreaudiod` サンドボックスプロファイルと実機パーミッション（`0777`）に適合し、XPC ヘルパープロセスや Apple Developer ID 署名を追加せずに一般ユーザと `_coreaudiod` 間で共有メモリを共有できる。
一方で、`/Library/Preferences/Audio/Data` はシステム共通領域であるため、複数ユーザが同時にログインして同一ファイルへ書き込む環境では競合する可能性があるが、個人用ワークステーションでの単一ユーザ運用を前提とする現時点の要件では許容できる。

## 参考文献

- `/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/System/Library/Frameworks/CoreAudio.framework/Headers/AudioServerPlugIn.h`
- `/System/Library/Sandbox/Profiles/com.apple.audio.coreaudiod.sb`
- [ADR 0106: macOS HAL ドライバへの仮想デバイス同期](0106-sync-virtual-devices-to-macos-hal-driver.md)
- [ADR 0113: ドライバ更新後の音声ドライバ再起動と macOS CoreAudio HAL 仮想入出力認識の修正](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md)
