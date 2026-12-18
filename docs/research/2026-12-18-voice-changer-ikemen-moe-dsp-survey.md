# イケボおよび萌え声向けボイスチェンジャーの DSP 構成と voxid 現行実装との比較調査

## 概要

本調査は、国内外のリアルタイムボイスチェンジャー、AI 声質変換システム、および日本の野良ボイチェン（有志開発のフリーソフトや DAW 上の音声加工構成）とバ美肉（男性話者が女性的な声やキャラクター音声を用いる運用）の定番 VST 構成が採用している DSP 構成を整理し、`voxid` の現行実装で足りる点と不足する点を比較して次の ADR への推奨事項をまとめることを目的とする。
本調査では、低音で艶のある男性的声質を「イケボ」、高く明るい女性的またはアニメ調の声質を「萌え声」として扱う。

調査の結果、商用ハードウェア（Roland VT-4、TC Helicon GoXLR）、汎用 PC ボイスチェンジャー（Voicemod、恋声、Clownfish、NCH Voxal、MorphVOX Pro）、および DAW 向け VST（Little AlterBoy、RoVee、KeroVee、Graillon、MAutoPitch）は、いずれもピッチ（F0）とフォルマント（声道共鳴）の独立操作を核としていることが分かった。
さらに、日本のバ美肉およびイケボ運用では、ピッチシフト単体ではなく前段のノイズ抑制とローカットによる F0 誤検出防止、二重がけや適切なシフト上限設定による「ケロケロ」回避、スペクトル傾斜と倍音および気息成分の制御、ならびに後段の EQ、ディエッサー、およびコンプレッサーの直列チェーンが品質を決める。
一方、AI 声質変換では非リアルタイムの分解再合成型（Seiren Voice）、低遅延統計的声質変換と非 AI 合成モード併用型（Voidol）、およびチャンク検索変換型（RVC）で遅延と品質のトレードオフが明確に分かれる。

`voxid` の現行実装（コミット `33193f4bbdc625d8139606fa1a6a8cee0c7145e3`）は、`VoiceConversionProcessor` による 15 ms 以下のゼロアロケーションな YIN + STFT 位相ボコーダ + 対数包絡シフトを備え、`BuiltInVoicePreset::MoeVoice` を 4 パラメータ（`pitch_semitones = 5.0`、`formant_shift_st = 3.5`、`stereo_width_pct = 100.0`、`mix_pct = 100.0`）で実現している `[P15]`。
しかし、現行実装には以下の不足が残る。

- 13 ビン固定移動平均（48 kHz 時に約 1,219 Hz 幅）によるスペクトル包絡平滑化の粗さ
- 位相ロックおよび過渡音保護の欠如
- `Manual` と `Sampled` モードにおける無声子音の無保護、および 48 kHz 時 YIN の実効低域限界（約 93.9 Hz）
- スペクトル傾斜、チェスト倍音、およびブレシネス（気息雑音）の制御欠如
- `VoiceProfileConfig::stages` とグラフ上の `NoiseGate`、`Equalizer`（現行 3 バンド固定周波数）、`Compressor`、およびディエッサー相当処理のプロファイル連携未実装

ただし、外部文献のうち査読論文の有料本文および製品マニュアルや配布ページ本体は本環境から直接ダウンロードできておらず、`search_web` で取得した公式ページ要約、DOI メタデータ、および非公開コードに対する解説や設定ガイドに基づいて整理した。
一次資料の未取得理由と二次情報の補完範囲は[参考文献](#参考文献)に区別して明記する。

## 範囲と方法

調査対象は、リアルタイム声変換ハードウェア（Roland VT-4、TC Helicon GoXLR）、汎用ソフトウェアと国内定番ツール（Voicemod VoiceLab、恋声、Voidol、Seiren Voice、Clownfish Voice Changer、NCH Voxal、MorphVOX Pro）、DAW 向け VST プラグイン（Soundtoys Little AlterBoy、g200kg RoVee と KeroVee、Auburn Sounds Graillon、MeldaProduction MAutoPitch）、音声変換アルゴリズム（YIN、TD-PSOLA、Laroche & Dolson 位相ボコーダ、Röbel & Rodet True Envelope、WORLD、RVC）、ならびに `voxid` リポジトリ内の実装である。
対象外は、GPU 推論を要し `voxid` の 15 ms 遅延予算（[ADR 0038](../adr/0038-voice-conversion-engine-and-profile-management.md)）を超える大規模ニューラルボコーダの実機実装評価である。

`voxid` 側の基準リビジョンは `33193f4bbdc625d8139606fa1a6a8cee0c7145e3` とし、以下のローカル一次資料（ソースコードおよび採択済み ADR）を直接精読した `[P15]`。

- [crates/voxid/src/engine/voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs)
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)
- [crates/voxid/src/edit.rs](../../crates/voxid/src/edit.rs)
- [crates/voxid/src/graph.rs](../../crates/voxid/src/graph.rs)
- [ADR 0038: 声変換エンジンとプロファイル管理](../adr/0038-voice-conversion-engine-and-profile-management.md)
- [ADR 0069: 声変換プリセット「萌え声（Moe Voice）」の追加と非破壊プロファイル導入](../adr/0069-voice-profile-moe-preset.md)

外部資料の検索には `search_web` を用い、公式ページや論文の一次資料（`Roland VT-4`、`TC Helicon GoXLR`、`Voicemod`、`Soundtoys Little AlterBoy`、`koigoemoe.g2.xrea.com`、`crimsontech.jp`、`seiren-voice.dmv.nico`、`clownfish-translator.com`、`nchsoftware.com`、`screamingbee.com`、`g200kg.com`、`auburnsounds.com`、`meldaproduction.com`、`WORLD`、`TD-PSOLA`、`True Envelope`、`RVC-Project`）と、非公開実装に対する実測および設定ガイドの二次情報を照合した。

## 詳細

### 1. 代表的なボイスチェンジャーと音声変換技術の DSP 構成

市販のボイスチェンジャー製品、国内定番ツール、および音声変換アルゴリズムは、いずれも「話者の声帯振動（F0）」と「声道共鳴（フォルマント）」の分離操作を中心に据えつつ、用途と遅延予算に応じて前後のチャンネルストリップや統計変換を組み合わせている。

#### 1.1 ハードウェア、標準アルゴリズム、およびリアルタイム AI 基盤

まず、基準となる専用ハードウェア、スタジオ向け VST、および公開音声処理理論の構成を整理する。

