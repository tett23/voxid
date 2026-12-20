# ADR 0110: 入出力とノードエディタの ON/OFF トグル表示とアクティブ色の統一

Status: superseded {"changes":[{"part":"実装すること 1 と 2、不変条件 I1 と I3（on_off_toggle_presentation(true) と active == true ホバー背景色の ACCENT_BLUE 固定）","by":["docs/adr/0198-wcag-contrast-color-independence-and-password-paste.md"],"kind":"replace"}]}

## 文脈

voxid の GUI では、音声経路の有効と無効（`enabled`）を切り替えるトグルボタンが左サイドバーとノードエディタの複数箇所に存在する。
しかし、現在は左サイドバーとノードエディタの間でトグルボタンの描画コードが共通化されておらず、ラベルと表示の仕様が箇所ごとに異なっている。
さらに、`OFF`（`enabled == false`）の状態からクリックして `ON`（`enabled == true`）へ切り替えた直後の再描画において、ボタンの背景色がアクティブ色（`ACCENT_BLUE`）に変わらない不具合がある。

そのため本 ADR では、左サイドバーの入出力チャンネルおよびグループと、ノードエディタのノード、グループ、インラインパネル、およびインスペクタにおける `ON/OFF` トグルボタンの描画を共通ヘルパへ統一する。
あわせて、ラベル、配色、およびクリック直後の再描画におけるアクティブ色の反映を入出力側の仕様へ揃える。

## 調査した事項

`main` ブランチ（コミット `2e37d031420bf96b85ed99173e785218677b7df7`）の実装を確認し、以下の事実を確かめた。

### 1. 左サイドバーの入出力における ON/OFF ボタン描画

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5259-L5269) のグループ行トグル（`grp-en-{gid.0}`）は、`small_toggle(format!("grp-en-{}", gid.0), "ON", group.enabled)` を呼び出している。
ここでは状態にかかわらずラベルを `"ON"` に固定し、`active` 引数に `group.enabled` を渡して色で状態を表現している。

