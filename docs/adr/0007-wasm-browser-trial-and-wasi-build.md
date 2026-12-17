# ADR 0007: ブラウザ試用向け Wasm ビルドおよび WASI ビルド

Status: accepted-pending

## 文脈

`voxid` は仮想音声デバイスと音声ミキサーを提供するデスクトップアプリケーションとして設計されている。
しかし、仮想音声ドライバの導入には OS ごとの管理者権限や設定変更が伴うため、利用者がネイティブ環境へ導入する前に動作や操作感を試す手段が必要である。

そのため、[docs/roadmap.md](../roadmap.md) の `v1.0.0-rc.1` および [docs/specifications.md](../specifications.md) の技術前提では、ブラウザ上で動作を試せる WebAssembly 対応と WASI ターゲットへの対応を要件として掲げている。
また、[ADR 0001](0001-crate-layout-cli-and-plaintext-config.md) ではコアライブラリ `crates/voxid` を `wasm32-unknown-unknown` と `wasm32-wasip2` でビルドできる構成と定め、[ADR 0002](0002-virtual-audio-device-backend.md) では `WebAudioBackend` と `MemoryAudioBackend` を定義し、[ADR 0004](0004-gpui-shell-and-2d-waveform-view.md) では GPUI の Wasm 対応を前提とした。

そこで本 ADR では、GPUI の現行の Web 対応状況を踏まえてブラウザ試用版の UI 構成とビルドツールを決定し、WebAudio による試用モード、ブラウザで利用できない機能の表示方針、WASI ビルドの用途、および CI ジョブを定義する。

## 調査した事項

Web 検索により、`zed-industries/gpui` の WebAssembly 対応状況を調査した。
なお、ローカル環境で `ghq list -p | grep -i zed` を実行したが、本環境に `zed` または `gpui` のローカルクローンは存在しなかった。

`zed-industries/gpui` は `zed` リポジトリから独立したオープンソースリポジトリとして公開されており、`wasm32-unknown-unknown` ターゲットおよび `gpui_platform_web` クレートによるブラウザ実行に対応している。
描画には `wgpu` を用いて WebGPU または WebGL2 経由で HTML5 `<canvas>` 要素へ直接描画し、DOM や仮想 DOM を使わずに Taffy レイアウトやカスタム描画を実行できる。

同リポジトリの `crates/gpui_platform_web/examples/hello_web` では、`#![cfg_attr(target_family = "wasm", no_main)]` と `#[wasm_bindgen(start)]` で `gpui_platform::web_init()` を呼び出す構成を採り、`trunk serve` でローカル配信できる。
一方で Web ターゲットには制約もあり、システムフォントの自動列挙ができないためフォントデータの明示的な読み込みが必要であること、マルチスレッド実行（`SharedArrayBuffer`）には `Cross-Origin-Opener-Policy: same-origin` と `Cross-Origin-Embedder-Policy: require-corp` の HTTP ヘッダが要ること、および Wasm バンドルサイズが大きくなること（実例として約 23 MB）が確認された。

また、WASI ターゲットについては、`wasm32-wasip2` が Component Model ベースの WASI Preview 2 ターゲットとして Rust で利用でき、`.cargo/config.toml` に `runner = "wasmtime run"` を設定することで `cargo test --target wasm32-wasip2` を実行できることを確認した。

現在のリポジトリ構成と CI ワークフローは、本ワークツリーの [.github/workflows/ci.yml](../../.github/workflows/ci.yml) で確認した。
現在は `changes`、`adr`、`build-and-test`、`ci` の 4 ジョブで構成されており、Wasm および WASI 向けのビルドジョブや成果物アップロードはまだ定義されていない。

## 実装すること

GPUI が `gpui_platform_web` により `wasm32-unknown-unknown` を正式にサポートしているため、ブラウザ試用版の UI には独立した別フロントエンドを新設せず、`crates/voxid-gui` の GPUI 実装をそのまま流用する。
`wgpu` の WebGPU バックエンドを優先し、WebGPU 非対応ブラウザでは自動的に WebGL2 へフォールバックする構成とする。

