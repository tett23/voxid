# ADR 0281: グループの `BYP` バッジをやめ、押せる `BYP` トグルだけでバイパスを示す

Status: accepted-pending {"depends":["docs/adr/0198-wcag-contrast-color-independence-and-password-paste.md","docs/adr/0231-node-frame-on-state-and-meter-label-clipping.md","docs/adr/0269-group-port-divider-bypass-and-inactive-edges.md"]}

## 文脈

バイパス中のグループには、`BYP` が二つ出る。一つはヘッダーの押せる青いトグル、もう一つはその下に出る、押せないオレンジのバッジである。指示者は、オレンジのバッジも不要とした。

バッジを残した理由は、もう成り立たない。[root ADR 0231](0231-node-frame-on-state-and-meter-label-clipping.md) は、当時のグループに `BYP` のボタンが無く、バイパスを示すものがほかに無いことを理由に、`OFF` のバッジだけをやめて `BYP` のバッジを残した。その後、[root ADR 0269](0269-group-port-divider-bypass-and-inactive-edges.md) が、`in` と `out` を持つグループのヘッダーに `BYP` トグルを置いた。

ただし、バッジは [root ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md) I3 が求める、色以外の視覚指標でもあった。バッジをやめると、画面に常に出ている手がかりはトグルの配色だけになる。

## 指示者が決める点

バッジをやめた後、バイパスの入切を色のほかでも示すかを、指示者が決める。本文は、推す案 (a) で書いている。

- 案 (a)（推す）: トグルの配色の違いだけで示し、[root ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md) I3 の対象からグループのバイパスを外す。変更はバッジを消すだけで済み、同じ部品を使う単独ノードの `BYP` と見え方がそろう。代償は、色を見分けにくい人に入切が分かりにくいことである。入と切の背景のコントラスト比は、色の値からの計算で 2.09:1 しかない。
- 案 (b): トグルに、入のときだけ出る印など、色以外の違いを足す。[root ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md) I3 を保てる。代償は、印の形と幅を新しく決めることと、単独ノードの `BYP` にも足すか、グループだけ見え方を変えるかを選ぶことである。

## 調査した事項

コードは `origin/main` の `ca59e8d` で読んだ。ビルド、テスト、画面での確認はしていない。以下の `gui/` は `crates/voxid-gui/src/`、`core/` は `crates/voxid/src/` を指す。

### 1. バッジを出す条件

バッジは `group_frame_state_badge`（`gui/features/node_editor/layout.rs:726`）が返す。優先順はドロップの判定、選択中の `SEL`、`enabled && bypass` の `BYP` である。したがって、バイパス中でも選択すると、今も `BYP` のバッジは消えて `SEL` になる。

### 2. グループの種類ごとの、トグルの有無と音への効き方

バッジが唯一の表示になるのは、片側だけのポートを持つグループである。しかし、そこでは `bypass` が音に効かない。

| 種類 | `BYP` トグル | `bypass = true` の音への効き方 |
| --- | --- | --- |
| 直列グループ（`Series`） | 出る | 入力をそのまま出力へ通す |
| 空のグループ（`Empty`） | 出る。`in` と `out` の両方を持つ（`core/graph.rs:44`） | 処理するノードが無い |
| 入口だけ、出口だけのグループ（`InputEndpoint`、`OutputEndpoint`） | 出ない。`ON`/`OFF` のトグルが出る | 効かない |

効かないことは、音声処理の三か所で確かめた（`core/engine/compiled_graph.rs`）。ブロックの処理は、`bypass` を見る前に種類で分かれ、`enabled` から決まる音量だけを掛ける（`:2067-2183`）。初期値は `bypass` に依らず、処理した音を全量出す（`:1457`）。`bypass` を切り替えても、この値を変えない（`:1800`）。

### 3. バッジのほかの手がかり

- 読み上げ: トグルは `Role::Switch` と `aria_toggled` を持つ（`gui/ui/controls.rs:651-654`）。入切は支援技術に渡る。
- コンテキストメニュー: 右クリックで開く項目の文字が、バイパス中は `Resume Group Processing`、そうでなければ `Bypass Group` に変わる（`gui/app/views/node_editor/render.rs:1544-1547`）。色に頼らないが、開くまで見えない。
- トグルの見た目: 文字は入でも切でも `BYP` で、違いは背景、枠、文字の配色だけである（`gui/ui/controls.rs:172-206`）。背景は入が `0x1d4ed8`、切が `0x262c38` である。

