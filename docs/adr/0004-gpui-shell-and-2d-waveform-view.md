# ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー

Status: superseded-pending [{"part":"I7（絞り込みに従わない録音の行の追加）","by":["docs/adr/0237-live-recording-waveform-row.md"],"kind":"supplement"}]

## 文脈

`voxid` は、`v1.0.0-rc.1` において 10 個以上の入力と 10 個以上の出力を同時に扱う仮想音声デバイスおよび OBS 代替ミキサーの GUI 基盤を必要としている。
[docs/roadmap.md](../roadmap.md) では、`v1.0.0-rc.1` の範囲として GPUI アプリケーションの骨格、10 個以上の入出力に対応する左サイドバー、OBS 風のグループとミキサーインスペクタ、および縦並びの 2D 波形表示を定めている。

一方、画面全体の設計は [docs/mockups/README.md](../mockups/README.md) に記した 3 ペイン構成まで検討が進んでいる。
ただし、声変換パイプライン編集、EQ パネル、録音機能、および 3D 波形パネルは `v1.0.0-rc.2` 以降の実装対象である。

そのため、`v1.0.0-rc.1` で先行して実装する 3 ペイン骨格、左サイドバーのミキサー操作 UI、およびオーディオスレッドからロックフリーで計測値を受け取る中央ペインの 2D 波形ビューについて、責務境界とデータ構造を本 ADR で確定する。

## 調査した事項

現在のリポジトリには依存クレートがまだ登録されていない。
`Cargo.toml` の `[dependencies]` は空であり、`src/main.rs` は `voxid` を標準出力へ出力する最小構成である ([Cargo.toml](../../Cargo.toml), [docs/specifications.md](../specifications.md))。

スコープの切り分けは [docs/roadmap.md](../roadmap.md) で確認した。
`v1.0.0-rc.1` には GPUI 骨格、入出力デバイスの追加削除と検索、グループとスナップショットを含む音声ミキサー、および縦並び 2D 波形表示が割り当てられている。
声変換パイプライン編集、サイドチェインダッキング、EQ パネル、および録音は `v1.0.0-rc.2` に分離されている。
3D 波形パネルは `v1.0.0-rc.3` に分離されている。

描画とスレッド間通信の方式は [docs/research/2026-12-16-technical-research.md](../research/2026-12-16-technical-research.md) で確認した。
GPUI は `prepaint` と `paint` の 2 段階クロージャを受け取る `gpui::canvas` 要素を持ち、2D 波形の直接描画に適している。
また、リアルタイムオーディオスレッドでは動的メモリ確保とロックを排除し、`ringbuf` などのロックフリー構造と事前確保済みバッファのみで処理する必要がある。

画面レイアウトの要素配置は [docs/mockups/README.md](../mockups/README.md) で確認した。
画面は上部バーと 3 ペインで構成し、左サイドバーの上部に入出力とグループの一覧、下部にミキサーインスペクタを配置し、中央ペインの上段に縦並びの 2D 波形ビューを配置する。

なお、採用予定の `gpui` クレートおよび `ringbuf` クレートの具体的な最新 API シグネチャと、10 トラック以上を 60 FPS 以上で描画した際の実機フレーム時間は本ワークツリーでは未ビルドのため未確認である。

## 実装すること

本 ADR では、`v1.0.0-rc.1` に向けた GUI シェルと 2D 波形ビューの基盤を以下の 5 点に分けて実装する。

### 1. 上部バーと 3 ペインレイアウト骨格

ウィンドウ上部に上部バーを配置し、ウィンドウ下部を左サイドバー、中央ペイン、および右ペインの 3 ペインレイアウトとして構築する。
上部バーにはミキサースナップショットの選択ドロップダウン、マスターバイパストグル、およびオーディオエンジン状態（稼働状態、サンプルレート、ブロックサイズ、および推定遅延）を表示する。
右ペインは `v1.0.0-rc.2` 以降の変換パイプライン編集用スロットとして折りたたみ可能な骨格のみを用意し、既定では折りたたんだ状態とする。

### 2. 左サイドバーの入出力一覧とグループ管理

左サイドバー上部に、10 個以上の入力および出力チャンネルでも一覧性を保つ高密度なスクロールリストを配置する。
リスト上部にはテキスト検索欄、「有効のみ」フィルタトグル、デバイス追加ボタン、および新規グループ追加ボタンを配置する。
入力チャンネルは OBS Studio のソースフォルダのようにグループ単位で折りたたみでき、グループ単位の有効無効、ソロ、一括ゲイン調整、所属グループ変更、およびグループ削除を受け付ける。
各チャンネル行にはワンクリックで切り替えられる有効無効トグル、ソロトグル（入力）、モニター聴取トグル（出力）、音量フェーダー、および削除操作を配置し、出力一覧上部には物理モニター先デバイスの選択欄を置く。

