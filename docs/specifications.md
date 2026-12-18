# voxid 仕様書

この文書は、`voxid` の現在の振る舞いとリポジトリ構成を定義する。
未実装の機能は [docs/roadmap.md](roadmap.md) に記載し、ここには書かない。

## リポジトリ構成

リポジトリは、5 つのクレートを持つ Cargo ワークスペースとして構成している（[ADR 0001](adr/0001-crate-layout-cli-and-plaintext-config.md)、[ADR 0002](adr/0002-virtual-audio-device-backend.md)）。
コアライブラリ `voxid` は設定モデル、設定の検証、ステレオミキサー、レベルおよびラウドネスメーター、UI 状態モデル、および仮想音声デバイスバックエンド抽象化を提供し、CLI バイナリ `voxid` と GUI バイナリ `voxid-gui` はこのライブラリに依存する。
`voxid-hal-driver` と `voxid-pipewire` はそれぞれ macOS と Linux 向けのプラットフォームバックエンドクレートである。

| パス | 役割 |
| --- | --- |
| `Cargo.toml` | ワークスペース定義（Rust edition 2024、ライセンス MIT、共通の依存クレートの版） |
| `crates/voxid/` | コアライブラリ `voxid`（設定モデル、TOML の読み書き、検証、設定の編集操作、ステレオミキサー、レベルおよびラウドネスメーター、仮想音声デバイスバックエンド） |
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
| `.github/workflows/ci.yml` | 文書変更判定、ADR 検査、Rust の整形検査、lint、テスト、Wasm ビルド、および WASI テストを実行する CI ワークフロー |
| `scripts/ci-docs-only.sh` | 文書のみの変更を判定するスクリプト |
| `scripts/macos/build-driver-bundle.sh` | macOS 用の `Voxid.driver` バンドルを組み立てるスクリプト |
| `scripts/serve-web-demo.sh` | ブラウザ試用版を `trunk serve` でローカル配信するスクリプト |

## コアライブラリ

コアライブラリ `voxid` は、OS 固有のファイルシステム API と音声 API に依存しない。
そのため、`wasm32-unknown-unknown` と `wasm32-wasip2` のターゲットでビルドできる。
CI は、この 2 つのターゲットで `voxid` をビルドする。

ファイルの読み書きは、`fs` フィーチャーで有効になる `voxid::fs` モジュールに分けている。
`fs` フィーチャーは既定では無効であり、CLI クレートだけが有効にする。
`voxid` の依存グラフには GPUI と `clap` が含まれない。

`voxid::config` モジュールは、設定ファイルの型とその検証を提供する。
`voxid::edit` モジュールは、デバイスの追加、削除、有効化、無効化、ゲインの変更、およびスナップショットの適用を、新しい設定を返す純粋な関数として提供する。
各関数は結果の設定を検証し、検証に失敗したときはエラーを返す。
`voxid::mixer` モジュールは、ステレオミキサー、ルーティングエンジン、およびミキサースナップショットの TOML 変換を提供する（[ADR 0003](adr/0003-stereo-mixer-routing-and-snapshots.md)）。
`voxid::backend` モジュールは、仮想音声デバイスバックエンドの `AudioBackend` トレイト、固定容量スロット管理、ロックフリーリングバッファ `SharedRing`、`MemoryAudioBackend`、および macOS 共有メモリバックエンド `MacOsShmAudioBackend` を提供する。
`voxid::ui_state` モジュールは、プラットフォーム非依存の GUI 状態モデル `VoxidShellState`、SPSC ロックフリーリングバッファ `WaveformRing`、チャンネルごとの 2D 波形履歴 `TrackWaveformHistory`、500 ms しきい値付き非ブロッキングローディング追跡器 `LoadingTracker`、およびユーザー同意確認専用モーダル状態 `ConsentPromptState` を提供する（[ADR 0004](adr/0004-gpui-shell-and-2d-waveform-view.md)、[ADR 0018](adr/0018-non-blocking-ui-and-loading-threshold.md)）。
`voxid::metering` モジュールは、48 kHz ステレオ音声の Peak、RMS、True Peak、Momentary ラウドネス、および Short-term ラウドネスを計算する `LevelMeter` を提供する（[ADR 0006](adr/0006-level-and-loudness-metering.md)）。
`voxid::engine` モジュールは、`AudioEngineRuntime`、6 段階のリアルタイム音声グラフ `AudioGraph`、SPSC 指令キュー `EngineCommandQueue`、サンプル単位平滑化 `SmoothedParam`、およびネイティブ向け単一インスタンスロックとローカル IPC を提供する（[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md)）。
`voxid::driver` モジュールは、ネイティブ仮想音声ドライバの導入計画と削除計画、共有メモリプロトコルの互換性判定、およびマイクとシステム音声の権限状態に応じた入力ライフサイクル評価を提供する（[ADR 0008](adr/0008-native-driver-install-and-permissions.md)、[ADR 0014](adr/0014-gui-driver-install-and-permission-actions.md)）。
`resolve_driver_bundle_path` は環境変数 `VOXID_DRIVER_BUNDLE`、実行ファイル同階層、`.app/Contents/Resources`、および開発ビルド出力先（`target/driver-bundle`、`target/release`、`target/debug`）の順に有効な `Voxid.driver` を探索し、macOS では `SystemMicrophonePermissionProvider`（`AVCaptureDevice` FFI）と `SystemAudioPermissionDetector`（`CGPreflightScreenCaptureAccess`）で実 TCC 状態を読み取る。
`voxid::web_trial` モジュールは、実行環境ごとの機能可否 `FeatureAvailability`、48 kHz かつ 128 フレーム専用の `WebAudioBridgeConfig`、ブラウザ試用バナー状態 `BrowserTrialBannerState`、およびゼロアロケーションで 128 フレームを処理する `WorkletMixerProcessor` を提供する（[ADR 0007](adr/0007-wasm-browser-trial-and-wasi-build.md)）。
`voxid::profiler` モジュールは、`profiling` フィーチャー（既定無効）とランタイム有効化フラグの二段階制御による軽量スパン計測（固定長テーブル 256 件、スレッドローカルコールスタック深さ 32 段、事前確保済み SPSC サンプルリング容量 4,096 件）、`CountingAllocator` によるライブメモリ・ピーク・スレッド別確保量およびプロセス RSS の採取、32 バケット対数ブロック時間ヒストグラム（`BlockTimeHistogram` およびヒープ確保なしで 99 パーセンタイル上限を算出する `p99_upper_ns`）、ならびにテキスト表・構造化 JSON・Chrome Trace（`ph: "X"`）出力を提供する（[ADR 0017](adr/0017-embedded-profiler-and-telemetry.md)、[ADR 0024](adr/0024-audio-workgroup-and-rt-scheduling.md)）。
`voxid::rt_workgroup` モジュールは、macOS の `AudioWorkgroup`（`kAudioDevicePropertyIOThreadOSWorkgroup` / `os_workgroup_join`）および `THREAD_TIME_CONSTRAINT_POLICY` フォールバック、Linux の `SCHED_FIFO` 試行、ならびに WASM 向け `NoopAudioWorkgroup` を `AudioWorkgroup` トレイトと RAII ガード `RtWorkgroupGuard` として抽象化し、権限不足やデバイス未取得時はパニックせず `RtScheduleMode::Standard` へフォールバックした結果を `ProfilerReport::rt_schedule` に記録する（[ADR 0024](adr/0024-audio-workgroup-and-rt-scheduling.md)）。
`AudioGraph`、`CompiledAudioGraph`、および `AudioEngineRuntime` はオーディオスレッド上のヒープ確保・解放およびロックを行わずにスパン計測を実行し、ネイティブのローカル IPC は `IpcRequest`（`ProfilerStatus`、`ProfilerControl`、`ProfilerReport`、`ProfilerTrace`）経由で計測制御とレポート取得を受け付ける。

## オーディオエンジンランタイムと制御プレーン

ネイティブ環境では、1 人のユーザーにつき同時に稼働できる `AudioEngineRuntime` を 1 つに制限する（[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md)）。
排他制御にはユーザー単位のランタイムディレクトリ（Linux は `$XDG_RUNTIME_DIR/voxid/`、macOS は `$TMPDIR/voxid-<uid>/`、`VOXID_RUNTIME_DIR` で上書き可能）の `engine.lock` を用い、重複起動時は `EngineError::AlreadyRunning` を返す。
稼働中のエンジンは同じディレクトリに Unix ドメインソケット `engine.sock` を開き、改行区切り JSON（NDJSON）で制御要求を受け付ける。
ローカル IPC とファイル監視は `ipc` および `fs` フィーチャーに分離しており、`wasm32-unknown-unknown` と `wasm32-wasip2` では `RuntimeMode::WasmInProcess` としてインプロセスで動作する。

オーディオスレッドの `AudioGraph::process_block` は、動的メモリ確保とブロッキングロックを行わずに 6 段階の固定順序で処理する。
第 1 段階で SPSC キュー `EngineCommandQueue`（既定容量 1024 件、満杯時は `EngineError::CommandQueueFull`）をドレインし、第 2 段階で入力バッファを取得する。
第 3 段階で非有限値のサニタイズ、有効化、位相反転、ディレイ補正、および変換バイパスフックを適用し、第 4 段階で `SmoothedParam`（時定数 10 ms、48 kHz で 480 サンプル）を用いたミキサー処理を行う。
第 5 段階で出力バスとモニターミックスを書き出し、第 6 段階で `Bs1770MeteringTap` へブロックを供給して 480 フレームごとに `WaveformBucket` を `WaveformRing` へ送る（[ADR 0009](adr/0009-gui-engine-and-metering-integration.md)）。
`EngineCommand` はゲインやミュートに加えて、入力のディレイ補正（`SetInputDelayMs`）、位相反転（`SetInputPhaseInvert`）、モノラル入力チャンネルの L/R ステレオルーティング（`SetInputChannelMode`、[ADR 0077](adr/0077-input-mono-channel-routing-to-stereo.md)）、ソロモード（`SetInputSolo`）、グループの有効化（`SetGroupEnabled`）、グループソロ（`SetGroupSolo`）、ダッキングルールのライブ有効化切替（`SetDuckingRuleEnabled`、[ADR 0080](adr/0080-glitch-free-ducking-toggle.md)）、およびハウリング保護制御（`SetHowlingProtectionMode`、`ResetHowlingGuard`）を受け付ける。
ローカル IPC の `IpcRequest` は設定取得の `GetConfig` と指令転送の `SendCommand` に加え、`SetHowlingProtectionMode` と `ResetHowlingGuard` を備え、外部クライアントからの状態取得とリアルタイム指令を受け付ける。
6 段階ミキサー経路と `CompiledAudioGraph` 経路双方の最終出力段およびモニター段にはゼロアロケーションの `HowlingGuard` を配置し、持続的な狭帯域発振または高エネルギー信号を検出すると `HowlingProtectionMode`（`AutoAttenuate`、`AutoDisable`、`Off`）に従って減衰＋天井クランプまたは `SmoothedParam` ランプによる無音化を行い、`ResetHowlingGuard` または `set_mode` による解除時も `SmoothedParam` を介して滑らかにゲインを復帰させるとともに、`Arc<HowlingGuardTelemetry>` 経由で `AudioEngineStatus` へ状態を通知する（[ADR 0021](adr/0021-howling-detection-and-auto-protection.md)、[ADR 0133](adr/0133-click-free-dsp-node-enable-and-bypass-crossfade.md)）。
また、コンパイル済みグラフ上の DSP ノード（`VoiceConversion`、`VoiceProfile`、`BinauralPanner`、`GainPan`、`Delay`、`Equalizer`、`Compressor`、`Limiter`、`NoiseGate`、`NoiseSuppressor`）および `CompiledDuckingRule` の有効・無効・バイパス切替は、共通の `SmoothedParam` と `crossfade_wet_dry` による 10 ms（48 kHz で 480 サンプル）ランプで遷移し、フェードアウト整定後に内部リングバッファとフィルタ状態をゼロクリアする（[ADR 0133](adr/0133-click-free-dsp-node-enable-and-bypass-crossfade.md)）。
さらに、起動時・停止時・グラフ差し替え時・グループ遷移時・キャプチャプライミング時のポップおよびクリックノイズを防ぐため、`DirectCallbackProcessor` と `CaptureProducer` は起動時に `SmoothedParam` で 20 ms（48 kHz で 960 サンプル）のフェードインを行い（`AudioGraph` 単体の 1 ブロック決定論的処理は初期減衰なしで維持）、`CompiledStep::Group`（`CompiledNodeGroup`）はメンバーおよびグループのバイパス（`!group.enabled || group.bypass` での入力素通りを含む、[ADR 0104](adr/0104-node-group-off-bypasses-remove-byp-button.md)）遷移を `SmoothedParam` でクロスフェードする。`VoiceConversionProcessor` は `bypass: true -> false` または `enabled: false -> true` 時に `fft_size` サンプルのウォームアップ充填後にランプを開始し、STFT 合成出力へソフトクリップのピークガードを適用する。また、`switch_snapshot` の同一スナップショット no-op、グラフまたはダッキングのみの変更時のストリーム維持 `SwapCompiledGraph`（10 ms フェード付き）、ドライバ `stop()` 前の 10 ms フェードアウト、ならびに `CaptureBridgePool`（`asrc.enabled == true` の実機 ASRC スロット限定）と `MacOsOutputStream` の 512 フレームバースト対応ウォーターマークとプライミング待機後の 10 ms フェードインを実施する（[ADR 0134](adr/0134-startup-master-and-bus-fade-in-ramp.md)、[ADR 0140](adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)）。

