# ADR 0225: コアと GUI のモジュールの責務と依存の向き（モジュール責務監査の第一段）

Status: superseded {"changes":[{"part":"実装すること / 3.","by":["docs/adr/0229-allow-features-to-depend-on-bridge-facade.md"],"kind":"replace"},{"part":"実装すること / 4.","by":["docs/adr/0228-engine-io-pump-on-its-own-timer.md"],"kind":"replace"},{"part":"指示者が決める点 / 2","by":["docs/adr/0228-engine-io-pump-on-its-own-timer.md"],"kind":"replace"},{"part":"指示者が決める点 / 3","by":["docs/adr/0229-allow-features-to-depend-on-bridge-facade.md"],"kind":"replace"},{"part":"モジュールの責務の表","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 で voxid::player を足す。voxid::host からは使わない。"}],"depends":["docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0178-gui-architecture-and-ui-component-catalog.md"]}

## 文脈

2026-12-21 のモジュール責務監査（`docs/research/2026-12-21-module-responsibility-audit.md`、ブランチ `docs/module-responsibility-audit`、コミット `5b07fb0`、対象は `main` の `49ce28c`）は、クレートの中のファイルと型が責務で分かれていないことを 21 件の指摘（`F01`〜`F21`）にまとめた。
以下、この記録を「監査」と呼ぶ。
監査の指摘は、本 ADR の中では監査の番号（`F01` など）で呼ぶ。

監査が重大度を高とした 4 件のうち、3 件はモジュールの置き場所と依存の向きにかかわる。
`F01` は、常駐デーモンの本体（エンジンをホストする処理）がコアになく、CLI の `engine_cmd.rs` と GUI の `bridge/` が別々に実装していることを指す。
`F03` は、コアのエンジン、IO、メータリング、IPC、設定が GUI の状態モデル `ui_state` に依存していることを指す。
`F04` は、`features` にあたるモジュール（ノードエディタ、フォーリーエディタ、チェーンの UI）が [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) `I5` に反して `crate::app` を参照し、`features/` ディレクトリも無いことを指す。
もう 1 件の高の指摘 `F02` は、IPC、OBS、IO の停止回復、遅延保存のポンプが波形の tick（`tick_waveform`）に載っていることを指す。

指示者の方針は、先にリファクタリングを繰り返してコードを正常な状態にし、その最終状態を ADR に記録する、である。
そのため本 ADR は、ブランチ `refactor/module-responsibilities` の 5 コミット（`c40e675`、`16d73c6`、`713110a`、`abc7a9a`、`658c493`）が作った状態を決定として記録する。
したがって「実装すること」の節は、すでに実装した内容を書く。
採択するときは、`proposed` のコミットの次のコミットでステータスを `accepted` に変える。

## 調査した事項

本節の事実は、`658c493` の作業ツリーで `rg`、`wc`、`git diff main..HEAD` を動かして確かめた。

第一に、コアから `ui_state` への参照はコメントを除いて `lib.rs` の宣言だけである。
`rg -n --type rust 'ui_state' crates/voxid/src -g '!ui_state/**' | rg -v ':\s*//'` の出力は `crates/voxid/src/lib.rs:41:pub mod ui_state;` の 1 行だった。
`main` の `49ce28c` では、`git grep -l 'ui_state' main -- crates/voxid/src ':!crates/voxid/src/ui_state'` が `lib.rs` のほかに 9 ファイル（`config.rs`、`engine/` の 5 ファイル、`io.rs`、`io_macos.rs`、`metering/mod.rs`）を返した（監査の `F03`）。
エンジンのテレメトリの型は `crates/voxid/src/telemetry/`（`mod.rs` 110 行、`ring.rs` 110 行）に、設定に保存するレイアウトの列挙型は `crates/voxid/src/ui_layout.rs`（110 行）に移った。
`ui_state/mod.rs` は 1733 行から 1541 行になり、`crates/voxid/src/ui_state/mod.rs:10-15` で両方の型を再エクスポートしている。

第二に、`telemetry` と `ui_layout` と `config` の依存は一方向である。
`telemetry/mod.rs` がコアから使うのは `use crate::config::HowlingProtectionMode;`（`crates/voxid/src/telemetry/mod.rs:13`）だけである。
`ui_layout.rs` はコメントを除いて `crate::` を参照しない。
`config.rs` は `use crate::ui_layout::{CenterPaneMode, SidebarTab, Timebase, WaveformScope};`（`crates/voxid/src/config.rs:8`）で `ui_layout` に依存する。

