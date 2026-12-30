# voxid

[日本語](README.ja.md)

`voxid` is a virtual audio device project for real-time voice conversion built with Rust and GPUI.
This repository is currently in the initial setup stage, and planned features are tracked in [docs/roadmap.md](docs/roadmap.md).

## Planned Scope

The project aims to provide a stereo virtual audio device with multiple inputs, multiple outputs, and real-time voice conversion for streaming apps such as OBS Studio as well as local Foley recording.
Planned features include a full multi-bus audio mixer (solo, per-bus send levels, Pre/Post Fader, DCA groups, sidechain ducking, delay offset, phase invert, snapshots, and LUFS/True Peak metering), an editable DSP pipeline (equalizer, neural noise suppression and acoustic echo cancellation via `VoiceIsolation`, noise suppression, noise gate, compressor, limiter, gain, reverb, voice conversion, and VST plugins), manual and dynamic voice conversion, multiple voice profiles, stereo panning, per-input bypass, audio recording, device management UI, 2D/3D waveform visualization, and Wasm/WASI support for trying the app directly in a web browser.
Details of the current state are in [docs/specifications.md](docs/specifications.md).

## Getting Started

The repository is a Cargo workspace with three crates: the core library `voxid` (`crates/voxid`), the command line interface `voxid` (`crates/voxid-cli`), and a skeleton of the desktop application `voxid-gui` (`crates/voxid-gui`).
Run the tests of the whole workspace with Cargo.

```sh
cargo test --workspace
```

Integration tests of `voxid-cli` must start `voxid` through `isolated_voxid` (`crates/voxid-cli/tests/common/mod.rs`), which keeps them away from your resident daemon, configuration, and logs ([root ADR 0224](docs/adr/0224-test-isolation-from-resident-daemon.md)).

The CLI stores its settings in a plain-text TOML file.
It uses `config.toml` in the current directory unless `--config <PATH>` or the `VOXID_CONFIG` environment variable points elsewhere.
The following commands add a device, list the devices, show the status, and start the headless loop after validating the configuration.

```sh
cargo run -p voxid-cli -- devices add --kind input --id mic-main --name "Main Mic"
cargo run -p voxid-cli -- devices list
cargo run -p voxid-cli -- status
cargo run -p voxid-cli -- run
cargo run -p voxid-cli -- daemon logs --lines 50
```

The resident daemon can run as a user-level OS service (LaunchAgent, `systemd --user`, or a Windows task), installed with `voxid daemon install`, together with the service of the player described below.
Run `voxid daemon install` again after updating Voxid by any means other than the macOS `.pkg`, which does it for you, so that the service definition matches the new version.
Updating with the macOS `.pkg` briefly interrupts all audio on the Mac only when the virtual audio driver has changed (`root ADR 0248`).
`Stop Engine & Quit` in the tray menu and `voxid daemon stop` stop the service until the next login (`root ADR 0242`).
`voxid daemon restart` fails without stopping the daemon when `config.toml` does not exist; add `--allow-missing-config` to restart with the defaults in memory, as the desktop GUI does (`root ADR 0244`).

