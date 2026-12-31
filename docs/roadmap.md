# voxid ロードマップ

このロードマップには、まだ実装されていない項目だけを書く。
現在の振る舞いは [docs/specifications.md](specifications.md) に書き、ロードマップには書かない。
本ロードマップは、版ごとの実装予定の節に加えて「手で確かめる項目」と「未決事項」（該当項目がある場合は「課題にしなかった事項」）をまとめる。
どの項目も、実装に着手するときに `docs/adr/` へ ADR を作成する。
項目の実装を終えたらロードマップから消し、振る舞いを [docs/specifications.md](specifications.md) に書く。

## リリースの予定

正式版を `v1.0.0` とし、`v1.0.0-rc.1`（タグ `v1.0.0-rc.1` / `090d9f6` で発行済み）に続いて `v1.0.0-rc.2`、`v1.0.0-rc.3`、`v1.0.0-rc.4` の各リリース候補版を段階的に発行する。
`v1.0.0` のリリース後は、`v1 以降` の節にまとめた拡張を順次進める。
版の付け方は [docs/specifications.md](specifications.md#バージョニングとリリースの付け方) に従う。
これは現時点の計画であり、設計や技術検証の結果によって変わりうる。

## v1.0.0-rc.1

v1.0.0-rc.1 で扱う項目は、すべて実装した。

## v1.0.0-rc.2

UI 品質と動作安定性の改善を進める。
これらの項目はいずれもまだ実装しておらず、着手時に ADR を作成する。

- **UI パーツのホバーおよびアクティブフィードバック改善**：ボタン、トグル、ピッカー、およびリスト行のホバー状態とアクティブ状態の視覚フィードバックを統一し、操作可否と押下結果をひと目で判別できるようにする。
- **バッファサイズ切替時のノイズおよび `DEGRADED` 誤表示の修正**：`Buf` プリセット切替時に発生するノイズを抑え、正常回復または無害な状態遷移で `DEGRADED` 状態が誤って表示されないようにする。
- **GUI 表示切替時の CPU 使用率最適化**：波形表示、ノードエディタ、および各パネルの表示切替時に発生する不要な再描画と計算負荷を削減し、配信ソフトとの同時稼働を妨げないようにする。
- **GUI 全体のリファクタリングおよびパーツカタログ化**：肥大化した描画コードを共通コンポーネントへ整理し、見た目と操作規則を確認できるパーツカタログを整備する。
- **デーモン IPC のイベント駆動待機**：常駐デーモンとの IPC 通信におけるポーリング待ちをイベント駆動待機へ置き換え、待機中の CPU 消費と応答遅延を低減する。
- **復旧のスレッドを失った後の作り直し（未実装）**：機器を開き直すスレッドが異常終了すると、`io_state` は `recovering` のままになり、デーモンを再起動するまで音が出ない。待たせた OBS のシーンと `config.toml` は設定に入れてあるので、その設定で音声を作り直す。スレッドが終わらないときに、待つ変更が残り続けることも直す。GUI が変更を待たせる上限の 65 秒は仮の値なので、`stalled` を返すときに見直す（[root ADR 0289](adr/0289-rebuild-audio-after-lost-recovery.md)、[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md)）。
- **復旧中の入力の追加と削除を断る（未実装）**：復旧中の構造の変更を `io_recovering` で断り、設定だけが先に変わらないようにする。断られたシーンと GUI の編集を待たせる側は実装してある。今は、指令のキューに空きがあると、復旧中に届いたシーンも GUI の編集もすぐに設定に入り（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md) の `I7`）、GUI の編集が待つのは `only_stops_applied` で断られたときだけである（同じ ADR の `I11`）。`io_recovering` を返すと、どちらも復旧の終わりまで待つ（[root ADR 0279](adr/0279-add-inputs-without-stopping-other-streams.md)）。

## v1.0.0-rc.3

