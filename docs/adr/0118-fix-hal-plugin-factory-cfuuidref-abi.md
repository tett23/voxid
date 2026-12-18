# ADR 0118: macOS HAL プラグインファクトリの `CFUUIDRef` ABI 修正

Status: accepted

## 文脈

`/Library/Audio/Plug-Ins/HAL/Voxid.driver` を配置した macOS 実機で `CFPlugInCreate` と `CFPlugInFindFactoriesForPlugInTypeInPlugIn` を呼び出すと 1 件のファクトリが見つかるが、`CFPlugInInstanceCreate(NULL, factory, kAudioServerPlugInTypeUUID)` は `NULL`（`0x0`）を返す。
この失敗により、`coreaudiod` は `Voxid.driver` から `AudioServerPlugInDriverInterface` インスタンスを生成できない。

[ADR 0113](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md) および [ADR 0115](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md) で署名、COM vtable、および共有メモリ経路を修正したが、プラグインファクトリ関数の第 2 引数の ABI 不一致が残っていた。
本 ADR では、`voxid_hal_plugin_factory` の第 2 引数を CoreFoundation の `CFUUIDRef` ABI に適合させ、既存テストおよび `CFPlugIn` インスタンス生成テストを修正する仕様を定める。

## 調査した事項

macOS SDK ヘッダと [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) を照合し、ファクトリ関数の引数 ABI に不一致があることを確認した。
`CFPlugIn.h`（`/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/System/Library/Frameworks/CoreFoundation.framework/Headers/CFPlugIn.h:40`）は、`CFPlugInFactoryFunction` を `typedef void *(*CFPlugInFactoryFunction)(CFAllocatorRef allocator, CFUUIDRef typeUUID);` と定義している。
したがって、第 2 引数 `typeUUID` は不透明な CoreFoundation オブジェクトポインタ `CFUUIDRef` であり、`CFUUIDBytes` 構造体へのポインタではない。