Resident daemon logs default to `~/Library/Logs/voxid/` on macOS, `$XDG_STATE_HOME/voxid/` (or `~/.local/state/voxid/`) on Linux, and `%LOCALAPPDATA%\voxid\logs\` on Windows.
You can override the directory with `VOXID_LOG_DIR` or `[logging].dir` in `config.toml`, inspect logs with `voxid daemon logs` (`--lines`, `--follow`, `--bootstrap`, `--path`), or open them from the tray menu's `Open Logs` item.
In the desktop GUI, the top-bar audio status pill (`ACTIVE`, `DEGRADED`, `STOPPED`, `NOT RESPONDING`, or `STARTING`) meets the 24 px minimum target height and adds a warning icon with a `Fix >` cue when attention is needed. Clicking it opens a plain-language diagnosis and recovery modal with per-device actions (`Turn Off`, `Choose Another Device`, `Choose Audio File`, `Use Safer Buffer (512)` when below 512 frames, and OS-aware permission actions), plus a collapsible `Details / Advanced` section containing redacted technical diagnostics, driver settings, logs, and summary copy.
For accessibility (`root ADR 0199`, `root ADR 0200`), UI text scaling (`100%`–`200%`, persisted as `[ui_layout].ui_text_scale`) is available in `Settings -> Appearance` and via `Cmd/Ctrl + =/+`, `Cmd/Ctrl + -`, and `Cmd/Ctrl + 0`. Viewports narrower than `640 px` automatically reflow into a single-pane tabbed shell (`Channels`, `Workspace`, `Voice`, `BGM / SE`), and modals/toasts clamp and scroll inside the viewport. The GUI exposes window titles (`"Voxid"` / `"Voxid UI Catalog"`) and AccessKit roles/labels, supports `Tab`/`Shift+Tab` focus traversal with modal focus trapping and nested restoration, renders chain toasts inline so focused controls are never obscured, and provides single-pointer/keyboard alternatives for Foley selection ranges, pane splitters (`View` menu + arrow keys), channel ordering/grouping, and node editor panning/moving/grouping (context menus, `View` menu, and the single inline inspector).
The `BGM Deck` and `Foley Loops` panels show what is playing, including playback started with `voxid bgm play` (`root ADR 0238`). They show `PLAYER STOPPED` with `Start Player` after the player has ended, and `DAEMON OUTDATED` with `Restart Daemon` when the daemon is too old for the player.
Each Foley track can play once (`One Shot`) or repeat (`Loop`).
The bottom deck keeps long lists within their cards, and SE Queues opens with its controls and pads visible.
When the daemon does not answer for 3 seconds, the pill shows `NOT RESPONDING` and the GUI refuses changes until it answers again (`root ADR 0243`). While it opens or closes audio devices, the GUI keeps running and waits up to 60 seconds before showing `NOT RESPONDING`; other changes of the mixer made meanwhile take effect afterwards (`root ADR 0263`, `root ADR 0278`). If it does not recover, use `Restart Daemon` in the tray menu. When the daemon does not stop within a few seconds, the GUI asks whether to force the restart, which ends the daemon at once; a running recording can lose up to about 5 seconds at its end, and `voxid record repair` can recover part of them. On a server without a screen, run `voxid daemon restart --force` as the user of the daemon, with the same `VOXID_RUNTIME_DIR` (`root ADR 0255`). While the daemon is still starting, which can take a minute on a busy computer, the pill shows `STARTING` instead; wait for it to finish. `Restart Daemon` and `voxid daemon restart` then wait too, and do not stop it (`root ADR 0260`).
When the GUI starts before the daemon answers, it connects by itself once the daemon does (`root ADR 0253`). Changes made in the GUI before that are not kept.
To reduce CPU load when running alongside OBS or other capture software (`root ADR 0222`), waveform-only updates redraw just the waveform tracks, and `Settings -> Appearance -> Waveform refresh rate` lowers the waveform redraw rate from the default `30 fps` to `15 fps` or `10 fps` (persisted as `[ui_layout].waveform_refresh_rate`).

Long recordings automatically continue in numbered WAV files before a file reaches 4 GiB.
The first file keeps its usual name, and later files end in `-part-0002.wav`, `-part-0003.wav`, and so on.

While recording, the WAV header is updated every second, so a recording cut off by a crash stays playable up to the last update.
To recover the rest, or a recording left with a zero length by an earlier version, check it with `voxid record repair <FILE>...` and add `--write` to update the header in place.

### Audio files and the player

The tracks of the BGM deck, the foley loops, and the SE pads are played by a second program, the player, so that reading audio files never holds up the daemon ([root ADR 0262](docs/adr/0262-move-audio-file-playback-out-of-daemon.md)).
The GUI and the CLI start it when it is needed.
Its files are listed in `player.toml` next to `config.toml`. The first start of this version moves them there and keeps copies of the old files, with `.pre-adr0262.bak` added to their names.

`voxid player status` shows whether the player runs, which files it cannot read, and its HTTP port.
Playback over HTTP now goes to that port (19841 by default) instead of the port of the daemon, which refuses it and names the new address.
Set `enabled`, `port`, and `auth_token` under `[http]` in `player.toml`; the port and token take effect when the player starts again. The settings and the token of `[local_bridge]` are copied there once. Without an `auth_token`, a new token is made at every start, and `voxid player status --show-token` shows it.

To go back to an earlier version:

1. Quit the GUI, and run `voxid daemon stop`, which stops the player too.
2. Run `voxid player uninstall` if the services are installed. The earlier version does not know the service of the player.
3. Copy `config.toml.pre-adr0262.bak` over `config.toml`, and every file in `config-profiles.pre-adr0262.bak/`, if there is one, over the one of the same name in `config-profiles/`.
4. Rename `player.toml`, so that a later update moves the files again.
5. Install the earlier version, and run its `voxid daemon install` if you use the service.

Changes made after the update are not in the copies.
When the files were moved more than once, the copies without a number are the newest, and `config.toml.pre-adr0262.bak.1` and `config-profiles.pre-adr0262.bak.1/` are the oldest.
If `player.toml` was removed without the other steps, the files were copied again after their audio files had left them. The copies without a number then have no audio files; use the ones with the highest number that do.
A file that an earlier version writes after the move is copied with `.older-version.bak` added to its name before its audio files are removed.

The full list of commands and the configuration format are in [docs/specifications.md](docs/specifications.md).

In the node editor, groups with both `in` and `out` use `BYP` to pass audio through the group without processing it.
Groups with a port on only one side use `ON` and `OFF`.
A divider separates the group header from its ports. Gray edges show connections that the current routing cannot feed from an enabled audio source.
[Node group controls](docs/adr/0269-group-port-divider-bypass-and-inactive-edges.md) · [Routing colors](docs/adr/0274-gray-unreachable-downstream-audio-edges.md)

The top bar and menu bar label estimated audio latency and show the calculation in their details.
[Latency display](docs/adr/0275-label-estimated-audio-latency.md)

Zooming out preserves the spacing of node and group outlines.
At low zoom levels, the node editor uses a compact view when the full controls no longer fit.
An orange outline shows which node or group is selected.
[Node editor zoom](docs/adr/0273-keep-node-editor-cards-disjoint-when-zoomed-out.md)

### macOS Match Output

For high-rate physical outputs, Match Output uses the shorter playback period to size capture and ASRC buffering. At 192 kHz, a 512-frame hardware buffer maps to 128 frames at the engine's 48 kHz rate.
[Match Output period conversion](docs/adr/0285-match-macos-capture-to-physical-output-period.md)

On macOS, Match Output also uses a low-latency profile when a FOSTEX HP-A4 drives the graph at 44.1 kHz with a 512-frame hardware buffer and exactly one enabled System Audio input. The profile uses a 32-frame process tap and a 64-frame ASRC reserve. Voxid uses its standard buffering if the profile cannot start. The status bar continues to show estimated latency. [HP-A4 profile](docs/adr/0299-apply-validated-macos-system-audio-latency-profile.md)

### Linux real-time scheduling with RTKit

For virtual-only and headless configurations, the Linux daemon can request real-time priority for its audio timer thread from the system RealtimeKit service.
Install RTKit through your distribution and check that its Polkit policy allows real-time requests from the account and session that run the daemon.
If the request fails, the daemon continues through its scheduling fallbacks. Check `voxid daemon logs --bootstrap` for the startup diagnostic.

Check the service's maximum and your inherited limits before configuring the daemon.

```sh
busctl --system get-property org.freedesktop.RealtimeKit1 /org/freedesktop/RealtimeKit1 org.freedesktop.RealtimeKit1 RTTimeUSecMax
prlimit --pid "$$" --rttime
systemctl --user show voxid-engine.service -p LimitRTTIME -p LimitRTTIMESoft
```

Use a positive soft limit and a finite hard limit no greater than `RTTimeUSecMax`. Preserve any tighter inherited limits.
For example, if both the service and your inherited limits allow 100,000 µs, run `systemctl --user edit voxid-engine.service` and add this drop-in.

```ini
[Service]
LimitRTTIME=100000:100000
```

Apply the drop-in with `systemctl --user restart voxid-engine.service`.
For a standalone foreground daemon, start it as your usual user from a shell with the same limits.

```sh
prlimit --rttime=100000:100000 -- voxid --config config.toml run --foreground
```

Both settings are in microseconds. See [the Linux RTKit design](docs/adr/0268-linux-rtkit-system-bus.md) for details.

## Development Setup

This repository uses `adr-guard` to protect committed ADRs under `docs/adr/`.
Run the following command once per clone to enable the repository Git hooks.

```sh
git config core.hooksPath .githooks
```

## Documentation

The `docs/` directory holds specifications, roadmaps, and Architecture Decision Records (ADRs).
New features require an ADR in `docs/adr/` before implementation.

- [docs/specifications.md](docs/specifications.md): Current implemented behavior and repository structure.
- [docs/roadmap.md](docs/roadmap.md): Planned features and open decisions.
- [docs/adr/](docs/adr/): Architecture Decision Records.

## License

This project is licensed under the MIT License.
See [LICENSE](LICENSE) for details.