パネル表示および独立ウィンドウ分離に対応した 3D 波形表示と、ネットワーク音声送受信およびヘッドレスサーバー配信を実装する。

- **3D 波形パネルと独立ウィンドウ分離**：3D 波形ビューアをメイン画面内のパネルとして表示し、必要に応じて独立した別ウィンドウへ分離および再結合できるようにする。実務での解析に向けて、解析対象（元音、変換後、比較、出力バス）の選択、対数周波数軸（Hz）と時間軸および振幅（dBFS）のグリッドとカラーマップ凡例、最大ピーク周波数（Hz と dBFS）の数値表示、ウォーターフォールとスペクトログラム（ヒートマップ）の切り替え、およびダイナミックレンジ（フロア dB）設定を備える。
- **ネットワーク音声受信サーバーとリモート入力ソース（未実装）**：LAN 上の別 PC やスマートフォンコンパニオンアプリから暗号化バイナリ UDP および認証付き制御プレーンで音声を受信し、`InputSourceKind::Network` とジッタバッファおよび ASRC（非同期サンプルレート変換）を通じてミキサーへ取り込めるようにする（[ADR 0169](adr/0169-network-audio-server-and-remote-sources.md)、修正先: [ADR 0177](adr/0177-network-audio-low-latency-opus-default.md)）。
- **ゼロコンフィグ WAN コラボ接続（未実装）**：NAT や VPN の知識を持たない配信者でも招待 URL だけで別拠点や iPhone ブラウザからコラボ参加できるよう、Opus、In-Band FEC、適応型ジッタバッファ、WebRTC 互換 ICE/STUN/TURN、および Cloudflare Tunnel 併用運用に対応する（[ADR 0171](adr/0171-wan-collab-opus-fec-and-zero-config-traversal.md)、修正先: [ADR 0177](adr/0177-network-audio-low-latency-opus-default.md)）。
- **ヘッドレスサーバー音声配信、Mix-Minus、およびサイマルキャスト（未実装）**：物理オーディオデバイスを持たないサーバー上で定周期クロック駆動の `voxid` を稼働させ、`OutputTargetKind::Network`、3 層 Opus サイマルキャスト、Mix-Minus（参加者の自声を除いた返却ミックス）返却、無停止設定切替、ノードエディタ統合、およびエンジニア向けリモート GUI 操作を提供する（[ADR 0172](adr/0172-headless-server-audio-distribution-and-mix-minus.md)、修正先: [ADR 0177](adr/0177-network-audio-low-latency-opus-default.md)）。
- **ネットワーク音声の既定 Opus 圧縮、低負荷低遅延プロファイル、および受信フォーマット自動検出（未実装）**：全ネットワーク送出経路の既定コーデックを Opus に統一し、用途別の低負荷低遅延プロファイル（`LanLowLatency` および `WanResilient`）、非リアルタイム送信スレッド `voxid-net-tx`（オーディオスレッドから送信処理を分離する専用スレッド）、および受信側のフォーマット自動検出規約を導入する（[ADR 0177](adr/0177-network-audio-low-latency-opus-default.md)）。
- **送出中の終了確認ダイアログ（未実装）**：ネットワーク音声送出中に GUI を閉じようとしたとき（`Cmd+Q`、ウィンドウ終了、トレイ終了）、警告と選択肢を表示する。送出ガード本体は着手時に ADR を作成し、[ADR 0175](adr/0175-macos-cmd-q-and-quit-confirmation.md) の拡張点 `QuitGuardReason` を用いて既存の録音中終了確認フローへ組み込む。ネットワーク送出基盤は [ADR 0169](adr/0169-network-audio-server-and-remote-sources.md) と [ADR 0172](adr/0172-headless-server-audio-distribution-and-mix-minus.md)（修正先: [ADR 0177](adr/0177-network-audio-low-latency-opus-default.md)）に依存する。

## v1.0.0-rc.4

