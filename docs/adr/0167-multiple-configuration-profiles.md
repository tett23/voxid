# ADR 0167: 複数の構成プロファイル管理と宣言的切替

Status: superseded {"changes":[{"part":"実装すること / 3.（構成プロファイルの保存、名前の変更、削除の手順）","by":["docs/adr/0247-lock-config-read-modify-write.md"],"kind":"supplement"},{"part":"実装すること / 2. 構成プロファイルとマシンローカル設定の境界","by":["docs/adr/0254-show-monitor-device-by-name.md"],"kind":"supplement","note":"マシンごとの設定の一覧に last_monitor_device を足す。"},{"part":"構成プロファイルの中身の表と、アセットの一覧の置き場所","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 で、デッキの設定とアセットの一覧を player.toml に移す。"}],"depends":["docs/adr/0158-declarative-state-reconciler-architecture.md","docs/adr/0161-obs-websocket-scene-preset-switching.md"]}

## 文脈

現在の voxid は、単一の `config.toml` にすべてのオーディオ設定とマシンローカル設定を混在して保持している。
そのため、利用者が用途別の構成（例: 雑談配信用、ゲーム配信用、収録用）を切り替えたい場合、オーディオグラフ、入力出力デバイス、マスター EQ、サイドチェインダッキング、BGM デッキ、および SE ボタンを含む `config.toml` 全体を手動で差し替えなければならない。

さらに、既存の `config.toml` にはウィンドウ位置（`window_bounds`）、UI レイアウト（`ui_layout`）、Stream Deck 連携の認証トークンを含む `local_bridge`、および録音先ディレクトリ（`recording.output_dir`）などの環境固有の設定も同居している。
この状態で `config.toml` 全体を丸ごと差し替えると、用途変更のたびにウィンドウ位置がずれ、`local_bridge` や [ADR 0161](0161-obs-websocket-scene-preset-switching.md) の `obs_websocket` 接続が切断される問題が生じる。

一方、既存のプリセット機構にはボイスプロファイル（`profiles/<id>.toml`）とミキサースナップショット（`snapshots/<id>.toml`）があるが、いずれもオーディオグラフ全体や DSP 設定をまとめて切り替える単位ではない。
そこで本 ADR では、再利用可能なオーディオ設定一式を「構成プロファイル（Configuration Profile）」として独立させ、[ADR 0158](0158-declarative-state-reconciler-architecture.md) の `EngineReconciler::diff` と [ADR 0161](0161-obs-websocket-scene-preset-switching.md) の OBS シーン連動を用いて、マシンローカル設定を壊さずに原子的に切り替える仕組みを定める。

## 調査した事項

`.worktrees/poc`（`0e224bbcd66a55a96c4d259c83400133d46b84c2`）および本提案 worktree `.worktrees/adr-proposals`（`9204998dc24c839e2dcad891834f2b568eac551c`）のコードと ADR を調査し、以下の事実を確認した。

- **現行 `VoxidConfig` のフィールド構成**:
  `VoxidConfig`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の 20 行目〜65 行目）は、`schema_version`、`audio`、`active_snapshot`、`active_profile`、`monitor_device`、`inputs`、`input_order`、`outputs`、`output_order`、`groups`、`sends`、`graph`、`assets`、`howling_guard`、`window_bounds`、`ui_layout`、`recording`、`ducking`、`master_eq`、`bgm_deck`、`se_queues`、`se_buttons`、および `local_bridge` を単一構造体に保持する。
  [ADR 0161](0161-obs-websocket-scene-preset-switching.md) はさらに `obs_websocket: ObsWebSocketConfig` を追加する計画である。
- **既存プリセットが保持する範囲と保持しない範囲**:
  `VoiceProfileConfig`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の 1793 行目〜1809 行目、`profiles/<id>.toml`）は音声変換パラメータ（`mode`、`params`、`target_f0_hz`、`baseline`、`stages`）のみを保持し、組み込みプリセット ID は `moe-voice`、`ikemen-voice`、`ikemen-sampled` である（[crates/voxid-cli/src/profile_cmd.rs](../../crates/voxid-cli/src/profile_cmd.rs) の 36 行目〜43 行目）。
  `crates/voxid/src/config.rs` の `MixerSnapshot`（1347 行目〜1359 行目、`snapshots/<id>.toml`）は `inputs`、`outputs`、`groups`、`sends` のみを保持し、`crates/voxid/src/mixer/types.rs` の `MixerSnapshot`（119 行目〜130 行目）は `monitor_device`、`inputs`、`groups`、`buses` のみを保持する。
  したがって、どちらの `MixerSnapshot` も `graph`、`master_eq`、`ducking`、`howling_guard`、`bgm_deck`、`se_queues`、`se_buttons`、`audio`、`active_profile`、`input_order`、および `output_order` を保持しない。
