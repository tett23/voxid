# ADR 0058: 対応する LoopAudio / SeQueue 入力がない場合の BGM デッキ・SE パッド無効化

Status: superseded-pending [{"part":"LoopAudio 判定の対象（role == LoopAudioRole::Bgm に限定し、Foley のみの構成では BGM デッキが無効のまま維持されることの補足）","by":["docs/adr/0213-separate-foley-loops-from-bgm-deck.md"],"kind":"supplement"},{"part":"BGM デッキの有効の条件（実装すること / 1.、3. の BGM の部分、I1 と境界表の BGM の行、A1、A3 の BGM の部分）","by":["docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md"],"kind":"replace"}]

## 文脈

[ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) により、画面下部に BGM デッキおよび SE キュー・パッドが常設され、CLI・IPC・Local Bridge 経由の外部制御も導入された。しかし現状では、ミキサーの入力構成（`VoxidConfig::inputs`）に対応する `InputSourceKind::LoopAudio`（BGM 用）または `InputSourceKind::SeQueue`（SE 用）の入力が 1 つも登録または有効化されていない状態でも、画面下部の操作ボタンやショートカット、外部コマンドがそのまま発火できる。

音が鳴る経路が存在しない状態で操作を受け付けると、利用者は再生できない理由を把握できないまま空振り操作を繰り返すことになる。そのため、対応する入力チャンネルが存在しない間は GUI コントロールを明確な理由付きで無効化し、CLI・IPC・Local Bridge からの操作も安全に拒否する仕組みが求められる。

## 調査した事項

