# ADR 0301: CLI は、変えた値をデーモンへの要求で伝える

Status: accepted-pending {"depends":["docs/adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md","docs/adr/0247-lock-config-read-modify-write.md","docs/adr/0287-apply-changes-made-during-io-recovery.md"]}

## 文脈

音声機器の復旧中に `voxid devices disable` で OFF にした入力が、復旧の後に ON に戻ることがある。起こるのは、`config.toml` の保存、OBS のシーン、このコマンドの順に届き、シーンがその入力を ON とするときである。

[root ADR 0287](0287-apply-changes-made-during-io-recovery.md) の `I6` は、シーンの後に受けた OFF が、待つシーンの適用の後も効くと決めた。しかし CLI は、`config.toml` を書いた後に「読み直せ」とだけ頼む。どの値を変えたかは、デーモンに届かない。0287 は、シーンより先に保存されて待っていたファイルの値を、シーンの後の変更として控えないとも決めている。このため、CLI の OFF は後の変更と認められない。

そこで本 ADR は、CLI が変えた値を要求で伝えるように決める。

本 ADR では、次の語を使う。「復旧」と「待つシーン」の意味は 0287 と同じである。

- 値の要求: `DevicesMute` のように、対象と一つの値を指す IPC の要求。
- 読み直しの要求: `ReloadConfig` のように、`config.toml` を読み直すことだけを頼む要求。

## 指示者が決める点

1. 変えた値の伝え方。推奨は、CLI が値の要求を送る案 A である。理由は「案の比較」に書く。
2. 対象にするコマンド。推奨は、`devices enable`、`devices disable`、`send set` の三つに限ることである。ほかのコマンドは、一つの値を指せないか、値を伝えても音が変わらない。理由は「調査した事項」の 2 に書く。

以下は、どちらも推奨のとおりに決めたものとして書く。

## 調査した事項

コードは PR 199 の `9e8d25f` で読んだ。ビルド、テスト、実機の操作は行っていない。文脈に書いた現象も、コードから分かったことである。

### 1. 値の要求だけが、待つシーンの後の変更として残る

- `devices enable` と `devices disable` は、ファイルを書いた後に `ReloadConfig` を送る (`crates/voxid-cli/src/main.rs:902-925`)。
- `send set` は、値の入った `SendSet` を送る (`crates/voxid-cli/src/mixer_cmd.rs:489-507`)。しかしデーモンは、値の範囲と送り先を確かめるだけで、`ReloadConfig` と同じ読み直しをする (`crates/voxid/src/host/dispatch.rs:94-130`)。
- ミュート、音量、グループの ON/OFF などは、値の要求である (`dispatch.rs:324-372`)。デーモンは、その値がファイルと一緒に入っても、今と同じ値でも、シーンの後の変更として控える (`crates/voxid/src/host/waiting.rs:141`、`:176-196`、コミット `04107fc`)。
- 入力と出力の ON/OFF を指す値の要求は、まだ無い (`crates/voxid/src/engine/mod.rs:500-663`)。

### 2. 読み直しの要求を送るコマンド

`ReloadConfig` を送る箇所は 25 ある (`rg -o ReloadConfig crates/voxid-cli/src | wc -l`)。待つシーンとの関係で分けると、次のとおりである。スナップショットのシーンが変えるのは、入力、出力、グループ、センドと、選んだスナップショットの `id` である (`crates/voxid/src/edit.rs:1167-1180`)。

| コマンド | 一つの値を指せるか | 待つシーンとの関係 |
| --- | --- | --- |
| `devices enable`、`disable` | 指せる | シーンが上書きする。本 ADR で直す |
| `devices rename` | 指せる | シーンが表示名を戻しうるが、音は変わらない |
| `devices add`、`remove`、`group create`、`delete`、`add-member`、`remove-member`、`send remove` | 指せない。並びか所属を変える | シーンが並びごと上書きする |
| `ducking enable`、`disable`、`set` | 指せる | スナップショットのシーンは触れない。構成プロファイルを替えるシーンでは、後の変更は OFF とミュートしか残らない (`waiting.rs:81-98`)。値を伝えても結果は同じ |
| `ducking add`、`remove`、`bgm add-track`、`remove-track`、`foley add`、`remove` | 指せない | `ducking set` と同じ |
| `obs set`、`bind`、`unbind` | 指せるものもある | シーンは触れない |
| `config-profile save --activate`、`switch`、`rename`、`delete`、`chain import` | 指せない | 設定の多くを一度に替える |

