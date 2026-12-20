#!/bin/sh
set -eu

# Build portable Linux tarball with unprivileged user install/uninstall helpers (root ADR 0202).
# POSIX sh compatible.

BIN_DIR=""
OUT_DIR="target/linux-packages"
VERSION="0.1.0"
ARCH="$(uname -m)"

usage() {
  echo "Usage: build-tarball.sh --bin-dir <DIR> [--out-dir <DIR>] [--version <VER>] [--arch <ARCH>]"
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --bin-dir)
      BIN_DIR="$2"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="$2"
      shift 2
      ;;
    --version)
      VERSION="$2"
      shift 2
      ;;
    --arch)
      ARCH="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      exit 2
      ;;
  esac
done

if [ -z "$BIN_DIR" ]; then
  echo "error: --bin-dir <DIR> is required" >&2
  exit 2
fi

PKG_NAME="voxid-${VERSION}-linux-${ARCH}"
STAGE_DIR="$OUT_DIR/tarball-stage/$PKG_NAME"
rm -rf -- "$STAGE_DIR"
mkdir -p "$STAGE_DIR/bin" "$STAGE_DIR/share/applications"

cp "$BIN_DIR/voxid" "$STAGE_DIR/bin/voxid"
cp "$BIN_DIR/voxid-gui" "$STAGE_DIR/bin/voxid-gui"
chmod 0755 "$STAGE_DIR/bin/voxid" "$STAGE_DIR/bin/voxid-gui"

cat > "$STAGE_DIR/share/applications/com.github.tett23.voxid.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Voxid
Comment=Virtual audio device and DSP mixer
Exec=voxid-gui
Terminal=false
Categories=AudioVideo;Audio;Mixer;
StartupWMClass=voxid-gui
EOF

cat > "$STAGE_DIR/install-user.sh" <<'EOF'
#!/bin/sh
set -eu

if [ "$(id -u)" -eq 0 ]; then
  echo "error: install-user.sh refuses to run as root; run as your normal desktop user" >&2
  exit 1
fi

SCRIPT_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
PREFIX="${VOXID_USER_PREFIX:-$HOME/.local}"
BIN_TARGET="$PREFIX/bin"
APP_TARGET="$PREFIX/share/applications"
mkdir -p "$BIN_TARGET" "$APP_TARGET"

# Stage before atomic rename so failed installs leave existing binaries intact (I3).
cp "$SCRIPT_DIR/bin/voxid" "$BIN_TARGET/.voxid.staging"
cp "$SCRIPT_DIR/bin/voxid-gui" "$BIN_TARGET/.voxid-gui.staging"
chmod 0755 "$BIN_TARGET/.voxid.staging" "$BIN_TARGET/.voxid-gui.staging"
mv "$BIN_TARGET/.voxid.staging" "$BIN_TARGET/voxid"
mv "$BIN_TARGET/.voxid-gui.staging" "$BIN_TARGET/voxid-gui"
cp "$SCRIPT_DIR/share/applications/com.github.tett23.voxid.desktop" "$APP_TARGET/com.github.tett23.voxid.desktop"
echo "installed to $PREFIX"
EOF
chmod 0755 "$STAGE_DIR/install-user.sh"

cat > "$STAGE_DIR/uninstall-user.sh" <<'EOF'
#!/bin/sh
set -eu

REMOVE_USER_DATA=0
for arg in "$@"; do
  case "$arg" in
    --remove-user-data) REMOVE_USER_DATA=1 ;;
    *)
      echo "error: unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

PREFIX="${VOXID_USER_PREFIX:-$HOME/.local}"
rm -f -- "$PREFIX/bin/voxid" "$PREFIX/bin/voxid-gui" "$PREFIX/share/applications/com.github.tett23.voxid.desktop"

RUNTIME_DIR="${VOXID_RUNTIME_DIR:-${XDG_RUNTIME_DIR:-/tmp}/voxid}"
STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/voxid"
UNIT_FILE="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/voxid-engine.service"
rm -f -- "$UNIT_FILE"
rm -rf -- "$RUNTIME_DIR" "$STATE_DIR"

if [ "$REMOVE_USER_DATA" -eq 1 ]; then
  CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/voxid"
  rm -rf -- "$CONFIG_DIR"
fi
echo "uninstalled from $PREFIX"
EOF
chmod 0755 "$STAGE_DIR/uninstall-user.sh"

sh -n "$STAGE_DIR/install-user.sh"
sh -n "$STAGE_DIR/uninstall-user.sh"

mkdir -p "$OUT_DIR"
TAR_OUT="$OUT_DIR/${PKG_NAME}.tar.gz"
tar -C "$OUT_DIR/tarball-stage" -czf "$TAR_OUT" "$PKG_NAME"
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum "$TAR_OUT" > "${TAR_OUT}.sha256"
elif command -v shasum >/dev/null 2>&1; then
  shasum -a 256 "$TAR_OUT" > "${TAR_OUT}.sha256"
fi
echo "built: $TAR_OUT"
