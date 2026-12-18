# ADR 0107: Linux および Windows 向け仮想入出力デバイスの同期統合および CI 検査

Status: accepted

## 文脈

`voxid` は仮想入力デバイス（`InputSourceKind::Virtual`）と仮想出力デバイス（`OutputTargetKind::Virtual`）を OS 側の仮想オーディオデバイスとして公開し、OBS Studio などの外部アプリケーションと音声を入出力する設計を採っている。
[ADR 0002](0002-virtual-audio-device-backend.md) は `AudioBackend` トレイトによるプラットフォーム抽象化と Linux 向け `PipeWireBackend` を定め、[ADR 0050](0050-sync-virtual-device-name-to-os.md) は `AudioBackend::rename_device` による仮想デバイス名の OS 同期を定めた。

しかし現状では、エンジン起動時に仮想デバイスバックエンドを接続する処理がプロダクション経路に存在しない。
さらに、Linux 向け `voxid-pipewire` はエンジンおよび GUI クレートから参照されておらず、Windows 向けには `AudioBackend` 実装自体と CI 上での自動検査が存在しない。

そのため本 ADR では、Linux（PipeWire）および Windows の双方で仮想入出力デバイスの作成、削除、名前変更、および有効状態の同期を `AudioBackend` インタフェースで統一し、さらに Linux と Windows の CI ジョブでその同期動作を自動検査する仕様を定める。

## 調査した事項

`main`（コミット `dec6562`）の `voxid`、`voxid-pipewire`、`voxid-gui`、`voxid-cli`、および `.github/workflows/ci.yml` を調査し、以下の事実を確認した。

### 1. エンジン、GUI、および CLI のバックエンド接続経路

