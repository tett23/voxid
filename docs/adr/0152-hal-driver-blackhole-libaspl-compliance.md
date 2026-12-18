# ADR 0152: HAL ドライバの BlackHole および libASPL 準拠プロパティとエラーコード整合

Status: accepted-pending

## 文脈

[ADR 0131](0131-fix-hal-driver-ishidden-and-coreaudio-abi.md) の適用により、`Voxid.driver` は `kAudioDevicePropertyIsHidden` の実装および `AudioServerPlugIn.h` の C ABI 整合を達成した。
しかし、代表的な macOS CoreAudio 仮想オーディオドライバである `ExistentialAudio/BlackHole` および `gavv/libASPL` の実装と比較すると、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) には標準プロパティの欠落、スコープ判定の過剰許容、および不正なオブジェクト操作に対するエラーコードの不一致が残っている。

これらの差異は、macOS のシステム設定、Audio MIDI Setup、および一部のホストアプリケーションが仮想デバイスを列挙または構成する際の互換性に影響する。
例えば、ステレオチャンネル構成を問い合わせるホストは `kAudioDevicePropertyPreferredChannelsForStereo` や `kAudioDevicePropertyPreferredChannelLayout` を参照し、デバイス関連付けを辿るホストは `kAudioDevicePropertyRelatedDevices` や PlugIn の `kAudioObjectPropertyOwner` を参照する。
また、`Global` スコープに対する過剰な `HasProperty = true` 応答や、未知オブジェクト ID に対する `'who?'` 返却、`CreateDevice` の `0` 返却は CoreAudio の期待と異なる。

本 ADR では、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) に不足している標準プロパティを実装し、スコープ判定とエラーコードを BlackHole および libASPL 準拠へ是正する仕様を定める。

## 調査した事項

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs)、macOS SDK の `AudioHardwareBase.h` と `CoreAudioBaseTypes.h`、`ExistentialAudio/BlackHole` の `BlackHole.c`、および `gavv/libASPL` の `Device.cpp` と `Device.g.cpp` を確認し、以下の事実を確かめた。

1. `kAudioDevicePropertyRelatedDevices`（`'akin'`）の欠落：
   `AudioHardwareBase.h`（661 行目および 744 行目）は `kAudioDevicePropertyRelatedDevices` を `AudioDeviceID` 配列のプロパティとして定義し、最小でも自分自身を含む 1 要素以上の配列を返すことを求めている。
   `BlackHole.c`（2213 行目および 2577 行目から 2610 行目）と `libASPL` の `Device.cpp`（81 行目から 84 行目）はいずれも自デバイスの `AudioObjectID` を返すが、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1336-L1369) には `'akin'` の分岐が存在しない。
2. `kAudioDevicePropertyPreferredChannelsForStereo`（`'dch2'`）および `kAudioDevicePropertyPreferredChannelLayout`（`'srnd'`）の欠落：
   `AudioHardwareBase.h`（721 行目から 728 行目、758 行目から 759 行目）は `'dch2'`（`UInt32` 2 要素）および `'srnd'`（`AudioChannelLayout`）を定義している。
   `BlackHole.c`（2231 行目から 2234 行目、2823 行目から 2852 行目）は双方を `Input` スコープおよび `Output` スコープに限定して実装しているが、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1336-L1369) は双方を未実装としている。
3. `kAudioDevicePropertyIcon`（`'icon'`）およびバンドルリソースの現状：
   `AudioHardwareBase.h`（712 行目から 715 行目、756 行目）は `kAudioDevicePropertyIcon` を呼び出し側が解放責務を負う `CFURLRef` として定義している。
   `BlackHole.c`（2862 行目から 2873 行目）は `CFBundleGetBundleWithIdentifier` と `CFBundleCopyResourceURL` でバンドル内の `.icns` ファイルの URL を返している。
   一方、本リポジトリには [assets/icon.svg](../../assets/icon.svg) が存在するものの、[scripts/macos/build-driver-bundle.sh](../../scripts/macos/build-driver-bundle.sh) は `Voxid.driver/Contents/Resources/` への `.icns` 配置を行っていない。
