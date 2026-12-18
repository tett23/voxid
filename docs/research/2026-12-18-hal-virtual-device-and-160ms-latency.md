# macOS HAL 仮想デバイス未登録および 160.0 ms モニタ遅延の根本原因調査

## 概要

本調査では、`Voxid.driver`（`ADR 0117`・`0118`・`0125` 適用済み、2026-12-18 16:55 に `/Library/Audio/Plug-Ins/HAL/Voxid.driver` へ再インストール済み）が `coreaudiod` / `SPAudioDataType` に仮想デバイスとして登録されない原因と、GUI に `High monitor latency: 7680 frames (160.0 ms)` が表示される原因、および `Core-Audio-Driver-Service.helper.xpc`・`CoreAudio.framework`・`AudioServerPlugIn.h` の全要件を一次情報と実機ハーネスから特定した。

仮想デバイス未登録の直接原因はコード署名やサンドボックスによるロード拒否ではなく、`Voxid.driver` における **`kAudioDevicePropertyIsHidden`（`'hidn'`）の未実装**である。`coreaudiod` は `Voxid.driver` を `com.apple.audio.Core-Audio-Driver-Service.helper`（`PID 9367`、**非サンドボックス**）上に正常ロードし、`/voxid-shm-v1` から仮想デバイスを生成して `HALS_Device::Activate` まで進むが、`UpdateDeviceArrivalTime()` 内の `IsHidden()` が `HALS_Device::HasProperty('hidn')` の無条件 `1` 判定を経由してドライバへ `ObjectGetPropertyData('hidn')` を発行し、`Voxid.driver` が `2003332927`（`'who?'` = `kAudioHardwareUnknownPropertyError`）を返すため `HALS_PlugIn.cpp:1518` で例外捕捉されてデバイスが破棄される。

さらに `Core-Audio-Driver-Service.helper`・`CoreAudio` バイナリ網羅解析・実機バンドル `Voxid.driver` への `CFPlugIn` プローブを通じ、次の不整合と環境挙動をすべて確定させた。`/Library/Preferences/Audio/Data` は `0o777` でありながら `com.apple.rootless`（`AudioSettings`）属性を持つため非特権アプリ `voxid-gui` は書き込めず（`EPERM`）、POSIX SHM `/voxid-shm-v1` が実動経路となる。`Voxid.driver` 実装には `'hidn'` 未実装に加え、`'piid'` と `Info.plist` の不一致、`initialize()` 内の同期 `PropertiesChanged` 呼び出し、Device の `has_property` と `get_property_data*` 間のスコープ検査不整合、`nsrt`/`sfmt`/`pft ` の `SetPropertyData` 非対応、`will_do_io_operation` の入出力方向無区別、`inClientProcessID` 型不整合、`AudioServerPlugInHostInterface` 構造体不整合が存在する。

`High monitor latency: 7680 frames (160.0 ms)` は `voxid` の ASRC やリングバッファ遅延ではなく、デフォルト出力デバイス `AirPods Pro`（A2DP 48 kHz 再生モード）が CoreAudio の `kAudioDevicePropertyLatency`（`outp` スコープ）として報告する **7680 frames（48,000 Hz 換算で 160.0 ms）の Bluetooth 出力デバイス遅延**を `MacOsDirectOutputDriver` がそのまま UI 警告閾値（10.0 ms = 480 frames）と比較して表示している結果である。また CoreAudio 上で `AirPods Pro` の入力（`...:input`）と出力（`...:output`）は別 `AudioObjectID`・別 `DeviceUID` であるため、入力を有効化しても `FullDuplexCallback` 条件（同一 UID）は成立しない。

## 範囲と方法

- **対象リポジトリとリビジョン**: `/Users/tett23/repositories/src/github.com/tett23/voxid`、コミット `c81f402970c8e80c47ca552ad443550c2278b1e2`（初回調査時のベースは `ced093ccd04741631f663347aa48303a817d7633`）
- **実機環境**: macOS 27.0（Build `26A428`, `arm64`）、稼働中プロセス `voxid-gui`（`PID 7459`）、`/Library/Audio/Plug-Ins/HAL/Voxid.driver`、`Core Audio Driver (Voxid.driver)`（`PID 9367`、`_coreaudiod`）
- **調査経路**:
  1. 16:55 再起動前後の統合システムログ取得（`/usr/bin/log show --start "2026-12-18 16:55:06" --end "2026-12-18 16:55:09" --style compact`）
  2. `Core-Audio-Driver-Service.helper.xpc`・`Core-Audio-Driver-Service.xpc`・`DriverHelper.xpc`・`SandboxHelper.xpc` のバイナリ記号（`nm` / `otool` / `strings`）、`codesign -d --entitlements -`、`sandbox_check()`（`libsystem_sandbox.dylib`）による実プロセス `PID 9301` / `9304` / `9317` / `9367` 検査、および `/Library/Preferences/Audio/Data` の `xattr` / `open()` 検査
  3. `/usr/sbin/coreaudiod`（`CoreAudio.framework`）の `lldb` 逆アセンブルと定数テーブル抽出（`HALS_PlugIn`・`HALS_PlugInDevice`・`HALS_PlugInStream`・`HALS_Device`・`HALS_PlugInEngine`・`HALS_UCRemotePlugIn`）
  4. 実機 `/Library/Audio/Plug-Ins/HAL/Voxid.driver` を `CFPlugInCreate` -> `CFPlugInInstanceCreate` -> `QueryInterface` -> `Initialize` -> 全プロパティ・`SetPropertyData`・I/O ライフサイクルまで呼ぶテストハーネス実行（`DYLD_INSERT_LIBRARIES` による `shm_open` 分離で稼働中 `/voxid-shm-v1` に非干渉で検証）、および `clang` による C ABI 構造体サイズ・オフセット検証
  5. `cargo test -p voxid-hal-driver -- --test-threads=1` の全テスト実行と、`crates/voxid/src/io.rs`・`io_macos.rs`・`backend/shm.rs`・`ui_state/mod.rs`・`crates/voxid-gui/src/app.rs` のコード読解

