# ADR 0226: voxid-gui は常に常駐デーモンへ接続する（EmbeddedInGui の廃止）

Status: superseded-pending {"changes":[{"part":"実装すること / 3. 起動に失敗したときに GUI が見せるもの","by":["docs/adr/0253-attach-automatically-when-late-daemon-answers.md"],"kind":"supplement","note":"失敗の後も自動の接続を試し、応答があればつなぐ。"},{"part":"GUI がつなぐ相手","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 で、デーモンにプレーヤーが加わる。"}],"depends":["docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0192-degraded-status-diagnosis-and-recovery-ui.md","docs/adr/0218-bootstrap-default-config-on-clean-install.md","docs/adr/0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md","docs/adr/0225-module-responsibilities-and-layering.md"]}

## 文脈

本 ADR は、[root ADR 0225](0225-module-responsibilities-and-layering.md) の「指示者が決める点」の 1（監査 `F01` の残りの統合の形）を決着させる。
`F01` は、エンジンホスト（デーモン本体）の `IpcRequest` の処理を CLI と GUI が二重に持つという指摘である（`docs/research/2026-12-21-module-responsibility-audit.md`、コミット `5b07fb0` の 69 行目と 93 行目）。
[root ADR 0225](0225-module-responsibilities-and-layering.md) は CLI 側の処理を `voxid::host` へ移したが、GUI の `EmbeddedInGui` の IPC の処理（`crates/voxid-gui/src/bridge/ipc.rs` の `handle_embedded_ipc`）を `host` と統合することは「実装しないこと」に残した。
指示者は、二つの案のうち「`EmbeddedInGui` をやめ、GUI は常に常駐デーモンへ `AttachedClient` で接続する」を選び、その範囲に Windows を含めると決めた。

しかし、この決定は [root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) の 4 節の起動の手順を変える。
0162 の 4 節の手順 3 は、`--embedded` の指定と、`--allow-embedded-fallback` の下での自動起動の失敗で、`RuntimeMode::EmbeddedInGui` へフォールバックすると決めている（環境変数 `VOXID_EMBEDDED=1` は、手順 2 が `--embedded` と並べて挙げる）。
加えて、[root ADR 0218](0218-bootstrap-default-config-on-clean-install.md) の 3 節は、`config.toml` が無いときに GUI がデーモンを起動せずに `EmbeddedInGui` で起動すると決めている。
本 ADR は、この二か所を置き換え、`config.toml` が無いと `run_daemon` は失敗するという 0218 の 1 節の決まりに指定つきの例外を一つ足し（2 節）、フォールバックが無くなった後に GUI が見せるものを決める。
あわせて、`EmbeddedInGui` のときだけ出る診断の理由 `NoActiveIoDriver`（[root ADR 0192](0192-degraded-status-diagnosis-and-recovery-ui.md) の 74 行目の表）を消す（8 節）。

さらに、Windows では GUI がデーモンへ接続する経路が今は無い（「調査した事項」の 3）。
そのため、本 ADR は、Windows の IPC（名前付きパイプ）、デーモンのロック、Windows のデーモンの本体、Windows のテレメトリの共有メモリもあわせて決める。
0162 は、Windows の名前付きパイプとそのピア検証（73〜74 行目）、自動起動のプロセスの作り方（87 行目）、Windows のテレメトリの名前付きファイルマッピング（99 行目）をすでに決めている。
本 ADR はそれらを実装に移す。

## 調査した事項

以下は、ブランチ `refactor/module-responsibilities`（コミット `8d98d02`）で確かめた。

1. `EmbeddedInGui` に依存する Unix のコードは次のとおりである。
   - CLI と環境変数: `crates/voxid-gui/src/main.rs` の 14〜15 行目（ヘルプの `--embedded` と `--allow-embedded-fallback`）、74〜77 行目（引数の解析）、98〜103 行目（`--catalog` との排他）、135 行目（`std::env::var("VOXID_EMBEDDED")`）、および 714〜751 行目付近のテスト。
   - 起動の方針: `crates/voxid-gui/src/bridge/startup.rs` の 9〜18 行目の `DaemonAttachPolicy`（`AttachOrAutoStart`、`AttachOrAutoStartWithFallback`、`EmbeddedOnly`）と 22〜40 行目の `resolve_daemon_attach_policy`。
   - 埋め込みの起動: 同ファイルの 52〜71 行目の `PreparedUnixEmbeddedBridge`、602 行目からの `prepare_embedded_inner`（612〜615 行目で `RuntimeLock::acquire`、`IpcServer::bind`、`AudioEngineRuntime::new_in_process(.., RuntimeMode::EmbeddedInGui)`）、745 行目からの `finish_embedded_inner`。
   - 埋め込みへ落ちる分岐は三つある。576〜599 行目の `prepare_inner`（`startup`、`startup_for_test`、325〜331 行目の Unix の `prepare_reinit` が使う）は、接続できなければ自動起動をせずに埋め込みで起動する。382〜386 行目は、`config.toml` が無いときに埋め込みで起動する（[root ADR 0218](0218-bootstrap-default-config-on-clean-install.md)）。420〜428 行目は、`AttachOrAutoStartWithFallback` のときに自動起動の失敗で埋め込みへ落ちる。
   - IPC の処理: `crates/voxid-gui/src/bridge/ipc.rs` の 506〜519 行目の `poll_ipc`（`ipc_server` と `local_bridge` を `handle_embedded_ipc` で処理する。同じ関数は 507〜508 行目と 517 行目で `poll_monitor_device_switch`、`poll_io_stall_recovery`、`poll_obs_events` も呼ぶ）、540〜945 行目の `handle_embedded_ipc`、949〜951 行目の `handle_ipc_request_for_test`。`rg -n '^\s*(\|\s*)?IpcRequest::\w+' crates/voxid-gui/src --glob '!**/tests.rs' --glob '!**/tests/**'` は 47 行を返し、すべて `bridge/ipc.rs` の `handle_embedded_ipc` の中にある。
   - `poll_ipc` は `app/lifecycle.rs:66` の `pump_engine_io` から呼ばれる。[root ADR 0225](0225-module-responsibilities-and-layering.md) の 4 節はこの関数を IO のポンプの入口とし、同じ ADR の `I9` は `.poll_ipc(` の呼び出しが `app/lifecycle.rs` の 1 行であることを期待する。
   - モードの分岐: `bridge/audio_io.rs` の 304、319、385 行目、`bridge/mod.rs` の 669 行目、`bridge/platform/unix.rs` の 72 行目、`degraded.rs` の 606 行目（`NoActiveIoDriver`）、`app/mod.rs` の 2069〜2089 行目（`disconnected_runtime_mode`）、`app/tray_controller.rs` の 167 行目（OS のミュートを戻すか）と 263 行目（`bridge` が無いときの既定のモード）、`tray.rs` の 679 行目（トレイのプレビューの入力）。
   - テスト: `rg -l 'startup_for_test' crates/voxid-gui/tests` は 37 ファイルを返し、`rg -n` では 66 か所である。`crates/voxid-gui/tests` で `handle_ipc_request_for_test` を使うファイルは 5 つ、`DaemonAttachPolicy` を使うファイルは 6 つある（`rg -l`）。`src/bridge/tests.rs` は `handle_embedded_ipc` を直接呼び、`tests/adr0088_waveform_continuity.rs:131` は関数名 `"handle_embedded_ipc"` を文字列で調べる。