4. PlugIn `kAudioObjectPropertyOwner`（`'stdv'`）の欠落：
   `BlackHole.c`（1273 行目、1360 行目から 1362 行目、1451 行目から 1456 行目）および `libASPL` の `Object.g.cpp`（75 行目）は PlugIn オブジェクトの `kAudioObjectPropertyOwner` に対して `kAudioObjectUnknown`（`0`）を返している。
   しかし、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1385-L1401) の `HalObjectKind::Plugin` 分岐には `K_AUDIO_OBJECT_PROPERTY_OWNER` が含まれていない。
5. `CanBeDefaultDevice`、`CanBeDefaultSystemDevice`、`SafetyOffset`、および `Latency` のスコープ過剰許容：
   `BlackHole.c`（2227 行目から 2234 行目）はこれら 4 プロパティの `HasProperty` を `kAudioObjectPropertyScopeInput` または `kAudioObjectPropertyScopeOutput` のみに限定している。
   これに対し、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1355-L1366) は `scope_is_global_or_wildcard(scope)` も許容しており、`Global` スコープに対しても `1` を返している。
   なお、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L2632-L2665) には [ADR 0125](0125-fix-hal-driver-properties-and-virtual-audio-io.md) 由来の既存テスト `adr0125_i3_a1_safety_offset_and_latency_accept_input_output_scopes` が存在し、`Global` スコープでも `1` を検証している。
6. 未登録および未知オブジェクト ID に対するエラーコード不一致：
   `AudioHardwareBase.h`（136 行目および 160 行目）は存在しないオブジェクト ID に対するエラーとして `kAudioHardwareBadObjectError = '!obj'`（`0x216F_626A`）を定義している。
   `BlackHole.c`（1065 行目、1118 行目、1172 行目、1224 行目）および `libASPL` の `Bridge.g.cpp`（64 行目など）は未知または非存在のオブジェクト ID に `kAudioHardwareBadObjectError` を返す。
   しかし、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1581-L1715) および同ファイル 1836 行目から 2115 行目の各メソッドは、`this` が null の場合、`!present` の場合、および `classify_object_id(object_id)` が `None` の場合でも `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR`（`'who?'`）を返している。
7. `create_device` および `destroy_device` の戻り値不一致：
   `BlackHole.c`（809 行目から 835 行目）および `libASPL` の `Driver.cpp`（119 行目および 124 行目）は `CreateDevice` および `DestroyDevice` で `kAudioHardwareUnsupportedOperationError`（`'unop'`、`0x756E_6F70`）を返している。
   一方、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1126-L1137) の `create_device` および `destroy_device` は `K_AUDIO_HARDWARE_NO_ERROR`（`0`）を返している。

## 実装すること

### 1. `kAudioDevicePropertyRelatedDevices`（`'akin'`）の実装

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) に定数 `K_AUDIO_DEVICE_PROPERTY_RELATED_DEVICES`（`'akin'`）を追加する。
`HalObjectKind::InputDevice` および `HalObjectKind::OutputDevice` について、`Global`（およびワイルドカード `****`）スコープで `has_property` が `1` を返す。
`get_property_data_size` は `size_of::<AudioObjectID>()`（`4` バイト）を返し、`get_property_data` は問い合わせ対象の `object_id` 自身のみを格納した 1 要素の `AudioObjectID` 配列を返す。

### 2. `kAudioDevicePropertyPreferredChannelsForStereo`（`'dch2'`）および `kAudioDevicePropertyPreferredChannelLayout`（`'srnd'`）の実装

定数 `K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNELS_FOR_STEREO`（`'dch2'`）および `K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNEL_LAYOUT`（`'srnd'`）を追加する。
両プロパティは `Input` スコープおよび `Output` スコープ（およびワイルドカード `****`）でのみ `has_property` が `1` を返し、`Global` スコープでは `0` を返す。

`'dch2'` について、`get_property_data_size` は `2 * size_of::<UInt32>()`（`8` バイト）を返し、`get_property_data` は 1 始まりのチャンネル番号 `[1_u32, 2_u32]` を書き込む。
`in_data_size` が 8 バイト未満のときは既存の `write_pod` 系ヘルパと同様に `K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR`（`'!siz'`）を返す。

