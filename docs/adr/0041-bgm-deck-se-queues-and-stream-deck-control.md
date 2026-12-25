# ADR 0041: 下部 BGM デッキ・SE キュー再生および Stream Deck 等の外部制御連携

Status: superseded-pending {"changes":[{"part":"LocalBridgeServer の Bearer トークン認証・Host/Origin 検証・ヘッダ/接続上限","by":["docs/adr/0157-harden-driver-install-local-bridge-and-coreaudio-bounds.md"],"kind":"supplement"},{"part":"デーモンが BGM と SE の再生位置、フェード、待ち行列、設定を持つことと、再生の要求と HTTP の口を受けること","by":["docs/adr/0262-move-audio-file-playback-out-of-daemon.md"],"kind":"replace","note":"段階 2 でプレーヤーへ移す。ミュートなどミキサーの HTTP の口はデーモンに残す。"}]}

## 文脈

[ADR 0015](0015-realtime-audio-io-and-file-sources.md) と [ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) により、事前デコード済み WAV ファイルをゼロアロケーションで再生する `LoopAudio`（BGM）および `OneShotAudio`（効果音）と、サイドバーのアセットブラウザが導入された。しかし現状では、BGM の再生・停止やトラック切替を行うためにはサイドバーのチャンネルストリップやインスペクタを操作する必要があり、配信中やフォーリー収録中に画面下部の固定領域から即座に BGM を切り替えたり、指定秒数のフェードで滑らかに遷移させたりする手段がない。

効果音（SE）の運用についても、現行の `OneShotAudio` は単一スロットの即時トリガーまたは再トリガーのみを扱っており、複数の SE を押下順に途切れなく鳴らすキュー再生や、用途別の複数キューによる同時再生には対応していない。さらに、配信者や音響オペレーターが求める操作形態は GUI ボタンとキーボードショートカットにとどまらず、Elgato Stream Deck（指示文中の「SteamDeck」は文脈上 Stream Deck 等の外部コントローラーを指すものとして扱う）やローカル自動化スクリプトから BGM と SE を直接制御できる経路が求められている。

