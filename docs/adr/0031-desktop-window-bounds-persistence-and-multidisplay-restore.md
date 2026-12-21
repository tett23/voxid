# ADR 0031: デスクトップウィンドウの位置・サイズ永続化とマルチディスプレイ復元

Status: superseded-pending [{"part":"実装すること / 2. observe_window_bounds と GuiEngineBridge::set_window_bounds による保存","by":["docs/adr/0234-window-content-size-persistence-and-tray-ampersand.md"],"kind":"replace"},{"part":"実装すること / 4. macOS NSWindow スクリーン原点補正","by":["docs/adr/0234-window-content-size-persistence-and-tray-ampersand.md"],"kind":"replace"},{"part":"受けいれ条件 / A3","by":["docs/adr/0234-window-content-size-persistence-and-tray-ampersand.md"],"kind":"replace"}]

## 文脈

[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) と [ADR 0009](0009-gui-engine-and-metering-integration.md) により、デスクトップ GUI アプリケーション（`voxid-gui`）は `config.toml` を通じてオーディオ構成と UI 状態を保持している。
しかし、起動時のウィンドウ位置およびサイズを固定値（中央配置 `1360x860`）のみに依存すると、利用者が外部ディスプレイへウィンドウを移動・リサイズして終了した場合でも次回起動時に元の位置へ復元されない。

一方で、前回終了時の座標を無条件に復元すると、外部ディスプレイを取り外した後の起動時にウィンドウが画面外（オフスクリーン）へ配置され、タイトルバーを掴んで戻せない問題が生じる。
また、macOS の Cocoa / `NSWindow` 座標系は主ディスプレイの左下を原点とするため、GPUI の左上原点系とディスプレイ原点との差分を補正しなければマルチディスプレイ環境で垂直方向の位置がずれる。

これらを解決するため、`config.toml` へのウィンドウ位置・サイズ・ディスプレイ UUID の永続化、起動時のマルチディスプレイ復元、画面外ガード、および macOS 座標系補正の設計を本 ADR（実装済みの事後記録）で定める。

## 調査した事項

`.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)（42〜83 行目）において、`VoxidConfig` は `window_bounds: Option<WindowBoundsConfig>` を保持し、`WindowBoundsConfig` は `x`, `y`, `width`, `height`（`f32`）および `display_uuid: Option<String>` を定義している。同ファイルの `is_visible_within_displays` は最小サイズ（`320.0 x 240.0` 以上）、ディスプレイとの重なり（幅 `64.0` px 以上・高さ `48.0` px 以上）、およびタイトルバーの到達可能性（`y >= dy && y < dy + dh - 32.0`）を判定する。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（4979〜4999 行目）において、`cx.observe_window_bounds` がウィンドウの移動・リサイズを監視し、`width >= 320.0` かつ `height >= 240.0` のときに `GuiEngineBridge::set_window_bounds` を呼び出している。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)（1731〜1741 行目、1886〜1902 行目）において、`GuiEngineBridge::set_window_bounds` は前回値と一致する場合に早期リターンし、差分がある場合のみ `persist_metadata_only` を通じてオーディオランタイムを止めずに `config.toml` へ永続化する。
- [crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs)（49〜189 行目）において、起動時に `resolve_initial_window_bounds` が `display_uuid` 一致および全ディスプレイ走査による可視性判定を行い、いずれも満たさない場合は中央配置 `1360.0 x 860.0` にフォールバックする。macOS では `macos_cocoa_screen_origin` が CoreGraphics の `CGDisplayBounds` から Cocoa 原点オフセットを算出し、ウィンドウ原点を補正する。
- [crates/voxid/tests/config.rs](../../crates/voxid/tests/config.rs)（286〜329 行目）において、`window_bounds_visibility_checks_displays` が正常位置、右方向画面外、上端タイトルバー画面外、および最小サイズ未満の 4 ケースを検証している。

## 実装すること

本 ADR が対象とする設計は、以下の 4 要素で構成される。

### 1. `config.toml` における `WindowBoundsConfig` の永続化

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoxidConfig` に `window_bounds: Option<WindowBoundsConfig>` を追加し、論理ピクセル単位の位置・サイズ（`x`, `y`, `width`, `height`）および所属ディスプレイの UUID（`display_uuid: Option<String>`）を TOML へ直列化する。
未設定時は `skip_serializing_if = "Option::is_none"` により既存の `config.toml` との後方互換性を維持する。

