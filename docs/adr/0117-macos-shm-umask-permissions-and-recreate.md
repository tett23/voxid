# ADR 0117: macOS POSIX 共有メモリの umask 権限修正と旧セグメント再作成

Status: superseded {"changes":[{"part":"不変条件 / I4","by":["docs/adr/0292-keep-ring-positions-across-daemon-starts.md"],"kind":"supplement","note":"決まりは変えない。使えない共有メモリは、その後にバックエンドが消して作り直す。"}]}

## 文脈

[ADR 0115](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md) では、`coreaudiod` サンドボックス対応として `/Library/Preferences/Audio/Data/voxid-shm-v1` へのファイルバックド共有メモリと `ftruncate` の `EINVAL` 回避を導入した。
しかし、POSIX 共有メモリ `ShmArena::create_or_open`（`/voxid-shm-v1`）を経由する経路では、macOS XNU の仕様とプロセスの `umask` により `_coreaudiod` ユーザから共有メモリを開けない問題が残っている。

具体的には、一般ユーザで起動した `voxid` が `shm_open(name, O_CREAT | O_RDWR, 0o666)` で `/voxid-shm-v1` を作成すると、プロセスの `umask`（通常 `0o022`）が適用されてパーミッションが `0o644` になる。
さらに、macOS XNU では `shm_open` 記述子に対する `libc::fchmod(fd, 0o666)` が `EINVAL` を返すため、後から `0o666` に変更できない。
その結果、`_coreaudiod` ユーザで動作する `coreaudiod` 内の `Voxid.driver` が `ShmArena::open_existing`（`shm_open(..., O_RDWR, 0)`）を呼ぶと `EACCES` で失敗し、仮想デバイス数が 0 のままになる。

加えて、既存の `/voxid-shm-v1` が `0o644` で残存している環境では、後続のプロセスが `shm_open(O_CREAT | O_RDWR, 0o666)` を実行しても既存の `0o644` 権限が維持される。
そのため、既存の共有メモリセグメントを破棄して再作成しない限り、権限不足が解消しない。

本 ADR では、`ShmArenaHeader` に全ユーザ読み書き可能であることを示すマーカーフラグを定義し、`ShmArena::create_or_open` が `umask(0)` ガード付きの作成と旧セグメントの `shm_unlink` 再作成を行う仕様を定める。

## 調査した事項

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) および [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) の実装を確認し、以下の事実を確かめた。

- `ShmArenaHeader`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L153-L161)）は `#[repr(C)]` であり、`magic`、`protocol_version`、`max_input_slots`、`max_output_slots`、`engine_pid`、`peer_alive` に続いて `pub reserved: [u8; 3]` を持つ。
- `ShmArena::configure_rw_fd`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L318-L363)）は `libc::fchmod(fd, 0o666)` を呼び出し、`EINVAL` を無視している。
- `ShmArena::create_or_open`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L366-L385)）は `umask` を変更せずに `libc::shm_open(c_name.as_ptr(), libc::O_CREAT | libc::O_RDWR, 0o666)` を呼び出している。
- `ShmArena::initialize_arena`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L494-L512)）は `layout.header.reserved = [0; 3];` で予約領域をゼロ初期化している。
- `Voxid.driver` の `attach_shm_monitor`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L842-L867)）および `poll_shm_names_once`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L890-L940)）は、`ShmArena::open_existing` で `shm_open(..., O_RDWR, 0)` を実行する。

また、macOS XNU 上での `shm_open` と `fchmod` の挙動として、以下が確認されている。

- `shm_open` で得た記述子に対する `libc::fchmod(fd, 0o666)` は `EINVAL` で失敗する。
- `libc::shm_open(c_name, libc::O_CREAT | libc::O_RDWR, 0o666)` はプロセスの `umask`（既定 `0o022`）を適用するため、GUI ユーザ所有かつモード `0o644` の `/voxid-shm-v1` を生成する。
- 既に `0o644` で存在する `/voxid-shm-v1` に対して `shm_open(O_CREAT | O_RDWR, 0o666)` を再実行しても、モードは `0o644` のまま保持される。

## 実装すること

### 1. `ShmArenaHeader` への全ユーザ読み書きマーカーフラグ定義

`ShmArenaHeader` の既存フィールド `reserved: [u8; 3]` の先頭バイト `reserved[0]` をフラグ領域として使用し、全ユーザ読み書き可能（`0o666`）で作成済みであることを示す定数 `SHM_HEADER_FLAG_WORLD_RW`（`0x01`）を定義する。
`ShmArenaLayout` のメモリ配置、`ShmArenaHeader` のサイズとアライメント、および `SHM_PROTOCOL_VERSION`（`3`）は変更しない。

