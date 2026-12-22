# ADR 0232: 下部の BGM / SE デッキを中央ツールバーのボタンで開閉する

Status: accepted-pending

## 文脈

画面の下端には、`BGM Deck`、`Foley Loops`、`SE Queues` の 3 枚のカードを並べた領域がある。
本 ADR では、この領域を「デッキ」と呼ぶ。
デッキは常に表示され、閉じる手段が無い。

指示者は、デッキを開閉するボタンを `Waveform`、`Node Editor`、`EQ`、`Split` の並びに足すことを求めた。
理由は、BGM、フォーリー、SE を誰もが使うとは限らないことである。
使わない人にとって、デッキは波形とノードエディタの高さを減らすだけの領域になる。

本 ADR は、ボタンの形、既定の状態、保存のしかた、閉じている間の振る舞いを決める。

## 調査した事項

コミット `580b14c` のソースコードを `rg` と `sed -n` で読み、次のことを確かめた。
ビルドと実機での計測はしていない。

### 1. 上部のボタン

中央ペインの `center-toolbar` は、`mode-wf`、`mode-ne`、`toggle-eq-panel`、`mode-split` の 4 つのボタンを左から並べ、幅が足りなければ折り返す（`crates/voxid-gui/src/app/views/waveform.rs:1014-1097`）。
`EQ` のボタンは `show_eq_panel` を反転し、`persist_ui_layout()` で保存する（同 1074-1082 行）。
この並びと `Split` を右端に置くことは、[root ADR 0102](0102-center-pane-toggle-buttons-and-split-right.md) が決めた。

ボタンの数には上限がある。
[root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) は `CenterToolbar` を 4 件までとし、`crates/voxid-gui/src/ui/ia.rs:89-95` がその値を持つ。
今は 4 件なので、一つ足すだけで上限を超える。
この値 4 は、`adr0204_restore_top_bar_controls.rs:442`、`adr0211_gui_recorded_default_loop.rs:365`、`adr0212_restore_bgm_deck_transition_controls.rs:315` のテストにも書かれている。

`pill_button` は、押された状態を色だけで示し、読み上げに `aria_toggled` を渡さない（`crates/voxid-gui/src/ui/controls.rs:433-454`、`642-663`）。

### 2. デッキの配置と高さ

画面の幅が 640 px 以上のとき、シェルは 3 ペインの配置（`ReflowMode::ThreePane`）になる。
デッキは、サイドバー、中央ペイン、右ペインの行の下に、高さを変えるハンドル `deck-height-divider` とともに置かれる（`crates/voxid-gui/src/app/mod.rs:845-867`）。
デッキの高さ `deck_height_px` は 96〜320 px で、既定は 148 px である（`crates/voxid/src/config.rs:873-877`）。
ハンドルの高さは 24 px である（`ui/tokens.rs:104`）。
上の行は `flex_1()` なので、デッキとハンドルを描かなければ、その高さがそのまま上の行に戻る。
既定の高さなら 172 px である。

カードの並びは、画面の幅で変わる（`crates/voxid-gui/src/app/views/bgm_se.rs:107-152`）。

| 画面の幅 | 並び |
| --- | --- |
| 1120 px 以上 | 横に 3 列 |
| 920 px 以上 1120 px 未満 | 左に BGM と Foley の縦積み、右に SE |
| 640 px 以上 920 px 未満 | 縦に 1 列 |

幅が 640 px 未満のときは、1 ペインの配置（`ReflowMode::SinglePane`）になる。
このとき、デッキは `BGM / SE` のタブで表示する（`app/mod.rs:868-917`）。

### 3. レイアウトの保存

`ui_layout` の項目は `UiLayoutConfig` にある（`config.rs:1045-1119`）。
構造体に `#[serde(default)]` が付くので、欠けた項目は `UiLayoutConfig::default()` の値になる。
`show_eq_panel` は、値が不正なら `true` に戻す（`deserialize_bool_true_on_err`、`config.rs:948-954`）。

GUI は設定を daemon から受け取る（`crates/voxid-gui/src/bridge/startup.rs:170-171`）。
`config.toml` が無いとき、GUI は `--allow-missing-config` を付けて daemon を起動し、daemon は `VoxidConfig::default()` で始まる（`crates/voxid/src/host/mod.rs:109-115`）。
したがって、「初めて使う人」の設定は、この 1 か所で決まる。

