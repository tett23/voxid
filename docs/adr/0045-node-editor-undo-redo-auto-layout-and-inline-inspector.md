# ADR 0045: ノードエディタの Undo/Redo・自動整列・インラインパラメータ編集と UI 拡張

Status: superseded-pending [{"part":"graph_undo_stack を VoxidConfig ベースの統一 undo_stack/redo_stack へ統合","by":["docs/adr/0158-declarative-state-reconciler-architecture.md"],"kind":"replace"}]

## 文脈

[ADR 0030](0030-node-editor-pan-zoom-snap-and-context-actions.md) および [ADR 0037](0037-node-editor-dsp-parameter-controls-and-processing.md) により、Voxid のノードエディタはパン・ズーム・スナップと DSP ノードのパラメータ制御を備えた。しかし、グラフ編集をやり直す Undo/Redo 機能、複雑化したグラフを一括で整列する自動レイアウト機能、および右ペインを閉じた状態でもノードエディタ上でパラメータを編集するフローティングパネルがまだ存在しない。

また、直前の UI 拡張（コミット `6e11f0c`）として、ノードカード上の即時 `ON`/`OFF`・`BYP` トグル、Conversion Pipeline の `+ VC`・`+ Denoiser` ボタン、EQ カーブ上のバンド点ドラッグ、および声プロファイルの `Rename` ボタンが `app.rs` と `node_editor.rs` に実装済みである。本 ADR はこれら直前 UI 拡張の設計を追認しつつ、新規の Undo/Redo、自動整列、ノードエディタ内パラメータ編集パネル、および声プロファイル・Conversion Pipeline ステージ名のダブルクリック改名を定義する。

## 調査した事項

