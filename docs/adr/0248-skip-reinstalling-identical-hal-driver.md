# ADR 0248: 同じ `Voxid.driver` の入れ直しと `coreaudiod` の再起動を省く

Status: superseded-pending {"changes":[{"part":"実装すること / 5.（四つ目の対策として、ドライバーが使う共有メモリのコードを voxid-shm に分ける）","by":["docs/adr/0249-split-shared-memory-crate-from-core.md"],"kind":"supplement"}],"depends":["docs/adr/0008-native-driver-install-and-permissions.md","docs/adr/0014-gui-driver-install-and-permission-actions.md","docs/adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md","docs/adr/0202-cross-platform-installer-and-uninstaller.md"]}

## 文脈

macOS の `.pkg` で Voxid を更新すると、ドライバーが変わっていなくても Mac 全体の音が途切れる。
`.pkg` の `postinstall` は、更新のたびに `voxid driver install` を root で呼ぶ。
このコマンドは、入っているドライバーと比べずに `Voxid.driver` を置き換え、`coreaudiod` を再起動する。
`coreaudiod` は macOS の音声を受け持つデーモンなので、再起動の間はほかのアプリの音も止まる。

2026-12-23 の更新では、音が途切れただけでなく、更新の後もシステム音声が出なかった。
このとき入れたドライバーの実行ファイルは、更新前のものと同じだった。
つまり、この再起動は要らなかったと考えられる。

本 ADR は、`voxid driver install` が、同じドライバーの入れ直しと再起動を省くように決める。
あわせて、ドライバーのコードが同じでも、ビルドの場所やアプリの変更でバイト列が変わる問題を直す。

本 ADR では、次の語を使う。

- 導入済みのバンドル: `/Library/Audio/Plug-Ins/HAL/Voxid.driver`。
- 新しいバンドル: `--bundle` で渡されたバンドル。
- 主実行ファイル: バンドルの `Contents/MacOS/` にある、`CFBundleExecutable` が指すファイル。
- CDHash: macOS のコード署名が持つハッシュ。コードと `Info.plist` などのハッシュをまとめた表 (CodeDirectory) から計算する。
- install name: macOS の動的ライブラリが自分の中に持つ、自分のパスの文字列。
- ローカルシンボル: 主実行ファイルの外からは使わない関数やデータの名前。実行には要らず、クラッシュの記録を読むときに使う。

## 指示者が決める点

1. 二つのバンドルが同じかを、何で判定するか。比べた内容は「代替案」に書く。
   - A（推す案）: バンドル全体をバイト列で比べ、主実行ファイルだけが違うときは CDHash で比べる。証明書で署名すると、中身が同じでも署名の時刻でバイト列が変わりうるためである。
   - B: バイト列だけで比べる。実装は小さいが、証明書で署名する配布では省けないおそれがある。
2. GUI の `Install Driver`、`Update Driver`、`Reinstall / Update Driver` でも省くか。
   - A（推す案）: 省かない。GUI は新しい `--force` を付けて呼ぶ。利用者が入れ直しを選んだときは、直すための再起動を期待しているためである。
   - B: 省く。押しても何も起きないことがあり、GUI から修復する手段が無くなる。
3. ドライバーのコードが同じでもバイト列が変わる問題を、本 ADR で直すか。変わる原因は、ビルドした場所、アプリ側のコードの追加、本体の版の三つである。
   - A（推す案）: 三つとも直す。ドライバーの版は、本体の版から切り離す。直さないと、別の worktree で作った `.pkg` や、版を上げたリリースでは省けない。直した版を入れる最初の一回は、再起動が要る。
   - B: 場所とコードの追加だけを直す。ドライバーの版は本体と揃うが、版を上げたリリースでは必ず再起動する。
   - C: 直さない。同じ場所でビルドし、変更がたまたま影響しないときだけ省ける。

以下は、三つとも推す案を採ったときの内容である。

## 調査した事項

コードは `main` の `2c1b0bc` で読んだ。
以下の `driver/` は `crates/voxid/src/driver/` を、`cli/` は `crates/voxid-cli/src/` を指す。

