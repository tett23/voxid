# ADR 0234: ウィンドウの大きさを中身の大きさで保存し、トレイメニューの `&` を表示する

Status: accepted-pending {"depends":["docs/adr/0031-desktop-window-bounds-persistence-and-multidisplay-restore.md","docs/adr/0164-system-tray-menubar-status-and-bypass.md"]}

## 文脈

GUI の画面に、小さな不具合が二つある。
どちらも、ライブラリに渡す値の意味を取り違えたことから起きている。

一つ目は、macOS で GUI を起動し直すたびに、ウィンドウが高くなることである。
保存した大きさはタイトルバーを含むが、復元ではその値を中身の大きさとして使っている。

二つ目は、メニューバーの `Stop Engine & Quit` が `Stop Engine  Quit` と表示されることである。
メニューのライブラリは、一つの `&` をニーモニック（キーボードで項目を選ぶ文字）の印として扱う。

この ADR では、保存と復元で使う大きさの意味を一つに決め、メニューの文字の `&` の渡しかたを決める。

## 調査した事項

コミット `e4033fe` と、`Cargo.lock` の版（gpui と gpui_platform_* は 0.3.0、muda は 0.22.3、tray-icon は 0.27.0）のソースを読んだ。
ライブラリのパスは `~/.cargo/registry/src/` の下の、クレートのディレクトリから書く。

### 画面で見たこと

2026-12-22 に macOS で `e4033fe` のビルドを起動し、次のことを見た。

- 最初の枠は 1360×892 pt だった。保存値がないときに渡す大きさは 1360×860（`crates/voxid-gui/src/main.rs:472`）なので、差は 32 pt である。
- 起動し直すたびに、ウィンドウが約 32 pt ずつ高くなった。3 回の起動で続けて起きた。
- メニューの項目は `Stop Engine  Quit` と表示された。

### 高さが伸びる原因

保存する大きさは、タイトルバーを含む枠である。
`lifecycle.rs:39-56` は `window.bounds()` を保存し、macOS の `bounds()` は `NSWindow` の `frame()` を返す（`gpui_platform_macos-0.3.0/src/window.rs:964-985`）。

しかし、復元で渡す大きさは、中身の大きさとして使われる。
gpui は `WindowOptions` の `window_bounds` の大きさを `initWithContentRect:` に渡す（同 `window.rs:1104-1123`）。
位置は `setFrameTopLeftPoint:` で枠の左上に合わせる（同 `window.rs:1390`）ので、位置はずれず、高さだけがタイトルバーの分だけ増える。

この差を直すはずの `apply_macos_window_frame` は、効いていない。
この関数は `setFrame:display:` で枠を保存値に戻すもので、`cx.open_window` の直後に同期で呼ばれる（`main.rs:582-602`）。
しかし gpui 0.3.0 の `open_window` は、ウィンドウの生成を `spawn` したタスクに回し、`Task` を返す（`gpui-0.3.0/src/app.rs:1768-1784`）。
そのため、呼んだ時点ではウィンドウがまだなく、関数は `orderedWindows` の先頭が空のときの早期リターン（`main.rs:358-361`）で終わる。
この早期リターンを通ることは、ソースと画面の症状から導いたもので、実行時の記録では確かめていない。

### Windows と Linux の大きさと位置

Windows と Linux では、保存と復元の大きさの意味がそろっている。

- Windows: `bounds()` の大きさは描画領域の論理サイズである（`gpui_platform_windows-0.3.0/src/window.rs:209-214`、`250-256`）。復元では、渡した大きさに枠の幅を足してから配置する（同 `1559-1582`、`1603-1631`）。
- Linux（X11 と Wayland）: `content_size()` は `bounds` の大きさと同じ値である（`gpui_platform_linux-0.3.0/src/linux/x11/window.rs:879-881`、`wayland/window.rs:1790-1792`）。

