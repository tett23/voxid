# ADR 0012: サイドバーのドラッグ＆ドロップによるグループ管理および入出力とグループ名のインライン編集

Status: accepted-pending

## 文脈

[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) と [ADR 0009](0009-gui-engine-and-metering-integration.md) により、`voxid-gui` は左サイドバーで入力、出力、および DCA グループを追加および表示し、`GuiEngineBridge` を介して `config.toml` と音声エンジンへ同期する基盤を備えている。
しかし、現在の GUI には作成した入力チャンネルをドラッグ操作でグループへ追加、移動、または解除する導線が存在しない。
さらに、利用者がサイドバーやインスペクタ上で入出力デバイスおよびグループの表示名を編集する手段も実装されていない。

そのため、利用者が `config.toml` を手編集したり CLI を併用したりせずとも、GUI 上で直感的にグループ編成と表示名の変更を完結できる設計を定める必要がある。
本 ADR では、サイドバーのドラッグ＆ドロップによるグループ所属管理、インスペクタでのインライン名前編集 UI、およびそれらを永続化して音声エンジンと同期するコアとブリッジの API を決定する。

## 調査した事項

現在のリポジトリ実装を調査した結果、以下の状態を確認した。

まず、`crates/voxid/src/config.rs` の `ChannelGroup` は `member_ids: Vec<String>` を保持し、`check_mixer_state` がすべての `member_ids` 要素が `inputs` または `outputs` に存在することを検証している。
しかし、`check_mixer_state` は `inputs`、`outputs`、および `groups` の `name` フィールドが空文字列または空白文字のみであるかを検査していない。

次に、`crates/voxid/src/edit.rs` には `add_group_member` と `remove_group_member` が存在するものの、他のグループから外して別グループへ移動する単一のアトミック操作が存在しない。
また、デバイスおよびグループの表示名を変更する `rename_device` や `rename_group` に相当する編集関数も存在しない。
なお、`add_device` は `config.graph` が `Some` の場合に端点ノードを生成し、`label` にデバイス名を、`device_id` に不変のデバイス ID を設定している。

さらに、`crates/voxid-gui/src/bridge.rs` の `GuiEngineBridge` は、構造変更時に `apply_structural_config` を用いて `config.toml` へアトミック保存し、`EmbeddedInGui` 時は `runtime.reload_config` を、`AttachedClient` 時は `IpcRequest::ReloadConfig` を実行する仕組みを持つ。
一方で、`GuiEngineBridge` にはデバイスのグループ割り当てや名前変更を行うメソッドがなく、`sync_into_shell_state` は `IoGroup::member_ids` を空のまま構築し、`selected_target` を先頭チャンネルへ初期化している。

最後に、`crates/voxid-gui/src/app.rs` の `render_sidebar` はグループ行（`group-row-{id}`）、グループ配下の入力行、および未所属入力行を描画しているが、ドラッグ＆ドロップのイベントハンドラを持たない。
また、`render_inspector` と `render_sidebar` はデバイス名とグループ名を静的テキストとして描画するのみであり、フォーカス管理やキーボード入力による名前編集 UI を持たない。

## 実装すること

本 ADR では、サイドバーのグループ管理、インライン名前編集 UI、およびコアとブリッジの API の 3 点を実装する。

### 1. サイドバーでのドラッグ＆ドロップによるグループ管理

サイドバーの各入力チャンネル行（`ch-row-{cid}`）に対し、GPUI の `on_drag` を用いてドラッグ操作を開始できるようにする。
ドラッグ開始時は `DraggedChannel { channel_id: ChannelId }` をペイロードとして保持し、ドラッグ中のチャンネル名を示す軽量なゴースト要素を描画する。

ドロップ先は、各グループヘッダ行（`group-row-{gid}`）およびグループ配下の領域と、未所属入力を配置するグループ外領域（`unassigned-drop-zone`）の 2 種類を設ける。
ドラッグ中のポインタがドロップ可能領域上にある間は、対象領域の枠線と背景色をハイライト表示してドロップ先を明示する。
グループヘッダまたはグループ配下へのドロップを受け付けたときは、折りたたまれたグループであっても受け入れ、対象入力をそのグループへ所属させる。
既に別のグループに所属していた入力を他グループへドロップした場合は、元のグループから外して新しいグループへ移動する。
グループ外領域へドロップした場合は、現在のグループから外して未所属状態にする。

ドロップ確定時、UI は `GuiEngineBridge::assign_device_group` を呼び出して永続化とエンジン同期を行い、`sync_into_shell_state` で表示を更新する。
ブリッジを持たないブラウザ試用状態では、メモリ上の `VoxidShellState` のグループ所属のみを直接更新する。

