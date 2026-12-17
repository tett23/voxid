# ADR 0046: 右ペインの Voice Conversion パネル独立と左インスペクタの責務分離

Status: accepted-pending

## 文脈

[ADR 0038](0038-voice-conversion-engine-and-profile-management.md) により、Voxid は `VoiceConversion` ノードの調整モード（`Manual`、`Sampled`、`LiveDynamic`）、`Pitch`・`Formant`・`Width`・`Mix` パラメータ、およびキャリブレーション操作を備えた。しかし、現在の GUI では `VoiceConversion` ノードを選択した際の調整 UI が左サイドバー下部のインスペクタに表示されており、入出力デバイス・グループ管理の領域に声変換設定が混在している。

一方、右ペインには声変換に直結する `Voice Profiles` と `Conversion Pipeline` が配置されている。そのため、声変換パラメータの編集 UI も右ペインの `Voice Profiles` 直下へ移し、左サイドバー下部のインスペクタは入出力デバイスおよびグループの管理に専念させる必要がある。

あわせて、[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) で導入するノードエディタ内のインラインパラメータパネルでも `VoiceConversion` パラメータを編集できる構成を維持し、右ペインを閉じた状態での操作性も損なわないようにする。

## 調査した事項

`.worktrees/adr-proposals` の `crates/voxid-gui/src/` を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L3003-L3020) の左サイドバー（幅 `330 px`）は最下部に `self.render_inspector(cx)`（[app.rs](../../crates/voxid-gui/src/app.rs#L3019)）を配置している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4442-L4453) の `render_inspector` は `self.state.graph_selection` が `Some(graph_target)` の場合に `self.render_graph_inspector(graph_target, cx)` を描画し、`None` の場合のみ `self.state.selected_target` に基づいて入出力デバイス・グループ（`SelectionTarget::Channel` / `Group` 等）のインスペクタを描画する（[app.rs](../../crates/voxid-gui/src/app.rs#L4457-L4490)）。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1224-L1288) の `render_graph_inspector` は選択中の `GraphNode` に対して `self.render_node_params_controls(&node, cx)`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1281)）を呼び出す。`render_node_params_controls`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1319-L1645)）の `GraphNodeKind::VoiceConversion` 分岐（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1545-L1641)）は、`Mode`（`Manual` / `Sampled` / `Live`）、`Pitch`、`Formant`、`Width`、`Mix`、およびキャリブレーションボタン（現状の実装ラベルは `Calibrate Sample`、`vc-calibrate-sample`）を描画している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6694-L7146) の `render_right_pane`（幅 `280 px`）は、上部に `Voice Profiles`（[app.rs](../../crates/voxid-gui/src/app.rs#L7114-L7134)）、下部に `Conversion Pipeline`（[app.rs](../../crates/voxid-gui/src/app.rs#L7135-L7145)）の 2 セクションのみを持ち、`Voice Conversion` 専用パネルは存在しない。

## 実装すること

### 1. 右ペインの構成整理と `Voice Conversion` パネルの追加

`render_right_pane` の縦方向レイアウトを上から次の 3 セクション順に整理する。

1. **`Voice Profiles`（最上部）**: 既存のプロファイル一覧・作成・切替・改名・削除 UI を維持する。
2. **`Voice Conversion` パネル（プロファイル直下）**: 現在のオーディオグラフ内にあるアクティブな `VoiceConversion` ノードを対象として、声変換パラメータの調整 UI を常時表示する。
3. **`Conversion Pipeline`（下部）**: 既存のステージ追加ボタン列およびステージ一覧を維持する。

グラフ内に `VoiceConversion` ノードが存在する場合は、`Voice Conversion` パネル内に `Mode`（`Manual` / `Sampled` / `Live`）、`Pitch`、`Formant`、`Width`、`Mix`、およびキャリブレーション操作（3 秒サンプリングまたは既存キャリブレーション導線）を表示する。複数存在する場合は、選択中の `VoiceConversion` ノード、または未選択時はパイプライン上の先頭（アクティブ）な `VoiceConversion` ノードを対象とする。

グラフ内に `VoiceConversion` ノードが 1 つも存在しない場合は、空状態として `+ Add Voice Conversion` ボタン（導線）を表示する。このボタンをクリックすると `add_pipeline_stage(GraphNodeKind::VoiceConversion)` 相当の処理でグラフへ `VoiceConversion` ノードを追加し、即座にパラメータ調整 UI へ切り替える。

### 2. 左サイドバー下部インスペクタの責務限定

左サイドバー下部の `render_inspector` は、入出力デバイス（`Channel`）およびデバイスグループの管理・設定に専念させる。ノードエディタで `VoiceConversion` ノードを選択しても、左サイドバー下部に `VoiceConversion` のパラメータ調整 UI を表示しない。

### 3. ノードエディタ内インラインパラメータパネルとの併用

`VoiceConversion` パラメータの編集経路は、右ペインの `Voice Conversion` パネルと、[ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) で定義するノードエディタ内のインラインパラメータパネルの 2 箇所とする。両者は同じ `AudioGraphConfig` 上の `VoiceConversion` ノード（`bridge.set_graph_node_param` / `calibrate_voice_conversion_node`）を読み書きし、片方での変更をもう一方へ即時反映する。

## 実装しないこと

- 複数の `VoiceConversion` ノードを同時に一括編集する UI。
- 左サイドバー上部（`Devices` / `Assets` タブ）や入出力デバイス・グループのデータ構造変更。
- 声変換 DSP アルゴリズムや `VoiceProfileConfig` スキーマの変更。

## 不変条件

- `I1`: `render_right_pane` は上から `Voice Profiles`、`Voice Conversion`、`Conversion Pipeline` の順で描画し、グラフ内に `VoiceConversion` ノードが存在するときはアクティブなノードの調整 UI（`Mode`、`Pitch`、`Formant`、`Width`、`Mix`、キャリブレーション）を、存在しないときは `+ Add Voice Conversion` 導線を表示する。
- `I2`: 左サイドバー下部の `render_inspector` は入出力デバイスおよびグループ以外の `VoiceConversion` パラメータ編集 UI を描画せず、`VoiceConversion` パラメータの編集は右ペインの `Voice Conversion` パネルおよびノードエディタのインラインパラメータパネルでのみ行う。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| グラフに `VoiceConversion` ノードが 0 個の状態で右ペインを描画 | `Voice Profiles` 直下の `Voice Conversion` パネルに `+ Add Voice Conversion` 導線が表示される | `I1` |
| `+ Add Voice Conversion` 導線をクリック | グラフに `VoiceConversion` ノードが追加され、同パネルに `Mode`・`Pitch`・`Formant`・`Width`・`Mix`・キャリブレーションが表示される | `I1` |
| グラフに `VoiceConversion` ノードが 2 個あり、2 番目を選択した状態で右ペインを描画 | `Voice Conversion` パネルが選択中の 2 番目のノードを対象としてパラメータを表示する | `I1` |
| ノードエディタで `VoiceConversion` ノードを選択 | 左サイドバー下部のインスペクタに `VoiceConversion` パラメータ UI が表示されず、デバイス・グループ管理のみが表示される | `I2` |
| 右ペインを折りたたんだ状態で `VoiceConversion` ノードを選択 | ノードエディタのインラインパラメータパネルから `VoiceConversion` パラメータを編集できる | `I2` |

## 受けいれ条件

- `A1`: 右ペインのレイアウトが `Voice Profiles` → `Voice Conversion` → `Conversion Pipeline` の順になり、`VoiceConversion` ノードの有無に応じてパラメータ UI と `+ Add Voice Conversion` 導線が切り替わる。
- `A2`: `VoiceConversion` ノード選択時に左サイドバー下部のインスペクタへ声変換パラメータが表示されず、右ペインおよびノードエディタのインラインパネルから同一パラメータを編集できる。
- `A3`: `cargo test -p voxid-gui` がパスする。

## テスト設計

`crates/voxid-gui` のテストで以下を検証する。

- `ADR 0046 I1`: グラフ内のアクティブな `VoiceConversion` ノード解決関数（選択中ノード優先、未選択時は先頭ノード、0 個時は `None`）のユニットテスト。
- `ADR 0046 I1, A1`: `VoiceConversion` ノードが 0 個の状態で `+ Add Voice Conversion` 導線が描画され、押下後にノード追加とパラメータ表示へ遷移することの GUI テスト。
- `ADR 0046 I2, A2`: `VoiceConversion` ノード選択時に左インスペクタへ声変換パラメータが出ず、右ペインおよびインラインパネルでの変更が `AudioGraphConfig` へ反映されることの GUI テスト。

## トレードオフ

`VoiceConversion` の調整 UI を左インスペクタから右ペインへ移すことで、右ペインの縦方向スペースを `Voice Profiles`、`Voice Conversion`、`Conversion Pipeline` の 3 セクションで分け合う形になる。プロファイル数やステージ数が多い環境では各一覧の表示領域が狭まるが、`Voice Profiles` と `Conversion Pipeline` には既にスクロール領域があるため破綻せず、声変換に関する設定を右ペインへ集約できる利点が上回る。

## 参考文献

- [ADR 0038: 声変換エンジンとプロファイル管理](0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0045: ノードエディタの Undo/Redo・自動整列・インラインパラメータ編集と UI 拡張](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)