一方、Windows の位置は、保存と復元の計算が対称ではない。
`bounds()` の位置は `WM_MOVE` が知らせる描画領域の左上である（`gpui_platform_windows-0.3.0/src/events.rs:177-183`）。
復元では、そこから枠の高さの合計の半分を引いて外枠の上端にする（`window.rs:1573-1580`）。
`window_bounds()` の位置は、これと逆の計算で求まる（同 `217-237`、`1584-1602`）。
推測: タイトルバーのある上側の枠は下側より厚いので、今の Windows では起動のたびに位置が下へずれる。実機では確かめていない。

Linux の位置は、`bounds()` と `window_bounds()` で同じ値である（`gpui_platform_linux-0.3.0/src/linux/x11/window.rs:1421-1436`、`wayland/window.rs:1757-1775`）。
今の Linux で起動のたびに位置がずれるかどうかは調べていない。

### 最大化と全画面

`window.window_bounds()` は、`Windowed`、`Maximized`、`Fullscreen` のどれかを返す（`gpui-0.3.0/src/platform.rs:2986-2995`）。
ただし、Linux の X11 は `Fullscreen` を返さず、最大化していない全画面を `Windowed` とする（`gpui_platform_linux-0.3.0/src/linux/x11/window.rs:1429-1436`）。
今の保存はこの区別を見ないので、最大化や全画面の間の大きさも、通常の大きさとして保存する。
macOS のズーム（緑のボタンの拡大）は `Windowed` になる（`gpui_platform_macos-0.3.0/src/window.rs:999-1007`）。

### メニューの `&`

muda と tray-icon は、一つの `&` をニーモニックの印とし、`&&` を文字の `&` として扱う（`muda-0.22.3/src/items/normal.rs:51-52`）。

| OS | 変換 | 今の結果 | `&&` を渡した結果 |
| --- | --- | --- | --- |
| macOS | `strip_mnemonic`（`muda-0.22.3/src/util.rs:45-63`） | `&` が消える | `&` |
| Linux（ksni） | `to_ksni_mnemonic`（`tray-icon-0.27.0/src/platform_impl/ksni/menu.rs:93-109`） | `&` が `_`（ニーモニックの印）になる | `&` |
| Windows | muda は変換せず `AppendMenuW` に渡す（`muda-0.22.3/src/platform_impl/windows/mod.rs:767-818`） | 画面では未確認 | `&`（muda の説明による。画面では未確認） |

固定の文字に `&` があるのは、`TRAY_LABEL_STOP_ENGINE_AND_QUIT`（`crates/voxid-gui/src/tray.rs:28`）だけである。
ただし、デーモンの状態の行はエラーの文をそのまま含む（`tray.rs` の `format_daemon_status_row`）ので、`&` が入りうる。
`header_label` は、メニューのほかにツールチップにも使われる（`tray_native.rs` の `with_tooltip` と `set_tooltip`）。

`TRAY_LABEL_STOP_ENGINE_AND_QUIT` を参照するのは `tray_native.rs` だけで、この定数の値を比べるテストはない。

## 実装すること

### 1. 中身の大きさを保存する

`WindowBoundsConfig` の `width` と `height` は、タイトルバーと枠を含まない、中身の大きさ（論理ピクセル）とする。
`x` と `y` は、`window.window_bounds()` が返す位置とする。
この組は、`WindowOptions` の `window_bounds` にそのまま渡せる値である。
Windows では、位置の保存と復元の計算も対称になる。
Linux で保存する位置は、通常の状態では今と同じ値である。

保存する値は、純粋関数 `persisted_window_bounds` で作る。
`lifecycle.rs` の `observe_window_bounds` は、`window.window_bounds()` と `window.viewport_size()` をこの関数に渡し、`Some` のときだけ保存する。
`viewport_size()` は、監視のコールバックより前に `content_size()` で更新される（`gpui-0.3.0/src/window.rs:3455-3471`）。

最大化と全画面の間は保存しない。
次の起動では、最後の通常の位置と大きさで開く。
ただし、X11 の全画面は `Windowed` として届くので、今と同じく保存される。

### 2. macOS だけの枠の補正を消す

復元では、保存した値を `WindowOptions` に渡すだけにする。
`main.rs` の `apply_macos_window_frame`、`macos_cocoa_screen_rect`、`InitialWindowPlacement::macos_frame` を消す。
複数の画面の位置は、gpui が対象の画面の原点を足して求める（`gpui_platform_macos-0.3.0/src/window.rs:1104-1109`）。

