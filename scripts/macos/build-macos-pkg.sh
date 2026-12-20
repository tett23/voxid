#!/bin/sh
set -eu

# Build macOS integrated installer package Voxid-macos-<arch>.pkg (root ADR 0202).
# Compatible with BSD sh/sed/grep.
# Signing and notarization happen strictly at build time when configured.

SCRIPT_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH='' cd -- "$SCRIPT_DIR/../.." && pwd)"

APP_BUNDLE=""
OUT_DIR="$REPO_ROOT/target/pkg"
VERSION="0.1.0"
ARCH="$(uname -m)"
INSTALLER_IDENTITY="${VOXID_INSTALLER_IDENTITY:-}"
NOTARY_PROFILE="${VOXID_NOTARY_PROFILE:-}"
DRY_RUN=0

PRODUCT_ID="com.github.tett23.voxid.pkg"
APP_PKG_ID="com.github.tett23.voxid.pkg.app"
DRIVER_PKG_ID="com.github.tett23.voxid.pkg.driver"
DAEMON_PKG_ID="com.github.tett23.voxid.pkg.daemon"

usage() {
  echo "Usage: build-macos-pkg.sh --app <Voxid.app> [--out-dir <DIR>] [--version <VER>] [--arch <ARCH>] [--sign <IDENTITY>] [--notary-profile <PROFILE>] [--dry-run]"
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --app)
      APP_BUNDLE="$2"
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
    --sign)
      INSTALLER_IDENTITY="$2"
      shift 2
      ;;
    --notary-profile)
      NOTARY_PROFILE="$2"
      shift 2
      ;;
    --dry-run)
      DRY_RUN=1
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

if [ -z "$APP_BUNDLE" ]; then
  echo "error: --app <Voxid.app> is required" >&2
  exit 2
fi

if [ ! -d "$APP_BUNDLE" ]; then
  echo "error: app bundle not found: $APP_BUNDLE" >&2
  exit 1
fi

STAGE_DIR="$OUT_DIR/stage"
APP_ROOT="$STAGE_DIR/app-root"
APP_SCRIPTS="$STAGE_DIR/app-scripts"
DRIVER_ROOT="$STAGE_DIR/driver-root"
DRIVER_SCRIPTS="$STAGE_DIR/driver-scripts"
DAEMON_ROOT="$STAGE_DIR/daemon-root"
DAEMON_SCRIPTS="$STAGE_DIR/daemon-scripts"
DIST_XML="$STAGE_DIR/Distribution.xml"
UNSIGNED_PKG="$OUT_DIR/Voxid-macos-${ARCH}-unsigned.pkg"
FINAL_PKG="$OUT_DIR/Voxid-macos-${ARCH}.pkg"

rm -rf -- "$STAGE_DIR"
mkdir -p \
  "$APP_ROOT/Applications" \
  "$APP_SCRIPTS" \
  "$DRIVER_ROOT/Library/Application Support/voxid/pkg-markers" \
  "$DRIVER_SCRIPTS" \
  "$DAEMON_ROOT/Library/Application Support/voxid/pkg-markers" \
  "$DAEMON_SCRIPTS"

cp -R "$APP_BUNDLE" "$APP_ROOT/Applications/Voxid.app"
cp "$SCRIPT_DIR/uninstall-voxid.sh" "$APP_ROOT/Applications/Voxid.app/Contents/Resources/uninstall-voxid.sh"
chmod 0755 "$APP_ROOT/Applications/Voxid.app/Contents/Resources/uninstall-voxid.sh"

# Write runtime postinstall scripts.
# IMPORTANT: root execution never reads $USER; console user is resolved strictly via stat -f %Su /dev/console.
cat > "$APP_SCRIPTS/postinstall" <<'EOF'
#!/bin/sh
set -eu

CONSOLE_USER="$(stat -f %Su /dev/console 2>/dev/null || true)"
if [ -n "$CONSOLE_USER" ] && [ "$CONSOLE_USER" != "root" ] && [ "$CONSOLE_USER" != "loginwindow" ]; then
  CONSOLE_UID="$(id -u "$CONSOLE_USER" 2>/dev/null || true)"
  if [ -n "$CONSOLE_UID" ] && [ -x /bin/launchctl ]; then
    /bin/launchctl asuser "$CONSOLE_UID" /bin/launchctl bootout "gui/$CONSOLE_UID/com.voxid.engine" >/dev/null 2>&1 || true
  fi
fi
exit 0
EOF
chmod 0755 "$APP_SCRIPTS/postinstall"

cat > "$DRIVER_SCRIPTS/postinstall" <<'EOF'
#!/bin/sh
set -eu

VOXID_BIN="/Applications/Voxid.app/Contents/MacOS/voxid"
DRIVER_SRC="/Applications/Voxid.app/Contents/Resources/Voxid.driver"
if [ -x "$VOXID_BIN" ] && [ -d "$DRIVER_SRC" ]; then
  "$VOXID_BIN" driver install --bundle "$DRIVER_SRC"
fi
exit 0
EOF
chmod 0755 "$DRIVER_SCRIPTS/postinstall"

