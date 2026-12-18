# ADR 0132: OS 既定出力ミュートと System Audio タップ直接出力ミュート

Status: accepted

## 文脈

`voxid` でシステム音声やブラウザ音声を取り込んでミックスおよびエフェクト処理を行う際、OS 側の既定出力デバイスからも元の音声が同時に再生されると二重再生（エコーや位相干渉）が発生する。
これを防ぐには、OS の既定出力デバイス自体を GUI から即座にミュートする操作と、`SystemAudio` キャプチャ時に OS スピーカーへの直接出力だけを抑止する設定の 2 つが必要である。

現状の `voxid` は、`voxid` 自身のミキサー内ミュート（入力チャネル、グループ、バス）のみを提供しており、OS 既定出力デバイスのミュート状態や CoreAudio Process Tap の `CATapMuted` 動作を制御する手段を持たない。
そのため、利用者は macOS のシステム設定やメニューバーから手動で OS 音量を消音する必要があり、アプリ終了時のミュート戻し忘れも起きやすい。

本 ADR では、GUI トップバーへの `OS Mute` トグル追加、クリーン終了時の OS ミュート状態復元、および `SystemAudio` 入力インスペクタへの `Mute OS Direct` オプション追加の仕様を定める。

## 調査した事項

`.worktrees/adr-proposals` の現行コードを調査し、以下の事実を確認した。

- **CoreAudio プロパティ設定と既定デバイス解決**: [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L139-L146) に `AudioObjectSetPropertyData` の FFI 宣言があり、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L355-L375) の `set_default_device_id_for_selector` で `AudioObjectSetPropertyData` を呼び出している。また、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L489-L492) の `default_device_uid` および [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L735) の `resolve_audio_object_id` が OS 既定出力デバイス（`K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE` = `'dOut'`）の `AudioObjectID` を解決できる。一方で、`kAudioDevicePropertyMute`（`'mute'`）の読み書きを行う関数は存在しない。
- **System Audio の Process Tap 構成**: [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2005-L2028) の `MacOsProcessTapStream::open_system_audio` は `open_tap` を呼び出し、[crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs#L2130-L2177) で `CATapDescription` を `initStereoGlobalTapButExcludeProcesses:` で初期化して `AudioHardwareCreateProcessTap` に渡している。現状では `CATapDescription` の `muteBehavior`（`CATapMuted`）を設定していないため、タップした音声が OS 既定出力へそのまま流れ続ける。また、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L776-L780) の `open_macos_capture_stream` は `InputDevice` の設定を受け取るが、`open_system_audio` へミュート設定を渡す引数を持たない。
- **設定モデル**: [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1202-L1228) の `InputDevice` には `mute: bool`（ミキサー内のチャネルミュート）があるが、`SystemAudio` キャプチャ時に OS への直接出力をミュートするフィールドは存在しない。
- **GUI トップバーとインスペクタおよび終了処理**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5074-L5242) の `render_top_bar` は `master-bypass` や `howling-guard-mode` などの `pill_button` を配置している。[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L7862-L8060) の `render_inspector` は `InputSourceKind::LoopAudio` や `OneShotAudio` などの種別に応じた固有コントロールを描画しているが、`InputSourceKind::SystemAudio` 固有のコントロールは持たない。終了処理は [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1447-L1450) の `cx.on_app_quit` と [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L10891-L10896) の `Drop for VoxidApp` が `GuiEngineBridge::shutdown` を呼び出す構成になっている。

## 実装すること

### 1. GUI トップバーの OS 既定出力ミュート制御 (`os-output-mute-toggle`)

`crates/voxid-gui/src/app.rs` の `render_top_bar` に `os-output-mute-toggle` ID を持つ `pill_button`（ラベルは `OS Mute` または `OS Mute: ON`）を追加する。
ボタン押下時は、現在の OS 既定出力デバイスに対して `kAudioDevicePropertyMute`（`u32::from_be_bytes(*b"mute")`）をトグルする。

macOS の CoreAudio 実装（`crates/voxid/src/io_macos.rs`）では、`AudioObjectID` に対して `K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT`（`'outp'`）の `K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN`（`0`）を優先して `kAudioDevicePropertyMute` の設定可否と現在値を取得および設定し、出力スコープで非対応の場合のみ `K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL`（`'glob'`）へフォールバックする。
この操作は OS 既定出力デバイスのハードウェアまたはシステム側ミュートのみを変更し、`voxid` 自身の `Monitor Out` デバイスや仮想デバイスのミキサー設定を変更しない（ただし、利用者が OS 既定出力と同じ物理デバイスを `Monitor Out` に選んでミュートした場合は物理出力が消音されるため、その旨を明示する）。

`kAudioDevicePropertyMute` が設定不可のデバイス（ミュートプロパティを持たない仮想デバイスや集約デバイスなど）または macOS 以外のプラットフォームで操作された場合は、パニックせず明確なエラーステータス（`last_error` 等へのメッセージ表示）を返す。

### 2. クリーン終了時の OS 出力ミュート状態復元ガード