### 今の導入の流れ

- `.pkg` の `postinstall` は `"$VOXID_BIN" driver install --bundle "$DRIVER_SRC"` を呼ぶ (`scripts/macos/build-macos-pkg.sh:145`)。
- `plan_install` は、導入済みのバンドルの有無だけを見て手順を作る (`driver/mod.rs:549-591`)。中身は比べない。`--no-restart` が無ければ、最後に必ず `RestartCoreAudio` を足す (`driver/mod.rs:586-588`)。
- `RestartCoreAudio` は `/usr/bin/killall coreaudiod` を実行し、OS の既定のデバイスを元に戻す (`driver/inspect.rs:1245-1265`)。
- 配置では、所有者を `root:wheel`、ディレクトリと `Contents/MacOS` の下のファイルを `755`、ほかのファイルを `644` にする (`driver/inspect.rs:1299-1330`)。
- 削除は、導入済みのバンドルがあるときだけ再起動する (`driver/mod.rs:595-610`)。無いときは、権限を確かめる前に終了コード 0 で終わる (`cli/driver_cmd.rs:232-235`)。
- macOS のほかでは、`driver install` は何もせずに終了コード 0 で終わる (`cli/driver_cmd.rs:160-166`)。Windows の GUI は MSI などのインストーラーを起動し、このコマンドを使わない (`driver/inspect.rs:607-638`)。

### GUI の導入の流れ

- GUI の導入は、管理者の認証の後に `voxid driver install --bundle <パス>` を呼ぶ (`driver/inspect.rs:948-955`)。
- `Install Driver` は未導入のとき、`Update Driver` は共有メモリの版が合わないときに出る (`crates/voxid-gui/src/app/driver_setup_adapter.rs:346-363`)。`Fix` から開く診断の画面も同じ条件で出す (`crates/voxid-gui/src/degraded.rs:951-974`)。
- 版が合っているときも、設定の画面には `Reinstall / Update Driver` が出る (`crates/voxid-gui/src/app/views/settings.rs:1489-1504`)。同じドライバーを入れ直す経路は、GUI ではこれだけである。
- 導入に成功すると、GUI は音声の入出力を再起動する (`crates/voxid-gui/src/app/driver_setup_adapter.rs:126-131`)。

### 2026-12-23 の更新の記録

`log show`、`daemon.log`、`cmp`、および指示者の実機での操作から、次の事実が分かっている。

- 17:13:04 に、`.pkg` の更新で `coreaudiod` が再起動した。新しい PID は 52756 である。
- 入れたドライバーの主実行ファイルは、更新前に入っていたものと `cmp` で一致した。
- 更新の後、システム音声が出なかった。OS の出力デバイスを選び直すと出た。
- 17:15:47.993 に FOSTEX への出力が始まり、17:15:48.011 に `coreaudiod` が `Starting tap after waiting for writers` を記録した。
- その前の二つのエンジン (17:13:20 と 17:14:43 に開始) では、システム音声を取り込むタップは待機していた。

次は推測である。
再生中のアプリの出力が `coreaudiod` の再起動で止まったままになり、デバイスの選び直しで再開した。
どのアプリの出力が止まったかは、特定できていない。

### `coreaudiod` が導入済みのバンドルを読んだか

`coreaudiod` の開始時刻とバンドルの ctime (ファイルの属性か名前が最後に変わった時刻) を比べると、配置の後に `coreaudiod` が起動したかが分かる。

- `sysctl` の `KERN_PROC_ALL` は、root でなくても `coreaudiod` の開始時刻をマイクロ秒の単位で返した。値は `1798013584.326618` で、PID は 52756 だった。
- 導入済みのバンドルのディレクトリの ctime は `1798013583.067326` で、`coreaudiod` の開始より約 1.3 秒前だった。
- ディレクトリの名前を変えると、ctime が変えた時刻に更新された (APFS で `mv` の前後を `stat` で比べた)。配置の最後の手順は名前の変更なので、ctime は配置の時刻になる。