## 詳細

### 1. `Core-Audio-Driver-Service.helper.xpc` のサンドボックスと SHM / ファイルフォールバック挙動

```mermaid
flowchart TD
  A["voxid-gui (UID 501): open_default()"] --> B["open(/Library/Preferences/Audio/Data/voxid-shm-v1, O_CREAT)"]
  B -->|"xattr com.apple.rootless=AudioSettings により EPERM (errno=1)"| C["shm_open(/voxid-shm-v1, O_CREAT|O_EXCL|O_RDWR, 0666) 成功"]
  C --> D["Core-Audio-Driver-Service.helper [PID 9367, _coreaudiod]"]
  D --> E["open_existing_file(/Library/Preferences/Audio/Data/voxid-shm-v1) -> ENOENT"]
  E --> F["shm_open(/voxid-shm-v1, O_RDWR, 0) 成功 (sandbox_check=0)"]
```

`com.apple.audio.Core-Audio-Driver-Service.helper`（`PID 9367`）は `.sb` プロファイルや `sandbox_init` 呼び出しを持たない**非サンドボックスプロセス**であり、`/voxid-shm-v1` への接続にサンドボックス障壁は存在しない。一方で `/Library/Preferences/Audio/Data` には `com.apple.rootless = AudioSettings` 拡張属性が付与されており、システム保護（SIP）により `com.apple.rootless.storage.AudioSettings` エンタイトルメントを持たないプロセスからのファイル作成を拒否する。

| 調査項目 | 確認した事実 | 根拠 |
| --- | --- | --- |
| XPC バイナリのエンタイトルメント | `com.apple.audio.Core-Audio-Driver-Service.helper` と `.xpc` は `com.apple.private.audio.driver-host=true` と `com.apple.security.cs.disable-library-validation=true` のみを保持し、`com.apple.rootless.storage.AudioSettings` は持たない（同権限を持つのは `DriverHelper.xpc` のみ） | `codesign -d --entitlements -` |
| `sandbox_init` / 埋め込み `.sb` の有無 | `nm -u` 上で `SandboxHelper` は `_sandbox_init_with_parameters` を呼ぶのに対し、`Core-Audio-Driver-Service.helper` は `_sandbox_extension_consume`・`_sandbox_extension_issue_iokit_registry_entry_class`・`_sandbox_extension_issue_mach` のみをインポートし、`main` や `load_driver` 内に `sandbox_init` 呼び出しも埋め込み `.sb` 文字列も存在しない | `nm -u`, `otool -tV`, `strings -a`, `lldb` `main` 逆アセンブル |
| 実機プロセス `PID 9367` のサンドボックス状態 | `libsystem_sandbox.dylib` の `sandbox_check(pid, None, 0)` で `coreaudiod`（`9301`）と `SandboxHelper`（`9304`）は `1`（サンドボックス有効）、`DriverHelper`（`9317`）と `Core Audio Driver (Voxid.driver)`（`9367`）は `0`（**非サンドボックス**）を返す。`sandbox_check(9367, "ipc-posix-shm*", 0)` も `0`（許可）である | `libsystem_sandbox.dylib` `sandbox_check` 実機実行 |
| `/Library/Preferences/Audio/Data` の書込・読込権限 | ディレクトリ自体は `drwxrwxrwx@ 2 _coreaudiod _coreaudiod` だが `xattr com.apple.rootless = AudioSettings` が付いており、非特権ユーザ（`UID 501`）の `open(..., O_CREAT, 0o666)` は `errno=1 (EPERM)` で失敗する（ディレクトリは空）。そのため `MacOsShmAudioBackend::open_default()`（`crates/voxid/src/backend/shm.rs:704-713`）は常に POSIX SHM `/voxid-shm-v1` へフォールバックし、ドライバ側 `try_open_shm_arena`（`crates/voxid-hal-driver/src/macos.rs:932-945`）も `ENOENT` 後に `shm_open("/voxid-shm-v1")` で成功する | `ls -lde@`, `xattr -p com.apple.rootless`, `os.open` 実機検証、`/Library/Preferences/Audio/Data` 実状態 |

