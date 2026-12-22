# ADR 0019: 音声アセット一覧ブラウザとドラッグ＆ドロップによる入力追加およびループ再生統合

Status: superseded-pending [{"part":"実装すること / 2. GUI アセット一覧パネルとドラッグ＆ドロップによる Input 追加（Recorded 既定）、不変条件 / I3 と境界表、トレードオフ（Recorded 既定の判断）","by":["docs/adr/0211-recorded-foley-default-loop-playback.md"],"kind":"replace"},{"part":"実装すること / 2.（ドロップによる入力の追加）、3. の LoopAudio の入力の Play / Stop と set_file_playback_loop_enabled、I3、A3、A4","by":["docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md"],"kind":"replace"}]

## 文脈

[ADR 0015](0015-realtime-audio-io-and-file-sources.md) により、ファイル音源の入力種別として `LoopAudio` と `OneShotAudio` が定義され、`WavFileDecoder` による事前デコードと `FilePlaybackSlot` によるゼロアロケーション再生基盤が整った。
また、[ADR 0012](0012-gui-drag-group-and-device-rename.md) では GPUI を用いた左サイドバーのドラッグ＆ドロップ機構が実装され、[ADR 0016](0016-ui-empty-state-design-principle.md) と [ADR 0018](0018-non-blocking-ui-and-loading-threshold.md) では Empty State 原則および非ブロッキング UI と 500 ms ローディング表示しきい値が定められた。

しかし、現在の GUI には BGM、効果音、および録音済み音声をまとめて閲覧するアセット一覧ブラウザが存在しない。
そのため、利用者はファイル音源を追加する際に固定パスのボタンを選ぶことしかできず、手元の音声ファイルをドラッグ＆ドロップで入力チャンネルへ追加できない。

したがって、本 ADR では BGM、効果音、および録音済み音声の 3 カテゴリを扱うアセット一覧モデル、サイドバーのアセット一覧パネルから Input 領域へのドラッグ＆ドロップによる入力追加、ならびに BGM のループ再生制御を統合する仕様を定める。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装と既存 ADR を調査し、以下の事実を確認した。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoxidConfig`（18 行目）は `inputs`、`outputs`、`groups`、`sends`、および `graph` を保持するが、アセットディレクトリのパスや手動登録アセットの永続化フィールドを持たない。一方、`InputSourceKind`（82 行目）は `LoopAudio` と `OneShotAudio` を持ち、`AudioFileSourceConfig`（94 行目）は `path` と `auto_play` を持つ。
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs) の `add_file_audio_input`（203 行目）は、`InputSourceKind`、`path`、および `auto_play` を受け取り、`InputDevice` と対応する `GraphNodeKind::Input` ノードを追加する純粋編集関数として実装されている。
- [crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs) には、RIFF WAVE 形式を 48 kHz ステレオ `DecodedAudioClip` へ変換する `WavFileDecoder`（31 行目）と、ループおよびワンショットをゼロアロケーションで再生する `FilePlaybackSlot`（264 行目）が実装されている。
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)（176 行目から 190 行目）および [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)（895 行目から 930 行目）では、`LoadFileClip`、`TriggerOneShot`、`StopFileSource`、および `SetLoopPlaying` の各 `EngineCommand` が処理されている。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs) には、`add_file_audio_input`（1138 行目）、`trigger_one_shot`（1152 行目）、`stop_file_source`（1174 行目）、および `set_loop_playing`（1196 行目）が実装されている。ただし、アセットディレクトリのスキャンおよび手動登録アセットの管理メソッドはまだない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `DraggedChannel`（53 行目）はサイドバー内のチャンネル移動にのみ使われており、アセット一覧パネル、タブ切替、およびドラッグペイロード `DraggedAsset` は存在しない。また、同ファイルの `render_picker_panel`（1964 行目から 1996 行目）では、固定文字列 `"assets/bgm_loop.wav"` と `"assets/sfx.wav"` のみを登録するボタンが配置されている。

## 実装すること

本 ADR では、アセット一覧モデルと永続化、GUI アセット一覧パネルとドラッグ＆ドロップ、および BGM のループ再生制御の 3 点を実装する。

### 1. アセット一覧モデルと設定永続化 (`AudioAssetCatalog` / `AudioAssetCategory`)

音声アセットを分類するため、列挙型 `AudioAssetCategory` に `Bgm`（BGM およびループ音源）、`Sfx`（効果音およびワンショット音源）、および `Recorded`（録音済み音声）の 3 種を定義する。
あわせて、`VoxidConfig` に `assets: AudioAssetLibraryConfig`（`#[serde(default)]`）を追加し、カテゴリ別のスキャン対象ディレクトリ `asset_dirs` と手動登録リスト `manual_assets` を `config.toml` にプレーンテキストで保存する。

