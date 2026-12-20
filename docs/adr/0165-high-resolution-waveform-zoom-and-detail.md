# ADR 0165: 高解像度波形サブバケット描画と水平時間ズームおよび垂直振幅ズームの分離

Status: superseded [{"part":"実装すること / 受けいれ条件 (T: / V: 接頭辞)","by":["docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md"]},{"part":"実装すること / 4.・I5・境界表のスクロール行・adr0165_i5_a3_* の無修飾キャンバスズーム検証","by":["docs/adr/0214-restore-waveform-vertical-scroll-and-modifier-zoom.md"],"kind":"replace"}]

## 文脈

現行の 2D 波形ビューについて、利用者から「波形が荒い。もっと細かく見たい」という課題が報告されている。
表示が粗く見える原因は、音声スレッド側の集約粒度、GUI 側の列間引きと描画要素数、およびズーム軸の意味付けの 3 層に重なって存在する。

第 1 に、メータリングは 10 ms（480 フレーム）単位で 1 組のピーク値と RMS 値しか発行せず、最短の時間幅 `Timebase::Ms500` でも画面全体に 50 本の棒しか並ばない。
第 2 に、[ADR 0036](0036-waveform-4px-two-quad-simplification.md) が CPU 負荷削減のため列幅を `4.0` px へ広げ、列あたり L/R 各 1 個のフラット矩形 `quad` のみへ簡素化した結果、RMS コアやピーク輪郭の階層表現が失われた。
第 3 に、[ADR 0153](0153-waveform-vertical-amplitude-zoom.md) が [ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) の水平時間ズームを垂直振幅ゲインへ置き換えたため、利用者は `500 ms` 未満の時間幅へ拡大して細部を確認する手段を持たない。

本 ADR は、BS.1770-4 ラウドネス計測の 10 ms 周期およびゼロアロケーション制約を維持したまま、2 ms サブバケット、短時間 `Timebase`、フレーム予算付きの適応的細列描画（`1.0` px から `2.0` px）、ピークエンベロープと RMS コアの階層描画、および水平時間ズームと垂直振幅ズームの明示的な分離を定める。

## 調査した事項

`.worktrees/poc`（コミット `d57d80b`）の関連ソースおよび既存 ADR を調査し、以下の事実を確認した。

- **10 ms 集約粒度と履歴上限**: [crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs#L11-L17) は `METER_SAMPLE_RATE_HZ = 48_000`、`BUCKET_FRAMES = 480`（10 ms）、`MOMENTARY_BUCKETS = 40`（400 ms）、`SHORT_TERM_BUCKETS = 300`（3 s）を定義している。
  [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L107) の `BasicWaveformTap::process_channel` も `window_frames = ((sample_rate_hz / 100).max(1)) as usize`（10 ms）で集約している。
  [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L18) は `MAX_HISTORY_BUCKETS = 1000`（10 s）を定め、同ファイル [265 行目から 282 行目](../../crates/voxid/src/ui_state/mod.rs#L265-L282) の `Timebase` は `Ms500`（50 バケット）、`Sec2`（200 バケット）、`Sec10`（1000 バケット）のみを持つ。
  幅 750 px のキャンバスでは `Ms500` で 1 バケットあたり 15 px、`Sec2` で 3.75 px の幅になる。
- **リングバッファ容量と構造体サイズ**: `WaveformRing::new(4096)` が [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L219)、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1345)、および [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L594) で使用されている。
  [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L360-L370) の `WaveformBucket` のフィールド合計は 37 バイト（`u32` が 1 個、`u64` が 1 個、`f32` が 6 個、`bool` が 1 個）であり、8 バイト境界の最適レイアウトでは 40 バイトである。
- **4.0 px 列間引きと 2 quad 簡素化**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L14628) は `WAVEFORM_COLUMN_STEP_PX = 4.0` を定義し、同ファイル [14962 行目](../../crates/voxid-gui/src/app.rs#L14962) で `waveform_max_columns(w, WAVEFORM_COLUMN_STEP_PX)` を呼んでいる。
  幅 750 px での最大列数は 188 列に制限される。
  同ファイル [14972 行目から 15003 行目](../../crates/voxid-gui/src/app.rs#L14972-L15003) の列ループは L チャンネル 1 個と R チャンネル 1 個の計 2 個のフラット矩形 `quad`（`peak_l` と `peak_r` のみ）しか描かない。
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L14632-L14639) の `DecimatedWaveformColumn` は `rms_l_linear` と `rms_r_linear` を計算し続けているが、描画側で参照されていない。
- **ズーム軸の変遷と現状**: [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L516-L520) は `WAVEFORM_ZOOM_MIN = 0.25`、`WAVEFORM_ZOOM_MAX = 4.0`、`WAVEFORM_ZOOM_DEFAULT = 1.0` を定義している。
  [ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) は `waveform_zoom` を水平時間ズームとして導入し、[ADR 0149](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md) は波形キャンバス上の通常スクロールへ割り当て、[ADR 0151](0151-unify-zoom-controls-between-waveform-and-node-editor.md) は `render_zoom_controls` で UI を共通化した。
  その後、[ADR 0153](0153-waveform-vertical-amplitude-zoom.md) が `waveform_zoom` を垂直振幅ゲイン（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L14879-L14889) の `waveform_amplitude_ratio`）へ変更し、`effective_waveform_bucket_count` を削除した。
  現在の `render_waveform_track`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L10465)）と `paint_waveform_canvas`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L14968)）はどちらも `timebase.visible_bucket_count()` のみで表示バケット数を決める。
