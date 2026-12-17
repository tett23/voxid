# ADR 0016: UI のデザイン原則と Empty State の仕様

Status: accepted-pending

## 文脈

`voxid` は [ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) で 3 ペイン構成と縦並び 2D 波形ビューを、[ADR 0011](0011-node-editor-audio-graph.md) でノードエディタと `CenterPaneMode` を、[ADR 0013](0013-physical-device-app-and-system-audio-capture.md) で入出力ソースのピッカー UI をそれぞれ定めた。
しかし、初回起動時のように入力デバイスと出力デバイスがどちらも 0 件の状態や、検索およびフィルタで表示対象が 0 件になった状態について、画面各所が何を表示するかの統一的な原則が定められていなかった。

その結果、現在の GUI ではデータや表示対象が 0 件のときに空白の領域やアクション導線のない静的テキストだけが残る箇所が存在する。
初回起動時の利用者は何を操作すれば音声の入出力を始められるかを画面から直感的に把握できず、検索フィルタで 0 件になった利用者も設定が空なのか絞り込みの結果なのかを判別しづらい。

そのため、本 ADR は「表示対象がないときは必ず Empty State を表示する」という UI のデザイン原則を定めるとともに、サイドバー、中央ペイン、インスペクタ、およびピッカーの各領域における Empty State の判定基準と表示内容を確定する。

## 調査した事項

現在の設計文書と GUI 実装を `.worktrees/adr-proposals` で調査し、以下の事実を確認した。

