# ADR 0229: GUI の `features/` から `bridge` の `GuiEngineBridge` への依存を認める

Status: accepted-pending

## 文脈

本 ADR は、[root ADR 0225](0225-module-responsibilities-and-layering.md)の「指示者が決める点」の 3 を決着させる。
その点は、GUI の `features/` から `bridge` への依存（`features/node_editor/layout.rs` の `place_or_move_channel_node_at`）を認めるか、`app/views/` のアダプタへ移して `features/` を `ui` とコアだけに依存させるか、である。
指示者は、この依存を認めると決めた。

しかし、この依存は [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の 2 節が決めた依存の向きに無い。
0178 の 2 節は、依存の向きを `main` → `app` → `features` → `ui` と `app` → `bridge` → `platform` の一方向に固定し、`features/` には「`ui::tokens` や `ui::controls` などの下位モジュールのみを参照させる」と決めている。
そのため、本 ADR は 0178 の 2 節の依存の向きを一部置き換え、認める範囲を決める。

本 ADR では、`crates/voxid-gui/src/` の下のモジュールを、ディレクトリの名前（`features/`、`bridge/`、`ui/`、`app/`）で呼ぶ。
`GuiEngineBridge` は、`bridge/` が外へ見せるエンジンとの境界の型（Facade）である。

## 調査した事項

本節の事実は、ブランチ `refactor/module-responsibilities` のコミット `8bb69a1` の作業ツリーで `rg` と `sed -n` を動かして確かめた。
以下の「コメントを除く」は、`rg` の出力から `rg -v ':\s*//'` で行コメントと doc コメントの行を除くことを指す。

1. `features/` から `bridge/` への依存は、`node_editor` の 1 つの型と 1 つの関数だけである。
   `rg -n --type rust 'crate::bridge' crates/voxid-gui/src/features -g '!tests.rs' | rg -v ':\s*//'` は `crates/voxid-gui/src/features/node_editor/mod.rs:20:use crate::bridge::GuiEngineBridge;` の 1 行を返す。
   `GuiEngineBridge` を使うのは `crates/voxid-gui/src/features/node_editor/layout.rs:1587-1641` の `pub fn place_or_move_channel_node_at(bridge: &mut GuiEngineBridge, device_id: &str, is_input: bool, position: NodePosition) -> Result<String, EngineError>` だけである。
   この関数が呼ぶ `GuiEngineBridge` のメソッドは、`config`、`ensure_graph`、`move_graph_node`、`save_config_now`、`add_graph_node` である（同 1593-1638 行目）。
   `features/foley_editor.rs` と `features/chain_ui.rs` は `crate::bridge` を参照しない（上のコマンドの出力に無い）。
   テストでは、`features/node_editor/tests.rs:18` が `GuiEngineBridge` を取り込み、同 1188 行目で `GuiEngineBridge::startup` を呼ぶ。
2. `place_or_move_channel_node_at` を呼ぶのは、`app/views/` のアダプタと結合テストである。
   `rg -n 'place_or_move_channel_node_at' crates` は、`crates/voxid-gui/src/app/views/node_editor/interaction.rs:1221`、`1258` と、`crates/voxid-gui/tests/adr0019_gui_asset_browser.rs:13`、`223`、`233` を返す。
3. `features/mod.rs` の doc コメントは、すでにこの依存を書いている。
   `crates/voxid-gui/src/features/mod.rs:4-6` は「Feature modules hold feature state and pure logic and depend only on `crate::ui`, `crate::bridge`, and the core crate, never on the `app` module」と書く。
4. `ui/` は `bridge/` に依存しない。
   `rg -n --type rust 'crate::bridge' crates/voxid-gui/src/ui | rg -v ':\s*//'` は 0 行だった。
   [root ADR 0225](0225-module-responsibilities-and-layering.md) `I6` は、`ui/` がコメントを除いて `crate::app`、`crate::features`、`crate::bridge` を参照しないことを決めている。
5. `bridge/` から `features/` への逆向きの参照が 1 か所ある。
   `rg -n --type rust 'crate::(features|app)\b|crate::(node_editor|foley_editor|chain_ui)\b' crates/voxid-gui/src/bridge | rg -v ':\s*//'` は、`crates/voxid-gui/src/bridge/graph.rs:205:        crate::node_editor::layout_group_members(&group_cloned, &mut graph.nodes);` の 1 行を返す。
   `crate::node_editor` は `features::node_editor` の互換のパスであり（[root ADR 0225](0225-module-responsibilities-and-layering.md) の 5 節）、`layout_group_members` の定義は `crates/voxid-gui/src/features/node_editor/layout.rs:189` にある。
   この行は `GuiEngineBridge::move_node_group`（`bridge/graph.rs:182`）の中にある。
   `rg -n '\.move_node_group\(' crates` が返すのは `crates/voxid-gui/src/features/node_editor/tests.rs:1190` の 1 行だけである。
   したがって `features/` と `bridge/` は、今は互いに参照しあっている。
6. [root ADR 0225](0225-module-responsibilities-and-layering.md) は、`features → bridge` を今の状態として記録し、残すかを指示者に委ねた。
   0225 の 3 節の図は `app → features → ui`、`app → bridge`、`features → bridge` を書き、同じ節は「`features → bridge` は、[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の 2 節（`features/` は `ui::tokens` や `ui::controls` などの下位モジュールのみを参照する）にない向きである」と書く。
   0225 の 6 節は、この依存を認めると決めたときに 0178 の 2 節の一部を置き換える ADR を別に書く、と書く。
7. 0178 の `I5` は、`features/` から `crate::app` への依存だけを禁じる。
   `I5` は「`ui/`、`tray.rs`、`features/node_editor/`、`features/foley_editor/`、および `features/chain_ui/` は `crate::app` を import しない」であり（`main` の 0178 の 354 行目）、`bridge` には触れない。

## 実装すること

### 1. 認める依存の向き

GUI のモジュールの依存の向きを、次のとおりとする。

```text
main → app → features → ui
app → bridge → platform
features → bridge（GuiEngineBridge だけ）
```

`features/` は、`bridge/` のうち `crate::bridge::GuiEngineBridge` だけを参照してよい。
`features/` は、`bridge/` のそのほかの型、関数、サブモジュール（`bridge::startup`、`bridge::ipc`、`bridge::platform`、`DaemonAttachPolicy`、`PreparedBridgeReinit` など）を参照しない。

`features/` が `GuiEngineBridge` を使うのは、関数の引数の `&GuiEngineBridge` か `&mut GuiEngineBridge` としてだけとする。
`features/` の型は `GuiEngineBridge` を欄に持たず、`features/` の関数は `GuiEngineBridge` を作らず、返さない。
これで、`GuiEngineBridge` の持ち主は今と同じく `app/` の `VoxidApp` だけになり、`features/` の関数は呼ばれた間だけそれを借りる。

認める範囲は、`features/` 全体（`node_editor/`、`foley_editor.rs`、`chain_ui.rs`）とする。
今この依存を持つのは `node_editor/` だけであるが（「調査した事項」の 1）、規則をディレクトリの単位にしておくと、検査が一つのコマンドで済む。

`features/` のテスト（`tests.rs`）は、この制限を受けない。
テストは `GuiEngineBridge::startup` で実物を作って関数を確かめるためである（「調査した事項」の 1）。

### 2. 引き続き禁じる依存

次の向きは、引き続き禁じる。

- `ui/` → `bridge/`、`features/`、`app/`（[root ADR 0225](0225-module-responsibilities-and-layering.md) `I6`）。
- `features/` → `app/`（[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) `I5`、[root ADR 0225](0225-module-responsibilities-and-layering.md) `I5`）。
- `bridge/` → `features/`、`app/`。ただし、「調査した事項」の 5 の 1 行（`bridge/graph.rs` の `crate::node_editor::layout_group_members`）は、今ある例外として残す。この例外を消すかは「指示者が決める点」に置く。

### 3. 検査

`features/` のテストでないソースが、1 節の範囲の外で `bridge/` を参照しないことを、ソースを読むテストで確かめる（「テスト設計」）。
既存のテスト `adr0178_i5_a5_no_reverse_app_imports_and_node_context_menus_use_frame`（`crates/voxid-gui/tests/adr0178_ui_catalog.rs:249`）は変えない。

### 4. [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) と [root ADR 0225](0225-module-responsibilities-and-layering.md) との関係

本 ADR は、[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の 2 節のうち、依存の向きを決めた文（「依存方向を `main` → `app` → `features` → `ui` および `app` → `bridge` → `platform` の一方向に固定する」）と、`features/` に「`ui::tokens` や `ui::controls` などの下位モジュールのみを参照させる」とする文を置き換える。
2 節のほかの内容（ディレクトリの構成、`impl VoxidApp` を `app/views/` のアダプタに置くこと、移行中の Facade）は置き換えない。
0178 の `I5` は `bridge` に触れないので、本 ADR の後もそのまま有効である。
採択するときに、0178 の `Status` 行を `accepted` から `superseded {"changes":[{"part":"実装すること / 2. モジュール分割計画（依存方向の文と features の参照先の文）","by":["docs/adr/0229-allow-features-to-depend-on-bridge-facade.md"]}],"depends":[...]}` に変える。
`depends` は、0178 の今の `Status` 行の値をそのまま保つ。

[root ADR 0225](0225-module-responsibilities-and-layering.md) の 3 節の図の `features → bridge` は、本 ADR の 1 節で範囲を `GuiEngineBridge` に絞って認めたものになる。
0225 の `I5`〜`I7` は、本 ADR の後も変わらない。
`I5` は `features/` から `crate::app` を、`I6` は `ui/` から `crate::bridge` を禁じ、`I7` は `impl VoxidApp` を `app/` に限るので、どれも `features → bridge` を禁じていないためである。
0225 の 3 節の「残すか除くかを「指示者が決める点」に置く」という文と、「指示者が決める点」の 3 は、本 ADR が決着させる。
そのため、0225 の `Status` 行を、採択の後に `accepted-pending` から `superseded-pending` か `superseded` とし、`{"changes":[...],"depends":[...]}` の形で `depends` の今の値を保つ。
`changes` には、`part` が `実装すること / 3.` と `指示者が決める点 / 3` の 2 つの要素を並べる（0225 が [root ADR 0228](0228-engine-io-pump-on-its-own-timer.md) にも一部置き換えられるときは、その要素も同じ配列に並べる）。

### 5. 仕様書とコメント

[docs/specifications.md](../specifications.md) の GUI のモジュール構成の段落に、`features/` が `GuiEngineBridge` だけに依存してよいことを書く。
`crates/voxid-gui/src/features/mod.rs:4-6` の doc コメントの「`crate::bridge`」を「`crate::bridge::GuiEngineBridge`」に直す。

## 実装しないこと

- `place_or_move_channel_node_at` を `app/views/` のアダプタへ移すこと。指示者は依存を認めると決めた。
- `bridge/graph.rs:205` の `bridge/` から `features/` への参照を消すこと（「指示者が決める点」の 1）。
- `GuiEngineBridge` を分けること（監査の `F06`）。分けたときに `features/` が参照してよい型は、その ADR で決める。
- `app/` から `bridge/` への依存の範囲を絞ること。
- `tray.rs` など、`features/` の外の GUI のモジュールが `bridge/` に依存する範囲。

## 指示者が決める点

1. `bridge/` から `features/` への今ある参照（`bridge/graph.rs:205`）の扱い。
   - 案 A: 本 ADR の例外として名前を挙げて残し、`I3` で例外がこの 1 行だけであることを保つ。本 ADR はこの案で書いた。
   - 案 B: 本 ADR の実装で消す。`move_node_group` からグループのメンバーの並べ直しを外し、呼び出し側（今は `features/node_editor/tests.rs:1190` だけ）が `layout_group_members` を呼ぶ。`move_node_group` の振る舞い（メンバーの座標も一緒に動く）が変わるので、`I3` の例外を消し、テストを直す。
   - 案 C: `layout_group_members` とそれが使うノードの高さの計算を、`features/` と `bridge/` の両方が参照できる場所（コアの `voxid::graph` など）へ移す。ノードの高さは描画の寸法に依るので、移す範囲が広がる。
2. 認める範囲を `features/` 全体にするか、`features/node_editor/` だけにするか。本 ADR は `features/` 全体で書いた。`node_editor/` だけにすると、`foley_editor.rs` と `chain_ui.rs` がエンジンを操作する関数を持つときに、同じ形の ADR がまた要る。

## 不変条件

- `I1`: `crates/voxid-gui/src/features/` のうち `tests.rs` 以外の Rust ソースで、コメントを除いて `crate::bridge` を含む行は、`use crate::bridge::GuiEngineBridge;` だけである。
- `I2`: `crates/voxid-gui/src/features/` のうち `tests.rs` 以外の Rust ソースで、コメントを除いて `GuiEngineBridge` を含む行は、`use crate::bridge::GuiEngineBridge;` か、関数の引数 `<名前>: &GuiEngineBridge` か `<名前>: &mut GuiEngineBridge` の行だけである。
- `I3`: `crates/voxid-gui/src/bridge/` の Rust ソースで、コメントを除いて `crate::app`、`crate::features`、`crate::node_editor`、`crate::foley_editor`、`crate::chain_ui` を含む行は、`bridge/graph.rs` の `crate::node_editor::layout_group_members(` の 1 行だけである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `features/` に `crate::bridge` の参照が無い | 違反にならない | `I1`, `I2` |
| `node_editor/mod.rs` の `use crate::bridge::GuiEngineBridge;` と `layout.rs` の `bridge: &mut GuiEngineBridge,`（今の状態） | 違反にならない | `I1`, `I2` |
| `features/chain_ui.rs` に `fn f(bridge: &GuiEngineBridge)` を足す | 違反にならない | `I2` |
| `features/foley_editor.rs` に `use crate::bridge::DaemonAttachPolicy;` を足す | 違反になる | `I1` |
| `features/` の構造体に `bridge: GuiEngineBridge,` の欄を足す | 違反になる | `I2` |
| `features/` の関数で `GuiEngineBridge::startup(..)` を呼ぶ | 違反になる | `I2` |
| `features/node_editor/tests.rs` で `GuiEngineBridge::startup(..)` を呼ぶ（今の状態） | 違反にならない | `I1`, `I2` |
| `features/mod.rs` の doc コメントで `crate::bridge` に触れる（今の状態） | 違反にならない | `I1` |
| `bridge/graph.rs:205` の 1 行（今の状態） | 違反にならない | `I3` |
| `bridge/` に `crate::features::chain_ui` の参照を 1 行足す | 違反になる | `I3` |
| `ui/controls.rs` に `use crate::bridge::GuiEngineBridge;` を足す | 違反になる（[root ADR 0225](0225-module-responsibilities-and-layering.md) `I6`） | なし |

## 受けいれ条件

- `A1`: `I1`〜`I3` を確かめる「テスト設計」のテストが通る。
- `A2`: `cargo test --workspace` と、CI の既存のビルドとテストが通る。とくに `adr0178_i5_a5_no_reverse_app_imports_and_node_context_menus_use_frame` が通る。
- `A3`: [docs/specifications.md](../specifications.md) の GUI のモジュール構成の段落と、`features/mod.rs` の doc コメントが、本 ADR の 1 節と一致する。

## テスト設計

`I1`〜`I3` は、`crates/voxid-gui/tests/adr0229_features_bridge_dependency.rs` に、ソースを読むテストとして書く。
各テストは、対象のディレクトリの下の `.rs` を再帰的に読み、行頭の空白の後が `//` で始まる行を除いてから調べる。

- `adr0229_i1_features_import_only_gui_engine_bridge`: `features/` の `tests.rs` 以外で `crate::bridge` を含む行が、`use crate::bridge::GuiEngineBridge;` だけであることを確かめる。
- `adr0229_i2_features_borrow_gui_engine_bridge_only_as_parameter`: 同じファイルで `GuiEngineBridge` を含む行が、`I1` の行か、正規表現 `^\s*\w+: &(mut )?GuiEngineBridge,?$` に合う行だけであることを確かめる。
- `adr0229_i3_bridge_does_not_reference_features_or_app`: `bridge/` で `I3` の名前を含む行を集め、`bridge/graph.rs` の `crate::node_editor::layout_group_members(` の 1 行と一致することを確かめる。

同じ確かめは、作業ツリーのルートで次のコマンドでもできる。
`8bb69a1` で動かし、`I1` は `node_editor/mod.rs:20` の 1 行、`I2` は 0 行、`I3` は `bridge/graph.rs:205` の 1 行を返した。

```sh
# I1
rg -n --type rust 'crate::bridge' crates/voxid-gui/src/features -g '!tests.rs' | rg -v ':\s*//'
# I2（出力が無いこと）
rg -n --type rust 'GuiEngineBridge' crates/voxid-gui/src/features -g '!tests.rs' | rg -v ':\s*//' | rg -v 'use crate::bridge::GuiEngineBridge;' | rg -v ':\s*\w+: &(mut )?GuiEngineBridge,?$'
# I3
rg -n --type rust 'crate::(features|app)\b|crate::(node_editor|foley_editor|chain_ui)\b' crates/voxid-gui/src/bridge | rg -v ':\s*//'
```

## トレードオフ

`features → bridge` を認めたので、`features/node_editor/` の一部の関数は、エンジンへの書き込みを伴い、`GuiEngineBridge` なしでは確かめられない。
その代わり、ノードを置く処理（グラフが無ければ作る、ノードがあれば動かす、無ければ足す、保存する）を一か所に保ち、`app/views/` のアダプタ（2 か所）と結合テスト（2 か所）がそれを共有できる。
アダプタへ移す案は、`features/` を `ui` とコアだけに依存させるが、この処理を `VoxidApp` に結びつけるので、結合テストが `VoxidApp` を作る必要が出る（推測）。

範囲を `GuiEngineBridge` の借用に絞ったので、`features/` は `bridge/` の起動、IPC、プラットフォームの詳細を知らない。
一方で、`GuiEngineBridge` の公開メソッドはすべて `features/` から呼べる。
呼べるメソッドを絞るには `GuiEngineBridge` を分ける必要があり、それは監査の `F06` の ADR で決める。

`bridge/` から `features/` への 1 行を例外として残したので、二つのモジュールは互いに参照しあう。
Rust のクレートの中ではこの循環でもビルドできるが、どちらかを別のクレートへ分けるときの妨げになる。

## 参考文献

- [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md): GUI のアーキテクチャ、2 節と `I5`。
- [root ADR 0225](0225-module-responsibilities-and-layering.md): 3 節、5 節、6 節、「指示者が決める点」の 3、`I5`〜`I7`。
- モジュール責務監査: `docs/research/2026-12-21-module-responsibility-audit.md`（ブランチ `docs/module-responsibility-audit`、コミット `5b07fb0`）、指摘 `F04`、`F06`。
