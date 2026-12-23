# ADR 0008: ネイティブ仮想音声コンポーネントの導入、更新、削除とマイクの権限

Status: superseded-pending {"changes":[{"part":"実装すること / 特権の操作は人が行う（root でないときは必ず終了コード 77 で終わる決定）","by":["docs/adr/0248-skip-reinstalling-identical-hal-driver.md"],"kind":"replace"},{"part":"実装すること / macOS の導入と更新（必ず置き換えて coreaudiod を再起動する手順）","by":["docs/adr/0248-skip-reinstalling-identical-hal-driver.md"],"kind":"replace"},{"part":"CLI の呼び出しとヘルプ（voxid driver install の構文と --help の文面）","by":["docs/adr/0248-skip-reinstalling-identical-hal-driver.md"],"kind":"replace"},{"part":"不変条件 / I4（動作が「置き換え」のときに限る）","by":["docs/adr/0248-skip-reinstalling-identical-hal-driver.md"],"kind":"replace"}]}

## 文脈

[ADR 0002](0002-virtual-audio-device-backend.md) は、macOS では `AudioServerPlugIn` を実装する `.driver` バンドルを、Linux では `PipeWire` のユーザー空間ノードを仮想音声デバイスの土台にすると決めた。
しかし [ADR 0002](0002-virtual-audio-device-backend.md) は、`.driver` バンドルを誰がどの手順で配置し、更新し、取り除くかを決めていない。
また、ドライバと `voxid` 本体（以下、エンジン）は共有メモリで音声をやり取りするため、両者の共有メモリのプロトコルが食い違ったときの扱いも決まっていない。

macOS での配置は、管理者権限を要する不可逆に近いシステム操作である。
利用者のルールでは、特権を要する操作は人が行い、エージェントや自動テストは `sudo` を実行しない。
そのため、CLI は特権の操作を自分で昇格して行わず、人が `sudo` を付けて実行したときだけ配置を行う形にする必要がある。

さらに、エンジンが物理マイクから音声を取り込むには、macOS のプライバシー保護（TCC）でマイクの利用を許可されていなければならない。
許可が無いときにエンジンが落ちたり、何も言わずに無音になったりすると、利用者は原因を突き止められない。

したがって本 ADR は、`v1.0.0-rc.1` に向けて、ネイティブの仮想音声コンポーネントを導入、更新、削除する CLI、ドライバとエンジンの互換性の確かめ、権限が無いときの失敗のしかた、およびマイクの権限の扱いを決める。

## 調査した事項

macOS の HAL プラグインの配置先は `/Library/Audio/Plug-Ins/HAL` である。
Apple のサンプル「Creating an Audio Server Driver Plug-in」の説明は、サンプルの `.driver` バンドルを `/Library/Audio/Plug-Ins/HAL` に置いて再起動するよう指示している `[1]`。
BlackHole の README も、ビルドした `BlackHoleXch.driver` を `/Library/Audio/Plug-Ins/HAL` へコピーし、`sudo killall -9 coreaudiod` で CoreAudio を再起動する手順を示している（`README.md` 135 行目と 136 行目）`[2]`。
同じ README は、この配置先がホームの `~/Library` ではなくルートの `/Library` であると注記している（`README.md` 80 行目）`[2]`。

BlackHole のインストーラは、配置の前後でバンドルの所有者と権限を整えている。
`Installer/scripts/preinstall` は `/Library/Audio/Plug-Ins/HAL` を作り、所有者を `root:wheel`、権限を `755` にする `[2]`。
`Installer/scripts/postinstall` は、配置した `.driver` の所有者を `root:wheel` にし、ディレクトリを `755`、ファイルを `644`、`Contents/MacOS` の下のファイルを `755` にする `[2]`。
アンインストーラの `Uninstaller/Scripts/postinstall` は、バンドルを `sudo rm -R` で消した後に `sudo killall coreaudiod` を実行する `[2]`。
BlackHole の `CHANGELOG.md` の 0.6.0（2024-03-22）は、postinstall で `kickstart` の代わりに `kill` を使うよう変えたと記録している `[2]`。
ただし、変えた理由は書かれていない。

手元の macOS 27.0（ビルド 26A428、arm64）で、次の事実を確かめた。
`/Library/Audio/Plug-Ins/HAL` は所有者 `root:wheel`、権限 `drwxr-xr-x` で存在する（`ls -ld` の結果）。
`coreaudiod` は `/System/Library/LaunchDaemons/com.apple.audio.coreaudiod.plist` に、`Label` が `com.apple.audio.coreaudiod`、`ProgramArguments` が `/usr/sbin/coreaudiod` の LaunchDaemon として定義されている（`plutil -p` の結果）。
`cargo` でビルドして `~/.cargo/bin` に置いたバイナリの一つは、`codesign -dv` で `flags=0x20002(adhoc,linker-signed)` と表示され、リンカによるアドホック署名が付いている。

macOS のマイクの権限について、Apple の文書から次を確かめた。
macOS 10.14 以降では、各アプリはカメラとマイクを使う前に利用者の明示の許可を得なければならず、システムは利用者の答えを覚えておく `[3]`。
マイクを使うアプリは `Info.plist` に `NSMicrophoneUsageDescription` を含めなければならない `[3][4]`。
macOS ではさらに `com.apple.security.device.audio-input` のエンタイトルメントを有効にする必要があり、キーとエンタイトルメントが無いまま許可を求めたり取り込みを始めたりすると、システムはアプリを終了させる `[3]`。
許可の状態は `AVCaptureDevice.authorizationStatus(for:)` で調べ、未決定のときだけ `AVCaptureDevice.requestAccess(for:completionHandler:)` で利用者に尋ねる `[3]`。
許可の記録は `tccutil reset <service> [bundle_id]` で消せる（`man tccutil`）。

