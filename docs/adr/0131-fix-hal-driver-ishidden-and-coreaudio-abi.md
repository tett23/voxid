# ADR 0131: HAL ドライバの `kAudioDevicePropertyIsHidden` 実装および CoreAudio ABI 整合

Status: accepted

## 文脈

[ADR 0125](0125-fix-hal-driver-properties-and-virtual-audio-io.md) の適用後、`Voxid.driver` を `/Library/Audio/Plug-Ins/HAL/Voxid.driver` へ配置しても macOS の `SPAudioDataType` および Audio MIDI Setup に仮想デバイスが登録されない事象が発生した。
[2026-12-18 の調査記録](../research/2026-12-18-hal-virtual-device-and-160ms-latency.md) により、未登録の直接原因はコード署名やサンドボックスではなく、`Voxid.driver` における `kAudioDevicePropertyIsHidden`（`'hidn'`）の未実装であることが判明した。
`coreaudiod` は `HALS_Device::HasProperty('hidn')` がドライバへ問い合わせず無条件に `1` を返した後に `ObjectGetPropertyData('hidn')` を呼び出すため、`'who?'` を受け取った `HALS_PlugIn.cpp:1518` が例外を捕捉して仮想デバイスをすべて破棄する。

さらに、同調査では `CoreAudio` バイナリ解析と実機プローブにより、ドライバ実装に 6 件の不整合が存在することも特定された。
それらは `initialize()` 内の同期 `PropertiesChanged` 通知、`'piid'` と `Info.plist` のバンドル識別子不一致、デバイスプロパティのスコープ検査不整合、`nsrt`、`sfmt`、`pft ` への `SetPropertyData` 非対応、`will_do_io_operation` の入出力方向未分離、および `AudioServerPlugIn.h` の C ABI 型不完全である。

本 ADR では、これら 7 件の必須修正を [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) に実装し、macOS 実機で `Voxid.driver` の仮想デバイスが登録および動作する仕様を定める。

## 調査した事項

[2026-12-18 の調査記録](../research/2026-12-18-hal-virtual-device-and-160ms-latency.md)、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs)、[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs)、および macOS SDK の `AudioHardwareBase.h` と `AudioServerPlugIn.h` を確認し、以下の事実を確かめた。

1. `kAudioDevicePropertyIsHidden`（`'hidn'`）の欠落：
   `AudioHardwareBase.h`（757 行目）は `kAudioDevicePropertyIsHidden = 'hidn'` を定義している。
   一方、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1329-L1370) のデバイス属性分岐には `'hidn'` が存在せず、`has_property` が `0`、`get_property_data_size` と `get_property_data` が `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR`（`'who?'`）を返す。
2. `initialize()` 内の同期 `PropertiesChanged` 呼び出し：
   [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1043-L1053) の `initialize` は `inst.host` を格納した直後に `poll_shm_names_once` を呼び出している。
   `poll_shm_names_once`（996 行目および 1017 行目）は `emit_poll_notifications` を同期実行するため、`initialize` 完了前にホストの `PropertiesChanged` が発火し、`coreaudiod` 側で `HALS_PlugIn.cpp:912` の `the object is not valid` エラーを引き起こす。
3. `'piid'` と `Info.plist` の不一致：
   [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L19) は `DRIVER_BUNDLE_ID` を `"com.github.tett23.voxid.driver"` と定義しており、`Info.plist` の `CFBundleIdentifier` も同じ値である。
   しかし、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1720-L1725) および単体テスト（2828 行目）は `"com.github.tett23.voxid.hal-driver"` を返している。
4. デバイスプロパティのスコープ検査不整合：
   [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1338-L1370) の `has_property` はデバイス汎用属性を `glob` および `****` に限定している。
   一方、`get_property_data_size`（1547 行目から 1614 行目）と `get_property_data`（1810 行目から 1955 行目）は `addr.scope` を検査していないため、`inpt` または `outp` スコープの問い合わせに対して `has_property` が `0` なのに `get_property_data` が `0`（成功）を返す矛盾が生じる。
