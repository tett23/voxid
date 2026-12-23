#!/bin/sh
set -eu

export COPYFILE_DISABLE=1
export COPY_EXTENDED_ATTRIBUTES_DISABLE=1

SCRIPT_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH='' cd -- "$SCRIPT_DIR/../.." && pwd)"

PROFILE="release"
OUT_DIR=""
TARGET=""
SIGN_IDENTITY="${VOXID_CODESIGN_IDENTITY:--}"
if [ -z "$SIGN_IDENTITY" ]; then
  SIGN_IDENTITY="-"
fi
ENTITLEMENTS="${VOXID_MACOS_ENTITLEMENTS:-}"
ICON_PATH="${VOXID_MACOS_ICON:-$REPO_ROOT/assets/Voxid.icns}"
SKIP_BUILD=0

usage() {
  echo "Usage: build-app-bundle.sh [--out-dir <DIR>] [--profile <debug|release>] [--target <TRIPLE>] [--sign-identity <ID>] [--entitlements <PATH>] [--icon <PATH>] [--skip-build]"
}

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
    --sign-identity)
      if [ "$#" -lt 2 ]; then
        echo "error: --sign-identity requires an argument" >&2
        exit 2
      fi
      SIGN_IDENTITY="$2"
      shift 2
      ;;
    --entitlements)
      if [ "$#" -lt 2 ]; then
        echo "error: --entitlements requires an argument" >&2
        exit 2
      fi
      ENTITLEMENTS="$2"
      shift 2
      ;;
    --icon)
      if [ "$#" -lt 2 ]; then
        echo "error: --icon requires an argument" >&2
        exit 2
      fi
      ICON_PATH="$2"
      shift 2
      ;;
    --skip-build)
      SKIP_BUILD=1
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

case "$PROFILE" in
  debug|release) ;;
  *)
    echo "error: --profile must be debug or release (got: $PROFILE)" >&2
    exit 2
    ;;
esac

if [ -z "$SIGN_IDENTITY" ]; then
  SIGN_IDENTITY="-"
fi

if [ -n "$TARGET" ]; then
  BIN_DIR="$REPO_ROOT/target/$TARGET/$PROFILE"
else
  BIN_DIR="$REPO_ROOT/target/$PROFILE"
fi

if [ -z "$OUT_DIR" ]; then
  OUT_DIR="$BIN_DIR"
fi

if [ -n "$ENTITLEMENTS" ] && [ ! -f "$ENTITLEMENTS" ]; then
  echo "error: entitlements file not found at $ENTITLEMENTS" >&2
  exit 1
fi

if [ -z "$ICON_PATH" ] || [ ! -f "$ICON_PATH" ]; then
  echo "error: icon file not found at $ICON_PATH" >&2
  exit 1
fi

if [ "$SKIP_BUILD" -eq 0 ]; then
  if [ "$PROFILE" = "release" ] && [ -n "$TARGET" ]; then
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-gui --features native-window,system-tray --release --target "$TARGET"
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-cli --release --target "$TARGET"
    "$SCRIPT_DIR/build-driver-bundle.sh" --out-dir "$OUT_DIR" --profile "$PROFILE" --target "$TARGET"
  elif [ "$PROFILE" = "release" ]; then
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-gui --features native-window,system-tray --release
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-cli --release
    "$SCRIPT_DIR/build-driver-bundle.sh" --out-dir "$OUT_DIR" --profile "$PROFILE"
  elif [ -n "$TARGET" ]; then
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-gui --features native-window,system-tray --target "$TARGET"
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-cli --target "$TARGET"
    "$SCRIPT_DIR/build-driver-bundle.sh" --out-dir "$OUT_DIR" --profile "$PROFILE" --target "$TARGET"
  else
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-gui --features native-window,system-tray
    cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p voxid-cli
    "$SCRIPT_DIR/build-driver-bundle.sh" --out-dir "$OUT_DIR" --profile "$PROFILE"
  fi
else
  if [ -n "$TARGET" ]; then
    "$SCRIPT_DIR/build-driver-bundle.sh" --out-dir "$OUT_DIR" --profile "$PROFILE" --target "$TARGET" --skip-build
  else
    "$SCRIPT_DIR/build-driver-bundle.sh" --out-dir "$OUT_DIR" --profile "$PROFILE" --skip-build
  fi
fi

GUI_BIN="$BIN_DIR/voxid-gui"
CLI_BIN="$BIN_DIR/voxid"
DRIVER_BUNDLE="$OUT_DIR/Voxid.driver"

if [ ! -f "$GUI_BIN" ]; then
  echo "error: built voxid-gui binary not found at $GUI_BIN" >&2
  exit 1
fi
if [ ! -f "$CLI_BIN" ]; then
  echo "error: built voxid binary not found at $CLI_BIN" >&2
  exit 1
