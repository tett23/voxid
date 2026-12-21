# ADR 0222: 波形の再描画範囲の分離と波形の更新間隔の設定

Status: accepted-pending {"depends":["docs/adr/0033-gui-conditional-redraw-and-30fps-throttle.md","docs/adr/0035-waveform-column-decimation-and-true-peak-threshold.md","docs/adr/0088-design-principle-uninterrupted-waveform-continuity.md","docs/adr/0165-high-resolution-waveform-zoom-and-detail.md","docs/adr/0181-gui-view-switch-cpu-optimization.md"]}

## 文脈

指示者から、波形ビューを表示していると `voxid-gui` が CPU を使い、OBS などのキャプチャと組み合わせると負荷が高いという報告があった。
[計測記録](../benchmarks/2026-12-21-waveform-view-cpu.md)では、M1 Max で `main`（`49ce28c`）のリリースビルドを常駐デーモンへ `AttachedClient` として接続し、波形 3 トラックに信号を流したとき、プロセス CPU 使用率は `Split` で `22.8%`、`Waveform2D` で `23.1%` だった。
一方で、波形を表示しない `NodeEditor` は `1.4%`、`Waveform2D` で `Freeze` を有効にしたときは `0.6%` だった。

負荷の大部分は、波形そのものの描画ではなく、ウィンドウ全体の作り直しである。
同じ計測で、メインスレッドの `Window::draw` は標本の `32.8%` から `41.8%` を占めたが、そのうち `paint_waveform_canvas` は `3.9%` から `5.7%` にとどまった。
残りの多くは `VoxidApp::render`、`request_layout` と `taffy`、`prepaint`、`paint`、左ペインの再構築（`Split` では Node Editor の再構築も）、`malloc` だった（これらの割合は入れ子で重なる）。
原因は、33 ms ごとの波形の更新がルートの `VoxidApp` に `cx.notify()` を送り、ウィンドウの全要素を作り直していることである。

[root ADR 0181](0181-gui-view-switch-cpu-optimization.md) は、この問題への対策を `P3`（波形ペインを独立した GPUI サブ `Entity` へ分離）として挙げ、`P0` から `P2` の実装後の実測で目標を超えたら実施するとした。
`P0` から `P2` は `72d9bf2`（`perf(gui): implement root ADR 0181 view-switch CPU and hot-path optimizations`）で実装済みであり、今回計測した `49ce28c` に含まれる。
今回の計測は同 ADR の `A6`（各表示で定常 CPU `5.0%` 以下）を満たしておらず、`P3` を実施する条件に当たる。
そのため、本 ADR は `P3` を GPUI 0.3 の仕組みに合わせて具体化し、OBS と併用する利用者が波形の更新間隔を下げられる設定を加える。

## 調査した事項

本節には、`main`（`49ce28c`）のソースと、`~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/` にある `gpui-0.3.0` と `gpui_platform_macos-0.3.0` のソースを `rg` と `sed -n` で読んで確かめたことを書く。
`voxid-gui` の `Cargo.toml` は `gpui = "0.3.0"` を指定し（`crates/voxid-gui/Cargo.toml:27`）、`Cargo.lock` も `gpui` `0.3.0` を固定している。
推測は推測と明記する。

### 1. voxid の再描画の経路

33 ms のタイマーは、`tick_ui()` が `true` を返すとルートの `VoxidApp` に `cx.notify()` を送る。
定数は `crates/voxid-gui/src/app/mod.rs:299` の `pub const UI_TICK_INTERVAL_MS: u64 = 33;` で、ループは `crates/voxid-gui/src/app/mod.rs:1288-1303`（`if app.tick_ui() { cx.notify(); }` は 1294 行目から）にある。
`tick_waveform`（`crates/voxid-gui/src/app/driver_assets.rs:1032`）は、バケットを一つでも取り出すと `return !frozen && waveforms_visible;`（同 1061 行目）を返す。
したがって、`Waveform2D` と `Split` ではバケットが届く限り毎ティック `true` になり、ルートの `cx.notify()` が 30 fps で発火する。

ウィンドウのルートは `VoxidApp` そのものである。
`crates/voxid-gui/src/main.rs:560-577` の `cx.open_window` は、`cx.new(|cx| VoxidApp::new_with_config_and_policy(...))` で作った `Entity<VoxidApp>` をルートとして返す。
`VoxidApp::render`（`crates/voxid-gui/src/app/mod.rs:572`）は、トップバー、左ペイン（`render_sidebar`）、中央ペイン（`render_center_pane`）、右ペイン（`render_right_pane`）、下部デッキ（`render_bottom_bgm_se_deck`）、メニューとモーダルを、毎回すべて組み立てる（同 840-1010 行目）。
voxid-gui の中で `.cached(` を使う箇所は無く、`cx.new(` で作る `Entity` は、`main.rs` でウィンドウのルートを作る 3 か所（`main.rs:240`、`main.rs:494`、`main.rs:573`）を除くと、ドラッグ中のゴースト表示（`DragAssetGhost`、`DragChannelGhost`）だけである（`rg -n '\.cached\(|cx\.new\(|cx\.observe\(' crates/voxid-gui/src`）。