第三に、デーモン本体はコアの `voxid::host` に移った。
`crates/voxid/src/host/` は `mod.rs`（645 行、`run_headless_daemon` と `HeadlessDaemonHooks`）、`dispatch.rs`（668 行、`IpcRequest` の処理と OBS イベント）、`io_health.rs`（424 行、IO の準備と停止回復と警告）、`logger.rs`（127 行、`DaemonLogger`）からなる。
`host` は `#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]` の下で宣言される（`crates/voxid/src/lib.rs:28-29`）。
CLI の `engine_cmd.rs` は 2018 行から 255 行になり、`run_daemon` は `voxid::host::HeadlessDaemonHooks` に Ctrl-C のハンドラと Linux の PipeWire の仮想バックエンドを入れて `voxid::host::run_headless_daemon` を呼ぶだけになった（`crates/voxid-cli/src/engine_cmd.rs:80-100`）。
`rg -n 'fn handle_ipc_request|IpcServer|RuntimeLock|DaemonLogger' crates/voxid-cli/src` は 0 件だった。
コアの `host/` の外から `crate::host` を参照する箇所は、コメントを除いて 0 件だった。
`crates/voxid/src/daemon.rs` は `crate::host`、`AudioEngineRuntime`、`IpcServer`、`PlatformAudioIoDriver` を参照せず（`rg -c` で 0 件）、冒頭の説明は「resident daemon service definitions, privilege checks, and status reporting types」（`crates/voxid/src/daemon.rs:1-2`）である。

第四に、CLI と GUI が別々に持っていたヘルパのうち 2 つは、コアの一か所に定義が残った。
`push_recent_io_warning` と `MAX_RECENT_IO_WARNINGS = 32` は `crates/voxid/src/diagnostics.rs:27,31` だけに定義があり、GUI は `crates/voxid-gui/src/degraded.rs:19` で再エクスポートしている。
`coreaudio_restart_generation` は `crates/voxid/src/io.rs:3088,3096` だけに定義があり、GUI は `crates/voxid-gui/src/bridge/audio_io.rs:46` で別名 `current_coreaudio_restart_generation` として取り込んでいる。

第五に、GUI の `EmbeddedInGui` の IPC の処理はまだ `host` と統合されていない。
GUI は `handle_embedded_ipc`（`crates/voxid-gui/src/bridge/ipc.rs:540`）で `IpcRequest` を自分の `match` で処理しており、`rg -c 'IpcRequest::'` は `bridge/ipc.rs` で 60、`host/dispatch.rs` で 48 だった。
GUI のソースに `voxid::host` の参照は無い。

第六に、GUI の機能モジュールは `crates/voxid-gui/src/features/` に移り、`VoxidApp` への接続は `app/views/` に移った。
`features/` は `node_editor/`（`mod.rs`、`geometry.rs`、`layout.rs`、`params.rs`、`tests.rs`）、`foley_editor.rs`、`chain_ui.rs` を持つ。
`impl VoxidApp` のアダプタは `app/views/node_editor/{render,interaction,inspector}.rs`、`app/views/foley_editor.rs:32`、`app/views/chain_ui.rs:26` にある。
`features/` の中で `crate::app` を参照するのは `features/node_editor/tests.rs` の 20 行だけで、ほかのファイルはコメントを含めて 0 件だった。
`crates/voxid-gui/src/ui/` から `crate::app`、`crate::features`、`crate::bridge` への参照は 0 件だった。
`features/` は `crate::ui` のほかに `crate::bridge` にも依存する（`crates/voxid-gui/src/features/node_editor/mod.rs:20`、使う箇所は `layout.rs:1588` の `place_or_move_channel_node_at`）。
この依存は `main` の `node_editor/mod.rs:29` から引き継いだものである。

第七に、[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) `I5` を確かめる既存のテストは、`features/` の配下を再帰的に読むように変わった。
`adr0178_i5_a5_no_reverse_app_imports_and_node_context_menus_use_frame`（`crates/voxid-gui/tests/adr0178_ui_catalog.rs:249`）は、`features/` の `tests.rs` 以外のファイルが `crate::app` を含まないことと、`features/` に 7 ファイル以上あることを検査する。