### 2. 入出力およびグループ名のインライン編集 UI

左サイドバー下部のインスペクタ（`render_inspector`）において、選択中の入力デバイス、出力デバイス、またはグループのタイトル行に編集ボタン（および名前のダブルクリック導線）を配置する。
利用者が編集を開始すると、`VoxidApp` は `InlineRenameState` を生成し、現在の `name` を編集バッファへ複製したうえでテキスト入力要素へフォーカスを移す。

編集中の入力要素では `on_key_down` によって文字入力と `Backspace` を受け付け、`Enter` キーで確定、`Escape` キーまたは別の選択対象への切り替えで編集をキャンセルする。
確定時は入力文字列の前後の空白をトリムした結果を `GuiEngineBridge::rename_device` または `GuiEngineBridge::rename_group` へ渡す。
トリム後の文字列が空である場合は変更を拒否し、`VoxidApp::last_error` へエラーメッセージを設定して編集前の `name` を維持する。

表示名（`name`）を変更しても、不変の内部識別子であるデバイス `id` およびグループ `id` は変更しない。
そのため、`sends` の `input_id` と `output_id`、`groups[].member_ids`、および `graph` のノード `id`、`device_id`、およびエッジ参照は一切破壊されない。

### 3. コアおよびブリッジ API

`crates/voxid/src/edit.rs` に、`rename_device`、`rename_group`、および `assign_device_group` の純粋編集関数と、空名拒否を表す `EditError::EmptyName` を追加する。
`rename_device` は `new_name.trim()` が空のとき `Err(EditError::EmptyName)` を返し、有効な名前のときは対象デバイスの `name` を更新する。
さらに、`config.graph` が `Some` である場合は、対象デバイスの `id` を `device_id` として持つ端点ノード（`GraphNodeKind::Input` または `GraphNodeKind::Output`）の `label` も同じ値へ更新する。

`rename_group` は `new_name.trim()` が空のとき `Err(EditError::EmptyName)` を返し、有効な名前のときは対象グループの `name` を更新する。
`assign_device_group` は対象デバイスと指定グループの存在を検証したうえで、すべてのグループの `member_ids` から対象デバイス ID を除去し、`group_id` が `Some(gid)` のときのみ該当グループの `member_ids` へ追加する。

`crates/voxid-gui/src/bridge.rs` の `GuiEngineBridge` には、`rename_device`、`rename_group`、および `assign_device_group` を追加する。
各メソッドは `channel_config_id` または `group_config_id` で永続 ID を解決し、`voxid::edit` の関数で新しい `VoxidConfig` を生成したのち、既存の `apply_structural_config` を用いて `config.toml` のアトミック保存と `ReloadConfig` 同期を実行する。
さらに、`sync_into_shell_state` では `IoGroup::member_ids` へ所属メンバーの `ChannelId` を格納し、再同期前に有効だった `selected_target` の選択対象が可能な限り維持されるように改善する。

## 実装しないこと

ドラッグ＆ドロップによるサイドバー上の入力や出力の任意順序並び替えは実装しない。
これは、`VoxidConfig::normalized` が保存時にデバイスおよびグループを `id` の昇順で正規化する決まりと衝突するためである。

出力バスをグループへドラッグ＆ドロップで所属させる UI も本 ADR では実装しない。
コアの `assign_device_group` は入力と出力の双方の ID を受け入れる設計とするが、サイドバーの出力セクションは独立したバス一覧として維持する。

デバイス `id` およびグループ `id` 自体の変更機能、ならびに Wasm ブラウザ試用モードでの永続ストレージ保存も本 ADR の対象外とする。

## 型とデータ構造

`crates/voxid/src/edit.rs` に追加するエラーバリアントおよび関数シグネチャは次のとおりである。

```rust
pub enum EditError {
    // 既存のバリアントは変更しない
    EmptyName,
}

/// 入力または出力デバイスの表示名を変更する。
/// `new_name` の前後空白を除いた結果が空であれば `EditError::EmptyName` を返す。
pub fn rename_device(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    id: &str,
    new_name: &str,
) -> Result<VoxidConfig, EditError>;

/// チャンネルグループの表示名を変更する。
/// `new_name` の前後空白を除いた結果が空であれば `EditError::EmptyName` を返す。
pub fn rename_group(
    config: &VoxidConfig,
    id: &str,
    new_name: &str,
) -> Result<VoxidConfig, EditError>;

/// デバイスを指定グループへ所属させるか、`None` のときは全グループから外す。
/// 既に別グループへ所属している場合は移動として扱う。
pub fn assign_device_group(
    config: &VoxidConfig,
    kind: Option<DeviceKind>,
    device_id: &str,
    group_id: Option<&str>,
) -> Result<VoxidConfig, EditError>;
```

