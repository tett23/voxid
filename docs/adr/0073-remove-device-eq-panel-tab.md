# ADR 0073: 下部 EQ パネルからの Device EQ タブ削除と Master EQ 専用化

Status: superseded [{"part":"非表示レガシーデバイス EQ の検出バッジとワンクリック解除 UI","by":["docs/adr/0159-surface-active-legacy-device-eq-indicator.md"],"kind":"supplement"}]

## 文脈

[ADR 0040](0040-device-and-master-eq-panel-and-denoiser.md) で導入されたメイン画面下部の EQ パネルは、`Device EQ`（`EqTargetTab::SelectedDevice`）と `Master EQ`（`EqTargetTab::Master`）をタブで切り替える設計になっている。
このパネルでは、左サイドバーで選択中の入出力デバイス用パラメトリック EQ と全体出力用のマスター EQ を単一の UI で切り替えながら編集できる。

しかし、このタブ切替はノードエディタ上の個別 EQ 編集と役割が重複し、誤編集の原因になっている。
個別チャンネルや処理経路ごとの音質補正は、すでにノードエディタ上の `Equalizer` ノード（[ADR 0037](0037-node-editor-dsp-parameter-controls-and-processing.md)）で配置とパラメータ編集を行える。
それにもかかわらず、下部 EQ パネルは既定タブが `EqTargetTab::SelectedDevice` であるため、利用者がどのチャンネルを選択しているかによって編集対象が暗黙に変わり、全体出力を補正するつもりで個別デバイスの設定を書き換えてしまう問題がある。

そこで本 ADR では、下部 EQ パネルから `Device EQ` タブとデバイス別 EQ 編集 UI を削除し、下部 EQ パネルを常に `Master EQ` の表示および編集へ専用化する。
あわせて、既存の `config.toml` に残る `device.eq` フィールドおよび DSP エンジンの互換維持方針と、既存テストおよび `ADR 0068` との整合方針を定める。

## 調査した事項

`.worktrees/adr-proposals`（`2e37d03`）、`main`（`e37050a`）、および `feat/adr-0068`（`286089b`）の各ブランチを調査し、以下の事実を確かめた。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（`2e37d03`）は `EqTargetTab`（58〜62 行目）を定義し、`VoxidApp::eq_target_tab`（490 行目）を 757 行目で `EqTargetTab::SelectedDevice` に初期化している。`set_eq_target_tab`（6581〜6584 行目）、`resolved_eq_target`（6586〜6594 行目）、`active_eq_config`（6598〜6611 行目）、および `apply_active_eq_config`（6614〜6629 行目）が、選択チャンネルの `inputs[i].eq` または `outputs[i].eq` と `master_eq` の分岐を担っている。
- 同ファイル（`2e37d03`）の `render_eq_panel`（6700〜7056 行目）は、ヘッダ行（6705〜6753 行目）に `"Device EQ: {name}"` または `"Master EQ"` の見出しラベルと、`eq-tab-device`（`"Device EQ"`）および `eq-tab-master`（`"Master EQ"`）の `pill_button` を描画している。`main`（`e37050a`）でも同じ構造を維持しており、`render_eq_panel`（7110〜7163 行目）に同じ 2 つのタブボタンが存在する。
- 同ファイル（`2e37d03`）の `update_active_eq_band`、`toggle_active_eq_bypass`、`add_active_eq_band`、および `remove_active_eq_band`（6632〜6686 行目）は、いずれも `active_eq_config` と `apply_active_eq_config` だけを介して読み書きを行っている。
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)（`2e37d03`）は、`VoxidConfig::master_eq`（47〜48 行目）、`InputDevice::eq`（736〜737 行目）、および `OutputDevice::eq`（754〜755 行目）に `#[serde(default, skip_serializing_if = "ParametricEqConfig::is_default")]` を付与しており、`VoxidConfig::normalized`（1415〜1436 行目）で 3 箇所すべての `ParametricEqConfig` を正規化している。
- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs)（558〜606 行目）、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)（887 行目、988〜989 行目、1319〜1346 行目）、および [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)（855〜857 行目、1177〜1195 行目、1255〜1257 行目、1535〜1540 行目）は、入力デバイス EQ、出力バス EQ、およびマスター EQ の 3 段すべてを保持して処理している。
- [crates/voxid-gui/src/node_editor.rs](../../crates/voxid-gui/src/node_editor.rs)（`2e37d03`、2084〜2133 行目）は、ノードエディタ上の `GraphNodeKind::Equalizer` に対して `low_gain_db`、`mid_gain_db`、および `high_gain_db` のクランプとカード上の要約表示を備えている。
- [crates/voxid-gui/tests/adr0040_gui_eq_panel.rs](../../crates/voxid-gui/tests/adr0040_gui_eq_panel.rs)（`2e37d03`、55〜157 行目）は、`EqTargetTab` と `set_eq_target_tab` を用いて `inputs[0].eq` と `master_eq` の切替を検証している。また、`main`（`e37050a`）にある `crates/voxid-gui/tests/adr0057_gui_eq_controls.rs` も `EqTargetTab::SelectedDevice` と `inputs[0].eq` を参照して `ADR 0057` の操作メソッドを検証している。
- [crates/voxid/tests/adr0040_eq_and_denoiser.rs](../../crates/voxid/tests/adr0040_eq_and_denoiser.rs)（`2e37d03`、83〜276 行目）は、`InputDevice::eq`、`OutputDevice::eq`、`VoxidConfig::master_eq`、`CompiledAudioGraph`、および `AudioEngineRuntime::set_input_eq` / `set_bus_eq` / `set_master_eq` を検証している。
- `feat/adr-0068`（`286089b`）の `docs/adr/0068-eq-panel-frequency-axis-labels.md` および `crates/voxid-gui/tests/adr0068_eq_freq_axis.rs` は、`render_eq_panel` の `eq-curve-box` 外側下段へ `eq-freq-axis` を追加し、`paint_eq_curve_canvas` が `EQ_FREQ_AXIS_TICKS` と `eq_freq_to_norm_x` を参照して `window.paint_quad` のみで描画する構成である。

