# ADR 0171: ゼロコンフィグ WAN コラボ配信（Opus FEC、適応型ジッタバッファ、および voxid-relay）

Status: superseded-pending {"changes":[{"part":"Opus complexity 既定値 5 と WanResilient プロファイル統合","by":["docs/adr/0177-network-audio-low-latency-opus-default.md"],"kind":"supplement"}],"depends":["docs/adr/0169-network-audio-server-and-remote-sources.md"]}

## 文脈

[ADR 0169](0169-network-audio-server-and-remote-sources.md) では、LAN 内の別 PC やネイティブアプリから低遅延で音声を受信する第 1 段階の設計（`InputSourceKind::Network`、専用受信スレッド `voxid-net-rx`、ペアリングトークン認証、および `CaptureProducer` 経由の ASRC 統合）を定めた。
一方で、インターネット越しに複数地点でコラボ配信を行う第 2 段階では、LAN とは異なる回線品質とネットワーク制約へ対応する必要がある。

配信者やコラボ相手は、NAT、ポート開放、および CG-NAT の仕組みを知らず、Tailscale や WireGuard といった VPN の導入手順も踏めない。
そのため、WAN コラボ配信は、Discord や VDO.Ninja と同様にワンクリックで発行した招待 URL または短いルームコードを共有するだけでつながるゼロコンフィグ設計でなければならない。

加えて、[ADR 0169](0169-network-audio-server-and-remote-sources.md) で課題として挙げたとおり、iOS Safari を含むモバイルブラウザは安全でない HTTP の LAN IP オリジン上で `getUserMedia()` を拒否し、生 UDP ソケットを利用できない。
本 ADR は、Opus コーデックの In-Band FEC、適応型動的ジッタバッファ、WebRTC 互換の NAT 越えトランスポート、および軽量リレーサーバー `voxid-relay` を組み合わせ、アプリ未導入の PC ブラウザや iPhone からも安全に参加できるゼロコンフィグ WAN コラボ基盤を定める。

また、セルフホスト可能な単一バイナリの `voxid-relay` は、VTuber 事務所や配信コミュニティによる統一運用に適しており、[ADR 0170](0170-portable-dsp-chain-toml-import-export.md) が定めるポータブル DSP チェーンプリセット配布と組み合わせることで、音声処理設定と遠隔コラボ環境の両方を自社管理下で運用できる。

## 調査した事項

本リポジトリのベースコミット `3879a4a13d4978a15438576c82497af59adccd8c`（提案 worktree `.worktrees/adr-proposals` の HEAD）と関連仕様を調査し、以下の事実を確認した。