### ドライバーのビルドの再現性

`git archive` で取り出したソースを二つの場所 (`a` と `b`、パスの長さは同じ) に置き、`scripts/macos/build-driver-bundle.sh` でビルドして、`diff -r` と `shasum -a 256` で比べた。
環境は `rustc 1.100.1`、`aarch64-apple-darwin`、release プロファイルである。
署名はすべてアドホック (証明書を使わない署名) である。

| 比べたもの | 結果 |
| --- | --- |
| `a` でビルドし、`target` を消してもう一度ビルド | 一致 (`0ee648ae…`) |
| 同じソースを `a` と `b` でビルド | 主実行ファイルだけが違う (49 バイト) |
| `b` で、`2c1b0bc` と 5 つ前と 20 前のマージの版をビルド | 三つとも一致 (`8a88bb36…`) |
| `b` で、`crates/voxid/src/install.rs` の先頭に注釈を 2 行足す | 足す前と一致 |
| `b` で、`install.rs` にドライバーが使わない関数と静的変数を足す | 主実行ファイルだけが違う (`22f5a92f…`) |
| `b` で、本体の版を `0.1.0` から `0.1.1` に上げる | 主実行ファイル (`90f575ce…`) と `Info.plist` が違う |

ドライバーは `voxid` クレートに依存する (`crates/voxid-hal-driver/Cargo.toml`) ので、アプリだけの変更でも変わることがある。
変わる原因は、次の三つである。

- 場所: install name が、`target` の下の絶対パスになる (`otool -D`)。導入済みのバンドルの install name も、ビルドした worktree の絶対パスだった (`…/voxid/.worktrees/adr-0241-merge-unsaved/target/…`)。
- コードの追加: ローカルシンボルの名前に入るハッシュが変わる (`nm`)。機械語 (`__TEXT,__text`) は一致した。
- 本体の版: ローカルシンボルの名前のハッシュと、`Info.plist` の版が変わる。`Info.plist` の版は、リポジトリのルートの `Cargo.toml` から取る (`scripts/macos/build-driver-bundle.sh:106`)。機械語は一致した。

三つの原因を取り除くと、どの場合も一致した。
取り除く方法は「実装すること」の 5 に書く。

| 取り除いた後に、`a` でのビルドと比べたもの | 結果 |
| --- | --- |
| 同じソースを `b` でビルド | 一致 (`3a462531…`) |
| `b` で、`install.rs` に同じ関数と静的変数を足す | 一致 |
| `b` で、本体の版を `0.1.1` に上げる | 一致。`Info.plist` の版は `0.1.0` のまま |

リリースの CI は、ワークスペース全体をビルドした成果物を使う (`--skip-build`、`.github/workflows/release-and-nightly.yml:81`)。
この経路で作ったドライバーが、`build-driver-bundle.sh` だけで作ったものと一致するかは確かめていない。

### 署名とバイト列

- `build-driver-bundle.sh` はアドホック署名を付け (`scripts/macos/build-driver-bundle.sh:151`)、`build-app-bundle.sh` がドライバーを署名し直す (`scripts/macos/build-app-bundle.sh:267-271`)。
- 同じバンドルに 1 秒おいて 2 回アドホック署名を付けると、バンドル全体が一致した。
- 証明書を指定すると、署名に `--timestamp` が付く (`scripts/macos/build-app-bundle.sh:258-263`)。この署名は時刻を含むので、署名のたびにバイト列が変わると考えられる。CDHash は時刻を含まないので変わらないと考えられる。どちらも実測していない。

## 実装すること

### 1. 導入の前に比べる

`voxid driver install` は、今の検証 (バンドルの形と共有メモリの版) に通った後、導入済みのバンドルと新しいバンドルを比べ、次の三つから動作を選ぶ。

- 置き換え: 今と同じ手順で置き換え、`coreaudiod` を再起動する。
- 再起動だけ: ファイルを変えず、`coreaudiod` だけを再起動する。
- 何もしない: ファイルを変えず、再起動もしない。

