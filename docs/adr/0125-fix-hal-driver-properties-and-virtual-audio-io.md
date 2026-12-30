# ADR 0125: HAL ドライバのプロパティ適合性修正と仮想オーディオ I/O 接続

Status: superseded {"changes":[{"part":"実装すること / 5. エンジンと `Voxid.driver` 間の仮想オーディオ PCM 経路接続（対応スロットの決め方）","by":["docs/adr/0288-pin-virtual-device-shared-memory-slots.md"],"kind":"supplement","note":"公開と同じ割り当てから、機器の id で引く。"},{"part":"実装すること / 5. エンジンと `Voxid.driver` 間の仮想オーディオ PCM 経路接続（リングに残る古い音）","by":["docs/adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md"],"kind":"supplement","note":"残りの数は変えずに、古い音を無音に替える。"},{"part":"実装すること / 5. エンジンと `Voxid.driver` 間の仮想オーディオ PCM 経路接続（仮想出力に書く数と、仮想入力から読む数）","by":["docs/adr/0291-compensate-virtual-device-clock-drift.md"],"kind":"supplement","note":"実機の計測が条件を満たしたときだけ、残りを見て数を変え、時計の差を補正する。"},{"part":"不変条件 / I8","by":["docs/adr/0292-keep-ring-positions-across-daemon-starts.md"],"kind":"supplement","note":"作り直した共有メモリへのつなぎ直しを、異常終了の後にも使う。"},{"part":"不変条件 / I8","by":["docs/adr/0293-wait-for-audio-before-unmapping-shared-memory.md"],"kind":"supplement","note":"つなぎ直しでは、使っている音声の処理が無いと分かってから、古い対応づけを外す。"}]}

## 文脈

[ADR 0115](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md) および [ADR 0117](0117-macos-shm-umask-permissions-and-recreate.md) により、macOS の `coreaudiod` サンドボックス下で `Voxid.driver` が共有メモリへ接続する基盤が整った。
しかし、`tier1` による実装と CoreAudio 仕様の照合監査において、仮想デバイスが `coreaudiod` で正しく動作して PCM 音声を受け渡すまでに 5 件のブロッカーが確認された。

具体的には、タイムスタンプ周期の下限違反、デバイス稼働状態の未追跡、CoreAudio プロパティおよびスコープの不整合、共有メモリの再接続と失効処理の欠如、およびエンジン側の仮想オーディオ PCM 経路の未接続が存在する。
これらが残存した状態では、`coreaudiod` がゼロタイムスタンプ検証やプロパティ問い合わせで失敗し、さらにエンジンと `Voxid.driver` の間で音声サンプルが一切流れない。

本 ADR では、これら 5 件のブロッカーを解消し、`Voxid.driver` と `voxid` エンジン間の双方向仮想オーディオ I/O を成立させるための仕様を定める。

## 調査した事項

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs)、[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)、および [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) を確認し、以下の事実を確かめた。

1. `ZeroTimeStampPeriod` の下限違反：
   [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1769-L1774) および [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1930) は `K_AUDIO_DEVICE_PROPERTY_ZERO_TIME_STAMP_PERIOD` と `get_zero_time_stamp` の周期に `SHM_SLOT_FRAMES`（`8192` フレーム、[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L25)）をそのまま使用している。
   一方、macOS SDK の `AudioServerPlugIn.h`（433 行目）は `kAudioDevicePropertyZeroTimeStampPeriod` に対して `10923` フレーム以上を要求する。
2. `DeviceIsRunning` の未追跡：
   [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1704-L1706) は `K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING` に対して常に `0` を返し、`start_io` および `stop_io`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1893-L1907)）もデバイスごとの稼働状態を記録していない。
3. プロパティとスコープの不整合：
   [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1272-L1278) の `has_property` は `K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET` と `K_AUDIO_DEVICE_PROPERTY_LATENCY` を `scope_is_global_or_wildcard` のみに制限しており、`Input` スコープと `Output` スコープを拒否する。
   [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1332-L1348) の `is_property_settable` は常に `0` を返し、`set_property_data`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1880-L1891)）も常に `K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR` を返すため、`set_device_buffer_frame_size`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L516)）が求める `K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE` の変更ができない。
   [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1582) および [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1669) の `K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS` は、限定子 `qualifier_data` に渡される `AudioClassID` フィルタを無視している。
   さらに、プラグインオブジェクトに対する `kAudioPlugInPropertyBundleID`（`'piid'`）が未実装である。
