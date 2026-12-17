# ADR 0048: 右サイドバーの Conversion Pipeline 削除と Voice Profiles / Voice Conversion への整理

Status: accepted-pending

## 文脈

[ADR 0011](0011-node-graph-ui-and-audio-routing.md)、[ADR 0037](0037-node-editor-dsp-parameter-controls-and-processing.md)、および [ADR 0045](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md) により、ノードエディタ上で DSP ノードの追加、接続、有効/無効およびバイパス切替、インラインパラメータ編集、自動整列が可能になった。

一方で、現在の右サイドバー（`render_right_pane`）には `Conversion Pipeline` セクションが存在し、ノードエディタと同じ DSP ステージの追加・並び替え・有効/無効・バイパス・パラメータ調整を提供している。[ADR 0046](0046-right-pane-voice-conversion-panel.md) では `Voice Profiles` の直下に `Voice Conversion` パネルを追加しつつ下部に `Conversion Pipeline` を残す構成を採択したが、ノードエディタと機能が重複したまま右ペインの縦方向スペースを圧迫する。

そのため、右サイドバーから `Conversion Pipeline` セクションを削除し、右ペインを声変換とプロファイル管理に専念する `Voice Profiles` と `Voice Conversion` パネルへ整理する。あわせて、トップバーの右ペイン開閉ボタンのラベルも声変換・プロファイルパネルの表示切替に合わせる。

## 調査した事項

`.worktrees/adr-proposals` の `crates/voxid-gui/` を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2247-L2509) の `render_top_bar` は、[app.rs](../../crates/voxid-gui/src/app.rs#L2270-L2274) で `self.state.right_pane_collapsed` に応じて `right_label` を `"Show Pipeline >"` / `"< Hide Pipeline"` と定義し、[app.rs](../../crates/voxid-gui/src/app.rs#L2501-L2506) の `pill_button("toggle-right-pane", right_label, false)` に渡している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6694-L7146) の `render_right_pane` は、前半（[app.rs](../../crates/voxid-gui/src/app.rs#L6699-L6944)）で `pipe-add-*` ボタン列（[app.rs](../../crates/voxid-gui/src/app.rs#L6710-L6736)）および `pipeline-stages` カード一覧（[app.rs](../../crates/voxid-gui/src/app.rs#L6738-L6944)）を構築し、後半（[app.rs](../../crates/voxid-gui/src/app.rs#L7114-L7145)）で `Voice Profiles`（[app.rs](../../crates/voxid-gui/src/app.rs#L7114-L7134)）と `Conversion Pipeline`（[app.rs](../../crates/voxid-gui/src/app.rs#L7135-L7145)）を描画している（[ADR 0046](0046-right-pane-voice-conversion-panel.md) は `accepted-pending` のため未反映）。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6099-L6335) には、`Conversion Pipeline` 用のヘルパーとして `pipeline_stage_ids`（L6099）、`add_pipeline_stage`（L6195）、`remove_pipeline_stage`（L6236）、`move_pipeline_stage`（L6257）、`toggle_pipeline_stage_enabled`（L6281）、`toggle_pipeline_stage_bypass`（L6299）、および `adjust_pipeline_stage_param`（L6317）が定義されている。
- [crates/voxid-gui/tests/adr0040_gui_eq_panel.rs](../../crates/voxid-gui/tests/adr0040_gui_eq_panel.rs#L119-L142) は、`add_pipeline_stage`、`pipeline_stage_ids`、`move_pipeline_stage`、および `toggle_pipeline_stage_bypass` を呼び出して DSP ステージの追加・並び替え・バイパス切替を検証している。

## 実装すること

### 1. `render_right_pane` からの `Conversion Pipeline` 削除

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6694-L7146) の `render_right_pane` から `Conversion Pipeline` セクション（見出し、追加ボタン列 `pipe-add-*`、およびステージカード一覧 `pipeline-stages`）を削除する。削除後の右ペインは、[ADR 0046](0046-right-pane-voice-conversion-panel.md) で定義された `Voice Profiles` と `Voice Conversion` パネルのみを表示する。

あわせて、`Conversion Pipeline` 専用のヘルパーメソッド群（`pipeline_stage_ids`、`add_pipeline_stage`、`remove_pipeline_stage`、`move_pipeline_stage`、`toggle_pipeline_stage_enabled`、`toggle_pipeline_stage_bypass`、`adjust_pipeline_stage_param`）を削除する。[ADR 0046](0046-right-pane-voice-conversion-panel.md) で `VoiceConversion` ノードを追加する導線が必要な箇所は、`bridge` のグラフ操作 API（`add_graph_node` 等）を直接用いる形に統一する。

### 2. 右ペイン開閉ボタンのラベル変更

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2270-L2274) の `render_top_bar` における `toggle-right-pane` ボタンのラベルを、`"< Hide Pipeline"` / `"Show Pipeline >"` から `"< Hide Voice"` / `"Show Voice >"` へ変更する。これにより、右ペインが声変換とプロファイル管理のパネルであることを示す。