2. 列挙子 `RuntimeMode::EmbeddedInGui` の使われかたは次のとおりである。
   - 定義は `crates/voxid/src/engine/mod.rs:705` にある。`rg -n 'EmbeddedInGui' crates` は 55 ファイルで 132 行を返す。内訳は、`crates/voxid` が定義の 1 行とテストの 21 ファイルの 41 行、`crates/voxid-gui` が 33 ファイルの 90 行で、`crates/voxid-cli` と `crates/voxid-pipewire` は 0 行である。
   - `crates/voxid/tests` の 21 ファイルは、`AudioEngineRuntime::new_in_process(.., RuntimeMode::EmbeddedInGui)` をエンジンの単体の確かめに使う（例: `crates/voxid/tests/adr0210_incremental_file_source_load.rs:217`）。
   - `AudioEngineRuntime` はモードで振る舞いを分けない。`crates/voxid/src/engine/runtime.rs` でモードに触れるのは、欄（252 行目）、`new_in_process` の引数（299、331 行目）、取り出し `mode()`（376〜377 行目）だけである。デーモンは `RuntimeMode::HeadlessDaemon` を使う（`crates/voxid/src/host/mod.rs:161`、`565`）。
3. Windows の今の状態は次のとおりである。
   - GUI: `crates/voxid-gui/src/bridge/startup.rs` の 862〜866 行目の `startup` と 868〜931 行目の `prepare_reinit` は、接続を試さずに `RuntimeMode::EmbeddedInGui` のランタイムを作り（884 行目）、`WindowsVirtualAudioBackend` と `PlatformAudioIoDriver` を GUI のプロセスで動かす（73〜83 行目の `PreparedWindowsBridge` の `windows_io_driver` と `windows_shm_arena`）。`app/mod.rs` の 1154〜1157 行目は、Windows では実行時ディレクトリに空のパスを渡す。`bridge/platform/windows.rs:118` は `EmbeddedInGui` の終了の手順を持つ。
   - IPC: `crates/voxid/src/engine/mod.rs:10-11` の `pub mod ipc` と 92〜95 行目の再公開は `#[cfg(all(unix, feature = "ipc"))]` の下にある。一方、フレームの形と `IpcRequest`、`IpcResponse` は OS に依らない（`ipc_wire` は 12〜13 行目で `#[cfg(feature = "ipc")]`、`IpcRequest` は `mod.rs:417`、`IpcResponse` は `mod.rs:668`）。`engine/ipc.rs` の OS に依る部分は、`std::os::unix::net` の `UnixListener` と `UnixStream`（9 行目）、`libc::pipe2` の `WakeupPipe`（71〜158 行目）、`SO_PEERCRED` と `getpeereid` の `read_peer_credentials`（216〜306 行目）、`libc::poll` の `wait_for_readiness`（418〜495 行目）、`connect_unix_stream`（959 行目）である。
   - ロック: `crates/voxid/src/engine/mod.rs:16-17` の `pub mod lock` は `#[cfg(all(unix, feature = "fs"))]` の下にある。`lock.rs` の排他は std の `File::try_lock`（73、99 行目）で取り、Unix に依るのは `0o600` の権限（`PermissionsExt`）、`current_euid`（16 行目）、`$TMPDIR/voxid-<euid>` の既定の実行時ディレクトリ（34〜50 行目）である。std の `File::try_lock` の Windows での振る舞いは未確認である。
   - デーモン: `crates/voxid/src/host/mod.rs:559-616` の Windows 版 `run_headless_daemon` は、`WindowsVirtualAudioBackend` を付けたランタイムを作り、停止のフラグを 10 ms ごとに見るだけである。`engine.lock`、IPC のサーバー、`PlatformAudioIoDriver`、ローカルブリッジ、OBS WebSocket、テレメトリの共有メモリ、`config.toml` のホットリロードを持たない。これらを持つ Unix 版（76 行目から）と、それが使う `host/dispatch.rs` と `host/io_health.rs` は `#[cfg(all(unix, not(target_arch = "wasm32")))]` の下にある（`host/mod.rs:13-16`）。`host/dispatch.rs` と `host/io_health.rs` で `rg -n 'unix|libc|RawFd|std::os'` が返すのは `cfg` の行だけである。
   - 自動起動: `voxid-cli` の `crates/voxid-cli/src/daemon_cmd.rs:1059-1065` は、Windows で `DETACHED_PROCESS | CREATE_NO_WINDOW` を付けてデーモンを起動する。GUI の `spawn_default_detached_daemon`（`startup.rs:185-222`）と `voxid_cli_candidates`（`bridge/ipc.rs:53-54`）は Unix だけにある。`voxid-cli` の `run_daemon`（`crates/voxid-cli/src/engine_cmd.rs:80-101`）は Windows でも `voxid::host::run_headless_daemon` を呼ぶ。
   - テレメトリ: 0162 の 5 節（99 行目）の Windows の名前付きファイルマッピングは実装されていない。`crates/voxid/src/engine/telemetry_shm.rs` の `TelemetryShmWriter` と `TelemetryShmReader` は 281 行目からの `mod unix`（POSIX の `shm_open`）にだけあり、`engine/mod.rs:135-136` の再公開も Unix だけである。
   - Win32 の土台: `crates/voxid/src/backend/windows.rs` は、`kernel32` と `advapi32` の関数を手書きの `extern "system"` で宣言し（273 行目と 299 行目から）、現在のプロセスのユーザー SID を得る `current_process_user_sid`（351 行目）、`SYSTEM`（`SY`）と利用者の SID に全権を許す DACL の SDDL `D:P(A;;GA;;;SY)(A;;GA;;;<SID>)` を作る `build_user_system_sddl`（222 行目）、SDDL からセキュリティ記述子を作る `security_descriptor_from_sddl`（411 行目）を持つ。
   - 依存: `cargo tree --offline -i windows-sys@0.61.2 --target x86_64-pc-windows-msvc -e normal` は、`windows-sys` を使うのが `ctrlc`（`voxid-cli`）と `notify`（`voxid-gui`）だけであることを示す。`-p voxid` を付けると、`voxid` の依存の木に `windows-sys` は無い。`cargo tree --offline -i tokio --target all -e all` は、`tokio` が `wasm-bindgen-futures` からだけ入ることを示し、`interprocess` は `Cargo.lock` に無い。そのため、名前付きパイプを扱うクレートは、今の Windows の依存の木には無い。
   - CI: `.github/workflows/ci.yml` の PR ごとのジョブのうち Windows のものは二つである。`windows-test`（219〜235 行目）は `cargo check -p voxid -p voxid-cli` と `cargo test -p voxid -p voxid-cli` を、`windows-gui-test`（237〜253 行目）は `cargo check -p voxid-gui --features system-tray` と `cargo test -p voxid-gui --test adr0191_windows_terminal_free` を動かす。どちらも `timeout-minutes: 5` である。`voxid-gui` のテストを全て動かす `test-gui`（128〜160 行目）は `ubuntu-latest` だけで動き、PR ごとの macOS のジョブは無い。`.github/workflows/release-and-nightly.yml` の 155 行目は、Windows と macOS を含む行列で `cargo test --workspace` を毎晩動かす。