| 製品または方式 | コアアルゴリズム | 公開パラメータと範囲 | 周辺 DSP と特徴 | 根拠と限界 |
| --- | --- | --- | --- | --- |
| Roland VT-4 | ハードウェア専有 DSP（ボコーダ、ピッチ、フォルマントエンジン） | `PITCH`（±1 オクターブ）、`FORMANT`（`-` 男声側から `+` 女声側）、`BALANCE`（NORMAL と EFFECT の混合）、`REVERB`（4 種空間系） | 隠し設定で `Noise Gate`（4 段階）と `Low Cut`（4 段階）を前段に持ち、Ver.1.02 以降は微小音での地声漏れを防ぐ常時変換設定を備える | `[P1][S1]` 内部アルゴリズムの詳細は非公開 |
| TC Helicon GoXLR | ハードウェア DSP チャンネルストリップ + Voice FX | `Pitch`（±12 半音）、`Gender`（フォルマントと声道長）、`Style`（Megaphone、Robot、HardTune、Reverb、Echo） | 入力段（Mic タブ）に `Gate`、`Compressor`、`Equalizer`（マルチバンド）、`De-Esser` を直列配置し、歪みや歯擦音を抑えてから変換する | `[P2][S2]` `Gender` の内部周波数写像式は非公開 |
| Voicemod（VoiceLab） | リアルタイム CPU DSP（`PowerPitch` 等）とモジュラーエフェクト | `Pitch` または `PowerPitch`、`Mix`（Wet と Dry の比）、各種キャラクターエフェクト | モジュール単位で `Noise Gate`、`Equalizer`、`Compressor`、`Reverb` 等を直列または並列で組み合わせる（二次情報目安で 10–30 ms 級低遅延） | `[P3][S3]` `PowerPitch` 内部はプロプライエタリで非公開 |
| Soundtoys Little AlterBoy | 単音向けリアルタイムピッチおよびフォルマント処理 | `Pitch`（±12 半音）、`Formant`（±12 半音相当の連続操作）、`Link`、`Drive`（真空管風サチュレーション）、`Mix` | `Transpose`、`Quantize`、`Robot` の各モードと `Drive` により倍音付加（太さや存在感）を行う | `[P4]` 内部ウィンドウ長や包絡推定法の詳細は非公開 |
| TD-PSOLA | 時間領域でのピッチ同期オーバーラップ加算 | ピッチ倍率、話速倍率（母音区間でのウィンドウ配置間隔制御） | ピッチマーク検出が正確なら音質が自然で演算が軽量。F0 誤検出や高倍率シフト時に金属音や周期歪みが出やすい | `[P5]` 論文 PDF 本文は購読制限により抄録のみ参照 |
| 位相ボコーダ + True Envelope | STFT + 位相伝播および垂直位相ロック + ケプストラム真包絡 | F0 比、フォルマント比、位相ロック有効化、過渡音リセット | Laroche & Dolson のピーク位相ロックで「位相ぼけ（phasiness）」を低減し、Röbel & Rodet の True Envelope で高 F0 でも倍音谷に落ちない包絡を抽出する | `[P6][P7][P11]` 論文全文は要約参照、Rubber Band R3 実装で採用例を確認 |
| WORLD ボコーダ | `DIO` または `Harvest`（F0）+ `CheapTrick`（包絡）+ `D4C`（帯域非周期性） | F0、スペクトル包絡、帯域別非周期性指標（aperiodicity） | F0 に適応したウィンドウで倍音リップルを除き（CheapTrick）、帯域ごとの雑音比（D4C）を分離するため、有声音と気息や子音を独立編集できる | `[P9][P10]` C++ 参照実装はフレーム分析型で超低遅延ブロック処理向けではない |
| RVC（および `w-okada/voice-changer`） | HuBERT や ContentVec 特徴抽出 + Faiss 検索 + RMVPE や Crepe F0 + ニューラルボコーダ | `f0_up_key`（半音）、`index_rate`（0.0–1.0）、`protect`（0.0–0.5、無声子音保護）、`formant_shift`（補助） | 話者性（声帯、声道、息遣いの統計）を丸ごと置換できるが、GPU 推論とチャンクバッファにより実時間遅延は 90–200 ms 超になりやすい | `[P12][P13][S3]` 15 ms 以下の超低遅延かつ CPU のみの要件とは不適合 |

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

#### 1.2 日本の野良ボイチェン、AI 声質変換、および汎用 PC ボイスチェンジャー

日本の配信やバ美肉文化で定着している PC ソフトウェアと AI 声質変換ソフト、および定番フリーまたは市販の汎用ボイスチェンジャーの仕様を比較する。

| ソフトウェア | コア方式とモード | 主要パラメータと設定目安 | 周辺 DSP と遅延の特徴 | 根拠と限界 |
| --- | --- | --- | --- | --- |
| 恋声（Koigoe） | 2 エンジン選択式：単音向け `TD-PSOLA`（ピッチとフォルマント独立、話速不変）と複音向け `Phase Vocoder`（フォルマント連動） | `M→W` と `W→M` プリセット、`Pitch` と `Formant` の倍率（`%`）および半音指定。二次情報のバ美肉相場は `Pitch 150–200%`、`Formant 120–140%` | 11 バンド（`C0`–`C10`）のグラフィック EQ、リバーブ、ボーカルカット、`ProcTime` 監視、遅延サイズ設定、WAV 保存を備える | `[P16][S5]` ソースコード非公開のため、内部ウィンドウ長や F0 検出詳細は未確認 |
| Voidol（Crimson Technology） | 3 モード構成：`AI モード`（R.C.voice 統計的声質変換）、`SYNTH モード`（非 AI 音声合成処理）、`RVC モード`（Voidol3R 以降） | `SYNTH モード` は上下 3 オクターブ（±36 半音相当）のピッチとフォルマントを独立調整し、`AI` や `RVC` との連携変換にも対応 | 公式公称遅延は `R.C.voice`（AI モード、44.1 kHz/16 bit）が約 `100 ms`、`SYNTH モード` が約 `40 ms`。RVC モードは NVIDIA/AMD GPU を使用 | `[P17][S6]` GMM 系 R.C.voice 学習モデルや SYNTH 内部処理式は非公開 |
| Seiren Voice（ドワンゴ） | 発話全体を「音素」「音高」「発音タイミング」へ分解し、ディープラーニングで目標話者の声を再構築するオフライン音声合成型 | 歌モード（キー維持）、ピッチ調整、抑揚幅調整（v2 で GPU 不要の CPU 動作と v1 比 1/5 以下の処理時間短縮を実現） | リアルタイム処理は非対応（文章の頭から末尾までを読み取るファイル変換専用）。原音の環境ノイズや滑舌癖を引き継ぎにくい | `[P18][S6]` 変換エンジン内部ネットワーク構造は非公開 |
| Clownfish Voice Changer | OS ドライバフック型のシステムワイド処理と外部 VST2 ホスト機能 | 固定フィルタ群（`Male pitch`、`Female pitch`、`Helium`、`Baby` 等）と単一スライダーの `Custom pitch` | ネイティブの独立フォルマント制御やエフェクトチェーンを持たない。実運用では `.dll` 形式の外部 VST（EQ、フォルマントシフター等）を追加して補う | `[P19][S7]` 内部リサンプリングとピッチエンジン詳細は非公開 |
| NCH Voxal Voice Changer | 直列スタック可能なモジュラーエフェクトチェーン | `Pitch Shifter` に加えフォルマント保持型 `Voice Pitch Shifter`、各ノードの順番変更と保存 | `High-Pass` と `Low-Pass` フィルタ、固定 3 バンド EQ（`100 Hz`、`900 Hz`、`2,500 Hz`）、`Dynamic Range Compressor`、`Reverb`、`Echo`、`Background Noise` を内蔵 | `[P20][S7]` ピッチアルゴリズムのウィンドウ長や遅延仕様は非公開 |
| Screaming Bee MorphVOX Pro | 専用リアルタイム音声モーフィングと内蔵前後段チェーン | `Tweak Voice` パネルの `Pitch Shift`、`Timbre Shift`、`Timbre Strength`（声道共鳴相当） | `Pre-EQ` と `Post-EQ` の切替可能な 10 バンドグラフィック EQ、スマートおよびデジタルのノイズ抑制（Noise Cancellation）を内蔵 | `[P21][S7]` 内部モーフィングアルゴリズムは非公開 |

恋声（Koigoe）は、国内の無料リアルタイムボイスチェンジャーとして長く定番の位置にある `[P16][S5]`。
公式仕様として、単音発話向けに `TD-PSOLA`（ピッチとフォルマントの独立変換）と楽曲向けに `Phase Vocoder`（ピッチ変更にフォルマントが連動）の 2 エンジンを切り替えられる `[P16]`。
非公開コードに対する設定ガイドや検証知見 `[S5]` では、バ美肉用途で `Phase Vocoder` ではなく `TD-PSOLA` を選択し、`M→W` プリセットを基点に `Pitch` を `150%–200%`、`Formant` を `120%–140%` に調整する運用が広く定着している。
また、「ケロケロ」と呼ばれる機械的な周期変調や途切れ、およびこもりについては、時間領域で 1 周期単位を切り貼りする TD-PSOLA の性質と運用条件の相性から次の 4 要因で発生すると説明されている `[P16][S5]`。

1. **息と破裂音および環境ノイズによる F0 誤検出**：パ行やタ行の息や環境雑音が混入すると F0 推定が破綻し、周期切り貼りの間隔が乱れてケロケロ音になるため、ポップガード、マイク角度調整、および前段のノイズ除去で防ぐ `[S5]`。
2. **過大入力によるクリッピング**：入力レベルが赤領域まで割れると波形相関が崩れるため、緑から黄色の適正ゲインに抑える `[S5]`。
3. **3,000–3,500 Hz 帯域の暴れと過大な倍率設定**：シャリつく高域がピッチ検出の誤判定を招く場合があり、前段 EQ で 3,000–3,500 Hz 付近を軽く削り（削りすぎると鼻声化する）、ピッチやフォルマントを 200% 超へ過度に上げないことで回避する `[S5]`。
4. **内蔵 11 バンド EQ と骨伝導を避けたモニター**：`C0` と `C10` を `-24` に落とすような両端カットや中域整理でこもりを減らし、自身の声の骨伝導が混ざるリアルタイムモニターではなく WAV 録音（ファイル保存機能）で客観確認することが推奨されている `[P16][S5]`。