次の条件をすべて満たすとき、導入済みのバンドルは新しいバンドルと同じとみなす。

1. ファイルとディレクトリの相対パスの集合が等しい。
2. シンボリックリンクなど、通常のファイルでもディレクトリでもないものが、どちらにも無い。
3. すべてのファイルのバイト列が等しい。ただし、主実行ファイルだけが違うときは、両方が `codesign --verify --strict` に通り、CDHash が等しければ、同じとみなす。
4. 導入済みのバンドルの所有者とモードが、配置のときに付ける値と等しい。

比べる途中で読み込みか `codesign` に失敗したときは、違うとみなして置き換える。
この場合は、今と同じ動作になるだけで済む。

対象は `Info.plist` と `_CodeSignature` を含むバンドル全体である。
`Info.plist` だけが変わっても、版と共有メモリの版の表示や、プラグインの登録が変わるためである。
更新日時と拡張属性は比べない。

### 2. 読み込まれていないときは再起動する

バンドルが同じでも、`coreaudiod` が配置より後に起動していなければ、再起動だけを行う。
`--no-restart` で入れた後や、配置の後の `killall` が失敗した後は、ファイルが同じでも古いドライバーが動いているためである。

`coreaudiod` の開始時刻が、導入済みのバンドルのすべての項目の ctime より後なら、配置より後に起動したとみなす。
開始時刻は `sysctl` の `KERN_PROC_ALL` から取る。
`coreaudiod` という名前のプロセスが二つ以上あれば、最も早い開始時刻を使う。
時刻が等しいときと、取得に失敗したときは、再起動だけを行う。
`coreaudiod` が動いていないときは、次に起動したときに導入済みのバンドルを読むので、何もしない。

`coreaudiod` が起動の後にドライバーの読み込みに失敗したことは、この方法では分からない。
同じファイルで再起動しても直る見込みが薄いので、自動では扱わず、`--force` に任せる。

### 3. `--force` を足す

`voxid driver install --force` は、比べずに置き換えを選ぶ。
GUI の導入 (`build_osascript_install_script`) は、いつも `--force` を付ける。
`.pkg` の `postinstall` は `--force` を付けない。

### 4. 権限と出力

「何もしない」を選んだときは、root でなくても終了コード 0 で終わる。
`driver uninstall` が、消すものが無いときに権限を確かめずに終わるのと同じである。
再起動だけのときは、置き換えと同じく root が要る。
権限が無いときに示す `sudo` のコマンドには、指定された `--force` と `--no-restart` を含める。

`--dry-run` は、選んだ動作の手順を表示する。
手順が空のときは、「何もしない」の文面を表示する。

### 5. ドライバーのバイト列から、コードと関係のない違いを取り除く

次の三つを変える。

1. `crates/voxid-hal-driver` に `build.rs` を足し、macOS 向けの `cdylib` を `-Wl,-install_name,@rpath/Voxid` でリンクする。
2. 同じ `build.rs` で `-Wl,-x` も渡し、ローカルシンボルを主実行ファイルに残さない。
3. `crates/voxid-hal-driver/Cargo.toml` の `version` を、ワークスペースの版から切り離して `0.1.0` で始める。`build-driver-bundle.sh` は、この版を `Info.plist` に書く。

ドライバーの版は、ドライバーの振る舞いを変えたときに上げる。
上げ忘れても、バイト列が違えば置き換えるので、古いドライバーが残ることはない。
ドライバーとエンジンの互換性は共有メモリの版だけで決まる (`driver/mod.rs:515-533`) ので、本体と版が違っても動作は変わらない。

`coreaudiod` はバンドルのパスからプラグインを読むので、install name とローカルシンボルは読み込みに影響しないと考えられる。
実機では確かめていないので、`A6` で確かめる。

### 変える決定

採択のときに、次の決定への変更をステータスの行に記録する。

