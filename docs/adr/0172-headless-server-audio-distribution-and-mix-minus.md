# ADR 0172: ヘッドレスサーバー音声配信、ミックスマイナス送出、およびリモート制御プレーン

Status: superseded-pending {"changes":[{"part":"Opus complexity 既定値 5 と WanResilient プロファイル統合","by":["docs/adr/0177-network-audio-low-latency-opus-default.md"],"kind":"supplement"}],"depends":["docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md","docs/adr/0166-binary-ipc-and-live-diff-commit.md","docs/adr/0169-network-audio-server-and-remote-sources.md","docs/adr/0171-wan-collab-opus-fec-and-zero-config-traversal.md"]}

## 文脈

[ADR 0169](0169-network-audio-server-and-remote-sources.md) と [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) では、LAN および WAN からリモート音声を取り込む受信基盤（`InputSourceKind::Network`、`voxid-net-rx`、Opus In-Band FEC、および `voxid-relay`）を定めた。
しかし、これらの ADR は受信側（インジェスト）を主対象としており、音声ハードウェアを持たない Linux VPS や事務所サーバー上で `voxid` をヘッドレス実行し、ミキシング済み出力バスを WAN へ再配信する送信基盤をまだ定めていない。

配信の実務では、サーバー上で複数ゲストの音声を集約し、[ADR 0170](0170-portable-dsp-chain-toml-import-export.md) が定める共有 DSP チェーンを適用した上で、用途別の複数バスを外部へ送出したい需要がある。
第一に、各コラボ参加者へ「自分の入力音声だけを除いたルーム音声（ミックスマイナス）」を返送し、エコーループを防ぐ必要がある。
第二に、視聴者向け WebRTC/WHIP ストリームや、配信者手元の OBS Studio や別 `voxid` 受信機へ送る番組出力（プログラムフィード）を、帯域の異なる複数宛先（高音質のスタジオ、モバイル回線、および輻輳中のリスナー）へ同時に再エンコードなしで配りつつ、任意のサーバー側録音と併用して安定配信する必要がある。
第三に、運用者や配信者が手元の `voxid-gui` や `voxid-cli` から、インターネット越しに安全かつ低遅延にサーバーのミキサー状態とプロファイルを操作できるリモート制御プレーンが求められる。

本 ADR は、`v1.0.0-rc.3` を目標マイルストーンとして、ハードウェア非依存の単調増加 48 kHz サーバークロック、`OutputTargetKind::Network` と専用非リアルタイム送信スレッド `voxid-net-tx`、Opus 3 層音声サイマルキャストを前提としたファンアウト配信、厳密なミックスマイナス除外ルーティング、WSS/TLS ベースのリモート制御プレーン、および設定やプロファイル切替時の無停止運用契約を定める。

## 調査した事項

本リポジトリのベースコミット `3879a4a13d4978a15438576c82497af59adccd8c`（メインワークツリーおよび `.worktrees/adr-proposals` 双方の HEAD）と関連 ADR を調査し、以下の事実を確認した。

