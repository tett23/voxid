# voxid コードベースのモジュール責務監査 (2026-12-21)

## 概要

対象は `/Users/tett23/repositories/src/github.com/tett23/voxid` の `main`、コミット `49ce28c` である。以下の位置はすべてこのルートからの相対パスで書く。5 クレートの `src/` (合計 137,815 行) を `rg`、`wc`、`awk`、`cargo tree` で読み、コードは変えていない。ビルドとテストは動かしていない。

問い (1) への答えは、クレート境界はおおむね責務に合うが、クレートの中のファイルと型は責務で分かれていない、である。`VoxidApp` は 217 フィールドを 20 個の `impl` ブロックで 15 以上のファイルに広げており、`GuiEngineBridge` も同じ形である。コアの `config.rs`、`io.rs`、`engine/runtime.rs` は複数の領域を 1 ファイルに持つ。ファイル名と中身も合っていない (`app/driver_assets.rs` に波形 tick、OS ミュート、SE 追加がある)。

問い (2) への答えは、漏れが 4 種類ある、である。第一に、エンジンをホストする処理 (デーモン本体) を受け持つモジュールがコアになく、CLI と GUI が別々に実装している。第二に、IPC と保存のポンプが波形の tick に載っている。第三に、エンジンと IO が `ui_state` に依存する層の逆転がある。第四に、エラーの集約、設定の移行、OS 出力ミュートは受け持つモジュールが決まっていない。

[root ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) が決めた分割 (`features/`、`I5` の一方向依存、`lifecycle.rs` への `poll_*` 集約、`FormDrafts` などへの状態分割、`#[cfg]` の `platform/` への閉じ込め) は、`ui/` と `bridge/` の分割を除いて今のコードに表れていない。

指摘は 21 件 (高 4、中 12、低 5) である。前回の監査 (2026-12-19) はバグ、ADR 適合、セキュリティを扱っており、モジュール構造の指摘は重ならない。F07 だけが前回の指摘の構造上の原因にあたるので「既知に関連」と書いた。

本記録は指示者の指定により `docs/research/` に置く。監査は `tier1` が行い、指摘は要約せずにそのまま載せる。

## 対象の関係

実線は `Cargo.toml` と `use` で観測した依存、点線は [ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) が禁じているが観測した依存、破線の箱は推測である。

```mermaid
flowchart TD
  subgraph CLI["voxid-cli (7.6k)"]
    CliMain["main.rs: 引数、bgm/se/devices 実装"]
    EngineCmd["engine_cmd.rs: デーモン本体 run_daemon、IPC ディスパッチ"]
  end
  subgraph GUI["voxid-gui (63k)"]
    App["app/: VoxidApp (217 フィールド)、views/"]
    Feat["node_editor/ foley_editor.rs chain_ui.rs"]
    Ui["ui/: トークン、部品、カタログ"]
    Bridge["bridge/: GuiEngineBridge、埋め込みエンジン、IPC ディスパッチ"]
  end
  subgraph Core["voxid (62k)"]
    Config["config.rs graph.rs edit.rs group_sync.rs"]
    UiState["ui_state/: UI の型とテレメトリの型"]
    Engine["engine/: DSP、runtime、IPC、OBS、local_bridge"]
    Io["io.rs io_macos.rs capture.rs backend/"]
    Os["driver/ install.rs daemon.rs diagnostics.rs"]
  end
  Hal["voxid-hal-driver (3.6k)"]
  Pw["voxid-pipewire (1.6k)"]

  CliMain --> EngineCmd
  EngineCmd --> Engine
  EngineCmd --> Io
  App --> Bridge
  App --> Feat
  App --> Ui
  Feat -.->|"impl crate::app::VoxidApp (I5 違反)"| App
  App -.->|"osascript、voxid::fs、デコーダを直接"| Os
  Bridge --> Engine
  Bridge --> Io
  Engine -.->|"層の逆転"| UiState
  Io -.-> UiState
  Config -.-> UiState
  Hal -->|"backend と driver だけ使う"| Core
  Pw --> Core
  EngineCmd --> Pw
  Bridge --> Pw
  Gap["受け持ちなし: エンジンホスト、エラー集約、設定移行 (構造からの推測を含む)"]
  EngineCmd -.-> Gap
  Bridge -.-> Gap
```

## 指摘の一覧

