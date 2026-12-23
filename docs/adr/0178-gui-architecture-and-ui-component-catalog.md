# ADR 0178: GUI アーキテクチャ再構築、単方向データフロー完全化、および UI パーツカタログの導入

Status: superseded {"changes":[{"part":"実装すること / 2. モジュール分割計画（依存方向の文と features の参照先の文）","by":["docs/adr/0229-allow-features-to-depend-on-bridge-facade.md"],"kind":"replace"},{"part":"実装すること / 7. フェーズ 4（FormDrafts、InteractionState、AsyncOpsState、LayoutBoundsCache への分割）","by":["docs/adr/0240-split-voxid-app-state-by-responsibility.md"],"kind":"replace"},{"part":"実装すること / 1. 単方向データフローと排他 UI 状態の完全化（OverlayState の Settings、ChainExport、ChainImport の中身）","by":["docs/adr/0246-single-source-for-overlay-and-selection-state.md"],"kind":"replace"}],"depends":["docs/adr/0056-wcag-target-size-typography-and-se-filter-layout.md","docs/adr/0075-design-principle-svg-icons-no-text-fallback.md","docs/adr/0151-unify-zoom-controls-between-waveform-and-node-editor.md","docs/adr/0158-declarative-state-reconciler-architecture.md","docs/adr/0174-tray-daemon-status-and-restart.md","docs/adr/0175-macos-cmd-q-and-quit-confirmation.md"]}

## 文脈

voxid の GUI（`crates/voxid-gui/src/`）は機能拡張の過程で `app.rs`（18,269 行）、`node_editor.rs`（9,344 行）、および `bridge.rs`（7,280 行）の 3 ファイルに約 35,000 行が集中し、全体で 40,719 行に達している。
加えて、[ADR 0174](0174-tray-daemon-status-and-restart.md) のデーモン再起動確認ダイアログおよび [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) の終了確認ダイアログが、既存のモーダル、トレイ、および終了経路に追加される前提となっている。

しかし、現状の GUI には [ADR 0158](0158-declarative-state-reconciler-architecture.md) で定めた宣言的状態管理からの乖離が多数残っている。
具体的には、無操作の `StateAction::SetMasterBypass` を `commit_config_with_action` が直接迂回して書き換える処理、38 箇所の `self.desired_config =` 直接代入、`bridge.rs` 内の `dispatch_command` 直経路、排他制御のない 12 以上のオーバーレイ状態、および `.occlude()` を欠くモーダル群が混在している。
さらに、Windows 向け `GuiEngineBridge::startup` における `obs_warnings` 初期化漏れや `shutdown()` の無操作化など、散在した `#[cfg]` 分岐がビルド破損とプラットフォーム不整合を生んでいる。

そのため本 ADR では、既存機能、要素 ID、および既存 ADR の不変条件を壊さずに段階的移行できる目標アーキテクチャを定める。
あわせて、UI トークン、プリミティブ、コントロール、オーバーレイ、およびドメインパーツを再利用可能に整理し、全状態を確認および自動検証できる UI パーツカタログを導入する。

## 調査した事項

`main` の `b785c3f9d7ffb0e4a3f67f8aafa4f58200901cad` および PR #24（`c943fe8`、[ADR 0174](0174-tray-daemon-status-and-restart.md)、`main` の `8ad575d` へマージ済み）を調査し、以下の事実を確認した。
以下の行数と件数は、特に明記しない限り `b785c3f` 時点の値である。