- **既存テストの前提**: `Timebase::visible_bucket_count()` が 50、200、1000 を返す前提が [crates/voxid/tests/adr0004_ui_state.rs](../../crates/voxid/tests/adr0004_ui_state.rs#L295-L297)、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L16153-L16155)、および [crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs#L602) にある。
  また、`waveform_max_columns(750.0, WAVEFORM_COLUMN_STEP_PX) == 188` の前提が [crates/voxid-gui/tests/adr0035_waveform_decimation.rs](../../crates/voxid-gui/tests/adr0035_waveform_decimation.rs#L61) にある。
  `LevelMeter` の 480 フレーム単位のテストが [crates/voxid/tests/adr0006_metering.rs](../../crates/voxid/tests/adr0006_metering.rs)、[crates/voxid/tests/adr0034_metering_fastpath.rs](../../crates/voxid/tests/adr0034_metering_fastpath.rs)、および [crates/voxid/tests/adr0035_true_peak_threshold.rs](../../crates/voxid/tests/adr0035_true_peak_threshold.rs) にある。
- **[ADR 0036](0036-waveform-4px-two-quad-simplification.md) の実測基準**: 同 ADR の本文では、リリースビルドの定常負荷が `2.6% CPU`、メモリ `62M` と記録されている。

## 実装すること

### 1. 2 ms サブバケット発行と短時間 `Timebase` の追加

BS.1770-4 ラウドネス計測の 10 ms 周期（`BUCKET_FRAMES = 480`、`MOMENTARY_BUCKETS = 40`、`SHORT_TERM_BUCKETS = 300`）および True Peak FIR ゲート（[ADR 0035](0035-waveform-column-decimation-and-true-peak-threshold.md) I3）を変更せず、波形表示専用のサブバケット粒度 `SUB_BUCKET_FRAMES: usize = 96`（48 kHz で 2 ms、10 ms あたり 5 件）を導入する。
`ChannelMeterState` には固定サイズのサブバケット蓄積フィールド（ピーク値、二乗和、クリップ状態、フレーム数カウンタ）だけを追加し、音声スレッドのヒープ割り当て 0 回（0 alloc）を維持する。
K-weighting Biquad や 4×12 True Peak FIR の実行回数は増やさず、追加コストはサブバケット境界での軽量な `WaveformBucket` 構築のみに限定する。

`LevelMeter` には既存の `process_frames` と並行して `process_frames_with_sub_buckets` を追加し、96 フレーム境界でサブバケット用の `WaveformBucket`、480 フレーム境界で従来の `LevelFrame` を発行する。
`Bs1770MeteringTap` は `process_frames_with_sub_buckets` を使い、直近の 10 ms `LevelFrame` から得た `true_peak_dbtp` と `lufs_momentary` をサブバケットへ引き継ぐ（初回 `LevelFrame` 到着前は `METER_FLOOR_DB` を設定する）。
`BasicWaveformTap` も `window_frames = ((sample_rate_hz / 500).max(1)) as usize`（2 ms）へ細分化する。

履歴上限 `MAX_HISTORY_BUCKETS` を `1000` から `5_000`（2 ms × 5,000 = 10 s）へ拡張する。
1 トラックあたり 40 バイト × 5,000 件 = 約 200 KB（10 トラックで約 2 MB）に収まる。
SPSC リングバッファ容量は定数 `WAVEFORM_RING_CAPACITY: usize = 8_192` とし、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L219)、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1345)、および [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L594) で共通利用する。
10 チャネル同時稼働時（5,000 件/s、33 ms ティックあたり約 165 件）でも、リングは 1.6 秒以上のバーストをドロップせず保持できる。

`Timebase` に `Ms100`（100 ms）と `Ms250`（250 ms）を追加し、2 ms サブバケット単位の `visible_bucket_count()` を次のとおり定める。

| `Timebase` | 時間幅 | `visible_bucket_count()` | TOML 表現 |
| --- | --- | --- | --- |
| `Ms100` | 100 ms | 50 | `"ms100"` |
| `Ms250` | 250 ms | 125 | `"ms250"` |
| `Ms500` | 500 ms | 250 | `"ms500"` |
| `Sec2`（既定値） | 2 s | 1,000 | `"sec2"` |
| `Sec10` | 10 s | 5,000 | `"sec10"` |

