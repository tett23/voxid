#!/usr/bin/env bash
# Usage: bash scripts/ci-rust-toolchain.sh [--latest] [<target>...]
# Leaves only the toolchain of rust-toolchain.toml, or only the latest stable with --latest, and
# adds the targets. rust-cache puts every installed toolchain and every CARGO* variable into its
# key, so both must not depend on the runner image
# (docs/adr/0256-pin-rust-and-warm-ci-caches.md). It removes toolchains: run it only on CI.
set -euo pipefail

# Set only on GitHub Actions. Checked first, so that a run by hand removes nothing.
: "${GITHUB_ENV:?this script removes the installed toolchains and runs only on GitHub Actions}"

# Otherwise `rustup toolchain list` installs the pinned toolchain as well.
export RUSTUP_AUTO_INSTALL=0

installed() {
  rustup toolchain list --quiet | tr -d '\r' | sed '/^no installed toolchains/d; s/ .*//'
}

latest=false
if [[ "${1-}" == --latest ]]; then
  latest=true
  shift
fi

for toolchain in $(installed); do
  rustup toolchain uninstall "$toolchain"
done

if "$latest"; then
  rustup toolchain install stable --profile minimal --no-self-update
  rustup override set stable
else
  rustup toolchain install --no-self-update
fi
if (( $# > 0 )); then
  rustup target add "$@"
fi

toolchains=$(installed)
if [[ -z "$toolchains" || "$toolchains" == *$'\n'* ]]; then
  printf 'ci-rust-toolchain: expected one toolchain, found: %s\n' "${toolchains//$'\n'/, }" >&2
  exit 1
fi

# The values that dtolnay/rust-toolchain sets.
if [[ -n "${USERPROFILE-}" ]]; then
  cargo_home="$USERPROFILE\\.cargo"
else
  cargo_home="$HOME/.cargo"
fi
{
  printf 'CARGO_HOME=%s\n' "${CARGO_HOME:-$cargo_home}"
  printf 'CARGO_INCREMENTAL=%s\n' "${CARGO_INCREMENTAL-0}"
  printf 'CARGO_TERM_COLOR=%s\n' "${CARGO_TERM_COLOR-always}"
} >> "$GITHUB_ENV"