- [ADR 0008](0008-native-driver-install-and-permissions.md): 導入は必ず置き換えて再起動するという手順、root でないときは必ず終了コード 77 で終わるという決定、`driver install --help` の文面を変える。同 ADR の `I4` は、動作が「置き換え」のときに限る。主実行ファイルの署名だけが違うときは、置き換えないためである。`I1`、`I5`、`I6` は変えない。
- [ADR 0014](0014-gui-driver-install-and-permission-actions.md): GUI が組み立てるコマンドに `--force` を足す。
- [ADR 0202](0202-cross-platform-installer-and-uninstaller.md): 更新のたびにドライバーを差し替えて `coreaudiod` に読み直させるという手順を、ドライバーが変わったときに限る。

次の ADR の決定は変えない。

- [ADR 0009](0009-gui-engine-and-metering-integration.md): `build-driver-bundle.sh` が `Info.plist` に `CFBundleShortVersionString` を書くことは変えない。同 ADR は、どの版を書くかを決めていない。
- [ADR 0113](0113-fix-hal-driver-update-reload-and-coreaudio-properties.md) と [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md): GUI の導入は必ず再起動を伴うので、導入の後に音声の入出力を再起動する決定がそのまま成り立つ。
- [ADR 0115](0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md): 再起動するときの、既定のデバイスの保存と復元は変えない。
- [ADR 0124](0124-coreaudiod-restart-io-recovery.md): 再起動を検知して回復する仕組みは変えない。
- [ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md): `codesign` も絶対パス `/usr/bin/codesign` で呼ぶ。
- [ADR 0217](0217-macos-installer-appledouble-exclusion-and-diskutil-dmg.md): `.pkg` の中身と署名の扱いは変えない。

### 更新する文書

- `docs/specifications.md`: `voxid driver install` の行 (334 行目) に `--force` と、省く条件を足す。権限と再起動の段落 (364 から 366 行目) と、`.pkg` の段落 (937 行目) を直す。
- `README.md` と `README.ja.md`: `.pkg` の更新では、ドライバーが変わったときだけ Mac の音が短く途切れることを足す。

## 実装しないこと

- ドライバーが変わったときの再起動と、その後にほかのアプリの音が戻らない問題は扱わない。原因が推測に留まるためである。
- 削除は変えない。`voxid driver uninstall` と `scripts/macos/uninstall-voxid.sh` は、今と同じく再起動する。
- Linux と Windows の動作は変えない。`--force` は受け付けるが、何も変わらない。
- 旧名のドライバーは扱わない。バンドル名は [ADR 0008](0008-native-driver-install-and-permissions.md) が `Voxid.driver` に固定しており、`driver/` と `scripts/macos/` に旧名の扱いは無い。
- 中断した導入の残り (`.Voxid.driver.staging` と `.Voxid.driver.previous`) は、「何もしない」と「再起動だけ」では消さない。名前が `.driver` で終わらないためである。
- 導入済みの `Info.plist` が壊れているときの動作は直さない。今のコードはこれを未導入とみなすので (`driver/inspect.rs:169-172`)、空でないディレクトリへの名前の変更が失敗すると考えられる。
- `.pkg` の `postinstall` は変えない。

## 型とデータ構造

`driver/mod.rs` に、入出力をしない次の型と関数を足す。

```rust
/// 導入済みのバンドルと新しいバンドルを比べた結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleMatch {
    Same,
    /// 未導入、中身か所有者かモードの違い、または比べるときの失敗。
    Different,
}

/// `coreaudiod` が導入済みのバンドルの配置より後に起動したか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreAudioLoad {
    StartedAfterInstall,
    /// 配置より前か同時に起動した。または時刻を取れなかった。
    StartedBeforeOrUnknown,
    NotRunning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallAction {
    Replace,
    RestartOnly,
    Nothing,
}

pub const fn decide_install_action(
    bundle: BundleMatch,
    load: CoreAudioLoad,
    force: bool,
) -> InstallAction;

pub fn plan_install(
    bundle: &DriverBundleInfo,
    hal_dir: &Path,
    installed: &DriverInstallState,
    action: InstallAction,
    restart: bool,
) -> InstallPlan;
```