現在のリポジトリにおける関連実装を調査し、以下の事実を確認した。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)（655〜666 行目）の `InputSourceKind` は `Virtual`、`PhysicalDevice`、`Application`、`SystemAudio`、`LoopAudio`、`OneShotAudio`、`SeQueue` の 7 種別を定義し、`VoxidConfig::inputs` の各 `InputDevice` が `source_kind: InputSourceKind` と `enabled: bool` を保持している。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_bottom_bgm_se_deck`（7596〜7879 行目）は、`bgm_tracks()`（7401〜7413 行目）で `InputSourceKind::LoopAudio` を抽出してトラックボタンを並べるものの、`LoopAudio` 入力が空または無効であっても `Play` / `Stop`（`bgm-deck-play`）、遷移モード（`bgm-mode-instant` / `bgm-mode-fade`）、フェード秒数（`bgm-fade-dec` / `bgm-fade-inc`）のボタンをクリック可能のまま描画している。
- 同 `render_bottom_bgm_se_deck` の SE キュー・パッド領域および `handle_se_shortcut`（7530〜7550 行目）は、`VoxidConfig::inputs` に有効な `InputSourceKind::SeQueue` 入力が存在するかを判定しておらず、`se-pad-*` や `se-clr-*` のクリックおよびキーボードショートカットによる投入を抑止していない。
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) の `bgm_play`（803〜835 行目）、`bgm_stop`（838〜851 行目）、`bgm_set_fade`（878〜889 行目）、`se_enqueue`（892〜911 行目）、`se_clear_queue`（914〜919 行目）、および `handle_bgm_se_ipc_request`（961〜1006 行目）は、対応する有効な `LoopAudio` / `SeQueue` 入力の有無を検証せずに `EngineCommand` を送信する。

## 実装すること

本 ADR では、BGM デッキと SE キュー・パッドの有効条件をミキサー入力構成に連動させるため、以下の 3 点を実装する。

### 1. BGM デッキの有効条件と GUI 無効化 (`crates/voxid-gui`)

`VoxidConfig::inputs` に `enabled == true` かつ `source_kind == InputSourceKind::LoopAudio` の入力が少なくとも 1 つ存在する場合のみ、BGM デッキを有効とする。有効な `LoopAudio` 入力が存在しない場合（空構成や全入力無効を含む）は、`Play` / `Stop`・トラック選択・遷移モード（`Instant` / `Fade`）・フェード秒数（`-0.5s` / `+0.5s`）のすべてのコントロールを disabled 見た目で描画し、クリックハンドラおよび内部メソッド（`bgm_play` / `bgm_stop` / `bgm_switch_track` / `bgm_set_transition_mode` / `bgm_set_fade_seconds`）によるコマンド発火を抑止する。あわせて、デッキ領域に「Add a Loop Audio input to enable BGM Deck」等の無効理由メッセージを表示する。

### 2. SE キュー・パッドの有効条件と GUI 無効化 (`crates/voxid-gui`)

`VoxidConfig::inputs` に `enabled == true` かつ `source_kind == InputSourceKind::SeQueue` の入力が存在しない場合、SE パッド領域全体を無効化し、「Add an SE Queue input to enable SE Pads」等の無効理由メッセージを表示する。さらに、SE キュー定義が複数ある場合でも、対象ボタンの `queue_id` または Clear 対象の `queue_id` に一致する有効な `SeQueue` 入力が存在しない場合は、該当 SE パッド・Clear ボタン・`handle_se_shortcut` によるグローバル SE キーボードショートカット投入を無効状態（disabled 見た目＋投入抑止）とする。

### 3. CLI / IPC / Local Bridge における入力存在検証 (`crates/voxid`, `crates/voxid-cli`)

`AudioEngineRuntime` の BGM 操作（`bgm_play`、`bgm_stop`、`bgm_switch`、`bgm_set_fade`）および SE 操作（`se_enqueue`、`se_clear_queue`）の入口で、それぞれ有効な `LoopAudio` 入力または対象 `queue_id` に一致する有効な `SeQueue` 入力の存在を検証する。条件を満たさない場合、`EngineCommand` をオーディオスレッドへ送信せず `Err(EngineError::InvalidConfig(...))` を返し、IPC（`handle_bgm_se_ipc_request`）、`voxid-cli`、および Local Bridge（HTTP/WebSocket）経由でもエラー応答として安全に拒否する。なお、`se_queue_status` の読み取り照会は空配列または現状スナップショットの参照のみであり、状態変更を伴わないため拒否対象に含めない。

## 実装しないこと

- BGM デッキまたは SE パッドの無効時に、自動で `LoopAudio` や `SeQueue` 入力チャンネルをミキサーへ暗黙追加する処理。
- `OneShotAudio`（単発アセット再生）のサイドバー UI や既存動作の変更。

## 不変条件

- `I1`: `VoxidConfig::inputs` に `enabled == true` かつ `source_kind == InputSourceKind::LoopAudio` の入力が存在しない場合、BGM デッキのすべての操作コントロール（`Play` / `Stop`、トラック選択、遷移モード切替、フェード秒数調整）は GUI 上で disabled 状態となりクリック発火が抑止され、GUI・CLI・IPC・Local Bridge 経由の BGM 制御要求は `EngineCommand` を送信せずエラー応答を返す。
- `I2`: `VoxidConfig::inputs` に `enabled == true` かつ `source_kind == InputSourceKind::SeQueue` の入力が存在しない場合、または操作対象の `queue_id` に一致する有効な `SeQueue` 入力が存在しない場合、該当する SE パッド・Clear ボタン・グローバル SE キーボードショートカットによる投入は GUI 上で disabled 状態となり発火が抑止され、GUI・CLI・IPC・Local Bridge 経由の `SeEnqueue` / `SeClearQueue` 要求は `EngineCommand` を送信せずエラー応答を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `inputs` が空の構成で BGM Play / Stop / Fade 操作や `bgm play` IPC を実行 | GUI コントロールは disabled かつ理由文言を表示し、IPC/CLI/Bridge はエラー応答を返す | I1 |
| `LoopAudio` 入力が 1 つあるが `enabled == false` の構成で BGM 操作を実行 | GUI コントロールは disabled かつ理由文言を表示し、IPC/CLI/Bridge はエラー応答を返す | I1 |
| `LoopAudio` 入力が 1 つ以上あり `enabled == true` の構成で BGM 操作を実行 | BGM デッキのコントロールが有効化され、コマンドが正常に受理される | I1 |
| `SeQueue` 入力が 0 件（または全て `enabled == false`）の構成で SE パッド・ショートカット・`se trigger` を実行 | SE パッドと Clear は disabled かつ理由文言を表示し、ショートカットと IPC/CLI/Bridge は拒否される | I2 |
| `SeQueue` 入力 `se-1` のみ有効で、別キュー `se-2` 向けの SE パッドまたは `se clear se-2` を実行 | `se-1` 向け操作は有効、`se-2` 向けパッド・Clear・ショートカット・IPC/CLI/Bridge は拒否される | I2 |

## 受けいれ条件

- `A1` (`adr0058_a1_bgm_deck_disabled_without_loop_audio`): 有効な `LoopAudio` 入力が存在しない構成で BGM デッキの全コントロールが disabled 表示・操作抑止され、「Add a Loop Audio input to enable BGM Deck」等の理由メッセージが表示されることを検証する。
- `A2` (`adr0058_a2_se_pads_disabled_without_se_queue`): 有効な `SeQueue` 入力が存在しない構成（および対象 `queue_id` に一致する有効入力が無い場合）で SE パッド・Clear ボタン・ショートカットが無効化され、「Add an SE Queue input to enable SE Pads」等の理由メッセージが表示されることを検証する。
- `A3` (`adr0058_a3_external_bgm_se_commands_rejected_without_matching_input`): CLI・IPC・Local Bridge 経由で対応入力が無い状態での BGM / SE 操作がエラー応答として安全に拒否されることを検証する。

## テスト設計

各クレートの結合テストに以下のテストケースを追加し、GUI 状態・ショートカット・ランタイム・IPC/Local Bridge の各経路を検証する。

- `adr0058_i1_a1_bgm_deck_disabled_when_no_enabled_loop_audio`: `LoopAudio` 入力なし／無効構成で BGM デッキの全操作が無効化され、理由文言が表示され、有効な `LoopAudio` 追加で有効化されることを検証する（`I1`, `A1`）。
- `adr0058_i2_a2_se_pads_and_shortcuts_disabled_when_no_matching_se_queue`: `SeQueue` 入力なし構成および別 `queue_id` のみ有効な構成で、対象 SE パッド・Clear ボタン・`handle_se_shortcut` が抑止され、理由文言が表示されることを検証する（`I2`, `A2`）。
- `adr0058_i1_i2_a3_ipc_and_bridge_reject_bgm_se_without_matching_input`: `AudioEngineRuntime` の `bgm_play` / `bgm_stop` / `bgm_set_fade` / `se_enqueue` / `se_clear_queue` および `handle_bgm_se_ipc_request` が、対応する有効入力がない場合に `EngineError::InvalidConfig` / `IpcResponse::Error` を返すことを検証する（`I1`, `I2`, `A3`）。

## トレードオフ

常設の BGM デッキ・SE パッド領域を「非表示」にするのではなく「理由メッセージ付きで disabled 表示」とすることで、画面レイアウトの急激なジャンプを防ぎ、利用者がどの入力種別を追加すれば機能が有効になるかを即座に発見できる。一方で、最小構成のユーザーにも下部バーの占有高さは残るため、既存の折りたたみ操作（`se-panel-collapse`）は維持する。

## 参考文献

- [ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