`asset_dirs` の既定値は、`bgm = ["assets/bgm"]`、`sfx = ["assets/sfx"]`、および `recorded = ["recordings"]` とする。
`AudioAssetCatalog::scan` は、各カテゴリの設定ディレクトリ配下にある拡張子 `.wav`（大文字と小文字を区別しない）のファイルを走査し、`manual_assets` のエントリと統合する。

統合時に同一の正規化パスが複数の経路から見つかった場合は重複排除を行い、手動登録側（またはより具体的なカテゴリ設定）を 1 件だけ保持する。
手動登録および削除を行う `register_manual_asset` と `unregister_manual_asset` では、空白のみのパスを `EditError`（または設定検証エラー）で拒否し、有効な変更のみを `config.toml` へ保存する。

アセットスキャンが 500 ms 以上かかる場合に UI を止めないため、スキャン処理はバックグラウンドスレッドで実行し、[ADR 0018](0018-non-blocking-ui-and-loading-threshold.md) の `LoadingTracker` へ操作を登録する。
これにより、スキャン中も他のペインやタブの操作はブロックされず、経過時間が 500 ms に達したときだけ非ブロッキングのローディングインジケータが表示される。

さらに、アセットが 0 件のときは [ADR 0016](0016-ui-empty-state-design-principle.md) に従って空白領域を残さず、`AssetBrowserEmptyState` を判定して Empty State を表示する。
Empty State は、ライブラリ全体が 0 件の状態、選択中のカテゴリだけが 0 件の状態、および検索クエリによる一致 0 件の状態を区別し、手動登録やディレクトリ確認、またはフィルタ解除のボタンを提示する。

### 2. GUI アセット一覧パネルとドラッグ＆ドロップによる Input 追加

左サイドバーの上部に `SidebarTab`（`Devices` と `Assets`）を設け、`Assets` タブ選択時にアセット一覧パネルを描画する。
パネル上部にはカテゴリフィルタ（`All`、`Bgm`、`Sfx`、`Recorded`）、検索入力欄、再スキャンボタン、および手動登録操作を配置する。

各アセット行には、一覧上での試聴再生と停止ボタン、ワンクリック追加ボタン、および GPUI の `on_drag` によるドラッグ開始ハンドラを配置する。
ドラッグ開始時は `DraggedAsset` をペイロードとして保持し、アセット名とカテゴリを示す軽量なゴースト要素を描画する。

ドロップ先は、左サイドバーの Input セクション（`unassigned-drop-zone` を含む入力領域）、各グループヘッダおよびグループ配下領域、ならびにノードエディタ領域とする。
ドラッグ中のポインタがドロップ可能領域に入ると対象領域の枠線と背景色をハイライト表示し、ドロップ可能であることを視覚的に示す。

ドロップ確定時は、`resolve_drop_source_kind` によりアセットカテゴリから入力ソース種別とループ設定を決定する。
`Bgm` は `InputSourceKind::LoopAudio`（`auto_play = true`）、`Sfx` は `InputSourceKind::OneShotAudio`（`auto_play = false`）、`Recorded` は既定で `InputSourceKind::OneShotAudio`（`auto_play = false`）として扱う。

UI は `GuiEngineBridge::add_file_audio_input_from_asset` を呼び出して `edit::add_file_audio_input` で新規入力チャンネルを作成し、グループ上へドロップされた場合は `edit::assign_device_group` で該当グループへ所属させる。
その後、`config.toml` へアトミック保存し、制御スレッドで `WavFileDecoder` によるデコードと `EngineCommand::LoadFileClip` の送信を実行する。

### 3. BGM のループ再生制御とモード切替

`LoopAudio` として追加された BGM 入力は、サイドバー行、チャンネルストリップ、インスペクタ、およびノードエディタの `Play` と `Stop` トグル操作によって `GuiEngineBridge::set_loop_playing` を呼び出し、`EngineCommand::SetLoopPlaying { id, playing }` をエンジンへ送る。
オーディオスレッドの `FilePlaybackSlot` は `playing == true` のあいだ `cursor` を進め、クリップ末尾に到達したブロックでは途中から先頭へ折り返してシームレスにループ再生する。

