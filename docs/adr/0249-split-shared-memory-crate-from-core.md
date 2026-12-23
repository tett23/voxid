# ADR 0249: ドライバーが使う共有メモリのコードを `voxid-shm` クレートに分ける

Status: accepted-pending

## 文脈

[ADR 0248](0248-skip-reinstalling-identical-hal-driver.md) は、導入済みの `Voxid.driver` が新しいものと同じなら、入れ直しと `coreaudiod` の再起動を省くと決めた。
省くには、ドライバーのコードが同じときに、ビルドした `Voxid.driver` が同じバイト列になる必要がある。
同 ADR はこの性質を `I8` と `A3` に定め、「実装すること」の 5 で三つの対策を決めた。
install name (動的ライブラリが自分の中に持つ、自分のパスの文字列) の固定、ローカルシンボルの除去、ドライバーの版の切り離しである。

しかし、三つの対策を実装しても、`I8` と `A3` は満たせなかった。
本体の版を上げるだけでも、ドライバーが使わない関数を `voxid` クレートに足すだけでも、バイト列が変わることがある。
このままでは、版を上げたリリースのたびに Mac 全体の音が途切れる。

原因は、ドライバーが `voxid` クレートの全体に依存することである。
ドライバーが使うのは共有メモリとリングバッファの部分だけだが、`voxid` の版、feature、コードのどれが変わっても、コンパイラが関数を並べる順序が変わりうる。

そこで本 ADR は、ドライバーが使う部分を新しいクレート `voxid-shm` に分け、ドライバーの依存から `voxid` を外す。

## 指示者が決める点

1. `I8` をどう満たすか。ほかの案は「代替案」に書く。
   - A（推す案）: `voxid-shm` を分け、[ADR 0248](0248-skip-reinstalling-identical-hal-driver.md) の `I8` と `A3` をそのまま満たす。試作では、下に示す四通りのビルドがすべて一致した。
   - B: クレートは分けず、`I8` を「同じソースと同じ手順なら同じバイト列になる」に狭める。変更は要らないが、版を上げたリリースでは再起動が起きうる。

以下は、推す案を採ったときの内容である。

## 調査した事項

コードは、[ADR 0248](0248-skip-reinstalling-identical-hal-driver.md) を実装したブランチの `f33e8d6` で読んだ。
バイト列は、`rustc 1.100.1`、`aarch64-apple-darwin`、release プロファイル、アドホック署名 (証明書を使わない署名) で比べた。

### [ADR 0248](0248-skip-reinstalling-identical-hal-driver.md) の対策だけでは一致しない

次の表は、`Voxid.driver` の主実行ファイル (`Contents/MacOS/Voxid`) の SHA-256 を、基準の `18064118…` と比べた結果である。

| 基準から変えたもの | 結果 |
| --- | --- |
| パスの長さが違う場所でビルドする | 一致 |
| ドライバーが使わない、加算だけの関数を `voxid` に足す | 一致 |
| ドライバーが使わない、`format!` を使う関数を `voxid` に足す | 不一致 (`5cdbb59c…`) |
| 本体の版を `0.1.1` に上げる | 不一致 (`a9a06841…`) |
| `--target aarch64-apple-darwin` を付ける | 不一致 (`05286b8b…`) |
| リリースの CI と同じく、`cargo build --workspace` の後に `--skip-build` で組み立てる | 不一致 (`3c4d692f…`) |

- 版を上げたときの違いは 212 バイトだった。命令は同じで、関数の位置が 16 バイトずれていた。
- CI の手順では、ワークスペースの feature の統合により、`voxid` に `fs` と `ipc` が付いていた。[ADR 0225](0225-module-responsibilities-and-layering.md) が未確認としていた、`ipc` がドライバーに入るかという点は、これで「入る」と分かった。
- fat LTO と `codegen-units=1` を指定すると、関数を足したときは一致したが、版を上げたときは一致しなかった。

