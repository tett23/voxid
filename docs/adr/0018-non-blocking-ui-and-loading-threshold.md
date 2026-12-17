# ADR 0018: 非ブロッキング UI 原則と 500 ms ローディング表示しきい値

Status: accepted-pending

## 文脈

`voxid` は [ADR 0016](0016-ui-empty-state-design-principle.md) で「表示対象がないときは必ず Empty State を表示する」というデザイン原則を定めた。
しかし、処理中にどの条件で UI の操作を固めてよいかと、待機中にどのタイミングでローディングアニメーションを出すかの原則はまだ定まっていない。

そのため、読み込みやデバイススキャン、状態同期のようなバックグラウンド処理で画面全体をロックすると、利用者は他のペインの閲覧や操作のキャンセルを行えなくなる。
一方で、チャンネルやグループの削除、プリセットの上書き、特権を伴うドライバ導入のような操作では、誤操作を防ぐために利用者の同意を確実に取る必要がある。
さらに、数ミリ秒から数百ミリ秒で終わる短い処理のたびにローディングアニメーションを表示すると、画面がちらついて操作感を損ねる。

したがって、本 ADR は「操作を固めるのはユーザーの同意を確実に取るときだけにする」という非ブロッキング原則と、「500 ms 以上読み込みにかかるときだけローディングアニメーションを出す」というしきい値をデザイン原則として定める。
あわせて、`voxid::ui_state` と `voxid-gui` における状態型、不変条件、および 16 ms フレーム tick による更新仕様を確定する。

## 調査した事項

現在の設計文書と GUI 実装を `.worktrees/adr-proposals` で調査し、以下の事実を確認した。

- [docs/mockups/README.md](../mockups/README.md)（変更前の 17 行目から 26 行目）の「デザイン原則」節には Empty State の原則のみが記載されており、非ブロッキング原則とローディング表示しきい値の記述は存在しなかった。
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs)（218 行目から 234 行目）の `VoxidShellState` はペイン状態や波形履歴を保持するが、モーダル同意要求を表す型、全体ロックの理由を限定する型、および非同期処理の経過時間としきい値を管理する型を持たない。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の `VoxidApp::new_with_config`（169 行目から 183 行目）は、`Duration::from_millis(16)` ごとに `app.tick_waveform()` と `cx.notify()` を呼び出す定期 tick ループを備えている。
- 同ファイルの `handle_install_or_update_driver`（295 行目から 322 行目）、`handle_request_microphone_access`（324 行目から 332 行目）、および `handle_request_system_audio_access`（334 行目から 342 行目）は、現状では同期的に `bridge` を呼び出しており、処理の経過時間を計測して 500 ms 以上でローディングアニメーションを出す仕組みを持たない。
- 同ファイルの `remove_channel`（703 行目から 723 行目）および `remove_group`（755 行目から 779 行目）は、確認プロンプトを表示せずに即時削除を実行する。
- 同ファイルの `VoxidApp::render`（2866 行目から 2895 行目）には、モーダル確認オーバーレイおよび非ブロッキングなローディング表示領域がまだ存在しない。
- [ADR 0014](0014-gui-driver-install-and-permission-actions.md)（54 行目から 69 行目）は `osascript` を用いた特権ドライバ導入を定めており、OS の認証ダイアログ自体をアプリ側が閉じることはできないが、GUI 側での事前確認や周辺処理の待機表示とは区別して扱う必要がある。

## 実装すること

本 ADR では、デザイン原則の明文化と状態管理、および GUI 描画の仕組みを以下の 4 点に分けて実装する。

### 1. デザイン原則の明文化

[docs/mockups/README.md](../mockups/README.md) の「デザイン原則」節に、非ブロッキング原則と 500 ms ローディング表示しきい値の二つを追記する。
操作を固める（モーダルや全体ロックで入力を遮断する）のは、削除、上書き、特権付与、権限付与など「利用者の同意を確実に取る必要があるとき」だけに限定する。
読み込み、デバイススキャン、ファイルデコード、状態同期などのバックグラウンド処理では、他の UI 操作（画面切り替え、選択、編集、キャンセル）をブロックしない。

読み込みまたは待機が 500 ms 以上かかる場合にのみ、回転スピナーまたはパルスインジケータによるローディングアニメーションを表示する。
500 ms 未満で完了する操作では、画面のちらつきを防ぐためにローディングアニメーションを表示しない。