Linux の systemd のユーザーユニットについて、次を確かめた。
`systemd.unit(5)` によると、ユーザーのマネージャーは `$XDG_CONFIG_HOME/systemd/user`（未設定なら `~/.config/systemd/user`）をユーザー設定のユニットの置き場所として読む `[5]`。
PipeWire の上流のソースは、`pipewire.service` をユーザーユニットとして systemd のユーザーユニットのディレクトリへ入れ、その中で `pipewire.socket` を `Requires=` に挙げ、`ConditionUser=!root` を指定している `[6]`。

一方で、次の点は未確認である。

- アドホック署名だけの `.driver` バンドルを、手元の macOS 27.0 の `coreaudiod` が読み込むか（未確認。受けいれ条件 `A3` で人が確かめる）。
- `/Library/Audio/Plug-Ins/HAL` の中で、名前が `.driver` で終わらないディレクトリを `coreaudiod` が無視するか（未確認。下の「実装すること」の段取りはこれを前提にしているので、`A2` で確かめる）。
- 端末から起動した CLI のマイクの許可が、CLI ではなく端末のアプリに対して記録されるか（未確認。推測としては端末のアプリに記録される）。
- `Info.plist` を持たない単体の CLI バイナリが `AVCaptureDevice.requestAccess(for:completionHandler:)` を呼んだときに終了させられるか、およびリンカで `__TEXT,__info_plist` セクションに `Info.plist` を埋めれば避けられるか（未確認。プロトタイプで確かめる）。
- 現行の macOS の設定アプリでのマイクの許可の画面の名前（未確認。Apple の文書 `[3]` は旧名の「System Preferences > Security & Privacy」を挙げている）。

## 実装すること

本 ADR は、ネイティブの仮想音声コンポーネントの導入、更新、削除の手順を、CLI の `voxid driver` と `voxid service` の二つのサブコマンド群にまとめる。
`voxid driver` は macOS の `.driver` バンドルを扱い、Linux では何もシステムに入れないことを報告する。
`voxid service` は Linux の systemd のユーザーユニットを扱う。
どちらも、[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) の CLI バイナリ `voxid` のサブコマンドとして足す。

### 特権の操作は人が行う

CLI は、どの経路でも `sudo` や `osascript` などで自分の権限を上げない。
`voxid driver install` と `voxid driver uninstall` は、実効ユーザー ID が 0 のとき、つまり人が `sudo` を付けて起動したときだけ、ファイルの変更と `coreaudiod` の再起動を行う。
実効ユーザー ID が 0 でないときは、何も変えずに終了コード 77（`EX_NOPERM`）で終わり、人がそのまま貼り付けて実行できるコマンドを標準エラー出力に出す。
このコマンドは、`sudo` の下で `PATH` が変わっても動くよう、実行中の `voxid` の絶対パスと、`--bundle` の絶対パスを使う。
エージェント、自動テスト、および CI は、`sudo` を付けた `voxid driver install` と `voxid driver uninstall` を実行しない。

### 段取りの計画と実行を分ける

導入と削除は、副作用の無い計画の生成と、その計画の実行の二段に分ける。
計画は `InstallStep` の列であり、コアライブラリ `voxid` の `voxid::driver` モジュールが、OS の API を呼ばずに作る。
計画の実行は `PrivilegedOps` トレイトを通して行い、実際のファイル操作とプロセスの再起動を行う実装は、[ADR 0002](0002-virtual-audio-device-backend.md) の macOS バックエンドと同じクレートに置く。
`--dry-run` を付けると、CLI は計画を表示するだけで実行しない。
自動テストは、一時ディレクトリを配置先とし、`coreaudiod` の再起動を記録だけする偽の `PrivilegedOps` で計画を実行する。

### macOS の導入と更新

`voxid driver install --bundle <PATH>` は、次の順に確かめてから配置する。

1. `<PATH>` が存在するディレクトリであり、名前が `.driver` で終わること。存在しなければ終了コード 66（`EX_NOINPUT`）で終わる。
2. `<PATH>/Contents/Info.plist` を読めて、`CFBundleIdentifier` が `com.github.tett23.voxid.driver` であり、`CFBundleExecutable` が指すファイルが `Contents/MacOS` の下にあり、整数のキー `VoxidShmProtocolVersion` を持つこと。満たさなければ終了コード 65（`EX_DATAERR`）で終わる。
3. `VoxidShmProtocolVersion` が、エンジンの定数 `SHM_PROTOCOL_VERSION` と等しいこと。等しくなければ終了コード 76（`EX_PROTOCOL`）で終わる。
4. 実効ユーザー ID が 0 であること。0 でなければ、上の「特権の操作は人が行う」のとおり終了コード 77 で終わる。

確かめがすべて通ったら、CLI は次の段取りで配置する。
配置先のバンドル名は `Voxid.driver` に固定する。

1. `/Library/Audio/Plug-Ins/HAL` が無ければ作り、所有者を `root:wheel`、権限を `755` にする。
2. バンドルを、同じディレクトリの一時の名前 `.Voxid.driver.staging` へコピーする。
3. 一時のバンドルの所有者を `root:wheel` にし、ディレクトリを `755`、ファイルを `644`、`Contents/MacOS` の下のファイルを `755` にする。
4. すでに `Voxid.driver` があれば、`.Voxid.driver.previous` へ名前を変える。
5. `.Voxid.driver.staging` を `Voxid.driver` へ名前を変える。
6. `.Voxid.driver.previous` があれば消す。
7. `--no-restart` が無ければ `killall coreaudiod` を実行する。

