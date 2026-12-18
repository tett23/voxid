# ADR 0121: Windows および Linux の仮想および物理入出力デバイスの CI 検証

Status: accepted

## 文脈

`voxid` は macOS に加えて Linux と Windows でも仮想および物理の入出力オーディオデバイスを扱う設計を採っている。
[ADR 0107](0107-sync-virtual-devices-linux-and-windows-ci.md) は `PipeWireBackend` と `WindowsVirtualAudioBackend` の同期経路、および `windows-test` CI ジョブを追加した。

しかし現状の CI（`.github/workflows/ci.yml`）では、Linux（`ubuntu-latest`）と Windows（`windows-latest`）のいずれにおいても、実 OS オーディオ環境を使った入出力デバイスの列挙、仮想デバイスの同期、および音声 I/O プローブの検証が不足している。
そのため本 ADR では、両プラットフォームの CI ランナーで仮想および物理の入出力デバイスを実際に検証する構成とテスト仕様を定める。

## 調査した事項

`HEAD`（`192e8b3`）の `.github/workflows/ci.yml`、バックエンド実装、およびデバイス列挙実装を調査し、以下の事実を確認した。

### 1. Linux（`ubuntu-latest`）CI と仮想および物理デバイス実装の現状

`.github/workflows/ci.yml` の `build-and-test` ジョブ（[ci.yml#L58-L77](../../.github/workflows/ci.yml#L58-L77)）は `ubuntu-latest` 上で `cargo test --workspace` を実行するが、PulseAudio や PipeWire などのヘッドレスオーディオデーモンを起動するステップを持たない。
`crates/voxid/src/driver/inspect.rs` の `inspect_pipewire_status`（[inspect.rs#L579-L606](../../crates/voxid/src/driver/inspect.rs#L579-L606)）は `pw-cli info 0` を実行してデーモン接続を判定するため、デーモン未起動の CI コンテナでは常に `PipeWireStatus::Unreachable` になる。

仮想デバイス同期を担う `PipeWireBackend`（[crates/voxid-pipewire/src/lib.rs#L40-L192](../../crates/voxid-pipewire/src/lib.rs#L40-L192)）は `MemoryAudioBackend` と `HashMap<DeviceId, PipeWireNodeProperties>` を保持し、実デーモン登録はスタブ化されている。
`crates/voxid-pipewire/tests/adr0107_pipewire_virtual_devices.rs`（[adr0107_pipewire_virtual_devices.rs#L123-L151](../../crates/voxid-pipewire/tests/adr0107_pipewire_virtual_devices.rs#L123-L151)）は縮退モードのテストのみを行い、実デーモン接続状態での仮想入出力同期を検証していない。

物理デバイス列挙を担う `NativeAudioSourceCatalog::snapshot`（[crates/voxid/src/catalog.rs#L233-L251](../../crates/voxid/src/catalog.rs#L233-L251)）の Linux 実装 `linux::enumerate_catalog`（[catalog.rs#L650-L672](../../crates/voxid/src/catalog.rs#L650-L672)）は、`pw-dump` を実行して出力を破棄し、空の `physical_inputs` と `physical_outputs` を返す。
さらに `PlatformAudioIoDriver::start_with_config_recoverable`（[crates/voxid/src/io.rs#L838-L972](../../crates/voxid/src/io.rs#L838-L972)）は非 macOS 環境で常に `TimerFallback`（`TimerThread`）へフォールバックし、Linux 実機デバイスへの入出力ストリームを開かない。

### 2. Windows（`windows-latest`）CI と仮想および物理デバイス実装の現状

`.github/workflows/ci.yml` の `windows-test` ジョブ（[ci.yml#L129-L144](../../.github/workflows/ci.yml#L129-L144)）は `windows-latest` 上で `cargo check -p voxid -p voxid-cli` と `cargo test -p voxid -p voxid-cli` を実行する。

仮想デバイス同期を担う `WindowsVirtualAudioBackend`（[crates/voxid/src/backend/windows.rs#L153-L335](../../crates/voxid/src/backend/windows.rs#L153-L335)）は `DEFAULT_WINDOWS_SHM_NAME`（`Local\voxid-shm-v1`）で Win32 名前付き共有メモリを作成する。
しかし `crates/voxid/tests/adr0107_windows_virtual_devices.rs`（[adr0107_windows_virtual_devices.rs#L48-L120](../../crates/voxid/tests/adr0107_windows_virtual_devices.rs#L48-L120)）はテスト固有のマッピング名（`with_mapping_name`）のみを検証し、`open_default()`（`Local\voxid-shm-v1`）を介した `AudioEngineRuntime` や `voxid` CLI との結合動作を検証していない。

物理デバイス列挙について、`NativeAudioSourceCatalog::snapshot`（[catalog.rs#L246-L249](../../crates/voxid/src/catalog.rs#L246-L249)）の Windows 経路は `CatalogSnapshot::default()` を返すだけであり、WASAPI（`IMMDeviceEnumerator`）や `cpal` によるデバイス列挙が未実装である。
加えて `crates/voxid-cli/src/engine_cmd.rs` の `run_daemon`（[engine_cmd.rs#L96](../../crates/voxid-cli/src/engine_cmd.rs#L96)）は `#[cfg(all(unix, not(target_arch = "wasm32")))]` に制限されており、Windows の `voxid` CLI には OS デバイスを探索する経路が存在しない。

### 3. テストスキップ禁止と文書変更時の CI スキップ規則

`docs/budgets.md`（[budgets.md#L8](../../docs/budgets.md#L8)）と [ADR 0079](0079-zero-skipped-tests-budget.md) は、ワークスペース全体で `#[ignore]` およびスキップされたテストを 0 件に保つことを定めている。
また `.github/workflows/ci.yml` の `changes` ジョブ（[ci.yml#L10-L40](../../.github/workflows/ci.yml#L10-L40)）は `docs_only == 'true'` の場合に `build-and-test` と `windows-test` をスキップし、`adr` ジョブと `ci` 集約ジョブ（[ci.yml#L146-L178](../../.github/workflows/ci.yml#L146-L178)）のみを通す規則を維持している。

## 実装すること

### 1. OS の物理および仮想デバイス列挙と CLI デバイス探索の整備

`crates/voxid/src/catalog.rs` の `NativeAudioSourceCatalog` に Linux 実装と Windows 実装を追加する。
Linux では `pw-dump` の JSON 出力（利用不可時は `pactl list sources` および `pactl list sinks` の出力）を解析し、OS が認識する入力デバイス（`Audio/Source`）と出力デバイス（`Audio/Sink`）を `CatalogSnapshot` に格納する。
Windows では Win32 WASAPI（`IMMDeviceEnumerator`、または `cpal` の WASAPI ホスト）を用いて録音エンドポイントと再生エンドポイントを列挙し、`physical_inputs` と `physical_outputs`、および各デバイスのチャネル数とサンプルレートを `CatalogSnapshot` に格納する。

`crates/voxid-cli` に OS の物理および仮想デバイスを探索して一覧表示する `voxid devices discover` サブコマンドを追加する。
`voxid devices discover` は `NativeAudioSourceCatalog::snapshot()` と設定済みの仮想デバイス状態（`Local\voxid-shm-v1` または `PipeWireBackend`）を参照し、入力デバイスと出力デバイスを標準出力へ返す。

### 2. Linux（`ubuntu-latest`）CI でのヘッドレスオーディオデーモン起動と検証

`.github/workflows/ci.yml` の `build-and-test` ジョブ（`ubuntu-latest`）に、テスト実行前のヘッドレスオーディオ環境構築ステップを追加する。
このステップでは `pulseaudio` と `pulseaudio-utils`（または `pipewire`、`pipewire-pulse`、`wireplumber`、`pipewire-bin`）を導入し、ヘッドレス環境でデーモンを起動したうえで `pactl load-module module-null-sink` および `pactl load-module module-virtual-source` により仮想的な物理入力デバイスと物理出力デバイスを作成する。

同じ `build-and-test` ジョブ内で `cargo test --workspace` を実行し、以下の結合テストをスキップなしで通過させる。
- ヘッドレスオーディオデーモンが稼働する状態で `NativeAudioSourceCatalog` が作成した入力デバイスと出力デバイスの双方を検出すること。
- `AudioEngineRuntime` と `PipeWireBackend::open_default()` を接続した仮想入出力の作成、リネーム、有効状態切り替え、および削除が成功すること。
- `voxid devices discover` が入力デバイスと出力デバイスを非エラーで出力し、ヘッドレス環境でエンジンループバック（`MemoryIoDriver` および `PlatformAudioIoDriver` のプローブ）が異常終了しないこと。

### 3. Windows（`windows-latest`）CI での WASAPI 列挙、共有メモリ同期、および CLI 検証

`.github/workflows/ci.yml` の `windows-test` ジョブ（`windows-latest`）では `cargo test -p voxid -p voxid-cli` を実行し、`0 skipped`（`0 ignored`）を維持したまま以下の結合テストを通過させる。
- `NativeAudioSourceCatalog` が Windows 上で WASAPI（または `cpal`）デバイス列挙を呼び出し、パニックや未実装フォールバックを起こさず `CatalogCapabilities` の `supports_physical_inputs` と `supports_physical_outputs` を `true` として返すこと。
- `WindowsVirtualAudioBackend::open_default()` が `Local\voxid-shm-v1` を開き、`AudioEngineRuntime` との結合で仮想入力および仮想出力の追加、リネーム、有効化/無効化、削除を共有メモリヘッダとスロットへ同期すること。
- `voxid devices discover` が Windows 上で終了コード 0 で完了し、検出されたデバイス情報または仮想デバイス状態を出力すること。

### 4. テストスキップ禁止と `docs-ci` 規則の維持

Linux および Windows の新規結合テストには `#[ignore]` を一切付けず、CI ランナーに実機ハードウェアが無い環境でも決定論的に成功する構成（Linux はヘッドレス仮想シンク/ソース、Windows は WASAPI 列挙 API 呼び出しと `Local\voxid-shm-v1` 共有メモリ）を採る。
`.github/workflows/ci.yml` の `build-and-test` と `windows-test` は引き続き `needs: changes` と `if: needs.changes.outputs.docs_only != 'true'` を保持し、文書のみの変更時には実行をスキップする。

## 実装しないこと

- Windows WDK カーネル空間仮想オーディオドライバの新規実装およびドライバ署名。
- GitHub Actions ランナーへの有償またはカーネルドライバ導入を伴う仮想オーディオケーブルのインストール。
- `voxid` 本番音声処理経路における 48 kHz ステレオ以外のフォーマット拡張。

## CLI の呼び出しとヘルプ

`voxid devices discover` サブコマンドを追加し、OS 上で検出可能な入出力デバイスおよびバックエンド状態を表示する。

```text
Usage: voxid devices discover [OPTIONS]

Options:
      --json  Emit discovered devices as JSON
  -h, --help  Print help
```

`voxid devices discover --help` は上のヘルプ文面を出力し、`voxid devices discover --json` は `CatalogSnapshot` と仮想バックエンド状態を JSON で出力する。

## 不変条件

- `I1`: Linux でヘッドレス PulseAudio または PipeWire デーモンに `module-null-sink` と `module-virtual-source` が読み込まれているとき、`NativeAudioSourceCatalog::snapshot()` は空でない `physical_inputs` と `physical_outputs` を返し、`supports_physical_inputs` と `supports_physical_outputs` はともに `true` である。
- `I2`: Windows で `NativeAudioSourceCatalog::snapshot()` を呼び出したとき、パニックや IPC エラーを起こさずに `Ok(snapshot)` を返し、`snapshot.capabilities.supports_physical_inputs` と `snapshot.capabilities.supports_physical_outputs` はともに `true` である。
- `I3`: `WindowsVirtualAudioBackend::open_default()` は Win32 名前付き共有メモリ `Local\voxid-shm-v1` を通じて仮想入力と仮想出力の追加、リネーム、有効化/無効化、削除を同期し、スロット状態の読み出し結果が直前の操作と一致する。
- `I4`: Linux と Windows の CI テストスイートにおいて、`#[ignore]` およびスキップされたテスト件数は常に 0 件であり、文書のみの変更（`docs_only == 'true'`）では `build-and-test` と `windows-test` は実行されない。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| Linux ヘッドレス環境でシンク 0 件かつソース 0 件 | `NativeAudioSourceCatalog::snapshot()` がエラーにならず空配列を返す | I1 |
| Linux ヘッドレス環境で `module-null-sink` 1 件と `module-virtual-source` 1 件を作成 | `physical_outputs` と `physical_inputs` に各 1 件以上が含まれる | I1 |
| Windows CI 環境で `NativeAudioSourceCatalog::snapshot()` を実行 | `Ok(snapshot)` を返し、`supports_physical_inputs` と `supports_physical_outputs` が `true` になる | I2 |
| `WindowsVirtualAudioBackend::open_default()` で仮想入力 1 件と仮想出力 1 件を追加、リネーム、削除 | `Local\voxid-shm-v1` スロットの `peer_alive`、`active`、および表示名が一致する | I3 |
| 文書ファイルのみを変更した PR で CI を実行 | `changes` が `docs_only=true` を出力し、`build-and-test` と `windows-test` がスキップされる | I4 |

## 受けいれ条件

- `A1`: `ubuntu-latest` の `build-and-test` ジョブでヘッドレスオーディオデーモン（`module-null-sink` と `module-virtual-source`）が起動し、`cargo test --workspace` が `0 ignored` で全件成功すること。
- `A2`: `windows-latest` の `windows-test` ジョブで WASAPI デバイス列挙、`WindowsVirtualAudioBackend`（`Local\voxid-shm-v1`）同期、および `voxid devices discover` の結合テストが `0 ignored` で全件成功すること。
- `A3`: `voxid devices discover` および `voxid devices discover --json` が Linux と Windows の双方で終了コード 0 で動作し、検出結果を出力すること。
- `A4`: `.github/workflows/ci.yml` の `docs_only == 'true'` 判定が維持され、文書変更のみの PR では `build-and-test` と `windows-test` がスキップされ、`adr` と `ci` が成功すること。

## テスト設計

不変条件 `I1` から `I4` および受けいれ条件 `A1` から `A4` は、CI 上で実行可能な自動テストとして実装する。

- `adr0121_i1_linux_headless_catalog_enumerates_virtual_sink_and_source`（`crates/voxid/tests/`、`#[cfg(target_os = "linux")]`）: Linux ヘッドレス環境で `NativeAudioSourceCatalog::snapshot()` が `module-null-sink` と `module-virtual-source` に対応する入力および出力デバイスを列挙することを検証する。
- `adr0121_i2_windows_wasapi_catalog_enumerates_without_panic`（`crates/voxid/tests/`、`#[cfg(target_os = "windows")]`）: Windows 環境で `NativeAudioSourceCatalog::snapshot()` が `Ok` を返し、WASAPI 列挙能力フラグが有効であることを検証する。
- `adr0121_i3_windows_default_shm_runtime_sync`（`crates/voxid/tests/`、`#[cfg(target_os = "windows")]`）: `WindowsVirtualAudioBackend::open_default()`（`Local\voxid-shm-v1`）を `AudioEngineRuntime` へ接続し、仮想入出力の追加、リネーム、有効化/無効化、削除、およびスロット読み出しを検証する。
- `adr0121_a3_cli_devices_discover_reports_os_and_virtual_devices`（`crates/voxid-cli/tests/`）: `voxid devices discover` および `voxid devices discover --json` が終了コード 0 で有効な出力を返すことを検証する。
- `adr0121_i4_a1_a2_a4_ci_workflow_audio_verification_and_zero_skips`（`crates/voxid/tests/`）: `.github/workflows/ci.yml` に Linux ヘッドレスオーディオ起動ステップと `windows-test` 実行ステップがあり、`docs_only != 'true'` 条件および `#[ignore]` 0 件制約が保たれていることを検証する。

## トレードオフ

- Linux CI で `pipewire-rs` の完全なカーネルおよびデーモン連携を待たずに `pulseaudio`（または `pipewire-pulse`）の `module-null-sink` と `module-virtual-source` を使って検証する構成は、PipeWire ネイティブの低遅延プロトコル固有の不具合を直接検出できない弱点がある。しかし、ヘッドレスコンテナ上で再現性高く入出力デバイスの列挙と CLI およびエンジン経路を継続検証できる利点が上回る。
- Windows CI（`windows-latest`）には物理サウンドカードや仮想オーディオドライバが存在しないため、`NativeAudioSourceCatalog` は物理エンドポイント数が 0 件の環境でも正常終了することを許容する設計を採る。仮想入出力の同期自体は `Local\voxid-shm-v1` 名前付き共有メモリで完全に検証できるため、ドライバ未導入環境でも CI の決定論性と `0 skipped` 制約を両立できる。

## 参考文献

- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0079: テストスキップ数 0 件の予算](0079-zero-skipped-tests-budget.md)
- [ADR 0107: Linux および Windows 向け仮想入出力デバイスの同期統合および CI 検査](0107-sync-virtual-devices-linux-and-windows-ci.md)
- PulseAudio Modules Documentation (`module-null-sink`, `module-virtual-source`), https://www.freedesktop.org/wiki/Software/PulseAudio/Documentation/User/Modules/
- Microsoft Learn, `IMMDeviceEnumerator` interface (WASAPI), https://learn.microsoft.com/en-us/windows/win32/api/mmdeviceapi/nn-mmdeviceapi-immdeviceenumerator
