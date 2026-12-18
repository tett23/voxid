# ADR 0135: OS 既定出力ミュート非対応デバイス時の System Audio タップミュート自動フォールバック

Status: accepted

## 文脈

[ADR 0132](0132-os-output-mute-and-system-audio-tap-mute.md) では、トップバーの `OS Mute` トグル（`os-output-mute-toggle`）から OS 既定出力デバイスの `kAudioDevicePropertyMute`（`'mute'`）を切り替える機能を導入した。
しかし、ハードウェアミュートを持たない純粋な USB DAC（例：`FOSTEX USB AUDIO HP-A4`）を OS 既定出力デバイスに設定している場合、この操作はエラーになり機能しない。

実機での CoreAudio 調査により、`FOSTEX USB AUDIO HP-A4` は `kAudioObjectPropertyControlList` に `'evis'` のみを公開し、いずれのスコープおよびエレメントにも `kAudioDevicePropertyMute`、`VolumeScalar`、`VirtualMainVolume` を持たないことを確認した。
その結果、現行実装の `toggle_os_output_mute` は `is_mute_settable` が `false` となり、`self.last_error` にエラー文字列を格納する。
さらに、`render_top_bar` は `status.running && self.last_error.is_some()` のときにステータス表示を `DEGRADED` に切り替えるため、ハードウェアミュート非対応の USB DAC で `OS Mute` を押すだけで画面上部に赤色の `DEGRADED` エラーバナーが表示される問題がある。

一方、`SystemAudio` 入力が存在する環境では、CoreAudio Process Tap の `CATapMuted`（`Mute OS Direct`）を有効化することで OS 既定出力への直接再生を抑止できる。
`AudioHardwareCreateProcessTap` で生成された `CATapMuted` タップは `voxid` プロセスが所有しており、プロセスがクラッシュまたは `SIGKILL` で強制終了した場合は `coreaudiod` によって自動的に破棄されるため、OS 音声がミュートのまま復帰不能になることがない。

本 ADR では、OS 既定出力デバイスが `kAudioDevicePropertyMute` に非対応かつ `SystemAudio` 入力が存在する場合に、`OS Mute` トグル押下で自動的に `Mute OS Direct`（`CATapMuted`）へフォールバックし、解除時にフォールバック前の状態へ戻す仕様を定める。

## 調査した事項

`.worktrees/adr-proposals` の現行コードおよび実機 CoreAudio 調査から、以下の事実を確認した。

- **純粋 USB DAC の CoreAudio プロパティ**: `FOSTEX USB AUDIO HP-A4` に対する CoreAudio プローブで、`kAudioObjectPropertyControlList` には `'evis'` のみが含まれ、いずれのスコープおよびエレメントにも `kAudioDevicePropertyMute`、`VolumeScalar`、`VirtualMainVolume` が存在しないことを確認した。
- **現行の `OS Mute` 非対応時の挙動**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2788-L2800) の `toggle_os_output_mute` は `self.os_output_mute_backend.is_mute_settable(&uid)` が `false` のとき `self.last_error` に非対応メッセージを設定して早期リターンする。
- **`DEGRADED` 表示の条件**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5191-L5202) の `render_top_bar` は `self.last_error.is_some()` かつ `status.running` のときに `is_degraded = true` と判定し、`status_state_label` を `"DEGRADED"` にする。
- **トップバーの `OS Mute` ボタン表示**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5289-L5304) は `self.os_output_muted` のみを参照して `"OS Mute: ON"` と `"OS Mute"` を切り替えている。
- **`Mute OS Direct` の切り替え経路**: [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L2232-L2255) の `GuiEngineBridge::set_system_audio_mute_direct` は `InputSourceKind::SystemAudio` 入力の `mute_system_output` を更新し、`apply_structural_config` を通じて `CATapDescription` の `CATapMuted` を再適用する。
- **Process Tap のプロセス終了時挙動**: `AudioHardwareCreateProcessTap` で作成される `CATapMuted` タップは呼び出し元プロセス（`voxid`）の所有リソースであり、`voxid` のクラッシュや `SIGKILL` による異常終了時は `coreaudiod` がタップを自動破棄する。

