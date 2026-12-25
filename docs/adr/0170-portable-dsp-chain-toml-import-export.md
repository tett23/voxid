# ADR 0170: ハードウェア非依存のポータブル DSP チェーン TOML インポートとエクスポート

Status: superseded {"changes":[{"part":"実装すること / 3.（禁止キー）と 4.（エクスポートで伏せる値）、I1","by":["docs/adr/0254-show-monitor-device-by-name.md"],"kind":"supplement","note":"禁じる鍵に last_monitor_device を、書き出しで伏せる値に組の UID と名前を足す。"}],"depends":["docs/adr/0158-declarative-state-reconciler-architecture.md","docs/adr/0167-multiple-configuration-profiles.md"]}

## 文脈

配信事務所やコミュニティでは、音響担当者が作成したマイク処理チェーン（ノイズゲート、ノイズ抑制、EQ、コンプレッサー、リミッターなど）を複数の配信者へ配布したいという需要がある。
しかし、現在の voxid には既存の 3 つの設定単位（ボイスプロファイル、ミキサースナップショット、[ADR 0167](0167-multiple-configuration-profiles.md) の構成プロファイル）しかなく、いずれも配布用プリセットとしてそのまま共有できない。

構成プロファイルはオーディオ設定一式を再利用する単位だが、その中の `inputs` と `outputs` には OS 固有の `driver_device` UID、`audio_file` のローカルパス、および `app_selector` が含まれる。
さらに `config.toml` 全体を渡すと、`local_bridge.auth_token`、[ADR 0161](0161-obs-websocket-scene-preset-switching.md) の `obs_websocket` 認証情報、`recording.output_dir`、`assets`、`window_bounds`、および `ui_layout` などの機密情報や環境固有設定が漏えいする。

一方で、非エンジニアの配信者にとって、配布された TOML ファイルを手動で編集してデバイス UID を書き換える操作は難しく、構文エラーや `serde` の生エラー文面で立ち往生しやすい。
そこで本 ADR では、ハードウェア固有情報と機密情報を一切含まない第 4 の設定概念として「ポータブルチェーンプリセット（Portable Chain Preset）」を導入し、ワンクリックでの安全な共有と、プレビュー付きスロットマッピングおよび 1 ステップ Undo による導入体験を定める。

## 調査した事項

本リポジトリのベースコミット `3879a4a13d4978a15438576c82497af59adccd8c`（提案 worktree `.worktrees/adr-proposals` と同一 HEAD）のコードと、提案中の関連 ADR を調査し、次の事実を確認した。

- **現行 `VoxidConfig` のフィールド構成**:
  `VoxidConfig`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の 20 行目〜65 行目）は、`schema_version`、`audio`、`active_snapshot`、`active_profile`、`monitor_device`、`inputs`、`input_order`、`outputs`、`output_order`、`groups`、`sends`、`graph`、`assets`、`howling_guard`、`window_bounds`、`ui_layout`、`recording`、`ducking`、`master_eq`、`bgm_deck`、`se_queues`、`se_buttons`、および `local_bridge` を保持する。
  `LocalBridgeConfig`（同ファイル 156 行目〜163 行目）は `auth_token: Option<String>` を持ち、`RecordingConfig`（同ファイル 801 行目〜806 行目）は `output_dir: Option<String>` を持つ。
  `InputDevice`（同ファイル 1234 行目〜1263 行目）は `driver_device`、`app_selector`、および `audio_file`（`AudioFileSourceConfig` の `path: String`、1149 行目〜1153 行目）を持ち、`OutputDevice`（同ファイル 1267 行目〜1281 行目）は `driver_device` を持つ。
- **提案中 ADR が追加する機密および環境固有セクション**:
  [ADR 0161](0161-obs-websocket-scene-preset-switching.md) は `VoxidConfig` に `obs_websocket: ObsWebSocketConfig`（`password_env` および `password` を含む）を追加する提案である。
  [ADR 0169](0169-network-audio-server-and-remote-sources.md) はトップレベルに `[network_audio]`（`NetworkAudioConfig`）と `InputSourceKind::Network` を追加する提案である。
- **現行オーディオグラフの構造と検証**:
  `AudioGraphConfig`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) の 14 行目〜21 行目）は `nodes: Vec<GraphNodeConfig>`、`edges: Vec<GraphEdgeConfig>`、および `node_groups: Vec<NodeGroupConfig>` を持つ。
  `GraphNodeKind`（同ファイル 55 行目〜72 行目）は端点ノードの `Input` と `Output`、および `GraphNodeKind::intermediate_kinds()`（119 行目〜134 行目）が返す中間 DSP ノード 12 種類（`GainPan`、`Delay`、`VoiceConversion`、`VoiceProfile`、`NoiseGate`、`NoiseSuppressor`、`Equalizer`、`Compressor`、`Limiter`、`Splitter`、`Mixer`、`BinauralPanner`）を定義する。
  `validate_and_sort`（同ファイル 531 行目〜662 行目）は ID 重複、非有限座標、デバイス参照、パラメータ範囲、ポート方向、自己ループ、重複エッジ、DAG 非循環性、および `node_groups` の 1-in/1-out 制約と直接エッジ禁止を検査する。
  ただし `validate_node_params`（同ファイル 922 行目〜1040 行目）は現在モジュール内プライベート関数であり、外部モジュールから直接呼ぶには可視性の変更が必要である。
