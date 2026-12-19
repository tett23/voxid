# ADR 0159: 非表示のレガシーデバイス別 EQ の可視化とワンクリック解除

Status: accepted {"depends":["docs/adr/0158-declarative-state-reconciler-architecture.md"]}

## 文脈

[ADR 0073](0073-remove-device-eq-panel-tab.md) は、下部 EQ パネルから `Device EQ` タブを削除して `Master EQ` 専用とする一方で、後方互換性のために `VoxidConfig` の `[[inputs]]` と `[[outputs]]` の `eq` フィールドおよび DSP エンジン側のデバイス別 EQ 処理を維持した。
これにより、過去のバージョンで作成された設定ファイルをエラーなく読み込み、既存の音質設定をそのまま再生できる。

しかし、この互換維持によって、画面上に一切表示されないまま音質と音量を変化させる設定が残り続ける問題が生じている。
`AudioGraph` の入力メータリングおよび波形タップ（`metering_tap.process_channel`）は `CompiledAudioGraph::process_block_pre_routed` より手前の `input.compiled_scratch` を参照しており、`input_eqs` の処理前信号を記録している。
そのため、有効かつ平坦でないレガシーのデバイス別 EQ（`[inputs.eq]` または `[outputs.eq]`）が設定ファイルに残っていると、入力波形は平坦に表示されるにもかかわらず出力音だけが減衰または変調し、利用者が原因を特定できない状態となる。

本 ADR では、[ADR 0073](0073-remove-device-eq-panel-tab.md) の `Master EQ` 専用化を維持したまま、有効なレガシーデバイス別 EQ の存在を UI 上の 3 箇所へ明示し、[ADR 0158](0158-declarative-state-reconciler-architecture.md) の宣言的状態管理を通じてワンクリックかつ Undo 可能に解除できる仕組みを定める。

## 調査した事項

`.worktrees/adr-proposals`（`9204998`）のコードを調査し、以下の事実を確認した。