4. 自動起動の失敗と `protocol_mismatch` での今の振る舞いは次のとおりである。
   - `startup.rs` の 116〜124 行目は、`Hello` の版が合わないときに `EngineError::ProtocolMismatch` を返す。418〜419 行目は、`ProtocolMismatch` と `AlreadyRunning` をフォールバックの方針でも埋め込みへ落とさずに返す。
   - `app/mod.rs` の 1346〜1357 行目は、起動の失敗で `bridge` を `None`、`last_error` を失敗の文にする。`disconnected_daemon_lifecycle` は 1525 行目の初期値 `DaemonLifecycleState::Disconnected` のままである。
   - `degraded.rs` の 415〜429 行目は、`AttachedClient` で `Disconnected` のときに理由 `DaemonDisconnected`（見出し "Audio service disconnected"）を出す。432〜462 行目は、`DaemonLifecycleState::Error` の文が版の不一致を示すときに理由 `ProtocolMismatch`（見出し "Audio component needs an update"）を出す。そのため、起動の時点の `protocol_mismatch` は、今は "Audio service disconnected" として表示される。
   - `tray.rs` の 49〜50 行目の `can_restart` は、`AttachedClient` でだけトレイの再起動を許す。`bridge` が無いときのトレイと診断の再接続は、[root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md) の `start_bridge_reinit`（`app/mod.rs` の 2094 行目から）が受け持つ。
5. デーモンは `config.toml` が無いと起動しない。`crates/voxid/src/host/mod.rs:77-78`（Unix）と 561〜562 行目（Windows）は `"config file {} does not exist"` で失敗する。GUI の設定の保存は GUI 自身が行う（`crates/voxid-gui/src/bridge/config_store.rs:114` の `vfs::save_config`）。
6. 仕様書 `docs/specifications.md` は、52、290、294、416、429、463、473、578 行目で `EmbeddedInGui` か三つの指定に触れ、342 行目で `GuiEngineBridge::handle_embedded_ipc` に触れ、504 行目で「Windows の `run_headless_daemon` は従来どおり `sleep(10 ms)` を維持する」と書く。`README.md` は触れない（`rg -n -i 'embedded' README.md` は 0 件）。

## 実装すること

### 1. 起動の手順（[root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) の 4 節の手順 3 と [root ADR 0218](0218-bootstrap-default-config-on-clean-install.md) の 3 節を置き換える）

`voxid-gui` は、どの OS でも、起動と再初期化（[root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md) の `start_bridge_reinit`）で次の手順だけを踏む。
以下の「エンジンの端点」は、Unix では `engine.sock`、Windows では 4 節の名前付きパイプを指す。