正式版に向けた最後のリリース候補として、声変換パイプラインへの VST プラグイン組み込み、および macOS と Windows 向けの DSP 高速化と遅延削減を実装する。

- **VST プラグインのパイプライン統合**：変換パイプライン内のステージとして VST プラグインを読み込み、パラメータを連携して利用できるようにする。
- **macOS および Windows 向けの SIMD とインラインアセンブリによる DSP 高速化と遅延削減**：機能が一通り揃った段階で、組み込みプロファイラ（[ADR 0017](adr/0017-embedded-profiler-and-telemetry.md)）で特定した DSP ホットスポット（ミキシング、リサンプリング、EQ およびフィルタ、FFT など）に対し、macOS と Windows 向けに SIMD 命令およびインラインアセンブリ（ARM64 NEON、x86_64 AVX2、FMA）による高速化を導入する。あわせて、I/O、リングバッファ、リサンプリング、およびグラフ処理経路のオーバーヘッドと遅延要因を削減し、非対応ターゲットでは安全なポータブル実装へフォールバックする。Linux サーバー向けの最適化は「v1 以降」の節で扱う。

## v1.0.0

リリース候補版の全機能を統合し、実機検証と安定化を経て正式版をリリースする。

- **正式版の安定化と総合検証**：`v1.0.0-rc.1` から `v1.0.0-rc.4` までの機能を統合し、次の項目を検証する。
  - 実時間処理の遅延、音声品質、および UI の応答性
  - CLI コマンドおよびコアライブラリ `voxid` 公開 API の互換性
  - OBS Studio への仮想出力デバイス接続とミキサー運用、ならびにフォーリー収録向けの録音とノイズおよびダイナミクス処理
  - ドキュメントの整合（`README.md`、`docs/specifications.md`、`docs/roadmap.md`、および関係する ADR）
- **Stream Deck 実機連携の確認（`v1.0.0` のリリースで確かめる）**：[ADR 0041](adr/0041-bgm-deck-se-queues-and-stream-deck-control.md)（補足先: [ADR 0157](adr/0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md)）の `A1`〜`A4` 自体は自動テストのみであり、未購入の Stream Deck 実機を用いた確認（購入後、着手時に手動確認手順を ADR 化）は `v1.0.0` の総合検証で行う。`LocalBridgeServer` を経由した SE キュートリガー、BGM 切替、および状態同期の実機動作を確認する。
- **ランディングページ（LP）上の読み手別案内（利用者、技術者、オタク向け）**：専門知識の異なる読み手が迷わず導入と深掘りをできるように、LP に次の 3 種類の案内を用意する（着手時に ADR を作成する）。
  - **利用者向け案内**：IT や音響の専門用語を前提とせず、インストールからマイク接続、共有 DSP チェーン TOML の貼り付け導入、OBS 連携、コラボ招待リンクの参加までを手順どおりに完了できる導入ガイド。
  - **技術者向け案内**：事務所の技術担当者や運用者向けに、常駐デーモン運用、構成プロファイル管理、Cloudflare Tunnel や TURN を用いたリモート配信サーバー構築、権限境界、セキュリティ設計、および CLI と IPC の仕様をまとめる運用ガイド。
  - **オタク向け案内**：音響処理やシステム実装を深く知りたい読み手向けに、低遅延 I/O と ASRC クロック追従、DSP アルゴリズム（EQ、ダイナミクス、リバーブ、バイノーラル定位、ボイチェン）、独自バイナリ IPC と共有メモリ設計、ゼロアロケーションおよび SIMD 最適化の仕組みや測定値を解説する技術深掘りガイド。

## v1 以降

`v1.0.0` の正式版リリース後に、サーバー運用向けの性能最適化と、映像を含む配信への拡張を進める。