### 4. デッキに物を足す経路

SE のパッドかキューを足す処理は、SE カードの `Collapse` を解いてレイアウトを保存する（`crates/voxid-gui/src/app/driver_assets.rs:1373-1374`、`2169-2170`、`2330-2331`）。
アセットの一覧には、ドラッグをせずに SE のパッドを足す `+ SE` のボタンがある（`views/assets_sidebar.rs:588-600`）。
アセットのドロップ先は、各カードと SE キューのピルである（`bgm_se.rs:927`、`1102`、`1249`、`1363`）。

実装中の [root ADR 0223](0223-bgm-and-se-assets-play-through-deck-inputs.md)（BGM と SE をデッキの入力から流す）は、アセットの一覧の `+` を、BGM と Foley のトラックの登録にも使う。

### 5. 閉じたときに残る状態

SE の検索欄が入力を受けている間（`se_search_focused`）、キーの入力は検索の文字になり、SE のショートカットは動かない（`app/mod.rs:719-742`）。
デッキを隠すだけでこの状態を残すと、見えない検索欄がキーの入力を取り続ける。
SE のショートカットは、カードが見えているかどうかを調べない（`bgm_se.rs:573-594`）。

再生中かどうかは、GUI の次の状態で分かる。

| デッキ | 状態 | 元 |
| --- | --- | --- |
| BGM | `bgm_playing` | GUI で行った操作 |
| Foley | 有効なトラックの `file_loop_playing` | GUI で行った操作 |
| SE | `cached_se_queue_statuses` の `active` と `queued` | 250 ms ごとに daemon へ問い合わせた値 |

BGM と Foley の状態は GUI の起動時に「停止」から始まる（`app/mod.rs:1552`、`1631`）。
エンジンの `IpcResponse` には SE のキューの状態を返す `SeQueueStatus` があるが、BGM の再生状態を返すものは見つからなかった（`crates/voxid/src/engine/mod.rs`）。
そのため、CLI や Stream Deck から始めた BGM は、今もカードに `PLAYING` と出ない。

## 実装すること

### 1. ボタンを一つ足す

`center-toolbar` の `EQ` と `Split` の間に、`BGM / SE` のボタン（`toggle-bottom-deck`）を一つ足す。
並びは `Waveform`、`Node Editor`、`EQ`、`BGM / SE`、`Split` になる。
ラベルは、1 ペインの配置のタブと同じ語にする。

ボタンは、3 枚のカードをまとめて開閉する。
一つにまとめる案と、`BGM`、`Foley`、`SE` に分ける案を、次のとおり比べた。

| 観点 | 一つ | 三つ |
| --- | --- | --- |
| ボタンの数（上限は今 4 件） | 5 件 | 7 件 |
| 使わない人が全部を閉じる手間 | 1 回 | 3 回 |
| 高さが戻る条件 | 閉じれば戻る | 3 枚とも閉じたときだけ戻る |
| 一部だけを使う人 | 使わないカードも見える | 使うカードの幅が広がる |
| 並びの種類（3 ペインの配置） | 今の 3 通り | カードの組み合わせ 7 通りに、幅の 3 通りを掛ける |

デッキの高さは、どの幅でも `deck_height_px` の一つの値で決まるので、1 枚を閉じても戻らない。
求められているのは、使わない人の画面から領域をなくすことなので、一つにまとめる。

ボタンは `aria_toggled` で開閉の状態を読み上げに渡す。
ほかのボタンと同じく、`Tab` で移り、`Enter` か `Space` で押せるようにする。
高さは文字サイズの倍率に従い、幅が足りなければ今の `flex_wrap()` で折り返す。

[root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) が求める増築防止の確認は、次のとおりである。

1. 階層は `Primary` とする。配信中にデッキを開く操作だからである。
2. `CenterToolbar` の上限 4 件を超えるので、上限を 5 件に上げる。
3. `View ▾` などのメニューには入れない。指示者が、この並びに置くことを求めたためである。

### 2. 閉じたときは、デッキとハンドルを描かない

`show_bottom_deck` が偽のとき、3 ペインの配置では `bottom-bgm-se-deck` と `deck-height-divider` のどちらも描かない。
空いた高さは、上の行が使う。
`deck_height_px` は変えず、開き直すと元の高さに戻る。

`View ▾` の `Deck Height` の行は、閉じていても残す。
`EQ Height` の行が、EQ を閉じていても残ることに合わせる。