### 3. 既存テストのグラフ操作 API への整合

`pipeline_stage_ids` や `add_pipeline_stage` 等に依存している既存テスト（[crates/voxid-gui/tests/adr0040_gui_eq_panel.rs](../../crates/voxid-gui/tests/adr0040_gui_eq_panel.rs#L119-L142) 等）を、ノードエディタおよび `bridge` のグラフ操作 API（`add_graph_node`、`move_graph_node`、`set_graph_node_bypass` 等）を用いるテストへ書き換える。

## 実装しないこと

- ノードエディタ側の DSP ノード追加・接続・編集・自動整列機能の変更。
- `Voice Profiles` および `Voice Conversion` パネル自体のパラメータ仕様（[ADR 0038](0038-voice-conversion-engine-and-profile-management.md)、[ADR 0046](0046-right-pane-voice-conversion-panel.md)）の変更。
- `AudioGraphConfig` スキーマやバックエンド DSP 処理の変更。

## 不変条件

- `I1`: `render_right_pane` は `Voice Profiles` と `Voice Conversion` パネルのみを描画し、`Conversion Pipeline` 見出し、`pipe-add-*` ボタン列、および `pipeline-stages` カード一覧を描画しない。
- `I2`: `render_top_bar` の `toggle-right-pane` ボタンは、`right_pane_collapsed` が `false` のとき `"< Hide Voice"`、`true` のとき `"Show Voice >"` を表示し、クリックにより `right_pane_collapsed` を反転させる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `right_pane_collapsed == false` で右ペインを描画 | `Voice Profiles` と `Voice Conversion` のみが描画され、`Conversion Pipeline`・`pipe-add-*`・`pipeline-stages` は描画されない | `I1` |
| `right_pane_collapsed == false` でトップバーを描画 | `toggle-right-pane` ボタンのラベルが `"< Hide Voice"` になる | `I2` |
| `right_pane_collapsed == true` でトップバーを描画 | `toggle-right-pane` ボタンのラベルが `"Show Voice >"` になる | `I2` |
| `toggle-right-pane` をクリック | `right_pane_collapsed` が反転し、ボタンラベルと右ペイン表示状態が切り替わる | `I1, I2` |

## 受けいれ条件

- `A1`: `render_right_pane` から `Conversion Pipeline` セクションおよび専用ヘルパーメソッド群が削除され、右ペインが `Voice Profiles` と `Voice Conversion` パネルのみを表示する。
- `A2`: `render_top_bar` の `toggle-right-pane` ボタンのラベルが `"< Hide Voice"` / `"Show Voice >"` に更新されている。
- `A3`: `adr0040_gui_eq_panel.rs` を含む `cargo test -p voxid-gui` がパスする。

## テスト設計

`crates/voxid-gui` のテストで以下を検証する。

- `ADR 0048 I1, A1`: `right_pane_collapsed == false` で右ペインを描画したとき、`Voice Profiles` と `Voice Conversion` パネルが存在し、`Conversion Pipeline`・`pipe-add-*`・`pipeline-stages` が存在しないことを GUI テストで確認する。
- `ADR 0048 I2, A2`: `toggle-right-pane` ボタンの初期ラベルが `"< Hide Voice"` であり、クリック後に `right_pane_collapsed == true` および `"Show Voice >"` へ切り替わることを GUI テストで確認する。
- `ADR 0048 A3`: [adr0040_gui_eq_panel.rs](../../crates/voxid-gui/tests/adr0040_gui_eq_panel.rs) をグラフ操作 API ベースへ移行し、`cargo test -p voxid-gui` を実行して全テストがパスすることを確認する。

## トレードオフ

右サイドバーの `Conversion Pipeline` を削除することで、ノードエディタを開かずに DSP ステージの一覧や追加・並び替えを一覧する手段はなくなる。しかし、ノードエディタ上で接続関係を含めた DSP ノード操作とインライン編集が完結するようになった現在、重複 UI を維持するコストと右ペインの縦方向スペース圧迫を解消する利点が上回る。

## 参考文献

- [ADR 0011: ノードグラフ UI と音声ルーティング](0011-node-graph-ui-and-audio-routing.md)
- [ADR 0037: ノードエディタの DSP パラメータ操作と処理](0037-node-editor-dsp-parameter-controls-and-processing.md)
- [ADR 0038: 声変換エンジンとプロファイル管理](0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0040: デバイス・マスター EQ パネルとデノイザー](0040-device-and-master-eq-panel-and-denoiser.md)
- [ADR 0045: ノードエディタの Undo/Redo・自動整列・インラインパラメータ編集と UI 拡張](0045-node-editor-undo-redo-auto-layout-and-inline-inspector.md)
- [ADR 0046: 右ペインの Voice Conversion パネル独立と左インスペクタの責務分離](0046-right-pane-voice-conversion-panel.md)