## 実装すること

### 1. `OS Mute` 押下時の `Mute OS Direct` 自動フォールバック

`VoxidApp::toggle_os_output_mute`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2788-L2824)）に、ハードウェアミュート非対応時の自動フォールバック経路を追加する。

最初に、タップフォールバックが現在有効（`os_mute_tap_fallback.active == true`）であるかを確認する。
有効である場合は、フォールバック解除処理を実行して記録していた各 `SystemAudio` チャネルの `mute_system_output` をフォールバック前の値へ復元し、ガードをクリアして `self.last_error = None` にする。
これは、フォールバック中に OS 既定出力デバイスが別デバイスへ切り替わった場合でも、次の `OS Mute` クリックで確実にフォールバック状態を解除できるようにするためである。

フォールバックが無効である場合は、まず [ADR 0132](0132-os-output-mute-and-system-audio-tap-mute.md) と同様に OS 既定出力デバイスの `kAudioDevicePropertyMute` 設定可否を確認する。
`default_output_uid()` が `Some(uid)` かつ `is_mute_settable(&uid)` が `true` の場合は、従来どおりハードウェアミュートを切り替える。

一方で、`default_output_uid()` が `None` または `is_mute_settable(&uid)` が `false` の場合は、現在の設定（`bridge.config().inputs`）から `source_kind == InputSourceKind::SystemAudio` の入力チャネルを列挙する。
`SystemAudio` 入力が 1 つ以上存在するときは、各チャネルの `(ChannelId, 変更前の mute_system_output)` を `OsMuteTapFallbackGuard` に保存したうえで、すべての `SystemAudio` 入力に対して `set_system_audio_mute_direct(cid, true)` を適用し、`self.last_error = None` としてフォールバックを有効化する。

フォールバック有効化時に `set_system_audio_mute_direct` がエラーを返した場合（例：`setMuteBehavior:` 非対応の旧 macOS 環境）は、既に変更したチャネルを元の値へ戻し、ガードを無効のままにして `self.last_error` にエラーを設定する。
`SystemAudio` 入力が 1 つも存在しない場合は、フォールバックできないため `self.last_error` に既存の案内メッセージを設定し、フォールバックを有効化しない。

### 2. トップバー表示と `DEGRADED` 回避

`render_top_bar`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5289-L5304)）の `os-output-mute-toggle` ボタンは、ハードウェアミュート状態（`self.os_output_muted`）に加えてタップフォールバック状態（`self.os_mute_tap_fallback.active`）を反映する。
ボタンのラベルとアクティブ状態は次のとおりとする。

| 状態 | ラベル | アクティブ判定 |
| --- | --- | --- |
| タップフォールバック有効 | `OS Mute (Tap)` | `true` |
| ハードウェアミュート有効 | `OS Mute: ON` | `true` |
| いずれも無効 | `OS Mute` | `false` |

自動フォールバックが成功したときは `self.last_error` を設定しない（`None` を維持する）。
これにより、ハードウェアミュート非対応の USB DAC 使用時でも `top-bar-status-row` に赤色の `DEGRADED` エラーバナーが表示されず、`ACTIVE` 表示が保たれる。

### 3. クリーン終了時のフォールバック状態復元

`VoxidApp::restore_os_output_mute_on_exit`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2827-L2830)）は、既存の `os_output_mute_guard.restore` に加えて、`os_mute_tap_fallback.active == true` の場合に各 `SystemAudio` チャネルの `mute_system_output` をフォールバック前の状態へ復元する。
これにより、`OS Mute` の一時操作として開始したタップミュートがクリーン終了後の設定に残らない。
なお、クラッシュや `SIGKILL` でクリーン終了経路を通らない場合でも、`CATapMuted` は `voxid` プロセス所有のタップとして `coreaudiod` により即座に破棄されるため、OS の再生音が出なくなることはない。