4. 共有メモリの再接続と寿命管理の欠如：
   `ShmArena::create_or_open_file`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L476-L500)）は、[ADR 0117](0117-macos-shm-umask-permissions-and-recreate.md) で `create_or_open` に導入された `umask(0)` ガードおよび `SHM_HEADER_FLAG_WORLD_RW` による旧ファイル削除再作成を持たない。
   `poll_shm_names_once`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L898-L929)）は `guard.shm_arena.is_none()` のときしか開かないため、エンジン側で `shm_unlink` またはフォールバック経路への切り替えが起きても再接続しない。
   加えて、`poll_shm_updates`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L559-L620)）は `peer_alive == false`（`MacOsShmAudioBackend::drop`、[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L842-L854)）を検知しても、公開済み仮想デバイスの除去を行わない。
5. 仮想オーディオ PCM 経路の未接続：
   [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L634-L637) の `open_macos_capture_stream` は `InputSourceKind::Virtual` に対して `Ok(None)` を返しており、`io.rs` 全体で `ShmSlotRegion`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L168)）を用いた PCM の読み書きが未実装である。
   一方、`Voxid.driver` 側の `do_io_operation`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1981-L2040)）はすでに `layout.slots[slot_idx]` を介した読み書きを実装している。

## 実装すること

### 1. `ZeroTimeStampPeriod` の引き上げ

`crates/voxid-hal-driver/src/macos.rs` に定数 `HAL_ZERO_TIME_STAMP_PERIOD: UInt32 = 16384` を定義し、`10923` フレーム以上の要件を満たす値として使用する。
`K_AUDIO_DEVICE_PROPERTY_ZERO_TIME_STAMP_PERIOD` の返却値および `get_zero_time_stamp` の周期計算（`period`）は、ともに `HAL_ZERO_TIME_STAMP_PERIOD`（`16384`）を使用する。
共有メモリリングの容量定数 `SHM_SLOT_FRAMES`（`8192`）は変更しない。

### 2. デバイスごとの `DeviceIsRunning` 状態管理

`VoxidHalDriverInstance` にスロットごとの I/O 開始参照カウント（または稼働フラグ）を持たせ、`start_io` で対象デバイスのスロットの稼働状態を増加させ、`stop_io` で減少させる。
`K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING` の問い合わせに対しては、該当スロットの稼働カウントが `0` より大きければ `1`、そうでなければ `0` を返す。
`0` から `1` または `1` から `0` への遷移時には、`AudioServerPlugInHostInterface` を通じて `K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING` のプロパティ変更通知を送出する。

### 3. プロパティおよびスコープの整合性修正

`has_property` における `K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET` および `K_AUDIO_DEVICE_PROPERTY_LATENCY` は、`Global` と `Wildcard` に加えて `K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT` および `K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT` のスコープを許可する。
これにより、ストリーム方向と一致するスコープでの問い合わせが `true`（`1`）を返す。

`K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE` はデバイスオブジェクトにおいて書き込み可能とし、`is_property_settable` が `1` を返すようにする。
`set_property_data` は `UInt32` のバッファフレーム数を受け取り、`64` から `4096` の範囲（`K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE_RANGE` と一致）に収まる場合はスロットごとの現在値を更新して `K_AUDIO_HARDWARE_NO_ERROR` を返し、サイズ不正の場合は `K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR`、範囲外の場合は非ゼロの `OSStatus` エラー（`'nope'`）を返す。
`get_property_data` は更新されたバッファフレーム数を返す（未設定時の既定値は `DEFAULT_BUFFER_FRAMES` の `512`）。

`K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS` は、`get_property_data_size` と `get_property_data` の双方で `qualifier_data`（`AudioClassID` の配列）を解釈する。
プラグインオブジェクトでは `K_AUDIO_OBJECT_CLASS_ID` または `K_AUDIO_DEVICE_CLASS_ID` が含まれる場合（または限定子が空の場合）に仮想デバイス ID 一覧を返し、それ以外のクラス ID のみなら空配列を返す。
デバイスオブジェクトでは `K_AUDIO_OBJECT_CLASS_ID` または `K_AUDIO_STREAM_CLASS_ID` が含まれる場合（または限定子が空の場合）に該当スコープのストリーム ID を返し、それ以外なら空配列を返す。

プラグインオブジェクトに `K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID`（`u32::from_be_bytes(*b"piid")`）を追加し、`has_property`、`get_property_data_size`、および `get_property_data` でバンドル ID 文字列 `"com.github.tett23.voxid.hal-driver"` の `CFStringRef` を返す。

### 4. 共有メモリの権限修復、再接続、および失効デバイスの除去

`ShmArena::create_or_open_file` は `create_or_open` と同様に `SHM_UMASK_LOCK` 下で `umask(0)` を適用して `O_CREAT | O_EXCL | O_RDWR`、モード `0o666` で新規作成し、`SHM_HEADER_FLAG_WORLD_RW` を設定する。
既存ファイルで `EEXIST` が返った場合は既存ファイルの `SHM_HEADER_FLAG_WORLD_RW` を検査し、未設定の旧ファイルであれば `unlink` してから `umask(0)` 付きで再作成する。