- **既存の DSP プリセット型と検証関数**:
  `ParametricEqConfig`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の 363 行目〜368 行目）は `MAX_EQ_BANDS = 8`（236 行目）と周波数、ゲイン、Q 値の上下限を持つ。
  `HowlingGuardConfig`（同ファイル 983 行目〜989 行目）は `check_howling_guard`（2666 行目〜2688 行目、現在プライベート）で検証される。
  `VoiceProfileConfig`（同ファイル 1793 行目〜1809 行目）は `VoiceProfileConfig::validate`（2569 行目〜）で検証でき、ID 検証は公開関数 `is_valid_profile_id`（1813 行目〜1819 行目）が提供する。
- **ファイル操作の安全性パターン**:
  `entity_path`（[crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs) の 361 行目〜371 行目）は空 ID、先頭 `.`、および ASCII 英数字と `-`、`_`、`.` 以外の文字を拒否し、`write_atomic`（同ファイル 667 行目〜687 行目）は一時ファイル作成、同期、および rename で原子的に書き込む。
  現行の `crates/voxid/src/fs.rs` にはインポート TOML のバイト上限を強制する読み込みヘルパーは存在しない。
- **ワークスペースのバージョンと Undo 基盤**:
  ルート `Cargo.toml`（12 行目）のワークスペースバージョンは `0.1.0` である。
  [ADR 0158](0158-declarative-state-reconciler-architecture.md) は `EngineReconciler::diff` および `VoxidApp` の統一 `undo_stack` と `redo_stack`（`VecDeque<VoxidConfig>`）を定めており、適用失敗時のロールバックと 1 ステップ Undo を統合的に扱える（本提案 worktree のコードには未反映）。

## 実装すること

### 1. 用語と責務の分離

設定の混同を防ぐため、本 ADR では 4 種類の設定単位を次のように区別し、以後この用語のみを用いる。

| 用語 | ファイル配置と拡張子 | 保持する範囲 | 共有安全性 | 定義元 |
| --- | --- | --- | --- | --- |
| ボイスプロファイル（Voice Profile） | `profiles/<id>.toml` | 音声変換パラメータのみ | 単独で共有可能 | [ADR 0038](0038-voice-conversion-engine-and-profile-management.md) |
| ミキサースナップショット（Mixer Snapshot） | `snapshots/<id>.toml` | ミキサーのフェーダー、ミュート、ソロ、およびセンド | デバイス ID に依存 | [ADR 0003](0003-stereo-mixer-routing-and-snapshots.md) |
| 構成プロファイル（Configuration Profile） | `config-profiles/<id>.toml` | 自分の環境で再利用するオーディオ設定一式（デバイス UID を含む） | 自端末向け | [ADR 0167](0167-multiple-configuration-profiles.md) |
| ポータブルチェーンプリセット（Portable Chain Preset） | `*.voxid-chain.toml` または TOML スニペット | ハードウェア非依存の DSP トポロジ、パラメータ、抽象スロット、任意付随設定 | 第三者への配布と共有向け | 本 ADR |

ポータブルチェーンプリセットは構成プロファイルを置き換えない。
配布やバックアップの受け渡しにはポータブルチェーンプリセットを用い、受け取った利用者の端末上では現行構成へ挿入するか、[ADR 0167](0167-multiple-configuration-profiles.md) の新規構成プロファイルとして保存して日常の切替に使う。

### 2. ポータブルチェーンの形式と除外対象

ポータブルチェーンプリセットは、独立した TOML 形式（既定のファイル拡張子は `.voxid-chain.toml`）として定義する。
この形式には、次の許可済みフィールドだけを含める。

- `format_version`: 形式バージョン番号（本 ADR では `1` のみ対応、`PORTABLE_CHAIN_FORMAT_VERSION`）。
- `metadata`: 必須の `name` と、任意の `author`、`description`、`tags`、`min_voxid_version`（SemVer 文字列）。
- `slots`: 抽象化された入力ポート（`slots.inputs`）と出力ポート（`slots.outputs`）の一覧。各スロットは `id`（例: `mic-1`、`bgm-1`、`out-1`）、利用者向け `label`（例: `"Main Mic"`、`"Stream Out"`）、任意の `description`、および自動選択の補助となる任意の `suggested_source_kind` または `suggested_target_kind` を持つ。
- `nodes`: 中間 DSP ノードの配列（`GraphNodeKind::Input` および `GraphNodeKind::Output` は禁止し、`device_id` フィールドは持たない）。
- `node_groups`: 1-in/1-out の直列グループ定義（[ADR 0091](0091-node-editor-empty-group-button.md) 形式）。
- `edges`: スロット ID、ノード ID、またはグループ ID のあいだを結ぶ有向エッジの配列。入力スロットは `out` ポートのみを持ち、出力スロットは `in` ポートのみを持つ。
- `embedded_voice_profiles`: 任意の付随 `VoiceProfileConfig` の配列（チェーン内の `VoiceProfile` ノードが参照するプロファイルを同梱できる）。
- `master_eq`: 任意の `ParametricEqConfig` 推奨設定。
- `howling_guard`: 任意の `HowlingGuardConfig` 推奨設定。

一方で、次のフィールドおよび概念はハードウェア固有情報、ローカルパス、または機密情報に該当するため、エクスポート時に一切書き出さず、インポート時には厳格に拒否する。

