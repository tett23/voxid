# ADR 0223: BGM と SE のアセットを入力にせず、デッキに対応する入力から流す

Status: superseded {"changes":[{"part":"デーモンがデッキの曲の展開と設定を持ち、再生の要求を受けること","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 でプレーヤーへ移す。"}]}

## 文脈

今の Voxid は、BGM や SE のアセット（音声ファイルと録音した音）を一つ足すたびに、ミキサーの入力チャンネルを一つ作る。
BGM デッキのトラックは `InputSourceKind::LoopAudio` の入力そのものであり、フォーリーループも `LoopAudio` の入力（`role = Foley`）であり、単発の効果音は `InputSourceKind::OneShotAudio` の入力である。
そのため、サイドバーの入力の一覧には、`BGM Loop`、`SFX One-Shot`、録音した `voxid-rec-20261220-051154` のように、アセットの数だけ入力が並ぶ。

しかし、指示者は「BGM や SE は入力には入れない。対応している入力から流れる」と指摘し、これをアプリの仕様の不具合とした。
入力は、ゲイン、パン、センド、グループ、グラフのノードを持つミキサーの経路の単位であり、曲や効果音の一つずつを表すものではない。
SE はすでに、キューごとに一つの `SeQueue` 入力から流れ、アセットは SE パッド（`se_buttons`）として登録されるだけである。
一方で BGM とフォーリーループは、アセットごとに入力を作り、どの入力から音が出るかが選んだトラックによって変わる。

したがって本 ADR では、BGM、フォーリーループ、SE のアセットを入力にしないことを決める。
BGM は BGM デッキに対応する一つの入力から、フォーリーループはフォーリーループに対応する一つの入力から、SE は今と同じく SE キューの入力から流す。
アセットは、それぞれのデッキのトラックまたはパッドとして登録するだけにする。
あわせて、アセットごとの入力を持つ既存の `config.toml` を読み込むときの移行を定める。

## 調査した事項

`main`（コミット `49ce28c`）の作業ツリーで、`rg` と `sed -n` を使って次のことを確かめた。
`config.toml` は作業ツリーの未コミットの変更を含むものを読んだ（`git diff --stat` で `config.toml | 747` 行の変更を確認）。

### 1. 入力の種別とファイルの音源

- `crates/voxid/src/config.rs:1600-1610` の `InputSourceKind` は `Virtual`、`PhysicalDevice`、`Application`、`SystemAudio`、`LoopAudio`、`OneShotAudio`、`SeQueue` の 7 つである。
- `crates/voxid/src/config.rs:1615-1619` の `LoopAudioRole` は `Bgm`（既定）と `Foley` を持ち、`crates/voxid/src/config.rs:1631-1638` の `AudioFileSourceConfig` が `path`、`auto_play`、`role` を持つ。
- `crates/voxid/src/config.rs:4029-4036` の検証は、`LoopAudio` と `OneShotAudio` の入力に空でない `audio_file.path` を求める。
- `crates/voxid/src/config.rs:2838` の `MAX_MIXER_INPUTS` は `crate::backend::DEFAULT_MAX_INPUTS`（`crates/voxid/src/backend/mod.rs:106` で `32`）であり、`crates/voxid/src/config.rs:3994` で入力がこれを超える構成を拒む。アセットごとに入力を作ると、アセットの数がこの上限を消費する。
- 入力を持つ TOML は 3 つある。`VoxidConfig`（`config.rs:21-72`）は `inputs`、`input_order`、`groups`、`sends`、`graph`、`recording`、`ducking`、`bgm_deck`、`se_queues`、`se_buttons` を持つ。`ConfigProfile`（`config.rs:2501-2540`）は `recording` を除く同じ項目を持ち、`merge_config_profile`（`config.rs:2551-2573`）が `VoxidConfig` に写す。`MixerSnapshot`（`config.rs:1843-1855`、`from_toml_str` は `config.rs:3540`）は `inputs`、`outputs`、`groups`、`sends` だけを持ち、`edit::apply_snapshot`（`crates/voxid/src/edit.rs:1046-1058`）がこの 4 項目を丸ごと置き換える。
- `ducking` の入力への参照は、`SidechainDuckingConfig` の `trigger_source_id` と `target_id`（`DuckingTarget::Input`）である（`config.rs:575-596`）。

### 2. アセットや録音から入力が作られる経路

アセットから入力を作る経路は次のとおりである。
どの経路も、最後は `GuiEngineBridge::prepare_file_audio_input_from_asset`（`crates/voxid-gui/src/bridge/assets.rs:299`）または `add_file_audio_input` を通り、`inputs` に `LoopAudio` か `OneShotAudio` の入力を 1 件足す。

| 経路 | 呼び出し元 | 作る入力 |
| --- | --- | --- |
| サイドバーの入力領域とグループへのドロップ | `crates/voxid-gui/src/app/views/sidebar.rs:151`、`:470` → `add_asset_to_input`（`crates/voxid-gui/src/app/driver_assets.rs:2073`） | `resolve_drop_source_kind`（`crates/voxid/src/asset_catalog.rs:239-256`）で、`Bgm` と `Recorded` は `LoopAudio`、`Sfx` は `OneShotAudio` |
| Assets タブの `+` ボタンと `Drop asset here to add as Input` | `crates/voxid-gui/src/app/views/assets_sidebar.rs:616`、`:648` → `add_asset_to_input` | 同上 |
| ノードエディタへのドロップ | `crates/voxid-gui/src/node_editor/interaction.rs:1256` → `add_file_audio_input_from_asset` | 同上 |
| BGM デッキ（`bgm-deck-card`）へのドロップ | `crates/voxid-gui/src/app/views/bgm_se.rs:938` → `add_asset_to_bgm_deck`（`driver_assets.rs:2111`）→ `add_bgm_track_from_asset`（`bridge/assets.rs:350-363`） | `LoopAudio`、`role = Bgm`、`auto_play = false` |
| Foley Loops カードへのドロップ | `bgm_se.rs:1113` → `add_asset_to_foley_loops`（`driver_assets.rs:2134`）→ `add_foley_loop_from_asset`（`bridge/assets.rs:366-379`） | `LoopAudio`、`role = Foley`、`auto_play = false` |
| 入力ピッカーの `Loop Audio (BGM)` と `Foley / One-Shot Audio (SFX)` | `assets_sidebar.rs:927`、`:954` → `add_picked_file_input`（`driver_assets.rs:1316`） | `BGM Loop`（`assets/bgm_loop.wav`、`LoopAudio`）と `SFX One-Shot`（`assets/sfx.wav`、`OneShotAudio`） |
| CLI の `voxid devices add --kind loop_audio` と `one_shot_audio` | `crates/voxid-cli/src/main.rs:750-765` | `LoopAudio` と `OneShotAudio` |

