# ADR 0020: 外部アプリケーションからのファイルドロップによるアセットコピー取り込み

Status: accepted-pending

## 文脈

[ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) により、BGM、効果音、および録音済み音声の 3 カテゴリを扱うアセット一覧モデルと、アセット一覧から Input 領域へのアプリ内ドラッグ＆ドロップ仕様が定まった。
しかし、現在の仕様では Finder などの外部アプリケーションからアセット一覧へファイルを直接ドロップして取り込む導線が定義されていない。

そのため、利用者が手元の音声ファイルをアセットライブラリへ加えるには、OS のファイルマネージャーでアセットディレクトリを開いて手動でコピーするか、絶対パスを手動登録する必要がある。
さらに、仮に外部ドロップを移動操作として実装すると、利用者の元ファイルが作業ディレクトリから失われる恐れがある。

したがって、本 ADR では外部アプリケーションからアセット一覧パネルおよびカテゴリ行へドロップされた音声ファイルを、元ファイルを移動または削除せずにコピーで取り込む仕様を定める。
あわせて、パストラバーサル防止、同名ファイルの連番回避、非対応項目のスキップ報告、および [ADR 0018](0018-non-blocking-ui-and-loading-threshold.md) に沿った非ブロッキングローディング表示の仕組みを確定する。

## 調査した事項

現在の `.worktrees/adr-proposals` における実装、既存 ADR、および依存クレート `gpui-0.3.0` を調査し、以下の事実を確認した。

- [ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) では、`AudioAssetCategory`（`Bgm`、`Sfx`、`Recorded`）と `AudioAssetDirsConfig`（既定値 `bgm = ["assets/bgm"]`、`sfx = ["assets/sfx"]`、`recorded = ["recordings"]`）を定め、`AudioAssetCatalog::scan` が拡張子 `.wav`（大文字と小文字を区別しない）を走査する仕様となっている。また、同 ADR の「実装しないこと」では OS の外部ファイルマネージャーへのドラッグアウトのみを除外しており、外部からのドロップ取り込みは未定義である。
- [ADR 0018](0018-non-blocking-ui-and-loading-threshold.md) および [crates/voxid/src/ui_state/loading.rs](../../crates/voxid/src/ui_state/loading.rs) には、`LOADING_THRESHOLD_MS = 500`、`LoadingTracker`、および `UiBlockingReason::UserConsentRequired` が実装されている。
- [crates/voxid/src/fs.rs](../../crates/voxid/src/fs.rs)（209 行目から 226 行目）には、`config.toml` の親ディレクトリを求める `base_dir` と、`..` や `/` を含む不正な ID を拒否する `entity_path` が実装されている。同モジュールは [crates/voxid/src/lib.rs](../../crates/voxid/src/lib.rs)（20 行目から 21 行目）により `#[cfg(feature = "fs")]` 配下に置かれており、WASM ビルドから分離されている。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs)（1472 行目から 1478 行目、および 1595 行目から 1601 行目）では、要素に対して `.drag_over::<T>(...)` と `.on_drop(cx.listener(...))` を設定するパターンが既に `DraggedChannel` で使われている。
- `.cargo/registry` 内の `gpui-0.3.0`（`src/interactive.rs` 715 行目から 722 行目）において、`gpui::ExternalPaths` は `pub struct ExternalPaths(pub SmallVec<[PathBuf; 2]>)` として定義され、`paths(&self) -> &[PathBuf]` メソッドを持つ。また、`src/window.rs`（6671 行目から 6706 行目）では `FileDropEvent::Entered` 時に `ExternalPaths` が `active_drag` へ格納され、`FileDropEvent::Submit` 時に `on_drop::<ExternalPaths>` リスナーへ配信されることを確認した。

## 実装すること

本 ADR では、非破壊コピー取り込み、安全性と衝突回避の検証、および GUI のドロップ導線の 3 点を実装する。

### 1. 非破壊コピー取り込み (`import_external_assets`)

外部アプリケーションからドロップされたファイル群を取り込むため、`crates/voxid/src/fs.rs`（`#[cfg(feature = "fs")]`）に `import_external_assets` 関数を追加する。
`import_external_assets` は、ドロップ元のファイルに対して移動や削除を一切行わず、`std::fs::copy` によって対象カテゴリのアセットディレクトリへ複製する。

コピー先のカテゴリは、ドロップ先の指定カテゴリ `target_category` で決定する。
カテゴリ行へ直接ドロップされた場合はその行のカテゴリを用い、アセット一覧パネル全体へドロップされた場合は現在表示中のカテゴリフィルタが `Some(cat)` であれば `cat` を、フィルタが `None`（`All` 表示）であれば既定の `AudioAssetCategory::Sfx` を用いる。