また、`Recorded` カテゴリの入力や既存のファイル音源について、`LoopAudio`（ループ有効）と `OneShotAudio`（ワンショット）を切り替えたい要求に応えるため、`GuiEngineBridge::set_file_playback_loop_enabled` を追加する。
このメソッドは対象入力の `source_kind` と `audio_file.auto_play` を更新して `config.toml` へ保存し、`ReloadConfig` および `LoadFileClip` により再生モードを同期する。

## 実装しないこと

本 ADR のスコープを明確にするため、以下の項目は実装しない。

- MP3、AAC、FLAC、Ogg Vorbis などの圧縮音声フォーマット向けデコーダは実装せず、[ADR 0015](0015-realtime-audio-io-and-file-sources.md) と同様に WAV（RIFF WAVE）のみを対象とする。
- マイクやシステム音声をファイルへ録音して `recordings` ディレクトリへ保存するレコーダー機能自体は本 ADR では実装しない。
- ループの開始位置および終了位置のマーカー編集やクロスフェード編集を行う波形エディタ UI は実装しない。
- OS の外部ファイルマネージャー（Finder など）へのドラッグアウト操作は実装しない。

## 型とデータ構造

`crates/voxid/src/config.rs` に追加するアセット設定の型は次のとおりである。

```rust
/// 音声アセットのカテゴリ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioAssetCategory {
    Bgm,
    Sfx,
    Recorded,
}

/// カテゴリ別の既定スキャンディレクトリ設定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioAssetDirsConfig {
    #[serde(default = "default_bgm_dirs")]
    pub bgm: Vec<String>,
    #[serde(default = "default_sfx_dirs")]
    pub sfx: Vec<String>,
    #[serde(default = "default_recorded_dirs")]
    pub recorded: Vec<String>,
}

/// 手動登録された音声アセットの永続エントリ。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualAudioAsset {
    pub name: String,
    pub path: String,
    pub category: AudioAssetCategory,
}

/// `config.toml` に保存するアセットライブラリ設定。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AudioAssetLibraryConfig {
    #[serde(default)]
    pub asset_dirs: AudioAssetDirsConfig,
    #[serde(default)]
    pub manual_assets: Vec<ManualAudioAsset>,
}

/// `VoxidConfig` へ追加するフィールド。
pub struct VoxidConfig {
    // 既存フィールドは維持する
    #[serde(default)]
    pub assets: AudioAssetLibraryConfig,
}
```

`config.toml` におけるプレーンテキスト表現の例を以下に示す。

```toml
[assets.asset_dirs]
bgm = ["assets/bgm"]
sfx = ["assets/sfx"]
recorded = ["recordings"]

[[assets.manual_assets]]
name = "Boss Theme"
path = "/Users/example/Music/boss_theme.wav"
category = "bgm"
```

`crates/voxid/src/asset_catalog.rs` に追加するカタログモデル、フィルタ、および Empty State 判定型は次のとおりである。

```rust
/// アセット一覧で表示する 1 件の音声アセット。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioAssetEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub category: AudioAssetCategory,
    pub is_manual: bool,
}

/// アセット一覧の絞り込み条件。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssetBrowserFilter {
    pub category: Option<AudioAssetCategory>,
    pub query: String,
}

/// アセット一覧における Empty State の種別 (ADR 0016)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetBrowserEmptyState {
    None,
    NoAssetsInLibrary,
    NoAssetsInCategory(AudioAssetCategory),
    NoFilterMatches {
        category: Option<AudioAssetCategory>,
        has_query: bool,
    },
}

/// スキャン結果と手動登録エントリを統合したアセットカタログ。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioAssetCatalog {
    pub entries: Vec<AudioAssetEntry>,
}

impl AudioAssetCatalog {
    pub fn scan(library: &AudioAssetLibraryConfig) -> Self;
    pub fn filtered(&self, filter: &AssetBrowserFilter) -> Vec<&AudioAssetEntry>;
    pub fn empty_state(&self, filter: &AssetBrowserFilter) -> AssetBrowserEmptyState;
}

/// アセットカテゴリとループ上書き指定から入力ソース種別と自動再生設定を返す。
pub fn resolve_drop_source_kind(
    category: AudioAssetCategory,
    loop_override: Option<bool>,
) -> (InputSourceKind, bool);
```

