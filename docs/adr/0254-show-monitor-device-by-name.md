# ADR 0254: `Monitor Out:` に機器の名前を出し、未接続と分かるようにする

Status: superseded-pending {"changes":[{"part":"実装すること / 4. 一覧の確かめ直し","by":["docs/adr/0278-apply-device-changes-off-ui-thread.md"],"kind":"supplement","note":"選択パネルを開いたときの取得も裏で行い、出ている行を動かさずに末尾へ足す。"}],"depends":["docs/adr/0013-physical-device-app-and-system-audio-capture.md","docs/adr/0167-multiple-configuration-profiles.md","docs/adr/0170-portable-dsp-chain-toml-import-export.md","docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md","docs/adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md","docs/adr/0218-bootstrap-default-config-on-clean-install.md","docs/adr/0235-unify-control-height-and-group-port-row.md","docs/adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md","docs/adr/0243-poll-daemon-off-ui-thread.md","docs/adr/0247-lock-config-read-modify-write.md"]}

## 文脈

左サイドバーの `Monitor Out:` のボタンは、選んだ機器を UID で表示する。
未接続の機器を選んでいると、`com.vbaudio.vbcableB:7229A5CF-...` のような長い UID が欄からはみ出し、見出しに重なり、右端でも切れる。

接続中の機器も UID で表示するので、はみ出しを直すだけでは、どの機器を選んだのか分からない。
UID は `30-A7-F5-2A-AD-E3:input` のように、機器の名前を含まないこともある（[root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) の「文脈」の例）。

本 ADR では、次の語を使う。

- UID: OS が機器に付ける識別子。`config.toml` の `monitor_device` に保存する。
- 機器の一覧: `CatalogSnapshot`。接続中の機器の UID と名前を持つ。
- 未接続: 機器の一覧に物理出力が一つ以上あり、その中に `monitor_device` の UID が無いこと。

## 判断項目

次の 4 点は、指示者が決める。
本文は、推す案で書いている。

1. 未接続の機器をどう表示するか。
   - 案 A: UID を縮めるだけにする。変更は最も小さいが、未接続であることも、どの機器かも分からない。
   - 案 B: `Not connected` を添え、機器は UID で示す。保存する値は増えないが、どの機器かは UID から推し量ることになる。
   - 案 C（推す）: `Not connected` を添え、最後に分かっていた名前で示す。名前が分からないときだけ UID で示す。代償は、設定の項目が一つ増えることである。
2. 名前をどこに持つか（1 で案 C を採るとき）。
   - 案 A（推す）: `config.toml` に、UID と名前の組で持つ。GUI を開き直しても残る。入力と出力の名前も、今は `config.toml` にある。
   - 案 B: GUI のメモリに持つ。保存する値は増えないが、機器を外したまま GUI を開くと UID に戻る。
3. 未接続かどうかを、いつ確かめ直すか。
   - 案 A（推す）: 今の時点（接続時と選択パネルを開いたとき）に、ウィンドウが前面に来たときと、主出力の障害が現れるか消えたときを足す。前面のまま機器を抜き差しし、障害にも現れないときは、表示が古いまま残る。
   - 案 B: 10 秒ごとに確かめる。遅れに上限ができるが、一覧の取得を繰り返す。Linux では、そのたびに `pw-dump` を起動する。
   - 案 C: 今の時点だけにする。機器をつないでも、選択パネルを開くまで `Not connected` が残る。
4. ほかの欄にも当てはめるか。
   - 推す案: 当てはめない。`Monitor Out:` と、診断の画面の主出力の名前だけを直す。ほかの欄は、すでに名前を表示している。

## 調査した事項

`origin/main` の `f323005` のコードを読んだ。
ビルドとテストは動かしておらず、画面も見ていない。
はみ出しの見え方は、本 ADR の依頼に書かれた報告による。
以下の `gui/` は `crates/voxid-gui/src/`、`core/` は `crates/voxid/src/` を指す。

### 1. `Monitor Out:` の表示

- ボタンの文字は `monitor_devices` の要素である（`gui/app/views/sidebar.rs:521-525`）。この配列には、一覧の `dev.uid` と `monitor_device` の値が入る（`gui/app/mod.rs:1225-1236`、`:1622-1633`）。名前は入らない。
- 選択パネルは `dev.name` を示すが、選んだ後に名前を捨てる（`gui/app/views/assets_sidebar.rs` の `PickerKind::MonitorDevice`、`gui/app/channels.rs:59` の `_label`）。
- 見出しとボタンは `justify_between` の行に並び、どちらにも縮む指定が無い（`gui/app/views/sidebar.rs:651-663`）。
- サイドバーの幅は、3 列の配置では、文字の倍率によらず 330 px である（`gui/app/views/sidebar.rs:103`）。

