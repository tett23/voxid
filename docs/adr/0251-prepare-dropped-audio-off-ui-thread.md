# ADR 0251: デッキへの曲の追加で、ファイルの確かめを UI スレッドから外す

Status: superseded-pending {"changes":[{"part":"実装すること / 4. のうち、確定の送信と保存を UI スレッドで待つ決定","by":["docs/adr/0263-send-audio-file-changes-off-ui-thread.md"],"kind":"replace","note":"デッキの変更は、返事を UI スレッドの外で待つ。I1 から I8 は変えない。"},{"part":"受けいれ条件 / A2","by":["docs/adr/0263-send-audio-file-changes-off-ui-thread.md"],"kind":"replace","note":"計測の対象だった UI スレッドの待ちが無くなる。"}],"depends":["docs/adr/0209-asset-drag-drop-to-bgm-and-se-decks.md","docs/adr/0210-incremental-file-source-load-and-nonblocking-se-pad-add.md","docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md","docs/adr/0226-gui-always-attaches-to-daemon.md","docs/adr/0243-poll-daemon-off-ui-thread.md","docs/adr/0252-swap-track-lists-without-reopening-audio-devices.md"]}

## 文脈

アセットを BGM デッキのパネルへドロップすると、画面が一瞬固まる。
指示者が、2.1 MB と 4.0 MB の MP3 で見つけた。

ドロップの処理は、次の三つを UI スレッドで順に待つ。

1. GUI が、ファイルが正しいかを確かめるために全体を展開する。
2. デーモンが、音声機器を止めて開き直す。
3. デーモンが、開き直しの途中で同じファイルをもう一度展開する。

2 は [root ADR 0252](0252-swap-track-lists-without-reopening-audio-devices.md) で無くす。
実測からの推定では 2 が最も長いので、0252 を先に実装する。
本 ADR は、1 を UI スレッドから外す。
SE パッドの追加は、[ADR 0210](0210-incremental-file-source-load-and-nonblocking-se-pad-add.md) ですでに同じ形になっている。

本 ADR では、次の語を使う。

- 展開: 音声ファイルの全体を読み、48 kHz ステレオのサンプルに変換すること（`decode_stereo_48khz`）。
- 確かめ: 設定に曲を足す前に、GUI がファイルを展開できるか試すこと。
- 確定: 確かめを終えた曲を、設定に足し、保存し、デーモンに送ること。
- デッキへの追加: BGM デッキ、フォーリーループ、SE パッドのどれかに、アセットを一つ足すこと。

## 決めてほしいこと

1. デーモンの展開（上の 3）を待つ時間も、本 ADR で無くすか。
   - A（推す案）: 無くさない。BGM とフォーリーを SE パッドの仕組みに載せるだけにする。0252 と本 ADR を実装した後、負荷の低い状態で確定の時間を測り、100 ms を超えたら B を次の ADR で起案する。
   - B: 無くす。確定の前にデーモンが裏で展開する IPC の要求を足す。固まりはほぼ保存の時間だけになるが、デーモンに一時の状態と期限が増え、古いデーモンには曲を足せなくなる。
2. 確かめの間に別の曲を選んだとき、足した曲へ選択を移すか。
   - A（推す案）: 移す。「最後に足した曲が選ばれる」という今の結果と同じで、規則が一つで済む。
   - B: 移さない。`Play` を押す直前に選択が変わることを防げるが、選択を変えたかを覚える状態が増える。

以下は、二つとも A を採ったときの内容である。

## 調査した事項

コードはコミット `d33a9be` で読んだ。
以下の `gui/` は `crates/voxid-gui/src/`、`engine/` は `crates/voxid/src/engine/`、`host/` は `crates/voxid/src/host/` を指す。

### 1. 追加の経路

デッキへの追加の経路は次のとおりで、BGM とフォーリーだけが UI スレッドで展開する。
ファイルを選ぶ画面からデッキへ直接足す経路は無い。

| 操作 | 呼ぶ関数 | GUI の展開 |
| --- | --- | --- |
| `bgm-deck-card` へのドロップ（`gui/app/views/bgm_se.rs:1116-1124`） | `add_asset_to_bgm_deck` | UI スレッド |
| `foley-loops-card` へのドロップ（同 `:1304-1312`） | `add_asset_to_foley_loops` | UI スレッド |
| アセット行の `+`（`gui/app/views/assets_sidebar.rs:625`） | `add_asset_to_default_deck` | `Bgm` と `Recorded` は UI スレッド、`Sfx` は裏 |
| アセット行の `+ SE`（同 `:598`）、SE の領域へのドロップ（`gui/app/views/bgm_se.rs:1476`、`:1592`） | `start_add_asset_as_se_button` など | 裏 |

