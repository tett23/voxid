# ADR 0224: テストから開発者の常駐デーモンとその環境を隔離する

Status: accepted-pending

## 文脈

開発者の macOS では、Voxid の常駐デーモンが LaunchAgent `com.voxid.engine` として動いている。
この LaunchAgent の定義は `~/Library/LaunchAgents/com.voxid.engine.plist` にあり、`/Applications/Voxid.app/Contents/MacOS/voxid --config ~/Library/Application Support/voxid/config.toml run --foreground` を起動する。
デーモンは、診断ログを `~/Library/Logs/voxid/daemon.log` に、ロックとソケットを `$(getconf DARWIN_USER_TEMP_DIR)voxid-<uid>/` に置く (調査 4)。

作業の報告によると、2026-12-21 の 23:15 ごろと 23:56 ごろ (JST) に、サンドボックスの外で `cargo test --workspace` を動かしている間に、この本物のデーモンが止まった。
本物のログには `stopped reason=shutdown` が残り (調査 1)、報告では `launchctl print gui/501/com.voxid.engine` が `Could not find service` を返した。
つまり、LaunchAgent そのものがドメインから外れていた。
さらに、テストが起動したデーモンも、本物のログ `~/Library/Logs/voxid/daemon.log` に書いていた。
報告では、2 回目の実行で HOME、TMPDIR、VOXID_RUNTIME_DIR を一時ディレクトリに向けていたが、それでも本物のデーモンは止まった。

この ADR は、テストが本物のサービス、本物のランタイムディレクトリ、本物の設定、本物のログに触れない仕組みを決める。
あわせて、別の HOME から `voxid daemon install` を動かすと本物のサービスが外れる製品の不具合を、macOS で直すことを決める。

## 調査した事項

`main` (コミット `49ce28c`) のソースとテスト、本物のログ、`launchctl` の振る舞いを調べた。
以下は、動かしたコマンドの出力か `file:line` で確かめたことだけである。

### 1. 本物のデーモンが止まった時刻とテストのデーモンのログ

本物のログ `~/Library/Logs/voxid/daemon.log` には、テストのデーモンの起動行と、本物のデーモンの停止行が並んでいる。
`rg -n 'stopped reason' ~/Library/Logs/voxid/daemon.log` の出力の一部は次のとおりである (時刻は UTC)。

```
19553:2026-12-21T14:15:11.584Z INFO daemon: stopped reason=shutdown callbacks=62 ...
19556:2026-12-21T14:15:12.689Z INFO daemon: stopped reason=shutdown callbacks=142 ...
19557:2026-12-21T14:15:18.454Z INFO daemon: stopped reason=shutdown callbacks=5751890 ... capture_discard_events=7 capture_discard_frames=7737 ...
19605:2026-12-21T14:56:31.147Z INFO daemon: stopped reason=shutdown callbacks=28944 ...
```

`callbacks=5751890` と `callbacks=28944` の行は、長く動いていた本物のデーモンの停止である。
前後の `callbacks` が数十から数百の行は、テストのデーモンの停止である。
`rg 'running headless' ~/Library/Logs/voxid/daemon.log` は、`2026-12-21T14:15:11.375Z` などに `inputs=1 outputs=1 sample_rate=48000 buffer_frames=128 clock_mode=TimerFallback log_path=/Users/tett23/Library/Logs/voxid/daemon.log` の行を返した。
一方、14:53 から 14:58 (UTC) の `running headless` の行は `inputs=6 outputs=4` と `inputs=8 outputs=4` で `clock_mode=OutputCallbackDirect` であり、テストのデーモンの行は無かった。
これは、2 回目の実行で HOME を一時ディレクトリに向けたことと合う。

停止の理由の文字列は、停止の原因を区別しない。
`crates/voxid-cli/src/engine_cmd.rs:667`、`:679`、`:1725` は、どの経路で止まっても `stopped reason=shutdown` と書く。
そのため、ログからは、SIGTERM で止まったのか IPC の `Shutdown` で止まったのかを決められない。

### 2. `launchctl bootout` は plist のパスではなく Label でサービスを外す

`launchctl bootout gui/<uid> <plist のパス>` は、渡したパスと別のパスから読み込まれたサービスでも、Label が同じなら外す。
`man launchctl` の `bootstrap | bootout` の節は「Services may be specified as a series of paths or a service identifier」と書くが、パスで指定したときに Label で照合することは書いていない。
そこで、ダミーの Label `com.example.adr0224-probe` を持つ同じ内容の plist を二つのディレクトリ `a/` と `b/` に置き、次を動かした (サンドボックスの中では `launchctl bootstrap` が `Bootstrap failed: 5: Input/output error` を返したため、サンドボックスの外で動かした)。

