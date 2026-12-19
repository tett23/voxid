# ADR 0136: ノードエディタでのグループ名インライン変更

Status: superseded [{"part":"グループ名確定時の即時保存 (save_config_now)","by":["docs/adr/0158-declarative-state-reconciler-architecture.md"],"kind":"supplement"}]

## 文脈

ノードエディタではグループを作成および削除できるものの、グループ名 `NodeGroupConfig.name` を GUI から変更する導線が実装されていない。
`VoxidApp` にはグループ名のインライン編集状態を保持する `group_rename_input` フィールドが定義されているが、読み書きする処理が存在せずコンパイラ警告の対象になっている。

そこで本 ADR では、ノードエディタのグループフレームとコンテキストメニューからインライン入力を起動し、確定時に Undo および Redo と設定永続化を伴ってグループ名を更新する仕様を定める。

## 調査した事項

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1234) および [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1837-L3933) を調査し、以下の事実を確認した。

- **`group_rename_input` の未接続状態**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1234) に `pub(crate) group_rename_input: Option<(String, String, gpui::FocusHandle)>` が定義されており、[1585 行目](../../crates/voxid-gui/src/app.rs#L1585) で `None` に初期化されている。しかし他の箇所からの参照がなく、表示、キー入力処理、確定、取消のいずれも未実装である。
- **グループタイトルとフレームの描画**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L3393-L3465) で `node-group-frame-{id}` を描画しており、ヘッダは [render_endpoint_header](../../crates/voxid-gui/src/node_editor.rs#L1837-L1951) により `group-title-{id}` として描画される。現在 `node-group-frame-{id}` の左クリックハンドラにはダブルクリック判定（`ev.click_count >= 2`）がない。
- **グループコンテキストメニューの構成**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L3877-L3933) の `group-context-menu` には `ctx-group-edit`、`ctx-group-enable`、`ctx-group-ungroup` の 3 項目のみが並び、名前変更の項目がない。またメニュー高さ定数 `GROUP_CONTEXT_MENU_HEIGHT` は [141 行目](../../crates/voxid-gui/src/node_editor.rs#L141) で `112.0` に固定されている。
- **既存のグループ名変更ヘルパと永続化**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2639-L2652) に `rename_node_group_with_undo` が定義されており、内部で [apply_graph_mutation_with_undo](../../crates/voxid-gui/src/node_editor.rs#L2408-L2434) を呼んで `bridge.set_graph` による `config.toml` 永続化と `graph_undo_stack` へのスナップショット記録を行う。ただし `rename_node_group_with_undo` はトリム後が空文字のときに `last_error` を設定せず `false` を返すのみであり、名称未変更時のスナップショット抑止も行っていない。
- **既存のインラインリネームの扱い**: サイドバーのチャンネルとチャンネルグループは [commit_inline_rename](../../crates/voxid-gui/src/app.rs#L3699-L3735) で空文字を `last_error` により拒否し、[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L619-L629) の `rename_group` を用いる。また [is_text_input_focused](../../crates/voxid-gui/src/app.rs#L4281-L4287) はテキスト入力中のショートカット抑止に用いられるが、現状 `group_rename_input` を含んでいない。

## 実装すること

`group_rename_input` をノードエディタのグループ名インライン編集に接続し、起動、入力処理、確定、取消、Undo および Redo、永続化を一貫して実装する。

### 起動導線

`node-group-frame-{id}` またはグループヘッダ `group-title-{id}` への左ボタンダブルクリック（`ev.click_count >= 2`）でインライングループ名変更を開始する。
右クリックで開く `group-context-menu` には **`Rename Group`**（`ctx-group-rename`）を追加し、クリック時に `group_context_menu` を閉じてインライングループ名変更を開始する。
項目追加に伴い `GROUP_CONTEXT_MENU_HEIGHT` を 4 項目が収まる高さに更新する。

インライングループ名変更を開始するメソッドは、対象グループの現在名 `group.name` をバッファ初期値に設定し、`FocusHandle` を生成してフォーカスを移した上で `group_rename_input` に `Some((group_id, buffer, focus_handle))` を格納する。
なお、開始時に存在しないグループ ID が指定された場合は `group_rename_input` を設定しない。

### インライン入力の確定と取消

`group_rename_input` が `Some((group_id, buffer, focus_handle))` の間、`render_endpoint_header` は `group-title-{id}` の位置にフォーカス追跡付きのインライン入力表示を描画し、テキスト入力中は `is_text_input_focused` が `true` を返すようにする。
キー入力ハンドラは `handle_inline_rename_key_down` と同じ規約に従い、通常文字およびスペースの入力と `Backspace` による末尾削除で `buffer` を更新する。

- **`Enter` 確定**: `buffer` の前後空白をトリムし、空文字列になった場合は `last_error` に空名拒否メッセージを設定し、`graph` を変更せず `group_rename_input` を開いたまま保持する。トリム後の文字列が元の `group.name` と同一である場合は `graph` を変更せず、`graph_undo_stack` にも積まず、`group_rename_input` を `None` に戻す。トリム後の文字列が元の `group.name` と異なる場合は、1 回の Undo スナップショットを積んで `NodeGroupConfig.name` を更新し、`config.toml` へ永続化して `group_rename_input` を `None` かつ `last_error` を `None` に戻す。
- **`Escape` 取消**: `graph` を変更せず `group_rename_input` を `None` に戻す。

この実装により `group_rename_input` が読み書きされ、未使用フィールドに関するコンパイラ警告を解消する。

## 実装しないこと

- ノード単体タイトル（`card-title-{id}`）のダブルクリックによるインラインリネームの追加。
- インライン入力中のカーソル移動、範囲選択、IME プリエディット対応。
- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L32-L43) の `NodeGroupConfig` フィールド構成および `config.toml` スキーマの変更。
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L619-L629) のミキサー用 `ChannelGroup` 向け `rename_group` 関数の変更。

