# ADR 0198: WCAG 2.2 コントラスト比および非色依存表現と OBS パスワード貼り付け対応

Status: superseded-pending {"changes":[{"part":"実装すること 4 の 4、不変条件 I3（group_frame_state_badge が無効なグループに返す OFF のバッジ）","by":["docs/adr/0231-node-frame-on-state-and-meter-label-clipping.md"],"kind":"replace"},{"part":"実装すること / 4.、I3、境界、テスト設計のノードとグループの選択中 SEL バッジ","by":["docs/adr/0273-keep-node-editor-cards-disjoint-when-zoomed-out.md"],"kind":"replace"},{"part":"実装すること 4 の 4、不変条件 I3、受けいれ条件 A3（グループのバイパスを色以外で示すバッジ）","by":["docs/adr/0281-drop-group-bypass-badge.md"],"kind":"replace"}],"depends":["docs/adr/0056-wcag-target-size-typography-and-se-filter-layout.md","docs/adr/0110-unify-on-off-toggle-presentation-and-active-color.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0179-ui-control-hover-and-active-feedback.md"]}

## 文脈

[WCAG 2.2 Level AA アクセシビリティ調査（2026-12-20）](../research/2026-12-20-wcag-2-2-aa.md) により、`voxid-gui` にはテキストコントラスト比 `4.5:1` 未満（達成基準 `1.4.3`、`A-01`〜`A-04`）、非テキストコントラスト比 `3.0:1` 未満（`1.4.11`、`A-07`）、色のみによる状態識別（`1.4.1`、`A-12`）、および OBS WebSocket パスワード欄の貼り付け遮断（`3.3.8`）が存在することが判明した。
これらの不適合は、既存の単色トークンの流用や `ADR 0110` 互換制約の維持、境界線や選択状態の表現不足、および修飾キー一律遮断によって生じている。

本 ADR では、レイアウト再設計を伴う拡大、Reflow、フォーカス移動、および最小ターゲット寸法（`A-05`、`A-06`、`A-08`〜`A-11`）とは分離し、配色トークン修正、非色依存のテキストと形状の併用、および `ObsPassword` 貼り付け対応を先行して解決する。

あわせて、本 ADR では `wcag-2-2-aa` スキルに従って `docs/budgets.md` への定量予算の追記内容を定め、毎回の CI ジョブへ WCAG 計測を追加しない運用方針を決定する。

## 調査した事項

`main` ブランチ（コミット `bfa64c7`）の `crates/voxid-gui/src/`、テストコード、およびワークフローを確認し、以下の事実と WCAG 2.2 相対輝度式によるコントラスト比を確かめた。

### 1. テキストコントラスト比 `4.5:1` 未満の箇所（`1.4.3`、`A-01`〜`A-04`）

