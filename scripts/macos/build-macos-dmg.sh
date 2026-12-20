#!/bin/sh
set -eu

export COPYFILE_DISABLE=1
export COPY_EXTENDED_ATTRIBUTES_DISABLE=1

# Build macOS auxiliary drag-and-drop installer Voxid-macos-<arch>.dmg (root ADR 0202, 0217).
# Compatible with BSD sh/sed/grep.

SCRIPT_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH='' cd -- "$SCRIPT_DIR/../.." && pwd)"

APP_BUNDLE=""
OUT_DIR="$REPO_ROOT/target/dmg"
ARCH="$(uname -m)"
VOLNAME="Voxid"
SIGN_IDENTITY="${VOXID_CODESIGN_IDENTITY:-}"
NOTARY_PROFILE="${VOXID_NOTARY_PROFILE:-}"
DRY_RUN=0

usage() {
  echo "Usage: build-macos-dmg.sh --app <Voxid.app> [--out-dir <DIR>] [--arch <ARCH>] [--sign <IDENTITY>] [--notary-profile <PROFILE>] [--dry-run]"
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
    --arch)
      ARCH="$2"
      shift 2
      ;;
    --sign)
      SIGN_IDENTITY="$2"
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

STAGE_DIR="$OUT_DIR/dmg-stage"
FINAL_DMG="$OUT_DIR/Voxid-macos-${ARCH}.dmg"

rm -rf -- "$STAGE_DIR"
mkdir -p "$STAGE_DIR"
if [ "$(uname -s)" = "Darwin" ]; then
  cp -R -X "$APP_BUNDLE" "$STAGE_DIR/Voxid.app"
else
  cp -R "$APP_BUNDLE" "$STAGE_DIR/Voxid.app"
fi
find "$STAGE_DIR" -name '._*' -delete
ln -s /Applications "$STAGE_DIR/Applications"

if [ "$DRY_RUN" -eq 1 ]; then
  echo "dry-run: staged DMG contents for $FINAL_DMG"
  exit 0
fi

rm -f -- "$FINAL_DMG"
if command -v diskutil >/dev/null 2>&1 && diskutil help image create from >/dev/null 2>&1; then
  diskutil image create from --format UDZO --volumeName "$VOLNAME" "$STAGE_DIR" "$FINAL_DMG"
elif command -v hdiutil >/dev/null 2>&1; then
  hdiutil create -volname "$VOLNAME" -srcfolder "$STAGE_DIR" -ov -format UDZO "$FINAL_DMG"
else
  echo "error: diskutil image create from or hdiutil is required on macOS to build .dmg" >&2
  exit 1
fi

if [ -n "$SIGN_IDENTITY" ] && [ "$SIGN_IDENTITY" != "-" ]; then
  codesign --force --sign "$SIGN_IDENTITY" --timestamp "$FINAL_DMG"
fi

if [ -n "$NOTARY_PROFILE" ]; then
  if [ -z "$SIGN_IDENTITY" ] || [ "$SIGN_IDENTITY" = "-" ]; then
    echo "warning: skipping DMG notarization because Developer ID identity was not provided" >&2
  else
    xcrun notarytool submit "$FINAL_DMG" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$FINAL_DMG"
  fi
fi

echo "built: $FINAL_DMG"