| ID | 重大度 | 位置・対象 | 確認結果 | 根拠 |
| --- | --- | --- | --- | --- |
| F01 | 高 | `crates/voxid-cli/src/engine_cmd.rs:246,913`、`crates/voxid-gui/src/bridge/ipc.rs:540`、`bridge/startup.rs:649` | エンジンホスト (デーモン本体) の責務がコアになく、CLI と GUI が二重に実装している | `IpcRequest` の腕が両方に約 40 種、ヘルパの重複 |
| F02 | 高 | `crates/voxid-gui/src/app/driver_assets.rs:1032-1041`、`app/mod.rs:2280-2287` | IPC サーバー、OBS、IO 停止回復、遅延保存のポンプが `tick_waveform` に載っている | `poll_ipc()` の呼び出しは 1 箇所だけ |
| F03 | 高 | `crates/voxid/src/ui_state/mod.rs:36-453`、`engine/graph.rs:23`、`io.rs:19`、`config.rs:8` | エンジン、IO、メータリング、IPC、設定が `ui_state` に依存する | コア内 `use crate::ui_state` 9 ファイル |
| F04 | 高 | `crates/voxid-gui/src/app/mod.rs:313-564`、`node_editor/render.rs:5`、`foley_editor.rs:617`、`chain_ui.rs:102` | `VoxidApp` が God object で、[ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) `I5` に反して feature が `crate::app` を import する | 217 フィールド、`impl` 20 箇所、`crate::app` 37 件 |
| F05 | 中 | `app/driver_assets.rs`、`app/channels.rs`、`app/views/waveform.rs:1760-1863` | ファイル名と中身が合っていない | 関数一覧 |
| F06 | 中 | `crates/voxid-gui/src/bridge/mod.rs:141-242` | `GuiEngineBridge` が 8 領域を 1 構造体に持ち、`#[cfg]` が `platform/` の外に散る | `bridge/mod.rs` 90 件、`app/mod.rs` 72 件 |
| F07 | 中 | `app/actions.rs:46-175`、`app/channels.rs`、`app/driver_assets.rs` | 設定変更が Reducer と `bridge` 直接呼び出しの二経路ある (既知に関連) | 直接ミューテータ 35 種 38 箇所 |
| F08 | 中 | `app/mod.rs:432,458,459,533,534`、`app/driver_assets.rs:450,468`、`app/overlay_state.rs:352,395` | オーバーレイ状態を `OverlayState` と旧フィールドの両方に持つ | [ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md):36 が廃止とした書き込みが残る |
| F09 | 中 | `crates/voxid/Cargo.toml:3`、`crates/voxid-hal-driver/Cargo.toml:13` | コアクレートが雑多で、HAL ドライバがコア全体と既定 feature に依存する | `cargo tree` |
| F10 | 中 | `crates/voxid/src/config.rs:21-72,400-560,822-1240` | `config.rs` が全領域のスキーマ、検証、OBS の URL 解析、GUI レイアウトを持つ | 4103 行 |
| F11 | 中 | `crates/voxid/src/config.rs:1600-1613`、`engine/runtime.rs:1512-1800`、`app/driver_assets.rs:1353-1404,2111-2381` | BGM と SE を受け持つモジュールがなく、入力の種別として `InputDevice` に載る | `InputSourceKind` の 3 バリアント |
| F12 | 中 | `crates/voxid/src/io.rs:22-3190` | `io.rs` が 7 種の責務を持ち、OS 分岐が `#[cfg]` で散る | `target_os` 102 件 |
| F13 | 中 | `app/driver_assets.rs:1590-1795` | OS 出力ミュートの手順とロールバックを GUI の `VoxidApp` が持ち、デーモン側に無い | CLI での出現 0 件 |
| F14 | 中 | `app/mod.rs:343` ほか | エラーを集約するモジュールがない | `self.last_error =` 209 箇所 |
| F15 | 中 | `app/driver_assets.rs:143-196`、`chain_ui.rs`、`main.rs:252-318` | `app` 層と `main.rs` が `bridge` と `platform` を通さず OS とコアを呼ぶ | `Command::new` 4 箇所、`thread::spawn` 7 箇所 |
| F16 | 中 | `app/lifecycle.rs`、`state_actions.rs`、`quit_guard.rs`、`icons.rs` | [ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) のモジュール計画と今の配置の差 | `features/` なし、`FormDrafts` など 0 件 |
| F17 | 低 | `crates/voxid/src/config.rs:17,2613,3437`、`graph.rs:433,440` | 設定の移行を受け持つモジュールがない | `SCHEMA_VERSION = 1` 固定 |
| F18 | 低 | `crates/voxid/src/engine/mod.rs:144-660`、`engine/compiled_graph.rs:276-931` | `engine/` に DSP 以外の責務が入り、`compiled_graph.rs` に DSP 処理器が同居する | 項目一覧 |
| F19 | 低 | `edit.rs`、`engine/reconciler.rs`、`engine/runtime.rs:2078-2515`、`engine/ipc_wire.rs`、`state_actions.rs` | ライブ変更 1 種の追加に 5 箇所の対応が要る ([ADR 0166](../adr/0166-binary-ipc-and-live-diff-commit.md) が受容済み) | [ADR 0166](../adr/0166-binary-ipc-and-live-diff-commit.md):292 |
| F20 | 低 | `crates/voxid-cli/src/main.rs:514-1140,1246` | `main.rs` にコマンド実装が残る | `run_devices` 約 250 行 |
| F21 | 低 | `crates/voxid-gui/tests/adr0034_waveform_quad.rs:56` ほか | テストがファイル配置と関数の宣言文字列に結合している | 145 本中 30 本がソースを読む |