ディスプレイの選びかた、画面外の判定、既定の 1360×860 は、[ADR 0031](0031-desktop-window-bounds-persistence-and-multidisplay-restore.md) のまま変えない。

### 3. すでに伸びた保存値は変換しない

すでに保存された値は、そのまま中身の大きさとして読む。
何回伸びたかは保存値から分からず、元の大きさには戻せないからである。

そのため、macOS では、更新後の最初の起動でもう一度だけタイトルバーの分だけ高くなり、その後は変わらない。
利用者が一度大きさを直せば、その大きさが保たれる。

### 4. メニューの文字の `&` を表示の層で `&&` にする

純粋関数 `escape_menu_text` を `tray.rs` に置き、`&` をすべて `&&` に置き換える。
`tray_native.rs` は、メニューの項目を作るときと `set_text` を呼ぶときに、固定の文字と変わる文字のすべてをこの関数に通す。

定数、`TrayMenuSnapshot`、ツールチップの文字は変えない。
`&&` は muda の書きかたなので、muda に渡す場所だけで使う。

### 5. 仕様書とロードマップを直す

`docs/specifications.md` に、次の二つを書く。

- 保存する大きさは中身の大きさであり、最大化と全画面の間は、X11 の全画面を除いて保存しないこと。今の仕様書には、保存する値の意味の記述がない。
- トレイメニューの節に、メニューの文字の `&` をそのまま表示すること。

`docs/roadmap.md` の「手で確かめる項目」に、Windows と Linux の画面で、起動し直しても位置と大きさが変わらないことと、メニューの `&` の表示を足す。

## 実装しないこと

- 最大化と全画面の状態の保存。[ADR 0031](0031-desktop-window-bounds-persistence-and-multidisplay-restore.md) と同じく対象にしない。
- 復元するときに、大きさを画面に収める処理。
- `config.toml` の形の変更と、保存値の版の番号。
- メニューのニーモニックの割り当て。

## 型とデータ構造

`WindowBoundsConfig` のフィールドは変えず、説明のコメントだけを直す。
足す関数は次の二つである。

```rust
/// 保存する値を作る。最大化、全画面、320×240 未満のときは `None`。
pub fn persisted_window_bounds(
    window_bounds: gpui::WindowBounds,
    content_size: gpui::Size<gpui::Pixels>,
    display_uuid: Option<String>,
) -> Option<voxid::config::WindowBoundsConfig>;

/// muda に渡すメニューの文字を作る。`&` を `&&` に置き換える。
pub fn escape_menu_text(text: &str) -> String;
```

## 不変条件

- `I1`: `persisted_window_bounds` は、`Windowed(b)` と 320×240 以上の `content_size` に対して、位置が `b.origin`、大きさが `content_size` の値を返す。`b.size` は結果に影響しない。
- `I2`: `persisted_window_bounds` は、`Maximized`、`Fullscreen`、または幅が 320 未満か高さが 240 未満の `content_size` に対して `None` を返す。
- `I3`: 開いたウィンドウの中身が渡した大きさになり、枠の左上が渡した位置になるとき、保存、復元、保存と続けても `WindowBoundsConfig` の値は変わらない。
- `I4`: どの文字列 `s` でも、`escape_menu_text(s)` に「`&&` は `&` にし、一つの `&` は取り除く」という muda の規則を当てると、`s` に戻る。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `Windowed`、枠 1360×892、中身 1360×860 | 大きさ 1360×860 の `Some` | `I1` |
| 中身 320×240 | `Some` | `I1` |
| 中身 319×240、または 320×239 | `None` | `I2` |
| `Maximized`、`Fullscreen` | `None` | `I2` |
| 中身 1360×860 を保存し、タイトルバー 32 で開く模型を 3 回くり返す | 3 回とも 1360×860 | `I3` |
| `""`、`"Quit GUI"` | 入力と同じ | `I4` |
| `"&"` | `"&&"` | `I4` |
| `"Stop Engine & Quit"` | `"Stop Engine && Quit"` | `I4` |
| `"a&&b"` | `"a&&&&b"` | `I4` |

