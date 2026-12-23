# ADR 0246: オーバーレイ、メニュー、ノードの選択などの状態を一か所で持つ

Status: accepted-pending {"depends":["docs/adr/0093-node-editor-empty-click-deselect.md","docs/adr/0114-node-editor-selection-exclusivity-and-group-drop.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md","docs/adr/0202-cross-platform-installer-and-uninstaller.md","docs/adr/0240-split-voxid-app-state-by-responsibility.md"]}

## 文脈

`VoxidApp` は、同じ値を二か所に持つ状態をいくつか残している。
2026-12-21 のモジュール責務監査（`docs/research/2026-12-21-module-responsibility-audit.md`）は、これを指摘 `F08` とした。
片方だけを変えるコードがあると、二つの値が食い違い、画面の表示と操作の結果がずれる。

[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) は、オーバーレイの正を `OverlayState` にすると決めた。
今のコードは逆に、`show_settings_panel` などの個別の欄を正として描画している。
[root ADR 0240](0240-split-voxid-app-state-by-responsibility.md) は、この二重の解消を後の ADR に回した（「指示者が決める点」の 2）。
本 ADR がその後の ADR であり、オーバーレイのほかに見つかった二重の状態も扱う。

本 ADR では、次の語を使う。

- 正: 値を書き、読む、ただ一つの場所。
- 写し: 正と同じ値を持つ、もう一つの場所。
- オーバーレイ: `OverlayState` が表すモーダルとパネル。
- 確認モーダル: 終了、デーモンの再起動、GUI の再起動の確認。ほかのオーバーレイより優先する。
- 選択ノード: ノードエディタで、グループ化の対象になるノードの集合。
- 編集対象: ノードエディタのパネルに出し、`Delete` キーで消すノードかエッジ。

## 調査した事項

コードは `71c6ec5`（[root ADR 0240](0240-split-voxid-app-state-by-responsibility.md) の段階 7 の先端）で読んだ。
パスは `crates/voxid-gui/src/` からの相対で書く。
動作は、一時的な gpui のテストを書いて確かめた。
テストは結果を採った後に消した。

### 1. 二重の状態の一覧

二重の状態は 15 組ある。
「片方だけ」の列は、二つの値の一方だけを変えるコードがあるかを示す。

| # | 状態 | 描画が読む側 | もう一方 | 片方だけ |
| ---: | --- | --- | --- | --- |
| 1 | 設定パネルの開閉とタブ | `show_settings_panel`、`FormDrafts` のタブ | `ui.overlay` の `Settings { tab }` | ある |
| 2 | チェーンの書き出し | `chain_export` | `ui.overlay` の `ChainExport` | ある |
| 3 | チェーンの取り込みと確認 | `chain_import` | `ui.overlay` の `ChainImport`、`ChainPreview` | ある |
| 4 | メニュー 9 種 | `node_context_menu` などの 9 つの欄 | `ui.context_menu` | ある |
| 5 | ノードエディタの選択 | `state.graph_selection` と `NodeEditorState` の選択ノードの両方 | 同左 | ある |
| 6 | 設定プロファイルの管理 | `config_profile_manage_open` | `ui.overlay` | ある |
| 7 | Foley エディタ | `foley_editor` | `ui.overlay` | 見つからない |
| 8 | 劣化状態の診断 | `degraded_diagnosis_modal` | `ui.overlay` | 見つからない |
| 9 | グループの衝突の解決 | `group_sync_conflict_modal` | `ui.overlay` | 見つからない |
| 10 | 初回の案内 | `onboarding_wizard` | `ui.overlay` | 見つからない |
| 11 | 同意 | `state.consent_prompt` | `ui.overlay` の `Consent` | 見つからない |
| 12 | 確認モーダル 3 種とデバイスの選択 | `quit_confirmation` など 3 つの欄と `active_picker` | `ui.overlay`、`ui.active_picker` | ある |
| 13 | マスターバイパス | `state.master_bypass` | `session_audio.master_bypass` | 見つからない |
| 14 | 設定の全体 | `desired_config` | `bridge` の `config` | 本 ADR では判断しない |
| 15 | BGM の切り替え方とフェードの長さ | `DeckState` の欄 | `desired_config.bgm_deck` | ある |