```
$ launchctl bootstrap gui/501 .../probe/a/probe.plist; echo bootstrap=$?
bootstrap=0
$ launchctl print gui/501/com.example.adr0224-probe | rg '^\s+(path|state|pid) ='
	path = /private/tmp/claude-501/s/504766308673/scratchpad/probe/a/probe.plist
	state = xpcproxy
	pid = 98192
$ launchctl bootout gui/501 .../probe/b/probe.plist; echo bootout_other_path=$?
bootout_other_path=0
$ launchctl print gui/501/com.example.adr0224-probe
Bad request.
Could not find service "com.example.adr0224-probe" in domain for user gui: 501
```

`a/` から読み込んだサービスが、`b/` のパスを渡した `bootout` で外れた。
したがって、一時ディレクトリの HOME に書いた `com.voxid.engine.plist` を渡して `bootout` すると、本物の `com.voxid.engine` が外れる。
`launchctl print` の出力に `path = <読み込んだ plist のパス>` の行があることも、この実行で確かめた。
ただし、`man launchctl` の `print` の節は「IMPORTANT: This output is NOT API in any sense at all. Do NOT rely on the structure or information emitted for ANY reason.」と書く。
そのため、製品のコードは `launchctl print` の出力を読んで判断しない。

### 3. `voxid daemon` の各サブコマンドが呼ぶサービス管理コマンド

`voxid daemon` は、サービスの定義のパスを HOME などの環境変数から決め、サービスの名前は定数で決める。
サービスの定義のパスは `crates/voxid-cli/src/daemon_cmd.rs:162-168` で `XDG_CONFIG_HOME`、`HOME`、`APPDATA` から決まる。
macOS では、`crates/voxid/src/daemon.rs:102-110` の `macos_launch_agent_path` が `$HOME/Library/LaunchAgents/com.voxid.engine.plist` を返す。
サービスの名前は `crates/voxid/src/daemon.rs:11` の `MACOS_LAUNCH_AGENT_LABEL = "com.voxid.engine"`、`:17` の `LINUX_DAEMON_UNIT_FILENAME = "voxid-engine.service"`、`:20` の `WINDOWS_TASK_NAME = "VoxidEngine"` で固定である。
そのため、HOME を変えてもサービスの名前は変わらず、名前で指すコマンドは本物のサービスに届く。

サブコマンドごとに呼ぶコマンドは次の表のとおりである。

| サブコマンド | 条件 | 呼ぶコマンド | 根拠 |
| --- | --- | --- | --- |
| `install` (`--dry-run` なし) | 常に | macOS: `launchctl bootout gui/<uid> <path>`、`--no-start` が無く設定があれば続けて `launchctl bootstrap`。Linux: `systemctl --user daemon-reload` と `systemctl --user enable [--now] voxid-engine.service`。Windows: `schtasks /Create /TN VoxidEngine /XML <path> /F`、失敗したら `reg add HKCU\...\Run` | `daemon_cmd.rs:187-231`、`:543-602`、`crates/voxid/src/daemon.rs:351-360` |
| `uninstall` (`--dry-run` なし) | 常に | macOS: `launchctl bootout gui/<uid> <path>`。Linux: `systemctl --user disable --now voxid-engine.service`。Windows: `schtasks /Delete /TN VoxidEngine /F` | `daemon_cmd.rs:233-247`、`:605-638` |
| `start` | 設定があり、定義のファイルがある | macOS: `launchctl kickstart -k gui/<uid>/com.voxid.engine`、失敗したら `bootstrap`。Linux: `systemctl --user start`。Windows: `schtasks /Run` | `daemon_cmd.rs:248-256`、`:641-685` |
| `stop` | 常に | `default_runtime_dir()` のソケットへ IPC `Shutdown` | `daemon_cmd.rs:276-286` |
| `stop` | 定義のファイルがある | macOS: `launchctl bootout`。Linux: `systemctl --user stop`。Windows: `schtasks /End` | `daemon_cmd.rs:287-290`、`:688-727` |
| `restart` | 定義のファイルがある | macOS: `launchctl kickstart -k gui/<uid>/com.voxid.engine` (失敗したら `bootstrap`) など | `daemon_cmd.rs:298-308`、`:384-411`、`crates/voxid/src/daemon.rs:477-495` |

`launchctl kickstart -k` は、`man launchctl` の `kickstart` の節で「If the service is already running, kill the running instance」と書かれている。
そのため、定義のファイルがある HOME で `start` や `restart` を動かすと、本物のデーモンが再起動する。

### 4. ランタイムディレクトリ、ログ、設定の既定パス

ランタイムディレクトリ、ログ、設定の既定パスは、どれも環境変数で決まる。

