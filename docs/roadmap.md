# voxid ロードマップ

このロードマップには、まだ実装されていない項目だけを書く。
現在の振る舞いは [docs/specifications.md](specifications.md) に書き、ロードマップには書かない。
本ロードマップは、実装予定の節に加えて「未決事項」をまとめる。
どの項目も、実装に着手するときに `docs/adr/` へ ADR を作成する。
項目の実装を終えたらロードマップから消し、振る舞いを [docs/specifications.md](specifications.md) に書く。

## リリースの予定

正式版を `v1.0.0` とし、そこに向けて `v1.0.0-rc.1`、`v1.0.0-rc.2`、`v1.0.0-rc.3`、`v1.0.0-rc.4` の各リリース候補版を段階的に発行する。
これは現時点の計画であり、設計や技術検証の結果によって変わりうる。

## v1.0.0-rc.1

v1.0.0-rc.1 で扱う項目は、すべて実装した。

## v1.0.0-rc.2

声の変換エンジン、GUI 上での変換パイプライン編集、および各調整モードと複数プロファイル管理を実装する。

- **GUI での変換パイプライン編集**：声変換の処理ステージの追加、削除、並び替え、有効無効の切り替え、およびステージごとのパラメータ調整を GUI から行えるようにする。パイプラインには、イコライザー（EQ）、ノイズ除去、ノイズ抑制、ノイズゲート、リミッター、ゲイン調整、およびコンプレッサーを組み込めるようにする。
- **サイドチェインダッキング**：マイク入力などの指定チャンネルの発話をトリガーとして、BGM やゲーム音など他の入力または出力バスの音量を自動的に下げるダッキング処理を設定できるようにする。
- **メイン画面のマスター EQ パネル**：全体出力へ適用するマスター EQ をメイン画面下部のパネルに表示し、周波数特性カーブを見ながらバンドごとに調整できるようにする。
- **パラメータの手動調整**：声の変換に関するパラメータを手動で調整できるようにする。
- **サンプリングからの動的調整**：サンプリングした音声をもとに声の変換パラメータを動的に調整できるようにする。
- **発話中の動的調整**：話しているあいだにリアルタイムで声の変換パラメータを動的に調整できるようにする。
- **複数プロファイルの管理**：変換後の声のプロファイルを複数作成し、プレーンテキストとして保存して切り替えて使えるようにする。
- **CoreAudio リアルタイムスレッドの優先度制御と割り込みジッタ低減**：macOS のリアルタイムオーディオスレッドにおける `AudioWorkgroup` およびスレッド優先度制御を強化し、割り込みジッタによる音途切れや高バッファ化の必要性を低減する（[ADR 0024](adr/0024-audio-workgroup-and-rt-scheduling.md)）。

## v1.0.0-rc.3

パネル表示および独立ウィンドウ分離に対応した 3D 波形表示と、ネットワーク音声送受信およびヘッドレスサーバー配信を実装する。

- **3D 波形パネルと独立ウィンドウ分離**：3D 波形ビューアをメイン画面内のパネルとして表示し、必要に応じて独立した別ウィンドウへ分離および再結合できるようにする。実務での解析に向けて、解析対象（元音、変換後、比較、出力バス）の選択、対数周波数軸（Hz）と時間軸および振幅（dBFS）のグリッドとカラーマップ凡例、最大ピーク周波数（Hz と dBFS）の数値表示、ウォーターフォールとスペクトログラム（ヒートマップ）の切り替え、およびダイナミックレンジ（フロア dB）設定を備える。
- **ネットワーク音声受信サーバーとリモート入力ソース（未実装）**：LAN 上の別 PC やスマートフォンコンパニオンアプリから暗号化バイナリ UDP および認証付き制御プレーンで音声を受信し、`InputSourceKind::Network` とジッタバッファおよび ASRC を通じてミキサーへ取り込めるようにする（[ADR 0169](adr/0169-network-audio-server-and-remote-sources.md)）。
- **ゼロコンフィグ WAN コラボ接続（未実装）**：NAT や VPN の知識を持たない配信者でも招待 URL だけで別拠点や iPhone ブラウザからコラボ参加できるよう、Opus、In-Band FEC、適応型ジッタバッファ、WebRTC 互換 ICE/STUN/TURN、および Cloudflare Tunnel 併用運用に対応する（[ADR 0171](adr/0171-wan-collab-opus-fec-and-zero-config-traversal.md)）。
- **ヘッドレスサーバー音声配信・Mix-Minus・サイマルキャスト（未実装）**：物理オーディオデバイスを持たないサーバー上で定周期クロック駆動の `voxid` を稼働させ、`OutputTargetKind::Network`、3 層 Opus サイマルキャスト、Mix-Minus 返却、無停止設定切替、ノードエディタ統合、およびエンジニア向けリモート GUI 操作を提供する（[ADR 0172](adr/0172-headless-server-audio-distribution-and-mix-minus.md)）。
- **送出中の終了確認ダイアログ**：ネットワーク音声送出中に GUI を閉じようとしたとき（`Cmd+Q`、ウィンドウ終了、トレイ終了）、録音中の終了確認と同じ確認フローで警告と選択肢を表示する（[ADR 0169](adr/0169-network-audio-server-and-remote-sources.md)、[ADR 0172](adr/0172-headless-server-audio-distribution-and-mix-minus.md)）。

