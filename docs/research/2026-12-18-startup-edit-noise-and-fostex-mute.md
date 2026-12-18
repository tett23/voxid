# 起動時・Snapshot・ノード編集ノイズおよび FOSTEX OS Mute 非対応の原因調査

- 調査日: 2026-12-18
- 対象リビジョン: `c737ecd` (`main`)
- 関連 ADR: `ADR 0132`、`ADR 0133`、提案中 `ADR 0134`、提案中 `ADR 0135`

## 1. 概要

起動時、`Snapshot: default` 押下時、ノード編集（`VoiceConversion OFF` 等）時に発生するノイズ／CLIP スパイク、ならびに `OS Mute` 押下時に `FOSTEX USB AUDIO HP-A4` が `does not support mute control` となる原因を `tier1` で調査した。

## 2. 起動時・Snapshot・ノード編集・`VoiceConversion OFF` ノイズの原因

### 2.1 `CompiledStep::Group` による [ADR 0133](../adr/0133-click-free-dsp-node-enable-and-bypass-crossfade.md) スムージングの迂回

- `crates/voxid/src/engine/compiled_graph.rs:1743-1769`: `CompiledStep::Group(g_idx)` 内で `if !self.nodes[m_idx].enabled || self.nodes[m_idx].bypass`（`L1745`）に該当すると `process_compiled_node` を呼ばず、`self.scratch[i]` を 1 サンプルで即座にコピーする。
- `crates/voxid/src/engine/compiled_graph.rs:1729-1741`: `CompiledNodeGroup` 自体（`!group_enabled || group_bypass`）にも `SmoothedParam` が無い。
- 実機 `config.toml:331-415, 604-610` では `node-comp-1`、`node-eq-1`、`node-vc-1`、`node-vp-1` が `grp-1` のメンバーであり、512 サンプル遅延出力と 0 遅延入力が 1 サンプルで跳躍し、さらに `vc.process_block` が呼ばれないため `reset_dsp_state()` も実行されない。

### 2.2 `VoiceConversionProcessor` 立ち上がりプライミングとピーク保護

- `crates/voxid/src/engine/voice_conversion.rs:627-668`: `reset_dsp_state()`（`L547-564`）後、`bypass: true -> false` または `enabled: false -> true` 復帰時に `enable_gain` / `wet_mix`（480 サンプル / 10 ms）が、最初の `512` サンプル（10.67 ms）が部分ウィンドウである `dry_ring` / `ola_ring` と同時開始し過渡スパイクを生む。
- `voice_conversion.rs:928-931`: `env_gain`（上限 `4.0`）と `tilt_gain`（最大 `+6 dB`）にピーク保護がない。

### 2.3 無フェード停止・再構築（`apply_structural_config_impl` / 起動時）

- `crates/voxid-gui/src/bridge.rs:3881-3887`（`switch_snapshot`）: 同一スナップショット（`"default"` -> `"default"`）でも `apply_structural_config` を呼ぶ。
- `bridge.rs:3890-3910`（`set_graph`）、`L4283-4312`: デバイス不変のグラフ編集でも `apply_structural_config` が `AudioIoDriver::stop`（無フェード停止）→ `AudioGraph::rebuild_from_config`（全状態破棄・無フェード起動）を実行する。
- `EngineCommand::SwapCompiledGraph`（`crates/voxid/src/engine/graph.rs:1382-1388`）自体も 1 ブロック境界で無フェード即時差し替えを行う。

### 2.4 `CaptureBridgePool` の起動時ゼロ埋めと `buffer_frames = 64` 破棄往復

- `crates/voxid/src/capture.rs:487-490`: `consume_slots` が初回 `avail < n` で即 `slot.initialized = true` にし、`read_frames`（`crates/voxid/src/backend/ring.rs:231-234`）がブロック末尾を `0.0` でゼロ埋めする。
- `config.toml:10`（`buffer_frames = 64`）時、`capture.rs:68-72` の `high_watermark_frames = 256` に対し、実機デバイス（`Steinberg` `512`、`AirPods` `480`、`BuiltInSpeaker` `512`、`System Audio` tap）が 1 回で 480〜512 フレームを投入するため、`consume_slots`（`L482-486`）が最大 ~384 フレームを強制破棄し、直後にゼロ埋めアンダーランを起こす。

```mermaid
flowchart TD
    A[起動 / Snapshot / グラフ編集 / グループ内VC OFF] --> B{原因経路}
    B --> C[apply_structural_config: 無フェード停止・再構築]
    B --> D[CompiledStep::Group: SmoothedParam迂回・1サンプル跳躍]
    B --> E[CaptureBridgePool: 初回avail不足ゼロ埋め & 512burst破棄]
    C --> F[ステップ断絶・IIRリンギング・CLIP]
    D --> F
    E --> F
```

## 3. `FOSTEX USB AUDIO HP-A4` における `OS Mute` 非対応の実機検証

Swift により実機 `AudioObjectID=282`（`AppleUSBAudioEngine:FOSTEX:FOSTEX USB AUDIO HP-A4:00001:1`）の CoreAudio プロパティを直接照会した。

| プロパティ | scope (`outp` / `glob`) | element (`0` / `1` / `2`) | 結果 |
| --- | --- | --- | --- |
| `kAudioDevicePropertyMute` (`'mute'`) | すべて | すべて | `NOT PRESENT` |
| `kAudioDevicePropertyVolumeScalar` (`'volm'`) | すべて | すべて | `NOT PRESENT` |
| `kAudioHardwareServiceDeviceProperty_VirtualMainVolume` (`'vmvc'`) | すべて | すべて | `NOT PRESENT` |
| `kAudioObjectPropertyControlList` (`'ctrl'`) | `outp` | `0` | `ctrl=284 ('evis')` のみ 1 個 |

- 対照機 `AirPods Pro`（`id=285`）および `Mac Studio Speakers`（`id=264`）では `scope=outp, elem=0` に `'mute'` / `'volm'` / `'vmvc'` が存在し `settable=true` であることを確認した。
- `FOSTEX USB AUDIO HP-A4` にはハードウェア音量・ミュートコントロール自体が存在しないため、`OS Mute` 押下時は `SystemAudio` の `CATapMuted`（`Mute OS Direct`）へ自動フォールバックする必要がある（プロセス強制終了時も `coreaudiod` が Tap を自動破棄するため安全）。

## 4. 確認コマンドと結果

- `cargo test -p voxid --test adr0133_click_free_dsp -- --nocapture`: `5 passed; 0 failed; 0 ignored`
- `swift -` による CoreAudio `AudioObjectID=282` / `285` / `264` 実測照会: `FOSTEX` は全 18 組み合わせで `NOT PRESENT`、`ControlList` は `'evis'` のみ 1 個。