- **ランタイムディレクトリ (`crates/voxid/src/engine/lock.rs:34-50`)**: `VOXID_RUNTIME_DIR` が空でなければそれを使い、Linux では次に `XDG_RUNTIME_DIR/voxid` を使い、ほかは `std::env::temp_dir()/voxid-<euid>` を使う。本物のデーモンのランタイムディレクトリについて、`ls "$(getconf DARWIN_USER_TEMP_DIR)voxid-501/"` が `engine.lock` と `engine.sock` を返した。
- **ログ (`crates/voxid/src/diagnostics.rs:390-404`、`crates/voxid-cli/src/engine_cmd.rs:133`)**: `default_daemon_log_paths` は `VOXID_LOG_DIR`、設定の `logging.dir`、`HOME`、`XDG_STATE_HOME`、`LOCALAPPDATA`、`USERPROFILE` から決まる。ヘッドレスのデーモンは起動時に `DaemonLogger::open` でこのパスを開く。
- **設定**: CLI のテストはすべて `--config` か `VOXID_CONFIG` で一時ファイルを渡すか、`VOXID_CONFIG` を外して設定を読まないサブコマンドだけを動かしていた。本物の設定に届く経路は見つからなかった。

IPC を送る CLI のサブコマンドは、`default_runtime_dir()` のソケットを使う。
`crates/voxid-cli/src/engine_cmd.rs:1606-1607` の `notify_live_engine` がその一つで、`crates/voxid-cli/src/mixer_cmd.rs:255-264` の `modify_and_sync` から呼ばれ、`crates/voxid-cli/src/obs_cmd.rs:148`、`:186` の `obs set` などが `modify_and_sync` を使う。

### 5. テストから本物に届く経路

`crates/*/tests/` と `crates/*/src` のテストのうち、上のコマンドや既定パスに届くものは次の 7 件である。
「届く先」の列は、テストを動かす環境が HOME と VOXID_RUNTIME_DIR を変えていないときの届く先を書く。

| # | テスト | 根拠 | 届く先 | 確かめ方 |
| --- | --- | --- | --- | --- |
| 1 | `adr0218_i1_i2_a2_daemon_install_and_start_never_create_missing_config` | `crates/voxid-cli/tests/adr0218_daemon_no_bootstrap.rs:21`、`:76-95` (`daemon install --no-start`、HOME は一時ディレクトリ) | macOS: `launchctl bootout` で本物の `com.voxid.engine` が外れる。Linux: `systemctl --user enable voxid-engine.service`。Windows: `schtasks /Create /TN VoxidEngine /F` | 記録用の偽の `launchctl` で実行を記録した (下記) |
| 2 | `adr0182_i3_a2_service_templates_and_bootstrap_log_wiring` | `crates/voxid-cli/tests/adr0182_daemon_logs_cli.rs:37`、`:123-140` (`daemon install --no-start`、HOME は一時ディレクトリ) | 1 と同じ | 記録用の偽の `launchctl` で実行を記録した (下記) |
| 3 | `adr0005_i6_a4_ipc_cli_updates_live_engine_and_config` | `crates/voxid-cli/tests/adr0005_cli.rs:39-44` (HOME を変えない)、`:207-225` (`run --foreground`) | 本物のログ `~/Library/Logs/voxid/daemon.log` | コード |
| 4 | `adr0001_a5_cli_run_validates_config` | `crates/voxid-cli/tests/cli.rs:35-44` (HOME を変えない)、`:406`、`:432-438` (`run`) | 本物のログ | コード |
| 5 | `adr0010_a2_a3_a4_cli_full_mixer_lifecycle_with_live_engine` | `crates/voxid-cli/tests/adr0010_cli.rs:44-49` (HOME を変えない)、`:441-450` (`run`) | 本物のログ | コード |
| 6 | `adr0161_i2_a4_obs_cli_status_masks_secret_and_manages_bindings` | `crates/voxid-cli/tests/adr0161_obs_cli.rs:31` (VOXID_RUNTIME_DIR を変えない、`obs set`) | 本物のランタイムディレクトリのソケットへ IPC `ReloadConfig` | コード |
| 7 | `adr0197_i6_a3_turn_off_and_file_reselect_restores_active_via_dispatch_action` | `crates/voxid-gui/tests/adr0197_human_readable_degraded.rs:674`、`:865-868` (`startup_with_policy(..., AttachOrAutoStart)`)、`crates/voxid-gui/src/bridge/startup.rs:186-201` | 偽のデーモンへの接続に失敗したときだけ、`PATH` の `voxid` を HOME を変えずに `run --foreground` で起動する | コード。この環境では `which -a voxid` が `voxid not found` を返し、`target/debug/deps/voxid` も無いため、起動は起きない |

1 と 2 は、記録用の偽の `launchctl` (引数を `calls.log` に追記して 0 で終わるシェルスクリプト) を `PATH` の先頭に置いて動かし、実行を記録して確かめた。
2 はサンドボックスの中で `cargo test` から動かした。
1 はサンドボックスの中では `adr0218_daemon_no_bootstrap.rs:16` が `/tmp` に一時ディレクトリを作れずに `Operation not permitted` で失敗したため、`command -v launchctl` が偽物を指すことを確かめたうえで、サンドボックスの外でテストのバイナリを直に動かした。