`'srnd'` について、`CoreAudioBaseTypes.h` と同一レイアウトの `AudioChannelDescription` および 2 チャンネル用 `PreferredStereoChannelLayout` を定義する。
`get_property_data_size` は `size_of::<PreferredStereoChannelLayout>()`（`52` バイト）を返す。
`get_property_data` は `m_channel_layout_tag = K_AUDIO_CHANNEL_LAYOUT_TAG_USE_CHANNEL_DESCRIPTIONS`（`0`）、`m_channel_bitmap = 0`、`m_number_channel_descriptions = 2`、各要素の `m_channel_label` を左 `1`（`K_AUDIO_CHANNEL_LABEL_LEFT`）および右 `2`（`K_AUDIO_CHANNEL_LABEL_RIGHT`）、`m_channel_flags = 0`、`m_coordinates = [0.0; 3]` とした構造体を書き込む。

### 3. `kAudioDevicePropertyIcon`（`'icon'`）の安全な実装

定数 `K_AUDIO_DEVICE_PROPERTY_ICON`（`'icon'`）と、CoreFoundation 関数 `CFBundleGetBundleWithIdentifier` および `CFBundleCopyResourceURL` の FFI 宣言を追加する。
`DRIVER_BUNDLE_ID` で取得したバンドルから `Voxid.icns` の URL を取得するヘルパ `copy_device_icon_url() -> Option<*const c_void>` を実装する。

`device_has_property` では、`K_AUDIO_DEVICE_PROPERTY_ICON` が `Global`（および `****`）スコープかつ `copy_device_icon_url()` が `Some` を返す場合のみ `true` を返す（`copy_device_icon_url()` で取得した一時 `CFURLRef` は `has_property` および `get_property_data_size` 側では `CFRelease` で解放する）。
`get_property_data_size` は `size_of::<*const c_void>()` を返し、`get_property_data` は取得した `CFURLRef` を出力バッファへ書き込み、所有権を呼び出し側へ移譲する。
バンドル未ロードのテスト環境や `Voxid.icns` 未同梱環境では `has_property` が `0` を返し、`get_property_data_size` と `get_property_data` が `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返すため、エラーやリークを起こさずに安全に動作する。

### 4. PlugIn `kAudioObjectPropertyOwner`（`'stdv'`）の実装

`HalObjectKind::Plugin` の `Global`（および `****`）スコープにおいて、`K_AUDIO_OBJECT_PROPERTY_OWNER`（`'stdv'`）を許可する。
`has_property` は `1` を返し、`get_property_data_size` は `size_of::<AudioObjectID>()`（`4` バイト）を返し、`get_property_data` は `K_AUDIO_OBJECT_UNKNOWN`（`0_u32`）を返す。

### 5. `CanBeDefault*`、`SafetyOffset`、および `Latency` のスコープ制限

`K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_DEVICE`、`K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_SYSTEM_DEVICE`、`K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET`、および `K_AUDIO_DEVICE_PROPERTY_LATENCY` の有効スコープを `Input` および `Output`（およびワイルドカード `****`）のみに限定する。
`Global` スコープでの問い合わせに対して、`has_property` は `0` を返し、`get_property_data_size` および `get_property_data` は `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返す。

本変更により、[ADR 0125](0125-fix-hal-driver-properties-and-virtual-audio-io.md) で追加された既存テスト `adr0125_i3_a1_safety_offset_and_latency_accept_input_output_scopes` の前提が変わるため、同テストを `adr0152_i5_safety_offset_and_latency_require_io_scope` へ改名し、`Global` スコープで `0` が返ることを検証するよう更新する。

### 6. 未登録および未知オブジェクト ID に対する `kAudioHardwareBadObjectError`（`'!obj'`）の返却

定数 `K_AUDIO_HARDWARE_BAD_OBJECT_ERROR: OSStatus = 0x216F_626A`（`'!obj'`）を追加する。
`is_property_settable`、`get_property_data_size`、`get_property_data`、および `set_property_data` の冒頭で、アドレスポインタ等の必須引数検証とは別に、対象オブジェクトの存在性を検証する。

