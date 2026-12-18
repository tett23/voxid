# ADR 0145: `GuiEngineBridge` の SHM 隔離誤判定の解消と `io_driver` への `ShmArena` 配線

Status: accepted-pending

## 文脈

macOS 本番環境で `voxid-gui` を起動しても、`Virtual Out 1` や `Virtual Out 2` などの仮想入出力デバイスが macOS CoreAudio および `voxid devices discover` に現れない不具合が発生している。
実機調査の結果、この不具合は複数の要因が重なって起きており、その中核に `GuiEngineBridge` における共有メモリ（SHM）の隔離判定の誤りと、音声 I/O ドライバへの SHM アリーナ未配線がある。

本 ADR では、`GuiEngineBridge` が本番環境で誤って一時ディレクトリ配下のファイル SHM へ書き込む経路を絶ち、GUI と音声 I/O と HAL ドライバの三者が同一の SHM アリーナを参照する構成を定める。
なお、`voxid devices discover` の非破壊化および `/Library/Preferences/Audio/Data/voxid-shm-v1` のフォールバック廃止については別の ADR で扱う。

## 調査した事項

`main`（コミット `0bd38aa`）および調査記録 [2026-12-18-virtual-device-not-exposed-to-os.md](../research/2026-12-18-virtual-device-not-exposed-to-os.md) を調べ、以下の 3 点を確認した。

- **`default_runtime_dir` と `use_isolated_shm` の衝突**: [crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs#L19-L36) の `default_runtime_dir` は、環境変数 `VOXID_RUNTIME_DIR` が未設定の macOS 本番環境で `$TMPDIR/voxid-<uid>` を返す。
  一方、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L415-L422) の `GuiEngineBridge::startup` は、`cfg!(test) || runtime_dir.starts_with(std::env::temp_dir()) || runtime_dir.starts_with("/tmp")` を条件に `use_isolated_shm` を `true` と判定し、`MacOsShmAudioBackend::open_file(runtime_dir.join("voxid-shm-v1"))` を呼んでいる。
  そのため、macOS 本番プロセスの `voxid-gui` でも `runtime_dir` が `std::env::temp_dir()` 配下となり、HAL ドライバが参照する POSIX `/voxid-shm-v1` ではなく `$TMPDIR/voxid-501/voxid-shm-v1` に仮想デバイスが書き込まれる。

- **`io_driver` への `ShmArena` 未配線**: [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1077-L1079) には `PlatformAudioIoDriver::set_virtual_shm_arena(&mut self, arena: Arc<ShmArena>)` が定義されている。
  しかし、`crates/voxid-gui/src/bridge.rs` 全体で `set_virtual_shm_arena` は一度も呼ばれていない。
  起動時（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L434-L446)）、同期バッファサイズ更新（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L869-L883)）、非同期バッファサイズ切替（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L946-L985)）、モニタデバイス切替による再起動（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2782-L2818)）、および設定リロード（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4721-L4732)）のいずれの経路でも、`PlatformAudioIoDriver` は `virtual_shm_arena: None` のまま開始され、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L356-L386) の `open_default_virtual_shm` にフォールバックする。

- **`MacOsShmAudioBackend` の `ShmArena` 所有形態**: [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L700-L747) の `MacOsShmAudioBackend` は `arena: ShmArena` を値で保持し、`pub fn arena(&self) -> &ShmArena` のみを公開している。
  `PlatformAudioIoDriver::set_virtual_shm_arena` が要求する `Arc<ShmArena>` を共有するには、`MacOsShmAudioBackend` 側で `Arc<ShmArena>` を保持するか、または同一の共有メモリを開く `Arc<ShmArena>` を受け渡す必要がある。

## 実装すること

### 1. `use_isolated_shm` におけるパス文字列判定の廃止

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L415-L422) の `runtime_dir.starts_with(std::env::temp_dir()) || runtime_dir.starts_with("/tmp")` によるパスベースの隔離 SHM 判定を廃止する。
本番の `voxid-gui` は `runtime_dir` の場所に関わらず、`MacOsShmAudioBackend::open_default()` を使ってシステム既定の POSIX `/voxid-shm-v1` を開く。

テストまたは明示的な検証でファイルベースの隔離 SHM を使う場合は、次のいずれかのみを許可する。

- `cfg!(test)` によるテストビルド時の隔離。
- テスト専用の明示的なコンストラクタまたは設定フラグ。
- 環境変数 `VOXID_TEST_SHM_FILE` に空でないパスまたは有効化フラグが明示指定された場合。

環境変数 `VOXID_TEST_SHM_FILE` にパスが指定された場合はそのファイルパスを `MacOsShmAudioBackend::open_file` に渡し、`1` または `true` 等のフラグのみが指定された場合および `cfg!(test)` の場合は `runtime_dir.join("voxid-shm-v1")` を開く。
`VOXID_TEST_SHM_FILE` が未設定または空文字の本番ビルドでは、常に `MacOsShmAudioBackend::open_default()` を呼ぶ。