## 詳細と再現

### F01 エンジンホストの二重実装

常駐デーモンの本体は CLI クレートの `run_daemon` (`engine_cmd.rs:246-685`) にあり、コアの `daemon.rs` は plist や systemd unit の生成だけを持つ。GUI は `EmbeddedInGui` 用に同じ配線を `bridge/startup.rs` と `bridge/ipc.rs` に持つ。両者は `IpcRequest` を別々の `match` で処理する。

```
rg -c 'IpcServer::(bind|start|new)\w*|RuntimeLock::\w+' → bridge/startup.rs:1、engine_cmd.rs:1 (各パターン)
rg -c 'fn handle_ipc_request|IpcRequest::' → bridge/ipc.rs:61、engine_cmd.rs:55
rg -n 'voxid_pipewire::' → cli/main.rs:1016、engine_cmd.rs:354、bridge/audio_io.rs:942、bridge/startup.rs:649
```

行頭の腕を並べると、CLI だけに `GetConfig` と `SnapshotApply`、GUI だけに `ReloadConfig` が独立の腕として現れ、ほかの 37 種は両方にある。どちらも網羅的だが意味が違う。GUI は `PollTelemetry` に空のバッチを返し (`bridge/ipc.rs:554-558`)、BGM と SE の要求は runtime が無いと `not_running` を返す (`bridge/ipc.rs:934-943`)。CLI は同じ腕を `unreachable!` にする (`engine_cmd.rs:1400-1407`)。

ヘルパも重複する。`push_recent_io_warning` と `MAX_RECENT_IO_WARNINGS = 32` は `engine_cmd.rs:779,782` と `voxid-gui/src/degraded.rs:21,170` にあり、OBS イベント処理は `engine_cmd.rs:1419` と `bridge/obs.rs:93`、CoreAudio の再起動世代は `engine_cmd.rs:702` と `bridge/audio_io.rs:46` にある。`merge_io_driver_stats`、`build_io_diagnostics_snapshot`、`DaemonLogger` は CLI にしかない。

影響として、IPC の要求を足すと 2 つの `match` と 4 つのバックエンド配線を直すことになり、片方だけ直すと `AttachedClient` と `EmbeddedInGui` で振る舞いが割れる。[ADR 0162](../adr/0162-resident-daemon-lifecycle-and-headless-persistence.md):16 はデーモンを音声処理の主所有者とするが、その本体を置くコアのモジュールは決まっていない。

### F02 ポンプが波形 tick に載っている

`poll_ipc()` の呼び出し元は `tick_waveform` の中の 1 箇所だけである。

```
rg -n 'flush_debounced_save\(|poll_ipc\(\)|tick_waveform\(\)' crates/voxid-gui/src -g '!*tests*'
 app/mod.rs:2288: let mut dirty = self.tick_waveform();
 app/driver_assets.rs:1038: bridge.poll_ipc();
 app/driver_assets.rs:1039: if let Err(err) = bridge.flush_debounced_save() {
```

