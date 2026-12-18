# macOS 上で仮想入出力デバイスが OS に露出しない原因調査

- 調査日: 2026-12-18
- 対象コミット: `0bd38aa` (`main`)
- 調査担当: `tier1`

## 概要

- **問い**: `voxid-gui` を起動しても仮想入出力デバイス（`Virtual Out 1` / `Virtual Out 2` 等）が macOS CoreAudio および `voxid devices discover` に現れない原因は何か。
- **結論**: 次の 3 点が重なって発生している。
  1. **本番 `voxid-gui` による隔離 SHM への誤書き込み**: `default_runtime_dir()` が macOS 本番で `$TMPDIR/voxid-<uid>` を返す一方、`GuiEngineBridge` が `runtime_dir.starts_with(std::env::temp_dir())` でテスト用隔離 SHM と判定してしまうため、本番プロセスが `$TMPDIR/voxid-501/voxid-shm-v1` にデバイスを書き込んでいる。`Voxid.driver` が参照する POSIX `/voxid-shm-v1` には書き込まれない。
  2. **`voxid devices discover` による SHM 破壊と `devices=0` 誤報告**: `voxid devices discover` が読み取り専用検査ではなく `MacOsShmAudioBackend::open_default()` を呼ぶため、呼び出しのたびに `/voxid-shm-v1` をゼロ初期化し、空の `slots` から `devices=0` を返し、`Drop` で `peer_alive=false` を上書きしている。
  3. **SIP 配下のファイルフォールバック不能**: `/Library/Preferences/Audio/Data/voxid-shm-v1` は SIP (`com.apple.rootless`) により非特権プロセスから作成不能 (`EPERM`) であり、実効 IPC 経路は POSIX `/voxid-shm-v1` のみである。あわせて `bridge.rs` は `io_driver.set_virtual_shm_arena(...)` を呼んでおらず、音声 I/O 側の SHM 参照とも分離している。
- **未確認事項**: なし。`Core-Audio-Driver-Service.helper` 配下の `Voxid.driver` に対し POSIX `/voxid-shm-v1` 経由でプローブ書き込みを行い、`system_profiler SPAudioDataType` に `Voxid Probe Out` が出現する実機疎通まで確認した。

## 実機状態の採取結果

| 対象 | 確認結果 |
| --- | --- |
| 起動プロセス | `./target/release/voxid-gui` (PID `33711`)、`/usr/sbin/coreaudiod` (`57851`)、`Core Audio Driver (Voxid.driver)` (`57962`) |
| `Voxid.driver` バンドル | `0.1.0`、`VoxidShmProtocolVersion=3`、`Signature=adhoc`、`arm64`、SHA256 `64e8f551...` |
| `./target/release/voxid driver status` | `install: installed (0.1.0, protocol 3) / compatibility: compatible` |
| `./target/release/voxid devices discover` | `virtual_backend macos-shm attached=true devices=0` |
| `coreaudiod` / `Driver-Service` ログ | `Loading server plug-in com.github.tett23.voxid.driver...` / `Done loading server plug-in...`（sandbox denial 0 件） |
| `/Library/Preferences/Audio/Data/` | `drwxrwxrwx@ 2 _coreaudiod _coreaudiod restricted` (`com.apple.rootless`)。一般ユーザからの作成は `PermissionError(1, 'Operation not permitted')` |
| `voxid-gui` (PID `33711`) の SHM (`lsof`) | `/private/var/folders/5t/47dyfgwj64v0jt16_pgwr8gw0000gn/T/voxid-501/voxid-shm-v1`（`peer_alive=1`、`Virtual Out 1` / `Virtual Out 2` を保持） |
| POSIX `/voxid-shm-v1` | `0o666`、`uid=501`、`size=4210688`、`magic=0x564f5841`、`ver=3`、`pid=70892` (`voxid` CLI)、`peer_alive=0`（全スロット空） |
| POSIX `/voxid-shm-v1` 疎通プローブ | 一時的に `peer_alive=1` と slot 32 `'Voxid Probe Out'` を書き込んだところ、`system_profiler SPAudioDataType` に `Voxid Probe Out (Manufacturer: voxid, Transport: Virtual, 48000Hz, 2ch)` が出現し、復元時に `coreaudiod` が `deactivating device 47222: voxid-out-0` を記録 |

## 原因の経路図

