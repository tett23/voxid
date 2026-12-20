# ADR 0053: 中間ノード削除時の自動エッジ再接続とコンテキストメニュー座標クランプ

Status: superseded-pending [{"part":"実装すること / 2. コンテキストメニュー座標のキャンバス内クランプ、不変条件 / I2、受けいれ条件 / A2、テスト設計 / adr0053_i2_clamp_context_menu_keeps_menu_inside_canvas、トレードオフ","by":["docs/adr/0206-node-editor-context-menu-flip-and-dynamic-height.md"],"kind":"replace"}]

## 文脈

voxid のノードエディタでは、利用者が直列または分岐した音声処理グラフから不要になった中間ノードを削除する場面が頻繁にある。現状では中間ノードを削除すると前後の信号線がすべて切断されるため、利用者は残ったノード同士を手動で再結線しなければならず、編集の手間が大きい。

さらに、ノードやエッジを右クリックして開くコンテキストメニューは、キャンバスの右端や下端の付近で開くとパネルの外側へはみ出す。はみ出した項目は見切れてクリックできなくなるため、利用者はキャンバスをパンしてから右クリックし直す必要がある。

加えて、エッジを選択した際にベジェ曲線の中点へ表示される赤いフローティング削除ボタン（`selected-edge-delete-btn`）が、右クリックコンテキストメニューと重なって操作を妨げる。削除手段はすでにコンテキストメニュー、ツールバー、およびキーボードショートカットに揃っているため、重複するフローティングボタンは廃止する必要がある。

そのため本 ADR では、中間ノード削除時の上流・下流エッジ自動再接続と 1 ステップの Undo 記録、キャンバス描画領域サイズに基づくコンテキストメニュー座標のクランプ、および `selected-edge-delete-btn` の廃止によるエッジ削除操作の統一を定める。

## 調査した事項

`.worktrees/adr-proposals` のコードベースを調査し、以下の事実を確認した。

- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L274-L293) の `delete_selected_graph_target` は、`GraphSelectionTarget::GraphNode(id)` に対して `bridge.remove_graph_node(&id)` を呼び出す。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2040-L2041) および [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs#L893-L908) の `remove_graph_node` は、対象ノードを `graph.nodes` から削除した上で、`graph.edges.retain(|e| e.from.node_id != node_id && e.to.node_id != node_id)` により対象ノードに接続する入出力エッジをすべて削除する。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L697-L722) のキャンバス右クリックハンドラは、ヒットしたエッジに対して `this.edge_context_menu = Some((edge.from, edge.to, lx.max(4.0), ly.max(4.0)))` を代入し、最小値 `4.0` のみを保証して右端・下端のクランプを行わない。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L919-L932) のノード右クリックハンドラは、`this.node_context_menu = Some((node_id_ctx.clone(), (mx - ox).max(4.0), (my - oy).max(4.0)))` を代入し、同様に右端・下端のクランプを行わない。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1061-L1097) の `edge_context_menu` 描画処理は幅 `140.0` px、 [node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1099-L1191) の `node_context_menu` 描画処理は幅 `150.0` px で描画される（なお [ADR 0051](0051-insert-node-on-edge-context-menu.md) では `edge-context-menu` への「Insert Node」セクション追加に伴う幅拡張が提案されている）。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L518-L527) の `bg_and_edges_canvas` ペイントコールバックでは、`bounds.origin` を `canvas_origin_cell.set((ox, oy))` へ保存しているが、`bounds.size`（幅・高さ）は `VoxidApp`（[app.rs](../../crates/voxid-gui/src/app.rs#L240)）に保存していない。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1016-L1059) では、エッジ選択時にベジェ曲線の中点へ赤いフローティング削除ボタン（`id("selected-edge-delete-btn")`）を描画している。一方でエッジの削除操作は、コンテキストメニューの `ctx-edge-delete`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1083-L1094)）、ツールバーの `delete-graph-sel`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L464)）、およびキーボードの `Delete`/`Backspace` キーからも実行できる。
- [ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)（`Status: proposed`）は `VoxidApp` への上限 `64` のグラフ Undo/Redo スタックを定義しているが、`crates/voxid-gui/src/` にはまだ未実装である。

## 実装すること

### 1. 中間ノード削除時の自動エッジ再接続

`delete_selected_graph_target` で `GraphSelectionTarget::GraphNode(id)` を削除するとき、対象ノードが `Input` または `Output` 以外の中間ノードであれば、削除と同時に上流・下流のエッジを自動再接続する。グラフ更新は純粋関数 `build_graph_after_node_delete_with_reconnect` で次期 `AudioGraphConfig` を構築し、`bridge.set_graph(next_graph)` を 1 回だけ呼んで原子的に適用する。

再接続は次の手順で行う。

1. 削除対象ノード `deleted_id` に入る入力エッジ群 `incoming`（`edge.to.node_id == deleted_id`）と、出る出力エッジ群 `outgoing`（`edge.from.node_id == deleted_id`）を収集する。
2. `deleted_id` のノードと、それに接続されていた元の入出力エッジをすべてグラフから削除する。
3. `incoming` と `outgoing` の全ペア `(in_edge, out_edge)` について、`from = in_edge.from`、`to = out_edge.to` とする候補エッジを作る。ただし、`from.node_id == to.node_id` となる自己ループ、および既存エッジまたは生成済みエッジと `(from, to)` が一致する重複エッジは追加しない。
4. 追加するエッジの `enabled` は `in_edge.enabled && out_edge.enabled` とし、上流・下流双方が有効な場合のみ有効状態を引き継ぐ。

`Input` / `Output` ノードを削除するとき、または `incoming` と `outgoing` のいずれかが空のときは、再接続エッジを追加せずにノードと接続エッジのみを削除する。`bridge.set_graph(next_graph)` がバリデーション失敗などで `Err` を返した場合は、元のグラフを変更せず `self.last_error` にエラーを設定する。

削除と再接続は 1 ステップのグラフ編集として扱う。`bridge.set_graph(next_graph)` が成功したときに限り、削除前の `AudioGraphConfig` スナップショットを 1 件だけ Undo 履歴（[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)）へ積み、Redo 履歴を空にする。失敗時は Undo 履歴を変更しない。

### 2. コンテキストメニュー座標のキャンバス内クランプ

`VoxidApp` に `canvas_bounds: Rc<Cell<(f32, f32)>>`（初期値 `(0.0, 0.0)`）を追加し、`bg_and_edges_canvas` の描画時に `bounds.size.width` と `bounds.size.height` を書き込む。これにより右クリックハンドラが最新のキャンバス描画領域サイズを参照できるようにする。

`node_context_menu` および `edge_context_menu` を開くときは、純粋関数 `clamp_context_menu_position` で座標 `(mx - ox, my - oy)` をクランプする。幅 `menu_w` は推定メニュー幅（例: `196.0` px）とし、高さ `menu_h` はメニュー内の項目数に応じた推定高さ（パディングとギャップを含む）とする。

クランプ範囲は次の式で定める。

- `x` は `[4.0, (canvas_w - menu_w - 4.0).max(4.0)]`
- `y` は `[4.0, (canvas_h - menu_h - 4.0).max(4.0)]`

キャンバス幅または高さがメニューサイズより小さい場合でも、上限に `.max(4.0)` を取ることで下限 `4.0` を下回らず、メニューの左上角がキャンバス内に留まる。

### 3. エッジ選択時のフローティング削除ボタン廃止

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1016-L1059) にあるエッジ選択時の赤いフローティング削除ボタン（`selected-edge-delete-btn`）の描画処理を削除する。右クリックコンテキストメニューとの重なりを解消するためである。

エッジの削除経路は、コンテキストメニューの `Delete Edge`（`ctx-edge-delete`）、ツールバーの `Delete` ボタン（`delete-graph-sel`）、および `Delete`/`Backspace` キーの 3 経路に統一する。

## 実装しないこと