`crates/voxid-gui/src/app.rs` および `crates/voxid-gui/src/bridge.rs` に追加する UI 型とブリッジメソッドは次のとおりである。

```rust
/// 左サイドバーの表示タブ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarTab {
    #[default]
    Devices,
    Assets,
}

/// アセット一覧からドラッグ＆ドロップで受け渡すアセット情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraggedAsset {
    pub asset_id: String,
    pub name: String,
    pub path: String,
    pub category: AudioAssetCategory,
}

impl GuiEngineBridge {
    pub fn scan_audio_assets(&self) -> AudioAssetCatalog;
    pub fn register_manual_asset(
        &mut self,
        name: &str,
        path: &str,
        category: AudioAssetCategory,
    ) -> Result<(), EngineError>;
    pub fn unregister_manual_asset(&mut self, path: &str) -> Result<(), EngineError>;
    pub fn add_file_audio_input_from_asset(
        &mut self,
        asset: &AudioAssetEntry,
        group_id: Option<&str>,
        loop_override: Option<bool>,
    ) -> Result<String, EngineError>;
    pub fn set_file_playback_loop_enabled(
        &mut self,
        id: &str,
        loop_enabled: bool,
    ) -> Result<(), EngineError>;
}
```

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `AudioAssetCatalog::scan` は、`Bgm`、`Sfx`、および `Recorded` の各設定ディレクトリ配下の `.wav` ファイルと `manual_assets` を統合した際、同一正規化パスを持つアセットを重複させずちょうど 1 件のみ `entries` に含める。
- `I2`: `AudioAssetCatalog::empty_state(&filter)` は、カタログが 0 件なら `NoAssetsInLibrary`、選択カテゴリ内のアセットが 0 件かつ `query` が空なら `NoAssetsInCategory(cat)`、それ以外でフィルタ後の一致が 0 件なら `NoFilterMatches`、1 件以上一致すれば `None` を返す。
- `I3`: `add_file_audio_input_from_asset` によるドロップ追加は、`Bgm` を `InputSourceKind::LoopAudio`（`auto_play = true`）、`Sfx` および既定の `Recorded` を `InputSourceKind::OneShotAudio`（`auto_play = false`）として `VoxidConfig::inputs` へ追加し、`group_id` が `Some(gid)` であれば対象グループの `member_ids` にも追加する。
- `I4`: `register_manual_asset` に空白のみのパスを渡した場合、または存在しないか不正な WAV ファイルをロードした場合でも、既存の `VoxidConfig`、`config.toml`、および稼働中の他チャンネルの音声処理は変更または停止されない。
- `I5`: アセットスキャンをバックグラウンドで実行している間、`VoxidShellState::blocking_reason()` は常に `None` を返し、`LoadingTracker::is_spinner_visible(now_ms)` は経過時間 500 ms 未満で `false`、500 ms 以上で `true` を返す。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| ディレクトリが空かつ `manual_assets` も空 | `entries` が空になり、`empty_state` が `NoAssetsInLibrary` を返す | `I1, I2` |
| 同一パス `assets/bgm/a.wav` がスキャンと手動登録の双方に存在 | `entries` に重複なく 1 件だけ含まれる | `I1` |
| `Bgm` が 1 件、`Sfx` が 0 件で `category = Some(Sfx)`、`query = ""` | `empty_state` が `NoAssetsInCategory(Sfx)` を返す | `I2` |
| `Bgm` アセットを未所属 Input 領域へドロップ | `LoopAudio`（`auto_play = true`）の入力が追加される | `I3` |
| `Sfx` または `Recorded` アセットをグループ `g1` へドロップ | `OneShotAudio`（`auto_play = false`）が追加され、`g1.member_ids` に含まれる | `I3` |
| `register_manual_asset` に空白パス `""` または `"   "` を渡す | エラーが返り、`VoxidConfig` と `config.toml` が変更されない | `I4` |
| アセットスキャン経過 499 ms と 500 ms | 499 ms で `false`、500 ms で `true`、ともに `blocking_reason()` が `None` | `I5` |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: アセット一覧パネルに `Bgm`、`Sfx`、および `Recorded` の各カテゴリのアセットが表示され、アセットまたはフィルタ結果が 0 件のときは [ADR 0016](0016-ui-empty-state-design-principle.md) に従った種別別の Empty State と次の導線が表示されること。
- `A2`: 500 ms 以上かかるアセットスキャン中にタブ切替やチャンネル選択などの UI 操作がブロックされず、500 ms 到達時点で非ブロッキングのローディング表示が現れ、スキャン完了時に自動で消去されること。
- `A3`: アセット一覧から `DraggedAsset` をサイドバーの Input 領域またはグループへドラッグ＆ドロップすると、カテゴリに応じた `LoopAudio` または `OneShotAudio` の入力チャンネルが追加され、`config.toml` へ保存されるとともに `WavFileDecoder` でエンジンへロードされること。
- `A4`: `LoopAudio` として追加された BGM 入力およびループ有効化した `Recorded` 入力に対し、`Play` と `Stop` の操作で `EngineCommand::SetLoopPlaying` が送信され、クリップ末尾から先頭へ途切れなくループ再生および停止ができること。

