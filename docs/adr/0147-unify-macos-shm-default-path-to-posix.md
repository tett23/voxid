# ADR 0147: macOS 共有メモリの既定経路を POSIX `/voxid-shm-v1` に統一

Status: superseded {"changes":[{"part":"実装すること / 2. `open_default_virtual_shm` と `voxid-hal-driver` の POSIX `/voxid-shm-v1` 統一（`open_default_virtual_shm` の部分）","by":["docs/adr/0288-pin-virtual-device-shared-memory-slots.md"],"kind":"replace","note":"`open_default_virtual_shm` を無くした。音声 I/O は、バックエンドが開いた共有メモリだけを使う。"},{"part":"不変条件 / I2","by":["docs/adr/0288-pin-virtual-device-shared-memory-slots.md"],"kind":"replace","note":"`open_default_virtual_shm` を無くした。音声 I/O は、バックエンドが開いた共有メモリだけを使う。"},{"part":"受けいれ条件 / A2","by":["docs/adr/0288-pin-virtual-device-shared-memory-slots.md"],"kind":"replace","note":"`open_default_virtual_shm` を無くした。音声 I/O は、バックエンドが開いた共有メモリだけを使う。"}]}

## 文脈

[ADR 0113](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md) および [ADR 0115](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md) では、`coreaudiod` のサンドボックス内で `_coreaudiod` ユーザと共有メモリをやり取りする経路として、ファイルバックド共有メモリ `/Library/Preferences/Audio/Data/voxid-shm-v1`（`SHM_FILE_FALLBACK_PATH`）を macOS の優先既定経路に導入した。
しかし、macOS 実機で仮想デバイスが OS に露出しない事象を調査した結果、`/Library/Preferences/Audio/Data/` は System Integrity Protection（`com.apple.rootless`）で保護されており、非特権プロセスからのファイル作成は常に `EPERM` で失敗することが判明した。

一方、[ADR 0117](0117-macos-shm-umask-permissions-and-recreate.md) により、POSIX 共有メモリ `/voxid-shm-v1`（`SHM_ARENA_NAME`）を `umask(0)` 下の `0o666` で作成する仕組みが導入され、`Core-Audio-Driver-Service.helper` 上の `Voxid.driver` が実際に `/voxid-shm-v1` 経由で仮想デバイスを OS へ公開できることも確認された。
にもかかわらず、現行コードは `open_default()`、`open_default_virtual_shm()`、および `voxid-hal-driver` の各所で `/Library/Preferences/Audio/Data/voxid-shm-v1` を最優先で試行し続けている。

本 ADR では、SIP 配下の `/Library/Preferences/Audio/Data/voxid-shm-v1` を macOS の既定生成先および既定書き込み先から外し、エンジン側と `voxid-hal-driver` 側の正規 IPC 経路を POSIX `/voxid-shm-v1`（`umask(0)` と `0o666`）に統一する仕様を定める。

## 調査した事項

[2026-12-18 の原因調査記録](../research/2026-12-18-virtual-device-not-exposed-to-os.md) および `.worktrees/adr-proposals` の関連コードを確認し、以下の事実を確かめた。