1. **ハイライト済みポートチップ（`A-01`）**: [crates/voxid-gui/src/node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L16-L38) の `render_graph_port_chip` は、`is_highlighted == true` のとき背景色に `ACCENT_GREEN`（`0x22c55e`）または `ACCENT_AMBER`（`0xf59e0b`）を用い、文字色に `TEXT_PRIMARY`（`0xe6eaf2`）を設定している。対背景コントラスト比はそれぞれ **1.89:1** と **1.78:1** であり、通常テキスト基準 `4.5:1` を下回る。
2. **有効状態の `SmallToggle`（`A-02`）**: [crates/voxid-gui/src/ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L184-L201) の `control_visual_palette(ControlVisualKind::SmallToggle { active: true })` は、`default` と `hover` の背景色に `ACCENT_BLUE`（`0x3b82f6`）、文字色に `TEXT_ON_ACCENT`（`0xffffff`）を設定している。対背景コントラスト比は **3.68:1** にとどまる。これは [ADR 0110](0110-unify-on-off-toggle-presentation-and-active-color.md) の互換性のため維持されており、[crates/voxid-gui/tests/adr0179_control_feedback.rs](../../crates/voxid-gui/tests/adr0179_control_feedback.rs#L164-L173) でも検査を明示的に除外している。一方、[crates/voxid-gui/src/ui/tokens.rs](../../crates/voxid-gui/src/ui/tokens.rs#L22-L24) には `BG_SELECTED`（`0x1d4ed8`、**6.70:1**）、`BG_SELECTED_HOVER`（`0x2563eb`、**5.17:1**）、および `BG_SELECTED_ACTIVE`（`0x1e40af`、**8.72:1**）がすでに定義されている。
3. **録音中トグルとクリップラッチ（`A-03`）**: [crates/voxid-gui/src/app/views/top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L80-L93) の `recording_toggle_presentation` は録音中の `bg_color` に `ACCENT_RED`（`0xef4444`）、`text_color` に `TEXT_ON_ACCENT`（`0xffffff`）を用い、コントラスト比は **3.76:1** である（`hover_bg_color` の `BG_REC_ACTIVE_HOVER = 0xdc2626` は **4.83:1**、`active_bg_color` の `BG_DANGER_HOVER = 0xb91c1c` は **6.47:1**）。同様に [crates/voxid-gui/src/app/views/waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1603-L1615) の `clip-{cid}` は `clip_latched == true` のとき `0xffffff` on `ACCENT_RED` で **3.76:1** となる。
4. **`BG_CARD` 上の赤および青テキスト（`A-04`）**: [crates/voxid-gui/src/app/views/top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L392-L397) の `guard_badge` と [crates/voxid-gui/src/chain_ui.rs](../../crates/voxid-gui/src/chain_ui.rs#L659-L664) の `chain-import-error` は `ACCENT_RED`（`0xef4444`）を `BG_CARD`（`0x20242e`）上に描画しており **4.12:1** である。また、[crates/voxid-gui/src/app/views/bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L514,L593-L599) の `"PLAYING"` 表示は `ACCENT_BLUE`（`0x3b82f6`）を `BG_CARD` 上に描画しており **4.22:1** である。なお、[tokens.rs](../../crates/voxid-gui/src/ui/tokens.rs#L35-L36) にある `0x60a5fa`（`BORDER_SELECTED_HOVER`）と `0xf87171`（`BORDER_DANGER_HOVER`）を `BG_CARD` 上の文字色に用いると、それぞれ **6.10:1** と **5.61:1** になる。

### 2. 非テキストコントラスト比 `3.0:1` 未満の箇所（`1.4.11`、`A-07`）

1. **境界線トークン `BORDER_SUBTLE` と `BORDER_HOVER`**: [tokens.rs](../../crates/voxid-gui/src/ui/tokens.rs#L11,L34) の `BORDER_SUBTLE`（`0x2c3240`）は `BG_WINDOW`（`0x111318`）、`BG_TRACK`（`0x14171d`）、`BG_PANEL`（`0x181b22`）、`BG_CARD`（`0x20242e`）、および `BG_TOGGLE_OFF`（`0x262c38`）に対して **1.45:1**、**1.40:1**、**1.34:1**、**1.21:1**、および **1.09:1** である。`BORDER_HOVER`（`0x4b5563`）も同 5 背景と `BG_CONTROL_HOVER`（`0x2a303d`）に対して **2.46:1**、**2.37:1**、**2.28:1**、**2.05:1**、**1.85:1**、および **1.75:1** であり、いずれも `3.0:1` を満たさない。
2. **フェーダーつまみ**: [top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L782,L848-L858) の `render_gain_bar` は `BG_WINDOW`（`0x111318`）背景と塗り潰しバーの上に幅 `4.0` px、色 `TEXT_PRIMARY`（`0xe6eaf2`）のつまみを単色で描いている。左サイドバー（[sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L1181)）では `fill_color` に `WAVE_PEAK_R`（`0x34d399`）が渡されるため、塗り潰し領域上のコントラスト比が **1.59:1** に低下する。
3. **波形 Peak L/R**: [waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L550,L561) の `paint_waveform_canvas` は `BG_TRACK`（`0x14171d`）上に `WAVE_PEAK_L`（`0x38bdf8`）と `WAVE_PEAK_R`（`0x34d399`）をアルファ値 `0x70`（`112/255`）で合成する。合成色は `0x24607d`（**2.60:1**）と `0x226a53`（**2.78:1**）となり `3.0:1` 未満である。
4. **ハイライトポートアイコン**: [node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L66-L82) は `PortPin` アイコンの色に `palette.default.text_color` ではなく `TEXT_PRIMARY` を直接渡しており、ハイライト時でも **1.89:1**（緑）および **1.78:1**（橙）となる。
5. **Binaural 補助線**: [crates/voxid-gui/src/node_editor/inspector.rs](../../crates/voxid-gui/src/node_editor/inspector.rs#L1069,L1146) は空間パッドと仰角バーの背景に `0x10131a` を用いる。これに対し [crates/voxid-gui/src/node_editor/params.rs](../../crates/voxid-gui/src/node_editor/params.rs#L117,L130,L188) は距離リングに `0x2a3242`（**1.45:1**）、対角および十字のガイド線に `0x232936`（**1.28:1**）、仰角水平線に `0x3a4356`（**1.87:1**）を描画している。

### 3. 色のみによる状態識別（`1.4.1`、`A-12`）

1. **`clip-{cid}` ラッチ**: [waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1603-L1619) は `clip_latched` の真偽にかかわらず常に文字列 `"CLIP"` を描画し、背景色と文字色のみでラッチ状態を識別する。
2. **EQ バンドハンドル**: [crates/voxid-gui/src/app/views/eq.rs](../../crates/voxid-gui/src/app/views/eq.rs#L382-L406) は選択バンドと非選択バンドの双方を `8.0×8.0` px の枠なし円として描き、塗り色（`0xf59e0b` 対 `0xe2e8f0`）のみで区別する。
3. **Foley EQ 行**: [crates/voxid-gui/src/foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L736-L767) は選択中の `foley-eq-band-{idx}` 行に対し `.border_1()` の枠線色だけを `ACCENT_BLUE` に変えており、テキストや枠太さによる差分がない。
4. **ノードカードとノードグループ**: [node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L1093-L1098) は選択ノードカードの枠を `.border_1()` 固定として枠色（`ACCENT_BLUE` 対 `BORDER_SUBTLE`）のみで区別する。さらに同ファイル（[870〜907 行目](../../crates/voxid-gui/src/node_editor/render.rs#L870-L907)）と [node_editor/layout.rs](../../crates/voxid-gui/src/node_editor/layout.rs#L629-L652) の `group_frame_border_color` は、互換ドロップ可、非互換、グループ選択、無効、バイパス、および通常の 6 状態を `1` px 枠の色だけで表しており、選択時とバイパス時はどちらも `ACCENT_AMBER` になる。

### 4. OBS パスワード貼り付け遮断（`3.3.8`）および既存テストと CI 構成

[crates/voxid-gui/src/app/views/settings.rs](../../crates/voxid-gui/src/app/views/settings.rs#L1171-L1200) の `settings-obs-password-input` は `AssetTextField::ObsPassword` をアクティブにして [1776 行目](../../crates/voxid-gui/src/app/views/settings.rs#L1776) から `handle_asset_text_key_down`（[driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1786-L1873)）を呼び出す。
同関数は `1862〜1864 行目` で `modifiers.control || modifiers.platform || modifiers.alt` が真の入力をすべて破棄しており、`Cmd+V` / `Ctrl+V` による貼り付けと UI 上の `Paste` ボタンがともに存在しない。

また、既存テストでは [adr0047_rec_button_and_category.rs](../../crates/voxid-gui/tests/adr0047_rec_button_and_category.rs#L128) と [adr0075_svg_icons.rs](../../crates/voxid-gui/tests/adr0075_svg_icons.rs#L180) が `recording_toggle_presentation(false, true, 65_000)` に対して `assert_eq!(active.bg_color, ACCENT_RED);` を検証している。
さらに、[app/tests.rs](../../crates/voxid-gui/src/app/tests.rs#L431-L459) と [adr0179_control_feedback.rs](../../crates/voxid-gui/tests/adr0179_control_feedback.rs#L23,L85-L91,L128-L131,L147-L151,L164-L173) が `SmallToggle { active: true }` の `ACCENT_BLUE` 維持と `RecordingFilled` の `active_bg_color == BG_DANGER_HOVER` を検査し、[adr0192_degraded_diagnosis_ui.rs](../../crates/voxid-gui/tests/adr0192_degraded_diagnosis_ui.rs#L879) が旧 `BORDER_SUBTLE`（`0x2c3240`）をローカル定数で比較し、[node_editor/tests.rs](../../crates/voxid-gui/src/node_editor/tests.rs#L3506-L3521) が `group_frame_border_color` を検査している。
加えて、[.github/workflows/ci.yml](../../.github/workflows/ci.yml) に WCAG 計測ジョブはなく、[docs/budgets.md](../budgets.md) にも WCAG 予算行は未記載である。

## 実装すること

### 1. 配色トークンの追加と更新（`crates/voxid-gui/src/ui/tokens.rs`）

コントラスト要件 `1.4.3`（`>= 4.5:1`）と `1.4.11`（`>= 3.0:1`）をトークン層で保証するため、以下の定数を追加または更新する。

| 定数 | 変更内容 | 用途と背景に対するコントラスト比 |
| --- | --- | --- |
| `TEXT_ON_BRIGHT` | 新設 `0x0b0e14` | 明色背景とアイコン用の暗色文字（対 `ACCENT_GREEN` **8.48:1**、対 `ACCENT_AMBER` **8.99:1**、対 `WAVE_PEAK_R` **10.05:1**） |
| `TEXT_DANGER` | 新設 `0xf87171` | `BG_CARD` 等の暗色面上の赤テキスト（対 `BG_CARD` **5.61:1**、対 `BG_PANEL` **6.23:1**、対 `BG_WINDOW` **6.72:1**） |
| `TEXT_INFO` | 新設 `0x60a5fa` | `BG_CARD` 等の暗色面上の青テキスト（対 `BG_CARD` **6.10:1**、対 `BG_PANEL` **6.78:1**、対 `BG_WINDOW` **7.31:1**） |
| `BORDER_SUBTLE` | `0x2c3240` → `0x68768e` | 境界線と区切り線（対 `BG_WINDOW` **4.04:1**、対 `BG_TRACK` **3.91:1**、対 `BG_PANEL` **3.75:1**、対 `BG_CARD` **3.38:1**、対 `BG_TOGGLE_OFF` **3.05:1**） |
| `BORDER_HOVER` | `0x4b5563` → `0x8290a8` | ホバー境界線（対 `BG_WINDOW` **5.75:1**、対 `BG_TRACK` **5.56:1**、対 `BG_PANEL` **5.34:1**、対 `BG_CARD` **4.81:1**、対 `BG_TOGGLE_OFF` **4.34:1**、対 `BG_CONTROL_HOVER` **4.09:1**） |
| `BINAURAL_RING_COLOR` | 新設 `0x606d85` | Binaural 距離リング（対 `0x10131a` **3.56:1**） |
| `BINAURAL_GUIDE_COLOR` | 新設 `0x58647c` | Binaural 十字および対角ガイド線（対 `0x10131a` **3.12:1**） |

### 2. `1.4.3` テキストコントラスト比 `>= 4.5:1` への修正（`A-01`〜`A-04`）

1. **`render_graph_port_chip` ハイライト時（`A-01`）**: [node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L16-L87) の `is_highlighted == true` パレットについて、`default`、`hover`、および `active` の `text_color` をすべて `TEXT_ON_BRIGHT`（`0x0b0e14`）に変更し、`default.border_color` を `Some(highlight_bg)`、`hover.border_color` を `Some(TEXT_ON_ACCENT)`、`active.border_color` を `Some(TEXT_ON_BRIGHT)` とする。あわせて 69 行目と 81 行目の `render_svg_icon` に渡す色を `palette.default.text_color` に統一する。
2. **`SmallToggle { active: true }`（`A-02`、`ADR 0110` および `ADR 0179` 互換制約の置換）**: [ui/controls.rs](../../crates/voxid-gui/src/ui/controls.rs#L184-L201) の `ControlVisualKind::SmallToggle { active: true }` パレットを、`default`（`bg_color: BG_SELECTED` `0x1d4ed8` = **6.70:1**、`border_color: Some(ACCENT_BLUE)`）、`hover`（`bg_color: BG_SELECTED_HOVER` `0x2563eb` = **5.17:1**、`border_color: Some(BORDER_SELECTED_HOVER)`）、`active`（`bg_color: BG_SELECTED_ACTIVE` `0x1e40af` = **8.72:1**、`border_color: Some(ACCENT_BLUE)`）へ変更し、全状態の `text_color` を `TEXT_ON_ACCENT`（`0xffffff`）に保つ。これにより [ADR 0110](0110-unify-on-off-toggle-presentation-and-active-color.md)（`I1`、`I3`）および [ADR 0179](0179-ui-control-hover-and-active-feedback.md) で設けられていた「`SmallToggle { active: true }` の通常時とホバー時を `ACCENT_BLUE` に据え置く」互換制約を本 ADR で置換する。`on_off_toggle_presentation` は `control_visual_palette` を参照しているため自動的に新配色へ追従する。
3. **`recording-toggle` と `clip-*`（`A-03`）**: [top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L80-L93) の `recording_toggle_presentation(false, true, ...)`（`RecordingFilled`）を `bg_color: BG_REC_ACTIVE_HOVER`（`0xdc2626`、**4.83:1**）、`hover_bg_color: BG_DANGER_HOVER`（`0xb91c1c`、**6.47:1**）、`active_bg_color: BG_DANGER`（`0x991b1b`、**8.31:1**）へ変更する。また、[waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1608-L1614) の `clip-{cid}` ラッチ時背景を `BG_DANGER`（`0x991b1b`）、文字色を `TEXT_ON_ACCENT`（`0xffffff`、**8.31:1**）へ変更する。
4. **`guard_badge`、`chain-import-error`、および `PLAYING`（`A-04`）**: [top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L396) の `guard_badge` 文字色と [chain_ui.rs](../../crates/voxid-gui/src/chain_ui.rs#L663) の `chain-import-error` 文字色を `TEXT_DANGER`（`0xf87171`、**5.61:1**）へ変更する（枠線は `ACCENT_RED` を維持）。また、[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L594) の `"PLAYING"` 文字色を `TEXT_INFO`（`0x60a5fa`、**6.10:1**）へ変更する。

### 3. `1.4.11` 非テキストコントラスト比 `>= 3.0:1` への修正（`A-07`）

1. **境界線トークン**: 節 1 のとおり `BORDER_SUBTLE`（`0x68768e`）と `BORDER_HOVER`（`0x8290a8`）を引き上げ、すべての基本面およびホバー面に対して `3.0:1` 以上を確保する。
2. **フェーダーつまみ**: [top_bar.rs](../../crates/voxid-gui/src/app/views/top_bar.rs#L848-L858) の `render_gain_bar` つまみを幅 `6.0` px に拡張し、内側塗りを `TEXT_ON_ACCENT`（`0xffffff`、対 `BG_WINDOW` **18.58:1**）、`1.0` px 外周枠線（`gpui::Edges::all(px(1.0))`）を `TEXT_ON_BRIGHT`（`0x0b0e14`、対 `WAVE_PEAK_R` **10.05:1**、対 `ACCENT_BLUE` **5.25:1**）で描画する。
3. **波形 Peak L/R**: [waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L550,L561) の Peak L/R アルファ値を `0x70` から `0x88`（`136/255`）へ引き上げる。`BG_TRACK`（`0x14171d`）とのアルファ合成色は Peak L が `0x277092`（**3.26:1**）、Peak R が `0x257b5f`（**3.48:1**）となる。
4. **ハイライトポートアイコン**: 節 2.1 の変更により `PortPin` アイコンが `TEXT_ON_BRIGHT`（`0x0b0e14`）となり、緑背景 **8.48:1**、橙背景 **8.99:1** を満たす。
5. **Binaural 距離リングと水平線**: [node_editor/params.rs](../../crates/voxid-gui/src/node_editor/params.rs#L117,L130,L188) の距離リング色を `BINAURAL_RING_COLOR`（`0x606d85`、**3.56:1**）、対角および十字ガイド線色を `BINAURAL_GUIDE_COLOR`（`0x58647c`、**3.12:1**）、仰角バーの 0° 水平線色を `BORDER_SUBTLE`（`0x68768e`、**4.04:1**）へ変更する。

### 4. `1.4.1` 色のみ識別の解消（`A-12`）

1. **`clip-{cid}` ラッチ時**: [waveform.rs](../../crates/voxid-gui/src/app/views/waveform.rs#L1603-L1619) で `clip_latched == true` のとき表示文字列を `"CLIP!"` に変更し（非ラッチ時は `"CLIP"`）、`.border_1()` と `border_color(rgb(if clip_latched { ACCENT_RED } else { BORDER_SUBTLE }))` を付与する。
2. **`eq.rs` 選択バンドドット**: [eq.rs](../../crates/voxid-gui/src/app/views/eq.rs#L382-L406) のバンドハンドル仕様を純粋ヘルパ `eq_band_handle_visual_spec(selected: bool) -> EqBandHandleVisualSpec` として定義し（[app/mod.rs](../../crates/voxid-gui/src/app/mod.rs#L138-L142) から再公開）、`idx == selected_band` のときドット直径を `12.0` px（非選択は `8.0` px）、塗り色を `ACCENT_AMBER`（非選択は `0xe2e8f0`）、外周枠線幅 `2.0` px の `TEXT_ON_ACCENT`（`0xffffff`）および内周枠線幅 `1.0` px の `TEXT_ON_BRIGHT`（`0x0b0e14`）からなる二重枠線を描画する（非選択時は枠線幅 `0.0` px）。`paint_quad` は同ヘルパの返す `diameter_px` を用いて中心合わせ（`diameter_px / 2.0`）とクランプを行う。
3. **`foley_editor.rs` 選択 EQ 行**: [foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L736-L767) で `selected == true` のとき `band_palette.default.border_color = Some(ACCENT_BLUE)` に加えて `band_palette.default.bg_color = BG_ROW_SELECTED`（`0x263248`）を設定し、`.border_2()`（非選択は `.border_1()`）を適用したうえで、行内に選択バッジ `"SEL"`（`badge("SEL", BadgeTone::Info)`）を併用する。
4. **`node_editor` 選択ノードおよびグループ状態**: [node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L1084-L1099) の選択ノードカードに `.border_2()`（非選択は `.border_1()`）を適用し、カードヘッダまたは本体に `"SEL"` バッジを表示する。また、[node_editor/render.rs](../../crates/voxid-gui/src/node_editor/render.rs#L870-L907) のグループフレームは選択中またはドロップ評価対象時に `.border_2()` を適用し、状態バッジヘルパ `group_frame_state_badge(drop_eval, is_group_selected, group)` によって `"DROP OK"`、`"INCOMPATIBLE"`、`"SEL"`、`"BYP"`、または `"OFF"` をテキストバッジとして併記する。

### 5. `3.3.8` OBS パスワード貼り付け対応

1. **`Cmd+V` / `Ctrl+V` 貼り付け対応**: [driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1786-L1873) の `handle_asset_text_key_down` において、汎用文字入力の修飾キー除外分岐より前に `key == "v" && !modifiers.alt && (modifiers.platform || modifiers.control)` を処理する分岐を追加する。クリップボード取得は既存の `paste_portable_chain_from_clipboard`（[chain_ui.rs](../../crates/voxid-gui/src/chain_ui.rs#L286-L296)）と同じ `cx.read_from_clipboard()` を用い、取得文字列から改行と制御文字を除去する純粋ヘルパ `sanitize_pasted_single_line_text` を通して対象フィールドへ追記する。`ObsPassword` への貼り付け内容や長さはログや診断出力へ一切書き出さない。
2. **明示 `Paste` ボタン追加**: [settings.rs](../../crates/voxid-gui/src/app/views/settings.rs#L1171-L1200) の `settings-obs-password-input` の横に（`Settings -> OBS` のパスワード入力欄横のみに配置し、他のツールバー等へは増設しない）、`pill_button("settings-obs-password-paste", "Paste", false)`（最小高さ `28.0` px、最小幅 `24.0` px）を配置する。クリック時は `this.paste_clipboard_into_asset_field(AssetTextField::ObsPassword, window, cx)` を呼び出して `ObsPassword` をアクティブかつフォーカス状態にし、クリップボード内容を追記して再描画する。

### 6. `docs/budgets.md`、既存テスト、関連文書、および既存 ADR ステータスの更新と CI 方針

`wcag-2-2-aa` スキルおよび `conformance-audit` スキルに従い、本 ADR の実装時に以下の定量予算追記、毎回の CI 非追加方針、仕様書とカタログと既存テストの更新、および既存 ADR のステータス遷移を適用する。

- **`docs/budgets.md` への定量予算追記**: `1.4.3` と `1.4.11` は静的トークン検査と `adr0198` 自動テストで単一数値として計測できるため、本 ADR 実装時に [docs/budgets.md](../budgets.md) へ以下の 2 行を追記する。一方、`1.4.1` と `3.3.8` は `wcag-2-2-aa` スキルの「手動確認へ分ける基準」に該当するため、`docs/budgets.md` へ偽の自動予算行として追記せず、テスト設計に手動確認手順と回帰テストを置く。

```markdown
| 名前 | 指標と単位 | 比較 | 値 | 計測のコマンド | ADR |
| --- | --- | --- | --- | --- | --- |
| WCAG 2.2 AA テキストコントラスト不足数 (1.4.3) | 不足要素数 (件) | <= | 0 | `python3 -c 'import re, subprocess, sys; p = subprocess.run(["cargo", "test", "-p", "voxid-gui", "--test", "adr0198_wcag_contrast_and_paste", "adr0198_i1_a1_text_contrast_meets_wcag_aa", "--", "--nocapture"], capture_output=True, text=True); m = re.search(r"^WCAG_1_4_3_VIOLATIONS=(\d+)$", p.stdout, re.M); print(m.group(1)) if m else sys.exit(p.returncode or 1)'` | [ADR 0198](adr/0198-wcag-contrast-color-independence-and-password-paste.md) A1 |
| WCAG 2.2 AA 非テキストコントラスト不足数 (1.4.11) | 不足要素数 (件) | <= | 0 | `python3 -c 'import re, subprocess, sys; p = subprocess.run(["cargo", "test", "-p", "voxid-gui", "--test", "adr0198_wcag_contrast_and_paste", "adr0198_i2_a2_non_text_contrast_meets_wcag_aa", "--", "--nocapture"], capture_output=True, text=True); m = re.search(r"^WCAG_1_4_11_VIOLATIONS=(\d+)$", p.stdout, re.M); print(m.group(1)) if m else sys.exit(p.returncode or 1)'` | [ADR 0198](adr/0198-wcag-contrast-color-independence-and-password-paste.md) A2 |
```

- **毎回の CI ジョブには追加しない**: `wcag-2-2-aa` スキルに従い、[.github/workflows/ci.yml](../../.github/workflows/ci.yml) に毎回の WCAG 計測ジョブや自動 issue 起票ジョブは追加しない（`adr0198` の Rust テストは既存 `test-gui` ジョブで実行し、予算検査は手動指示時のみ `bin/budget-check --dry-run` 等で実行する）。
- **仕様書、カタログ、および既存テストの更新**: [docs/specifications.md](../specifications.md#L377) の `SmallToggle { active: true }` 記述および [ui/catalog.rs](../../crates/voxid-gui/src/ui/catalog.rs) の対照ペアを更新する。あわせて、[adr0047_rec_button_and_category.rs](../../crates/voxid-gui/tests/adr0047_rec_button_and_category.rs#L128)、[adr0075_svg_icons.rs](../../crates/voxid-gui/tests/adr0075_svg_icons.rs#L180)、[app/tests.rs](../../crates/voxid-gui/src/app/tests.rs#L431-L459)、[adr0179_control_feedback.rs](../../crates/voxid-gui/tests/adr0179_control_feedback.rs#L23,L85-L91,L128-L131,L147-L151,L164-L173)、および [adr0192_degraded_diagnosis_ui.rs](../../crates/voxid-gui/tests/adr0192_degraded_diagnosis_ui.rs#L879) を本 ADR の新トークンへ整合させる。
- **既存 ADR のステータス遷移**: 本 ADR の採択または実装時に、`adr-guard` の状態遷移規則に従って [ADR 0110](0110-unify-on-off-toggle-presentation-and-active-color.md)（`accepted` → `superseded`）および [ADR 0179](0179-ui-control-hover-and-active-feedback.md)（`accepted-pending` → `superseded-pending`、`depends` 配列維持、ポート文字色と `RecordingFilled` と `SmallToggle` 互換制約を置換対象として記録）のステータス行を次の値へ更新する。
  - `ADR 0110`: `Status: superseded {"changes":[{"part":"実装すること 1 と 2、不変条件 I1 と I3（on_off_toggle_presentation(true) と active == true ホバー背景色の ACCENT_BLUE 固定）","by":["docs/adr/0198-wcag-contrast-color-independence-and-password-paste.md"],"kind":"replace"}]}`
  - `ADR 0179`: `Status: superseded-pending {"changes":[{"part":"実装すること 1、不変条件 I3（SmallToggle { active: true } の ADR 0110 互換配色制約）","by":["docs/adr/0198-wcag-contrast-color-independence-and-password-paste.md"],"kind":"replace"},{"part":"実装すること 1、不変条件 I3（ハイライト中 render_graph_port_chip の文字色と枠線色）","by":["docs/adr/0198-wcag-contrast-color-independence-and-password-paste.md"],"kind":"replace"},{"part":"実装すること 1、実装しないこと（RecordingTogglePresentation::RecordingFilled の録音中配色）","by":["docs/adr/0198-wcag-contrast-color-independence-and-password-paste.md"],"kind":"replace"}],"depends":["docs/adr/0056-wcag-target-size-typography-and-se-filter-layout.md","docs/adr/0075-design-principle-svg-icons-no-text-fallback.md","docs/adr/0102-center-pane-toggle-buttons-and-split-right.md","docs/adr/0110-unify-on-off-toggle-presentation-and-active-color.md","docs/adr/0151-unify-zoom-controls-between-waveform-and-node-editor.md"]}`

## 実装しないこと

- 調査レポート `A-05`（`1.4.4` 文字拡大および `rems` 化）、`A-06`（`1.4.10` 320 CSS px Reflow）、`A-08`（`1.4.12` Text Spacing）、`A-09`（`2.4.11` キーボードフォーカスとモーダルフォーカストラップ）、`A-10`（`2.5.7` ドラッグ単一ポインタ代替）、および `A-11`（`2.5.8` 最小ターゲットサイズ `24×24` px 未達要素の寸法改修）は別 ADR で扱い、本 ADR では変更しない。
- GPUI `AccessKit` ロールとラベル API の導入は別 ADR とし、本 ADR では扱わない。
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml) への毎回の WCAG 2.2 AA 計測ジョブ追加および GitHub issue の自動起票は行わない。
- `ObsPasswordEnv` の仕様、OBS WebSocket 接続処理、および音声 DSP エンジン（`crates/voxid/src/`）は変更しない。

## 型とデータ構造

`crates/voxid-gui/src/ui/tokens.rs` に以下の定数を追加または変更する。

```rust
pub const BORDER_SUBTLE: u32 = 0x68768e;
pub const BORDER_HOVER: u32 = 0x8290a8;
pub const TEXT_ON_BRIGHT: u32 = 0x0b0e14;
pub const TEXT_DANGER: u32 = 0xf87171;
pub const TEXT_INFO: u32 = 0x60a5fa;
pub const BINAURAL_RING_COLOR: u32 = 0x606d85;
pub const BINAURAL_GUIDE_COLOR: u32 = 0x58647c;
pub const WAVE_PEAK_ALPHA: u8 = 0x88;
```

`crates/voxid-gui/src/ui/accessibility.rs` に非テキストコントラスト閾値定数と検査ヘルパを追加する。`blend_srgb_over` は各チャネルを `f64` で合成し、`.round().clamp(0.0, 255.0) as u32` で最近接整数へ丸める。

```rust
pub const WCAG_AA_NON_TEXT_CONTRAST_RATIO: f64 = 3.0;

#[must_use]
pub fn meets_wcag_aa_non_text(fg_rgb: u32, bg_rgb: u32) -> bool {
    wcag_contrast_ratio(fg_rgb, bg_rgb) >= WCAG_AA_NON_TEXT_CONTRAST_RATIO
}

#[must_use]
pub fn blend_srgb_over(fg_rgb: u32, bg_rgb: u32, alpha: u8) -> u32 {
    let a = f64::from(alpha) / 255.0;
    let blend = |fg: u8, bg: u8| -> u32 {
        (f64::from(fg) * a + f64::from(bg) * (1.0 - a))
            .round()
            .clamp(0.0, 255.0) as u32
    };
    let r = blend(((fg_rgb >> 16) & 0xff) as u8, ((bg_rgb >> 16) & 0xff) as u8);
    let g = blend(((fg_rgb >> 8) & 0xff) as u8, ((bg_rgb >> 8) & 0xff) as u8);
    let b = blend((fg_rgb & 0xff) as u8, (bg_rgb & 0xff) as u8);
    (r << 16) | (g << 8) | b
}
```

`crates/voxid-gui/src/app/views/eq.rs` に選択および非選択バンドハンドルの視覚仕様を表す純粋ヘルパを追加し、`crates/voxid-gui/src/app/mod.rs` から再公開する。

```rust
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqBandHandleVisualSpec {
    pub diameter_px: f32,
    pub fill_color: u32,
    pub outer_border_width_px: f32,
    pub outer_border_color: Option<u32>,
    pub inner_border_width_px: f32,
    pub inner_border_color: Option<u32>,
}

#[must_use]
pub const fn eq_band_handle_visual_spec(selected: bool) -> EqBandHandleVisualSpec { /* ... */ }
```

`crates/voxid-gui/src/node_editor/layout.rs` にグループ状態バッジを表す純粋ヘルパを追加する（テストからも参照するため `pub(crate)` とする）。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GroupStateBadge {
    pub label: &'static str,
    pub tone: crate::ui::primitives::BadgeTone,
}

#[must_use]
pub(crate) fn group_frame_state_badge(
    drop_eval: Option<&DropTargetEvaluation>,
    is_group_selected: bool,
    group: &NodeGroupConfig,
) -> Option<GroupStateBadge> { /* ... */ }
```

`crates/voxid-gui/src/app/driver_assets.rs` に貼り付け文字列サニタイズと貼り付けメソッドを追加する。

```rust
#[must_use]
pub(crate) fn sanitize_pasted_single_line_text(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).collect()
}

impl VoxidApp {
    pub(crate) fn paste_clipboard_into_asset_field(
        &mut self,
        field: AssetTextField,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool { /* ... */ }
}
```

## 不変条件

- `I1`: `1.4.3` 対象であるハイライトポートチップ文字、`SmallToggle { active: true }`（`default`、`hover`、および `active`）、`recording-toggle` 録音中（`default`、`hover`、および `active`）、`clip-{cid}` ラッチ時、`guard_badge`、`chain-import-error`、および `"PLAYING"` 表示の文字色と背景色のコントラスト比はすべて `4.5:1` 以上である。
- `I2`: `1.4.11` 対象である `BORDER_SUBTLE`（対 `BG_WINDOW`、`BG_TRACK`、`BG_PANEL`、`BG_CARD`、および `BG_TOGGLE_OFF`）、`BORDER_HOVER`（対 `BG_WINDOW`、`BG_TRACK`、`BG_PANEL`、`BG_CARD`、`BG_TOGGLE_OFF`、および `BG_CONTROL_HOVER`）、フェーダーつまみ（`TEXT_ON_BRIGHT` 外枠対 `WAVE_PEAK_R` および `ACCENT_BLUE`、ならびに `TEXT_ON_ACCENT` 内塗り対 `BG_WINDOW`）、波形 Peak L/R 合成色（対 `BG_TRACK`）、ハイライトポートアイコン（対 `ACCENT_GREEN` および `ACCENT_AMBER`）、および Binaural 距離リング、ガイド線、および仰角水平線（対 `0x10131a`）のコントラスト比はすべて `3.0:1` 以上である。
- `I3`: `clip-{cid}` ラッチ状態、EQ バンド選択ドット（`eq_band_handle_visual_spec`）、Foley EQ 選択行、ノードカード選択状態、およびノードグループフレーム状態（互換ドロップ、非互換ドロップ、選択、無効、バイパス）のそれぞれについて、色以外の視覚指標（文字列変化、サイズ差と二重枠、枠太さ差、および状態バッジ）が状態に応じて一意に変化する。
- `I4`: `sanitize_pasted_single_line_text` は改行（`\r`、`\n`）およびすべての制御文字（`char::is_control`）を除去しつつ、表示可能文字と空白文字の順序を保存する。
- `I5`: `ObsPassword` を含む任意の `AssetTextField` がアクティブな状態で `Cmd+V` または `Ctrl+V`（`alt == false`）が入力されたとき、ならびに `settings-obs-password-paste` ボタンが押されたとき、クリップボード文字列を `sanitize_pasted_single_line_text` で整形した値が対象フィールド末尾へ追記される。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `SmallToggle { active: true }` の `default` / `hover` / `active` | 背景 `BG_SELECTED` / `BG_SELECTED_HOVER` / `BG_SELECTED_ACTIVE`、対 `0xffffff` が各 `>= 4.5:1`（`6.70` / `5.17` / `8.72`） | I1 |
| `recording_toggle_presentation(false, true, 1000)` と `clip_latched = true` | 録音中は `0xdc2626`（`4.83:1`）〜`0x991b1b`（`8.31:1`）、クリップは `"CLIP!"` かつ `BG_DANGER`（`8.31:1`） | I1, I3 |
| `BORDER_SUBTLE` 対 `BG_TOGGLE_OFF`、`BORDER_HOVER` 対 `BG_CONTROL_HOVER` | それぞれ `3.05:1`（`>= 3.0:1`）、`4.09:1`（`>= 3.0:1`） | I2 |
| `blend_srgb_over(WAVE_PEAK_L, BG_TRACK, 0x88)` と `WAVE_PEAK_R` | 四捨五入（`round()`）による合成色 `0x277092` と `0x257b5f` の対 `BG_TRACK` 比が `3.26:1` と `3.48:1`（`>= 3.0:1`） | I2 |
| `eq_band_handle_visual_spec(true)` と `eq_band_handle_visual_spec(false)` | 選択時は `diameter_px == 12.0` かつ `2.0` px 外周枠線（`TEXT_ON_ACCENT`）と `1.0` px 内周枠線（`TEXT_ON_BRIGHT`）、非選択時は `8.0` px かつ枠線幅 `0.0` px | I3 |
| `group_frame_state_badge` に選択中かつ `bypass == true` のグループを渡す | `Some(GroupStateBadge { label: "SEL", tone: BadgeTone::Info })` を返し、バイパスのみ（非選択）の `"BYP"` と区別できる | I3 |
| `sanitize_pasted_single_line_text("")` / `"ab\r\ncd\x00ef"` | 空文字列は `""`、制御文字混入は `"abcdef"` を返す | I4 |
| `ObsPassword` 選択中に `Cmd+V` または `Ctrl+V`、または `Alt+Cmd+V`、または空クリップボード | `Cmd+V` / `Ctrl+V` でサニタイズ済み文字列を追記し、`Alt` 併用時と空クリップボード時は値を変更しない | I4, I5 |

## 受けいれ条件

- `A1`（予算、`1.4.3`）: 節 2 に挙げた全テキスト要素のコントラスト比が `4.5:1` 以上であり、`1.4.3` コントラスト比不足要素数が `0` 件以下であること。
- `A2`（予算、`1.4.11`）: 節 3 に挙げた全非テキスト要素（境界線、フェーダーつまみ、波形 Peak L/R 合成後、ハイライトポートアイコン、Binaural 補助線）のコントラスト比が `3.0:1` 以上であり、`1.4.11` 非テキストコントラスト不足数が `0` 件以下であること。
- `A3`（`1.4.1`）: `clip-{cid}` ラッチ、`eq.rs` 選択バンドドット、`foley_editor.rs` 選択 EQ 行、および `node_editor` 選択ノードおよびグループ状態が、色覚に依存しない非色情報（ラベル変化、サイズ差、枠太さ、およびバッジ）を伴って描画されること。
- `A4`（`3.3.8`）: `Settings` の OBS タブで `settings-obs-password-input` に対する `Cmd+V` / `Ctrl+V` および `settings-obs-password-paste` ボタンの双方が機能し、貼り付け後に保存できること。
- `A5`（整合と CI 非追加）: [docs/budgets.md](../budgets.md) に `A1` と `A2` 対応の 2 行が追記され、[.github/workflows/ci.yml](../../.github/workflows/ci.yml) に毎回の WCAG 計測ジョブが追加されていないこと。

## テスト設計

`crates/voxid-gui/tests/adr0198_wcag_contrast_and_paste.rs` を新設し、既存の `adr0047`、`adr0075`、`adr0110`、`adr0179`、および `adr0192` テストを下記のとおり更新する。

1. `adr0198_i1_a1_text_contrast_meets_wcag_aa`: ハイライトポートチップ、`SmallToggle { active: true }` 全 3 状態、`recording_toggle_presentation`（`RecordingFilled` 全 3 状態）、`clip-{cid}` ラッチ、`guard_badge`、`chain-import-error`、および `"PLAYING"` の全ペアで `wcag_contrast_ratio >= 4.5` を集計し、`WCAG_1_4_3_VIOLATIONS=<count>` を標準出力へ出力したうえで `0` 件であることを検証する。
2. `adr0198_i2_a2_non_text_contrast_meets_wcag_aa`: `BORDER_SUBTLE` と `BORDER_HOVER` 対全背景、フェーダーつまみ外枠と内塗り、`blend_srgb_over` の四捨五入（`round()`）と波形 Peak L/R 合成色、ハイライトポートアイコン、および Binaural 補助線 3 種で `wcag_contrast_ratio >= 3.0` を集計し、`WCAG_1_4_11_VIOLATIONS=<count>` を標準出力へ出力したうえで `0` 件であることを検証する。
3. `adr0198_i3_a3_color_independent_indicators`: `eq_band_handle_visual_spec(true)` と `eq_band_handle_visual_spec(false)`（`12.0` px かつ `2.0` px 二重枠対 `8.0` px 枠なし）および `group_frame_state_badge` の全状態遷移を単体検証し、あわせて `#[gpui::test]` で `clip-{cid}` の `"CLIP!"` 表示変化、`eq-curve-box` の選択ハンドル付き描画、`foley-eq-band-*` 選択時の `"SEL"` バッジと `BG_ROW_SELECTED` 背景、`graph-node-*` 選択時の `"SEL"` バッジ、およびグループ選択時バッジを検証する。
4. `adr0198_i4_i5_a4_obs_password_paste_via_shortcut_and_button`: `sanitize_pasted_single_line_text` の境界入力を検証し、あわせて `#[gpui::test]` で `Settings` OBS タブの `settings-obs-password-input` へ `cx.write_to_clipboard` 後に `Cmd+V` または `Ctrl+V` 送信および `settings-obs-password-paste` クリックを行い、`obs_password_input` へ制御文字除去済み文字列が追記されること（および `Alt` 併用で無反応であること）を検証する。
5. **既存テストの更新**:
   - `crates/voxid-gui/tests/adr0047_rec_button_and_category.rs:128` の `assert_eq!(active.bg_color, ACCENT_RED);` を `BG_REC_ACTIVE_HOVER` へ更新する。
   - `crates/voxid-gui/tests/adr0075_svg_icons.rs:180` の `assert_eq!(active.bg_color, ACCENT_RED);` を `BG_REC_ACTIVE_HOVER` へ更新する。
   - `crates/voxid-gui/src/app/tests.rs` の `adr0110_i1_i2_on_off_toggle_presentation_matches_enabled_state` を `adr0110_i2_adr0198_i1_a1_on_off_toggle_presentation_matches_enabled_state` へ、`adr0110_i3_active_toggle_hover_preserves_accent_blue` を `adr0110_i2_adr0198_i1_on_off_toggle_hover_uses_bg_selected_hover` へそれぞれ付け替え（`adr` スキルの `writing.md` の複数 ADR 跨ぎ規則に従って非アクティブ側の `adr0110_i2` を関数名に維持する）、アクティブ側の期待値を `BG_SELECTED` および `BG_SELECTED_HOVER` へ更新する（非アクティブ側 `off.border_color` は `super::BORDER_SUBTLE` 参照のまま `0x68768e` へ追従する）。
   - `crates/voxid-gui/tests/adr0179_control_feedback.rs` から `SmallToggle { active: true }` の例外分岐（`85〜91 行目`、`164〜173 行目`）を削除し、`128〜131 行目` を `BG_SELECTED`、`BG_SELECTED_HOVER`、および `BG_SELECTED_ACTIVE` に、`149 行目` を `BG_DANGER` に更新する。
   - `crates/voxid-gui/tests/adr0192_degraded_diagnosis_ui.rs:879` のハードコード定数 `0x2c3240` を `voxid_gui::ui::tokens::BORDER_SUBTLE` 参照へ変更する。
   - `crates/voxid-gui/src/ui/catalog.rs` の `TOGGLE_OFF_CONTRAST_PAIRS`（または `TOGGLE_CONTRAST_PAIRS`）へ `SmallToggle` Active の 3 状態と `TEXT_DANGER / BG_CARD` および `TEXT_INFO / BG_CARD` を追加する。
6. **手動確認手順（`1.4.1`、`3.3.8`、`A3`、`A4`）**:
   - 実機でアプリを起動し、モノクロ（グレースケール）表示フィルタ有効下で波形 `CLIP!` 変化、Master EQ 選択ハンドル（二重枠と拡大）、Foley EQ 選択行（太枠と `SEL`）、およびノードとグループの選択（太枠と `SEL`）を識別できることを確かめる。
   - 1Password や macOS パスワード等のパスワードマネージャから OBS パスワードをコピーし、`Settings > OBS` のパスワード欄で `Cmd+V`（Windows/Linux では `Ctrl+V`）および `Paste` ボタンの双方から貼り付けと保存ができることを確かめる。

## トレードオフ

`SmallToggle { active: true }` と `recording-toggle` 録音中の背景を明るい原色（`0x3b82f6` と `0xef4444`）からやや深い青と赤（`0x1d4ed8` と `0xdc2626`）へ変更するため、無彩色要素に対する鮮やかさはわずかに抑えられる。
しかし、白文字とのコントラスト比が `3.68:1` / `3.76:1` から `6.70:1` / `4.83:1` へ上がり、すでに `BG_SELECTED` を採用している `ButtonVariant::Primary` や `SmallIconToggle { active: true }` とも視覚言語が統一される。

同様に、`BORDER_SUBTLE` を `0x2c3240` から `0x68768e` へ引き上げると、パネルやカードの枠線が存在感を増し、従来の控えめな区切り線の見た目は抑えにくくなる。
しかし、暗色テーマ上で背景と枠線の区別がつかず操作境界を見失う問題を解消でき、`BG_TOGGLE_OFF` 上でも `3.05:1` を保てるため、境界用別トークンを増殖させずに単一の規則で管理できる利点が上回る。

また、OBS パスワード貼り付けは OS ネイティブの `NSTextInputClient` / IME 統合ではなく `handle_asset_text_key_down` と明示 `Paste` ボタンで提供する。
これは GPUI の `Entity` テキスト入力全体を再設計せずに `3.3.8` 適合を即座に達成する最小変更であり、将来的なテキスト入力基盤の刷新とも競合しない。

## 参考文献

- [WCAG 2.2 Level AA アクセシビリティ調査（2026-12-20）](../research/2026-12-20-wcag-2-2-aa.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0110: 入出力とノードエディタの ON/OFF トグル表示とアクティブ色の統一](0110-unify-on-off-toggle-presentation-and-active-color.md)
- [ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- [ADR 0179: UI コントロールのホバーとアクティブの視覚フィードバック統一](0179-ui-control-hover-and-active-feedback.md)
- W3C, *Web Content Accessibility Guidelines (WCAG) 2.2*（Success Criteria 1.4.1, 1.4.3, 1.4.11, 3.3.8）, https://www.w3.org/TR/WCAG22/