一方で、SE パッドへの登録（`add_asset_as_se_button_in_queue`、`driver_assets.rs:2162`）は `se_buttons` にパッドを足すだけである。
移し先のキューは `GuiEngineBridge::build_se_button_config`（`bridge/assets.rs:428-460`）が決め、指定のキューが有効な `SeQueue` 入力を持てばそれを、無ければ `se_queues` の並び順で最初の有効な `SeQueue` 入力を持つキューを選ぶ。
どのキューも有効な `SeQueue` 入力を持たないときに限り、入力の無いキューに `SeQueue` 入力を足すか、それも無ければ `SeQueueConfig` と `SeQueue` 入力を一つずつ作る（`edit::add_se_queue_input`）。
録音の登録（[ADR 0070](0070-register-recorded-audio-into-assets.md)）は録音を `Recorded` のアセットとして一覧に載せるだけで、入力を作る呼び出しは見つからなかった。
アセットのダブルクリックと Settings 画面から入力を作る経路は、`rg -n "click_count|double"` と `crates/voxid-gui/src/app/views/settings.rs` を読んだ範囲では見つからなかった。

`OneShotAudio` の入力には、ほかに次の導線がある。

- サイドバーの行の `Trigger`（`sidebar.rs:1073`）と `LoopAudio` の行の `Play` / `Stop`（`sidebar.rs:1053`）。
- 下部 SE デッキの `se-oneshot-trig-{id}` と `+ Pad`（`se-oneshot-to-pad-{id}`、`bgm_se.rs:1805-1816`）、およびインスペクタの `insp-add-to-se-pad`（`inspector.rs:505`）。これらは `oneshot_inputs`（`bgm_se.rs:552-568`）で `OneShotAudio` の入力を列挙する。

### 3. デッキとキューがどの入力を通って音を流すか

BGM デッキの音は、選んでいるトラックの入力に足される。
`crates/voxid/src/engine/graph.rs:395-401` は BGM ロールの `LoopAudio` 入力の位置を `bgm_track_input_indices` に集め、`graph.rs:874-878` は `bgm_target_input` を「再生中のトラックの入力、無ければ先頭の BGM 入力」とし、`graph.rs:917` と `:940-943` でデッキの出力 `bgm_scratch` をその入力にだけ足す。
そのため、トラックを切り替えると BGM が通る入力（ゲイン、センド、グループ、グラフの経路）も切り替わる。

BGM ロールの `LoopAudio` 入力は、自分のファイルスロットでも再生できる。
`crates/voxid/src/engine/runtime.rs:754-786` は BGM ロールの入力について、`BgmLoadClip` でデッキに曲を渡したうえで、同じ曲を `LoadFileClip` で入力自身のファイルスロットにも渡す。
`graph.rs:911-914` と `:932-939` は、ファイルスロットの音をその入力に足す。

フォーリーループと `OneShotAudio` の音は、それぞれの入力のファイルスロットから流れる（`graph.rs:911-914`、`runtime.rs:683-686`）。
SE は、キューごとの `se_scratch_per_queue` を、キューと同じ `id` を持つ `SeQueue` 入力に足す（`graph.rs:415-423`、`:880-892`、`:944-949`）。
SE は「キューに対応する一つの入力から流れ、アセットはパッドとして登録されるだけ」の形をすでに満たしている。

BGM デッキの有効の判定も入力に依っている。
`VoxidConfig::has_enabled_loop_audio_input`（`config.rs:3384-3390`）は有効な BGM ロールの `LoopAudio` 入力の有無で判定し、GUI は無いときに `Add a Loop Audio input to enable BGM Deck`（`bgm_se.rs:236`）を出す。
BGM のトラックの一覧 `bgm_tracks`（`bgm_se.rs:263-275`）と `foley_loop_tracks`（`bgm_se.rs:279`）は、どちらも `inputs` を絞り込んだものである。

### 4. 作業ツリーの `config.toml` の例

作業ツリーの `config.toml` には、アセットごとの入力が 7 件ある。

- `LoopAudio`（BGM ロール）: `in-10`、`in-11`（ダウンロードした曲）、`in-5`（`BGM Loop`、`assets/bgm_loop.wav`、`enabled = false`）。
- `OneShotAudio`: `in-6`（`SFX One-Shot`、`assets/sfx.wav`、`enabled = false`）、`in-8`（`voxid-rec-20261220-051154.wav`、`enabled = false`）、`in-9`（`in-11` と同じ mp3）。
- `SeQueue`: `se-queue-1`、`se-queue-2`。

`[bgm_deck]` の `active_track_id` は `"in-11"` であり、`[[se_buttons]]` には `in-9` と同じ mp3 を `se-queue-2` に載せたパッドが 1 件ある。
グループ `BGM-SE`（`grp-2`）の `member_ids` は `["in-5", "in-6", "in-8", "se-queue-1"]` である。
グラフの入力ノードは `in-in-5`、`in-in-6`、`in-se-queue-1` などであり、`in-10`、`in-11` のノードは無い。
`in-5`、`in-6`、`in-8` は `enabled = false`、`in-10`、`in-11`、`in-9` は `enabled = true` である。
この構成は、指示者の画面に `BGM Loop`、`SFX One-Shot`、`SE Queue 1`、`voxid-rec-…` が並んだことと合う。
`in-8` が `OneShotAudio` になった経路は、設定からは決められなかった（推測は「推測」の節に書く）。

### 5. 今の作りを決めた ADR