同ファイル（[7087〜7098 行目](../../crates/voxid-gui/src/app.rs#L7087-L7098)）のチャンネル行トグル（`ch-en-{cid.0}`）および同ファイル（[8752〜8759 行目](../../crates/voxid-gui/src/app.rs#L8752-L8759)）のグループインスペクタトグル（`insp-grp-en`）も同様に、ラベルを `"ON"` に固定し、`active` 引数に `ch.enabled` と `grp.enabled` をそれぞれ渡している。

なお、同ファイル（[12749〜12765 行目](../../crates/voxid-gui/src/app.rs#L12749-L12765)）の `small_toggle_disabled` は、`BORDER_SUBTLE`、`BG_CARD`、`TEXT_MUTED`、および `opacity(0.5)` を用いる操作不可ボタンであり、操作可能な `small_toggle`（[12730〜12736 行目](../../crates/voxid-gui/src/app.rs#L12730-L12736)）とは区別されている。

### 2. ノードエディタにおける ON/OFF/EN ボタン描画

[crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1101-L1149) の `render_endpoint_header` は、ノードグループのヘッダ（[2549〜2556 行目](../../crates/voxid-gui/src/node_editor.rs#L2549-L2556)、要素 ID `group-en-{id}`）およびノードカードのヘッダ（[2724〜2731 行目](../../crates/voxid-gui/src/node_editor.rs#L2724-L2731)、要素 ID `card-en-{id}`）から呼ばれている。
この関数は 1125 行目で `let en_label = if enabled { "ON" } else { "OFF" };` とラベルを切り替え、1129 行目で `small_toggle(en_id.clone(), en_label, enabled)` を呼び出している。

一方で、同じノードエディタ内のインラインパラメータパネル（[3071〜3083 行目](../../crates/voxid-gui/src/node_editor.rs#L3071-L3083)、要素 ID `inline-node-en`）とノードインスペクタ（[3172〜3184 行目](../../crates/voxid-gui/src/node_editor.rs#L3172-L3184)、要素 ID `node-en`）は、`small_toggle(..., "EN", enabled)` を呼び出してラベルを `"EN"` に固定している。

また、バイパスボタン（[1153 行目](../../crates/voxid-gui/src/node_editor.rs#L1153)、[3086 行目](../../crates/voxid-gui/src/node_editor.rs#L3086)、[3187 行目](../../crates/voxid-gui/src/node_editor.rs#L3187)）はラベルを `"BYP"` に固定して `bypass` 状態を渡し、右クリックメニュー項目（[2882〜2896 行目](../../crates/voxid-gui/src/node_editor.rs#L2882-L2896)、要素 ID `ctx-node-enable`）は `pill_button` で `"Enable Node"` または `"Disable Node"` を表示している。

### 3. OFF から ON へのクリック直後にアクティブ色にならない原因

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L12708-L12728) の `small_toggle_container` は、通常時の背景色を `if active { ACCENT_BLUE } else { 0x262c38 }`（12719 行目）、枠線色を `if active { ACCENT_BLUE } else { BORDER_SUBTLE }`（12718 行目）、文字色を `if active { TEXT_ON_ACCENT } else { TEXT_PRIMARY }`（12725 行目）に設定している。

しかし、12727 行目に `.hover(|s| s.border_color(rgb(ACCENT_BLUE)).bg(rgb(0x2d3544)))` が無条件で設定されている。
このため、`OFF`（`active == false`）の状態からボタンをクリックして `ON`（`active == true`）へ切り替わり `cx.notify()` で再描画されても、マウスポインタがボタン上に留まっている間は `:hover` スタイルが優先され、背景色が `ACCENT_BLUE`（`0x3b82f6`）ではなく非アクティブ寄りの暗いグレー（`0x2d3544`）で描画され続ける。

加えて、[crates/voxid-gui/src/tooltip.rs](../../crates/voxid-gui/src/tooltip.rs#L276-L295) の `context_abbreviated_tooltip` は、`matches!(label, "ON" | "OFF")` のときに `ch-en-`、`grp-en-`、`card-en-` を識別するが、`group-en-`、`inline-node-en`、`node-en` には未対応である。

## 実装すること

### 1. 共通の ON/OFF トグル描画ヘルパの定義

`crates/voxid-gui/src/app.rs` に、純粋な表示仕様を返す `on_off_toggle_presentation`、ラベル文字列を返す `on_off_toggle_label`、および GPUI 要素を構築する `on_off_toggle` を定義する。

`enabled == true` のとき、ラベルは `"ON"`、`active` は `true`、通常時およびホバー時の背景色と枠線色は `ACCENT_BLUE`、文字色は `TEXT_ON_ACCENT` とする。
`enabled == false` のとき、ラベルは `"OFF"`、`active` は `false`、通常時の背景色は `0x262c38`、枠線色は `BORDER_SUBTLE`、ホバー時の背景色は `0x2d3544`、文字色は `TEXT_PRIMARY` とする。

### 2. small_toggle_container のホバー配色の修正

`crates/voxid-gui/src/app.rs` の `small_toggle_container(id, active)` において、`.hover(...)` の背景色を条件分岐させる。
`active == true` のときはホバー時も背景色を `ACCENT_BLUE` に保ち、`active == false` のときだけ `0x2d3544` とする。

これにより、`OFF` からクリックして `ON` へ切り替わった直後の再描画で、マウスポインタがボタン上にある状態のままでも即座にアクティブ色（`ACCENT_BLUE`）が反映される。

### 3. 入出力とノードエディタのトグル呼び出しの共通化

以下の箇所のトグル描画をすべて `on_off_toggle(id, enabled)` へ置き換え、あわせて `with_abbreviated_tooltip` へ渡すラベルも `on_off_toggle_label(enabled)` へ統一する。

- 左サイドバーのグループ行（`grp-en-{gid.0}`）
- 左サイドバーのチャンネル行（`ch-en-{cid.0}`）
- 右ペインのグループインスペクタ（`insp-grp-en`）
- ノードエディタの `render_endpoint_header`（`card-en-{id}` および `group-en-{id}`）
- ノードエディタのインラインパラメータパネル（`inline-node-en`）
- 右ペインのノードインスペクタ（`node-en`）

### 4. ツールチップ解決の対応追加

`crates/voxid-gui/src/tooltip.rs` の `context_abbreviated_tooltip` において、`matches!(label, "ON" | "OFF")` の分岐へ `group-en-`、`inline-node-en`、`node-en`、および `insp-grp-en` を追加する。
これにより、ラベルを `"EN"` から `"ON"` / `"OFF"` へ変更したノードパネルやグループでも、文脈に合ったツールチップが表示される。

## 実装しないこと

- ノードエディタのコンテキストメニュー項目（`ctx-node-enable`）の `pill_button` による `"Enable Node"` / `"Disable Node"` 表記の変更。
- `BYP`、`S`、`MON`、`D` トグルおよび `small_toggle_disabled` の仕様変更。
- `in-route-*`、`out-route-*`、`insp-duck-en-*`、および `foley_editor.rs` 内のトグル呼び出しの変更（ただし `small_toggle_container` のホバー配色修正はそのまま適用される）。
- 左サイドバーとノードエディタ間の `enabled` 状態同期ロジックの変更。

## 型とデータ構造

`crates/voxid-gui/src/app.rs` に以下の型とヘルパ関数を追加する。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnOffTogglePresentation {
    pub label: &'static str,
    pub active: bool,
    pub bg_color: u32,
    pub hover_bg_color: u32,
    pub border_color: u32,
    pub text_color: u32,
}

pub(crate) fn on_off_toggle_label(enabled: bool) -> &'static str {
    if enabled { "ON" } else { "OFF" }
}

pub(crate) fn on_off_toggle_presentation(enabled: bool) -> OnOffTogglePresentation { ... }

pub(crate) fn on_off_toggle(
    id: impl Into<SharedString>,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    small_toggle(id, on_off_toggle_label(enabled), enabled)
}
```

## 不変条件

- `I1`: `on_off_toggle_presentation(true)` は `label == "ON"`、`active == true`、`bg_color == ACCENT_BLUE`、`hover_bg_color == ACCENT_BLUE`、`border_color == ACCENT_BLUE`、`text_color == TEXT_ON_ACCENT` を満たす。
- `I2`: `on_off_toggle_presentation(false)` は `label == "OFF"`、`active == false`、`bg_color == 0x262c38`、`hover_bg_color == 0x2d3544`、`border_color == BORDER_SUBTLE`、`text_color == TEXT_PRIMARY` を満たす。
- `I3`: `small_toggle_container(id, active)` のホバー時背景色は、`active == true` のとき `ACCENT_BLUE` であり、`active == false` のとき `0x2d3544` である。
- `I4`: 左サイドバー（`grp-en-*`、`ch-en-*`、`insp-grp-en`）およびノードエディタ（`card-en-*`、`group-en-*`、`inline-node-en`、`node-en`）のすべての有効/無効トグルは `on_off_toggle` を経由し、同じ `enabled` 値に対して同一のラベルと配色を生成する。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `enabled = false` | ラベル `"OFF"`、`active = false`、背景 `0x262c38`、枠線 `BORDER_SUBTLE` | I2 |
| `enabled = true` | ラベル `"ON"`、`active = true`、背景 `ACCENT_BLUE`、枠線 `ACCENT_BLUE` | I1 |
| `enabled = false` からクリックで `true` へ遷移直後（ホバー継続中） | 背景色と枠線色がともに `ACCENT_BLUE` になる | I1, I3 |
| 左サイドバーとノードエディタへ同じ `enabled` 値を渡す | 両者のトグルのラベルと配色が一致する | I4 |

## 受けいれ条件

- `A1`: 左サイドバー（グループ行、チャンネル行、グループインスペクタ）およびノードエディタ（ノードカード、ノードグループ、インラインパネル、ノードインスペクタ）のすべてで、`enabled == true` のとき `"ON"` とアクティブ色（`ACCENT_BLUE`）、`enabled == false` のとき `"OFF"` と非アクティブ色が表示される。
- `A2`: ノードエディタおよび左サイドバーにおいて、`OFF` 状態のトグルをクリックして `ON` 状態へ切り替えた直後、カーソルがボタン上に留まった状態でも即座にアクティブ色（`ACCENT_BLUE`）が描画される。
- `A3`: `grp-en-*`、`ch-en-*`、`insp-grp-en`、`card-en-*`、`group-en-*`、`inline-node-en`、`node-en` の各 ID に対して `context_abbreviated_tooltip` が `Some(...)` を返す。

## テスト設計

`crates/voxid-gui/tests/adr0110_on_off_toggle.rs`（または `crates/voxid-gui/src/app.rs` の単体テストと結合テスト）に以下のテストを追加する。

- `adr0110_i1_i2_on_off_toggle_presentation_matches_enabled_state`: `on_off_toggle_presentation(true)` と `on_off_toggle_presentation(false)` のラベル、アクティブフラグ、および全色フィールドを検証する。
- `adr0110_i3_active_toggle_hover_preserves_accent_blue`: `on_off_toggle_presentation(true).hover_bg_color == ACCENT_BLUE` と `on_off_toggle_presentation(false).hover_bg_color == 0x2d3544` を検証する。
- `adr0110_a3_tooltip_resolves_for_all_on_off_toggle_ids`: 対象の全要素 ID に対して `context_abbreviated_tooltip(id, label)` が `Some(...)` を返すことを検証する。
- `adr0110_i4_a1_a2_sidebar_and_node_editor_on_off_toggles_switch_to_active_on_click`（`#[gpui::test]`）: ノードエディタ上の `OFF` トグル（`card-en-*`、`inline-node-en`、`node-en`）および左サイドバーの `OFF` トグルをクリックした直後に状態が `enabled = true` となり、描画ツリー上のラベルが `"ON"` かつアクティブ色の指定へ切り替わることを検証する。

## トレードオフ

左サイドバーの `OFF` 時のラベルが従来の `"ON"` 固定から `"OFF"` へ変わるため、文字幅の差が生じる可能性がある。
ただし、`small_toggle_container` は `InteractiveButtonKind::SmallToggle` の最小幅（`min_w`）を指定しているため、レイアウトの揺れは抑えられる。
それ以上に、色だけでなく文字でも状態が判別でき、ノードエディタと左サイドバーの表示仕様を完全に一致させられる利点が大きい。

また、`active == true` のときホバー時の背景色も `ACCENT_BLUE` のまま維持するため、アクティブ状態でホバーした際の背景色の変化はなくなる。
しかし、ポインタカーソルとツールチップによって操作可能であることは明示され、クリック直後に背景色が暗いグレーへ留まって状態変化が分からなくなる問題を確実に解消できる。

## 参考文献

なし