`Voxid.driver` の `poll_shm_names_once` は、`shm_arena` を保持している場合でも、ヘッダの `magic` 不一致、`peer_alive == false` からの再起動、`engine_pid` の変化、またはファイルパスと POSIX 共有メモリ名間の切り替えを検知したときに既存マッピングを破棄して再オープンを試みる。
`poll_shm_updates` は、`peer_alive == false` を観測した時点で保持している全スロットの `slot_present` と `slot_enabled` を `false` にし、`display_names` を空にして `observed_generations` を初期化し、公開中のデバイスが存在した場合は `device_list_changed = true` を返す。

### 5. エンジンと `Voxid.driver` 間の仮想オーディオ PCM 経路接続

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) において、`InputSourceKind::Virtual` の入力および `OutputTargetKind::Virtual`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1126-L1128)）の出力を、`MacOsShmAudioBackend` が管理する `ShmArena` 上の対応スロット `ShmSlotRegion` へ接続する。
仮想入力では、`ShmSlotRegion::read_frames_or_silence` で読み出したステレオ PCM フレームを `CaptureProducer` へ供給し、既存の ASRC ブリッジ経由でエンジンへ渡す。
仮想出力では、エンジンが生成したステレオ PCM フレームを `ShmSlotRegion::write_frames` で該当出力スロットへ書き込み、`Voxid.driver` の `do_io_operation`（`ReadInput`）へ供給する。

## 実装しないこと

- `SHM_PROTOCOL_VERSION`（`3`）および `ShmArenaLayout` のメモリ配置の変更。
- 仮想デバイスのチャンネル数（ステレオ固定、`CHANNELS = 2`）やサンプルレート（`48000 Hz` 固定）の動的変更。
- コントロールオブジェクト（音量やミュートのスライダ）の追加。

## 型とデータ構造

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) に以下の定数を追加する。

```rust
/// CoreAudio `kAudioDevicePropertyZeroTimeStampPeriod` の最小要件 (>= 10923) を満たす周期。
pub const HAL_ZERO_TIME_STAMP_PERIOD: UInt32 = 16384;

/// CoreAudio `kAudioPlugInPropertyBundleID` (`'piid'`)。
pub const K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID: UInt32 = u32::from_be_bytes(*b"piid");
```

また、デバイスごとの稼働状態とバッファフレームサイズを保持するため、`VoxidHalDriverInstance`（または内部の `HalNonRtMetadata` と実時間用原子配列）に以下の配列を追加する。

```rust
io_running_counts: [AtomicU32; SHM_ARENA_TOTAL_SLOTS],
device_buffer_frames: [AtomicU32; SHM_ARENA_TOTAL_SLOTS],
```

`device_buffer_frames` の各要素は `DEFAULT_BUFFER_FRAMES`（`512`）で初期化する。

## 不変条件