`driver/inspect.rs` に、バンドルを比べる関数と、`coreaudiod` の開始時刻を取る関数を足す。
比べる関数は、期待する所有者の UID と GID、および CDHash を取る処理を引数で受け取る。
テストが root と `codesign` を使わずに済むようにするためである。

## CLI の呼び出しとヘルプ

```text
voxid driver install --bundle <PATH> [--force] [--dry-run] [--no-restart]
```

```sh
$ sudo voxid driver install --bundle target/release/Voxid.driver
$ sudo voxid driver install --bundle target/release/Voxid.driver --force
```

`voxid driver install --help` は次の文面を出す。

```text
Install or update the HAL driver bundle (macOS, requires sudo)

Copies the bundle to /Library/Audio/Plug-Ins/HAL/Voxid.driver, sets
root:wheel ownership, and restarts coreaudiod. Audio in all apps stops
briefly while coreaudiod restarts.
If the same driver is already installed and loaded, changes nothing and
does not restart coreaudiod.

Usage: voxid driver install [OPTIONS] --bundle <PATH>

Options:
      --bundle <PATH>  Path to the built Voxid.driver bundle
      --force          Reinstall and restart coreaudiod even if the driver is unchanged
      --dry-run        Print the steps without changing anything
      --no-restart     Do not restart coreaudiod (restart or reboot later)
  -h, --help           Print help

Exit status:
  0   installed, updated, or already up to date (or nothing to do on Linux)
  65  the bundle is not a valid Voxid driver bundle
  66  the bundle path does not exist
  69  not supported on this platform
  74  a file operation failed; the previous driver was restored
  76  the bundle's shared-memory protocol version differs from this voxid
  77  administrator rights are required; nothing was changed
```

動作は次の表で決まる。
「読み込み済み」は、`coreaudiod` が配置より後に起動したか、動いていないことを指す。

| 導入済みのバンドル | 読み込み済み | `--force` | 動作 | root |
| --- | --- | --- | --- | --- |
| 無い、または違う | 問わない | 問わない | 置き換え | 要る |
| 同じ | はい | 無し | 何もしない | 要らない |
| 同じ | いいえ | 無し | 再起動だけ | 要る |
| 同じ | 問わない | 有り | 置き換え | 要る |

`--no-restart` は、どの動作からも再起動を除く。
再起動だけのときに付けると手順が空になるので、root は要らない。

標準出力の文面は次のとおりである。
どれも終了コードは 0 である。

| 動作 | 文面 |
| --- | --- |
| 置き換え | 今の文面 (`installed Voxid.driver (…)` か `updated Voxid.driver: … -> …`) |
| 再起動だけ | `Voxid.driver is already up to date (0.1.0); restarted coreaudiod to load it.` |
| 何もしない | `Voxid.driver is already up to date (0.1.0); nothing was changed.` |

再起動だけのときに `--no-restart` を付けると、「何もしない」の文面を標準出力に、再起動していないという今の注意を標準エラー出力に出す。

## 不変条件

