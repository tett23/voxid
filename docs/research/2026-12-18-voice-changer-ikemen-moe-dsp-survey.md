# イケボおよび萌え声向けボイスチェンジャーの DSP 構成と voxid 現行実装との比較調査

## 概要

本調査は、世の中のリアルタイムボイスチェンジャーおよび音声変換システムが採用している DSP 構成（特に「イケボ」および「萌え声」向けのパラメータとアルゴリズム）を一次資料と照合し、`voxid` の現行実装で足りる点と不足する点を整理して次の ADR への推奨事項をまとめることを目的とする。

調査の結果、商用製品（Roland VT-4、TC Helicon GoXLR、Voicemod、Soundtoys Little AlterBoy）と音声信号処理の標準理論（YIN、TD-PSOLA、位相ボコーダ＋True Envelope、WORLD、RVC）は、いずれもピッチ（F0）とフォルマント（声道共鳴）の独立操作を核としていることが分かった。
さらに自然な「イケボ」と「萌え声」の生成には、前段のゲートおよび EQ による原音整理、無声音と子音の保護（非周期性分離または有声確率連動）、スペクトル傾斜と倍音または気息成分（チェスト感やブレシネス）の制御、ならびに後段のダイナミクスおよびディエッシングの連携が重要である。

`voxid` の現行実装（コミット `9d3c6bc8ac9f54bbc57517d8499dfc80afa87c4c`）は、`VoiceConversionProcessor` による 15 ms 以下のゼロアロケーションな YIN + STFT 位相ボコーダ + 対数包絡シフトを備え、`BuiltInVoicePreset::MoeVoice` を 4 パラメータ（`pitch_semitones = 5.0`、`formant_shift_st = 3.5`、`stereo_width_pct = 100.0`、`mix_pct = 100.0`）で実現している `[P15]`。
しかし、現行実装には以下の不足が残る。

- 13 ビン固定移動平均（48 kHz 時に約 1,219 Hz 幅）によるスペクトル包絡平滑化の粗さ
- 位相ロックおよび過渡音保護の欠如
- `Manual` と `Sampled` モードにおける無声子音の無保護、および 48 kHz 時 YIN の実効低域限界（約 93.9 Hz）
- スペクトル傾斜、チェスト倍音、およびブレシネス（気息雑音）の制御欠如
- `VoiceProfileConfig::stages` とグラフ上の `NoiseGate`、`Equalizer`（現行 3 バンド固定周波数）、`Compressor` のプロファイル連携未実装

なお、外部文献のうち査読論文の有料本文および一部メーカーの PDF マニュアル本体は本環境から直接ダウンロードできておらず、`search_web` で取得した公式ページ要約、DOI メタデータ、および先行文献書誌情報に基づいて整理した（詳細は[参考文献](#参考文献)に未取得理由を明記する）。

## 範囲と方法

調査対象は、リアルタイム声変換ハードウェア（Roland VT-4、TC Helicon GoXLR）、商用リアルタイムソフトウェア（Voicemod VoiceLab、Soundtoys Little AlterBoy）、学術およびオープンソースの音声変換基盤（YIN、TD-PSOLA、Laroche & Dolson 位相ボコーダ、Röbel & Rodet True Envelope、Rubber Band、WORLD、RVC）、ならびに `voxid` リポジトリ内の実装である。
対象外は、GPU 推論を要し `voxid` の 15 ms 遅延予算（[ADR 0038](../adr/0038-voice-conversion-engine-and-profile-management.md)）を超える大規模ニューラルボコーダの実機実装評価である。

`voxid` 側の基準リビジョンは `9d3c6bc8ac9f54bbc57517d8499dfc80afa87c4c` とし、以下のローカル一次資料（ソースコードおよび採択済み ADR）を直接精読した `[P15]`。

- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs)
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs)
- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs)
- [ADR 0038: 声変換エンジンとプロファイル管理](../adr/0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0069: 声変換プリセット「萌え声（Moe Voice）」の追加と非破壊プロファイル導入](../adr/0069-voice-profile-moe-preset.md)

外部資料の検索には `search_web` を用い、`Roland VT-4 owner's manual`、`TC Helicon GoXLR user manual`、`Voicemod VoiceLab PowerPitch`、`Soundtoys Little AlterBoy`、`WORLD vocoder Morise CheapTrick D4C`、`Moulines Charpentier TD-PSOLA`、`Laroche Dolson phase vocoder`、`Roebel Rodet True Envelope`、`Klatt 1990 breathiness H1-H2 spectral tilt`、`RVC-Project`、`w-okada/voice-changer` などを照合した。

## 詳細

### 1. 代表的なボイスチェンジャーと音声変換技術の DSP 構成

市販のボイスチェンジャー製品および音声変換アルゴリズムは、いずれも「話者の声帯振動（F0）」と「声道共鳴（フォルマント）」の分離操作を中心に据えつつ、用途に応じて周辺 DSP を組み合わせている。

