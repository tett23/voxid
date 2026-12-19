# ADR 0157: macOS ドライバ導入、LocalBridgeServer、および CoreAudio 境界検証のセキュリティ強化

Status: accepted

## 文脈

[コードベース全体監査](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md#L149-L165) により、Voxid の特権実行経路、ローカル HTTP/WebSocket ブリッジ、および CoreAudio/HAL の `unsafe` 境界に高重大度のセキュリティ欠陥が 3 件見つかった。
これらは、悪意ある作業ディレクトリや Web ページ、あるいは不正なオーディオバッファ記述子を通じて任意コード実行、ローカル設定変更、または未定義動作（UB）を引き起こす可能性がある。

第 1 に、[ADR 0014](0014-gui-driver-install-and-permission-actions.md) で導入した macOS ドライバ導入経路は、信頼できない作業ディレクトリ（`cwd`）の祖先からビルドスクリプトを探して実行し、特権昇格を含む複数の外部コマンドを `PATH` 依存の裸の名前で呼び出している。
さらに、AppleScript 文字列リテラルのエスケープが `\` と `"` のみを対象としており、改行や制御文字を通過させてしまう。

第 2 に、[ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) で導入した `LocalBridgeServer` は、`127.0.0.1` に待ち受ける一方でトークン認証も `Host` や `Origin` の検証も行わない。
加えて、接続ごとのスレッド生成数と HTTP ヘッダの行数や長さに上限がないため、ブラウザからのクロスサイト攻撃とリソース枯渇（DoS）に晒されている。

第 3 に、macOS の CoreAudio コールバックおよび `voxid-hal-driver` の C-ABI 境界は、呼び出し元から渡される `AudioBufferList` のチャンネル数、バイト長、ポインタアライメント、および `qualifier_data` のアライメントを検証せずにスライス生成やポインタ参照外しを行っている。
本 ADR は、これら 3 領域の信頼境界とメモリ安全性を同時に強化する設計を定める。

## 調査した事項

`.worktrees/adr-proposals`（コミット `9204998dc24c839e2dcad891834f2b568eac551c`）の実装を確認し、以下の事実を確かめた。

- **macOS ドライバ導入と特権コマンドの探索**: [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L431-L465) の `find_dev_build_driver_script` は `ctx.cwd` の祖先ディレクトリから `scripts/macos/build-driver-bundle.sh` を探索し、見つかると `Command::new("sh").arg(&script)`（[479 行目](../../crates/voxid/src/driver/inspect.rs#L479)）で実行する。
  また、`resolve_voxid_cli_bin`（[455-465 行目](../../crates/voxid/src/driver/inspect.rs#L455-L465)）は実行ファイル横に `voxid` がない場合に裸の `"voxid"` へフォールバックし、そのまま管理者権限の `osascript`（[513 行目](../../crates/voxid/src/driver/inspect.rs#L513)）へ渡す。
  同様に、`current_privilege`（[155 行目](../../crates/voxid/src/driver/inspect.rs#L155)）は `"id"`、`MacOsSystemSettingsOpener::open_pane`（[559 行目](../../crates/voxid/src/driver/inspect.rs#L559)）は `"open"`、`RealPrivilegedOps::apply`（[642 行目](../../crates/voxid/src/driver/inspect.rs#L642)）は `"killall"`、`normalize_tree`（[695 行目](../../crates/voxid/src/driver/inspect.rs#L695)）は `"chown"` をそれぞれ `PATH` 経由で起動している。
- **AppleScript エスケープの不足**: [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L411-L413) の `applescript_escape` は `\` と `"` だけを置換しており、`\n`、`\r`、`\t`、NUL 文字（`\0`）などの制御文字をエスケープまたは除去しない。
- **`LocalBridgeServer` の無認証と無制限リソース確保**: [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L156-L170) の `LocalBridgeConfig` は既定で `enabled = false` だが、認証トークン設定を持たない。
  [crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs#L104-L240) の `accept_loop` は接続ごとに上限なくスレッドを生成し、`handle_client` は `Host`、`Origin`、Bearer トークンを一切検証せず、`reader.read_line` のループに 1 行長とヘッダ行数の上限を設けていない。
  さらに、[186 行目](../../crates/voxid/src/engine/local_bridge.rs#L186) は不正な `Content-Length` 値を `.unwrap_or(0)` で `0` として受理する。
- **CoreAudio コールバックの境界検証不足**: [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L1353-L1355) の `output_render_callback`、[1511-1513 行目](../../crates/voxid/src/io_macos.rs#L1511-L1513) の `direct_output_render_callback`、および [1742-1744 行目](../../crates/voxid/src/io_macos.rs#L1742-L1744) の `full_duplex_render_callback` は、`buf.number_channels == 2`、ポインタのアライメント、および `buf.data_byte_size >= in_number_frames * 8` を検証せずに `slice::from_raw_parts_mut` を呼ぶ。
  特に `full_duplex_render_callback` は `frames` を `MAX_CAPTURE_FRAMES` でクランプする一方、`total_samples` を元の `in_number_frames` のまま計算している。
  また、[2369-2378 行目](../../crates/voxid/src/io_macos.rs#L2369-L2378) の `process_tap_io_proc` も `buf.data` のアライメントを検証していない。
- **HAL ドライバの境界とアライメント検証不足**: [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs#L1930-L1958) の `K_AUDIO_PLUGIN_PROPERTY_TRANSLATE_UID_TO_DEVICE` 処理は `qualifier_data` のアライメント（`align_of::<*const c_void>()`）を検証せず `*(qualifier_data.cast::<*const c_void>())` を参照外ししている。
  さらに、[2483-2490 行目](../../crates/voxid-hal-driver/src/macos.rs#L2483-L2490) の `do_io_operation` は `io_main_buffer` のアライメントと `io_buffer_frame_size * CHANNELS` のオーバーフローおよび最大フレーム数を検証せずに `core::slice::from_raw_parts_mut` を呼んでいる。
  なお、`qualifier_allows_classes`（[1527-1544 行目](../../crates/voxid-hal-driver/src/macos.rs#L1527-L1544)）は既に `read_unaligned` を用いている。

## 実装すること

### 1. macOS ドライバ導入と特権実行の信頼境界強化

[crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs) において、信頼できない `cwd` からのスクリプト探索と `PATH` 依存のコマンド呼び出しを排除する。
具体的には次の 3 点を実装する。

1. **`cwd` 祖先からのビルドスクリプト探索の削除**: `find_dev_build_driver_script` から `ctx.cwd` の祖先探索を削除し、`ctx.exe_path` の祖先ディレクトリからのみ `scripts/macos/build-driver-bundle.sh` を探索する。
   スクリプトの起動も `Command::new("sh")` ではなく `Command::new("/bin/sh")` に固定する。
2. **絶対パスへの固定と `"voxid"` フォールバックの禁止**: `resolve_voxid_cli_bin` は `Result<PathBuf, DriverError>`（または `Option<PathBuf>`）を返すよう変更し、実行ファイルと同ディレクトリの `voxid` が存在しない場合に裸の `"voxid"` へフォールバックせず失敗を返す。
   あわせて、macOS と Unix の外部コマンド呼び出しを絶対パスへ固定する（`id` は `/usr/bin/id`、`osascript` は `/usr/bin/osascript`、`open` は `/usr/bin/open`、`killall` は `/usr/bin/killall`、`chown` は `/usr/sbin/chown`）。
3. **`applescript_escape` の制御文字サニタイズ**: `applescript_escape` は `\` を `\\`、`"` を `\"`、`\n` を `\n`（バックスラッシュと `n`）、`\r` を `\r`（バックスラッシュと `r`）、`\t` を `\t`（バックスラッシュと `t`）へエスケープし、それ以外の制御文字（`c.is_control()` を満たす文字、NUL や ESC や DEL を含む）を除去する。

### 2. `LocalBridgeServer` の認証、Origin/Host 検証、および DoS 制限

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) と [crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs) を更新し、ローカルブリッジへのブラウザ経由攻撃とリソース枯渇を防ぐ。
具体的には次の 4 点を実装する。

1. **Bearer トークン認証の必須化**: `LocalBridgeConfig` に任意の `auth_token: Option<String>` を追加し、`LocalBridgeServer::start`（および新規の `start_with_token`）で有効なトークンを確定させる。
   設定が `None` または空文字のときは、起動時に OS の乱数源（Unix では `/dev/urandom`）から 32 バイト（16 進 64 文字）のランダムトークンを自動生成し、`LocalBridgeServer::auth_token(&self) -> &str` で参照できるようにする。
   すべての HTTP リクエストおよび WebSocket ハンドシェイクは `Authorization: Bearer <token>` ヘッダを定数時間比較で検証し、不一致または欠落時は `401 Unauthorized`（`code: "unauthorized"`）を返して接続を閉じる。
2. **`Host` および `Origin` ヘッダの検証**: `Host` ヘッダは `127.0.0.1`、`localhost`、またはバインド中ポートを伴う `127.0.0.1:<port>` と `localhost:<port>` のみを許可し、欠落または不一致なら `403 Forbidden`（`code: "forbidden_host"`）を返す。
   `Origin` ヘッダが付与されている場合は、ループバックオリジン（`http://127.0.0.1`、`http://localhost`、およびそれぞれの `:<port>` 付き）のみを許可し、それ以外のオリジンは `403 Forbidden`（`code: "forbidden_origin"`）で拒否する。
3. **同時接続スレッド数の上限制御**: `accept_loop` に `Arc<AtomicUsize>` の同時接続カウンタと RAII ガードを導入し、同時接続数が `MAX_CONCURRENT_CONNECTIONS`（`32`）に達している間の新規接続はスレッドを生成せずに即座に閉じる。
4. **ヘッダ行長、ヘッダ行数、および `Content-Length` の厳格検証**: リクエスト行と各ヘッダ行の読み込みは `MAX_HEADER_LINE_BYTES`（`8 * 1024` バイト）で打ち切り、超過時は `431 Request Header Fields Too Large` を返す。
   ヘッダ行数が `MAX_HEADER_COUNT`（`64`）を超えた場合も `431 Request Header Fields Too Large` を返す。
   `Content-Length` が非数値または `usize` オーバーフローの場合は `400 Bad Request`（`code: "invalid_content_length"`）を返し、既存の `64 * 1024` バイト上限を超える場合は `413 Payload Too Large` を返す。

### 3. CoreAudio コールバックと HAL ドライバの境界とアライメント検証

[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) と [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) に共通の純粋検証ヘルパを導入し、`unsafe` なポインタ参照外しおよびスライス構築の前にすべての前提条件を検証する。

1. **`io_macos.rs` の `AudioBufferList` 出力検証ヘルパ**: `validate_stereo_f32_output_buffer(buf: &AudioBuffer, requested_frames: u32) -> Option<usize>`（およびスライス構築の共通ヘルパ）を導入し、`!buf.data.is_null()`、`buf.number_channels == 2`、`(buf.data as usize).is_multiple_of(align_of::<f32>())`、`requested_frames > 0`、かつ `buf.data_byte_size as usize >= (requested_frames as usize).saturating_mul(size_of::<StereoFrame>())` をすべて満たす場合のみ出力スライスを構築する。
   これを `output_render_callback`、`direct_output_render_callback`、および `full_duplex_render_callback` に共通適用し、前提を満たさない場合はバッファへ書き込まず `0` を返す。
   `full_duplex_render_callback` では `frames` と出力バッファの書き込み長を整合させ、`in_number_frames > MAX_CAPTURE_FRAMES` の場合も範囲外アクセスを起こさない。
   あわせて `process_tap_io_proc` にも `buf.data` の `align_of::<f32>()` アライメント検証を追加する。
2. **`voxid-hal-driver` の `qualifier_data` と `do_io_operation` 検証**: `read_qualifier_cfstring_ptr(qualifier_data_size: UInt32, qualifier_data: *const c_void) -> Option<*const c_void>` を追加し、`!qualifier_data.is_null()`、`(qualifier_data_size as usize) >= size_of::<*const c_void>()`、および `(qualifier_data as usize).is_multiple_of(align_of::<*const c_void>())` を満たす場合のみポインタを読み取る。
   また、`validated_hal_io_sample_count(io_main_buffer: *mut c_void, io_buffer_frame_size: UInt32) -> Option<usize>` を追加し、`!io_main_buffer.is_null()`、`(io_main_buffer as usize).is_multiple_of(align_of::<f32>())`、`0 < io_buffer_frame_size <= MAX_HAL_IO_BUFFER_FRAMES`（`16384`）、および `checked_mul(CHANNELS as usize)` が `isize::MAX / size_of::<f32>()` 以下であることを検証した上で `do_io_operation` のスライスを構築する。

## 実装しないこと

- 監査報告書の「中」および「低」の指摘（`backend/shm.rs` の `umask(0)` と `O_NOFOLLOW`、`engine/ipc.rs` の行長制限、`macos_tcc` の `Arc::into_raw` リーク、`voxid-gui` フォルダ選択の `osascript`/`zenity`、Linux 専用の `inspect_pipewire_status` における `pw-cli`）の修正（別 ADR で扱う）。
- `LocalBridgeServer` への TLS（HTTPS/WSS）対応や mTLS の追加（ループバック限定かつ Bearer トークン認証を前提とする）。
- `VOXID_DRIVER_BUNDLE` 環境変数によるバンドルパス上書き機能自体の廃止（[ADR 0014](0014-gui-driver-install-and-permission-actions.md) の開発用導線を維持する）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L156-L161) の `LocalBridgeConfig` に `auth_token` フィールドを追加する。
既存の `config.toml` との後方互換性を保つため、`#[serde(default, skip_serializing_if = "Option::is_none")]` を付与する。

```rust
// crates/voxid/src/config.rs
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalBridgeConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_local_bridge_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
}
```

[crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs) の定数と `LocalBridgeServer` の拡張は次のとおりとする。

```rust
// crates/voxid/src/engine/local_bridge.rs
pub const MAX_CONCURRENT_CONNECTIONS: usize = 32;
pub const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
pub const MAX_HEADER_COUNT: usize = 64;
pub const MAX_BODY_BYTES: usize = 64 * 1024;

pub struct LocalBridgeServer {
    local_addr: SocketAddr,
    auth_token: String,
    stop_flag: Arc<AtomicBool>,
    rx: Receiver<BridgePendingRequest>,
    handle: Option<JoinHandle<()>>,
}

impl LocalBridgeServer {
    pub fn start(port: u16) -> Result<Self, EngineError> { /* ... */ }
    pub fn start_with_token(port: u16, auth_token: Option<&str>) -> Result<Self, EngineError> { /* ... */ }
    #[must_use]
    pub fn auth_token(&self) -> &str { &self.auth_token }
}
```

## 不変条件

- `I1`: `find_dev_build_driver_script` は `ctx.cwd` 配下に `scripts/macos/build-driver-bundle.sh` が存在してもそれを返さず、`ctx.exe_path` の祖先ディレクトリから見つかった場合のみ返す。
- `I2`: `resolve_voxid_cli_bin` は実行ファイルと同ディレクトリに `voxid` が存在しない場合に裸の `"voxid"` を返さずエラーを返し、`applescript_escape` の戻り値は任意の入力文字列に対して `c.is_control()` を満たす文字を含まない。
- `I3`: `LocalBridgeServer` は `Authorization: Bearer <token>` がアクティブトークンと一致しない HTTP リクエストおよび WebSocket ハンドシェイクに対して常に `401 Unauthorized` を返し、制御スレッドへ `IpcRequest` を転送しない。
- `I4`: `LocalBridgeServer` は不正な `Host` または非ループバックの `Origin` を持つリクエストに対して常に `403 Forbidden` を返し、ヘッダ行長超過（`> 8192` バイト）またはヘッダ行数超過（`> 64` 行）に対して `431 Request Header Fields Too Large` を返し、同時接続数が `32` を超える新規接続に対して追加スレッドを生成しない。
- `I5`: `validate_stereo_f32_output_buffer`（[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)）は `data == null`、`number_channels != 2`、非 4 バイトアライメント、`requested_frames == 0`、または `data_byte_size < requested_frames * 8` のいずれかを満たす入力に対して常に `None` を返し、`unsafe` なスライス生成を実行しない。
- `I6`: `read_qualifier_cfstring_ptr` および `validated_hal_io_sample_count`（[crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs)）は、それぞれポインタが `null`、アライメント違反、サイズ不足、またはフレーム数 `0` もしくは `> 16384` の場合に常に `None` を返し、ポインタ参照外しおよびスライス生成を実行しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `ctx.cwd` 配下に偽の `scripts/macos/build-driver-bundle.sh` があり、`ctx.exe_path` が `None` | `find_dev_build_driver_script` が `None` を返す | `I1` |
| `applescript_escape("a\nb\rc\td\0\"\\")` | `"a\\nb\\rc\\td\\\"\\\\"`（制御文字 0 個） | `I2` |
| `Authorization` なし、または誤った Bearer トークンの HTTP POST / WS Upgrade | `401 Unauthorized` を返し、`poll` にリクエストが届かない | `I3` |
| `Origin: https://evil.example` を含む HTTP / WS リクエスト | `403 Forbidden` を返し、`poll` にリクエストが届かない | `I4` |
| ヘッダ行長 `8193` バイト、またはヘッダ `65` 行のリクエスト | `431 Request Header Fields Too Large` を返す | `I4` |
| `Content-Length: abc` の HTTP POST | `400 Bad Request` を返す | `I4` |
| `number_channels = 1`、非 4 バイト整列ポインタ、または `data_byte_size = 4`（`requested_frames = 1`） | `validate_stereo_f32_output_buffer` が `None` を返す | `I5` |
| 非整列の `qualifier_data`、または `io_buffer_frame_size = 16385` | `read_qualifier_cfstring_ptr` / `validated_hal_io_sample_count` が `None` を返す | `I6` |

## 受けいれ条件

- `A1`: [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs) で `cwd` からのスクリプト探索が削除され、すべての macOS/Unix コマンド呼び出し（`id`、`sh`、`osascript`、`open`、`killall`、`chown`）が絶対パスになり、`"voxid"` への裸フォールバックが存在しないことを単体テストおよびソース検査で確認する。
- `A2`: [crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs) がトークン認証、ループバック `Host`/`Origin` 検証、同時接続数上限 `32`、ヘッダ長と行数上限、および `Content-Length` 検証を強制し、既存の [ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) の結合テストがトークン付きリクエストで引き続き通過することを確認する。
- `A3`: [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs) の全 3 種のレンダーコールバックと `process_tap_io_proc`、および [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs) の `TRANSLATE_UID_TO_DEVICE` と `do_io_operation` が境界とアライメントの検証ヘルパを経由し、異常入力でパニックや UB を起こさず安全に早期復帰することを単体テストで確認する。

## テスト設計

すべての受けいれ条件は `cargo test` でスキップなし（`#[ignore]` なし）の自動テストとして実装し、テスト名は `adr0157_i<番号>_...` および `adr0157_a<番号>_...` の形式に従う。

- [crates/voxid/src/driver/tests.rs](../../crates/voxid/src/driver/tests.rs)（単体テスト）:
  - `adr0157_i1_dev_build_script_ignores_untrusted_cwd_ancestors`: `cwd` 配下に `scripts/macos/build-driver-bundle.sh` を配置し、`exe_path` を別ディレクトリまたは `None` にした状態で `find_dev_build_driver_script` が `cwd` 側を返さないことを検証する（`I1`）。
  - `adr0157_i2_applescript_escape_sanitizes_control_characters`: `\n`、`\r`、`\t`、`\0`、`\x1b`、`\x7f` を含む入力に対して `applescript_escape` が制御文字を残さずエスケープまたは除去することを検証する（`I2`）。
  - `adr0157_a1_driver_inspect_uses_absolute_command_paths`: `crates/voxid/src/driver/inspect.rs` のソース検査または関数呼び出しにより、裸の `"voxid"` フォールバックや裸の `"sh"`、`"osascript"`、`"killall"`、`"chown"` が残っていないことを検証する（`A1`）。
- [crates/voxid/tests/adr0041_bgm_se_queues.rs](../../crates/voxid/tests/adr0041_bgm_se_queues.rs) および [crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs)（単体と結合テスト）:
  - `adr0157_i3_local_bridge_requires_bearer_token`: トークンなしおよび不正トークンの HTTP GET/POST と WebSocket Upgrade が `401 Unauthorized` で拒否され、正しい `Authorization: Bearer <token>` のみ通過することを検証する（`I3`）。
  - `adr0157_i4_a2_local_bridge_enforces_origin_host_and_header_bounds`: 非ループバック `Origin`、`Host` 不一致、`8193` バイトヘッダ、`65` 行ヘッダ、不正 `Content-Length`、および同時接続上限境界をそれぞれ検証する（`I4`, `A2`）。
  - 既存の `adr0041_i4_a4_cli_ipc_and_loopback_bridge` テストは `bridge.auth_token()` を `Authorization: Bearer ...` ヘッダへ付与するよう更新する。
- [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)（単体テスト、macOS ターゲット）:
  - `adr0157_i5_a3_audio_buffer_validation_rejects_invalid_bounds_and_alignment`: `null` ポインタ、非 4 バイト整列ポインタ、`number_channels != 2`、ゼロフレーム、および `data_byte_size` 不足を拒否し、正当な境界値（ちょうど `requested_frames * 8` バイト）のみ受理することを検証する（`I5`, `A3`）。
- [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs)（単体テスト）:
  - `adr0157_i6_a3_hal_qualifier_and_io_buffer_bounds`: 非整列またはサイズ不足の `qualifier_data` を `read_qualifier_cfstring_ptr` が拒否すること、および `validated_hal_io_sample_count` が `null`、非整列、`0`、`16385` を拒否し `16384` を受理することを検証する（`I6`, `A3`）。

## トレードオフ

`LocalBridgeServer` に既定で必須の Bearer トークン認証を導入すると、従来無認証で接続していた外部ツール（Stream Deck プラグインやローカルスクリプト）は `Authorization: Bearer <token>` ヘッダの付与と設定ファイルまたは実行時トークンの取得が必要になる。
しかし、ループバック HTTP/WebSocket はブラウザ上の任意サイトから DNS リバインディングや Cross-Site WebSocket Hijacking により攻撃可能であるため、認証と `Host`/`Origin` 検証の省略は許容できない。

また、macOS の `find_dev_build_driver_script` から `cwd` 探索を外すことで、別ディレクトリのビルド成果物をカレントディレクトリ経由で自動ビルドする開発時フォールバックは動かなくなる。
その代わり、開発用バイナリ自身（`exe_path`）の祖先探索は維持するため、リポジトリ内の `cargo build` / `cargo run` による通常の開発フローは損なわれない。

## 参考文献

- [コードベース全体監査およびグラフ `node_index` ズレによる出力無音・急変バグ調査](../research/2026-12-19-codebase-audit-and-graph-node-index-bug.md)
- [ADR 0014: GUI からのワンクリックドライバ導入と macOS TCC 権限アクション](0014-gui-driver-install-and-permission-actions.md)
- [ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
- [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs)
- [crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs)
- [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)
- [crates/voxid-hal-driver/src/macos.rs](../../crates/voxid-hal-driver/src/macos.rs)