## 型とデータ構造

既存の [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1234) の `group_rename_input` フィールドおよび [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L32-L43) の `NodeGroupConfig` 型をそのまま使用する。

- `group_rename_input: Option<(String, String, gpui::FocusHandle)>`: 第 1 要素にグループ ID、第 2 要素に編集バッファ、第 3 要素にフォーカスハンドルを保持する。
- `NodeGroupConfig.name: String`: グループの表示名を保持し、確定時にトリム済み文字列で更新される。

## 不変条件

- `I1`: `node-group-frame-{id}` または `group-title-{id}` への `ev.click_count >= 2` の左クリック、あるいは `group-context-menu` の `ctx-group-rename` クリックにより、`group_rename_input` は `Some((id, group.name, _))` となり、`ctx-group-rename` 経路では `group_context_menu` が `None` になる。
- `I2`: `group_rename_input` が `Some` の状態で `Enter` 確定するとき、トリム後の文字列が空であれば `last_error` が `Some` になり、`AudioGraphConfig` と `graph_undo_stack` は変化しない。
- `I3`: `group_rename_input` が `Some` の状態で `Enter` 確定するとき、トリム後の文字列が非空かつ元の `group.name` と異なるならば、`NodeGroupConfig.name` がトリム後の文字列に更新され、`config.toml` に永続化され、`graph_undo_stack` に 1 件のスナップショットが積まれて単一操作で Undo および Redo でき、`group_rename_input` は `None` になる。
- `I4`: `group_rename_input` が `Some` の状態で `Enter` 確定するとき、トリム後の文字列が元の `group.name` と一致するならば、`graph_undo_stack` は増加せず `group_rename_input` は `None` になる。
- `I5`: `group_rename_input` が `Some` の状態で `Escape` を押下するとき、`AudioGraphConfig` と `graph_undo_stack` は変化せず `group_rename_input` は `None` になる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `node-group-frame-grp-1` へ `click_count: 2` の左クリック | `group_rename_input` が `grp-1` と現在名で開始する | `I1` |
| `ctx-group-rename` クリック | `group_context_menu` が `None` になり、`group_rename_input` が開始する | `I1` |
| 編集バッファが空文字列または `"   "` のまま `Enter` | `last_error` が `Some` になり、`graph` と `graph_undo_stack` が不変のまま編集を継続する | `I2` |
| 編集バッファ `"  Vocals  "` で `Enter`（元名 `"Group 1"`） | `group.name` が `"Vocals"` に更新され永続化され、Undo で `"Group 1"` に、Redo で `"Vocals"` に戻る | `I3` |
| 編集バッファ `"Group 1"`（未変更）で `Enter` | `graph_undo_stack` が増えず、`group_rename_input` が `None` になる | `I4` |
| 編集バッファ `"Renamed"` のまま `Escape` | `group.name` と `graph_undo_stack` が不変で、`group_rename_input` が `None` になる | `I5` |

## 受けいれ条件

- `A1`: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) のテストで、`node-group-frame-{id}` ダブルクリック開始、`ctx-group-rename` 開始、`Enter` 確定と単一ステップ Undo/Redo、空および空白のみの名前の拒否、`Escape` 取消がすべてスキップなしでパスする。
- `A2`: `cargo check -p voxid-gui --tests` および `cargo test -p voxid-gui adr0136_` で `group_rename_input` に起因する未使用警告が出ず、対象テストがすべてパスする。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、不変条件および受けいれ条件の番号を接頭辞に含める。

- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) のテストモジュールに以下のテストを追加する。
  - `adr0136_i1_a1_double_click_group_frame_starts_inline_rename`: `node-group-frame-{id}`（および `group-title-{id}`）への `click_count: 2` の左クリックで `group_rename_input` が現在の `group.name` を初期値として開始することを検証する。
  - `adr0136_i1_a1_context_menu_rename_group_closes_menu_and_starts_rename`: 右クリックで `group-context-menu` を開き、`ctx-group-rename` をクリックするとメニューが閉じて `group_rename_input` が開始することを検証する。
  - `adr0136_i3_a1_enter_commits_trimmed_name_persists_and_supports_undo_redo`: バッファを編集して `Enter` で確定するとトリム済み名称で `NodeGroupConfig.name` が更新され、永続化され、1 回の Undo で元の名称に戻り 1 回の Redo で新名称へ戻ることを検証する。
  - `adr0136_i2_a1_enter_rejects_empty_and_whitespace_name_with_error`: 空文字および空白のみのバッファで `Enter` を押下すると `last_error` が設定され、`graph` と `graph_undo_stack` が変化しないことを検証する。
  - `adr0136_i4_i5_a1_escape_cancels_and_unchanged_enter_skips_undo`: `Escape` で `graph` を変更せずキャンセルすること、および未変更名の `Enter` 確定で `graph_undo_stack` が増えないことを検証する。

## トレードオフ

既存の `AudioGraphConfig` 永続化経路である `apply_graph_mutation_with_undo` を利用するため、名称変更以外のグラフ操作と同じ Undo スタックと `config.toml` 保存処理を共有できる。
一方で、空白のみや空文字の拒否時には `last_error` の設定と `group_rename_input` の維持が必要なため、既存の `rename_node_group_with_undo` をそのまま呼ぶのではなく、コミット専用のバリデーションと未変更時スキップを前置する。

## 参考文献

なし