### 2. フレーム予算付きの適応的細列描画

[ADR 0036](0036-waveform-4px-two-quad-simplification.md) の固定 `4.0` px 列幅を廃止し、キャンバス幅 `w`、表示スケール `display_scale`、表示トラック数 `visible_tracks`、および水平時間ズーム倍率 `time_zoom` から描画計画 `(step_px, max_cols, quads_per_col)` を算出する純粋関数 `plan_waveform_render_budget` を導入する。
基準定数は、詳細列幅 `WAVEFORM_COLUMN_STEP_DETAIL_PX = 1.0`、標準列幅 `WAVEFORM_COLUMN_STEP_DEFAULT_PX = 2.0`、フォールバック列幅 `WAVEFORM_COLUMN_STEP_COARSE_PX = 4.0`、トラックあたり列数上限 `WAVEFORM_MAX_COLUMNS_PER_TRACK = 768`、および全トラック合計のフレーム波形列 `quad` 予算 `WAVEFORM_FRAME_QUAD_BUDGET = 4_608`（`768 × 6`）とする。

描画計画は次の優先順で決定する。
まず、`display_scale >= 2.0`（HiDPI / Retina 相当）または `time_zoom >= 2.0` のときは希望列幅を `1.0` px、それ以外は `2.0` px とする。
次に、可視バケット数 `visible_buckets` とキャンバス幅 `w` から `px_per_bucket = w / visible_buckets.max(1) as f32` を計算し、`px_per_bucket > 2.0` であれば詳細モードとして希望 `quads_per_col = 6`、そうでなければ標準モードとして希望 `quads_per_col = 4` とする。
最後に、トラック数と列数の積 `visible_tracks * max_cols * quads_per_col` が `WAVEFORM_FRAME_QUAD_BUDGET`（4,608）を超える場合は、予算内に収まるまで以下の段階で劣化させる。

1. `quads_per_col` を `6` から `4` へ下げる（キャップと接続輪郭を省略し、ピーク帯と RMS コアを維持）。
2. `step_px` を `1.0` から `2.0` へ広げ、`max_cols` を再計算する。
3. `quads_per_col` を `4` から `2` へ下げる（RMS コアを省略し、L/R ピーク帯のみ描画）。
4. `step_px` を `2.0` から `4.0` へ広げ、`max_cols` を再計算する。
5. なおも超過する場合は、`max_cols = (WAVEFORM_FRAME_QUAD_BUDGET / (visible_tracks * 2)).max(1)` でクランプする（1 トラックから 2,304 トラックまで厳密に予算以下を保証）。

たとえば、幅 750 px で 1 トラック表示時は `step_px = 2.0`、`max_cols = 375`、`quads_per_col = 4`（1,500 quad）となり、[ADR 0036](0036-waveform-4px-two-quad-simplification.md) の 188 列に対して 2 倍の水平密度で表示される。
幅 750 px で 4 トラック同時表示時は段階 3 へ切り替わり、`step_px = 2.0`、`max_cols = 375`、`quads_per_col = 2`（計 3,000 quad）となり、8 トラック同時表示時は段階 4 の `step_px = 4.0`、`max_cols = 188`、`quads_per_col = 2`（計 3,008 quad）へ下がることで多トラック時の GPUI `BoundsTree::insert` 負荷が自動的に抑えられる。

なお、既存の `WAVEFORM_COLUMN_STEP_PX` 定数は標準値 `2.0` へ更新する。

### 3. ピークエンベロープ帯、RMS コア帯、および拡大時の輪郭描画

[ADR 0034](0034-metering-silence-skip-and-waveform-quad-rendering.md) I3 に従い、`paint_waveform_canvas` は `PathBuilder` および `window.paint_path` を使用せず、`window.paint_quad` のみで描画する。
[ADR 0036](0036-waveform-4px-two-quad-simplification.md) で削除された RMS 色定数 `WAVE_RMS_L`（`0x0284c7`）および `WAVE_RMS_R`（`0x059669`）を復活させる。

列あたりの描画層は `quads_per_col` に応じて次の構成にする。

- **ピークエンベロープ帯（全モード）**: `WAVE_PEAK_L` / `WAVE_PEAK_R` を半透明（アルファ `0x70`）で描画し、最大振幅の包絡線を示す。
- **RMS コア帯（`quads_per_col >= 4`）**: `WAVE_RMS_L` / `WAVE_RMS_R` を高不透明度（アルファ `0xe0`）でピーク帯の内側に重ねて描画する。
  RMS 高さは `rms_h.min(peak_h)` でクランプし、ピーク帯をはみ出さない。
- **拡大時ピークキャップと補間輪郭（`quads_per_col == 6`、`px_per_bucket > 2.0`）**: 隣接列のピーク高差が大きい区間や 1 バケットが複数ピクセルに広がる拡大表示時に、各列先端へ 1 px 高のピークキャップ（アルファ `0xf0`）を描く。
  また、`px_per_bucket > 2.0` の場合、隣接バケット間のピーク値を線形補間して幅 `1.0` px のサブ列（列数上限 `WAVEFORM_MAX_COLUMNS_PER_TRACK` かつ予算内）として出力し、太い階段状の棒グラフ感を低減する。

