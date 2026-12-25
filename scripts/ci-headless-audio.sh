#!/usr/bin/env bash
# Usage: bash scripts/ci-headless-audio.sh
# Starts PipeWire with a virtual sink and a virtual source for the tests of a Linux CI job, and
# sets XDG_RUNTIME_DIR for the next steps
# (docs/adr/0121-ci-verify-windows-linux-audio-devices.md,
# docs/adr/0258-align-nightly-tests-with-ci-and-report-failures.md).
# The packages must be installed before (scripts/ci-linux-packages.sh).
set -euo pipefail

export XDG_RUNTIME_DIR=/tmp/voxid-ci-runtime
mkdir -p "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
echo "XDG_RUNTIME_DIR=$XDG_RUNTIME_DIR" >> "$GITHUB_ENV"

# Waits until a command succeeds, for 5 seconds at most.
wait_for() {
  for _ in $(seq 1 20); do
    "$@" > /dev/null 2>&1 && return
    sleep 0.25
  done
  "$@"
}

nohup pipewire > /tmp/pipewire.log 2>&1 &
wait_for pw-cli info 0
nohup pipewire-pulse > /tmp/pipewire-pulse.log 2>&1 &
wait_for pactl info

pactl load-module module-null-sink sink_name=voxid_ci_sink sink_properties=device.description=VoxidCISink
pactl load-module module-virtual-source source_name=voxid_ci_source master=voxid_ci_sink.monitor source_properties=device.description=VoxidCISource
pactl set-default-sink voxid_ci_sink || true
pactl set-default-source voxid_ci_source || true
pactl info
pactl list short sinks
pactl list short sources
