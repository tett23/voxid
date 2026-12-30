# ADR 0191: Windows 仮想オーディオドライバおよびターミナル非表示インストーラの設計

Status: superseded-pending {"changes":[{"part":"実装すること / 3. ターミナル非表示の導入、更新、削除および voxid-gui 要件","by":["docs/adr/0202-cross-platform-installer-and-uninstaller.md"],"kind":"replace","note":"Windows driver-only uninstall uses msiexec /i <path> REMOVE=DriverFeature /passive /norestart; /x is reserved for full product uninstall (Settings -> Advanced and ARP)."},{"part":"実装すること / 2. の 5（Windows の経路の決め方）","by":["docs/adr/0288-pin-virtual-device-shared-memory-slots.md"],"kind":"supplement","note":"公開と同じ割り当てから、機器の id で引く。"}],"depends":["docs/adr/0002-virtual-audio-device-backend.md","docs/adr/0014-gui-driver-install-and-permission-actions.md","docs/adr/0027-standard-ci-duration-budget.md","docs/adr/0050-sync-virtual-device-name-to-os.md","docs/adr/0107-sync-virtual-devices-linux-and-windows-ci.md","docs/adr/0121-ci-verify-windows-linux-audio-devices.md","docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0184-windows-linux-rt-scheduling-and-ci-acceptance.md","docs/adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md"]}

## 文脈

Windows 版の `voxid` では、利用者が仮想オーディオドライバを導入、更新、または削除するとき、および実行中に仮想入出力デバイスを動的に追加、名前変更、または削除するときに、ターミナル画面（いわゆる「黒い画面」）やコマンド手入力を一切出さずに操作を完結させる必要がある。
[ADR 0014](0014-gui-driver-install-and-permission-actions.md) は macOS 向けに GUI からのワンクリック導入を定め、[ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) は GUI からのドライバアンインストール結果型（`GuiDriverUninstallOutcome`）、`SettingsTab::Driver`、`ConsentAction::UninstallDriver`、および `sudo` を含まない GUI 向け警告フォーマッタ（`format_preflight_warning_for_gui`）を定めたが、Windows 向けの仮想オーディオドライバ本体、署名済みインストーラ、およびターミナル非表示の GUI 実行要件はまだ定まっていない。

現状の Windows 実装には、[ADR 0107](0107-sync-virtual-devices-linux-and-windows-ci.md) の `WindowsVirtualAudioBackend`、[ADR 0121](0121-ci-verify-windows-linux-audio-devices.md) の WASAPI 列挙、および [ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md)（`Status: accepted-pending`）で統合済みの MMCSS（Multimedia Class Scheduler Service）リアルタイム優先度制御がある。
しかし、OS へ仮想マイクと仮想スピーカーを公開する WDK（Windows Driver Kit）カーネルドライバは未実装であり、`voxid-gui.exe` 自体のサブシステム指定も欠けているため、現状のまま Windows で起動するとコンソールウィンドウが開くうえ、仮想デバイスの導入ボタンと設定画面のドライバ管理導線も機能しない。

さらに、`WindowsVirtualAudioBackend` が用いる Win32 名前付き共有メモリ `Local\voxid-shm-v1` には、Session 0 で動作するカーネルドライバとのセッション境界およびアクセス権（SID、すなわち Security Identifier と ACL、すなわち Access Control List）の問題がある。
加えて、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) は非特権のユーザーレベル常駐を原則とし、Windows の `SYSTEM` サービスを明確に却下している。

そのため本 ADR では、非特権ユーザーのまま稼働する `voxid` と連携できる Windows 仮想オーディオドライバの方式、セッション境界を安全に越える共有メモリと IOCTL 契約、ターミナルを一切開かない導入と更新と削除の仕組み、および CI とリリース前の段階的な検証計画を定める。

## 調査した事項

`.worktrees/adr-proposals`（コミット `842e39d`）のソースコード、ADR、および CI ワークフローを調査し、以下の事実を確認した。

### 1. 既存の Windows 共有メモリバックエンド、プロトコル整合性、および音声 I/O 接続

[crates/voxid/src/backend/windows.rs](../../crates/voxid/src/backend/windows.rs) は `WindowsVirtualAudioBackend` を定義しているが、カーネルドライバとの接続経路および共有メモリベースの音声ブロック保護はまだ持たない。