### 4. 水平時間ズームと垂直振幅ズームの分離

後方互換性を保つため、既存の `UiLayoutConfig::waveform_zoom`（`0.25..=4.0`、既定値 `1.0`）は [ADR 0153](0153-waveform-vertical-amplitude-zoom.md) の意味どおり**垂直振幅ズーム**として維持する。
これに加えて、`UiLayoutConfig` と `VoxidApp` に**水平時間ズーム** `waveform_time_zoom: f32` を追加する。

`waveform_time_zoom` の有効範囲は `WAVEFORM_TIME_ZOOM_MIN = 0.25`、`WAVEFORM_TIME_ZOOM_MAX = 8.0`、既定値は `WAVEFORM_TIME_ZOOM_DEFAULT = 1.0` とする。
デシリアライズ時は `deserialize_waveform_time_zoom_or_default` により欠損値や不正値に対して `1.0` へフォールバックし、`UiLayoutConfig::clamped()` で `[0.25, 8.0]` の有限値へ正規化する。

表示するサブバケット数の算出関数 `effective_waveform_bucket_count(timebase: Timebase, time_zoom: f32) -> usize` を復活させ、`render_waveform_track` の末尾切り出し数と `paint_waveform_canvas` の `total` の双方で使用する。
`time_zoom == 1.0` のときは `timebase.visible_bucket_count()` と一致し、`time_zoom == 8.0` のときは `Timebase::Ms100`（50 件）で 6 件（12 ms ウィンドウ）まで拡大できる。

波形キャンバス上のスクロール操作（[ADR 0149](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md) を拡張）は次のように割り当てる。

- 波形キャンバス上で `Shift` なしスクロール（または `Cmd` / `Ctrl` + スクロール）: `waveform_time_zoom`（水平時間ズーム）を `1.1` 倍または `1.0 / 1.1` 倍で更新する。
- 波形キャンバス上で `Shift` + スクロール: `waveform_zoom`（垂直振幅ズーム）を `1.1` 倍または `1.0 / 1.1` 倍で更新する。
- 波形キャンバス外の通常スクロール: 親の `waveform-scroll` または `waveform-scroll-split` を縦スクロールさせる（`cx.stop_propagation()` を呼ばない）。
- 波形キャンバス上のスクロールは上限や下限で変化しない場合も含め、常に `cx.stop_propagation()` を呼ぶ。

`waveform_toolbar` には、`Timebase` ボタン群（`tb-100ms`、`tb-250ms`、`tb-500ms`、`tb-2s`、`tb-10s`）に加えて、[ADR 0151](0151-unify-zoom-controls-between-waveform-and-node-editor.md) の `render_zoom_controls` を 2 組配置する。
1 組目は水平時間ズーム用（接頭辞 `"T:"`、ID `waveform-time-zoom-out`、`waveform-time-zoom-label`、`waveform-time-zoom-in`、`waveform-time-zoom-reset`）とし、現在表示中の実効時間幅を等幅フォントで示す `waveform-time-window-readout`（1,000 ms 未満は `format!("{ms:.0} ms")`、1,000 ms 以上は `format!("{:.1} s", ms / 1000.0)`）を併記する。
2 組目は垂直振幅ズーム用（接頭辞 `"V:"`、既存 ID `waveform-zoom-out`、`waveform-zoom-label`、`waveform-zoom-in`、`waveform-zoom-reset`）とする。
ボタンのステップ刻みは、時間ズームを `0.25` 倍（`time_zoom < 2.0`）または `0.5` 倍（`time_zoom >= 2.0`）とし、振幅ズームは既存の `0.25` 刻みを維持する。

### 5. 既存 ADR との関係

本 ADR と関連 ADR の関係は次のとおりとする。

- [ADR 0034](0034-metering-silence-skip-and-waveform-quad-rendering.md)（`accepted-pending`）: `I1`、`I2`（無音高速パスと二重リング FIR）および `I3`（`paint_quad` のみ、`PathBuilder` 不使用）を維持する。
- [ADR 0035](0035-waveform-column-decimation-and-true-peak-threshold.md)（`accepted-pending`）: `I2`（非波形タブ時の通知スキップ）と `I3`（True Peak FIR しきい値ゲート）を維持し、`I1`（`step_px` ∈ `2.5..=3.0`）を本 ADR の適応列幅とフレーム予算ガードで置き換える。
- [ADR 0036](0036-waveform-4px-two-quad-simplification.md)（`accepted-pending`）: 固定 `4.0` px 列幅、2 quad 簡素化、および `WAVE_RMS_L` / `WAVE_RMS_R` 削除（`I1`、`I2`）を本 ADR で置き換える。
  採択時は [ADR 0036](0036-waveform-4px-two-quad-simplification.md) のステータスを `superseded` とし、`part` に `I1, I2`（全体置換、ただし低 CPU 方針は `WAVEFORM_FRAME_QUAD_BUDGET` に継承）を記録する。