[ADR 0248](0248-skip-reinstalling-identical-hal-driver.md) を書いたときの計測では、関数を足したときも版を上げたときも一致した。
足したコードなどの条件が違うと一致しないので、その計測は `I8` の根拠として足りなかった。

### ドライバーが使う範囲

ドライバーが `voxid` から使うのは、次のものだけである。

- `voxid::backend` の共通の型と定数、`AudioBackend`、`MemoryAudioBackend`、`ShmArena` と共有メモリの配置 (`crates/voxid-hal-driver/src/lib.rs:14-22`、`crates/voxid-hal-driver/src/macos.rs:16-21`)。
- `voxid::driver` の定数 `SHM_PROTOCOL_VERSION` と `DRIVER_BUNDLE_ID` (`crates/voxid-hal-driver/src/macos.rs:22`)。

`crates/voxid/src/backend/` の各ファイルは、次のとおり分けられる。

| ファイル | 中身 | ドライバーが使うか |
| --- | --- | --- |
| `mod.rs` の 99 行目から後 | 共通の型、定数、`AudioBackend` | 使う |
| `mod.rs` の `SharedShmArena` | Unix と Windows の共有メモリをまとめる列挙型。`WindowsShmArena` を含む | 使わない |
| `memory.rs` | `MemoryAudioBackend` | 使う |
| `ring.rs` | `SharedRing` と `OwnedSharedRing` | 使う |
| `shm.rs` の 948 行目まで | 共有メモリの配置と `ShmArena` | 使う |
| `shm.rs` の 950 行目から 1217 行目まで | `MacOsShmAudioBackend` と `ShmDiscoverySnapshot` | テストだけで使う |
| `virtual_arena.rs` | `VirtualRingArena` | 使わない |
| `windows.rs` | Windows のバックエンド。`crate::win32` に依存する (`windows.rs:231-243`) | 使わない |
| `web_audio.rs` | ブラウザのバックエンド | 使わない |

ドライバーが使う部分から `voxid` のほかのモジュールへの参照は、`crate::driver::SHM_PROTOCOL_VERSION` だけで、`shm.rs` のテストにある (1349 行目など)。
外部のクレートへの依存は、Unix の `libc` だけである。

型を別のクレートへ移しても、孤児規則 (よそのクレートの型には、よそのクレートのトレイトを実装できないという Rust の決まり) には触れない。
`voxid` に残る実装は、`voxid` 自身の型への `impl From<AudioBackendError> for EngineError` (`crates/voxid/src/engine/mod.rs:196`) や `impl AudioBackend for WindowsVirtualAudioBackend` (`windows.rs:736`) である。
`file_source.rs:57` の `impl AudioFormat` は、同じ名前の別の型への実装である。

### 試作

上の表のとおりに分け、`voxid` が `voxid-shm` を再公開する形を試作した。
次の四通りで作った `Voxid.driver` は、`diff -r` でバンドル全体が一致した。主実行ファイルの SHA-256 はどれも `60fde69b…` である。

1. 基準。
2. `--target aarch64-apple-darwin` を付ける。
3. パスの長さが違う場所で、`voxid` に `format!` を使う関数と静的変数を足し、本体の版を `0.1.1` に上げる。
4. 3 の場所で `target` を消し、リリースの CI と同じ順にビルドする。`cargo build --workspace --release --target aarch64-apple-darwin`、`cargo build -p voxid-gui --features native-window,system-tray --release --target aarch64-apple-darwin`、`build-driver-bundle.sh --target aarch64-apple-darwin --skip-build` の順である。

試作では、ほかに次のことを確かめた。