具体的には、`this` が null の場合、`classify_object_id(object_id)` が `None`（ただし後方互換の `display_names` に登録済みの ID に対する名前プロパティを除く）の場合、および `InputDevice`、`OutputDevice`、`InputStream`、`OutputStream` の対象スロットが `!present` の場合に `K_AUDIO_HARDWARE_BAD_OBJECT_ERROR` を返す。
有効なオブジェクトに対する未対応セレクタ、非対応スコープ、または非対応エレメントの問い合わせは、従来どおり `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR`（`'who?'`）を返す。

### 7. `create_device` および `destroy_device` の `kAudioHardwareUnsupportedOperationError`（`'unop'`）返却

定数 `K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR: OSStatus = 0x756E_6F70`（`'unop'`）を追加する。
`create_device` および `destroy_device` はいずれも `K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR` を返す。

## 実装しないこと

- [assets/icon.svg](../../assets/icon.svg) から `.icns` ファイルを生成し、[scripts/macos/build-driver-bundle.sh](../../scripts/macos/build-driver-bundle.sh) のバンドルへ同梱する処理の追加。
- `CreateDevice` および `DestroyDevice` による動的な仮想デバイス生成と破棄のサポート。
- 2 チャンネルステレオ以外のチャンネル構成やチャンネルマップの動的変更への対応。

## 型とデータ構造

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) に以下の定数と `#[repr(C)]` 構造体を追加する。

```rust
pub const K_AUDIO_HARDWARE_BAD_OBJECT_ERROR: OSStatus = 0x216F_626A; // '!obj'
pub const K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR: OSStatus = 0x756E_6F70; // 'unop'

pub const K_AUDIO_DEVICE_PROPERTY_RELATED_DEVICES: UInt32 = u32::from_be_bytes(*b"akin");
pub const K_AUDIO_DEVICE_PROPERTY_ICON: UInt32 = u32::from_be_bytes(*b"icon");
pub const K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNELS_FOR_STEREO: UInt32 =
    u32::from_be_bytes(*b"dch2");
pub const K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNEL_LAYOUT: UInt32 =
    u32::from_be_bytes(*b"srnd");

pub const K_AUDIO_CHANNEL_LAYOUT_TAG_USE_CHANNEL_DESCRIPTIONS: UInt32 = 0;
pub const K_AUDIO_CHANNEL_LABEL_LEFT: UInt32 = 1;
pub const K_AUDIO_CHANNEL_LABEL_RIGHT: UInt32 = 2;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioChannelDescription {
    pub m_channel_label: UInt32,
    pub m_channel_flags: UInt32,
    pub m_coordinates: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PreferredStereoChannelLayout {
    pub m_channel_layout_tag: UInt32,
    pub m_channel_bitmap: UInt32,
    pub m_number_channel_descriptions: UInt32,
    pub m_channel_descriptions: [AudioChannelDescription; 2],
}
```

`AudioChannelDescription` のサイズは `20` バイトであり、`PreferredStereoChannelLayout` の合計サイズは `12 + 2 * 20 = 52` バイトである。

## 不変条件