SE カードの `Collapse` は今のまま残す。
`Collapse` は SE カードの中身だけを畳む操作で、`se_panel_collapsed` に保存する。
デッキの開閉は、この値を変えない。

### 3. 閉じても音を止めない

開閉は表示だけを変え、再生の命令を送らない。
BGM、フォーリーループ、SE のキューは鳴り続ける。
SE のショートカット、CLI、Stream Deck からの操作も、閉じたまま使える。

閉じるときは、`se_search_focused` を偽にし、開いているコンテキストメニューを閉じる。
この処理は、ボタンを押したときも、`config.toml` の読み直しで閉じたときも行う。

### 4. 閉じている間の再生を文字で知らせる

デッキを閉じている間に音が鳴っているとき、`center-toolbar` の右端に、押せない表示 `deck-playing-status` を出す。
文字は `Playing: BGM, Foley, SE` の形で、鳴っているものだけを並べる。
色だけに頼らず、読み上げには `Role::Status` で渡す。

ボタンのラベルは変えない。
ラベルの幅が変わると、再生のたびに `Split` の位置がずれるためである。

鳴っているかどうかは、カードの表示と同じ状態から決める。
SE は、`active` か `queued` が 1 以上のキューがあれば、鳴っているとみなす。

### 5. デッキに物を足したら開く

利用者がデッキに BGM のトラック、フォーリーのトラック、SE のパッドを足すか、`+ Add SE Queue` でキューを足し、それが成功したら、デッキを開いて保存する。
SE のときは、今と同じく `Collapse` も解く。
足したものがどこに入ったかを見せるためである。
失敗したときと、入力ピッカーから入力を足したときは、開閉を変えない。

閉じている間は、カードが無いのでドロップ先も無い。
`BGM / SE` のボタンはドロップ先にしない。
3 枚のカードのどれに入れるかが、ボタンだけでは決まらないためである。
ドロップするときは先にデッキを開くか、アセットの一覧の `+` か `+ SE` を使う。

### 6. 1 ペインの配置では、タブだけで切り替える

幅が 640 px 未満のとき、`BGM / SE` のタブは `show_bottom_deck` に依らず常に出し、選ぶとデッキを表示する。
この配置ではデッキが高さを奪わないので、`toggle-bottom-deck` と `deck-playing-status` は出さない。
幅が 640 px 以上に戻ると、保存した開閉の状態に従う。

### 7. 状態を保存し、初めて使う人には閉じて見せる

`UiLayoutConfig` に `show_bottom_deck: bool` を足し、`persist_ui_layout()` と `apply_ui_layout_config()` で保存と復元をする。
既定は、次のとおり設定ファイルの有無で分ける。

| 場合 | 既定 | 理由 |
| --- | --- | --- |
| `config.toml` があり、項目が無いか不正 | 開く | 今の利用者の画面を変えない |
| `config.toml` が無い（初めての起動） | 閉じる | 誰もが使うとは限らず、開くボタンはいつも見える |

`UiLayoutConfig::default()` は `true` とする。
欠けた項目が `default()` と一致するという [root ADR 0094](0094-persist-and-restore-ui-state.md) の I1 を保つためである。
初めての起動だけは、`load_daemon_config` がファイルの無いときに返す設定を `VoxidConfig::for_first_run()` に替え、`show_bottom_deck` を `false` にする。

GUI より先に CLI が `config.toml` を作ったときは、`default()` の値が書かれるので、デッキは開く。
ブラウザの試用版（`new_wasm`）も `default()` を使うので、開いたままになる。

### 8. 文書とテストを直す

`docs/specifications.md` の次の 4 か所を実装と同じ変更で直し、本 ADR へのリンクを添える。

- `ui_layout` の項目の一覧に `show_bottom_deck` と、その既定を足す。
- 下部のデッキの段落に、開閉、再生を止めないこと、足したら開くことを書く。
- `center-toolbar` の段落のボタンの並びを直し、`deck-playing-status` を書く。
- 密度の上限の `CenterToolbar <= 4` を `<= 5` にする。

README と `docs/budgets.md` には、ツールバーのボタンや密度の上限の記述が無いので、変えない。

### 9. 採択するときにほかの ADR のステータス行を変える

本 ADR は、次の ADR の一部を変える。
`by` はどれも `["docs/adr/0232-toggle-bottom-deck-from-center-toolbar.md"]` とする。

