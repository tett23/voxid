# ADR 0047: フォーリー録音ボタンの独立強調配置と Recorded カテゴリ表記の統一

Status: superseded-pending [{"part":"実装すること / 2. (録音ボタン自体は pill_button より大きいクリック領域)","by":["docs/adr/0235-unify-control-height-and-group-port-row.md"],"kind":"replace"}]

## 文脈

Voxid はフォーリー収録用途において、トップバーの録音操作を起点に音声を録音し、録音済みファイルをアセットブラウザへ取り込む体験を提供する（[ADR 0026](0026-audio-recording-and-output-directory.md)）。しかし、現在の GUI では録音アクションと録音済みアセットカテゴリの双方が同じ `"REC"` という短い表記を用いており、画面上の意味が衝突している。

さらに、トップバーの録音ボタンはスナップショット切替やプロファイル切替などと同列の通常 `pill_button` として配置されている。そのため、フォーリー収録で最も頻繁に押す主要操作でありながら視認性と押下領域が弱く、現在の録音ターゲットもボタンの近くで確認できない。

この 2 つの問題を解消するため、録音済みカテゴリ表記を `"Recorded"` へ統一し、トップバーの録音ボタンを独立した目立つトランスポート領域へ分離する。

## 調査した事項

`.worktrees/adr-proposals` の [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) を調査し、以下の事実を確認した。

