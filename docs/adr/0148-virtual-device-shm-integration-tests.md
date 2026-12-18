# ADR 0148: 仮想デバイス SHM パイプラインの結合と回帰テスト整備

Status: accepted-pending

## 文脈

macOS 上で `voxid-gui` を起動しても仮想入出力デバイスが OS の CoreAudio と `voxid devices discover` に現れない不具合が、[原因調査の記録](../research/2026-12-18-virtual-device-not-exposed-to-os.md)で明らかになった。
この不具合は、`voxid-gui` の SHM 隔離誤判定、`voxid devices discover` による SHM のゼロ初期化と `peer_alive` 上書き、および SIP 配下のファイルフォールバック不能の 3 点が重なって生じていた。

既存のテストでは各クレートが個別の SHM 経路や一時ファイルを前提にしており、本番と同じ起動条件での経路結合が検証されていなかった。
たとえば [adr0121_cli_devices_discover.rs](../../crates/voxid-cli/tests/adr0121_cli_devices_discover.rs#L24-L44) は空の `VOXID_TEST_SHM_FILE` に対して `voxid devices discover` を実行するだけであり、既存の稼働中 SHM が破壊されないことを確かめていない。
同様に [adr0050_hal_name_sync.rs](../../crates/voxid-hal-driver/tests/adr0050_hal_name_sync.rs#L133-L148) は `MacOsShmAudioBackend::open_named` と `set_monitored_shm_name` を用いてリネームを検証するにとどまり、本番の統一 SHM 経路を介した仮想デバイスの初期公開と属性読み取りを結合で検証していない。

そのため、`voxid-gui`、`voxid`、`voxid-cli`、`voxid-hal-driver` をまたぐ仮想デバイス SHM パイプライン全体について、同じ退行を防ぐ結合と回帰のテストを整備する。

## 調査した事項

コードベースと実機調査の記録を照合し、既存実装とテストの空白を次のとおり確認した。

- `default_runtime_dir()`（[lock.rs](../../crates/voxid/src/engine/lock.rs#L19-L36)）は macOS で `$TMPDIR/voxid-<uid>` を返すため、本番起動時の `runtime_dir` も `std::env::temp_dir()` 配下になる。
- `GuiEngineBridge::startup`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L347-L433)）は `cfg!(test) || runtime_dir.starts_with(std::env::temp_dir()) || runtime_dir.starts_with("/tmp")` で隔離 SHM を選んでおり、`$TMPDIR` を使う本番経路とテスト隔離経路を区別できていない。
- `voxid devices discover`（[main.rs](../../crates/voxid-cli/src/main.rs#L964-L985)）は `VOXID_TEST_SHM_FILE` 未設定時に `MacOsShmAudioBackend::open_default()` を呼んでおり、検査対象として開いた SHM の初期化と `Drop` 時の `peer_alive` 更新が既存セッションへ影響する経路になっていた。
- `try_open_shm_arena`（[macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L964-L977)）は `SHM_FILE_FALLBACK_PATH`（`/Library/Preferences/Audio/Data/voxid-shm-v1`）を先に試す構成だが、macOS の SIP により非特権プロセスはそのファイルを作成できず、実効 IPC 経路は POSIX SHM（またはテスト指定経路）のみである。

## 実装すること

仮想デバイス SHM パイプラインの結合と回帰のテストとして、次の 3 本のテスト群を追加する。

1. **本番経路ルーティングテスト（`voxid-gui`）**: `default_runtime_dir()` が返す形式の `$TMPDIR/voxid-<uid>` を `runtime_dir` として `GuiEngineBridge::startup` を起動したとき、隔離ファイル `<runtime_dir>/voxid-shm-v1` ではなく正規の SHM 経路が選ばれること、および `VOXID_TEST_SHM_FILE` 指定時にはそのファイルへ隔離されることを検証する。
2. **非破壊 CLI ディスカバリテスト（`voxid-cli`）**: `peer_alive == true` かつ仮想デバイスが登録済みの SHM に対して `voxid devices discover` と `voxid devices discover --json` を実行し、実行後も `peer_alive == true` と全スロットが保持され、`virtual_backend.devices` に 1 件以上が報告されることを検証する。
3. **HAL ドライバ SHM ラウンドトリップテスト（`voxid-hal-driver`）**: `/Library/Preferences/Audio/Data/voxid-shm-v1` に依存せず、統一された SHM 経路へ書き込まれた仮想デバイス（`present == true`、スロット名、サンプルレート、チャンネル数）を `voxid-hal-driver` が正確に読み取ることを検証する。

## 実装しないこと

- テスト実行時に `/Library/Preferences/Audio/Data/` へファイルを作成するテストは実装しない。
- `sudo` 権限やシステム全体の `coreaudiod` 再起動を要求するテストを通常の `cargo test` へ組み込まない。
- 本番コードのルーティング修正、CLI の読み取り専用化、および統一 SHM 経路そのものの変更は関連する別 ADR の範囲とし、本 ADR ではそれらを検証するテスト設計と不変条件のみを定める。

## 不変条件

本 ADR で検証対象とする SHM パイプラインの不変条件を次のとおり定める。

- `I1`: `default_runtime_dir()` が返す形式の `$TMPDIR/voxid-<uid>` を `runtime_dir` として `GuiEngineBridge::startup` を起動したとき、`VOXID_TEST_SHM_FILE` が未設定であれば隔離ファイル `<runtime_dir>/voxid-shm-v1` ではなく正規の SHM 経路が選択される。
- `I2`: `peer_alive == true` かつ 1 台以上の仮想デバイスが登録された SHM に対して `voxid devices discover` を実行しても、`peer_alive` は `true` のまま保たれ、全スロットのデバイス情報が失われず、`virtual_backend.devices` の件数が 1 以上になる。
- `I3`: 統一された SHM 経路に書き込まれた仮想デバイスの `present == true`、スロット名、サンプルレート、チャンネル数は、`/Library/Preferences/Audio/Data/voxid-shm-v1` に依存せずに `voxid-hal-driver` から同じ値として読み取れる。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `runtime_dir = $TMPDIR/voxid-<uid>`、`VOXID_TEST_SHM_FILE` 未設定 | 正規の SHM 経路を選択し `<runtime_dir>/voxid-shm-v1` を作らない | `I1` |
| `runtime_dir = $TMPDIR/voxid-<uid>`、`VOXID_TEST_SHM_FILE = <一時ファイル>` | `<一時ファイル>` を選択しテスト間で隔離される | `I1` |
| 仮想デバイス 0 件（`peer_alive == true`）の SHM に対する `voxid devices discover` | `peer_alive == true` を保持し `virtual_backend.devices` は空配列になる | `I2` |
| 仮想デバイス 1 件以上（`peer_alive == true`）の SHM に対する `voxid devices discover` | `peer_alive == true` と全スロットを保持し `devices` が 1 件以上返る | `I2` |
| `present == false` のスロットのみを持つ SHM | `voxid-hal-driver` がそのスロットを仮想デバイスとして公開しない | `I3` |
| 統一 SHM 経路に `present == true` で書き込んだ仮想デバイス（48000Hz、2ch） | `voxid-hal-driver` がスロット名、サンプルレート、チャンネル数を一致して読み取る | `I3` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` の結合テストが、`$TMPDIR/voxid-<uid>` を `runtime_dir` に渡した条件で正規 SHM 経路の選択と `VOXID_TEST_SHM_FILE` によるテスト隔離を検証してパスする。
- `A2`: `crates/voxid-cli` の結合テストが、`peer_alive == true` かつ仮想デバイス登録済みの SHM に対する `voxid devices discover` および `--json` 実行で、`peer_alive == true` 維持、全スロット保持、および `devices.len() > 0` を検証してパスする。
- `A3`: `crates/voxid-hal-driver` の結合テストが、`/Library/Preferences/Audio/Data/voxid-shm-v1` が存在しない状態で統一 SHM 経路から仮想デバイスの `present == true`、スロット名、サンプルレート、チャンネル数を読み取れることを検証してパスする。
- `A4`: `cargo test --workspace` を実行し、追加したすべての結合と回帰のテストが非特権ユーザの macOS 環境および CI 環境でパスする。

## テスト設計

テストはクレート単位で分離し、相互の SHM 干渉を避けるためテストごとに一意な `VOXID_TEST_SHM_FILE` またはプロセス ID とテスト名を含む名前付き SHM を使う。

### 1. 本番経路ルーティングテスト（`crates/voxid-gui`）

テスト名には `adr0148_i1_a1_gui_bridge_tmpdir_runtime_uses_canonical_shm_unless_test_env_set` を付ける。
テストでは `$TMPDIR/voxid-<uid>-<pid>` の一時ディレクトリを `runtime_dir` として用意し、まず `VOXID_TEST_SHM_FILE` にテスト用一時パスを設定した状態で `GuiEngineBridge::startup` を起動し、設定先ファイルへ仮想デバイスが書き込まれることと `<runtime_dir>/voxid-shm-v1` が作られないことを確かめる。
あわせて本番判定ロジックの単体テスト `adr0148_i1_runtime_dir_under_tmpdir_does_not_force_isolated_shm` を置き、`$TMPDIR/voxid-501` 相当のパスを渡した経路解決が `runtime_dir.join("voxid-shm-v1")` を返さず正規 SHM 経路を返すことを検証する。

### 2. 非破壊 CLI ディスカバリテスト（`crates/voxid-cli`）

[adr0121_cli_devices_discover.rs](../../crates/voxid-cli/tests/adr0121_cli_devices_discover.rs) にテスト `adr0148_i2_a2_cli_devices_discover_preserves_live_shm_and_reports_devices` を追加する。
手順は次のとおりとする。

1. テストプロセス内で一時 SHM ファイルを作成し、`MacOsShmAudioBackend::open_file` などで `peer_alive == true` を立てた上で 1 台以上の仮想デバイス（例として `Virtual Out 1`、48000Hz、2ch）を登録する。
2. `VOXID_TEST_SHM_FILE` にその一時 SHM ファイルを設定して `voxid devices discover` と `voxid devices discover --json` を子プロセスで実行する。
3. 終了コード 0 と JSON の `virtual_backend.driver_attached == true` および `virtual_backend.devices.len() >= 1` を検証し、さらにテストプロセス側から同一 SHM を再確認して `peer_alive == true` と登録済みスロットがすべて保持されていることを検証する。

### 3. HAL ドライバ SHM ラウンドトリップテスト（`crates/voxid-hal-driver`）

`crates/voxid-hal-driver/tests/adr0148_hal_shm_roundtrip.rs` を新設し、テスト `adr0148_i3_a3_hal_driver_reads_virtual_devices_from_unified_shm` を実装する。
[adr0050_hal_name_sync.rs](../../crates/voxid-hal-driver/tests/adr0050_hal_name_sync.rs#L104-L148) と同様に `voxid_hal_plugin_factory` とモックホストでプラグインインスタンスを初期化した上で、統一 SHM 経路（テストでは一意な名前付き SHM または `VOXID_TEST_SHM_FILE`）へ `MacOsShmAudioBackend` で出力デバイス（`Virtual Out 1`、48000Hz、2ch）と入力デバイス（`Virtual Mic 1`、48000Hz、2ch）を書き込む。
その後、`poll_shm_names_once` 等の SHM 読み取り経路を実行し、`ShmDeviceNameSlot` の `present == true`、デバイス名、および CoreAudio プロパティ経由で取得されるサンプルレートとチャンネル数が書き込み値と一致することを検証する。

## トレードオフ

- `VOXID_TEST_SHM_FILE` とプロセス固有の名前付き SHM を用いる設計は、並列実行する `cargo test` で互いの SHM を壊さない利点がある一方、実際の `/voxid-shm-v1` や `coreaudiod` とのプロセス間疎通までは自動テストに含まれない。ただし、`GuiEngineBridge` の経路判定テストで `$TMPDIR/voxid-<uid>` から正規経路が選ばれることを直接検証するため、本件の原因であった本番隔離誤判定の退行は CI 上で確実に検出できる。
- `crates/voxid-gui` のテストで実オーディオデバイスの起動が環境によって失敗する可能性に対しては、SHM バックエンドへの接続と経路選択の検証を音声 I/O 失敗と独立して観測できるようにするか、テスト用ダミー構成を用いることで非特権 CI 環境でも安定して実行できる。

## 参考文献

1. [macOS 上で仮想入出力デバイスが OS に露出しない原因調査](../research/2026-12-18-virtual-device-not-exposed-to-os.md)
2. [ADR 0050: 仮想デバイス名の OS 同期](0050-sync-virtual-device-name-to-os.md)
3. [ADR 0121: Windows/Linux オーディオデバイスの CI 検証](0121-ci-verify-windows-linux-audio-devices.md)
4. [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L413-L433)
5. [crates/voxid-cli/tests/adr0121_cli_devices_discover.rs](../../crates/voxid-cli/tests/adr0121_cli_devices_discover.rs)
6. [crates/voxid-hal-driver/tests/adr0050_hal_name_sync.rs](../../crates/voxid-hal-driver/tests/adr0050_hal_name_sync.rs)
