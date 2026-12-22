# ADR 0164: クロスプラットフォームのメニューバーとシステムトレイによる状態表示とバイパス切替

Status: superseded {"changes":[{"part":"3. メニューヘッダとクイックメニュー操作","by":["docs/adr/0182-daemon-diagnostics-log-output.md"],"kind":"supplement"},{"part":"3. メニューヘッダとクイックメニュー操作 / I5","by":["docs/adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md"],"kind":"replace"},{"part":"3. メニューヘッダとクイックメニュー操作","by":["docs/adr/0227-tray-restart-gui.md"],"kind":"supplement"},{"part":"3. メニューヘッダとクイックメニュー操作 / `stop_engine_and_quit`","by":["docs/adr/0242-service-daemon-waits-for-engine-lock.md"],"kind":"replace"}],"depends":["docs/adr/0158-declarative-state-reconciler-architecture.md","docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md"]}

## 文脈

voxid はデスクトップ常駐オーディオルーターとして利用されるため、メインウィンドウを閉じたり背面に隠したりした状態でも、稼働状態の確認と即時操作ができる入口が求められる。
特に配信中や通話中にハウリングや処理異常が起きた際、ウィンドウを探して前面化する手順は遅く、OS のメニューバー（macOS）またはシステムトレイ（Windows と Linux）からワンクリックで `Master Bypass` や `OS Mute` を切り替えたい要求がある。

一方で、voxid の GUI（`voxid-gui`）はブラウザ試用版（`wasm32-unknown-unknown`）とヘッドレステスト環境でもビルドおよび検証されている。
そのため、トレイ統合は feature フラグで分離し、非デスクトップ環境へ OS 依存を持ち込まない設計にする必要がある。
あわせて、アイコン表現は [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) の SVG ベクター原則に従い、文字や Unicode 記号で代替してはならない。

本 ADR は、OS ネイティブのメニューバーとシステムトレイのアーキテクチャ、5 状態のアイコンとヘッダ表示、クイックメニュー操作、および CI でのスナップショットとスクリーンショット検証要件を定める。
状態同期は [ADR 0158](0158-declarative-state-reconciler-architecture.md) の宣言的状態管理経路へ接続し、常駐デーモンの生存管理は [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) と整合させる。

## 調査した事項

`.worktrees/poc`（`d57d80b`）および `.worktrees/adr-proposals`（`9204998`）を調査し、以下の事実を確認した（`.worktrees/poc` 側のソース行番号には同ブランチ追加ファイル `crates/voxid-gui/src/state_actions.rs` を含む）。

- **依存関係と feature フラグ構成**:
  [crates/voxid-gui/Cargo.toml](../../crates/voxid-gui/Cargo.toml) の `[features]`（13〜18 行目）は `default = []`、`native-window = ["dep:gpui_platform", "gpui_platform?/font-kit"]`、`profiling = ["voxid/profiling"]` のみを定義する。
  同ファイルは `gpui = "0.3.0"` に依存しており、トレイやメニュー用のクレート（`tray-icon`、`muda`）は未導入である。
  一方で、`Cargo.lock` には `resvg = 0.49.0`（4517〜4518 行目）、`tiny-skia = 0.12.0`（5371〜5372 行目）、および `png = 0.18.1`（4000〜4001 行目）が既に間接依存として解決済みである。