波形の状態は `VoxidApp` が持つ。
`TrackWaveformHistory` は `self.state.histories` にあり、`tick_waveform` が書き（`driver_assets.rs:1054`）、`render_center_pane` が読む（`crates/voxid-gui/src/app/views/waveform.rs:1145`）。
ほかに `histories` を触るのは、構成の再読込みでチャンネルの無い履歴を消す `crates/voxid-gui/src/bridge/mod.rs:393` だけである。
ズーム（`waveform_zoom`、`waveform_time_zoom`）は `VoxidApp` のフィールド、`timebase`、`waveform_scope`、`frozen` は `self.state` のフィールドであり、波形ツールバーとスクロールのリスナーが書き換えて `cx.notify()` を呼ぶ（`waveform.rs:1098-1612`）。
1 トラックの組み立ては `render_waveform_track`（`waveform.rs:1618`）で、テスト用の数え上げ `waveform_track_build_count_for_test` を持つ。

`tick_ui` は、トレイに隠したウィンドウでは波形を更新しない。
`crates/voxid-gui/src/app/mod.rs:2281` の `if !self.window_visible { ... return false; }` が該当し、`window_visible` はトレイの表示切替（`tray_controller.rs:27`、`tray_controller.rs:361`）と終了処理（`quit_controller.rs:71`）だけが書き換える。
ウィンドウが他のウィンドウに覆われた状態や最小化は、`window_visible` に反映されない。

### 2. GPUI 0.3 の部分再描画の仕組み

GPUI 0.3 では、ルートのビューは毎フレーム `render` を呼ばれる。
`Window::draw_roots` はルートを `self.root.as_ref().unwrap().clone().into_any_element()`（`gpui-0.3.0/src/window.rs:4488`）でキャッシュなしの要素にし、`request_layout_view`（`gpui-0.3.0/src/view.rs:479-500`）はキャッシュの指定が無いとき `render(window, cx)` を呼ぶ。
したがって、子の `Entity` だけを `notify` しても、フレームを描く限りルートの `VoxidApp::render` は必ず走る。

`notify` された `Entity` は、自身と描画木の上の祖先のビューすべてを汚れたとみなす。
`App::notify`（`gpui-0.3.0/src/app.rs:3444-3478`）は `WindowInvalidator::invalidate_view` を呼び、`Window::draw` の始め（`window.rs:4201`）の `invalidate_entities`（`window.rs:4379-4385`）が `mark_view_dirty` を呼ぶ。
`mark_view_dirty`（`window.rs:2860-2872`）は `dispatch_tree.view_path_reversed(view_id)` をたどり、祖先のビューを `dirty_views` に入れる（コメントは "Mark ancestor views as dirty."）。
したがって、子を `notify` すると祖先のキャッシュも無効になり、兄弟のビューは汚れない。

キャッシュしたビューは、汚れておらず、範囲と描画の条件が前のフレームと同じときに、`render`、レイアウト、`prepaint`、`paint` を省く。
`AnyView::cached` と `Entity::cached`（`view.rs:40-48`、`view.rs:249-260`）は `ViewElement` にレイアウトの `StyleRefinement` を持たせる。
キャッシュしたビューの `request_layout` は中身を作らずに `style` だけでレイアウトを要求し（`view.rs:488-494`）、`prepaint_view` は `bounds`、`content_mask`、`text_style`、`opacity` が前と同じで `!window.dirty_views.contains(&entity_id)` かつ `!window.refreshing` のとき前の `prepaint` を再利用する（`view.rs:544-559`）。
`paint_view` も同じ条件で前の `paint` を再利用する（`view.rs:607-640`）。
`Entity::cached` の文書は、キャッシュには決まった大きさが要り、中身から測らずに `style` でレイアウトすると述べる（`view.rs:249-256`）。

ビューの中で別の `Entity` を読んでも、その `Entity` の `notify` は読んだビューを汚さない。
`invalidate_view`（`window.rs:177-202`）は、通知された `Entity` の ID を `dirty_views` に入れ、`mark_view_dirty` はその ID の描画木の位置から祖先をたどるだけである。
一方で `invalidate_view` は、描画中でないとき（`draw_phase == DrawPhase::None`）に `Effect::Notify` を積み（`window.rs:194`）、`Context::observe`（`gpui-0.3.0/src/app/context.rs:63`）で登録した観測者を呼ぶ。
ウィンドウが描いている `Entity` が描画中に `notify` されたときは、`App::notify` が `invalidate_view` だけを呼び（`app.rs:3470-3473`）、`invalidate_view` は `Effect::Notify` を積まないため（`window.rs:181` の分岐）、観測者は呼ばれない。

GPUI 0.3 はウィンドウの表示状態を `WindowVisibility` で取れる。
`gpui-0.3.0/src/platform.rs:89-117` の文書は、macOS では `NSWindow.occlusionState` を使い、完全に覆われたウィンドウ、最小化したウィンドウ、別の Space のウィンドウ、眠っているディスプレイ上のウィンドウを `Hidden` とし、`Hidden` のウィンドウにはフレームを要求しないと述べる。
API は `Window::visibility`、`Window::is_visible`、`Window::observe_window_visibility`（`window.rs:2951-2975`）と `Context::observe_window_visibility`（`app/context.rs:426-440`）である。
macOS の実装では、`window_did_change_occlusion_state`（`gpui_platform_macos-0.3.0/src/window.rs:3354-3375`）が、`occlusionState` に `Visible` が無いとき `stop_display_link()` を呼ぶ。
止めた display link は、`notify` から呼ばれるフレームの waker では再開しない（`gpui_platform_apple-0.3.0/src/display_link.rs:182-185` の `FrameDemand::wake` は `active` を返すだけで、`DisplayLinkFrames::wake`（同 244-248 行目）は `active` のときだけ一時停止を解く）。
したがって、覆われたウィンドウや最小化したウィンドウでは `display_link_fired` が止まり、`Window::draw` は走らない。