- [ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md)（`accepted`）: 永続化方針、`I1`（クランプ）、`I4`（`"100%"` 固定リセットボタン）、およびノードエディタ側をそのまま維持する。
- [ADR 0149](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md)（`accepted`）: 波形キャンバス上スクロールでズームしキャンバス外で縦スクロールする原則を維持した上で、本 ADR は `Shift` キーで垂直振幅ズームと水平時間ズームを分ける。
  採択時は [ADR 0149](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md) のステータスに本 ADR による補足（`"kind":"supplement"`）を記録する。
- [ADR 0151](0151-unify-zoom-controls-between-waveform-and-node-editor.md)（`accepted`）: `render_zoom_controls` の構成、アイコン、`.cursor_pointer()`、`cx.stop_propagation()`、および `Menlo` 固定幅ラベル（`I1` から `I4`）をそのまま維持する。
- [ADR 0153](0153-waveform-vertical-amplitude-zoom.md)（`accepted`）: `waveform_amplitude_ratio` による垂直振幅ズーム（`I1` から `I3`）を維持し、`I4`（水平表示バケット数を `timebase.visible_bucket_count()` のみで固定する）を本 ADR の `effective_waveform_bucket_count(timebase, waveform_time_zoom)` で置き換える。
  採択時は [ADR 0153](0153-waveform-vertical-amplitude-zoom.md) のステータスに `part: "I4"` の置換を記録する。

## 実装しないこと

- 波形ペインにおける過去位置への水平パン操作および水平スクロールバー（常に最新サブバケットを右端基準で表示する）。
- 48 kHz 以外のサンプルレートに対する `LevelMeter` の BS.1770-4 対応。
- GPU カスタムシェーダーや `PathBuilder` を用いたアンチエイリアス折れ線描画（[ADR 0034](0034-metering-silence-skip-and-waveform-quad-rendering.md) I3 により `window.paint_quad` に限定する）。
- 垂直振幅ズーム倍率に応じた dBFS グリッド線の動的再配置（別 ADR で扱う）。
- フォーリーエディタ（[crates/voxid-gui/src/foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs)）の描画方式変更。

## 型とデータ構造

[crates/voxid/src/metering/mod.rs](../../crates/voxid/src/metering/mod.rs) にサブバケット定数と発行メソッドを追加する。

```rust
/// Number of frames per 2 ms high-resolution waveform sub-bucket at 48 kHz.
pub const SUB_BUCKET_FRAMES: usize = 96;

impl LevelMeter {
    /// Processes stereo frames, invoking `emit_sub` every 96 frames (2 ms)
    /// and `emit_loudness` every 480 frames (10 ms) with zero heap allocations.
    pub fn process_frames_with_sub_buckets<FS, FL>(
        &mut self,
        frames: &[StereoFrame],
        mut emit_sub: FS,
        mut emit_loudness: FL,
    ) where
        FS: FnMut(WaveformSubBucket),
        FL: FnMut(&LevelFrame),
    {
        // Fixed-size stack state only; no allocations.
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveformSubBucket {
    pub seq: u64,
    pub peak_linear: [f32; 2],
    pub rms_linear: [f32; 2],
    pub clipped: bool,
}
```

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の定数と `Timebase` を更新する。

```rust
pub const MAX_HISTORY_BUCKETS: usize = 5_000;
pub const WAVEFORM_RING_CAPACITY: usize = 8_192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Timebase {
    Ms100,
    Ms250,
    Ms500,
    #[default]
    Sec2,
    Sec10,
}

impl Timebase {
    #[must_use]
    pub const fn duration_ms(self) -> u32 {
        match self {
            Self::Ms100 => 100,
            Self::Ms250 => 250,
            Self::Ms500 => 500,
            Self::Sec2 => 2_000,
            Self::Sec10 => 10_000,
        }
    }

    #[must_use]
    pub const fn visible_bucket_count(self) -> usize {
        match self {
            Self::Ms100 => 50,
            Self::Ms250 => 125,
            Self::Ms500 => 250,
            Self::Sec2 => 1_000,
            Self::Sec10 => MAX_HISTORY_BUCKETS,
        }
    }
}
```

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に水平時間ズーム定数と `UiLayoutConfig` フィールドを追加する。

```rust
pub const WAVEFORM_TIME_ZOOM_MIN: f32 = 0.25;
pub const WAVEFORM_TIME_ZOOM_MAX: f32 = 8.0;
pub const WAVEFORM_TIME_ZOOM_DEFAULT: f32 = 1.0;

pub struct UiLayoutConfig {
    // ... 既存フィールド (waveform_zoom は垂直振幅ズームとして維持) ...
    #[serde(deserialize_with = "deserialize_waveform_time_zoom_or_default")]
    pub waveform_time_zoom: f32,
}
```

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に適応描画計画と補助関数を追加する。

