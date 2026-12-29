# ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール

Status: superseded-pending {"changes":[{"part":"実装すること / 2. 「1 つの設定と状態につき 1 つの正本 UI」原則（重複の引き算） (recording-target-link の top-bar-more 収容), 実装すること / 3. 常時表示の密度上限（Budget / Guardrail、増築防止ルール） (TopBar 上限 8->11, 最大 10->14, top-bar-more 廃止), 実装すること / 4. 主要画面の引き算および再配置プラン（段階移行 PR 分割） (PR 2 の top-bar-more 整理と 8 件以下), 不変条件 (I1 の TopBar <= 8 および異常時 <= 10), 境界表 (TopBar 上限 8 および 10), 受けいれ条件 (A1 の TopBar 上限前提), テスト設計 (adr0201_i1_a1 および adr0201_i5_a4 の TopBar と top-bar-more 前提)","by":["docs/adr/0204-restore-top-bar-controls-from-more-menu.md"],"kind":"replace"},{"part":"実装すること / 1. 利用者操作の 3 階層 (BGM 遷移モードとフェード秒数), 実装すること / 3. 常時表示の密度上限 (BgmDeckHeader <= 2 と ... メニュー), 実装すること / 4. (PR 4 の BGM 遷移設定移動), 不変条件 (I1 の BgmDeckHeader <= 2), 境界表 (BgmDeckHeader 上限 2)","by":["docs/adr/0212-restore-bgm-deck-transition-controls.md"],"kind":"replace"},{"part":"実装すること / 3.、I1（CenterToolbar の上限 4 件）","by":["docs/adr/0232-toggle-bottom-deck-from-center-toolbar.md"],"kind":"replace"},{"part":"実装すること / 3. SeQueuesHeader の Collapse/Expand","by":["docs/adr/0271-foley-playback-mode-and-bottom-deck-layout.md"],"kind":"replace"},{"part":"トップバーの遅延の丸めと表示名、および詳細表示の遅延内訳","by":["docs/adr/0275-label-estimated-audio-latency.md"],"kind":"replace"}],"depends":["docs/adr/0178-gui-architecture-and-ui-component-catalog.md","docs/adr/0195-inspector-routing-alignment-and-labeled-toolbars.md","docs/adr/0196-unify-endpoint-groups-and-conflict-resolution-ui.md","docs/adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md"]}

## 文脈

現在の `voxid-gui` は、個別の機能 ADR がそれぞれの操作要素を常時表示領域へ直接追加し続けた結果、利用者の目的や頻度と無関係なボタン、内部指標、および重複インスペクタが同じ階層に並ぶ「違法建築 UI」の状態になっている。
開発者は段階的な追加の経緯を知っているため配置の意図を読めるが、初見の配信者にとっては、何を最初に触ればよいか、どの表示が異常なのか、同じ設定を複数箇所のどれで直すべきかが判別しにくい。

さらに、[ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) によってラベル付けと 2 段化は進んだものの、操作要素の数そのものは減っていない。
このまま、`.worktrees/adr-proposals` で並行起案されている WCAG 2.2 AA 対応提案（[ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md)、[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)、および [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) が含む `Move Up` / `Move Down`、Foley 範囲数値入力、ペイン分割ステップ、キャンバスパン矢印、`ObsPassword` 貼り付けボタン、`Text Scale` 等）を常時表示領域へ足し続けると、画面密度がさらに悪化する危険が高い。

そのため本 ADR では、後続の要素追加を実装する前に、UI 全体の情報設計（Information Architecture、以下 IA）と段階的開示（Progressive Disclosure）の上位ルールを定める。
具体的には、利用者の 3 階層定義、「1 つの設定と状態につき 1 つの正本 UI」原則、リージョン別の常時表示密度上限（Budget / Guardrail）、主要画面の引き算および再配置プラン、ならびに UI カタログへの共通部品登録を規定する。

## 調査した事項

`main`（コミット `bfa64c7`）の `crates/voxid-gui/src/`、関連 ADR、およびテストコードを調査し、以下の事実を確認した。
なお、行番号および常時表示要素数は未マージ提案（`0196`〜`0200`）を含まない `main`（`bfa64c7`）を基準としつつ、`.worktrees/adr-proposals`（`f4c20a3` 以降）には並行起案の [ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md)、[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)、および [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) がすでに起案済みであることを確認した。

### 1. 各画面リージョンの常時表示要素数と構造

密度上限を定める主要 8 画面リージョン（`UiRegionId` に対応）の現状を実コードから数えた結果を下表に示す。
件数は常時描画される対話要素（ボタン、トグル、クリック可能ピル、およびタブ）の実描画数を基本とし、データ行と条件付き要素は注記で区別する。