## テスト設計

不変条件 `I1` から `I5` および受けいれ条件 `A1` から `A4` のロジックは、`crates/voxid` と `crates/voxid-gui` の単体テストおよび統合テストで検証する。
自動テストは実装に先立って作成し、次の名前を付ける。

- `adr0019_i1_catalog_scans_three_categories_and_deduplicates`: 3 カテゴリのディレクトリ走査、拡張子 `.wav` フィルタ、および手動登録との重複排除を確かめる。
- `adr0019_i2_a1_asset_browser_empty_state_distinguishes_causes`: ライブラリ空、カテゴリ空、および検索不一致の各境界で `AssetBrowserEmptyState` が期待どおりのバリアントを返すことを確かめる。
- `adr0019_i3_a3_drop_asset_maps_category_to_input_kind_and_group`: `Bgm`、`Sfx`、および `Recorded` のドロップ追加が正しい `InputSourceKind`、`auto_play`、グループ所属、`config.toml` 保存、および `WavFileDecoder` ロードへ結び付くことを確かめる。
- `adr0019_i4_manual_asset_rejects_empty_path_and_invalid_wav_isolates_fault`: 空白パスの手動登録拒否、および壊れた WAV ファイルのドロップ時に他チャンネルと既存設定が保たれることを確かめる。
- `adr0019_i5_a2_asset_scan_uses_non_blocking_loading_threshold`: アセットスキャン中の `blocking_reason()` が常に `None` であり、499 ms 未満と 500 ms 以上の `LoadingTracker` 遷移が正しく動くことを確かめる。

実ウィンドウでの手動確認として、`ADR 0019 A1, A2, A3, A4` を確かめる。
GUI を起動して `Assets` タブを開き、空状態の表示、手動登録と 3 カテゴリのフィルタ、アセット行からサイドバー Input 領域およびグループへのドラッグ＆ドロップ追加、ならびに追加された BGM の `Play` と `Stop` によるシームレスループ再生と再起動後の復元のすべてを目視と聴感で確認する。

## トレードオフ

左サイドバーを `Devices` と `Assets` のタブ切替にする方式は、同時にすべてのデバイス一覧とアセット一覧を常時並べて表示できないため、ドラッグ開始時に `Assets` タブからサイドバー内の Input 領域へドロップする導線を工夫する必要がある。
具体的には、独立した右ペインを新たに占有せず既存の 3 ペイン構成を維持する利点を優先し、`Assets` タブ内またはドロップ先として機能する専用の Input ドロップゾーン（およびノードエディタ／グループバー）を常に受け入れ先として配置することで操作性を確保した。

また、`Recorded` カテゴリの既定を `OneShotAudio` とする判断は、収録したセリフや効果音素材を意図せず自動ループさせてしまう誤操作を防ぐためである。
一方で、録音したループ素材を BGM として使いたい利用者に向けては、ドロップ後の `set_file_playback_loop_enabled` による 1 クリックのループ有効化で対応する。

## 参考文献

- [ADR 0012: サイドバーのドラッグ＆ドロップによるグループ管理および入出力とグループ名のインライン編集](0012-gui-drag-group-and-device-rename.md)
- [ADR 0015: リアルタイム音声入出力ランタイムとファイル音源入力（ループおよびワンショット）](0015-realtime-audio-io-and-file-sources.md)
- [ADR 0016: UI のデザイン原則と Empty State の仕様](0016-ui-empty-state-design-principle.md)
- [ADR 0018: 非ブロッキング UI 原則と 500 ms ローディング表示しきい値](0018-non-blocking-ui-and-loading-threshold.md)
- [voxid 仕様書](../specifications.md)