GPUI 0.3 は、非アクティブなウィンドウのフレーム間隔の下限を既定で 33.333 ms（約 30 fps の上限）にしている。
`WindowOptions` の `inactive_frame_interval` と `low_power_frame_interval` の既定値は `Duration::from_micros(33_333)`（`platform.rs:2865-2875`、`platform.rs:3034-3035`）で、voxid は `..Default::default()` のまま使う（`crates/voxid-gui/src/main.rs:561-568`）。
voxid の波形の更新はもともと 33 ms ごとであり、この下限より間隔が長いため、OBS を前面にして voxid が非アクティブになっても、この下限で再描画は減らない（コードから導いたことで、計測はしていない）。

### 3. 設定の置き場所

波形の表示の設定は `UiLayoutConfig`（`crates/voxid/src/config.rs:1047-1094`）にある。
`waveform_scope`、`timebase`、`waveform_zoom`、`waveform_time_zoom` が同じ構造体にあり、列挙型は `deserialize_or_default`（`config.rs:939`）で不正な値を既定値に戻す。
`ui_layout` は機械ごとの設定で、構成プロファイルではなくルートの `config.toml` に残る（`config.rs:2497-2499`）。

### 4. 計測から読めること

[計測記録](../benchmarks/2026-12-21-waveform-view-cpu.md)の数値のうち、本 ADR の判断に使うものは次のとおりである。

| 項目 | `Split` | `Waveform2D` | `NodeEditor` |
| --- | ---: | ---: | ---: |
| プロセス CPU 使用率（平均） | 22.8% | 23.1% | 1.4% |
| `Window::draw` | 41.8% | 32.8% | 1.1% |
| `VoxidApp::render` | 8.0% | 4.0% | — |
| `paint_waveform_canvas` | 3.9% | 5.7% | 0.0% |
| `Scene::try_insert_primitive` などの `insert_primitive` | — | 4.9% | — |
| `render_node_editor` | 3.2% | 0.0% | 0.1% |
| `render_sidebar_*` | 3.4% | 2.7% | 0.1% |

`Freeze` 中の `0.6%` は、波形の描画を止めたときの残りの負荷が小さいことを示す。
推測として、波形を表示しているときの CPU 使用率は 1 秒あたりのフレーム数にほぼ比例する。

## 実装すること

### 1. 画面を領域ごとにキャッシュするビューへ分ける

`VoxidApp` は、ウィンドウのルートと状態の持ち主のまま残す。
そのうえで、重い領域を `AppRegion` という子の `Entity` に分け、`VoxidApp::render` からは `Entity::cached(style)` で埋め込む。
分ける領域は次の 5 つである。

| `AppRegionKind` | 中身（今の関数） | 波形の更新で作り直すか |
| --- | --- | --- |
| `Sidebar` | `render_sidebar`（狭い幅では `render_sidebar_for_reflow`） | 作り直さない |
| `NodeEditor` | `render_node_editor` | 作り直さない |
| `RightPane` | `render_right_pane` | 作り直さない |
| `BottomDeck` | `render_bottom_bgm_se_deck`（狭い幅では `render_bottom_bgm_se_deck_for_reflow`） | 作り直さない |
| `WaveformTracks` | `render_center_pane` のうち `waveform-tracks` のスクロールコンテナとその中のトラック、キャンバス、メータ、空の状態のカード | 作り直す |

ルートの `VoxidApp::render` に残すのは、トップバー、中央ペインのツールバー、波形ツールバー、領域を並べる外枠の `div`、分割線、トースト、メニュー、モーダルである。
GPUI 0.3 ではルートの `render` が毎フレーム走るため（調査した事項 2）、ルートに残す部分は、領域の外枠、高さが中身で決まるために `cached` にできない部分、重ねて出すトースト、メニュー、モーダルに限る。
トップバーは `min_h(px(44.0))` と `flex_col()` で高さが中身で決まるため（`crates/voxid-gui/src/app/views/top_bar.rs:645-653`）、本 ADR ではルートに残す。

`AppRegion` は、`VoxidApp` への弱い参照と領域の種類を持ち、`VoxidApp` の `notify` を観測して自身を `notify` する。
`render` では `self.app.update(cx, |app, cx| app.render_region(self.kind, window, cx))` で今の描画関数を呼び、要素を返す。
リスナーは今と同じく `Context<VoxidApp>` の `cx.listener` で作るため、状態の書き換えとその後の `cx.notify()` は `VoxidApp` に届く。
`VoxidApp` の `notify` は観測によりすべての `AppRegion` に伝わるため、設定の変更（ズーム、`timebase`、`waveform_scope`、`frozen`、チャンネルの表示）は今と同じ 1 回の `cx.notify()` で全領域に反映される。

領域の `Entity` は、`VoxidApp` の初回の `render` で作り、`VoxidApp` のフィールド `regions: Option<AppRegions>` に持つ。
`VoxidApp::new_with_config*` は `cx.new` の閉包の中で走るため、まだ `Entity<VoxidApp>` を観測できない（推測）。
初回の `render` では `cx.entity()` を観測の対象に使える。

