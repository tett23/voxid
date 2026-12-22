# ADR 0181: GUI 表示切替時の CPU スパイク解消と描画ホットパス最適化

Status: superseded-pending {"changes":[{"part":"実装すること / P2 (NodeGraphCacheKey の項目)、型とデータ構造 (NodeGraphCacheKey)","by":["docs/adr/0235-unify-control-height-and-group-port-row.md"],"kind":"supplement"}],"depends":["docs/adr/0033-gui-conditional-redraw-and-30fps-throttle.md","docs/adr/0034-metering-silence-skip-and-waveform-quad-rendering.md","docs/adr/0035-waveform-column-decimation-and-true-peak-threshold.md","docs/adr/0141-obs-style-cpu-usage-display.md","docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0165-high-resolution-waveform-zoom-and-detail.md","docs/adr/0166-binary-ipc-and-live-diff-commit.md"]}

## 文脈

指示者から、GUI の表示を複数切り替えると CPU 使用率が約 10% 変動する現象が報告された。
[ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md)、[ADR 0034](0034-metering-silence-skip-and-waveform-quad-rendering.md)、[ADR 0035](0035-waveform-column-decimation-and-true-peak-threshold.md)（`I1` のみ [ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md) へ置換済み、`I2` は有効）、および [ADR 0036](0036-waveform-4px-two-quad-simplification.md) は主にアイドル再描画と波形およびメータリングの削減を扱ってきた。
しかし、常駐デーモン分離後の `AttachedClient` モード（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)）と高解像度波形（[ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md)）が導入された `main`（`d4002a7`）では、描画関数内部の同期 IPC、非表示ペインの先行構築、および毎フレームの再計算とクローンが重なっている。

そのため、本 ADR では実機プロファイリングとコード調査に基づく根本原因を特定し、優先度付きの高速化策と回帰検知のためのベンチマーク予算案を定める。
なお、提案中の [ADR 0176](0176-daemon-event-driven-ipc-wait.md)（デーモン IPC のイベント駆動待機）、[ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)（GUI アーキテクチャ再構築）、および [ADR 0179](0179-ui-control-hover-and-active-feedback.md)（ホバーとアクティブの視覚フィードバック）は `proposed` 状態のため `depends` には含めず、境界関係のみ本文で扱う。

## 調査した事項

`main`（`d4002a7`）のソースコードおよび稼働中のリリースビルド `voxid-gui` への読み取り専用計測で、以下の事実を確認した。

### 1. 稼働中プロセスの実測プロファイル

`ps -Ao pid,pcpu,pmem,rss,comm` および `sample 25878 3 -mayDie`（プロセス操作と停止なし、3 秒間、1 ms 間隔）で、稼働中プロセスの負荷内訳を採取した。

| 対象 | PID | CPU 使用率 | RSS | 備考 |
| --- | ---: | ---: | ---: | --- |
| `voxid-gui` | `25878` | `10.8%` | `117744` KB | `./target/release/voxid-gui`（Physical footprint `107.5M`、peak `109.0M`） |
| `voxid` | `6242` | `0.4%` | `29088` KB | 常駐デーモン |
| `Core Audio Driver (Voxid.driver)` | `71317` | `0.0%` | `11792` KB | 仮想ドライバ |

メインスレッド（全 `1,881` サンプル）のうち、`mach_msg2_trap` のアイドル待機は `669` サンプル（35.6%）にとどまり、`DisplayLinkTarget::display_link_fired` が `1,205` サンプル（`640 + 565`、64.1%）を占めた。
さらに `display_link_fired` 配下の `VoxidApp::render`（`1,026` サンプル）では、次の 2 経路が `991` サンプル（`VoxidApp::render` の 96.6%）を占めていた。

| 呼び出し元 | 合計サンプル | 内 `se_queue_status` | 比率（対 `render`） |
| --- | ---: | ---: | ---: |
| `VoxidApp::render_se_queues_card` | `714`（`375 + 339`） | `712`（`374 + 338`） | 69.4% |
| `VoxidApp::render_sidebar` → `render_channel_row` | `291`（`render_sidebar` 配下 `300` 内） | `279`（`149 + 130`） | 27.2% |

この結果は、描画フレームの大部分が `VoxidApp::render` 内の同期 Unix ドメインソケット IPC（`GuiEngineBridge::se_queue_status` → `send_attached_request` → `PersistentIpcClient::send` → `read_frame` → `__recvfrom`）でブロックされていることを示す。
なお、`render_se_queues_card` の 712 サンプルのうち 710 サンプル（`372 + 338`）と `render_channel_row` の 279 サンプルのうち 277 サンプル（`149 + 128`）は `__recvfrom` で待機していた。

### 2. トップバー CPU 表示の計測対象