- `I1`: バンドルが `Same`、`coreaudiod` が `StartedAfterInstall` か `NotRunning` で、`--force` が無いとき、計画は空であり、`PrivilegedOps::apply` は一度も呼ばれない。
- `I2`: バンドルが `Different` か `--force` が有るとき、計画は本 ADR より前の `plan_install` が同じ入力で作る計画と等しい。
- `I3`: バンドルが `Same`、`coreaudiod` が `StartedBeforeOrUnknown` で、`--force` が無いとき、計画は `RestartCoreAudio` の一つだけであり、`--no-restart` を付けると空である。
- `I4`: 比べる関数が `Same` を返すのは、相対パスの集合、主実行ファイルを除く全ファイルのバイト列、所有者、モードが等しく、主実行ファイルのバイト列か、検証に通った CDHash が等しいときに限る。
- `I5`: 比べる途中の読み込みか CDHash の取得が失敗したとき、結果は `Different` である。
- `I6`: `StartedAfterInstall` になるのは、最も早い `coreaudiod` の開始時刻が、導入済みのバンドルの全項目の ctime の最大より後のときに限る。
- `I7`: GUI が組み立てる導入のコマンドは `--force` を含み、`.pkg` の `postinstall` は含まない。
- `I8`: ドライバーの機械語、データ、版とツールチェーンが同じなら、アドホック署名の `Voxid.driver` は、リポジトリの置き場所、本体の版、`voxid` クレートのドライバーが使わないコードによらず、同じバイト列になる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 未導入 | 置き換え | I2 |
| 同じバンドルで読み込み済み | 計画は空 | I1 |
| 同じバンドルで `coreaudiod` が動いていない | 計画は空 | I1 |
| 同じバンドルで `--force` | 置き換え | I2 |
| 主実行ファイルの 1 バイトが違い、CDHash も違う | `Different` | I4 |
| 主実行ファイルのバイト列が違い、CDHash が等しい | `Same` | I4 |
| `Info.plist` の 1 バイトだけが違う | `Different` | I4 |
| ファイルが一つ多い、または一つ少ない | `Different` | I4 |
| 空のディレクトリが一つ多い | `Different` | I4 |
| 中身は同じで、モードか所有者が違う | `Different` | I4 |
| シンボリックリンクを含む | `Different` | I4 |
| 読めないファイルがある、または `codesign` が失敗する | `Different` | I5 |
| 開始時刻が ctime の最大と等しい | `StartedBeforeOrUnknown` | I3, I6 |
| 開始時刻が ctime の最大より 1 マイクロ秒後 | `StartedAfterInstall` | I1, I6 |
| `coreaudiod` が二つあり、片方だけが配置より後 | `StartedBeforeOrUnknown` | I6 |

## 受けいれ条件

- `A1`: `I1` から `I7` のテストが、root と実物の `coreaudiod` を使わずに通る。
- `A2`: `voxid driver install --help` が本 ADR の文面を出し、終了コード 0 で終わる。
- `A3`: 同じソースを二つの違うディレクトリでビルドしたもの、`voxid` クレートにドライバーが使わない関数を足したもの、本体の版だけを上げたもののバンドルが、すべて `diff -r` で一致する (`I8`)。
- `A4`: macOS の実機で、同じ `.pkg` を続けて二度入れたとき、二度目の前後で `coreaudiod` の PID が変わらず、再生中の音が途切れない。
- `A5`: macOS の実機で、同じ証明書で 2 回署名した同じドライバーの CDHash が一致し、2 回目に署名したものを `driver install` で入れても `coreaudiod` の PID が変わらない。
- `A6`: macOS の実機で、「実装すること」の 5 を入れたドライバーを導入した後、仮想デバイスが Audio MIDI 設定に現れ、音が通る。
- `A7`: macOS の実機で、設定の画面の `Reinstall / Update Driver` を押すと、同じドライバーでも `coreaudiod` の PID が変わり、Voxid の音声の入出力が戻る。

## テスト設計

自動テストは、一時ディレクトリに作ったバンドルと、呼ばれた手順を記録するだけの `PrivilegedOps` を使う。
`sudo`、`killall`、実物の `/Library/Audio` は使わない。

- `driver/tests.rs`: `adr0248_i1_…` から `adr0248_i6_…` を足す。動作の決定は、三つの入力のすべての組み合わせで確かめる。比べる関数には、期待する所有者として実行中のユーザーを、CDHash として決まった値か失敗を渡す。時刻の比較は、時刻を引数で受け取る関数で確かめる。
- `driver/tests.rs`: `adr0248_i7_…` で、GUI のコマンドの文字列と、`build-macos-pkg.sh` の `postinstall` の行を確かめる。
- `crates/voxid-cli/tests/driver_cli.rs`: ヘルプの文面のテストを直し、変えた側の `adr0248_a2_…` に分ける。`VOXID_HAL_DIR` を一時ディレクトリに向けて `--force --dry-run` の手順も確かめる。一時ディレクトリの所有者は root でないので、「何もしない」は CLI のテストでは確かめず、文面を作る関数の単体テストで確かめる。
- `A3`: release ビルドが何度も要るので、毎回の CI には入れず、実装のときに手で動かして結果を PR に書く。PR ごとの CI には macOS のジョブが無いので、リリースと毎晩の CI (`.github/workflows/release-and-nightly.yml`) の macOS のジョブで、`otool -D` が `@rpath/Voxid` を示し、`nm` にローカルシンボルが無いことを確かめる。

