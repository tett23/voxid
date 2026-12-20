# ADR 0221: 仮想 I/O の OS 側向き表記統一とペア追加動線

Status: proposed {"depends":["docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md"]}

## 文脈

Voxid の仮想オーディオデバイスは、入力と出力で独立した片方向モデルを採用している。
Voxid 上の `Virtual Input`（`InputSourceKind::Virtual`）は外部アプリケーションからの再生音を受け取るため OS 側では出力（再生先またはスピーカー）として露出する。
一方、Voxid 上の `Virtual Output`（`OutputTargetKind::Virtual`）は混合後の音声を配信アプリや録音アプリへ供給するため OS 側では入力（録音ソースまたはマイク）として露出する。

しかし、現在の GUI 表記にはこの方向の反転が明示されていない。
ピッカーでは `"Virtual Input"` と `"Virtual Output"` だけが表示され、インスペクタでは選択中の出力が物理デバイスであっても `"Virtual Output"` と表示される一方、仮想入力は単なる `"Input"` と表示される。
さらに、配信環境を初めて構築する利用者が送信先と受信先の仮想デバイスを揃えるには、`+ Input` と `+ Output` のピッカーを個別に 2 回開いて別々に追加する必要がある。

この混乱を解消する別案として、VB-Cable のような単一デュプレックス仮想デバイスへ統合する案も考えられる。
しかし、Voxid は多入力かつ多出力の分離構成を前提にバックエンドとミキサーを設計しており、既存ユーザーも入力専用デバイスと出力専用デバイスを個別に組み合わせて運用している。
したがって本 ADR では、片方向モデルをそのまま維持したうえで、UI 上の OS 側向き表記の統一と、分離した 2 デバイスを 1 操作で追加するペア追加動線を定める。

## 調査した事項

`main`（コミット `e282611`）のソースコード、関連 ADR、およびテストを調査し、以下の事実を確認した。

### 1. OS バックエンドにおける仮想デバイスの片方向モデル

macOS HAL ドライバと Linux PipeWire バックエンドは、いずれも Voxid 側の入力と出力を OS 側の逆向きエンドポイントとして公開している。

- **macOS HAL (`crates/voxid-hal-driver/src/macos.rs:1357-1365`)**: `device_stream_direction_scope` は、入力スロット（`slot < SHM_ARENA_INPUT_SLOTS`）の Voxid `Virtual Input` に `K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT` を返し、出力スロットの Voxid `Virtual Output` に `K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT` を返す。
- **Linux PipeWire (`crates/voxid-pipewire/src/lib.rs:46-58`)**: `media_class` は `DeviceDirection::Input`（`InputSourceKind::Virtual`）に `"Audio/Sink"` を返し、`DeviceDirection::Output`（`OutputTargetKind::Virtual`）に `"Audio/Source"` を返す。
- **共有メモリアリーナとデバイス上限 (`crates/voxid/src/backend/mod.rs:106-109`, `crates/voxid/src/config.rs:2838-2840, 3994-4007`)**: 入力と出力は別々のスロット集合を持ち、設定上の最大件数は `MAX_MIXER_INPUTS = 32` と `MAX_MIXER_OUTPUTS = 32` である。`VoxidConfig::validate` は `check_mixer_state` で上限超過および同一コレクション内の ID 重複を拒否する。

### 2. GUI の言語方針、ピッカー、インスペクタ、および設定画面の現状

`voxid-gui` のユーザー向け文言は、ピッカー、サイドバー、インスペクタ、オンボーディングモーダル、および `Settings` のすべてで英語に統一されている。
各画面における仮想デバイス関連の現行実装は次のとおりである。