### 2. UID が画面に出る場所

`Monitor Out:` のほかに、`monitor_device` の UID を機器の名前として示すのは、診断の画面の主出力のカードである。
機器を開けないとき、`display_name` に UID が入る（`core/io.rs:2597-2611`、`:2646-2660`、`gui/degraded.rs:182-193`）。

ほかに UID が出るのは、診断の `Details`、OS の出力のミュートに失敗したときの文、入出力の警告とエラーの文である。
これらは詳細か元のエラーなので、本 ADR では直さない。

入力と出力の行、ノード、インスペクター、選択パネルは、設定か一覧の `name` を示す。
ただし、OS が名前を返さない機器では、一覧が `name` に UID を入れる（`core/catalog.rs:616`、`:933`、`:1506`）。

### 3. 機器の一覧を取る時点

GUI は、デーモンにつながったときと、選択パネルを開いたときだけ一覧を取る（`gui/app/mod.rs:1208`、`:1617-1621`、`gui/app/driver_assets.rs:560-565`）。
選択パネルを開くときの要求は、UI スレッドで応答を待つ。

Linux の一覧は、`pw-dump` か `pactl` を起動して作る（`core/catalog.rs:1107-1130`）。
どちらも失敗すると、物理出力に対応するとしたまま、空の一覧を返す。
一覧の取得にかかる時間は計測していない。

### 4. 関係する ADR

採択済みの ADR と仕様書に、未接続のモニター機器の表示の決まりは見つからなかった。
「記録」の列は、採択するときに相手の `Status` 行に書く関係である。

| ADR | 本 ADR との関係 | 記録 |
| --- | --- | --- |
| [root ADR 0013](0013-physical-device-app-and-system-audio-capture.md) | `Monitor Out:` の選択パネルを決めた。選べる項目は変えない | なし |
| [root ADR 0167](0167-multiple-configuration-profiles.md) | マシンごとの設定の一覧に、一つ足す | `supplement` |
| [root ADR 0170](0170-portable-dsp-chain-toml-import-export.md) | チェーンで禁じる鍵と、書き出しで伏せる値に足す | `supplement` |
| [root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) | 診断の主出力の `display_name` を補う | `supplement` |
| [root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)、[root ADR 0235](0235-unify-control-height-and-group-port-row.md) | 文字の倍率 1.0 から 2.0、320 px の幅、コントロールの高さの決まりに従う | なし |
| [root ADR 0218](0218-bootstrap-default-config-on-clean-install.md) | 復旧のときに `monitor_devices` を作り直す決まり（`I5` を含む）を、`monitor_device` と一覧から表示を決める形に変える | `replace` |
| [root ADR 0241](0241-merge-unsaved-gui-edits-with-external-config-changes.md)、[root ADR 0247](0247-lock-config-read-modify-write.md) | 新しい設定の項目も、同じ重ね合わせとロックで保存する | なし |
| [root ADR 0243](0243-poll-daemon-off-ui-thread.md) | 問い合わせのスレッドが送る要求に、一覧の取得を足す | `supplement` |

## 実装すること

### 1. 表示する文字

ボタンの文字は、次の表の上から順に、初めて当てはまるもので決める。
決めるのは純粋な関数 `monitor_output_label` だけにする。

| 状態 | ボタンの文字 | `Not connected` |
| --- | --- | --- |
| `monitor_device` が無いか空 | `None` | 出さない |
| `System Default` | `System Default` | 出さない |
| 一覧に UID がある | 一覧の名前 | 出さない |
| 一覧に UID が無く、保存した組の UID が一致する | 保存した名前 | 出す |
| 一覧に UID が無く、一致する組も無い | UID | 出す |

一覧の物理出力が空のときは、`Not connected` を出さない。
一覧をまだ取れていないとき、環境が物理出力に対応しないとき、Linux で一覧の取得に失敗したときは、どれも空になり、接続を確かめられないためである。

### 2. 名前の保存