```
$ PATH=$S/bin:$PATH VOXID_RUNTIME_DIR=$S/rt cargo test --no-fail-fast -p voxid-cli \
    --test adr0218_daemon_no_bootstrap --test adr0182_daemon_logs_cli --test adr0162_daemon_cli
$ cat $S/calls.log
launchctl bootout gui/501 /tmp/claude-501/voxid-adr0182-cli-install-dry-28299-2-1797866112794838000/Library/LaunchAgents/com.voxid.engine.plist

$ PATH=$S/bin:$PATH VOXID_RUNTIME_DIR=$S/rt target/debug/build/voxid-cli/813c79ece177192e/out/adr0218_daemon_no_bootstrap-813c79ece177192e \
    --exact adr0218_i1_i2_a2_daemon_install_and_start_never_create_missing_config
test adr0218_i1_i2_a2_daemon_install_and_start_never_create_missing_config ... ok
$ cat $S/calls.log
launchctl bootout gui/501 /tmp/vx218c-daemon-home-13500-417086000/Library/LaunchAgents/com.voxid.engine.plist
```

どちらのテストも、一時ディレクトリの HOME の plist を渡して `launchctl bootout gui/501` を呼んだ。
調査 2 により、この呼び出しは本物の `com.voxid.engine` を外す。
報告の 2 回目の事故で HOME と VOXID_RUNTIME_DIR を変えても本物のデーモンが止まったことは、HOME に左右されないこの `bootout` で説明がつく (推測。事故のときの `launchctl` の呼び出しは記録していない)。
3 から 5 は、HOME を変えた 2 回目の実行で本物のログに行が増えなかったこと (調査 1) と合う。

次のテストは、本物に届かないため表から除いた。

- `--dry-run` と `--help` だけのもの (`adr0162_a1_render_macos_plist_linux_unit_and_windows_task` の `adr0162_daemon_cli.rs:84-112`、`adr0008_i5_dry_run_prints_plan_without_side_effects`、`adr0202_a1_install_verify_and_uninstall_dry_run_cli` など): `daemon install` と `daemon uninstall` は `daemon_cmd.rs:199-202` と `:234-237` で、`driver install` は `driver_cmd.rs:181-185` で、`uninstall` は `install_cmd.rs:193-207` で、ファイルを書く前とコマンドを呼ぶ前に返る。
- `crates/voxid-cli/src/daemon_cmd.rs:1075`、`:1100` の単体テスト: `Privilege::Root` を渡し、`:149-158` でコマンドを呼ぶ前に返る。
- `adr0162_a1_daemon_lifecycle_start_status_stop` (`adr0162_daemon_cli.rs:134-215`): HOME と VOXID_RUNTIME_DIR を一時ディレクトリに向け、定義のファイルが無いため `stop` は IPC だけを送る。
- `daemon start` を設定の無い状態で動かす部分 (`adr0218_daemon_no_bootstrap.rs:100-122`): `daemon_cmd.rs:249-252` で `launchctl` の前に返る。
- `adr0182_i2_i3_a2_spawn_detached_daemon_writes_bootstrap_log` (`daemon_cmd.rs:1112-1134`): 偽のスクリプトを起動し、ログのディレクトリを引数で渡す。
- `adr0008_i11_service_install_writes_only_user_unit` (`crates/voxid-cli/tests/driver_cli.rs:278-329`): 偽の `systemctl` を `PATH` の先頭に置き、HOME と `XDG_CONFIG_HOME` を一時ディレクトリに向ける。
- ドライバの導入と削除: CLI のテストは `driver install --dry-run` と `--help` だけを動かす。`/usr/bin/killall coreaudiod` を呼ぶ `RealPrivilegedOps` (`crates/voxid/src/driver/inspect.rs:1216-1260`) を使うテストは無く、GUI のテストは偽の導入器 (`crates/voxid-gui/tests/adr0189_driver_settings_and_uninstall.rs:90-119`) を使う。
- `voxid daemon status`: `daemon_cmd.rs:490-540` はファイルの有無と IPC を読むだけで、サービス管理コマンドを呼ばない。

なお、既存のテストには、偽のコマンドを `PATH` の先頭に置く前例がある (`driver_cli.rs:278-297`)。
CI は `windows-latest` で `cargo test -p voxid -p voxid-cli` を動かす (`.github/workflows/ci.yml:222-235`)。
そのため、1 と 2 は Windows の CI でも `schtasks` を呼ぶ。

## 実装すること

### 1. サービス管理コマンドの記録モード

`voxid` は、環境変数 `VOXID_SERVICE_COMMAND_LOG` が空でないとき、サービス管理コマンドを起動せずに記録する。
対象は、`daemon_cmd.rs` と `driver_cmd.rs` が起動する `launchctl`、`systemctl`、`schtasks`、`reg` のすべてである。
記録モードでは、各コマンドの argv を空白区切りの 1 行にして、記録ファイルへ呼んだ順に追記し、終了コード 0 で成功したものとして扱う。
記録ファイルへ追記できないときは、コマンドを起動せずに、`voxid` を `EXIT_IOERR` で終える。
`VOXID_SERVICE_COMMAND_LOG` が空の文字列のときは、`VOXID_RUNTIME_DIR` (`lock.rs:35-36`) と同じく、設定していないものとして扱う。