- **エンジンコマンドと状態構造体**:
  [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) は `EngineCommand::SetMasterBypass(bool)`（108 行目）、`IpcResponse::Status(AudioEngineStatus)`（473 行目）、および `RuntimeMode`（484〜493 行目、`HeadlessDaemon`、`EmbeddedInGui`、`AttachedClient`、`WasmInProcess`）を定義する。
  [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `AudioEngineStatus`（333〜356 行目）は `running`、`sample_rate_hz`、`block_size_frames`、`estimated_latency_ms`、`latency_metrics`、`clock_mode`、`howling_tripped`、および `recording_active` を保持する。
- **GUI の既存ステータス表示とトグル経路**:
  [crates/voxid-gui/src/cpu_usage.rs](../../crates/voxid-gui/src/cpu_usage.rs) の `format_audio_status_label`（115〜138 行目）は `state_label`、`sample_rate_hz`、`block_size_frames`、`estimated_latency_ms`、遅延内訳、および有限値時の `CPU: X.X%` を整形する。
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `is_top_bar_degraded`（2876〜2881 行目）は `GuiEngineBridge::is_audio_degraded`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3954-L3970)）または `running && last_error.is_some()` で劣化状態を判定する。
  同ファイルの `apply_master_bypass`（4658〜4663 行目）は現状 `self.state.toggle_master_bypass()` と `bridge.set_master_bypass(...)`（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2163-L2164)）を直接呼んでおり、[crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs)（14〜142 行目）の `StateAction` には `SetMasterBypass` がまだ存在しない。
  `OS Mute` は `os_output_mute_presentation`（[app.rs](../../crates/voxid-gui/src/app.rs#L2865-L2873)）、`toggle_os_output_mute`（[app.rs](../../crates/voxid-gui/src/app.rs#L2960-L3009)）、および `restore_os_output_mute_on_exit`（[app.rs](../../crates/voxid-gui/src/app.rs#L3012-L3016)）で管理される。
- **アイコン原則と既存 SVG アセット**:
  [ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) は UI アイコンを ASCII 文字や Unicode 記号で代替せず `assets/icons/*.svg` と `gpui::svg()` で描画する原則を定める。
  [crates/voxid-gui/src/icons.rs](../../crates/voxid-gui/src/icons.rs) は `IconKind::ALL` として 16 種の単色 SVG を埋め込み、`assets/icons/` には 16 ファイルが実在する。
  色トークンは [app.rs](../../crates/voxid-gui/src/app.rs) の `TEXT_PRIMARY`（551 行目）、`TEXT_MUTED`（552 行目）、`ACCENT_BLUE`（879 行目）、`ACCENT_GREEN`（880 行目）、`ACCENT_AMBER`（881 行目）、および `ACCENT_RED`（882 行目）に定義される。
- **CI ワークフロー構成**:
  [.github/workflows/ci.yml](../../.github/workflows/ci.yml) は Ubuntu 上の `lint`、`build-and-test`、`test-gui`、`wasm-web`（`actions/upload-artifact@v4` 利用）、`wasi-test`、および Windows 上の `windows-test`（`voxid` と `voxid-cli` のみ、199〜215 行目）を持つ。
  [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml) は `macos-latest`、`windows-latest`、`ubuntu-latest`、`ubuntu-24.04-arm` の 4 ターゲットで `voxid-gui --features native-window` をビルドおよびテストする。
- **外部クレート調査と未確認事項**:
  `tauri-apps` が保守する `tray-icon` と `muda` は Windows、macOS、および Linux を対象とした Rust クレートである。
  macOS ではメインスレッド上のイベントループ起動後に初期化する必要があり、テンプレート画像フラグによりシステムのライトモードとダークモードへ自動追従する。
  Linux では `libappindicator`（GTK イベントループ必須）と `ksni`（StatusNotifierItem D-Bus、内部ワーカースレッド管理）の 2 バックエンドを選択できる。
  ただし、`tray-icon` と `muda` の正確な互換バージョン、ならびに GPUI 0.3.0 のイベントループとの共存挙動は本調査時点で未確認である。
  また、依存先の [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)（提案中）は、非特権ユーザーレベルの常駐デーモンを主所有者とし、`AttachedClient` の通常終了で `IpcRequest::Shutdown` を送らずにデタッチする契約を定めている。

## 実装すること

### 1. Feature フラグ分離とクレート構成

`crates/voxid-gui/Cargo.toml` に新規 feature `system-tray` を追加し、`wasm32` およびヘッドレステストのビルドグラフから OS ネイティブのトレイ依存を完全に分離する。
純粋ロジックである状態判定、メニューヘッダ整形、メニューモデル構築、および SVG ラスタライズは feature 非依存のモジュール `crates/voxid-gui/src/tray.rs` に配置する。
OS API へ接続するアダプタ層（`tray_native.rs`）だけを `#[cfg(all(not(target_family = "wasm"), feature = "system-tray"))]` 配下へ置く。

ネイティブ実装には軽量な純 Rust 製ラッパ候補として `tray-icon` および `muda` を採用する。
Linux では GPUI イベントループとの競合を避けるため `ksni` バックエンドを優先検討し、実装時に実機と CI で動作を確かめる。
もし `tray-icon` と GPUI のメインスレッドイベントループに非互換が見つかった場合は、`TrayBackend` トレイト越しに最小の OS ネイティブ実装（macOS の `NSStatusItem` 等）へ差し替えられる境界を維持する。
`native-window` ビルド時にトレイを標準で含めるかは、CLI 引数またはビルド設定（`--features native-window,system-tray`、または `native-window` からの有効化）として実装時に確定する。

### 2. SVG アイコンと 5 状態の視覚設計

[ADR 0075](0075-design-principle-svg-icons-no-text-fallback.md) に従い、トレイアイコンも文字や Unicode 記号で代替せず `assets/icons/tray-*.svg` の単色ベクター SVG を正本として配置する。
既存の `IconKind::ALL`（16 種）の契約を壊さないよう、トレイ専用の `TrayIconState` と SVG アセット対応表を `crates/voxid-gui/src/tray.rs` に定義する。

状態が複数同時に当てはまる場合の優先順位を、`Disconnected` > `Degraded` > `Recording` > `MasterBypassed` > `Active` と定める。
macOS のメニューバーはテンプレートアイコン（アルファマスク単色）としてシステムが明暗を反転描画するため、色だけに頼らずシルエット（形状）の違いだけで 5 状態すべてを判別できる SVG を作成する。
Windows と Linux では `resvg` と `tiny-skia` で SVG を RGBA ピクセル配列へラスタライズし、`app.rs` の色トークンで着色して高 DPI でも鮮明に表示する。

| `TrayIconState` | SVG アセット | シルエット設計（macOS テンプレート兼用） | Windows と Linux の着色トークン |
| --- | --- | --- | --- |
| `Active` | `assets/icons/tray-active.svg` | 通常の voxid 波形モノグラム | `ACCENT_GREEN`（または標準前景色） |
| `MasterBypassed` | `assets/icons/tray-bypassed.svg` | モノグラムを斜線で貫くバイパス印 | `ACCENT_AMBER` |
| `Recording` | `assets/icons/tray-recording.svg` | モノグラム右上に中実ドットを添えた形状 | `ACCENT_RED` |
| `Degraded` | `assets/icons/tray-degraded.svg` | 三角形感嘆符バッジを重ねた形状 | `ACCENT_AMBER`（枠）または `ACCENT_RED` |
| `Disconnected` | `assets/icons/tray-disconnected.svg` | 破線アウトラインと中央の切断ギャップ | `TEXT_MUTED` |

### 3. メニューヘッダとクイックメニュー操作

メニュー先頭には、無効化（非クリック）のステータスヘッダ行を 1 行置く。
ヘッダ文字列は `format_audio_status_label` の短縮版とし、通常稼働時は `ACTIVE | 48 kHz | 64f | 3.2 ms | CPU 2.5%`、バイパス時は先頭を `BYPASSED`、録音中は `RECORDING`、劣化時は `DEGRADED`、切断時は `DISCONNECTED` とする。
`sample_rate_hz` が `48000` のように 1000 で割り切れる値は整数 `kHz`（`48 kHz`）、`44100` のように端数がある値は小数第 1 位までの `kHz`（`44.1 kHz`）、`0` のときは `-- kHz` と表記する。
`cpu_usage_pct` が `None` または非有限値（`NaN` や無限大）のときは末尾の ` | CPU X.X%` を省略する。

クイックメニュー項目と振る舞いは次の表のとおりとする。
トレイ操作と GUI トップバー操作の双方向同期を保証するため、[ADR 0158](0158-declarative-state-reconciler-architecture.md) の `StateAction` に `SetMasterBypass { bypass: bool }` を追加し、GUI の `apply_master_bypass` とトレイの `Toggle Master Bypass` の双方が同一の `reduce` と `commit` 経路を通るようにする。

| メニュー項目 ID | 表示ラベル | 振る舞いと同期仕様 |
| --- | --- | --- |
| `status_header` | 例: `ACTIVE \| 48 kHz \| 64f \| 3.2 ms \| CPU 2.5%` | 状態表示専用（選択不可）。テレメトリ更新時に再整形する |
| `toggle_master_bypass` | `Master Bypass`（チェックボックス） | `StateAction::SetMasterBypass`（`EngineCommand::SetMasterBypass`）を発火し、GUI トップバーとデーモンへ双方向同期する |
| `toggle_window` | `Show Window` / `Hide Window` | メインウィンドウの表示と非表示を切り替える。ウィンドウ状態変化に合わせてラベルを更新する |
| `toggle_os_mute` | `OS Mute`（チェックボックス） | `toggle_os_output_mute` と同一経路を呼び、`os_output_mute_presentation` の有効状態と双方向同期する |
| `quit_gui` | `Quit GUI` | `RuntimeMode::AttachedClient`（常駐デーモン接続時）でのみ有効とし、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) に従いデーモンを生かしたまま GUI とトレイを終了する。非接続の `EmbeddedInGui` では無効化（選択不可）とする |
| `stop_engine_and_quit` | `Stop Engine & Quit` | `restore_os_output_mute_on_exit` で OS ミュート状態を復元した上で、`AttachedClient` では `IpcRequest::Shutdown` を送信し、`EmbeddedInGui` ではインプロセスエンジンを停止して GUI とトレイを終了する |