```rust
pub const WAVEFORM_COLUMN_STEP_DETAIL_PX: f32 = 1.0;
pub const WAVEFORM_COLUMN_STEP_DEFAULT_PX: f32 = 2.0;
pub const WAVEFORM_COLUMN_STEP_COARSE_PX: f32 = 4.0;
pub const WAVEFORM_COLUMN_STEP_PX: f32 = WAVEFORM_COLUMN_STEP_DEFAULT_PX;
pub const WAVEFORM_MAX_COLUMNS_PER_TRACK: usize = 768;
pub const WAVEFORM_FRAME_QUAD_BUDGET: usize = 4_608;

pub(crate) const WAVE_RMS_L: u32 = 0x0284c7;
pub(crate) const WAVE_RMS_R: u32 = 0x059669;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveformRenderPlan {
    pub step_px: f32,
    pub max_cols: usize,
    pub quads_per_col: usize,
    pub interpolate_envelope: bool,
}

#[must_use]
pub fn plan_waveform_render_budget(
    width_px: f32,
    display_scale: f32,
    visible_tracks: usize,
    visible_buckets: usize,
    time_zoom: f32,
) -> WaveformRenderPlan {
    // Returns zero max_cols when width_px <= 1.0 or visible_tracks == 0.
    // Otherwise guarantees visible_tracks * max_cols * quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET
    // for 1 <= visible_tracks <= 2_304.
}

#[must_use]
pub fn effective_waveform_bucket_count(timebase: Timebase, time_zoom: f32) -> usize {
    let base = timebase.visible_bucket_count().max(1) as f32;
    let zoom = UiLayoutConfig::clamp_waveform_time_zoom(time_zoom);
    ((base / zoom).round() as usize).clamp(1, MAX_HISTORY_BUCKETS)
}

#[must_use]
pub fn format_waveform_time_window(timebase: Timebase, time_zoom: f32) -> String {
    let buckets = effective_waveform_bucket_count(timebase, time_zoom);
    let ms = buckets as f32 * 2.0;
    if ms < 1_000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.1} s", ms / 1_000.0)
    }
}
```

## 不変条件

- I1: 任意のチャンク分割で供給される 48 kHz ステレオ入力に対して、`LevelMeter::process_frames_with_sub_buckets` はちょうど `SUB_BUCKET_FRAMES`（`96` フレーム）ごとにヒープ割り当て 0 回で `WaveformSubBucket` を発行し、480 フレーム（10 ms）境界で発行する `LevelFrame` の全フィールドを既存の `LevelMeter::process_frames` と誤差 `1e-6` 以内で一致させる（`seq` と `clipped` は厳密一致）。
- I2: 任意の `timebase: Timebase` と任意の `time_zoom: f32` に対して、`effective_waveform_bucket_count(timebase, time_zoom)` は `1..=MAX_HISTORY_BUCKETS`（`1..=5_000`）の範囲の値を返し、`time_zoom == 1.0` または非有限値のときは `timebase.visible_bucket_count()` と一致する。
- I3: 任意のキャンバス幅 `w > 1.0`、`display_scale > 0.0`、`1 <= visible_tracks <= 2_304`、および `time_zoom: f32` に対して、`plan_waveform_render_budget` は `max_cols <= WAVEFORM_MAX_COLUMNS_PER_TRACK`（`768`）、`quads_per_col` が `2`、`4`、`6` のいずれか、かつ `visible_tracks * max_cols * quads_per_col <= WAVEFORM_FRAME_QUAD_BUDGET`（`4_608`）を満たす。
- I4: `paint_waveform_canvas` は `PathBuilder` および `window.paint_path` を使用せず `window.paint_quad` のみで描画し、各列の RMS 描画高さは常に `0.0 <= rms_h <= peak_h <= lane_h` を満たす。
- I5: 波形キャンバス上のスクロールは、`Shift` なしでは `waveform_time_zoom` のみを更新し、`Shift` ありでは `waveform_zoom`（垂直振幅倍率）のみを更新し、いずれの場合も親の縦スクロールコンテナへイベントを伝播させない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空スライス（`&[]`）を `process_frames_with_sub_buckets` へ渡す | `emit_sub` と `emit_loudness` のいずれも呼ばれず、0 alloc | I1 |
| 96 フレーム（1 サブバケットちょうど）を渡す | `emit_sub` が 1 回、`emit_loudness` が 0 回呼ばれ、0 alloc | I1 |
| 480 フレーム（5 サブバケット = 1 ラウドネスバケット）を渡す | `emit_sub` が 5 回、`emit_loudness` が 1 回呼ばれ、`LevelFrame` が従来経路と `1e-6` 以内で一致 | I1 |
| `effective_waveform_bucket_count(Timebase::Ms100, 1.0)` | `50` | I2 |
| `effective_waveform_bucket_count(Timebase::Ms100, 8.0)` | `6`（`50 / 8 = 6.25` を四捨五入） | I2 |
| `effective_waveform_bucket_count(Timebase::Sec10, 0.25)` | `5_000`（`MAX_HISTORY_BUCKETS` 上限） | I2 |
| `effective_waveform_bucket_count(Timebase::Sec2, f32::NAN)` | `1_000`（`Timebase::Sec2.visible_bucket_count()`） | I2 |
| `plan_waveform_render_budget(0.0, 2.0, 1, 200, 1.0)` | `max_cols == 0` かつパニックしない | I3 |
| `plan_waveform_render_budget(750.0, 1.0, 1, 1_000, 1.0)` | `step_px == 2.0`、`max_cols == 375`、`quads_per_col == 4`（1,500 quad） | I3 |
| `plan_waveform_render_budget(750.0, 2.0, 1, 125, 2.0)` | `step_px == 1.0`、`max_cols == 750`、`quads_per_col == 6`（計 4,500 quad ≤ 4,608） | I3 |
| `plan_waveform_render_budget(750.0, 1.0, 4, 1_000, 1.0)` | `step_px == 2.0`、`max_cols == 375`、`quads_per_col == 2`（計 3,000 quad ≤ 4,608） | I3 |
| `plan_waveform_render_budget(750.0, 1.0, 8, 1_000, 1.0)` | `step_px == 4.0`、`max_cols == 188`、`quads_per_col == 2`（計 3,008 quad ≤ 4,608） | I3 |
| `plan_waveform_render_budget(2_000.0, 2.0, 1, 5_000, 1.0)` | `max_cols <= 768` かつ合計 quad 数 `<= 4_608` | I3 |
| `rms_l_linear = 0.8`、`peak_l_linear = 0.5` の異常入力列 | 描画される `rms_h` が `peak_h` 以下にクランプされる | I4 |
| 波形キャンバス上で `Shift` なし正方向スクロール | `waveform_time_zoom` のみが増加し、`waveform_zoom` と縦スクロール位置は不変 | I5 |
| 波形キャンバス上で `Shift` + 正方向スクロール | `waveform_zoom` のみが増加し、`waveform_time_zoom` と縦スクロール位置は不変 | I5 |

