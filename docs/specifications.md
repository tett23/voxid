# voxid 仕様書

この文書は、`voxid` の現在の振る舞いとリポジトリ構成を定義する。
未実装の機能は [docs/roadmap.md](roadmap.md) に記載し、ここには書かない。

## リポジトリ構成

リポジトリは、3 つのクレートを持つ Cargo ワークスペースとして構成している（[ADR 0001](adr/0001-crate-layout-cli-and-plaintext-config.md)）。
コアライブラリ `voxid` は設定モデルと設定の検証を提供し、CLI バイナリ `voxid` と GUI バイナリ `voxid-gui` はこのライブラリに依存する。
仮想音声デバイスと GUI の画面はまだ実装していない。

| パス | 役割 |
| --- | --- |
| `Cargo.toml` | ワークスペース定義（Rust edition 2024、ライセンス MIT、共通の依存クレートの版） |
| `crates/voxid/` | コアライブラリ `voxid`（設定モデル、TOML の読み書き、検証、設定の編集操作、ステレオミキサー） |
| `crates/voxid-cli/` | CLI クレート `voxid-cli`（生成するバイナリ名は `voxid`） |
| `crates/voxid-gui/` | GUI クレート `voxid-gui` の最小限のスケルトン（生成するバイナリ名は `voxid-gui`） |
| `docs/adr/` | Architecture Decision Record の格納先 |
| `docs/specifications.md` | 現在の振る舞いの仕様書 |
| `docs/roadmap.md` | 実装予定の項目と未決事項 |
| `docs/research/` | 技術調査の記録と図解 |
| `docs/mockups/` | UI モックと画面構成の解説 |
| `.githooks/pre-commit` | `adr-guard pre-commit` を実行する Git フック |
| `.github/workflows/ci.yml` | 文書変更判定、ADR 検査、Rust の整形検査、lint、テスト、Wasm ビルドを実行する CI ワークフロー |
| `scripts/ci-docs-only.sh` | 文書のみの変更を判定するスクリプト |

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

## ミキサーとルーティング

`MixerEngine` は、任意の数の入力チャンネルと出力バスを同時に処理するステレオ前提のミキサーである（10 以上の入力および出力を推奨最小数 `MIN_MIXER_CHANNELS` として定める）。
起動時に `EngineSettings` で指定したサンプルレート（既定値 48,000 Hz）、最大ディレイ時間（既定値 500.0 ms）、および最大ブロックフレーム数（既定値 1024）に基づき、必要なバッファを事前確保する。
`MixerEngine::prepare` でスナップショットの検証とバッファ確保を済ませてから `MixerEngine::install` または `MixerEngine::apply_snapshot` で状態を置き換えるため、`MixerEngine::process` は動的メモリ確保とロックを行わずに動作する。

各入力チャンネルは、有効化（`enabled`）とミュート（`muted`）、位相反転（`phase_invert`）、ディレイ補正（`delay_ms`）、変換ステージ（`ConversionStage`、`conversion_bypass` で素通し可能）、ゲイン（`gain_db`）、等電力ステレオ定位（`pan`）、およびソロモニター（`SoloMode::Off`、`Pfl`、`Afl`）を持つ。
等電力ステレオ定位は `pan` を `[-100.0, 100.0]` にクランプして角度へ変換し、左ゲインの二乗と右ゲインの二乗の和を 1.0 に保つ。
ディレイ補正は、`round(delay_ms * sample_rate / 1000.0)` サンプル分の遅延をブロックをまたいで維持する。

DCA グループ（`DcaGroupConfig`）は、メンバー入力を論理的に束ねる制御層であり、折りたたみ状態（`collapsed`）、有効化、ミュート、ソロ、およびグループマスターゲイン（`master_gain_db`）を保持する。
メンバー入力の Post-Fader 実行時ゲインには `input.gain_db + group.master_gain_db` を適用し、入力側の `gain_db` 設定値は変更しない。
入力チャンネルまたは所属する DCA グループが無効またはミュートのとき、その入力は出力バスおよびモニター出力へ無音のみを寄与する。

各入力は、任意の出力バス（`OutputBusConfig`）へセンド量（`level_db`）とタップ位置（`SendTap::PreFader` または `PostFader`）を指定して信号を送れる。
各出力バスはマスターゲイン（`master_gain_db`）、ミュート（`muted`）、およびモニター切り替え（`monitor`）を持つ。
いずれかの入力または DCA グループでソロが有効なときは、出力バスのルーティングを変えずにソロ対象（入力の PFL はフェーダー前段、入力の AFL およびグループソロはフェーダー後段）を合算してモニター出力へ送る。
ソロがすべて無効なときは、`monitor` が有効な出力バスの出力を合算してモニター出力へ送る。

ミキサー全体の状態（`version`、`name`、`monitor_device`、入力、DCA グループ、出力バス、およびセンド）は `MixerSnapshot` として保持し、`to_plaintext` と `from_plaintext` により TOML 形式で保存および復元する。
検証時には、入力、DCA グループ、および出力バスの ID 重複、存在しないグループおよびバスへの参照、ならびに負または非有限のディレイ値を拒否する。