- **Linux サーバー向け SIMD 化とインラインアセンブリによる DSP 高速化**：Linux VPS およびサーバー上で `voxid` ヘッドレスサーバーを低負荷で稼働させるため、x86_64 の AVX2、FMA、AVX-512 および ARM64 の NEON を対象に DSP ホットスポットの SIMD 化とインラインアセンブリ最適化を行い、配信負荷を削減する。
- **映像と音声をまとめたサーバーへの送信**：OBS などの配信ソフトで作った画面を、音声と一緒に LAN または WAN のサーバーへ送り、サーバーのミックスを付けて送り出せるようにする。離れた場所の参加者の音声をサーバーで混ぜ、映像と一緒に配信する使い方のためである。参加者の音声の受信とサーバーでのミックスを土台にするので、[ADR 0169](adr/0169-network-audio-server-and-remote-sources.md)、[ADR 0171](adr/0171-wan-collab-opus-fec-and-zero-config-traversal.md)、および [ADR 0172](adr/0172-headless-server-audio-distribution-and-mix-minus.md) の実装の後に着手する。次の形を出発点とし、ADR で決め直してよい。
  - `voxid` は、映像の取り込み、合成、エンコードをしない。画面は配信ソフトが作り、`voxid` の仮想出力の音声と合わせて一つのストリームで送る。
  - サーバーは、映像を再エンコードせずに通し、音声だけをサーバーのミックスに差し替える。サーバーの CPU の負荷を抑えるためである。
  - 映像は、音声のデーモンとは別のプロセスで扱う。映像の処理が詰まっても、音声を途切れさせないためである。
  - ADR では、受信と送出のプロトコル（SRT、WHIP など）、ミックスで遅れる音声に映像の時刻を合わせる方法、および送出先を決める。

## 手で確かめる項目

実装と自動テストは完了しているが、実機、外部アプリ、またはブラウザ環境での手動確認が残っている項目（`accepted-pending` および `superseded-pending` の ADR、ならびにリリース前確認へ回した `accepted` の ADR の手動確認項目）は以下のとおりである。