オーバーレイとメニューの表示は、`active_overlay_kind`（`app/overlay_state.rs:9`）と `active_context_menu`（同 101）が個別の欄から決める。
`ui.overlay` の種類は、開けるかどうかの判定（`app/state.rs:365`、同 400）と、閉じるときの判定に使われる。
`ui.overlay` が持つ中身を読む製品のコードは見つからなかった。

### 2. 再現した不具合

次の四つは、利用者に見える不具合としてテストで再現した。

**終了に失敗した後、設定などが開かなくなる（12）。**
`execute_quit` は、録音の停止に失敗すると `quit_confirmation` だけを消す（`app/tray_controller.rs:243`）。
`ui.overlay` は `QuitConfirmation` のまま残り、`WorkspaceUiState::open_overlay` がほかのオーバーレイを断り続ける。
録音中でないエンジンに対して「録音を止めて終了」を選ぶと、次の結果になった。
確認を出すための「録音中」という判定だけは、テストから与えた。
`shown` は表示中のオーバーレイ、`ui` は `ui.overlay` の種類である。

```text
resolve=Ignored err=Some("IPC error: invalid engine configuration: no active recording") shown=None ui=QuitConfirmation
settings shown=None ui=QuitConfirmation
escape=None
settings again shown=None
```

GUI で確認を開いている間に、別のクライアントが録音を止めると同じ状態になると推測する。
この経路そのものは試していない。

**1 回目の `Escape` が効かない（4）。**
ノードエディタのコードの多くは、`node_context_menu` などの欄だけを消してメニューを閉じる（例: `app/views/node_editor/render.rs:1448`）。
`ui.context_menu` が残るので、`close_all_context_menus` は「メニューを閉じた」と答え、`Escape` の処理がそこで終わる。
SE の検索に入力中にノードを右クリックし、別のノードを左クリックしてメニューを閉じると、次の結果になった。
三つの値は、検索の入力中か、メニューが見えるか、`ui.context_menu` があるかを表す。

```text
right click (true, true, true)
left click on a card (true, false, true)
escape 1 (true, false, false)
escape 2 (false, false, false)
```

**ノードの選択と編集対象がずれる（5）。**
`state.graph_selection` だけを変えるコードが、`app/views/node_editor/` に 11 か所ある。
再現した結果は次のとおりである。

| 操作 | 結果 |
| --- | --- |
| `n-gain` を選び、ノードを追加する | 編集対象は新しい `node-gain-1`、選択ノードは `n-gain` のまま。ツールバーの `Group (1)` は `n-gain` をグループに入れる |
| `n-gain` を選び、パネルの閉じるボタンを押す | 編集対象は無くなり、選択ノードは `n-gain` のまま。`Delete` キーを押してもノードは消えない |
| `n-gain` を選び、`Delete` キーで消す | 選択ノードに消えた `n-gain` が残り、`Group (1)` も残る。押すと ``graph node `n-gain` not found`` になる |

ノードのカードは、編集対象か選択ノードのどちらかであれば強調される（`app/views/node_editor/render.rs:1041`）。
そのため、1 行目の操作の後は二つのノードが強調されると読める。
強調の色は、テストでは確かめていない。

**外で変えた BGM の設定が、デッキに反映されない（15）。**
`DeckState::follow_config`（`features/deck_state.rs:141`）は、切り替え方とフェードの長さを取り込まない。
外の `config.toml` で `Instant` と 7.5 秒に変えて取り込むと、次の結果になった。

```text
Applied { ui_layout_changed: false } config=(Instant,7.5) deck=(Fade,2)
```

デッキの表示と再生は `DeckState` の値を使う（`app/views/bgm_se.rs:332`、同 893）。
`bridge.bgm_play` は渡された値を設定に書く（`bridge/assets.rs:514`）。
したがって、次に再生すると外の変更が古い値で上書きされると読める。
この上書きは試していない。

### 3. 食い違うが、画面に出ないもの

1 から 3 は、値が食い違うことを確かめたが、利用者に見える不具合は再現しなかった。
描画が個別の欄だけを読み、写しの中身を読むコードが無いためである。

```text
ui.overlay=Settings { tab: Recording } shown=Settings { tab: Audio }
export open ui=Some(false) shown=Some(true)
import open ui=Some(false) shown=Some(true)
(save_as, error) ui=(false, false) shown=(true, true)
```

写しの中身を信じてコードを足すと、この食い違いが画面に出る。

### 4. 同時に開くオーバーレイ