補足として、`Core-Audio-Driver-Service.helper` 内の `sandbox_extension_issue_iokit_registry_entry_class` / `sandbox_extension_issue_mach` は `Info.plist` の `AudioServerPlugIn_IOKitUserClients` / `AudioServerPlugIn_MachServices`（`AudioServerPlugIn.h:44-53`）用であり、`com.apple.audio.coreaudiod.sb:164-167` と対になる共通 `AudioHAL` Portal コードである。また `Core-Audio-Driver-Service.helper` が非サンドボックスであっても、`coreaudiod` 本体（`com.apple.audio.coreaudiod.sb:141`）も `allow ipc-posix-shm` を持つため POSIX SHM 経路に支障はない。

### 2. `CoreAudio` バイナリ網羅解析と実機 `Voxid.driver` 突合結果

#### 2.1 仮想デバイス登録失敗の因果経路（16:55 実機ログ）

```mermaid
flowchart TD
  A["coreaudiod[9301] 起動・HAL Plugin 読み込み"] --> B["Core-Audio-Driver-Service.helper[9367] に Voxid.driver ロード (16:55:07.029)"]
  B --> C["/voxid-shm-v1 接続成功: 1000(voxid-out-0), 1001(voxid-out-1) を返却"]
  C --> D["HALS_PlugIn::RebuildDeviceList -> HALS_Device::Activate (ID 166/169)"]
  D --> E["HALS_Device.cpp:210 activating device 166: voxid-out-0"]
  E --> F["HALS_Device::UpdateDeviceArrivalTime (0x183f81ec8) -> HALS_Device::IsHidden (0x183e85484)"]
  F --> G["HALS_PlugInDevice::GetPropertyData('hidn') -> HasProperty('hidn')"]
  G --> H["HALS_Device::HasProperty('hidn') (0x183f903e0) が無条件で 1 を返却 (Driver 未照会)"]
  H --> I["HALS_UCRemotePlugIn::ObjectGetPropertyData('hidn', 'glob', 0) (0x183c556b4)"]
  I --> J["Voxid.driver が 2003332927 ('who?') を返却 -> CAException 送出"]
  J --> K["HALS_PlugIn.cpp:1518 Caught exception trying to add device -> RemoveDevice で破棄"]
```

#### 2.2 `HasProperty` 未照会経路・無条件 `1` 経路を含む全プロパティ網羅表

`CoreAudio` 内の `HALS_PlugIn`・`HALS_PlugInDevice`・`HALS_PlugInStream`・`HALS_Device`・`HALS_PlugInEngine` を逆アセンブルし、実機 `/Library/Audio/Plug-Ins/HAL/Voxid.driver` の実測結果と突合した。特に重要なのは、**(A) `HasProperty` を一切呼ばずに直接 `GetPropertyData*` を呼ぶプロパティ**と、**(B) `HALS_Device::HasProperty` がドライバへ聞かず無条件に `1` を返すため結果的に `GetPropertyData` 実装が必須となるプロパティ**の 2 種類である。