- [docs/mockups/README.md](../mockups/README.md)（1 行目から 15 行目）には 3 ペイン構成と各ペインの機能が記載されているが、Empty State を含む UI のデザイン原則を定めた節は存在しなかった。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_sidebar`（1199 行目から 1211 行目）は、`channels.is_empty() && groups.is_empty()` のときのみ静的テキストを表示しており、`+ Input` または `+ Output` のピッカーを直接開くボタンを持たない。また、デバイスが存在する状態で `filtered_channels()` が空（検索クエリまたは `Enabled Only` による一致 0 件）になった場合の分岐がなく、リスト領域が空白になる。
- 同ファイルの `render_center_pane`（2479 行目から 2486 行目、および 2600 行目から 2634 行目）は、`visible_waveform_channels()` が空のときに空の `div()` を描画するため、`CenterPaneMode::Waveform2D` と `CenterPaneMode::Split` の波形領域が空白になる。
- 同ファイルの `render_picker_panel`（1535 行目から 1735 行目）は、非対応環境では非対応メッセージを表示する一方、対応環境で `physical_inputs`（1565 行目）、`applications`（1603 行目）、または `physical_outputs`（1686 行目、1730 行目）が空のときは候補行を 0 件描画するのみで案内文を出さない。
- 同ファイルの `render_inspector`（1902 行目から 2472 行目）は、未選択時（2453 行目から 2460 行目）に初回起動時とデバイス存在時を区別せず静的テキストのみを表示し、入力選択時の仮想出力一覧（2129 行目から 2135 行目）および出力選択時の入力一覧（2281 行目から 2287 行目）にもアクションボタンがない。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `render_node_editor`（119 行目から 363 行目）は、`graph.nodes` が空のときに背景グリッドのみを描画し、ノードが 0 件である旨の案内や作成導線を表示しない。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `VoxidShellState`（218 行目から 234 行目）には `filtered_channels`（491 行目）と `visible_waveform_channels` があるが、Empty State の種別を判定する純粋関数や状態型はまだ存在しない。

## 実装すること

本 ADR では、UI のデザイン原則と画面各所の Empty State を以下の 5 点に分けて実装する。

### 1. デザイン原則の明文化

「表示対象のデータが 0 件のとき、または検索やフィルタの結果が 0 件のときは、空白領域のままにせず必ず Empty State（状況説明と次のアクションへの導線）を表示する」を `voxid` の UI デザイン原則として定める。
この原則は [docs/mockups/README.md](../mockups/README.md) の「デザイン原則」節に明記し、今後の GUI 拡張でも一貫して適用する。

Empty State は、利用者が原因を取り違えないよう、初期未設定（データ自体が 0 件）、絞り込み結果 0 件（データは存在するが条件に一致しない）、および環境非対応（プラットフォーム制約により候補を取得できない）の 3 種類を区別して表現する。

### 2. 左サイドバーと検索フィルタの Empty State

`render_sidebar` では、`channels` と `groups` の有無および `filtered_channels()` の結果に応じて、以下の Empty State を表示する。

- **初回起動時（`channels` も `groups` も 0 件）**：まだデバイスが構成されていない旨を説明し、直下に `+ Input` ピッカーを開くアクションボタンと `+ Output` ピッカーを開くアクションボタンを配置する。
- **検索またはフィルタ一致 0 件時（`channels` が 1 件以上あるが `filtered_channels()` が 0 件、かつ表示すべきグループも 0 件）**：条件に一致するデバイスがない旨を表示し、検索クエリと `Enabled Only` トグルをまとめて解除する `Clear Filter` アクションボタンを配置する。

なお、入力チャンネルが 0 件で出力のみが存在する場合や、グループのみが存在する場合に空白にならないよう、入力セクションと出力セクションの配置規則も維持する。

### 3. 中央ペイン（Waveform2D、NodeEditor、Split）の Empty State

中央ペインでは、`CenterPaneMode` の各モードにおいて表示要素が 0 件のときに Empty State を表示する。

- **`Waveform2D`（`visible_waveform_channels()` が 0 件）**：0 件の理由を 3 通りに分けて案内する。デバイスが 0 件のときは「入出力が未追加である」旨と `+ Input` および `+ Output` ピッカーを開くボタンを表示する。デバイスは存在するが `WaveformScope::EnabledOnly` により 0 件のときは「有効なデバイスがない」旨とスコープを `All` へ切り替えるボタンを表示する。`WaveformScope::SelectedOnly` で未選択（またはグループ選択などチャンネル以外を選択中）のときは「チャンネルが選択されていない」旨とスコープを `All` へ切り替える案内を表示する。
- **`NodeEditor`（`graph.nodes` が 0 件）**：キャンバス中央にオーバーレイとして「オーディオグラフにノードがない」旨を表示し、`+ Input` ピッカーを開くボタン、`+ Output` ピッカーを開くボタン、および上部のノード追加バーから中間ノードを追加できる旨の案内を配置する。なお、入出力が 0 件でも中間ノードのみを先に追加する操作は引き続き許可する。
- **`Split`**：上段のノードエディタ領域と下段の 2D 波形ビュー領域がそれぞれ独立して自身の Empty State 判定に従い、片方または両方が 0 件のときに各領域内で Empty State を表示する。

### 4. インスペクタとルーティング一覧の Empty State

`render_inspector` では、選択対象と入出力の有無に応じて以下の Empty State を表示する。

- **未選択時（`selected_target` および `graph_selection` がともに `None`）**：`channels` と `groups` がともに 0 件のときは「初回起動のため、まず入力または出力を追加する」旨と `+ Input` および `+ Output` ピッカーを開くボタンを表示する。チャンネルまたはグループが 1 件以上存在するときは「左のリストからチャンネルまたはグループを選択すると詳細を調整できる」旨を表示する。
- **入力選択時の出力バスセンド一覧（出力が 0 件）**：「出力先となる仮想出力または物理出力がまだない」旨を説明し、`+ Output` ピッカーを開くアクションボタンを配置する。
- **出力選択時の入力ルーティング一覧（入力が 0 件）**：「この出力へ接続する入力がまだない」旨を説明し、`+ Input` ピッカーを開くアクションボタンを配置する。

### 5. カタログピッカーの Empty State

`render_picker_panel` では、各カテゴリの提供可否（[ADR 0013](0013-physical-device-app-and-system-audio-capture.md) の `CatalogCapabilities` および実行環境）と候補配列の要素数に応じて、非対応と候補 0 件を区別して表示する。

- **環境非対応時**（ブラウザデモ実行時、または `CatalogCapabilities` の該当フラグが `false` のとき）：従来どおりネイティブ版専用（または非対応環境）である旨の案内を表示する。
- **対応環境で候補 0 件時**：
  - `PickerKind::InputSource` の「Physical Input」で `physical_inputs` が空のときは「利用可能な物理入力デバイスが見つからない」旨を表示する。
  - `PickerKind::InputSource` の「Application Audio」で `applications` が空のときは「音声を再生中または列挙可能なアプリケーションが見つからない」旨を表示する。
  - `PickerKind::InputSource` の「System Audio」は `system_audio_available == false` かつネイティブ環境のとき「システム音声キャプチャを利用できない（権限または OS バージョンを確認）」旨を表示する。
  - `PickerKind::OutputTarget` の「Physical Output」で `physical_outputs` が空のとき、および `PickerKind::MonitorDevice` で `physical_outputs` が空のときは「利用可能な物理出力デバイスが見つからない」旨を表示する。

## 実装しないこと

本 ADR では、Empty State の表示原則と状態判定、および GPUI 各ペインでの表示仕様のみを定める。
以下の項目は対象外とする。

- 初回起動時の自動ウィザードやモーダルダイアログによる強制オンボーディングは実装しない（利用者が自由にペインを操作できる Empty State 表示にとどめる）。
- `v1.0.0-rc.2` 以降の機能である右ペイン（声変換パイプライン編集）、EQ パネル、および `v1.0.0-rc.3` 対象の 3D 波形パネル内部のレイアウト詳細は本 ADR では実装しない。ただし、将来実装する際も本 ADR のデザイン原則に従うものとする。
- Empty State 上でのサンプルプリセット自動生成やデモ音声ファイルの自動読み込みは本 ADR の対象外とする。

## 型とデータ構造

GPUI のウィンドウ描画に依存せず、状態モデルから Empty State の種別を決定論的に判定できるよう、`crates/voxid/src/ui_state/mod.rs`（およびグラフ判定は `crates/voxid-gui/src/node_editor.rs` または `crates/voxid/src/graph.rs`）に以下の型と判定メソッドを追加する。

```rust
/// 左サイドバーにおける Empty State の種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarEmptyState {
    /// 表示すべきチャンネルまたはグループが 1 件以上ある。
    None,
    /// チャンネルもグループも 0 件（初回起動または全削除直後）。
    NoDevicesConfigured,
    /// チャンネルまたはグループは存在するが、検索やフィルタで 0 件になった。
    NoFilterMatches {
        has_query: bool,
        enabled_only: bool,
    },
}

