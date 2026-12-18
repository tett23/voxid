# ADR 0075: デザイン原則: アイコンを文字や Unicode 記号で代替せず SVG ベクターアイコンで描画する

Status: proposed

## 文脈

voxid の GUI（`voxid-gui`）は GPUI 上に構築されており、[ADR 0029](0029-gui-fader-snap-picker-search-and-vector-icons.md) で閉じるボタンと折りたたみボタンの一部を `gpui::canvas` によるベクター描画へ置き換えた。
しかし、アイコン描画方式を統一するデザイン原則が定まっていなかったため、後続の機能追加では再び ASCII 文字や Unicode 記号でアイコンを代替する実装が各所に残っている。

文字や Unicode 記号による代替アイコンは、OS やフォールバックフォントの差異によって大きさ、ベースライン、および字形が崩れやすい。
たとえば、`"x"` や `"×"` や `"●"` や `"■"` や `"<"` や `">"` や `"o"` はフォントのメトリクスに依存するため、ボタン中央に揃わず視覚的な統一感を損ねる。
加えて、検索、設定、フォルダ、追加、削除、再生、および停止などの操作意味が文字装飾と混在し、可読性とアクセシビリティを下げる。

そのため本 ADR では、UI 上のアイコンを文字や Unicode 記号で代替することを禁止し、すべて SVG ベクターアイコン（`gpui::svg()` と `assets/icons/*.svg`）で描画するデザイン原則を定める。
あわせて、既存 UI に残る文字および記号による代替アイコンを共通アイコンモジュール経由の SVG アイコンへ置き換え、関連仕様およびデザイン原則文書へ反映する。

## 調査した事項

`.worktrees/adr-proposals`（`2e37d03`）および `main`（`3e59e9f`）の `crates/voxid-gui/`、`assets/`、`docs/`、ならびに依存中の `gpui`（`0.3.0`）を調査し、以下の事実を確認した。

### 既存のベクター描画およびアセット構成