| 製品または方式 | コアアルゴリズム | 公開パラメータと範囲 | 周辺 DSP と特徴 | 根拠と限界 |
| --- | --- | --- | --- | --- |
| Roland VT-4 | ハードウェア専有 DSP（ボコーダ、ピッチ、フォルマントエンジン） | `PITCH`（±1 オクターブ）、`FORMANT`（`-` 男声側から `+` 女声側）、`BALANCE`（NORMAL と EFFECT の混合）、`REVERB`（4 種空間系） | 隠し設定で `Noise Gate`（4 段階）と `Low Cut`（4 段階）を前段に持ち、Ver.1.02 以降は微小音での地声漏れを防ぐ常時変換設定を備える | `[P1][S1]` 内部アルゴリズムの詳細は非公開 |
| TC Helicon GoXLR | ハードウェア DSP チャンネルストリップ + Voice FX | `Pitch`（±12 半音）、`Gender`（フォルマントと声道長）、`Style`（Megaphone、Robot、HardTune、Reverb、Echo） | 入力段（Mic タブ）に `Gate`、`Compressor`、`Equalizer`（マルチバンド）、`De-Esser` を直列配置し、歪みや歯擦音を抑えてから変換する | `[P2][S2]` `Gender` の内部周波数写像式は非公開 |
| Voicemod（VoiceLab） | リアルタイム CPU DSP（`PowerPitch` 等）とモジュラーエフェクト | `Pitch` または `PowerPitch`、`Mix`（Wet と Dry の比）、各種キャラクターエフェクト | モジュール単位で `Noise Gate`、`Equalizer`、`Compressor`、`Reverb` 等を直列または並列で組み合わせる（公称 10–30 ms 級低遅延） | `[P3][S3]` `PowerPitch` 内部はプロプライエタリで非公開 |
| Soundtoys Little AlterBoy | 単音向けリアルタイムピッチおよびフォルマント処理 | `Pitch`（±12 半音）、`Formant`（±12 半音相当の連続操作）、`Link`、`Drive`（真空管風サチュレーション）、`Mix` | `Transpose`、`Quantize`、`Robot` の各モードと `Drive` により倍音付加（太さや存在感）を行う | `[P4]` 内部ウィンドウ長や包絡推定法の詳細は非公開 |
| TD-PSOLA | 時間領域でのピッチ同期オーバーラップ加算 | ピッチ倍率、話速倍率（母音区間でのウィンドウ配置間隔制御） | ピッチマーク検出が正確なら音質が自然で演算が軽量。F0 誤検出や高倍率シフト時に金属音や周期歪みが出やすい | `[P5]` 論文 PDF 本文は購読制限により抄録のみ参照 |
| 位相ボコーダ + True Envelope | STFT + 位相伝播および垂直位相ロック + ケプストラム真包絡 | F0 比、フォルマント比、位相ロック有効化、過渡音リセット | Laroche & Dolson のピーク位相ロックで「位相ぼけ（phasiness）」を低減し、Röbel & Rodet の True Envelope で高 F0 でも倍音谷に落ちない包絡を抽出する | `[P6][P7][P11]` 論文全文は要約参照、Rubber Band R3 実装で採用例を確認 |
| WORLD ボコーダ | `DIO` または `Harvest`（F0）+ `CheapTrick`（包絡）+ `D4C`（帯域非周期性） | F0、スペクトル包絡、帯域別非周期性指標（aperiodicity） | F0 に適応したウィンドウで倍音リップルを除き（CheapTrick）、帯域ごとの雑音比（D4C）を分離するため、有声音と気息や子音を独立編集できる | `[P9][P10]` C++ 参照実装はフレーム分析型で超低遅延ブロック処理向けではない |
| RVC（および `w-okada/voice-changer`） | HuBERT や ContentVec 特徴抽出 + Faiss 検索 + RMVPE や Crepe F0 + ニューラルボコーダ | `f0_up_key`（半音）、`index_rate`（0.0–1.0）、`protect`（0.0–0.5、無声子音保護）、`formant_shift`（補助） | 話者性（声帯、声道、息遣いの統計）を丸ごと置換できるが、GPU 推論とチャンクバッファにより実時間遅延は 90–200 ms 超になりやすい | `[P12][P13]` 15 ms 以下の超低遅延かつ CPU のみの要件とは不適合 |

商用ハードウェアおよびソフトウェアの比較から、ボイスチェンジャーの品質差はピッチシフター単体ではなく、前処理（ゲート、ローカット、EQ）、包絡と無声音の分離精度、および後処理（コンプ、ディエッサー、リバーブやサチュレーション）の連携にあることが分かる。