AI 声質変換の比較では、Voidol、Seiren Voice、および RVC の設計思想の違いが遅延と用途を分けている `[P17][P18][P12][S6]`。
Voidol は名古屋大学 戸田智基教授らの統計的声質変換（GMM 等）に基づく `R.C.voice`（AI モード、公称約 `100 ms`）と、非 AI で上下 3 オクターブのピッチとフォルマントを処理する `SYNTH モード`（公称約 `40 ms`）、さらに Voidol3R 以降の `RVC モード` を備え、リアルタイム性を保ちつつモード併用で声域と声質を補える `[P17][S6]`。
これに対して Seiren Voice は、発話全体から「音素」「音高」「発音タイミング」の 3 要素を抽出してターゲット声質を再合成する非リアルタイム型であるため、ライブ配信の音声会話には使えない反面、原音のノイズや滑舌癖を引き継がない動画制作向けの高品位変換を実現している `[P18][S6]`。
RVC はリアルタイム対応だがチャンクバッファとニューラル推論により 90–200 ms 超の遅延を伴いやすいため、いずれも `voxid` の `15 ms` 以下かつ CPU オーディオスレッド完結という制約とは別領域にある `[P12][P13][S3]`。

汎用ボイスチェンジャーの比較からは、エフェクトチェーン構造の重要性が裏付けられる `[P19][P20][P21][S7]`。
Clownfish はシステムドライバフックと無料の手軽さが強みであるものの、ネイティブ機能に独立フォルマントや多段 EQ がないため、自然な男声から女声への変換では外部 VST2 プラグインの導入が前提となる `[P19][S7]`。
一方、NCH Voxal は `Voice Pitch Shifter`（フォルマント保持）を核にハイパス、3 バンド EQ、およびコンプレッサーを並べられるモジュラー型チェーンを持ち、MorphVOX Pro は `Pitch Shift` と `Timbre Shift` の前後に 10 バンド `Pre-EQ` と `Post-EQ` およびノイズ抑制を統合しており、前処理と後処理の挟み込みが品質確保の標準構造になっている `[P20][P21]`。

#### 1.3 バ美肉およびイケボ勢の定番 VST チェーンと設定相場

DAW（REAPER や Cakewalk 等）上で構築される日本のバ美肉およびイケボ勢の定番 VST プラグイン群について、公式仕様と二次情報の運用相場を整理する。

| VST プラグイン | 提供元と区分 | 公開されている主なパラメータと範囲 | 遅延と実運用上の特徴 | 根拠と限界 |
| --- | --- | --- | --- | --- |
| g200kg RoVee | 無料 VST | `Formant`、`Pitch`、`Robotic`（音程固定）、`Mix` | `KeroVee` からボイスチェンジャー機能を抽出した軽量定番。単体では高倍率時に機械音が出やすいため `Graillon` や `MAutoPitch` と直列二重がけする運用が多い | `[P22][S8]` 公式文書に正確な最小と最大半音レンジ数値は非明記 |
| g200kg KeroVee | 無料 VST | 2 系統の `Transpose`（`±12` 半音）、`Fine`（`±100` cents）、`Shift`（フォルマント）、`Presv`（フォルマント保持） | 本格的なピッチコレクター。補正速度を上げると「ケロケロボイス」演出になり、緩めると自然な音程補正になる | `[P22][S8]` 内部ピッチ検出アルゴリズム詳細は非公開 |
| Auburn Sounds Graillon（2 / 3） | 無料版および有料 Full 版 VST | `Pitch Shift`（`±12` 半音）、`Formant Shift`（Graillon 3 で独立 `±12` 半音）、`Formant Amount`（`0–100%`）、1 ノブの `Compressor` / `Gate` / `Preamp` / `Chorus` | 44.1 kHz 時 `24.4 ms`（高サンプルレートでも約 `22.4–24.4 ms`）のアルゴリズム遅延があるが滑らかさに定評がある。ボイチェン時は Pitch Correction を無効化して使う | `[P23][S8]` 内部 DSP 実装詳細は非公開 |
| MeldaProduction MAutoPitch | 無料 VST（FreeFXBundle） | `Formant shift`（`-12.00`〜`+12.00` 半音）、`Keep formants`（`0.00%`〜`100.0%`）、`Detune`（`-100.0`〜`+100.0` cents）、スケール補正 | 独立した `Formant shift` と `Keep formants` の調整が明快であり、Graillon 等と組み合わせたフォルマント微調整や二重がけの相方として使われる | `[P24][S8]` 内部位相ボコーダと包絡抽出の詳細は非公開 |

これらのプラグインを用いた日本のバ美肉（萌え声）およびイケボの定番シグナルチェーンと設定相場は、二次情報 `[S8]` に基づき以下のように整理できる。

```mermaid
flowchart LR
  In["マイク入力"] --> S1["1. ノイズ抑制とゲート (ReaFir / RX / ReaGate)"]
  S1 --> S2["2. 前段 EQ とディエッサー (80-100 Hz HPF + 事前歯擦音抑制)"]
  S2 --> S3["3. 前段コンプレッサー (発声レベル安定化)"]
  S3 --> S4["4. ピッチとフォルマント変換 (RoVee / Graillon / MAutoPitch)"]
  S4 --> S5["5. 後段 EQ (金属音ノッチ / チェスト補強 / プレゼンス)"]
  S5 --> S6["6. 後段ディエッサーとコンプ (サ行抑制 + 音量均一化)"]
  S6 --> S7["7. 微量サチュレーションと薄いリバーブ (艶出しと馴染ませ)"]
```

- **萌え声およびバ美肉の設定相場 `[S8]`**：ピッチは `+4`〜`+7` 半音（落ち着いた女性声や破綻回避重視で `+4`〜`+5` st、アニメ声や萌え声寄りで `+6`〜`+7` st、場合により `+12` st）、フォルマントは `+2`〜`+5` 半音相当が基準である。高倍率による機械音や不自然な子供声化を避けるため、`Graillon`（例：`+4.0`〜`+5.0` st）と `RoVee` または `MAutoPitch` を直列にして変換負荷を分散したり、ピッチ上昇に伴う過剰なフォルマント変化を別プラグイン側で控えめに相殺したりする「二重がけ」が多用される。また、高域持ち上げでサ行やタ行が刺さるため、変換前後のディエッサー（5–8 kHz 以上）と 2–4 kHz の耳障りピークのノッチ処理が不可欠とされる。
- **イケボの設定相場 `[S8]`**：ピッチは `-1`〜`-3` 半音、フォルマントも `-1`〜`-3` 半音相当に留める（`-4`〜`-5` 半音以下に下げすぎるとダースベイダー風の破綻や過剰な籠もりが出る）。さらに、80–100 Hz 以下の HPF（ローカット）で近接効果の濁りとポップノイズを切りつつ、100–250 Hz 付近（例：150 Hz 付近）のローシェルフで `+1`〜`+3 dB` のチェスト共鳴を補い、2–4 kHz をわずかに整えて聞き取りやすさを確保し、薄いサチュレーションとコンプ、ごく少量の空間リバーブで芯と艶を与えるのが定石である。

### 2. 「イケボ」と「萌え声」の音響音声学的特徴と DSP パラメータ

「イケボ（魅力的な低音、男性的または落ち着いた声質）」と「萌え声（可愛らしく明るい高音、女性的またはアニメ調の声質）」では、求められる音響的変化が単なる F0 の上下にとどまらない。
Klatt & Klatt（1990）の分析合成研究 `[P14]` および国内のボイスチェンジャー運用知見 `[S1][S4][S5][S8]` を踏まえると、両声質には以下の音響軸が関与する。