- 複数ポート間の意味的な自動対応付け（例: `Splitter` や `Mixer` 削除時にポート名やインデックスで接続先を絞り込むヒューリスティック）。全入力×全出力の直積を基本とし、不要な配線は利用者が削除する。
- GPUI の実レイアウト計測結果を用いた次フレームでのメニュー座標再配置（推定サイズによる開く瞬間のクランプで十分であり、チラつきを防ぐ）。
- チャンネルリスト側の `channel_context_menu` の座標クランプ（本 ADR はノードエディタのキャンバスを対象とする）。

## 型とデータ構造

既存の永続データ型への変更はない。`VoxidApp` にキャンバスサイズ保持用フィールドを追加し、[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) に純粋関数を追加する。

```rust
/// VoxidApp に追加するフィールド（初期値 (0.0, 0.0)）
pub(crate) canvas_bounds: Rc<Cell<(f32, f32)>>,

/// 中間ノード削除と上流・下流エッジ再接続を適用した AudioGraphConfig を返す純粋関数。
pub fn build_graph_after_node_delete_with_reconnect(
    graph: &AudioGraphConfig,
    node_id: &str,
) -> Result<AudioGraphConfig, String>;

/// コンテキストメニュー座標をキャンバス領域内にクランプする純粋関数。
pub fn clamp_context_menu_position(
    raw_x: f32,
    raw_y: f32,
    canvas_w: f32,
    canvas_h: f32,
    menu_w: f32,
    menu_h: f32,
) -> (f32, f32);
```

## 不変条件