### 2. GUI の処理

BGM とフォーリーの追加は、`GuiEngineBridge::add_track_from_asset`（`gui/bridge/assets.rs:325-342`）が一続きで行う。
先頭の 331 行目で展開し、`apply_structural_config` で確定する。
デーモンにつないだ GUI は `self.runtime` を持たないので、展開した結果は、確かめにだけ使われて捨てられる（同 `:334-338`）。

確定は、保存、`CommitConfig` の送信、`IoDiagnostics` の問い合わせを UI スレッドで順に行い、それぞれの応答を待つ（`gui/bridge/mod.rs:888-986`、`gui/bridge/config_store.rs:374-384`）。

SE パッドは、`DeckState` が一つずつスレッドで展開し、`poll_se_add` が結果を受け取って確定する（`gui/features/deck_state.rs:341-385`、`gui/app/driver_assets.rs:1331-1379`）。
`poll_se_add` は、ウィンドウが見えない間は呼ばれない（`gui/app/mod.rs:1702-1709`）。

### 3. デーモンの処理

デーモンの展開は、IPC を処理する主ループのスレッドで走る。
`CommitConfig` の処理（`host/dispatch.rs:137-156`）が `commit_config_on_runtime` を呼び、その中の `load_file_sources` が、新しい曲を展開してから戻る（`engine/runtime.rs:744-779`）。
今ある曲はキャッシュを使うので、展開されるのは新しい曲だけである。
展開の間、デーモンはほかの要求にも応答しない。

### 4. 時間の見積もり

[root ADR 0252](0252-swap-track-lists-without-reopening-audio-devices.md) の実測では、機器が止まっていた時間は 911 ms と 1,192 ms だった。
BGM の追加による開き直しだとみるのは推定で、Mac の負荷は高かった。
このうち、デーモンの展開が入りうる区間は 278 ms と 263 ms である。
この区間には設定の反映と音声グラフの作り直しも入るので、展開の時間はこれより短い。

GUI の UI スレッドが止まっていた時間は、未計測である。
GUI の展開は、同じファイルを同じ関数で処理するので、デーモンの展開と同じくらいかかると推測する。
すると、待ちの見積もりは次のようになる。

| 状態 | 開き直し | GUI の展開 | デーモンの展開など |
| --- | --- | --- | --- |
| 今 | 約 630〜930 ms | 最長で約 280 ms | 最長で約 280 ms |
| 0252 の後 | 無い | 同上 | 同上 |
| 0252 と本 ADR の後 | 無い | 無い | 同上 |

どの行にも、設定の保存の時間が加わる。
[root ADR 0247](0247-lock-config-read-modify-write.md) の計測では、読み込みから書き込みまでの中央値は約 9 ms、99 パーセンタイルは 117 ms だった。

`docs/budgets.md` に、UI スレッドの時間の予算は無い。
近い値は、[ADR 0243](0243-poll-daemon-off-ui-thread.md) `A1` の 100 ms である。

## 案の比較

| 点 | A: SE パッドの仕組みに載せる | B: デーモンが先に展開する |
| --- | --- | --- |
| 残る待ち | デーモンの展開と保存 | 保存 |
| 展開の回数 | 二回（一回目は裏） | 一回（裏） |
| 足すもの | SE の列を三つのデッキに広げる | A に加えて、IPC の要求、デーモンの展開のスレッド、使われない曲を捨てる期限 |
| 古いデーモン | そのまま使える | 再起動するまで曲を足せない |
| 長いファイル | 長さに比例して固まる | 固まらない |

A を推すのは、0252 の後なら、小さい変更で待ちの大半が消える見込みだからである。
開き直しが残るうちは、A だけでは足りなかった。

ただし、A で十分だと確かめたわけではない。
残る待ちの見積もりの上限は約 280 ms で、100 ms を超えている。
この値は負荷の高い Mac のもので、展開のほかの処理も含む。
そこで、実装した後に負荷の低い状態で測り、B が要るかを決める。
A の変更は B でもそのまま使うので、先に A を入れても無駄にならない。

## 実装すること

### 1. 追加の経路を一つにする

BGM、フォーリー、SE パッドの追加は、すべて `VoxidApp::start_add_asset(entry, target)` を通す。
`DeckState` にある SE パッドの列を、デッキへの追加の列に広げる。
列は、一つずつスレッドで確かめる。

確かめのスレッドは、展開した結果を捨て、成否だけを返す。
GUI は展開した曲を使わないためである。

UI スレッドは `poll_deck_add` で成否を受け取り、確定する。
確定では、その時点の設定に曲を足し、`sync_desired_from_bridge` を呼び、取り消しの記録を一つ積む。
足した後の表示は今と同じである。
BGM は足した曲を選び、SE パッドは SE の欄を開き、どのデッキも再生を始めない。