| 音響軸 | イケボ（低音、艶、落ち着き）の目標特性 | 萌え声（高音、可愛さ、透明感）の目標特性 | 実現に必要な DSP 要素 |
| --- | --- | --- | --- |
| 基本周波数（F0） | 男声低域から中域（おおよそ 85–135 Hz）。地声から `-1`〜`-3` 半音（元が高い場合）または `0` 半音付近の抑制 | 女声およびキャラクター高域（おおよそ 220–320 Hz 以上）。男声地声から `+4`〜`+7` 半音（個人差により `+10`〜`+12` 半音） | 70 Hz 未満まで追える F0 推定、目標 F0 帯域への動的追従（`Sampled` や `LiveDynamic`）、過剰シフトによる破綻回避 |
| フォルマント（F1、F2、F3） | 声道長を長く見せる方向（`-1.0`〜`-3.0` 半音）。下げすぎると籠もるため F1 と F2 の帯域バランス維持が重要 | 声道長を短く見せる方向（`+2.0`〜`+5.0` 半音、1.2–1.4 倍相当）。高い F0 でも母音明瞭度を損なわない包絡追従が必要 | 高精度スペクトル包絡（True Envelope やピッチ適応リフタリング）。母音ごとに極端なゲイン暴走を防ぐ平滑化と上限制御 |
| チェスト響きとスペクトル傾斜（Tilt） | 80–100 Hz 以下を切りつつ 100–250 Hz（150 Hz ローシェルフ等）の胸部共鳴を厚くし、高域の刺さりを抑えた傾斜と偶数次倍音（温かみ） | 150–200 Hz 以下の不要な低域（男性的な胸声の残滓）をカットし、2–5 kHz の明瞭度を上げる正寄りの傾斜（ただし 2–4 kHz の金属ピークは削る） | 前後段パラメトリック EQ（HPF、ローシェルフ、ピーキングノッチ）と、スペクトル傾斜チルトまたはマイルドな倍音サチュレーション |
| ブレシネス（気息成分）と $H_1 - H_2$ | 囁きおよびウィスパー系イケボでは中低域の厚みと高域気息音の共存が必要 | 可愛らしさと透明感の演出に高域のアスピレーション雑音（息漏れ）と高い $H_1 - H_2$ 比が有効 `[P14]` | 有声高域への帯域制限雑音混合（D4C 型の混合励振）およびスペクトル傾斜の制御（$H_1$ 増加だけでは鼻声化する `[P14]`） |
| 無声子音と歯擦音の扱い | サ行やタ行がフォルマント低下で籠もり「シャ」「チャ」化しやすいため保護が必要 | ピッチとフォルマントの同時上昇でサ行（5–8 kHz）が耳障りな金属音や歯擦音になりやすい | 無声子音保護（`voiced_prob` に応じたピッチおよびフォルマントシフト減衰）と変換前後のディエッシング（5–8 kHz 帯域圧縮） |
| ダイナミクスとノイズ耐性 | 語尾や息継ぎが途切れず、近接効果の低音が均一に届く放送的安定感 | 高域持ち上げで環境ノイズやリップノイズ、破裂音による F0 誤検出が目立つため、ゲートとコンプが必須 | 前段の HPF、ノイズゲート、ノイズ抑制、F0 推定前のレベル安定化コンプ、後段のリミッター |

特に Klatt & Klatt（1990）は、息の多い女性的声質（breathiness）を知覚させる上で $H_1 - H_2$（第 1 倍音と第 2 倍音の振幅差）の増加だけでなく高周波の気息雑音（aspiration noise）の付加が不可欠であり、高 F0 音声で $H_1$ のみを上げると気息声ではなく鼻声に聞こえることを実験的に示している `[P14]`。
また、同じ「イケボ」でも「地声が低い話者の艶出し（微弱なフォルマント低下 `-1`〜`-2` st、チェスト EQ、サチュレーション、およびコンプ）」と「高めまたは中性の声からの男声化（ピッチ `-2`〜`-3` 半音とフォルマント `-2`〜`-3` 半音）」では必要なシフト量が異なるため、キャリブレーションの有無によって設定方針を分ける必要がある。

### 3. voxid 現行実装の能力とギャップ分析

`voxid` の現行コードベース（[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs)、[config.rs](../../crates/voxid/src/config.rs)、[compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)、[edit.rs](../../crates/voxid/src/edit.rs)、[graph.rs](../../crates/voxid/src/graph.rs)）を確認した結果、既存の仕組みで足りる点と不足している点が明確になった `[P15]`。

#### 3.1 現行の信号処理とプリセット構成

現在の `VoiceConversionProcessor` は 48 kHz 時に `fft_size = 512`（10.67 ms アルゴリズム遅延）、`hop_size = 128`（75% オーバーラップ）、`YIN_WINDOW_SIZE = 1024`（探索範囲定義 `75.0..=600.0` Hz、`[P8]` に基づく時間領域 YIN 推定）で動作し、オーディオスレッドでのヒープ割り当て 0 回とロックフリー実行を満たしている `[P15]`。
なお、10.67 ms の処理遅延は、Graillon（22.4–24.4 ms）`[P23]`、Voidol SYNTH（約 40 ms）`[P17]`、Voidol AI（約 100 ms）`[P17]`、および RVC（90–200 ms 超）`[S3]` より大幅に小さい。
しかし、処理内部を精査すると次の構造上の制約がある。