- **ファイル規模と `impl` 分散**: `crates/voxid-gui/src/*.rs` は 14 ファイル計 40,719 行であり、`impl VoxidApp` が [app.rs](../../crates/voxid-gui/src/app.rs#L1316)（3 箇所: L1316, L12592, L14882）、[node_editor.rs](../../crates/voxid-gui/src/node_editor.rs#L1832)、[foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L510)、および [chain_ui.rs](../../crates/voxid-gui/src/chain_ui.rs#L101) の 4 ファイル 6 箇所に分散している。`VoxidApp`（[app.rs](../../crates/voxid-gui/src/app.rs#L1135-L1313)）は永続設定由来、テレメトリ、フォーム下書き、非同期チャネル、ドラッグ状態、および `Rc<RefCell<...>>` 境界キャッシュを 163 フィールド保持している。`GuiEngineBridge`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L324-L402)）の `impl GuiEngineBridge` は `pub fn` 203 個（`pub const fn` 12 個を除いた数。含むと 215 個）および全 `fn` 250 個（`pub const fn` 12 個を除くと 238 個）を持ち、`bridge.rs` ファイル全体では `pub fn` 208 個（`pub const fn` 13 個を含むと 221 個）および全 `fn` 290 個を抱える。
- **[ADR 0158](0158-declarative-state-reconciler-architecture.md) 乖離**: `StateAction::SetMasterBypass`（[state_actions.rs](../../crates/voxid-gui/src/state_actions.rs#L341)）は `current.clone()` を返す無操作であり、`commit_config_with_action`（[app.rs](../../crates/voxid-gui/src/app.rs#L4438-L4454)）が `self.state.master_bypass` と `bridge.set_master_bypass` を直接呼び出して Reducer を迂回している。また `self.desired_config =` の直接代入が 38 箇所（`app.rs:26`, `node_editor.rs:9`, `chain_ui.rs:3`）、`bridge.rs` の `self.dispatch_command(` が 38 箇所、`self.apply_structural_config(` が 28 箇所存在する。`let _ = .*bridge\.` は 26 箇所存在し、内訳は `app.rs:12`、`node_editor.rs:10`、`foley_editor.rs:2`、`chain_ui.rs:1`、`bridge.rs:1` である。さらに `can_swap_compiled_graph_in_place`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L6216-L6236)）は `EngineReconciler::diff` と独立した差分判定を保持し、`drag_start_graph_snapshot`（[app.rs](../../crates/voxid-gui/src/app.rs#L1279)）と `drag_start_config_snapshot`（[app.rs](../../crates/voxid-gui/src/app.rs#L1283)）が並存している。
- **オーバーレイとフォーカス破綻**: [app.rs](../../crates/voxid-gui/src/app.rs#L12540-L12586) は独立した bool および Option 群を重ね描画しており、`.occlude()` を持つのは `render_settings_panel`（[app.rs](../../crates/voxid-gui/src/app.rs#L14809)）のみである。モーダル背景は `rgba(0x090d16cc)` 5 箇所（`app.rs:15455, 15599`, `chain_ui.rs:442, 614, 891`、マージ済みの PR #24 の `render_restart_confirmation_modal` で 6 箇所目）と `rgba(0x0000_00aa)` または `rgba(0x000000aa)` 2 箇所（`app.rs:14812`, `foley_editor.rs:887`）に割れ、`foley-editor-overlay`（[foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs#L882-L890)）は左クリック遮断すら欠く。コンテキストメニューは 4 箇所（`app.rs:8771`, `node_editor.rs:3827, 3893, 4003`）が独立管理され、ルートのクリックと `Escape`（[app.rs](../../crates/voxid-gui/src/app.rs#L12325-L12332), [L12373-L12396](../../crates/voxid-gui/src/app.rs#L12373-L12396)）が `node_context_menu` と `edge_context_menu` を閉じない。また `is_text_input_focused`（[app.rs](../../crates/voxid-gui/src/app.rs#L4757-L4764)）は `se_search_focused` や `eq_freq_input` を含まない。
- **逆依存と重複トークン**: `node_editor.rs:27-34`、`foley_editor.rs:25-30`、`chain_ui.rs:18-21`、および `tray.rs:4` がいずれも `use crate::app::{...}` で色定数や UI ヘルパーを逆輸入している。色リテラル出現行数は、`0xRRGGBB` 形式が `app.rs:80`、`node_editor.rs:10`、`tray.rs:9`、`icons.rs:1` であり、`0xRRGGBBAA` 形式（`0x0000_00aa` のアンダースコア区切り 1 行を含む）が `app.rs:6`、`chain_ui.rs:3`、`node_editor.rs:2`、`foley_editor.rs:1` である（合計: `app.rs:86`、`node_editor.rs:12`、`tray.rs:9`、`chain_ui.rs:3`、`foley_editor.rs:1`、`icons.rs:1`）。また `consent-confirm-btn`（[app.rs](../../crates/voxid-gui/src/app.rs#L15653-L15660)）は生 `div()` と `0x991b1b` を直書きして [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) のボタン仕様を迂回している。
- **`#[cfg]` 境界とプラットフォーム問題**: `#[cfg...]` 属性は `bridge.rs` に 267 箇所、`app.rs` に 84 箇所、`main.rs` に 25 箇所存在する。`b785c3f` 時点の `#[cfg(target_os = "windows")] pub fn startup`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1080-L1124)）は `obs_warnings` 初期化が欠落し、`:1112-1115` が `WasmNoop*` 固定であり、`shutdown()` 本体（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2816-L2861)）は Unix 限定である。また [main.rs](../../crates/voxid-gui/src/main.rs#L455-L667) には 210 行超の macOS ObjC 生 FFI が混在している。
- **ソーススキャンテストと直接 import テスト**: `crates/voxid-gui/tests/` に `include_str!` または `extract_fn_body` を用いるソーススキャンテストが 17 ファイル存在する（関数本文抽出 9、パス固定スキャン 6、禁止パターンと allowlist 検査 2）。[ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) のテストは `app.rs` と `node_editor.rs` のみ走査し、[ADR 0088](0088-design-principle-uninterrupted-waveform-continuity.md) のテストは `ALLOWED_STRUCTURAL_CALLERS` の 30 項目で allowlist を検査しており（`bridge.rs` 内の `self.apply_structural_config(` 呼び出し箇所数は 28 箇所）、[ADR 0144](0144-waveform-zoom-and-node-editor-reset-button.md) および [ADR 0151](0151-unify-zoom-controls-between-waveform-and-node-editor.md) は `app.rs` 内の `pub(crate) fn render_zoom_controls(` 本体と `.cursor_pointer()` および `cx.stop_propagation()` を検査している。これとは別に、`adr0056_wcag_se_layout.rs:12-16` や `adr0075_svg_icons.rs:8-12` を含むテスト群が `voxid_gui::app::*` の定数と関数を直接 import している。
- **CLI と CI の実態**: [main.rs](../../crates/voxid-gui/src/main.rs#L17-L53) の `parse_cli_args` は `--config`（`-c`）、`--embedded`、`--allow-embedded-fallback`、および `--render-tray-preview` を解釈し、`--help` と `-h` は実装されていない。CI（[.github/workflows/ci.yml](../../.github/workflows/ci.yml#L204-L222)）の `windows-test` ジョブは PR #24 マージ以降 `cargo check -p voxid-gui --features system-tray` を実行する一方、`cargo test -p voxid-gui` は Linux の `test-gui` ジョブ（[ci.yml](../../.github/workflows/ci.yml#L113-L150)）のみで実行されている。

## 実装すること

### 1. 単方向データフローと排他 UI 状態の完全化

オーディオおよび永続設定の単一正本を `desired_config: VoxidConfig` とし、ランタイムのバイパスなど `VoxidConfig` 外の制御状態は Reducer 管理の `SessionAudioState` に分離して保持する。
これにより、`StateAction::SetMasterBypass` の無操作実装および `commit_config_with_action` 内の迂回分岐を撤廃し、`VoxidShellState` を純粋な射影ビューおよび読み取り専用テレメトリ保持構造体へ戻す。
あわせて、`VoxidApp` 上では `OverlayState::Consent(ConsentPromptState)` を同意モーダルの唯一の正本とし、互換性のために `crates/voxid/src/ui_state/mod.rs` に残る `VoxidShellState::consent_prompt` への直接書き込みと参照を廃止して単方向射影のみ（または常に `None` で未使用）とする。

さらに、`bridge.*` を直接呼んで `self.desired_config = bridge.committed_config().clone()` を手動実行していた全 38 箇所の代入を、単一ディスパッチ入口（`dispatch_action` および `dispatch_effect`）へ統合する。
`dispatch_action(&mut self, action: StateAction) -> bool` は純粋 Reducer と `bridge` 同期コミットを実行する状態変更入口であり、`dispatch_effect(&mut self, effect: BridgeEffect) -> bool` は保存、非同期処理開始、および OS 連携など `desired_config` の Reducer 遷移を伴わない副作用命令の入口である。
`GuiEngineBridge` 内部の `set_*` メソッドも `EngineReconciler::diff` 経由の適用へ収束させ、`can_swap_compiled_graph_in_place` を廃止して失敗時のサイレントロールバック漏れと `let _ = .*bridge\.`（26 箇所）を除去する。
`let _ = .*bridge\.` は原則禁止とし、戻り値が `()` でない関数で明示的に無視を許容する例外がある場合は、理由コメントとテスト内の許可リストへの登録を必須とする。

UI ローカル状態は排他性を型で表す `OverlayState`、`Option<ContextMenuState>`、および `Option<TextFocusTarget>` へ統合する。
[ADR 0174](0174-tray-daemon-status-and-restart.md) の `RestartConfirmationState`、[ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) の `QuitConfirmationState`、既存の `ConsentPromptState`、`SettingsTab`、プロファイル管理、チェーン入出力、およびフォーリーエディタはすべて `OverlayState` の排他バリアントとして扱う。
`ChainExport`、`ChainImport`、および `ChainPreview` は、重複する `open: bool` や `preview: Option<...>` フラグを除去した上で `OverlayState` の各バリアントのペイロードとして直接保持する。
ドロップダウンメニューである `ConfigProfileMenu` はモーダルバックドロップを持たないため `OverlayState` には含めず、`ContextMenuState::ConfigProfileMenu` として `ContextMenuFrame` で描画する。
また、デバイス選択ドロップダウンの `active_picker: Option<PickerKind>` は `WorkspaceUiState::active_picker` に収容し、`OverlayState` が `None` 以外の状態への遷移、ルートクリック、または `Escape` 押下で閉じる規約とする。

ただし、`RestartConfirmation` や `QuitConfirmation` のような高優先度確認モーダルは `Settings` などの既存オーバーレイを上書きする明示関数 `open_confirmation_overlay` を通じて開く。
確認モーダル表示中は他のメニューを開かず、`Escape` 押下時は確認モーダルのみを閉じて `OverlayState::None` へ戻る（直前の `Settings` などへは自動復帰しない）。

終了経路は [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) の `QuitRequestSource` および `QuitTargetMode` を共通の `quit_controller` モジュールで管理する。
これにより、`on_app_quit` と `impl Drop for VoxidApp` でも `AttachedClient` 時に OS 出力ミュートを解除しない不変条件を統一する。

ライフサイクル配線では、`render()` 内の初回フラグによるウィンドウコールバック登録を `attach_window(&mut self, window, cx)` へ分離する。
これにより、`render()` を副作用のないビュー射影とする。

ドラッグ操作では、旧 `drag_start_graph_snapshot` を廃止して `InteractionState`（および `drag_start_config_snapshot`）へ統一する。
ノード移動中はプレビューオフセットのみを更新し、`mouse_up` で `StateAction::SetGraph` を 1 回コミットする。

### 2. モジュール分割計画（`crates/voxid-gui/src/`）

依存方向を `main` → `app` → `features` → `ui` および `app` → `bridge` → `platform` の一方向に固定するため、モジュールを以下の構成へ段階的に分割する。

```text
crates/voxid-gui/src/
  lib.rs
  main.rs                 # CLI 引数解析と起動配線のみ
  ui/
    mod.rs                # 共通再エクスポート
    tokens.rs             # 色、サイズ、余白、タイポグラフィ、角丸、WCAG 定数
    accessibility.rs      # InteractiveButtonKind, button_target_spec, wcag_*
    icons.rs              # 既存 icons.rs を移動（ADR 0075）
    primitives.rs         # PanelCard, SectionHeader, Divider, Badge, EmptyStateCard, MonospaceReadout
    controls.rs           # Button(ButtonVariant), IconButton, ButtonWithIcon, SmallToggle, OnOffToggle, ZoomControls(ADR 0151), SearchBox, LabeledSliderRow
    overlay.rs            # ModalFrame(.occlude()+全イベント遮断), ConfirmDialogFrame, ContextMenuFrame, ToastBanner, TooltipCard
    catalog.rs            # CatalogEntry, UiCatalog, UiCatalogView, カタログ描画と契約検証データ
  app/
    mod.rs                # VoxidApp 骨格と Render 実装
    state.rs              # WorkspaceUiState, OverlayState, ContextMenuState, TextFocusTarget, FormDrafts, InteractionState, AsyncOpsState, LayoutBoundsCache
    actions.rs            # state_actions.rs 統合と拡張（Reducer と BridgeEffect）
    quit_controller.rs    # ADR 0175 の QuitGuardReason / resolve_quit_target_mode / execute_quit
    lifecycle.rs          # attach_window, tick_ui, poll_* 集約
    tray_controller.rs    # tray_status_inputs, dispatch_tray_action（ADR 0164 / 0174 / 0175）
    views/                # top_bar, sidebar, center_pane, right_pane, bottom_deck, eq_panel, settings, feature アダプタ
  features/
    node_editor/          # 既存 node_editor.rs を layout, geometry, interaction, render, components, tests へ分割
    foley_editor/         # 既存 foley_editor.rs を session, render, components へ分割
    chain_ui/             # 既存 chain_ui.rs を state, modal, components へ分割
  bridge/
    mod.rs                # GuiEngineBridge Facade と EngineReconciler::diff 統一 commit
    config_store.rs       # 読込、保存、デバウンス、watch
    ipc.rs                # engine.sock, PersistentIpcClient, LocalBridge, バイナリ同期
    obs.rs                # OBS WebSocket 連携
    audio_io.rs           # AudioEngineRuntime, IO driver, buffer switch, SHM telemetry
    profiles.rs           # VoiceProfile / ConfigProfile 管理
    assets.rs             # カタログ、アセットスキャン、インポート、録音、FOLEY 保存
    platform/
      mod.rs              # BridgePlatformAdapter トレイト
      unix.rs             # Unix / macOS / Linux 実装
      windows.rs          # Windows 実装
      wasm.rs             # WASM 実装
  platform/
    macos_dock.rs         # main.rs から分離した Dock アイコン設定 FFI
  tray.rs                 # app.rs 依存を ui::tokens へ切り替え
  tray_native.rs
  web_bridge.rs
  tooltip.rs
  cpu_usage.rs
```

`tray.rs`、`features/node_editor/`、`features/foley_editor/`、および `features/chain_ui/` からは `use crate::app::{...}` を完全に除去し、`ui::tokens` や `ui::controls` などの下位モジュールのみを参照させる。
特に、`node_editor.rs:1832`、`foley_editor.rs:510`、および `chain_ui.rs:101` にある `impl VoxidApp` ブロックと `use crate::app::VoxidApp` は、各 feature 内の描画および操作ロジックを自由関数または専用ステート構造体（必要な状態スライスとコールバックを受け取る形）へ切り出して解消する。
`VoxidApp` と `features/` の接続は `app/views/` 側の薄い `impl VoxidApp` アダプタに限定し、イベント配線とディスパッチ接続のみを担わせる。

段階的移行の間、`app.rs` と `bridge.rs` は既存 `pub` API の Facade および `pub use` 再エクスポート層として機能させる。
これにより、分割 PR ごとに外部呼び出し元や既存テストを破壊せずに移行できる。

### 3. UI パーツカタログの設計

UI パーツを以下の 5 層に分類して `crates/voxid-gui/src/ui/` にカタログ化する。

| 層 | 配置 | 収録パーツ例 |
| --- | --- | --- |
| Tokens | `ui/tokens.rs` | `BG_*`, `BORDER_*`, `TEXT_*`, `ACCENT_*`, `BACKDROP_MODAL` (`0x090d_16cc`), `SPACE_*`, `FONT_SIZE_*`, `RADIUS_*`, `ICON_SIZE_*` |
| Primitives | `ui/primitives.rs` | `PanelCard`, `SectionHeader`, `Divider`, `Badge`, `EmptyStateCard`, `MonospaceReadout` |
| Controls | `ui/controls.rs` | `Button`（`Primary` / `Secondary` / `Danger` / `Ghost`）, `IconButton`, `ButtonWithIcon`, `SmallToggle`, `OnOffToggle`, `ZoomControls`, `SearchBox`, `LabeledSliderRow` |
| Overlays | `ui/overlay.rs` | `ModalFrame`, `ConfirmDialogFrame`（2 択および 3 択対応）, `ContextMenuFrame`, `ToastBanner`, `TooltipCard` |
| Domain Parts | `features/*/components.rs` | `ChannelRow`, `MeterPair`, `NodeHeader`, `EqCurveView`, `ChainPreviewTable` |

全モーダルは `ModalFrame` 経由で構築することを強制し、`.occlude()`、`rgba(BACKDROP_MODAL)`（`0x090d_16cc`）、ならびに左、右、および中ボタンの `mouse_down`、`mouse_up`、`mouse_move`、`on_scroll` における `stop_propagation()` を共通適用する。
これにより、既存の `rgba(0x0000_00aa)` および `rgba(0x000000aa)` の 2 箇所を廃止してバックドロップ色を統一する。
特に `consent-confirm-btn` のような生 `div()` による Danger ボタンを廃止し、`ButtonVariant::Danger` で [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の最小ターゲットサイズ（24×24 px、主要操作高さ 28 px）と WCAG AA コントラスト比 4.5:1 以上を保証する。
確認ダイアログは `ConfirmDialogFrame` で 2 択（`Consent`、`RestartConfirmation`、`StopEngine` 用 `QuitConfirmation`）と 3 択（`DetachKeepDaemon` 用 `QuitConfirmation`）を同一レイアウトとボタン規約で描画する。

さらに、実コード上でパーツと全状態を一覧確認できるカタログビュー `UiCatalogView` を `ui/catalog.rs` に実装する。
`UiCatalogView` は `--catalog` CLI フラグ（`feature = "native-window"` ビルド）で単独起動できるほか、`#[gpui::test]` 内から描画して全登録エントリの境界サイズ、オーバーラップ、および `debug_selector` 存在を検証できる。
各 `CatalogEntry` はパーツ ID、層、状態ラベル（`Default`, `Active`, `Disabled`, `Danger`, `Warning`, `LongText`, `Narrow`）、WCAG ペア（前景色と背景色トークン）、最小ターゲット種別、および描画定義を持ち、`UiCatalog` のテストが全トークンと全コントロールを網羅検査する。

### 4. CLI の呼び出しとヘルプ

`voxid-gui` に以下の `--catalog` フラグを追加する（`feature = "native-window"` ビルド時のみ有効）。

```text
voxid-gui --catalog
```

`--catalog` は既存フラグ（`--config` / `-c`、`--embedded`、`--allow-embedded-fallback`、および `--render-tray-preview`）と排他とする。
これらと同時に指定された場合や、`native-window` feature が無効なビルドで `--catalog` が指定された場合は、エラーメッセージを標準エラー出力へ出して非 0 終了する。
現行の `parse_cli_args`（[main.rs](../../crates/voxid-gui/src/main.rs#L17-L53)）には `--help` および `-h` が存在しないため、本 ADR のフェーズ 3 で `--catalog` とあわせて `--help` / `-h` を追加し、全フラグの構文と排他規則を標準出力へ表示して終了コード 0 で返す。

### 5. `#[cfg]` 境界の整理

プラットフォームおよび feature 差異は `bridge/platform/{unix,windows,wasm}.rs`、`platform/macos_dock.rs`、および `main.rs` の配線層に閉じ込め、UI 層および状態 Reducer 層には `target_os` や `target_family = "wasm"` 分岐を原則置かない。
`GuiEngineBridge` の共通フィールドは `BridgeCore` へ抽出し、Unix、Windows、および WASM で別々の構造体リテラルを書かずに `BridgeCore::new(config, platform_adapter)` で初期化する。
これにより、Windows `startup` での `obs_warnings` 初期化漏れや `shutdown()` 無操作化のような片側漏れをコンパイル時に防ぐ。

`system-tray` と `native-window` の feature 分岐も、型定義と状態遷移（`tray.rs`、`quit_controller.rs`）を常にコンパイルされる純粋層に置き、OS ネイティブ呼び出しのみを `tray_native.rs` と `main.rs` に限定する。
あわせて、移行完了後に `app.rs` と `bridge.rs` に広く付与された `allow(dead_code)` の範囲を縮小する。

### 6. 既存 17 個のソーススキャンテストと直接 import テストとの共存戦略

リファクタリングの各フェーズで既存テストを赤にせず進めるため、17 個のソーススキャンテスト（`include_str!` または `extract_fn_body` 使用）を以下の 3 区分で扱う。

| 区分 | 対象テスト（件数） | 移行中の扱い | 最終形（フェーズ 6〜7） |
| --- | --- | --- | --- |
| 関数本文抽出 | `adr0034`, `adr0040`, `adr0048`, `adr0057`, `adr0068`, `adr0071`, `adr0073`, `adr0082`, `adr0096`（9） | `app.rs` に `fn render_<x>` の薄い委譲関数を保持 | 既存 ADR の不変条件を維持した GPUI 境界テストおよび振る舞いテストへ置換 |
| パス固定スキャン | `adr0035`, `adr0047`, `adr0053`, `adr0097`, `adr0144`, `adr0151`（6） | `render_zoom_controls` 本体はフェーズ 2 では `app.rs` に残し、移設時（フェーズ 6）に同一 PR で `adr0144` と `adr0151` の検査先を追従 | `ui/controls.rs` などを検査する振る舞いテストへ整理 |
| 禁止パターンと allowlist | `adr0075`（禁止記号）、`adr0088`（`ALLOWED_STRUCTURAL_CALLERS` 30 項目、`self.apply_structural_config(` 28 箇所）（2） | `adr0075` の検査対象を `ui/`, `app/`, `features/`（移行中は `app.rs`, `node_editor.rs`, `chain_ui.rs`, `foley_editor.rs`, `ui/`）の非テストコードへ拡大。`adr0088` は `bridge.rs` 分割前に単一 `commit` 化を完了 | `adr0088` は `structural_graph_swap_count()` などの実行時不変条件テストへ置換 |

ソーススキャンテストとは別に、`voxid_gui::app` から定数やヘルパーを直接 import するテスト群（`adr0056_wcag_se_layout.rs`、`adr0075_svg_icons.rs` など）が存在する。
これらは移行中、`app.rs` に `pub use crate::ui::tokens::*;` などの互換再エクスポートを残して無変更で通過させ、フェーズ 7 で `voxid_gui::ui::*` へ切り替える（または必要な公開再エクスポートを最小維持する）。

### 7. 非破壊の段階的移行計画（小さな PR 単位）

各フェーズは単独でビルド、全テスト通過、およびマージ可能とし、先行 PR の振る舞い変更と構造移動を混ぜない。

| フェーズ | 主な変更 | 受けいれおよび確認条件 | 主なリスクと対策 |
| --- | --- | --- | --- |
| 1. 境界補修と基盤整合 | Windows `startup` の `obs_warnings` 補完、`shutdown()` の Windows 対応、`BridgeCore` と `BridgePlatformAdapter` の導入、`on_app_quit` と `Drop` の `RuntimeMode` ガード | Unix / WASM / Windows（CI）の全ジョブ通過、`AttachedClient` 終了で OS ミュート維持 | Windows 実機未検証時は CI `cargo check` と単体テストで検証 |
| 2. UI 基盤とオーバーレイ統一 | `ui/{tokens,accessibility,icons,primitives,controls,overlay}.rs` 抽出、`app.rs` から `pub use` 再エクスポート、全モーダルを `ModalFrame` 化（[ADR 0174](0174-tray-daemon-status-and-restart.md) および [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) モーダル含む）、`ButtonVariant::Danger` 導入（`render_zoom_controls` 本体は `app.rs` に維持） | 既存 17 ソーススキャンテスト無変更で全通過、`consent-confirm-btn` と全モーダルが `.occlude()` と最小寸法を満たす | 既存 `debug_selector` と視覚スタイルの微差は `#[gpui::test]` 境界検証で抑止 |
| 3. カタログ、CLI ヘルプ、および逆依存解消 | `ui/catalog.rs` と `--catalog` および `--help` の追加、カタログ契約テスト実装、`node_editor`、`foley_editor`、`chain_ui`、`tray` の `crate::app` 逆輸入を除去 | `cargo test -p voxid-gui` で全カタログ項目の WCAG、寸法、アイコン、および描画通過、`rg "use crate::app::" crates/voxid-gui/src/` が 0 件 | 新規 `ui/` に禁止記号が混入しないよう `adr0075` 走査対象を同時に拡大 |
| 4. `VoxidApp` 状態再構築 | `OverlayState`、`ContextMenuState`（`ConfigProfileMenu` を含む）、`TextFocusTarget`、`WorkspaceUiState::active_picker`、`FormDrafts`、`InteractionState`、`AsyncOpsState`、`LayoutBoundsCache` へ分割、`attach_window` で `render()` 副作用分離、`Escape` 優先順統一、`VoxidShellState::consent_prompt` 正本統一 | 排他状態テスト通過、コンテキストメニュー同時表示ゼロ、テキスト編集中 `Delete` 誤発火ゼロ | 公開テストフックとの整合は暫定アクセサで吸収 |
| 5. 単方向データフロー完全化 | `SetMasterBypass` の Reducer 統合（`reduce_with_session`）、38 箇所の `desired_config` 手動代入と `bridge.*` 直呼び出しを `dispatch_action` / `dispatch_effect` 化、`drag_start_graph_snapshot` と `can_swap_compiled_graph_in_place` 廃止、`let _ = .*bridge\.` 解消 | [ADR 0158](0158-declarative-state-reconciler-architecture.md) テストおよび新規回帰テスト通過、`self.desired_config =` 直接代入が `app/actions.rs` 以外 0 件 | 大量メソッド置換は機能ドメイン別（Mixer, Graph, Settings, Profiles, Assets）にサブ PR 分割 |
| 6. 巨大ファイル分割とテスト置換 | `bridge/`, `app/`, `features/{node_editor,foley_editor,chain_ui}/`, `platform/macos_dock.rs` へ分割、`render_zoom_controls` 本体を `ui/controls.rs` へ移設して同一 PR で `adr0144` と `adr0151` を追従、`adr0088` などソーススキャンテストを振る舞いテストへ段階移行 | 単一非テスト `.rs` ファイルが概ね 1,500 行以下、全既存機能テスト通過 | `git mv` ではなく分割関数単位で切り出し差分レビュー性を維持 |
| 7. クリーンアップ | `undo_graph`（`self.undo_config()` の別名）および `redo_graph`（`self.redo_config()` の別名）、暫定互換 re-export、過剰な `allow(dead_code)` の削減、`docs/specifications.md` 更新 | `cargo clippy --workspace --all-targets` および全ターゲット CI 通過 | 外部テストが参照する定数は必要に応じて公開維持 |

## 実装しないこと

- 既存機能の削除、UI の視覚デザイン刷新、および要素 ID や `debug_selector` の後方非互換な一括リネーム。
- `crates/voxid-gui/src/` 外のオーディオ DSP アルゴリズムや IPC バイナリプロトコル仕様（[ADR 0166](0166-binary-ipc-and-live-diff-commit.md)）の変更。
- 外部 UI フレームワークや Storybook などの Node.js ツールチェーンの追加（カタログは既存の GPUI 上に構築する）。
- [ADR 0174](0174-tray-daemon-status-and-restart.md) の再起動確認ロジックや [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) の `Cmd+Q` および `QuitGuardReason` 仕様そのものの再定義（本 ADR はそれらの収容先構造と共通部品のみを規定する）。
- `crates/voxid/src/ui_state/mod.rs` の `VoxidShellState::consent_prompt` フィールド自体の削除（`voxid` クレート API 互換性を維持し、GUI 側の参照と書き込みのみを廃止する）。

## 型とデータ構造

`crates/voxid-gui/src/ui/`、`app/state.rs`、`app/actions.rs`、および `bridge/platform/mod.rs` に導入する主要型と関数を以下に示す。
`InteractiveButtonKind` は既存の 5 バリアント（`SmallToggle`, `SmallIconToggle`, `PillButton`, `SePadButton`, `NodeCardToggle`、[app.rs](../../crates/voxid-gui/src/app.rs#L568-L574)）をそのまま `ui/accessibility.rs` へ移設し、新規バリアントは追加しない。
`WindowBoundsConfig` は既存の `voxid::config::WindowBoundsConfig` を参照する。

```rust
// crates/voxid-gui/src/ui/tokens.rs
pub const BACKDROP_MODAL: u32 = 0x090d_16cc;

// crates/voxid-gui/src/ui/controls.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Danger,
    Ghost,
}

// crates/voxid-gui/src/ui/overlay.rs
pub struct ModalFrameSpec {
    pub backdrop_id: &'static str,
    pub card_id: &'static str,
    pub width_px: f32,
    pub max_height_px: Option<f32>,
    pub border_color: u32,
}

// crates/voxid-gui/src/ui/catalog.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogLayer {
    Tokens,
    Primitives,
    Controls,
    Overlays,
    DomainParts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContrastPair {
    pub name: &'static str,
    pub fg_rgb: u32,
    pub bg_rgb: u32,
}

pub struct CatalogEntry {
    pub id: &'static str,
    pub layer: CatalogLayer,
    pub title: &'static str,
    pub states: &'static [&'static str],
    pub contrast_pairs: &'static [ContrastPair],
    pub min_target: Option<InteractiveButtonKind>,
}

pub struct UiCatalog {
    pub entries: &'static [CatalogEntry],
}

pub struct UiCatalogView {
    pub catalog: UiCatalog,
    pub selected_state: &'static str,
}

// crates/voxid-gui/src/app/state.rs
pub struct WorkspaceUiState {
    pub overlay: OverlayState,
    pub context_menu: Option<ContextMenuState>,
    pub text_focus: Option<TextFocusTarget>,
    pub active_picker: Option<PickerKind>,
}

#[derive(Debug, Clone)]
pub enum OverlayState {
    None,
    Settings { tab: SettingsTab },
    ConfigProfileManage,
    ChainExport(ChainExportDialogState),   // open フラグなし
    ChainImport(ChainImportDialogState),   // open フラグなし
    ChainPreview(ChainImportPreviewState), // preview Option ラッパーなし
    FoleyEditor,
    Consent(ConsentPromptState),           // VoxidShellState::consent_prompt より優先する正本
    RestartConfirmation(RestartConfirmationState), // ADR 0174
    QuitConfirmation(QuitConfirmationState),       // ADR 0175
}

#[derive(Debug, Clone)]
pub enum ContextMenuState {
    ConfigProfileMenu,
    Channel { id: ChannelId, x: f32, y: f32 },
    Node { node_id: String, x: f32, y: f32 },
    Edge { from: GraphPortRef, to: GraphPortRef, x: f32, y: f32 },
    Group { group_id: String, x: f32, y: f32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextFocusTarget {
    InlineRename,
    ProfileRename,
    StageRename,
    GroupRename,
    SeSearch,
    EqFreqInput,
    AssetTextField(AssetTextField),
    PickerSearch,
    ChainDialogField,
    ConfigProfileField,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionAudioState {
    pub master_bypass: bool,
}

// crates/voxid-gui/src/app/actions.rs
pub fn reduce_with_session(
    config: &VoxidConfig,
    session: &SessionAudioState,
    action: StateAction,
) -> Result<(VoxidConfig, SessionAudioState), StateActionError>;

pub enum BridgeEffect {
    FlushPendingSave,
    StartDaemonRestart,
    ReloadConfigFromDisk,
    // その他、desired_config の Reducer 遷移を伴わない副作用命令
}

// crates/voxid-gui/src/bridge/platform/mod.rs
pub struct BridgeCore {
    pub mode: RuntimeMode,
    pub daemon_lifecycle_state: crate::tray::DaemonLifecycleState,
    pub config_path: PathBuf,
    pub config: VoxidConfig,
    pub pending_save: bool,
    pub config_save_count: u64,
    pub last_written_toml: Option<String>,
    pub shut_down: bool,
    pub obs_warnings: Vec<String>,
    pub runtime: Option<AudioEngineRuntime>,
}

pub trait BridgePlatformAdapter {
    fn shutdown(&mut self, core: &mut BridgeCore) -> Result<(), EngineError>;
    fn set_window_bounds(
        &mut self,
        core: &mut BridgeCore,
        bounds: voxid::config::WindowBoundsConfig,
    );
    fn poll_background(&mut self, core: &mut BridgeCore) -> bool;
}
```

## 不変条件

- `I1`: `VoxidApp` の描画中に同時に開けるモーダルまたはパネルは `OverlayState` の単一バリアント高々 1 個であり、コンテキストメニュー（`ConfigProfileMenu` を含む）も `ContextMenuState` の高々 1 個である。
- `I2`: `OverlayState` のすべての非 `None` バリアント（`Settings`, `ConfigProfileManage`, `ChainExport`, `ChainImport`, `ChainPreview`, `FoleyEditor`, `Consent`, `RestartConfirmation`, `QuitConfirmation`）は `ModalFrame` 経由で構築され、`.occlude()`、`rgba(BACKDROP_MODAL)`、およびポインタとスクロールイベントの伝播抑止を持つ。`ContextMenuState` の全バリアント（`ConfigProfileMenu` を含む）は `ContextMenuFrame` 経由で描画される。
- `I3`: `TextFocusTarget` が `Some(_)` の間は、ルート `on_key_down` の `Delete` または `Backspace` によるグラフ削除および `Cmd/Ctrl+Z` による設定 Undo / Redo を発火させず、ただし [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) の `Cmd+Q` と [ADR 0052](0052-os-standard-settings-shortcut.md) の設定ショートカットは優先受理する。
- `I4`: `StateAction` で表現されるすべての設定変更（`SetMasterBypass` を含む）は `dispatch_action` を経由して `desired_config` または `SessionAudioState` と `bridge` を同期更新し、失敗時は双方を直前の状態へ巻き戻してエラーを `last_error` に記録する。また、理由コメントと許可リスト登録のない未承認の `let _ = .*bridge\.` は 0 件である。
- `I5`: 依存方向は一方向であり、`ui/`、`tray.rs`、`features/node_editor/`、`features/foley_editor/`、および `features/chain_ui/` は `crate::app` を import しない。
- `I6`: `UiCatalog` に登録された全 `CatalogEntry` の `contrast_pairs` は WCAG AA（`>= 4.5`）を満たし、`min_target` を持つコントロールは [ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) の最小ターゲットサイズ（幅および高さ `>= 24.0` px、主要操作高さ `>= 28.0` px）を満たす。さらに、`crates/voxid-gui/src/{ui,app,features}/`（移行中は `app.rs`, `node_editor.rs`, `chain_ui.rs`, `foley_editor.rs`, `ui/`）の全非テストソースで [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) の禁止記号が 0 件である。
- `I7`: `BridgeCore` の初期化は単一コンストラクタで行われ、Unix、Windows、および WASM の全プラットフォーム構成において未初期化フィールドが発生せず、`shutdown()` が未保存設定フラッシュと稼働ランタイム停止（`AttachedClient` 時はデーモン維持）を必ず実行する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Settings` 表示中に `QuitConfirmation` または `RestartConfirmation` を要求し、`Escape` を押下 | `OverlayState` が確認バリアントへ上書き遷移し（同時表示 1 件）、`Escape` で `OverlayState::None` へ戻る | `I1, I2` |
| `ConfigProfileMenu` または `Channel` メニュー表示中に `Node` / `Edge` / `Group` メニューを開き、ルートをクリックまたは `Escape` | 既存メニューは閉じられ常に最大 1 件のみ表示され、ルート操作で `None` になる | `I1, I2` |
| 任意モーダル表示中に背面要素座標へ左、右、中クリックおよびスクロールを送信 | `.occlude()` と `stop_propagation()` により背面ハンドラは 0 回発火 | `I2` |
| `SeSearch`, `EqFreqInput`, `ChainDialogField` 編集中に `Delete`、`Cmd/Ctrl+Z`、`Cmd+Q` を入力 | ノード削除と Undo は発火せず、macOS の `Cmd+Q` は `QuitController` へ届く | `I3` |
| `SetMasterBypass`、ノード移動確定、および失敗を返すモック `bridge` へのコミット | 成功時は UI と `bridge` が一致し、失敗時は直前状態に復元され `last_error` が非 `None`、未承認 `let _ = .*bridge\.` が 0 件 | `I4` |
| `crates/voxid-gui/src/` の `ui/`, `tray.rs`, `features/` 全ファイル | `use crate::app::` の一致件数が 0 件 | `I5` |
| `CatalogEntry` 全件（空でない集合）と `ui/`, `app/`, `features/`（移行中は `app.rs`, `node_editor.rs`, `chain_ui.rs`, `foley_editor.rs`, `ui/`）全非テストソース | 全コントラスト比 `>= 4.5`、全最小ターゲット基準充足、禁止アイコン記号 0 件 | `I6` |
| Unix / Windows / WASM の各構成での `BridgeCore::new` と `shutdown()` | コンパイル成功、`EmbeddedInGui` は停止と保存、`AttachedClient` は保存と OS ミュート維持 | `I7` |

## 受けいれ条件

- `A1`（自動テスト）: `OverlayState` と `ContextMenuState`（`ConfigProfileMenu` を含む）の排他遷移、高優先度確認モーダルの上書き後に `Escape` で `OverlayState::None` へ戻る動作、および全モーダルでの背面イベント遮断が自動テストで通る。
- `A2`（自動テスト）: 全 `TextFocusTarget` 入力中に `Delete`、`Backspace`、および `Cmd+Z` が誤発火せず、`Cmd+Q` が機能することが自動テストで通る。
- `A3`（自動テスト）: `SetMasterBypass` を含む全 `StateAction` が `dispatch_action` を経由し、`bridge` 失敗時のロールバックと `last_error` 記録、`mouse_up` 時の 1 回コミット、および `app/actions.rs` 以外での `self.desired_config =` 直代入除去がテストで検証される。
- `A4`（自動テスト）: `UiCatalog` の全エントリの WCAG コントラスト比、最小ターゲットサイズ、および描画境界チェック、ならびに `crates/voxid-gui/src/{ui,app,features}/`（移行中は `app.rs`, `node_editor.rs`, `chain_ui.rs`, `foley_editor.rs`, `ui/`）の非テストソースにおける [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) 禁止記号 0 件検査が通る。
- `A5`（自動テスト）: `use crate::app::` 逆依存が `ui/`, `tray.rs`, `features/` で 0 件であり、理由コメントと許可リスト登録のない未承認 `let _ = .*bridge\.` が 0 件であることを静的検査で確認できる。
- `A6`（自動テスト / CI）: ターゲット別の構成で以下が通る。
  - Linux（CI `test-gui` および `lint`）: `cargo test -p voxid-gui -- --test-threads=1`（`default`）および `cargo clippy --workspace --all-targets -- -D warnings`。
  - macOS（ローカル検証）: `cargo test -p voxid-gui --features native-window,system-tray`。
  - Windows（CI `windows-test`）: `cargo check -p voxid-gui --features system-tray`（PR #24 マージ済みで CI 導入済み。`cargo test -p voxid-gui` は現在 Linux のみで実行し、Windows での GUI テスト実行は別課題とする）。
  - `wasm32-unknown-unknown`（CI `wasm-web`）: `default` feature のみでの `trunk build --release`（`native-window` と `system-tray` は OS ネイティブ依存のため除外）。
- `A7`（実機確認）: `cargo run -p voxid-gui --features native-window -- --catalog` で UI パーツカタログウィンドウを起動し、全 5 層の各状態（Default / Active / Disabled / Danger / Warning / LongText / Narrow）と 2 択および 3 択確認モーダルに崩れや貫通がないことを目視確認する。

## テスト設計

テスト名はリポジトリのテスト命名規則に従い `adr0178_i<N>_<内容>` または `adr0178_a<N>_<内容>` とする。

- `crates/voxid-gui/tests/adr0178_overlay_and_focus.rs`:
  - `adr0178_i1_a1_overlay_and_context_menu_are_exclusive`: 全モーダルと全 5 コンテキストメニュー（`ConfigProfileMenu` を含む）の排他遷移、および `Escape` 優先順（確認モーダル > メニュー > インライン編集 > 一般モーダル）を検証し、確認モーダル上書き後の `Escape` が `OverlayState::None` へ戻ることを確認する。
  - `adr0178_i2_a1_modal_frame_occludes_and_blocks_all_events`: 全モーダルバックドロップ上で左、右、中クリック、`mouse_up`、`mouse_move`、および `scroll` が背面に貫通しないことを `#[gpui::test]` で検証する。
  - `adr0178_i3_a2_text_focus_blocks_delete_and_undo_allows_cmd_q`: 全 `TextFocusTarget` 状態でキーイベントを流し、誤削除と誤 Undo が起きず `Cmd+Q` のみ受理されることを検証する。
- `crates/voxid-gui/tests/adr0178_unidirectional_dataflow.rs`:
  - `adr0178_i4_a3_master_bypass_and_actions_rollback_on_bridge_error`: `SetMasterBypass`、ミキサー操作、およびノードドラッグ確定が `dispatch_action`（`reduce_with_session`）を通過し、エラー返却時に UI と `bridge` が直前状態へ巻き戻って `last_error` が設定されることを検証する。
  - `adr0178_i4_a3_node_drag_preview_commits_once_on_mouse_up`: ドラッグ中は `bridge` 構造や位置更新を呼ばず `mouse_up` で 1 度だけ `StateAction::SetGraph` がコミットされることを検証する。
  - `adr0178_i4_a3_no_direct_desired_config_assignment`: `app/actions.rs` 以外に `self.desired_config =` の直接代入が無いことを静的検査で検証する。
- `crates/voxid-gui/tests/adr0178_ui_catalog.rs`:
  - `adr0178_i6_a4_catalog_entries_meet_wcag_and_target_size`: `UiCatalog` 全登録エントリのコントラスト比 `>= 4.5` と最小ターゲットサイズを検証し、`UiCatalogView` の描画境界に欠落がないことを `#[gpui::test]` で検証する。
  - `adr0178_i4_i5_a5_no_reverse_app_imports_and_no_swallowed_bridge_errors`: `ui/`, `tray.rs`, `features/` に `use crate::app::` が無いこと、および理由コメントと許可リスト登録のない未承認 `let _ = .*bridge\.` が無いことを検証する。
- `crates/voxid-gui/tests/adr0178_bridge_platform_core.rs`:
  - `adr0178_i7_a6_bridge_core_shutdown_semantics`: `EmbeddedInGui` と `AttachedClient` それぞれの `shutdown()` がフラッシュと適切な停止および OS ミュート維持を行うことを検証する。
- 既存テストの拡張と置換:
  - `adr0075_svg_icons.rs`: 検査対象を `crates/voxid-gui/src/{ui,app,features}/`（移行中は `app.rs`, `node_editor.rs`, `chain_ui.rs`, `foley_editor.rs`, `ui/`）の非テストソースへ統一拡大する（`I6, A4`）。
  - `adr0088_waveform_continuity.rs`: `bridge/` 分割フェーズ（フェーズ 6）で `ALLOWED_STRUCTURAL_CALLERS`（30 項目）の文字列 allowlist を実行時の `structural_graph_swap_count()` 検証へ置換する。
- 手動確認（`A7`）:
  1. `cargo run -p voxid-gui --features native-window -- --catalog` を起動する。
  2. Tokens、Primitives、Controls、Overlays、および Domain Parts の各セクションと 2 択および 3 択の `ConfirmDialogFrame` を順に表示する。
  3. 狭幅（`960x640` 相当）と標準幅（`1360x860` 相当）で折り返し、はみ出し、文字切れ、およびクリック貫通が無いことを確認する。

## トレードオフ

- **一括書き直しではなく 7 フェーズの段階移行**: 一括分割の方が最終差分は短いが、40,719 行、17 個のソーススキャンテスト、および [ADR 0174](0174-tray-daemon-status-and-restart.md) や [ADR 0175](0175-macos-cmd-q-and-quit-confirmation.md) との衝突リスクが高い。互換 re-export と Facade を挟む段階移行により、各 PR を小さく保ちながら常時 CI 緑を維持できる。
- **`OverlayState` の単一排他 enum 化**: `Settings` を開いたまま背後に `QuitConfirmation` を透過表示する多段スタック表現はできなくなり、確認モーダル上書き後の `Escape` では `OverlayState::None` へ戻る。しかし、現行要件で複数モーダルの同時操作や直前モーダルへの自動復帰は不要であり、単一排他 enum にする方が状態数と `Escape` バグを確実に減らせる。
- **カタログを GPUI 内部ビューとして実装**: Web ベースのカタログツールに比べるとブラウザ共有はしづらいが、実際の GPUI レイアウトエンジン、トークン、および SVG 描画パイプラインをそのまま検証できるため、見た目と実装の乖離が発生しない。

## 参考文献

- [ADR 0052: OS 標準のキーボードショートカットによる管理画面の開閉](0052-os-standard-settings-shortcut.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0075: デザイン原則: アイコンを文字や Unicode 記号で代替せず SVG ベクターアイコンで描画する](0075-design-principle-svg-icons-no-text-fallback.md)
- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0144: 波形ペインの水平ズーム操作とノードエディタの 100% リセットボタンの明示化](0144-waveform-zoom-and-node-editor-reset-button.md)
- [ADR 0151: 波形ツールバーとノードエディタのズーム操作 UI の統一](0151-unify-zoom-controls-between-waveform-and-node-editor.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [ADR 0164: クロスプラットフォームのメニューバーとシステムトレイによる状態表示とバイパス切替](0164-system-tray-menubar-status-and-bypass.md)
- [ADR 0166: バイナリ IPC フレーミングと差分ライブコミットの導入](0166-binary-ipc-and-live-diff-commit.md)
- [ADR 0174: メニューバーとシステムトレイへの常駐デーモン状態表示と再起動操作の追加](0174-tray-daemon-status-and-restart.md)
- [ADR 0175: macOS の Cmd+Q 終了対応と録音中および送出中の確認ダイアログ](0175-macos-cmd-q-and-quit-confirmation.md)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs)
- [crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs)
- [crates/voxid-gui/src/chain_ui.rs](../../crates/voxid-gui/src/chain_ui.rs)
- [crates/voxid-gui/src/foley_editor.rs](../../crates/voxid-gui/src/foley_editor.rs)
- [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs)
- [crates/voxid-gui/src/tray.rs](../../crates/voxid-gui/src/tray.rs)
- [crates/voxid-gui/src/tray_native.rs](../../crates/voxid-gui/src/tray_native.rs)
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
