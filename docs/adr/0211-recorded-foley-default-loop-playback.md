# ADR 0211: Recorded（フォーリー）アセットの入力追加時における既定のループ再生化

Status: superseded [{"part":"実装すること / 2., I2, 境界表, A2（Recorded 追加先は BGM デッキではなく foley-loops-card へ分離）","by":["docs/adr/0213-separate-foley-loops-from-bgm-deck.md"],"kind":"replace"},{"part":"Recorded を入力に足すときの既定","by":["docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md"],"kind":"replace"}]

## 文脈

[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) では、音声アセットを `Bgm`、`Sfx`、および `Recorded`（フォーリー）の 3 カテゴリに分類し、アセットブラウザから入力チャンネルへ追加する際の既定種別を `resolve_drop_source_kind` で定めた。
同 ADR は録音済み音声にセリフや単発効果音が含まれる前提を置き、`Recorded` の既定を `InputSourceKind::OneShotAudio`（`auto_play = false`）とした。

しかし、実際のフォーリー収録および環境音運用では、録音した素材を入力チャンネルへ配置した直後から継続的なループ再生として鳴らし、ミックスや他チャンネルとのバランス調整に使いたい場面が多い。
単発効果音のトリガー用途にはすでに下部 SE デッキのパッド登録（[ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md) の `+ SE` や [ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) の SE キュー D&D）が用意されており、入力チャンネル追加側では即座にループ再生が始まるほうが作業効率に合致する。

したがって本 ADR では、アセットブラウザの `+` ボタン、サイドバー領域、およびノードエディタから `Recorded` アセットを入力チャンネルへ追加する際の既定を `InputSourceKind::LoopAudio`（`auto_play = true`）へ変更し、あわせて UI の再生状態同期および既存機能との境界を定める。

## 調査した事項

`main`（コミット `bea58ad`）のソースコード、テスト、および関連 ADR を調査し、以下の事実を確認した。

### 1. `resolve_drop_source_kind` と入力チャンネル追加経路