`poll_ipc` (`bridge/ipc.rs:506-518`) は、モニタ切替、IO 停止回復、埋め込み IPC サーバー、local bridge、OBS イベントを回す。`tick_ui` はウィンドウ非表示のとき `tick_waveform` を呼ばずに戻る (`app/mod.rs:2281-2287`)。この分岐は `poll_bridge_reinit`、`poll_daemon_restart`、`poll_config_watch`、`FlushDebouncedSave` だけを呼び、`poll_ipc` を呼ばない。ウィンドウを隠す操作 `TrayAction::ToggleWindowVisibility` (`app/tray_controller.rs:359-364`) はランタイムのモードを見ていない。

したがって、`EmbeddedInGui` でトレイからウィンドウを隠すと、埋め込み IPC サーバー、OBS 連携、IO 停止回復が止まる経路がコード上にある。実機で止まることは未確認である (動かしていない)。

波形ビューの CPU を下げる変更 (tick の間引き、非表示時の停止) は、このポンプの周期も同時に変える。波形の tick と、IPC、保存、回復のポンプを分けることが前提になる。

### F03 `ui_state` への層の逆転

```
rg -n 'ui_state' crates/voxid/src -g '!ui_state/**'
 engine/ipc_wire.rs:16、engine/telemetry_shm.rs:12、engine/mod.rs:44、engine/graph.rs:23、
 engine/runtime.rs:32、config.rs:8、metering/mod.rs:8、io.rs:19、io_macos.rs:18
```

`ui_state/mod.rs` は、エンジンのテレメトリと識別子 (`ChannelId` 36 行、`AudioEngineStatus` 354 行、`WaveformBucket` 383 行、`DeviceLatencyMetrics` 320 行、`IoClockMode` 308 行、`WaveformRing`) と、GUI だけの型 (`SidebarTab` 158 行、`CenterPaneMode` 114 行、各 `*EmptyState`、`VoxidShellState` 453 行) を 1 モジュールに持つ。ゲインの範囲 `MIN_GAIN_DB` と `clamp_gain_db` (23、476 行) もここにあり、コアの設定の値域を UI のモジュールが決めている。`config.rs:8` は `CenterPaneMode`、`SidebarTab`、`Timebase`、`WaveformScope` を import し、デーモンが読む設定の型が GUI の表示モードに依存する。

### F04 `VoxidApp` と [ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) `I5`

```
awk で数えた VoxidApp: app/mod.rs:313-564、フィールド 217
rg -n '^\s*impl(<[^>]*>)? (\w+ for )?VoxidApp' → 20 箇所 (app/ 配下 15 ファイル)
rg -c 'crate::app\b' → chain_ui.rs:14、node_editor/render.rs:7、node_editor/inspector.rs:6、foley_editor.rs:6、node_editor/interaction.rs:4
ls crates/voxid-gui/src/features → No such file or directory
```

メソッドの数は `driver_assets.rs` 104、`channels.rs` 98、`foley_editor.rs` 46、`mod.rs` 36、`settings.rs` 34、`bgm_se.rs` 33 である (4 文字インデントの `fn` を数えた概数)。

[ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) `I5` (`docs/adr/0178-gui-architecture-and-ui-component-catalog.md` の不変条件) は、`features/node_editor/`、`features/foley_editor/`、`features/chain_ui/` が `crate::app` を import しないことを求める。同 ADR の 2 節は、feature 側の `impl VoxidApp` を自由関数か専用ステートへ切り出すことを求める。今は `impl crate::app::VoxidApp` が `node_editor/interaction.rs:5`、`node_editor/render.rs:5`、`node_editor/inspector.rs:5`、`foley_editor.rs:617`、`chain_ui.rs:102` にあり、`features/` も無い。`ui/` と `tray.rs` は 0 件で、ここは ADR どおりである。

### F05 名前と中身の不一致

`rg -n 'fn (\w+)' -o -r '$4'` で関数を並べた。`app/driver_assets.rs` (2562 行) は、ファイル選択ダイアログ (99-196)、ドライバの導入と削除 (246-634)、オンボーディング (484-567)、声のキャリブレーション (634-752)、権限 (752-800)、`tick_waveform` (1032)、スナップショットとプロファイルの切替 (1096-1143)、IO ピッカー (1143-1260)、仮想 IO ペア (1404)、OS ミュート (1590-1795)、ワンショットとループ (1796-1900)、アセットのスキャンと取り込み (1901-2052)、SE の追加 (2155-2381) を持つ。`app/channels.rs` (1892 行) は、チャンネルのほかに EQ の帯域と周波数入力 (830-931)、声のプロファイル (931-1037)、グラフノードの有効化とパラメータ (1166-1264)、ダッキング (1423-1552)、バッファ切替 (1587-1797)、録音 (1797-1892) を持つ。`app/views/waveform.rs` は末尾に `config_snapshot`、`flush_pending_save`、`has_pending_save` (1760-1788) と旧 EQ の操作 (1796-1863) を持つ。