- **仮想音声ドライバと実機オーディオ入出力および OBS 接続（`v1.0.0-rc.2` または `v1.0.0` で確かめる）**：CoreAudio HAL ドライバ（`Voxid.driver`）経由の仮想入出力、OBS Studio からの認識、物理マイク、物理出力、`SystemAudio`、`Application` キャプチャ、低遅延バッファ、ASRC、`AudioWorkgroup`、およびハウリング保護の実機動作を確認する（[ADR 0002](adr/0002-virtual-audio-device-backend.md)、[ADR 0005](adr/0005-audio-engine-runtime-and-control-plane.md)、[ADR 0008](adr/0008-native-driver-install-and-permissions.md)、[ADR 0013](adr/0013-physical-device-app-and-system-audio-capture.md)、[ADR 0015](adr/0015-realtime-audio-io-and-file-sources.md)、[ADR 0021](adr/0021-howling-detection-and-auto-protection.md)、[ADR 0022](adr/0022-callback-driven-low-latency-audio-io.md)（補足先: [ADR 0160](adr/0160-prevent-duplicate-master-output-stream.md)）、[ADR 0023](adr/0023-hardware-buffer-size-and-latency-metrics.md)、[ADR 0024](adr/0024-audio-workgroup-and-rt-scheduling.md)、[ADR 0025](adr/0025-adaptive-asrc-for-async-inputs.md)）。
- **仮想出力を消した後の OBS の音（`v1.0.0-rc.2` または `v1.0.0` で確かめる）**：仮想出力を三つ作り、OBS で二つ目を選んだまま一つ目を消し、続けてデーモンを再起動する。どの時点でも、OBS に二つ目の音が届くことを聞く（[root ADR 0288](adr/0288-pin-virtual-device-shared-memory-slots.md)）。
- **仮想機器の ON/OFF と、開いた直後の古い音（`v1.0.0-rc.2` または `v1.0.0` で確かめる）**：OFF でデーモンを起動した仮想出力を OBS で開き、ON にすると音が届くこと、10 秒 OFF にして ON に戻しても遅れが増えないことを聞く。続けて、OBS で仮想出力を閉じて 1 秒より長く待ち、開き直した直後に閉じる前の音が鳴らないことを聞く（[root ADR 0290](adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md)）。
- **復旧中の ON/OFF（`v1.0.0-rc.2` または `v1.0.0` で確かめる）**：物理機器を開いた状態で全体の開き直しを起こし、その間に、OFF の入力を ON に、別の入力を OFF にする。戻った後に ON の入力の音が出て、OFF の入力の機器が閉じ、`daemon.log` に `resynced` の行が一つ出ることを見る。続けて、USB マイクを抜いた直後の 1 秒の間に別の入力を ON にし、マイクが閉じた後に音が出ることを聞く（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md)）。
- **復旧中の `config.toml` と、OBS のシーン（`v1.0.0-rc.2` または `v1.0.0` で確かめる）**：全体の開き直しの間に、`config.toml` のゲインを書き換えて保存し、戻った後にそのゲインになることを聞く。続けて、復旧していないときに、入力を一つ OFF にするスナップショットを結び付けた OBS のシーンに切り替え、1 秒たってもその入力が鳴らないことを聞く（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md)）。
- **GUI、CLI、および Wasm ブラウザ試用の手動確認（`v1.0.0-rc.2` で確かめる）**：デスクトップ GUI 上の 2D 波形とメーター表示、空状態と非ブロッキング読み込み、アセットブラウザと外部ファイルドロップ、CLI ミキサーコマンド、およびブラウザ上での WebAssembly 試用動作を確認する（[ADR 0004](adr/0004-gpui-shell-and-2d-waveform-view.md)、[ADR 0006](adr/0006-level-and-loudness-metering.md)、[ADR 0007](adr/0007-wasm-browser-trial-and-wasi-build.md)、[ADR 0009](adr/0009-gui-engine-and-metering-integration.md)、[ADR 0010](adr/0010-cli-mixer-group-send-commands.md)、[ADR 0016](adr/0016-ui-empty-state-design-principle.md)、[ADR 0018](adr/0018-non-blocking-ui-and-loading-threshold.md)、[ADR 0019](adr/0019-audio-asset-browser-and-drag-to-input.md)、[ADR 0020](adr/0020-external-file-drop-copy-to-assets.md)）。
- **32-bit float 録音と通常 CI 予算の実運用確認（`v1.0.0-rc.2` で確かめる）**：実機環境での 32-bit float WAV 連続録音、保存先フォルダ選択ダイアログ、`REC` と `Stop` で録音した音声の `Recorded` タブ表示と再生、ブラウザ試用モードにおける録音ボタンの無効化案内、GitHub Actions 上での通常 CI 300 秒予算の達成、および `release-and-nightly.yml`（`schedule` または `v*` タグ実行）に 300 秒上限が課されないことを確認する（[ADR 0026](adr/0026-audio-recording-and-output-directory.md)、[ADR 0027](adr/0027-standard-ci-duration-budget.md)）。
- **常駐デーモン終了耐性と再接続の実機確認（`v1.0.0` のリリースで確かめる）**：macOS 実機で `voxid daemon install` と `voxid daemon start` 後に `voxid-gui` を `Cmd+Q` で終了しても音声が途切れず、再起動後に設定とライブ波形が復帰することを確認する（[ADR 0162](adr/0162-resident-daemon-lifecycle-and-headless-persistence.md) `A3`）。前セッションで指示者確認済みだが、`docs/audits/` の記録が未作成のため本節に残す。
- **センターパンのユニティゲイン実機聴感確認（`v1.0.0` のリリースで確かめる）**：macOS 実機で `System Audio` を `gain_db = 0.0`、`pan = 0.0`、EQ バイパスで通過させた状態と OS 直接再生を聴き比べ、`-3.01 dB` の音量低下が発生しないことを確認する（[ADR 0168](adr/0168-unity-gain-center-pan-balance-law.md) `A3`）。前セッションで指示者確認済みだが、`docs/audits/` の記録が未作成のため本節に残す。
- **メニューバーとシステムトレイの実機表示とクリック操作（`v1.0.0` のリリースで確かめる）**：macOS メニューバー（ライトおよびダーク外観）と Windows タスクバー（100% および 200% DPI）で 5 状態のアイコン識別性、ヘッダ文字列の切れ防止、およびクリックによる `Master Bypass`、`OS Mute`、`Show/Hide Window`、`Quit GUI`、`Stop Engine & Quit` の動作を確認する（[ADR 0164](adr/0164-system-tray-menubar-status-and-bypass.md) `A4`）。Windows 上の自動検証範囲（通常 CI の `cargo check` と `release-and-nightly.yml` の `--render-tray-preview` プレビュー生成）は [docs/specifications.md](specifications.md) を参照し、Explorer 通知領域の実描画とクリック操作は手動確認対象とする。
- **Windows と Linux のウィンドウの復元とメニューの `&` の表示（`v1.0.0` のリリースで確かめる）**：Windows と Linux の画面で、`--features native-window,system-tray` のビルドを起動し直しても、ウィンドウの位置と大きさが変わらないことと、トレイメニューに `Stop Engine & Quit` と表示されることを確認する（[root ADR 0234](adr/0234-window-content-size-persistence-and-tray-ampersand.md)）。
- **高解像度波形描画のリリースビルド CPU 使用率（`v1.0.0` のリリースで確かめる）**：`voxid-gui` リリースビルドで 1 トラックおよび 4 トラック表示（`250 ms` および `2 s`）中の CPU 使用率を `top` と `sample` で計測し、`5.0%` 以下を確認する（[ADR 0165](adr/0165-high-resolution-waveform-zoom-and-detail.md) `A4`）。
- **常駐デーモン起動時のリアルタイム音声 I/O とテレメトリ動作確認（`v1.0.0` のリリースで確かめる）**：macOS 実機で `voxid-gui` を既定モード（常駐デーモン自動起動および `AttachedClient`）で起動し、起動ログの `clock_mode` が `TimerFallback` ではなく `FullDuplexCallback` または `OutputCallbackDirect` であること、`SystemAudio` と物理マイクの音声が出力デバイスへ流れ、GUI の波形とメーターがリアルタイムに動作すること、ならびに GUI 終了後の出力音声継続と再起動後の波形復帰を確認する（[ADR 0173](adr/0173-daemon-realtime-audio-io-startup.md) `A4`、[ADR 0162](adr/0162-resident-daemon-lifecycle-and-headless-persistence.md) `A3` の回帰確認）。
- **メニューバーとシステムトレイの常駐デーモン状態表示と再起動操作（`v1.0.0` のリリースで確かめる）**：macOS 実機（`LaunchAgent` ありとなしの両方）および Linux 実機（`systemd --user`）でメニューバーから `Restart Daemon` を実行し、GUI がフリーズせず `Daemon: Restarting...` から `Daemon: Running` へ遷移して波形と音声ルーティングが復帰すること、ならびに Windows 実機で `Daemon: Embedded` と `Restart Daemon` 無効化が表示されることを確認する（[ADR 0174](adr/0174-tray-daemon-status-and-restart.md) `A5`）。
- **応答しないデーモンの表示と復帰（`v1.0.0` のリリースで確かめる）**：macOS で、隔離した環境のデーモンを `SIGSTOP` で止めると、画面が動き続け、約 3 秒後に `NOT RESPONDING` と表示し、`SIGCONT` で元に戻ることを確認する（[root ADR 0243](adr/0243-poll-daemon-off-ui-thread.md) `A3`）。
- **同じ `.pkg` の入れ直しで音が途切れないこと（`v1.0.0` のリリースで確かめる）**：macOS 実機で、Voxid を通さずに音楽を再生したまま同じ `.pkg` を続けて二度入れ、二度目の前後で再生中の音が途切れないことを確認する。`coreaudiod` の PID が変わらないことは確認済みである（[root ADR 0248](adr/0248-skip-reinstalling-identical-hal-driver.md) `A4`）。
- **macOS の `Cmd+Q` 終了操作と確認ダイアログ（`v1.0.0` のリリースで確かめる）**：macOS 実機で `--features native-window,system-tray` ビルドを起動し、ネイティブメニューバーの `voxid > Quit voxid` とキーボード `Cmd+Q` の双方で、非録音時の即時終了（`AttachedClient` でのデーモン生存と OS ミュート維持）、録音中の確認ダイアログと各選択肢（`Cancel`、`Quit GUI (Keep Recording)`、`Stop Recording & Quit`）、およびテキスト入力フォーカス中と Settings パネル表示中の `Cmd+Q` 動作を確認する（[ADR 0175](adr/0175-macos-cmd-q-and-quit-confirmation.md) `A5`）。