```mermaid
flowchart LR
  Mic["マイク入力"] --> PreGate["前段処理 (Low Cut / Noise Gate / Noise Suppressor)"]
  PreGate --> PreEq["原音整理 (EQ / Compressor)"]
  PreEq --> Split{"ピッチと包絡の分離"}
  Split --> F0["F0 推定と補正 (YIN / Harvest)"]
  Split --> Env["スペクトル包絡抽出 (True Envelope / CheapTrick)"]
  Split --> Aper["非周期性と無声判定 (D4C / Protect)"]
  F0 --> Mod["声質加工 (Pitch / Formant / Tilt / Breathiness)"]
  Env --> Mod
  Aper --> Mod
  Mod --> Post["後段整形 (De-Esser / Makeup EQ / Comp / Limiter / Mix)"]
  Post --> Out["出力バス"]
```

### 2. 「イケボ」と「萌え声」の音響音声学的特徴と DSP パラメータ

「イケボ（魅力的な低音、男性的または落ち着いた声質）」と「萌え声（可愛らしく明るい高音、女性的またはアニメ調の声質）」では、求められる音響的変化が単なる F0 の上下にとどまらない。
Klatt & Klatt（1990）の分析合成研究 `[P14]` および国内のボイスチェンジャー運用知見 `[S1][S4]` を踏まえると、両声質には以下の音響軸が関与する。

| 音響軸 | イケボ（低音、艶、落ち着き）の目標特性 | 萌え声（高音、可愛さ、透明感）の目標特性 | 実現に必要な DSP 要素 |
| --- | --- | --- | --- |
| 基本周波数（F0） | 男声低域から中域（おおよそ 85–135 Hz）。地声から `-3`〜`0` 半音程度の抑制、または目標 F0 への安定化 | 女声およびキャラクター高域（おおよそ 220–320 Hz 以上）。男声地声から `+4`〜`+10` 半音（個人差あり） | 70 Hz 未満まで追える F0 推定、目標 F0 帯域への動的追従（`Sampled` や `LiveDynamic`）、過剰シフトによる破綻回避 |
| フォルマント（F1、F2、F3） | 声道長を長く見せる方向（`-1.0`〜`-3.5` 半音）。下げすぎると籠もるため F1 と F2 の帯域バランス維持が重要 | 声道長を短く見せる方向（`+3.0`〜`+6.0` 半音）。高い F0 でも母音明瞭度を損なわない包絡追従が必要 | 高精度スペクトル包絡（True Envelope やピッチ適応リフタリング）。母音ごとに極端なゲイン暴走を防ぐ平滑化と上限制御 |
| チェスト響きとスペクトル傾斜（Tilt） | 100–250 Hz の胸部共鳴（ボディ感）を厚くし、高域の刺さりを抑えたやや負の傾斜、あるいは適度な偶数次倍音（温かみ） | 200 Hz 以下の不要な低域（男性的な胸声の残滓）をカットし、2–5 kHz の明瞭度（プレゼンス）を上げる正寄りの傾斜 | 前後段パラメトリック EQ（HPF、ローシェルフ、プレゼンスピーク）と、スペクトル傾斜チルトまたはマイルドな倍音サチュレーション |
| ブレシネス（気息成分）と $H_1 - H_2$ | 囁きおよびウィスパー系イケボでは中低域の厚みと高域気息音の共存が必要 | 可愛らしさと透明感の演出に高域のアスピレーション雑音（息漏れ）と高い $H_1 - H_2$ 比が有効 `[P14]` | 有声高域への帯域制限雑音混合（D4C 型の混合励振）およびスペクトル傾斜の制御（$H_1$ 増加だけでは鼻声化する `[P14]`） |
| 無声子音と歯擦音の扱い | サ行やタ行がフォルマント低下で籠もり「シャ」「チャ」化しやすいため保護が必要 | ピッチとフォルマントの同時上昇でサ行（5–8 kHz）が耳障りな金属音や歯擦音になりやすい | 無声子音保護（`voiced_prob` に応じたピッチおよびフォルマントシフト減衰）と後段のディエッシング（6–8 kHz 帯域圧縮） |
| ダイナミクスとノイズ耐性 | 語尾や息継ぎが途切れず、近接効果の低音が均一に届く放送的安定感 | 高域持ち上げで環境ノイズやリップノイズが目立つため、ゲートとコンプが必須 | 前段の HPF、ノイズゲート、ノイズ抑制、後段のコンプレッサーおよびリミッター |

特に Klatt & Klatt（1990）は、息の多い女性的声質（breathiness）を知覚させる上で $H_1 - H_2$（第 1 倍音と第 2 倍音の振幅差）の増加だけでなく高周波の気息雑音（aspiration noise）の付加が不可欠であり、高 F0 音声で $H_1$ のみを上げると気息声ではなく鼻声に聞こえることを実験的に示している `[P14]`。
また、同じ「イケボ」でも「地声が低い話者の艶出し（微弱なフォルマント低下とチェスト強調とコンプ）」と「高めまたは中性の声からの男声化（ピッチ `-3`〜`-5` 半音とフォルマント `-2`〜`-4` 半音）」では必要なシフト量が異なるため、キャリブレーションの有無によって設定方針を分ける必要がある。

### 3. voxid 現行実装の能力とギャップ分析