- `DEFAULT_WINDOWS_SHM_NAME` は `"Local\\voxid-shm-v1"`（[windows.rs#L22](../../crates/voxid/src/backend/windows.rs#L22)）であり、`Win32ShmMapping::create_or_open` は `CreateFileMappingW` の `lpFileMappingAttributes` に `core::ptr::null()` を渡して既定のセキュリティ記述子でマッピングを作成している（[windows.rs#L78-L85](../../crates/voxid/src/backend/windows.rs#L78-L85)）。
- 共有メモリヘッダ初期化条件は `!already_exists || layout.header.magic != SHM_ARENA_MAGIC` のみであり、`layout.header.protocol_version != SHM_PROTOCOL_VERSION` を検証せず、`layout.header.protocol_version = 1` を書き込んでいる（[windows.rs#L104-L106](../../crates/voxid/src/backend/windows.rs#L104-L106)）。これは [crates/voxid/src/driver/mod.rs#L16](../../crates/voxid/src/driver/mod.rs#L16) の `SHM_PROTOCOL_VERSION: u32 = 3` と食い違っている。
- `WindowsVirtualAudioBackend::open_default()` は、`CreateFileMappingW` が成功した場合でも常に `driver_attached: false` を設定し（[windows.rs#L173](../../crates/voxid/src/backend/windows.rs#L173)）、`"Windows virtual audio driver is not installed; running in degraded in-memory mode"` の警告を必ず返す（[windows.rs#L178-L181](../../crates/voxid/src/backend/windows.rs#L178-L181)）。一方、`with_mapping_name`（[windows.rs#L200-L210](../../crates/voxid/src/backend/windows.rs#L200-L210)）はテスト用に `driver_attached: true` で開く。
- `process_audio_block`（[windows.rs#L243-L245](../../crates/voxid/src/backend/windows.rs#L243-L245)）は `self.inner.process_realtime_slice(slice)` へ無条件に委譲しており、`driver_attached` や `self.shm` の `ShmArenaHeader` および `ShmSlotRegion` の生存およびバージョン状態を検査しない。
- `add_device`、`remove_device`、`rename_device`、および `set_device_enabled`（[windows.rs#L259-L326](../../crates/voxid/src/backend/windows.rs#L259-L326)）は `MemoryAudioBackend` と [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs) の `ShmArenaLayout`（64 スロット、[shm.rs#L263-L268](../../crates/voxid/src/backend/shm.rs#L263-L268)）を更新するのみで、カーネルドライバへの `DeviceIoControl` 通知を持たない。
- [ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md)（`Status: accepted-pending`）の `WindowsAudioWorkgroup`（[crates/voxid/src/rt_workgroup.rs#L826-L934](../../crates/voxid/src/rt_workgroup.rs#L826-L934)）は既に [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) の `run_timer_loop` に組み込まれている（[io.rs#L1418-L1424](../../crates/voxid/src/io.rs#L1418-L1424)）。一方で、`ShmArena`（[shm.rs#L275-L279](../../crates/voxid/src/backend/shm.rs#L275-L279)）、`VirtualShmIo`（[io.rs#L294-L380](../../crates/voxid/src/io.rs#L294-L380)）、`PlatformAudioIoDriver::virtual_shm_arena`（[io.rs#L1086-L1087](../../crates/voxid/src/io.rs#L1086-L1087)、[L1127-L1138](../../crates/voxid/src/io.rs#L1127-L1138)）、および `run_timer_loop` と `spawn_timer_loop_recoverable` の仮想共有メモリ引数（[io.rs#L1362](../../crates/voxid/src/io.rs#L1362)、[L1384-L1401](../../crates/voxid/src/io.rs#L1384-L1401)、[L1756-L1780](../../crates/voxid/src/io.rs#L1756-L1780)）はいずれも `#[cfg(unix)]` に限定されている。

### 2. ドライバ導入抽象、GUI サブシステム、およびプレフライト UI の現状

GUI の起動経路とドライバ導入トレイトは、現状では macOS 専用の実装にとどまっている。

- [crates/voxid-gui/src/main.rs#L6](../../crates/voxid-gui/src/main.rs#L6) には `#![cfg_attr(target_family = "wasm", no_main)]` のみが指定されており、Windows 向けの `windows_subsystem = "windows"` が存在しない。このため、Explorer 等から `voxid-gui.exe` を起動すると Windows のコンソールサブシステムが起動し、黒いコンソールウィンドウが開く。なお、`--render-tray-preview` オプションは `std::fs::write` で `tray-preview-log.txt` を直接書き出し（[main.rs#L56-L101](../../crates/voxid-gui/src/main.rs#L56-L101)）、続けて標準出力へも出力している（[main.rs#L102](../../crates/voxid-gui/src/main.rs#L102)）。
- [crates/voxid-cli/src/daemon_cmd.rs#L670-L676](../../crates/voxid-cli/src/daemon_cmd.rs#L670-L676) の `spawn_detached_daemon` は既に Windows 向けに `DETACHED_PROCESS | CREATE_NO_WINDOW`（`0x0800_0000`）を設定している。対照的に、[crates/voxid-gui/src/bridge.rs#L369](../../crates/voxid-gui/src/bridge.rs#L369)（`CliDaemonRestartController`）および [bridge.rs#L912](../../crates/voxid-gui/src/bridge.rs#L912)（`spawn_default_detached_daemon`）は `CREATE_NO_WINDOW` の設定を持たない。
- [crates/voxid/src/driver/mod.rs#L360-L369](../../crates/voxid/src/driver/mod.rs#L360-L369) の `GuiDriverInstaller` トレイトには `install_driver` と `spawn_install` のみが定義されており（アンインストール拡張は [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) が `GuiDriverUninstallOutcome` で定義する）、`DriverBundleInfo` と `DriverInstallState`（[mod.rs#L97-L113](../../crates/voxid/src/driver/mod.rs#L97-L113)）は macOS の `.driver` バンドルと `Info.plist` を前提としている。
- [crates/voxid/src/driver/inspect.rs#L178-L181](../../crates/voxid/src/driver/inspect.rs#L178-L181) の `collect_status` は `Platform::Windows` に対して常に `DriverInstallState::NotApplicable` を返す。また、`OsascriptDriverInstaller::install_driver`（[inspect.rs#L547-L552](../../crates/voxid/src/driver/inspect.rs#L547-L552)）は macOS 以外で `"GUI driver installation is only supported on macOS"` を返す。
- [crates/voxid-gui/src/bridge.rs#L1295-L1342](../../crates/voxid-gui/src/bridge.rs#L1295-L1342) の Windows 版 `GuiEngineBridge::startup` は、`hal_dir` に macOS の `HAL_PLUGIN_DIR`（[bridge.rs#L1328](../../crates/voxid-gui/src/bridge.rs#L1328)）を入れ、`driver_installer` に `WasmNoopDriverInstaller`（[bridge.rs#L1331](../../crates/voxid-gui/src/bridge.rs#L1331)）を設定しており、`io_driver` や `virtual_shm_arena` の初期化を持たない（両フィールドは [bridge.rs#L565-L568](../../crates/voxid-gui/src/bridge.rs#L565-L568) で `#[cfg(all(unix, not(target_family = "wasm")))]` に限定されている）。さらに、`refresh_preflight`（[bridge.rs#L1770-L1793](../../crates/voxid-gui/src/bridge.rs#L1770-L1793)）は非 Unix 環境で常に `Compatibility::NotApplicable` と空の警告リストを返す。
- [crates/voxid/src/driver/mod.rs#L759-L776](../../crates/voxid/src/driver/mod.rs#L759-L776) の `format_preflight_warning` はプラットフォームに関係なく `Voxid.driver` と `sudo voxid driver install --bundle <PATH>` を案内しており、[crates/voxid-gui/src/app.rs#L2804](../../crates/voxid-gui/src/app.rs#L2804)（`render_preflight_banner`、[app.rs#L2700-L2810](../../crates/voxid-gui/src/app.rs#L2700-L2810)）がそのまま表示する。また、[app.rs#L1304-L1309](../../crates/voxid-gui/src/app.rs#L1304-L1309) の `SettingsTab` と [crates/voxid/src/ui_state/loading.rs#L21-L27](../../crates/voxid/src/ui_state/loading.rs#L21-L27) の `ConsentAction` に対するドライバ管理統合は [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) が導入するため、Windows も同一画面と確認機構を共有できる状態にある。

### 3. CI ワークフローとリリース検証の現状

[.github/workflows/ci.yml](../../.github/workflows/ci.yml) と [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml) を確認した。

- `ci.yml` の `windows-test` ジョブ（[ci.yml#L204-L222](../../.github/workflows/ci.yml#L204-L222)）は `windows-latest` 上で `cargo check -p voxid -p voxid-cli`、`cargo check -p voxid-gui --features system-tray`、および `cargo test -p voxid -p voxid-cli` を実行する。`voxid-gui` のテストは `windows-test` に含まれておらず、`crates/voxid-gui/tests/` 配下には [adr0009_gui_bridge.rs](../../crates/voxid-gui/tests/adr0009_gui_bridge.rs) のように Unix 専用 IPC や `local_bridge_addr` を前提とする結合テストも存在する。`windows-test` は `docs_only == 'true'` の場合にスキップされる。
- `release-and-nightly.yml`（[release-and-nightly.yml#L29-L30](../../.github/workflows/release-and-nightly.yml#L29-L30)、[L65-L88](../../.github/workflows/release-and-nightly.yml#L65-L88)）は `x86_64-pc-windows-msvc` でリリースビルド、`voxid-gui --features native-window,system-tray` ビルド、`--render-tray-preview`、および `cargo test --workspace` を実行するが、MSI パッケージ生成やドライバ署名ゲートはまだ存在しない。

### 4. Windows カーネル空間、共有メモリ名前空間、および署名要件（技術調査）

Microsoft 公式ドキュメントの仕様として、以下の点を確認した。

- Windows オブジェクトマネージャでは、`Local\` プレフィックス付きの共有メモリは呼び出し元セッションの `\Sessions\<SessionId>\BaseNamedObjects\` に配置される一方、カーネルモードや Session 0 サービスが名前で参照する `\BaseNamedObjects\` は `Global\` 空間に対応する `[1]`。また、標準の非昇格ユーザーは既定で `SeCreateGlobalPrivilege` を持たないため、非昇格プロセスから新規に `Global\` オブジェクトを作成しようとすると `ERROR_ACCESS_DENIED`（5）で失敗する `[1]`。
- 一方、非昇格ユーザーが作成した `Local\` セクションのハンドルを `DeviceIoControl` 経由でカーネルドライバへ渡し、呼び出し元スレッドおよびプロセスコンテキストが保証される `EvtIoInCallerContext`（`WdfDeviceInitSetIoInCallerContextCallback`）内で `ObReferenceObjectByHandle(..., SECTION_MAP_READ | SECTION_MAP_WRITE, *MmSectionObjectType, UserMode, ...)` により参照を取得し、MDL（Memory Descriptor List、メモリ記述子リスト）のロック（`IoAllocateMdl`、`MmProbeAndLockPages`、および `MmGetSystemAddressForMdlSafe`）と `EX_RUNDOWN_REF` ランダウン保護を組み合わせてシステム空間へマップすれば、非特権ユーザーのままセッション境界と IRQL 制約を安全に越えられる `[2]`。
- Windows 10 および Windows 11（Secure Boot 有効環境）でカーネルモードドライバ（`.sys`）をテスト署名モード（`bcdedit /set testsigning on`）なしで読み込むには、EV（Extended Validation、拡張検証）コード署名証明書を用いた Microsoft Partner Center での Attestation Signing（または HLK、すなわち Windows Hardware Lab Kit テストを伴う WHQL、すなわち Windows Hardware Quality Labs 署名）が必須である `[3]`。
- Microsoft WDK の `sysvad` サンプルおよび PortCls（Port Class ドライバ `portcls.sys`）と `WaveRT`（Wave Real-Time オーディオストリームアーキテクチャ、`IPortWaveRT` と `IMiniportWaveRTStream`）は、Windows の仮想音声ドライバの標準モデルであり、Kernel Streaming フィルタおよび `WaveRT` 循環バッファを通じて WASAPI や OBS Studio へ仮想入出力エンドポイントを提供する `[4]`。

なお、GitHub Actions の `windows-latest` ランナー上で WDK または EWDK（Enterprise Windows Driver Kit）および WiX Toolset を組み込んだビルドが CI 予算（[ADR 0027](0027-standard-ci-duration-budget.md) の 300 秒以内）に収まるか、ならびに実際の Windows 10 および Windows 11 実機環境での HLK 通過状況と Attestation 署名済みドライバの読み込み挙動は現時点で未確認であり、Phase 2 および Phase 3 の検証項目として扱う。

## 実装すること

ターミナル画面を一切出さずに仮想デバイスの導入から日々の動的追加と削除までを完結させるため、以下の 4 つの柱を実装する。

### 1. SysVAD と WaveRT による仮想オーディオドライバおよび非特権の動的デバイス管理

Windows の仮想オーディオドライバ方式は、次の比較に基づき **SysVAD 準拠の KMDF（Kernel-Mode Driver Framework）+ PortCls `WaveRT` カーネルドライバと IOCTL による動的エンドポイント管理** を採用する。

| 候補方式 | 独立仮想デバイスの公開 | 導入後の動的追加、削除、および改名（UAC なし） | 互換性と実装成熟度 | 採用可否 |
| --- | --- | --- | --- | --- |
| SysVAD / WaveRT (KMDF + PortCls) + 制御 IOCTL | 可（仮想マイクと仮想出力を独立公開） | 可（非特権ユーザーから制御デバイスへの `DeviceIoControl` で子 PDO を動的管理） | Windows 10 と 11 全般で安定、WDK `sysvad` リファレンスあり | **採用** |
| Audio Processing Object (APO) | 不可（既存エンドポイントへの接続のみ） | 不可 | 単体で仮想デバイスを作れない | 却下 |
| ユーザー空間のみ（WASAPI ループバック等） | 不可（OS サウンド設定や OBS に仮想マイクを出せない） | 不可 | macOS HAL や PipeWire に相当する公開 API が存在しない | 却下 |

なお、Microsoft の新世代フレームワークである ACX（Audio Class eXtension）も仮想オーディオの選択肢になり得るが、Windows 10 の幅広いバージョン互換性と WDK `sysvad` サンプルの知見を優先し、第一選択は KMDF + PortCls `WaveRT` とする。

ドライバ（`VoxidAudio.sys`、`VoxidAudio.inf`、および `VoxidAudio.cat`）は 1 回だけ Driver Store へ導入するルート列挙またはソフトウェア列挙ドライバとして構成する。
ドライバは制御用 PnP デバイスインタフェース（`GUID_DEVINTERFACE_VOXID_CONTROL`）を公開し、SDDL（Security Descriptor Definition Language、セキュリティ記述子定義言語）により `SYSTEM`、Administrators、および対話型非昇格ユーザー（`IU`: Interactive Users）にのみ制御ハンドル取得を許可する（`D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)`）。
ただし、`IU` による開放的なハンドル取得に伴う他プロセスまたは他セッションからの干渉を防ぐため、**`IOCTL_VOXID_ATTACH_SHM` を最初に成功させた単一の `WDFFILEOBJECT` のみに排他的所有権を束縛する**。非所有者の `WDFFILEOBJECT` が `IOCTL_VOXID_ATTACH_SHM` を呼んだ場合は `STATUS_DEVICE_BUSY`（または `STATUS_SHARING_VIOLATION`）で拒否し、`IOCTL_VOXID_DETACH_SHM`、`IOCTL_VOXID_SYNC_DEVICE`、`IOCTL_VOXID_REMOVE_DEVICE`、または `IOCTL_VOXID_SET_ENABLED` を呼んだ場合は `STATUS_ACCESS_DENIED` で拒否し、非所有者の `EvtFileCleanup` が稼働中エンジンの共有メモリを解放しないようにする。
これにより、利用者が GUI で仮想入力および仮想出力を追加、削除、リネーム、または有効無効切替を行った際、非昇格の `voxid` プロセスが制御デバイスへ `DeviceIoControl` を発行するだけで済むため、初回導入後の日常操作では UAC（User Account Control、ユーザーアカウント制御）プロンプト 0 回かつターミナル 0 回で Windows サウンド設定および OBS Studio のデバイス一覧が即時更新される。

ドライバが公開する各仮想エンドポイントは [ADR 0002](0002-virtual-audio-device-backend.md) に従い **48,000 Hz、ステレオ 2 チャンネル、および `f32`（`WAVE_FORMAT_IEEE_FLOAT`）** のみに固定し、最大スロット数は入力 32 個および出力 32 個とする。
最初から 64 個すべてを OS に露出すると Windows サウンド設定や OBS のデバイス選択画面が汚染されるため、設定済みのスロットのみを動的に子 PDO（Physical Device Object、物理デバイスオブジェクト）または PnP サブデバイスとして登録し、リネーム時はエンドポイントの表示名プロパティ（`DEVPKEY_Device_FriendlyName`）を更新して変更通知を出す。

### 2. セッション境界の解決、共有メモリ、カーネル IOCTL 安全要件、および音声 I/O 接続

`Local\voxid-shm-v1` を非特権ユーザー空間と Session 0 およびカーネル空間の間で安全に共有するため、**セッション閉鎖型 `Local\` マッピングとハンドル渡し IOCTL 方式** を採用する。

1. **共有メモリの作成と SID ACL 制限**: 非昇格の `voxid` は従来どおり自分のセッション内に `Local\voxid-shm-v1`（テスト時は隔離名）を `CreateFileMappingW` で作成する。ただし、現在の `lpFileMappingAttributes: null()`（[windows.rs#L80](../../crates/voxid/src/backend/windows.rs#L80)）を廃止し、現在ユーザーの SID と `NT AUTHORITY\SYSTEM` のみに読み書きを許可する明示的な `SECURITY_ATTRIBUTES`（SDDL: `D:P(A;;GA;;;SY)(A;;GA;;;<USER_SID>)`）を付与する。この DACL（Discretionary Access Control List、随意アクセス制御リスト）は許可 ACE（Access Control Entry、アクセス制御エントリ）を `SYSTEM` と現在ユーザー SID のみに限定し、`SeCreateGlobalPrivilege` を要さず、他ユーザーのセッションとの名前衝突や盗聴も防ぎ、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) の `SYSTEM` サービス禁止方針にも合致する。
2. **プロトコルバージョンの統一とブリッジ注入**: [windows.rs#L104-L106](../../crates/voxid/src/backend/windows.rs#L104-L106) の初期化条件を `!already_exists || layout.header.magic != SHM_ARENA_MAGIC || layout.header.protocol_version != SHM_PROTOCOL_VERSION` へ改め、`protocol_version = 1` を `SHM_PROTOCOL_VERSION`（`3`）へ統一する。既存の [adr0107_windows_virtual_devices.rs](../../crates/voxid/tests/adr0107_windows_virtual_devices.rs) および [adr0121_audio_ci_verification.rs](../../crates/voxid/tests/adr0121_audio_ci_verification.rs) との互換性を保つため `WindowsVirtualAudioBackend::open_default` および `WindowsVirtualAudioBackend::with_mapping_name` の既存シグネチャと挙動を維持しつつ、新たに `open_default_with_bridge` と `with_mapping_name_and_bridge` を追加する。ブリッジ付き初期化では `probe_version()` の `protocol_version == SHM_PROTOCOL_VERSION` を検証し、一致した場合にのみ `CreateFileMappingW` で得たセクションハンドル、プロセス ID、`SHM_PROTOCOL_VERSION`、および `size_of::<ShmArenaLayout>()` を詰めた `VoxidShmAttachRequest` を `IOCTL_VOXID_ATTACH_SHM` でドライバへ送り `driver_attached = true` とする（不一致時は `attach_shm` を呼ばず `driver_attached = false` を維持する）。
3. **カーネル側の IOCTL 検証、MDL ピン留め、およびランダウン保護**: カーネルドライバは `IOCTL_VOXID_ATTACH_SHM` を安全に処理するため、以下の 5 要件をすべて満たす。
   1. `WdfDeviceInitSetIoInCallerContextCallback` で `EvtIoInCallerContext` を登録し、`UserMode` ハンドルを任意コンテキストになり得る `EvtIoDeviceControl` ではなく必ず呼び出し元プロセスコンテキストで解決する。
   2. `ObReferenceObjectByHandle` の `DesiredAccess` に必ず `SECTION_MAP_READ | SECTION_MAP_WRITE`（および `AccessMode = UserMode`、`ObjectType = *MmSectionObjectType`）を指定する。
   3. `IoIs32bitProcess(Irp)` を検査し、32 ビットプロセスからの要求で `shm_handle: u64` の上位 32 ビットが非ゼロの場合は `STATUS_INVALID_PARAMETER` で拒否する。あわせて `engine_pid` を `EvtIoInCallerContext` 内の `PsGetCurrentProcessId()` または `IoGetRequestorProcessId` で検証または上書き導出し、不一致を拒否する。
   4. システム空間へマップしたセクションの `ViewSize >= size_of::<ShmArenaLayout>()` および `ShmArenaHeader`（`magic == SHM_ARENA_MAGIC`、`protocol_version == SHM_PROTOCOL_VERSION`、`max_input_slots == SHM_ARENA_INPUT_SLOTS`、`max_output_slots == SHM_ARENA_OUTPUT_SLOTS`）を検証した上で、`IoAllocateMdl` と `__try { MmProbeAndLockPages(mdl, KernelMode, IoModifyAccess); } __except(EXCEPTION_EXECUTE_HANDLER) { ... }` および `MmGetSystemAddressForMdlSafe` で非ページング固定する。WaveRT の音声スレッドおよび DPC（Deferred Procedure Call、遅延プロシージャ呼び出し）による共有メモリ参照はすべて `EX_RUNDOWN_REF`（`ExAcquireRundownProtection` と `ExReleaseRundownProtection`）で保護し、`IRP_MJ_CLEANUP` または `IOCTL_VOXID_DETACH_SHM` が `ExWaitForRundownProtectionRelease` を完了するまでアンマップとロック解除を実行させない。
   5. 第 1 節で定めた `WDFFILEOBJECT` 単位の排他的所有権束縛により、別プロセスまたは別セッションのハンドルが稼働中の共有メモリを干渉または切断することを防ぐ。
4. **切断時無音フォールバック、プロセス終了自動解除、および安全縮退**: `voxid` プロセスが正常終了または異常終了すると、Windows カーネルが所有側 `WDFFILEOBJECT` の `IRP_MJ_CLEANUP` と `IRP_MJ_CLOSE` を即座にドライバへ配送する。ドライバは `ExWaitForRundownProtectionRelease` で進行中オーディオアクセスを待機した上でアクティブな仮想出力と入力を無音（`0.0_f32`）へ切り替え、MDL とシステム空間マップおよびセクション参照を解放する。同時に、`WindowsVirtualAudioBackend::process_audio_block`（[windows.rs#L243](../../crates/voxid/src/backend/windows.rs#L243)）も `self.driver_attached`、`self.shm` の有無、`ShmArenaHeader::magic`、`ShmArenaHeader::protocol_version == SHM_PROTOCOL_VERSION`、`ShmArenaHeader::peer_alive`、および対象スロットの `ShmSlotRegion::header`（`magic`、`version == SHARED_RING_VERSION`、および `peer_alive`）を検査するように改める。これらのいずれかが偽（`detach_shm` 後、`peer_alive == false`、`ShmArenaHeader::protocol_version == 0`、または `SharedRingHeader::version == 0`）のときは、パニックやブロッキングやヒープ確保を行わず全出力サンプルを `0.0_f32` へフォールバックする。なお、ドライバ未導入環境や `IOCTL_VOXID_ATTACH_SHM` 失敗時は、`WindowsVirtualAudioBackend` が `driver_attached = false` のまま既存のインメモリ縮退モード（[ADR 0107](0107-sync-virtual-devices-linux-and-windows-ci.md) と [ADR 0121](0121-ci-verify-windows-linux-audio-devices.md)）へフォールバックする。
5. **`WindowsShmArena` 導入と `io.rs` および `bridge.rs` の Windows 接続**: [crates/voxid/src/backend/windows.rs](../../crates/voxid/src/backend/windows.rs) に `Win32ShmMapping` を共有参照する `WindowsShmArena`（`Arc<WindowsShmArena>` と `raw_handle()` を公開）を追加し、Unix の `ShmArena` と Windows の `WindowsShmArena` を共通インタフェースで包む `SharedShmArena` ラッパーを設ける。これを用いて [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) の `VirtualShmIo`（[io.rs#L294-L380](../../crates/voxid/src/io.rs#L294-L380)）、`PlatformAudioIoDriver::virtual_shm_arena`（[io.rs#L1086-L1087](../../crates/voxid/src/io.rs#L1086-L1087)、[L1127-L1138](../../crates/voxid/src/io.rs#L1127-L1138)）、および `run_timer_loop` と `spawn_timer_loop_recoverable`（[io.rs#L1362-L1401](../../crates/voxid/src/io.rs#L1362-L1401)、[L1756-L1805](../../crates/voxid/src/io.rs#L1756-L1805)）の `#[cfg(unix)]` 制限を `#[cfg(any(unix, target_os = "windows"))]` へ広げ、[ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md) の MMCSS 付きタイマーループから仮想スロットと `AudioGraph` の間で音声フレームを入出力できるようにする。あわせて、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) の `io_driver` と `virtual_shm_arena` 関連フィールドおよびヘルパ（[bridge.rs#L300-L320](../../crates/voxid-gui/src/bridge.rs#L300-L320)、[L565-L570](../../crates/voxid-gui/src/bridge.rs#L565-L570)）を Windows へ開放し、Windows 版 `GuiEngineBridge::startup`（[bridge.rs#L1295-L1342](../../crates/voxid-gui/src/bridge.rs#L1295-L1342)）が `WindowsVirtualAudioBackend::open_default()` の `shared_arena()` を受け取って `new_io_driver_with_shm` と `start_driver_with_fallback` で `io_driver` を起動するように改める。

### 3. ターミナル非表示の導入、更新、削除および `voxid-gui` 要件

利用者が一度も黒い画面を目にしないよう、バイナリ種別、署名付きパッケージ、昇格起動経路、および UI 文言を一体で整備する。

- **`voxid-gui.exe` のサブシステム指定と子プロセス非表示化**: [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs) の先頭に `#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]` を追加し、テスト以外の実行バイナリ（デバッグビルドおよびリリースビルド双方の `voxid-gui.exe`）でコンソールウィンドウが作られないようにする。`not(test)` 条件により、`cargo test -p voxid-gui --bins` 実行時はテストハーネス用の標準出力が保たれる。`windows_subsystem = "windows"` 下で親プロセスからリダイレクトされない限り `println!` と `eprintln!` はコンソールを持たない（CI の `--render-tray-preview` は [main.rs#L100-L101](../../crates/voxid-gui/src/main.rs#L100-L101) の `std::fs::write` で `tray-preview-log.txt` を直接出力するため影響を受けない）。また、対話シェル出力の混線を避け、CLI 用途はコンソールサブシステムの `voxid.exe`（`voxid-cli`）に分離するため、`AttachConsole(ATTACH_PARENT_PROCESS)` は本 ADR では採用せず先送りする。子プロセス生成については、[crates/voxid-cli/src/daemon_cmd.rs#L670-L676](../../crates/voxid-cli/src/daemon_cmd.rs#L670-L676) が既に `DETACHED_PROCESS | CREATE_NO_WINDOW`（`0x0800_0000`）を設定している一方、未設定の [crates/voxid-gui/src/bridge.rs#L369](../../crates/voxid-gui/src/bridge.rs#L369) および [bridge.rs#L912](../../crates/voxid-gui/src/bridge.rs#L912) を含むすべての Windows 上の `std::process::Command` 呼び出しへ `CREATE_NO_WINDOW`（`0x0800_0000`）を適用し、いかなる経路でも `cmd.exe` や `powershell.exe` を起動しない。
- **署名済みインストーラとテスト署名不要化**: 配布パッケージには WiX Toolset で構築した署名済み MSI（`VoxidSetup.msi`）または専用の署名済み GUI ヘルパー（`voxid-driver-helper.exe`）を採用する。カーネルドライバ（`VoxidAudio.sys` と `VoxidAudio.cat`）は EV コード署名証明書と Microsoft Partner Center の Attestation Signing（リリース時は HLK 通過後の WHQL 署名を含む）を施し、MSI と実行ファイル群にも Authenticode 署名を付与する。これにより、Windows Defender SmartScreen や Secure Boot 環境でも `bcdedit /set testsigning on` を案内するターミナル手順が不要になる。特権インストールとアンインストール処理の内部では `newdev.dll` と `setupapi.dll`（`SetupCopyOEMInfW`、`DiInstallDriverW`、`DiUninstallDriverW`）を直接呼び出し、`pnputil.exe` 等のコンソールコマンドを起動しない。
- **インストーラ探索、`GuiDriverInstaller` Windows バックエンド、および共通ドライバ管理 UI**: [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs) に `resolve_windows_installer_path(ctx: &BundleSearchContext) -> DriverBundleResolution` を追加する。探索ファイル名は `VoxidSetup.msi`（第一優先）および `voxid-driver-helper.exe`（代替ヘルパー）とし、環境変数上書き `VOXID_WINDOWS_INSTALLER`、`<exe_dir>/<name>`、`<exe_dir>/../Resources/<name>`、および `ctx.cwd` と `ctx.exe_path` の祖先の `target/{driver-bundle,release,debug}/<name>` の順に探索して `Found(PathBuf)` または `NotFound { searched_paths }` を返す。`WindowsDriverInstaller` と差し替え可能な `WindowsElevationLauncher` トレイトを定義し、本番の `Win32ShellExecuteLauncher` は Win32 `ShellExecuteExW` に `lpVerb = "runas"`、`SEE_MASK_NOCLOSEPROCESS`、`nShow = SW_HIDE`（`hide_window == true` 時）を指定して起動し、UAC キャンセル（`GetLastError() == ERROR_CANCELLED = 1223`）を `ElevationLaunchOutcome::Cancelled` へ写像する。`ElevationLaunchRequest.arguments` の組み立てでは、パス文字列中の NUL 文字（`\0`）および改行（`\r`、`\n`）を事前拒否し、`VoxidSetup.msi` の場合は `GetSystemDirectoryW` で解決した絶対パス `<System32>\msiexec.exe` を `executable` に指定した上で、Win32 コマンドライン規則（`"` の直前の `\` を二重化し `"` を `\"` へエスケープして前後を `"` で囲む `quote_windows_arg`）によりインストールおよび更新時は `/i "<escaped_path>" /passive /norestart`、アンインストール時は `/x "<escaped_path>" /passive /norestart` を生成する（`voxid-driver-helper.exe` の場合は同実行ファイルを `executable` とし `--install`、`--update`、または `--uninstall` を渡す）。[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) の `GuiDriverInstaller::{uninstall_driver, spawn_uninstall}` は [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) で導入された `GuiDriverUninstallOutcome`（`Uninstalled`、`NotInstalled`、`BundleMissing { searched_paths: Vec<PathBuf> }`、`Cancelled`、`Failed(String)`）を返し、`WindowsDriverInstaller` はインストーラ不在時に `launch_elevated` を呼ばず `BundleMissing` を返し、`ERROR_CANCELLED` 時に `Cancelled` を返す。さらに、GUI では [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) の `SettingsTab::Driver`、`ConsentAction::UninstallDriver`、および `GuiEngineBridge::{driver_status, uninstall_driver, spawn_uninstall_driver}` を Windows でもそのまま再利用する。`SettingsTab::Driver` の操作ボタン有効化はプラットフォーム名ではなく `Compatibility` に基づいて判定し、`Compatibility::NotApplicable` の場合のみ無効化する（Windows では `NotInstalled`、`ProtocolMismatch`、および `Compatible` の各状態に応じて導入、更新、および確認モーダル経由のアンインストールを有効化し、確認モーダル文言もプラットフォームに応じた説明を出す）。あわせて [crates/voxid-gui/src/bridge.rs#L1331](../../crates/voxid-gui/src/bridge.rs#L1331) の `WasmNoopDriverInstaller` を `WindowsDriverInstaller` に置き換える。
- **Windows 版 Preflight 検査、Probe 注入、および共通文言フォーマッタ**: [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) に `WindowsDriverProbe` トレイトと `driver_install_state_from_version(Option<&VoxidDriverVersionInfo>) -> DriverInstallState` 変換を追加し、[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs) に `collect_status_with_windows_bridge` を追加する。`GuiEngineBridge` へ `WindowsDriverProbe` を注入可能にし、`refresh_preflight`（[bridge.rs#L1770-L1793](../../crates/voxid-gui/src/bridge.rs#L1770-L1793)）および `driver_status` が `Platform::Windows` でも `collect_status_with_windows_bridge` と `evaluate_preflight` を実行するように改める。これにより、`windows-latest` CI 上で WDK ドライバなしでも `MockWindowsDriverBridge` 経由の `DriverProtocolMismatch` を決定論的に検証できる。あわせて、`crates/voxid/src/driver/mod.rs` の警告整形を [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) と統一した `format_preflight_warning_for(platform: Platform, warning: &PreflightWarning) -> String` および `format_preflight_warning_for_gui(platform: Platform, warning: &PreflightWarning) -> String` に改め、既存の `format_preflight_warning(warning)` は `format_preflight_warning_for(Platform::current(), warning)` へ委譲し、`VoxidApp::render_preflight_banner`（[app.rs#L2804](../../crates/voxid-gui/src/app.rs#L2804)）は `format_preflight_warning_for_gui(self.driver_status.platform, warning)` を呼び出す。Windows および Linux 向けの出力には `sudo ` と `Voxid.driver` を一切含めず、Windows では GUI 上の `Install Driver`、`Update Driver`、および `Settings -> Driver` のみを案内する。

### 4. 段階的導入（Phasing）と CI 検証戦略

カーネルドライバの開発と署名インフラの前提が段階的に揃うため、実装と検証を次の 3 段階に分離する。

| 段階 | 対象範囲 | 検証環境 | 自動化可否と合格条件 |
| --- | --- | --- | --- |
| Phase 1 | `#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]`、コンソール非表示プロセス起動検査、SID ACL 生成、`SHM_PROTOCOL_VERSION` 整合、`WindowsShmArena` と `VirtualShmIo` 接続、`process_audio_block` 無音フォールバック、モック IOCTL ブリッジ、モック `ShellExecuteExW` ランチャー、Windows `PreflightReport` と UI 文言、`SettingsTab::Driver` 統合、および `windows-test` への `adr0191_windows_terminal_free` 組み込み | GitHub Actions `windows-latest`（WDK と署名証明書不要） | **完全自動**（`0 skipped`、[ADR 0027](0027-standard-ci-duration-budget.md) の 300 秒予算以内） |
| Phase 2 | `VoxidAudio.sys` と `VoxidAudio.inf`（KMDF + WaveRT）ビルドおよび WiX MSI パッケージ構築 | WDK または EWDK と WiX 搭載ランナー（専用ワークフローまたは条件付きジョブ） | **自動ビルド**（リンク、INF 構文、`Inf2Cat`、および MSI 生成を検査） |
| Phase 3 | Partner Center Attestation または WHQL 署名、Authenticode EV 署名、ならびに Secure Boot と SmartScreen 有効な Windows 10 および Windows 11 実機検証 | リリース前手動ゲート（`v1.0.0` まで） | **手動受けいれ**（ターミナル 0 回で導入、更新、削除、および OBS 動作を確認） |

## 実装しないこと

本 ADR の責務を明確にするため、以下は本 ADR の範囲に含めない。

- macOS の `Voxid.driver`（`AudioServerPlugIn`）および Linux の `PipeWireBackend` の設計変更。
- Windows の `SYSTEM` 常駐サービスやグローバル名前付きパイプへの移行（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) を維持する）。
- `voxid-gui.exe` における `AttachConsole(ATTACH_PARENT_PROCESS)` の呼び出し追加（CLI 出力はコンソールバイナリである `voxid.exe` が担う）。
- 48 kHz ステレオ `f32` 以外のフォーマット公開、ハードウェアボリューム制御、およびカーネル内 DSP 処理。
- テスト署名モード（`bcdedit /set testsigning on`）や自己署名証明書のターミナル導入をエンドユーザーに求める配布形態。
- 既存の `voxid-cli` 向け診断サブコマンド（`voxid driver status` 等）自体の削除（ただし Windows GUI 利用者に CLI 実行を求めない）。

## 型とデータ構造

`crates/voxid/src/backend/windows.rs` および共有メモリ抽象に、ドライバ接続、IOCTL 通信、共有アリーナ参照、およびテスト用モックを追加する。

```rust
/// Windows 制御デバイス IOCTL の関数コード（METHOD_BUFFERED, FILE_READ_DATA | FILE_WRITE_DATA）。
pub const IOCTL_VOXID_GET_VERSION: u32 = 0x0022_E000;
pub const IOCTL_VOXID_ATTACH_SHM: u32 = 0x0022_E004;
pub const IOCTL_VOXID_DETACH_SHM: u32 = 0x0022_E008;
pub const IOCTL_VOXID_SYNC_DEVICE: u32 = 0x0022_E00C;
pub const IOCTL_VOXID_REMOVE_DEVICE: u32 = 0x0022_E010;
pub const IOCTL_VOXID_SET_ENABLED: u32 = 0x0022_E014;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxidDriverVersionInfo {
    pub protocol_version: u32,
    pub max_input_slots: u16,
    pub max_output_slots: u16,
    pub driver_major: u16,
    pub driver_minor: u16,
    pub driver_patch: u16,
    pub reserved: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxidShmAttachRequest {
    pub magic: u32,
    pub protocol_version: u32,
    pub layout_size: u64,
    pub shm_handle: u64, // User-mode section HANDLE zero-extended to 64-bit
    pub engine_pid: u32,
    pub reserved: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxidDeviceSyncRequest {
    pub slot_index: u32,
    pub device_id: u32,
    pub direction: u8, // 0 = Input, 1 = Output
    pub enabled: u8,
    pub reserved: [u8; 2],
    pub name_len: u32,
    pub name_utf8: [u8; SHM_DEVICE_NAME_MAX_BYTES],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxidDeviceRemoveRequest {
    pub slot_index: u32,
    pub device_id: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxidDeviceEnabledRequest {
    pub slot_index: u32,
    pub device_id: u32,
    pub enabled: u8,
    pub reserved: [u8; 3],
}

/// Windows 仮想オーディオドライバとの IOCTL 境界（本番 Win32 実装とテスト用モックを分離）。
pub trait WindowsDriverBridge: Send {
    fn probe_version(&mut self) -> Result<VoxidDriverVersionInfo, AudioBackendError>;
    fn attach_shm(&mut self, req: &VoxidShmAttachRequest) -> Result<(), AudioBackendError>;
    fn detach_shm(&mut self) -> Result<(), AudioBackendError>;
    fn sync_device(&mut self, req: &VoxidDeviceSyncRequest) -> Result<(), AudioBackendError>;
    fn remove_device(&mut self, req: &VoxidDeviceRemoveRequest) -> Result<(), AudioBackendError>;
    fn set_device_enabled(
        &mut self,
        req: &VoxidDeviceEnabledRequest,
    ) -> Result<(), AudioBackendError>;
}

/// `windows-latest` CI 向けのインメモリモック IOCTL ブリッジ。
#[derive(Debug, Default, Clone)]
pub struct MockWindowsDriverBridgeState {
    pub version_info: Option<VoxidDriverVersionInfo>,
    pub attached_requests: Vec<VoxidShmAttachRequest>,
    pub synced_devices: Vec<VoxidDeviceSyncRequest>,
    pub removed_devices: Vec<VoxidDeviceRemoveRequest>,
    pub enabled_requests: Vec<VoxidDeviceEnabledRequest>,
    pub detach_count: usize,
    pub fail_attach_error: Option<String>,
}

pub struct MockWindowsDriverBridge {
    state: Arc<std::sync::Mutex<MockWindowsDriverBridgeState>>,
}

/// `Win32ShmMapping` を `Arc` で共有し、`io.rs` の `VirtualShmIo` とハンドル渡しに提供するラッパー。
pub struct WindowsShmArena {
    mapping: Win32ShmMapping,
}

impl WindowsShmArena {
    #[must_use]
    pub fn raw_handle(&self) -> *mut c_void;
    #[must_use]
    pub fn header(&self) -> &ShmArenaHeader;
    #[must_use]
    pub fn slot(&self, index: usize) -> Option<&ShmSlotRegion>;
}

/// Unix (`ShmArena`) と Windows (`WindowsShmArena`) を統一的に扱う共有メモリアリーナ参照。
#[cfg(any(unix, target_os = "windows"))]
#[derive(Clone)]
pub enum SharedShmArena {
    #[cfg(unix)]
    Unix(Arc<ShmArena>),
    #[cfg(target_os = "windows")]
    Windows(Arc<WindowsShmArena>),
}

/// 現在ユーザー SID と SYSTEM のみに許可を与える共有メモリ用 SDDL 文字列を生成する。
pub fn build_user_system_sddl(user_sid: &str) -> Result<String, AudioBackendError>;

impl WindowsVirtualAudioBackend {
    pub fn open_default_with_bridge(bridge: Box<dyn WindowsDriverBridge>) -> (Self, Option<String>);
    pub fn with_mapping_name_and_bridge(
        name: impl Into<String>,
        bridge: Box<dyn WindowsDriverBridge>,
    ) -> Result<Self, AudioBackendError>;
    #[must_use]
    pub fn shared_arena(&self) -> Option<Arc<WindowsShmArena>>;
}
```

`crates/voxid/src/driver/mod.rs` および `crates/voxid/src/driver/inspect.rs` に、共通のアンインストール結果型、プラットフォーム対応警告フォーマッタ、Windows ドライバプローブ、インストーラ探索、および `ShellExecuteExW` 抽象化を追加する。

```rust
pub const WINDOWS_INSTALLER_MSI_NAME: &str = "VoxidSetup.msi";
pub const WINDOWS_DRIVER_HELPER_NAME: &str = "voxid-driver-helper.exe";

/// `GuiDriverInstaller` にアンインストール経路を追加（`GuiDriverUninstallOutcome` は ADR 0189 で
/// `Uninstalled`, `NotInstalled`, `BundleMissing { searched_paths: Vec<PathBuf> }`, `Cancelled`, `Failed(String)` を定義）。
pub trait GuiDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome;

    fn uninstall_driver(&mut self) -> GuiDriverUninstallOutcome {
        GuiDriverUninstallOutcome::Failed("driver uninstallation is not implemented".to_string())
    }

    #[cfg(not(target_family = "wasm"))]
    fn spawn_install(&mut self) -> Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>> {
        None
    }

    #[cfg(not(target_family = "wasm"))]
    fn spawn_uninstall(
        &mut self,
    ) -> Option<std::sync::mpsc::Receiver<GuiDriverUninstallOutcome>> {
        None
    }
}

/// プラットフォームに応じた CLI / 共通プレフライト警告文を生成する（`format_preflight_warning` の委譲先）。
#[must_use]
pub fn format_preflight_warning_for(platform: Platform, warning: &PreflightWarning) -> String;

/// プラットフォームに応じた GUI バナー向けプレフライト警告文を生成する（`sudo ` および非 macOS での `Voxid.driver` を含まない）。
#[must_use]
pub fn format_preflight_warning_for_gui(platform: Platform, warning: &PreflightWarning) -> String;

/// Windows 仮想ドライバの導入状態を取得する読み取り専用プローブ抽象。
pub trait WindowsDriverProbe: Send + Sync {
    fn probe_install_state(&self) -> DriverInstallState;
}

pub struct Win32WindowsDriverProbe;
pub struct MockWindowsDriverProbe {
    pub state: DriverInstallState,
}

#[cfg(target_os = "windows")]
#[must_use]
pub fn driver_install_state_from_version(
    info: Option<&crate::backend::windows::VoxidDriverVersionInfo>,
) -> DriverInstallState;

#[must_use]
pub fn collect_status_with_windows_bridge(
    platform: Platform,
    hal_dir: &Path,
    mic_provider: &dyn MicrophonePermissionProvider,
    sys_audio_provider: &dyn SystemAudioPermissionProvider,
    pipewire: Option<PipeWireStatus>,
    windows_probe: Option<&dyn WindowsDriverProbe>,
) -> DriverStatus;

#[must_use]
pub fn resolve_windows_installer_path(ctx: &BundleSearchContext) -> DriverBundleResolution;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElevationAction {
    Install,
    Update,
    Uninstall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElevationLaunchRequest {
    pub action: ElevationAction,
    pub executable: PathBuf,
    pub arguments: String,
    pub hide_window: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElevationLaunchOutcome {
    Succeeded(PathBuf),
    Cancelled,
    Failed(String),
}

/// Windows での UAC 昇格起動（ShellExecuteExW "runas"）を抽象化するトレイト。
pub trait WindowsElevationLauncher: Send {
    fn launch_elevated(&mut self, req: &ElevationLaunchRequest) -> ElevationLaunchOutcome;
}

pub struct Win32ShellExecuteLauncher;

#[derive(Debug, Default)]
pub struct MockWindowsElevationLauncher {
    pub requests: Vec<ElevationLaunchRequest>,
    pub next_outcome: Option<ElevationLaunchOutcome>,
}

pub struct WindowsDriverInstaller {
    launcher: Box<dyn WindowsElevationLauncher>,
    search_ctx: BundleSearchContext,
}
```

`format_preflight_warning_for(Platform::Windows, ...)` および `format_preflight_warning_for_gui(Platform::Windows, ...)` が生成する文言は次の表のとおりとする（`sudo ` および `Voxid.driver` を含めない）。

| バリアント | `format_preflight_warning_for(Platform::Windows, ...)` | `format_preflight_warning_for_gui(Platform::Windows, ...)` |
| --- | --- | --- |
| `DriverNotInstalled` | `"voxid: warning: Windows virtual audio driver is not installed; use Install Driver in the Voxid app (or Settings -> Driver) to enable Windows virtual devices"` | `"Windows virtual audio driver is not installed. Click Install Driver below (or open Settings -> Driver) to enable Windows virtual devices."` |
| `DriverProtocolMismatch { driver, engine }` | `"voxid: warning: Windows virtual audio driver protocol version {driver} mismatches engine {engine}; use Update Driver in the Voxid app (or Settings -> Driver) to update"` | `"Windows virtual audio driver protocol version {driver} does not match engine {engine}. Click Update Driver below (or open Settings -> Driver) to update."` |

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: Windows 版 `voxid-gui`（`crates/voxid-gui/src/main.rs`）は `#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]` を宣言し、Windows のドライバ導入、更新、削除、およびバックグラウンド起動経路において `cmd.exe` や `powershell.exe` を起動せず、子プロセス生成にはすべて `CREATE_NO_WINDOW`（`0x0800_0000`）を適用する。
- `I2`: `WindowsVirtualAudioBackend` が生成する `Local\voxid-shm-v1` 共有メモリの SDDL 文字列およびセキュリティ記述子は、`NT AUTHORITY\SYSTEM` と指定された現在ユーザー SID のみにアクセスを許可し、他ユーザーまたは匿名グループへの許可エントリ（ACE）を含まない。
- `I3`: `WindowsVirtualAudioBackend` が共有メモリヘッダおよび `VoxidShmAttachRequest` に格納するプロトコルバージョンは常に `SHM_PROTOCOL_VERSION`（`3`）であり、ドライバの応答バージョンが `SHM_PROTOCOL_VERSION` と一致しない場合は共有メモリをアタッチせず `is_driver_attached() == false` を維持する。
- `I4`: ドライバへアタッチされた状態での `add_device`、`remove_device`、`rename_device`、および `set_device_enabled` は、UAC 昇格を伴わず `WindowsDriverBridge` の IOCTL のみで同期し、IOCTL 失敗時やドライバ未導入時でも `list_devices()` と内部スロット状態を破損させない。
- `I5`: `WindowsDriverBridge` が `detach_shm` またはプロセス切断を検知したとき、および共有メモリ上の `peer_alive` が偽、`ShmArenaHeader::protocol_version` が不一致、または `SharedRingHeader::version` が不一致のとき、`WindowsVirtualAudioBackend::process_audio_block` はパニック、ロック、およびヒープ確保を起こさず全出力サンプルを `0.0_f32`（無音）へフォールバックする。
- `I6`: `WindowsDriverInstaller` は、`resolve_windows_installer_path` による探索に成功したときのみ `WindowsElevationLauncher::launch_elevated` を `hide_window: true` かつ安全な引用符エスケープ済み引数で呼び出し、`ERROR_CANCELLED`（1223）を `install_driver` では `GuiDriverInstallOutcome::Cancelled`、`uninstall_driver` では `GuiDriverUninstallOutcome::Cancelled` へ、インストーラ不在をそれぞれの `BundleMissing` へ変換し、キャンセル時に既存ドライバ状態を変更しない。
- `I7`: `format_preflight_warning_for(Platform::Windows, ...)`、`format_preflight_warning_for_gui(Platform::Windows, ...)`、および Windows 上の `GuiEngineBridge::refresh_preflight` が生成する警告文字列は、ドライバ未導入とプロトコル不一致を検出しつつ `sudo ` および `Voxid.driver` の文字列表現を一切含まない。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空または無効な SID 文字列を `build_user_system_sddl` へ渡す | `AudioBackendError::PermissionDenied` または `IpcError` を返し、寛容な DACL を生成しない | I2 |
| 有効なユーザー SID `S-1-5-21-...-1001` を `build_user_system_sddl` へ渡す | `SYSTEM` と該当 SID のみの明示的 DACL（`D:P(A;;GA;;;SY)(A;;GA;;;S-1-5-21-...-1001)`）を返す | I2 |
| ドライバが `protocol_version == SHM_PROTOCOL_VERSION - 1` または `SHM_PROTOCOL_VERSION + 1` を返す | `attach_shm` を呼ばず `is_driver_attached() == false` となり、`PreflightReport.warnings` が `PreflightWarning::DriverProtocolMismatch` を含む | I3, I7 |
| 0 件から入力 32 件と出力 32 件ちょうどまで `add_device` し、33 件目を追加 | 32 件目まで IOCTL 同期に成功し、33 件目は `CapacityExceeded` を返して既存 64 スロットを保つ | I4 |
| `driver_attached == true` の状態で `remove_device` または `rename_device` を実行（非昇格コンテキスト） | 昇格ランチャーの呼び出し回数は 0 回であり、対応する IOCTL のみが呼ばれる | I4 |
| 対向ピア切断後（`peer_alive == false`）、`detach_shm` 後、または `ShmArenaHeader::protocol_version == 0` もしくは `SharedRingHeader::version == 0` の状態で `process_audio_block` を実行 | パニックせず全出力サンプルが `0.0_f32` になる | I5 |
| `WindowsElevationLauncher` が `Cancelled`（`ERROR_CANCELLED = 1223`）を返す | `install_driver` は `GuiDriverInstallOutcome::Cancelled`、`uninstall_driver` は `GuiDriverUninstallOutcome::Cancelled` を返し、事前確認状態を変更しない | I6 |
| インストーラ MSI またはヘルパーが存在しない環境で `install_driver` または `uninstall_driver` を呼ぶ | `launch_elevated` 呼び出し回数 0 回で `install_driver` は `GuiDriverInstallOutcome::BundleMissing`、`uninstall_driver` は `GuiDriverUninstallOutcome::BundleMissing` を返す | I6 |
| `Platform::Windows` で `DriverNotInstalled` と `DriverProtocolMismatch` を整形 | `format_preflight_warning_for` と `format_preflight_warning_for_gui` の出力文字列に `sudo ` と `Voxid.driver` が含まれず、GUI 操作のみを案内する | I7 |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs) に `#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]` が設定され、Windows 向け実装内に `cmd.exe` や `powershell.exe` の起動呼び出しが存在せず、バックグラウンド子プロセス生成に `CREATE_NO_WINDOW` が設定されていることを自動テストで検証できること。
- `A2`: `WindowsVirtualAudioBackend` が `SHM_PROTOCOL_VERSION`（`3`）と一致する共有メモリヘッダ、SID 制限付き SDDL、`open_default_with_bridge` と `with_mapping_name_and_bridge`、`WindowsShmArena` 経由の `VirtualShmIo` 接続、および `WindowsDriverBridge` 経由の非特権動的デバイス同期と無音フォールバックと未導入時縮退を実装し、`windows-latest` CI で検証できること。
- `A3`: `WindowsDriverInstaller`（`install_driver` と `GuiDriverUninstallOutcome` を返す `uninstall_driver`）と `MockWindowsElevationLauncher`、`WindowsDriverProbe` と `collect_status_with_windows_bridge`、および `format_preflight_warning_for` と `format_preflight_warning_for_gui` と GUI バナー操作および `SettingsTab::Driver` と `ConsentAction::UninstallDriver` 導線が実装され、`windows-latest` CI の自動テストを通過すること。
- `A4`: [.github/workflows/ci.yml](../../.github/workflows/ci.yml) の `windows-test` ジョブで `cargo test -p voxid -p voxid-cli` および対象を絞った `cargo test -p voxid-gui --test adr0191_windows_terminal_free`（Unix 専用結合テストには `#[cfg(unix)]` 境界を維持）が `0 skipped` で通過し、`docs_only == 'true'` 時のスキップ規則と [ADR 0027](0027-standard-ci-duration-budget.md) の 300 秒予算を維持すること。
- `A5`（Phase 2、WDK と WiX 環境）: EWDK または WDK と WiX Toolset を備えた環境で `VoxidAudio.sys`、`VoxidAudio.inf`、`VoxidAudio.cat`、および署名対象 `VoxidSetup.msi` がエラーなくビルドでき、第 2 節のカーネル IOCTL 安全要件 5 項目を満たすこと。
- `A6`（Phase 3、`v1.0.0` リリース前手動ゲート）: EV コード署名および Microsoft Partner Center Attestation（または WHQL）署名済みバイナリを用い、Secure Boot と SmartScreen が有効な Windows 10 および Windows 11 標準ユーザー実機で、一度もターミナルを表示せずに GUI からドライバの導入、更新、および削除と仮想入出力の動的追加、改名、および削除、ならびに OBS Studio での音声入出力が行えること。

## テスト設計

不変条件 `I1` から `I7` および受けいれ条件 `A1` から `A4` は、`windows-latest` CI 上で WDK や管理者権限なしで決定論的に実行できる自動テストとして実装する。

- `crates/voxid-gui/tests/adr0191_windows_terminal_free.rs`（`cargo test -p voxid-gui --test adr0191_windows_terminal_free` で実行）:
  - `adr0191_i1_a1_gui_declares_windows_subsystem_and_forbids_shell_spawns`: `crates/voxid-gui/src/main.rs` が `#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]` を持つこと、および Windows 実装ソース内に `cmd.exe` や `powershell.exe` の起動が存在しないことを検証する。
  - `adr0191_i7_a3_windows_preflight_and_uninstall_ui_have_no_terminal_copy`: `Platform::Windows` の `PreflightReport`、`format_preflight_warning_for`、および `format_preflight_warning_for_gui` の全バリアント出力に `sudo ` や `Voxid.driver` が含まれないこと、`GuiEngineBridge` へ注入した `MockWindowsDriverProbe` で `DriverProtocolMismatch` が検出されること、および `SettingsTab::Driver` と `ConsentAction::UninstallDriver` によるインストール、更新、アンインストール遷移を検証する。
- `crates/voxid/tests/adr0191_windows_driver_bridge.rs`（`#[cfg(target_os = "windows")]` およびクロスプラットフォーム単体テスト部）:
  - `adr0191_i2_a2_windows_shm_sddl_restricts_to_current_user_and_system`: `build_user_system_sddl` の正常 SID、空文字、および不正 SID 境界と、実 `CreateFileMappingW` でのセキュリティ記述子適用を検証する。
  - `adr0191_i3_a2_protocol_version_matches_shm_and_rejects_mismatch`: `WindowsVirtualAudioBackend` が `SHM_PROTOCOL_VERSION`（`3`）を書き込み（古いバージョン 1 の既存領域も再初期化することを含む）、ドライバ側バージョン不一致（`0`、`SHM_PROTOCOL_VERSION - 1`、`SHM_PROTOCOL_VERSION + 1`）で `with_mapping_name_and_bridge` がアタッチを拒否して `is_driver_attached() == false` になること、ならびに `collect_status_with_windows_bridge` が `Compatibility::ProtocolMismatch` を返すことを検証する。
  - `adr0191_i4_a2_dynamic_device_sync_uses_ioctl_without_elevation`: `MockWindowsDriverBridge` を接続した状態で 0 件から 32+32 件の追加、33 件目の `CapacityExceeded`、改名、有効無効切替、および削除を行い、IOCTL 呼び出し履歴とスロット再利用、および UAC ランチャー未使用を検証する。
  - `adr0191_i5_a2_peer_disconnect_or_detach_outputs_silence`: `detach_shm` 後、`peer_alive == false` 時、`ShmArenaHeader::protocol_version == 0` 時、および `SharedRingHeader::version == 0` 時に `process_audio_block` がパニックせず `0.0_f32` を出力すること、ならびに `WindowsShmArena` と `VirtualShmIo` の往復を検証する。
  - `adr0191_i6_a3_windows_driver_installer_handles_launch_cancel_and_missing`: `MockWindowsElevationLauncher` と `resolve_windows_installer_path` を用いて、`Install`、`Update`、および `Uninstall` の `hide_window == true` 起動と空白や引用符を含むパスのエスケープ、`ERROR_CANCELLED` 時の `Cancelled` 返却と状態不変、および MSI 不在時の `BundleMissing` を検証する。

Phase 2（`A5`）および Phase 3（`A6`）の受けいれ条件は、以下の手順で検証する。

1. `A5`（WDK と MSI ビルド検証）: EWDK または WDK と WiX Toolset 環境でドライバビルドスクリプトを実行し、`VoxidAudio.sys`、`VoxidAudio.inf`、`VoxidAudio.cat`、および `VoxidSetup.msi` が生成されることを確認する。
2. `A6`（Windows 10 および Windows 11 実機手動確認）:
   1. Secure Boot および SmartScreen が有効で、テスト署名が無効（`bcdedit` 既定状態）の Windows 10 または Windows 11 標準ユーザーアカウントへ署名済み `voxid-gui.exe` を配置し、Explorer からダブルクリック起動して黒いコンソールウィンドウが一瞬も開かないことを確認する。
   2. プレフライトバナーの `Install Driver` を押し、OS 標準の UAC ダイアログ承認のみでドライバ導入が完了して警告バナーが消えることを確認する。
   3. 導入後に仮想入力と仮想出力を追加、リネーム、無効化、および削除し、UAC ダイアログやターミナルが一切表示されずに Windows サウンド設定と OBS Studio に反映されることを確認する。
   4. `Settings -> Driver` タブから `Uninstall Driver` を実行し、アプリ内確認モーダルと UAC 承認のみで仮想デバイスが OS から削除されることを確認する。

## トレードオフ

- **KMDF + PortCls `WaveRT` と制御デバイス IOCTL の採用**: 事前に 64 個の固定エンドポイントを作る方式と比べ、動的な子 PDO またはサブデバイス管理はカーネルドライバ側の PnP 状態管理が複雑になる。しかし、利用者が使わない数十個のデバイスで Windows サウンド設定や OBS Studio を埋め尽くさずに済み、かつ初回導入後は非特権のままゼロ UAC で追加、削除、および改名できる利点が上回る。
- **`Local\voxid-shm-v1` + ハンドル渡し IOCTL の採用**: `Global\` 名前空間と `SYSTEM` サービスを組み合わせる方式は名前だけでセッションを跨げるが、`SeCreateGlobalPrivilege` 問題、マルチユーザー衝突、および `SYSTEM` 常駐という [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) 違反を招く。ハンドル渡し IOCTL と `EvtIoInCallerContext` および MDL 固定と `EX_RUNDOWN_REF` 保護はドライバ側の実装量を要するものの、非特権運用、ユーザー間分離、およびプロセス強制終了時の即時無音クリーンアップを同時に満たせる。
- **`#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]` と `AttachConsole` 先送り**: テスト時以外に `windows_subsystem = "windows"` を適用すると `voxid-gui.exe` 単体のコンソール出力は親端末へ直接出なくなるが、`--render-tray-preview` は既に `tray-preview-log.txt` へのファイル出力を備えており、CLI 利用者はコンソールバイナリ `voxid.exe` を使う構成に整理できる。`AttachConsole(ATTACH_PARENT_PROCESS)` を採用しないことで対話シェルとの出力競合を防ぎ、リリースバイナリで黒い画面を一瞬も出さない要件を最優先とする。

## 参考文献

- `[1]` Microsoft Learn, Kernel Object Namespaces (`Global\` and `Local\` prefixes), https://learn.microsoft.com/en-us/windows/win32/termserv/kernel-object-namespaces
- `[2]` Microsoft Learn, `ObReferenceObjectByHandle` and Sharing Memory Between User Mode and Kernel Mode, https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/using-mdls
- `[3]` Microsoft Learn, Driver Signing Policy and Attestation Signing a Kernel Driver for Public Release, https://learn.microsoft.com/en-us/windows-hardware/drivers/dashboard/attestation-signing-a-kernel-driver-for-public-release
- `[4]` Microsoft Learn, Simple Audio Sample (`sysvad`) and WaveRT Port Driver, https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/wavert-port-driver
- `[5]` Microsoft Learn, `ShellExecuteExW` function (`shellapi.h`), https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shellexecuteexw
- `[6]` The Rust Reference, Conditional compilation & Linker `windows_subsystem` attribute, https://doc.rust-lang.org/reference/runtime.html#the-windows_subsystem-attribute
- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0014: GUI からのワンクリックドライバ導入と macOS TCC 権限アクション](0014-gui-driver-install-and-permission-actions.md)
- [ADR 0027: 通常 CI の実行時間予算（300 秒上限）と Nightly・Release の除外](0027-standard-ci-duration-budget.md)
- [ADR 0050: 仮想入出力デバイス名の OS（CoreAudio HAL / PipeWire）同期](0050-sync-virtual-device-name-to-os.md)
- [ADR 0107: Linux および Windows 向け仮想入出力デバイスの同期統合および CI 検査](0107-sync-virtual-devices-linux-and-windows-ci.md)
- [ADR 0121: Windows および Linux の仮想および物理入出力デバイスの CI 検証](0121-ci-verify-windows-linux-audio-devices.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0184: Windows MMCSS および Linux RTKit のリアルタイム優先度制御と CI 自動受けいれ検査](0184-windows-linux-rt-scheduling-and-ci-acceptance.md)
- [ADR 0189: macOS .app バンドルパッケージング、GUI ドライバ更新および削除、および sudo 案内除去](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)
- [crates/voxid/src/backend/windows.rs](../../crates/voxid/src/backend/windows.rs)
- [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)
- [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs)
- [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs)
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)
- [crates/voxid/src/rt_workgroup.rs](../../crates/voxid/src/rt_workgroup.rs)
- [crates/voxid-cli/src/daemon_cmd.rs](../../crates/voxid-cli/src/daemon_cmd.rs)
- [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
- [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml)
