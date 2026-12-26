# ADR 0104: グループおよびグループ内ノードの OFF 自動バイパス化とグループ内 BYP ボタン削除

Status: superseded {"changes":[{"part":"直列グループ枠の ON/OFF 表示と BYP 非表示","by":["docs/adr/0269-group-port-divider-bypass-and-inactive-edges.md"],"kind":"replace"}]}

## 文脈

現行のノードエディタ（[ADR 0061](0061-node-editor-node-grouping-and-arity.md)、[ADR 0091](0091-node-editor-empty-group-button.md)、および [ADR 0101](0101-node-editor-share-node-group-edge-code.md)）では、グループ枠のヘッダおよびグループ内に所属するメンバーノードのそれぞれに `ON`/`OFF` と `BYP` の 2 種類のトグルボタンが並んでいる。
音声処理エンジン（`CompiledAudioGraph`）側では、`OFF`（`enabled == false`）を出力の無音化、`BYP`（`bypass == true`）を入力信号の素通りとして区別している。

しかし、グループやグループ内のエフェクトノードを `OFF` にしたときに音そのものが無音で止まる挙動は、「エフェクトを切ったら素の音が通る」という利用者の直感と食い違う。
さらに、`OFF` と `BYP` が常に並んで表示されるため、グループ内では実質的に使わない無音停止用のスイッチとバイパス用のスイッチを毎回見分ける手間が生じる。

そこで本 ADR では、グループおよびグループに所属するメンバーノードが `OFF`（`enabled == false`）のときに無音化ではなく入力信号を自動的にバイパス（素通り）する実行仕様へ変更し、グループおよびグループ内ノードの UI から `BYP` 操作を取り除く設計を定める。

## 調査した事項

`main`（コミット `bf7d054`）の [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs)、[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)、および [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) を調査し、以下の事実を確認した。