この切り替えは、サービス管理コマンドを起動する一つの関数 `run_service_command` に集める。
今の `std::process::Command::new("launchctl")` などの 21 か所 (`daemon_cmd.rs:392`、`:399`、`:556`、`:560`、`:569`、`:586`、`:589`、`:593`、`:612`、`:620`、`:628`、`:633`、`:649`、`:655`、`:669`、`:678`、`:696`、`:711`、`:720`、`driver_cmd.rs:321`、`:341`) を、この関数の呼び出しに置き換える。
環境変数を読むのは、この関数の呼び出し元の 1 か所だけにする。

### 2. テスト用の共通ヘルパー

テストが `voxid` を起動するときは、共通ヘルパー `isolated_voxid(root: &Path) -> Command` を通す。
このヘルパーは、`root` の下のディレクトリへ次の環境変数をすべて向け、`VOXID_CONFIG` を外す。

- `HOME`、`XDG_CONFIG_HOME`、`XDG_STATE_HOME`、`APPDATA`、`LOCALAPPDATA`、`USERPROFILE`、`TMPDIR`
- `VOXID_RUNTIME_DIR`、`VOXID_LOG_DIR`
- `VOXID_SERVICE_COMMAND_LOG` (`root/service-commands.log`)

`XDG_RUNTIME_DIR` は変えない。
`VOXID_RUNTIME_DIR` が先に効くため (`lock.rs:35-38`)、ランタイムディレクトリの隔離には要らず、PipeWire のクライアントが使う値を壊さないためである。

ヘルパーは `crates/voxid-cli/tests/common/mod.rs` に置き、`voxid-cli` の結合テストのすべてのファイルから使う。
調査 5 の 1 から 6 のテストと、`CARGO_BIN_EXE_voxid` を起動するほかのテストを、このヘルパーに移す。
移すときに、テストの名前と、テストが確かめる中身は変えない。

### 3. macOS でログインユーザーのホームの外の LaunchAgent に launchctl を使わない (製品の不具合の修正)

macOS の `voxid daemon` は、自分の定義のパスがログインユーザーのホームの LaunchAgent のパスと一致するときだけ、`launchctl` を呼ぶ。
ログインユーザーのホームは、環境変数 `HOME` ではなく、`getpwuid_r(geteuid())` の `pw_dir` から決める。
自分の定義のパスは、今と同じく `$HOME/Library/LaunchAgents/com.voxid.engine.plist` である。
二つのパスは、両方の親ディレクトリを `std::fs::canonicalize` してから比べ、`canonicalize` が失敗した側は元のパスで比べる。

この確認を入れる理由は二つある。
一つ目に、`bootout` は Label で本物のサービスを外す (調査 2)。
二つ目に、`man launchd` の FILES の節は、利用者の LaunchAgent の置き場所として `~/Library/LaunchAgents` だけを挙げる。
そのため、`HOME` を変えて書いた plist に `launchctl` を使っても、ログイン時に読まれるサービスは作れず、本物のサービスを外すか再起動するだけになると考える (launchd がこの `~` を環境変数 `HOME` ではなくログインユーザーのホームとして読むことは推測で、未確認)。

一致しないときの振る舞いは、サブコマンドごとに次のとおりとする。

| サブコマンド | 一致しないときの振る舞い |
| --- | --- |
| `install` | plist は今と同じく書く。`launchctl` は呼ばない。`warning: <path> is outside the login user's LaunchAgents (<pw_dir>/Library/LaunchAgents); skipping launchctl` を標準エラーに出す |
| `uninstall` | plist は今と同じく消す。`launchctl` は呼ばない。同じ警告を出す |
| `start` | 定義のファイルが無いときと同じく、`spawn_detached_daemon` で起動する |
| `stop` | IPC の `Shutdown` だけを送る |
| `restart` | `plan_daemon_restart` に `service_installed = false` を渡し、定義のファイルが無いときと同じ手順で再起動する |

`pw_dir` を得られないときは、一致しないものとして扱う。
`launchctl print` の出力は読まない (調査 2)。

一致の判断は、純粋な関数 `launch_agent_is_login_owned(service_path: &Path, login_home: Option<&Path>) -> bool` に分ける。

### 4. 仕様と README

`docs/specifications.md` の `voxid daemon` の節に、記録モードの環境変数と、ログインユーザーのホームの確認を書き、この ADR へリンクする。
README にテストの動かし方の節があれば、`isolated_voxid` を使う旨を書く。

## 実装しないこと

