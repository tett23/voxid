# ADR 0160: マスター出力と同一デバイスへの重複出力ストリーム生成の防止

Status: proposed

## 文脈

[ADR 0022](0022-callback-driven-low-latency-audio-io.md) で導入されたコールバック駆動 I/O では、`VoxidConfig::monitor_device` が設定されている場合、マスター出力コールバックストリームが `monitor_buf` を再生する。
一方で、`config.outputs` に含まれる追加の `OutputTargetKind::PhysicalDevice` バスに対しては、別スレッドの SPSC リングバッファ経由で `MacOsOutputStream` を開き、`out_bufs[idx]` を再生する仕組みになっている。

しかし、現行の `select_clock_plan_with_resolver` は `config.monitor_device` が `"System Default"` または特定のデバイス UID である場合に `master_output_bus` を常に `None` に設定する。
さらに、`DirectCallbackProcessor::from_plan_with_fade` は `plan.master_output_bus != Some(idx)` であるすべての `PhysicalDevice` 出力バスに対して `extra_output_rings[idx]` を生成する。

そのため、`monitor_device`（例えば `"System Default"`）の解決先 UID が `config.outputs` 内の物理出力バス（例えば `FOSTEX USB AUDIO HP-A4`）と同一のハードウェアデバイスを指す場合、`PlatformAudioIoDriver` は同一デバイスに対してマスター出力コールバックストリームと追加の `MacOsOutputStream` の両方を同時に開いてしまう。
追加ストリーム側はリングバッファを介するため 1 から 2 ブロック分の遅延を持ち、64 フレーム設定ではコムフィルタリングによる音質のこもりや変質を、128 フレーム以上では明確な二重エコーを引き起こす。

本 ADR では、`IoClockPlan` にマスター出力と重複する出力バスを判定するフラグ配列 `duplicate_master_outputs` を追加し、`select_clock_plan_with_resolver` で出力バスの UID を解決して重複を検出したうえで、`DirectCallbackProcessor` が重複バスに対する `extra_output_rings` の生成を抑止する設計を定める。

## 調査した事項

`.worktrees/adr-proposals`（`9204998`）のコードを調査し、以下の事実を確認した。

- **クロック計画における `master_output_bus` と入力側の解決**:
  [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L182-L209) の `select_clock_plan_with_resolver` は、`config.monitor_device` が空でない文字列（`"System Default"` を含む）である場合に `master_output_bus = None` を返す。
  同関数は `resolved_master_uid = master_output_uid.clone().or_else(|| resolve_default_uid(false))`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L211-L213)）を計算し、`config.inputs` の各 `PhysicalDevice` スロットについては `"System Default"` や未指定を `resolve_default_uid(true)` で解決して `direct_input_slots` を判定している（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L217-L238)）が、`config.outputs` の各バスの UID 照合は行っていない。
- **`DirectCallbackProcessor` による `extra_output_rings` の生成**:
  `DirectCallbackProcessor::from_config`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L408-L424)）および `DirectCallbackProcessor::from_plan`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L428-L445)）は内部関数 `DirectCallbackProcessor::from_plan_with_fade`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L447-L504)）を呼び出す。
  `from_plan_with_fade` は `config.outputs` の先頭 `out_count` 件（`1..=MAX_IO_SLOTS`）を走査し、`out.target_kind == OutputTargetKind::PhysicalDevice && plan.master_output_bus != Some(idx)` を満たす全バスに `OwnedSharedRing` を割り当てている（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L460-L471)）。
- **`PlatformAudioIoDriver` によるストリーム二重オープン**:
  [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1468-L1489) の `PlatformAudioIoDriver::start_with_config_recoverable` は、`processor.extra_output_ring(idx)` が `Some(ring)` を返す有効な出力バスごとに `MacOsOutputStream::open` を呼び出す。
  その直後（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1498-L1530)）で `plan.master_output_uid` に対するマスター出力ストリームも開くため、UID が一致すると同一物理デバイス上に 2 本の出力ストリームが並存する。

## 実装すること

### 1. `IoClockPlan` への `duplicate_master_outputs` フィールドの追加

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L159-L167) の `IoClockPlan` 構造体に `pub duplicate_master_outputs: [bool; MAX_IO_SLOTS]` を追加する。
この配列は、出力バスインデックス `idx` がマスター出力ストリームと同一の物理デバイスに出力されるため追加の `MacOsOutputStream` を開くべきでない場合に `true` を保持する。

### 2. `select_clock_plan_with_resolver` での出力バス UID 解決と重複判定

`select_clock_plan_with_resolver` は、`IoClockMode::TimerFallback` で早期リターンする場合は `duplicate_master_outputs` をすべて `false` とする。
それ以外のモードでは、`config.outputs.iter().enumerate().take(MAX_IO_SLOTS)` を走査し、次の規則で `duplicate_master_outputs[idx]` を設定する。

