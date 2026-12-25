#!/usr/bin/env bash
# Usage: bash scripts/ci-linux-packages.sh key
#        bash scripts/ci-linux-packages.sh install <directory>
# Installs the Linux packages that the CI jobs need (docs/adr/0257-cache-linux-ci-packages.md).
# `key` prints the key and the key prefix of their cache, in the form of $GITHUB_OUTPUT.
# `install` uses the .deb files in the directory. When they are missing or not enough, it
# empties the directory and downloads the packages into it.
set -euo pipefail

packages=(
  pipewire
  pipewire-bin
  pipewire-pulse
  pulseaudio-utils
  libasound2-plugins
  libpipewire-0.3-dev
  libclang-dev
  pkg-config
)

fail() {
  printf 'ci-linux-packages: %s\n' "$1" >&2
  exit 1
}

print_key() {
  local hash prefix
  if command -v sha256sum > /dev/null; then
    hash=$(sha256sum < "$0")
  else
    hash=$(shasum -a 256 < "$0")
  fi
  prefix="linux-packages-${RUNNER_ARCH:-unknown}-${ImageOS:-unknown}-${hash%% *}-"
  printf 'key=%s%s\nprefix=%s\n' "$prefix" "${ImageVersion:-unknown}" "$prefix"
}

all_installed() {
  local package status
  for package in "${packages[@]}"; do
    status=$(dpkg-query -W -f '${db:Status-Status}' "$package") || return 1
    [[ "$status" == installed ]] || return 1
  done
}

# apt-get, unlike dpkg -i, changes nothing when a dependency is not met. The directory is its
# archive directory: it keeps the downloads there, and --no-download finds local files only there.
apt_install() {
  mkdir -p "$directory/partial"
  sudo apt-get install -y --no-install-recommends \
    -o "Dir::Cache::archives=$directory" -o APT::Keep-Downloaded-Packages=true "$@"
}

install_from_cache() {
  local debs=("$directory"/*.deb)
  [[ -e "${debs[0]}" ]] || return 1
  apt_install --no-download "${debs[@]}" && all_installed
}

install_from_origin() {
  rm -rf "$directory"
  mkdir -p "$directory"
  sudo apt-get update && apt_install "${packages[@]}" && all_installed
}

# Files that only root can read would make saving the cache fail.
clean_up() {
  sudo chown -R "$(id -u):$(id -g)" "$directory"
  rm -rf "$directory/partial" "$directory/lock"
}

case "${1-}" in
  key) print_key ;;
  install)
    [[ -n "${2-}" ]] || fail 'usage: ci-linux-packages.sh install <directory>'
    mkdir -p "$2"
    directory=$(cd "$2" && pwd)
    trap clean_up EXIT
    if install_from_cache; then
      echo 'Installed the packages from the cache.'
    else
      echo 'Downloading the packages.'
      install_from_origin || fail 'the packages could not be installed'
    fi
    ;;
  *) fail 'usage: ci-linux-packages.sh key | install <directory>' ;;
esac
