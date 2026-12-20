# ADR 0144: 波形ペインの水平ズーム操作とノードエディタの 100% リセットボタンの明示化

Status: superseded [{"part":"I4","by":["docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md"]},{"part":"実装すること / 3.・A2 (Cmd/Ctrl 単独で水平時間ズーム、Shift 併用で垂直振幅ズームを優先する仕様拡張、および adr0144_a2_* テスト整理)","by":["docs/adr/0214-restore-waveform-vertical-scroll-and-modifier-zoom.md"],"kind":"replace"}]

## 文脈

現行の波形ペイン（`CenterPaneMode::Waveform2D` および `CenterPaneMode::Split` の下部ペイン）では、表示する時間幅を `Timebase` の 3 段階（`500 ms`、`2 s`、`10 s`）でしか切り替えられない。
そのため、利用者が任意の倍率で波形を拡大して細部を確認したり、マウスホイールやトラックパッドで直感的に時間ウィンドウを調整したりする操作ができない。

一方、ノードエディタのツールバーにはすでに縮小、リセット、拡大の 3 つのボタンが備わっている。
しかし、リセットボタンのラベルに現在の倍率（例: `70%`）を動的に表示しているため、そのボタンが倍率を `100%` へ戻すリセット操作を担うことが見た目から判別しにくい。

本 ADR では、波形ペインへの水平時間軸ズームの導入と `UiLayoutConfig` への永続化、縦スクロールを妨げない修飾キー付きホイールズームの仕様、およびノードエディタの `100%` リセットボタンの明示化を定める。

## 調査した事項

`.worktrees/adr-proposals` の関連コードを調査し、以下の事実を確認した。