- **既存ファイル操作とパストラバーサル検証**:
  `entity_path`（[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs) の 361 行目〜371 行目）は、ID が空でなく、先頭が `.` でなく、ASCII 英数字と `-`、`_`、`.` だけで構成されることを検証して `<base_dir>/<dir>/<id>.toml` を組み立てる。
  `is_valid_profile_id`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の 1813 行目〜1819 行目）も同じ文字集合を検証しており、`write_atomic`（[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs) の 667 行目〜687 行目）は一時ファイル作成、同期、および rename による原子的書き込みを提供する。
- **Reconciler と `commit_config_on_runtime` の分類規則**:
  `.worktrees/poc/crates/voxid/src/engine/reconciler.rs` の `EngineReconciler::diff` は、差分を `NoOp`、`LiveCommands`、`Structural { requires_stream_rebuild: false }`、および `Structural { requires_stream_rebuild: true }` の 4 経路へ分類する。
  `requires_stream_rebuild`（同ファイル 254 行目〜303 行目）は `schema_version`、`audio`、`monitor_device`、`se_queues`、`howling_guard` の閾値系フィールド、および入出力デバイス数と識別系フィールド（`id`、`source_kind`、`app_selector`、`driver_device`、`audio_file`、`mute_system_output`、`target_kind`）の変化で `true` を返す。
  `requires_graph_or_topology_rebuild`（同ファイル 305 行目〜378 行目）はデバイス名、`groups` 構成、`sends` の追加や削除や再有効化、`ducking` の追加や削除や参照変更、`se_buttons` の構成変更、および `graph` のノードやエッジや `node_groups` 構造変更で `true` を返し、[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) の 591 行目にある `reload_config` を通じて `EngineCommand::SwapCompiledGraph` を送出する。
  なお、現行の `commit_config_on_runtime`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) の 1269 行目〜1354 行目）は `crossfade_ms` 引数をまだ持たず、[ADR 0161](0161-obs-websocket-scene-preset-switching.md) の実装で `crossfade_ms` を `SmoothedParam::set_target` へ渡す拡張が予定されている。
- **録音ターゲット検証とトップバー表示**:
  `check_recording_config`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の 2740 行目〜2784 行目）は `recording.output_dir` の安全性に加えて、`recording.target` が `inputs` または `outputs` の実在 ID を参照することを検証し、不在時は `ValidationError::DanglingRecordingTarget` を返す。
  GUI の `render_top_bar`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の 5598 行目〜5606 行目）は現在 `Snapshot: <name>` と `Profile: <name>` の 2 つのセレクタを表示している。

## 実装すること

### 1. 用語と責務の分離

混乱を避けるため、本 ADR では 3 種類の設定ファイルを次のように定義し、以後この用語のみを用いる。

| 用語 | ファイル配置 | 保持する範囲 | 状態 |
| --- | --- | --- | --- |
| ボイスプロファイル（Voice Profile） | `profiles/<id>.toml` | 音声変換パラメータのみ（例: `moe-voice`、`ikemen-voice`、`ikemen-sampled`） | 既存（[ADR 0038](0038-voice-conversion-engine-and-profile-management.md)） |
| ミキサースナップショット（Mixer Snapshot） | `snapshots/<id>.toml` | ミキサーのフェーダー、ミュート、ソロ、およびセンドの状態 | 既存（[ADR 0003](0003-stereo-mixer-routing-and-snapshots.md)） |
| 構成プロファイル（Configuration Profile） | `config-profiles/<id>.toml` | 再利用可能なオーディオ設定一式（グラフ、入出力、DSP、デッキ、SE、および参照プリセット ID） | 本 ADR で追加 |

構成プロファイルはボイスプロファイルとミキサースナップショットを置き換えない。
むしろ、構成プロファイルは `active_profile` および `active_snapshot` として既存の ID を参照しつつ、その土台となるデバイス構成とグラフ構成を丸ごと切り替える上位の単位として機能する。

### 2. 構成プロファイルとマシンローカル設定の境界

ルート `config.toml` に保存するフィールドを、構成プロファイルへ切り出す「オーディオ設定セクション」と、ルート `config.toml` に常駐させる「マシンローカル設定セクション」に明確に分割する。
この境界により、構成プロファイルを切り替えてもウィンドウが移動せず、`obs_websocket` 接続や `local_bridge` 認証が失われない。