1. エンジンの端点へ接続し、`Hello` の折衝を行う。成功したら `RuntimeMode::AttachedClient` で接続する（0162 の手順 1 のまま）。
2. 応答が無く、`engine.lock` が他のプロセスに握られていなければ、`voxid run --foreground` をデタッチした子プロセスとして起動し、既定 5 秒まで `Hello` を再試行する（`startup.rs` の 387〜411 行目の今の振る舞いのまま。ロックの確かめは [root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md) による）。デタッチの仕方は、Unix では今の `setsid`、Windows では `voxid-cli` の `daemon_cmd.rs:1059-1065` と同じ `DETACHED_PROCESS | CREATE_NO_WINDOW` とする（0162 の 87 行目）。`spawn_default_detached_daemon` と `voxid_cli_candidates` は、この二つの OS で使える形にする。
3. `config.toml` が無いときは、手順 2 の子プロセスに `--allow-missing-config` を渡す（2 節）。そのため、子プロセスを起動する関数の型 `DaemonSpawnerFn`（`startup.rs:6` の `fn(&Path, &Path)`）は、`config.toml` の有無を受け取る形に変える。
4. 手順 1 と 2 で接続できなければ、起動は失敗とする。GUI はどの OS でも `AudioEngineRuntime` を作らず、`engine.lock` を取らず、エンジンの端点を開かない。

GUI は、Windows でも `voxid::engine::default_runtime_dir()`（5 節）を実行時ディレクトリに使う。`app/mod.rs` の 1154〜1157 行目の空のパスはやめる。

### 2. `config.toml` が無いときのデーモン

`voxid run` と `voxid engine serve` に `--allow-missing-config` を足す。
この指定があり、`config.toml` が無いとき、デーモンはメモリ上の `VoxidConfig::default().normalized()` で起動し、ファイルを作らない。
そのため、[root ADR 0218](0218-bootstrap-default-config-on-clean-install.md) の 1 節の、どの起動経路でも `config.toml` を自動で作らないという決まりはそのまま保たれる。
指定が無いときは、今のとおり `"config file ... does not exist"` で失敗する（0218 の 1 節の、`run_daemon` は `config.toml` が無いと失敗するという決まりの例外は、この指定があるときだけである）。
サービスの定義（`LaunchAgent`、`systemd --user`、Windows のタスク）はこの指定を渡さない。
そのため、0218 の 2 節の再起動の繰り返しの防止はそのまま保たれる。
ファイルが後で作られたとき（GUI の明示の保存、0218 の 1 節）は、デーモンはホットリロードの経路（`crates/voxid/src/host/mod.rs:439-444` の更新時刻の比較）でそれを読む。
Windows のデーモンもこの経路を持つ（6 節）。

### 3. 起動に失敗したときに GUI が見せるもの

起動に失敗した GUI は、`bridge` を `None` とし、`disconnected_runtime_mode()` は `wasm32` のほかのどの OS でも `AttachedClient` を返す（`wasm32` は今のとおり `WasmInProcess`）。
失敗の種類ごとの状態と表示は次のとおりとする。

| 失敗 | `disconnected_daemon_lifecycle` | 診断の理由（`degraded.rs`） | 復旧の操作 |
| --- | --- | --- | --- |
| 自動起動の失敗、待ちの時間切れ（`NotRunning`） | `Disconnected` | `DaemonDisconnected` | "Reconnect Audio Service"、トレイの "Restart Daemon"（[root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md)） |
| ロックは握られているが応答が無い（`AlreadyRunning`） | `Disconnected` | `DaemonDisconnected` | 同上 |
| 版の不一致（`ProtocolMismatch`） | `Error { message }`（`message` は失敗の文） | `ProtocolMismatch` | "Retry"（説明文は "Press Retry or update the audio driver."、`degraded.rs:456`、[root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md)） |

版の不一致を `Error` にするのは、今は起動の時点の `protocol_mismatch` が "Audio service disconnected" として表示され、利用者に更新が要ることが伝わらないためである（「調査した事項」の 4）。
`last_error` には、今のとおり失敗の文を入れる。

### 4. IPC のトランスポートを OS 共通にする

IPC の層は、OS に依らない部分と、接続を運ぶトランスポートに分ける。
`engine/ipc.rs` のうち、フレームの読み書き、`ServerState` と要求の振り分け、`IpcServer` の公開の関数（`bind`、`poll`、`wait_for_readiness`、`accept_count` など）、`PersistentIpcClient`、`IpcClient`、`send_ipc_request` は OS 共通の部分に置く。
トランスポートは、`engine/ipc/transport/unix.rs` と `engine/ipc/transport/windows.rs` の二つとし、同じ名前の型と関数（端点 `IpcEndpoint`、待ち受け、接続、ピアの本人の確かめ、待ちを起こす `WakeupPipe`）を持つ。
`engine/mod.rs` の `ipc` の `cfg` は `#[cfg(all(any(unix, windows), feature = "ipc"))]` に広げる。
公開の型の名前は変えない。
呼び出し側（`host/mod.rs:104-105`、GUI の `bridge/startup.rs`、`voxid-cli` の `engine_cmd.rs`、`main.rs`、`perf_cmd.rs`）の変更は、`IpcServer::bind` と接続の関数へ渡す端点を `socket_file_path` の `&Path` から 5 節の `engine_endpoint` の `IpcEndpoint` へ替えることに限る。
`host/dispatch.rs` は変わらない。
`read_peer_credentials(&UnixStream)` は Unix のトランスポートに残し、Unix だけで公開する。

Windows のトランスポートは、新しい依存を足さずに、`backend/windows.rs` と同じく Win32 の関数を手書きの `extern "system"` で宣言して作る。
名前付きパイプを扱うクレートは今の依存の木に無く（「調査した事項」の 3）、`voxid` はすでに同じやり方で名前付き共有メモリを扱っているためである。
SID の取得とセキュリティ記述子の作成（`backend/windows.rs` の 351、411 行目）は、`backend` と `engine` の両方から使える Windows だけのモジュールへ移す。
同じモジュールに、利用者の SID だけに全権を許す SDDL `D:P(A;;GA;;;<SID>)` を作る関数を足す。
`SYSTEM` にも許す今の `build_user_system_sddl`（222 行目）は、ドライバーと共有する `backend` の共有メモリに残し、パイプとテレメトリには使わない。

Windows の名前付きパイプは次のとおりとする。