- **波形ツールバーと縦スクロールコンテナ**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L9682-L9932) の `waveform_toolbar` は、スコープ切替、`Timebase` 切替、`Freeze` トグル、およびバッファプリセットを配置している。このツールバーは `CenterPaneMode::Waveform2D`（9864 行 `waveform-scroll`）と `CenterPaneMode::Split`（9923 行 `waveform-scroll-split`）の両方で共有されており、トラック一覧はどちらも `overflow_y_scroll()` で縦スクロールする。
- **波形バケット数と描画幅の計算**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L9960-L10060) の `render_waveform_track` は `timebase.visible_bucket_count()` 件の末尾バケットを切り出している。また、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L14068-L14160) の `paint_waveform_canvas` は `total = timebase.visible_bucket_count().max(1)` と `step_w = w / total as f32` により各バーの水平位置と幅を算出している。
- **波形履歴の上限**: [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L18) および [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L275-L282) により、10 ms バケットの履歴上限は `MAX_HISTORY_BUCKETS = 1000`（10 秒）であり、`Timebase` ごとの基準バケット数は `Ms500` が 50、`Sec2` が 200、`Sec10` が 1000 である。
- **ノードエディタのズーム UI とスクロール処理**: [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2899-L2931) は `zoom-out`、`zoom-reset`（ラベル `format!("{:.0}%", zoom * 100.0)`）、`zoom-in` を順に配置している。同ファイル [3242-3265 行](../../crates/voxid-gui/src/node_editor.rs#L3242-L3265) の `on_scroll` は `ev.delta.pixel_delta(px(16.0)).y` を読み取って `graph_zoom` を更新する。
- **レイアウト設定の永続化とクランプ**: [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L499-L750) の `UiLayoutConfig` は、`graph_zoom` に対して定数 `GRAPH_ZOOM_MIN`（`0.5`）、`GRAPH_ZOOM_MAX`（`2.0`）、`GRAPH_ZOOM_DEFAULT`（`1.0`）、`clamp_graph_zoom`、および不正 TOML 時に既定値へ戻すデシリアライザを備えている。また、[crates/voxid-gui/src/foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L189-L220) でも `zoom_by` と `1.0x` 全体表示リセットの `zoom_fit` を採用している。

## 実装すること

### 1. 波形ズーム倍率と水平時間ウィンドウのスケーリング

波形ペインの水平方向の時間ウィンドウを拡大および縮小する状態として `waveform_zoom: f32` を導入する。
有効範囲は `WAVEFORM_ZOOM_MIN = 0.25`（25%）から `WAVEFORM_ZOOM_MAX = 4.0`（400%）までとし、既定値は `WAVEFORM_ZOOM_DEFAULT = 1.0`（100%）とする。

`waveform_zoom == 1.0` は選択中の `Timebase` が定める基準バケット数（`timebase.visible_bucket_count()`）をそのまま表示することを意味する。
`waveform_zoom > 1.0` のときは直近のより少ないバケット数へ拡大して 1 バケットあたりの描画幅を広げ、`waveform_zoom < 1.0` のときは `MAX_HISTORY_BUCKETS`（1000 バケット）を上限としてより長い時間ウィンドウへ縮小する。

表示バケット数の算出は純粋関数 `effective_waveform_bucket_count(timebase: Timebase, waveform_zoom: f32) -> usize` に統一する。
`render_waveform_track` のバケット切り出し数と `paint_waveform_canvas` の `total`（`step_w = w / total as f32` の分母）の双方でこの関数の戻り値を使用し、切り出し数と描画幅の基準を常に一致させる。

### 2. 波形ツールバーへのズーム操作 UI の追加

`waveform_toolbar` に波形ズーム用の 4 つの要素を配置し、`Waveform2D` モードと `Split` モードの両方で同じ操作を提供する。
配置する要素は、縮小ボタン `waveform-zoom-out`（`-`）、現在倍率表示 `waveform-zoom-label`（例: `100%`）、拡大ボタン `waveform-zoom-in`（`+`）、および固定ラベル `"100%"` のリセットボタン `waveform-zoom-reset` とする。

`waveform-zoom-out` と `waveform-zoom-in` のクリック時は、現在倍率から `0.25` 刻みで減算または加算し、`[0.25, 4.0]` にクランプする。
`waveform-zoom-reset` のクリック時は `waveform_zoom` を `1.0` へ戻す。
いずれのボタン操作後も `persist_ui_layout()` と `cx.notify()` を呼び出し、設定の永続化と再描画を行う。

### 3. 修飾キー付きスクロールによるズームと縦スクロールの両立

トラック一覧の縦スクロール（`waveform-scroll` および `waveform-scroll-split`）を妨げないため、波形ペインでのスクロールズームは修飾キーの押下を必須とする。
具体的には、波形ペイン（または各波形トラックのキャンバス領域）の `on_scroll` ハンドラで `ev.modifiers.platform || ev.modifiers.control`（macOS の `Cmd` または `Ctrl`）が `true` のときだけズームを実行する。

修飾キーが押されているときは、`ev.delta.pixel_delta(px(16.0)).y` の値が `0.01` 以上（絶対値）であれば正の向きで `1.1` 倍、負の向きで `1.0 / 1.1` 倍を掛けて `[0.25, 4.0]` にクランプし、`cx.stop_propagation()` を呼んで縦スクロールへの伝播を止める。
一方で、修飾キーが押されていない通常のスクロールではズーム処理を行わず、`cx.stop_propagation()` も呼ばずに親の `overflow_y_scroll()` コンテナへイベントを流す。

### 4. `UiLayoutConfig` への `waveform_zoom` 永続化

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `UiLayoutConfig` に `waveform_zoom: f32` を追加し、`graph_zoom` と同じ枠組みで保存と復元を行う。
デシリアライズ時は `deserialize_waveform_zoom_or_default` により欠損値や不正値に対して `1.0` へフォールバックし、`UiLayoutConfig::clamped()` で `[0.25, 4.0]` の有限値へ正規化する。

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` にも `pub waveform_zoom: f32` を追加し、`new`、`apply_ui_layout`、および `persist_ui_layout` で `UiLayoutConfig.waveform_zoom` と同期する。

### 5. ノードエディタの `100%` リセットボタンの明示化

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2899-L2931) のツールバーにおいて、現在のズーム倍率を表示する読み取り専用要素と `100%` リセットボタンを分離する。
現在倍率は `zoom-level-label`（表示文字列 `format!("{:.0}%", zoom * 100.0)`）で示し、リセットボタン `zoom-reset` には現在の倍率にかかわらず常に固定ラベル `"100%"` を表示する。

`zoom-reset` をクリックしたときの動作は従来どおり `this.graph_zoom = 1.0`、`this.graph_pan = (0.0, 0.0)`、`this.persist_ui_layout()`、`cx.notify()` とする。

## 実装しないこと

- 波形ペインにおける水平スクロールバーやドラッグによる過去位置への水平パン機能（ズーム時も常に最新バケットを右端基準で表示する）。
- ノードエディタの `graph_zoom` の範囲（`0.5..=2.0`）およびスクロールズーム時の修飾キー有無の仕様変更。
- 波形ツールバーの単一行レイアウト幅定数（`WAVEFORM_TOOLBAR_SINGLE_ROW_MIN_WIDTH_PX` 等）の前提を崩すレイアウト変更（既存の `flex_wrap` を維持する）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に定数と `UiLayoutConfig` のフィールドおよびクランプ関数を追加する。

```rust
// crates/voxid/src/config.rs
pub const WAVEFORM_ZOOM_MIN: f32 = 0.25;
pub const WAVEFORM_ZOOM_MAX: f32 = 4.0;
pub const WAVEFORM_ZOOM_DEFAULT: f32 = 1.0;

pub struct UiLayoutConfig {
    // ... 既存フィールド ...
    #[serde(deserialize_with = "deserialize_waveform_zoom_or_default")]
    pub waveform_zoom: f32,
}

impl UiLayoutConfig {
    #[must_use]
    pub fn clamp_waveform_zoom(zoom: f32) -> f32 {
        clamp_finite(
            zoom,
            WAVEFORM_ZOOM_MIN,
            WAVEFORM_ZOOM_MAX,
            WAVEFORM_ZOOM_DEFAULT,
        )
    }
}
```

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に波形ズームの純粋計算ヘルパーを追加する。

```rust
// crates/voxid-gui/src/app.rs
pub(crate) fn effective_waveform_bucket_count(timebase: Timebase, waveform_zoom: f32) -> usize {
    let base = timebase.visible_bucket_count().max(1) as f32;
    let zoom = UiLayoutConfig::clamp_waveform_zoom(waveform_zoom);
    ((base / zoom).round() as usize).clamp(1, MAX_HISTORY_BUCKETS)
}

pub(crate) fn step_waveform_zoom(current: f32, delta: f32) -> f32 {
    UiLayoutConfig::clamp_waveform_zoom(UiLayoutConfig::clamp_waveform_zoom(current) + delta)
}

pub(crate) fn scroll_waveform_zoom(
    current: f32,
    delta_y: f32,
    modifiers_zoom: bool,
) -> Option<f32> {
    if !modifiers_zoom || !delta_y.is_finite() || delta_y.abs() < 0.01 {
        return None;
    }
    let factor = if delta_y > 0.0 { 1.1 } else { 1.0 / 1.1 };
    let old_zoom = UiLayoutConfig::clamp_waveform_zoom(current);
    let new_zoom = UiLayoutConfig::clamp_waveform_zoom(old_zoom * factor);
    ((new_zoom - old_zoom).abs() >= 1e-4).then_some(new_zoom)
}
```

## 不変条件

- I1: 任意の `zoom: f32` に対して、`UiLayoutConfig::clamp_waveform_zoom(zoom)` は常に `0.25..=4.0` の有限値を返し、`zoom` が非有限値（`NaN`、`±Infinity`）のときは `1.0` を返す。
- I2: 任意の `timebase: Timebase` と任意の `zoom: f32` に対して、`effective_waveform_bucket_count(timebase, zoom)` は常に `1..=MAX_HISTORY_BUCKETS`（`1..=1000`）の範囲にあり、`zoom == 1.0` のときは `timebase.visible_bucket_count()` と一致する。
- I3: `scroll_waveform_zoom(current, delta_y, modifiers_zoom)` は `modifiers_zoom == false` のとき常に `None` を返し、修飾キーなしのスクロールで波形ズームを変更しない。
- I4: 波形ツールバーの `waveform-zoom-reset` とノードエディタの `zoom-reset` は、現在のズーム倍率にかかわらず常に `"100%"` を表示し、押下するとそれぞれのズーム倍率を `1.0` へ戻す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `clamp_waveform_zoom(0.05)` | `0.25` | I1 |
| `clamp_waveform_zoom(8.0)` | `4.0` | I1 |
| `clamp_waveform_zoom(f32::NAN)` | `1.0` | I1 |
| `effective_waveform_bucket_count(Timebase::Sec2, 1.0)` | `200` | I2 |
| `effective_waveform_bucket_count(Timebase::Sec2, 4.0)` | `50` | I2 |
| `effective_waveform_bucket_count(Timebase::Sec2, 0.25)` | `800` | I2 |
| `effective_waveform_bucket_count(Timebase::Sec10, 0.25)` | `1000`（`MAX_HISTORY_BUCKETS` 上限） | I2 |
| `scroll_waveform_zoom(1.0, 24.0, false)` | `None` | I3 |
| `scroll_waveform_zoom(1.0, 24.0, true)` | `Some(1.1)` | I3 |
| `graph_zoom = 0.7` のときの `zoom-reset` ラベルとクリック後倍率 | ラベル `"100%"`、クリック後 `1.0` | I4 |
| `waveform_zoom = 1.5` のときの `waveform-zoom-reset` ラベルとクリック後倍率 | ラベル `"100%"`、クリック後 `1.0` | I4 |

## 受けいれ条件

- A1: `CenterPaneMode::Waveform2D` および `CenterPaneMode::Split` の `waveform_toolbar` に `waveform-zoom-out`（`-`）、`waveform-zoom-label`（現在倍率 `%`）、`waveform-zoom-in`（`+`）、および固定ラベル `"100%"` の `waveform-zoom-reset` が表示され、クリックで `waveform_zoom` が更新または `1.0` へリセットされる。
- A2: 波形ペイン上で `Cmd` または `Ctrl` を押しながらスクロールすると `waveform_zoom` が変化し、`cx.stop_propagation()` により `waveform-scroll` および `waveform-scroll-split` が縦スクロールしない。修飾キーなしのスクロールでは `waveform_zoom` が変化せず、トラック一覧が縦スクロールする。
- A3: `waveform_zoom` が `UiLayoutConfig` へ保存および復元され、TOML 上の欠損や不正型に対して既定値 `1.0` にフォールバックする。
- A4: ノードエディタのツールバーに現在倍率表示（`zoom-level-label`）とは独立した `"100%"` ラベルの `zoom-reset` ボタンが表示され、クリックで `graph_zoom = 1.0` および `graph_pan = (0.0, 0.0)` にリセットされる。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0144_i<番号>_<内容>` および `adr0144_a<番号>_<内容>` とする。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（単体テスト）:
  - `adr0144_i1_clamp_waveform_zoom_handles_bounds_and_non_finite`: 下限 `0.25`、上限 `4.0`、境界内、および `NaN` と `±Infinity` に対するクランプ結果を検証する。
  - `adr0144_i2_effective_waveform_bucket_count_scales_and_clamps`: 各 `Timebase`（`Ms500`、`Sec2`、`Sec10`）と倍率（`0.25`、`1.0`、`4.0`）の組み合わせで表示バケット数が `1..=1000` に収まり、`1.0` で基準値と一致することを検証する。
  - `adr0144_i3_waveform_scroll_requires_modifier_key`: `modifiers_zoom == false` で常に `None`、かつ `modifiers_zoom == true` で符号に応じたズーム倍率が返ることを検証する。
- [crates/voxid-gui/tests/adr0094_ui_state_persistence.rs](../../crates/voxid-gui/tests/adr0094_ui_state_persistence.rs) または新規結合テスト:
  - `adr0144_a3_ui_layout_persists_and_recovers_waveform_zoom`: `UiLayoutConfig` の `waveform_zoom` 永続化、境界クランプ、および不正 TOML 値からの `1.0` リカバリを検証する。
- `crates/voxid-gui/tests/`（GUI テスト）:
  - `adr0144_i4_a1_a4_waveform_and_node_editor_zoom_controls`: 波形ツールバーとノードエディタツールバーの両方で倍率変更と `"100%"` 固定ラベルのリセットボタンが機能し、`waveform_zoom` と `graph_zoom` が `1.0` に戻ることを検証する。
  - `adr0144_a2_waveform_scroll_zoom_vs_vertical_scroll`: 修飾キーありのスクロールで `waveform_zoom` が変化し、修飾キーなしのスクロールで `waveform-scroll` のスクロール位置のみが変化することを検証する。

## トレードオフ

波形ズームの `waveform-zoom-out` / `waveform-zoom-in` ボタンに `0.25` 刻みの加算ステップを採用したことで、`0.25` から `4.0` までの各ステップが常に割り切れた整数パーセント表示になり、リセット値 `100%` とも一致する。
一方で、400% 付近では 1 クリックあたりの相対変化率が小さくなるため、より滑らかで連続的な拡大縮小には `Cmd` / `Ctrl` + スクロールの乗算ステップ（`1.1` 倍）を併用する設計とした。

ノードエディタのツールバーは現在倍率表示 `zoom-level-label` と `zoom-reset`（`"100%"`）を別要素に分けるためボタン列の幅がわずかに増えるが、現在の倍率確認と `100%` リセットの視認性を明確に分離できる。

## 参考文献

なし