- **Linux と Windows のサービス管理の修正**: `systemctl --user enable voxid-engine.service` と `schtasks /Create /TN VoxidEngine /F` も、別の HOME から動かすと本物のサービスに届くとコードからは読める。しかし、この環境では Linux と Windows で振る舞いを確かめていない。そのため、この ADR では製品の側を直さず、テストの側だけを記録モードで守る。
- **GUI のテストのヘルパー化**: 調査 5 の 7 は、偽のデーモンへの接続に失敗したときだけ起き、この環境では `voxid` が `PATH` に無いため起きない。GUI の `spawn_default_detached_daemon` と `CliDaemonRestartController` (`crates/voxid-gui/src/bridge/ipc.rs:67-78`) の隔離は、別の ADR で決める。
- **`voxid-cli` の結合テスト以外のテスト**: `crates/voxid/tests/` と `crates/voxid-gui/tests/` で `voxid` を起動するテストは、調査 5 の 7 と、`cargo run -p voxid-cli` で `profile` のサブコマンドを動かす `crates/voxid-gui/tests/adr0038_gui_voice_profiles.rs:162-171` のほかに見つからなかった。後者は `VOXID_RUNTIME_DIR` と `--config` を一時ディレクトリに向け、デーモンもサービス管理コマンドも起動しない。そのため、これらのクレートには `I4` のソースを読むテストを入れない。
- **停止の理由の区別**: `stopped reason=shutdown` を SIGTERM と IPC の `Shutdown` で分ける変更は、この ADR に入れない。
- **テスト用の Label と `launchctl print` による持ち主の確認**: トレードオフに書く理由で採らない。

## 型とデータ構造

```rust
/// root ADR 0224: the single entry point for service manager commands.
pub(crate) enum ServiceCommandMode<'a> {
    Execute,
    Record(&'a std::path::Path),
}

pub(crate) fn run_service_command(
    mode: ServiceCommandMode<'_>,
    program: &str,
    args: &[String],
) -> std::io::Result<std::process::ExitStatus>;

/// root ADR 0224 I5 (macOS only).
pub fn launch_agent_is_login_owned(
    service_path: &std::path::Path,
    login_home: Option<&std::path::Path>,
) -> bool;

/// Returns `pw_dir` of `getpwuid_r(geteuid())`, or `None` on failure.
pub fn login_home_dir() -> Option<std::path::PathBuf>;
```

`ServiceCommandMode` は、`VOXID_SERVICE_COMMAND_LOG` を読む 1 か所で作り、各呼び出しへ渡す。
`Record` のときの戻り値は、成功を表す `ExitStatus` とする。
`login_home_dir` は `voxid` クレートの `engine::lock` の `current_euid` の隣に置く。

## CLI の呼び出しとヘルプ

コマンドの引数とヘルプの文面は変えない。
記録モードは環境変数だけで切り替える。
次の例は Linux で `daemon install --no-start` を記録モードで動かしたときの期待である (`daemon_cmd.rs:569-586`)。

```
$ VOXID_SERVICE_COMMAND_LOG=/tmp/x/service-commands.log XDG_CONFIG_HOME=/tmp/x/config HOME=/tmp/x/home \
    voxid --config /tmp/x/config.toml daemon install --no-start
installed /tmp/x/config/systemd/user/voxid-engine.service
$ cat /tmp/x/service-commands.log
systemctl --user daemon-reload
systemctl --user enable voxid-engine.service
```

macOS で `HOME` をログインユーザーのホームの外に向けたときは、実装すること 3 により `launchctl` を呼ばないため、記録ファイルは空のままである。

```
$ VOXID_SERVICE_COMMAND_LOG=/tmp/x/service-commands.log HOME=/tmp/x/home \
    voxid --config /tmp/x/config.toml daemon install --no-start
warning: /tmp/x/home/Library/LaunchAgents/com.voxid.engine.plist is outside the login user's LaunchAgents (/Users/<user>/Library/LaunchAgents); skipping launchctl
installed /tmp/x/home/Library/LaunchAgents/com.voxid.engine.plist
```

## 不変条件