一時の名前を `.driver` で終わらせないのは、コピーの途中のバンドルを `coreaudiod` が読まないようにするためである（この前提は未確認であり、`A2` で確かめる）。
段取りの 2 から 5 のどこかで失敗したときは、一時のバンドルを消し、4 で名前を変えていれば元へ戻してから、終了コード 74（`EX_IOERR`）で終わる。
更新は導入と同じコマンドで行い、すでに入っているバンドルの版と新しい版を標準出力に出す。
`coreaudiod` の再起動の方法は、BlackHole が 0.6.0 から使う `killall` に合わせる。
再起動のあいだは、ほかのアプリの音声も途切れる。
`--no-restart` を付けたときは、バンドルを配置したまま、再起動か Mac の再起動が要ることを標準エラー出力に出して終了コード 0 で終わる。

### macOS の削除

`voxid driver uninstall` は、`/Library/Audio/Plug-Ins/HAL/Voxid.driver` を消し、`--no-restart` が無ければ `killall coreaudiod` を実行する。
バンドルが無いときは、何も変えずに入っていないことを出し、終了コード 0 で終わる。
バンドルがあり実効ユーザー ID が 0 でないときは、導入と同じく終了コード 77 で終わる。
エンジンが動いている最中に削除されたときは、[ADR 0002](0002-virtual-audio-device-backend.md) `A5` のとおり、エンジンの側のデバイスは `DeviceLifecycleState::Faulted` になって無音に縮退する。

### ドライバとエンジンの互換性

ドライバとエンジンの互換性は、共有メモリのプロトコルの版の一つの整数だけで判定する。
コアライブラリに定数 `SHM_PROTOCOL_VERSION: u32` を置き、最初の値を `1` とする。
[ADR 0002](0002-virtual-audio-device-backend.md) の `SharedRingHeader` の `version` には、この値を書く。
共有メモリの配置や意味を互換の無い形で変えるときは、この値を 1 増やす。
ドライバのクレートの版とエンジンのクレートの版が違っても、プロトコルの版が等しければ互換とみなし、`voxid driver status` は版の違いを注意として出すだけにする。

エンジンは、導入の時に加えて、実行の時にも互換性を確かめる。
エンジンは共有メモリへ接続するとき、`SharedRingHeader` の `magic` と `version` を読み、`version` が `SHM_PROTOCOL_VERSION` と等しくなければ接続しない。
接続しなかったデバイスは `DeviceLifecycleState::Faulted` として無音を出し、エンジンはパニックせずに動き続ける。
`voxid run` は、macOS で `Voxid.driver` が入っていなければ終了コード 69（`EX_UNAVAILABLE`）で、入っているバンドルのプロトコルの版がエンジンと違えば終了コード 76 で、起動の前に終わる。
どちらのときも、導入のコマンドを標準エラー出力に出す。

### マイクの権限

エンジンは、物理マイクに結び付いた入力（[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) の `InputDevice` のうち `driver_device` が物理デバイスを指すもの）を開く前に、`AVCaptureDevice.authorizationStatus(for:)` でマイクの許可の状態を調べる。
状態が未決定のときだけ、`voxid run` と `voxid-gui` は `AVCaptureDevice.requestAccess(for:completionHandler:)` で利用者に尋ねる。
`voxid driver status` は状態を読むだけで、利用者に尋ねない。
許可が拒否または制限されているときは、エンジンは終了せず、物理マイクに結び付いた入力だけを `DeviceLifecycleState::Faulted` にして無音を出し、仮想デバイスとほかの入力は動かし続ける。
このとき、エンジンは対象の入力の `id` と、設定アプリで許可を与える手順を標準エラー出力に出す。

`voxid-gui` のアプリのバンドルは、`Info.plist` に `NSMicrophoneUsageDescription` を持ち、Hardened Runtime で署名するときは `com.apple.security.device.audio-input` のエンタイトルメントを持つ。
単体の CLI バイナリにも同じキーが要るかは未確認であり、プロトタイプで確かめてから、要るならリンカで `Info.plist` を埋め込む。
`.driver` バンドルは `coreaudiod` の中で動き、物理マイクを開かないので、マイクの許可を求めない。

### Linux の扱い

Linux では、`voxid` はシステムのディレクトリに何も入れない。
仮想デバイスは、[ADR 0002](0002-virtual-audio-device-backend.md) のとおり、ユーザーのセッションで動くエンジンのプロセスが PipeWire のクライアントとして作るノードである。
`voxid driver install` と `voxid driver uninstall` は、Linux ではシステムに入れるドライバが無いことを出して終了コード 0 で終わる。
`voxid driver status` は、PipeWire のサーバーに接続できるかと、サーバーの版を出す。

`voxid service install` は、`voxid run` をユーザーのセッションで常駐させるユーザーユニットを `$XDG_CONFIG_HOME/systemd/user/voxid.service`（未設定なら `~/.config/systemd/user/voxid.service`）に書き、`systemctl --user daemon-reload` を実行する。
ユニットを有効にして起動する `systemctl --user enable --now voxid.service` は、人が実行するコマンドとして出すだけにし、CLI は実行しない。
`voxid service uninstall` は、ユニットが動いていれば止めるコマンドを出し、ユニットのファイルを消して `systemctl --user daemon-reload` を実行する。
`voxid service` は特権を要さず、`sudo` を付けて起動されたときは終了コード 77 で終わる。
書き出すユニットの中身は次のとおりとし、`ExecStart` には `voxid service install` を実行した `voxid` の絶対パスと、そのときの `--config` の絶対パスを入れる。