ブラウザビルドには `wasm-bindgen` と `trunk` を採用する。
`crates/voxid-gui` にブラウザエントリ用の `Trunk.toml` と `index.html` を配置し、`#[cfg(target_family = "wasm")]` 付きの `#[wasm_bindgen(start)]` 関数から `gpui_platform::web_init()` を呼び出して起動する。
Web 環境ではシステムフォントを参照できないため、UI 用の日本語および等幅フォントをバイナリ埋め込みまたは静的アセットとして配信し、起動時に GPUI へ明示的に登録する。

ブラウザ試用モードの音声処理には、`ADR 0002` で定義した `WebAudioBackend` を実装する。
入力ソースとして `navigator.mediaDevices.getUserMedia` によるマイク入力と、マイク権限なしでも即座に試用できるバンドル済みサンプル音声（48 kHz ステレオのループ再生ソース）の 2 種類を提供する。
`AudioContext` は `sampleRate: 48000` で初期化し、ブラウザのユーザー操作イベント（試用開始ボタンの押下）を契機に `resume()` を実行する。

音声処理のリアルタイム経路は WebAudio の `AudioWorkletProcessor` 上で実行する。
WebAudio のレンダー量子は 128 フレーム固定であるため、`ADR 0002` の `AudioFormat { sample_rate_hz: 48_000, channels: 2, frames_per_buffer: 128 }` とそのまま一致する。
`AudioWorkletProcessor` は `crates/voxid` のコアミキサーを Wasm として呼び出し、事前確保した固定長バッファのみで音声処理を行う。
計測用の `WaveformBucket` は、COOP と COEP ヘッダが有効で `SharedArrayBuffer` を利用できる環境では SPSC ロックフリーリングバッファ経由で UI スレッドへ渡し、利用できない環境では `AudioWorkletNode` の `MessagePort` を介してバッチ転送するフォールバック経路を備える。

ブラウザ環境では OS の仮想音声ドライバ（macOS の `AudioServerPlugIn` や Linux の `PipeWire`）を登録できず、OBS Studio などの外部アプリケーションへ仮想出力デバイスとして接続することもできない。
また、ローカルファイルシステムへの `config.toml` アトミック書き込みも利用できない。
そのため、UI 上でこれらの制約を明示的に伝える仕組みを設ける。

具体的には、上部バーに「ブラウザ試用モード」バッジと「仮想デバイスおよび OBS 接続はネイティブ版のみ対応」という案内を常時表示する。
左サイドバーの物理モニター先デバイス選択とドライバ関連操作は非活性状態とし、操作対象に「ネイティブ版限定」ラベルと理由ツールチップを表示する。
設定の保存と読み込みについては、ブラウザ内メモリ状態に加えて TOML ファイルのエクスポート（ダウンロード）およびインポート（ファイル選択）のみを提供する。

WASI ビルド（`wasm32-wasip2`）は、ブラウザ向け UI ではなくヘッドレスのコアエンジン検証と CLI 動作確認に用いる。
`crates/voxid` の単体テストおよびミキサー検証を `MemoryAudioBackend` 上で実行し、`wasmtime` ランタイムで OS 非依存性と決定論的動作を継続的に検証する。
`crates/voxid-cli` も `wasm32-wasip2` 向けにビルドし、標準入出力を用いた設定検証や `--help` 表示が WASI サンドボックス上で動作することを確認する。

CI には `.github/workflows/ci.yml` のコード変更時経路（`needs.changes.outputs.docs_only != 'true'`）へ 2 つのジョブを追加する。
`wasm-web` ジョブでは `wasm32-unknown-unknown` ターゲットと `trunk` および `wasm-bindgen-cli` を導入し、`trunk build --release` を実行して静的バンドル（`dist/`）をビルド検証用アーティファクトとしてアップロードする。
`wasi-test` ジョブでは `wasm32-wasip2` ターゲットと `wasmtime` を導入し、`cargo test -p voxid --target wasm32-wasip2` および `cargo build -p voxid-cli --target wasm32-wasip2` を実行する。

## 実装しないこと

