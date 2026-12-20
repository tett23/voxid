#!/bin/sh
set -eu

# Build RPM spec and package for Fedora/RHEL (root ADR 0202).
# POSIX sh compatible. Does NOT invoke systemctl --user as root.

BIN_DIR=""
OUT_DIR="target/linux-packages"
VERSION="0.1.0"
ARCH="x86_64"
SPEC_ONLY=0

usage() {
  echo "Usage: build-rpm.sh --bin-dir <DIR> [--out-dir <DIR>] [--version <VER>] [--arch <ARCH>] [--spec-only]"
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
    --spec-only)
      SPEC_ONLY=1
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

mkdir -p "$OUT_DIR"
SPEC_FILE="$OUT_DIR/voxid.spec"

cat > "$SPEC_FILE" <<EOF
Name:           voxid
Version:        $VERSION
Release:        1%{?dist}
Summary:        Virtual audio device, DSP mixer, and routing GUI
License:        MIT OR Apache-2.0
BuildArch:      $ARCH
Requires:       pipewire-libs
Recommends:     pipewire, wireplumber, pipewire-pulse

%description
Voxid provides dynamic virtual audio I/O nodes over PipeWire and a low-latency
stereo mixer with optional user-level resident daemon support.

%install
mkdir -p %{buildroot}/usr/bin %{buildroot}/usr/share/applications %{buildroot}/usr/lib/systemd/user
install -m 0755 "$BIN_DIR/voxid" %{buildroot}/usr/bin/voxid
install -m 0755 "$BIN_DIR/voxid-gui" %{buildroot}/usr/bin/voxid-gui
cat > %{buildroot}/usr/share/applications/com.github.tett23.voxid.desktop <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Voxid
Comment=Virtual audio device and DSP mixer
Exec=/usr/bin/voxid-gui
Terminal=false
Categories=AudioVideo;Audio;Mixer;
StartupWMClass=voxid-gui
DESKTOP
cat > %{buildroot}/usr/lib/systemd/user/voxid-engine.service <<'UNIT'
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
UNIT

%files
/usr/bin/voxid
/usr/bin/voxid-gui
/usr/share/applications/com.github.tett23.voxid.desktop
/usr/lib/systemd/user/voxid-engine.service
EOF

if [ "$SPEC_ONLY" -eq 1 ]; then
  echo "generated spec: $SPEC_FILE"
  exit 0
fi

if [ -z "$BIN_DIR" ]; then
  echo "error: --bin-dir <DIR> is required unless --spec-only is set" >&2
  exit 2
fi

if ! command -v rpmbuild >/dev/null 2>&1; then
  echo "warning: rpmbuild not found; spec generated at $SPEC_FILE" >&2
  exit 0
fi

RPM_TOP="$OUT_DIR/rpmbuild"
mkdir -p "$RPM_TOP/BUILD" "$RPM_TOP/RPMS" "$RPM_TOP/SOURCES" "$RPM_TOP/SPECS" "$RPM_TOP/SRPMS"
cp "$SPEC_FILE" "$RPM_TOP/SPECS/voxid.spec"
rpmbuild --define "_topdir $(CDPATH='' cd -- "$RPM_TOP" && pwd)" -bb "$RPM_TOP/SPECS/voxid.spec"
echo "built rpm under: $RPM_TOP/RPMS"