二つのオーバーレイを重ねて描く場合が一つある。
設定パネルからドライバかアプリのアンインストールの同意を開くと、設定パネルを背面に残す（`app/driver_setup_adapter.rs:154`）。
同意を確定しても取り消しても、設定パネルに戻る（`app/channels.rs:249`、同 278）。
この振る舞いは [root ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) と [root ADR 0202](0202-cross-platform-installer-and-uninstaller.md) が決めている。

### 5. 変更の大きさ

対象の欄への参照の概数は次のとおりである。
変数名に欄の名前が続く箇所を、正規表現で数えた。

| 対象 | 製品のコード | テスト |
| --- | ---: | ---: |
| オーバーレイの欄（1〜3、6〜12） | 313 | 181 |
| メニューとデバイスの選択の欄（4、12） | 101 | 79 |
| `state.graph_selection`（5） | 26 | 69 |

## 実装すること

### 1. 正の場所

それぞれの状態の正を、次のとおりに決める。

| # | 正 | なくすもの |
| ---: | --- | --- |
| 1 | 開閉は `WorkspaceUiState` のオーバーレイ、タブは `FormDrafts` | `show_settings_panel`、`Settings` の `tab` |
| 2 | 開閉はオーバーレイ、下書きは `chain_export` | `ChainExportDialogState::open`、`ChainExport` の中身 |
| 3 | 開閉と確認の内容はオーバーレイ、下書きは `chain_import` | `ChainImportDialogState` の `open` と `preview`、`ChainImport` の中身 |
| 4 | `WorkspaceUiState` のメニュー | メニューの 9 つの欄 |
| 5 | `NodeEditorState` の選択 | GUI からの `state.graph_selection` の読み書き |
| 6 | オーバーレイ | `config_profile_manage_open` |
| 7〜10 | オーバーレイの中身 | `VoxidApp` の 4 つの欄、`DegradedDiagnosisModalState::open` |
| 11 | オーバーレイの中身 | GUI からの `state.consent_prompt` の読み書き |
| 12 | オーバーレイの中身と `WorkspaceUiState` のデバイスの選択 | `VoxidApp` の 5 つの欄 |
| 13 | `session_audio.master_bypass` | GUI からの `state.master_bypass` の読み書き |
| 15 | `desired_config.bgm_deck` | `DeckState` の 2 つの欄 |

オーバーレイの中身に入れるのは、閉じたら捨てる値だけである。
チェーンの名前や設定のタブのように、閉じた後も残す値は、オーバーレイの外に一つだけ置く。
この分け方により、開くときの複製がなくなる。

### 2. オーバーレイとメニュー

`WorkspaceUiState` を、[root ADR 0240](0240-split-voxid-app-state-by-responsibility.md) の 2 節の境界に従う状態の型にする。
この型は `app/state.rs` から `app/workspace_ui.rs` に移し、同じファイルにほかの型やアダプタを置かない。
欄を非公開にし、外からは読むメソッドと、開く、閉じるなどの操作のメソッドで使う。
`active_overlay_kind` と `active_context_menu` は、個別の欄から決めるのをやめ、この型の値を返す。

オーバーレイを閉じたときの後始末は、一つのアダプタに集める。
`WorkspaceUiState` は、開く操作と閉じる操作の戻り値で、閉じられたオーバーレイを返す。
アダプタはそれを受け取り、Foley の試聴の停止、プロファイルの入力の終了、チェーンのエラーの消去などを行う。
どの経路で閉じても同じ後始末になる。

設定パネルを背面に残す同意は、`Consent` の `return_to_settings` で表す。
`true` のときは設定パネルを背面に描き、確定か取り消しで `Settings` に戻る。

`WorkspaceUiState::handle_escape` と `close_transient_popups` は消す。
どちらも `VoxidApp::handle_escape_key` と同じ順序をもう一度書いたもので、呼ぶのはテストだけである。

### 3. ノードエディタの選択

`NodeEditorState` は、選択を一つの列挙型 `GraphSelection` で持つ。
選択は、なし、ノード、エッジ、グループのどれか一つである。
ノードの選択は、選択ノードの集合と、その中の一つである編集対象を持つ。

操作の後の選択は次のとおりにする。