要求の名前は違うが、`snapshot apply`、`profile use`、`profile set` も読み直しだけになる (`dispatch.rs:122-124`)。どれも一つの値を指さない。

### 3. 版の違う組、止まったデーモン、ロック

- デーモンは、読めない要求に `invalid_request` を返し、何も変えない (`crates/voxid/src/engine/ipc/mod.rs:388-400`、`:549-550`)。今の CLI は、断られると `config.toml` を元に戻す (`mixer_cmd.rs:309-323`)。新しい要求を足すだけだと、新しい CLI の `devices disable` は、古いデーモンの下で失敗する。
- デーモンが動いていなければ、CLI はファイルを書くだけで成功する (`crates/voxid-cli/src/engine_cmd.rs:170`)。値は、次の起動で読まれる。
- Windows の CLI は、変更をデーモンに何も送らない (`engine_cmd.rs:175-179`)。デーモンは、ファイルの監視だけで変更を知る。
- CLI は、設定ロックの中でファイルを書き、ロックを放してから要求を送る ([root ADR 0247](0247-lock-config-read-modify-write.md)、`mixer_cmd.rs:258-270`)。どの要求を送るかは、ロックに影響しない。

## 案の比較

| 案 | 効き方 | 代償 | 評価 |
| --- | --- | --- | --- |
| A: CLI が値の要求を送る | 利用者が変えた値だけが、待つシーンの後に残る。ON も音量も同じに扱える | 要求を一つ足し、古いデーモンのための送り直しが要る | 推す |
| B: 読み直しの要求が取り込んだファイルの OFF とミュートを、すべて控える | CLI を変えずに、OFF だけが残る | シーンより先に保存された OFF も控える。シーンが ON にするはずの入力まで OFF になる。0287 の決まりも変える | 採らない |
| C: 変えない | 今の穴が残る | 実装は要らない。利用者が復旧の後にもう一度 OFF にする | 採らない |

A を推すのは、利用者の操作の順を、推測せずに守れるためである。B のデーモンは、ファイルのどの値がいつ書かれたかを知らないので、古い OFF と今の OFF を見分けられない。C は、音を止める操作が必ず効くという 0287 の方針に反する。

## 実装すること

### 1. ON/OFF の値の要求

`IpcRequest` に `DevicesEnabled` を足す。`devices enable` と `devices disable` は、`ReloadConfig` の代わりにこれを送る。デーモンは、ほかの値の要求と同じ経路 (`requested_value` と `requested_change`) で扱う。`kind` を省いたときの探し方と、機器が無いときの答えは、`DevicesMute` と同じにする。

### 2. `SendSet` の値を使う

デーモンは、`SendSet` も値の要求として扱う。控える値は、音量、センドの ON、指定があればタップである。どれも `send set` がファイルに書く値である (`edit.rs:1068-1099`)。`send set` はセンドが無ければ作るので、作ったセンドも控える。要求の形と、`invalid_gain` と `send_target_not_found` の答えは変えない。

### 3. 古いデーモン

CLI は、`DevicesEnabled` に `invalid_request` が返ったら、`ReloadConfig` を一度だけ送り直す。その答えを、今と同じに扱う。ほかの誤りでは送り直さない。古い CLI は今と同じ要求を送るので、新しいデーモンも今と同じに動く。

### 4. 文書

`docs/specifications.md` の、シーンの後の変更の説明に、この二つの要求を足す。`docs/roadmap.md` の「復旧中の CLI の OFF が、待つシーンに負ける順」を消す。

## 実装しないこと

- 並びを変えるコマンドと、設定の多くを替えるコマンドの値を伝えること。待つシーンが先に消した機器を戻す場合は残る。
- 手で `config.toml` を編集して OFF にした場合の扱い。0287 の決まりのままとする。
- Windows の CLI からデーモンへの通知。通知が無い間、この穴は Windows に残る。

## 型とデータ構造

```rust
// IpcRequest に足す。JSON のフレームで送るので、フレームの種類は増えない。
DevicesEnabled {
    id: String,
    kind: Option<String>, // "input" か "output"。DevicesMute と同じ
    enabled: bool,
},
```

## 不変条件