- I1: 存在するデバイス ID に対する `kAudioDevicePropertyRelatedDevices` は `Global` スコープで要素数 1 の配列 `[object_id]`（`4` バイト）を返す。
- I2: 存在するデバイス ID に対する `kAudioDevicePropertyPreferredChannelsForStereo` は `Input` および `Output` スコープで `[1, 2]`（`8` バイト）を返し、`Global` スコープでは `has_property` が `0` を返す。
- I3: 存在するデバイス ID に対する `kAudioDevicePropertyPreferredChannelLayout` は `Input` および `Output` スコープで `m_channel_layout_tag == 0`、`m_number_channel_descriptions == 2`、ラベル `[1, 2]` の `52` バイト `AudioChannelLayout` を返し、`Global` スコープでは `has_property` が `0` を返す。
- I4: `K_AUDIO_OBJECT_PLUGIN_OBJECT` に対する `kAudioObjectPropertyOwner` は `Global` スコープで `K_AUDIO_OBJECT_UNKNOWN`（`0`、`4` バイト）を返す。
- I5: `CanBeDefaultDevice`、`CanBeDefaultSystemDevice`、`SafetyOffset`、および `Latency` は `Input` および `Output` スコープ（およびワイルドカード `****`）でのみ `has_property == 1` となり、`Global` スコープでは `has_property == 0` かつ `get_property_data_size` と `get_property_data` が `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返す。
- I6: 未登録または存在しないオブジェクト ID に対する `is_property_settable`、`get_property_data_size`、`get_property_data`、および `set_property_data` は `K_AUDIO_HARDWARE_BAD_OBJECT_ERROR`（`'!obj'`）を返す。
- I7: `create_device` および `destroy_device` は常に `K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR`（`'unop'`）を返す。
- I8: `kAudioDevicePropertyIcon` はバンドルに `Voxid.icns` が存在しない環境では `has_property == 0` かつ `get_property_data_size` と `get_property_data` が `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 存在デバイス ID、`'akin'`、`Global` | `size = 4`、`[device_id]`、`OSStatus = 0` | I1 |
| 存在デバイス ID、`'dch2'`、`Input` / `Output` | `size = 8`、`[1, 2]`、`OSStatus = 0` | I2 |
| 存在デバイス ID、`'dch2'`、`Global` | `has_property = 0`、`get_property_data_size = 'who?'` | I2 |
| 存在デバイス ID、`'srnd'`、`Input` / `Output` | `size = 52`、`tag = 0`、`count = 2`、labels `[1, 2]` | I3 |
| 存在デバイス ID、`'srnd'`、`in_data_size = 12` | `K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR`（`'!siz'`） | I3 |
| PlugIn ID (`1`)、`'stdv'`、`Global` | `size = 4`、`K_AUDIO_OBJECT_UNKNOWN` (`0`) | I4 |
| 存在デバイス ID、`'dflt'` / `'sflt'` / `'saft'` / `'ltnc'`、`Global` | `has_property = 0`、`get_property_data_size = 'who?'` | I5 |
| 存在デバイス ID、`'dflt'` / `'sflt'` / `'saft'` / `'ltnc'`、`Input` / `Output` | `has_property = 1`、`OSStatus = 0` | I5 |
| 未知 ID (`9999`) または未登録スロット ID、任意の有効アドレス | `has_property = 0`、取得系および設定系は `'!obj'` | I6 |
| 有効デバイス ID、未知プロパティ (`'xxxx'`) | `has_property = 0`、取得系および設定系は `'who?'` | I6 |
| `create_device` / `destroy_device` 呼び出し | `K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR` (`'unop'`) | I7 |
| バンドル外テスト環境、`'icon'`、`Global` | `has_property = 0`、`get_property_data_size = 'who?'` | I8 |

## 受けいれ条件

- A1: `cargo test -p voxid-hal-driver` が全件パスし、本 ADR の不変条件 I1 から I8 を検証するテストを含む。
- A2: `cargo clippy -p voxid-hal-driver --all-targets -- -D warnings` が警告 0 件で通過する。
- A3: `scripts/macos/build-driver-bundle.sh` により `Voxid.driver` バンドルが正常にビルドされ、`codesign --verify --deep --strict` を通過する。
- A4: `kAudioDevicePropertyPreferredChannelLayout` および `kAudioDevicePropertyPreferredChannelsForStereo` に対して過小なバッファサイズ（それぞれ `52` バイト未満、`8` バイト未満）を渡した場合に `K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR` を返す。

## テスト設計

`crates/voxid-hal-driver/tests/adr0152_blackhole_libaspl_compliance.rs` を新設し、既存の [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) の `adr0125_i3_a1_safety_offset_and_latency_accept_input_output_scopes` を更新する。