### 2. 型によるブロッキング用途の限定 (`UiBlockingReason` と `ConsentPromptState`)

読み込み処理で誤って画面全体をロックする実装を防ぐため、UI の入力遮断理由を表す列挙型 `UiBlockingReason` を定義する。
`UiBlockingReason` には `UserConsentRequired` バリアントのみを設け、読み込みや待機を表すバリアントを定義しないことで、同意取得以外の目的でモーダルロックを行えないように型レベルで制限する。

削除、上書き、特権付与などの確認が必要な操作が要求されたときは、`VoxidShellState`（または GUI 状態）に `ConsentPromptState` を設定する。
`ConsentPromptState` が `Some` である間だけ、モーダルオーバーレイを描画して背景の操作を遮断し、利用者が「確定」または「キャンセル」を選ぶまで待機する。
利用者が確定を選択して実際のバックグラウンド処理へ移行した時点で `ConsentPromptState` を `None` に戻し、以降は非ブロッキングな実行状態として扱う。

### 3. 500 ms しきい値付きローディング追跡 (`LoadingTracker` と `PendingOperation`)

バックグラウンド処理の待機時間を追跡するため、定数 `LOADING_THRESHOLD_MS: u64 = 500` と、状態構造体 `LoadingTracker` および `PendingOperation` を `crates/voxid/src/ui_state/` に追加する。
処理を開始するときは `LoadingTracker::start(label, now_ms, cancellable)` を呼び、一意な操作 ID（`OperationId`）と開始時刻 `started_at_ms` を記録する。

`LoadingTracker::is_spinner_visible(now_ms)` は、アクティブな操作のうち経過時間 `now_ms.saturating_sub(op.started_at_ms)` が 500 ms 以上であるものが 1 件以上存在するときに `true` を返す。
アクティブな操作が 0 件のとき、またはすべてのアクティブな操作の経過時間が 500 ms 未満のときは `false` を返す。
処理が完了、失敗、またはキャンセルされたときは `LoadingTracker::finish(id)` で該当操作を直ちに除去し、残余の操作に 500 ms 以上経過したものがなければローディング表示を自動消去する。

### 4. GPUI 16 ms tick によるアニメーション更新と非ブロッキング描画

`crates/voxid-gui/src/app.rs` の 16 ms 定期 tick ループ内で、起動からの経過ミリ秒 `now_ms` を取得してローディング更新メソッド（`tick_loading`）を呼び出す。
`LoadingTracker::is_spinner_visible(now_ms)` が `true` のあいだは `LoadingTracker::advance_frame()` でアニメーション位相を進め、`cx.notify()` により再描画を促す。

ローディングアニメーションは上部バーのステータス領域または該当ペインの非ブロッキングなインジケータ領域に描画する。
描画領域は入力イベントを奪う全画面オーバーレイにはせず、利用者が他のペインの切り替え、チャンネル選択、パラメータ編集、またはキャンセルボタンの押下を継続できる構成にする。

## 実装しないこと

本 ADR では、デザイン原則と非ブロッキング状態管理、および 500 ms しきい値によるローディング表示基盤のみを定める。
以下の項目は本 ADR の対象外とする。

- 進捗率（パーセント値）の推定や確定値プログレスバーの描画は実装しない。
- OS ネイティブの認証ダイアログ（[ADR 0014](0014-gui-driver-install-and-permission-actions.md) の `osascript` や macOS TCC ダイアログ）の内部 UI やモーダル挙動の変更は実装しない。
- 個別の非同期エンジン I/O やファイルデコード処理のバックグラウンドスレッド化そのものは、各機能の ADR または実装課題で順次対応し、本 ADR ではそれらを接続するための状態管理と表示原則を確定する。

## 型とデータ構造

`crates/voxid/src/ui_state/mod.rs`（または `ui_state` 配下のサブモジュール）に追加する型とメソッドを以下に定義する。