| オブジェクト | FourCC | 経路分類（`CoreAudio` 解析） | 期待型・サイズ・スコープ | 実機 `Voxid.driver` 応答（`macos.rs`） | 突合判定 |
| --- | --- | --- | --- | --- | --- |
| PlugIn (`1`) | `'bcls'` / `'clas'` | 基底・クラス | `UInt32` (4B) `'aobj'` / `'aplg'`, `glob` | `has=1, rc=0, sz=4` (`'aobj'` / `'aplg'`) | OK |
| PlugIn (`1`) | `'lnam'` / `'lmak'` / `'rsrc'` | 名称・製造元・リソース | `CFStringRef` (8B), `glob` | `has=1, rc=0, sz=8` (`"Voxid"` / `"voxid"` / `""`) | OK |
| PlugIn (`1`) | `'piid'` | Bundle ID | `CFStringRef` (8B), `glob` | `has=1, rc=0, sz=8` (`"com.github.tett23.voxid.hal-driver"`) | **不整合**（`Info.plist` は `"com.github.tett23.voxid.driver"`） |
| PlugIn (`1`) | `'dev#'` | **(A) `RebuildDeviceList` が `HasProperty` なしで直接 `GetSize`/`GetData`** | `[AudioObjectID]` (`4*N` B), `glob` | `has=1, rc=0, sz=8` (`[100, 1000]`) | OK |
| PlugIn (`1`) | `'ownd'` | 所有オブジェクト | `[AudioObjectID]` (qualifier `'aobj'`/`'adev'`), `glob` | `has=1, rc=0, sz=8` (`[100, 1000]`) | OK |
| PlugIn (`1`) | `'uidd'` | UID 変換 | `AudioObjectID` (4B), qualifier=`CFStringRef`, `glob` | `has=1, rc=0, sz=4` (`1000` for `"voxid-out-0"`) | OK |
| PlugIn (`1`) | `'box#'`/`'clk#'`/`'end#'`/`'tran'`/`'cust'` | 任意 / TransportManager のみ | `RebuildDeviceList` は `is_transport_manager != 0` 時のみ `'tran'` 照会 | `has=0, rc='who?'` | OK（問題なし） |
| Device (`100`/`1000`) | `'clas'` | **(A) `RebuildDeviceList` が `HasProperty` なしで直接 `GetData`** | `UInt32` (4B) `'adev'`, `glob` | `has=1, rc=0, sz=4` (`'adev'`) | OK |
| Device (`100`/`1000`) | `'uid '` | **(A) `HALS_PlugInDevice` ctor が `HasProperty` なしで直接 `GetData`** | `CFStringRef` (8B), `glob` | `has=1, rc=0, sz=8` (`"voxid-in-0"` / `"voxid-out-0"`) | OK（ただし `inpt`/`outp` 時はスコープ不整合） |
| Device (`100`/`1000`) | `'stm#'` | **(A) `UpdateStreams` が `inpt`/`outp` で `HasProperty` なしで直接 `GetSize`/`GetData`** | `[AudioObjectID]` (4B/0B), `inpt`/`outp`/`glob` | `has=1, rc=0`, 該当側 4B・非該当側 0B | OK |
| Device (`100`/`1000`) | `'ctrl'` | **(A) `UpdateControls` が `glob` で `HasProperty` なしで直接 `GetSize`/`GetData`** | `[AudioObjectID]` (0B), `glob` | `has=1, rc=0, sz=0`（ただし `inpt`/`outp` 時はスコープ不整合） | 要スコープ整合 |
| Device (`100`/`1000`) | `'hidn'` / `'hdnq'` | **(B) `HALS_Device::HasProperty` が無条件 `1` -> `IsHidden()` が `GetData` 直接呼出** | `UInt32` (4B) `0` = 表示, `glob` | **`has=0, sz_rc='who?', dt_rc='who?'`** | **致命的欠落（デバイス全破棄）** |
| Device (`100`/`1000`) | `'clkd'` / `'ring'` / `'livn'` / `'tran'` | **(B) `HALS_Device::HasProperty` が無条件 `1` -> `GetData` 直接呼出** | `UInt32` (4B), `glob` (`ring >= 10923`) | `has=1, rc=0, sz=4` (`clkd=0`, `ring=16384`, `livn=1`, `tran='virt'`) | OK（ただし `inpt`/`outp` 時はスコープ不整合） |
| Device (`100`/`1000`) | `'goin'` | `HALS_Device::HasProperty` 無条件 `1`（`HALS_PlugInDevice` はローカル `[x22, #0x640]` で応答） | `UInt32` (4B), `glob` | `has=1, rc=0, sz=4` (`start_io` で `1`、通知発火) | OK |
| Device (`100`/`1000`) | `'saft'` / `'ltnc'` | **(B) `HALS_Device::HasProperty` がストリーム有無で `1` -> `GetData` 直接呼出** | `UInt32` (4B), `inpt`/`outp`/`glob` | `has=1, rc=0, sz=4` (`0`) | OK |
| Device (`100`/`1000`) | `'dflt'` / `'sflt'` | `HALS_PlugInDevice::GetPropertyData` が `RemoteHasProperty` を事前確認してフォールバック | `UInt32` (4B), `inpt`/`outp` | `has=1, rc=0, sz=4`（該当方向 `1`、逆方向 `0`） | OK |
| Device (`100`/`1000`) | `'slay'` | ストリーム構成（`AudioBufferList`） | 非空 24B / 空 8B (`offsetof(AudioBufferList, mBuffers)`), `inpt`/`outp` | `has=1, rc=0, sz=24 / 8`（C ABI 一致確認済み） | OK |
| Device (`100`/`1000`) | `'ownd'` | 所有ストリーム（qualifier `'aobj'`/`'astr'`） | `[AudioObjectID]` (4B/0B), `inpt`/`outp`/`glob` | `has=1, rc=0, sz=4 / 0` | OK |
| Device (`100`/`1000`) | `'nsr#'` | `HALS_PlugInDevice` がストリームの `'pfta'` から算出（ドライバ呼出も可） | `AudioValueRange` (16B), `glob` | `has=1, rc=0, sz=16` (`48000..48000`) | OK |
| Device (`100`/`1000`) | `'nsrt'` | `HALS_IODevice::GetNominalSampleRate` 未設定時に `RemoteGetData` | `Float64` (8B), `glob` | `has=1, set=0, rc=0, sz=8` (`48000.0`) / `SetPropertyData` は `'who?'` | **互換課題**（`Set` 48kHz 未受理）・スコープ不整合 |
| Device (`100`/`1000`) | `'fsiz'` / `'fsz#'` | `HALS_Device` / クライアントから照会・設定 | `UInt32` (4B) / `AudioValueRange` (16B) | `fsiz`: `set=1`, `512` (`Set(512)=0`) / `fsz#`: `16B` (`64..4096`) | `fsiz` の `inpt`/`outp` 時スコープ不整合 |
| Device (`100`/`1000`) | `'bcls'` / `'stdv'` / `'lnam'` / `'lmak'` / `'muid'` | 基本属性・文字列 | `UInt32` (4B) / `CFStringRef` (8B), `glob` | `has=1, rc=0` | スコープ不整合あり（`inpt`/`outp` で `has=0` なのに `GetData=0`） |
| Device (`100`/`1000`) | `'akin'` / `'capp'` / `'srnd'` / `'clok'` / `'cstb'` / `'resc'` / `'resf'` | `HALS_PlugInDevice` が `RemoteHasProperty` を事前確認し、未実装時は既定値へフォールバック | 任意属性 | `has=0, rc='who?'` | OK（フォールバック確認済み） |
| Device (`100`/`1000`) | `'dch2'` / `'icon'` / `'lmod'` / `'lchn'` | `'dch2'` は `ReadSetting` ローカル処理。`'icon'`/`'lmod'`/`'lchn'` は `RemoteHasProperty` 確認 | 任意属性 | `has=0, rc='who?'` | OK（必須でないこと確認済み） |
| Stream (`200`/`1100`) | `'pfta'` | **(A) `HALS_PlugInStream::BuildFormatList` が `HasProperty` なしで直接 `GetSize`/`GetData`** | `AudioStreamRangedDescription` (56B), `glob` | `has=1, rc=0, sz=56` | OK（C ABI 一致確認済み） |
| Stream (`200`/`1100`) | `'sact'` / `'sdir'` / `'term'` / `'schn'` / `'ltnc'` / `'sfmt'` / `'pft '` / `'sfma'` / `'bcls'` / `'clas'` / `'stdv'` | Stream 必須属性群 | `UInt32` (4B) / `ASBD` (40B) / `Ranged` (56B), `glob` のみ | `has=1, rc=0`（4B / 40B / 56B） | `sfmt`/`pft ` の `SetPropertyData` が `'who?'`（**互換課題**） |