`cached` に渡す `style` は、その領域の今の外側の `div` のレイアウトの指定（幅、高さ、`flex_1`、`min_h(px(0.0))` など）と同じにする。
領域の大きさが中身で決まる指定（`min_h` だけで高さを決めない `flex_col` など）を持つ領域は、外側の `div` に決まった大きさを与えてから `cached` にする。
`Split` では、`split_ratio` で決まる高さを `NodeEditor` と `WaveformTracks` の外枠に与える。

波形の状態の持ち主は変えない。
`histories`、`waveform_scratch_buckets`、`waveform_scratch_cols`、ズーム、`timebase`、`frozen` は `VoxidApp` に残し、`WaveformTracks` の `render` は `VoxidApp` から読む。
状態を `AppRegion` へ移さないため、`tick_waveform`、`bridge/mod.rs` の履歴の整理、既存のテストは今の場所のまま動く。

### 2. 波形の更新ではルートを notify しない

`tick_ui` の結果を、ルートを作り直すかと、波形の領域だけを作り直すかの 2 つに分ける。
新しい `tick_ui_outcome()` は `UiTickOutcome { app_dirty, waveform_dirty }` を返す。
`app_dirty` は、今の `tick_ui` の判定から `tick_waveform` の戻り値を除いたものである（ローディング、録音の経過秒、SE キューの状態、IO の診断、CPU 使用率の表示、ツールチップなど）。
`waveform_dirty` は、`tick_waveform` の戻り値を、後述の `WaveformFrameGate` に通したものである。

33 ms のタイマーは、新しい `apply_tick_outcome(outcome, cx)` を呼ぶ。
`app_dirty` が `true` なら、今と同じく `VoxidApp` に `cx.notify()` を送る。
`app_dirty` が `false` で `waveform_dirty` が `true` なら、`regions.waveform_tracks` だけを `notify` する。
`regions` がまだ無いとき（初回の `render` の前）は、`VoxidApp` に `cx.notify()` を送る。

この分け方で、波形の更新のフレームでは、ルートの `render` とルートに残した部分（トップバー、ツールバー、外枠など）と `WaveformTracks` だけが作り直され、ほかの 4 領域は前のフレームの `prepaint` と `paint` を再利用する。
`WaveformTracks` の祖先がルートの `VoxidApp` だけになるように、`WaveformTracks` を `NodeEditor` など別の `AppRegion` の中に入れない（調査した事項 2 の祖先の扱い）。

既存の `tick_ui() -> bool` は、`tick_ui_outcome()` の `app_dirty || waveform_dirty` を返す互換の関数として残す。
`tick_waveform() -> bool` の意味（[root ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md) `I2`）と、波形を表示しないときに波形だけを理由に `true` を返さない決まり（[root ADR 0035](0035-waveform-column-decimation-and-true-peak-threshold.md) `I2`）は変えない。

### 3. 波形の更新間隔を設定で選べるようにする

`UiLayoutConfig` に `waveform_refresh_rate: WaveformRefreshRate` を加える。
OBS と併用するかは機械ごとに違うため、機械ごとの設定である `ui_layout` に置く（調査した事項 3）。
TOML のキーは `[ui_layout]` の `waveform_refresh_rate` で、値は `"fps30"`、`"fps15"`、`"fps10"` の 3 つ、既定値は今と同じ `"fps30"` である。
キーが無いときと値が不正なときは、`deserialize_or_default` で `"fps30"` に戻す。
値は列挙型で閉じているため、数値の clamp は要らない。

| 値 | 表示 | 波形を描くティックの間隔 | 名目の間隔（33 ms × ティック数） |
| --- | --- | ---: | ---: |
| `fps30`（既定） | `30 fps` | 1 ティックごと | 33 ms |
| `fps15` | `15 fps` | 2 ティックごと | 66 ms |
| `fps10` | `10 fps` | 3 ティックごと | 99 ms |

33 ms のタイマーの間隔は変えない。
IPC のポーリング、デバウンス保存、波形の履歴への蓄積は毎ティック続け（[root ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md) `I3`、[root ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md)）、波形の領域を `notify` する頻度だけを下げる。
間引いたティックで届いたバケットは履歴に入るため、次に描くフレームでまとめて表示される。

`WaveformFrameGate` は、波形の更新の保留と、前に波形を描いてからのティック数を持つ。
毎ティック、ティック数を 1 増やし、`tick_waveform` が `true` なら保留にする。
`app_dirty` が `true` のときは、ルートの作り直しで波形も描かれるため、保留を消してティック数を 0 に戻し、`waveform_dirty` は `false` にする。
`app_dirty` が `false` で、保留があり、ティック数が `ticks_per_frame()` 以上のときは、保留を消してティック数を 0 に戻し、`waveform_dirty` を `true` にする。
ティック数の初期値は `u32::MAX` とし、増やすときは飽和させる。
これにより、起動後の最初のバケットは、間隔の設定にかかわらず届いたティックで描かれる。
前に描いてから `ticks_per_frame()` ティック以上たった後に届いたバケットも、同じく待たずに描かれる。

設定画面の `Appearance` タブに、`Waveform refresh rate` の行を加える。
行には `30 fps`、`15 fps`、`10 fps` の 3 つの `pill_button`（ID は `waveform-refresh-fps30`、`waveform-refresh-fps15`、`waveform-refresh-fps10`）を並べ、押すと `waveform_refresh_rate` を書き換えて `persist_ui_layout()` で保存する。
行の説明には、OBS などと併用して負荷を下げたいときに下げる旨を書く。

### 4. 仕様書への影響

実装のときに `docs/specifications.md` の次の箇所を直す。