## 受けいれ条件

- `A1`（自動）: `I1` から `I4` のテストが通る。
- `A2`（自動）: `native-window` と `system-tray` を有効にしたビルドが通り、`apply_macos_window_frame` と `macos_cocoa_screen_rect` がコードに残っていない。
- `A3`（macOS の画面）: 大きさを直してから 3 回起動し直しても、枠の位置と大きさが変わらない。
- `A4`（macOS の画面）: 全画面のまま終了して起動し直すと、全画面にする前の位置と大きさで開く。
- `A5`（macOS の画面）: メニューに `Stop Engine & Quit` と表示される。
- `A6`（複数の画面がある macOS）: 主でない画面に置いて起動し直すと、同じ画面の同じ位置と大きさで開く。

## テスト設計

`I1` から `I4` は、画面を使わない単体テストで確かめる。
先にテストを書き、失敗を見てから実装する。

- `root_adr0234_i1_saves_content_size_not_frame_size`
- `root_adr0234_i2_skips_maximized_fullscreen_and_too_small`
- `root_adr0234_i3_height_is_stable_over_three_restarts`: 枠の高さを「中身 + 32」とする模型で、保存と復元をくり返す。
- `root_adr0234_i4_escaped_menu_text_round_trips`: muda の規則をテストの中に書き、表の入力で確かめる。

gpui のテスト用ウィンドウは、`content_size()` が `bounds()` の大きさと同じ値を返す（`gpui-0.3.0/src/platform/test/window.rs:446-448`）。
そのため、このウィンドウを使うテストではタイトルバーの差を見つけられず、`A3` を画面で確かめる。

`A3` から `A6` は、`--features native-window,system-tray` のビルドを起動して確かめる。
`A3` と `A4` では、起動し直すたびに、枠の値と `config.toml` の `window_bounds` を記録する。
`A4` は、全画面へ移る途中の大きさが保存されないことの確かめを兼ねる。移る途中に gpui が `Fullscreen` を返す時点は、ソースからは決められなかった。

Windows と Linux の画面は、この ADR の受けいれ条件では確かめず、ロードマップの項目として残す。

## ほかの ADR との関係

採択してこの ADR をコミットした後に、[ADR 0031](0031-desktop-window-bounds-persistence-and-multidisplay-restore.md) のステータス行を次の値にする。
0031 は今 `accepted-pending` なので、`superseded-pending` に移す。

```
superseded-pending [{"part":"実装すること / 2. observe_window_bounds と GuiEngineBridge::set_window_bounds による保存","by":["docs/adr/0234-window-content-size-persistence-and-tray-ampersand.md"],"kind":"replace"},{"part":"実装すること / 4. macOS NSWindow スクリーン原点補正","by":["docs/adr/0234-window-content-size-persistence-and-tray-ampersand.md"],"kind":"replace"},{"part":"受けいれ条件 / A3","by":["docs/adr/0234-window-content-size-persistence-and-tray-ampersand.md"],"kind":"replace"}]
```

[ADR 0164](0164-system-tray-menubar-status-and-bypass.md) のステータス行は変えない。
0164 は項目の文字を `Stop Engine & Quit` と決めており、この ADR は表示をその決定に合わせる。

## トレードオフ

- `setFrame:display:` をウィンドウの生成の後に呼ぶ案は採らない。枠の大きさを保存したまま直せるが、開いた後に大きさが変わり、macOS だけの `unsafe` のコードも残る。
- 復元するときに枠の大きさを中身の大きさへ変換する案は採らない。更新後の最初の起動でも伸びないが、macOS だけの変換が要り、保存値の意味が OS ごとに分かれる。
- 画面に収める処理は足さない。画面より小さい範囲で伸びた値は、収める処理では直らない。
- 定数を `Stop Engine && Quit` に変える案は採らない。変更は 1 行で済むが、エラーの文の `&` は消えたままになり、ライブラリの書きかたが表示の文字の定義に入る。

## 参考文献

なし（調べたソースは「調査した事項」に書いた）。