- 名前は `\\.\pipe\voxid-engine-<SID>-<h>` とする。`<SID>` は現在のユーザーの SID の文字列、`<h>` は実行時ディレクトリの絶対パスの SHA-256（`crate::engine::sha256`）の 16 進の先頭 16 文字である。実行時ディレクトリを名前に入れるのは、テストが一時ディレクトリごとに別のデーモンを立てられるようにするためである。
- サーバーは、現在のユーザーの SID だけに許す DACL（`D:P(A;;GA;;;<SID>)`）を付け、最初のインスタンスを `FILE_FLAG_FIRST_PIPE_INSTANCE` で作り、`PIPE_REJECT_REMOTE_CLIENTS` を付ける。
- 接続を受けるたびに、`GetNamedPipeClientProcessId` で相手のプロセスを開き、そのトークンのユーザー SID をデーモン自身の SID と比べ、一致しなければ即座に切断する（0162 の 73〜74 行目）。
- 待ち受けは、接続を待つスレッドと接続ごとの読み取りのスレッドが、読んだフレームを `std::sync::mpsc` のチャネルへ送る形とする。`wait_for_readiness` はそのチャネルの `recv_timeout` で待ち、`WakeupPipe` は同じチャネルの送り手とする。要求の処理と応答の書き込みは、今の Unix と同じく `poll` を呼んだスレッドで行う。

### 5. デーモンのロックと実行時ディレクトリ

`engine/lock.rs` の `cfg` は `#[cfg(all(any(unix, windows), feature = "fs"))]` に広げ、`engine.lock` を Windows でも同じ `RuntimeLock::acquire` と `is_runtime_lock_held` で扱う。
排他は今の std の `File::try_lock` のままとし、`0o600` の権限と `current_euid` は Unix だけに残す。
`default_runtime_dir()` は、Windows では `VOXID_RUNTIME_DIR`、なければ `%LOCALAPPDATA%\voxid\run` を返す。
エンジンの端点は `engine_endpoint(runtime_dir) -> IpcEndpoint` で求め、Unix では今の `socket_file_path` と同じ `engine.sock`、Windows では 4 節のパイプの名前を返す。

### 6. デーモンの本体を OS 共通にする

`crates/voxid/src/host/mod.rs` の `run_headless_daemon` は、Unix 版と Windows 版の二つをやめ、OS 共通の一つにする。
OS で分けるのは、仮想のバックエンドの開きかた（macOS の共有メモリ、Linux の `HeadlessDaemonHooks::open_virtual_backend`、Windows の `WindowsVirtualAudioBackend::open_default`）と、ドライバーの事前の確かめの入力だけとする。
`host/dispatch.rs` と `host/io_health.rs` の `cfg` は `not(target_arch = "wasm32")` に広げる。
これで、Windows のデーモンも `engine.lock`、4 節の IPC のサーバー、`PlatformAudioIoDriver`、ローカルブリッジ、OBS WebSocket、7 節のテレメトリ、`config.toml` のホットリロード、I/O の停止回復を持つ。

### 7. Windows のテレメトリの共有メモリ

`engine/telemetry_shm.rs` に `mod windows` を足し、`TelemetryShmWriter` と `TelemetryShmReader` を Windows でも提供する（0162 の 99 行目）。
書き手は `CreateFileMappingW` で `Local\voxid-telemetry-<SID>-v1` を作り、現在のユーザーの SID だけに許す DACL（`D:P(A;;GA;;;<SID>)`）を付ける。
読み手は `OpenFileMappingW` で読み取りだけを開く。
配置（ヘッダ、スロット、seqlock）は今の Unix と同じとし、`VOXID_TELEMETRY_SHM_NAME` による名前の上書きも同じく受ける。
共有メモリを開けないときは、今の Unix と同じく `IpcRequest::PollTelemetry` へ切り替える。

### 8. GUI から消すもの

- `voxid-gui` の `--embedded`、`--allow-embedded-fallback`、`VOXID_EMBEDDED` の解析とヘルプの行。
- `DaemonAttachPolicy` と `resolve_daemon_attach_policy`。起動は 1 節の一通りだけになる。この型を引数に取る `startup_with_policy`、`startup_with_policy_and_spawner`、`startup_with_policy_and_spawner_isolated_for_test`、`prepare_reinit_with_policy_and_spawner`、`VoxidApp::new_with_config_and_policy` は、その引数を外す。
- Unix の `prepare_inner`、`startup_inner`、`PreparedUnixEmbeddedBridge`、`PreparedBridgeReinit::Embedded`、`prepare_embedded_inner`、`finish_embedded_inner`。
- Windows の `startup` と `prepare_reinit` の埋め込みの本体、`PreparedWindowsBridge`、`PreparedBridgeReinit::Windows`、`finish_windows_startup`、`GuiEngineBridge` の `windows_io_driver` と `windows_shm_arena` の欄。Windows の `startup` と `prepare_reinit` は、Unix と同じ 1 節の手順を踏む。
- `handle_embedded_ipc`、`ipc_engine_result`、`ipc_not_found`、`handle_ipc_request_for_test`、および `GuiEngineBridge` の `ipc_server`、`local_bridge`、`_lock` の欄。
- `poll_ipc` のうち、`ipc_server` と `local_bridge` を処理する部分。`poll_ipc` が呼ぶ `poll_monitor_device_switch`、`poll_io_stall_recovery`、`poll_obs_events` と、`pump_engine_io` からの呼び出しは残す。そのため、[root ADR 0225](0225-module-responsibilities-and-layering.md) の 4 節の入口と `I9` は変わらない。
- `bridge/audio_io.rs`、`bridge/mod.rs`、`bridge/platform/unix.rs`、`bridge/platform/windows.rs` の `EmbeddedInGui` の分岐、`degraded.rs` の `NoActiveIoDriver`（`EmbeddedInGui` のときだけ出る理由。[root ADR 0192](0192-degraded-status-diagnosis-and-recovery-ui.md) の 74 行目の表の行と 223 行目の列挙子を、本 ADR が置き換える）、`app/tray_controller.rs` の 167 行目の `EmbeddedInGui` の条件。263 行目の `bridge` が無いときの既定は `disconnected_runtime_mode()` を使う。

