#!/bin/sh
set -eu

export COPYFILE_DISABLE=1
export COPY_EXTENDED_ATTRIBUTES_DISABLE=1

# Build macOS integrated installer package Voxid-macos-<arch>.pkg (root ADR 0202, 0217).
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

copy_tree() {
  if [ "$(uname -s)" = "Darwin" ]; then
    cp -R -X "$1" "$2"
  else
    cp -R "$1" "$2"
  fi
}

copy_tree "$APP_BUNDLE" "$APP_ROOT/Applications/Voxid.app"
# Preserve uninstall-voxid.sh already sealed inside signed Voxid.app (root ADR 0217).
if [ ! -f "$APP_ROOT/Applications/Voxid.app/Contents/Resources/uninstall-voxid.sh" ]; then
  mkdir -p "$APP_ROOT/Applications/Voxid.app/Contents/Resources"
  cp "$SCRIPT_DIR/uninstall-voxid.sh" "$APP_ROOT/Applications/Voxid.app/Contents/Resources/uninstall-voxid.sh"
  chmod 0755 "$APP_ROOT/Applications/Voxid.app/Contents/Resources/uninstall-voxid.sh"
fi
find "$APP_ROOT" -name '._*' -delete
find "$DRIVER_ROOT" -name '._*' -delete
find "$DAEMON_ROOT" -name '._*' -delete

# Write runtime postinstall scripts.
# IMPORTANT: root execution never reads $USER; console user is resolved strictly via stat -f %Su /dev/console.
cat > "$APP_SCRIPTS/postinstall" <<'EOF'
#!/bin/sh
set -eu

CONSOLE_USER="$(stat -f %Su /dev/console 2>/dev/null || true)"
if [ -n "$CONSOLE_USER" ] && [ "$CONSOLE_USER" != "root" ] && [ "$CONSOLE_USER" != "loginwindow" ]; then
  CONSOLE_UID="$(id -u "$CONSOLE_USER" 2>/dev/null || true)"
  if [ -n "$CONSOLE_UID" ] && [ -x /bin/launchctl ]; then
    for label in com.voxid.engine com.voxid.player; do
      /bin/launchctl asuser "$CONSOLE_UID" /bin/launchctl bootout "gui/$CONSOLE_UID/$label" >/dev/null 2>&1 || true
    done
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

WORK_TMP="$(mktemp -d "${TMPDIR:-/tmp}/voxid-pkg.XXXXXX")"
cleanup_work() {
  rm -rf -- "$WORK_TMP"
}
trap cleanup_work EXIT

normalize_odc_uid_gid() {
  python3 -c '
import sys

inp = sys.stdin.buffer
out = sys.stdout.buffer

def read_exact(n):
    chunks = []
    rem = n
    while rem > 0:
        b = inp.read(rem)
        if not b:
            break
        chunks.append(b)
        rem -= len(b)
    return b"".join(chunks)

while True:
    hdr = read_exact(76)
    if not hdr:
        break
    if len(hdr) < 76 or hdr[:6] != b"070707":
        out.write(hdr)
        while True:
            rest = inp.read(65536)
            if not rest:
                break
            out.write(rest)
        break
    namesize = int(hdr[59:65], 8)
    filesize = int(hdr[65:76], 8)
    hdr_norm = hdr[:24] + b"000000000000" + hdr[36:]
    name = read_exact(namesize)
    out.write(hdr_norm)
    out.write(name)
    if name == b"TRAILER!!!\x00":
        while True:
            rest = inp.read(65536)
            if not rest:
                break
            out.write(rest)
        break
    rem = filesize
    while rem > 0:
        chunk = inp.read(min(rem, 65536))
        if not chunk:
            break
        out.write(chunk)
        rem -= len(chunk)
'
}

repack_component_pkg() {
  comp_pkg="$1"
  comp_name="$(basename -- "$comp_pkg")"
  exp_dir="$WORK_TMP/exp-${comp_name}"
  pay_dir="$WORK_TMP/pay-${comp_name}"
  tmp_bom="$WORK_TMP/bom-${comp_name}.raw"
  bom_list="$WORK_TMP/bom-${comp_name}.list"
  clean_pkg="$WORK_TMP/clean-${comp_name}"

  rm -rf -- "$exp_dir" "$pay_dir" "$tmp_bom" "$bom_list" "$clean_pkg"
  mkdir -p "$pay_dir"

  pkgutil --expand "$comp_pkg" "$exp_dir"

  gzip -dc "$exp_dir/Payload" | (cd "$pay_dir" && cpio -idmu >/dev/null 2>&1)
  find "$pay_dir" -name '._*' -delete

  (cd "$pay_dir" && find . -print | COPYFILE_DISABLE=1 cpio -o --format odc 2>/dev/null) \
    | normalize_odc_uid_gid \
    | gzip -c > "$exp_dir/Payload"

  mkbom "$pay_dir" "$tmp_bom"
  lsbom "$tmp_bom" | awk -F'\t' 'BEGIN{OFS="\t"} NF>=3 {$3="0/0"} {print}' > "$bom_list"
  mkbom -i "$bom_list" "$exp_dir/Bom"

  if [ -f "$exp_dir/PackageInfo" ]; then
    file_count="$(lsbom -p f "$exp_dir/Bom" | wc -l | tr -d ' ')"
    sed -E "s/numberOfFiles=\"[0-9]+\"/numberOfFiles=\"${file_count}\"/" \
      "$exp_dir/PackageInfo" > "$exp_dir/PackageInfo.tmp"
    mv "$exp_dir/PackageInfo.tmp" "$exp_dir/PackageInfo"
  fi

  if [ -d "$exp_dir/Scripts" ]; then
    find "$exp_dir/Scripts" -name '._*' -delete
  fi

  COPYFILE_DISABLE=1 pkgutil --flatten "$exp_dir" "$clean_pkg"
  rm -rf -- "$comp_pkg"
  mv "$clean_pkg" "$comp_pkg"
}

