# ADR 0150: SystemAudio 入力存在時の OS Mute における Mute OS Direct 優先

Status: accepted-pending

## 文脈

[ADR 0132](0132-os-output-mute-and-system-audio-tap-mute.md) と [ADR 0135](0135-os-mute-fallback-to-mute-os-direct.md) では、トップバーの `OS Mute` トグル（`os-output-mute-toggle`）を押したとき、OS 既定出力デバイスの `kAudioDevicePropertyMute` を優先して切り替え、非対応デバイスでのみ `Mute OS Direct`（`CATapMuted`）へフォールバックする仕様を定めた。
この構成では、ハードウェアミュートに対応したデバイス（AirPods Pro など）を OS 既定出力デバイスとして使っている場合、`SystemAudio` 入力が存在していても `kAudioDevicePropertyMute` が選ばれる。

しかし、macOS で `kAudioDevicePropertyMute` により OS 既定出力デバイスをミュートすると、OS の出力ストリーム自体が CoreAudio Process Tap（`CATapDescription`）の前段または同段で無音化される。
その結果、Voxid が取り込む `SystemAudio` 入力まで無音になり、Voxid 経由でシステム音声を処理して出力する用途が成り立たない。

一方で、`config.inputs` に `InputSourceKind::SystemAudio` 入力が存在する場合は、`Mute OS Direct`（`CATapMuted`）を有効化することで OS 側の直接再生だけを止めつつ Voxid への `SystemAudio` 入力を生かせる。
本 ADR では、`SystemAudio` 入力が存在するときは OS 既定出力デバイスが `kAudioDevicePropertyMute` に対応していても `Mute OS Direct`（`CATapMuted`）を優先する仕様を定める。

## 調査した事項

`.worktrees/adr-proposals` の現行実装から、以下の事実を確認した。

- **現在の `toggle_os_output_mute` の分岐順**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2928-L2970) の `VoxidApp::toggle_os_output_mute` は、`self.os_mute_tap_fallback.active` が `false` のとき先に `default_output_uid()` と `is_mute_settable(&uid)` を確認し、対応デバイスであれば `os_output_mute_backend.set_mute(&uid, target_muted)` を実行する。
- **タップフォールバックの既存実装**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2866-L2923) の `try_enable_os_mute_tap_fallback` は `bridge.config().inputs` から `InputSourceKind::SystemAudio` のチャネルを列挙して `OsMuteTapFallbackGuard` に変更前の `mute_system_output` を保存し、各チャネルへ `set_system_audio_mute_direct(cid, true)` を適用する。
- **既存の復元経路と表示**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2848-L2856) の `os_output_mute_presentation` は `os_mute_tap_fallback.active == true` のときに `("OS Mute (Tap)", true)` を返し、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2973-L2977) の `restore_os_output_mute_on_exit` は `restore_os_mute_tap_fallback` を呼び出して元の `mute_system_output` へ戻す。
- **既存テストの前提**: [crates/voxid-gui/tests/adr0135_os_mute_tap_fallback.rs](../../crates/voxid-gui/tests/adr0135_os_mute_tap_fallback.rs#L79-L145) の `adr0135_a1_i1_i2_i3_os_mute_fallback_toggles_and_restores_mute_os_direct` は、`SystemAudio` 入力を含む設定に対して `is_mute_settable == true` のモックバックエンドを渡し、`os_mute_tap_fallback.active == false` かつ `os_output_muted == true` になることを検証している。

## 実装すること

### 1. `SystemAudio` 入力存在時の `Mute OS Direct` 優先

`VoxidApp::toggle_os_output_mute`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2928-L2970)）の分岐を次のように変更する。

最初に、`self.os_mute_tap_fallback.active` が `true` の場合は、従来どおり `self.restore_os_mute_tap_fallback()` を呼んで終了する。
次に、`self.os_output_muted` が `true` の場合（例として起動時点や `SystemAudio` 入力追加前から OS ハードウェアミュートが有効だった場合）は、`OsOutputMuteBackend` を使ってハードウェアミュートの解除経路へ進む。

上記いずれにも該当せず、かつ `bridge.config().inputs` に `InputSourceKind::SystemAudio` の入力が 1 つ以上存在する場合は、OS 既定出力デバイスの `is_mute_settable` を問わず `try_enable_os_mute_tap_fallback` を呼び出して `Mute OS Direct`（`CATapMuted`）を有効化する。
この経路で `set_system_audio_mute_direct` が成功したときは `OsMuteTapFallbackGuard.active` が `true` になり、`self.os_output_muted` は `false` のまま保たれ、`self.last_error` は `None` になる。
`set_system_audio_mute_direct` がエラーを返したときは、既に変更したチャネルを元に戻したうえで `self.last_error` にエラーを設定し、ハードウェアミュートへのフォールバックは行わない（ハードウェアミュートを行うと `SystemAudio` 入力が無音化するため）。