## 実装すること

### 1. 下部 EQ パネルからの `Device EQ` タブ削除と Master EQ 専用化

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) から `EqTargetTab`、`VoxidApp::eq_target_tab`、`VoxidApp::set_eq_target_tab`、および `VoxidApp::resolved_eq_target` を削除する。
あわせて `render_eq_panel` のヘッダ行から `eq-tab-device`（`"Device EQ"`）および `eq-tab-master`（`"Master EQ"`）のタブボタンを取り除き、ヘッダの見出しラベルを `"Master EQ"` 固定とする。

データ読み書きは `active_eq_config` が常に `self.config_snapshot().master_eq` を返し、`apply_active_eq_config` が常に `bridge.set_master_eq(norm_eq)` を呼び出す形へ統一する。
[ADR 0072](0072-immediate-config-save-on-edit.md) の連続ドラッグ時ライブ更新が適用された場合も、同様に `set_master_eq_live` のみを呼び出す。
これにより、左サイドバーで入力または出力チャンネルを選択しても下部 EQ パネルの編集対象は変わらなくなり、個別チャンネルや処理経路の EQ はノードエディタ上の `GraphNodeKind::Equalizer` ノードで編集する役割分担となる。

### 2. `config.toml` と DSP エンジンの後方互換性維持

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `InputDevice::eq` と `OutputDevice::eq`、`VoxidConfig::normalized` による正規化、ならびに `AudioEngineRuntime`、`AudioGraph`、`CompiledAudioGraph`、および `GuiEngineBridge` の `set_input_eq` / `set_bus_eq` 経路は削除せずに維持する。
既存の `config.toml` に `[[inputs]]` や `[[outputs]]` の `eq` フィールド（`device.eq`）が含まれていても、デシリアライズおよび `validate` でエラーにせず、設定済みのデバイス別 EQ は DSP エンジン側で引き続きそのまま処理する。

設定を保存する際は既存の `skip_serializing_if = "ParametricEqConfig::is_default"` により、既定状態（`bypass == false` かつ `bands.is_empty()`）のデバイス別 EQ は TOML に出力されない。
そのため、下部 EQ パネルから新規にデバイス別 EQ が増えることはなく、過去バージョンで作成された設定ファイルの後方互換性だけを安全に保てる。

### 3. 既存の EQ パネル拡張と `ADR 0068` の維持

下部 EQ パネルの Master EQ 専用化後も、[ADR 0057](0057-eq-steep-hpf-lpf-slope-and-direct-controls.md) の直接タイプ選択とスロープ切替と周波数プリセットおよび HPF / LPF カーブドラッグ、[ADR 0060](0060-draggable-main-pane-height-splitters.md) の `eq-height-divider` による高さ調整、ならびに [ADR 0072](0072-immediate-config-save-on-edit.md) の即時保存は Master EQ パネル上でそのまま動作させる。
これらの機能はいずれも `active_eq_config` と `apply_active_eq_config` またはパネル外側コンテナに依存しており、タブ状態の削除と競合しない。