これで、どの OS でも `IpcRequest` を処理するのは `voxid::host` だけになる。
`DaemonLifecycleState::Embedded` は、`wasm32` の `WasmInProcess` が使う（`startup.rs:1035`）ので残す。

### 9. 列挙子 `RuntimeMode::EmbeddedInGui` を消す

`crates/voxid/src/engine/mod.rs:705` の `RuntimeMode::EmbeddedInGui` は消す。
GUI が作らなくなった後に残すと、どの本体のコードも作らない列挙子が残り、`match` の腕だけが増えるためである。
`crates/voxid/tests` の 21 ファイルの 41 か所は、`RuntimeMode::HeadlessDaemon` に置き換える。`AudioEngineRuntime` はモードで振る舞いを分けないので（「調査した事項」の 2）、置き換えはテストの確かめる内容を変えない。
`crates/voxid-gui` のテストの `EmbeddedInGui` は、11 節の移し替えで `AttachedClient` を使う形に直す。`tray.rs:679` のプレビューの入力は `AttachedClient` にする。

### 10. 消した指定の扱い

`--embedded` か `--allow-embedded-fallback` を渡されたとき、`voxid-gui` は標準エラー出力へ `error: --embedded was removed (root ADR 0226); voxid-gui always connects to the voxid daemon` の形の文（指定の名前は渡されたもの）を出し、終了コード 1 で終わる。
黙って無視すると、利用者は埋め込みで動いていると思い込むためである。
環境変数 `VOXID_EMBEDDED` が設定されているときは、標準エラー出力へ `warning: VOXID_EMBEDDED is ignored (root ADR 0226)` を一度出し、起動を続ける。

### 11. テストの移し替え

`startup_for_test` と `EmbeddedOnly` を使う GUI のテストは、テストのためのデーモンへ接続する形に移す。デーモンは、テストのプロセスの中のスレッドで `voxid::host::run_headless_daemon` を、実行時ディレクトリと停止のフラグを引数で渡す入口から立てる（指示者が決めた）。この形は速く、`voxid-gui` の今の依存（`voxid`）だけで済む。一方、GUI とデーモンが同じプロセスにいるので、プロセスをまたぐ振る舞い（ピアの確かめ、子プロセスの起動）はこのテストでは確かめない。ピアの確かめは `crates/voxid` のトランスポートのテスト（`I11`）で、子プロセスへ渡す引数は `I7` のテストで、子プロセスの起動そのものは `A7` と `A8` で確かめる。`voxid` の実行ファイルを子プロセスで立てる形と、GUI のテストではデーモンを立てずモックへ移す形は採らない。前者は `voxid-gui` のテストから `voxid-cli` の実行ファイルを見つける仕組みが要って遅く、後者はエンジンの結果を画面で確かめるテストの書き直しが最も多い。
そのために、`voxid::host::run_headless_daemon` に、実行時ディレクトリを環境変数 `VOXID_RUNTIME_DIR` を経ずに渡す入口を足す（今は `host/mod.rs:102` が `default_runtime_dir()` を読み、並行のテストでディレクトリを分けられない）。
`startup_for_test` は、その入口で一時ディレクトリにデーモンを立て、`AttachedClient` で接続する補助に変える。Windows でも 4 節のパイプの名前が実行時ディレクトリごとに分かれるので、同じ補助を使う。
`handle_ipc_request_for_test` を使う 5 ファイルと、`handle_embedded_ipc` を直接呼ぶ `src/bridge/tests.rs` は、デーモンへの `PersistentIpcClient` の要求に移すか、`voxid::host` の側のテストへ移す。
`DaemonAttachPolicy` を使う 6 ファイルは、8 節で引数を外した関数を使う形に直す。
`NoActiveIoDriver` を確かめる `tests/adr0192_degraded_diagnosis_ui.rs` の 449〜474 行目は、8 節で理由を消すのにあわせて消す。
`tests/adr0088_waveform_continuity.rs:131` の関数名の検査は、`handle_embedded_ipc` を名指ししない形に直す（`I3` は `crates/voxid-gui` のテストも対象とする）。

### 12. Windows の CI

`.github/workflows/ci.yml` の `windows-gui-test` に、本 ADR の GUI のテスト（`cargo test -p voxid-gui --test adr0226_gui_always_attach`）を足す。
4〜7 節の名前付きパイプ、ロック、デーモンの本体、テレメトリのテストは `crates/voxid` に置くので、今の `windows-test` の `cargo test -p voxid -p voxid-cli` が PR ごとに動かす。
`voxid-gui` の他のテストの Windows での実行は、今のとおり毎晩の `release-and-nightly.yml` の `cargo test --workspace` に任せる。

### 13. 文書

仕様書の次の箇所を同じ変更で直す。
`README.md` は変えない。

- 52 行目: `coreaudio_restart_generation` を共有する相手から `voxid-gui` の `EmbeddedInGui` を除き、`voxid::host` が Windows でも動くことを書く。
- 290 行目: `config.toml` が無いときの埋め込みの起動を、2 節の `--allow-missing-config` での自動起動に直す。
- 294 行目と 473 行目: `EmbeddedInGui` の終了の手順を消す。
- 342 行目: `GuiEngineBridge::handle_embedded_ipc` によるライブパラメータの処理の記述を、`voxid::host` の IPC の処理（`crates/voxid/src/host/dispatch.rs` の 111、245、324 行目）に直す。
- 416 行目: `EmbeddedInGui` を除く。
- 429 行目: `DaemonAttachPolicy` と三つの指定の記述を、1 節の手順と 10 節の扱いに直し、Windows の名前付きパイプとテレメトリの名前を足す。
- 463 行目: `protocol_mismatch` での `EmbeddedInGui` へのフォールバックを消し、起動の時点の表示（3 節）を足す。
- 502 行目と 504 行目: Unix だけとしている `IpcServer::wait_for_readiness` による待ちを OS 共通（Windows はチャネルの `recv_timeout`、4 節）とし、Windows の `run_headless_daemon` の `sleep(10 ms)` の記述を消す。
- 578 行目: `--catalog` と排他の指定から `--embedded` と `--allow-embedded-fallback` を除く。