`bridge.config().inputs` に `SystemAudio` 入力が存在しない場合（`bridge` が `None` の場合を含む）は、従来どおり `default_output_uid()` と `is_mute_settable(&uid)` を確認し、対応デバイスなら `OsOutputMuteBackend` で `kAudioDevicePropertyMute` を切り替え、非対応デバイスなら案内メッセージを `self.last_error` に設定する。

### 2. 既存テストおよびドキュメントの更新

[crates/voxid-gui/tests/adr0135_os_mute_tap_fallback.rs](../../crates/voxid-gui/tests/adr0135_os_mute_tap_fallback.rs) について、`SystemAudio` 入力が存在する構成でハードウェアミュート対応デバイスを使う場合の期待値を本 ADR に合わせて更新する。
本 ADR が [ADR 0135](0135-os-mute-fallback-to-mute-os-direct.md) の不変条件 `I1` を変更するため、対応するテスト名を `adr0150_*` に付け直し、ハードウェアミュート経路の継続確認には `SystemAudio` 入力を含まない構成を使う。

また、[仕様書](../specifications.md) の `os-output-mute-toggle` に関する記述を本 ADR の振る舞いに合わせて更新する。

## 実装しないこと

- `OsMuteTapFallbackGuard` のフィールド構造や `os_output_mute_presentation` の表示文言（`"OS Mute (Tap)"` / `"OS Mute: ON"` / `"OS Mute"`）の変更。
- `InputSourceKind::Application`（特定アプリケーション個別タップ）のみが存在する場合に `Mute OS Direct` へ切り替えること（[ADR 0135](0135-os-mute-fallback-to-mute-os-direct.md) と同様に `InputSourceKind::SystemAudio` のみを対象とする）。
- OS 側のハードウェアミュートが既に有効な状態（`self.os_output_muted == true`）で `SystemAudio` 入力が追加されたときに、自動でハードウェアミュートを解除すること（次の `OS Mute` 押下でハードウェアミュートを解除する）。

## 型とデータ構造

新規の型およびデータ構造の追加はなく、既存の `OsMuteTapFallbackGuard`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2866-L2923)）をそのまま用いる。

## 不変条件

- `I1`: `os_mute_tap_fallback.active == false` かつ `os_output_muted == false` の状態で `config.inputs` に `InputSourceKind::SystemAudio` 入力が 1 つ以上存在するとき、`toggle_os_output_mute` は OS 既定出力デバイスの `is_mute_settable` の値に関わらず `OsOutputMuteBackend::set_mute` を呼ばずに `try_enable_os_mute_tap_fallback` を実行し、全 `SystemAudio` チャネルの `set_system_audio_mute_direct(cid, true)` が成功すれば `os_mute_tap_fallback.active == true` かつ `os_output_muted == false` かつ `last_error == None` になる。
- `I2`: `config.inputs` に `InputSourceKind::SystemAudio` 入力が 0 個かつ OS 既定出力デバイスが `kAudioDevicePropertyMute` に対応しているとき、`toggle_os_output_mute` は `os_mute_tap_fallback.active` を `false` のまま保ち、`OsOutputMuteBackend::set_mute` によりハードウェアミュートを切り替える。
- `I3`: `os_mute_tap_fallback.active == false` かつ `os_output_muted == true` のとき、`toggle_os_output_mute` は `SystemAudio` 入力の有無に関わらず `OsOutputMuteBackend::set_mute` でハードウェアミュートを解除する。
- `I4`: `os_mute_tap_fallback.active == true` の状態で `toggle_os_output_mute` または `restore_os_output_mute_on_exit` が呼ばれたとき、`previous_states` に記録された全 `SystemAudio` チャネルの `mute_system_output` が変更前の値へ復元され、`os_mute_tap_fallback.active` が `false` になる。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `SystemAudio` 入力が 1 つ以上あり、対応デバイス（`is_mute_settable == true`）かつ `os_output_muted == false` で `OS Mute` を押す | `set_mute` は呼ばれず、`os_mute_tap_fallback.active == true`、`os_output_muted == false`、`last_error == None` になる | `I1` |
| `SystemAudio` 入力が 1 つ以上あり、非対応デバイス（`is_mute_settable == false` または `None`）で `OS Mute` を押す | `os_mute_tap_fallback.active == true`、`last_error == None` になる | `I1` |
| `SystemAudio` 入力が 0 個で、対応デバイス（`is_mute_settable == true`）で `OS Mute` を押す | `os_mute_tap_fallback.active == false` のままハードウェアミュートが切り替わる | `I2` |
| `os_output_muted == true`（ハードウェアミュート有効中）かつ `SystemAudio` 入力が 1 つ以上ある状態で `OS Mute` を押す | `OsOutputMuteBackend::set_mute` でハードウェアミュートが解除され、`os_mute_tap_fallback.active == false` のまま保たれる | `I3` |
| `os_mute_tap_fallback.active == true` の状態で `OS Mute` を押す、または `restore_os_output_mute_on_exit` を呼ぶ | `previous_states` の値へ復元され、`os_mute_tap_fallback.active == false` になる | `I4` |