- `voxid-shm` に、ドライバーが使わない `format!` を使う関数を足すと、一致しなくなった (`58bcd820…`)。
- `voxid-shm` の版だけを `0.1.1` に上げても一致した。ただし、`voxid` では版の変更で不一致になったので、この一致は当てにしない。
- `cargo clippy -p voxid-shm -p voxid -p voxid-hal-driver -p voxid-cli --all-targets -- -D warnings` が、macOS で通った。再公開により、`voxid-cli` と既存の結合テストは変えずに済んだ。`voxid-gui` も、変えずに 4 のビルドが通った。
- `cargo check -p voxid -p voxid-shm` が、`x86_64-pc-windows-msvc`、`wasm32-unknown-unknown`、`wasm32-wasip2` で通った。
- `cargo tree -p voxid-hal-driver -e no-dev --target aarch64-apple-darwin --prefix none` が示すパッケージは、`voxid-hal-driver`、`voxid-shm`、`libc` の三つになった。分ける前は 75 個だった。
- `crates/voxid/src` と `crates/voxid-hal-driver` にあった、名前が `adr` で始まる 191 個の関数は、`voxid-shm` を含めた移した後の三つのクレートにすべて残った。
- CI の指定とパッケージの表に `voxid-shm` を足すと、`adr0245_…`、`adr0236_…`、`adr0107_…`、`adr0121_…` のテストが通った。

共有メモリを使うテストは動かしていない。
`adr0147_i1_…` は既定の名前 `/voxid-shm-v1` を使うので、動いている `voxid` に影響するおそれがあるためである。

### CI がテストするパッケージ

パッケージを名前で列挙しているジョブは、新しいクレートのテストを自動では動かさない。

| ジョブ | 指定 | 新しいクレートを含むか |
| --- | --- | --- |
| `ci.yml` の clippy (76 行目) と `build-and-test` (115 行目) | `--workspace` | 含む |
| `ci.yml` の `wasi-test` (240 から 244 行目) | `-p voxid` | 含まない |
| `ci.yml` の `windows-test` (272 から 281 行目) | `-p voxid -p voxid-cli` | 含まない |
| `windows-cache.yml` (33、36 行目) | `-p voxid -p voxid-cli` | 含まない |
| `release-and-nightly.yml` (66、164、169 行目) | `--workspace` | 含む |

今 `voxid-shm` に移るテストは、`shm.rs` の `#[cfg(all(test, unix))]` の中の 9 個だけで、WASI と Windows では今も動いていない。
しかし、`ring.rs` と `memory.rs` は WASI と Windows でも使うので、後で足したテストが漏れうる。

## 実装すること

### 1. `voxid-shm` を作る

`crates/voxid-shm/` を足し、次のものを `voxid` から移す。

- `src/lib.rs`: `backend/mod.rs` の共通の型と定数、`AudioBackend`、および `driver/mod.rs` の `SHM_PROTOCOL_VERSION` と `DRIVER_BUNDLE_ID`。
- `src/memory.rs` と `src/ring.rs`: 同じ名前のファイルの全体。
- `src/shm.rs`: `backend/shm.rs` の `ShmArena` までと、そのテスト。

ドライバーが使わないものは移さない。
`voxid-shm` のコードが変わると、ドライバーのバイト列も変わりうるためである。
そのため、`MacOsShmAudioBackend` と `ShmDiscoverySnapshot` は `voxid` の `backend/shm.rs` に残し、それを使うテスト (`adr0147_i1_…` と `adr0147_i4_…`) も残す。
テストの補助の `TestUmaskGuard` は、両方のクレートのテストが使うので複製する。

`voxid-shm` の依存は、Unix の `libc` だけとする。
feature は持たせない。feature があると、ワークスペース全体のビルドとドライバーだけのビルドで、付くものが変わりうるためである。

### 2. `voxid` は移したものを再公開する

`voxid::backend` と `voxid::driver` は、移したものを `pub use` で再公開する。
`voxid::backend::ring::OwnedSharedRing` や `voxid::backend::shm::ShmArena` のような、モジュールを通るパスも保つ。
`voxid`、`voxid-cli`、`voxid-gui`、`voxid-pipewire` の、今のパスを使うコードとテストは変えない。

### 3. ドライバーの依存を替える

`crates/voxid-hal-driver` の `[dependencies]` を、`voxid` から `voxid-shm` に替える。
ドライバーのテストは `voxid::driver::inspect` と `MacOsShmAudioBackend` を使うので、`voxid` を `[dev-dependencies]` に足す。
`cargo build` は `dev-dependencies` を使わないので、`voxid` はドライバーに入らない。