ブラウザ試用版において、WebRTC や外部ローカルサーバーを介した OBS Studio との音声連携機能は実装しない。
ブラウザ上で 48 kHz 以外のサンプリングレートに対応する独自リサンプラーは実装せず、`AudioContext` の生成時に 48 kHz を要求して一致しない場合は試用モード開始前に非対応エラーを表示する。
`v1.0.0-rc.3` 対象の 3D 波形表示および `v1.0.0-rc.4` 対象の VST プラグイン機能は Wasm と WASI の対象外とする。
CI での GitHub Pages など公開環境への自動デプロイ（CD）は本 ADR の範囲外とし、成果物アーティファクトの生成までに留める。

## 型とデータ構造

実行ターゲットごとの機能可否とブラウザ試用モードの音声ソースおよびブリッジ設定を型で表現し、UI とバックエンド間で一貫して扱えるようにする。

```rust
use serde::{Deserialize, Serialize};

/// 実行環境のターゲット種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeTarget {
    Native,
    BrowserDemo,
    WasiHeadless,
}

/// 実行環境における各機能の利用可否と制限理由。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureAvailability {
    pub virtual_audio_devices: CapabilityStatus,
    pub obs_integration: CapabilityStatus,
    pub mic_input: CapabilityStatus,
    pub bundled_sample_sources: CapabilityStatus,
    pub local_fs_config_sync: CapabilityStatus,
}

/// 個別機能の提供状態。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CapabilityStatus {
    Available,
    Unavailable { reason: UnavailableReason },
}

/// 機能が利用できない理由の分類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    BrowserSandboxRestriction,
    RequiresNativeDriver,
    HeadlessEnvironment,
}

/// ブラウザ試用モードで選択可能な入力音声ソース。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DemoAudioSource {
    /// getUserMedia によるブラウザのマイク入力。
    Microphone,
    /// マイク権限なしで利用できるバンドル済みステレオ 48 kHz サンプル音声。
    BundledSample { preset_id: String },
}

/// WebAudio AudioWorklet ブリッジの動作設定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebAudioBridgeConfig {
    /// 固定サンプリングレート（48_000 Hz のみ許可）。
    pub sample_rate_hz: u32,
    /// WebAudio レンダー量子（128 フレーム固定）。
    pub render_quantum_frames: usize,
    /// SharedArrayBuffer が利用可能な COOP/COEP 環境か。
    pub cross_origin_isolated: bool,
}

/// UI 上の非対応機能バナーおよびバッジ表示に用いる状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserTrialBannerState {
    pub target: RuntimeTarget,
    pub active_source: DemoAudioSource,
    pub audio_context_running: bool,
    pub availability: FeatureAvailability,
}
```

`RuntimeTarget::BrowserDemo` の場合、`FeatureAvailability::for_target(RuntimeTarget::BrowserDemo)` は `virtual_audio_devices` と `obs_integration` と `local_fs_config_sync` を `CapabilityStatus::Unavailable` として返す。
これにより、UI コンポーネントはアドホックな条件分岐ではなく `FeatureAvailability` の状態だけを参照してボタンの無効化とツールチップ文言を決定できる。

## CLI の呼び出しとヘルプ

ローカル環境でのブラウザ試用ビルド、配信、および WASI テストとビルドの実行コマンドは次のとおりである。

```text
ブラウザ試用版のローカルビルドと配信:
  rustup target add wasm32-unknown-unknown
  cargo install trunk wasm-bindgen-cli
  trunk serve --open

ブラウザ試用版のリリースビルド:
  trunk build --release

WASI 向けビルドとヘッドレス検証:
  rustup target add wasm32-wasip2
  cargo test -p voxid --target wasm32-wasip2
  cargo build -p voxid-cli --target wasm32-wasip2
  wasmtime run target/wasm32-wasip2/debug/voxid.wasm --help
```

`trunk serve` をローカルで起動する際は、`Trunk.toml` の `[serve]` 設定で `Cross-Origin-Opener-Policy = "same-origin"` および `Cross-Origin-Embedder-Policy = "require-corp"` ヘッダを付与し、`SharedArrayBuffer` 経路をローカルでも検証できるようにする。
また、`wasmtime run target/wasm32-wasip2/debug/voxid.wasm --help` を実行すると、`ADR 0001` で定義した `voxid --help` と同一のヘルプ文面が標準出力へ出力される。