fi
if [ ! -d "$DRIVER_BUNDLE" ]; then
  echo "error: built Voxid.driver bundle not found at $DRIVER_BUNDLE" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"

STAGING_DIR="$OUT_DIR/.Voxid.app.staging.$$"
FINAL_DIR="$OUT_DIR/Voxid.app"

cleanup() {
  rm -rf "$STAGING_DIR"
}
trap cleanup EXIT

mkdir -p "$STAGING_DIR/Contents/MacOS" "$STAGING_DIR/Contents/Resources"

cp "$GUI_BIN" "$STAGING_DIR/Contents/MacOS/voxid-gui"
chmod 755 "$STAGING_DIR/Contents/MacOS/voxid-gui"

cp "$CLI_BIN" "$STAGING_DIR/Contents/MacOS/voxid"
chmod 755 "$STAGING_DIR/Contents/MacOS/voxid"

if [ "$(uname -s)" = "Darwin" ]; then
  cp -R -X "$DRIVER_BUNDLE" "$STAGING_DIR/Contents/Resources/Voxid.driver"
else
  cp -R "$DRIVER_BUNDLE" "$STAGING_DIR/Contents/Resources/Voxid.driver"
fi
find "$STAGING_DIR/Contents/Resources/Voxid.driver" -type d -exec chmod 755 {} +
find "$STAGING_DIR/Contents/Resources/Voxid.driver" -type f -exec chmod 644 {} +
if [ -d "$STAGING_DIR/Contents/Resources/Voxid.driver/Contents/MacOS" ]; then
  find "$STAGING_DIR/Contents/Resources/Voxid.driver/Contents/MacOS" -type f -exec chmod 755 {} +
fi

cp "$ICON_PATH" "$STAGING_DIR/Contents/Resources/Voxid.icns"
chmod 644 "$STAGING_DIR/Contents/Resources/Voxid.icns"

if [ -f "$SCRIPT_DIR/uninstall-voxid.sh" ]; then
  cp "$SCRIPT_DIR/uninstall-voxid.sh" "$STAGING_DIR/Contents/Resources/uninstall-voxid.sh"
  chmod 755 "$STAGING_DIR/Contents/Resources/uninstall-voxid.sh"
fi

VERSION="$(grep -m1 '^version' "$REPO_ROOT/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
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
    <key>CFBundleDisplayName</key>
    <string>Voxid</string>
    <key>CFBundleExecutable</key>
    <string>voxid-gui</string>
    <key>CFBundleIconFile</key>
    <string>Voxid.icns</string>
    <key>CFBundleIdentifier</key>
    <string>com.github.tett23.voxid</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Voxid</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.2</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSMicrophoneUsageDescription</key>
    <string>Voxid needs microphone access to capture physical audio inputs for live mixing and routing.</string>
    <key>NSAudioCaptureUsageDescription</key>
    <string>Voxid needs system audio recording access to capture application and system audio for live mixing and routing.</string>
</dict>
</plist>
EOF
chmod 644 "$STAGING_DIR/Contents/Info.plist"

find "$STAGING_DIR" -name '._*' -delete

# Sign inside-out: driver binary -> driver bundle -> CLI binary -> GUI binary -> app bundle.
sign_target() {
  target_path="$1"
  use_entitlements="$2"

  if [ "$SIGN_IDENTITY" = "-" ]; then
    if [ "$use_entitlements" -eq 1 ] && [ -n "$ENTITLEMENTS" ]; then
      codesign --force --sign - --entitlements "$ENTITLEMENTS" "$target_path"
    else
      codesign --force --sign - "$target_path"
    fi
  else
    if [ "$use_entitlements" -eq 1 ] && [ -n "$ENTITLEMENTS" ]; then
      codesign --force --options runtime --timestamp --entitlements "$ENTITLEMENTS" --sign "$SIGN_IDENTITY" "$target_path"
    else
      codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$target_path"
    fi
  fi
}

DRIVER_BIN="$STAGING_DIR/Contents/Resources/Voxid.driver/Contents/MacOS/Voxid"
if [ -f "$DRIVER_BIN" ]; then
  sign_target "$DRIVER_BIN" 0
fi
sign_target "$STAGING_DIR/Contents/Resources/Voxid.driver" 0
sign_target "$STAGING_DIR/Contents/MacOS/voxid" 1
sign_target "$STAGING_DIR/Contents/MacOS/voxid-gui" 1
# Signing the bundle signs its main executable (voxid-gui) again, so without the
# entitlements here that executable would lose them.
sign_target "$STAGING_DIR" 1

codesign --verify --deep --strict "$STAGING_DIR"

rm -rf "$FINAL_DIR"
mv "$STAGING_DIR" "$FINAL_DIR"
trap - EXIT
echo "Built $FINAL_DIR"
