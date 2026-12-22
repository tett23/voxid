# ADR 0060: メインペイン・EQ パネル・下部 BGM/SE デッキの高さドラッグ調整スプリッタ

Status: superseded-pending [{"part":"実装すること / 3.、A2（deck-height-divider とデッキを常に置く部分）","by":["docs/adr/0232-toggle-bottom-deck-from-center-toolbar.md"],"kind":"replace"}]

## 文脈

voxid の GUI では、作業内容に応じて中央ペインや下部パネルに求める画面面積が異なる。
音声ルーティングやエフェクトグラフを編集するときはノードエディタを広く表示したい一方、音量やクリッピングを確認するときは 2D 波形領域を広く見たい。
同様に、パラメトリック EQ の微調整時には EQ パネルを縦に広げたく、効果音パッドを多数扱う場面では下部 BGM/SE デッキを広く使いたい。

しかし現状のレイアウトでは、これら 3 箇所の高さと比率がすべて固定されている。
中央ペインの `Split` モードはノードエディタと 2D 波形の高さ比率が 1:1 に固定され、EQ パネルと下部 BGM/SE デッキは内容に応じた固定高さで描画される。
そのため、ウィンドウ全体の高さを変えても各領域の面積配分をユーザーが調整できない。

そこで本 ADR では、これら 3 箇所の境界に水平ドラッグハンドルを配置し、ポインタの縦方向ドラッグによって高さと分割比率を連続的に調整して設定へ永続化する仕組みを定める。

## 調査した事項

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) および [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) を調査し、現状のレイアウトと設定保存について以下の事実を確認した。

- `CenterPaneMode::Split`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6418-L6443)）は、ノードエディタ側のコンテナと `waveform-scroll-split` の両方に `.flex_1()` と `.min_h(px(0.0))` を設定しており、境界のドラッグハンドルを持たず上下比率が 1:1 に固定されている。
- `render_center_pane`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6454-L6456)）は、`self.show_eq_panel` が `true` の場合に `self.render_eq_panel(cx)` を中央ペイン縦列の末尾へ追加する。
- `render_eq_panel`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6700-L7056)）は、ルートコンテナに `.flex_shrink_0()` のみを指定して高さを明示せず、内部のカーブ描画領域 `curve_box` を固定高さ（`110.0` px）で描画しており、上端に高さ調整ハンドルを持たない。
- `VoxidApp::render`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L7336-L7495)）は、ルート要素の `on_mouse_move` と `on_mouse_up` で `dragging_fader` を追跡し（[app.rs](../../crates/voxid-gui/src/app.rs#L7470-L7480)）、メイン行の下に `self.render_bottom_bgm_se_deck(cx)`（[app.rs](../../crates/voxid-gui/src/app.rs#L7495)）を配置している。
- `render_bottom_bgm_se_deck`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L7715-L8017)）は、固定または可変の高さ制御や上端のドラッグハンドルを持たず、内容依存の高さで描画される。
- ドラッグ状態フィールドとして `VoxidApp`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L488-L492)）は `dragging_fader` と `eq_dragging_band` を保持している。
- `VoxidConfig`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L18-L57)）は `window_bounds` など GUI の配置設定を `#[serde(default)]` 付きで保持している。
- GUI 側の設定保存は `pending_save`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L117)）を介した非同期保存と `flush_pending_save`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L6573)）で行われている。

## 実装すること

### 1. `CenterPaneMode::Split` の上下比率ドラッグ調整

`CenterPaneMode::Split` のノードエディタ領域と 2D 波形領域の境界に、ID `split-divider` と上下リサイズカーソル（`cursor_row_resize`）を持つ水平ドラッグハンドルを配置する。
ドラッグ操作により上下比率 `split_ratio: f32`（既定値 `0.5`）を更新し、許容範囲 `[0.2, 0.8]` にクランプする。

分割領域のレイアウトでは、`split_body_bounds`（`Split` ボディ全体の描画矩形）の高さからハンドル高さを差し引いた利用可能高さに対し、ノードエディタ領域へ `split_ratio` 分の高さを割り当て、残りを `waveform-scroll-split` に割り当てる。

### 2. EQ パネル上端の高さドラッグ調整

`self.show_eq_panel == true` のとき、`render_eq_panel` の直上に ID `eq-height-divider` と `cursor_row_resize` を持つ水平ドラッグハンドルを配置する。
ドラッグ操作により EQ パネル高さ `eq_panel_height_px: f32`（既定値 `220.0` px）を更新し、許容範囲 `[160.0, 420.0]` px にクランプする。

