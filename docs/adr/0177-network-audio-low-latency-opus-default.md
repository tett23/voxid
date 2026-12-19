# ADR 0177: ネットワーク音声の既定 Opus 圧縮、低負荷低遅延プロファイル、および受信フォーマット自動検出

Status: accepted-pending {"depends":["docs/adr/0169-network-audio-server-and-remote-sources.md","docs/adr/0171-wan-collab-opus-fec-and-zero-config-traversal.md","docs/adr/0172-headless-server-audio-distribution-and-mix-minus.md"]}

## 文脈

voxid のネットワーク音声基盤は、3 つの先行 ADR によって段階的に設計されている。
[ADR 0169](0169-network-audio-server-and-remote-sources.md) は LAN 向けの受信サーバーと `voxid server send` を定め、[ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) は WAN コラボ配信と Opus In-Band FEC を定め、[ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) はヘッドレスサーバーの送信バスと 3 層サイマルキャストを定めた。

しかし、これら 3 つの ADR の間では、LAN 送信の既定コーデック、Opus エンコーダの CPU 負荷と遅延の上限パラメータ、および受信側のフォーマット自動検出規約が統一されていない。
とくに [ADR 0169](0169-network-audio-server-and-remote-sources.md) は `voxid server send` の既定を非圧縮の `pcm-i16` とし、Opus を将来のオプション機能に先送りしている。
そのため、LAN 上であっても帯域消費が大きくなり、無線 LAN 環境でのパケット損失やジッタ悪化を招きやすい。

指示者は `v1.0.0-rc.3` において、2 つの要件を明確化した。
第 1 の要件は、ネットワークへ送出する音声を原則として圧縮状態で送り、CPU 負荷が高くなりすぎず遅延もほとんど増えない設定を既定にすることである。
第 2 の要件は、受信側が送信元の音声フォーマットを手動設定に頼らず自動で検出することである。

本 ADR は、採択後の変更不可な先行 ADR（[ADR 0169](0169-network-audio-server-and-remote-sources.md)、[ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md)、および [ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md)）を書き換えずに補足および上書きする設計を定める。
具体的には、全ネットワーク送出経路での Opus 既定化、用途別の低負荷低遅延プロファイル（`LanLowLatency` と `WanResilient`）、非リアルタイム送信スレッドと暫定ベンチマーク予算、および受信側のフォーマット自動検出規約を規定する。

## 調査した事項

提案用 worktree `.worktrees/adr-proposals`（HEAD コミット `3cea6d714a82e1b1fdefef72cd6a3c7981445766`）と一次仕様を調査し、以下の事実を確認した。

- **[ADR 0169](0169-network-audio-server-and-remote-sources.md) の LAN 既定コーデックとパケット形式**:
  293 行目の `voxid server send --help` では `--codec` の既定値が `pcm-i16` であり、`possible values` は `pcm-f32, pcm-i16, opus` である。
  86 行目から 87 行目および 193 行目から 220 行目では、26 バイト固定長の `VXAU` ヘッダに `FLAG_CODEC_MASK = 0b0000_0111`（`0=f32le`、`1=i16le`、`2=opus`）、`FLAG_STEREO = 1 << 3`、および `FLAG_ENCRYPTED = 1 << 4` が定義されている。
  90 行目から 91 行目および 210 行目から 211 行目では `MAX_UDP_DATAGRAM_BYTES = 1500` と `DEFAULT_SENDER_DATAGRAM_BYTES = 1200` が定められている。
  69 行目から 74 行目では受信側が専用非リアルタイムスレッド `voxid-net-rx` で動作して `CaptureProducer::push_stereo_frames` へ渡す設計である。
- **[ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) の Opus 設定と RFC 6716 制約**:
  60 行目から 77 行目および 184 行目から 227 行目では、`network-opus` feature の下で 48 kHz、`frame_ms`（`10` または既定 `20` ms）、`voice`（`32..=48 kbps`、`OPUS_APPLICATION_VOIP`、In-Band FEC 既定有効）、および `stereo_hq`（`64..=128 kbps`、`OPUS_APPLICATION_AUDIO`）が定義されている。
  一方で、同ファイルの `OpusConfig`（218 行目から 227 行目）にはエンコーダの `complexity` フィールドおよび LAN 向け低遅延プロファイルの区別が存在しない。
  38 行目では、RFC 6716 Section 4.2.5 に従い、SILK レイヤの LBRR（In-Band FEC）は 10、20、40、または 60 ms の SILK または Hybrid フレームでのみ動作し、CELT のみのフレームでは生成されないことが確認されている。
- **[ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) の送信スレッドとサイマルキャスト**:
  246 行目から 251 行目の `NetworkOutputCodec` は既に `#[default] Opus`（選択肢は `Opus`、`PcmI16`、`PcmF32`）を採用している。
  100 行目から 127 行目および 219 行目から 224 行目では、専用非リアルタイム送信スレッド `voxid-net-tx` が `20 ms`（48 kHz で `960` フレーム）ウィンドウごとに処理し、3 層サイマルキャスト有効な `Publish` バスでは購読者数 `N` によらず 1 フレームあたり 3 回（`Low` 32 kbps モノラル、`Mid` 64 kbps ステレオ、`High` 128 kbps ステレオ）、単層 `MixMinus` バスでは 1 回（48 kbps モノラル）だけエンコードする。
  118 行目では、`PcmI16` と `PcmF32` はサイマルキャスト対象外として生 PCM 送出に限定されている。
