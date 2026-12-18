# ADR 0081: 省略表記および切り詰め表示に対する 450 ms 遅延ホバーツールチップ

Status: proposed

## 文脈

voxid の GUI（`voxid-gui`）は高密度なミキサーとノードエディタを提供するため、各操作部品に `S`、`D`、`EN`、`BYP`、`Del` などの省略表記を多く用いている。
スペース制約のあるサイドバーやノードカードでは、チャンネル名やノード名もコンテナ幅を超えて切り詰められる場合がある。
しかし現状の GUI にはホバーツールチップ機構がなく、初めて画面を見る利用者は各ボタンの略称や隠れた名称の末尾を画面上から読み取れない。

一方で、単純にすべてのボタンへ常時または即時ツールチップを付与すると、別の問題が生じる。
すでに完全な語で表されたボタンや収まっている名称にまでツールチップが出ると視覚的ノイズになり、ポインタ通過のたびに即時表示されるとクリックやドラッグの操作を邪魔する。
また、`VoxidApp` は [ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md) に基づいて未更新時の再描画を抑止しているため、ツールチップ機構も未ホバー時に再描画負荷を増やしてはならない。

そのため本 ADR では、省略表記と切り詰めテキストのみを対象とし、ホバー開始から約 `450` ms 後に最前面オーバーレイとして表示する遅延ツールチップ機構を定める。
あわせて、ウィンドウ端での座標クランプ、クリックとドラッグに対する非干渉性、および純粋な状態遷移とタイマー判定に基づくテスト設計を規定する。

## 調査した事項

`.worktrees/adr-proposals`（コミット `2e37d03`）および `main`（コミット `e2fd53f`）の `crates/voxid-gui/src/` と、依存中の `gpui`（`0.3.0`）を調査し、以下の事実を確かめた。

### 1. 既存の省略表記と切り詰め表示の箇所

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) および [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs) には、次の省略表記と省略表示が存在する（行番号は `.worktrees/adr-proposals` 基準、8 方向略称は `main` 基準）。