## 未決事項

- **3D 波形表示の描画方式（`v1.0.0-rc.3`）**：GPUI 上で 3D 波形を描画する具体的な手法と、独立ウィンドウ分離時のコンテキスト共有方式は未定であり、[技術調査レポート](research/2026-12-16-technical-research.md) を踏まえて設計 ADR で決定する。
- **VST ホスト実装方式（`v1.0.0-rc.4`）**：対応する VST 規格（VST3 など）と、リアルタイムオーディオスレッドにおけるプラグイン呼び出し方式は未定であり、設計 ADR で決定する。
- **ほかのデーモンと重なった仮想機器のスロットの戻し方**：実行時ディレクトリの違うデーモンが公開しているスロットは拒まれ、相手が終わっても、次に設定を変えるまで公開し直さない。また、デーモンが異常終了した後、同じ利用者の同じ実行ファイル名のプロセスが前の PID を使うと、生きている持ち主と見誤り、前に公開していた仮想機器がすべて拒まれる。公開をやり直す時機と、持ち主の見分け方は未定である（[root ADR 0288](adr/0288-pin-virtual-device-shared-memory-slots.md)、[root ADR 0292](adr/0292-keep-ring-positions-across-daemon-starts.md)）。
- **読み出しが止まった仮想出力の見分け方と、無音の境の段差**：仮想出力の読み出しが 200 ms 止まると、相手が再生を続けていても、リングに残る約 171 ms の音が無音になる（[root ADR 0290](adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md) の決定どおり）。相手がいないことの見分け方は未定であり、残りの数を見る [root ADR 0291](adr/0291-compensate-virtual-device-clock-drift.md)（未実装）と合わせて決める。また、ON に戻した後と、上書きした所の境では、音が無音から急に始まるか、急に切れる。ここにフェードを付けるかは未定である。200 ms のフレーム数（9,600）は 48 kHz に固定しており、ほかのサンプリングレートを扱うときに見直す。
- **待つシーンの後のシーンが、別の理由で失敗したとき**：復旧の終わりを待つシーンは、後のシーンが空きの不足と別の理由で失敗しても残り、復旧の後に適用される（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md) の決定どおり）。OBS が今映しているシーンと違う設定になるので、前のシーンも捨てるかどうかは未定である。
- **復旧中の CLI の OFF が、待つシーンに負ける順**：`voxid devices disable` は、`config.toml` を書いた後に読み直しだけを頼むので、どの値を変えたかがデーモンに届かない。ファイルの保存、OBS のシーン、このコマンドの順に復旧中に届くと、復旧の後に適用されるシーンが、入力を ON に戻しうる（コードから分かったことで、実機では確かめていない）。センドの音量を変えるコマンドも同じである。変えた値を要求で伝えるかどうかは未定である（[root ADR 0287](adr/0287-apply-changes-made-during-io-recovery.md) の `I6`）。