`voxid` が `os-output-mute-toggle` によって OS 既定出力デバイスをミュートしたとき、変更前の `(device_uid, previous_muted)` と `voxid_applied_mute: bool` を復元ガード状態として保持する。
アプリがクリーン終了するとき（`cx.on_app_quit` および `Drop for VoxidApp` から呼ばれる終了経路）、`voxid_applied_mute == true` の場合のみ保存した `device_uid` を再解決し、OS 既定出力のミュート状態を `previous_muted`（通常は `false`）へ復元する。

利用者が起動前から OS 側をミュートしていた場合や、起動後にトグルで手動解除して `voxid_applied_mute == false` になった場合は、終了時に OS ミュート状態を変更しない。
終了時にデバイスが取り外されていた場合や設定に失敗した場合は、終了処理を中断せずエラーログのみを記録して完了する。

### 3. System Audio キャプチャの直接出力ミュート (`mute_system_output` / `Mute OS Direct`)

`InputDevice`（`crates/voxid/src/config.rs`）に `mute_system_output: bool`（既定値 `false`）を追加し、後方互換性のために `#[serde(default, skip_serializing_if = "is_false")]` を付与する。
`render_inspector`（`crates/voxid-gui/src/app.rs`）において、選択チャネルの `source_kind` が `InputSourceKind::SystemAudio` のときに `Mute OS Direct` トグル（`insp-sys-mute-direct`）を表示し、設定変更時に構造再適用またはタップ再オープンへ反映する。

`MacOsProcessTapStream::open_system_audio`（`crates/voxid/src/io_macos.rs`）および `open_macos_capture_stream`（`crates/voxid/src/io.rs`）は `mute_system_output: bool` を受け取る。
`mute_system_output == true` のとき、`open_tap_in_pool` 内で `CATapDescription` に対して `setMuteBehavior:` セレクタで `CATapMuted`（値 `1`、`NSInteger`）を設定する。

`CATapDescription` が `setMuteBehavior:` に応答しない macOS バージョンまたは環境で `mute_system_output == true` が指定された場合は、サイレントに無視せず `EngineError` または明確な警告ステータスを返し、利用者が二重再生の原因を把握できるようにする。

## 実装しないこと

- 特定アプリケーション個別タップ（`InputSourceKind::Application`）に対する `CATapMuted` の UI 露出。
- `config.toml` への OS 既定出力ミュート状態の永続化（OS ミュートはセッション内の一時操作とし、アプリ再起動をまたいで強制ミュートしない）。
- macOS 以外の OS（Windows WASAPI や Linux PipeWire）向けの本機能ネイティブドライバ実装（今回は未対応プラットフォームとして明確なエラーを返すのみとする）。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1202-L1228) の `InputDevice` に `mute_system_output` を追加する。

```rust
pub struct InputDevice {
    // 既存フィールドは変更しない
    #[serde(default, skip_serializing_if = "is_false")]
    pub mute_system_output: bool,
}
```

`crates/voxid/src/io_macos.rs` に OS 既定出力ミュートのプロパティ操作と復元ガード用の型を追加する。

```rust
/// CoreAudio `kAudioDevicePropertyMute` (`'mute'`) のスコープ解決と読み書きを抽象化するトレイト。
pub trait OsOutputMuteBackend {
    fn default_output_uid(&self) -> Option<String>;
    fn is_mute_settable(&self, device_uid: &str) -> bool;
    fn get_mute(&self, device_uid: &str) -> Result<bool, String>;
    fn set_mute(&self, device_uid: &str, muted: bool) -> Result<(), String>;
}

/// アプリが OS 既定出力をミュートした場合のみクリーン終了時に元の状態へ戻すガード。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OsOutputMuteGuard {
    pub device_uid: Option<String>,
    pub previous_muted: bool,
    pub voxid_applied_mute: bool,
}

/// CoreAudio `CATapMuteBehavior` の定数表現。
#[repr(isize)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaTapMuteBehavior {
    Unmuted = 0,
    Muted = 1,
}
```

`crates/voxid-gui/src/app.rs` の GUI 状態に `os_output_muted: bool`、`os_output_mute_guard: OsOutputMuteGuard`、および `os_output_mute_supported: bool` を追加する。

## 不変条件