### 4. CI スナップショット検証とネイティブスクリーンショット取得

視覚的な視認性と退行を継続的に確かめるため、検証を「毎 PR で決まる決定論的スナップショット」と「ネイティブ環境での成果物取得および手動確認」の 2 層に分ける。

1. **決定論的ヘッドレススナップショット（毎 PR の `test-gui`）**:
   `resvg`、`tiny-skia`、および `png` を用いて、全 5 状態の `assets/icons/tray-*.svg` を macOS テンプレートモード（アルファマスクを明背景および暗背景に合成）と Windows/Linux カラーモード（16×16、24×24、32×32 px）でラスタライズする。
   あわせて、各状態のメニュー項目構成とヘッダ文字列をまとめたレイアウトスナップショット（テキスト表および簡易 PNG コンタクトシート）を出力し、全 5 状態のシルエット非同一性と文字切れなしを自動アサートする。
   生成した PNG は CI のアーティファクト（`voxid-tray-snapshots`）としてアップロードする。
2. **ネイティブ CI スクリーンショット成果物（macOS と Windows ランナー）**:
   `macos-latest` および `windows-latest` ジョブで `voxid-gui` を `system-tray` 付きでビルドし、テスト用フラグ（例: `--render-tray-preview` またはネイティブ初期化スモークテスト）によりトレイアイコン登録と OS 上のスクリーンショット採取を試みてアーティファクトへ保存する。
   ただし、GitHub Actions のホステッドランナーは画面録画権限の制約や Windows タスクバーのオーバーフロー折り畳みにより、OS メニューバーのポップアップ自体を無人撮影できない場合がある。
   そのため、ネイティブ撮影が権限制約で取得できない環境では、OS 登録成功ログとヘッドレス PNG コンタクトシートの双方をアーティファクトとして残し、明暗背景でのコントラストと実機クリック操作は手動の視覚確認対象として明記する。