### 2. `MacOsShmAudioBackend` からの `Arc<ShmArena>` 共有

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L700-L747) の `MacOsShmAudioBackend` が保持する `arena` を `Arc<ShmArena>` とし、`pub fn shared_arena(&self) -> Arc<ShmArena>` を追加する。
既存の `pub fn arena(&self) -> &ShmArena` は `&self.arena` を返すまま維持し、呼び出し元の互換性を保つ。

### 3. `GuiEngineBridge` の起動および再起動経路への `set_virtual_shm_arena` 配線

`GuiEngineBridge` は起動時に取得した仮想バックエンドの `Arc<ShmArena>` を `virtual_shm_arena: Option<Arc<ShmArena>>` として保持する。
そして、`PlatformAudioIoDriver` を生成または再起動するすべての経路で `driver.set_virtual_shm_arena(Arc::clone(&arena))` を呼び出す。

配線対象とする経路は次の 5 箇所とする。

- `GuiEngineBridge::startup` における初期ドライバ起動。
- `update_buffer_frames` における同期 `PlatformAudioIoDriver::new` 後の再起動。
- `begin_buffer_frames_switch` のワーカースレッドにおける新規ドライバ起動、ロールバック用ドライバ起動、およびフォールバック用ドライバ起動。
- `spawn_monitor_driver_restart` におけるモニタデバイス切替後のドライバ再起動。
- 設定リロード時の `start_driver_with_fallback` 呼び出し前。

これにより、`VOXID_TEST_SHM_FILE` や `cfg!(test)` で隔離 SHM を使用している場合を含め、`GuiEngineBridge`（制御側）、`PlatformAudioIoDriver`（音声 I/O 側）、および `Voxid.driver`（HAL 側）が常に同一の `ShmArena` を参照する。

## 実装しないこと

- `default_runtime_dir()` の戻り値（`$TMPDIR/voxid-<uid>`）自体の変更（既存の `engine.lock` と `engine.sock` の配置規約を維持するため）。
- `voxid devices discover` の非破壊 read-only 化および `MacOsShmAudioBackend::open_default()` 内の `SHM_FILE_FALLBACK_PATH` 除去（後続の ADR で個別に扱う）。
- `GuiEngineBridge` 以外の独立プロセス CLI（`voxid serve`）の仕様変更。

## 型とデータ構造

[crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L700-L747) の `MacOsShmAudioBackend` と `GuiEngineBridge` に以下の変更を加える。

```rust
// crates/voxid/src/backend/shm.rs
pub struct MacOsShmAudioBackend {
    arena: Arc<ShmArena>,
    slots: [Option<(DeviceDirection, DeviceId, String, bool)>; SHM_ARENA_TOTAL_SLOTS],
}

impl MacOsShmAudioBackend {
    #[must_use]
    pub fn shared_arena(&self) -> Arc<ShmArena> {
        Arc::clone(&self.arena)
    }
}
```

`crates/voxid-gui/src/bridge.rs` の `GuiEngineBridge` には `#[cfg(unix)] virtual_shm_arena: Option<Arc<voxid::backend::ShmArena>>` フィールドを追加し、`startup` 時に `backend.shared_arena()` を保存して各ドライバ生成および再起動ヘルパへ渡す。

## 不変条件