### F06 `GuiEngineBridge`

構造体は `bridge/mod.rs:141-242` で、デーモンの再起動、設定の保存と監視、IPC サーバーとクライアント、local bridge、OBS、runtime と IO ドライバ、SHM、テレメトリ、カタログ、権限、ドライバ導入、プロファイル、警告を持つ。`#[cfg]` の数は `bridge/mod.rs` 90、`audio_io.rs` 85、`startup.rs` 80、`profiles.rs` 36、`ipc.rs` 35 で、`bridge/platform/` の中は合計 8 である。UI 側は `app/mod.rs` 72、`app/driver_assets.rs` 48、`app/views/settings.rs` 12 である。[ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) の 5 節は、分岐を `bridge/platform/` と `main.rs` に閉じ、UI 層と Reducer 層に置かないとしている。`BridgeCore` は `bridge/platform/mod.rs:25` にあるが、`GuiEngineBridge` は共通フィールドを自分でも持ち、`take_core` と `restore_core` (`bridge/mod.rs:599,617`) で詰め替えている。`bridge` は `crate::tray::DaemonLifecycleState` を持ち (`bridge/mod.rs:143`)、`bridge` から `tray` への依存がある。

### F07 設定変更の二経路 (既知に関連)

```
rg -o 'bridge\.(set|add|remove|rename|create|delete|assign|reorder|apply|move)_\w+\(' -g '!bridge/**' -g '!*tests*'
 → 35 種、app/driver_assets.rs:16、app/channels.rs:12、ほか 7 ファイルで計 38 箇所
StateAction のバリアント: 44 (state_actions.rs)
```

ゲインなどは `commit_config_with_action` で Reducer を通る (`app/channels.rs:1351-1370`)。入力の追加、SE、アセット、OS ミュートのタップなどは `bridge` のミューテータを直接呼び、あとで `sync_desired_from_bridge` (`app/actions.rs:46`) で `desired_config` を写す。`bridge` 側のミューテータも `edit::` を呼ぶ (`bridge/` で 39 箇所) ので、同じ編集関数への入口が Reducer と `bridge` の 2 つある。[ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) の 1 節と `I4` は単一の入口を求めている。前回の監査の「`GuiEngineBridge` の `self.config` と runtime の config の不整合」「`AttachedClient` で `set_graph_node_enabled` が IPC 送信されない」は、この二経路から起きる種類の不具合である。

### F08 オーバーレイ状態の二重保持

`VoxidApp` は `ui: WorkspaceUiState` (`app/mod.rs:535`) のほかに、`show_settings_panel` (432)、`config_profile_menu_open` と `config_profile_manage_open` (458、459)、`chain_export` と `chain_import` (466、467)、`restart_confirmation` と `quit_confirmation` (533、534) を持ち、`app/overlay_state.rs:388-395` が `OverlayState` から写している。[ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md):36 は `VoxidShellState::consent_prompt` への直接の書き込みと参照を廃止するとしたが、`app/driver_assets.rs:450,468` が `OverlayState::Consent` を開く前に直接書き、`app/channels.rs:206,220,234` と `app/mod.rs:1015` が読んでいる。

### F09 コアクレートと HAL ドライバ

`crates/voxid/Cargo.toml:3` の説明は「configuration model, TOML serialization, and validation」だが、25 個の `pub mod` (`lib.rs:12-38`) はエンジン、IO、インストーラ、OS サービス、プロファイラ、Web 試用を含む。

```
cargo tree --offline -p voxid-hal-driver -e normal --depth 2
 voxid-hal-driver → voxid → flacenc, libc, nnnoiseless, serde, symphonia, toml
rg -o 'voxid::[a-z_]+' crates/voxid-hal-driver/src → backend 13、driver 2
```