## 実装しないこと

- `kAudioDevicePropertyVolumeScalar` や `kAudioHardwareServiceDeviceProperty_VirtualMainVolume` を `0.0` に書き換えて疑似ミュートを行う実装（純粋 USB DAC はこれらも公開しておらず、音量復元の安全性も低い）。
- `InputSourceKind::Application`（特定アプリケーション個別タップ）を `OS Mute` フォールバックの対象に含めること。
- タップフォールバックの有効状態を `config.toml` の専用フラグとして永続化すること（OS ミュートはセッション内の一時操作にとどめる）。

## 型とデータ構造

`crates/voxid-gui/src/app.rs` に、タップフォールバックで変更した `SystemAudio` チャネルと変更前の状態を保持する構造体を追加する。

```rust
/// ハードウェアミュート非対応時に `OS Mute` から有効化した `Mute OS Direct` の復元ガード。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OsMuteTapFallbackGuard {
    pub active: bool,
    pub previous_states: Vec<(ChannelId, bool)>,
}
```

`VoxidApp` に `pub os_mute_tap_fallback: OsMuteTapFallbackGuard` フィールドを追加し、起動時は `OsMuteTapFallbackGuard::default()`（`active = false`、空のベクタ）で初期化する。

## 不変条件

- `I1`: OS 既定出力デバイスが `kAudioDevicePropertyMute` に対応している場合、`toggle_os_output_mute` は `OsMuteTapFallbackGuard.active` を `false` のまま保ち、[ADR 0132](0132-os-output-mute-and-system-audio-tap-mute.md) のハードウェアミュート切り替えを行う。
- `I2`: OS 既定出力デバイスが `kAudioDevicePropertyMute` に非対応かつ `SystemAudio` 入力が 1 つ以上存在し、すべての `SystemAudio` チャネルで `set_system_audio_mute_direct(cid, true)` が成功したとき、`OsMuteTapFallbackGuard.active` が `true` になり、`previous_states` に各チャネルの変更前 `mute_system_output` が記録され、`last_error` は `None` になる。
- `I3`: `OsMuteTapFallbackGuard.active == true` の状態で `toggle_os_output_mute` または `restore_os_output_mute_on_exit` が呼ばれたとき、`previous_states` に記録されたすべての `SystemAudio` チャネルの `mute_system_output` が変更前の値へ復元され、`OsMuteTapFallbackGuard.active` が `false` になる。
- `I4`: OS 既定出力デバイスが `kAudioDevicePropertyMute` に非対応かつ `SystemAudio` 入力が 0 個の場合、`OsMuteTapFallbackGuard.active` は `false` のままになり、`last_error` に `Some(...)` が設定される。
- `I5`: `OsMuteTapFallbackGuard.active == true` のとき、トップバーの `os-output-mute-toggle` はラベル `"OS Mute (Tap)"` かつアクティブ状態 `true` で描画され、`status.running == true` かつ他エラーがない場合は `DEGRADED` を表示しない。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| ハードウェアミュート対応デバイスで `OS Mute` を押す | ハードウェアミュートが切り替わり、`os_mute_tap_fallback.active == false` | `I1` |
| ハードウェアミュート非対応デバイスで `SystemAudio`（`mute_system_output: false`）が 1 つある状態で `OS Mute` を押す | `mute_system_output` が `true` になり、`previous_states` に `(cid, false)` が保存され、`last_error` は `None` | `I2, I5` |
| フォールバック適用前に既に `mute_system_output == true` だった `SystemAudio` を含み、`OS Mute` でフォールバック後に再度 `OS Mute` を押す | そのチャネルの `mute_system_output` が `true` のまま保たれ、元が `false` だったチャネルのみ `false` に戻る | `I2, I3` |
| ハードウェアミュート非対応デバイスで `SystemAudio` が 0 個の状態で `OS Mute` を押す | `os_mute_tap_fallback.active == false` のまま、`last_error` に案内メッセージが設定される | `I4` |
| フォールバック中に `restore_os_output_mute_on_exit` を呼ぶ | `previous_states` へ復元され、`os_mute_tap_fallback.active == false` になる | `I3` |

