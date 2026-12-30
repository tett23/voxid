# voxid

[English](README.md)

この文書は [README.md](README.md) の日本語訳であり、正本は英語版である。

`voxid` は、Rust と GPUI を用いてリアルタイムの声変換を実現する仮想音声デバイスのプロジェクトである。
現在このリポジトリは初期セットアップ段階にあり、実装予定の機能は [docs/roadmap.md](docs/roadmap.md) で管理している。

## 計画している機能

本プロジェクトは、ステレオ前提の仮想音声デバイスとして複数の入力と複数の出力を扱い、OBS Studio などの配信ソフトウェアや手元でのフォーリー収録向けにリアルタイムの声変換と音声処理を提供することを目的とする。
多出力対応の音声ミキサー（ソロ、出力バス別センド量、Pre/Post Fader、DCA グループ、サイドチェインダッキング、ディレイ補正、位相反転、スナップショット、LUFS と True Peak 計測）、編集可能な DSP パイプライン（イコライザー、`VoiceIsolation` によるニューラルノイズ抑制・音響エコーキャンセラ、ノイズ抑制、ノイズゲート、コンプレッサー、リミッター、ゲイン調整、リバーブ、声変換、VST プラグイン）、手動および動的な声変換、複数の声プロファイル管理、ステレオ定位の調整、入力ごとの変換バイパス、録音機能、デバイスの追加と削除の UI、2D と 3D の波形表示、およびブラウザ上で動作を試せる Wasm と WASI 対応を計画している。
現在の状態は [docs/specifications.md](docs/specifications.md) に記載している。

## 始め方

このリポジトリは、3 つのクレートを持つ Cargo ワークスペースである。
クレートは、コアライブラリ `voxid`（`crates/voxid`）、コマンドラインインタフェース `voxid`（`crates/voxid-cli`）、およびデスクトップアプリケーション `voxid-gui` のスケルトン（`crates/voxid-gui`）である。
ワークスペース全体のテストは Cargo で実行する。

```sh
cargo test --workspace
```

`voxid-cli` の結合テストで `voxid` を起動するときは、`isolated_voxid`（`crates/voxid-cli/tests/common/mod.rs`）を使う。このヘルパーは、手元の常駐デーモン、設定、ログにテストが触れないようにする（[root ADR 0224](docs/adr/0224-test-isolation-from-resident-daemon.md)）。

CLI は設定をプレーンテキストの TOML ファイルに保存する。
`--config <PATH>` と環境変数 `VOXID_CONFIG` のどちらも指定しないとき、CLI はカレントディレクトリの `config.toml` を使う。
次のコマンドは、デバイスを追加し、デバイスを一覧し、状態を表示し、設定を検証してからヘッドレス実行ループを開始する。

```sh
cargo run -p voxid-cli -- devices add --kind input --id mic-main --name "Main Mic"
cargo run -p voxid-cli -- devices list
cargo run -p voxid-cli -- status
cargo run -p voxid-cli -- run
cargo run -p voxid-cli -- daemon logs --lines 50
```