第八に、IO のポンプは `tick_waveform` の本体から関数として切り出されたが、呼ぶ周期は変わっていない。
`pump_engine_io`（`crates/voxid-gui/src/app/lifecycle.rs:63`）は `bridge.poll_ipc()` と `bridge.flush_debounced_save()` を呼ぶ。
呼び出し元は `tick_waveform` の 1 箇所（`crates/voxid-gui/src/app/driver_assets.rs:1036`）だけである。
ウィンドウが見えないときの `tick_ui`（`crates/voxid-gui/src/app/mod.rs:2281-2287`）は `tick_waveform` を呼ばずに戻るので、監査の `F02` が指摘した停止の経路は残っている。

第九に、アイコンの定義は `crates/voxid-gui/src/ui/icons.rs` に移り、`crates/voxid-gui/src/icons.rs` は無くなった。
`crates/voxid-gui/src/lib.rs:16,18` は `pub use features::{chain_ui, foley_editor, node_editor};` と `pub use ui::icons;` で古いパスを残している。
古いパス（`voxid_gui::{chain_ui,foley_editor,node_editor}` と `crate::{chain_ui,foley_editor,node_editor}`）を使う行は `crates/voxid-gui` に 43 行、`voxid_gui::icons` を使う行は 3 行あった。

第十に、ソースを読むテストのうち、動かしたファイルを読む 11 本の読む位置を直した。
`git diff main..HEAD` で読む位置の行が変わったテストは、`crates/voxid-gui/tests/` の `adr0053`、`adr0075`、`adr0088`、`adr0144`、`adr0151`、`adr0178_overlay_frames`、`adr0178_ui_catalog`、`adr0178_unidirectional_dataflow`、`adr0179`、`adr0195` と、`crates/voxid-gui/src/features/node_editor/tests.rs` である。

## 実装すること

本節は、上の 5 コミットで実装済みの決定を書く。

### 1. コアの層と依存の向き

コアクレート `voxid` のうち本 ADR が扱うモジュールの間では、依存は次の向きにだけ向く。
`voxid-gui` は、`F01` の残り（「実装しないこと」）を決めるまで `voxid::host` を使わない。
この図に無いモジュール（`mixer`、`graph`、`backend` など）との依存は、本 ADR では決めない。

```text
voxid-cli → voxid::host → voxid::engine, voxid::io → voxid::telemetry → voxid::config → voxid::ui_layout
voxid-gui → voxid::engine, voxid::io, voxid::ui_state
```

各モジュールの責務は次のとおりである。

| モジュール | 責務 |
| --- | --- |
| `voxid::host` | 常駐デーモンの本体。`engine.lock`、`engine.sock` の IPC の処理、ローカルブリッジ、OBS WebSocket、テレメトリ SHM、IO の停止回復、`config.toml` のホットリロード、`DaemonLogger` |
| `voxid::engine`、`voxid::io` | 音声エンジンのランタイムと IPC の型、プラットフォームの IO ドライバ |
| `voxid::telemetry` | エンジンが出すテレメトリと状態の型（`ChannelId`、`WaveformBucket`、`WaveformRing`、`IoClockMode`、`DeviceLatencyMetrics`、`AudioEngineStatus`） |
| `voxid::config` | 設定のモデル、TOML、検証 |
| `voxid::ui_layout` | `config.toml` に保存する GUI のレイアウトの列挙型（`CenterPaneMode`、`SidebarTab`、`WaveformScope`、`Timebase`） |
| `voxid::ui_state` | GUI の状態モデル（`VoxidShellState`、`TrackWaveformHistory`、`LoadingTracker` など）。コアのほかのモジュールは依存しない |
| `voxid::daemon` | OS のサービス登録ファイル（launchd の plist、systemd のユニット）の生成、権限の検査、状態の報告の型。デーモン本体は持たない |
| `voxid::diagnostics` | 直近の IO 警告のリング（`push_recent_io_warning`、`MAX_RECENT_IO_WARNINGS`）を含む診断の共有部品 |

### 2. フロントエンドとホストの境界