| 区分 | 含まれるフィールド | 扱い |
| --- | --- | --- |
| 構成プロファイル（`config-profiles/<id>.toml`） | `schema_version`、`id`、`name`、`description`、`audio`（任意の上書き）、`active_snapshot`、`active_profile`、`inputs`、`input_order`、`outputs`、`output_order`、`groups`、`sends`、`graph`、`howling_guard`、`ducking`、`master_eq`、`bgm_deck`、`se_queues`、`se_buttons` | 切替時に対象プロファイルの内容を適用する。`audio` が `None` のときはルート `config.toml` の `audio` を継承する。 |
| マシンローカル設定（ルート `config.toml`） | `window_bounds`、`ui_layout`、`local_bridge`、`obs_websocket`、`recording`（`output_dir` と `target`）、`assets`、`monitor_device`、`active_config_profile`、基底 `audio` | 切替時に一切上書きせず保持する。`recording.target` はマージ後の `inputs` および `outputs` に対して検証する。 |

`VoxidConfig` に `active_config_profile: Option<String>` を追加し、既定値は `None` とする。
`active_config_profile` が `None` のときは、従来どおりルート `config.toml` のインライン設定をそのまま使用する後方互換モードとして動作する。

構成プロファイルが選択されている状態でも、ルート `config.toml` にはマシンローカル設定に加えて直近に適用済みのオーディオ設定スナップショットを残す。
ただし、`active_config_profile` が `Some(id)` のときは `config-profiles/<id>.toml` を再利用可能な正本とみなし、切替や明示的読み込み時にはそのファイルの内容とルート `config.toml` のマシンローカル設定をマージして候補 `VoxidConfig` を構築する。

### 3. 永続化と CRUD 操作