```mermaid
flowchart TD
    App["voxid-gui 本番起動"] --> Dir["default_runtime_dir() -> $TMPDIR/voxid-501"]
    Dir --> Bridge["bridge.rs:415-422 starts_with(temp_dir) が true"]
    Bridge --> TmpShm["$TMPDIR/voxid-501/voxid-shm-v1 に Virtual Out 1/2 を書き込み"]
    Driver["Core-Audio-Driver-Service.helper (Voxid.driver)"] --> PosixShm["POSIX /voxid-shm-v1 を参照"]
    Cli["voxid devices discover"] --> OpenDef["open_default() で初期化 + Drop 時に peer_alive=0"]
    OpenDef --> PosixShm
    PosixShm --> Empty["全スロット空 / devices=0 -> OS に非表示"]
```

## コード上の根拠

| 箇所 | 内容 | 影響 |
| --- | --- | --- |
| [crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs#L19-L35) | `default_runtime_dir()` が macOS 本番で `$TMPDIR/voxid-<uid>` を返す | 常に `std::env::temp_dir()` 配下のパスになる |
| [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L415-L422) | `use_isolated_shm = cfg!(test) \|\| runtime_dir.starts_with(std::env::temp_dir()) \|\| runtime_dir.starts_with("/tmp")` | 本番 `voxid-gui` でもテスト用隔離ファイル SHM (`runtime_dir/voxid-shm-v1`) が選ばれる |
| [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L964-L977) | `SHM_FILE_FALLBACK_PATH` (`/Library/Preferences/Audio/Data/voxid-shm-v1`) と POSIX `/voxid-shm-v1` のみを開く | `$TMPDIR/voxid-501/voxid-shm-v1` を参照しない |
| [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L356-L386) | `open_default_virtual_shm` が `SHM_FILE_FALLBACK_PATH` / `/voxid-shm-v1` を開き、`bridge.rs` は `set_virtual_shm_arena` ([crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1077)) を呼ばない | 音声 I/O と GUI の SHM が一致しない |
| [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L36) | `SHM_FILE_FALLBACK_PATH` に `/Library/Preferences/Audio/Data/voxid-shm-v1` を指定（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L712-L716)） | SIP により非特権プロセスでは常に `EPERM` で失敗し `/voxid-shm-v1` へフォールバックする |
| [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L964-L985) | `voxid devices discover` が `MacOsShmAudioBackend::open_default()` を呼ぶ | `initialize_arena` ([crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L724-L741)) と `Drop` ([crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L874-L886)) により SHM を初期化・破壊し常に `devices=0` となる |

## 修正方針（ADR 分割案）

1. **本番 `GuiEngineBridge` の SHM 隔離誤判定の解消と `io_driver` 連携**: `std::env::temp_dir()` / `"/tmp"` パス判定を廃止し、`cfg!(test)` または明示的なテスト用指定のみで隔離ファイル SHM を使う。あわせて `bridge.rs` から `io_driver.set_virtual_shm_arena(...)` を接続する。
2. **`voxid devices discover` の非破壊 read-only SHM 観測化**: `ShmArena::open_existing` とスロット直接参照による read-only 検査 API を追加し、初期化や `Drop` での `peer_alive=false` 上書きを廃止する。`driver_attached` はバンドル状態と `peer_alive && magic/protocol` 一致で判定する。
3. **macOS SHM 既定経路の POSIX `/voxid-shm-v1` 統一**: SIP 配下で作成不能な `/Library/Preferences/Audio/Data/voxid-shm-v1` を既定生成先から外し、POSIX `/voxid-shm-v1` (`umask(0)` + `0o666`) を正規経路として統一する。
4. **仮想デバイス露出・SHM 結合回帰テストの強化**: 本番 `default_runtime_dir()` 経路が隔離ファイル SHM に落ちない検証と、稼働中エンジンに対する `voxid devices discover` 非破壊テストを追加する。

## 再現条件

- OS: macOS (`arm64`), `Voxid.driver` `0.1.0` (protocol `3`) インストール済み
- 対象リポジトリ: `tett23/voxid` @ `0bd38aa`
- 実行コマンド: `./target/release/voxid-gui` 起動後に `./target/release/voxid driver status`、`./target/release/voxid devices discover`、`lsof -p <pid> | grep voxid-shm`、および `system_profiler SPAudioDataType` を実行

## 参考文献

1. [crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs#L19-L35) (`default_runtime_dir` 実装, commit `0bd38aa`)
2. [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L415-L422) (`use_isolated_shm` 判定, commit `0bd38aa`)
3. [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L563) および [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L964-L977) (HAL ドライバ SHM 接続処理, commit `0bd38aa`)
4. [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L712-L886) (`MacOsShmAudioBackend` 初期化・一覧・`Drop`, commit `0bd38aa`)
5. [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L964-L985) (`voxid devices discover` 実装, commit `0bd38aa`)
6. [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L356-L386) および [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1077) (`open_default_virtual_shm` / `set_virtual_shm_arena`, commit `0bd38aa`)