```text
Virtual audio device and mixer CLI for voxid

Usage: voxid [OPTIONS] <COMMAND>

Commands:
  status    Show current configuration and device status
  devices   Manage input and output devices
  snapshot  Manage and apply mixer snapshots
  run       Run the headless audio routing daemon
  help      Print this message or the help of the given subcommand(s)

Options:
  -c, --config <PATH>  Path to config.toml [env: VOXID_CONFIG=]
  -h, --help           Print help
  -V, --version        Print version
```

## 不変条件

- `I1`: `FeatureAvailability::for_target(RuntimeTarget::BrowserDemo)` は常に `virtual_audio_devices`、`obs_integration`、および `local_fs_config_sync` を `Unavailable` として返し、`bundled_sample_sources` を `Available` として返す。
- `I2`: `WebAudioBridgeConfig` は `sample_rate_hz == 48_000` かつ `render_quantum_frames == 128` の構成のみを有効として受け入れ、それ以外の値は初期化時に拒否する。
- `I3`: `AudioWorklet` 上で実行されるブラウザ試用版ミキサーの 1 量子（128 フレーム）処理は、ヒープメモリの確保、解放、およびブロッキングロックを一切行わない。
- `I4`: `RuntimeTarget::BrowserDemo` において、利用者が `AudioContext` 開始前の状態であっても、バンドル済みサンプル音声またはマイク入力への切り替えと UI 上の非対応機能通知状態が常に整合して構築される。
- `I5`: `MemoryAudioBackend` を用いた `crates/voxid` のコアテストは、OS 固有のファイルシステムやネイティブ音声ドライバに依存せず、`wasm32-wasip2` ターゲット上でネイティブ実行と同一のミキサーおよび設定検証結果を返す。
- `I6`: `crates/voxid` は `wasm32-unknown-unknown` と `wasm32-wasip2` の双方で OS 固有クレート（`coreaudio-sys`、`pipewire`、`std::fs` の直接強制など）への依存を持たずにコンパイルできる。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| `RuntimeTarget::BrowserDemo` に対する `FeatureAvailability::for_target` | 仮想デバイスと OBS 連携が `Unavailable`、サンプル音声が `Available` になる | I1 |
| `RuntimeTarget::Native` に対する `FeatureAvailability::for_target` | 仮想デバイスと OBS 連携とローカル設定同期が `Available` になる | I1 |
| `sample_rate_hz = 44_100` または `render_quantum_frames = 256` の `WebAudioBridgeConfig` | 検証エラーを返し、ブリッジを初期化しない | I2 |
| `sample_rate_hz = 48_000` かつ `render_quantum_frames = 128` の `WebAudioBridgeConfig` | 検証に成功し、COOP/COEP 有無に応じた転送方式を選択する | I2 |
| `AudioWorklet` 処理関数へ 128 フレームの無音またはサンプル入力を供給 | 処理中のヒープ確保回数と解放回数が 0 回になる | I3 |
| 同一の `VoxidConfig` と音声ブロックをネイティブと `wasm32-wasip2` の `MemoryAudioBackend` へ投入 | 出力サンプルと検証結果が一致する | I5, I6 |

## 受けいれ条件

- `A1`: `cargo check -p voxid-gui --target wasm32-unknown-unknown` および `trunk build --release` が成功し、ブラウザで配信可能な静的ファイル群（HTML、JS グルーコード、Wasm バイナリ）が生成されること。
- `A2`: ブラウザ上で試用版を開いたとき、WebGPU または WebGL2 キャンバスに `ADR 0004` の 3 ペイン骨格と縦並び 2D 波形ビューが描画され、バンドル済みサンプル音声および `getUserMedia` マイク入力を切り替えてミキサー操作と波形変化を確認できること。
- `A3`: ブラウザ試用版の UI 上部に試用モード通知が表示され、仮想音声デバイスのドライバ登録と OBS 接続に関する操作が無効化状態かつ理由付きで案内されていること。
- `A4`: `cargo test -p voxid --target wasm32-wasip2` が `wasmtime` ランナー上で全件成功し、`voxid-cli` の `wasm32-wasip2` ビルド成果物が `wasmtime` 上で `--help` を出力して終了コード 0 で終了すること。
- `A5`: `.github/workflows/ci.yml` に `wasm-web` と `wasi-test` のジョブが追加され、コード変更時の CI で Wasm ビルド成果物の生成と WASI テストが自動実行されること。