したがって本 ADR では、画面下部の BGM デッキとサンプル精度のフェード制御、複数独立 FIFO キューを備えた SE 入力チャンネルとショートカット操作、および CLI・IPC・ループバック限定 HTTP/WebSocket ブリッジを通じた外部コントローラー連携の仕様を定める。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoxidConfig`（18〜45 行目）は `inputs`、`assets`、`recording` などを保持し、`InputSourceKind`（307〜315 行目）は `Virtual`、`PhysicalDevice`、`Application`、`SystemAudio`、`LoopAudio`、`OneShotAudio` の 6 種別を定義している。SE キューや BGM デッキ、外部制御ブリッジ用の設定構造体はまだ存在しない。
- [crates/voxid/src/file_source.rs](../../crates/voxid/src/file_source.rs) の `FilePlaybackSlot`（264〜298 行目）は `mode`、`playing`、`cursor`、`clip: Option<DecodedAudioClip>` のみを保持しており、フェード用のゲインランプ状態や FIFO 再生キューを持たない。
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs) の `EngineCommand`（91〜210 行目）および `IpcRequest`（222〜327 行目）は `LoadFileClip`、`TriggerOneShot`、`StopFileSource`、`SetLoopPlaying` を持つが、フェード付き BGM 切替・停止や SE キューへの投入・クリア・状態取得のコマンドを持たない。
- [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs)（46〜107 行目）には `devices`、`group`、`send`、`bus`、`snapshot`、`monitor`、`run`、`driver`、`service`、`perf`、`record` のサブコマンドがあるが、`bgm` および `se` サブコマンドは存在しない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) には `on_key_down` ハンドラがピッカーやインラインリネームなど局所 UI にのみ接続されており、画面下部の常設 BGM デッキおよびグローバルな SE キーボードショートカット割り当ては未実装である。

## 実装すること

本 ADR では、以下 3 領域の仕様を実装する。

### 1. 下部 BGM デッキとサンプル精度フェード制御 (`crates/voxid-gui`, `crates/voxid`)

`crates/voxid-gui` のメインウィンドウ最下部に常設の BGM デッキバーを追加し、登録済み BGM トラックの選択・切替、`Play` / `Stop` 操作、遷移モード（`Instant` と `Fade`）の選択、およびフェード時間（`fade_seconds: f32`、`0.1..=10.0` 秒、既定値 `2.0` 秒）の調整 UI を提供する。デッキは現在の再生トラック名、再生状態、およびフェード進行状況を非ブロッキングで表示する。

オーディオスレッド側には事前割り当て済みのデュアルスロット構造（現行再生スロットとフェード遷移用次トラックまたはクロスフェード状態）を設け、制御スレッドで事前デコードした `DecodedAudioClip` をコマンドキュー経由で受け取る。`Instant` 指定時は即座に再生位置 `0` から新トラックへ切り替えまたは停止し、`Fade` 指定時は `fade_seconds` を `48,000 Hz` のサンプル数へ変換したカウンタを用いて `process_block` 内で 1 サンプルごとに線形または等パワーゲインランプを乗算する。切替および停止の遷移処理はヒープ割り当て・ロック・ファイル I/O を一切行わず、非有限値入力を含まない有限値のみを出力する。

### 2. SE 入力チャンネルと複数独立 FIFO キュー再生 (`crates/voxid`, `crates/voxid-gui`)

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `InputSourceKind` に `SeQueue`（TOML 表記 `"se_queue"`）を追加し、`VoxidConfig` に SE キュー定義（`SeQueueConfig`）と SE ボタンおよびショートカット定義（`SeButtonConfig`）を追加する。利用者は用途別（例: ジングル用、拍手・リアクション用、フォーリー用）に複数の SE キューを作成でき、各 `SeQueue` 入力チャンネルはミキサー上で通常の入力チャンネルと同様にゲイン・パン・ミュート・センド先を持つ。

各 SE キューはオーディオスレッド上に固定容量（例: `MAX_SE_QUEUE_LEN = 32`）の事前割り当て済みリングバッファと、事前デコード済みクリップを保持するスロットテーブルを持つ。**1 つの SE キューが同時に再生できる SE は最大 1 本**とし、再生中の SE が末尾に達した時点で次の待機 SE を FIFO 順で自動開始する。一方で、異なる SE キュー同士は互いに独立しており、複数キューを同時に並列再生できる。GUI では SE パッドパネル上のボタンクリックまたは `SeButtonConfig` に割り当てたキーボードショートカット押下によって対象キューへ SE を投入し、キュー内待機数の表示とキューのクリア操作を行える。

さらに、登録 SE ボタン数が閾値（例: 32 件）を超える 100 種以上の大規模運用時にも描画負荷とレイアウト崩壊を防ぐため、SE パッド UI は固定グリッド表示のまま肥大化させない。登録数が閾値を超えた場合は、キュー／カテゴリ単位の折りたたみ・ページバンク、またはインクリメンタル検索と先頭固定ヘッダを備えた仮想化コンパクトリストへ UI モードを切り替える。

### 3. Stream Deck / 外部コントローラー連携 (`voxid-cli`, IPC, ローカル HTTP/WebSocket ブリッジ)

Stream Deck プラグインや外部自動化ツールからの操作を統一的に扱うため、BGM 操作（`bgm play`、`bgm stop`、`bgm switch`、`bgm fade`）および SE 操作（`se trigger`、`se clear`、`se status`）を `EngineCommand` と `IpcRequest` へ追加する。あわせて `voxid-cli` に `voxid bgm` および `voxid se` サブコマンドを追加し、稼働中の `voxid run` デーモンまたは設定ファイル経由で同等の操作を実行可能にする。

さらに、Stream Deck プラグインやローカルツールが Unix ドメインソケットを直接扱えない環境向けに、`127.0.0.1`（ループバックアドレス限定）で待ち受ける軽量ローカル HTTP/WebSocket ブリッジ（設定で有効化・ポート指定可能、既定ポート例 `127.0.0.1:19840`）を実装する。外部からの HTTP/WebSocket リクエストは非リアルタイムのブリッジスレッドで受理・JSON 検証され、非ブロッキングチャネル経由で制御スレッドのコマンド処理へ橋渡しされるため、外部通信の遅延や切断がオーディオスレッドをブロックすることはない。

## 実装しないこと

- 外部ネットワーク（`0.0.0.0` や LAN 越しの他ホスト）への HTTP/WebSocket ポート公開およびインターネット越しの遠隔操作。
- オーディオファイルのオンザフライ・ストリーミングデコード（MP3/FLAC 等のリアルタイムデコードは行わず、従来どおり制御スレッドで事前デコードする）。
- BGM 間の自動 BPM 同期（ビートマッチ）やタイムストレッチ。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) に `InputSourceKind::SeQueue` および BGM デッキ・SE キュー・外部ブリッジ設定を追加する。

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BgmTransitionMode {
    Instant,
    #[default]
    Fade,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BgmDeckConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_track_id: Option<String>,
    #[serde(default)]
    pub transition_mode: BgmTransitionMode,
    #[serde(default = "default_bgm_fade_seconds")]
    pub fade_seconds: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeQueueConfig {
    pub id: String,
    pub name: String,
    #[serde(default = "default_se_queue_capacity")]
    pub max_queue_len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeButtonConfig {
    pub id: String,
    pub label: String,
    pub queue_id: String,
    pub asset_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalBridgeConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_local_bridge_port")]
    pub port: u16,
}
```