### 4. 版を切り離す

`crates/voxid-shm/Cargo.toml` には、`version = "0.1.0"` と直に書く。
ワークスペースの版を継ぐと、本体の版を上げるたびに `voxid-shm` の版も変わり、ドライバーのバイト列が変わるおそれがあるためである。
`voxid-shm` の版は、リリースでは上げない。
ドライバーの版は、`voxid-shm` の変更でドライバーの振る舞いが変わったときにも上げる。

`publish` は指定しない。
ほかのクレートも指定しておらず、crates.io に公開する手順も無いためである。

### 5. CI がテストするパッケージに足す

次の指定に `voxid-shm` を足す。

- `ci.yml` の `wasi-test`: `scripts/ci-test-shard.sh` の引数と、二つの `cargo test`。
- `ci.yml` の `windows-test`: `scripts/ci-test-shard.sh` の引数、`cargo check`、二つの `cargo test`。
- `windows-cache.yml`: `cargo check` と `cargo test`。`windows-test` と揃える ([ADR 0245](0245-shard-slow-ci-test-jobs.md) I4)。

`adr0107_virtual_device_sync.rs:120` と `adr0121_audio_ci_verification.rs:210` は `cargo test -p voxid -p voxid-cli` という文字列を探すので、`-p voxid-shm` はその後ろに置く。
`adr0245_ci_test_shards.rs:9-13` のパッケージの表にも足す。

### 6. 依存を検査するテストを足す

ドライバーの依存に `voxid` が戻ると失敗するテストを、`crates/voxid-hal-driver/tests/` に足す。
`cargo tree` は macOS 向けの依存を Linux でも調べられるので、PR ごとの `build-and-test` で動く。

### 実装の順序

本 ADR は、[ADR 0248](0248-skip-reinstalling-identical-hal-driver.md) の実装に続けて、同じリリースに入れる。
どちらもドライバーのバイト列を一度変えるので、別のリリースにすると再起動が二度要る。

### 変える決定

採択のときに、次の決定への変更をステータスの行に記録する。

- [ADR 0248](0248-skip-reinstalling-identical-hal-driver.md): 「実装すること」の 5 に、四つ目の対策として本 ADR を補う。三つの対策、`I8`、`A3` は変えない。
- [ADR 0002](0002-virtual-audio-device-backend.md): 「実装すること」の 1 は、`AudioBackend` と共通のデータ型をコアライブラリの中に実装すると決めた。実装の場所を `voxid-shm` に変え、`voxid` は再公開する。

次の ADR の決定は変えない。

- [ADR 0001](0001-crate-layout-cli-and-plaintext-config.md): `voxid` が仮想デバイスの抽象化を提供することは、再公開により保つ。
- [ADR 0008](0008-native-driver-install-and-permissions.md)、[ADR 0050](0050-sync-virtual-device-name-to-os.md)、[ADR 0106](0106-sync-virtual-devices-to-macos-hal-driver.md): バンドルの識別子、共有メモリの版、配置、名前は変えない。
- [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md): `windows.rs` と `SharedShmArena` は `voxid` に残すので、そのファイルを読むテストも変わらない。
- [ADR 0225](0225-module-responsibilities-and-layering.md): 同 ADR が後に回したコアの分割 (監査の `F09`) は、本 ADR では行わない。
- [ADR 0236](0236-save-windows-rust-cache-outside-ci-budget.md) と [ADR 0245](0245-shard-slow-ci-test-jobs.md): パッケージを一つ足すだけで、不変条件は変えない。

### 更新する文書

`docs/specifications.md` の次の箇所を直す。

- 「リポジトリ構成」: クレートの数を 6 にし、表に `crates/voxid-shm/` を足す。
- `voxid::backend` の段落 (74 行目): 共有メモリとリングバッファの実装が `voxid-shm` にあり、`voxid` が再公開することを足す。
- ドライバーの版とバイト列の段落 (965 から 969 行目): 本体の版か `voxid` のコードを変えるとバイト列が変わりうるという記述を、`I3` に挙げたものが変わったときに限ると直す。