## 実装しないこと

- `wasm32` の `WasmInProcess` の変更。
- デーモンが `config.toml` を書くようにすること。保存は今のとおり GUI が行う。
- GUI の自動起動で OS のサービス（`LaunchAgent`、`systemd --user`、Windows のタスク）を先に起動すること。0162 の 4 節の手順 2 はこれを挙げるが、今の GUI は子プロセスの起動だけを行い、本 ADR もそれを変えない。
- `voxid-gui` の全てのテストを PR ごとに Windows で動かすこと（12 節）。

## 不変条件

- `I1`: `voxid-gui` のテストでないソースに、`IpcRequest` の腕は無い（`rg -n '^\s*(\|\s*)?IpcRequest::\w+' crates/voxid-gui/src --glob '!**/tests.rs' --glob '!**/tests/**'` が 0 件。今は `bridge/ipc.rs` の `handle_embedded_ipc` の中に 47 件で、外には無い）。この検索は、行頭に置いた `IpcRequest` の値の組み立ても拾うが、今はそのような行は無い。
- `I2`: `voxid-gui` のテストでないソースは、`engine.lock` を取らず、エンジンの端点を開かず、`AudioEngineRuntime` を `wasm32` のほかで作らない（`rg -n 'RuntimeLock::acquire|IpcServer::bind|new_in_process' crates/voxid-gui/src --glob '!**/tests.rs' --glob '!**/tests/**'` が `RuntimeMode::WasmInProcess` の 1 件だけを返す。今は `bridge/startup.rs` の 612、613、615、884、1020 行目の 5 件）。
- `I3`: `rg -n 'handle_embedded_ipc|prepare_embedded_inner|PreparedUnixEmbeddedBridge|PreparedWindowsBridge|DaemonAttachPolicy|allow_embedded_fallback|windows_io_driver|windows_shm_arena' crates/voxid-gui` は 0 件である（今は `src` と `tests` の 14 ファイルで 109 件）。
- `I4`: `rg -n 'EmbeddedInGui' crates` は 0 件である（今は 55 ファイルで 132 件）。
- `I5`: どの OS でも、`GuiEngineBridge` の起動が成功したとき、`mode()` は `RuntimeMode::AttachedClient` である。
- `I6`: どの OS でも、接続も自動起動もできないとき、起動は `Err` を返し、`bridge` は `None` である。
- `I7`: `config.toml` が無いとき、GUI は自動起動の子プロセスへ `--allow-missing-config` を渡す。`config.toml` があるときは渡さない。
- `I8`: `--allow-missing-config` を付けた `voxid run` は、`config.toml` が無くても起動し、終わった後も `config.toml` は無い。付けないときは今のとおり失敗する。
- `I9`: 起動の時点の `ProtocolMismatch` では、`disconnected_daemon_lifecycle` は `Error` になり、診断の理由に `ProtocolMismatch` が入る。`NotRunning` と `AlreadyRunning` では `Disconnected` のままで、理由は `DaemonDisconnected` である。
- `I10`: `--embedded` か `--allow-embedded-fallback` を含む引数の解析は、`root ADR 0226` を含む `Err` を返す。`VOXID_EMBEDDED=1` だけでは解析は成功する。
- `I11`: どの OS でも、IPC のサーバーは、ピアの本人（Unix では UID、Windows では SID）がデーモン自身と異なる接続を、要求を処理する前に切断する。
- `I12`: どの OS でも、`engine.lock` を握るデーモンがいる実行時ディレクトリで二つ目の `RuntimeLock::acquire` は `EngineError::AlreadyRunning` を返す。
- `I13`: どの OS でも、実行時ディレクトリが異なる二つのデーモンのエンジンの端点は異なる。
- `I14`: どの OS でも、デーモンの `TelemetryShmWriter` が書いたバケットは、同じユーザーの `TelemetryShmReader` が同じ順で読める。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| デーモンが動いていて版が合う | `AttachedClient` で起動する | `I5` |
| デーモンが無く、`config.toml` がある | 指定なしで自動起動して `AttachedClient` | `I5`, `I7` |
| デーモンが無く、`config.toml` が無い | `--allow-missing-config` で自動起動し、ファイルは作られない | `I7`, `I8` |
| 自動起動の子が 5 秒以内に応答しない | `Err(NotRunning)`、`Disconnected` | `I6`, `I9` |
| ロックは握られているが応答が無い | `Err(AlreadyRunning)`、`Disconnected` | `I6`, `I9` |
| デーモンの版が違う | `Err(ProtocolMismatch)`、`Error`、理由 `ProtocolMismatch` | `I6`, `I9` |
| 引数 `--embedded` | 終了コード 1 | `I10` |
| 引数 `--allow-embedded-fallback` | 終了コード 1 | `I10` |
| 環境変数 `VOXID_EMBEDDED=1` だけ | 警告を出して起動を続ける | `I10` |
| 本人の確かめが別の UID か SID を返す接続 | 要求の処理の前に切断し、`accept_count` は増えない | `I11` |
| 同じ実行時ディレクトリで二つ目のロック | `AlreadyRunning` | `I12` |
| 実行時ディレクトリが異なる二つのデーモン | 端点が異なり、両方が `Hello` に応える | `I13` |
| テレメトリのバケットが 0 個、1 個、容量ちょうど、容量より 1 個多い | 読み手は 0 個、1 個、容量ぶん、新しい容量ぶんを読む | `I14` |