`EngineCommand` および `IpcRequest`（[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)）には、`BgmPlay`、`BgmStop`、`BgmSwitch`、`BgmSetFade`、`SeEnqueue`、`SeClearQueue`、`SeQueueStatus` の各バリアントを追加する。

## CLI の呼び出しとヘルプ

`voxid-cli` に `bgm` および `se` サブコマンドを追加する。

```text
voxid bgm play [--track <ID>] [--mode instant|fade] [--fade-seconds <SEC>]
voxid bgm stop [--mode instant|fade] [--fade-seconds <SEC>]
voxid bgm switch <TRACK_ID> [--mode instant|fade] [--fade-seconds <SEC>]
voxid bgm fade <SECONDS>

voxid se trigger <QUEUE_ID> <BUTTON_OR_ASSET_ID>
voxid se clear <QUEUE_ID>
voxid se status [--queue <QUEUE_ID>]
```

```text
$ voxid bgm --help
Control the BGM deck playback and fade transitions

Usage: voxid bgm <COMMAND>

Commands:
  play    Start or resume BGM playback
  stop    Stop BGM playback (instant or fade out)
  switch  Switch active BGM track with instant or fade transition
  fade    Set default fade duration in seconds (0.1..=10.0)
  help    Print this message or the help of the given subcommand(s)
```

```text
$ voxid se --help
Trigger and inspect independent FIFO SE queues

Usage: voxid se <COMMAND>

Commands:
  trigger  Enqueue an SE clip onto a target queue
  clear    Clear queued SE items in a queue
  status   Show active and queued SE counts per queue
  help     Print this message or the help of the given subcommand(s)
```

## 不変条件

- `I1`: BGM デッキの切替・再生・停止とフェード遷移（`Instant` および `Fade`、`fade_seconds` ∈ `[0.1, 10.0]`）は、オーディオスレッドの `process_block` 内でヒープ割り当て・ロック・ファイル I/O を一切行わずにサンプル単位で減衰・増幅し、常に有限値（`is_finite()`）のみを出力する。
- `I2`: 各 SE キューは最大 1 本の SE だけを同時に再生して再生終了時に後続の待機 SE を FIFO 順で自動開始し、異なる SE キュー同士は互いにブロックせず並列に再生され、キュー容量上限超過時はオーディオスレッドを割り当て・パニックさせずに新規投入を拒否する。
- `I3`: GUI の下部 BGM デッキ、SE パッドボタン、および割り当て済みキーボードショートカットからの操作は即座に `EngineCommand` と `VoxidConfig` へ反映され、再生状態・キュー残数・フェード設定が UI 表示と一致する。また、登録 SE ボタン数が閾値（例: 32 件）を超える 100 種以上の大規模運用時も、固定グリッドのまま肥大化させず、キュー／カテゴリ単位の折りたたみ・ページバンクまたは仮想化コンパクトリスト（インクリメンタル検索＋先頭固定ヘッダ）へ UI モードを切り替えて描画負荷とレイアウト崩壊を防ぐ。
- `I4`: `voxid bgm` / `voxid se` CLI、`IpcRequest`、および `127.0.0.1` に限定バインドされたローカル HTTP/WebSocket ブリッジは、オーディオスレッドをブロックせずに同一の `EngineCommand` 経路で BGM と SE キューを制御し、不正な ID や範囲外パラメータに対してエラー応答を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| BGM 切替で `fade_seconds = 0.0` または `99.0` を指定し、`process_block` を実行する | `[0.1, 10.0]` にクランプされ、ヒープ割り当て 0 回でサンプル単位フェードし出力が有限値となる | `I1` |
| 同一の SE キューへ 3 本の SE を連続投入する | 1 本目のみが即座に再生され、2 本目・3 本目は FIFO 順に 1 本ずつ自動再生される | `I2` |
| 異なる 2 つの SE キューへ同時に SE を投入し、さらに上限 `max_queue_len` を超える投入を行う | 2 つのキューは並列に同時再生され、上限超過分は割り当て・パニックなしで拒否される | `I2` |
| GUI で下部 BGM デッキの切替と SE ショートカット押下を行う | 対象 `EngineCommand` が発行され、UI 上の再生トラック・フェード秒数・キュー残数が状態と一致する | `I3` |
| 100 種以上の SE ボタンを登録した状態で SE パッド UI を操作する | 固定グリッドのまま肥大化せず折りたたみ・ページバンクまたは仮想化コンパクトリストへ切り替わり、レイアウトを崩さず状態同期を維持する | `I3` |
| CLI・IPC・ローカル HTTP/WebSocket ブリッジへ `bgm switch` / `se trigger` / 存在しない `queue_id` を送信する | 有効要求はオーディオスレッドをブロックせず反映され、不正 ID はエラー応答となる | `I4` |