## 受けいれ条件

- `A1`: モックの非対応 `OsOutputMuteBackend` と `SystemAudio` 入力を含むエンジン構成で `toggle_os_output_mute` を 2 回呼び出すと、1 回目で `mute_system_output` が `true` かつ `last_error` が `None` になり、2 回目でフォールバック前の状態へ復元されることを自動テストで確認する。
- `A2`: フォールバック有効中に `restore_os_output_mute_on_exit` を呼ぶと、すべての `SystemAudio` 入力の `mute_system_output` がフォールバック前の状態へ復元されることを自動テストで確認する。
- `A3`: `SystemAudio` 入力が存在しない構成で非対応バックエンドに対して `toggle_os_output_mute` を呼ぶと、フォールバックが有効にならず `last_error` が設定されることを自動テストで確認する。
- `A4`: `os-output-mute-toggle` の表示ラベルとアクティブ状態が、フォールバック有効時に `"OS Mute (Tap)"` かつ `DEGRADED` 非表示となることを自動テストで確認する。

## テスト設計

すべての受けいれ条件は、`cargo test` でスキップなし（`#[ignore]` なし）の自動テストとして実装する。
テスト関数名は `adr0135_i<番号>_<内容>` および `adr0135_a<番号>_<内容>` の形式に従う。

- `adr0135_a1_i1_i2_i3_os_mute_fallback_toggles_and_restores_mute_os_direct`: ハードウェアミュート非対応バックエンドで `toggle_os_output_mute` を往復させたときに `SystemAudio` の `mute_system_output` が有効化および復元され、`last_error` が `None` のまま保たれること、および対応バックエンドではフォールバックが発動しないことを検証する。
- `adr0135_a2_i3_os_mute_fallback_restores_on_clean_exit`: フォールバック有効状態で `restore_os_output_mute_on_exit` を実行したときに、変更前が `false` のチャネルは `false` へ戻り、変更前から `true` だったチャネルは `true` のまま保たれることを検証する。
- `adr0135_a3_i4_os_mute_fallback_without_system_audio_sets_error`: `SystemAudio` 入力が存在しない構成で非対応バックエンドの `toggle_os_output_mute` を呼んだときに `os_mute_tap_fallback.active == false` かつ `last_error.is_some()` となることを検証する。
- `adr0135_a4_i5_top_bar_shows_tap_label_without_degraded`: フォールバック有効時のトップバー描画状態で `os-output-mute-toggle` が `"OS Mute (Tap)"` を表示し、ステータス行が `DEGRADED` にならないことを検証する。

## トレードオフ

`OS Mute` 押下時に `Mute OS Direct` へ自動フォールバックする方式では、対象となる音声は `voxid` が `SystemAudio` タップ経由で受け取る音声に限られる。
しかし、ハードウェアミュートを持たない純粋な USB DAC で利用者が `voxid` 経由のミックス音を聴く構成では、`SystemAudio` の直接出力を止めることが二重再生の防止という `OS Mute` の目的と一致する。

また、フォールバックは `bridge.config().inputs` の `mute_system_output` を一時的に書き換えるため、起動中かつクリーン終了前まではインスペクタ上の `Mute OS Direct` 表示も連動して有効になる。
これを別フラグで隠蔽せず既存の `set_system_audio_mute_direct` を再利用することで、Process Tap の再オープンやエラー報告の経路を [ADR 0132](0132-os-output-mute-and-system-audio-tap-mute.md) と統一でき、クラッシュ時も `coreaudiod` によるタップ破棄で OS 音声が戻らない事故を防げる。

## 参考文献

- [ADR 0132: OS 既定出力ミュートと System Audio タップ直接出力ミュート](0132-os-output-mute-and-system-audio-tap-mute.md)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs)