- `NodeGroupConfig`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L31-L43)）は `enabled: bool`（既定値 `true`）と `#[serde(default)] pub bypass: bool`（既定値 `false`）を持ち、`GraphNodeConfig`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs#L134-L149)）も `enabled: bool` と `#[serde(default)] pub bypass: bool` を持つ。
- `CompiledAudioGraph::process_block` の `CompiledStep::Group(g_idx)`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1545-L1619)）は、空グループ（`member_len == 0`）で `!group_enabled` のとき出力バッファを `[0.0, 0.0]` で埋め、`group_enabled` のとき `group_bypass` の値にかかわらず `self.scratch` の入力合計をグループ出力へコピーする。
- 非空グループの `CompiledStep::Group(g_idx)`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1571-L1618)）は、`!group_enabled` のとき全メンバーおよびグループ出力を `[0.0, 0.0]` で無音化し、`group_bypass` のとき `self.scratch` をグループ出力へ直接コピーする。
- 非空グループの通常実行ループ（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1590-L1618)）は、メンバーノードが `!self.nodes[m_idx].enabled` のとき `halted = true` を立てて当該ノード以降の下流ノードとグループ出力をすべて `[0.0, 0.0]` で無音化し、`enabled == true` かつ `bypass == true` のときだけ `process_compiled_node` 内の各 DSP 分岐で入力を素通りさせる。
- グループ外の単独ノードを実行する `process_compiled_node`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1702-L1735)）は、`!node.enabled` で `[0.0, 0.0]` を出力し、`node.bypass` で入力をそのまま出力へコピーする。
- `render_endpoint_header`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1011-L1105)）は、`EndpointDragTarget::Node(id)` に対して `card-en-{id}` と `card-byp-{id}` を、`EndpointDragTarget::Group(id)` に対して `group-en-{id}`、`group-byp-{id}`、および `group-ungroup-{id}` を常に描画している。
- ノードカード描画ループ（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2473)）は `is_node_in_any_group(&node.id, &graph.node_groups)` で `in_group` を算出してポート表示の切り替えには使っているが、ヘッダ描画呼び出し（[2602〜2608 行目](../../crates/voxid-gui/src/node_editor.rs#L2602-L2608)）には `in_group` を渡していない。
- カードヘッダ以外にも、ノード右クリックメニューの `ctx-node-bypass`（[2775〜2789 行目](../../crates/voxid-gui/src/node_editor.rs#L2775-L2789)）、インラインパラメータパネルの `inline-node-byp`（[2957〜2966 行目](../../crates/voxid-gui/src/node_editor.rs#L2957-L2966)）、および右インスペクタの `node-byp`（[3054〜3065 行目](../../crates/voxid-gui/src/node_editor.rs#L3054-L3065)）にノードのバイパス操作が存在する。
- グループ枠の最小幅定数 `GROUP_MIN_WIDTH`（[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L55-L56)）は `260.0` px に設定され、`compute_group_bounds`（[162〜197 行目](../../crates/voxid-gui/src/node_editor.rs#L162-L197)）が空グループと非空グループの双方で最小幅 `260.0` px を適用している。

## 実装すること

### 1. グループおよびグループ内ノードの `OFF` 自動バイパス実行

`CompiledAudioGraph::process_block` の `CompiledStep::Group(g_idx)` を変更し、グループおよびグループ内メンバーノードが `OFF`（`enabled == false`）のときは無音出力ではなく入力信号をそのまま素通りさせる。
具体的な分岐は次のとおりとする。

- **空グループ（`member_len == 0`）**: `group.enabled` および `group.bypass` の値にかかわらず、グループ `in` の入力合計（未接続時は `[0.0, 0.0]`）を `sanitize_sample` してグループ `out` へそのまま出力する。
- **非空グループ全体が `OFF` または `BYP`（`!group.enabled || group.bypass`）**: 内部ノードの DSP 処理を飛ばし、グループ `in` の入力合計を `sanitize_sample` してグループ `out` へ直接コピーする。内部ノードの `output_buffer` は `[0.0, 0.0]` で埋めるが、グループ出口および後続ノードへは入力信号がそのまま伝播する。
- **非空グループの通常実行（`group.enabled && !group.bypass`）**: メンバーノードを `member_indices` の先頭から順に処理し、あるメンバーノードが `!node.enabled || node.bypass` のときは下流停止（`halted`）を行わず、現在の `self.scratch`（前段からの信号）を `sanitize_sample` して `self.nodes[m_idx].output_buffer` と `self.scratch` にそのまま引き継ぎ、後続のメンバーノードへ渡す。

グループに所属しない単独ノード（`CompiledStep::Node(n_idx)`）については、従来の `enabled == false` で無音、`bypass == true` で素通りとする動作を変えない。

### 2. `bypass` フィールドの後方互換性維持

`crates/voxid/src/graph.rs` の `NodeGroupConfig::bypass` および `GraphNodeConfig::bypass` フィールドは `#[serde(default)]` 付きのまま保持し、既存の `config.toml` を変更なしで読み込める後方互換性を維持する。
旧設定ファイルに `bypass = true` が記録されていた場合でも、`CompiledAudioGraph` が `!enabled || bypass` を素通りとして評価するため、従来のバイパス意図を損なわずそのまま素通りとして動作する。

### 3. グループおよびグループ内ノード UI からの `BYP` ボタン削除

`crates/voxid-gui/src/node_editor.rs` の `render_endpoint_header` に `show_bypass: bool` を追加し、グループヘッダ（`group-byp-{id}`）およびグループ所属中ノードのカードヘッダ（`card-byp-{id}`）では `BYP` ボタンを生成しない。
グループに所属していない素のノード（`!in_group`）では従来どおり `card-byp-{id}` を描画し、`ON`/`OFF` と `BYP` の双方を操作できる状態を保つ。

カードヘッダ以外のノード操作 UI についても、グループ所属有無の判定 `is_node_in_any_group(&node.id, &graph.node_groups)` に合わせて整合を取る。
具体的には、グループに所属するノードに対しては、インラインパラメータパネルの `inline-node-byp`、右インスペクタの `node-byp`、およびノード右クリックコンテキストメニューの `ctx-node-bypass` を表示しない。
ノードが `Remove from Group`、`Ungroup`、またはグループ削除によってグループ外へ出た場合は、次回描画で `in_group` が `false` となり、これらの `BYP` 操作が再び表示される。

グループ枠の最小幅 `GROUP_MIN_WIDTH`（`260.0` px）および `compute_group_bounds` の幅計算は変更せず維持し、グループ名が長い場合の省略表示と `ON`/`OFF` および `Ungroup` ボタンの視認性を保つ。

### 4. `ADR 0061` および `ADR 0091` からの部分置換と仕様書の更新

本 ADR は [ADR 0061](0061-node-editor-node-grouping-and-arity.md) および [ADR 0091](0091-node-editor-empty-group-button.md) の以下の決定を部分置換（`superseded`）する。

- [ADR 0061](0061-node-editor-node-grouping-and-arity.md) の「グループ全体が `OFF` の無音化」「グループ内の任意ノードが `OFF` のときの下流停止と無音化」「グループ枠上への `BYP` トグル表示」を廃止し、`OFF` 時の自動バイパスおよびグループ枠上の `BYP` 非表示へ置き換える。
- [ADR 0091](0091-node-editor-empty-group-button.md) の「空グループおよび非空グループが `enabled == false` のときの無音化」「通常実行時に内部ノードが `enabled == false` のときの下流およびグループ `out` の無音化」を廃止し、いずれも素通り動作へ置き換える。

本 ADR の実装と同じ変更で、`docs/specifications.md` のグループ実行仕様およびノードエディタ UI の説明を更新し、本 ADR へのリンクを添える。

## 実装しないこと

- グループに所属しない素のノードにおける `OFF` 無音動作および `BYP` ボタンの廃止。
- `NodeGroupConfig::bypass` および `GraphNodeConfig::bypass` フィールドの削除や TOML スキーマの破壊的変更。
- `GROUP_MIN_WIDTH`（`260.0` px）およびグループ枠パディング定数の変更。

## 型とデータ構造

永続化される設定型（`NodeGroupConfig` および `GraphNodeConfig`）の定義は変更しない。
[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `render_endpoint_header` の引数に `show_bypass: bool` を追加し、呼び出し元からバイパスボタンの表示可否を制御する。

```rust
fn render_endpoint_header(
    &self,
    target: EndpointDragTarget,
    title: String,
    enabled: bool,
    bypass: bool,
    show_bypass: bool,
    cx: &mut Context<Self>,
) -> gpui::Div
```

呼び出し元のグループ枠描画では `show_bypass = false` を渡し、ノードカード描画では `show_bypass = !in_group` を渡す。

## 不変条件

- `I1`: `CompiledAudioGraph::process_block` は、空グループ（`node_ids.is_empty()`）の `in` 入力を `group.enabled` と `group.bypass` の値にかかわらずグループ `out` へゼロアロケーションで素通りさせる。
- `I2`: `CompiledAudioGraph::process_block` は、非空グループが `enabled == false` または `bypass == true` のときグループ `in` の入力を内部ノードを飛ばしてグループ `out` へ素通りさせ、通常実行中にメンバーノードが `enabled == false` または `bypass == true` のときそのノードの入力を下流メンバーとグループ `out` へそのまま素通りさせる。
- `I3`: `CompiledAudioGraph::process_block` は、どのグループにも所属しない単独ノードが `enabled == false` のとき `[0.0, 0.0]` を出力し、`bypass == true` かつ `enabled == true` のとき入力を素通りさせる。
- `I4`: ノードエディタ UI は、グループ枠ヘッダに `group-byp-{id}` を描画せず、グループ所属ノード（`is_node_in_any_group == true`）に対して `card-byp-{id}`、`inline-node-byp`、`node-byp`、および `ctx-node-bypass` を描画しない一方、グループ未所属ノード（`is_node_in_any_group == false`）にはこれらを描画する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空グループ（`node_ids: []`）を `enabled = false` で処理し `in` に非ゼロ信号を入力 | `out` に同じ信号がそのまま出力される | `I1` |
| 非空グループ `[GainPan(+6 dB)]` を `enabled = false, bypass = false` で処理 | `GainPan` の増幅は適用されず、入力信号がグループ `out` へ素通りする | `I2` |
| 旧 `config.toml` 由来の非空グループを `enabled = true, bypass = true` で処理 | 後方互換により入力信号がグループ `out` へ素通りする | `I2` |
| グループ `[GainPan(+6 dB), GainPan(-6 dB)]` で先頭ノードのみ `enabled = false` として処理 | 先頭ノードのみ素通りし、2 段目の `-6 dB` が適用されてグループ `out` へ出力される | `I2` |
| グループ外の単独 `GainPan(+6 dB)` を `enabled = false` で処理 | 出力が `[0.0, 0.0]` になる | `I3` |
| グループ枠とグループ所属中の `GainPan` ノードを描画 | `group-byp-*`、`card-byp-*`、`inline-node-byp`、`node-byp`、および `ctx-node-bypass` が存在しない | `I4` |
| グループ未所属の `GainPan`（および `Remove from Group` 後のノード）を描画 | `card-byp-*` を含むノード用の `BYP` 操作が表示される | `I4` |

## 受けいれ条件

- `A1`: `crates/voxid` のユニットテストで、空グループ `OFF` の素通り、非空グループ `OFF` および旧互換 `bypass = true` の素通り、グループ内メンバーノード `OFF` 時の当該ノードのみ素通りと下流処理継続、およびグループ外ノード `OFF` 時の無音維持がゼロアロケーションで検証される。
- `A2`: `crates/voxid-gui` のテストで、グループ枠に `group-byp-{id}` が描画されないこと、グループ所属ノードで `card-byp-{id}`、`inline-node-byp`、`node-byp`、および `ctx-node-bypass` が非表示になり、グループ解除後に再表示されることが検証される。
- `A3`: `docs/specifications.md` に本 ADR の変更が反映され、`ADR 0061` および `ADR 0091` のステータス行に本 ADR による部分置換が記録される。
- `A4`: `cargo test -p voxid -p voxid-gui` がパスする。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、不変条件および受けいれ条件の番号を接頭辞に含める。

- `crates/voxid/tests/` に `adr0104_i1_a1_empty_group_off_bypasses`、`adr0104_i2_a1_group_and_member_off_bypass_with_legacy_compat`、および `adr0104_i3_a1_standalone_node_off_remains_muted` を追加し、`CompiledAudioGraph` の各条件とゼロアロケーションを検証する。
- `crates/voxid-gui/tests/` に `adr0104_i4_a2_hide_byp_in_group_and_restore_on_ungroup` を追加し、GPUI ヘッドレステストでグループ枠とグループ所属ノードの `BYP` 非表示およびグループ解除後の再表示を検証する。
- 既存の `crates/voxid/tests/adr0091_node_grouping.rs` に含まれる「グループ `OFF` または空グループ `OFF` が無音になる」ことを検証する既存アサーションは、本 ADR の実装時に本 ADR の仕様へ更新する。

## トレードオフ

グループおよびグループ内ノードの `OFF` を自動バイパスに統一すると、グループ単位やグループ内ノード単体で即座に無音ミュートしたい場面では、グループ外の `Output` やミキサーチャンネル、または前段の素のノードの `OFF` を使う必要がある。
一方で、グループはエフェクトチェインをまとめる用途が中心であり、「処理の `OFF` ＝エフェクトを通さず素通り」に揃えることで、`OFF` と `BYP` の意味の重複と UI 上のボタン数を減らし、操作を単純化できる。

また、`NodeGroupConfig::bypass` と `GraphNodeConfig::bypass` のフィールドを残すことで内部状態に旧フィールドが維持されるが、既存の `config.toml` を読み込んだときの後方互換性を壊さずに移行できる利点を優先した。

## 参考文献

- [ADR 0061: ノードエディタのノードグループ化と arity 検証および一括制御](0061-node-editor-node-grouping-and-arity.md)
- [ADR 0091: ノードエディタの空グループ作成ボタンと縦積み直列実行およびグループ IN/OUT ポート](0091-node-editor-empty-group-button.md)
- [ADR 0101: ノードエディタの素のノード、グループ、およびエッジの共通化](0101-node-editor-share-node-group-edge-code.md)