## 受けいれ条件

- `A1` (`adr0041_a1_bgm_deck_fade_and_zero_alloc`): BGM デッキの `Instant` / `Fade` 切替、`Play` / `Stop`、`fade_seconds` クランプ（`0.1..=10.0`）、および `process_block` におけるサンプル精度フェードとヒープ割り当て 0 回が検証される。
- `A2` (`adr0041_a2_se_queue_fifo_and_parallel_playback`): `InputSourceKind::SeQueue` の設定永続化と検証、単一キュー内の排他 FIFO 順次再生（同時再生数 ≤ 1）、複数キューの並列再生、およびキュー満杯境界でのゼロアロケーション動作が検証される。
- `A3` (`adr0041_a3_gui_bottom_bgm_deck_and_se_shortcuts`): `crates/voxid-gui` で下部 BGM デッキ UI、SE ボタン押下、およびキーボードショートカットによるキュー投入と状態同期が検証される。
- `A4` (`adr0041_a4_cli_ipc_and_local_bridge_control`): `voxid bgm` / `voxid se` CLI、`IpcRequest`、および `127.0.0.1` 限定の HTTP/WebSocket ブリッジ経由の BGM・SE 制御がオーディオスレッドをブロックせず動作することが検証される。

## テスト設計

- `adr0041_i1_a1_bgm_deck_fade_zero_alloc_and_clamping`: `BgmTransitionMode::Instant` と `Fade` について、境界値（`0.0`, `0.1`, `10.0`, `20.0` 秒）のクランプ、サンプル単位のゲイン遷移曲線、ヒープ割り当て 0 回、および出力有限性を検証する（`I1`, `A1`）。
- `adr0041_i2_a2_se_queue_fifo_parallel_and_overflow`: 単一キューへの連続投入で同時再生が 1 本に保たれて FIFO 順で自動遷移すること、複数キューが並列にミックスされること、およびキュー満杯時にエラーを返しつつ再生を継続することを検証する（`I2`, `A2`）。
- `adr0041_i3_a3_gui_bgm_deck_and_se_shortcut_dispatch`: `voxid-gui` テストで下部 BGM デッキ操作（切替・再生・停止・フェード秒数変更）および SE ボタン／ショートカット入力が正しく `EngineCommand` と表示状態へ反映されることを検証する（`I3`, `A3`）。
- `adr0041_i4_a4_cli_ipc_and_loopback_bridge`: `voxid bgm` / `voxid se` の引数パースと `IpcRequest` 変換、ならびにローカル HTTP/WebSocket ブリッジの `127.0.0.1` バインド・正常制御・不正 ID エラー応答を検証する（`I4`, `A4`）。

## トレードオフ

ローカル外部制御に専用バイナリプロトコルではなく `127.0.0.1` 限定の HTTP/WebSocket ブリッジを採用することで、Elgato Stream Deck SDK（WebSocket / HTTP ベースのプラグイン実装が標準）や一般的なスクリプトから追加ドライバなしで即座に連携できる一方、待ち受けポートの衝突回避とローカルプロセス間での誤操作防止のため既定ではオプトインまたは明示的設定による有効化とする。

また、SE キューの同時待機数を固定容量配列（`max_queue_len`）に制限することで、無限長キューの利便性は捨てる代わりに、オーディオスレッド上での動的メモリ確保を完全に排除している。

## 参考文献

- [ADR 0015: リアルタイム音声入出力ランタイムとファイル音源入力（ループおよびワンショット）](0015-realtime-audio-io-and-file-sources.md)
- [ADR 0019: 音声アセット一覧ブラウザとドラッグ＆ドロップによる入力追加およびループ再生統合](0019-audio-asset-browser-and-drag-to-input.md)