- [ADR 0015](0015-realtime-audio-io-and-file-sources.md) は、`LoopAudio` と `OneShotAudio` を入力の種別として足した。
- [ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) は、アセットのドロップで入力を作る経路（`実装すること / 2.`）を決めた。
- [ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) は BGM デッキと SE キューを足した。BGM のトラックを何で表すかは書いておらず、`SeQueue` を入力にすることだけを書いている（`実装すること / 2.`）。
- [ADR 0058](0058-disable-bgm-se-when-no-matching-input.md) は、BGM デッキの有効の条件を「有効な `LoopAudio` 入力がある」とした（`実装すること / 1.`、`I1`）。
- [ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md) は、ピッカーの `Foley / One-Shot Audio` と、`OneShotAudio` 入力から SE パッドを作る導線（`実装すること / 3.` の `se-oneshot-strip`、`4.` の `insp-add-to-se-pad`、`I1`〜`I3` の `OneShotAudio` の部分）を決めた。
- [ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) は、BGM デッキへのドロップで新しい `LoopAudio` 入力を作ること（`実装すること / 2.`、`I1`、`I5`）を決めた。
- [ADR 0210](0210-incremental-file-source-load-and-nonblocking-se-pad-add.md) は、`LoopAudio` と `OneShotAudio` の入力と `se_buttons` のデコード結果を使い回すキャッシュ（`I1`〜`I3`）と、`OneShotAudio` 入力から SE パッドを作る `start_add_oneshot_input_as_se_button` の非同期化（`I5`）を決めた。
- [ADR 0211](0211-recorded-foley-default-loop-playback.md) は、`Recorded` を入力に足すときの既定を `LoopAudio` にした。
- [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) は、フォーリーループを `role = Foley` の `LoopAudio` 入力として分けた（`実装すること / 1.`〜`3.`）。
- [ADR 0215](0215-bgm-track-context-menu-and-keyboard-removal.md) は、BGM トラックの削除を入力の削除（`StateAction::RemoveInput`）として決めた。

## 推測

`in-8`（`Recorded` の録音）が `OneShotAudio` になった経路は、[ADR 0211](0211-recorded-foley-default-loop-playback.md) より前の追加か、インスペクタのループ切り替え `set_file_playback_loop_enabled`（`crates/voxid/src/edit.rs:1554-1578`）と推測する。
[ADR 0211](0211-recorded-foley-default-loop-playback.md) 以降、`Recorded` を入力に足すときの既定は `LoopAudio` である。
本 ADR の決定は、この経路に依らない。

## 実装すること

### 1. デッキの入力とトラックのデータモデル（`crates/voxid/src/config.rs`）

`InputSourceKind` に `BgmDeck`（TOML 表記 `"bgm_deck"`）と `FoleyLoops`（TOML 表記 `"foley_loops"`）を足す。
`BgmDeck` の入力は BGM デッキの出力を流す入力であり、`FoleyLoops` の入力は再生中のフォーリーループすべてを足し合わせた音を流す入力である。
どちらの入力も、ほかの入力と同じくゲイン、パン、センド、グループ、グラフのノードを持つ。
検証は、`BgmDeck` と `FoleyLoops` の入力をそれぞれ 1 件以下に限る。

BGM のトラックは `BgmDeckConfig.tracks: Vec<AudioTrackConfig>` に、フォーリーループは新しい `FoleyLoopsConfig.tracks: Vec<AudioTrackConfig>`（`VoxidConfig.foley_loops`）に置く。
`ConfigProfile` にも `foley_loops` を足し、`ConfigProfile::from_config` と `merge_config_profile` は `bgm_deck` と同じく `foley_loops` を写す。
`bgm_deck.active_track_id` は、入力の `id` ではなく `bgm_deck.tracks` の `id` を指す。
検証は、トラックの `id` が同じ一覧の中で重ならないこと、`path` が空白だけでないこと、`active_track_id` が `bgm_deck.tracks` にあるか `None` であることを確かめる。

`LoopAudio` と `OneShotAudio` は、古い設定を読むためだけに残す。
読み込み時の移行（第 2 節）の後にこの二つの種別の入力が残った構成は、検証で `ValidationError::LegacyFileAudioInput { id }` として拒む。
`LoopAudioRole` と `AudioFileSourceConfig.role` は、移行の入力を読むためだけに残す。

### 2. 読み込み時の移行（`crates/voxid/src/config.rs`）

`VoxidConfig::from_toml_str`（`config.rs:3434-3440`）は、グラフの移行の後に `migrate_file_audio_inputs` を呼ぶ。
`migrate_file_audio_inputs` は純粋関数であり、`LoopAudio` と `OneShotAudio` の入力を次の表のとおりに移し、移した結果を `MigrationReport` として返す。

| 移す前 | 移した後 |
| --- | --- |
| `LoopAudio`、`role = Bgm` | `bgm_deck.tracks` に `{ id: 入力の id, name: 入力の name, path }` を足す |
| `LoopAudio`、`role = Foley` | `foley_loops.tracks` に `{ id, name, path }` を足す |
| `OneShotAudio` | `se_buttons` に `{ id: "se-pad-<入力の id>", label: 入力の name, queue_id: 移し先のキュー, asset_path: path }` を足す。同じ `queue_id` と `asset_path` のパッドが、移す前の `se_buttons` か、この移行で先に足したパッドにあれば足さない。パッドの `id` が既存のパッドと重なるときは、末尾に `-2`、`-3` のように番号を足す |

本節で「並び順」と書くときは、TOML の `inputs` の並び順を指す（`id` の文字列の順ではない）。

移し先のキューは、`GuiEngineBridge::build_se_button_config` の指定の無いときと同じ規則で選ぶ。
すなわち、`se_queues` の並び順で最初の、有効な `SeQueue` 入力を持つキューとする。
そのようなキューが無ければ、`SeQueue` 入力の無いキューの先頭を、それも無ければ新しく足す `SeQueueConfig`（`id` と `name` は `build_se_button_config` と同じく `next_unique_se_queue_id` で決める）を移し先とする。
この二つの場合のキューの `SeQueue` 入力は、[ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md) の自動作成のように新しく足すのではなく、下の規則で選ぶ代表の `OneShotAudio` 入力を書き換えて作る。
トラックの `id` は元の入力の `id` をそのまま使うため、`bgm_deck.active_track_id`（例 `"in-11"`）は書き換えずに有効のまま残る。
`bgm_deck.active_track_id` が BGM ロールの `LoopAudio` 入力を指していないとき（無い入力、フォーリーロール、ほかの種別）は、`None` にする。
入力の `enabled = false` は、トラックとパッドには持ち越さない。
トラックとパッドには有効と無効の区別が無いためである。