`crates/voxid/src/fs.rs` に構成プロファイル用のヘルパー群を追加する。
保存先は `config.toml` と同じディレクトリ配下の `config-profiles/<id>.toml` とし、既存の `entity_path(config_path, "config-profiles", id)` を再利用することで、空 ID、先頭 `.`、`..`、`/`、`\`、空白、および記号を含む不正 ID を一貫して拒否する。

構成プロファイルの ID 検証には、既存の `is_valid_profile_id` と同一規則の `is_valid_config_profile_id` を `crates/voxid/src/config.rs` に追加する。
ファイルの読み書きはすべて `write_atomic` を用い、読み込み時には TOML パース、個別検証、およびファイル名の ID と TOML 内の `id` フィールドの一致確認（不一致は `FsError::ConfigProfileIdMismatch`）を行う。

サポートする CRUD および入出力操作は次のとおりである。

- **Save / Auto-save**: `active_config_profile` が `Some(id)` の状態でユーザーが明示的に保存したとき、またはオーディオ設定の永続化フラッシュ（Auto-save）が走ったとき、現在のオーディオ設定セクションを `config-profiles/<id>.toml` へ原子的に書き戻す。Auto-save はマシンローカル設定をファイルに含めない。
- **Save As**: 現在の `VoxidConfig` のオーディオ設定セクションを新しい `id` と `name` で `config-profiles/<id>.toml` へ保存し、既存 ID との衝突時は明示的な上書き指定（`--force`）がない限り `FsError::ConfigProfileAlreadyExists` で拒否する。
- **Duplicate**: 既存の `config-profiles/<source_id>.toml` を検証付きで読み込み、新しい `target_id` と任意の新 `name` で複製する。複製時はアクティブプロファイルを切り替えない。
- **Rename**: 既存プロファイルファイルを新しい `new_id` と任意の新 `name` で保存し、旧ファイルを削除する。対象プロファイルが `active_config_profile` と一致する場合は `config.toml` の `active_config_profile` を更新し、`obs_websocket.scene_bindings` 内で旧 ID を参照するエントリがあれば同時に `new_id` へ書き換えて原子的に保存する。
- **Delete**: 非アクティブな `config-profiles/<id>.toml` を削除する。アクティブなプロファイルの削除要求は既定で `FsError::ConfigProfileInUse` として拒否し、先に別プロファイルへ切り替えるか、明示的なインラインフォールバック指定（`--fallback-inline`）で `active_config_profile` を `None` に戻してから削除する操作のみ許可する。
- **Export / Import**: Export は指定 ID の構成プロファイルを検証後に任意の出力パスへ原子的に書き出す。Import は外部 TOML ファイルを検証し、別 ID 指定（`--id`）またはファイル内の `id` で `config-profiles/<id>.toml` へ取り込む。Import はルート `config.toml` のマシンローカル設定を変更せず、既存 ID と衝突した場合は `--force` がない限り拒否する。

### 4. Reconciler 経由の原子的な切替とロールバック

構成プロファイルの切替は、常に `merge_config_profile(base, profile) -> VoxidConfig` で候補構成を組み立ててから、[ADR 0158](0158-declarative-state-reconciler-architecture.md) の `EngineReconciler::diff` および `commit_config_on_runtime` 経路で原子的に実行する。
`merge_config_profile` は `base`（ルート `config.toml` 由来の現在の `VoxidConfig`）のマシンローカル設定をそのまま維持し、オーディオ設定セクションのみを `profile` で置き換える。
`profile.audio` が `Some(audio)` の場合のみ `audio` を上書きし、`None` の場合は `base.audio` を維持する。

切替の実行手順は次の 4 段階とする。

1. 対象 `config-profiles/<id>.toml` を読み込み、ID 整合性と構成要素を検証する。
2. `merge_config_profile(&current_config, &profile)` で候補 `candidate` を構築し、`candidate.active_config_profile = Some(id)` を設定した上で `candidate.validate()` を実行する（`recording.target` のダングリング参照もここで検出する）。
3. `EngineReconciler::diff` および `commit_config_on_runtime`（[ADR 0161](0161-obs-websocket-scene-preset-switching.md) の `crossfade_ms` ランプ拡張を含む）へ `candidate` を渡してエンジンへ反映する。
4. エンジン反映が成功した場合にのみ、`config.toml` を原子的に更新して `committed_config` と `active_config_profile` を確定する。

`EngineReconciler::diff` が返す計画に応じたランタイム挙動は次のとおりとする。

- デバイス構成、`sample_rate`、`buffer_frames`、`se_queues`、および `howling_guard` の構造項目が一致し、パラメータやトグルやメタデータのみが異なる場合、`ReconcilePlan::LiveCommands`（または `NoOp`）を選択し、オーディオストリームを停止せず、`SwapCompiledGraph` も発行せずに [ADR 0161](0161-obs-websocket-scene-preset-switching.md) の `crossfade_ms`（既定 30.0 ms、許容範囲 `0.0..=500.0` ms）ランプで滑らかに適用する。
- デバイス構成、`sample_rate`、`buffer_frames`、`se_queues`、および `howling_guard` の構造項目は一致するが、グラフトポロジ、デバイス名、`groups`、`sends` の追加や再有効化、`ducking` 構造、または `se_buttons` 構造が異なる場合、`ReconcilePlan::Structural { requires_stream_rebuild: false }` を選択し、オーディオストリームを停止せずに `SwapCompiledGraph` と [ADR 0161](0161-obs-websocket-scene-preset-switching.md) の `crossfade_ms` ランプで差し替える。
- `audio`（`sample_rate` や `buffer_frames`）、入出力デバイス数や識別系フィールド、`se_queues`、または `howling_guard` の閾値系フィールドが異なる場合、`ReconcilePlan::Structural { requires_stream_rebuild: true }` を選択してクリーンなストリーム再構築を行う。

いずれかの段階でファイル不在、ID 不一致、TOML 構文エラー、バリデーションエラー（ダングリング `recording.target` を含む）、またはランタイムコミットエラーが発生した場合、処理は直ちに中断する。
このとき、`active_config_profile`、`committed_config`、`runtime.config()`、および `config.toml` のいずれも変更しない（完全ロールバック）。

### 5. OBS WebSocket v5 連携の拡張

[ADR 0161](0161-obs-websocket-scene-preset-switching.md) で導入される `ObsSceneBinding` に、任意の `config_profile_id: Option<String>` フィールドを追加する。
これにより、本 ADR は [ADR 0161](0161-obs-websocket-scene-preset-switching.md) の `ObsSceneBinding` 検証規則（従来は `snapshot_id` と `profile_id` の少なくとも一方を必須としていた）を拡張し、`config_profile_id`、`snapshot_id`、`profile_id` のうち少なくとも 1 つが指定されていれば有効とする。

1 つの `ObsSceneBinding` に複数のターゲットが同時に指定されている場合は、決定論的な次の順序で単一の候補 `VoxidConfig` へ合成してから、`EngineReconciler::diff` を 1 回だけ呼び出す。

1. `config_profile_id` があれば、対象構成プロファイルを現在の `VoxidConfig` へ `merge_config_profile` で適用して土台のオーディオ設定を確定する。
2. `snapshot_id` があれば、対象 `MixerSnapshot` を手順 1 の結果へ重ねてフェーダー、ミュート、ソロ、およびセンドを更新する。
3. `profile_id` があれば、対象 `VoiceProfileConfig` を手順 2 の結果へ重ねて音声変換パラメータと `active_profile` を更新する。

この 1 回の合成とコミットにより、シーン切替時に複数回の中間 `SwapCompiledGraph` やストリーム再構築が走ることを防ぐ。
また、`obs_websocket` 設定自体はマシンローカル設定としてルート `config.toml` に留まるため、構成プロファイルを切り替えても OBS WebSocket 接続は維持される。

### 6. GUI と CLI

GUI の `render_top_bar`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)）に、既存の `Snapshot:` および `Profile:` セレクタと並列に構成プロファイルセレクタ（`Config: <name>`、`active_config_profile` が `None` のときは `Config: (inline)`）を追加する。
セレクタのドロップダウンからは、一覧からの Switch、現在設定の Save、別名での Save As、および Manage モーダル（Duplicate、Rename、Delete、Export、Import）を開けるようにする。

CLI には `voxid config-profile` サブコマンドを追加し、`list`、`save`、`switch`、`rename`、`delete`、`export`、および `import` を提供する。
既存の `voxid profile`（ボイスプロファイル）および `voxid snapshot`（ミキサースナップショット）とは明確にサブコマンド名を分けることで、操作対象の取り違えを防ぐ。

## 実装しないこと

- 既存の `profiles/<id>.toml`（ボイスプロファイル）および `snapshots/<id>.toml`（ミキサースナップショット）のフォーマット変更や廃止。
- 構成プロファイルファイル内へのマシンローカル設定（`window_bounds`、`ui_layout`、`local_bridge`、`obs_websocket`、`recording.output_dir`、`assets`、`monitor_device`）の保存や取り込み。
- 構成プロファイル間の差分継承チェーン（多重の `extends` 構造）。`audio` が `None` のときにルート `config.toml` の `audio` を継承する単一段の規則のみを持つ。
- クラウド同期や外部リポジトリからの自動ダウンロード機能。共有はローカルの `export` および `import` で行う。
- オーディオスレッド上でのファイル I/O、TOML 解析、設定検証、ヒープメモリ確保、またはロック取得。

## 型とデータ構造

`crates/voxid/src/config.rs` に以下の型を追加し、`VoxidConfig` に `#[serde(default, skip_serializing_if = "Option::is_none")] pub active_config_profile: Option<String>` を追加する。