- `I1`: `K_AUDIO_DEVICE_PROPERTY_ZERO_TIME_STAMP_PERIOD` が返す値および `get_zero_time_stamp` の周期は常に `10923` 以上（本実装では `16384`）である。
- `I2`: 任意のデバイススロットについて、`start_io` 呼び出し後の `K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING` は `1` を返し、対応する回数だけ `stop_io` を呼んだ後は `0` を返す。
- `I3`: 存在する仮想デバイスに対して `K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET` および `K_AUDIO_DEVICE_PROPERTY_LATENCY` を `Global`、`Input`、または `Output` スコープで問い合わせたとき、`has_property` は `1` を返す。
- `I4`: `K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE` は `is_property_settable` が `1` を返し、`[64, 4096]` の範囲内の値で `set_property_data` を呼ぶと後続の `get_property_data` がその値を返す。
- `I5`: `K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS` に `AudioClassID` 限定子を渡した場合、返却されるオブジェクト ID は指定されたクラスに一致する子オブジェクトのみを含む。
- `I6`: プラグインオブジェクトの `K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID`（`'piid'`）は空でない `CFStringRef` を返す。
- `I7`: `ShmArena::create_or_open_file` が作成または旧ファイル破棄後に再作成した共有メモリファイルは `SHM_HEADER_FLAG_WORLD_RW` を保持し、呼び出し後にプロセスの `umask` は元の値へ戻る。
- `I8`: `poll_shm_updates` で `peer_alive == false` を観測した後の `present_device_ids()` は空になり、`peer_alive == true` での再作成を検知した `poll_shm_names_once` は新しいセグメントへ再接続してデバイスを再公開する。
- `I9`: 仮想入力スロットの `ShmSlotRegion` に書き込まれた非ゼロ PCM フレームはエンジンの仮想入力キャプチャ経路で読み出され、エンジンの仮想出力に書き込まれた非ゼロ PCM フレームは出力スロットの `ShmSlotRegion` から読み出せる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `K_AUDIO_DEVICE_PROPERTY_ZERO_TIME_STAMP_PERIOD` の取得 | `16384`（`>= 10923`）が返る | `I1` |
| 同一デバイスへ `start_io` を 2 回、`stop_io` を 1 回呼んだ後の `DEVICE_IS_RUNNING` | `1` が返り、2 回目の `stop_io` 後に `0` が返る | `I2` |
| `SAFETY_OFFSET` / `LATENCY` に対する `Input` / `Output` スコープでの `has_property` | `1` が返る | `I3` |
| `BUFFER_FRAME_SIZE` に `256` を設定、および範囲外 `32` を設定 | `256` は成功し取得値も `256`、`32` はエラーを返し値は不変 | `I4` |
| プラグインの `OWNED_OBJECTS` に `K_AUDIO_STREAM_CLASS_ID` 限定子を指定 | サイズ `0`、空リストが返る | `I5` |
| プラグインへ `K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID` を問い合わせ | `"com.github.tett23.voxid.hal-driver"` が返る | `I6` |
| `SHM_HEADER_FLAG_WORLD_RW` 無しの既存ファイルに対する `create_or_open_file` | ファイルを `unlink` して `0o666` かつフラグ付きで再作成し `umask` を復元 | `I7` |
| `peer_alive = false` の観測後、新しい `ShmArena` を再作成して `poll_shm_names_once` を実行 | 一旦デバイス一覧が空になり、再作成後に新デバイスの再公開を検知 | `I8` |
| 仮想入出力スロットへの非ゼロ `f32` PCM 書き込みと読み出し | 入力は `CaptureProducer` 側へ、出力は `ShmSlotRegion` 側へ非ゼロ値が到達 | `I9` |

## 受けいれ条件

- `A1`: `crates/voxid-hal-driver` の単体テストで、`ZeroTimeStampPeriod >= 10923`、`start_io`/`stop_io` 連動の `DeviceIsRunning`、スコープ付き `Latency`/`SafetyOffset`、可変 `BufferFrameSize`、クラス限定子付き `OwnedObjects`、および `BundleID`（`'piid'`）を検証できる。
- `A2`: `crates/voxid` の `shm` 単体テストで、`create_or_open_file` の `umask(0)` ガードと `SHM_HEADER_FLAG_WORLD_RW` 無し旧ファイルの `unlink` 再作成を検証できる。
- `A3`: `crates/voxid-hal-driver` の単体テストで、`peer_alive == false` によるデバイス除去と `shm_unlink` 後の再接続によるデバイス再公開を検証できる。
- `A4`: `crates/voxid` の `io` 結合テストで、`InputSourceKind::Virtual` と仮想出力が `ShmSlotRegion` を介して PCM フレームを送受信できることを検証できる。
- `A5`: macOS 実機で `Voxid.driver` を配置して `coreaudiod` を再起動した状態で、オーディオ設定アプリおよび DAW から仮想デバイスへの入出力 PCM が欠落やエラーなく通る。

## テスト設計

単体テストは [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs)、[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)、および [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) に追加し、各テスト名に `adr0125_i<番号>_...` または `adr0125_a<番号>_...` の接頭辞を付ける。
`A5` の実機確認は、ドライバのビルドおよび配置後に `coreaudiod` 上でテストトーンを送出してループバック波形を観測する手順で行う。

## トレードオフ

`HAL_ZERO_TIME_STAMP_PERIOD` を `16384` とし `SHM_SLOT_FRAMES` を `8192` のまま据え置くことで、`ShmArenaLayout` のメモリサイズと `SHM_PROTOCOL_VERSION` を変えずに CoreAudio の下限要件を満たせる。
将来的に共有メモリ側のバッファ余裕を増やす必要が生じた場合は、別 ADR で `SHM_PROTOCOL_VERSION` を引き上げて `SHM_SLOT_FRAMES` を拡張する。

また、仮想オーディオ I/O のエンジン側接続を専用の別プロセスではなく `io.rs` の既存キャプチャおよび出力ループへ組み込むことで、ASRC ブリッジやミキサとの同期コストを最小限に抑えられる。

## 参考文献

- Apple macOS AudioServerPlugIn SDK (`AudioServerPlugIn.h`, line 433: `kAudioDevicePropertyZeroTimeStampPeriod`)
- [ADR 0115](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md)
- [ADR 0117](0117-macos-shm-umask-permissions-and-recreate.md)