なお、`macos.rs:1338-1370` の `has_property` が Device 汎用属性を `glob`/`****` のみに制限しているのに対し、`get_property_data_size`（`1547-1614`）と `get_property_data`（`1810-1955`）が `addr.scope` を検査していないため、実機プローブでは `inpt`/`outp` スコープの `'ctrl'`・`'nsrt'`・`'fsiz'`・`'clkd'`・`'livn'`・`'goin'`・`'uid '`・`'lnam'`・`'tran'` に対し **`has=0`・`is_property_settable='who?'` なのに `get_property_data_size=0`・`get_property_data=0`** という自己矛盾が観測された。

### 3. `Initialize` / `StartIO` / `GetZeroTimeStamp` / `WillDoIOOperation` / `DoIOOperation` と ABI 実機検証

実機 `/Library/Audio/Plug-Ins/HAL/Voxid.driver` を `CFPlugInCreate` -> `CFPlugInInstanceCreate` -> `QueryInterface` -> `Initialize` -> I/O ライフサイクルで実行し、全関数・構造体 ABI を検証した。

| 検証項目 | 実測結果・C ABI 照合 | 位置・詳細 |
| --- | --- | --- |
| `CFPlugIn` ロードと vtable | `CFPlugInCreate` / `CFPlugInInstanceCreate` / `QueryInterface` (`hr=0`) すべて正常。`sizeof(AudioServerPlugInDriverInterface) = 184` bytes（23 ポインタ）で完全一致 | `macos.rs:312-422`, `694-749` |
| `initialize()` 内の同期通知 | `initialize()` 復帰前に `[HOST PropertiesChanged DURING_INIT] obj=1 sel='dev#'` と `sel='ownd'` が同期発火することを実機バンドルで確認。`coreaudiod` 側では `HALS_PlugIn.cpp:912` の `the object is not valid` エラー（`16:55:06.719`, `16:55:07.350`, `16:55:07.753`）の原因となる | `macos.rs:1043-1053` |
| `AddDeviceClient` / `StartIO` / `StopIO` / `RemoveDeviceClient` | Device `100`・`1000` とも `rc=0`。`StartIO` と `StopIO` の `0<->1` 遷移で `PropertiesChanged('goin')` が発火 | `macos.rs:1101-1115`, `2090-2142` |
| `GetZeroTimeStamp` | Device `100`・`1000` とも `rc=0`（例: `sample=0.0, host=26272175334345, seed=1`）、単体テストで 360 ms 経過後の単調増加を確認 | `macos.rs:2144-2183` |
| `WillDoIOOperation` | `HALS_PlugInEngine::_FirstIOThreadStarted` が 10 種すべての OperationID を照会する。`Voxid.driver` は全 10 種で `rc=0` を返すが、**Device `100`（`sdir=0` 出力専用）でも `'read'` に `will=1`、Device `1000`（`sdir=1` 入力専用）でも `'rite'` に `will=1`** を返す（方向に応じた分離が望ましい） | `macos.rs:2185-2202` |
| `BeginIOOperation` / `DoIOOperation` / `EndIOOperation` | Device `100`・`1000` とも `rc=0`、`0` ヒープ確保。C 構造体 `sizeof(AudioServerPlugInIOCycleInfo) = 224` bytes（`mCurrentTime` = `AudioTimeStamp` 64B, `offsetof(mMainHostTicksPerFrame) = 208`）が `macos.rs:300-308` と完全一致 | `macos.rs:300-308`, `2204-2304` |
| `inClientProcessID` と `HostInterface` の型定義 | `inClientProcessID` は `AudioServerPlugIn.h:807,829,861,899,938` では `pid_t`（`i32`）だが `macos.rs` は `UInt32`（`arm64` ABI 幅は同じだが `-1` 時に符号差異）。`AudioServerPlugInHostInterface` は C 定義が 5 ポインタ `40` bytes なのに対し `macos.rs:156-165` は 1 ポインタ `8` bytes のみ定義 | `macos.rs:156-165`, `337-375` |
| `present=1, enabled=false` スロットの公開方針 | `ADR 0106` の仕様上、`present=true` は OS へ公開する登録済みデバイス、`enabled` は音声ルーティング有効状態（`enabled=false` 時は `do_io_operation` で無音処理）と定義されており、`macos.rs:542-553`・`2257-2261` は `ADR 0106` に準拠している（設計上の未確定点は解消） | `docs/adr/0106-sync-virtual-devices-to-macos-hal-driver.md:51-59`, `macos.rs:542-553`, `2257-2261` |
| `cargo test -p voxid-hal-driver` 実測 | `--test-threads=1` で全 22 テスト合格（単体 8 件 + `adr0009` 2 件 + `adr0050` 2 件 + `adr0106` 3 件 + `adr0113` 7 件、失敗 0、無視 0） | 2026-12-18 実測 |