`README.md` と `README.ja.md` は、ドライバーが変わったときだけ音が途切れるという [ADR 0248](0248-skip-reinstalling-identical-hal-driver.md) の記述のままでよい。

## 実装しないこと

- 共有メモリの配置、版、名前と、ドライバーの振る舞いは変えない。
- `voxid` のほかの部分は分けない。
- `voxid-pipewire` の依存は `voxid` のままにする。`Voxid.driver` に入らないためである。
- 四通りのバイト列の比較は、CI に入れない。release ビルドが何度も要るためである。

## 型とデータ構造

型と関数の定義は変えず、置き場所だけを変える。
依存の向きは次のとおりである。

- `voxid-hal-driver` は `voxid-shm` に依存する。
- `voxid` は `voxid-shm` に依存する。
- `voxid-cli`、`voxid-gui`、`voxid-pipewire` は、今と同じく `voxid` に依存する。
- `voxid-shm` は、ワークスペースのほかのクレートに依存しない。

`crates/voxid-shm/Cargo.toml` は次のとおりとする。

```toml
[package]
name = "voxid-shm"
description = "Shared memory layout and ring buffers shared by voxid and its macOS HAL driver"
# Separate from the workspace version so that a release of voxid does not change
# Voxid.driver (root ADR 0249).
version = "0.1.0"
edition.workspace = true
license.workspace = true
repository.workspace = true

[target.'cfg(unix)'.dependencies]
libc = "0.2"
```

## 不変条件

- `I1`: `aarch64-apple-darwin` 向けの `voxid-hal-driver` が、`dev-dependencies` を除いて依存するパッケージは、推移的な依存も含めて `voxid-shm` と `libc` だけである。
- `I2`: `voxid-shm` と `voxid-hal-driver` の `Cargo.toml` の `version` は、直に書いた文字列であり、ワークスペースの版を継がない。
- `I3`: `voxid-hal-driver` と `voxid-shm` のソース、`build-driver-bundle.sh`、`libc` の版と feature、ツールチェーン、プロファイルが同じなら、アドホック署名の `Voxid.driver` は、リポジトリの置き場所、`--target` の有無、`--workspace` でビルドしたか、本体の版、`voxid` クレートのコードによらず、同じバイト列になる。
- `I4`: `voxid-shm` へ移した型と定数は、移す前の `voxid::backend` と `voxid::driver` のパスからも使え、`voxid-shm` のものと同じ型である。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| ドライバーの `[dependencies]` に `voxid` を足す | `I1` のテストが失敗する | I1 |
| `voxid-shm` に `libc` のほかの依存を足す | `I1` のテストが失敗する | I1 |
| `voxid` をドライバーの `[dev-dependencies]` だけに置く | `I1` のテストが通る | I1 |
| `voxid-shm` に `version.workspace = true` と書く | `I2` のテストが失敗する | I2 |
| 本体の版だけを上げる | 同じバイト列 | I3 |
| `voxid` に、ドライバーが使わない `format!` を使う関数を足す | 同じバイト列 | I3 |
| `voxid-shm` に関数を足す | 違うバイト列でもよい | I3 |

## 受けいれ条件

- `A1`: 「試作」に挙げた四通りの手順で実装後のコードをビルドした `Voxid.driver` が、すべて `diff -r` で一致する (`I3`)。これで [ADR 0248](0248-skip-reinstalling-identical-hal-driver.md) A3 も満たす。
- `A2`: `I1`、`I2`、`I4` のテストが、Linux の `build-and-test` で通る。
- `A3`: 移す前にあったテストが、`voxid` か `voxid-shm` にすべて残り、`cargo test --workspace` が通る。
- `A4`: `wasi-test`、`windows-test`、`wasm-web` のジョブが通り、[ADR 0245](0245-shard-slow-ci-test-jobs.md) I1、I2、I4 のテストが `voxid-shm` を含めて通る。
- `A5`: macOS の実機で、本 ADR のドライバーを導入した後、仮想デバイスが Audio MIDI 設定に現れ、音が通る。