5. `nsrt`、`sfmt`、および `pft ` の `SetPropertyData` 非対応：
   [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1431-L1459) の `is_property_settable` および `set_property_data`（2053 行目から 2088 行目）は `K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE`（`'fsiz'`）のみを書き込み可能としている。
   そのため、`K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE`（`'nsrt'`）、`K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT`（`'sfmt'`）、および `K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT`（`'pft '`）に対する `set_property_data` が、現行仕様と一致する 48 kHz ステレオ `f32` の設定であっても `'who?'` を返す。
6. `will_do_io_operation` の方向未分離：
   [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L2185-L2202) の `will_do_io_operation` は `device_id` を無視し、すべてのデバイスで `K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT`（`'read'`）と `K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX`（`'rite'`）の双方に対して `out_will_do = 1` を返す。
7. `AudioServerPlugIn.h` の C ABI 型不完全：
   [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L334-L376) では `inClientProcessID` 引数の型が `UInt32` となっているが、`AudioServerPlugIn.h` では `pid_t`（`i32`）である。
   また、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L155-L165) の `AudioServerPlugInHostInterface` は先頭の `properties_changed` ポインタ（`8` バイト）のみを定義しており、`AudioServerPlugIn.h`（458 行目から 583 行目）が定める 5 ポインタ（`40` バイト）のうち残る 4 ポインタが欠落している。

## 実装すること

### 1. `kAudioDevicePropertyIsHidden`（`'hidn'`）の実装

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) に定数 `K_AUDIO_DEVICE_PROPERTY_IS_HIDDEN: UInt32 = u32::from_be_bytes(*b"hidn")` を追加する。
`HalObjectKind::InputDevice` および `HalObjectKind::OutputDevice` について、`has_property` は `glob`、`inpt`、`outp`、および `****` スコープで `1` を返す。
`get_property_data_size` は `size_of::<UInt32>()`（`4` バイト）を返し、`get_property_data` は非隠しを示す `0_u32` を返す。

### 2. `initialize()` 中の同期 `PropertiesChanged` 抑止

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) の `initialize` 内では、共有メモリの接続と初期デバイス状態の構築を内部同期のみで行い、`emit_poll_notifications` を同期呼び出ししない。
具体的には、通知の有無を引数または分離関数で制御し、`initialize` からは `poll_shm_updates` 相当の内部状態更新のみを実行する。
`PropertiesChanged` のホスト通知は、`initialize` 復帰後に起動済みの監視スレッドおよび `start_io`、`stop_io`、または外部からの `set_object_display_name` からのみ発行する。

### 3. `'piid'` と `Info.plist` `CFBundleIdentifier` の統一

`K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID`（`'piid'`）の返却文字列を、`crates/voxid/src/driver/mod.rs` の `DRIVER_BUNDLE_ID`（`"com.github.tett23.voxid.driver"`）へ統一する。
本変更により、[ADR 0125](0125-fix-hal-driver-properties-and-virtual-audio-io.md) の `I6` が境界例として想定していた `"com.github.tett23.voxid.hal-driver"` の文字列値を更新し、`macos.rs` の該当単体テストも `DRIVER_BUNDLE_ID` を検証するよう改める。

### 4. デバイスプロパティのスコープ検査統一