| ADR | `part` | `kind` |
| --- | --- | --- |
| [root ADR 0060](0060-draggable-main-pane-height-splitters.md) | 実装すること / 3.、A2（deck-height-divider とデッキを常に置く部分） | `replace` |
| [root ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md) | 実装すること / 3-1.、I2、A2（デッキを常に表示する部分） | `replace` |
| [root ADR 0094](0094-persist-and-restore-ui-state.md) | 実装すること / 1.（UiLayoutConfig への show_bottom_deck の追加） | `supplement` |
| [root ADR 0102](0102-center-pane-toggle-buttons-and-split-right.md) | 実装すること / 1.、I1、A1（ボタンを 4 つとする並び） | `replace` |
| [root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) | 実装すること / 3.、I1（CenterToolbar の上限 4 件） | `replace` |

状態は、採択のときに `accepted` なら `superseded`、`accepted-pending` なら `superseded-pending` とする。
すでに変更の配列があるときは、今の要素と `depends` を残して末尾に足す。
今の状態から変えるときの、0060、0076、0094、0102 の値は次のとおりである。
0076 は [root ADR 0223](0223-bgm-and-se-assets-play-through-deck-inputs.md) の採択でも変わるので、先に入った要素を残す。

- 0060: `superseded-pending [{"part":"実装すること / 3.、A2（deck-height-divider とデッキを常に置く部分）","by":["docs/adr/0232-toggle-bottom-deck-from-center-toolbar.md"],"kind":"replace"}]`
- 0076: `superseded [{"part":"実装すること / 3-1.、I2、A2（デッキを常に表示する部分）","by":["docs/adr/0232-toggle-bottom-deck-from-center-toolbar.md"],"kind":"replace"}]`
- 0094: `superseded [{"part":"実装すること / 1.（UiLayoutConfig への show_bottom_deck の追加）","by":["docs/adr/0232-toggle-bottom-deck-from-center-toolbar.md"],"kind":"supplement"}]`
- 0102: `superseded [{"part":"実装すること / 1.、I1、A1（ボタンを 4 つとする並び）","by":["docs/adr/0232-toggle-bottom-deck-from-center-toolbar.md"],"kind":"replace"}]`

0201 は `superseded-pending` のまま、`changes` の末尾に次の要素を足す。

- 0201: `{"part":"実装すること / 3.、I1（CenterToolbar の上限 4 件）","by":["docs/adr/0232-toggle-bottom-deck-from-center-toolbar.md"],"kind":"replace"}`

## 指示者が決める点

1. ボタンは一つか、三つか。推す案は一つである。三つにすると、たとえば SE だけを広く使えるが、1 枚を閉じても高さは戻らず、ボタンは 7 件になる。
2. 初めて使う人には、閉じて見せるか、開いて見せるか。推す案は閉じて見せる。開いて見せるなら、`for_first_run()` は要らない。どちらでも、今の利用者の画面は開いたままである。
3. ラベルは `BGM / SE` か、`Decks` か。推す案は `BGM / SE` である。狭い画面のタブと同じ語で、中身が分かる。`Decks` は短いが、初めて見る人には何のデッキか分からない。

## 実装しないこと

- カードごとの開閉、並べ替え、別のウィンドウへの切り離しはしない。
- 開閉のためのキーボードショートカットは足さない。
- CLI や Stream Deck から始めた BGM とフォーリーの再生を、GUI に反映する仕組みは足さない。`deck-playing-status` は、カードの `PLAYING` と同じ限界を持つ。
- ほかの 4 つのボタンに `aria_toggled` を足すことは、本 ADR では扱わない。
- 音声の処理と IPC のメッセージの種類は変えない。

## 型とデータ構造

```rust
// crates/voxid/src/config.rs
pub struct UiLayoutConfig {
    // 今ある項目は変えない。
    #[serde(deserialize_with = "deserialize_bool_true_on_err")]
    pub show_bottom_deck: bool, // default() は true
}

impl VoxidConfig {
    /// `config.toml` が無いときの設定。`ui_layout.show_bottom_deck` だけが `default()` と違う。
    #[must_use]
    pub fn for_first_run() -> Self { /* ... */ }
}
```

