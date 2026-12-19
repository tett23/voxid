# ADR 0169: ネットワーク音声受信サーバーとリモート入力ソース

Status: superseded-pending {"changes":[{"part":"voxid server send の既定コーデック","by":["docs/adr/0177-network-audio-low-latency-opus-default.md"],"kind":"replace"},{"part":"LanLowLatency プロファイル・voxid-net-tx 送信スレッド・受信フォーマット自動検出","by":["docs/adr/0177-network-audio-low-latency-opus-default.md"],"kind":"supplement"}],"depends":["docs/adr/0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md","docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md"]}

## 文脈

voxid は現在、ローカルホスト上の仮想デバイス、物理デバイス、アプリケーション音声、システム音声、および音声ファイルを入力ソースとして扱っている。
一方で、配信や収録の実務では、別 PC の音声を LAN 経由で取り込みたい場面や、スマートフォンを無線マイクとして接続したい場面がある。

こうしたリモート入力では、送信側の水晶発振子と受信側の 48 kHz オーディオクロックが同期していないため、クロックドリフトへの追従が不可欠である。
加えて、UDP 上のパケット到着遅延の揺らぎ（ジッタ）、順序入れ替え、およびパケット損失を、オーディオスレッドでのロックやヒープ確保なしに吸収する必要がある。

本 ADR は、`v1.0.0-rc.3` を目標マイルストーンとして、ネットワーク音声受信サーバーと `InputSourceKind::Network` 入力ソースの設計を定める。
設計では、既存の `CaptureBridgePool` と適応型サンプルレート追従（ASRC: Asynchronous Sample Rate Conversion、[ADR 0025](0025-adaptive-asrc-for-async-inputs.md)）を再利用し、[ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) と一貫した認証、暗号化、および DoS 制限を組み込む。
また、[ADR 0162](0162-resident-daemon-lifecycle-and-headless-persistence.md) が定める非特権常駐デーモンをネットワーク受信サーバーの実行主体として位置づける。

採択後は、`docs/roadmap.md` の `v1.0.0-rc.3` の節に本機能の項目を追記する。

## 調査した事項

リポジトリのコミット `3879a4a13d4978a15438576c82497af59adccd8c`（メインワークツリーおよび `.worktrees/adr-proposals` 双方の HEAD）と提案中 ADR を調査し、以下の事実を確認した。