EQ パネル内部では、`curve_box` を固定 `110.0` px ではなく `.flex_1().min_h(px(64.0))` として追従させ、パネル全体の高さ変更に合わせて EQ カーブ描画領域が伸縮するようにする。

### 3. 下部 BGM/SE デッキ上端の高さドラッグ調整

`render_bottom_bgm_se_deck` の直上（メイン行と下部デッキの境界）に ID `deck-height-divider` と `cursor_row_resize` を持つ水平ドラッグハンドルを配置する。
ドラッグ操作により下部デッキ高さ `deck_height_px: f32`（既定値 `148.0` px）を更新し、許容範囲 `[96.0, 320.0]` px にクランプする。

下部デッキを `.h(px(effective_deck_height))` で固定配置することで、ウィンドウ全体の高さから下部デッキ高さを差し引いた残余がメイン行（`render_sidebar`、`render_center_pane`、`render_right_pane`）の高さとして連動して伸縮する。
下部デッキ内の SE パッド領域は、高さ超過時に縦スクロール（`overflow_y_scroll`）またはクリップで収まるようにする。

### 4. ドラッグ干渉の防止とメイン領域潰れ防止

各水平ドラッグハンドルの `on_mouse_down` では `cx.stop_propagation()` を呼び出し、ノードエディタのノードドラッグ、キャンバス選択、EQ カーブドラッグ、および他パネル選択へイベントが伝播しないようにする。
ドラッグ開始後は `VoxidApp::render` のルート要素上の `on_mouse_move`、`on_mouse_up`、および新規追加する `on_mouse_up_out` でポインタ移動と確定を追跡する。

`pane_height_drag.is_some()` の間は、ルート要素の `dragging_fader` 処理および子要素（`node_editor`、`eq_curve`、`fader`）の `on_mouse_move` ハンドラで対象操作を抑止する。
さらに、小さなウィンドウ高さでパネルを拡大しても中央ペインのメイン表示領域（ツールバーおよびノードまたは波形ボディ）が潰れないよう、メイン領域の最小確保高さを `MAIN_PANE_MIN_HEIGHT_PX = 120.0` px として実効高さを制約する。

### 5. `VoxidConfig` への永続化と起動時復元

`VoxidConfig`（`crates/voxid/src/config.rs`）に `UiLayoutConfig`（`split_ratio: f32`、`eq_panel_height_px: f32`、`deck_height_px: f32`）を追加し、`#[serde(default)]` により既存設定ファイルとの後方互換性を維持する。
各フィールドの既定値は `0.5`、`220.0`、`148.0` とする。

ドラッグ中は描画用の `VoxidApp` 状態のみを更新し、ドラッグ確定時（`on_mouse_up` および `on_mouse_up_out`）にクランプ済みの値を `bridge.set_ui_layout(UiLayoutConfig)` へ渡して `VoxidConfig` を更新し、`pending_save` による非同期保存を予約する。
アプリ起動時（`VoxidApp::new_with_config`）および設定ロード時には `UiLayoutConfig` をクランプした上で `VoxidApp` の各フィールドへ復元する。

## 実装しないこと

- 左サイドバーや右ペインの横幅を変更する垂直スプリッタの追加。
- ダブルクリックによる既定値リセットやキーボードショートカットによる高さ操作。
- `CenterPaneMode::Waveform2D` および `CenterPaneMode::NodeEditor` の単体表示モードにおける分割ハンドル表示。

## 型とデータ構造

### `crates/voxid/src/config.rs`

`VoxidConfig` に `ui_layout: UiLayoutConfig` フィールド（`#[serde(default)]`）を追加し、`UiLayoutConfig` と既定値・クランプ定数を定義する。

```rust
pub const SPLIT_RATIO_MIN: f32 = 0.2;
pub const SPLIT_RATIO_MAX: f32 = 0.8;
pub const SPLIT_RATIO_DEFAULT: f32 = 0.5;

pub const EQ_PANEL_HEIGHT_MIN_PX: f32 = 160.0;
pub const EQ_PANEL_HEIGHT_MAX_PX: f32 = 420.0;
pub const EQ_PANEL_HEIGHT_DEFAULT_PX: f32 = 220.0;

pub const DECK_HEIGHT_MIN_PX: f32 = 96.0;
pub const DECK_HEIGHT_MAX_PX: f32 = 320.0;
pub const DECK_HEIGHT_DEFAULT_PX: f32 = 148.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiLayoutConfig {
    pub split_ratio: f32,
    pub eq_panel_height_px: f32,
    pub deck_height_px: f32,
}

impl Default for UiLayoutConfig {
    fn default() -> Self {
        Self {
            split_ratio: SPLIT_RATIO_DEFAULT,
            eq_panel_height_px: EQ_PANEL_HEIGHT_DEFAULT_PX,
            deck_height_px: DECK_HEIGHT_DEFAULT_PX,
        }
    }
}
```

