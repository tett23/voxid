# ADR 0186: 共有メモリ権限、macOS TCC ブロック、GUI アイコン、および外部コマンド呼び出しの安全性強化

Status: accepted-pending {"depends":["docs/adr/0014-gui-driver-install-and-permission-actions.md","docs/adr/0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md","docs/adr/0117-macos-shm-umask-permissions-and-recreate.md","docs/adr/0147-unify-macos-shm-default-path-to-posix.md","docs/adr/0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md"]}

## 文脈

[コードベース全体監査](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md#L149-L184) および [macOS Dock アイコンの設計バグ報告](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md#L113-L115) が報告した問題のうち、セキュリティ高重大度の 3 件は [ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) で解消された。
さらに、実行時ディレクトリの権限管理は [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) で、ローカル IPC の読込上限は [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) でそれぞれ解消された。

しかし、監査報告書で報告された課題のうち、セキュリティの中重大度 2 件・低重大度 1 件の計 3 件（[167〜184 行目](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md#L167-L184)）と、設計バグの低重大度 1 件（[113〜115 行目](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md#L113-L115)）の計 4 件が、`main` ブランチの現行コードに未修正のまま残っている。
セキュリティの 3 件とは、第 1 に共有メモリ管理の `umask(0)`・`0o666`・`O_NOFOLLOW` および所有者検証の欠如（中）、第 2 に macOS マイク権限取得の `Arc::into_raw` リークとスタックブロック ABI 不備（中）、第 3 に GUI フォルダ選択の `PATH` 依存外部コマンド起動（低）である。
設計バグの 1 件とは、第 4 の課題である GUI 起動時の macOS Dock アイコン生成における解放コールバックなし `CGDataProviderCreateWithData` 呼び出し（[113〜115 行目](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md#L113-L115)）である。

本 ADR は、これら未修正の 4 件の残課題を解消する設計を定める。
あわせて、既に他の ADR で解消された項目を実コード照合結果とともに対象外として明確に記録する。

## 調査した事項

`main` ブランチ（コミット `dc08c2a`）の実コードを 1 件ずつ照合し、修正済みの項目と未修正の残課題を次のとおり確認した。

### 既に修正済みの項目（本 ADR の対象外）

調査時点の監査報告書では以下の 5 領域が指摘されたが、先行する 3 つの ADR により既に修正済みであるため本 ADR の対象から除外する。

1. `crates/voxid/src/driver/inspect.rs` の特権実行経路と文字列サニタイズ: 調査時点では `cwd` 祖先探索、`PATH` 依存コマンド呼び出し、および AppleScript 制御文字の素通りが指摘されたが、[ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) で修正済みである。
   具体的には、`find_dev_build_driver_script` の `ctx.exe_path` 限定（[444〜454 行目](../../crates/voxid/src/driver/inspect.rs#L444-L454)）、`resolve_voxid_cli_bin_from` の裸 `"voxid"` フォールバック廃止（[457〜467 行目](../../crates/voxid/src/driver/inspect.rs#L457-L467)）、`applescript_escape` の制御文字サニタイズ（[412〜426 行目](../../crates/voxid/src/driver/inspect.rs#L412-L426)）、および `/usr/bin/id`、`/bin/sh`、`/usr/bin/osascript`、`/usr/bin/open`、`/usr/bin/killall`、`/usr/sbin/chown` の絶対パス固定（[155 行目](../../crates/voxid/src/driver/inspect.rs#L155)、[487 行目](../../crates/voxid/src/driver/inspect.rs#L487)、[524 行目](../../crates/voxid/src/driver/inspect.rs#L524)、[573 行目](../../crates/voxid/src/driver/inspect.rs#L573)、[656 行目](../../crates/voxid/src/driver/inspect.rs#L656)、および [709 行目](../../crates/voxid/src/driver/inspect.rs#L709)）が実装されている。
2. `crates/voxid/src/engine/local_bridge.rs` の認証とリソース上限: 調査時点では無認証のループバック待受と無制限のスレッドおよびヘッダ読込が指摘されたが、[ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) で修正済みである。
   具体的には、定数時間比較の Bearer トークン検証（[151〜175 行目](../../crates/voxid/src/engine/local_bridge.rs#L151-L175)、[420〜433 行目](../../crates/voxid/src/engine/local_bridge.rs#L420-L433)）、ループバック `Host` と `Origin` 検証（[177〜208 行目](../../crates/voxid/src/engine/local_bridge.rs#L177-L208)、[391〜418 行目](../../crates/voxid/src/engine/local_bridge.rs#L391-L418)）、同時接続上限 `32`（[23 行目](../../crates/voxid/src/engine/local_bridge.rs#L23)、[224〜246 行目](../../crates/voxid/src/engine/local_bridge.rs#L224-L246)）、およびヘッダ行長 `8192`、ヘッダ行数 `64`、不正 `Content-Length` 拒否（[25〜29 行目](../../crates/voxid/src/engine/local_bridge.rs#L25-L29)、[292〜370 行目](../../crates/voxid/src/engine/local_bridge.rs#L292-L370)、[435〜445 行目](../../crates/voxid/src/engine/local_bridge.rs#L435-L445)）が実装されている。
3. `crates/voxid/src/io_macos.rs` と `crates/voxid-hal-driver/src/macos.rs` の CoreAudio 境界検証: 調査時点では `AudioBufferList` と `qualifier_data` の境界およびアライメント未検証が指摘されたが、[ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) で修正済みである。
   具体的には、`validate_stereo_f32_output_buffer` と `stereo_f32_output_slice_mut` の全 3 種レンダーコールバック適用（[io_macos.rs 1333〜1380 行目](../../crates/voxid/src/io_macos.rs#L1333-L1380)、[1533 行目](../../crates/voxid/src/io_macos.rs#L1533)、[1762 行目](../../crates/voxid/src/io_macos.rs#L1762)）、`process_tap_io_proc` のアライメント検証（[2387〜2399 行目](../../crates/voxid/src/io_macos.rs#L2387-L2399)）、および `read_qualifier_cfstring_ptr` と `validated_hal_io_sample_count`（[crates/voxid-hal-driver/src/macos.rs 1934 行目](../../crates/voxid-hal-driver/src/macos.rs#L1934)、[2472〜2524 行目](../../crates/voxid-hal-driver/src/macos.rs#L2472-L2524)）が実装されている。
4. `crates/voxid/src/engine/lock.rs` の `runtime_dir` 権限: 調査時点では `0o700` 未強制が指摘されたが、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) で修正済みである。
   具体的には、`ensure_private_dir` が `0o700` を強制し、`RuntimeLock::acquire` および `IpcServer::bind` の双方から呼ばれている（[lock.rs 22〜27 行目](../../crates/voxid/src/engine/lock.rs#L22-L27)、[77 行目](../../crates/voxid/src/engine/lock.rs#L77)、[ipc.rs 354 行目](../../crates/voxid/src/engine/ipc.rs#L354)）。
5. `crates/voxid/src/engine/ipc.rs` の `read_line` 最大長制限: 調査時点では無制限行読込によるメモリ DoS が指摘されたが、[ADR 0166](0166-binary-ipc-and-live-diff-commit.md) で `read_line` を用いる NDJSON 方式が廃止され修正済みである。
   具体的には、`drain_buffered_frames` が `decode_frame_header` で 12 バイト `VXIP` ヘッダを検証し、`MAX_IPC_PAYLOAD_BYTES`（16 MiB）超過時に即時切断し、`PARTIAL_FRAME_TIMEOUT`（5 秒）で不完全フレームを破棄している（[ipc.rs 31 行目](../../crates/voxid/src/engine/ipc.rs#L31)、[627〜677 行目](../../crates/voxid/src/engine/ipc.rs#L627-L677)、[ipc_wire.rs 29 行目](../../crates/voxid/src/engine/ipc_wire.rs#L29)、[157〜179 行目](../../crates/voxid/src/engine/ipc_wire.rs#L157-L179)）。

### 未修正の実残課題（本 ADR の対象）

一方で、以下の 4 件の実装欠陥は `main`（`dc08c2a`）にそのまま残っている。

- **共有メモリの `umask(0)`、`0o666`、および `O_NOFOLLOW` 欠如**:
  [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L381-L400) の `with_zero_umask` は `SHM_UMASK_LOCK` の下でプロセス全体の `libc::umask(0)` を呼び出すため、同一プロセス内の別スレッドが行うファイル作成と競合する。
  また、同ファイルの `configure_rw_fd`（[336 行目](../../crates/voxid/src/backend/shm.rs#L336)）、`create_or_open`（[497 行目](../../crates/voxid/src/backend/shm.rs#L497)）、および `create_or_open_file`（[527 行目](../../crates/voxid/src/backend/shm.rs#L527)）はすべて `0o666` を設定しており、ファイルバックド経路や非 macOS 環境でも他ユーザからの読み書きが可能である。
  さらに、`create_or_open_file` の既存ファイル開通（[530 行目](../../crates/voxid/src/backend/shm.rs#L530)）および `open_existing_file`（[572 行目](../../crates/voxid/src/backend/shm.rs#L572)）には `O_NOFOLLOW` がなく、`open_existing`（[546 行目](../../crates/voxid/src/backend/shm.rs#L546)）を含めて `fstat` による `S_ISREG` と所有者の検査がない。
  なお、macOS 実機の `/System/Library/Sandbox/Profiles/com.apple.audio.coreaudiod.sb`（141 行目）および `id _coreaudiod`（`uid=202(_coreaudiod) gid=202(_coreaudiod)`）を確認した結果、`coreaudiod` は `(allow ipc-posix-shm)` で POSIX 共有メモリへ接続する一方、一般ログインユーザと共通の Unix グループを持たず、`/Library/Preferences/Audio/Data` は SIP 保護下にある（[ADR 0147](0147-unify-macos-shm-default-path-to-posix.md)）。
- **macOS TCC マイク権限取得の `Arc::into_raw` リークとスタックブロック ABI 不備**:
  [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L305) の `request_microphone_access` は `Arc::into_raw(Arc::clone(&tx_arc))` を生成しているが、対応する `Arc::from_raw` がなく強参照が毎回リークする。
  さらに、`AUTH_BLOCK_DESCRIPTOR`（[256〜259 行目](../../crates/voxid/src/driver/inspect.rs#L256-L259)）に `copy` および `dispose` ヘルパーがなく、`AuthBlockLiteral`（[307〜314 行目](../../crates/voxid/src/driver/inspect.rs#L307-L314)）は `flags: 0` の `_NSConcreteStackBlock` を非同期の `AVCaptureDevice requestAccessForMediaType:completionHandler:` へ渡している。
- **GUI Dock アイコン生成の解放コールバック欠如**:
  [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs#L652-L657) の `set_macos_dock_icon` は関数ローカルの `rgba: Vec<u8>` の先頭ポインタを `release_data = ptr::null()` で `CGDataProviderCreateWithData` へ渡し、[712 行目](../../crates/voxid-gui/src/main.rs#L712) の関数終了時に `rgba` を解放している。
- **GUI フォルダ選択の `PATH` 依存外部コマンド呼び出し**:
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6262-L6381) の `choose_asset_folder`（[6262 行目](../../crates/voxid-gui/src/app.rs#L6262)、[6278 行目](../../crates/voxid-gui/src/app.rs#L6278)）および `choose_recording_folder`（[6365 行目](../../crates/voxid-gui/src/app.rs#L6365)、[6381 行目](../../crates/voxid-gui/src/app.rs#L6381)）は、`osascript` と `zenity` を裸のコマンド名で起動している。

## 実装すること

### 1. 共有メモリの `umask(0)` 廃止、権限最小化、および `O_NOFOLLOW` と所有者検証

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) から親プロセスのグローバル状態を変更する `with_zero_umask` と `SHM_UMASK_LOCK` を削除し、ファイルバックド経路と POSIX 経路を次のとおり強化する。

ファイルバックド共有メモリ（`create_or_open_file`、`open_existing_file`、および `MacOsShmAudioBackend::open_file`）では、作成および再作成時の権限を `0o666` から `0o600` へ引き締め、`configure_rw_fd` も `0o600` 経路に対して `0o600` を設定する。
これに伴い、[ADR 0115](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md) および [ADR 0147](0147-unify-macos-shm-default-path-to-posix.md) が定めた明示パス用ファイルバックド共有メモリの `0o666` 権限仕様を `0o600` へ更新する。

また、ファイル開通経路では `O_NOFOLLOW` と `fstat` を組み合わせてシンボリックリンク追従と不適格なファイル種別を排除する。
新規作成時は `libc::O_CREAT | libc::O_EXCL | libc::O_RDWR | libc::O_NOFOLLOW` を用い、既存ファイル開通時（`create_or_open_file` の既存パス開通および `open_existing_file`）には `libc::O_RDWR | libc::O_NOFOLLOW` を指定する。
さらに、開通後の記述子には `fstat` を実行し、`S_ISREG`（通常ファイルであること）と `st_uid == libc::geteuid()`（現プロセスと同一実効 UID であること）を検証する。

一方で、既存ファイルに対する拒否時のエラー種別と再作成条件は呼び出し関数ごとに一意に定める。
`open_existing_file` は追加で `(st.st_mode & 0o077) == 0` を要求し、他 UID 所有または `(st.st_mode & 0o077) != 0` のときは `AudioBackendError::PermissionDenied` を、非通常ファイル（`!S_ISREG`）または `O_NOFOLLOW` によるシンボリックリンク拒否（`ELOOP`）を含む開通・`fstat` 失敗時は `AudioBackendError::IpcError` を返す。
`create_or_open_file` も他 UID 所有の既存ファイルは `unlink` せず `AudioBackendError::PermissionDenied` で拒否し、非通常ファイルや `O_NOFOLLOW` 拒否は `unlink` せず `AudioBackendError::IpcError` で拒否し、同一 UID 所有かつ通常ファイルで `0o077` ビットが立つ旧ファイルを検出したときのみ `unlink` して `0o600` で再作成する。

POSIX 共有メモリでは、所有者限定の新規 API `ShmArena::create_or_open_private(name: &str)` を追加し、`umask` を変更せずにモード `0o600` で作成する。
同様に、非 macOS Unix 環境における `ShmArena::create_or_open` もクロスユーザの HAL ドライバ共有が不要なため、モード `0o600` で作成し `umask(0)` を行わない。

一方、macOS 環境で `_coreaudiod`（UID 202）との共有が必須となる `ShmArena::create_or_open`（`/voxid-shm-v1` 等）に限り、短命の `fork()` 子プロセスに `umask(0)` を隔離する。
子プロセスは `libc::umask(0)` 後に `libc::shm_open(c_name, libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o666)` を実行し、成功時は `libc::close` して `libc::_exit(0)`、`errno == libc::EEXIST` 時は `libc::_exit(1)`、その他の失敗時は `libc::_exit(2)` で終了する。
親プロセスは `libc::waitpid` を `EINTR` のあいだリトライして終了ステータスを取得し、`WIFEXITED(status)` かつ `WEXITSTATUS(status) == 0` なら `shm_open(O_RDWR, 0)` で開いて `fstat` 検証、サイズ調整、およびマッピングを行い、`WEXITSTATUS(status) == 1` なら `EEXIST` 経路へ進み、それ以外の終了ステータスやシグナル終了時は `AudioBackendError::IpcError` を返す。

続いて `EEXIST` 経路では、親プロセスが既存セグメントを `shm_open(c_name, libc::O_RDWR, 0)` で開き、`fstat` で `st_uid == libc::geteuid()` を検証する。
他 UID 所有であれば `shm_unlink` も `mmap` も行わず `AudioBackendError::PermissionDenied` を返し、同一 UID 所有であれば `configure_rw_fd` と `map_and_close_fd` でマッピングしたうえで `SHM_HEADER_FLAG_WORLD_RW` を確認する。
このフラグが設定済みであればそのまま返し、同一 UID 所有かつ `SHM_HEADER_FLAG_WORLD_RW` 未設定の旧セグメントであった場合に限り、マッピングを閉じて `libc::shm_unlink`（`ENOENT` は許容）を実行し、`fork()` 子プロセスによる `O_CREAT | O_EXCL` 作成を 1 回再実行して開く。

さらに、`create_or_open`、`create_or_open_private`、および新規追加の `ShmArena::open_existing_owned`（`MacOsShmAudioBackend::inspect_named` と [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L396) の `open_default_virtual_shm` が使用）では、`fstat` で `st_uid == libc::geteuid()` を検証して他ユーザによる事前占拠セグメントの `mmap` を拒否し、`AudioBackendError::PermissionDenied` を返す。
一方で、[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1000-L1012) の `_coreaudiod` コンテキストのみ `ShmArena::open_existing` を継続利用し、ログインユーザが所有する `/voxid-shm-v1` への接続を維持する。

### 2. macOS TCC マイク権限ブロックの ABI 準拠と `Arc` 解放

[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs) の `macos_tcc` モジュールを Clang Block Implementation Specification に準拠させ、強参照カウントのリークと未定義動作を解消する。

`BLOCK_HAS_COPY_DISPOSE: i32 = 1 << 25` を定義し、`BlockDescriptor` に `copy_helper` と `dispose_helper` を追加する。
`copy_helper` は `!dst.is_null() && !src.is_null()` を確認したうえで `(*dst).tx_ptr = (*src).tx_ptr` を代入し、複製元ブロックの `tx_ptr` が非 null の場合に `Arc::increment_strong_count` で参照カウントを 1 増やし、`dispose_helper` は `!block.is_null()` を確認して解放対象ブロックの `tx_ptr` が非 null の場合に `drop(Arc::from_raw(tx_ptr))` で参照カウントを 1 減らして `(*block).tx_ptr` へ null を書き戻す。
`request_microphone_access` は `Arc::into_raw(Arc::new(tx))` により所有権 1 件を持つ `AuthBlockLiteral`（`flags: BLOCK_HAS_COPY_DISPOSE`）を構築し、呼び出し元のスタック側参照を関数終了時に必ず `Arc::from_raw` で 1 回だけ解放する RAII ガード `RawArcGuard` を設ける。
これにより、Objective-C ランタイムがブロックを `_Block_copy` した場合も同期コールバックして複製しなかった場合も、`Arc` の参照カウントが厳密に一致する。

### 3. macOS Dock アイコン生成の解放コールバック実装

[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs) の `set_macos_dock_icon` で、`rgba: Vec<u8>` の所有権を `CGDataProvider` へ移し、解放コールバックで安全に破棄する。

ジェネリック関数 `create_owned_cg_data_provider<T: AsRef<[u8]>>(data: T)` を設け、`data` を `Box::into_raw(Box::new(data))` として `CGDataProviderCreateWithData` の `info` 引数へ渡し、`release_data` には `release_cg_data_box::<T>` コールバック関数ポインタを渡す。
`release_cg_data_box<T>` は `info` が非 null のときに `drop(Box::from_raw(info.cast::<T>()))` を実行し、`CGDataProviderCreateWithData` 自体が null を返した場合のみ呼び出し側で即座に `Box::from_raw` してリークを防ぐ。
`set_macos_dock_icon` は `rgba: Vec<u8>` を `create_owned_cg_data_provider` へ渡し、`create_owned_cg_data_provider`、`release_cg_data_box`、およびこれらが用いる CoreGraphics の `extern "C"` 宣言（`CGDataProviderCreateWithData` と `CGDataProviderRelease`）は `feature = "native-window"` を付けず `#[cfg(target_os = "macos")]` のみで有効化して、`cargo test` 既定構成でも `CGDataProviderRelease` に連動した解放挙動を単体テストで検証できるようにする。

### 4. GUI フォルダ選択の外部コマンド絶対パス固定

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `choose_asset_folder` と `choose_recording_folder` から `PATH` 依存のコマンド呼び出しを排除し、共通のフォルダ選択ヘルパー関数 `pick_directory_via_system_dialog` へ統合する。

macOS では `/usr/bin/osascript` の絶対パスを直接起動する。
Linux では `PATH` 環境変数を参照せず、信頼できる固定の絶対パス候補 `["/usr/bin/zenity", "/bin/zenity", "/usr/local/bin/zenity"]` の中から `std::path::Path::new(candidate).is_file()`（`Path::is_file()`）で通常ファイルとして存在する先頭の絶対パスを `resolve_trusted_binary_path` で解決して起動し、候補がいずれも存在しない場合は外部プロセスを起動せず `None` を返す。

## 実装しないこと

- 既に [ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md)、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)、および [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) で解消済みの領域（`inspect.rs` の特権コマンドと探索とエスケープ、`LocalBridgeServer`、`io_macos.rs`、`voxid-hal-driver`、`lock.rs`、および `ipc.rs`）の仕様変更。
- macOS の `/voxid-shm-v1` 自体の `LaunchDaemon` 化や XPC サービス化（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) で非特権常駐方針を定めており、現行の `SHM_PROTOCOL_VERSION = 3` を維持する）。
- [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L596) の Linux 専用診断関数 `inspect_pipewire_status` における `pw-cli` 呼び出し、[crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs) のサービス管理コマンド、および `resolve_driver_bundle_path` の変更。
- 外部ダイアログクレートの追加導入（既存の外部コマンド呼び出しの絶対パス固定にとどめる）。

## 型とデータ構造

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) における追加および変更点は以下のとおりとする。

```rust
// crates/voxid/src/backend/shm.rs
impl ShmArena {
    /// Creates or opens a private `0o600` POSIX shared memory region without changing process `umask`.
    pub fn create_or_open_private(name: &str) -> Result<Self, AudioBackendError> { /* ... */ }

    /// Opens an existing POSIX shared memory region owned by the current effective UID.
    pub fn open_existing_owned(name: &str) -> Result<Self, AudioBackendError> { /* ... */ }
}
```

[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs) の `macos_tcc` に追加する Block ABI 定義と RAII ガードは以下のとおりとする。

```rust
// crates/voxid/src/driver/inspect.rs (mod macos_tcc)
const BLOCK_HAS_COPY_DISPOSE: i32 = 1 << 25;

#[repr(C)]
struct BlockDescriptor {
    reserved: usize,
    size: usize,
    copy_helper: unsafe extern "C" fn(*mut AuthBlockLiteral, *const AuthBlockLiteral),
    dispose_helper: unsafe extern "C" fn(*mut AuthBlockLiteral),
}

struct RawArcGuard<T>(*const T);

impl<T> Drop for RawArcGuard<T> {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Constructed from `Arc::into_raw`; dropped once on scope exit.
            unsafe { drop(Arc::from_raw(self.0)) };
        }
    }
}
```

[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs) および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) のヘルパー関数は以下のとおりとする。

```rust
// crates/voxid-gui/src/main.rs
#[cfg(target_os = "macos")]
unsafe extern "C" fn release_cg_data_box<T>(
    info: *mut core::ffi::c_void,
    _data: *const core::ffi::c_void,
    _size: usize,
) { /* ... */ }

#[cfg(target_os = "macos")]
fn create_owned_cg_data_provider<T: AsRef<[u8]>>(data: T) -> *mut core::ffi::c_void { /* ... */ }

// crates/voxid-gui/src/app.rs
const TRUSTED_ZENITY_PATHS: &[&str] = &[
    "/usr/bin/zenity",
    "/bin/zenity",
    "/usr/local/bin/zenity",
];

fn resolve_trusted_binary_path<'a>(candidates: &[&'a str]) -> Option<&'a str> { /* ... */ }

#[cfg(not(target_family = "wasm"))]
fn pick_directory_via_system_dialog(macos_prompt: &str) -> Option<String> { /* ... */ }
```

## 不変条件

- `I1`: `ShmArena::create_or_open`、`ShmArena::create_or_open_private`、および `ShmArena::create_or_open_file` の実行中および実行前後において、親プロセスの `umask` は変更されず、別スレッドから観測される `umask` 値は常に呼び出し前の値と一致する。
- `I2`: `ShmArena::create_or_open_file`、`ShmArena::create_or_open_private`、および非 macOS Unix の `ShmArena::create_or_open` が生成する共有メモリオブジェクトは常にモード `0o600` であり、かつ `create_or_open_file` と `open_existing_file` はシンボリックリンク、非通常ファイル、および他 UID 所有ファイルを常に拒否し、`open_existing_file` はさらに `(st_mode & 0o077) != 0` のファイルを拒否する。
- `I3`: `ShmArena::create_or_open`、`ShmArena::create_or_open_private`、および `ShmArena::open_existing_owned` は `st_uid != geteuid()` の既存 POSIX 共有メモリを `PermissionDenied` で拒否し、他ユーザが作成したセグメントをマップしない。
- `I4`: `AuthBlockLiteral` に対して `copy_helper`、`dispose_helper`、および `RawArcGuard` の解放を各 1 回実行した場合と、`copy_helper` なしで `RawArcGuard` の解放のみを実行した場合の双方において、`Arc<SyncSender<bool>>` の強参照カウントは常に `0` になりリークも二重解放も起きない。
- `I5`: `create_owned_cg_data_provider` で生成した `CGDataProvider` を `CGDataProviderRelease` で解放したとき、所有バッファは `release_cg_data_box` コールバックによって必ず 1 回だけ解放され、かつ `crates/voxid-gui/src/app.rs` のフォルダ選択経路に `PATH` 依存のコマンド呼び出しが存在しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `umask=0o022` 下で別スレッド監視つき `create_or_open`、`create_or_open_private`、および `create_or_open_file` | 親プロセス `umask` が一度も `0` にならず `0o022` を維持する | `I1` |
| シンボリックリンクまたは FIFO を指すパスへの `create_or_open_file` と `open_existing_file` | `O_NOFOLLOW` または `S_ISREG` 検査により `IpcError` を返す | `I2` |
| 他 UID 所有ファイルへの `create_or_open_file` と `open_existing_file`、または `(st_mode & 0o077) != 0` ファイルへの `open_existing_file` | `PermissionDenied` を返し `unlink` も `mmap` も行わない | `I2` |
| `umask=0o022` 下での `create_or_open_file`、`create_or_open_private`、および非 macOS Unix `create_or_open` | 作成された実体のパーミッションが `0o600` になる | `I2` |
| 所有者 UID が異なる既存共有メモリへの `create_or_open`、`create_or_open_private`、または `open_existing_owned` の検証呼び出し | `PermissionDenied` を返し `mmap` しない | `I3` |
| `copy_helper` 後に `dispose_helper` と `RawArcGuard` を解放（および複製なしで解放） | 強参照が完全に消滅し `Weak::upgrade()` が `None` になる | `I4` |
| 所有バッファ付き `create_owned_cg_data_provider` に対する `CGDataProviderRelease` | 解放コールバックが 1 回発火してバッファがドロップされる | `I5` |
| `crates/voxid-gui/src/app.rs` の `Command::new` 呼び出し検査 | 裸の `"osascript"` と `"zenity"` が 0 件で絶対パスのみ使う | `I5` |

## 受けいれ条件

- `A1`: [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) から親プロセス内の `libc::umask(0)` が削除され、ファイルバックド共有メモリ、`create_or_open_private`、および非 macOS Unix の `create_or_open` が `0o600` で作成され、`create_or_open_file` と `open_existing_file` が `O_NOFOLLOW` と `fstat` 検証（`open_existing_file` の `(st_mode & 0o077) == 0` 検査を含む）を行い、`create_or_open` と `open_existing_owned` が他 UID 所有の既存 POSIX 共有メモリを拒否し、既存の `0o666` 前提テストが新仕様へ更新されていることを単体テストおよび結合テストで確認する。
- `A2`: [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs) の `macos_tcc` が `BLOCK_HAS_COPY_DISPOSE` 付きの `copy_helper`、`dispose_helper`、および `RawArcGuard` を備え、複製有無を問わず `Arc` の強参照カウントが正しく回収されることを単体テストで確認する。
- `A3`: [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs) の `set_macos_dock_icon` が `#[cfg(target_os = "macos")]` の `create_owned_cg_data_provider` と `release_cg_data_box` を用いて `CGDataProviderCreateWithData` を呼び出し、`CGDataProviderRelease` 時にバッファが 1 回解放されることを `feature = "native-window"` 非有効の既定 `cargo test` 下で単体テストで確認する。
- `A4`: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `choose_asset_folder` および `choose_recording_folder` が `/usr/bin/osascript` または固定絶対パス候補の `zenity` のみを使用し、裸の `"osascript"` と `"zenity"` が存在しないことを単体テストで確認する。

## テスト設計

すべての受けいれ条件は `cargo test` でスキップなし（`#[ignore]` なし）の自動テストとして実装し、テスト名は `adr0186_i<番号>_...` および `adr0186_a<番号>_...` の形式に従う。

- [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) および [crates/voxid/tests/adr0113_shm_file_fallback.rs](../../crates/voxid/tests/adr0113_shm_file_fallback.rs)（単体および結合テスト）:
  - `adr0186_i1_a1_shm_create_does_not_mutate_parent_umask`: 親プロセスの `umask` を `0o022` に固定し、別スレッドで `umask` を連続監視しながら `create_or_open`、`create_or_open_private`、および `create_or_open_file` を呼び出しても `0` が観測されないことを検証する（`I1`, `A1`）。
  - `adr0186_i2_a1_file_shm_enforces_0600_and_rejects_symlinks`: `create_or_open_file` と `open_existing_file` がシンボリックリンクと非通常ファイルを `IpcError` で拒否すること、`open_existing_file` が `(st_mode & 0o077) != 0` のファイルを `PermissionDenied` で拒否すること、および通常ファイル作成と `0o077` ビット付き同一 UID 旧ファイル再作成で `0o600` になることを検証する（`I2`, `A1`）。
  - `adr0186_i2_i3_a1_private_posix_shm_and_uid_validation`: `create_or_open_private`（および非 macOS Unix の `create_or_open`）が `0o600` で作成すること、`open_existing_owned` が同一 UID 所有の既存セグメントを開けること、および `create_or_open` と `open_existing_owned` が共有する所有者検証経路へ異なる UID を与えた場合に `PermissionDenied` を返して `mmap` しないことを検証する（`I2`, `I3`, `A1`）。
  - 既存のファイルバックド `0o666` アサーション（[crates/voxid/tests/adr0113_shm_file_fallback.rs](../../crates/voxid/tests/adr0113_shm_file_fallback.rs#L21)、[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L1052)、および [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L1311)）の期待値を `0o600` へ更新する。あわせて、`adr0125_i7_a2_create_or_open_file_sets_world_rw_restores_umask_and_recreates_stale`（[1215〜1260 行目](../../crates/voxid/src/backend/shm.rs#L1215-L1260)）は `SHM_HEADER_FLAG_WORLD_RW` 前提から「親 `umask` 非変更、`0o600` 作成、および `0o077` ビット付き旧ファイルの `unlink` + `0o600` 再作成」を検証する内容へ更新し、`adr0117` 系テスト（[1105〜1212 行目](../../crates/voxid/src/backend/shm.rs#L1105-L1212)）の `SHM_HEADER_FLAG_WORLD_RW` / `0o666` 検証は `#[cfg(target_os = "macos")]` 限定とし、非 macOS Unix では `#[cfg(not(target_os = "macos"))]` 分岐または専用テストで `0o600` 作成を検証する。
- [crates/voxid/src/driver/tests.rs](../../crates/voxid/src/driver/tests.rs)（macOS 単体テストまたは ABI 共通テスト）:
  - `adr0186_i4_a2_tcc_block_copy_dispose_balances_arc_refcount`: `AuthBlockLiteral` の `copy_helper`、`dispose_helper`、および `RawArcGuard` を用い、コピーあり経路とコピーなし経路の双方で `Weak::upgrade().is_none()` により解放完了を検証する（`I4`, `A2`）。
- [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs)（`#[cfg(target_os = "macos")]` 単体テスト、`feature = "native-window"` 不要）:
  - `adr0186_i5_a3_dock_icon_data_provider_releases_buffer_on_release`: `AsRef<[u8]>` と `Drop` カウンタを実装したバッファ型を `create_owned_cg_data_provider` へ渡し、`CGDataProviderRelease` 呼び出し前には解放されず、解放直後にカウンタが `1` になることを検証する（`I5`, `A3`）。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（単体テスト）:
  - `adr0186_i5_a4_folder_picker_uses_trusted_absolute_paths`: `resolve_trusted_binary_path` が既存の絶対パス候補のみを返すこと、および `crates/voxid-gui/src/app.rs` 内に裸の `Command::new("osascript")` と `Command::new("zenity")` が存在しないことを検証する（`I5`, `A4`）。

## トレードオフ

macOS 本番の `/voxid-shm-v1` 作成時に `fork()` 子プロセスを 1 回起動する設計は、親プロセスの `umask` 競合を完全に解消する代わりに初回生成時のみプロセス生成コストが生じる。
しかし、共有メモリ作成はエンジン起動時の 1 回のみであり、リアルタイム音声コールバック経路では一切発生しない。
また、macOS 上で一般ユーザと `_coreaudiod` が同一グループを持たず `coreaudiod` サンドボックスにより SIP 外ファイル共有も制限されるため、`/voxid-shm-v1` の `0o666` 権限自体は維持されるが、ファイルバックド共有メモリと非 macOS 共有メモリの `0o600` 化、`O_NOFOLLOW` 強制、および所有者検証により攻撃面を実用上の最小限へ抑えられる。

一方、`crates/voxid-gui/src/app.rs` で `zenity` の探索先を固定絶対パス候補に限定すると、非標準ディレクトリにのみ `zenity` を配置した Linux 環境ではフォルダ選択ダイアログが開かなくなる。
しかし、利用者は設定ファイルやテキスト入力欄からパスを直接指定できるため、特権無防備な `PATH` 依存実行を残すよりも安全性を優先する。

## 参考文献

- [コードベース全体監査およびグラフ `node_index` ズレによる出力無音・急変バグ調査](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md)
- [macOS 上で仮想入出力デバイスが OS に露出しない原因調査](../research/2026-12-18-virtual-device-not-exposed-to-os.md)
- [ADR 0014: GUI からのワンクリックドライバ導入と macOS TCC 権限アクション](0014-gui-driver-install-and-permission-actions.md)
- [ADR 0115: macOS HAL ドライバの共有メモリ経路修正と coreaudiod 再起動時の OS 既定入出力保持](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md)
- [ADR 0117: macOS POSIX 共有メモリの umask 権限修正と旧セグメント再作成](0117-macos-shm-umask-permissions-and-recreate.md)
- [ADR 0147: macOS 共有メモリの既定経路を POSIX `/voxid-shm-v1` に統一](0147-unify-macos-shm-default-path-to-posix.md)
- [ADR 0157: macOS ドライバ導入、LocalBridgeServer、および CoreAudio 境界検証のセキュリティ強化](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0166: バイナリ IPC フレーミングと差分ライブコミットの導入](0166-binary-ipc-and-live-diff-commit.md)
- [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)
- [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs)
- [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
