# ADR 0244: 設定ファイルが無くてもデーモンを起動し直せるようにする

Status: accepted-pending {"depends":["docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0218-bootstrap-default-config-on-clean-install.md","docs/adr/0226-gui-always-attaches-to-daemon.md","docs/adr/0242-service-daemon-waits-for-engine-lock.md"]}

## 文脈

`config.toml` がまだ無い初回の状態では、GUI からデーモンを起動し直せない。
診断の `Reconnect Audio Service` は、5 秒待った後に `daemon did not respond to IPC Hello within 5s` で失敗する。
デーモンが動いているときは、デーモンを止めたまま失敗するので、音も止まる（コードからの判断で、画面では確かめていない）。

原因は、最初の起動と再起動で、デーモンに渡す引数が違うことである。
GUI の自動起動は、設定ファイルが無いと `--allow-missing-config` を渡し、デーモンはメモリ上の既定の設定で動く（[root ADR 0226](0226-gui-always-attaches-to-daemon.md) の 1 節と 2 節）。
一方、再起動を受け持つ `voxid daemon restart`（[root ADR 0174](0174-tray-daemon-status-and-restart.md) の 3 節）は、この指定を渡さない。

## 指示者が決める点

1. 前はあった `config.toml` が消えたときの、GUI からの再起動の扱い。
   - A（推す案）: 初回と同じく、既定の設定で起動する。GUI を開き直したときの今の振る舞いと同じになる。ただし、GUI とデーモンがメモリに持っていた設定は失われる。
   - B: 止める前に失敗する。動作中のデーモンは元の設定のまま残る。ただし、デーモンが落ちた後は、GUI を開き直すまで戻せない。GUI は、前にファイルがあったことを覚える必要がある。

## 調査した事項

コードは `origin/main` の `eb80cc0` で読んだ。

### 1. 画面での再現

macOS の隔離した環境で、設定ファイルが無い状態から GUI を起動し、デーモンを止めて `Reconnect Audio Service` を押した。
再起動は失敗し、`daemon-bootstrap.log` に `config file .../config.toml does not exist` と出た。
`config.toml` がある状態では、約 1 秒で戻った。

### 2. 再起動の経路

- トレイの `Restart Daemon` と診断の操作は、どちらも `request_daemon_restart` を呼ぶ（`crates/voxid-gui/src/app/tray_controller.rs:366`、`crates/voxid-gui/src/app/views/degraded_modal.rs:410`）。`bridge` があれば、`voxid --config <path> daemon restart` を子プロセスで動かす（`crates/voxid-gui/src/bridge/ipc.rs:72-83`）。
- `voxid daemon restart` は設定ファイルの有無を見ず、`Shutdown` と終了待ちを計画の先頭に置く（`crates/voxid-cli/src/daemon_cmd.rs:327-339`、`crates/voxid/src/daemon.rs:489-492`）。
- サービス（OS に登録したデーモンの起動の定義）があれば、起動はサービスに頼む（`crates/voxid/src/daemon.rs:493-542`）。どの OS の定義も `--allow-missing-config` を渡さないので、設定ファイルが無ければデーモンは起動しない（[root ADR 0226](0226-gui-always-attaches-to-daemon.md) の 2 節）。
- `bridge`（GUI のデーモンとの接続）が無いときの再接続は、自動起動と同じ経路の `start_bridge_reinit` を使うので成功する（[root ADR 0220](0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md)）。画面でも確かめた。

### 3. 設定の読み書き

GUI は、再起動の前に、保存を待っている編集を `config.toml` に書く（`crates/voxid-gui/src/bridge/ipc.rs:472`）。
書き込みに失敗すれば再起動を始めないので、初回でも利用者の編集は失われず、編集があれば再起動の時点で設定ファイルがある。

例外はウィンドウの位置と大きさで、ファイルが無い間は保存の対象にならない（`crates/voxid-gui/src/bridge/config_store.rs:329-333`）。
再起動の後は GUI がデーモンの設定を取り込むので（同 `ipc.rs:551-553`）、この値はメモリから消える。

一方、`--allow-missing-config` を付けたデーモンも、設定ファイルがあればそれを読む（`crates/voxid/src/host/mod.rs:113-119`）。

### 4. Windows の再起動

`voxid daemon restart` の `Shutdown`、終了待ち、`Hello` の待ちは、`#[cfg(unix)]` の中にある（`crates/voxid-cli/src/daemon_cmd.rs:383`、`392`、`462`）。
このため、Windows では、サービスが無いと動作中のデーモンを止めず、起動の結果も待たない。
この問題は設定ファイルがあっても起きるはずだが、実機では未確認である。

## 実装すること

[root ADR 0242](0242-service-daemon-waits-for-engine-lock.md) のマージ後に実装する。

### 1. `voxid daemon restart --allow-missing-config`

`voxid daemon restart` に `--allow-missing-config` を足す。
設定ファイルの有無は、root の拒否の後、デーモンを止める前に、CLI が一度だけ見る。

| 設定ファイル | 指定 | 振る舞い |
| --- | --- | --- |
| ある | あり、なし | 今と同じ |
| 無い | なし | デーモンを止めず、`daemon start` と同じ文と終了コードで失敗する |
| 無い | あり | デーモンを止め、`run --foreground --allow-missing-config` をデタッチして起動する。サービスには起動を頼まない |
| 有無を確かめられない（権限の不足など） | あり、なし | デーモンを止めずに失敗する |

設定ファイルが無く、サービスがあるときは、サービスを起動する段だけをデタッチの起動に置き換える。
Windows の `schtasks /End` は止める段なので残す。