### 3. 左サイドバー下部のミキサーインスペクタ

左サイドバー下部にミキサーインスペクタを配置し、選択中のチャンネル（入力または出力バス）またはグループの詳細パラメータを編集できるようにする。
対象パラメータは、入力、出力バス、およびグループすべての音量調節（ゲイン dB フェーダー）、ステレオ定位（L から R）、ディレイ補正（ms）、位相反転（φ）、変換バイパス、および出力バスごとのセンド量（dB）と Pre Fader または Post Fader の切り替えである。
編集された値は UI スレッドのモデルを更新し、オーディオ処理スレッドへロックフリーに伝播する。

### 4. 中央ペインの縦並び 2D 波形ビュー

中央ペインに、`gpui::canvas` を用いた縦並び 2D 波形ビューを配置する。
上部ツールバーには表示対象切り替え（有効のみ、すべて、選択中のみ）、時間軸切り替え（500 ms、2 s、10 s）、および波形更新を一時停止するフリーズトグルを配置する。
各トラックには、dBFS グリッド（0、-6、-12、-24、および -48 dBFS）、ステレオ L と R を上下に分離した Peak と RMS の二層波形エンベロープ、True Peak（dBTP）数値、瞬間または短期ラウドネス（LUFS）数値、およびクリックで手動リセットできる CLIP ホールド表示を描画する。

### 5. オーディオスレッドからのロックフリースナップショット供給

オーディオスレッドは、約 10 ms 相当のブロック集計ごとに事前確保済みの SPSC ロックフリーリングバッファへ `WaveformBucket` を書き込む。
UI スレッドは描画フレームごとにリングバッファをドレインし、チャンネルごとの表示履歴リングバッファ（最大 10 s 分の 1000 バケット）へ蓄積する。
さらに、利用者がブラウザ上で動作を試して判断できるよう、UI 層はネイティブのウィンドウ API やスレッド API へ直接依存せず、GPUI の Wasm（WebGPU および WebGL）ターゲットでも同一のレイアウトと `gpui::canvas` 描画が動作する構成とする。

## 実装しないこと

声変換パイプラインのステージ編集（右ペイン内部）、サイドチェインダッキング設定、個別およびマスター EQ パネル、フォーリー収録用の録音ボタンと録音処理、複数声プロファイルの切り替え、および TOML プレビュー UI は `v1.0.0-rc.2` の対象であるため実装しない。
ウォーターフォールやスペクトログラムを描画する 3D 波形パネルおよび独立ウィンドウ分離は `v1.0.0-rc.3` の対象であるため実装しない。
VST プラグインスロット UI は `v1.0.0-rc.4` の対象であるため実装しない。
仮想音声ドライバの内部処理や音声 DSP の詳細実装は別 ADR の対象とし、本 ADR では UI 状態モデルとロックフリー計測データ境界のみを定義する。

## 型とデータ構造

GUI シェル、ミキサー操作状態、およびスレッド間スナップショット転送で用いる型を次のように定義する。

```rust
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChannelId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GroupId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BusId(pub u32);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SnapshotId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoDirection {
    Input,
    Output,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrePostMode {
    PreFader,
    PostFader,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BusSend {
    pub bus_id: BusId,
    pub level_db: f32,
    pub mode: PrePostMode,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChannelMixerState {
    pub id: ChannelId,
    pub name: String,
    pub direction: IoDirection,
    pub group_id: Option<GroupId>,
    pub enabled: bool,
    pub solo: bool,
    /// 許容範囲は -60.0 から 12.0 dB とする。
    pub gain_db: f32,
    /// 許容範囲は -1.0（L）から 1.0（R）とする。
    pub pan: f32,
    /// 許容範囲は 0.0 から 500.0 ms とする。
    pub delay_ms: f32,
    pub phase_inverted: bool,
    pub conversion_bypass: bool,
    pub bus_sends: Vec<BusSend>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IoGroup {
    pub id: GroupId,
    pub name: String,
    pub collapsed: bool,
    pub enabled: bool,
    pub solo: bool,
    /// 許容範囲は -60.0 から 12.0 dB とする。
    pub gain_db: f32,
    pub member_ids: Vec<ChannelId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionTarget {
    Channel(ChannelId),
    Group(GroupId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarFilter {
    pub query: String,
    pub enabled_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaveformScope {
    EnabledOnly,
    All,
    SelectedOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timebase {
    Ms500,
    Sec2,
    Sec10,
}

impl Timebase {
    /// 1 バケットを 10 ms 相当としたときの表示バケット数を返す。
    pub const fn visible_bucket_count(self) -> usize {
        match self {
            Self::Ms500 => 50,
            Self::Sec2 => 200,
            Self::Sec10 => 1000,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AudioEngineStatus {
    pub running: bool,
    pub sample_rate_hz: u32,
    pub block_size_frames: u32,
    pub estimated_latency_ms: f32,
}

/// オーディオスレッドから SPSC リングバッファ経由で送る固定サイズ計測バケット。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaveformBucket {
    pub channel_id: ChannelId,
    pub seq: u64,
    pub peak_l_linear: f32,
    pub peak_r_linear: f32,
    pub rms_l_linear: f32,
    pub rms_r_linear: f32,
    pub true_peak_dbtp: f32,
    pub lufs_momentary: f32,
    pub clipped: bool,
}

#[derive(Debug, Clone)]
pub struct TrackWaveformHistory {
    pub channel_id: ChannelId,
    /// 最大 1000 バケット（10 s 相当）を保持する。
    pub buckets: VecDeque<WaveformBucket>,
    pub true_peak_hold_dbtp: f32,
    pub lufs_display: f32,
    pub clip_latched: bool,
}

#[derive(Debug, Clone)]
pub struct VoxidShellState {
    pub active_snapshot: SnapshotId,
    pub snapshots: Vec<SnapshotId>,
    pub master_bypass: bool,
    pub audio_status: AudioEngineStatus,
    pub groups: Vec<IoGroup>,
    pub channels: Vec<ChannelMixerState>,
    pub selected_target: Option<SelectionTarget>,
    pub sidebar_filter: SidebarFilter,
    pub waveform_scope: WaveformScope,
    pub timebase: Timebase,
    pub frozen: bool,
    pub right_pane_collapsed: bool,
    pub histories: HashMap<ChannelId, TrackWaveformHistory>,
}
```