```ini
[Unit]
Description=voxid headless audio routing
Wants=pipewire.service
After=pipewire.service

[Service]
Type=simple
ExecStart=/home/<user>/.cargo/bin/voxid --config /home/<user>/.config/voxid/config.toml run
Restart=on-failure

[Install]
WantedBy=default.target
```

### 署名と公証

ローカルのビルドでは、`.driver` バンドルにアドホック署名（`codesign --sign -`）だけを付ける。
バンドルは `scripts/macos/build-driver-bundle.sh` が、ドライバの `cdylib` のビルド、`Contents/Info.plist` と `Contents/MacOS/Voxid` の組み立て、およびアドホック署名の順に作る。
アドホック署名のバンドルを `coreaudiod` が読むかは未確認であり、`A3` で人が確かめる。
配布向けの Developer ID の署名、公証（`notarytool`）、`stapler` による添付、およびインストーラのパッケージは、本 ADR では行わず、配布を始めるときに別の ADR で決める。

## 実装しないこと

本 ADR のスコープを絞るため、次の項目は扱わない。

- CLI が自分で権限を上げる仕組み（`sudo` の呼び出し、`osascript` の管理者権限のダイアログ、特権のヘルパーツール、`SMAppService`）は作らない。
- Developer ID の署名、公証、`.pkg` のインストーラ、Homebrew の配布は作らない。
- macOS の launchd のエージェントによる `voxid run` の常駐は作らない。
- Linux の PipeWire や WirePlumber の設定ファイルを `/etc` やホームに書き込むことはしない。
- Windows の WDK ドライバの導入は扱わない（[ADR 0002](0002-virtual-audio-device-backend.md) が対象外としている）。
- マイクの許可を CLI から消す機能は作らない。人が `tccutil reset Microphone` を実行する。

## 型とデータ構造

コアライブラリ `voxid` の `voxid::driver` モジュールに、次の型を足す。
これらは OS の API を呼ばず、計画の生成と状態の表現だけを担う。

```rust
use std::path::PathBuf;

/// 共有メモリのプロトコルの版。ADR 0002 の SharedRingHeader::version に書く。
pub const SHM_PROTOCOL_VERSION: u32 = 1;

/// 配置するバンドルの CFBundleIdentifier。
pub const DRIVER_BUNDLE_ID: &str = "com.github.tett23.voxid.driver";

/// 配置先のバンドル名。
pub const DRIVER_BUNDLE_NAME: &str = "Voxid.driver";

/// macOS の HAL プラグインの配置先。
pub const HAL_PLUGIN_DIR: &str = "/Library/Audio/Plug-Ins/HAL";

/// 対象の OS。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Linux,
    /// Wasm、WASI、そのほかの OS。導入するものが無い。
    Other,
}

/// .driver バンドルの Info.plist から読んだ情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverBundleInfo {
    pub path: PathBuf,
    pub bundle_id: String,
    /// CFBundleShortVersionString。
    pub version: String,
    /// VoxidShmProtocolVersion。
    pub protocol_version: u32,
}

/// 導入の状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverInstallState {
    NotInstalled,
    Installed(DriverBundleInfo),
    /// Linux など、システムに入れるものが無い。
    NotApplicable,
}

/// ドライバとエンジンの互換性。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compatibility {
    Compatible,
    ProtocolMismatch { driver: u32, engine: u32 },
    NotInstalled,
    NotApplicable,
}

/// マイクの許可の状態。AVCaptureDevice の AVAuthorizationStatus に対応する。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicrophonePermission {
    NotDetermined,
    Restricted,
    Denied,
    Authorized,
    /// macOS 以外。TCC が無い。
    NotApplicable,
}

/// PipeWire のサーバーの状態（Linux のみ）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipeWireStatus {
    Connected { server_version: String },
    Unreachable { reason: String },
}

/// voxid driver status が出す内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverStatus {
    pub platform: Platform,
    pub install: DriverInstallState,
    pub engine_version: String,
    pub engine_protocol_version: u32,
    pub compatibility: Compatibility,
    pub microphone: MicrophonePermission,
    pub pipewire: Option<PipeWireStatus>,
}

/// 実行するときの権限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Privilege {
    /// 実効ユーザー ID が 0。人が sudo を付けて起動した。
    Root,
    User,
}

/// 導入と削除の段取りの一つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallStep {
    EnsureDir { path: PathBuf, mode: u32 },
    CopyTree { from: PathBuf, to: PathBuf },
    /// 所有者を root:wheel にし、ディレクトリを 755、ファイルを 644、
    /// Contents/MacOS の下のファイルを 755 にする。
    NormalizeOwnershipAndModes { path: PathBuf },
    Rename { from: PathBuf, to: PathBuf },
    RemoveTree { path: PathBuf },
    RestartCoreAudio,
}

/// 実行の前に作る計画。--dry-run はこれを表示する。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPlan {
    pub steps: Vec<InstallStep>,
}

/// 導入と削除で起きる失敗。各値は CLI の終了コードに対応する。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverError {
    /// 終了コード 66。
    BundleNotFound(PathBuf),
    /// 終了コード 65。
    InvalidBundle { path: PathBuf, reason: String },
    /// 終了コード 76。
    ProtocolMismatch { bundle: u32, engine: u32 },
    /// 終了コード 77。command は人が実行するコマンド。
    PermissionRequired { command: String },
    /// 終了コード 69。
    Unavailable(String),
    /// 終了コード 74。failed は失敗した段取り。
    Io { failed: InstallStep, message: String },
}

/// 計画の段取りを実行する。実際の実装は macOS バックエンドのクレートに置き、
/// テストはファイル操作を一時ディレクトリに向け、再起動を記録するだけの偽物を使う。
pub trait PrivilegedOps {
    fn apply(&mut self, step: &InstallStep) -> Result<(), DriverError>;
}
```