## v1.0.0-rc.4

正式版に向けた最後のリリース候補として、声変換パイプラインへの VST プラグイン組み込みおよび SIMD・インラインアセンブリ等による DSP 高速化と遅延削減を実装する。

- **VST プラグインのパイプライン統合**：変換パイプライン内のステージとして VST プラグインを読み込み、パラメータを連携して利用できるようにする。
- **SIMD とインラインアセンブリによる DSP 高速化と遅延削減（macOS・Windows 先行対応）**：機能が一通り揃った段階で、組み込みプロファイラ（[ADR 0017](adr/0017-embedded-profiler-and-telemetry.md)）で特定した DSP ホットスポット（ミキシング、リサンプリング、EQ・フィルタ、FFT 等）に対し、SIMD 命令およびインラインアセンブリ（ARM64 NEON / x86_64 AVX2・FMA）による高速化を導入するとともに、I/O・リングバッファ・リサンプリング・グラフ処理経路のオーバーヘッドや遅延要因を削減する。まずは macOS と Windows を先行対応し、その他ターゲットでは安全なポータブル実装へフォールバックする。

## v1.0.0

リリース候補版の全機能を統合し、実機検証と安定化を経て正式版をリリースする。

- **正式版の安定化と総合検証**：`v1.0.0-rc.1` から `v1.0.0-rc.4` までの機能を統合し、実時間処理の遅延、音声品質、UI の応答性、CLI とライブラリの互換性、OBS Studio への仮想出力デバイス接続とミキサー運用、フォーリー収録向けの録音とノイズおよびダイナミクス処理、ならびにドキュメントの整合を検証する。
- **LP 上の読み手別案内（利用者、技術者、オタク向け）**：専門知識の異なる読み手が迷わず導入と深掘りをできるように、ランディングページ（LP）に次の 3 種類の案内を用意する（着手時に ADR を作成する）。
  - **利用者向け案内**：IT や音響の専門用語を前提とせず、インストールからマイク接続、共有 DSP チェーン TOML の貼り付け導入、OBS 連携、コラボ招待リンクの参加までを手順どおりに完了できる導入ガイド。
  - **技術者向け案内**：事務所の技術担当者や運用者向けに、常駐デーモン運用、構成プロファイル管理、Cloudflare Tunnel や TURN を用いたリモート配信サーバー構築、権限境界、セキュリティ設計、および CLI/IPC 仕様をまとめる運用ガイド。
  - **オタク向け案内**：音響処理やシステム実装を深く知りたい読み手向けに、低遅延 I/O と ASRC クロック追従、DSP アルゴリズム（EQ、ダイナミクス、リバーブ、バイノーラル定位、ボイチェン）、独自バイナリ IPC と共有メモリ設計、ゼロアロケーションおよび SIMD 最適化の仕組みや測定値を解説する技術深掘りガイド。

## 手で確かめる項目

実装と自動テストは完了しているが、実機、外部アプリ、またはブラウザ環境での手動確認が残っている項目（`accepted-pending` の ADR、およびリリース前確認へ回した受け入れ済み ADR の手動確認項目）は以下のとおりである。