cat > "$DAEMON_SCRIPTS/postinstall" <<'EOF'
#!/bin/sh
set -eu

CONSOLE_USER="$(stat -f %Su /dev/console 2>/dev/null || true)"
VOXID_BIN="/Applications/Voxid.app/Contents/MacOS/voxid"
if [ -z "$CONSOLE_USER" ] || [ "$CONSOLE_USER" = "root" ] || [ "$CONSOLE_USER" = "loginwindow" ]; then
  exit 0
fi
CONSOLE_UID="$(id -u "$CONSOLE_USER" 2>/dev/null || true)"
if [ -n "$CONSOLE_UID" ] && [ -x "$VOXID_BIN" ] && [ -x /bin/launchctl ]; then
  /bin/launchctl asuser "$CONSOLE_UID" /usr/bin/su -m "$CONSOLE_USER" -c "\"$VOXID_BIN\" daemon install" >/dev/null 2>&1 || true
fi
exit 0
EOF
chmod 0755 "$DAEMON_SCRIPTS/postinstall"

cat > "$DIST_XML" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
  <title>Voxid</title>
  <options customize="always" require-scripts="false" hostArchitectures="arm64,x86_64"/>
  <choices-outline>
    <line choice="choiceApp"/>
    <line choice="choiceDriver"/>
    <line choice="choiceDaemon"/>
  </choices-outline>
  <choice id="choiceApp" title="Voxid Application" enabled="false" selected="true">
    <pkg-ref id="$APP_PKG_ID"/>
  </choice>
  <choice id="choiceDriver" title="Voxid Virtual Audio Driver (HAL)" selected="true">
    <pkg-ref id="$DRIVER_PKG_ID"/>
  </choice>
  <choice id="choiceDaemon" title="Start Background Audio Engine at Login" selected="false">
    <pkg-ref id="$DAEMON_PKG_ID"/>
  </choice>
  <pkg-ref id="$APP_PKG_ID" version="$VERSION" onConclusion="none">VoxidApp.pkg</pkg-ref>
  <pkg-ref id="$DRIVER_PKG_ID" version="$VERSION" onConclusion="none">VoxidHalDriver.pkg</pkg-ref>
  <pkg-ref id="$DAEMON_PKG_ID" version="$VERSION" onConclusion="none">VoxidDaemon.pkg</pkg-ref>
</installer-gui-script>
EOF

# Validate generated postinstall scripts syntax.
sh -n "$APP_SCRIPTS/postinstall"
sh -n "$DRIVER_SCRIPTS/postinstall"
sh -n "$DAEMON_SCRIPTS/postinstall"

if [ "$DRY_RUN" -eq 1 ]; then
  echo "dry-run: staged product=$PRODUCT_ID components=($APP_PKG_ID,$DRIVER_PKG_ID,$DAEMON_PKG_ID)"
  exit 0
fi

if ! command -v pkgbuild >/dev/null 2>&1 || ! command -v productbuild >/dev/null 2>&1; then
  echo "error: pkgbuild and productbuild are required on macOS to build .pkg" >&2
  exit 1
fi

touch "$DRIVER_ROOT/Library/Application Support/voxid/pkg-markers/driver.enabled"
touch "$DAEMON_ROOT/Library/Application Support/voxid/pkg-markers/daemon.enabled"

pkgbuild \
  --root "$APP_ROOT" \
  --scripts "$APP_SCRIPTS" \
  --identifier "$APP_PKG_ID" \
  --version "$VERSION" \
  --install-location "/" \
  "$STAGE_DIR/VoxidApp.pkg"

pkgbuild \
  --root "$DRIVER_ROOT" \
  --scripts "$DRIVER_SCRIPTS" \
  --identifier "$DRIVER_PKG_ID" \
  --version "$VERSION" \
  --install-location "/" \
  "$STAGE_DIR/VoxidHalDriver.pkg"

pkgbuild \
  --root "$DAEMON_ROOT" \
  --scripts "$DAEMON_SCRIPTS" \
  --identifier "$DAEMON_PKG_ID" \
  --version "$VERSION" \
  --install-location "/" \
  "$STAGE_DIR/VoxidDaemon.pkg"

productbuild \
  --distribution "$DIST_XML" \
  --package-path "$STAGE_DIR" \
  --identifier "$PRODUCT_ID" \
  --version "$VERSION" \
  "$UNSIGNED_PKG"

if [ -n "$INSTALLER_IDENTITY" ]; then
  productsign --sign "$INSTALLER_IDENTITY" "$UNSIGNED_PKG" "$FINAL_PKG"
  rm -f -- "$UNSIGNED_PKG"
else
  mv "$UNSIGNED_PKG" "$FINAL_PKG"
fi

if [ -n "$NOTARY_PROFILE" ]; then
  if [ -z "$INSTALLER_IDENTITY" ]; then
    echo "warning: skipping notarization because --sign was not provided" >&2
  else
    xcrun notarytool submit "$FINAL_PKG" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$FINAL_PKG"
  fi
fi

echo "built: $FINAL_PKG"