`HalObjectKind::InputDevice` および `HalObjectKind::OutputDevice` のプロパティについて、`has_property`、`get_property_data_size`、および `get_property_data` で共通のスコープ判定ヘルパを使用する。
`K_AUDIO_DEVICE_PROPERTY_IS_HIDDEN` を含むスコープ非依存の汎用属性か方向別属性かを統一表または共通関数で判定し、`has_property` が `0` を返すスコープに対しては `get_property_data_size` および `get_property_data` も必ず `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返す。

### 5. `nsrt`、`sfmt`、および `pft ` の `SetPropertyData` 対応

デバイスの `K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE`（`'nsrt'`）、およびストリームの `K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT`（`'sfmt'`）と `K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT`（`'pft '`）を `is_property_settable` で設定可能（`1`）とする。
`set_property_data` において、`nsrt` には `Float64` の `48000.0`（`f64::from(SAMPLE_RATE_HZ)`）と一致する値のみを受け入れて `K_AUDIO_HARDWARE_NO_ERROR` を返す。
`sfmt` および `pft ` には `default_stream_asbd()` と完全一致する `AudioStreamBasicDescription`（48 kHz、Linear PCM、32-bit float packed、2 チャンネル）のみを受け入れて `K_AUDIO_HARDWARE_NO_ERROR` を返す。
サイズ不正時は `K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR` を返し、対応範囲外のサンプルレートまたはフォーマットが渡された場合は `K_AUDIO_DEVICE_UNSUPPORTED_FORMAT_ERROR`（`u32::from_be_bytes(*b"!dat")`）を返す。

### 6. 方向別の `will_do_io_operation` 分離

`will_do_io_operation` は `classify_object_id(device_id)` で対象デバイスの方向を判定する。
`HalObjectKind::InputDevice`（CoreAudio 側 `sdir=0`、アプリからドライバへの出力先）は `K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX`（`'rite'`）に対してのみ `out_will_do = 1` を返す。
`HalObjectKind::OutputDevice`（CoreAudio 側 `sdir=1`、ドライバからアプリへの入力元）は `K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT`（`'read'`）に対してのみ `out_will_do = 1` を返す。
それ以外の操作 ID および不明な `device_id` に対しては `out_will_do = 0` を返す。

### 7. `AudioServerPlugIn.h` C ABI 型の補完

`has_property`、`is_property_settable`、`get_property_data_size`、`get_property_data`、および `set_property_data` の `client_process_id` 引数型を `UInt32` から `pid_t`（`pub type pid_t = i32;`）へ変更する。
`AudioServerPlugInHostInterface` 構造体に、`properties_changed` に続く 4 つの関数ポインタ（`copy_from_storage`、`write_to_storage`、`delete_from_storage`、`request_device_configuration_change`）を追加し、構造体サイズを `40` バイト（5 ポインタ）へ揃える。

## 実装しないこと

- Bluetooth A2DP 出力デバイス（`AirPods Pro` など）に起因する `160.0 ms`（`7680 frames`）モニタ遅延の UI 計算式変更や警告閾値の変更。
- `48000 Hz` ステレオ `f32` 以外のサンプルレートやチャンネル数への動的切り替え対応。
- `AudioServerPlugInHostInterface` の `copy_from_storage` 等 4 関数をドライバ側から能動的に呼び出す永続化機能の追加。

## 型とデータ構造

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) に以下の型エイリアスと定数を追加する。

```rust
pub type pid_t = i32;

/// CoreAudio `kAudioDevicePropertyIsHidden` (`'hidn'`)。
pub const K_AUDIO_DEVICE_PROPERTY_IS_HIDDEN: UInt32 = u32::from_be_bytes(*b"hidn");