一方、`voxid_hal_plugin_factory`（[crates/voxid-hal-driver/src/macos.rs:669-679](../../crates/voxid-hal-driver/src/macos.rs#L669-L679)）は `type_uuid: *const CFUUIDBytes` を受け取り、`unsafe { *type_uuid }` で直接参照外ししている。
この参照外しは `CFUUID` オブジェクトの先頭にある CoreFoundation オブジェクトヘッダを UUID バイト列として読み取るため、`uuid.to_bytes() != K_AUDIO_SERVER_PLUGIN_TYPE_UUID` が常に成立し、常にヌルポインタを返す。

これに対し、`query_interface` の第 2 引数 `iid` は現行のままで正しい。
`CFPlugInCOM.h`（`/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/System/Library/Frameworks/CoreFoundation.framework/Headers/CFPlugInCOM.h:32`）は `typedef CFUUIDBytes REFIID;` と定義しており、`query_interface`（[crates/voxid-hal-driver/src/macos.rs:705-722](../../crates/voxid-hal-driver/src/macos.rs#L705-L722)）が `iid: CFUUIDBytes` を値渡しで受け取る実装は ABI と一致している。

既存の単体テストがこの不具合を検出できなかった理由は、テストコードが `CFUUIDRef` ではなく `&CFUUIDBytes` を直接渡していたためである。
[crates/voxid-hal-driver/tests/adr0050_hal_name_sync.rs:101-102](../../crates/voxid-hal-driver/tests/adr0050_hal_name_sync.rs#L101-L102)、[crates/voxid-hal-driver/tests/adr0106_hal_device_sync.rs:217-218](../../crates/voxid-hal-driver/tests/adr0106_hal_device_sync.rs#L217-L218)（同ファイル 404〜405 行目、529〜530 行目）、および [crates/voxid-hal-driver/tests/adr0113_coreaudio_properties.rs:54-56](../../crates/voxid-hal-driver/tests/adr0113_coreaudio_properties.rs#L54-L56)（同ファイル 72〜74 行目）はいずれも `&CFUUIDBytes` を `voxid_hal_plugin_factory` に渡していた。

## 実装すること

まず、`voxid_hal_plugin_factory` の第 2 引数型を `CFUUIDRef` に相当する `*const c_void` へ変更する。
[crates/voxid-hal-driver/src/macos.rs:130-145](../../crates/voxid-hal-driver/src/macos.rs#L130-L145) の `#[link(name = "CoreFoundation", kind = "framework")]` ブロックに `CFUUIDGetUUIDBytes(uuid: *const c_void) -> CFUUIDBytes` を追加する。
`voxid_hal_plugin_factory` は `type_uuid.is_null()` の場合にヌルポインタを返し、非ヌルの場合は `unsafe { CFUUIDGetUUIDBytes(type_uuid) }` で 16 バイトの UUID を取得してから `K_AUDIO_SERVER_PLUGIN_TYPE_UUID` と比較する。

次に、`query_interface`（[crates/voxid-hal-driver/src/macos.rs:705-722](../../crates/voxid-hal-driver/src/macos.rs#L705-L722)）が `CFUUIDBytes` の値渡し（`REFIID`）を維持することを確認する。
このシグネチャと `AudioServerPlugInDriverInterface::query_interface` フィールド（[crates/voxid-hal-driver/src/macos.rs:307-308](../../crates/voxid-hal-driver/src/macos.rs#L307-L308)）は変更しない。

さらに、既存の 3 つのテストファイルを更新し、新しい統合検証テストを追加する。
[adr0050_hal_name_sync.rs](../../crates/voxid-hal-driver/tests/adr0050_hal_name_sync.rs)、[adr0106_hal_device_sync.rs](../../crates/voxid-hal-driver/tests/adr0106_hal_device_sync.rs)、および [adr0113_coreaudio_properties.rs](../../crates/voxid-hal-driver/tests/adr0113_coreaudio_properties.rs) で `voxid_hal_plugin_factory` を呼び出す箇所は、`CFUUIDCreateFromUUIDBytes` で本物の `CFUUIDRef` を生成して渡し、呼び出し後に `CFRelease` で解放する。
あわせて、`CFPlugInCreate` と `CFPlugInInstanceCreate`（または `CFUUIDCreateFromUUIDBytes` 往復）によって非ヌルのインスタンスが返り、その `query_interface` が `K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID` に対して `S_OK` を返すことを確かめるテストを追加する。

## 実装しないこと

- `query_interface` の引数型を `CFUUIDRef` やポインタ渡しへ変更すること（`CFPlugInCOM.h:32` の `REFIID` 定義により値渡しが正しいため）。
- `Voxid.driver` の Mach-O 種別（`cdylib` と `MH_BUNDLE`）や `AudioServerPlugInDriverInterface` の vtable レイアウトを変更すること。
- 共有メモリ転送や CoreAudio プロパティ応答のロジックを変更すること。

## 型とデータ構造

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) の CoreFoundation FFI 宣言およびファクトリ関数シグネチャを以下のとおり変更する。

```rust
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDGetUUIDBytes(uuid: *const c_void) -> CFUUIDBytes;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn voxid_hal_plugin_factory(
    _allocator: *mut c_void,
    type_uuid: *const c_void,
) -> *mut c_void {
    if type_uuid.is_null() {
        return core::ptr::null_mut();
    }
    let uuid = unsafe { CFUUIDGetUUIDBytes(type_uuid) };
    if uuid.to_bytes() != K_AUDIO_SERVER_PLUGIN_TYPE_UUID {
        return core::ptr::null_mut();
    }
    // ...
}
```

## 不変条件

- `I1`: `voxid_hal_plugin_factory` は、`type_uuid` がヌルポインタのときにヌルポインタを返す。
- `I2`: `voxid_hal_plugin_factory` は、`CFUUIDGetUUIDBytes(type_uuid)` が `K_AUDIO_SERVER_PLUGIN_TYPE_UUID` と一致しない `CFUUIDRef` を受け取ったときにヌルポインタを返す。
- `I3`: `voxid_hal_plugin_factory` は、`K_AUDIO_SERVER_PLUGIN_TYPE_UUID` から生成した `CFUUIDRef` を受け取ったときに非ヌルの `VoxidHalDriverInstance` ポインタを返し、その vtable の `query_interface` は値渡しの `CFUUIDBytes`（`K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID`）に対して `S_OK`（`0`）と非ヌルのインタフェースポインタを返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `type_uuid = null` | `null` を返す | `I1` |
| `type_uuid = CFUUIDCreateFromUUIDBytes(NULL, [0x11; 16])` | `null` を返す | `I2` |
| `type_uuid = CFUUIDCreateFromUUIDBytes(NULL, K_AUDIO_SERVER_PLUGIN_TYPE_UUID)` | 非ヌルインスタンスを返し `query_interface(K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID)` が `S_OK` を返す | `I3` |

## 受けいれ条件

- `A1`: `voxid_hal_plugin_factory` の第 2 引数が `*const c_void`（`CFUUIDRef`）として宣言され、`CFUUIDGetUUIDBytes` で変換した UUID バイト列を `K_AUDIO_SERVER_PLUGIN_TYPE_UUID` と比較する。
- `A2`: `query_interface` が `CFUUIDBytes` の値渡し（`REFIID`）を維持し、`K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID` に対して `S_OK` を返す。
- `A3`: `adr0050_hal_name_sync.rs`、`adr0106_hal_device_sync.rs`、および `adr0113_coreaudio_properties.rs` が `CFUUIDCreateFromUUIDBytes` と `CFRelease` で実 `CFUUIDRef` を渡すよう更新され、`CFPlugInCreate` / `CFPlugInInstanceCreate` または `CFUUIDCreateFromUUIDBytes` 往復のテストを含めて `cargo test -p voxid-hal-driver` がすべて通過する。

## テスト設計

既存のテストファイル [crates/voxid-hal-driver/tests/adr0050_hal_name_sync.rs](../../crates/voxid-hal-driver/tests/adr0050_hal_name_sync.rs)、[crates/voxid-hal-driver/tests/adr0106_hal_device_sync.rs](../../crates/voxid-hal-driver/tests/adr0106_hal_device_sync.rs)、および [crates/voxid-hal-driver/tests/adr0113_coreaudio_properties.rs](../../crates/voxid-hal-driver/tests/adr0113_coreaudio_properties.rs) で `voxid_hal_plugin_factory` を呼ぶテストヘルパーおよびテストケースを、`CFUUIDCreateFromUUIDBytes` と `CFRelease` を使う形へ更新する。

また、[crates/voxid-hal-driver/tests/adr0113_coreaudio_properties.rs](../../crates/voxid-hal-driver/tests/adr0113_coreaudio_properties.rs)（または新規テストモジュール）に以下のテストケースを追加する。

- `adr0118_i1_factory_rejects_null_cfuuidref`: `voxid_hal_plugin_factory(null, null)` がヌルポインタを返すことを検証する。
- `adr0118_i2_factory_rejects_unknown_cfuuidref`: `CFUUIDCreateFromUUIDBytes` で別 UUID の `CFUUIDRef` を作成して渡し、ヌルポインタを返すことを検証する。
- `adr0118_i3_a1_a2_a3_factory_cfuuidref_roundtrip_and_query_interface`: `CFUUIDCreateFromUUIDBytes` で生成した `K_AUDIO_SERVER_PLUGIN_TYPE_UUID` の `CFUUIDRef`（および `CFPlugInCreate` / `CFPlugInInstanceCreate` が利用可能な環境ではバンドル経由の生成）で非ヌルインスタンスを取得し、`query_interface` に `K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID` を値渡しして `S_OK` と非ヌルインタフェースポインタが返り、`release` で解放できることを検証する。

## トレードオフ

`voxid_hal_plugin_factory` 内で `CFUUIDGetUUIDBytes` を呼び出す方式は、`CoreFoundation` フレームワークへの 1 関数のリンク追加のみで Apple SDK の `CFPlugInFactoryFunction` ABI に直接適合できる。
一方で、呼び出し側が有効な `CFUUIDRef`（またはヌルポインタ）を渡すことが安全上の前提となるため、単体テスト側でも `&CFUUIDBytes` の直渡しを禁止し、`CFUUIDCreateFromUUIDBytes` と `CFRelease` を経由するヘルパーへ統一して ABI 違反の再発を防ぐ。

## 参考文献

- `/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/System/Library/Frameworks/CoreFoundation.framework/Headers/CFPlugIn.h`（40 行目）
- `/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/System/Library/Frameworks/CoreFoundation.framework/Headers/CFPlugInCOM.h`（32 行目）
- `/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/System/Library/Frameworks/CoreFoundation.framework/Headers/CFUUID.h`（68〜72 行目）
- [ADR 0113: ドライバ更新後の音声ドライバ再起動と macOS CoreAudio HAL 仮想入出力認識の修正](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md)
- [ADR 0115: macOS HAL ドライバの共有メモリ経路修正と coreaudiod 再起動時の OS 既定入出力保持](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md)