`ShmArena::initialize_arena` は `layout.header.reserved[0]` に設定された `SHM_HEADER_FLAG_WORLD_RW` ビットを保持し、残りの予約バイト（`reserved[1]` および `reserved[2]`）のみを `0` に初期化する。
これにより、`MacOsShmAudioBackend::open_named` が `create_or_open` の直後に `initialize_arena` を呼び出しても、マーカーフラグが消去されない。

### 2. `ShmArena::create_or_open` における `umask(0)` ガードと排他作成

`ShmArena::create_or_open` は、プロセス全体で共有する `std::sync::Mutex<()>` を取得した状態で `libc::umask(0)` を呼び出し、`libc::shm_open(c_name.as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o666)` を実行した直後に元の `umask` 値を `libc::umask(prev_umask)` で復元する。
`shm_open` が成功して新規作成した場合は、`configure_rw_fd` と `map_and_close_fd` を実行した上で、ヘッダの `reserved[0]` に `SHM_HEADER_FLAG_WORLD_RW` を設定する。

### 3. `EEXIST` 時の既存セグメント検査と `shm_unlink` 再作成

`O_CREAT | O_EXCL | O_RDWR` が `EEXIST` で失敗した場合、`ShmArena::create_or_open` は `libc::shm_open(c_name.as_ptr(), libc::O_RDWR, 0)` で既存セグメントを開き、`configure_rw_fd` と `map_and_close_fd` でマップする。
マップした `ShmArenaHeader` の `reserved[0]` に `SHM_HEADER_FLAG_WORLD_RW` が設定されている場合は、既存の `0o666` セグメントとしてそのまま `Ok(arena)` を返す。

`SHM_HEADER_FLAG_WORLD_RW` が設定されていない場合は、古いプロセスが `0o644` で作成した旧セグメントとみなし、マッピングを破棄してから `libc::shm_unlink(c_name.as_ptr())` を呼び出す。
その後、再びプロセス全体の `Mutex` 内で `umask(0)` を適用して `libc::shm_open(c_name.as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o666)` で再作成し、元の `umask` を復元した上で `configure_rw_fd`、`map_and_close_fd`、および `SHM_HEADER_FLAG_WORLD_RW` の設定を行う。

## 実装しないこと

- `SHM_PROTOCOL_VERSION` の引き上げや、`ShmArenaLayout` の構造体レイアウト変更。
- `Voxid.driver` 側（`_coreaudiod` コンテキスト）での `shm_unlink` や共有メモリ再作成（ドライバ側は `open_existing` による読み書き接続のみを行う）。
- `ShmArena::create_or_open_file` の変更（通常ファイルに対する `fchmod(fd, 0o666)` は有効であり、[ADR 0115](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md) で対応済みである）。

## 型とデータ構造

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) に以下の定数を追加する。

```rust
/// `ShmArenaHeader::reserved[0]` に格納する、セグメントが `umask(0)` 下の `0o666` で作成済みであることを示すフラグ。
pub const SHM_HEADER_FLAG_WORLD_RW: u8 = 0x01;
```

`ShmArenaHeader` の定義（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L153-L161)）は変更せず、`reserved[0]` をフラグバイトとして使用する。

## 不変条件

- `I1`: `umask` が非ゼロ（例えば `0o022`）に設定されたプロセスから `ShmArena::create_or_open` で新規の共有メモリセグメントを作成した場合、`shm_open` 呼び出し時の実効 `umask` は `0` であり、呼び出し完了後のプロセス `umask` は元の値に戻る。
- `I2`: `ShmArena::create_or_open` が新規作成または再作成した共有メモリセグメントの `ShmArenaHeader::reserved[0]` には `SHM_HEADER_FLAG_WORLD_RW` が設定されており、続く `ShmArena::initialize_arena` 呼び出し後も保持される。
- `I3`: `SHM_HEADER_FLAG_WORLD_RW` が未設定の既存共有メモリセグメントに対して `ShmArena::create_or_open` を呼び出した場合、`shm_unlink` 後に再作成され、返却される `ShmArena` のヘッダには `SHM_HEADER_FLAG_WORLD_RW` が設定される。
- `I4`: `SHM_HEADER_FLAG_WORLD_RW` が設定済みの既存共有メモリセグメントに対して `ShmArena::create_or_open` を呼び出した場合、`shm_unlink` を実行せず既存のヘッダ内容（`magic`、`protocol_version`、`engine_pid`）を保持したまま `Ok(ShmArena)` を返す。
- `I5`: `ShmArenaHeader` のサイズと `ShmArenaLayout` のレイアウトおよび `SHM_PROTOCOL_VERSION` は変更されない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `umask=0o022` 環境で未存在の共有メモリ名に対する `create_or_open` | 作成成功、`SHM_HEADER_FLAG_WORLD_RW` が設定され、呼び出し後に `umask` が `0o022` に戻る | `I1`, `I2` |
| `SHM_HEADER_FLAG_WORLD_RW` 未設定の既存セグメントに対する `create_or_open` | 旧セグメントが `shm_unlink` されて再作成され、`SHM_HEADER_FLAG_WORLD_RW` が設定される | `I2`, `I3` |
| `SHM_HEADER_FLAG_WORLD_RW` 設定済みの既存セグメントに対する `create_or_open` | `shm_unlink` せず既存ヘッダを維持したまま `Ok(ShmArena)` を返す | `I4` |
| `ShmArena::initialize_arena` を呼び出した後の `header().reserved[0]` | `SHM_HEADER_FLAG_WORLD_RW` が維持され、`reserved[1..]` は `0` になる | `I2`, `I5` |