常駐デーモンの診断ログは、既定で macOS が `~/Library/Logs/voxid/`、Linux が `$XDG_STATE_HOME/voxid/`（または `~/.local/state/voxid/`）、Windows が `%LOCALAPPDATA%\voxid\logs\` に保存される。
環境変数 `VOXID_LOG_DIR` または `config.toml` の `[logging].dir` で出力先を変更でき、`voxid daemon logs`（`--lines`、`--follow`、`--bootstrap`、`--path`）またはトレイメニューの `Open Logs` から参照できる。
macOS の `.pkg` で更新すると、仮想音声ドライバーが変わったときだけ、Mac 全体の音が短く途切れる（`root ADR 0248`）。
デスクトップ GUI では、トップバーのオーディオ状態ピル（`ACTIVE`、`DEGRADED`、`STOPPED`、`NOT RESPONDING`、または `STARTING`）をクリックすると原因診断および復旧モーダルが開き、平易な原因説明、秘密情報をマスクした診断サマリーのコピー、および端末操作不要の復旧アクション（音声 I/O やデーモンの再起動、安全バッファ 512 フレームへの切替、ドライバや権限の管理、診断ログの参照）を実行できる。
`BGM Deck` と `Foley Loops` のパネルは、`voxid bgm play` などで始めたものも含めて、再生しているものを表示する（`root ADR 0238`）。
プレーヤーが終わった後は `PLAYER STOPPED` と `Start Player` を、デーモンがプレーヤーに対して古いときは `DAEMON OUTDATED` と `Restart Daemon` を示す。
デーモンが 3 秒応答しないと、ピルは `NOT RESPONDING` になり、応答が戻るまで変更を受け付けない（`root ADR 0243`）。デーモンが音声機器を開くか閉じる間は、GUI は動き続け、60 秒までは `NOT RESPONDING` にしない。その間に行ったミキサーのほかの変更は、その後で効く（`root ADR 0263`、`root ADR 0278`）。戻らないときは、トレイメニューの `Restart Daemon` で再起動する。デーモンが数秒待っても止まらなければ、GUI は強制の再起動をするかを確認する。強制の再起動は、デーモンをすぐに終わらせるので、録音中なら終わりの最大で約 5 秒が欠けることがある（一部は `voxid record repair` で戻せる）。画面の無いサーバーでは、デーモンと同じ利用者で、同じ `VOXID_RUNTIME_DIR` を指定して `voxid daemon restart --force` を実行する（`root ADR 0255`）。デーモンがまだ起動中のときは、代わりに `STARTING` と示すので、終わるのを待つ。負荷の高いマシンでは、1 分ほどかかることがある。この間は、`Restart Daemon` と `voxid daemon restart` も、デーモンを止めずに待つ（`root ADR 0260`）。
OBS などのキャプチャと併用するときの CPU 負荷を下げるため、波形だけの更新では波形トラックだけを再描画し、`Settings -> Appearance` の `Waveform refresh rate` で波形の更新間隔を既定の `30 fps` から `15 fps` または `10 fps` に下げられる（`[ui_layout].waveform_refresh_rate` に保存する、`root ADR 0222`）。

### 音声ファイルとプレーヤー

BGM デッキの曲、フォーリーループ、SE パッドは、デーモンとは別のプログラムであるプレーヤーが鳴らす。音声ファイルの読みこみがデーモンを待たせないためである（[root ADR 0262](docs/adr/0262-move-audio-file-playback-out-of-daemon.md)）。
プレーヤーは、必要になると GUI と CLI が起動する。
ファイルの一覧は、`config.toml` の隣の `player.toml` にある。この版を初めて起動すると、一覧がそこへ移り、元のファイルの控えが `.pre-adr0262.bak` を足した名前で残る。

`voxid player status` は、プレーヤーが動いているか、読めないファイル、HTTP の口を表示する。
HTTP での再生は、デーモンの口ではなく、プレーヤーの口（既定のポートは 19841）で受ける。デーモンの口は再生を断り、新しいアドレスを示す。
口は `player.toml` の `[http]` の `enabled`、`port`、`auth_token` で設定する。ポートとトークンは、プレーヤーを次に起動したときから効く。`[local_bridge]` の設定とトークンは、一度だけここに写る。`auth_token` が無ければ起動のたびに新しいトークンを作り、`voxid player status --show-token` が表示する。

前の版に戻すには、次のように行う。

1. GUI を終了し、`voxid daemon stop` を実行する。プレーヤーも止まる。
2. サービスを登録しているなら、`voxid player uninstall` を実行する。前の版は、プレーヤーのサービスを知らない。
3. `config.toml.pre-adr0262.bak` を `config.toml` に上書きする。`config-profiles.pre-adr0262.bak/` があれば、中のファイルをすべて `config-profiles/` の同じ名前のファイルに上書きする。
4. `player.toml` の名前を変える。後で新しい版に戻したときに、もう一度移すためである。
5. 前の版を入れる。サービスを使うなら、その版の `voxid daemon install` を実行する。

新しい版にした後の変更は、控えには無い。
二度以上移したときは、番号の無い控えが一番新しく、`config.toml.pre-adr0262.bak.1` と `config-profiles.pre-adr0262.bak.1/` が一番古い。
ほかの手順を行わずに `player.toml` だけを消すと、音声ファイルの一覧が抜けた後のファイルの控えをもう一度作る。このとき番号の無い控えには一覧が無いので、一覧のある控えのうち、番号が一番大きいものを使う。
移した後に前の版が書いたファイルは、一覧を消す前に、`.older-version.bak` を足した名前で控えを残す。

コマンドの一覧と設定ファイルの形式は [docs/specifications.md](docs/specifications.md) に記載している。

macOS の Match Output では、FOSTEX HP-A4 が44.1 kHz・512フレームでグラフを駆動し、有効な System Audio 入力が1本のとき、32フレームのタップと64フレームの ASRC 余裕を使う。適用に失敗した場合は従来の構成で起動する。ステータス欄には推定遅延を表示する。 [HP-A4 の低遅延構成](docs/adr/0299-apply-validated-macos-system-audio-latency-profile.md)

## 開発環境のセットアップ

このリポジトリは、`docs/adr/` 配下のコミット済み ADR を保護するために `adr-guard` を使用する。
クローンごとに次のコマンドを実行し、リポジトリの Git フックを有効にする。

```sh
git config core.hooksPath .githooks
```

## ドキュメント

`docs/` ディレクトリには、仕様書、ロードマップ、および Architecture Decision Record（ADR）を配置する。
新しい機能を実装する前に、`docs/adr/` へ ADR を作成する。

- [docs/specifications.md](docs/specifications.md)：現在の振る舞いとリポジトリ構成。
- [docs/roadmap.md](docs/roadmap.md)：実装予定の機能と未決事項。
- [docs/adr/](docs/adr/)：Architecture Decision Record。

## ライセンス

このプロジェクトは MIT ライセンスのもとで公開している。
詳細は [LICENSE](LICENSE) を参照する。