ネイティブの制御スレッドは `config.toml` と適用中スナップショットの更新を 50 ms のデバウンスで監視し、検証に成功した場合のみ設定をホットリロードする。
構文エラーや未定義の参照を含む不正な設定が検出された場合は、エラーを報告して直前の有効なエンジン状態を維持する。

## ミキサーとルーティング

`MixerEngine` は、任意の数の入力チャンネルと出力バスを同時に処理するステレオ前提のミキサーである（10 以上の入力および出力を推奨最小数 `MIN_MIXER_CHANNELS` として定める）。
起動時に `EngineSettings` で指定したサンプルレート（既定値 48,000 Hz）、最大ディレイ時間（既定値 500.0 ms）、および最大ブロックフレーム数（既定値 1024）に基づき、必要なバッファを事前確保する。
`MixerEngine::prepare` でスナップショットの検証とバッファ確保を済ませてから `MixerEngine::install` または `MixerEngine::apply_snapshot` で状態を置き換えるため、`MixerEngine::process` は動的メモリ確保とロックを行わずに動作する。

各入力チャンネルは、有効化（`enabled`）とミュート（`muted`）、モノラル/ステレオ入力チャンネルルーティング（`channel_mode`：`Stereo`、`MonoL`、`MonoR`、`MonoSum`、[ADR 0077](adr/0077-input-mono-channel-routing-to-stereo.md)）、位相反転（`phase_invert`）、ディレイ補正（`delay_ms`）、変換ステージ（`ConversionStage`、`conversion_bypass` で素通し可能）、ゲイン（`gain_db`）、等電力ステレオ定位（`pan`）、およびソロモニター（`SoloMode::Off`、`Pfl`、`Afl`）を持つ。
等電力ステレオ定位は `pan` を `[-100.0, 100.0]` にクランプして角度へ変換し、左ゲインの二乗と右ゲインの二乗の和を 1.0 に保つ。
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

## 仮想音声デバイスバックエンド

仮想音声デバイスバックエンドは、プラットフォーム差異を制御プレーンとリアルタイムデータプレーンに分離して抽象化する（[ADR 0002](adr/0002-virtual-audio-device-backend.md)）。
すべての仮想デバイスはサンプリングレート 48,000 Hz、チャンネル数 2（ステレオ）、サンプル型 `f32` の固定フォーマットのみを受け入れ、それ以外のフォーマット指定は `UnsupportedFormat` エラーで拒否する。

デバイス登録は事前確保された固定容量スロットで管理し、既定の上限は入力 32 個、出力 32 個である。
同一の `DeviceId` の重複追加は `DuplicateDeviceId` を返し、容量上限の超過は `CapacityExceeded` を返す。
無効化されたデバイスは登録一覧に `Disabled` として残り、リアルタイム処理では出力バッファへ無音（`0.0_f32`）を書き込む。
削除されたデバイスは一覧から除かれ、占有していたスロットは後続の追加で再利用できる。

リアルタイムオーディオコールバックでは、ヒープメモリの確保、解放、およびブロッキングロックの取得を行わない。
`SharedRing` は `SharedRingHeader` と `AtomicU32` サンプル配列を用いたロックフリーの単一生産者単一消費者リングバッファであり、容量超過およびデータ不足時は `xrun_count` を増やして安全に処理する。
対向プロセスまたは対向側の停止時は `peer_alive` が偽となり、状態が `Faulted` へ遷移して無音を出力する。

| 実装 | 対象 | 現在の状況 |
| --- | --- | --- |
| `voxid::backend::MemoryAudioBackend` | テストおよび WASI | 実装済みであり、単体テストで不変条件とゼロアロケーションを検証している |
| `voxid::backend::web_audio::WebAudioBackend` | ブラウザ（`wasm32` かつ `web-audio` フィーチャー） | コンパイル可能だが、実ブラウザでの動作は未確認である |
| `voxid-hal-driver` | macOS（`AudioServerPlugIn` の `cdylib`） | `coreaudiod` サンドボックス対応ファイルバックド共有メモリ（`/Library/Preferences/Audio/Data/voxid-shm-v1`、`umask(0)` ガード付き `0o666` 作成と `SHM_HEADER_FLAG_WORLD_RW` 未設定ファイルの `unlink` 再作成）および POSIX `shm_open`（`umask(0)` ガード付き `0o666` 作成・`SHM_HEADER_FLAG_WORLD_RW` 未設定セグメントの `shm_unlink` 再作成 + `fstat` 済みサイズ確認付き `ftruncate`）と `mmap` による `/voxid-shm-v1`（`SHM_PROTOCOL_VERSION = 3`）への自動接続・再接続・`peer_alive == false` 時の失効デバイス除去、`MacOsShmAudioBackend` 経由での `GuiEngineBridge::new` / `voxid run` 同期、`io.rs` における `ShmSlotRegion` 経由の仮想入出力 PCM 接続、`AudioObjectID` 空間分離（プラグイン `1`、入力デバイス `100..=131` / ストリーム `200..=231`、出力デバイス `1000..=1031` / ストリーム `1100..=1131`）、`voxid_hal_plugin_factory` の `CFUUIDRef` ABI（`CFUUIDGetUUIDBytes`）適合・COM UUID 照合・`pid_t` 引数型・40 バイト `AudioServerPlugInHostInterface` C ABI、`kAudioObjectPropertyElementWildcard`・CoreAudio プロパティ応答（Plugin `lmak` / `DRIVER_BUNDLE_ID` 統一 `piid`、Device `hidn` / `ctrl` / クラス限定子対応 `ownd` / 空スコープ `slay` / スコープ統一判定・`saft`・`ltnc` / 可変 `fsiz` (`64..=4096`) / `nsrt`・`sfmt`・`pft ` の `SetPropertyData` / `start_io`・`stop_io` 連動 `goin`、方向別 `will_do_io_operation`、`initialize` 内の同期通知を抑止した初回同期、`HAL_ZERO_TIME_STAMP_PERIOD = 16384` の `mach_absolute_time` ベース `get_zero_time_stamp`）と `PropertiesChanged` 通知、および `scripts/macos/build-driver-bundle.sh` でのアドホックバンドル署名（`codesign --force --deep --sign -` + `--verify --deep --strict`）を実装済みである（[ADR 0009](adr/0009-gui-engine-and-metering-integration.md)、[ADR 0106](adr/0106-sync-virtual-devices-to-macos-hal-driver.md)、[ADR 0113](adr/0113-fix-hal-driver-update-reload-and-coreaudio-properties.md)、[ADR 0115](adr/0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md)、[ADR 0117](adr/0117-macos-shm-umask-permissions-and-recreate.md)、[ADR 0118](adr/0118-fix-hal-plugin-factory-cfuuidref-abi.md)、[ADR 0125](adr/0125-fix-hal-driver-properties-and-virtual-audio-io.md)、[ADR 0131](adr/0131-fix-hal-driver-ishidden-and-coreaudio-abi.md)） |
| `voxid-pipewire` | Linux（`target_os = "linux"`） | `PipeWireBackend::open_default()` によるデーモン接続確認と未起動時のインメモリ縮退動作、GUI（`GuiEngineBridge::startup`）および CLI（`voxid run`）への接続、`NativeAudioSourceCatalog` による `pw-dump` / `pactl` デバイス列挙、ならびに `ubuntu-latest` CI でのヘッドレス PulseAudio 仮想シンク/ソース（`module-null-sink` / `module-virtual-source`）検証を実装済みである（[ADR 0107](adr/0107-sync-virtual-devices-linux-and-windows-ci.md)、[ADR 0121](adr/0121-ci-verify-windows-linux-audio-devices.md)） |
| `voxid::backend::WindowsVirtualAudioBackend` | Windows（`target_os = "windows"`） | Win32 名前付き共有メモリ（`CreateFileMappingW` / `MapViewOfFile` による `Local\voxid-shm-v1`）への 32 入力 / 32 出力スロット同期、ドライバ未導入時のインメモリ縮退動作、GUI / CLI への接続、WASAPI（`IMMDeviceEnumerator`）による物理入出力列挙、および `windows-latest` CI（`windows-test`）での自動検査を実装済みである（[ADR 0107](adr/0107-sync-virtual-devices-linux-and-windows-ci.md)、[ADR 0121](adr/0121-ci-verify-windows-linux-audio-devices.md)）。WDK カーネルドライバ本体は未実装である |

`AudioEngineRuntime::sync_virtual_device_names_to_backend` は、`attach_virtual_backend` で接続されたバックエンドに対して仮想入出力の追加、削除、名前変更（[ADR 0050](adr/0050-sync-virtual-device-name-to-os.md)）に加え、`set_device_enabled` による有効状態の同期を実行し、失敗時は `backend_warnings` に警告を記録してエンジン動作を継続する（[ADR 0107](adr/0107-sync-virtual-devices-linux-and-windows-ci.md)）。

macOS 本番環境の `GuiEngineBridge::startup` は、`runtime_dir` のパス文字列（`$TMPDIR` や `/tmp` 配下であること）による SHM 隔離判定を行わず、常に `MacOsShmAudioBackend::open_default()` でシステム既定の POSIX `/voxid-shm-v1` を開く（[ADR 0145](adr/0145-fix-bridge-shm-isolation-and-io-arena-wiring.md)）。
ファイルベースの隔離 SHM は、`cfg!(test)`、テスト専用コンストラクタ（`GuiEngineBridge::startup_for_test` / `VoxidApp::new_with_config_and_runtime_dir_for_test`）、または環境変数 `VOXID_TEST_SHM_FILE` が明示指定された場合のみ使用する。
`VOXID_TEST_SHM_FILE` にパスが指定された場合はそのパスを `MacOsShmAudioBackend::open_file` で開き、`1` または `true` が指定された場合およびテストビルド時は `runtime_dir/voxid-shm-v1` を開く（未設定または空文字は `open_default()`）。
また、`GuiEngineBridge` は `MacOsShmAudioBackend::shared_arena()` で得た `Arc<ShmArena>` を保持し、起動・バッファサイズ切替・モニタ切替再起動・設定リロードのすべての経路で `PlatformAudioIoDriver::set_virtual_shm_arena` に引き渡す（[ADR 0145](adr/0145-fix-bridge-shm-isolation-and-io-arena-wiring.md)）。

## 設定ファイル

設定はプレーンテキストの TOML で保存する。
メイン設定ファイルは `config.toml` であり、スナップショットは `config.toml` と同じディレクトリの `snapshots/<id>.toml` に置く。
プロファイルのパスは `profiles/<id>.toml` であり、声変換プロファイル（[ADR 0038](adr/0038-voice-conversion-engine-and-profile-management.md)、[ADR 0085](adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)）とビルトイン声変換プリセット `BuiltInVoicePreset::MoeVoice`（`moe-voice`、表示名「萌え声」、[ADR 0069](adr/0069-voice-profile-moe-preset.md)、[ADR 0085](adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)、[ADR 0138](adr/0138-boost-moe-voice-preset-strength.md)）、`BuiltInVoicePreset::IkemenVoice`（`ikemen-voice`、表示名「イケボ」、[ADR 0083](adr/0083-voice-profile-ikemen-preset.md)）、および `BuiltInVoicePreset::IkemenSampled`（`ikemen-sampled`、表示名「イケボ (男声化)」、[ADR 0083](adr/0083-voice-profile-ikemen-preset.md)）を管理する。`VoiceConversionParams` は `pitch_semitones`（`[-12.0, 12.0]` st）、`formant_shift_st`（`[-12.0, 12.0]` st）、`stereo_width_pct`（`[0.0, 200.0]` %）、`mix_pct`（`[0.0, 100.0]` %）に加え、旧 4 フィールド TOML との後方互換を保つ `breathiness_pct`（`[0.0, 100.0]` %、既定 `0.0`）、`spectral_tilt_db`（`[-6.0, 6.0]` dB、既定 `0.0`）、および `latency_mode`（`VoiceConversionLatencyMode::Standard` / `LowLatency`、既定 `Standard`、[ADR 0123](adr/0123-fix-buf-512-crackling-and-low-latency.md)）を持ち、`MoeVoice` の初期値は `pitch_semitones = 8.5`、`formant_shift_st = 5.5`、`breathiness_pct = 18.0`、`spectral_tilt_db = 3.0` である。
`<id>` に使える文字は英数字、`-`、`_`、`.` であり、先頭の `.` は使えない。

`config.toml` のルートは次のキーを持つ。

| キー | 型 | 内容 |
| --- | --- | --- |
| `schema_version` | 整数 | 設定の形式の版。`1` だけを受けつける |
| `audio` | テーブル | `sample_rate`（Hz）と `buffer_frames`（`64..=4096` の 2 の累乗値、既定 `256`、[ADR 0023](adr/0023-hardware-buffer-size-and-latency-metrics.md)） |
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