- **ワークスペース依存と予算一覧**:
  [Cargo.toml](../../Cargo.toml#L1-L25) の依存には、現時点で Opus、AEAD、TLS、および WebRTC のクレートは含まれていない。
  [docs/budgets.md](../budgets.md#L1-L10) には CI 実行時間、テストスキップ数、Clippy warning 数、および rustfmt 差分の 4 予算が登録されており、ネットワーク音声エンコードの CPU 時間および遅延予算はまだ登録されていない。
- **Opus 仕様（RFC 6716 および libopus）**:
  `libopus` の `OPUS_SET_COMPLEXITY` は `0..=10` の整数を受け取り、ライブラリ初期化時の既定値は最大の `10` である。
  `OPUS_APPLICATION_RESTRICTED_LOWDELAY` は SILK レイヤを無効化して CELT のみで動作させ、48 kHz での `OPUS_GET_LOOKAHEAD` を `120` サンプル（`2.5 ms`）へ短縮する。
  対して `OPUS_APPLICATION_VOIP` と `OPUS_APPLICATION_AUDIO` は SILK リサンプリングと先読みを含み、48 kHz での `OPUS_GET_LOOKAHEAD` は `312` サンプル（`6.5 ms`）である。
  RFC 6716 Section 3.1 の TOC（Table-of-Contents）バイトは先頭 1 バイトに配置され、上位 5 ビット `config`（動作モード、帯域、およびフレーム長 `2.5`、`5`、`10`、`20`、`40`、`60` ms）、ビット 2（MSB 0 起算でビット 5、マスク `0x04`）のステレオフラグ `s`（`0` はモノラル、`1` はステレオ）、および下位 2 ビットのフレーム数符号 `c`（`0..=3`）を表す。

なお、対象実機（Apple Silicon、x86_64 デスクトップ、および Linux VPS 仮想 CPU）における `libopus` の実測エンコード時間、`complexity = 5` と `complexity = 10` の主観音質差および CPU 消費比、ならびに Wi-Fi 環境での `frame_ms = 5` と `10` のパケットオーバーヘッド影響は、実装前のため本 worktree では未確認である。

## 先行 ADR との関係

本 ADR は先行 3 ADR の決定を破棄せず、採択後に既存ファイルを書き換えることなく、既定値と共通規約を以下のとおり補足および更新する。
本 ADR が `accepted` になるまで、[ADR 0169](0169-network-audio-server-and-remote-sources.md)、[ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md)、および [ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) の本文は変更しない。

| 対象 | 先行 ADR の記述 | 本 ADR での変更と補足 |
| --- | --- | --- |
| LAN `voxid server send` の既定コーデック | [ADR 0169](0169-network-audio-server-and-remote-sources.md) 293 行目で `pcm-i16` が既定 | `opus` を既定に変更し、`pcm-i16` と `pcm-f32` を明示オプトインへ変更する |
| Opus の `complexity` | [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) と [ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) に規定なし | `0..=10` の範囲で既定値 `5` を全プロファイルで必須指定する |
| LAN 向け低遅延 Opus プロファイル | [ADR 0169](0169-network-audio-server-and-remote-sources.md) では将来の拡張点のみ記載 | `LanLowLatency`（`RESTRICTED_LOWDELAY`、`10 ms` 既定、`5 ms` 任意、FEC 無効）を定義する |
| WAN とサーバー向けプロファイル | [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) と [ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) で個別定義 | `WanResilient` として統合し、`complexity = 5` を共通適用する |
| LAN 送信スレッドの分離 | [ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) でサーバー出力用に `voxid-net-tx` を定義 | `voxid server send` を含む全ネットワーク送出を `voxid-net-tx` に統一する |
| 受信側のフォーマット自動検出 | [ADR 0169](0169-network-audio-server-and-remote-sources.md) にヘッダ定義はあるが切替規約なし | `VXAU` フラグ判別、制御折衝、SDP と TOC 検証、および境界切替を規定する |

## 用語の定義

本 ADR では、以降の記述で次の用語のみを用いる。

- **ネットワーク送出経路**: `voxid server send`（LAN UDP）、`WebRtcCollab`（WAN コラボ）、および `OutputTargetKind::Network`（ヘッドレスサーバー配信と WHIP）のすべてを指す。
- **`LanLowLatency` プロファイル**: パケット損失の少ない LAN 向けに、`OPUS_APPLICATION_RESTRICTED_LOWDELAY` と短いフレーム長で遅延を最小化する Opus 設定である。
- **`WanResilient` プロファイル**: インターネット越しや無線区間の損失耐性を優先し、`OPUS_APPLICATION_VOIP` または `OPUS_APPLICATION_AUDIO` と In-Band FEC を用いる Opus 設定である。
- **アルゴリズム遅延**: フレーム長とエンコーダの先読み長（ルックアヘッド）の和で表される、コーデック固有の理論遅延である。
- **フォーマット自動検出**: 受信側が事前設定なしで、制御折衝、`VXAU` ヘッダ、`SDP`、または Opus TOC バイトからコーデック、チャンネル数、およびフレーム長を判別してデコード経路を選択する仕組みである。
- **暫定予算目標**: `v1.0.0-rc.3` 実装時のベンチマークで測定および確定する目標値であり、[docs/budgets.md](../budgets.md) に登録済みの強制予算とは区別する。

## 実装すること

本 ADR では、低負荷かつ低遅延の圧縮送出と手動設定不要の受信互換を実現するため、以下の 4 つの構成要素を実装する。

### 1. 全ネットワーク送出での Opus 既定化と PCM の明示オプトイン

すべてのネットワーク送出経路において、圧縮コーデックである Opus を既定とする。
[ADR 0169](0169-network-audio-server-and-remote-sources.md) の `voxid server send` では `--codec` の既定値を `pcm-i16` から `opus` へ変更し、[ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) の `NetworkOutputCodec`（既定 `Opus`）および [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) の `WebRtcCollab` と方針を完全に揃える。

非圧縮の `pcm-f32` および `pcm-i16` は削除せず、同一データセンター内の低ジッタ専用回線やロスレス収録用途の明示オプトインとして保持する。

この既定変更により、ペイロード帯域消費が大幅に減少する。
たとえば 48 kHz ステレオ `pcm-i16` の約 `1536 kbps`（`i16` で 1 サンプル 2 バイト×2ch×48000 Hz）に対して、既定の `LanLowLatency` ステレオ Opus は `96 kbps` となり、ペイロード帯域を約 1/16 に削減できる。

依存隔離のため、Opus 実装は引き続きオプション feature `network-opus` の背後に置き、既定ビルドおよび `wasm32` ビルドへの依存波及を防ぐ。

ただし、`network-audio` feature を有効にして `network-opus` を無効にしたビルドで既定の Opus 送出が要求された場合、暗黙に `pcm-i16` へフォールバックすることは禁止する。
代わりに、実行時エラーとして `network-opus` feature を有効化したビルドが必要である旨、または `--codec pcm-i16` などの非圧縮指定を求める案内を即座に返す。

### 2. 低 CPU 負荷と低遅延を両立する Opus プロファイル設計

すべての Opus エンコーダは、初期化時に `OPUS_SET_COMPLEXITY` を明示的に呼び出し、既定値 `complexity = 5`（許容範囲 `0..=10`）を適用する。
`libopus` の内部既定値は最大の `10` であり、そのまま使うと `8..=10` の急峻な CPU 消費増大領域へ入って複数ストリーム運用やノート PC の発熱とファン騒音を悪化させる。
`complexity = 5` を既定に選ぶことで、高い知覚品質を保ちながら最上位設定に比べて計算コストを大幅に抑え、必要な利用者だけが設定または CLI で `0..=10` の範囲に調整できるようにする。

フレーム長、アプリケーションモード、ビットレート、および In-Band FEC は、伝送環境に応じて次の 2 プロファイルへ分離する。

| プロファイル | 対象経路 | アプリケーションモード | `frame_ms`（許容 / 既定） | 先読み遅延（48 kHz） | アルゴリズム遅延（既定時） | 既定ビットレート | `inband_fec` 既定 | `complexity`（既定 / 許容） |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `LanLowLatency` | [ADR 0169](0169-network-audio-server-and-remote-sources.md) の LAN `voxid server send` | `OPUS_APPLICATION_RESTRICTED_LOWDELAY` | `5` または `10` / 既定 `10` | `2.5 ms`（`120` サンプル） | `12.5 ms`（`5 ms` 選択時は `7.5 ms`） | ステレオ `96 kbps` またはモノラル `48 kbps` | `false` | `5` / `0..=10` |
| `WanResilient`（音声） | [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) `voice`、[ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) `MixMinus` および `Low` | `OPUS_APPLICATION_VOIP` | `10` または `20` / 既定 `20`（サイマルキャストは `20` 固定） | `6.5 ms`（`312` サンプル） | `26.5 ms`（`10 ms` 選択時は `16.5 ms`） | モノラル `48 kbps`（`voice`: `32..=48`、`Low`: `24..=32`） | `true` | `5` / `0..=10` |
| `WanResilient`（高品質） | [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) `stereo_hq`、[ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) `Mid`、`High`、`Whip` | `OPUS_APPLICATION_AUDIO` | `10` または `20` / 既定 `20`（サイマルキャストは `20` 固定） | `6.5 ms`（`312` サンプル） | `26.5 ms`（`10 ms` 選択時は `16.5 ms`） | ステレオ `128 kbps`（`Mid`: `64 kbps`） | `stereo_hq`: `true`、`Mid`/`High`/`Whip`: `false` | `5` / `0..=10` |
| `PcmOptIn` | 同一 DC またはロスレス収録の明示指定 | 非圧縮（`pcm-i16` または `pcm-f32`） | パケット分割は `1200 B` 以下 | `0 ms` | パケット化遅延のみ | ステレオ `1536 kbps`（`i16`）または `3072 kbps`（`f32`） | 非該当 | 非該当 |

`LanLowLatency` は、有線 LAN や良好なローカル無線 LAN での低遅延伝送を狙い、`OPUS_APPLICATION_RESTRICTED_LOWDELAY` によって SILK レイヤの `6.5 ms` 先読みを回避する。
既定フレーム長を `10 ms` にすることで、アルゴリズム遅延を `12.5 ms` に抑えつつ、1 秒あたりの UDP パケット数を `100` pkt/s（`5 ms` 選択時は `200` pkt/s）に留めてヘッダと暗号化のオーバーヘッドを抑制する。
`5 ms` フレーム（アルゴリズム遅延 `7.5 ms`）は、有線 LAN でさらなる低遅延を求める場合の任意選択肢とする。
ただし `RESTRICTED_LOWDELAY` は CELT のみで動作するため、RFC 6716 Section 4.2.5 の制約上 SILK の LBRR（In-Band FEC）は利用できず、既定では `inband_fec = false` とする。

一方、`WanResilient` は [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) および [ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) と整合し、既定 `frame_ms = 20`（48 kHz で `960` サンプル）を維持する。
`20 ms` フレームは、RFC 6716 Section 4.2.5 に基づく SILK および Hybrid の In-Band FEC（LBRR）と 3 層サイマルキャストの共通ウィンドウに必要であり、パケット送信レートも `50` pkt/s に抑えられる。
アルゴリズム遅延は `26.5 ms` となり `LanLowLatency` 既定値より `14.0 ms` 長いが、インターネット回線やモバイル網での音途切れ耐性を優先する明確なトレードオフである。
なお、各経路の `inband_fec` 既定値は、`LanLowLatency` が `false`、`WanResilient` の `voice` と `stereo_hq`（[ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md)）および `MixMinus` とサイマルキャスト `Low`（[ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md)）が `true`、サイマルキャスト `Mid` と `High` および `Whip`（[ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md)）が `false` である。
ただし `stereo_hq`、`Mid`、および `High` では `OPUS_APPLICATION_AUDIO` が CELT のみを選択する区間で LBRR が付かないため、[ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) のとおり損失補完は Hybrid 区間の LBRR と Opus PLC で担う。

### 3. 非リアルタイム送信スレッド、ゼロ確保、および暫定ベンチマーク予算

LAN 送信（`voxid server send`）およびサーバー出力（[ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md)）のすべてにおいて、Opus エンコード、モノラルダウンミックス、AEAD 暗号化、およびソケット I/O を専用の非リアルタイム送信スレッド `voxid-net-tx` へ分離する。
オーディオスレッドは、既存の `SharedRing` を再利用した事前確保 SPSC 出力リングへ PCM フレームを書き込むだけとし、エンコード呼び出し、ロック待ち、およびヒープ確保を一切行わない。
`voxid-net-tx` および `voxid-net-rx` でも、エンコーダおよびデコーダの状態構造体と入出力スクラッチバッファはセッション確立時に事前確保し、定常パケットループでのヒープ確保を 0 回に保つ。

CPU 負荷の見積もりでは、[ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) のサイマルキャスト構成に伴うエンコーダ個数を明示的に考慮する。
`voxid server send` や単層の `MixMinus` バスでは 1 ストリームあたり 1 エンコーダしか動作しないが、3 層サイマルキャストが有効な `Publish` バスでは購読者数が 1 人であっても `Low`、`Mid`、および `High` の 3 エンコーダが毎 `20 ms` ウィンドウで各層につき 1 回ずつ（合計 3 回）動作する。
そのため、サーバーの総エンコード CPU 負荷は購読者数 `N` ではなく、バス数 `M` と各バスの有効層数の総和に比例する。

`v1.0.0-rc.3` 実装時の実測ベンチマーク向けに、以下の暫定予算目標を定める。
これらはまだ未計測の設計目標であり、実装後に `docs/benchmarks/` へ実測値を記録し、CI 再現可能な指標のみを [docs/budgets.md](../budgets.md) へ昇格させる。

| 暫定指標 | 対象プロファイル | 暫定目標値 | 計測条件の前提 |
| --- | --- | --- | --- |
| 単一ストリーム平均 CPU 使用率 | `LanLowLatency`（`complexity = 5`、ステレオ `96 kbps`、`10 ms`） | 1 論理コアあたり `<= 3%`（上限目安） | 48 kHz 連続 60 秒、リリースビルド |
| 1 フレームあたりエンコード時間（p99） | `LanLowLatency`（`10 ms` フレーム） | `<= 1.0 ms` | フレーム長の 10% 以下に収め、ジッタ余裕を確保 |
| 1 フレームあたりエンコード時間（p99） | `WanResilient` 単層（`20 ms` フレーム） | `<= 2.0 ms` | `complexity = 5`、リリースビルド |
| サイマルキャスト 1 バス合計エンコード時間（p99） | `WanResilient` 3 層（`Publish` バス、3 エンコーダ合計） | `<= 5.0 ms` | `20 ms` ウィンドウの 25% 以下に収める |
| 送信側追加遅延（エンコード待ちとアルゴリズム遅延） | `LanLowLatency`（`10 ms` 既定 / `5 ms` 任意） | `<= 15.0 ms` / `<= 10.0 ms` | ネットワーク往復遅延およびジッタバッファを除く |
| オーディオスレッドおよび定常 TX/RX ループのヒープ確保 | 全プロファイル | `0` 回 | `CountingAllocator` による自動テストで確認 |

### 4. 受信側のフォーマット自動検出とセッション中切替

受信側は、送信元のコーデック種別やチャンネル数を利用者に手動指定させず、プロトコル経路ごとに以下で自動検出する。

LAN の `VXAU` データグラム（[ADR 0169](0169-network-audio-server-and-remote-sources.md)）では、2 段の仕組みでフォーマットを決定する。
第 1 に、制御プレーンの認証ハンドシェイクで双方が `supported_codecs`（例: `["opus", "pcm_i16le", "pcm_f32le"]`）を交換し、双方が Opus に対応していれば `opus` を優先折衝する。
第 2 に、メディアプレーンの各認証済みパケットについて、ヘッダの `flags` 内のコーデックビット（`FLAG_CODEC_MASK`、`0=pcm-f32le`、`1=pcm-i16le`、`2=opus`）および `FLAG_STEREO`（`0` はモノラル、`1` はステレオ）を参照し、ストリーム単位のデコーダへ自動で振り分ける。
`flags` の未定義ビット組み合わせ、未知のコーデック値、`payload_len` と実バイト数またはフレーム長境界との不整合（たとえば `pcm-f32le` ステレオで `payload_len % 8 != 0`、`pcm-i16le` ステレオで `payload_len % 4 != 0`）、および `MAX_UDP_DATAGRAM_BYTES`（`1500`）超過パケットは、パニックや状態変更やヒープ確保なしで破棄する。
また、`network-opus` が無効なビルドで `FLAG_CODEC_OPUS` パケットを受信した場合も同様に安全に破棄し、ドロップカウンタのみを更新して `voxid server status` へ通知する。

WebRTC、WAN、および WHIP の受信経路（[ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) および [ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md)）では、SDP のペイロードタイプとコーデックパラメータ（`opus/48000/2` を最優先し、未提示時のみオファー内の対応コーデックへ折衝）でセッション形式を決める。
さらに、受信した各 Opus パケットの先頭 TOC バイト（RFC 6716 Section 3.1）をデコード前に検査し、`config` から算出されるフレーム長と `c` フィールドから決まるフレーム数、およびステレオフラグ `s` を検証する。
総デコードサンプル数が 1 パケットあたりのフレーム上限 `MAX_OPUS_PACKET_FRAMES`（`960` サンプル、48 kHz の `20 ms` 相当であり `MAX_CAPTURE_FRAMES = 4096` の内側）を超える場合、未折衝のペイロードタイプである場合、または切り詰められた不正な TOC を含む場合は、そのパケットをパニックおよび定常処理でのヒープ確保なしで破棄する。

セッション途中に送信元がコーデックまたはチャンネルモードを切り替えた場合（たとえば `pcm-i16` モノラルから `opus` ステレオへの切替）、受信側は認証済みパケットの境界でのみ切替を受理する。
切替時は事前確保済みのデコーダ状態（`libopus` のデコーダ状態を保持する `OpusDecoder` および PCM 変換パス）へ切り替え、ジッタバッファ内の旧フォーマットの残余状態をリセットまたは排出する。
切替後の最初の有効フレームには短いフェードイン（`2 ms`）を適用してクリックノイズを防ぎ、非有限の `f32` サンプルは常に `0.0` へサニタイズする。
また、切替イベントは `voxid server status` が表示するストリームごとの検出フォーマット（コーデック、チャンネル数、推定 `frame_ms`）へ反映する。

## 実装しないこと

- 送信元の事前合意なしに、未対応の外部コーデック（AAC、FLAC、MP3、Vorbis など）をリアルタイムネットワークストリームとして自動検出およびデコードすること。
- `network-opus` feature 無効ビルドにおいて、Opus 既定送出の要求を暗黙の非圧縮 PCM 送信へ切り替えること。
- 既定ビルドおよび `wasm32` ビルドへ Opus ネイティブライブラリ依存を無条件に追加すること。
- オーディオスレッド内部での Opus エンコード、Opus デコード、フォーマット切替時のメモリ確保、およびブロッキングロック。
- 既存の [ADR 0169](0169-network-audio-server-and-remote-sources.md)、[ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md)、および [ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) の本文の直接書き換え（本 ADR が採択された後、必要に応じてステータス連携を行う）。
- 実装前の推測値だけで [docs/budgets.md](../budgets.md) に強制予算を追加すること。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に追加または拡張する設定型と定数を以下に示す。
[ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) の `OpusConfig` を拡張し、プロファイル識別子と `complexity` を統合する（`OpusPreset` の定義は [ADR 0171](0171-wan-collab-opus-fec-and-zero-config-traversal.md) をそのまま参照する）。

```rust
pub const DEFAULT_OPUS_COMPLEXITY: u8 = 5;
pub const MAX_OPUS_COMPLEXITY: u8 = 10;

pub const DEFAULT_LAN_OPUS_FRAME_MS: u16 = 10;
pub const OPTIONAL_LAN_OPUS_FRAME_MS: u16 = 5;
pub const DEFAULT_LAN_OPUS_STEREO_KBPS: u16 = 96;
pub const DEFAULT_LAN_OPUS_MONO_KBPS: u16 = 48;

pub const DEFAULT_WAN_OPUS_FRAME_MS: u16 = 20;
pub const MAX_OPUS_PACKET_FRAMES: usize = 960;
pub const DEFAULT_SWITCH_FADE_IN_MS: u16 = 2;

/// Reuse `NetworkOutputCodec` (`#[default] Opus`, `PcmI16`, `PcmF32`) from ADR 0172
/// instead of defining a duplicate enum for LAN senders.
pub type NetworkSenderCodec = NetworkOutputCodec;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpusProfile {
    #[default]
    LanLowLatency,
    WanResilient,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpusConfig {
    /// Selects encoder application mode, allowed frame sizes, and default FEC policy.
    #[serde(default)]
    pub profile: OpusProfile,
    /// `None` resolves from `profile` (`10` ms on `LanLowLatency`, `20` ms on `WanResilient`).
    /// Allowed explicit values: `5` or `10` for `LanLowLatency`; `10` or `20` for `WanResilient` (`20` only for simulcast).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_ms: Option<u16>,
    /// Encoder complexity (`0..=10`, default `5`). Always applied via `OPUS_SET_COMPLEXITY`.
    #[serde(default = "default_opus_complexity")]
    pub complexity: u8,
    /// `None` resolves from `profile` and path:
    /// `false` on `LanLowLatency` and simulcast `Mid`/`High`/`Whip`,
    /// `true` on `WanResilient` `voice`/`stereo_hq`/`MixMinus`/simulcast `Low`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inband_fec: Option<bool>,
    /// `None` uses `LanLowLatency` defaults (`96 kbps` stereo / `48 kbps` mono)
    /// or `WanResilient` mode defaults from ADR 0171/0172.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<OpusPreset>,
}

impl OpusConfig {
    pub fn resolved_frame_ms(&self) -> u16 {
        self.frame_ms.unwrap_or(match self.profile {
            OpusProfile::LanLowLatency => DEFAULT_LAN_OPUS_FRAME_MS,
            OpusProfile::WanResilient => DEFAULT_WAN_OPUS_FRAME_MS,
        })
    }

    pub fn resolved_inband_fec(&self, default_for_path: bool) -> bool {
        self.inband_fec.unwrap_or(default_for_path)
    }

    pub fn resolved_lan_bitrate_kbps(&self, channels: u8) -> u16 {
        match self.preset {
            Some(OpusPreset::Voice { bitrate_kbps })
            | Some(OpusPreset::StereoHq { bitrate_kbps }) => bitrate_kbps,
            None if channels <= 1 => DEFAULT_LAN_OPUS_MONO_KBPS,
            None => DEFAULT_LAN_OPUS_STEREO_KBPS,
        }
    }
}
```

[ADR 0172](0172-headless-server-audio-distribution-and-mix-minus.md) の `NetworkOutputConfig` には次のフィールドを追加し、サーバー出力バスでも `OpusProfile` と `complexity` を共通管理する。
`opus` が `None` の場合は、`WanResilient`（`complexity = 5`、`frame_ms = 20`、およびバス種別に応じた `inband_fec` 既定値）として解決する。

```rust
// Added field on `NetworkOutputConfig` (ADR 0172):
#[serde(default, skip_serializing_if = "Option::is_none")]
pub opus: Option<OpusConfig>,
```

受信側のフォーマット自動検出および制御折衝で用いる型を以下に示す。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireAudioCodec {
    #[serde(rename = "pcm_f32le")]
    PcmF32Le,
    #[serde(rename = "pcm_i16le")]
    PcmI16Le,
    Opus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectedAudioFormat {
    pub codec: WireAudioCodec,
    pub channels: u8,
    /// Frame duration in tenths of a millisecond (for example `25` = 2.5 ms, `100` = 10 ms).
    pub frame_duration_tenths_ms: Option<u16>,
    pub encrypted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodecNegotiation {
    /// Ordered preference list announced during control handshake (Opus first by default).
    pub supported_codecs: Vec<WireAudioCodec>,
    pub negotiated_codec: WireAudioCodec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketFormatError {
    UnknownCodecFlag,
    UnsupportedCodecInBuild,
    PayloadLengthMismatch,
    InvalidOpusToc,
    FrameExceedsBufferLimit,
    UnnegotiatedCodec,
}
```

## CLI の呼び出しとヘルプ

[ADR 0169](0169-network-audio-server-and-remote-sources.md) の `voxid server send` の既定値とオプションを以下のように更新する。
既存の `--to`、`--source`、および `--token-env` の互換性は維持し、平文トークン引数は引き続き持たない。

```text
voxid server send --to <HOST:PORT> --source <INPUT_ID> --token-env <VAR> [--codec <opus|pcm-i16|pcm-f32>] [--opus-profile <lan-low-latency|wan-resilient>] [--frame-ms <5|10|20>] [--complexity <0..=10>] [--jitter-ms <MS>]
```

実行例を以下に示す。

```sh
$ VOXID_NET_TOKEN="<token>" voxid server send --to 192.168.1.10:19851 --source mic-1 --token-env VOXID_NET_TOKEN
$ VOXID_NET_TOKEN="<token>" voxid server send --to 192.168.1.10:19851 --source mic-1 --token-env VOXID_NET_TOKEN --frame-ms 5 --complexity 5
$ VOXID_NET_TOKEN="<token>" voxid server send --to 10.0.0.2:19851 --source master --token-env VOXID_NET_TOKEN --codec pcm-i16
```

`voxid server send --help` が表示する文面を以下に示す。

```text
Stream a local input source to a remote voxid receiver over LAN UDP

Usage: voxid server send [OPTIONS] --to <HOST:PORT> --source <INPUT_ID> --token-env <VAR>

Options:
      --to <HOST:PORT>           Remote receiver control address (host:control_port)
      --source <INPUT_ID>        Local input device id to capture and stream
      --token-env <VAR>          Environment variable holding the pairing token
      --codec <CODEC>            Media payload codec [default: opus] [possible values: opus, pcm-i16, pcm-f32]
      --opus-profile <PROFILE>   Opus encoder profile [default: lan-low-latency] [possible values: lan-low-latency, wan-resilient]
      --frame-ms <MS>            Opus frame duration in ms (5 or 10 for lan-low-latency [default: 10]; 10 or 20 for wan-resilient [default: 20])
      --complexity <0..=10>      Opus encoder complexity (0 lowest CPU, 10 highest quality) [default: 5]
      --jitter-ms <MS>           Requested receiver jitter hint in ms (5..=200) [default: 20]
  -h, --help                     Print help
```

`voxid server status` の受信側表示では、ワイヤと折衝から観測したフォーマット（`codec`、`channels`、推定 `frame_ms`）およびフォーマット不一致による破棄件数を示す。
ローカルで送信中のストリームに対する送信側ステータス表示では、`codec`、`opus_profile`、`frame_ms`、および `complexity` を示す（送信者の `opus_profile` と `complexity` は受信側へは通知しない）。

## 不変条件

- `I1`: すべてのネットワーク送出経路（`voxid server send`、`WebRtcCollab`、および `OutputTargetKind::Network`）の既定コーデックは Opus であり、非圧縮の `pcm-f32` と `pcm-i16` は明示オプトイン時のみ選択され、`network-opus` feature 無効ビルドでの Opus 送出要求は暗黙の PCM フォールバックなしでエラー拒否される。
- `I2`: `OpusConfig` は `complexity` を `0..=10`（既定 `5`）のみ受理して初期化時に `OPUS_SET_COMPLEXITY` を必ず適用し、`LanLowLatency` は `frame_ms` を `5` または `10`（既定 `10`、`OPUS_APPLICATION_RESTRICTED_LOWDELAY`、ルックアヘッド `2.5 ms`、`inband_fec` 既定 `false`）のみ受理し、`WanResilient` は `frame_ms` を `10` または `20`（既定 `20`、サイマルキャスト時は `20` のみ）のみ受理する。
- `I3`: Opus エンコード、デコード、およびフォーマット切替に伴う処理は非リアルタイムスレッド（`voxid-net-tx` および `voxid-net-rx`）でのみ実行され、セッション確立後の定常処理およびオーディオスレッド側でのヒープ確保とブロック待ちは 0 回であり、送信エンコーダ呼び出し回数は購読者数ではなくバス数と有効層数で決まる。
- `I4`: 受信側の `VXAU` 処理は事前設定なしに認証済みパケットの `flags` コーデックビット（`0=pcm-f32le`、`1=pcm-i16le`、`2=opus`）と `FLAG_STEREO` からフォーマットを自動判別し、未知のコーデック値、未対応ビルド、`payload_len` と実バイト数またはフレーム境界との不整合、および `1500` バイト超過データグラムをパニックと状態破壊とヒープ確保なしで破棄する。
- `I5`: WebRTC、WAN、および WHIP の受信経路は SDP 折衝結果（`opus/48000/2` 優先）と各 Opus パケットの RFC 6716 TOC バイト（`config`、`s`、`c`）を毎パケット検証し、デコード出力が `MAX_OPUS_PACKET_FRAMES`（`960` サンプル、`MAX_CAPTURE_FRAMES = 4096` の内側）を超えるパケット、未折衝のコーデック、および壊れた TOC を持つパケットをパニックと定常処理でのヒープ確保なしで破棄する。
- `I6`: 制御折衝は双方が Opus に対応する場合に常に `opus` を選択し、認証済みセッション中のコーデックまたはチャンネル数の切替は検証済みパケット境界でのみバッファリセットと短時間フェードイン（`2 ms`）を伴って適用され、非有限の `f32` サンプルは常に `0.0` へサニタイズされる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `--codec` 省略の `voxid server send` および既定の `NetworkSenderCodec::default()` | `Opus` が選択され、非圧縮 PCM は送信されない | `I1` |
| `network-opus` 無効ビルドでの既定 `voxid server send`（`--codec` 省略） | 暗黙に `pcm-i16` へ切り替えず、明示的な feature 不足エラーを返す | `I1` |
| `complexity = 11` | 検証エラーとして拒否される（`0`、`5`、`10` は受理） | `I2` |
| `LanLowLatency` での `frame_ms = 20`、および `WanResilient` での `frame_ms = 5` | 検証エラーとして拒否される（前者は `5`/`10`、後者は `10`/`20` のみ受理） | `I2` |
| `LanLowLatency` で `OPUS_GET_LOOKAHEAD` を照会（48 kHz） | 既定 `complexity = 5` が適用され、ルックアヘッドが `120` サンプル（`2.5 ms`）である | `I2` |
| 3 層サイマルキャスト有効な `Publish` バスに `1`、`16`、`64` 人を接続 | エンコーダ呼び出しは `20 ms` あたり常に 3 回（単層 `MixMinus` と LAN 送出は 1 回）かつ定常確保 0 回 | `I3` |
| 事前フォーマット指定なしの受信サーバーへ `opus`、`pcm-i16le`、`pcm-f32le` のモノラルとステレオを順次送信 | すべて自動検出してデコードされ、切替境界で `2 ms` フェードインと状態リセットが走る | `I4, I6` |
| `VXAU` の `FLAG_CODEC_MASK` 値 `3..=7`、または `pcm-f32le` ステレオで `payload_len = 13` | パニックおよびヒープ確保なしで破棄され、既存ストリームが継続する | `I4` |
| `1501` バイトの `VXAU` データグラム（上限を 1 バイト超過） | デコードおよび状態更新を行わずに破棄される | `I4` |
| 空の Opus ペイロード、不正な TOC フレーム数コード `c = 3` かつ長さバイト欠落、または `MAX_OPUS_PACKET_FRAMES`（`960` サンプル）超過の不正フレーム宣言 | `PacketFormatError` として安全に破棄され、パニックしない | `I5` |
| 双方が `[pcm_i16le, opus]` を提示した制御ハンドシェイク | 提示順にかかわらず `opus` が折衝される | `I6` |
| `pcm-f32le` 入力に含まれる `f32::NAN` および `f32::INFINITY` | 出力時に `0.0` へサニタイズされる | `I6` |

## 受けいれ条件

- `A1`（既定 Opus 化と feature 境界）: 全ネットワーク送出経路（`voxid server send`、`WebRtcCollab`、`OutputTargetKind::Network`）が既定で Opus を選択し、`pcm-i16` と `pcm-f32` が明示オプトインで動作し、`network-opus` 無効ビルドで暗黙の PCM フォールバックなしにエラー拒否されることが自動テストで確認されること。
- `A2`（プロファイル、complexity、および低遅延性）: `complexity` の `0..=10` 境界検証、`OPUS_SET_COMPLEXITY` 既定 `5` の適用、`LanLowLatency`（`RESTRICTED_LOWDELAY`、ルックアヘッド `2.5 ms`、`5`/`10 ms`、FEC 既定無効）、および `WanResilient`（`10`/`20 ms`、サイマルキャスト `20 ms` 固定、音声 FEC 既定有効）が自動テストで確認されること。
- `A3`（受信自動検出と安全な切替）: ループバックテストで `opus`、`pcm-i16le`、`pcm-f32le`、モノラル、およびステレオを事前設定なしに自動検出でき、セッション中切替時のバッファリセットと `2 ms` フェードイン、制御折衝での Opus 優先、および不正 `flags`/TOC/長さ不整合のゼロ確保破棄が確認されること。
- `A4`（非 RT スレッド分離とゼロ確保）: `CountingAllocator` を用いたテストで、オーディオスレッド側と `voxid-net-tx` / `voxid-net-rx` の定常処理ループにおけるヒープ確保が 0 回であり、サイマルキャスト有効時のエンコーダ呼び出し回数が購読者数に依存しないことが確認されること。
- `A5`（`rc.3` 実測ベンチマーク確認）: 実装時にリリースビルドで第 3 節の暫定予算目標（CPU 使用率、フレーム別 p99 エンコード時間、遅延）を計測し、実測結果を `docs/benchmarks/` へ記録すること。

## テスト設計

テスト名は `adr` スキルの命名規則に従い、`adr0177_i<番号>_<内容>` および `adr0177_a<番号>_<内容>` とする。

- `crates/voxid/tests/adr0177_opus_profile_config.rs`:
  - `adr0177_i1_a1_default_codec_is_opus_and_pcm_is_opt_in`: `NetworkSenderCodec::default()` と `voxid server send` CLI 引数パーサが既定で `Opus` を選び、`--codec pcm-i16` と `--codec pcm-f32` が明示指定で通ることを検証する。
  - `adr0177_i1_a1_rejects_implicit_pcm_fallback_without_opus_feature`: `--features network-audio`（`network-opus` を含めないビルド構成）で Opus 送出要求が実行時エラーを返すことを検証する。
  - `adr0177_i2_a2_complexity_and_profile_frame_bounds`: `complexity`（`0`/`5`/`10`/`11`）、`LanLowLatency` の `frame_ms`（`5`/`10`/`20`）、および `WanResilient` の `frame_ms`（`5`/`10`/`20`）とサイマルキャスト `20 ms` 制約を検証する。
  - `adr0177_i2_a2_restricted_lowdelay_lookahead_and_complexity_applied`: `--features network-opus` 下でエンコーダ生成後に `OPUS_GET_LOOKAHEAD == 120`（`LanLowLatency`、48 kHz）と `OPUS_GET_COMPLEXITY == 5` を照会して検証する。
- `crates/voxid/tests/adr0177_format_autodetect.rs`:
  - `adr0177_i4_i6_a3_vxau_autodetects_codec_channels_and_switches_clickfree`: 事前指定なしの受信機へ `opus`、`pcm-i16le`、`pcm-f32le` のモノラルとステレオを順に送り、自動判別、状態リセット、`2 ms` フェードイン、および `NaN`/`Inf` サニタイズを検証する。
  - `adr0177_i4_a3_rejects_spoofed_codec_flags_and_length_mismatch_zero_alloc`: 未知 `flags`（`3..=7`）、`payload_len` 端数不一致、`1501` バイト超過、および未対応ビルドでの `FLAG_CODEC_OPUS` がパニックおよび確保 0 回で破棄されることを検証する。
  - `adr0177_i5_a3_webrtc_toc_validation_and_bounds`: 空ペイロード、切り詰め TOC、`c = 3` 不正フレーム数、および `MAX_OPUS_PACKET_FRAMES`（`960` サンプル）超過のフレーム宣言を安全に破棄することを検証する。
  - `adr0177_i6_a3_control_negotiation_prefers_opus`: 能力リストの提示順にかかわらず双方が対応していれば `opus` が選ばれることを検証する。
- `crates/voxid/tests/adr0177_net_tx_zero_alloc.rs`:
  - `adr0177_i3_a4_non_rt_tx_zero_alloc_and_encoder_count_invariance`: `CountingAllocator` でオーディオスレッドと定常 TX/RX ループの確保が 0 回であること、および `Publish` 3 層サイマルキャストと単層 `MixMinus` と LAN 送出のエンコーダ呼び出し回数が購読者数に依存しないことを検証する。
- ベンチマークおよび手動確認（`A5`）:
  - リリースビルドで `LanLowLatency`（`5 ms`、`10 ms`）、`WanResilient`（単層 `20 ms`）、および 3 層サイマルキャスト（`Publish` バス）を `complexity = 0, 5, 10` で比較計測し、結果を `docs/benchmarks/` に保存する。
  - 同一 LAN の 2 台で `voxid server send`（既定 Opus）と `voxid server status` を実行し、検出フォーマット表示と遅延体感を記録する。

## トレードオフ

- **LAN 既定 Opus 化によるわずかな遅延増と依存増加**:
  非圧縮 `pcm-i16` に比べて `LanLowLatency`（既定 `10 ms`）は `12.5 ms` のアルゴリズム遅延とわずかな CPU 負荷を加える。
  一方で、ペイロード帯域が約 1/16 に減り、無線 LAN でも安定して低損失に保てるため、既定を Opus とし、遅延ゼロを最優先する専用有線環境のみ `pcm-i16` または `pcm-f32` を明示選択させる。
- **`complexity = 5` の採用**:
  `libopus` 既定の `10` よりわずかに圧縮効率が下がる場面があるが、`8..=10` の CPU 負荷急増を避けられる。
  配信中の他処理（DSP、GUI、ゲーム）や複数バスエンコードと共存させるための実務的な均衡点として `5` を既定とする。
- **LAN と WAN でのプロファイル分離**:
  単一プロファイルに統一する方が実装は単純だが、LAN に `20 ms` と `6.5 ms` 先読み（計 `26.5 ms`）を強いると不要な遅延が増え、逆に WAN に `RESTRICTED_LOWDELAY` を適用すると SILK In-Band FEC（LBRR）が失われる。
  2 プロファイルへ分けることで、それぞれの回線特性に合う最小遅延と損失耐性を両立できる。
- **自動フォーマット検出の複雑度と安全性**:
  受信パケットごとにフォーマット変化を許すと状態管理は増えるが、送信側の設定違いによる無音やノイズ事故を防げる。
  ただし、未折衝コーデックや不正な `flags`/TOC は厳格に拒否し、状態切替を認証済みパケット境界のみに限定することで安全性を維持する。

## 参考文献

- [ADR 0169: ネットワーク音声受信サーバーとリモート入力ソース](0169-network-audio-server-and-remote-sources.md)
- [ADR 0171: ゼロコンフィグ WAN コラボ配信（Opus FEC、適応型ジッタバッファ、および voxid-relay）](0171-wan-collab-opus-fec-and-zero-config-traversal.md)
- [ADR 0172: ヘッドレスサーバー音声配信、ミックスマイナス送出、およびリモート制御プレーン](0172-headless-server-audio-distribution-and-mix-minus.md)
- [RFC 6716: Definition of the Opus Audio Codec](https://datatracker.ietf.org/doc/html/rfc6716)
- [Opus Encoder API Documentation (`OPUS_SET_COMPLEXITY` / `OPUS_APPLICATION_RESTRICTED_LOWDELAY` / `OPUS_GET_LOOKAHEAD`)](https://opus-codec.org/docs/opus_api-1.5/group__opus__encoder.html)