- **入出力ピッカー (`crates/voxid-gui/src/app/views/assets_sidebar.rs:737-752, 996-1010`, `crates/voxid-gui/src/app/driver_assets.rs:1380-1433`)**: `PickerKind::InputSource` は要素 ID `pick-in-virtual` に `"Virtual Input"` を表示し、クリックで `this.add_picked_input("Virtual In", InputSourceKind::Virtual, None, None)` を呼ぶ。`PickerKind::OutputTarget` は要素 ID `pick-out-virtual` に `"Virtual Output"` を表示し、クリックで `this.add_picked_output("Virtual Out", OutputTargetKind::Virtual, None)` を呼ぶ。検索一覧テスト用の `VoxidApp::input_picker_visible_labels` は `"Virtual Input"` に対してのみ `matches_query` を評価し、出力側の `output_picker_visible_labels` は未実装である。
- **置換モードとの共有 (`crates/voxid-gui/src/app/views/degraded_modal.rs:329`, `crates/voxid-gui/src/app/driver_assets.rs:1246-1263`, `crates/voxid-gui/src/app/channels.rs:12-32`)**: 欠損した物理デバイスの差し替え時には `self.active_picker_replace_channel = Some(cid)` を立てた状態でピッカーが開き、`add_picked_input` と `add_picked_output` は既存チャンネルの `driver_device` を置き換える。
- **インスペクタ (`crates/voxid-gui/src/app/views/inspector.rs:226-260, 808`)**: 229 行目の `let role_tag = if is_output { "Virtual Output" } else { "Input" };` は `source_kind` と `target_kind` を参照しておらず、仮想入力も `"Input"` となり、物理出力も `"Virtual Output"` になる。一方、808 行目の `"Route to Virtual Outputs:"` は出力チャンネル一覧のルーティング見出しとして既に仕様書と既存 ADR に定着している。
- **サイドバー (`crates/voxid-gui/src/app/views/sidebar.rs:639-725, 1425-1474`)**: `SidebarHeader`（`sidebar-header`）には `sidebar-tab-devices`、`sidebar-tab-assets`、および `sidebar-add-trigger`（`+ Add`）が並び、本文の `virtual-outputs-header`（641 行目）は `"Virtual Outputs"` を描画している。
- **ドライバ設定タブ (`crates/voxid-gui/src/app/views/settings.rs:1485-1717`)**: `SettingsTab::Driver`（`render_settings_driver_tab`）はドライバの状態表示と導入、更新、および削除ボタンを持つが、仮想デバイスの OS 側向き説明とペア追加ボタンを持たない。

### 3. 設定の保存、Undo、密度予算、および既存テストの制約

仮想デバイスの追加は、即時保存と構造的再調停の制約を受ける。
また、既存 UI テストが参照するセレクタと密度上限を維持する必要がある。

- **ブリッジと保存 (`crates/voxid-gui/src/bridge/assets.rs:52-93`, `crates/voxid-gui/src/bridge/mod.rs:931-983`, `crates/voxid-gui/src/bridge/mixer.rs:41-67`, `crates/voxid/src/catalog.rs:144-219`)**: `add_input_from_source` と `add_output_from_target` は `last_catalog` を優先（`None` 時のみ `refresh_catalog()`）して `add_input_from_catalog` と `add_output_from_catalog` を呼び、`apply_structural_config` 経由で `save_config_and_record`（即時ディスク保存）とエンジン再調停を行う。ただし、`add_picked_input`（`driver_assets.rs:1264-1290`）と `add_picked_output`（`channels.rs:33-54`）は現状で `push_config_undo` を呼んでいないため、単純に両方呼ぶだけでは 1 回の操作で 2 回保存が走り、1 回の Undo で取り消せない。さらに `crates/voxid-gui/tests/adr0088_waveform_continuity.rs:38-73` は `crates/voxid-gui/src/bridge/` 内で `apply_structural_config(` を呼ぶ関数名を `ALLOWED_STRUCTURAL_CALLERS` で静的に検証している。
- **密度予算 (`crates/voxid-gui/src/ui/ia.rs:74-131`, `crates/voxid-gui/tests/adr0201_ia_density_budgets.rs`)**: `REGION_DENSITY_BUDGETS` は `TopBar <= 11 + 3`（[root ADR 0204](0204-restore-top-bar-controls-from-more-menu.md) 適用後）、`SidebarHeader <= 4`、`BgmDeckHeader <= 5`（[root ADR 0212](0212-restore-bgm-deck-transition-controls.md) 適用後）、`SeQueuesHeader <= 2` などの常時表示上限を定めている。
- **非自動初期化 ([root ADR 0218](0218-bootstrap-default-config-on-clean-install.md))**: `config.toml` の自動生成や起動時のデフォルト仮想デバイス自動注入は禁止されている。`config.toml` 不在時は利用者がペア追加ボタンを押す前まで `!config_path.exists()` を保ち、押下は明示的な編集操作として `save_config_and_record` で初回保存を行う。
- **既存テストの影響範囲**: `crates/` 配下のテストを検索した結果、ピッカーの `"Virtual Input"` または `"Virtual Output"` 表示文言、あるいはインスペクタの `insp-title-dev` を直接アサートする既存テストは存在しない。`crates/voxid-gui/tests/adr0076_gui_se_queue_and_deck.rs:78-88` は `"Foley"` 検索時の `input_picker_visible_labels` のみを検査し、`crates/voxid-gui/tests/adr0089_gui_output_groups.rs:95-105` は `virtual-outputs-header` の存在を検査し、`crates/voxid-cli/tests/adr0146_cli_devices_discover.rs:88-115` は CLI テストのデバイス名のみを検証している。