## 受けいれ条件

- A1: `Timebase` が `Ms100`、`Ms250`、`Ms500`、`Sec2`、`Sec10` の 5 段階を持ち、2 ms サブバケット（`SUB_BUCKET_FRAMES = 96`）でヒープ割り当て 0 回かつ既存 BS.1770 計測精度を維持したまま履歴蓄積される。
- A2: `paint_waveform_canvas` が `plan_waveform_render_budget` に基づいて 1〜2 トラック表示時は `1.0` px から `2.0` px の細列幅でピークエンベロープ帯と RMS コア帯（`WAVE_RMS_L` と `WAVE_RMS_R`）を描画し、拡大時（`px_per_bucket > 2.0`）はピークキャップまたは補間輪郭を描画し、全トラック合計の波形 `quad` 数を `4_608` 以下に収める。
- A3: `waveform_toolbar` に水平時間ズーム（`waveform-time-zoom-*`、`0.25..=8.0`）、実効時間幅表示（`waveform-time-window-readout`）、および垂直振幅ズーム（`waveform-zoom-*`、`0.25..=4.0`）が配置され、独立した操作と `UiLayoutConfig` 永続化および不正 TOML フォールバックが機能する。
- A4: `voxid-gui` リリースビルドで 1 トラックと 4 トラックの実機プレビュー稼働中に `top` または `sample` を計測し、CPU 使用率が [ADR 0036](0036-waveform-4px-two-quad-simplification.md) 基準（`2.6% CPU`）から大きく悪化せず `5.0%` 以下に収まる（自動で確かめる数値条件であるフレーム `quad` 数 `<= 4_608` は単体テストで検証し、実機 CPU 使用率は手動計測またはベンチマーク記録で確かめる）。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0165_i<番号>_<内容>` および `adr0165_a<番号>_<内容>` とする。

- `crates/voxid/tests/adr0165_sub_bucket_metering.rs`（新規単体テスト）:
  - `adr0165_i1_a1_sub_bucket_cadence_equivalence_and_zero_alloc`: 空スライス、96 フレーム、480 フレーム、および端数チャンク分割（例: 128 フレームずつ）を投入し、サブバケット発行回数、既存 `LevelFrame` との `1e-6` 一致、およびヒープ割り当て 0 回を検証する。
- [crates/voxid/tests/adr0004_ui_state.rs](../../crates/voxid/tests/adr0004_ui_state.rs)（既存更新）:
  - 既存の `Timebase::visible_bucket_count()` 期待値を 2 ms サブバケット単位（50、125、250、1,000、5,000）へ更新する。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（単体テスト）:
  - `adr0165_i2_effective_waveform_bucket_count_with_time_zoom`: 5 段階の `Timebase` と `time_zoom`（`0.25`、`1.0`、`8.0`、`NaN`、`INFINITY`）に対する切り出し件数および上限 `5_000` を検証する。
  - `adr0165_i3_a2_plan_waveform_render_budget_caps_quads`: 幅 `0.0`、`750.0`、`2_000.0`、表示スケール `1.0` と `2.0`、トラック数 `1`、`2`、`4`、`8`、`16`、`30`、`2_304` の組み合わせで列幅選択と合計 `quad` 数上限 `4_608` を検証する。
  - `adr0165_i4_a2_rms_core_and_quad_only_rendering`: `paint_waveform_canvas` が `PathBuilder` / `paint_path` を使わず `window.paint_quad` のみを使用すること、`WAVE_RMS_L` / `WAVE_RMS_R` を使用すること、および `rms_h <= peak_h` クランプが成り立つことを検証する。
- [crates/voxid-gui/tests/adr0035_waveform_decimation.rs](../../crates/voxid-gui/tests/adr0035_waveform_decimation.rs) および [crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs](../../crates/voxid-gui/tests/adr0144_waveform_zoom_and_reset.rs)（既存更新）:
  - `WAVEFORM_COLUMN_STEP_PX == 2.0`（幅 750 px で最大列数 375）および `Timebase::Sec2.visible_bucket_count() == 1_000` に合わせて期待値を更新する。
- `crates/voxid-gui/tests/adr0165_waveform_zoom_separation.rs`（新規 GUI 結合テスト）:
  - `adr0165_i5_a3_waveform_scroll_and_toolbar_separate_time_and_amp_zoom`: 通常スクロールで `waveform_time_zoom` のみ、`Shift` + スクロールで `waveform_zoom` のみが変化し、キャンバス外スクロールのみが縦スクロールすること、および 2 組の `render_zoom_controls` と `waveform-time-window-readout` と `UiLayoutConfig` 永続化を検証する。
- 実機 CPU 確認手順（`A4`、手動）:
  - `cargo build --release -p voxid-gui` でビルド後、1 トラック表示および 4 トラック表示（`Timebase::Ms250` と `Sec2`）で 30 秒間音声を入力し、`top -l 2 -s 1 -pid <PID>` および必要に応じて `sample <PID> 2` を採取して CPU 使用率と `BoundsTree::insert` 割合を記録する。

## トレードオフ

2 ms サブバケット化により波形データ量は従来の 5 倍（1 トラック 10 秒で約 200 KB）になり、SPSC リング容量も `8_192`（約 320 KB）へ増える。
しかし、合計メモリ増分は 10 トラック構成でも約 2 MB 程度にとどまり、BS.1770 の K-weighting や True Peak FIR の演算回数は増えないため音声スレッドへの影響は小さい。

また、1〜2 トラック表示時に `1.0` px から `2.0` px の細列幅と RMS コア描画を有効化すると、フレームあたりの `paint_quad` 数は [ADR 0036](0036-waveform-4px-two-quad-simplification.md) の 376 個（1 トラック時）から最大 1,500 個程度（標準モード）へ増える。
これをそのまま多トラックへ広げると `BoundsTree::insert` 負荷が再発する恐れがあるため、`WAVEFORM_FRAME_QUAD_BUDGET = 4_608` による自動劣化ガードを組み込み、少数トラックでの高精細表示と多数トラックでの低 CPU 維持を両立させた。

さらに、ツールバーに水平時間ズームの操作群と時間幅読み取り表示を追加することで、`waveform_toolbar` の横幅要求が増える。
狭いウィンドウでは既存の `flex_wrap` により 2 行以上へ折り返されるが、ボタンのクリップや操作不能は発生しない。

## 参考文献

- [ADR 0034: メータリング無音スキップ・FIR 最適化と波形の GPU quad 描画](0034-metering-silence-skip-and-waveform-quad-rendering.md)
- [ADR 0035: 波形の列間引き描画と True Peak FIR しきい値ゲート](0035-waveform-column-decimation-and-true-peak-threshold.md)
- [ADR 0036: 波形の 4 px 列集約と 2 quad 描画への簡素化](0036-waveform-4px-two-quad-simplification.md)
- [ADR 0144: 波形ペインの水平ズーム操作とノードエディタの 100% リセットボタンの明示化](0144-waveform-zoom-and-node-editor-reset-button.md)
- [ADR 0149: 波形キャンバス上のスクロールズームとツールバーボタンのクリック応答改善](0149-waveform-canvas-scroll-zoom-and-toolbar-click.md)
- [ADR 0151: 波形ツールバーとノードエディタのズーム操作 UI の統一](0151-unify-zoom-controls-between-waveform-and-node-editor.md)
- [ADR 0153: 波形ペインのズーム倍率を水平時間軸から垂直振幅ゲインへ変更する](0153-waveform-vertical-amplitude-zoom.md)