| 区分 | 表示文字列 | 要素 ID 例と箇所 | 省略前の意味 |
| --- | --- | --- | --- |
| チャンネルおよびグループ有効化 | `ON` / `OFF` | `grp-en-{gid}`（[app.rs](../../crates/voxid-gui/src/app.rs#L3290)）、`ch-en-{cid}`（[app.rs](../../crates/voxid-gui/src/app.rs#L4691)）、`card-en-{id}`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1134)）ほか | 有効と無効の切替 |
| ソロ | `S` | `grp-solo-{gid}`（[app.rs](../../crates/voxid-gui/src/app.rs#L3305)）、`ch-solo-{cid}`（[app.rs](../../crates/voxid-gui/src/app.rs#L4775)） | Solo モニター切替 |
| ダッキング | `D` | `ch-duck-{cid}`（[app.rs](../../crates/voxid-gui/src/app.rs#L4799)） | Sidechain Ducking 切替 |
| 出力モニター | `MON` | `ch-mon-{cid}`（[app.rs](../../crates/voxid-gui/src/app.rs#L4784)） | Output Monitor 聴取切替 |
| センドタップ | `Pre` / `Post` | `in-tap-*`（[app.rs](../../crates/voxid-gui/src/app.rs#L5470)）、`out-tap-*`（[app.rs](../../crates/voxid-gui/src/app.rs#L5641)） | Pre-Fader / Post-Fader |
| ステレオ定位 | `L` / `R` | `insp-pan-l` / `insp-pan-r`（[app.rs](../../crates/voxid-gui/src/app.rs#L5290-L5300)）、`{id_prefix}pn-l` / `pn-r`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1693-L1706)） | Left / Right パン移動 |
| ノード有効化とバイパス | `EN` / `BYP` | `card-byp-{id}`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1150)）、`inline-node-en` / `byp`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1466-L1472)）、`node-en` / `byp`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1551-L1560)） | Enable / Bypass |
| 削除 | `Del` | `prof-del-{id}`（[app.rs](../../crates/voxid-gui/src/app.rs#L7225)） | Delete（プロファイル削除） |
| 録音 | `● REC` / `REC (Desktop Only)` | `recording_toggle_presentation`（[app.rs](../../crates/voxid-gui/src/app.rs#L252-L276)、[ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) では `REC` 分離を提案中） | Record（フォリー録音開始） |
| ダッキング微調整 | `-R` / `+R`、`-:` / `+:`、`-A` / `+A`、`-H` / `+H` | `insp-duck-rgm/rgp/rtm/rtp/atm/atp/hdm/hdp/rlm/rlp-*`（[app.rs](../../crates/voxid-gui/src/app.rs#L5866-L6074)） | Range / Ratio / Attack / Hold / Release の増減（`-R`/`+R` は文脈で Range と Release の双方に使用） |
| EQ 帯域調整 | `Freq-` / `Freq+`、`Gain-` / `Gain+`、`Q-` / `Q+` | `eq-freq-dn/up`、`eq-gain-dn/up`、`eq-q-dn/up`（[app.rs](../../crates/voxid-gui/src/app.rs#L6955-L7029)） | 中心周波数、ゲイン、Q 値の増減 |
| 8 方向略称（`main` 上） | `FL`、`FR`、`BL`、`BR`、`Mic 0°` | `main` の `BinauralDirectionPreset`（`crates/voxid/src/config.rs:1078-1133`）と `node_editor.rs:2688-2756`（[ADR 0064](0064-binaural-spatialization-itd-ild-hrtf-distance.md)） | Front-Left、Front-Right、Back-Left、Back-Right、マイク正面基準リセット |
| 切り詰め対象名称 | 長いチャンネル名、グループ名、ノード名、プロファイル名 | `ch-name-{cid}`（[app.rs](../../crates/voxid-gui/src/app.rs#L4709)）、`grp-name-{gid}`（[app.rs](../../crates/voxid-gui/src/app.rs#L3249)）、`prof-row-{id}`（[app.rs](../../crates/voxid-gui/src/app.rs#L7171)）、ノードカード見出し（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1115-L1124)）、インラインノード見出し（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1454-L1459)） | 省略前の完全な名称 |

なお、単体のミュートボタン表記 `"M"` は現行の `.worktrees/adr-proposals` および `main` には存在せず、有効と無効の切替には `"ON"` / `"OFF"` が使われている（`"M"` は `node_editor.rs:2132` の EQ 要約文字列 `L{low}/M{mid}/H{high}` にのみ現れる）。
また、切り詰め対象名称の多くは `.overflow_hidden()` のみを持ち、末尾に省略記号 `"…"` を付ける `.truncate()`（`gpui::Styled::truncate`）および切り詰め有無の判定を持っていない。

### 2. GPUI `0.3.0` の `.tooltip(...)` とアプリ側ホバータイマーの比較

依存中の `gpui` `0.3.0` のソースコード（`elements/div.rs`、`window.rs`、および `styled.rs`）を調査し、以下の仕様を確認した。

- `gpui::StatefulInteractiveElement` には `.tooltip(...)`（`div.rs:1728`）および `.tooltip_show_delay(Duration)`（`div.rs:1754`）が存在し、既定の遅延時間は `DEFAULT_TOOLTIP_SHOW_DELAY = 500 ms`（`div.rs:52`）である。
- しかし GPUI 標準の `.tooltip(...)` は、ホバー要素ごとに `Fn(&mut Window, &mut App) -> AnyView` でビューエンティティを生成し、遅延タイマーと `ActiveTooltip` を `gpui` 内部の非公開状態（`InteractiveElementState`）に保持する（`div.rs:3852-4095`）。
- そのため、`VoxidApp` の単体テストや `#[gpui::test]` から「`450 ms` 未満では非表示、`450 ms` 経過後に文言が表示される」状態遷移を純粋に検証できず、OS のマウス移動イベントと背景タイマー待機に依存する。
- 加えて、`div.rs:3946-3948` には「表示後に別要素で遮蔽されてもマウスが境界を出るまでツールチップが残る」既知の課題が明記されており、モーダルやコンテキストメニュー開閉時の即時消去をアプリ側で制御しにくい。
- 一方で、`VoxidApp` は既に `UI_TICK_INTERVAL_MS = 33` ms（約 30 fps）の背景タイマーから `tick_ui(&mut self) -> bool`（[app.rs](../../crates/voxid-gui/src/app.rs#L568-L583)、[L814-L827](../../crates/voxid-gui/src/app.rs#L814-L827)）を呼び出しており、`now_ms(&self) -> u64`（[app.rs](../../crates/voxid-gui/src/app.rs#L786-L795)）は Native（`Instant::elapsed()`）と WASM（`loading_tick_ms`）の双方で単調増加時刻を返す。
- また、`gpui` `0.3.0` の `div()` は `occlude` やマウスリスナーを持たない限りクリックを遮断するヒットボックスを挿入せず（`div.rs:2512-2535`）、`VoxidApp::render`（[app.rs](../../crates/voxid-gui/src/app.rs#L7497-L7513)）および `render_channel_context_menu`（[app.rs](../../crates/voxid-gui/src/app.rs#L4929-L4935)）では `window.viewport_size()` に基づくオーバーレイ座標クランプがすでに使われている。
- さらに、`gpui::Styled::truncate()`（`styled.rs:139`）は `.overflow_hidden().whitespace_nowrap().text_ellipsis()` を設定し、`window.text_system().layout_line(...)`（`text_system.rs:964`）で描画幅を計測できる。

## 実装すること

GPUI 標準の `.tooltip(...)` は使わず、`VoxidApp` が保持する `TooltipState`、`on_hover`、`tick_ui`（遅延 `TOOLTIP_HOVER_DELAY_MS = 450`）、および `VoxidApp::render` 末尾の最前面オーバーレイによって遅延ホバーツールチップを実装する。
ツールチップの文言解決、状態遷移、および座標クランプは新規モジュール `crates/voxid-gui/src/tooltip.rs` に純粋ロジックとして切り出し、Native、WASM、およびテストで共有する。

### 1. 標準ツールチップ文言テーブルと省略表示判定

`crates/voxid-gui/src/tooltip.rs` に、省略表記と略称から完全名と説明文（`TooltipContent`）を引く純粋関数 `abbreviated_control_tooltip` および文脈付き解決関数 `context_abbreviated_tooltip` を定義する。

`abbreviated_control_tooltip(label: &str) -> Option<TooltipContent>` は、一意な略称に対して以下の文言を返す。

| 入力表記 | 省略前の名称 (`title`) | 説明 (`description`) |
| --- | --- | --- |
| `"S"` | `"Solo"` | `"Solo this channel or group in the monitor output"` |
| `"D"` | `"Sidechain Ducking"` | `"Toggle sidechain ducking rules for this channel"` |
| `"M"` | `"Mute"` | `"Mute or unmute this channel"` |
| `"EN"` | `"Enable"` | `"Enable or disable this processing node"` |
| `"ON"` / `"OFF"` | `"Active State"` | `"Toggle active state (ON / OFF)"` |
| `"BYP"` | `"Bypass"` | `"Pass audio straight through without node processing"` |
| `"Del"` | `"Delete"` | `"Delete this item"` |
| `"MON"` | `"Output Monitor"` | `"Route this output bus to the physical monitor device"` |
| `"Pre"` | `"Pre-Fader Send"` | `"Tap send signal before the channel volume fader"` |
| `"Post"` | `"Post-Fader Send"` | `"Tap send signal after the channel volume fader"` |
| `"L"` | `"Pan Left"` | `"Shift stereo balance toward the left channel"` |
| `"R"` | `"Pan Right"` | `"Shift stereo balance toward the right channel"` |
| `"REC"` / `"● REC"` | `"Record Foley Audio"` | `"Start recording foley audio to the configured folder"` |
| `"REC (Desktop Only)"` | `"Record Foley (Desktop Only)"` | `"Audio recording requires the native desktop build"` |
| `"FL"` | `"Front-Left (-45°)"` | `"Position sound source to front-left azimuth (-45°)"` |
| `"FR"` | `"Front-Right (+45°)"` | `"Position sound source to front-right azimuth (+45°)"` |
| `"BL"` | `"Back-Left (-135°)"` | `"Position sound source to back-left azimuth (-135°)"` |
| `"BR"` | `"Back-Right (+135°)"` | `"Position sound source to back-right azimuth (+135°)"` |
| `"Mic 0°"` | `"Reset Mic Front (0°)"` | `"Reset microphone front reference yaw offset to 0°"` |
| `"Q-"` / `"Q+"` | `"EQ Q Factor"` | `"Decrease or increase filter resonance (Q)"` |
| `"Freq-"` / `"Freq+"` | `"Center Frequency"` | `"Decrease or increase band frequency"` |
| `"Gain-"` / `"Gain+"` | `"Band Gain"` | `"Decrease or increase band gain (dB)"` |
| `"-A"` / `"+A"` | `"Ducking Attack"` | `"Decrease or increase ducking attack time (ms)"` |
| `"-H"` / `"+H"` | `"Ducking Hold"` | `"Decrease or increase ducking hold time (ms)"` |
| `"-:"` / `"+:"` | `"Ducking Ratio"` | `"Decrease or increase ducking compression ratio"` |

一方で、意味が表記上で明確に衝突する `"-R"` / `"+R"`（ダッキングの `Range` 増減 `insp-duck-rgm/rgp-*` と `Release` 増減 `insp-duck-rlm/rlp-*`）および要素 ID ごとに説明を具体化したいトグル（`ch-en-*`、`grp-en-*`、`ch-solo-*`、`grp-solo-*`、`prof-del-*`、`ch-del-*`、`grp-del-*` 等）は、`context_abbreviated_tooltip(element_id: &str, label: &str)` で ID プレフィックスを判定してから `abbreviated_control_tooltip(label)` へフォールバックする。
なお、`Settings`、`Save`、`Cancel`、`Reset`、`Rename`、`Remove`、`Delete Node`、`Auto Align`、`Play`、`Stop`、`Trigger`、`Front`、`Back`、`Left`、`Right` のように省略されていない表記に対しては、両関数とも `None` を返す。

省略表示されたチャンネル名、グループ名、ノード名、およびプロファイル名については、まず対象要素（`ch-name-{cid}`、`grp-name-{gid}`、`prof-row-{id}`、ノードカード見出し、インラインノード見出し）へ `.truncate()` を適用して狭幅時に `"…"` で切り詰める。
ツールチップ要否の判定には純粋関数 `truncated_text_tooltip(full_text: &str, text_width_px: f32, available_width_px: f32) -> Option<TooltipContent>` を用い、`full_text` が空白のみでなく、かつ `available_width_px > 0.0` のもとで `text_width_px > available_width_px` の場合のみ完全名称（`title: full_text`）を返す。
要素の幅に収まっている場合（`text_width_px <= available_width_px`）は `None` を返し、余計なツールチップを出さない。
GPUI の描画および `on_hover` では `window.text_system().layout_line(...)` と対象要素の記録幅を比較し、テストや計測未取得時は純粋関数 `estimate_text_width_px(text, font_size_px)` を用いる。

### 2. 450 ms 遅延状態機械（`TooltipState`）と `tick_ui` のゼロ負荷更新

`VoxidApp` に `tooltip_state: TooltipState` を追加し、遅延時間定数 `TOOLTIP_HOVER_DELAY_MS: u64 = 450` を定める。
`TooltipState` は次の 3 つの状態（`TooltipPhase`）のみを持つ。

- `Hidden`: 非ホバー状態。
- `Pending { target_id, content, anchor_x, anchor_y, started_at_ms }`: ホバー開始済みで `450` ms 到達を待機中の状態。
- `Visible { target_id, content, anchor_x, anchor_y }`: ツールチップをオーバーレイ表示中の状態。

状態遷移の規則は次のとおりとする。

1. **ホバー開始（`begin_hover`）**: `abbreviated_control_tooltip` 等が `Some(content)` を返した場合のみ、`target_id` が現在と異なれば `Pending` へ入り `started_at_ms = now_ms` を記録する。すでに同じ `target_id` で `Pending` または `Visible` の場合はタイマーをリセットせず `false` を返して状態を維持し、別の `Visible` から新規 `Pending` へ切り替わる場合は前の表示が消えるため `true` を返す。解決結果が `None`（非省略）であれば `dismiss()` と同様に `Hidden` へ戻し、`Visible` から消えた場合のみ `true` を返す。
2. **定期ティック判定（`TooltipState::tick(now_ms) -> bool`）**: `VoxidApp::tick_ui()` 内で呼び出す。`Hidden` および定常の `Visible` では即座に `false` を返し、未ホバー時の再描画負荷をゼロに保つ。`Pending` 中は `now_ms.saturating_sub(started_at_ms) >= TOOLTIP_HOVER_DELAY_MS` を満たした最初のティックでのみ `Visible` へ遷移して `true`（`cx.notify()` 要求）を返し、450 ms 未満の間は `false` を返す。
3. **ホバー離脱と操作時消去（`end_hover(target_id)` / `dismiss()`）**: 対象要素からポインタが外れたときは `target_id` が一致する場合のみ消去し、マウスボタン押下（`on_mouse_down`）、ノードやフェーダーのドラッグ開始、スクロール、`Esc` キー、および同意モーダル表示時は即座に `dismiss()` で `Hidden` へ戻す。いずれも `Visible` から `Hidden` へ遷移した場合のみ `true`（`cx.notify()` 要求）を返し、`Pending` からのキャンセル時は再描画を発生させない。

### 3. 最前面オーバーレイ描画、座標クランプ、および非干渉性

`VoxidApp::render`（[app.rs](../../crates/voxid-gui/src/app.rs#L7497-L7513)）の最後（`settings_panel` および `channel_context_menu` の後、ただし `UserConsentRequired` モーダル表示中はツールチップを抑止）に `render_tooltip_overlay(window)` を配置し、`TooltipPhase::Visible` のときのみ絶対配置のカードを描画する。

表示座標は純粋関数 `clamp_tooltip_position(anchor_x, anchor_y, tooltip_w, tooltip_h, viewport_w, viewport_h) -> (f32, f32)` で計算する。
水平位置 `x` は `anchor_x + TOOLTIP_CURSOR_OFFSET_X_PX`（`12.0` px）を基本とし、右端 `viewport_w - 4.0` を超える場合は左側の `anchor_x - tooltip_w - 12.0`（`4.0` px 以上の場合）へ折り返したうえで `[4.0, (viewport_w - tooltip_w - 4.0).max(4.0)]` にクランプする。
垂直位置 `y` は `anchor_y + TOOLTIP_CURSOR_OFFSET_Y_PX`（`18.0` px）を基本とし、下端 `viewport_h - 4.0` を超える場合は上側の `anchor_y - tooltip_h - 8.0`（`4.0` px 以上の場合）へ折り返したうえで `[4.0, (viewport_h - tooltip_h - 4.0).max(4.0)]` にクランプする。

操作を妨げない非干渉性のため、オーバーレイ `div` には `.id(...)`、`.occlude()`、`.block_mouse_except_scroll()`、およびマウスイベントリスナーを一切付与しない。
これにより `gpui` は遮蔽ヒットボックスを生成せず（`div.rs:2512-2535`）、仮にポインタがツールチップ領域を通過しても背後のクリックとドラッグが阻害されない。
さらに、オーバーレイ背景色と文字色には [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の `BG_CARD`（`0x20242e`）、`TEXT_PRIMARY`（`0xe6eaf2`）、`TEXT_MUTED`（`0xa0a8bc`）、および `ACCENT_BLUE` 枠線を用い、WCAG AA コントラスト比 `4.5:1` 以上を保つ。

## 実装しないこと

- すでに省略されていない完全なボタン名（`Settings`、`Save`、`Cancel`、`Auto Align`、`Delete Node` 等）やコンテナ幅内に収まっているチャンネル名やノード名へのツールチップ付与。
- GPUI 標準の `StatefulInteractiveElement::tooltip` への移行や、ツールチップ自体をホバー可能にして内部にボタンを持たせるインタラクティブポップオーバー。
- ユーザー設定によるホバー遅延時間（`450` ms）のカスタマイズ UI や設定ファイル永続化。
- 長押しタッチジェスチャー専用の別遅延経路。

## 型とデータ構造

`crates/voxid-gui/src/tooltip.rs` に以下の定数、型、および純粋関数を追加し、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` へ `tooltip_state: TooltipState` を追加する。

```rust
/// Hover duration in milliseconds before a tooltip becomes visible.
pub const TOOLTIP_HOVER_DELAY_MS: u64 = 450;
pub const TOOLTIP_CURSOR_OFFSET_X_PX: f32 = 12.0;
pub const TOOLTIP_CURSOR_OFFSET_Y_PX: f32 = 18.0;
pub const TOOLTIP_EDGE_MARGIN_PX: f32 = 4.0;
pub const TOOLTIP_MAX_WIDTH_PX: f32 = 280.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TooltipContent {
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TooltipPhase {
    Hidden,
    Pending {
        target_id: String,
        content: TooltipContent,
        anchor_x: f32,
        anchor_y: f32,
        started_at_ms: u64,
    },
    Visible {
        target_id: String,
        content: TooltipContent,
        anchor_x: f32,
        anchor_y: f32,
    },
}

#[derive(Debug, Clone, Default)]
pub struct TooltipState {
    phase: TooltipPhase, // default: TooltipPhase::Hidden
}

impl TooltipState {
    pub fn phase(&self) -> &TooltipPhase;
    pub fn visible_tooltip(&self) -> Option<(&TooltipContent, f32, f32)>;
    pub fn begin_hover(
        &mut self,
        target_id: impl Into<String>,
        content: Option<TooltipContent>,
        anchor_x: f32,
        anchor_y: f32,
        now_ms: u64,
    ) -> bool;
    pub fn end_hover(&mut self, target_id: &str) -> bool;
    pub fn dismiss(&mut self) -> bool;
    pub fn tick(&mut self, now_ms: u64) -> bool;
}

pub fn abbreviated_control_tooltip(label: &str) -> Option<TooltipContent>;
pub fn context_abbreviated_tooltip(element_id: &str, label: &str) -> Option<TooltipContent>;
pub fn truncated_text_tooltip(
    full_text: &str,
    text_width_px: f32,
    available_width_px: f32,
) -> Option<TooltipContent>;
pub fn estimate_text_width_px(text: &str, font_size_px: f32) -> f32;
pub fn clamp_tooltip_position(
    anchor_x: f32,
    anchor_y: f32,
    tooltip_w: f32,
    tooltip_h: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32);
```

## 不変条件

- `I1`: `abbreviated_control_tooltip`、`context_abbreviated_tooltip`、および `truncated_text_tooltip` は、既定の省略表記、略称、および切り詰めテキスト（`text_width_px > available_width_px`）に対してのみ省略前の名称と説明を返し、省略されていない表記および収まっているテキストに対しては `None` を返し、さらに `TooltipState` はホバー開始から `450` ms 未満では `Visible` に遷移せず、`450` ms 以上経過したときのみ `Visible` に遷移する。
- `I2`: `clamp_tooltip_position` が返すツールチップ座標 `(x, y)` は、任意のポインタ位置、ツールチップ寸法、およびウィンドウサイズに対して `4.0 <= x <= (viewport_w - tooltip_w - 4.0).max(4.0)` かつ `4.0 <= y <= (viewport_h - tooltip_h - 4.0).max(4.0)` を満たしてウィンドウ内へ収まり、かつツールチップオーバーレイ要素はクリックやドラッグを遮断するヒットボックスを持たず操作時に即座に `Hidden` へ戻る。
- `I3`: `TooltipState` が `Hidden` の間および定常の `Visible` の間は `TooltipState::tick` が常に `false` を返し、未ホバー時の `VoxidApp::tick_ui()` はツールチップに起因する再描画要求（`true`）を一切発生させず、`Pending` から `Visible` への遷移時および `Visible` からの非表示遷移時にのみ再描画を通知する。

境界の入力に対する期待動作を次の表に示す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `abbreviated_control_tooltip` に `"S"`, `"D"`, `"M"`, `"EN"`, `"ON"`, `"BYP"`, `"Del"`, `"REC"`, `"FL"`, `"BR"` を渡す | それぞれ省略前の名称と説明を持つ `Some(TooltipContent)` が返る | `I1` |
| `abbreviated_control_tooltip` に `"Settings"`, `"Save"`, `"Cancel"`, `"Front"`, `""` を渡す | 省略表記ではないため `None` が返る | `I1` |
| `truncated_text_tooltip("Main Microphone", 90.0, 120.0)` と `truncated_text_tooltip("Very Long Channel Name", 180.0, 120.0)` | 前者は収まっているため `None`、後者は切り詰められるため `Some`（`title == "Very Long Channel Name"`）が返る | `I1` |
| `t = 1000` ms で `"S"` をホバーし、`tick(1449)` と `tick(1450)` を呼ぶ | `1449` ms 時点では `Pending` のまま `false` を返し、`1450` ms 時点で `Visible` に遷移して `true` を返す | `I1`, `I3` |
| `t = 1000` ms で `"S"` をホバーし、`1200` ms で `end_hover` を呼んだ後に `tick(1600)` を呼ぶ | `1200` ms で `Hidden` に戻り（`Pending` 取消のため `false`）、`1600` ms でも `Hidden` のまま表示されない | `I1`, `I3` |
| ウィンドウ `1280x720`、ツールチップ `240x52` に対し右端付近 `(1260.0, 700.0)` および左上端 `(-10.0, -5.0)` をクランプ | 右端付近では左側折り返しと右端クランプで `x <= 1036.0`、上側折り返しと下端クランプで `y <= 664.0` に収まり、負座標では `(4.0, 4.0)` へ収まる | `I2` |
| 極小ウィンドウ `160x40`、ツールチップ `240x52` に対し `(50.0, 20.0)` をクランプ | 上限と下限が逆転せず `(4.0, 4.0)` が返る | `I2` |
| `Visible` 状態で `dismiss()`（マウス押下やドラッグ開始）または異なる要素へのホバー切替を行う | 即座に `Hidden` へ戻って `true` を返し、同一要素上の定常 `tick` は `false` を返す | `I2`, `I3` |
| 未ホバー状態（`Hidden`）で `VoxidApp::tick_ui()` を連続実行する | 波形やローディング等の別要因がない限り `tick_ui()` は常に `false` を返す | `I3` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` の単体テストで、`abbreviated_control_tooltip`、`context_abbreviated_tooltip`、および `truncated_text_tooltip` が既定の省略表記、8 方向略称、および切り詰めテキストに対して完全名と説明を返し、非省略表記と非切り詰めテキストには `None` を返すことが検証される。
- `A2`: `TooltipState` の単体テストで、`450` ms 未満では非表示かつ `450` ms 到達で表示、`450` ms 未満でのホバー離脱キャンセル、`Hidden` および定常 `Visible` での `tick == false`、ならびに `clamp_tooltip_position` の端クランプと極小ウィンドウ非逆転が検証される。
- `A3`: `#[gpui::test]` 上の `VoxidApp` 結合テストで、未ホバー時の `tick_ui()` が `false`（再描画ゼロ）であること、省略ボタンのホバー開始から `450` ms 到達時の `tick_ui()` が `true` となり `visible_tooltip()` が期待文言を返すこと、および `on_hover(false)` やマウス押下相当の `dismiss()` で即座に非表示へ戻ることが検証され、`cargo test -p voxid-gui` がパスする。
- `A4`: 実機 GUI で `S`、`D`、`ON`、`EN`、`BYP`、`Del`、`REC`、8 方向略称（`main` 統合後）、および切り詰められたチャンネル名やノード名へカーソルを約 `450` ms 当てるとウィンドウ内に収まったツールチップが表示され、クリックとドラッグが阻害されず、非省略ボタンにはツールチップが出ないことを目視確認できる。

## テスト設計

単体テストは `crates/voxid-gui/src/tooltip.rs` の `#[cfg(test)]` モジュール、結合テストは `crates/voxid-gui/tests/adr0081_delayed_tooltips.rs` に実装する。

- `adr0081_i1_a1_abbreviated_control_table_and_non_abbreviated_exclusion`: `S`, `D`, `M`, `EN`, `ON`, `OFF`, `BYP`, `Del`, `MON`, `Pre`, `Post`, `REC`, `FL`, `FR`, `BL`, `BR`, `Mic 0°`, `Q-`/`Q+`, `-A`/`+A` および文脈付き `-R`/`+R`（`insp-duck-rgm` 対 `insp-duck-rlm`）が完全名と説明を返し、`Settings`, `Save`, `Cancel`, `Front`, `Back` 等の非省略表記に `None` を返すことを検証する（`I1`, `A1`）。
- `adr0081_i1_a1_truncated_text_tooltip_boundary`: `truncated_text_tooltip` に対して `text_width_px <= available_width_px` の非切り詰め文字列で `None`、`text_width_px > available_width_px` の切り詰め文字列で完全名を含む `Some` が返ること、および空白のみまたは `available_width_px <= 0.0` で `None` が返ることを検証する（`I1`, `A1`）。
- `adr0081_i1_i3_a2_tooltip_state_450ms_delay_cancel_and_zero_idle_tick`: `TooltipState` に対し、`Hidden` 時の `tick` が常に `false` であること、`begin_hover` 後の `449` ms までは `Pending` かつ `tick == false`、`450` ms 到達で `Visible` かつ `tick == true`、定常 `Visible` の次ティックで `tick == false`、`450` ms 未満の `end_hover` でキャンセルされること、および非省略入力（`None`）で `Pending` に入らないことを検証する（`I1`, `I3`, `A2`）。
- `adr0081_i2_a2_clamp_tooltip_position_bounds`: `clamp_tooltip_position` に対し、標準位置、右端超過（左側折り返し）、下端超過（上側折り返し）、負座標、および極小ウィンドウの境界入力で `4.0 <= x`、`4.0 <= y`、かつウィンドウ内収容（極小時は下限優先で非逆転）を検証する（`I2`, `A2`）。
- `adr0081_i1_i2_i3_a3_voxid_app_tick_ui_hover_integration`: `#[gpui::test]` 上の `VoxidApp`（`detach_bridge_for_test()` で背景波形を分離）を用い、未ホバー時の `tick_ui()` が連続して `false` を返すこと、省略対象ホバー開始後 `450` ms 経過で `tick_ui()` が `true` を返して `visible_tooltip()` が得られること、非省略対象ホバーでは遷移しないこと、および `dismiss()` / `end_hover` で即座に消去されて再び `tick_ui() == false` に戻ることを検証する（`I1`, `I2`, `I3`, `A3`）。

手動確認（`A4`）では、`cargo run -p voxid-gui --features native-window` を起動し、サイドバーの `S`、`D`、`ON` ボタン、ノードエディタの `EN`、`BYP` ボタン、プロファイルの `Del` ボタン、上部バーの `REC` ボタン、および狭幅で `"…"` 省略されたチャンネル名とノード名で `450` ms 静止時にツールチップが表示されること、ウィンドウ右端や下端付近でも見切れないこと、ツールチップ表示中にボタンクリックやノードドラッグがそのまま反応して即消去されること、ならびに `Settings` 等の非省略ボタンにはツールチップが出ないことを確認する。

## トレードオフ

GPUI `0.3.0` 組み込みの `StatefulInteractiveElement::tooltip` を採用せず、`TooltipState` + `on_hover` + `tick_ui` によるアプリ側オーバーレイを採用した。
組み込み `.tooltip` を使えば各要素に 1 行で宣言できる利点があるが、内部状態とタイマーが `gpui` 内に隠蔽されて `450` ms 境界や未ホバー時再描画ゼロを単体テストと結合テストで決定論的に検証できないうえ、既定遅延が `500` ms であり遮蔽後残留の制約（`div.rs:3946-3948`）もある。
アプリ側で `TooltipState` と単一オーバーレイを管理する設計は、`on_hover` を対象箇所へ明示的に接続する手間がわずかに増える一方で、省略表記テーブルの一元管理、非省略箇所の完全な抑止、`450` ms 遅延と未ホバー時ゼロ負荷の厳密なテスト可能性、およびクリックとドラッグへの非干渉性を確実に保証できる。

なお、`tick_ui` の周期は `UI_TICK_INTERVAL_MS = 33` ms（約 30 fps）であるため、実アプリ上の実測表示タイミングは `450` ms から最大約 `483` ms の範囲に量子化される。
遅延ツールチップの体感応答性として 33 ms 以内の誤差は十分に小さく、専用タイマータスクを要素ごとに乱立させるよりもタイマー資源と再描画制御の面で優れている。

## 参考文献

- [ADR 0033: GUI の条件付き再描画と 30 fps スロットリング](0033-gui-conditional-redraw-and-30fps-throttle.md)
- [ADR 0053: 中間ノード削除時の自動エッジ再接続とコンテキストメニュー座標クランプ](0053-node-delete-auto-reconnect-and-context-menu-clamp.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0064: バイノーラル定位ノードと空間音響処理（ITD、ILD、HRTF、および距離モデル）](0064-binaural-spatialization-itd-ild-hrtf-distance.md)（`main` ブランチ採用済み、本ワークツリー未同期）
- [ADR 0075: デザイン原則: アイコンを文字や Unicode 記号で代替せず SVG ベクターアイコンで描画する](0075-design-principle-svg-icons-no-text-fallback.md)