## 実装すること

1. `group_frame_state_badge` から `BYP` を返す枝を消す。グループの種類、`enabled`、`bypass` に依らず、ドロップの対象でも選択中でもなければ `None` を返す。関数の説明に、バイパスはヘッダーのトグルが示すと書く。
2. `docs/specifications.md` の「ON で `bypass = true` のグループには `BYP` バッジを出し、」の文（`:714`）を直す。バイパスはヘッダーの `BYP` トグルで示し、`OFF` と `BYP` のバッジは出さないと書き、本 ADR へのリンクを添える。
3. 採択するときに、次の 2 本のステータス行の `changes` に要素を足す。どちらも `by` は本 ADR、`kind` は `replace` とし、今ある `changes` と `depends` は保つ。
   - [root ADR 0231](0231-node-frame-on-state-and-meter-label-clipping.md): `accepted` を `superseded` にする。`part` は「実装すること 2 と 3、境界の入力の表（グループの `BYP` のバッジを残す決定）」とする。
   - [root ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md): 状態は変えない。`part` は「実装すること 4 の 4、不変条件 I3、受けいれ条件 A3（グループのバイパスを色以外で示すバッジ）」とする。

[root ADR 0231](0231-node-frame-on-state-and-meter-label-clipping.md) I3 は `OFF` のバッジだけの決まりなので、変わらない。[root ADR 0269](0269-group-port-divider-bypass-and-inactive-edges.md) は、決めたトグルをそのまま使うので、ステータス行を変えない。

## 実装しないこと

- `SEL`、`DROP OK`、`INCOMPATIBLE` のバッジと、その優先順は変えない。
- トグルの見た目、操作、読み上げは変えない。単独ノードの `BYP` も変えない。
- 設定に残っている `bypass` の値は書き換えない。片側だけのグループに残る `true` は、音に効かないまま表示されなくなる。後でメンバーが替わって直列グループになれば、値が効き始め、同時にトグルにも出る。
- 音声処理と設定の形式は変えない。

## 不変条件

- `I1`: `group_frame_state_badge` は、どの入力でもラベル `BYP` を返さない。
- `I2`: `group_frame_state_badge` の結果は、ドロップの判定と選択の有無が同じなら、グループの `enabled` と `bypass` に依らず同じである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| ON で `bypass = true`、選択もドロップもなし | `None` | I1, I2 |
| ON で `bypass = true`、選択中 | `SEL` | I1, I2 |
| ON で `bypass = true`、ドロップできる対象 | `DROP OK` | I1, I2 |
| ON で `bypass = true`、ドロップできない対象 | `INCOMPATIBLE` | I1, I2 |
| OFF で `bypass = true`、選択もドロップもなし | `None` | I1, I2 |

## 受けいれ条件

- `A1`（自動）: `cargo test -p voxid-gui` が、下のテストを含めて通る。
- `A2`（画面）: 直列グループをバイパスすると、`BYP` の表示はヘッダーのトグル一つだけで、押すと解除できる。

## テスト設計

テストは `gui/features/node_editor/tests.rs` に置く。

- `adr0281_i1_i2_a1_group_badge_ignores_enabled_and_bypass` を足す。ドロップの判定、選択、`enabled`、`bypass` のすべての組み合わせで、I1 と I2 を確かめる。
- `:3714` と `:4294` の付近にある、`BYP` を期待する今のテスト 2 か所は、期待を `None` に直す。

トグルの表示と操作は、今ある `adr0269_i2_i3_a2_series_group_header_and_menu_share_undoable_bypass` が確かめている。A2 は、GUI を動かして画面で確かめる。

## トレードオフ

案 (a) では、色を見分けにくい人が、画面を見ただけでは入切を判断しにくくなる。確かめるには、右クリックのメニューの文字か読み上げを使う。[WCAG 2.2 の 1.4.1](https://www.w3.org/TR/WCAG22/#use-of-color) は、色だけで情報を伝えることを避けるよう求めるので、この表示は満たさないおそれがある。適合の判定はしていない。

## 参考文献

- [Web Content Accessibility Guidelines (WCAG) 2.2, 1.4.1 Use of Color](https://www.w3.org/TR/WCAG22/#use-of-color)