## 実装すること

本 ADR では、片方向モデルおよび [root ADR 0218](0218-bootstrap-default-config-on-clean-install.md) の非自動初期化原則を維持したまま、OS 側向き表記の統一と `Add Virtual I/O Pair` 動線を実装する。
`config.toml` 不在時にもペア追加ボタン押下前までは `!config_path.exists()` を維持し、押下時の初回保存は明示操作による `save_config_and_record` のみで行う。
また、[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の増築防止ルールに従い、すべての変更を常時表示ヘッダ以外の段階的開示領域へ収める。

### 1. OS 側向き表記の統一（英語 UI、OS 中立表現）

`crates/voxid-gui` の仮想デバイス表示を英語の OS 中立表現へ統一し、UI 文言と検索判定が乖離しないよう定数および純粋ヘルパーを共有する。

| 対象箇所 | 変更後の表示と振る舞い | 要素 ID および検索条件 |
| --- | --- | --- |
| `+ Input` ピッカー (`assets_sidebar.rs`, `driver_assets.rs`) | ラベルを `VIRTUAL_INPUT_PICKER_LABEL`（`"Virtual Input (OS Output)"`）にする。`input_picker_visible_labels` と同じ定数を共有する | 要素 ID `pick-in-virtual` を維持する。`"Virtual"`、`"Input"`、`"OS Output"`、`"Output"` に一致する |
| `+ Output` ピッカー (`assets_sidebar.rs`, `driver_assets.rs`) | ラベルを `VIRTUAL_OUTPUT_PICKER_LABEL`（`"Virtual Output (OS Input)"`）にする。`output_picker_visible_labels` を新設して同じ定数を共有する | 要素 ID `pick-out-virtual` を維持する。`"Virtual"`、`"Output"`、`"OS Input"`、`"Input"` に一致する |
| インスペクタ仮想入力 (`inspector.rs:226-260`) | `self.desired_config` から `source_kind` を引き、`InputSourceKind::Virtual` のとき `role_tag` を `"Virtual Input (OS Output)"` とし、補足行 `"OS role: Output (playback device). Apps play audio into this Voxid input."` を表示する | タイトルは `insp-title-dev`、補足行は `insp-virtual-direction-hint` とする |
| インスペクタ仮想出力 (`inspector.rs:226-260`) | `self.desired_config` から `target_kind` を引き、`OutputTargetKind::Virtual` のとき `role_tag` を `"Virtual Output (OS Input)"` とし、補足行 `"OS role: Input (microphone). Apps such as OBS record mixed audio from this output."` を表示する | タイトルは `insp-title-dev`、補足行は `insp-virtual-direction-hint` とする |
| インスペクタ物理・他種別・未取得時 (`inspector.rs:226-260`) | `self.desired_config` 上の非仮想入力または種別未取得の入力は `role_tag = "Input"` を維持する。`OutputTargetKind::PhysicalDevice` は `role_tag = "Physical Output"`、種別未取得の出力は `role_tag = "Output"` とし、いずれも `insp-virtual-direction-hint` を描画しない | `self.bridge == None` 時も `I3` を満たす。物理デバイスに OS 逆向き案内を出さない |
| サイドバー `virtual-outputs-header` (`sidebar.rs:641-656`) | 表示文言 `"Virtual Outputs"` は変えず、ホバーツールチップで仮想出力が OS 側では入力（録音ソース / マイク）として見えることを簡潔に案内する | 要素 ID `virtual-outputs-header` を維持し、対話ボタンを増やさない |
| `SettingsTab::Driver` (`settings.rs:1485-1717`) | 情報カードまたはその直下に 2 行の向き案内（`"Virtual Input (OS Output): playback destination for external apps into Voxid."` と `"Virtual Output (OS Input): microphone source sending mixed audio to OBS or other apps."`）を表示する | 要素 ID `settings-driver-direction-guide` を付与する |

なお、`sidebar.rs:654` の `"Virtual Outputs"` 見出しと `inspector.rs:808` の `"Route to Virtual Outputs:"` は、物理出力も含む既存セクション契約および `adr0089_gui_output_groups.rs`、[root ADR 0195](0195-inspector-routing-alignment-and-labeled-toolbars.md)、[root ADR 0216](0216-fix-inspector-route-row-wrap-and-divider-chrome.md) との互換性を保つため表示文言を変更しない。

### 2. ペア追加動線（`Add Virtual I/O Pair`）と一括 Undo および保存

ユーザーが 1 クリックで仮想入力と仮想出力の 2 つの片方向デバイスを同時に追加できるよう、UI 動線と単一トランザクションのブリッジ処理を実装する。

1. **ピッカー内のペア追加項目**: `PickerKind::InputSource`（要素 ID `pick-in-virtual-pair`）と `PickerKind::OutputTarget`（要素 ID `pick-out-virtual-pair`）の双方に `VIRTUAL_IO_PAIR_PICKER_LABEL`（`"Virtual Input + Virtual Output Pair"`）を追加する。検索判定は共通ヘルパー `matches_virtual_io_pair_query(query)` を用い、`"Virtual Input + Virtual Output Pair"`、`"Virtual Pair"`、および `"Add Virtual I/O Pair"` に部分一致させる。複数のエイリアスへ同時に一致しても返却ラベルおよび描画ボタンは常に 1 件とする。`self.active_picker_replace_channel.is_some()` のデバイス置換モード時は表示も検索返却も行わない。
2. **`SettingsTab::Driver` のペア追加ボタン**: `!op_in_progress && !self.trial_banner.is_native_only_disabled() && self.bridge.is_some()` かつ仮想オーディオが利用可能（`compat == Compatibility::Compatible`、または `compat == Compatibility::NotApplicable && self.platform == Platform::Linux && matches!(self.driver_status.pipewire, Some(PipeWireStatus::Connected { .. }))`）なとき、`"Add Virtual I/O Pair"` ボタン（要素 ID `settings-driver-add-virtual-pair-btn`）を有効表示する。ドライバ未導入、プロトコル不一致、PipeWire 未到達または未確認、`self.bridge == None`、および `BrowserDemo` 時は無効表示（`pill_button_disabled`）とし、ブリッジの自動初期化や `config.toml` の自動生成は行わない。有効時の押下では `this.add_virtual_io_pair()` を呼ぶ。
3. **衝突しない連番採番 (`crates/voxid-gui/src/bridge/mixer.rs`)**: 純粋関数 `next_unique_input_id_in(config: &VoxidConfig) -> (String, String)`、`next_unique_output_id_in(config: &VoxidConfig) -> (String, String)`、および `next_unique_virtual_io_pair_names_in(config: &VoxidConfig) -> (String, String)` を定義する。`GuiEngineBridge` の `next_unique_input_id`、`next_unique_output_id`、および新設する `next_unique_virtual_io_pair_names` はこれら `&VoxidConfig` 版ヘルパーへ委譲する。`next_unique_virtual_io_pair_names_in` は `n = 1` から順に `"Virtual In {n}"` が `config.inputs` に存在せず、かつ `"Virtual Out {n}"` が `config.outputs` に存在しない最小の `n` を選んで返す。ID には `next_unique_input_id_in`（`in-N`）と `next_unique_output_id_in`（`out-M`）を用いる。
4. **単一保存、原子検証、および自動配線なし (`crates/voxid-gui/src/bridge/assets.rs`)**: `GuiEngineBridge::add_virtual_io_pair(&mut self) -> Result<(String, String), EngineError>` を実装し、成功時は追加したデバイス ID の組 `Ok((in_id, out_id))` を返す。カタログは `add_input_from_source` および `add_output_from_target` と同様に `self.last_catalog` が `Some` ならそれを優先し、`None` のときのみ `self.refresh_catalog()?` を呼ぶ。次に `add_input_from_catalog`（`InputSourceKind::Virtual`）の戻り値 `next` をそのまま `add_output_from_catalog`（`OutputTargetKind::Virtual`）へ連鎖させて渡し、`MAX_MIXER_INPUTS`（`32`）または `MAX_MIXER_OUTPUTS`（`32`）の上限超過時や能力非対応時は `self.config` を変更せず `Err` を返して部分追加を防ぐ。`input_order` と `output_order` は更新せず、`next.sends` へは一切要素を追加しない。`next.graph` が `None` のときは `None` を保ち、`Some(ref mut g)` のときは `in-{in_id}`（`GraphNodeKind::Input`）と `out-{out_id}`（`GraphNodeKind::Output`）の孤立ノードのみを追加して `g.edges` にはエッジを追加しない。最後に `self.apply_structural_config(next)?` を **1 回だけ** 呼んで永続化と再調停を行い（`config.toml` 不在時はこの明示操作で初回保存する）、`Ok((in_id, out_id))` を返す。あわせて `crates/voxid-gui/tests/adr0088_waveform_continuity.rs` の `ALLOWED_STRUCTURAL_CALLERS` へ `"add_virtual_io_pair"` を登録する。
5. **単一 Undo、エラー時契約、および選択更新 (`crates/voxid-gui/src/app/driver_assets.rs`)**: `VoxidApp::add_virtual_io_pair(&mut self) -> bool` を実装する。先頭で `self.active_picker_replace_channel.is_some()` のときは何もせず `false` を返す。`self.bridge` が `Some` のときは事前スナップショット `prev` を退避して `bridge.add_virtual_io_pair()` を呼ぶ。`Err(err)` のときは `self.last_error = Some(err.to_string())` を設定して `false` を返し、ピッカーを閉じない。成功時は戻り値 `(in_id, _out_id)` の `in_id` を用いて `self.sync_desired_from_bridge()` 後の `self.desired_config.inputs` を検索し、同名チャンネルが複数存在しても ID で一意に選択対象 `SelectionTarget::Channel(cid)` を確定する。`prev != self.desired_config` のときに `self.push_config_undo(prev)` を **1 回だけ** 呼び、`self.last_error = None`、警告回収、およびピッカー閉鎖を行って `true` を返す。`self.bridge` が `None` のときは `next_unique_input_id_in`、`next_unique_output_id_in`、および `next_unique_virtual_io_pair_names_in` と `self.catalog_snapshot` を使って `add_input_from_catalog` から `add_output_from_catalog` へ連鎖検証を行い、`next.graph` が `Some` なら孤立ノードを追加し、`input_order` と `output_order` および `sends` を変更せず `commit_config_snapshot(next, true)` で 1 回の Undo と状態投影を実行する。能力非対応や上限超過で `Err` となったときは `self.last_error` を設定して `false` を返し、ピッカーを閉じない。成功時は同じく `in_id` で選択対象を確定し、ピッカーを閉じて `true` を返す。

### 3. `ADR 0201` 増築防止チェック項目および文書更新

[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の増築防止ルールに基づく本 ADR の確認結果は次のとおりである。

| 追加または変更する UI 要素 | `UiTier` | 配置先リージョン | 常時表示上限への影響 |
| --- | --- | --- | --- |
| `pick-in-virtual` / `pick-out-virtual` の OS 向き表記 | `Studio` | `PickerKind` ポップオーバー（選択時のみ表示） | 0 件増（全 8 リージョン上限内） |
| `pick-in-virtual-pair` / `pick-out-virtual-pair` | `Studio` | `PickerKind` ポップオーバー（選択時のみ表示） | 0 件増（全 8 リージョン上限内） |
| `insp-title-dev` 変更と `insp-virtual-direction-hint` | `Studio` | 選択時インスペクタ（非対話テキスト） | 0 件増（全 8 リージョン上限内） |
| `virtual-outputs-header` のホバーツールチップ | `Studio` | 左サイドバー（既存見出しのホバー時のみ） | 0 件増（全 8 リージョン上限内） |
| `settings-driver-direction-guide` と `settings-driver-add-virtual-pair-btn` | `Diagnostics` | `Settings -> Driver` モーダルタブ | 0 件増（全 8 リージョン上限内） |

実装時には `docs/specifications.md` のピッカー UI 節（`main` `e282611` の 308 行目付近）、`SettingsTab::Driver` 節（326〜327 行目付近）、インスペクタ節（331 行目付近）、および UI 情報設計節（539〜540 行目付近）を更新し、仮想デバイスの OS 側向き表記、ピッカーおよび `Settings -> Driver` のペア追加動線、ならびに自動配線なし、単一 Undo、および単一保存の仕様を記載する。

## 実装しないこと

- macOS HAL、Linux PipeWire、および Windows ドライバにおけるデュプレックス仮想デバイス化（入力と出力を 1 つの OS デバイスへ統合する変更）。
- `config.toml` の自動生成や起動時初期化、ならびに起動時のデフォルト仮想デバイス自動注入（[root ADR 0218](0218-bootstrap-default-config-on-clean-install.md) を維持し、初回保存はペア追加ボタン押下等の明示操作時のみとする）。
- ペア追加時の `sends` または `graph.edges` の自動配線（孤立ノードを許容し、結線はユーザーの明示操作のみとする）。
- ペア追加時の `input_order` および `output_order` の自動更新。
- `SidebarHeader`、`TopBar`、`BgmDeckHeader`、`SeQueuesHeader` を含む常時表示リージョンへのボタン追加および `REGION_DENSITY_BUDGETS` の上限緩和。
- `sidebar.rs:654` の `"Virtual Outputs"` ヘッダおよび `inspector.rs:808` の `"Route to Virtual Outputs:"` の表示文言変更。

## 型とデータ構造

既存の `VoxidConfig` スキーマ、IPC プロトコル、およびバックエンドトレイトは変更せず、`crates/voxid-gui` 内にラベル定数、検索ヘルパー、およびペア追加 API を設ける。

```rust
// crates/voxid-gui/src/app/driver_assets.rs（assets_sidebar と共通参照）
pub const VIRTUAL_INPUT_PICKER_LABEL: &str = "Virtual Input (OS Output)";
pub const VIRTUAL_OUTPUT_PICKER_LABEL: &str = "Virtual Output (OS Input)";
pub const VIRTUAL_IO_PAIR_PICKER_LABEL: &str = "Virtual Input + Virtual Output Pair";

/// Returns whether `query` matches the virtual I/O pair picker label or its aliases.
#[must_use]
pub fn matches_virtual_io_pair_query(query: &str) -> bool;

impl VoxidApp {
    /// Returns visible option labels in `PickerKind::OutputTarget` for the current search query.
    #[must_use]
    pub fn output_picker_visible_labels(&self) -> Vec<String>;

    /// Adds one virtual input and one virtual output as separate unidirectional devices
    /// with a single undo snapshot and no automatic routing edges.
    ///
    /// Returns `false` without closing the picker when replace mode is active or when
    /// validation/commit fails (recording `self.last_error` on failure).
    pub fn add_virtual_io_pair(&mut self) -> bool;
}

// crates/voxid-gui/src/bridge/mixer.rs
#[must_use]
pub fn next_unique_input_id_in(config: &VoxidConfig) -> (String, String);

#[must_use]
pub fn next_unique_output_id_in(config: &VoxidConfig) -> (String, String);

#[must_use]
pub fn next_unique_virtual_io_pair_names_in(config: &VoxidConfig) -> (String, String);

impl GuiEngineBridge {
    /// Generates unused `("Virtual In {n}", "Virtual Out {n}")` display names.
    #[must_use]
    pub fn next_unique_virtual_io_pair_names(&self) -> (String, String);
}

// crates/voxid-gui/src/bridge/assets.rs
impl GuiEngineBridge {
    /// Adds a virtual input and a virtual output atomically in one structural config commit
    /// and save without adding any sends or graph edges, returning `(in_id, out_id)`.
    pub fn add_virtual_io_pair(&mut self) -> Result<(String, String), EngineError>;
}
```

## 不変条件

- `I1`: `PickerKind::InputSource` および `input_picker_visible_labels` は、仮想入力選択肢として `"Virtual Input (OS Output)"` を提示し、かつ `active_picker_replace_channel.is_none()` のときに限り `"Virtual Input + Virtual Output Pair"` をエイリアス一致時も含め最大 1 件提示する。
- `I2`: `PickerKind::OutputTarget` および `output_picker_visible_labels` は、仮想出力選択肢として `"Virtual Output (OS Input)"` を提示し、かつ `active_picker_replace_channel.is_none()` のときに限り `"Virtual Input + Virtual Output Pair"` をエイリアス一致時も含め最大 1 件提示する。
- `I3`: `Inspector` は `self.desired_config` から種別を参照し、`InputSourceKind::Virtual` 選択時に `"Virtual Input (OS Output)"` と OS 出力補足行を、`OutputTargetKind::Virtual` 選択時に `"Virtual Output (OS Input)"` と OS 入力補足行を描画し、物理デバイス・ファイルソース・種別未取得時（`self.bridge == None` を含む）には `insp-virtual-direction-hint` を描画しない。
- `I4`: `add_virtual_io_pair` の成功時は、`InputSourceKind::Virtual` の 1 入力と `OutputTargetKind::Virtual` の 1 出力の計 2 デバイスを衝突しない一意 ID `(in_id, out_id)` および連番名（`"Virtual In {n}"` と `"Virtual Out {n}"`）で追加し、`input_order`、`output_order`、`sends`、および `graph.edges` を変更せず、ディスク保存回数増加を高々 1 回および `undo_stack` 増加をちょうど 1 回に保ち、選択対象を `in_id` のチャンネルへ確定する。
- `I5`: `inputs.len() >= MAX_MIXER_INPUTS`（`32`）または `outputs.len() >= MAX_MIXER_OUTPUTS`（`32`）、能力非対応、あるいは `active_picker_replace_channel.is_some()` の状態で `add_virtual_io_pair` を呼んだときは `inputs`、`outputs`、`graph`、および `undo_stack` を変更せず、`VoxidApp::add_virtual_io_pair` は `false` を返してピッカーを閉じず（置換モードガード以外では `last_error` を設定し）、ブリッジ版は `Err` を返す。
- `I6`: いかなる UI 表示状態でも `REGION_DENSITY_BUDGETS` の 8 リージョンの常時表示対話要素数は予算を超過せず、起動直後および明示的な設定編集前には仮想デバイスや `config.toml` を自動生成・自動追加しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空の `inputs` と `outputs` で `add_virtual_io_pair` を実行 | `"Virtual In 1"` と `"Virtual Out 1"` が追加され、`sends` は空、`undo_stack` 増分 1、`config_save_count` 増分 1、選択対象は返却 `in_id` のチャンネル | `I4`, `I6` |
| `Virtual In 1` が既に存在する状態で `add_virtual_io_pair` を実行 | `"Virtual In 2"` と `"Virtual Out 2"` が衝突せず追加される | `I4` |
| `"Virtual Pair"` または `"virtual"` でピッカーを検索 | 複数エイリアスに一致しても `VIRTUAL_IO_PAIR_PICKER_LABEL` の返却および描画は 1 件のみ | `I1`, `I2` |
| `config.graph` が `Some(...)` の状態で `add_virtual_io_pair` を実行 | `in-{in_id}` と `out-{out_id}` の孤立ノードのみ増え、`graph.edges`、`input_order`、および `output_order` は変わらない | `I4` |
| `inputs.len() == 32` または `outputs.len() == 32` で `add_virtual_io_pair` を実行 | エラーとなり `last_error` が設定され、入力数・出力数・`undo_stack` のいずれも変化せずピッカーも閉じない | `I5` |
| `active_picker_replace_channel == Some(cid)` で入力または出力ピッカーを開き `add_virtual_io_pair` を呼ぶ | ペア追加項目は表示も検索返却もされず、`add_virtual_io_pair` は `false` を返して状態を変えない | `I1`, `I2`, `I5` |
| `self.bridge == None` で能力非対応または上限超過の `add_virtual_io_pair` を実行 | `last_error` が設定され `false` を返し、ピッカーは閉じず `desired_config` も変わらない | `I5` |
| 仮想入力、仮想出力、物理入力、および物理出力を順にインスペクタで選択（`bridge == None` 含む） | 仮想 2 種のみ OS 向き表記と `insp-virtual-direction-hint` が表示され、物理 2 種には出ない | `I3` |

## 受けいれ条件

- `A1`: `+ Input` と `+ Output` のピッカー、および検索結果（`"OS Output"`、`"OS Input"`、`"Virtual Pair"`）で仮想デバイスの OS 側向きとペア追加項目が表示・絞り込みでき、重複表示されない。
- `A2`: `Inspector` で仮想入力と仮想出力を選択すると `Virtual Input (OS Output)` と `Virtual Output (OS Input)` の役割見出しと補足行が表示され、物理デバイス選択時は物理表記および補足なしが保たれる。
- `A3`: `Settings -> Driver` タブに OS 中立の向き案内が表示され、利用可能環境（`self.bridge.is_some()` かつ互換ドライバ導入済み、または Linux で `PipeWireStatus::Connected`）では `settings-driver-add-virtual-pair-btn` から 1 クリックで仮想 I/O ペアを追加でき、未導入・PipeWire 未到達・`bridge == None`・`BrowserDemo` 時には無効表示となる。
- `A4`: ペア追加後に `Cmd/Ctrl+Z`（`undo_config`）を 1 回実行すると追加された入力と出力の双方が同時に削除され、`redo_config` を 1 回実行すると双方が同時に復元される。
- `A5`: `REGION_DENSITY_BUDGETS` テスト（`adr0201_ia_density_budgets`）および `adr0088_waveform_continuity` テストを含む `voxid-gui` テストがすべて通過する。

## テスト設計

既存のテスト体系を壊さず、以下のテストを新設および更新する。

- **既存テストの更新 (`crates/voxid-gui/tests/adr0088_waveform_continuity.rs`)**: `ALLOWED_STRUCTURAL_CALLERS` 配列へ `"add_virtual_io_pair"` を追加し、`GuiEngineBridge::add_virtual_io_pair` による単一構造コミットを許可する。
- **ピッカー表記と検索の単体および GPUI テスト (`adr0221_i1_i2_a1_picker_os_direction_labels_and_pair_filter`)**: `PickerKind::InputSource` と `PickerKind::OutputTarget` で `"Virtual Input (OS Output)"`、`"Virtual Output (OS Input)"`、および `"Virtual Input + Virtual Output Pair"` が描画および検索一致し、エイリアス一致時も 1 件だけ返り、`active_picker_replace_channel.is_some()` 時にペア項目が非表示になり API も `false` を返すことを確かめる。
- **インスペクタ役割表記テスト (`adr0221_i3_a2_inspector_virtual_vs_physical_direction_labels`)**: 仮想入力、仮想出力、物理入力、および物理出力を順に選択し、`insp-title-dev` の文言と `insp-virtual-direction-hint` の有無を `bridge == None` の場合も含めて確かめる。
- **ペア追加の採番衝突回避、無配線、原子上限、単一 Undo、単一保存、および `bridge == None` 検証テスト (`adr0221_i4_i5_a4_pair_add_numbering_atomic_save_and_single_undo`)**: `Virtual In 1` 既存在環境での `"Virtual In 2"` + `"Virtual Out 2"` 追加、同名チャンネル存在時の ID による一意選択、`config.graph = Some(...)` 時の孤立ノード追加と `edges.is_empty()`、`input_order` / `output_order` 非更新、`config_save_count` の増分 `1`、`undo_config` と `redo_config` 各 1 回での両デバイス同時撤回と復元、32 件上限到達時および `bridge == None` 時のエラー・`last_error` 設定・ピッカー非閉鎖を確かめる。
- **ドライバ設定タブ動線と密度予算回帰テスト (`adr0221_i6_a3_a5_settings_driver_pair_and_density_budgets`)**: `SettingsTab::Driver` での向き案内と `settings-driver-add-virtual-pair-btn` の状態遷移（互換ドライバ導入済み・Linux `PipeWireStatus::Connected` で有効、未導入・PipeWire 未到達・`bridge == None`・`BrowserDemo` で無効）、`config.toml` 不在時の押下前 `!config_path.exists()` 維持と押下時の初回保存、および既存 `adr0201_ia_density_budgets` の通過を確かめる。

## トレードオフ

ピッカー、インスペクタ、および `Settings -> Driver` で仮想デバイスの表現に `(OS Output)` や `(OS Input)` を添えることで、初期状態から一目で方向を理解できる利点がある。
一方で、ボタンやタイトル文字列が従来より長くなるため、狭いサイドバー幅や 200% テキスト拡大時にも省略や折り返しで操作不能にならないレイアウト（既存 `pill_button` と `div().flex_wrap()` への収容）を維持する必要がある。

また、`Add Virtual I/O Pair` をピッカー内部と `Settings -> Driver` のみに置き、`SidebarHeader` や `+ Add ▾` 直下の常時面を増やさない判断を採った。
これにより、初めてデバイスを追加する空状態（`sidebar-empty`）とドライバ導入直後の画面から迷わずペア追加へ到達でき、かつ [ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) の密度予算を変更せずに済む。

## 参考文献

- `crates/voxid-hal-driver/src/macos.rs:1357-1365` (`device_stream_direction_scope`)
- `crates/voxid-pipewire/src/lib.rs:46-58` (`media_class`)
- `crates/voxid-gui/src/app/views/assets_sidebar.rs:737-752, 996-1010` (`render_picker_panel`)
- `crates/voxid-gui/src/app/driver_assets.rs:1239-1433` (`add_picked_input`, `input_picker_visible_labels`)
- `crates/voxid-gui/src/app/views/inspector.rs:226-260, 808` (`render_inspector`)
- `crates/voxid-gui/src/app/views/settings.rs:1485-1717` (`render_settings_driver_tab`)
- [root ADR 0195: インスペクタ出力ルーティング行の縦揃えとラベル付きツールバーの整理](0195-inspector-routing-alignment-and-labeled-toolbars.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [root ADR 0204: トップバーの汎用 More メニュー廃止と各コントロールの元配置への復帰](0204-restore-top-bar-controls-from-more-menu.md)
- [root ADR 0212: BGM Deck の汎用 More メニュー廃止と遷移 4 操作の常時表示への復帰](0212-restore-bgm-deck-transition-controls.md)
- [root ADR 0216: インスペクタ出力ルーティング行の過剰折り返し解消とペイン分割バーの視覚調和](0216-fix-inspector-route-row-wrap-and-divider-chrome.md)
- [root ADR 0218: config.toml 非自動作成でのクリーン起動保証と LaunchAgent 無限ループ防止](0218-bootstrap-default-config-on-clean-install.md)