- **入力ソース種別と検証**:
  [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1134-L1145) の `InputSourceKind` は `Virtual`、`PhysicalDevice`、`Application`、`SystemAudio`、`LoopAudio`、`OneShotAudio`、および `SeQueue` の 7 バリアントを持ち、ネットワーク入力用のバリアントを持たない。
  同ファイルの `InputDevice`（[1234-1263 行目](../../crates/voxid/src/config.rs#L1234-L1263)）には、ネットワーク入力設定を格納するフィールドが存在しない。
  `validate_inputs` 相当の検証箇所（[2955-2984 行目](../../crates/voxid/src/config.rs#L2955-L2984)）は、`Application`、`LoopAudio`、および `OneShotAudio` ごとに必須フィールドを検査している。
  また、[crates/voxid/src/catalog.rs](../../crates/voxid/src/catalog.rs#L43-L52)、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L986-L1014)、および [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L584-L589) が `InputSourceKind` に対する網羅的な `match` を持っている。
- **既存のキャプチャブリッジと ASRC**:
  [crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L21-L27) は `MAX_CAPTURE_SLOTS = 32`、`MAX_CAPTURE_FRAMES = 4096`、および `DEFAULT_MAX_TARGET_FILL_FRAMES = 256`（48 kHz で約 5.33 ms）を定義している。
  同ファイルの `AsrcConfig`（[37-57 行目](../../crates/voxid/src/capture.rs#L37-L57)）は `max_rate_adjust = 0.0005`（±500 ppm、[123 行目](../../crates/voxid/src/capture.rs#L123)）を既定値とし、`CaptureProducer::push_stereo_frames`（[287-374 行目](../../crates/voxid/src/capture.rs#L287-L374)）がプロデューサ側で非ブロッキングかつヒープ確保なしのリサンプリングを実行して `OwnedSharedRing` へ書き込む。
  [crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L135-L157) の `SharedRing` は `available_frames` と `discard_frames` を提供する。
  [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L117-L144) の `build_asrc_slot_configs` は既定のリング容量を `(block_frames * 16).max(actual_in_block * 8).max(4096)` フレーム（48 kHz で最小約 85.3 ms）としている。
- **既存の認証と境界制限のパターン**:
  [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L156-L173) の `LocalBridgeConfig` は既定で `enabled = false` である。
  [crates/voxid/src/engine/local_bridge.rs](../../crates/voxid/src/engine/local_bridge.rs#L20-L26) は `MAX_CONCURRENT_CONNECTIONS = 32` などの明示的な上限を定義し、`generate_random_token`（[136-166 行目](../../crates/voxid/src/engine/local_bridge.rs#L136-L166)）が Unix の `/dev/urandom` から 32 バイトの乱数トークンを生成し、`constant_time_eq`（[168-177 行目](../../crates/voxid/src/engine/local_bridge.rs#L168-L177)）が定数時間比較を行う。
- **CLI のサブコマンド衝突**:
  [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L65-L69) および [crates/voxid-cli/src/mixer_cmd.rs](../../crates/voxid-cli/src/mixer_cmd.rs#L126-L150) において、`voxid send` は既に [ADR 0010](0010-cli-mixer-group-send-commands.md) のミキサーセンド操作（`list`、`set`、`remove`）に使用されている。
- **ワークスペース依存とロードマップ**:
  [Cargo.toml](../../Cargo.toml#L17-L25) の依存には TLS、AEAD、mDNS、および Opus のクレートは含まれていない。
  [docs/roadmap.md](../../docs/roadmap.md#L31-L36) のリリース候補版の表記は `v1.0.0-rc.3` であり、現在は 3D 波形パネルの項目のみが記載されている。
- **関連提案 ADR のフレーミング様式**:
  提案中 [ADR 0166](0166-binary-ipc-and-live-diff-commit.md) は `std` のリトルエンディアン変換（`to_le_bytes`、`from_le_bytes`）による固定長ヘッダ付きバイナリフレーム（`magic`、`version`、`kind`、`payload_len`）を採用している。

なお、iOS Safari におけるバックグラウンド動作制限と実機 Wi-Fi 環境でのジッタ分布、および macOS 15 以降のローカルネットワーク権限ダイアログの実挙動は、本ワークツリーでは未確認である。

## 実装すること

本 ADR では、LAN 内の別 PC やスマートフォンから低遅延で音声を受信して voxid のミキサーへ取り込むため、以下の 5 つの構成要素を実装する。

### 1. 想定ユースケースとクライアント方式

本機能は 2 つの主要ユースケースを対象とする。
1 つ目は、別の PC で動作する voxid から送信コマンドを実行し、LAN 経由で本機の入力チャンネルへ音声を送る PC 間ストリーミングである。
2 つ目は、iPhone や Android スマートフォンを無線マイクまたは外部音声入力として利用するモバイル入力である。

モバイル入力では、ブラウザ送信方式とネイティブコンパニオンアプリ方式の制約が大きく異なる。
iOS Safari を含むモバイルブラウザは、安全でない HTTP の LAN IP オリジン上で `navigator.mediaDevices.getUserMedia()` を拒否し、生 UDP ソケットを利用できない。
そのため、ブラウザ送信方式を採る場合は、受信サーバー側が LAN 向けの HTTPS/TLS エンドポイント（自己署名またはローカル CA 証明書を端末に信頼させる構成）と WebSocket または WebRTC を提供し、Web Audio（`AudioWorklet`）で取得した PCM を送る必要がある。
さらに、iOS Safari は画面ロックやバックグラウンド移行時にマイク取得と音声スレッドを停止する。

一方、ネイティブコンパニオンアプリ方式では、バックグラウンドオーディオセッションと生 UDP ソケットを利用できるため、本 ADR が公開するオープンなバイナリ UDP プロトコル（および制御プレーンの TCP/TLS ハンドシェイク）へ直接接続して低遅延かつ安定した送信を行える。
本 ADR は v1 の中核としてオープンな制御およびメディアプロトコルと PC 送信 CLI を定義し、ブラウザ向け HTTPS/WebSocket ブリッジは同じ内部レシーバスロットへ接続する将来の別 ADR の拡張点として切り分ける。

### 2. `InputSourceKind::Network` と `CaptureBridgePool` / ASRC 統合

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に `InputSourceKind::Network` と `NetworkSourceConfig`、およびトップレベルの `NetworkAudioConfig`（`[network_audio]`）を追加する。
`InputDevice` には `#[serde(default, skip_serializing_if = "Option::is_none")] pub network: Option<NetworkSourceConfig>` を追加し、`source_kind == InputSourceKind::Network` の場合に必須とする。

受信処理は専用の非リアルタイムスレッド（`voxid-net-rx`）で実行し、オーディオスレッドにソケット I/O、暗号処理、およびヒープ確保を持ち込まない。
`voxid-net-rx` は受信パケットを送信元ごとの固定長ジッタバッファ（`jitter_ms`、既定値 `20` ms、範囲 `5..=200` ms）で整列し、必要なパケット損失補完（PLC）を施した上で、`CaptureProducer::push_stereo_frames`（[crates/voxid/src/capture.rs](../../crates/voxid/src/capture.rs#L287-L374)）へ書き込む。

既存の `AsrcConfig` は `DEFAULT_MAX_TARGET_FILL_FRAMES = 256`（約 5.33 ms）を目標充填量の上限としているため、20〜200 ms のネットワークジッタ自体は `voxid-net-rx` 側のジッタバッファが吸収する。
その上で `CaptureProducer` の ASRC（[ADR 0025](0025-adaptive-asrc-for-async-inputs.md)）は、送信側と受信側の水晶発振子誤差（±500 ppm 以内）による緩やかなクロックドリフトのみを吸収し、オーディオスレッド側の SPSC リングを低遅延かつ一定残量に保つ。
なお、ネットワークスロットは `MAX_CAPTURE_SLOTS = 32` の上限内に収まるよう、`max_senders` の上限（既定 `8`、ハード上限 `16`）を検証で強制する。

### 3. 低遅延 LAN トランスポート（制御プレーンとメディアプレーン）

通信は、認証とセッション鍵交換を行う制御プレーン（TCP、既定で TLS または暗号化フレーミング）と、音声データを運ぶメディアプレーン（UDP）の 2 つに分離する。

制御プレーンでは、事前共有ペアリングトークンまたはワンタイム PIN を用いた認証付きハンドシェイクを実行し、トークンの検証には `local_bridge.rs` と同じ定数時間比較（`constant_time_eq`）を用いる。
認証に成功した送信元には、サーバーが割り当てる `stream_id: u32`、32 バイトのセッション AEAD 鍵（ChaCha20-Poly1305 または AES-256-GCM）、およびリプレイ検出用の初期状態が発行される。
暗号化は既定で必須とし、平文 UDP の利用は設定ファイルで `allow_plaintext_lan = true` を明示指定した場合にのみ許可する。
平文モードが有効な間は、起動ログと `voxid server status` に暗号化無効の警告を常時表示する。

メディアプレーンの UDP データグラムは、[ADR 0166](0166-binary-ipc-and-live-diff-commit.md) と同じリトルエンディアン固定長ヘッダ形式を採用する。
ヘッダは 26 バイト（`[magic: 4B][version: u16][flags: u16][stream_id: u32][seq: u32][timestamp_frames: u64][payload_len: u16]`）であり、`magic` は ASCII バイト列 `b"VXAU"`、`version` は `1` である。
ペイロードは `flags` のコーデック指定に従い、非圧縮 PCM `f32le`、非圧縮 PCM `i16le`、または将来のオプション機能（`network-opus`）での Opus フレームとする。
AEAD 暗号化が有効な場合は、ヘッダを認証データ（AAD）として扱い、ペイロード直後に 16 バイトの認証タグを付加する。
96 ビット（12 バイト）のナンスは、セッション確立時に共有した 4 バイトのナンスソルト、`stream_id`（4 バイト、リトルエンディアン）、および `seq`（4 バイト、リトルエンディアン）から構成し、同一セッション鍵で `seq` の再利用（ラップアラウンド前）を禁止してナンス重複を防ぐ。
受信データグラム長の上限は `MAX_UDP_DATAGRAM_BYTES = 1500` バイトとするため、暗号化時の最大ペイロード長は `1500 - 26 - 16 = 1458` バイト（平文時は `1500 - 26 = 1474` バイト）となる。
IP と UDP ヘッダを含めた Ethernet MTU 内でのフラグメンテーションを避けるため、送信クライアントは既定でデータグラム長を `1200` バイト以下（例: 48 kHz の 5 ms 相当である 240 フレームのステレオ `i16le` は 960 バイト、モノラル `f32le` は 960 バイト）に収める。

### 4. ジッタバッファ、パケット損失補完（PLC）、およびディスカバリ

各アクティブ送信元のジッタバッファは、セッション確立時に `jitter_ms` から計算した固定サイズのリングスロットとして事前確保する。
受信パケットは `seq` を用いてスロットへ配置し、既定遅延 `jitter_ms` 分の再生遅延を維持しながら順序入れ替えを解消する。
再生時刻に該当スロットが欠落していた場合、PLC は直前の有効フレームの末尾波形を最大 10 ms 分だけ減衰ホールドし、なおも欠落が続く場合は 20 ms かけて線形に `0.0` へフェードアウトする。
後続パケットで復帰した際は、短いフェードイン（例: 2 ms）を適用してクリックノイズを抑える。

v1 の接続先指定は、手動の `<host>:<port>` 指定およびペアリング情報（ホスト、ポート、トークンまたはワンタイム PIN を含む URI）の QR コード表示とする。
mDNS（`_voxid-audio._udp.local.`）による自動検出は、外部依存を増やさないため将来の別 ADR へ送る。

### 5. セキュリティ、DoS 対策、および OS 権限

[ADR 0157](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md) の方針に沿い、次の安全策を必須要件として課す。

- **既定無効と明示バインド**:
  `[network_audio]` の `enabled` は既定で `false` とし、`bind_addr` は既定で `127.0.0.1` とする。
  LAN 公開には、特定のインタフェース IP または `0.0.0.0`（または `::`）を明示設定することを要求し、暗黙の `0.0.0.0` バインドを禁止する。
- **認証トークンと接続上限**:
  ペアリングトークンは OS の乱数源（Unix では `/dev/urandom`）から 32 バイトで生成し、空トークンでの受信サーバー起動を拒否する。
  同時送信元数は `max_senders`（既定 `8`、ハード上限 `16`）で制限し、上限超過の新規ハンドシェイクはメモリ確保なしで拒否する。
- **データグラム長、リプレイ、およびレート制限**:
  `1500` バイトを超えるデータグラム、26 バイト未満のデータグラム、`magic` または `version` 不一致、`payload_len` と実受信長の不整合、未知の `stream_id`、および AEAD 認証失敗のデータグラムは、ヒープ確保と状態更新を行わずに即座に破棄する。
  各送信元には 64 パケット分のスライディングビットマスクによるリプレイおよびなりすまし防止ウィンドウと、パケットレート上限（既定 `2000` pkt/s/sender）を適用する。
- **依存クレートの隔離**:
  暗号化（AEAD と TLS）は新規オプション feature（例: `network-audio`）の背後に配置し、既定ビルドおよび `wasm32` ビルドへの影響を避ける。
- **OS ファイアウォールと権限**:
  macOS 15 以降ではローカルネットワーク権限ダイアログとアプリケーションファイアウォールの許可が必要になりうる。
  iOS ではローカルネットワーク権限とマイク権限が必要になる。
  Windows では Windows Defender ファイアウォールのプライベートネットワーク許可が必要になりうる。
  これらの案内を `voxid server status` と `voxid server pair` の出力に含める。

## 実装しないこと

- ブラウザ送信クライアント（WebSocket/WebRTC および自己署名 TLS 証明書管理 UI）の v1 同梱実装（同じ受信スロットへ接続する別 ADR で扱う）。
- iOS および Android のネイティブコンパニオンアプリ本体の実装（本 ADR は接続先となるオープンプロトコルのみを定める）。
- mDNS（`_voxid-audio._udp.local.`）による LAN 内自動ディスカバリの v1 実装。
- インターネット越し（NAT 越え、STUN/TURN、リレーサーバー）の音声伝送。
- 既存のミキサーセンド操作（`voxid send`、`crates/voxid-cli/src/mixer_cmd.rs:126`）の削除や破壊的変更。
- `CaptureBridgePool` のオーディオスレッド側消費ループにおける動的メモリ確保やブロッキングロックの追加。
- ネットワーク経由でのミキサー設定変更やリモート制御 API（制御はローカル IPC と `LocalBridgeServer` に限定する）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に追加する設定型と定数を以下に示す。

```rust
pub const DEFAULT_NETWORK_MEDIA_PORT: u16 = 19_850;
pub const DEFAULT_NETWORK_CONTROL_PORT: u16 = 19_851;
pub const DEFAULT_JITTER_MS: u16 = 20;
pub const MIN_JITTER_MS: u16 = 5;
pub const MAX_JITTER_MS: u16 = 200;
pub const DEFAULT_MAX_NETWORK_SENDERS: usize = 8;
pub const HARD_MAX_NETWORK_SENDERS: usize = 16;

/// Root `[network_audio]` configuration stored in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkAudioConfig {
    /// Disabled by default (ADR 0157 consistent).
    #[serde(default)]
    pub enabled: bool,
    /// Explicit bind IP address; defaults to loopback (`127.0.0.1`).
    #[serde(default = "default_network_bind_addr")]
    pub bind_addr: String,
    /// UDP port for the binary media plane.
    #[serde(default = "default_network_media_port")]
    pub media_port: u16,
    /// TCP port for authenticated control and pairing handshakes.
    #[serde(default = "default_network_control_port")]
    pub control_port: u16,
    /// Maximum concurrent authenticated senders (`1..=HARD_MAX_NETWORK_SENDERS`).
    #[serde(default = "default_max_network_senders")]
    pub max_senders: usize,
    /// Explicit opt-in for unencrypted UDP on a trusted LAN (emits warnings).
    #[serde(default)]
    pub allow_plaintext_lan: bool,
    /// Maximum accepted packets per second per authenticated sender.
    #[serde(default = "default_max_packets_per_sec")]
    pub max_packets_per_sec: u32,
}

/// Added variant on `InputSourceKind`.
pub enum InputSourceKind {
    // ... existing 7 variants ...
    Network,
}

/// Per-input configuration when `source_kind == InputSourceKind::Network`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSourceConfig {
    /// Logical stream identifier negotiated during pairing/control handshake.
    pub network_stream_id: u32,
    /// Optional per-source UDP port override (`None` uses shared `media_port`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Jitter buffer target depth in milliseconds (`5..=200`, default `20`).
    #[serde(default = "default_jitter_ms")]
    pub jitter_ms: u16,
}
```

新規モジュール `crates/voxid/src/network_audio/wire.rs`（仮）に定義するメディアフレームヘッダと定数を以下に示す。

| オフセット | サイズ | フィールド | 型 | 値と制約 |
| --- | --- | --- | --- | --- |
| `0` | `4` | `magic` | `[u8; 4]` | 固定値 `b"VXAU"` |
| `4` | `2` | `version` | `u16` | 初期値 `1`（不一致は破棄） |
| `6` | `2` | `flags` | `u16` | bit 0-2: コーデック（`0=f32le`, `1=i16le`, `2=opus`）、bit 3: モノラル/ステレオ、bit 4: AEAD 暗号化あり |
| `8` | `4` | `stream_id` | `u32` | 認証済みセッションに割り当てられた ID |
| `12` | `4` | `seq` | `u32` | 送信パケットごとの単調増加シーケンス番号 |
| `16` | `8` | `timestamp_frames` | `u64` | 送信側サンプルクロック基準のフレーム位置 |
| `24` | `2` | `payload_len` | `u16` | ペイロード長（暗号化時はタグ 16B を除く） |

```rust
pub const NET_AUDIO_MAGIC: [u8; 4] = *b"VXAU";
pub const NET_AUDIO_VERSION: u16 = 1;
pub const NET_AUDIO_HEADER_BYTES: usize = 26;
pub const NET_AUDIO_AEAD_TAG_BYTES: usize = 16;
pub const MAX_UDP_DATAGRAM_BYTES: usize = 1500;
pub const DEFAULT_SENDER_DATAGRAM_BYTES: usize = 1200;
pub const REPLAY_WINDOW_PACKETS: u32 = 64;

pub const FLAG_CODEC_MASK: u16 = 0b0000_0111;
pub const FLAG_CODEC_PCM_F32LE: u16 = 0;
pub const FLAG_CODEC_PCM_I16LE: u16 = 1;
pub const FLAG_CODEC_OPUS: u16 = 2;
pub const FLAG_STEREO: u16 = 1 << 3;
pub const FLAG_ENCRYPTED: u16 = 1 << 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioPacketHeader {
    pub version: u16,
    pub flags: u16,
    pub stream_id: u32,
    pub seq: u32,
    pub timestamp_frames: u64,
    pub payload_len: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayWindow {
    highest_seq: u32,
    bitmap: u64,
    initialized: bool,
}
```

## CLI の呼び出しとヘルプ

受信サーバーの運用とペアリング用に `voxid server` サブコマンドを追加する。
一方、PC 間送信の呼び出し名については、既存の `voxid send` がミキサーセンド操作（[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L65-L69)、[ADR 0010](0010-cli-mixer-group-send-commands.md)）と衝突する。
そのため、既存の `voxid send` との後方互換性を維持し、本 ADR ではネットワーク送信コマンドを `voxid server send` として配置する。

```text
voxid server start [--bind <IP>] [--media-port <PORT>] [--control-port <PORT>] [--allow-plaintext-lan]
voxid server stop
voxid server status [--json]
voxid server pair [--input <INPUT_ID>] [--ttl-secs <SECS>] [--qr]
voxid server send --to <HOST:PORT> --source <INPUT_ID> --token-env <VAR> [--codec <pcm-f32|pcm-i16|opus>] [--jitter-ms <MS>]
```

実行例を以下に示す。

```sh
$ voxid server start --bind 192.168.1.10 --media-port 19850 --control-port 19851
$ voxid server pair --input remote-mic --ttl-secs 120 --qr
$ voxid server status
$ VOXID_NET_TOKEN="<token>" voxid server send --to 192.168.1.10:19851 --source mic-1 --token-env VOXID_NET_TOKEN
$ voxid server stop
```

`voxid server --help` が表示する文面を以下に示す。

```text
Manage the LAN network audio receiver server and remote stream senders

Usage: voxid server <COMMAND>

Commands:
  start   Start the network audio receiver on an explicit interface
  stop    Stop the network audio receiver
  status  Show receiver state, active streams, warnings, and OS permission hints
  pair    Generate a one-time pairing token/PIN (and optional QR payload)
  send    Stream a local input source to a remote voxid receiver over LAN UDP
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid server send --help` が表示する文面を以下に示す。

```text
Stream a local input source to a remote voxid receiver over LAN UDP

Usage: voxid server send [OPTIONS] --to <HOST:PORT> --source <INPUT_ID> --token-env <VAR>

Options:
      --to <HOST:PORT>      Remote receiver control address (host:control_port)
      --source <INPUT_ID>   Local input device id to capture and stream
      --token-env <VAR>     Environment variable holding the pairing token
      --codec <CODEC>       Media payload codec [default: pcm-i16] [possible values: pcm-f32, pcm-i16, opus]
      --jitter-ms <MS>      Requested receiver jitter hint in ms (5..=200) [default: 20]
  -h, --help                Print help
```

秘密トークンがシェル履歴やプロセス引数一覧（`ps`）に露出しないよう、送信 CLI は `--token <VALUE>` 引数を持たず、環境変数名を受け取る `--token-env <VAR>` のみを提供する。

## 不変条件

- `I1`: `NetworkAudioConfig` の既定値は `enabled == false`、`bind_addr == "127.0.0.1"`、`allow_plaintext_lan == false`、かつ `max_senders <= HARD_MAX_NETWORK_SENDERS`（`16`）であり、明示的な設定なしでは LAN インタフェースへソケットを開かない。
- `I2`: 受信データグラムは、長さ `< 26` または `> 1500` バイト、`magic != b"VXAU"`、`version != 1`、未知のコーデックフラグ、`payload_len` と実バイト数の不一致、未知の `stream_id`、または AEAD 認証失敗のいずれかを満たす場合、状態変更およびヒープ確保なしで破棄される。
- `I3`: 認証ハンドシェイクはペアリングトークンを定数時間比較で検証し、不一致または空トークン、および同時送信元数が `max_senders` に達した状態での新規接続を常に拒否し、アクティブ送信元では `REPLAY_WINDOW_PACKETS`（`64`）内の重複および古すぎる `seq` を破棄する。
- `I4`: ジッタバッファは `jitter_ms` を `5..=200` ms のみ受理し（範囲外は設定検証でエラーにする）、固定上限のメモリで順序入れ替えを吸収し、欠落パケットでは `0.0` へ減衰する有界の PLC 出力を生成し、非有限の `f32` サンプルを `0.0` にサニタイズする。
- `I5`: ネットワーク受信経路は送信側と受信側のクロック差を `CaptureProducer` の ASRC へ橋渡しし、`voxid-net-rx` 側でのレート制限超過パケット破棄と `CaptureBridgePool` のオーディオスレッド消費側でのゼロヒープ確保を維持する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 既定の `NetworkAudioConfig::default()` | `enabled == false`、`bind_addr == "127.0.0.1"`、`allow_plaintext_lan == false` であり、起動時に UDP/TCP を待ち受けない | I1 |
| 空の UDP データグラム（0 バイト）および 25 バイトのデータグラム | 状態変更やパニック、ヒープ確保なしで破棄される | I2 |
| ちょうど 1500 バイトで正当なヘッダとペイロード長を含むデータグラム（暗号化時はタグ込み） | 復号および認証へ進み、上限超過として破棄されない | I2 |
| 1501 バイトのデータグラム（上限を 1 バイト超過） | 復号およびメモリ確保を行わず破棄される | I2 |
| 未知の `stream_id` または 1 ビット改ざんされた AEAD タグ | 状態を変更せず、カウンタ更新のみで破棄される | I2 |
| 空トークンまたは 1 バイト違いのペアリングトークンでのハンドシェイク | 認証エラーで拒否され、送信元スロットが消費されない | I3 |
| 送信元がちょうど `max_senders` 件の状態で新規ハンドシェイク | 上限超過で拒否され、既存送信元の音声は継続する | I3 |
| 同一 `seq` の重複再送、および `highest_seq - 64` 以前の遅延パケット | リプレイウィンドウで破棄され、ジッタバッファを上書きしない | I3 |
| `seq` が `10, 12, 11` の順で到着（`jitter_ms = 20` 相当内） | `10, 11, 12` の順に整列して再生される | I4 |
| `jitter_ms = 4` または `jitter_ms = 201` の設定 | 範囲外エラーとして検証で拒否される（`5` と `200` は受理） | I4 |
| 連続パケット欠落（100 ms 無音区間）および `f32::NAN` を含む PCM | ホールド後に線形フェードで `0.0` に収束し、`NaN` は `0.0` になる | I4 |
| `max_packets_per_sec`（既定 2000）を 1 パケット超過するバースト | 超過パケットを破棄し、既存スロットおよびオーディオスレッドを保護する | I5 |

## 受けいれ条件

- `A1`（機能条件 / 認証と境界保護）: 既定無効、明示バインド、定数時間トークン検証、`max_senders` 上限、`MAX_UDP_DATAGRAM_BYTES = 1500`、未知 `stream_id` のゼロ確保破棄、リプレイウィンドウ、およびレート制限が自動テストで検証されること。
- `A2`（機能条件 / ジッタ吸収と PLC）: ループバック UDP テストで、`jitter_ms = 20` 設定下のパケット順序入れ替え（`10, 12, 11` 等）が正しい順序に復元され、パケット損失時に滑らかなフェードアウトで `0.0` へ減衰しクリック発散や `NaN` 混入を起こさないこと。
- `A3`（機能条件 / ASRC クロックドリフト追従とリアルタイム性）: 公称 48 kHz から +100 ppm および -100 ppm ずれた模擬送信レートでの連続ループバック送信において、`CaptureProducer` の ASRC がリング残量を目標値付近に保って xrun を発生させず、オーディオスレッド側の消費処理でヒープ確保が 0 回であること。
- `A4`（実機確認条件 / LAN およびモバイル）: 実機の LAN 環境における PC 間（`voxid server send`）の音声伝送と、iOS または別端末クライアント（ネイティブプロトコル試作、または後続 ADR のブラウザ送信）からの入力遅延、OS ファイアウォールおよびローカルネットワーク権限の案内表示を確認すること。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0169_i<番号>_<内容>` および `adr0169_a<番号>_<内容>` とする。

- `crates/voxid/tests/adr0169_network_audio_wire.rs`（新規単体テスト）:
  - `adr0169_i1_defaults_disabled_and_loopback_only`: `NetworkAudioConfig::default()` が `enabled == false`、`bind_addr == "127.0.0.1"`、`allow_plaintext_lan == false` であること、および `jitter_ms` の境界値（`4`、`5`、`200`、`201`）を検証する。
  - `adr0169_i2_header_and_datagram_bounds`: 0 バイト、25 バイト、1500 バイト、1501 バイト、不正 `magic`、未対応 `version`、未知コーデック、`payload_len` 不一致、および AEAD タグ改ざんの拒否を検証する。
  - `adr0169_i3_replay_window_and_constant_time_auth`: `ReplayWindow` の重複 `seq` 拒否、64 パケット境界（`highest - 63` 受理、`highest - 64` 拒否）、`u32::MAX` ラップアラウンド、および空/不正トークンの定数時間拒否を検証する。
- `crates/voxid/tests/adr0169_network_audio_loopback.rs`（新規ループバック UDP 結合テスト）:
  - `adr0169_i2_i3_a1_auth_max_senders_unknown_stream_and_rate_limit`: 認証失敗の拒否、`max_senders` 上限境界、未知 `stream_id` の破棄（`CountingAllocator` による確保 0 回確認）、および `max_packets_per_sec` 超過破棄を検証する。
  - `adr0169_i4_a2_jitter_reorder_and_plc_fade_to_silence`: ループバック UDP 上で順序入れ替えパケットを復元し、欠落時にホールドと線形フェードアウトで `0.0` に収束し、`NaN`/`Inf` が `0.0` へサニタイズされることを検証する。
  - `adr0169_i5_a3_asrc_drift_compensation_and_zero_alloc_audio_thread`: +100 ppm および -100 ppm の模擬送信クロックに対して ASRC が xrun 0 回で追従し、`CaptureBridgePool` の消費処理で `CountingAllocator` が 0 回であることを検証する。
- 手動確認（`A4`）:
  - 同一 LAN 上の 2 台の PC で `voxid server start --bind <LAN-IP>`、`voxid server pair --input remote-mic`、および `voxid server send --to <LAN-IP>:19851 --source <id> --token-env VOXID_NET_TOKEN` を実行し、音声到達と `voxid server status` の遅延および権限案内を確認する。
  - macOS、Windows、および iOS の各環境でファイアウォールとローカルネットワーク権限ダイアログの挙動を確認し、結果を検証記録に残す。

## トレードオフ

- **ネットワーク送信コマンドの命名（`voxid server send` vs `voxid send`）**:
  既存の `voxid send` がミキサーセンド操作（[crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L65-L69)、[ADR 0010](0010-cli-mixer-group-send-commands.md)）に割り当てられているため、そのまま追加すると破壊的な衝突を起こす。
  `voxid server send` へ配置することで既存スクリプトとテストの互換性を保てる一方、サーバー管理と送信機能が同じサブコマンド群に並ぶ。
- **制御プレーンとメディアプレーンの分離**:
  TCP/TLS の制御プレーンと UDP のメディアプレーンに分けることで、実装規模は単一 TCP ストリームより増える。
  しかし、TCP のヘッドオブラインブロッキングを避けて音声遅延を数ミリ秒〜数十ミリ秒台に保ちつつ、認証と鍵交換を確実に完了できる。
- **ブラウザ送信の後続 ADR 分離**:
  iOS Safari 向けの HTTPS/WebSocket 送信を v1 から切り離すことで、自己署名証明書生成や端末での証明書信頼手順の複雑さが中核プロトコル設計に混ざるのを防げる。
  一方で、ブラウザだけで iPhone を無線マイクとして使う体験は後続 ADR の完了まで提供されない。
- **暗号化クレートのオプション feature 化**:
  現在のワークスペースは暗号クレートを持たないため（[Cargo.toml](../../Cargo.toml#L17-L25)）、既定必須の AEAD と TLS を実装するには依存追加が必要になる。
  これを `network-audio` feature の背後に閉じることで、既定ビルドや `wasm32` 試用ビルドの依存肥大化を防げる。
- **平文 LAN オプションのリスク**:
  `allow_plaintext_lan = true` を許すと、同一 LAN 上の盗聴やパケット改ざんのリスクが生じる。
  そのため、既定値を `false` にして明示的な設定変更と常時警告を要求し、開発検証や完全に隔離された専用 LAN での利用に限定する。

## 参考文献

- [ADR 0010: CLI ミキサー、グループ、センドコマンド](0010-cli-mixer-group-send-commands.md)
- [ADR 0025: 異種クロック入力間の適応型サンプルレート追従 (ASRC) と最小リング充填量の維持](0025-adaptive-asrc-for-async-inputs.md)
- [ADR 0157: macOS ドライバ導入、LocalBridgeServer、および CoreAudio 境界検証のセキュリティ強化](0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md)
- [ADR 0162: 常駐デーモンライフサイクルとヘッドレス永続化](0162-resident-daemon-lifecycle-and-headless-persistence.md)
- [ADR 0166: バイナリ IPC フレーミングと差分ライブコミットの導入](0166-binary-ipc-and-live-diff-commit.md)