```rust
// crates/voxid-gui/src/app/views/bgm_se.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DeckPlayingSummary {
    pub bgm: bool,
    pub foley: bool,
    pub se: bool,
}

impl DeckPlayingSummary {
    /// 鳴っているものが無ければ `None`、あれば `Playing: BGM, SE` の形の文字列。
    #[must_use]
    pub fn label(self) -> Option<String> { /* ... */ }
}

impl VoxidApp {
    /// 開閉を変え、閉じるときは検索の入力とメニューを片付ける。変わったときだけ `true` を返す。
    /// 保存は、呼び出し側が `persist_ui_layout()` で行う。
    pub(crate) fn set_bottom_deck_visible(&mut self, visible: bool) -> bool { /* ... */ }
}
```

`config.toml` では、`[ui_layout]` に `show_bottom_deck = true` か `false` と書かれる。

## 不変条件

- `I1`: 3 ペインの配置で、`bottom-bgm-se-deck` と `deck-height-divider` は、`show_bottom_deck` が真のときだけ、両方とも描かれる。
- `I2`: デッキを閉じると、上の行の高さは、描かれていたデッキとハンドルの高さの和だけ増える。`deck_height_px` は変わらず、開き直すと元の高さに戻る。
- `I3`: 開閉は、`ui_layout.show_bottom_deck` のほかの設定と、`bgm_playing`、`file_loop_playing`、SE のキューの状態を変えない。
- `I4`: `show_bottom_deck` が欠けるか真偽値でない `config.toml` は、`true` として読まれる。`config.toml` が無いときに daemon が返す設定では `false` である。
- `I5`: `deck-playing-status` は、3 ペインの配置で、デッキが閉じ、`DeckPlayingSummary::label` が `Some` のときだけ描かれる。文字は、鳴っているものの名前だけを `BGM`、`Foley`、`SE` の順に含む。
- `I6`: `show_bottom_deck` が真から偽に変わった直後、`se_search_focused` は偽で、開いているコンテキストメニューは無い。
- `I7`: 「実装すること」の 5 に挙げた追加が成功すると `show_bottom_deck` は真になり、失敗すると変わらない。
- `I8`: 1 ペインの配置では、`show_bottom_deck` に依らず `BGM / SE` のタブでデッキを表示でき、`toggle-bottom-deck` は描かれない。
- `I9`: `center-toolbar` のボタンは 5 件以下で、`Waveform`、`Node Editor`、`EQ`、`BGM / SE`、`Split` の順に並ぶ。
- `I10`: 読み上げの木で、`toggle-bottom-deck` の押された状態は `show_bottom_deck` と一致する。

境界の入力と期待は次のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `[ui_layout]` が無い、項目だけが無い、値が `"no"` | どれも開く | I4 |
| `show_bottom_deck = false` | 閉じて始まる | I1, I4, I10 |
| `config.toml` が無い | 閉じて始まる | I4 |
| `deck_height_px` が 96、148、320 で閉じて開く | 高さは順に 96、148、320 に戻る（高さが足りる画面） | I2 |
| 何も鳴っていないときに閉じる | `deck-playing-status` は出ない | I5 |
| BGM だけ、3 つすべてが鳴っているときに閉じる | `Playing: BGM`、`Playing: BGM, Foley, SE` | I3, I5 |
| SE の `active` が 0 で `queued` が 1 | `SE` を含む | I5 |
| 検索欄が入力を受けている間に閉じ、SE のショートカットを押す | 検索の文字は増えず、SE が鳴る | I3, I6 |
| 閉じているときに `+ SE` を押す（有効な音声、壊れた音声） | 有効なら開き、壊れていれば閉じたまま | I7 |
| 幅が 639 px、640 px で、閉じている | 639 px ではタブで表示でき、640 px では表示しない | I1, I8 |
| 幅が 640 px 以上 | ボタンは 5 件 | I9 |

## 受けいれ条件

- `A1`（自動）: `cargo test -p voxid -p voxid-gui` が、下のテスト設計のテストを含めて通る。
- `A2`（画面）: BGM を再生したままデッキを閉じると、音が途切れず、`Playing: BGM` が読める。開くと、カードは `PLAYING` のままである。
- `A3`（画面）: 閉じると波形とノードエディタが下へ広がり、開くと元の高さに戻る。GUI を開き直しても、開閉の状態が残る。
- `A4`（画面）: 幅が 640、920、1360 px、文字サイズの倍率が 1.0 と 2.0 のとき、ボタンと `deck-playing-status` が欠けず、重ならない。
- `A5`（画面）: `Tab` と `Space` だけで開閉でき、フォーカスがボタンに残る。VoiceOver が、名前 `BGM / SE` と開閉の状態を読む。
- `A6`（画面）: `config.toml` の無い状態で起動するとデッキは閉じており、今ある `config.toml` で起動すると開いている。