| リージョン（`UiRegionId`） | ファイルと行（`main` `bfa64c7`） | 常時表示の主な構成 | 対話要素数と問題点 |
| --- | --- | --- | --- |
| トップバー（`TopBar` / `top-bar`） | `crates/voxid-gui/src/app/views/top_bar.rs:302-755`、`cpu_usage.rs:115-138` | `left_controls`（`snapshot-cycle`, `profile-cycle`, `config-profile-selector`, `master-bypass`, `os-output-mute-toggle`, `howling-guard-mode`, `settings-toggle`, `toggle-right-pane`）、`recording-transport`（`recording-toggle`, `recording-target-link`）、`top-bar-status-row`（`audio-status-label`） | 通常時 **11** 件（`guard_tripped` と `rec-edit-latest` の同時表示時 **13** 件、`BrowserDemo` 時 **13** 件）。`audio-status-label` が内部メトリクス `buf:.. dev:.. safe:.. graph:.. in_dev:.. asrc:..` を平時に常時表示する |
| 左サイドバーヘッダ（`SidebarHeader` / `sidebar-header`） | `crates/voxid-gui/src/app/views/sidebar.rs:496-787`、`assets_sidebar.rs` | タブ 2 件（`Devices`, `Assets`）および操作 3 件（`+ Input`, `+ Output`, `+ Group`）。本文内に `Out Group`（`add-out-grp`）と `Monitor Out:`（`monitor-dev`）、グループ行に 4 操作、チャンネル行に 4〜5 操作とフェーダーを配置 | ヘッダ **5** 件に加え本文固定操作 **2** 件と行単位 **4〜5** 件が並ぶ。`Assets` 側にも 33 箇所のボタンとトグル呼び出しがあり、グループ作成入口が複数箇所に分かれる |
| 中央モードバー（`CenterToolbar` / `center-toolbar`） | `crates/voxid-gui/src/app/views/waveform.rs:972-1054` | モード切替 4 件（`Waveform`, `Node Editor`, `EQ`, `Split`） | **4** 件（`mode-wf`, `mode-ne`, `toggle-eq-panel`, `mode-split`） |
| 波形ツールバー（`WaveformToolbar` / `waveform-toolbar`） | `crates/voxid-gui/src/app/views/waveform.rs:1158-1424` | 上段に `Channels:` 3 件、`Range:` 6 件（`100 ms`〜`10 s`, `Freeze`）、`Buffer:` 4 件（`64`〜`512`）。下段に `Time Zoom:` 3 件と読取 2 件、`Amp Zoom:` 3 件と読取 1 件 | 通常時 **19** 件（`BrowserDemo` 時 **15** 件）と読取 3 件。頻度の低い `Buffer:` 切替と 2 系統ズームが常に波形領域を圧迫する |
| ノードエディタツールバー（`NodeEditorToolbar` / `node-editor-toolbar`） | `crates/voxid-gui/src/node_editor/render.rs:272-508` | 上段に `Add Node:` **14** 種（`GainPan`〜`Mixer`）と `Group:` 1 件。下段に条件付き `Selection:` 最大 3 件、`History:` 2 件、`Layout:` 1 件、`Chain:` 2 件（`Export`, `Import`）、`Zoom:` 3 件と読取 1 件 | 常時 **23** 件（条件付き `Selection:` 含め最大 **26** 件）。14 個の `+ Node` ボタンが常に 1 段目を占有し、キャンバス領域を削る |
| 下部 BGM デッキ（`BgmDeckHeader` / `bgm-deck-card`） | `crates/voxid-gui/src/app/views/bgm_se.rs:527-764` | ヘッダ（`BGM Deck`, `PLAYING` / `STOPPED`）、トラック選択行（`bgm-track-*`）、操作行 5 件（`Play`/`Stop`, `Instant`, `Fade`, `-0.5s`, `+0.5s`）、および状態行 | ヘッダ＋固定操作 **5** 件（およびトラック群）。生配信中に不要な遷移モードとフェード秒数調整が常時露出している |
| 下部 SE デッキヘッダ（`SeQueuesHeader` / `se-queues-header`） | `crates/voxid-gui/src/app/views/bgm_se.rs:766-1424`、`config.rs:873-877` | ヘッダに `SE Queues ({N})`、`se-bridge-status`、および `Collapse`/`Expand`（1 ボタン）。配下に `se-queues-status-row`、ツールバー固定 3 件（`All`, `+ Add SE Queue`, `Filter SE...`）、キュー群、条件付きクリア、およびページ操作 | ヘッダ **1** ボタン＋技術バッジ（`Stream Deck Bridge`）、ツールバー固定 **3** 件（およびキュー群とページ操作）。生配信中に接続アドレスとポートバッジが常時並ぶ |
| モーダル主操作（`ModalPrimaryActions` / `degraded-diagnosis-modal` 等） | `crates/voxid-gui/src/app/views/degraded_modal.rs:455-621` | `DegradedDiagnosis` モーダル下部の `degraded-action-{idx}` アクション列 | 旧 [ADR 0192](0192-degraded-status-diagnosis-and-recovery-ui.md) では技術ボタン 4 件（`Retry`, `Open Driver Settings`, `Open Logs`, `Copy Diagnostic Summary`）を常時露出していた（[root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) で改善予定） |

上記 8 リージョンに加えて、選択時や展開時に出現する補助ペインおよび設定モーダルにも要素の集中が確認された。
具体的には、左下部インスペクタ（`inspector-scroll`、既定高 `280.0` px、`crates/voxid-gui/src/app/views/inspector.rs:155-1588`、`crates/voxid/src/config.rs:880-884`）はチャンネル節で 30 箇所、ダッキング節で 16 箇所、グループ節で 6 箇所の操作呼び出しを持ち、サイドバー行と重複する操作を同じペイン内に並べている。
さらに、右ペイン（`right-pane-scroll`、幅 `280.0` px、`crates/voxid-gui/src/app/views/right_pane.rs:52-391`、`config.rs:2641-2645`）は `Voice Conversion` 展開時に 24 ボタンと 6 スライダーを幅 `280.0` px へ縦積みし、設定モーダル（`settings-panel-modal`、幅 `700.0` px、`crates/voxid-gui/src/app/views/settings.rs:6-12, 1686-1813`）は `Recording`, `Assets`, `OBS`, `Driver` の 4 タブのみ定義しており `Audio`、`Appearance`、および `Advanced` の収容先を持たない。

### 2. 重複するインスペクタ、操作、および命名と ID の衝突

ノード選択時のパラメータ表示は、最大 3 箇所に同時描画される構造になっている。
`node_editor/render.rs:1181-1185` がキャンバス右上の浮動パネル `inline-graph-param-panel`（`node_editor/inspector.rs:6-145`、`id_prefix = "inline-"`）を描画し、同時に `node_editor/render.rs:1448-1461` がキャンバス下部の `node-inline-inspector`（`node_editor/inspector.rs:147-249`、`id_prefix = ""`）を描画する。
さらに `right_pane.rs:315` も同一の `render_voice_conversion_controls(&vc_node, "", "Calibrate 3s", cx)` を `id_prefix = ""` で呼ぶため、`VoiceConversion` ノード選択かつ右ペイン展開時には 3 つの操作面が並存するうえ、`node-inline-inspector` と `right_pane` の双方で `vc-*`（`vc-mode-*`, `vc-latency-*`, `vc-calibrate-sample`）および `dsp-*`（`node_editor/inspector.rs:1342-1345` の `dsp-{key}-minus`, `dsp-{key}-plus`, `dsp-{key}-reset`, `dsp-{key}-slider`）の要素 ID が重複衝突する。

左サイドバーと右ペインおよびノードエディタの間にも、責務の重複と配線ミスがある。
チャンネルやグループの操作は `sidebar.rs`（行ボタンと右クリックメニュー）および `inspector.rs`（下部固定パネル）に分散し、`sidebar.rs:1307-1331` のチャンネル右クリックメニューでは `ctx-ch-enable`（`Enable`/`Disable`）と `ctx-ch-mute`（`Mute`/`Unmute`）の双方が同一の `apply_channel_enabled(cid, !cur)` を呼び出す。
加えて、`node_editor/render.rs:1372-1379` の `ctx-group-edit`（`Edit Group`）は `right_pane_collapsed = false` を設定して右ペインを開くが、`right_pane.rs` にはグループ編集 UI が存在しない。

### 3. 既存テスト、UI カタログ、および関連 ADR の制約

既存コードベースには、常時表示文字列や要素配置を直接検査するテストが存在する。
具体的には、`crates/voxid-gui/tests/adr0180_attached_buffer_switch.rs:287-290` と `crates/voxid-gui/src/cpu_usage.rs:301-318` が `format_audio_status_label` の `(buf:.. dev:.. safe:.. graph:.. in_dev:.. asrc:..)` および末尾 `" | CPU: X.X%"` 出力をアサートしており、`adr0082_top_bar_and_waveform_buffer_layout.rs` が波形ツールバー上の `waveform-buffer-presets` を前提とする。

UI 基盤の側では、`crates/voxid-gui/src/ui/catalog.rs:418-640` の `DEFAULT_CATALOG_ENTRIES` に現在 **27** エントリが登録されているが、オーバーフローメニュー（`OverflowMenu`）、折りたたみ詳細（`CollapsibleDetails`）、およびノード追加パレットメニュー（`AddNodePaletteMenu`）に相当する共通部品はまだ存在しない（`crates/voxid-gui/src/` 内で `Popover` または `details_expanded` 検索は 0 件）。
また、`assets/icons/` には `chevron-down.svg`（`IconKind::ChevronDown`、`icons.rs:12`）を含む SVG 資源があり、`ContextMenuFrame`（`ui/overlay.rs:327`）と `ModalFrame`（`ui/overlay.rs:51`）は実装済みである。

