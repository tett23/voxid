# ADR 0154: OS Mute の Mute OS Direct 優先およびフォールバックにおける SystemAudio 有効化必須化

Status: accepted-pending

## 文脈

[ADR 0150](0150-os-mute-prefer-tap-direct-when-system-audio-present.md) では、`config.inputs` に `InputSourceKind::SystemAudio` 入力が存在するとき、OS 既定出力デバイスの `kAudioDevicePropertyMute` 対応可否に関わらず `Mute OS Direct`（`CATapMuted`）を優先して有効化する仕様を定めた。
この判断は、`SystemAudio` 入力が稼働中である場合にハードウェアミュートによってタップ入力ごと無音化されることを防ぐためのものである。

しかし、[ADR 0140](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md) により、`enabled == false` の入力に対しては OS キャプチャストリームが開かれない仕様となっている。
そのため、`SystemAudio` 入力が設定内に存在していても `enabled == false` であるときは、稼働中の CoreAudio Process Tap（`CATapDescription`）が存在しない。

現行の `toggle_os_output_mute` および `try_enable_os_mute_tap_fallback` は `dev.source_kind == InputSourceKind::SystemAudio` のみを判定し、`dev.enabled` を確認していない。
その結果、`enabled = false` の `SystemAudio` 入力が存在する構成で `OS Mute` を押すと、稼働していないタップに対して `Mute OS Direct` が成功扱いとなり、OS 出力が実際には一切ミュートされない。
本 ADR では、[ADR 0150](0150-os-mute-prefer-tap-direct-when-system-audio-present.md) を改定し、`Mute OS Direct` の優先判定およびフォールバック対象を有効な `SystemAudio` 入力（`dev.enabled == true`）に限定する仕様を定める。

## 調査した事項

`.worktrees/adr-proposals` の現行実装から、以下の事実を確認した。

- **`toggle_os_output_mute` の判定条件**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2928-L2958) の `VoxidApp::toggle_os_output_mute` は、`b.config().inputs.iter().any(|dev| dev.source_kind == InputSourceKind::SystemAudio)` によって `has_system_audio` を判定しており、`dev.enabled` を確認していない。
- **`try_enable_os_mute_tap_fallback` のフィルタ条件**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2884-L2922) の `VoxidApp::try_enable_os_mute_tap_fallback` は、`.filter(|(_, dev)| dev.source_kind == InputSourceKind::SystemAudio)` で対象チャネルを抽出しており、`enabled == false` の `SystemAudio` 入力も対象に含めている。
- **非対応デバイス時のフォールバック経路**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2945-L2958) では、`default_output_uid()` が `None` の場合または `is_mute_settable(&uid)` が `false` の場合に `try_enable_os_mute_tap_fallback` を呼び出している。
  このとき `enabled == false` の `SystemAudio` 入力があると `sys_channels` が空にならず、`last_error` を設定せずに `os_mute_tap_fallback.active = true` へ遷移する。
- **既存テストの前提**: [crates/voxid-gui/tests/adr0150_os_mute_prefer_tap_direct.rs](../../crates/voxid-gui/tests/adr0150_os_mute_prefer_tap_direct.rs#L90-L160) の `InputDevice::new` で生成した `SystemAudio` 入力は既定で `enabled == true` であり、`enabled == false` の場合のテストケースは存在しない。

## 実装すること

### 1. 有効な `SystemAudio` 入力判定の統一

`VoxidApp` に `has_active_system_audio_input(&self) -> bool` を設け、`self.bridge` の `config().inputs` に `dev.source_kind == InputSourceKind::SystemAudio && dev.enabled` を満たす入力が 1 つ以上存在するときのみ `true` を返すようにする。

`VoxidApp::try_enable_os_mute_tap_fallback`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2884-L2922)）のチャネル列挙条件も `dev.source_kind == InputSourceKind::SystemAudio && dev.enabled` に変更する。
これにより、有効な `SystemAudio` 入力が 1 つも存在しない場合は `sys_channels` が空となり、呼び出し元が渡した `unsupported_msg` が `self.last_error` に設定される。

### 2. `toggle_os_output_mute` の分岐変更

`VoxidApp::toggle_os_output_mute`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2928-L2958)）は、`has_system_audio` の判定に `self.has_active_system_audio_input()` を使用する。