## CLI

CLI バイナリ `voxid` は、`voxid [--config <PATH>] <COMMAND>` の形で呼び出す。
設定ファイルのパスは `--config`（短縮形 `-c`）、環境変数 `VOXID_CONFIG`、カレントディレクトリの `config.toml` の順に決まる。
`--config` はサブコマンドより前に置く。

| コマンド | 振る舞い |
| --- | --- |
| `voxid status` | 設定ファイルのパス、`schema_version`、音声設定、選択中のスナップショットとプロファイル、各配列の件数、およびデバイスの一覧を表示する |
| `voxid devices list [--kind input\|output]` | デバイスを 1 行に 1 件ずつ、種類、`id`、有効か無効か、ゲイン、名前のタブ区切りで表示する |
| `voxid devices discover [--json]` | OS 上の物理入出力デバイス（`NativeAudioSourceCatalog::snapshot()`）と仮想オーディオバックエンド状態を表示する（`--json` で JSON 出力、[ADR 0121](adr/0121-ci-verify-windows-linux-audio-devices.md)） |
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
| `voxid run [--foreground]` | 起動前にドライバ互換性とマイク権限を検査し、警告があれば標準エラー出力へ `voxid: warning:` 行を出しつつ、設定ファイルを読み込んで単一インスタンスロックとローカル IPC サーバーを伴うヘッドレス実行ループを開始する（[ADR 0009](adr/0009-gui-engine-and-metering-integration.md)）。`SIGINT`、`SIGTERM`、`SIGHUP` または IPC の停止要求を受けると終了コード 0 で終了する |
| `voxid driver status [--format <text\|json>]` | ドライバの導入状態、共有メモリプロトコルの互換性、およびマイク権限の状態を読み取り専用で表示する |
| `voxid driver install --bundle <PATH> [--dry-run] [--no-restart]` | macOS の HAL ドライババンドルを検証して配置し、プロトコル不一致時は終了コード 76、権限不足時は終了コード 77 で終了する |
| `voxid driver uninstall [--dry-run] [--no-restart]` | macOS の HAL ドライババンドルを削除する。未導入のときは何も変更せず終了コード 0 で終了する |
| `voxid service status` | Linux の systemd ユーザーユニットファイルの有無と内容の一致を表示する |
| `voxid service install [--dry-run]` | Linux の systemd ユーザーユニットファイルを書き出して `systemctl --user daemon-reload` を実行する |
| `voxid service uninstall [--dry-run]` | Linux の systemd ユーザーユニットファイルを削除して `systemctl --user daemon-reload` を実行する |
| `voxid perf <status\|enable\|disable\|reset\|report\|bench>` | 組み込みプロファイラの状態確認・有効化制御・ホットスポット出力（`text`、`json`、`chrome-trace`、および `--snapshot` による `docs/benchmarks/` 保存）・`MemoryAudioBackend` オフラインベンチマークを実行する（[ADR 0017](adr/0017-embedded-profiler-and-telemetry.md)） |
| `voxid profile presets` | 利用可能なビルトイン声変換プリセット（`moe-voice`、`ikemen-voice`、`ikemen-sampled`）の ID・表示名・モード・初期パラメータ（`breath`、`tilt`、設定時は `target_f0` を含む）を表示する（[ADR 0069](adr/0069-voice-profile-moe-preset.md)、[ADR 0083](adr/0083-voice-profile-ikemen-preset.md)、[ADR 0085](adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)） |
| `voxid profile create [<ID>] [--name <NAME>] [--mode <MODE>] [--preset <PRESET>]` | 新規声プロファイルを作成し、`--preset` 指定時はビルトインプリセットの初期値（`ID` 省略時はプリセット ID）で保存する（[ADR 0038](adr/0038-voice-conversion-engine-and-profile-management.md)、[ADR 0069](adr/0069-voice-profile-moe-preset.md)、[ADR 0083](adr/0083-voice-profile-ikemen-preset.md)） |
| `voxid profile set <ID> [--mode <MODE>] [--pitch <ST>] [--formant <ST>] [--width <PCT>] [--mix <PCT>] [--breathiness <PCT>] [--tilt <DB>]` | プロファイルのチューニングモードおよび声変換パラメータ（`--breathiness` と `--tilt` を含む）を更新し、アクティブプロファイル時は実行中エンジンへ同期する（[ADR 0038](adr/0038-voice-conversion-engine-and-profile-management.md)、[ADR 0085](adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)） |

設定ファイルが存在しないとき、`run` 以外のコマンドは既定の設定を使う。
既定の設定は、`schema_version = 1`、`sample_rate = 48000`、`buffer_frames = 256` を持ち、デバイスを持たない。
設定を変えるコマンドは、成功したときだけ設定ファイルを書き出し、ファイルが無ければ作る。
`run` は、設定ファイルが存在しないときにエラーで終了する。

設定を変えるコマンドは、失敗したときに設定ファイルを変更しない。
稼働中のエンジンへローカル IPC で同期した際にエンジンがエラーを返した場合は、`config.toml` を呼び出し前の内容へ戻してから終了コード 1 で終了する（[ADR 0010](adr/0010-cli-mixer-group-send-commands.md)）。
失敗する例は、存在しない `id` の指定、重複する `id` の追加、存在しないスナップショットの指定、および検証に通らない結果である。
入力と出力が同じ `id` を持つときは、`--kind` を指定しないとエラーになる。
エラーのとき、CLI は標準エラーへ `voxid: error:` で始まるメッセージを出し、終了コード 1 で終了する。
引数の誤りのときは、`clap` の規約に従い終了コード 2 で終了する。

`voxid --help`、`voxid devices --help`、`voxid group --help`、`voxid send --help`、`voxid bus --help`、および `voxid snapshot --help` のヘルプの文面は、[ADR 0001](adr/0001-crate-layout-cli-and-plaintext-config.md)、[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md)、および [ADR 0010](adr/0010-cli-mixer-group-send-commands.md) の定義と一致する。
`voxid devices add` は `--kind` で `loop_audio` および `one_shot_audio` と `--file <PATH>`（任意で `--auto-play`）を受け付け、`voxid devices trigger`、`voxid devices stop`、および `voxid devices play <on|off>` は稼働中のエンジンへファイル音源の再生制御コマンドを送る（[ADR 0015](adr/0015-realtime-audio-io-and-file-sources.md)）。
`voxid run --help` と `voxid monitor --help` のヘルプの文面は、[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md) の定義と一致する。
`voxid driver` と `voxid service` のサブコマンド群およびヘルプの文面は、[ADR 0008](adr/0008-native-driver-install-and-permissions.md) に従う。
`voxid driver install` と `voxid driver uninstall` は自ら権限を昇格せず、実効ユーザー ID が 0 でないときは終了コード 77 で終了し、人が実行する `sudo` コマンドを標準エラー出力に示す。
`--dry-run` を付けたときはファイルを変更せず、計画された手順を表示して終了コード 0 で終了する。
`killall coreaudiod` による再起動を伴うときは、再起動前に OS の既定入力・既定出力・既定システム出力デバイスの `DeviceUID` を保存し、再起動後に最大 5 秒間（100 ms 間隔で 50 回）再列挙を待機して残存しているデバイスを元の既定先へ復元する（[ADR 0115](adr/0115-fix-hal-sandbox-shm-vtable-and-preserve-os-audio-defaults.md)）。
`voxid perf` サブコマンド群は、[ADR 0017](adr/0017-embedded-profiler-and-telemetry.md) および [ADR 0024](adr/0024-audio-workgroup-and-rt-scheduling.md) に従い `status`、`enable`、`disable`、`reset`、`report`、および `bench` を提供し、`--format text|json|chrome-trace`、`--top <N>`、`--out <PATH>`、および `--snapshot` を受け付け、テキスト出力と JSON 出力に `p99_upper_ns` と `rt_schedule` を含める。

`voxid record` サブコマンド群は、[ADR 0026](adr/0026-audio-recording-and-output-directory.md) に従い `start [--target <monitor|input:<id>|bus:<id>>]`、`stop`、および `dir [<PATH> | --reset]` を提供し、32-bit IEEE float WAV（`format_tag = 3`、2 チャンネル、48,000 Hz）での録音開始・停止と保存先ディレクトリの参照・変更・既定復帰を行う。また、`voxid status` は `recording_active`、`recording_elapsed_ms`、および `recording_output_dir` を出力する。

## GUI

`voxid-gui` は、GPUI を用いた 3 ペイン構成のデスクトップアプリケーション骨格、縦並び 2D 波形ビュー、および `GuiEngineBridge` によるエンジン統合を実装する（[ADR 0004](adr/0004-gpui-shell-and-2d-waveform-view.md)、[ADR 0009](adr/0009-gui-engine-and-metering-integration.md)）。
起動時は `--config`（または `-c`）、環境変数 `VOXID_CONFIG`、カレントディレクトリの `config.toml` の順に設定を解決して読み込み、`engine.sock` が応答すれば `RuntimeMode::AttachedClient`、未応答であれば `RuntimeMode::EmbeddedInGui` として `AudioEngineRuntime` を起動する。
単一パラメータの編集は即座に `EngineCommand` または IPC へ送りつつ 5 秒デバウンスで `config.toml` へアトミック保存し（ウィンドウクローズおよびアプリ終了時は即座にフラッシュし）、構造変更は検証成功時のみ即時保存とスナップショット再読込を行う（[ADR 0072](adr/0072-immediate-config-save-on-edit.md)）。既存ダッキングルールの有効・無効切替（`GuiEngineBridge::set_ducking_rule_enabled` および 1 件以上のルールを持つチャンネルの `VoxidApp::toggle_channel_ducking_strip`）およびパラメータ編集（`GuiEngineBridge::update_ducking_rule`）も構造再構築や `AudioIoDriver` 再起動を行わず `EngineCommand::SetDuckingRuleEnabled` / `EngineCommand::SetDuckingRule`（ゼロアロケーション、`SmoothedParam` によるクリックレス遷移および既存エンベロープ・ゲイン状態の引き継ぎ）と `mark_dirty()` による 5 秒デバウンス保存でライブ反映する（[ADR 0080](adr/0080-glitch-free-ducking-toggle.md)、[ADR 0133](adr/0133-click-free-dsp-node-enable-and-bypass-crossfade.md)）。
また、UI レイアウトおよび表示状態（ペイン分割比率、各パネル高さ、`center_pane_mode`、`right_pane_collapsed`、`sidebar_tab`、`show_eq_panel`、`se_panel_collapsed`、`se_selected_queue_id`、`waveform_scope`、`timebase`、`graph_zoom`、`graph_pan_x` / `graph_pan_y`、および `ChannelGroup::collapsed`）も `GuiEngineBridge::set_ui_layout` と `set_group_collapsed` 経由で `mark_dirty()` による非同期デバウンス保存および終了時フラッシュで永続化し、再起動時に復元する（[ADR 0094](adr/0094-persist-and-restore-ui-state.md)）。`config.toml` の手編集や旧設定読み込みに対しては未知キーの無視とフィールド単位の安全側フォールバックを行い、`graph_zoom`（`[0.5, 2.0]`）と `graph_pan`（`[-100_000.0, 100_000.0]`）のクランプおよび無効・未存在 `se_selected_queue_id` の `None` フォールバックを適用する。
さらにネイティブ環境では、`notify::RecommendedWatcher`（`RecursiveMode::NonRecursive` で `config.toml` の親ディレクトリを監視）により外部からの通常書き込みおよび原子的リネーム保存をイベント駆動で検知し、33 ms 周期の `tick_loading()` が `CONFIG_WATCH_DEBOUNCE`（150 ms）後に非ブロッキング回収して反映する（[ADR 0097](adr/0097-watch-config-toml-and-reload-gui.md)）。GUI 自身の `last_written_toml` と一致する自己書き出しや論理差分のない更新は無視して保存ループを防ぎ、不正な TOML や検証エラー時は既存のエンジンと UI 状態を維持したまま `last_error` を表示して次回の有効な保存で自動復旧し、`ui_layout` やメタデータのみの変更は `AudioIoDriver` や `AudioEngineRuntime` を停止せずに反映する。
`ChannelMixerState::pan`（`[-1.0, 1.0]`）と `InputDevice::pan`（`[-100.0, 100.0]`）の変換はクランプと 100 倍スケーリングで行い、`EmbeddedInGui` の終了時はエンジン停止、ロックとソケット解放、および保留中設定の保存を完了してから終了する。
右ペインの `Voice Profiles` ヘッダ直下にはビルトインプリセット行（`right-pane-profile-presets`、`prof-preset-moe-voice`、`prof-preset-ikemen-voice`、`prof-preset-ikemen-sampled`）を常時表示する。起動時に `profiles/<preset_id>.toml` を自動生成せず既存の並び順と `active_profile` を維持し、未作成時は 1 クリックで作成・適用、既存時は既存設定を上書きせず切り替えのみを行う（[ADR 0069](adr/0069-voice-profile-moe-preset.md)、[ADR 0083](adr/0083-voice-profile-ikemen-preset.md)）。
右ペインおよびノードエディタ内インラインパネルの `VoiceConversion` コントロールが備える `Calibrate 3s` 操作（`start_voice_calibration`）は、非 `wasm` 環境では 3 秒分のサンプル生成と YIN 基本周波数（F0）解析（`calibrate_speaker_baseline`）をバックグラウンドスレッドで非同期実行し、進行中は `LoadingTracker`（500 ms しきい値）へ登録して双方のボタンを `"Calibrating..."` 無効状態に保って多重起動を防ぎつつ、33 ms 周期の `tick_loading()`（`poll_voice_calibration`）で結果を回収して `SetGraphNodeParam` 経由のライブパラメータ更新とアクティブプロファイル保存を行う（[ADR 0046](adr/0046-right-pane-voice-conversion-panel.md)、[ADR 0067](adr/0067-async-voice-calibration-nonblocking-ui.md)）。
状態モデルとスレッド間データ境界は `voxid::ui_state` に分離しており、`wasm32-unknown-unknown` と `wasm32-wasip2` を含むプラットフォーム非依存環境で検証できる。