計画を作る関数と、計画を実行して失敗したときに元へ戻す関数は、次の形にする。

```rust
pub fn plan_install(
    bundle: &DriverBundleInfo,
    hal_dir: &std::path::Path,
    installed: &DriverInstallState,
    restart: bool,
) -> InstallPlan;

pub fn plan_uninstall(
    hal_dir: &std::path::Path,
    installed: &DriverInstallState,
    restart: bool,
) -> InstallPlan;

/// privilege が Root でなければ ops を一度も呼ばずに PermissionRequired を返す。
/// 途中の段取りが失敗したときは、元へ戻す段取りを ops で実行してから Io を返す。
pub fn execute(
    plan: &InstallPlan,
    privilege: Privilege,
    ops: &mut dyn PrivilegedOps,
    retry_command: &str,
) -> Result<(), DriverError>;
```

`.driver` バンドルの `Contents/Info.plist` には、標準のキーに加えて次のキーを持たせる。

| キー | 型 | 値 |
| --- | --- | --- |
| `CFBundleIdentifier` | 文字列 | `com.github.tett23.voxid.driver` |
| `CFBundleExecutable` | 文字列 | `Voxid` |
| `CFBundleShortVersionString` | 文字列 | ドライバのクレートの版 |
| `VoxidShmProtocolVersion` | 整数 | ビルドしたときの `SHM_PROTOCOL_VERSION` |

## CLI の呼び出しとヘルプ

本 ADR は、[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) の CLI に `driver` と `service` のサブコマンド群を足す。
呼び出し構文と実行例は次のとおりである。

```text
voxid driver status [--format <text|json>]
voxid driver install --bundle <PATH> [--dry-run] [--no-restart]
voxid driver uninstall [--dry-run] [--no-restart]
voxid service status
voxid service install [--dry-run]
voxid service uninstall [--dry-run]

実行例:
  voxid driver status
  voxid driver install --bundle target/release/Voxid.driver --dry-run
  sudo /Users/me/.cargo/bin/voxid driver install --bundle /Users/me/src/voxid/target/release/Voxid.driver
  sudo /Users/me/.cargo/bin/voxid driver uninstall
  voxid service install
  systemctl --user enable --now voxid.service
  voxid service uninstall
```

`voxid --help` のコマンドの一覧は、次のとおりに変わる。

```text
Virtual audio device and mixer CLI for voxid

Usage: voxid [OPTIONS] <COMMAND>

Commands:
  status    Show current configuration and device status
  devices   Manage input and output devices
  snapshot  Manage and apply mixer snapshots
  run       Run the headless audio routing daemon
  driver    Install, update, and remove the native virtual audio driver
  service   Manage the systemd user unit for `voxid run` (Linux)
  help      Print this message or the help of the given subcommand(s)

Options:
  -c, --config <PATH>  Path to config.toml [env: VOXID_CONFIG=]
  -h, --help           Print help
  -V, --version        Print version
```

`voxid driver --help` のヘルプの文面は次のとおりである。

```text
Install, update, and remove the native virtual audio driver

On macOS, install and uninstall change /Library/Audio/Plug-Ins/HAL and
restart coreaudiod. They require administrator rights. voxid never runs
sudo itself: run these commands with sudo yourself.
On Linux, no system driver is needed; virtual devices are PipeWire nodes
owned by `voxid run`.

Usage: voxid driver <COMMAND>

Commands:
  status     Show driver, protocol, and microphone permission status
  install    Install or update the HAL driver bundle (macOS, requires sudo)
  uninstall  Remove the HAL driver bundle (macOS, requires sudo)
  help       Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid driver install --help` のヘルプの文面は次のとおりである。

```text
Install or update the HAL driver bundle (macOS, requires sudo)

Copies the bundle to /Library/Audio/Plug-Ins/HAL/Voxid.driver, sets
root:wheel ownership, and restarts coreaudiod. Audio in all apps stops
briefly while coreaudiod restarts.

Usage: voxid driver install [OPTIONS] --bundle <PATH>

Options:
      --bundle <PATH>  Path to the built Voxid.driver bundle
      --dry-run        Print the steps without changing anything
      --no-restart     Do not restart coreaudiod (restart or reboot later)
  -h, --help           Print help

Exit status:
  0   installed or updated (or nothing to do on Linux)
  65  the bundle is not a valid Voxid driver bundle
  66  the bundle path does not exist
  69  not supported on this platform
  74  a file operation failed; the previous driver was restored
  76  the bundle's shared-memory protocol version differs from this voxid
  77  administrator rights are required; nothing was changed
```

`voxid driver uninstall --help` のヘルプの文面は次のとおりである。

```text
Remove the HAL driver bundle (macOS, requires sudo)

Removes /Library/Audio/Plug-Ins/HAL/Voxid.driver and restarts coreaudiod.
Does nothing and exits 0 if the driver is not installed.

Usage: voxid driver uninstall [OPTIONS]

Options:
      --dry-run     Print the steps without changing anything
      --no-restart  Do not restart coreaudiod (restart or reboot later)
  -h, --help        Print help
```

`voxid driver status --help` のヘルプの文面は次のとおりである。