`add_track_from_asset` と SE パッドの同じ役の関数からは展開を消し、設定に足して確定するだけにする。
同期で足す `add_asset_to_bgm_deck`、`add_asset_to_foley_loops`、`add_asset_as_se_button` などは消し、テストは完了を待つ補助関数を使う形に直す。
`wasm32` はファイルを読めないので、確かめずにその場で確定する。

### 2. 確かめの間の表示

確かめの間は、既存の `LoadingTracker` に `Adding audio...` を出す。
500 ms 以内に終われば何も表示しない（[ADR 0018](0018-non-blocking-ui-and-loading-threshold.md)）。
パネルに仮の行は出さない。
確かめの間も、ほかの操作はすべて使える。

### 3. 完了までに起きること

確定は常にその時点の設定から作るので、確かめの間の変更を消さない。

| 起きたこと | 扱い |
| --- | --- |
| 設定が変わった、ほかの曲が消された | 変わった後の設定に足す。消した曲は戻らない |
| 構成プロファイルが切り替わった | 切り替わった後の設定に足す |
| 同じファイルを同じデッキへ続けてドロップした | 確かめが終わるまでの二つ目以降は無視する。終わった後のドロップは、もう一曲足す |
| 違うファイル、または違うデッキへ続けてドロップした | 落とした順に一つずつ足す |
| 確かめに失敗した | 設定、選択、取り消しの記録を変えず、`last_error` に理由を出す。列の次へ進む |
| 確定の保存か送信に失敗した | 今と同じく、`last_error` に理由を出し、列の次へ進む |
| ドロップか確定の時点で `NOT RESPONDING` だった | [ADR 0243](0243-poll-daemon-off-ui-thread.md) のとおりに断り、理由を出す |
| つまみやフェーダーをドラッグしている | 離すまで確定を待つ |
| ウィンドウを隠した | 隠れている間も確定する |
| GUI を終了した | 足さない |

ドラッグの間に待つのは、取り消しの記録を保つためである。
ドラッグの記録は始めた時点の設定なので（`gui/app/channels.rs:1096-1104`）、途中で曲を足すと、ドラッグの取り消しが曲も消してしまう。

確かめの途中の取り消しは設けない。
確かめの間の `Cmd+Z` は、これまでどおり直前の操作を取り消す。
足した後の `Cmd+Z` は、足した一曲だけを取り消す。

### 4. UI スレッドに残る処理

確定の保存と送信は、UI スレッドに残す。
別のスレッドへ移すと、確定の間に行った操作と順序が入れ替わりうる。
設定のロックを待つ上限も、[ADR 0247](0247-lock-config-read-modify-write.md) の 250 ms のままとする。

### 5. 順序、文書、ほかの ADR

[root ADR 0252](0252-swap-track-lists-without-reopening-audio-devices.md) をマージしてから実装する。

`docs/specifications.md` は、アセット行からの追加の段落（471 行目）とデッキの段落（476 行目）を直す。

採択するときに、[ADR 0210](0210-incremental-file-source-load-and-nonblocking-se-pad-add.md) の `Status` に、実装すること / 3 と `I5` のうち、関数の名前、表示の文、展開した曲を GUI の中で渡す部分、同期の関数を残す部分の `replace` を足す。

## 実装しないこと

- デーモンの展開を、確定の応答から外すこと。決めてほしいことの 1 による。
- 音声機器を開き直さないこと。[root ADR 0252](0252-swap-track-lists-without-reopening-audio-devices.md) で扱う。
- 展開を速くすること。
- 確かめの途中の取り消しと、進み具合の表示。
- フォーリー波形エディターが UI スレッドで行う展開。

## 型とデータ構造

```rust
// crates/voxid-gui/src/features/deck_state.rs
/// `PendingSeAddRequest` を置き換える。
pub struct PendingDeckAdd {
    pub asset: AudioAssetEntry,
    pub target: DeckAddTarget,
}
pub enum DeckAddTarget {
    Bgm,
    Foley,
    SePad { preferred_queue_id: Option<String> },
}
/// `SeAddDecodeOutcome` を置き換える。
pub struct DeckAddOutcome {
    pub request: PendingDeckAdd,
    pub result: Result<(), String>,
}
/// ファイルを展開できるかを確かめる。テストでは遅い関数に差し替える。
type CheckAudioFile = Arc<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;
```

## 不変条件