```rust
/// ローディングアニメーションを表示するまでの経過時間しきい値（ミリ秒）。
pub const LOADING_THRESHOLD_MS: u64 = 500;

/// 進行中操作を一意に識別する ID。
pub type OperationId = u64;

/// UI の操作をモーダルで固めることが許可される唯一の理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiBlockingReason {
    /// 削除、上書き、特権や権限の付与など、利用者の同意を確実に取る必要がある。
    UserConsentRequired,
}

/// 同意確認モーダルが扱う操作の種別。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsentAction {
    DeleteChannel {
        channel_id: ChannelId,
        name: String,
    },
    DeleteGroup {
        group_id: GroupId,
        name: String,
    },
    OverwritePreset {
        name: String,
    },
    PrivilegedDriverInstall,
    RequestPermission {
        target: String,
    },
}

/// ユーザー同意確認モーダルの状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentPromptState {
    pub reason: UiBlockingReason,
    pub action: ConsentAction,
    pub title: String,
    pub message: String,
    pub confirm_label: String,
    pub cancel_label: String,
}

/// バックグラウンドで進行中の非ブロッキング操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingOperation {
    pub id: OperationId,
    pub label: String,
    pub started_at_ms: u64,
    pub cancellable: bool,
}

/// 500 ms しきい値でローディングアニメーションの表示可否を判定する追跡器。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadingTracker {
    next_id: OperationId,
    operations: Vec<PendingOperation>,
    animation_frame: u64,
}
```

あわせて、`LoadingTracker` に以下のメソッドを定義し、`VoxidShellState` に `pub consent_prompt: Option<ConsentPromptState>` と `pub loading_tracker: LoadingTracker` を追加する。

- `pub fn start(&mut self, label: impl Into<String>, now_ms: u64, cancellable: bool) -> OperationId`
- `pub fn finish(&mut self, id: OperationId) -> bool`
- `pub fn is_spinner_visible(&self, now_ms: u64) -> bool`
- `pub fn visible_operations(&self, now_ms: u64) -> Vec<&PendingOperation>`
- `pub fn active_count(&self) -> usize`
- `pub fn advance_frame(&mut self)`
- `pub fn animation_frame(&self) -> u64`

また、`VoxidShellState` に以下の判定メソッドを追加し、描画層がモーダルロックの理由を直接検査できるようにする。

- `pub fn blocking_reason(&self) -> Option<UiBlockingReason>`（`self.consent_prompt.as_ref().map(|p| p.reason)` を返す）

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `blocking_reason()` が `Some(reason)` を返すとき、`reason` は常に `UiBlockingReason::UserConsentRequired` であり、`loading_tracker.active_count() > 0` であっても `consent_prompt` が `None` であれば `blocking_reason()` は常に `None` を返す。
- `I2`: `loading_tracker.active_count() == 0` のとき、`is_spinner_visible(now_ms)` は任意の `now_ms` に対して常に `false` を返す。
- `I3`: すべての進行中操作について `now_ms.saturating_sub(op.started_at_ms) < 500` であるとき、`is_spinner_visible(now_ms)` は常に `false` を返す。
- `I4`: 進行中操作のうち少なくとも 1 件が `now_ms.saturating_sub(op.started_at_ms) >= 500` を満たすとき、`is_spinner_visible(now_ms)` は常に `true` を返す。
- `I5`: 500 ms 以上経過していた操作を `finish(id)` で除去した後に残余の操作がすべて 500 ms 未満または 0 件であれば、`is_spinner_visible(now_ms)` は直ちに `false` を返す。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `consent_prompt = None`、進行中操作 1 件（経過 1000 ms） | `blocking_reason()` が `None`、`is_spinner_visible` が `true` | `I1, I4` |
| `consent_prompt = Some(...)`（`DeleteChannel`） | `blocking_reason()` が `Some(UiBlockingReason::UserConsentRequired)` | `I1` |
| 進行中操作 0 件、`now_ms = 0` または `1000` | `is_spinner_visible(now_ms)` が `false` | `I2` |
| 進行中操作 1 件（`started_at_ms = 100`）、`now_ms = 100`（経過 0 ms） | `is_spinner_visible(100)` が `false` | `I3` |
| 進行中操作 1 件（`started_at_ms = 100`）、`now_ms = 599`（経過 499 ms） | `is_spinner_visible(599)` が `false` | `I3` |
| 進行中操作 1 件（`started_at_ms = 100`）、`now_ms = 600`（経過 500 ms） | `is_spinner_visible(600)` が `true` | `I4` |
| 進行中操作 1 件（`started_at_ms = 100`）、`now_ms = 1100`（経過 1000 ms） | `is_spinner_visible(1100)` が `true` | `I4` |
| 並行操作 2 件（経過 600 ms と 100 ms）から 600 ms 側を `finish` | 残り 100 ms 側のみになり `is_spinner_visible` が `false` | `I3, I5` |
| 並行操作 2 件（経過 700 ms と 550 ms）から 700 ms 側を `finish` | 残り 550 ms 側がしきい値以上のため `is_spinner_visible` は `true` | `I4` |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: [docs/mockups/README.md](../mockups/README.md) のデザイン原則節に「非ブロッキング操作と同意取得」および「500 ms 以上の待機でのローディング表示」が明記されていること。
- `A2`: チャンネル削除やグループ削除などの同意が必要な操作では `ConsentPromptState` による確認モーダルが表示され、確定またはキャンセルまで背景操作を遮断する一方、読み込みやスキャンなどのバックグラウンド処理中はペイン切り替え、選択、編集がブロックされないこと。
- `A3`: 500 ms 未満で完了するバックグラウンド処理ではローディングアニメーションが表示されず、500 ms 以上かかる処理でのみローディングアニメーションが表示され、完了またはキャンセル時に自動で消去されること。
- `A4`: `voxid-gui` の 16 ms フレーム tick に連動してローディングアニメーションのフレームが進み、待機中にウィンドウの描画や他の UI 操作が固まらないことをネイティブウィンドウで確認できること。