さらに、`ADR 0068`（`feat/adr-0068`）が定める横軸対数周波数目盛り線（`EQ_FREQ_AXIS_TICKS`）、`eq-curve-box` 外側下段の `eq-freq-axis` ラベル帯（`plan_eq_freq_axis_labels`）、`eq_freq_to_norm_x`、`eq_norm_x_to_freq`、および `eq_curve_bounds` の座標系も Master EQ パネルにそのまま維持する。
ヘッダ行のタブボタン削除は `eq-curve-box` と `eq-freq-axis` のレイアウト構造や対数周波数変換に影響を与えないため、目盛り表示とハンドルのドラッグ判定は変更前と同一に保たれる。

### 4. 既存テストおよび関連文書の更新

[crates/voxid-gui/tests/adr0040_gui_eq_panel.rs](../../crates/voxid-gui/tests/adr0040_gui_eq_panel.rs) からは `EqTargetTab` のインポートおよび `set_eq_target_tab` 呼び出しを削除し、`paint_quad` 描画確認、`sample_eq_curve_columns` 確認、Master EQ の更新確認、およびノードグラフ操作確認（`ADR 0040` の残余仕様）へ更新する。
あわせて、`main` ブランチにある `crates/voxid-gui/tests/adr0057_gui_eq_controls.rs` からも `EqTargetTab` インポートと `set_eq_target_tab(EqTargetTab::SelectedDevice)` 呼び出しを取り除き、検証対象のアサーションを `inputs[0].eq` から `master_eq` へ書き換える。

一方で、[crates/voxid/tests/adr0040_eq_and_denoiser.rs](../../crates/voxid/tests/adr0040_eq_and_denoiser.rs) は `config.toml` と DSP エンジンのデバイス段およびマスター段 EQ 互換性を検証するテストとしてそのまま維持する。
また、本 ADR の採択時には [ADR 0040](0040-device-and-master-eq-panel-and-denoiser.md) のステータス行へ下部 EQ パネルのタブ切替に関する一部置換を記録し、実装完了時に [docs/specifications.md](../../docs/specifications.md) および [docs/roadmap.md](../../docs/roadmap.md) の記述を実態に合わせて更新する。

## 実装しないこと

- `VoxidConfig` の `InputDevice::eq` と `OutputDevice::eq` の削除、および既存 `config.toml` からの自動移行や破棄（読み込み互換性と DSP エンジン互換性を保つため）。
- `AudioEngineRuntime`、`AudioGraph`、`CompiledAudioGraph`、および `GuiEngineBridge` からの `set_input_eq` と `set_bus_eq` および関連 `EngineCommand` の削除。
- ノードエディタの `GraphNodeKind::Equalizer` 自体の 8 バンドパラメトリック EQ 化や、個別ノード用の独立カーブパネルの新設（別 ADR で扱う範囲であるため）。
- [ADR 0057](0057-eq-steep-hpf-lpf-slope-and-direct-controls.md) のフィルタ操作仕様や `ADR 0068` の横軸対数周波数ラベル仕様の変更。

## 型とデータ構造

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs) の `VoxidConfig`、`InputDevice`、`OutputDevice`、および `ParametricEqConfig` は変更しない。
[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) ではタブ状態を表す型とメソッドを削除し、Master EQ のみを扱う形へ単純化する。

```rust
// 削除する型とフィールドおよびメソッド:
// - pub enum EqTargetTab
// - VoxidApp::eq_target_tab
// - VoxidApp::set_eq_target_tab
// - VoxidApp::resolved_eq_target

impl VoxidApp {
    /// Returns the [`ParametricEqConfig`] for the Master EQ panel.
    #[must_use]
    pub fn active_eq_config(&self) -> ParametricEqConfig {
        self.config_snapshot().master_eq
    }

    /// Applies an updated [`ParametricEqConfig`] to Master EQ and the engine.
    pub fn apply_active_eq_config(&mut self, eq: ParametricEqConfig) {
        let norm_eq = eq.normalized();
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.set_master_eq(norm_eq)
        {
            self.last_error = Some(err.to_string());
        }
    }
}
```

## 不変条件