## 実装しないこと

- 動的レベルメーターや波形をメニューバーアイコン上で毎フレーム描画するアニメーション表示。
- メニュー内での全チャンネルフェーダーや DSP パラメータのフル編集 UI（ミキシング操作はメイン GUI に留める）。
- 文字や Unicode 記号（`●`、`■`、`⚠`、`×` 等）によるトレイアイコンの代替。
- ブラウザ試用版（`wasm32-unknown-unknown`）でのシステムトレイ表示。
- 外部ネットワークからのアイコン取得、および常駐デーモン起動や再接続ポリシー自体の定義（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) の責務とする）。

## 型とデータ構造

`crates/voxid-gui/src/tray.rs` に次の型と純粋関数を定義する。

```rust
use voxid::engine::RuntimeMode;
use voxid::ui_state::AudioEngineStatus;

/// Logical icon state for the OS menu bar / system tray (ADR 0164).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayIconState {
    Active,
    MasterBypassed,
    Recording,
    Degraded,
    Disconnected,
}

impl TrayIconState {
    pub const ALL: [Self; 5] = [
        Self::Active,
        Self::MasterBypassed,
        Self::Recording,
        Self::Degraded,
        Self::Disconnected,
    ];

    /// Resolves icon state with strict precedence:
    /// Disconnected > Degraded > Recording > MasterBypassed > Active.
    #[must_use]
    pub const fn from_inputs(inputs: TrayStatusInputs<'_>) -> Self;

    #[must_use]
    pub const fn asset_rel_path(self) -> &'static str;

    #[must_use]
    pub const fn svg_bytes(self) -> &'static [u8];

    /// Palette color token used on Windows and Linux RGBA rasterization.
    #[must_use]
    pub const fn tint_color_rgb(self) -> u32;
}

#[derive(Debug, Clone, Copy)]
pub struct TrayStatusInputs<'a> {
    pub daemon_connected: bool,
    pub degraded: bool,
    pub master_bypass: bool,
    pub os_muted: bool,
    pub window_visible: bool,
    pub runtime_mode: RuntimeMode,
    pub status: Option<&'a AudioEngineStatus>,
    pub cpu_usage_pct: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleMasterBypass,
    ToggleWindowVisibility,
    ToggleOsMute,
    QuitGuiKeepDaemon,
    StopEngineAndQuit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuSnapshot {
    pub icon_state: TrayIconState,
    pub header_label: String,
    pub master_bypass_checked: bool,
    pub os_mute_checked: bool,
    pub window_toggle_label: &'static str,
    pub quit_gui_enabled: bool,
}

/// Pure projection from engine/UI state to the tray menu snapshot.
#[must_use]
pub fn build_tray_menu_snapshot(inputs: TrayStatusInputs<'_>) -> TrayMenuSnapshot;

/// Formats the single-line menu header (e.g. `ACTIVE | 48 kHz | 64f | 3.2 ms | CPU 2.5%`).
#[must_use]
pub fn format_tray_header(
    icon_state: TrayIconState,
    status: Option<&AudioEngineStatus>,
    cpu_usage_pct: Option<f32>,
) -> String;

/// Rasterizes a tray icon SVG to straight RGBA8 bytes.
/// When `template_alpha_only` is true (macOS), RGB channels are zeroed or set to black
/// and state distinction relies solely on the alpha silhouette.
pub fn rasterize_tray_icon_rgba(
    state: TrayIconState,
    size_px: u32,
    template_alpha_only: bool,
) -> Result<Vec<u8>, String>;
```