- 607 行目の「GUI は条件付き再描画（30 fps 上限）」に、波形の更新ではルート以外の領域を再構築しないことと、`waveform_refresh_rate` で 30、15、10 fps を選べることを加え、本 ADR へリンクする。
- 377 行目の波形非停止原則の段落は、33 ms の `tick_ui` が続くことを述べるだけなので変えない。
- 290 行目の UI レイアウトと表示状態の永続化の段落にある `ui_layout` のキーの一覧に、`waveform_refresh_rate` と既定値 `"fps30"` を加える。

### 5. [root ADR 0181](0181-gui-view-switch-cpu-optimization.md) との関係

本 ADR は [root ADR 0181](0181-gui-view-switch-cpu-optimization.md) の `P3` を置き換える。
`P3` は波形ペインだけをサブ `Entity` にするとしていたが、GPUI 0.3 ではルートと祖先が毎フレーム作り直されるため、波形ペインを分けるだけでは左ペインや Node Editor の再構築を避けられない（調査した事項 2）。
本 ADR は、波形以外の領域をキャッシュするビューにすることで、`P3` の目的（`Split` の波形の更新で Node Editor を作り直さない）を満たす。
本 ADR を採択するときに、[root ADR 0181](0181-gui-view-switch-cpu-optimization.md) の `Status` 行に `P3` の置き換えを記す。

## 実装しないこと

- ウィンドウが覆われた、最小化された、別の Space にあるときに波形の `notify` を止める処理は入れない。
  macOS では GPUI 0.3 がその状態のウィンドウの display link を止め、`Window::draw` が走らないためである（調査した事項 2）。
  `notify` そのものは `dirty` の印を付けるだけで、ウィンドウが見えたときの 1 フレームにまとまる。
  トレイに隠したときは、今の `window_visible` の判定（`crates/voxid-gui/src/app/mod.rs:2281`）で波形の更新を既に止めている。
- `UI_TICK_INTERVAL_MS`（33 ms）は変えない。
- `WindowOptions` の `inactive_frame_interval` と `low_power_frame_interval` は変えない。
  本 ADR の間隔の設定は、voxid が `notify` する頻度で決める。
- トップバー、中央ペインのツールバー、波形ツールバーをキャッシュするビューにしない。
  高さが中身で決まり、`cached` に決まった大きさを渡せないためである。
- 波形の状態（`histories` など）を `VoxidApp` から `AppRegion` へ移さない。
- 波形のキャンバスの描画方法（`paint_waveform_canvas` の列の間引きと `quad` の数、[root ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md) `I3`）は変えない。
- GPU の負荷と、OBS を同時に動かしたときの負荷は、本 ADR の受けいれ条件にしない（計測記録の限界のとおり、まだ計測していない）。
- Windows と Linux のウィンドウの表示状態の扱いは変えない。

## 型とデータ構造

`crates/voxid/src/config.rs` に次の型を加え、`UiLayoutConfig` にフィールドを加える。

```rust
/// Waveform redraw rate selectable for low-overhead use alongside OBS (root ADR 0222).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveformRefreshRate {
    #[default]
    Fps30,
    Fps15,
    Fps10,
}

impl WaveformRefreshRate {
    /// Number of 33 ms UI ticks between waveform frames: 1, 2, or 3.
    #[must_use]
    pub const fn ticks_per_frame(self) -> u32;

    /// Nominal frames per second shown in Settings: 30, 15, or 10.
    #[must_use]
    pub const fn nominal_fps(self) -> u32;
}

pub struct UiLayoutConfig {
    // ... 既存のフィールド ...
    #[serde(deserialize_with = "deserialize_or_default")]
    pub waveform_refresh_rate: WaveformRefreshRate,
}
```