HAL ドライバ (`coreaudiod` に読み込まれる cdylib) が使うのは `backend` と `driver` だけだが、依存はコア全体と既定 feature `neural-ns` である。`voxid-pipewire` も `backend`、`driver::inspect`、`rt_workgroup` だけを使う。SHM の取り決めとリングは、ドライバとエンジンが共有する契約であり、独立のクレートになっていない。リンク後のバイナリに使わないコードが残るかは未確認である。

### F10 `config.rs`

`config.rs` は、ルートの `VoxidConfig` (21-72、26 フィールド)、ログ、BGM と SE、local bridge、OBS (`parse_obs_ws_url` 409、`validate_obs_websocket_config` 487)、ダッキング、EQ、ウィンドウと UI レイアウト (822-1240)、録音対象の解決 (1239-1392)、ハウリング、アセット、入出力、声の変換とバイノーラルのプリセット (1859-2830)、検証エラー (2868-3242)、正規化と各 `check_*` (3640-4000) を持つ。検証は `config.rs` の `validate` 6 個に加えて `graph.rs:627`、`group_sync.rs:729`、`chain.rs:650`、`mixer/snapshot.rs:9` にある。GUI のレイアウト (`UiLayoutConfig`、`WindowBoundsConfig`) がデーモンと共有する `config.toml` のルートにあり、ウィンドウを動かすとデーモンが監視するファイルが変わる。それでデーモンの再読込が起きるかは未確認である。

### F11 BGM と SE

`InputSourceKind` (`config.rs:1600-1613`) は `LoopAudio`、`OneShotAudio`、`SeQueue` を入力の種別として持ち、BGM と SE は `InputDevice` として `inputs` に入る。デッキとキューの設定は別に `bgm_deck`、`se_queues`、`se_buttons` (`config.rs:41-45` 相当のフィールド) にある。コアに BGM と SE のモジュールはなく、処理は `engine/runtime.rs:1512-1800` (`bgm_play`、`se_enqueue`、`handle_bgm_se_ipc_request`)、`engine/graph.rs:712-724`、`file_source.rs`、`edit.rs:284-417` に分かれる。GUI は `app/views/bgm_se.rs` のほかに `app/driver_assets.rs:1353-1404,2111-2381` と `bridge/assets.rs` に持つ。指示者の言う仕様の不具合 (BGM と SE は入力に入れず、対応する入力から流す) は、この「入力の種別として載せる」モデルから来ていると読めるが、これは推測である。直すと `InputSourceKind` を見ている全ファイル (`rg -c 'bgm_deck|se_queue|SeQueue|BgmDeck'` で 24 ファイル) に及ぶ。

### F12 `io.rs`

`io.rs` は、OS 出力ミュートの trait (22-106)、ASRC とキャプチャの設定 (107-235)、クロック計画 (254-452)、仮想 SHM とリングの IO (453-809)、`DirectCallbackProcessor` (810-1302)、`MemoryIoDriver` (1309-1499)、`PlatformAudioIoDriver` (1591-3084、`impl` が 1634-2990)、`IoStallMonitor` (3090) を持つ。`rg -o 'target_os = "\w+"'` は macOS 53、Windows 29、Linux 23 である。OS ごとの実装は macOS が `io_macos.rs`、Windows が `backend/windows.rs`、Linux が別クレートと置き場所が揃っておらず、`AudioIoDriver` trait (1303) の裏ではなく `PlatformAudioIoDriver` の中の `#[cfg]` で切り替えている。

### F13 OS 出力ミュート

`toggle_os_output_mute`、`try_enable_os_mute_tap_fallback`、`restore_os_mute_tap_fallback` (`app/driver_assets.rs:1631-1766`) は、`SystemAudio` 入力の列挙、タップへの切替、失敗時の逆順ロールバックを `VoxidApp` の中で行う。`rg -c 'os_mute|OsOutputMute' crates/voxid-cli/src` は 0 件で、`default_os_output_mute_backend` の利用は `app/mod.rs` だけである。デーモンだけで動くとき (ヘッドレス、GUI 終了後) にこの責務を持つものがない。意図した設計かは ADR を追っておらず未確認である。

### F14 エラーの集約

```
rg -n 'self\.last_error\s*=' crates/voxid-gui/src -g '!*tests*' | wc -l → 209 (12 ファイル)
```