## 不変条件

- I1: `ChannelMixerState` と `IoGroup` の数値パラメータを更新するとき、`gain_db` は `-60.0` 以上 `12.0` 以下、`pan` は `-1.0` 以上 `1.0` 以下、`delay_ms` は `0.0` 以上 `500.0` 以下に常に収まる。
- I2: `SidebarFilter` を適用した一覧は、検索文字列 `query` が空であるか大文字小文字を区別せずチャンネル名または所属グループ名に部分一致し、かつ `enabled_only` が真のときは `enabled == true` の要素のみを含む。
- I3: 登録されたチャンネルまたはグループのうち `solo == true` のものが 1 つ以上存在する場合、モニター出力が有効となるのは `solo == true` の対象のみであり、すべての `solo` が偽の場合は `enabled == true` の対象が有効となる。
- I4: `frozen == true` の間は、リングバッファから新しい `WaveformBucket` を読み出しても `TrackWaveformHistory` の描画対象バケット列を更新せず、フリーズ開始時点の表示波形を保持する。
- I5: `TrackWaveformHistory` の `clip_latched` は、`clipped == true` の `WaveformBucket` を受信すると真になり、手動の CLIP リセット操作が実行されるまで偽に戻らない。
- I6: `TrackWaveformHistory` が保持する `buckets` の要素数は常に 1000 以下であり、かつオーディオスレッド上の `WaveformBucket` 生成と SPSC リングバッファ書き込みは動的メモリ確保とロックを行わない。
- I7: `WaveformScope` が `EnabledOnly` のときは `enabled == true` のチャンネルのみ、`SelectedOnly` のときは `selected_target` に一致するチャンネル群のみ、`All` のときは全登録チャンネルが縦並び 2D 波形ビューの描画対象となる。

境界の入力と期待する振る舞いは次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| チャンネル 0 件かつ空の検索文字列 | 左サイドバーと 2D 波形ビューが空状態となりパニックしない | I2, I7 |
| チャンネル 1 件で `gain_db = 24.0`、`pan = -1.5`、`delay_ms = -5.0` を設定 | `gain_db = 12.0`、`pan = -1.0`、`delay_ms = 0.0` にクランプされる | I1 |
| 12 チャンネルのうち 1 件のみ `solo = true` に設定 | その 1 チャンネルのみがモニター対象になり他は非ソロ扱いとなる | I3 |
| 履歴 1000 バケットの状態で 1001 個目の `WaveformBucket` を受信 | 最古の 1 バケットが破棄され、保持件数が 1000 件のまま維持される | I6 |
| `clip_latched == true` かつ `clipped == false` のバケットを連続受信後に手動リセット | 受信中は `clip_latched == true` を保ち、リセット操作直後に偽となる | I5 |
| `frozen == true` の状態で 100 個の `WaveformBucket` を受信 | 表示中の波形バケット列がフリーズ前の状態から変化しない | I4 |

## 受けいれ条件