```rust
/// Reusable audio configuration persisted at `config-profiles/<id>.toml`.
///
/// Machine-local settings (`window_bounds`, `ui_layout`, `local_bridge`,
/// `obs_websocket`, `recording`, `assets`, `monitor_device`, and
/// `active_config_profile`) always stay in root `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigProfile {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional audio format override; inherits root `config.toml`'s `audio` when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_profile: Option<String>,
    #[serde(default)]
    pub inputs: Vec<InputDevice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_order: Vec<String>,
    #[serde(default)]
    pub outputs: Vec<OutputDevice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_order: Vec<String>,
    #[serde(default)]
    pub groups: Vec<ChannelGroup>,
    #[serde(default)]
    pub sends: Vec<MixerSend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph: Option<AudioGraphConfig>,
    #[serde(default)]
    pub howling_guard: HowlingGuardConfig,
    #[serde(default)]
    pub ducking: Vec<SidechainDuckingConfig>,
    #[serde(default, skip_serializing_if = "ParametricEqConfig::is_default")]
    pub master_eq: ParametricEqConfig,
    #[serde(default)]
    pub bgm_deck: BgmDeckConfig,
    #[serde(default)]
    pub se_queues: Vec<SeQueueConfig>,
    #[serde(default)]
    pub se_buttons: Vec<SeButtonConfig>,
}

/// Validates a configuration profile ID using the same path-safe rule as `is_valid_profile_id`.
#[must_use]
pub fn is_valid_config_profile_id(id: &str) -> bool {
    is_valid_profile_id(id)
}