- `I1`: `os-output-mute-toggle` の操作により `voxid` が OS 既定出力をミュートしたときのみ `OsOutputMuteGuard.voxid_applied_mute` が `true` となり、クリーン終了時に `set_mute(device_uid, previous_muted)` がちょうど 1 回呼ばれて `voxid_applied_mute` が `false` に戻る。
- `I2`: `kAudioDevicePropertyMute` の設定時は `ScopeOutput` を優先し、出力スコープで設定不可の場合のみ `ScopeGlobal` を試行し、いずれも設定不可または非 macOS の場合は `Err` を返して `voxid_applied_mute` を `false` のまま保つ。
- `I3`: `os-output-mute-toggle` は `voxid` 内部の `Monitor Out` デバイス選択、`AudioGraph` 内のバスミュート、および仮想出力チャネルの `mute` 状態を変更しない。
- `I4`: `InputDevice` の `mute_system_output` は旧形式の `config.toml`（キー欠落時）からデシリアライズすると常に `false` になり、`InputSourceKind::SystemAudio` で `true` のときのみ `CATapDescription` へ `CaTapMuteBehavior::Muted`（`1`）を適用する。
- `I5`: `mute_system_output == true` かつ `CATapDescription` が `setMuteBehavior:` に対応しない環境では、サイレントに成功扱いせず明確なエラーまたは警告を返す。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 未ミュートの OS 既定出力を `os-output-mute-toggle` でミュートして終了する | `set_mute(uid, true)` 後、終了時に `set_mute(uid, false)` が呼ばれる | `I1` |
| 起動前から OS がミュート済み、または `voxid` でミュート後に手動解除して終了する | 終了時に `set_mute` を呼ばない | `I1` |
| `ScopeOutput` 非対応かつ `ScopeGlobal` 対応デバイスでミュートする | `ScopeOutput` 試行後に `ScopeGlobal` で設定成功する | `I2` |
| ミュート非対応デバイスまたは非 macOS で `os-output-mute-toggle` を押す | `Err` を返しステータス表示を更新し、`voxid_applied_mute` は `false` | `I2, I3` |
| `mute_system_output` キーを持たない旧 `config.toml` を読み込む | `mute_system_output == false` でデシリアライズされる | `I4` |
| `SystemAudio` で `mute_system_output == true` にし、`setMuteBehavior:` 非対応環境で開く | 明確なエラーを返し、`Unmuted` のまま無言で成功しない | `I4, I5` |

## 受けいれ条件

- `A1`: GUI トップバーに `os-output-mute-toggle` が描画され、トグル操作でモックの `OsOutputMuteBackend` 状態が切り替わり、非対応デバイスではエラー状態が報告されることを自動テストで確認する。
- `A2`: `OsOutputMuteGuard` が `voxid` によるミュート時のみクリーン終了時に元のミュート状態を復元し、すでにミュート済みだった場合や手動解除後は復元を走らせないことを自動テストで確認する。
- `A3`: CoreAudio プロパティディスパッチのモックテストで、`kAudioDevicePropertyMute`（`'mute'`）に対して `ScopeOutput` 優先と `ScopeGlobal` フォールバック、および非設定可能時のエラー返却を検証する。
- `A4`: `InputDevice.mute_system_output` の設定シリアライズ後方互換性、`SystemAudio` インスペクタの `Mute OS Direct` トグル、および `CATapMuted`（`1`）設定ディスパッチ（非対応時のエラー報告を含む）をスキップなしの自動テストで確認する。

## テスト設計

すべての受けいれ条件は、`cargo test` でスキップなし（`#[ignore]` なし）の自動テストとして実装する。
テスト関数名は `adr0132_i<番号>_<内容>` および `adr0132_a<番号>_<内容>` の形式に従う。

- `adr0132_a1_top_bar_os_mute_toggle_and_unsupported_error`: モック `OsOutputMuteBackend` を用いて `os-output-mute-toggle` の状態遷移と、非対応デバイス操作時のエラーメッセージ表示を検証する。
- `adr0132_a2_i1_os_mute_guard_restores_on_clean_exit`: `voxid` がミュートして終了した場合に元の状態へ復元されること、および事前ミュート済みや手動解除後の終了では `set_mute` が呼ばれないことを検証する。
- `adr0132_a3_i2_coreaudio_mute_property_scope_fallback`: モックのプロパティディスパッチを用いて `'mute'` セレクタに対する `ScopeOutput` 優先、`ScopeGlobal` フォールバック、および非設定可能時のエラー返却を検証する。
- `adr0132_a4_i4_i5_system_audio_mute_direct_config_and_tap_dispatch`: `mute_system_output` 欠落 TOML の後方互換デシリアライズ、GUI インスペクタでのトグル反映、ならびに `CaTapMuteBehavior::Muted` ディスパッチおよび `setMuteBehavior:` 非対応時のエラー返却を検証する。

## トレードオフ

OS 既定出力デバイスの `kAudioDevicePropertyMute` を変更する方式は、物理デバイスにミュート制御がある環境では非常に低遅延かつ確実だが、仮想オーディオドライバや一部の USB DAC などミュートプロパティを公開しないデバイスでは設定できない。
そのため、非対応デバイスでは無理にシステム音量を 0 に書き換えず、明確なエラーを返して `SystemAudio` 側の `Mute OS Direct` または出力ゲイン操作へ誘導する方針とした。

また、`CATapDescription` の `muteBehavior`（`CATapMuted`）は macOS 14.2 以降の CoreAudio Process Tap API に依存するため、旧バージョンや一部ドライバ環境では利用できない場合がある。
しかし、`InputDevice.mute_system_output` を既定 `false` のオプトインとし、非対応時はエラーを明示することで既存の `SystemAudio` キャプチャの互換性を損なわずに二重再生を解消できる。

## 参考文献

- [crates/voxid/src/io_macos.rs](../../crates/voxid/src/io_macos.rs)
- [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs)
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