## 受けいれ条件

- `A1`: `SystemAudio` 入力を含み `is_mute_settable == true` のモック `OsOutputMuteBackend` を設定した状態で `toggle_os_output_mute` を 2 回呼び出すと、1 回目で `OsOutputMuteBackend::set_mute` が呼ばれずに `os_mute_tap_fallback.active == true` かつ `mute_system_output == true` になり、2 回目でフォールバック前の状態へ復元されることを自動テストで確認する。
- `A2`: `SystemAudio` 入力を含まず `is_mute_settable == true` のモック `OsOutputMuteBackend` を設定した状態で `toggle_os_output_mute` を呼び出すと、`os_mute_tap_fallback.active == false` のまま `os_output_muted` が切り替わることを自動テストで確認する。
- `A3`: `os_output_muted == true` の状態から `SystemAudio` 入力を含む構成で `toggle_os_output_mute` を呼び出すと、ハードウェアミュートが解除されて `os_output_muted == false` になることを自動テストで確認する。
- `A4`: `adr0135` の既存テスト群について、`SystemAudio` 入力存在時の期待値を本 ADR に合わせて更新したうえで全テストがパスすることを確認する。

## テスト設計

すべての受けいれ条件は、`cargo test` でスキップなし（`#[ignore]` なし）の自動テストとして実装する。
テスト関数名は `adr0150_a<番号>_i<番号>_<内容>` の形式に従う。

- `adr0150_a1_i1_i4_os_mute_prefers_tap_direct_when_system_audio_present`: `SystemAudio` 入力と `Application` 入力を含み `is_mute_settable == true` のバックエンドを設定した構成で `toggle_os_output_mute` を往復させたとき、`set_mute` が呼ばれずに `SystemAudio` チャネルの `mute_system_output` のみが有効化および復元され、`os_output_muted` は `false` のまま保たれることを検証する。
- `adr0150_a2_i2_os_mute_uses_hardware_mute_without_system_audio`: `SystemAudio` 入力が存在せず `is_mute_settable == true` のバックエンドを設定した構成で `toggle_os_output_mute` を往復させたとき、`os_mute_tap_fallback.active == false` のまま `os_output_muted` およびモックバックエンドのミュート状態が切り替わることを検証する。
- `adr0150_a3_i3_os_mute_unmutes_hardware_mute_first_when_already_muted`: `os_output_muted == true` の状態から `SystemAudio` 入力を含む構成で `toggle_os_output_mute` を呼んだとき、まずハードウェアミュートが解除されて `os_output_muted == false` かつ `os_mute_tap_fallback.active == false` になり、次の呼び出しで `os_mute_tap_fallback.active == true` に移行することを検証する。
- `adr0150_a4_i1_reconcile_adr0135_tap_fallback_expectations`: [crates/voxid-gui/tests/adr0135_os_mute_tap_fallback.rs](../../crates/voxid-gui/tests/adr0135_os_mute_tap_fallback.rs) の `adr0135_a1_i1_i2_i3_os_mute_fallback_toggles_and_restores_mute_os_direct` を本 ADR の `I1` に沿って分離または更新し、`SystemAudio` ありでの非対応デバイスフォールバックとクリーン終了時復元が引き続きパスすることを検証する。

## トレードオフ

`SystemAudio` 入力が存在するときに `Mute OS Direct` を優先すると、ハードウェアミュート対応デバイスであっても `OS Mute` は `voxid` がタップするシステム音声の直接出力のみを止め、ハードウェアデバイスのミュート状態自体は変えない。
しかし、`SystemAudio` 入力を使っている利用者が `OS Mute` を押す目的は二重再生の防止であり、ハードウェアミュートで `SystemAudio` キャプチャごと無音化してしまう現行挙動よりも利用者の意図に合致する。

また、既存の `OsMuteTapFallbackGuard` と `try_enable_os_mute_tap_fallback` の仕組みをそのまま流用するため、クリーン終了時や異常終了時の安全性およびトップバーの `OS Mute (Tap)` 表示を [ADR 0135](0135-os-mute-fallback-to-mute-os-direct.md) と統一できる。

## 参考文献

- [ADR 0132: OS 既定出力ミュートと System Audio タップ直接出力ミュート](0132-os-output-mute-and-system-audio-tap-mute.md)
- [ADR 0135: OS 既定出力ミュート非対応デバイス時の System Audio タップミュート自動フォールバック](0135-os-mute-fallback-to-mute-os-direct.md)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid-gui/tests/adr0135_os_mute_tap_fallback.rs](../../crates/voxid-gui/tests/adr0135_os_mute_tap_fallback.rs)