### 4. SHM 接続状態と 160.0 ms モニタ遅延の内訳

| 調査項目 | 確認した事実 | 根拠 | 限界 |
| --- | --- | --- | --- |
| `/voxid-shm-v1` の状態 | セグメント存在（`size=4210688` = `4206616` のページ境界切り上げ、`mode=0o666`, `uid=501`, `magic=0x564f5841`, `protocol_version=3`）。初回調査時点でスロット `32`（`Virtual Out 1`, `present=1, enabled=1`）と `33`（`Virtual Out 2`, `present=1, enabled=0`）が有効、スロット `0..31` は `config.toml` に仮想入力 0 個のため空 | `shm_open("/voxid-shm-v1")` + `mmap` 読み取り、`crates/voxid/src/backend/shm.rs:155-164, 259-264`、`config.toml:12-179` | 本調査中の別テスト実行に伴い、`17:44` 時点で `/voxid-shm-v1` の `engine_pid=54586, peer_alive=0` に上書きされた状態を確認 |
| `High monitor latency: 7680 frames (160.0 ms)` の発生経路 | `crates/voxid-gui/src/app.rs:4886-4895` が `lm.is_high_output_device_latency(status.sample_rate_hz)`（`crates/voxid/src/ui_state/mod.rs:326-329`、閾値 `sample_rate_hz / 100` = 480 frames = 10.0 ms）で判定し、`device_latency_frames` を警告表示する | `app.rs:4886-4895`、`ui_state/mod.rs:326-329` | 警告文字列内の `dev_ms` は `status.sample_rate_hz`（`config.toml:9` の `48000`）で除算され、実機デバイスの現在レートは再取得されない |
| `7680 frames` の発生源（`AirPods Pro`） | `config.toml:4` が `monitor_device = "System Default"`、`config.toml:171-178` が `AirPods Pro` 出力（`30-A7-F5-2A-AD-E3:output`）有効であり、`io.rs:1034` -> `io_macos.rs:1306-1325` (`MacOsDirectOutputDriver`) -> `io_macos.rs:640-688` (`configure_device_buffer_and_query_metrics`) が `K_AUDIO_DEVICE_PROPERTY_LATENCY`（`outp`）を読み取る。Bluetooth A2DP（48 kHz）時に macOS が `7680` frames（160.0 ms、`buffer=512`）を返す | `crates/voxid/src/io.rs:75-154, 1033-1156`、`crates/voxid/src/io_macos.rs:640-688, 1306-1325`、`crates/voxid-gui/tests/adr0108_gui_high_latency_warning.rs:61` | 17:24 時点では `audiomxd` の `VoiceChat` セッション遷移に伴い実機 `AirPods Pro` が HFP/SCO 24 kHz（`buf=480, dev_ltnc=240 = 10.0 ms`）に切り替わっており、A2DP 48 kHz の `7680` は前段状態とテスト・ログから照合した |
| `FullDuplexCallback` が選ばれない理由 | `config.toml:117-121` で `AirPods Pro` 入力（`in-7`）が `enabled = false` である上、CoreAudio 上で `AirPods Pro` は出力（`id=223`, `uid='30-A7-F5-2A-AD-E3:output'`）と入力（`id=229`, `uid='30-A7-F5-2A-AD-E3:input'`）が**別デバイス・別 UID** として公開されるため、`io.rs:135` の UID 一致判定が絶対に成立しない | `crates/voxid/src/io.rs:118-146`、`CoreAudio` 実機クエリ（`id=223` / `id=229`）、`SPAudioDataType` | CoreAudio 側仕様でありアプリ側で同一 UID に統合することは不可（複合機器を除く） |

## 再現コマンドと実測ログ