ウィンドウ上部には上部バー（`top-bar`）を配置し、上段のコントロール行（`top-bar-controls`）と下段のステータス行（`top-bar-status-row`）の 2 段をともに狭幅時折り返し（`flex_wrap()`）で構成する（[ADR 0082](adr/0082-top-bar-buf-and-show-voice-layout.md)、[ADR 0096](adr/0096-top-bar-right-align-recording-transport.md)）。上段は `justify_between()` を用いて左側に左側コントロール群、右側に録音操作群（`recording-transport`）を右寄せで配置し、左側コントロール群には `assets/icon.svg` 準拠の VOX Monogram アイコンとタイトル、スナップショット切り替え、プロファイル切り替え、マスターバイパストグル、OS 既定出力ミュートトグル（`os-output-mute-toggle`：`OS Mute` / `OS Mute: ON` / `OS Mute (Tap)`、`ScopeOutput` 優先および `ScopeGlobal` フォールバックで `kAudioDevicePropertyMute` を切り替え、`voxid` が適用した場合のみ `OsOutputMuteGuard` でクリーン終了時に元の状態へ復元し、ハードウェアミュート非対応デバイス時に `SystemAudio` 入力が存在する場合は `last_error` を設定せず `OsMuteTapFallbackGuard` 経由で `Mute OS Direct`（`CATapMuted`）へ自動フォールバックして再押下またはクリーン終了時に元の状態へ復元、`SystemAudio` 入力が無い非対応デバイスや非 macOS では `last_error` へ通知、[ADR 0132](adr/0132-os-output-mute-and-system-audio-tap-mute.md)、[ADR 0135](adr/0135-os-mute-fallback-to-mute-os-direct.md)）、ハウリング保護モード切り替え（`Guard: Attenuate / Mute / Off`）とトリップ時の警告バッジ・ワンクリック `Reset` ボタン（[ADR 0021](adr/0021-howling-detection-and-auto-protection.md)）、管理画面 `Settings` トグルボタン（`settings-toggle`、[ADR 0026](adr/0026-audio-recording-and-output-directory.md)）、および右ペインの折りたたみ切り替えボタン（`toggle-right-pane`、[ADR 0048](adr/0048-remove-sidebar-conversion-pipeline.md)、[ADR 0075](adr/0075-design-principle-svg-icons-no-text-fallback.md)）をこの順で並べ、右側の `recording-transport` には録音ボタン（`REC` / `Stop (MM:SS)`）などを含める（[ADR 0096](adr/0096-top-bar-right-align-recording-transport.md)）。下段のステータス行は `justify_start()` で左詰めとし、非ブロッキングローディング表示と `DeviceLatencyMetrics` 内訳付きの実測推定遅延・オーディオエンジン稼働状態・OBS 方式の約 1 Hz プロセス CPU 使用率表示（`audio-status-label`、`buf`・`dev`・`safe`・`graph`・`in_dev`・`asrc` および取得済みの有限値時に末尾 `CPU: X.X%` を含み、GUI 側の `ProcessCpuSampler` が非リアルタイム経路で計測、[ADR 0023](adr/0023-hardware-buffer-size-and-latency-metrics.md)、[ADR 0108](adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md)、[ADR 0141](adr/0141-obs-style-cpu-usage-display.md)）、出力デバイス遅延が `sample_rate_hz / 100` フレーム（`10.0 ms`）を超える場合の高遅延モニター警告（`top-bar-high-latency-warning`、有線デバイスおよび `FullDuplexCallback` 推奨案内を含む、[ADR 0108](adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md)）、およびエラー発生時の通知バッジ（`top-bar-error-banner`、[ADR 0087](adr/0087-nonblocking-buffer-frame-switch.md)）を表示する（[ADR 0082](adr/0082-top-bar-buf-and-show-voice-layout.md)）。
右ペインは `v1.0.0-rc.2` 以降の変換パイプライン編集用スロットとして既定で折りたたまれた状態を保つ。