/// Merges `profile`'s audio section with `base`'s machine-local section without
/// mutating either input.
#[must_use]
pub fn merge_config_profile(base: &VoxidConfig, profile: &ConfigProfile) -> VoxidConfig {
    let mut merged = base.clone();
    merged.active_config_profile = Some(profile.id.clone());
    if let Some(ref audio) = profile.audio {
        merged.audio = audio.clone();
    }
    merged.active_snapshot = profile.active_snapshot.clone();
    merged.active_profile = profile.active_profile.clone();
    merged.inputs = profile.inputs.clone();
    merged.input_order = profile.input_order.clone();
    merged.outputs = profile.outputs.clone();
    merged.output_order = profile.output_order.clone();
    merged.groups = profile.groups.clone();
    merged.sends = profile.sends.clone();
    merged.graph = profile.graph.clone();
    merged.howling_guard = profile.howling_guard.clone();
    merged.ducking = profile.ducking.clone();
    merged.master_eq = profile.master_eq.clone();
    merged.bgm_deck = profile.bgm_deck.clone();
    merged.se_queues = profile.se_queues.clone();
    merged.se_buttons = profile.se_buttons.clone();
    merged
}
```

[ADR 0161](0161-obs-websocket-scene-preset-switching.md) の `ObsSceneBinding` は次のように拡張する。

```rust
/// Mapping from an OBS program scene name to a configuration profile, snapshot, and/or voice profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObsSceneBinding {
    pub scene_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
}
```

`crates/voxid/src/config.rs` の `ValidationError` には、`EmptyConfigProfileId`、`InvalidConfigProfileId { id: String }`、および `EmptyConfigProfileName` を追加する。
`crates/voxid/src/fs.rs` の `FsError` には、`ConfigProfileNotFound { id: String, path: PathBuf }`、`ConfigProfileIdMismatch { expected: String, found: String }`、`ConfigProfileInUse { id: String }`、および `ConfigProfileAlreadyExists { id: String }` を追加する。

`config-profiles/game-stream.toml` の最小例は次のとおりである。

```toml
schema_version = 1
id = "game-stream"
name = "Game Stream"
description = "Low-latency mic + game ducking layout"
active_profile = "moe-voice"

[audio]
sample_rate = 48000
buffer_frames = 128

[[inputs]]
id = "mic-1"
name = "Mic"
source_kind = "hardware"
driver_device = "USB Mic"
gain_db = 0.0
enabled = true
muted = false
solo = "off"
phase_invert = false
delay_ms = 0.0
conversion_bypass = false
pan = 0.0
```

## CLI の呼び出しとヘルプ

`crates/voxid-cli/src/main.rs` に `config-profile` サブコマンドを追加する。
実行例の構文は次のとおりである。

```text
voxid config-profile list
voxid config-profile save <ID> [--name <NAME>] [--description <TEXT>] [--include-audio] [--activate] [--force]
voxid config-profile switch <ID> [--crossfade-ms <MS>]
voxid config-profile rename <ID> <NEW_ID> [--name <NAME>]
voxid config-profile delete <ID> [--fallback-inline]
voxid config-profile export <ID> --output <PATH>
voxid config-profile import <PATH> [--id <ID>] [--name <NAME>] [--force]
```

Duplicate 操作は、GUI の Manage モーダルおよび `voxid::fs::duplicate_config_profile` 関数で提供する。
CLI からの複製は `export` と `import --id`、または `switch` 後の `save <NEW_ID>` で実行できるため、サブコマンド数を最小に保つ。

`voxid config-profile --help` の出力は次の文面とする。

```text
Manage reusable audio configuration profiles (config-profiles/<id>.toml)

Usage: voxid config-profile <COMMAND>

Commands:
  list    List available configuration profiles and mark the active profile
  save    Save the current audio configuration section as a profile
  switch  Validate and atomically switch to a configuration profile
  rename  Rename a configuration profile and update references
  delete  Delete an inactive configuration profile (or fall back to inline)
  export  Export a validated configuration profile to a TOML file
  import  Import a validated configuration profile from a TOML file
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## 不変条件