1. **システムログ再現（16:55 の失敗シーケンス）**:
   ```zsh
   /usr/bin/log show --start "2026-12-18 16:55:06" --end "2026-12-18 16:55:09" \
     --predicate '(eventMessage CONTAINS "Voxid" || eventMessage CONTAINS "9367" || processID == 9367 || eventMessage CONTAINS "Caught exception" || eventMessage CONTAINS "HostInterface_PropertiesChanged")' --style compact
   ```
   - 観察結果: `16:55:07.029` に `Voxid.driver` のリモートサービス（`pid: 9367`）生成後、`16:55:07.117` に `HALS_Device::Activate: activating device 166: voxid-out-0`、`16:55:07.118` に `2003332927`（`'who?'`）および `HALS_PlugIn.cpp:1518 Caught exception trying to add device` が出力され、`169`・`172`・`175` も同様に破棄された。また `16:55:07.350..360`・`16:55:07.753` に `HostInterface_PropertiesChanged: the object is not valid` が出力された。

2. **`Core-Audio-Driver-Service.helper.xpc` サンドボックス・rootless 実測**:
   ```zsh
   codesign -d --entitlements - /System/Library/Frameworks/CoreAudio.framework/Versions/A/XPCServices/com.apple.audio.Core-Audio-Driver-Service.helper.xpc
   ls -lde@ /Library/Preferences/Audio /Library/Preferences/Audio/Data
   xattr -p com.apple.rootless /Library/Preferences/Audio/Data
   ```
   - 観察結果: `com.apple.private.audio.driver-host=true` と `com.apple.security.cs.disable-library-validation=true` を保持。`/Library/Preferences/Audio/Data` には `com.apple.rootless = AudioSettings` が付いており、非特権 `open(..., O_CREAT, 0o666)` は `errno=1 (Operation not permitted)` で失敗する。`sandbox_check(9367, None, 0)` は `0`（非サンドボックス）、`sandbox_check(9301, None, 0)` は `1`（`coreaudiod.sb` 有効）。

3. **実機バンドル `Voxid.driver` プローブと `cargo test`**:
   ```zsh
   DYLD_INSERT_LIBRARIES=/tmp/shm_shim.dylib /tmp/hal_probe
   cargo test -p voxid-hal-driver -- --test-threads=1
   ```
   - 観察結果: `/tmp/hal_probe` で `Initialize` 中の `PropertiesChanged` 同期発火、`'hidn'` の `has=0 / rc=2003332927('who?')`、`'piid'` の `"com.github.tett23.voxid.hal-driver"`、Device `inpt`/`outp` スコープでの `has_property=0` vs `get_property_data=0` 矛盾、`SetPropertyData('nsrt'/'sfmt'/'pft ')` の `'who?'`、`will_do_io_operation` の両方向 `will=1` を実測。`cargo test -p voxid-hal-driver -- --test-threads=1` は 22 件すべて合格。

## 次の ADR で実装すべき修正仕様リスト（未確認事項なし）

1. **必須（仮想デバイス登録ブロッカー解消）: `kAudioDevicePropertyIsHidden`（`'hidn'`）の実装**
   - `crates/voxid-hal-driver/src/macos.rs` に `K_AUDIO_DEVICE_PROPERTY_IS_HIDDEN = u32::from_be_bytes(*b"hidn")` を追加し、Input/Output Device の `has_property`（`glob`/`****`、または統一スコープ規則）、`get_property_data_size`（`4` bytes、`UInt32`）、`get_property_data`（`0_u32` = 非隠し）で返却する。
   - 結合テストに、PlugIn / InputDevice / OutputDevice / InputStream / OutputStream について `CoreAudio` が `HasProperty` なしで直接呼ぶプロパティ（`'dev#'`, `'clas'`, `'uid '`, `'stm#'`, `'ctrl'`, `'pfta'`）と無条件 `1` プロパティ（`'hidn'`, `'clkd'`, `'ring'`, `'livn'`, `'tran'`, `'saft'`, `'ltnc'`）を網羅検証するケースを追加する。
2. **`initialize()` 実行中の同期 `PropertiesChanged` 呼び出し抑止**
   - `macos.rs:1043-1053` の `initialize()` 内で `emit_poll_notifications` を同期実行しない設計（初回デバイス状態を `poll_shm_updates` 相当の内部同期のみで構築し、`PropertiesChanged` は `initialize()` 完了後の監視スレッドのみから通知する）へ改め、`HALS_PlugIn.cpp:912` エラーを根絶する。
3. **`'piid'` と `Info.plist` のバンドル識別子統一**
   - `macos.rs:1721` および単体テスト `macos.rs:2828` の `"com.github.tett23.voxid.hal-driver"` を `Info.plist`・`crates/voxid/src/driver/mod.rs:19` と同じ `"com.github.tett23.voxid.driver"` へ統一する。