## テスト設計

不変条件 `I1` から `I6` および受けいれ条件 `A4` の自動検証部分は、単体テストおよびターゲットビルドテストとして次の名前で実装する。

- `adr0007_i1_feature_availability_by_runtime_target`: `Native`、`BrowserDemo`、`WasiHeadless` ごとに `FeatureAvailability::for_target` が期待どおりの利用可否と `UnavailableReason` を返すことを検証する。
- `adr0007_i2_webaudio_bridge_rejects_invalid_rate_or_quantum`: `48_000` Hz 以外または `128` フレーム以外の `WebAudioBridgeConfig` が拒否され、境界値である `(48_000, 128)` のみが許可されることを検証する。
- `adr0007_i3_worklet_mixer_step_zero_allocations`: カスタムアロケータで計測した状態で 128 フレーム単位のミキサー処理ステップを実行し、ヒープ確保および解放が 0 回であることを検証する。
- `adr0007_i4_browser_banner_state_reflects_source_and_restrictions`: `BrowserTrialBannerState` が `AudioContext` 停止中および稼働中の双方で、マイク入力とバンドル済みサンプルの切り替えおよび非対応機能フラグを整合して保持することを検証する。
- `adr0007_i5_i6_a4_wasi_memory_backend_parity`: `wasm32-wasip2` ターゲット上の `cargo test` で `MemoryAudioBackend` と TOML 設定検証を実行し、ネイティブ実行と同一の結果が得られることを検証する。

ブラウザ実機での動作確認が必要な受けいれ条件 `A1`、`A2`、および `A3` は、次の手順で手動検証する。

1. `A1` と `A2` の確認: `trunk serve` でローカル配信した URL を WebGPU 対応ブラウザおよび WebGL2 環境で開き、3 ペイン構成の描画、バンドル済みサンプル音声の再生開始、フェーダー操作に応じた 2D 波形変化、および `getUserMedia` 許可後のマイク入力波形表示を確かめる。
2. `A3` の確認: 同画面で上部バーの「ブラウザ試用モード」表示と、仮想音声デバイス登録および OBS 連携操作が「ネイティブ版のみ対応」の案内付きで非活性になっていることを目視で確かめる。

## トレードオフ

GPUI の `gpui_platform_web` を採用する判断は、HTML と TypeScript で別の軽量フロントエンドを二重実装する案と比べて、初期ロード時の Wasm バンドルサイズが大きくなり、Web フォントの同梱と `COOP` および `COEP` ヘッダ設定が必要になるという欠点がある。
しかし、デスクトップ版と同じ `crates/voxid-gui` のレイアウト、`VoxidShellState`、および `gpui::canvas` による 2D 波形描画を単一のコードベースで共有できるため、機能乖離と保守負荷を防げる。

また、仮想音声デバイスや OBS 連携をブラウザ上で擬似エミュレートせず明示的に非活性とする判断は、ブラウザ単体でできる範囲を試用用途に限定する代わりに、利用者が「ブラウザで試せる範囲」と「ネイティブ導入で得られる機能」を誤解なく判断できる利点がある。

`wasm32-wasip2` ビルドをブラウザ UI ではなくヘッドレスの `voxid` と `voxid-cli` の検証に限定する判断は、WASI 環境での GUI 実行を捨てる代わりに、外部ランタイムである `wasmtime` 上で CI による高速かつ再現性の高いエンジン検証を常時回せる利点がある。

## 参考文献

- `zed-industries/gpui` リポジトリおよび `crates/gpui_platform_web`: https://github.com/zed-industries/gpui
- GPUI 公式サイト: https://gpui.rs
- Rust `wasm32-wasip2` ターゲットおよび Wasmtime: https://wasmtime.dev/
- [docs/roadmap.md](../roadmap.md)
- [docs/specifications.md](../specifications.md)
- [ADR 0001: クレート分割構成、プレーンテキスト TOML 設定管理、および CLI 基盤](0001-crate-layout-cli-and-plaintext-config.md)
- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0004: GPUI アプリケーション骨格と縦並び 2D 波形ビュー](0004-gpui-shell-and-2d-waveform-view.md)
