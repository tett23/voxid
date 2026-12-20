# ADR 0141: OBS 方式のプロセス CPU 使用率の計測とステータスバー表示

Status: superseded [{"part":"実装すること / 2., I4（内部メトリクス併記前提のみを詳細モーダルとホバーへ移動）","by":["docs/adr/0201-ui-information-architecture-and-progressive-disclosure.md"]}]

## 文脈

現在の `voxid-gui` のトップバーにあるステータス表示には、エンジン状態、サンプルレート、バッファフレーム数、および遅延内訳のみが表示されている。
音声処理の負荷を配信ソフトウェアである OBS Studio と同様に常時把握できるようにするため、プロセス全体の CPU 使用率（`CPU: X.X%`）を同じステータスバーへ表示する仕組みを導入する。

ただし、リアルタイムオーディオスレッド上で時刻取得や OS のシステムコール、あるいはメモリ確保を行うと、オーディオドロップアウトの原因になる。
そのため、CPU 時間の計測と使用率の算出は GUI 側またはバックグラウンドのメトリクス更新経路のみで行い、リアルタイムオーディオスレッドには一切手を加えない設計とする。

## 調査した事項

`.worktrees/adr-proposals` 上の `voxid-gui` および `voxid` クレートを調査し、次の 4 点を確認した。

- **トップバーのステータス文字列と描画位置**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5196-L5215) で `status_label` を `"{} | {} Hz | {} frames | {:.1} ms (buf:{} dev:{} safe:{} graph:{} in_dev:{} asrc:{})"` の形式で組み立てており、先頭要素は `"STOPPED"`、`"DEGRADED"`、または `"ACTIVE"` である。
  この文字列は [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5566-L5577) の `audio-status-label` 要素として描画されている。

- **UI 状態構造体と定期ティック**: [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1107-L1108) の `VoxidApp` は `state: VoxidShellState`（[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L429-L448)）を保持している。
  また、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1080) の `UI_TICK_INTERVAL_MS`（`33 ms`）ごとに [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L1738-L1769) の `VoxidApp::tick_ui` が呼ばれる。