`VoxidApp` は `last_error` (`app/mod.rs:343`) のほかに `preflight_status_message`、`asset_settings_error`、`recording_settings_error`、`recording_status_notice`、`obs_settings_error`、`config_profile_error` を別々に持つ。`last_error` は `Option<String>` の 1 枠で、後から書いたものが残る。コアは `pub enum *Error` を 19 個持ち、`EngineError` は `InvalidConfig(String)` と `Ipc(String)` で文字列にして運ぶ (`engine/mod.rs:144-157`)。`EngineError` はエンジンの外の `io_macos.rs` (53 件)、`file_source.rs` (39)、`io.rs` (32)、`recording.rs` (18)、`group_sync.rs` (2) でも汎用のエラーとして使われている。

### F15 `app` 層と `main.rs` からの直接呼び出し

`app/driver_assets.rs:143,157,182,196` は `osascript` と `zenity` を起動し、`thread::spawn` は `app/driver_assets.rs:666,1929,2001,2238`、`app/views/settings.rs:372,446`、`app/mod.rs:2129` にある。`app` と feature は `voxid::fs::import_external_assets`、`voxid::fs::save_portable_chain` (`chain_ui.rs`)、`voxid::file_source::SymphoniaAudioDecoder`、`voxid::install::save_onboarding_marker`、`voxid::io::select_clock_plan_with_resolver` (`app/views/degraded_modal.rs`) を `bridge` を通さずに呼ぶ。`main.rs:252-318` は Cocoa と CoreGraphics の FFI を持つ。[ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) の 2 節は `main.rs` を「CLI 引数解析と起動配線のみ」、依存を `app → bridge → platform` としている。

### F16 [ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) のモジュール計画との差

| [ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) の計画 (2 節) | 今のコード |
| --- | --- |
| `app/lifecycle.rs` に `attach_window`、`tick_ui`、`poll_*` を集約 | 55 行で `attach_window` だけ。`tick_ui` は `app/mod.rs:2280`、`poll_*` は `mod.rs`、`channels.rs`、`driver_assets.rs` に分散 |
| `app/actions.rs` に `state_actions.rs` を統合 | `state_actions.rs` (708 行) が残り、`app/actions.rs:10` が `pub type AppAction = StateAction` |
| `app/state.rs` に `FormDrafts`、`InteractionState`、`AsyncOpsState`、`LayoutBoundsCache` | `rg -c` で全クレート 0 件 |
| `app/quit_controller.rs` に `QuitGuardReason` など | 型は `quit_guard.rs` (275 行) に残る |
| `ui/icons.rs` へ移動 | `icons.rs` (123 行) が残り、`ui/icons.rs` (22 行) は再エクスポート |
| `features/` 3 モジュール | 無い (F04) |

ADR の計画に無いファイルは `app/channels.rs`、`app/driver_assets.rs`、`app/overlay_state.rs`、`bridge/startup.rs`、`bridge/graph.rs`、`bridge/mixer.rs`、`degraded.rs`、`ui/ia.rs` である。[ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) は `accepted` であり、7 節の段階移行が途中で止まっていると読める (推測)。

### F17 設定の移行

`SCHEMA_VERSION` は 1 で固定され (`config.rs:17`)、`check_schema_version` (`config.rs:3962`) は一致だけを見る。形式の変化は、`migrate_legacy_node_groups` (`graph.rs:440`) を 3 つの解析入口 (`config.rs:2613,3437`、`graph.rs:433`) から呼ぶことと、serde の互換デシリアライザ (`deserialize_solo_compat` `config.rs:1576`、`deserialize_*_or_default` 939-1031) で吸収している。移行を順に並べて持つモジュールはなく、新しい入口を足すと移行の呼び忘れが起きる。

### F18 `engine/` の中身

`engine/mod.rs` は `IpcRequest` (417)、`IpcResponse`、`EngineCommand`、`RuntimeMode`、故障の分類 (`classify_fault_reason`、`IoDiagnosticsSnapshot`) を持つ。`engine/` には OBS の WebSocket クライアント (`obs_ws.rs`)、HTTP と WebSocket のサーバー (`local_bridge.rs`)、ソケット IPC (`ipc.rs`、`ipc_wire.rs`)、ロックファイル (`lock.rs`)、音声ファイルの編集 (`audio_edit.rs`) が DSP と並ぶ。`compiled_graph.rs` は、グラフのコンパイル (1198-2727) のほかに biquad と EQ (276-704)、ノイズ抑制 (705-809)、ダッキング (906-1140) を持ち、`reverb.rs` や `binaural.rs` のようには分かれていない。