### 2. GUI

GUI は、`voxid daemon restart` に常に `--allow-missing-config` を渡し、設定ファイルの有無を見ない。
有無を見るのが CLI だけになるので、GUI が見てから CLI が動くまでにファイルができても、食い違わない。
録音中の確認と、再起動の前の保存は変えない。

### 3. 文書

`docs/specifications.md`（`eb80cc0` の行番号）の 308 行目（`--allow-missing-config` を渡すもの）と 575 行目（再起動の手順）を直す。

## 実装しないこと

- `config.toml` を作ること（[root ADR 0218](0218-bootstrap-default-config-on-clean-install.md)）と、サービスの定義の変更。
- `voxid daemon start` の変更。今も、何も止めずに失敗する。
- `config.toml` が壊れているときの再起動。
- 調査した事項の 4 に書いた、Windows の再起動の問題。

## 型とデータ構造

```rust
// crates/voxid/src/daemon.rs
DaemonRestartStep::SpawnDetached {
    voxid_bin: PathBuf,
    config_path: PathBuf,
    allow_missing_config: bool, // 追加
}
```

再起動の計画を作る `plan_daemon_restart` と `plan_daemon_restart_for_uid` には、引数 `config_missing: bool` を足す。
真のときは、`allow_missing_config` が真の `SpawnDetached` を使う計画を返す。
GUI の `DaemonRestartController` の形は変えない。

## CLI の呼び出しとヘルプ

```
$ voxid --config <path> daemon restart --allow-missing-config
restarted
$ voxid --config <path> daemon restart          # 設定ファイルが無いとき
error: config file <path> does not exist
$ voxid daemon restart --help                   # 次の行を足す
      --allow-missing-config  Start with the default configuration in memory when config.toml is missing (the file is not created)
```

## 不変条件

- `I1`: 設定ファイルが無くて指定も無いとき、または有無を確かめられないとき、`voxid daemon restart` は失敗し、`Shutdown` を送らず、サービスのコマンドも呼ばない。
- `I2`: 設定ファイルが無く、指定があるとき、どの OS の計画も、サービスを起動するコマンドを含まず、`allow_missing_config` が真の `SpawnDetached` を一つ含む。
- `I3`: 設定ファイルがあるとき、計画は指定の有無で変わらず、`allow_missing_config` が真の段を含まない。
- `I4`: `voxid daemon restart` は、どの場合も `config.toml` を作らない。
- `I5`: GUI が再起動で渡す引数は、設定ファイルの有無によらず `--allow-missing-config` を含む。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| ファイル無し、指定なし、デーモンが動作中 | 失敗し、同じ PID のデーモンが応答を続ける | I1, I4 |
| ファイルの有無を確かめられない | 同上 | I1, I4 |
| ファイル無し、指定あり、デーモンが動作中か停止中 | 新しい PID のデーモンが応答する | I2, I4 |
| ファイル無し、指定あり、サービスあり（三つの OS） | サービスに起動を頼まない | I2 |
| ファイルあり、指定あり、サービスの有無 | 今の計画と同じ | I3 |
| CLI が無いと判断した後、デーモンが読む前にファイルができる | できたファイルの設定で起動する | I2 |
| 保存を待つ編集がある初回の GUI | 保存してから再起動し、編集が残る | I5、root [ADR 0174](0174-tray-daemon-status-and-restart.md) I4 |

## 受けいれ条件

- `A1`: `cargo test --workspace` と `cargo clippy --workspace --all-targets -- -D warnings` が通る。
- `A2`: macOS の隔離した環境で、設定ファイルが無い状態から GUI を起動し、デーモンの動作中と停止後のそれぞれで再起動すると、どちらも接続が戻り、`config.toml` は作られない。

## テスト設計

- `crates/voxid/tests/adr0244_restart_plan.rs`: `I2` と `I3`。三つの OS、サービスの有無、ファイルの有無の組み合わせで計画を比べる。
- `crates/voxid-cli/tests/adr0244_restart_without_config.rs`（Unix）: `I1`、`I2`、`I4`。隔離した実行時ディレクトリで本物のデーモンを動かし、PID と応答を確かめる。サービスのコマンドは `VOXID_SERVICE_COMMAND_LOG` で記録だけにする。
- `crates/voxid-gui/src/bridge/tests.rs`: `I5`。引数を組み立てる関数を切り出して確かめる。保存の順序は、差し替えた `DaemonRestartController` の中で `config.toml` を読んで確かめる。

`A2` は手で確かめる。

## トレードオフ

GUI が設定ファイルの無いときだけ `start_bridge_reinit` を使う案は採らない。
動作中の再起動では、GUI も `Shutdown` と終了待ちを受け持つことになり、手順を CLI に一本化した [root ADR 0174](0174-tray-daemon-status-and-restart.md) に反する。
また、CLI を直接使ったときに、止めたまま失敗する問題も残る。

この指定を知らない古い `voxid` と新しい GUI を組み合わせると、再起動は引数の誤りで失敗する。
GUI は自分と同じ場所の `voxid` を先に使うので、同じ版を入れていれば起きない。

サービスが待機している間に `config.toml` を消すと、再起動が一度失敗しうる。
待機していたデーモンが先にロックを取り、設定ファイルが無いので終わるまでの間に、新しいデーモンがロックを取れずに終わるためである。
もう一度押せば起動すると考えるが、確かめていない。

デタッチして起動したデーモンが落ちても、初回の自動起動と同じく、OS は起動し直さない。

## 参考文献

なし