有効な `SystemAudio` 入力が存在せず、`os_mute_tap_fallback.active == false` である場合（`SystemAudio` 入力がすべて `enabled == false` である場合を含む）は、`Mute OS Direct` 優先経路に入らず `OsOutputMuteBackend` による `kAudioDevicePropertyMute` の切り替え経路へ進む。
この経路で OS 既定出力デバイスがミュート対応（`is_mute_settable(&uid) == true`）であれば、`OsOutputMuteBackend::set_mute(&uid, target_muted)` によりハードウェアミュートを切り替える。
OS 既定出力デバイスが非対応（`default_output_uid()` が `None` または `is_mute_settable(&uid) == false`）であれば、`try_enable_os_mute_tap_fallback` を呼び出し、有効な `SystemAudio` 入力が存在しないため `self.last_error` に案内メッセージを設定する。

### 3. テストと仕様書の更新

[crates/voxid-gui/tests/adr0150_os_mute_prefer_tap_direct.rs](../../crates/voxid-gui/tests/adr0150_os_mute_prefer_tap_direct.rs) を更新し、`adr0154_*` のテストを追加する。
具体的には、無効な `SystemAudio` 入力とミュート対応 OS 出力の組み合わせ、有効な `SystemAudio` 入力とミュート対応 OS 出力の組み合わせ、および無効な `SystemAudio` 入力とミュート非対応 OS 出力の組み合わせを検証する。

また、[仕様書](../specifications.md) の `os-output-mute-toggle` に関する記述を更新し、`Mute OS Direct` 優先およびフォールバックの対象が有効な `SystemAudio` 入力に限られることを明記する。

## 実装しないこと

- `OsMuteTapFallbackGuard` のフィールド構造や `os_output_mute_presentation` の表示文言（`"OS Mute (Tap)"` / `"OS Mute: ON"` / `"OS Mute"`）の変更。
- `InputSourceKind::Application` 入力を `Mute OS Direct` の優先対象に含めること。
- タップミュート有効中（`os_mute_tap_fallback.active == true`）に `SystemAudio` 入力が無効化された場合の自動フォールバック解除（既存の `restore_os_mute_tap_fallback` による手動または終了時復元を維持する）。

## 型とデータ構造

新規の型およびデータ構造の追加はなく、既存の `OsMuteTapFallbackGuard`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2865-L2922)）をそのまま用いる。

## 不変条件

- `I1`: `os_mute_tap_fallback.active == false` かつ `config.inputs` に `dev.source_kind == InputSourceKind::SystemAudio && dev.enabled` を満たす入力が 0 個の状態で OS 既定出力デバイスが `is_mute_settable == true` のとき、`toggle_os_output_mute` は `os_mute_tap_fallback.active` を `false` のまま保ち、`OsOutputMuteBackend::set_mute` によりハードウェアミュートを切り替える。
- `I2`: `os_mute_tap_fallback.active == false` かつ `os_output_muted == false` の状態で `config.inputs` に `dev.source_kind == InputSourceKind::SystemAudio && dev.enabled` を満たす入力が 1 つ以上存在するとき、`toggle_os_output_mute` は `OsOutputMuteBackend::set_mute` を呼ばずに `try_enable_os_mute_tap_fallback` を実行し、有効な `SystemAudio` チャネルのみを `CATapMuted` に切り替えて `os_mute_tap_fallback.active == true` かつ `last_error == None` にする。
- `I3`: `os_mute_tap_fallback.active == false` かつ `config.inputs` に `dev.source_kind == InputSourceKind::SystemAudio && dev.enabled` を満たす入力が 0 個の状態で OS 既定出力デバイスが非対応（`default_output_uid() == None` または `is_mute_settable == false`）のとき、`toggle_os_output_mute` は `os_mute_tap_fallback.active` を `false` のまま保ち、`last_error` に `Some(...)` を設定する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `SystemAudio` 入力が `enabled == false` のみで、OS 出力が `is_mute_settable == true` のとき `OS Mute` を押す | `os_mute_tap_fallback.active == false` のまま `OsOutputMuteBackend::set_mute(true)` が呼ばれ、`os_output_muted == true` かつ `last_error == None` になる | `I1` |
| `SystemAudio` 入力が `enabled == true` で、OS 出力が `is_mute_settable == true` かつ `os_output_muted == false` のとき `OS Mute` を押す | `set_mute` は呼ばれず、`os_mute_tap_fallback.active == true`、`os_output_muted == false`、`last_error == None` になる | `I2` |
| `SystemAudio` 入力が `enabled == false` のみで、OS 出力が `is_mute_settable == false` または `None` のとき `OS Mute` を押す | `os_mute_tap_fallback.active == false` のまま `last_error` にエラーメッセージが設定される | `I3` |