| 操作 | 選択 |
| --- | --- |
| ノードを追加する、エッジに挿す、サイドバーから置く | そのノードだけ |
| 配線を終える、エッジを左か右のクリックで選ぶ | そのエッジ |
| `Edit Parameters` を選ぶ | そのノードが選択ノードなら集合を保ち、編集対象をそのノードにする。違えばそのノードだけ |
| ノードを右クリックする | 同上 |
| パネルの閉じるボタンを押す | なし |
| 編集対象を消す | なし |
| 取り消し、やり直し、外の変更でノード、エッジ、グループが消える | 消えたものを除く。編集対象が消えたら、残る選択ノードの先頭を編集対象にする。何も残らなければ、なし |

消えたものを除く処理は、一つのアダプタにする。
`desired_config` に代入する `app/actions.rs` の経路のすべてから、グラフが変わったときに呼ぶ。

右ペインの空の表示は、`NodeEditorState` に編集対象があれば `InspectorEmptyState::Selected` とし、なければ `state.inspector_empty_state()` に従う。

### 4. マスターバイパスと BGM

マスターバイパスは、上部バーとトレイが `session_audio` を読む。
`state.master_bypass` への書き込みは消す。

BGM の切り替え方とフェードの長さは、`desired_config.bgm_deck` を読む。
`DeckState` の `bgm_transition_mode`、`bgm_fade_seconds` と、それらを変えるメソッドを消す。
再生、停止、曲の切り替えで `bridge` に渡す値は、今と同じく両方を明示する。
切り替え方の変更はデーモンにすぐには届かない（`bridge/assets.rs:631`）ので、省略するとデーモンの古い値が使われるためである。

### 5. コアクレートの欄

`crates/voxid` の `VoxidShellState` にある `consent_prompt`、`graph_selection`、`master_bypass` は消さない。
[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) は `consent_prompt` について、クレートの API を保つために欄を残し、GUI の読み書きだけをやめると決めた。
ほかの二つも同じ扱いにする。
GUI がこれらに触れないことは、ソースを読むテストで守る。

### 6. 振る舞いの変化

利用者に見える変化は次のとおりである。
これ以外の表示と操作は変えない。

| 場面 | 前 | 後 |
| --- | --- | --- |
| 録音の停止に失敗して終了できなかった後 | 設定などのオーバーレイとメニューが開かない | 開く |
| メニューをノードのクリックなどで閉じた後の `Escape` | 1 回目は何も起きない | 1 回目で次の対象が閉じる |
| ノードの追加、挿入、配線の後 | 前の選択ノードが残る | 新しいノードかエッジだけが選ばれる |
| パネルの閉じるボタンの後 | ノードの選択が残り、`Delete` が効かない | 選択がなくなる |
| 選んだノードを消した後 | 消えたノードの `Group (1)` が残る | 残らない |
| 選択ノードでないノードの右クリック | 前の選択ノードが残り、`Group Selected` は前のノードだけをグループに入れる | そのノードだけが選ばれ、`Group Selected` はそのノードを入れる |
| 外の変更か設定プロファイルで BGM の設定が変わった後 | デッキは古い値を出し、再生に使う | 新しい値を出し、再生に使う |
| フェードの長さの変更を `bridge` が断った後 | デッキは断られた値を出す | 設定にある値を出す |

### 7. 段階

一つの段階を一つの PR とする。
どの PR の後もビルドとテストが通り、一つの状態を新旧の両方に持つ期間を作らない。

| 段階 | 内容 | 前提 | この順にする理由 |
| ---: | --- | --- | --- |
| 1 | メニューとデバイスの選択（4、12 の一部） | [root ADR 0240](0240-split-voxid-app-state-by-responsibility.md) の段階 7 のマージ | オーバーレイの中身と関わらず、型の境界を先に固められる |
| 2 | 中身を持つオーバーレイ: 確認モーダル、同意、初回の案内、グループの衝突、診断、Foley エディタ（7〜12） | 段階 1 | 終了の確認の不具合を直す。欄をそのまま中身に移せる |
| 3 | 設定、設定プロファイル、チェーン（1〜3、6）と、`WorkspaceUiState` の欄の非公開化 | 段階 2 | 下書きと中身を分ける作業が要る |
| 4 | ノードエディタの選択（5） | [root ADR 0240](0240-split-voxid-app-state-by-responsibility.md) の段階 7 のマージ | 段階 1〜3 と独立。右クリックのメニューと同じファイルを変えるので、段階 1 の後が衝突しにくい |
| 5 | マスターバイパスと BGM（13、15） | [root ADR 0240](0240-split-voxid-app-state-by-responsibility.md) の段階 5 のマージ | ほかの段階と独立 |