- `I1`: 中間ノード（`Input` / `Output` 以外）の削除が成功すると、削除対象ノードとそれに接続していた元の入出力エッジはすべて存在せず、元の入力元 `from`（`edge.to.node_id == deleted_id`）と出力先 `to`（`edge.from.node_id == deleted_id`）のすべての有効なペア（自己ループ `from.node_id == to.node_id` と重複を除く）が `enabled = in_edge.enabled && out_edge.enabled` を引き継いで再接続され、操作前の `AudioGraphConfig` が Undo 履歴（[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)）へ 1 ステップとして記録される。
- `I2`: `clamp_context_menu_position` が返すコンテキストメニュー座標 `(x, y)` は、任意の入力座標 `(raw_x, raw_y)`、キャンバスサイズ `(canvas_w, canvas_h)`、メニューサイズ `(menu_w, menu_h)` に対して常に `4.0 <= x <= (canvas_w - menu_w - 4.0).max(4.0)` かつ `4.0 <= y <= (canvas_h - menu_h - 4.0).max(4.0)` を満たし、メニューがキャンバス領域内に収まる。
- `I3`: エッジ選択時に `selected-edge-delete-btn` を描画せず、エッジの削除はコンテキストメニューの `Delete Edge`・ツールバーの `Delete` ボタン・`Delete`/`Backspace` キーから実行できる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Mic -> EQ -> Output` の `EQ` を削除（両エッジ `enabled: true`） | `EQ` と元の 2 エッジが消え、`Mic -> Output`（`enabled: true`）が 1 本生成され、Undo 履歴に 1 件積まれる | `I1` |
| `Mic -> EQ -> Output` で入力側 `enabled: false`、出力側 `enabled: true` の `EQ` を削除 | `Mic -> Output` が `enabled: false` で再接続される | `I1` |
| `Mic -> EQ -> Output` で既にバイパス直結エッジ `Mic -> Output` がある状態で `EQ` を削除 | 重複する `Mic -> Output` は追加されず、既存エッジ 1 本のみが残る | `I1` |
| `EQ` の上流のみ存在し下流がない状態で `EQ` を削除 | 再接続エッジは生成されず、`EQ` と上流エッジのみが消える | `I1` |
| キャンバス `800x600`、メニュー `196x140` に対して右クリック座標 `(780.0, 580.0)` をクランプ | `(600.0, 456.0)` が返り、メニューがキャンバス右端・下端から `4.0` px 内側に収まる | `I2` |
| キャンバス `800x600`、メニュー `196x140` に対して負の座標 `(-10.0, -5.0)` をクランプ | `(4.0, 4.0)` が返り、左端・上端から `4.0` px 内側に収まる | `I2` |
| キャンバス `150x100`（メニュー `196x140` より小さい）に対して `(50.0, 50.0)` をクランプ | `(4.0, 4.0)` が返り、上限と下限の逆転を起こさない | `I2` |
| エッジ `Mic -> Output` を選択した状態でノードエディタを描画 | `selected-edge-delete-btn` が存在せず、右クリックメニュー・ツールバー・`Delete`/`Backspace` で削除できる | `I3` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで、`build_graph_after_node_delete_with_reconnect` による中間ノード削除時の自動再接続、`enabled` 継承、重複・自己ループ抑止、片側未接続時の非再接続が検証される。
- `A2`: `crates/voxid-gui` のユニットテストで、`clamp_context_menu_position` による右下端クランプ、左上端クランプ、極小キャンバス時の非逆転が検証される。
- `A3`: 中間ノード削除・再接続が Undo 履歴の 1 ステップとして記録され（または [ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) 連携経路がテストされ）、`cargo test -p voxid-gui` がパスする。
- `A4`: ノードエディタでエッジを選択しても `selected-edge-delete-btn` が表示されず、コンテキストメニューの `Delete Edge`・ツールバーの `Delete` ボタン・`Delete`/`Backspace` キーでエッジを削除できる。

## テスト設計

- `adr0053_i1_delete_intermediate_node_reconnects_edges`: `Mic -> EQ -> Output` の `EQ` を削除し、`EQ` と元エッジが消えて `Mic -> Output` が `enabled: true` で再接続されることを検証する。
- `adr0053_i1_delete_node_preserves_disabled_edge_state`: 上流エッジ `enabled: false`・下流エッジ `enabled: true` の中間ノードを削除し、再接続エッジが `enabled: false` になることを検証する。
- `adr0053_i1_delete_node_skips_duplicate_and_self_loop_edges`: 既存の直結エッジがある場合に重複エッジを作らないこと、および同一ノードへ戻る自己ループを作らないことを検証する。
- `adr0053_i1_delete_node_records_single_undo_step`: 中間ノード削除が成功したときに Undo 履歴へ操作前スナップショットが 1 件積まれ、1 回の Undo でノードと元の 2 本のエッジが復元されることを検証する。
- `adr0053_i2_clamp_context_menu_keeps_menu_inside_canvas`: 右下端付近・負座標・極小キャンバスの各境界入力で `clamp_context_menu_position` が期待座標を返すことを検証する。
- `adr0053_i3_selected_edge_hides_floating_delete_button`（手動 UI 確認およびコード検査）: `crates/voxid-gui/src/node_editor.rs` に `selected-edge-delete-btn` が存在しないこと、およびエッジ選択時に赤いフローティング削除ボタンが出ず `Delete Edge`・`Delete` ボタン・`Delete`/`Backspace` キーで削除できることを確認する。

## トレードオフ

中間ノード削除時の再接続を `bridge.remove_graph_node` と `bridge.add_graph_edge` の複数回呼び出しで実装すると、呼び出しごとに設定保存と音声エンジン再コンパイルが走り、途中で失敗した際に切断された中間状態が残る上、Undo 履歴も複数ステップに分割される。純粋関数で `AudioGraphConfig` を一括変換してから `bridge.set_graph` を 1 回だけ呼ぶ方式は、再コンパイルを 1 回に抑え、失敗時の完全なロールバックと Undo 履歴の 1 ステップ化を保証する。

コンテキストメニューの座標クランプでは、実描画後の GPUI レイアウトサイズを取得して次フレームで位置補正する方式も考えられるが、開いた直後の 1 フレームだけメニューがはみ出してチラつく問題がある。推定幅（`196.0` px）と項目数に基づく推定高さを使って開く瞬間にクランプする方式は、初期フレームから確実にキャンバス内へ収められる。メニュー項目数が大きく変わる場合は推定高さの定数を更新する必要があるが、項目数はコード上で静的に決まるため保守コストは小さい。

## 参考文献

なし