| テスト関数名 | 検証内容 | 対応項目 |
| --- | --- | --- |
| `adr0152_i1_related_devices_returns_self_id` | 存在デバイスの `'akin'` が `Global` で自 ID の 1 要素配列を返す | I1 |
| `adr0152_i2_a4_preferred_channels_for_stereo_io_scope_and_size` | `'dch2'` が `Input`/`Output` で `[1, 2]` を返し、`Global` で拒否され、過小サイズで `'!siz'` を返す | I2, A4 |
| `adr0152_i3_a4_preferred_channel_layout_io_scope_and_size` | `'srnd'` が `Input`/`Output` で 52 バイトのステレオレイアウトを返し、`Global` で拒否され、過小サイズで `'!siz'` を返す | I3, A4 |
| `adr0152_i4_plugin_owner_returns_unknown_object` | PlugIn の `'stdv'` が `K_AUDIO_OBJECT_UNKNOWN` (`0`) を返す | I4 |
| `adr0152_i5_safety_offset_latency_and_default_flags_require_io_scope` | `'dflt'`、`'sflt'`、`'saft'`、`'ltnc'` が `Input`/`Output` で有効かつ `Global` で無効となる | I5 |
| `adr0152_i6_unknown_and_absent_objects_return_bad_object_error` | 未知 ID および非存在スロット ID が `'!obj'` を返し、有効オブジェクトの未知プロパティは `'who?'` を返す | I6 |
| `adr0152_i7_create_and_destroy_device_return_unsupported_operation` | `create_device` と `destroy_device` が `'unop'` を返す | I7 |
| `adr0152_i8_icon_property_is_absent_without_bundle_resource` | バンドル外環境で `'icon'` の `has_property` が `0`、取得系が `'who?'` を返す | I8 |

受けいれ条件 A1 から A3 は、次のコマンドで自動検証する。

```sh
cargo test -p voxid-hal-driver
cargo clippy -p voxid-hal-driver --all-targets -- -D warnings
scripts/macos/build-driver-bundle.sh --profile debug
```

## トレードオフ

`CanBeDefault*`、`SafetyOffset`、および `Latency` の `Global` スコープを拒否することで、もし `Global` スコープのみを問い合わせる古いクライアントが存在すればそのプロパティが見えなくなる。
しかし、CoreAudio の仕様上これらは方向別（`Input` または `Output`）プロパティであり、BlackHole および libASPL の実装とも一致するため、標準準拠を優先して `Global` スコープを禁止する。

また、`kAudioDevicePropertyIcon` をバンドルリソースの存在有無で切り替える設計にしたことで、バンドルにアイコンが同梱されていない現状でも単体テストや実機動作で `kAudioHardwareUnspecifiedError` を返さずに済む。
将来 [scripts/macos/build-driver-bundle.sh](../../scripts/macos/build-driver-bundle.sh) に `Voxid.icns` を追加した際は、本実装のまま自動的に `CFURLRef` が有効化される。

## 参考文献

- Apple macOS SDK `AudioHardwareBase.h`（`kAudioDevicePropertyRelatedDevices`, `kAudioDevicePropertyIcon`, `kAudioDevicePropertyPreferredChannelsForStereo`, `kAudioDevicePropertyPreferredChannelLayout`, `kAudioHardwareBadObjectError`, `kAudioHardwareUnsupportedOperationError`）
- Apple macOS SDK `CoreAudioBaseTypes.h`（`AudioChannelLayout`, `AudioChannelDescription`, `kAudioChannelLayoutTag_UseChannelDescriptions`, `kAudioChannelLabel_Left`, `kAudioChannelLabel_Right`）
- `ExistentialAudio/BlackHole` `BlackHole/BlackHole.c`
- `gavv/libASPL` `src/Device.cpp`、`src/Device.g.cpp`、`src/Driver.cpp`、`src/Bridge.g.cpp`
- [ADR 0125: HAL ドライバのプロパティと仮想オーディオ入出力の修正](0125-fix-hal-driver-properties-and-virtual-audio-io.md)
- [ADR 0131: HAL ドライバの `kAudioDevicePropertyIsHidden` 実装および CoreAudio ABI 整合](0131-fix-hal-driver-ishidden-and-coreaudio-abi.md)