- `AudioEngineRuntime::new_in_process`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L266)）は `virtual_backend: None` で初期化される。
- `sync_virtual_device_names_to_backend`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L647-L729)）は `self.virtual_backend.is_none()` の場合に即座にリターンし、`attach_virtual_backend`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L612-L617)）が呼ばれたときのみ `add_device`、`rename_device`、および `remove_device` を呼び出す。なお、既存デバイスの `enabled` 変更を `set_device_enabled` へ同期する処理は含まれていない。
- `GuiEngineBridge::startup`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L303)）および `voxid run` の `run_daemon`（[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L93)）のいずれも、`attach_virtual_backend` を呼び出していない。呼び出し箇所は結合テスト（[crates/voxid/tests/adr0050_virtual_device_name_sync.rs](../../crates/voxid/tests/adr0050_virtual_device_name_sync.rs#L74)）のみに存在する。

### 2. Linux PipeWire バックエンド（`crates/voxid-pipewire/`）の現状

- `crates/voxid-pipewire/src/lib.rs`（[crates/voxid-pipewire/src/lib.rs#L8-L143](../../crates/voxid-pipewire/src/lib.rs#L8-L143)）は `#[cfg(target_os = "linux")]` 配下に `linux::PipeWireBackend` を定義し、`AudioBackend` トレイトを実装している。
- `PipeWireBackend` は内部に `MemoryAudioBackend` と `HashMap<DeviceId, PipeWireNodeProperties>` を保持し、仮想入力を `Audio/Source`、仮想出力を `Audio/Sink` に割り当て、`node.description` と `node.nick` を管理する。
- 一方で、`pipewire-rs` による実デーモン登録はスタブ化されており（[crates/voxid-pipewire/src/lib.rs#L6](../../crates/voxid-pipewire/src/lib.rs#L6)）、`crates/voxid-gui/Cargo.toml` および `crates/voxid-cli/Cargo.toml` に `voxid-pipewire` への依存関係が存在しない。

### 3. Windows 向け仮想デバイスと起動経路の現状

- `crates/voxid/src/backend/` には `memory.rs`、`ring.rs`、`shm.rs`、`web_audio.rs` のみが存在し、Windows 用の仮想デバイスバックエンドは存在しない。`ShmArena`（[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs)）は `#[cfg(unix)]` に限定されている。
- `Platform` 列挙型（[crates/voxid/src/driver/mod.rs#L53-L86](../../crates/voxid/src/driver/mod.rs#L53-L86)）は `MacOs`、`Linux`、および `Other` のみを持ち、Windows を表すバリアントを持たない。
- `GuiEngineBridge::startup`（[crates/voxid-gui/src/bridge.rs#L302-L303](../../crates/voxid-gui/src/bridge.rs#L302-L303)）および `run_daemon`（[crates/voxid-cli/src/engine_cmd.rs#L92-L93](../../crates/voxid-cli/src/engine_cmd.rs#L92-L93)）は `#[cfg(all(unix, not(target_family = "wasm")))]` または `#[cfg(all(unix, not(target_arch = "wasm32")))]` で制限されている。そのため、`crates/voxid-gui/src/app.rs`（[crates/voxid-gui/src/app.rs#L1272-L1296](../../crates/voxid-gui/src/app.rs#L1272-L1296)）は Windows ビルド時に `GuiEngineBridge::new_wasm` 経路へフォールバックし、`voxid run`（[crates/voxid-cli/src/engine_cmd.rs#L725-L728](../../crates/voxid-cli/src/engine_cmd.rs#L725-L728)）は未対応エラーを返す。

### 4. CI ワークフロー（`.github/workflows/ci.yml`）の現状

- `.github/workflows/ci.yml`（[.github/workflows/ci.yml#L9-L158](../../.github/workflows/ci.yml#L9-L158)）の `build-and-test`、`wasm-web`、`wasi-test` はすべて `ubuntu-latest` 上で実行されており、`windows-latest` のテストジョブが存在しない。
- `changes` ジョブは `scripts/ci-docs-only.sh` で `docs_only` を判定し、文書のみ変更時は `build-and-test`、`wasm-web`、`wasi-test` をスキップして `adr` ジョブのみを実行する。

## 実装すること

### 1. エンジン同期処理の補完と起動経路でのバックエンド接続

`AudioEngineRuntime::sync_virtual_device_names_to_backend`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L647-L729)）を更新し、既存デバイスの名前同期に加えて `backend.set_device_enabled(dev_id, enabled)` による有効状態の同期も実行する。
名前変更または有効状態の同期が失敗した場合は、[ADR 0050](0050-sync-virtual-device-name-to-os.md) `I3` に従い `backend_warnings` へ警告を追加してエンジン動作を継続する。

`crates/voxid-gui/Cargo.toml` および `crates/voxid-cli/Cargo.toml` の `[target.'cfg(target_os = "linux")'.dependencies]` に `voxid-pipewire` を追加する。
`GuiEngineBridge::startup`（`EmbeddedInGui` 経路）および `run_daemon`（`HeadlessDaemon` 経路）は、対象プラットフォームに応じた仮想デバイスバックエンドを生成し、`runtime.attach_virtual_backend(...)` を呼び出す。

### 2. Linux PipeWire バックエンド（`voxid-pipewire`）の統合と縮退動作

`PipeWireBackend`（[crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs)）に `open_default() -> (Self, Option<String>)` コンストラクタを追加する。
`open_default` は実行環境の PipeWire デーモン接続状態（ソケットやデーモン稼働状況）を確認し、接続可能な場合は実ノード同期モードで起動し、PipeWire デーモンが未起動または利用不可の環境（CI コンテナや最小構成環境を含む）では非致命の縮退モードで `MemoryAudioBackend` スロット管理のみを継続し、警告メッセージを返す。

`PipeWireBackend` は `add_device`、`remove_device`、`rename_device`、および `set_device_enabled` の各操作において、内部スロットと `PipeWireNodeProperties`（`Audio/Source` および `Audio/Sink`、`node.description`、`node.nick`）を一貫して更新する。
実デーモン接続が有効な場合は非リアルタイム制御スレッドから仮想ノードの作成、破棄、およびプロパティ更新（動的更新非対応時は `stable_node_id` を維持した再登録）を行い、リアルタイムコールバック `process_audio_block` はロックおよびヒープ確保を行わない。

### 3. Windows 仮想デバイスバックエンドと非 Unix 起動経路の整備

[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) の `Platform` 列挙型に `Windows` バリアントを追加し、`Platform::current()` が `#[cfg(target_os = "windows")]` で `Platform::Windows` を返すようにする。

`crates/voxid/src/backend/windows.rs`（`#[cfg(target_os = "windows")]`）を新設し、`AudioBackend` トレイトを実装する `WindowsVirtualAudioBackend` を定義する。
`WindowsVirtualAudioBackend` は Windows 名前付き共有メモリ（`CreateFileMappingW` / `MapViewOfFile` による `Local\voxid-shm-v1` またはテスト用の任意名）を用いて、32 入力 / 32 出力スロットの世代番号、存在フラグ、有効状態、および UTF-8 表示名を同期および永続化する。
仮想オーディオドライバがシステムに未導入の環境や名前付き共有メモリの作成に失敗した環境では、`open_default()` は非致命の縮退モード（インメモリスロットのみ）で初期化を完了し、呼び出し元へ警告を返す。

`AudioEngineRuntime::new_in_process` および `attach_virtual_backend` は、macOS、Linux、Windows で共通に動作させる。
あわせて、`GuiEngineBridge` および `voxid run` が Windows でも `EmbeddedInGui` 経路と `WindowsVirtualAudioBackend` 接続を利用できるよう、非 Unix 向けの起動経路の制約（`app.rs` の `new_wasm` フォールバック）を段階的に解消するか、少なくとも `WindowsVirtualAudioBackend` を接続する共通ヘルパーを通じて一貫したデバイス同期を行えるようにする。

### 4. Linux および Windows の CI 検査追加（`.github/workflows/ci.yml`）

`.github/workflows/ci.yml` の `build-and-test`（`ubuntu-latest`）に加え、`windows-test` ジョブ（`runs-on: windows-latest`）を追加する。
`windows-test` ジョブは `needs: changes` と `if: needs.changes.outputs.docs_only != 'true'` を持ち、文書のみの変更時には従来どおりスキップされる。

`ubuntu-latest` の `build-and-test` では `cargo test --workspace` を実行し、`voxid-pipewire` および `voxid` の仮想入出力作成、削除、リネーム同期テストを自動検証する。
`windows-latest` の `windows-test` では `cargo test -p voxid -p voxid-cli`（およびワークスペースのビルド検査）を実行し、`WindowsVirtualAudioBackend` と `AudioEngineRuntime` による仮想入出力の作成、削除、リネーム、およびドライバ未導入時の縮退動作を自動検証する。
さらに、`ci` 集約ジョブの `needs` と判定ロジックに `windows-test` を追加する。

## 実装しないこと

- Windows 向け WDK カーネル空間ドライバ本体および EV コード署名の実装（[ADR 0002](0002-virtual-audio-device-backend.md) の方針を引き継ぐ）。
- macOS CoreAudio HAL ドライバ（`Voxid.driver`）側のプロパティ拡張（別提案で扱う）。
- 48 kHz ステレオ以外のフォーマット公開およびハードウェアボリュームコントロールの追加。

## 型とデータ構造

[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs) の `Platform` に `Windows` を追加する。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Linux,
    Windows,
    Other,
}
```

[crates/voxid/src/backend/windows.rs](../../crates/voxid/src/backend/windows.rs) に追加する `WindowsVirtualAudioBackend` の基本構造は以下のとおりである。

```rust
#[cfg(target_os = "windows")]
pub struct WindowsVirtualAudioBackend {
    inner: MemoryAudioBackend,
    driver_attached: bool,
    mapping_name: String,
    slots: [Option<(DeviceDirection, DeviceId)>; SHM_ARENA_TOTAL_SLOTS],
}
```

`WindowsVirtualAudioBackend` は `open_default() -> (Self, Option<String>)` およびテスト用の一意なマッピング名を指定できる `with_mapping_name(name: impl Into<String>) -> Result<Self, AudioBackendError>` を備える。

## 不変条件

- `I1`: `PipeWireBackend` および `WindowsVirtualAudioBackend` に仮想入力または仮想出力を追加、リネーム、有効化/無効化、または削除したとき、`list_devices()` と `device_state()`、およびバックエンド内部のノードメタデータまたは共有スロット状態が直後の操作結果と一致する。
- `I2`: `AudioEngineRuntime` に `PipeWireBackend`（Linux）または `WindowsVirtualAudioBackend`（Windows）を `attach_virtual_backend` で接続した状態で `reload_config` により `Virtual` デバイスの追加、リネーム、有効/無効切り替え、削除を行ったとき、バックエンド側のデバイス一覧と表示名が設定と一致し、既存デバイスの `DeviceId` は不変に保たれる。
- `I3`: PipeWire デーモンが利用できない Linux 環境、または Windows 仮想ドライバが未導入の Windows 環境で `open_default()` を呼んだ場合でも、パニックや起動失敗にならず縮退モードで `AudioBackend` が初期化され、警告が返される。
- `I4`: `PipeWireBackend::process_audio_block` および `WindowsVirtualAudioBackend` のリアルタイム音声処理経路は、ヒープメモリの確保、解放、およびブロッキング I/O を行わない。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 仮想デバイスが 0 件の初期設定で起動 | `list_devices()` が空配列を返し、警告なく初期化する | I1, I2 |
| 仮想入力 1 件と仮想出力 1 件を追加し、その後リネーム | Linux では `Audio/Source` と `Audio/Sink` の `node.description` が更新され、Windows では対応スロットの表示名が更新され、`DeviceId` が維持される | I1, I2 |
| 入力 32 件と出力 32 件の上限に達した状態で 33 件目を追加 | `AudioBackendError::CapacityExceeded` を返し、既存 64 件の状態を破壊しない | I1 |
| 128 バイトを超える UTF-8 デバイス名を指定 | マルチバイト文字の境界を壊さずに 128 バイト以内へ切り詰めて同期する | I1, I2 |
| PipeWire デーモン未接続または Windows ドライバ未導入で `open_default()` を実行 | 縮退モードで `AudioBackend` を返し、警告メッセージを 1 件出力し、以降の追加、リネーム、および削除が成功する | I1, I3 |

## 受けいれ条件

- `A1`: Linux（`ubuntu-latest`）の `cargo test --workspace` で、`AudioEngineRuntime` と `PipeWireBackend` を接続した仮想入出力の作成、リネーム、有効無効切り替え、削除、および縮退起動がすべて成功すること。
- `A2`: Windows（`windows-latest`）の `cargo test -p voxid -p voxid-cli` で、`AudioEngineRuntime` と `WindowsVirtualAudioBackend` を接続した仮想入出力の作成、リネーム、有効無効切り替え、削除、およびドライバ未導入時の縮退起動がすべて成功すること。
- `A3`: `.github/workflows/ci.yml` に `windows-test` ジョブが追加され、コード変更時は `build-and-test`（Linux）と `windows-test`（Windows）の双方が実行され、文書のみ変更時は `docs_only == 'true'` により双方ともスキップされること。

## テスト設計

不変条件 `I1` から `I4` および受けいれ条件 `A1` から `A3` は、CI 上で実行可能な自動テストとして実装する。

- `adr0107_i1_i2_pipewire_runtime_sync_add_rename_enable_remove`（`crates/voxid-pipewire/tests/`、`#[cfg(target_os = "linux")]`）: `AudioEngineRuntime` に `PipeWireBackend` を接続し、`InputSourceKind::Virtual` と `OutputTargetKind::Virtual` の追加、リネーム、有効/無効切り替え、削除を行い、`node_properties` と `virtual_backend_devices` が一致し `DeviceId` が維持されることを検証する。
- `adr0107_i3_pipewire_degrades_gracefully_without_daemon`（`crates/voxid-pipewire/tests/`、`#[cfg(target_os = "linux")]`）: PipeWire デーモンに接続できない環境で `PipeWireBackend::open_default()` が縮退モードで成功し、警告を返しつつ基本操作が動作することを検証する。
- `adr0107_i1_i2_windows_backend_runtime_sync_add_rename_enable_remove`（`crates/voxid/tests/`、`#[cfg(target_os = "windows")]`）: `AudioEngineRuntime` に `WindowsVirtualAudioBackend` を接続し、仮想入出力の追加、リネーム、有効/無効切り替え、削除、および 128 バイト UTF-8 境界切り詰めを検証する。
- `adr0107_i3_windows_backend_degrades_gracefully_without_driver`（`crates/voxid/tests/`、`#[cfg(target_os = "windows")]`）: Windows 仮想ドライバ未導入環境で `WindowsVirtualAudioBackend::open_default()` が縮退モードで起動し、非致命の警告を返すことを検証する。
- `adr0107_a3_ci_workflow_validates_linux_and_windows_and_respects_docs_only`（`.github/workflows/ci.yml` の検査）: `.github/workflows/ci.yml` に `windows-test`（`runs-on: windows-latest`）が存在し、`docs_only != 'true'` 条件と `ci` 集約ジョブへの統合が設定されていることを CI 実行で確認する。

## トレードオフ

- Windows 版について、WDK カーネルドライバの実装を待たずに `WindowsVirtualAudioBackend`（名前付き共有メモリ同期と縮退モード）および `windows-latest` CI 検査を先行導入する設計は、ドライバ未導入の Windows 実機環境では外部アプリ（OBS Studio 等）へ仮想デバイスを直接公開できない制約を残す。しかし、Linux と Windows で共通の `AudioBackend` 契約とエンジン同期経路を先に確立し CI で回帰を継続検査できるため、将来の Windows 仮想ドライバ接続時の手戻りを抑えられる。
- `PipeWireBackend::open_default()` がデーモン未起動時に縮退モードへフォールバックする設計は、PipeWire 未構成のヘッドレス環境や CI コンテナでもテストと起動を継続できる利点がある一方、利用者がデーモン停止に気づきにくくなるため、`backend_warnings` を通じて GUI および CLI へ明示的に警告を通知する。

## 参考文献

- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0050: 仮想入出力デバイス名の OS（CoreAudio HAL / PipeWire）同期](0050-sync-virtual-device-name-to-os.md)
- PipeWire Documentation, Creating a PipeWire module / virtual node, https://docs.pipewire.org/
- Microsoft Learn, Creating Named Shared Memory (`CreateFileMappingW`), https://learn.microsoft.com/en-us/windows/win32/memory/creating-named-shared-memory
