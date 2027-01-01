# voxid 仕様書

この文書は、`voxid` の現在の振る舞いとリポジトリ構成を定義する。
未実装の機能は [docs/roadmap.md](roadmap.md) に記載し、ここには書かない。

## リポジトリ構成

リポジトリは、6 つのクレートを持つ Cargo ワークスペースとして構成している（[ADR 0001](adr/0001-crate-layout-cli-and-plaintext-config.md)、[ADR 0002](adr/0002-virtual-audio-device-backend.md)）。
コアライブラリ `voxid` は設定モデル、設定の検証、ステレオミキサー、レベルおよびラウドネスメーター、UI 状態モデル、および仮想音声デバイスバックエンド抽象化を提供し、CLI バイナリ `voxid` と GUI バイナリ `voxid-gui` はこのライブラリに依存する。
`voxid-hal-driver` と `voxid-pipewire` はそれぞれ macOS と Linux 向けのプラットフォームバックエンドクレートである。

| パス | 役割 |
| --- | --- |
| `Cargo.toml` | ワークスペース定義（Rust edition 2024、ライセンス MIT、共通の依存クレートの版） |
| `crates/voxid/` | コアライブラリ `voxid`（設定モデル、TOML の読み書き、検証、設定の編集操作、ステレオミキサー、レベルおよびラウドネスメーター、仮想音声デバイスバックエンド） |
| `crates/voxid-shm/` | 共有メモリの配置とリングバッファのクレート `voxid-shm`。`voxid` と `voxid-hal-driver` が使う（[root ADR 0249](adr/0249-split-shared-memory-crate-from-core.md)） |
| `crates/voxid-cli/` | CLI クレート `voxid-cli`（生成するバイナリ名は `voxid`） |
| `crates/voxid-gui/` | GPUI を用いた 3 ペイン構成の GUI アプリケーション `voxid-gui`、ブラウザ試用エントリ `Trunk.toml`、`index.html`、および `audio-worklet.js`（生成するバイナリ名は `voxid-gui`） |
| `crates/voxid-hal-driver/` | macOS の `AudioServerPlugIn` 用 `cdylib` クレート |
| `crates/voxid-pipewire/` | Linux の PipeWire 向け仮想音声デバイスバックエンドクレート |
| `docs/adr/` | Architecture Decision Record の格納先 |
| `docs/specifications.md` | 現在の振る舞いの仕様書 |
| `docs/roadmap.md` | 実装予定の項目と未決事項 |
| `docs/research/` | 技術調査の記録と図解 |
| `docs/mockups/` | UI モックと画面構成の解説 |
| `.githooks/pre-commit` | `adr-guard pre-commit` を実行する Git フック |
| `.github/workflows/ci.yml` | 文書変更判定、ADR 検査、Rust の整形検査、lint、テスト、Wasm ビルド、および WASI テストを実行する CI ワークフロー。Rust のキャッシュは `main` への push でだけ保存し、`windows-test` と `wasm-web` は復元だけを行う（[root ADR 0256](adr/0256-pin-rust-and-warm-ci-caches.md)）。`test-gui`、`windows-test`、`wasi-test` は、テストの対象を matrix で組に分けて並列に動かす。組の数は、`test-gui` が六つ、`windows-test` が三つ、`wasi-test` が二つである。いずれかの組が失敗すると必須のチェックの `ci` も失敗する。doctest と、`wasi-test` の `voxid-cli` のビルドと起動の確認は、最初の組だけで動かす（[root ADR 0245](adr/0245-shard-slow-ci-test-jobs.md)）。`windows-gui-test` は、`system-tray` を有効にしたビルドの検査とテストを、matrix で並列に動かす（[root ADR 0174](adr/0174-tray-daemon-status-and-restart.md)）。`build-and-test` も、`voxid-gui` を除く全パッケージのテストと、`native-pipewire` のテストおよび配布物の検査を、matrix で並列に動かす（[root ADR 0027](adr/0027-standard-ci-duration-budget.md)）。`build-and-test` と `test-gui` は、Linux のパッケージを GitHub のキャッシュから復元して入れる。キャッシュは、`main` の `build-and-test` だけが保存する（[root ADR 0257](adr/0257-cache-linux-ci-packages.md)） |
| `.github/workflows/rust-cache.yml` | `ci.yml` の `windows-test` と `wasm-web` が復元する Rust のキャッシュを、同じ名前のジョブで保存するワークフロー。`main` への push、毎日 02:00（JST）、`main` での手動の起動で動く（[root ADR 0236](adr/0236-save-windows-rust-cache-outside-ci-budget.md)）。毎日の実行だけは最新の stable でビルドし、版を更新する PR より前にキャッシュを作る。キーが一致するキャッシュがあるときは、ビルドも保存もしない（上限 20 分、必須のチェックには含めない、[root ADR 0256](adr/0256-pin-rust-and-warm-ci-caches.md)） |
| `.github/workflows/release-and-nightly.yml` | `v*` タグ、リリース、毎日 03:00（JST）、手動の起動で、macOS arm64、Windows x64、Linux x64、Linux arm64 のリリースビルドとテストを動かすワークフロー。`build` はリリースビルド、パッケージ、トレイのプレビューを、`test` はワークスペースの全パッケージのテストを受け持ち、互いを待たない。`test` の環境と条件は `ci.yml` とそろえ、違いは、macOS と Windows の全パッケージを動かすことと、`--no-fail-fast` ですべての失敗を一度に示すことだけにする（[root ADR 0258](adr/0258-align-nightly-tests-with-ci-and-report-failures.md)） |
| `.github/workflows/ci-failure.yml` | `main` の `Release and Nightly` と `Rust Cache` が、定期か手動の実行で失敗したとき、失敗したジョブごとに、ラベル `ci-failure` の issue をこのリポジトリに書くワークフロー。固定したコミットの dotfiles の `bin/report-ci-failure` を使う。issue は、直した人が閉じる（[root ADR 0258](adr/0258-align-nightly-tests-with-ci-and-report-failures.md)） |
| `rust-toolchain.toml` | 手元、CI、夜間ビルドで使う Rust の版と、`rustfmt` と `clippy` を固定する（[root ADR 0256](adr/0256-pin-rust-and-warm-ci-caches.md)） |
| `.github/dependabot.yml` | `rust-toolchain.toml` の版を更新する PR を、Dependabot に毎週月曜に作らせる設定（[root ADR 0256](adr/0256-pin-rust-and-warm-ci-caches.md)） |
| `scripts/ci-docs-only.sh` | 文書のみの変更を判定するスクリプト |
| `scripts/ci-headless-audio.sh` | CI の Linux のジョブで、テストの前に PipeWire を起動し、仮想の出力と入力を作るスクリプト。`ci.yml` の `build-and-test` と `test-gui`、夜間の `test` が使う（[root ADR 0258](adr/0258-align-nightly-tests-with-ci-and-report-failures.md)） |
| `scripts/ci-linux-packages.sh` | CI の Linux のジョブが使うパッケージを入れるスクリプト。`key` は、アーキテクチャ、ランナーのイメージの種類と版、スクリプトの内容からキャッシュの鍵を作る。`install <ディレクトリ>` は、ディレクトリの `.deb` をネットワークを使わずに入れ、足りないときは配布元から入れ直して `.deb` を残す（[root ADR 0257](adr/0257-cache-linux-ci-packages.md)） |
| `scripts/ci-rust-toolchain.sh` | CI の Rust を、`rust-toolchain.toml` の版だけにするスクリプト。入っているツールチェーンをすべて消してから入れ、渡された target を足し、キャッシュのキーに入る環境変数を設定する。`--latest` のときは最新の stable を入れる。GitHub Actions の外では何もせずに失敗する（[root ADR 0256](adr/0256-pin-rust-and-warm-ci-caches.md)） |
| `scripts/ci-test-shard.sh` | 指定したパッケージの lib、bin、test の対象を、漏れも重なりもなく組に分け、指定した組の対象を `cargo test` の引数の形で出力するスクリプト。対象を決められないときは、何も出力せずに失敗する（[root ADR 0245](adr/0245-shard-slow-ci-test-jobs.md)） |
| `scripts/macos/build-driver-bundle.sh` | macOS 用の `Voxid.driver` バンドルを組み立てるスクリプト（`--target`、`--skip-build` 対応、[ADR 0189](adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)）。`Info.plist` には、本体の版ではなく `crates/voxid-hal-driver/Cargo.toml` の版を書く（[root ADR 0248](adr/0248-skip-reinstalling-identical-hal-driver.md)） |
| `scripts/macos/generate-icns.sh` | `assets/icon.svg` から 10 サイズ（`16, 32, 128, 256, 512` ポイントおよび各 `@2x`）の `assets/Voxid.icns` を再生成するスクリプト（[ADR 0217](adr/0217-macos-installer-appledouble-exclusion-and-diskutil-dmg.md)） |
| `scripts/macos/build-app-bundle.sh` | `voxid-gui`、`voxid`、`Voxid.driver`、既定アイコン `assets/Voxid.icns`（優先順: `--icon` > `VOXID_MACOS_ICON` > `assets/Voxid.icns`、`CFBundleIconFile = Voxid.icns`）、`uninstall-voxid.sh`、および `Contents/Info.plist` を署名前に配置して内側から外側へ署名し `Voxid.app` を組み立てるスクリプト（[ADR 0189](adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)、[ADR 0217](adr/0217-macos-installer-appledouble-exclusion-and-diskutil-dmg.md)） |
| `scripts/serve-web-demo.sh` | ブラウザ試用版を `trunk serve` でローカル配信するスクリプト |

## コアライブラリ

コアライブラリ `voxid` は、OS 固有のファイルシステム API と音声 API に依存しない。
そのため、`wasm32-unknown-unknown` と `wasm32-wasip2` のターゲットでビルドできる。
CI は、この 2 つのターゲットで `voxid` をビルドする。

ファイルの読み書きは、`fs` フィーチャーで有効になる `voxid::fs` モジュールに分けている。
`fs` フィーチャーは既定では無効であり、CLI クレートだけが有効にする。
`voxid` の依存グラフには GPUI と `clap` が含まれない。

`config.toml`、`config-profiles/`、声プロファイルの `profiles/` を書くプログラムは、設定ロック `voxid::fs::ConfigLock` を取ってから書く（[root ADR 0247](adr/0247-lock-config-read-modify-write.md)）。
設定ロックは、`config.toml` と同じディレクトリの空のファイル `.config.toml.lock`（`.<設定ファイル名>.lock`）を `File::try_lock` で取る排他のロックである。

- ほかの書き手が持っていれば 5 ms ごとに試し、渡された上限の時間で諦めて `FsError::ConfigBusy` を返す。
- ロックファイルは消さない。持ち主が落ちれば、OS がロックを放す。
- 放すときは、`File::unlock` を呼んでからファイルを閉じる。閉じるだけでは、起動中の子プロセスが引き継いだ記述子がロックを残すためである。
- ファイルシステムがロックに対応しなければ、ロックなしで書く。
- 読むだけのコマンドと、デーモンの読み直しは、設定ロックを取らない。
- 設定ロックを持ったまま、デーモンの応答、標準入力、音声ファイルを待たない。`save_config`、`save_profile`、`delete_profile` の三つの関数は自分で設定ロックを取るので、持ったまま呼ばない。

設定を変える CLI のコマンドは、`config.toml` の読み込みから書き込みまで設定ロックを持つ。
待つ上限は 5 秒である。取れなければ、何も変えずに終了コード 1 で終わる。
書いた後に設定ロックを放し、デーモンに伝える。

声プロファイルを変えるときは、設定ロックの中でファイルを読み直し、読んだ値に変更を当てて書く。
`voxid profile set` と `calibrate` は、声プロファイルと、それが使用中なら `config.toml` を、一つの設定ロックの中で書き、その後で一度だけデーモンに伝える。`calibrate` の声の分析は、設定ロックを取る前に行う。
GUI で名前を変えるとき、複製するとき、話者の基準値を測って使用中の声プロファイルに入れるときも、メモリの値ではなく、読み直した値に変更を当てる。ファイルが無ければ、メモリの値から作る。待つ上限は 250 ms で、取れなければ操作は失敗し、ファイルと一覧を変えない。
CLI と GUI が声プロファイルを作るときと、GUI が複製するときは、同じ `id` のファイルがあれば上書きしない。

デーモンが変更を断ったとき、CLI はもう一度設定ロックを取り、自分の変更だけを取り消す。
ただし、`devices rename`、`record dir`、および `config-profile` の `save`、`rename`、`delete` は、断られても取り消さない。`profile set` と `calibrate` は、`config.toml` の変更だけを取り消し、声プロファイルの変更は残す。
ファイルが自分の書いた内容のままなら元の内容に戻し、ほかのプログラムが変えていれば、`merge_unsaved` で自分の変えた項目だけを元の値に戻す。
取り消せなければ、変更が残っていることを標準エラーに出す。
デーモンが `only_stops_applied` で断ったときは、OFF とミュート（消そうとした入力と出力の OFF を含む）だけを残して、ほかを取り消す（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md)）。理由を標準エラーに出し、終了コード 1 で終わる。

`voxid devices enable`、`devices disable`、`send set` は、ファイルを書いた後、変えた値を `DevicesEnabled` か `SendSet` の要求でデーモンに伝える（[root ADR 0301](adr/0301-name-changed-values-in-cli-requests.md)）。
`DevicesEnabled` を知らない古いデーモンは `invalid_request` を返すので、CLI は `ReloadConfig` を一度だけ送り、その答えに従う。ほかの理由で断られたときと、ほかの要求では送り直さない。

`voxid::config` モジュールは、設定ファイルの型とその検証を提供する。
`voxid::config_merge` モジュールは、入出力を持たない関数 `merge_unsaved` を提供する。この関数は、基準の設定から変わった項目を、外のプログラムが変えた設定に重ねる（[root ADR 0241](adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md)）。
`voxid::edit` モジュールは、デバイスの追加、削除、有効化、無効化、ゲインの変更、およびスナップショットの適用を、新しい設定を返す純粋な関数として提供する。
各関数は結果の設定を検証し、検証に失敗したときはエラーを返す。
`voxid::mixer` モジュールは、ステレオミキサー、ルーティングエンジン、およびミキサースナップショットの TOML 変換を提供する（[ADR 0003](adr/0003-stereo-mixer-routing-and-snapshots.md)）。
`voxid::backend` モジュールは、仮想音声デバイスバックエンドの `AudioBackend` トレイト、固定容量スロット管理、ロックフリーリングバッファ `SharedRing`、`MemoryAudioBackend`、および macOS 共有メモリバックエンド `MacOsShmAudioBackend` を提供する。
このうち、`AudioBackend` と共通の型、`SharedRing`、`MemoryAudioBackend`、および共有メモリの配置と `ShmArena` は `voxid-shm` クレートにあり、`voxid` は同じパスで再公開する（[root ADR 0249](adr/0249-split-shared-memory-crate-from-core.md)）。
`voxid::telemetry` モジュールは、エンジンが出すテレメトリと状態の型（`ChannelId`、`WaveformBucket`、SPSC ロックフリーリングバッファ `WaveformRing`、`IoClockMode`、`DeviceLatencyMetrics`、`AudioEngineStatus`）を提供し、エンジン、I/O、メータリング、IPC はこのモジュールに依存する（[ADR 0004](adr/0004-gpui-shell-and-2d-waveform-view.md)）。`RECORDING_CHANNEL_ID`（`ChannelId(u32::MAX)`）は、録音に書いたサンプルから作るバケットの ID で、入力（0 から）と出力バス（10,000 から）の番号と重ならない（[root ADR 0237](adr/0237-live-recording-waveform-row.md)）。`voxid::ui_layout` モジュールは、`config.toml` に保存する GUI レイアウトの列挙型（`CenterPaneMode`、`SidebarTab`、`WaveformScope`、`Timebase`）を提供し、設定モデルはこのモジュールに依存する（[ADR 0094](adr/0094-persist-and-restore-ui-state.md)）。コアのモジュールは `voxid::host` → `voxid::engine`・`voxid::io` → `voxid::telemetry` → `voxid::config` → `voxid::ui_layout` の向きにだけ依存する（[ADR 0225](adr/0225-module-responsibilities-and-layering.md)）。
`voxid::ui_state` モジュールは、プラットフォーム非依存の GUI 状態モデル `VoxidShellState`、チャンネルごとの 2D 波形履歴 `TrackWaveformHistory`、500 ms しきい値付き非ブロッキングローディング追跡器 `LoadingTracker`、およびユーザー同意確認専用モーダル状態 `ConsentPromptState` を提供する（[ADR 0004](adr/0004-gpui-shell-and-2d-waveform-view.md)、[ADR 0018](adr/0018-non-blocking-ui-and-loading-threshold.md)）。`ui_state` は `voxid::telemetry` と `voxid::ui_layout` の型を GUI 向けに再エクスポートし、コアのほかのモジュールは `ui_state` に依存しない（[ADR 0225](adr/0225-module-responsibilities-and-layering.md)）。
`voxid::metering` モジュールは、48 kHz ステレオ音声の Peak、RMS、True Peak、Momentary ラウドネス、および Short-term ラウドネスを計算する `LevelMeter` を提供する（[ADR 0006](adr/0006-level-and-loudness-metering.md)）。
`voxid::engine` モジュールは、`AudioEngineRuntime`、6 段階のリアルタイム音声グラフ `AudioGraph`、SPSC 指令キュー `EngineCommandQueue`、サンプル単位平滑化 `SmoothedParam`、およびネイティブ向け単一インスタンスロックとローカル IPC を提供する（[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md)）。
`voxid::host` モジュール（`ipc` feature、非 WASM、Unix と Windows の共通）は、常駐デーモン本体 `run_headless_daemon` と、実行時ディレクトリ、停止のフラグ、`config.toml` が無いときの扱いを `DaemonRunOptions` で受け取る `run_headless_daemon_with` を提供する（[root ADR 0226](adr/0226-gui-always-attaches-to-daemon.md)）。`engine.lock` の保持、エンジンの端点（Unix は `engine.sock`、Windows は名前付きパイプ）の IPC 要求の処理、ローカルブリッジ、OBS WebSocket の受信、テレメトリ SHM、I/O の停止回復、`config.toml` のホットリロード、および診断ログ `DaemonLogger` をこのモジュールが受け持ち、`voxid run` は Ctrl-C ハンドラと Linux の PipeWire 仮想バックエンドだけを `HeadlessDaemonHooks` で渡す（[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md)、[ADR 0162](adr/0162-resident-daemon-lifecycle-and-headless-persistence.md)、[ADR 0225](adr/0225-module-responsibilities-and-layering.md)）。直近の I/O 警告のリング（`voxid::diagnostics::push_recent_io_warning`、上限 `MAX_RECENT_IO_WARNINGS`）と `coreaudiod` 再起動世代（`voxid::io::coreaudio_restart_generation`）は、このモジュールが持つ。`voxid-gui` はエンジンを内蔵せず、`IpcRequest` を処理するのはこのモジュールだけである（[root ADR 0226](adr/0226-gui-always-attaches-to-daemon.md)）。

デッキの流れを受ける段階 1 では、ネイティブのローカル IPC で `Hello` の版 2 を明示したクライアントに限り、デーモンが流れ用の共有メモリを初回に作る。応答 `StreamHello` は共有メモリ名とデーモンの起動番号を返す。 異常終了で残った名前は、同じ実行時ディレクトリのロックを取得した後継デーモンが回収する。後継は別の起動番号と別の領域を公開する。版 1 の `Hello` は従来の応答を返す。共有メモリを作れないときは、版 2 に `stream_shm_unavailable` を返す。[root ADR 0262](adr/0262-move-audio-file-playback-out-of-daemon.md)

共有メモリを作った後のデーモンは、有効なデッキの入力の `id` を対応表に載せ、その番号の流れを音声グラフの同じ `id` の入力に足す。設定が変わるたびに両方を合わせ、機器のストリームは開き直さない。音声グラフへの受け渡しは指令の列で行い、音声スレッドはヒープの確保も解放もしない。入力の番号は、無効にして戻しても変わらない。番号を別の入力に使い回すのは、使ったことのない番号が無くなった後の、空きの流れに限る。前の入力の読み残しを鳴らさないためである。対応表は、入力の `id` と種類（BGM、フォーリー、SE）、使用中の構成プロファイルの `id`、ブロックの長さ、サンプルレートを、一つの世代としてまとめて書き換える（流れの領域の版 3）。HAL ドライバーと共有する `/voxid-shm-v1` は変わらない。GUI と CLI はまだプレーヤーを起動しないので、すべての流れは空きのままで、出力は変わらない。[root ADR 0262](adr/0262-move-audio-file-playback-out-of-daemon.md)

`voxid::player` モジュール（`fs` feature）は、段階 2 で使うプレーヤーの設定 `player.toml` と、そこへの移行を提供する。移行はまだどの製品のコードからも呼ばないので、`player.toml` は作られず、`config.toml` も変わらない。`player.toml` は `config.toml` の隣に置き、曲、フォーリーループ、SE キュー、SE パッドを構成プロファイルごとと、構成プロファイルが無いときの一組に、アセットの一覧と再生の HTTP の口を全体で一つ持つ。トークンを含みうるので、利用者だけが読める。

移行 `player::migrate::migrate` は設定ロックを持って動き、`player.toml` が無ければ、`config.toml` と `config-profiles/` の控えを `.pre-adr0262.bak` を足した名前で残してから `player.toml` を書き、最後に移した項目を元のファイルから消す。どの段で止まっても、次の実行が残りを行う。内容の違う控えがすでにあれば、番号を足した名前に退ける。使用中の構成プロファイルの項目は、`config.toml` のものを使う。古い版が後から書き戻した項目は消して結果に示し、古い版が作った構成プロファイルは取りこむ。`config.toml` か `player.toml` が読めなければ何も変えない。読めない構成プロファイルはそのまま残して結果に示し、読めるようになった後の実行で取りこむ。[root ADR 0262](adr/0262-move-audio-file-playback-out-of-daemon.md)

`voxid player run` は、三つのデッキを鳴らすプレーヤーである。ヘルプに載せず、GUI とほかの CLI のコマンドもまだ要求を送らない。`player.toml` が無ければ、何も作らずに終わる。空のファイルを作ると、後の移行が曲とパッドを移さなくなるためである。実行時ディレクトリの `player.lock` で利用者ごとに一つだけ動き、`--wait` を付けると、ほかのプレーヤーが終わるまで待つ。要求は `player.sock`（Windows は `voxid-player-` で始まる名前付きパイプ）で受け、再生にはデーモンと同じ `IpcRequest` を、設定の変更と診断には `IpcRequest::Player` を使う。デーモンは `IpcRequest::Player` を断る。

プレーヤーは、要求への応答、ファイルの展開、流れの書きこみ、デーモンの確認を、別のスレッドで行う。流れは 2 秒先まで書き、操作は、読まれている位置の「2 ブロックと 480 フレームの長いほう」の先から、使っていない面に書いて切り替える。応答は `player.toml` に書いてから返す。同じ `PlayerEdit` が二度届いても結果は一度のときと同じで、手で書き換えられたファイルは読み直してから変更を当てる。展開中のファイルと読めないファイルの再生は、理由を示して断る。

プレーヤーのサービスは、`voxid player install`、`uninstall`、`stop` で扱う。これらもヘルプに載せず、`voxid daemon install` と配布パッケージは登録しない。名前は、macOS が `com.voxid.player`、Linux が `voxid-player.service`、Windows が `VoxidPlayer` である。サービスは、ロックが空くまで待ち、落ちるとデーモンのサービスと同じ条件で戻り、`player.toml` が無い間は起動しない（Windows のタスクには、ファイルを見る条件が無い）。登録してあれば、`voxid daemon uninstall` と `voxid uninstall` が消し、`voxid daemon stop` が止める。

`player.toml` の `http` を有効にすると、プレーヤーは、デーモンのローカルブリッジと同じ認証と制限を持つ口を、別のポート（既定 19841）で開く。受けるのは再生の要求と再生状態だけで、設定の変更と終了は断る。既定では開かない。ポートが使われていれば、口だけを諦めて診断に示し、再生は続ける。

デーモンが止まるか入れ替わると、すべてのデッキを止め、戻っても自動では鳴らさない。デーモンの構成プロファイルが替わると一覧も替え、`id` とパスが同じ曲だけを鳴らし続ける。プレーヤーが落ちると、書いてある分の後に無音になる。[root ADR 0262](adr/0262-move-audio-file-playback-out-of-daemon.md)、[root ADR 0266](adr/0266-acknowledge-stream-switch-and-bound-position.md)、[root ADR 0267](adr/0267-protect-old-face-and-append-current-face.md)

流れは最大 32 本で、各流れには 96,000 ステレオフレームの面が二つある。古い面の再利用は、読み手が `ack_switch` で切り替え値の読了を知らせ、`read_pos` が切り替え位置に達してから行う。現在の面は未読のスロットを上書きせず、空いた位置の範囲で補充する。書き込み位置と読了位置は Release と Acquire で公開し、値を受け取った側だけが対応する範囲を扱う。共有メモリの固定が不足した場合は、固定できたバイト数と未固定ページがあることをデーモンのログに記録する。既定のデッキ再生はデーモン内の経路を使う。[root ADR 0266](adr/0266-acknowledge-stream-switch-and-bound-position.md) [root ADR 0267](adr/0267-protect-old-face-and-append-current-face.md)

`voxid::driver` モジュールは、ネイティブ仮想音声ドライバの導入計画と削除計画、共有メモリプロトコルの互換性判定、およびマイクとシステム音声の権限状態に応じた入力ライフサイクル評価を提供する（[ADR 0008](adr/0008-native-driver-install-and-permissions.md)、[ADR 0014](adr/0014-gui-driver-install-and-permission-actions.md)、[ADR 0189](adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)）。
`resolve_driver_bundle_path` は `BundleSearchContext::from_env` および内部での `fs::canonicalize` 正規化を経て、環境変数 `VOXID_DRIVER_BUNDLE`、実行ファイル同階層、`.app/Contents/Resources`、および開発ビルド出力先（`target/driver-bundle`、`target/release`、`target/debug`）の順に有効な `Voxid.driver` を探索し、`resolve_voxid_cli_bin_from`、`CliDaemonRestartController`、および `spawn_default_detached_daemon` もシンボリックリンク解決後の同階層 `voxid` を探索する（[ADR 0189](adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)）。
また、起動前警告フォーマッタ（`format_preflight_warning`、`format_preflight_warning_for`、および接頭辞なしの `format_preflight_warning_for_gui`）は全プラットフォームで `sudo` 案内を含まず、非 macOS では `Voxid.driver` も含めない（[ADR 0189](adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)）。
Windows 向けには `WindowsDriverProbe`（`Win32WindowsDriverProbe` / `MockWindowsDriverProbe`）、`collect_status_with_windows_bridge`、`resolve_windows_installer_path`（`VoxidSetup.msi` と `voxid-driver-helper.exe` を探索）、`quote_windows_arg`、`build_windows_elevation_request`、`WindowsElevationLauncher`（本番 `Win32ShellExecuteLauncher` は `ShellExecuteExW("runas")` と `SW_HIDE` を使用）、および `WindowsDriverInstaller` を備える（[ADR 0191](adr/0191-windows-virtual-audio-driver-and-terminal-free-installer.md)）。
macOS では `SystemMicrophonePermissionProvider`（`AVCaptureDevice` FFI）と `SystemAudioPermissionDetector`（`CGPreflightScreenCaptureAccess`）で実 TCC 状態を読み取る。
`voxid::web_trial` モジュールは、実行環境ごとの機能可否 `FeatureAvailability`、48 kHz かつ 128 フレーム専用の `WebAudioBridgeConfig`、ブラウザ試用バナー状態 `BrowserTrialBannerState`、およびゼロアロケーションで 128 フレームを処理する `WorkletMixerProcessor` を提供する（[ADR 0007](adr/0007-wasm-browser-trial-and-wasi-build.md)）。
`voxid::profiler` モジュールは、`profiling` フィーチャー（既定無効）とランタイム有効化フラグの二段階制御による軽量スパン計測（固定長テーブル 256 件、スレッドローカルコールスタック深さ 32 段、事前確保済み SPSC サンプルリング容量 4,096 件）、`CountingAllocator` によるライブメモリ・ピーク・スレッド別確保量およびプロセス RSS の採取、32 バケット対数ブロック時間ヒストグラム（`BlockTimeHistogram` およびヒープ確保なしで 99 パーセンタイル上限を算出する `p99_upper_ns`）、ならびにテキスト表・構造化 JSON・Chrome Trace（`ph: "X"`）出力を提供する（[ADR 0017](adr/0017-embedded-profiler-and-telemetry.md)、[ADR 0024](adr/0024-audio-workgroup-and-rt-scheduling.md)）。
`voxid::rt_workgroup` モジュールは、macOS の `AudioWorkgroup`（`kAudioDevicePropertyIOThreadOSWorkgroup` / `os_workgroup_join`）および `THREAD_TIME_CONSTRAINT_POLICY` フォールバック、Windows の MMCSS（`avrt.dll`・`kernel32.dll` への最小直接 FFI、`MmcssApi` / `Win32MmcssApi` による `WindowsAudioWorkgroup`）、Linux の `RTKit` 段階的エスカレーション（`RtKitClient`、`RLIMIT_RTTIME` ソフトリミット調整、第 1 段階 `MakeThreadRealtime`・第 2 段階 `SCHED_FIFO`・第 3 段階 `MakeThreadHighPriority` による `Standard` フォールバックと `nice` 復帰、および `voxid_pipewire::linux::PipeWireBackend::enter_rt_thread` 接続点）、ならびに WASM 向け `NoopAudioWorkgroup` を `AudioWorkgroup` トレイト（既定実装 `fallback_reason` 付き）と RAII ガード `RtWorkgroupGuard` として抽象化し、権限不足やデバイス未取得時はパニックせず `RtScheduleMode::Standard` へフォールバックした結果を `ProfilerReport::rt_schedule` に記録する（[ADR 0024](adr/0024-audio-workgroup-and-rt-scheduling.md)、[ADR 0184](adr/0184-windows-linux-rt-scheduling-and-ci-acceptance.md)）。

Linux の常駐デーモンは、仮想デバイスまたはヘッドレス構成の `TimerFallback` スレッドを起動するとき、システム D-Bus の RTKit にそのスレッド自身の実時間優先度を求める。
接続と認証、サービスのプロパティ取得、昇格要求には、最初の処理ブロックより前に最大 250 ms の共通期限を使う。
RTKit を利用できないときは、直接の `SCHED_FIFO`、利用可能な RTKit の nice 補助、通常優先度の順に進む。
送信済みの昇格要求が期限切れになった場合は追加の昇格を求めず、音声処理を開始する。
起動診断は対象スレッドのカーネルポリシーと優先度を確認し、取得経路またはフォールバックを記録する。
CPAL と PipeWire が所有するコールバックスレッドは、それぞれのバックエンドが管理する（[ADR 0268](adr/0268-linux-rtkit-system-bus.md)）。

RTKit 経由の実時間要求には、起動元が設定した正の `RLIMIT_RTTIME` ソフト上限と、サービスの `RTTimeUSecMax` 以下の有限のハード上限が要る。
タイマースレッドの RTKit 初期化は、プロセスに設定されている上限を検査するだけで、値を変更しない。
上限は `prlimit --pid <PID> --rttime`、サービスの上限値は `busctl --system get-property org.freedesktop.RealtimeKit1 /org/freedesktop/RealtimeKit1 org.freedesktop.RealtimeKit1 RTTimeUSecMax` で確認する。
サービスで起動する場合は `systemctl --user edit voxid-engine.service` で `[Service]` の `LimitRTTIME=<soft>:<hard>` を設定し、ユーザーサービスを再起動する。
単独起動では `prlimit --rttime=<soft>:<hard> -- voxid --config config.toml run --foreground` を使う。
いずれも単位は µs で、より厳しい継承上限を保つ。
RTKit の許可はシステムの Polkit ポリシーに従う。
`voxid::io` の `run_timer_loop` は、macOS で `MacOsAudioWorkgroup::new(None)`、Linux で `LinuxAudioWorkgroup::new()`、Windows で `WindowsAudioWorkgroup::new()`、それ以外で `NoopAudioWorkgroup::new()` を `RtWorkgroupGuard::enter` へ渡す（[ADR 0184](adr/0184-windows-linux-rt-scheduling-and-ci-acceptance.md)）。
`AudioGraph`、`CompiledAudioGraph`、および `AudioEngineRuntime` はオーディオスレッド上のヒープ確保・解放およびロックを行わずにスパン計測を実行し、ネイティブのローカル IPC は `IpcRequest`（`ProfilerStatus`、`ProfilerControl`、`ProfilerReport`、`ProfilerTrace`）経由で計測制御とレポート取得を受け付ける。

## オーディオエンジンランタイムと制御プレーン

ネイティブ環境では、1 人のユーザーにつき同時に稼働できる `AudioEngineRuntime` を 1 つに制限する（[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md)）。
排他制御にはユーザー単位のランタイムディレクトリ（Linux は `$XDG_RUNTIME_DIR/voxid/`、macOS は `$TMPDIR/voxid-<uid>/`、`VOXID_RUNTIME_DIR` で上書き可能）の `engine.lock` を用い、重複起動時は `EngineError::AlreadyRunning` を返す。
`RuntimeLock::acquire` は、ロックを取った後に、開いたファイルが今も `engine.lock` のパスにあるかを確かめ、違えば開き直す。`engine.lock` は放すときに消えるので、消えたファイルのロックと、作り直されたファイルのロックを、二つのプロセスが同時に持つのを防ぐためである（[root ADR 0242](adr/0242-service-daemon-waits-for-engine-lock.md)）。

デーモンは、起動の段階を実行時ディレクトリの `engine.state` に JSON で書く（[root ADR 0260](adr/0260-wait-for-starting-daemon.md)）。
デーモンは、起動を終えるまで IPC に応答しないので、読む側はこのファイルで、起動中のデーモンと固まったデーモンを見分ける。
項目は、`pid`、プロセスの開始時刻 `process_started`（OS の値のまま）、`phase` の三つである。ロックを取った直後に `starting` を、メインループに入る直前に `ready` を書き、正常に終わるときは、ロックを放す前に消す。書けないときは、警告を標準エラー出力に出して動き続ける。

読む側（`voxid::engine::daemon_phase`）は、次の表を上から順に当てはめる。

| 条件 | 状態（`DaemonPhase`） |
| --- | --- |
| ロックが握られていない | `NotRunning` |
| `engine.state` が無いか、読めないか、ロックを持つプロセスのものでない | `Unknown` |
| `phase` が `ready` | `Ready` |
| `phase` が `starting` で、ファイルの更新から 120 秒（`STARTUP_GRACE`）たっていない | `Starting` |
| 上のどれでもない（更新時刻が今より後のときを含む） | `StartupOverdue` |

ロックを持つプロセスのものとは、`pid` のプロセスの開始時刻が `process_started` と等しく、`engine.lock` の PID を読めるならそれとも等しいことをいう。

稼働中のエンジンは同じディレクトリに Unix ドメインソケット `engine.sock` を開き、12 バイト固定長ヘッダ（`b"VXIP"`、`version: u16 = 1`、`kind: u16`、`payload_len: u32`）付きバイナリフレームで制御要求を受け付ける（[ADR 0166](adr/0166-binary-ipc-and-live-diff-commit.md)）。
ホット経路（`Hello`、`Status`、`LiveCommit`、`Ack`、`RevisionMismatch`）は `std` のリトルエンディアン符号化のみで `serde_json` を呼び出さず、管理系および全設定フォールバック（`CommitConfigFullReq`、`ConfigResp`、`LegacyJsonReq`/`Resp`、`ErrorResp`）は同一ヘッダ内に UTF-8 JSON ペイロードを収める。

試聴は `LegacyJsonReq` の `PreviewPlay { path }`、`PreviewStop { preview_id }`、`PreviewStatus { preview_id }` で頼み、成功の応答はどれも `Preview(PreviewSnapshot)`（`preview_id`、`phase`、`cursor_frames`、`total_frames`、`monitor_audible`、`error`）である（[root ADR 0230](adr/0230-daemon-asset-preview-over-ipc.md)）。
`IPC_PROTOCOL_VERSION` は `1` のままで、これらを知らない古いデーモンは `invalid_request` を返す。
デーモンの `PreviewHost`（`crates/voxid/src/host/preview.rs`）は、試聴を次のように扱う。

- 同時に鳴る試聴はデーモン全体で一つで、後から来た `PreviewPlay` が前の試聴に替わる。`preview_id` は起動時の Unix 時刻（ミリ秒）から 1 ずつ増え、今の試聴のものでない番号の `PreviewStop` と `PreviewStatus` は今の試聴を変えない。
- `PreviewPlay` はファイルに触れずに `phase = Loading` を返す。絶対パスでなければ `preview_invalid_path`、対応しない拡張子なら `preview_unsupported_format` のエラーを返し、今の試聴を変えない。通常のファイルかどうかの確かめとデコードは、専用のスレッドで一つずつ行い、待たせる要求は最新の一つだけとする。読めなければ `Failed` とする。
- 再生は `LoadPreviewClip` で `preview_slot` に送り、`monitor` だけに足す。音声のスレッドが `preview_load_seq` を進めた後に `preview_playing` が偽になれば `Ended` とする。終わるか止まると空のクリップを送り、長いクリップをメモリに残さない。
- 今の試聴に `PreviewPlay` か `PreviewStatus` が 5 秒（`PREVIEW_LEASE`）を超えて来なければ止める。
- `monitor_audible` は、ドライバーが動いていて、`clock_mode` が `TimerFallback` でなく、`monitor_device` が空でないときに真である。偽でも再生は進める。

デッキの再生状態は `LegacyJsonReq` の `PlaybackStatus` で尋ね、応答は `Playback(PlaybackSnapshot)`（`settled`、`bgm_phase`、`bgm_track_id`、`foley_playing`）である（[root ADR 0238](adr/0238-gui-reflects-daemon-playback-state.md)）。
`IPC_PROTOCOL_VERSION` は `1` のままで、これを知らない古いデーモンは `invalid_request` を返す。
「再生中」は、音のデータを持つトラックを音声グラフが読み進めていることをいい、入力のミュートと音量は含めない。
`bgm_phase` と `bgm_track_id` は、次の表の上の行から順に当てはめて決める。

| `BgmDeckProcessor` の状態 | `bgm_phase` | `bgm_track_id` |
| --- | --- | --- |
| フェードアウトの途中 | `FadingOut` | 消えていくトラック |
| 切り替えのフェードの途中で、切り替え先の音のデータが空でない | `Playing` | 切り替え先のトラック |
| 今のスロットが再生中で、音のデータが空でない | `Playing` | 今のトラック |
| そのほか（音のデータが無いときを含む） | `Stopped` | `None` |

BGM を `Fade` で停止すると、そのとき鳴っている音量から、指定した秒数（`0.1` から `10.0` 秒に収める）をかけて 1 サンプルごとに 0 まで下げる（[ADR 0041](adr/0041-bgm-deck-se-queues-and-stream-deck-control.md)）。
切り替えのフェードの途中で停止すると、二曲ともそのときの音量から下げ、`bgm_track_id` は切り替え先のトラックのままにする（[root ADR 0238](adr/0238-gui-reflects-daemon-playback-state.md)）。
フェードアウトの途中でもう一度停止すると、そのときの音量から、指定した秒数でフェードをやり直す。

`foley_playing` は、再生中のフォーリーループの id を設定の順に並べたものである。
音声スレッドは、毎ブロック、デッキの音を作った直後に状態を `DeckPlaybackTelemetry` のアトミックな値へ書き、`AudioEngineRuntime::playback_snapshot()` がそれを読む。
グラフを作り直すときは、再生状態を引き継いだ直後にも書く。
`DeckPlaybackTelemetry` は曲の `id` の並びを持つので、曲の一覧を差し替えるたびに新しいものに替わる（[root ADR 0252](adr/0252-swap-track-lists-without-reopening-audio-devices.md)）。
制御スレッドは、新しい `DeckPlaybackTelemetry` に、残った曲の今の状態と処理済みの指令の数を写してから、読む先をそれに切り替える。音声スレッドが差し替えを処理するまでの間に、再生中の曲を `Stopped` と返さないためである。
`settled` は、`send_command` がキューに積んだデッキの再生の指令（`EngineCommand::is_deck_playback()` が真の `BgmPlay`、`BgmStop`、`BgmSwitch`、`FoleyLoopPlay`）の数と、音声スレッドが処理した数が等しいときに真になる。

ローカル IPC とファイル監視は `ipc` および `fs` フィーチャーに分離しており、`wasm32-unknown-unknown` と `wasm32-wasip2` では `RuntimeMode::WasmInProcess` としてインプロセスで動作する。

オーディオスレッドの `AudioGraph::process_block` は、動的メモリ確保とブロッキングロックを行わずに 6 段階の固定順序で処理する。
第 1 段階で SPSC キュー `EngineCommandQueue`（エンジンでは 1536 件。うち 512 件は、後述の「止める指令の空き」）をドレインし、第 2 段階で入力バッファを取得する。
第 3 段階で非有限値のサニタイズ、有効化、位相反転、ディレイ補正、および変換バイパスフックを適用し、第 4 段階で `SmoothedParam`（時定数 10 ms、48 kHz で 480 サンプル）を用いたミキサー処理を行う。
第 5 段階で出力バスとモニターミックスを書き出し、第 6 段階で `Bs1770MeteringTap` へブロックを供給して 480 フレームごとに `WaveformBucket` を `WaveformRing` へ送る（[ADR 0009](adr/0009-gui-engine-and-metering-integration.md)）。
`EngineCommand` はゲインやミュートに加えて、入力のディレイ補正（`SetInputDelayMs`）、位相反転（`SetInputPhaseInvert`）、モノラル入力チャンネルの L/R ステレオルーティング（`SetInputChannelMode`、[ADR 0077](adr/0077-input-mono-channel-routing-to-stereo.md)）、ソロモード（`SetInputSolo`）、グループの有効化（`SetGroupEnabled`）、グループソロ（`SetGroupSolo`）、ダッキングルールのライブ有効化切替（`SetDuckingRuleEnabled`、[ADR 0080](adr/0080-glitch-free-ducking-toggle.md)）、およびハウリング保護制御（`SetHowlingProtectionMode`、`ResetHowlingGuard`）を受け付ける。
ローカル IPC の `IpcRequest` は設定取得の `GetConfig` と指令転送の `SendCommand` に加え、`SetHowlingProtectionMode` と `ResetHowlingGuard` を備え、外部クライアントからの状態取得とリアルタイム指令を受け付ける。
6 段階ミキサー経路と `CompiledAudioGraph` 経路双方の最終出力段およびモニター段にはゼロアロケーションの `HowlingGuard` を配置し、持続的な狭帯域発振または高エネルギー信号を検出すると `HowlingProtectionMode`（`AutoAttenuate`、`AutoDisable`、`Off`）に従って減衰＋天井クランプまたは `SmoothedParam` ランプによる無音化を行い、`ResetHowlingGuard` または `set_mode` による解除時も `SmoothedParam` を介して滑らかにゲインを復帰させるとともに、`Arc<HowlingGuardTelemetry>` 経由で `AudioEngineStatus` へ状態を通知する（[ADR 0021](adr/0021-howling-detection-and-auto-protection.md)、[ADR 0133](adr/0133-click-free-dsp-node-enable-and-bypass-crossfade.md)）。
また、コンパイル済みグラフ上の DSP ノード（`VoiceConversion`、`VoiceProfile`、`BinauralPanner`、`Reverb`、`VoiceIsolation`、`GainPan`、`Delay`、`Equalizer`、`Compressor`、`Limiter`、`NoiseGate`、`NoiseSuppressor`）および `CompiledDuckingRule` の有効・無効・バイパス切替は、共通の `SmoothedParam` と `crossfade_wet_dry` による 10 ms（48 kHz で 480 サンプル）ランプで遷移し、フェードアウト整定後に内部リングバッファとフィルタ状態をゼロクリアする（[ADR 0133](adr/0133-click-free-dsp-node-enable-and-bypass-crossfade.md)、[ADR 0163](adr/0163-reverb-dsp-node.md)、[ADR 0193](adr/0193-voice-isolation-ns-and-aec-node.md)）。
さらに、起動時・停止時・グラフ差し替え時・グループ遷移時・キャプチャプライミング時のポップおよびクリックノイズを防ぐため、`DirectCallbackProcessor` と `CaptureProducer` は起動時に `SmoothedParam` で 20 ms（48 kHz で 960 サンプル）のフェードインを行い（`AudioGraph` 単体の 1 ブロック決定論的処理は初期減衰なしで維持）、`CompiledStep::Group`（`CompiledNodeGroup`）はメンバーおよびグループのバイパス（`!group.enabled || group.bypass` での入力素通りを含む、[ADR 0104](adr/0104-node-group-off-bypasses-remove-byp-button.md)）遷移を `SmoothedParam` でクロスフェードする。`VoiceConversionProcessor` は `bypass: true -> false` または `enabled: false -> true` 時に `fft_size` サンプルのウォームアップ充填後にランプを開始し、STFT 合成出力へソフトクリップのピークガードを適用する。また、`switch_snapshot` の同一スナップショット no-op、グラフまたはダッキングのみの変更時のストリーム維持 `SwapCompiledGraph`（10 ms フェード付き）、ドライバ `stop()` 前の 10 ms フェードアウト、ならびに `CaptureBridgePool`（`asrc.enabled == true` の実機 ASRC スロット限定）と `MacOsOutputStream` の 512 フレームバースト対応ウォーターマークとプライミング待機後の 10 ms フェードインを実施する（[ADR 0134](adr/0134-startup-master-and-bus-fade-in-ramp.md)、[ADR 0140](adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)）。さらに、`PrimedOutputRingReader::read_interleaved` はプライミング完了後のアンダーラン時に `SharedRing::read_frames` の契約を変更せず、`RING_BOUNDARY_FADE_MS`（`3.0 ms`、`48,000 Hz` で `144` フレーム、`ring_boundary_fade_frames_for_rate` で算出）かけて半余弦フェードアウトし（完了後は厳密な `[0.0, 0.0]`）、復帰時は減衰後フレームから新データへ半余弦フェードインする（[ADR 0188](adr/0188-macos-tap-buffer-metrics-and-output-ring-fade.md)）。

ネイティブの制御スレッドは `config.toml` と適用中スナップショットの更新を 50 ms のデバウンスで監視し、検証に成功した場合のみ設定をホットリロードする。監視するファイルの更新時刻は IPC 要求を適用する直前にも確かめる。ファイルの内容が稼働中の設定と同じか、エンジンの変更を要しない差だけであれば、50 ms を待たずに取り込んで読み直しを予約しない。これにより、GUI が保存した編集の読み直しが、その直後に IPC で届いた編集を取り消すことを防ぐ（[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md)、[ADR 0162](adr/0162-resident-daemon-lifecycle-and-headless-persistence.md)）。起動中に保存された `config.toml` は、起動を終えたと示す前に読み直す。基準にする更新時刻は、起動の初めに設定を読む直前に取る。`GetConfig` には、変わったファイルを 50 ms を待たずに読み直してから答える。GUI がつなぎ直すときに古い設定を受け取り、保存した変更を次の操作で消すことを防ぐためである（[root ADR 0260](adr/0260-wait-for-starting-daemon.md)）。音声の復旧中は、どちらの読み直しも復旧の終わりまで待つ。OBS のシーンが別のスナップショットに替えただけでは、ファイルの保存とみなさず、読み直さない（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md)）。

デーモンは、IPC で受けてまだ `config.toml` に無い編集（未保存の編集）を、読み直しで残す（[root ADR 0241](adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md)）。
読んだファイルの設定をそのまま使わず、`voxid::config_merge::merge_unsaved` で未保存の編集を重ねた結果を適用する。

- 基準は、最後に読んだファイルの設定である。ファイルを取り込むたびに替わる。
- 残すのは、最後に `LiveCommit`、`CommitConfig`、下の値の要求で編集を受けてから 60 秒以内（60 秒ちょうどを含む）の読み直しだけである。60 秒を過ぎたらファイルの設定を使う。保存せずに落ちた GUI の編集が、後の手編集を打ち消さないためである。`SendCommand` で届いた変更は設定に入らないので、残す対象ではない。
- OBS の場面の切り替えと、切断時の `fallback_snapshot` の適用は、未保存の編集として残さない。次の読み直しで、場面の値はファイルの値に戻り、未保存の編集は残る。
- 検証に通らずに捨てた最上位のキーは、診断ログに `hot_reload` の警告として書く。

音量、パン、ミュート、ソロ、位相、遅延、バイパス、グループの音量・有効・ソロ、入出力の ON/OFF、センド（[root ADR 0301](adr/0301-name-changed-values-in-cli-requests.md)）、出力とモニターを変える IPC の要求は、先にファイルを読み直す。
要求の値がファイルにあれば、それで終わる。同じ項目の未保存の編集があれば、その値が残る。
要求の値がファイルに無ければ（ファイルを読めないときも）、値を未保存の編集として設定に入れる。どちらでも、設定とエンジンの値は一致する。
構文エラーや未定義の参照を含む不正な設定が検出された場合は、エラーを報告して直前の有効なエンジン状態を維持する。

## ミキサーとルーティング

`MixerEngine` は、任意の数の入力チャンネルと出力バスを同時に処理するステレオ前提のミキサーである（10 以上の入力および出力を推奨最小数 `MIN_MIXER_CHANNELS` として定める）。
起動時に `EngineSettings` で指定したサンプルレート（既定値 48,000 Hz）、最大ディレイ時間（既定値 500.0 ms）、および最大ブロックフレーム数（既定値 1024）に基づき、必要なバッファを事前確保する。
`MixerEngine::prepare` でスナップショットの検証とバッファ確保を済ませてから `MixerEngine::install` または `MixerEngine::apply_snapshot` で状態を置き換えるため、`MixerEngine::process` は動的メモリ確保とロックを行わずに動作する。

各入力チャンネルは、有効化（`enabled`）とミュート（`muted`）、モノラル/ステレオ入力チャンネルルーティング（`channel_mode`：`Stereo`、`MonoL`、`MonoR`、`MonoSum`、[ADR 0077](adr/0077-input-mono-channel-routing-to-stereo.md)）、位相反転（`phase_invert`）、ディレイ補正（`delay_ms`）、変換ステージ（`ConversionStage`、`conversion_bypass` で素通し可能）、ゲイン（`gain_db`）、線形ステレオバランス定位（`pan`、[ADR 0168](adr/0168-unity-gain-center-pan-balance-law.md)）、およびソロモニター（`SoloMode::Off`、`Pfl`、`Afl`）を持つ。
線形ステレオバランス定位は `pan` を `[-100.0, 100.0]`（`NaN` は `0.0`）にクランプし、中央（`0.0`）で `(1.0, 1.0)`、左端（`-100.0`）で `(1.0, 0.0)`、右端（`+100.0`）で `(0.0, 1.0)` となるように片側チャンネルのみを線形に減衰させる。
ディレイ補正は、`round(delay_ms * sample_rate / 1000.0)` サンプル分の遅延をブロックをまたいで維持する。

DCA グループ（`DcaGroupConfig`）は、メンバー入力を論理的に束ねる制御層であり、折りたたみ状態（`collapsed`）、有効化、ミュート、ソロ、およびグループマスターゲイン（`master_gain_db`）を保持する。
メンバー入力の Post-Fader 実行時ゲインには `input.gain_db + group.master_gain_db` を適用し、入力側の `gain_db` 設定値は変更しない。
入力チャンネルまたは所属する DCA グループが無効またはミュートのとき、その入力は出力バスおよびモニター出力へ無音のみを寄与する。

各入力は、任意の出力バス（`OutputBusConfig`）へセンド量（`level_db`）とタップ位置（`SendTap::PreFader` または `PostFader`）を指定して信号を送れる。
各出力バスはマスターゲイン（`master_gain_db`）、ミュート（`muted`）、モニター切り替え（`monitor`）、および任意の Out グループ所属（`group_id`）を持つ。
`GroupKind::Output` の Out グループは出力チャンネル専用の制御層として `enabled`、`gain_db`、および `monitor` を保持し、所属出力バスの出力ゲインとモニター出力合算へ作用する（[ADR 0089](adr/0089-sidebar-output-channel-groups.md)）。
いずれかの入力または DCA グループでソロが有効なときは、出力バスのルーティングを変えずにソロ対象（入力の PFL はフェーダー前段、入力の AFL およびグループソロはフェーダー後段）を合算してモニター出力へ送る。
ソロがすべて無効なときは、`bus.monitor || group.monitor` が有効な出力バスの出力を合算してモニター出力へ送る（[ADR 0089](adr/0089-sidebar-output-channel-groups.md)）。

ミキサー全体の状態（`version`、`name`、`monitor_device`、入力、DCA グループ、出力バス、およびセンド）は `MixerSnapshot` として保持し、`to_plaintext` と `from_plaintext` により TOML 形式で保存および復元する。
検証時には、入力、DCA グループ、および出力バスの ID 重複、存在しないグループおよびバスへの参照、グループ種別とメンバー方向の不一致、ならびに負または非有限のディレイ値を拒否する（[ADR 0089](adr/0089-sidebar-output-channel-groups.md)）。

## レベルメーターとラウドネスメーター

`LevelMeter` は 48 kHz のステレオ信号のみを受け付け、それ以外のサンプリングレートを指定すると生成時に `MeterError::UnsupportedSampleRate` を返す（[ADR 0006](adr/0006-level-and-loudness-metering.md)）。
計測値は 480 フレーム（10 ms）のバケットごとに一つの `LevelFrame` へまとめ、コールバックのバッファ長が 480 の倍数でないときは余ったフレームを次の呼び出しへ持ち越す。
生成またはリセットからの累計フレーム数でバケット境界を決めるため、同じ信号をどのような長さに分けて `process_frames` に渡しても、出力される `LevelFrame` の列はビット単位で一致する。

各バケットの Peak はチャンネルごとのサンプルの絶対値の最大を線形値で求め、RMS は 480 サンプルの周波数重み付けなしの二乗平均の平方根を線形値で求める。
True Peak は ITU-R BS.1770-4 Annex 2 の 48 係数 4 位相補間 FIR を用いた 4 倍オーバーサンプリングで推定し、チャンネルごとのサンプルピークとも比較して大きいほうの値を `20 log10` で dBTP へ変換する。
クリップはサンプルの絶対値が 1.0 以上または非有限値（NaN、無限大）である場合に検出し、非有限値は DSP 計算へ 0.0 として渡すことで内部状態の破壊を防ぐ。
`LevelFrame::clipped` はそのバケット内のクリップ発生のみを示してラッチせず、`LevelMeter` 自身が持つクリップラッチは `reset_clip` または `reset` を呼ぶまで真を保つ。

ラウドネスは ITU-R BS.1770-4 Table 1 および Table 2 の 48 kHz 用係数を用いた 2 段の K 特性双二次フィルタを適用し、バケットごとの L と R の二乗和をリング配列に記録して計算する。
Momentary ラウドネスは直近 40 バケット（400 ms）、Short-term ラウドネスは直近 300 バケット（3 s）の矩形ウィンドウで平均二乗を求め、`-0.691 + 10 log10(z)` により LUFS へ変換する。
すべての dB 変換（dBFS、dBTP、LUFS）の下限は `METER_FLOOR_DB`（`-120.0` dB）であり、無音を入力しても有限値を返す。

`LevelMeter` の内部状態はすべて固定長配列で構成されており、`process_frames` および `process_interleaved` の実行中にヒープ確保、解放、およびロックを行わない。
`LevelFrame::to_waveform_bucket` および `WaveformBucket::from_level_frame` は、ヒープを確保せずに `LevelFrame` を `WaveformBucket` へ詰め替える。
`LevelFrame::seq` は 0 から始まりバケットごとに 1 ずつ増え、`reset` を呼んでも 0 に戻らない。
加えて波形表示向けに、`LevelMeter::process_frames_with_sub_buckets` は BS.1770-4 ラウドネス計測の 10 ms（480 フレーム）周期およびゼロアロケーションを維持したまま 2 ms（`SUB_BUCKET_FRAMES = 96` フレーム）ごとに `WaveformSubBucket` を発行する（[ADR 0165](adr/0165-high-resolution-waveform-zoom-and-detail.md)）。
`Bs1770MeteringTap` は直近の `LevelFrame` から得た `true_peak_dbtp` と `lufs_momentary` をサブバケットへ引き継ぎ（初回到着前は `METER_FLOOR_DB`）、`BasicWaveformTap` も 2 ms 周期（`sample_rate_hz / 500`）で集約する。

## 仮想音声デバイスバックエンド

仮想音声デバイスバックエンドは、プラットフォーム差異を制御プレーンとリアルタイムデータプレーンに分離して抽象化する（[ADR 0002](adr/0002-virtual-audio-device-backend.md)）。
すべての仮想デバイスはサンプリングレート 48,000 Hz、チャンネル数 2（ステレオ）、サンプル型 `f32` の固定フォーマットのみを受け入れ、それ以外のフォーマット指定は `UnsupportedFormat` エラーで拒否する。

デバイス登録は事前確保された固定容量スロットで管理し、既定の上限は入力 32 個、出力 32 個である。
同一の `DeviceId` の重複追加は `DuplicateDeviceId` を返し、容量上限の超過は `CapacityExceeded` を返す。
無効化されたデバイスは登録一覧に `Disabled` として残り、リアルタイム処理では出力バッファへ無音（`0.0_f32`）を書き込む。
削除されたデバイスは一覧から除かれる。空いたスロットの再利用は、バックエンドの使い方で決まる。macOS と Windows のデーモンでは、下のとおり、記録の無いスロットが尽きてから使う（[root ADR 0288](adr/0288-pin-virtual-device-shared-memory-slots.md)）。

リアルタイムオーディオコールバックでは、ヒープメモリの確保、解放、およびブロッキングロックの取得を行わない。
`SharedRing` は `SharedRingHeader` と `AtomicU32` サンプル配列を用いたロックフリーの単一生産者単一消費者リングバッファであり、容量超過およびデータ不足時は `xrun_count` を増やして安全に処理する。
対向プロセスまたは対向側の停止時は `peer_alive` が偽となり、状態が `Faulted` へ遷移して無音を出力する。

| 実装 | 対象 | 現在の状況 |
| --- | --- | --- |
| `voxid::backend::MemoryAudioBackend` | テストおよび WASI | 実装済みであり、単体テストで不変条件とゼロアロケーションを検証している |
| `voxid::backend::web_audio::WebAudioBackend` | ブラウザ（`wasm32` かつ `web-audio` フィーチャー） | コンパイル可能だが、実ブラウザでの動作は未確認である |
| `voxid-hal-driver` | macOS（`AudioServerPlugIn` の `cdylib`） | ファイルバックド共有メモリ（`0o600` 作成、`O_NOFOLLOW`・`S_ISREG`・実効 UID 検証、`open_existing_file` の `(st_mode & 0o077) == 0` 検証、および `0o077` ビット付き同一 UID 旧ファイルの `unlink` + `0o600` 再作成）および POSIX `shm_open`（親プロセス `umask` を変更しない `create_or_open_private`、macOS では短命の `fork()` 子プロセスに `umask(0)` を隔離した `0o666` 作成・同一 UID 所有かつ `SHM_HEADER_FLAG_WORLD_RW` 未設定セグメントの `shm_unlink` 再作成 + `fstat` 済みサイズ確認付き `ftruncate`、非 macOS Unix では `0o600` 作成、エンジン/CLI 側の `open_existing_owned` と `_coreaudiod` 側の `open_existing` 分離）と `mmap` による `/voxid-shm-v1`（`SHM_PROTOCOL_VERSION = 3`）への自動接続・再接続・`peer_alive == false` 時の失効デバイス除去、`MacOsShmAudioBackend` 経由での `GuiEngineBridge::new` / `voxid run` 同期、`io.rs` における `ShmSlotRegion` 経由の仮想入出力 PCM 接続、`AudioObjectID` 空間分離（プラグイン `1`、入力デバイス `100..=131` / ストリーム `200..=231`、出力デバイス `1000..=1031` / ストリーム `1100..=1131`）、`voxid_hal_plugin_factory` の `CFUUIDRef` ABI（`CFUUIDGetUUIDBytes`）適合・COM UUID 照合・`pid_t` 引数型・40 バイト `AudioServerPlugInHostInterface` C ABI、`kAudioObjectPropertyElementWildcard`・CoreAudio プロパティ応答（Plugin `lmak` / `DRIVER_BUNDLE_ID` 統一 `piid`、Device `hidn` / `ctrl` / クラス限定子対応 `ownd` / 空スコープ `slay` / スコープ統一判定・`saft`・`ltnc` / 可変 `fsiz` (`64..=4096`) / `nsrt`・`sfmt`・`pft ` の `SetPropertyData` / `start_io`・`stop_io` 連動 `goin`、方向別 `will_do_io_operation`、`initialize` 内の同期通知を抑止した初回同期、`HAL_ZERO_TIME_STAMP_PERIOD = 16384` の `mach_absolute_time` ベース `get_zero_time_stamp`）と `PropertiesChanged` 通知、および `scripts/macos/build-driver-bundle.sh` でのアドホックバンドル署名（`codesign --force --deep --sign -` + `--verify --deep --strict`）、ならびに BlackHole・libASPL 準拠のデバイス・プラグインプロパティ（`'akin'`、`'dch2'`、`'srnd'`、`'icon'`、PlugIn `'stdv'`）、`CanBeDefault*`・`SafetyOffset`・`Latency` の Input/Output スコープ制限、および `kAudioHardwareBadObjectError` / `kAudioHardwareUnsupportedOperationError` 応答を実装済みである（[ADR 0009](adr/0009-gui-engine-and-metering-integration.md)、[ADR 0106](adr/0106-sync-virtual-devices-to-macos-hal-driver.md)、[ADR 0113](adr/0113-fix-hal-driver-update-reload-and-coreaudio-properties.md)、[ADR 0115](adr/0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md)、[ADR 0117](adr/0117-macos-shm-umask-permissions-and-recreate.md)、[ADR 0118](adr/0118-fix-hal-plugin-factory-cfuuidref-abi.md)、[ADR 0125](adr/0125-fix-hal-driver-properties-and-virtual-audio-io.md)、[ADR 0131](adr/0131-fix-hal-driver-ishidden-and-coreaudio-abi.md)、[ADR 0152](adr/0152-hal-driver-blackhole-libaspl-compliance.md)、[ADR 0186](adr/0186-harden-shm-ipc-tcc-and-coreaudio-safety.md)） |
| `voxid-pipewire` | Linux（`target_os = "linux"`） | `media_class` を `Input => "Audio/Sink"` および `Output => "Audio/Source"` に是正し、`PipeWireSessionDriver` 境界、`Arc<VirtualRingArena>` 単一真実源（`MemoryAudioBackend` 撤去）、上限 64 件の警告キュー（`AudioBackend::take_warnings`）、`Drop` 時の全ノード削除とロック未保持 `ThreadLoop::stop()`、既存 `SCHED_FIFO` / `SCHED_RR` を保持して `thread_local!` へガードを収める `ensure_pipewire_rt_thread`、および `native-pipewire` フィーチャー（`pipewire 0.9`、`default = []`）配下の `NativePipeWireDriver`（`voxid-pw-loop` 専用スレッド）を実装している（[ADR 0107](adr/0107-sync-virtual-devices-linux-and-windows-ci.md)、[ADR 0121](adr/0121-ci-verify-windows-linux-audio-devices.md)、[ADR 0184](adr/0184-windows-linux-rt-scheduling-and-ci-acceptance.md)、[ADR 0190](adr/0190-linux-pipewire-native-dynamic-virtual-nodes.md)）。`wireplumber`・`pipewire-pulse`・OBS Studio を含む実デスクトップ手動検証は未確認である |
| `voxid::backend::WindowsVirtualAudioBackend` | Windows（`target_os = "windows"`） | `SYSTEM` と現在ユーザー SID のみの明示的 DACL（`build_user_system_sddl`）と `SHM_PROTOCOL_VERSION`（`3`）を適用した Win32 名前付き共有メモリ（`Local\voxid-shm-v1`）、`WindowsShmArena` / `SharedShmArena` 経由の `VirtualShmIo` 接続、`WindowsDriverBridge` IOCTL 契約と `MockWindowsDriverBridge`、切断・バージョン不一致時の無音フォールバック、ドライバ未導入時のインメモリ縮退動作、WASAPI 列挙、および `windows-latest` CI での自動検査を実装済みである（[ADR 0107](adr/0107-sync-virtual-devices-linux-and-windows-ci.md)、[ADR 0121](adr/0121-ci-verify-windows-linux-audio-devices.md)、[ADR 0191](adr/0191-windows-virtual-audio-driver-and-terminal-free-installer.md)）。Phase 2 の WDK カーネルドライバ（`VoxidAudio.sys`）および WiX MSI 構築と、Phase 3 の EV/Attestation 署名および実機検証は未実装である |

macOS の HAL ドライバーは、共有メモリをつなぎ直すとき、音声の処理が使っている間は、古い対応づけを外さない（[root ADR 0293](adr/0293-wait-for-audio-before-unmapping-shared-memory.md)）。
音声の処理は、番地を読む前にスロットごとの処理中の数を 1 増やし、戻るときに 1 減らす。スロットの無い機器では、共有メモリに触れない。
監視スレッドは、番地を空にし、すぐに名前から開き直す。古い対応づけは、すべてのスロットで処理中の数が 0 になったのを一度ずつ見てから外す。確認は、つなぎ直しの直後と、その後の 50 ms ごとに行い、時間が過ぎたことを理由には外さない。
次のつなぎ直しは、直前の対応づけが外れるまで、監視 20 回（1 秒）を限りに待つ。外すのを待つ対応づけは 8 個までで、8 個のときは、一つ外れるまで今の対応づけを使い続け、記録を一度だけ残す。

`AudioEngineRuntime::sync_virtual_device_names_to_backend` は、`attach_virtual_backend` で接続されたバックエンドに対して仮想入出力の追加、削除、名前変更（[ADR 0050](adr/0050-sync-virtual-device-name-to-os.md)）を実行し、失敗時は `backend_warnings` に警告を記録してエンジン動作を継続する（[ADR 0107](adr/0107-sync-virtual-devices-linux-and-windows-ci.md)）。
仮想機器の ON/OFF は、`AudioEngineRuntime::sync_virtual_toggles` が `set_device_enabled` でバックエンドの有効の印に反映する（[root ADR 0290](adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md)）。ON は設定を変えたときにすぐ、OFF は 1 秒後もまだ OFF なら反映する。バスのフェードを切らないためである。デーモンはホストのループで、GUI の中で動くランタイムは GUI のポーリングで、時間が来た OFF を調べる。失敗したら、警告を一度だけ記録し、設定の変更は取り消さずに、5 秒おきに試し直す。OFF にしても、OS から見た機器、名前、スロット、UID は変わらない。

macOS 本番環境の `GuiEngineBridge::startup` は、`runtime_dir` のパス文字列（`$TMPDIR` や `/tmp` 配下であること）による SHM 隔離判定を行わず、常に `MacOsShmAudioBackend::open_default()` でシステム既定の POSIX `/voxid-shm-v1` を開く（[ADR 0145](adr/0145-fix-bridge-shm-isolation-and-io-arena-wiring.md)）。
ファイルベースの隔離 SHM は、`cfg!(test)`、テスト専用コンストラクタ（`GuiEngineBridge::startup_for_test` / `VoxidApp::new_with_config_and_runtime_dir_for_test`）、または環境変数 `VOXID_TEST_SHM_FILE` が明示指定された場合のみ使用する。
`VOXID_TEST_SHM_FILE` にパスが指定された場合はそのパスを `MacOsShmAudioBackend::open_file` で開き、`1` または `true` が指定された場合およびテストビルド時は `runtime_dir/voxid-shm-v1` を開く（未設定または空文字は `open_default()`）。
動作中の Voxid の仮想デバイスを消さないために、既定の `/voxid-shm-v1` を初期化するテストは、環境変数 `VOXID_TEST_DEFAULT_SHM` が `1` のときだけ動き、ほかのときは理由を標準エラー出力に出して終える。CI は、`ci.yml` の `build-and-test` と `release-and-nightly.yml` の `test` でこの変数を設定する。
また、`GuiEngineBridge` は `MacOsShmAudioBackend::shared_arena()` で得た `Arc<ShmArena>` を保持し、起動・バッファサイズ切替・モニタ切替再起動・設定リロードのすべての経路で `PlatformAudioIoDriver::set_virtual_shm_arena` に引き渡す（[ADR 0145](adr/0145-fix-bridge-shm-isolation-and-io-arena-wiring.md)）。
macOS における仮想デバイス共有メモリの既定生成・接続経路は `MacOsShmAudioBackend::open_default` と `voxid-hal-driver` の両方で POSIX `/voxid-shm-v1`（macOS では短命の `fork()` 子プロセスに `umask(0)` を隔離した `0o666` 作成、検査側の `MacOsShmAudioBackend::inspect_named` は実効 UID を検証する `ShmArena::open_existing_owned`、`_coreaudiod` コンテキストの HAL ドライバは `ShmArena::open_existing`）へ統一されており、SIP 保護下の `/Library/Preferences/Audio/Data/voxid-shm-v1` は既定生成先から除外されている（[ADR 0147](adr/0147-unify-macos-shm-default-path-to-posix.md)、[ADR 0148](adr/0148-virtual-device-shm-integration-tests.md)、[ADR 0186](adr/0186-harden-shm-ipc-tcc-and-coreaudio-safety.md)）。
また、明示パスのファイルバックド共有メモリ（`ShmArena::create_or_open_file` / `open_existing_file`）と非 macOS Unix の POSIX 共有メモリ（`ShmArena::create_or_open` / `create_or_open_private`）は `umask` を変更せず `0o600` で作成され、ファイルバックド経路は `O_NOFOLLOW`・`S_ISREG`・実効 UID 検証を強制する（[ADR 0186](adr/0186-harden-shm-ipc-tcc-and-coreaudio-safety.md)）。

Unix のデーモンは、起動のときに共有メモリを次のとおりに選ぶ（[root ADR 0292](adr/0292-keep-ring-positions-across-daemon-starts.md)）。

- 無ければ作り、リングの位置を 0 にする。
- 自分の UID のものでなければ、消さずにエラーにする。
- 使えるなら、位置を戻さずに引き継ぐ。使えるのは、大きさ、`magic`、`SHM_PROTOCOL_VERSION`、権限、全スロットの固定の欄が今の版と合い、仮想出力の残り（`write_pos` から `read_pos` を引いた値）が 0 以上 8,192 以下のときである。引き継ぎは、機器を一覧から外し、仮想入力の `read_pos` を `write_pos` に合わせ、仮想出力の残りの音を 0 に替え、最後に `engine_pid` と `peer_alive` を書く。仮想出力の `read_pos` と仮想入力の `write_pos` は、ドライバーだけが書く。
- 使えなければ、理由を記録し、古い共有メモリの `peer_alive` を偽にして名前を消し、新しく作る。ドライバーは古い方を離れ、名前から開き直す。

`peer_alive` が真で、`engine_pid` が指す別のプロセスが動いていて、利用者とプロセスの名前が自分と同じなら、生きている持ち主がいるとみなす。このときは警告を記録し、版と固定の欄が合えば、位置、サンプル、`engine_pid`、名前の欄に触れずに一緒に使う。合わなければ、消さずにエラーにする。
終了のとき、`engine_pid` が自分でなければ、`peer_alive` と、自分が公開していないスロットの欄を変えない。

macOS と Windows のデーモンは、仮想機器の `id` ごとに共有メモリのスロットを一度だけ決め、再起動の後も同じスロットを使う（[root ADR 0288](adr/0288-pin-virtual-device-shared-memory-slots.md)）。
機器を公開するバックエンドと、音を読み書きする `VirtualShmIo` は、同じ割り当て `VirtualSlotTable` からスロットを引く。このため、ほかの機器を足しても消しても、名前と音は食い違わず、OS から見た UID（`voxid-out-<番号>`、`voxid-in-<番号>`）も変わらない。

設定を適用するとき、消えた `id` の記録に「使っていない」印を付け、戻ってきた `id` の印を外す。次に仮想の入出力を `id` の順に見て、向きごとに次の順でスロットを決める。

1. その `id` の記録のスロット。種類を物理に変えて戻した機器も、消して戻した機器も、元のスロットに戻る。
2. どの `id` の記録も無いスロットのうち、最も小さい番号。
3. 使っていない記録のうち、最も前に外れたもののスロット。その記録は消す。
4. それも無ければ、公開せず、警告を記録する。

- `DeviceId` はスロットの通し番号（入力は 0 から 31、出力は 32 から 63）とする。`MacOsShmAudioBackend` と `WindowsVirtualAudioBackend` は `with_slots_from_device_ids` で、`DeviceId` をそのままスロットの番号とする。向きの範囲の外の番号と、使用中の番号はエラーにする。
- macOS では、ほかのデーモンが同じ共有メモリで公開しているスロットも、使用中とみなす。その機器は公開せず、警告を記録する。
- `VirtualShmIo` は、公開に成功した機器の表 `VirtualSlotMap` にある `id` だけに経路を作る。経路の無い仮想機器は、読みも書きもせず、その数を警告に入れる。バックエンドを開けなかったときは、仮想機器の音を読み書きしない。
- 機器を公開する前に、スロットに残る音を消す。仮想入力では `read_pos` を `write_pos` に合わせ、仮想出力では位置を動かさずに残りの音を 0 に替える。macOS で共有メモリの持ち主がほかのデーモンのときは消さない。

割り当ては、`config.toml` と同じディレクトリの `virtual-slots.toml` に保つ。デーモンがバックエンドをつなぐ前に読み、割り当てが変わったら、音声機器を開き直した後に書く。

| ファイル | 扱い |
| --- | --- |
| 無い | `id` の順に先頭から割り当てる |
| 権限などの I/O エラーで読めない | 警告を記録し、`id` の順に割り当てる。ファイルは動かさず、書き換えない |
| TOML や記録の形として読めない、`version` が無いか整数でない | 警告を記録し、`virtual-slots.toml.invalid` に名前を変えて残す。その後は、無いときと同じ。名前を変えられなければ、動いている間は書かない |
| `version` が 1 でない整数 | 警告を記録し、`id` の順に割り当てる。ファイルは書き換えない |
| 番号が範囲の外の記録、`id` か番号が前の記録と重なる記録 | その記録を捨てて警告を記録する |
| 書けない | 警告を記録して音声を続け、動いている間は割り当てを保つ。次に割り当てが変わったときに、もう一度書く |

GUI の中で動く Windows のランタイムは、このファイルを読むだけで、書かない。Linux は読まず、書かない。

仮想機器のリングに残る古い音は、位置を動かさずに無音に替える（[root ADR 0290](adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md)）。遅れ（最大 8,192 フレーム、約 171 ms）と、不足の起きる時刻は変わらない。`read_pos` は読む側だけが、`write_pos` は書く側だけが動かす。

- 仮想入力では、経路を作った時と、OFF から ON に変えた時より前に書かれた音を、同じ速さで読み、グラフには無音を渡す。
- 仮想出力では、有効の印が偽の間、デーモンもリングに書かない。このため、OFF の間に遅れは増えない。
- 仮想出力の `read_pos` が 200 ms（9,600 フレーム）動かず、リングが満ちていれば、その時に残っていた音を、音声コールバックが古い方から 0 で上書きする。1 回のコールバックで上書きするのは、仮想出力 1 つにつき、そのコールバックのフレーム数までである。上書きの直前に `read_pos` を読み、それより前には書かない。
- Linux では、読む側もデーモンの中にある。仮想出力のストリームが 200 ms 以上呼ばれなかった後は、その時に残っていた音を、読みながら無音に替える。

また、Linux では `voxid::backend::VirtualRingArena`（入力 32 スロットと出力 32 スロット、各 4,096 フレーム）と `VirtualRingIo`（[ADR 0187](adr/0187-fix-remaining-engine-io-and-bridge-state-bugs.md) 準拠の事前解決ルート、無効化・故障時の読み書きと `xrun_count` 加算回避（仮想出力はスロットの状態で判定する。[root ADR 0290](adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md)）、`reset_generation` 検知）により、`AudioEngineRuntime::virtual_backend_device_ids()` と `DeviceId` ベースの固定スロット対応で音声をロックフリーに交換する（[ADR 0190](adr/0190-linux-pipewire-native-dynamic-virtual-nodes.md)）。
`GuiEngineBridge::startup` および `voxid-cli` の `prepare_daemon_io_driver` は `io_driver` 起動前に `PipeWireBackend::virtual_ring_arena()` と `virtual_backend_device_ids()` を接続し、設定再読込・バッファサイズ変更・構造変更・モニタ障害復旧再起動の全経路で再接続する（[ADR 0190](adr/0190-linux-pipewire-native-dynamic-virtual-nodes.md)）。

環境と時間に依存するテストは、次の規則で書く（[root ADR 0258](adr/0258-align-nightly-tests-with-ci-and-report-failures.md)）。

- 待つときは、起きるはずのことを条件にする。時間の上限は、止まったことを見つけるためだけに置く。
- 上限に達したら、待っていた条件と `last_error` などの状態を示して落とす。
- 経過時間の上限を確かめるのは、時間そのものが ADR の条件であるときだけにする。
- テストを有効にする条件（`cfg`）は、使う API の条件に合わせ、それより狭めない。

GUI のテストがデーモンを起動する `TestDaemon::start` は、Unix で、`engine.sock` のパスが macOS の上限の 103 バイトを超えるときに panic する。
一時ディレクトリは、どの OS でも macOS の長さの 49 バイトとして数えるので、macOS で長すぎるパスは Linux の CI でも失敗する。
このデーモンは、macOS のシステム音声とアプリケーションの入力を開かず、無音にする（`DaemonRunOptions::process_taps`）。許可に答える人がいない GitHub のランナーでは、開く処理が数分戻らず、デーモンが応答しないためである。

## 設定ファイル

設定はプレーンテキストの TOML で保存する。
メイン設定ファイルは `config.toml` であり、スナップショットは `config.toml` と同じディレクトリの `snapshots/<id>.toml` に置く。
プロファイルのパスは `profiles/<id>.toml` であり、声変換プロファイル（[ADR 0038](adr/0038-voice-conversion-engine-and-profile-management.md)、[ADR 0085](adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)）とビルトイン声変換プリセット `BuiltInVoicePreset::MoeVoice`（`moe-voice`、表示名「萌え声」、[ADR 0069](adr/0069-voice-profile-moe-preset.md)、[ADR 0085](adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)、[ADR 0138](adr/0138-boost-moe-voice-preset-strength.md)）、`BuiltInVoicePreset::IkemenVoice`（`ikemen-voice`、表示名「イケボ」、[ADR 0083](adr/0083-voice-profile-ikemen-preset.md)）、および `BuiltInVoicePreset::IkemenSampled`（`ikemen-sampled`、表示名「イケボ (男声化)」、[ADR 0083](adr/0083-voice-profile-ikemen-preset.md)）を管理する。`VoiceConversionParams` は `pitch_semitones`（`[-12.0, 12.0]` st）、`formant_shift_st`（`[-12.0, 12.0]` st）、`stereo_width_pct`（`[0.0, 200.0]` %）、`mix_pct`（`[0.0, 100.0]` %）に加え、旧 4 フィールド TOML との後方互換を保つ `breathiness_pct`（`[0.0, 100.0]` %、既定 `0.0`）、`spectral_tilt_db`（`[-6.0, 6.0]` dB、既定 `0.0`）、および `latency_mode`（`VoiceConversionLatencyMode::Standard` / `LowLatency`、既定 `Standard`、[ADR 0123](adr/0123-fix-buf-512-crackling-and-low-latency.md)）を持ち、`MoeVoice` の初期値は `pitch_semitones = 8.5`、`formant_shift_st = 5.5`、`breathiness_pct = 18.0`、`spectral_tilt_db = 3.0` である。
`<id>` に使える文字は英数字、`-`、`_`、`.` であり、先頭の `.` は使えない。

`config.toml` のルートは次のキーを持つ。

| キー | 型 | 内容 |
| --- | --- | --- |
| `schema_version` | 整数 | 設定の形式の版。`1` だけを受けつける |
| `audio` | テーブル | `sample_rate`（Hz）、`buffer_frames`（`64..=4096` の 2 の累乗値、既定 `256`、[ADR 0023](adr/0023-hardware-buffer-size-and-latency-metrics.md)）、および `capture_block_policy`（`"match_output"` 既定 / `"decoupled128"`、省略時は `"match_output"`、[ADR 0188](adr/0188-macos-tap-buffer-metrics-and-output-ring-fade.md)、[ADR 0203](adr/0203-capture-xrun-isolation-block-policy-and-startup-priming.md)） |
| `active_snapshot` | 文字列（省略可） | 最後に適用したスナップショットの `id` |
| `active_profile` | 文字列（省略可） | 選択中のプロファイルの `id` |
| `inputs` | テーブルの配列 | 入力デバイス（`id`、`name`、`enabled`、`driver_device`、`gain_db`、`pan`、`mute`、`solo` は `off` か `pfl` か `afl`、`phase_invert`、`delay_ms`、`bypass`、`channel_mode` は `stereo` / `mono_l` / `mono_r` / `mono_sum` で省略時 `stereo`） |
| `outputs` | テーブルの配列 | 出力デバイス（`id`、`name`、`enabled`、`driver_device`、`gain_db`、`mute`） |
| `groups` | テーブルの配列 | チャンネルグループ（`id`、`name`、`kind` は `dca` か `link`、`member_ids`、`enabled`、`gain_db`、`mute`、`solo`） |
| `sends` | テーブルの配列 | 入力から出力へのセンド（`input_id`、`output_id`、`level_db`、`tap` は `pre_fader` か `post_fader`、`enabled`） |
| `howling_guard` | テーブル（省略可） | ハウリング検出および自動保護（`mode`、`threshold_dbfs`、`sustain_ms`、`attenuation_db`、`safety_ceiling_dbfs`、[ADR 0021](adr/0021-howling-detection-and-auto-protection.md)） |
| `recording` | テーブル（省略可） | 録音設定（`output_dir` と `target`、`MonitorOutput` / `Input` / `OutputBus`、[ADR 0026](adr/0026-audio-recording-and-output-directory.md)） |

設定ファイルを読み込むときと書き出すときは、設定を検証する。
検証は次の条件を確かめ、満たさない設定をエラーとする。

- `schema_version` が `1` である。
- `inputs`、`outputs`、`groups` の各要素の `id` が空文字列ではなく、それぞれの配列の中で一意である。
- `sends` の `input_id` が `inputs` に、`output_id` が `outputs` に存在する。
- `groups` の `member_ids` の各要素が、`inputs` または `outputs` に存在する。
- `pan` が有限かつ `-1.0` から `1.0` の範囲にあり、`delay_ms` が有限かつ `0.0` から `500.0` の範囲にある。
- `gain_db` と `level_db` がすべて有限値である。
- `howling_guard` の各パラメータが許容範囲内（`threshold_dbfs` は `-60.0..=0.0`、`sustain_ms` は `10..=5000`、`attenuation_db` は `-60.0..=0.0`、`safety_ceiling_dbfs` は `-24.0..=0.0`）である。

`id` の一意性は配列ごとに確かめるため、入力と出力は同じ `id` を持ってよい。

スナップショットファイルは、`schema_version`、`id`、`name` と、`config.toml` と同じ形の `inputs`、`outputs`、`groups`、`sends` を持つ。
スナップショットファイルにも同じ検証を行い、加えて `id` が空文字列ではなくファイル名の `<id>` と一致することを確かめる。

シリアライズの結果は、同じ論理状態から常にバイト単位で同じ文字列になる。
これは、書き出す前に `inputs`、`outputs`、`groups` を `id` の昇順に、`member_ids` を昇順に、`sends` を `input_id` と `output_id` の昇順に並べるためである。
したがって、読み込んだ設定の配列の順序は、書き出した後に `id` の順序へ変わる。

設定ファイルは、同じディレクトリの一時ファイルへ書き込み、ディスクへ同期した後にリネームして置き換える。
このため、書き込みの途中で処理が止まっても、元の `config.toml` が壊れた内容で残ることはない。

ファイルの音源は入力ではなく、`[bgm_deck]` と `[foley_loops]` の `tracks`（`id`、`name`、`path`）、および `se_buttons` に置き、それぞれ `BgmDeck`、`FoleyLoops`、`SeQueue` の入力から鳴る（[root ADR 0223](adr/0223-bgm-and-se-assets-play-through-deck-inputs.md)）。
`BgmDeck` と `FoleyLoops` の入力は、それぞれ 1 件までしか置けず、`LoopAudio` または `OneShotAudio` の入力が残る構成は検証が拒む。
これらの種別を持つ古い `config.toml`、設定プロファイル、およびスナップショットは、読み込むときに `migrate_file_audio_inputs` がメモリ上で新しい形へ移す。
移行では、BGM ロールの入力をまとめて 1 件の `BgmDeck` 入力に、フォーリーロールの入力をまとめて 1 件の `FoleyLoops` 入力に、`OneShotAudio` の入力を有効な SE キューのパッドに変え、元の入力のセンド、グループの所属、およびグラフの参照を移し先の入力へ付け替える。
同じ出力へのセンドが重なるときは、`active_track_id` の入力（無いときは並び順で最初の入力）の値を残す。
`save_config` は、移行の要る内容のファイルを初めて上書きする前に、元のテキストを同じディレクトリの `config.toml.pre-adr0223.bak` へ書き出し、すでにあるときは書き出さない。
GUI は、移した件数を一度だけ通知し、移した構成を 5 秒の遅延保存で `config.toml` に書く。

## CLI

CLI バイナリ `voxid` は、`voxid [--config <PATH>] <COMMAND>` の形で呼び出す。
設定ファイルのパスは `--config`（短縮形 `-c`）、環境変数 `VOXID_CONFIG`、カレントディレクトリの `config.toml` の順に決まる。
`--config` はサブコマンドより前に置く。

| コマンド | 振る舞い |
| --- | --- |
| `voxid status` | 設定ファイルのパス、`schema_version`、音声設定、選択中のスナップショットとプロファイル、各配列の件数、およびデバイスの一覧を表示する。デーモンが動いていれば、音声の状態を `audio_state` に出す（[root ADR 0289](adr/0289-rebuild-audio-after-lost-recovery.md)）。Windows では `audio_state` を出さない |
| `voxid devices list [--kind input\|output]` | デバイスを 1 行に 1 件ずつ、種類、`id`、有効か無効か、ゲイン、名前のタブ区切りで表示する |
| `voxid devices discover [--json]` | OS 上の物理入出力デバイス（`NativeAudioSourceCatalog::snapshot()`）と仮想オーディオバックエンド状態を表示する。macOS では `MacOsShmAudioBackend::inspect_default` / `inspect_file` により SHM を初期化・`peer_alive` 変更せず非破壊 read-only で検査し、バンドル導入確認と SHM ヘッダ/`peer_alive` 有効性で `driver_attached` を判定する（`--json` で JSON 出力、[ADR 0121](adr/0121-ci-verify-windows-linux-audio-devices.md)、[ADR 0146](adr/0146-readonly-shm-discovery-for-cli.md)） |
| `voxid devices add --kind input\|output --id <ID> [--name <NAME>]` | 中立のパラメータを持つ有効なデバイスを追加する。`--name` を省くと `id` を名前に使う |
| `voxid devices remove --id <ID> [--kind input\|output]` | デバイスを削除し、そのデバイスを参照するセンドとグループのメンバーも削除する |
| `voxid devices enable --id <ID> [--kind input\|output]` | デバイスを有効にする |
| `voxid devices disable --id <ID> [--kind input\|output]` | デバイスを無効にする |
| `voxid devices gain --id <ID> --db <DB> [--kind input\|output]` | デバイスのゲインを dB で設定する。有限の値だけを受けつける |
| `voxid devices pan --id <ID> [--kind input\|output] --value <PAN>` | 入力デバイスのステレオ定位を `-1.0` から `1.0` の範囲で設定する。出力デバイスを指定するとエラーになる |
| `voxid devices mute --id <ID> [--kind input\|output]` | デバイスをミュートする |
| `voxid devices unmute --id <ID> [--kind input\|output]` | デバイスのミュートを解除する |
| `voxid devices solo --id <ID> [--kind input\|output] <off\|pfl\|afl>` | 入力デバイスのソロモニター方式を設定する。出力デバイスを指定するとエラーになる |
| `voxid devices phase --id <ID> [--kind input\|output] <on\|off>` | 入力デバイスの位相反転を切り替える。出力デバイスを指定するとエラーになる |
| `voxid devices delay --id <ID> [--kind input\|output] --ms <MS>` | 入力デバイスのディレイ補正を `0.0` から `500.0` ms の範囲で設定する。出力デバイスを指定するとエラーになる |
| `voxid devices bypass --id <ID> [--kind input\|output] <on\|off>` | 入力デバイスの変換バイパスを切り替える。出力デバイスを指定するとエラーになる |
| `voxid group list` | 設定されているチャンネルグループの一覧を表示する |
| `voxid group create --id <ID> [--name <NAME>] [--kind <dca\|link>]` | 新しいチャンネルグループを作成する |
| `voxid group delete --id <ID>` | チャンネルグループを削除する |
| `voxid group add-member --id <ID> --member <DEVICE_ID>` | チャンネルグループにデバイスを追加する |
| `voxid group remove-member --id <ID> --member <DEVICE_ID>` | チャンネルグループからデバイスを外す |
| `voxid group enable --id <ID>` | チャンネルグループを有効にする |
| `voxid group disable --id <ID>` | チャンネルグループを無効にする |
| `voxid group gain --id <ID> --db <DB>` | チャンネルグループのマスターゲインを dB で設定する |
| `voxid group solo --id <ID> <on\|off>` | チャンネルグループのソロを切り替える |
| `voxid send list [--input <ID>] [--output <ID>]` | 設定されているセンドの一覧を表示する |
| `voxid send set --input <ID> --output <ID> --db <DB> [--tap <pre\|post>]` | 入力から出力バスへのセンドを作成または更新する。`--tap` を省くと既存更新では元の値を維持し、新規作成では `post_fader` を使う |
| `voxid send remove --input <ID> --output <ID>` | 入力と出力バスの間のセンドを削除する |
| `voxid bus gain --id <ID> --db <DB>` | 出力バスのマスターゲインを dB で設定する |
| `voxid bus mute --id <ID>` | 出力バスをミュートする |
| `voxid bus unmute --id <ID>` | 出力バスのミュートを解除する |
| `voxid bus monitor --id <ID> <on\|off>` | 指定した出力バスのモニター聴取を切り替え、`config.toml` の保存と稼働中エンジンへの反映を行う |
| `voxid snapshot list` | 保存されているスナップショットの一覧を表示する |
| `voxid snapshot save <ID> [--name <NAME>]` | 現在のミキサー状態を `snapshots/<ID>.toml` へ保存する |
| `voxid snapshot apply <ID>` | `snapshots/<ID>.toml` を読み、`inputs`、`outputs`、`groups`、`sends` を置き換えて `active_snapshot` を `<ID>` にする |
| `voxid monitor set <DEVICE>` | 物理モニター出力先デバイスを設定して `config.toml` へ保存し、稼働中エンジンへ即時反映する |
| `voxid monitor clear` | 物理モニター出力先デバイスの設定を解除し、稼働中エンジンへ即時反映する |
| `voxid run [--foreground] [--wait-for-lock]` | 起動前にドライバ互換性とマイク権限を検査し、警告があれば標準エラー出力へ `voxid: warning:` 行を出しつつ、設定ファイルを読み込んで単一インスタンスロックとローカル IPC サーバーを伴うヘッドレス実行ループを開始する（[ADR 0009](adr/0009-gui-engine-and-metering-integration.md)）。設定ファイル不在時は自動作成せずエラーで終了する（[root ADR 0218](adr/0218-bootstrap-default-config-on-clean-install.md)）。`SIGINT`、`SIGTERM`、`SIGHUP` または IPC の停止要求を受けると終了コード 0 で終了する。`--wait-for-lock` を付けると、ほかのエンジンが動いている間は失敗せずに待つ（[root ADR 0242](adr/0242-service-daemon-waits-for-engine-lock.md)） |
| `voxid driver status [--format <text\|json>]` | ドライバの導入状態、共有メモリプロトコルの互換性、およびマイク権限の状態を読み取り専用で表示する |
| `voxid driver install --bundle <PATH> [--force] [--dry-run] [--no-restart]` | macOS の HAL ドライババンドルを検証して配置し、`coreaudiod` を再起動する。同じドライバーが導入済みで読み込み済みなら、何も変えず終了コード 0 で終了する。`--force` を付けると、同じドライバーでも配置と再起動を行う。プロトコル不一致時は終了コード 76、権限不足時は終了コード 77 で終了する（[root ADR 0248](adr/0248-skip-reinstalling-identical-hal-driver.md)） |
| `voxid driver uninstall [--dry-run] [--no-restart]` | macOS の HAL ドライババンドルを削除する。未導入のときは何も変更せず終了コード 0 で終了する |
| `voxid service status` | Linux の systemd ユーザーユニットファイルの有無と内容の一致を表示する |
| `voxid service install [--dry-run]` | Linux の systemd ユーザーユニットファイルを書き出して `systemctl --user daemon-reload` を実行する |
| `voxid service uninstall [--dry-run]` | Linux の systemd ユーザーユニットファイルを削除して `systemctl --user daemon-reload` を実行する |
| `voxid perf <status\|enable\|disable\|reset\|report\|bench>` | 組み込みプロファイラの状態確認・有効化制御・ホットスポット出力（`text`、`json`、`chrome-trace`、および `--snapshot` による `docs/benchmarks/` 保存）・`MemoryAudioBackend` オフラインベンチマークを実行する（[ADR 0017](adr/0017-embedded-profiler-and-telemetry.md)） |
| `voxid profile presets` | 利用可能なビルトイン声変換プリセット（`moe-voice`、`ikemen-voice`、`ikemen-sampled`）の ID・表示名・モード・初期パラメータ（`breath`、`tilt`、設定時は `target_f0` を含む）を表示する（[ADR 0069](adr/0069-voice-profile-moe-preset.md)、[ADR 0083](adr/0083-voice-profile-ikemen-preset.md)、[ADR 0085](adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)） |
| `voxid profile create [<ID>] [--name <NAME>] [--mode <MODE>] [--preset <PRESET>]` | 新規声プロファイルを作成し、`--preset` 指定時はビルトインプリセットの初期値（`ID` 省略時はプリセット ID）で保存する（[ADR 0038](adr/0038-voice-conversion-engine-and-profile-management.md)、[ADR 0069](adr/0069-voice-profile-moe-preset.md)、[ADR 0083](adr/0083-voice-profile-ikemen-preset.md)） |
| `voxid profile set <ID> [--mode <MODE>] [--pitch <ST>] [--formant <ST>] [--width <PCT>] [--mix <PCT>] [--breathiness <PCT>] [--tilt <DB>]` | プロファイルのチューニングモードおよび声変換パラメータ（`--breathiness` と `--tilt` を含む）を更新し、アクティブプロファイル時は実行中エンジンへ同期する（[ADR 0038](adr/0038-voice-conversion-engine-and-profile-management.md)、[ADR 0085](adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)） |

設定ファイルが存在しないとき、`run`・`engine serve`・`daemon start` 以外のコマンドはメモリ上で既定の設定を使い、起動・登録・読み取り経路で `config.toml` を自動作成しない（[root ADR 0218](adr/0218-bootstrap-default-config-on-clean-install.md)）。
既定の設定は、`schema_version = 1`、`sample_rate = 48000`、`buffer_frames = 256`、`capture_block_policy = "match_output"` を持ち、デバイスを持たない。
設定を変えるコマンドは、成功したときだけ（必要なら親ディレクトリを作成して）設定ファイルを書き出し、ファイルが無ければ作る。
`run`、`engine serve`、および `daemon start` は、設定ファイルが存在しないときにファイルを作らず非ゼロ終了する。ただし `run` と `engine serve` に `--allow-missing-config` を付けたときは、メモリ上の `VoxidConfig::default().normalized()` で起動し、ファイルは作らない。この指定は `voxid-gui` の自動起動と `daemon restart --allow-missing-config` だけが渡し、サービスの定義（`LaunchAgent`、`systemd --user`、Windows のタスク）は渡さない。後でファイルが作られたときは、ホットリロードの経路で読む（[root ADR 0226](adr/0226-gui-always-attaches-to-daemon.md)）。`daemon install` はサービス定義を配置するが、設定ファイル不在時は即時起動（`launchctl bootstrap` や `systemctl --user enable --now`）を省略する。
`run --wait-for-lock` は、ほかのプロセスが `engine.lock` を持っていると、標準エラー出力へ `voxid: audio engine is already running; waiting for it to exit` を一度だけ出し、1 秒おきにロックを試す。待つ間は、エンジンの端点、`daemon.log`、共有メモリ、音声デバイスを開かない。停止のシグナルを受けると終了コード 0 で終わる。ロックを取れたら、その時点の `config.toml` を読んで起動する。サービスの定義だけがこの指定を渡し、`voxid-gui` の自動起動と `daemon start` のデタッチした起動は渡さない（[root ADR 0242](adr/0242-service-daemon-waits-for-engine-lock.md)）。

設定を変えるコマンドは、失敗したときに設定ファイルを変更しない。
稼働中のエンジンへローカル IPC で同期した際にエンジンがエラーを返した場合は、`config.toml` を呼び出し前の内容へ戻してから終了コード 1 で終了する（[ADR 0010](adr/0010-cli-mixer-group-send-commands.md)）。
失敗する例は、存在しない `id` の指定、重複する `id` の追加、存在しないスナップショットの指定、および検証に通らない結果である。
入力と出力が同じ `id` を持つときは、`--kind` を指定しないとエラーになる。
エラーのとき、CLI は標準エラーへ `voxid: error:` で始まるメッセージを出し、終了コード 1 で終了する。
引数の誤りのときは、`clap` の規約に従い終了コード 2 で終了する。

`voxid --help`、`voxid devices --help`、`voxid group --help`、`voxid send --help`、`voxid bus --help`、および `voxid snapshot --help` のヘルプの文面は、[ADR 0001](adr/0001-crate-layout-cli-and-plaintext-config.md)、[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md)、および [ADR 0010](adr/0010-cli-mixer-group-send-commands.md) の定義と一致する。
`voxid devices add` は `--kind` で `bgm_deck` および `foley_loops` を受け付け、対応するデッキの入力を足す（[root ADR 0223](adr/0223-bgm-and-se-assets-play-through-deck-inputs.md)）。
`voxid bgm add-track --file <PATH> [--name <NAME>]` と `voxid foley add --file <PATH> [--name <NAME>]` は、ファイルのパスを絶対パスにしてトラックを足し、対応するデッキの入力が無ければ足したうえで、足したトラックの `id` を標準出力に書く。
`voxid bgm remove-track <TRACK_ID>` と `voxid foley remove <TRACK_ID>` はトラックを消し、`voxid foley play <TRACK_ID> <on|off>` は稼働中のエンジンへフォーリーループの再生と停止を送る。
有効な `BgmDeck` 入力が無い構成では、GUI、CLI、IPC、および Local Bridge からの BGM の再生操作はエラーを返し、フォーリーループの再生も有効な `FoleyLoops` 入力が無ければエラーを返す（[root ADR 0223](adr/0223-bgm-and-se-assets-play-through-deck-inputs.md)）。
`voxid run --help` と `voxid monitor --help` のヘルプの文面は、[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md) の定義と一致する。
`voxid driver` と `voxid service` のサブコマンド群およびヘルプの文面は、[ADR 0008](adr/0008-native-driver-install-and-permissions.md) に従う。ただし、`voxid driver install` のヘルプの文面は [root ADR 0248](adr/0248-skip-reinstalling-identical-hal-driver.md) に従う。
`voxid driver install` と `voxid driver uninstall` は自ら権限を昇格せず、行う手順があるのに実効ユーザー ID が 0 でないときは終了コード 77 で終了し、人が実行する `sudo` コマンドを標準エラー出力に示す。行う手順が無いときは、権限によらず終了コード 0 で終了する。
`--dry-run` を付けたときはファイルを変更せず、計画された手順を表示して終了コード 0 で終了する。

`voxid driver install` は、導入済みのバンドルと `--bundle` のバンドルを比べ、次の表のとおりに動作を選ぶ（[root ADR 0248](adr/0248-skip-reinstalling-identical-hal-driver.md)）。

| 導入済みのバンドル | `coreaudiod` の読み込み | `--force` | 動作 |
| --- | --- | --- | --- |
| 無い、または違う | 問わない | 問わない | 置き換えて `coreaudiod` を再起動する |
| 同じ | 済んでいる | 無し | 何もしない |
| 同じ | 済んでいない | 無し | `coreaudiod` だけを再起動する |
| 同じ | 問わない | 有り | 置き換えて `coreaudiod` を再起動する |

二つのバンドルは、相対パスの集合と全ファイルのバイト列が等しく、導入済みのバンドルの所有者とモードが配置のときの値と等しいときに、同じとみなす。
ただし、主実行ファイル（`CFBundleExecutable` が指すファイル）だけが違うときは、両方が `codesign --verify --strict` に通り、CDHash が等しければ同じとみなす。
通常のファイルとディレクトリのほかのもの（シンボリックリンクなど）があるときと、比べる途中で失敗したときは、違うとみなす。
`coreaudiod` の読み込みは、最も早い `coreaudiod` の開始時刻が、導入済みのバンドルの全項目の ctime より後のときと、`coreaudiod` が動いていないときに、済んでいるとみなす。
時刻が等しいときと、時刻を取れないときは、済んでいないとみなす。
`--no-restart` は、どの動作からも再起動を除く。

`killall coreaudiod` による再起動を伴うときは、再起動前に OS の既定入力・既定出力・既定システム出力デバイスの `DeviceUID` を保存し、再起動後に最大 5 秒間（100 ms 間隔で 50 回）再列挙を待機して残存しているデバイスを元の既定先へ復元する（[ADR 0115](adr/0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md)）。
`voxid perf` サブコマンド群は、[ADR 0017](adr/0017-embedded-profiler-and-telemetry.md) および [ADR 0024](adr/0024-audio-workgroup-and-rt-scheduling.md) に従い `status`、`enable`、`disable`、`reset`、`report`、および `bench` を提供し、`--format text|json|chrome-trace`、`--top <N>`、`--out <PATH>`、および `--snapshot` を受け付け、テキスト出力と JSON 出力に `p99_upper_ns` と `rt_schedule` を含める。

`voxid record` サブコマンド群は、[ADR 0026](adr/0026-audio-recording-and-output-directory.md) に従い `start [--target <monitor|input:<id>|bus:<id>>]`、`stop`、および `dir [<PATH> | --reset]` を提供し、32-bit IEEE float WAV（`format_tag = 3`、2 チャンネル、48,000 Hz）での録音開始・停止と保存先ディレクトリの参照・変更・既定復帰を行う。また、`voxid status` は `recording_active`、`recording_elapsed_ms`、および `recording_output_dir` を出力する。
録音ファイルのパスや録音エラーがあるときは、それぞれ `recording_output_path` と `recording_error` を出力する。

`voxid record repair [--write] <FILE>...` は、異常終了で長さが実際より短く記録された録音を直す（[root ADR 0233](adr/0233-crash-safe-recording-wav-header.md)）。
既定では診断だけを 1 ファイル 1 行で表示し、`--write` を付けたときだけヘッダーの `RIFF` と `data` のサイズ欄を書き直す。サンプルとファイルの長さは変えない。
対象は、先頭の 44 バイトが voxid の書くヘッダーと一致し、その後ろにサイズ欄より長い完全なフレームがある通常のファイルに限る。末尾の 8 バイトに満たない端数は、サイズに含めずに残す。
長さが正しいファイルは `ok` と表示する。デーモンに問い合わせできるときは、録音中のファイルを拒む。録音中かどうかは、相対パス、シンボリックリンク、ハードリンクの違いを解決し、同じファイルかで判定する。デーモンが相対パスを返したときは、ファイル名が同じなら録音中とみなす。
対象外、録音中、読み書きの失敗のどれかが 1 つでもあれば、残りのファイルを処理した後に終了コード 1 で終える。
Windows の CLI はデーモンの状態を問い合わせないので、この検査を省く。

## GUI

`voxid-gui` は、GPUI を用いた 3 ペイン構成のデスクトップアプリケーション骨格、縦並び 2D 波形ビュー、および `GuiEngineBridge` によるエンジン統合を実装する（[ADR 0004](adr/0004-gpui-shell-and-2d-waveform-view.md)、[ADR 0009](adr/0009-gui-engine-and-metering-integration.md)）。
起動時は `--config`（または `-c`）、環境変数 `VOXID_CONFIG`、カレントディレクトリの `config.toml`、OS 標準ユーザー設定ディレクトリの順に設定を解決して読み込み、どの OS でもエンジンの端点が応答すれば `RuntimeMode::AttachedClient` で接続し、未応答で `engine.lock` が他のプロセスに握られていなければ `voxid run --foreground` をデタッチした子プロセス（Unix は `setsid`、Windows は `DETACHED_PROCESS | CREATE_NO_WINDOW`）として起動して既定 5 秒まで `Hello` を再試行する。返事が時間切れになったときと、返事の前に接続が切れたときも、応答が無いものとして再試行する。誤った形の返事と `protocol_mismatch` では、待たずに失敗する。`config.toml` が存在しない場合はファイルを自動作成せず、子プロセスへ `--allow-missing-config` を渡してメモリ上の既定設定でデーモンを起動させ（GUI 側も自動 `SetWindowBounds` 更新だけでは書き出さず、明示保存時に初めて親ディレクトリ作成と永続化を行う）、接続も自動起動もできなければ GUI はエンジンを内蔵せず `bridge == None` で起動する（[root ADR 0226](adr/0226-gui-always-attaches-to-daemon.md)）。`bridge == None` で起動した場合も `RetryAudioIo` およびトレイまたは診断モーダルの `Restart Daemon` から共通の `start_bridge_reinit` でバックグラウンド非同期再初期化を行い、`engine.lock` が既に他プロセスに保持されている間は重複 `spawn_daemon` を抑止する（[root ADR 0218](adr/0218-bootstrap-default-config-on-clean-install.md)、[root ADR 0220](adr/0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md)）。`bridge == None` の間は、`BridgeLink` のスレッドが前の試みの終わりから 2 秒待っては `Hello` を試し、デーモンが応答すれば操作なしでつなぐ。このスレッドはデーモンを起動せず、`Hello`、`GetConfig`、`Status`、`IoDiagnostics`、`CatalogList` だけを送る。`start_bridge_reinit` が始まったときと GUI の終了が決まったときは、止めて結果を捨てる（[root ADR 0253](adr/0253-attach-automatically-when-late-daemon-answers.md)）。
トレイの `Restart GUI` で起動された GUI は、引数の解析と設定の読み込みより前に、環境変数 `VOXID_GUI_RESTART_WAIT_PID` が `1` から `2147483647` までの十進の整数であれば、その PID の古い GUI が終わるまで待つ（Unix は `libc::kill(pid, 0)` が `ESRCH` を返すまで 50 ms ごと、Windows は `OpenProcess` と `WaitForSingleObject`。上限 10 秒で、超えたときは標準エラーに警告を書いて起動を続ける）。この環境変数は再起動のための内部のもので、ヘルプには載せない（[root ADR 0227](adr/0227-tray-restart-gui.md)）。
単一パラメータの編集は即座に `EngineCommand` または IPC へ送りつつ 5 秒デバウンスで `config.toml` へアトミック保存し（ウィンドウクローズおよびアプリ終了時は即座にフラッシュし）、構造変更は検証成功時のみ即時保存とスナップショット再読込を行う（[ADR 0072](adr/0072-immediate-config-save-on-edit.md)）。どの保存でも、書く直前にファイルを読み、外のプログラムの変更を消さない（後述の「外の変更と保存前の変更」、[root ADR 0241](adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md)）。既存ダッキングルールの有効・無効切替（`GuiEngineBridge::set_ducking_rule_enabled` および 1 件以上のルールを持つチャンネルの `VoxidApp::toggle_channel_ducking_strip`）およびパラメータ編集（`GuiEngineBridge::update_ducking_rule`）も構造再構築や `AudioIoDriver` 再起動を行わず `EngineCommand::SetDuckingRuleEnabled` / `EngineCommand::SetDuckingRule`（ゼロアロケーション、`SmoothedParam` によるクリックレス遷移および既存エンベロープ・ゲイン状態の引き継ぎ）と `mark_dirty()` による 5 秒デバウンス保存でライブ反映する（[ADR 0080](adr/0080-glitch-free-ducking-toggle.md)、[ADR 0133](adr/0133-click-free-dsp-node-enable-and-bypass-crossfade.md)）。
`config.toml` の `window_bounds` には、`persisted_window_bounds` がウィンドウの位置（`x`、`y`）と、タイトルバーと枠を含まない中身の大きさ（`width`、`height`、論理ピクセル）を作って保存し、次の起動ではその値をそのまま `WindowOptions` に渡す（[root ADR 0234](adr/0234-window-content-size-persistence-and-tray-ampersand.md)）。
最大化と全画面の間、および中身が `320x240` 未満のときは保存せず、次の起動では最後の通常の位置と大きさで開く。ただし、Linux の X11 の全画面は通常のウィンドウとして届くので、その大きさを保存する。
また、UI レイアウトおよび表示状態（ペイン分割比率、各パネル高さ、`center_pane_mode`、`right_pane_collapsed`、`sidebar_tab`、`show_eq_panel`、下部デッキの開閉 `show_bottom_deck`（キーが無いときと不正値は `true`。`config.toml` が無いときだけ、デーモンが `VoxidConfig::for_first_run()` により `false` で始める。[root ADR 0232](adr/0232-toggle-bottom-deck-from-center-toolbar.md)）、`se_selected_queue_id`、`waveform_scope`、`timebase`、`graph_zoom`、`graph_pan_x` / `graph_pan_y`、波形の更新間隔 `waveform_refresh_rate`（`"fps30"`、`"fps15"`、`"fps10"`、既定値 `"fps30"`、キーが無いときと不正値は `"fps30"`、[root ADR 0222](adr/0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md)）、および `ChannelGroup::collapsed`）も `GuiEngineBridge::set_ui_layout` と `set_group_collapsed` 経由で `mark_dirty()` による非同期デバウンス保存および終了時フラッシュで永続化し、再起動時に復元する（[ADR 0094](adr/0094-persist-and-restore-ui-state.md)）。`config.toml` の手編集や旧設定読み込みに対しては未知キーの無視とフィールド単位の安全側フォールバックを行い、`graph_zoom`（`[0.5, 2.0]`）と `graph_pan`（`[-100_000.0, 100_000.0]`）のクランプおよび無効・未存在 `se_selected_queue_id` の `None` フォールバックを適用する。
さらにネイティブ環境では、`notify::RecommendedWatcher`（`RecursiveMode::NonRecursive` で `config.toml` の親ディレクトリを監視）により外部からの通常書き込みおよび原子的リネーム保存をイベント駆動で検知し、33 ms 周期の `tick_loading()` が `CONFIG_WATCH_DEBOUNCE`（150 ms）後に非ブロッキング回収して反映する（[ADR 0097](adr/0097-watch-config-toml-and-reload-gui.md)）。GUI が最後に書いたか取り込んだ文面 `last_written_toml` と一致する更新や、論理差分のない更新は無視して保存ループを防ぎ、不正な TOML や検証エラー時は既存のエンジンと UI 状態を維持したまま `last_error` を表示して次回の有効な保存で自動復旧し、`ui_layout` やメタデータのみの変更は `AudioIoDriver` や `AudioEngineRuntime` を停止せずに反映する。

外の変更と保存前の変更は、`voxid::config_merge::merge_unsaved` で重ねて両方を残す（[root ADR 0241](adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md)）。

- 基準は `last_written_toml` である。この値は、起動時（デーモンに接続する前）に読んだ文面で始まり、GUI が保存した文面か、取り込んだ文面に替わる。文面を拒んだときと、重ねた結果を保存したときは変えない。基準が無い（起動時にファイルが無かった）ときは、保存待ちがあれば GUI の設定の全体を残す。
- 同じ項目を GUI と外の両方が変えたときは GUI の値を残し、違う項目なら両方を残す。項目は、テーブルならキー、要素を見分けられる配列（`id`、送りの `input_id` と `output_id`、配線の `from` と `to`、`scene_name`、`path`、文字列）なら要素の中のキーである。`kind` を持つテーブルと、EQ の `bands` などほかの配列は、全体で一つの項目とする。
- 片方が消した要素は、もう片方が変えていても消す。外が構成プロファイルを切り替えたときは、`ConfigProfile` に含まれるキーをすべて外の値にする。ただし、GUI も同じプロファイルに切り替えていれば、ふつうに重ねる。
- 重ねた結果が検証に通らないときは、外の設定に、GUI が変えた最上位のキーを名前の順に重ね、検証に通るものだけを残す。捨てたキーは画面に通知する。

取り込みは、次の順に進む。目標は、保存待ちがあれば重ねた結果、無ければ外の設定である。

1. 目標が今の GUI の設定とも外の設定とも音声の差を持たなければ、GUI の設定を目標に替えて終わる。外の設定とも比べるのは、デーモンがファイルを自分で読み直すためである。デーモンも未保存の編集を残すが、基準と 60 秒の期限が GUI と違うので、結果が食い違うことがある。
2. 差があれば、`ReloadConfig` を送り、`GetConfig` と `Status` でデーモンの設定と版を受け取る。保存待ちがあれば目標との差を `commit` で送り、無ければ受け取った設定を GUI の設定にする。

保存待ちがある GUI では GUI の結果を、無い GUI ではデーモンの結果を正とする。デーモンが未保存の編集を残すので、保存前の音量は、取り込みの間も古い値に戻らない。
取り込みの後、保存待ちは設定が外の文面と違うときだけ残り、期限（最後の操作から 5 秒後）は延びない。
デーモンへの反映に失敗したときは、設定、画面、保存待ち、`last_written_toml` を変えない。
デーモンの再起動中（`Restarting`）は、終わるまで取り込みを待つ。

GUI が頼んだデーモンの再起動の間に行った変更は、再起動の後も残る。
再起動を頼んだとき（保存待ちを書いた後）の GUI の設定を基準とし、それから変えた項目を、新しいデーモンの設定に重ねる。
差があればすぐに `commit` で送り、画面の配置を結果に合わせる。
送れなければ GUI の設定に残し、次の保存で送る。
保存待ちは残り、その期限は延びない。
再起動の間に何も変えていなければ、デーモンの設定をそのまま使う。`config.toml` が消えて既定の設定で起動したときも同じである（[root ADR 0244](adr/0244-restart-daemon-without-config-file.md)）。
再起動に失敗したときは、設定と保存待ちを変えない。

GUI は、保存の直前に読んだファイルの文面によって、次のように書く。

| ファイルの文面 | 書くもの |
| --- | --- |
| `last_written_toml` と同じ、または無い | GUI の設定 |
| 違うが有効 | GUI の設定を重ねた結果。150 ms 後の取り込みを予約する。結果がファイルと同じなら書かない |
| 不正 | 5 秒後の保存は書かずに 5 秒延ばす。終了時などのすぐに書く保存は上書きする |

GUI の設定をそのまま書くときは、書く前に `GetConfig` でデーモンの設定と比べ、違えば `CommitConfig` で送る。配置や並び順など、ほかの要求では届かない変更を、デーモンにも持たせるためである。送信に失敗しても保存は行う。構造の変更の保存と構成プロファイルの切り替えでは、書く前の送信を省き、書いた後にファイルと同じ内容を `CommitConfig` で送る。`ReloadConfig` では、デーモンが GUI の新しい値を外の変更とみなし、自分の未保存の値を残しうるためである。

GUI は、`config.toml` の直前の読み込みから、`config.toml` と使用中の構成プロファイルの書き込みまで、一つの設定ロックを持つ（[root ADR 0247](adr/0247-lock-config-read-modify-write.md)）。
使用中の構成プロファイルを消すときも、同じ手順で `config.toml` を書いてから、同じロックの中でファイルを消す。このときはデーモンに送らず、保存待ちの変更は次の保存で送る。
書く前のデーモンへの送信は、ロックを取る前に行う。
送るかどうかはロックなしで一度読んで決め、ロックを取った後に読み直して、書くものを上の表で決める。

ロックを待つ上限と、取れなかったときの扱いは、保存の種類で違う。

| 保存 | 上限 | 取れなかったとき |
| --- | --- | --- |
| 5 秒後の保存 | 0（一度だけ試す） | 保存待ちを残し、次の周期（33 ms 後）に試す。エラーは出さず、送り終えた同じ設定をデーモンに送り直さない |
| `save_config_now` | 250 ms | 保存待ちにする |
| ほかのすぐに書く保存 | 250 ms | 失敗する。操作の前の設定と保存待ちを変えない |
| 終了時 | 1 秒 | ロックなしで、読んで重ねて書く |

`ChannelMixerState::pan`（`[-1.0, 1.0]`）と `InputDevice::pan`（`[-100.0, 100.0]`）の変換はクランプと 100 倍スケーリングで行う。
右ペインの `Voice Profiles` ヘッダ直下にはビルトインプリセット行（`right-pane-profile-presets`、`prof-preset-moe-voice`、`prof-preset-ikemen-voice`、`prof-preset-ikemen-sampled`）を常時表示する。起動時に `profiles/<preset_id>.toml` を自動生成せず既存の並び順と `active_profile` を維持し、未作成時は 1 クリックで作成・適用、既存時は既存設定を上書きせず切り替えのみを行う（[ADR 0069](adr/0069-voice-profile-moe-preset.md)、[ADR 0083](adr/0083-voice-profile-ikemen-preset.md)）。
右ペインおよびノードエディタ内インラインパネルの `VoiceConversion` コントロールが備える `Calibrate 3s` 操作（`start_voice_calibration`）は、非 `wasm` 環境では 3 秒分のサンプル生成と YIN 基本周波数（F0）解析（`calibrate_speaker_baseline`）をバックグラウンドスレッドで非同期実行し、進行中は `LoadingTracker`（500 ms しきい値）へ登録して双方のボタンを `"Calibrating..."` 無効状態に保って多重起動を防ぎつつ、33 ms 周期の `tick_loading()`（`poll_voice_calibration`）で結果を回収して `SetGraphNodeParam` 経由のライブパラメータ更新とアクティブプロファイル保存を行う（[ADR 0046](adr/0046-right-pane-voice-conversion-panel.md)、[ADR 0067](adr/0067-async-voice-calibration-nonblocking-ui.md)）。
状態モデルは `voxid::ui_state` に、スレッド間データ境界（`WaveformRing`）は `voxid::telemetry` に分離しており、`wasm32-unknown-unknown` と `wasm32-wasip2` を含むプラットフォーム非依存環境で検証できる。

ウィンドウ上部には上部バー（`top-bar`）を配置し、上段のコントロール行（`top-bar-controls`）と下段のステータス行（`top-bar-status-row`）の 2 段をともに狭幅時折り返し（`flex_wrap()`）で構成する（[ADR 0082](adr/0082-top-bar-buf-and-show-voice-layout.md)、[ADR 0096](adr/0096-top-bar-right-align-recording-transport.md)、[root ADR 0201](adr/0201-ui-information-architecture-and-progressive-disclosure.md)、[root ADR 0204](adr/0204-restore-top-bar-controls-from-more-menu.md)）。常時表示する対話要素は通常時 11 件（`left_controls` の `snapshot-cycle`、`profile-cycle`、`config-profile-selector`、`master-bypass`、`os-output-mute-toggle`、`howling-guard-mode`、`settings-toggle`、`toggle-right-pane` の 8 件、右寄せの無枠コンテナ `recording-transport` 内の `recording-toggle`（`BrowserDemo` 時は `demo-audio-toggle` へ置換）と `recording-target-link` の 2 件、および `audio-status-label` の 1 件）とし、異常時・録音直後・`BrowserDemo` 時には `howling-guard-reset`、`group-sync-conflict-badge`、および互いに排他な `rec-edit-latest`（ラベル `"Edit Latest"`）または `demo-source-toggle` を最大 +3 件（合計 14 件以下、500 ms 超のキャンセル可能待機中にのみ過渡的に出現する `loading-cancel-btn` を除く）追加できる。汎用オーバーフローメニュー `top-bar-more` / `top-bar-more-menu` は廃止し、低頻度設定の収容先は `settings-toggle`（`Settings` モーダル）および `audio-status-label`（診断モーダル）とする（[root ADR 0204](adr/0204-restore-top-bar-controls-from-more-menu.md)）。下段のステータス行は `justify_start()` で左詰めとし、平時の `audio-status-label` は `format_compact_audio_status_label` による簡潔表記（例: `ACTIVE | 48 kHz | Est. latency 14.0 ms | CPU: 1.6%`、`cpu_usage_pct` が `None` または非有限値のときは `CPU:` を省略）として内部メトリクス略語（`buf:`、`dev:`、`safe:`、`graph:`、`in_dev:`、`asrc:`）を含めず、全 6 内訳値は `format_audio_status_details` によりホバーツールチップおよび `degraded-diagnosis-modal` の `Details / Advanced` 展開時（`audio-status-details`）に表示する（[ADR 0141](adr/0141-obs-style-cpu-usage-display.md)、[ADR 0180](adr/0180-buffer-size-switch-crackling-and-degraded-io.md)、[root ADR 0201](adr/0201-ui-information-architecture-and-progressive-disclosure.md)）。OS 既定出力ミュートトグル（`os-output-mute-toggle`）は未ミュート時に有効な `SystemAudio` 入力が存在する場合、`OsMuteTapFallbackGuard` 経由で `Mute OS Direct`（`CATapMuted`）を優先する（[ADR 0132](adr/0132-os-output-mute-and-system-audio-tap-mute.md)、[ADR 0135](adr/0135-os-mute-fallback-to-mute-os-direct.md)、[ADR 0150](adr/0150-os-mute-prefer-tap-direct-when-system-audio-present.md)、[ADR 0154](adr/0154-os-mute-require-enabled-system-audio-for-tap-direct.md)）。
`audio-status-label` は `ACTIVE`、`DEGRADED`、`STOPPED`、`NOT RESPONDING`（[root ADR 0243](adr/0243-poll-daemon-off-ui-thread.md)）、および `STARTING`（[root ADR 0260](adr/0260-wait-for-starting-daemon.md)）の全状態で、ほかのコントロールと同じ最小高さ（文字サイズの倍率 1.0 で `32.0 px`、[root ADR 0235](adr/0235-unify-control-height-and-group-port-row.md)）を持ち、かつ折り返し可能なインタラクティブピル（`apply_interactive_feedback` とホバーツールチップ付き、[ADR 0056](adr/0056-wcag-target-size-typography-and-se-filter-layout.md)、[ADR 0179](adr/0179-ui-control-hover-and-active-feedback.md)、[ADR 0192](adr/0192-degraded-status-diagnosis-and-recovery-ui.md)、[root ADR 0197](adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md)）として動作し、`DEGRADED` および `STOPPED` 状態では左端に警告 SVG アイコン（`IconKind::Warning`、`assets/icons/warning.svg`）、右端に `Fix` と `IconKind::ChevronRight` のクリック誘導を表示し、`ACTIVE` 状態では静かな表示を維持する。クリックすると原因診断および復旧モーダル（`degraded-diagnosis-modal` / `degraded-diagnosis-backdrop`）を開く。
トップバーとメニューバーは、現在のデーモンが返した遅延推定値を `Est. latency 23.3 ms` のように小数第 1 位まで表示する。
動作中のエンジンから有効な数値を取得できない間は `Est. latency —` を表示し、直前の推定値から切り替える。
詳細では、出力バッファー、出力デバイス、安全オフセット、グラフ、入力デバイス、ASRC バッファー目標の 6 項目をフレーム数とミリ秒で示す。
推定値には複数入力の最大値や ASRC の目標値が含まれる（[root ADR 0275](adr/0275-label-estimated-audio-latency.md)）。

診断ロジックは `crates/voxid-gui/src/degraded.rs`（`diagnose_degraded_status`、`describe_faulted_device`、および `voxid::diagnostics::redact_log_message` へ委譲する `redact_diagnostic_text`）に分離し、見出しと件数要約と各カードの見出しが重複しない平易な表示を提供する（[root ADR 0197](adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md)）。主画面には失敗デバイスやファイルソースごとの平易なカードと 1 クリック復旧アクション（`Turn Off "<name>"` は `Input` と `OutputBus` のみ、`Choose Another Device` は既存チャンネルを置換、`Choose Audio File` は `AudioFilePicker` 経由で再選択、`Use Found Files`、`Remove from Deck`、`Remove Pad` は[移した音声ファイルのつなぎ直し](#移した音声ファイルのつなぎ直し)のとおり、`Use Safer Buffer (512)` は `configured_buffer_frames < 512` かつバッファ関連劣化時のみ表示、権限不足は `os_settings_supported` 対応時のみ設定ボタンを表示、`Retry` / `Reconnect Audio Service`、`Install Audio Driver` / `Update Audio Driver`）を配置し、開発者向けの操作と技術情報（`Restart Daemon` / `Retry Audio I/O`、`Open Driver Settings`、`Open Logs`、`Copy Diagnostic Summary`、およびマスク済み `raw_error`・`device_id`・`driver_device`）は初期折りたたみの `Details / Advanced` セクションへ格納する（[root ADR 0197](adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md)）。
診断モーダルのカードは、幅が文字の倍率に比例し（倍率 1.0 で `540.0 px`、ウィンドウの幅まで）、高さが `640.0 px` とウィンドウの高さから余白を引いた値の小さいほうを超えない。警告が増えても、見出しと閉じるボタン、直前の操作の結果、操作ボタン（`Details / Advanced` を開いている間は開発者向けのボタンも含む）は動かず、その間の文の並び（`degraded-diagnosis-scroll`）がスクロールする。`320 × 640 px` に文字の倍率 2.0 のように、ボタンが収まらない大きさでは、カードの全体がスクロールする（[root ADR 0199](adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md)）。
`IoDiagnosticsSnapshot` は `#[serde(default)]` 付き `faulted_devices: Vec<FaultedDeviceEntry>` を備え、`PlatformAudioIoDriver` のキャプチャ・追加出力・マスター出力の開通失敗および `AudioEngineRuntime::load_file_sources` の BGM トラック（`BgmTrack`）・フォーリーループ（`FoleyTrack`）・SE ボタンのファイル欠損を構造化して `IpcRequest::IoDiagnostics` 経由で返却する（[root ADR 0197](adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md)）。欄 `io_state`（`IoState`）は、別のスレッドが全体を開き直す間と、失ったストリームを閉じるのを待つ間が `recovering`、音声が動いている間が `running` である（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md)）。`stalled`、`rebuilding`、`gave_up` は、[音声の喪失と作り直し](#音声の喪失と作り直し)の状態を表す（[root ADR 0289](adr/0289-rebuild-audio-after-lost-recovery.md)）。欄の無い応答は `running` と読む。`AttachedClient` モードでは 70 バイトの `StatusResp` と `IPC_PROTOCOL_VERSION = 1` を変更せず、オンデマンドの `IpcRequest::IoDiagnostics` と `GuiEngineBridge` 内の `last_attached_status`・`last_attached_io_diagnostics` キャッシュ（最大 32 件の `recent_io_warnings` リング保持を含む）を用いて描画パスでの同期 IPC なしに `DEGRADED` 判定と詳細診断を行い、`faulted_devices` を欠く旧デーモン応答でもエラーにならず平易な案内と `Retry` を提示する（[ADR 0192](adr/0192-degraded-status-diagnosis-and-recovery-ui.md)、[root ADR 0197](adr/0197-human-readable-degraded-diagnosis-and-recovery-actions.md)）。
`recent_warnings` に入る音声ファイルの読み込みの警告は、最後の読み込みで失敗したものだけを 1 回ずつ含む。読み直して読めたファイルの警告は消える。`Details / Advanced` では、`faulted_devices` の行と同じ失敗の警告を重ねて出さない（[ADR 0192](adr/0192-degraded-status-diagnosis-and-recovery-ui.md)）。
右ペインは `v1.0.0-rc.2` 以降の変換パイプライン編集用スロットとして既定で折りたたまれた状態を保つ。

左サイドバー上部には `Devices` タブと `Assets` タブを切り替えられる構成を置き、`Devices` タブでは 10 個以上の入出力に対応する高密度一覧、`SidebarFilter` による内部フィルタ API（通常時は余分なフィルタ行や `Enabled Only` ボタンを描画せず、無効デバイスも常に一覧へ残して再有効化可能とし、フィルタ設定時のみ現在フィルタ表示を描画、[ADR 0071](adr/0071-move-enabled-only-toggle-above-waveform.md)）、OBS 風のグループ折りたたみ、グループおよびチャンネルの追加と削除、入出力チャンネルのドラッグ＆ドロップによるグループ割り当てと移動・解除（[ADR 0012](adr/0012-gui-drag-group-and-device-rename.md)）、共通セクション描画 `render_sidebar_channel_section`・共通並び替え `reorder_channel`・`edit::reorder_channel_and_group` による最上部ドロップゾーン（`input-top-drop-zone` / `output-top-drop-zone`）および各チャンネル行上下へのドラッグ＆ドロップによる表示順の任意並び替え（`VoxidConfig::input_order` および `VoxidConfig::output_order` へ永続化し、グループ変更を伴わない並び替えはデバウンス保存、正規 `inputs`・`outputs` 配列の `ChannelId`・`InputId`・`BusId`・波形履歴対応は不変に維持、[ADR 0078](adr/0078-sidebar-input-drag-reorder-to-top.md)、[ADR 0099](adr/0099-shared-sidebar-input-output-reorder-and-group-drag.md)）、有効無効トグル（`on_off_toggle` による `ON`/`OFF` ラベルおよびアクティブ色 `ACCENT_BLUE` 統一、[ADR 0110](adr/0110-unify-on-off-toggle-presentation-and-active-color.md)）、ソロトグル、モニター聴取切り替え、および物理モニター先選択を提供する。Virtual Outputs 領域には見出し行 `virtual-outputs-header`（`+ Out Group` ボタン `add-out-grp`）、`Monitor Out:` 選択行、`output-top-drop-zone`、Out グループ枠（折りたたみ、インラインリネーム、`ON`/`OFF` トグル、`MON` トグル、削除）、表示順連動の未所属 Output 行とグループボックス混在描画、および未所属 Output ドロップ領域 `output-unassigned-drop-zone` を配置し、Output チャンネルのドラッグ＆ドロップによる先頭・末尾・任意位置への並び替えと所属・移動・解除を行えるとともに、設定検証・編集 API・UI 状態・ドロップハンドラの全層で Input と Output の混入を拒否する（[ADR 0089](adr/0089-sidebar-output-channel-groups.md)、[ADR 0099](adr/0099-shared-sidebar-input-output-reorder-and-group-drag.md)）。
`Assets` タブでは `VoxidConfig::assets`（`asset_dirs` および `manual_assets`）に基づき `Bgm`、`Sfx`、`Recorded` の 3 カテゴリの対応オーディオアセット（`SUPPORTED_AUDIO_EXTENSIONS`: `wav`、`flac`、`mp3`、`ogg`、`m4a`、`aac`、録音自動登録 `from_recorded_path` は `.wav`）を重複排除して一覧表示し、`AudioAssetCatalog::scan_from_config_dir` により `config.toml` の親ディレクトリ基準で相対 `asset_dirs` を解決しつつ、未指定の既定ダウンロードフォルダは `AssetScanOptions::shallow_recorded_dirs` で直下（深さ 1）のみを非再帰走査する。`Recorded` カテゴリは最新テイクが先頭に並ぶよう名前降順で整列し、バックグラウンドスキャン時は [ADR 0018](adr/0018-non-blocking-ui-and-loading-threshold.md) の `LoadingTracker`（500 ms しきい値）で非ブロッキング表示を行い、0 件時は `AssetBrowserEmptyState` に従って [ADR 0016](adr/0016-ui-empty-state-design-principle.md) 準拠の Empty State を表示する（[ADR 0019](adr/0019-audio-asset-browser-and-drag-to-input.md)、[ADR 0070](adr/0070-register-recorded-audio-into-assets.md)、[ADR 0126](adr/0126-major-audio-format-support.md)）。
アセット行からは試聴再生・停止（`start_asset_preview` / `stop_foley_preview` がアセットの絶対パスを `PreviewPlay` でデーモンに送り、デーモンが設定非永続の `preview_slot` で鳴らす。`config.inputs`・左サイドバー・波形一覧・`config.toml` を変更せず、`FoleyEditor` のプレビューと相互排他とし、終わると `Play` の表示に戻る、[root ADR 0205](adr/0205-waveform-excludes-removed-graph-nodes-and-nonpersistent-preview.md)、[root ADR 0230](adr/0230-daemon-asset-preview-over-ipc.md)）、ワンクリック追加、および `DraggedAsset` による下部 BGM デッキ（`bgm-deck-card`）、フォーリーループカード（`foley-loops-card`）、ならびに SE キュー領域（`se-queues-card`、有効な `se-queue-pill-{qid}`）へのドラッグ＆ドロップ追加ができる。どの経路もファイルの音源の入力を作らず、対応するデッキの入力が無いときだけそれを 1 件足し、再生は始めない。ワンクリック追加（`asset-add-{id}`、`add_asset_to_default_deck`）は、`Bgm` を BGM デッキ、`Recorded` をフォーリーループ、`Sfx` を SE パッドへ足す。サイドバーの入力の領域とグループ、およびノードエディタはアセットのドロップを受け付けない（[root ADR 0223](adr/0223-bgm-and-se-assets-play-through-deck-inputs.md)）（関連: [ADR 0019](adr/0019-audio-asset-browser-and-drag-to-input.md)、[root ADR 0209](adr/0209-asset-drag-drop-to-bgm-and-se-decks.md)、[root ADR 0211](adr/0211-recorded-foley-default-loop-playback.md)、[root ADR 0213](adr/0213-separate-foley-loops-from-bgm-deck.md)）。

デッキへのアセットの追加は、BGM デッキ、フォーリーループ、SE パッドのどれでも `VoxidApp::start_add_asset(entry, target)` を通り、ファイルの確かめと確定の二段で進む（[root ADR 0251](adr/0251-prepare-dropped-audio-off-ui-thread.md)）。確かめでは、`DeckState` がファイルを最後まで展開できるかを別のスレッドで調べる。`start_add_asset` は確かめの終わりを待たずに戻り、その時点では設定を変えない。確かめが 500 ms を超えると `Adding audio...` を表示し、その間もほかの操作を使える。確定では、`poll_deck_add` がその時点の設定に一件を足して保存し、デーモンに送り、取り消しの記録を一つ積む。確定の送信と保存は、UI スレッドの外で待つ（[デッキの変更の送信](#デッキと機器の変更の送信)、[root ADR 0263](adr/0263-send-audio-file-changes-off-ui-thread.md)）。`wasm32` では、確かめずにその場で確定する。

確かめの間に起きたことは、次のように扱う（[root ADR 0251](adr/0251-prepare-dropped-audio-off-ui-thread.md)）。

- 設定を変えるか、構成プロファイルを切り替えると、変えた後の設定に足す。
- 同じファイルを同じ対象へ続けて足すと、確かめか列に残っている間は無視する。対象は、BGM デッキ、フォーリーループ、SE パッド（優先するキューごと）のどれかである。ほかの追加は、頼んだ順に一件ずつ確かめて確定する。
- 確かめに失敗すると、設定、BGM の選択、取り消しの記録を変えずに `last_error` に理由を出し、次の追加へ進む。デーモンが確定を断ったときも、`last_error` に理由を出す。
- 状態が `NOT RESPONDING` のときは、追加を頼んだ時点でも確定の時点でも断り、`last_error` に理由を出す。
- フェーダー、ノードのパラメータ、またはノードエディタのノードかグループをドラッグしている間は、離すまで確定を待つ。離した後の取り消しは、足した一件だけを取り消す。
- ウィンドウを隠しても確定する。GUI を終了すると足さない。

また、Finder などの外部アプリケーションから `Assets` タブのアセット一覧パネルまたは各カテゴリ行（`BGM`、`SFX`、`Recorded`）へファイルをドラッグ＆ドロップすると、`gpui::ExternalPaths` を受け取り、`import_external_assets` により元ファイルを移動または削除せず対象カテゴリディレクトリへ非破壊コピーして一覧を再スキャンする（[ADR 0020](adr/0020-external-file-drop-copy-to-assets.md)）。
パネル全体へのドロップでは表示中カテゴリ（`All` 表示時は `Sfx`）へ振り分け、パストラバーサルや不正なファイル名を拒否し、同名ファイル衝突時は `stem-1.ext` 形式で連番保存し、ディレクトリや非対応拡張子ファイルが混在しても有効項目のみを取り込んでスキップ理由を非ブロッキング通知し、500 ms 以上かかる処理では [ADR 0018](adr/0018-non-blocking-ui-and-loading-threshold.md) の `LoadingTracker` により非ブロッキングローディング表示を行う（[ADR 0020](adr/0020-external-file-drop-copy-to-assets.md)、[ADR 0126](adr/0126-major-audio-format-support.md)）。
さらに `+ Input`、`+ Output`、および `Monitor Out:` のピッカー UI を備え、仮想デバイスは OS 側向きを明示した `VIRTUAL_INPUT_PICKER_LABEL`（`"Virtual Input (OS Output)"`、`pick-in-virtual`）および `VIRTUAL_OUTPUT_PICKER_LABEL`（`"Virtual Output (OS Input)"`、`pick-out-virtual`）として提示し（`input_picker_visible_labels` および `output_picker_visible_labels` と定数を共有）、非置換モード（`WorkspaceUiState::picker_replace_channel` が `None`）時のみ共通検索判定 `matches_virtual_io_pair_query` でエイリアス一致時も含め 1 件だけ提示する `VIRTUAL_IO_PAIR_PICKER_LABEL`（`"Virtual Input + Virtual Output Pair"`、`pick-in-virtual-pair` / `pick-out-virtual-pair`）から `VoxidApp::add_virtual_io_pair` を呼び出せる。`add_virtual_io_pair` は `GuiEngineBridge::add_virtual_io_pair` 経由で `next_unique_input_id_in` / `next_unique_output_id_in` / `next_unique_virtual_io_pair_names_in` による衝突しない ID `(in_id, out_id)` と連番名（`"Virtual In {n}"` / `"Virtual Out {n}"`）を採番し、`last_catalog` 優先（`None` 時のみ `refresh_catalog()`）で `add_input_from_catalog` から `add_output_from_catalog` へ連鎖検証し、`input_order`・`output_order`・`sends`・`graph.edges` を変更せず（`config.graph` が `Some` なら孤立ノードのみ追加）、上限超過や能力非対応時は部分追加を防いで `last_error` を設定しピッカーを閉じずに `false` を返し、成功時は単一 `apply_structural_config`・単一保存（`config.toml` 不在時はこの明示操作で初回保存）・単一 Undo と `in_id` による一意選択を行う（`bridge == None` 時はメモリ内検証と `commit_config_snapshot(next, true)` を実行し、`active_picker_replace_channel.is_some()` 時は何もせず `false` を返す。[root ADR 0221](adr/0221-virtual-io-os-direction-labels-and-pair-action.md)）。これらに加えて `AudioSourceCatalog` から列挙した物理入出力デバイス、実行中アプリケーション音声、OS システム音声、ならびにデッキの入力（`BGM Deck` の `pick-bgm-deck` と `Foley Loops` の `pick-foley-loops`。それぞれ 1 件までで、すでにあるときは `(already added)` を付けて無効にする、[root ADR 0223](adr/0223-bgm-and-se-assets-play-through-deck-inputs.md)）および `SE Queue (SFX / Foley)`（`pick-se-queue-new` による新規キュー同時生成、および `pick-se-queue-link-{queue_id}` による未接続既存 `SeQueueConfig` への接続）を選択して追加でき、`VoxidApp::add_picked_input` および `add_picked_deck_input` は正規化ソート後の `inputs` から追加時の `str_id` 位置を検索して `SelectionTarget::Channel(ChannelId(pos as u32))` を確定する（[ADR 0111](adr/0111-fix-physical-device-waveform-capture-and-recovery.md)）。チャンネルストリップおよびインスペクタから、`SeQueue` チャンネルの待機数・再生数表示と待機キュークリア（`ch-se-clr-{cid}`、`insp-se-clr`）を操作できる（[ADR 0013](adr/0013-physical-device-app-and-system-audio-capture.md)、[ADR 0015](adr/0015-realtime-audio-io-and-file-sources.md)、[ADR 0076](adr/0076-input-picker-foley-se-queue-and-deck-visibility.md)）。ピッカーパネル（`picker-panel-container`）は `on_scroll` で `cx.stop_propagation()` を呼び出し、内部の候補一覧（`picker-scroll-list`、`picker_scroll_handle`）や検索バー（`picker-search-bar`）上でのスクロール操作が親の左サイドバー（`sidebar-scroll`、`sidebar_scroll_handle`）へ伝播しないよう分離している（[ADR 0103](adr/0103-picker-dropdown-scroll-isolation.md)）。

`Monitor Out:` のボタン（`monitor-dev`）は、選んだ機器を UID ではなく名前で示す（[root ADR 0254](adr/0254-show-monitor-device-by-name.md)）。
表示は、`crates/voxid-gui/src/monitor_output.rs` の純粋な関数 `monitor_output_label` が、設定と機器の一覧（`CatalogSnapshot`）から決める。次の表の、初めて当てはまる行を使う。

| 状態 | ボタンの文字 | `Not connected` |
| --- | --- | --- |
| `monitor_device` が無いか空 | `None` | 出さない |
| `System Default` | `System Default` | 出さない |
| 一覧の物理出力に UID がある | 一覧の名前 | 出さない |
| 一覧に UID が無く、`last_monitor_device` の UID が一致する | 保存した名前 | 出す |
| 一覧に UID が無く、`last_monitor_device` も一致しない | UID | 出す |

- 接続を確かめられないとき: 一覧の物理出力が空なら、`Not connected` を出さない。
- 名前の保存: ピッカーで物理機器を選ぶと、UID と名前の組を `last_monitor_device` に、`monitor_device` と同じ保存で書く。ほかの操作、CLI、`MonitorSet` はこの項目を変えない。組の UID が `monitor_device` と違うとき、名前は使わない（`VoxidConfig::saved_monitor_name`）。この項目だけが変わっても、音声機器は開き直さない。
- 収めかた: 見出しは縮めず、折り返さない。ボタンは残りの幅に収めて右に寄せ、長い文字は末尾を省略記号にして 1 行で示す。縮んだときは、ツールチップに全体を出す。`Not connected` は、ボタンの下の行に右寄せで置く。`aria_label` は縮めない文字で、未接続なら `, not connected` を続ける。
- 一覧の取り直し: デーモンにつながったときとピッカーを開いたときのほか、`monitor_device` が UID なら、ウィンドウが前面に来たときと、`IoDiagnostics` の `MasterOutput` の障害が現れたか消えたときに、[問い合わせのスレッド](#デーモンへの問い合わせのスレッド)から `CatalogList` を送る。取得に失敗したときは、前の一覧を使い続ける。
- ピッカーの一覧: 入力の追加、出力の追加、機器の差し替え、モニター機器の選択は、手元の一覧ですぐに開き、開いたときに同じスレッドで取り直す（[root ADR 0278](adr/0278-apply-device-changes-off-ui-thread.md)）。デーモンへの変更の確定を待つ間は送らず、終わってから送る。開いている間に届いた一覧では、出ている行を動かさず、消さず、新しい機器とアプリをパネルの末尾の `Newly Found` に足す。次に開くと、届いた一覧の並びになる。行の識別子は、機器の UID（`pick-phys-in-<uid>`、`pick-phys-out-<uid>`、`pick-mon-<uid>`）か、アプリの PID と bundle ID（`pick-app-<pid>-<bundle ID>`）である。
- 診断の画面: 主出力を開けなかったときの `display_name` も、`last_monitor_device` の UID が一致すれば、保存した名前にする。

`voxid::edit::add_se_queue_input` および `voxid::edit::add_se_button` は `SeQueueConfig` と `InputSourceKind::SeQueue` 入力の 1:1 接続・重複拒否・グラフ入力ノード補完・ボタン参照整合を保証する（[ADR 0076](adr/0076-input-picker-foley-se-queue-and-deck-visibility.md)）。
画面下部（`deck-height-divider` 直下）の BGM/Foley/SE デッキ（`render_bottom_bgm_se_deck`、`bottom-bgm-se-deck`）は、`plan_bottom_deck_cards_layout` により利用可能幅 `1120.0` px 以上では横 3 カラム（左から `bgm-deck-card`、`foley-loops-card`、`se-queues-card`、重み比 `1.00 : 1.00 : 1.70`）、`920.0` px 以上 `1120.0` px 未満では 2 列（左列に `bgm-deck-card` と `foley-loops-card` の縦積み、右列に `se-queues-card`、比率 `1.05 : 1.65`）、`920.0` px 未満または非有限幅では縦積み 1 カラムへ折り返して配置する（[ADR 0086](adr/0086-bottom-deck-two-column-mockup-layout.md)、[root ADR 0213](adr/0213-separate-foley-loops-from-bgm-deck.md)）。下部デッキでは登録数に応じてカードの外形を広げず、タイトルとパネル全体の操作を固定し、素材の一覧を縦にスクロールする。
縦積みではカード間も移動できる。
カードの高さが 112 px 未満ではカード全体をスクロールする。
112 px 以上でヘッダーを固定し、190 px 以上で BGM と SE の共通操作も固定する。
縦積みのカードは高さ 230 px とし、一覧の端では外側のデッキへスクロールを渡す（[root ADR 0271](adr/0271-foley-playback-mode-and-bottom-deck-layout.md)）。
BGM デッキは `bgm_deck.tracks` を `BgmDeck` 入力から、フォーリーループは `foley_loops.tracks` を `FoleyLoops` 入力から鳴らし、フォーリーループは事前確保したスロットで独立に同時再生して和を取る。BGM のフェードの切り替えの間も、音は `BgmDeck` 入力にだけ出る（[root ADR 0223](adr/0223-bgm-and-se-assets-play-through-deck-inputs.md)、[root ADR 0213](adr/0213-separate-foley-loops-from-bgm-deck.md)）。デッキの操作は、対応する種別の有効な入力があるときだけ有効になる。左カード `bgm-deck-card` はヘッダ・トラック選択（`bgm-track-*`）・再生および遷移操作（`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc`）・有効時概要または無効理由 `bgm-deck-disabled-reason` を伸長スペーサなしで上から詰めて配置し、不要な黒空白を抑止する（[ADR 0058](adr/0058-disable-bgm-se-when-no-matching-input.md)、[ADR 0086](adr/0086-bottom-deck-two-column-mockup-layout.md)、[root ADR 0212](adr/0212-restore-bgm-deck-transition-controls.md)）。また、`bgm-deck-card` は `DraggedAsset` のドロップを受け入れ、`start_add_asset` で `bgm_deck.tracks` へトラックを足す。確定すると、`bgm_selected_track_id` を新規 ID へ切り替える（`bgm_play`・`bgm_switch_track` は呼ばず、Undo/Redo の `project_desired_config_into_state` で無効な `bgm_selected_track_id` の補正と、消えたトラックの再生状態の除去を行う、[root ADR 0209](adr/0209-asset-drag-drop-to-bgm-and-se-decks.md)、[root ADR 0251](adr/0251-prepare-dropped-audio-off-ui-thread.md)）。各 `bgm-track-{tid}` と `foley-select-{id}` からは、右クリックのコンテキストメニュー（`bgm-track-context-menu` と `foley-track-context-menu`）でもう一方のデッキへの移動（`ctx-bgm-track-move`、`ctx-foley-track-move`）と削除（`ctx-bgm-track-remove`、`ctx-foley-track-remove`）ができ、フォーカス時の非修飾 `Delete`/`Backspace` キー（テキスト入力非フォーカスかつモーダル非表示時）でも削除できる。どちらも `dispatch_with_undo` で 1 段の Undo として記録する。再生中のトラックを消すか移すか、またはデッキの入力を無効にすると再生は止まり、ほかの構成の変更では再生を続ける（[root ADR 0215](adr/0215-bgm-track-context-menu-and-keyboard-removal.md)、[root ADR 0223](adr/0223-bgm-and-se-assets-play-through-deck-inputs.md)）。独立カード `foley-loops-card` はヘッダ `foley-loops-header`（常時表示固定ボタン 0 件、`Foley Loops` と再生件数または `STOPPED` の非対話表示のみ）とトラック一覧 `foley-loops-list`（`foley-row-{id}` 内に選択 `foley-select-{id}` と独立再生/停止 `foley-play-{id}`）を備えて 2 本以上の同時再生を提供し、`DraggedAsset` のドロップ時は `start_add_asset` で停止したまま `foley_loops.tracks` へ追加する（[root ADR 0213](adr/0213-separate-foley-loops-from-bgm-deck.md)、[root ADR 0251](adr/0251-prepare-dropped-audio-off-ui-thread.md)）。右カード `se-queues-card` は `se_queues` と `se_buttons` が 0 件の初期状態でも常時表示ヘッダ `se-queues-header`（`SE Queues (N)`、`stream_deck_bridge_presentation` に基づく表示専用 Stream Deck Bridge 状態 `se-bridge-status`）を備え、無効理由バー `se-deck-disabled-reason`、キュー状態行 `se-queues-status-row`（`se-queue-pill-*` と `se-clr-*`）、2 領域分割ツールバー `se-pads-toolbar`（`All`、`se-q-*`、`+ Add SE Queue` ボタン `se-deck-add-queue`、およびボタン数にかかわらず常時表示かつ最小幅 `160.0` px の検索ボックス `se-search-box`）、`SeDeckContentState`（`NoQueues`、`NoSeButtons`、`NoFilterMatches`、`ButtonsVisible`）に応じた案内（空状態コンテナは `.py_1()` なしで `.gap(px(6.0))` に抑える）または SE パッドグリッド `se-pad-list`（標準モードは 2 行カード、32 件を超えるとコンパクトモードに切り替わり、 1 行型およびページ送り）を提供する（[ADR 0041](adr/0041-bgm-deck-se-queues-and-stream-deck-control.md)、[ADR 0056](adr/0056-wcag-target-size-typography-and-se-filter-layout.md)、[ADR 0060](adr/0060-draggable-main-pane-height-splitters.md)、[ADR 0076](adr/0076-input-picker-foley-se-queue-and-deck-visibility.md)、[ADR 0086](adr/0086-bottom-deck-two-column-mockup-layout.md)、[root ADR 0219](adr/0219-bottom-deck-card-scroll-and-overflow-clipping.md)）。`se-queues-card` はキュー 0 件時も含め `DraggedAsset` を受け入れて `start_add_asset` でパッドを足し、確定のときにキューを解決する。有効な `se-queue-pill-{qid}` は `cx.stop_propagation()` 付きで `start_add_asset` により対象キューへ 1 件のみ追加し、無効ピルは親 `se-queues-card` のフォールバックへ委ねる（[root ADR 0209](adr/0209-asset-drag-drop-to-bgm-and-se-decks.md)、[root ADR 0251](adr/0251-prepare-dropped-audio-off-ui-thread.md)）。
フォーリーの各トラックは `One Shot` または `Loop` を選び、`[[foley_loops.tracks]]` の `playback_mode` に保存する。
省略時は `loop` を使う。
再生中に切り替えたときは、現在位置を保ち、次の末尾から新しい方式を適用する。
SE Queues は常にキュー状態とボタンを表示し、旧設定の `se_panel_collapsed` は表示に使わない（[root ADR 0271](adr/0271-foley-playback-mode-and-bottom-deck-layout.md)）。

下部デッキは、`center-toolbar` の `BGM / SE`（`toggle-bottom-deck`）で開閉する（[root ADR 0232](adr/0232-toggle-bottom-deck-from-center-toolbar.md)）。閉じている間、`ReflowMode::ThreePane` は `bottom-bgm-se-deck` と `deck-height-divider` のどちらも描かず、空いた高さを上の行に渡す。`deck_height_px` は変わらないので、開き直すと元の高さに戻る。開閉は表示だけを変え、BGM、フォーリーループ、SE キューの再生は続き、SE のショートカットも使える。閉じるときは、SE の検索の入力（`se_search_focused`）とコンテキストメニューを終える。閉じている間に鳴っているものがあれば、`center-toolbar` の右端に、押せない表示 `deck-playing-status`（`Role::Status`）を `Playing: BGM, Foley, SE` の形で出し、鳴っているものだけを並べる。BGM は `FADING OUT` の間も鳴っているものに含める。BGM のトラック、フォーリーのトラック、SE のパッドを足すか、デッキの `+ Add SE Queue` でキューを足して成功すると、デッキを開いて保存する。失敗したときと、入力ピッカーから足したときは、開閉を変えない。`ReflowMode::SinglePane` では、開閉の状態に依らず `narrow-tab-deck` でデッキを表示し、`toggle-bottom-deck` と `deck-playing-status` を出さない。
`Assets` タブの `Sfx` および `Recorded` アセット行（`asset-add-se-{id}`）からも `start_add_asset` で SE パッドを足せる。確定では、`GuiEngineBridge::add_se_button_from_asset` が対象キュー解決（未接続キュー接続または新規既定キュー生成を含む）、一意ボタン ID 採番、設定保存、および `SeLoadClip` プリロードを行い、[返事待ち](#デッキと機器の変更の送信)が終わると `se-pad-{id}` または `trigger_se_button` で再生できる（[ADR 0076](adr/0076-input-picker-foley-se-queue-and-deck-visibility.md)、[root ADR 0251](adr/0251-prepare-dropped-audio-off-ui-thread.md)）。
`InputSourceKind`（`Virtual`、`PhysicalDevice`、`Application`、`SystemAudio`、`SeQueue`、`BgmDeck`、`FoleyLoops`、および古い設定の読み込みだけに使う `LoopAudio` と `OneShotAudio`）と `OutputTargetKind`（`Virtual`、`PhysicalDevice`）は省略時に `Virtual` として後方互換を保ち、`Application` は `AppAudioSelector`（非空の `bundle_id` または `process_name`）を必須とし、`BgmDeck` と `FoleyLoops` の入力はそれぞれ 1 件までとする（[root ADR 0223](adr/0223-bgm-and-se-assets-play-through-deck-inputs.md)）。
実デバイスおよびアプリ・システム音声の取り込みは事前確保済み SPSC ロックフリーリングバッファ経由で行い、抜線・アプリ終了・音源ファイル読み込み失敗時は該当チャンネルのみを `DeviceLifecycleState::Faulted` として無音縮退させ、`PreflightReport` はマイク権限に加えて `SystemAudioPermission` を報告し、アンダーラン時は不足フレームを無音で補完して `xrun_count` を加算する。macOS の `SystemAudio` 入力は Voxid 自身を除外してシステム全体をタップし（[ADR 0013](adr/0013-physical-device-app-and-system-audio-capture.md)、[ADR 0132](adr/0132-os-output-mute-and-system-audio-tap-mute.md)）、自プロセスの CoreAudio プロセスオブジェクトを 50 ms 間隔で最大 20 回問い合わせても特定できないときは、除外なしでは開かずエラーを返して該当入力だけを `Faulted` にする。
異種クロック入力間のクロックドリフトによる遅延肥大化と xrun を防ぐため、非ダイレクト入力キャプチャの既定ブロック長は `CaptureBlockPolicy::MatchOutput`（[ADR 0203](adr/0203-capture-xrun-isolation-block-policy-and-startup-priming.md)）により `MIN_BUFFER_FRAMES..=MAX_BUFFER_FRAMES` の範囲で出力ブロック長に合わせ、`build_asrc_slot_configs_for_policy` が `DEFAULT_MAX_TARGET_FILL_FRAMES` 上限を掛けない `AsrcConfig::for_matched_io_block_frames` を選択する（`config.toml` または GUI `Settings -> Audio` で `capture_block_policy = "decoupled128"` を明示指定した場合のみ `DEFAULT_CAPTURE_BLOCK_FRAMES = 128` へ分離する、[ADR 0188](adr/0188-macos-tap-buffer-metrics-and-output-ring-fade.md)）。`CaptureProducer` はリング充填残量の目標値 `target_fill_frames`（`Decoupled128` 時は `input_block_frames.min(256)`、`MatchOutput` 時は `input_block_frames`、高水位 `high_watermark_frames >= (target_fill_frames + output_block_frames.max(input_block_frames) + input_block_frames * 2).min(ring_capacity_frames)`、倍率およびフレーム数上書きは上限なし）に鋸歯状消費補償 `sawtooth_offset_frames` を加えた参照値に対する誤差を EMA 平滑化と PI 制御で `rate_adjust`（`±0.05%` = `±500 ppm` 上限）へ反映して 48,000 Hz 入力を含む全入力を適応リサンプリングし、`CaptureBridgePool` は初回読み出し時および高水位 `high_watermark_frames` 超過時に過剰滞留を除去して読み出し後残量が `target_fill_frames` になるよう目標充填レベルへ復帰させる（[ADR 0025](adr/0025-adaptive-asrc-for-async-inputs.md)、[ADR 0108](adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md)、[ADR 0112](adr/0112-cap-asrc-target-fill-and-vc-burst-optimization.md)、[ADR 0123](adr/0123-fix-buf-512-crackling-and-low-latency.md)）。また、`CaptureBridgePool` は `SeQueue` / `BgmDeck` / `FoleyLoops`（`uses_capture_ring == false`）、動的 `enabled_flag == false` の無効スロット、および一度も供給を受けていない未供給アイドルスロット（`!has_streamed && !active && avail == 0`）を空読みせず無音出力とし、xrun を増加させない（未供給スキップは `inactive_skips` に計上）。あわせて、実機出力開始前の過剰蓄積を防ぐため、`PlatformAudioIoDriver` は `CaptureBridgePool::enable_startup_gate()` により初回 `consume_slots` 到達まで `CaptureProducer` の書き込みを待機させる（[ADR 0203](adr/0203-capture-xrun-isolation-block-policy-and-startup-priming.md)）。
macOS の出力コールバック駆動で `Match Output` を使う場合、物理出力の実周期をエンジンのフレーム数に換算する。換算値が設定上のブロック長より短い場合は、その値を入力要求と ASRC 目標に使う。
たとえば物理出力が 192 kHz・512 フレームなら、48 kHz のエンジンでは128フレーム分の周期になる。
物理出力のバッファー要求とサンプルレートは、それぞれの設定で決まる（[root ADR 0285](adr/0285-match-macos-capture-to-physical-output-period.md)）。

macOS の `OutputCallbackDirect` で `Match Output` と512フレームを設定し、FOSTEX HP-A4 が実際に44.1 kHz・512フレームでグラフを駆動する場合、有効な `SystemAudio` 入力が1本なら低遅延構成を選べる。出力は CoreAudio の ModelUID とメーカーで判定する。I/O サイクル使用率0.125、入力専用プロセスタップ32フレーム、ASRC の目標余裕64フレームを一組で適用する。開始 gate は出力要求と余裕の合計を待つ。対象外の入力と出力は既存の周期・余裕を使う。 [root ADR 0299](adr/0299-apply-validated-macos-system-audio-latency-profile.md)

候補の構築に失敗した場合は、部分構築したストリームを閉じて使用率を復元し、従来構成を一度試す。停止や再構築でも使用率を復元し、その結果を診断に残す。復元に失敗した場合は既存の障害処理へ渡す。ステータス欄の推定遅延は有効な非直結入力の ASRC 目標充填量の最大値を引き続き使う。

`decoupled128` を指定していて取り込みが出力より短い周期で動くとき、エンジンは `capture_block_policy = "match_output"` を勧める警告を出す。GUI はこの警告を `Details / Advanced` にだけ示し、これだけで `DEGRADED` にはしない（[ADR 0203](adr/0203-capture-xrun-isolation-block-policy-and-startup-priming.md)）。
定常状態の ASRC スロット（`slot.initialized && slot.asrc.enabled`）では、リング境界やバースト投入に伴うプチノイズを抑えるため、事前確保した固定長バッファと `RING_CROSSFADE_MS`（`3.0 ms`、`48,000 Hz` で `144` フレーム、`ring_crossfade_samples_for_rate` で算出）を用いて半余弦クロスフェードおよびフェードアウト・フェードインをゼロアロケーション・ロックフリーで適用する（[ADR 0183](adr/0183-capture-ring-crossfade-and-asrc-burst-smoothing.md)）。高水位超過による破棄時は先頭 `crossfade_frames.min(excess).min(avail)` フレームを退避して残余のみ `SharedRing::discard_frames` で除去し、旧ストリーム末尾と新ストリーム先頭を半余弦で合成する（多重破棄時は進行中クロスフェードを打ち切って全量除去し、`last_output_frame` からの復帰フェードインへ遷移する）。アンダーラン時は低レベル `SharedRing::read_frames` の無音埋め契約を維持したまま `CaptureBridgePool::consume_slots` 側で `prime_fade` 適用後の `last_output_frame` から `[0.0, 0.0]` へ半余弦減衰し、復帰時は減衰後の `last_output_frame` から新データへ半余弦フェードインする（`asrc.enabled == false` のスロットは [ADR 0140](adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md) のとおりフェードしない）。また、`CaptureProducer::push_interleaved_frames` は `256` フレーム分割ループの前に `update_rate_adjust` を高々 `1` 回だけ実行して全チャンクへ同一の `step` を適用し（`!asrc.enabled && source_sample_rate_hz == 48_000` の直接コピー分岐を維持）、`update_rate_adjust` は `xrun_count` 変化時に `smoothed_error` と `integral` を `ASRC_XRUN_SOFT_RESET_FACTOR`（`0.5`）倍へソフトリセットした上で、1 回の更新あたりの `rate_adjust` 変化量を `ASRC_MAX_RATE_ADJUST_SLEW_PER_UPDATE`（`2.0e-5` = `±20 ppm`）以内に制限する（[ADR 0183](adr/0183-capture-ring-crossfade-and-asrc-burst-smoothing.md)）。
`AudioIoDriver`（テスト用合成ドライバ `MemoryIoDriver` およびネイティブ駆動 `PlatformAudioIoDriver`）は `AudioGraph` の所有権を受け取ってブロック処理を駆動し、ファイル音源は制御スレッドの `WavFileDecoder` で 48,000 Hz ステレオ `Arc<[StereoFrame]>` へ事前デコードしたうえで トラックのスロットと返却リング `FileClipReturnQueue` によりゼロアロケーションで再生および解放する（[ADR 0015](adr/0015-realtime-audio-io-and-file-sources.md)）。
macOS の常駐デーモンは、メモリの不足で音声スレッドがページの読み戻しを待たないように、展開済みのクリップを `mlock` で物理メモリに固定する（[root ADR 0250](adr/0250-lock-decoded-clips-in-memory.md)）。固定するクリップは `load_file_sources` の終わりに SE、フォーリーループ、BGM の順で選び、同じ種別の中では設定の並び順に従う。大きさはクリップが触れるページの合計で数え、合計の上限は 512 MiB の固定値（`CLIP_LOCK_BUDGET_BYTES`）とする。全体が残りの上限に入らないクリップは飛ばし、次の候補を見る。設定から外れたクリップは、音声スレッドが手放すまで固定したまま上限の使用量に含め、`munlock` の後に解放する。試聴のクリップは固定しない。macOS 以外の環境と、デーモン以外のプロセスでは、固定そのものを行わない。
上限に入らないクリップと `mlock` に失敗したクリップは、固定せずに再生し、読み込みのエラーやトラックとパッドの故障として扱わない。失敗したクリップは次の `load_file_sources` で再び試す。デーモンは結果が前回と変わったときだけ `daemon.log` に `clip_lock` の 1 行を書く。行には固定したバイト数（`locked_bytes`）を含め、固定できないクリップがあれば警告とし、その種別、`id`、大きさ、理由を並べる。GUI の警告には出さない。
`PlatformAudioIoDriver` は構成に応じて駆動モード `IoClockMode`（`FullDuplexCallback`、`OutputCallbackDirect`、`TimerFallback`）を切り替え、物理出力が存在する構成では `std::thread::sleep` 中間スレッドを起動せず出力ハードウェアコールバックから直接 `AudioGraph::process_block` を駆動する（[ADR 0022](adr/0022-callback-driven-low-latency-audio-io.md)）。また `config.audio.buffer_frames` をハードウェアへ適用して実適用フレーム数・出力デバイス遅延・セーフティオフセット・有効グラフ遅延（`graph_latency_frames`）・入力デバイス遅延（`input_device_latency_frames`）・非ダイレクト入力 ASRC 目標バッファ量（`asrc_buffer_frames`）を `DeviceLatencyMetrics` へ収集し、`DirectCallbackProcessor::process_single_chunk` 経路でもブロック処理時間を `ProfilerAggregator::record_block_duration` へ記録し、GUI からのバッファサイズ変更時はリアルタイムスレッド外でストリーム停止・`AudioGraph` 回収・再起動を行う（[ADR 0023](adr/0023-hardware-buffer-size-and-latency-metrics.md)、[ADR 0108](adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md)）。`AudioGraph` と `CompiledAudioGraph` は構築時に `MAX_BUFFER_FRAMES`（`4096`）フレーム分の作業バッファを事前確保し、`set_max_block_frames` および `EngineCommand::SetMaxBlockFrames` は再割り当てを行わず事前確保範囲内で稼働上限を更新する。さらに `PlatformAudioIoDriver::start_with_config_recoverable` はデバイス未接続などの起動失敗時に所有していた `AudioGraph` を返却し、前設定へのロールバックまたは `start_timer_fallback` による `TimerFallback` 継続駆動で回復し、`GuiEngineBridge` の全ドライバ起動および再起動経路（`startup`、`update_buffer_frames`、`spawn_monitor_driver_restart`、`apply_structural_config_impl`）は `start_with_config_recoverable` 失敗時に `AudioGraph` を破棄せず `start_timer_fallback` または `AudioEngineRuntime::restore_graph` へ引き渡して `take_warnings()`（`open_macos_capture_stream` の `Result` 失敗理由および `PlatformAudioIoDriver::take_warnings()` を含む）から `VoxidApp` の `last_error`・`DEGRADED` 状態表示・`top-bar-error-banner` へ失敗理由を通知する（[ADR 0087](adr/0087-nonblocking-buffer-frame-switch.md)、[ADR 0111](adr/0111-fix-physical-device-waveform-capture-and-recovery.md)）。また、macOS 上での `coreaudiod` 再起動や AUHAL コールバック停滞に対しては、`kAudioHardwarePropertyServiceRestarted`（`'srst'`）リスナーの世代カウンタ（`coreaudio_service_restart_generation`）および `IoStallMonitor` による 500 ms コールバック停滞検知を `GuiEngineBridge::poll_ipc` と `voxid-cli` メインループで評価し、バックグラウンドスレッドで `AudioIoDriver::stop` 後に `default_device_uid(false)` を最大 50 回（100 ms 間隔）待機してハードウェア再起動または `TimerFallback` へ非ブロッキングに回復する（[ADR 0124](adr/0124-coreaudiod-restart-io-recovery.md)）。

macOS のデーモンは、使っている物理機器が消えると、そのストリームを無音にして閉じ、同じ機器が戻ったら開き直す（[ADR 0259](adr/0259-mute-and-reopen-lost-audio-devices.md)）。
無音にするのは、機器が消えると AUHAL が別の機器を選んで動き続け、選んでいない機器で音の出入りが起きるためである。
設定の `enabled` と機器の選択は変えない。

- 検知: AUHAL のストリームごとに喪失の印 `DeviceGate` を持つ。機器の `kAudioDevicePropertyDeviceIsAlive` の通知（音声ユニットを作る前に登録する）、音声ユニットの `CurrentDevice` の変更の通知、500 ms ごとの `CurrentDevice` の照合のどれかで、印を真にする。真になった印は、ストリームを閉じるまで戻らない。
- 無音: 印が真の間、出力のコールバックは機器へ渡すバッファを 0 で埋め、入力のコールバックはリングに書かない。全二重では入力も無音として扱う。音声グラフの処理は続くので、仮想出力、録音、メーターは止まらない。
- 閉じる: 最後の喪失から 1 秒後か、最初の喪失から 3 秒後の早いほうで、まとめて閉じる。主の出力の喪失では全体を開き直し、主の出力が無ければ `TimerFallback` になる。入力か追加の出力だけの喪失では、そのストリームだけを閉じる。待つ間は、コールバックの停止による復旧も、出力周期の変化による開き直しも始めない。`coreaudiod` の再起動による復旧は待たずに始める。
- 開き直す: 使えない機器がある間だけ、別のスレッドが 500 ms ごとに機器を調べる。1 秒続けて使えたら開き直し、待つ期限は設けない。主の出力では全体を、入力と追加の出力ではそのストリームだけを開く。入力だけを開くときも、主の出力の周期に合わせたキャプチャのフレーム数（[root ADR 0285](adr/0285-match-macos-capture-to-physical-output-period.md)）を使い、全体を開くときは周期を求め直す。主の出力が無い間、追加の出力は開かない。機器はあるのに開けないときは 2 秒から倍に延ばして 60 秒を上限に試し、開き直してから 60 秒以内にまた消えた機器は、1 秒の代わりに 2 秒から倍に延ばして 16 秒を上限に、続けて使えるのを待つ。起動や設定の変更のときに開けなかった物理機器も同じに扱い、権限が無い機器は待たない。
- 待つ機器: 同じ UID の機器だけを待つ。`System Default` は開いたときの機器の UID を覚え、OS の既定が変わってもその機器を待つ。OS の既定を選び直すのは、デーモンの起動のときと、利用者がその機器の設定を変えたときである。一度も開けていない `System Default` は、OS の既定の機器が現れたら開く。
- 表示と記録: 喪失を見つけた時点で `IoDiagnostics.faulted_devices` に `DeviceNotFound` として載せ、開き直したら消す。全体を開き直す間も載せ続ける。`daemon.log` には、`io_device` として `lost`（`detected_by` は `device_not_alive`、`current_device_changed`、`periodic_check`）、`not_opened`、`reopened` を、状態か理由が変わったときだけ 1 行ずつ書く。

いつ閉じ、いつ開くかは `host/device_watch.rs` の状態機械が決め、`host/io_health.rs` の `DeviceRecovery` が `PlatformAudioIoDriver` に適用する。
全体の開き直しの理由は、`io_recovery` の行に `trigger=device_lost` か `trigger=device_returned` と書く。
Windows と Linux は物理機器を開かないので、この処理は働かない。

開き直す間と、失ったストリームを閉じるのを待つ間に届いた ON/OFF は、その後で機器に当て直す（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md)、`host/io_resync.rs`）。
OFF とミュートの音は、当て直しを待たず、指令のキューを通って、グラフの次のブロックから消え始める。入力の OFF はすぐ 0 になり、ミュートなどは普段と同じ 10 ms のフェードの後に 0 になる。ノードグラフを使う構成では、入力の OFF も同じフェードをかける。

- 時機: ドライバーが戻った周回か、失ったストリームを閉じた周回で、次の IPC の要求を処理する前に行う。閉じた後に全体を開き直すときは、開き直しが今の設定を使う。
- 差: ドライバーの設定と今の設定を `id` で比べ、`enabled` が違う入力と出力だけを、OFF、ON の順に開け閉めする。差が無ければ、機器に触れない。
- 差を順に当てる途中で一度でも時計の計画が変わるときは、一つずつ開け閉めせず、差をすべて当てた設定で全体を一度だけ開き直す。
- 開けなかった機器は、当て直しでは試さず、上の「開き直す」に任せる。その機器が OFF になっていれば、待つのをやめる。
- 待つ間: 開いているストリームの喪失の印が一つでも真なら、ON/OFF の変更も当て直しも、機器に触れない。印は、機器を開け閉めする直前に毎回見る。
- 記録: 切り替わった機器だけを、`io_recovery` の行に `resynced inputs_off=mic inputs_on=line outputs_off= outputs_on=` のように書く。

開き直す間に届いた、入力の追加のような構造の変更は、`io_recovering` で断る（「入力の差し替え」、[root ADR 0279](adr/0279-add-inputs-without-stopping-other-streams.md)）。
待たせた OBS のシーンと `config.toml` は、当て直しと合わせて適用する（「復旧の終わりを待つ変更」）。

さらに `PlatformAudioIoDriver::set_block_frames` は停止中（`Idle`）に限って `block_frames` を `MIN_BUFFER_FRAMES..=MAX_BUFFER_FRAMES` へクランプ更新して `latency_metrics.actual_buffer_frames` を同期し（稼働中は `Err(EngineError::AlreadyRunning)`）、`commit_config_on_runtime_with_crossfade` の `requires_stream_rebuild == true` 経路は再起動前にこれを呼び出してドライバ層とグラフ層のブロック長を一致させる（[ADR 0180](adr/0180-buffer-size-switch-crackling-and-degraded-io.md)）。
あわせて `CaptureBridgePool::process_graph_block_with_direct` は消費フレーム数を `graph.max_block_frames()` で制限し、`DirectCallbackProcessor::process_callback` および `process_callback_interleaved` は `chunk_limit = self.max_block_frames.min(self.graph.max_block_frames())` でチャンク分割（`chunk_limit == 0` 時は対象範囲をゼロ埋めして打ち切り）し、`process_single_chunk` は `processed < frames` の末尾をフェードおよび共有メモリ・追加出力リング転送前にゼロ埋めすることで、残留サンプル混入・入力リング過剰消費・無限ループを多層に防ぐ（[ADR 0180](adr/0180-buffer-size-switch-crackling-and-degraded-io.md)）。

BGM Deck と Foley Loops は、デーモンの再生状態を、`DeckState` が持つ `DeckPlaybackView`（`features/deck_playback.rs`）に写して表示し、「不明」を「停止」と区別する（[root ADR 0238](adr/0238-gui-reflects-daemon-playback-state.md)）。

| 状態 | 見出しの右 | ボタン |
| --- | --- | --- |
| BGM が `Playing` | `PLAYING` | `Stop` |
| BGM が `FadingOut` | `FADING OUT` | `Play` |
| BGM が `Stopped` | `STOPPED` | `Play` |
| BGM が不明 | `UNKNOWN` | `Play` |
| フォーリーループが n 件（1 件以上）再生中 | `n PLAYING` | 行ごとに、再生中なら `Stop`、違えば `Play` |
| フォーリーループが 0 件で、不明の行が無い | `STOPPED` | `Play` |
| フォーリーループが 0 件で、不明の行がある | `UNKNOWN` | `Play` |

フォーリーループの行の文字は `PLAYING LOOP`、`STOPPED LOOP`、`UNKNOWN` のどれかである。
有効な入力が無いデッキは、見出しを `STOPPED` とし、操作できない `Play` と理由を出す。

- 読む時点: `poll_playback_state` が、起動して接続したときは最初の描画の前に、その後は `PLAYBACK_POLL_INTERVAL_MS`（`250 ms`）ごとに `PlaybackStatus` を送る。デーモンにつないだ GUI は、起動のときのほかは[問い合わせのスレッド](#デーモンへの問い合わせのスレッド)から送り、届いた応答をティックの中で表示に入れる。GUI の再生の操作が成功した後と、デーモンにつなぎ直した後は、次のティックで間隔を待たずに読む。つなぎ直したときは、表示をいったん不明に戻す。ウィンドウが見えない間とデーモンの再起動の途中は読まない。
- 描き直し: 表示の中身が変わったときだけ `app_dirty` を真にする。描画の中では要求を送らない。
- 操作の直後: 成功した操作の結果（`Playing`、`Fade` の停止は `FadingOut`、`Instant` の停止は `Stopped`）をすぐに表示し、`settled` が真の応答が来るまで `settled` が偽の応答を無視する。再生中のトラックの削除と入力の無効化も同じく扱う。求めたトラックが再生中でなければ、``Could not start `<トラック名>`. Its audio file may be missing or unreadable.`` を出し、デーモンの状態に合わせる。
- 選択: BGM が別のトラックの `Playing` に変わると、BGM Deck で選ばれているトラック（`DeckState` の `selected_bgm_track()`）をそのトラックに合わせる。設定には書かない。
- 不明の扱い: `Playback` ではない応答が来ると、デーモンから取り入れた状態をすべて不明に戻し、GUI の操作の結果だけが表示されていたときはそれを残す。送受信に失敗すると、すべてを不明に戻す。デーモンの状態を映していない間は、`Playback state is unavailable. Restart the daemon from the tray menu.` を出す。

ブラウザの試用版は、同じ規則で `playback_snapshot()` を直接読む。

BGM Deck の切り替え方（`Instant` か `Fade`）とフェードの長さは、デッキが写しを持たず、`desired_config.bgm_deck` の値を表示する（[root ADR 0246](adr/0246-single-source-for-overlay-and-selection-state.md)）。
そのため、外の `config.toml` の変更や設定プロファイルの切り替えで値が変わると、デッキの表示と次の操作は新しい値に従い、変更を `bridge` が断ると、デッキは設定にある値を表示し続ける。
再生、停止、曲の切り替えでは、二つの値を必ず `bridge` に渡す。切り替え方の変更はデーモンにすぐには届かず、省略するとデーモンの古い値が使われるためである。

`voxid::recording` モジュールは、事前確保済みのロックフリー SPSC リングバッファ `RecordingRing`（既定 192,000 ステレオフレーム）とバックグラウンドライター `RecordingWriter` により、オーディオスレッドでのヒープ確保・解放・ロック・ファイル I/O を 0 回に保ったまま 32-bit IEEE float WAV（`format_tag = 3`、2 チャンネル、48,000 Hz）へ録音し、停止時に `RIFF` / `data` チャンクサイズを確定する（[ADR 0026](adr/0026-audio-recording-and-output-directory.md)）。管理画面 `Settings` モーダル（`settings-panel-overlay`、幅 `700.0` px）は左サイドバー（`settings-nav-recording` / `settings-nav-assets`）と右コンテンツペインの 2 ペイン構成であり、`Recording` タブ（`SettingsTab::Recording`）の録音ターゲット選択では、`eligible_recording_targets` により `config.inputs` と `config.outputs` に存在し、`config.graph` 存在時は有効エッジが 1 本以上接続されたエンドポイントノードを持つ入出力を抽出し、`Input: {display_name}` / `Bus: {display_name}`（空白のみの場合は内部 ID、選択可能候補内で同名重複時のみ末尾に `({id})` を併記）で表示し、出力先入力欄（`recording-dir-input`）・`"Browse..."` ボタン（`recording-choose-folder`）・`Reset Default`・`Save` を備える（[ADR 0074](adr/0074-recording-target-filter-and-display-names.md)、[ADR 0090](adr/0090-off-device-mutes-only-not-removed.md)、[ADR 0128](adr/0128-settings-modal-sidebar-and-asset-directories.md)）。`Assets` タブ（`SettingsTab::Assets`）では `BGM` / `SFX` / `Recorded` カテゴリごとに `VoxidConfig::assets.asset_dirs` の複数ディレクトリを一覧表示・削除（`Remove`）・追加（テキスト入力 `settings-assets-dir-input` + `Add` または `+ Add Folder` ピッカー）でき、前後空白・非ルート末尾スラッシュ除去・`\`→`/` 正規化と空・NUL・`..` 拒否および重複排除を行った上で `GuiEngineBridge::save_asset_dirs` により `config.toml` へ即時永続化し、`AudioAssetCatalog` を再スキャンして反映する（[ADR 0128](adr/0128-settings-modal-sidebar-and-asset-directories.md)）。また、`Settings` モーダルはサイドバーおよび各操作ボタンを `flex_shrink_0()` で保護し、右ペイン・入力欄・パス表示行へ `min_w(px(0.0))` と `overflow_hidden()`（エラー表示行へ `w_full().min_w(px(0.0))`）を適用して幅 `700.0` px 枠内へ収めるとともに、`Assets` タブの `settings-assets-dir-input` が空または空白のみのときは `Add` ボタン（`settings-assets-add-path`）を `pill_button_disabled` で無効化し Enter キー押下も no-op とする（[ADR 0137](adr/0137-fix-settings-assets-layout-and-empty-add.md)）。`OFF`（`enabled == false` および `node.enabled == false`）は削除や切断ではなく一時的なミュートとして扱い、接続済みである限り候補除外・`MonitorOutput` フォールバック・録音拒否の対象にせず通常ラベルのまま保持して無音から録音を開始し、削除済みまたはグラフ未接続のターゲットのみ設定パネル表示・保存・`resolve_effective_recording_target`・`edit::remove_device` で `MonitorOutput` へフォールバックし、`AudioEngineRuntime::resolve_recording_tap` は `EngineError::InvalidConfig` で拒否する（[ADR 0090](adr/0090-off-device-mutes-only-not-removed.md)）。GUI では録音停止と同時に `AudioEngineStatus.recording_output_path` を `AudioAssetCatalog::upsert_recorded_path` で即時登録し、`asset_scan_generation` と `pending_recorded_paths` により古い非同期スキャン結果の上書きを防ぎながら左サイドバーを `Assets` タブの `Recorded` フィルタへ自動切り替えするほか、外部ドロップ取り込み時も `GuiEngineBridge::asset_scan_spec` を共有し、IPC 経由の録音停止も `take_ipc_recording_update` と `tick_ui` で即座に反映する（[ADR 0070](adr/0070-register-recorded-audio-into-assets.md)）。既定保存先は macOS で `$HOME/Downloads`、Windows で `%USERPROFILE%\Downloads`、Linux で `$XDG_DOWNLOAD_DIR` または `$HOME/Downloads`、その他は `recordings` とし、`wasm32` では非致命エラーまたは GUI 案内で安全に縮退する。

録音中の WAV は、次のように異常終了に備える（[root ADR 0233](adr/0233-crash-safe-recording-wav-header.md)）。

- 書き出しスレッドは、48,000 フレーム（1 秒）以上を書くたびにヘッダーを書き直す。録音中のファイルをほかのソフトで開くと、最後に更新した時点までの長さに見える。
- 前回の同期から 480,000 フレーム（10 秒）以上を書いた後、リングが空になった時点でヘッダーを書き直して `sync_data` を呼ぶ。1 回の同期に 1 秒以上かかったら、その録音では以後の定期の同期をやめる。
- 定期の更新か同期が失敗しても録音を続け、`RecordingSummary::checkpoint_failures` に数え、録音ごとに最初の 1 回だけ標準エラーへ警告する。書き込み位置をデータの末尾へ戻せないときは、録音をエラーで終える。
- サンプルの書き込みが失敗したときは、書き終えたフレーム数でヘッダーを更新してから、元のエラーを返す。
- GUI の波形エディタは、録音中のファイルを開かず、録音中である旨を `recording_status_notice` に表示する。

長時間の録音は、各 WAV がヘッダー込みで 4 GiB に達する前に、フレーム境界で次の WAV に切り替わる（[root ADR 0270](adr/0270-roll-over-recording-wav-at-four-gib.md)）。
先頭ファイルは通常の名前で保存し、2 ファイル目からは同じ名前の末尾に `-part-0002` からの連番を付ける。
既存のファイルがある番号は飛ばす。
現在のファイルを同期して確定した後、残りのフレームがあるときに次のファイルを作る。
切り替えに失敗したときは録音エラーを通知し、確定済みのファイルを保持する。
異常終了後は `voxid record repair` でファイルごとに診断して修復できる。

ファイルが切り替わっても録音時間、ドロップ数、ライブ波形は同じ録音として続く。
ステータスは書き込み中のファイルのパスを返す。
GUI は開始時のファイルのパスを使い、デーモンとの再接続後も同じ録音に保留中の停止操作を送る。
開始時のパスを返さない旧デーモンでは、従来の出力パスで照合する。
旧クライアントにも書き込み中のパスを返す。
分割をまたいで波形履歴と保留中の停止操作を引き継ぐには、開始時のパスを受け取れる GUI が必要である。

録音中の波形は、書き出しスレッドが WAV に書いたサンプルから作る（[root ADR 0237](adr/0237-live-recording-waveform-row.md)）。

- `RecordingWriter::start_with_waveform` は、書き込みに成功した 96 フレームごとに、ほかの波形と同じ `Bs1770MeteringTap` で `WaveformBucket` を一つ作る。96 フレームに満たない末尾と、書き込みに失敗したサンプルからは作らない。`RecordingWriter::start` はバケットを作らない。
- バケットは、録音ごとに作る `WaveformRing`（`RECORDING_WAVEFORM_RING_BUCKETS` = 2,048 個）に積む。満杯のときは捨て、WAV の書き込みを待たせない。WAV の中身は、バケットの有無で変わらない。
- `AudioEngineRuntime::drain_waveform_buckets` は、音声グラフのリングに続けて録音のリングを取り出す。止めた後に残ったバケットも渡し、次の録音を始めるときに前の録音のリングを捨てる。
- その先の共有メモリと `PollTelemetry` は、ほかの波形と同じ経路を使う。

`Assets` タブ各行の `Edit` ボタンおよび録音停止後の `Edit Latest` ボタンから開く非破壊フォーリー波形エディタモーダル（`WaveformEditorSession`、Undo/Redo 上限 64 段）を備え、非リアルタイムスレッドで動作する pure-Rust マルチフォーマットデコーダ `SymphoniaAudioDecoder`（WAV、FLAC、MP3、Ogg Vorbis、AAC/M4A 対応、パスおよびインメモリバイト列 `decode_bytes` 対応）で 48,000 Hz ステレオ `DecodedAudioClip` へ展開した上で、`voxid::engine::audio_edit` の純粋関数群によりトリム、区間カット、無音区間自動検出（`-48.0 dBFS`、10 ms 余白）、フェードイン・フェードアウト、オフラインパラメトリック EQ（`Flat` / `FoleyRumbleCut` / `VoicePresence` / `CrispFoley` プリセットおよび最大 8 バンド調整）、波形列デシメーション、および `encode_export_audio` によるマルチフォーマット書き出し（`AudioExportFormat::WavF32`、pure-Rust 24-bit ロスレス `AudioExportFormat::Flac`、および非対応ターゲット・形式での `AudioExportError::UnsupportedExportFormat` 明示エラー）を行う（[ADR 0063](adr/0063-foley-waveform-editor-trim-and-eq.md)、[ADR 0126](adr/0126-major-audio-format-support.md)）。試聴再生は、選んだ範囲と EQ を反映した音を、別のスレッドで実行時ディレクトリの `preview/<プロセス ID>-<連番>.wav`（32 ビット浮動小数点、Unix ではディレクトリが `0o700`、ファイルが `0o600`）に書き、そのパスを `PreviewPlay` でデーモンに送って、録音タップ後の `monitor` 出力へ加算する（[root ADR 0230](adr/0230-daemon-asset-preview-over-ipc.md)）。確定保存は `voxid::fs::save_edited_audio` の新規保存（`<stem>-edited.<ext>` 重複回避）または同一拡張子時のみ `.bak` バックアップ生成後の原子的置換（`OverwriteWithBackup`）を提供して、上書き時は参照中のデッキのトラックと `SeButton` のクリップを再読込する（[ADR 0063](adr/0063-foley-waveform-editor-trim-and-eq.md)、[ADR 0126](adr/0126-major-audio-format-support.md)）。
macOS CoreAudio では、有効な物理入力とマスター物理出力が同一物理デバイス UID の場合に単一の全二重 `AUHAL` ストリーム（`MacOsFullDuplexStream`、入力バス 1 と出力バス 0 を同時有効化）で入力 SPSC リングを介さず同期処理し、`open_recoverable` では `K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE` の設定後に `device_sample_rate(dev_id)`（0 の場合は `SAMPLE_RATE_HZ`）を用いて Bus 1 `K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT` を設定したうえでコールバックを開始し、異種 UID の入力のみ従来の SPSC リング経由で同じブロックへ統合し、`IoDriverStats` および `AudioEngineStatus` に稼働中の `clock_mode` を報告する（[ADR 0111](adr/0111-fix-physical-device-waveform-capture-and-recovery.md)）。また、`MacOsDirectOutputDriver` および `MacOsFullDuplexStream` は同一 `dev_id` への `set_device_buffer_frame_size` を最大 1 回に抑え、全二重時の入力遅延は読み取り専用の `query_device_latency_for_scope` を `configure_full_duplex_metrics_with` 経由で取得する。`MacOsProcessTapStream` と `MacOsInputStream` は開通時の `DeviceLatencyMetrics`（非指定時は読み取り専用の `query_device_buffer_and_latency_metrics`）と `requested_buffer_frames` を保持し、`MacOsCaptureStream::{latency_metrics, actual_buffer_frames, device_latency_frames}` が `AuHal` と `ProcessTap` の双方から実測値を返す。`PlatformAudioIoDriver` は `IoDriverStats` と IPC `StatusResp` レイアウトを変更せずに `capture_stream_metrics()` と `capture_actual_buffer_frames()` を保持し（`stop()` でクリア）、要求値不一致や `Decoupled128` 下の短周期動作を `warnings` へ記録する（[ADR 0188](adr/0188-macos-tap-buffer-metrics-and-output-ring-fade.md)）。
左サイドバー上部の警告バナーは `format_preflight_warning_for_gui(self.platform, warning)` で `sudo` や `voxid: warning:` 接頭辞を含まない案内文を描画し、`PreflightReport` の項目ごとに `Install Driver`、`Update Driver`、`Request Access`、`Open System Settings`（`Privacy_Microphone` または `Privacy_ScreenCapture` へ遷移）、およびヘッダの `Refresh` ボタンを備える。
Linux で `PipeWireStatus::Unreachable` の場合は `evaluate_preflight` が仮想デバイス件数によらず `PreflightWarning::PipeWireUnavailable { reason }` を出力し、`GuiEngineBridge::driver_status` は `self.platform == Platform::Linux` のときだけ PipeWire 状態を検査し、GUI バナーは `sudo`・`pkexec`・`Voxid.driver` を含めず `Refresh` ボタンのみを提示する（[ADR 0190](adr/0190-linux-pipewire-native-dynamic-virtual-nodes.md)）。
あわせて `Settings` モーダルに `SettingsTab::Driver`（`settings-nav-driver`）を追加し、`Compatibility` に応じた導入・更新・確認モーダル（`ConsentAction::UninstallDriver`）経由の非同期アンインストール操作とモーダル内ステータス表示（`preflight_status_message`）を提供し、導入とアンインストールを `is_driver_operation_in_progress` で相互排他する（[ADR 0189](adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)）。
`Compatibility::NotApplicable` ではドライバ操作ボタン（`settings-driver-install-btn`、`settings-driver-update-btn`、`settings-driver-uninstall-btn`）をすべて無効化する（[ADR 0189](adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)）。
また、`SettingsTab::Driver` には仮想デバイスの OS 側向き案内 `settings-driver-direction-guide` と `"Add Virtual I/O Pair"` ボタン（`settings-driver-add-virtual-pair-btn`）を配置し、`!op_in_progress && !self.trial_banner.is_native_only_disabled() && self.bridge.is_some()` かつ `Compatibility::Compatible`（または `Compatibility::NotApplicable && self.driver.platform() == Platform::Linux && matches!(self.driver.status().pipewire, Some(PipeWireStatus::Connected { .. }))`）のときのみ有効化して `add_virtual_io_pair()` を呼び、未導入・プロトコル不一致・PipeWire 未到達または未確認・`bridge == None`・`BrowserDemo` 時には無効表示とし、ブリッジの自動初期化や `config.toml` の自動生成を行わない（[root ADR 0218](adr/0218-bootstrap-default-config-on-clean-install.md)、[root ADR 0221](adr/0221-virtual-io-os-direction-labels-and-pair-action.md)）。
ドライバ導入と削除は `GuiDriverInstaller`（本番実装 `OsascriptDriverInstaller` は `spawn_install` / `spawn_uninstall` によりバックグラウンドスレッドで `/usr/bin/osascript` の `with administrator privileges` 認証ダイアログや未生成開発環境での `scripts/macos/build-driver-bundle.sh` を非同期実行し、`build_osascript_uninstall_script` と `build_osascript_install_script` がパス引数へ `shell_single_quote` と `applescript_escape` を適用し、導入にはいつも `--force` を付ける（[root ADR 0248](adr/0248-skip-reinstalling-identical-hal-driver.md)））経由で行われ、500 ms 経過後は `LoadingTracker` スピナーを表示しつつ `tick_loading` ポーリングで結果を回収し、完了後およびウィンドウ再アクティブ時に `PreflightReport` と `driver_status` を再評価する（[ADR 0014](adr/0014-gui-driver-install-and-permission-actions.md)、[ADR 0062](adr/0062-async-driver-install-nonblocking-ui.md)、[ADR 0189](adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)）。
Windows 版 `voxid-gui` は `#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]` を宣言してコンソールウィンドウの起動を抑止し、`WindowsDriverInstaller`、`WindowsDriverProbe` 注入、`CREATE_NO_WINDOW` 子プロセス設定、およびプラットフォーム別確認モーダル文言（`ConsentPromptState::uninstall_driver_for`）を使用する（[ADR 0191](adr/0191-windows-virtual-audio-driver-and-terminal-free-installer.md)）。
また、macOS マイク権限要求（`macos_tcc::request_microphone_access`）は `BLOCK_HAS_COPY_DISPOSE` 付きの `copy_helper`・`dispose_helper` と `RawArcGuard` で `Arc` 参照カウントを厳密に管理し、macOS Dock アイコン生成（`set_macos_dock_icon`）は `create_owned_cg_data_provider` と `release_cg_data_box` により `CGDataProviderRelease` と連動してバッファを 1 回だけ解放し、GUI のフォルダ選択ダイアログ（`choose_asset_folder` / `choose_recording_folder`）は `pick_directory_via_system_dialog` 経由で `/usr/bin/osascript` または固定絶対パス候補 `TRUSTED_ZENITY_PATHS`（`resolve_trusted_binary_path`）のみを起動する（[ADR 0186](adr/0186-harden-shm-ipc-tcc-and-coreaudio-safety.md)）。
左サイドバー下部のミキサーインスペクタでは、`self.desired_config` から対象チャンネルの `source_kind` / `target_kind` を参照して `insp-title-dev` の役割見出しを仮想入力で `"Virtual Input (OS Output)"`、仮想出力で `"Virtual Output (OS Input)"`、物理出力で `"Physical Output"`、非仮想入力または種別未取得の入力で `"Input"`、種別未取得の出力で `"Output"` として描画し、仮想入力・仮想出力選択時のみ補足行 `insp-virtual-direction-hint` で OS 側向きを案内する（`self.bridge == None` 時も含めて同一規則を適用し、左サイドバーの `virtual-outputs-header` は表示文言 `"Virtual Outputs"` を維持してホバーツールチップで OS 側向きを案内し、`Route to Virtual Outputs:` の見出し文言も維持する。[root ADR 0221](adr/0221-virtual-io-os-direction-labels-and-pair-action.md)）。あわせて、選択中の入出力デバイスおよびグループの表示名のインライン編集（`Enter` 確定・`Escape` キャンセル・空白文字のみの名前拒否。左サイドバーの行では、編集中は `S`・`D`・削除など行末のコントロールを隠し、入力欄と `Save`・`Cancel` に幅を空ける。[ADR 0012](adr/0012-gui-drag-group-and-device-rename.md)、[ADR 0032](adr/0032-sidebar-channel-context-menu-and-double-click-rename.md)）、Out グループ選択時の `ON`/`OFF`（`insp-grp-en`）および `Monitor` トグル（[ADR 0089](adr/0089-sidebar-output-channel-groups.md)、[ADR 0110](adr/0110-unify-on-off-toggle-presentation-and-active-color.md)）、入力チャンネルモード（`Stereo`、`Mono L`、`Mono R`、`Mono Sum`、[ADR 0077](adr/0077-input-mono-channel-routing-to-stereo.md)）、`SystemAudio` 選択時の `Mute OS Direct` トグル（`insp-sys-mute-direct`：`InputDevice::mute_system_output` により `CATapDescription` へ `CaTapMuteBehavior::Muted` を設定し、`setMuteBehavior:` 非対応環境ではエラーを報告、[ADR 0132](adr/0132-os-output-mute-and-system-audio-tap-mute.md)）、ゲイン（`-60.0` から `12.0` dB）、ステレオ定位（`-1.0` から `1.0`）、ディレイ補正（`0.0` から `500.0` ms）、位相反転、変換バイパス、および出力バスごとのセンド設定（`Route to Virtual Outputs:` の各行は `aligned_route_header_with_widths` / `aligned_route_row_responsive` / `route_column_toggle` と `effective_route_text_spacing()`（現行 `None`）により通常 `1.0x` 倍率かつ `330.0` px サイドバー内で右側操作列 `in-route-controls-*` を `ON`/`OFF` `44.0` px・`Pre`/`Post` `52.0` px・`-3`/`+3` 各 `36.0` px・間隔 `4.0` px の合計 `180.0` px で 1 行に固定整列し、未接続行は同幅スペーサを保持し、左側出力名 `in-route-label-*` は省略表示と `with_truncated_tooltip` を備える。[root ADR 0195](adr/0195-inspector-routing-alignment-and-labeled-toolbars.md)、[root ADR 0216](adr/0216-fix-inspector-route-row-wrap-and-divider-chrome.md)）を編集でき、数値は許容範囲へクランプされる。インスペクタ上端の水平スプリッタ（`inspector-height-divider`）をドラッグして高さを `280.0`〜`720.0` px の範囲で調整でき、上側のチャンネル一覧には最小高さ `120.0` px が常に残る。確定した高さは `UiLayoutConfig::inspector_height_px` としてデバウンス保存および終了時フラッシュで永続化され、再起動時に復元される（[ADR 0084](adr/0084-draggable-sidebar-inspector-height.md)）。

`Assets` タブとフォーリー波形エディタの試聴の間、GUI は次のように動く（[root ADR 0230](adr/0230-daemon-asset-preview-over-ipc.md)）。

- `poll_ipc` が 100 ms（`PREVIEW_POLL_INTERVAL`）以上の間隔で `PreviewStatus` を送る。ウィンドウが見えないときも続け、試聴していないときは送らない。
- 一時の WAV は、`phase` が `Loading` でなくなったとき、停止か切り替えをしたとき、要求が失敗したとき、`shutdown` のときに消す。落ちた GUI が残したファイルは、更新から 1 時間を過ぎたものを次の書き込みの前に消す。
- 書き込みの間と `Loading` の間も、エディタは試聴中として扱う。再生位置は、最後の `cursor_frames` に受けてからの経過時間のぶんを足した値で、`total_frames` を超えない。
- `Ended`、`Stopped`、`Failed` を受けるか要求が失敗すると、`Play` の表示に戻す。失敗の文、古いデーモンの再起動の案内、モニターの出力先が使えない案内（一つの試聴につき一度）は `last_error` に出す。
- `wasm32` ではデーモンを使わず、インプロセスの `AudioEngineRuntime` に `LoadPreviewClip` と `StopPreview` を送る。

中央ペインでは、最上部のモードツールバー（`center-toolbar`：左から `Waveform`、`Node Editor`、`EQ`、`BGM / SE`（`toggle-bottom-deck`）、`Split` の順に配置し、`BGM / SE` は下部デッキを開閉してその状態を `aria_toggled` で読み上げに渡し（[root ADR 0232](adr/0232-toggle-bottom-deck-from-center-toolbar.md)）、`Waveform` と `Node Editor` は最低 1 ペイン維持のトグル動作として `Split` 時には `Waveform`・`Node Editor`・`Split` の 3 ボタンを同時点灯する、[ADR 0102](adr/0102-center-pane-toggle-buttons-and-split-right.md)）と波形表示領域直上の波形ツールバー（`waveform-toolbar`）を分離し、`labeled_toolbar_row` / `toolbar_group` / `toolbar_divider` による 2 段のラベル付きレイアウト（上段: `Channels:`、`Range:`、および非ブラウザ試用モード時の `Buffer:`、下段: `Time Zoom:` と `Amp Zoom:`、[root ADR 0195](adr/0195-inspector-routing-alignment-and-labeled-toolbars.md)）で構成し、`Waveform2D` および `Split` モードの波形スクロール領域直上で `gpui::canvas` を用いた縦並び 2D 波形ビューに対して `Enabled Only` トグル（`waveform-enabled-only`、`toggle_waveform_enabled_only` により `WaveformScope::EnabledOnly` と `WaveformScope::All` を交互に切り替え、オン時はチャンネル自身の有効状態に加えて所属グループが有効かつ非ミュート（`g.enabled && !g.mute`）であるチャンネルのみを表示する。[ADR 0100](adr/0100-enabled-only-waveform-excludes-muted-group.md)）、`All`、`Selected`（いずれのスコープでも `config.graph` 上に対応するエンドポイントノードが存在しないチャンネル（`ChannelMixerState::has_graph_node == false`）を波形一覧から除外し、左サイドバー・`config.inputs`・`config.outputs` には保持しつつ、`Undo` やノード再配置で復帰させる。デバイス `OFF` や `FileMissing` では `has_graph_node == true` を維持する。[root ADR 0205](adr/0205-waveform-excludes-removed-graph-nodes-and-nonpersistent-preview.md)）、時間軸（`100 ms`、`250 ms`、`500 ms`、`2 s`、`10 s`）、更新を一時停止するフリーズトグル、および非ブラウザ試用モード時のバッファサイズプリセット切り替え（`waveform-buffer-presets`：`Buffer:` と `64` / `128` / `256` / `512` フレーム、[ADR 0023](adr/0023-hardware-buffer-size-and-latency-metrics.md)）を切り替えられる（`GuiEngineBridge::begin_buffer_frames_switch` は接続先のデーモンへ同期で適用して `Ok(false)` を返し（GUI は I/O ドライバを持たない、[root ADR 0226](adr/0226-gui-always-attaches-to-daemon.md)）、注入されたワーカーの結果は `tick_loading()` で回収し、進行中はプリセットボタンを `pill_button_disabled` として二重押下を防ぎつつ 500 ms 超過時にローディングスピナーを表示し、成功時のみ `config.toml` へ即時保存して失敗時は `last_error` と `top-bar-error-banner` へ通知し、アクティブプリセット判定には切替中ターゲット値または `bridge.config().audio.buffer_frames` を優先して設定値と実測値が乖離した状態でも同一プリセットの再適用を許可する。`AttachedClient` 環境では `GuiEngineBridge::set_buffer_frames` がアイドル状態の `PlatformAudioIoDriver` を装着せず `self.config` を先行書き換えせずに `IpcRequest::CommitConfig` をデーモンへ送信し、成功時のみ `self.config`・`self.config_revision`・`config.toml` を更新して失敗時はこれらを変更せず `Err` を `last_error` へ通知する。[ADR 0072](adr/0072-immediate-config-save-on-edit.md)、[ADR 0087](adr/0087-nonblocking-buffer-frame-switch.md)、[ADR 0119](adr/0119-group-context-menu-and-buffer-preset-sync.md)、[ADR 0180](adr/0180-buffer-size-switch-crackling-and-degraded-io.md)）。（`NodeEditor` モードでは `waveform-toolbar` を非表示とし、両ツールバーは狭幅時に `flex_wrap()` と `flex_shrink_0()` で最小ターゲットサイズを保ったまま折り返す、[ADR 0056](adr/0056-wcag-target-size-typography-and-se-filter-layout.md)、[ADR 0071](adr/0071-move-enabled-only-toggle-above-waveform.md)、[ADR 0082](adr/0082-top-bar-buf-and-show-voice-layout.md)）。また `waveform-toolbar` には共通ビルダー `render_zoom_controls`（固定リセットラベル `"Reset 100%"`）を 2 組配置し、1 組目の `Time Zoom:` は水平時間ズーム（`waveform-time-zoom-*`、`0.25x`〜`8.0x`、等幅の実効時間幅表示 `waveform-time-window-readout` 付き、`UiLayoutConfig::waveform_time_zoom` へ永続化）を、2 組目の `Amp Zoom:` は垂直振幅ズーム（`waveform-zoom-*`、`0.25x`〜`4.0x`、`UiLayoutConfig::waveform_zoom` へ永続化）を独立して操作する。波形領域（キャンバス上を含む）の無修飾スクロールは親コンテナの縦スクロールへ透過し、`Cmd`/`Ctrl` + スクロール（`Shift` なし）で水平時間ズーム（`effective_waveform_bucket_count`）、`Shift` + スクロール（macOS 横軸変換を含む）で垂直振幅ズーム（`waveform_amplitude_ratio`）を更新して伝播を抑止する（[ADR 0144](adr/0144-waveform-zoom-and-node-editor-reset-button.md)、[ADR 0149](adr/0149-waveform-canvas-scroll-zoom-and-toolbar-click.md)、[ADR 0151](adr/0151-unify-zoom-controls-between-waveform-and-node-editor.md)、[ADR 0153](adr/0153-waveform-vertical-amplitude-zoom.md)、[ADR 0165](adr/0165-high-resolution-waveform-zoom-and-detail.md)、[ADR 0214](adr/0214-restore-waveform-vertical-scroll-and-modifier-zoom.md)）。
各トラックには dBFS グリッド、ステレオ L と R に分離した半透明ピークエンベロープ帯・ピーク内へクランプした RMS コア帯（`WAVE_RMS_L` / `WAVE_RMS_R`）・拡大時のピークキャップおよび線形補間サブ列（`window.paint_quad` のみを使用、`plan_waveform_render_budget` で列幅 `1.0` / `2.0` / `4.0` px と 1 トラック最大 `768` 列、全トラック合計 `WAVEFORM_FRAME_QUAD_BUDGET = 4_608` quad 以下へ適応制御、[ADR 0165](adr/0165-high-resolution-waveform-zoom-and-detail.md)）、等幅フォント（`"Menlo"`）と 6 文字右揃え（`format_meter_readout`、25 文字固定）で描画される True Peak（dBTP）および瞬間ラウドネス（LUFS）（[ADR 0143](adr/0143-monospace-fixed-width-meter-readouts.md)）、およびクリックで手動リセットできる CLIP ラッチ表示を備える。波形キャンバスと縦型メーターを並べる行の高さは `waveform_meter_row_height_px` が文字サイズの倍率 `ui_text_scale` から決め、目盛り 5 行と `In` / `Out` の行がメーターの枠に収まる高さ（倍率 `1.0` で `102` px、`2.0` で `193` px）とする（[root ADR 0231](adr/0231-node-frame-on-state-and-meter-label-clipping.md)）。

録音中は、波形ビューの先頭に録音の行を一つ出す（[root ADR 0237](adr/0237-live-recording-waveform-row.md)）。

- 行は、`audio_status.recording_active` が真で波形ビューを表示しているときに出す。`All`、`Enabled Only`、`Selected Only` の絞り込みとチャンネルの数には従わない。チャンネルが無いときの案内のカードは、録音の行の下に出す。
- 見出しは `Recording: <ファイル名>` とする。数値、`CLIP`、波形は、ほかの行と同じ関数で描き、時間幅、拡大率、`Freeze`、更新の間隔に従う。縦型メーターは出さず、同じ幅を空けて時間の位置をそろえる。
- 録音の行も `WAVEFORM_FRAME_QUAD_BUDGET` を分け合う行の数（`waveform_row_count`）に含める。
- 履歴は、いまの録音のものだけを持つ。`tick_waveform` は始めに録音の状態とファイルのパスを前回と比べ、変化があれば録音の行の履歴を消す。録音中でないときに届いた `RECORDING_CHANNEL_ID` のバケットは捨てる。設定を読み直しても、録音の行の履歴は残す。

`WaveformRing`（容量 `WAVEFORM_RING_CAPACITY = 8_192`）はオーディオスレッドから動的メモリ確保とロックなしで 2 ms サブバケット `WaveformBucket` を供給し、UI 側はチャンネルあたり最大 `MAX_HISTORY_BUCKETS = 5_000` バケット（10 s 分）を保持する。
中央ペイン下部のパラメトリック EQ パネルは `Master EQ` 専用であり、左サイドバーのチャンネル選択にかかわらず常に `VoxidConfig::master_eq` のみを表示および編集する（個別の経路 EQ はノードエディタ上の `Equalizer` ノードで編集し、既存 `config.toml` の `InputDevice::eq` と `OutputDevice::eq` は読み込みおよび DSP エンジン処理の後方互換性のみを維持する、[ADR 0073](adr/0073-remove-device-eq-panel-tab.md)）。同パネルでは、`20 Hz`〜`20 kHz` の対数横軸に対して `eq_freq_to_norm_x` と `eq_norm_x_to_freq` でカーブ・ハンドル・ドラッグ座標を共通写像し、カーブキャンバス（`eq-curve-box`）内に 1-2-5 系列の 8 本の内部周波数グリッド線（主目盛り `100` / `1k` / `10k` Hz、補助目盛り `50` / `200` / `500` / `2k` / `5k` Hz）を描画するとともに、キャンバス外側の専用横軸帯 `eq-freq-axis` に `20`〜`20k` の周波数ラベルを狭幅時の優先度間引きと最小余白 `8.0` px の規則で配置して `eq_curve_bounds` の操作座標系を維持する（[ADR 0068](adr/0068-eq-panel-frequency-axis-labels.md)）。

中央ペインの表示モードは `Waveform2D`、`NodeEditor`、および `Split` を切り替えられる（[ADR 0011](adr/0011-node-editor-audio-graph.md)）。ノードエディタ上部のサブツールバー（`node-editor-toolbar`）も 2 段のラベル付きレイアウト（上段: `Add Node:` と `Group:`、下段: 配線中・選択中のみ表示する `Selection:`、`History:`、`Layout:`、標準ピルパディングの `Chain:`、および `Zoom:`）で構成し、波形ツールバーと共通の `crate::ui::controls::render_zoom_controls` を用いて、現在の倍率表示（`zoom-level-label`）とは別に `"Reset 100%"` 固定ラベルの `zoom-reset` ボタンを備え、クリックで `graph_zoom = 1.0` および `graph_pan = (0.0, 0.0)` へ戻す（[ADR 0144](adr/0144-waveform-zoom-and-node-editor-reset-button.md)、[ADR 0151](adr/0151-unify-zoom-controls-between-waveform-and-node-editor.md)、[root ADR 0195](adr/0195-inspector-routing-alignment-and-labeled-toolbars.md)）。倍率表示の `100%` は、今の文字サイズ（`ui_text_scale`）に合った標準の大きさを表す。表示する数値は `graph_zoom` で、文字サイズを変えても変わらない（[root ADR 0239](adr/0239-scale-node-positions-with-text-size.md)）。
ノードエディタでは `Input`・`Output` 端点と中間処理ノード（`GainPan`、`Delay`、`VoiceConversion`、`VoiceProfile`、`BinauralPanner`、`Reverb`、`VoiceIsolation`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`Splitter`、`Mixer`）をキャンバス上で配置・移動・配線・削除でき、サイドバーの入出力チャンネル（`DraggedChannel`）およびアセット（`DraggedAsset`）をキャンバスへ直接ドロップしてドロップ位置の座標へノードを配置・移動でき、選択したノードおよびエッジは左サイドバー下部のインスペクタと連動する（[ADR 0019](adr/0019-audio-asset-browser-and-drag-to-input.md)）。左サイドバーの `Devices` タブにおける入出力チャンネルの有効／無効切り替え（`set_input_enabled`・`set_bus_enabled`）とノードエディタ上の `Input`・`Output` ノードの有効／無効切り替え（`set_graph_node_enabled_with_undo`・`edit::set_graph_node_enabled`）は、`apply_structural_config` を伴わない非構造ライブ操作として同一 `device_id` の全エンドポイントノード・デバイス設定・`VoxidShellState`・`Enabled Only` 波形表示・オーディオエンジン間で即座に双方向同期し、`set_graph` と `undo_config` / `redo_config` 実行時にもグラフ上の `Input`・`Output` ノードの `enabled` をデバイス設定と `VoxidShellState` へ反映する（[ADR 0109](adr/0109-sync-device-enabled-between-sidebar-and-node-editor.md)）。さらに、`GraphBus` は `master_gain_linear` を保持してミュート解除時（ミュート中の `SetBusGainDb` 変更を含む）に元のリニアゲインへ復元し、`PlatformAudioIoDriver`・`IoClockPlan`・`VirtualShmIo`・`DirectCallbackProcessor` は初期状態で `enabled == false` のチャネルに対してもスロット・共有メモリ・追加出力リングを事前確保する一方、OS キャプチャ／追加出力ストリーム自体は `enabled == true` のデバイスのみを開き、`SetInputEnabled` に応じて制御スレッドから動的に開閉する（[ADR 0140](adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)）。また、入出力同一物理デバイスのネイティブサンプルレートが `48,000 Hz` と異なる場合、`MacOsFullDuplexStream` は異レート構成を避けて `OutputCallbackDirect` へフォールバックし、コンパイル済みグラフ経路の `AudioGraph::process_block` は `SoloMode::Pfl`（フェーダ前）・`SoloMode::Afl`（フェーダ後）・`group_solo` を `monitor` へ加算して `!any_solo` 時のみバスモニターを出力し、`voxid::host` の IPC の処理（`crates/voxid/src/host/dispatch.rs`）は `DevicesMute`・`BusMute`・`GroupEnabled` 等のライブパラメータ操作を構造変更から分離して直接 `EngineCommand` として処理する（[root ADR 0226](adr/0226-gui-always-attaches-to-daemon.md)、[ADR 0129](adr/0129-fix-device-mute-mon-audio-and-waveform-drop.md)、[ADR 0140](adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)）。
キャンバスの空白部分を左クリック（押下から離上までの移動距離が `4.0` px 以下）したとき、および `Shift` なしの矩形選択で 0 件にヒットしたときは、`clear_graph_selection` によりノード・エッジ・グループ選択、配線待機状態、およびコンテキストメニューをすべて解除し、下部インスペクタ（`node-inline-inspector`）とフローティングパネル（`inline-graph-param-panel`）を非表示にする（[ADR 0093](adr/0093-node-editor-empty-click-deselect.md)）。ノード選択（左クリック・Shift+左クリック・右クリック）・グループ枠クリック・エッジの左クリックと右クリックは互いに排他的に切り替わり、矩形選択でノードとグループが同時に交差した場合はノード選択を優先してグループ選択を解除する（[ADR 0114](adr/0114-node-editor-selection-exclusivity-and-group-drop.md)）。一方、移動距離が `4.0` px を超えるパンドラッグ時は既存の選択状態と配線待機状態を保持する。

ノードエディタの選択は、なし、ノード、エッジ、グループのどれか一つである（[root ADR 0246](adr/0246-single-source-for-overlay-and-selection-state.md)）。
ノードの選択は、グループ化の対象になるノードの集合（選択ノード）と、その中の一つでパネルに出すノード（編集対象）を持つ。`Delete` キーで消えるのは、編集対象のノードか選択中のエッジである。
矩形選択で二つ以上のノードが選択ノードになったときは、編集対象を決めず、パネルを出さない。

操作の後の選択は次のとおりである。

| 操作 | 選択 |
| --- | --- |
| ノードを追加する、エッジに挿す、サイドバーから置く | そのノードだけ |
| 配線を終える、エッジを左か右のクリックで選ぶ | そのエッジ |
| ノードを右クリックする、`Edit Parameters` を選ぶ | そのノードが選択ノードなら集合を保ち、編集対象をそのノードにする。違えばそのノードだけ |
| パネルの閉じるボタンを押す、編集対象を消す | なし |
| 取り消し、やり直し、外の変更などで、選択中のノード、エッジ、グループが消える | 消えたものを除く。編集対象が消えたら、残る選択ノードの先頭を編集対象にする。何も残らなければ、なし |

自動整列（`Auto Align`、`apply_auto_align_layout`）は、グループに入っていないノードとグループを一枚のカードとして扱い、つながりに沿って並べる（[root ADR 0297](adr/0297-align-main-flow-and-reserve-edge-lanes.md)）。
入力を左端、出力を右端の列に置き、中間のカードは最長の道のりで列を決めてから、いちばん近い行き先のすぐ左の列まで寄せる。
列の x は `32.0` から始め、列でいちばん広いカードの幅に `64.0` を足した値と `240.0` の大きいほうを、`16.0` の倍数へ切り上げて足していく（[ADR 0065](adr/0065-node-editor-auto-layout-vertical-gap.md)、[ADR 0120](adr/0120-auto-align-group-endpoints-and-no-overlap.md)）。
列をまたぐ線には、途中の列ごとに高さ 0 の通り道を置く。
列の中の順は、今の y と ID の順から始め、隣り合う列の間の線の交差が減るときだけ変える。線のないカードは列のいちばん下に集める。カードと通り道の合計が 256 を超えるときは、順を変えない。
カードと通り道は、いちばん上の入力元から見てもいちばん上の行き先であるとき、その入力元とポートの高さをそろえる。ただし、そろえると上下の関係が輪になるときは、そろえない。
高さは、描くカードの枠（ズーム 1.0、文字サイズ 1.0 の `node_card_layout` と `group_card_layout`）から求め、枠どうしと、枠と通り道の間に `32.0` 以上、通り道どうしの間に `16.0` 以上を空けて、`y = 32.0` から上へ詰める。
カードの y は `16.0` の倍数にするので、そろえたポートの高さは最大で `16.0` ずれる。
グループの中は `layout_group_members` で並べ直す。線の有効と無効は配置に影響せず、続けて二度押しても二度目は何も変えない。

線は、`GraphRenderCache::build` がカードの位置、大きさ、接続だけから求めて `routed_edges` に入れ、描画と当たり判定（`hit_test_edge_with_cache`）が同じ区間を使う。
入る側のカードの左端が、出る側のカードの右端より `32.0 * 表示倍率` 以上右にあるときは、`edge_lane_segments` が、最大で三つの水平な部分を幅 `64.0 * 表示倍率` の S 字の曲線でつなぐ（[root ADR 0297](adr/0297-align-main-flow-and-reserve-edge-lanes.md)）。
途中の高さは、出たポートの高さ、入るポートの高さ、間にあるカードの上端か下端から `16`、`24`、`32`、`40`（× 表示倍率）離れた高さ（上下の移動が短い順、同じなら上）の順に調べ、カードに当たらない最初のものを使う。別のポートの線と重なって走る高さは後回しにする。
それ以外の線と、どの高さでもカードを避けられない線には、`edge_routed_segments` を使う。端のカードとそのグループのメンバーを除いたカードに、既定の 3 次ベジェ曲線が当たらなければその曲線を使い、当たれば上下の短い側へ 2〜3 区間で迂回させる（[ADR 0127](adr/0127-node-editor-edge-obstacle-avoidance-routing.md)）。
当たり判定は、曲線を 24 等分した折れ線までの距離で決める。

グループにつながる線の端は、描画した `in` と `out` のポートの中心の高さに置き、グループの障害物の矩形は、上へ伸ばした後の枠にそろえる（[root ADR 0235](adr/0235-unify-control-height-and-group-port-row.md)）。グループに属さないノードの線の端は、カードの上端から `42.0 * 表示倍率`（表示倍率は `zoom * ui_text_scale`）に置く（[root ADR 0239](adr/0239-scale-node-positions-with-text-size.md)）。
また `Compressor`、`Limiter`、`NoiseGate`、および 3 バンド Biquad `Equalizer` は事前確保済みの固定長状態によりオーディオスレッド上でゼロアロケーションで処理され、ノードカード上のパラメータ要約表示、ダブルクリックおよび右クリックメニューの `Edit Parameters` による右インスペクタ展開、ならびに `EngineCommand::SetGraphNodeParam` を用いたリアルタイムのパラメータ更新を備える（[ADR 0037](adr/0037-node-editor-dsp-parameter-controls-and-processing.md)）。グループ枠（`node-group-frame-{id}`）の右クリックからは `group-context-menu` が開き、`Edit Group`・`Rename Group`・`Enable Group` / `Disable Group`・`Ungroup` を実行でき、キャンバス・ノード・グループ左クリックおよび `Escape` キーで閉じる（[ADR 0119](adr/0119-group-context-menu-and-buffer-preset-sync.md)）。また、グループ枠またはグループ見出し（`group-title-{id}`）のダブルクリックあるいは `ctx-group-rename` からグループ名のインライン編集を開始でき、`Enter` 確定時は前後空白をトリムして空名を `last_error` で拒否し、変更がある場合のみ `config.toml` 永続化と単一ステップ Undo/Redo 履歴を記録し、`Escape` で変更せず取り消す（[ADR 0136](adr/0136-node-editor-group-rename.md)）。`Input` ノードのパラメータパネルでも `Stereo` / `Mono L` / `Mono R` / `Mono Sum` の入力チャンネルモードをインスペクタと同期して切り替えられる（[ADR 0077](adr/0077-input-mono-channel-routing-to-stereo.md)）。
ノードエディタのインラインパネル、下端インスペクタ、および右ペインの DSP パラメータ編集行では、`GainPan`、`Delay`、`Compressor`、`Limiter`、`NoiseGate`、`Equalizer`、`NoiseSuppressor`、`VoiceConversion`、`BinauralPanner`、`Reverb`、および `VoiceIsolation` の数値パラメータに対して、ラベルと `-` / `+` / `Reset` ボタンの下段へ高さ `24.0` px（`WCAG_TARGET_MIN_PX`）以上の水平スライダー（`{id_prefix}dsp-{key}-slider`）を配置する（[ADR 0066](adr/0066-dsp-param-row-interactive-sliders.md)）。
`VoiceConversion` ノード（`VoiceConversionProcessor`）は 15 ms 以下のアルゴリズム遅延（既定の `VoiceConversionLatencyMode::Standard` では 48,000 Hz 以下で `fft_size = 512`、`hop_size = 128`、低遅延モード `VoiceConversionLatencyMode::LowLatency` では 48,000 Hz 以下で `fft_size = 256`、`hop_size = 64`、アルゴリズム遅延 `256` サンプル / `5.33 ms`）とオーディオスレッドのゼロアロケーションを維持したまま、ケプストラムリフタリング（回転漸化式による重み計算）によるスペクトル包絡抽出、全モード（`Manual`、`Sampled`、`LiveDynamic`）での無声子音保護（`voicing_gate`）と垂直位相ロック（分岐なし `wrap_phase`）および過渡音リセット、YIN デシメーション（44.1/48 kHz 時 2 倍、88.2/96 kHz 時 4 倍）と 3 ホップごとの更新間引きおよび事前確保スクラッチを用いた FFT ベース自己相関と累積エネルギーによる低域 `~47 Hz` 追従、無音区間と無変換設定時の STFT バイパス、実数入力の共役対称性を利用した半サイズ FFT パッキング、2 区間連続スライスによるリング読み出しおよび OLA 加算、事前計算済み `yin_lpf_alpha` / `tilt_gain_buf` キャッシュおよび不要な初期化・対数計算の省略、`breathiness_pct` と `spectral_tilt_db` のライブ調整、ならびに `GraphNodeParamKey::LatencyMode`・`write_voice_profile_dsp_params`・ノードエディタ UI（`vc-latency-standard` / `vc-latency-low-latency`）による `Standard` / `LowLatency` の即時切り替えを備える（なお、48,000 Hz 基準で総遅延 `<= 5 ms` には `Buf <= 128` かつ VC バイパスが必要であり、VC 有効のまま `<= 16 ms` を満たすには `Buf = 128` または `256` と `LowLatency` の組み合わせが必要となる。[ADR 0085](adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)、[ADR 0108](adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md)、[ADR 0112](adr/0112-cap-asrc-target-fill-and-vc-burst-optimization.md)、[ADR 0123](adr/0123-fix-buf-512-crackling-and-low-latency.md)、[ADR 0140](adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)）。
各パラメータの範囲とステップ丸めは `dsp_node_param_range`、`dsp_param_slider_step`、`param_value_to_ratio`、および `ratio_to_param_value` で一元管理し、ポインタのプレスおよび水平ドラッグ中は Undo スタックを積まずに `EngineCommand::SetGraphNodeParam` 等でリアルタイム反映し、マウスボタンのリリース（`on_mouse_up` および `on_mouse_up_out`）時に値が開始前から変化している場合のみ 1 件の Undo 履歴を記録する。
さらに `VoiceProfile` ノード（`"voice_profile"`）は 1 入力 1 出力の DSP ノードとしてツールバー（`add-node-vp`）およびエッジ挿入メニューから配置でき、ノードごとに組み込みプリセットおよびカスタムプロファイルを保持して `apply_voice_profile_to_node`・`EngineCommand::SetGraphNodeParam` 経由でオーディオスレッドのヒープ割り当てなし・I/O 無停止・1 ステップ Undo/Redo 付きで切り替えられ、ノードカードには選択中のプロファイル名（未設定時は `(none)`）を表示する（[ADR 0122](adr/0122-node-editor-voice-profile-node.md)）。
`BinauralPanner` ノードは、聴取者頭部中心原点の球面座標（`azimuth_deg`、`elevation_deg`、`distance_m`、`reference_yaw_deg`）に基づき、`ItdIld`（Woodworth 式小数遅延 ITD、頭部陰影・前後 ILD）および `Hrtf`（内蔵 64 タップ最小位相 HRIR テーブルの双線形補間畳み込み）の 2 方式と共通の距離減衰・近接効果・空気吸収フィルタをヒープ割り当てなしで処理する（[ADR 0064](adr/0064-binaural-spatialization-itd-ild-hrtf-distance.md)）。UI 上では `ITD+ILD` / `HRTF` モード切替、マイク正面基準の 8 方向ワンクリックプリセット、2D トップダウン空間パッド、仰角バー、および Undo/Redo 連携を提供する。
`Reverb` ノード（`ReverbProcessor`、`kind = "reverb"`）は、外部クレートへ依存せず 48 kHz 基準の固定長配列（8 並列ローパスフィードバックコムフィルタ、4 直列オールパスフィルタ、左右 25 サンプルのステレオスプレッド、最大 200 ms のステレオプリディレイリング、入力側 `BiquadState` ハイパスフィルタ）を用いてオーディオスレッド上でゼロアロケーション動作し、非有限値と `1.0e-20` 未満の非正規化数をゼロへフラッシュする（[ADR 0163](adr/0163-reverb-dsp-node.md)）。アルゴリズム遅延は 0 フレームとし、`room_size`、`damping`、`pre_delay_ms`、`low_cut_hz`、`stereo_width`、`mix_pct` の 6 パラメータを `EngineReconciler` と `EngineCommand::SetGraphNodeParam` によりグラフ再構築なしでライブ更新でき、ノードエディタでは `+ Reverb` ボタン（`add-node-reverb`）、エッジ挿入メニュー、カード要約バッジ（`R{room}% M{mix}%`）、およびインラインインスペクタの 6 スライダ（ドラッグ単位 Undo 付き）を提供する。

`VoiceIsolation` ノード（`VoiceIsolationProcessor`、`kind = "voice_isolation"`、表示名 `"Voice Isolation"`、日本語表示名 `"音声分離 (NS+AEC)"`）は、純粋 Rust 製ニューラルノイズ抑制 `nnnoiseless` `0.5.2`（`default-features = false`、既定フィーチャ `neural-ns`、`--no-default-features` 時は純粋 Rust スペクトルウィナー抑制へフォールバック）と、純粋 Rust の分割ブロック周波数領域適応フィルタ（PB-FDAF: `B = 240`、`L_h = 240`、`N = 512`、`P = 16`、残響長 80 ms、参照リング長 13,440 サンプル / 280 ms）およびダブルトーク検出（Geigel 比・周波数領域コヒーレンス）・残留エコー抑制（RES）・VAD 連動音声ゲートを単一ノードへ統合する（[ADR 0193](adr/0193-voice-isolation-ns-and-aec-node.md)）。入出力ポートは `(&["in", "ref_in"], &["out"])` であり、`ref_in` は `CompiledNode::ref_sources` と `CompiledAudioGraph::ref_scratch` へ分離されるため主信号パスへ混入しない。`ref_in` は任意接続（未接続時は NS 単体動作）とし、2 入力ポートを持つため `NodeGroupConfig` への組み込みは `IncompatibleGroupNodeArity` として拒否される。既存の `NoiseSuppressor` は 0 フレーム遅延と互換性のためにそのまま維持する。

48 kHz 動作時の `VoiceIsolationProcessor` は容量 `480 + MAX_BUFFER_FRAMES`（`4576` フレーム）の事前確保リング FIFO で `in_fifo_len + out_fifo_len == 480` を保ち、有効かつ非バイパス時に厳密に 480 サンプル（10.0 ms）の一定アルゴリズム遅延を報告する（無効またはバイパス時は 0）。48 kHz 以外のサンプルレートでは事前確保したチャンク分割型 4 タップ Catmull-Rom 補間リサンプラを介して 48 kHz 内部処理と接続し、`((480.0 * sample_rate_hz) / 48_000.0).round()` フレームを返す。ニューラル NS 側では `nnnoiseless` 内部の 480 サンプルオーバーラップ合成ウィンドウに合わせてドライ信号を 1 フレーム遅延させて位相整合し、モノラル高速経路（全 480 サンプルで `|L - R| < 1e-7`）を備える。`warmup_thread_local()` で `nnnoiseless` の `COMMON` と `easyfft` のスレッドローカルバッファを事前初期化した後は、定常状態の `process_block` がヒープ確保・解放・ロック 0 回かつ有限値のみで動作する。

パラメータは `preset`（`VoiceIsolationPreset`: `"off"` / `"light"` / `"standard"`（既定） / `"aggressive"`）、`ns_enabled`、`ns_strength`（`0.0..=1.0`）、`aec_enabled`、`aec_strength`（`0.0..=1.0`）、`aec_delay_ms`（`0.0..=200.0`）、`residual_echo_suppression`（`0.0..=1.0`）、`voice_gate_threshold_db`（`-90.0..=-20.0`）の 8 キーであり、`GraphNodeParamKey`（`ipc_wire` タグ `33..=40`）と `EngineReconciler` によりグラフ再構築なしでライブ更新できる。`VoiceIsolationProcessor::set_param(VoiceIsolationPreset, ...)` はプリセット識別子のみを更新し、GUI のプリセット選択時は `StateAction::SetGraph` で全 8 キーを単一 Undo ステップとして原子的に更新する。プロファイラには `SPAN_DSP_VOICE_ISOLATION`（`SpanId(28)`、`SPAN_ID_COUNT = 29`）を追加している。ノードエディタでは `+ Voice Isolation` ボタン（`add-node-voice-isolation`）、エッジ挿入メニュー（`INSERTABLE_EDGE_NODE_KINDS` 長さ 11）、ノード削除時の `in` 辺のみの自動再配線（`ref_in` は再配線しない）、カード要約バッジ（`ref_in` 接続かつ AEC 有効時は `Std NS85% AEC85% 10ms`、それ以外は `Std NS85% 10ms`）、およびインスペクタのプリセット行・独立トグル・`ref_in` 未接続ヒント・5 スライダ・`10.0 ms` 遅延表示を提供する。
グラフ構成は `VoxidConfig` のオプショナルな `[graph]` セクション（`AudioGraphConfig`）として ID 昇順の決定論的 TOML で保存され、未指定時は従来の `sends` から等価なグラフへ変換される。
トポロジ変更時は DAG 検証（自己ループ・閉路・未定義ノードやポート・逆接続・非有限座標の拒否）に通った場合のみ `CompiledAudioGraph` を制御スレッドでコンパイルし、オーディオスレッドでのヒープ確保・解放およびロックを発生させずに返却用 SPSC キュー経由で旧グラフを回収する。

関連する同種ノードは `AudioGraphConfig::node_groups`（`NodeGroupConfig`）にまとめられ、所属メンバーから導出される `NodeGroupKind`（`Empty`、`Series`、`InputEndpoint`、`OutputEndpoint`、`classify_node_group`）によって公開ポートと実行モデルが決まる（[ADR 0061](adr/0061-node-editor-node-grouping-and-arity.md)、[ADR 0091](adr/0091-node-editor-empty-group-button.md)、[ADR 0194](adr/0194-endpoint-node-groups-without-in-or-out.md)）。
`Empty` および `1-in / 1-out` DSP ノード（`GainPan`、`Delay`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`VoiceConversion`、`VoiceProfile`、`BinauralPanner`、`Reverb`）からなる `Series` は `(&["in"], &["out"])` を公開し、全員 `GraphNodeKind::Input` の `InputEndpoint` は `(&[], &["out"])` のみを、全員 `GraphNodeKind::Output` の `OutputEndpoint` は `(&["in"], &[])` のみを公開する（`NodeGroupConfig` の TOML スキーマは不変であり、エンドポイントグループは `VoxidConfig::groups` を単一正本として射影同期する、[root ADR 0196](adr/0196-unify-endpoint-groups-and-conflict-resolution-ui.md)）。
`AudioGraphConfig::validate_and_sort` はエッジ検証より前にグループを分類して `endpoint_ports` から `NodeGroupKind::ports()` を解決し、ID 重複、非有限の `position`、未定義ノード参照、`Splitter` / `Mixer` の所属（`IncompatibleGroupNodeArity`）、異種カテゴリの混在（`MixedGroupNodeKinds`）、逆方向ポート接続（`InvalidPortDirection`）、未定義ポート接続（`UnknownPortReference`）、グループ所属ノードへの直接エッジ（`GroupMemberDirectEdge`）、および閉路を拒否する。
一方で、旧 [ADR 0061](adr/0061-node-editor-node-grouping-and-arity.md) 形式の直接エッジ付きグループまたは `Input` と DSP の混在グループのみが、`VoxidConfig::from_toml_str` および `AudioGraphConfig::from_toml_str` の読み込み時に `AudioGraphConfig::migrate_legacy_node_groups` によって [ADR 0091](adr/0091-node-editor-empty-group-button.md) 形式へ自動変換され、直接エッジを持たない純粋な `InputEndpoint` グループは変更されず保持される（[ADR 0095](adr/0095-migrate-legacy-adr0061-input-node-groups.md)、[ADR 0194](adr/0194-endpoint-node-groups-without-in-or-out.md)）。
`CompiledAudioGraph::process_block` は、`Empty` および `Series` グループを従来どおり素通り・縦積み直列実行する（[ADR 0104](adr/0104-node-group-off-bypasses-remove-byp-button.md)）一方、`InputEndpoint` グループでは全有効メンバーの入力を並列合算して `out` へ出力し、`OutputEndpoint` グループでは `in` の入力を `self.scratch` を上書きせず全有効メンバーの出力バスへ並列分配する（[ADR 0194](adr/0194-endpoint-node-groups-without-in-or-out.md)）。
エンドポイントグループの `enabled` は個別デバイスの `enabled` を変更せず境界のマスターゲート（`group.enable_gain` ランプ）として機能し、`OFF` のランプ完了後に無音化する（`bypass` は音声処理上で参照せず、`SetNodeGroupEnabled` の軽量ライブコマンドのみで切り替わる、[ADR 0155](adr/0155-fix-graph-node-index-offset-and-group-live-ops.md)、[ADR 0194](adr/0194-endpoint-node-groups-without-in-or-out.md)）。
非空 `Series` グループ全体が `OFF` または旧互換の `bypass = true` のときは内部ノードを飛ばして `in` を `out` へ直接コピーし、通常実行時に内部ノードが `OFF` または旧互換の `bypass = true` のときはそのノードのみを素通りして後続メンバーノードの処理を継続する（グループ外の単独ノードおよびエンドポイントグループ内メンバーは `OFF` で無音、`BYP` で素通りとする）。
ノードエディタ上ではツールバー `add_bar` 末尾の `+ Group` ボタンからノード未選択時でも空グループを作成でき、グループ種別に応じたポート（`InputEndpoint` は `port-group-out-*` のみ、`OutputEndpoint` は `port-group-in-*` のみ、`Empty`/`Series` は両方）を描画し、未所属ノードの枠内ドロップ（空グループへの `Input`/`Output` 特化・`Series` の縦一列自動整列）、非互換ドロップ時の `DropTargetEvaluation::Incompatible` による `ACCENT_RED` 枠ハイライト・ロールバック・`last_error` 通知、グループ内ドラッグによる上下順並べ替え、グループ枠上の状態トグルおよび `Ungroup` 操作、ならびに Undo/Redo 復元を備える（ノードカード・グループ枠・インラインパネル・右インスペクタの有効/無効トグルは左サイドバーと共通の `on_off_toggle` により `ON`/`OFF` とアクティブ色 `BG_SELECTED` / ホバー `BG_SELECTED_HOVER` / 押下 `BG_SELECTED_ACTIVE` を表示し、[ADR 0110](adr/0110-unify-on-off-toggle-presentation-and-active-color.md)、[ADR 0198](adr/0198-wcag-contrast-color-independence-and-password-paste.md)；グループ所属中ノードのカードヘッダ・右クリックメニュー・インラインパネル・右インスペクタでは `BYP` 操作を表示せず、グループ外へ出たノードでは再表示する、[ADR 0104](adr/0104-node-group-off-bypasses-remove-byp-button.md)）。グループに所属しているノードは、ノード自身の `in` / `out` ポートピンおよびポートからの配線操作を表示せず、グループ枠のポートのみを表示し、ノードをグループから外したときは通常どおりノード自身の `in` / `out` ポートを再表示する（[ADR 0092](adr/0092-hide-stacked-node-ports-in-group.md)）。また、グループ枠自体の左ドラッグでは音声エンジンを止めずにグループ座標と所属メンバーノードを連動移動させ（非負クランプ・グリッドスナップ・他ノードおよび他グループ整列スナップ対応）、ドロップ時に座標を永続化して Undo 履歴へ 1 ステップ記録する。`apply_auto_align_layout` は `InputEndpoint` グループを列 `0`、`Empty`/`Series` グループをトポロジカル深さの中間列、`OutputEndpoint` グループを右端列 `output_col` へ配置する（[ADR 0194](adr/0194-endpoint-node-groups-without-in-or-out.md)）。グループ枠の最小幅は `260.0` px として長いグループ名を省略表示しつつヘッダの操作ボタン群をはみ出さずに収め、上部パディングは `66.0` px として `in` / `out` ポートと先頭メンバーノードの重なりを防ぐ（[ADR 0098](adr/0098-node-editor-drag-move-group.md)）。さらに、素のノード・グループ・エッジの境界取得（`endpoint_bounds_world`）、エッジ描画とヒット判定のベジェ幾何計算（`edge_bezier_geometry_with_width`）、グループ接続エッジ上へのノード挿入（`compute_insert_node_on_edge`）、入出力ポートチップの配線待機ハイライト（`ACCENT_GREEN` / `ACCENT_AMBER`）およびドラッグ伝播停止（`render_graph_port_chip`）、ドラッグスナップ・状態管理（`snap_endpoint_position`・`EndpointDragTarget`）、ヘッダ描画とツールチップ（`render_endpoint_header`）、ならびに矩形選択でのグループ交差判定を共通経路へ統合している（[ADR 0101](adr/0101-node-editor-share-node-group-edge-code.md)）。また、ノードのドラッグ＆ドロップでは、ポインタ座標がグループ枠境界の許容幅（`GROUP_DROP_EDGE_TOLERANCE_PX / 表示倍率`（表示倍率は `zoom * ui_text_scale`。画面では常に `4.0` px、[root ADR 0239](adr/0239-scale-node-positions-with-text-size.md)）、複数候補時は中心間距離最小・同距離時は配列順）へ接触した時点で `evaluate_drop_target_group_at`（互換ラッパー `find_drop_target_group_id_at`）により互換な対象グループ枠を `ACCENT_GREEN`、非互換な対象グループ枠を `ACCENT_RED` でハイライト表示し（非ポインタ呼び出し時はノード矩形とグループ枠境界の矩形交差判定へフォールバック）、ドロップ時の挿入・移動・元枠外解除（空グループ保持）・元枠内での Y 座標順再整列、非互換ドロップ時の無破壊ロールバックと `last_error` 設定、ドラッグ中の元グループ枠座標固定、種別に応じたエッジ統合と重複排除（`InputEndpoint` の複数出力統合、`OutputEndpoint` の複数入力統合、`Series` の衝突検査）を行う `rewire_group_edges`、および 1 ステップ Undo 復元に対応する（[ADR 0105](adr/0105-node-editor-drag-drop-into-and-out-of-group.md)、[ADR 0114](adr/0114-node-editor-selection-exclusivity-and-group-drop.md)、[ADR 0116](adr/0116-node-editor-pointer-group-drop-and-zoom-scaling.md)、[ADR 0130](adr/0130-allow-group-drop-with-multiple-external-inputs.md)、[ADR 0194](adr/0194-endpoint-node-groups-without-in-or-out.md)）。グループの `in` と `out` は、ヘッダーのすぐ下の行の左右の端に、同じ高さで並べる。グループ枠の上端は、100% 表示でヘッダーとポート行を収めるために必要な余白を含めて決める。
縮小時はこの余白も同じ比率で縮み、グループやメンバーの保存座標は変わらない（[root ADR 0273](adr/0273-keep-node-editor-cards-disjoint-when-zoomed-out.md)）。
グループのヘッダーは折り返さず、幅が足りないときは題名を省略記号で縮める（[root ADR 0235](adr/0235-unify-control-height-and-group-port-row.md)）。

ノードエディタを縮小すると、100% 表示で交差していないノードとグループの表示枠は、保存位置を保ったまま同じ割合で縮む。
通常のコントロールが枠に収まらない場合は、名前、選択枠、配線の接続位置を残した簡略表示に切り替わる。
簡略表示でもノードまたはグループを選択でき、通常のコントロールは拡大すれば使える。
通常のトグルとポートは最小操作寸法 `WCAG_TARGET_MIN_PX` を保つ。
選択判定とエッジの接続位置は描画と同じ画面座標から求める（[root ADR 0273](adr/0273-keep-node-editor-cards-disjoint-when-zoomed-out.md)）。

通常表示では、グループのヘッダーとポート行の間にノードカードと同じ区切り線を表示する。
`in` と `out` を持つグループでは、ヘッダーの `BYP` とコンテキストメニューからバイパスを切り替える。
旧設定で無効な直列グループも `BYP` を有効と表示し、解除するとグループの有効化とバイパスの解除を一つの取り消し操作にまとめる。
片側ポートのグループは `ON` / `OFF` で制御する。

ノードエディタでは、設定上の有効な音源から信号が届く経路を有効色で表示する。
無効なエッジと、有効な音源から信号が届かない下流のエッジは灰色にする。
別の有効な音源が合流したときは、合流点から先を有効色にする。
片側ポートのグループを停止したとき、またはその全メンバーを停止したときは、グループを経由する信号は通過しない。
直列グループのバイパスは通過を止めず、Voice Isolation の参照入力だけに信号が届いても、その音声出力を有効色にしない。
停止中のエッジは選択すると灰色のまま太くなる（[root ADR 0274](adr/0274-gray-unreachable-downstream-audio-edges.md)）。

エンドポイントグループ（`InputEndpoint` / `OutputEndpoint`）は `VoxidConfig::groups` を ID、名前、所属デバイス、`enabled`、および `mute` の単一正本とし、`crates/voxid/src/group_sync.rs` の `sync_endpoint_groups_from_channel_groups` によって `graph.node_groups` へ決定論的に射影する（[root ADR 0196](adr/0196-unify-endpoint-groups-and-conflict-resolution-ui.md)）。`Series` および DSP 用 `Empty` グループはミキサーチャンネルを持たず `graph.node_groups` にのみ保持しつつ、ID と表示名の名前空間を `VoxidConfig::groups` と共有して重複を禁止し、`next_unique_group_id` / `next_unique_group_name`（入力・DSP は `"grp-"` / `"Group"`、出力は `"out-grp-"` / `"Out Group"`）で双方の未使用最小正整数を採番する。空グループは `VoxidConfig::groups` への登録有無でエンドポイント由来（DSP ノードおよび逆方向端点ノードのドロップを拒否）と DSP 用 `Empty`（最初の端点ノードドロップで `ChannelGroup` へ昇格）を区別する。グループ作成・削除・名称変更・所属変更・並び替えに伴う所属変更・有効化切替は `StateAction`（`CreateChannelGroup`、`DeleteChannelGroup`、`RenameChannelGroup`、`AssignDeviceToGroup`、`ReorderChannel`、`SetGroupEnabled`、`SetGroupMute`、`SetNodeGroupEnabled`、および `ResolveGroupSyncConflicts`）経由で左サイドバー、ノードエディタ、`Enabled Only` 波形リスト、およびエンジン状態を同期し、`ungroup` は `ChannelGroup` ごと削除する一方、ノード単体削除では `node_id` のみを除外して `ChannelGroup` と空枠を維持する。起動時、プロファイル切替時、および外部 `config.toml` リロード時には `detect_group_sync_conflicts` で 7 種別（`IdCollisionWithDspGroup`、`DuplicateGroupName`、`EnabledMismatch`、`MembershipMismatch`、`NameMismatch`、`OrphanEndpointNodeGroup`、`MissingEndpointProjection`）を検出し、不整合があればサイレントに上書きせず `OverlayState::GroupSyncConflict`（`ModalFrame`、3 解消方針、Undo + 即時保存）を開く。モーダルを `Escape` 等で一時閉鎖しても未解消件数が 1 件以上である限りトップバーに `group-sync-conflict-badge`（`"Group Sync: N"` + `IconKind::Warning`、`min_h >= 24.0` px）を常設して再表示でき、保存経路（`SaveConfigNow` 等）は非グループ編集の保存をブロックせず、グループ編集アクションのみ `validate_group_sync_invariants` で前後検証して不整合状態での編集および新規不整合を拒否する。

表示対象が 0 件、または検索・フィルタの結果が 0 件のときは空白領域を残さず、`SidebarEmptyState`、`WaveformEmptyState`、`NodeEditorEmptyState`、`InspectorEmptyState`、および `PickerCategoryState` を用いて、初期未設定・絞り込み結果 0 件・環境非対応を区別した Empty State（状況説明と `+ Input`、`+ Output`、`Clear Filter`、スコープ切り替えなどの次アクション導線）を表示する（[ADR 0016](adr/0016-ui-empty-state-design-principle.md)）。

UI の入力遮断理由を `UiBlockingReason::UserConsentRequired` のみに限定し、チャンネル削除やグループ削除など利用者の同意を確実に取る操作でのみ `ConsentPromptState` による確認モーダルを表示する（[ADR 0018](adr/0018-non-blocking-ui-and-loading-threshold.md)）。
読み込み、デバイススキャン、状態同期などのバックグラウンド処理は他の UI 操作をブロックせず、`LoadingTracker`（`LOADING_THRESHOLD_MS = 500`）で経過時間が 500 ms 以上の進行中操作があるあいだだけ 16 ms tick に連動して上部バーへ非ブロッキングな回転スピナーを描画し、完了またはキャンセル時に直ちに消去する。

GUI 上のアイコンは `"x"`・`"×"`・`"<"`・`">"`・`"●"`・`"■"`・`"+"`・`"-"` などの ASCII 文字や Unicode 記号で代替せず、すべて単色 SVG ベクターアイコンとして描画する（[ADR 0075](adr/0075-design-principle-svg-icons-no-text-fallback.md)）。アイコンアセットは `assets/icons/*.svg` に配置し、`crates/voxid-gui/src/ui/icons.rs` の `IconKind` と `render_svg_icon`（`include_bytes!` と `gpui::svg().data(...)`）へ集約して定義済みサイズ・色トークンで描画する。一方で、単語・略語の操作ラベル（`ON`, `OFF`, `Pre`, `Post`, `Play`, `Stop` 等）、数値ステップボタンや符号・物理記号（`"-3"`, `"+3"`, `"-"` / `"+"`, `Phase φ` 等）、入力プレースホルダ、多色ロゴ（`render_vox_monogram_icon`）、連続回転スピナー（`render_loading_spinner`）、および CLI 出力は文字・記号代替アイコンの禁止対象から区別して維持する。

2D 波形および将来の 3D スペクトラムウォーターフォールは、UI 上のボタン操作、パラメータ変更、プロファイル切替、ダッキング切替、キャリブレーション、ドライバ導入、バッファサイズ変更、および設定保存によって更新と描画を止めない（波形非停止原則、[ADR 0088](adr/0088-design-principle-uninterrupted-waveform-continuity.md)）。影響を受けてはならない系統は、メインスレッドの 33 ms 描画ループ（`tick_ui`）とオーディオスレッドからの波形データ供給である。したがって、メインスレッド上での重い同期計算、同期 `Command::output()`、同期的な `AudioIoDriver` の停止と再起動、連続操作中の同期保存、および非構造操作への `apply_structural_config` 適用を禁止する。OS ダイアログやハードウェア再構成を伴う処理は `std::thread::spawn` と `mpsc` および `tick_loading()` の非同期ワーカーパターンへ分離し（ドライバ導入・更新完了時は `GuiEngineBridge::restart_io_driver_async` で `io_driver` を非同期再起動して `poll_monitor_device_switch` で復元し、[ADR 0113](adr/0113-fix-hal-driver-update-reload-and-coreaudio-properties.md)）、ON/OFF・バイパス・パラメータ変更・ダッキング切替・プロファイル切替はロックフリーの `EngineCommand` と `mark_dirty()` によるデバウンス保存で反映する。

省略表記ボタン（`S`、`D`、`ON`/`OFF`（`ch-en-*`・`grp-en-*`・`insp-grp-en`・`card-en-*`・`group-en-*`・`inline-node-en`・`node-en`、[ADR 0110](adr/0110-unify-on-off-toggle-presentation-and-active-color.md)）、`EN`、`BYP`、`Del`、`MON`、`Pre`/`Post`、`L`/`R`、`REC`、`FL`/`FR`/`BL`/`BR`、`Mic 0°`、ダッキング微調整 `-R`/`+R` 等、EQ 帯域調整 `Freq-`/`Freq+` 等）および `.truncate()` で狭幅時に切り詰められた名称（チャンネル名、グループ名、プロファイル名、ノード見出し）には、`TooltipState` と `tick_ui` による 450 ms 遅延ホバーツールチップを表示する（[ADR 0081](adr/0081-delayed-hover-tooltips-for-abbreviated-controls.md)）。ツールチップは未ホバー時および定常表示時の再描画負荷を増やさず、ウィンドウ端で座標をクランプし、クリック・ドラッグ・スクロールを阻害しない非干渉な最前面オーバーレイとして描画したうえで操作時に即座に消去する。一方で、すでに完全な語で表されたボタンやコンテナ幅に収まっている名称にはツールチップを表示しない。

ボタン、トグル、アイコンボタン、タブ、コンテキストメニュー項目、確認モーダル、ズーム操作、通常 SE パッド、ポートチップ、およびフォーリー EQ バンド行のホバー・押下フィードバックは、`ControlVisualKind`・`ControlVisualPalette`・`control_visual_palette` と共通ヘルパ（`apply_interactive_feedback`・`apply_disabled_feedback`・`pill_button_danger`・`pill_button_menu_item`）へ統一する（[ADR 0179](adr/0179-ui-control-hover-and-active-feedback.md)）。有効要素は `.cursor_pointer()`・`.hover(...)`・`.active(...)` を 1 回ずつ登録し（`gpui 0.3.0` の二重 `.hover(...)` パニックを回避）、無効要素（`Disabled`・`pill_button_disabled`・`small_toggle_disabled`・無効通常 SE パッド・`BrowserDemoDisabled` の `recording-toggle`）は `.cursor_default()` と `.opacity(0.5)` のみで状態変化させない。`SmallIconToggle` は通常時から `.border_1()` を付与してアクティブ背景を `BG_SELECTED`（`0x1d4ed8`）・文字およびアイコンを `TEXT_ON_ACCENT` とし、アクティブ時の `pill_button_with_icon` / `pill_icon_button` / `small_icon_toggle` も呼び出し側で `TEXT_ON_ACCENT` をアイコンへ渡す。`SmallToggle { active: true }`（`on_off_toggle_presentation`）は WCAG 2.2 AA テキストコントラスト（`1.4.3`）適合のため `default` / `hover` / `active` の背景色を `BG_SELECTED`（`0x1d4ed8`）/ `BG_SELECTED_HOVER`（`0x2563eb`）/ `BG_SELECTED_ACTIVE`（`0x1e40af`）、文字色を `TEXT_ON_ACCENT` とし、`RecordingFilled` の録音中背景も `BG_REC_ACTIVE_HOVER`（`0xdc2626`）〜`BG_DANGER`（`0x991b1b`）とする（[ADR 0198](adr/0198-wcag-contrast-color-independence-and-password-paste.md)、[ADR 0110](adr/0110-unify-on-off-toggle-presentation-and-active-color.md) の該当配色制約を置換）。ハイライト中の `render_graph_port_chip` 文字および `PortPin` アイコンは `TEXT_ON_BRIGHT`（`0x0b0e14`）とし、`BG_CARD` 上の警告・エラーテキストは `TEXT_DANGER`（`0xf87171`）、`"PLAYING"` 表示は `TEXT_INFO`（`0x60a5fa`）を用いる。非テキストコントラスト（`1.4.11`）のため `BORDER_SUBTLE`（`0x68768e`）、`BORDER_HOVER`（`0x8290a8`）、`BINAURAL_RING_COLOR`（`0x606d85`）、`BINAURAL_GUIDE_COLOR`（`0x58647c`）、`WAVE_PEAK_ALPHA`（`0x88`）、および幅 `6.0` px・白塗り・`1.0` px `TEXT_ON_BRIGHT` 外枠のフェーダーつまみを採用する。色のみ識別（`1.4.1`）を避けるため、クリップラッチ時は `"CLIP!"` 表記と赤枠線、Master EQ 選択ハンドルは直径 `12.0` px の二重枠線（`eq_band_handle_visual_spec`）、Foley EQ 選択行は `BG_ROW_SELECTED`・`.border_2()`・`"SEL"` バッジ、ノードとグループの選択中は太さ `2` px のオレンジの枠（[root ADR 0273](adr/0273-keep-node-editor-cards-disjoint-when-zoomed-out.md)）で示す。グループのドロップ候補は太さ `2` px の枠と状態バッジ（`DROP OK` / `INCOMPATIBLE`、`group_frame_state_badge`）を併用する。グループのバイパスはヘッダーの `BYP` トグルで、OFF はヘッダーのトグルの `OFF` の文字で示し、`BYP` と `OFF` のバッジは出さない（[root ADR 0281](adr/0281-drop-group-bypass-badge.md)）。ノードとグループの枠は `endpoint_frame_border` が、ドロップ可（グループだけ、`ACCENT_GREEN`、`2` px）、ドロップ不可（グループだけ、`ACCENT_RED`、`2` px）、選択中（`ACCENT_AMBER`、`2` px）、ON（`ACCENT_BLUE`、`1` px）、OFF（`BORDER_SUBTLE`、`1` px）の優先順で決める。ON と OFF は親のグループに依らずそのノードやグループ自身の `enabled` だけで決め、バイパスは枠の色に出さない（[root ADR 0231](adr/0231-node-frame-on-state-and-meter-label-clipping.md)）。`Settings -> OBS` の `ObsPassword` 欄は `Cmd+V` / `Ctrl+V`（`alt == false`）および欄横の `Paste` ボタン（`settings-obs-password-paste`）で制御文字を除去した単一行テキスト（`sanitize_pasted_single_line_text`）を貼り付けられる（メイン画面の常時表示要素は増やさない、`3.3.8`）。`consent-confirm-btn` および `quit-confirm-stop-btn`・コンテキストメニュー破壊項目は `pill_button_danger` を用いる。

実ウィンドウの起動は `gpui_platform` 依存を `native-window` フィーチャーに分離しており、macOS 上で `native-window` を有効化してビルドするには `MetalToolchain` が必要である。

ブラウザ試用版は `crates/voxid-gui` を `wasm32-unknown-unknown` 向けに `wasm-bindgen` と `trunk` でビルドして提供する（[ADR 0007](adr/0007-wasm-browser-trial-and-wasi-build.md)）。
起動時は `gpui_platform::web_init()` と `gpui_platform::single_threaded_web()` で `<canvas>` へ描画し、音声処理は `AudioContext`（48,000 Hz 固定）上の `AudioWorkletProcessor` で 128 フレーム単位のリアルタイム処理を行う。
入力ソースは `getUserMedia` によるマイク入力とバンドル済み 48 kHz ステレオサンプルを切り替えられ、計測データは `COOP` および `COEP` 有効時は `SharedArrayBuffer` 経由、非有効時は `MessagePort` バッチ転送で UI へ渡す。
ブラウザ環境では仮想音声デバイス登録、OBS 連携、物理出力、他アプリ音声、OS システム音声、およびローカル設定ファイル同期が利用できないため、上部バーに試用モード通知を表示し、非対応カテゴリおよびモニター出力先選択を「ネイティブ版限定」として無効化する（[ADR 0013](adr/0013-physical-device-app-and-system-audio-capture.md)）。

ヘッドレス検証向けの `wasm32-wasip2` ビルドでは、`voxid` の `MemoryAudioBackend` 単体テストおよび `voxid-cli` の `--help` 表示が `wasmtime` ランナー上で動作する。

#### 移した音声ファイルのつなぎ直し

診断モーダルを開いている間に、BGM、フォーリー、SE パッドの `FileMissing` があると、GUI は裏のスレッド（`voxid-missing-files`）で、移したファイルを名前で探す（[root ADR 0261](adr/0261-relink-moved-audio-files.md)）。
探すのは、開くたびに一度だけである。閉じるとやめさせて結果を捨て、そのスレッドが終わるまで次は始めない。`wasm32` では探さない。
探す処理は `voxid::missing_files::MissingFileSearch::run` にあり、デーモンからは呼ばず、設定もファイルも変えない。

- 対象: 登録した絶対パスに、ファイルが無いと確かめられた音源。相対パスの音源、有無を確かめられない音源、あるのに読めないファイルは対象にしない。
- 場所: `assets.asset_dirs` の `bgm`、`sfx`、`recorded` と、欠けた音源の元のフォルダー。元のフォルダーが、無いときと、シンボリックリンクのときは飛ばす。リンクで飛ばしたときは `incomplete` が真になる。ルート、ホームディレクトリ、ホームディレクトリより上のときは、直下のファイルだけを見る。
- 順と除外: 浅いフォルダーから見る。名前が `.` で始まるものと、シンボリックリンクは見ない。`asset_dirs` に書いたフォルダー自身は、リンクでもたどる。
- macOS で許可の問いが出るフォルダー: ホームの `Desktop`、`Documents`、`Downloads`、`Library`、`Pictures` と、`/Volumes`、`/System/Volumes` には、外からは入らず、`incomplete` を真にする。上の場所がその中にあるときは探すので、診断を開いたときに macOS が許可を求めることがある。
- 上限: 場所ごとに 8 段下のフォルダーまで、全体で 50,000 件、10 秒。上限で打ち切るか、読めないフォルダーがあると、`incomplete` が真になる。
- 一致: 対応する拡張子の通常のファイルのうち、NFC に揃えた名前が、拡張子を含めて、大文字と小文字の区別つきで等しいもの。同じ実体は一つに数える。

結果（`MissingFileResult`）は、次のように決まる。

| 結果 | 場合 |
| --- | --- |
| `Found` | 候補が一つだけある。元のパスが同じ音源が二つ以上あれば、どれも同じ候補になる |
| `Ambiguous` | 候補が二つ以上ある、名前が同じで元のパスが違う欠けた音源がほかにある、または、欠けていない別の音源が候補をすでに指している |
| `NotFound` | 候補が無い |

探している間は `Looking for moved files...` を出す。
`Found` があると、名前と元のパスと新しいパスの一覧、主ボタン `Use Found Files (<件数>)` を、カードの上に出す。
`Ambiguous` と `NotFound` は、その音源のカードに理由を示し、`Ambiguous` では候補の件数とパス（最大 3 件）も示す。`incomplete` のときは、全部は探していないことを示す。

ボタンを押すと、裏のスレッド（`voxid-found-files`）で、元のファイルがまだ無いこと、候補がまだ在ること、候補をほかの音源が使っていないことを確かめ直す。確かめる間のボタンは `Checking files...` になる。
合わなくなった音源は外す。残りが無ければ、何も変えずに、探し直すように案内する。
残りがあれば、`StateAction::RelinkAudioFiles` が、今のパスが探したときと同じ音源だけのパスを、一つの変更と一つの取り消しの記録で書き換える。
この変更と、`Remove from Deck` と `Remove Pad` による登録の削除は、[デッキの変更](#デッキと機器の変更の送信)として専用のスレッドがデーモンへ送り、デーモンが受けた後に保存する（[root ADR 0263](adr/0263-send-audio-file-changes-off-ui-thread.md)）。削除は確認を出さず、ファイルは消さず、`Cmd+Z` で戻せる。

### 宣言的状態同期、セキュリティ強化、レガシー EQ 可視化、重複出力抑止

オーディオグラフのノード添字解決は、`node_groups` を除外した `AudioGraphConfig::sorted_node_ids` に統一して `CompiledAudioGraph::compile`、`build_graph_node_index_map`、および `resolve_graph_node_index` で共有する（[ADR 0155](adr/0155-fix-graph-node-index-offset-and-group-live-ops.md)）。
ノードグループの ON/OFF および BYP 切替は `SwapCompiledGraph` を伴わない軽量ライブコマンド `SetNodeGroupEnabled` と `SetNodeGroupBypass` で適用し、`set_bus_enabled` は `driver.set_output_enabled` を呼び出して実ドライバ状態を同期する。
`AudioGraph::process_block` のコンパイル済みグラフ経路では DCA および出力グループのゲインをサンプル単位で適用し、`ApplySnapshot` ではグループ・センド・`master_gain_linear` を、`ClearDuckingRules` では `compiled_graph` 側のダッキングルールを同期する。

エンジンおよび I/O 層に残存していた 5 件の不具合は [ADR 0187](adr/0187-fix-remaining-engine-io-and-bridge-state-bugs.md) により解消している。
入出力デバイス上限は `MAX_MIXER_INPUTS = 32` および `MAX_MIXER_OUTPUTS = 32` として明示的に契約化し、`check_mixer_state`（超過時は `ValidationError::TooManyDevices`）、`mixer::MixerSnapshot::validate`（超過時は `MixerError::TooManyDevices`）、ならびに `PlatformAudioIoDriver::start_with_config_recoverable` および `start_timer_fallback`（超過時は `EngineError::InvalidConfig`）で 33 件目以降を拒否するとともに、`VirtualShmIo::new` は、スロットの無い仮想機器の数を `warnings` に記録する（[root ADR 0288](adr/0288-pin-virtual-device-shared-memory-slots.md)）。
サイドチェインダッキングの検出位置は `CompiledAudioGraph::process_block_pre_routed_with_ducking` により加工前 `inputs` へ統一し、`AudioGraph` のレガシー経路と `compiled_graph` 経路でトリガー感度を一致させる。
`VirtualShmIo` は非リアルタイム初期化時に `pool.producer` と `Arc<AtomicBool>` 有効フラグおよび `reset_generation` を解決し、リアルタイムの `pump_inputs(&mut self, frames)` では無効入力、および `!peer_alive` または未供給（`write_pos` が経路を作った時の値のままで、残りが 0。引き継いだ領域では 0 とは限らない、[root ADR 0292](adr/0292-keep-ring-positions-across-daemon-starts.md)）の SHM スロットの共有メモリ読込およびリング書込をスキップして世代変化時に `producer.reset_for_reconnect` を実行する（[ADR 0203](adr/0203-capture-xrun-isolation-block-policy-and-startup-priming.md)）。
`PlatformAudioIoDriver::set_output_enabled` は `extra_output_enabled` で無効中の追加出力リング書込と `xrun_count` 増加を抑止し、再有効化前に `ring.reset(true)` を実行し、`MacOsOutputStream::open` 失敗時（起動時および動的切替時）は `extra_output_enabled` を `false` に保ち `warnings` 記録と `Err` 返却を行う。
`PlatformAudioIoDriver::set_input_enabled` は `SharedRingHeader` の ABI レイアウトを変更せずプロセスローカルの `reset_generation` 通知によりコンシューマ側 `CaptureBridgePool::sync_reset_generations` の残留フレーム破棄と `CaptureSlot` 初期化（[ADR 0183](adr/0183-capture-ring-crossfade-and-asrc-burst-smoothing.md) の遷移状態を含む）およびプロデューサ側 `CaptureProducer::reset_for_reconnect` を実行し、`MacOsDirect` または `MacOsFullDuplex` 運転中に同一物理デバイスの直接入力が切り替わったときのみ `compute_updated_clock_plan` と `should_reconfigure_clock_plan` に従ってストリームを再構成する（`TimerThread` 運転中および非ダイレクト入力では既存ストリームを維持する）。

`CompiledAudioGraph` では `Input`、`Output`、`Splitter`、`Mixer` ノードにも `enable_gain` と `wet_mix` によるクリックレスランプと一貫した `bypass` 意味論を適用する（[ADR 0156](adr/0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)）。
また、`reset_compiled_node_state` で `BinauralPannerProcessor::reset_dsp_state` を呼び出してバイパス整定後の残留状態を消去し、`AttachedClient` モードでも `SetGraphNodeEnabled` および `SetGraphNodeBypass` を IPC 送信して `bridge.config` と `AudioEngineRuntime::config` を同期する。

macOS ドライバ導入とローカルブリッジおよび CoreAudio 境界ではセキュリティ検証を強化している（[ADR 0157](adr/0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md)）。
`driver/inspect.rs` は `cwd` 祖先探索と裸コマンド呼び出しを廃止して絶対パスと制御文字サニタイズを用い、`LocalBridgeServer` は `LocalBridgeServer::start_with_token` で Bearer トークン認証・ループバック `Host`/`Origin` 検証・同時接続 32 件とヘッダおよび本文長の上限を強制する。
`io_macos.rs` と `voxid-hal-driver/src/macos.rs` は `AudioBufferList`、UID 変換 `qualifier_data`、および `do_io_operation` バッファ長（上限 16,384 フレーム）を `unsafe` 参照前に検証する。

GUI とエンジン間の状態同期は、単一正本 `VoxidConfig`（`desired_config`）と純粋差分計算器 `EngineReconciler::diff(committed, desired)` に基づく単方向パイプラインへ統合している（[ADR 0158](adr/0158-declarative-state-reconciler-architecture.md)）。
UI 操作は `StateAction` と `reduce` を経由して `desired_config` を更新し、`GuiEngineBridge::commit` が `NoOp`、`LiveCommands`（`input_driver_toggles` と `output_driver_toggles` を含む）、`InputTopology`、または `Structural` を最小差分で適用する。
`AttachedClient`（ライブ変更は `LiveCommitReq`、構造変更や非対応コマンド時は `CommitConfigFullReq`、[ADR 0166](adr/0166-binary-ipc-and-live-diff-commit.md)）および `HeadlessDaemon` のディスク監視リロードはいずれも `commit_config_on_runtime` または `apply_live_commit_on_runtime` を共有し、`InputDevice::pan` は `VoxidConfig` 上で `[-1.0, 1.0]` に統一して `EngineCommand::SetInputPan` 送信時のみ `100.0` 倍する。
Undo/Redo 履歴は `undo_stack` と `redo_stack`（`VoxidConfig` ベース）に一元化し、グループ名確定とノードまたはグループ枠ドラッグ確定時は即時保存（`save_config_now()`）を維持する。

`Structural` の `requires_stream_rebuild` は、音声機器を開き直すかを表す。
BGM デッキとフォーリーループの曲の一覧（`id` と `path` の並び）だけが変わるときは偽とし、マイクなどほかの音を止めない（[root ADR 0252](adr/0252-swap-track-lists-without-reopening-audio-devices.md)）。
曲の名前、`bgm_deck.active_track_id`、`bgm_deck.transition_mode`、`ui_layout` は、曲の一覧と同時に変わっていてもよい。
そのほかの値が同時に変わるときは真とする。デッキの入力が無い構成に一曲目を足すと、入力も増えるので、開き直す。
機器の入力（`PhysicalDevice`、`SystemAudio`、`Application`）の追加、削除、選び直しは、`Structural` ではなく `InputTopology` になり、普段は開き直さない（「入力の差し替え」）。

曲の一覧だけの変更は、機器を動かしたまま `EngineCommand::SwapTrackLists` で音声スレッドに渡す（[root ADR 0252](adr/0252-swap-track-lists-without-reopening-audio-devices.md)）。
制御スレッドは、新しい一覧の再生の場所と、古い番号から新しい番号への対応を `TrackListState` に入れて送り、続く `load_file_sources` で曲を渡す。展開するのは新しい曲だけである。
音声スレッドは、ブロックの始めに一覧を入れ替え、`id` と `path` が同じ曲の再生位置とフェードを引き継ぐ。消えた曲と `path` が変わった曲は、フェードせずに止まる。
入れ替えた古い状態は、`GraphReturnQueue` で制御スレッドに返して解放する。
返っていない差し替えが 32 件あるときと、指令のキューに空きが足りないときは、設定を変えずに `EngineError::CommandQueueFull` を返す。
差し替えは通し番号を持ち、グラフの作り直しより前に積まれたものは、作り直した後のグラフでは使わずに返す。

#### 入力の差し替え

機器の入力を足す、消す、選び直す変更では、ほかの入力と出力のストリームを開き直さない（[root ADR 0279](adr/0279-add-inputs-without-stopping-other-streams.md)）。
選び直しとは、同じ `id` の入力の、種類、機器、アプリ、`mute_system_output` のどれかを変えることである。

計画 `InputTopology` は、変更を二段に分ける（`engine/reconciler/input_topology.rs`）。
一段目は、入力とそれを指すものだけを変えた「途中の設定」への差し替えである。二段目は、途中の設定から目的の設定までの残りの差分で、普段の経路で適用する。
次のどれかなら差し替えず、目的の設定で全体を一度だけ開き直す。

- 残りの差分に開き直しが要る。バッファの長さ、`monitor_device`、出力、仮想入出力、デッキと SE キューの入力の追加や削除が、これに当たる。
- 全二重にするかどうかか、全二重で受ける入力が変わる。全二重で受ける入力の選び直しも、これに当たる。入力は `id` で比べ、タイマーで動く間は比べない。
- macOS のシステム音声の取り込みの方式（`MacOsCaptureProfile`）が変わる。検証済みの方式で動く入力を、消すか選び直すときも、これに当たる。
- グラフが制御スレッドの手元にある。

2 番目と 3 番目では、残る入力の ON/OFF に、同じ変更で切り替えるもののほかは、ドライバーの今の状態を使う。設定では ON でも、機器を開けなかった入力は OFF とみなすので、関係の無い入力を足しても開き直さない。

差し替えは、次の順で進む（`engine/runtime/input_topology.rs`）。

1. 差し替えと残りの差分で積む指令の全部が、止める指令のための 512 件を除いた空きに入ることを確かめる。入らなければ、含まれる OFF とミュートだけを適用する。続けて、新しい枠とグラフの状態を作り、そのメモリーに一度書きこむ。
2. 消える入力と、選び直す入力を、グラフの中で約 10 ms かけて無音にし、終わるのを待つ。
3. `EngineCommand::SwapInputTopology` を積み、古い状態が返るのを待つ。中身は、容量 1 の別の列で渡す。
4. ドライバーの配列と設定の控えを新しい番号に直し、消えた機器の故障と、覚えた `System Default` の機器を忘れる。
5. 消えた機器を閉じ、古い状態を解放する。閉じる機器が外れていたら、見つけてから 1 秒待って閉じる。
6. 残りの差分を適用する。OFF は、新しい機器が開くのを待たずに効く。
7. 足した入力のうち、有効なものの機器を開く。開けなければ、その入力だけを `faulted_devices` に載せる。

音声スレッドは、ブロックの始めに枠を読む前に指令を取り出し、枠、グラフ、仮想入力の有効の印を同じ境目で入れ替える。
残る入力とノードは、リング、ASRC、遅延、EQ、リバーブ、ダッキング、メーターの状態を、番号だけを替えて引き継ぐ。ヒープの確保も解放もせず、全出力のフェードもしない。
閉じた枠の xrun は合計に残すので、`capture_xruns` は減らない。

2 と 3 の待ちは、合わせて 1 秒までとする。待つ間に主の出力の機器を失ったら、3 秒まで延ばす。過ぎたら、音声スレッドが止まっているとみて、全体を開き直す。
待つ間に残る機器を失ったら、設定と指令だけを進め、機器の開け閉めは、復旧の後の当て直しに任せる。

設定の変更で全体を開き直すときは、グラフを作り直す前に、列に残った指令を止めたグラフへ順に働かせ、差し替えの指令は捨てる。古い番号の指令が、新しい番号の別の入力に働くのを防ぐためである。
録音の対象は `id` で追う。差し替えでも開き直しでも同じ `id` の入力を録り続け、その入力が消えたら何も書き足さない。

復旧中は、`InputTopology` と、全体の開き直しが要る変更を、`EngineError::IoRecovering` で断る。版番号も番号の表も変えない。
含まれる OFF とミュートは適用し、`only_stops_applied` を返す。入力と出力の削除は、OFF として扱う。

`SendCommand` で届いた OFF とミュートは、設定に入らないが、設定からグラフかスナップショットを作り直しても残る（[root ADR 0289](adr/0289-rebuild-audio-after-lost-recovery.md)）。
ランタイムは、入力の OFF、グループの OFF、入力、出力、グループのミュートを、`SendCommand` の `ApplySnapshot` に含まれる値も合わせて、設定の `id` ごとに控える（`CommandOnlyStops`）。`reload_config` と入力の差し替えは、設定に控えを重ねてからグラフかスナップショットを作るので、最初のブロックから無音になる。`GetConfig` が返す設定と版番号は変わらない。

#### 復旧の終わりを待つ変更

空きの不足か復旧を理由に断られた OBS のシーンと、復旧中に変わった `config.toml` は、捨てずに待たせ、復旧の後に適用する（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md)、`host/waiting.rs`）。
復旧中とは、別のスレッドが機器を開き直しているか、失ったストリームをまだ閉じていない間である。

復旧中に届いたシーンは、機器の入力の追加、削除、選び直しも、全体の開き直しも要らず、キューに空きがあり、`config.toml` が待っていなければ、すぐに今の設定へ入れる。OFF とミュートのほかの値も変わり、音には、戻ったグラフの最初のブロックから効く。
入出力を入れ替える構成プロファイルのシーンは、`io_recovering` で断られ、復旧の終わりを待つ（[root ADR 0279](adr/0279-add-inputs-without-stopping-other-streams.md)）。

- 待つシーン: 最後に断られたか、`config.toml` の後に届いた一つだけを覚える。新しいシーンが適用されるか、待つことになれば、それに替わる。シーンの OFF とミュートは、待たせるときに適用する。
- シーンの後の変更: 待つ間に受け付けた変更は、最後の値を控え（`config_merge/changes.rs`）、シーンを今の設定から組み立て直した上に重ねる。シーンが構成プロファイルを替えるときは、入出力はプロファイルの値にし、OFF とミュートだけを重ねる。CLI の `DevicesGain` のように一つの値を指す要求は、CLI が先に書いたファイルと一緒に値が入っても、また今と同じ値でも、控える。ファイルのほかの値は控えない。入出力の ON/OFF を変える `DevicesEnabled` と、センドの音量と ON と指定したタップを変える `SendSet` も、同じように控える（[root ADR 0301](adr/0301-name-changed-values-in-cli-requests.md)）。要求に無いタップは控えない。シーンがそのセンドを持たなければ、両端の入出力がシーンにあり、センドが今の設定に残っているときに限り、今の設定のセンドを足す。
- 待つ `config.toml`: 一つだけ待ち、始めるときのファイルを読む。エンジンの変更を要しない差は、待たずに取り込む。IPC の要求がファイルを読み直すときも待たない。
- 止めたもの: `config.toml` が待つ間に受け付けた OFF とミュートは、指令やシーンのものも含めて控え（`host/stop_items.rs`）、取り込む設定に重ねる。後から受け付けた ON とミュートの解除は、控えから除く。デーモンは `config.toml` に書かないので、ファイルには ON のまま残ることがある。
- 順序: ドライバーが戻った周回か、失ったストリームを閉じた周回で、OFF の当て直し、待つシーン、残りの当て直しの順に行う。`config.toml` のほうが先に変わっていれば、キューに空きがあっても、シーンはその取り込みの後に適用し、もう一度当て直す。復旧していないときに、`config.toml` が 50 ms のデバウンスを待つ間も同じである。
- スナップショットの保存: シーンが選んだスナップショットのファイルが、シーンが読んだ後にまた保存されたら、ほかの保存と同じく変更として扱う。
- 空きの不足: 復旧の後もキューに空きが無ければ待ち続け、空きが増えるたびに、IPC の要求を処理する前にやり直す。復旧していないときの `config.toml` の読み直しも、同じように空きを待つ。
- 終わり: キューが空でも入らない変更と、ほかの理由で失敗した変更は、警告を書いて捨てる。`config.toml` で OBS の接続の設定が変わったときは、つなぎ直した OBS が今のシーンを送るので、待つシーンを捨てる。
- 記録: シーンを待たせると ``INFO obs_ws: scene `Live` waits for audio recovery``（`config.toml` の後なら `waits for config.toml`）、適用すると ``INFO obs_ws: applied waiting scene `Live` `` と `daemon.log` に書く。

スレッドが終わらない間は、待つ変更も待ったままになる。スレッドが異常終了したときは、待つ変更を次の節のとおり設定に入れる。

#### 音声の喪失と作り直し

機器を開き直すスレッドが戻らなくても、デーモンは音声の状態を見分け、失った音声を自動で作り直す（[root ADR 0289](adr/0289-rebuild-audio-after-lost-recovery.md)、`host/io_supervisor.rs`）。
状態は `IoState` で表し、主ループの周回ごとに決める。

| `IoState` | 条件 |
| --- | --- |
| `Running` | ドライバーが動いている。主の出力が無くてタイマーで動くときも含む |
| `Recovering` | 失ったストリームを閉じるのを待っているか、スレッドが機器を開いていて、始めてから 60 秒たっていない |
| `Stalled` | スレッドが、始めてから 60 秒たっても終わらない |
| `Rebuilding` | 音声を失い、次の作り直しを待っている |
| `GaveUp` | 作り直しの上限に達した。時間がたっても、自動では作り直さない |

喪失とみなすのは、次のどれかのときである。

- 開き直すスレッドがパニックで終わったか、スレッドを作れなかった。
- ドライバーが動いていない状態で戻った。
- 開き直していないのにドライバーが動いていない。タイマーの音声スレッドが終わっているときも同じである。

喪失を見つけた周回で、録音のファイルを閉じ、残ったドライバーとグラフを捨て、待つシーンと、デバウンスを過ぎた `config.toml` を、受けた順に設定へ入れる。
作り直しでは、今の設定に `CommandOnlyStops` を重ねてグラフを作り、グラフとランタイムの間のキューもすべて新しくする。
そのうえで新しいドライバーを作り、開き直すスレッドで機器を開く。その間は `Recovering` で、結果は普通の復旧と同じに扱う。
設定、設定の版番号、展開済みの音声ファイル、仮想機器の共有メモリ、`System Default` で開いた機器の記憶は引き継ぐ。
BGM、フォーリー、SE、試聴は止まった状態で始まり、録音も再開しない。

作り直しは、直近の 10 分に 3 回までである。

- 間隔: 1 回目はすぐに、2 回目は 5 秒後、3 回目は 30 秒後に始める。4 回目が要れば `GaveUp` になる。機器が開いた後にまた失ったときも、10 分以内なら数に入れる。
- `GaveUp` の後: 入出力の追加、削除、選び直し、ON/OFF か、全体の開き直しが要る設定の変更を受けるたびに、一度だけ作り直す。失敗すれば、すぐに `GaveUp` に戻る。
- 終わらないスレッド: 終わるまで作り直しを始めない。遅れて戻れば、普通の復旧の終わりとして扱い、回数に数えない。

状態によって、変更と要求を次のように扱う。

| 状態 | 全体の開き直しが要る変更 | ほかの設定の変更 | 再生、SE、試聴、録音の開始 |
| --- | --- | --- | --- |
| `Running` | 適用する | 適用する | 受け付ける |
| `Recovering` | `io_recovering` で断る。機器の入力の追加、削除、選び直しも同じである。含まれる OFF とミュートは適用し、`only_stops_applied` を返す。`config.toml` とシーンは待たせる | 適用する。機器の開け閉めは、復旧の後に当て直す | 受け付ける |
| `Stalled` | `io_recovery_stalled` で断る。含まれる OFF とミュートは適用し、`only_stops_applied` を返す。`config.toml` とシーンは待たせる | `Recovering` と同じ | `io_recovery_stalled` で断る |
| `Rebuilding`、`GaveUp` | 設定に入れる | 設定に入れる | `audio_stopped` で断る |

`Rebuilding` と `GaveUp` では指令をキューに積まないので、変更は何度でも受け付ける。止める要求には成功を返す。
`recording_closed` が真の間の `StopRecording` にも、音声が戻った後を含めて成功を返す。録音はもう止まっているからである。ただし、閉じるときにファイルの書き込みに失敗していれば、その誤りを返す。

`Shutdown` を受けると、待つシーンも `config.toml` も適用せずに主ループを抜ける。開き直すスレッドがあれば、録音を閉じてから最長 2 秒待ち、終わらなければそのまま終了する。

`Status` の `running` は、`Running` と `Recovering` だけで真になる。`IoDiagnostics` は、状態を `io_state` で、喪失で録音を閉じたことを `recording_closed` で返す。`recording_closed` は、音声が戻っても真のままで、次の録音の開始が成功すると偽に戻る。
`daemon.log` には、喪失（`ERROR io_recovery: lost reason=worker_panicked message="..." attempt=1 retry_in_ms=0`）、`stalled`、`gave_up`、`rebuilding`、開き直しの開始（`started`）と終わり（`completed`）を 1 行ずつ書く。

GUI は、接続中のデーモンが `Rebuilding`、`Stalled`、`GaveUp` のどれかを返すと、診断に `Audio stopped` と次の文を出し、`Restart Daemon` を案内する。
`voxid status` も、`audio_state:` の行に状態の名前と同じ文を出す。

| 状態 | 文 |
| --- | --- |
| `Rebuilding` | `Audio stopped unexpectedly. Voxid is starting it again.` |
| `Stalled` | `Audio devices are not responding. If audio does not come back, press Restart Daemon.` |
| `GaveUp` | `Audio could not be started again. Turn off or change the device that fails, or press Restart Daemon.` |

喪失で録音を閉じたときは、`Recording stopped because audio stopped.` も出す。すぐに作り直せて音声が動いているときも同じである。

- GUI: 上の文に続ける。加えて、`recording_closed` が真になったのを初めて見たときに、誤りとして一度だけ出し、上部の表示を `DEGRADED` にして、診断に `Recording stopped` の項目を置く。後から接続した GUI も一度は出す。上の文に続けて出ている間は、項目を重ねない。
- `voxid status`: `recording_closed` が偽に戻るまで、`audio_state:` の行に出す。

#### 止める指令の空き

音を止める指令は、復旧が長引いて指令のキューが埋まっても断られない（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md)）。
キューの 1536 件のうち 512 件は、止める指令のために空けておく。止める指令は、入力の OFF とミュート、出力とグループの OFF とミュート、BGM、フォーリー、試聴の停止と、SE の列の消去である。SE の列の消去は、待っている SE を捨て、鳴っている SE は最後まで鳴らす（[root ADR 0300](adr/0300-define-when-stops-made-during-recovery-are-silent.md)）。

復旧中に受け付けた OFF とミュートは、戻ったグラフの最初のブロックの頭で適用し、音は、出力でも録音でも、復旧していないときに同じ操作をしたのと同じ形で消える（[root ADR 0300](adr/0300-define-when-stops-made-during-recovery-are-silent.md)）。消えるまでの長さは普段は 10 ms、断られなかった OBS のシーンでは `crossfade_ms` である。

- ほかの指令は、積んだ後の空きが 512 件を割るなら、`EngineError::CommandQueueFull` で断る。
- 空きが 512 件以下の間は、同じ対象の同じ止める指令を二度積まない（`engine/stops.rs` の `CommandSender`）。
- 設定の変更は、必要な件数を、機器と設定に触れる前に数える。足りなければ、何も変えずに断る。
- 断る変更に、今ある `id` の OFF かミュートが含まれていれば、それだけを適用し、残りを断って `EngineError::OnlyStopsApplied` を返す。設定が変わるので、版番号は一つ進む（設定を変えない `SendCommand` では進まない）。入力と出力の削除は、OFF として扱う。`CommitConfig`、`LiveCommit`、OBS の場面、`ApplySnapshot` の `SendCommand`、ファイルを読み直す IPC の要求が、これに当たる。
- デーモンが `config.toml` の変更を見つけて読み直すときだけは、分けずに丸ごと断り、空きができてからやり直す。

IPC の `code` は、`OnlyStopsApplied` が `only_stops_applied`、`CommandQueueFull` が `command_queue_full`、`IoRecovering` が `io_recovering`、`IoRecoveryStalled` が `io_recovery_stalled`、`AudioStopped` が `audio_stopped` である。ファイルを読み直す要求でも同じで、ほかの失敗は `reload_failed` のままである。
控えは項目ごとに、逆向きの指令を受け付けたとき、設定の変更でその項目が変わったとき、対象が設定から消えたときに捨てる。指令の列が満ちるなどして断った指令では、控えは変わらない。

下部 EQ パネルは `Master EQ` 専用を維持したまま、`has_active_legacy_eq` が真となるレガシーデバイス別 EQ（`inputs[i].eq` または `outputs[i].eq`）が存在する場合はサイドバー行の `EQ` バッジ（`sb-eq-badge-{cid}`）、左インスペクタの警告行と `Clear EQ` ボタン（`insp-clear-device-eq`）、および `Master EQ` ヘッダの `Device EQ Active (N)` バッジ（`eq-legacy-device-badge`）と `Clear` ボタン（`eq-legacy-device-clear`）を表示する（[ADR 0159](adr/0159-surface-active-legacy-device-eq-indicator.md)）。
解除操作は `EngineReconciler` 経由のライブ更新と単一ステップ Undo に対応する。

`select_clock_plan_with_resolver` はマスター出力デバイスと同一 UID を指す物理出力バスを `IoClockPlan::duplicate_master_outputs` で識別し、`DirectCallbackProcessor::from_plan_with_fade` で重複する `extra_output_rings` の生成を抑止する（[ADR 0160](adr/0160-prevent-duplicate-master-output-stream.md)）。
これにより、`Monitor Out` が `System Default` 等で出力バスと同一実機を指している場合でも二重の `MacOsOutputStream` オープンによるコムフィルタおよび二重音を防止する。

非特権ユーザーレベルの常駐デーモンを音声処理の主所有者として運用するため、`voxid daemon install|uninstall|start|stop|status` および `voxid engine serve` エイリアスを提供し、Unix では `install` / `start` の root 実行を `EXIT_NOPERM`（77）で拒否する（[ADR 0162](adr/0162-resident-daemon-lifecycle-and-headless-persistence.md)）。
OS 別サービス定義は macOS の `~/Library/LaunchAgents/com.voxid.engine.plist`（`KeepAlive` は `PathState` の `config.toml` だけで、`RunAtLoad` と `SuccessfulExit` は書かない、[root ADR 0218](adr/0218-bootstrap-default-config-on-clean-install.md)）、Linux の `$XDG_CONFIG_HOME/systemd/user/voxid-engine.service`（既存 `voxid.service` 検出時は警告を表示）、Windows の非昇格タスク `VoxidEngine`（失敗時は `HKCU\...\Run` へフォールバック）を生成する。
どの定義も `run --foreground --wait-for-lock` を起動する。GUI が先にデーモンを起動していても、サービスのデーモンは待機し、動作中のデーモンが終わると引き継ぐ（[root ADR 0242](adr/0242-service-daemon-waits-for-engine-lock.md)）。
`voxid daemon stop` は、純粋関数 `plan_daemon_stop` の計画に従う。macOS と Linux では、サービスを止めてから IPC の `Shutdown` を送り、待機中のデーモンが引き継ぐのを防ぐ。Windows では、`schtasks /End` が猶予なく止めるので、`Shutdown` を送って最大 2 秒ロックが空くのを待ってから `/End` を呼ぶ。止めたサービスは、次のログインか `daemon start` か `daemon restart` で戻る（[root ADR 0242](adr/0242-service-daemon-waits-for-engine-lock.md)）。
macOS の `voxid daemon` は、`$HOME/Library/LaunchAgents/com.voxid.engine.plist` がログインユーザーのホーム（環境変数 `HOME` ではなく `getpwuid_r(geteuid())` の `pw_dir`）の `LaunchAgent` と同じパスを指すときだけ `launchctl` を呼ぶ（[root ADR 0224](adr/0224-test-isolation-from-resident-daemon.md)）。`launchctl` の `bootout` と `kickstart` は Label でサービスを指し、別の `HOME` から呼ぶと本物のサービスを止めるためである。一致しないとき、または `pw_dir` を得られないときは、`install` と `uninstall` は plist の書き込みと削除だけを行って標準エラー出力へ `warning: <path> is outside the login user's LaunchAgents (<pw_dir>/Library/LaunchAgents); skipping launchctl` を出し、`start` と `restart` はデタッチした子プロセスで起動し、`stop` は IPC の `Shutdown` だけを送る。
環境変数 `VOXID_SERVICE_COMMAND_LOG` が空でないとき、`voxid daemon` と `voxid service` は `launchctl`、`systemctl`、`schtasks`、`reg` を起動せず、argv を空白区切りの 1 行にしてこのパスのファイルへ追記し、成功したものとして扱う。追記できないときは `EXIT_IOERR` で終わる。`voxid-cli` の結合テストは、この変数とホーム、設定、ログ、ランタイムディレクトリの環境変数をテスト用のディレクトリへ向ける共通ヘルパー `isolated_voxid`（`crates/voxid-cli/tests/common/mod.rs`）だけを通して `voxid` を起動する（[root ADR 0224](adr/0224-test-isolation-from-resident-daemon.md)）。
`default_runtime_dir()` は `geteuid()` で実行ユーザーを識別して `0o700` で作成し、`engine.sock` は `0o600` で作成する。
`IpcServer` は接続ごとにピア UID（macOS/BSD は `getpeereid`、Linux は `SO_PEERCRED`）を検証し、不一致接続をハンドラ呼び出し前に切断するとともに、`IpcRequest::Hello { protocol_version }`（`IPC_PROTOCOL_VERSION = 1`）で不一致時に `protocol_mismatch` エラーを返す。
波形とメーターの配信は `Voxid.driver` の `/voxid-shm-v1` から分離したユーザー限定共有メモリリング `TelemetryShmRing`（Unix は `/voxid-telemetry-<uid>-v1`、`0o600`、Windows は現在のユーザーだけに許す名前付きの共有メモリ `Local\voxid-telemetry-<SID>-v1`、seqlock + `epoch` + `write_seq`、1 ライター / N リーダー）およびフォールバック `IpcRequest::PollTelemetry` を用いる。Windows のエンジンの端点は名前付きパイプ `\\.\pipe\voxid-engine-<SID>-<実行時ディレクトリの絶対パスの SHA-256 の先頭 16 桁>` であり、DACL と `PIPE_REJECT_REMOTE_CLIENTS` で現在のユーザーに限り、接続ごとに相手の SID を確かめる。`voxid-gui` は常に上記の手順で接続・自動起動し、取り除いた `--embedded` と `--allow-embedded-fallback` を渡されたときは標準エラー出力へ `error: --embedded was removed (root ADR 0226); voxid-gui always connects to the voxid daemon` の形の文を出して終了コード 1 で終わり、環境変数 `VOXID_EMBEDDED` は `warning: VOXID_EMBEDDED is ignored (root ADR 0226)` を一度出して無視する（[root ADR 0226](adr/0226-gui-always-attaches-to-daemon.md)）。`AttachedClient` 終了時は `IpcRequest::Shutdown` を送信せず常駐デーモンと音声処理を維持する（明示的停止は `stop_engine_and_shutdown` で行う）。

Unix の常駐デーモン（`voxid::host::run_headless_daemon`）と `voxid-gui` の `GuiEngineBridge` は、音声 I/O の起動、失敗時の `TimerFallback` 退避、警告収集、および未回復時の `AudioGraph` 返却を `PlatformAudioIoDriver::start_with_config_and_fallback`（戻り値 `IoStartupOutcome`）で共通化している（[ADR 0173](adr/0173-daemon-realtime-audio-io-startup.md)）。
`run_headless_daemon` は `prepare_daemon_io_driver` で、macOS では `MacOsShmAudioBackend::shared_arena()` を `PlatformAudioIoDriver::set_virtual_shm_arena` に配線する。
その上で `run_headless_daemon` は `io_driver.start(graph)` を使わず `runtime.config()` に基づく設定駆動起動を実行し、起動ログに `clock_mode` を出力する。
`spawn_cli_io_restart` と `reload_from_disk` は同一の `PlatformAudioIoDriver` インスタンスと `virtual_shm_arena` を引き継ぎ、`spawn_cli_io_restart` の通常復旧経路も `start_with_config_and_fallback` を再利用する。
また、`TelemetryShmReader::drain_into` はループ終了後の `self.last_seq` を処理またはオーバーフロー回避で進めたカーソル `seq` に更新し、ドレイン中の並行プッシュによる未読バケットの読み飛ばしを防ぐ。
さらに、デーモンの `IpcRequest::Status` ハンドラ（`handle_ipc_request`）は `merge_io_driver_stats` により `io_driver.stats()` の `clock_mode`、`is_running()`（停止時は `running = false`）、および `actual_buffer_frames > 0` 時の `latency_metrics` 全 6 フィールド・`block_size_frames`・`estimated_latency_ms` を `runtime.status()` にマージして返し、`AttachedClient` 側トップバーの遅延内訳を実測値と一致させる（[ADR 0180](adr/0180-buffer-size-switch-crackling-and-degraded-io.md)）。

常駐デーモンの診断ログ出力、ローテーション、秘密情報マスク、および参照コマンドは、`crates/voxid/src/diagnostics.rs`（`DiagnosticLogWriter`、`CaptureDiagnosticCounters`、`DiagnosticMetricsTracker`、`redact_log_message`、`select_log_open_target`、`plan_open_logs_command`）と `voxid daemon logs` で提供する（[ADR 0182](adr/0182-daemon-diagnostics-log-output.md)）。
ログディレクトリは非空非空白の環境変数 `VOXID_LOG_DIR`、`config.toml` の `[logging].dir`、OS 標準ディレクトリ（macOS: `~/Library/Logs/voxid/`、Linux: `$XDG_STATE_HOME/voxid/` または `~/.local/state/voxid/`、Windows: `%LOCALAPPDATA%\voxid\logs\`）の優先順で解決し、Unix ではディレクトリを `0o700`、ログファイルを `0o600` で作成・保守する。
ファイルは `DiagnosticLogWriter` が管理・ローテーションする本体ログ `daemon.log`（書式 `YYYY-MM-DDTHH:MM:SS.mmmZ <LEVEL> <component>: <message>`、`[logging]` の既定値は `max_file_bytes = 5_242_880`、`max_files = 5`、`metrics_interval_ms = 1000`、範囲外値はクランプせず `ValidationError::InvalidLoggingConfig` で拒否）と、`spawn_detached_daemon`・macOS `StandardOutPath` / `StandardErrorPath`・Linux `StandardOutput=append:` / `StandardError=append:` が捕捉する `daemon-bootstrap.log` に分離し、起動時に `daemon-bootstrap.log` が `max_file_bytes` を超えていれば `.1` へ退避して旧 inode と一致する `stdout`/`stderr` を `dup2` で新ファイルへ張り直す。
RT オーディオスレッド（`CaptureBridgePool::consume_slots`）は `SharedRingHeader`（48 バイト、アラインメント 8）を変更せず、`Arc<CaptureDiagnosticCounters>` の `AtomicU64`（`discard_events`、`discard_frames`、`startup_discard_events`、`startup_discard_frames`、`xruns`、`inactive_skips`）のみをロック・I/O・ヒープ確保なしで更新し、非 RT 制御ループ（`DiagnosticMetricsTracker`）が定常異常（実 xrun、定常破棄、`faulted_slots` 増加）を `WARN`、起動直後のプライミング破棄のみ（および `clock_mode` / `last_render_status` 変化や `faulted_slots` 減少）を `INFO`、`inactive_capture_skips` のみ増えた定常周期を非出力（`None`）に分類して出力する（[ADR 0203](adr/0203-capture-xrun-isolation-block-policy-and-startup-priming.md)）。
`redact_log_message` は長さ 4 以上の既知秘密値（`obs_websocket.password`、`password_env` 解決値、`local_bridge.auth_token`、自動生成トークン）と構造化形式（`Authorization: Bearer`、`password=`、`auth_token=`、`token=`）の値部分を `[REDACTED]` に置換し、`LocalBridgeConfig` の `fmt::Debug` も `auth_token` をマスクする。
`voxid daemon logs`（`--lines` / 非表示別名 `--tail`、`--follow`、`--bootstrap`、`--path`）は末尾からの逆方向チャンク読みで稼働中・停止中を問わず参照でき、`--follow` は 200 ms 間隔で追記とローテーション後の新 inode（および切り詰め）へ追従する。
macOS 実機での `LaunchAgent` 権限・`coreaudiod` 再起動ログ・ローテーション・`Open Logs` 手動確認（`A10`）が残るため、[ADR 0182](adr/0182-daemon-diagnostics-log-output.md) は `accepted-pending` のまま維持している。

OBS WebSocket v5 連携によるシーン連動プリセット切替は、`[obs_websocket]`（`ObsWebSocketConfig`、既定無効、`url = "ws://127.0.0.1:4455"`、`crossfade_ms = 30.0`、`on_disconnect = keep_current`）と専用ワーカー `ObsWebSocketClient`（`voxid-obs-ws`、容量 64 の非ブロッキング有界チャネル）で提供する（[ADR 0161](adr/0161-obs-websocket-scene-preset-switching.md)）。
`ws_common.rs` で WebSocket フレーム処理と Base64 エンコードを `LocalBridgeServer` と共有し、外部依存を追加せずに純 Rust の RFC 6234 SHA-256 チャレンジ応答認証、RFC 6455 マスク送信、`MAX_OBS_FRAME_BYTES`（64 KiB）の上限検査、およびジッター付き指数バックオフ再接続を行う。
非ループバックの平文 `ws://` URL は `allow_insecure_remote = true` が無い限り設定検証で拒否し、リモート `wss://` は TLS 未同梱エラー `EngineError::UnsupportedTarget` として安全に失敗させる。
`password` は `Debug` 出力、ログ、GUI、および `voxid obs status` のいずれでも `[REDACTED]` にマスクし、`password_env` は環境変数名と設定有無のみを表示する。
シーン変更（初期 `GetCurrentProgramScene` 応答および `CurrentProgramSceneChanged` イベント）は `EngineReconciler::diff_with_crossfade` と `commit_config_on_runtime_with_crossfade` を経由し、`EngineCommand::SetSmoothingMs` で `crossfade_ms`（`0.0..=500.0` ms）の線形ランプ長を適用して `SwapCompiledGraph` を伴わず切り替える。
指令のキューの空きの不足で断られたシーンと、`config.toml` が変わってから取り込むまでの間に届いたシーンは、「復旧の終わりを待つ変更」のとおり、待ってから適用する（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md)）。
GUI の設定モーダルは `SettingsTab::Obs`（`OBS` タブ）で接続状態、マスク済みパスワード、非ループバック警告、切断時ポリシー、および `scene_bindings` 編集を提供し、CLI は `voxid obs`（`status`、`set`、`bind`、`unbind`、`list-bindings`、`--password` 引数なし）を提供する。

デスクトップ常駐時のメニューバー（macOS）とシステムトレイ（Windows、Linux `ksni`）は、`voxid-gui` の任意 feature `system-tray` 配下（`tray_native.rs`）に分離し、`wasm32` および既定ビルドへ OS トレイ依存（`tray-icon`、`muda`）を含めない（[ADR 0164](adr/0164-system-tray-menubar-status-and-bypass.md)）。
純粋ロジック（`crates/voxid-gui/src/tray.rs`）は `TrayIconState`（優先順位: `Disconnected` > `Degraded` > `Recording` > `MasterBypassed` > `Active`）、単行ステータスヘッダ整形（例: `ACTIVE | 48 kHz | 64f | Est. latency 3.2 ms | CPU 2.5%`）、`assets/icons/tray-*.svg` の 5 種単色ベクター SVG 埋め込み、`resvg` と `tiny-skia` によるテンプレート／カラー RGBA8 ラスタライズ、および決定論的 PNG コンタクトシート出力（`--render-tray-preview <dir>`）を提供する。
`StateAction::SetMasterBypass` を通じて `Master Bypass` と `OS Mute` は GUI トップバーと同一経路で双方向同期し、`Quit GUI` は `RuntimeMode::AttachedClient` かつ接続時のみ有効、`Restart GUI`（ID: `restart_gui`）は `RuntimeMode::AttachedClient` かつ `Restarting` でないとき（接続していないときとトレイ常駐のときも）有効（[root ADR 0227](adr/0227-tray-restart-gui.md)）、`Stop Engine & Quit` は `restore_os_output_mute_on_exit` で OS ミュート状態を復元した上で `voxid daemon stop` を呼び、最大 3 秒待って終了する。
この呼び出しは `ServiceStopper`（`crates/voxid-gui/src/bridge/service_stop.rs`）が受け持ち、次のログインまでサービスも止める。コマンドが失敗したときと、GUI の実行時ディレクトリがサービスの使う既定（`voxid::engine::service_runtime_dir`）と違うときは、`stop_engine_and_shutdown()` で `Shutdown` だけを送る。デーモンに接続していないときの `Cmd+Q` やウィンドウを閉じる操作は、サービスを止めない（[root ADR 0242](adr/0242-service-daemon-waits-for-engine-lock.md)）。
CI の `test-gui` は六つの組に分かれ（[root ADR 0245](adr/0245-shard-slow-ci-test-jobs.md)）、`adr0164_tray_snapshots` を動かした組が、ヘッドレス PNG スナップショット（`target/tray-snapshots/`）を `voxid-tray-snapshots` アーティファクトとしてアップロードする。`release-and-nightly.yml` は `--features native-window,system-tray` でビルドしてプレビューと初期化スモークログを保存する（実機上の明暗背景視認性とクリック操作確認は手動確認対象）。

メニューバーとシステムトレイには、オーディオエンジン状態行 `status_header` の直下に読み取り専用の常駐デーモン状態行 `daemon_status_row`（`DaemonLifecycleState`: `Running { pid }`、`Stopped`、`Restarting`、`Embedded`、`Disconnected`、`NotResponding { pid }`、`Starting { pid }`、`Error { message }`。単一行正規化かつエラー付加文言は上限 64 文字、超過時は末尾 `...`）を追加し、セパレータ下部に `Restart Daemon`（再起動中は `Restarting Daemon...`）、`Open Logs`（ID: `open_logs`、`RuntimeMode::WasmInProcess` 以外で常時有効）、`Restart GUI`、`Quit GUI`、`Stop Engine & Quit` の順に配置する（[ADR 0174](adr/0174-tray-daemon-status-and-restart.md)、[ADR 0182](adr/0182-daemon-diagnostics-log-output.md)、[root ADR 0227](adr/0227-tray-restart-gui.md)）。
メニューの文字に含まれる `&` は、そのまま `&` と表示する。`tray_native.rs` は、`muda` が一つの `&` をニーモニックの印として扱うため、`muda` に渡す項目の文字をすべて `escape_menu_text` に通して `&&` に置き換える（ツールチップの文字は置き換えない、[root ADR 0234](adr/0234-window-content-size-persistence-and-tray-ampersand.md)）。
`Open Logs` は `DaemonLogOpener`（本番実装 `OsDaemonLogOpener` は Unix・Windows の双方で有効、`WasmInProcess` は `WasmNoopDaemonLogOpener`）を経由し、`select_log_open_target` が空ファイルやディレクトリを作らずに存在する `daemon.log` または親ディレクトリを選び、`plan_open_logs_command` がシェルを介さずに macOS `/usr/bin/open`（ファイルは `-t` 付き）・Linux `xdg-open`・Windows `explorer.exe` を起動する。
`GuiEngineBridge::is_connected()` は `!self.shut_down && self.daemon_lifecycle_state.is_connected()` を返し、`self.bridge == None` 時も `disconnected_runtime_mode()` が接続ポリシーから想定 `RuntimeMode` を投影して再初期化停止中かつ `AttachedClient` 想定であれば `restart_daemon_enabled` を有効とし（再初期化中は `Daemon: Restarting...` / `Restarting Daemon...` で無効化）、`quit_gui_enabled` は `Restarting` 中に必ず無効とする（[root ADR 0220](adr/0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md)）。
再起動の正本は共通 CLI サブコマンド `voxid daemon restart`（Unix では `Privilege::Root` を `EXIT_NOPERM` で拒否し、純粋関数 `plan_daemon_restart` の OS 別計画に従って `IpcRequest::Shutdown`、ロック／ソケット解放待機、サービスマネージャまたはデタッチ起動、`IPC_PROTOCOL_VERSION` を検証する `Hello` 待機を順に実行する。Windows では、解放待機と `schtasks /End` の後に別のプロセスがロックを握っていれば、起動せずに `EXIT_IOERR` で失敗する）とし、GUI は `DaemonRestartController` を経由してバックグラウンドで非ブロッキング実行する。`daemon restart` は、デーモンを止める前に `config.toml` の有無を一度だけ確かめる。無いのに指定も無いとき、または有無を確かめられないときは、何も止めずに `EXIT_IOERR` で失敗する。`config.toml` が無くても `--allow-missing-config` があれば、デーモンを止め、サービスには頼まずに `run --foreground --allow-missing-config` をデタッチして起動する（Windows の `schtasks /End` は呼ぶ）。ファイルは作らない。GUI はこの指定を常に渡す（[root ADR 0244](adr/0244-restart-daemon-without-config-file.md)）。例外として `self.bridge == None` 時は不要な `IpcRequest::Shutdown` 送信と起動競合を避けるため `voxid daemon restart` CLI ではなく共通の `start_bridge_reinit` による再接続優先フローを用い（`engine.lock` 保持中は重複 `spawn_daemon` を呼ばず待機し、ロック保持のままタイムアウトした場合は `EngineError::AlreadyRunning`、解放時は `EngineError::NotRunning` を返す）、完了は `tick_loading`、`poll_tray_backend`、および非表示時 `tick_ui` の `poll_bridge_reinit()` で回収する（診断モーダル閉鎖中かつ `active_action == None` のときはモーダルの `feedback` を上書きしない、[root ADR 0220](adr/0220-tray-restart-daemon-reconnect-when-bridge-unavailable.md)）。

`voxid daemon restart` は、`config.toml` の有無を確かめた後、`Shutdown` を送る前に、デーモンが起動中かを見る（[root ADR 0260](adr/0260-wait-for-starting-daemon.md)）。
起動中なら、`Shutdown` もサービスのコマンドも送らずに待つ。`voxid: the daemon (PID <PID>) is still starting; waiting for it` を標準エラー出力に出し、起動を終えて `Hello` に応答したら、`already started; not restarted` と出して終了コード 0 で終わる。起動が 120 秒を超えるか、起動中のデーモンが終わったら、上の手順で起動し直す。
新しいデーモンの `Hello` を待つ時間は 5 秒、macOS のサービスでは 15 秒である。起動中の時間は、合わせて 120 秒までは、これに数えない。
起動の途中で落ちて起動し直すことをくり返すデーモンでは、どちらの待ちも 120 秒で打ち切り、`the daemon keeps starting anew without becoming ready` と標準エラー出力に出して、終了コード 74 で終わる。

##### 止まらないデーモンの強制終了

`voxid daemon restart` は、`Shutdown` を送る前にロックの持ち主を覚え（`voxid::engine::LockHolder`）、送った後に終わるのを 3 秒待つ（[root ADR 0255](adr/0255-force-restart-unresponsive-daemon.md)）。
待った後も同じプロセスがロックを握っていれば、`--force` の有無で次のように分かれる。持ち主が替わっていれば、待機中のデーモンが引き継いだとみて、止まらないデーモンとはみなさない。前の持ち主が不明で、今の持ち主が分かるときも、替わったとみなす。

`--force` が無いときは、終了コード 75（`EXIT_TEMPFAIL`）と、`--force` を案内する文で終わる。デタッチして起動するときと Windows では、起動せずにすぐ終わる。macOS と Linux のサービスでは、サービスのコマンドを呼び、`Hello` の待ちが失敗した後に確かめる。

`--force` を付けると、計画の起動の段の直前に `ForceStop` が入る（純粋関数 `with_force_stop`）。

1. `Shutdown` に `Ok` が返ったときは、録音を閉じる時間を与えるために、終わるのを 3 秒ではなく 10 秒待つ。
2. 止まらないデーモンを、下の確かめの後に `SIGKILL`（Windows では `TerminateProcess`）で終わらせる。
3. そのプロセスが終わり、ロックを放すのを最長 3 秒待つ。終わらなければ、起動せずに終了コード 75 で失敗する。
4. macOS のサービスに起動を頼む計画では、`engine.state` で前と違うと分かる新しい持ち主が現れるのを最長 3 秒待つ。現れれば `launchctl` を呼ばない。`kickstart -k` が、引き継いだデーモンを止めるためである。

終わらせる前の確かめ（`voxid::engine::end_daemon` と純粋関数 `check_force_stop`）は、次をすべて求める。一つでも満たさないか、調べられなければ、誰も終わらせず、新しいデーモンも起動せずに、理由を示して `EXIT_IOERR` で失敗する。

- 起動中（`Starting`）でない。
- ロックが握られていて、`engine.state` の PID と開始時刻が、覚えたものと同じである。`engine.lock` の PID も同じである（Windows では、ロックの間は読めないので確かめない）。
- その PID のプロセスの開始時刻が同じで、利用者が自分と同じで、名前が `voxid`（Windows では `voxid.exe`）である。

Linux では `pidfd`、Windows ではプロセスのハンドルを確かめの前に開き、それを使って終わらせるので、PID が使いまわされても別のプロセスには届かない。

隠しオプション `--expect-daemon <PID>:<開始時刻>` は、終わらせてよい相手を指定する（`voxid::daemon::ExpectedDaemon`。相手が分からなかったときは `unknown`）。`--force` と一緒にだけ使える。
今の持ち主が相手と違えば、`Shutdown` も強制終了も送らず、`EXIT_IOERR` で失敗する。誰もロックを握っていなければ、`Shutdown` を送らずに起動へ進む。

GUI は、利用者が頼んだ再起動が終了コード 75 で失敗したときだけ、確認（`OverlayState::ForceRestartConfirmation`、題は `Force Restart Daemon?`、ボタンは `Cancel` と `Force Restart`）を出す。まだ一度もつながっていない GUI では、利用者が押した再接続が `AlreadyRunning` で失敗し、デーモンが起動中でもないときに出す。自動の接続では出さない。
本文は、最後に受け取った `Status` が録音中か、録音中でないか、`Status` を一度も受け取っていないかの三つで変わり、録音中だったときは、録音が終わることと、終わりの最大で約 5 秒が欠けうることを示す。
`Force Restart` を押すと、CLI の引数に `--force` と、確認に出したデーモンの `--expect-daemon` を足して裏のスレッドで動かす。つながっていない GUI は、その後につなぎ直す。強制の再起動が失敗したときは、もう一度は尋ねず、理由を `last_error` に出す。
確認が開いている間にデーモンの様子が変わったときは、次のとおりに進む。接続を断られただけでは閉じない。

- デーモンが終わってロックが空いたときは、確認を閉じ、頼まれた再起動を `--force` なしで続ける。つながっていない GUI は、再接続を続ける。
- 別のデーモンがロックを握ったときは、確認を閉じる。つながっていない GUI は、そのデーモンへつなぐ。
- デーモンが応答したときは、確認を閉じる。溜まっていた `Shutdown` で後から終わることがあるので、その後の 30 秒の間にロックが空けば、再起動を続ける。

ロックは 1 秒ごとに見る。利用者が `Cancel` を押した後は続けない。Foley の編集画面を確認で置き換えるときは、試聴を止める要求を裏のスレッドで送り、答えを待たない。
ほかの確認が開いているときは、それを置き換えず、失敗の文を出す。

再起動開始前には `flush_pending_save()` で保留中の `config.toml` 保存をフラッシュして旧 `PersistentIpcClient` を閉じ、`os_output_mute_guard` を維持したまま、`Restarting` 中の二重実行を抑止する。
再接続時は `Hello` 折衝後に `TelemetryShmReader` を再オープンして `last_seq` を `0` にリセット（開けない場合は `PollTelemetry` フォールバックへ切替）して `GetConfig` と `Status` を同期し、`protocol_mismatch` 発生時は GUI 内のエンジンへフォールバックせず `DaemonLifecycleState::Error` へ遷移する。起動の時点で接続に失敗したときは、`protocol_mismatch` なら `BridgeLink` の `disconnected_daemon_lifecycle` を `Error { message }` として診断の理由に `ProtocolMismatch` を出し、自動起動の失敗や待ちの時間切れ（`NotRunning`）とロックだけが握られている場合（`AlreadyRunning`）は `Disconnected` として理由を `DaemonDisconnected` とする（[root ADR 0226](adr/0226-gui-always-attaches-to-daemon.md)）。その後の自動の接続は、デーモンが応答したのにつながらなかったとき（`protocol_mismatch`、`config.toml` の誤り、誤った形の応答）だけ、この状態と `last_error` を新しい理由に替える。応答の無い試みでは替えず、トレイは `Restarting` にならず、`Restart Daemon` は押せるままである。つながると、`last_error` からは接続の失敗の文と `NotRunning` の文だけを消す。手動の再接続では `last_error` をすべて消す。どちらの接続でも、UI スレッドはデーモンの応答を待たず、設定をデーモンのものに置き換え、`undo_stack` と `redo_stack` を空にし、未接続の間に設定が変わっていれば `last_error` に "Changes made before the audio service connected were not kept." と出す（[root ADR 0253](adr/0253-attach-automatically-when-late-daemon-answers.md)）。接続中の GUI は、他の IPC クライアントによる録音の開始と停止を、デーモンの `Status` を最短 250 ms（`RECORDING_STATE_POLL_INTERVAL`）ごとに問い合わせて知る。デーモンが起動時や I/O の切り替えで出したドライバーの警告は `IoDiagnostics.recent_warnings` に入り、GUI はそのうち未表示のものをエラーバナーへ出す（[root ADR 0226](adr/0226-gui-always-attaches-to-daemon.md)）。

#### 接続していたデーモンが止まったときと戻ったとき

GUI は、操作が無くても、[問い合わせのスレッド](#デーモンへの問い合わせのスレッド)が送る定期の要求の結果で、接続していたデーモンが止まったことと戻ったことを知る（[ADR 0174](adr/0174-tray-daemon-status-and-restart.md)、[ADR 0185](adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md)）。
ウィンドウが見える間は、録音の状態を知るための問い合わせ（最短 250 ms ごと）を使い、トレイに常駐してウィンドウが見えない間は、1,000 ms ごとの問い合わせを使う。
このために増える要求は無い。

- 止まったと扱う条件: エンジンの端点が無いか、接続を拒むとき（`EngineError::NotRunning`）は `Disconnected` とする。つなぎ直した相手の版が違うとき（`ProtocolMismatch`）は `Error { message }` とする。応答が時間切れになっただけのときは、止まったと扱わない。
- 止まったときの表示: `audio-status-label` は `STOPPED`、トレイは `DISCONNECTED` と `Daemon: Disconnected`、診断の理由は `DaemonDisconnected`、BGM Deck とフォーリーループは不明になる。録音中の表示は消える。保存を待っている編集は、`config.toml` へすぐに書く。GUI はデーモンを自分では起動せず、診断の `Reconnect Audio Service` とトレイの `Restart Daemon` を案内する。
- 止まっている間の編集: 受け取るデーモンが無いので失敗として `last_error` に出し、値は変えない。
- 戻ったとき: 次の問い合わせに応答があると、`GetConfig` と `Status` を問い合わせのスレッドから読み、テレメトリを開き直し、`engine.lock` の PID で `Running { pid }` に戻す。表示する設定は、戻ったデーモンのものに置き換える。`last_error` は、内容が `NotRunning` のときだけ消す。
- デッキと機器の変更でない要求の応答が時間切れになったとき: デーモンは、GUI が待つのをやめた後でも要求を適用することがある。GUI は操作を失敗として `desired_config` を戻し、`last_error` に `timed out waiting for the audio service to answer; it may be busy` と出す。次の問い合わせに応答があると、戻ったときと同じ同期でデーモンの設定を読み直し、適用されていた変更を取り込んで保存し、時間切れの文を `last_error` と診断モーダルから消す。読み直すまでは、`config.toml` への 5 秒後の保存をしない。読み直す前に次の変更をしたときは、先にデーモンの設定を読み、その上に変更を重ねて送る。保存を待っている編集は、読み直した設定の上に重ね、その次の変更が失敗しても残す（[root ADR 0241](adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md)）。
- 問い合わせの合間に別のデーモンへ替わったとき: 止まったとは表示せず、接続のやり直しの回数（問い合わせのスレッドの `PersistentIpcClient::reconnect_count`）が変わったことで気づき、戻ったときと同じ同期をする。保存を待っている編集があれば、先に `config.toml` へ書いて `ReloadConfig` を送る。
- GUI が頼んだ再起動: `Restarting` の間は `Status` を問い合わせず、止まったと扱わない。再起動が失敗したときは `STOPPED` にし、診断モーダルを開いていなければ理由を `last_error` に出す。
録音中の再起動要求（`bridge.is_recording_active_for_quit(&self.state.audio_status)` で `AttachedClient` のライブ `IpcRequest::Status` を優先参照）は即座に停止せず `TrayDispatchOutcome::ConfirmRestartWhileRecording` と専用の `RestartConfirmationState` 確認モーダルへ遷移し、明示確認時（`confirm_restart_daemon()`）にのみ再起動を実行する。
`request_daemon_restart` は評価の初めに `cancel_gui_restart` で開いている GUI の再起動の確認を閉じる（[root ADR 0227](adr/0227-tray-restart-gui.md)）。
CI の `windows-gui-test` ジョブでは `cargo check -p voxid-gui --features system-tray` も検査する。

#### デッキと機器の変更の送信

デーモンは、変わった音声ファイルを展開し終えるか、機器のストリームを開き直すまで返事をしない。
そこで、デーモンにつないだ GUI は、次の二つの変更を UI スレッドの外で送り、結果をティックで受け取る。

- デッキの変更（[root ADR 0263](adr/0263-send-audio-file-changes-off-ui-thread.md)）: 曲やパッドの `id`、並び、パスか、デッキの入力の有無と有効・無効が変わるもの。差し替え、追加、削除、デッキの間の移動を含む。
- 機器の変更（[root ADR 0278](adr/0278-apply-device-changes-off-ui-thread.md)）: デーモンに機器のストリームを開くか閉じさせるもの。入力と出力の追加、削除、差し替え、並べ替え、ON/OFF、モニター機器、サンプルレート、バッファサイズ、SE キューの構成を含む。`ReconcilePlan::opens_or_closes_devices` が判定する。

どちらも、取り消しとやり直しを含み、構成プロファイルの切り替えと、外で変わった `config.toml` の取り込みを含まない。
`crates/voxid-gui/src/bridge/deck_commit.rs` のスレッド（`voxid-commit`）が、両方を合わせて一度に一つだけ送り、返事を 60 秒まで待つ。
`LiveCommit` で表せる変更は `LiveCommit` で送り、ほかは `Status` で版番号を確かめてから、別の新しい接続の `CommitConfig` で送る。

変更を送ってから、結果が決まり、その間に溜めた変更と停止も送り終えるまでの間を「返事待ち」と呼ぶ。
返事待ちの間、GUI は次のように動く。

- 設定の変更: 画面にすぐ示して溜め、返事の後に、ミュート、OFF、残りの順に分けて送る。デッキや機器の変更でないものも溜める。同じ値に戻った変更は送らない。
- 保存: `config.toml` への保存と、外で変わった `config.toml` の取り込みは、返事待ちが終わるまで延ばす。
- 停止: 録音、BGM、フォーリーのループ、SE のキューの待ちの消去は、対象ごとに一つ溜め、返事の後、次の確定より先に送る。録音の停止を最初に送る。止まるまでは、ボタンを `Stopping...`（SE は `Clearing...`、録音は `Stopping recording...`）として無効にし、録音の時間を進める。
- ほかの要求: 再生や録音の開始、構成プロファイルの切り替えなどは断る。機器の変更を待つ間は `Audio devices are still being changed. Try again in a moment.`、音声ファイルだけを待つ間は `Audio files are still loading. Try again in a moment.` と示す。
- 音声ファイルの表示: 差し替えた曲の故障のカードを `Loading...` に替える。500 ms を超えると `LoadingTracker` に `Loading audio...` を出す。
- 機器の表示: 500 ms を超えると、まだ音に入っていない機器のチャンネルとノードに、`Applying...`、OFF は `Turning off...`、ミュートは `Mute pending` と示し、入ったものから消す。`LoadingTracker` には `Applying audio device changes... Other changes take effect after this.` を、削除した機器には `Removing <機器の名前>...` を出す。
- 診断モーダルの結果: `Turned off ...` などの文は、返事待ちが終わってから示す。

結果は、次のように扱う。つまみやフェーダーのドラッグ中は、離すまで当てない。

| 結果 | 扱い |
| --- | --- |
| 認められた | 溜めた変更が残っていれば、上の順で送る |
| 残りの段が、復旧を理由に断られた（`io_recovering`、`io_recovery_stalled`、`only_stops_applied`） | 変更を画面に残し、デーモンの設定を読み直して、復旧の終わりを待つ（後述） |
| ほかの理由で断られた | 送った分だけを戻し、理由を示して、取り消しとやり直しの記録を消す。後の変更は残して送る |
| 版番号か、デーモンの PID が違う | 適用されていないので、デーモンの設定を読み、変更を重ねて送り直す。3 回送り直しても違えば、断られたときと同じに扱う |
| 分からない（時間切れ、切断） | 失敗とは示さない。ほかの要求に応答が届いてからデーモンの設定を読み、足りない変更があれば一度だけ送り直す。送り直しても適用されなければ、断られたときと同じに扱う |

復旧の終わりを待つ間は、次のように動く（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md)、`bridge/deck_commit/recovery.rs`）。

- 終わりの判定: `IoDiagnostics` を 1 秒ごとに読み、`io_state` が `recovering` でも `stalled` でもなくなったら、溜めた変更を合わせて一度だけ送り直す。それも断られたら、理由によらず、断られたときと同じに戻す。戻った機器は OFF のままである。
- 待つ上限: GUI がその復旧を最初に見た時（変更を断られた時か、`recovering` を読んだ時の早いほう）から数えて、130 秒たっても終わらなければ、溜めた変更を戻し、`Audio devices have not recovered for over two minutes, so the change was undone.` と示す。130 秒は、失ったストリームを閉じる 3 秒、開き直しを停滞とみなす 60 秒、直後の作り直しを停滞とみなす 60 秒の和に、読む間隔などの余裕を足した値である（[root ADR 0289](adr/0289-rebuild-audio-after-lost-recovery.md)）。同じ復旧が続く間に次に断られた変更は、`recovering` と分かればすぐに戻す。`stalled` には上限が無い。
- 今この待ちに入る場面: 復旧中に、機器の入力の追加、削除、選び直しか、全体の開き直しが要る変更を送ると、`io_recovering` か `only_stops_applied` で断られて待つ。ほかの変更は、キューに空きがあれば認められる。OFF もミュートも含まない変更は、空きが無いと `command_queue_full` で断られてすぐに戻る。
- 表示: `Applying audio device changes...` の代わりに、`recovering` なら `Audio devices are recovering. Your changes take effect after this.`、`stalled` なら `Audio devices are not responding. If audio does not come back, press Restart Daemon.` と示す（[root ADR 0289](adr/0289-rebuild-audio-after-lost-recovery.md)）。
- 待たないもの: ミュート、OFF、録音と再生の停止はすぐに送る。元に戻して差が無くなれば、送らずに待ちを終える。

OFF とミュートは、断られても、結果が分からなくても、画面と `config.toml` の値を戻さない。
3 回送り直しても適用されなければ、その機器に `Not applied` と示して返事待ちを終え、次の変更の前にもう一度送る。

変更をすべて送り終えると、一度だけ `config.toml` に保存し、`IoDiagnostics` を尋ねる。
録音の停止は、録音が止まるか、デーモンが終わるまで、送り直して失わない。
録音を止めている間に GUI を終了しようとすると、止まったことを確かめてから終わる。`NOT RESPONDING` のときと、デーモンにつながらないか再起動しているまま 3 秒たったときは、録音を止めずに終わるかを終了の確認で選ぶ。
Dock やログアウトから GUI が直接終わるときは、録音の停止をデーモンに送り、返事を最長 1 秒待って終わる。デーモンは、読み込みを終えてから録音を止める。

OFF、ミュート、機器の削除を溜めている間に GUI を終了しようとすると、`Turning off inputs and outputs before quitting...` と示し、デーモンに認められてから終わる。削除した機器がデーモンで OFF になっていれば、待たない。待つ間は、`Quit Anyway` と `Cancel` を選べる。
`Quit Anyway` と、確認を出せない終了では、設定を保存し、対象を無音にする要求（`SetInputEnabled`、`SetBusMute`、`SetGroupMute`）を送って、返事を待たずに終わる。送るのにかける時間は、全部で 1 秒までである。

`Restart Daemon` と GUI だけの終了は、デーモンに尋ねずに画面の設定を保存してから進む。再起動に失敗すると、溜めた停止と変更を戻し、動き続けているデーモンに送る。再起動の間に機器を変えると、画面に示して残し、再起動の後のデーモンに送る。

診断モーダルの `Choose Audio File` は、OS のファイル選択の画面を裏のスレッドで開き、選んだパスをティックで受け取る。
開いている間は、すべての `Choose Audio File` を無効にして `Choosing audio file...` と示し、ほかの操作は使える。
選んだパスは、受け取った時点の設定に当て、取り消しの記録を一つ積む。対象の曲やパッドが無くなっているか、構成プロファイルが替わっていれば、何も変えずに `The audio item is no longer there, so nothing was changed.` と示す。
macOS の実機で三つのデッキのファイルを続けて選ぶ確かめ（`A4`）が残っているので、[root ADR 0263](adr/0263-send-audio-file-changes-off-ui-thread.md) のステータスは `accepted-pending` のままである。
実機で入力の追加と ON/OFF をしても画面が動き続けることの確かめ（`A4`）が残っているので、[root ADR 0278](adr/0278-apply-device-changes-off-ui-thread.md) のステータスも `accepted-pending` のままである。

#### デーモンへの問い合わせのスレッド

デーモンが応答しなくても画面が固まらないように、デーモンにつないだ GUI は、定期の要求を UI スレッドの外で送る（[root ADR 0243](adr/0243-poll-daemon-off-ui-thread.md)）。
`crates/voxid-gui/src/bridge/daemon_poll.rs` のスレッド（`voxid-daemon-poll`）が、操作の送信とは別の接続を一つ持つ。

- 送る要求: `Status`、`SeQueueStatus`、`PlaybackStatus`、`IoDiagnostics`、機器の接続が変わったかもしれないときの `CatalogList`（[root ADR 0254](adr/0254-show-monitor-device-by-name.md)）、試聴中の `PreviewStatus`、共有メモリのテレメトリを開けないときの `PollTelemetry`、つなぎ直すときの `GetConfig`・`Status`・`ReloadConfig`。間隔は、UI スレッドから送っていたときと同じである。
- 送る順序: 一つずつ送り、前の要求の応答を待つ間は次を送らない。応答を待っている種類の要求は、重ねて頼まない。
- 受け取り: UI スレッドは、ティックの初めに、届いている応答だけを受け取る。ウィンドウが見えない間は、トレイの処理が受け取る。
- 操作との順序: GUI の操作が成功するたびに番号を進め、番号が今より古い応答は捨てる。`PollTelemetry`、`PreviewStatus`、`CatalogList` の応答は、操作で古くならないので捨てない。試聴を始めるか止めたときは、その前の `PreviewStatus` の応答を捨てる。
- エンジンの状態: UI スレッドは、表示のために `Status` の応答を待たない。`GuiEngineBridge::status()` は、最後に届いた `Status` を返す。デーモンにつながっていない間は、録音もしていない止まった状態を返す。ウィンドウが見える間は、定期の `Status` の応答をそのまま表示へ写す。操作の応答に含まれる `Status` も、最後に届いたものとして扱う。録音中かを確かめてから進む操作（終了、再起動、波形エディタを開く操作）だけは、`Status` を送って応答を待つ。
- つながり直しとの順序: 停止から戻ったデーモンや替わったデーモンの設定は、頼んだ時の GUI の設定と比べ、その後の GUI の編集を上に重ねて受け取る（`voxid::config_merge::merge_unsaved`、[root ADR 0241](adr/0241-merge-unsaved-gui-edits-with-external-config-changes.md)）。
- 終わり: GUI が終わるとき、デーモンの再起動を頼んだとき、`GuiEngineBridge` を作り直したときに、待たずに終わらせる。応答を待っている途中なら、その応答か時間切れ（最長 10 秒）の後に終わる。

送った要求に 3 秒応答が無いと、GUI は「応答が無い」状態（`NotResponding { pid }`）になる。
[デッキと機器の変更](#デッキと機器の変更の送信)の結果を待つ間だけは、変更を送ってから 60 秒たち、ほかの要求にも 3 秒応答が無いときに、この状態になる（[root ADR 0263](adr/0263-send-audio-file-changes-off-ui-thread.md)）。

- 表示: `audio-status-label` は `NOT RESPONDING`、トレイの行は `Daemon: Not responding`、トレイのアイコンは切断のものになる。診断の理由は `DaemonNotResponding` で、`Restart Daemon` と、止まらないときの[強制終了](#止まらないデーモンの強制終了)を案内する。
- 操作: 送らずに断り、理由を `last_error` に出し、値を変えない。`Restart Daemon` は使える。
- `Stop Engine & Quit`: GUI の実行時ディレクトリがサービスの使う既定と同じなら、`voxid daemon stop` を呼ぶ。サービスが動かしているデーモンは、サービスと一緒に止まる。サービスが動かしていないデーモンは、`Shutdown` に応答できないので止まらず、GUI だけが終わる（[root ADR 0242](adr/0242-service-daemon-waits-for-engine-lock.md)）。
- 終了: `is_connected()` は真のままなので、`Cmd+Q` はデーモンを止めない。終了と再起動の前の録音の確認には、最後に受け取った `Status` を使う。
- 戻るとき: 応答が一つでも届くと元の状態に戻り、断った理由を `last_error` から消す。通信の時間切れは応答に数えない。

応答が 3 秒無いとき、GUI は 1 秒おきに `engine.state` を見て、デーモンが起動中なら、`NotResponding` の代わりに「起動中」（`Starting { pid }`）と示す（[root ADR 0260](adr/0260-wait-for-starting-daemon.md)）。
`audio-status-label` は `STARTING`、トレイの行は `Daemon: Starting...`、診断の理由は `DaemonStarting` になり、待つように案内する。操作を断ることと、応答が届けば元に戻ることは、`NotResponding` と同じである。`Restart Daemon` を押すと、デーモンを止めずに起動が終わるのを待つ。
起動を終えてから 3 秒応答が無ければ、`NotResponding` に変わる。
まだつながっていない GUI の再接続が `AlreadyRunning` で失敗したときも、デーモンが起動中なら、診断と同じ文を理由として示す。

デッキと機器の変更のほかの操作は、今も UI スレッドで送って応答を待つ。
応答が無くなってから 3 秒たつ前の操作、終了、診断モーダルを開く操作は、最長 10 秒待つことがある。

macOS ビルド（`#[cfg(all(target_os = "macos", feature = "native-window"))]`）では、`QuitVoxid` アクションを `cx.bind_keys` で `cmd-q` に割り当て、`cx.set_menus` でネイティブアプリケーションメニュー `voxid > Quit voxid` を登録するとともに、`crates/voxid-gui/src/quit_guard.rs` の純粋関数 `is_quit_shortcut` で `on_key_down`（ルートおよび Settings モーダル、テキスト入力フォーカス中を含む）からも終了要求を受け付ける（[ADR 0175](adr/0175-macos-cmd-q-and-quit-confirmation.md)）。
すべての終了入口（`CmdQ`、`MenuQuit`、`WindowClose`、`TrayQuitGui`、`TrayStopEngineAndQuit`）は `VoxidApp::request_quit` へ集約され、`resolve_quit_target_mode` が `GuiEngineBridge::is_connected()` に基づいて終了方針（`QuitTargetMode::DetachKeepDaemon` または `QuitTargetMode::StopEngine`）を決定する。
`TrayQuitGui` は `AttachedClient` かつ接続時のみ有効とし、非該当時は無視（`QuitRequestOutcome::Ignored`）する。
終了前ガードは拡張可能な `#[non_exhaustive]` 列挙型 `QuitGuardReason` と述語関数 `QuitGuardPredicate`（`evaluate_quit_guards`、既定では `RecordingActive { elapsed_ms }`）で表し、`bridge.is_recording_active_for_quit(&self.state.audio_status)` で `AttachedClient` のライブ `IpcRequest::Status` を優先参照する。
録音中などのガードが有効なときは無確認終了を阻止して専用の `quit_confirmation` モーダル（`render_quit_confirmation_modal`、`.occlude()` 付き）を表示し、`DetachKeepDaemon` では 3 択（`Cancel`、`Quit GUI (Keep Recording)`、`Stop Recording & Quit`）、`StopEngine` では 2 択（`Cancel`、`Stop Recording & Quit`）を提示する（複数ガード時は各理由を列挙し、`Quit GUI (Keep Running)` / `Stop All & Quit` へ切り替える）。
確認ダイアログ表示中の再 `request_quit` は既存ダイアログを維持し、`Escape` は他のピッカーやメニューより優先して確認ダイアログを閉じる。
終了確定時は `execute_quit` が必要に応じて `stop_active_guards`（録音中なら `bridge.stop_recording()`。失敗時は終了を中止し、ダイアログを閉じて `last_error` に記録する。[デッキと機器の変更](#デッキと機器の変更の送信)の結果を待つ間は、録音が止まったことを確かめてから終わる）と `bridge.flush_pending_save()` を実行し、OS 出力ミュート復元（`restore_os_output_mute_on_exit`）は `execute_quit`、`on_app_quit`、`Drop` のいずれでも `stop_engine_on_exit` のときだけに制限する。
macOS 実機でのメニューバー操作および `Cmd+Q` 動作確認（`A5`）は未完了のため、[ADR 0175](adr/0175-macos-cmd-q-and-quit-confirmation.md) のステータスは `accepted-pending` のまま維持している。

`system-tray` が稼働中かつ `RuntimeMode::AttachedClient` で常駐デーモンに接続している場合、`DetachKeepDaemon` の着地はプロセス終了ではなくトレイ常駐モード（ウィンドウ非表示、低 CPU 待機）になる（[ADR 0185](adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md)）。
`resolve_quit_execution_action(target_mode, tray_active)` は、`StopEngine` で `StopEngineAndExitProcess`、`DetachKeepDaemon && tray_active` で `EnterTrayResident`、`DetachKeepDaemon && !tray_active` で `DetachAndExitProcess` を返す。
`VoxidApp::tray_active` は初期値を `false` とし、`main.rs` の `start_system_tray_loop` で `NativeTrayBackend::new` が成功した直後にのみ `gpui::QuitMode::Explicit` の設定とあわせて `true` にする。
`EnterTrayResident` のとき、`execute_quit` は必要に応じて `stop_active_guards` と `bridge.flush_pending_save()` を実行して `window_visible = false`、`tray_resident = true`、`last_hidden_status_poll_ms = None`、`quit_confirmation = None` を設定し、`bridge.shutdown()`、`bridge.stop_engine_and_shutdown()`、`restore_os_output_mute_on_exit()`、`quit_committed = true`、および呼び出し側の `cx.quit()` を実行しない。
macOS では呼び出し側（`QuitVoxid`、`on_key_down`、`on_window_should_close`、`quit-confirm-keep-btn`、`quit-confirm-stop-btn`、`start_system_tray_loop`）が `apply_tray_resident_hide`（`ActivationPolicy::Accessory` 切替後に `cx.hide()`）を呼び、トレイの `Hide Window` は `ActivationPolicy::Regular` を維持したまま `cx.hide()` を行う。
`on_window_should_close` は `EnterTrayResident` で `false` を返してウィンドウ破棄を防ぎ、`DetachAndExitProcess` と `StopEngineAndExitProcess` では `cx.quit()` を呼んでから `true` を返す。
`application().run(...)` の前には `Application::on_reopen` を登録し、`Show Window`（`TrayDispatchOutcome::ShowWindowFromTray`）、`on_reopen`、および非表示中の確認ダイアログ表示（`ShowConfirmation` / `ConfirmRestartWhileRecording`）では `restore_window_from_hidden` で `window_visible = true`、`tray_resident = false`、`last_hidden_status_poll_ms = None` へ戻し、滞留波形バケットの読み捨てと `refresh_preflight()` の上で `apply_tray_resident_show`（macOS では `ActivationPolicy::Regular` 切替後に `cx.activate(true)`）を実行する。
`TrayStatusInputs` には `tray_resident` フィールドを追加し、`tray_resident == true` のとき `build_tray_menu_snapshot` は `quit_gui_enabled` を `false` にする。
`restart_gui_enabled` は `tray_resident` によらない（[root ADR 0227](adr/0227-tray-restart-gui.md)）。
非表示中（`window_visible == false`）の `tick_ui()` は先頭で `poll_daemon_restart()`、`poll_config_watch()`、および `bridge.flush_debounced_save()` のみを実行して `false` を返し、`tick_waveform()`、`tick_loading()` 内の残りポーリング、`bridge.take_ipc_recording_update()`、`cpu_sampler.sample()`、および `tooltip_state.tick()` を停止する。
ただし、エンジンの IO のポンプ（`pump_engine_io`）は `tick_ui()` から独立したタイマーで回るので、非表示中も止まらない（[root ADR 0228](adr/0228-engine-io-pump-on-its-own-timer.md)）。
あわせて、`start_system_tray_loop` の `cx.notify()` 呼び出しを `app.window_visible && !outcomes.is_empty()` に限定し、`poll_tray_backend` が `TRAY_HIDDEN_STATUS_POLL_INTERVAL_MS`（`1000` ms）間隔の `bridge.refresh_tray_status_lightweight()` で `Status` と `IoDiagnostics` を 1 回ずつ尋ねる。応答は待たず、100 ms ごとのトレイの処理で受け取る（[root ADR 0243](adr/0243-poll-daemon-off-ui-thread.md)）。
macOS 実機でのトレイ常駐・復帰操作確認（`A5`）および CPU 使用率計測（`A6`）は未完了のため、[ADR 0185](adr/0185-keep-tray-visible-on-gui-close-while-daemon-running.md) のステータスは `accepted-pending` のまま維持している。

トレイの `Restart GUI` は、常駐デーモンを止めずに `voxid-gui` のプロセスだけを入れ替える（[root ADR 0227](adr/0227-tray-restart-gui.md)）。
`dispatch_tray_action(TrayAction::RestartGui)` は、`quit_committed` のときと `restart_gui_enabled` が偽のときは `TrayDispatchOutcome::None` を返す。
GUI の再起動の確認が開いているときはウィンドウを出して `ShowGuiRestartConfirmation` を返し、`QuitConfirmation` か `RestartConfirmation` が開いているときはその確認を変えずにウィンドウを出して `ShowWindowFromTray` を返す。
それ以外では、終了の確認と同じ `evaluate_quit_guards(DEFAULT_QUIT_GUARD_PREDICATES, &self.quit_guard_context())` で録音中かを判定し、理由があれば `build_gui_restart_confirmation_plan` で作った `GuiRestartConfirmation` の確認（題 `Restart GUI While Recording?`、ボタン `Cancel` と `Restart GUI`）を開いて `ShowGuiRestartConfirmation` を返し、理由が無ければ `TrayDispatchOutcome::RestartGui` を返す。
`start_system_tray_loop` は、`ShowGuiRestartConfirmation` を `ShowQuitConfirmation` と同じく `apply_tray_resident_show` で扱い、`RestartGui` では `execute_gui_restart(&mut OsGuiRestartLauncher)` が `true` を返したときだけ `cx.quit()` を呼ぶ。
確認の `Restart GUI` は `confirm_gui_restart` で確認を閉じ、`quit_committed` と有効の条件を評価し直して満たすときだけ `execute_gui_restart` を呼び、`Cancel` と `Escape` は `cancel_gui_restart` で確認だけを閉じる。
`request_quit_with_predicates` は評価の初めに `cancel_gui_restart` を呼ぶ。
`execute_gui_restart` は `BridgeEffect::FlushPendingSave` で保存待ちの `config.toml` を書き出し、`std::env::current_exe()` を `std::env::args_os().skip(1)` の引数のまま、環境変数 `VOXID_GUI_RESTART_WAIT_PID` に自分の PID を入れて `std::process::Command` で子として起動する（`plan_gui_restart_command`。macOS の `.app` でも `Contents/MacOS/voxid-gui` を直接起動し、再 exec と Launch Services は使わない）。
起動に失敗したときは `last_error` に理由を書いて `false` を返し、古い GUI は終了しない。
起動できたときは `commit_restart_exit` が `stop_engine_on_exit = false` にし、`bridge.shutdown()` で接続だけを切り、確認とオーバーレイを閉じ、`quit_committed = true` にする。
macOS、Linux、Windows の実機での確かめ（`A5` から `A9`）は未完了のため、[root ADR 0227](adr/0227-tray-restart-gui.md) のステータスは `accepted-pending` のまま維持している。

複数の構成プロファイル管理は、再利用可能なオーディオ設定一式を `config-profiles/<id>.toml`（`ConfigProfile`）へ分離し、マシンローカル設定（`window_bounds`、`ui_layout`、`local_bridge`、`obs_websocket`、`recording`、`assets`、`monitor_device`、`last_monitor_device`、`active_config_profile`、および基底 `audio`）をルート `config.toml` に保持する（[ADR 0167](adr/0167-multiple-configuration-profiles.md)、[root ADR 0254](adr/0254-show-monitor-device-by-name.md)）。
`VoxidConfig::active_config_profile`（既定 `None`）が `None` のときは従来のインライン構成として動作し、`Some(id)` のときは切替時に `merge_config_profile` でマシンローカル設定を維持した候補構成を構築する（`profile.audio` が `None` のときは基底 `audio` を継承する）。
ID 検証は `is_valid_config_profile_id` と `entity_path` で空文字列、先頭 `.`、`..`、`/`、`\`、空白、および記号を拒否し、ファイル書き込みは `write_atomic` で原子的に行う。
CRUD 操作は Save / Auto-save（`save_config_and_record` でオーディオ設定のみ書き戻し）、Save As（`--force` なしでは `ConfigProfileAlreadyExists` で拒否）、Duplicate、Rename（`active_config_profile` と `obs_websocket.scene_bindings[].config_profile_id` を同時更新）、Delete（アクティブ削除は `--fallback-inline` なしでは `ConfigProfileInUse` で拒否）、Export、および Import（ルート `config.toml` 非変更）を提供する。
切替は 4 段階（読み込みと ID 整合確認 → `merge_config_profile` と `validate()`（ダングリング `recording.target` を含む） → `EngineReconciler::diff_with_crossfade` と `commit_config_on_runtime_with_crossfade` → 成功時のみ `config.toml` を原子的更新）で実行し、失敗時は `active_config_profile`、ランタイム設定、および `config.toml` を切替前の値へロールバックする。
`ObsSceneBinding` は任意の `config_profile_id` を受け付け、`config_profile_id`、`snapshot_id`、`profile_id` のいずれか 1 つ以上で有効とし、複数指定時は構成プロファイル、ミキサースナップショット、ボイスプロファイルの順で単一候補へ合成して 1 回の `EngineReconciler::diff_with_crossfade` で適用する（`apply_obs_scene_binding_with_config_profile`）。
GUI のトップバーは `Config: <name>`（未設定時は `Config: (inline)`）セレクタとドロップダウンおよび Manage モーダルを提供し、CLI は `voxid config-profile`（`list`、`save`、`switch`、`rename`、`delete`、`export`、`import`）を提供する。

`engine.sock` のホット経路には固定長バイナリフレーミング、永続 IPC 接続（`PersistentIpcClient` および非ブロッキング複数クライアント対応の `IpcServer`）、および差分のみのライブコミットを導入している（[ADR 0166](adr/0166-binary-ipc-and-live-diff-commit.md)）。
`GuiEngineBridge::commit` は `EngineReconciler::diff` がバイナリ符号化対象の `ReconcilePlan::LiveCommands` を返したとき（31 バリアントの `EngineCommand` とドライバトグル。`GraphNodeParamKey` はリバーブ追加後の全 33 キーに対応）、`VoxidConfig` 全体を送らず `LiveCommitReq` のみを送信し、デーモンは `expected_revision` 一致時に `apply_live_commit_on_runtime` で差分を適用して `config_revision` を 1 加算し、`AckResp` のみを返す（空の `LiveCommitReq` は状態変更も加算も行わず同じ `config_revision` を返す）。
単一の `SetInputGainDb` 往復は要求 41 バイトと応答 20 バイトの計 61 バイト（`<= 128` バイト予算）で完了し、`Structural` 変更、`SetDuckingRule` を含む差分、および `enabled == false` の出力バスの `mute` 変更は `CommitConfigFullReq` へフォールバックする。
`RevisionMismatchResp` を受信した場合は `GetConfig` と `Status` で最新状態と `config_revision` を再同期した上で差分計算を 1 回だけやり直す。やり直しが失敗したときは、未保存の編集を、受け取った設定の上に残す。接続が EOF、`BrokenPipe`、`ConnectionReset`、またはタイムアウトで切断された場合は新規接続と `Hello` を再実行して最大 1 回だけ再送する。
なお、フレーム長は `MAX_IPC_PAYLOAD_BYTES`（16 MiB）、コマンド数は `MAX_LIVE_COMMANDS`（4096）、ドライバトグル数は `MAX_DRIVER_TOGGLES`（1024）、EQ バンド数は `MAX_EQ_BANDS`（8）をバッファ確保前に検査して超過や途中 EOF を拒否する。

`run_headless_daemon` 制御ループは末尾の固定 `sleep(10 ms)` に代えて、どの OS でも `IpcServer::wait_for_readiness(wait_timeout, None)` で待機する。Unix は `libc::poll` でリスナー fd と接続中クライアント fd（上限 `MAX_IPC_CONNECTIONS = 16`、任意の `wakeup_fd` を含めて最大 18 fd をスタック配列で監視）を待ち、Windows は名前付きパイプの受付と読み取りのスレッドが送る通知をチャネルの `recv_timeout` で待つ（[root ADR 0226](adr/0226-gui-always-attaches-to-daemon.md)、[ADR 0176](adr/0176-daemon-event-driven-ipc-wait.md)）。
`wait_for_readiness` は `self.state` のロックを解放してから `poll(2)` を呼び出し、正のサブミリ秒タイムアウトを `1 ms` に切り上げ、`Duration::ZERO` を `0`、`i32::MAX` 超を `i32::MAX` に飽和させ、`EINTR` 時に `IpcWaitOutcome::Interrupted` を返し、将来の外部起床向けに `WakeupPipe` を併せて提供する。
待機タイムアウトの上限は `DEFAULT_DAEMON_WAIT_TIMEOUT`（`10 ms`）であり、設定リロードのデバウンス期限 `pending_reload_at` があるときは残り時間と `10 ms` の小さい方へ切り詰める。
[2026-12-19 のベンチマーク記録](benchmarks/2026-12-19-adr0176-event-driven-ipc-latency.md)では `A1`（実デーモン待機経路の `LiveCommitReq` 往復）が `p99 = 0.129 ms`（予算 `<= 1.0 ms`）を達成した一方、`A2`（`TimerFallback` を含むアイドル時プロセス全体の 10 秒平均 CPU 使用率）は `1.026 %`（`proc_pidinfo`）で予算 `<= 1.0 %` をわずかに超過したため、[ADR 0176](adr/0176-daemon-event-driven-ipc-wait.md) は `accepted-pending` を維持している。

ハードウェア非依存のポータブル DSP チェーンプリセット（`*.voxid-chain.toml`）は、`crates/voxid/src/chain.rs`（`PortableChainPreset`、`format_version = 1`）で抽象スロット、中間 DSP ノード（`GraphNodeKind::Reverb` および `GraphNodeKind::VoiceIsolation` を含む）、`node_groups`、エッジ、および任意の `master_eq`、`howling_guard`、`embedded_voice_profiles` を扱う（[ADR 0170](adr/0170-portable-dsp-chain-toml-import-export.md)、[ADR 0193](adr/0193-voice-isolation-ns-and-aec-node.md)）。
エクスポート（`export_portable_chain`）は、`driver_device`、`audio_file`、`app_selector`、`assets`、`recording`、`local_bridge`、`auth_token`、`obs_websocket`、`password`、`password_env`、`network_audio`、`window_bounds`、`ui_layout`、`monitor_device`、`last_monitor_device`、および `active_config_profile`（ならびに `nodes[*].params` の `path` と `file`）を出力せず、`InputEndpoint` および `OutputEndpoint` グループを `node_groups` から除外したうえでエッジを抽象スロット単位（`InputEndpoint -> OutputEndpoint` は直積）へ展開し `(from, to)` で先着重複排除し、スロットラベルとノードラベル内の機密値やパス区切りをサニタイズし、出力 TOML にインポート側と同一の自己検証を実行する（[ADR 0194](adr/0194-endpoint-node-groups-without-in-or-out.md)）。
インポート（`parse_portable_chain`、`read_chain_str_from_reader`）は、入力サイズ `262_144` バイト（256 KiB、読み込み時は `take(MAX_CHAIN_BYTES + 1)` で制限）、ノード `128`、エッジ `512`、`node_groups` `32`、スロット片方向あたり `32`、`embedded_voice_profiles` `16`、およびメタデータ長を検査し、禁止キー、未知キー、未来または `0` の `format_version`、実行バイナリより新しい `min_voxid_version`、パラメータ範囲違反、端点ノード種別混入、スロット ID を `node_groups[*].node_ids` に含む定義、DAG 循環、グループ制約違反を拒否して、`serde` 生エラー文面を含まない日本語および英語の平易なメッセージを返す（[ADR 0194](adr/0194-endpoint-node-groups-without-in-or-out.md)）。
適用（`apply_portable_chain`）は全スロットのデバイス割り当てを検査し、`InsertIntoCurrent`（衝突時は `<prefix>-<id>` でリマップ、既存エンドポイント再利用は非グループノードに限定）または `ReplaceGraph` で構築した候補へ `validate()` を通してから `EngineReconciler::diff` 経由で反映し、既存の `profiles/<id>.toml` と内容が異なる同梱ボイスプロファイルを暗黙に上書きせず、失敗時は設定とランタイム状態を変更しない（[ADR 0194](adr/0194-endpoint-node-groups-without-in-or-out.md)）。
GUI はノードエディタツールバーおよび構成プロファイル管理モーダルに Export Shareable TOML / Import Shareable TOML の導線と、Preview & Slot Mapping ダイアログ（要約表示、単一一致時の自動選択、デバイス不在警告、現行設定への挿入または新規構成プロファイル保存）、ならびに 1 ステップ Undo 付きトースト（`undo_last_chain_import`）を提供する。
CLI は `voxid chain`（`export`、`import <FILE|->`、`--map <SLOT=DEV_ID>`、`--dry-run`、`--as-config-profile <ID>`、`--mode <insert|replace>`）を提供する。

### GUI モジュール構成、排他オーバーレイ状態、および UI パーツカタログ

`crates/voxid-gui/src/` は依存方向を一方向に保つ構造へ分割している（[root ADR 0178](adr/0178-gui-architecture-and-ui-component-catalog.md)、[root ADR 0225](adr/0225-module-responsibilities-and-layering.md)）。
`ui/`、`tray.rs`、および `features/`（`node_editor/`、`foley_editor.rs`、`chain_ui.rs`、`driver_setup.rs`、`deck_playback.rs`、`deck_state.rs`、`asset_library.rs`、`eq_panel.rs`）は `crate::app` を参照しない構成としており、外部テストは UI 定数やコントロールヘルパを `voxid_gui::ui::*` から直接参照する。
依存の向きは `main` → `app` → `features` → `ui`、`app` → `bridge` → `platform`、および `features` → `bridge`（`GuiEngineBridge` だけ）である（[root ADR 0229](adr/0229-allow-features-to-depend-on-bridge-facade.md)）。
`features/` が `bridge/` から参照してよいのは `crate::bridge::GuiEngineBridge` だけで、それも関数の引数の `&GuiEngineBridge` か `&mut GuiEngineBridge` としてだけ使う。`features/` の型は `GuiEngineBridge` を欄に持たず、`features/` の関数は `GuiEngineBridge` を作らず返さないので、持ち主は `app/` の `VoxidApp` だけである。`features/` のテスト（`tests.rs`）はこの制限を受けない。
`bridge/` は `features/` と `app/` を参照しない。ただし、`bridge/graph.rs` の `GuiEngineBridge::move_node_group` が `crate::node_editor::layout_group_members` を呼ぶ 1 か所は、例外として残している。
`features/` は各機能の状態と純粋ロジック（グラフの幾何とレイアウト、パラメータ、`WaveformEditorSession`、チェーンのダイアログ状態）を持ち、`VoxidApp` に結びつく描画と操作のアダプタ（`impl VoxidApp`）は `app/views/node_editor/`、`app/views/foley_editor.rs`、および `app/views/chain_ui.rs` に置く。移行中の互換のため、`voxid_gui::node_editor`、`voxid_gui::foley_editor`、および `voxid_gui::chain_ui` は `features/` の再エクスポートとして残す。SVG アイコン定義は `ui/icons.rs` に置き、`voxid_gui::icons` はその再エクスポートとして残す。
OBS のイベント、モニタの切り替え、I/O の停止回復（`poll_ipc`）と遅延保存（`flush_debounced_save`）のポンプは `app/lifecycle.rs` の `pump_engine_io` が受け持つ（[ADR 0225](adr/0225-module-responsibilities-and-layering.md)）。
`pump_engine_io` を呼ぶのは、同じファイルの `spawn_engine_io_pump` が起こすタイマーだけである。このタイマーは UI の tick（`UI_TICK_INTERVAL_MS`）とは別の定数 `ENGINE_IO_PUMP_INTERVAL_MS`（`33` ms）ごとに、`window_visible` を見ずに回り、`cx.notify()` を呼ばない。ポンプが変えた表示にかかわる状態は、次の `tick_ui` が拾う。`tick_ui` と `tick_waveform` はポンプを呼ばない（[root ADR 0228](adr/0228-engine-io-pump-on-its-own-timer.md)）。
`poll_ipc` は Unix の対象にだけあるので、Windows のポンプは遅延保存だけを行い、`wasm` のポンプは何もしない。

| パス | 役割 |
| --- | --- |
| `crates/voxid-gui/src/ui/` | 共通 UI 基盤（`tokens.rs`、`accessibility.rs`、`ia.rs`、`icons.rs`、`primitives.rs`、`controls.rs`、`overlay.rs`、`catalog.rs`） |
| `crates/voxid-gui/src/app/` | `VoxidApp` 本体（`mod.rs`、`state.rs`、`overlay_state.rs`、`actions.rs`、`lifecycle.rs`、`quit_controller.rs`、`tray_controller.rs`、`channels.rs`、`driver_assets.rs`、状態の型とそのアダプタ、`views/`） |
| `crates/voxid-gui/src/bridge/` | エンジン統合ファサード（`mod.rs`、`startup.rs`、`config_store.rs`、`ipc.rs`、`obs.rs`、`audio_io.rs`、`mixer.rs`、`graph.rs`、`profiles.rs`、`assets.rs`、`preview.rs`、`platform/`） |
| `crates/voxid-gui/src/features/` | 機能モジュール（`node_editor/` の `mod.rs`、`layout.rs`、`geometry.rs`、`params.rs`、`state.rs`、`foley_editor.rs`、`chain_ui.rs`、`driver_setup.rs`、`deck_playback.rs`、`deck_state.rs`、`asset_library.rs`、`eq_panel.rs`） |
| `crates/voxid-gui/src/app/views/node_editor/` | ノードエディタの `impl VoxidApp` アダプタ（`render.rs`、`interaction.rs`、`inspector.rs`） |
| `crates/voxid-gui/src/platform/macos_dock.rs` | macOS Dock アイコン設定 FFI |

`VoxidApp` の状態のうち、次の表の責務は、責務ごとの型に分けている（[root ADR 0240](adr/0240-split-voxid-app-state-by-responsibility.md)）。
この型を「状態の型」と呼び、`VoxidApp` はそれぞれを値として一つの欄に持つ。
設定の編集とエンジンへの反映、チャンネルの一覧の状態は、`VoxidApp` に直接置く。

| 状態の型 | 欄の名前 | 置き場所 | 責務 |
| --- | --- | --- | --- |
| `OsOutputMute` | `os_mute` | `app/os_output_mute.rs` | OS の出力のミュートと、終了時の復帰に要る記録 |
| `BridgeLink` | `bridge_link` | `app/bridge_link.rs` | 接続先のパスと、再接続の進行と、接続していたデーモンが止まったか替わったか |
| `ResidentWindow` | `resident` | `app/resident_window.rs` | ウィンドウの表示、トレイ常駐、終了の確定 |
| `DriverSetup` | `driver` | `features/driver_setup.rs` | ドライバの状態、導入と削除の進行、事前の検査 |
| `FormDrafts` | `forms` | `app/form_drafts.rs` | アセットの登録と設定の画面の、保存する前の入力 |
| `ConfigProfileForm` | `profile_form` | `app/config_profile_form.rs` | 設定プロファイルの画面の入力 |
| `LayoutState` | `layout` | `app/layout_state.rs` | ペインの寸法、ズーム、文字の大きさ、表示の切り替えと、`UiLayoutConfig` との変換 |
| `DeckState` | `deck` | `features/deck_state.rs` | BGM のトラックの選択、再生の表示、SE の検索と追加待ち |
| `AssetLibraryState` | `assets` | `features/asset_library.rs` | アセットの一覧、走査、取り込み、試聴の表示 |
| `WaveformFeed` | `waveform` | `app/waveform_feed.rs` | 波形の受け渡し、描画の作業領域、描画の間引き |
| `EqPanelState` | `eq` | `features/eq_panel.rs` | EQ の選択、ドラッグ、周波数の入力、曲線のキャッシュ |
| `NodeEditorState` | `node_editor` | `features/node_editor/state.rs` | ノードの選択、ドラッグ、配線、グラフの描画キャッシュ |
| `WorkspaceUiState` | `ui` | `app/workspace_ui.rs` | 開いているオーバーレイ、コンテキストメニュー、デバイス選択 |

状態の型の欄はすべて非公開で、`main.rs` を含む外のコードは、値を読むメソッドと、操作の名前を持つメソッドだけを使う。
状態の型は `VoxidApp`、`Context<VoxidApp>`、ほかの状態の型を参照せず、`GuiEngineBridge` を欄にも引数にも持たない。例外は `BridgeLink` で、再接続の準備のために `GuiEngineBridge` の準備の関数を呼ぶ。
状態の型は `cx.notify()` を呼ばず、`VoxidConfig` の写しを持たない。表示の変化は戻り値で返す。
状態の型の結果を `bridge`、`state`、再描画につなぐのは `impl VoxidApp` のメソッドで、これを「アダプタ」と呼ぶ。状態の型を定義するファイルに置くと非公開の欄が見えるので、アダプタは `app/os_output_mute_adapter.rs`、`app/bridge_link_adapter.rs`、`app/driver_setup_adapter.rs`、`app/layout_state_adapter.rs`、`app/tray_controller.rs`、`app/quit_controller.rs`、`app/lifecycle.rs`、`app/overlay_state.rs`、`app/driver_assets.rs`、`app/channels.rs`、`app/views/bgm_se.rs`、`app/views/eq.rs`、`app/views/node_editor/`、`app/views/settings.rs`、`app/views/modals.rs` に置く。
結合テストは、`os_mute()` と `os_mute_mut_for_test()` のように、状態の型ごとに一つずつある読む口と変える口を使う。`WorkspaceUiState` には口を置かず、公開の欄 `ui` をそのまま使う。
保存する表示の設定は、`LayoutState` の `apply_config` が `UiLayoutConfig` から読み、`write_into` が書き戻す。
ただし、`center_pane_mode`、`right_pane_collapsed`、`waveform_scope`、`timebase` の 4 つは `state`（`VoxidShellState`）が持ち、アダプタの `apply_ui_layout_config` と `persist_ui_layout` が受け渡す。
ノードエディタの選択は、`NodeEditorState` が一つの列挙型 `GraphSelection` で持つ（[root ADR 0246](adr/0246-single-source-for-overlay-and-selection-state.md)）。`state` の `graph_selection` はコアクレートの API を保つために残る欄で、GUI は読み書きしない。
`desired_config` のグラフが変わると、`app/actions.rs` の各経路がアダプタの `follow_graph_change` を呼び、グラフから消えたものを選択から除く。
欄の公開の範囲と参照の制限は、`crates/voxid-gui/tests/adr0240_app_state_boundaries.rs` が検査する。

さらに、`bridge/platform/` は共通フィールドを `BridgeCore::new` で一括初期化する構造を採用しており、Unix、Windows、および WASM の各プラットフォーム実装は `BridgePlatformAdapter` トレイトで分離している。
これにより、`obs_warnings` 初期化漏れのようなプラットフォーム片側欠落を型検査で防ぐ。

次に、GUI からの状態変更と副作用は `app/actions.rs` の単方向ディスパッチ経路へ集約している（[root ADR 0178](adr/0178-gui-architecture-and-ui-component-catalog.md)）。
`dispatch_action`（および Undo 記録付きの `dispatch_with_undo`）は純粋関数 `reduce_with_session` を介して `desired_config` と `SessionAudioState`（`master_bypass`）を更新し、`GuiEngineBridge::commit`（内部で `EngineReconciler::diff` を実行）または `bridge.set_master_bypass` でエンジンへ同期反映する。
`bridge` 側がエラーを返したときは `desired_config` と `session_audio` を直前の値へ巻き戻して `last_error` に記録する。
GUI の中でマスターバイパスの値を持つのは `VoxidApp` の欄 `session_audio` だけで、上部バーとトレイはこの値を表示する（[root ADR 0246](adr/0246-single-source-for-overlay-and-selection-state.md)）。
また、`desired_config` の遷移を伴わない保存、再起動、リロード、ハウリングリセット、再生停止、プレビュー停止、およびウィンドウ境界反映の副作用は `dispatch_effect` と `BridgeEffect` を経由する。
Undo および Redo の公開 API は `undo_config` および `redo_config` に一本化している。

また、UI ローカル状態は排他性を型で表す `WorkspaceUiState`（`app/workspace_ui.rs`、`VoxidApp` の欄 `ui`）へ整理している。
`OverlayState`（および判別子 `OverlayKind`）は `Settings`、`ConfigProfileManage`、`ChainExport`、`ChainImport`、`ChainPreview`、`FoleyEditor`、`DegradedDiagnosis`（[ADR 0192](adr/0192-degraded-status-diagnosis-and-recovery-ui.md)）、`Consent`、`RestartConfirmation`（[ADR 0174](adr/0174-tray-daemon-status-and-restart.md)）、`ForceRestartConfirmation`（[root ADR 0255](adr/0255-force-restart-unresponsive-daemon.md)）、`QuitConfirmation`（[ADR 0175](adr/0175-macos-cmd-q-and-quit-confirmation.md)）、および `GuiRestartConfirmation`（[root ADR 0227](adr/0227-tray-restart-gui.md)）を単一バリアントとして表す。
`ContextMenuState` は `ConfigProfileMenu`、`Channel`、`Node`、`Edge`、`Group`、`SePad`、`DeckTrack`、`Overflow`、および `AddNodePalette` の 9 バリアントを排他管理し、同時表示を高々 1 件に制限する（[root ADR 0201](adr/0201-ui-information-architecture-and-progressive-disclosure.md)）。
デバイス選択ドロップダウンは `DevicePicker` で表し、選択の種類と、選んだデバイスで置き換えるチャンネルを一つの値に持つ。
開いているオーバーレイ、メニュー、デバイス選択は `WorkspaceUiState` だけが非公開の欄に持つ。メニューとデバイス選択は一方を開くと他方を閉じ、オーバーレイを開くと両方を閉じる（[root ADR 0246](adr/0246-single-source-for-overlay-and-selection-state.md)）。
`active_overlay_kind` と `active_context_menu` はこの型の値を返す。
`OverlayState` の中身には、確認の文面、チェーンの適用前の確認、Foley エディタの編集中の値のように、閉じると捨てる値だけを置く。
閉じた後も残す値はオーバーレイの外に置き、設定のタブは `FormDrafts`、チェーンの書き出しと読み込みの下書きは `VoxidApp` の欄 `chain_export` と `chain_import`、診断の復旧の進行と結果は欄 `degraded_diagnosis_modal` が持つ。
オーバーレイを閉じたときの後始末（設定の入力の終了、設定プロファイルの改名の終了、チェーンのエラーの消去、Foley の試聴の停止）は、閉じる操作や閉じた理由によらず、`overlay_state.rs` の `clean_up_after_overlay` が行う。

情報設計（IA）と段階的開示は `crates/voxid-gui/src/ui/ia.rs`（`UiTier`、`UiRegionId`、`REGION_DENSITY_BUDGETS`、`NodePaletteCategory`）で規定し、`ui/controls.rs` および `ui/overlay.rs` に共通部品（`OverflowMenu`、`CollapsibleDetails`、`AddNodePaletteMenu`）を備え、`ui/catalog.rs` の `DEFAULT_CATALOG_ENTRIES` に `overflow-menu`、`collapsible-details`、`add-node-palette-menu` を登録している（[root ADR 0201](adr/0201-ui-information-architecture-and-progressive-disclosure.md)）。
既定状態の常時表示対話要素数は `TopBar <= 8`（異常・齟齬時 `+2`）、`SidebarHeader <= 4`（`Devices`、`Assets`、`+ Add ▾`）、`CenterToolbar <= 5`（[root ADR 0232](adr/0232-toggle-bottom-deck-from-center-toolbar.md)）、`WaveformToolbar <= 8`（`Channels ▾`、`Range ▾`、`Freeze`、`View ▾` の 1 行、`Buffer` 切替は `Settings -> Audio` へ移動）、`NodeEditorToolbar <= 8`（選択・配線時 `+3`、`+ Add Node ▾` に 4 カテゴリ 14 種 DSP ノードと `Group`、`Chain ▾`、`View ▾`、`Undo`/`Redo`、`Zoom`）、`BgmDeckHeader <= 5`（`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc`、[root ADR 0212](adr/0212-restore-bgm-deck-transition-controls.md)）、`SeQueuesHeader <= 2`（`...` メニュー、`Stream Deck Bridge` 詳細は `Settings -> Advanced` へ移動し異常時のみ警告バッジ表示）、`ModalPrimaryActions <= 3`（複数原因時 `<= 4`）に制限する。
ノード選択・エッジ選択・`Series` グループ選択時の編集面はキャンバス右上のフローティングパネル `inline-graph-param-panel`（`id_prefix = "inline-"`）1 箇所に一本化し、`node-inline-inspector` を廃止した。`NodeEditor` / `Split` で `VoiceConversion` ノード選択時は右ペインの重複描画を抑制し、非選択時は `id_prefix = "right-pane-"` を渡して要素 ID 衝突を防ぎ、チャンネル右クリックメニューの `ctx-ch-enable` / `ctx-ch-mute` 重複は 1 項目へ統合、`ctx-group-edit` は `inline-graph-param-panel` を開くよう修正した。`SettingsTab` は既定の `Recording` を維持したまま `Audio`（バッファサイズおよび `capture_block_policy` の切替、`StateAction::SetCaptureBlockPolicy` 経由、[ADR 0203](adr/0203-capture-xrun-isolation-block-policy-and-startup-priming.md)）、`Appearance`、`Advanced` タブを追加している。また、`degraded.rs` の `BufferOrSampleRateMismatch` 導出条件から `capture_block_policy` 由来の短周期ヒント（`runs shorter cycle than output`）を除外し、`Details / Advanced` 側へ案内を集約する。
仮想 I/O の OS 側向き表記およびペア追加動線（`pick-in-virtual`、`pick-out-virtual`、`pick-in-virtual-pair`、`pick-out-virtual-pair`、`insp-virtual-direction-hint`、`virtual-outputs-header` のホバーツールチップ、`settings-driver-direction-guide`、および `settings-driver-add-virtual-pair-btn`）はすべて段階的開示領域（ピッカー、選択時インスペクタ、ホバーツールチップ、および `Settings -> Driver`）へ収容し、全 8 リージョンの `REGION_DENSITY_BUDGETS` を変更しない（[root ADR 0221](adr/0221-virtual-io-os-direction-labels-and-pair-action.md)）。
テキスト入力フォーカスは `TextFocusTarget` で表現し、`Some(_)` の間はルート `on_key_down` の `Delete`、`Backspace`、および `Cmd/Ctrl+Z` による誤削除と誤 Undo を抑止しつつ、`Cmd+Q` と設定ショートカットは優先受理する。

すべてのモーダルは `ModalFrame`（または 2 択と 3 択に対応する `ConfirmDialogFrame`）を経由し、`.occlude()`、`rgba(BACKDROP_MODAL)`（`0x090d_16cc`）、およびポインタとスクロールイベントの伝播抑止を共通適用する。
`ModalFrame` は `clamp_modal_card_bounds` および `.viewport_size(viewport_w, viewport_h)`（未指定時も `backdrop` の `8.0 px` パディングとカード側 `.max_w_full().max_h_full()` の二重保護）によりカード幅を `min(spec.width_px, (viewport_w - 16.0).max(240.0))`（`320 px` 幅時は `<= 304.0 px`）、最大高さを `(viewport_h - 16.0).max(160.0)`（`640 px` 高時は `<= 624.0 px`）へ制限し、内部縦スクロール（`.overflow_y_scroll()`）を有効化する（[root ADR 0199](adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md)）。
`ToastBanner` も `.viewport_width(viewport_w)` と `.flex_wrap()` により狭幅ビューポート内へ収める。

WCAG 2.2 AA のターゲット寸法・テキスト拡大・文字間隔耐性・狭幅リフローは [root ADR 0199](adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md) で規定する。
小型ボタン群（`bin-dir-*`、`bin-mic-reset`、`recording-target-link`、`clip-{cid}`、`eq-freq-edit-btn`、`asset-import-status-dismiss`、`top_zone_id`）、ゲインフェーダー（`sb-fader-*`、`insp-fader-*`、視覚トラック `10/14 px` を中央維持した `24.0 px` ヒット領域）、4 箇所のペインスプリッタ（`PANE_DIVIDER_HEIGHT_PX = 24.0`、視覚バー `PANE_DIVIDER_VISUAL_HEIGHT_PX = 6.0` を中央維持。内側視覚帯の `BG_WINDOW` 黒帯を撤去してホバー時のみ `BG_CONTROL_HOVER` を適用し、`ReflowMode::ThreePane` の `deck-height-divider` は `.bg(rgb(BG_PANEL))` と上端 `.border_t_1().border_color(rgb(BORDER_SUBTLE))` で下部 `bottom-bgm-se-deck` と一体化させてデッキ側の重複 `.border_t_1()` を省略する。[root ADR 0216](adr/0216-fix-inspector-route-row-wrap-and-divider-chrome.md)）、およびノードエディタの縮小表示（`graph_zoom = 0.5..=2.0`、`EndpointZoomLayout` と `scaled_button_metrics`）は常に幅・高さともに `>= 24.0 px` を維持し、[ADR 0116](adr/0116-node-editor-pointer-group-drop-and-zoom-scaling.md) の `24.0 px` 未満縮小規定を置き換える。
アプリ全体のテキスト拡大率は `UiLayoutConfig.ui_text_scale`（`1.0..=2.0`、非有限値および旧 `config.toml` は `1.0`）として永続化し、`VoxidApp::render` が `window.set_rem_size(px(16.0 * ui_text_scale))` を適用する。
ノードエディタでは、保存した位置を表示倍率 `zoom * ui_text_scale` で画面の px に直すので、カードとグループの位置、間隔、幅が文字と同じ割合で広がる（[root ADR 0239](adr/0239-scale-node-positions-with-text-size.md)）。
`ui_text_scale` を変えても、保存した位置、`graph_zoom`、`graph_pan` は変えず、キャンバスの左上にある点を保つ。
`ui_text_scale` の操作 UI（`-`、倍率表示、`+`、`Reset 100%`、および `100%`/`125%`/`150%`/`200%` クイックボタン）は [root ADR 0201](adr/0201-ui-information-architecture-and-progressive-disclosure.md) に従い `Settings -> Appearance` タブのみに配置し、全画面共通の `Cmd/Ctrl + =/+`、`Cmd/Ctrl + -`、および `Cmd/Ctrl + 0` ショートカットでも変更できる。
WASM 版では起動時に `getComputedStyle(document.documentElement).fontSize` から初期倍率を取り込み、`crates/voxid-gui/index.html` の CSS に `1.4.12` 基準（行高 `1.5`、字間 `0.12em`、語間 `0.16em`、段落後間隔 `2em`）を適用する。
ネイティブ GPUI 側では `TextSpacingSpec::wcag_minimum()` と `relative(1.5)` の行高を適用し、`eq-freq-axis` の固定高とクリッピングを廃止して `axis_inner` に `min_h` を付与するとともに `plan_eq_freq_axis_labels_scaled` でスケールと余白係数に応じてラベルを間引く（[ADR 0068](adr/0068-eq-panel-frequency-axis-labels.md) の固定高・スケール無考慮規定を置換）。
また、インスペクタ出力ルーティング行は固定 `px` 幅から `rems` および文字間隔連動の `route_column_widths_px`（`ROUTE_TOGGLE_COL_REM = 2.75`、`ROUTE_TAP_COL_REM = 3.25`、`ROUTE_STEP_COL_REM = 2.25`、`ROUTE_LABEL_MIN_W_PX = 72.0`）と `effective_route_text_spacing()`（現行 `None`）経由の呼び出しへ移行し、通常 `1.0x` の `330.0` px サイドバーで 1 行収容を保ちつつ、`200%` 拡大や狭幅時の 2 段折り返し `aligned_route_row_responsive`（下段 `.justify_start()` 左端揃え、3 スペーサー保持）で列縦揃えを維持し、ズーム倍率ラベルは `min_w(rems(ZOOM_LABEL_MIN_W_REM))`（`2.25 rem`）、ゲイン数値は `min_w(rems(GAIN_DB_READOUT_MIN_W_REM))`（`4.5 rem`）へ改めている（[ADR 0195](adr/0195-inspector-routing-alignment-and-labeled-toolbars.md) の固定 `px` 列幅規定および [root ADR 0199](adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md) の常時 `wcag_minimum()` 適用・`ROUTE_LABEL_MIN_W_PX = 88.0`・折り返し下段右寄せを置換。[root ADR 0216](adr/0216-fix-inspector-route-row-wrap-and-divider-chrome.md)）。
主画面は `plan_shell_reflow_layout(viewport_w, viewport_h)` により `viewport_w < 640.0 px`（`SHELL_NARROW_REFLOW_BREAKPOINT_PX`）で `ReflowMode::SinglePane` へ切り替わり、`top-bar` 直下の `narrow-pane-tabs`（`Channels`、`Workspace`、`Voice`、`BGM / SE`）で単一ペインを全幅表示しつつ縦スクロールで全内容へ到達でき、`viewport_w >= 640.0 px` では既存の `ReflowMode::ThreePane` を維持する。

ウィンドウタイトル、AccessKit 連携、キーボードフォーカス制御、非被覆 `ToastBanner`、およびドラッグ操作の単一ポインタ代替（WCAG 2.2 SC 2.4.11 / 2.5.7）は [root ADR 0200](adr/0200-wcag-focus-accesskit-and-dragging-alternatives.md) および [root ADR 0201](adr/0201-ui-information-architecture-and-progressive-disclosure.md) の収容先マトリクスに従って実装する。
全 3 箇所のウィンドウ生成（通常起動と WASM は `"Voxid"`、`--catalog` は `"Voxid UI Catalog"`）および初回 `attach_window` でウィンドウタイトルを設定し、AccessKit ルートノード（`Role::Window`）と共通 UI 部品（`Button`、`Switch`、`Status`、`Dialog`、`AlertDialog`、`Menu`、`MenuItem`、`Splitter`、`Slider`、`TextInput`、`SearchInput`）へ非空のロール・ラベル・ID を配線する。
アイコン専用ボタン（`icon_button`、`small_icon_toggle`、`pill_icon_button`）は非空 `label` 引数を必須とし、DSP スライダー（`dsp-{key}-slider`）は `Increment` / `Decrement` の `on_a11y_action` に応答する。アイコン専用ボタンの高さは `small_toggle` と同じで、`icon_button` は文字サイズの倍率 1.0 で幅 `28.0 px`、高さ `32.0 px` になる（[root ADR 0235](adr/0235-unify-control-height-and-group-port-row.md)）。
フォーカスリング（`FOCUS_RING_COLOR = 0xffffff`、`FOCUS_RING_WIDTH_PX = 2.0`）は全背景色トークンに対してコントラスト比 `3.0:1` 以上を満たし、有効要素は `Tab` / `Shift+Tab` で巡回可能、無効要素は `.tab_stop(false)` でスキップする。
全モーダルは `ModalFocusHandles` と `step_modal_focus` によるフォーカストラップを備え、入れ子遷移（`Settings ↔ Consent` を含む）と閉鎖時のフォーカス復帰を `focus_restore_stack` と `is_rendered(window)` で管理する。
`VoxidApp` 内の `chain-toast` は `ToastPlacement::Inline` として `ThreePane` では 3 ペインワークスペースと `deck-height-divider` の間、`SinglePane` では `narrow-pane-tabs` 直下の非オーバーレイ行へ配置し、オーバーレイ型 `ToastBanner` は `resolve_toast_placement` でフォーカス中要素と非交差の角へ退避する。
ドラッグ代替操作（`2.5.7`）は常時表示ヘッダの要素数を増やさずに収容し、Foley 範囲選択の数値入力・`±100 ms` ステップ・`Set Start`/`Set End`/`Select All`/`Clear`（`foley-selection-bar`）は `FoleyEditor` モーダル内、4 箇所のペイン分割ステップ・リセット（`{deck-height,split-ratio,eq-height,inspector-height}-{down,up,reset}`）は `View ▾` メニューとフォーカス時スプリッタの矢印キー / `Home`、チャンネル並び替えとグループ移動（`ctx-ch-move-{up,down}`、`ctx-ch-group-*`、`ctx-ch-ungroup`、`insp-ch-*`）は右クリックメニューと選択時インスペクタ、ノードエディタのキャンバス手動パン（`ne-pan-{left,up,down,right,reset}`）は `View ▾` メニューとフォーカス時 `node-editor-canvas` の矢印キー / `Home`、ノードとグループの座標ステップ（±`20.0` ワールド px、1 回 Undo）および原子的なグループ編入・他グループ移動は右クリックメニューと単一インスペクタ `inline-graph-param-panel` へ配置する。
すべてのコンテキストメニューは `ContextMenuFrame` で描画する。
`Escape` キーは `handle_escape_key` において、高優先度確認モーダル（`QuitConfirmation`、`RestartConfirmation`、`GuiRestartConfirmation`）、コンテキストメニューおよびピッカー、インラインテキスト編集、一般モーダルオーバーレイの優先順で処理する。
確認モーダルが既存オーバーレイを上書きした後の `Escape` は `OverlayState::None` へ戻る。
ただし、`Settings` 表示中に開いた `ConsentAction::UninstallDriver` および `ConsentAction::UninstallApplication` 同意モーダル（[ADR 0189](adr/0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)、[ADR 0191](adr/0191-windows-virtual-audio-driver-and-terminal-free-installer.md)、[root ADR 0202](adr/0202-cross-platform-installer-and-uninstaller.md)）は例外とし、`OverlayState::Consent` の `return_to_settings` を `true` にして `Settings` を背面に描画したまま、確定時とキャンセル時の双方で `OverlayState::Settings`（`active_settings_tab`）へ戻る。

あわせて、`ui/catalog.rs` は `Tokens`、`Primitives`、`Controls`、`Overlays`、および `Domain Parts` の 5 層を登録する `UiCatalog` と、実 GPUI 上で各状態（`Default`、`Active`、`Disabled`、`Danger`、`Warning`、`LongText`、`Narrow`）に加えて `100%` / `200%` テキスト倍率、`1.4.12 Spacing`、および `320x640` 狭幅リフロー切替を一覧表示する `UiCatalogView` を提供する（[root ADR 0199](adr/0199-wcag-target-size-text-scaling-spacing-and-reflow.md)）。
`voxid-gui` は CLI オプションとして `--catalog` と `--help`（短縮形 `-h`）を備える。
`--help` と `-h` は全フラグの構文と排他規則を標準出力へ表示して終了コード 0 で返す。
`--catalog` は `1360x860` の単独ウィンドウで `UiCatalogView` を起動し、`--features native-window` ビルド時のみ利用できる。
`--catalog` は `--config`（`-c`）および `--render-tray-preview` と排他であり、これらと同時に指定された場合や `native-window` が無効なビルドで指定された場合は標準エラー出力へメッセージを出して終了コード 1 で終了する。

操作できるコントロール（ボタン、トグル、メニューの項目と見出し、入力欄、押せる状態表示）の高さは、一つの値から決める（[root ADR 0235](adr/0235-unify-control-height-and-group-port-row.md)）。
高さは文字サイズの倍率 1.0 で `32.0 px`（`ui/tokens.rs` の `CONTROL_HEIGHT_BASE_PX`）で、倍率に比例する。
高さと上下の余白は、`ui/controls.rs` の `apply_control_height` だけが付ける。
高さは下限なので、文字が 2 行になったコントロールは縦に伸びる。
ノードエディタのカードとグループのヘッダーのボタンは、`zoom` が 1.0 より小さいときに `zoom` にも比例して縮み、`24.0 px` より低くならない。
画面での高さの計算には `control_height_px(zoom, text_scale)` を使う。

次の要素は、わざと違う高さにする。
一覧は `ui/controls.rs` の `CONTROL_HEIGHT_EXCEPTIONS` に置き、足すときは ADR を要する。

| 例外 | 高さ |
| --- | --- |
| ノードとグループのポートのチップ | `24.0 px` 以上 |
| 選択パネルの検索欄の中の `×`（`picker-search-clear`） | `24.0 px` |
| スライダー、フェーダー、つまみ、ペインの仕切り | `24.0 px` |
| 2 行の SE パッド、説明の文が付くチェック欄、一覧の行、2 回押すと変えられる名前、キーの入力を受けるパネルの枠 | 中身の高さ |
| 波形、EQ の曲線、方位のパッド、ノードエディタのキャンバス、カードと枠 | 中身の高さ |

`app/` と `features/` のソースを走査するテスト（`crates/voxid-gui/tests/adr0235_control_height.rs`）が、`apply_control_height` を通らず、例外の一覧にも無いコントロールと、部品の高さを上書きする呼び出しを見つけると失敗する。

## クロスプラットフォーム統合インストーラー・アンインストーラー

[root ADR 0202](adr/0202-cross-platform-installer-and-uninstaller.md)（`accepted-pending`、証明書署名・公証および 3 OS 実機検証 `A6` 待ち）に基づき、設定ファイル解決、導入自己診断、ステージング置換と `.previous` ロールバック、初回導入ウィザード、およびデータ保持ポリシー付き統合アンインストールを提供する。

既定設定ファイルパスは `voxid::fs::resolve_default_config_path`（および純粋関数 `resolve_default_config_path_for`）により、CLI `--config`、環境変数 `VOXID_CONFIG`、既存の `./config.toml`（開発互換）、OS 標準ユーザー設定ディレクトリ（macOS: `~/Library/Application Support/voxid/config.toml`、Linux: `$XDG_CONFIG_HOME/voxid/config.toml` または `~/.config/voxid/config.toml`、Windows: `%APPDATA%\voxid\config.toml`）の順で解決する。いずれの OS インストーラおよび起動経路も `config.toml` を自動作成せず、macOS `LaunchAgent` は `KeepAlive.PathState` 単一キー（`RunAtLoad` および `SuccessfulExit` なし）、Linux `systemd --user` ユニットは `ConditionPathExists=<config_path>` により不在時の無限クラッシュループを防止する（[root ADR 0218](adr/0218-bootstrap-default-config-on-clean-install.md)）。

CLI は読み取り専用の自己診断コマンド `voxid install verify [--format <text|json>]` と、統合アンインストールコマンド `voxid uninstall [--dry-run] [--yes] [--remove-user-data] [--stop-recording] [--verify-only]` を備える。
統合アンインストールは既定で `remove_user_data = false` として Voxid 専用設定ディレクトリを保持し、`remove_user_data = true` の場合もユーザーの `Downloads` フォルダおよび専用設定ディレクトリ外のカスタム録音出力先は `protected_paths` として自動削除しない。
残骸検査（`ResidualCheckReport`）は macOS の `/Library/Preferences/Audio/Data/voxid-shm-v1` および Linux の `/usr/lib/systemd/user/voxid-engine.service` を含む既定削除対象の不在を確認する。

GUI では `Settings -> Advanced`（`SettingsTab::Advanced`）の単一箇所のみに `"Uninstall Voxid..."`（`settings-app-uninstall-btn`）を配置し、メイン画面への常時表示要素追加は行わない（[root ADR 0201](adr/0201-ui-information-architecture-and-progressive-disclosure.md)）。
確認モーダル（`ConsentAction::UninstallApplication { remove_user_data }`）は `ConfirmDialogFrame::checkbox` で既定 OFF の同意チェックボックス（`consent-remove-user-data-checkbox`）を表示し、端末操作や `sudo` を案内しない。
初回導入ウィザード（`OnboardingWizard`、`OverlayKind::OnboardingWizard`）は仮想 I/O 未準備かつ `<base_dir(config_path)>/onboarding-state.toml` 未記録のときのみ起動し、準備済みまたは完了・スキップ後はスキップする。
Windows の `SettingsTab::Driver` によるドライバ単体削除（`ElevationAction::Uninstall`）は `msiexec /i "<path>" REMOVE=DriverFeature /passive /norestart` を生成し、製品全体削除（`ElevationAction::UninstallProduct`、`/x`）と分離する（[ADR 0191](adr/0191-windows-virtual-audio-driver-and-terminal-free-installer.md) の該当箇所を置換）。

パッケージングスクリプトとして、macOS の `scripts/macos/build-macos-pkg.sh`（製品 ID `com.github.tett23.voxid.pkg`、コンポーネント ID `com.github.tett23.voxid.pkg.{app,driver,daemon}`、`postinstall` は `stat -f %Su /dev/console` 使用、ドライバーの `postinstall` は `--force` を付けずに `voxid driver install` を呼ぶので、同じドライバーの更新では `coreaudiod` を再起動しない（[root ADR 0248](adr/0248-skip-reinstalling-identical-hal-driver.md)）、`--compression legacy` とコンポーネント再パックによる AppleDouble（`._*`）完全除外、`odc` および `Bom` 所有者の `0/0` 正規化、署名済み `uninstall-voxid.sh` の保持、ならびに最終 `.pkg` の `Voxid.icns` 含有と `._*` 0 件の自己検証、[ADR 0217](adr/0217-macos-installer-appledouble-exclusion-and-diskutil-dmg.md)）、`scripts/macos/build-macos-dmg.sh`（`COPYFILE_DISABLE=1` と `._*` 除去、`diskutil image create from` 優先移行および旧 macOS 向け `hdiutil create` フォールバック、[ADR 0217](adr/0217-macos-installer-appledouble-exclusion-and-diskutil-dmg.md)）、`scripts/macos/uninstall-voxid.sh`（`pkgutil --pkgs='^com\.github\.tett23\.voxid\.'` 反復）、Linux の `scripts/linux/build-deb.sh`（`Depends: libc6, libpipewire-0.3-0`、`Recommends: pipewire, wireplumber, pipewire-pulse`）、`build-rpm.sh`、`build-tarball.sh`、および Windows の `packaging/windows/VoxidSetup.wxs`、`scripts/windows/build-msi.ps1` を提供する。

## バージョニングとリリースの付け方

`voxid` の版番号はセマンティックバージョニング（`vMAJOR.MINOR.PATCH`）に従う。
正式版 `v1.0.0` へ向けたプレリリースは `v1.0.0-rc.N` の形式（`N` は 1 から始まる連番）で発行する。

リリースタグは `v*` 形式で作成する。
`v*` タグのプッシュを契機に `.github/workflows/release-and-nightly.yml` が実行され、各ターゲットのリリースビルド、テスト、およびプレビュー生成を行う。
次に出す版と各版の実装予定は [docs/roadmap.md](roadmap.md) で管理する。

`Voxid.driver` の版は、本体の版と別に `crates/voxid-hal-driver/Cargo.toml` の `version` で管理し、ドライバーの振る舞いを変えたときに上げる（[root ADR 0248](adr/0248-skip-reinstalling-identical-hal-driver.md)）。
`crates/voxid-hal-driver/build.rs` は、ビルドした場所とシンボル名のハッシュをドライバーに残さないために、install name を `@rpath/Voxid` に固定し、ローカルシンボルを除いてリンクする。
`release-and-nightly.yml` の macOS の `build` は、`otool -D` と `nm` でこの二つを確かめる。
`voxid-shm` の版は `0.1.0` に固定し、リリースでは上げない。`voxid-shm` の変更でドライバーの振る舞いが変わったときは、ドライバーの版を上げる（[root ADR 0249](adr/0249-split-shared-memory-crate-from-core.md)）。

アドホック署名のドライバーのバイト列は、次のどれかが変わったときに限って変わりうる（[root ADR 0249](adr/0249-split-shared-memory-crate-from-core.md) `I3`）。

- `voxid-hal-driver` と `voxid-shm` のソース
- `scripts/macos/build-driver-bundle.sh`
- `libc` の版と feature
- ツールチェーンとプロファイル

リポジトリの置き場所、`--target` の有無、`--workspace` でビルドしたか、本体の版、および `voxid` クレートのコードは、バイト列に影響しない。
この性質を保つために、`voxid-hal-driver` は `voxid` に依存せず、`voxid-shm` だけに依存する。
バイト列が変わったドライバーは、`voxid driver install` が違うドライバーとして置き換える。

## 技術前提

実装言語には Rust（edition 2024）を用いる。
GUI フレームワークには GPUI を用いる予定である。
音声処理はステレオ（OBS などの配信ソフトウェアとの接続を想定した 48 kHz）を前提とする。
OBS Studio や他の配信・収録アプリケーションと同時稼働することを前提とし、リアルタイム音声処理・GUI ともに CPU やメモリなどのリソース消費を最小限に抑え、配信を妨げない設計とする。そのためメータリングは整定済み無音ブロックの高速パスと二重リングバッファによる True Peak 演算を用い、GUI は条件付き再描画（30 fps 上限）と波形キャンバスの GPU `quad` 描画を用いる（[ADR 0033](adr/0033-gui-conditional-redraw-and-30fps-throttle.md)、[ADR 0034](adr/0034-metering-silence-skip-and-waveform-quad-rendering.md)）。
3 ペイン表示（`ReflowMode::ThreePane`）では、左ペイン、Node Editor、右ペイン、下部デッキ、波形トラックのスクロール領域を、`VoxidApp` を観測する子 `Entity`（`AppRegion`）として `Entity::cached` で埋め込む。33 ms の `tick_ui_outcome()` は結果を `UiTickOutcome { app_dirty, waveform_dirty }` に分け、`apply_tick_outcome` は波形だけの更新では `WaveformTracks` の領域だけを `notify` し、ほかの 4 領域は前のフレームの描画を再利用する（ルートの `VoxidApp::render` とトップバー、ツールバーは毎フレーム作り直す。1 ペイン表示と領域の作成前はルートを `notify` する）。波形の領域を `notify` する頻度は、設定画面の `Appearance` タブの `Waveform refresh rate`（`30 fps`、`15 fps`、`10 fps`）で選び、`[ui_layout].waveform_refresh_rate` に保存する。`WaveformFrameGate` が 1、2、3 ティックに 1 回へ間引き、33 ms のタイマー、IPC のポーリング、波形の履歴への蓄積は毎ティック続ける（[root ADR 0222](adr/0222-isolate-waveform-redraw-and-adjustable-refresh-rate.md)）。
また GUI 描画経路（`VoxidApp::render` 配下）では、`AttachedClient` モードの同期 IPC ブロックを避けるため SE キュー状態（`render_se_queues_card`・`render_channel_row`・`render_inspector`）を `cached_se_queue_statuses` から読み取り、起動時・SE 操作および構成変更直後に即時更新したうえで `tick_ui` から `SE_QUEUE_POLL_INTERVAL_MS`（`250 ms`）周期で差分がある場合のみ再描画を要求する（公開メソッド `se_queue_statuses` と `se_deck_empty_state` は引き続き最新値を返す）。
さらに `render_center_pane` は `CenterPaneMode::is_waveform_visible()` が偽のときに波形トラックおよび波形ツールバーの構築を、`render_sidebar` は `SidebarTab::Assets` 表示時にチャンネル行セクションの構築をそれぞれ省略する。
描画ホットパスでは、`EqPanelState` と `WaveformEditorSession` がそれぞれ独立した `EqCurveCache` を保持して EQ 周波数応答の再計算を抑え、Node Editor は `NodeEditorState` が持つ `GraphRenderCache`（改訂番号、`zoom`、表示位置、文字サイズの倍率を持つ `NodeGraphCacheKey` による無効化と `Rc` 共有）および各軸 `CANVAS_GRID_MAX_LINES_PER_AXIS`（`40` 本）上限のグリッド間隔計算 `compute_canvas_grid_step` を用い、波形描画は `TrackWaveformHistory::buckets` 全体のクローンを廃止して `as_slices()` 経由の再利用スクラッチバッファと `decimate_waveform_buckets_into` を使い、`tick_ui` の CPU 差分判定は `cpu_pct_tenths`（`Option<u32>` 比較）でヒープ割り当てを排除する（[ADR 0181](adr/0181-gui-view-switch-cpu-optimization.md)、[root ADR 0235](adr/0235-unify-control-height-and-group-port-row.md)、実機 CPU 計測 `A6` 待ち）。`GraphRenderCache` を作るときも、描画とポインタの操作でも、保存した位置の座標とキャンバスの座標の変換は `features/node_editor/geometry.rs` の `GraphView` だけが行う（[root ADR 0239](adr/0239-scale-node-positions-with-text-size.md)）。
利用者がブラウザ上で動作を試して利用可否を判断できるよう、コア機能と GUI は Wasm（ブラウザ向け）および WASI ターゲットへの対応を前提とする。