あわせて、`crates/voxid-gui/src/state_actions.rs` の `StateAction` に `SetMasterBypass { bypass: bool }` を追加する。
OS アダプタ層は `pub trait TrayBackend` を介して `apply_snapshot(&mut self, snapshot: &TrayMenuSnapshot)` とイベント受信 `try_recv_action(&mut self) -> Option<TrayAction>` を抽象化し、テスト時に OS なしで双方向同期を検証できるようにする。

## 不変条件

- `I1`: `TrayIconState::from_inputs` は、切断（`!daemon_connected` または `status.is_none()` または `status.running == false`）、劣化（`degraded`）、録音中（`status.recording_active`）、バイパス（`master_bypass`）、通常稼働（`Active`）の優先順位で常に一意の 1 状態を返す。
- `I2`: `TrayIconState::ALL` の全 5 バリアントは `assets/icons/tray-*.svg` の実在する有効な単色 SVG に紐付き、macOS テンプレートモード（アルファチャンネルのみ）で 32×32 px にラスタライズしたとき、全 10 ペアのアルファ配列が互いに 1 画素以上異なる。
- `I3`: `format_tray_header` は任意の `AudioEngineStatus` および `Option<f32>` の `cpu_usage_pct` に対してパニックせず 1 行の文字列を返し、`cpu_usage_pct` が `None`、`NaN`、または無限大のときは `CPU` 欄を含めず、`sample_rate_hz == 0` のときは `-- kHz` を表示する。
- `I4`: `TrayAction::ToggleMasterBypass` と `TrayAction::ToggleOsMute` は GUI トップバーと同じ状態更新経路（`StateAction::SetMasterBypass` / `EngineCommand::SetMasterBypass` および `toggle_os_output_mute`）を通り、操作直後の `TrayMenuSnapshot` のチェック状態と GUI 状態およびエンジン状態が一致する。
- `I5`: `TrayMenuSnapshot::quit_gui_enabled` は `RuntimeMode::AttachedClient` かつ `daemon_connected` のときだけ `true` になり、`StopEngineAndQuit` は `RuntimeMode` を問わず `restore_os_output_mute_on_exit` を呼んでエンジンを停止し、`wasm32` および `system-tray` feature 無効ビルドでは OS トレイクレートをリンクしない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `daemon_connected = false`、`degraded = true`、`recording_active = true`、`master_bypass = true` | `TrayIconState::Disconnected` を返し、ヘッダ先頭は `DISCONNECTED` となる | `I1, I3` |
| `daemon_connected = true`、`running = true`、`degraded = false`、`recording_active = false`、`master_bypass = false` | `TrayIconState::Active` を返し、ヘッダ先頭は `ACTIVE` となる | `I1, I3` |
| `daemon_connected = true`、`running = true`、`degraded = true`、`master_bypass = true` | `TrayIconState::Degraded` を返す | `I1` |
| `TrayIconState::ALL`（全 5 種）を `size_px = 32`、`template_alpha_only = true` でラスタライズ | 5 ファイルすべてが実在し `<svg` と `viewBox=` を含み、全 10 ペアでアルファ差分が 1 画素以上ある | `I2` |
| `status = None`、`sample_rate_hz = 0`、`cpu_usage_pct = Some(f32::NAN)` / `Some(f32::INFINITY)` | パニックせず、非有限値を文字列化せず、`sample_rate_hz == 0` は `-- kHz` となる | `I3` |
| `sample_rate_hz = 44100` と `48000`、`block_size_frames = 64`、`estimated_latency_ms = 3.2`、`cpu_usage_pct = Some(2.54)` | それぞれ `44.1 kHz` と `48 kHz`、および `64f \| 3.2 ms \| CPU 2.5%` を含む | `I3` |
| トレイから `ToggleMasterBypass` 実行後に GUI から再度トグルし、`ToggleOsMute` も双方向実行 | 毎ステップ後に `desired_config`、エンジンコマンド履歴、GUI 表示、および `TrayMenuSnapshot` のチェック状態が一致する | `I4` |
| `RuntimeMode::AttachedClient`（接続中）と `RuntimeMode::EmbeddedInGui` で `build_tray_menu_snapshot` 評価 | 前者のみ `quit_gui_enabled == true` となり、後者は `false` となる | `I5` |
| `system-tray` 無効および `wasm32-unknown-unknown` ターゲットでのビルド | OS トレイ依存クレートを含まずコンパイルが成功する | `I5` |