- `I1`: `VoxidApp` の下部 EQ パネル（`render_eq_panel`、`active_eq_config`、`apply_active_eq_config`、および関連バンド操作メソッド）は、`self.state.selected_target` の状態にかかわらず常に `VoxidConfig::master_eq` のみを参照および更新し、`InputDevice::eq` と `OutputDevice::eq` を変更せず、UI に `eq-tab-device` と `eq-tab-master` を持たない。
- `I2`: `InputDevice::eq` または `OutputDevice::eq` を含む既存の `config.toml` は `VoxidConfig::from_toml_str` および `validate` でエラーなく読み込まれ、`CompiledAudioGraph` と `AudioEngineRuntime` のデバイス段 EQ 処理および `VoxidConfig::master_eq` 処理が従来どおり動作する。
- `I3`: `render_eq_panel` は `eq-curve-box` の `window.paint_quad` 描画を維持し、`ADR 0068` 統合後は `eq-curve-box` 外側下段の `eq-freq-axis` と `eq_curve_bounds` の座標系を崩さずに Master EQ パネルとして描画する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 入力または出力チャンネルを選択した状態で、下部 EQ パネルのバンド追加、有効化、パラメータ変更、またはバイパス切替を実行する | `VoxidConfig::master_eq` のみが更新され、選択中デバイスの `inputs[].eq` と `outputs[].eq` は変化しない | `I1` |
| チャンネル選択を別デバイスへ切り替え、または未選択（`None`）にする | 下部 EQ パネルの表示値と編集対象は引き続き `VoxidConfig::master_eq` のままであり、ヘッダ見出しは `"Master EQ"` を保つ | `I1` |
| `inputs[].eq` と `outputs[].eq` に非空のバンド設定を持つ既存の `config.toml` を読み込み、`validate`、TOML 往復、および `CompiledAudioGraph::process_block` を実行する | エラーなく読み込まれ、デバイス段 EQ と `master_eq` の設定値および音声処理結果が維持される | `I2` |
| `device.eq` を持たない `config.toml` を読み込み、GUI で `master_eq` のみを編集して保存する | `inputs[].eq` と `outputs[].eq` は既定値のまま出力が省略され、`master_eq` のみが保存される | `I1, I2` |
| Master EQ パネルでカーブ描画、バンドドラッグ、または狭幅リサイズ（`ADR 0068` 統合時）を行う | `window.paint_quad` のみで曲線とハンドルが描画され、`eq-freq-axis` が `eq_curve_bounds` のドラッグ判定と干渉しない | `I3` |

## 受けいれ条件

- `A1` (`adr0073_a1_bottom_eq_panel_edits_master_eq_only`): `crates/voxid-gui/src/app.rs` に `EqTargetTab`、`eq-tab-device`、および `eq-tab-master` が存在せず、チャンネル選択の有無にかかわらず下部 EQ パネルの操作が常に `VoxidConfig::master_eq` のみを更新し `inputs[].eq` と `outputs[].eq` を変更しないことをテストで確認できる。
- `A2` (`adr0073_a2_legacy_device_eq_config_and_dsp_compat_preserved`): 既存の `device.eq` を含む `config.toml` がエラーなく読み込まれて `validate` と TOML 往復を通り、`AudioEngineRuntime` と `CompiledAudioGraph` が入力、出力、およびマスター各段の EQ を壊さず処理できることをテストで確認できる。
- `A3` (`adr0073_a3_master_eq_panel_preserves_curve_and_freq_axis`): Master EQ パネルが `paint_eq_curve_canvas`（`window.paint_quad` のみ）および `ADR 0068` 統合後の `eq-freq-axis` と `eq_curve_bounds` を維持し、更新後の `adr0040_gui_eq_panel.rs`、`adr0057_gui_eq_controls.rs`、および統合時は `adr0068_eq_freq_axis.rs` を含むテスト群が全件通過することを確認できる。

## テスト設計

新規の結合テストを `crates/voxid-gui/tests/adr0073_master_only_eq_panel.rs` に作成し、あわせて既存の GUI EQ 関連テストを更新する。