1. `master_output_bus == Some(idx)` の場合、`duplicate_master_outputs[idx] = true` とする。
2. `out.target_kind == OutputTargetKind::PhysicalDevice` かつ `resolved_master_uid` が `Some(master_uid)` の場合、出力バスの `driver_device` を正規化する。
   `driver_device` が `None`、空文字列、または `"System Default"` のいずれかであれば `resolve_default_uid(false)` の結果を用い、それ以外であればその文字列を出力バスの UID として用いる。
   解決した出力バスの UID が `Some(master_uid.as_str())` と一致した場合、`duplicate_master_outputs[idx] = true` とする。

`resolve_default_uid(false)` は `resolved_master_uid` の導出を含めて必要に応じて結果を再利用し、不要な OS API 呼び出しを増やさない。

### 3. `DirectCallbackProcessor` での重複リング生成の抑止

`DirectCallbackProcessor::from_plan_with_fade`（[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L460-L471)）において、`extra_output_rings` を生成する条件を次のとおり変更する。
`out.target_kind == OutputTargetKind::PhysicalDevice && plan.master_output_bus != Some(idx) && !plan.duplicate_master_outputs[idx]` を満たす場合のみ `Some(ring)` を生成し、それ以外は `None` とする。

これにより、`PlatformAudioIoDriver::start_with_config_recoverable` が `processor.extra_output_ring(idx)` を参照した際に `None` が返り、マスター出力と同一デバイスに対する重複した `MacOsOutputStream` の生成が防がれる。
一方で、マスター出力とは別の物理デバイス UID を持つ出力バスに対しては従来どおり `Some(ring)` が生成され、追加の出力ストリームが正常に動作する。

## 実装しないこと

- 同一の `driver_device` を指す複数の `config.outputs` バス同士（マスター出力以外のバス間）の自動統合やミキシング。
- `master_output_bus` の選択ロジック自体の変更（`monitor_device` が設定されている場合は引き続き `master_output_bus = None` とし、マスター出力ストリームは `monitor_buf` を再生する）。
- `MacOsOutputStream::open` 側でのプロセス内デバイス UID 排他テーブルの導入（本 ADR はクロック計画と `DirectCallbackProcessor` の段階で重複を排除する）。

## 型とデータ構造

[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L159-L167) の `IoClockPlan` を以下のとおり拡張する。

```rust
/// Resolved clock mode and master physical output selection for a [`VoxidConfig`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IoClockPlan {
    pub mode: IoClockMode,
    /// Device UID of the master physical output (`None` means OS default output device).
    pub master_output_uid: Option<String>,
    /// Output bus index when the master output comes from `config.outputs` instead of `monitor_device`.
    pub master_output_bus: Option<usize>,
    /// Per-input-slot flag indicating direct synchronous delivery (no input SPSC ring).
    pub direct_input_slots: [bool; MAX_IO_SLOTS],
    /// Per-output-bus flag indicating that the bus targets the same physical device as the master output.
    pub duplicate_master_outputs: [bool; MAX_IO_SLOTS],
}
```

## 不変条件