左サイドバー上部には `Devices` タブと `Assets` タブを切り替えられる構成を置き、`Devices` タブでは 10 個以上の入出力に対応する高密度一覧、`SidebarFilter` による内部フィルタ API（通常時は余分なフィルタ行や `Enabled Only` ボタンを描画せず、無効デバイスも常に一覧へ残して再有効化可能とし、フィルタ設定時のみ現在フィルタ表示を描画、[ADR 0071](adr/0071-move-enabled-only-toggle-above-waveform.md)）、OBS 風のグループ折りたたみ、グループおよびチャンネルの追加と削除、入出力チャンネルのドラッグ＆ドロップによるグループ割り当てと移動・解除（[ADR 0012](adr/0012-gui-drag-group-and-device-rename.md)）、共通セクション描画 `render_sidebar_channel_section`・共通並び替え `reorder_channel`・`edit::reorder_channel_and_group` による最上部ドロップゾーン（`input-top-drop-zone` / `output-top-drop-zone`）および各チャンネル行上下へのドラッグ＆ドロップによる表示順の任意並び替え（`VoxidConfig::input_order` および `VoxidConfig::output_order` へ永続化し、グループ変更を伴わない並び替えはデバウンス保存、正規 `inputs`・`outputs` 配列の `ChannelId`・`InputId`・`BusId`・波形履歴対応は不変に維持、[ADR 0078](adr/0078-sidebar-input-drag-reorder-to-top.md)、[ADR 0099](adr/0099-shared-sidebar-input-output-reorder-and-group-drag.md)）、有効無効トグル（`on_off_toggle` による `ON`/`OFF` ラベルおよびアクティブ色 `ACCENT_BLUE` 統一、[ADR 0110](adr/0110-unify-on-off-toggle-presentation-and-active-color.md)）、ソロトグル、モニター聴取切り替え、および物理モニター先選択を提供する。Virtual Outputs 領域には見出し行 `virtual-outputs-header`（`+ Out Group` ボタン `add-out-grp`）、`Monitor Out:` 選択行、`output-top-drop-zone`、Out グループ枠（折りたたみ、インラインリネーム、`ON`/`OFF` トグル、`MON` トグル、削除）、表示順連動の未所属 Output 行とグループボックス混在描画、および未所属 Output ドロップ領域 `output-unassigned-drop-zone` を配置し、Output チャンネルのドラッグ＆ドロップによる先頭・末尾・任意位置への並び替えと所属・移動・解除を行えるとともに、設定検証・編集 API・UI 状態・ドロップハンドラの全層で Input と Output の混入を拒否する（[ADR 0089](adr/0089-sidebar-output-channel-groups.md)、[ADR 0099](adr/0099-shared-sidebar-input-output-reorder-and-group-drag.md)）。
`Assets` タブでは `VoxidConfig::assets`（`asset_dirs` および `manual_assets`）に基づき `Bgm`、`Sfx`、`Recorded` の 3 カテゴリの対応オーディオアセット（`SUPPORTED_AUDIO_EXTENSIONS`: `wav`、`flac`、`mp3`、`ogg`、`m4a`、`aac`、録音自動登録 `from_recorded_path` は `.wav`）を重複排除して一覧表示し、`AudioAssetCatalog::scan_from_config_dir` により `config.toml` の親ディレクトリ基準で相対 `asset_dirs` を解決しつつ、未指定の既定ダウンロードフォルダは `AssetScanOptions::shallow_recorded_dirs` で直下（深さ 1）のみを非再帰走査する。`Recorded` カテゴリは最新テイクが先頭に並ぶよう名前降順で整列し、バックグラウンドスキャン時は [ADR 0018](adr/0018-non-blocking-ui-and-loading-threshold.md) の `LoadingTracker`（500 ms しきい値）で非ブロッキング表示を行い、0 件時は `AssetBrowserEmptyState` に従って [ADR 0016](adr/0016-ui-empty-state-design-principle.md) 準拠の Empty State を表示する（[ADR 0019](adr/0019-audio-asset-browser-and-drag-to-input.md)、[ADR 0070](adr/0070-register-recorded-audio-into-assets.md)、[ADR 0126](adr/0126-major-audio-format-support.md)）。
アセット行からは試聴再生・停止、ワンクリック追加、および `DraggedAsset` による Input 領域・グループ・ノードエディタへのドラッグ＆ドロップ追加（`Bgm` は `LoopAudio`、`Sfx`・`Recorded` は `OneShotAudio`）ができ、インスペクタから `set_file_playback_loop_enabled` によりループ再生とワンショットを切り替えられる（[ADR 0019](adr/0019-audio-asset-browser-and-drag-to-input.md)）。
また、Finder などの外部アプリケーションから `Assets` タブのアセット一覧パネルまたは各カテゴリ行（`BGM`、`SFX`、`Recorded`）へファイルをドラッグ＆ドロップすると、`gpui::ExternalPaths` を受け取り、`import_external_assets` により元ファイルを移動または削除せず対象カテゴリディレクトリへ非破壊コピーして一覧を再スキャンする（[ADR 0020](adr/0020-external-file-drop-copy-to-assets.md)）。
パネル全体へのドロップでは表示中カテゴリ（`All` 表示時は `Sfx`）へ振り分け、パストラバーサルや不正なファイル名を拒否し、同名ファイル衝突時は `stem-1.ext` 形式で連番保存し、ディレクトリや非対応拡張子ファイルが混在しても有効項目のみを取り込んでスキップ理由を非ブロッキング通知し、500 ms 以上かかる処理では [ADR 0018](adr/0018-non-blocking-ui-and-loading-threshold.md) の `LoadingTracker` により非ブロッキングローディング表示を行う（[ADR 0020](adr/0020-external-file-drop-copy-to-assets.md)、[ADR 0126](adr/0126-major-audio-format-support.md)）。
さらに `+ Input`、`+ Output`、および `Monitor Out:` のピッカー UI を備え、仮想デバイスに加えて `AudioSourceCatalog` から列挙した物理入出力デバイス、実行中アプリケーション音声、OS システム音声、ならびにファイル音源（`Loop Audio (BGM)` と `Foley / One-Shot Audio (SFX)`）および `SE Queue (SFX / Foley)`（`pick-se-queue-new` による新規キュー同時生成、および `pick-se-queue-link-{queue_id}` による未接続既存 `SeQueueConfig` への接続）を選択して追加でき、`VoxidApp::add_picked_input` および `add_picked_file_input` は正規化ソート後の `inputs` から追加時の `str_id` 位置を検索して `SelectionTarget::Channel(ChannelId(pos as u32))` を確定する（[ADR 0111](adr/0111-fix-physical-device-waveform-capture-and-recovery.md)）。チャンネルストリップおよびインスペクタからループの再生停止（`Play` / `Stop`）、ワンショットのトリガー（`Trigger`）、および `SeQueue` チャンネルの待機数・再生数表示と待機キュークリア（`ch-se-clr-{cid}`、`insp-se-clr`）を操作できる（[ADR 0013](adr/0013-physical-device-app-and-system-audio-capture.md)、[ADR 0015](adr/0015-realtime-audio-io-and-file-sources.md)、[ADR 0076](adr/0076-input-picker-foley-se-queue-and-deck-visibility.md)）。ピッカーパネル（`picker-panel-container`）は `on_scroll` で `cx.stop_propagation()` を呼び出し、内部の候補一覧（`picker-scroll-list`、`picker_scroll_handle`）や検索バー（`picker-search-bar`）上でのスクロール操作が親の左サイドバー（`sidebar-scroll`、`sidebar_scroll_handle`）へ伝播しないよう分離している（[ADR 0103](adr/0103-picker-dropdown-scroll-isolation.md)）。
`voxid::edit::add_se_queue_input` および `voxid::edit::add_se_button` は `SeQueueConfig` と `InputSourceKind::SeQueue` 入力の 1:1 接続・重複拒否・グラフ入力ノード補完・ボタン参照整合を保証する（[ADR 0076](adr/0076-input-picker-foley-se-queue-and-deck-visibility.md)）。
画面下部（`deck-height-divider` 直下）の BGM/SE デッキ（`render_bottom_bgm_se_deck`、`bottom-bgm-se-deck`）は、`plan_bottom_deck_layout` により利用可能幅 `920.0` px 以上では左右 2 カラムの `.deck-card`（比率 `1.05 : 1.65` の左カード `bgm-deck-card` と右カード `se-queues-card`）、`920.0` px 未満または非有限幅では縦積み 1 カラムへ折り返して配置する（[ADR 0086](adr/0086-bottom-deck-two-column-mockup-layout.md)）。左カード `bgm-deck-card` はヘッダ・トラック選択（`bgm-track-*`）・再生および遷移操作（`bgm-deck-play`、`bgm-mode-instant`、`bgm-mode-fade`、`bgm-fade-dec`、`bgm-fade-inc`）・有効時概要または無効理由 `bgm-deck-disabled-reason` を伸長スペーサなしで上から詰めて配置し、不要な黒空白を抑止する（[ADR 0058](adr/0058-disable-bgm-se-when-no-matching-input.md)、[ADR 0086](adr/0086-bottom-deck-two-column-mockup-layout.md)）。右カード `se-queues-card` は `se_queues` と `se_buttons` が 0 件の初期状態でも常時表示ヘッダ `se-queues-header`（`SE Queues (N)`、`stream_deck_bridge_presentation` に基づく表示専用 Stream Deck Bridge 状態 `se-bridge-status`、折りたたみトグル `se-panel-collapse`）を備え、非折りたたみ時は無効理由バー `se-deck-disabled-reason`、キュー状態行 `se-queues-status-row`（`se-queue-pill-*` と `se-clr-*`）、2 領域分割ツールバー `se-pads-toolbar`（`All`、`se-q-*`、`+ Add SE Queue` ボタン `se-deck-add-queue`、およびボタン数にかかわらず常時表示かつ最小幅 `160.0` px の検索ボックス `se-search-box`）、`SeDeckContentState`（`NoQueues`、`NoSeButtons`、`NoFilterMatches`、`ButtonsVisible`）に応じた案内または縦スクロール可能な SE パッドグリッド `se-pad-list`（標準モードは 2 行カード、33 件超のコンパクトモードは 1 行型およびページ送り）、ならびに `OneShotAudio` 入力存在時の補助行 `se-oneshot-strip`（即時発音 `se-oneshot-trig-{id}` とパッド登録 `se-oneshot-to-pad-{id}`）を提供する（[ADR 0041](adr/0041-bgm-deck-se-queues-and-stream-deck-control.md)、[ADR 0056](adr/0056-wcag-target-size-typography-and-se-filter-layout.md)、[ADR 0060](adr/0060-draggable-main-pane-height-splitters.md)、[ADR 0076](adr/0076-input-picker-foley-se-queue-and-deck-visibility.md)、[ADR 0086](adr/0086-bottom-deck-two-column-mockup-layout.md)）。
`Assets` タブの `Sfx` および `Recorded` アセット行（`asset-add-se-{id}`）、インスペクタの `OneShotAudio` 領域（`insp-add-to-se-pad`）、および `se-oneshot-to-pad-{id}` からは、`GuiEngineBridge::add_se_button_from_asset` により WAV デコード検証、対象キュー解決（未接続キュー接続または新規既定キュー生成を含む）、一意ボタン ID 採番、設定保存、および `SeLoadClip` プリロードを一括完了し、登録直後から `se-pad-{id}` または `trigger_se_button` で再生できる（[ADR 0076](adr/0076-input-picker-foley-se-queue-and-deck-visibility.md)）。
`InputSourceKind`（`Virtual`、`PhysicalDevice`、`Application`、`SystemAudio`、`LoopAudio`、`OneShotAudio`）と `OutputTargetKind`（`Virtual`、`PhysicalDevice`）は省略時に `Virtual` として後方互換を保ち、`Application` は `AppAudioSelector`（非空の `bundle_id` または `process_name`）を必須とし、`LoopAudio` と `OneShotAudio` は非空の `audio_file.path` を必須とする。
実デバイスおよびアプリ・システム音声の取り込みは事前確保済み SPSC ロックフリーリングバッファ経由で行い、抜線・アプリ終了・音源ファイル読み込み失敗時は該当チャンネルのみを `DeviceLifecycleState::Faulted` として無音縮退させ、`PreflightReport` はマイク権限に加えて `SystemAudioPermission` を報告し、アンダーラン時は不足フレームを無音で補完して `xrun_count` を加算する。
異種クロック入力間のクロックドリフトによる遅延肥大化と xrun を防ぐため、非ダイレクト入力キャプチャの既定ブロック長は `DEFAULT_CAPTURE_BLOCK_FRAMES = 128` へ分離して出力ブロック長から独立させ、`CaptureProducer` はリング充填残量の目標値 `target_fill_frames`（既定 `input_block_frames.min(256)`、高水位 `high_watermark_frames >= (target_fill_frames + output_block_frames.max(input_block_frames) + input_block_frames * 2).min(ring_capacity_frames)`、倍率およびフレーム数上書きは上限なし）に鋸歯状消費補償 `sawtooth_offset_frames` を加えた参照値に対する誤差を EMA 平滑化と PI 制御で `rate_adjust`（`±0.05%` = `±500 ppm` 上限）へ反映して 48,000 Hz 入力を含む全入力を適応リサンプリングし、`CaptureBridgePool` は初回読み出し時および高水位 `high_watermark_frames` 超過時に `SharedRing::discard_frames` で過剰滞留を破棄して読み出し後残量が `target_fill_frames` になるよう目標充填レベルへ復帰させる（[ADR 0025](adr/0025-adaptive-asrc-for-async-inputs.md)、[ADR 0108](adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md)、[ADR 0112](adr/0112-cap-asrc-target-fill-and-vc-burst-optimization.md)、[ADR 0123](adr/0123-fix-buf-512-crackling-and-low-latency.md)）。
`AudioIoDriver`（テスト用合成ドライバ `MemoryIoDriver` およびネイティブ駆動 `PlatformAudioIoDriver`）は `AudioGraph` の所有権を受け取ってブロック処理を駆動し、ファイル音源は制御スレッドの `WavFileDecoder` で 48,000 Hz ステレオ `Arc<[StereoFrame]>` へ事前デコードしたうえで `FilePlaybackSlot` と返却リング `FileClipReturnQueue` によりゼロアロケーションで再生および解放する（[ADR 0015](adr/0015-realtime-audio-io-and-file-sources.md)）。
`PlatformAudioIoDriver` は構成に応じて駆動モード `IoClockMode`（`FullDuplexCallback`、`OutputCallbackDirect`、`TimerFallback`）を切り替え、物理出力が存在する構成では `std::thread::sleep` 中間スレッドを起動せず出力ハードウェアコールバックから直接 `AudioGraph::process_block` を駆動する（[ADR 0022](adr/0022-callback-driven-low-latency-audio-io.md)）。また `config.audio.buffer_frames` をハードウェアへ適用して実適用フレーム数・出力デバイス遅延・セーフティオフセット・有効グラフ遅延（`graph_latency_frames`）・入力デバイス遅延（`input_device_latency_frames`）・非ダイレクト入力 ASRC 目標バッファ量（`asrc_buffer_frames`）を `DeviceLatencyMetrics` へ収集し、`DirectCallbackProcessor::process_single_chunk` 経路でもブロック処理時間を `ProfilerAggregator::record_block_duration` へ記録し、GUI からのバッファサイズ変更時はリアルタイムスレッド外でストリーム停止・`AudioGraph` 回収・再起動を行う（[ADR 0023](adr/0023-hardware-buffer-size-and-latency-metrics.md)、[ADR 0108](adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md)）。`AudioGraph` と `CompiledAudioGraph` は構築時に `MAX_BUFFER_FRAMES`（`4096`）フレーム分の作業バッファを事前確保し、`set_max_block_frames` および `EngineCommand::SetMaxBlockFrames` は再割り当てを行わず事前確保範囲内で稼働上限を更新する。さらに `PlatformAudioIoDriver::start_with_config_recoverable` はデバイス未接続などの起動失敗時に所有していた `AudioGraph` を返却し、前設定へのロールバックまたは `start_timer_fallback` による `TimerFallback` 継続駆動で回復し、`GuiEngineBridge` の全ドライバ起動および再起動経路（`startup`、`update_buffer_frames`、`spawn_monitor_driver_restart`、`apply_structural_config_impl`）は `start_with_config_recoverable` 失敗時に `AudioGraph` を破棄せず `start_timer_fallback` または `AudioEngineRuntime::restore_graph` へ引き渡して `take_warnings()`（`open_macos_capture_stream` の `Result` 失敗理由および `PlatformAudioIoDriver::take_warnings()` を含む）から `VoxidApp` の `last_error`・`DEGRADED` 状態表示・`top-bar-error-banner` へ失敗理由を通知する（[ADR 0087](adr/0087-nonblocking-buffer-frame-switch.md)、[ADR 0111](adr/0111-fix-physical-device-waveform-capture-and-recovery.md)）。また、macOS 上での `coreaudiod` 再起動や AUHAL コールバック停滞に対しては、`kAudioHardwarePropertyServiceRestarted`（`'srst'`）リスナーの世代カウンタ（`coreaudio_service_restart_generation`）および `IoStallMonitor` による 500 ms コールバック停滞検知を `GuiEngineBridge::poll_ipc` と `voxid-cli` メインループで評価し、バックグラウンドスレッドで `AudioIoDriver::stop` 後に `default_device_uid(false)` を最大 50 回（100 ms 間隔）待機してハードウェア再起動または `TimerFallback` へ非ブロッキングに回復する（[ADR 0124](adr/0124-coreaudiod-restart-io-recovery.md)）。