コピー先ディレクトリのパスは、`VoxidConfig::assets.asset_dirs` の対象カテゴリ配列における先頭要素を用い、配列が空の場合は [ADR 0019](0019-audio-asset-browser-and-drag-to-input.md) の既定ディレクトリ（`assets/bgm`、`assets/sfx`、`recordings`）を使う。
取得したディレクトリパスが相対パスである場合は、`config.toml` の親ディレクトリ（`base_dir(config_path)`）を基準として結合する。
コピー先ディレクトリがまだ存在しない場合は、`std::fs::create_dir_all` で親ディレクトリを含めて作成する。

### 2. 安全性、衝突回避、および入力検証

パストラバーサルや不正なパスによる意図しない書き込みを防ぐため、コピー先ファイル名は元パスの `file_name()` だけを用いて構成する。
元パスに親ディレクトリ参照（`..`）が含まれる場合、元パスが `file_name()` を持たない場合、または `file_name()` 文字列が空、`.`、`..`、`/`、もしくは `\` を含む場合、あるいは結合後のパスがコピー先ディレクトリの直下に収まらない場合は、その項目を `AssetImportSkipReason::InvalidFileName` としてスキップする。

既存ファイルの誤上書きを防ぐため、コピー先に同じファイル名が既に存在する場合は上書きしない。
代わりに、ファイル名の語幹 `stem` と拡張子 `ext` を分離し、`{stem}-1.{ext}`、`{stem}-2.{ext}` のようにまだ存在しない最小の正の整数を末尾へ付けた一意なファイル名を生成する。
連番付与時は元の拡張子文字列（`.wav` や `.WAV` など）をそのまま保持する。

多様なファイルが混在するドロップ操作でも有効なアセットを取り込めるよう、入力パスごとに種別と拡張子を検証する。
対象は通常ファイルかつ拡張子が `.wav`（大文字と小文字を区別しない）である項目だけとする。
ディレクトリ、存在しないパス、または `.wav` 以外の拡張子を持つファイルが含まれていた場合は、処理全体を中断せず該当項目だけを `SkippedAssetItem` として理由付きで記録し、残りの有効なファイルのみをコピーする。

### 3. GUI ドロップ導線と非ブロッキングフィードバック

`crates/voxid-gui/src/app.rs` のアセット一覧パネル全体（リスト領域および Empty State 領域）と各カテゴリ行に対して、`.drag_over::<gpui::ExternalPaths>(...)` と `.on_drop(...)` を設定する。
外部ファイルが要素上へドラッグされたときは、既存の `DraggedChannel` と同様に枠線と背景色をハイライト表示し、ドロップ可能であることを示す。

ドロップ確定時は、`ExternalPaths::paths()` を `Vec<PathBuf>` として受け取り、バックグラウンドスレッドで `import_external_assets` と `AudioAssetCatalog::scan` を順に実行する。
あわせて、[ADR 0018](0018-non-blocking-ui-and-loading-threshold.md) の `LoadingTracker::start` へ操作を登録し、大きなファイルのコピーやスキャンに 500 ms 以上かかった場合にのみ非ブロッキングのローディングインジケータを表示する。

バックグラウンド処理が完了したら、`LoadingTracker::finish` で操作を終了し、最新の `AudioAssetCatalog` を UI 状態へ反映する。
スキップされた項目が 1 件以上ある場合は、モーダルで操作を固めず、非ブロッキングなステータス通知領域にスキップ件数と理由を表示する。

## 実装しないこと

本 ADR のスコープを明確にするため、以下の項目は実装しない。

- 元ファイルの移動（Cut）やドロップ後の元ファイル削除オプションは実装しない。
- MP3、AAC、FLAC、Ogg Vorbis などの圧縮音声ファイルの変換取り込みやデコードは実装しない。
- ドロップされたディレクトリ配下の再帰的スキャンやディレクトリごとの一括取り込みは実装しない。
- アセット一覧から OS のファイルマネージャー（Finder など）へのドラッグアウト操作は実装しない。

## 型とデータ構造

`crates/voxid/src/fs.rs` に追加する外部アセット取り込み結果およびスキップ理由の型は次のとおりである。

```rust
/// 外部ドロップ取り込みでスキップされた項目の理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetImportSkipReason {
    NotFound,
    IsDirectory,
    UnsupportedExtension,
    InvalidFileName,
    CopyFailed(String),
}