### 2. `observe_window_bounds` と `GuiEngineBridge::set_window_bounds` による保存

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の描画初期化時に `cx.observe_window_bounds` を一度だけ登録し、ウィンドウ境界の変化時に `window.display(cx)` から `display_uuid` を取得して `WindowBoundsConfig` を組み立てる。
最小サイズ（`320.0 x 240.0`）を満たす場合のみ `GuiEngineBridge::set_window_bounds` へ渡し、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) 側で同値スキップと `persist_metadata_only` によるメタデータ専用保存を行う。

### 3. 起動時の `display_uuid` 一致判定と画面外ガード

[crates/voxid-gui/src/main.rs](../../crates/voxid-gui/src/main.rs) の `resolve_initial_window_bounds` は、`config.toml` から読み込んだ `WindowBoundsConfig` について次の順序で初期配置を決定する。

1. `display_uuid` が現在接続中のディスプレイの UUID と一致し、かつそのディスプレイ矩形に対して `is_visible_within_displays` が `true` を返す場合、そのディスプレイ ID と復元座標を採用する。
2. UUID が一致しない場合でも、接続中の全ディスプレイ矩形集合に対して `is_visible_within_displays` が `true` を返す場合は、ディスプレイ ID 指定なし（`None`）で座標を復元する。
3. 設定未存在、パース失敗、最小サイズ未満、または全ディスプレイで画面外と判定された場合は、`Bounds::centered(None, size(px(1360.0), px(860.0)), cx)` へフォールバックする。

### 4. macOS `NSWindow` スクリーン原点補正

macOS（`target_os = "macos"` かつ `feature = "native-window"`）では、`macos_cocoa_screen_origin` が `CGMainDisplayID` / `CGDisplayBounds` を参照して主ディスプレイ高さから対象ディスプレイの Cocoa 原点 `(sx, sy)` を求め、`open_x = wb.x - sx`、`open_y = wb.y + wb.height + sy` へ変換して `cx.open_window` へ渡す。
非 macOS ターゲットでは `(wb.x, wb.y)` をそのまま使用する。

## 実装しないこと

- WASM ターゲット（`wasm_main`）でのウィンドウ位置・サイズ永続化。ブラウザ試用版は常に `1360.0 x 860.0` の中央配置で起動する。
- 最大化・フルスクリーン・最小化状態やワークスペース（Spaces）番号の永続化。
- オーディオエンジンランタイムへのウィンドウ座標通知や DSP 状態の再構築を伴う保存処理。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に定義された構造体とフィールドは次のとおりである。

```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowBoundsConfig {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_uuid: Option<String>,
}
```

`VoxidConfig` は次のフィールドでこれを保持する。

```rust
#[serde(default, skip_serializing_if = "Option::is_none")]
pub window_bounds: Option<WindowBoundsConfig>,
```

## 不変条件

