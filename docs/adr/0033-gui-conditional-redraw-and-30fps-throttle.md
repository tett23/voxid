# ADR 0033: GUI の条件付き再描画と 30 fps スロットリング

Status: superseded-pending [{"part":"実装すること / 3.","by":["docs/adr/0228-engine-io-pump-on-its-own-timer.md"],"kind":"replace"},{"part":"不変条件 / I3","by":["docs/adr/0228-engine-io-pump-on-its-own-timer.md"],"kind":"replace"}]

## 文脈

macOS 上で `voxid-gui`（PID `17142`）に対して `sample` プロファイリングを実施したところ、アイドル状態にもかかわらず CPU 使用率が 82.7% に達していた。全 321 サンプルのうち 299 サンプル（93%）が `DisplayLinkTarget::display_link_fired -> Window::draw -> AnyElement::paint` に集中していた。

この高負荷の原因は、`VoxidApp::new_with_config` が起動する `16 ms`（60 fps）間隔のバックグラウンドタイマーにある。現在の実装では、新しい波形データやメーター変化がないアイドル時、無音時、あるいは波形表示がフリーズ（`frozen`）されている間も、毎ティック無条件に `cx.notify()` を呼び出してウィンドウ全体の再描画を発生させている。

IPC ポーリングおよび設定のデバウンス保存の応答性を損なうことなくアイドル時の不要な再描画を排除するため、タイマー間隔を 30 fps 相当へ緩和し、状態変化があるティックのみ `cx.notify()` を発行する条件付き再描画を導入する。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装を調査し、以下の事実を確認した。

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp::new_with_config`（281〜297 行目）は、`cx.background_executor().timer(Duration::from_millis(16)).await` のループ内で `app.tick_waveform()` と `app.tick_loading()` を呼び出し、その直後に戻り値を確認せず無条件で `cx.notify()` を実行している。
- 同ファイルの `tick_waveform(&mut self)`（683〜728 行目）は戻り値を持たず（`()`）、`bridge.poll_ipc()`、`bridge.flush_debounced_save()`、`bridge.drain_waveform_buckets(...)`、および `self.state.drain_waveform_ring(&mut self.consumer)` を実行する。`RuntimeTarget::BrowserDemo` の場合はシミュレーション波形を常に生成する。
- 同ファイルの `tick_loading(&mut self)`（463〜474 行目）も戻り値を持たず（`()`）、アセットスキャン・外部アセットインポートのポーリングと、`self.state.loading_tracker.is_spinner_visible(now_ms)` が `true` のときの `advance_frame()` を実行する。`wasm` ビルドでは `self.loading_tick_ms` を `16` ずつ加算している。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs) の `UiState`（366 行目、736 行目）は `pub frozen: bool` を保持し、`drain_waveform_ring` は `frozen == true` のとき表示用波形データを更新しない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（1757 行目、1989 行目）では録音経過時間表示に `format_recording_elapsed(status.recording_elapsed_ms)` を使用しており、表示は秒単位（`elapsed_ms / 1000`）で更新される。

## 実装すること

本 ADR では、以下 3 点を実装する。

### 1. バックグラウンド UI ポーリング間隔の 33 ms（約 30 fps）への変更

`VoxidApp::new_with_config` のバックグラウンドタイマー間隔を `Duration::from_millis(16)`（60 fps）から `Duration::from_millis(33)`（約 30 fps）へ変更する。あわせて `tick_loading` 内の `wasm` 用経過時間加算（`loading_tick_ms`）も `33` ms に揃える。

### 2. 条件付き再描画（`dirty: bool` 判定）の導入

`tick_waveform(&mut self) -> bool` および `tick_loading(&mut self) -> bool` が状態更新の有無を表す `bool`（`dirty`）を返すように変更する。タイマーループ内では、以下のいずれかが成り立つ場合に限り `cx.notify()` を呼び出す。

- `tick_waveform()` が `true` を返した（新規の波形またはメーターバケットが到着し、かつ `!self.state.frozen` である、または `BrowserDemo` モードで `!self.state.frozen` のシミュレーションフレームを生成した）。
- `tick_loading()` が `true` を返した（`loading_tracker.is_spinner_visible(now_ms)` が `true` でありアニメーションフレームが進んだ、またはアセットスキャン・インポートにより表示状態が変化した）。
- 録音中の経過時間表示の秒数（`recording_elapsed_ms / 1000`）が前回のティックから変化した。

### 3. IPC ポーリングおよびデバウンス保存の毎ティック継続

`cx.notify()` をスキップするアイドルティックであっても、`tick_waveform()` 冒頭の `bridge.poll_ipc()` および `bridge.flush_debounced_save()` は毎ティック必ず実行する。これにより、再描画を抑制している間もデーモンからの IPC イベント受信と設定ファイルのデバウンス保存の遅延を増やさない。

## 実装しないこと

- バックグラウンドタイマー自体の停止や完全なイベント駆動化（IPC ポーリングおよびデバウンス保存のフラッシュを 33 ms 周期で維持するため）。
- オーディオエンジン側（`voxid` クレート）の波形リングバッファ生成レートの変更。
- `Window::draw` や `AnyElement::paint` 内部の個別要素キャッシュの導入。

## 型とデータ構造

[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp` のメソッドシグネチャおよび状態管理を以下のように変更する。