| 除外対象 | 理由 |
| --- | --- |
| `driver_device` | OS や接続環境に依存するハードウェア UID であるため。 |
| `audio_file` | 送信者のローカルファイルシステムパスを含むため。 |
| `app_selector` | 送信者環境に固有のバンドル ID やプロセス名を含むため。 |
| `assets` | ローカルの BGM や SFX ディレクトリパスを含むため。 |
| `recording` | 録音先ディレクトリと送信者のデバイス参照を含むため。 |
| `local_bridge`、`auth_token` | ループバック制御ポートと認証トークンを含むため。 |
| `obs_websocket`、`password`、`password_env` | 外部接続 URL、パスワード、および環境変数名を含むため。 |
| `network_audio` | ネットワーク音声の待受設定やリモート接続先を含むため。 |
| `window_bounds`、`ui_layout` | 送信者の画面サイズや UI 配置に依存するため。 |
| `monitor_device`、`active_config_profile` | 受信者の監視デバイスやアクティブプロファイル状態へ干渉するため。 |

### 3. セキュリティと堅牢性の検査

インターネットやチャット経由で受け取った TOML の貼り付けを前提とし、パーサ呼び出し前と検証段の双方で防御的な制限を課す。
すべての検査はオーディオスレッド外で実行し、失敗時は設定ファイルやランタイム状態を一切変更しない。

1. **サイズ上限の事前検査**: インポート対象（ファイル、標準入力 `-`、またはクリップボード文字列）のバイト長上限を `MAX_CHAIN_BYTES = 262_144`（256 KiB）とする。ファイルまたは標準入力からの読み込み時は `take(MAX_CHAIN_BYTES + 1)` 相当で上限超過を検知し、巨大入力をメモリへ全量展開せず `ChainImportError::InputTooLarge` を返す。
2. **件数上限の検査**: 要素数の上限を `MAX_CHAIN_NODES = 128`、`MAX_CHAIN_EDGES = 512`、`MAX_CHAIN_GROUPS = 32`、`MAX_CHAIN_SLOTS_PER_DIRECTION = 32`、および `MAX_EMBEDDED_VOICE_PROFILES = 16` とする。あわせて、文字列フィールドの極端な長大化を防ぐため `metadata.name` は 128 文字以内、`description` は 2048 文字以内、`tags` は 16 件以内（各 48 文字以内）に制限する。
3. **禁止キーと未知キーの厳格拒否**: まず `toml::Value` として構文解析した段階でツリー全体を再帰走査し、禁止キー集合（`driver_device`、`audio_file`、`app_selector`、`assets`、`recording`、`local_bridge`、`auth_token`、`obs_websocket`、`password`、`password_env`、`network_audio`、`window_bounds`、`ui_layout`、`monitor_device`、`active_config_profile`）および `node.params` 内のパス系キー（`path`、`file`）を検出する。該当キーがあれば `ChainImportError::ForbiddenField { key_path }` を返し、続いて `PortableChainPreset` とそのネスト構造体に付けた `#[serde(deny_unknown_fields)]` で許可外キーを `ChainImportError::UnknownField` として拒否する。
4. **バージョン互換性検査**: `format_version` が `0` または `PORTABLE_CHAIN_FORMAT_VERSION`（`1`）を超える場合は、`ChainImportError::UnsupportedFormatVersion` を返してアップグレード案内を表示する。`min_voxid_version` が指定されている場合は `major.minor.patch` 形式で解釈し、実行バイナリの `env!("CARGO_PKG_VERSION")` より新しい場合は `ChainImportError::IncompatibleAppVersion` を返す。
5. **トポロジとパラメータの再利用検証**: 既存の `validate_node_params`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) の 922 行目を `pub(crate)` 化）と `AudioGraphConfig::validate_and_sort`（531 行目）を再利用して、すべてのノードパラメータ範囲、ポート方向、グループ制約（1-in/1-out、直接エッジ禁止）、および DAG 非循環性を検証する。さらに `master_eq` は `MAX_EQ_BANDS` と周波数、ゲイン、Q 値の有限範囲、`howling_guard` は `check_howling_guard`（`pub(crate)` 化）、`embedded_voice_profiles` は `VoiceProfileConfig::validate()` と `is_valid_profile_id` で検証する。

### 4. エクスポートとスロット抽象化

`export_portable_chain(config, options) -> Result<PortableChainPreset, ChainExportError>` は、現在の `VoxidConfig`（または指定された構成）からハードウェア非依存の要素だけを抽出する。
`config.graph` が `None` の場合は既存の `AudioGraphConfig::from_legacy_sends(config)` を用いてグラフへ変換してから抽出する。

抽出時の変換規則は次のとおりである。