## 受けいれ条件

- `A1`: `umask=0o022` の環境下で `ShmArena::create_or_open` を実行したとき、作成された共有メモリセグメントが `SHM_HEADER_FLAG_WORLD_RW` を持ち、呼び出し後のプロセス `umask` が `0o022` のままであることを単体テストで検証できる。
- `A2`: `SHM_HEADER_FLAG_WORLD_RW` が未設定の既存共有メモリセグメントが存在する状態で `ShmArena::create_or_open` を実行したとき、`shm_unlink` によりセグメントが再作成されて `SHM_HEADER_FLAG_WORLD_RW` が設定されることを単体テストで検証できる。
- `A3`: `SHM_HEADER_FLAG_WORLD_RW` が設定済みの既存共有メモリセグメントに対して 2 回目の `ShmArena::create_or_open` を実行したとき、既存ヘッダが破壊されずに開けることを単体テストで検証できる。
- `A4`: macOS 実機で `0o644` の `/voxid-shm-v1` が残存する状態から `voxid` を起動したとき、`coreaudiod`（`_coreaudiod` ユーザ）内の `Voxid.driver` が `ShmArena::open_existing` で共有メモリへ接続でき、仮想デバイスが公開される。

## テスト設計

単体テストは [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) に追加する。

- `adr0117_i1_i2_a1_create_or_open_sets_world_rw_flag_and_restores_umask`: プロセスの `umask` を `0o022` に設定した状態で新規名に対して `ShmArena::create_or_open` を呼び出し、`header().reserved[0] & SHM_HEADER_FLAG_WORLD_RW != 0` が成り立つこと、呼び出し後の `umask` が `0o022` に戻ること、および `initialize_arena` 後もフラグが保持されることを検証する。
- `adr0117_i2_i3_a2_create_or_open_recreates_stale_segment_without_world_rw_flag`: 先に `SHM_HEADER_FLAG_WORLD_RW` を持たない共有メモリセグメントを作成した状態で `ShmArena::create_or_open` を呼び出し、旧セグメントが `shm_unlink` されて再作成され、新しいヘッダに `SHM_HEADER_FLAG_WORLD_RW` が設定されることを検証する。
- `adr0117_i4_a3_create_or_open_preserves_existing_world_rw_segment`: `create_or_open` と `initialize_arena` で初期化済みのセグメントに対して再度 `create_or_open` を呼び出し、既存の `magic`、`protocol_version`、および `engine_pid` が保持されることを検証する。

手動確認（`A4`）では、macOS 実機で `voxid` を起動した状態で `Voxid.driver` が `coreaudiod` から `/voxid-shm-v1` へ接続でき、`system_profiler SPAudioDataType` に `Voxid` 仮想デバイスが表示されることを確認する。

## トレードオフ

`umask` はプロセス全体のグローバル状態であるため、マルチスレッド環境で `umask(0)` を呼び出すと、同一プロセス内の別スレッドが同じ瞬間に作成するファイルやディレクトリの権限にも影響する可能性がある。
本設計では `Mutex` で `umask(0)` から `shm_open` と `umask` 復元までの区間を最小限に限定することで、異なるスレッド間の `umask` 競合と復元漏れを防ぐ。

また、`ShmArenaHeader::reserved[0]` を再利用する設計は ABI と `SHM_PROTOCOL_VERSION` を維持できる利点がある一方、将来の拡張で `reserved` バイトを使用する際には `reserved[0]` のビット `0x01` が予約済みであることを前提にする必要がある。

## 参考文献

- [ADR 0115: macOS HAL ドライバの共有メモリ経路修正と coreaudiod 再起動時の OS 既定入出力保持](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md)
- [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)
- [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs)
