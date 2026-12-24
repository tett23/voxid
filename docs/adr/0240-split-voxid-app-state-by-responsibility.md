# ADR 0240: `VoxidApp` の状態を責務ごとの型に分ける

Status: superseded-pending {"changes":[{"part":"実装すること / 2. 境界","by":["docs/adr/0253-attach-automatically-when-late-daemon-answers.md"],"kind":"supplement","note":"`BridgeLink` が `GuiEngineBridge` を呼ぶ例外に、自動の接続の関数を足す。"}],"depends":["docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md","docs/adr/0225-module-responsibilities-and-layering.md","docs/adr/0229-allow-features-to-depend-on-bridge-facade.md","docs/adr/0238-gui-reflects-daemon-playback-state.md"]}

## 文脈

`VoxidApp` は GUI のウィンドウのルートであり、GUI のほぼすべての状態を一つの構造体に並べて持つ。
2026-12-21 のモジュール責務監査（`docs/research/2026-12-21-module-responsibility-audit.md`、ブランチ `docs/module-responsibility-audit`、コミット `5b07fb0`）は、これを指摘 `F04` とした。
以下、この記録を「監査」と呼ぶ。

`F04` のうち、モジュールの置き場所の問題は解消している。
[root ADR 0225](0225-module-responsibilities-and-layering.md) が `features/` を作り、`impl VoxidApp` を `app/` の下に集めた。
[root ADR 0225](0225-module-responsibilities-and-layering.md) は「実装しないこと」で、`VoxidApp` の状態を分けることを `F04` の残りとして後に回した。

残っているのは、どの欄をどのコードが書き換えるかが、型から分からないことである。
欄は `VoxidApp` に直接並び、`app/` の下のどの `impl VoxidApp` からも読み書きできる。
そのため、一つの責務の振る舞いを変えるときも、その欄に触れるファイルを検索で集めて読む必要がある。