`VoxidConfig` に `last_monitor_device` を足し、選択パネルで物理機器を選んだときに、UID と名前の組を `monitor_device` と同じ保存で書く。
名前だけでなく組で持つのは、CLI や手での編集で `monitor_device` だけが変わったときに、古い名前を別の機器に付けないためである。
組が一致しなければ使わないので、CLI、`MonitorSet`、`System Default` や `None` を選ぶ処理は、この項目に触れない。

GUI は、利用者が操作していないのに `config.toml` を変えないように、選ぶ操作のほかでは組を書かない。
今ある設定には組が無いので、未接続なら、機器を選び直すまで UID で示す。

保存の経路は、[root ADR 0241](0241-merge-unsaved-gui-edits-with-external-config-changes.md) と [root ADR 0247](0247-lock-config-read-modify-write.md) のままでよい。
重ね合わせは欄の名前によらず働き、外の変更と重なって `monitor_device` と組が食い違っても、UID が一致しない組は使わない。

古い版は、この項目を読み飛ばす。
`VoxidConfig` は知らない鍵を拒まず、デーモンにも JSON で送るためである（`core/config.rs:24-25`、`core/engine/ipc/mod.rs:490`、`:533`）。
ただし、古い版が `config.toml` を保存するとこの項目は消え、組が無い場合の表示になる。

`last_monitor_device` は、`monitor_device` と同じくマシンごとの設定として扱う。
構成プロファイルには入れず、チェーンで禁じる鍵（`FORBIDDEN_KEYS`）に足す。
チェーンの書き出しで伏せる値にも、組の UID と名前を足す。
今は `monitor_device` の値だけを集めるので（`core/chain.rs:1744`）、入力やノードの名前に組の値が入っていると、そのまま書き出される。
組だけが変わっても、音声機器は開き直さない。

### 3. 収めかた

- 見出し `Monitor Out:` は縮めず、折り返さない。
- ボタンは残りの幅までに収め、右に寄せる。長い文字は、末尾を省略記号にして 1 行で示す。
- 文字が縮んだときは、ツールチップで全体を示す。幅は、余白を含むボタンではなく、中の文字の要素で測る。
- `Not connected` は、ボタンの下の行に右寄せで置く。ボタンの中に置くと、文字の倍率 2.0 で名前の幅がほとんど残らないと推定するためである。
- ボタンの `aria_label` は、縮めない文字にする。未接続なら `, not connected` を続ける。

ボタンの高さは、今の決まりのままとし、例外を足さない。

### 4. 一覧の確かめ直し

GUI は、次のときにも機器の一覧を取り直す。
どちらも、`monitor_device` が UID のときだけ行う。

- ウィンドウが前面に来たとき。
- `IoDiagnostics` の `faulted_devices` に、`MasterOutput` の障害が現れたか、消えたとき。

要求は、[root ADR 0243](0243-poll-daemon-off-ui-thread.md) の問い合わせのスレッドで送り、UI スレッドは待たない。
取得に失敗したときは、前の一覧を使い続ける。
`MasterOutput` の障害を記録するのは macOS のコードだけなので（`core/io.rs:2614`、`:2663`）、Linux と Windows で働くのは、ウィンドウが前面に来たときだけである。

### 5. 診断の画面

主出力を開けなかったときの `display_name` は、`last_monitor_device` の UID が一致すれば、その名前にする。
一致しなければ、今と同じく UID にする。

### 6. 文書

[docs/specifications.md](../specifications.md) の `Monitor Out:` の段落と、マシンごとの設定の一覧に、本 ADR の内容を足す。

## 実装しないこと

- 入力と出力の行、ノード、インスペクターへの `Not connected` の表示と、警告、エラー、`Details` の文にある UID の置き換え。
- 選択パネルの項目の変更。未接続の機器を足すことを含む。
- `voxid monitor set` が受け付ける値の変更と、CLI からの名前の保存。
- 未接続の機器を選んでいるときの、音声の出力先の変更。

## 型とデータ構造

`core/config.rs` に、次を足す。

```rust
/// Name of the output device last chosen as the monitor, for when it is not connected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorDeviceMemo {
    pub uid: String,
    pub name: String,
}

pub struct VoxidConfig {
    // ...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_monitor_device: Option<MonitorDeviceMemo>,
}
```

`gui/` には、次を足す。
`monitor_devices` と `selected_monitor_device_idx` は表示に使わなくなるので消す。
これらを読む今のテスト（0132、0218）は、`monitor_device` と表示の文字を確かめる形に直す。