移した入力のミキサー上の設定は、デッキの入力一つにまとめる。
各デッキの入力（`BgmDeck`、`FoleyLoops`、新しく作った `SeQueue`）の代表を次の規則で選ぶ。

- `BgmDeck`: `bgm_deck.active_track_id` の入力。それが無ければ、並び順で最初の BGM ロールの入力。
- `FoleyLoops`: 並び順で最初のフォーリーロールの入力。
- 新しく作った `SeQueue`: 並び順で最初の `OneShotAudio` の入力。

`BgmDeck`、`FoleyLoops`、`SeQueue` の入力がすでにあるときは、代表を選ばずにその入力へ移し、その入力の設定を変えない。

代表の入力は、`id` を `"bgm-deck"`、`"foley-loops"`、または新しいキューの `id` に変え、種別をデッキの種別に変え、`audio_file` を外して残す（`name` はそれぞれ `"BGM Deck"`、`"Foley Loops"`、キューの `name` とする）。
`id` が既存の入力と重なるときは、`"bgm-deck-2"` のように末尾の番号を増やす。
代表のゲイン、パン、ミュート、ソロ、EQ などの入力の設定は、そのまま新しい入力の設定になる。
ただし新しい入力の `enabled` は、同じデッキへ移した入力が 1 件でも有効なら `true`、すべて無効なら `false` とする。
今の BGM デッキが、有効な BGM ロールの入力が 1 件でもあれば有効になる（`has_enabled_loop_audio_input`）ことに合わせるためである。
代表でない入力は消す。

入力を参照する設定は、消した入力と代表の入力の `id` を、新しい入力の `id` に付け替える。
対象は `sends`、`groups.member_ids`、`ducking` の `trigger_source_id` と `target_id`（`DuckingTarget::Input`）、`graph` の入力のエンドポイントのノード、`input_order`、`recording.target`（`VoxidConfig` だけ）である。
付け替えで同じものが二つになったとき（同じ出力へのセンド、同じグループの同じメンバー、同じ入力を指すノード、`input_order` の同じ `id`）は、代表の入力に由来するものを残し、ほかを消す。
代表の入力に由来するものが無ければ、並び順で最初の入力に由来するものを残す。
ノードを消したときは、そのノードにつながるエッジも消す。
ただし、既存のデッキの入力（`BgmDeck`、`FoleyLoops`、`SeQueue`）に移したときは、消した入力を参照する設定を付け替えずに消す。
既存の入力の経路を変えないためである。
この規則では、BGM が今通っている経路（再生中のトラックの入力の経路）は、すべて `BgmDeck` の入力の経路に残る。
代表でない入力にしか無かったセンド、グループの所属、グラフのノードも `BgmDeck` の入力に付くため、経路が増えることがある（「トレードオフ」の節）。

同じ移行を、入力を持つほかの TOML にもかける。
`ConfigProfile::from_toml_str`（`config.rs:2610-2616`、`profiles/*.toml`）は、`VoxidConfig` と同じ規則で移す（`recording` は持たないので付け替えない）。
`MixerSnapshot::from_toml_str`（`config.rs:3540`）は、`inputs`、`outputs`、`groups`、`sends` だけを持つため、トラックとパッドは作らず、入力の付け替えと削除だけを行う。
スナップショットでは `active_track_id` が分からないため、`BgmDeck` の代表は並び順で最初の BGM ロールの入力、`FoleyLoops` の代表は並び順で最初のフォーリーロールの入力とし、`OneShotAudio` の入力は参照ごと消す。
`edit::apply_snapshot` は `inputs` を丸ごと置き換えるため、スナップショットのデッキの入力の `id` が `config.toml` のデッキの入力の `id` と違っても（`bgm-deck-2` など）、適用後の構成ではスナップショットの入力が使われる。

移行は、移す入力が一つも無い構成を変えない。
移行は、移した後の構成にもう一度かけても変えない。
移行は、`inputs` の件数を増やさない。
デッキの入力は、どれも代表の入力を書き換えて作るためである。

移行で構成が変わったときは、GUI とデーモンは最初の保存の前に、元のテキストを `config.toml` と同じディレクトリの `config.toml.pre-adr0223.bak` に書き出す（すでにあれば書き出さない）。
GUI は、`MigrationReport` の件数（BGM トラック、フォーリーループ、SE パッド、消した入力、消した重複の参照）を一度だけ通知に出す。

作業ツリーの `config.toml` に当てはめると、次のようになる（推測ではなく第 2 節の規則を当てはめた結果である）。
`in-5`、`in-10`、`in-11` は `bgm_deck.tracks` の 3 件になり、`in-11` を代表として `bgm-deck` 入力が一つできる（`in-10` と `in-11` が有効なので `enabled = true`）。
グラフの `in-in-5` ノードは `bgm-deck` を指すようになり、`in-in-6` ノードは消える。
`in-6`、`in-8`、`in-9` は `se-queue-1` のパッド 3 件になる（`in-9` は `se-queue-2` にある同じ mp3 のパッドと `queue_id` が違うため足す）。
グループ `BGM-SE` の `member_ids` は `["bgm-deck", "se-queue-1"]` になる。
`in-5` は `bgm-deck` に付け替わり、`in-6` と `in-8` は既存の `se-queue-1` に移したため参照ごと消えるからである。

### 3. エンジン（`crates/voxid/src/engine/graph.rs`、`runtime.rs`）