```text
Show driver, protocol, and microphone permission status

Reads state only. Never changes files and never shows the microphone
permission prompt.

Usage: voxid driver status [OPTIONS]

Options:
      --format <FORMAT>  Output format [default: text] [possible values: text, json]
  -h, --help             Print help
```

`voxid service --help` のヘルプの文面は次のとおりである。

```text
Manage the systemd user unit for `voxid run` (Linux)

Writes or removes $XDG_CONFIG_HOME/systemd/user/voxid.service and runs
`systemctl --user daemon-reload`. Enabling and starting the unit is left
to you: run `systemctl --user enable --now voxid.service`.
Does not require root and refuses to run as root.

Usage: voxid service <COMMAND>

Commands:
  status     Show whether the user unit file exists and is up to date
  install    Write the user unit file
  uninstall  Remove the user unit file
  help       Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

権限が無いまま `voxid driver install` を実行したときは、次の文面を標準エラー出力に出して終了コード 77 で終わる。

```text
error: installing the HAL driver requires administrator rights.
voxid never runs sudo itself. Nothing was changed.
Run this command yourself:

  sudo /Users/me/.cargo/bin/voxid driver install --bundle /Users/me/src/voxid/target/release/Voxid.driver
```

プロトコルの版が食い違うときは、次の文面を標準エラー出力に出して終了コード 76 で終わる。

```text
error: driver shared-memory protocol version 2 does not match this voxid (1).
Build Voxid.driver from the same voxid version and install it again.
Nothing was changed.
```

マイクの許可が拒否されているとき、`voxid run` は動き続けたまま、次の文面を標準エラー出力に出す。

```text
warning: microphone access is denied for this process.
These inputs are muted until access is granted: mic-main
Allow access in System Settings > Privacy & Security > Microphone, then restart voxid.
```

## 不変条件

- `I1`: `execute` に `Privilege::User` を渡したとき、`PrivilegedOps::apply` は一度も呼ばれず、結果は人が実行するコマンドを含む `DriverError::PermissionRequired` である。
- `I2`: バンドルの `protocol_version` が `SHM_PROTOCOL_VERSION` と異なるとき、`voxid driver install` は計画を実行せず `DriverError::ProtocolMismatch` を返し、配置先の内容は実行の前と等しい。
- `I3`: 導入の計画のどの段取りで失敗しても、`execute` が返った後の配置先の `Voxid.driver` は、実行の前のバンドルと等しいか、存在しなかったなら存在せず、`.Voxid.driver.staging` と `.Voxid.driver.previous` は残らない。
- `I4`: 導入の計画が成功したとき、配置先には `Voxid.driver` がちょうど一つあり、その中身は `--bundle` のバンドルと等しく、`.driver` で終わらない一時の名前は残らない。
- `I5`: `--dry-run` を付けた実行は、配置先と一時の名前のどちらも変えず、`RestartCoreAudio` を実行せず、表示する段取りの列は同じ入力で付けずに作る計画と等しい。
- `I6`: `--no-restart` を付けたとき、または計画の実行が `RestartCoreAudio` より前で失敗したとき、`RestartCoreAudio` は実行されない。
- `I7`: `Voxid.driver` が無い状態での `voxid driver uninstall` は、空の計画を作り、終了コード 0 で終わる。
- `I8`: `voxid driver status` は、どの状態でもファイルを変えず、マイクの許可を尋ねる API を呼ばない。
- `I9`: エンジンが接続する共有メモリの `SharedRingHeader::version` が `SHM_PROTOCOL_VERSION` と異なるとき、そのデバイスは `DeviceLifecycleState::Faulted` になって無音を出し、エンジンはパニックしない。
- `I10`: マイクの許可が `Denied` または `Restricted` のとき、エンジンは終了せず、物理マイクに結び付いた入力だけが `DeviceLifecycleState::Faulted` になり、ほかの入力と仮想デバイスの状態は変わらない。
- `I11`: `voxid service install` と `voxid service uninstall` が変えるファイルは、ユーザーユニットのディレクトリの `voxid.service` だけである。

境界の入力に対する期待と、確かめる不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Privilege::User` で、何も入っていない配置先への導入 | `apply` の呼び出しは 0 回で、`PermissionRequired` を返す | I1 |
| `Privilege::User` で、入っている配置先からの削除 | `apply` の呼び出しは 0 回で、`PermissionRequired` を返す | I1 |
| `protocol_version` が `SHM_PROTOCOL_VERSION + 1` のバンドル | `ProtocolMismatch` を返し、配置先は変わらない | I2 |
| `protocol_version` が `SHM_PROTOCOL_VERSION` にちょうど等しいバンドル | 導入に成功する | I2, I4 |
| 何も入っていない配置先への導入で、`Rename` の一つ目が失敗する | `Voxid.driver` は存在せず、一時の名前も残らない | I3, I6 |
| 古い版が入っている配置先への導入で、二つ目の `Rename` が失敗する | `Voxid.driver` は古い版のままで、一時の名前は残らない | I3, I6 |
| 何も入っていない配置先への導入が成功する | `Voxid.driver` が一つだけあり、中身は `--bundle` と等しい | I4 |
| 古い版が入っている配置先への導入が成功する（更新） | `Voxid.driver` は新しい版で、`.Voxid.driver.previous` は残らない | I4 |
| 同じバンドルを続けて二回導入する | 二回目の後の配置先は一回目の後と等しい | I4 |
| `--dry-run` 付きの導入と削除 | 配置先は変わらず、再起動の記録は 0 回で、表示する段取りは計画と等しい | I5 |
| `--no-restart` 付きの導入 | 配置は終わり、再起動の記録は 0 回である | I6 |
| `Voxid.driver` が無い状態での削除 | 計画は空で、終了コードは 0 である | I7 |
| マイクの許可が `NotDetermined` の状態での `voxid driver status` | 許可を尋ねる API の呼び出しは 0 回で、ファイルは変わらない | I8 |
| `SharedRingHeader::version` が `0` の共有メモリ | デバイスは `Faulted` になり、出力はすべて `0.0_f32` である | I9 |
| 物理マイクに結び付いた入力が一つと仮想入力が一つあり、許可が `Denied` | 物理マイクの入力だけが `Faulted` になり、仮想入力は `Enabled` のままである | I10 |
| 物理マイクに結び付いた入力が無く、許可が `Denied` | どの入力の状態も変わらない | I10 |
| `XDG_CONFIG_HOME` が未設定のときの `voxid service install` | `~/.config/systemd/user/voxid.service` だけが作られる | I11 |