/// CoreAudio `kAudioDeviceUnsupportedFormatError` (`'!dat'`)。
pub const K_AUDIO_DEVICE_UNSUPPORTED_FORMAT_ERROR: OSStatus = 0x2164_6174;
```

`AudioServerPlugInHostInterface` は `AudioServerPlugIn.h`（458 行目から 583 行目）と同一レイアウトの 5 ポインタ（`40` バイト）として定義する。

```rust
#[repr(C)]
pub struct AudioServerPlugInHostInterface {
    pub properties_changed: Option<
        unsafe extern "C" fn(
            *mut AudioServerPlugInHostInterface,
            AudioObjectID,
            UInt32,
            *const AudioObjectPropertyAddress,
        ) -> OSStatus,
    >,
    pub copy_from_storage: Option<
        unsafe extern "C" fn(
            *mut AudioServerPlugInHostInterface,
            *const c_void,
            *mut *const c_void,
        ) -> OSStatus,
    >,
    pub write_to_storage: Option<
        unsafe extern "C" fn(
            *mut AudioServerPlugInHostInterface,
            *const c_void,
            *const c_void,
        ) -> OSStatus,
    >,
    pub delete_from_storage: Option<
        unsafe extern "C" fn(
            *mut AudioServerPlugInHostInterface,
            *const c_void,
        ) -> OSStatus,
    >,
    pub request_device_configuration_change: Option<
        unsafe extern "C" fn(
            *mut AudioServerPlugInHostInterface,
            AudioObjectID,
            UInt64,
            *mut c_void,
        ) -> OSStatus,
    >,
}
```

## 不変条件

- `I1`: 存在する仮想デバイスに対して `K_AUDIO_DEVICE_PROPERTY_IS_HIDDEN`（`'hidn'`）を `glob`、`inpt`、`outp`、または `****` スコープで問い合わせたとき、`has_property` は `1`、`get_property_data_size` は `4`、`get_property_data` は `0_u32` を返す。
- `I2`: 有効な共有メモリが存在する状態で `initialize` を呼び出しても、その呼び出しが完了するまでの間に `AudioServerPlugInHostInterface::properties_changed` は一度も呼ばれない。
- `I3`: プラグインオブジェクトの `K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID`（`'piid'`）は `voxid::driver::DRIVER_BUNDLE_ID`（`"com.github.tett23.voxid.driver"`）と一致する `CFStringRef` を返す。
- `I4`: 任意の `HalObjectKind` とプロパティアドレスについて、`has_property` が `0` を返す場合は `get_property_data_size` と `get_property_data` の双方も `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返す。
- `I5`: デバイスの `'nsrt'` およびストリームの `'sfmt'` と `'pft '` は `is_property_settable` で `1` を返し、48 kHz ステレオ `f32` に完全一致する値での `set_property_data` は `K_AUDIO_HARDWARE_NO_ERROR`、不一致の値は `K_AUDIO_DEVICE_UNSUPPORTED_FORMAT_ERROR`（`'!dat'`）を返す。
- `I6`: `will_do_io_operation` は `InputDevice` に対して `'rite'` のみ `out_will_do = 1`、かつ `OutputDevice` に対して `'read'` のみ `out_will_do = 1` を返す。
- `I7`: `size_of::<AudioServerPlugInHostInterface>()` は常に `40` バイトであり、プロパティ関数の `client_process_id` 引数は `pid_t`（`i32`）型を持つ。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 存在する仮想デバイスへの `'hidn'` 問い合わせ（`glob`/`inpt`/`outp`/`****`） | `has=1`、サイズ `4` バイト、値 `0_u32` | `I1` |
| 有効デバイスを保持した SHM が存在する状態での `initialize` 呼び出し | 復帰前の `properties_changed` 呼び出し回数 `0` | `I2` |
| プラグインへの `'piid'` 問い合わせ | `"com.github.tett23.voxid.driver"` が返る | `I3` |
| デバイス汎用属性に対する `inpt` スコープでの `has_property` / `get_property_data*` | `has=0`、サイズとデータ取得ともに `'who?'` | `I4` |
| `'nsrt'` への `48000.0` と `44100.0` 設定、および `'sfmt'`/`'pft '` への一致値と不一致値設定 | 一致値は `0`、不一致値は `'!dat'`、サイズ不正は `'!siz'` | `I5` |
| `InputDevice` への `'rite'` / `'read'` と `OutputDevice` への `'read'` / `'rite'` | `InputDevice` は `'rite'` のみ `1`、`OutputDevice` は `'read'` のみ `1` | `I6` |
| `size_of::<AudioServerPlugInHostInterface>()` の評価 | `40` バイトと一致 | `I7` |

## 受けいれ条件