4. **Device / Stream のスコープ検査統一と `AudioServerPlugIn.h` ABI 整合**
   - `has_property`・`is_property_settable`・`get_property_data_size`・`get_property_data`・`set_property_data` のスコープ判定を共通関数化し、Device 汎用属性（`ctrl`, `nsrt`, `fsiz`, `clkd`, `livn`, `goin`, `uid `, `lnam`, `tran`, `bcls`, `clas`, `stdv`, `muid`, `lmak`, `nsr#`, `fsz#`, `ring`, `hidn`）の `has_property=0` と `get_property_data=0` の矛盾をなくす（`glob`/`****` のみ許可に揃えるか、AUHAL 互換で `inpt`/`outp` も 3 関数すべてで許容するかを ADR で明記）。
   - `inClientProcessID` の型を `UInt32` から `libc::pid_t`（`i32`）へ変更し、`AudioServerPlugInHostInterface`（`macos.rs:156-165`）を `AudioServerPlugIn.h:458-583` に合わせた 5 ポインタ定義（`40` bytes）へ補完する。
   - `will_do_io_operation`（`macos.rs:2185-2202`）をデバイス方向別（`HalObjectKind::InputDevice` [= Device `100` / CoreAudio `sdir=0`] は `WRITE_MIX` のみ `will=1`、`HalObjectKind::OutputDevice` [= Device `1000` / CoreAudio `sdir=1`] は `READ_INPUT` のみ `will=1`）に修正する。
   - `nsrt` / `sfmt` / `pft ` について `is_property_settable` を `true`（または固定 48 kHz 同一値のみ `NoError`、他値は `kAudioDeviceUnsupportedFormatError` `'!dat'` 返却）とする仕様を ADR で確定する。
5. **160.0 ms モニタ遅延への対応方針（設定・UI・クロック挙動）**
   - 7680 frames（160.0 ms）は `AirPods Pro`（Bluetooth A2DP 48 kHz）をデフォルト出力／モニタ先として使っている限り避けられないハードウェア遅延であるため、ドライバ修正とは切り分ける。
   - 必要に応じて `app.rs:4887-4888` の `dev_ms` 計算を実出力デバイスのサンプルレート基準にするか、警告文言で「Bluetooth A2DP 出力では OS が 160 ms 前後の遅延を報告する」旨を明示する。

### 修正後検証項目（コード実装・`sudo` 再インストール後に実施）

- 上記 1〜4 を実装・ビルドして `/Library/Audio/Plug-Ins/HAL/Voxid.driver` へ `sudo` 再インストールし、`coreaudiod` 再起動後に `HALS_PlugIn.cpp:1518` 例外と `HALS_PlugIn.cpp:912` エラーが消失し、`system_profiler SPAudioDataType` および Audio MIDI Setup に仮想入出力デバイスが表示されること。
- Audio MIDI Setup・DAW（または `afplay` / 録音アプリ）から仮想出力・仮想入力をオープンし、フォーマット設定（`nsrt`/`sfmt`/`pft `）・I/O 開始・実音声ルーティングが動作すること。

## 参考文献

- [P1] Apple Inc., *MacOSX.sdk CoreAudio Headers (`AudioServerPlugIn.h`, `AudioHardwareBase.h`, `AudioHardware.h`)*, `/Applications/Xcode.app/Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk/System/Library/Frameworks/CoreAudio.framework/Versions/A/Headers/`, 参照日 2026-12-18.
- [P2] Apple Inc., `/usr/sbin/coreaudiod` (`CoreAudio.framework` バイナリ逆アセンブル via `lldb`) および `/System/Library/Frameworks/CoreAudio.framework/Versions/A/XPCServices/com.apple.audio.Core-Audio-Driver-Service.helper.xpc`・`Core-Audio-Driver-Service.xpc`・`DriverHelper.xpc`・`SandboxHelper.xpc`, macOS 27.0 (`26A428`), 参照日 2026-12-18.
- [P3] Apple Inc., `/System/Library/Sandbox/Profiles/com.apple.audio.coreaudiod.sb`・`com.apple.audio.SandboxHelper.sb`・`/usr/lib/system/libsystem_sandbox.dylib` (`sandbox_check`)・`/Library/Preferences/Audio/Data` (`com.apple.rootless`), macOS 27.0 (`26A428`), 参照日 2026-12-18.
- [P4] macOS 統合システムログ (`/usr/bin/log show --start "2026-12-18 16:55:06" --end "2026-12-18 16:55:09"`), `coreaudiod[9301]` / `Core-Audio-Driver-Service.helper[9367]` / `audiomxd[664]`, 参照日 2026-12-18.
- [P5] `voxid` リポジトリ (`c81f402970c8e80c47ca552ad443550c2278b1e2`): `crates/voxid-hal-driver/src/macos.rs`, `crates/voxid-hal-driver/tests/*`, `crates/voxid/src/backend/shm.rs`, `crates/voxid/src/backend/ring.rs`, `crates/voxid/src/driver/mod.rs`, `crates/voxid/src/io.rs`, `crates/voxid/src/io_macos.rs`, `crates/voxid/src/ui_state/mod.rs`, `crates/voxid-gui/src/app.rs`, `crates/voxid-gui/tests/adr0108_gui_high_latency_warning.rs`, `docs/adr/0106-sync-virtual-devices-to-macos-hal-driver.md`, `docs/adr/0125-fix-hal-driver-properties-and-virtual-audio-io.md`, `config.toml`, 参照日 2026-12-18.