- [crates/voxid-gui/Cargo.toml](../../crates/voxid-gui/Cargo.toml) は `gpui = "0.3.0"` に依存しており、外部アイコンクレートは導入していない。
- `gpui` 0.3.0 の `gpui::svg()`（`gpui::Svg`）は `.data(&[u8])` によるバイト列からの直接描画と `.path(...)` による `AssetSource` 経由の描画に対応し、`Styled::text_color(rgb(color))` が設定されている場合に単色マスクとして描画する。また、Native 版の `gpui_platform::application()` と WASM 版の `gpui_platform::single_threaded_web()` の双方が `gpui::Application` を返す。
- [assets/icon.svg](../../assets/icon.svg) は存在するが、`assets/icons/` ディレクトリおよび `crates/voxid-gui/src/icons.rs` は存在しない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_vox_monogram_icon`（8520〜8566 行目）は多色グラデーションを含む VOX Monogram ロゴを `gpui::canvas` で描画し、`render_loading_spinner`（8436〜8472 行目）は 36 フレーム周期で回転するスピナーを `gpui::canvas` で描画している。
- 同ファイルの `small_icon_toggle`（8592〜8611 行目）は [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) に基づき最小幅 `24.0` px、最小高さ `24.0` px、および `flex_shrink_0()` を強制している。同ファイル内の `render_close_icon`（8613〜8635 行目）および `render_chevron_icon`（8637〜8663 行目）は `gpui::canvas` の `PathBuilder::stroke(px(1.5))` で 10×10 px の図形を描画し、`render_close_icon` は [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) の `selected-edge-delete-btn`（1207 行目）および `inline-graph-param-close`（1489 行目）でも利用されている。

### 既存の文字および Unicode 記号による代替アイコン箇所

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) および [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs)（行番号は `.worktrees/adr-proposals` `2e37d03` 基準）には、以下の文字および記号代替アイコンが存在する。

| 区分 | 箇所と識別子 | 現状の表示 | 行位置 |
| --- | --- | --- | --- |
| 閉じるアイコン | `settings-close` | `"x"` | [app.rs](../../crates/voxid-gui/src/app.rs#L8108) |
| キャンセルアイコン | `loading-cancel-btn` | `"×"` | [app.rs](../../crates/voxid-gui/src/app.rs#L8339) |
| 削除アイコン | `insp-duck-rm-{rule_id}` | `"×"` | [app.rs](../../crates/voxid-gui/src/app.rs#L5778-L5782) |
| 録音状態アイコン | `recording_toggle_presentation`（待機時） | `"● REC"` | [app.rs](../../crates/voxid-gui/src/app.rs#L276) |
| 録音停止アイコン | `recording_toggle_presentation`（録音中） | `"■ Stop ({})"` | [app.rs](../../crates/voxid-gui/src/app.rs#L264) |
| 右ペイン開閉矢印 | `right_pane_toggle_label`（`toggle-right-pane`） | `"Show Voice >"` / `"< Hide Voice"` | [app.rs](../../crates/voxid-gui/src/app.rs#L1038-L1044) |
| ページ送り矢印 | `se-page-prev` / `se-page-next` | `"<"` / `">"` | [app.rs](../../crates/voxid-gui/src/app.rs#L7921-L7935) |
| 追加アイコン | `asset-add-{id}` | `"+"` | [app.rs](../../crates/voxid-gui/src/app.rs#L4134) |
| ズームアイコン | `zoom-out` / `zoom-in` | `"-"` / `"+"` | [node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L616-L635) |
| ポート接続ピン | `port-in-*` / `port-out-*` | `"o {port_name}"` / `"{port_name} o"` | [node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1008-L1035) |
| 先頭 `+` / `-` 装飾 | `render_io_picker_buttons`、サイドバー、インスペクタ、EQ、右ペイン、およびノード追加バー | `"+ Input"`, `"+ Output"`, `"+ Group"`, `"+ Register"`, `"+ Register Asset"`, `"+ Duck"`, `"+ Band"`, `"- Band"`, `"+ Add Voice Conversion"`, `"+ New"`, `"+ {node}"` | [app.rs](../../crates/voxid-gui/src/app.rs#L1244-L7322), [node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L545) |

### 既存テストおよび文書への影響

- [crates/voxid-gui/tests/adr0047_rec_button_and_category.rs](../../crates/voxid-gui/tests/adr0047_rec_button_and_category.rs)（117, 122 行目）は `recording_toggle_presentation` の `label` に対して `"● REC"` および `"■ Stop (01:05)"` をアサートしている。
- [crates/voxid-gui/tests/adr0048_remove_pipeline.rs](../../crates/voxid-gui/tests/adr0048_remove_pipeline.rs)（103, 127, 169 行目）は `right_pane_toggle_label()` に対して `"Show Voice >"` および `"< Hide Voice"` をアサートしている。
- [docs/mockups/README.md](../mockups/README.md)（17〜37 行目）には「デザイン原則」節があるが、アイコン描画方式に関する原則は記載されていない。[docs/specifications.md](../specifications.md)（255〜306 行目）の「GUI」節も同様である。

## 実装すること

### 1. デザイン原則の明文化と適用範囲の区別

「UI 上のアイコンは ASCII 文字や Unicode 記号で代替せず、すべて SVG ベクターアイコン（`gpui::svg()` と `assets/icons/*.svg`）で描画する」を `voxid` の GUI デザイン原則として定める。
この原則は [ADR 0029](0029-gui-fader-snap-picker-search-and-vector-icons.md) の「記号テキストのベクターアイコン化」を拡張および統一するものであり、閉じる、再生、停止、録音ドット、設定、追加、削除、ズーム、矢印、折りたたみ、検索、ミュート、フォルダ、およびポートピンを含むすべての UI アイコンへ適用する。

一方で、SVG アイコンと正当な文字表現を混同しないよう、対象と例外を次の基準で明確に区別する。

1. **禁止対象（SVG アイコン必須）**: 操作や状態の意味を 1 文字から数文字の ASCII 文字（`"x"`, `"X"`, `"+"`, `"-"`, `"<"`, `">"`, `"v"`, `"^"`, `"o"`）または Unicode 記号（`"×"`, `"●"`, `"■"`, `"▶"`, `"◀"`, `"▼"`, `"▲"`, `"▾"`, `"▸"`, `"⚙"`, `"🔍"`, `"📌"`, `"📁"`, `"✓"`, `"✕"` 等）で表す単独アイコン要素、およびテキストラベルの先頭または末尾にアイコン代替として結合した記号接頭辞または接尾辞（`"● "`, `"■ "`, `"< "`, `" >"`, `"+ "`, `"- "`, `"o "`, `" o"`）。
2. **許可対象（SVG 置換を求めないもの）**:
   - **単語と略語の操作ラベル**: `ON`, `OFF`, `S`, `D`, `MON`, `BYP`, `EN`, `Pre`, `Post`, `Play`, `Stop`, `Trigger`, `Reset`, `Save`, `Cancel`, `Rename`, `Delete`, `Clear`, `All`, `Settings`, `Refresh`, `Rescan`, `Undo`, `Redo`, `Auto Align` などの文字ラベル（SVG アイコンを並置してもよいが、文字ラベル自体はアイコン代替とみなさない）。
   - **数値の増減記号、符号、単位、および物理記号**: 数値ステップボタンの `"-3"`, `"-1"`, `"0"`, `"+1"`, `"+3"`, `"-5ms"`, `"+5ms"`, `"-0.5s"`, `"+0.5s"`, `"-3 dB"`, `"+3 dB"`, `"-10 ms"`, `"+10 ms"`, `"Q-"`, `"Q+"`, `"-A"`, `"+A"`, `"-H"`, `"+H"`, `"-R"`, `"+R"`, `"-:"`, `"+:"`、ダッキング閾値および DSP パラメータ行（[ADR 0066](0066-dsp-param-row-interactive-sliders.md)、提案中）の純粋な数値減算および加算ステップボタン `"-"` / `"+"`、位相表示 `"Phase φ"`、ならびに数値目盛りや符号付き数値表示（`"-6"`, `"{:+.1}dB"` 等）。ただし、ズーム（`zoom-in` / `zoom-out`）や項目追加（`asset-add-*`）のように操作概念を表す記号はアイコン対象として禁止する。
   - **入力状態と構造化表記**: `"Search..."` などのプレースホルダ末尾の省略記号、`"{query}|"` の入力カーソル、および `"[k] Label"` や `"{name} [{a}+{q}]"` のような構造化文字列。
   - **CLI 出力**: `crates/voxid-cli/` の標準出力、標準エラー出力、および `--help` テキスト（[ADR 0055](0055-cli-help-human-and-ai-json.md)）。
   - **多色ブランドロゴと連続アニメーション**: `assets/icon.svg` に基づく多色グラデーション描画（`render_vox_monogram_icon`）および連続角度アニメーション描画（`render_loading_spinner`）。

### 2. SVG アセット配置と共通アイコンヘルパ（`crates/voxid-gui/src/icons.rs`）

リポジトリ直下の `assets/icons/` ディレクトリに単色ベクターアイコン用の SVG ファイルを配置し、新規モジュール `crates/voxid-gui/src/icons.rs` から `include_bytes!` で埋め込んで `gpui::svg().data(...)` により描画する。
`gpui::svg().data(...)` と `include_bytes!` の組み合わせを採用することで、Native、ブラウザ試用版（WASM）、および `AssetSource` を登録しない `#[gpui::test]` 環境のすべてで実行時ファイル探索に依存せず同一の描画経路を保てる。

`gpui::Svg` は `style.text.color` が `None` の場合に描画を行わないため、`render_svg_icon(kind: IconKind, size_px: f32, color: u32)` は必ず `.size(px(size_px))`、`.flex_shrink_0()`、および `.text_color(rgb(color))` を付与する。
アイコンサイズおよび色は [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の定義済みトークン（`ICON_SIZE_XS_PX = 10.0`、`ICON_SIZE_SM_PX = 12.0`、`ICON_SIZE_MD_PX = 14.0`、および `TEXT_PRIMARY`、`TEXT_MUTED`、`TEXT_ON_ACCENT = 0xffffff`、`ACCENT_BLUE`、`ACCENT_GREEN`、`ACCENT_AMBER`、`ACCENT_RED`）のみを用いる。

初期の標準アイコンセットとして次の 16 種を `assets/icons/` に配置する。

| `IconKind` バリアント | ファイル名 | 主な用途 |
| --- | --- | --- |
| `Close` | `assets/icons/close.svg` | モーダル閉じる、検索クリア、項目削除、ローディング中断 |
| `ChevronLeft` | `assets/icons/chevron-left.svg` | ページ前送り、右ペイン折りたたみ（`Hide Voice`） |
| `ChevronRight` | `assets/icons/chevron-right.svg` | グループ折りたたみ、ページ次送り、右ペイン展開（`Show Voice`） |
| `ChevronDown` | `assets/icons/chevron-down.svg` | グループ展開、ドロップダウン指示 |
| `Plus` | `assets/icons/plus.svg` | アセット追加、`Input` / `Output` / `Group` / `Band` / `Duck` / `New` / ノード追加 |
| `Minus` | `assets/icons/minus.svg` | バンド削除（`Band` 削除） |
| `ZoomIn` | `assets/icons/zoom-in.svg` | ノードエディタ拡大 |
| `ZoomOut` | `assets/icons/zoom-out.svg` | ノードエディタ縮小 |
| `RecordDot` | `assets/icons/record-dot.svg` | 録音待機ボタン（`REC`） |
| `StopSquare` | `assets/icons/stop-square.svg` | 録音停止ボタン（`Stop`）、再生停止アイコン |
| `PlayTriangle` | `assets/icons/play.svg` | 再生、試聴、BGM 再生アイコン |
| `PortPin` | `assets/icons/port-pin.svg` | ノード入出力ポートの円形ピン |
| `Search` | `assets/icons/search.svg` | ピッカー検索欄、アセット検索欄、SE 検索欄の先頭アイコン |
| `Settings` | `assets/icons/settings.svg` | 上部バー `Settings` ボタンのアイコン |
| `Folder` | `assets/icons/folder.svg` | `Settings` モーダルの `Choose Folder...` ボタンアイコン |
| `VolumeMute` | `assets/icons/volume-mute.svg` | ミュートおよび音声無効状態の補助アイコン |

### 3. 既存 UI の文字および記号代替アイコンの SVG 置換と既存ベクター描画の統合

調査で特定した既存の文字および記号代替アイコンを、すべて `icons::render_svg_icon` を用いる構成へ置き換える。
あわせて、`app.rs` にある `small_icon_toggle` と `pill_button` 系の共通ヘルパを拡張し、単独アイコンボタンおよびアイコン付きテキストボタンの双方が重複コードなしに [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の `button_target_spec` を満たすようにする。

1. **単独アイコンボタン**: `settings-close`（`"x"`）、`loading-cancel-btn`（`"×"`）、`insp-duck-rm-{rule_id}`（`"×"`）、および `asset-add-{id}`（`"+"`）を `small_icon_toggle` と `Close` または `Plus` アイコンへ置き換える。また `se-page-prev`（`"<"`）と `se-page-next`（`">"`）は `small_icon_toggle` と `ChevronLeft` または `ChevronRight` へ、`zoom-out`（`"-"`) と `zoom-in`（`"+"`）は `pill_icon_button` と `ZoomOut` または `ZoomIn` へ置き換える。
2. **アイコンとラベルの分離結合**:
   - `recording_toggle_presentation` は `label` を `"REC"`、`"Stop (MM:SS)"`、または `"REC (Desktop Only)"` の純粋テキストとし、先頭の `"● "` と `"■ "` を `icon: Option<IconKind>`（`RecordDot`、`StopSquare`、または `None`）へ分離して `recording-toggle` 内で水平配置する。
   - `right_pane_toggle_presentation(collapsed: bool)` を新設して `(IconKind::ChevronRight, "Show Voice")` または `(IconKind::ChevronLeft, "Hide Voice")` を返し、`VoxidApp::right_pane_toggle_label(&self)` はそのラベル部分を返すよう委譲し、`toggle-right-pane` 内で SVG アイコンとラベルを水平配置する。
   - `"+ Input"`, `"+ Output"`, `"+ Group"`, `"+ Register"`, `"+ Register Asset"`, `"+ Duck"`, `"+ Band"`, `"- Band"`, `"+ Add Voice Conversion"`, `"+ New"`, および `"+ {node}"` は先頭の `"+"` または `"-"` 文字を削除し、`Plus` または `Minus` の SVG アイコン付きボタン（`pill_button_with_icon` または `small_toggle_with_icon`）へ変更する。
   - ノードエディタの `port-in-*` と `port-out-*` は `"o {port_name}"` と `"{port_name} o"` を廃止し、`PortPin` SVG アイコンとポート名テキストを横並び（`gap_1`）で配置する。
3. **検索、設定、およびフォルダへの標準アイコン付与**: `picker-search-bar`、`asset-search-input`、および `se-search-box` の先頭に `Search` アイコンを配置し、`settings-toggle` に `Settings` アイコン、`recording-choose-folder` に `Folder` アイコンを添える。
4. **既存 `gpui::canvas` 単色アイコンの SVG 統合**: [ADR 0029](0029-gui-fader-snap-picker-search-and-vector-icons.md) で導入された `render_close_icon` および `render_chevron_icon` の内部実装を `icons::render_svg_icon` 呼び出し（`IconKind::Close`、`IconKind::ChevronRight`、`IconKind::ChevronDown`）へ統一し、静的単色アイコンの二重管理を解消する。

### 4. 関連テストおよび文書（`docs/specifications.md` 等）の更新

本 ADR の実装時に、[crates/voxid-gui/tests/adr0047_rec_button_and_category.rs](../../crates/voxid-gui/tests/adr0047_rec_button_and_category.rs) の `"● REC"` と `"■ Stop (01:05)"` のアサーションおよび [crates/voxid-gui/tests/adr0048_remove_pipeline.rs](../../crates/voxid-gui/tests/adr0048_remove_pipeline.rs) の `"Show Voice >"` と `"< Hide Voice"` のアサーションを、純粋テキストと `IconKind` を検証する形へ更新する。
あわせて、本 ADR の採択記録時に [ADR 0029](0029-gui-fader-snap-picker-search-and-vector-icons.md)、[ADR 0047](0047-prominent-foley-rec-button-and-recorded-category.md)、および [ADR 0048](0048-remove-sidebar-conversion-pipeline.md) へ一部置換の注記を加える。

文書については、[docs/specifications.md](../specifications.md) の「GUI」節および [docs/mockups/README.md](../mockups/README.md) の「デザイン原則」節へ追記する。
追記内容には、UI アイコンの文字や記号による代替禁止、SVG ベクター描画、`assets/icons/*.svg` と `icons.rs` への集約、および数値記号や CLI との区別を含める。

## 実装しないこと

- 外部アイコンフォントクレート（`lucide-icons` やフォント埋め込みクレート等）やランタイムの外部 SVG ダウンロード機能の追加。
- 単語や略語による操作ラベル（`ON`, `OFF`, `S`, `D`, `MON`, `BYP`, `EN`, `Pre`, `Play`, `Stop`, `Trigger` 等）のテキスト廃止。
- 数値の増減記号および符号（`"-3"`, `"+1"`, `"-0.5s"`, `"+5ms"`, `"Q-"`, `"Q+"`, `"-A"`, `"+A"`, および DSP パラメータ行やダッキングの純粋数値ステップ `"-"` / `"+"`）の SVG アイコン化。
- `crates/voxid-cli/` の CLI 出力形式の変更、および多色グラデーションの `render_vox_monogram_icon` や動的フレーム駆動の `render_loading_spinner` の `gpui::svg()` 化。

## 型とデータ構造

`crates/voxid-gui/src/icons.rs`（新規）および `crates/voxid-gui/src/app.rs` の関連型と関数を次の構成とする。

```rust
// crates/voxid-gui/src/icons.rs
use gpui::{IntoElement, Styled, px, rgb, svg};

pub const ICON_SIZE_XS_PX: f32 = 10.0;
pub const ICON_SIZE_SM_PX: f32 = 12.0;
pub const ICON_SIZE_MD_PX: f32 = 14.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconKind {
    Close,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    Plus,
    Minus,
    ZoomIn,
    ZoomOut,
    RecordDot,
    StopSquare,
    PlayTriangle,
    PortPin,
    Search,
    Settings,
    Folder,
    VolumeMute,
}

impl IconKind {
    pub const ALL: [IconKind; 16] = [
        IconKind::Close,
        IconKind::ChevronLeft,
        IconKind::ChevronRight,
        IconKind::ChevronDown,
        IconKind::Plus,
        IconKind::Minus,
        IconKind::ZoomIn,
        IconKind::ZoomOut,
        IconKind::RecordDot,
        IconKind::StopSquare,
        IconKind::PlayTriangle,
        IconKind::PortPin,
        IconKind::Search,
        IconKind::Settings,
        IconKind::Folder,
        IconKind::VolumeMute,
    ];

    #[must_use]
    pub const fn asset_rel_path(self) -> &'static str;

    #[must_use]
    pub const fn svg_bytes(self) -> &'static [u8];
}

/// Renders an embedded monochrome SVG icon tinted by a palette color token.
pub fn render_svg_icon(kind: IconKind, size_px: f32, color: u32) -> impl IntoElement {
    svg()
        .data(kind.svg_bytes())
        .size(px(size_px))
        .flex_shrink_0()
        .text_color(rgb(color))
}
```

`crates/voxid-gui/src/app.rs` のボタン共通ヘルパおよび表示モデルを次のように更新する。

```rust
// crates/voxid-gui/src/app.rs
pub const TEXT_ON_ACCENT: u32 = 0xffffff;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingTogglePresentation {
    pub icon: Option<crate::icons::IconKind>,
    pub label: String,
    pub style: RecordingToggleStyle,
    pub bg_color: u32,
    pub border_color: u32,
    pub text_color: u32,
    pub hover_bg_color: u32,
    pub hover_border_color: u32,
}

#[must_use]
pub const fn right_pane_toggle_presentation(
    collapsed: bool,
) -> (crate::icons::IconKind, &'static str) {
    if collapsed {
        (crate::icons::IconKind::ChevronRight, "Show Voice")
    } else {
        (crate::icons::IconKind::ChevronLeft, "Hide Voice")
    }
}

pub(crate) fn pill_icon_button(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    active: bool,
) -> gpui::Stateful<gpui::Div>;

pub(crate) fn pill_button_with_icon(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div>;

pub(crate) fn small_toggle_with_icon(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div>;
```

## 不変条件

- `I1`: `crates/voxid-gui/src/app.rs` および `crates/voxid-gui/src/node_editor.rs` の非テスト描画コードには、禁止対象の文字や記号による代替アイコン（`"x"`, `"×"`, `"<"`, `">"`, `"● REC"`, `"■ Stop"`, `"< Hide Voice"`, `"Show Voice >"`, `"o {port}"`, `"{port} o"`, `zoom-in` と `zoom-out` の `"+"` と `"-"`, `asset-add-*` の `"+"`, および `"+ "` や `"- "` 接頭辞付き操作ボタン、ならびに `φ` 以外の非 ASCII 記号を含む UI 文字列）が 0 件であり、対象アイコンはすべて `icons::render_svg_icon`（`gpui::svg()`）で描画される。
- `I2`: `IconKind::ALL` に含まれる全 16 バリアントは対応するファイルが `assets/icons/*.svg` に実在し、`svg_bytes()` が該当ファイルと一致し `<svg` と `viewBox=` を含み、かつ GUI 内の `render_svg_icon` 呼び出しは定義済みサイズトークン（`ICON_SIZE_XS_PX`, `ICON_SIZE_SM_PX`, `ICON_SIZE_MD_PX`）および定義済み色トークン定数（または `RecordingTogglePresentation::text_color` 等の状態色トークン）を用いる。
- `I3`: `small_icon_toggle`、`small_toggle_with_icon`、`pill_icon_button`、および `pill_button_with_icon` は、[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の `button_target_spec` に従い最小幅 `24.0` px 以上かつ最小高さ `24.0` px 以上（`pill_*` 系は最小高さ `28.0` px 以上）とアイコンの `flex_shrink_0()` を維持する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `app.rs` および `node_editor.rs` の非テスト描画ソース全文 | 禁止対象の文字および記号代替アイコンが 0 件であり、許可対象（数値増減、単語ラベル、プレースホルダ）以外が検出されない | `I1` |
| `IconKind::ALL` の各バリアント（0 件欠損、全 16 種） | `assets/icons/<name>.svg` が実在し、`svg_bytes()` が有効な SVG 要素を含み、`render_svg_icon` がトークン化されたサイズと色で `gpui::Svg` を構築する | `I2` |
| `recording_toggle_presentation`（待機、録音中、ブラウザ試用）および `right_pane_toggle_presentation`（折りたたみ、展開） | 記号文字を含まない純粋ラベルと対応する `Option<IconKind>` または `IconKind` を返す | `I1, I2` |
| `small_icon_toggle`（10×10 または 12×12 アイコン）および `pill_icon_button` / `pill_button_with_icon` | 最小クリック領域 `24.0×24.0` px 以上（`pill_*` は高さ `28.0` px 以上）を保ち、狭幅でも縮小しない | `I3` |

## 受けいれ条件

- `A1`: 静的ソース検査テストにより、`app.rs` と `node_editor.rs` の非テスト描画コードに禁止された文字および記号代替アイコンが残存しないことを検証できる。
- `A2`: 単体テストおよび `#[gpui::test]` により、`IconKind::ALL` 全 16 種の SVG ファイル実在と妥当性、ならびにサイズと色トークンを適用した描画が成功することを検証できる。
- `A3`: [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の `InteractiveButtonKind` と共通ボタンヘルパのテストにより、アイコン専用ボタンおよびアイコン付きボタンが最小ターゲットサイズを維持することを検証できる。
- `A4`: `cargo test -p voxid-gui` がパスし、さらに Native ウィンドウおよびブラウザ試用版（WASM）のビルドが成功して全置換箇所（閉じる、録音ドット、停止、矢印、ズーム、追加、削除、ポートピン、検索、設定、フォルダ）が SVG アイコンとして描画される。

## テスト設計

`crates/voxid-gui/tests/adr0075_svg_icons.rs`（新規）および `crates/voxid-gui/src/icons.rs` の `#[cfg(test)]` モジュールで以下を検証する。

- `adr0075_i1_a1_no_text_fallback_icons_in_gui_sources`: `include_str!("../src/app.rs")` と `include_str!("../src/node_editor.rs")` の非テスト領域を検査し、禁止された文字および記号代替パターン（`"x"`, `"×"`, `"<"` と `">"`, `"● REC"`, `"■ Stop"`, `"< Hide Voice"`, `"Show Voice >"`, `"o {port}"`, `"{port} o"`, `zoom-in` と `zoom-out` の `"+"` と `"-"`, `asset-add` の `"+"`, `"+ Input"` 等、および `φ` 以外のアイコン用途 Unicode 記号）が 0 件であることをアサートする（`I1, A1`）。
- `adr0075_i2_a2_all_svg_icon_assets_exist_and_valid`: `IconKind::ALL` を走査して `CARGO_MANIFEST_DIR/../../assets/icons/*.svg` の実在、`svg_bytes()` とのバイト一致、`<svg` および `viewBox=` の存在、ならびに `render_svg_icon` 呼び出し箇所がサイズ定数と色トークンを使用していることを検証する（`I2, A2`）。
- `adr0075_i1_i2_recording_and_right_pane_presentations_use_icon_kind`: `recording_toggle_presentation` と `right_pane_toggle_presentation` が文字記号を含まないラベルと適切な `IconKind` を返すことを検証する（`I1, I2`）。
- `adr0075_i3_a3_icon_buttons_meet_wcag_target_size`: `small_icon_toggle`、`small_toggle_with_icon`、`pill_icon_button`、`pill_button_with_icon` に対応するレイアウト仕様定数および `#[gpui::test]` 描画境界が [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の `24.0×24.0` px（主要ボタン高さ `28.0` px）を満たすことを検証する（`I3, A3`）。

既存の [adr0047_rec_button_and_category.rs](../../crates/voxid-gui/tests/adr0047_rec_button_and_category.rs) および [adr0048_remove_pipeline.rs](../../crates/voxid-gui/tests/adr0048_remove_pipeline.rs) も新しい `RecordingTogglePresentation` と `right_pane_toggle_presentation` へ更新する。
あわせて、`cargo test -p voxid-gui`、`cargo check -p voxid-gui --target wasm32-unknown-unknown`、および `native-window` ビルドが成功することを確認する（`A4`）。

## トレードオフ

`assets/icons/*.svg` を `include_bytes!` で埋め込み `gpui::svg().data(...)` で描画する方式は、バイナリサイズが数 KiB 増加し、多色 SVG ではなく単色マスク（`text_color` 着色）に制約される。
しかし、外部クレート追加なしで Native、WASM、およびテスト環境を完全に統一でき、フォント差異による位置ずれやアイコン崩壊を根絶できる利点が上回る。
多色グラデーションが必要なブランドロゴ（`assets/icon.svg`）のみ `render_vox_monogram_icon` を維持することで表現力と一貫性を両立する。

## 参考文献

- [ADR 0029: GUI フェーダースナップ、ピッカー検索・閉じる操作、およびベクターアイコン化](0029-gui-fader-snap-picker-search-and-vector-icons.md)
- [ADR 0047: フォーリー録音ボタンの独立強調配置と Recorded カテゴリ表記の統一](0047-prominent-foley-rec-button-and-recorded-category.md)
- [ADR 0048: 右サイドバーの Conversion Pipeline 削除と Voice Profiles / Voice Conversion への整理](0048-remove-sidebar-conversion-pipeline.md)
- [ADR 0055: CLI ヘルプの人間向け整理と `--help --ai` JSON スキーマ](0055-cli-help-human-and-ai-json.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0066: DSP パラメータ編集行へのインタラクティブスライダー追加と 1 ドラッグ 1 Undo 履歴](0066-dsp-param-row-interactive-sliders.md)