1. **スペクトル包絡の平滑化幅が過大である**：[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L450-L460) は `smooth_radius = 6` の単純移動平均（計 13 ビン）を対数振幅スペクトルへ適用している。48 kHz かつ 512 点 FFT の周波数分解能は `93.75 Hz/bin` であるため、13 ビン平均は **約 1,219 Hz 幅（93.75 × 13 = 1,218.75 Hz）の矩形平滑化** に相当する。第 1 フォルマント（F1、300–800 Hz、帯域幅 50–100 Hz 程度）と第 2 フォルマント（F2、800–2,500 Hz）のピークが大幅に鈍り、さらに対数領域の単純平均は倍音間の谷に引っ張られやすいため、フォルマントシフト時の母音明瞭度と声質変化の輪郭がぼやける。
2. **位相ボコーダに位相ロックと過渡音処理がない**：[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L469-L485) は `src_bin = k_src_f.round()` のビン単位位相伝播のみを行い、Laroche & Dolson（1999）`[P6]` のピーク位相ロックや過渡音検出による位相リセットを行わない。そのため `MoeVoice`（`+5.0` 半音）のような大きいシフト時に特有の金属的な「位相ぼけ（phasiness）」やアタックのにじみが生じやすい。
3. **`Manual` と `Sampled` モードで無声子音が保護されない**：`LiveDynamic` モードのみ `live_voiced_prob < 0.60` 時にピッチシフト量を減衰させるが（[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L315-L324)）、`formant_shift_st` は有声無声に関係なく常に全量適用される。さらに `BuiltInVoicePreset::MoeVoice` が既定で用いる `Manual` モード（および `Sampled` モード）では、YIN を毎ホップ計算しているにもかかわらず `live_voiced_prob` を無声子音のバイパスやシフト抑制に一切使っていない。
4. **低域 F0 探索の実効下限が 48 kHz 時に約 93.9 Hz へ頭打ちになる**：[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L17) の定数 `MIN_F0_HZ` は `75.0` に設定されているが、`YIN_WINDOW_SIZE = 1024` かつ `yin_cmnd` 長が `YIN_WINDOW_SIZE / 2 = 512` であるため、[estimate_yin_f0](../../crates/voxid/src/engine/voice_conversion.rs#L634-L659) 内の `upper_lag` は `min(ceil(48000 / 75), 511) = 511` へ切り詰められる。その結果、48 kHz では `48000 / 511 = 約 93.9 Hz` より低い F0 を原理上検出できない。これはイケボ用途の `Sampled` や `LiveDynamic` で低音域話者をキャリブレーションする際に制約となる。
5. **ステレオの Side 成分が変換されない**：[voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs#L354-L382) は Mid のみを STFT 変換し Side を遅延パススルーするため、ステレオ入力では原音成分が Side 側に残る（モノラルマイク入力では Side が 0 のため影響しない）。
6. **`VoiceProfileConfig::stages` が適用されない**：[config.rs](../../crates/voxid/src/config.rs#L1489) は `stages: Vec<PipelineStageConfig>` を持つが、[edit.rs](../../crates/voxid/src/edit.rs#L1268-L1314) の `apply_voice_profile_to_config` は `VoiceConversion` ノードのパラメータとモードと目標 F0 しか書き換えない。またグラフノード `GraphNodeKind::Equalizer`（[compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L702-L725)）は 100 Hz、1,000 Hz、および 8,000 Hz 固定 3 バンドであり、`InputDevice::eq` にある `ParametricEqProcessor`（最大 8 バンド、周波数、Q 値、スロープ可変）と同等の柔軟性を備えない。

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

#### 3.2 voxid と国内定番ツールおよび VST 構成との比較

国内定番ツール（恋声、Voidol、Clownfish、Voxal、MorphVOX Pro、定番 VST チェーン）と `voxid` 現行実装の機能対応を比較すると、`voxid` の強みである低遅延性と不足しているチャンネルストリップ連携が明確になる。

| 比較項目 | 恋声（TD-PSOLA） | Voidol（SYNTH / AI） | Voxal / MorphVOX Pro | 定番 VST チェーン（RoVee / Graillon / MAutoPitch 等） | voxid 現行実装 |
| --- | --- | --- | --- | --- | --- |
| コア方式と遅延規模 | TD-PSOLA または位相ボコーダ（CPU、低遅延） | SYNTH 約 40 ms（非 AI）または R.C.voice 約 100 ms / RVC | CPU 専有 DSP（低遅延） | 位相ボコーダ等（例：Graillon は 22.4–24.4 ms） | YIN + 512 点 STFT 位相ボコーダ（10.67 ms アルゴリズム遅延、<= 15 ms 予算） |
| ピッチとフォルマント独立制御 | 対応（倍率 `%` と半音） | SYNTH で独立（±3 オクターブ） | Voxal 保持型 / MorphVOX `Timbre Shift` | 対応（±12 半音、二重がけも可） | 対応（`pitch_semitones` と `formant_shift_st` 各 ±12.0 半音） |
| 包絡抽出と位相品質 | 周期切り貼りにより母音明瞭度は高いがノイズでケロりやすい | 非公開 | 非公開 | Graillon 等は滑らかだが遅延が 20 ms 超 | 13 ビン移動平均（約 1,219 Hz 幅）と位相ロックなしで輪郭が甘く金属音が出やすい |
| 無声子音保護とディエッサー | なし（前段 EQ での 3–3.5 kHz 抑制に依存） | 非公開 | なし（Post-EQ で代替） | 前後段への専用 De-Esser VST 挿入が定石 | `LiveDynamic` のみピッチ減衰、`Manual` と `Sampled` は無保護、De-Esser ノードなし |
| EQ と前後段チェーン統合 | 内蔵 11 バンド EQ + リバーブ | 外部ミキサーやプラグイン併用が基本 | Voxal 3 バンド固定 EQ + Comp / MorphVOX 10 バンド Pre/Post EQ + Noise Cancellation | ノイズ除去、Pre-EQ、Comp、変換、Post-EQ、De-Esser、Comp、薄めリバーブの直列 | `NoiseGate`、`Equalizer`（100/1k/8k Hz 固定 3 バンド）、`Compressor` はグラフに存在するがプロファイル未連動 |
| チェスト倍音とブレシネス | なし | AI モードや RVC は話者特性に内包 | なし（EQ 補正のみ） | サチュレーターや倍音 VST で補完 | 未実装 |

この比較に加え、現行の `VoiceConversionParams`（4 項目）と既存グラフノード群がイケボおよび萌え声の要件に対してどこまで足りているかを以下に示す。

| 評価項目 | voxid 現行の実装 | 萌え声での過不足 | イケボでの過不足 | 不足の具体的内容と影響 |
| --- | --- | --- | --- | --- |
| `pitch_semitones` (`-12.0..=12.0`) | `VoiceConversionParams` と位相ボコーダで実装済み（`MoeVoice` は `5.0`） | **基本は足りる**（`+4`〜`+7` 半音をカバー） | **基本は足りる**（`-1`〜`-3` 半音をカバー） | `Manual` 時のシフト量自体は十分だが、大きいシフトで位相ロック欠如による金属音が出る。また 48 kHz 時の YIN が約 93.9 Hz 未満の F0 を捕捉できず、`Sampled` や `LiveDynamic` で低音イケボ話者の基準 F0 計測が不安定になる恐れがある |
| `formant_shift_st` (`-12.0..=12.0`) | 対数包絡比で実装済み（`MoeVoice` は `3.5`） | **範囲は足りるが精度不足** | **範囲は足りるが精度不足** | 範囲 `[-12, 12]` は十分だが、約 1,219 Hz 幅の単純移動平均が F1 と F2 のピークを潰すため、イケボの「声の太さ」も萌え声の「明瞭な可愛さ」も輪郭がぼやけやすい |
| `stereo_width_pct` (`0.0..=200.0`) | Mid と Side の係数で実装済み（既定 `100.0`） | **足りる**（モノラル配信マイクでは `100.0` でセンター定位を維持） | **足りる**（ステレオ空間演出は後段の `BinauralPanner` 等でも補完可能） | ステレオ音声を入力したとき Side がピッチおよびフォルマント変換されない点は、モノラル音声前提なら影響小 |
| `mix_pct` (`0.0..=100.0`) | 遅延補償済み Dry と Wet の混合で実装済み（既定 `100.0`） | **足りる**（`100.0` で二重声防止、VT-4 の Balance に相当） | **足りる**（微弱シフト時の混合作業にも使える） | プリセット時は `100.0` が基本。チェスト感補強目的で Dry を少し混ぜるとピッチずれ時にコーラス感が出るため、低域補強は別機構が望ましい |
| 無声子音と過渡音の保護 | `LiveDynamic` のみピッチを確率連動で減衰。`Manual` と `Sampled` は未保護 | **不足**（サ行が金属音化しやすい） | **不足**（サ行やタ行が籠もりやすい） | `voiced_prob` を全モードで活用し、無声フレームでのピッチおよびフォルマントシフトを抑える（RVC の `protect` や D4C 相当の非周期性配慮）仕組みがない |
| チェスト感と低域倍音付加 | 未実装（`Equalizer` の 100 Hz LowShelf のみ別ノードに存在） | 不要（低域はむしろ切る） | **不足**（イケボらしさの要） | 男声の厚みや艶を生む 100–250 Hz の胸部共鳴強調と、ソフトサチュレーション（Little AlterBoy の `Drive` や VST チェーンの薄めサチュレーション相当）がない |
| ブレシネスおよびハスキー感（気息成分） | 未実装（[ADR 0069](../adr/0069-voice-profile-moe-preset.md) でも明示的に見送り） | **不足**（透明感とウィスパー表現に重要） | **不足**（色気のあるハスキー声に有効） | 有声音区間に対して高域帯域制限ノイズ（息漏れ）とスペクトル傾斜調整（$H_1 - H_2$ 制御）を合成する経路がない |
| スペクトル傾斜（Tilt）制御 | 未実装（`env_gain` が `[0.25, 4.0]` でクランプされるのみ） | **不足**（明るさと丸みの制御） | **不足**（高域ロールオフと温かみの制御） | フォルマントシフトとは独立に、高域をどれだけ落とすかまたは持ち上げるか（dB/oct）を制御する軸がない |
| Gate、Suppressor、EQ、Comp、De-Esser の連携 | グラフノードとしては個別実装済み（ただし `Equalizer` は 100 Hz、1 kHz、8 kHz 固定、ディエッサーなし） | **連携が不足**（プロファイル切替で連動しない） | **連携が不足**（プロファイル切替で連動しない） | `VoiceProfileConfig::stages` がプロファイル適用時に反映されない。またグラフ上 `Equalizer` の周波数と Q 値が固定のため、80–100 Hz HPF、150 Hz チェスト増強、2–4 kHz 金属音ノッチ、5–8 kHz 歯擦音抑制を狙い撃ちできない |

#### 3.3 voxid 向け推奨設定値（イケボおよび萌え声）

国内外の定番ツールと VST チェーンの相場（萌え声のピッチ `+4`〜`+7` st、フォルマント `+2`〜`+5` st、イケボのピッチ `-1`〜`-3` st、フォルマント `-1`〜`-3` st）を `voxid` の現行制約と将来のチャンネルストリップ連携へ落とし込んだ推奨設定値を示す。

| プロファイル種別 | 現行 `VoiceConversionParams` 推奨値 | 現行グラフノードでの補助設定目安（`Equalizer` 3 バンド固定枠内） | 将来の多バンド EQ と拡張パラメータ導入時の目標設定 |
| --- | --- | --- | --- |
| **萌え声（既存 `MoeVoice` 基準）** | `mode = Manual`、`pitch_semitones = 5.0`、`formant_shift_st = 3.5`、`stereo_width_pct = 100.0`、`mix_pct = 100.0`（高め狙いは `+6.0`〜`+7.0` st と `+4.0`〜`+5.0` st、低破綻重視は `+4.0`〜`+4.5` st） | `NoiseGate` 有効化、`Equalizer` は `low_gain_db = -3.0`〜`-6.0`（100 Hz 低域整理）、`mid_gain_db = +1.0`〜`+2.0`、`high_gain_db = -2.0`〜`0.0`（8 kHz 歯擦音緩和）、後段 `Compressor` で音量均等化 | 前段 `150 Hz` HPF + `InputDevice` 系ディエッシング、ケプストラム包絡 + 無声保護 + 位相ロック、後段 `2–4 kHz` 金属ピーク抑制 + `5–8 kHz` De-Esser + 軽微な `breathiness_pct` |
| **イケボ（男声の艶出しと微低下）** | `mode = Manual`、`pitch_semitones = -1.5`〜`-2.0`（既定推奨 `-2.0`）、`formant_shift_st = -1.5`〜`-2.0`（既定推奨 `-2.0`）、`stereo_width_pct = 100.0`、`mix_pct = 100.0` | `NoiseGate` 有効化、`Equalizer` は `low_gain_db = +1.5`〜`+3.0`（100 Hz チェスト補強、ただし近接効果時は `0.0` 前後）、`mid_gain_db = 0.0`〜`+1.0`、`high_gain_db = -1.5`〜`0.0`、後段 `Compressor` 軽め | 前段 `80–90 Hz` HPF + 前段コンプ、`150–180 Hz` ローシェルフ（`+1.5`〜`+3.0 dB`）+ `300 Hz` 箱鳴り微カット + `2.5–3.5 kHz` 軽度明瞭化 + 軽微な偶数次サチュレーションまたは `spectral_tilt_db` 負側 |
| **イケボ（高めまたは中性声からの男声化）** | `mode = Sampled`（`target_f0_hz = 105.0–115.0`、`pitch_semitones = 0.0`）または `Manual`（`pitch_semitones = -2.5`〜`-3.0`、`formant_shift_st = -2.0`〜`-3.0`） | `Equalizer` は `low_gain_db = +2.0`〜`+3.0`、`mid_gain_db = +1.0`（籠もり補正）、`high_gain_db = -1.0` | YIN 2 倍デシメーションで `47 Hz` 付近まで安定追従させつつ、無声子音保護（サ行籠もり防止）+ `160 Hz` チェスト補強 + `2–4 kHz` 輪郭補正 |

なお、`voxid` の現行 `VoiceConversionProcessor` は位相ロックを備えないため、萌え声でもピッチを `+7.0` st 超まで単独で引き上げると恋声の過大倍率時や RoVee 単体時と同様の金属音が出やすい。
現行 DSP の範囲では [ADR 0069](../adr/0069-voice-profile-moe-preset.md) の `+5.0` / `+3.5`（萌え声）および `-2.0` / `-2.0`（イケボ）を安全側の基点とし、話者の地声 F0 に応じて微調整する運用が妥当である。

## 次の ADR への推奨事項

調査結果および `voxid` の現行制約（オーディオコールバックでのゼロアロケーション、遅延 `<= 15 ms`、既存 `VoiceProfileConfig` の後方互換性）を踏まえ、次の ADR に向けた段階的な推奨事項を提案する。

### 推奨 1：短期 ADR（DSP 変更なしから最小変更）として「イケボ」ビルトインプリセットを追加する

まず [ADR 0069](../adr/0069-voice-profile-moe-preset.md) と同じ非破壊プリセット基盤（`BuiltInVoicePreset`）を拡張し、`BuiltInVoicePreset::IkemenVoice`（例として `id = "ikemen-voice"`、表示名 `"イケボ"`、ボタン `prof-preset-ikemen-voice`）を追加することを推奨する。
DSP を変更しない段階でも、国内 VST 相場（`-1`〜`-3` 半音）の内側で破綻しにくい初期値（`mode = Manual`、`pitch_semitones = -2.0`、`formant_shift_st = -2.0`、`stereo_width_pct = 100.0`、`mix_pct = 100.0`）を与えれば、過剰シフトによる籠もりやケロケロを避けた安全側のスタート地点を提供できる。
なお、元々声が低い話者向けにはピッチを下げすぎない調整案内、および高めや中性の声からの男声化向けには `Sampled` モードで `target_f0_hz` を `105–115 Hz` 付近へキャリブレーションする導線をドキュメントで補うことが望ましい。

### 推奨 2：中期 ADR として `VoiceConversionProcessor` の DSP 品質を拡張する（15 ms 遅延予算内）

「萌え声」と「イケボ」双方の自然さと明瞭度を定番 VST や商用 DSP 水準に近づけるため、以下の DSP 拡張を独立した ADR として提案することを推奨する。

1. **スペクトル包絡推定の精密化（ケプストラムリフタリングまたは True Envelope の軽量版）**：現行の 13 ビン固定移動平均を廃止し、事前割り当て済み FFT バッファ上のケプストラム平滑化（あるいは 2–3 回反復の軽量 True Envelope、さらに可能なら YIN の `live_f0_hz` に応じた適応リフタリング次数）へ置き換える。これにより F1 と F2 のピークの潰れを抑え、`formant_shift_st` による声質変化を明瞭にする。
2. **全モード共通の無声子音保護（`unvoiced_protect`）と垂直位相ロックの導入検討**：`Manual` および `Sampled` でも `live_voiced_prob` を参照し、無声子音区間（例：`voiced_prob < 0.45`）ではピッチとフォルマントの過剰な変換を滑らかに抑制する。加えてスペクトルピーク周辺の位相ロックを導入し、高倍率シフト（`+5.0`〜`+7.0` 半音）での金属音を軽減する。
3. **YIN ウィンドウ長の拡大または 2 倍ダウンサンプリングによる低 F0 追従改善**：48 kHz 時に `YIN_WINDOW_SIZE = 1024`（`max_lag = 512`）では約 93.9 Hz 未満の F0 を検出できない問題を解消するため、YIN 用バッファのみ 2 倍デシメーション（24 kHz 相当で `512` ラグ＝約 47 Hz まで追従）するか、`YIN_WINDOW_SIZE = 1536`〜`2048` へ拡大する（YIN は解析専用であり音声遅延 `latency_samples` を増やさない）。
4. **`VoiceConversionParams` への新表現パラメータ追加（後方互換 `#[serde(default)]` 付き）**：
   - `breathiness_pct`（`0.0..=100.0`、既定 `0.0`）：有声区間に対する高域帯域制限ノイズ（2–8 kHz 中心、エンベロープ追従）の混合。`MoeVoice` の透明感やウィスパー感とハスキー系イケボの表現を広げる。
   - `spectral_tilt_db` または `warmth_pct`（例：`[-6.0, 6.0]` dB/oct 相当の傾斜、または 100–250 Hz チェスト共鳴およびソフト倍音付加）：イケボの「太さと艶」および萌え声の「明るさ」をフォルマントシフトと独立に微調整できるようにする。

### 推奨 3：中期から長期の ADR としてプロファイル連携と周辺 DSP ノードの強化を行う

`VoiceConversion` ノード単体にすべてを詰め込むのではなく、GoXLR、MorphVOX Pro、および定番 VST チェーンと同様に前後のチャンネルストリップと連携させる方がグラフ設計として健全である。

1. **`Equalizer` ノードの多バンドおよび可変周波数化（`ParametricEqProcessor` 流用）とディエッサー導入**：既存の `InputDevice::eq` 用 `ParametricEqProcessor`（最大 8 バンド、周波数、Q 値、スロープ可変）を `GraphNodeKind::Equalizer` でも利用可能にすれば、イケボ用の「80 Hz HPF + 160 Hz チェスト増強 + 300 Hz 箱鳴りカット + 3 kHz 輪郭補正」や、萌え声用の「150 Hz HPF + 3 kHz 金属ピーク抑制 + 6.5 kHz 歯擦音ノッチ」をグラフ上で組める。あわせて 5–8 kHz を動的圧縮するディエッサーノードまたはコンプ側サイドチェインフィルタを追加することで、変換前後のサ行刺さりを抑えられる。
2. **プロファイルとチェインプリセットの連動（`VoiceProfileConfig::stages` 活用または推奨テンプレートグラフ）**：`apply_voice_profile_to_config` 時にプロファイル付随の EQ、コンプ、およびゲート設定を反映するか、`NoiseGate -> Equalizer (Pre: HPF/De-Esser) -> Compressor (Pre) -> VoiceConversion -> Equalizer (Post) -> Compressor / De-Esser -> Limiter` の推奨チェインテンプレートを 1 クリック生成できるようにする。

## 再現と残る問い

### 確認したローカル根拠

- リポジトリリビジョン：`git rev-parse HEAD` により `33193f4bbdc625d8139606fa1a6a8cee0c7145e3` を確認した。
- コード検索と直接精読：`crates/voxid/src/engine/voice_conversion.rs`、`crates/voxid/src/config.rs`、`crates/voxid/src/engine/compiled_graph.rs`、`crates/voxid/src/edit.rs`、`crates/voxid/src/graph.rs`、および `docs/adr/0069-voice-profile-moe-preset.md` の該当実装を直接確認した。

### 残る問いと未確認事項

1. **各種ボイスチェンジャー固有の内部数値**：Roland VT-4 の `FORMANT` スライダーの正確な周波数倍率写像、TC Helicon GoXLR の `Gender` パラメータの内部アルゴリズム、Voicemod `PowerPitch`、恋声（TD-PSOLA のウィンドウ長と F0 検出しきい値およびプリセット内部数値）、Voidol `SYNTH` と `R.C.voice` 内部式、MorphVOX Pro、および g200kg `RoVee` の正確なレンジ上限は非公開または本文未取得のため未確認である。
2. **実機音声での聴感と CPU 負荷計測**：本調査は文献およびソースコード調査であり、提案したケプストラムまたは True Envelope 化、ピーク位相ロック、ブレシネス混合、およびスペクトル傾斜の 48 kHz かつ 128 サンプルホップでの CPU 使用率増分と実発話サンプルでの聴感品質は未計測である。設計 ADR 作成前のプロトタイプまたは `voxid perf bench` で実測して確定する必要がある。

## 参考文献

### 一次資料（ローカルで直接精読済み）

- [P15] `voxid` リポジトリ（コミット `33193f4bbdc625d8139606fa1a6a8cee0c7145e3`）: [voice_conversion.rs](../../crates/voxid/src/engine/voice_conversion.rs)、[config.rs](../../crates/voxid/src/config.rs)、[compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)、[edit.rs](../../crates/voxid/src/edit.rs)、[graph.rs](../../crates/voxid/src/graph.rs)、[ADR 0038](../adr/0038-voice-conversion-engine-and-profile-management.md)、[ADR 0069](../adr/0069-voice-profile-moe-preset.md)、参照日 2026-12-18。

### 一次資料（Web 検索で公式 URL と要旨を確認、本文 PDF や全ソース、マニュアル全文は未取得）

- [P1] Roland Corporation, "VT-4 Owner's Manuals / Support Page", https://www.roland.com/global/support/by_product/vt-4/owners_manuals/, 参照日 2026-12-18（未取得理由：本環境からマニュアル PDF 本文を直接ダウンロードせず、`search_web` 経由で公式サポート URL とスライダー仕様要約のみ照合）。
- [P2] TC Helicon, "GoXLR Product Page & Documentation", https://www.tc-helicon.com/product.html?modelCode=P0D3I, 参照日 2026-12-18（未取得理由：マニュアル PDF 本文を直接ダウンロードせず、`search_web` 経由で公式製品ページ URL および Mic タブと Voice FX 機能の要約のみ照合）。
- [P3] Voicemod, "Voicemod Support Center (VoiceLab / PowerPitch)", https://support.voicemod.net/, 参照日 2026-12-18（未取得理由：各ドキュメントページを直接取得せず、`search_web` の公式サポート要約のみ照合）。
- [P4] Soundtoys, "Little AlterBoy Product & User's Guide", https://www.soundtoys.com/product/little-alterboy および https://cdn.soundtoys.com/download/man/LittleAlterBoyUserGuide.pdf, 参照日 2026-12-18（未取得理由：PDF 本文を直接ダウンロードせず、`search_web` 経由の公式要約と URL のみ照合）。
- [P9] Masanori Morise, Fumiya Yokomori, Kenji Ozawa, "WORLD: A Vocoder-Based High-Quality Speech Synthesis System for Real-Time Applications", *IEICE Transactions on Information and Systems*, Vol. E99-D, No. 7, pp. 1877–1884, 2016, DOI: https://doi.org/10.1587/transinf.2015EDP7457, 参照日 2026-12-18（未取得理由：論文全文 PDF を直接ダウンロードせず、`search_web` で書誌情報、DOI、および F0、包絡、非周期性の 3 成分分離概要のみ照合）。
- [P10] Masanori Morise, "mmorise/World (Official C++ Implementation)", GitHub, https://github.com/mmorise/World, 参照日 2026-12-18（未取得理由：リポジトリをローカル clone せず、`search_web` で URL とパイプライン関数構成のみ照合）。
- [P11] Chris Cannam / Breakfast Quay, "Rubber Band Audio Time Stretcher Library (R2/R3 Engines & OptionFormantPreserved)", https://breakfastquay.com/rubberband/, 参照日 2026-12-18（未取得理由：ドキュメント全文を直接取得せず、`search_web` で公式 URL と R2/R3 エンジンおよび `OptionFormantPreserved` の要旨のみ照合）。
- [P12] RVC-Project, "Retrieval-based-Voice-Conversion-WebUI", GitHub, https://github.com/RVC-Project/Retrieval-based-Voice-Conversion-WebUI, 参照日 2026-12-18（未取得理由：リポジトリをローカル clone せず、`search_web` で URL と `f0_up_key`、`index_rate`、`protect` パラメータ仕様のみ照合）。
- [P13] w-okada, "voice-changer (Realtime Voice Changer)", GitHub, https://github.com/w-okada/voice-changer, 参照日 2026-12-18（未取得理由：リポジトリをローカル clone せず、`search_web` で URL と実時間チャンク処理および遅延傾向の要旨のみ照合）。
- [P16] 恋声 萌, "恋声 (Koigoe) 公式ページ", http://koigoemoe.g2.xrea.com/koigoe/koigoe.html, 参照日 2026-12-18（未取得理由：HTML 本文および実行バイナリを直接取得せず、`search_web` 経由で TD-PSOLA と Phase Vocoder の仕様、独立変換、11 バンド EQ、および URL のみ照合）。
- [P17] クリムゾンテクノロジー株式会社, "Voidol / Voidol2 / Voidol3R / R.C.voice 製品および技術情報", https://crimsontech.jp/, 参照日 2026-12-18（未取得理由：各製品ページ全文を直接取得せず、`search_web` 経由で R.C.voice 約 100 ms、SYNTH モード約 40 ms と ±3 オクターブ、および RVC モード搭載の公式要約のみ照合）。
- [P18] 株式会社ドワンゴ / Dwango Media Village, "Seiren Voice 公式および v2 技術情報", https://dmv.nico/ および関連プレスリリース, 参照日 2026-12-18（未取得理由：ページ全文を直接取得せず、`search_web` 経由で音素、音高、発音タイミングの 3 要素分解再構築、ファイル変換型仕様、および v2 の CPU 対応と速度改善要約のみ照合）。
- [P19] Sharky, "Clownfish Voice Changer Official Page", https://clownfish-translator.com/voicechanger/, 参照日 2026-12-18（未取得理由：ページ全文を直接取得せず、`search_web` 経由で内蔵フィルタ一覧、`Custom pitch`、および VST2 プラグイン対応の要約のみ照合）。
- [P20] NCH Software, "Voxal Voice Changer Official Page & Effects", https://www.nchsoftware.com/voicechanger/, 参照日 2026-12-18（未取得理由：ページ全文を直接取得せず、`search_web` 経由でエフェクトチェーン構造、Voice Pitch Shifter、3 バンド EQ 周波数 100 Hz / 900 Hz / 2,500 Hz 等の要約のみ照合）。
- [P21] Screaming Bee, "MorphVOX Pro Official Page & Documentation", https://screamingbee.com/, 参照日 2026-12-18（未取得理由：ページ全文を直接取得せず、`search_web` 経由で `Pitch Shift`、`Timbre Shift`、10 バンド `Pre-EQ` / `Post-EQ`、およびノイズ抑制の要約のみ照合）。
- [P22] g200kg, "RoVee & KeroVee Official Pages", https://www.g200kg.com/jp/software/rovee.html および https://www.g200kg.com/jp/software/kerovee.html, 参照日 2026-12-18（未取得理由：ページ全文を直接取得せず、`search_web` 経由で `RoVee` のパラメータ構成と `KeroVee` の ±12 半音およびフォルマント補正機能の要約のみ照合）。
- [P23] Auburn Sounds, "Graillon (Graillon 2 / 3) Official Product Page", https://www.auburnsounds.com/products/Graillon.html, 参照日 2026-12-18（未取得理由：ページ全文および PDF マニュアルを直接取得せず、`search_web` 経由で ±12 半音範囲、Graillon 3 独立 `Formant Shift`、22.4–24.4 ms 遅延、内蔵 1 ノブエフェクトの要約のみ照合）。
- [P24] MeldaProduction, "MAutoPitch Official Product Page", https://www.meldaproduction.com/MAutoPitch, 参照日 2026-12-18（未取得理由：ページ全文を直接取得せず、`search_web` 経由で `Formant shift`（`-12.00`〜`+12.00` 半音）、`Keep formants`（`0.00%`〜`100.0%`）、`Detune`（`±100.0` cents）の仕様要約のみ照合）。

### 一次資料（有料論文や PDF 本文未取得、抄録と書誌のみ照合）

- [P5] Eric Moulines, Francis Charpentier, "Pitch-synchronous waveform processing techniques for text-to-speech synthesis using diphones", *Speech Communication*, Vol. 9, Issue 5–6, pp. 453–467, 1990, DOI: https://doi.org/10.1016/0167-6393(90)90021-Z, 参照日 2026-12-18（未取得理由：ScienceDirect 有料論文本文へ直接アクセスせず、`search_web` の抄録と書誌情報のみ照合）。
- [P6] Jean Laroche, Mark Dolson, "Improved phase vocoder time-scale modification of audio", *IEEE Transactions on Speech and Audio Processing*, Vol. 7, Issue 3, pp. 323–332, 1999, DOI: https://doi.org/10.1109/89.759041, 参照日 2026-12-18（未取得理由：IEEE Xplore 購読制限および直接取得未実施のため、`search_web` の要約と書誌情報のみ照合）。
- [P7] Axel Röbel, Xavier Rodet, "Efficient Spectral Envelope Estimation and its Application to Pitch Shifting and Envelope Preservation", *Proc. DAFx 2005*, HAL archive: https://hal.science/hal-01161334, 参照日 2026-12-18（未取得理由：PDF 本文を直接ダウンロードせず、`search_web` の要約と HAL ランディング URL のみ照合）。
- [P8] Alain de Cheveigné, Hideki Kawahara, "YIN, a fundamental frequency estimator for speech and music", *The Journal of the Acoustical Society of America*, Vol. 111, Issue 4, pp. 1917–1930, 2002, DOI: https://doi.org/10.1121/1.1458024, 参照日 2026-12-18（未取得理由：JASA 本文 PDF を直接取得せず、`search_web` の抄録と書誌情報のみ照合）。
- [P14] Dennis H. Klatt, Laura C. Klatt, "Analysis, synthesis, and perception of voice quality variations among female and male talkers", *The Journal of the Acoustical Society of America*, Vol. 87, Issue 2, pp. 820–857, 1990, DOI: https://doi.org/10.1121/1.398894, 参照日 2026-12-18（未取得理由：JASA 本文 PDF を直接取得せず、`search_web` 経由の抄録および PubMed/AIP 要約のみ照合。なお Masanori Morise による CheapTrick 論文 DOI: https://doi.org/10.1016/j.specom.2014.09.003 および D4C 論文 DOI: https://doi.org/10.1016/j.specom.2016.09.001 も同様に書誌と概要のみ確認）。

### 二次情報（非公開コードに対する解説、実測、および設定ガイド）

- [S1] 二次情報：Roland VT-4 を使ったバ美肉、萌え声、およびイケボ設定値と Ver.1.02 常時変換設定に関する国内解説記事群（`search_web` 経由、moguravr.com、phileweb.com、kiretak.com、sinclair.jp 等の要約）、`[P1]` の実運用パラメータ補足として参照、参照日 2026-12-18。
- [S2] 二次情報：TC Helicon GoXLR 解説およびマニュアルミラー（`search_web` 経由、manuals.plus、go-xlr.com、bhphotovideo.com 等の要約）、`[P2]` の Mic タブ処理順と Gender シフト解説の補足として参照、参照日 2026-12-18。
- [S3] 二次情報：Voicemod および RVC のレイテンシと DSP 比較解説（`search_web` 経由、patchd.studio、kaino.dev、zenn.dev 等の要約）、`[P3][P12][P13]` の遅延目安（10–30 ms 対 90–200 ms 超）の補足として参照、参照日 2026-12-18。
- [S4] 二次情報：音響音声学およびボイスチェンジャー発声知見の解説記事（`search_web` 経由、voicemeasures.org、vtuberkaibougaku.site 等の要約）、$H_1 - H_2$、スペクトル傾斜、気息性、および発声の補助知見として参照、参照日 2026-12-18。
- [S5] 二次情報：恋声（Koigoe）のバ美肉設定ガイドおよび「ケロケロ」とこもりの原因および回避策に関する国内解説記事群（`search_web` 経由、cg-method.com、shifa-channel.com、purureko.com、fukappa.work、qiita.com 等の要約）、`[P16]` の非公開実装における M→W 倍率相場（Pitch 150–200%、Formant 120–140%）、11 バンド EQ 設定例、および F0 誤検出や過大入力への対策補足として参照、参照日 2026-12-18。
- [S6] 二次情報：Voidol（名古屋大学 戸田智基教授らの統計的声質変換と GMM に基づく R.C.voice 背景含む）および Seiren Voice 対 RVC 比較解説記事群（`search_web` 経由、nagoya-u.ac.jp 広報、dtmstation.com、gigazine.net、note.com 等の要約）、`[P17][P18]` の技術背景と非リアルタイム対リアルタイム遅延比較の補足として参照、参照日 2026-12-18。
- [S7] 二次情報：Clownfish Voice Changer、NCH Voxal、および MorphVOX Pro の運用ガイドとレビュー（`search_web` 経由、vr-sampo.com、realtimevoicechanger.com、imyfone.com 等の要約）、`[P19][P20][P21]` のプリセット実運用および外部 VST 連携の補足として参照、参照日 2026-12-18。
- [S8] 二次情報：バ美肉およびイケボ向け VST チェーン解説記事群（`search_web` 経由、note.com、hatenablog.com、fanbox.cc、blogspot.com、vst-joho.com 等の要約）、`[P22][P23][P24]` を使った萌え声相場（ピッチ `+4`〜`+7` 半音、フォルマント `+2`〜`+5` 半音相当、二重がけ、前後段ディエッサー）およびイケボ相場（ピッチ `-1`〜`-3` 半音、フォルマント `-1`〜`-3` 半音、80–100 Hz HPF、100–250 Hz ローシェルフ、2–4 kHz 調整、薄めサチュレーション）の補足として参照、参照日 2026-12-18。