## 受けいれ条件

- `A1`: `voxid driver --help`、`voxid driver install --help`、`voxid driver uninstall --help`、`voxid driver status --help`、`voxid service --help` が、本 ADR の文面を出して終了コード 0 で終わる。
- `A2`: macOS の実機で、人が `sudo voxid driver install --bundle <PATH>` を実行した後に、`Voxid.driver` が提供する仮想デバイスが Audio MIDI 設定に現れ、`voxid driver status` が `Compatible` を出し、`/Library/Audio/Plug-Ins/HAL` に `.Voxid.driver.staging` と `.Voxid.driver.previous` が残っていない。
- `A3`: macOS の実機で、`scripts/macos/build-driver-bundle.sh` でアドホック署名だけを付けたバンドルを `coreaudiod` が読み込む。読み込まないときは、本 ADR の「署名と公証」を見直す ADR を作る。
- `A4`: macOS の実機で、人が `sudo voxid driver uninstall` を実行した後に、仮想デバイスが Audio MIDI 設定から消え、`voxid driver status` が `NotInstalled` を出す。
- `A5`: macOS の実機で、`voxid run` を起動した端末のアプリのマイクの許可を設定アプリで外した状態で、`voxid driver status` が `Denied` を出し、`voxid run` は終了せずに本 ADR の警告の文面を出し、仮想出力デバイスは音を出し続ける。
- `A6`: PipeWire が動く Linux の実機で、`voxid service install` の後に人が `systemctl --user enable --now voxid.service` を実行すると、`pw-cli ls Node` に `voxid` の仮想ノードが現れ、`voxid service uninstall` と `systemctl --user disable --now voxid.service` の後にユニットのファイルとノードが消える。
- `A7`: リポジトリのテストのコードと CI のワークフローに、`sudo` を実行する箇所が無い。

## テスト設計

不変条件 `I1` から `I11` と受けいれ条件 `A1`、`A7` は、CI で root の権限を使わずに動く自動テストで確かめる。
導入と削除のテストは、一時ディレクトリを配置先とし、`RestartCoreAudio` を数えるだけの偽の `PrivilegedOps` で計画を実行する。
失敗のテストは、偽の `PrivilegedOps` に指定した段取りで失敗させる。
マイクの許可のテストは、許可の状態を返すトレイトの偽物を注入し、尋ねる API の呼び出しの回数を数える。

- `adr0008_i1_user_privilege_never_calls_privileged_ops`: `Privilege::User` での導入と削除で、`apply` が 0 回であり、`PermissionRequired` のコマンドが `sudo` と実行中のバイナリの絶対パスと `--bundle` の絶対パスを含むことを確かめる。
- `adr0008_i2_protocol_mismatch_leaves_target_unchanged`: `SHM_PROTOCOL_VERSION + 1` のバンドルで `ProtocolMismatch` になり、配置先の木が実行の前と等しいことを確かめる。
- `adr0008_i3_i6_failure_at_each_step_restores_previous_state`: 導入の計画の各段取りで一つずつ失敗させ、配置先が実行の前と等しく、一時の名前が残らず、再起動の記録が 0 回であることを確かめる。
- `adr0008_i4_install_and_update_leave_single_bundle`: 新規の導入、更新、同じバンドルの二回の導入のそれぞれで、`Voxid.driver` が一つだけあり中身が `--bundle` と等しいことを確かめる。
- `adr0008_i5_dry_run_prints_plan_without_side_effects`: `--dry-run` の出力の段取りが計画と等しく、配置先が変わらず、再起動の記録が 0 回であることを確かめる。
- `adr0008_i6_no_restart_skips_coreaudio_restart`: `--no-restart` の導入と削除で、再起動の記録が 0 回であることを確かめる。
- `adr0008_i7_uninstall_without_bundle_is_noop`: 何も入っていない配置先からの削除で、計画が空で終了コードが 0 であることを確かめる。
- `adr0008_i8_status_is_read_only_and_never_prompts`: 許可の各状態で `voxid driver status` を呼び、尋ねる API の呼び出しが 0 回で、配置先と設定のファイルが変わらないことを確かめる。
- `adr0008_i9_protocol_mismatch_on_attach_faults_device_with_silence`: `version` を `0` と `SHM_PROTOCOL_VERSION + 1` にした共有メモリへの接続で、デバイスが `Faulted` になり出力がすべて `0.0_f32` であり、パニックしないことを確かめる。
- `adr0008_i10_denied_microphone_faults_only_physical_inputs`: 許可が `Denied` と `Restricted` のときに、物理マイクに結び付いた入力だけが `Faulted` になることを確かめる。
- `adr0008_i11_service_install_writes_only_user_unit`: `HOME` と `XDG_CONFIG_HOME` を一時ディレクトリに向け、`systemctl` を偽物に差し替えて、変わるファイルが `voxid.service` だけであることを確かめる。
- `adr0008_a1_driver_and_service_help_outputs`: 各ヘルプの文面と終了コード 0 を確かめる。
- `adr0008_a7_no_sudo_in_tests_or_ci`: `crates/` の下のテストのコードと `.github/workflows/` の下のファイルに、`sudo` をコマンドとして実行する行が無いことを確かめる。