### F19 ライブ変更の経路

パラメータを 1 つ足すと、`edit.rs` の編集関数、`StateAction`、`engine/reconciler.rs` の差分、`engine/runtime.rs:2078-2515` の `apply_live_commit_to_config`、`engine/ipc_wire.rs` の符号化と復号を直すことになる。[ADR 0166](../adr/0166-binary-ipc-and-live-diff-commit.md):292 がこの保守の負担を認め、往復テストで漏れを見つけるとしているので、受容済みの設計である。

### F20 CLI の `main.rs`

`main.rs` は 11 個の `*_cmd` モジュールを持つが、`run_bgm` (514)、`run_se` (620)、`run_devices` (706-953)、`discover_devices` (954-1140)、`run_record` (1246) を自分で実装している。

### F21 テストと配置の結合

`crates/voxid-gui/tests/` の 145 本のうち 30 本が `include_str!` か `read_to_string` でソースを読み、`extract_fn_body(app_rs, "pub(in crate::app) fn render_eq_panel(")` の形の呼び出しが 16 箇所ある。関数を別のモジュールへ移すか可視性を変えると、振る舞いが同じでもテストが落ちる。F04、F05、F16 を直す作業の妨げになる。[ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md) の 6 節はこの共存の方針を決めている。

## 限界

- ビルド、テスト、実機の動作は確かめていない。F02 の停止、F09 のバイナリの大きさ、F10 の再読込は静的に読んだ結果である。
- 行数とメソッド数は `rg` と `awk` の正規表現で数えた概数である。`#[cfg(test)]` の中の `mod tests` を除いていないファイルがある (`engine_cmd.rs` の関数一覧に 4 件のテストが混じる)。
- `crates/voxid/src/engine/` の DSP 各ファイル、`voxid-hal-driver/src/macos.rs` (1 つの `VoxidHalDriverInstance` と FFI 型、関数 55 個)、`voxid-pipewire` の内部は、項目の一覧までしか読んでいない。
- ADR は 0178 の 1、2、5 節と不変条件、0162 と 0166 の該当行、0181 と 0185 の該当行だけを読んだ。0179 以降の 18 本が 0178 の分割を変えたかは `rg -ln '0178'` で参照を見ただけで、各本文は読んでいない。
- `docs/specifications.md` と `README.md` にはモジュール構成の記述が見つからず (`rg -n 'features/|app/views|モジュール分割'` で 0 件)、仕様との差は調べていない。
- F11 の仕様の不具合との関係、F13 と F16 の設計意図は推測である。

## 参考文献

- [P1] 対象ソース。`/Users/tett23/repositories/src/github.com/tett23/voxid`、コミット `49ce28c`、`crates/*/src/`、`crates/*/Cargo.toml`。
- [P2] [root ADR 0178](../adr/0178-gui-architecture-and-ui-component-catalog.md)。[docs/adr/0178-gui-architecture-and-ui-component-catalog.md](../adr/0178-gui-architecture-and-ui-component-catalog.md)、1 節 (32-60 行)、2 節 (61-118 行)、5 節 (152-160 行)、不変条件 (348-368 行)。
- [P3] [root ADR 0162](../adr/0162-resident-daemon-lifecycle-and-headless-persistence.md)。[docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md](../adr/0162-resident-daemon-lifecycle-and-headless-persistence.md)、7-16 行、29-31 行、78 行。
- [P4] [root ADR 0166](../adr/0166-binary-ipc-and-live-diff-commit.md)。[docs/adr/0166-binary-ipc-and-live-diff-commit.md](../adr/0166-binary-ipc-and-live-diff-commit.md)、10 行、51 行、292 行。
- [P5] [root ADR 0181](../adr/0181-gui-view-switch-cpu-optimization.md) と 0185。[docs/adr/0181-gui-view-switch-cpu-optimization.md](../adr/0181-gui-view-switch-cpu-optimization.md) 63、78 行、[docs/adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md](../adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md) 15-16、40-42 行。
- [P6] 前回の監査。[docs/research/2026-12-19-codebase-audit-and-graph-node-index-bug.md](2026-12-19-codebase-audit-and-graph-node-index-bug.md)、第 2 部の見出し (66-181 行)。
- [P7] 監査テンプレート。`~/.claude/skills/research/references/templates.md` の「監査」。