WCAG 2.2 AA 調査（`main` `bfa64c7` の `docs/research/2026-12-20-wcag-2-2-aa.md`）で指摘された `A-05`（文字 200% 拡大）、`A-10`（ドラッグ代替 4 領域）、および `3.3.8`（`ObsPassword` の貼り付け遮断）は、並行起案中の [ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md)、[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)、および [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) と対応している。
既存 ADR では [ADR 0082](0082-top-bar-buf-and-show-voice-layout.md)（`superseded`、一部置換済み）、[ADR 0086](0086-bottom-deck-two-column-mockup-layout.md)（`accepted`）、[ADR 0141](0141-obs-style-cpu-usage-display.md)（`accepted`）、[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md)（`superseded`）、[ADR 0151](0151-unify-zoom-controls-between-waveform-and-node-editor.md)（`superseded`）、[ADR 0165](0165-high-resolution-waveform-zoom-and-detail.md)（`superseded`）、[ADR 0180](0180-buffer-size-switch-crackling-and-degraded-io.md)（`accepted-pending`）、および [ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md)（`.worktrees/adr-proposals` で `proposed`）がトップバー、波形ツールバー、ノードエディタツールバー、および下部デッキの表示契約を持つ。

## 実装すること

### 1. 利用者操作の 3 階層（情報設計の分類基準）

すべての GUI 要素と今後の新規要素は、利用頻度と認知負荷に応じて次の 3 階層（`UiTier`）のいずれか 1 つへ必ず割り当てる。
上位の階層（`Primary`）は初期状態で一等地に常時表示してよいが、下位の階層（`Studio` および `Diagnostics`）はコンテキスト選択、モード切替、メニュー展開、折りたたみ、または `Settings` 画面の中へ段階的に開示する。

| 階層（`UiTier`） | 想定する場面と利用者 | 含める操作と状態 | 既定の表示場所 |
| --- | --- | --- | --- |
| `Primary`（Simple / Live） | 普段の配信中や通常利用 | 稼働状態と異常有無（平易な文言と 1 クリック修復、`root ADR 0197`）、録音開始/停止、`OS Mute`、`Bypass`、各マイク/BGM/SE の ON/OFF と音量、SE トリガー、Voice Profile 切替、設定ボタン | トップバー、左サイドバー行、波形キャンバス、下部デッキ主要部 |
| `Studio`（Edit / Tune） | 初回構築、音作り、配線編集 | ノード追加、配線、グループ化、Undo/Redo、自動整列、Chain 入出力、DSP パラメータ調整、Voice Conversion 編集、Pan/Delay/Phase/Input Mode/Ducking/送信先 dB、Foley 波形編集、BGM 遷移モードとフェード秒数、ズームおよびパン調整、ペイン分割調整 | `Node Editor` モード、単一正本インスペクタ（選択時）、`+ Add Node ▾` や `View ▾` ポップオーバー、`FoleyEditor` モーダル |
| `Diagnostics`（Advanced / Tech） | 障害調査、性能調整、初期環境設定 | 内部レイテンシ内訳（`buf/dev/safe/graph/in_dev/asrc`）、`Buffer` フレーム数切替（`64`〜`512`）、`Stream Deck Bridge` ポートおよび接続詳細、生エラー、ログ閲覧、診断サマリーコピー、ドライバ管理、OBS 接続設定、`Text Scale`（`100%..=200%`） | `Audio Status` / `Degraded` モーダル内 `Details / Advanced`（既定閉）、`Settings` モーダルの各タブ（`Audio`, `Appearance`, `OBS`, `Driver`, `Advanced` 等） |

### 2. 「1 つの設定と状態につき 1 つの正本 UI」原則（重複の引き算）

同じ設定値や同じ状態を変更する操作面を複数箇所へ常時同時描画することを禁止し、各ドメインに 1 つの正本 UI（Single Source of Truth UI）を定める。
補助的なショートカット（右クリックメニューや `Primary` 階層の一発トグル）は認めるが、フル編集パネルを同時に 2 枚以上開いてはならない。

| 設定および状態ドメイン | 正本 UI（編集場所） | 撤去または統合する重複 UI | 補助導線（許可する最小操作） |
| --- | --- | --- | --- |
| チャンネル基本（ON/OFF、音量、Solo/MON） | 左サイドバー行（`sidebar.rs`） | `inspector.rs` での同名重複ボタンの縮減、`ctx-ch-enable` と `ctx-ch-mute` の二重定義統合（`sidebar.rs:1307-1331`） | チャンネル右クリックメニュー（1 項目に統一） |
| チャンネル詳細（Pan, Delay, Phase, Input Mode, ルーティング, Ducking） | 左サイドバー下部インスペクタ（チャンネル選択時のみ） | なし（ただし `Advanced` 詳細項目は折りたたみ） | なし |
| グラフノード、エッジ、および `Series` グループ | **キャンバス右上フローティングパネル `inline-graph-param-panel`（`node_editor/inspector.rs:6-145`、`id_prefix = "inline-"`）へ単独集約** | `node_editor/render.rs:1448-1461` の下部 `node-inline-inspector` および `render_graph_inspector`（`id_prefix = ""`）を廃止し、`inline-graph-param-panel` へ統合（`VoiceConversion` 選択時は右ペインの重複描画を抑制し「ノードインスペクタで編集中」リンクへ置換） | ノードおよびグループ枠の右クリックメニュー（`Edit Parameters`, `Bypass`, `Delete Node` 等） |
| Voice Profile 切替および Voice Conversion クイック操作 | 右ペイン（`right_pane.rs`） | `NodeEditor` で `VoiceConversion` ノード選択時は右ペイン側の `render_voice_conversion_controls` 描画を停止し、右ペイン非選択表示時も専用接頭辞 `id_prefix = "right-pane-"` を与えて `vc-*` と `dsp-*`（`node_editor/inspector.rs:1342-1345`）の ID 重複を根絶する | トップバーの `profile-cycle` 切替（`Config` と `Voice` の区別を明確化） |
| エンドポイントグループ（ID、名前、ON/OFF、所属） | `root ADR 0196` に従い `VoxidConfig::groups` 単一正本を反映した左サイドバーとノードエディタの統一表示 | 別 ID、別名、および独立 ON/OFF の二重管理、`ctx-group-edit` が無関係な `right_pane` を開く誤配線（`node_editor/render.rs:1372-1379`）を修正して `inline-graph-param-panel` を開く | ノードエディタのグループ枠右クリックメニュー |
| グループ作成入口 | 所属対象に応じた 1 箇所ずつの `+ Group`（ミキサーは左サイドバー `+ Add ▾`、DSP はノードエディタ `+ Add Node ▾` 末尾） | 左サイドバーの `add-grp` と `add-out-grp` 重複、およびノードエディタの常時露出 `add-empty-group` | 複数選択時のみ表示する `Group ({N})` |
| 録音対象、OBS、アセット、ドライバ、バッファ、文字拡大率 | `Settings` モーダルの各タブ | 波形ツールバー常時露出の `Buffer:` ボタン群およびトップバー直置きの `recording-target-link` | トップバー `More (...)` メニュー内 `recording-target-link`（`Settings -> Recording` へ直行） |