[cpu_usage.rs](../../crates/voxid-gui/src/cpu_usage.rs#L143-L160) の `read_process_cpu_time_us` は Unix 上で `libc::getrusage(libc::RUSAGE_SELF, ...)` を呼び出し、現プロセスの累積 CPU 時間（マイクロ秒）を取得する。
続いて [cpu_usage.rs](../../crates/voxid-gui/src/cpu_usage.rs#L93-L111) の `compute_cpu_usage_pct` が差分を論理コア数で正規化し、`0.0..=100.0` にクランプしている（[ADR 0141](0141-obs-style-cpu-usage-display.md)）。
したがって、トップバーの `DEGRADED` 横に表示される `CPU: X.X%`（[app.rs](../../crates/voxid-gui/src/app.rs#L6145-L6149)）は **`voxid-gui` プロセス単体**の CPU 使用率であり、別プロセスの `voxid` デーモン（PID `6242`、`0.4%`）を含まない。

加えて、[app.rs](../../crates/voxid-gui/src/app.rs#L1926-L1937) の `tick_ui` は `cpu_sampler.sample(now_ms)` が値を返すたびに `format!("{p:.1}")` を割り当てる（初回取得時は 1 回、2 回目以降は 2 回）。
さらに、整形後の文字列が `0.1%` でも変化すると `dirty = true` を返すため、波形が非表示または無音のタブでも約 1 秒ごとに値が変動するとウィンドウ全体の `cx.notify()` が発火する。

### 3. `render()` 内の同期 IPC と非表示ペインの先行構築

コード調査により、表示切替時に負荷が急変する構造的要因を以下の 6 箇所で確認した。

- **描画中の同期 IPC（最重大）**: `VoxidApp::se_queue_statuses`（[app.rs](../../crates/voxid-gui/src/app.rs#L12892-L12897)）は `GuiEngineBridge::se_queue_status(None)`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L5091-L5122)）を呼び、`AttachedClient` モードでは毎回 `send_attached_request(&IpcRequest::SeQueueStatus { ... })`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3009-L3017)）を実行する。
  呼び出し元は計 4 箇所あり、`render` 経路内の 3 箇所（`render_se_queues_card` の [app.rs](../../crates/voxid-gui/src/app.rs#L13274)、`render_channel_row` の [app.rs](../../crates/voxid-gui/src/app.rs#L8623) で `SeQueue` 行ごと、および `render_inspector` の [app.rs](../../crates/voxid-gui/src/app.rs#L9149) で `SeQueue` 選択時）と、公開状態判定の `se_deck_empty_state`（[app.rs](../../crates/voxid-gui/src/app.rs#L12902)）の 1 箇所に分かれる。
  なお、`se_deck_empty_state` は `render` 経路内からは呼ばれない。
  また、[telemetry_shm.rs](../../crates/voxid/src/engine/telemetry_shm.rs#L49-L62) は波形バケット（`TelemetryBucketSlot`）のみを運び、SE キュー状態は共有メモリに含まれない。
- **非表示時の波形履歴クローン**: `render_center_pane`（[app.rs](../../crates/voxid-gui/src/app.rs#L10538-L10624)）は `match mode`（[app.rs](../../crates/voxid-gui/src/app.rs#L10987)）の**手前**で `tracks` を無条件に構築している。
  そのため、`CenterPaneMode::NodeEditor` 表示中であっても全表示チャンネルの `TrackWaveformHistory`（[app.rs](../../crates/voxid-gui/src/app.rs#L10571)、1 トラック最大 `5,000` バケット × 約 40 バイト ≈ `200 KB`、[ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md)）をクローンし、`render_waveform_track` 内で `Vec<WaveformBucket>`（[app.rs](../../crates/voxid-gui/src/app.rs#L11112)）へ再コピーしてから結果を破棄している。
- **非表示時のサイドバー構築と IPC**: `render_sidebar`（[app.rs](../../crates/voxid-gui/src/app.rs#L6983-L7077)）は `self.sidebar_tab == SidebarTab::Assets` で結果を破棄する（[app.rs](../../crates/voxid-gui/src/app.rs#L7199-L7203)）にもかかわらず、手前で `list` を無条件に構築し、`render_channel_row` 経由の同期 IPC も走らせている。
- **Node Editor の毎フレーム再構築と経路計算**: `render_node_editor`（[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L2865-L3248)）は毎フレーム `AudioGraphConfig` 全体をクローンし（L2867-L2871）、`BTreeMap` を 2 個構築し（L3050-L3078）、`edges`、`endpoint_rects`、`edge_obstacles`、`edge_exclusions` をキャンバス描画と左右クリック判定のためそれぞれ 3 複製する（L3082-L3085、L3240-L3247）。
  グリッド描画（L3103-L3133）は `CANVAS_GRID_STEP_PX = 32.0`（L42）で動作し、キャンバス寸法 `1280 × 720 px` の例では `zoom = 1.0`（`step = 32.0 px`）で `63` 本、`zoom = 0.5`（`step = 16.0 px`）で `125` 本の `paint_quad` を毎フレーム発行する。
  エッジ描画（L3166-L3217）は `edge_routed_segments`（L990-L1134）で `Vec` を複数割り当てたうえで `PathBuilder::stroke` と `window.paint_path` を毎エッジ実行する。
- **EQ 周波数応答の毎フレーム再計算**: `paint_eq_curve_canvas`（[app.rs](../../crates/voxid-gui/src/app.rs#L16727-L16853)）および `paint_foley_eq_curve`（[foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L1594-L1640)）は、EQ パラメータが変化していなくても毎フレーム `sample_eq_curve_columns`（[app.rs](../../crates/voxid-gui/src/app.rs#L525-L541)、`EQ_CURVE_STEP_PX = 4.0`、`MAX_EQ_CURVE_COLUMNS = 256`）を呼び、`eq_magnitude_db`（[compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L642-L675)）内で周波数列ごとに `configure_eq_band_stages` を再計算している。
- **波形サブバケットと既存スロットルの境界**: `tick_ui`（[app.rs](../../crates/voxid-gui/src/app.rs#L1899-L1944)）は `UI_TICK_INTERVAL_MS = 33`（L1101）で動作し、`tick_waveform`（L2553-L2615）は `!waveforms_visible` なら `false` を返す（[ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md)、および `I2` が有効なままの [ADR 0035](0035-waveform-column-decimation-and-true-peak-threshold.md)）。
  しかし `Waveform2D` や `Split` 表示中は毎ティック `paint_waveform_canvas`（[app.rs](../../crates/voxid-gui/src/app.rs#L16902-L17127)）が最大 `WAVEFORM_FRAME_QUAD_BUDGET = 4,608` 個（L16491）の `quad` を投入し、毎フレーム `decimate_waveform_buckets`（L16631-L16664）で `Vec<DecimatedWaveformColumn>` を割り当て直す。
  さらに `Split` モード（[app.rs](../../crates/voxid-gui/src/app.rs#L11014-L11067)）は `render_node_editor` と全波形トラックを同時描画するため、33 ms ごとの波形更新が Node Editor の全ノード再構築、`edge_routed_segments`、`PathBuilder::stroke` を巻き込む。

なお、`render_svg_icon`（[icons.rs](../../crates/voxid-gui/src/icons.rs#L93-L99)）は `include_bytes!` の静的スライスを `svg().data(...)` へ渡しており、`sample` 上でも 1 サンプルにとどまったため主要ボトルネックではない。

### 4. 未確認事項と推測の分離

以下は本調査では未確認である。

- 稼働中プロセス（PID `25878`）を操作していないため、`Waveform`、`Node Editor`、`EQ`、`Split`、`Assets`、`Settings` の各タブ切替直後の実測 CPU 差分は未確認である。
- 稼働中プロセスが `TelemetryShmReader` と `IpcRequest::PollTelemetry` フォールバック（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3195-L3229)）のどちらで波形を受信していたかは未確認である。
- `render_assets_sidebar_tab` および `render_settings_*_tab` の全分岐の個別フレーム時間は未確認である（ただし、これらに `se_queue_statuses` 呼び出しがないことは `rg` で確認済み）。

表示切替で CPU が約 10% 変動する現象については、**推測**として次の組み合わせが最も整合的である。
すなわち、`Waveform` や `Split` 表示中は 33 ms ごとの波形 `cx.notify()` が毎フレームの同期 IPC（`se_queue_status`）と非表示ペイン構築と `Split` 時の Node Editor 全再構築を連鎖させ、`NodeEditor` 単独表示や停止状態へ切り替えると `tick_waveform` が `false` を返して連鎖が止まるため、約 10% の落差が生じる。

## 実装すること

優先度順に 4 段階（P0 から P3）で高速化を実施し、最後にベンチマーク予算案を定める。

### P0: 描画経路からの同期 IPC 完全排除とキャッシュ化

`VoxidApp::render` 配下の 3 箇所（`render_se_queues_card`、`render_channel_row`、`render_inspector`）から `GuiEngineBridge::se_queue_status` の同期 IPC 呼び出しを除去する。
代わりに、`VoxidApp` が `cached_se_queue_statuses: Vec<SeQueueStatusEntry>` と更新時刻 `last_se_queue_poll_ms: Option<u64>` を保持し、描画経路は `cached_se_queue_statuses` のみを参照する。
キャッシュの更新は、起動時の初期取得、`tick_ui` 内の低頻度ポーリング（既定 `250 ms` 周期）、および SE エンキュー、クリア、構成変更（`add_se_queue_from_deck` を含む）の直後に行う。

`tick_ui` のポーリングでは、直前のスナップショットと値が変化した場合にのみ `dirty = true` を返す。
なお、`se_panel_collapsed == true` の間も `render_channel_row` の表示整合を保つため低頻度ポーリングは維持するが、描画 1 フレームあたりの同期 IPC 回数は厳密に `0` とする。
一方で、公開メソッド `se_queue_statuses` と `se_deck_empty_state` は既存テスト（[adr0056_wcag_se_layout.rs](../../crates/voxid-gui/tests/adr0056_wcag_se_layout.rs#L171-L174) および [adr0076_gui_se_queue_and_deck.rs](../../crates/voxid-gui/tests/adr0076_gui_se_queue_and_deck.rs#L185-L188)、[adr0076_gui_se_queue_and_deck.rs](../../crates/voxid-gui/tests/adr0076_gui_se_queue_and_deck.rs#L204-L207)）の契約を維持するため、`render` 経路外からの直接呼び出しでは最新状態を返す。

### P1: 非表示ペインとタブの構築スキップ

`render_center_pane` では `self.state.center_pane_mode.is_waveform_visible()` が `true` の分岐内でのみ `tracks` と `waveform_toolbar` を構築する。
これにより、`CenterPaneMode::NodeEditor` では `TrackWaveformHistory` クローンおよび `Vec<WaveformBucket>` 割り当てを一切行わない。
同様に、`render_sidebar` では `self.sidebar_tab == SidebarTab::Devices` の分岐内でのみ `render_sidebar_channel_section` を呼び、`SidebarTab::Assets` 表示中はチャンネル行を構築しない。

### P2: 計算キャッシュと描画アロケーション削減

EQ 周波数応答については、`EqCurveCacheKey { bands, bypass, sample_rate_bits, cols }` をキーに `[EqCurveSample; MAX_EQ_CURVE_COLUMNS]` をキャッシュする。
`paint_eq_curve_canvas` では `VoxidApp::eq_curve_cache`（`Rc<RefCell<EqCurveCache>>`）を、`paint_foley_eq_curve` では `WaveformEditorSession::eq_curve_cache`（`Rc<RefCell<EqCurveCache>>`）をそれぞれ `Rc::clone` で `'static` な `canvas` クロージャへ渡す。
パラメータ、サンプルレート、および列数が変化しないフレームでは `sample_eq_curve_columns` および `eq_magnitude_db` を再計算しない。

波形描画については、`TrackWaveformHistory::buckets`（`VecDeque<WaveformBucket>`、[ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L393-L396)）全体のクローンを廃止し、表示末尾スライスのみを `as_slices()` 経由で再利用バッファ `Vec<WaveformBucket>` へコピーする。
あわせて、`decimate_waveform_buckets_into(buckets, max_cols, &mut out)` を導入して再利用 `Vec<DecimatedWaveformColumn>` へ `clear()` 後に書き込み、毎フレームのヒープ確保を抑える（既存の `decimate_waveform_buckets` は薄いラッパーとして維持する）。

Node Editor については、`render_node_editor` の `endpoint_rects`、`edge_obstacles`、`edge_exclusions`、およびエッジ経路の 3 複製を `Rc<GraphRenderCache>` で共有する。
`NodeGraphCacheKey`（`graph_revision`、`zoom_bits`、`pan_x_bits`、`pan_y_bits`）が変化したときのみルーティング結果と矩形群を再計算し、選択状態のみが変化したときはキャッシュ済み経路の線色と線幅だけを切り替える。
また、グリッド線は定数 `CANVAS_GRID_MAX_LINES_PER_AXIS: usize = 40` を導入し、低ズーム時や高解像度キャンバス時に軸あたりの想定本数が `40` 本を超える間は `step` を `2.0` 倍して本数を各軸 `40` 本以下に抑える。

`tick_ui` の `cpu_sampler`（[app.rs](../../crates/voxid-gui/src/app.rs#L1926-L1937)）は `format!` によるヒープ割り当てを廃止する。
代わりに、`cpu_pct_tenths` ヘルパーで `is_finite()` を確認したうえで `Option<u32>`（`0.0..=100.0` にクランプして小数第 1 位へ丸めた整数値）を比較し、`0.1%` 変動時の `cx.notify()` は表示更新のため維持する。

### P3: Split モードの再描画スコープ分離（段階移行）

`Split` モードで波形だけが 33 ms ごとに更新されるとき、Node Editor 全体とエッジの `PathBuilder::stroke` が毎フレーム再実行されることを防ぐため、波形ペインを独立した GPUI サブ `Entity` へ分離する。
この分離は P0〜P2 実装後の実測で `Split` 負荷が目標を超過する場合に実施し、提案中の [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) のモジュール分割と整合させる。

### 定期計測ベンチマーク予算案

本 ADR の採択後、`docs/budgets.md` の 6 列形式に次の自動計測予算案を追加する。
なお、本リポジトリには `bin/budget-check` がまだ導入されていないため、導入後に将来連携する前提で計測コマンドを記載する。
実機描画を伴う CPU 使用率（`5.0%` 以下）は CI ヘッドレス環境で揺らぐため予算表からは除き、`A6` の手動実機確認へ一本化する。

| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |
| --- | --- | --- | --- | --- | --- |
| `render` 内同期 IPC 回数 | 呼び出し回数 (回/フレーム) | <= | 0 | `cargo test -p voxid-gui adr0181_i1_a1_render_uses_cached_se_queue_status`（将来 `bin/budget-check` 連携） | [ADR 0181](0181-gui-view-switch-cpu-optimization.md) A1 |
| `NodeEditor` 時波形構築回数 | 実行回数 (回/フレーム) | <= | 0 | `cargo test -p voxid-gui adr0181_i3_a3_inactive_views_skip_hidden_builders`（将来 `bin/budget-check` 連携） | [ADR 0181](0181-gui-view-switch-cpu-optimization.md) A3 |
| `Assets` 時チャンネル行構築回数 | 実行回数 (回/フレーム) | <= | 0 | `cargo test -p voxid-gui adr0181_i3_a3_inactive_views_skip_hidden_builders`（将来 `bin/budget-check` 連携） | [ADR 0181](0181-gui-view-switch-cpu-optimization.md) A3 |
| EQ 非変更 60 フレーム再計算回数 | 実行回数 (回) | <= | 1 | `cargo test -p voxid-gui adr0181_i4_a4_eq_curve_cache_hit_and_invalidation`（将来 `bin/budget-check` 連携） | [ADR 0181](0181-gui-view-switch-cpu-optimization.md) A4 |

## 実装しないこと

- オーディオエンジン（`voxid` クレート）の DSP 演算や BS.1770 メータリングのアルゴリズム変更。
- `TelemetryShmRing` バイナリ形式（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)）の破壊的変更による SE キュー状態の共有メモリ同居（将来の拡張候補とし、本 ADR では P0 の低頻度キャッシュで解決する）。
- `cpu_usage.rs` の計測対象変更（プロセス単体のまま維持し、必要なら別 ADR でデーモン合算表示を検討する）。
- `cpu_sampler` の `0.1%` 変動時 `cx.notify()` 自体の廃止（トップバー CPU 表示の鮮度を維持するため、本 ADR では `format!` 割り当ての排除のみを行う）。

### 提案中 ADR との境界

本 ADR は以下の `proposed` 状態 ADR が扱う変更を含めず、それぞれの設計と競合しない境界に留める。

- [ADR 0176](0176-daemon-event-driven-ipc-wait.md) はデーモン側 IPC ループのイベント駆動化を扱い、本 ADR は GUI 描画経路からの同期 IPC 排除を扱う。
- [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) は Reducer 一本化や `ui/tokens.rs` 分割を扱い、本 ADR の P3（波形ペインのサブ `Entity` 分離）はその分割方針と整合させる。
- [ADR 0179](0179-ui-control-hover-and-active-feedback.md) で追加される `.hover(...)` と `.active(...)` スタイルは静的なスタイルクロージャであり、本 ADR のキャッシュおよび再描画スコープ分離と競合しない。

## 型とデータ構造

`crates/voxid-gui/src/node_editor.rs` では既存の `BezierQuad`（L876）および `EdgeExclusionMap`（L878）を `pub(crate)` 化し、`crates/voxid-gui/src/app.rs` および `crates/voxid-gui/src/foley_editor.rs` と以下の定数および型を共有する。

```rust
pub const SE_QUEUE_POLL_INTERVAL_MS: u64 = 250;
pub const CANVAS_GRID_MAX_LINES_PER_AXIS: usize = 40;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EqCurveCacheKey {
    pub bands: Vec<EqBandConfig>,
    pub bypass: bool,
    pub sample_rate_bits: u32,
    pub cols: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct EqCurveCache {
    key: Option<EqCurveCacheKey>,
    samples: [EqCurveSample; MAX_EQ_CURVE_COLUMNS],
    count: usize,
}

impl EqCurveCache {
    pub(crate) fn new() -> Self;

    pub(crate) fn get_or_compute(
        &mut self,
        eq: &ParametricEqConfig,
        sample_rate_hz: f32,
        width_px: f32,
    ) -> &[EqCurveSample];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NodeGraphCacheKey {
    pub graph_revision: u64,
    pub zoom_bits: u32,
    pub pan_x_bits: u32,
    pub pan_y_bits: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct GraphRenderCache {
    pub endpoint_rects: BTreeMap<String, (f32, f32, f32)>,
    pub edge_obstacles: Vec<EdgeObstacleRect>,
    pub edge_exclusions: EdgeExclusionMap,
    pub routed_edges: BTreeMap<(String, String), Vec<BezierQuad>>,
}

pub(crate) fn cpu_pct_tenths(pct: Option<f32>) -> Option<u32> {
    pct.filter(|v| v.is_finite())
        .map(|v| (v.clamp(0.0, 100.0) * 10.0).round() as u32)
}

pub fn decimate_waveform_buckets_into(
    buckets: &[WaveformBucket],
    max_cols: usize,
    out: &mut Vec<DecimatedWaveformColumn>,
);
```

`VoxidApp` は以下のフィールドを追加保持する。

- `cached_se_queue_statuses: Vec<SeQueueStatusEntry>`（起動時の初期取得、`tick_ui` の `250 ms` 周期更新、および SE エンキュー、クリア、構成変更直後に更新する）
- `last_se_queue_poll_ms: Option<u64>`
- `eq_curve_cache: Rc<RefCell<EqCurveCache>>`（`paint_eq_curve_canvas` の `'static` canvas クロージャへ `Rc::clone` で渡す）
- `graph_revision: u64`（初期値 `0`。`apply_graph_mutation_with_undo`、`StateAction::SetGraph` などのグラフ変更、`Undo`/`Redo`、および構成置換で `1` 加算する）
- `graph_render_cache: RefCell<Option<(NodeGraphCacheKey, Rc<GraphRenderCache>)>>`（描画とヒットテストで `Rc` を共有する）
- `waveform_scratch_buckets: RefCell<Vec<WaveformBucket>>` および `waveform_scratch_cols: RefCell<Vec<DecimatedWaveformColumn>>`

`WaveformEditorSession`（[foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L51)）は、`VoxidApp` から独立した `pub(crate) eq_curve_cache: Rc<RefCell<EqCurveCache>>` を保持し、`paint_foley_eq_curve` の `'static` canvas クロージャへ `Rc::clone` で渡す。

## 不変条件

- `I1`: `VoxidApp::render` および配下の全描画関数は、`AttachedClient` モードにおいて `GuiEngineBridge::send_attached_request` を 1 回も呼び出さない（`render` 経路外の `se_queue_statuses` と `se_deck_empty_state` は既存契約を維持する）。
- `I2`: `tick_ui` の SE キュー状態ポーリングは `SE_QUEUE_POLL_INTERVAL_MS`（`250 ms`）未満の間隔では再実行されず、直前キャッシュと内容が一致するときは `dirty` を `true` にしない。
- `I3`: `CenterPaneMode::NodeEditor` の描画時は `render_waveform_track` および `TrackWaveformHistory` クローンを実行せず、`SidebarTab::Assets` の描画時は `render_channel_row` を実行しない。
- `I4`: `VoxidApp` および `WaveformEditorSession` の各 `EqCurveCache` は `bands`、`bypass`、`sample_rate_hz`、および列数が前回と一致するとき `sample_eq_curve_columns` を再計算せず、不一致時は計算結果が非キャッシュ版と完全一致する。
- `I5`: `GraphRenderCache` は `NodeGraphCacheKey` が一致するときルーティング計算と `endpoint_rects` 再構築をスキップし、キーが変化したとき即座に再計算し、選択状態のみが変化したときはキャッシュ済み経路の線色と線幅のみを切り替える。
- `I6`: `tick_ui` の `cpu_sampler` 更新判定は `format!` によるヒープ割り当てを行わず、`is_finite()` 確認後の `Option<u32>`（小数第 1 位へ丸めた整数値）の不一致時のみ `dirty = true` を返す。
- `I7`: `render_waveform_track` は `TrackWaveformHistory::buckets`（`VecDeque<WaveformBucket>`）全体をクローンせず、`as_slices()` 経由で再利用バッファへ表示末尾スライスのみをコピーし、`decimate_waveform_buckets_into` で再利用出力バッファへ集約して既存 `decimate_waveform_buckets` と完全一致する結果を返す。
- `I8`: Node Editor のグリッド線ステップ計算は任意の正のキャンバス寸法と正の `zoom` に対して、各軸のグリッド線本数を `CANVAS_GRID_MAX_LINES_PER_AXIS`（`40` 本）以下に制限する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `AttachedClient` で `render_se_queues_card`、`render_channel_row`（SE 行 3 件）、`render_inspector` を 1 フレーム描画 | `send_attached_request` 呼び出し回数が `0` 回 | `I1` |
| SE キュー未変更で `tick_ui` を `t = 0`、`t = 100 ms`、`t = 249 ms`、`t = 250 ms` で呼ぶ | ポーリングは `t = 0` と `t = 250 ms` の 2 回のみで、`dirty` は変化時のみ `true` | `I2` |
| `center_pane_mode == NodeEditor` かつ `sidebar_tab == Assets` で描画 | `render_waveform_track` と `render_channel_row` の実行が `0` 回 | `I3` |
| 同一 `ParametricEqConfig` と幅 `640.0 px` で `EqCurveCache::get_or_compute` を連続 2 回呼ぶ（および 1 バンド変更後に 1 回呼ぶ） | 2 回目は再計算 `0` 回、変更後は再計算 `1` 回で非キャッシュ版と完全一致 | `I4` |
| 空グラフ、1 ノード、複数ノード＋1 エッジを同一キーで 2 回参照し、選択変更のみ、続いて `zoom` を変更して参照 | 同一キー時と選択変更のみはキャッシュ再利用、空グラフもパニックせず、`zoom` 変更後は再計算 | `I5` |
| `cpu_pct_tenths` 比較へ `(None, NaN)`、`(Some(1.2), INFINITY)`、`(Some(1.21), Some(1.24))`、`(Some(1.24), Some(1.26))` を渡す | 順に `dirty == false`、`true`、`false`、`true` で、いずれも `format!` 不使用 | `I6` |
| 折り返し状態の `VecDeque<WaveformBucket>`（`5,000` 件）から末尾 `400` 件を抽出し、`decimate_waveform_buckets_into` を連続 2 回呼ぶ | 2 回目で出力バッファの容量再確保が起きず、結果が `decimate_waveform_buckets` と完全一致 | `I7` |
| 幅 `2560 px`、`高さ 1440 px`、`zoom = 0.25` でグリッド線ステップを計算 | 縦線本数と横線本数がそれぞれ `40` 本以下 | `I8` |

## 受けいれ条件

- `A1` (`adr0181_a1_zero_sync_ipc_during_render`): 描画経路に `se_queue_status` の同期 IPC 呼び出しが存在せず、`render` 中の IPC 呼び出しが `0` 回であり、既存の公開状態判定テスト契約が維持されることが検証される。
- `A2` (`adr0181_a2_se_queue_poll_throttled_and_change_gated`): `tick_ui` の SE キュー状態ポーリングが `250 ms` 周期にスロットルされ、値不変時は `dirty == false` であることが検証される。
- `A3` (`adr0181_a3_inactive_pane_and_tab_skip_build`): `NodeEditor` 表示時に波形トラック構築、`Assets` タブ表示時にチャンネル行構築がスキップされることが検証される。
- `A4` (`adr0181_a4_eq_curve_cache_and_graph_cache_hit`): `VoxidApp` と `WaveformEditorSession` の独立した EQ 曲線キャッシュおよび Node Editor グラフ描画キャッシュが同一入力でヒットし、入力変更時に正しく無効化されることが検証される。
- `A5` (`adr0181_a5_cpu_dirty_check_no_format_alloc`): CPU 使用率の差分判定が `is_finite()` 確認後の `Option<u32>` 比較で行われ、`NaN`、`INFINITY`、同一表示値、および変動値で正しく `dirty` を返すことが検証される。
- `A6`: 手動実機確認で、リリースビルド `voxid-gui` を `AttachedClient` モードで稼働させた際に、`Waveform`、`NodeEditor`、`Split`、`EQ`、`Assets` を切り替えても定常 CPU が `5.0%` 以下に収まり、切替時のスパイク変動が抑えられることが `ps` と `sample` で確認される。
- `A7` (`adr0181_a7_waveform_scratch_buffer_reuse`): 波形表示末尾スライス抽出と `decimate_waveform_buckets_into` が再利用バッファを用いて既存関数と一致する結果を返すことが検証される。
- `A8` (`adr0181_a8_grid_line_cap_per_axis`): Node Editor のグリッド線本数が低ズーム時および大画面時も各軸 `40` 本以下に制限されることが検証される。

## テスト設計

- `adr0181_i1_a1_render_uses_cached_se_queue_status`: 描画関数が `GuiEngineBridge::se_queue_status` を直接呼ばず `cached_se_queue_statuses` の値を描画に反映すること、および既存テスト（`adr0056_wcag_se_layout`、`adr0076_gui_se_queue_and_deck`）が通過することを検証する（`I1`, `A1`）。
- `adr0181_i2_a2_se_queue_poll_interval_and_dirty_flag`: `t = 0`、`100 ms`、`249 ms`、`250 ms` でのポーリング回数と、同一結果および変化結果での `dirty` 返り値を検証する（`I2`, `A2`）。
- `adr0181_i3_a3_inactive_views_skip_hidden_builders`: `center_pane_mode` が `NodeEditor` のときに波形履歴クローンおよび波形トラック構築を通らないこと、および `sidebar_tab` が `Assets` のときにチャンネル行構築を通らないことを検証する（`I3`, `A3`）。
- `adr0181_i4_a4_eq_curve_cache_hit_and_invalidation`: `VoxidApp` と `WaveformEditorSession` の双方で、空バンド、1 バンド、複数バンド、バイパス切替、サンプルレート変更、列数変更の境界におけるキャッシュヒットと再計算一致を検証する（`I4`, `A4`）。
- `adr0181_i5_a4_graph_render_cache_hit_and_invalidation`: 空グラフ、単一ノード、複数ノード＋障害物回避エッジで同一キーと選択状態のみの変更では再利用し、`zoom`、`pan`、`graph_revision` 変更時は無効化されることを検証する（`I5`, `A4`）。
- `adr0181_i6_a5_cpu_tenths_change_detection`: `(None, NaN)`、`(Some(1.2), INFINITY)`、`1.21` → `1.24`、`1.24` → `1.26` に対し、`cpu_pct_tenths` の `Option<u32>` 比較で `dirty` が正しく判定されることを検証する（`I6`, `A5`）。
- `adr0181_i7_a7_waveform_slice_and_decimate_into_reuse`: 折り返し状態の `VecDeque<WaveformBucket>` に対する末尾スライス抽出と、`decimate_waveform_buckets_into` の結果一致および連続呼び出し時の容量再利用を検証する（`I7`, `A7`）。
- `adr0181_i8_a8_grid_step_caps_lines_per_axis`: `zoom = 1.0`、`0.5`、`0.25` および大画面寸法で各軸のグリッド線本数が `40` 本以下であることを検証する（`I8`, `A8`）。
- 手動検証（`A6`）: `cargo build --release -p voxid-gui` を実行し、`voxid` デーモン接続下で `Waveform`、`NodeEditor`、`Split`、`EQ`、`Assets` をそれぞれ 10 秒ずつ表示して `ps -Ao pid,pcpu,rss,comm` と `sample <pid> 3` を記録し、`docs/benchmarks/` へ保存する。

## トレードオフ

SE キュー状態の描画時同期 IPC を `250 ms` 周期キャッシュへ置き換えることで、他クライアントや Stream Deck からの変更が GUI 表示に反映されるまで最大 `250 ms` の遅延が生じる。
しかし、GUI 自身の SE 操作（エンキュー、クリア、構成変更）直後には即時更新を行うため操作体感は損なわれず、毎フレーム `render()` が `__recvfrom` でブロックされる現状の `96.6%` 占有を排除できる効果が遥かに大きい。

また、EQ 曲線キャッシュ、Node Editor 経路キャッシュ、および波形再利用バッファは少量のメモリ（`EqCurveCache` は 1 インスタンス約 `2 KB`、`GraphRenderCache` はノードとエッジ数に比例、波形スクラッチバッファは表示末尾幅に比例）を消費するが、毎フレームの係数再計算、`Vec` 再割り当て、および 3 重クローンを解消できる利点が上回る。
`Split` モードのサブ `Entity` 分離は構造変更が大きく [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) と交差するため、まず P0〜P2 で効果を実測してから判断する。

## 参考文献

- [ADR 0033](0033-gui-conditional-redraw-and-30fps-throttle.md): GUI の条件付き再描画と 30 fps スロットリング
- [ADR 0034](0034-metering-silence-skip-and-waveform-quad-rendering.md): メータリング無音スキップと FIR 最適化、および波形の GPU quad 描画
- [ADR 0035](0035-waveform-column-decimation-and-true-peak-threshold.md): 波形の列間引き描画と True Peak FIR しきい値ゲート（`I1` は [ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md) へ置換済み、`I2` は有効）
- [ADR 0036](0036-waveform-4px-two-quad-simplification.md): 波形の 4 px 列集約と 2 quad 描画への簡素化
- [ADR 0141](0141-obs-style-cpu-usage-display.md): OBS 風のプロセス CPU 使用率表示
- [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md): 常駐デーモンのライフサイクルとヘッドレス永続化
- [ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md): 高解像度波形サブバケット描画と水平時間ズームおよび垂直振幅ズームの分離
- [ADR 0166](0166-binary-ipc-and-live-diff-commit.md): バイナリ IPC とライブ差分コミット
- [ADR 0176](0176-daemon-event-driven-ipc-wait.md)（`proposed`）: デーモン IPC のイベント駆動待機
- [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md)（`proposed`）: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入
- [ADR 0179](0179-ui-control-hover-and-active-feedback.md)（`proposed`）: UI コントロールのホバーとアクティブの視覚フィードバック統一