- `I1`: どのデッキへの追加も、確かめの終わりを待たずに戻り、戻った時点で設定を変えていない。
- `I2`: UI スレッドは、デッキへの追加のためにファイルを展開しない。
- `I3`: 確定の後の設定は、画面の配置（`ui_layout`）を除いて、確定の直前の設定に、曲またはパッドを一つと、それを鳴らす入力が無いときだけその入力とキューを足したものに等しい。
- `I4`: 確定は取り消しの記録をちょうど一つ積み、取り消すと、画面の配置を除いて確定の直前の設定に戻る。
- `I5`: 確かめに失敗した追加と、`NOT RESPONDING` の間の追加は、設定、BGM の選択、取り消しの記録を変えず、`last_error` を設定する。
- `I6`: 確かめの途中か列にある追加と、パスと対象が同じ追加は無視する。ほかの追加は、頼んだ順に確定する。
- `I7`: ドラッグの間は確定せず、離した後のティックで確定する。
- `I8`: ウィンドウが見えない間も、確かめを終えた追加は確定する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空の BGM デッキへ一曲をドロップし、確かめが終わらない | すぐに戻り、曲は増えない | I1, I2 |
| 確かめの間に音量を変え、別の曲を消す | 両方の変更が残り、曲が一つ増える | I3, I4 |
| 0 フレーム、壊れた、または無いファイル | 何も変わらず、理由が出る | I5 |
| `NOT RESPONDING` の間にドロップする | 確かめを始めず、すぐに理由が出る | I1, I5 |
| 同じ曲を BGM へ二度、続けてフォーリーへ一度ドロップする | BGM に一曲、フォーリーに一曲 | I6 |
| 失敗するファイルの後に正しいファイルをドロップする | 正しいファイルだけが足される | I5, I6 |
| フェーダーのドラッグ中に確かめが終わる | 離した後に足され、一度目の取り消しは曲だけを消す | I4, I7 |
| 確かめの間にウィンドウを隠す | 隠れたまま曲が増える | I8 |

## 受けいれ条件

- `A1`: 確かめが終わらない状態で、`bgm-deck-card` へのドロップの処理と、その後の `tick_ui_outcome()` が、それぞれ 100 ms 以内に戻る。CI で確かめる。
- `A2`: macOS の隔離した環境で、約 2 MB と約 4 MB の MP3 を BGM デッキへ三回ずつドロップし、確定のティックの時間を、保存、`CommitConfig`、`IoDiagnostics` に分けて測る。負荷平均と一緒に `docs/benchmarks/` に記録する。負荷の低い状態での中央値が 100 ms を超えたら、決めてほしいことの 1 の B を起案する。

`docs/budgets.md` には足さない。
UI スレッドの時間は計測するマシンの混み具合で変わり、CI で安定して測れないためである。

## テスト設計

最初に、次の失敗するテストを書く。

- `adr0251_i1_i2_a1_bgm_drop_returns_before_the_check`（`crates/voxid-gui/src/app/tests.rs`）: 合図があるまで戻らない確かめの関数を差し込み、`bgm-deck-card` へドロップする。曲が増えていないことと時間を確かめ、合図の後に曲が一つ増えることを確かめる。今のコードは差し込んだ関数を使わず、ドロップの中で曲を足すので失敗する。

続けて、次を `crates/voxid-gui/tests/adr0251_deck_add.rs` に書く。
デーモンは `startup_for_test` のものか、模擬のものを使う。

- `adr0251_i3_i4_edits_during_the_check_are_kept`
- `adr0251_i5_failed_check_changes_nothing`: 0 フレーム、壊れた、無いファイルと、`NOT RESPONDING` の間を確かめる。
- `adr0251_i6_same_request_is_ignored_and_others_keep_order`
- `adr0251_i4_i7_drag_delays_the_addition`
- `adr0251_i8_hidden_window_finishes_the_addition`

`A2` は手で確かめる。
同期の追加を前提にする今のテスト（`adr0015`、`adr0019`、`adr0070`、`adr0076`、`adr0208`、`adr0209`、`adr0210`、`adr0211`、`adr0213` など）は、完了を待つ形に直し、確かめる内容は変えない。
同じ曲を続けて足す `adr0211` のテストは、一つ目の完了を待ってから二つ目を足す。

## トレードオフ

固まりが完全に消えるとは約束できない。
デーモンの展開と設定の保存を待つ時間が残る。
展開の時間はファイルの長さに比例するので、長い曲では目立つ。
デーモンの応答が 5 秒を超えると、設定を保存した後に送信が時間切れになり、失敗と表示されると考える（推測。再現していない）。
これは今もあり、直すには B が要る。

GUI の展開を、先頭だけを読む軽い検査に替える案は採らない。
途中で壊れたファイルを見逃すためである。
裏で行うので、全体を展開しても画面は止まらない。

構成プロファイルを確かめの間に切り替えると、切り替えた先に曲が入る。
確かめは短く、取り消しで戻せるので、追加を元のプロファイルに結び付ける状態は持たない。

## 参考文献

なし