- **出力ターゲット種別と検証**:
  [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1158-L1162) の `OutputTargetKind` は `Virtual` と `PhysicalDevice` の 2 バリアントのみを持ち、ネットワーク配信用のバリアントを持たない。
  同ファイルの `OutputDevice`（[1267-1281 行目](../../crates/voxid/src/config.rs#L1267-L1281)）にはネットワーク送信設定を保持するフィールドがなく、出力検証（[2986-2995 行目](../../crates/voxid/src/config.rs#L2986-L2995)）は `o.gain_db.is_finite()` のみを検査している。
  また、[crates/voxid/src/catalog.rs](../../crates/voxid/src/catalog.rs#L57-L62) の `CatalogCapabilities::supports_output_kind` が `OutputTargetKind` を網羅的に `match` している。
- **既存の `TimerFallback` クロックループとドリフト要因**:
  [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L176-L214) の `select_clock_plan_with_resolver` は、`monitor_device` および `OutputTargetKind::PhysicalDevice` が存在しない構成で `IoClockMode::TimerFallback` を選択する。
  同ファイルの `run_timer_loop`（[1313-1393 行目](../../crates/voxid/src/io.rs#L1313-L1393)）は、周期を整数ナノ秒 `((n as u64) * 1_000_000_000) / u64::from(crate::backend::SAMPLE_RATE_HZ)` で切り捨て計算し（[1322-1324 行目](../../crates/voxid/src/io.rs#L1322-L1324)）、`next_tick += period` で進める。
  `SAMPLE_RATE_HZ = 48_000`（[crates/voxid/src/backend/mod.rs](../../crates/voxid/src/backend/mod.rs#L31)）かつ `n = 128` フレームのとき、真の周期は `2,666,666.666...` ns であるが整数除算で `2,666,666` ns に切り捨てられるため、長時間稼働で公称値から約 +250 ppm 速く進む系統的ドリフトが生じる。
  さらに、遅延超過時は `next_tick = now` で静かに再基準化するだけであり（[1388-1390 行目](../../crates/voxid/src/io.rs#L1388-L1390)）、オーバーラン回数や最大遅延のテレメトリは `IoDriverStats`（[148-155 行目](../../crates/voxid/src/io.rs#L148-L155)）に記録されない。
- **既存の追加出力リングと `TimerFallback` の制約**:
  [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L107) は `MAX_IO_SLOTS = 32` を定義し、`extra_output_rings`（[420 行目](../../crates/voxid/src/io.rs#L420)、[487-498 行目](../../crates/voxid/src/io.rs#L487-L498)）は現在 `OutputTargetKind::PhysicalDevice` 向けのみに確保されている。
  `start_timer_fallback_inner`（[1604-1696 行目](../../crates/voxid/src/io.rs#L1604-L1696)）は `TimerFallback` 時にネットワーク送信用出力リングへフレームを供給しておらず、macOS では `self.extra_output_rings.clear()`（[1622 行目](../../crates/voxid/src/io.rs#L1622)）を呼ぶ。
  既存の `SharedRing`（[crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L135-L157)）はロックフリーの `available_frames` と `discard_frames` を提供する。
- **既存の状態差分適用と再起動経路**:
  [ADR 0158](0158-declarative-state-reconciler-architecture.md)（`accepted`）の `EngineReconciler::diff`（[crates/voxid/src/engine/reconciler.rs](../../crates/voxid/src/engine/reconciler.rs#L20-L45)）は、差分を `NoOp`、`LiveCommands`、および `Structural { requires_stream_rebuild, .. }` に分類する。
  [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L574-L616) の `AudioEngineRuntime::reload_config` は `EngineCommand::SwapCompiledGraph`（[591 行目](../../crates/voxid/src/engine/runtime.rs#L591)）でグラフを差し替える。
  しかし、同ファイルの `commit_config_on_runtime`（[1269-1354 行目](../../crates/voxid/src/engine/runtime.rs#L1269-L1354)）は `requires_stream_rebuild == true` の分岐（[1309-1338 行目](../../crates/voxid/src/engine/runtime.rs#L1309-L1338)）で `AudioIoDriver::stop(driver)` を呼び出すため、このままではヘッドレスサーバーのクロックとネットワークセッションが途切れる。
- **既存の認証ヘルパーと依存クレート**:
  [crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs#L20-L177) は `MAX_CONCURRENT_CONNECTIONS = 32`、Unix の `/dev/urandom` を使う `generate_random_token`、および `constant_time_eq` を備える。
  [Cargo.toml](../../Cargo.toml#L1-L25) の依存には TLS、WebSocket、WebRTC、WHIP、および Opus のクレートは含まれていない。
- **ロードマップと関連提案 ADR**:
  [docs/roadmap.md](../../docs/roadmap.md#L31-L36) の `v1.0.0-rc.3` 節は、現時点では 3D 波形パネルのみを記載している。
  提案中 [ADR 0161](0161-obs-websocket-scene-preset-switching.md) はシーン連動切替時の既定クロスフェード長 `crossfade_ms = 30.0` ms（許容範囲 `0.0..=500.0` ms）を定めている。
  提案中 [ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) は `RuntimeMode::HeadlessDaemon` と常駐サービス運用を、提案中 [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) は固定長ヘッダ付きバイナリ IPC フレーミングと `LiveCommit` 差分適用を、提案中 [ADR 0167](0167-multiple-configuration-profiles.md) は複数の構成プロファイル切替を、提案中 [ADR 0170](0170-portable-dsp-chain-toml-import-export.md) はポータブル DSP チェーンのインポートとエクスポートを定めている。

なお、主要クラウド事業者の仮想 CPU 環境（Linux KVM やコンテナ環境）における `std::thread::sleep` と `timerfd` の実測ジッタ分布、および外部 WHIP インジェストサービス（OBS Studio の WHIP 互換受信端や配信プラットフォーム）との実機相互運用性は、本ワークツリーでは未確認である。

## 用語の定義

本 ADR では、以降の記述で次の用語のみを用いる。

- **ヘッドレスサーバー**: 物理サウンドカード、PipeWire、CoreAudio HAL などのローカル音声ハードウェアを持たずに `RuntimeMode::HeadlessDaemon` で稼働する `voxid` プロセス。
- **ミックスマイナス**: 特定の参加者向けの返送出力バスから、その参加者自身の入力チャンネル（または明示指定された除外入力 ID 集合）を差し引いた音声ミックス。
- **サブスクライバー**: `OutputTargetKind::Network` 出力バスから音声ストリームを受信するリモート端末（コラボゲストのブラウザまたは `voxid`、配信者手元の OBS Studio や別 `voxid` 受信機、または視聴者クライアント）。
- **サイマルキャスト**: 同一のミックス済み音声フレーム（`20 ms` / `960` フレーム）から、ビットレートやチャンネル数の異なる複数の Opus レイヤー（`Low`、`Mid`、`High`）を同一タイムスタンプで同時生成し、購読者ごとに独立して層を切り替えられる配信方式。
- **レイヤー識別子（`RID`）**: WebRTC サイマルキャストと互換の識別文字列（`low`、`mid`、`high`）であり、各エンコード層のストリームを区別して購読要求と切替に用いる。
- **ファンアウト**: 1 つの出力バスにつき有効な各サイマルキャスト層（または単層）を 1 回だけエンコードし、同一バス上でその層を選択中の全サブスクライバーへパケットを複製送信する処理。
- **リモート制御プレーン**: インターネット越しの `voxid-gui` や `voxid-cli` から、認証済み WSS/TLS 接続上で [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) バイナリ差分と [ADR 0158](0158-declarative-state-reconciler-architecture.md) 状態をやり取りする制御経路。
- **運用者**: VTuber 事務所のエンジニアやコミュニティのメンテナーなど、ヘッドレスサーバー、TLS 終端、Cloudflare Tunnel、および TURN 基盤の設置と維持を受け持つ技術担当者。
- **有界キャッチアップ**: 仮想マシンの CPU ストールなどでクロック期限を大幅に超過した際、過去分のティックを連続バースト実行せず、規定上限を超えた遅延を破棄して現在時刻基準へ滑らかに再同期する処理。

## 実装すること

本 ADR では、ヘッドレスサーバー上での音声配信、ミックスマイナス返送、ノードエディタ連携、リモート制御、および無停止設定切替を実現するため、以下の 8 つの構成要素を実装する。

### 1. 想定ユースケースとサーバー実行前提

本機能は、VTuber 事務所や配信コミュニティが単一テナントの Linux VPS やオンプレミスサーバーで運用する 3 つのユースケースを対象とする。
第一のユースケースは、サウンドカードや PipeWire や HAL ドライバが存在しない環境での完全ヘッドレス常駐である（[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md)）。
第二のユースケースは、[ADR 0169](0169-network-audio-server-and-remote-sources.md) と [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) の `InputSourceKind::Network` で複数ゲストの音声を受信し、[ADR 0170](0170-portable-dsp-chain-toml-import-export.md) の共有 DSP チェーンを通してミックスした上で、各ゲストへのミックスマイナス返送と、3 層サイマルキャストを用いた番組出力の同時マルチ宛先配信（配信者手元の OBS や PC スタジオ向け `High`、モバイルや輻輳回線のリスナー向け `Mid` および `Low`、さらに任意のサーバー側ロスレス録音）を購読者ごとの再エンコードなしで行う運用である。
第三のユースケースは、手元の `voxid-gui` や `voxid-cli` からリモート制御プレーン越しにサーバーのミキサー操作とプロファイル切替を行う運用である。

ネットワーク構成の責任分界は [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) と一致させる。
運用者が Cloudflare Tunnel（`cloudflared`）を用いる場合、自動 TLS 終端の配下に置けるのは WSS リモート制御プレーンおよび HTTPS の招待ページや視聴ページのみである。
音声メディアプレーン（SRTP/UDP、WHIP メディア、またはバイナリ UDP）は Cloudflare Tunnel の生 UDP 非対応制約を受けるため、直接公開 UDP または運用者管理の TURN サーバー（`coturn` やマネージド TURN）で中継する。

### 2. `OutputTargetKind::Network` と出力バス設定

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `OutputTargetKind` に `Network` バリアントを追加し、`OutputDevice` に `#[serde(default, skip_serializing_if = "Option::is_none")] pub network: Option<NetworkOutputConfig>` を追加する。
`target_kind == OutputTargetKind::Network` のときは `network` フィールドを必須とし、検証時に `stream_id` の非空性、同一設定内の `stream_id` 一意性、`exclude_input_ids` が実在する入力 ID を参照していること、サイマルキャスト層定義（`frame_ms`、`rid` の非空と一意性、層別ビットレート範囲、および単調増加性）、ならびに上限値を検査する。
`NetworkOutputConfig` は配信モード `mode`（`Publish`、`MixMinus`、`Whip`）、論理識別子 `stream_id`、除外入力リスト `exclude_input_ids`、コーデック `codec`（`Opus`、`PcmI16`、`PcmF32`）、単層時のビットレート `bitrate_kbps`、サイマルキャスト設定 `simulcast`、および最大購読者数 `max_subscribers` を持つ。

| モード | 用途 | 既定トランスポート | 既定サイマルキャスト構成 | ミックスマイナス除外 |
| --- | --- | --- | --- | --- |
| `Publish` | 配信者手元の OBS、遠隔 `voxid` 受信機、およびモバイル視聴者向けの番組出力（プログラムフィード） | [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) WebRTC/SRTP/TURN または [ADR 0169](0169-network-audio-server-and-remote-sources.md) バイナリ UDP | 有効（固定 3 層: `Low` モノラル `32 kbps`、`Mid` ステレオ `64 kbps`、`High` ステレオ `128 kbps`） | 任意（既定は除外なし） |
| `MixMinus` | 各コラボ参加者への返送フィード（エコーループ防止） | [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) WebRTC/SRTP/TURN | 無効（単層音声 `48 kbps` モノラル、In-Band FEC 有効。必要時にサイマルキャストを有効化可能） | 必須（`exclude_input_ids` またはセッションごとの `self_input_id` 自動除外） |
| `Whip` | WebRTC-HTTP Ingestion Protocol による視聴者向けや外部配信先への番組送出 | HTTPS POST（SDP 交換）＋ WebRTC/SRTP | 無効（単層 `High` `128 kbps` ステレオ。必要時にサイマルキャストを有効化可能） | 任意（既定は除外なし） |

### 3. ハードウェア非依存のドリフトフリーサーバークロック

ヘッドレスサーバーでは物理音声デバイスが存在しないため、`IoClockMode::TimerFallback` を Linux、macOS、および Windows のすべてで長期運用に耐える単調増加 48 kHz クロックとして強化する。
従来の整数ナノ秒周期加算（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1322-L1324)）を廃止し、開始時刻 `start_instant: Instant` と累積処理フレーム数 `total_frames: u64` から絶対期限 `deadline = start_instant + Duration::from_nanos((total_frames as u128 * 1_000_000_000 / sample_rate_hz as u128) as u64)` を算出する方式へ変更する。
これにより、48 kHz かつ `128` フレームのような割り切れない周期でも丸め誤差が蓄積せず、理論上の系統的ドリフトが `0 ppm` になる。

仮想マシンの CPU ストールやスケジューラ遅延が発生した場合、送信パケットの大量バーストとジッタバッファ溢れを防ぐため、有界キャッチアップ規則を適用する。
現在時刻が期限を超過しても、遅延が `catch_up_budget_ticks`（既定 `2` ブロック、例: 128 フレーム時は約 5.33 ms）以内であれば即座に次ブロックを処理して期限へ復帰する。
遅延がその上限を超えた場合は、未処理の過去ブロックを一気に追いつかせず、`skipped_ticks` と `overrun_count` を加算して期限を現在時刻（`now`）へ再基準化する。
あわせて、`IoDriverStats` に `timer_overruns: u64`、`timer_skipped_ticks: u64`、`timer_max_lateness_us: u64`、および `clock_drift_ppm_milli: i32` を追加し、`voxid server status` とリモート制御テレメトリへ公開する。

### 4. 専用非リアルタイム送信スレッド（`voxid-net-tx`）とサイマルキャストファンアウト

オーディオスレッドのゼロヒープ確保とロックフリー性を維持するため、ネットワーク送信、モノラルダウンミックス、および Opus エンコード処理は専用の非リアルタイムスレッド `voxid-net-tx` へ完全に分離する。
`TimerFallback` およびコールバック駆動のオーディオスレッドは、各 `OutputTargetKind::Network` バス用に事前確保された SPSC 出力リング（既存の `SharedRing` 再利用、既定容量は最小 `4096` フレームかつブロック長の `16` 倍以上）へミックス済みステレオフレームを書き込むだけとする。
出力リングが満杯になった場合はブロックせず最古フレームの破棄または上書き計上のみを行い、オーディオスレッドを待たせない。

`voxid-net-tx` は、各バスの出力リングから音声フレームを読み出して `20 ms`（48 kHz で `960` フレーム）の共通エンコードウィンドウへ切り出し、サイマルキャストを前提として 1 バスあたり各層を 1 回だけエンコードした上で、その層を選択中の全サブスクライバーへファンアウト送信する。
`Publish` バスでは既定で以下の固定 3 層（`SimulcastLayer`）を同一の `960` フレームウィンドウから生成し、各パケットに WebRTC 互換の `RID` タグと共通のフレームタイムスタンプを付与する。

| レイヤー（`SimulcastLayer`） | `RID` タグ | チャンネル数 | ビットレート（許容範囲 / 既定値） | Opus 用途と冗長性 | 主な宛先 |
| --- | --- | --- | --- | --- | --- |
| `Low` | `low` | 1（モノラル） | `24..=32 kbps` / 既定 `32 kbps` | `OPUS_APPLICATION_VOIP`、In-Band FEC 有効 | 輻輳回線、音声重視のフォールバック |
| `Mid` | `mid` | 2（ステレオ） | `48..=96 kbps` / 既定 `64 kbps` | `OPUS_APPLICATION_AUDIO`、標準品質 | モバイル端末、一般視聴クライアント |
| `High` | `high` | 2（ステレオ） | `96..=256 kbps` / 既定 `128 kbps` | `OPUS_APPLICATION_AUDIO`、高品質 | 配信者手元の OBS、PC スタジオ受信機 |

`Low` 層のためのステレオからモノラルへのダウンミックスは、オーディオスレッド外（`voxid-net-tx` 内）で `20 ms` ウィンドウごとに 1 回だけ実行する。
また、`Low` 層の許容下限 `24 kbps` は、強い輻輳下でのフォールバックに限り [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) の `voice` プリセット下限（`32 kbps`）を下回って使用できる値とし、既定値は [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) と揃えて `32 kbps` とする。
`MixMinus` 返送バスは各参加者へ個別のバスを持つ構成が多いため、既定では単層音声（モノラル `48 kbps`、`OPUS_APPLICATION_VOIP`、In-Band FEC 有効）でエンコードし、必要な場合のみ `simulcast.enabled = true` で 3 層サイマルキャストを有効化する。
`PcmI16` や `PcmF32` を指定したロスレス録音や同一データセンター向け出力は Opus サイマルキャストの対象外とし、単層の生 PCM フレームを送出する（サーバー側ロスレス録音は同じミックス済みステレオ出力を直接記録し、追加の Opus エンコードを要しない）。

同一の `960` フレームウィンドウと共通タイムスタンプを全 3 層で共有するため、1 つのミックス済みバスから OBS や PC スタジオへの `High` 送信、モバイルや輻輳リスナーへの `Mid` および `Low` 送信、さらに任意のロスレス録音を、購読者ごとの再エンコードなしで同時に実行できる。
あるサブスクライバーがパケット損失や帯域低下により `High` から `Low` へ降格する場合も、`voxid-net-tx` は次の `20 ms` フレーム境界でそのサブスクライバーの配信ポインタだけを `Low` 層へ差し替える。
そのため、層切替に伴う切断、サーバー再起動、およびタイムスタンプ不連続は発生せず、他のサブスクライバーが受信中の `High` 層のビットレートと品質も低下しない。

Opus エンコード（`network-opus` feature、[ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) と共通化）の CPU コストは購読者数 `N`（最大 `64`）ではなくバス数 `M` と有効層数だけで決まり、3 層サイマルキャスト有効の `Publish` バスでは 1 フレームあたり常に 3 回、単層の `MixMinus` バスでは 1 回に抑えられる。
一方、全バス横断のネットワーク総送信帯域予算（`max_total_egress_kbps`）は、各サブスクライバーが現在受信中のペイロードビットレート（サイマルキャスト時は選択層の `bitrate_kbps`、単層時はバスの `bitrate_kbps`）の総和で評価する（プロトコルヘッダのオーバーヘッドは別枠）。
既定上限 `8_192 kbps` は、64 人全員が `High`（`128 kbps`）を受信した場合にちょうど収まり（`64 * 128 = 8_192 kbps`）、混在構成（例: `High` 16 人、`Mid` 32 人、`Low` 16 人で `4_608 kbps`）では十分な余力を持つ。
新規購読または上位層への昇格要求（例: `Low` から `High` への変更）が `max_total_egress_kbps` を超過する場合はその要求のみを拒否し、既存サブスクライバーの層や送信は変更しない。

送出経路はバス設定に応じて [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) の WebRTC/SRTP/TURN（ブラウザや NAT 越え向け）、WHIP、または [ADR 0169](0169-network-audio-server-and-remote-sources.md) の `VXAU` バイナリ UDP（同一データセンターや信頼できる専用回線向け）を選択する。

### 5. ミックスマイナス除外ルーティング

ゲストへのエコーループを構造的に排除するため、ミキサーグラフのバス集計段に厳密な入力除外マスクを導入する。
`NetworkOutputMode::MixMinus` のバスでは、設定された `exclude_input_ids` に含まれる入力、およびゲスト参加セッションに紐づいた `self_input_id` に一致する入力を、当該バスの加算ループから完全に除外する。
除外判定はグラフコンパイル時（またはスロットテーブル更新時）に事前計算した固定長ビットマスク（最大 `MAX_IO_SLOTS` 以上のスロットをカバー）としてオーディオスレッドへ渡すため、処理中のヒープ確保や文字列比較は発生しない。

また、入力チャンネルがポストフェーダーのセンドやグループ（`Dca` や `Link`）を経由してミックスマイナスバスへ回り込む経路も遮断対象とする。
具体的には、除外対象に指定された入力 ID が属する直接ルーティングおよびセンド寄与をともに当該バスの集計前にゼロマスクすることで、ゲインやグループ操作によらず自己返送量を厳密な `0.0`（デジタル無音）に保つ。
一方で、他の参加者の入力音声は通常のパンおよびゲイン処理を経てユニティゲインのまま出力される。

### 6. ノードエディタによるリモート入出力ルーティング

運用者が既存の操作体系のまま「誰の音声をオンエアに載せるか」と「誰へどのミックスを返すか」を制御できるよう、リモート入出力を標準ノードとしてノードエディタへ統合する。
各 `InputSourceKind::Network` のゲストや出演者入力は標準の `Input` ノードとして表示し、各 `OutputTargetKind::Network` の配信や返送バスは標準の `Output` ノードとして表示する。

`Input` ノードの `ON`/`OFF` 状態は、[ADR 0109](0109-sync-device-enabled-between-sidebar-and-node-editor.md) および [ADR 0158](0158-declarative-state-reconciler-architecture.md) に従い、左サイドバーと双方向同期する。
`Input` ノードを `OFF` にしても該当ゲストのネットワークセッションや WebRTC 接続は切断せず、[ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md) の `enable_gain` ランプで滑らかに無音へフェードさせる。
`Output` ノードには、`ON`/`OFF` トグルに加えて、現在のサブスクライバー数バッジ（サイマルキャスト有効時は `Low`/`Mid`/`High` の層別内訳を含む）および `MixMinus` 除外対象サマリを表示する。

運用者によるエッジの接続や切断、およびノードの `ON`/`OFF` 切替は、[ADR 0158](0158-declarative-state-reconciler-architecture.md) の `StateAction` から [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) のバイナリ差分へ変換して WSS 制御プレーン経由で送信し、第 7 節の無停止切替契約で反映する。
`MixMinus` 出力ノードでは自己エコー除外を自動で強制する。
対象ゲスト自身の `Input` ノードが除外対象として紐づいている場合は除外済みインジケータを表示し、さらにその `Input` ノードから当該 `MixMinus` 出力ノードへエッジが接続されている場合は警告インジケータを表示する。

### 7. 認証済み WSS/TLS リモート制御プレーン、リアルタイムリモート GUI 運用、および無停止設定切替

サーバー上の `voxid` を遠隔の `voxid-gui` や `voxid-cli` から安全に操作するため、ローカル `engine.sock` と同じ [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) バイナリフレーム（`LiveCommit`、`Ack`、状態スナップショット）を認証済み WSS/TLS 接続上で運ぶリモート制御エンドポイントを追加する。
エンジニアは `voxid-gui --remote wss://<host>/control --token-env <VAR>` または対話プロンプトによるトークン入力を用いて、Cloudflare Tunnel 配下または直接 TLS 終端されたサーバーへ接続する。
CLI 引数での平文 `--token` 指定は禁止する。
接続認証には Unix の `/dev/urandom` 等で生成した 32 バイトの制御トークンまたは短期 JWT/セッショントークンを用い、[crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs#L168-L177) と同じ定数時間比較（`constant_time_eq`）で検証する。
インターネット越しでの平文制御（`ws://` や無認証公開）は禁止し、TLS 終端は内蔵 TLS 証明書設定または運用者管理のリバースプロキシ（Cloudflare Tunnel を含む）を必須とする。

接続中のリモート GUI へは、波形、`dBTP`/`LUFS` メーター、CPU 使用率、ジッタとオーバーランのテレメトリ、および各バスのサブスクライバー数を、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) が定めるコンパクトなバケット形式でストリーミング配信する。
このテレメトリ送信は上限 `30 fps`（`<= 30 fps`）に間引き、低速回線やクライアント滞留時は古いフレームを破棄して、サーバーの `TimerFallback` クロックおよびオーディオスレッドへバックプレッシャーを絶対にかけない。

フェーダー操作、ミュートやソロ切替、DSP パラメータ変更、およびノードエディタの配線変更は、永続 WSS 接続上で [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) のバイナリ差分（`LiveCommit`）として送信する。
複数エンジニアが同時接続して操作する際のサイレントな上書きを防ぐため、各 `LiveCommit` に `expected_revision` を必須とする楽観的排他制御を行い、リビジョン不一致時は最新状態のスナップショット取得と再適用を要求する競合エラー（`RevisionConflict`）を返す。

ヘッドレスサーバーでは、`config.toml` の更新、構成プロファイル（[ADR 0167](0167-multiple-configuration-profiles.md)）の切替、またはポータブル DSP チェーン（[ADR 0170](0170-portable-dsp-chain-toml-import-export.md)）のインポート時に、音声処理と無関係なネットワークセッションを一切停止させてはならない。
そのため、`commit_config_on_runtime` にヘッドレス無停止ポリシー（`server_zero_downtime`）を導入し、次の 4 経路を強制する。

- **ライブパラメータ変更**:
  [ADR 0158](0158-declarative-state-reconciler-architecture.md) の `EngineReconciler::diff` が `LiveCommands` を返した場合、クリックレスランプ付きでコマンドのみを送信し、`SwapCompiledGraph` もストリーム再構築も行わない。
- **グラフおよび DSP 構造変更**:
  ノード追加、プロファイル切替、または DSP チェーン差し替え（[ADR 0170](0170-portable-dsp-chain-toml-import-export.md)）など `Structural` 変更のうち `sample_rate` や `buffer_frames` が不変のものは、サーバーの `TimerFallback` クロックおよび全サブスクライバーソケットを維持したまま、`EngineCommand::SwapCompiledGraph` と出力クロスフェード（既定 `30.0` ms、[ADR 0161](0161-obs-websocket-scene-preset-switching.md) 準拠）で原子的に切り替える。
  この切替中も `voxid-net-tx` のパケット送出は継続し、パケット欠落と無音ギャップを発生させない。
- **単一ネットワークスロットの動的追加と削除**:
  単一の `InputSourceKind::Network` または `OutputTargetKind::Network` スロットのみを追加、更新、または削除する場合は、無関係な `voxid-net-rx`、`voxid-net-tx`、WebRTC、および TURN セッションを再起動せず、スロットテーブルのみを動的に更新する。
- **失敗時の原子的ロールバック**:
  設定検証、グラフコンパイル、またはスロット更新のいずれかが失敗した場合、現在稼働中のグラフ、クロック、および全ネットワークセッションを変更せずに維持し、エラー応答だけを返す。

なお、`sample_rate` や `buffer_frames` 自体の変更はサーバークロックの周期再構成を伴うため、ヘッドレス無停止モード下では既定で拒否し、明示的なメンテナンス再起動（`--allow-clock-restart` または `voxid server restart`）を要求する。

### 8. セキュリティとリソース境界

`v1.0.0-rc.3` の対象は単一テナントまたは単一事務所ルームとし、無制限な資源消費と不正侵入を防ぐため以下の上限を必須とする。

- **購読者数と総帯域予算**:
  1 バスあたりの最大サブスクライバー数 `max_subscribers` は既定 `16`、ハード上限 `64` とする。
  サーバー全体の総送信ビットレート上限 `max_total_egress_kbps`（既定 `8192` kbps、ハード上限 `65536` kbps）は、各サブスクライバーが選択中のサイマルキャスト層のペイロードビットレート総和で評価し、超過する新規購読や上位層への昇格要求は既存購読者に影響せず拒否する。
  低帯域または損失発生時のサブスクライバー降格は当人の選択層のみを `Low` へ切り替え、他のサブスクライバーの `High` 受信を引き下げない。
- **認証とレート制限**:
  制御 WSS 接続およびすべてのサブスクライバー参加要求（`Publish`、`MixMinus`、`Whip` を含む）でトークン認証を必須とし、空トークンや平文リモート制御の設定は起動検証で拒否する。
  送信元 IP ごとの制御接続試行レート、購読参加レート、および `LiveCommit` 要求レートに上限を課し、認証失敗の連続時は一時バックオフを適用する。
- **ログと秘密情報保護**:
  制御トークンおよび WHIP ベアラートークンは環境変数名またはファイルパスで受け取り、CLI 引数、設定ファイル本文、および通常ログに平文値を残さない。
  サブスクライバーの生 IPv4/IPv6 アドレスは [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) と同様に通常 UI と既定ログへ出力しない。

## 実装しないこと

- マルチテナント SaaS 向けの課金、アカウント管理、組織別アイソレーション、および請求メーター。
- 複数サーバー間での水平オートスケール、分散ステート同期、および自動フェイルオーバークラスター。
- 映像（カメラ、画面共有、OBS 映像ストリーム）のミキシングおよび配信。
- インターネット越しでの平文リモート制御（無認証または非 TLS の WSS/HTTP 公開）。
- オーディオハードウェアを持たないサーバーでの物理デバイス強制要求や PipeWire の必須化。
- `TimerFallback` の `sample_rate` / `buffer_frames` を無停止で動的に変更すること（明示的メンテナンス再起動のみ許可）。
- オーディオスレッド側でのソケット I/O、Opus エンコード、TLS 処理、ブロッキングロック、および動的メモリ確保。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に追加する型と定数を以下に示す。

```rust
pub const DEFAULT_MAX_BUS_SUBSCRIBERS: usize = 16;
pub const HARD_MAX_BUS_SUBSCRIBERS: usize = 64;
pub const DEFAULT_MAX_TOTAL_EGRESS_KBPS: u32 = 8_192;
pub const HARD_MAX_TOTAL_EGRESS_KBPS: u32 = 65_536;
pub const DEFAULT_TIMER_CATCH_UP_BUDGET_TICKS: u32 = 2;
pub const DEFAULT_SERVER_CROSSFADE_MS: f32 = 30.0;
pub const SIMULCAST_FRAME_MS: u16 = 20;
pub const SIMULCAST_FRAME_SAMPLES_48K: usize = 960;
pub const DEFAULT_SIMULCAST_LOW_KBPS: u16 = 32;
pub const DEFAULT_SIMULCAST_MID_KBPS: u16 = 64;
pub const DEFAULT_SIMULCAST_HIGH_KBPS: u16 = 128;
pub const DEFAULT_MIX_MINUS_VOICE_KBPS: u16 = 48;

/// Added variant on `OutputTargetKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputTargetKind {
    #[default]
    Virtual,
    PhysicalDevice,
    Network,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkOutputMode {
    Publish,
    MixMinus,
    Whip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkOutputCodec {
    #[default]
    Opus,
    PcmI16,
    PcmF32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SimulcastLayer {
    Low,
    Mid,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimulcastTierConfig {
    pub layer: SimulcastLayer,
    /// WebRTC simulcast-compatible RTP Stream Identifier (`"low"`, `"mid"`, `"high"`).
    pub rid: String,
    /// `1` (mono) for `Low`, `2` (stereo) for `Mid` and `High` by default.
    pub channels: u8,
    /// Target Opus bitrate in kbps (`Low`: `24..=32`, `Mid`: `48..=96`, `High`: `96..=256`).
    pub bitrate_kbps: u16,
    /// Enable Opus In-Band FEC (`LBRR`) on this tier (default `true` for `Low`).
    pub in_band_fec: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimulcastConfig {
    /// Default `true` for `Publish`; default `false` (single-tier `48 kbps` voice) for `MixMinus`.
    pub enabled: bool,
    /// Shared frame duration in ms (must be `SIMULCAST_FRAME_MS` = `20` ms / `960` samples at 48 kHz).
    #[serde(default = "default_simulcast_frame_ms")]
    pub frame_ms: u16,
    /// Ordered tiers (`Low`, `Mid`, `High`). Must be empty when `enabled == false`.
    #[serde(default)]
    pub tiers: Vec<SimulcastTierConfig>,
}

/// Per-output configuration when `target_kind == OutputTargetKind::Network`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkOutputConfig {
    pub mode: NetworkOutputMode,
    /// Unique logical stream identifier used for routing and subscriber join.
    pub stream_id: String,
    /// Input IDs excluded from this bus (mandatory non-empty or auto `self_input_id` in `MixMinus`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_input_ids: Vec<String>,
    #[serde(default)]
    pub codec: NetworkOutputCodec,
    /// Target encoded bitrate in kbps (`16..=512` for `Opus`) used when `simulcast.enabled == false`.
    /// Ignored for encoding when `simulcast.enabled == true` (per-tier bitrates apply instead).
    #[serde(default = "default_network_output_bitrate_kbps")]
    pub bitrate_kbps: u16,
    /// Opus simulcast configuration. `None` resolves per `mode`:
    /// enabled 3-tier `Low/Mid/High` for `Publish`, disabled single-tier for `MixMinus`/`Whip`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulcast: Option<SimulcastConfig>,
    /// Maximum concurrent subscribers on this bus (`1..=HARD_MAX_BUS_SUBSCRIBERS`).
    #[serde(default = "default_max_bus_subscribers")]
    pub max_subscribers: usize,
    /// Optional WHIP ingest URL (required when `mode == NetworkOutputMode::Whip`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whip_endpoint_url: Option<String>,
    /// Environment variable holding the WHIP bearer token (never stored inline).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whip_token_env: Option<String>,
}

/// Root `[headless_server]` configuration stored in `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeadlessServerConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Require WSS/TLS control plane; plaintext non-loopback control is always rejected.
    #[serde(default = "default_true")]
    pub control_wss_enabled: bool,
    #[serde(default = "default_control_bind_addr")]
    pub control_bind_addr: String,
    #[serde(default = "default_control_port")]
    pub control_port: u16,
    /// Optional when TLS is terminated upstream (for example Cloudflare Tunnel).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_cert_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_key_path: Option<String>,
    /// Set to `true` only when a trusted TLS terminator (for example `cloudflared`) fronts loopback.
    #[serde(default)]
    pub behind_tls_proxy: bool,
    /// Environment variable holding the 32-byte control authentication token.
    pub control_token_env: String,
    /// Global outbound bitrate budget across all network output buses.
    #[serde(default = "default_max_total_egress_kbps")]
    pub max_total_egress_kbps: u32,
    /// Maximum overdue timer ticks caught up before re-baselining to `now`.
    #[serde(default = "default_timer_catch_up_budget_ticks")]
    pub timer_catch_up_budget_ticks: u32,
    /// Crossfade duration on structural graph swaps (default `30.0` ms per ADR 0161).
    #[serde(default = "default_server_crossfade_ms")]
    pub swap_crossfade_ms: f32,
}
```

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L148-L155) の `IoDriverStats` に追加するテレメトリフィールドを以下に示す。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoDriverStats {
    pub callbacks_processed: u64,
    pub input_xruns: u64,
    pub output_xruns: u64,
    pub faulted_slots: u32,
    pub clock_mode: IoClockMode,
    pub latency_metrics: DeviceLatencyMetrics,
    /// Count of timer loop ticks that missed their absolute monotonic deadline.
    pub timer_overruns: u64,
    /// Count of timer ticks skipped due to bounded catch-up after CPU stalls.
    pub timer_skipped_ticks: u64,
    /// Maximum observed timer tick lateness in microseconds.
    pub timer_max_lateness_us: u64,
    /// Estimated clock drift relative to nominal 48 kHz in milli-ppm (1000 = 1 ppm).
    pub clock_drift_ppm_milli: i32,
}
```

## CLI の呼び出しとヘルプ

[ADR 0169](0169-network-audio-server-and-remote-sources.md) の `voxid server` に加え、ヘッドレスサーバーの起動、配信バス一覧、購読管理、およびリモート制御接続用のサブコマンドを拡張する。

```text
voxid run --foreground --headless [--config <PATH>]
voxid server outputs [--json]
voxid server subscribers [--stream <STREAM_ID>] [--json]
voxid server kick-subscriber <SUBSCRIBER_ID>
voxid server status [--json]
voxid remote connect --url <WSS_URL> --token-env <VAR>
voxid-gui --remote <WSS_URL> --token-env <VAR>
voxid remote profile switch <PROFILE_ID> --url <WSS_URL> --token-env <VAR>
voxid remote status --url <WSS_URL> --token-env <VAR> [--json]
```

実行例を以下に示す。

```sh
$ VOXID_CONTROL_TOKEN="<token>" voxid run --foreground --headless --config /etc/voxid/server.toml
$ voxid server outputs --json
$ voxid server subscribers --stream guest-a-return
$ VOXID_CONTROL_TOKEN="<token>" voxid remote profile switch live-collab --url wss://studio.example.com/control --token-env VOXID_CONTROL_TOKEN
$ VOXID_CONTROL_TOKEN="<token>" voxid remote status --url wss://studio.example.com/control --token-env VOXID_CONTROL_TOKEN
$ VOXID_CONTROL_TOKEN="<token>" voxid-gui --remote wss://studio.example.com/control --token-env VOXID_CONTROL_TOKEN
```

`voxid remote --help` が表示する文面を以下に示す。

```text
Control a remote headless voxid server over authenticated WSS/TLS

Usage: voxid remote <COMMAND>

Commands:
  connect  Attach an interactive control session using ADR 0166 binary framing
  profile  Switch or inspect configuration profiles on the remote server
  status   Show remote clock drift, timer overruns, active buses, and egress bitrate
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid server outputs --help` が表示する文面を以下に示す。

```text
List configured network output buses, modes, simulcast tiers, mix-minus exclusions, and subscriber counts

Usage: voxid server outputs [OPTIONS]

Options:
      --json  Emit machine-readable JSON output
  -h, --help  Print help
```

## 不変条件

- `I1`: `OutputDevice` が `target_kind == OutputTargetKind::Network` の場合、`network` 設定は必須であり、`stream_id` は設定内で一意かつ非空、`max_subscribers` は `1..=64`（既定 `16`）、サーバー総送信ビットレート上限 `max_total_egress_kbps` は `1..=65536`（既定 `8192`）のみ受理され、`simulcast` が有効（`Publish` の `None` を含む）なときは `codec == Opus`、`frame_ms == 20`、`Low`/`Mid`/`High` の重複しない 3 層定義、非空かつ一意な `rid`、`channels`（`1` または `2`）、層別ビットレート範囲（`Low: 24..=32`、`Mid: 48..=96`、`High: 96..=256`）、および `Low <= Mid <= High` のみが受理され、`simulcast.enabled == false` のときは `tiers` が空であることのみ受理され、範囲外は検証エラーとして拒否される。
- `I2`: ヘッドレス `TimerFallback` クロックは `start_instant` と累積フレーム数 `total_frames` からの絶対期限で 48 kHz ティックを進め、整数ナノ秒丸め誤差による系統的ドリフトを持たず、期限超過が `timer_catch_up_budget_ticks` を超えた場合は連続バースト実行せず `timer_overruns` と `timer_skipped_ticks` を加算して `now` へ再基準化する。
- `I3`: `OutputTargetKind::Network` バスへの音声供給は事前確保されたロックフリー SPSC リングのみを介して行われ、オーディオスレッド側のヒープ確保およびブロック待ちは 0 回であり、`voxid-net-tx` は `20 ms`（`960` フレーム）ウィンドウごとに有効な各層を 1 回だけエンコード（3 層サイマルキャスト有効な `Publish` バスでは 3 回、単層 `MixMinus` バスでは 1 回）し、全サブスクライバー `N` 人に対して再エンコードなしでパケットをファンアウトする。
- `I4`: `NetworkOutputMode::MixMinus` の出力バスでは、`exclude_input_ids` およびセッションの `self_input_id` に該当する入力（直接経路、センド、およびグループ経由の寄与を含む）の出力寄与が厳密に `0.0`（デジタル無音）となり、除外されていない他の入力はユニティゲインのまま出力される。
- `I5`: リモート制御プレーンは非ループバックでの平文通信（`ws://`）、CLI 平文 `--token` 引数、および空トークンを常に拒否し、制御トークン検証に定数時間比較、`LiveCommit` に `expected_revision` 楽観的排他制御を用い、テレメトリ配信（`<= 30 fps`）は低速回線時に古いフレームを破棄してサーバークロックをブロックせず、購読上限 `max_subscribers` または各サブスクライバー選択層の総和で評価する総帯域予算 `max_total_egress_kbps` を超える新規購読や上位層への昇格要求を既存セッションに影響せず拒否する。
- `I6`: `sample_rate` および `buffer_frames` が不変である `config.toml` 更新、プロファイル切替（[ADR 0167](0167-multiple-configuration-profiles.md)）、DSP チェーン差し替え（[ADR 0170](0170-portable-dsp-chain-toml-import-export.md)）、および単一ネットワークスロットの追加や削除の間、`TimerFallback` クロックおよび無関係な全アクティブネットワークセッション（`voxid-net-rx`、`voxid-net-tx`、WebRTC、TURN）は停止または切断せず、構造変更時は既定 `30.0` ms クロスフェード付きの `SwapCompiledGraph` でパケット欠落と無音ギャップなしに切り替わり、検証または適用失敗時は稼働状態を変えずに原子的ロールバックされる。
- `I7`: サイマルキャストが有効な出力バスでは、単一の `20 ms`（`960` フレーム）ミックス済みウィンドウから全 3 層（`Low`、`Mid`、`High`）が同一タイムスタンプと WebRTC 互換の固有 `RID` タグ付きで有効な Opus フレームとして生成され、サブスクライバー個別のレイヤー切替（損失発生時の `High` から `Low` への降格を含む）は次のフレーム境界で切断やタイムスタンプ不連続なしに行われ、他のサブスクライバーが受信中のレイヤーおよび品質に影響しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `target_kind = Network` かつ `network = None`、または空/重複 `stream_id` | 検証エラーとして拒否される | `I1` |
| `max_subscribers = 0` または `65`（上限超過） | 検証エラーとして拒否される（`1` と `64` は受理） | `I1` |
| `simulcast.enabled = true` で `frame_ms != 20`、`codec != Opus`、重複 `rid`、または範囲外ビットレート（`Low = 23`/`33`、`High = 257`） | 検証エラーとして拒否される（`frame_ms = 20`、`Low = 24`/`32`、`Mid = 48`/`96`、`High = 96`/`256` は受理） | `I1` |
| 128 フレーム周期（48 kHz）で 10 秒相当の仮想ティック進行 | 累積期限の丸め誤差が 1 ns 以内に収まり、系統的 +250 ppm ドリフトが発生しない | `I2` |
| CPU ストール模擬で期限を `timer_catch_up_budget_ticks + 5` ティック超過 | バースト連打せず `timer_overruns >= 1` かつ `timer_skipped_ticks >= 5` が記録され再基準化される | `I2` |
| 3 層サイマルキャスト有効の `Publish` バスにサブスクライバー `1` 人、`16` 人、`64` 人が購読 | バスあたりエンコーダ呼び出し回数は常に `20 ms` フレームにつき 3 回（各層 1 回）、単層 `MixMinus` バスでは 1 回であり、オーディオスレッド確保は 0 回 | `I3` |
| 同一 `Publish` バスから `Low`、`Mid`、`High` の 3 層を同時エンコード | 3 層すべてが有効な Opus フレームかつ同一の `20 ms`（`960` フレーム）タイムスタンプと固有 `rid`（`low`/`mid`/`high`）で出力される | `I3, I7` |
| 模擬パケット損失でサブスクライバー A を `High` から `Low` へ降格（サブスクライバー B は `High` を維持） | A はフレーム境界で切断 0 件かつタイムスタンプ連続のまま `Low` へ切り替わり、B の `High` 受信ビットレート、タイムスタンプ、および接続は変化しない | `I7` |
| `Publish` バスへの `65` 人目の購読要求 | 上限超過で拒否され、既存 `64` 人の送信は継続する | `I1, I5` |
| ゲスト A の入力へ 1 kHz 正弦波テストトーンを注入（B の入力は無音） | ゲスト A 向け `MixMinus` 出力は全サンプル `0.0`、ゲスト B 向け `MixMinus` 出力はユニティゲインで到達する | `I4` |
| ゲスト A がグループやセンド経由で `MixMinus` バスへ接続されている状態でのトーン注入 | グループやセンド経由の回り込みも含め、ゲスト A 向け `MixMinus` 出力は全サンプル `0.0` | `I4` |
| 非ループバック宛の `control_wss_enabled = false`（`behind_tls_proxy = false`）または空トークン | 起動検証で拒否される | `I5` |
| `max_total_egress_kbps`（例: 既定 `8192` kbps 到達済み）を超過させる新規購読または `Low` から `High` への昇格要求 | 要求のみ拒否され、既存サブスクライバーの選択層と配信は維持される | `I5` |
| 配信中に `LiveCommands` ゲイン変更、プロファイル切替、DSP チェーン差し替えを実行 | `TimerFallback` と全購読接続が維持され、送出パケット欠落 0 件かつ無音ギャップ 0 フレームで切り替わる | `I6` |
| 配信中に不正なプロファイル（存在しない `exclude_input_ids` や非有限ゲイン）を適用 | 適用エラーが返り、稼働中のグラフと全サブスクライバー送信が中断せず継続する | `I6` |
| 2 人のエンジニアが同一 `expected_revision` から同時に `LiveCommit` を送信 | 先着 1 件のみ適用されてリビジョンが進み、後着は競合エラーで拒否されサイレント上書きが起きない | `I5` |
| リモート GUI の受信速度を極端に制限した状態での連続テレメトリ配信 | 古いバケットが破棄されて `<= 30 fps` に維持され、サーバーの `TimerFallback` クロックと音声送信が遅延しない | `I5` |
| ノードエディタでリモートゲスト `Input` ノードを `OFF` に切替 | [ADR 0156](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md) の `enable_gain` ランプで滑らかに無音化し、ゲストのセッション接続は維持される | `I4, I6` |

## 受けいれ条件

- `A1`（設定検証とヘッドレスクロック）: `OutputTargetKind::Network` と `SimulcastConfig` の検証境界、物理デバイスも PipeWire もない環境での `TimerFallback` 起動、絶対期限計算による丸めドリフト解消、および CPU ストール模擬時の有界キャッチアップとテレメトリ記録が自動テストで確認されること。
- `A2`（サイマルキャストファンアウト送信とゼロ確保リアルタイム性）: `voxid-net-tx` が `20 ms`（`960` フレーム）ウィンドウごとに `Publish` バスで `Low`、`Mid`、`High` の 3 層（単層 `MixMinus` バスでは 1 層）を 1 回ずつエンコードして同一タイムスタンプと `RID` タグ付きで複数サブスクライバー（境界 64 人を含む）へ複製送信し、損失発生時の個別降格が他のサブスクライバーへ影響しないこと、およびオーディオスレッド側の出力リング書き込みでヒープ確保が 0 回であることが自動テストで確認されること。
- `A3`（ミックスマイナス完全除外）: テストトーン注入テストにより、ゲスト A の音声が直接経路、センド、およびグループ経由を含めてゲスト A 向けミックスマイナス出力で厳密に `0.0` となり、ゲスト B 向け出力ではユニティゲインで到達することが自動テストで確認されること。
- `A4`（リモート制御セキュリティ、排他制御、および帯域境界）: 認証済み WSS/TLS 強制、平文 `--token` 引数および平文リモート制御の拒否、定数時間トークン比較、複数オペレーターによる `expected_revision` 競合検出、テレメトリ `<= 30 fps` 間引きと古いフレーム破棄によるクロック非ブロッキング、`max_subscribers` 上限、および選択層総和に基づく `max_total_egress_kbps` 予算保護（超過する新規購読と昇格の拒否）が自動テストで確認されること。
- `A5`（無停止設定とプロファイル切替）: 模擬サブスクライバーへ連続送信中に、ライブパラメータ変更、プロファイル切替（[ADR 0167](0167-multiple-configuration-profiles.md)）、DSP チェーン差し替え（[ADR 0170](0170-portable-dsp-chain-toml-import-export.md)）、単一ネットワークスロットの追加と削除、および不正設定のロールバックを実行しても、クロック停止 0 回、購読者切断 0 件、パケット欠落 0 件、かつ無音ギャップ 0 フレームであることが自動テストで確認されること。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0172_i<番号>_<内容>` および `adr0172_a<番号>_<内容>` とする。

- `crates/voxid/tests/adr0172_network_output_config.rs`（新規単体テスト）:
  - `adr0172_i1_a1_network_output_bounds_and_uniqueness`: `network = None`、空/重複 `stream_id`、存在しない `exclude_input_ids`、`simulcast` 層定義（`frame_ms`、`codec`、重複 `rid`、`Low` `23/24/32/33`、`Mid` `47/48/96/97`、`High` `95/96/256/257`、単調増加性）、`max_subscribers`（`0`/`1`/`64`/`65`）、および `max_total_egress_kbps` 境界を検証する。
  - `adr0172_i5_a4_rejects_plaintext_remote_control_and_empty_token`: 非ループバック平文制御（`control_wss_enabled = false` かつ `behind_tls_proxy = false`）と空トークンの起動拒否、および定数時間比較を検証する。
- `crates/voxid/tests/adr0172_timer_clock.rs`（新規クロック検証テスト）:
  - `adr0172_i2_a1_rational_deadline_has_zero_rounding_drift`: 48 kHz かつ 128 フレーム周期の長時間シミュレーションで整数ナノ秒切り捨てによる +250 ppm ドリフトが起きないことを検証する。
  - `adr0172_i2_a1_bounded_catch_up_and_overrun_telemetry`: 模擬クロック進行で `timer_catch_up_budget_ticks` を超えるストールを与え、バーストせず `timer_overruns`、`timer_skipped_ticks`、および `timer_max_lateness_us` が記録されることを検証する。
- `crates/voxid/tests/adr0172_mix_minus_and_fanout.rs`（新規ミキシングと送信結合テスト）:
  - `adr0172_i4_a3_mix_minus_excludes_self_tone_unity_to_peer`: ゲスト A 入力への 1 kHz テストトーン注入で、ゲスト A 向け `MixMinus` 出力が厳密に `0.0`（全サンプル一致）、ゲスト B 向け出力がユニティゲインで到達すること、およびグループとセンド経由の回り込みも遮断されることを検証する。
  - `adr0172_i3_a2_per_bus_tier_encode_fanout_and_zero_alloc_rt`: 3 層サイマルキャスト有効な `Publish` バスに `1`、`16`、および `64` サブスクライバーを接続した状態でエンコード回数が `20 ms` フレームあたり 3 回（単層 `MixMinus` では 1 回）であること、および `CountingAllocator` でオーディオスレッド側確保が 0 回であることを検証する。
  - `adr0172_i7_a2_simulcast_layer_switch_and_isolation`: 単一のミックス済み `Publish` バスから生成された `Low`、`Mid`、`High` の 3 層すべてが有効な Opus フレームかつ同一タイムスタンプと固有 `RID` で出力されること、および模擬パケット損失でサブスクライバー A を `High` から `Low` へ降格してもサブスクライバー B の `High` 受信に影響せず、切断 0 件かつフレームタイムスタンプ連続で切り替わることを検証する。
  - `adr0172_i5_a4_subscriber_and_egress_budget_caps`: `65` 人目の購読拒否、選択層総和に基づく `max_total_egress_kbps` 超過時の新規参加および上位層昇格の拒否（`64 * 128 = 8192` kbps 境界を含む）、および既存購読の継続を検証する。
  - `adr0172_i5_a4_wss_optimistic_concurrency_and_telemetry_drop`: 同時 `LiveCommit` の `expected_revision` 競合拒否と、低速リモート GUI に対する `<= 30 fps` 間引きおよび古いバケット破棄時にサーバークロックが遅延しないことを検証する。
- `crates/voxid/tests/adr0172_zero_downtime_switch.rs`（新規無停止切替結合テスト）:
  - `adr0172_i6_a5_continuous_tx_across_live_profile_and_dsp_swap`: 連続送信中のヘッドレスエンジンに対して `LiveCommands` 変更、プロファイル切替（`SwapCompiledGraph` + `30.0` ms クロスフェード）、DSP チェーン差し替え、単一ネットワークスロット追加削除、および不正設定のロールバックを順次実行し、切断 0 件、パケット欠落 0 件、かつ無音ギャップ 0 フレームであることを検証する。
  - `adr0172_i4_i6_node_editor_remote_toggle_keeps_session`: ノードエディタでリモート `Input` ノードを `OFF` にしても `enable_gain` ランプで滑らかに無音化するだけでセッションが切断されないこと、および `Output` ノードの購読者数バッジと `MixMinus` 除外サマリが同期することを検証する。
- 手動確認（実機 VPS および外部連携）:
  - サウンドカードおよび PipeWire を導入していない Linux VPS 上で `voxid run --foreground --headless` を起動し、Cloudflare Tunnel 配下の WSS リモート制御と外部 TURN サーバー越しの 2 ゲスト `MixMinus` 通話および WHIP/OBS 受信を確認する。

## トレードオフ

- **サイマルキャスト固定 3 層エンコード vs 単層配信と購読者別個別エンコード**:
  `Publish` バスで `Low`、`Mid`、`High` の 3 層を常時 1 回ずつエンコードすると、単層配信に比べてバスあたりの固定 CPU 負荷は増え（1 バスあたり 3 エンコーダ、接続人数 1 人でも 3 層を処理）、ビットレート適応も 3 段階の離散値にとどまる。
  しかし、購読者ごとの個別エンコードを避けて CPU 負荷を接続人数に対して定数に抑えつつ、1 人の低帯域リスナーの輻輳が他の OBS やスタジオ受信機の `High` 品質を落とさない隔離を最初から満たすため、固定 3 層サイマルキャストを前提とする。
  一方で、各ゲストへ個別のバスを持つ `MixMinus` 返送フィードでは、既定を単層音声（`48 kbps`、In-Band FEC 有効）としてゲスト数分の CPU 増大を抑え、必要な場合のみサイマルキャストを有効化する。
- **有界キャッチアップ vs 厳密な累積再生**:
  CPU ストール時に未処理ティックを破棄して `now` へ再基準化すると、その瞬間に短い音声飛びが起きうる。
  しかし、過去ティックを高速連打すると受信側ジッタバッファの溢れや下流 OBS の破綻を引き起こすため、ヘッドレス配信ではバースト防止を優先する。
- **無停止切替の実装複雑度**:
  `commit_config_on_runtime` で `Structural` 変更時も `TimerFallback` とネットワークセッションを維持するには、`io_driver` 側のスロットテーブル動的更新と `SwapCompiledGraph` クロスフェードの整合が必要になる。
  それでも、生放送中のプロファイル切替やゲスト入退室で全参加者の通話が切れる事故を防ぐことは、ヘッドレス事務所サーバーの必須条件である。
- **Cloudflare Tunnel の利用範囲**:
  運用者が Cloudflare Tunnel を使えば、制御 WSS と HTTPS 招待ページをポート開放なしで安全に公開できる。
  一方で、メディアプレーンの UDP/SRTP は別経路（公開 UDP または TURN）が引き続き必要となるため、運用手順に双方の役割を明記する。

## 参考文献

- [ADR 0109: 左サイドバーとノードエディタの入出力デバイス ON/OFF 状態の双方向同期](0109-sync-device-enabled-between-sidebar-and-node-editor.md)
- [ADR 0156: CompiledNode のクリックレスランプとバイパス統一、BinauralPanner 状態リセット、および Bridge/IPC 状態同期の修正](0156-fix-compiled-node-ramping-binaural-reset-and-ipc-sync.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [ADR 0161: OBS WebSocket v5 連携によるシーン連動プリセット切替](0161-obs-websocket-scene-preset-switching.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0166: バイナリ IPC フレーミングと差分ライブコミットの導入](0166-binary-ipc-and-live-diff-commit.md)
- [ADR 0167: 複数の構成プロファイル管理と宣言的切替](0167-multiple-configuration-profiles.md)
- [ADR 0169: ネットワーク音声受信サーバーとリモート入力ソース](0169-network-audio-server-and-remote-sources.md)
- [ADR 0170: ハードウェア非依存のポータブル DSP チェーン TOML インポートとエクスポート](0170-portable-dsp-chain-toml-import-export.md)
- [ADR 0171: ゼロコンフィグ WAN コラボ配信（Opus FEC、適応型ジッタバッファ、および voxid-relay）](0171-wan-collab-opus-fec-and-zero-config-traversal.md)
- [RFC 9725: WebRTC-HTTP Ingestion Protocol (WHIP)](https://datatracker.ietf.org/doc/html/rfc9725)