`crates/voxid-gui/src/bridge.rs` の `GuiEngineBridge` に追加するメソッドは次のとおりである。

```rust
impl GuiEngineBridge {
    /// UI のチャンネル ID に対応するデバイスの表示名を変更し、永続化と再同期を行う。
    pub fn rename_device(&mut self, cid: ChannelId, new_name: &str) -> Result<(), EngineError>;

    /// UI のグループ ID に対応するグループの表示名を変更し、永続化と再同期を行う。
    pub fn rename_group(&mut self, gid: GroupId, new_name: &str) -> Result<(), EngineError>;

    /// UI の入力チャンネルを指定グループへ所属させるか、None で所属を解除する。
    pub fn assign_device_group(
        &mut self,
        cid: ChannelId,
        gid: Option<GroupId>,
    ) -> Result<(), EngineError>;
}
```

`crates/voxid-gui/src/app.rs` に追加するドラッグペイロードとインライン編集状態は次のとおりである。

```rust
/// サイドバーのドラッグ＆ドロップで受け渡すチャンネル識別子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraggedChannel {
    pub channel_id: ChannelId,
}

/// サイドバーのドロップ先種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarDropTarget {
    Group(GroupId),
    Unassigned,
}

/// インスペクタでのインライン名前編集状態。
#[derive(Debug, Clone)]
pub struct InlineRenameState {
    pub target: SelectionTarget,
    pub buffer: String,
    pub focus_handle: gpui::FocusHandle,
}
```

## 不変条件

- I1: `edit::rename_device` および `edit::rename_group` は、前後空白を除いた結果が空となる `new_name` に対して `Err(EditError::EmptyName)` を返し、元の `VoxidConfig` を変更しない。
- I2: `edit::rename_device` で有効な `new_name` を適用したとき、対象デバイスの `id`、他のデバイス、すべての `sends`、すべての `groups[].member_ids`、および `graph` のノード `id` とエッジは変化せず、対象デバイスの `name` と対応端点ノードの `label` のみがトリム後の文字列へ更新される。
- I3: `edit::assign_device_group` で `group_id` に `Some(gid)` を指定したとき、対象 `device_id` は全グループのうち `id == gid` の 1 グループの `member_ids` にのみちょうど 1 回含まれ、`None` を指定したときはどのグループの `member_ids` にも含まれない。
- I4: `edit::assign_device_group` に存在しない `device_id` または存在しない `group_id` を指定したとき、`Err(EditError::DeviceNotFound)` または `Err(EditError::GroupNotFound)` を返し、元の `VoxidConfig` を変更しない。
- I5: `GuiEngineBridge` の `rename_device`、`rename_group`、および `assign_device_group` は、検証に失敗したとき `config.toml`、メモリ上の `VoxidConfig`、およびエンジン状態を変更せず、成功したときのみ `config.toml` への保存と `ReloadConfig` 同期を完了する。
- I6: `InlineRenameState` は `Enter` 確定時にトリム済み文字列を適用して編集状態を終了し、`Escape` 押下または別の `SelectionTarget` への切り替え時に編集バッファを破棄して元の表示名を維持する。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `new_name` に `""` または `"  \t\n "` を渡す | `Err(EditError::EmptyName)` が返り、元の設定と `config.toml` が変更されない | I1, I5 |
| `new_name` に `"  Main Mic  "` を渡してデバイス名を変更 | `name` が `"Main Mic"` になり、`id`、`sends`、`member_ids`、および `graph` エッジが不変に保たれる | I2 |
| 未所属デバイスをグループ A、続いてグループ B、最後に `None` へ割り当て | グループ A からグループ B へのみ移動し、最後に全グループから外れる | I3 |
| 既にグループ A に属するデバイスを再度グループ A へ割り当て | グループ A の `member_ids` に重複なく 1 回だけ存在する | I3 |
| 存在しない `group_id = Some("missing")` を指定して割り当て | `Err(EditError::GroupNotFound)` が返り、元のグループ所属が維持される | I4, I5 |
| 編集バッファを `"New Name"` へ変更後に `Escape` を押下、または別対象を選択 | 変更が破棄され、元の表示名が維持される | I6 |

## 受けいれ条件