- `I1`: `run_service_command` は、`ServiceCommandMode::Record(path)` のとき子プロセスを起動せず、argv を空白区切りの 1 行にして `path` へ追記する。
- `I2`: `ServiceCommandMode::Record(path)` で `path` へ追記できないとき、`run_service_command` は子プロセスを起動せずに `Err` を返し、`voxid daemon` はその `Err` を受けて `EXIT_IOERR` で終わる。
- `I3`: `isolated_voxid(root)` が返す `Command` は、`HOME`、`XDG_CONFIG_HOME`、`XDG_STATE_HOME`、`APPDATA`、`LOCALAPPDATA`、`USERPROFILE`、`TMPDIR`、`VOXID_RUNTIME_DIR`、`VOXID_LOG_DIR`、`VOXID_SERVICE_COMMAND_LOG` のすべてを `root` の下のパスに設定し、`VOXID_CONFIG` を外す。
- `I4`: `crates/voxid-cli/tests/` の `*.rs` のうち、`common/mod.rs` のほかに、`CARGO_BIN_EXE_voxid` を `Command::new` に渡す箇所は無い。
- `I5`: `launch_agent_is_login_owned(service_path, login_home)` は、`login_home` が `Some(h)` で `service_path` が `h/Library/LaunchAgents/com.voxid.engine.plist` と同じパスを指すときだけ `true` を返し、`voxid daemon` は `false` のとき `launchctl` を一度も呼ばない。
- `I6`: `isolated_voxid(root)` で起動したヘッドレスのデーモンの `running headless ... log_path=<path>` の `<path>` は、`root` の下にある。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Execute` | 今と同じく子プロセスを起動する (自動テストでは確かめない。`A4` で手で確かめる) | `I1` |
| `VOXID_SERVICE_COMMAND_LOG=""` | `Execute` と同じ | `I1` |
| `Record(path)` で argv が `["systemctl", "--user", "daemon-reload"]` | 子プロセスは無く、`path` に `systemctl --user daemon-reload` の 1 行が増える | `I1` |
| `Record(path)` で 2 回呼ぶ | 呼んだ順に 2 行 | `I1` |
| `Record(path)` で `path` の親ディレクトリが無い | `Err`、子プロセスは無い。`daemon install --no-start` は `EXIT_IOERR` | `I2` |
| `login_home = None` | `false` | `I5` |
| `service_path = /Users/u/Library/LaunchAgents/com.voxid.engine.plist`、`login_home = /Users/u` | `true` | `I5` |
| `service_path = /tmp/h/Library/LaunchAgents/com.voxid.engine.plist`、`login_home = /Users/u` | `false` | `I5` |
| `login_home` へのシンボリックリンクを経た `service_path` | `true` | `I5` |
| `service_path = /Users/u/Library/LaunchAgents/other.plist`、`login_home = /Users/u` | `false` | `I5` |
| 結合テストのファイルが `Command::new(env!("CARGO_BIN_EXE_voxid"))` を直に書く | ソースを読むテストが失敗する | `I4` |

## 受けいれ条件

- `A1`: `cargo test --workspace` が、Linux と Windows の CI と macOS の手元で通る。
- `A2`: `isolated_voxid` で `daemon install --no-start`、`install`、`start`、`stop`、`restart`、`uninstall` を動かしたとき、`PATH` の先頭に置いた偽の `launchctl`、`systemctl`、`schtasks`、`reg` が一度も起動されない (`adr0224_i1_i5_a2_isolated_daemon_lifecycle_spawns_no_service_manager` で確かめる)。
- `A3`: macOS で本物の LaunchAgent を動かした状態で、サンドボックスの外から `cargo test --workspace` を動かした前後で、`launchctl print gui/$(id -u)/com.voxid.engine` の `pid` が変わらず、`~/Library/Logs/voxid/daemon.log` の `running headless` の行の数が変わらない (手で確かめる)。
- `A4`: macOS で本物の LaunchAgent を動かした状態で、`VOXID_SERVICE_COMMAND_LOG` を設定せずに `HOME=$(mktemp -d) voxid --config <一時の設定> daemon install --no-start` を動かすと、実装すること 3 の警告が標準エラーに出て、`launchctl print gui/$(id -u)/com.voxid.engine` の `pid` が変わらない (手で確かめる)。

## テスト設計

新しいテストは次のとおりである。

- `adr0224_i1_record_mode_appends_argv_without_spawning` (`daemon_cmd.rs` の単体テスト): `ServiceCommandMode::Record` で存在しない名前のプログラム (`voxid-adr0224-no-such-program`) を 2 回呼び、`Ok` が返ることと、記録ファイルの 2 行を確かめる。存在しない名前を使うため、子プロセスを起動しようとすれば `Err` になる。
- `adr0224_i2_record_mode_fails_closed_when_log_unwritable`: 親ディレクトリの無い記録ファイルで `run_service_command` を呼んで `Err` を確かめ、`isolated_voxid` で `VOXID_SERVICE_COMMAND_LOG` を親の無いパスに上書きして `daemon install --no-start` を動かし、Linux と Windows では終了コードが `EXIT_IOERR` であることを確かめる。macOS では実装すること 3 により `launchctl` を呼ばないため、終了コードは確かめない。
- `adr0224_i3_isolated_voxid_redirects_every_environment_root`: `isolated_voxid` が返す `Command` の `get_envs()` を読み、`I3` の変数がすべて `root` の下を指し、`VOXID_CONFIG` が外されていることを確かめる。
- `adr0224_i4_integration_tests_spawn_voxid_only_through_helper`: `crates/voxid-cli/tests/*.rs` を読み、`common/mod.rs` のほかに `CARGO_BIN_EXE_voxid` を `Command::new` に渡す箇所が無いことを確かめる。
- `adr0224_i5_launch_agent_ownership_by_login_home` (`voxid` クレートの単体テスト): 不変条件の表の `service_path` と `login_home` の組で、`launch_agent_is_login_owned` の戻り値を確かめる。シンボリックリンクの行は、一時ディレクトリの中にリンクを作って確かめる。
- `adr0224_i1_i5_a2_isolated_daemon_lifecycle_spawns_no_service_manager` (`crates/voxid-cli/tests/adr0224_service_isolation.rs`): `isolated_voxid` に、起動されたら印のファイルを作る偽の `launchctl`、`systemctl`、`schtasks`、`reg` を先頭に置いた `PATH` を足し、`daemon install --no-start`、`install`、`start`、`stop`、`restart`、`uninstall` を順に動かす。印のファイルが無いことを確かめる。Linux では記録ファイルの行を `daemon_cmd.rs:569-636` から決まる期待と比べ、macOS では記録ファイルが空で、標準エラーに実装すること 3 の警告があることを確かめる。`start` と `restart` が起動したデーモンは、`stop` で止める。
- `adr0224_i6_headless_daemon_log_stays_under_isolated_root` (Unix のみ): `isolated_voxid` で `run --foreground` を起動し、最初の `running headless` の行の `log_path=` が `root` の下にあることを確かめてから、SIGTERM で止める。

既存のテストは、調査 5 の 1 から 6 と、`CARGO_BIN_EXE_voxid` を起動するほかのテストを `isolated_voxid` に移す。
既存のテストの名前と、確かめる中身は変えない。

`A3` と `A4` は、本物の LaunchAgent が要るため、手で確かめる。
`A3` は、`launchctl print gui/$(id -u)/com.voxid.engine | rg 'pid ='` と `rg -c 'running headless' ~/Library/Logs/voxid/daemon.log` を、テストの前と後で比べる。

## トレードオフ

テストの守り方として、四つの案を比べた。

| 案 | 本物に届かないか | 製品への追加 | Windows の CI | 採否 |
| --- | --- | --- | --- | --- |
| 記録モードの環境変数 | 届かない。子プロセスを起動しない | 環境変数一つと、コマンドを起動する関数一つ | 同じ仕組みで動く | 採る |
| `PATH` の先頭に偽のコマンドを置く (`driver_cli.rs:278-297` の前例) | テストが `PATH` を設定し忘れると届く | なし | 偽のコマンドの形が OS ごとに違い、Windows で `schtasks` を偽物に替えられるかは未確認 | 主な仕組みには採らない。`A2` のテストで、記録モードが効いていることの確かめにだけ使う |
| テスト用の Label を環境変数で渡す | `bootstrap` が本物の launchd のドメインにテストのサービスを読み込む | 環境変数一つと、Label を使う 3 か所 | Linux のユニット名と Windows のタスク名も変える要がある | 採らない |
| `bootout` の前に `launchctl print` の `path =` と自分のパスを比べる | `print` と `bootstrap` は本物の launchd に届く | 出力を読む関数 | 守れない | 採らない。`man launchctl` が出力を「NOT API」と書くため (調査 2) |

製品の不具合の直し方には、ログインユーザーのホームとの比較を採った。
`launchctl print` の出力に依らず、`getpwuid_r` の `pw_dir` と自分のパスだけで決まるためである。
一方、`pw_dir` を得られないときに `launchctl` を呼ばない向きに倒すため、その環境では `voxid daemon install` が LaunchAgent を読み込まなくなる。
また、ログインユーザーのホームの外に `HOME` を向けて `voxid daemon install` を使う運用は、この ADR の後は `launchctl` を伴わない。
launchd がその plist をログイン時に読まないため、今もその運用でサービスは続かないと考える (推測)。

記録モードは、製品のバイナリにテストのための環境変数を一つ足す。
利用者がこの変数を設定すると、`voxid daemon` がサービスを登録しなくなる。
しかし、名前がその働きを表し、仕様に書くため、誤って設定する見込みは小さいと考える (推測)。

## 参考文献

- `man launchctl` (macOS、`bootstrap | bootout`、`kickstart`、`print` の節)
- `crates/voxid-cli/src/daemon_cmd.rs:132-325`、`:543-727`
- `crates/voxid/src/daemon.rs:11-20`、`:102-110`、`:351-360`、`:470-495`
- `crates/voxid/src/engine/lock.rs:16-18`、`:34-50`
- `crates/voxid/src/diagnostics.rs:390-404`
- [root ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [root ADR 0174: メニューバーとシステムトレイへの常駐デーモン状態表示と再起動操作の追加](0174-tray-daemon-status-and-restart.md)
- [root ADR 0189: macOS .app バンドルパッケージング、GUI ドライバ更新および削除、および sudo 案内除去](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)
- [root ADR 0202: クロスプラットフォームの統合インストーラーおよびアンインストーラー設計](0202-cross-platform-installer-and-uninstaller.md)
- [root ADR 0218: config.toml 非自動作成でのクリーン起動保証と LaunchAgent 無限ループ防止](0218-bootstrap-default-config-on-clean-install.md)