- `I1`: `select_clock_plan_with_resolver` において、`master_output_bus == Some(idx)` である出力バス `idx` は常に `duplicate_master_outputs[idx] == true` となる。
- `I2`: `select_clock_plan_with_resolver` において、`out.target_kind == OutputTargetKind::PhysicalDevice` の出力バス `idx` の解決後 UID（`None`、空文字列、または `"System Default"` の場合は `resolve_default_uid(false)` の結果）が `resolved_master_uid`（`Some`）と一致する場合、`duplicate_master_outputs[idx] == true` となる。
- `I3`: `select_clock_plan_with_resolver` において、出力バス `idx` の `target_kind` が `PhysicalDevice` でない場合、または解決後 UID が `resolved_master_uid` と一致しない場合、`master_output_bus != Some(idx)` であれば `duplicate_master_outputs[idx] == false` となる。
- `I4`: `DirectCallbackProcessor::from_plan` および `from_config` において、`plan.duplicate_master_outputs[idx] == true` または `plan.master_output_bus == Some(idx)` である出力バス `idx` に対して `extra_output_ring(idx)` は `None` を返す。
- `I5`: `DirectCallbackProcessor::from_plan` および `from_config` において、`out.target_kind == OutputTargetKind::PhysicalDevice` かつ `plan.master_output_bus != Some(idx)` かつ `plan.duplicate_master_outputs[idx] == false` である出力バス `idx` に対して `extra_output_ring(idx)` は `Some(_)` を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `monitor_device = Some("System Default")`、`outputs[0]` が `PhysicalDevice`（`driver_device = Some("uid-hp-a4")`）、`resolve_default_uid(false)` が `Some("uid-hp-a4")` | `master_output_bus == None`、`duplicate_master_outputs[0] == true`、かつ `extra_output_ring(0)` が `None` になる | `I2, I4` |
| `monitor_device = Some("uid-hp-a4")`、`outputs[0]` が `PhysicalDevice`（`driver_device = None` または `Some("System Default")`）、`resolve_default_uid(false)` が `Some("uid-hp-a4")` | `duplicate_master_outputs[0] == true`、かつ `extra_output_ring(0)` が `None` になる | `I2, I4` |
| `monitor_device = Some("uid-hp-a4")`、`outputs[0]` が `PhysicalDevice`（`driver_device = Some("uid-other")`） | `duplicate_master_outputs[0] == false`、かつ `extra_output_ring(0)` が `Some(_)` になる | `I3, I5` |
| `monitor_device = None`、`outputs[0]` が `PhysicalDevice`（`driver_device = Some("uid-hp-a4")`）、`outputs[1]` が `PhysicalDevice`（`driver_device = Some("uid-hp-a4")`） | `master_output_bus == Some(0)`、`duplicate_master_outputs[0] == true`、`duplicate_master_outputs[1] == true`、かつ `extra_output_ring(0)` と `extra_output_ring(1)` がともに `None` になる | `I1, I2, I4` |
| `monitor_device = Some("uid-hp-a4")`、`outputs[0]` が `Virtual`、`outputs` なしまたは `TimerFallback` | `duplicate_master_outputs[0] == false`、かつ `extra_output_ring(0)` が `None` になる | `I3, I4` |

## 受けいれ条件

- `A1`: `select_clock_plan_with_resolver` が `"System Default"` 解決と明示 UID 一致の双方で `duplicate_master_outputs` を正しく設定し、別デバイスおよび非物理出力では `false` を保つことを単体テストで確認できる。
- `A2`: `DirectCallbackProcessor::from_plan` が `duplicate_master_outputs[idx] == true` の出力バスに対して `extra_output_ring(idx) == None` を返し、非重複の `PhysicalDevice` バスに対してのみ `Some(_)` を返すことを単体テストで確認できる。
- `A3`: `cargo test` スイート全体がスキップなしで通過し、既存の [ADR 0022](0022-callback-driven-low-latency-audio-io.md) および [ADR 0140](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md) 関連テストと競合しないことを確認できる。

## テスト設計

テスト関数名は `adr` スキルの命名規則に従い、`adr0160_i<番号>_<内容>` および `adr0160_a<番号>_<内容>` とする。
すべての自動テストは `#[ignore]` なしで実装する。

- `crates/voxid/tests/adr0160_prevent_duplicate_master_output_stream.rs`（新規単体テスト）:
  - `adr0160_i1_i2_i3_a1_clock_plan_marks_duplicate_master_outputs`: `monitor_device` が `"System Default"` または明示 UID の各ケース、および `monitor_device` が `None` で `master_output_bus == Some(0)` のケースについて、`select_clock_plan_with_resolver` の `duplicate_master_outputs` が期待どおりに設定されることを検証する。
  - `adr0160_i4_i5_a2_processor_skips_extra_ring_for_duplicate_master_outputs`: `DirectCallbackProcessor::from_plan` を用いて、`duplicate_master_outputs[idx] == true` の出力バスでは `extra_output_ring(idx)` が `None` になり、別 UID の `PhysicalDevice` バスでは `Some(_)` が返ることを検証する。

## トレードオフ

`PlatformAudioIoDriver` 側で `MacOsOutputStream::open` を呼ぶ直前に UID を比較してスキップする方法もある。
しかし、その方法では `DirectCallbackProcessor` が使われない `OwnedSharedRing` を割り当て続け、オーディオコールバックごとに `process_single_chunk` 内で不要なインターリーブ変換とリング書き込みを実行してしまう。

`IoClockPlan` に `duplicate_master_outputs` を持たせて `DirectCallbackProcessor` の構築時にリング生成を抑止すれば、不要なメモリ割り当てとコールバックスレッド上のコピー処理を完全に省ける。
また、`select_clock_plan_with_resolver` に純粋ロジックとして閉じ込めることで、実機の CoreAudio デバイスに依存せずモックの `resolve_default_uid` 関数で決定論的に単体テストできる。

## 参考文献

- [ADR 0022: コールバック駆動型低レイテンシ Audio I/O への移行](0022-callback-driven-low-latency-audio-io.md)
- [ADR 0140: FullDuplex 非標準サンプルレート・無効入力キャプチャ・低レイテンシ維持の修正](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)