## 設定ファイル

設定はプレーンテキストの TOML で保存する。
メイン設定ファイルは `config.toml` であり、スナップショットは `config.toml` と同じディレクトリの `snapshots/<id>.toml` に置く。
プロファイルのパスは `profiles/<id>.toml` と定めているが、プロファイルを使う機能はまだ無い。
`<id>` に使える文字は英数字、`-`、`_`、`.` であり、先頭の `.` は使えない。

`config.toml` のルートは次のキーを持つ。

| キー | 型 | 内容 |
| --- | --- | --- |
| `schema_version` | 整数 | 設定の形式の版。`1` だけを受けつける |
| `audio` | テーブル | `sample_rate`（Hz）と `buffer_frames` |
| `active_snapshot` | 文字列（省略可） | 最後に適用したスナップショットの `id` |
| `active_profile` | 文字列（省略可） | 選択中のプロファイルの `id` |
| `inputs` | テーブルの配列 | 入力デバイス（`id`、`name`、`enabled`、`driver_device`、`gain_db`、`pan`、`mute`、`solo`、`phase_invert`、`delay_ms`、`bypass`） |
| `outputs` | テーブルの配列 | 出力デバイス（`id`、`name`、`enabled`、`driver_device`、`gain_db`、`mute`） |
| `groups` | テーブルの配列 | チャンネルグループ（`id`、`name`、`kind` は `dca` か `link`、`member_ids`、`gain_db`、`mute`） |
| `sends` | テーブルの配列 | 入力から出力へのセンド（`input_id`、`output_id`、`level_db`、`tap` は `pre_fader` か `post_fader`、`enabled`） |

設定ファイルを読み込むときと書き出すときは、設定を検証する。
検証は次の条件を確かめ、満たさない設定をエラーとする。

- `schema_version` が `1` である。
- `inputs`、`outputs`、`groups` の各要素の `id` が空文字列ではなく、それぞれの配列の中で一意である。
- `sends` の `input_id` が `inputs` に、`output_id` が `outputs` に存在する。
- `groups` の `member_ids` の各要素が、`inputs` または `outputs` に存在する。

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
| `voxid devices add --kind input\|output --id <ID> [--name <NAME>]` | 中立のパラメータを持つ有効なデバイスを追加する。`--name` を省くと `id` を名前に使う |
| `voxid devices remove --id <ID> [--kind input\|output]` | デバイスを削除し、そのデバイスを参照するセンドとグループのメンバーも削除する |
| `voxid devices enable --id <ID> [--kind input\|output]` | デバイスを有効にする |
| `voxid devices disable --id <ID> [--kind input\|output]` | デバイスを無効にする |
| `voxid devices gain --id <ID> --db <DB> [--kind input\|output]` | デバイスのゲインを dB で設定する。有限の値だけを受けつける |
| `voxid snapshot apply <ID>` | `snapshots/<ID>.toml` を読み、`inputs`、`outputs`、`groups`、`sends` を置き換えて `active_snapshot` を `<ID>` にする |
| `voxid run` | 設定ファイルを読み込んで検証し、ヘッドレス実行ループを開始する。`SIGINT`、`SIGTERM`、`SIGHUP` を受けると終了コード 0 で終了する |

設定ファイルが存在しないとき、`run` 以外のコマンドは既定の設定を使う。
既定の設定は、`schema_version = 1`、`sample_rate = 48000`、`buffer_frames = 256` を持ち、デバイスを持たない。
設定を変えるコマンドは、成功したときだけ設定ファイルを書き出し、ファイルが無ければ作る。
`run` は、設定ファイルが存在しないときにエラーで終了する。

設定を変えるコマンドは、失敗したときに設定ファイルを変更しない。
失敗する例は、存在しない `id` の指定、重複する `id` の追加、存在しないスナップショットの指定、および検証に通らない結果である。
入力と出力が同じ `id` を持つときは、`--kind` を指定しないとエラーになる。
エラーのとき、CLI は標準エラーへ `voxid: error:` で始まるメッセージを出し、終了コード 1 で終了する。
引数の誤りのときは、`clap` の規約に従い終了コード 2 で終了する。

`voxid --help`、`voxid devices --help`、および `voxid snapshot --help` のヘルプの文面は、[ADR 0001](adr/0001-crate-layout-cli-and-plaintext-config.md) の定義と一致する。

## GUI

`voxid-gui` は、ワークスペースの構成を示す最小限のスケルトンである。
現在は `voxid` ライブラリだけに依存し、起動すると版を標準出力へ出して終了する。

## 技術前提

実装言語には Rust（edition 2024）を用いる。
GUI フレームワークには GPUI を用いる予定である。
音声処理はステレオ（OBS などの配信ソフトウェアとの接続を想定した 48 kHz）を前提とする。
利用者がブラウザ上で動作を試して利用可否を判断できるよう、コア機能と GUI は Wasm（ブラウザ向け）および WASI ターゲットへの対応を前提とする。