## 受けいれ条件

本 ADR の受けいれ条件は、`adr` スキルの「自動で確かめる条件」に基づき、CI で成否が決まる条件（`A1`〜`A3`）と人の見た目および実機操作で確認する条件（`A4`）に明確に分離する。

- `A1`（自動で確かめる条件、成否）: `cargo test -p voxid-gui` で全 5 状態の優先順位、ヘッダ整形、SVG アセット検証、macOS テンプレートおよび Windows/Linux RGBA のヘッドレスラスタライズによる PNG スナップショット生成と全 10 ペアのシルエット非同一性検査がパスし、`voxid-tray-snapshots` アーティファクトが出力される。
- `A2`（自動で確かめる条件、成否）: `ToggleMasterBypass`、`ToggleOsMute`、`ToggleWindowVisibility`、`QuitGuiKeepDaemon`、および `StopEngineAndQuit` の双方向同期と `RuntimeMode` 分岐を検証する自動テストがパスする。
- `A3`（自動で確かめる条件、成否）: デフォルト feature（`system-tray` 無効）、`--target wasm32-unknown-unknown`、および `macos-latest` と `windows-latest` での `--features native-window,system-tray` ビルドが成功し、CI でネイティブプレビューまたはトレイ初期化ログをアーティファクトとしてアップロードできる。
- `A4`（手動の視覚確認、自動判定の対象外）: 実機の macOS メニューバー（ライトモードとダークモード）および Windows タスクバー（高 DPI 環境を含む）で、5 状態のアイコンが明瞭に識別でき、ヘッダ文字列が切れずに表示され、クリックで即座にバイパスおよびミュートが切り替わることを確認する。

`A1`〜`A3` が完了し、`bin/report-ci-failure` への接続が整っても、`A4` は人の視覚判断を要するため自動判定の対象外である。
したがって本 ADR は、`A4` の実機確認が完了するまで `accepted-pending` として管理する。

## テスト設計