## テスト設計

- `crates/voxid-hal-driver/tests/adr0249_driver_dependencies.rs`: `adr0249_i1_…` で、`cargo tree --package voxid-hal-driver --edges no-dev --target aarch64-apple-darwin --prefix none --locked` を動かし、パッケージの名前の集合を比べる。試作では macOS で通り、`[dependencies]` に `voxid` を足すと失敗した。Linux では動かしていないので、CI で確かめる。
- `crates/voxid/tests/adr0249_shm_crate.rs`: `adr0249_i2_…` で、二つの `Cargo.toml` を TOML として読み、`version` が文字列であることを確かめる。`adr0249_i4_…` で、`voxid_shm::DeviceId` を `voxid::backend::DeviceId` として渡すような、同じ型でなければコンパイルできないコードを、移した型ごとに書く。
- 移すテストの名前は変えない。確かめる不変条件が変わらないためである。
- `A1`: 実装のときに手で動かし、コマンドと SHA-256 を PR に書く。毎回の CI では、`I1` と `I2` のテストで退行を防ぐ。
- `A5`: [ADR 0248](0248-skip-reinstalling-identical-hal-driver.md) の `A6` の手順と同じなので、両方を実装した版の `.pkg` で一度だけ、メンテナーが確かめる。

## 代替案

| 案 | 良い点 | 退けた理由 |
| --- | --- | --- |
| `I8` を「同じソースと同じ手順」に狭める | コードを変えない | 版を上げたリリースで再起動が起きうる。[ADR 0248](0248-skip-reinstalling-identical-hal-driver.md) の目的を、同じ版の入れ直しでしか果たせない |
| fat LTO と `codegen-units=1` を使う | 設定だけで済む | 版を上げると一致しなかった |
| `voxid` の版を固定する | 設定だけで済む | 本体の版がリリースと合わなくなる。コードの追加と feature の違いによる不一致も残る |
| CI でもドライバーだけを別にビルドする | feature の違いは消える | 版とコードの追加による不一致が残る |
| ドライバーのソースのハッシュを `Info.plist` に書いて比べる | バイト列の再現性が要らない | [ADR 0248](0248-skip-reinstalling-identical-hal-driver.md) が退けたとおり、ハッシュの範囲を保つ手間が要り、漏れると変わったドライバーが入らない |
| `backend/` の全体を移す | ファイルを分けずに済む | `windows.rs` が `crate::win32` に依存する。ドライバーが使わないコードの変更でも、ドライバーが変わりうる |
| ドライバーに共有メモリのコードを複製する | クレートを増やさない | 配置の定義が二つになり、ずれると共有メモリが壊れる |

## トレードオフ

- `voxid-shm` を変えると、ドライバーが使わない部分の変更でも、ドライバーのバイト列が変わりうる。そのときは、今と同じく再起動する。
- `libc` の版は、`Cargo.lock` でアプリと共有する。`libc` を更新すると、ドライバーも変わりうる。アプリの依存が `libc` の feature を足したときも、ワークスペース全体のビルドでは同じである。
- 同じ型に、`voxid_shm` と `voxid::backend` の二つのパスができる。新しいコードは、ドライバーでは `voxid_shm`、ほかでは `voxid::backend` を使う。
- `TestUmaskGuard` が二つになる。テストの補助なので、共通のクレートは作らない。
- `I3` は、この版のコンパイラで四通りを比べて確かめた性質であり、コンパイラが保証するものではない。破れても、違うドライバーとして置き換えるだけで、古いドライバーは残らない。

## 参考文献

- [ADR 0248: 同じ `Voxid.driver` の入れ直しと `coreaudiod` の再起動を省く](0248-skip-reinstalling-identical-hal-driver.md)
- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0245: 通常 CI の遅いテストのジョブを二つの組に分ける](0245-shard-slow-ci-test-jobs.md)
