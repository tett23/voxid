# ADR 0190: Linux PipeWire ネイティブ動的仮想ノード生成とリアルタイム音声ブリッジ

Status: superseded-pending {"changes":[{"part":"実装すること / 4-3. 音声データ経路","by":["docs/adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md"],"kind":"supplement","note":"経路の ON/OFF はスロットの状態を見て決め、200 ms 以上読まれなかった後の古い音を無音に替える。"}],"depends":["docs/adr/0002-virtual-audio-device-backend.md","docs/adr/0050-sync-virtual-device-name-to-os.md","docs/adr/0107-sync-virtual-devices-linux-and-windows-ci.md","docs/adr/0184-windows-linux-rt-scheduling-and-ci-acceptance.md","docs/adr/0187-fix-remaining-engine-io-and-bridge-state-bugs.md"]}

## 文脈

Linux 上の `voxid` は、利用者が端末（いわゆる「黒い画面」）を開いたり `sudo` やドライバ手動導入を実行したりせずに、OS 全体から認識される仮想オーディオ入力および仮想オーディオ出力デバイスを動的に追加、名前変更、および削除できる必要がある。
macOS の `CoreAudio` HAL（`Voxid.driver`）とは異なり、Linux の PipeWire はユーザー空間のオーディオサーバであるため、プロセス自身のソケット接続を通じて非特権のまま仮想ノードを生成および破棄できる。

しかし、現行の `voxid-pipewire`（コミット `842e39d`）は `MemoryAudioBackend` を内包したスタブ実装にとどまっており、PipeWire デーモンへ実際のノードを登録していない。
さらに、仮想入力と仮想出力に対する `media.class`（`Audio/Sink` と `Audio/Source`）の割り当てが逆転しており、音声エンジン（`PlatformAudioIoDriver`）との間でリアルタイムに音声フレームを交換するリングバッファ橋渡しも存在しない。

したがって本 ADR では、ネイティブ PipeWire API（`pipewire` クレートを明示的な Cargo フィーチャー配下に配置）による動的仮想ノード制御、`Audio/Sink` と `Audio/Source` の方向是正、リアルタイム音声ブリッジと [ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md) RT フック統合、非特権縮退フォールバックと GUI プリフライト表示、ならびに `ubuntu-latest` CI と実機デスクトップでの検証を定める。
なお、本 ADR には Linux 実機デスクトップ（`wireplumber`、`pipewire-pulse`、および OBS Studio）での手動受けいれ条件が含まれるため、実装完了後は手動検証の完了まで `Status: accepted-pending` として扱う。

## 調査した事項

`.worktrees/adr-proposals`（コミット `842e39d`、採択およびマージ済みの [ADR 0183](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md)、[ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md)、および [ADR 0185](0185-keep-tray-visible-on-gui-close-while-daemon-running.md) を含む）のソースコード、マニフェスト、既存 ADR、および CI ワークフローを調査し、以下の事実を確認した。

### 1. `voxid-pipewire` と `AudioBackend` の現状