- トップバーの左側コントロール列 `left_controls`（[app.rs](../../crates/voxid-gui/src/app.rs#L2288-L2390)）は、高さ `44 px` のトップバー（[app.rs](../../crates/voxid-gui/src/app.rs#L2446-L2456)）内に `snapshot-cycle`（[app.rs](../../crates/voxid-gui/src/app.rs#L2301)）、`profile-cycle`（[app.rs](../../crates/voxid-gui/src/app.rs#L2309)）、`master-bypass`（[app.rs](../../crates/voxid-gui/src/app.rs#L2317)）、`howling-guard-mode`（[app.rs](../../crates/voxid-gui/src/app.rs#L2332)）と同列に `recording-toggle`（[app.rs](../../crates/voxid-gui/src/app.rs#L2361-L2379)）を配置している。
- `recording-toggle` は共通関数 `pill_button`（[app.rs](../../crates/voxid-gui/src/app.rs#L7822-L7838)）で描画されており、待機時は `"REC"`（[app.rs](../../crates/voxid-gui/src/app.rs#L2371)）、ブラウザ試用モード時は `"REC (Desktop Only)"`（[app.rs](../../crates/voxid-gui/src/app.rs#L2364)）、録音中は `Stop (MM:SS)`（[app.rs](../../crates/voxid-gui/src/app.rs#L2365-L2369)）を表示する。アクティブ時の配色は `pill_button` 共通の `ACCENT_BLUE` 枠と `0x1d4ed8` 背景である。
- 録音ターゲット選択 UI（`rec-target-monitor`、`rec-target-in-{idx}`、`rec-target-bus-{idx}`）は `Settings` パネル内（[app.rs](../../crates/voxid-gui/src/app.rs#L7290-L7330)）にのみ存在し、トップバーの録音ボタン付近には録音ターゲットの表示および直接の設定導線が無い。
- アセットブラウザのカテゴリフィルタタブでは `asset-cat-rec`（[app.rs](../../crates/voxid-gui/src/app.rs#L3105-L3126)）が `"Recorded"`（[app.rs](../../crates/voxid-gui/src/app.rs#L3107)）と表示されている。
- 一方、マニュアルアセット登録フォームのカテゴリ選択では `manual-cat-rec`（[app.rs](../../crates/voxid-gui/src/app.rs#L3376-L3390)）が `small_toggle("manual-cat-rec", "REC", ...)`（[app.rs](../../crates/voxid-gui/src/app.rs#L3377-L3382)）となっており、録音ボタンと同じ `"REC"` 表記が残っている。

## 実装すること

### 1. `AudioAssetCategory::Recorded` 表記の `"Recorded"` への統一

アセットブラウザのフィルタタブ（`asset-cat-rec`）およびマニュアル登録フォームのカテゴリ選択（`manual-cat-rec`）において、`AudioAssetCategory::Recorded` の表示ラベルをすべて `"Recorded"` に統一する。短縮表記の `"Rec'd"` や録音アクションと紛らわしい `"REC"` はカテゴリ名として用いない。

### 2. トップバーの独立録音トランスポート領域とターゲット導線

トップバー内の `recording-toggle` を通常の `pill_button` 列（`snapshot-cycle` や `profile-cycle` 等の設定・状態群）から視覚的に分離し、独立したトランスポート領域として配置する。

録音ボタン自体は `pill_button` より大きいクリック領域とホバー時の視認性変化を備え、状態に応じて次の専用アクセントで描画する。

- **待機時（デスクトップ）**: ラベルを `"● REC"` とし、ローズ/レッド系の枠線と文字色（`ACCENT_RED` 相当）で強調する。
- **録音中**: ラベルを `"■ Stop (MM:SS)"` とし、レッド塗りつぶし背景（`ACCENT_RED` 相当）と高コントラストな文字色で録音中であることを即座に判別できるようにする。
- **ブラウザ試用モード**: 従来の `"REC (Desktop Only)"` 相当の無効状態表示を維持し、クリック時はローカル WAV 録音不可の通知を出す既存挙動を保つ。

あわせて、録音ボタンと隣接する位置に現在の録音ターゲット（`RecordingTarget` の要約ラベル）を表示し、クリックで録音ターゲットや出力先を設定できる `Settings` パネルへ直接遷移できる導線を設ける。既存の `recording-toggle` 要素 ID と `toggle_recording` の挙動は維持する。

## 実装しないこと

- 録音フォーマット、保存先ディレクトリ解決、WAV ファイル出力処理（[ADR 0026](0026-audio-recording-and-output-directory.md) の領域）の変更。
- `AudioAssetCategory` 列挙型やアセットメタデータの永続化スキーマ変更。
- トップバーの高さ大幅拡大や、2 段構成へのレイアウト変更。

## 不変条件

- `I1`: `AudioAssetCategory::Recorded` に対応する UI カテゴリ選択要素（フィルタタブ `asset-cat-rec` およびマニュアル登録フォーム `manual-cat-rec`）の表示ラベルは常に `"Recorded"` であり、`"REC"` または `"Rec'd"` を表示しない。
- `I2`: トップバーの録音トランスポート領域は `recording-toggle` と録音ターゲット表示/設定導線を隣接配置し、`recording-toggle` は待機時に `"● REC"`（ブラウザ試用モード時は `"REC (Desktop Only)"`）の非塗りつぶしレッド/ローズ強調スタイル、録音中に `"■ Stop (MM:SS)"` のレッド塗りつぶしスタイルで描画する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| アセットブラウザとマニュアル登録フォームを描画 | `asset-cat-rec` と `manual-cat-rec` の双方が `"Recorded"` を表示する | `I1` |
| デスクトップ環境で録音待機状態のトップバーを描画 | 独立トランスポート領域に `"● REC"`（レッド/ローズ枠＋文字）と録音ターゲット導線が隣接表示される | `I2` |
| デスクトップ環境で録音開始後 `65_000 ms` 経過した状態を描画 | `recording-toggle` がレッド塗りつぶしスタイルで `"■ Stop (01:05)"` を表示する | `I2` |
| ブラウザ試用モードでトップバーを描画 | `recording-toggle` が `"REC (Desktop Only)"` を表示し、クリックしても録音開始しない | `I2` |

## 受けいれ条件

- `A1`: アセットブラウザのカテゴリフィルタタブおよびマニュアル登録フォームのカテゴリ選択ボタンがともに `"Recorded"` と表示され、`"REC"` 表記が残っていない。
- `A2`: トップバーの録音ボタンが通常 `pill_button` 群から分離したトランスポート領域として描画され、待機時（`"● REC"`）と録音中（`"■ Stop (MM:SS)"`）の視覚的差異および隣接する録音ターゲット表示/設定導線が機能する。
- `A3`: `cargo test -p voxid-gui` がパスする。

## テスト設計

`crates/voxid-gui` のテストで以下を検証する。

- `ADR 0047 I1, A1`: アセットブラウザおよびマニュアル登録フォームを開いた状態で `asset-cat-rec` と `manual-cat-rec` のラベルが `"Recorded"` であることを確認する GUI テスト。
- `ADR 0047 I2, A2`: 録音待機時と録音中（経過時間あり）で `recording-toggle` のラベル（`"● REC"` / `"■ Stop (MM:SS)"`）とスタイル、および隣接する録音ターゲット表示/設定導線クリックによる設定パネル遷移を確認する GUI テスト。

## トレードオフ

トップバーに録音ボタン用の独立領域と録音ターゲット表示/設定導線を設けることで、横方向のスペースをわずかに多く消費する。しかし、ターゲット名は短縮ラベルで表示し、既存の `Settings` モーダルを編集先として再利用することで幅の増加を最小限に抑えられるため、フォーリー収録時の視認性と誤操作防止の利点が上回る。

## 参考文献

- [ADR 0019: オーディオアセットブラウザと入力へのドラッグ登録](0019-audio-asset-browser-and-drag-to-input.md)
- [ADR 0026: オーディオ録音と保存先ディレクトリ](0026-audio-recording-and-output-directory.md)
