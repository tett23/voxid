# ADR 0052: OS 標準のキーボードショートカットによる管理画面の開閉

Status: accepted-pending

## 文脈

voxid の GUI では、録音先ディレクトリや録音ターゲットを設定する管理画面（Settings パネル）を `show_settings_panel` の真偽値で管理している。利用者は作業中に設定画面を素早く開閉して録音設定を確認・変更する場面がある。

しかし現状では、Settings パネルの開閉手段がトップバーの `Settings` ボタンとパネル内の閉じるボタンのクリックに限られている。そのため、キーボード操作から設定画面を即座に開閉できず、デスクトップアプリケーションにおける OS 標準のショートカット操作と一致しない。

そこで本 ADR では、macOS の `Cmd+,` および他 OS の `Ctrl+,` による Settings パネルの開閉ショートカットをグローバルキーハンドラへ追加する設計を定める。

## 調査した事項

`.worktrees/adr-proposals` の [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) を調査し、以下の事実を確認した。

- `VoxidApp` は `pub show_settings_panel: bool`（[app.rs](../../crates/voxid-gui/src/app.rs#L281)）を持ち、`pub fn toggle_settings_panel(&mut self)`（[app.rs](../../crates/voxid-gui/src/app.rs#L2162-L2178)）で表示状態を反転する。パネルを開く際は録音先ディレクトリと録音ターゲットのドラフト値を同期し、閉じる際は `active_asset_text_field` が `Some(AssetTextField::RecordingOutputDir)` であれば `None` に戻す。
- 既存の `toggle_settings_panel()` 呼び出し箇所は、トップバーの `settings-toggle` ボタン（[app.rs](../../crates/voxid-gui/src/app.rs#L2383-L2390)）と Settings パネル内の `settings-close` ボタン（[app.rs](../../crates/voxid-gui/src/app.rs#L7362-L7367)）の 2 箇所のみであり、どちらも呼び出し後に `cx.notify()` を実行している。
- `render` メソッド内のルート `div`（`.track_focus(&self.root_focus)`、[app.rs](../../crates/voxid-gui/src/app.rs#L7189)）に付与されたグローバル `.on_key_down`（[app.rs](../../crates/voxid-gui/src/app.rs#L7208-L7224)）は、現状 `"escape"` キーによる `active_picker` および `channel_context_menu` の閉鎖のみを処理している。
- テキスト入力ハンドラは `handle_picker_key_down`（[app.rs](../../crates/voxid-gui/src/app.rs#L926-L956)）、`handle_asset_text_key_down`（[app.rs](../../crates/voxid-gui/src/app.rs#L1383-L1431)）、`handle_inline_rename_key_down`（[app.rs](../../crates/voxid-gui/src/app.rs#L1751-L1785)）、`handle_profile_rename_key_down`（[app.rs](../../crates/voxid-gui/src/app.rs#L1860-L1893)）の 4 箇所に存在する。いずれも通常の文字追加を `!event.keystroke.modifiers.control && !event.keystroke.modifiers.platform && !event.keystroke.modifiers.alt` の条件で制限しており（[L945-L947](../../crates/voxid-gui/src/app.rs#L945-L947)、[L1420-L1422](../../crates/voxid-gui/src/app.rs#L1420-L1422)、[L1774-L1776](../../crates/voxid-gui/src/app.rs#L1774-L1776)、[L1882-L1884](../../crates/voxid-gui/src/app.rs#L1882-L1884)）、かつ `cx.stop_propagation()` を呼ばない。

## 実装すること

### 1. OS 別設定ショートカット判定ヘルパーの追加

`KeyDownEvent`（または `gpui::Keystroke`）を受け取り、OS 標準の設定画面ショートカットに一致するかを判定する純粋関数 `is_settings_shortcut` を [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に追加する。

判定条件は次のとおり OS ごとに `#[cfg(target_os = "macos")]` で分岐する。

- macOS（`#[cfg(target_os = "macos")]`）: `keystroke.key.as_str() == ","` かつ `modifiers.platform && !modifiers.control && !modifiers.alt && !modifiers.shift`（`Cmd+,`）。
- macOS 以外（`#[cfg(not(target_os = "macos"))]`）: `keystroke.key.as_str() == ","` かつ `modifiers.control && !modifiers.platform && !modifiers.alt && !modifiers.shift`（`Ctrl+,`）。

単なる `,` 押下や `Cmd+Shift+,`・`Ctrl+Alt+,` など余分な修飾キーを含む押下は `false` とし、他ショートカットや通常入力との誤爆を防ぐ。

### 2. グローバル `on_key_down` での `toggle_settings_panel()` 呼び出し

[app.rs](../../crates/voxid-gui/src/app.rs#L7208-L7224) のルート `.on_key_down` ハンドラ内で `is_settings_shortcut(&event.keystroke)` を評価し、一致した場合は `this.toggle_settings_panel();`、`cx.notify();`、`cx.stop_propagation();` を実行して処理を終了する。

### 3. テキスト入力フォーカス中の競合回避

既存の 4 つのテキスト入力ハンドラ（`handle_picker_key_down`、`handle_asset_text_key_down`、`handle_inline_rename_key_down`、`handle_profile_rename_key_down`）は修飾キー（`control` / `platform` / `alt`）付きキーを文字バッファへ追加せず、イベント伝播も止めない。そのため、テキストフィールドにフォーカスがある状態で `Cmd+,` または `Ctrl+,` を押下しても `,` が入力されず、ルート `.on_key_down` へバブリングして管理画面が開閉される。将来テキスト入力ハンドラ側で `cx.stop_propagation()` を追加する場合でも、本ショートカットはテキスト入力より優先してルート側または共通ディスパッチで処理する。

## 実装しないこと

- ユーザーによるキーバインドのカスタマイズ機能（キー割り当て設定 UI や設定ファイル永続化）。
- 設定パネル以外の機能（ノードエディタ Undo/Redo、再生停止など）に対するグローバルショートカットの一括追加。
- macOS のネイティブアプリケーションメニューバー（`Settings...` メニュー項目）の追加。

## 型とデータ構造

既存の `VoxidApp` フィールドや状態型は変更しない。[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) に純粋なショートカット判定関数を追加する。

```rust
/// OS 標準の設定画面ショートカット（macOS: Cmd+, / その他: Ctrl+,）に一致するかを返す。
pub(crate) fn is_settings_shortcut(keystroke: &gpui::Keystroke) -> bool
```

## 不変条件

- `I1`: `is_settings_shortcut` は `key == ","` かつ対象 OS の主修飾キーのみ（macOS は `modifiers.platform` のみ、その他 OS は `modifiers.control` のみ）が `true` のときに限り `true` を返し、一致時にルート `.on_key_down` が `toggle_settings_panel()` を 1 回呼び出して `show_settings_panel` を反転する。
- `I2`: いずれかのテキスト入力フィールド（ピッカー検索、アセット/録音ディレクトリ入力、インラインリネーム、プロファイルリネーム）にフォーカスがある状態で `Cmd+,`（macOS）または `Ctrl+,`（他 OS）を押下しても、入力中の文字列バッファに `,` は追加されず、`show_settings_panel` のみが反転する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| macOS で `Cmd+,`（`platform=true`, 他修飾キー `false`）を押下 | `is_settings_shortcut` が `true` を返し、`show_settings_panel` が反転する | `I1` |
| macOS 以外で `Ctrl+,`（`control=true`, 他修飾キー `false`）を押下 | `is_settings_shortcut` が `true` を返し、`show_settings_panel` が反転する | `I1` |
| 修飾キーなしの `,`、または `Shift` / `Alt` を併用した `,` を押下 | `is_settings_shortcut` が `false` を返し、`show_settings_panel` は変化しない | `I1` |
| インラインリネームや検索入力中に `Cmd+,`（macOS）または `Ctrl+,`（他 OS）を押下 | テキストバッファに `,` が挿入されず、`show_settings_panel` が反転する | `I2` |

## 受けいれ条件

- `A1`: macOS で `Cmd+,`、Windows/Linux で `Ctrl+,` を押下すると、`show_settings_panel` が `false -> true` および `true -> false` へ切り替わり、閉じる際には `RecordingOutputDir` のフォーカスも解除される。
- `A2`: ピッカー検索・マニュアルアセット入力・インラインリネーム・プロファイルリネームのいずれかに入力中でも、ショートカット押下により文字 `,` が入力されず、Settings パネルが開閉する。

## テスト設計

1. `crates/voxid-gui/src/app.rs` の `mod tests` に `adr0052_i1_settings_shortcut_matches_os_modifier_only` を追加し、`gpui::Keystroke` を構築して `,` + 対象 OS 修飾キーで `true`、修飾キーなし・`shift`/`alt` 併用・他キーで `false` になることを検証する。
2. `adr0052_i2_text_input_ignores_modified_comma_shortcut`（または `handle_picker_key_down` / `handle_asset_text_key_down` / `handle_inline_rename_key_down` / `handle_profile_rename_key_down` の修飾キーガードを検証する単体テスト、および手動確認）で、テキスト入力バッファへ `,` が追加されないことと `show_settings_panel` が切り替わることを確認する。

## トレードオフ

`gpui::actions!` と `cx.bind_keys` を使う方式はメニュー連携に有利である一方、既存の `app.rs` はルートおよび各ウィジェットで `.on_key_down` による直接ハンドリングを採用している。本 ADR では既存設計との一貫性と変更の局所性を優先し、ルート `.on_key_down` と純粋判定関数 `is_settings_shortcut` による実装を選ぶ。将来アクションテーブルへ移行する場合も、キー判定条件はそのまま流用できる。

## 参考文献

なし
