# ADR 0076: インプット追加欄へのフォーリーと SE キュー導線および下部 SE デッキの常時表示とパッド生成

Status: superseded [{"part":"ピッカーの Foley / One-Shot Audio（実装すること / 2.）、OneShotAudio 入力の補助導線（3.、4. の insp-add-to-se-pad）、I1〜I3 と A1〜A3 の OneShotAudio の部分","by":["docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md"],"kind":"replace"},{"part":"実装すること / 3-1.、I2、A2（デッキを常に表示する部分）","by":["docs/adr/0232-toggle-bottom-deck-from-center-toolbar.md"],"kind":"replace"}]

## 文脈

Voxid は音声アセット管理および再生基盤として `OneShotAudio` 入力、`SeQueue` 入力、複数の独立した FIFO キュー（`SeQueueConfig`）、および下部 SE デッキ（`SeButtonConfig`）を備えている（[ADR 0015](0015-realtime-audio-io-and-file-sources.md)、[ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md)）。
しかし、現在の GUI ではインプット追加欄から `SeQueue` 入力を追加できず、`OneShotAudio` についてもフォーリー用途の導線が分かりにくい。

さらに、画面下部の BGM および SE デッキを描画する `render_bottom_bgm_se_deck` は、登録済み SE ボタン数が 0 件のときに SE ヘッダごと描画を省略する条件分岐を持つ。
その結果、初期状態や `SeQueue` 入力のみを追加した状態では下部 SE デッキ領域が黒い空白になり、モック（[docs/mockups/index.html](../mockups/index.html)）が想定するキュー状況の確認、空状態の把握、およびパッド生成の導線が画面上から失われている。

加えて、フォーリー録音済みの `Recorded` アセットや `SFX` アセットをワンクリックで下部 SE デッキのパッドへ登録し、再起動や設定編集なしに即再生できる操作経路も不足している。
そのため本 ADR では、インプット追加欄におけるフォーリーと SE キューの追加導線、下部 SE デッキのモック準拠の常時表示と空状態、およびアセットと `OneShotAudio` 入力からのワンクリック SE パッド登録仕様を定める。

## 調査した事項