## 受けいれ条件

- `A1`: `SystemAudio` 入力の `enabled == false` かつ `is_mute_settable == true` のモック `OsOutputMuteBackend` を設定した状態で `toggle_os_output_mute` を呼び出すと、`OsOutputMuteBackend::set_mute` が `true` で呼ばれ、`os_mute_tap_fallback.active == false` かつ `os_output_muted == true` になることを自動テストで確認する。
- `A2`: `SystemAudio` 入力の `enabled == true` かつ `is_mute_settable == true` のモック `OsOutputMuteBackend` を設定した状態で `toggle_os_output_mute` を呼び出すと、`OsOutputMuteBackend::set_mute` が呼ばれずに `os_mute_tap_fallback.active == true` かつ `mute_system_output == true` になることを自動テストで確認する。
- `A3`: `SystemAudio` 入力の `enabled == false` かつ `is_mute_settable == false` のモック `OsOutputMuteBackend` を設定した状態で `toggle_os_output_mute` を呼び出すと、`os_mute_tap_fallback.active == false` のまま `last_error.is_some()` になることを自動テストで確認する。

## テスト設計

すべての受けいれ条件は、`cargo test` でスキップなし（`#[ignore]` なし）の自動テストとして [crates/voxid-gui/tests/adr0150_os_mute_prefer_tap_direct.rs](../../crates/voxid-gui/tests/adr0150_os_mute_prefer_tap_direct.rs) に実装する。
テスト関数名は `adr0154_a<番号>_i<番号>_<内容>` の形式に従う。

- `adr0154_a1_i1_disabled_system_audio_uses_hardware_mute`: `SystemAudio` 入力を `enabled = false` とし、`is_mute_settable == true` のモック `OsOutputMuteBackend` を設定した構成で `toggle_os_output_mute` を呼んだとき、`OsOutputMuteBackend::set_mute` が `true` で呼ばれて `os_output_muted == true` かつ `os_mute_tap_fallback.active == false` となり、`SystemAudio` チャネルの `mute_system_output` が変更されないことを検証する。
- `adr0154_a2_i2_enabled_system_audio_prefers_tap_direct`: `SystemAudio` 入力を `enabled = true` とし、`is_mute_settable == true` のモック `OsOutputMuteBackend` を設定した構成で `toggle_os_output_mute` を呼んだとき、`OsOutputMuteBackend::set_mute` が呼ばれずに `os_mute_tap_fallback.active == true` かつ `is_system_audio_mute_direct == true` になることを検証する。
- `adr0154_a3_i3_disabled_system_audio_reports_error_when_hw_mute_unsupported`: `SystemAudio` 入力を `enabled = false` とし、`is_mute_settable == false` のモック `OsOutputMuteBackend` を設定した構成で `toggle_os_output_mute` を呼んだとき、`os_mute_tap_fallback.active == false` のまま `last_error.is_some()` になり、サイレントに成功扱いにならないことを検証する。

## トレードオフ

有効な `SystemAudio` 入力のみを `Mute OS Direct` の対象とすることで、`enabled == false` の `SystemAudio` 入力を残したまま利用する場合でもハードウェアミュートまたは明示的なエラー通知へ確実に到達する。
一方で、`SystemAudio` 入力が `enabled == false` の状態から `OS Mute` でハードウェアミュートを有効化した後に `SystemAudio` 入力を有効化した場合、次の `OS Mute` 押下では [ADR 0150](0150-os-mute-prefer-tap-direct-when-system-audio-present.md) の `I3` に従ってまずハードウェアミュートが解除される。
ただし、この挙動はハードウェアミュートとタップミュートが競合して入力が無音化するのを防ぐ設計と一貫しているため、追加の自動解除処理は導入しない。

## 参考文献

- [ADR 0140: FullDuplexCallback サンプルレート追従および無効入力キャプチャ抑止と低遅延化](0140-fix-fullduplex-sample-rate-disabled-capture-and-low-latency.md)
- [ADR 0150: SystemAudio 入力存在時の OS Mute における Mute OS Direct 優先](0150-os-mute-prefer-tap-direct-when-system-audio-present.md)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid-gui/tests/adr0150_os_mute_prefer_tap_direct.rs](../../crates/voxid-gui/tests/adr0150_os_mute_prefer_tap_direct.rs)