なお、左サイドバーの `inspector` は **ミキサーチャンネルとミキサーグループ専用**、ノードエディタの単一フローティングパネル `inline-graph-param-panel` は **DSP ノード、エッジ、および `Series` グループ専用**、右ペインは **Voice Profiles と（非選択時の）Voice Conversion クイック操作専用** として責務境界を完全に分離する。

### 3. 常時表示の密度上限（Budget / Guardrail、増築防止ルール）

UI の肥大化を再発させないため、各リージョンに常時表示できる対話要素数の上限（`RegionDensityBudget`）を定める。
上限を超える要素または `Primary` 以外の要素を追加する場合、実装者は必ず次の優先順で収容先を選び、常時表示面へ直接並べてはならない。

1. **コンテキストメニューまたは選択時インスペクタ**（選択中の対象にしか意味がない操作）
2. **`+ Add ▾` または `+ Add Node ▾` カテゴリメニュー**（種類が 4 個以上並ぶ生成操作）
3. **`Overflow / More (...)` メニューまたは `View ▾` ポップオーバー**（頻度の低い表示切替および補助アクション）
4. **`Details / Advanced` 折りたたみ**（既定閉、技術指標および詳細パラメータ）
5. **`Settings` モーダルのタブ**（環境設定、アクセシビリティ、診断、および外部連携）

各 `UiRegionId` の常時表示上限と現状との差分を下表に示す（カウント対象は常時可視のクリック可能ボタン、トグル、ピル、およびタブとし、データ行、SE パッド、および選択時のみ出現する要素は除く）。

| リージョン ID（`UiRegionId`） | 常時表示上限（条件枠） | 現状（`main` `bfa64c7`） | 超過時および低頻度項目の収容先（常時表示の内訳） |
| --- | --- | --- | --- |
| `TopBar`（`top-bar`） | **8** 件（異常または齟齬時 `max_abnormal_bonus = 2` で最大 10 件） | 11 件（最大 13 件） | 常時は `profile-cycle`, `master-bypass`, `os-output-mute-toggle`, `toggle-right-pane`, `settings-toggle`, `top-bar-more`（`More (...)`）, `recording-toggle`, `audio-status-label` の **8** 件に限定する。`snapshot-cycle`, `config-profile-selector`, `howling-guard-mode`, `recording-target-link`, `rec-edit-latest`, および `BrowserDemo` の `demo-source-toggle` は `top-bar-more` 内へ収容する（`BrowserDemo` 時は `recording-toggle` 枠を `demo-audio-toggle` に充て 8 件以内を保つ）。異常または齟齬時のみ `howling-guard-reset` や修復誘導を最大 +2 件まで追加できる。内部メトリクスはホバーと `Audio Status` 詳細へ移動する |
| `SidebarHeader`（`sidebar-header`） | **4** 件 | 5 件（本文に `+ Out Group`, `Monitor Out` 追加あり） | `Devices`, `Assets`, `+ Add ▾`（`+ Input`, `+ Output`, `+ Group`, `+ Out Group` を集約）, `Filter (...)` の **4** 件以内に収める |
| `CenterToolbar`（`center-toolbar`） | **4** 件 | 4 件 | 現状維持（`Waveform`, `Node Editor`, `EQ`, `Split` の **4** 件） |
| `WaveformToolbar`（`waveform-toolbar`） | **8** 件 | 19 件（`BrowserDemo` 15 件） | 常時は `Channels ▾`, `Range ▾`, `Freeze`, `View ▾`（`Time Zoom` と `Amp Zoom` を収容）等 4〜8 件（1 行目標）とし、`Buffer:` は `Settings -> Audio` へ移動する |
| `NodeEditorToolbar`（`node-editor-toolbar`） | **8** 件（選択および配線時 `max_selection_bonus = 3` で最大 11 件） | 23 件（最大 26 件） | 14 個の `+ Node` と `+ Group` を **`+ Add Node ▾`** へ集約する。常時は `+ Add Node ▾`, `Undo`, `Redo`, `Chain ▾`（`Export`, `Import`）, `View ▾`（`Auto Align`, `Pan`, `Pane Split` を収容）, `Zoom`（`zoom-out`, `zoom-in`, `zoom-reset`）の **8** 件とし、選択または配線時のみ `Selection:` 群（最大 +3 件）を表示する |
| `BgmDeckHeader`（`bgm-deck-card` ヘッダおよび固定操作） | **2** 件 | ヘッダ＋固定 5 操作露出 | ヘッダに `Play`/`Stop` と `...` メニュー（`Instant`, `Fade`, `±0.5s` 遷移設定を収容）の **2** 件を置き、トラック選択ピルはデータ行として分離する |
| `SeQueuesHeader`（`se-queues-header`） | **2** 件 | `Collapse` ボタン＋技術バッジ（下段ツールバー 3+） | ヘッダは `Collapse`/`Expand` と `...` メニュー（`+ Add SE Queue` と `Stream Deck Bridge` 状態確認を収容）の **2** 件とし、`Stream Deck Bridge` 詳細は `Settings -> Audio / Advanced` へ移す（異常時のみ非対話または単一リンクの警告バッジを表示） |
| `ModalPrimaryActions`（`degraded-diagnosis-modal` 等） | カード単位 **3** 件（複数原因モーダル時は `max_abnormal_bonus = 1` で全体主ボタン **4** 件以内） | 旧 [ADR 0192](0192-degraded-status-diagnosis-and-recovery-ui.md) で技術ボタン 4 件常時露出（[root ADR 0197](0197-human-readable-degraded-diagnosis-and-recovery-actions.md) で解消予定） | 技術情報、生エラー、ログ、診断コピー、および再起動強制実行は **`Details / Advanced`**（既定閉）へ収容する |

今後の UI 変更 ADR には、**増築防止チェック項目** として「(1) 追加要素が `Primary` / `Studio` / `Diagnostics` のどの階層か、(2) 対象リージョンの常時表示上限を超えないか、(3) 超える場合どの既存収容先に入れるかまたは何を削るか折りたたむか」の明記を必須とする。

### 4. 主要画面の引き算および再配置プラン（段階移行 PR 分割）

既存機能と要素の操作可能性を失わずに安全に移行するため、実装は以下の 5 つの段階 PR に分割する。
各 PR は前段の基盤を壊さずに独立してビルドとテストを通過できる単位で切る。