- **OS 依存クレートと `wasm32` ターゲットの構成**: [crates/voxid/Cargo.toml](../../crates/voxid/Cargo.toml#L27-L28) には `#[cfg(unix)]` 向けに `libc = "0.2"` がすでに導入されている一方、[crates/voxid-gui/Cargo.toml](../../crates/voxid-gui/Cargo.toml#L26-L36) は `wasm32` ターゲット向けに非 `wasm` 依存を分離している。
  現在、プロセス CPU 時間を取得するコードおよび `GetProcessTimes` の宣言はリポジトリ内に存在しない。

## 実装すること

### 1. GUI 側での約 1 Hz プロセス CPU 使用率計測

`voxid-gui` の GUI 側メトリクスサンプラー（`ProcessCpuSampler`）を導入し、`VoxidApp::tick_ui` から約 1 Hz（サンプリング間隔 `1000 ms` 以上）の頻度でプロセス CPU 使用率を更新する。
サンプリングは非リアルタイム経路でのみ実行し、リアルタイムオーディオスレッドでは OS システムコール、ロック、およびヒープ確保を一切行わない。

各プラットフォームにおけるプロセス CPU 時間の取得方法は次のとおりとする。

- **Unix（macOS および Linux）**: `libc::getrusage(libc::RUSAGE_SELF, &mut usage)` を呼び出し、`ru_utime + ru_stime` の合計マイクロ秒数を取得する。
- **Windows**: `GetCurrentProcess()` と `GetProcessTimes` を呼び出し、カーネル時間とユーザー時間（100 ナノ秒単位）の合算を取得する。
- **`wasm32` ターゲット**: 計測を行わず、常に `None` を返す。

CPU 使用率（%）は OBS Studio と同様に、論理 CPU コア数で正規化して算出する。
前回のサンプルとの経過 CPU 時間を `delta_cpu_sec`、経過ウォールクロック時間を `delta_wall_sec`、論理コア数を `logical_cores`（`std::thread::available_parallelism()` の結果、取得失敗時は `1`）とするとき、CPU 使用率は `(delta_cpu_sec / (delta_wall_sec * logical_cores as f64)) * 100.0` を `0.0..=100.0` にクランプした `f32` とする。
初回サンプル取得時（前回値なし）、`delta_wall_sec <= 0.0` の場合、およびOS API が失敗した場合は `None`（または前回の有効値を維持せず初回のみ `None`）として扱う。

### 2. `VoxidShellState` への状態保持とステータスバー表示

[crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L429-L448) の `VoxidShellState`（UI 状態構造体）に `pub cpu_usage_pct: Option<f32>` を追加し、既定値を `None` とする。
`VoxidApp::tick_ui` は `ProcessCpuSampler` が新しい値を返したときに `self.state.cpu_usage_pct` を更新し、表示値が変化した場合に再描画フラグ（`dirty = true`）を立てる。

ステータスバー文字列の整形は純粋関数 `format_audio_status_label` として切り出し、`cpu_usage_pct` が `Some(pct)`（有限値）のときは既存の末尾へ ` | CPU: {pct:.1}%` を追記する。
たとえば、稼働中で使用率が `3.2%` の場合は `"ACTIVE | 48000 Hz | 512 frames | 10.7 ms (buf:512 dev:0 safe:0 graph:0 in_dev:0 asrc:0) | CPU: 3.2%"` のように表示する。
一方、`cpu_usage_pct` が `None` または非有限値（`NaN` や無限大）のときは `CPU:` セグメントを省略し、既存のフォーマットのみを出力する。

### 3. `wasm32-unknown-unknown` ターゲットとの両立

`getrusage` および `GetProcessTimes` を呼ぶ実装は `#[cfg(unix)]` と `#[cfg(windows)]` に限定し、`#[cfg(target_family = "wasm")]` ではスタブ実装が `None` を返すようにする。
あわせて、`wasm32-unknown-unknown` 向けのビルド（`cargo check -p voxid-gui --target wasm32-unknown-unknown`）が警告や依存解決エラーなく通ることを維持する。

## 実装しないこと

- リアルタイムオーディオスレッド上のコールバック実行時間（DSP 負荷率）を `getrusage` の代わりに計測して表示すること。
- CPU 使用率の履歴グラフ表示や、閾値超過時の警告バナー表示。
- `voxid-cli` やヘッドレスエンジンへの CPU 使用率取得 IPC コマンドの追加。

## 型とデータ構造

`crates/voxid/src/ui_state/mod.rs` の `VoxidShellState` にフィールドを追加し、`crates/voxid-gui` 側にサンプラーと整形ヘルパーを置く。

```rust
// crates/voxid/src/ui_state/mod.rs
pub struct VoxidShellState {
    // ... 既存フィールド ...
    pub cpu_usage_pct: Option<f32>,
}

// crates/voxid-gui/src/app.rs (または専用モジュール)
pub struct ProcessCpuSample {
    pub cpu_time_us: u128,
    pub wall_time_ms: u64,
}

pub struct ProcessCpuSampler {
    last_sample: Option<ProcessCpuSample>,
    last_pct: Option<f32>,
    sample_interval_ms: u64, // 既定値: 1000
    logical_cores: usize,
}

pub(crate) fn compute_cpu_usage_pct(
    prev: &ProcessCpuSample,
    curr: &ProcessCpuSample,
    logical_cores: usize,
) -> Option<f32>;

pub(crate) fn format_audio_status_label(
    state_label: &str,
    status: &AudioEngineStatus,
    cpu_usage_pct: Option<f32>,
) -> String;
```

## 不変条件

- `I1`: `compute_cpu_usage_pct` は `curr.wall_time_ms <= prev.wall_time_ms` のとき `None` を返す。
- `I2`: `compute_cpu_usage_pct` が `Some(pct)` を返すとき、`pct` は有限値であり `0.0 <= pct && pct <= 100.0` を満たす。
- `I3`: `compute_cpu_usage_pct` は `logical_cores == 0` が渡された場合でもゼロ除算せず、論理コア数を `1` として計算する。
- `I4`: `format_audio_status_label` は `cpu_usage_pct` が `Some(pct)`（有限値）のときに限り末尾に ` | CPU: <小数第1位>%` を含み、`None` または非有限値のときは `"CPU:"` を含まない。
- `I5`: `ProcessCpuSampler` のサンプリング間隔が `sample_interval_ms`（既定 `1000 ms`）未満の呼び出しでは OS 計測を実行せず、状態更新をスキップする。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `prev=(100_000us, 1000ms)`, `curr=(100_000us, 1000ms)`, `cores=4` | `None` | I1 |
| `prev=(100_000us, 1000ms)`, `curr=(100_000us, 2000ms)`, `cores=4` | `Some(0.0)` | I2 |
| `prev=(0us, 1000ms)`, `curr=(4_000_000us, 2000ms)`, `cores=4` | `Some(100.0)` | I2 |
| `prev=(0us, 1000ms)`, `curr=(8_000_000us, 2000ms)`, `cores=4` | `Some(100.0)`（クランプ） | I2 |
| `prev=(0us, 1000ms)`, `curr=(500_000us, 2000ms)`, `cores=0` | `Some(50.0)` | I2, I3 |
| `cpu_usage_pct = None` | 出力文字列に `"CPU:"` を含まない | I4 |
| `cpu_usage_pct = Some(f32::NAN)` | 出力文字列に `"CPU:"` を含まない | I4 |
| `cpu_usage_pct = Some(3.24)` | 出力文字列末尾が `" \| CPU: 3.2%"` | I4 |
| 初回から `500ms` 後の更新呼び出し | OS 計測を実行せずスキップ | I5 |

## 受けいれ条件

- `A1`: `VoxidShellState::cpu_usage_pct` が追加され、初期値が `None` である。
- `A2`: `voxid-gui` のステータスバー（`audio-status-label`）に、`cpu_usage_pct` が `Some(pct)` のとき `CPU: X.X%` が表示され、`None` のとき省略される。
- `A3`: Unix では `getrusage(RUSAGE_SELF)`、Windows では `GetProcessTimes`、`wasm32` では `None` が使われ、リアルタイムオーディオスレッドから OS システムコールを呼ばない。
- `A4`: `VoxidApp::tick_ui` が約 1 Hz の間隔で `cpu_usage_pct` を更新し、単体テストおよび GPUI 統合テストがすべて通過する。
- `A5`: `cargo check -p voxid-gui --target wasm32-unknown-unknown` がエラーなく完了する。

## テスト設計

単体テストは `compute_cpu_usage_pct`、`ProcessCpuSampler`（モック時刻とモック CPU 時間供給関数を注入）、および `format_audio_status_label` を対象とする。
テスト関数名は `adr0141_i1_zero_or_negative_wall_delta_returns_none` のように不変条件番号および受けいれ条件番号を先頭に置く。

GPUI 統合テストは `#[gpui::test]` を用いて `VoxidApp` を構築し、次の 2 点を検証する。

1. `adr0141_a1_a2_status_bar_formats_and_omits_cpu_usage`: `state.cpu_usage_pct` を `None` および `Some(3.2)` に切り替えたときのステータスバー描画テキスト（`audio-status-label`）を検証する。
2. `adr0141_a4_tick_ui_samples_cpu_usage_at_one_hz`: `set_now_ms_override_for_test` で時刻を進めながら `tick_ui` を呼び出し、1000 ms 未満では更新されず、1000 ms 経過後に `state.cpu_usage_pct` が更新されることを検証する。

`wasm32-unknown-unknown` ターゲットのコンパイル確認は `cargo check -p voxid-gui --target wasm32-unknown-unknown` を実行して確かめる。

## トレードオフ

プロセス全体の `getrusage` / `GetProcessTimes` は、オーディオ処理スレッドだけでなく GUI 描画やファイルデコード等の全スレッドの CPU 時間を合算する。
しかし、リアルタイムオーディオスレッドへの計測フックやシステムコール追加を完全に避けられ、OBS Studio と同じ直感的な「アプリ全体の CPU 負荷」を低オーバーヘッドで提示できる利点がある。
将来オーディオスレッド単体の DSP 負荷率が必要になった場合は、既存のリングバッファ統計とは別項目として独立に追加できる。

## 参考文献

- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L5196-L5215)
- [crates/voxid/src/ui_state/mod.rs](../../crates/voxid/src/ui_state/mod.rs#L429-L448)