macOS と Linux の実機に依存する受けいれ条件は、人が次の手順で確かめる。
エージェントは、これらの手順の `sudo` の行を実行しない。

1. `A2`: `scripts/macos/build-driver-bundle.sh` でバンドルを作り、まず `voxid driver install --bundle <PATH>` を `sudo` 無しで実行して終了コード 77 と案内の文面を確かめる。次に、案内のコマンドを人が実行し、Audio MIDI 設定、`voxid driver status`、`ls -la /Library/Audio/Plug-Ins/HAL` を確かめる。
2. `A3`: 1 のバンドルについて `codesign -dv` で `Signature=adhoc` を確かめ、1 で仮想デバイスが現れたかを記録する。
3. `A4`: 人が `sudo voxid driver uninstall` を実行し、Audio MIDI 設定と `voxid driver status` を確かめる。
4. `A5`: 設定アプリで端末のアプリのマイクの許可を外し、`voxid driver status` と `voxid run` の出力と、OBS Studio での仮想出力デバイスの音を確かめる。確かめた後に許可を戻す。
5. `A6`: PipeWire が動く Linux で、`voxid service install`、`systemctl --user enable --now voxid.service`、`pw-cli ls Node`、`voxid service uninstall`、`systemctl --user disable --now voxid.service` の順に実行して確かめる。

## トレードオフ

CLI が自分で権限を上げない方式は、導入に人の手を一回要する。
`osascript` の管理者権限のダイアログや特権のヘルパーツールを使えば、利用者は `sudo` を打たずに済む。
しかし、それらはエージェントやテストが特権の操作を誤って始める経路にもなり、ヘルパーツールは署名と配布の仕組みを先に要する。
そのため、人が `sudo` を付けて起動したときだけ配置し、それ以外は貼り付けられるコマンドを出す方式を採る。

互換性をプロトコルの版の一つの整数で判定する方式は、版を増やし忘れると、食い違ったドライバとエンジンを互換とみなしてしまう。
クレートの版の完全一致を求めれば判定は厳しくなるが、共有メモリに関係しない修正でも毎回ドライバの入れ直しと `coreaudiod` の再起動を強いる。
導入の時と接続の時の二回確かめ、食い違ったときは無音に縮退させることで、版の増やし忘れの影響を音の欠落に限り、プロトコルの版の判定を採る。

`coreaudiod` の再起動に `killall` を使う方式は、Apple のサンプルが勧める Mac の再起動よりも速いが、すべてのアプリの音声を一時的に止める。
`--no-restart` を用意し、再起動の時期を人が選べるようにする。

Linux で `voxid service install` がユニットを書くだけで有効にしない方式は、人の手を一回増やす。
しかし、ログインのたびに常駐させるかは利用者が決めることであり、CLI が勝手に有効にしない方を採る。

## 参考文献

- [1] Apple Inc., Creating an Audio Server Driver Plug-in, Apple Developer Documentation, https://developer.apple.com/documentation/coreaudio/creating-an-audio-server-driver-plug-in （本文の JSON https://developer.apple.com/tutorials/data/documentation/coreaudio/creating-an-audio-server-driver-plug-in.json を 2026-12-17 に取得）
- [2] Existential Audio, BlackHole, https://github.com/ExistentialAudio/BlackHole （コミット `fd80bb03a7e64de91f95698acff67168d28ab195` の `README.md`、`CHANGELOG.md`、`Installer/scripts/preinstall`、`Installer/scripts/postinstall`、`Installer/create_installer.sh`、`Uninstaller/Scripts/postinstall` を 2026-12-17 に参照）
- [3] Apple Inc., Requesting authorization to capture and save media, Apple Developer Documentation, https://developer.apple.com/documentation/avfoundation/requesting-authorization-to-capture-and-save-media （本文の JSON を 2026-12-17 に取得）
- [4] Apple Inc., NSMicrophoneUsageDescription, Apple Developer Documentation, https://developer.apple.com/documentation/bundleresources/information-property-list/nsmicrophoneusagedescription （本文の JSON を 2026-12-17 に取得）
- [5] systemd, systemd.unit(5), https://www.freedesktop.org/software/systemd/man/latest/systemd.unit.html （2026-12-17 に取得）
- [6] PipeWire, `src/daemon/systemd/user/pipewire.service.in` と `src/daemon/systemd/user/meson.build`, https://gitlab.freedesktop.org/pipewire/pipewire/-/tree/master/src/daemon/systemd/user （2026-12-17 に取得）
- 手元の macOS 27.0（ビルド 26A428、arm64）での `ls -ld /Library/Audio/Plug-Ins/HAL`、`plutil -p /System/Library/LaunchDaemons/com.apple.audio.coreaudiod.plist`、`codesign -dv`、`man tccutil`、`/usr/include/sysexits.h`（終了コードの値）の出力（2026-12-17）
- [ADR 0001](0001-crate-layout-cli-and-plaintext-config.md)
- [ADR 0002](0002-virtual-audio-device-backend.md)
- [voxid 技術調査レポート](../research/2026-12-16-technical-research.md)