`voxid::recording` モジュールは、事前確保済みのロックフリー SPSC リングバッファ `RecordingRing`（既定 192,000 ステレオフレーム）とバックグラウンドライター `RecordingWriter` により、オーディオスレッドでのヒープ確保・解放・ロック・ファイル I/O を 0 回に保ったまま 32-bit IEEE float WAV（`format_tag = 3`、2 チャンネル、48,000 Hz）へ録音し、停止時に `RIFF` / `data` チャンクサイズを確定する（[ADR 0026](adr/0026-audio-recording-and-output-directory.md)）。管理画面 `Settings` モーダル（`settings-panel-overlay`、幅 `700.0` px）は左サイドバー（`settings-nav-recording` / `settings-nav-assets`）と右コンテンツペインの 2 ペイン構成であり、`Recording` タブ（`SettingsTab::Recording`）の録音ターゲット選択では、`eligible_recording_targets` により `config.inputs` と `config.outputs` に存在し、`config.graph` 存在時は有効エッジが 1 本以上接続されたエンドポイントノードを持つ入出力を抽出し、`Input: {display_name}` / `Bus: {display_name}`（空白のみの場合は内部 ID、選択可能候補内で同名重複時のみ末尾に `({id})` を併記）で表示し、出力先入力欄（`recording-dir-input`）・`"Browse..."` ボタン（`recording-choose-folder`）・`Reset Default`・`Save` を備える（[ADR 0074](adr/0074-recording-target-filter-and-display-names.md)、[ADR 0090](adr/0090-off-device-mutes-only-not-removed.md)、[ADR 0128](adr/0128-settings-modal-sidebar-and-asset-directories.md)）。`Assets` タブ（`SettingsTab::Assets`）では `BGM` / `SFX` / `Recorded` カテゴリごとに `VoxidConfig::assets.asset_dirs` の複数ディレクトリを一覧表示・削除（`Remove`）・追加（テキスト入力 `settings-assets-dir-input` + `Add` または `+ Add Folder` ピッカー）でき、前後空白・非ルート末尾スラッシュ除去・`\`→`/` 正規化と空・NUL・`..` 拒否および重複排除を行った上で `GuiEngineBridge::save_asset_dirs` により `config.toml` へ即時永続化し、`AudioAssetCatalog` を再スキャンして反映する（[ADR 0128](adr/0128-settings-modal-sidebar-and-asset-directories.md)）。また、`Settings` モーダルはサイドバーおよび各操作ボタンを `flex_shrink_0()` で保護し、右ペイン・入力欄・パス表示行へ `min_w(px(0.0))` と `overflow_hidden()`（エラー表示行へ `w_full().min_w(px(0.0))`）を適用して幅 `700.0` px 枠内へ収めるとともに、`Assets` タブの `settings-assets-dir-input` が空または空白のみのときは `Add` ボタン（`settings-assets-add-path`）を `pill_button_disabled` で無効化し Enter キー押下も no-op とする（[ADR 0137](adr/0137-fix-settings-assets-layout-and-empty-add.md)）。`OFF`（`enabled == false` および `node.enabled == false`）は削除や切断ではなく一時的なミュートとして扱い、接続済みである限り候補除外・`MonitorOutput` フォールバック・録音拒否の対象にせず通常ラベルのまま保持して無音から録音を開始し、削除済みまたはグラフ未接続のターゲットのみ設定パネル表示・保存・`resolve_effective_recording_target`・`edit::remove_device` で `MonitorOutput` へフォールバックし、`AudioEngineRuntime::resolve_recording_tap` は `EngineError::InvalidConfig` で拒否する（[ADR 0090](adr/0090-off-device-mutes-only-not-removed.md)）。GUI では録音停止と同時に `AudioEngineStatus.recording_output_path` を `AudioAssetCatalog::upsert_recorded_path` で即時登録し、`asset_scan_generation` と `pending_recorded_paths` により古い非同期スキャン結果の上書きを防ぎながら左サイドバーを `Assets` タブの `Recorded` フィルタへ自動切り替えするほか、外部ドロップ取り込み時も `GuiEngineBridge::asset_scan_spec` を共有し、IPC 経由の録音停止も `take_ipc_recording_update` と `tick_ui` で即座に反映する（[ADR 0070](adr/0070-register-recorded-audio-into-assets.md)）。既定保存先は macOS で `$HOME/Downloads`、Windows で `%USERPROFILE%\Downloads`、Linux で `$XDG_DOWNLOAD_DIR` または `$HOME/Downloads`、その他は `recordings` とし、`wasm32` では非致命エラーまたは GUI 案内で安全に縮退する。
また、`Assets` タブ各行の `Edit` ボタンおよび録音停止後の `Edit Latest` ボタンから開く非破壊フォーリー波形エディタモーダル（`WaveformEditorSession`、Undo/Redo 上限 64 段）を備え、非リアルタイムスレッドで動作する pure-Rust マルチフォーマットデコーダ `SymphoniaAudioDecoder`（WAV、FLAC、MP3、Ogg Vorbis、AAC/M4A 対応、パスおよびインメモリバイト列 `decode_bytes` 対応）で 48,000 Hz ステレオ `DecodedAudioClip` へ展開した上で、`voxid::engine::audio_edit` の純粋関数群によりトリム、区間カット、無音区間自動検出（`-48.0 dBFS`、10 ms 余白）、フェードイン・フェードアウト、オフラインパラメトリック EQ（`Flat` / `FoleyRumbleCut` / `VoicePresence` / `CrispFoley` プリセットおよび最大 8 バンド調整）、波形列デシメーション、および `encode_export_audio` によるマルチフォーマット書き出し（`AudioExportFormat::WavF32`、pure-Rust 24-bit ロスレス `AudioExportFormat::Flac`、および非対応ターゲット・形式での `AudioExportError::UnsupportedExportFormat` 明示エラー）を行う（[ADR 0063](adr/0063-foley-waveform-editor-trim-and-eq.md)、[ADR 0126](adr/0126-major-audio-format-support.md)）。試聴再生は `AudioGraph` の設定非永続 `preview_slot`（`EngineCommand::LoadPreviewClip` / `StopPreview`）経由で録音タップ後に `monitor` 出力へ加算し、確定保存は `voxid::fs::save_edited_audio` の新規保存（`<stem>-edited.<ext>` 重複回避）または同一拡張子時のみ `.bak` バックアップ生成後の原子的置換（`OverwriteWithBackup`）を提供して、上書き時は参照中の `LoopAudio` / `OneShotAudio` / `SeButton` クリップを再読込する（[ADR 0063](adr/0063-foley-waveform-editor-trim-and-eq.md)、[ADR 0126](adr/0126-major-audio-format-support.md)）。
macOS CoreAudio では、有効な物理入力とマスター物理出力が同一物理デバイス UID の場合に単一の全二重 `AUHAL` ストリーム（`MacOsFullDuplexStream`、入力バス 1 と出力バス 0 を同時有効化）で入力 SPSC リングを介さず同期処理し、`open_recoverable` では `K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE` の設定後に `device_sample_rate(dev_id)`（0 の場合は `SAMPLE_RATE_HZ`）を用いて Bus 1 `K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT` を設定したうえでコールバックを開始し、異種 UID の入力のみ従来の SPSC リング経由で同じブロックへ統合し、`IoDriverStats` および `AudioEngineStatus` に稼働中の `clock_mode` を報告する（[ADR 0111](adr/0111-fix-physical-device-waveform-capture-and-recovery.md)）。
左サイドバー上部の警告バナーは `PreflightReport` の項目ごとに `Install Driver`、`Update Driver`、`Request Access`、`Open System Settings`（`Privacy_Microphone` または `Privacy_ScreenCapture` へ遷移）、およびヘッダの `Refresh` ボタンを備え、ドライバ導入は `GuiDriverInstaller`（本番実装 `OsascriptDriverInstaller` は `spawn_install` によりバックグラウンドスレッドで `osascript` の `with administrator privileges` 認証ダイアログや未生成開発環境での `scripts/macos/build-driver-bundle.sh` を非同期実行し、500 ms 経過後は `LoadingTracker` スピナーを表示しつつ進行中は導入ボタンを無効化して多重起動を防ぎ、`tick_loading` ポーリングで結果を回収する）経由で行われ、操作完了後およびウィンドウ再アクティブ時に `PreflightReport` を自動再評価して解決済みの警告を消去する（[ADR 0014](adr/0014-gui-driver-install-and-permission-actions.md)、[ADR 0062](adr/0062-async-driver-install-nonblocking-ui.md)）。
左サイドバー下部のミキサーインスペクタでは、選択中の入出力デバイスおよびグループの表示名のインライン編集（`Enter` 確定・`Escape` キャンセル・空白文字のみの名前拒否、[ADR 0012](adr/0012-gui-drag-group-and-device-rename.md)）、Out グループ選択時の `ON`/`OFF`（`insp-grp-en`）および `Monitor` トグル（[ADR 0089](adr/0089-sidebar-output-channel-groups.md)、[ADR 0110](adr/0110-unify-on-off-toggle-presentation-and-active-color.md)）、入力チャンネルモード（`Stereo`、`Mono L`、`Mono R`、`Mono Sum`、[ADR 0077](adr/0077-input-mono-channel-routing-to-stereo.md)）、`SystemAudio` 選択時の `Mute OS Direct` トグル（`insp-sys-mute-direct`：`InputDevice::mute_system_output` により `CATapDescription` へ `CaTapMuteBehavior::Muted` を設定し、`setMuteBehavior:` 非対応環境ではエラーを報告、[ADR 0132](adr/0132-os-output-mute-and-system-audio-tap-mute.md)）、ゲイン（`-60.0` から `12.0` dB）、ステレオ定位（`-1.0` から `1.0`）、ディレイ補正（`0.0` から `500.0` ms）、位相反転、変換バイパス、および出力バスごとのセンド設定を編集でき、数値は許容範囲へクランプされる。インスペクタ上端の水平スプリッタ（`inspector-height-divider`）をドラッグして高さを `280.0`〜`720.0` px の範囲で調整でき、上側のチャンネル一覧には最小高さ `120.0` px が常に残る。確定した高さは `UiLayoutConfig::inspector_height_px` としてデバウンス保存および終了時フラッシュで永続化され、再起動時に復元される（[ADR 0084](adr/0084-draggable-sidebar-inspector-height.md)）。

中央ペインでは、最上部のモードツールバー（`center-toolbar`：左から `Waveform`、`Node Editor`、`EQ`、`Split` の順に配置し、`Waveform` と `Node Editor` は最低 1 ペイン維持のトグル動作として `Split` 時には `Waveform`・`Node Editor`・`Split` の 3 ボタンを同時点灯する、[ADR 0102](adr/0102-center-pane-toggle-buttons-and-split-right.md)）と波形表示領域直上の波形ツールバー（`waveform-toolbar`）を分離し、`Waveform2D` および `Split` モードの波形スクロール領域直上で `gpui::canvas` を用いた縦並び 2D 波形ビューに対して `Enabled Only` トグル（`waveform-enabled-only`、`toggle_waveform_enabled_only` により `WaveformScope::EnabledOnly` と `WaveformScope::All` を交互に切り替え、オン時はチャンネル自身の有効状態に加えて所属グループが有効かつ非ミュート（`g.enabled && !g.mute`）であるチャンネルのみを表示する。[ADR 0100](adr/0100-enabled-only-waveform-excludes-muted-group.md)）、`All`、`Selected`、時間軸（`500 ms`、`2 s`、`10 s`）、更新を一時停止するフリーズトグル、および非ブラウザ試用モード時のバッファサイズプリセット切り替え（`waveform-buffer-presets`：`Buf:` と `64` / `128` / `256` / `512` フレーム、[ADR 0023](adr/0023-hardware-buffer-size-and-latency-metrics.md)）を切り替えられる（ネイティブ `EmbeddedInGui` 環境では `GuiEngineBridge::begin_buffer_frames_switch` によりワーカースレッドで非同期実行して `tick_loading()` で回収し、進行中はプリセットボタンを `pill_button_disabled` として二重押下を防ぎつつ 500 ms 超過時にローディングスピナーを表示し、成功時のみ `config.toml` へ即時保存して失敗時は `last_error` と `top-bar-error-banner` へ通知し、アクティブプリセット判定には切替中ターゲット値または `bridge.config().audio.buffer_frames` を優先して設定値と実測値が乖離した状態でも同一プリセットの再適用を許可する。[ADR 0072](adr/0072-immediate-config-save-on-edit.md)、[ADR 0087](adr/0087-nonblocking-buffer-frame-switch.md)、[ADR 0119](adr/0119-group-context-menu-and-buffer-preset-sync.md)）。（`NodeEditor` モードでは `waveform-toolbar` を非表示とし、両ツールバーは狭幅時に `flex_wrap()` と `flex_shrink_0()` で最小ターゲットサイズを保ったまま折り返す、[ADR 0056](adr/0056-wcag-target-size-typography-and-se-filter-layout.md)、[ADR 0071](adr/0071-move-enabled-only-toggle-above-waveform.md)、[ADR 0082](adr/0082-top-bar-buf-and-show-voice-layout.md)）。
各トラックには dBFS グリッド、ステレオ L と R に分離した Peak と RMS 波形、True Peak（dBTP）、瞬間ラウドネス（LUFS）、およびクリックで手動リセットできる CLIP ラッチ表示を備える。
`WaveformRing` はオーディオスレッドから動的メモリ確保とロックなしで `WaveformBucket` を供給し、UI 側はチャンネルあたり最大 1000 バケット（10 s 分）を保持する。
中央ペイン下部のパラメトリック EQ パネルは `Master EQ` 専用であり、左サイドバーのチャンネル選択にかかわらず常に `VoxidConfig::master_eq` のみを表示および編集する（個別の経路 EQ はノードエディタ上の `Equalizer` ノードで編集し、既存 `config.toml` の `InputDevice::eq` と `OutputDevice::eq` は読み込みおよび DSP エンジン処理の後方互換性のみを維持する、[ADR 0073](adr/0073-remove-device-eq-panel-tab.md)）。同パネルでは、`20 Hz`〜`20 kHz` の対数横軸に対して `eq_freq_to_norm_x` と `eq_norm_x_to_freq` でカーブ・ハンドル・ドラッグ座標を共通写像し、カーブキャンバス（`eq-curve-box`）内に 1-2-5 系列の 8 本の内部周波数グリッド線（主目盛り `100` / `1k` / `10k` Hz、補助目盛り `50` / `200` / `500` / `2k` / `5k` Hz）を描画するとともに、キャンバス外側の専用横軸帯 `eq-freq-axis` に `20`〜`20k` の周波数ラベルを狭幅時の優先度間引きと最小余白 `8.0` px の規則で配置して `eq_curve_bounds` の操作座標系を維持する（[ADR 0068](adr/0068-eq-panel-frequency-axis-labels.md)）。

中央ペインの表示モードは `Waveform2D`、`NodeEditor`、および `Split` を切り替えられる（[ADR 0011](adr/0011-node-editor-audio-graph.md)）。
ノードエディタでは `Input`・`Output` 端点と中間処理ノード（`GainPan`、`Delay`、`VoiceConversion`、`VoiceProfile`、`BinauralPanner`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`Splitter`、`Mixer`）をキャンバス上で配置・移動・配線・削除でき、サイドバーの入出力チャンネル（`DraggedChannel`）およびアセット（`DraggedAsset`）をキャンバスへ直接ドロップしてドロップ位置の座標へノードを配置・移動でき、選択したノードおよびエッジは左サイドバー下部のインスペクタと連動する（[ADR 0019](adr/0019-audio-asset-browser-and-drag-to-input.md)）。左サイドバーの `Devices` タブにおける入出力チャンネルの有効／無効切り替え（`set_input_enabled`・`set_bus_enabled`）とノードエディタ上の `Input`・`Output` ノードの有効／無効切り替え（`set_graph_node_enabled_with_undo`・`edit::set_graph_node_enabled`）は、`apply_structural_config` を伴わない非構造ライブ操作として同一 `device_id` の全エンドポイントノード・デバイス設定・`VoxidShellState`・`Enabled Only` 波形表示・オーディオエンジン間で即座に双方向同期し、`set_graph` と `undo_graph` / `redo_graph` 実行時にもグラフ上の `Input`・`Output` ノードの `enabled` をデバイス設定と `VoxidShellState` へ反映する（[ADR 0109](adr/0109-sync-device-enabled-between-sidebar-and-node-editor.md)）。さらに、`GraphBus` は `master_gain_linear` を保持してミュート解除時（ミュート中の `SetBusGainDb` 変更を含む）に元のリニアゲインへ復元し、`PlatformAudioIoDriver`・`IoClockPlan`・`VirtualShmIo`・`DirectCallbackProcessor` は初期状態で `enabled == false` のチャネルに対してもスロット・共有メモリ・追加出力リングを事前確保する一方、OS キャプチャ／追加出力ストリーム自体は `enabled == true` のデバイスのみを開き、`SetInputEnabled` に応じて制御スレッドから動的に開閉する（[ADR 0140](adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)）。また、入出力同一物理デバイスのネイティブサンプルレートが `48,000 Hz` と異なる場合、`MacOsFullDuplexStream` は異レート構成を避けて `OutputCallbackDirect` へフォールバックし、コンパイル済みグラフ経路の `AudioGraph::process_block` は `SoloMode::Pfl`（フェーダ前）・`SoloMode::Afl`（フェーダ後）・`group_solo` を `monitor` へ加算して `!any_solo` 時のみバスモニターを出力し、`GuiEngineBridge::handle_embedded_ipc` は `DevicesMute`・`BusMute`・`GroupEnabled` 等のライブパラメータ操作を `apply_structural_config` から分離して直接 `EngineCommand` として処理する（[ADR 0129](adr/0129-fix-device-mute-mon-audio-and-waveform-drop.md)、[ADR 0140](adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)）。
キャンバスの空白部分を左クリック（押下から離上までの移動距離が `4.0` px 以下）したとき、および `Shift` なしの矩形選択（`marquee_select`）で 0 件にヒットしたときは、`clear_graph_selection` によりノード・エッジ・グループ選択、配線待機状態（`pending_wire_from`）、およびコンテキストメニューをすべて解除し、下部インスペクタ（`node-inline-inspector`）とフローティングパネル（`inline-graph-param-panel`）を非表示にする（[ADR 0093](adr/0093-node-editor-empty-click-deselect.md)）。ノード選択（左クリック・Shift+左クリック・右クリック）・グループ枠クリック・エッジ左クリックは互いに排他的に切り替わり、矩形選択でノードとグループが同時に交差した場合はノード選択を優先してグループ選択を解除する（[ADR 0114](adr/0114-node-editor-selection-exclusivity-and-group-drop.md)）。一方、移動距離が `4.0` px を超えるパンドラッグ時は既存の選択状態と配線待機状態を保持する。
自動整列（`Auto Align`）は、`apply_auto_align_layout` によりグループを単一のトポロジカルエンドポイントとして扱い、単一行表示に制限したタイトル・パラメータバッジとポート数から算出したカード高さ（`node_card_height`）およびグループ枠寸法（`compute_group_bounds`）に対し、同一列内の隣接エンドポイント間に背景視覚グリッド 1 マス分（`32.0` px）以上の縦方向ギャップを確保し、開始座標 `(32.0, 32.0)` から列ごとの最大エンドポイント幅に水平ギャップ `64.0` px を加えた値と基本ピッチ `240.0` px の大きい方をスナップグリッド（`16.0` px）の整数倍へ切り上げて累積的に列 X 座標を決定し、前後パスの重心（barycenter）順並べ替えとスキップ層エッジの垂直レーン確保（`EDGE_AVOID_MARGIN_PX = 16.0`）および `layout_group_members` によるメンバー再配置を含めてスタンドアロンノードとグループの非重複配置を行う（[ADR 0065](adr/0065-node-editor-auto-layout-vertical-gap.md)、[ADR 0120](adr/0120-auto-align-group-endpoints-and-no-overlap.md)、[ADR 0127](adr/0127-node-editor-edge-obstacle-avoidance-routing.md)）。また、エッジのキャンバス描画およびヒット判定（`hit_test_edge_with_obstacles`）は共通関数 `edge_routed_segments` を単一の情報源とし、端点自身および端点グループ所属ノードを除外したうえで既定の単一 3 次ベジェ曲線がパディング済み中間障害物矩形と交差しない場合は既存曲線を維持し、交差する場合は上下の短い側（同距離かつ `above_y >= 4.0` のときは上側）へ水平接線を持つ 2〜3 区間の 3 次ベジェ曲線で迂回させる（[ADR 0127](adr/0127-node-editor-edge-obstacle-avoidance-routing.md)）。
また `Compressor`、`Limiter`、`NoiseGate`、および 3 バンド Biquad `Equalizer` は事前確保済みの固定長状態によりオーディオスレッド上でゼロアロケーションで処理され、ノードカード上のパラメータ要約表示、ダブルクリックおよび右クリックメニューの `Edit Parameters` による右インスペクタ展開、ならびに `EngineCommand::SetGraphNodeParam` を用いたリアルタイムのパラメータ更新を備える（[ADR 0037](adr/0037-node-editor-dsp-parameter-controls-and-processing.md)）。グループ枠（`node-group-frame-{id}`）の右クリックからは `group-context-menu` が開き、`Edit Group`・`Rename Group`・`Enable Group` / `Disable Group`・`Ungroup` を実行でき、キャンバス・ノード・グループ左クリックおよび `Escape` キーで閉じる（[ADR 0119](adr/0119-group-context-menu-and-buffer-preset-sync.md)）。また、グループ枠またはグループ見出し（`group-title-{id}`）のダブルクリックあるいは `ctx-group-rename` からグループ名のインライン編集を開始でき、`Enter` 確定時は前後空白をトリムして空名を `last_error` で拒否し、変更がある場合のみ `config.toml` 永続化と単一ステップ Undo/Redo 履歴を記録し、`Escape` で変更せず取り消す（[ADR 0136](adr/0136-node-editor-group-rename.md)）。`Input` ノードのパラメータパネルでも `Stereo` / `Mono L` / `Mono R` / `Mono Sum` の入力チャンネルモードをインスペクタと同期して切り替えられる（[ADR 0077](adr/0077-input-mono-channel-routing-to-stereo.md)）。
ノードエディタのインラインパネル、下端インスペクタ、および右ペインの DSP パラメータ編集行では、`GainPan`、`Delay`、`Compressor`、`Limiter`、`NoiseGate`、`Equalizer`、`NoiseSuppressor`、`VoiceConversion`、および `BinauralPanner` の数値パラメータに対して、ラベルと `-` / `+` / `Reset` ボタンの下段へ高さ `24.0` px（`WCAG_TARGET_MIN_PX`）以上の水平スライダー（`{id_prefix}dsp-{key}-slider`）を配置する（[ADR 0066](adr/0066-dsp-param-row-interactive-sliders.md)）。
`VoiceConversion` ノード（`VoiceConversionProcessor`）は 15 ms 以下のアルゴリズム遅延（既定の `VoiceConversionLatencyMode::Standard` では 48,000 Hz 以下で `fft_size = 512`、`hop_size = 128`、低遅延モード `VoiceConversionLatencyMode::LowLatency` では 48,000 Hz 以下で `fft_size = 256`、`hop_size = 64`、アルゴリズム遅延 `256` サンプル / `5.33 ms`）とオーディオスレッドのゼロアロケーションを維持したまま、ケプストラムリフタリング（回転漸化式による重み計算）によるスペクトル包絡抽出、全モード（`Manual`、`Sampled`、`LiveDynamic`）での無声子音保護（`voicing_gate`）と垂直位相ロック（分岐なし `wrap_phase`）および過渡音リセット、YIN デシメーション（44.1/48 kHz 時 2 倍、88.2/96 kHz 時 4 倍）と 3 ホップごとの更新間引きおよび事前確保スクラッチを用いた FFT ベース自己相関と累積エネルギーによる低域 `~47 Hz` 追従、無音区間と無変換設定時の STFT バイパス、実数入力の共役対称性を利用した半サイズ FFT パッキング、2 区間連続スライスによるリング読み出しおよび OLA 加算、事前計算済み `yin_lpf_alpha` / `tilt_gain_buf` キャッシュおよび不要な初期化・対数計算の省略、`breathiness_pct` と `spectral_tilt_db` のライブ調整、ならびに `GraphNodeParamKey::LatencyMode`・`write_voice_profile_dsp_params`・ノードエディタ UI（`vc-latency-standard` / `vc-latency-low-latency`）による `Standard` / `LowLatency` の即時切り替えを備える（なお、48,000 Hz 基準で総遅延 `<= 5 ms` には `Buf <= 128` かつ VC バイパスが必要であり、VC 有効のまま `<= 16 ms` を満たすには `Buf = 128` または `256` と `LowLatency` の組み合わせが必要となる。[ADR 0085](adr/0085-voice-conversion-dsp-quality-and-moe-ikemen-tuning.md)、[ADR 0108](adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md)、[ADR 0112](adr/0112-cap-asrc-target-fill-and-vc-burst-optimization.md)、[ADR 0123](adr/0123-fix-buf-512-crackling-and-low-latency.md)、[ADR 0140](adr/0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)）。
各パラメータの範囲とステップ丸めは `dsp_node_param_range`、`dsp_param_slider_step`、`param_value_to_ratio`、および `ratio_to_param_value` で一元管理し、ポインタのプレスおよび水平ドラッグ中は Undo スタックを積まずに `EngineCommand::SetGraphNodeParam` 等でリアルタイム反映し、マウスボタンのリリース（`on_mouse_up` および `on_mouse_up_out`）時に値が開始前から変化している場合のみ 1 件の Undo 履歴を記録する。
さらに `VoiceProfile` ノード（`"voice_profile"`）は 1 入力 1 出力の DSP ノードとしてツールバー（`add-node-vp`）およびエッジ挿入メニューから配置でき、ノードごとに組み込みプリセットおよびカスタムプロファイルを保持して `apply_voice_profile_to_node`・`EngineCommand::SetGraphNodeParam` 経由でオーディオスレッドのヒープ割り当てなし・I/O 無停止・1 ステップ Undo/Redo 付きで切り替えられ、ノードカードには選択中のプロファイル名（未設定時は `(none)`）を表示する（[ADR 0122](adr/0122-node-editor-voice-profile-node.md)）。
`BinauralPanner` ノードは、聴取者頭部中心原点の球面座標（`azimuth_deg`、`elevation_deg`、`distance_m`、`reference_yaw_deg`）に基づき、`ItdIld`（Woodworth 式小数遅延 ITD、頭部陰影・前後 ILD）および `Hrtf`（内蔵 64 タップ最小位相 HRIR テーブルの双線形補間畳み込み）の 2 方式と共通の距離減衰・近接効果・空気吸収フィルタをヒープ割り当てなしで処理する（[ADR 0064](adr/0064-binaural-spatialization-itd-ild-hrtf-distance.md)）。UI 上では `ITD+ILD` / `HRTF` モード切替、マイク正面基準の 8 方向ワンクリックプリセット、2D トップダウン空間パッド、仰角バー、および Undo/Redo 連携を提供する。
グラフ構成は `VoxidConfig` のオプショナルな `[graph]` セクション（`AudioGraphConfig`）として ID 昇順の決定論的 TOML で保存され、未指定時は従来の `sends` から等価なグラフへ変換される。
トポロジ変更時は DAG 検証（自己ループ・閉路・未定義ノードやポート・逆接続・非有限座標の拒否）に通った場合のみ `CompiledAudioGraph` を制御スレッドでコンパイルし、オーディオスレッドでのヒープ確保・解放およびロックを発生させずに返却用 SPSC キュー経由で旧グラフを回収する。

関連する `1-in / 1-out` の DSP ノード（`GainPan`、`Delay`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`VoiceConversion`、`VoiceProfile`、`BinauralPanner`）は `AudioGraphConfig::node_groups`（`NodeGroupConfig`）として縦積み直列実行の論理グループにまとめられ、空の `node_ids` の保持とグループ自身の `in` / `out` ポートおよび `position` 座標をサポートする（[ADR 0061](adr/0061-node-editor-node-grouping-and-arity.md)、[ADR 0091](adr/0091-node-editor-empty-group-button.md)）。
`AudioGraphConfig::validate_and_sort` はノードとグループの ID 重複、`Input`、`Output`、`Splitter`、`Mixer` の所属、非有限の `position`、グループ所属ノードへの直接エッジ、およびグループを含む閉路を検証エラーとして拒否する。
一方で、旧 [ADR 0061](adr/0061-node-editor-node-grouping-and-arity.md) 形式の `Input` ノード所属グループおよびメンバーへの直接エッジを含むグラフは、`VoxidConfig::from_toml_str` および `AudioGraphConfig::from_toml_str` の読み込み時に `AudioGraphConfig::migrate_legacy_node_groups` によって [ADR 0091](adr/0091-node-editor-empty-group-button.md) 形式（`Input` ノードの分離、エッジ順に基づく `node_ids` の復元、`group.in` / `group.out` への境界エッジ付け替え、および `Input` のみのグループの空グループ保持）へ自動変換され、読み込み時にディスク上の設定ファイルは無断で上書きしない（[ADR 0095](adr/0095-migrate-legacy-adr0061-input-node-groups.md)）。
`CompiledAudioGraph::process_block` は、空グループを `enabled` および `bypass` の値にかかわらず `in` から `out` へ素通りさせ、非空グループを `node_ids` の先頭から末尾の縦積み直列順で処理する（[ADR 0104](adr/0104-node-group-off-bypasses-remove-byp-button.md)）。
非空グループ全体が `OFF` または旧互換の `bypass = true` のときは内部ノードを飛ばして `in` を `out` へ直接コピーし、通常実行時に内部ノードが `OFF` または旧互換の `bypass = true` のときはそのノードのみを素通りして後続メンバーノードの処理を継続する（グループ外の単独ノードは従来どおり `OFF` で無音、`BYP` で素通りとする）。
ノードエディタ上ではツールバー `add_bar` 末尾の `+ Group` ボタンからノード未選択時でも空グループを作成でき、グループ枠の `in` / `out` ポート配線、未所属ノードの枠内ドロップによる縦一列自動整列、グループ内ドラッグによる上下順並べ替え、グループ枠上の `ON`/`OFF` および `Ungroup` 操作、ならびに Undo/Redo 復元を備え、単一 `in`/`out` に収まらないエッジ構成や検証違反時は変更を適用せず `last_error` へ通知する（ノードカード・グループ枠・インラインパネル・右インスペクタの有効/無効トグルは左サイドバーと共通の `on_off_toggle` により `ON`/`OFF` とホバー時を含むアクティブ色 `ACCENT_BLUE` を表示し、[ADR 0110](adr/0110-unify-on-off-toggle-presentation-and-active-color.md)；グループ枠およびグループ所属中ノードのカードヘッダ・右クリックメニュー・インラインパネル・右インスペクタでは `BYP` 操作を表示せず、グループ外へ出たノードでは再表示する、[ADR 0104](adr/0104-node-group-off-bypasses-remove-byp-button.md)）。グループに所属して縦にスタックされているノードは上下で自動接続されるため、ノード自身の `in` / `out` ポートピンおよびポートからの配線操作を表示せず、グループ枠の `in` / `out` ポートのみを表示し、ノードをグループから外したときは通常どおりノード自身の `in` / `out` ポートを再表示する（[ADR 0092](adr/0092-hide-stacked-node-ports-in-group.md)）。また、グループ枠自体の左ドラッグでは音声エンジンを止めずにグループ座標と所属メンバーノードを連動移動させ（非負クランプ・グリッドスナップ・他ノードおよび他グループ整列スナップ対応）、ドロップ時に座標を永続化して Undo 履歴へ 1 ステップ記録する。グループ枠の最小幅は `260.0` px として長いグループ名を省略表示しつつヘッダの操作ボタン群をはみ出さずに収め、上部パディングは `66.0` px として `in` / `out` ポートと先頭メンバーノードの重なりを防ぐ（[ADR 0098](adr/0098-node-editor-drag-move-group.md)）。さらに、素のノード・グループ・エッジの境界取得（`endpoint_bounds_world`）、エッジ描画とヒット判定のベジェ幾何計算（`edge_bezier_geometry_with_width`）、グループ接続エッジ上へのノード挿入（`compute_insert_node_on_edge`）、入出力ポートチップの配線待機ハイライト（`ACCENT_GREEN` / `ACCENT_AMBER`）およびドラッグ伝播停止（`render_graph_port_chip`）、ドラッグスナップ・状態管理（`snap_endpoint_position`・`EndpointDragTarget`）、ヘッダ描画とツールチップ（`render_endpoint_header`）、ならびに矩形選択でのグループ交差判定を共通経路へ統合している（[ADR 0101](adr/0101-node-editor-share-node-group-edge-code.md)）。また、未所属の `1-in/1-out` ノードおよびグループ所属ノードのドラッグ＆ドロップでは、ポインタ座標がグループ枠境界の許容幅（`GROUP_DROP_EDGE_TOLERANCE_PX / zoom.max(0.1)`、複数候補時は中心間距離最小・同距離時は配列順）へ接触した時点で `find_drop_target_group_id_at` により対象グループ枠を `ACCENT_GREEN` でハイライト表示してドロップを確定し（非ポインタ呼び出し時は `find_drop_target_group_id` によるノード矩形とグループ枠境界の矩形交差判定へフォールバック）、未所属ノードの枠内ドロップによる Y 座標順挿入、グループ所属ノードの別グループへの移動・元枠外ドロップによるグループ外解除（空グループ保持）・元枠内での Y 座標順再整列、ドラッグ中の元グループ枠座標固定、グループ自身との直接エッジを吸収しつつ外部入出力をグループ側とメンバー側で分離して衝突検査し、複数ファンイン入力・複数ファンアウト出力を保持できる `rewire_group_edges`、および 1 ステップ Undo 復元に対応する（[ADR 0105](adr/0105-node-editor-drag-drop-into-and-out-of-group.md)、[ADR 0114](adr/0114-node-editor-selection-exclusivity-and-group-drop.md)、[ADR 0116](adr/0116-node-editor-pointer-group-drop-and-zoom-scaling.md)、[ADR 0130](adr/0130-allow-group-drop-with-multiple-external-inputs.md)）。さらに、`graph_zoom < 1.0` のズームアウト時はノードカードとグループ枠の内部余白、フォントサイズ、トグル・ピルボタン（`on_off_toggle_scaled`、`small_toggle_scaled`、`pill_button_scaled`）、ポートチップ、およびグループポート配置を `zoom.min(1.0)` に比例して縮小しつつ `.overflow_hidden()` で枠外へのはみ出しを防ぎ、`graph_zoom >= 1.0` では `WCAG_TARGET_MIN_PX` 以上を維持する（[ADR 0116](adr/0116-node-editor-pointer-group-drop-and-zoom-scaling.md)）。

表示対象が 0 件、または検索・フィルタの結果が 0 件のときは空白領域を残さず、`SidebarEmptyState`、`WaveformEmptyState`、`NodeEditorEmptyState`、`InspectorEmptyState`、および `PickerCategoryState` を用いて、初期未設定・絞り込み結果 0 件・環境非対応を区別した Empty State（状況説明と `+ Input`、`+ Output`、`Clear Filter`、スコープ切り替えなどの次アクション導線）を表示する（[ADR 0016](adr/0016-ui-empty-state-design-principle.md)）。

UI の入力遮断理由を `UiBlockingReason::UserConsentRequired` のみに限定し、チャンネル削除やグループ削除など利用者の同意を確実に取る操作でのみ `ConsentPromptState` による確認モーダルを表示する（[ADR 0018](adr/0018-non-blocking-ui-and-loading-threshold.md)）。
読み込み、デバイススキャン、状態同期などのバックグラウンド処理は他の UI 操作をブロックせず、`LoadingTracker`（`LOADING_THRESHOLD_MS = 500`）で経過時間が 500 ms 以上の進行中操作があるあいだだけ 16 ms tick に連動して上部バーへ非ブロッキングな回転スピナーを描画し、完了またはキャンセル時に直ちに消去する。

GUI 上のアイコンは `"x"`・`"×"`・`"<"`・`">"`・`"●"`・`"■"`・`"+"`・`"-"` などの ASCII 文字や Unicode 記号で代替せず、すべて単色 SVG ベクターアイコンとして描画する（[ADR 0075](adr/0075-design-principle-svg-icons-no-text-fallback.md)）。アイコンアセットは `assets/icons/*.svg` に配置し、`crates/voxid-gui/src/icons.rs` の `IconKind` と `render_svg_icon`（`include_bytes!` と `gpui::svg().data(...)`）へ集約して定義済みサイズ・色トークンで描画する。一方で、単語・略語の操作ラベル（`ON`, `OFF`, `Pre`, `Post`, `Play`, `Stop` 等）、数値ステップボタンや符号・物理記号（`"-3"`, `"+3"`, `"-"` / `"+"`, `Phase φ` 等）、入力プレースホルダ、多色ロゴ（`render_vox_monogram_icon`）、連続回転スピナー（`render_loading_spinner`）、および CLI 出力は文字・記号代替アイコンの禁止対象から区別して維持する。

2D 波形および将来の 3D スペクトラムウォーターフォールは、UI 上のボタン操作、パラメータ変更、プロファイル切替、ダッキング切替、キャリブレーション、ドライバ導入、バッファサイズ変更、および設定保存によって更新と描画を止めない（波形非停止原則、[ADR 0088](adr/0088-design-principle-uninterrupted-waveform-continuity.md)）。影響を受けてはならない系統は、メインスレッドの 33 ms 描画ループ（`tick_ui`）とオーディオスレッドからの波形データ供給である。したがって、メインスレッド上での重い同期計算、同期 `Command::output()`、同期的な `AudioIoDriver` の停止と再起動、連続操作中の同期保存、および非構造操作への `apply_structural_config` 適用を禁止する。OS ダイアログやハードウェア再構成を伴う処理は `std::thread::spawn` と `mpsc` および `tick_loading()` の非同期ワーカーパターンへ分離し（ドライバ導入・更新完了時は `GuiEngineBridge::restart_io_driver_async` で `io_driver` を非同期再起動して `poll_monitor_device_switch` で復元し、[ADR 0113](adr/0113-fix-hal-driver-update-reload-and-coreaudio-properties.md)）、ON/OFF・バイパス・パラメータ変更・ダッキング切替・プロファイル切替はロックフリーの `EngineCommand` と `mark_dirty()` によるデバウンス保存で反映する。

省略表記ボタン（`S`、`D`、`ON`/`OFF`（`ch-en-*`・`grp-en-*`・`insp-grp-en`・`card-en-*`・`group-en-*`・`inline-node-en`・`node-en`、[ADR 0110](adr/0110-unify-on-off-toggle-presentation-and-active-color.md)）、`EN`、`BYP`、`Del`、`MON`、`Pre`/`Post`、`L`/`R`、`REC`、`FL`/`FR`/`BL`/`BR`、`Mic 0°`、ダッキング微調整 `-R`/`+R` 等、EQ 帯域調整 `Freq-`/`Freq+` 等）および `.truncate()` で狭幅時に切り詰められた名称（チャンネル名、グループ名、プロファイル名、ノード見出し）には、`TooltipState` と `tick_ui` による 450 ms 遅延ホバーツールチップを表示する（[ADR 0081](adr/0081-delayed-hover-tooltips-for-abbreviated-controls.md)）。ツールチップは未ホバー時および定常表示時の再描画負荷を増やさず、ウィンドウ端で座標をクランプし、クリック・ドラッグ・スクロールを阻害しない非干渉な最前面オーバーレイとして描画したうえで操作時に即座に消去する。一方で、すでに完全な語で表されたボタンやコンテナ幅に収まっている名称にはツールチップを表示しない。

実ウィンドウの起動は `gpui_platform` 依存を `native-window` フィーチャーに分離しており、macOS 上で `native-window` を有効化してビルドするには `MetalToolchain` が必要である。

ブラウザ試用版は `crates/voxid-gui` を `wasm32-unknown-unknown` 向けに `wasm-bindgen` と `trunk` でビルドして提供する（[ADR 0007](adr/0007-wasm-browser-trial-and-wasi-build.md)）。
起動時は `gpui_platform::web_init()` と `gpui_platform::single_threaded_web()` で `<canvas>` へ描画し、音声処理は `AudioContext`（48,000 Hz 固定）上の `AudioWorkletProcessor` で 128 フレーム単位のリアルタイム処理を行う。
入力ソースは `getUserMedia` によるマイク入力とバンドル済み 48 kHz ステレオサンプルを切り替えられ、計測データは `COOP` および `COEP` 有効時は `SharedArrayBuffer` 経由、非有効時は `MessagePort` バッチ転送で UI へ渡す。
ブラウザ環境では仮想音声デバイス登録、OBS 連携、物理出力、他アプリ音声、OS システム音声、およびローカル設定ファイル同期が利用できないため、上部バーに試用モード通知を表示し、非対応カテゴリおよびモニター出力先選択を「ネイティブ版限定」として無効化する（[ADR 0013](adr/0013-physical-device-app-and-system-audio-capture.md)）。

ヘッドレス検証向けの `wasm32-wasip2` ビルドでは、`voxid` の `MemoryAudioBackend` 単体テストおよび `voxid-cli` の `--help` 表示が `wasmtime` ランナー上で動作する。

## 技術前提

実装言語には Rust（edition 2024）を用いる。
GUI フレームワークには GPUI を用いる予定である。
音声処理はステレオ（OBS などの配信ソフトウェアとの接続を想定した 48 kHz）を前提とする。
OBS Studio や他の配信・収録アプリケーションと同時稼働することを前提とし、リアルタイム音声処理・GUI ともに CPU やメモリなどのリソース消費を最小限に抑え、配信を妨げない設計とする。そのためメータリングは整定済み無音ブロックの高速パスと二重リングバッファによる True Peak 演算を用い、GUI は条件付き再描画（30 fps 上限）と波形キャンバスの GPU `quad` 描画を用いる（[ADR 0033](adr/0033-gui-conditional-redraw-and-30fps-throttle.md)、[ADR 0034](adr/0034-metering-silence-skip-and-waveform-quad-rendering.md)）。
利用者がブラウザ上で動作を試して利用可否を判断できるよう、コア機能と GUI は Wasm（ブラウザ向け）および WASI ターゲットへの対応を前提とする。