`resolve_drop_source_kind`（[crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs#L240-L253)）は、現在 `loop_override` が `None` のときに `matches!(category, AudioAssetCategory::Bgm)` のみでループ有効を判定している。
そのため、`AudioAssetCategory::Recorded` に `loop_override = None` を渡した場合は `(InputSourceKind::OneShotAudio, false)` が返る。

同関数を呼び出す `GuiEngineBridge::add_file_audio_input_from_asset`（[crates/voxid-gui/src/bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L225-L252)）は、235 行目で取得した `(source_kind, auto_play)` を用いて `InputDevice` を生成し、`apply_structural_config`（`load_file_sources` 経由の `EngineCommand::LoadFileClip { auto_play }` 送信を含む、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L530-L535)）と `config.toml` 保存を実行する。
このメソッドの呼び出し元は、`VoxidApp::add_asset_to_input`（[crates/voxid-gui/src/app/driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1884-L1916)、1895 行目）と `VoxidApp::drop_asset_on_node_editor`（[crates/voxid-gui/src/node_editor/interaction.rs](../../crates/voxid-gui/src/node_editor/interaction.rs#L1236-L1285)、1260 行目）の 2 箇所であり、いずれも `loop_override` に `None` を渡している。
具体的には、アセット行の `+` ボタン（`asset-add-{id}`、[assets_sidebar.rs](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L612)）、`assets-input-drop-zone`（[assets_sidebar.rs](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L644)）、サイドバーの入力グループ枠（[sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L151)）および未割当入力領域（[sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L470)）が `add_asset_to_input` を呼び、ノードエディタキャンバスへの D&D が `drop_asset_on_node_editor` を呼ぶ。

### 2. GUI 側の `file_loop_playing` 同期と `auto_play` の扱い

GUI 側で各 `LoopAudio` 入力の再生中表示（サイドバー行 `ch-play-{cid}`、[sidebar.rs](../../crates/voxid-gui/src/app/views/sidebar.rs#L1034-L1052) およびインスペクタ `insp-loop-play`、[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L336-L371)）を支える状態マップは `VoxidApp::file_loop_playing`（[app/mod.rs#L367](../../crates/voxid-gui/src/app/mod.rs#L367) および [app/mod.rs#L1466](../../crates/voxid-gui/src/app/mod.rs#L1466)）である。
ところが、`add_asset_to_input`（[driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1897-L1899)）と `drop_asset_on_node_editor`（[node_editor/interaction.rs](../../crates/voxid-gui/src/node_editor/interaction.rs#L1268-L1270)）の双方が `if entry.category == AudioAssetCategory::Bgm { self.file_loop_playing.insert(..., true); }` と `Bgm` のみを直接判定している。

そのため、`resolve_drop_source_kind(AudioAssetCategory::Recorded, None)` だけを `(InputSourceKind::LoopAudio, true)` に変えると、エンジンは `auto_play = true` でループ再生を開始する一方、`file_loop_playing` には `true` が記録されず、UI が未再生（`"Play"`）と誤表示する不整合が生じる。
なお、`add_picked_file_input`（[driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1310-L1312)）では `if source_kind == InputSourceKind::LoopAudio { self.file_loop_playing.insert(str_id.clone(), auto_play); }` としており、`resolve_drop_source_kind` の戻り値と揃える余地がある。

一方、並行起案中の [ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) は、画面下部の BGM デッキ（`bgm-deck-card`）へドラッグ＆ドロップする経路に新設予定の専用メソッド `GuiEngineBridge::add_bgm_track_from_asset`（`auto_play = false` 固定）と `VoxidApp::add_asset_to_bgm_deck`（`file_loop_playing.insert(created_id, false)`）を定めている。
また、`is_bgm_deck_enabled`（[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L150-L154)）は有効な `LoopAudio` 入力の存在で判定し、`bgm_tracks`（[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L186-L198)）は `InputSourceKind::LoopAudio` 入力を列挙するため、`LoopAudio` として追加された `Recorded` 入力は BGM デッキを有効化した上でトラック一覧にも現れる。

### 3. SE パッド、ワンショット導線、モード切替トグル、および既存テストへの影響

アセット行の `+ SE` ボタン（[assets_sidebar.rs](../../crates/voxid-gui/src/app/views/assets_sidebar.rs#L578-L598)）は `VoxidApp::add_asset_as_se_button`（[driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1919-L1935)）から `GuiEngineBridge::add_se_button_from_asset`（[bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L290-L346)）を呼び出し、`resolve_drop_source_kind` を通らずに `SeButtonConfig`（`SeQueue` 向けワンショットパッド）を登録する。
一方、`oneshot_inputs`（[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L441-L459)）は `InputSourceKind::OneShotAudio` のみを抽出するため、`LoopAudio` として追加された `Recorded` 入力は下部 SE デッキの補助行 `se-oneshot-strip`（[bgm_se.rs](../../crates/voxid-gui/src/app/views/bgm_se.rs#L1363-L1395)）およびインスペクタの `insp-add-to-se-pad`（[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L424-L436)）には現れない。
既存のファイル音源入力の再生モード切替は、ブリッジ層の `GuiEngineBridge::set_file_playback_loop_enabled`（[bridge/assets.rs](../../crates/voxid-gui/src/bridge/assets.rs#L357-L366)、設定と再生状態の更新のみ）および GUI 層の `VoxidApp::toggle_file_loop_mode`（[driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1696-L1710)、`file_loop_playing` の同期を含む）が担い、インスペクタでは `LoopAudio` 時に `insp-loop-mode`（[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L373-L386)）、`OneShotAudio` 時に `insp-oneshot-loop`（[inspector.rs](../../crates/voxid-gui/src/app/views/inspector.rs#L438-L451)）が描画されているため、入力追加後に `insp-loop-mode` で `OneShotAudio` へ切り替えることで `se-oneshot-strip` および `insp-add-to-se-pad` へ復帰できる。
なお、`drop_asset_on_node_editor`（[node_editor/interaction.rs](../../crates/voxid-gui/src/node_editor/interaction.rs#L1236)）と `toggle_file_loop_mode`（[driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1696)）は現在 `pub(crate)` であるため、統合テストから直接検証するには `pub` 化が必要である。

既存テストを網羅的に検索し、関連テストへの影響を調べた結果は次の表のとおりであり、`Recorded` の `OneShotAudio` 既定に依存している箇所は `adr0019` の 2 ファイルのみであった。

| ファイルと行 | 現在の検証内容 | 本 ADR での影響 |
| --- | --- | --- |
| [crates/voxid/tests/adr0019_asset_catalog.rs](../../crates/voxid/tests/adr0019_asset_catalog.rs#L103-L118) | `resolve_drop_source_kind(AudioAssetCategory::Recorded, None)` が `(InputSourceKind::OneShotAudio, false)` であることを検査 | 既定期待値を `(InputSourceKind::LoopAudio, true)` へ変更し、`Some(false)` 上書きも検証する必要がある |
| [crates/voxid-gui/tests/adr0019_gui_asset_browser.rs](../../crates/voxid-gui/tests/adr0019_gui_asset_browser.rs#L90-L124) | `add_file_audio_input_from_asset(&rec_entry, Some("g1"), None)` が `OneShotAudio`（`auto_play == false`）になること、その後 `set_file_playback_loop_enabled(&rec_id, true)` で `LoopAudio` になることを検査 | 既定期待値を `LoopAudio`（`auto_play == true`）へ変更し、逆に `false` への切替と `Some(false)` を検証する必要がある |
| [crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs](../../crates/voxid-gui/tests/adr0070_gui_recorded_asset_sync.rs#L151-L155) | 録音停止後に `add_asset_to_input(&entry, None)` を呼び、`last_error == None` とチャンネル数 +1 を検査 | `InputSourceKind` 自体はアサートしておらず、そのまま通過する |
| [crates/voxid-gui/tests/adr0076_gui_se_queue_and_deck.rs](../../crates/voxid-gui/tests/adr0076_gui_se_queue_and_deck.rs#L253-L299) | `Recorded` エントリを `add_asset_as_se_button` へ渡し、`SeButtonConfig` 登録と発音を検査 | `resolve_drop_source_kind` を使わないため影響を受けない |
| [crates/voxid-gui/tests/adr0088_waveform_continuity.rs](../../crates/voxid-gui/tests/adr0088_waveform_continuity.rs#L47-L51) | `ALLOWED_STRUCTURAL_CALLERS` の関数名リストに `add_file_audio_input_from_asset` 等を含むのみ | 関数名は不変であり影響を受けない |

その他の `Recorded` 関連テスト（`adr0020`、`adr0026`、`adr0047`、`adr0063`、`adr0128`）はディレクトリ走査や表記統一等を検査しており、`resolve_drop_source_kind` の既定値には依存しない。

なお、[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) の現在のステータスは `Status: accepted-pending`（3 行目）である。

## 実装すること

### 1. `resolve_drop_source_kind` の `Recorded` 既定値変更

[crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs#L240-L253) の `resolve_drop_source_kind(category, loop_override)` を変更し、`loop_override` が `None` のときのループ判定を `matches!(category, AudioAssetCategory::Bgm | AudioAssetCategory::Recorded)` とする。
これにより、`Recorded` カテゴリの既定戻り値は `(InputSourceKind::LoopAudio, true)`（`auto_play = true`）となる。

一方、`Bgm` の既定 `(InputSourceKind::LoopAudio, true)` と `Sfx` の既定 `(InputSourceKind::OneShotAudio, false)` は変更しない。
また、`loop_override` が `Some(false)` のときは `Recorded` や `Bgm` であっても `(InputSourceKind::OneShotAudio, false)` を返し、`Some(true)` のときは `Sfx` であっても `(InputSourceKind::LoopAudio, true)` を返す既存の明示上書き契約を維持する。

### 2. GUI 側の `file_loop_playing` 同期整合と `ADR 0209` との棲み分け

`VoxidApp::add_asset_to_input`（[crates/voxid-gui/src/app/driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1897-L1899)）および `VoxidApp::drop_asset_on_node_editor`（[crates/voxid-gui/src/node_editor/interaction.rs](../../crates/voxid-gui/src/node_editor/interaction.rs#L1268-L1270)）における `file_loop_playing` の更新条件を、`entry.category == AudioAssetCategory::Bgm` のハードコードから `resolve_drop_source_kind(entry.category, None)` の判定結果に基づく更新へ改める。
具体的には、`let (source_kind, auto_play) = resolve_drop_source_kind(entry.category, None);` を参照し、`source_kind == InputSourceKind::LoopAudio` のときに `self.file_loop_playing.insert(id, auto_play);` を実行する。

この変更により、`Recorded` アセットを `+` ボタン、サイドバーの入力とグループの領域への D&D、またはノードエディタへの D&D で追加した直後に、`AudioEngineRuntime` の `auto_play = true` と GUI 側の `file_loop_playing.get(&id) == Some(&true)`（`Stop` 表示）が一致する。
対して、[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) で新設予定の `bgm-deck-card` へのドロップ追加（`add_bgm_track_from_asset` および `add_asset_to_bgm_deck`）は `resolve_drop_source_kind` を使わず `auto_play = false` と `file_loop_playing.insert(id, false)` を明示維持するため、両経路は役割を分けたまま衝突しない。
あわせて、[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) が定める `ADR 0200` 単一ポインタ代替（BGM デッキ追加の代替導線）においても、`Recorded` カテゴリは `+` ボタン（`asset-add-{id}`）の 1 クリックのみで `LoopAudio` として BGM デッキ（`is_bgm_deck_enabled` 有効化を含む）へ登録される前提と整合し、`insp-oneshot-loop` を介する 2 クリック代替は `Sfx` カテゴリのみに適用される。

### 3. 既存設定、SE パッド、およびワンショット導線の維持と増築防止チェック

後方互換性と既存ワークフローを保護するため、次の 4 点を維持および明示する。

- **既存 `config.toml` の非マイグレーション**: 既に `config.toml` に保存されている `OneShotAudio` 入力は、`Recorded` 由来のファイルであっても読込時や構造更新時に `LoopAudio` へ自動変換しない。
- **SE パッド直接登録の維持**: `SeButtonConfig`（`SeQueueConfig` / `InputSourceKind::SeQueue`）および `+ SE`（`asset-add-se-{id}`）/ SE デッキドロップの登録経路は変更せず、ワンショットキューのまま維持する。
- **`OneShotAudio` 関連 UI 導線への影響と復帰**: `Recorded` を入力チャンネルへ追加すると `LoopAudio` として `is_bgm_deck_enabled` が有効化し `bgm_tracks` に現れる一方、`oneshot_inputs` が `OneShotAudio` のみを対象とするため、下部 SE デッキの `se-oneshot-strip` およびインスペクタの `insp-add-to-se-pad` には表示されなくなる。ただし、`+ SE` ボタンからの直接登録は継続でき、入力追加後でもインスペクタの `insp-loop-mode`（`toggle_file_loop_mode(cid, false)`）で `OneShotAudio` へ戻せば `se-oneshot-strip` と `insp-add-to-se-pad` の双方へ復帰する。
- **明示的ワンショット指定およびトグルの継続利用**: `resolve_drop_source_kind(AudioAssetCategory::Recorded, Some(false))` によるワンショット指定、追加後の `LoopAudio` 入力を `OneShotAudio` へ戻すインスペクタの `insp-loop-mode`（`toggle_file_loop_mode(cid, false)`）、および既存の `OneShotAudio` 入力を `LoopAudio` へ切り替える `insp-oneshot-loop`（`toggle_file_loop_mode(cid, true)`）はすべて引き続き利用できる。

[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 3 節の増築防止チェック項目に対する確認結果は次のとおりである。

- **(1) 追加要素の `UiTier`**: 新規の UI 要素追加は **0 件** である。
- **(2) 対象リージョンの常時表示上限**: 全 8 `UiRegionId` に対する常時表示対話要素の追加は **0 件** であり、すべての既存予算をそのまま満たす。
- **(3) 収容先または削減対象**: 新規要素がないため該当なし（既存の `asset-add-{id}`、D&D 領域、`insp-loop-mode`、`insp-oneshot-loop` を再利用する）。

### 4. 既存の [ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) 改定および [docs/specifications.md](../../docs/specifications.md#L304) 更新予定

本提案 ADR の起案時点では既存のコミット済み ADR および仕様書を変更しない。
本 ADR の実装 PR を作成する際、[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md)（現在 `Status: accepted-pending`）のステータス行を次の置換計画どおり `superseded-pending` へ更新し、あわせて [docs/specifications.md](../../docs/specifications.md#L304) の入力種別記述（「`Bgm` は `LoopAudio`、`Sfx`・`Recorded` は `OneShotAudio`」）を「`Bgm` と `Recorded` は `LoopAudio`、`Sfx` は `OneShotAudio`」へ更新して `[ADR 0211](adr/0211-recorded-foley-default-loop-playback.md)` リンクを追記する。

| 対象文書 | 現ステータス・箇所 | 改定後の変更内容 | 置換・更新対象 |
| --- | --- | --- | --- |
| [ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) | `Status: accepted-pending` | `superseded-pending`（`kind: "replace"`、`by: ["docs/adr/0211-recorded-foley-default-loop-playback.md"]`） | `実装すること / 2. GUI アセット一覧パネルとドラッグ＆ドロップによる Input 追加（Recorded 既定）、不変条件 / I3 と境界表、トレードオフ（Recorded 既定の判断）` |
| [docs/specifications.md](../../docs/specifications.md#L304) | `GUI` 節（304 行目） | `Bgm` と `Recorded` は `LoopAudio`、`Sfx` は `OneShotAudio` へ更新し、[ADR 0211](0211-recorded-foley-default-loop-playback.md) リンクを追記 | `DraggedAsset` による入力追加およびワンクリック追加の既定種別説明 |

## 実装しないこと

- 既存の `config.toml` に保存された `OneShotAudio` 入力を `LoopAudio` へ書き換える自動マイグレーション処理。
- SE パッド（`SeButtonConfig`）および `SeQueue` 入力のループ再生化や挙動変更。
- [ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) で新設予定の `add_bgm_track_from_asset` の `auto_play = false` 仕様の変更。
- アセット行やサイドバーへの新規切り替えボタンやチェックボックスの追加（[ADR 0201](0201-ui-information-architecture-and-progressive-disclosure.md) 準拠）。
- 入力ピッカーの `pick-oneshot-audio`（`Foley / One-Shot Audio (SFX)`）ボタンの削除または挙動変更。

## 型とデータ構造

新規の構造体、列挙型バリアント、および設定フィールドは追加しない。
既存の `resolve_drop_source_kind`（[crates/voxid/src/asset_catalog.rs](../../crates/voxid/src/asset_catalog.rs#L240-L253)）のシグネチャを維持したまま既定分岐の挙動のみを改め、あわせて `crates/voxid-gui/tests/` の統合テストから直接検証できるよう `VoxidApp::drop_asset_on_node_editor`（[node_editor/interaction.rs](../../crates/voxid-gui/src/node_editor/interaction.rs#L1236)）および `VoxidApp::toggle_file_loop_mode`（[driver_assets.rs](../../crates/voxid-gui/src/app/driver_assets.rs#L1696)）の可視性を `pub(crate)` から `pub` へ広げる。

```rust
// crates/voxid/src/asset_catalog.rs
pub const fn resolve_drop_source_kind(
    category: AudioAssetCategory,
    loop_override: Option<bool>,
) -> (InputSourceKind, bool) {
    let loop_enabled = match loop_override {
        Some(v) => v,
        None => matches!(category, AudioAssetCategory::Bgm | AudioAssetCategory::Recorded),
    };
    if loop_enabled {
        (InputSourceKind::LoopAudio, true)
    } else {
        (InputSourceKind::OneShotAudio, false)
    }
}

// crates/voxid-gui/src/node_editor/interaction.rs (impl VoxidApp)
pub fn drop_asset_on_node_editor(&mut self, dragged: &DraggedAsset, position: NodePosition);

// crates/voxid-gui/src/app/driver_assets.rs (impl VoxidApp)
pub fn toggle_file_loop_mode(&mut self, cid: ChannelId, loop_enabled: bool);
```

## 不変条件

- `I1`: `resolve_drop_source_kind(category, loop_override)` は、`loop_override == None` のとき `Bgm` と `Recorded` に対して `(InputSourceKind::LoopAudio, true)` を、`Sfx` に対して `(InputSourceKind::OneShotAudio, false)` を返し、`loop_override == Some(false)` のときはすべてのカテゴリで `(InputSourceKind::OneShotAudio, false)`、`Some(true)` のときはすべてのカテゴリで `(InputSourceKind::LoopAudio, true)` を返す。
- `I2`: `add_file_audio_input_from_asset`、`add_asset_to_input`、および `drop_asset_on_node_editor` により `Recorded` アセットを `loop_override == None` で入力追加した場合、`InputSourceKind::LoopAudio`（`auto_play == true`）として `VoxidConfig::inputs` および `config.toml` に保存され、かつ GUI の `file_loop_playing` に当該入力 ID の `true` が記録される。
- `I3`: 既存 `config.toml` に既に含まれる `OneShotAudio` 入力は設定読込後も `OneShotAudio` のまま保持され、SE パッド（`add_asset_as_se_button` / `SeButtonConfig`）および [ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) で新設予定（本 ADR 単独の時点では未実装）の `add_bgm_track_from_asset`（`auto_play == false`）の契約は不変である。
- `I4`: ブリッジ層の `GuiEngineBridge::set_file_playback_loop_enabled(&id, false)` を実行すると `Recorded` 入力が `OneShotAudio`（`auto_play == false`）へ切り替わって `set_file_playback_loop_enabled(&id, true)` で `LoopAudio`（`auto_play == true`）へ戻り、さらに GUI 層の `VoxidApp::toggle_file_loop_mode(cid, false)` を実行すると同設定更新に加えて `file_loop_playing.get(&id) == Some(&false)` が同期され、続く `insp-oneshot-loop`（`toggle_file_loop_mode(cid, true)`）で再び `LoopAudio`（`auto_play == true` かつ `file_loop_playing.get(&id) == Some(&true)`）へ戻る。
- `I5`: 本 ADR の実装による新規 UI 要素および全 8 `UiRegionId` への常時表示対話要素の追加は `0` 件である。

境界の入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `resolve_drop_source_kind` に `(Recorded, None)`、`(Recorded, Some(false))`、`(Sfx, None)`、`(Bgm, None)` を渡す | それぞれ `(LoopAudio, true)`、`(OneShotAudio, false)`、`(OneShotAudio, false)`、`(LoopAudio, true)` を返す | `I1` |
| `Recorded` アセットに対して `add_asset_to_input`（未所属およびグループ `g1`）と `drop_asset_on_node_editor` を実行 | 双方とも `LoopAudio`（`auto_play == true`）が `config.toml` に保存され、`file_loop_playing.get(&id) == Some(&true)` となる | `I2` |
| 既存の `OneShotAudio` 入力を含む `config.toml` を読み込み、`Recorded` アセットで `add_asset_as_se_button` を実行（[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) 新設予定の `add_bgm_track_from_asset` には依存しない） | 既存入力は `OneShotAudio` のまま維持され、`SeButtonConfig` は `SeQueue` 向けワンショットパッドとして登録される | `I3` |
| 追加済み `Recorded`（`LoopAudio`）入力に `set_file_playback_loop_enabled(&id, false)` / `toggle_file_loop_mode(cid, false)` を実行し、続けて `set_file_playback_loop_enabled(&id, true)` / `toggle_file_loop_mode(cid, true)` を実行 | ブリッジ層で `OneShotAudio`（`auto_play == false`）から `LoopAudio`（`auto_play == true`）へ往復でき、GUI 層では `file_loop_playing.get(&id)` も `Some(&false)` から `Some(&true)` へ同期して往復する | `I4` |
| 実装後の `voxid-gui` 画面で全 8 `UiRegionId` の常時表示要素数を検査 | `ADR 0201` の常時表示上限を増やさず `0` 件増を維持する | `I5` |

## 受けいれ条件

- `A1`: `crates/voxid/tests/` の単体テストで `resolve_drop_source_kind(AudioAssetCategory::Recorded, None)` が `(InputSourceKind::LoopAudio, true)` を返し、`Some(false)` 上書きおよび `Bgm` / `Sfx` の期待値と整合することが検証される。
- `A2`: `crates/voxid-gui/tests/` の統合テストで、`Recorded` アセットを `add_file_audio_input_from_asset(..., None)`、`add_asset_to_input`、および `pub` 化した `drop_asset_on_node_editor` で追加した際に `LoopAudio`（`auto_play == true`）として保存され、`file_loop_playing.get(&id) == Some(&true)` に同期し、さらに `set_file_playback_loop_enabled` と `pub` 化した `toggle_file_loop_mode` で `OneShotAudio` との双方向切替ができることが検証される。
- `A3`: 既存の `OneShotAudio` 設定保持、SE パッド登録（`adr0076_gui_se_queue_and_deck`）、録音後の自動登録と入力追加（`adr0070_gui_recorded_asset_sync`）、および UI 密度予算（`adr0201_ia_density_budgets`）のテストが回帰なく通過する。
- `A4`: `cargo test -p voxid` および `cargo test -p voxid-gui` の対象テストと、[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) の `superseded-pending` 更新および [docs/specifications.md](../../docs/specifications.md#L304) 更新後の `adr-guard` 検査（`check-status`、`check-numbers`、`links`）がすべてパスする。

## テスト設計

自動テストは `crates/voxid` と `crates/voxid-gui` の統合テストとして作成し、あわせて [ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) の改定対象となった既存テストの期待値およびテスト名を規則に従って更新する。

1. **`crates/voxid/tests/adr0211_recorded_default_loop.rs`**（単体テスト、新設）
   - `adr0211_i1_a1_resolve_drop_source_kind_defaults_recorded_to_loop`: `Bgm`、`Sfx`、`Recorded` のそれぞれに対する `None`、`Some(true)`、`Some(false)` の全組み合わせを検証する（`I1, A1`）。
2. **`crates/voxid-gui/tests/adr0211_gui_recorded_default_loop.rs`**（GUI 統合テスト、新設）
   - `adr0211_i2_i4_a2_recorded_add_and_node_drop_default_to_loop_with_ui_sync`: `Recorded` アセットを `add_file_audio_input_from_asset(..., None)`、`add_asset_to_input`、および `drop_asset_on_node_editor` で追加した際に `LoopAudio`（`auto_play == true`）が `config.toml` に保存され、`VoxidApp::file_loop_playing.get(&id) == Some(&true)` になること、ならびに `toggle_file_loop_mode(cid, false)` と `toggle_file_loop_mode(cid, true)` で `OneShotAudio`（`file_loop_playing.get(&id) == Some(&false)`、かつ `oneshot_inputs()` への復帰を含む）と `LoopAudio`（`file_loop_playing.get(&id) == Some(&true)`、かつ `is_bgm_deck_enabled() == true`）を往復できることを検証する（`I2, I4, A2`）。
   - `adr0211_i3_i5_a3_existing_oneshot_config_and_se_pad_remain_unchanged`: 既存の `OneShotAudio` 入力を持つ `config.toml` を読み込んでも `OneShotAudio` のまま保持されること、`add_asset_as_se_button` で `Recorded` を登録しても `SeButtonConfig`（ワンショットキュー）として登録されること（[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) で新設予定の `add_bgm_track_from_asset` 未実装状態でも独立に検証可能であること）、および全 8 `UiRegionId` に対する常時表示対話要素が `0` 件増で `REGION_DENSITY_BUDGETS`（`adr0201_ia_density_budgets` と同一予算）を維持することを検証する（`I3, I5, A3`）。
3. **既存テストの更新（`ADR 0019` テストの追従）**
   - [crates/voxid/tests/adr0019_asset_catalog.rs](../../crates/voxid/tests/adr0019_asset_catalog.rs#L110-L113) の `resolve_drop_source_kind(AudioAssetCategory::Recorded, None)` 検査を `LoopAudio` 期待値へ整合させる（または `Recorded` の既定判定検査を `adr0211_i1_a1_*` 側へ移管して `adr0019` 側は `Bgm` / `Sfx` と `Some(true)` を検証する）。
   - [crates/voxid-gui/tests/adr0019_gui_asset_browser.rs](../../crates/voxid-gui/tests/adr0019_gui_asset_browser.rs#L53-L128) の `adr0019_i3_a3_drop_asset_maps_category_to_input_kind_and_group` は `ADR 0019 I3` の `Recorded` 変更を伴うため、テスト名を `adr0211_i2_i4_a2_adr0019_i3_a3_drop_asset_maps_category_to_input_kind_and_group` へ改めるか `Recorded` 既定の検証を `adr0211` テストへ分離し、`Recorded` の期待値を `LoopAudio`（`auto_play == true`）と `set_file_playback_loop_enabled(&rec_id, false)` へ更新する。
4. **回帰テスト実行（実装時）**
   - `cargo test -p voxid --test adr0211_recorded_default_loop --test adr0019_asset_catalog`
   - `cargo test -p voxid-gui --test adr0211_gui_recorded_default_loop --test adr0019_gui_asset_browser --test adr0070_gui_recorded_asset_sync --test adr0076_gui_se_queue_and_deck --test adr0088_waveform_continuity --test adr0201_ia_density_budgets`

## トレードオフ

`Recorded`（フォーリー）の入力チャンネル追加時における既定を `LoopAudio`（`auto_play = true`）にする判断は、録音直後のフォーリー素材をアセットブラウザから入力チャンネルへ配置して即座に連続再生および音量調整する操作を最短にする一方で、単発セリフ等を誤って入力チャンネルへ追加するとループ再生が自動開始される欠点がある。
しかし、単発発音の主導線はすでに下部 SE デッキ（`+ SE` および SE キュー D&D）が担っており、入力チャンネル側でも追加後のインスペクタ `insp-loop-mode`（1 クリックで `OneShotAudio` へ切替）で即座に停止および単発化できるため、フォーリー循環利用時の手間を削減する利点が上回る。

また、[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) で新設予定の `add_bgm_track_from_asset` の `auto_play = false` をそのまま維持し、`add_file_audio_input_from_asset` のみを `auto_play = true`（`file_loop_playing.get(&id) == Some(&true)` 同期付き）とする分離は、2 経路の挙動差を生む点がトレードオフである。
ただし、BGM デッキへのトラック追加では既存の再生中トラックを邪魔しないことが重要であり、入力チャンネル追加では追加した音をすぐ試聴と確認ができる従来の `Bgm` 追加と同じ挙動（[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md)）を `Recorded` へ拡張するだけであるため、両者の目的に整合する。

## 参考文献

- [ADR 0019: 音声アセット一覧ブラウザとドラッグ＆ドロップによる入力追加およびループ再生統合](0019-audio-asset-browser-and-drag-to-input.md)
- [ADR 0047: フォーリー録音ボタンの独立強調配置と Recorded カテゴリ表記の統一](0047-prominent-foley-rec-button-and-recorded-category.md)
- [ADR 0070: REC 録音音声の自動アセット登録と Recorded 一覧への即時反映](0070-register-recorded-audio-into-assets.md)
- [ADR 0076: インプット追加欄へのフォーリーと SE キュー導線および下部 SE デッキの常時表示とパッド生成](0076-input-picker-foley-se-queue-and-deck-visibility.md)
- [ADR 0201: UI 情報設計の再構成、段階的開示、および常時表示密度の増築防止ルール](0201-ui-information-architecture-and-progressive-disclosure.md)
- [ADR 0209: アセットブラウザから BGM デッキおよび SE キューへのドラッグ＆ドロップ追加](0209-asset-drag-drop-to-bgm-and-se-decks.md)