verify_final_pkg() {
  pkg_file="$1"
  payload_list="$WORK_TMP/final-payload-files.txt"
  verify_exp="$WORK_TMP/verify-expanded"

  pkgutil --payload-files "$pkg_file" > "$payload_list"
  if ! grep -q "Contents/Resources/Voxid\.icns$" "$payload_list"; then
    echo "error: final pkg payload is missing Contents/Resources/Voxid.icns" >&2
    exit 1
  fi
  if grep -E '(^|/)\._' "$payload_list" >/dev/null 2>&1; then
    echo "error: AppleDouble entry found in final pkg payload-files" >&2
    grep -E '(^|/)\._' "$payload_list" >&2 || true
    exit 1
  fi

  rm -rf -- "$verify_exp"
  pkgutil --expand "$pkg_file" "$verify_exp"
  for comp_dir in "$verify_exp"/*.pkg; do
    [ -d "$comp_dir" ] || continue
    if [ -f "$comp_dir/Bom" ]; then
      if lsbom -p f "$comp_dir/Bom" | grep -E '(^|/)\._' >/dev/null 2>&1; then
        echo "error: AppleDouble entry found in Bom of $comp_dir" >&2
        exit 1
      fi
    fi
    if [ -f "$comp_dir/Payload" ]; then
      if gzip -dc "$comp_dir/Payload" | cpio -t 2>/dev/null | grep -E '(^|/)\._' >/dev/null 2>&1; then
        echo "error: AppleDouble entry found in Payload of $comp_dir" >&2
        exit 1
      fi
    fi
    if [ -d "$comp_dir/Scripts" ]; then
      if find "$comp_dir/Scripts" -name '._*' | grep -q .; then
        echo "error: AppleDouble entry found in Scripts of $comp_dir" >&2
        exit 1
      fi
    fi
  done
}

touch "$DRIVER_ROOT/Library/Application Support/voxid/pkg-markers/driver.enabled"
touch "$DAEMON_ROOT/Library/Application Support/voxid/pkg-markers/daemon.enabled"
find "$APP_ROOT" -name '._*' -delete
find "$DRIVER_ROOT" -name '._*' -delete
find "$DAEMON_ROOT" -name '._*' -delete

pkgbuild \
  --root "$APP_ROOT" \
  --scripts "$APP_SCRIPTS" \
  --identifier "$APP_PKG_ID" \
  --version "$VERSION" \
  --install-location "/" \
  --compression legacy \
  "$STAGE_DIR/VoxidApp.pkg"
repack_component_pkg "$STAGE_DIR/VoxidApp.pkg"

pkgbuild \
  --root "$DRIVER_ROOT" \
  --scripts "$DRIVER_SCRIPTS" \
  --identifier "$DRIVER_PKG_ID" \
  --version "$VERSION" \
  --install-location "/" \
  --compression legacy \
  "$STAGE_DIR/VoxidHalDriver.pkg"
repack_component_pkg "$STAGE_DIR/VoxidHalDriver.pkg"

pkgbuild \
  --root "$DAEMON_ROOT" \
  --scripts "$DAEMON_SCRIPTS" \
  --identifier "$DAEMON_PKG_ID" \
  --version "$VERSION" \
  --install-location "/" \
  --compression legacy \
  "$STAGE_DIR/VoxidDaemon.pkg"
repack_component_pkg "$STAGE_DIR/VoxidDaemon.pkg"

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

verify_final_pkg "$FINAL_PKG"

if [ -n "$NOTARY_PROFILE" ]; then
  if [ -z "$INSTALLER_IDENTITY" ]; then
    echo "warning: skipping notarization because --sign was not provided" >&2
  else
    xcrun notarytool submit "$FINAL_PKG" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$FINAL_PKG"
  fi
fi

echo "built: $FINAL_PKG"