- グラフ内の各 `GraphNodeKind::Input` ノードは、決定論的な昇順で `slots.inputs` へ変換する。`id` は既存のデバイス種別から導く（例: `mic-1`、`bgm-1`、または汎用 `in-1`）。`label` は `node.label` または `InputDevice::name` を採用するが、文字列が `driver_device` UID またはファイルパス区切り（`/` や `\`）を含む場合は `"Input <番号>"` へ置換して漏えいを防ぐ。`suggested_source_kind` には `Virtual`、`PhysicalDevice`、`SystemAudio` などの種別名のみを入れ、`app_selector` と `audio_file` は入れない。
- 各 `GraphNodeKind::Output` ノードは同様に `slots.outputs` へ変換し、`id` は `out-1`、`out-2` の形式で採番する。`label` が `driver_device` UID と一致する場合は `"Output <番号>"` へ置換する。
- 中間 DSP ノードは `device_id` を持たない `PortableChainNode` へ変換する。`node.params` 内に禁止キーやパス系キーが紛れ込んでいた場合は出力前に除外する。
- 既存の `edges` のうち `Input` ノードと `Output` ノードを参照する端点 ID を、対応する抽象スロット ID へ決定論的に書き換える。
- オプションで `master_eq`、`howling_guard`、およびチェーン内の `VoiceProfile` ノードが参照する `embedded_voice_profiles` を同梱できる。既定では `master_eq` が非デフォルトのときのみ同梱し、`howling_guard` と `embedded_voice_profiles` は指定時（GUI ではチェックボックスで選択可）に同梱する。
- エクスポート処理の末尾では、生成した TOML 文字列に対してインポート側と同じ禁止キー検査とサイズ検査を自己実行し、万一にも除外対象キーが混入していないことを保証する。

### 5. インポートとスロットマッピング、ロールバック、Undo

インポート処理は、解析と検証を行う純粋関数 `parse_portable_chain(raw_toml)` と、実デバイスへの割り当てと候補 `VoxidConfig` の構築を行う純粋関数 `apply_portable_chain(current_config, preset, slot_mapping, options)` に分離する。

スロットマッピング規則は次のとおりである。

- すべての `slots.inputs` に対して `current_config.inputs` に実在する入力デバイス ID を割り当て、すべての `slots.outputs` に対して `current_config.outputs` に実在する出力デバイス ID を割り当てる。1 つでも未割り当て、存在しないデバイス ID、または入出力方向の不一致があれば `ChainImportError::InvalidSlotMapping` で拒否する。
- 適用モードは 2 種類を用意する。`InsertIntoCurrent` は、既存グラフにチェーンの中間ノード、グループ、およびエッジを追加する（既存 ID と衝突する中間ノードやグループは `<prefix>-<id>` のように一意の接頭辞を付けて参照を同時に書き換える）。`ReplaceGraph`（主に新規構成プロファイル作成時または明示選択時）は、グラフ全体をマッピング後のチェーンで置き換える。
- `embedded_voice_profiles` が同梱されている場合、受信者の既存 `profiles/<id>.toml` を暗黙に上書きしない。同 ID で内容が異なるプロファイルがすでに存在するときは、プレビューで警告を表示して既存を保持するか別 ID での保存を促す。
- 候補 `VoxidConfig` に対して `candidate.validate()` を実行し、成功した場合のみ [ADR 0158](0158-declarative-state-reconciler-architecture.md) の `EngineReconciler::diff` と `commit_config_on_runtime` でエンジンへ反映する。
- 「新規構成プロファイルとして保存」モードでは、[ADR 0167](0167-multiple-configuration-profiles.md) の `config-profiles/<id>.toml` としてマシンローカル設定を含めずに保存してから切り替える。
- 検証またはエンジン反映のいずれかが失敗した場合、`committed_config`、`desired_config`、`config.toml`、`config-profiles/`、および `profiles/` は一切変更しない。
- GUI で現行構成へのインポートが成功した場合、インポート直前の `VoxidConfig` を [ADR 0158](0158-declarative-state-reconciler-architecture.md) の統一 `undo_stack` へ 1 件だけ積む。これにより、利用者は 1 回の Undo 操作でインポート前のグラフ、`master_eq`、および `howling_guard` を含めて元に戻せる。

### 6. 非エンジニア向け UX（GUI と利用者向けエラー文面）

GUI のノードエディタ上部ツールバーおよび設定メニュー（および [ADR 0167](0167-multiple-configuration-profiles.md) の構成プロファイル管理画面）に、次の 2 つのボタンを配置する。

1. **Export Shareable TOML（共有用 TOML を書き出し）**:
   クリックすると、名前と作者と簡単な説明を入力する最小限のダイアログを表示する。
   ダイアログには「機器 ID、ローカルパス、認証情報は自動で取り除かれます」という安心表示と、「Save `.voxid-chain.toml`」「Copy to Clipboard」の 2 つのボタンを並べる。
2. **Import Shareable TOML（共有用 TOML を読み込み）**:
   クリックすると、「Paste from Clipboard」と「Open / Drop `.toml` File」を受け付けるモーダルを開く。
   読み込みと検証が通ると、**Preview & Slot Mapping** ダイアログへ遷移する。

Preview & Slot Mapping ダイアログでは、専門的な TOML 原文ではなく人間向けの要約を前面に出す。

- **要約カード**: プリセット名、作者、説明、タグ、および含まれる DSP ノードを平易な一覧で表示する（例: 英語 `"Included: Noise Gate, Noise Suppressor, Equalizer, Compressor, Limiter"`、日本語 `"含まれる処理: ノイズゲート、ノイズ抑制、イコライザー、コンプレッサー、リミッター"`）。`master_eq` や `howling_guard` や同梱ボイスプロファイルがある場合はその旨も 1 行ずつ示す。
- **スロットマッピング欄**: 各抽象スロットのラベル（例: `"Main Mic"`、`"Stream Out"`）ごとに対象デバイスのドロップダウンを表示する。受信者環境で `suggested_source_kind`（または入出力方向）に一致するデバイスが 1 つだけ存在する場合は自動で仮選択する。一致するデバイスが 0 個の場合は「まだ入力デバイスがありません。先にデバイスを追加してください」のような警告を表示し、適用ボタンを無効化する。
- **適用モード選択**: 「現在の設定に追加する（Insert into current config）」と「新しい構成プロファイルとして保存する（Save as new Configuration Profile）」のラジオ選択を置く。適用完了後のトースト通知には、その場でやり直せる「Undo」ボタンを添える。

無効な TOML や非互換ファイルを受け取った場合は、生のスタックトレースや `serde` の英語エラー文字列をそのまま表示せず、次の対応表に従って日本語と英語の平易な文面を返す。

| 内部エラー | 日本語メッセージ例 | 英語メッセージ例 |
| --- | --- | --- |
| `InputTooLarge` | ファイルまたは貼り付け内容が大きすぎます（上限 256 KiB）。別のプリセットか確認してください。 | This preset is too large (limit: 256 KiB). Please check that you selected the right file. |
| `SyntaxError` | 読み込んだ内容が正しい設定形式（TOML）ではありません。コピー漏れがないか確認してください。 | The pasted text or file is not valid TOML. Please make sure the entire preset was copied. |
| `ForbiddenField` | 安全のため、このプリセットは読み込めません（機器情報や認証情報の項目 `<key>` が含まれています）。配布元に「共有用エクスポート」での書き出し直しを依頼してください。 | For your safety, this preset was blocked because it contains device or secret field `<key>`. Ask the author to re-export it using Shareable Export. |
| `UnknownField` | このバージョンの voxid が知らない設定項目 `<key>` が含まれています。アプリを更新するか、配布元に確認してください。 | This preset contains an unrecognized setting `<key>`. Try updating voxid or checking with the author. |
| `UnsupportedFormatVersion` | このプリセットは新しい形式（v`<found>`）で保存されています。voxid を最新版に更新してください。 | This preset uses a newer format (v`<found>`). Please update voxid to import it. |
| `IncompatibleAppVersion` | このプリセットを使うには voxid `<required>` 以降が必要です（現在: `<current>`）。 | This preset requires voxid `<required>` or newer (you have `<current>`). |
| `LimitExceeded` | プリセット内の処理が多すぎます（`<kind>`: `<found>` / 上限 `<limit>`）。 | This preset is too large (`<kind>`: `<found>` / max `<limit>`). |
| `InvalidSlotMapping` | 接続先デバイスが選ばれていないか、見つかりません（スロット: `<slot>`）。 | Slot `<slot>` is not mapped to an available device. |
| `InvalidParameter` | 効果 `<node>` の設定値 `<key>` が正しい範囲にありません。 | Effect `<node>` has an out-of-range value for `<key>`. |
| `InvalidTopology` | 処理のつなぎ方に問題があります（循環接続や未対応ポートなど）。 | The effect routing has an invalid connection (such as a loop or unsupported port). |

### 7. CLI

CLI に `voxid chain` サブコマンドを追加し、`export` と `import` を提供する。
`import` の入力引数 `<FILE|->` に `-` を指定すると標準入力から読み込み、同じ `256 KiB` 制限を適用する。

- `export` は現在の設定（または `--config` で指定した設定）から共有用 TOML を生成し、`--out <FILE>` へ原子的に書き出す。
- `import` は `--map <SLOT=DEV_ID>` を繰り返し指定して抽象スロットを実デバイス ID へ割り当てる。`--dry-run` を指定すると、検証結果と含まれる DSP の要約だけを表示し、設定ファイルと実行中デーモンを変更しない。`--as-config-profile <ID>` を指定すると、[ADR 0167](0167-multiple-configuration-profiles.md) の新規構成プロファイルとして保存する。

## 実装しないこと

- 外部 URL からの直接ダウンロードやクラウド共有カタログのホスティング。配布はローカルの `.voxid-chain.toml` ファイルまたはクリップボードの TOML スニペットで行う。
- 署名鍵や暗号証明書基盤を用いたプリセットの発行者認証。
- 禁止キー（`driver_device`、`auth_token`、`password`、`audio_file` など）を黙って読み飛ばして適用する緩いパース。セキュリティ上の理由から、禁止キーは明示的に拒否する。
- 既存の `VoiceProfileConfig`、`MixerSnapshot`、`ConfigProfile` の保存形式変更や廃止。
- オーディオスレッド上での TOML 解析、ファイル I/O、ヒープ確保、またはロック取得。
- プリセットのインポートを契機としたローカル音声ファイルの自動検索や自動ダウンロード。

## 型とデータ構造

`crates/voxid/src/chain.rs`（新規モジュール）に次の型と定数を定義する。
`PortableChainPreset` とそのネスト構造体は `#[serde(deny_unknown_fields)]` を付けて未知キーの混入を防ぐ。