BGM デッキの出力は、トラックではなく有効な `BgmDeck` 入力に足す。
`bgm_track_input_indices` と、`graph.rs:874-878` の「再生中のトラックの入力」の選び方を消し、`bgm_deck_input_index: Option<usize>` に置き換える。
`BgmDeckProcessor` のトラック数は `bgm_deck.tracks.len().max(1)` とし、`build_bgm_se_maps`（`runtime.rs:1512-1535`）の `bgm_track_index_map` は `bgm_deck.tracks` から作る。
`load_file_sources_with_options`（`runtime.rs:640` 以降）は、`bgm_deck.tracks` の曲を `BgmLoadClip` でデッキに渡すだけにし、入力のファイルスロットには渡さない。

フォーリーループは、トラックごとのスロットを持つ `foley_slots: Vec<FileSlot>` を事前に確保し、再生中のスロットを足し合わせて有効な `FoleyLoops` 入力に足す。
フォーリーループの再生と停止は `EngineCommand::FoleyLoopPlay { track_idx, playing }` で送り、曲は `EngineCommand::FoleyLoadClip { track_idx, clip }` で渡す。
入力ごとのファイルスロット（`file_slots`）と `LoadFileClip`、`TriggerOneShot`、`SetLoopPlaying` は、ファイルの音源を持つ入力が無くなるため消す。
[ADR 0210](0210-incremental-file-source-load-and-nonblocking-se-pad-add.md) のデコードのキャッシュは、`LoopAudio` と `OneShotAudio` の入力の代わりに `bgm_deck.tracks` と `foley_loops.tracks` のトラックを対象にし、`se_buttons` の扱いは変えない。
BGM とフォーリーのミックスは、[ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) `I1` と同じく、`process_block` の中でヒープの確保、ロック、ファイル I/O をしない。

### 4. デッキの有効の条件（[ADR 0058](0058-disable-bgm-se-when-no-matching-input.md) の BGM 部分を置き換える）

BGM デッキは、有効な `BgmDeck` 入力があるときに有効とする。
有効な `BgmDeck` 入力が無いときは、デッキの再生の操作を無効にし、`Add a BGM Deck input to enable BGM Deck` を出す。
トラックの追加（ドロップ、`+`）は、有効な `BgmDeck` 入力が無いときも受け付け、入力が無ければ `BgmDeck` 入力を一つ作る。
これは [ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md) の SE パッドの追加が `SeQueue` 入力を作るのと同じ扱いである。
Foley Loops も同じく、有効な `FoleyLoops` 入力の有無で再生の操作を有効と無効にし、トラックの追加で入力が無ければ作る。
エンジン、IPC、CLI、Local Bridge の BGM の操作は、有効な `BgmDeck` 入力が無いときに `EngineError::InvalidConfig` を返す。
SE の有効の条件（[ADR 0058](0058-disable-bgm-se-when-no-matching-input.md) の `SeQueue` 部分）は変えない。

### 5. GUI の経路（`crates/voxid-gui`）

アセットから入力を作る経路を消し、アセットの種別に応じてデッキに登録する。

| 経路 | 変えた後 |
| --- | --- |
| サイドバーの入力領域とグループ、`assets-input-drop-zone`、ノードエディタ | `DraggedAsset` を受け付けない（`drag_over` のハイライトも出さない）。`Drop asset here to add as Input` の領域を消す |
| Assets タブの `+` ボタン（`asset-add-{id}`） | `Bgm` は BGM デッキのトラック、`Recorded` は Foley Loops のトラック、`Sfx` は SE パッドに登録する。ボタンの名前は `Add {name} to BGM Deck` などとする |
| `bgm-deck-card` へのドロップ | `bgm_deck.tracks` にトラックを 1 件足し、`bgm_selected_track_id` を新しいトラックにする。再生の状態は変えない（[ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) `I1` のうち、入力を作る部分だけを置き換える） |
| `foley-loops-card` へのドロップ | `foley_loops.tracks` にトラックを 1 件足す |
| SE のカードとピルへのドロップ、`+ SE` | 変えない |
| 入力ピッカー | `Loop Audio (BGM)` と `Foley / One-Shot Audio (SFX)` を消し、`BGM Deck` と `Foley Loops` を置く。すでにその入力があるときは無効にする |

`OneShotAudio` 入力に依る導線（サイドバーの `ch-trig-{cid}`、`ch-play-{cid}`、下部の `se-oneshot-strip`、`se-oneshot-trig-{id}`、`se-oneshot-to-pad-{id}`、インスペクタの `insp-add-to-se-pad`、`insp-loop-play`、ループ切り替え、`insp-loop-role`）は消す。
BGM とフォーリーの間でトラックを移す操作は、`insp-loop-role` の代わりに、トラックの右クリックメニュー（[ADR 0215](0215-bgm-track-context-menu-and-keyboard-removal.md)）に `Move to Foley Loops` と `Move to BGM Deck` を置く。
BGM トラックの削除は、入力の削除（`StateAction::RemoveInput`）ではなく `StateAction::RemoveBgmTrack { id }` とし、同じく Undo に 1 ステップ積む。

### 6. CLI と IPC（`crates/voxid-cli`、`crates/voxid/src/engine/mod.rs`）

`voxid devices add --kind` から `loop_audio` と `one_shot_audio` を消し、`bgm_deck` と `foley_loops` を足す。
`voxid devices trigger`、`stop`、`play` と `IpcRequest::InputTrigger`、`InputLoopPlay` を消す。
BGM トラックの追加と削除に `voxid bgm add-track` と `voxid bgm remove-track` を、フォーリーループに `voxid foley add`、`remove`、`play` を足す。

### 7. 仕様書と README

`docs/specifications.md` は、次の段落を本 ADR に合わせて書き換え、本 ADR へのリンクを付ける。

- 275 行目の `voxid devices add` の `loop_audio` と `one_shot_audio`、`devices trigger` / `stop` / `play`。
- 305 行目のアセットのドラッグ＆ドロップによる入力の追加、`set_file_playback_loop_enabled`、`insp-loop-role`。
- 310〜311 行目の下部デッキの有効の条件と `insp-add-to-se-pad`。
- 312 行目の `InputSourceKind` の一覧。

README に入力の種別やアセットの追加の手順が書かれていれば、同じく直す（`rg -n "loop_audio|one_shot|LoopAudio|OneShot" README.md` では該当が無かった）。

## 実装しないこと