- [crates/voxid-pipewire/Cargo.toml](../../crates/voxid-pipewire/Cargo.toml#L9-L13) は `[target.'cfg(target_os = "linux")'.dependencies]` に `voxid` のみを持ち、`pipewire` クレート依存および Cargo フィーチャーを持たない。
- [crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs#L40-L46) の `PipeWireBackend` は `MemoryAudioBackend` と `HashMap<DeviceId, PipeWireNodeProperties>`（[crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs#L30-L37)）を保持するが、PipeWire メインループや `pw_stream` ノードを一切生成せず、`Drop` 実装も持たない。
- [crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs#L72-L99) の `open_default()` は [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L593-L620) の `inspect_pipewire_status()` を呼び出し、`Command::new("pw-cli").arg("info").arg("0")` の外部サブプロセス実行でデーモン接続可否を判定している。
- [crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs#L120-L122) の `process_audio_block()` は `self.inner.process_realtime_slice(slice)` へ委譲するのみで、外部から音声フレームを出し入れする経路を持たない。
- 一方で、マージ済みの [ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md)（コミット `346efab`）により、[crates/voxid/src/rt_workgroup.rs](../../crates/voxid/src/rt_workgroup.rs#L1305-L1459) に `LinuxAudioWorkgroup` が実装済みであり、[crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs#L126-L142) に `enter_rt_thread` と `enter_rt_thread_with` がすでに追加されている。ただし、`LinuxAudioWorkgroup::join`（[crates/voxid/src/rt_workgroup.rs](../../crates/voxid/src/rt_workgroup.rs#L1346-L1411)）は既存方針が `SCHED_FIFO` や `SCHED_RR` であるかを検査せず無条件で昇格を試み、かつ `Drop::leave` がドロップ実行スレッドのポリシーを書き戻す構造である。

### 2. `Audio/Source` と `Audio/Sink` の割り当て逆転

- [crates/voxid/src/backend/mod.rs](../../crates/voxid/src/backend/mod.rs#L48-L54) は、`DeviceDirection::Input` を「アプリケーションへ音声を取り込む入力デバイス（`InputSourceKind::Virtual`）」、`DeviceDirection::Output` を「OBS Studio 等の外部コンシューマへ音声を供給する仮想出力デバイス（`OutputTargetKind::Virtual`）」と定義している。
- [crates/voxid/src/catalog.rs](../../crates/voxid/src/catalog.rs#L945-L961) の `pw-dump` パーサは、`media.class == "Audio/Source"` を録音入力一覧（`inputs`、マイク相当）に、`media.class == "Audio/Sink"` を再生出力一覧（`outputs`、スピーカー相当）に分類している。
- それにもかかわらず、[crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs#L21-L26) の `media_class` は `DeviceDirection::Input => "Audio/Source"` および `DeviceDirection::Output => "Audio/Sink"` と逆向きに定義されている。
- この逆転した割り当ては [ADR 0050](0050-sync-virtual-device-name-to-os.md)（43 行目）および [ADR 0107](0107-sync-virtual-devices-linux-and-windows-ci.md)（28 行目および 126 行目）の記述にも含まれており、[crates/voxid-pipewire/tests/adr0107_pipewire_virtual_devices.rs](../../crates/voxid-pipewire/tests/adr0107_pipewire_virtual_devices.rs#L110-L111) は `DeviceDirection::Input` に対して `props.media_class == "Audio/Source"` を検証している。

### 3. 音声エンジン、リングブリッジ、および起動経路の現状

- [crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L205) の `AudioEngineRuntime` は `virtual_backend_devices: BTreeMap<(DeviceDirection, String), DeviceId>` を保持し、[runtime.rs](../../crates/voxid/src/engine/runtime.rs#L646-L651) の `attach_virtual_backend` および [runtime.rs](../../crates/voxid/src/engine/runtime.rs#L686-L773) の `sync_virtual_device_names_to_backend` が `InputSourceKind::Virtual` と `OutputTargetKind::Virtual` の差分に応じて `add_device`、`remove_device`、`rename_device`、および `set_device_enabled` を呼び出す。なお、`allocate_virtual_device_id`（[runtime.rs](../../crates/voxid/src/engine/runtime.rs#L672-L684)）は入出力共通の単一カウンタから `DeviceId` を割り当てており、[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L2261-L2276) の `VoxidConfig::normalized` は `inputs` と `outputs` を設定 ID 昇順へ並べ替える。
- [crates/voxid-gui/Cargo.toml](../../crates/voxid-gui/Cargo.toml#L38-L39) と [crates/voxid-cli/Cargo.toml](../../crates/voxid-cli/Cargo.toml#L22-L23) は Linux 向けに `voxid-pipewire` を依存に含め、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L5264-L5281) の `attach_default_virtual_backend`、[crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L200-L211) の `run_daemon`、および [crates/voxid-cli/src/main.rs](../../crates/voxid-cli/src/main.rs#L1001-L1010) の `discover_devices`（`voxid devices discover`）が `PipeWireBackend::open_default()` を呼び出している。
- ただし、[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1140-L1291) の `GuiEngineBridge::startup` では、macOS のみが `io_driver` 起動前に `MacOsShmAudioBackend` から `virtual_shm_arena` を取り出して接続しており、Linux の `attach_default_virtual_backend()` は `io_driver` を開始した後の [bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1289) で呼ばれている。同様に [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L96-L105) の `prepare_daemon_io_driver` も `ShmArena` のみを受け取り、Linux 向けの仮想リング共有領域を受け取る経路を持たない。
- 一方で [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L295-L380) の `VirtualShmIo` は macOS 共有メモリ（`ShmArena`）専用であり、[crates/voxid/src/io.rs](../../crates/voxid/src/io.rs#L1355-L1435) の `run_timer_loop` は Linux 上で `PipeWireBackend` のリングバッファと音声フレームを交換する仕組みを持たない。
- また、[crates/voxid/src/backend/memory.rs](../../crates/voxid/src/backend/memory.rs#L52-L55) は 32 入力および 32 出力の `OwnedSharedRing` スロット（各 4,096 フレーム）を事前確保しているが、`MemoryAudioBackend` の内部スロットは `PipeWireBackend` に閉じているため `PlatformAudioIoDriver` から参照できない。さらに [crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L199-L237) の既存メソッドは `SharedRing::read_frames` であり、`to_read < frames` の場合に `SharedRingHeader::xrun_count` を加算する仕様である。

### 4. プリフライト診断と CI ワークフローの現状

- [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L704-L776) の `PreflightWarning`、`evaluate_preflight`、および `format_preflight_warning` は macOS の HAL ドライバ導入（`sudo voxid driver install` を案内）と TCC 権限のみを扱い、`status.pipewire` を検査しない。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1770-L1793) の `refresh_preflight` は `collect_status` へ `pipewire: None` を渡しており、[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2700-L2822) の `render_preflight_banner` は `format_preflight_warning(warning)`（[2804 行目](../../crates/voxid-gui/src/app.rs#L2804)）をそのまま表示し、Linux 向けの PipeWire 警告分岐を持たない。
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml#L58-L75) の `lint` ジョブは APT パッケージを追加せず `cargo clippy --workspace --all-targets -- -D warnings` を実行する。
- [.github/workflows/ci.yml](../../.github/workflows/ci.yml#L91-L111) の `build-and-test` および [ci.yml](../../.github/workflows/ci.yml#L113-L150) の `test-gui` は `pipewire pipewire-bin pipewire-pulse pulseaudio-utils libasound2-plugins` を導入してヘッドレス `pipewire` を起動するが、`libpipewire-0.3-dev`、`libclang-dev`、および `pkg-config` を導入していない。一方で [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml#L41-L88) は Linux ターゲット向けに `pkg-config`、`libclang-dev`、および `libpipewire-0.3-dev` をすでに導入しているが、`cargo build` と `cargo test` に `--features native-pipewire` を渡していない。

### 5. 未確認事項

- `ubuntu-latest` の `build-and-test` コンテナには `wireplumber` が導入されていないため、`pw_stream` で作成したノードが `pw-cli ls Node` や `pw-dump` に即座に現れることは確認できる見込みである一方、`wireplumber` による自動セッションプロファイルおよび OBS Studio 等での `pipewire-pulse` 互換一覧への実音声入出力は未確認である。
- Linux デスクトップ実機で 20 個以上の `pw_stream` 仮想ノードを同時稼働させた際の `p99_upper_ns` 遅延および CPU 負荷は未確認である。

## 実装すること

### 1. バックエンド方式の選定とフィーチャーゲート構成

仮想ノード制御方式として、`pipewire` クレート（`pipewire-rs`）のフィーチャーゲート採用、生 `libpipewire-0.3` FFI（`dlopen`）、および `pw-loopback` や `pactl` の CLI サブプロセス方式を比較した。

| 比較項目 | `pipewire` クレート（`native-pipewire` フィーチャー） | 生 `libpipewire-0.3` FFI（`dlopen`） | `pw-loopback` や `pactl` のサブプロセス |
| --- | --- | --- | --- |
| 端末と `sudo` 不要（ゼロダイアログ） | ソケット直接接続で不要 | ソケット直接接続で不要 | 外部バイナリ依存（最小環境で欠落しうる） |
| 異常終了時の孤児ノード防止 | クライアント FD 切断で自動破棄 | クライアント FD 切断で自動破棄 | `SIGKILL` 時に子プロセスやモジュールが残留 |
| リアルタイム音声橋渡しと低遅延 | `pw_stream` `process` コールバックへ直接結合 | 同左（ただし C マクロ群の再実装が必要） | PulseAudio 経由の余分なバッファ遅延が発生 |
| [ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md) RT フック統合 | `RT_PROCESS` 実行スレッド内で呼び出せる | 呼び出せる | 別プロセスのため統合不可 |
| 保守性と ABI 安全性 | `libspa-sys` と `pipewire-sys` が安全に吸収 | `spa_pod_builder_*` 等のインライン関数再実装が脆弱 | CLI 出力形式の変更に弱い |
| ビルド依存（`libpipewire-0.3-dev` と `libclang-dev`） | フィーチャー無効時は不要、有効時のみ必要 | ビルド時不要 | ビルド時不要 |

上記の比較に基づき、本 ADR では **`pipewire` クレート（メジャー版 `0.9` に固定）を明示的な Cargo フィーチャー `native-pipewire` の配下に置き、ソケット経由のネイティブクライアント API を採用する**。
`pw-loopback` や `pactl` のサブプロセス起動は、孤児ノード残留、遅延増加、および外部バイナリ依存を招くため採用しない。

[crates/voxid-pipewire/Cargo.toml](../../crates/voxid-pipewire/Cargo.toml) には `[features] default = []` と `native-pipewire = ["dep:pipewire"]` を定義し、`[target.'cfg(target_os = "linux")'.dependencies]` に `pipewire = { version = "0.9", optional = true }`（`pipewire 0.9.2` 系、MSRV 1.77、Ubuntu 24.04 の `libpipewire-0.3-dev` と互換）を追加する。
ワークスペースの `resolver = "3"`（Cargo 1.100.1 で検証済み）では、ターゲット限定かつ `optional = true` の依存を `native-pipewire = ["dep:pipewire"]` で参照しても、非 Linux ターゲットの解決とビルドで `pipewire` は要求されない。
さらに [crates/voxid-gui/Cargo.toml](../../crates/voxid-gui/Cargo.toml) と [crates/voxid-cli/Cargo.toml](../../crates/voxid-cli/Cargo.toml) に `native-pipewire = ["voxid-pipewire/native-pipewire"]` を転送フィーチャーとして追加する。
また、依存の向きを循環させないため、`voxid` クレート自体は `voxid-pipewire` および `pipewire` に一切依存しない構成を保つ。

### 2. PipeWire `media.class` 方向の是正（`Audio/Sink` と `Audio/Source`）

[crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs#L21-L26) の `media_class` を以下のとおり是正し、外部アプリケーションから見た音声方向と完全に一致させる。

- `DeviceDirection::Input`（`InputSourceKind::Virtual`、他アプリが再生した音を `voxid` が入力として受け取る）: **`"Audio/Sink"`** を割り当て、`pw_stream` は `Direction::Input`（入力ポートを持つシンクノード）で接続する。
- `DeviceDirection::Output`（`OutputTargetKind::Virtual`、`voxid` がミックスした音を OBS Studio 等の他アプリへマイクとして供給する）: **`"Audio/Source"`** を割り当て、`pw_stream` は `Direction::Output`（出力ポートを持つソースノード）で接続する。

各仮想ノードには次の PipeWire プロパティを設定し、`StreamFlags::AUTOCONNECT` は**付与しない**（利用者が OBS やデスクトップの音声設定から明示的に選択できるようにするため）。

- `node.name`: 安定識別子 `"voxid.in.<id>"` または `"voxid.out.<id>"`（`DeviceId` ベースでリネーム時も不変）。
- `node.description` および `node.nick`: `SHM_DEVICE_NAME_MAX_BYTES`（128 バイト）の UTF-8 境界で切り詰めた表示名。
- `node.virtual`: `"true"`、`media.type`: `"Audio"`、`media.class`: `"Audio/Sink"` または `"Audio/Source"`。
- `audio.rate`: `"48000"`、`audio.channels`: `"2"`、`audio.position`: `"FL,FR"`、`node.latency`: `"<frames>/48000"`。

なお、本 ADR 採択時には [ADR 0107](0107-sync-virtual-devices-linux-and-windows-ci.md) および [ADR 0050](0050-sync-virtual-device-name-to-os.md) のステータス行を `adr-guard` の規則に沿って補足更新し、[crates/voxid-pipewire/tests/adr0107_pipewire_virtual_devices.rs](../../crates/voxid-pipewire/tests/adr0107_pipewire_virtual_devices.rs#L111) の検証を本 ADR の不変条件 `I1` に合わせて更新する（本提案段階では既存 ADR 本文を変更しない）。

### 3. 動的仮想ノードのライフサイクル、制御スレッド分離、および自動後始末

`voxid-pipewire` 内に非リアルタイムの制御ドライバ抽象 `PipeWireSessionDriver` を導入し、`native-pipewire` 有効時の実 `ThreadLoop` 実装（`NativePipeWireDriver`）と、デーモン未起動およびテスト用の `MockPipeWireDriver` を差し替え可能にする。
`PipeWireBackend` からは二重確保となる `MemoryAudioBackend` を完全に撤去し、`Arc<VirtualRingArena>` のみをスロット、状態（`device_state`）、有効化（`set_device_enabled`）、およびリアルタイム音声処理（`process_audio_block`）の単一真実源とする。

`NativePipeWireDriver` は `pipewire::thread_loop::ThreadLoopBox`（スレッド名 `voxid-pw-loop`）を 1 本起動し、ユーザー空間の PipeWire セッションソケット（`$XDG_RUNTIME_DIR/pipewire-0`、`PIPEWIRE_REMOTE` 対応）へ非特権で接続する。
`pipewire`（`0.9`）の `ContextBox`、`CoreRc`、`CoreListener`、`StreamBox`、および `StreamListener` はすべて `!Send` であるため、これらを `voxid-pw-loop` スレッド内のみに閉じ込め、制御スレッドの `NativePipeWireDriver` は `Send` な `pipewire::channel::Sender<PwControlCommand>`、`ThreadLoop` ハンドル、および共有警告キュー `Arc<Mutex<VecDeque<String>>>` のみを保持する。

`PipeWireBackend` の制御メソッド（`add_device`、`remove_device`、`rename_device`、`set_device_enabled`）および `Drop` は次の規則で動作する。

- `add_device`: `AudioFormat::is_valid()`（48 kHz ステレオ）と重複および容量上限（入力 32、出力 32）を検証し、`VirtualRingArena::allocate_slot` で固定の `slot_index` を割り当てたうえで `pw::stream::Stream` を `StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS` と `AudioInfoRaw`（`AudioFormat::F32LE` のインターリーブ `f32`、48,000 Hz、2 チャンネル、`FL` と `FR`）で接続する。ドライバの `create_node` が失敗した場合は `VirtualRingArena::release_slot` でスロットを解放してからエラーを返す。
- `rename_device`: `node.description` と `node.nick` を UTF-8 境界 128 バイト以内で更新する。`PipeWireSessionDriver::update_node_name(&mut self, id: DeviceId, new_name: &str) -> Result<NameUpdateOutcome, AudioBackendError>` を呼び出し、動的更新に成功した場合は `NameUpdateOutcome::UpdatedDynamically` を返す。`pipewire`（`0.9`）の高水準 `StreamRef` に動的プロパティ更新メソッドが無い場合や `pw_stream_update_properties` が拒否された場合は、非オーディオスレッド上で `pw_stream` を切断して再作成し、`NameUpdateOutcome::Reregistered { pipewire_node_id }` を返して `stable_node_id` と `slot_index` を維持したまま `pipewire_node_id` を更新し `reregister_count` を加算する（`MockPipeWireDriver` はモック自身が動的更新可否の設定を保持する）。
- `set_device_enabled`: [ADR 0090](0090-off-device-mutes-only-not-removed.md) に従いノード自体は OS 上に残したまま、`VirtualRingSlot::state` と `SharedRingHeader::active` を原子更新する（RT コールバック内で即座に無音化または読み捨てを行う）。
- `remove_device` および `Drop`: `remove_device` は `driver.remove_node(id)` による対象 `pw_stream` の切断および破棄と `VirtualRingArena::release_slot` によるスロット解放を行う。`PipeWireBackend::drop` は登録済み全 `DeviceId` を収集して各ノードに `self.driver.remove_node(id)` を呼び出した後、必ず `self.driver.shutdown()` を呼び出す。`NativePipeWireDriver::shutdown()` は `ThreadLoop::lock()` を保持しない状態で `pipewire::channel::Sender` へ終了コマンド（応答チャネル付き）を送り、`voxid-pw-loop` スレッド上で全 `!Send` ストリーム、`CoreRc`、および `ContextBox` を切断および破棄させた後に、ロック未保持のまま `ThreadLoop::stop()` を呼び出してソケットを閉じる。さらにプロセスが異常終了（`SIGKILL` 等）した場合でも、ソケット FD 切断を検知した PipeWire デーモンがクライアント所有ノードをすべて自動破棄するため、孤児デバイスを残さない。
- デーモン切断検知と警告ドレイン: PipeWire `Core` のエラーおよび切断イベントまたは `StreamState::Error` を検知した際は、`voxid-pw-loop` 上の非 RT イベントコールバックから登録済み仮想スロットの `SharedRingHeader::peer_alive` を `false` に、`VirtualRingSlot::state` を `DeviceLifecycleState::Faulted` に設定し、上限 64 件のリング状警告キュー `Arc<Mutex<VecDeque<String>>>` へ非致命警告を追加する（RT `process` コールバックではロックを取らない）。この警告は `AudioBackend::take_warnings(&mut self) -> Vec<String>`（既定実装は空ベクタ）を通じて `AudioEngineRuntime::take_backend_warnings` へドレインし、CLI 標準エラーと GUI `take_warnings()` へ伝播させる。

### 4. リアルタイム音声ブリッジ、決定論的スロット対応、起動順序、および [ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md) 統合

`voxid-pipewire` は `voxid` に依存するため、`crates/voxid/src/io.rs` が `voxid-pipewire` へ直接依存する循環参照を避ける。
そのため、`crates/voxid/src/backend/mod.rs`（または `crates/voxid/src/backend/virtual_arena.rs`）に、プロセス内ロックフリー領域を提供する `VirtualRingArena`（入力 32 スロットと出力 32 スロット、各 4,096 フレームの `OwnedSharedRing` を事前確保）を新設する。
各 `VirtualRingSlot` は `device_id: AtomicU32`、`state: AtomicU8`、および `ring: OwnedSharedRing` のみを持ち、`active` と `peer_alive` は `SharedRingHeader`（[crates/voxid/src/backend/ring.rs](../../crates/voxid/src/backend/ring.rs#L16-L32)）を単一の真実源として共有する。

#### 4-1. 決定論的な `DeviceId` と `slot_index` の対応とスロット不変性

[crates/voxid/src/config.rs](../../crates/voxid/src/config.rs#L2261-L2276) の `VoxidConfig::normalized` は設定 ID で `inputs` と `outputs` を並べ替え、`AudioEngineRuntime::allocate_virtual_device_id`（[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs#L672-L684)）は入出力共通カウンタから `DeviceId` を採番するため、構成配列の添字や `DeviceId.0` の値を直接 `slot_index` とみなすと、仮想デバイスの削除や辞書順で手前への追加によって既存デバイスの音声スロットがずれてしまう。
これを防ぐため、各 `VirtualRingSlot` に `device_id: AtomicU32`（空きは `VIRTUAL_SLOT_EMPTY = u32::MAX`）を持たせ、`PipeWireBackend::add_device` が確保した `slot_index`（`0..32`）をその `DeviceId` が削除されるまで固定する。

同時に `AudioEngineRuntime` は既存の `virtual_backend_devices`（`BTreeMap<(DeviceDirection, String), DeviceId>`）を `virtual_backend_device_ids(&self)` として公開し、`PlatformAudioIoDriver` は `set_virtual_device_ids` でその写像を保持する。
`VirtualRingIo::new` は設定配列の順次番号ではなく、`(direction, cfg.id)` から `DeviceId` を引き、さらに `VirtualRingArena::slot_index_for(direction, dev_id)` を引いて不変の `slot_index` へ結合する。

#### 4-2. 起動順序と再構成時の再接続

[crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1140-L1291) の `GuiEngineBridge::startup` は、現状 `io_driver` 起動後の [1289 行目](../../crates/voxid-gui/src/bridge.rs#L1289) で `attach_default_virtual_backend()` を呼んでいるため、起動直後の `VirtualRingIo` に `VirtualRingArena` を渡せない。
そこで Linux（`#[cfg(target_os = "linux")]`）では macOS と対称に、`io_driver` を生成および起動する**前**に `PipeWireBackend::open_default()` を実行して `virtual_ring_arena = Some(backend.virtual_ring_arena())` を取り出し、`runtime.attach_virtual_backend(Box::new(backend))` で初期仮想デバイスを登録して `runtime.virtual_backend_device_ids()` を確定させたうえで、`io_driver` へ `set_virtual_ring_arena` と `set_virtual_device_ids` を設定してから `start_driver_with_fallback` を開始する（起動後の重複呼び出しを避けるため、`bridge.attach_default_virtual_backend()` の後段呼び出しは Windows 専用または未接続時のみとする）。

また、`GuiEngineBridge` は `#[cfg(target_os = "linux")] virtual_ring_arena: Option<Arc<VirtualRingArena>>` を保持し、構造変更（`commit_config_on_runtime_with_crossfade` [runtime.rs](../../crates/voxid/src/engine/runtime.rs#L1348-L1385) および [bridge.rs](../../crates/voxid-gui/src/bridge.rs#L3611-L3619)）、設定再読込（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L6811-L6826)）、同期および非同期のバッファサイズ切替（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1980-L1995)、[L2037-L2105](../../crates/voxid-gui/src/bridge.rs#L2037-L2105)）、ならびにモニター障害復旧再起動（[bridge.rs](../../crates/voxid-gui/src/bridge.rs#L4401-L4404)）の全経路で `virtual_ring_arena` と最新の `runtime.virtual_backend_device_ids()` を `io_driver` へ再接続する。
同様に [crates/voxid-cli/src/engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L96-L105) の `prepare_daemon_io_driver` も Linux 向けに `virtual_ring_arena` と `virtual_device_ids` を受け取り、`run_daemon`（[engine_cmd.rs](../../crates/voxid-cli/src/engine_cmd.rs#L200-L216)）が `PipeWireBackend` から抽出した `virtual_ring_arena` と `runtime.virtual_backend_device_ids()` を `io_driver` 起動前に設定する。

#### 4-3. 音声データ経路（[ADR 0187](0187-fix-remaining-engine-io-and-bridge-state-bugs.md) 準拠）および [ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md) RT フック

`VirtualRingIo` は [ADR 0187](0187-fix-remaining-engine-io-and-bridge-state-bugs.md) で定めた `VirtualShmIo` 修正と完全に同一の RT 契約を採用し、構築時（非 RT スレッド）に `CaptureProducer`、`enabled: Arc<AtomicBool>`、および `reset_generation: Arc<AtomicU64>` を事前解決する。

- **仮想入力（`Audio/Sink`）経路**: PipeWire RT コールバック（`StreamListener::process`）が `dequeue_buffer` で得たインターリーブ `f32` サンプル（`AudioFormat::F32LE`、2 チャンネル）を、スロットが有効かつ `peer_alive == true` のときのみ `VirtualRingArena` の該当入力スロットへ `write_frames` で書き込む（無効または `Faulted` 時は `queue_buffer` のみ返却してリングへ書かない）。エンジン側の `VirtualRingIo::pump_inputs(&mut self, frames: usize)` は `pool` 引数を持たず、`!route.enabled.load(Ordering::Acquire)` または非アクティブ時はリング読込と `push_interleaved_frames` をスキップし、`reset_generation` の変化を検知したときだけ `route.producer.reset_for_reconnect(self.enable_fades)` を実行する。
- **仮想出力（`Audio/Source`）経路**: `AudioGraph` が生成した `out_bufs` を `VirtualRingIo::write_outputs_from_slices` が有効な出力スロットへ `write_frames` で書き込む（`!header.active.load(Ordering::Acquire)` または `Disabled` / `Faulted` のスロットには書かず `xrun_count` を増やさない）。PipeWire RT コールバックは出力バッファを取り出したうえで、まず `slot.load_state() == DeviceLifecycleState::Enabled` かつ `header.active.load(Ordering::Acquire)` かつ `header.peer_alive.load(Ordering::Acquire)` を確認し、無効または `Faulted` の場合は **`SharedRing::read_frames` を呼ばずに** `pw_buffer` を `0.0_f32` で埋めて `xrun_count` 増加を防ぐ。有効な場合のみ `SharedRing::read_frames` を呼び出し、アンダーラン時は `SharedRing::read_frames` の既存動作により残余サンプルを `0.0_f32` で埋め `xrun_count` を単調増加させる。
- **RT 制約と [ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md) 統合**: PipeWire `process` コールバックと `VirtualRingIo` の双方において、ヒープメモリの確保と解放、ミューテックスロック、ブロッキング I/O、および文字列操作を行わない。PipeWire データスレッドの RT 昇格については、`voxid-pipewire` 内のデータスレッド初回実行ヘルパ（`ensure_pipewire_rt_thread`）が `libc::pthread_getschedparam` で現在スレッドの方針を確認し、すでに `SCHED_FIFO` または `SCHED_RR`（PipeWire `module-rt` 等で昇格済み）である場合は `LinuxAudioWorkgroup::join` による上書きと解除を避けるため `RtWorkgroupGuard::enter` を呼ばずに維持し、`SCHED_OTHER` の場合のみ `enter_rt_thread` を呼んで `RtWorkgroupGuard<LinuxAudioWorkgroup>` をその PipeWire データスレッドの `thread_local!` へ保持する（制御スレッドへ移動してドロップすることは禁止する）。

### 5. 非特権縮退フォールバックと GUI プリフライト表示

依存の向きを正しく保つため、`native-pipewire` 有効時の `PipeWireBackend::open_default()` は `voxid::driver::inspect::inspect_pipewire_status()` を呼び出さず、`NativePipeWireDriver` 自身で PipeWire ソケット接続（`Core` 情報取得、短時間の接続タイムアウト付きで `voxid devices discover` 等がハングせず、終了時にスレッドを残さない）を試みて到達可否とサーバ版を直接判定する。
一方で、`voxid` クレート内の [crates/voxid/src/driver/inspect.rs](../../crates/voxid/src/driver/inspect.rs#L593-L620) の `inspect_pipewire_status()` は `native-pipewire` 無効時および CLI やプリフライト向けのフォールバック兼ソケット検査（または `voxid-cli` や `voxid-gui` から `voxid-pipewire` 製のプローブを注入できるプローブ境界の既定実装）として維持する。
`libpipewire` の不在、フィーチャー無効、または PipeWire デーモン未起動時は、`PipeWireBackend::open_default()` がパニックやエラー終了をせずインメモリ縮退モード（`is_daemon_connected() == false`）で初期化し、非致命の警告文字列を返す。

プリフライト診断と UI 文言は [ADR 0189](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md) および [ADR 0191](0191-windows-virtual-audio-driver-and-terminal-free-installer.md) と統一契約を結ぶ。

- [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L704-L709) の `PreflightWarning` に 5 つ目のバリアントとして `PipeWireUnavailable { reason: String }` を追加する。
- `evaluate_preflight`（[driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L723-L755)）は、設定内の仮想デバイス有無にかかわらず、`status.platform == Platform::Linux` かつ `matches!(status.pipewire, Some(PipeWireStatus::Unreachable { .. }))` であるとき常に `PreflightWarning::PipeWireUnavailable { reason }` を出力へ追加する。
- [crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L759-L776) には `format_preflight_warning_for(platform: Platform, warning: &PreflightWarning) -> String` と `format_preflight_warning_for_gui(platform: Platform, warning: &PreflightWarning) -> String` を実装し、既存の `format_preflight_warning(warning)` は `format_preflight_warning_for(Platform::current(), warning)` へ委譲する。GUI 用フォーマッタはどのプラットフォームでも `"sudo "` を含めず、Linux および Windows では `"Voxid.driver"` も含めない。
- [crates/voxid-gui/src/bridge.rs](../../crates/voxid-gui/src/bridge.rs#L1770-L1793) の `GuiEngineBridge::refresh_preflight` は `if self.platform == Platform::Linux` でガードしたうえで PipeWire 状態（接続中バックエンドの状態またはソケットフォールバック検査）を取得し、`collect_status` へ渡す（macOS 等の別プラットフォーム経路では Linux PipeWire 検査を実行しない）。
- [crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs#L2700-L2822) の `render_preflight_banner` は [2804 行目](../../crates/voxid-gui/src/app.rs#L2804) を `format_preflight_warning_for_gui(self.platform, warning)` へ切り替え、`match warning`（[2733-2798 行目](../../crates/voxid-gui/src/app.rs#L2733-L2798)）に網羅分岐 `PreflightWarning::PipeWireUnavailable { .. } => None` を追加する（バナー上部の `Refresh` ボタン `preflight-refresh` のみを提示し、`sudo` や端末起動ボタンを出さない）。

### 6. `ubuntu-latest` CI、リリースビルド、および手動デスクトップ検証

CI ワークフローとリリースワークフローにおける `native-pipewire` の検査範囲と、セッションマネージャ有無の境界を次のとおり分離する。

- [.github/workflows/ci.yml](../../.github/workflows/ci.yml#L91-L111) の `build-and-test`（`ubuntu-latest`）に `libpipewire-0.3-dev`、`libclang-dev`、および `pkg-config` の APT 導入を追加し、ヘッドレス `pipewire` と `pipewire-pulse` が稼働する状態で `cargo test --workspace --exclude voxid-gui` に加えて `cargo test -p voxid-pipewire --features native-pipewire`、`cargo test -p voxid-cli --features native-pipewire`、および `cargo clippy -p voxid-pipewire -p voxid-cli --features native-pipewire --all-targets -- -D warnings` を実行する。
- `ubuntu-latest` の `build-and-test` コンテナには `wireplumber` が存在しないため、CI 自動テストは (1) 実 `pipewire` デーモンへのノード登録（`Audio/Sink` と `Audio/Source`）、`node.description` と `node.nick` の変更、および `Drop` 後の完全消滅（`pw-dump` と `pw-cli ls Node` 検証）、(2) ポート露出時の `pw-link` スモーク接続、ならびに (3) `VirtualRingArena` と `VirtualRingIo` のループバックおよび RT フック安全性に責任範囲を限定する。`wireplumber` による自動セッション管理、`pipewire-pulse` 互換一覧、および OBS Studio での実機ストリーミングは受けいれ条件 `A6` の手動確認へ分離する。
- 既存の `lint` ジョブ（`native-pipewire` 無効、`libpipewire-0.3-dev` 不要）および `test-gui` ジョブ（既定フィーチャーのまま維持し、モックおよび `Platform::Linux` での `PipeWireUnavailable` バナー描画を検証）は現行どおり維持する。
- [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml#L65-L88) の Linux ターゲット（`x86_64-unknown-linux-gnu` および `aarch64-unknown-linux-gnu`）については、リリースバイナリとテストに `--features native-pipewire`（`voxid-gui` は `--features native-window,system-tray,native-pipewire`）を明示指定し、配布用 Linux バイナリがネイティブ PipeWire ノード生成を含むことを保証する。
- すべての新規自動テストは [ADR 0079](0079-zero-skipped-tests-budget.md) に従い `#[ignore]` を付けず、`0 skipped` を維持する。

## 実装しないこと

- Linux の物理オーディオデバイス入出力（`InputSourceKind::PhysicalDevice` と `OutputTargetKind::PhysicalDevice`）のネイティブ PipeWire や ALSA ストリーム化（仮想デバイスの範囲外であり別 ADR とする）。
- macOS `ShmArena`、`Voxid.driver`、および Windows `WindowsVirtualAudioBackend` の仕様変更。
- `zbus` を用いた `rtkit-daemon` 向け D-Bus 具象クライアントの `crates/voxid` 本体への同梱（[ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md) の境界を維持する）。
- `pw-loopback`、`pactl`、`sudo`、または GUI からの端末起動ダイアログによる仮想デバイス作成。
- `ubuntu-latest` CI コンテナへのフルデスクトップセッションマネージャ（`wireplumber`）や OBS Studio の組み込み。

## 型とデータ構造

[crates/voxid/src/backend/mod.rs](../../crates/voxid/src/backend/mod.rs)（または新設の `virtual_arena.rs`）に `VirtualRingArena` を追加し、`AudioBackend` に非致命警告ドレイン用の既定メソッドを追加する。

```rust
use core::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;
use crate::backend::ring::OwnedSharedRing;
use crate::backend::{
    AudioBackendError, DEFAULT_MAX_INPUTS, DEFAULT_MAX_OUTPUTS, DeviceDirection, DeviceId,
    DeviceLifecycleState,
};

/// 1 スロットあたりのリング容量（4,096 ステレオフレーム）。
pub const VIRTUAL_RING_FRAMES: usize = 4096;

/// 未割り当てスロットを表すセンチネル `DeviceId` 値。
pub const VIRTUAL_SLOT_EMPTY: u32 = u32::MAX;

/// ロックフリーな仮想デバイスの単一スロット。
/// `active` および `peer_alive` は `ring` 内の `SharedRingHeader` を単一の真実源とする。
pub struct VirtualRingSlot {
    pub device_id: AtomicU32,
    pub state: AtomicU8,
    pub ring: OwnedSharedRing,
}

/// エンジン (`PlatformAudioIoDriver`) とバックエンド (`PipeWireBackend`) 間で共有する
/// 事前確保済みスロットテーブル。
pub struct VirtualRingArena {
    pub inputs: Box<[VirtualRingSlot]>,
    pub outputs: Box<[VirtualRingSlot]>,
}

impl VirtualRingArena {
    #[must_use]
    pub fn new() -> Self;
    pub fn allocate_slot(
        &self,
        direction: DeviceDirection,
        id: DeviceId,
        enabled: bool,
    ) -> Result<usize, AudioBackendError>;
    pub fn release_slot(&self, direction: DeviceDirection, id: DeviceId) -> Option<usize>;
    #[must_use]
    pub fn slot_index_for(&self, direction: DeviceDirection, id: DeviceId) -> Option<usize>;
    #[must_use]
    pub fn slot(&self, direction: DeviceDirection, slot_index: usize) -> Option<&VirtualRingSlot>;
}

pub trait AudioBackend: Send {
    // 既存メソッドは維持
    fn take_warnings(&mut self) -> Vec<String> {
        Vec::new()
    }
}
```

[crates/voxid/src/engine/runtime.rs](../../crates/voxid/src/engine/runtime.rs) および [crates/voxid/src/io.rs](../../crates/voxid/src/io.rs) では、`DeviceId` と `slot_index` の決定論的結合および [ADR 0187](0187-fix-remaining-engine-io-and-bridge-state-bugs.md) 準拠の `VirtualRingIo` を定義する。

```rust
// crates/voxid/src/engine/runtime.rs
impl AudioEngineRuntime {
    #[must_use]
    pub fn virtual_backend_device_ids(&self) -> &std::collections::BTreeMap<(DeviceDirection, String), DeviceId>;
}

// crates/voxid/src/io.rs
#[cfg(target_os = "linux")]
struct VirtualRingRoute {
    bus_idx: usize,
    slot_idx: usize,
    producer: Option<CaptureProducer>,
    enabled: Arc<AtomicBool>,
    reset_generation: Arc<AtomicU64>,
    observed_generation: u64,
}

#[cfg(target_os = "linux")]
struct VirtualRingIo {
    arena: Arc<crate::backend::VirtualRingArena>,
    inputs: Vec<VirtualRingRoute>,
    outputs: Vec<VirtualRingRoute>,
    scratch: Vec<f32>,
    enable_fades: bool,
}

#[cfg(target_os = "linux")]
impl VirtualRingIo {
    fn new(
        arena: Arc<crate::backend::VirtualRingArena>,
        config: &VoxidConfig,
        max_frames: usize,
        pool: &CaptureBridgePool,
        device_ids: &std::collections::BTreeMap<(DeviceDirection, String), DeviceId>,
        input_enabled_flags: &[Option<Arc<AtomicBool>>],
        enable_fades: bool,
    ) -> (Self, usize);

    fn pump_inputs(&mut self, frames: usize);
    fn write_outputs_from_slices(&mut self, out_bufs: &[Vec<StereoFrame>], frames: usize);
}

#[cfg(not(target_arch = "wasm32"))]
impl PlatformAudioIoDriver {
    #[cfg(target_os = "linux")]
    pub fn set_virtual_ring_arena(&mut self, arena: Arc<crate::backend::VirtualRingArena>);

    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn virtual_ring_arena(&self) -> Option<&Arc<crate::backend::VirtualRingArena>>;

    #[cfg(target_os = "linux")]
    pub fn set_virtual_device_ids(
        &mut self,
        device_ids: std::collections::BTreeMap<(DeviceDirection, String), DeviceId>,
    );
}
```

[crates/voxid/src/driver/mod.rs](../../crates/voxid/src/driver/mod.rs#L704-L776) の `PreflightWarning` および統一フォーマッタ群を定義する。

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreflightWarning {
    DriverNotInstalled,
    DriverProtocolMismatch { driver: u32, engine: u32 },
    MicrophonePermissionNotAuthorized(MicrophonePermission),
    SystemAudioPermissionNotAuthorized(SystemAudioPermission),
    /// Linux PipeWire セッションへ接続できない場合の非致命縮退警告（sudo 不要）。
    PipeWireUnavailable { reason: String },
}

#[must_use]
pub fn format_preflight_warning_for(platform: Platform, warning: &PreflightWarning) -> String;

#[must_use]
pub fn format_preflight_warning_for_gui(platform: Platform, warning: &PreflightWarning) -> String;

#[must_use]
pub fn format_preflight_warning(warning: &PreflightWarning) -> String {
    format_preflight_warning_for(Platform::current(), warning)
}
```

`format_preflight_warning_for` と `format_preflight_warning_for_gui` における `PreflightWarning::PipeWireUnavailable { reason }` の出力契約は次のとおりとする。

| フォーマッタ | 出力契約 |
| --- | --- |
| `format_preflight_warning_for(_, PipeWireUnavailable { reason })` | `"voxid: warning: PipeWire audio session is unavailable ({reason}); virtual devices are running in in-app mode only (not exposed to the OS)"` |
| `format_preflight_warning_for_gui(_, PipeWireUnavailable { reason })` | `"PipeWire audio session is unavailable ({reason}). Virtual devices are running in in-app mode only and are not exposed to the OS. Start your PipeWire user session and click Refresh."` |

[crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs) では、`PipeWireSessionDriver`、`NameUpdateOutcome`、および `VirtualRingArena` を単一真実源とする `PipeWireBackend` を定義する。

```rust
#[cfg(target_os = "linux")]
pub mod linux {
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};
    use voxid::backend::{
        AudioBackendError, DeviceDirection, DeviceId, VirtualDeviceSpec, VirtualRingArena,
    };

    #[must_use]
    pub const fn media_class(direction: DeviceDirection) -> &'static str {
        match direction {
            DeviceDirection::Input => "Audio/Sink",
            DeviceDirection::Output => "Audio/Source",
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PipeWireNodeProperties {
        pub stable_node_id: u64,
        pub pipewire_node_id: Option<u32>,
        pub media_class: &'static str,
        pub node_description: String,
        pub node_nick: String,
        pub enabled: bool,
        pub reregister_count: u64,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NameUpdateOutcome {
        UpdatedDynamically,
        Reregistered { pipewire_node_id: Option<u32> },
    }

    /// 非リアルタイムスレッド上で PipeWire 仮想ノードを操作するドライバ境界。
    pub trait PipeWireSessionDriver: Send {
        fn is_connected(&self) -> bool;
        fn server_version(&self) -> Option<&str>;
        fn create_node(
            &mut self,
            spec: &VirtualDeviceSpec,
            stable_node_id: u64,
            slot_index: usize,
            arena: &Arc<VirtualRingArena>,
        ) -> Result<Option<u32>, AudioBackendError>;
        fn update_node_name(
            &mut self,
            id: DeviceId,
            new_name: &str,
        ) -> Result<NameUpdateOutcome, AudioBackendError>;
        fn set_node_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<(), AudioBackendError>;
        fn remove_node(&mut self, id: DeviceId) -> Result<(), AudioBackendError>;
        fn drain_warnings(&mut self) -> Vec<String>;
        fn shutdown(&mut self);
    }

    pub struct PipeWireNodeRecord {
        pub spec: VirtualDeviceSpec,
        pub slot_index: usize,
        pub props: PipeWireNodeProperties,
    }

    pub struct PipeWireBackend {
        arena: Arc<VirtualRingArena>,
        nodes: HashMap<DeviceId, PipeWireNodeRecord>,
        driver: Box<dyn PipeWireSessionDriver>,
        warnings: Arc<Mutex<VecDeque<String>>>,
        next_stable_node_id: u64,
        daemon_connected: bool,
    }

    impl Drop for PipeWireBackend {
        fn drop(&mut self) {
            let ids: Vec<DeviceId> = self.nodes.keys().copied().collect();
            for id in ids {
                let _ = self.driver.remove_node(id);
            }
            self.driver.shutdown();
        }
    }
}
```

## 不変条件

- `I1`: `media_class(DeviceDirection::Input)` は常に `"Audio/Sink"` を返し、`media_class(DeviceDirection::Output)` は常に `"Audio/Source"` を返す。
- `I2`: `add_device`、`rename_device`、`set_device_enabled`、および `remove_device` の直後において、`PipeWireBackend::list_devices()`、`node_properties(id)`、`VirtualRingArena` のスロット状態、および `PipeWireSessionDriver` の登録状態は一致し、動的リネーム不能時の再登録でも `stable_node_id` と `DeviceId` と `slot_index` は不変であり、他の仮想デバイスの削除や `VoxidConfig::normalized` の並べ替えによって既存デバイスの `slot_index` がずれない。
- `I3`: PipeWire リアルタイム `process` コールバックおよび `VirtualRingIo::pump_inputs` と `VirtualRingIo::write_outputs_from_slices` は、ヒープ確保、解放、およびミューテックスロックを行わず、無効化（`Disabled`）時は `SharedRing::read_frames` を呼ばずに `0.0_f32` を出力して `xrun_count` を増やさず、`Faulted` 時も `0.0_f32` の無音のみを出力し、再有効化時は `reset_generation` 検知によって古い状態を破棄する。
- `I4`: `remove_device`、デーモン切断、または `PipeWireBackend` の `Drop` 実行時において、`Drop` は全登録ノードへ `remove_node` と `shutdown` を順次実行し、`NativePipeWireDriver` は `voxid-pw-loop` 内で全 `!Send` オブジェクトを破棄した後にロック未保持で `ThreadLoop::stop()` を呼ぶためパニックやデッドロックを起こさず、デーモン切断時には残存スロットが `DeviceLifecycleState::Faulted` へ遷移し警告キューへ記録される。
- `I5`: PipeWire デーモン未起動、`libpipewire` 不在、または `native-pipewire` 無効の環境でも `PipeWireBackend::open_default()` は非致命の縮退モードで初期化を完了してハングせず、`evaluate_preflight` は仮想デバイス件数によらず `Platform::Linux` かつ `PipeWireStatus::Unreachable` で常に `PreflightWarning::PipeWireUnavailable` を返し、`format_preflight_warning_for` と `format_preflight_warning_for_gui` は `"sudo"` や `"pkexec"` や `"Voxid.driver"` を含まない。
- `I6`: ワークスペース既定構成（`native-pipewire` 無効）の `cargo clippy --workspace --all-targets` は `libpipewire-0.3-dev` なしで成功し、`ubuntu-latest` の `native-pipewire` 有効テストは `0 ignored` で通過し、PipeWire データスレッドが既に `SCHED_FIFO` または `SCHED_RR` である場合は `ensure_pipewire_rt_thread` が `RtWorkgroupGuard::enter` を実行せず方針を維持する。

境界となる入力に対する期待動作と対応する不変条件は次の表のとおりである。

| 入力 | 期待 | 不変条件 |
| --- | --- | --- |
| 仮想デバイス 0 件で `PipeWireBackend::open_default()` と `evaluate_preflight` を実行 | 登録ノード 0 件で初期化し、接続中なら警告なし、未接続なら `PipeWireUnavailable` を 1 件返す | I5 |
| `DeviceDirection::Input` と `DeviceDirection::Output` を各 1 件登録 | 入力は `media.class = "Audio/Sink"`、出力は `media.class = "Audio/Source"` として生成される | I1, I2 |
| デバイス `b` 稼働中に先頭順となる `a` を追加、または `a` を削除して `VoxidConfig::normalized` を適用 | `b` の `DeviceId` と `VirtualRingArena` 上の `slot_index` は変化せず、`VirtualRingIo` も元のスロットへ結合し続ける | I2 |
| 32 入力と 32 出力の上限に達した状態で 33 件目を追加 | `AudioBackendError::CapacityExceeded` を返し、既存 64 スロットと登録ノードを変更しない | I2 |
| 128 バイトを超えるマルチバイト UTF-8 名へ `rename_device`（動的更新無効） | UTF-8 境界で 128 バイト以内に切り詰めて再登録し、`NameUpdateOutcome::Reregistered` により `stable_node_id` と `slot_index` を維持したまま `reregister_count` を 1 増やす | I2 |
| 無効（`Disabled`）状態およびアンダーラン状態の出力スロットでコールバックを実行 | `Disabled` 時はヒープ確保 0 回で全サンプルが `0.0_f32` かつ `xrun_count` 不変、アンダーラン時は `0.0_f32` で埋め `xrun_count` が増加する | I3 |
| 稼働中に 1 デバイスを削除し、続けて `PipeWireBackend` を `Drop` | 削除時に該当ストリームのみ破棄され、`Drop` 時に全残余ノードの `remove_node` とロック未保持 `ThreadLoop::stop()` が完了し孤児ノードを残さない | I4 |
| デーモン切断イベントが発生した状態で出力コールバックと `take_warnings` を実行 | パニックせず全対象スロットが `Faulted` となり無音（`0.0_f32`）を返し、警告キューから警告文がドレインされる | I3, I4 |
| PipeWire デーモン未起動の Linux 環境で `evaluate_preflight` と `format_preflight_warning_for_gui` を実行 | `PipeWireUnavailable` を返し、出力に `"sudo"`、`"pkexec"`、および `"Voxid.driver"` を含まない | I5 |
| PipeWire データスレッドが `SCHED_FIFO` 状態で `ensure_pipewire_rt_thread` を実行 | `pthread_getschedparam` で既存 RT 方針を検出し、`RtWorkgroupGuard::enter` による上書きと解除を行わない | I6 |

## 受けいれ条件

- `A1`: [crates/voxid-pipewire/src/lib.rs](../../crates/voxid-pipewire/src/lib.rs) の `media_class` が `Input => "Audio/Sink"`、`Output => "Audio/Source"` に是正され、`native-pipewire` フィーチャー有効時に `pipewire`（`0.9`）を用いて PipeWire デーモン上に実ノードを動的に作成、名前更新、有効無効切替、および削除できること。
- `A2`: `VirtualRingArena`、`PlatformAudioIoDriver::set_virtual_ring_arena`、および決定論的 `DeviceId` 対応（`GuiEngineBridge::startup` と `prepare_daemon_io_driver` の起動順修正および再構成時再接続を含む）により、仮想入力（`Audio/Sink` から `AudioGraph`）と仮想出力（`AudioGraph` から `Audio/Source`）の音声交換が [ADR 0187](0187-fix-remaining-engine-io-and-bridge-state-bugs.md) 準拠のロックフリーかつゼロアロケーションで動作し、[ADR 0184](0184-windows-linux-rt-scheduling-and-ci-acceptance.md) の RT フックが既存 `SCHED_FIFO` や `SCHED_RR` を上書きせず TLS へ保持されること。
- `A3`: PipeWire デーモン未起動および利用不可時に `PipeWireBackend::open_default()` がハングせず非致命縮退モードで動作し、GUI プリフライトバナー（[crates/voxid-gui/src/app.rs](../../crates/voxid-gui/src/app.rs) の網羅分岐と `format_preflight_warning_for_gui`）および CLI 警告が `sudo` や `Voxid.driver` や端末操作を要求しないこと。
- `A4`: `ubuntu-latest` CI（[.github/workflows/ci.yml](../../.github/workflows/ci.yml)）でヘッドレス `pipewire` デーモンに対して `cargo test -p voxid-pipewire --features native-pipewire` と `cargo test -p voxid-cli --features native-pipewire` が `0 ignored` で通過し、`pw-dump` および `pw-cli ls Node` 上に `voxid` が作成した `Audio/Sink` と `Audio/Source` ノードの出現、リネーム、ポートまたはリンク確認、および消滅を確認できること。
- `A5`: 既存の `lint`（`native-pipewire` 無効、`libpipewire-0.3-dev` 不要）、`test-gui`、`wasm-web`、`wasi-test`、`windows-test`、および [.github/workflows/release-and-nightly.yml](../../.github/workflows/release-and-nightly.yml) の Linux `--features native-pipewire` ビルドとテストが通過すること。
- `A6`（手動受けいれ、完了まで `accepted-pending`）: `wireplumber` および `pipewire-pulse` が稼働する Linux デスクトップ実機上で、`voxid-gui` から仮想入力と仮想出力の追加、リネーム、無効化、および削除を端末および `sudo` なしで実行し、デスクトップ音声設定と OBS Studio に正しい方向で表示されて音声が疎通し、アプリ終了または `SIGKILL` 後に孤児ノードが残らないことをメンテナーが手作業で確かめること。

## テスト設計

テスト名は `adr` スキルの規則に従い、`adr0190_i<番号>_...` および `adr0190_a<番号>_...` とする。

- **モック、スロット対応、およびリングの単体テスト（Linux 常時実行、`native-pipewire` 不要）**:
  - `adr0190_i1_media_class_maps_input_to_sink_and_output_to_source`: `DeviceDirection::Input` が `"Audio/Sink"`、`DeviceDirection::Output` が `"Audio/Source"` にマップされることを検証する。
  - `adr0190_i2_mock_driver_syncs_add_rename_reregister_enable_remove`: `MockPipeWireDriver` を注入し、追加、128 バイト UTF-8 境界切り詰めリネーム、動的更新非対応時の `NameUpdateOutcome::Reregistered` と `stable_node_id` 維持、有効と無効の切替、削除、および 33 件目容量超過を検証する。
  - `adr0190_i2_a2_slot_mapping_survives_deletion_and_config_re_sorting`: デバイスの削除および `VoxidConfig::normalized` による並び順変化後も、残存デバイスの `DeviceId` と `VirtualRingArena` スロット添字、および `VirtualRingIo` の結合先が不変であることを検証する。
  - `adr0190_i3_a2_virtual_ring_bridge_roundtrip_and_zero_alloc`: `VirtualRingArena` と `PlatformAudioIoDriver`（`VirtualRingIo`）経由で仮想入力および仮想出力のフレーム往復、`Disabled` 時の `xrun_count` 非増加と `0.0_f32` 無音化、再有効化時の `reset_generation` リセット、ならびにカスタムアロケータ計測によるコールバック内ヒープ確保 0 回を検証する。
  - `adr0190_i4_drop_and_daemon_disconnect_cleanup_without_panic`: `PipeWireBackend` の `Drop` で全ノードの `remove_node` と `shutdown` が呼ばれること、およびデーモン切断通知時にスロットが `DeviceLifecycleState::Faulted` へ遷移し無音になり `take_warnings` から警告がドレインされることを検証する。
  - `adr0190_i5_a3_degraded_fallback_and_preflight_contain_no_sudo`: 仮想デバイス 0 件と 1 件以上の双方における `PipeWireStatus::Unreachable` 時の縮退動作、`PreflightWarning::PipeWireUnavailable` の生成、`format_preflight_warning_for` と `format_preflight_warning_for_gui` に `"sudo"`、`"pkexec"`、および `"Voxid.driver"` が含まれないこと、ならびに `GuiEngineBridge::refresh_preflight` のプラットフォームガードを検証する。
  - `adr0190_a2_startup_and_reload_preserve_virtual_ring_arena`: `GuiEngineBridge::startup`、`commit_config_on_runtime`、設定リロード、バッファサイズ変更、および `prepare_daemon_io_driver` で `io_driver` 起動前に `VirtualRingArena` と `virtual_device_ids` が接続され維持されることを検証する。
- **ヘッドレス実 PipeWire 結合テスト（`ubuntu-latest` CI、`#[cfg(all(target_os = "linux", feature = "native-pipewire"))]`）**:
  - `adr0190_i1_i2_i4_a1_a4_live_pipewire_creates_renames_and_removes_nodes`: 稼働中のヘッドレス `pipewire` デーモンへ `PipeWireBackend::open_default()` で接続し、`InputSourceKind::Virtual`（`Audio/Sink`）と `OutputTargetKind::Virtual`（`Audio/Source`）の動的追加、リネーム（`pw-dump` による `node.description` と `node.nick` の確認）、`pw-link` ポート確認、削除、および `Drop` 後のノード完全消滅（孤児ノード 0 件）とスレッド残留なしを検証する。
  - `adr0190_i6_a2_live_pipewire_rt_hook_preserves_scheduler_and_streams_audio`: 実 PipeWire 接続下で RT コールバック（`ensure_pipewire_rt_thread` 接続）がパニックせず、コンテナ権限不足時は `RtScheduleMode::Standard` へ安全フォールバックしつつ `VirtualRingArena` とのフレーム受け渡し経路が有効であり、`SCHED_FIFO` モック状態または設定時は既存ポリシーを上書きしないことを検証する。
- **手動検証手順（`A6`）**:
  1. `wireplumber` と `pipewire-pulse` が稼働する Linux デスクトップ実機で、`--features native-pipewire` 付きでビルドした `voxid-gui` を端末からではなくデスクトップランチャー等から起動する。
  2. 仮想入力と仮想出力を各 1 件以上追加し、デスクトップのサウンド設定と OBS Studio の音声ソースおよび出力先一覧へ期待どおりの方向で表示され、名前変更、無効化（無音化）、および削除が `sudo` や端末操作なしで反映されることを確かめる。
  3. 音声を流した状態でアプリ終了および `SIGKILL` 終了を行い、`pw-cli ls Node` 上に `voxid.in.*` および `voxid.out.*` の孤児ノードが残らないことを確かめる。

## トレードオフ

`pipewire` クレートを `default` に含めず `native-pipewire` フィーチャー配下へ分離する構成は、Linux で実ノード機能を有効化する際に `--features native-pipewire` の明示指定とビルド環境への `libpipewire-0.3-dev` および `libclang-dev` の導入を要求する。
しかし、この分離により CI の `lint` ジョブ、`test-gui` ジョブ、ならびに macOS、Windows、および WASI ターゲットへのビルド影響を完全に防ぎ、`build-and-test` と `release-and-nightly.yml` の Linux ビルドだけでネイティブバインディングを確実に検証できる。

また、プロセス内の `VirtualRingArena` を新設して `ShmArena` と分離する設計は、`voxid` 内に 2 種類の仮想リング構造を持つ負担がある。
その代わり、macOS のプロセス間共有メモリ（`shm_open`）プロトコルや `SHM_PROTOCOL_VERSION` を変更せずに、Linux では権限やファイルパスに依存しない単純なプロセス内ロックフリー共有と決定論的 `DeviceId` スロット管理を実現できる。

## 参考文献

- [ADR 0002: 仮想音声デバイスバックエンドの抽象化とプラットフォーム実装](0002-virtual-audio-device-backend.md)
- [ADR 0050: 仮想入出力デバイス名の OS（CoreAudio HAL / PipeWire）同期](0050-sync-virtual-device-name-to-os.md)
- [ADR 0079: テストスキップ数 0 件の予算](0079-zero-skipped-tests-budget.md)
- [ADR 0090: デバイス無効化時の無音化とノード保持](0090-off-device-mutes-only-not-removed.md)
- [ADR 0107: Linux および Windows 向け仮想入出力デバイスの同期統合および CI 検査](0107-sync-virtual-devices-linux-and-windows-ci.md)
- [ADR 0121: Windows および Linux の仮想および物理入出力デバイスの CI 検証](0121-ci-verify-windows-linux-audio-devices.md)
- [ADR 0183: キャプチャリング境界のクロスフェードおよび ASRC バースト平滑化](0183-capture-ring-crossfade-and-asrc-burst-smoothing.md)
- [ADR 0184: Windows MMCSS および Linux RTKit のリアルタイム優先度制御と CI 自動受けいれ検査](0184-windows-linux-rt-scheduling-and-ci-acceptance.md)
- [ADR 0185: デーモン稼働中の GUI 終了時におけるシステムトレイ常駐維持](0185-keep-tray-visible-on-gui-close-while-daemon-running.md)
- [ADR 0187: 残存する音声エンジン、I/O ドライバ、および状態同期バグの修正](0187-fix-remaining-engine-io-and-bridge-state-bugs.md)
- [ADR 0189: macOS .app バンドルパッケージング、GUI ドライバ更新および削除、および sudo 案内除去](0189-macos-app-bundle-driver-packaging-and-gui-uninstall.md)
- [ADR 0191: Windows 仮想オーディオドライバおよびターミナル非表示インストーラの設計](0191-windows-virtual-audio-driver-and-terminal-free-installer.md)
- PipeWire Project, *PipeWire Documentation: Streams (`pw_stream`)*, https://docs.pipewire.org/page_streams.html
- freedesktop.org, *`pipewire-rs` Rust bindings for PipeWire*, https://gitlab.freedesktop.org/pipewire/pipewire-rs
