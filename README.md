# voxid

[日本語](README.ja.md)

`voxid` is a virtual audio device project for real-time voice conversion built with Rust and GPUI.
This repository is currently in the initial setup stage, and planned features are tracked in [docs/roadmap.md](docs/roadmap.md).

## Planned Scope

The project aims to provide a stereo virtual audio device with multiple inputs, multiple outputs, and real-time voice conversion for streaming apps such as OBS Studio as well as local Foley recording.
Planned features include a full multi-bus audio mixer (solo, per-bus send levels, Pre/Post Fader, DCA groups, sidechain ducking, delay offset, phase invert, snapshots, and LUFS/True Peak metering), an editable DSP pipeline (equalizer, noise reduction, noise suppression, noise gate, compressor, limiter, gain, voice conversion, and VST plugins), manual and dynamic voice conversion, multiple voice profiles, stereo panning, per-input bypass, audio recording, device management UI, 2D/3D waveform visualization, and Wasm/WASI support for trying the app directly in a web browser.
Details of the current state are in [docs/specifications.md](docs/specifications.md).

## Getting Started

Check and run the current Rust skeleton with Cargo.

```sh
cargo test
```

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
