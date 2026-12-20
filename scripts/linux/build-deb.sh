#!/bin/sh
set -eu

# Build Debian/Ubuntu package for Voxid (root ADR 0202).
# POSIX sh compatible. Does NOT invoke systemctl --user as root in postinst.

BIN_DIR=""
OUT_DIR="target/linux-packages"
VERSION="0.1.0"
ARCH="amd64"
CONTROL_ONLY=0

usage() {
  echo "Usage: build-deb.sh --bin-dir <DIR> [--out-dir <DIR>] [--version <VER>] [--arch <ARCH>] [--control-only]"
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
    --control-only)
      CONTROL_ONLY=1
      shift 1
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

PKG_ROOT="$OUT_DIR/deb-stage/voxid_${VERSION}_${ARCH}"
rm -rf -- "$PKG_ROOT"
mkdir -p \
  "$PKG_ROOT/DEBIAN" \
  "$PKG_ROOT/usr/bin" \
  "$PKG_ROOT/usr/share/applications" \
  "$PKG_ROOT/usr/lib/systemd/user"

if [ "$CONTROL_ONLY" -eq 0 ]; then
  cp "$BIN_DIR/voxid" "$PKG_ROOT/usr/bin/voxid"
  cp "$BIN_DIR/voxid-gui" "$PKG_ROOT/usr/bin/voxid-gui"
  chmod 0755 "$PKG_ROOT/usr/bin/voxid" "$PKG_ROOT/usr/bin/voxid-gui"
fi

cat > "$PKG_ROOT/DEBIAN/control" <<EOF
Package: voxid
Version: $VERSION
Section: sound
Priority: optional
Architecture: $ARCH
Depends: libc6, libpipewire-0.3-0
Recommends: pipewire, wireplumber, pipewire-pulse
Maintainer: Voxid Maintainers <maintainers@example.invalid>
Description: Virtual audio device, DSP mixer, and routing GUI
 Voxid provides dynamic virtual audio I/O nodes over PipeWire and a low-latency
 stereo mixer with optional user-level resident daemon support.
EOF

cat > "$PKG_ROOT/usr/share/applications/com.github.tett23.voxid.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Voxid
Comment=Virtual audio device and DSP mixer
Exec=/usr/bin/voxid-gui
Terminal=false
Categories=AudioVideo;Audio;Mixer;
StartupWMClass=voxid-gui
EOF

cat > "$PKG_ROOT/usr/lib/systemd/user/voxid-engine.service" <<'EOF'
[Unit]
Description=Voxid User-Level Audio Engine Daemon
After=pipewire.service

[Service]
Type=simple
ExecStart=/usr/bin/voxid engine serve --foreground
Restart=on-failure
RestartSec=2

[Install]
WantedBy=default.target
EOF

# Never run systemctl --user or touch user home directories as root.
cat > "$PKG_ROOT/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -eu
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
exit 0
EOF
chmod 0755 "$PKG_ROOT/DEBIAN/postinst"

cat > "$PKG_ROOT/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -eu
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
exit 0
EOF
chmod 0755 "$PKG_ROOT/DEBIAN/postrm"

sh -n "$PKG_ROOT/DEBIAN/postinst"
sh -n "$PKG_ROOT/DEBIAN/postrm"

if [ "$CONTROL_ONLY" -eq 1 ]; then
  echo "staged control tree: $PKG_ROOT"
  exit 0
fi

if ! command -v dpkg-deb >/dev/null 2>&1; then
  echo "error: dpkg-deb is required to build .deb" >&2
  exit 1
fi

DEB_OUT="$OUT_DIR/voxid_${VERSION}_${ARCH}.deb"
dpkg-deb --build --root-owner-group "$PKG_ROOT" "$DEB_OUT"
echo "built: $DEB_OUT"