フロントエンドは、コアのクレートが持てないものだけを `HeadlessDaemonHooks` で `run_headless_daemon` に渡す。
今渡すものは、停止のフラグを立てるシグナルハンドラ（`install_stop_handler`）と、Linux の PipeWire の仮想バックエンド（`open_virtual_backend`）である。
PipeWire の実装はコアに依存する別のクレート `voxid-pipewire` にあるので、コアから呼べない。
CLI の `voxid run` は、IPC の要求の処理、ロック、ロガーを自分で持たない。

### 3. GUI の層

GUI クレート `voxid-gui` のモジュールは、次の向きにだけ依存する。

```text
app → features → ui
app → bridge
features → bridge
```

`features/` は各機能の状態と純粋なロジック（ノードグラフの幾何とレイアウト、パラメータ、`WaveformEditorSession`、チェーンのダイアログの状態）を持ち、`crate::app` に依存しない。
`VoxidApp` に結びつく描画と操作は、`app/views/` の `impl VoxidApp` のアダプタに置く。
`ui/` は `crate::app`、`crate::features`、`crate::bridge` に依存しない。
アイコンの定義は `ui/icons.rs` に置く。
`features → bridge` は、[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の 2 節（`features/` は `ui::tokens` や `ui::controls` などの下位モジュールのみを参照する）にない向きである。
本 ADR は、`main` から引き継いだこの依存を今の状態として記録し、残すか除くかを「指示者が決める点」に置く。

### 4. IO のポンプの入口

埋め込み IPC サーバー、ローカルブリッジ、OBS のイベント、モニタの切り替え、IO の停止回復、遅延保存は、`app/lifecycle.rs` の `pump_engine_io` を入口とする。
呼ぶ順序と周期は `main` と同じで、`tick_waveform` が波形のバケットを取り出す前に呼ぶ。
周期を波形の tick から切り離すことは、本 ADR では行わない（「実装しないこと」と「指示者が決める点」を参照）。

### 5. 互換層とその撤去の条件

移行の途中で古いパスを使うコードを壊さないため、次の再エクスポートを互換層として残す。
各互換層は、撤去の条件を満たした変更で消す。

| 互換層 | 位置 | 撤去の条件 |
| --- | --- | --- |
| `voxid_gui::{chain_ui, foley_editor, node_editor}` | `crates/voxid-gui/src/lib.rs:16` | `rg 'voxid_gui::(chain_ui\|foley_editor\|node_editor)\b\|crate::(chain_ui\|foley_editor\|node_editor)\b' crates` がコメントを除いて 0 件 |
| `voxid_gui::icons` | `crates/voxid-gui/src/lib.rs:18` | `rg 'voxid_gui::icons\b\|crate::icons\b' crates` が 0 件 |
| `voxid::ui_state` の `telemetry` と `ui_layout` の型 | `crates/voxid/src/ui_state/mod.rs:10-15` | 再エクスポートした名前を `voxid::ui_state` 経由で取り込む箇所が、どのクレートにも 0 件 |
| `crate::degraded::{push_recent_io_warning, MAX_RECENT_IO_WARNINGS}` | `crates/voxid-gui/src/degraded.rs:19` | GUI が `voxid::diagnostics` を直接使い、`crate::degraded::push_recent_io_warning` が 0 件 |
| `current_coreaudio_restart_generation` の別名 | `crates/voxid-gui/src/bridge/audio_io.rs:46` | GUI が `voxid::io::coreaudio_restart_generation` を直接使う |

### 6. [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) との関係

本 ADR は、[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の 2 節のモジュール分割計画のうち、`features/` の 3 モジュール、`app/views/` のアダプタ、`ui/icons.rs` の移動を実装済みとして記録する。
[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) `I5` はそのまま有効であり、本 ADR の `I5` は同じ性質を `features/` の配下全体に広げて書く。
`features/node_editor/`、`features/foley_editor/`、`features/chain_ui/` をさらにサブモジュールへ分けることは、[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の計画のまま残す。
本 ADR は [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の決定を置き換えない。
「指示者が決める点」の 3 で `features → bridge` を認めると決めたときは、そのときに [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の 2 節の一部を置き換える ADR を別に書く。

[root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) は常駐デーモンを音声処理の主所有者とするが、その本体を置くモジュールを決めていなかった（監査の `F01`）。
本 ADR は、その本体を `voxid::host` に置くと決める。

## 実装しないこと

監査の残りの指摘は、本 ADR では扱わず、指摘ごとかまとまりごとに別の ADR で決める。

- `F01` の残り: GUI の `EmbeddedInGui` の IPC の処理（`bridge/ipc.rs` の `handle_embedded_ipc`）を `voxid::host` と統合すること。
- `F02` の残り: IO のポンプを波形の tick から切り離し、独自の周期で回すこと。ウィンドウが見えないときにポンプが止まる経路の解消を含む。
- `F04` の残り: `VoxidApp` を状態のスライス（[root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md) の `FormDrafts`、`InteractionState`、`AsyncOpsState`、`LayoutBoundsCache`）に分けること。
- `F05`〜`F10`、`F12`〜`F15`: ファイル名と中身の不一致、`GuiEngineBridge` の分割と `#[cfg]` の閉じ込め、設定変更の二経路、オーバーレイ状態の二重保持、コアクレートと HAL ドライバの依存、`config.rs` の分割、`io.rs` の分割、OS 出力ミュートの置き場所、エラーの集約、`app` 層と `main.rs` からの直接呼び出し。
- `F11`: BGM と SE の扱いは root [ADR 0223](0223-bgm-and-se-assets-play-through-deck-inputs.md)（ブランチ `docs/adr-0223-bgm-se-deck-inputs` の `docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md`）が扱う。
- `F16` の残り: `state_actions.rs` の `app/actions.rs` への統合、`quit_guard.rs` の `app/quit_controller.rs` への移動など、`ui/icons.rs` の移動を除く計画との差。
- `F17`〜`F20`: 設定の移行、`engine/` の中身、ライブ変更の経路（[root ADR 0166](0166-binary-ipc-and-live-diff-commit.md) が受容済み）、CLI の `main.rs` のコマンド実装。
- ゲインの値域 `MIN_GAIN_DB` と `clamp_gain_db`（`crates/voxid/src/ui_state/mod.rs:23,284`）を `ui_state` の外へ移すこと。今はコアのほかのモジュールから参照されていない。
- 互換層の撤去。撤去は 5 節の条件を満たした変更で行う。

## 指示者が決める点

1. `F01` の統合の形: GUI の `EmbeddedInGui` が `voxid::host` の IPC の処理を呼ぶ形にするか（`host` に GUI の tick から呼べる入口を足す）、`EmbeddedInGui` をやめて GUI は常に常駐デーモンに `AttachedClient` で接続するか。前者は `host` の API を増やし、後者は [root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) の起動の契約を変える。
2. `F02` のポンプの周期: ポンプを `tick_ui` から外して独自のタイマーで回すか、`tick_ui` のウィンドウが見えないときの分岐でも `pump_engine_io` を呼ぶか。前者は周期の値（今は UI の tick と同じ）を新たに決めることになる。どちらも、波形の更新間隔を変える [root ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md)（ブランチ `feat/adr-0222-waveform-redraw-isolation` の `docs/adr/0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md`）と同じ関数（`tick_waveform`、`tick_ui`）にかかわる。
3. `features → bridge` の依存（`features/node_editor/layout.rs:1588` の `place_or_move_channel_node_at`）を認めるか、`app/views/` のアダプタへ移して `features` を `ui` とコアだけに依存させるか。

## 不変条件

以下の「コメントを除く」は、`rg` の出力から `rg -v ':\s*//'` で行コメントと doc コメントの行を除くことを指す。

- `I1`: `crates/voxid/src` のうち `ui_state/` の外の Rust ソースで、コメントを除いて `ui_state` を含む行は `lib.rs` の `pub mod ui_state;` だけである。
- `I2`: `crates/voxid/src/ui_layout.rs` はコメントを除いて `crate::` を参照せず、`crates/voxid/src/telemetry/` がコメントを除いて参照するコアのモジュールは `config` だけである。
- `I3`: `crates/voxid/src` のうち `host/` の外の Rust ソースは、コメントを除いて `crate::host` を参照しない。
- `I4`: `crates/voxid/src/daemon.rs` は `crate::host`、`AudioEngineRuntime`、`IpcServer`、`PlatformAudioIoDriver` を参照せず、`crates/voxid-cli/src` は `fn handle_ipc_request`、`IpcServer`、`RuntimeLock`、`DaemonLogger` を含まない。
- `I5`: `crates/voxid-gui/src/features/` のうち `tests.rs` 以外の Rust ソースは、コメントを含めて `crate::app` を含まない。
- `I6`: `crates/voxid-gui/src/ui/` の Rust ソースは、コメントを除いて `crate::app`、`crate::features`、`crate::bridge` を参照しない。
- `I7`: `crates/voxid-gui/src` のうち `app/` の外の Rust ソースに、コメントを除いて `impl VoxidApp`（`impl crate::app::VoxidApp` と `impl <トレイト> for VoxidApp` を含む）は無い。
- `I8`: `fn push_recent_io_warning` と `const MAX_RECENT_IO_WARNINGS` の定義は `crates/` 全体で `crates/voxid/src/diagnostics.rs` にだけあり、`fn coreaudio_restart_generation` の定義は `crates/voxid/src/io.rs` にだけある。
- `I9`: `crates/voxid-gui/src` のテストでないソースで、`.poll_ipc(` を呼ぶのは `app/lifecycle.rs` の `pump_engine_io` だけである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| コアの `engine/` に `use crate::ui_state::ChannelId;` を 1 行足す | 違反になる | `I1` |
| コアの `telemetry/mod.rs` の doc コメントで `crate::ui_state` に触れる（今の状態） | 違反にならない | `I1` |
| `ui_layout.rs` に `use crate::config::VoxidConfig;` を足す | 違反になる | `I2` |
| `telemetry/mod.rs` が `crate::config` の型を 1 つ使う（今の状態） | 違反にならない | `I2` |
| `engine/runtime.rs` から `crate::host::DaemonLogger` を呼ぶ | 違反になる | `I3` |
| `voxid-cli` に `IpcServer` を使う関数を 1 つ足す | 違反になる | `I4` |
| `features/node_editor/tests.rs` が `crate::app::VoxidApp` を作る（今の状態） | 違反にならない | `I5` |
| `features/foley_editor.rs` の doc コメントに `crate::app` と書く | 違反になる | `I5` |
| `ui/controls.rs` に `use crate::bridge::GuiEngineBridge;` を足す | 違反になる | `I6` |
| `features/chain_ui.rs` に `impl crate::app::VoxidApp` を戻す | 違反になる | `I5, I7` |
| `degraded.rs` が `voxid::diagnostics` の関数を `pub use` する（今の状態） | 違反にならない | `I8` |
| `degraded.rs` に `fn push_recent_io_warning` を再び定義する | 違反になる | `I8` |
| `tick_ui` から `bridge.poll_ipc()` を直接呼ぶ | 違反になる | `I9` |

## 受けいれ条件

- `A1`: `I1`〜`I9` を確かめる「テスト設計」のコマンドが、それぞれの期待どおりの出力を返す。
- `A2`: `cargo test --workspace` と、CI の既存のビルドとテストが通る。とくに `adr0178_i5_a5_no_reverse_app_imports_and_node_context_menus_use_frame` が通る。
- `A3`: `voxid run` で起動した常駐デーモンが `engine.sock` で IPC の要求に応え、GUI が `AttachedClient` で接続できる。手で確かめる（手順は「テスト設計」）。
- `A4`: [docs/specifications.md](../specifications.md) の `voxid::telemetry`、`voxid::ui_layout`、`voxid::ui_state`、`voxid::host` の段落と、GUI のモジュール構成の段落が、本 ADR の状態と一致する。

## テスト設計

`I1`〜`I4` と `I6`〜`I9` は、作業ツリーのルートで次のコマンドを動かして確かめる。
期待は、`I1` が `crates/voxid/src/lib.rs:41:pub mod ui_state;` の 1 行、`I2` の 2 つめのコマンドが `use crate::config::HowlingProtectionMode;` の 1 行、`I8` が `diagnostics.rs` の 2 行と `io.rs` の 2 行（macOS 用の `fn` と、ほかのプラットフォーム用の `const fn`）、`I9` が `app/lifecycle.rs` の 1 行で、ほかは出力が無いことである。
`658c493` でこのコマンドを動かし、すべて期待どおりの出力を得た。

```sh
# I1
rg -n --type rust 'ui_state' crates/voxid/src -g '!ui_state/**' | rg -v ':\s*//'
# I2
rg -n --type rust 'crate::' crates/voxid/src/ui_layout.rs | rg -v ':\s*//'
rg -n --type rust 'crate::\w+' crates/voxid/src/telemetry | rg -v ':\s*//'
# I3
rg -n --type rust 'crate::host' crates/voxid/src -g '!host/**' | rg -v ':\s*//'
# I4
rg -n 'crate::host|AudioEngineRuntime|IpcServer|PlatformAudioIoDriver' crates/voxid/src/daemon.rs
rg -n 'fn handle_ipc_request|IpcServer|RuntimeLock|DaemonLogger' crates/voxid-cli/src
# I6
rg -n --type rust 'crate::(app|features|bridge)\b' crates/voxid-gui/src/ui | rg -v ':\s*//'
# I7
rg -n --type rust 'impl(<[^>]*>)?\s+(\w+\s+for\s+)?(crate::app::)?VoxidApp\b' crates/voxid-gui/src -g '!**/app/**' | rg -v ':\s*//'
# I8
rg -n --type rust 'fn push_recent_io_warning|const MAX_RECENT_IO_WARNINGS|fn coreaudio_restart_generation' crates
# I9
rg -n --type rust '\.poll_ipc\(' crates/voxid-gui/src -g '!*tests*'
```

`I5` は、既存のテスト `adr0178_i5_a5_no_reverse_app_imports_and_node_context_menus_use_frame`（`crates/voxid-gui/tests/adr0178_ui_catalog.rs:249`）が確かめる。
`A3` は次の手順で手で確かめる。
一つの端末で `voxid run --foreground` を起動する。
別の端末で `voxid status` を動かし、`engine_cmd::query_live_status`（`IpcRequest::Status`）の結果として稼働中のエンジンの状態が表示されることを見る。
その後 `voxid-gui` を起動し、GUI が `AttachedClient` で接続して波形とメーターを表示することを見る。

本 ADR の番号を名前に持つテストは足していない。
コマンドによる確かめを `adr0225_i<番号>_…` のテストに移すかは、互換層を撤去する ADR で決める。

## トレードオフ

先に実装し、後から ADR に記録したので、ADR の手順（ADR を書いてから実装する）と順序が逆になった。
その代わり、記録した状態はコードとコマンドの出力で確かめた状態であり、計画と実装の差は生じない。

互換層を残したので、同じ型や関数を 2 つのパスから使える。
古いパスを使う行は 46 行（`node_editor` などで 43 行、`icons` で 3 行）あり、一度に書き換えると差分がリファクタリングの本体を隠すので、撤去は条件つきで後に回した。

`voxid::host` をコアに置いたので、コアクレートの責務はさらに広がった（監査の `F09`）。
`host` は `ipc` feature の下にある。
`voxid-hal-driver` の `Cargo.toml` は `voxid` の `ipc` を指定せず（`crates/voxid-hal-driver/Cargo.toml:13`）、コアの既定 feature は `neural-ns` だけである（`crates/voxid/Cargo.toml:10`）。
ワークスペースをまとめてビルドしたときに feature の統合で `ipc` が HAL ドライバに入るかは未確認である。
コアクレートの分割は `F09` の ADR で決める。

## 参考文献

- モジュール責務監査: `docs/research/2026-12-21-module-responsibility-audit.md`（ブランチ `docs/module-responsibility-audit`、コミット `5b07fb0`）、指摘 `F01`〜`F21`。
- [root ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md): 常駐デーモンのライフサイクル。
- [root ADR 0166](0166-binary-ipc-and-live-diff-commit.md): バイナリ IPC とライブ差分のコミット（`F19` の受容）。
- [root ADR 0178](0178-gui-architecture-and-ui-component-catalog.md): GUI のアーキテクチャと `I5`。
- [root ADR 0222](0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md)（ブランチ `feat/adr-0222-waveform-redraw-isolation` の `docs/adr/0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md`）: 波形の再描画範囲の分離と更新間隔。
- root [ADR 0223](0223-bgm-and-se-assets-play-through-deck-inputs.md)（ブランチ `docs/adr-0223-bgm-se-deck-inputs` の `docs/adr/0223-bgm-and-se-assets-play-through-deck-inputs.md`）: BGM と SE のアセットとデッキの入力。