`.worktrees/adr-proposals` ワークツリーのソースコードとモックを調査し、以下の事実を確認した。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)（655〜666 行目）の `InputSourceKind` は `Virtual`、`PhysicalDevice`、`Application`、`SystemAudio`、`LoopAudio`、`OneShotAudio`、および `SeQueue` の 7 バリアントを定義し、`VoxidConfig`（50〜56 行目）は `se_queues: Vec<SeQueueConfig>`（128〜133 行目）と `se_buttons: Vec<SeButtonConfig>`（137〜144 行目）を保持している。
- 同ファイルの `check_bgm_and_se_config`（1769〜1810 行目）は、`se_queues` と `se_buttons` の ID 重複と空文字、`max_queue_len` の範囲（`1..=MAX_SE_QUEUE_CAPACITY`、`64`）、および `SeButtonConfig::queue_id` が `se_queues` に存在し `asset_path` が非空であることを検証する。
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)（351〜373 行目）は、グラフ構築時に各 `SeQueueConfig` について `config.inputs` から `d.id == q.id && d.source_kind == InputSourceKind::SeQueue` を探索して `se_queue_input_indices` へ結び付け、音声を該当入力チャンネルへ出力する。
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) の `load_file_sources`（375〜437 行目）は `config.se_buttons` の `asset_path` を順にデコードして `EngineCommand::SeLoadClip` を送信し、`GuiEngineBridge::apply_structural_config`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2496-L2544)）が設定保存、グラフ再構築、および `load_file_sources` を一括で実行する。
- [crates/voxid/src/catalog.rs](../../crates/voxid/src/catalog.rs) の `supports_input_kind`（48 行目）は `InputSourceKind::SeQueue` に対して `true` を返すが、[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) には `SeQueueConfig` と `InputSourceKind::SeQueue` 入力を同時に作成または紐付けする編集関数、および `SeButtonConfig` を追加する編集関数が存在しない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_picker_panel`（4242〜4452 行目）は `PickerKind::InputSource` において `Virtual`、`PhysicalDevice`、`Application`、`SystemAudio`、`LoopAudio`、および `"One-Shot Audio (SFX)"`（`InputSourceKind::OneShotAudio`）のみを描画しており、`InputSourceKind::SeQueue` の選択肢とフォーリー向け表記を持たない。
- 同ファイルの `render_bottom_bgm_se_deck`（7715〜8017 行目）は `queue_header`（7961〜7969 行目）を構築するものの、7984 行目の `if !visible_buttons.is_empty() || total_se_count > 0` によって `se_buttons` が 0 件のときは `queue_header` ごと描画せず、空状態の表示や `+ Add SE Queue` 導線を出さない。
- 同ファイルの `render_assets_sidebar_tab`（4059〜4142 行目）は、各アセット行 `asset-row-{id}` にプレビュー再生（`asset-prev-{id}`）と入力チャンネル追加（`asset-add-{id}`）のボタンを持つが、ワンクリックで `SeButtonConfig` へ登録するボタンを持たない。
- [docs/mockups/index.html](../mockups/index.html)（797〜824 行目、2152〜2254 行目）は、下部 SE デッキに `SE Queues` ヘッダ、キュー状態ピル、`All` と各キューのフィルタタブ、検索入力、およびパッド一覧を常設し、表示対象が 0 件の場合も空白にせず案内文（`No matching SE buttons.`）を描画している。

## 実装すること

本 ADR では、インプット追加欄の拡張、下部 SE デッキの常時表示と導線配置、およびワンクリック SE パッド登録の 3 領域を実装する。

### 1. コア設定編集ヘルパーと `SeQueue` 紐付けの整合 (`crates/voxid`)

[crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) に、既存の `add_file_audio_input` と並ぶ純粋な編集関数として `add_se_queue_input` と `add_se_button` を追加する。
このうち `add_se_queue_input` は、`queue_id`、`queue_name`、および `max_queue_len` を受け取り、`SeQueue` 入力チャンネルと `SeQueueConfig` の 1 対 1 接続を不変条件として保証する。

`add_se_queue_input` の具体的な挙動は次のとおりである。

- **新規キューの同時作成**: `config.se_queues` に `queue_id` が存在しない場合、指定された `queue_name` と `max_queue_len`（既定は `DEFAULT_SE_QUEUE_CAPACITY`）で `SeQueueConfig` を `next.se_queues` へ追加し、同一の `id` を持つ `InputDevice`（`source_kind: InputSourceKind::SeQueue`、`enabled: true`）を `next.inputs` へ追加する。
- **既存未接続キューへの接続**: `config.se_queues` に `queue_id` が既に存在し、`config.inputs` に同一 `id` のデバイスが存在しない場合、`next.se_queues` の定義を保ったまま同一 `id` を持つ `InputDevice`（`source_kind: InputSourceKind::SeQueue`、`enabled: true`）を `next.inputs` へ追加して接続する。
- **重複と ID 衝突の拒否**: `config.inputs` に同一 `id` のデバイスが既に存在する場合は `validated(next)` 経由で `EditError::Invalid(ValidationError::DuplicateId { collection: Collection::Inputs, id })` を返し、`config.outputs` に同一 `id` が存在する場合は `EditError::AmbiguousDevice { id }` を返して拒否する。
- **オーディオグラフノードの補完**: `next.graph` が `Some(g)` の場合、`add_file_audio_input` と同様に `in-{queue_id}` の `GraphNodeKind::Input` ノードが未登録であれば追加し、最後に `validated(next)` で検証する。

一方、`add_se_button` は受け取った `SeButtonConfig` を `next.se_buttons` へ追加したうえで `validated(next)` を実行する。
これにより、ボタン ID の一意性、`queue_id` に対応する `SeQueueConfig` の存在、および `asset_path` の非空が保証される。

### 2. インプット追加欄 (`PickerKind::InputSource`) の拡張 (`crates/voxid-gui`)

`VoxidApp::render_picker_panel` の `PickerKind::InputSource`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4242-L4452)）を拡張し、フォーリーと SE キューの追加経路を明示する。

まず、`OneShotAudio` のセクション見出しとボタン表記を `"Foley / One-Shot Audio"` へ改める。
検索フィルタ `matches_query` では `"Foley / One-Shot Audio (SFX)"` を判定対象とし、利用者が `"Foley"`、`"One-Shot"`、または `"SFX"` のいずれを入力しても絞り込めるようにする。
既存テストとの互換性を保つため、ボタン要素 ID `pick-oneshot-audio` は維持する。

次に、`OneShotAudio` の直下に `"SE Queue (SFX / Foley)"` セクションを新設し、以下の選択肢を表示する。

- **新規 SE キュー作成ボタン（要素 ID `pick-se-queue-new`）**: ラベル `"+ New SE Queue (SFX / Foley)"` を表示し、クリック時に `GuiEngineBridge::add_se_queue_input(None, None)` を呼び出して衝突しない新規キュー ID（`se-queue-{n}`）の `SeQueueConfig` と `InputSourceKind::SeQueue` 入力を同時に作成する。
- **未接続の既存 SE キュー接続ボタン（要素 ID `pick-se-queue-link-{queue_id}`）**: `config.se_queues` のうち、`config.inputs` と `config.outputs` のいずれにも同一 `id` のデバイスが存在しないキューを列挙し、`format!("Connect SE Queue: {}", q.name)` を表示する。クリック時は `GuiEngineBridge::add_se_queue_input(Some(&q.id), Some(&q.name))` を呼び出してそのキューに入力を接続する。

検索クエリ判定には `"SE Queue (SFX / Foley)"` および各接続候補の表示名を含め、追加後は既存のピッカーと同様に新規入力チャンネルを選択状態にしてピッカーを閉じる。

### 3. 下部 SE デッキの常時表示、空状態、およびワンクリック SE パッド生成 (`crates/voxid-gui`)

#### 3-1. `render_bottom_bgm_se_deck` の常時表示と状態別案内

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `render_bottom_bgm_se_deck`（7984 行目）にある `!visible_buttons.is_empty() || total_se_count > 0` の条件分岐を削除し、常に `queue_header` と（非折りたたみ時は）SE デッキ本体領域を描画する。
また、[ADR 0056](0056-wcag-target-size-typography-and-se-filter-layout.md) が定めた `queue_header` の 2 領域分割（`left_filter_region` と `right_control_region`）および最小ターゲットサイズ `24×24` px 以上はそのまま維持する。

下部 SE デッキの各状態における表示内容は次のとおり定義する。

1. **ヘッダ行（常時表示）**: `left_filter_region` に `SE Queues ({total_se_count})`、`All`（`se-filter-all`）、登録済みキューごとの選択ボタン（`se-q-{id}`）と `Clear` ボタン（`se-clr-{id}`）、およびワンクリックで既定 SE キューを追加する `"+ Add SE Queue"` ボタン（要素 ID `se-deck-add-queue`）を配置する。
2. **有効な `SeQueue` 入力が存在しないとき（[ADR 0058](0058-disable-bgm-se-when-no-matching-input.md) 連携）**: `queue_header` の直下に `"Add an SE Queue input to enable SE Pads"` を含む無効理由バーを表示し、既存の SE パッドと `Clear` ボタンを無効見た目とクリック抑止に保つ一方、`+ Add SE Queue` ボタン（`se-deck-add-queue` と `se-empty-add-queue`）および `Open Assets` ボタンは常に操作可能とする。
3. **非折りたたみ時のパッド領域（4 状態の分岐）**:
   - **キュー未登録時（`queues.is_empty()`）**: 空状態領域（要素 ID `se-deck-empty-no-queue`）を表示し、SE キューが無い旨の説明、`"+ Add SE Queue"` ボタン（要素 ID `se-empty-add-queue`）、およびサイドバーを `Assets` タブへ切り替える `"Open Assets"` ボタン（要素 ID `se-empty-open-assets`）を並べる。
   - **キュー登録済みかつ `total_se_count == 0` のとき**: 案内領域（要素 ID `se-deck-empty-no-pads`）を表示し、`Assets` タブの `SFX` または `Recorded` アセットからワンクリックでパッドを追加できる旨と `"Open Assets"` ボタン（`se-empty-open-assets`）を提示する。
   - **`total_se_count > 0` かつ `visible_buttons.is_empty()` のとき**: モックに準拠して `"No matching SE buttons."` とフィルタ解除ボタン（要素 ID `se-filter-reset`）を表示する。
   - **`!visible_buttons.is_empty()` のとき**: 従来どおり `se-pad-{id}` の一覧（閾値 `SE_COMPACT_LIST_THRESHOLD = 32` 超過時はコンパクトページモード）を描画する。
4. **`OneShotAudio` 入力の補助導線**: ミキサーに `InputSourceKind::OneShotAudio` 入力が存在する場合、SE デッキ内に補助行（要素 ID `se-oneshot-strip`）を表示し、各 `OneShotAudio` 入力の即時発音ボタン（要素 ID `se-oneshot-trig-{id}`）と、同じ音源パスをワンクリックで SE パッドへ登録する `"+ Pad"` ボタン（要素 ID `se-oneshot-to-pad-{id}`）を配置する。なお、`OneShotAudio` の `audio_file` が未設定、または参照先の WAV ファイルが存在せずデコードできない場合は、設定を変更せずに `last_error` へエラーを表示する。

#### 3-2. アセットブラウザとインスペクタからのワンクリック SE パッド登録

`GuiEngineBridge`（[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)）に `add_se_button_from_asset` メソッドを追加する。
`add_se_button_from_asset` は、非 WASM 環境では `WavFileDecoder.decode_stereo_48khz` で対象 WAV ファイルが有効にデコードできることを事前確認し、デコード不能時は設定を変更せずエラーを返す。

対象キューの解決は次の優先順位で行う。

1. 呼び出し元から `preferred_queue_id`（GUI 上で選択中の `se_selected_queue_id` 等）が渡され、対応する `SeQueueConfig` と有効（`enabled == true`）な `InputSourceKind::SeQueue` 入力が存在すればそのキューを使う。
2. 指定がないか条件を満たさない場合は、`config.se_queues` の中で有効な `InputSourceKind::SeQueue` 入力が紐付く最初のキューを使う。
3. 有効な `SeQueue` 入力が存在しない場合は、未接続の `SeQueueConfig` があればその先頭に `InputSourceKind::SeQueue` 入力を接続し、既存キューが無いかすべて無効化済み入力のみの場合は `next_unique_se_queue_id` で新しい既定 `SeQueueConfig` と有効な `InputSourceKind::SeQueue` 入力を 1 つ作成して接続する。

キューの確定後、既存ボタンと衝突しない一意のボタン ID（`next_unique_se_button_id`）を採番して `SeButtonConfig` を生成し、`apply_structural_config` を実行する。
`apply_structural_config` が `config.toml` の保存、`AudioGraph` 再構築、および `load_file_sources`（`EngineCommand::SeLoadClip` の送信）を完了するため、登録直後から下部 SE デッキの `se-pad-{id}` をクリックするだけで遅延や再起動なしに即座に発音できる。

GUI 上の登録操作の入口は次の 3 箇所に設ける。

- **アセットブラウザ行（`render_assets_sidebar_tab`）**: `entry.category` が `AudioAssetCategory::Sfx` または `AudioAssetCategory::Recorded` のアセット行 `asset-row-{id}` に、既存の `Play` と `+` に加えて `"+ SE"` ボタン（要素 ID `asset-add-se-{id}`）を追加し、ワンクリックで `VoxidApp::add_asset_as_se_button` を呼び出す。
- **インスペクタの `OneShotAudio` 領域（`render_inspector`）**: `InputSourceKind::OneShotAudio` 選択時の操作列に `"Add to SE Pad"` ボタン（要素 ID `insp-add-to-se-pad`）を追加し、有効な `audio_file.path` を持つ音源をワンクリックで SE パッドへ登録できるようにする（ファイル未存在などデコード失敗時は設定を変えず `last_error` を表示する）。
- **下部デッキの `OneShotAudio` 補助行（`se-oneshot-to-pad-{id}`）**: `OneShotAudio` 入力から下部デッキ上で直接 SE パッドを生成できるようにする。

### 4. ミキサーとインスペクタにおける `SeQueue` チャンネル操作 (`crates/voxid-gui`)

`render_channel_row`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L4743-L4772)）と `render_inspector`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5101-L5203)）の `InputSourceKind::SeQueue` 分岐に、紐づくキューの待機数および再生数の表示と `Clear` ボタン（`ch-se-clr-{cid}` と `insp-se-clr`）を追加する。
これにより、利用者はミキサーストリップやインスペクタ上でも `SeQueue` チャンネルのキュー状態を確認し、待機キューをクリアできる。

## 実装しないこと

- 下部 SE デッキで非表示だった領域を表示した際に、ユーザー操作なしで既定の `SeQueue` 入力や `SeButtonConfig` を自動追加する処理（[ADR 0058](0058-disable-bgm-se-when-no-matching-input.md) との整合を保つため、キューと入力の生成は必ず明示的なボタン操作を起点とする）。
- SE パッドの登録（`+ SE`）と同時に自動発音させる動作（配信中や編集中の意図しない大音量発火を防ぐため、登録操作はプリロード完了までとし、即座にクリック可能な `se-pad-{id}` を生成する）。
- `SeButtonConfig` のショートカットキー割り当てモーダルの新規作成およびドラッグによるパッド並び替え（既存の `SeButtonConfig` 構造と [ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) のショートカット処理を維持する）。

## 型とデータ構造

既存の永続設定構造体（`VoxidConfig`、`SeQueueConfig`、`SeButtonConfig`、`InputSourceKind`）のフィールド構成および TOML スキーマは変更しない。
代わりに、純粋関数およびメソッドの入出力契約を以下のとおり定義する。

```rust
// crates/voxid/src/edit.rs
pub fn add_se_queue_input(
    config: &VoxidConfig,
    queue_id: &str,
    queue_name: &str,
    max_queue_len: usize,
) -> Result<VoxidConfig, EditError>;