### `crates/voxid-gui/src/bridge.rs` と `crates/voxid-gui/src/app.rs`

`GuiBridge`（`crates/voxid-gui/src/bridge.rs`）に `pub fn set_ui_layout(&mut self, layout: UiLayoutConfig)` を追加し、クランプ済みの値を `config.ui_layout` へ反映して `self.pending_save = true` を設定する。

`crates/voxid-gui/src/app.rs` にはメイン領域保護定数、ドラッグ状態型、および `VoxidApp` フィールドを追加する。

```rust
pub const MAIN_PANE_MIN_HEIGHT_PX: f32 = 120.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneHeightDragTarget {
    SplitRatio,
    EqPanelHeight,
    BottomDeckHeight,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneHeightDragState {
    pub target: PaneHeightDragTarget,
    pub start_mouse_y: f32,
    pub start_value: f32,
    pub container_height_px: f32,
}
```

`VoxidApp` には以下を保持する。

- `pub split_ratio: f32`
- `pub eq_panel_height_px: f32`
- `pub deck_height_px: f32`
- `pub pane_height_drag: Option<PaneHeightDragState>`
- `split_body_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>`
- `center_pane_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>`
- `window_root_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>`

ドラッグ中の値更新は純粋関数として切り出し、テストから直接検証できるようにする。
なお、`apply_pane_height_drag` は `SplitRatio` 計算時に `container_height_px <= 0.0`（または非有限値）であればゼロ除算を避けて `start_value` をクランプした値を返す。

- `clamp_split_ratio(ratio: f32) -> f32`
- `clamp_eq_panel_height(height_px: f32) -> f32`
- `clamp_deck_height(height_px: f32) -> f32`
- `apply_pane_height_drag(drag: PaneHeightDragState, current_mouse_y: f32) -> f32`
- `effective_panel_height(desired_px: f32, min_px: f32, available_px: f32, min_main_px: f32) -> f32`

## 不変条件

- `I1`: 任意のドラッグ位置とコンテナ高さに対して、`split_ratio` は `[0.2, 0.8]`、`eq_panel_height_px` は `[160.0, 420.0]`、`deck_height_px` は `[96.0, 320.0]` の範囲内にクランプされ、利用可能高さに対するメイン領域の確保高さが `0.0` 以下に潰れない。
- `I2`: `pane_height_drag` が `Some(...)` である間は、対応する 1 つの対象（`SplitRatio`、`EqPanelHeight`、または `BottomDeckHeight`）のみが更新され、他パネル選択、ノードドラッグ、フェーダードラッグ、および EQ カーブドラッグは開始および更新されない。
- `I3`: `ui_layout` が省略された旧 `VoxidConfig` は既定値（`0.5`、`220.0`、`148.0`）でデシリアライズされ、起動時復元では各値が許容範囲へクランプされた上で `VoxidApp` に適用され、ドラッグ確定時（`on_mouse_up` または `on_mouse_up_out`）に `VoxidConfig` 更新と `pending_save` が予約される。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `split-divider` を上端または下端を超えてドラッグ（比率 0.0 または 1.0 相当） | `split_ratio` が `0.2` または `0.8` にクランプされる | I1 |
| `container_height_px <= 0.0` で `SplitRatio` ドラッグを評価 | ゼロ除算やパニックを起こさず `start_value` のクランプ値を返す | I1 |
| `eq-height-divider` を上下極端位置へドラッグ（80 px または 600 px 相当） | `eq_panel_height_px` が `160.0` または `420.0` にクランプされる | I1 |
| `deck-height-divider` を上下極端位置へドラッグ（20 px または 500 px 相当） | `deck_height_px` が `96.0` または `320.0` にクランプされる | I1 |
| 小さいウィンドウ高さ（例: 360 px）で EQ や下部デッキを最大側へドラッグ | 実効高さが制限されメイン領域の確保高さが正の最小値以上に保たれる | I1 |
| いずれかのスプリッタをドラッグ開始し、ポインタがノード領域やフェーダー上を通過 | 対象スプリッタのみが追従し、`dragging_fader`、`eq_dragging_band`、およびノード移動が発火しない | I2 |
| `show_eq_panel == false` の状態 | `eq-height-divider` は描画されず、`CenterPaneMode::Split` と `deck-height-divider` のみが操作可能 | I1, I2 |
| `ui_layout` を含まない旧 `config.toml` の読み込みと範囲外値（例: `split_ratio = 5.0`）の復元 | 省略時は `0.5`、`220.0`、`148.0` で復元され、範囲外値は `[0.2, 0.8]`、`[160.0, 420.0]`、`[96.0, 320.0]` にクランプされる | I3 |
| スプリッタのドラッグ終了（`on_mouse_up` または `on_mouse_up_out`） | `bridge.set_ui_layout` により `VoxidConfig.ui_layout` が更新され `pending_save` が立つ | I3 |

