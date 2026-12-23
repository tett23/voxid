#!/bin/sh
set -eu

SCRIPT_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH='' cd -- "$SCRIPT_DIR/../.." && pwd)"

PROFILE="release"
OUT_DIR=""
TARGET=""
SKIP_BUILD=0

while [ "$#" -gt 0 ]; do
  case "$1" in
    --out-dir)
      if [ "$#" -lt 2 ]; then
        echo "error: --out-dir requires an argument" >&2
        exit 2
      fi
      OUT_DIR="$2"
      shift 2
      ;;
    --profile)
      if [ "$#" -lt 2 ]; then
        echo "error: --profile requires an argument" >&2
        exit 2
      fi
      PROFILE="$2"
      shift 2
      ;;
    --target)
      if [ "$#" -lt 2 ]; then
        echo "error: --target requires an argument" >&2
        exit 2
      fi
      TARGET="$2"
      shift 2
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift 1
      ;;
    -h|--help)
      echo "Usage: build-driver-bundle.sh [--out-dir <DIR>] [--profile <debug|release>] [--target <TRIPLE>] [--skip-build]"
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      exit 2
      ;;
  esac
done

case "$PROFILE" in
  debug|release) ;;
  *)
    echo "error: --profile must be debug or release (got: $PROFILE)" >&2
    exit 2
    ;;
esac

if [ -n "$TARGET" ]; then
  TARGET_PROFILE_DIR="$REPO_ROOT/target/$TARGET/$PROFILE"
else
  TARGET_PROFILE_DIR="$REPO_ROOT/target/$PROFILE"
fi

if [ -z "$OUT_DIR" ]; then
  OUT_DIR="$TARGET_PROFILE_DIR"
fi

if [ "$SKIP_BUILD" -eq 0 ]; then
  if [ "$PROFILE" = "release" ] && [ -n "$TARGET" ]; then
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-hal-driver --release --target "$TARGET"
  elif [ "$PROFILE" = "release" ]; then
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-hal-driver --release
  elif [ -n "$TARGET" ]; then
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-hal-driver --target "$TARGET"
  else
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-hal-driver
  fi
fi

DYLIB_PATH="$TARGET_PROFILE_DIR/libvoxid_hal_driver.dylib"
if [ ! -f "$DYLIB_PATH" ]; then
  echo "error: built dylib not found at $DYLIB_PATH" >&2
  exit 1
fi

STAGING_DIR="$OUT_DIR/.Voxid.driver.staging.$$"
FINAL_DIR="$OUT_DIR/Voxid.driver"

cleanup() {
  rm -rf "$STAGING_DIR"
}
trap cleanup EXIT

mkdir -p "$STAGING_DIR/Contents/MacOS"
cp "$DYLIB_PATH" "$STAGING_DIR/Contents/MacOS/Voxid"
chmod 755 "$STAGING_DIR/Contents/MacOS/Voxid"

if ! nm -gU "$STAGING_DIR/Contents/MacOS/Voxid" | grep -q "voxid_hal_plugin_factory"; then
  echo "error: voxid_hal_plugin_factory symbol not exported by $STAGING_DIR/Contents/MacOS/Voxid" >&2
  exit 1
fi

# The driver has its own version, separate from the workspace version (root ADR 0248).
VERSION="$(grep -m1 '^version' "$REPO_ROOT/crates/voxid-hal-driver/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
if [ -z "$VERSION" ]; then
  VERSION="0.1.0"
fi

cat > "$STAGING_DIR/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>English</string>
    <key>CFBundleExecutable</key>
    <string>Voxid</string>
    <key>CFBundleIdentifier</key>
    <string>com.github.tett23.voxid.driver</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Voxid</string>
    <key>CFBundlePackageType</key>
    <string>BNDL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>VoxidShmProtocolVersion</key>
    <integer>3</integer>
    <key>CFPlugInFactories</key>
    <dict>
        <key>4D2A1F00-7B8C-4D9E-A123-456789ABCDEF</key>
        <string>voxid_hal_plugin_factory</string>
    </dict>
    <key>CFPlugInTypes</key>
    <dict>
        <key>443ABAB8-E7B3-491A-B985-BEB9187030DB</key>
        <array>
            <string>4D2A1F00-7B8C-4D9E-A123-456789ABCDEF</string>
        </array>
    </dict>
</dict>
</plist>
EOF
chmod 644 "$STAGING_DIR/Contents/Info.plist"

codesign --force --deep --sign - "$STAGING_DIR"
codesign --verify --deep --strict "$STAGING_DIR"

rm -rf "$FINAL_DIR"
mv "$STAGING_DIR" "$FINAL_DIR"
trap - EXIT
echo "Built $FINAL_DIR"