テスト関数名は `adr` スキルの規則に従い、`adr0164_i<番号>_<内容>` とする。
ヘッドレスで実行できる自動テストは `crates/voxid-gui/tests/adr0164_tray_snapshots.rs` に集約する。

- `adr0164_i1_a1_tray_state_precedence`: 切断、停止、劣化、録音中、バイパス、通常稼働のすべての組み合わせを与え、`TrayIconState::from_inputs` が `Disconnected` > `Degraded` > `Recording` > `MasterBypassed` > `Active` の順で一意に返すことを検証する（`I1, A1`）。
- `adr0164_i2_a1_all_tray_svgs_valid_and_template_distinguishable`: `TrayIconState::ALL` に対応する `assets/icons/tray-*.svg` の実在と SVG 構文を確認し、32×32 px のテンプレートモード（アルファのみ）および RGBA カラーモードでラスタライズして全 10 ペアの差分画素数が正であることを確認した上で、明暗背景のコンタクトシート PNG を `target/tray-snapshots/` へ書き出す（`I2, A1`）。
- `adr0164_i3_a1_format_tray_header_boundaries`: `None`、`sample_rate_hz = 0`、`44100`、`48000`、`cpu_usage_pct = None` / `Some(f32::NAN)` / `Some(f32::INFINITY)` / `Some(2.54)` を検証し、パニックなしと出力文字列の厳密一致を確認する（`I3, A1`）。
- `adr0164_i4_a2_bidirectional_bypass_and_os_mute_sync`: モック `TrayBackend` を使い、トレイからの `ToggleMasterBypass` と `ToggleOsMute` が GUI 状態と `SetMasterBypass` コマンドへ反映されること、および GUI 操作が `TrayMenuSnapshot` のチェック状態へ反映されることを検証する（`I4, A2`）。
- `adr0164_i5_a2_quit_modes_and_restore_os_mute`: `AttachedClient` 接続時のみ `quit_gui_enabled == true` となること、および `StopEngineAndQuit` で `restore_os_output_mute_on_exit` 相当の呼び出しが行われることを検証する（`I5, A2`）。
- 手動確認（`A4`）: 実機の macOS（ライトおよびダーク外観）と Windows（100% および 200% スケーリング）で `--features native-window,system-tray` ビルドを起動し、全 5 状態アイコンの視認性、メニューヘッダ文字列、および `Master Bypass` / `OS Mute` / `Show/Hide Window` / `Quit GUI` / `Stop Engine & Quit` の動作を確かめる。

## トレードオフ

`tray-icon` と `muda` による抽象化を採用すると、OS ごとのネイティブ API を直接手書きするよりも保守負担が減る一方で、GPUI イベントループとの起動順序や Linux バックエンド（`ksni` 対 `libappindicator`）の制約を吸収する薄いアダプタ層が必要になる。
また、macOS のテンプレートアイコンは色情報を持たないため、形状だけで 5 状態を区別する SVG 設計コストが発生するが、ライトモードとダークモードの双方で OS 標準に調和した視認性を得られる。

CI での決定論的スナップショット（`resvg` と `tiny-skia`）は既存 `Cargo.lock` 内の依存を再利用するため追加の依存肥大を抑えられ、毎 PR でアイコン破損を即座に検知できる。
一方で、GitHub Actions ランナー上の OS メニューバー実描画は環境制約で安定撮影できない場合があるため、自動スナップショットと実機手動確認の役割を明確に分ける方針を採る。

## 参考文献

- [ADR 0075: デザイン原則: アイコンを文字や Unicode 記号で代替せず SVG ベクターアイコンで描画する](0075-design-principle-svg-icons-no-text-fallback.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [crates/voxid-gui/Cargo.toml](../../crates/voxid-gui/Cargo.toml)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
- [crates/voxid-gui/src/cpu_usage.rs](../../crates/voxid-gui/src/cpu_usage.rs)
- [crates/voxid-gui/src/icons.rs](../../crates/voxid-gui/src/icons.rs)
- [crates/voxid-gui/src/state_actions.rs](../../crates/voxid-gui/src/state_actions.rs)
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs)
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml)
- [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml)
- [tray-icon (crates.io)](https://crates.io/crates/tray-icon)
- [muda (crates.io)](https://crates.io/crates/muda)