- `A1`: `cargo test -p voxid-hal-driver` で `kAudioDevicePropertyIsHidden`（`'hidn'`）の `has_property`、`get_property_data_size`、および `get_property_data` を検証できる。
- `A2`: `cargo test -p voxid-hal-driver` で `initialize()` 実行中に `PropertiesChanged` が同期発火しないことを検証できる。
- `A3`: `cargo test -p voxid-hal-driver` で `'piid'` が `DRIVER_BUNDLE_ID`（`"com.github.tett23.voxid.driver"`）を返すことを検証できる。
- `A4`: `cargo test -p voxid-hal-driver` でデバイスプロパティの `has_property` と `get_property_data_size` / `get_property_data` のスコープ判定が一致することを検証できる。
- `A5`: `cargo test -p voxid-hal-driver` で `'nsrt'`、`'sfmt'`、および `'pft '` の `set_property_data` が 48 kHz ステレオ `f32` を受理し、非対応値を `'!dat'` で拒否することを検証できる。
- `A6`: `cargo test -p voxid-hal-driver` で `will_do_io_operation` が `InputDevice` と `OutputDevice` の方向別に `'rite'` / `'read'` のみを許可することを検証できる。
- `A7`: `cargo test -p voxid-hal-driver` で `size_of::<AudioServerPlugInHostInterface>() == 40` を検証できる。
- `A8`: 実装後の `Voxid.driver` を macOS の `/Library/Audio/Plug-Ins/HAL/Voxid.driver` へ再インストールし、`coreaudiod` 再起動後に `system_profiler SPAudioDataType` と Audio MIDI Setup に仮想入出力デバイスが表示され、`HALS_PlugIn.cpp:1518` および `HALS_PlugIn.cpp:912` のエラーが発生しない。

## テスト設計

自動テストは [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) のテストモジュール（または `crates/voxid-hal-driver/tests/`）へ追加し、各テスト名に `adr0131_i<番号>_...` または `adr0131_a<番号>_...` の接頭辞を付ける。
`A8` の実機検証は、ドライバのビルドおよび再インストール後に `system_profiler SPAudioDataType`、Audio MIDI Setup の目視確認、および `/usr/bin/log show` による `coreaudiod` ログ確認で実施する。

## トレードオフ

デバイス汎用属性のスコープを `has_property` に合わせて `glob` および `****` のみに揃えるか、`inpt` と `outp` も許容するかについては、`has_property` の現行仕様（`glob` / `****` 限定）へ `get_property_data_size` と `get_property_data` を揃える方針を採る。
CoreAudio の `HALS_PlugInDevice` は汎用属性を常に `glob` で照会し、AUHAL 等も `has_property` が `0` を返すスコープへの読み出し失敗を前提としているため、ドライバ側の自己矛盾をなくす方が安全である。

また、`'nsrt'`、`'sfmt'`、および `'pft '` の `set_property_data` は動的リサンプリングを実装せず、現在値と一致する 48 kHz ステレオ `f32` のみを受理して `NoError` を返す。
これにより、設定確認のために同一フォーマットを再書き込みする DAW や Audio MIDI Setup の互換性を保ちつつ、非対応フォーマットの要求を `'!dat'` で正しく拒否できる。

## 参考文献

- [2026-12-18 macOS HAL 仮想デバイス未登録および 160.0 ms モニタ遅延の根本原因調査](../research/2026-12-18-hal-virtual-device-and-160ms-latency.md)
- [ADR 0125: HAL ドライバのプロパティ適合性修正と仮想オーディオ I/O 接続](0125-fix-hal-driver-properties-and-virtual-audio-io.md)
- Apple macOS SDK `AudioHardwareBase.h` (`kAudioDevicePropertyIsHidden`, `kAudioDeviceUnsupportedFormatError`)
- Apple macOS SDK `AudioServerPlugIn.h` (`AudioServerPlugInHostInterface`, `AudioServerPlugInDriverInterface`)