`crates/voxid-gui/src/app/` に次の型を加える。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UiTickOutcome {
    /// Root `VoxidApp` must be notified (all regions redraw via observation).
    pub app_dirty: bool,
    /// Only the `WaveformTracks` region must be notified.
    pub waveform_dirty: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WaveformFrameGate {
    pending: bool,
    ticks_since_frame: u32, // starts at u32::MAX, saturating
}

impl WaveformFrameGate {
    pub(crate) const fn new() -> Self;
    /// Returns `waveform_dirty` for this tick.
    pub(crate) fn on_tick(
        &mut self,
        waveform_updated: bool,
        app_dirty: bool,
        rate: WaveformRefreshRate,
    ) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AppRegionKind {
    Sidebar,
    NodeEditor,
    RightPane,
    BottomDeck,
    WaveformTracks,
}

pub(crate) struct AppRegion {
    app: WeakEntity<VoxidApp>,
    kind: AppRegionKind,
    _app_observer: Subscription, // cx.observe(&app, |_, _, cx| cx.notify())
    #[cfg(test)]
    render_count_for_test: Cell<usize>,
}

pub(crate) struct AppRegions {
    pub sidebar: Entity<AppRegion>,
    pub node_editor: Entity<AppRegion>,
    pub right_pane: Entity<AppRegion>,
    pub bottom_deck: Entity<AppRegion>,
    pub waveform_tracks: Entity<AppRegion>,
}
```

`VoxidApp` には次のフィールドとメソッドを加える。

- `regions: Option<AppRegions>`（初回の `render` で作る）
- `waveform_refresh_rate: WaveformRefreshRate`（`UiLayoutConfig` から読み、`persist_ui_layout` で書く）
- `waveform_frame_gate: WaveformFrameGate`
- `pub fn tick_ui_outcome(&mut self) -> UiTickOutcome`
- `pub fn apply_tick_outcome(&mut self, outcome: UiTickOutcome, cx: &mut Context<Self>)`
- `pub(crate) fn render_region(&mut self, kind: AppRegionKind, window: &mut Window, cx: &mut Context<Self>) -> AnyElement`
- `#[cfg(test)] node_editor_build_count_for_test: Cell<usize>`（`render_node_editor` の呼び出しを数える）

## 不変条件

- `I1`: `regions` を作った後、`UiTickOutcome { app_dirty: false, waveform_dirty: true }` を `apply_tick_outcome` に渡したフレームでは、`Sidebar`、`NodeEditor`、`RightPane`、`BottomDeck` の `AppRegion::render` と `render_channel_row` と `render_node_editor` の呼び出しは 0 回で、`WaveformTracks` の `AppRegion::render` は 1 回である。
- `I2`: `ThreePane` の `Split` で `regions` を作った後、`VoxidApp` に `cx.notify()` を描画の外で送ったフレームでは、5 つの `AppRegion::render` がそれぞれ 1 回ずつ呼ばれる。
- `I3`: 任意の状態で、`tick_ui()` の戻り値は、同じ状態から呼んだ `tick_ui_outcome()` の `app_dirty || waveform_dirty` と等しい。
- `I4`: 任意の `WaveformRefreshRate` の `rate` と任意の `(waveform_updated, app_dirty)` の列について、`WaveformFrameGate::on_tick` が `true` を返す 2 つのティックの番号の差は `rate.ticks_per_frame()` 以上であり、`app_dirty` が `true` のティックでは `false` を返す。
- `I5`: 任意の `rate` について、保留があり `app_dirty` が `false` のティックが `rate.ticks_per_frame()` 回続くと、そのうちのいずれかで `WaveformFrameGate::on_tick` は `true` を返す（保留したまま描かない状態が続かない）。
- `I6`: `self.state.frozen == true` のとき、または `center_pane_mode.is_waveform_visible() == false` のとき、`tick_ui_outcome()` の `waveform_dirty` は `false` である。
- `I7`: `UiLayoutConfig` の `waveform_refresh_rate` は、キーが無いときと 3 つの値以外のときに `WaveformRefreshRate::Fps30` になり、3 つの値は TOML への書き出しと読み込みで元に戻る。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Split`、チャンネル 1 本、`regions` 作成済みで、波形だけの `UiTickOutcome` を 1 回適用 | 4 領域と `render_channel_row` と `render_node_editor` は 0 回、`WaveformTracks` は 1 回 | `I1` |
| `Waveform2D`、チャンネル 0 本（空の状態のカード）で、波形だけの `UiTickOutcome` を 1 回適用 | 4 領域は 0 回、`WaveformTracks` は 1 回 | `I1` |
| `ThreePane` の `Split`、`regions` 作成済みで、`VoxidApp` に `cx.notify()` を 1 回 | 5 領域がそれぞれ 1 回 | `I2` |
| 新しいバケットなし、バケット 1 件、`frozen == true` でバケット 1 件の 3 つの状態 | 各状態で `tick_ui() == (app_dirty \|\| waveform_dirty)` | `I3` |
| `Fps30`、ティック 1 から 3 で毎回 `waveform_updated = true`、`app_dirty = false` | `true`、`true`、`true` | `I4`, `I5` |
| `Fps15`、ティック 1 から 4 で毎回 `waveform_updated = true`、`app_dirty = false` | `true`、`false`、`true`、`false` | `I4`, `I5` |
| `Fps10`、ティック 1 から 4 で毎回 `waveform_updated = true`、`app_dirty = false` | `true`、`false`、`false`、`true` | `I4`, `I5` |
| `Fps10`、ティック 1 で `waveform_updated = true` かつ `app_dirty = true`、ティック 2 で `waveform_updated = false`、`app_dirty = false` | `false`、`false`（ティック 1 のルートの作り直しで描いたため保留は残らない） | `I4` |
| `Fps15`、ティック 1 で `waveform_updated = true`、ティック 2 と 3 で `waveform_updated = false`、`app_dirty = false` | `true`、`false`、`false` | `I4`, `I5` |
| 新しい `WaveformFrameGate` で、ティック 1 に `Fps10` で `waveform_updated = true` | `true`（初期値 `u32::MAX` のため待たない） | `I5` |
| `frozen == true` でバケット 1 件、`NodeEditor` 表示でバケット 1 件 | どちらも `waveform_dirty == false` | `I6` |
| `[ui_layout]` に `waveform_refresh_rate` なし、`"fps15"`、`"fps10"`、`"fps60"`、`15` | `Fps30`、`Fps15`、`Fps10`、`Fps30`、`Fps30` | `I7` |

## 受けいれ条件

- `A1` (`adr0222_i1_a1_waveform_tick_skips_other_regions`、`adr0222_i2_a1_app_notify_redraws_all_regions`): 波形だけの更新のフレームで、波形以外の 4 領域の再構築が 0 回であり、`VoxidApp` の `notify` では 5 領域が再構築されることが自動テストで確かめられる。
- `A2` (`adr0222_i4_i5_a2_waveform_frame_gate_table`): `fps30`、`fps15`、`fps10` の各設定で、波形の領域を `notify` するティックの間隔と、保留の扱いが境界の表のとおりであることが自動テストで確かめられる。
- `A3` (`adr0222_i7_a3_refresh_rate_config_roundtrip`、`adr0222_a3_settings_refresh_rate_row`): `waveform_refresh_rate` の読み込み、既定値、不正値からの復帰、書き出しが確かめられ、設定画面の `Appearance` タブに `waveform-refresh-fps30`、`waveform-refresh-fps15`、`waveform-refresh-fps10` があり、押すと値が変わって保存されることが自動テストで確かめられる。
- `A4`: [計測記録](../benchmarks/2026-12-21-waveform-view-cpu.md)と同じ手順と条件で、既定の `fps30` のとき、`Waveform2D` と `Split` の CPU 使用率の 15 件の平均がそれぞれ `10.0%` 以下で、`NodeEditor` が `2.0%` 以下、`Waveform2D` で `Freeze` を有効にしたときが `1.0%` 以下であることを手で確かめる。
- `A5`: `A4` と同じ手順で、`fps15` のとき `Waveform2D` と `Split` の平均がそれぞれ `5.0%` 以下、`fps10` のとき `4.0%` 以下であることを手で確かめる。
- `A6`: `A4` と同じ手順の `fps30` の `Split` と `Waveform2D` で `sample <pid> 5` を採り、メインスレッドの標本のうち、`Split` では `render_sidebar_*` と `render_node_editor` がそれぞれ `0.2%` 以下、`Waveform2D` では `Window::draw` が `16.4%`（計測記録の `32.8%` の半分）以下であることを手で確かめる。

`A4` から `A6` の値の根拠は次のとおりである。
計測記録の `Waveform2D` では、波形の描画に直接かかる `paint_waveform_canvas`（`5.7%`）と `insert_primitive`（`4.9%`）の合計がメインスレッドの `10.6%` で、`Window::draw`（`32.8%`）の約 3 分の 1 だった。
推測として、領域を分けた後の 1 フレームは、波形の領域とルートに残す部分だけになり、`Window::draw` は半分以下に、CPU 使用率は `23.1%` の半分より下の `10.0%` 以下になる。
さらに、`Freeze` 中の `0.6%` から、描画以外の負荷は小さく、CPU 使用率はフレーム数にほぼ比例すると推測する。
そのため、`fps15` では `fps30` の上限の半分の `5.0%`、`fps10` では 3 分の 1 の `3.3%` に余裕を足した `4.0%` を上限にする。
`fps15` の `5.0%` は、[root ADR 0181](0181-gui-view-switch-cpu-optimization.md) `A6` と同じ値である。
指示者は、既定値を `fps30` のまま変えないと決めた（2026-12-21）。
そのため、本 ADR では [root ADR 0181](0181-gui-view-switch-cpu-optimization.md) `A6` の `5.0%` を既定の `fps30` では求めず、`fps15` を選んだときの `A5` で満たす。
`NodeEditor` と `Freeze` の上限は、計測記録の値（`1.4%`、`0.6%`）が悪くならないことを確かめるための余裕を含む値である。

`A1` は CI で自動に決まるため、採択のときに `docs/budgets.md` へ次の行を加える。
このリポジトリには `bin/budget-check` がまだ無いため、計測のコマンドは導入後につなぐ前提で書く。
`docs/budgets.md` に加えるときは、ADR の列のリンク先を既存の行と同じく `adr/0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md` にする。
`A4` から `A6` は実機の描画に依るため、予算の一覧には入れない。

| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |
| --- | --- | --- | --- | --- | --- |
| 波形だけの更新での他領域の再構築回数 | 再構築回数 (回/フレーム) | <= | 0 | `python3 -c 'import re, subprocess, sys; p = subprocess.run(["cargo", "test", "-p", "voxid-gui", "--lib", "adr0222_i1_a1_waveform_tick_skips_other_regions", "--", "--nocapture"], capture_output=True, text=True); m = re.search(r"^ADR0222_OTHER_REGION_RENDERS=(\d+)$", p.stdout, re.M); print(m.group(1)) if m else sys.exit(p.returncode or 1)'` | [ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md) A1 |

## テスト設計

自動テストは `crates/voxid-gui/src/app/tests.rs` に置き、`#[cfg(test)]` の数え上げを読むため crate の中で動かす。
画面を描くテストは、[root ADR 0181](0181-gui-view-switch-cpu-optimization.md) の `adr0181_i3_a3_inactive_views_skip_hidden_builders` と同じく、`cx.open_window` と `VisualTestContext::from_window` と `run_until_parked` を使う。

- `adr0222_i1_a1_waveform_tick_skips_other_regions`: `Split` とチャンネル 1 本、および `Waveform2D` とチャンネル 0 本でウィンドウを開き、数え上げを 0 に戻してから `apply_tick_outcome(UiTickOutcome { app_dirty: false, waveform_dirty: true }, cx)` を呼び、4 領域の `render_count_for_test` と `channel_row_build_count_for_test` と `node_editor_build_count_for_test` の合計が 0、`WaveformTracks` が 1 であることを確かめる（`I1`, `A1`）。合計を `ADR0222_OTHER_REGION_RENDERS=<N>` の形で標準出力に出す。
- `adr0222_i2_a1_app_notify_redraws_all_regions`: `ThreePane` の `Split` とチャンネル 1 本のウィンドウで `VoxidApp` に `cx.notify()` を送り、5 領域の数え上げがそれぞれ 1 であることを確かめる（`I2`, `A1`）。
- `adr0222_i3_tick_ui_matches_outcome`: 新しいバケットなし、バケット 1 件、`frozen == true` でバケット 1 件の状態を作り、それぞれの状態を同じ手順で 2 つの `VoxidApp` に作り、一方で `tick_ui()`、他方で `tick_ui_outcome()` を呼んで比べる（`I3`）。
- `adr0222_i4_i5_a2_waveform_frame_gate_table`: 境界の表の `WaveformFrameGate` の行を、`fps30`、`fps15`、`fps10` について表のとおりの列で確かめる。加えて、長さ 300 の乱数の `(waveform_updated, app_dirty)` の列（シード値を固定）で、`true` の間隔が `ticks_per_frame()` 以上であることと、保留が `ticks_per_frame()` ティックを超えて残らないことを確かめる（`I4`, `I5`, `A2`）。
- `adr0222_i6_frozen_or_hidden_waveform_not_dirty`: `frozen == true` と `NodeEditor` 表示でバケットを 1 件入れ、`waveform_dirty == false` を確かめる（`I6`）。
- `adr0222_i7_a3_refresh_rate_config_roundtrip`: 境界の表の 5 つの TOML を読み、値を確かめ、3 つの値を書き出して読み戻す（`I7`, `A3`）。
- `adr0222_a3_settings_refresh_rate_row`: 設定画面の `Appearance` タブを描き、3 つのボタンの `debug_selector` があること、`waveform-refresh-fps15` を押すと `waveform_refresh_rate == Fps15` になり `persist_ui_layout` で `config.toml` に書かれることを確かめる（`A3`）。
- 手動確認（`A4`、`A5`、`A6`）: 計測記録の「計測環境と再現条件」と同じビルド、バンドル、デーモン、波形の設定、入力信号で、`fps30`、`fps15`、`fps10` のそれぞれについて `Split`、`Waveform2D`、`Waveform2D` で `Freeze`、`NodeEditor` を表示し、`top -l 16 -s 1 -pid <pid> -stats pid,cpu` の最初の 1 件を除いた 15 件の平均と、`sample <pid> 5 -file <out>` の割合を採る。結果は `docs/benchmarks/` に新しい記録として書く。

## トレードオフ

領域をキャッシュするビューに分けると、`VoxidApp` の状態が変わったときに 5 つの領域へ `notify` を伝える観測が増える。
しかし、`VoxidApp` の `notify` は操作のたびに起き、33 ms ごとの波形の更新より少ないため、観測の費用は再構築を省く効果より小さい（推測）。

観測は描画中の `notify` を伝えない（調査した事項 2）。
そのため、`VoxidApp::render` の中で状態を変えて `cx.notify()` を呼ぶ処理があると、その変更はキャッシュした領域に次の `notify` まで反映されない。
実装では、`render` から呼ぶ `attach_window` と `sync_modal_focus_transition` の中で `cx.notify()` を直接呼ぶ経路が無いことを確かめ、あれば `cx.defer` で描画の後に回す。

ルートの `VoxidApp::render` は、GPUI 0.3 の仕組みにより、波形の更新のたびに走り続ける。
トップバーと各ツールバーもそのたびに作り直されるため、波形の更新の負荷は 0 にはならない。
この残りを減らすには、トップバーの高さを固定してキャッシュするビューにするなどの別の変更が要り、`A4` の結果を見て判断する。

更新間隔を `fps15` や `fps10` に下げると、波形とメータ、`CLIP` の表示が最大 66 ms または 99 ms 遅れる。
しかし、設定は利用者が選ぶもので、既定値は今と同じ 30 fps のため、既定の見え方は変わらない。

[root ADR 0181](0181-gui-view-switch-cpu-optimization.md) の `P3` は、当時提案中だった [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)（今は `accepted-pending`）のモジュール分割と整合させるとしていた。
本 ADR の `AppRegion` は描画関数を今の場所のまま呼ぶため、`views/` のモジュールの分け方を変えず、[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の分割と競合しない。

## 参考文献

- [計測記録 2026-12-21 波形ビュー表示時の GUI CPU 使用率](../benchmarks/2026-12-21-waveform-view-cpu.md)
- [root ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md): GUI の条件付き再描画と 30 fps スロットリング
- [root ADR 0035](0035-waveform-column-decimation-and-true-peak-threshold.md): 波形の列間引き描画と True Peak FIR しきい値ゲート（`I2` が有効）
- [root ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md): 波形非停止原則
- [root ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md): 高解像度波形サブバケット描画と水平時間ズームおよび垂直振幅ズームの分離
- [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)（`accepted-pending`）: GUI アーキテクチャ再構築と UI パーツカタログ
- [root ADR 0181](0181-gui-view-switch-cpu-optimization.md): GUI 表示切替時の CPU スパイク解消と描画ホットパス最適化
- GPUI 0.3.0 のソース: `gpui-0.3.0/src/view.rs`（`AnyView::cached`、`Entity::cached`、`request_layout_view`、`prepaint_view`、`paint_view`）、`gpui-0.3.0/src/window.rs`（`Window::draw`、`draw_roots`、`mark_view_dirty`、`WindowInvalidator::invalidate_view`、`Window::visibility`）、`gpui-0.3.0/src/app.rs`（`App::notify`）、`gpui-0.3.0/src/platform.rs`（`WindowVisibility`、`WindowOptions`）
- gpui_platform_macos 0.3.0 のソース: `src/window.rs`（`window_did_change_occlusion_state`）
- gpui_platform_apple 0.3.0 のソース: `src/display_link.rs`（`FrameDemand::wake`、`DisplayLinkFrames::wake`）