[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の 7 節のフェーズ 4 は、分けた後の型として `FormDrafts`、`InteractionState`、`AsyncOpsState`、`LayoutBoundsCache` を挙げた。
この分け方は、状態の仕組み（下書き、ドラッグ、非同期処理、座標）を軸にしている。
本 ADR は軸を責務に変え、分ける型、境界、順番を決める。

本 ADR では、`VoxidApp` から分けて出す構造体を「状態の型」と呼ぶ。
状態の型を呼び、結果を `bridge`、`state`、再描画につなぐ `impl VoxidApp` のメソッドを「アダプタ」と呼ぶ。

## 調査した事項

本節の事実は、`origin/main` の `bd5fed8` を `git archive` で展開して確かめた。
ビルドとテストは動かしていない。

### 1. 大きさ

`VoxidApp` は `crates/voxid-gui/src/app/mod.rs:328-599` の 272 行の構造体で、224 の欄を持つ。
そのうち 5 つは `#[cfg(test)]` の欄なので、製品のコードの欄は 219 である。
可視性は、`pub` が 143、`pub(...)` が 37、残りの 44 が非公開である。
非公開の欄も、`app` の子モジュールからは読み書きできる。

欄の数と `impl` の数は、次のコマンドで数えた。

```sh
awk '/^pub struct VoxidApp \{/{f=1;s=NR;next} f&&/^}/{print NR-s+1,n;exit} f&&/^    (pub(\([^)]*\))? )?[a-z_0-9]+:/{n++}' crates/voxid-gui/src/app/mod.rs
# 272 224
rg -n '^\s*impl(<[^>]*>)?\s+(\w+\s+for\s+)?(crate::app::)?VoxidApp\b' crates/voxid-gui/src/app | wc -l
# 27
```

27 の `impl` ブロックは 24 ファイルにあり、合わせて 28,088 行、547 メソッドである。
メソッドは、`impl` ブロックの直下の字下げにある `fn` をスクリプトで数えた。
メソッドが多いのは `channels.rs` の 98、`driver_assets.rs` の 98、`views/bgm_se.rs` の 43、`mod.rs` の 41 である。

実装中の [root ADR 0238](0238-gui-reflects-daemon-playback-state.md)（ブランチ `feat/adr-0238-playback-state`、`3c2fc05`）では、欄は 223、メソッドは 557 になる。
同 ADR は `bgm_playing`、`bgm_playing_track_id`、`foley_playing` を `DeckPlaybackView` の一つの欄にまとめ、`last_playback_poll_ms` を足す。

### 2. 責務の所在

219 の欄を責務で分けると、12 の状態の型に入る 146、オーバーレイの 22、`VoxidApp` に残る 51 になる。
次の表は、各責務の欄に触れるファイルを示す。
行数は、そのファイルの全体の行数の合計である。

| 責務 | 欄 | 触れるファイル | 行数の合計 | 主な所在 |
| --- | ---: | ---: | ---: | --- |
| ペインの配置と保存する表示の設定 | 22 | 17 | 26,285 | `mod.rs`、`views/inspector.rs`、`views/waveform.rs`、`views/bgm_se.rs` |
| ノードエディタの操作 | 24 | 6 | 9,836 | `views/node_editor/`、`channels.rs` |
| BGM、Foley、SE のデッキ | 15 | 7 | 13,042 | `views/bgm_se.rs`、`driver_assets.rs` |
| 音声アセットの一覧 | 11 | 6 | 11,737 | `driver_assets.rs`、`views/assets_sidebar.rs` |
| 設定とアセットの入力の下書き | 26 | 6 | 11,046 | `views/settings.rs`、`driver_assets.rs` |
| 設定プロファイルの入力の下書き | 6 | 2 | 1,573 | `views/modals.rs`、`overlay_state.rs` |
| ドライバの導入と事前の検査 | 9 | 5 | 8,208 | `driver_assets.rs`、`views/degraded_modal.rs` |
| OS の出力のミュート | 5 | 1 | 2,413 | `driver_assets.rs` |
| デーモンへの再接続 | 8 | 3 | 4,023 | `mod.rs`、`tray_controller.rs` |
| 波形の取り込みと描画の作業領域 | 8 | 3 | 6,965 | `driver_assets.rs`、`views/waveform.rs` |
| EQ パネルの操作 | 5 | 3 | 3,659 | `views/eq.rs`、`channels.rs` |
| ウィンドウの表示とトレイ常駐 | 7 | 6 | 6,695 | `tray_controller.rs`、`quit_controller.rs` |

触れるファイルは、責務ごとの欄の名前を並べた次の形のコマンドで得た。
欄の名前は「型とデータ構造」に示す。

```sh
rg -lUP -g '!tests.rs' '\b(self|this|app)\s*\.\s*(os_output_muted|os_output_mute_guard|os_mute_tap_fallback|os_output_mute_supported|os_output_mute_backend)\b(?!\s*\()' crates/voxid-gui/src/app
# crates/voxid-gui/src/app/driver_assets.rs
```

`main.rs` も、`ui_text_scale`（264 行目）、`tray_active`（438、502 行目）、`window_visible`（511 行目）に触れる。

### 3. 責務の混ざり

ほとんどのメソッドは、一つの責務の欄しか使っていない。
547 メソッドのうち 487 は、上の表の 12 の責務とオーバーレイのうち、高々一つの欄に触れる。
残りの 60 のうち 48 は二つに触れる。
したがって、状態を責務で分けても、多くの状態の型をまたぐメソッドは少ない。

複数の責務にまたがる代表は、保存する表示の設定である。
設定を一つ足すには、欄の宣言（`mod.rs:328` からの構造体）、初期値（`mod.rs:1507` からの構築）、設定からの適用（`mod.rs:1848` の `apply_ui_layout_config`）、設定への書き出し（`views/inspector.rs:1711` の `persist_ui_layout`）の 4 か所を、2 ファイルで変える。
このうち、適用の書き忘れはコンパイルで見つからない。

### 4. すでにある制約

再描画の単位は、`VoxidApp` が状態を持つことを前提にしている。
[root ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md) の `AppRegion` は、`VoxidApp` を観察するキャッシュ付きの子ビューである。
`crates/voxid-gui/src/app/regions.rs:4` は「`VoxidApp` stays the window root and the owner of all state」と書く。

`features/` のコードは `VoxidApp` を知らない。
`crates/voxid-gui/tests/adr0178_ui_catalog.rs` が、`features/` の `crate::app` への参照を落とす。
`features/` が `bridge/` から使えるのは、関数の引数の `GuiEngineBridge` だけである（[root ADR 0229](0229-allow-features-to-depend-on-bridge-facade.md)）。

[root ADR 0238](0238-gui-reflects-daemon-playback-state.md) の `DeckPlaybackView` は、状態の型の先例になる。
欄はすべて非公開で、`features/deck_playback.rs` に置かれ、`bridge` を持たない。
`VoxidApp::poll_playback_state` が `bridge` に問い合わせ、答えを `apply_snapshot` に渡す。

### 5. オーバーレイの二重の状態

オーバーレイの状態は二か所にある。
`active_overlay_kind`（`overlay_state.rs:9`）と `active_context_menu`（同 101）は、`show_settings_panel` や `node_context_menu` などの個別の欄だけから、開いているものを決める。
一方、`WorkspaceUiState`（欄 `ui`）は同じことを `overlay` と `context_menu` に持ち、開閉のたびに両方を書く。
[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) は、`OverlayState` を正本にすると決めている。
監査は、この二重を指摘 `F08` とした。
オーバーレイの 22 の欄には、547 メソッドのうち 100 が触れる。

### 6. テストの結合

結合テストは、`VoxidApp` の欄を直接読み書きする。
`crates/voxid-gui/tests/` の 74 ファイルに、12 の責務の欄への参照が 767 か所あり、そのうち 222 か所が代入である。
`src/app/tests.rs` と `features/node_editor/tests.rs` には 104 か所あり、そのうち 42 か所が代入である。
どちらも、`app` などの変数名に欄の名前が続く箇所を正規表現で数えた概数である。

## 実装すること

### 1. 責務ごとの状態の型

`VoxidApp` の欄を、次の 12 の状態の型に移す。
`VoxidApp` は、それぞれを値として一つの欄に持つ。

| 型 | 欄の名前 | 置き場所 | 責務 |
| --- | --- | --- | --- |
| `LayoutState` | `layout` | `app/layout_state.rs` | ペインの寸法、ズーム、表示の切替と、`UiLayoutConfig` との変換 |
| `NodeEditorState` | `node_editor` | `features/node_editor/state.rs` | ノードの選択、ドラッグ、配線、グラフの描画キャッシュ |
| `DeckState` | `deck` | `features/deck_state.rs` | デッキの選択、再生の表示、SE の検索と追加待ち |
| `AssetLibraryState` | `assets` | `features/asset_library.rs` | アセットの一覧、走査、取り込み、試聴の表示 |
| `FormDrafts` | `forms` | `app/form_drafts.rs` | 設定パネルと手動登録の、確定前の入力 |
| `ConfigProfileForm` | `profile_form` | `app/config_profile_form.rs` | 設定プロファイルの、確定前の入力 |
| `DriverSetup` | `driver` | `features/driver_setup.rs` | ドライバの状態、導入と削除の進行、事前の検査 |
| `OsOutputMute` | `os_mute` | `app/os_output_mute.rs` | OS の出力のミュートと、終了時の復帰に要る記録 |
| `BridgeLink` | `bridge_link` | `app/bridge_link.rs` | 接続先のパスと、再接続の進行 |
| `WaveformFeed` | `waveform` | `app/waveform_feed.rs` | 波形の受け渡し、描画の作業領域、描画の間引き |
| `EqPanelState` | `eq` | `features/eq_panel.rs` | EQ の選択、ドラッグ、周波数の入力、曲線のキャッシュ |
| `ResidentWindow` | `resident` | `app/resident_window.rs` | ウィンドウの表示、トレイ常駐、終了の確定 |

置き場所は、[root ADR 0225](0225-module-responsibilities-and-layering.md) と [root ADR 0229](0229-allow-features-to-depend-on-bridge-facade.md) の依存の向きで決める。
一つの機能の状態は `features/` に置く。
ウィンドウ全体の状態と、`app/` か `bridge` の型（`PreparedBridgeReinit`、`DecimatedWaveformColumn` など）を要る状態は `app/` に置く。

### 2. 境界

状態の型は、次の決まりに従う。

- 欄はすべて非公開にする。外からは、値を読むメソッドと、操作の名前を持つメソッドで使う。欄ごとの機械的な setter は作らない。
- `VoxidApp`、`Context<VoxidApp>`、ほかの状態の型を参照しない。
- `GuiEngineBridge` を欄に持たず、引数にも取らない。`bridge` を呼ぶのはアダプタである。例外は `BridgeLink` で、再接続の準備のために `GuiEngineBridge::prepare_reinit` を呼ぶ。
- `VoxidConfig` の写しを新しく持たない。設定から要る値は引数で受け取る。
- `cx.notify()` を呼ばない。表示が変わったかを `bool` か、変わった内容を表す型で返す。
- 依存してよいのは、コアクレート `voxid`、`crate::ui`、`gpui` の値の型（`Bounds`、`FocusHandle`、`ScrollHandle` など）、`features/` の状態の型でない型である。`app/` に置く型は、`app/` の状態の型でない型も使ってよい。`BridgeLink` は、再接続に要る `crate::bridge` の型と `crate::tray::DaemonLifecycleState` も使う。

欄を非公開にするので、欄を書き換えるコードはその型のファイルの中だけになる。
この性質はコンパイラが守る。
`main.rs` も、欄を直接触る代わりに同じメソッドを使う。

### 3. 描画とイベントからの呼び方

描画とイベントは、今と同じく `VoxidApp` を通る。
イベントのリスナーはアダプタを呼び、アダプタは状態の型を変えてから、必要なら `bridge` への反映と再描画をする。

```rust
// リスナー（今と同じ）
cx.listener(|this, event: &MouseMoveEvent, _, cx| {
    if this.update_pane_height_drag(event.position.y.into()) {
        cx.notify();
    }
})

// アダプタ
impl VoxidApp {
    pub(in crate::app) fn update_pane_height_drag(&mut self, mouse_y: f32) -> bool {
        self.layout.update_height_drag(mouse_y)
    }

    pub(in crate::app) fn finish_pane_height_drag(&mut self) -> bool {
        if !self.layout.finish_height_drag() {
            return false;
        }
        self.persist_ui_layout();
        true
    }
}
```

描画のメソッドは `&self.layout` のように借りて読む。
状態の型は `VoxidApp` の直接の欄なので、アダプタは `self.layout` と `self.bridge` を同時に借りられる。

二つ以上の状態の型にまたがる処理は、アダプタに残す。
たとえば、下部デッキを隠すと SE の検索の入力を終えてメニューを閉じる処理（`set_bottom_deck_visible`）は、`layout`、`deck`、オーバーレイを順に呼ぶアダプタになる。

非同期処理の `OperationId` は、`LoadingTracker` を持つ `state` に返して終える。
状態の型は、受け取った結果と終える `OperationId` を戻り値で返し、`LoadingTracker` を引数に取らない。

### 4. アダプタの置き場所

状態の型を移す PR で、その型だけを使うアダプタを責務ごとのファイルに集める。
`app/views/bgm_se.rs` や `app/tray_controller.rs` のように責務のファイルがすでにあるときは、そこへ移す。
ないときは、`app/driver_setup_adapter.rs` のように、状態の型のファイルの名前に `_adapter` を付けたファイルを作る。

アダプタは、状態の型を定義するファイルに置かない。
Rust の非公開の欄は同じモジュールの中から見えるので、同じファイルに置くとアダプタが欄を直接書き換えられるためである。

複数の状態の型を使うメソッドと、`VoxidApp` に残る欄だけを使うメソッドは動かさない。

### 5. テストからの参照

結合テストのために、状態の型ごとに読む口と変える口を一つずつ置く。
口は `pub fn layout(&self) -> &LayoutState` と `pub fn layout_mut_for_test(&mut self) -> &mut LayoutState` の形とする。
テストの代入は、製品と同じ操作のメソッドに置き換える。
製品のメソッドでは作れない状態だけ、`_for_test` で終わるメソッドを状態の型に足す。

テストの書き換えは参照の形だけとし、期待する値と検査の内容を変えない。
ソースを読むテストの対象が別のファイルに移ったときは、同じ PR で読み先だけを直す。

### 6. 段階

一つの段階を一つの PR とし、どの PR の後もビルドとテストが通り、振る舞いが変わらない状態を保つ。
一つの PR では、対象の責務の欄をすべて移す。
同じ状態を新旧の両方に持つ期間を作らない。

| 段階 | 移す型 | 前提 | この順にする理由 |
| ---: | --- | --- | --- |
| 1 | `OsOutputMute`、`BridgeLink`、`ResidentWindow` | なし | 触れるファイルが少なく、境界の形と検査を先に固められる |
| 2 | `DriverSetup` | 段階 1 | `driver_assets.rs` の中でまとまっている |
| 3 | `FormDrafts`、`ConfigProfileForm` | 段階 1 | 入力の状態だけで、エンジンに触れない |
| 4 | `LayoutState` | 段階 1 | 触れるファイルが最も多い。以降の型より先に `mod.rs` の適用と保存を片付ける |
| 5 | `AssetLibraryState`、`DeckState` | 段階 4、[root ADR 0238](0238-gui-reflects-daemon-playback-state.md) の実装のマージ | `DeckPlaybackView` を含めて移すため |
| 6 | `WaveformFeed`、`EqPanelState` | 段階 4 | ズームの値が先に `LayoutState` に移っている必要がある |
| 7 | `NodeEditorState` | 段階 4、[root ADR 0239](0239-scale-node-positions-with-text-size.md) の実装のマージ | 同じファイルを変えるので、衝突を避ける |

段階 1 で、`I1` と `I2` を確かめるテストを入れる。
以降の段階は、移した型をそのテストの対象の一覧に足す。

### 7. `VoxidApp` に残すもの

次の欄は、本 ADR では `VoxidApp` に残す。

- 設定の編集とエンジンへの反映: `state`、`bridge`、`desired_config`、`session_audio`、`undo_stack`、`redo_stack`、`drag_start_config_snapshot`、`last_error`。設定を変える二つの経路を統一する、後の ADR の対象である。
- オーバーレイの 22 の欄。「指示者が決める点」の 2 で扱う。
- チャンネルの一覧、ピッカー、名前の変更、ツールチップ、時計、`AppRegions` など、ウィンドウの組み立てに使う欄。

段階 7 の後の製品のコードの欄は、[root ADR 0238](0238-gui-reflects-daemon-playback-state.md) を含めて 85 になる見込みである（218 から移す 145 を引き、状態の型の 12 を足す）。
この数は結果の見込みであり、目標にしない。

### 8. 文書

[docs/specifications.md](../specifications.md) の `crates/voxid-gui/src/` のモジュール構成の段落に、状態の型と 2 節の境界を書く。
段階 1 で段落を足し、以降は移した型を足す。

### 9. [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) との関係

本 ADR は、[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の 7 節のフェーズ 4 のうち、`FormDrafts`、`InteractionState`、`AsyncOpsState`、`LayoutBoundsCache` へ分ける部分を置き換える。
`FormDrafts` は名前を引き継ぐ。
ほかの三つは作らず、中身をそれぞれの責務の型に入れる。
フェーズ 4 のほかの内容と、`I1`〜`I7` は置き換えない。
採択するときに、0178 の `Status` 行にこの置き換えを足す。

## 実装しないこと

- 画面、操作、`debug_selector`、要素の ID、設定ファイルの形式、IPC を変えること。
- `VoxidApp` の状態を、複数の GPUI の `Entity` に分けること。
- 状態の型のためのトレイト、イベントバス、メッセージの列、依存の注入の仕組みを入れること。
- 非同期処理の 9 組の `OperationId` と `Receiver` を、共通の型にまとめること。送信側が切れたときの扱いが処理ごとに違い（`poll_driver_install` はエラーを出し、`poll_asset_scan` は何もしない）、まとめると振る舞いが変わりうる。
- `crates/voxid/src/config.rs` と `crates/voxid/src/io.rs` の分割。
- 設定を変える二つの経路（Reducer と `bridge` の直接の呼び出し、監査の `F07`）の統一。
- `render_node_editor` などの長い描画のメソッドを分けること。
- どこからも読まれない欄 `pipeline_add_kind`（`mod.rs:499`、`1663`）を消すこと。

## 指示者が決める点

次の 3 点は、指示者がすべて案 A に決めた。
本文は案 A で書いている。

1. 分ける軸は、責務とする。
   - 決めた案 A: 責務で分ける（本 ADR の本文）。一つの責務の欄が一つのファイルに集まる。
   - 理由: 547 メソッドのうち 487 が高々一つの責務の欄しか使わず、今のコードが責務の境界に沿っている。
   - 採らなかった案 B: [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) のとおり、下書き、ドラッグ、非同期処理、座標の仕組みで分ける。型は 4 つで済み、採択済みの計画を変えないが、ノードエディタの変更で `InteractionState` と `LayoutBoundsCache` の両方を読む。
2. オーバーレイの 22 の欄は、本 ADR では移さない。
   - 決めた案 A: 本 ADR に含めず、二重の状態の解消（`F08`）と一緒に、段階 7 の後の別の ADR で扱う。
   - 理由: 今の描画が個別の欄を正本にしていて [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の決めた正本と逆であり、どちらに寄せるかに専用の不変条件が要る。
   - 採らなかった案 B: 段階 8 として、二重のまま一つの型に移す。`VoxidApp` は早く小さくなるが、100 メソッドの参照を後でもう一度直す。
   - 採らなかった案 C: 段階 8 として、移すのと同時に正本を一つにする。一度で済むが、振る舞いを変えないという本 ADR の条件を保てるか分からない。
3. 状態の型の欄は、非公開にする。
   - 決めた案 A: 欄を非公開にし、テストの約 870 か所の参照を書き換える。
   - 理由: 読む範囲が減ることをコンパイラが保証するのは、欄を非公開にしたときだけである。
   - 採らなかった案 B: 欄を `pub` のまま型だけを分ける。テストの書き換えは `app.graph_zoom` を `app.layout.graph_zoom` にする置換で済むが、どこからでも書き換えられる今の問題が残る。

## 型とデータ構造

各型が受け持つ、今の欄を示す。
欄の型は変えない。

```text
LayoutState (22)
  split_ratio, eq_panel_height_px, deck_height_px, inspector_height_px,
  sidebar_tab, show_eq_panel, show_bottom_deck, se_panel_collapsed, se_selected_queue_id,
  graph_pan, graph_zoom, waveform_zoom, waveform_time_zoom, ui_text_scale, waveform_refresh_rate,
  pane_height_drag, narrow_reflow_pane, last_viewport_size,
  split_body_bounds, center_pane_bounds, window_root_bounds, sidebar_body_bounds
NodeEditorState (24)
  graph_canvas_origin, canvas_bounds, dragging_endpoint, dragging_endpoint_raw,
  panning_canvas, pan_start_pos, active_snap_guides, pending_wire_from, next_node_seq,
  drag_preview_graph, selected_graph_nodes, selected_graph_group, marquee_select,
  group_rename_input, graph_revision, graph_render_cache, dragging_dsp_param, dsp_slider_bounds_map,
  binaural_pad_bounds, inline_binaural_pad_bounds, binaural_dragging_node,
  binaural_elev_bounds, inline_binaural_elev_bounds, binaural_elev_dragging_node
DeckState (15。root ADR 0238 の後は 14)
  bgm_playing, bgm_playing_track_id, foley_playing（0238 の後は deck_playback, last_playback_poll_ms）,
  bgm_selected_track_id, bgm_transition_mode, bgm_fade_seconds,
  se_search_query, se_search_focused, se_page_index,
  cached_se_queue_statuses, last_se_queue_poll_ms,
  se_add_op_id, se_add_rx, se_add_in_flight, se_add_queue
AssetLibraryState (11)
  asset_catalog, asset_filter, asset_scan_op_id, asset_scan_generation, asset_scan_rx,
  pending_recorded_paths, asset_import_op_id, asset_import_rx, asset_import_status,
  previewing_asset_input, preview_ui_dirty
FormDrafts (26)
  show_manual_asset_form, manual_asset_name, manual_asset_path, manual_asset_category,
  active_asset_text_field, asset_text_focus, active_settings_tab, settings_asset_category,
  asset_dir_input, asset_settings_error, asset_folder_picker_op_id, asset_folder_picker_rx,
  recording_dir_input, recording_target_draft, recording_settings_error,
  recording_folder_picker_op_id, recording_folder_picker_rx,
  obs_url_input, obs_password_env_input, obs_password_input, obs_crossfade_ms_input,
  obs_fallback_snapshot_input, obs_binding_scene_input, obs_binding_snapshot_input,
  obs_binding_profile_input, obs_settings_error
ConfigProfileForm (6)
  config_profile_id_input, config_profile_name_input, config_profile_rename_target,
  config_profile_include_audio, config_profile_fallback_inline, config_profile_error
DriverSetup (9)
  platform, driver_status, preflight_report, preflight_status_message,
  driver_install_op_id, driver_install_rx, driver_uninstall_op_id, driver_uninstall_rx,
  os_settings_supported_override
OsOutputMute (5)
  os_output_muted, os_output_mute_guard, os_mute_tap_fallback,
  os_output_mute_supported, os_output_mute_backend
BridgeLink (8)
  bridge_config_path, bridge_runtime_dir, bridge_in_process_test_daemon,
  bridge_reinit_op_id, bridge_reinit_rx, bridge_reinit_spawner,
  disconnected_daemon_lifecycle, daemon_log_opener_override
WaveformFeed (8)
  producer, consumer, sim_seq, waveform_scratch_buckets, waveform_scratch_cols,
  waveform_frame_gate, recording_waveform_source, waveform_scroll_handle
EqPanelState (5)
  eq_selected_band, eq_dragging_band, eq_freq_input, eq_curve_bounds, eq_curve_cache
ResidentWindow (7)
  window_visible, tray_resident, tray_active, last_hidden_status_poll_ms,
  stop_engine_on_exit, quit_committed, window_activation_observed
```

`LayoutState` と `UiLayoutConfig` の変換は、`app/layout_state.rs` に置く。
`apply_config` は `UiLayoutConfig` を `..` を使わずに分解し、設定の欄を足したときの適用の漏れをコンパイルで見つける。

```rust
impl LayoutState {
    pub fn from_config(config: &UiLayoutConfig, se_queues: &[SeQueueConfig]) -> Self;
    /// 再読込した設定を適用する。ドラッグと座標の状態は変えない。
    pub fn apply_config(&mut self, config: &UiLayoutConfig, se_queues: &[SeQueueConfig]);
    /// `LayoutState` が受け持つ値だけを `out` に書く。
    pub fn write_into(&self, out: &mut UiLayoutConfig);
}
```

`UiLayoutConfig` の欄のうち、`center_pane_mode`、`right_pane_collapsed`、`waveform_scope`、`timebase` の 4 つは、今と同じく `state`（`VoxidShellState`）が持つ。
アダプタの `persist_ui_layout` は、この 4 つと `write_into` の結果を合わせて `bridge.set_ui_layout` に渡す。
`apply_config` が下部デッキを隠したときは、アダプタが `set_bottom_deck_visible` と同じ後始末をする。

`DeckState` が使う `SeAddDecodeOutcome` と `PendingSeAddRequest`（今は `app/mod.rs`）は `features/deck_state.rs` に移す。
`FormDrafts` が使う `AssetTextField` と `SettingsTab`（今は `app/views/settings.rs`）は `app/form_drafts.rs` に、`LayoutState` が使う `PaneHeightDragState` と寸法の計算の関数（今は `app/views/inspector.rs`）は `app/layout_state.rs` に、`OsOutputMute` が使う `OsMuteTapFallbackGuard`（今は `app/driver_assets.rs`）は `app/os_output_mute.rs` に移す。
`app/mod.rs` の公開の名前は、再エクスポートで保つ。

## 不変条件

- `I1`: 12 の状態の型の構造体の宣言に、`pub` と `pub(...)` の付いた欄は無い。
- `I2`: 状態の型を定義するファイルは、コメントと `#[cfg(test)]` のコードを除いて `VoxidApp` を参照しない。`BridgeLink` を除き、`GuiEngineBridge` も参照しない。
- `I3`: `clamped()` を通した任意の `UiLayoutConfig` `c` について、`c.se_selected_queue_id` が `None` であるか、`se_queues` にある空白でない ID であれば、`from_config(&c, se_queues)` の後に `write_into` した結果は、`LayoutState` が受け持つ欄で `c` と等しい。`write_into` は、`state` が持つ 4 つの欄を変えない。
- `I4`: `apply_config` は、進行中のペインの高さのドラッグと、測った座標を変えない。
- `I5`: `tick_ui_outcome` が同じ入力に対して返す `app_dirty` と `waveform_dirty` は、移す前と等しい。
- `I6`: 終了の処理は、OS のミュートの復帰、`bridge.shutdown()` の順に行う。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 状態の型に `pub` の欄を一つ足す | テストが失敗する | `I1` |
| `features/driver_setup.rs` に `&mut GuiEngineBridge` の引数を足す | テストが失敗する | `I2` |
| `se_queues` が空で、`se_selected_queue_id` が `Some` | 選択は `None` になり、ほかの欄は往復で保たれる | `I3` |
| `se_queues` が一つで、その ID が選択と一致する | 選択が往復で保たれる | `I3` |
| ズームと寸法が範囲の下限と上限に等しい | 値が往復で保たれる | `I3` |
| 分割線のドラッグ中に、外で変えた `config.toml` を再読込する | ドラッグが続き、寸法は再読込した値になってから次のマウスの移動で更新される | `I4` |
| 何も変わらない tick | `app_dirty` も `waveform_dirty` も `false` | `I5` |
| `bridge` が無い状態での終了 | ミュートの復帰だけを行う | `I6` |

## 受けいれ条件

- `A1`: 各段階で、`cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、CI の既存のジョブが通る。
- `A2`: 各段階の後、移した欄について「調査した事項」の 2 節のコマンドが返すファイルは、その型を定義するファイルを除いて 0 件である。
- `A3`: 段階 4 の後、保存する表示の設定を一つ足すときに変える GUI のファイルは、使う画面を除いて `app/layout_state.rs` だけである。確かめるために、`UiLayoutConfig` に仮の欄を足し、保存と適用が動くまでの差分のファイルの一覧を PR に貼る。仮の欄はコミットしない。
- `A4`: 状態の型ごとに、`VoxidApp` を作らずに振る舞いを確かめる単体テストが一つ以上ある。
- `A5`: 結合テストの差分に、期待する値の変更、テストの削除、`#[ignore]` の追加が無い。レビューで確かめる。
- `A6`: 段階 4、5、7 の後、macOS の実機で「テスト設計」の手順を行い、移す前と同じに動く。
- `A7`: [docs/specifications.md](../specifications.md) のモジュール構成の段落が、移した型と一致する。

`A2` と `A3` は、一つの責務を変えるときに読む範囲が減ることを確かめる条件である。
今は、保存する表示の設定に触れるファイルが 17、デッキに触れるファイルが 7 ある。
後では、欄を書き換えるコードを知るには型の定義のファイルを読めば足りる。
ほかのファイルは、その型の操作を呼ぶだけになる。

## テスト設計

`crates/voxid-gui/tests/adr0240_app_state_boundaries.rs` に、ソースを読むテストを置く。
状態の型の名前とファイルの対の一覧を持ち、段階ごとに対を足す。

- `adr0240_i1_state_types_have_no_public_fields`
- `adr0240_i2_state_types_do_not_reference_app_or_bridge`

振る舞いのテストは、状態の型の単体テストか、`VoxidApp` を作るテストに置く。

- `adr0240_i3_layout_round_trips_through_ui_layout_config`: 既定値、下限、上限、キューが空のときを確かめる。
- `adr0240_i3_write_into_keeps_shell_owned_fields`
- `adr0240_i4_apply_config_keeps_height_drag_and_bounds`
- `adr0240_i5_idle_tick_is_not_dirty`: `VoxidApp` を作り、何も変えずに tick を進める。
- `adr0240_i6_exit_restores_mute_before_bridge_shutdown`: 記録を取るミュートのバックエンドを使う。`bridge` の停止の順を外から観察できないときは、`finalize_app_exit` の本文の順をレビューで確かめ、PR に書く。

`I3` から `I6` のテストは、欄を移す前のコミットで今の振る舞いに対して書けるものを先に書き、移した後も通ることを確かめる。
`I5` の再描画は、既存の `adr0222` と `adr0033` のテストも確かめる。

`A6` の手順は次のとおりである。

1. 段階 4: 四つの分割線、波形とノードエディタのズーム、文字の大きさを変え、アプリを再起動して値が残ることを見る。
2. 段階 5: BGM、Foley、SE を再生し、アセットの走査、試聴、デッキへのドロップをする。
3. 段階 7: ノードの移動、範囲選択、配線、グループの名前の変更、DSP のスライダーの操作、元に戻す操作をする。

## トレードオフ

- 値を読むメソッドが増える。欄を直接読む書き方より行数は増えるが、書き換える場所が型のファイルに限られる。
- 結合テストの参照を約 870 か所書き換える。書き換えは段階ごとに分かれるが、同じテストを変えるほかの PR と衝突しやすい。段階の間隔を詰め、一つの段階の PR を長く開いたままにしない。
- `VoxidApp` には 85 の欄が残る。設定の編集とオーバーレイは、それぞれの ADR で扱うまで大きいままである。
- 複数の責務にまたがるアダプタは残り、呼ぶ順番の知識は `VoxidApp` に集まる。順番を変える処理は少なく、イベントの仕組みに分散させるより追いやすい。

採らなかった案は次のとおりである。

- 状態を GPUI の `Entity` に分ける。状態の間の呼び出しが `entity.update` の入れ子になり、同じ `Entity` を更新中にもう一度更新しない注意が要る。[root ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md) の再描画の分離も設計し直しになる。今の再描画の問題は同 ADR が扱っており、`Entity` を増やす理由が無い。
- トレイトかイベントバスで状態の型をつなぐ。どの型も実装は一つで、呼ぶ側も `VoxidApp` だけなので、差し替える相手が無い。
- `VoxidApp` をファイルだけで分け、構造体はそのままにする。すでに 24 ファイルに分かれているが、どの欄をどこが変えるかは分からないままである。
- 一つの PR で全部を移す。途中の壊れた状態は無くなるが、欄 146 とテストの約 870 か所を一度にレビューすることになり、振る舞いの変化を見落としやすい。

## 参考文献

- モジュール責務監査: `docs/research/2026-12-21-module-responsibility-audit.md`（ブランチ `docs/module-responsibility-audit`、コミット `5b07fb0`）、指摘 `F04`、`F05`、`F07`、`F08`、`F21`。
- [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)、2 節、6 節、7 節、`I1`、`I5`。
- [root ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md)。
- [root ADR 0225](0225-module-responsibilities-and-layering.md)、3 節、「実装しないこと」、`I5`、`I7`。
- [root ADR 0229](0229-allow-features-to-depend-on-bridge-facade.md)、1 節。
- [root ADR 0238](0238-gui-reflects-daemon-playback-state.md)（ブランチ `feat/adr-0238-playback-state`、`3c2fc05`）。
- [root ADR 0239](0239-scale-node-positions-with-text-size.md)（ブランチ `feat/adr-0239-scale-node-positions`、`2ca5ad0`）。