- **PR 1: 共通部品と UI カタログ登録（非破壊基盤）**: `ui/controls.rs`、`ui/overlay.rs`、および `ui/catalog.rs` へ `OverflowMenu`、`CollapsibleDetails`、`AddNodePaletteMenu`、`RegionDensityBudget` 定数、ならびに `SettingsTab` 拡張枠（`Audio`, `Appearance`, `Advanced`）を実装する。
- **PR 2: トップバー簡潔化と内部メトリクスの段階開示**: `format_audio_status_label` の平時表示を `"ACTIVE | 48 kHz | 14 ms | CPU: 1.6%"`（停止または劣化時は `root ADR 0197` のアイコンと `Fix` 誘導付き、`cpu_usage_pct` が `None` または非有限値のときは `"CPU:"` 省略）に簡潔化し、`buf:.. dev:.. safe:.. graph:.. in_dev:.. asrc:..` はホバーツールチップと `Audio Status` モーダル内 `Details / Advanced` へ移動する。あわせて低頻度項目（`snapshot-cycle`, `config-profile-selector`, `howling-guard-mode`, `recording-target-link`, `rec-edit-latest`）を `top-bar-more` メニューへ整理し、`top-bar` の常時表示を 8 件以下へ収める。
- **PR 3: ノードエディタツールバー集約と単一インスペクタ化**: `Add Node:` 14 個の常時ピルを 4 カテゴリ（`Dynamics / Cleanup`, `Tone / Voice`, `Spatial / Time`, `Routing / Utility`）の **`+ Add Node ▾`** メニューへ、`Group:` を同メニュー末尾へ、`Chain:` 2 ボタンを `Chain ▾` メニューへ、`Auto Align` 等を `View ▾` メニューへ集約する。同時に `node-inline-inspector`（`node_editor/render.rs:1448-1461`）および `render_graph_inspector`（`id_prefix = ""`）を廃止して右上フローティングの `inline-graph-param-panel`（`id_prefix = "inline-"`）へ一本化し、`ctx-group-edit` の誤配線と右ペイン側の `vc-*` および `dsp-*`（`node_editor/inspector.rs:1342-1345`）二重 ID 衝突を修正する。
- **PR 4: 波形ツールバー、サイドバー、および下部デッキの引き算**: `waveform-toolbar` を 1 行 8 件以内へ整理し、`Buffer:` 切替を `Settings -> Audio` へ移動する。`sidebar.rs` の `+ Input`、`+ Output`、`+ Group`、および `+ Out Group` を `+ Add ▾` へまとめ、`ctx-ch-enable` と `ctx-ch-mute` の重複を整理する。`bottom-bgm-se-deck` の `BGM` 遷移設定および `Stream Deck Bridge` 詳細をそれぞれ `...` メニューおよび `Settings` へ移し、平時の技術バッジ露出を廃止する。
- **PR 5: 並行起案 WCAG 提案（`0198`〜`0200`）の収容整合と既存 ADR 更新**: [ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md)、[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)、および [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) の実装時に本 ADR の収容先マトリクスを適用し、対象となる既存 ADR のステータス行（`superseded`）、`docs/specifications.md`、`README.md`、およびテストを更新する。

とくに、並行起案中の [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) が定めるドラッグ代替操作は、常時表示面を増やさずに収容する必要がある。
具体的には、[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) が想定していたペイン隣接ヘッダへの分割ステップボタン常設（`deck-height-*`, `split-ratio-*`, `eq-height-*`, `inspector-height-*`）および `node-editor-toolbar` への `Pan:` ボタン群直置きは採用せず、`View ▾` メニュー、キーボードショートカット、およびオーバーフローメニュー（`More (...)` / `...`）へ移す。
同様に、[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) のノードとグループの座標移動およびグループ編入操作は、廃止する `node-inline-inspector` ではなくコンテキストメニューと単一正本インスペクタ `inline-graph-param-panel` へ統合する。

この整合方針を反映した、並行起案提案（[ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md)、[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)、[ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md)）の **収容先マトリクス** を次のとおり固定する。

| 追加予定の操作（出典 ADR） | `UiTier` | 規定の収容先 | 常時表示面への露出 |
| --- | --- | --- | --- |
| `Move Up` / `Move Down` / `Move to Group`（`ADR 0200` `A-10` 並び替え代替） | `Studio` | チャンネルとグループの右クリックメニュー、および選択時インスペクタ | **禁止**（0 件増） |
| Foley 範囲選択の数値入力（`ADR 0200` `A-10` Foley 代替） | `Studio` | `FoleyEditor` モーダル内の範囲選択時バー | メイン画面 **0** 件増 |
| ペイン分割ステップ操作（`ADR 0200` `A-10` スプリッタ 4 箇所代替） | `Studio` | キーボードショートカット（スプリッタフォーカス時矢印キー）および `View ▾` / オーバーフローメニュー | **禁止**（0 件増） |
| キャンバスパンおよびノード/グループ座標ステップ（`ADR 0200` `A-10` パン/移動代替） | `Studio` | キャンバスは `View ▾` メニューとショートカット、ノード/グループは右クリックメニューと選択時 `inline-graph-param-panel`（`node-inline-inspector` 不使用） | **禁止**（0 件増） |
| `ObsPassword` Paste ボタン（`ADR 0198` `3.3.8` 認証補助） | `Diagnostics` | `Settings -> OBS` のパスワード入力欄横のみ | メイン画面 **0** 件増 |
| `Text Scale`（`100%..=200%`、`ADR 0199` `A-05` 文字拡大） | `Diagnostics` | `Settings -> Appearance` タブのみ | メイン画面 **0** 件増 |

### 5. UI カタログ（`ui/catalog.rs`）接続と既存 ADR の `superseded` 予定一覧