実機の確認は、メンテナーが次の手順で行う。

1. `A6`: 実装した版の `.pkg` を入れる。この一回は、バイト列が変わるので再起動する。Audio MIDI 設定で仮想デバイスを見て、音を通す。
2. `A4`: 音楽を再生したまま、`pgrep -x coreaudiod` の値を控える。同じ `.pkg` をもう一度入れ、値が変わらないことと、音が途切れないことを確かめる。
3. `A7`: 設定の画面で `Reinstall / Update Driver` を押し、`pgrep -x coreaudiod` の値が変わることを確かめる。
4. `A5`: 証明書を指定して `build-app-bundle.sh` を二回動かし、`codesign -dvvv` の `CDHash` を比べる。一回目のドライバーを入れた後に二回目のものを入れ、PID が変わらないことを確かめる。

## 代替案

判定の方法を、次のとおり比べた。

| 案 | 良い点 | 退けた理由 |
| --- | --- | --- |
| 主実行ファイルのバイト列だけを比べる | 最も小さい | `Info.plist` だけの変更を見落とす |
| バンドル全体のバイト列だけを比べる | `codesign` を呼ばない | 証明書で署名し直すと、中身が同じでも違うとみなすおそれがある |
| CDHash だけを比べる | 署名の時刻に左右されない | 署名が無いか壊れているときに比べられず、いつも `codesign` に頼る |
| `CFBundleShortVersionString` を比べる | ビルドの再現性が要らない | 版を上げ忘れると、変わったドライバーが入らない。これまでの変更で、版は `0.1.0` のまま上がっていない |
| ビルドのときにソースのハッシュを `Info.plist` に書く | 署名と場所に左右されない | 依存クレートとツールチェーンを含むハッシュの範囲を保つ手間が要る。漏れると、変わったドライバーが入らない |

ほかに、次の案を退けた。

- `.pkg` の `postinstall` で比べる案: シェルで所有者や読み込みの状態まで調べることになり、`sudo voxid driver install` には効かない。
- `.pkg` で `--no-restart` を付ける案: ドライバーが変わったときも、Mac を再起動するまで古いドライバーが動く。
- 読み込みの状態を目印のファイルに残す案: Mac を再起動した後も目印が残り、要らない再起動をする。時刻の比較なら、残すものが無い。

## トレードオフ

- 同じ `.pkg` を入れ直しても、壊れた音声の状態は直らなくなる。直したいときは、GUI の `Reinstall / Update Driver` か `--force` を使う。
- 配置の後に時計が大きく戻ると、読み込みの状態を誤って判定しうる。`--force` で直せる。
- ローカルシンボルを除くので、`coreaudiod` の中でドライバーがクラッシュしたとき、記録に関数の名前が出なくなる。調べるときは、`-Wl,-x` を外して同じソースをビルドし、アドレスから関数を引く。
- `voxid driver status` と設定の画面が示すドライバーの版は、本体の版と揃わなくなる。
- Rust のツールチェーンや、ドライバーが使うコードが変われば、バイト列も変わり、今と同じく再起動する。
- 導入済みのバンドルに後から属性の変更が加わると、ctime が進み、次の導入で一度だけ余分に再起動する。

## 参考文献

- [ADR 0008: ネイティブ仮想音声コンポーネントの導入、更新、削除とマイクの権限](0008-native-driver-install-and-permissions.md)
- [ADR 0202: クロスプラットフォームの統合インストーラーおよびアンインストーラー設計](0202-cross-platform-installer-and-uninstaller.md)
- `man 1 codesign` (macOS 27.0)