`main`（`6e11f0c`）の `crates/voxid-gui/src/` を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L225-L301) の `VoxidApp` は `graph_pan`、`graph_zoom`、`dragging_node`、`profile_rename` 等を保持するが、グラフ編集の Undo/Redo スタックは未実装である。ルート要素の `.on_key_down(...)`（[app.rs](../../crates/voxid-gui/src/app.rs#L7208-L7224)）は現在 `escape` のみを処理している。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1821-L1825) の `GuiEngineBridge::set_graph` は `AudioGraphConfig` 全体を検証付きで原子的に置換し、エンジン再コンパイルまで実行する。また、[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2023-L2166) は `add_graph_node`、`remove_graph_node`、`add_graph_edge`、`remove_graph_edge`、`move_graph_node`、`set_graph_node_enabled`、`set_graph_node_bypass`、`set_graph_node_param` を提供する。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L408-L492) の `sub_toolbar` にはノード追加ボタン群、`Cancel Wire`、`Delete`、ズーム `-`/`%`/`+` があるが、`Auto Align` ボタンはない。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L964-L995) のノードカードヘッダーは `card-en-{id}`（`ON`/`OFF`）および `card-byp-{id}`（`BYP`）トグルを描画し、`on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())` でノードドラッグへの伝播を抑止した上で `set_graph_node_enabled` / `set_graph_node_bypass` を呼ぶ。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1224-L1288) の `render_graph_inspector` と `render_node_params_controls`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1319-L1650)）は Gain/Pan、Delay、NoiseGate、NoiseSuppressor、Equalizer、Compressor、Limiter、VoiceConversion 等の編集 UI を持つが、現在は右ペインの `render_inspector`（[app.rs](../../crates/voxid-gui/src/app.rs#L4442-L4452)）内でのみ描画され、ノードエディタ内のオーバーレイパネルは未実装である。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6440-L6516) は `eq_dragging_band` と `eq_curve_freq_gain_from_pos` により EQ カーブ上のバンド点ドラッグを処理する。[app.rs](../../crates/voxid-gui/src/app.rs#L6700-L6736) は Conversion Pipeline に `+ VC`（`VoiceConversion`）と `+ Denoiser`（`NoiseSuppressor`）を含む追加ボタンを配置している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6957-L7082) の声プロファイル一覧は `prof-ren-{id}` の `Rename` ボタンから `begin_profile_rename`（[app.rs](../../crates/voxid-gui/src/app.rs#L1835-L1858)）と `bridge.rename_profile`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1919)）を呼ぶが、`prof-row-{id}` のダブルクリック改名と Conversion Pipeline ステージ名（[app.rs](../../crates/voxid-gui/src/app.rs#L6751-L6788)）のダブルクリック改名は未実装であり、`bridge.rs` にも `rename_graph_node` が存在しない。

## 実装すること

### 1. ノードエディタの Undo / Redo

ノードエディタのグラフ編集を安全にやり直せるよう、`VoxidApp` に上限 `64` ステップの Undo/Redo 履歴を導入する。対象操作はノード追加・削除・移動確定（ドラッグ終了時に座標が変化した場合のみ 1 ステップとして記録）・エッジ接続・削除・ノード有効/バイパス切替・パラメータ変更・自動整列・ステージ改名とする。

新しいグラフ編集が確定したときは編集前の `AudioGraphConfig` スナップショットを `graph_undo_stack` へ積み、`graph_redo_stack` を空にする。スタック長が `64` を超えた場合は最も古い要素を先頭から破棄する。

インライン改名などのテキスト入力にフォーカスが無い状態で `Ctrl+Z`（macOS では `Cmd+Z`）を押すと Undo、`Ctrl+Shift+Z`（macOS では `Cmd+Shift+Z`）を押すと Redo を実行する。Undo/Redo 時は現在の `AudioGraphConfig` を対向スタックへ退避した上で `bridge.set_graph(...)` を呼び出し、検証およびエンジン再コンパイルを原子的に適用する。

### 2. ノードエディタの自動整列（Auto Align）

複雑な接続を持つグラフを即座に見やすく整理するため、`sub_toolbar` に `Auto Align` ボタンを追加する。`Auto Align` は `Input` ノードを左端列（列 `0`）、中間処理ノードを有向エッジに基づくトポロジカル順の列（`1..=max_mid_col`）、`Output` ノードを右端列（`max_mid_col + 1`）へ割り当てる階層レイアウトを計算する。

各列内のノードは元の Y 座標順を保ったまま、ノードカード高さと余白を加味した一定ピッチで縦方向に配置し、同一列内の境界ボックスが重ならないようにする。計算した新座標を適用する直前に編集前の `AudioGraphConfig` を Undo スタックへ積むことで、`Ctrl+Z` / `Cmd+Z` により整列前の手動レイアウトへ戻せるようにする。

### 3. ノードエディタ内パラメータ編集パネル

右ペインを折りたたんだ状態でもノード編集を完結できるよう、`canvas_area` 内にフローティング（オーバーレイ）のパラメータ編集パネルを配置する。ノードが選択されている（`GraphSelectionTarget::GraphNode(id)`）ときにパネルを表示し、`render_node_params_controls` を再利用して Gain/Pan、Delay、Gate、Denoiser、EQ、Comp、Limiter、VoiceConversion 等のパラメータを編集可能にする。

パラメータ数が多いノード（Compressor や VoiceConversion 等）でもパネルがキャンバス外へ溢れないよう、パネルには最大高さ（`max_h`）と `overflow_y_scroll()` を設定し、項目が多い場合もパネル内で縦スクロールできるようにする。パネル上のマウス操作は `cx.stop_propagation()` により背後のキャンバスパンやノード選択へ漏らさない。

### 4. 直前 UI 拡張の追認（カードトグル・Pipeline ボタン・EQ ドラッグ）

コミット `6e11f0c` で実装済みの以下 3 点の UI 拡張を本 ADR で正式に追認する。

- ノードカード上の即時 `ON`/`OFF`（`card-en-{id}`）および `BYP`（`card-byp-{id}`）トグル。クリック時はノードドラッグへ伝播させず、`bridge.set_graph_node_enabled` / `bridge.set_graph_node_bypass` で即時反映する。
- Conversion Pipeline の `+ VC`（`VoiceConversion`）および `+ Denoiser`（`NoiseSuppressor`）追加ボタン。
- EQ カーブ上のバンド点ドラッグ操作（`eq_dragging_band`）。マウスダウンで最近傍バンドを選択し、ドラッグ中にカーソル位置から対数周波数・ゲインを算出して即時更新する。

### 5. 声プロファイルおよび Conversion Pipeline ステージ名の改名

声プロファイル一覧では既存の `Rename` ボタン（`prof-ren-{id}`）を維持した上で、プロファイル行（`prof-row-{id}`）のダブルクリック（`click_count() >= 2`）でも `begin_profile_rename` を起動できるようにする。クリック単発によるプロファイル切替との競合を避けるため、ダブルクリック時は改名入力欄を開いてフォーカスを移す。

Conversion Pipeline のステージカードについても、ステージ名表示部のダブルクリックでインライン改名を開始できるようにする。`GuiEngineBridge` に `rename_graph_node(&mut self, node_id: &str, label: &str)` を追加し、`Enter` またはフォーカス喪失で前後空白を除去した非空文字列のみを `node.label` へ反映し、`Escape` または空白のみの場合は変更を破棄する。

## 実装しないこと

- 複数ノードの同時選択による一括パラメータ編集や整列。
- グラフ Undo/Redo 履歴のディスク（`config.toml` 等）への永続化。
- パラメータ変更スライダー/ボタンの連続連打を時間で自動結合（デバウンス）する仕組み（ただしノードドラッグ移動は開始〜終了を 1 ステップにまとめる）。

## 型とデータ構造

`VoxidApp`（`crates/voxid-gui/src/app.rs`）および `GuiEngineBridge`（`crates/voxid-gui/src/bridge.rs`）へ以下の定数・状態・メソッドを追加する。

```rust
pub const GRAPH_UNDO_LIMIT: usize = 64;

pub struct StageRenameState {
    pub node_id: String,
    pub buffer: String,
    pub focus_handle: gpui::FocusHandle,
}

// VoxidApp に追加するフィールド
// graph_undo_stack: VecDeque<AudioGraphConfig>,
// graph_redo_stack: VecDeque<AudioGraphConfig>,
// drag_start_graph_snapshot: Option<AudioGraphConfig>,
// stage_rename: Option<StageRenameState>,

// node_editor.rs の純粋関数
pub fn compute_auto_align_positions(
    graph: &AudioGraphConfig,
) -> BTreeMap<String, NodePosition>;

// bridge.rs に追加するメソッド
impl GuiEngineBridge {
    pub fn rename_graph_node(
        &mut self,
        node_id: &str,
        label: &str,
    ) -> Result<(), EngineError>;
}
```

## 不変条件

- `I1`: グラフ編集が確定すると編集前の `AudioGraphConfig` が上限 `64` の Undo スタックへ積まれて Redo スタックは空になり、`Undo` は直前の状態を復元して現在状態を Redo スタックへ移し、`Redo` はその逆を行う。
- `I2`: `compute_auto_align_positions(graph)` は `Input` を最左列、中間ノードをトポロジカル順の列、`Output` を最右列へ配置し、同一列内の全ノードの Y 間隔をノード高さ以上に保って重なりを発生させない。
- `I3`: ノード選択時に表示されるインラインパラメータパネルは `canvas_area` 内で縦スクロール可能であり、カード上の `ON`/`OFF`・`BYP` トグルは親へイベント伝播せず、EQ カーブドラッグは周波数・ゲインを有効範囲内にクランプして更新する。
- `I4`: 声プロファイル（`Rename` ボタンおよびダブルクリック）と Conversion Pipeline ステージ名（ダブルクリック）の改名は、前後空白除去後に空文字列となる入力を破棄し、非空文字列のみを `bridge.rename_profile` または `bridge.rename_graph_node` で反映する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| Undo スタックが `64` 件の状態で新規グラフ編集を実行 | 最古の履歴が 1 件削除されて計 `64` 件となり、Redo スタックは空になる | `I1` |
| Undo スタックが空の状態で `Ctrl+Z` / `Cmd+Z` を実行 | グラフは変化せず、エラーも発生しない | `I1` |
| `Input -> A -> B -> Output` の直列グラフに `Auto Align` を実行 | `Input`(列0) < `A`(列1) < `B`(列2) < `Output`(列3) の X 順で重なりなく配置される | `I2` |
| 同一列に 3 個のノードが並ぶグラフに `Auto Align` を実行 | 3 ノードの Y 座標が重複せず、最小間隔以上で縦に並ぶ | `I2` |
| カード上の `ON`/`OFF` または `BYP` をクリック | ノードの `enabled`/`bypass` のみが反転し、ノードドラッグは開始しない | `I3` |
| 声プロファイルまたはステージ改名で `"   "` を確定 | 変更は適用されず、元の名前が保持される | `I4` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` のユニットテストで Undo/Redo 履歴の上限 `64`・Redo クリア・復元、および `compute_auto_align_positions` の階層配置・非重複が検証される。
- `A2`: `node-editor-canvas` 上で `Ctrl+Z` / `Cmd+Z` による Undo、`Ctrl+Shift+Z` / `Cmd+Shift+Z` による Redo、`Auto Align` ボタンによる自動整列（Undo 可能）、および縦スクロール可能なフローティングパラメータ編集パネルが動作する。
- `A3`: ノードカードの `ON`/`OFF`・`BYP` トグル、Conversion Pipeline の `+ VC`・`+ Denoiser` ボタン、EQ カーブドラッグ、声プロファイルの `Rename` ボタン・ダブルクリック改名、および Conversion Pipeline ステージ名のダブルクリック改名が動作する。
- `A4`: `cargo test -p voxid-gui` がパスする。

## テスト設計

- `adr0045_i1_undo_redo_caps_at_64_and_clears_redo_on_edit`（予定）により、履歴上限 `64`・新規編集時の Redo クリア・Undo/Redo 往復を検証する（`I1`, `A1`）。
- `adr0045_i2_auto_align_layers_and_avoids_overlap`（予定）により、`Input`・中間トポロジカル列・`Output` の X 列順序と同一列内ノードの Y 非重複を検証する（`I2`, `A1`）。
- `adr0045_i4_rename_ignores_blank_input`（予定）により、空白のみ・空文字の改名入力が破棄され非空入力のみ反映されることを検証する（`I4`）。
- フローティングパネルの縦スクロール、キーボードショートカット（`Cmd+Z` / `Cmd+Shift+Z`）、カードトグル、EQ ドラッグ、およびダブルクリック改名の GPUI インタラクションは `cargo test -p voxid-gui` および手動確認で検証する（`I3`, `A2`, `A3`, `A4`）。

## トレードオフ

Undo/Redo の履歴単位を差分パッチではなく `AudioGraphConfig` のスナップショットとしたことで、メモリ使用量は最大 64 グラフ分（通常数 KB〜数十 KB）増えるが、既存の `GuiEngineBridge::set_graph` をそのまま再利用でき、ノード削除に伴う複数エッジの同時削除や `Auto Align` の全座標一括変更を不整合なく原子的に戻せる。

パラメータ編集パネルを右ペインの置換ではなくノードエディタ内のオーバーレイとして表示することで、右ペインを閉じた広いキャンバス作業中でもパラメータを調整できる一方、キャンバス右端のノードと重なる場合はパネルを閉じるかキャンバスをパンして視認性を確保する必要がある。

## 参考文献

- [ADR 0030: ノードエディタのパン・ズーム・スナップおよびコンテキスト操作](0030-node-editor-pan-zoom-snap-and-context-actions.md)
- [ADR 0037: ノードエディタの DSP パラメータ制御と処理](0037-node-editor-dsp-parameter-controls-and-processing.md)