- **ワークスペース構成と依存関係**:
  [Cargo.toml](../../Cargo.toml#L1-L25) のワークスペースメンバーは `voxid`、`voxid-cli`、`voxid-gui`、`voxid-hal-driver`、`voxid-pipewire` の 5 クレートであり、`voxid-relay` クレートは存在しない。
  同ファイルの依存には、Opus、WebRTC、ICE、STUN/TURN、DTLS-SRTP、SFrame、および HTTPS サーバーのクレートはいずれも含まれていない。
- **入力ソース種別とロードマップ**:
  [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1134-L1145) の `InputSourceKind` は 7 バリアントを持ち、`InputSourceKind::Network` は提案中の [ADR 0169](0169-network-audio-server-and-remote-sources.md) で追加される。
  [docs/roadmap.md](../../docs/roadmap.md#L31-L36) の `v1.0.0-rc.3` の節は、現時点では 3D 波形パネルの項目のみを記載している。
- **既存のキャプチャブリッジと ASRC**:
  [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L21-L27) は `MAX_CAPTURE_SLOTS = 32`、`MAX_CAPTURE_FRAMES = 4096`、および `DEFAULT_MAX_TARGET_FILL_FRAMES = 256`（48 kHz で約 5.33 ms）を定義している。
  同ファイルの `AsrcConfig`（[37-57 行目](../../crates/voxid/src/capture.rs#L37-L57)）は `max_rate_adjust = 0.0005`（±500 ppm、[123 行目](../../crates/voxid/src/capture.rs#L123)）を既定値とし、`CaptureProducer::push_stereo_frames`（[287-305 行目](../../crates/voxid/src/capture.rs#L287-L305)）がプロデューサ側で非ブロッキングかつヒープ確保なしのリサンプリングを行う。
  [crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L135-L157) の `SharedRing` は `available_frames` と `discard_frames` を提供する。
- **既存の乱数トークン生成と定数時間比較**:
  [crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs#L136-L177) の `generate_random_token` は Unix で `/dev/urandom` から 32 バイトを読み出し、`constant_time_eq` は長さ一致を確認した上で定数時間比較を行う。
- **関連提案 ADR の接続点**:
  [ADR 0169](0169-network-audio-server-and-remote-sources.md) は `FLAG_CODEC_OPUS = 2`、オプション feature `network-opus` の拡張点、専用非リアルタイムスレッド `voxid-net-rx`、および `voxid server` サブコマンド群を定義している。
  [ADR 0170](0170-portable-dsp-chain-toml-import-export.md) は VTuber 事務所やコミュニティ向けに、機密情報やデバイス UID を除いたポータブル DSP チェーン TOML 形式を定義している。
- **外部規格の確認結果**:
  RFC 6716 Section 4.2.5 では、Opus の In-Band FEC は SILK レイヤの低ビットレート冗長フレーム（LBRR）として 10 ms、20 ms、40 ms、または 60 ms のフレームサイズで動作し、CELT のみで動作するフレームは LBRR を持たない。
  RFC 9605 はリアルタイムメディア向けの軽量エンドツーエンド暗号化（SFrame）を定義している。

なお、日本国内の主要 ISP における CG-NAT および Symmetric NAT からの TURN フォールバック発生率、iOS Safari 各バージョンでの Screen Wake Lock API とバックグラウンド停止の実挙動、公式マネージドリレー運用時の実トラフィック単価、ならびに Cloudflare Tunnel と外部マネージド TURN（Cloudflare Realtime/Calls TURN 等）を組み合わせた際の最新料金と地域レイテンシは、本ワークツリーでは未確認である。

## 用語の定義

本 ADR では、以降の記述で次の用語のみを用いる。

- **ホスト**: コラボ招待を発行し、ゲストの音声を自身の `InputSourceKind::Network` チャンネルへ取り込んでミキシングする voxid 実行端末および配信者。
- **ゲスト**: 招待 URL またはルームコードを用いてホストへ音声を送信するコラボ参加者（別 PC の voxid またはブラウザ）。
- **運用者**: VTuber 事務所のエンジニアやコミュニティのメンテナーなど、リレーサーバーや TLS や TURN 基盤の設置と維持を受け持つ技術担当者。
- **ルームコード**: 招待セッションを識別する短い一時コード。
- **招待 URL**: ゲストがブラウザで開く `https://<relay>/join/<code>` 形式の URL。
- **voxid-relay**: シグナリング中継、ゲスト参加ページの HTTPS 配信、および STUN/TURN リレーを単一バイナリで提供する軽量サーバー。
- **適応型ジッタバッファ**: 回線の遅延揺らぎとパケット損失に応じて再生遅延を動的に伸縮させる、送信元ごとの事前確保リングバッファ。
- **承認ゲート**: 接続直後のゲストをミュート待機状態（`Pending`）に留め、ホストの明示操作まで音声をライブ経路へ流さない仕組み。

## 実装すること

本 ADR では、ゼロコンフィグ WAN コラボ配信を実現するため、以下の 5 つの構成要素を実装する。

### 1. Opus コーデック（`network-opus` feature）と損失耐性

ワークスペースに新規オプション feature `network-opus` を追加し、既定ビルドおよび `wasm32` ビルドへの依存波及を防ぐ。
サンプルレートは voxid 内部の標準に合わせて 48 kHz とし、フレームサイズは `10 ms`（480 サンプル）または `20 ms`（960 サンプル、既定値）を受け付ける。

用途に応じて 2 つのビットレートプリセットを定義する。

- **`voice` プリセット（既定）**:
  モノラルを既定とし、目標ビットレートを `32..=48 kbps` の範囲で設定する。
  SILK または Hybrid レイヤを使う `OPUS_APPLICATION_VOIP` を採用し、**In-Band FEC** を既定で有効化する。
- **`stereo_hq` プリセット**:
  ステレオ音楽や高音質トーク向けに、目標ビットレートを `64..=128 kbps` の範囲で設定する。
  `OPUS_APPLICATION_AUDIO` を採用し、In-Band FEC フラグを有効化するが、RFC 6716 Section 4.2.5 の制約上、エンコーダが CELT のみを選択する高音質区間では LBRR フレームが付加されない。
  そのため、`stereo_hq` プリセットの損失補完は Hybrid 区間での LBRR と Opus PLC で担い、CELT のみで強い冗長性が必要な場合は将来のパケットレベル冗長化（RFC 2198 RED 等）で補う。

受信側から送信側へは、一定間隔（既定 1 秒ごと）で観測したパケット損失率（`0..=100` %）をフィードバックする。
送信側エンコーダは、この損失率で `OPUS_SET_PACKET_LOSS_PERC` を更新し、損失が `2%` 以上の間は FEC の割り当てを優先する。
連続的な損失が `10%` 以上となった場合は、プリセットの下限（`voice` では `32 kbps`、`stereo_hq` では `64 kbps`）まで段階的にビットレートを下げ、損失率が 10 秒以上 `2%` 未満で安定したときに緩やかに目標値へ戻す。

### 2. 適応型動的ジッタバッファ、PLC、および ASRC への橋渡し

WAN 回線の遅延揺らぎを吸収するため、[ADR 0169](0169-network-audio-server-and-remote-sources.md) の固定長ジッタバッファ（LAN 向け）とは別に、WAN モード用の適応型ジッタバッファを `voxid-net-rx` スレッド内に実装する。
各送信元のバッファメモリはセッション確立時に上限サイズ（`max_jitter_ms = 250 ms`、48 kHz で `12_000` ステレオフレーム）で事前確保し、受信開始後の定常処理およびオーディオスレッド側でのヒープ確保を 0 回に保つ。

再生遅延の目標値 `target_ms` は次の規則で伸縮させる。

- **初期値**: 接続開始時は既定の `40 ms`（`initial_jitter_ms`、設定範囲 `20..=100 ms`）から開始する。
- **拡張（スパイク追従）**: 到着間隔ジッタの指数移動平均と最近の遅延外れ値から必要遅延を見積もり、ジッタ悪化または欠落急増時には上限 `max_jitter_ms`（`250 ms`）まで滑らかに拡張する。
- **収縮（安定時）**: 過去数秒にわたって遅延余裕が安定して過剰な場合のみ、`max_jitter_ms` から下限 `min_jitter_ms`（既定 `20 ms`）へ向けてごく小さな歩幅で収縮させる。
  収縮は `CaptureProducer` の ASRC 許容範囲（±500 ppm 以内）に収まる緩やかなリサンプリング比率調整、または無音区間での微細調整として行い、ピッチジャンプを発生させない。

パケット欠落時は、まず次の到着パケットに LBRR（In-Band FEC）が含まれていればそれで欠落フレームを復元する。
LBRR が利用できない短期欠落（`<= 60 ms`、20 ms フレームで最大 3 フレーム）は Opus 組み込みの PLC（`opus_decode` への欠落通知）で補完する。
連続欠落が `200 ms` を超えた場合は、不自然な合成音の継続を避けるため `20 ms` かけて線形に `0.0` へフェードアウトし、後続パケットで復帰した際は `2 ms` のフェードインを適用してクリックノイズを抑える。
デコード出力は非有限サンプル（`NaN` および `Inf`）を `0.0` へサニタイズした上で `CaptureProducer::push_stereo_frames`（[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L287-L305)）へ渡し、[ADR 0025](0025-adaptive-asrc-for-async-inputs.md) の適応型 ASRC で送受信間の水晶発振子誤差（±500 ppm 以内）を吸収する。

### 3. ゼロコンフィグ NAT 越えとブラウザおよび iPhone 参加

WAN モードのトランスポートには、WebRTC 互換の音声スタック（ICE、STUN、TURN、DTLS-SRTP、および Opus ペイロード）を採用する。
この構成により、ポート開放や VPN 設定を一切不要にしつつ、ブラウザからの直接参加と暗号化通信を同時に満たす。

接続経路の選択はすべて自動で行う。
NAT の組み合わせが直接通信を許す場合は P2P UDP で最小遅延の通信を確立する。
Symmetric NAT、CG-NAT、またはモバイル回線などで P2P UDP が不成立となった場合は、利用者へ設定変更を求めずに、暗号化された TURN リレー（UDP および TCP/TLS 443 番ポート）へ自動フォールバックする。

PC ブラウザおよび iPhone からのアプリ未導入参加のため、ワークスペースに新規の単一バイナリクレート `crates/voxid-relay` を追加する。
`voxid-relay` は、ゲスト参加用の HTTPS Web ページ（`https://<relay>/join/<code>`）、SDP および ICE 候補を交換する WebSocket シグナリング（WSS）、ならびに短期 HMAC 資格情報付きの STUN/TURN 連携を一括提供する（外部 TURN を使う場合はシグナリング専用モードでも起動できる）。
運用者（事務所のエンジニアやメンテナー）がサーバーや Cloudflare Tunnel（`cloudflared`）や TURN 基盤を管理する構成は明示的に許容する。
その場合でも、配信者とゲストに求められる操作は招待 URL の発行と共有だけにとどめ、NAT、ポート開放、および VPN の知識を一切要求しない。

Cloudflare Tunnel を使う構成では、シグナリングとメディア経路の制約を明確に区別する。
標準の Cloudflare Tunnel は任意の生 UDP をプロキシしないため、WebRTC 音声（UDP/SRTP）そのものを Cloudflare Tunnel 経由で中継できるとは前提にしない。

- **シグナリングとゲスト参加ページ（HTTPS/WSS）**:
  Cloudflare Tunnel（`cloudflared`）に最適である。
  自動 TLS 終端により iOS Safari の `getUserMedia()` 要件を満たし、運用者側のルーターでポート開放を行う必要もない。
- **メディア経路（UDP/SRTP）**:
  オープンな NAT 同士では STUN による直接 P2P UDP を確立する。
  Symmetric NAT や CG-NAT 環境では、運用者が別途用意した TURN サーバー（小型 VPS 上の `coturn` または Cloudflare Realtime/Calls TURN などのマネージド TURN）を用いて UDP または TCP/TLS 443 の TURN リレーへフォールバックする。
  Cloudflare Tunnel を通じた WSS/TCP メディア中継は、ヘッドオブラインブロッキングによる遅延悪化を受け入れる最終手段のフォールバック候補に留め、既定経路にはしない。

招待から音声取り込みまでの流れは次のとおりとする。

1. ホストが GUI の `Create Collab Invite`（または CLI の `voxid collab create`）を押すと、`voxid-relay` 上に一時ルームと招待 URL が作成される。
2. ホストが招待 URL またはルームコードをゲストへ共有する。
3. ゲストが Safari、Chrome、または PC ブラウザで招待 URL を開く。
   `voxid-relay` が正規の公開 TLS 証明書で HTTPS を終端するため、自己署名証明書の警告や端末へのルート証明書導入は不要である。
4. ゲストがマイク許可を与えると、ブラウザが WebRTC でホストの `InputSourceKind::Network` チャンネルへ直接音声を送信する。

iOS Safari におけるバックグラウンド動作制限については、技術的な回避が不可能な制約として利用者へ正直に通知する。
具体的には、ゲスト参加画面に「配信中は画面を点灯したままにしてください（Keep screen awake during streaming）」という警告を常時表示し、対応ブラウザでは Screen Wake Lock API で自動スリープを抑止する（未対応ブラウザでは警告表示のみを継続する）。

### 4. リレー運用の 3 モードとコストの現実

WAN コラボでは TURN リレー帯域に実運用コストが生じるため、利用形態に応じて次の 3 モードを明示的に使い分ける。

| モード | 想定利用者 | NAT 越えと設定 | 運用コストと制約 |
| --- | --- | --- | --- |
| 公式マネージドリレー | 一般配信者 | ゼロコンフィグ（P2P 優先、必要時 TURN 自動切替） | 運営側がサーバー費用と帯域費を負担する。悪用防止のため、認証、同時接続数、セッション時間上限、および帯域クォータを必須とする。 |
| セルフホスト `voxid-relay` | VTuber 事務所、法人、コミュニティ | 運用者がドメイン、TLS（または Cloudflare Tunnel）、および TURN（内蔵、小型 VPS 上の `coturn`、またはマネージド TURN）を用意すれば、配信者とゲストはゼロコンフィグ | 事業者が単一バイナリを VPS やクラウド上で運用する。シグナリングと HTTPS 招待ページを Cloudflare Tunnel 配下に置く場合も、メディア経路には別経路の TURN を組み合わせる。[ADR 0170](0170-portable-dsp-chain-toml-import-export.md) のポータブル DSP チェーン共有と合わせて、事務所標準の配信基盤を構成できる。 |
| サーバーレス LAN モード（[ADR 0169](0169-network-audio-server-and-remote-sources.md)） | 同一 LAN 内の PC やネイティブアプリ | リレー不要（直接 LAN UDP） | インターネット帯域コストはゼロであり、遅延も最小となる。 |

音声のみの Opus 通信は、動画配信と比べてリレー帯域負荷が大幅に小さい。
目安として、48 kbps のモノラル音声は 1 ストリームあたり約 6 KB/s（1 時間あたり約 21.6 MB）であり、128 kbps のステレオ音声でも約 16 KB/s（1 時間あたり約 57.6 MB）である。
それでも無料公開の公式マネージドリレーが無制限だと第三者による中継悪用や突発的な帯域課金が起こりうるため、短期 TURN 資格情報、ルームあたりの参加上限、ビットレート上限、および最大セッション時間制限を既定で有効化する。

### 5. セキュリティ、プライバシー、および配信者保護

配信中に見知らぬ第三者の音声や荒らし音声がそのまま放送へ乗る事故、および配信者やゲストの自宅 IP アドレスが画面に映る事故を防ぐため、次の保護要件を必須とする。

- **承認ゲート（既定ミュート待機）**:
  ゲストが正しい招待 URL で接続しても、初期状態は `GuestApprovalState::Pending` とし、`CaptureProducer` へ無音（`0.0`）のみを出力する。
  ホストが承認操作（`Accept` または `voxid collab approve`）を行うまで、ゲスト音声はミキサーのライブ経路へ流れない。
- **ワンクリックのミュートと追放（Kick）**:
  ホストは接続済みゲストをワンクリックでミュートまたは追放できる。
  追放時は該当ピアのメディア経路を即座に無音化して切断し、当該セッションの資格情報を失効させて再接続を防ぐ。
- **短期有効の招待コードとレート制限**:
  ルームコードおよび招待トークンは OS の暗号論的乱数源（Unix では `/dev/urandom`）で生成し、`constant_time_eq` と同等の定数時間比較で検証する。
  招待の有効期限 `ttl_secs` は `60..=3600` 秒（既定 `600` 秒）とし、期限切れまたは使用上限到達後は新規参加を拒否する。
  `voxid-relay` は送信元 IP 単位およびルーム単位のシグナリングレート制限、同時ルーム上限、ならびにルームあたり参加者上限を強制する。
- **暗号化と任意の SFrame E2EE**:
  標準の DTLS-SRTP をすべての WAN 接続で必須とし、平文での WAN 伝送モードは設けない。
  さらに、将来の SFU 構成やリレー事業者に対して音声内容を完全に秘匿したい利用者向けに、任意の **SFrame E2EE（RFC 9605）** を拡張点として定める。
  SFrame 有効時の共有鍵は招待 URL のフラグメント部（`#k=<base64url>`）にのみ格納し、HTTP リクエストや WebSocket シグナリング本文でリレーサーバーへ送信しない。
- **生 IP アドレスの非公開**:
  ホストおよびゲストの生 IP アドレス（ICE 候補文字列に含まれる IPv4/IPv6 を含む）を、配信画面に映る GUI、トースト通知、および通常レベルのログへ一切出力しない。
  ネットワーク障害の調査が必要な場合のみ、マスク済み表記または明示オプトインの診断ファイル出力を利用する。

## 実装しないこと

- 映像（カメラおよび画面共有）の WAN 伝送（本 ADR は音声コラボ専用とする）。
- iOS および Android 向けネイティブコンパニオンアプリ本体の実装。
- クラウド側での音声ミキシングを行う大型 SFU の実装（ミキシングはホスト側の voxid エンジンで実行する）。
- UPnP や NAT-PMP による自動ポート開放を必須経路とすること。
- 暗号化なしの平文 WAN 伝送モード（`allow_plaintext_wan` のような設定は設けない）。
- 配信画面に映る UI や既定ログへの、ホストまたはゲストの生 IP アドレス表示。
- `CaptureBridgePool` のオーディオスレッド消費処理におけるロックまたはヒープ確保の追加。
- [ADR 0169](0169-network-audio-server-and-remote-sources.md) が定める LAN モードおよび `voxid server send` の互換性破壊。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `NetworkSourceConfig`（[ADR 0169](0169-network-audio-server-and-remote-sources.md) で追加）へ統合する設定型および定数を以下に示す。

```rust
pub const DEFAULT_OPUS_FRAME_MS: u16 = 20;
pub const MIN_VOICE_BITRATE_KBPS: u16 = 32;
pub const MAX_VOICE_BITRATE_KBPS: u16 = 48;
pub const MIN_STEREO_HQ_BITRATE_KBPS: u16 = 64;
pub const MAX_STEREO_HQ_BITRATE_KBPS: u16 = 128;

pub const DEFAULT_WAN_MIN_JITTER_MS: u16 = 20;
pub const DEFAULT_WAN_INITIAL_JITTER_MS: u16 = 40;
pub const DEFAULT_WAN_MAX_JITTER_MS: u16 = 250;
pub const SUSTAINED_LOSS_FADE_AFTER_MS: u16 = 200;
pub const WAN_PLC_FADE_OUT_MS: u16 = 20;
pub const WAN_PLC_FADE_IN_MS: u16 = 2;

pub const DEFAULT_INVITE_TTL_SECS: u32 = 600;
pub const MIN_INVITE_TTL_SECS: u32 = 60;
pub const MAX_INVITE_TTL_SECS: u32 = 3600;
pub const HARD_MAX_COLLAB_GUESTS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkAudioTransportMode {
    #[default]
    LanDirect,
    WebRtcCollab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum OpusPreset {
    Voice { bitrate_kbps: u16 },
    StereoHq { bitrate_kbps: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpusConfig {
    /// Allowed values: `10` or `20` ms (default `20`).
    #[serde(default = "default_opus_frame_ms")]
    pub frame_ms: u16,
    /// Enabled by default for SILK/Hybrid LBRR recovery.
    #[serde(default = "default_true")]
    pub inband_fec: bool,
    #[serde(default = "default_opus_preset")]
    pub preset: OpusPreset,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveJitterConfig {
    #[serde(default = "default_wan_min_jitter_ms")]
    pub min_ms: u16,
    #[serde(default = "default_wan_initial_jitter_ms")]
    pub initial_ms: u16,
    #[serde(default = "default_wan_max_jitter_ms")]
    pub max_ms: u16,
    #[serde(default = "default_sustained_loss_fade_after_ms")]
    pub sustained_loss_fade_after_ms: u16,
    #[serde(default = "default_wan_plc_fade_out_ms")]
    pub fade_out_ms: u16,
    #[serde(default = "default_wan_plc_fade_in_ms")]
    pub fade_in_ms: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayMode {
    Managed,
    SelfHosted,
    DisabledLanOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollabConfig {
    #[serde(default = "default_relay_mode")]
    pub relay_mode: RelayMode,
    /// HTTPS origin of the relay (required for `SelfHosted`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_url: Option<String>,
    #[serde(default = "default_invite_ttl_secs")]
    pub invite_ttl_secs: u32,
    #[serde(default = "default_max_collab_guests")]
    pub max_guests: usize,
    /// Defaults to `true`: guests enter muted until host approves.
    #[serde(default = "default_true")]
    pub require_host_approval: bool,
    /// Optional RFC 9605 SFrame E2EE (key passed only in URL `#k=...` fragment).
    #[serde(default)]
    pub e2ee_sframe: bool,
    /// Allow automatic fallback to encrypted TURN relay when P2P UDP fails.
    #[serde(default = "default_true")]
    pub allow_turn_relay: bool,
    /// Redact peer raw IP addresses from UI and default logs (always `true` in default UX).
    #[serde(default = "default_true")]
    pub hide_peer_ips: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestApprovalState {
    Pending,
    Approved,
    Muted,
    Kicked,
    Expired,
}
```

新規クレート `crates/voxid-relay` の設定型を以下に示す。
`turn_secret_env` は環境変数名のみを保持し、秘密鍵本体を設定ファイルやコマンド引数に露出させない。

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayServerConfig {
    pub listen_addr: String,
    /// Public HTTPS origin used in invite URLs (may be fronted by Cloudflare Tunnel).
    pub public_url: String,
    /// Optional when TLS is terminated upstream (e.g. Cloudflare Tunnel / reverse proxy).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_cert_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_key_path: Option<String>,
    /// Enable the embedded TURN listener (`false` when delegating media relay to external TURN).
    #[serde(default = "default_true")]
    pub embedded_turn_enabled: bool,
    /// Optional external TURN/TURNS URLs (e.g. `coturn` or Cloudflare Realtime/Calls TURN).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_turn_urls: Vec<String>,
    pub turn_secret_env: String,
    pub max_rooms: usize,
    pub max_peers_per_room: usize,
    pub max_bitrate_kbps_per_peer: u16,
    pub max_session_minutes: u32,
    pub signaling_rate_limit_per_min: u32,
}
```

## CLI の呼び出しとヘルプ

ホスト操作用に `voxid collab` サブコマンドを追加し、既存の `voxid server`（LAN モード）および `voxid send`（ミキサーセンド）との衝突を避ける。

```text
voxid collab create --input <INPUT_ID> [--preset <voice|stereo-hq>] [--ttl-secs <SECS>] [--max-guests <N>] [--e2ee-sframe]
voxid collab list [--json]
voxid collab approve <GUEST_ID>
voxid collab mute <GUEST_ID>
voxid collab kick <GUEST_ID>
voxid collab status [--json]
voxid collab close <ROOM_CODE>
```

実行例を以下に示す。

```sh
$ voxid collab create --input guest-1 --preset voice --ttl-secs 600 --max-guests 2
$ voxid collab list
$ voxid collab approve guest-a1b2
$ voxid collab mute guest-a1b2
$ voxid collab kick guest-a1b2
$ voxid collab close K7M2-Q9X4
```

`voxid collab --help` が表示する文面を以下に示す。

```text
Manage zero-config WAN collab invites, guest approval, and WebRTC audio rooms

Usage: voxid collab <COMMAND>

Commands:
  create   Create a short-lived invite URL and room code for WAN guests
  list     List active invites, pending guests, and approved collab streams
  approve  Approve a pending guest so their audio routes live
  mute     Mute a connected guest without disconnecting them
  kick     Disconnect a guest and revoke their room credentials
  status   Show relay mode, transport state (P2P/TURN), jitter, and packet loss
  close    Close a collab room and invalidate its invite code
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid-relay --help` が表示する文面を以下に示す。

```text
Lightweight HTTPS signaling, guest join page, and STUN/TURN relay for voxid WAN collab

Usage: voxid-relay [OPTIONS]

Options:
      --config <PATH>          Path to relay server TOML configuration file
      --listen <ADDR>          Bind address and port for HTTPS/WSS signaling
      --public-url <URL>       Public HTTPS origin used in generated invite URLs
      --signaling-only         Disable embedded TURN listener and delegate relay to external TURN
      --turn-secret-env <VAR>  Environment variable holding the HMAC TURN shared secret
  -h, --help                   Print help
```

## 不変条件

- `I1`: `OpusConfig` は `frame_ms` を `10` または `20` のみ受理し、`voice` プリセットは `32..=48 kbps`（In-Band FEC 既定有効）、`stereo_hq` プリセットは `64..=128 kbps` の範囲のみ受理し、適応型ジッタバッファは既定 `40 ms` から開始して `min_ms..=max_ms`（既定 `20..=250 ms`）の範囲内で伸縮し、セッション確立後の定常処理およびオーディオスレッド消費側でヒープ確保を 0 回とする。
- `I2`: 欠落フレームは利用可能な LBRR In-Band FEC または Opus PLC（連続 `<= 60 ms`）で補完され、連続欠落が `200 ms` を超えた場合は `20 ms` 以内の線形フェードで `0.0` へ減衰し、復帰時は `2 ms` のフェードインを適用し、すべての非有限 `f32` サンプルを `0.0` へサニタイズする。
- `I3`: `WebRtcCollab` モードは常に DTLS-SRTP 暗号化を必須とし、直接 P2P UDP が遮断された場合に手動設定なしで TURN リレーへフォールバックし、SFrame 有効時の鍵を URL フラグメント部（`#k=...`）以外（HTTP パス、クエリ、シグナリング本文、またはログ）へ送出しない。
- `I4`: 招待コードは CSPRNG で生成され、`ttl_secs`（`60..=3600` 秒）超過、使用上限到達、または `kick`/`close` 後の参加要求を常に拒否し、`GuestApprovalState::Pending`、`Muted`、および `Kicked` のゲストはホストの明示的な `Approve` まで `CaptureProducer` へ無音（`0.0`）のみを出力する。
- `I5`: `hide_peer_ips` 既定有効時の GUI 表示、通知トースト、および既定ログはホストおよびゲストの生 IPv4/IPv6 アドレスを含まず、`voxid-relay` は `max_rooms`、`max_peers_per_room`、`max_bitrate_kbps_per_peer`、`max_session_minutes`、または `signaling_rate_limit_per_min` を超える要求を既存ルームに影響せず拒否する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `frame_ms = 5` または `frame_ms = 40`、および `voice` の `31 kbps` / `49 kbps` | 検証エラーとして拒否される（`10`/`20 ms` および `32`/`48 kbps` は受理） | `I1` |
| `stereo_hq` の `63 kbps` / `129 kbps` | 検証エラーとして拒否される（`64`/`128 kbps` は受理） | `I1` |
| ジッタ急増（例: 0 ms から 180 ms スパイク、および 400 ms スパイク） | 目標遅延が `40 ms` から滑らかに拡張し、上限 `250 ms` を超えず、定常確保回数は 0 回 | `I1` |
| 10 秒間の安定区間（ジッタ < 5 ms） | 目標遅延がピッチジャンプなしで `min_ms`（`20 ms`）へ向けて緩やかに収縮する | `I1` |
| 単発 1 パケット欠落（In-Band FEC 有効、`voice` プリセット） | 次パケットの LBRR から音声が復元され、無音欠落にならない | `I2` |
| 250 ms の連続パケット欠落および `f32::NAN` サンプル | `200 ms` 超過後に `20 ms` 以内で `0.0` へ減衰し、復帰時に `2 ms` フェードイン、`NaN` は `0.0` になる | `I2` |
| 直接 P2P UDP を遮断したループバック環境でのゲスト接続 | 手動設定なしで暗号化 TURN リレーへフォールバックして DTLS-SRTP で音声が到達する | `I3` |
| `e2ee_sframe = true` で生成された招待 URL を開く | HTTP 要求と WebSocket シグナリング本文およびリレーログに `#k=` の鍵文字列が含まれない | `I3` |
| 期限切れ（`ttl_secs` + 1 秒）、`close` 済みルーム、または `kick` 済みゲストの再接続 | 接続が拒否され、音声スロットが更新されない | `I4` |
| 招待 URL で接続直後（`Pending`）および `Muted` 状態のゲスト送信 | ホストが `Approve` するまで `CaptureProducer` へ `0.0` のみが出力される | `I4` |
| 接続成功と失敗時の GUI 文面、トースト、および既定ログ出力 | 生 IPv4/IPv6 アドレス文字列が 1 件も含まれない | `I5` |
| `voxid-relay` の `max_peers_per_room` または `signaling_rate_limit_per_min` を 1 超過 | 超過要求のみ拒否され、既存ルームの音声中継は継続する | `I5` |

## 受けいれ条件

- `A1`（Opus FEC と適応型ジッタバッファ）: `network-opus` feature 下で `5%` および `10%` の模擬パケット損失下での In-Band FEC 復元、損失率フィードバックによるビットレートと FEC 適応、ジッタスパイク時の `40 ms -> 250 ms` 上限拡張と安定時のピッチジャンプなし収縮、および定常ゼロ確保が自動テストで確認されること。
- `A2`（PLC、フェード、および ASRC 統合）: `> 200 ms` の連続欠落時の滑らかなフェードアウト（`0.0` 収束）、復帰時 `2 ms` フェードイン、非有限サンプルのサニタイズ、および ±100 ppm ドリフト環境下での `CaptureProducer` / ASRC xrun 0 回が自動テストで確認されること。
- `A3`（セキュリティ、承認ゲート、およびリレー保護）: 招待期限切れ、`Pending` 時の無音待機、`Approve` 後の導通、`Mute`/`Kick` による即時遮断、ループバック環境での TURN フォールバック、リレーのレートおよび容量クォータ、SFrame 鍵フラグメント隔離、ならびに UI と既定ログでの生 IP 非表示が自動テストで確認されること。
- `A4`（実機 WAN およびモバイル検証）: Symmetric NAT またはモバイル回線（CG-NAT）を介した 2 拠点以上の実機コラボで、アプリ未導入の iPhone Safari および PC ブラウザから招待 URL のみで接続でき、TURN 自動フォールバック、iOS 画面スリープ防止警告表示、およびセルフホスト `voxid-relay` の運用手順が確認されること。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0171_i<番号>_<内容>` および `adr0171_a<番号>_<内容>` とする。

- `crates/voxid/tests/adr0171_opus_fec_jitter.rs`（`--features network-opus`）:
  - `adr0171_i1_a1_opus_preset_bounds_and_loss_feedback_adaptation`: `frame_ms`（`5`/`10`/`20`/`40`）とビットレート境界（`voice` 31/32/48/49 kbps、`stereo_hq` 63/64/128/129 kbps）、および `5%` と `10%` 損失フィードバックでの FEC 優先とビットレート適応を検証する。
  - `adr0171_i1_a1_adaptive_jitter_bounds_and_zero_alloc`: `40 ms` 開始、ジッタスパイク時の `250 ms` 上限クランプ、安定区間のピッチジャンプなし収縮、および `CountingAllocator` による定常処理とオーディオスレッドの確保 0 回を検証する。
  - `adr0171_i2_a1_a2_fec_recovery_plc_and_sustained_loss_fade`: `5%` / `10%` 損失下での LBRR FEC 復元、`250 ms` 連続欠落時の `20 ms` 以内線形フェードアウト、復帰時 `2 ms` フェードイン、`NaN`/`Inf` サニタイズ、および ±100 ppm ドリフトでの ASRC 追従を検証する。
- `crates/voxid/tests/adr0171_collab_security.rs`:
  - `adr0171_i4_a3_invite_expiry_approval_gate_and_kick`: CSPRNG 生成、期限切れ（`ttl_secs` + 1 秒）と `close` 後の拒否、`Pending` 時の無音待機、`Approve` 後の音声通過、および `Mute`/`Kick` の即時遮断と再接続拒否を検証する。
  - `adr0171_i3_i5_a3_sframe_fragment_isolation_and_ip_redaction`: `e2ee_sframe = true` の招待 URL で `#k=` が HTTP/シグナリング/ログへ漏れないこと、および GUI 表示文面と既定ログに生 IPv4/IPv6 が含まれないことを検証する。
- `crates/voxid-relay/tests/adr0171_relay_loopback.rs`:
  - `adr0171_i3_i5_a3_turn_fallback_and_relay_quotas`: 直接 P2P UDP を遮断したループバック環境での暗号化 TURN フォールバック成立、期限切れ TURN 資格情報の拒否、ならびに `max_rooms`、`max_peers_per_room`、`max_bitrate_kbps_per_peer`、および `signaling_rate_limit_per_min` の上限保護を検証する。
- `crates/voxid-cli/tests/adr0171_collab_cli.rs`:
  - `adr0171_i4_a3_collab_cli_lifecycle`: `voxid collab create`、`list`、`approve`、`mute`、`kick`、`status`、および `close` の終了コードと出力（生 IP 非表示を含む）を検証する。
- 手動確認（`A4`）:
  - セルフホストした `voxid-relay`（有効な TLS 証明書付き）を用い、固定回線のホストとモバイル 4G/5G 回線（CG-NAT）上の iPhone Safari および PC Chrome から招待 URL を開いて通話品質、遅延、画面点灯警告表示、および承認ゲート動作を確認する。

## トレードオフ

- **公式マネージドリレーとセルフホストの二本立て**:
  公式マネージドリレーは一般利用者に最高のゼロコンフィグ体験を提供する一方、運営側に帯域費と不正利用対策の負担が生じる。
  セルフホスト可能な単一バイナリ `voxid-relay` を同時に用意することで、VTuber 事務所や大規模利用者のトラフィックを自社管理下へ逃がし、公式側のコストと障害範囲を限定できる。
- **Cloudflare Tunnel の活用範囲とメディア経路の分離**:
  運用者が Cloudflare Tunnel（`cloudflared`）を使うと、ポート開放なしで自動 TLS 付きの HTTPS 招待ページと WSS シグナリングを公開できる。
  一方で、標準の Cloudflare Tunnel は任意の生 UDP をプロキシしないため、Symmetric NAT や CG-NAT 越えのメディア経路には `coturn` やマネージド TURN を別途配置する費用と設定が残る。
  なお、WSS/TCP 経由のメディア中継はヘッドオブラインブロッキングで遅延が跳ねるため、最終手段のフォールバック候補に留める。
- **WebRTC 互換トランスポートと実装規模**:
  独自の簡易 UDP 穴あけプロトコルより WebRTC 互換スタック（ICE/STUN/TURN/DTLS-SRTP）の方が実装規模と依存クレートは大きくなる。
  しかし、iPhone Safari や PC ブラウザからのゼロインストール参加を成立させ、Symmetric NAT と CG-NAT を確実に越えるには、標準の WebRTC 経路が不可欠である。
- **Opus In-Band FEC の制約（`voice` vs `stereo_hq`）**:
  In-Band FEC（LBRR）は低遅延かつ帯域効率が高いが、CELT のみで動作する高音質音楽区間には効かない。
  そのため、`voice` プリセットでは `OPUS_APPLICATION_VOIP` で FEC を確実に機能させつつ、`stereo_hq` プリセットでは制約を明示し、必要に応じて将来のパケットレベル冗長化（RFC 2198）で補う。
- **適応型ジッタバッファの遅延と途切れ耐性**:
  初期遅延を `40 ms`、上限を `250 ms` に広げると、LAN モード（既定 `20 ms`）よりも会話遅延はわずかに増える。
  一方で、WAN 回線や Wi-Fi 環境での音途切れとピッチ乱れを大幅に減らせるため、配信用途では安定性を優先する。
- **標準 DTLS-SRTP と任意 SFrame E2EE**:
  標準の DTLS-SRTP だけでも P2P 経路と通常 TURN（TCP/UDP 透過中継）ではリレーが音声を復号できない。
  将来の SFU 拡張や完全なゼロトラスト要求に応えるため SFrame E2EE を任意の拡張点として設けるが、初期構成ではブラウザ互換性と運用簡易性を保つため既定 `false` とする。
- **iOS Safari のバックグラウンド停止制約**:
  ゼロインストール参加を優先すると iOS Safari の画面ロック時マイク停止を回避できない。
  UI 警告と Wake Lock で事故を減らしつつ、常時バックグラウンド運用が必要な利用者は将来 [ADR 0169](0169-network-audio-server-and-remote-sources.md) のプロトコルを用いるネイティブアプリへ誘導する。

## 参考文献

- [ADR 0025: 異種クロック入力間の適応型サンプルレート追従 (ASRC) と最小リング充填量の維持](0025-adaptive-asrc-for-async-inputs.md)
- [ADR 0157: macOS ドライバ導入、LocalBridgeServer、および CoreAudio 境界検証のセキュリティ強化](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0169: ネットワーク音声受信サーバーとリモート入力ソース](0169-network-audio-server-and-remote-sources.md)
- [ADR 0170: ハードウェア非依存のポータブル DSP チェーン TOML インポートとエクスポート](0170-portable-dsp-chain-toml-import-export.md)
- [RFC 6716: Definition of the Opus Audio Codec](https://datatracker.ietf.org/doc/html/rfc6716)
- [RFC 5764: Datagram Transport Layer Security (DTLS) Extension to Establish Keys for the Secure Real-time Transport Protocol (SRTP)](https://datatracker.ietf.org/doc/html/rfc5764)
- [RFC 8445: Interactive Connectivity Establishment (ICE)](https://datatracker.ietf.org/doc/html/rfc8445)
- [RFC 8656: Traversal Using Relays around NAT (TURN)](https://datatracker.ietf.org/doc/html/rfc8656)
- [RFC 9605: Secure Frame (SFrame): Lightweight Authenticated Encryption for Real-Time Media](https://datatracker.ietf.org/doc/html/rfc9605)