- A1: 上部バーにスナップショット選択、マスターバイパストグル、およびオーディオ状態が表示され、スナップショット切り替えとマスターバイパス操作が `VoxidShellState` へ即座に反映される。
- A2: 10 個以上の入力および出力チャンネルを登録した状態で、左サイドバーの検索フィルタ、有効のみフィルタ、グループの折りたたみ、ワンクリックの有効無効とソロ切り替え、ならびにデバイスとグループの追加削除が動作する。
- A3: 左サイドバーでチャンネルまたはグループを選択すると、下部のミキサーインスペクタにゲイン、ステレオ定位、ディレイ補正、位相反転、変換バイパス、および出力バスごとのセンド量と Pre/Post Fader 設定が表示され、各値を編集できる。
- A4: 中央の 2D 波形ビューに、選択した表示対象に応じたトラックが縦に並んで描画され、各トラックに dBFS グリッド、L と R に分離した Peak と RMS 波形、True Peak（dBTP）、LUFS、およびクリックでリセット可能な CLIP インジケータが表示される。
- A5: 2D 波形ビューの時間軸（500 ms、2 s、10 s）を切り替えられ、フリーズトグルで波形更新を一時停止および再開できる。
- A6: 3 ペイン骨格の右ペインは `v1.0.0-rc.1` において折りたたみ可能な拡張スロットとして振る舞い、左サイドバーと中央ペインの操作を妨げない。

## テスト設計

不変条件と受けいれ条件は、状態モデルの自動単体テストと GUI 実ウィンドウでの手動結合確認に分けて検証する。

自動単体テストとして次のケースを実装する。

- `adr0004_i1_mixer_parameter_clamping`: 範囲外の `gain_db`、`pan`、`delay_ms` 入力が許容範囲にクランプされることを確かめる。
- `adr0004_i2_sidebar_filter_search_and_enabled_only`: 12 チャンネルと 3 グループのデータに対し、大文字小文字を区別しない検索と `enabled_only` フィルタの組み合わせを確かめる。
- `adr0004_i3_solo_precedence_over_enabled`: 10 個以上のチャンネルにおいて単独ソロ、複数ソロ、および全ソロ解除時の実効モニター状態を確かめる。
- `adr0004_i4_freeze_preserves_displayed_waveform`: `frozen == true` の間に SPSC リングバッファから新バケットが届いても表示用履歴が更新されないことを確かめる。
- `adr0004_i5_clip_latch_and_manual_reset`: `clipped == true` の受信によるラッチ成立と、手動リセットによる解除を確かめる。
- `adr0004_i6_history_capacity_and_lockfree_feed`: 1001 個の `WaveformBucket` を SPSC リングバッファ経由で連続供給し、履歴上限 1000 件の維持とオーバーフロー時の破棄動作を確かめる。
- `adr0004_i7_waveform_scope_track_selection`: `EnabledOnly`、`All`、および `SelectedOnly`（単体チャンネル選択時とグループ選択時）で抽出されるトラック集合を確かめる。
- `adr0004_a1_snapshot_switch_and_master_bypass`: スナップショット切り替えによる状態遷移とマスターバイパストグルを確かめる。

実ウィンドウでの手動確認手順として、`ADR 0004 A2, A3, A4, A5, A6` を確認する。
10 入力および 10 出力以上を登録した状態で GUI を起動し、左サイドバーの検索と折りたたみ、ミキサーインスペクタの各種操作、中央ペインの dBFS グリッドと L/R 分離波形、時間軸切り替え（500 ms、2 s、10 s）、フリーズトグル、CLIP クリックリセット、および右ペイン折りたたみが表示崩れなく動作することを目視で確かめる。

## トレードオフ

2D 波形描画に `wgpu` テクスチャ合成ではなく `gpui::canvas` を直接使う設計は、3D シェーダ表現を即座に流用できない反面、GPUI の標準描画パイプラインだけで完結し移植性と保守性を高く保てる。
3D 波形用の `wgpu` 統合は `v1.0.0-rc.3` に分離することで、`v1.0.0-rc.1` の実装負荷を抑制する。

右ペインを `v1.0.0-rc.1` 時点で空の拡張スロットとして 3 ペイン骨格に含める設計は、初期画面に未使用領域の導線が残る代わりに、`v1.0.0-rc.2` で変換パイプライン編集を追加する際にウィンドウ全体のレイアウトを再構築せずに済む。

UI スレッド側の `TrackWaveformHistory` に時間軸設定にかかわらず常に 10 s 分（1000 バケット）を保持する設計は、チャンネルあたりのメモリ消費をわずかに増やす代わりに、時間軸を 500 ms から 10 s へ切り替えた瞬間に過去の波形を即座に表示できる。

## 参考文献

- [docs/roadmap.md](../roadmap.md)
- [docs/mockups/README.md](../mockups/README.md)
- [docs/research/2026-12-16-technical-research.md](../research/2026-12-16-technical-research.md)
- [docs/specifications.md](../specifications.md)