- `I1`: `merge_config_profile(base, profile)` は `base` のマシンローカル設定（`window_bounds`、`ui_layout`、`local_bridge`、`obs_websocket`、`recording`、`assets`、`monitor_device`）を一切変更せず、かつ `profile.audio` が `None` のときは `base.audio` をそのまま保持する。
- `I2`: 構成プロファイルのファイルパス解決および `active_config_profile` の検証は、空文字列、先頭 `.`、`..`、`/`、`\`、空白、および ASCII 英数字と `-`、`_`、`.` 以外の文字を含む ID を拒否し、`config-profiles/` ディレクトリ外への読み書きを発生させない。
- `I3`: `switch` 実行時にデバイス構成、`sample_rate`、`buffer_frames`、`se_queues`、および `howling_guard` の構造項目が一致する場合、`EngineReconciler::diff` は `requires_stream_rebuild: true` を返さず、オーディオストリームを停止せずに `LiveCommands`（`SwapCompiledGraph` なし）または `Structural { requires_stream_rebuild: false }`（`SwapCompiledGraph` あり）で適用する。
- `I4`: 構成プロファイルの読み込み失敗、ID 不一致、検証エラー（ダングリング `recording.target` を含む）、またはランタイムコミットエラーが発生した場合、`active_config_profile`、`committed_config`、`runtime.config()`、および `config.toml` は切替前の値と一致したまま変化しない。
- `I5`: 現在アクティブな構成プロファイルの削除要求は `--fallback-inline` 指定なしでは `ConfigProfileInUse` で拒否され、`rename` 成功時は `config.toml` の `active_config_profile` と `obs_websocket.scene_bindings[].config_profile_id` が同一更新で新 ID へ書き換えられる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `window_bounds`、`ui_layout`、`local_bridge`、`obs_websocket`、`recording`（`output_dir` と `target`）、`assets`、`monitor_device` を設定した `base` へ別プロファイルをマージする | マシンローカル設定の 7 項目すべてが `base` と完全一致し、オーディオ設定セクションのみが置き換わる | `I1` |
| `profile.audio = None` と `profile.audio = Some(48000 / 128)` の各プロファイルをマージする | `None` では `base.audio` が維持され、`Some` ではプロファイルの `audio` で上書きされる | `I1` |
| 空 `""`、`"."`、`".."`、`"../etc"`、`"a/b"`、`".hidden"`、`"a b"` の各 ID を CRUD 操作および `validate()` に渡す | すべてエラーとして拒否され、`config-profiles/` 外にファイルが作成や参照されない | `I2` |
| 同一デバイス構成と `audio` を持つ別プロファイルへ切り替える（パラメータのみ変更 vs グラフトポロジ変更） | パラメータのみ変更では `LiveCommands`（`SwapCompiledGraph` 0 回）、トポロジ変更では `Structural { requires_stream_rebuild: false }` が返り、ストリームは停止しない | `I3` |
| `audio.buffer_frames` または入力デバイス数が異なるプロファイルへ切り替える | `Structural { requires_stream_rebuild: true }` が返り、ストリーム再構築が行われる | `I3` |
| 不正 TOML、ID 不一致、存在しない ID、または `recording.target` が欠落するプロファイルへ切り替える | エラーが返り、`active_config_profile`、`committed_config`、`runtime.config()`、`config.toml` がすべて元のまま残る | `I4` |
| `active_config_profile = Some("a")` のときに `delete("a")` を `--fallback-inline` なしとありで実行する | 指定なしは `ConfigProfileInUse` で拒否され、指定ありは `active_config_profile = None` へ更新後にファイルが削除される | `I5` |
| `active_config_profile = Some("a")` かつ `obs_websocket.scene_bindings` が `"a"` を参照する状態で `rename("a", "b")` を実行する | `config-profiles/b.toml` が作られ、`a.toml` が消え、`active_config_profile` と該当バインディングが `"b"` に更新される | `I5` |
| 1 件の `ObsSceneBinding` に `config_profile_id`、`snapshot_id`、`profile_id` をすべて指定してシーン切替する | 構成プロファイル、スナップショット、ボイスプロファイルの順で単一候補へ合成され、`EngineReconciler::diff` が 1 回だけ実行される | `I1, I3, I4` |

## 受けいれ条件

- `A1`: `config-profiles/<id>.toml` の Save、Save As、Duplicate、Rename、Delete（アクティブ保護と `--fallback-inline`）、Export、Import、および不正 ID によるパストラバーサル拒否が単体および結合テストで確認できる。
- `A2`: 構成プロファイルの切替時にマシンローカル設定（`window_bounds`、`ui_layout`、`local_bridge`、`obs_websocket`、`recording`、`assets`、`monitor_device`）が維持され、デバイス構成と `audio` が一致する場合はストリーム非停止（`LiveCommands` または `requires_stream_rebuild: false`）で、異なる場合は `requires_stream_rebuild: true` で適用され、失敗時は完全ロールバックすることを自動テストで確認する。
- `A3`: [ADR 0161](0161-obs-websocket-scene-preset-switching.md) の `ObsSceneBinding` に `config_profile_id` を指定したシーンイベントが、単独および `snapshot_id` や `profile_id` との併用で単一の `EngineReconciler::diff` コミットへ合成されて適用されることを自動テストで確認する。
- `A4`: GUI トップバーの `Config: <name>` セレクタ（未設定時 `(inline)`）と Save / Save As / Switch / Manage 操作、および CLI `voxid config-profile` サブコマンド（`list`、`save`、`switch`、`rename`、`delete`、`export`、`import`）が動作することを自動テストで確認する。

## テスト設計

テスト関数名は `adr` スキルの規則に従い、`adr0167_i<番号>_<内容>` および `adr0167_a<番号>_<内容>` とする。
すべてのテストは `#[ignore]` を付けずに `cargo test` で実行する。