- **レガシーデバイス別 EQ の保持と処理**:
  [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1255-L1256) の `InputDevice::eq` と [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L1276-L1277) の `OutputDevice::eq` は `ParametricEqConfig`（[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L360-L365)）を保持している。
  `CompiledAudioGraph`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1056-L1057)）は `input_eqs` と `output_eqs` を保持し、`process_block_pre_routed` 内で入力ノード処理時の `input_eqs`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1765-L1775)）と出力段の `output_eqs`（[crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs#L1864-L1866)）を実行する。
- **メータリングと `input_eqs` の順序**:
  [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L901-L929) の `AudioGraph` は、入力のゲインおよびパンを適用した信号を `input.compiled_scratch` へ書き込み、`CompiledAudioGraph::process_block_pre_routed` を呼んだ後に、同じ `inp.compiled_scratch` を `self.metering_tap.process_channel` へ渡している。
  したがって、入力の録音タップ（[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1702-L1706)）および波形表示には `input_eqs` の影響が含まれない。
- **UI の現状とライブ EQ コマンド**:
  [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L10492-L10510) の `render_eq_panel` はヘッダに `"Master EQ"` のみを表示しており、サイドバーの `render_channel_row`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L7687-L8020)）および `render_inspector`（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L8222-L8265)）にもデバイス別 EQ の状態を示す要素は存在しない。
  一方、エンジン側には `EngineCommand::SetInputEq` と `EngineCommand::SetBusEq`（[crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs#L252-L259)、[crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs#L1560-L1579)）が存在し、グラフ再コンパイルなしでデバイス別 EQ を更新できる。

## 実装すること

### 1. 下部 EQ パネルの `Master EQ` 専用化の維持

下部 EQ パネル（`render_eq_panel`）は [ADR 0073](0073-remove-device-eq-panel-tab.md) に従い `Master EQ` 専用として維持し、`Device EQ` タブやデバイス別 EQ のバンド編集 UI は復活させない。
これにより、個別チャンネルの新たな EQ 編集は引き続きノードエディタ上の `Equalizer` ノードに限定し、レガシー設定は警告表示と解除のみを提供する。

### 2. アクティブなレガシー EQ の判定関数 `has_active_legacy_eq`

`ParametricEqConfig` が実際に信号の周波数特性または音量を変化させる状態かを判定する純粋関数 `has_active_legacy_eq(eq: &ParametricEqConfig) -> bool` を定義する。
具体的には、`!eq.bypass` であり、かつ `eq.bands` の中に `b.enabled` が真であって `b.gain_db.abs() > 0.01` または `matches!(b.filter_type, EqFilterType::HighPass | EqFilterType::LowPass)` を満たすバンドが 1 つ以上存在する場合に `true` を返す。

この条件により、バイパス中の EQ、有効バンドがすべて 0.0 dB かつピーキングやシェルフのみで構成された平坦な EQ、およびバンドが空の既定設定では誤って警告を出さない。
逆に、ゲインが 0.0 dB のままでも帯域を削る `HighPass` または `LowPass` が有効であれば、信号に影響するため確実に検出する。

### 3. `desired_config` からの 3 箇所への UI 射影

`VoxidApp` は [ADR 0158](0158-declarative-state-reconciler-architecture.md) で定める `desired_config`（`VoxidConfig`）から `has_active_legacy_eq` を評価し、以下の 3 箇所へ警告表示と解除操作を射影する。

1. **サイドバーのチャンネル行バッジ（`sb-eq-badge-{cid}`）**:
   入力または出力チャンネルの `eq` で `has_active_legacy_eq` が `true` の場合、該当チャンネル行にバッジ要素 `sb-eq-badge-{cid}` を描画する。
2. **チャンネルインスペクタの警告行と解除ボタン（`insp-clear-device-eq`）**:
   選択中チャンネルの `eq` で `has_active_legacy_eq` が `true` の場合、`render_inspector` 内にレガシーデバイス EQ が有効である旨の警告行と、ワンクリックで解除できる `Clear EQ` ボタン（要素 ID `insp-clear-device-eq`）を描画する。
3. **`Master EQ` パネルヘッダの警告チップと解除ボタン（`eq-legacy-device-badge` / `eq-legacy-device-clear`）**:
   `desired_config.inputs` または `desired_config.outputs` のいずれか 1 つ以上で `has_active_legacy_eq` が `true` の場合、`render_eq_panel` のヘッダ行に警告チップ `eq-legacy-device-badge` とワンクリック解除ボタン `Clear`（要素 ID `eq-legacy-device-clear`）を描画する。

### 4. `StateAction` による Undo 可能なライブクリア

`insp-clear-device-eq` のクリック時は選択中チャンネル種別に応じて `StateAction::SetInputEq` または `StateAction::SetBusEq` に `ParametricEqConfig::default()` を渡して発火する。
`eq-legacy-device-clear` のクリック時は、`has_active_legacy_eq` が `true` であるすべての入力および出力チャンネルに対して `SetInputEq` または `SetBusEq`（引数 `ParametricEqConfig::default()`）を発火する。

これらのアクションは [ADR 0158](0158-declarative-state-reconciler-architecture.md) の `reduce` と `EngineReconciler::diff` を通り、`SwapCompiledGraph` を伴わない `ReconcilePlan::LiveCommands`（`EngineCommand::SetInputEq` および `EngineCommand::SetBusEq`）として適用される。
そのため、解除操作はクリックレスで即時反映され、利用者が誤って解除した場合も通常の Undo で直前の `desired_config` とエンジン状態を復元できる。

## 実装しないこと

- 下部 EQ パネルへの `Device EQ` タブ復活や、レガシー `[inputs.eq]` / `[outputs.eq]` のバンド単位の編集 UI の追加。
- 設定ファイル読み込み時のレガシーデバイス EQ の自動破棄、またはノードエディタ上の `Equalizer` ノードへの自動変換。
- 入力メータリングおよび波形タップ位置の `input_eqs` 適用後への変更（本 ADR は隠れた EQ 状態の可視化と解除に限定する）。

## 型とデータ構造

`crates/voxid/src/config.rs`（または `crates/voxid-gui` が参照する共通モジュール）に判定関数 `has_active_legacy_eq` を定義し、[ADR 0158](0158-declarative-state-reconciler-architecture.md) の `StateAction` にデバイス EQ 設定バリアントを追加する。

```rust
/// Returns `true` when a legacy device [`ParametricEqConfig`] actively alters audio.
#[must_use]
pub fn has_active_legacy_eq(eq: &ParametricEqConfig) -> bool {
    !eq.bypass
        && eq.bands.iter().any(|b| {
            b.enabled
                && (b.gain_db.abs() > 0.01
                    || matches!(b.filter_type, EqFilterType::HighPass | EqFilterType::LowPass))
        })
}
```

`StateAction`（[ADR 0158](0158-declarative-state-reconciler-architecture.md)）へ追加するバリアントは以下のとおりとする。

```rust
pub enum StateAction {
    // ... 既存バリアント（ADR 0158）
    SetInputEq { id: String, eq: ParametricEqConfig },
    SetBusEq { id: String, eq: ParametricEqConfig },
}
```

## 不変条件

- `I1`: `has_active_legacy_eq(eq)` は、`eq.bypass == true`、全バンドが `enabled == false`、または有効バンドが `Peaking`/`LowShelf`/`HighShelf` のみで `gain_db.abs() <= 0.01` の場合に `false` を返し、`!eq.bypass` かつ 1 つ以上の有効バンドが `gain_db.abs() > 0.01` または `HighPass`/`LowPass` である場合に `true` を返す。
- `I2`: `desired_config` 内のチャンネル `cid` に対して `has_active_legacy_eq(&eq) == true` であるときのみ、サイドバーに `sb-eq-badge-{cid}` が表示され、そのチャンネル選択時にインスペクタへ `insp-clear-device-eq` が表示され、いずれかの入出力チャンネルで `true` であるときのみ `Master EQ` ヘッダに `eq-legacy-device-badge` と `eq-legacy-device-clear` が表示される。
- `I3`: `insp-clear-device-eq` または `eq-legacy-device-clear` によるクリア操作後、対象チャンネルの `desired_config` 上の `eq` は `ParametricEqConfig::default()` となり、`EngineReconciler::diff` は `SwapCompiledGraph` を含まない `ReconcilePlan::LiveCommands`（`SetInputEq` / `SetBusEq`）のみを生成する。
- `I4`: クリア操作の直後に Undo を実行すると、クリア前の `ParametricEqConfig` が `desired_config` に復元され、UI インジケータが再表示されるとともに `EngineReconciler::diff` 経由でエンジン状態も復元される。
- `I5`: 下部 EQ パネルは [ADR 0073](0073-remove-device-eq-panel-tab.md) に従い `Master EQ` 専用を保ち、レガシーデバイス EQ の有無にかかわらず `eq-tab-device` および `eq-tab-master` を描画せず、パネル上の操作は `master_eq` のみを変更する。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `ParametricEqConfig::default()`、または `bypass: true` の非平坦 EQ、または `Peaking` 1 バンドで `gain_db: 0.01` の EQ | `has_active_legacy_eq` は `false` を返し、3 箇所の UI 要素はいずれも表示されない | `I1, I2` |
| `bypass: false` で `HighPass`（`gain_db: 0.0`, `enabled: true`）または `Peaking`（`gain_db: -0.02`, `enabled: true`）を 1 バンド持つ入力チャンネル | `has_active_legacy_eq` は `true` を返し、`sb-eq-badge-{cid}`、`insp-clear-device-eq`、`eq-legacy-device-badge`、および `eq-legacy-device-clear` が表示される | `I1, I2` |
| 入力チャンネル A と出力チャンネル B の双方に有効なレガシー EQ がある状態で、`insp-clear-device-eq`（A 選択中）を実行する | A の `eq` のみが `ParametricEqConfig::default()` になり、B の `eq` とインジケータおよび `eq-legacy-device-badge` は残り、`LiveCommands` のみが発行される | `I2, I3` |
| 複数チャンネルに有効なレガシー EQ がある状態で `eq-legacy-device-clear` を実行し、続けて Undo を実行する | クリア直後は全対象チャンネルの `eq` が既定値になり全バッジが消え、Undo 後は元の `eq` と全バッジが `SwapCompiledGraph` なしで復元される | `I2, I3, I4` |
| 有効なレガシー EQ を持つチャンネルを選択し、下部 EQ パネルでバンド編集またはバイパス操作を行う | `master_eq` のみが更新され、選択チャンネルのレガシー EQ は変化せず、`eq-tab-device` も存在しない | `I5` |

## 受けいれ条件

- `A1`: `has_active_legacy_eq` がバイパス状態、無効バンド、0.01 dB 境界値、および `HighPass`/`LowPass` の各境界ケースを正しく判定することを単体テストで確認できる。
- `A2`: `VoxidApp` の描画テストにおいて、`desired_config` の状態に応じて `sb-eq-badge-{cid}`、`insp-clear-device-eq`、`eq-legacy-device-badge`、および `eq-legacy-device-clear` の表示と非表示が正しく切り替わり、`eq-tab-device` が存在しないことを確認できる。
- `A3`: `insp-clear-device-eq` および `eq-legacy-device-clear` によるクリア操作が `StateAction::SetInputEq` / `SetBusEq` 経由で `EngineReconciler::diff` に `ReconcilePlan::LiveCommands`（`SwapCompiledGraph` なし）を生成させ、Undo/Redo で状態と UI 表示が一致して復元されることを結合テストで確認できる。
- `A4`: `cargo test` スイート全体がスキップなしで通過し、既存の [ADR 0073](0073-remove-device-eq-panel-tab.md) 関連テストとも競合しないことを確認できる。

## テスト設計

テスト関数名は `adr` スキルの命名規則に従い、`adr0159_i<番号>_<内容>` および `adr0159_a<番号>_<内容>` とする。
すべての自動テストは `#[ignore]` なしで実装する。

- `crates/voxid/tests/adr0159_legacy_device_eq_indicator.rs`（新規単体テスト）:
  - `adr0159_i1_a1_has_active_legacy_eq_boundary_cases`: 既定値、`bypass: true`、無効バンド、`|gain_db| == 0.01` と `0.02`、および `HighPass` / `LowPass`（`gain_db == 0.0`）に対する `has_active_legacy_eq` の戻り値を検証する。
  - `adr0159_i3_a3_reconciler_emits_live_commands_for_device_eq_clear`: `SetInputEq` および `SetBusEq` でデバイス EQ を `ParametricEqConfig::default()` へ戻す遷移に対し、`EngineReconciler::diff` が `ReconcilePlan::LiveCommands` を返し、`Structural`（`SwapCompiledGraph`）にならないことを検証する。
- `crates/voxid-gui/tests/adr0159_gui_legacy_eq_indicator.rs`（新規 GUI 結合テスト）:
  - `adr0159_i2_a2_ui_surfaces_legacy_eq_in_sidebar_inspector_and_master_header`: `gpui::TestAppContext` 上で `desired_config` に非平坦の入力および出力デバイス EQ を設定し、`sb-eq-badge-{cid}`、`insp-clear-device-eq`、`eq-legacy-device-badge`、および `eq-legacy-device-clear` の存在を検証する。
  - `adr0159_i3_i4_a3_clear_buttons_dispatch_live_actions_and_undo`: `insp-clear-device-eq`（単一チャンネル解除）と `eq-legacy-device-clear`（全デバイス解除）の実行後に `desired_config` とバッジ表示が更新され、Undo によって元の `ParametricEqConfig` とバッジ表示が復元されることを検証する。
  - `adr0159_i5_a2_a4_master_eq_panel_remains_master_only`: レガシーデバイス EQ が有効な状態でも下部 EQ パネルに `eq-tab-device` が存在せず、下部 EQ パネル操作が `master_eq` のみを変更することを検証する。

## トレードオフ

レガシーデバイス別 EQ を自動で削除またはノードグラフへ自動変換すれば、表示用 UI や解除ボタンを追加せずに済む。
しかし、自動削除は既存の `config.toml` を利用する環境で音質が予告なく変化する破壊的挙動となり、ノードへの自動変換も 8 バンドパラメトリック EQ と 3 バンド `Equalizer` ノードの仕様差から完全な等価変換が保証できない。

本設計では、非破壊のまま 3 箇所へ警告を射影して利用者に選択と Undo 可能なワンクリック解除を委ねることで、後方互換性と操作の安全性を両立する。
将来的にレガシーデバイス EQ を完全に廃止する段階では、本 ADR の警告 UI を移行案内へ置き換えるか削除すればよく、変更範囲は限定される。

## 参考文献

- [ADR 0073: 下部 EQ パネルからの Device EQ タブ削除と Master EQ 専用化](0073-remove-device-eq-panel-tab.md)
- [ADR 0158: 宣言的状態管理と Reconciler アーキテクチャへの移行](0158-declarative-state-reconciler-architecture.md)
- [crates/voxid/src/config.rs](../../crates/voxid/src/config.rs)
- [crates/voxid/src/engine/compiled_graph.rs](../../crates/voxid/src/engine/compiled_graph.rs)
- [crates/voxid/src/engine/graph.rs](../../crates/voxid/src/engine/graph.rs)
- [crates/voxid/src/engine/mod.rs](../../crates/voxid/src/engine/mod.rs)
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)