本 ADR で新設する共通部品（`OverflowMenu`、`CollapsibleDetails`、および `AddNodePaletteMenu`）は、`ui/controls.rs` または `ui/overlay.rs` に実装し、`ui/catalog.rs` の `DEFAULT_CATALOG_ENTRIES` へ登録する。
あわせて、全コンポーネントが [ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の単一方向データフロー（`dispatch_action` と `dispatch_effect`）、排他オーバーレイ管理（`ContextMenuState` 拡張または `ModalFrame` 準拠）、および WCAG 2.2 AA（コントラスト比 `4.5:1` 以上、最小ターゲットサイズ `24.0` px 以上、`IconKind::ChevronDown` 等の SVG アイコン使用）を既定で満たす設計とする。

一方、実装 PR 時にステータス行へ `superseded`（または `superseded-pending`）を適用する予定の既存 ADR と対象 `part` は次のとおりである（本提案 ADR の起案時点では既存 ADR を変更しない）。

| 対象 ADR | 現ステータス（`main` `bfa64c7` / 提案） | 置換予定の `part` | 適用タイミング |
| --- | --- | --- | --- |
| [ADR 0082](0082-top-bar-buf-and-show-voice-layout.md) | `superseded`（`0096`, `0195`） | `実装すること / 1. Buf: バッファサイズ切替ボタン群の waveform-toolbar への移動`、`I1`（`Settings -> Audio` への再移動） | PR 4 |
| [ADR 0086](0086-bottom-deck-two-column-mockup-layout.md) | `accepted` | `実装すること / 3-1. ヘッダ行（se-queues-header、常時表示）`、`I2`（`se-bridge-status` の常時表示部分） | PR 4 |
| [ADR 0141](0141-obs-style-cpu-usage-display.md) | `accepted` | `実装すること / 2.`、`I4`（`" | CPU: X.X%"` 書式は維持し、内部メトリクス併記前提のみを詳細モーダルとホバーへ移動） | PR 2 |
| [ADR 0180](0180-buffer-size-switch-crackling-and-degraded-io.md) | `accepted-pending` | `I6, A4, テスト設計 (adr0180_i6_a4_attached_status_formats_latency_breakdown_in_top_bar)`（`I6` の `Status` 計測と IPC 契約自体は維持し、トップバー常時文字列へ直接連結する表示前提のみを置換） | PR 2 |
| [ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) | `proposed`（`.worktrees/adr-proposals`） | `実装すること / 3. 波形ツールバーの 2 段構成とラベル明確化`、`実装すること / 4. ノードエディタツールバーの 2 段構成とラベル明確化`、`I2`、および `I3`（`aligned_route_row` と `Reset 100%` の `I1`, `I4`, `I5` は継続） | PR 3、PR 4 |

## 実装しないこと

- 音声 DSP 処理、グラフ構造スキーマ、IPC バイナリプロトコル、および設定ファイル `config.toml` の破壊的変更。
- [ADR 0198](0198-wcag-contrast-color-independence-and-password-paste.md)、[ADR 0199](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)、および [ADR 0200](0200-wcag-focus-accesskit-and-dragging-alternatives.md) が扱う個別の WCAG 修正機能そのものの実装（本 ADR はそれらの収容先、非重複、および密度上限ルールのみを定める）。
- 既存機能（`Buffer` 切替、14 種 DSP ノード追加、`Chain Export/Import`、内部レイテンシ内訳閲覧、および `Stream Deck Bridge` 状態確認）の削除。
- `Settings` や `OverflowMenu` 内の要素に対するショートカットキーや CLI オプションの新設および変更（CLI 変更なし）。
- 既存 ADR の `superseded` ステータス書き換えの本提案段階での先行適用（実装 PR 時に行う）。

## 型とデータ構造

`crates/voxid-gui/src/ui/ia.rs`（新設予定）および既存の `ui/controls.rs`、`app/views/settings.rs`、`app/state.rs` に導入する主要型を示す。

```rust
// crates/voxid-gui/src/ui/ia.rs

/// Progressive disclosure tier assigned to every GUI control and readout (ADR 0201).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiTier {
    /// Always-visible live operation controls for broadcasters (Simple / Live).
    Primary,
    /// Contextual editing controls surfaced on selection, menus, or Edit modes (Studio / Edit).
    Studio,
    /// Diagnostic metrics, environment config, and accessibility settings (Diagnostics / Advanced).
    Diagnostics,
}

/// Canonical region identifier tracked by the always-visible density guardrail (ADR 0201).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiRegionId {
    TopBar,
    SidebarHeader,
    CenterToolbar,
    WaveformToolbar,
    NodeEditorToolbar,
    BgmDeckHeader,
    SeQueuesHeader,
    ModalPrimaryActions,
}

/// Maximum always-visible interactive control count allowed in a region (ADR 0201).
///
/// For `ModalPrimaryActions`, `max_always_visible_controls` (`3`) limits primary actions per
/// cause card and `max_abnormal_bonus` (`1`) caps the modal-wide total at `4` across multi-cause
/// diagnosis modals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionDensityBudget {
    pub region: UiRegionId,
    pub max_always_visible_controls: usize,
    /// Extra controls permitted while a degraded, conflict, howling, or multi-cause abnormal state is active.
    pub max_abnormal_bonus: usize,
    /// Extra contextual controls permitted while a node, edge, or group is selected or being wired.
    pub max_selection_bonus: usize,
    pub overflow_target: &'static str,
}

/// Node palette categories used inside `AddNodePaletteMenu` (ADR 0201).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodePaletteCategory {
    DynamicsAndCleanup, // NoiseGate, NoiseSuppressor, VoiceIsolation, Compressor, Limiter
    ToneAndVoice,       // Equalizer, VoiceConversion, VoiceProfile, GainPan
    SpatialAndTime,     // Delay, Reverb, BinauralPanner
    RoutingAndUtility,  // Splitter, Mixer, Empty Group
}

// crates/voxid-gui/src/ui/controls.rs (追加予定の共通コンポーネント枠)
pub struct OverflowMenuSpec {
    pub trigger_id: &'static str,
    pub trigger_label: &'static str,
    pub menu_id: &'static str,
}

pub struct CollapsibleDetailsSpec {
    pub toggle_id: &'static str,
    pub summary_label: &'static str,
    pub expanded: bool,
}

pub struct AddNodePaletteMenuSpec {
    pub trigger_id: &'static str,
    pub menu_id: &'static str,
    pub categories: &'static [NodePaletteCategory],
}

// crates/voxid-gui/src/app/views/settings.rs (SettingsTab 拡張予定)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Recording,
    Audio,
    Assets,
    Obs,
    Driver,
    Appearance,
    Advanced,
}

// crates/voxid-gui/src/app/state.rs (ContextMenuState への排他統合)
// 既存の ContextMenuState へ Overflow { menu_id: &'static str, x: f32, y: f32 } および
// AddNodePalette { x: f32, y: f32 } を追加し、同時表示を最大 1 件に制限する。
```

`SettingsTab` の `#[default]` は、既存の `SettingsTab::default()` テストおよび `open_settings_panel()` や `recording-target-link` が `Recording` タブを既定遷移先として前提としているため、`Audio` へ変更して不要な破壊的変更を起こさずに `Recording` のまま維持し、`Audio`、`Appearance`、および `Advanced` を追加タブとして加える。
あわせて、`format_audio_status_label`（`crates/voxid-gui/src/cpu_usage.rs`）は平時用の簡潔関数 `format_compact_audio_status_label`（例: `Some(1.6)` 時は `"ACTIVE | 48 kHz | 14 ms | CPU: 1.6%"`、`None` や非有限値時は `"CPU:"` 省略で `"ACTIVE | 48 kHz | 14 ms"`）と詳細用の `format_audio_status_details`（`buf/dev/safe/graph/in_dev/asrc` 全内訳）に分離する。

## 不変条件

- `I1`: 各 `UiRegionId` の既定状態（非選択、非異常、非メニュー展開、非折りたたみ展開）における常時可視の対話要素数は `REGION_DENSITY_BUDGETS` の `max_always_visible_controls` 以下である（`TopBar <= 8`, `SidebarHeader <= 4`, `CenterToolbar <= 4`, `WaveformToolbar <= 8`, `NodeEditorToolbar <= 8`, `BgmDeckHeader <= 2`, `SeQueuesHeader <= 2`, `ModalPrimaryActions <= 3`）。さらに条件付き枠を適用した場合でも、`max_always_visible_controls + max_abnormal_bonus + max_selection_bonus` 以下を満たす（`TopBar` 異常または齟齬時は `+1..=2` で `<= 10`、`NodeEditorToolbar` 選択または配線時は `+3` で `<= 11`、`ModalPrimaryActions` は 1 カードあたり `<= 3` かつ複数原因モーダル全体で `<= 4`）。
- `I2`: 同一の `GraphNodeConfig`、エッジ、または `Series` グループが選択されている間に描画されるノードパラメータ編集面はキャンバス右上フローティングの `inline-graph-param-panel`（`id_prefix = "inline-"`）の高々 1 箇所であり、`node-inline-inspector` と `render_graph_inspector`（`id_prefix = ""`）は存在せず、右ペインの `render_voice_conversion_controls` との二重描画による `vc-*` および `dsp-*`（`node_editor/inspector.rs:1342-1345`）要素 ID 重複が同一フレーム内に発生しない。
- `I3`: 平時の `audio-status-label`（`TOP_BAR` 既定表示）は内部メトリクス略語（`buf:`, `dev:`, `safe:`, `graph:`, `in_dev:`, `asrc:`）を 1 つも含まず、`cpu_usage_pct` が `Some(pct)`（有限値）のときに限り末尾へ `" | CPU: <小数第1位>%"` を付加して `None` や非有限値のときは `"CPU:"` を含まず、かつホバーツールチップまたは `Audio Status` モーダル内 `Details / Advanced` 展開時に 6 種すべての内訳値が欠落なく確認できる。
- `I4`: `node-editor-toolbar` の既定（メニュー閉鎖）状態には 14 個の `add-node-*` ボタンが常時表示されず、すべてが **`+ Add Node ▾`** メニュー（`AddNodePaletteMenu`）配下の 4 カテゴリに漏れなく収録され、メニュー展開から全 14 種と `Group` の追加操作へ到達できる。
- `I5`: `ui/catalog.rs` の `DEFAULT_CATALOG_ENTRIES` に `overflow-menu`、`collapsible-details`、および `add-node-palette-menu` が登録され、すべての新規ポップオーバーおよびメニューが `ContextMenuState` の排他遷移（同時表示高々 1 件）、`dispatch_action` と `dispatch_effect` 経由更新、WCAG 2.2 AA（`4.5:1` 以上）、ならびに最小ターゲット寸法（`24.0` px 以上）を満たす。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 標準ウィンドウ `1360x860`、非選択、正常稼働（`ACTIVE`）、全メニュー閉鎖 | 全 8 `UiRegionId` の常時可視対話要素数が上限（`8 / 4 / 4 / 8 / 8 / 2 / 2 / 3`）以下、`TopBar` 常時は列挙 8 項目のみで `audio-status-label` に `buf:` 等が含まれない | `I1, I3` |
| 狭幅 `960x640` および `BrowserDemo` モードでの既定描画 | 上限超過や要素クリップが発生せず、`WaveformToolbar`、`NodeEditorToolbar`、および `TopBar` の常時可視件数が上限（`8 / 8 / 8`）以下 | `I1, I3` |
| `TopBar` の異常または齟齬状態（`guard_tripped`、`DEGRADED`、または [ADR 0196](0196-unify-endpoint-groups-and-conflict-resolution-ui.md) 齟齬発生） | `TopBar` の追加表示は異常枠 `+1..=2` に収まり、合計対話要素数が `10` 件以下である | `I1` |
| `NodeEditor` でノードまたはグループを選択あるいは配線中（`Selection:` 表示） | `NodeEditorToolbar` の対話要素数が選択枠 `+3` を含め `11` 件以下（`<= 8 + 3`）に収まる | `I1` |
| `DegradedDiagnosis` モーダル（単一原因カード対複数原因カード、`Details / Advanced` 閉） | 1 カードあたり主ボタン `3` 件以下、複数原因モーダル全体でも主ボタン `4` 件以下であり、技術詳細は折りたたみ内に隠れる | `I1` |
| `NodeEditor` で `VoiceConversion` ノードを選択し `right_pane` を展開した状態 | `inline-graph-param-panel` の 1 箇所のみ編集面が描画され、`node-inline-inspector` 不在かつ `vc-*` および `dsp-*` 要素 ID の重複が 0 件 | `I2` |
| `NodeEditor` で非 `VoiceConversion` ノードを選択した状態、および何も選択しない状態 | 選択時は `inline-graph-param-panel` のみ表示（二重表示なし）、非選択時はノードインスペクタ 0 箇所 | `I2` |
| `ACTIVE`、`DEGRADED`、`STOPPED` で `cpu_usage_pct` に `Some(1.6)` と `None` / `Some(f32::NAN)` を渡して `audio-status-label` を描画、ホバーまたは `Details / Advanced` 展開 | 平時は 6 内訳略語なし、`Some(1.6)` では末尾が `" \| CPU: 1.6%"`、`None` と `NaN` では `"CPU:"` 非含有、展開時は `buf`〜`asrc` の全 6 値が実数値と一致して表示される | `I3` |
| `+ Add Node ▾` メニュー閉鎖時と展開時（4 カテゴリ切替） | 閉鎖時は `add-node-*` の常時可視数 0、展開時は 14 種 DSP ノードと `Group` の計 15 項目が欠落なく 1 回ずつ出現しクリックで追加できる | `I4` |
| `OverflowMenu` 展開中に別のメニューまたは `AddNodePaletteMenu` を開く、および `Escape` 押下 | 同時表示メニューは高々 1 件で、`Escape` 押下で閉じる | `I5` |
| `UiCatalog::default_catalog()` および `UiCatalogView` での 3 新規カタログエントリ検査 | 3 エントリすべてが描画境界非空、`all_contrast_pairs_meet_aa()` と `all_targets_meet_adr0056()` が `true` | `I5` |

## 受けいれ条件

- `A1`: `crates/voxid-gui` の GPUI テストで、標準 `1360x860` および狭幅 `960x640`（`BrowserDemo` 含む）の既定状態、異常状態（`TopBar` `+1..=2`）、選択状態（`NodeEditorToolbar` `+3`）、ならびに `DegradedDiagnosis` モーダル（カード `<= 3`、全体 `<= 4`）において全 8 `UiRegionId` が `REGION_DENSITY_BUDGETS` を満たすことを自動検証できる。
- `A2`: `crates/voxid-gui` の GPUI テストで、`NodeEditor` にて `VoiceConversion` ノードおよび他ノードを選択した場合も編集面が `inline-graph-param-panel` 1 箇所のみ描画され、`node-inline-inspector` 不在、`vc-*` および `dsp-*` の ID 重複 0 件、ならびに `ctx-group-edit` 誤配線解消を自動検証できる。
- `A3`: `crates/voxid-gui` の単体および GPUI テストで、平時 `audio-status-label` が簡潔表記（`Some(pct)` 時は `" | CPU: X.X%"`、`None` 時は `"CPU:"` なし）になり、`buf`〜`asrc` の 6 指標がホバーまたは `Details / Advanced` 展開時に確認できることを自動検証できる（`adr0180` と `adr0141` のテスト契約も同一 PR で更新して通過させる）。
- `A4`: `crates/voxid-gui` の GPUI テストおよびカタログテストで、`+ Add Node ▾` の閉鎖時 0 件と展開時 14 種 + `Group` 到達可能性、排他開閉、`Settings -> Audio` と `Appearance` への収容、`SettingsTab::default() == SettingsTab::Recording` 維持、ならびに 3 新規カタログエントリの WCAG AA と `24.0` px 基準充足を自動検証できる。
- `A5`: メンテナーが実機 GUI（通常ウィンドウおよび `voxid-gui --catalog`）を起動し、初見の画面で常時表示が過密でないこと、主要操作（録音、ミュート、音量、異常修復）へ 1 クリックで到達できること、および `Studio` と `Diagnostics` 操作をメニューとタブから見つけられることを目視確認する。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0201_i<番号>_<内容>` および `adr0201_a<番号>_<内容>` とする。

- `crates/voxid-gui/tests/adr0201_ia_density_budgets.rs`:
  - `adr0201_i1_a1_default_regions_stay_within_density_budgets`: `1360x860` と `960x640`（通常および `BrowserDemo`）、`TopBar` 異常時（`+1..=2`）、`NodeEditorToolbar` 選択時（`+3`）、ならびに `DegradedDiagnosis` モーダル（カード `<= 3`、全体 `<= 4`）で全 8 `UiRegionId` の可視対話要素数を計測し、`REGION_DENSITY_BUDGETS` 以下を検証する。
  - `adr0201_i2_a2_single_node_inspector_and_no_vc_id_collision`: `NodeEditor` で `VoiceConversion`、`GainPan`、および未選択の 3 状態を切り替え、`inline-graph-param-panel` のみ最大 1 箇所描画されること、`vc-*` と `dsp-*` の ID 重複がないこと、ならびに `ctx-group-edit` が `right_pane` を誤展開しないことを検証する。
  - `adr0201_i3_a3_status_label_hides_internal_metrics_until_expanded`: `ACTIVE`、`DEGRADED`、および `STOPPED` で平時 `audio-status-label` に `buf:`〜`asrc:` が含まれないこと、`Details / Advanced` 展開時に 6 値すべてが表示されること、ならびに `Some(pct)` 時の `" | CPU: X.X%"` と `None` / `NaN` 時の `"CPU:"` 非含有を検証する。
  - `adr0201_i4_a4_add_node_palette_exposes_all_14_kinds_and_group`: 閉鎖時の `add-node-*` 非露出と、展開時の 4 カテゴリ、14 種 DSP ノード、および `Group` への到達と追加動作を検証する。
  - `adr0201_i5_a4_overflow_and_palette_catalog_and_exclusivity`: `OverflowMenu`、`CollapsibleDetails`、および `AddNodePaletteMenu` の排他遷移、`Escape` 閉鎖、`SettingsTab::default() == SettingsTab::Recording` 維持、ならびに `UiCatalog` の WCAG AA と `24.0` px 契約を検証する。
- 既存テストの追従（各実装 PR 内で実施）: `adr0180_attached_buffer_switch.rs`、`cpu_usage.rs`、`adr0082_top_bar_and_waveform_buffer_layout.rs`、`adr0141_obs_style_cpu_usage_display.rs`、`adr0195` 関連テスト、および `adr0178_ui_catalog.rs` を新しい表示契約に合わせて更新し、既存機能の意味論は維持する。
- 手動確認（`A5`）: メンテナーが実機 GUI および `voxid-gui --catalog` で各階層の視認性と導線を確認する。

## トレードオフ

常時表示ボタンを減らしてメニューや `Settings` タブへ移動すると、熟練者が特定操作（例: `Buffer` 切替や特定 DSP ノード追加）へ到達するクリック数が 1 回増える。
しかし、常時表示を 19〜23 個並べ続ける現状では、初見利用者が画面全体の構造を把握できず誤操作や機能の見落としを招くコストの方が大きい。
キーボードショートカットや `OverflowMenu` のカテゴリ整理によって熟練者の操作コストは低く抑えられる。

また、[ADR 0082](0082-top-bar-buf-and-show-voice-layout.md)、[ADR 0086](0086-bottom-deck-two-column-mockup-layout.md)、[ADR 0141](0141-obs-style-cpu-usage-display.md)、[ADR 0180](0180-buffer-size-switch-crackling-and-degraded-io.md)、および [ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md) の表示契約を段階的に置換するため、5 PR にわたる移行コストとテスト更新が発生する。
一方で、一括置換を行わず基盤 PR から順に分割することで、`main` のビルドと既存機能を常に壊さずにレビューできる。

## 参考文献

- `voxid` [ADR 0082: トップバーの Buf 切替の波形ツールバー移動と左寄せ配置への整理](0082-top-bar-buf-and-show-voice-layout.md)
- `voxid` [ADR 0086: 下部 BGM/SE デッキのモック準拠左右 2 カラムカードレイアウト](0086-bottom-deck-two-column-mockup-layout.md)
- `voxid` [ADR 0141: OBS 方式のプロセス CPU 使用率の計測とステータスバー表示](0141-obs-style-cpu-usage-display.md)
- `voxid` [ADR 0144: 波形ペインの水平ズーム操作とノードエディタの 100% リセットボタンの明示化](0144-waveform-zoom-and-node-editor-reset-button.md)
- `voxid` [ADR 0151: 波形ツールバーとノードエディタのズーム操作 UI の統一](0151-unify-zoom-controls-between-waveform-and-node-editor.md)
- `voxid` [ADR 0165: 高解像度波形サブバケット描画と水平時間ズームおよび垂直振幅ズームの分離](0165-high-resolution-waveform-zoom-and-detail.md)
- `voxid` [ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入](0178-gui-architecture-and-ui-component-catalog.md)
- `voxid` [ADR 0180: バッファサイズ切替時のノイズ発生、`DEGRADED` 誤表示、および遅延指標ゼロ化の修正](0180-buffer-size-switch-crackling-and-degraded-io.md)
- `voxid` [ADR 0192: DEGRADED 状態の診断表示と復旧導線 UI](0192-degraded-status-diagnosis-and-recovery-ui.md)
- `voxid` [ADR 0195: インスペクタ出力ルーティング行の縦揃えとラベル付きツールバーの整理](0195-inspector-routing-alignment-and-labeled-toolbars.md)（提案中）
- `voxid` [ADR 0196: エンドポイントグループの単一正本化と齟齬解消 UI](0196-unify-endpoint-groups-and-conflict-resolution-ui.md)（提案中）
- `voxid` [ADR 0197: 非 IT ユーザー向けの DEGRADED 診断表示とワンクリック復旧アクションおよびトップバー発見性改善](0197-human-readable-degraded-diagnosis-and-recovery-actions.md)（提案中）
- `voxid` [ADR 0198: WCAG 2.2 コントラスト比・非色依存表現および OBS パスワード貼り付け対応](0198-wcag-contrast-color-independence-and-password-paste.md)（提案中）
- `voxid` [ADR 0199: WCAG 2.2 AA ターゲット寸法・テキスト拡大・文字間隔耐性および 320px リフロー対応](0199-wcag-target-size-text-scaling-spacing-and-reflow.md)（提案中）
- `voxid` [ADR 0200: WCAG 2.2 AA キーボードフォーカス・AccessKit 連携・ドラッグ代替操作の実装](0200-wcag-focus-accesskit-and-dragging-alternatives.md)（提案中）
- `main`（`bfa64c7`）`docs/research/2026-12-20-wcag-2-2-aa.md`（WCAG 2.2 Level AA 調査）