`voxid` の現行コードベース（[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs)、[config.rs](../../crates/voxid/src/config.rs)、[compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)、[edit.rs](../../crates/voxid/src/edit.rs)、[graph.rs](../../crates/voxid/src/graph.rs)）を確認した結果、既存の仕組みで足りる点と不足している点が明確になった `[P15]`。

#### 3.1 現行の信号処理とプリセット構成

現在の `VoiceConversionProcessor` は 48 kHz 時に `fft_size = 512`（10.67 ms アルゴリズム遅延）、`hop_size = 128`（75% オーバーラップ）、`YIN_WINDOW_SIZE = 1024`（探索範囲定義 `75.0..=600.0` Hz、`[P8]` に基づく時間領域 YIN 推定）で動作し、オーディオスレッドでのヒープ割り当て 0 回とロックフリー実行を満たしている `[P15]`。
しかし、処理内部を精査すると次の構造上の制約がある。

1. **スペクトル包絡の平滑化幅が過大である**：[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L450-L460) は `smooth_radius = 6` の単純移動平均（計 13 ビン）を対数振幅スペクトルへ適用している。48 kHz かつ 512 点 FFT の周波数分解能は `93.75 Hz/bin` であるため、13 ビン平均は **約 1,219 Hz 幅（93.75 × 13 = 1,218.75 Hz）の矩形平滑化** に相当する。第 1 フォルマント（F1、300–800 Hz、帯域幅 50–100 Hz 程度）と第 2 フォルマント（F2、800–2,500 Hz）のピークが大幅に鈍り、さらに対数領域の単純平均は倍音間の谷に引っ張られやすいため、フォルマントシフト時の母音明瞭度と声質変化の輪郭がぼやける。
2. **位相ボコーダに位相ロックと過渡音処理がない**：[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L469-L485) は `src_bin = k_src_f.round()` のビン単位位相伝播のみを行い、Laroche & Dolson（1999）`[P6]` のピーク位相ロックや過渡音検出による位相リセットを行わない。そのため `MoeVoice`（`+5.0` 半音）のような大きいシフト時に特有の金属的な「位相ぼけ（phasiness）」やアタックのにじみが生じやすい。
3. **`Manual` と `Sampled` モードで無声子音が保護されない**：`LiveDynamic` モードのみ `live_voiced_prob < 0.60` 時にピッチシフト量を減衰させるが（[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L315-L324)）、`formant_shift_st` は有声無声に関係なく常に全量適用される。さらに `BuiltInVoicePreset::MoeVoice` が既定で用いる `Manual` モード（および `Sampled` モード）では、YIN を毎ホップ計算しているにもかかわらず `live_voiced_prob` を無声子音のバイパスやシフト抑制に一切使っていない。
4. **低域 F0 探索の実効下限が 48 kHz 時に約 93.9 Hz へ頭打ちになる**：[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L17) の定数 `MIN_F0_HZ` は `75.0` に設定されているが、`YIN_WINDOW_SIZE = 1024` かつ `yin_cmnd` 長が `YIN_WINDOW_SIZE / 2 = 512` であるため、[estimate_yin_f0](../../crates/voxid/src/engine/voice_conversion.rs#L634-L659) 内の `upper_lag` は `min(ceil(48000 / 75), 511) = 511` へ切り詰められる。その結果、48 kHz では `48000 / 511 = 約 93.9 Hz` より低い F0 を原理上検出できない。これはイケボ用途の `Sampled` や `LiveDynamic` で低音域話者をキャリブレーションする際に制約となる。
5. **ステレオの Side 成分が変換されない**：[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L354-L382) は Mid のみを STFT 変換し Side を遅延パススルーするため、ステレオ入力では原音成分が Side 側に残る（モノラルマイク入力では Side が 0 のため影響しない）。
6. **`VoiceProfileConfig::stages` が適用されない**：[config.rs](../../crates/voxid/src/config.rs#L1487) は `stages: Vec<PipelineStageConfig>` を持つが、[edit.rs](../../crates/voxid/src/edit.rs#L1123-L1169) の `apply_voice_profile_to_config` は `VoiceConversion` ノードのパラメータとモードと目標 F0 しか書き換えない。またグラフノード `GraphNodeKind::Equalizer`（[compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L702-L725)）は 100 Hz、1,000 Hz、および 8,000 Hz 固定 3 バンドであり、`InputDevice::eq` にある `ParametricEqProcessor`（最大 8 バンド、周波数、Q 値、スロープ可変）と同等の柔軟性を持たない。

```mermaid
flowchart TD
  In["ステレオ入力 L/R"] --> MS["Mid と Side の分離"]
  MS -->|Mid| Yin["YIN F0 推定 (ウィンドウ 1024, max_lag 512 で 48kHz 実効下限 約93.9Hz)"]
  MS -->|Mid| Stft["STFT 分析 (512点, hop 128, 93.75Hz/bin)"]
  Stft --> Env["対数包絡平滑 (半径6ビン = 約1219Hz幅で過度に平滑)"]
  Stft --> Pv["ビン単位位相伝播 (位相ロックなしと無声保護なし)"]
  Yin -->|LiveDynamicのみ| Ctrl["ピッチ EMA 抑制 (フォルマントは常時全量適用)"]
  Ctrl --> Pv
  Env --> OutSpec["env_gain (0.25..4.0) 乗算"]
  Pv --> OutSpec
  OutSpec --> Istft["逆FFT + OLA (Hann 75%)"]
  MS -->|Side| Delay["512サンプル遅延 (非変換)"]
  Istft --> Mix["Width + Dry/Wet Mix"]
  Delay --> Mix
  Mix --> Out["出力 (Tilt / Breathiness / De-Esser / チェスト倍音なし)"]
```

#### 3.2 パラメータおよび DSP 要素別の充足と不足マトリクス

現行の `VoiceConversionParams`（4 項目）および既存グラフノード群が、イケボおよび萌え声の要件に対してどこまで足りているかを以下に示す。

| 評価項目 | voxid 現行の実装 | 萌え声での過不足 | イケボでの過不足 | 不足の具体的内容と影響 |
| --- | --- | --- | --- | --- |
| `pitch_semitones` (`-12.0..=12.0`) | `VoiceConversionParams` と位相ボコーダで実装済み（`MoeVoice` は `5.0`） | **基本は足りる**（`+4`〜`+10` 半音を表現可） | **基本は足りる**（`-5`〜`0` 半音を表現可） | `Manual` 時のシフト量自体は十分だが、大きいシフトで位相ロック欠如による金属音が出る。また 48 kHz 時の YIN が約 93.9 Hz 未満の F0 を捕捉できず、`Sampled` や `LiveDynamic` で低音イケボ話者の基準 F0 計測が不安定になる恐れがある |
| `formant_shift_st` (`-12.0..=12.0`) | 対数包絡比で実装済み（`MoeVoice` は `3.5`） | **範囲は足りるが精度不足** | **範囲は足りるが精度不足** | 範囲 `[-12, 12]` は十分だが、約 1,219 Hz 幅の単純移動平均が F1 と F2 のピークを潰すため、イケボの「声の太さ」も萌え声の「明瞭な可愛さ」も輪郭がぼやけやすい |
| `stereo_width_pct` (`0.0..=200.0`) | Mid と Side の係数で実装済み（既定 `100.0`） | **足りる**（モノラル配信マイクでは `100.0` でセンター定位を維持） | **足りる**（ステレオ空間演出は後段の `BinauralPanner` 等でも補完可能） | ステレオ音声を入力したとき Side がピッチおよびフォルマント変換されない点は、モノラル音声前提なら影響小 |
| `mix_pct` (`0.0..=100.0`) | 遅延補償済み Dry と Wet の混合で実装済み（既定 `100.0`） | **足りる**（`100.0` で二重声防止、VT-4 の Balance に相当） | **足りる**（微弱シフトや低域補強と混ぜる用途にも使える） | プリセット時は `100.0` が基本。チェスト感補強目的で Dry を少し混ぜるとピッチずれ時にコーラス感が出るため、低域補強は別機構が望ましい |
| 無声子音と過渡音の保護 | `LiveDynamic` のみピッチを確率連動で減衰。`Manual` と `Sampled` は未保護 | **不足**（サ行が金属音化しやすい） | **不足**（サ行やタ行が籠もりやすい） | `voiced_prob` を全モードで活用し、無声フレームでのピッチおよびフォルマントシフトを抑える（RVC の `protect` や D4C 相当の非周期性配慮）仕組みがない |
| チェスト感と低域倍音付加 | 未実装（`Equalizer` の 100 Hz LowShelf のみ別ノードに存在） | 不要（低域はむしろ切る） | **不足**（イケボらしさの要） | 男声の厚みや艶を生む 100–250 Hz の胸部共鳴強調と、オクターブ下サブハーモニックまたはソフトサチュレーション（Little AlterBoy の `Drive` 相当）がない |
| ブレシネスおよびハスキー感（気息成分） | 未実装（[ADR 0069](../adr/0069-voice-profile-moe-preset.md) でも明示的に見送り） | **不足**（透明感とウィスパー表現に重要） | **不足**（色気のあるハスキー声に有効） | 有声音区間に対して高域帯域制限ノイズ（息漏れ）とスペクトル傾斜調整（$H_1 - H_2$ 制御）を合成する経路がない |
| スペクトル傾斜（Tilt）制御 | 未実装（`env_gain` が `[0.25, 4.0]` でクランプされるのみ） | **不足**（明るさと丸みの制御） | **不足**（高域ロールオフと温かみの制御） | フォルマントシフトとは独立に、高域をどれだけ落とすかまたは持ち上げるか（dB/oct）を制御する軸がない |
| Gate、Suppressor、EQ、Comp、De-Esser の連携 | グラフノードとしては個別実装済み（ただし `Equalizer` は 100 Hz、1 kHz、8 kHz 固定、ディエッサーなし） | **連携が不足**（プロファイル切替で連動しない） | **連携が不足**（プロファイル切替で連動しない） | `VoiceProfileConfig::stages` がプロファイル適用時に反映されない。またグラフ上 `Equalizer` の周波数と Q 値が固定のため、150–250 Hz の箱鳴りカットや 6–7 kHz の歯擦音抑制（De-Esser）をノード単体で狙い撃ちできない |

## 次の ADR への推奨事項

調査結果および `voxid` の現行制約（オーディオコールバックでのゼロアロケーション、遅延 `<= 15 ms`、既存 `VoiceProfileConfig` の後方互換性）を踏まえ、次の ADR に向けた段階的な推奨事項を提案する。

### 推奨 1：短期 ADR（DSP 変更なしから最小変更）として「イケボ」ビルトインプリセットを追加する

まず [ADR 0069](../adr/0069-voice-profile-moe-preset.md) と同じ非破壊プリセット基盤（`BuiltInVoicePreset`）を拡張し、`BuiltInVoicePreset::IkemenVoice`（例として `id = "ikemen-voice"`、表示名 `"イケボ"`、ボタン `prof-preset-ikemen-voice`）を追加することを推奨する。
DSP を変更しない段階でも、現行 `VoiceConversionParams` で破綻しにくい控えめな初期値（例として `mode = Manual`、`pitch_semitones = -2.0`、`formant_shift_st = -2.0`、`stereo_width_pct = 100.0`、`mix_pct = 100.0`）を与えれば、低音を誇張しすぎて籠もらない安全側のスタート地点を提供できる。
なお、元々声が低い話者向けにはピッチを下げすぎない微調整版（あるいは `Sampled` モードでの目標 F0 例：105–115 Hz 付近へのキャリブレーション導線）をドキュメントまたは将来のプリセットバリエーションで案内することが望ましい。

### 推奨 2：中期 ADR として `VoiceConversionProcessor` の DSP 品質を拡張する（15 ms 遅延予算内）

「萌え声」と「イケボ」双方の自然さと明瞭度を商用 DSP 水準に近づけるため、以下の DSP 拡張を独立した ADR として提案することを推奨する。

1. **スペクトル包絡推定の精密化（ケプストラム・リフタリングまたは True Envelope の軽量版）**：現行の 13 ビン固定移動平均を廃止し、事前割り当て済み FFT バッファ上のケプストラム平滑化（あるいは 2–3 回反復の軽量 True Envelope、さらに可能なら YIN の `live_f0_hz` に応じた適応リフタリング次数）へ置き換える。これにより F1 と F2 のピークの潰れを抑え、`formant_shift_st` による声質変化を明瞭にする。
2. **全モード共通の無声子音保護（`unvoiced_protect`）と垂直位相ロックの導入検討**：`Manual` および `Sampled` でも `live_voiced_prob` を参照し、無声子音区間（例：`voiced_prob < 0.45`）ではピッチとフォルマントの過剰な変換を滑らかに抑制する。加えてスペクトルピーク周辺の位相ロックを導入し、高倍率シフト（`+5.0` 半音以上）での金属音を軽減する。
3. **YIN ウィンドウ長の拡大または 2 倍ダウンサンプリングによる低 F0 追従改善**：48 kHz 時に `YIN_WINDOW_SIZE = 1024`（`max_lag = 512`）では約 93.9 Hz 未満の F0 を検出できない問題を解消するため、YIN 用バッファのみ 2 倍デシメーション（24 kHz 相当で `512` ラグ＝約 47 Hz まで追従）するか、`YIN_WINDOW_SIZE = 1536`〜`2048` へ拡大する（YIN は解析専用であり音声遅延 `latency_samples` を増やさない）。
4. **`VoiceConversionParams` への新表現パラメータ追加（後方互換 `#[serde(default)]` 付き）**：
   - `breathiness_pct`（`0.0..=100.0`、既定 `0.0`）：有声区間に対する高域帯域制限ノイズ（2–8 kHz 中心、エンベロープ追従）の混合。`MoeVoice` の透明感やウィスパー感とハスキー系イケボの表現を広げる。
   - `spectral_tilt_db` または `warmth_pct`（例：`[-6.0, 6.0]` dB/oct 相当の傾斜、または 100–250 Hz チェスト共鳴およびソフト倍音付加）：イケボの「太さと艶」および萌え声の「明るさ」をフォルマントシフトと独立に微調整できるようにする。

### 推奨 3：中期から長期の ADR としてプロファイル連携と周辺 DSP ノードの強化を行う

`VoiceConversion` ノード単体にすべてを詰め込むのではなく、GoXLR や Voicemod と同様に前後のチャンネルストリップと連携させる方がグラフ設計として健全である。

1. **`Equalizer` ノードの多バンドおよび可変周波数化（`ParametricEqProcessor` 流用）**：既存の `InputDevice::eq` 用 `ParametricEqProcessor`（最大 8 バンド、周波数、Q 値、スロープ可変）を `GraphNodeKind::Equalizer` でも利用可能にすれば、イケボ用の「80 Hz HPF + 160 Hz チェスト増強 + 300 Hz 箱鳴りカット」や、萌え声用の「150 Hz HPF + 3 kHz プレゼンス + 6.5 kHz 歯擦音ノッチ」をグラフ上で組める。
2. **プロファイルとチェインプリセットの連動（`VoiceProfileConfig::stages` 活用または推奨テンプレートグラフ）**：`apply_voice_profile_to_config` 時にプロファイル付随の EQ、コンプ、およびゲート設定を反映するか、`NoiseGate -> Equalizer (Pre) -> VoiceConversion -> Compressor / De-Esser -> Limiter` の推奨チェインテンプレートを 1 クリック生成できるようにする。

## 再現と残る問い

### 確認したローカル根拠

- リポジトリリビジョン：`git rev-parse HEAD` により `9d3c6bc8ac9f54bbc57517d8499dfc80afa87c4c` を確認した。
- コード検索と直接精読：`crates/voxid/src/engine/voice_conversion.rs`、`crates/voxid/src/config.rs`、`crates/voxid/src/engine/compiled_graph.rs`、`crates/voxid/src/edit.rs`、`crates/voxid/src/graph.rs` の該当実装を直接確認した。

### 残る問いと未確認事項

1. **各種ボイスチェンジャー固有の内部数値**：Roland VT-4 の `FORMANT` スライダーの正確な周波数倍率写像、TC Helicon GoXLR の `Gender` パラメータの内部アルゴリズム、および Voicemod `PowerPitch` のアルゴリズム詳細は非公開または PDF 本文未取得のため未確認である。
2. **実機音声での聴感と CPU 負荷計測**：本調査は文献およびソースコード調査であり、提案したケプストラムまたは True Envelope 化、ピーク位相ロック、ブレシネス混合、およびスペクトル傾斜の 48 kHz かつ 128 サンプルホップでの CPU 使用率増分と実発話サンプルでの聴感品質は未計測である。設計 ADR 作成前のプロトタイプまたは `voxid perf bench` で実測して確定する必要がある。

## 参考文献

### 一次資料（ローカルで直接精読済み）

- [P15] `voxid` リポジトリ（コミット `9d3c6bc8ac9f54bbc57517d8499dfc80afa87c4c`）: [voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs)、[config.rs](../../crates/voxid/src/config.rs)、[compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)、[edit.rs](../../crates/voxid/src/edit.rs)、[graph.rs](../../crates/voxid/src/graph.rs)、[ADR 0038](../adr/0038-voice-conversion-engine-and-profile-management.md)、[ADR 0069](../adr/0069-voice-profile-moe-preset.md)、参照日 2026-12-18。

### 一次資料（Web 検索で公式 URL と要旨を確認、本文 PDF や全ソースは未取得）

- [P1] Roland Corporation, "VT-4 Owner's Manuals / Support Page", https://www.roland.com/global/support/by_product/vt-4/owners_manuals/, 参照日 2026-12-18（未取得理由：本環境からマニュアル PDF 本文を直接ダウンロードせず、`search_web` 経由で公式サポート URL とスライダー仕様要約のみ照合）。
- [P2] TC Helicon, "GoXLR Product Page & Documentation", https://www.tc-helicon.com/product.html?modelCode=P0D3I, 参照日 2026-12-18（未取得理由：マニュアル PDF 本文を直接ダウンロードせず、`search_web` 経由で公式製品ページ URL および Mic タブと Voice FX 機能の要約のみ照合）。
- [P3] Voicemod, "Voicemod Support Center (VoiceLab / PowerPitch)", https://support.voicemod.net/, 参照日 2026-12-18（未取得理由：各ドキュメントページを直接取得せず、`search_web` の公式サポート要約のみ照合）。
- [P4] Soundtoys, "Little AlterBoy Product & User's Guide", https://www.soundtoys.com/product/little-alterboy および https://cdn.soundtoys.com/download/man/LittleAlterBoyUserGuide.pdf, 参照日 2026-12-18（未取得理由：PDF 本文を直接ダウンロードせず、`search_web` 経由の公式要約と URL のみ照合）。
- [P9] Masanori Morise, Fumiya Yokomori, Kenji Ozawa, "WORLD: A Vocoder-Based High-Quality Speech Synthesis System for Real-Time Applications", *IEICE Transactions on Information and Systems*, Vol. E99-D, No. 7, pp. 1877–1884, 2016, DOI: https://doi.org/10.1587/transinf.2015EDP7457, 参照日 2026-12-18（未取得理由：論文全文 PDF を直接ダウンロードせず、`search_web` で書誌情報、DOI、および F0、包絡、非周期性の 3 成分分離概要のみ照合）。
- [P10] Masanori Morise, "mmorise/World (Official C++ Implementation)", GitHub, https://github.com/mmorise/World, 参照日 2026-12-18（未取得理由：リポジトリをローカル clone せず、`search_web` で URL とパイプライン関数構成のみ照合）。
- [P11] Chris Cannam / Breakfast Quay, "Rubber Band Audio Time Stretcher Library (R2/R3 Engines & OptionFormantPreserved)", https://breakfastquay.com/rubberband/, 参照日 2026-12-18（未取得理由：ドキュメント全文を直接取得せず、`search_web` で公式 URL と R2/R3 エンジンおよび `OptionFormantPreserved` の要旨のみ照合）。
- [P12] RVC-Project, "Retrieval-based-Voice-Conversion-WebUI", GitHub, https://github.com/RVC-Project/Retrieval-based-Voice-Conversion-WebUI, 参照日 2026-12-18（未取得理由：リポジトリをローカル clone せず、`search_web` で URL と `f0_up_key`、`index_rate`、`protect` パラメータ仕様のみ照合）。
- [P13] w-okada, "voice-changer (Realtime Voice Changer)", GitHub, https://github.com/w-okada/voice-changer, 参照日 2026-12-18（未取得理由：リポジトリをローカル clone せず、`search_web` で URL と実時間チャンク処理および遅延傾向の要旨のみ照合）。

### 一次資料（有料論文や PDF 本文未取得、抄録と書誌のみ照合）

- [P5] Eric Moulines, Francis Charpentier, "Pitch-synchronous waveform processing techniques for text-to-speech synthesis using diphones", *Speech Communication*, Vol. 9, Issue 5–6, pp. 453–467, 1990, DOI: https://doi.org/10.1016/0167-6393(90)90021-Z, 参照日 2026-12-18（未取得理由：ScienceDirect 有料論文本文へ直接アクセスせず、`search_web` の抄録と書誌情報のみ照合）。
- [P6] Jean Laroche, Mark Dolson, "Improved phase vocoder time-scale modification of audio", *IEEE Transactions on Speech and Audio Processing*, Vol. 7, Issue 3, pp. 323–332, 1999, DOI: https://doi.org/10.1109/89.759041, 参照日 2026-12-18（未取得理由：IEEE Xplore 購読制限および直接取得未実施のため、`search_web` の要約と書誌情報のみ照合）。
- [P7] Axel Röbel, Xavier Rodet, "Efficient Spectral Envelope Estimation and its Application to Pitch Shifting and Envelope Preservation", *Proc. DAFx 2005*, HAL archive: https://hal.science/hal-01161334, 参照日 2026-12-18（未取得理由：PDF 本文を直接ダウンロードせず、`search_web` の要約と HAL ランディング URL のみ照合）。
- [P8] Alain de Cheveigné, Hideki Kawahara, "YIN, a fundamental frequency estimator for speech and music", *The Journal of the Acoustical Society of America*, Vol. 111, Issue 4, pp. 1917–1930, 2002, DOI: https://doi.org/10.1121/1.1458024, 参照日 2026-12-18（未取得理由：JASA 本文 PDF を直接取得せず、`search_web` の抄録と書誌情報のみ照合）。
- [P14] Dennis H. Klatt, Laura C. Klatt, "Analysis, synthesis, and perception of voice quality variations among female and male talkers", *The Journal of the Acoustical Society of America*, Vol. 87, Issue 2, pp. 820–857, 1990, DOI: https://doi.org/10.1121/1.398894, 参照日 2026-12-18（未取得理由：JASA 本文 PDF を直接取得せず、`search_web` 経由の抄録および PubMed/AIP 要約のみ照合。なお Masanori Morise による CheapTrick 論文 DOI: https://doi.org/10.1016/j.specom.2014.09.003 および D4C 論文 DOI: https://doi.org/10.1016/j.specom.2016.09.001 も同様に書誌と概要のみ確認）。

### 二次情報

- [S1] 二次情報：Roland VT-4 を使ったバ美肉、萌え声、およびイケボ設定値と Ver.1.02 常時変換設定に関する国内解説記事群（`search_web` 経由、moguravr.com、phileweb.com、kiretak.com、sinclair.jp 等の要約）、`[P1]` の実運用パラメータ補足として参照、参照日 2026-12-18。
- [S2] 二次情報：TC Helicon GoXLR 解説およびマニュアルミラー（`search_web` 経由、manuals.plus、go-xlr.com、bhphotovideo.com 等の要約）、`[P2]` の Mic タブ処理順と Gender シフト解説の補足として参照、参照日 2026-12-18。
- [S3] 二次情報：Voicemod および RVC のレイテンシと DSP 比較解説（`search_web` 経由、patchd.studio、kaino.dev、zenn.dev 等の要約）、`[P3][P12][P13]` の遅延目安（10–30 ms 対 90–200 ms 超）の補足として参照、参照日 2026-12-18。
- [S4] 二次情報：音響音声学およびボイスチェンジャー発声知見の解説記事（`search_web` 経由、voicemeasures.org、vtuberkaibougaku.site 等の要約）、$H_1 - H_2$、スペクトル傾斜、気息性、および発声の補助知見として参照、参照日 2026-12-18。