- `adr0073_i1_a1_bottom_eq_panel_has_no_device_tab_and_targets_master_only`: `include_str!("../src/app.rs")` で `render_eq_panel` に `"eq-tab-device"` と `"eq-tab-master"` が含まれず、`EqTargetTab` が存在しないことを検証する。さらに `gpui::TestAppContext` 上で入力チャンネルおよび出力チャンネルを選択した状態で `update_active_eq_band`、`toggle_active_eq_bypass`、`add_active_eq_band`、および `remove_active_eq_band` を実行し、`config_snapshot().master_eq` のみが更新されて `inputs[0].eq` と `outputs[0].eq` が変化しないことを検証する（`I1`, `A1`）。
- `adr0073_i2_a2_legacy_device_eq_config_loads_and_stays_isolated_from_panel`: 非空の `inputs[0].eq` および `outputs[0].eq` を記述した既存の `config.toml` 文字列を読み込んで `validate()` を通し、`VoxidApp` 上で選択チャンネルを切り替えて Master EQ のバンドを変更した後も、`inputs[0].eq` と `outputs[0].eq` のバンド値が維持されることを検証する（`I2`, `A2`）。
- `crates/voxid-gui/tests/adr0040_gui_eq_panel.rs` の更新: `EqTargetTab` インポートと `set_eq_target_tab` 呼び出しを削除し、`paint_eq_curve_canvas` の `window.paint_quad` 確認、`sample_eq_curve_columns` 確認、Master EQ 更新確認、およびノードグラフ操作確認（ノード追加、移動、バイパス）へ整理する（`I1`, `I3`, `A1`, `A3`）。
- `crates/voxid-gui/tests/adr0057_gui_eq_controls.rs`（`main` ブランチ由来）の更新: `EqTargetTab` インポートと `set_eq_target_tab(EqTargetTab::SelectedDevice)` を削除し、`set_active_eq_band_type`、`set_active_eq_band_slope`、および `set_active_eq_band_freq` のアサーション先を `inputs[0].eq` から `master_eq` へ変更する（`I1`, `A3`）。
- `crates/voxid/tests/adr0040_eq_and_denoiser.rs` および `crates/voxid-gui/tests/adr0068_eq_freq_axis.rs`（`feat/adr-0068` 由来）の維持: 双方とも変更せずに維持し、DSP エンジンのデバイス段およびマスター段 EQ 処理と、`ADR 0068` 統合後の横軸対数周波数目盛りおよび `eq_curve_bounds` 維持が全件通過することを検証する（`I2`, `I3`, `A2`, `A3`）。
- 手動確認（`A3`）: 実機 GUI を起動し、左サイドバーで入力または出力デバイスを選択しても下部 EQ パネルの見出しが `"Master EQ"` 固定でタブボタンが表示されないこと、EQ 操作が全体出力へ反映されること、横軸対数周波数目盛り（`ADR 0068`）とスロープおよび直接操作 UI（`ADR 0057`）が機能すること、ならびにノードエディタ上の `Equalizer` ノードで個別経路の EQ を編集できることを確認する。

## トレードオフ

下部 EQ パネルを `Master EQ` 専用とすることで、左サイドバーで選択した入出力デバイスに対して 8 バンドのパラメトリック EQ を直接 GUI から編集する経路はなくなる。
しかし、個別経路のイコライジングはノードエディタ上の `Equalizer` ノードで管理するという責務分離が明確になり、選択チャンネルに連動して意図せず `device.eq` を書き換えてしまう誤操作をなくせる利点が上回る。

また、`InputDevice::eq` と `OutputDevice::eq` および DSP エンジン側の処理を残すことで、設定スキーマやエンジン内部に GUI から新規編集されない経路が存続する。
それでも、既存の `config.toml` が読み込みエラーになる破壊的変更や、音声処理パイプラインおよび既存テストへの不要な改修を避けられるため、後方互換性の維持を優先する。

## 参考文献

- [ADR 0037: ノードエディタの DSP パラメータ制御とリアルタイム DSP 処理](0037-node-editor-dsp-parameter-controls-and-processing.md)
- [ADR 0040: デバイス別・マスターパラメトリック EQ パネルとノイズ抑制・パイプライン管理](0040-device-and-master-eq-panel-and-denoiser.md)
- [ADR 0057: EQ の急峻な HPF/LPF スロープ対応および直接操作 UI の導入](0057-eq-steep-hpf-lpf-slope-and-direct-controls.md)
- [ADR 0060: メインペイン・EQ パネル・下部 BGM/SE デッキの高さドラッグ調整スプリッタ](0060-draggable-main-pane-height-splitters.md)
- [ADR 0072: 編集操作ごとの即時設定保存とドラッグ確定時の永続化](0072-immediate-config-save-on-edit.md)
- `docs/adr/0068-eq-panel-frequency-axis-labels.md`（`feat/adr-0068` ブランチ `286089b`）