- `I1`: 待つシーンの後に受け付けた `DevicesEnabled` と `SendSet` の値は、シーンが構成プロファイルを替えない限り、その値がファイルと一緒に入っても、今の値と同じでも、シーンの適用の後に残る。替えるときは、同じ `id` の機器が残る限り、OFF だけが残る。
- `I2`: 要求に書いた値のほかは、ファイルと一緒に入っても、シーンの後の変更として控えない。
- `I3`: 待つシーン、待つファイル、保存していない編集のどれも無ければ、`devices enable`、`devices disable`、`send set` の後の設定は、読み直しの要求を送ったときと等しい。
- `I4`: CLI は、`DevicesEnabled` に `invalid_request` が返ったときだけ、`ReloadConfig` を一度送る。
- `I5`: デーモンが動いていなければ、三つのコマンドはファイルだけを変え、成功する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 復旧中に、ファイルの保存、入力を ON とするシーン、`devices disable` の順で届く。ノードグラフの有無の両方で行う | 復旧の後も OFF。シーンのほかの値は適用される | I1, I2 |
| 同じ順で、入力がもう OFF のときに `devices disable` が届く | 復旧の後も OFF | I1 |
| 同じ順で、シーンが OFF とする入力に `devices enable` が届く | 復旧の後は ON | I1 |
| 同じ順で、出力に行う。`--kind` を省く | 入力と同じ | I1 |
| 同じ順で `send set` が届く。センドがある場合、OFF の場合、無い場合 | 復旧の後も、CLI の音量で ON | I1 |
| 先に保存されたファイルが別の入力を OFF とし、シーンが ON とする。その後に `devices disable` が届く | 別の入力は、シーンの値になる | I2 |
| 構成プロファイルを替えるシーンの後に、`devices disable` と `devices enable` が別の入力に届く | OFF は残り、ON は残らない | I1 |
| 復旧も、保存していない編集も無いときに、三つのコマンドを使う | 今と同じ設定になる | I3 |
| デーモンが `invalid_request` を返す。別の誤りを返す | 前者は読み直しを頼んで成功する。後者は送り直さず、`config.toml` を戻す | I4 |
| デーモンが動いていない | ファイルが変わり、終了コードは 0 | I5 |

## 受けいれ条件

- `A1`: `I1` から `I5` のテストと、`cargo clippy --workspace --all-targets -- -D warnings` が CI で通る。
- `A2`: `docs/specifications.md` と `docs/roadmap.md` が、「実装すること」の 4 のとおりになっている。

## テスト設計

- `adr0301_i1_i2_value_of_the_cli_stays_over_a_waiting_scene`: `crates/voxid/src/host/waiting/tests.rs` に置く。`adr0287_i6_value_of_a_request_stays_when_it_comes_with_the_file` と同じ手順に、ON/OFF とセンドの行を足す。直す前に失敗することを確かめる。
- `adr0301_i3_requests_leave_what_a_reload_leaves`: `host/config_watch.rs` の単体テストで、二つの要求の後の設定を比べる。
- `adr0301_i4_older_daemon_gets_a_reload` と `adr0301_i5_commands_work_without_a_daemon`: `crates/voxid-cli/tests/` に置く。前者は、偽のデーモンが受けた要求の列を見る。

## ほかの ADR との関係

採択するときに、コミット済みの ADR の `Status` の `changes` に、`supplement` を足す。

| ADR | 部分 | 内容 |
| --- | --- | --- |
| [0287](0287-apply-changes-made-during-io-recovery.md) | 実装すること / 2. 断ったシーン | CLI の ON/OFF とセンドの値も、シーンの後の変更として控える |
| [0241](0241-merge-unsaved-gui-edits-with-external-config-changes.md) | 実装すること / 4. デーモンの読み直し | 音量やミュートと同じ手順で扱う要求に、ON/OFF とセンドを足す |

0247 の手順は変えない。

## トレードオフ

値の要求で断られたとき、CLI が示す誤りの種類は、`reload_failed` から `engine_error` に変わることがある。終了コードと、`config.toml` を戻すことは変わらない。

復旧していないときに、保存していない編集が `devices disable` に勝つ動きは変わらない。GUI で入力を ON にして保存する前に `devices disable` を使うと、要求の値はすでにファイルにあるので、保存していない編集が残り、ON のままになる ([root ADR 0241](0241-merge-unsaved-gui-edits-with-external-config-changes.md) の「実装すること」の 4)。ミュートと同じ動きである。OFF にするには、GUI の保存の後にもう一度 `devices disable` を使う。

この三つではないコマンドでは、復旧中に受けた変更が待つシーンに負けうる。たとえば `devices remove` で消した入力を、シーンが戻して鳴らすことがある。

## 参考文献

なし