/// コピーに成功した 1 件のアセット情報。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedAssetItem {
    pub source_path: PathBuf,
    pub dest_path: PathBuf,
    pub category: AudioAssetCategory,
    pub renamed_on_collision: bool,
}

/// 取り込みをスキップした 1 件の項目と理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedAssetItem {
    pub source_path: PathBuf,
    pub reason: AssetImportSkipReason,
}

/// 外部ファイルドロップ取り込みの集計結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssetImportReport {
    pub imported: Vec<ImportedAssetItem>,
    pub skipped: Vec<SkippedAssetItem>,
}
```

`crates/voxid/src/fs.rs` および `crates/voxid-gui/src/bridge.rs` に追加する公開関数のシグネチャは次のとおりである。

```rust
/// 外部ドロップされたパス群を対象カテゴリのアセットディレクトリへ非破壊コピーする。
pub fn import_external_assets(
    config_path: &Path,
    asset_dirs: &AudioAssetDirsConfig,
    category: AudioAssetCategory,
    source_paths: &[PathBuf],
) -> Result<AssetImportReport, FsError>;

/// UI の表示状態からドロップ先カテゴリを決定する。
pub fn resolve_external_drop_category(
    explicit_category: Option<AudioAssetCategory>,
    active_filter: Option<AudioAssetCategory>,
) -> AudioAssetCategory;
```

## 不変条件

本設計が常に満たすべき性質を以下に定める。

- `I1`: `import_external_assets` は、有効な `.wav` ファイルを対象カテゴリディレクトリへコピーした後も、すべてのドロップ元ファイルを削除または移動せず、元ファイルの存在と内容バイト列をコピー前のまま保持する。
- `I2`: `import_external_assets` は、コピー先ディレクトリに同名ファイルが既に存在する場合でも既存ファイルを上書きせず、`stem-1.ext`、`stem-2.ext` のように未使用の最小連番を付けたファイル名で保存し、`renamed_on_collision` を `true` に設定する。
- `I3`: `import_external_assets` は、元パスの `file_name()` のみを用いてコピー先パスを構成し、元パスに `..` コンポーネントが含まれる場合、`file_name()` がない場合、または `file_name()` に `/` や `\` などが含まれる不正なパスを `AssetImportSkipReason::InvalidFileName` として拒否してコピーしない。
- `I4`: `import_external_assets` は、複数パスの入力にディレクトリ、存在しないパス、または `.wav` 以外のファイルが混在する場合でも、該当項目だけを理由付きで `skipped` に記録し、残りの有効な `.wav` ファイルはすべて `imported` に取り込む。
- `I5`: 外部ファイルドロップによるコピーおよびスキャンをバックグラウンドで実行している間、`VoxidShellState::blocking_reason()` は常に `None` を返し、`LoadingTracker::is_spinner_visible(now_ms)` は経過時間 500 ms 未満で `false`、500 ms 以上で `true` を返す。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 空のパス配列 `&[]` を渡す | `imported` と `skipped` がともに空の `AssetImportReport` を返す | `I1, I4` |
| 存在しないディレクトリへの有効な `.wav` 1 件ドロップ | ディレクトリが自動作成されてコピーが成功し、元ファイルが内容不変で残る | `I1` |
| コピー先に `kick.wav` と `kick-1.wav` が既存で `kick.wav` をドロップ | `kick-2.wav` として保存され、`kick.wav` と `kick-1.wav` は上書きされない | `I2` |
| 大文字拡張子 `SE.WAV` を新規ドロップ | `.wav` 判定を通過して `SE.WAV` としてコピーされ、既存があれば `SE-1.WAV` になる | `I2, I4` |
| `../evil.wav` や `\` を含む不正パス、または末尾 `/` のパス | `InvalidFileName` として `skipped` に入り、コピー先ディレクトリ外へ書き込まれない | `I3` |
| `bgm.wav`、ディレクトリ `dir/`、`note.txt` を同時にドロップ | `bgm.wav` のみ `imported` に入り、`dir/` は `IsDirectory`、`note.txt` は `UnsupportedExtension` で `skipped` に入る | `I4` |
| コピーおよびスキャン経過 499 ms と 500 ms | 499 ms で `false`、500 ms で `true`、ともに `blocking_reason()` が `None` | `I5` |

## 受けいれ条件

本設計の完了条件を以下に定める。

- `A1`: Finder などの外部アプリケーションから `.wav` ファイルをアセット一覧パネルまたはカテゴリ行へドロップすると、対象カテゴリのアセットディレクトリへコピーされてアセット一覧へ追加され、元ファイルが元の場所へ内容不変で残ること。
- `A2`: コピー先に同名ファイルが存在する場合は `stem-1.ext` 形式で連番保存されて既存ファイルが保護され、非対応ファイル、ディレクトリ、または不正なパスが混在しても該当項目だけがスキップされて理由が通知されること。
- `A3`: 外部ファイルをアセット一覧パネルおよびカテゴリ行へドラッグオーバーした際に `drag_over::<gpui::ExternalPaths>` によるハイライトが表示され、表示中カテゴリ（`All` 時は `Sfx`）またはドロップ先カテゴリへ振り分けられること。
- `A4`: 大きなファイルや多数ファイルのコピーおよびスキャンに 500 ms 以上かかる場合でも UI 操作がブロックされず、500 ms 到達時に [ADR 0018](0018-non-blocking-ui-and-loading-threshold.md) の非ブロッキングローディング表示が現れ、完了後に消去されること。

## テスト設計

不変条件 `I1` から `I5` および受けいれ条件 `A1` から `A4` のロジックは、`crates/voxid` と `crates/voxid-gui` の単体テストおよび統合テストで検証する。
自動テストは実装に先立って作成し、次の名前を付ける。

- `adr0020_i1_a1_import_copies_without_modifying_or_removing_source`: 一時ディレクトリ上の `.wav` ファイルを `import_external_assets` でコピーし、ディレクトリ自動作成、コピー先の内容一致、および元ファイルの存在とバイト列不変を確かめる。
- `adr0020_i2_a2_import_renames_colliding_files_sequentially`: 既に `kick.wav` と `kick-1.wav` が存在する状態で `kick.wav` と `SE.WAV`（既存あり）をドロップした際、`kick-2.wav` と `SE-1.WAV` へ保存され既存ファイルが上書きされないことを確かめる。
- `adr0020_i3_a2_import_rejects_traversal_and_invalid_filenames`: `../evil.wav`、`a\b.wav`、およびファイル名を持たないパスが `AssetImportSkipReason::InvalidFileName` として拒否され、コピー先ディレクトリ外へファイルが作られないことを確かめる。
- `adr0020_i4_a2_import_skips_directories_and_non_wav_files`: `.wav` ファイル、ディレクトリ、存在しないパス、および `.mp3` ファイルが混在する入力で、有効な `.wav` のみ取り込まれ残りが正しい `AssetImportSkipReason` で記録されることを確かめる。
- `adr0020_i5_a3_a4_external_drop_category_and_non_blocking_loading`: `resolve_external_drop_category` のカテゴリ振り分け規則、およびコピーとスキャン実行中の `blocking_reason()` が常に `None` であり 499 ms 未満と 500 ms 以上で `LoadingTracker` が正しく遷移することを確かめる。

実ウィンドウでの手動確認として、`ADR 0020 A1, A2, A3, A4` を確かめる。
GUI を起動して `Assets` タブを開き、Finder から単一および複数の `.wav` ファイル、同名ファイル、ならびに非 `.wav` ファイルをアセット一覧パネルと各カテゴリ行へドラッグ＆ドロップし、ホバーハイライト、非破壊コピー、連番リネーム、スキップ通知、および大容量ファイルコピー時の 500 ms 非ブロッキングローディング表示を目視で確認する。

## トレードオフ

ファイル移動ではなくコピーのみを行う設計は、利用者のディスク使用量を一時的に増やす反面、外部フォルダにある元ファイルの誤消失を完全に防げる利点を優先した判断である。
特に音声制作環境では別プロジェクトや DAW と同じ素材ファイルを共有する場面が多いため、アプリ側の取り込み操作で元ファイルを移動すべきではない。

また、非対応ファイルやディレクトリが混在した際に全体をエラー停止せず該当項目だけをスキップする方式は、Finder からフォルダごとや複数ファイルをまとめて選択してドロップする利用実態に合わせるためである。
全件ロールバックに比べて部分成功の把握が要るため、`AssetImportReport` により取り込み結果とスキップ理由を明示的に返す構造とした。

## 参考文献

- [ADR 0018: 非ブロッキング UI 原則と 500 ms ローディング表示しきい値](0018-non-blocking-ui-and-loading-threshold.md)
- [ADR 0019: 音声アセット一覧ブラウザとドラッグ＆ドロップによる入力追加およびループ再生統合](0019-audio-asset-browser-and-drag-to-input.md)
- `gpui` 0.3.0 `ExternalPaths` および `FileDropEvent` 定義（`src/interactive.rs` 715 行目、および `src/window.rs` 6671 行目）