- **仮想音声ドライバと実機オーディオ入出力・OBS 接続（`v1.0.0-rc.1` / `v1.0.0` で確かめる）**：CoreAudio HAL ドライバ（`Voxid.driver`）経由の仮想入出力、OBS Studio からの認識、物理マイク／物理出力／`SystemAudio`／`Application` キャプチャ、低遅延バッファ・ASRC・`AudioWorkgroup`、およびハウリング保護の実機動作を確認する（[ADR 0002](adr/0002-virtual-audio-device-backend.md)、[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md)、[ADR 0008](adr/0008-native-driver-install-and-permissions.md)、[ADR 0013](adr/0013-physical-device-app-and-system-audio-capture.md)、[ADR 0015](adr/0015-realtime-audio-io-and-file-sources.md)、[ADR 0021](adr/0021-howling-detection-and-auto-protection.md)、[ADR 0022](adr/0022-callback-driven-low-latency-audio-io.md)、[ADR 0023](adr/0023-hardware-buffer-size-and-latency-metrics.md)、[ADR 0024](adr/0024-audio-workgroup-and-rt-scheduling.md)、[ADR 0025](adr/0025-adaptive-asrc-for-async-inputs.md)）。
- **GUI・CLI・Wasm ブラウザ試用の手動確認（`v1.0.0-rc.1` で確かめる）**：デスクトップ GUI 上の 2D 波形・メーター表示、空状態・非ブロッキング読み込み、アセットブラウザと外部ファイルドロップ、CLI ミキサーコマンド、およびブラウザ上での WebAssembly 試用動作を確認する（[ADR 0004](adr/0004-gpui-shell-and-2d-waveform-view.md)、[ADR 0006](adr/0006-level-and-loudness-metering.md)、[ADR 0007](adr/0007-wasm-browser-trial-and-wasi-build.md)、[ADR 0009](adr/0009-gui-engine-and-metering-integration.md)、[ADR 0010](adr/0010-cli-mixer-group-send-commands.md)、[ADR 0016](adr/0016-ui-empty-state-design-principle.md)、[ADR 0018](adr/0018-non-blocking-ui-and-loading-threshold.md)、[ADR 0019](adr/0019-audio-asset-browser-and-drag-to-input.md)、[ADR 0020](adr/0020-external-file-drop-copy-to-assets.md)）。
- **32-bit float 録音と通常 CI 予算の実運用確認（`v1.0.0-rc.2` で確かめる）**：実機環境での 32-bit float WAV 連続録音とフォルダ選択ダイアログ、および GitHub Actions 上での通常 CI 300 秒予算の達成を確認する（[ADR 0026](adr/0026-audio-recording-and-output-directory.md)、[ADR 0027](adr/0027-standard-ci-duration-budget.md)）。
- **メニューバーとシステムトレイの実機表示とクリック操作（`v1.0.0` のリリースで確かめる）**：macOS メニューバー（ライトおよびダーク外観）と Windows タスクバー（100% および 200% DPI）で 5 状態のアイコン識別性、ヘッダ文字列の切れ防止、およびクリックによるバイパスとミュートの切替を確認する（[ADR 0164](adr/0164-system-tray-menubar-status-and-bypass.md) `A4`）。Windows の `windows-latest` CI はビルドとオフスクリーン PNG ラスタライズまでを自動検証し、Explorer 通知領域の実描画とクリック操作は手動確認対象とする。
- **高解像度波形描画のリリースビルド CPU 使用率（`v1.0.0` のリリースで確かめる）**：`voxid-gui` リリースビルドで 1 トラックおよび 4 トラック表示（`250 ms` および `2 s`）中の CPU 使用率を `top` と `sample` で計測し、`5.0%` 以下を確認する（[ADR 0165](adr/0165-high-resolution-waveform-zoom-and-detail.md) `A4`）。

## 未決事項

- **声変換アルゴリズムの方式**：手動パラメータ調整、サンプリングからの動的調整、および発話中の動的調整に用いる音声信号処理の方式は未定であり、[技術調査レポート](research/2026-12-16-technical-research.md) を踏まえて設計 ADR で決定する。
- **3D 波形表示の描画方式**：GPUI 上で 3D 波形を描画する具体的な手法と、独立ウィンドウ分離時のコンテキスト共有方式は未定であり、[技術調査レポート](research/2026-12-16-technical-research.md) を踏まえて設計 ADR で決定する。
- **VST ホスト実装方式**：対応する VST 規格（VST3 など）と、リアルタイムオーディオスレッドにおけるプラグイン呼び出し方式は未定であり、設計 ADR で決定する。