- SE キューの仕組み（`SeQueueConfig`、`SeButtonConfig`、キューごとの `SeQueue` 入力）は変えない。SE はすでに本 ADR の形を満たしている。
- BGM デッキを複数持つこと、デッキの入力を 2 件以上持つことはしない。
- 移行の前の形の `config.toml` を書き出すこと（書き戻し）はしない。移行は一方向である。
- 試聴（[ADR 0205](0205-waveform-excludes-removed-graph-nodes-and-nonpersistent-preview.md) の `preview_slot`）とフォーリー波形エディタは変えない。これらはもともと入力を作らない。
- アセットの一覧の走査と録音の登録（[ADR 0070](0070-register-recorded-audio-into-assets.md)）は変えない。

## 型とデータ構造

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputSourceKind {
    #[default]
    Virtual,
    PhysicalDevice,
    Application,
    SystemAudio,
    /// Legacy; accepted only as migration input (ADR 0223).
    LoopAudio,
    /// Legacy; accepted only as migration input (ADR 0223).
    OneShotAudio,
    SeQueue,
    BgmDeck,
    FoleyLoops,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrackConfig {
    pub id: String,
    pub name: String,
    pub path: String,
}

pub struct BgmDeckConfig {
    pub active_track_id: Option<String>, // id in `tracks`
    pub transition_mode: BgmTransitionMode,
    pub fade_seconds: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<AudioTrackConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FoleyLoopsConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<AudioTrackConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MigrationReport {
    pub bgm_tracks: usize,
    pub foley_tracks: usize,
    pub se_buttons: usize,
    pub removed_inputs: Vec<String>,
    pub dropped_duplicate_refs: usize,
}

pub fn migrate_file_audio_inputs(config: VoxidConfig) -> (VoxidConfig, MigrationReport);
```

TOML の例を示す。

```toml
[[inputs]]
id = "bgm-deck"
name = "BGM Deck"
source_kind = "bgm_deck"

[bgm_deck]
active_track_id = "in-11"
transition_mode = "fade"
fade_seconds = 2.0

[[bgm_deck.tracks]]
id = "in-11"
name = "さなのばくたん。2025 配信チケット特典 (mp3)"
path = "/path/to/track.mp3"

[[foley_loops.tracks]]
id = "foley-1"
name = "voxid-rec-20261220-051154"
path = "/path/to/voxid-rec-20261220-051154.wav"
```

## CLI の呼び出しとヘルプ

```console
$ voxid bgm add-track --help
Add an audio file as a BGM deck track (creates the BGM Deck input if missing)

Usage: voxid bgm add-track [OPTIONS] --file <PATH>

Options:
      --file <PATH>  Audio file to add
      --name <NAME>  Track name (default: file stem)
  -h, --help         Print help

$ voxid bgm remove-track --help
Remove a BGM deck track by id

Usage: voxid bgm remove-track <TRACK_ID>

$ voxid foley --help
Manage foley loop tracks played through the Foley Loops input

Usage: voxid foley <COMMAND>

Commands:
  add     Add an audio file as a foley loop track (creates the Foley Loops input if missing)
  remove  Remove a foley loop track by id
  play    Start or stop a foley loop track: voxid foley play <TRACK_ID> <on|off>
```

## 不変条件

- `I1`: 任意の TOML 文字列 `t` と、`VoxidConfig::from_toml_str`、`ConfigProfile::from_toml_str`、`MixerSnapshot::from_toml_str` のそれぞれについて、`t` の読み込みが成功したときは、結果の `inputs` に `source_kind` が `LoopAudio` または `OneShotAudio` の入力は無い。
- `I2`: `migrate_file_audio_inputs` は、移す前の BGM ロールとフォーリーロールの `LoopAudio` の入力の `path` を、それぞれ `bgm_deck.tracks` と `foley_loops.tracks` にちょうど 1 回ずつ移し、移す前の `OneShotAudio` の入力の `path` ごとに、移し先のキューにその `asset_path` のパッドを 1 件以上置き、この移行で足すパッドの `(queue_id, asset_path)` は移す前のパッドとも互いとも重ならない。
- `I3`: `migrate_file_audio_inputs` の結果を `c` とすると、`migrate_file_audio_inputs(c.clone()).0 == c` が成り立ち、`c.inputs.len()` は移す前の `inputs.len()` 以下であり、移す前の構成で次の参照が `inputs` にある `id` だけを指していたときは、`c` の `sends`、`groups.member_ids`、`ducking` の `trigger_source_id` と `DuckingTarget::Input`、`graph` の入力のエンドポイント、`input_order`、`recording.target` は `c.inputs` にある `id` だけを指し、`bgm_deck.active_track_id` は `None` か `bgm_deck.tracks` の `id` を指す。
- `I4`: 検証を通った構成では、`BgmDeck` の入力と `FoleyLoops` の入力はそれぞれ 1 件以下である。
- `I5`: GUI のどのアセットの追加の操作（ドロップ、`+`、`+ SE`、ピッカー）を `n` 回行っても、`inputs` の件数の増えは、その操作の前に無かった `BgmDeck`、`FoleyLoops`、`SeQueue` の入力の数以下である。
- `I6`: `process_block` は、BGM デッキの出力を有効な `BgmDeck` 入力にだけ足し、どのトラックを再生しているかでは足す先の入力を変えない。
- `I7`: `process_block` は、再生中のすべてのフォーリーループの和を有効な `FoleyLoops` 入力にだけ足し、そのあいだヒープの確保をせず、有限の値だけを出す。
- `I8`: 有効な `BgmDeck` 入力が無い構成では、GUI、CLI、IPC、Local Bridge の BGM の再生の操作は `EngineCommand` を送らず、エラーを返す。
- `I9`: `migrate_file_audio_inputs` が代表から作った `BgmDeck`、`FoleyLoops`、`SeQueue` の入力の `enabled` は、同じ入力へ移した入力のどれか 1 件が `enabled = true` であることと等しい。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| ファイルの音源の入力が 0 件の構成 | 移行は構成を変えず、`MigrationReport` の件数はすべて 0 | `I1`, `I3` |
| BGM ロールの `LoopAudio` が 1 件（`active_track_id` がそれを指す） | `bgm_deck.tracks` が 1 件、`bgm-deck` 入力が 1 件、`active_track_id` は同じ `id` のまま | `I1`, `I2`, `I3`, `I4` |
| BGM ロールが 3 件、`active_track_id` が 2 件目、3 件とも同じ出力へのセンドを持つ | `bgm-deck` のセンドは 1 件で、2 件目の入力のレベルを持つ | `I2`, `I3` |
| `active_track_id` が無い、無い入力を指す、または BGM ロールでない入力を指す | 代表は並び順で最初の BGM ロールの入力、`active_track_id` は `None` | `I3` |
| BGM ロールが 2 件、代表でない方だけが出力 `out-2` へのセンドとグループ `grp-1` の所属を持つ | `bgm-deck` が `out-2` へのセンドと `grp-1` の所属を持つ | `I3` |
| BGM ロールが 2 件で、どちらも `enabled = false` | `bgm-deck` は `enabled = false` | `I9` |
| BGM ロールが 2 件で、代表は `enabled = false`、もう一方は `enabled = true` | `bgm-deck` は `enabled = true` | `I9` |
| `OneShotAudio` が 1 件で、`se_queues` も `SeQueue` 入力も 0 件 | `SeQueueConfig` を 1 件足し、`OneShotAudio` の入力をその `SeQueue` 入力に書き換え、パッドを 1 件足す。`inputs` の件数は変わらない | `I1`, `I2`, `I3` |
| `OneShotAudio` が 1 件で、`SeQueue` 入力の無い `se_queues` が 1 件ある | そのキューの `id` で `SeQueue` 入力を作り（`OneShotAudio` の入力を書き換える）、`SeQueueConfig` は足さない | `I1`, `I2`, `I3` |
| `OneShotAudio` が 2 件で同じ `path` を持つ | パッドは 1 件だけ足す | `I2` |
| `OneShotAudio` が 1 件で、有効な `SeQueue` 入力が 2 件ある | パッドは `se_queues` の並び順で先のキューに入り、`OneShotAudio` の入力の参照は消える | `I2`, `I3` |
| フォーリーロールの `LoopAudio` が 1 件 | `foley_loops.tracks` が 1 件、`foley-loops` 入力が 1 件 | `I1`, `I2`, `I4` |
| `OneShotAudio` と同じ `queue_id` と `asset_path` のパッドがすでにある | パッドを足さない | `I2` |
| `BgmDeck` でない入力が `bgm-deck` という `id` をすでに持つ | 新しい入力の `id` は `bgm-deck-2` | `I3`, `I4` |
| `BgmDeck` 入力がすでにあり、BGM ロールの `LoopAudio` も 1 件ある | トラックは既存の `BgmDeck` 入力のデッキに入り、`BgmDeck` 入力は 1 件のまま、消した入力の参照は消える | `I2`, `I3`, `I4` |
| `profiles/*.toml` とスナップショットに `LoopAudio` と `OneShotAudio` の入力がある | どちらの読み込み結果にもその種別の入力が無い | `I1` |
| 移行した構成をもう一度移行する | 構成は変わらない | `I3` |
| `BgmDeck` 入力を 2 件持つ TOML | 検証が拒む | `I4` |
| BGM デッキに 1 曲目と 2 曲目を続けてドロップ（`BgmDeck` 入力 0 件から） | `inputs` は 1 件だけ増え、2 曲目では増えない | `I5` |
| トラック A の再生中にトラック B へフェードで切り替える | 切り替えのあいだも後も、音は `BgmDeck` 入力にだけ出る | `I6` |
| フォーリーループ 0 件、1 件、事前確保の数ちょうどを同時再生 | `FoleyLoops` 入力の音はスロットの和で、確保の回数は 0 | `I7` |
| `BgmDeck` 入力が無効、BGM トラックは 2 件 | `bgm play` はエラーを返し、`EngineCommand` を送らない | `I8` |

## 受けいれ条件

- `A1`: 作業ツリーの `config.toml`（第 4 節の構成）を読み込むと、サイドバーの入力の一覧に `voxid-rec-…`、`BGM Loop`、`SFX One-Shot`、曲名の入力が出ず、それらの代わりに `BGM Deck` の入力が 1 件出る（`System Audio` などデバイスの入力と、`SE Queue 1`、`SE Queue 2` は今のまま出る）。BGM デッキには 3 トラックが並び、`in-11` のトラックを選んだまま再生できる。
- `A2`: Assets タブのどのアセットをどの領域にドロップしても、また `+` を押しても、`inputs` にファイルの音源の入力が増えない。
- `A3`: BGM のトラックを切り替えても、ミキサーで `BGM Deck` 入力のメーターだけが振れ、ほかの入力のメーターは振れない。
- `A4`: 移行が起きた読み込みの後、`config.toml.pre-adr0223.bak` に元のテキストがあり、移行の件数の通知が一度だけ出る。

## テスト設計

- `adr0223_i1_i3_migration_removes_file_audio_inputs_and_is_idempotent`（`crates/voxid/tests/adr0223_bgm_se_deck_inputs.rs`）: 境界表の移行の行を `from_toml_str` に通し、`I1` と、2 回目の移行で変わらないことと、参照が残らないことを確かめる。proptest で、ファイルの音源の入力 0〜8 件、センドとグループとグラフの参照をでたらめに持つ構成を作り、同じ性質を確かめる。
- `adr0223_i2_migration_moves_each_asset_path_once`: BGM とフォーリーでは移す前のパスの多重集合と移した後のトラックのパスの多重集合が一致し、SE では各パスのパッドが移し先のキューにあり、足したパッドの `(queue_id, asset_path)` が重ならないことを確かめる。
- `adr0223_i3_representative_routes_follow_active_track`: `active_track_id` の入力のセンドとグループが `bgm-deck` に残ること、代表でない入力にしか無かったセンドとグループの所属が `bgm-deck` に付くこと、`inputs` の件数が増えないことを確かめる。
- `adr0223_i9_migrated_deck_input_enabled_if_any_source_enabled`: 境界表の `I9` の行を移行し、デッキの入力の `enabled` を確かめる。
- `adr0223_i4_validate_rejects_duplicate_deck_inputs`: `BgmDeck` 2 件、`FoleyLoops` 2 件、移行後に残った `LoopAudio` の構成を検証が拒むことを確かめる。
- `adr0223_i5_a2_asset_add_paths_do_not_create_file_inputs`（`crates/voxid-gui/tests/`）: GPUI のテストで、`bgm-deck-card`、`foley-loops-card`、`se-queues-card`、`asset-add-{id}` への操作を各カテゴリで行い、`inputs` の増えが `I5` の上限以下で、サイドバー、グループ、ノードエディタが `DraggedAsset` を受け付けないことを確かめる。
- `adr0223_i6_a3_bgm_mix_goes_to_bgm_deck_input_only`: `AudioGraph` に 2 トラックを載せ、フェードの切り替えの前、途中、後で `BgmDeck` 入力の `compiled_scratch` だけが 0 でないことを確かめる。
- `adr0223_i7_foley_loops_sum_without_allocation`: 割り当てを数えるアロケータ（[ADR 0015](0015-realtime-audio-io-and-file-sources.md) のテストと同じもの）で、フォーリーループ 0 件、1 件、上限の数の同時再生の `process_block` の確保が 0 回で、出力が有限であることを確かめる。
- `adr0223_i8_bgm_commands_rejected_without_bgm_deck_input`: `BgmDeck` 入力が無い構成と無効な構成で、`bgm_play`、IPC、CLI がエラーを返すことを確かめる。
- `A1`、`A3`、`A4` の手順（手で確かめる）: 作業ツリーの `config.toml` を一時ディレクトリに写して GUI を起動し、サイドバーの入力の一覧、BGM デッキのトラック、メーター、`.bak` の有無、通知を確かめる。

## 置き換える既存 ADR

採択時に、次の ADR の Status 行へ `superseded-pending` を記す（`kind: "replace"`、`by: ["docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md"]`）。
既存の ADR の本文は変えない。

| ADR | 置き換える部分 |
| --- | --- |
| [ADR 0015](0015-realtime-audio-io-and-file-sources.md) | `LoopAudio` と `OneShotAudio` を入力の種別として足したこと（`実装すること / 2.`）、入力ごとのファイルスロットと `TriggerOneShot` / `SetLoopPlaying`（`3.`、`4.` の該当部分）、`voxid devices add --kind loop_audio` と `one_shot_audio`、`devices trigger`、`stop`、`play`（`4.`、CLI の呼び出しとヘルプ）、`I4`〜`I6` と `A2` |
| [ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) | `実装すること / 2.`（ドロップによる入力の追加）、`3.` の `LoopAudio` の入力の `Play` / `Stop` と `set_file_playback_loop_enabled`、`I3`、`A3`、`A4` |
| [ADR 0058](0058-disable-bgm-se-when-no-matching-input.md) | BGM デッキの有効の条件（`実装すること / 1.`、`3.` の BGM の部分、`I1` と境界表の BGM の行、`A1`、`A3` の BGM の部分） |
| [ADR 0076](0076-input-picker-foley-se-queue-and-deck-visibility.md) | ピッカーの `Foley / One-Shot Audio`（`実装すること / 2.`）、`OneShotAudio` 入力の補助導線（`3.` の `se-oneshot-strip`、`se-oneshot-trig-{id}`、`se-oneshot-to-pad-{id}`、`4.` の `insp-add-to-se-pad`）、`I1`〜`I3` と `A1`〜`A3` の `OneShotAudio` の部分 |
| [ADR 0209](0209-asset-drag-drop-to-bgm-and-se-decks.md) | `実装すること / 2.` と `I1`、`I5` のうち、BGM デッキへのドロップで `LoopAudio` 入力を作る部分 |
| [ADR 0210](0210-incremental-file-source-load-and-nonblocking-se-pad-add.md) | `I1`〜`I3` のうち `LoopAudio` と `OneShotAudio` の入力をキャッシュの対象とする部分（トラックに読み替える）、`I5` の `start_add_oneshot_input_as_se_button` |
| [ADR 0211](0211-recorded-foley-default-loop-playback.md) | `Recorded` を入力に足すときの既定（入力に足す経路そのものが無くなる） |
| [ADR 0213](0213-separate-foley-loops-from-bgm-deck.md) | フォーリーループを `role = Foley` の `LoopAudio` 入力として表すこと（`実装すること / 1.`〜`3.`）と `insp-loop-role`、`I1`〜`I5`、`A1`、`A2` のうち `LoopAudio` の入力に依る部分 |
| [ADR 0215](0215-bgm-track-context-menu-and-keyboard-removal.md) | BGM トラックの削除を入力の削除（`StateAction::RemoveInput`）として行うこと（`実装すること / 1.`、`2.`、`I1` の `active_track_id` の部分、`I2`、`A1`、`A2`） |

[ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) は BGM のトラックを何で表すかを決めていないため、置き換えない。

## トレードオフ

移行は、BGM の複数の入力の経路を一つにまとめるため、代表でない入力のゲインや、代表と重なったセンドのレベルを失う。
今の作りでも BGM の音は再生中のトラックの入力だけを通るため、代表を `active_track_id` の入力にすれば、今聞こえている経路は `BgmDeck` の入力に残る。
一方で、代表でない入力にしか無かったセンド、グループの所属、グラフのノードは `BgmDeck` の入力に付くため、今は鳴っていない出力から BGM が聞こえることがある。
失う設定は `MigrationReport` と通知で示し、元のテキストは `.bak` に残す。

フォーリーループに専用の入力を一つ置く案のほかに、フォーリーループを SE キューの入力から流す案もあった。
しかし、SE キューは一度に一つずつ鳴らす FIFO であり（[ADR 0041](0041-bgm-deck-se-queues-and-stream-deck-control.md) `A2`）、複数のループを同時に鳴らすフォーリーループとは振る舞いが違う。
そのため、フォーリーループは `FoleyLoops` 入力から流す。

`OneShotAudio` の入力を、サイドバーから鳴らせる単発の音として残す案もあった。
しかし、これを残すとアセットごとに入力が増える経路が残り、指示者の指摘を満たさない。
単発の音は SE パッドから鳴らせるため、`OneShotAudio` は移行で SE パッドに変える。

## 参考文献

なし