## テスト設計

不変条件 `I1` から `I5` および受けいれ条件 `A2` から `A3` のロジックは、`crates/voxid/src/ui_state/mod.rs`（または `loading.rs`）の単体テストとして実装し、GPUI ウィンドウを起動せずに検証する。
テスト関数名は ADR 番号と不変条件または受けいれ条件の番号を接頭辞に持つ形式とする。

- `adr0018_i1_blocking_reason_only_allows_user_consent`: 進行中操作が存在しても `consent_prompt` が `None` なら `blocking_reason()` が `None` であり、`consent_prompt` 設定時のみ `Some(UiBlockingReason::UserConsentRequired)` を返すことを検証する。
- `adr0018_i2_empty_tracker_never_shows_spinner`: 操作が 0 件の状態で `is_spinner_visible` が `false` を返すことを検証する。
- `adr0018_i3_a3_below_500ms_threshold_hides_spinner`: 経過 0 ms および 499 ms で `is_spinner_visible` が `false` となることを検証する。
- `adr0018_i4_a3_at_or_above_500ms_shows_spinner`: 経過 500 ms および 1000 ms で `is_spinner_visible` が `true` となり、`visible_operations` に該当操作が含まれることを検証する。
- `adr0018_i5_a3_finishing_long_operation_clears_spinner`: 複数並行タスクのうち 500 ms 以上経過したタスクを `finish` した際、残余タスクが 500 ms 未満なら即座に `false` へ戻り、別の 500 ms 以上タスクが残っていれば `true` を維持することを検証する。
- `adr0018_a2_consent_prompt_lifecycle_on_delete`: `ConsentAction::DeleteChannel` 確認状態から確定またはキャンセル後に `consent_prompt` が `None` へ戻ることを検証する。

受けいれ条件 `A4` の視覚的確認は、実装後にネイティブウィンドウ（`cargo run -p voxid-gui`）を起動し、500 ms 未満の操作でスピナーが出ないこと、500 ms 以上の模擬待機でスピナーが回転し他ペイン操作が可能であること、および完了後に消えることを手動で確かめる。

## トレードオフ

- **500 ms しきい値の採用**: 即時（0 ms）でスピナーを表示する方式は処理開始をすぐ伝えられるが、数フレームで終わる操作でも視覚的なちらつきが生じる。一方、1000 ms 以上待つ方式では利用者が反応なしと誤認しやすい。500 ms をしきい値とすることで、高速なローカル操作でのちらつきを抑えつつ、遅延を体感する場面では確実に待機状態を伝えられる。
- **`UiBlockingReason` による型レベル制限**: 単なる `is_modal_blocking: bool` を状態に持つ方式は簡潔だが、後続の開発者が読み込み処理でもフラグを立てて UI を固める恐れがある。`UserConsentRequired` のみを持つ列挙型で表現することで、同意取得以外の理由で操作を固める変更をコードレビューと型定義の両面で防げる。

## 参考文献

- [docs/mockups/README.md](../mockups/README.md)
- [ADR 0014: GUI からのワンクリックドライバ導入と macOS TCC 権限アクション](0014-gui-driver-install-and-permission-actions.md)
- [ADR 0016: UI のデザイン原則と Empty State の仕様](0016-ui-empty-state-design-principle.md)