```rust
pub const PORTABLE_CHAIN_FORMAT_VERSION: u32 = 1;
pub const MAX_CHAIN_BYTES: usize = 256 * 1024;
pub const MAX_CHAIN_NODES: usize = 128;
pub const MAX_CHAIN_EDGES: usize = 512;
pub const MAX_CHAIN_GROUPS: usize = 32;
pub const MAX_CHAIN_SLOTS_PER_DIRECTION: usize = 32;
pub const MAX_EMBEDDED_VOICE_PROFILES: usize = 16;

/// Hardware-independent, shareable DSP chain preset (`*.voxid-chain.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableChainPreset {
    pub format_version: u32,
    pub metadata: ChainMetadata,
    #[serde(default)]
    pub slots: ChainSlots,
    #[serde(default)]
    pub nodes: Vec<PortableChainNode>,
    #[serde(default)]
    pub node_groups: Vec<PortableNodeGroup>,
    #[serde(default)]
    pub edges: Vec<PortableChainEdge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub embedded_voice_profiles: Vec<VoiceProfileConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_eq: Option<ParametricEqConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub howling_guard: Option<HowlingGuardConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainMetadata {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_voxid_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainSlots {
    #[serde(default)]
    pub inputs: Vec<ChainInputSlot>,
    #[serde(default)]
    pub outputs: Vec<ChainOutputSlot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainInputSlot {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_source_kind: Option<InputSourceKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainOutputSlot {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_target_kind: Option<OutputTargetKind>,
}

/// Intermediate DSP node without `device_id` or endpoint kinds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableChainNode {
    pub id: String,
    pub kind: GraphNodeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bypass: bool,
    pub position: NodePosition,
    #[serde(default)]
    pub params: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableNodeGroup {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub node_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bypass: bool,
    #[serde(default = "default_group_position")]
    pub position: NodePosition,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortablePortRef {
    pub node_id: String,
    pub port: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableChainEdge {
    pub from: PortablePortRef,
    pub to: PortablePortRef,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainApplyMode {
    InsertIntoCurrent,
    ReplaceGraph,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChainSlotMapping {
    pub inputs: BTreeMap<String, String>,
    pub outputs: BTreeMap<String, String>,
}
```

`PortablePortRef` と `PortableChainEdge` は `GraphPortRef`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) の 157 行目〜160 行目）および `GraphEdgeConfig`（164 行目〜169 行目）と同型であり、`#[serde(deny_unknown_fields)]` を付けて未知キーを拒否する。
`default_group_position` は `crate::graph::default_group_position` を再利用する。

`validate_node_params`（[crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs) の 922 行目）と `check_howling_guard`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の 2666 行目）は `pub(crate)` に変更し、ポータブルチェーンの検証器から直接再利用する。

`*.voxid-chain.toml` の最小例は次のとおりである。

```toml
format_version = 1

[metadata]
name = "Streamer Clean Mic"
author = "Agency Audio Team"
description = "Gate, denoiser, 3-band EQ, compressor, and safety limiter for voice."
tags = ["voice", "streaming"]
min_voxid_version = "0.1.0"

[[slots.inputs]]
id = "mic-1"
label = "Main Mic"
suggested_source_kind = "physical_device"

[[slots.outputs]]
id = "out-1"
label = "Stream Out"
suggested_target_kind = "virtual"

[[nodes]]
id = "gate-1"
kind = "noise_gate"
enabled = true
position = { x = 220.0, y = 120.0 }

[[nodes]]
id = "comp-1"
kind = "compressor"
enabled = true
position = { x = 420.0, y = 120.0 }

[[edges]]
from = { node_id = "mic-1", port = "out" }
to = { node_id = "gate-1", port = "in" }

[[edges]]
from = { node_id = "gate-1", port = "out" }
to = { node_id = "comp-1", port = "in" }

[[edges]]
from = { node_id = "comp-1", port = "out" }
to = { node_id = "out-1", port = "in" }
```

## CLI の呼び出しとヘルプ

`crates/voxid-cli/src/main.rs` に `chain` サブコマンド（実装は新規 `crates/voxid-cli/src/chain_cmd.rs`）を追加する。
基本の呼び出し構文は次のとおりである。

```text
voxid chain export --out <FILE> [--name <NAME>] [--author <AUTHOR>] [--description <TEXT>] [--tag <TAG>...] [--include-howling-guard] [--include-voice-profiles]
voxid chain import <FILE|-> --map <SLOT=DEV_ID>... [--dry-run] [--as-config-profile <ID>] [--mode <insert|replace>]
```

`voxid chain export` の実行例と `voxid chain import` の実行例は次のとおりである。

```sh
voxid chain export --out streamer-mic.voxid-chain.toml --name "Streamer Clean Mic" --author "Audio Team"
voxid chain import streamer-mic.voxid-chain.toml --map mic-1=usb-mic --map out-1=stream-bus --dry-run
cat streamer-mic.voxid-chain.toml | voxid chain import - --map mic-1=usb-mic --map out-1=stream-bus --as-config-profile agency-mic
```

`voxid chain --help` の出力は次の文面とする。

```text
Export and import hardware-independent portable DSP chain presets (*.voxid-chain.toml)

Usage: voxid chain <COMMAND>

Commands:
  export  Export the current DSP chain without hardware UIDs, local paths, or secrets
  import  Validate, map slots, and import a portable DSP chain preset from a file or stdin
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

`voxid chain import` で `--dry-run` が指定されている場合は、`--map` の一部が未指定であっても構文、禁止キー、バージョン、件数上限、および内部トポロジ検証を実行し、含まれる処理の要約と必要スロット一覧を表示した上で終了コード `0` を返す（検証違反があれば非ゼロ終了する）。

## 不変条件

- `I1`: 任意の実在 `VoxidConfig` からエクスポートした `PortableChainPreset` の TOML には、`driver_device`、`audio_file`、`app_selector`、`assets`、`recording`、`local_bridge`、`auth_token`、`obs_websocket`、`password`、`password_env`、`network_audio`、`window_bounds`、`ui_layout`、および `monitor_device` のいずれのキーとローカル固有値も含まれず、かつ異なるハードウェア UID を持つ別の `VoxidConfig` へ全スロットをマッピングしてインポートしたとき、中間 DSP ノード種別とパラメータ、`node_groups`、および内部エッジ構成が一致して復元される。
- `I2`: インポート入力が `262_144` バイト（256 KiB）を超える場合、ノード数が `128`、エッジ数が `512`、`node_groups` 数が `32`、スロット数が片方向あたり `32`、または `embedded_voice_profiles` 数が `16` を超える場合、または禁止キーや未知キーを含む場合、パーサと検証器はエラーと平易な利用者向けメッセージを返し、設定とエンジン状態を変更しない。
- `I3`: インポート入力の `format_version` が `0` または `1` より大きい場合、または `min_voxid_version` が実行バイナリの SemVer より新しい場合、検証器は非互換エラーとアップグレード案内の平易なメッセージを返し、設定とエンジン状態を変更しない。
- `I4`: チェーン内のいずれかのノードパラメータ範囲違反、不正なノード種別（`Input` または `Output` の混入）、DAG 循環、グループ制約違反、スロットマッピング欠落、またはランタイムコミット失敗が発生したとき、`committed_config`、`desired_config`、`config.toml`、`config-profiles/`、および `profiles/` はインポート前の状態から変化しない。
- `I5`: GUI で現行構成へのインポートが成功した直後に Undo を 1 回実行すると、[ADR 0158](0158-declarative-state-reconciler-architecture.md) の `EngineReconciler::diff` を介してインポート直前の `VoxidConfig`（グラフ、`master_eq`、`howling_guard` を含む）が完全に復元される。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `driver_device` UID、`audio_file.path`、`local_bridge.auth_token`、`recording.output_dir`、`obs_websocket.password`、`window_bounds`、`ui_layout` を含む `VoxidConfig` をエクスポートする | 出力 TOML に禁止キーとローカル固有値が 1 件も含まれず、`slots` が抽象 ID へ置換されている | `I1` |
| エクスポートした TOML を、すべてのハードウェア UID とローカルパスが異なる別 `VoxidConfig` へ `--map` 付きでインポートする | 中間ノード構成、パラメータ、`node_groups`、および内部エッジ構成が元と一致して復元される | `I1` |
| サイズがちょうど `262_144` バイトの有効 TOML と、`262_145` バイトの TOML をインポートする | `262_144` バイトはサイズ検査を通過し、`262_145` バイトは `InputTooLarge` で拒否される | `I2` |
| ノード数が `128` と `129`、エッジ数が `512` と `513`、グループ数が `32` と `33` の各 TOML をインポートする | 上限ちょうどの入力は通過し、1 つ超えた入力は `LimitExceeded` で拒否される | `I2` |
| `auth_token`、`driver_device`、`password`、`audio_file`、または未知キー `evil_key` を含む TOML をインポートする | 禁止キーは `ForbiddenField`、未知キーは `UnknownField` で拒否され、平易な日本語と英語のメッセージが返る | `I2` |
| `format_version = 0`、`format_version = 2`、または `min_voxid_version = "99.0.0"` の TOML をインポートする | `UnsupportedFormatVersion` または `IncompatibleAppVersion` で拒否され、アップグレード案内が返る | `I3` |
| `gain_db = 999.0`、循環エッジ、中間 `nodes` 内の `kind = "input"`、またはスロット未割り当てでインポートする | エラーが返り、`committed_config`、`desired_config`、`config.toml`、`config-profiles/`、`profiles/` が変化しない | `I4` |
| `InsertIntoCurrent` または `ReplaceGraph` でインポート成功直後に Undo を 1 回実行する | `EngineReconciler::diff` 経由でインポート前の `VoxidConfig` が完全復元される | `I5` |

## 受けいれ条件

- `A1`: ある `VoxidConfig` からエクスポートした `*.voxid-chain.toml` に除外対象キーとローカル固有値が一切含まれず、別ハードウェア UID の `VoxidConfig` へインポートすると同一 DSP チェーンが復元されることを自動テストで確認する。
- `A2`: サイズ上限（`256 KiB`）、件数上限（ノード `128`、エッジ `512`、グループ `32`）、禁止キーおよび未知キー拒否、未来の `format_version` と `min_voxid_version` 拒否、およびパラメータ範囲とトポロジ違反の各失敗系で、生スタックトレースや `serde` 生文字列を含まない日本語および英語の平易なメッセージが返ることを自動テストで確認する。
- `A3`: GUI の「Export Shareable TOML」（ファイル保存とクリップボードコピー）および「Import Shareable TOML」（クリップボード貼り付けとファイル読み込み）で Preview & Slot Mapping ダイアログの要約表示、自動選択、デバイス不在警告、現行設定への挿入、新規構成プロファイル保存、および 1 回の Undo 復元が動作することを自動テストで確認する。
- `A4`: CLI の `voxid chain export --out <FILE> [--name <NAME>] [--author <AUTHOR>]` および `voxid chain import <FILE|-> --map <SLOT=DEV_ID>... [--dry-run] [--as-config-profile <ID>]` が終了コード、標準出力、標準エラー出力、およびエラー時や `--dry-run` 時の非破壊性を含めて仕様どおりに動作することを自動テストで確認する。

## テスト設計

テスト関数名は `adr` スキルの規則に従い、`adr0170_i<番号>_<内容>` および `adr0170_a<番号>_<内容>` とする。
すべてのテストは `#[ignore]` を付けずに `cargo test` で実行する。

- `crates/voxid/tests/adr0170_portable_chain.rs`（新規単体および結合テスト）:
  - `adr0170_i1_a1_export_strips_secrets_and_roundtrips_onto_different_hardware`: 機密情報とローカルパスを含む `VoxidConfig` からエクスポートして禁止キー不在を検証し、別ハードウェア UID 環境へインポートして中間 DSP ノード、パラメータ、`node_groups`、および内部エッジの一致を確認する。
  - `adr0170_i2_a2_size_and_count_limits_enforce_exact_boundaries`: `262_144` / `262_145` バイト、ノード `128` / `129`、エッジ `512` / `513`、グループ `32` / `33` の境界入力を検証する。
  - `adr0170_i2_a2_forbidden_and_unknown_keys_rejected_with_plain_errors`: `auth_token`、`driver_device`、`password`、`audio_file`、`network_audio`、および未知キーの拒否と、平易な日本語および英語メッセージに `serde` 生文字列が含まれないことを検証する。
  - `adr0170_i3_a2_format_version_and_min_voxid_version_rejected`: `format_version = 0`、`2`、および未来の `min_voxid_version` に対するエラーとアップグレード案内を検証する。
  - `adr0170_i4_invalid_params_topology_and_missing_slot_roll_back`: `gain_db` 範囲外、循環エッジ、グループ違反、中間 `nodes` への `Input` 混入、およびスロット欠落で状態が一切変化しないことを検証する。
- `crates/voxid-gui/tests/adr0170_chain_import_export_ui.rs`（新規 GUI テスト、GPUI `test-support`）:
  - `adr0170_i5_a3_gui_export_import_preview_mapping_and_single_undo`: Export のファイル保存とクリップボードコピー、Import の Preview & Slot Mapping 要約表示、1 件一致時の自動選択、0 件時の警告、現行構成への適用、新規構成プロファイル保存、および 1 回の Undo による完全復元を検証する。
- `crates/voxid-cli/tests/adr0170_chain_cli.rs`（新規 CLI テスト）:
  - `adr0170_i1_i2_i4_a4_chain_cli_export_import_stdin_and_dry_run`: `voxid chain export`、`voxid chain import <FILE>`、標準入力 `-`（上限超過含む）、`--dry-run` の非破壊性、`--as-config-profile` 保存、および失敗時の終了コードと平易なエラー出力を検証する。

## トレードオフ

禁止キーを黙って無視せず厳格に拒否する方針は、古い手書き TOML や `config.toml` をそのまま貼り付けた利用者にエラーを表示する手間を生む。
しかし、共有用フォーマットとローカル設定の境界を明確に保ち、認証情報や任意パスの混入リスクを確実に断つ方が安全性とサポート効率の面で優れる。

また、インポート時に `node_groups` と `nodes` の件数やファイルサイズを `256 KiB`、`128` ノード、`512` エッジ、`32` グループへ制限すると、極端に巨大な研究用グラフは扱えなくなる。
一方で、配信向けの DSP チェーンであればこの上限で十分であり、外部から貼り付けた悪意ある巨大 TOML によるメモリ枯渇や UI 停止を確実に防げる。

さらに、GUI で Undo 履歴を 1 ステップに集約するためにインポート前の `VoxidConfig` スナップショットを保持するとメモリ使用量がわずかに増える。
それでも、非エンジニアが「試しに配布プリセットを当てて、気に入らなければワンクリックで戻す」体験を実現するには不可欠なコストである。

## 参考文献

- [ADR 0003: ステレオ音声ミキサー、ルーティングエンジンおよびスナップショットの設計](0003-stereo-mixer-routing-and-snapshots.md)
- [ADR 0011: ノードエディタおよび編集可能オーディオグラフの設計](0011-node-editor-audio-graph.md)
- [ADR 0021: ハウリング検出および自動保護（減衰と一時無効化）の設計](0021-howling-detection-and-auto-protection.md)
- [ADR 0038: 声変換エンジンとプロファイル管理](0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0040: デバイス別・マスターパラメトリック EQ パネルとノイズ抑制・パイプライン管理](0040-device-and-master-eq-panel-and-denoiser.md)
- [ADR 0091: ノードエディタの空グループ作成ボタンと縦積み直列実行およびグループ IN/OUT ポート](0091-node-editor-empty-group-button.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [ADR 0161: OBS WebSocket v5 連携によるシーン連動プリセット切替](0161-obs-websocket-scene-preset-switching.md)
- [ADR 0167: 複数の構成プロファイル管理と宣言的切替](0167-multiple-configuration-profiles.md)
- [ADR 0169: ネットワーク音声受信サーバーとリモート入力ソース](0169-network-audio-server-and-remote-sources.md)
- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs)
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)
- [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs)
- [Cargo.toml](../../Cargo.toml)
