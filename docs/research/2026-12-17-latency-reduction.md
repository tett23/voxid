# voxid のオーディオ遅延削減方法に関する調査

## 概要

本調査では、`voxid`（コミット `6525352`）における音声入出力パイプラインの遅延発生源を特定し、macOS（CoreAudio）および Linux（PipeWire）環境で往復遅延を削減するための具体的な手法を整理した。

調査の結果、現在の実装では入力デバイスと出力デバイスを別々の CoreAudio `AUHAL` ストリームとして開き、その間を `std::thread::sleep` ベースのタイマースレッドと二重の SPSC リングバッファで接続しているため、バッファ長以上の遅延と OS タイマージッタが発生する構造になっていることが分かった。最も効果的な削減策は、出力ハードウェアコールバックによる `AudioGraph` の直接駆動への移行、バッファサイズ（`64`〜`128` フレーム）の最適化、macOS `AudioWorkgroup` への参加、およびリング充填量の最小制御の 4 点である。

なお、実機（`Steinberg UR22mkII` と `FOSTEX USB AUDIO HP-A4`）を用いたハードウェア往復遅延（RTL）の実測値は本調査時点では未計測であり、今後の計測課題として残っている。

## 範囲と方法

- **対象**: コミット `6525352` 時点の `crates/voxid/src/io.rs`、`io_macos.rs`、`capture.rs`、`config.rs`、`engine/graph.rs`、`backend/memory.rs`、および macOS CoreAudio / Linux PipeWire の低遅延設計手法。
- **対象外**: WASM ブラウザデモの Web Audio Worklet 固定クオンタム（128 サンプル）制約の変更、および将来実装予定のニューラル声変換モデルの推論高速化。
- **調査方法**: ソースコードの行単位確認と、Apple Developer Documentation および PipeWire 公式ドキュメントの検索結果を照合した。

## 現在の信号経路と遅延構造

現在のネイティブ実行経路では、入力側の `AUHAL` コールバック、中間スレッドの `std::thread::sleep` 周期、および出力側の `AUHAL` コールバックが非同期に連なっている。

```mermaid
flowchart LR
  Mic["物理入力 (例: UR22mkII 44.1kHz)"] --> InAU["MacOsInputStream (AUHAL)"]
  InAU -->|"SPSC Ring (最大 n*16 フレーム)"| Driver["PlatformAudioIoDriver (std::thread::sleep 128f)"]
  Driver --> Graph["AudioGraph::process_block"]
  Graph -->|"SPSC Ring (最大 n*16 フレーム)"| OutAU["MacOsOutputStream (AUHAL)"]
  OutAU --> Spk["物理出力 (例: FOSTEX 44.1kHz)"]
```

各段階で生じる遅延要因と削減アプローチは次のとおりである。

| 遅延要因 | 現在の実装と数値 | 推定される遅延寄与（48 kHz 換算） | 削減手法 | 期待効果とトレードオフ |
| --- | --- | --- | --- | --- |
| 中間スリープスレッドと二重リング | `PlatformAudioIoDriver` が `std::thread::sleep`（`128` フレーム周期）で入力リングと出力リングを仲介 [P1] | 2.67 ms 以上 + OS スリープジッタ + 出力リング滞留分 | 出力 `AUHAL`（または同一デバイスの全二重 `AUHAL`）コールバックから直接 `AudioGraph` を駆動 | 出力リングとスリープジッタを丸ごと排除（最小遅延化）。異種クロック入力のみ非同期リングを残す |
| デバイスバッファ長 | `config.toml` 既定 `buffer_frames = 256`、`PlatformAudioIoDriver` 既定 `128` [P1] | 256f = 5.33 ms、128f = 2.67 ms（入出力各 1 段以上） | `kAudioDevicePropertyBufferFrameSize` / PipeWire `clock.quantum` を `64`〜`128` に設定 [P2][P3] | 64f で片道 1.33 ms。CPU 負荷と xrun リスクが上がるため設定で選択可能にする |
| スレッドスケジューリングジッタ | 通常スレッド（RT 優先度・Workgroup 未設定）でオーディオ処理を実行 [P1] | 数 ms〜十数 ms のスパイク（Apple Silicon E コア配置等） | macOS `kAudioDevicePropertyIOThreadOSWorkgroup` 参加や `THREAD_TIME_CONSTRAINT_POLICY` 適用 [P2] | 低バッファ時（64f）のドロップアウトを抑制し、安全マージンを削れる |
| 異種サンプルレート変換とリング滞留 | `CaptureProducer` で線形補間後、固定容量 `n * 16` の SPSC リングへ蓄積 [P1] | 補間自体は 1 サンプル未満だが、リング滞留が膨らむと遅延増大 | 開始時のプリロールを 1〜2 ブロックに制限し、クロックドリフト時は微小リサンプリング率調整 | 異種 USB 機器（44.1 kHz と 48 kHz 等）の長時間利用でも遅延が肥大化しない |
| DSP モジュール遅延（ディレイ・将来機能） | 入力 `delay_ms`（既定 `0.0`）はゼロ遅延だが、今後の EQ/リミッター/声変換で増加余地 [P1] | 現在は 0 ms（パススルー/簡易ゲイン） | リミッターはゼロルックアヘッドまたは最小先読み、声変換は短いフレーム長のオーバーラップを採用 | 音質・変換自然さとトレードオフになるため低遅延モードと高品質モードを分離 |

## 遅延削減の詳細手法

### 1. コールバック直接駆動への移行（最優先）