## 受けいれ条件

- `A1`: `I1`〜`I4` の `rg` が期待の件数を返す。
- `A2`: `.github/workflows/ci.yml` の `test-gui`（`ubuntu-latest`）で `cargo test -p voxid-gui -- --test-threads=1` が通る。`startup_for_test` を使う 37 ファイルのテストは、テストのためのデーモンへの接続で通る。
- `A3`: `.github/workflows/ci.yml` の `windows-test` で `cargo test -p voxid -p voxid-cli` が通り、その中で `I11`〜`I14` の Windows のテスト（名前付きパイプ、ロック、テレメトリ）が動く。
- `A4`: `.github/workflows/ci.yml` の `windows-gui-test` で `cargo check -p voxid-gui --features system-tray` と、12 節で足す `cargo test -p voxid-gui --test adr0226_gui_always_attach` が通る。
- `A5`: `.github/workflows/release-and-nightly.yml` の毎晩の `cargo test --workspace` が、macOS と Windows を含む全ての行列で通る。
- `A6`: 仕様書の 13 節の箇所が直っており、`rg -n -- '--embedded|allow-embedded-fallback|VOXID_EMBEDDED|EmbeddedInGui' docs/specifications.md` は、消したことを記す箇所だけを返す。
- `A7`（手で確かめる）: macOS の実機で、デーモンを止めた状態から `voxid-gui` を起動し、デーモンが自動起動して波形とメーターが出ることを確かめる。
- `A8`（手で確かめる）: Windows の実機で、デーモンを止めた状態から `voxid-gui` を起動し、コンソールのウィンドウを出さずにデーモンが自動起動し、波形とメーターが出ることを確かめる。`config.toml` を消した状態でも同じく起動し、`config.toml` が作られないことを確かめる。

## テスト設計

- `adr0226_i1_i2_i3_i4_no_embedded_runtime_in_gui`: `I1`〜`I4` の `rg` を CI の検査の段で動かすか、同じ検索をする Rust のテストにする。
- `adr0226_i5_attached_on_success`、`adr0226_i6_no_runtime_on_failure`: 失敗する生成関数と応答しないモックのデーモン（`crates/voxid-gui/tests/adr0162_attached_lifecycle.rs` の `spawn_mock_daemon` と同じ作り）で、起動の結果とモードを確かめる。`adr0226_gui_always_attach` のテストのファイルに置き、Windows でも動くようにする（12 節）。
- `adr0226_i7_allow_missing_config_passed_only_when_absent`: 生成関数に渡る引数を記録して確かめる。
- `adr0226_i8_daemon_starts_without_config_file`: 一時ディレクトリで `--allow-missing-config` 付きのデーモンを立て、`Hello` が通り、止めた後も `config.toml` が無いことを確かめる。付けない場合の失敗も確かめる。
- `adr0226_i9_startup_failure_lifecycle_and_reason`: 三つの失敗ごとに `disconnected_daemon_lifecycle` と診断の理由を確かめる。
- `adr0226_i10_removed_flags_rejected`: `parse_cli_args_from` に二つの指定と環境変数を渡して確かめる。
- `adr0226_i11_rejects_foreign_peer`: `IpcServer::poll_with_peer_reader` と同じく本人の確かめを差し替える入口で、別の UID（Unix）か SID（Windows）を返させ、切断されることと `accept_count` が増えないことを確かめる。
- `adr0226_i12_second_lock_is_already_running`、`adr0226_i13_endpoints_differ_per_runtime_dir`: 一時ディレクトリを二つ使って確かめる。
- `adr0226_i14_telemetry_shm_roundtrip`: 表のバケットの数ごとに、書き手と読み手を同じプロセスで開いて確かめる。
- `A7` と `A8` は、手で確かめる手順として PR に結果を書く。

## トレードオフ

- GUI だけでは音が出なくなる。`voxid` の実行ファイルが見つからないか、デーモンが起動できない環境では、GUI は診断の表示と再接続の操作だけを出す。Unix の今の既定（`AttachOrAutoStart`）でも自動起動の失敗では埋め込みへ落ちないので、Unix の既定の利用者への影響は `config.toml` の無い初回の起動に限られ、その初回は 2 節で扱う。Windows の利用者は、今は常に埋め込みで動いているので、全員がデーモンの経路へ移る。
- Windows のデーモンの本体（6 節）は、今は動かしていない経路（IPC、I/O の停止回復、ホットリロード）を Windows で初めて動かす。PR ごとの CI で GUI のテストを全て Windows で動かさないので、それらの不具合は毎晩の CI か `A8` で見つかる。
- 名前付きパイプを手書きの Win32 の宣言で作るので、`unsafe` のコードと、それを確かめるテストが増える。代わりに名前付きパイプを扱うクレートを足せば `unsafe` は減るが、`voxid` は今 `windows-sys` を含めて Windows の依存を持たず、その方針を変えることになる。
- GUI のテストは、エンジンを同じプロセスで直接動かせなくなり、デーモンを立てる分だけ遅く、組み立てが増える。その代わり、テストは利用者と同じ接続の経路を通る。
- `--allow-missing-config` は CLI に指定を一つ足す。代わりに GUI が `config.toml` を書けば指定は要らないが、[root ADR 0218](0218-bootstrap-default-config-on-clean-install.md) の「自動で作らない」に反する。

## 参考文献

- [root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) 3 節、4 節、5 節
- [root ADR 0192](0192-degraded-status-diagnosis-and-recovery-ui.md) の `NoActiveIoDriver`
- [root ADR 0218](0218-bootstrap-default-config-on-clean-install.md) 1 節、2 節、3 節
- [root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md)
- [root ADR 0225](0225-module-responsibilities-and-layering.md) 「指示者が決める点」の 1
- `docs/research/2026-12-21-module-responsibility-audit.md`（ブランチ `docs/module-responsibility-audit`、コミット `5b07fb0`）の `F01`