pub fn add_se_button(
    config: &VoxidConfig,
    button: SeButtonConfig,
) -> Result<VoxidConfig, EditError>;
```

```rust
// crates/voxid-gui/src/bridge.rs
impl GuiEngineBridge {
    pub fn next_unique_se_queue_id(&self) -> (String, String);
    pub fn next_unique_se_button_id(&self, base_name: &str) -> String;
    pub fn unlinked_se_queues(&self) -> Vec<SeQueueConfig>;
    pub fn add_se_queue_input(
        &mut self,
        queue_id: Option<&str>,
        name: Option<&str>,
    ) -> Result<String, EngineError>;
    pub fn add_se_button_from_asset(
        &mut self,
        asset: &AudioAssetEntry,
        preferred_queue_id: Option<&str>,
    ) -> Result<SeButtonConfig, EngineError>;
}
```

GUI 側の表示状態判定は、GPUI 要素ツリーだけでなく単体テストからも直接検証できるよう、`VoxidApp` 上に純粋または状態参照メソッド（`se_deck_empty_state` 相当の列挙型および `oneshot_inputs` 抽出メソッド）を切り出す。

```rust
// crates/voxid-gui/src/app.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeDeckContentState {
    NoQueues,
    NoSeButtons,
    NoFilterMatches,
    ButtonsVisible,
}
```

## 不変条件

- `I1`: インプット追加欄（`PickerKind::InputSource`）は `Foley / One-Shot Audio`（`InputSourceKind::OneShotAudio`）と `SE Queue (SFX / Foley)`（`InputSourceKind::SeQueue`）の両方を追加でき、`SeQueue` 追加時は既存の未接続 `SeQueueConfig` への同一 `id` 接続または衝突しない新規 `SeQueueConfig` の同時作成によって、`AudioGraph` コンパイル後の `se_queue_input_indices` が該当入力チャンネルを `Some(_)` として解決する。
- `I2`: `render_bottom_bgm_se_deck` は `se_queues` と `se_buttons` がともに 0 件の初期構成でも `queue_header`（`SE Queues (N)` 見出しと `+ Add SE Queue` ボタン）および非折りたたみ時の空状態導線を描画して黒い空白を作らず、かつ `OneShotAudio` または `SeQueue` 入力が存在するときは対応するキューまたは SE パッド登録導線を下部デッキに表示する。
- `I3`: `SFX` もしくは `Recorded` カテゴリのオーディオアセット、または `OneShotAudio` 入力に対するワンクリックの SE パッド登録を実行すると、既存の有効な `SeQueue` 入力（不在時は自動作成して接続した既定 `SeQueueConfig` と有効な `SeQueue` 入力）へ一意な `SeButtonConfig` が追加されて設定保存と `SeLoadClip` が完了し、直後に下部デッキの `se-pad-{id}` 操作または `trigger_se_button` で再起動なしに再生できる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空構成（`inputs = []`, `se_queues = []`, `se_buttons = []`）で描画状態を評価する | `SeDeckContentState::NoQueues` となり、`queue_header`（`SE Queues (0)`、`+ Add SE Queue`）と空状態案内が描画される | I2 |
| インプット追加欄に `"Foley"` または `"SE Queue"` を入力し、未接続 `SeQueueConfig` が無い状態で `pick-se-queue-new` を実行する | 衝突しない `se-queue-1` で `SeQueueConfig` と `InputSourceKind::SeQueue` 入力が同時作成され、`se_queue_input_indices` が `Some(0)` になる | I1 |
| 未接続の既存 `SeQueueConfig`（例: `q-foley`）が存在する状態で `pick-se-queue-link-q-foley` を実行する | 既存の `q-foley` 設定を重複作成せず `id == "q-foley"` の `SeQueue` 入力が追加して接続される | I1 |
| `OneShotAudio` 入力を 1 件追加し、`se_queues = []`, `se_buttons = []` で下部デッキを評価する | `queue_header` に加えて `OneShotAudio` 入力の即時トリガーと `+ Pad` 登録導線が表示される | I2 |
| `se_queues = []` の状態で有効な `Recorded` フォーリー WAV に対し `add_asset_as_se_button` を実行し、直後に `trigger_se_button` を呼ぶ | 既定キュー、有効な `SeQueue` 入力、および `SeButtonConfig` が生成されて `SeLoadClip` が完了し、`trigger_se_button` が `true` を返す | I3 |
| 同一の `SFX` アセットに対して `add_asset_as_se_button` を連続 2 回実行する | 2 回目も重複エラーにならず一意な別 `SeButtonConfig.id` で登録され、両方のパッドが独立して存在する | I3 |
| 不正または存在しない WAV パスを持つアセットで `add_asset_as_se_button` を実行する | エラーを返して `VoxidConfig::se_queues` と `se_buttons` を変更しない | I3 |
| `se_buttons` が 33 件以上（`SE_COMPACT_LIST_THRESHOLD` 超え）の構成で下部デッキを表示する | `queue_header` と `+ Add SE Queue` を維持したままコンパクトページモードへ切り替わる | I2, I3 |

## 受けいれ条件

- `A1` (`adr0076_a1_input_picker_foley_and_se_queue`): インプット追加欄の `PickerKind::InputSource` で `Foley / One-Shot Audio` と `SE Queue (SFX / Foley)` を検索および追加でき、新規作成および既存未接続キューへの接続の双方で `SeQueue` 入力と `AudioGraph` の接続が確立されることを検証する。
- `A2` (`adr0076_a2_bottom_se_deck_always_visible_and_empty_states`): キュー 0 件、SE ボタン 0 件、フィルタ一致 0 件、および `OneShotAudio` 入力ありの各状態において `render_bottom_bgm_se_deck` が `queue_header` を非表示にせず、空状態案内、`+ Add SE Queue`、`Open Assets`、および `OneShotAudio` 導線をモック準拠で表示することを検証する。
- `A3` (`adr0076_a3_one_click_asset_and_oneshot_to_se_pad`): `SFX` と `Recorded` のアセットおよび `OneShotAudio` 入力からワンクリックで `SeButtonConfig`（必要に応じ既定 `SeQueueConfig` と `SeQueue` 入力を含む）を登録し、即座にプリロードされて `trigger_se_button` でキュー再生できることを検証する。

## テスト設計

コアライブラリ `crates/voxid` の単体テストおよび結合テストと GUI クレート `crates/voxid-gui` の GPUI テストを追加し、設定編集、グラフ接続、状態遷移、および即時発音までの全経路を検証する。

- `adr0076_i1_a1_edit_add_se_queue_input_links_and_rejects_duplicates`（`crates/voxid`）: `edit::add_se_queue_input` について、新規キュー同時生成、既存未接続キューへの接続、および入力 ID 衝突時の拒否と `AudioGraph` コンパイル後の `se_queue_input_indices` 解決を検証する（`I1`, `A1`）。
- `adr0076_i1_a1_picker_adds_foley_oneshot_and_se_queue`（`crates/voxid-gui`）: `VoxidApp` 上で `PickerKind::InputSource` のクエリ（`"Foley"` / `"SE Queue"`）と `add_se_queue_input` / `add_picked_file_input` を呼び出し、新規および未接続 `SeQueueConfig` への入力追加、永続化、`VoxidConfig` への反映を検証する（`I1`, `A1`）。
- `adr0076_i2_a2_bottom_se_deck_visibility_and_empty_states`（`crates/voxid-gui`）: キュー 0 件（`NoQueues`）、キューありかつボタン 0 件（`NoSeButtons`）、フィルタ一致 0 件（`NoFilterMatches`）、および `OneShotAudio` のみ追加構成の各状態で `se_deck_empty_state`、`se_queue_statuses`、`oneshot_inputs`、および GPUI 描画パスがパニックせず期待状態と導線を提供することを検証する（`I2`, `A2`）。
- `adr0076_i3_a3_one_click_foley_asset_to_se_pad_and_immediate_trigger`（`crates/voxid-gui`）: 実 WAV ファイルを `Recorded` および `SFX` カテゴリに用意したうえで、`se_queues` が空の状態から `add_asset_as_se_button`、同一アセットの 2 回目登録、`OneShotAudio` 入力からのパッド登録、および不正 WAV 時の非変更ロールバックを実行し、直後に `trigger_se_button` が成功して `se_queue_statuses` またはオーディオ処理へ反映されることを検証する（`I3`, `A3`）。

## トレードオフ

`SeQueue` 入力をミキサーから削除（`edit::remove_device`）した際に `SeQueueConfig` を連動削除せず保持する方針を採ったため、孤立した `SeQueueConfig` が設定に残る可能性がある。
しかし、[ADR 0058](0058-disable-bgm-se-when-no-matching-input.md) が前提とする「対応する `SeQueue` 入力が無い状態での SE パッド保持と理由付き無効化」と整合し、さらに本 ADR のインプット追加欄から既存キューへ再接続できる利点が上回るため、この設計を採用する。

また、アセットの `+ SE` ボタン押下時に自動再生まで行わずプリロード完了で止める設計は、利用者がクリック 1 回で即聴したい場面では追加のパッドクリックを 1 回求めることになる。
一方で、録音直後や配信中の誤クリックで予期しない効果音が放送へ乗る事故を防ぎ、プレビュー用の既存 `Play` ボタンと役割を明確に分離できるため、安全性と操作予測性を優先する。

## 参考文献

- [ADR 0015: リアルタイム音声入出力ランタイムとファイル音源入力（ループおよびワンショット）](0015-realtime-audio-io-and-file-sources.md)
- [ADR 0019: 音声アセット一覧ブラウザとドラッグ＆ドロップによる入力追加およびループ再生統合](0019-audio-asset-browser-and-drag-to-input.md)
- [ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
- [ADR 0047: フォーリー収録向け録音ボタンと Recorded カテゴリの導入](0047-prominent-foley-rec-button-and-recorded-category.md)
- [ADR 0056: WCAG 2.2 準拠の最小ターゲットサイズ・タイポグラフィ改善および SE フィルタ領域のレイアウト整理](0056-wcag-target-size-typography-and-se-filter-layout.md)
- [ADR 0058: 対応する LoopAudio / SeQueue 入力がない場合の BGM デッキ・SE パッド無効化](0058-disable-bgm-se-when-no-matching-input.md)
- [ADR 0063: フォーリー録音済み音声の波形エディタとトリムおよびオフライン EQ 書き出し](0063-foley-waveform-editor-trim-and-eq.md)
- [docs/mockups/index.html](../mockups/index.html)