```rust
fn tick_waveform(&mut self) -> bool
pub(crate) fn tick_loading(&mut self) -> bool
```

`VoxidApp` に録音経過秒数の前回値（例: `last_recording_elapsed_sec: Option<u64>`）を保持し、タイマーティックごとに現在の `recording_elapsed_ms / 1000` と比較して秒単位の変化を検出する。

## 不変条件

- `I1`: バックグラウンド UI ポーリングタイマーの間隔は `33 ms` であり、波形・メーター更新、ローディングアニメーション進行、録音経過秒数変化のいずれもないティックでは `cx.notify()` を呼び出さない。
- `I2`: `tick_waveform()` は `self.state.frozen == true` のとき、または新規の波形・メーターバケットが到着していないアイドル状態のとき `false` を返し、`!self.state.frozen` かつ新規バケットを処理したときのみ `true` を返す。
- `I3`: `cx.notify()` がスキップされるアイドルティックであっても、`tick_waveform()` 内の `bridge.poll_ipc()` および `bridge.flush_debounced_save()` は毎ティック実行される。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| アイドル状態（新規バケットなし、ローディング非表示、録音秒数変化なし）の 33 ms ティック | `tick_waveform()` と `tick_loading()` が `false` を返し、`cx.notify()` は呼ばれない | `I1, I2` |
| `self.state.frozen == true` で新規波形バケットが到着したティック | リングは排出されるが `tick_waveform()` は `false` を返し、`cx.notify()` は呼ばれない | `I2` |
| `self.state.frozen == false` で新規波形バケットが到着したティック | `tick_waveform()` が `true` を返し、`cx.notify()` が呼ばれる | `I1, I2` |
| `loading_tracker.is_spinner_visible(now_ms) == true` のティック | `tick_loading()` が `true` を返し、`cx.notify()` が呼ばれる | `I1` |
| 録音中で `recording_elapsed_ms / 1000` が前回値から増加したティック | 録音秒数変化が `true` となり、`cx.notify()` が呼ばれる | `I1` |
| アイドル状態のティック（`bridge` が `Some`） | `tick_waveform()` は `false` を返すが、`poll_ipc()` と `flush_debounced_save()` は実行される | `I3` |

## 受けいれ条件

- `A1` (`adr0033_a1_idle_tick_waveform_returns_false_and_skips_redraw`): アイドル状態および `self.state.frozen == true` の状態で `tick_waveform()` が `false` を返し、再描画（`cx.notify()`）をトリガーしないことが検証される。
- `A2` (`adr0033_a2_active_waveform_buckets_return_true_when_unfrozen`): `!self.state.frozen` かつ新規波形バケットが到着したときに `tick_waveform()` が `true` を返し、再描画がトリガーされることが検証される。
- `A3` (`adr0033_a3_ipc_and_debounced_save_run_even_when_notify_skipped`): `tick_waveform()` が `false` を返すアイドルティックでも `poll_ipc()` と `flush_debounced_save()` が実行され、また `tick_loading()` がスピナー表示中に `true` を返すことが検証される。

## テスト設計

- `adr0033_i2_a1_idle_and_frozen_tick_waveform_returns_false`: バケット未到着のアイドル状態および `frozen == true` の状態で `tick_waveform()` が `false` を返すことを検証する（`I2`, `A1`）。
- `adr0033_i2_a2_unfrozen_active_buckets_tick_waveform_returns_true`: `frozen == false` かつ新規波形バケットが投入された状態で `tick_waveform()` が `true` を返すことを検証する（`I2`, `A2`）。
- `adr0033_i1_i3_a3_ipc_save_and_loading_or_recording_dirty_flag`: アイドルティックでも `poll_ipc()` と `flush_debounced_save()` が呼び出されること、および `tick_loading()` のスピナー有効時・録音秒数変化時に `dirty` 判定が `true` になることを検証する（`I1`, `I3`, `A3`）。

## トレードオフ

タイマー間隔を 16 ms から 33 ms に引き上げることで、波形表示およびローディングスピナーの最大フレームレートは 60 fps から約 30 fps に低下する。しかし、オーディオメーターや波形監視の視認性において 30 fps は十分滑らかであり、アイドル時の不要な再描画スキップとあわせて CPU 負荷を大幅に削減できる利点が上回る。

また、イベント駆動へ完全に移行せず 33 ms のタイマーポーリングを残すことで、IPC とデバウンス保存の定期実行を既存の単純な構造のまま維持できる一方、プロセスは 33 ms ごとに軽量なチェックのため起床する。

## 参考文献

- なし（`sample` プロファイリング結果および `crates/voxid-gui/src/app.rs` の実コード調査に基づく）