現在の `PlatformAudioIoDriver` は独立したスレッドで `std::thread::sleep` を回し、`CaptureBridgePool` から読み出した音声を `AudioGraph` で処理し、`monitor_ring` を介して `MacOsOutputStream` へ渡している [P1]。汎用 OS の `std::thread::sleep` は数ミリ秒単位の起床ジッタを伴うため、音切れを防ぐには出力リングに余裕を持たせる必要があり、これが遅延を増やす主因となる。

これを解消するには、出力側デバイス（モニター出力先または主たる仮想・物理出力デバイス）のハードウェアコールバック（CoreAudio の `AudioUnit` レンダーコールバックまたは `AudioDeviceCreateIOProcID`、Linux PipeWire の `pw_stream` `process` コールバック）をマスタークロックとし、コールバック内部から直接 `AudioGraph::process_block` を呼び出す方式へ移行する。さらに、マイク入力とヘッドホン出力が同一デバイス（例: `Steinberg UR22mkII` 単体で入出力）の場合は、1 つの全二重 `AUHAL` ユニットで入出力を同期処理することで、入力側の非同期 SPSC リングすら不要にできる。

### 2. ハードウェアバッファサイズとセーフティオフセットの制御

CoreAudio では `kAudioDevicePropertyBufferFrameSize` を通じて I/O バッファフレーム数を変更でき、PipeWire では `clock.quantum` またはクライアントごとの `PIPEWIRE_LATENCY`（例: `"64/48000"`）で処理単位を指定できる [P2][P3]。48 kHz 環境では `256` フレームが `5.33 ms`、`128` フレームが `2.67 ms`、`64` フレームが `1.33 ms` に相当する。

加えて、macOS の総デバイス遅延は `Device Latency + Safety Offset + Buffer Frame Size` で決まるため、`kAudioDevicePropertyLatency` および `kAudioDevicePropertySafetyOffset` を参照して GUI に実測推定遅延を表示すると、利用者が安定性と遅延のバランスを判断しやすくなる [P2]。

### 3. リアルタイムスレッドスケジューリングと Audio Workgroups

バッファサイズを `64`〜`128` フレームへ下げると、1.33〜2.67 ms 以内に 1 ブロックの処理を完了させなければ音切れ（xrun）が発生する。macOS では特に Apple Silicon の高効率コア（E コア）にスレッドが割り当てられると遅延スパイクが起きやすい。

CoreAudio の `kAudioDevicePropertyIOThreadOSWorkgroup` プロパティから取得した `os_workgroup_t` に補助オーディオスレッドを参加させる（Audio Workgroups）ことで、OS スケジューラがハードウェア I/O スレッドと同じ実行ドメインで優先スケジュールし、低バッファ時の安定性を大幅に高められる [P2]。また、プロファイラ（`ADR 0017`）の 32 バケットブロック時間ヒストグラムにより、`p99` 処理時間がバッファ周期を超えていないか常時監視できる [P1]。

### 4. 非同期入力リングの滞留抑制（クロックドリフト対策）

入力デバイスと出力デバイスのクロックが別々である場合（例: `Steinberg UR22mkII` で入力し、`FOSTEX USB AUDIO HP-A4` で出力する場合）、2 つの USB デバイスの水晶発振子にはわずかな周波数差（数十 ppm）が存在する。この状態では非同期 SPSC リングが必要になるが、リングの残量が時間とともに増え続けると、それがそのまま遅延として積み上がる。

これを防ぐため、SPSC リングの目標充填レベルを「2 ブロック分（`128` フレーム時 `5.33 ms`）」などに設定し、充填量が目標から逸脱した場合に `CaptureProducer` 側のリサンプリング比率を `±0.01%` 程度だけ動的に微調整（ASRC: Asynchronous Sample Rate Conversion）する設計が有効である。

## 再現と残る問い

現在の設定値とコード構造は以下で確認できる。

```sh
rg -n "buffer_frames|DEFAULT_RING_FRAMES" crates/
```

残る問い（未確認事項）は次のとおりである。

- 実機（macOS 27.0 / `Steinberg UR22mkII` + `FOSTEX USB AUDIO HP-A4`）における `kAudioDevicePropertyLatency` と `kAudioDevicePropertySafetyOffset` の実数値。
- 出力 `AUHAL` コールバック直接駆動へ切り替えた際の、`64` フレームおよび `128` フレーム設定での `xrun` 発生率と `voxid perf` での `p99` 処理時間。

## 参考文献

- [P1] tett23, `voxid` リポジトリ コミット `6525352`: `crates/voxid/src/io.rs`（`PlatformAudioIoDriver`）, `crates/voxid/src/io_macos.rs`（`MacOsInputStream`, `MacOsOutputStream`）, `crates/voxid/src/capture.rs`（`CaptureProducer`, `CaptureBridgePool`）, `crates/voxid/src/config.rs`（`AudioSettings::buffer_frames`）, `docs/adr/0017-embedded-profiler-and-telemetry.md`（参照日: 2026-12-17）。
- [P2] Apple Inc., Apple Developer Documentation, *Audio Workgroups* / *Core Audio Properties* (`kAudioDevicePropertyBufferFrameSize`, `kAudioDevicePropertySafetyOffset`, `kAudioDevicePropertyIOThreadOSWorkgroup`), https://developer.apple.com/documentation/audiotoolbox/audio-workgroups （参照日: 2026-12-17）。
- [P3] PipeWire Project, *PipeWire Documentation — Performance & Latency* (`clock.quantum`, `node.latency`, `PIPEWIRE_LATENCY`, `pw-metadata`), https://docs.pipewire.org/page_performance.html （参照日: 2026-12-17）。