/// 中央ペイン 2D 波形ビューにおける Empty State の種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaveformEmptyState {
    /// 表示すべき波形トラックが 1 件以上ある。
    None,
    /// 登録されているチャンネルが 0 件。
    NoDevicesConfigured,
    /// チャンネルは存在するが、EnabledOnly スコープで有効なチャンネルが 0 件。
    NoEnabledChannels,
    /// SelectedOnly スコープだが、波形を表示できるチャンネルが選択されていない。
    NoSelectedChannel,
}

/// ノードエディタにおける Empty State の種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeEditorEmptyState {
    /// グラフに 1 つ以上のノードが存在する。
    None,
    /// グラフ上のノードが 0 件。
    NoNodes,
}

/// インスペクタ未選択時の Empty State の種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorEmptyState {
    /// チャンネル、グループ、ノード、またはエッジが選択されている。
    Selected,
    /// チャンネルもグループも 0 件で未選択。
    NoDevicesConfigured,
    /// チャンネルまたはグループは存在するが何も選択されていない。
    NothingSelected,
}

/// カタログピッカー内の各カテゴリにおける候補状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerCategoryState {
    /// 候補が 1 件以上存在する。
    Available(usize),
    /// 対応環境だが候補が 0 件。
    Empty,
    /// 実行環境または権限の制約により非対応。
    Unsupported,
}
```

あわせて、`VoxidShellState` に以下の純粋メソッドを追加する。

- `pub fn sidebar_empty_state(&self) -> SidebarEmptyState`
- `pub fn waveform_empty_state(&self) -> WaveformEmptyState`
- `pub fn inspector_empty_state(&self) -> InspectorEmptyState`
- `pub fn clear_sidebar_filter(&mut self)`（`query` を空にし、`enabled_only` を `false` に戻す）

また、ノードエディタおよびピッカー向けに以下の純粋関数を追加する。

- `pub fn node_editor_empty_state(graph: &AudioGraphConfig) -> NodeEditorEmptyState`
- `pub fn picker_category_state(supported: bool, item_count: usize) -> PickerCategoryState`

## 不変条件

- `I1`: `channels` と `groups` がともに空のとき、`sidebar_empty_state()` は常に `SidebarEmptyState::NoDevicesConfigured` を返す。
- `I2`: `channels` が 1 件以上あり `filtered_channels()` が空で、かつ表示すべきグループがないとき、`sidebar_empty_state()` は `SidebarEmptyState::NoFilterMatches { has_query, enabled_only }` を返し、`clear_sidebar_filter()` を呼ぶと `filtered_channels()` が全チャンネルを返す状態へ戻る。
- `I3`: `visible_waveform_channels()` が空のとき、`waveform_empty_state()` は `WaveformEmptyState::None` 以外の適切なバリアント（`NoDevicesConfigured`、`NoEnabledChannels`、または `NoSelectedChannel`）を返し、1 件以上のときは `WaveformEmptyState::None` を返す。
- `I4`: `graph.nodes` が空のとき、`node_editor_empty_state(&graph)` は常に `NodeEditorEmptyState::NoNodes` を返し、ノードが 1 件以上あるときは `NodeEditorEmptyState::None` を返す。
- `I5`: `selected_target` と `graph_selection` がともに `None` のとき、`inspector_empty_state()` は `channels` と `groups` が空なら `InspectorEmptyState::NoDevicesConfigured`、そうでなければ `InspectorEmptyState::NothingSelected` を返す。
- `I6`: `picker_category_state(supported, item_count)` は、`supported == false` なら `item_count` に関わらず `PickerCategoryState::Unsupported` を返し、`supported == true` かつ `item_count == 0` なら `PickerCategoryState::Empty`、`item_count > 0` なら `PickerCategoryState::Available(item_count)` を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `channels` が空、`groups` が空 | `sidebar_empty_state()` が `NoDevicesConfigured`、`waveform_empty_state()` が `NoDevicesConfigured`、`inspector_empty_state()` が `NoDevicesConfigured` | `I1, I3, I5` |
| `channels` が 1 件（無効）、`enabled_only = true`、`query = ""` | `sidebar_empty_state()` が `NoFilterMatches { has_query: false, enabled_only: true }` | `I2` |
| `channels` が 1 件（無効）、`waveform_scope = EnabledOnly` | `waveform_empty_state()` が `NoEnabledChannels` | `I3` |
| `channels` が 1 件、`waveform_scope = SelectedOnly`、`selected_target = None` | `waveform_empty_state()` が `NoSelectedChannel` | `I3` |
| `channels` が 1 件（有効）、`waveform_scope = EnabledOnly` | `waveform_empty_state()` が `WaveformEmptyState::None` | `I3` |
| `graph.nodes` が空 | `node_editor_empty_state(&graph)` が `NoNodes` | `I4` |
| `graph.nodes` が 1 件（中間ノードのみ） | `node_editor_empty_state(&graph)` が `NodeEditorEmptyState::None` | `I4` |
| `channels` が 1 件、`selected_target = None`、`graph_selection = None` | `inspector_empty_state()` が `NothingSelected` | `I5` |
| `supported = false`、`item_count = 0` または `3` | `picker_category_state` が `Unsupported` | `I6` |
| `supported = true`、`item_count = 0` | `picker_category_state` が `Empty` | `I6` |
| `supported = true`、`item_count = 2` | `picker_category_state` が `Available(2)` | `I6` |

## 受けいれ条件

- `A1`: 初回起動時（`channels` と `groups` がともに 0 件）に GUI を起動したとき、左サイドバー、中央ペイン（`Waveform2D`、`NodeEditor`、`Split` の各モード）、および左インスペクタのすべてに Empty State と `+ Input` または `+ Output` への導線が表示されること。
- `A2`: デバイスが 1 件以上登録された状態で検索クエリまたは `Enabled Only` により一致が 0 件になったとき、サイドバーに一致 0 件の案内と `Clear Filter` ボタンが表示され、ボタン押下でフィルタが解除されて全デバイスが再表示されること。
- `A3`: `CenterPaneMode::Waveform2D` および `CenterPaneMode::Split` で `visible_waveform_channels()` が 0 件のとき、スコープ（`EnabledOnly`、`All`、`SelectedOnly`）と登録状況に応じた Empty State が表示され、空白領域にならないこと。
- `A4`: `CenterPaneMode::NodeEditor` および `CenterPaneMode::Split` で `graph.nodes` が 0 件のとき、ノードエディタ領域に Empty State が表示され、`+ Input`、`+ Output`、および中間ノード追加のいずれかからグラフ構築を開始できること。
- `A5`: カタログピッカーを開いた際、環境非対応カテゴリには非対応の案内、対応環境で候補が 0 件のカテゴリには候補 0 件の案内がそれぞれ区別して表示されること。

## テスト設計

単体テストは `crates/voxid/src/ui_state/mod.rs` および `crates/voxid-gui/src/` のテストモジュールに追加し、GPUI ウィンドウを起動せずに状態判定ロジックを検証する。
テスト関数名は ADR 番号と不変条件と受けいれ条件の番号を接頭辞に持つ形式とする。

- `adr0016_i1_empty_shell_reports_no_devices_configured`: `channels` と `groups` が空の初期状態で `sidebar_empty_state()` が `NoDevicesConfigured` を返すことを検証する。
- `adr0016_i2_filter_mismatch_distinguished_and_cleared`: `channels` が存在する状態で検索クエリおよび `enabled_only` により 0 件になったときに `NoFilterMatches` を返し、`clear_sidebar_filter()` 後に `SidebarEmptyState::None` へ戻ることを検証する。
- `adr0016_i3_waveform_empty_state_matches_scope_and_devices`: `All`、`EnabledOnly`、`SelectedOnly` の各スコープとチャンネル有無の組み合わせで `waveform_empty_state()` が期待どおりのバリアントを返すことを検証する。
- `adr0016_i4_node_editor_empty_state_checks_nodes`: 空の `AudioGraphConfig` とノードを 1 件含む `AudioGraphConfig` に対して `node_editor_empty_state` が正しく判定することを検証する。
- `adr0016_i5_inspector_empty_state_checks_selection_and_devices`: チャンネル有無と選択状態の各組み合わせで `inspector_empty_state()` を検証する。
- `adr0016_i6_picker_category_state_distinguishes_unsupported_and_empty`: `supported` と `item_count` の境界値（`0`, `1`, `2`）で `picker_category_state` を検証する。

受けいれ条件 `A1` から `A5` のうち、GUI 上での実際のボタン描画、クリックによるピッカー開閉、`Clear Filter` 押下による再描画、および `Split` 上下ペインの視認性は、実装後にネイティブウィンドウ（`cargo run -p voxid-gui`）を起動して目視と操作で確認する。

## トレードオフ

- **純粋な状態判定ヘルパーを `voxid` クレートに置く判断**：描画コード内で直接 `is_empty()` を分岐させる方が記述量は少ないが、GPUI のテストコンテキストなしに単体テストできない。`SidebarEmptyState` や `WaveformEmptyState` などの判定型を `VoxidShellState` 側へ切り出すことで、UI の Empty State 分岐漏れをコンパイル時の `match` 網羅性と `cargo test` の両方で防げる。
- **インライン Empty State 対モーダルウィザード**：初回起動時にモーダルダイアログで入力作成を強制する案もあるが、`voxid` は 3 ペインを自由に行き来できる構成を採っているため、各ペイン内に非ブロッキングな Empty State を置く方が利用者の操作を妨げない。

## 参考文献

- [docs/mockups/README.md](../mockups/README.md)
- [ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
- [ADR 0011: ノードエディタおよび編集可能オーディオグラフの設計](0011-node-editor-audio-graph.md)
- [ADR 0013: 物理入出力デバイス、アプリケーション音声、およびシステム音声の列挙と取り込み](0013-physical-device-app-and-system-audio-capture.md)