- **共有メモリ定数と `open_default()` の優先順位**: [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L33-L36) は `SHM_ARENA_NAME` を `"/voxid-shm-v1"`、`SHM_FILE_FALLBACK_PATH` を `"/Library/Preferences/Audio/Data/voxid-shm-v1"` と定義している。
  同ファイルの [712-721 行](../../crates/voxid/src/backend/shm.rs#L712-L721) にある `MacOsShmAudioBackend::open_default()` は、`target_os = "macos"` で `Self::open_file(SHM_FILE_FALLBACK_PATH)` を先に呼び出し、失敗時に `Self::open_named(SHM_ARENA_NAME)` へフォールバックしている。
- **音声 I/O 側の共有メモリ接続**: [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L368-L376) の `open_default_virtual_shm()` も同様に、`target_os = "macos"` で `ShmArena::open_existing_file(SHM_FILE_FALLBACK_PATH)` を先に試行し、失敗時に `ShmArena::open_existing(SHM_ARENA_NAME)` へフォールバックしている。
- **HAL ドライバ側の接続と再オープン判定**: [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L964-L977) の `try_open_shm_arena()` は、`shm_name == SHM_ARENA_NAME` のとき `ShmArena::open_existing_file(SHM_FILE_FALLBACK_PATH)` を先に試行している。
  さらに、同ファイルの [1004-1007 行](../../crates/voxid-hal-driver/src/macos.rs#L1004-L1007) は `Path::new(SHM_FILE_FALLBACK_PATH).exists()` と `attached_via_file` の差分で `path_switched` を判定している。
- **macOS 実機での SIP 制限と POSIX 疎通**: `/Library/Preferences/Audio/Data/` には `restricted`（`com.apple.rootless`）が付与されており、一般ユーザからの作成は `PermissionError(1, 'Operation not permitted')` になる。
  これに対して、POSIX `/voxid-shm-v1`（`0o666`）は `voxid` と `Core-Audio-Driver-Service.helper` 内の `Voxid.driver` の間で疎通し、`system_profiler SPAudioDataType` への仮想デバイス露出が確認されている。

## 実装すること

### 1. macOS 既定経路からの `/Library/Preferences/Audio/Data/voxid-shm-v1` 除外

`/Library/Preferences/Audio/Data/voxid-shm-v1` を macOS の既定生成先および既定書き込み先から外す。
[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L712-L721) の `MacOsShmAudioBackend::open_default()` は、`target_os = "macos"` を含む全 Unix 環境で `Self::open_named(SHM_ARENA_NAME)` のみを呼び出し、[ADR 0117](0117-macos-shm-umask-permissions-and-recreate.md) に基づく `umask(0)` 下の `0o666` POSIX 共有メモリ `/voxid-shm-v1` を正規 IPC 経路として開く。

これにより、`open_default()` は `/Library/Preferences/Audio/Data/voxid-shm-v1` に対するファイル作成や `EPERM` を伴うフォールバック分岐を行わない。

### 2. `open_default_virtual_shm` と `voxid-hal-driver` の POSIX `/voxid-shm-v1` 統一

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L356-L386) の `open_default_virtual_shm()` は、`ShmArena::open_existing(SHM_ARENA_NAME)` を正規経路として最初に試行する。
既存のファイルバックド SHM との読み取り専用後方互換を残す場合も、`open_existing(SHM_ARENA_NAME)` が失敗し、かつ既存ファイルが存在するときに限り二次的な `open_existing_file` として読み取るだけにとどめ、新規作成や書き込み先には使わない。

[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L964-L977) の `try_open_shm_arena(shm_name)` も、`shm_name == SHM_ARENA_NAME` の場合に `ShmArena::open_existing(SHM_ARENA_NAME)` を最優先で試行する。
既存のファイルバックド SHM を読み取り専用後方互換として参照する場合も、POSIX `/voxid-shm-v1` が開けないときの二次フォールバックのみとし、ファイルの新規作成や再作成は行わない。

### 3. 明示パス用ファイルバックド SHM API の維持

`MacOsShmAudioBackend::open_file(path)`、`ShmArena::create_or_open_file(path)`、および `ShmArena::open_existing_file(path)` は削除せず維持する。
これらの API は、テスト用の隔離 SHM や明示的なパス上書き用途に限定して使用する。

また、`SHM_FILE_FALLBACK_PATH` が `/Library/Preferences/Audio/Data/` 配下であることを前提とした既存テスト（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L918-L924) および [crates/voxid/tests/adr0113_shm_file_fallback.rs](../../crates/voxid/tests/adr0113_shm_file_fallback.rs#L13-L16)）は、一時ディレクトリ等の明示パスによるファイルバックド SHM テストへ整合させる。

## 実装しないこと

- `MacOsShmAudioBackend::open_file`、`ShmArena::create_or_open_file`、`ShmArena::open_existing_file` 自体の廃止。
- `SHM_ARENA_NAME`（`"/voxid-shm-v1"`）、`SHM_PROTOCOL_VERSION`（`3`）、`ShmArenaLayout`、および [ADR 0117](0117-macos-shm-umask-permissions-and-recreate.md) の `umask(0)` と `0o666` 権限ロジックの変更。
- `GuiEngineBridge` の `use_isolated_shm` 判定の修正や `voxid devices discover` の非破壊 read-only 化（別 ADR で扱う）。

## 型とデータ構造

共有メモリのヘッダ構造体 `ShmArenaHeader` および `ShmArenaLayout` は変更しない。
既定の共有メモリ名 `SHM_ARENA_NAME`（`"/voxid-shm-v1"`）とフラグ `SHM_HEADER_FLAG_WORLD_RW`（`0x01`）も現行のまま維持する。

## 不変条件

- I1: `MacOsShmAudioBackend::open_default()` は、`/Library/Preferences/Audio/Data/voxid-shm-v1` への作成および書き込みを試みず、常に POSIX 共有メモリ `SHM_ARENA_NAME`（`/voxid-shm-v1`）を `umask(0)` 下の `0o666` で開く。
- I2: `open_default_virtual_shm()` は、`ShmArena::open_existing(SHM_ARENA_NAME)` を正規経路として最初に試行し、共有メモリファイルの新規作成およびヘッダ初期化を行わない。
- I3: `voxid-hal-driver` の `try_open_shm_arena(SHM_ARENA_NAME)` は、`ShmArena::open_existing(SHM_ARENA_NAME)` を最優先で試行し、SIP 配下の `/Library/Preferences/Audio/Data/voxid-shm-v1` が開けない環境でも POSIX `/voxid-shm-v1` へ接続する。
- I4: 明示パスを受け取る `MacOsShmAudioBackend::open_file(path)`、`ShmArena::create_or_open_file(path)`、および `ShmArena::open_existing_file(path)` は、テスト用または明示上書き用の隔離 SHM として引き続き読み書きできる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `MacOsShmAudioBackend::open_default()` 呼び出し | `/Library/Preferences/Audio/Data/voxid-shm-v1` を作成せず `SHM_ARENA_NAME` を `0o666` で開く | I1 |
| `SHM_ARENA_NAME` が存在する状態での `open_default_virtual_shm()` | `ShmArena::open_existing(SHM_ARENA_NAME)` で同一アリーナを返す | I2 |
| `SHM_ARENA_NAME` が存在する状態での `try_open_shm_arena(SHM_ARENA_NAME)` | POSIX `/voxid-shm-v1` に接続し `attached_via_file == false` を返す | I3 |
| 一時ファイルパスに対する `MacOsShmAudioBackend::open_file(&path)` | 指定パスに `0o666` のファイル SHM を作成しデバイス名を読み書きできる | I4 |

## 受けいれ条件

- A1: `MacOsShmAudioBackend::open_default()` が POSIX `/voxid-shm-v1` を `SHM_HEADER_FLAG_WORLD_RW` 付きで開き、別ハンドルから `ShmArena::open_existing(SHM_ARENA_NAME)` で同一の `engine_pid` とデバイススロットを参照できることをテストで確認できる。
- A2: `open_default_virtual_shm()` が `SHM_ARENA_NAME` の既存共有メモリに接続でき、ファイルを作成しないことをテストで確認できる。
- A3: `voxid-hal-driver` の `try_open_shm_arena(SHM_ARENA_NAME)` が POSIX `/voxid-shm-v1` を優先して接続し、`attached_via_file == false` を返すことをテストで確認できる。
- A4: `MacOsShmAudioBackend::open_file(path)` および `ShmArena::open_existing_file(path)` が一時ディレクトリ等の明示パスで正常に動作することをテストで確認できる。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0147_i<番号>_<内容>` および `adr0147_a<番号>_<内容>` とする。

- [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)（単体テスト）:
  - `adr0147_i1_a1_open_default_uses_posix_shm_without_sip_file_creation`: `MacOsShmAudioBackend::open_default()` が POSIX `SHM_ARENA_NAME` を `SHM_HEADER_FLAG_WORLD_RW` 付きで開き、`ShmArena::open_existing(SHM_ARENA_NAME)` から同じアリーナを参照できることを検証する。
  - `adr0147_i4_a4_explicit_file_backed_shm_remains_functional`: 一時ディレクトリ上の明示パスに対して `MacOsShmAudioBackend::open_file(&path)` と `ShmArena::open_existing_file(&path)` が `0o666` で読み書きできることを検証する。
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)（単体テスト）:
  - `adr0147_i2_a2_open_default_virtual_shm_prefers_posix_arena`: `SHM_ARENA_NAME` が初期化済みの状態で `open_default_virtual_shm()` が POSIX アリーナを返すことを検証する。
- [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs)（単体テスト）:
  - `adr0147_i3_a3_hal_driver_try_open_shm_arena_prefers_posix`: `try_open_shm_arena(SHM_ARENA_NAME)` が POSIX `/voxid-shm-v1` に接続し `attached_via_file == false` を返すことを検証する。

## トレードオフ

SIP 保護下の `/Library/Preferences/Audio/Data/voxid-shm-v1` を既定生成先から除外し POSIX `/voxid-shm-v1` に統一することで、非特権プロセスでの `EPERM` 失敗と、`voxid` 側と `Voxid.driver` 側で異なる経路を見てしまうリスクを排除できる。
一方で、クロスユーザ共有の権限確保は [ADR 0117](0117-macos-shm-umask-permissions-and-recreate.md) の `umask(0)` と `0o666` 作成に全面的に依存することになるが、すでに実機で `Core-Audio-Driver-Service.helper` との疎通が確認されており、追加の特権ディレクトリやヘルパーを必要としない利点が大きい。

## 参考文献

- [ADR 0113: macOS HAL ドライバの更新・再ロードおよび CoreAudio プロパティ修正](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md)
- [ADR 0115: macOS HAL ドライバの共有メモリ経路修正と coreaudiod 再起動時の OS 既定入出力保持](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md)
- [ADR 0117: macOS POSIX 共有メモリの umask 権限修正と旧セグメント再作成](0117-macos-shm-umask-permissions-and-recreate.md)
- [macOS 上で仮想入出力デバイスが OS に露出しない原因調査](../research/2026-12-18-virtual-device-not-exposed-to-os.md)
- [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)
- [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs)