段階 2 の間、設定、設定プロファイル、チェーンは個別の欄を正とし、`ui.overlay` の中の同じ種類の値を表示の判定に使わない。
段階 3 でこの例外が無くなる。

段階 3 の後、オーバーレイの 22 の欄のうち `VoxidApp` に残るのは `chain_export` と `chain_import` の 2 つになる。

### 8. 文書とほかの ADR との関係

各段階の PR で、[docs/specifications.md](../specifications.md) の `WorkspaceUiState`、`NodeEditorState`、`graph_selection` の段落を直す。

[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の `I1`〜`I7` は変えない。
置き換えるのは、1 節の `OverlayState` のうち `Settings`、`ChainExport`、`ChainImport` の中身だけである。
採択するときに、0178 の `Status` 行にこの置き換えを足す。

[root ADR 0114](0114-node-editor-selection-exclusivity-and-group-drop.md) の `I1`〜`I3` と [root ADR 0093](0093-node-editor-empty-click-deselect.md) の選択の解除は、そのまま守る。
条件の中の `selected_graph_nodes`、`selected_graph_group`、`state.graph_selection` は、`GraphSelection` の対応する値に読み替える。

## 実装しないこと

- `desired_config` と `bridge` の `config` の統合（14）。設定を変える二つの経路の統一を扱う、後の ADR で決める。理由は「指示者が決める点」の 4 に書く。
- 設定を変える二つの経路の統一と、`config.rs`、`io.rs` の分割。
- グループだけを選んだときに `Delete` キーで消すことと、複数の選択ノードをまとめて消すこと。
- 確認モーダルを取り消した後に、上書きされたオーバーレイへ戻すこと。
- 使われていない `ui.text_focus` の整理。文字の入力先は個別の欄から決まり、二つの値が食い違う経路が無い。
- `chain_export` と `chain_import` の下書きを、別の状態の型に移すこと。

## 指示者が決める点

本文は、どれも推す案で書いている。

1. オーバーレイとメニューの正をどこに置くか。
   - 案 A（推す）: `WorkspaceUiState` に置き、個別の欄を消す。同時に一つしか開かないことを型が保証し、[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の決定とも合う。参照の書き換えが、製品とテストを合わせて約 670 か所ある。
   - 案 B: 個別の欄を正とし、`WorkspaceUiState` の写しを消す。書き換えは少ないが、排他は手で書いた消去の並びに頼り続け、0178 の決定を取り下げることになる。
   - 案 C: 両方を残し、二つを同時に変えるメソッドだけを使う。書き換えは最も少ないが、欄が残るので、直接書くコードをコンパイラが止められない。
2. ノードエディタの選択の正をどこに置くか。
   - 案 A（推す）: `NodeEditorState` の一つの列挙型に置く。食い違う値を表せなくなる。
   - 案 B: `state.graph_selection` を正とし、選択ノードの集合をコアクレートの `GraphSelectionTarget` に足す。GUI だけの状態がコアに増える。
   - 案 C: 二つを残し、片方だけを変える 11 か所を直す。変更は最も小さいが、同じ不具合を次の変更で作れる。
3. 選択ノードでないノードを右クリックしたとき、何を選ぶか。
   - 案 A（推す）: そのノードだけを選ぶ。メニューの対象と `Group Selected` の対象が一致する。
   - 案 B: 前の選択ノードにそのノードを足す。グループに入れるノードを右クリックでも増やせるが、意図しないノードが残りやすい。
4. 13〜15 を本 ADR に入れるか。
   - 案 A（推す）: 13 と 15 を入れ、14 を後の ADR に回す。13 と 15 は、読む側を正に向けるだけで済む。14 の二つの値は写しではなく、GUI が望む設定と、`bridge` がエンジンに反映した設定という役割を持つ。どちらを残すかは、変更に失敗したときに誰が戻すかで決まり、それは二つの経路の統一で決める内容である。
   - 案 B: 13〜15 をすべて後の ADR に回す。15 の不具合が、それまで残る。

## 型とデータ構造

```rust
// app/workspace_ui.rs
pub struct WorkspaceUiState {
    overlay: OverlayState,
    context_menu: Option<ContextMenuState>,
    picker: Option<DevicePicker>,
    text_focus: Option<TextFocusTarget>,
}

/// 開いているデバイスの選択。`replace_channel` は、選んだデバイスで置き換えるチャンネル。
pub struct DevicePicker {
    pub kind: PickerKind,
    pub replace_channel: Option<ChannelId>,
}

// app/state.rs
pub enum OverlayState {
    None,
    Settings,
    ConfigProfileManage,
    ChainExport,
    ChainImport,
    ChainPreview(ChainImportPreviewState),
    FoleyEditor(Box<WaveformEditorSession>),
    DegradedDiagnosis(DegradedDiagnosisModalState),
    GroupSyncConflict(GroupSyncConflictModalState),
    Consent { prompt: ConsentPromptState, return_to_settings: bool },
    OnboardingWizard(OnboardingWizardState),
    RestartConfirmation(RestartConfirmationState),
    QuitConfirmation(QuitConfirmationState),
    GuiRestartConfirmation(GuiRestartConfirmationPlan),
}

// app/workspace_ui.rs
impl WorkspaceUiState {
    /// 開けたら、閉じられたオーバーレイを返す。確認モーダルが開いていて開けなければ `Err`。
    pub fn open_overlay(&mut self, next: OverlayState) -> Result<OverlayState, OverlayBlocked>;
    /// 閉じられたオーバーレイを返す。`return_to_settings` の同意を閉じると、`Settings` に戻る。
    pub fn close_overlay(&mut self) -> OverlayState;
}

// features/node_editor/state.rs
pub enum GraphSelection {
    None,
    Nodes(NodeSelection),
    Edge { from: GraphPortRef, to: GraphPortRef },
    Group(String),
}

/// 空でない選択ノードの集合。欄は非公開で、`inspected` は必ず `ids` に含まれる。
pub struct NodeSelection {
    ids: BTreeSet<String>,
    inspected: String,
}
```

`ContextMenuState` は変えない。
今のバリアントが、メニューの 9 つの欄をすべて表せる。

## 不変条件

- `I1`: `active_overlay_kind()` と `active_context_menu()` の値は、`WorkspaceUiState` が持つ値と常に等しい。
- `I2`: 確認モーダルが表示されていないとき、`open_overlay` は常に成功する。
- `I3`: メニューが表示されていないとき、`handle_escape_key` は `ClosedContextMenu` を返さない。
- `I4`: 編集対象がノードのとき、そのノードは選択ノードに含まれる。
- `I5`: 選択が指すノード、エッジ、グループは、`desired_config` のグラフに常にある。
- `I6`: `return_to_settings` が `true` の同意を確定するか取り消すと、オーバーレイは `Settings` になる。
- `I7`: デッキが表示し `bridge` に渡す BGM の切り替え方とフェードの長さは、`desired_config.bgm_deck` の値と等しい。
- `I8`: `crates/voxid-gui/src/` の製品のコードは、`VoxidShellState` の `consent_prompt`、`graph_selection`、`master_bypass` を読み書きしない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 設定を開き、タブを `Audio` に変えて閉じる | 開いている間は `Settings`、閉じた後は `None` | `I1` |
| チェーンの確認で適用に失敗する | 表示中の `ChainPreview` にエラーが出る | `I1` |
| 録音の停止に失敗して終了できない | 確認が閉じ、設定を開ける | `I2` |
| 終了の確認の表示中に設定を開く | 開かず、終了の確認が残る | `I2` |
| SE の検索中にノードのメニューを開き、別のノードの左クリックで閉じて `Escape` を 1 回押す | 検索の入力が終わる | `I3` |
| `n-gain` を選び、ノードを追加する | 選択ノードと編集対象が新しいノードだけになる | `I4` |
| `n-a` と `n-b` を選び、`n-b` を右クリックする | 選択ノードは二つのまま、編集対象は `n-b` | `I4` |
| `n-a` を選び、`n-c` を右クリックする | 選択ノードと編集対象が `n-c` だけになる | `I4` |
| 選んだノードを `Delete` キーで消す | 選択がなくなり、`Group` ボタンが出ない | `I5` |
| 追加したノードを選んだまま、追加を取り消す | 選択がなくなる | `I5` |
| `n-a` と `n-b` を選び、外の変更で編集対象の `n-b` が消える | 選択ノードと編集対象が `n-a` だけになる | `I5` |
| 設定からアンインストールの同意を開き、取り消す | 同じタブの設定に戻る | `I6` |
| 設定を開かずにチャンネルの削除の同意を開き、取り消す | オーバーレイが `None` になる | `I6` |
| 外の `config.toml` で切り替え方とフェードの長さを変える | デッキが新しい値を出す | `I7` |
| 応答しないデーモンに対してフェードの長さを変える | エラーを出し、デッキは設定の値を出す | `I7` |

## 受けいれ条件

どれも自動テストで確かめる。

- `A1`: 「再現した不具合」の四つの操作が、「振る舞いの変化」の表の後の列のとおりになる。
- `A2`: 「実装すること」の 1 節の「なくすもの」にある `VoxidApp`、`DeckState`、チェーンの型、診断の型の欄が、ソースに無い。
- `A3`: `WorkspaceUiState` が、[root ADR 0240](0240-split-voxid-app-state-by-responsibility.md) の境界の検査（`crates/voxid-gui/tests/adr0240_app_state_boundaries.rs`）を通る。
- `A4`: [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)、[root ADR 0114](0114-node-editor-selection-exclusivity-and-group-drop.md)、[root ADR 0093](0093-node-editor-empty-click-deselect.md) の既存のテストが、参照の形だけを直して通る。
- `A5`: 各段階の PR で、`cargo test --workspace`、`cargo clippy`、WASM と Windows のビルドの確認が通る。

## テスト設計

各段階の始めに、その段階で直す不具合のテストを書き、失敗することを確かめてから直す。

| テスト | 段階 | 種類 |
| --- | ---: | --- |
| `adr0246_i3_a1_first_escape_after_menu_closed_by_click` | 1 | gpui の操作 |
| `adr0246_i1_every_menu_opens_and_closes_through_workspace_state` | 1 | gpui、9 種のメニューの表 |
| `adr0246_i2_a1_settings_open_after_failed_quit` | 2 | gpui、録音の停止の失敗 |
| `adr0246_i6_settings_backed_consent_returns_to_settings` | 2 で追加、3 で参照を更新 | gpui、確定と取り消し |
| `adr0246_i1_overlay_kind_is_the_workspace_state` | 3 | 全種類の表 |
| `adr0246_a2_removed_fields_stay_removed` | 1〜5 で対象を追加 | ソースの検査 |
| `adr0246_i4_a1_selection_after_each_graph_operation` | 4 | gpui、3 節の表の全行 |
| `adr0246_i5_a1_selection_follows_removed_graph_items` | 4 | 状態の型の単体と、gpui の取り消し |
| `adr0246_i7_a1_deck_follows_external_bgm_settings` | 5 | gpui、外の変更と設定プロファイル |
| `adr0246_i8_gui_does_not_touch_core_copies` | 2、4、5 で対象を追加 | ソースの検査 |

`WorkspaceUiState::handle_escape` を試している `adr0178_overlay_and_focus.rs` のテストは、同じ順序を `handle_escape_key` で確かめる形に直す。

## トレードオフ

参照の書き換えが多く、段階 2 と 3 の PR は大きくなる。
代わりに、同時に二つ開く状態と、片方だけ閉じた状態を型で表せなくなる。

オーバーレイの中身を読むときは、開いているかの場合分けが毎回要る。
種類ごとに読むメソッドを置いて、場合分けを `WorkspaceUiState` の中に収める。

コアクレートに、GUI が使わない欄が三つ残る。
API は保てるが、読むコードを新しく書くと初期値しか返らない。
`I8` のテストがこれを防ぐ。

## 参考文献

- [root ADR 0240: `VoxidApp` の状態を責務ごとの型に分ける](0240-split-voxid-app-state-by-responsibility.md)
- [root ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- [root ADR 0114: ノードエディタの選択排他性と1要素グループへのドロップ修正](0114-node-editor-selection-exclusivity-and-group-drop.md)
- [root ADR 0093: ノードエディタ空白クリックによる選択解除と下部インスペクタ非表示](0093-node-editor-empty-click-deselect.md)
- [root ADR 0189: macOS .app バンドルパッケージング、GUI ドライバ更新および削除、および sudo 案内除去](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)
- [root ADR 0202: クロスプラットフォームの統合インストーラーおよびアンインストーラー設計](0202-cross-platform-installer-and-uninstaller.md)