- `I1`: `WindowBoundsConfig::is_visible_within_displays(displays)` は、`x`, `y`, `width`, `height` のいずれかが非有限値（`NaN` / `±inf`）である場合、または `width < 320.0` もしくは `height < 240.0` である場合、接続ディスプレイ一覧の内容によらず常に `false` を返す。
- `I2`: `WindowBoundsConfig::is_visible_within_displays(displays)` が `true` を返すのは、`displays` 内に幅・高さが正（`dw > 0.0 && dh > 0.0`）であり、水平重なりが `64.0` px 以上、垂直重なりが `48.0` px 以上、かつ `dy <= self.y < dy + dh - 32.0` を同時に満たすディスプレイが少なくとも 1 つ存在するときに限られる。
- `I3`: `GuiEngineBridge::set_window_bounds(bounds)` は `self.config.window_bounds.as_ref() == Some(&bounds)` のときファイル書き込みを行わずに `Ok(())` を返し、値が変化したときのみ `persist_metadata_only` により `config.toml` を更新する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `width = 200.0, height = 150.0`、有効ディスプレイあり | `is_visible_within_displays` が `false` を返す | `I1` |
| `x = f32::NAN` または `displays = []` | `is_visible_within_displays` が `false` を返す | `I1, I2` |
| `displays = [(0.0, 0.0, 1920.0, 1080.0)]`, `x = 100.0, y = 80.0, width = 1200.0, height = 800.0` | `is_visible_within_displays` が `true` を返す | `I2` |
| `x = 2400.0, y = 100.0`（右方向画面外）または `y = -50.0`（上端タイトルバー画面外） | `is_visible_within_displays` が `false` を返す | `I2` |
| 同一の `WindowBoundsConfig` を連続して `set_window_bounds` へ渡す | 2 回目は `persist_metadata_only` を呼ばず `Ok(())` を返す | `I3` |

## 受けいれ条件

- `A1`: `crates/voxid/tests/config.rs` のユニットテストにより、`WindowBoundsConfig::is_visible_within_displays` が正常位置・右画面外・上端タイトルバー画面外・最小サイズ未満を正しく判定することが検証される。
- `A2`: `voxid-gui` 起動時に `resolve_initial_window_bounds` が `config.toml` の `window_bounds` を読み込み、`display_uuid` 一致および可視性判定に応じてウィンドウを復元し、画面外または未設定時は `1360.0 x 860.0` 中央配置へフォールバックする。
- `A3`: ウィンドウ移動またはリサイズ時に `observe_window_bounds` が `GuiEngineBridge::set_window_bounds` を通じて `config.toml` を更新し、macOS マルチディスプレイ環境では `macos_cocoa_screen_origin` により垂直・水平位置ずれなく再起動復元できる。

## テスト設計

- `window_bounds_visibility_checks_displays`（[crates/voxid/tests/config.rs](../../crates/voxid/tests/config.rs#L286-L329)）: `I1`, `I2`, `A1` の境界条件（正常・右画面外・タイトルバー上端外・最小サイズ未満）を自動テストで検証する。
- `ADR 0031 I3`（手動または結合テスト候補）: `GuiEngineBridge::set_window_bounds` に同一値と変更値を順に渡し、同値時に再保存が走らないこと、および変更時に `config.toml` へ `window_bounds` が書き出されることを確認する。
- `ADR 0031 A2, A3`（手動確認手順）: macOS マルチディスプレイ環境でウィンドウを外部ディスプレイへ移動して終了・再起動し、同一ディスプレイの同じ位置に復元されること、および外部ディスプレイ切断後の起動で `1360x860` 中央配置へフォールバックすることを確認する。

## トレードオフ

ウィンドウ移動・リサイズごとに `observe_window_bounds` から `persist_metadata_only` を呼ぶ方式は、終了時フックだけに頼る方式と比べて異常終了時にも直前の配置を失いにくい利点がある一方、ドラッグ中の I/O 頻度が増える可能性がある。
そのため、`GuiEngineBridge::set_window_bounds` で同値比較による早期リターンを行い、かつオーディオエンジンへのコマンド送信を伴わないメタデータ専用保存に限定することで、音声処理への影響を遮断している。

macOS 専用の座標変換（`macos_cocoa_screen_origin`）を `CoreGraphics` 直接呼び出しで実装しているため、`crates/voxid-gui/src/main.rs` に `unsafe extern "C"` ブロックが必要になる。
将来 GPUI 側がマルチディスプレイの原点変換を統一的に吸収する場合は、本関数を削除してプラットフォーム非依存のパスへ統合できる。

## 参考文献

- [ADR 0001: クレート構成・CLI・平文設定](0001-crate-layout-cli-and-plaintext-config.md)
- [ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
- [ADR 0009: GUI・エンジン統合とリアルタイムメータリング](0009-gui-engine-and-metering-integration.md)