## テスト設計

設定のテストは `crates/voxid/tests/adr0232_bottom_deck_visibility_config.rs` に置く。

- `adr0232_i4_a1_missing_or_invalid_key_opens_deck`: 境界の表の 3 つの入力と、`false` の往復を確かめる。
- `adr0232_i4_a1_first_run_config_differs_only_in_deck_visibility`: `for_first_run()` の `show_bottom_deck` を `true` に戻すと `default()` と等しいことを確かめる。

画面のテストは `crates/voxid-gui/tests/adr0232_toggle_bottom_deck.rs` に置く。

- `adr0232_i1_i2_a1_toggle_hides_deck_and_returns_height`: ボタンを押し、`debug_bounds` でデッキ、ハンドル、中央ペインの高さを、3 つの `deck_height_px` で確かめる。
- `adr0232_i3_a1_toggle_keeps_playback_and_other_config`: 開閉の前後で、再生の状態と、`show_bottom_deck` を除く設定が等しいことを確かめる。
- `adr0232_i5_a1_playing_status_lists_sounding_decks`: 8 通りの組み合わせで `label` を確かめ、開いているときに表示が出ないことを描画で確かめる。
- `adr0232_i6_a1_closing_releases_search_focus_and_menus`: ボタンと、設定の読み直しの両方で閉じて確かめる。
- `adr0232_i7_a1_successful_add_reveals_deck`: 有効な音声と壊れた音声で、BGM、フォーリー、SE の追加を確かめる。
- `adr0232_i4_a1_missing_config_file_starts_closed`: `config.toml` の無いディレクトリでテスト用の daemon を起動し、デッキが描かれないことを確かめる。
- `adr0232_i1_i8_a1_single_pane_tab_ignores_visibility`: 幅 639 px と 640 px で確かめる。
- `adr0232_i9_a1_toolbar_order_and_budget`: 5 つのボタンの左端の順と、上限が 5 であることを確かめる。
- `adr0232_i10_a1_toggle_state_is_exposed_to_accessibility`: `debug_a11y_tree_json()` で、開閉の両方の状態を確かめる。

今あるテストは次のとおり直す。

- `adr0201_ia_density_budgets.rs` の `CENTER_TOOLBAR_CANDIDATES` に `toggle-bottom-deck` を足す。
- `adr0204`、`adr0211`、`adr0212` のテストにある `CenterToolbar` の上限を 5 にする。

## トレードオフ

`CenterToolbar` の上限を上げるので、ボタンが増えるのを防ぐ力は一段弱くなる。
代わりに、使わない人の画面からデッキの操作がすべて消えるので、画面全体の操作の数は減る。

SE だけを使う人は、BGM と Foley のカードも見ることになる。
カードごとの開閉が要ると分かったら、後の ADR でデッキの中に足せる。

閉じている間に短い SE を鳴らすと、`deck-playing-status` が短い間だけ出る。
ツールバーが折り返す幅では、このとき中央ペインの中身が 1 行分だけ上下に動くことがある。
SE を表示から外せば動かないが、閉じたままで何が鳴っているのかが分からなくなるので、表示する。

閉じているとき、アセットをドラッグし始めてから落とす先が無いと気づくことがある。
ドラッグの間だけデッキを出す案は、サイドバーやノードエディタへ落とすときにも画面が動くので採らない。

## 参考文献

- [root ADR 0060](0060-draggable-main-pane-height-splitters.md)
- [root ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md)
- [root ADR 0094](0094-persist-and-restore-ui-state.md)
- [root ADR 0102](0102-center-pane-toggle-buttons-and-split-right.md)
- [root ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)（1 ペインの配置と `BGM / SE` のタブ）
- [root ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md)（キーボード、読み上げ、ドラッグの代わりの操作）
- [root ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md)
- [root ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md)（デッキへのドロップ）
- [root ADR 0223](0223-bgm-and-se-assets-play-through-deck-inputs.md)
- W3C, *Web Content Accessibility Guidelines (WCAG) 2.2*（達成基準 1.4.1、2.1.1、4.1.2、4.1.3）, https://www.w3.org/TR/WCAG22/