## 受けいれ条件

- `A1`: `CenterPaneMode::Split` 時に `split-divider`（`cursor_row_resize`）が描画され、ドラッグでノードエディタと 2D 波形の上下比率が `[0.2, 0.8]` の範囲で追従する。
- `A2`: `show_eq_panel == true` 時に `eq-height-divider` が描画されて EQ パネル高さが `[160.0, 420.0]` px で調整でき、常時 `deck-height-divider` のドラッグで下部 BGM/SE デッキ高さが `[96.0, 320.0]` px で調整できてメイン領域の高さが連動伸縮する。
- `A3`: ドラッグ中に他パネル選択やノードドラッグと干渉せず、各境界の最小・最大クランプおよびメイン領域潰れ防止の単体テストがすべて通る。
- `A4`: ドラッグ確定後に `VoxidConfig` へ `ui_layout` が保存され、再起動時または設定ロード時にクランプされた高さと比率で復元される（`ui_layout` 未記載の旧設定ファイルもエラーなく読み込める）。

## テスト設計

`crates/voxid-gui` のユニットテスト（`app.rs` 内または専用テストモジュール）に、以下の命名規則でテストを追加する。

- `adr0060_i1_clamp_split_ratio_and_panel_heights`: `split_ratio`（`0.2..=0.8`）、`eq_panel_height_px`（`160.0..=420.0`）、`deck_height_px`（`96.0..=320.0`）の上下限クランプと NaN および負値入力の安全性を検証する。
- `adr0060_i1_effective_height_prevents_main_pane_collapse`: コンテナ高さが小さい場合に `effective_panel_height` がメイン領域の最小高さ（`MAIN_PANE_MIN_HEIGHT_PX = 120.0`）を侵食しないことと、`container_height_px <= 0.0` のゼロ除算ガードを検証する。
- `adr0060_i2_drag_target_isolation_and_delta_direction`: `SplitRatio`（下方向ドラッグで増加）、`EqPanelHeight`（上方向ドラッグで増加）、`BottomDeckHeight`（上方向ドラッグで増加）の符号と、1 つのターゲットのみが更新されることを検証する。
- `adr0060_i3_ui_layout_config_default_compat_and_clamp`: `ui_layout` が欠落した旧 TOML のデシリアライズで既定値（`0.5`、`220.0`、`148.0`）が返ることと、範囲外および NaN を含む設定の復元時にクランプが適用されることを検証する。

手動確認（`A1`, `A2`, `A3`, `A4`）では、実機ウィンドウで `Split` モードと `EQ` パネルを有効にした状態から 3 本の水平スプリッタをそれぞれ上下端にドラッグし、カーソル形状（`row-resize`）、範囲クランプ、ノードエディタ上を通過した際にノード移動が発生しないこと、および再起動後の高さ復元を確認する。

## トレードオフ

`VoxidConfig` への永続化をドラッグ中の毎フレームではなくドラッグ確定時（`on_mouse_up` または `on_mouse_up_out`）に `pending_save` 経由で行う設計は、ドラッグ中のディスク I/O や TOML シリアライズ負荷を発生させずに滑らかな描画を維持できる。
一方で、ドラッグ途中の強制終了時は直前の確定値が残るが、通常のレイアウト操作では問題にならない。

## 参考文献

- なし（既存の [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)、および [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) のレイアウトおよびドラッグ実装に基づく）