- `I1`: 非テストビルドかつ `VOXID_TEST_SHM_FILE` 未設定のとき、`GuiEngineBridge` の SHM 選択関数は `runtime_dir` が `std::env::temp_dir()` または `/tmp` 配下であっても隔離ファイル SHM を選択せず、`open_default()` 経路を選択する。
- `I2`: `cfg!(test)`、テスト専用コンストラクタ、または `VOXID_TEST_SHM_FILE` が明示設定された場合に限り、`GuiEngineBridge` は隔離ファイル SHM を選択し、`VOXID_TEST_SHM_FILE` にパスが指定されたときはそのパスを開く。
- `I3`: `GuiEngineBridge` が仮想 SHM バックエンドの接続に成功したとき、`GuiEngineBridge` が保持する `virtual_shm_arena` と `PlatformAudioIoDriver` へ設定される `virtual_shm_arena` は同一の `Arc<ShmArena>`（`Arc::ptr_eq` が真）を指す。
- `I4`: `update_buffer_frames`、`begin_buffer_frames_switch`（通常経路およびロールバック経路）、`spawn_monitor_driver_restart`、および設定リロードのいずれのドライバ再起動後も、`io_driver` に `virtual_shm_arena` が引き継がれる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 本番ビルド相当判定かつ `VOXID_TEST_SHM_FILE` 未設定で `runtime_dir = $TMPDIR/voxid-501` を渡す | 隔離 SHM にならず既定の `open_default()` が選ばれる | `I1` |
| 本番ビルド相当判定かつ `VOXID_TEST_SHM_FILE` 未設定で `runtime_dir = /tmp/voxid-test` を渡す | 隔離 SHM にならず既定の `open_default()` が選ばれる | `I1` |
| `VOXID_TEST_SHM_FILE` に空文字 `""` を設定して渡す | 未設定と同様に扱われ `open_default()` が選ばれる | `I1` |
| `VOXID_TEST_SHM_FILE=/tmp/custom-shm` を設定して渡す | 指定パス `/tmp/custom-shm` のファイル SHM が選ばれる | `I2` |
| `cfg!(test)` 環境で `runtime_dir` を渡す | テスト用隔離ファイル SHM が選ばれる | `I2` |
| `GuiEngineBridge::startup` で SHM 接続成功後に `io_driver` を起動および再起動する | 起動時およびすべての再起動後に `io_driver` が同一の `Arc<ShmArena>` を保持する | `I3, I4` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで、`$TMPDIR` および `/tmp` 配下の `runtime_dir` に対して本番相当条件では隔離 SHM が選ばれないこと、および `VOXID_TEST_SHM_FILE` 指定時のみ隔離 SHM が選ばれることが検証される。
- `A2`: `crates/voxid-gui` および `crates/voxid` のテストで、`MacOsShmAudioBackend::shared_arena()` が同一 `Arc<ShmArena>` を返し、`GuiEngineBridge` の起動、バッファ切替、および再起動経路で `io_driver` に設定されることが検証される。
- `A3`: `cargo test -p voxid -p voxid-gui` および `cargo clippy --workspace --all-targets` が警告ゼロで通過する。
- `A4`: `docs/specifications.md` に本番 SHM 経路の選定規則および `VOXID_TEST_SHM_FILE` の仕様が反映される。

## テスト設計

テスト関数名は `adr0145_i*` および `adr0145_a*` の規約に従って命名する。

- `adr0145_i1_non_test_temp_runtime_dir_uses_default_shm`: `is_test_build = false` かつ `VOXID_TEST_SHM_FILE` 未設定または空文字の条件下で、`$TMPDIR/voxid-501` および `/tmp/voxid-test` に対して既定 SHM 選択（隔離しない）が返ることを検証する。
- `adr0145_i2_explicit_env_or_test_mode_uses_isolated_shm`: `VOXID_TEST_SHM_FILE` に明示パスを指定した場合にそのパスが選ばれ、`is_test_build = true` の場合に `runtime_dir/voxid-shm-v1` が選ばれることを検証する。
- `adr0145_i3_shared_arena_matches_backend_and_io_driver`: `MacOsShmAudioBackend::open_file` の `shared_arena()` を `PlatformAudioIoDriver::set_virtual_shm_arena` に渡したとき、バックエンド側とドライバ側が `Arc::ptr_eq` で同一アリーナを指すことを検証する。
- `adr0145_i4_bridge_restart_paths_preserve_virtual_shm_arena`: `GuiEngineBridge` の起動後、ならびにバッファサイズ切替および設定リロードのドライバ再生成後に `io_driver` の `virtual_shm_arena` が欠落せず維持されることを検証する。
- `adr0145_a1_a2_bridge_shm_selection_and_wiring`: 上記の分岐ヘルパおよび `GuiEngineBridge` 結合テストにより、`A1` と `A2` の受けいれ条件を一括して検証する。

## トレードオフ

- **起動時 1 回の設定読み込みとテスト時の明示指定**: パス文字列による自動判定を廃止する代償として、外部プロセス結合テスト等で隔離ファイル SHM を使いたい場合は `VOXID_TEST_SHM_FILE` を明示設定する必要がある。
  しかし、環境依存の暗黙的なパス判定が本番環境を壊すリスクに比べれば、テスト側で環境変数を明示する方が安全かつ予測可能である。
- **`MacOsShmAudioBackend` の `Arc<ShmArena>` 化**: `ShmArena` を `Arc` で包むことで参照カウントの維持コストがわずかに増えるが、生成と設定は制御スレッド上の起動および再起動時にのみ行われるため、オーディオスレッドのリアルタイム処理には一切影響しない。

## 参考文献

1. [2026-12-18-virtual-device-not-exposed-to-os.md](../research/2026-12-18-virtual-device-not-exposed-to-os.md)
2. [crates/voxid/src/engine/lock.rs](../../crates/voxid/src/engine/lock.rs#L19-L36)
3. [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L413-L446)
4. [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L356-L386)
5. [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1077-L1079)
6. [crates/voxid/src/backend/shm.rs](../../crates/voxid/src/backend/shm.rs#L700-L747)