```rust
pub struct MonitorOutputLabel {
    pub text: String,
    pub not_connected: bool,
}

pub fn monitor_output_label(config: &VoxidConfig, catalog: &CatalogSnapshot) -> MonitorOutputLabel;
```

## 不変条件

- `I1`: 一覧に `monitor_device` の UID があるとき、文字は一覧の名前で、`not_connected` は偽である。
- `I2`: `not_connected` が真になるのは、`monitor_device` が空でも `System Default` でもなく、空でない物理出力の一覧にその UID が無いときだけである。
- `I3`: 保存した名前を使うのは、組の UID が `monitor_device` と等しいときだけである。
- `I4`: 文字の倍率 1.0 と 2.0 で、ボタンは見出しと重ならず、サイドバーの内側に収まり、高さは `apply_control_height` の値である。
- `I5`: 一覧の確かめ直しで、UI スレッドはデーモンの応答を待たない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 「表示する文字」の表の各行（空文字と、別の UID の組を含む） | 表のとおり | `I1`, `I2`, `I3` |
| 一覧の物理出力が空 | 保存した名前か UID だけ。未接続と示さない | `I2`, `I3` |
| 幅にちょうど収まる名前 | 縮めず、ツールチップは出ない | `I4` |
| 80 文字の UID、倍率 1.0 と 2.0、幅 330 px と 320 px | 省略記号で縮み、重ならない | `I4` |

## 受けいれ条件

- `A1`: `cargo test --workspace`、`cargo fmt --check`、`cargo clippy --workspace --all-targets -- -D warnings` が通る。
- `A2`: `last_monitor_device` の無い `config.toml` を読み書きしても、この項目は増えない。
- `A3`: 手で確かめる。隔離した設定の GUI で、未接続の UID を指定し、倍率 1.0 と 2.0 の画面で、重なりが無く、ツールチップに全体が出る。
- `A4`: [docs/specifications.md](../specifications.md) が、本 ADR の振る舞いと一致する。
- `A5`: 組の UID が `monitor_device` と違うときも、チェーンの書き出しに、組の UID と名前が現れない。

## テスト設計

次のテストを書く。
`I4` のテストは、直す前のコードで失敗することを先に確かめる。

- `adr0254_i1_i2_i3_label_follows_the_table`: 境界の入力の表のうち、文字に関する 2 行を `monitor_output_label` に与えて確かめる。
- `adr0254_i3_choosing_a_device_saves_its_name`: 選択パネルで選ぶと組が保存され、CLI と同じ `MonitorSet` で別の UID にすると、古い名前が使われないことを確かめる。
- `adr0254_i4_monitor_button_fits_the_sidebar`: 80 文字の UID を指定して描画し、見出し、ボタン、サイドバーの範囲を比べる。倍率と幅は、表の組み合わせにする。
- `adr0254_i5_refresh_does_not_block_the_tick`: `CatalogList` に答えない模擬デーモンで、ウィンドウを前面にした後のティックが 100 ms 以内に戻ることを確かめる。
- `adr0254_a2_absent_name_is_not_written`: 項目の無い設定を読み書きし、文面に現れないことを確かめる。
- `adr0254_a5_chain_export_hides_the_saved_device`: `monitor_device` と違う UID の組を持つ設定で、入力、出力、ノードの名前に組の UID と名前を入れて書き出し、どちらも現れないことを確かめる。

主出力の `display_name` は、名前を決める部分を関数に分け、`core/io.rs` の単体テストで確かめる。
`FORBIDDEN_KEYS` は、今ある 0170 のテストが、足した鍵も含めて確かめる。

## トレードオフ

保存した名前は、OS の側で機器の名前が変わっても更新されない。
古い名前が出るのは未接続の間だけである。

出力の機器が本当に 1 台も無いときも、一覧が空なので `Not connected` は出ない。

問い合わせのスレッドは要求を一つずつ送るので、一覧の取得に 3 秒以上かかると、[root ADR 0243](0243-poll-daemon-off-ui-thread.md) の決まりで `NOT RESPONDING` が出うる。

`Not connected` の行の分だけ、未接続のときに限り、下の出力の一覧が 1 行ずれる。

保存した名前を含む入力、出力、ノードの名前は、チェーンの書き出しで `Input 1` のような名前に変わるか、省かれる。

## 参考文献

なし