- A1: サイドバーで未所属の入力チャンネル行をグループヘッダまたはグループ配下領域へドラッグ＆ドロップすると、対象入力がそのグループへ追加されて配下へ移動する。
- A2: グループに所属している入力チャンネル行を別のグループへドラッグ＆ドロップすると元グループから外れて移動し、グループ外領域へドロップすると未所属へ戻る。
- A3: ドラッグ中にポインタ下のグループヘッダおよびグループ外領域がハイライト表示され、ドロップ先を視覚的に識別できる。
- A4: インスペクタで選択中の入力デバイス、出力デバイス、またはグループの名前編集を開始し、有効な名前を入力して `Enter` で確定すると、サイドバー、インスペクタ、`config.toml`、およびエンジン状態へ反映され、`Escape` でキャンセルできる。
- A5: 空文字列または空白のみの文字列を確定しようとした場合、エラー表示が出て拒否され、既存の名前とルーティング参照が保たれる。

## テスト設計

不変条件 `I1` から `I6` および受けいれ条件 `A1` から `A5` は、`voxid` と `voxid-gui` の自動単体テスト、ブリッジ統合テスト、および実ウィンドウでの手動確認により検証する。
自動テストは実装に先立って作成し、次の名前を付ける。

- `adr0012_i1_rename_rejects_empty_and_whitespace_names`: `rename_device` と `rename_group` が空文字列および空白のみの文字列を `EditError::EmptyName` で拒否し、元設定を変更しないことを確かめる。
- `adr0012_i2_rename_device_and_group_preserves_ids_and_references`: デバイスとグループの表示名変更（前後空白のトリムを含む）で、`id`、`sends`、`groups[].member_ids`、および `graph` エッジが維持され、端点ノードの `label` が追従することを確かめる。
- `adr0012_i3_assign_device_group_moves_idempotently_and_unassigns`: 未所属からの追加、別グループへの移動、同一グループへの冪等割り当て、および `None` による解除を確かめる。
- `adr0012_i4_assign_device_group_rejects_unknown_device_or_group`: 存在しないデバイス ID またはグループ ID に対してエラーが返り、元設定が保たれることを確かめる。
- `adr0012_i5_bridge_persists_rename_and_group_assignment_and_reloads`: 一時ディレクトリ上の `GuiEngineBridge` でリネームとグループ割り当てを実行し、`config.toml` への保存、エンジンへの再読み込み同期、および異常系での無変更を確かめる。
- `adr0012_i6_inline_rename_commit_and_cancel_state_transitions`: `InlineRenameState` の編集開始、`Enter` 確定（トリム適用）、`Escape` キャンセル、および選択切り替えによる破棄の状態遷移を確かめる。

実ウィンドウでの手動確認手順として、`ADR 0012 A1, A2, A3, A4, A5` を確認する。
GUI を起動して入力デバイスを 2 つ以上、出力デバイスを 1 つ以上、グループを 2 つ作成し、未所属入力のグループへのドラッグ＆ドロップ、別グループへの移動、グループ外領域への解除、ドラッグ中ハイライト、ならびにインスペクタでの入力、出力、およびグループの名前の `Enter` 確定、`Escape` キャンセル、空文字拒否エラー、および再起動後の `config.toml` 復元を目視で確かめる。

## トレードオフ

`assign_device_group` を呼んだ際に既存の全グループから対象デバイスを外してから新しいグループへ追加する設計は、1 つの入力が同時に複数のグループへ所属する構成を表現できない。
しかし、サイドバーの折りたたみツリー表示と OBS スタイルの単一所属モデル（`ChannelMixerState::group_id: Option<GroupId>`）では 1 入力 1 グループを前提としており、移動時の解除忘れや重複表示を防ぐため、単一所属の移動セマンティクスを採用した。

また、インライン名前編集をサイドバー行の直接編集ではなく左インスペクタのタイトル行に配置する設計は、行の直接ダブルクリックに比べて編集前に行を選択する 1 クリックが増える場合がある。
一方で、狭いサイドバー行にドラッグ判定、折りたたみトグル、有効無効ボタン、ソロボタンとテキスト入力ボックスを同居させると誤操作やレイアウト崩れを招くため、十分な幅とエラー表示領域を持つインスペクタ側を主編集箇所として採用した。

## 参考文献

- [ADR 0003: ステレオ音声ミキサー、ルーティングエンジンおよびスナップショットの設計](0003-stereo-mixer-routing-and-snapshots.md)
- [ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
- [ADR 0009: GUI、オーディオエンジン、BS.1770-4 計測、およびネイティブドライバ接続の統合](0009-gui-engine-and-metering-integration.md)
- [voxid 仕様書](../specifications.md)