- `crates/voxid/tests/adr0167_config_profiles.rs`（新規単体および結合テスト）:
  - `adr0167_i1_merge_preserves_machine_local_and_optional_audio`: 7 種類のマシンローカル設定が不変であること、および `profile.audio` が `None` と `Some` の各境界で期待どおり継承または上書きされることを検証する。
  - `adr0167_i2_a1_crud_export_import_and_path_traversal_rejected`: Save、Save As、Duplicate、Export、Import の正常系と、衝突エラー、ID 不一致、および不正 ID 群の拒否を検証する。
  - `adr0167_i3_a2_switch_plan_classification_without_unnecessary_rebuild`: パラメータ差分のみの切替が `LiveCommands`、トポロジ差分のみが `Structural { requires_stream_rebuild: false }`、`audio` またはデバイス変更が `Structural { requires_stream_rebuild: true }` になることを検証する。
  - `adr0167_i4_a2_failed_switch_rolls_back_completely`: 構文エラー、存在しない ID、ID 不一致、ダングリング `recording.target`、およびランタイムエラーの各ケースで `active_config_profile`、`committed_config`、`runtime.config()`、`config.toml` が変化しないことを検証する。
  - `adr0167_i5_a1_delete_guard_and_rename_updates_references`: アクティブ削除の拒否と `--fallback-inline` 許可、および `rename` 時の `active_config_profile` と `obs_websocket.scene_bindings` 同時更新を検証する。
  - `adr0167_i1_i3_i4_a3_obs_binding_merges_config_profile_snapshot_and_voice`: `config_profile_id` 単独および `snapshot_id`、`profile_id` 併用時の適用順序と、単一 `EngineReconciler::diff` コミットを検証する。
- `crates/voxid-gui/tests/adr0167_config_profile_selector.rs`（新規 GUI テスト、GPUI `test-support`）:
  - `adr0167_i1_a4_top_bar_config_selector_and_manage_modal`: トップバーの `Config: (inline)` と `Config: <name>` 表示切替、Save、Save As、Switch、および Manage モーダルの操作を検証する。
- `crates/voxid-cli/tests/adr0167_config_profile_cli.rs`（新規 CLI テスト）:
  - `adr0167_i2_i5_a4_config_profile_cli_subcommands`: `voxid config-profile list`、`save`、`switch`、`rename`、`delete`、`export`、`import` の終了コード、出力、およびエラー時の非破壊性を検証する。

## トレードオフ

構成プロファイルとマシンローカル設定を分割することで、構成プロファイルファイル単体では `recording.target` や `monitor_device` を表現できず、別マシンへ `import` した際に `recording.target` が存在しないデバイス ID を指す場合は切替が検証エラーで止まる。
しかし、誤った物理出力や録音先を暗黙に上書きする方が事故リスクが高いため、明示的なエラーとロールバックで停止し、利用者に再選択を促す方が安全である。

また、ルート `config.toml` にマシンローカル設定だけでなく直近のオーディオ設定スナップショットも残す設計は、ディスク上の重複をわずかに増やす。
一方で、`active_config_profile = None` の既存構成との後方互換性を完全に保ち、プロファイルファイルが一時的に欠損しても起動と調査を継続できる利点が勝る。

さらに、CLI から `duplicate` サブコマンドを省き `export` と `import --id` または `save` に集約すると、1 手の複製コマンドは無くなる。
しかし、CLI のサブコマンド一覧を簡潔に保ち、ヘルプの見通しを良くする効果がある。

## 参考文献

- [ADR 0001: クレート分割構成、プレーンテキスト TOML 設定管理、および CLI 基盤](0001-crate-layout-cli-and-plaintext-config.md)
- [ADR 0003: ステレオ音声ミキサー、ルーティングエンジンおよびスナップショットの設計](0003-stereo-mixer-routing-and-snapshots.md)
- [ADR 0038: 声変換エンジンとプロファイル管理](0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携](0041-bgm-deck-se-queues-and-stream-deck-control.md)
- [ADR 0088: 設計原則: UI 操作、パラメータ変更、および非同期処理で 2D/3D 波形の更新と描画を止めない（波形非停止原則）](0088-design-principle-uninterrupted-waveform-continuity.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [ADR 0161: OBS WebSocket v5 連携によるシーン連動プリセット切替](0161-obs-websocket-scene-preset-switching.md)
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)
- [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs)
- [crates/voxid/src/mixer/types.rs](../../crates/voxid/src/mixer/types.rs)
- [crates/voxid/src/mixer/snapshot.rs](../../crates/voxid/src/mixer/snapshot.rs)
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs)
- [crates/voxid-cli/src/profile_cmd.rs](../../crates/voxid-cli/src/profile_cmd.rs)
- `.worktrees/poc/crates/voxid/src/engine/reconciler.rs`（`0e224bbcd66a55a96c4d259c83400133d46b84c2` 時点、本提案 worktree には未反映）
