#!/bin/sh
set -eu

# Generate assets/Voxid.icns from assets/icon.svg (root ADR 0217).
# Compatible with POSIX sh / BSD tools on macOS.

SCRIPT_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
REPO_ROOT="$(CDPATH='' cd -- "$SCRIPT_DIR/../.." && pwd)"

INPUT_SVG="$REPO_ROOT/assets/icon.svg"
OUTPUT_ICNS="$REPO_ROOT/assets/Voxid.icns"

usage() {
  echo "Usage: generate-icns.sh [--input <SVG>] [--output <ICNS>]"
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --input)
      if [ "$#" -lt 2 ]; then
        echo "error: --input requires an argument" >&2
        exit 2
      fi
      INPUT_SVG="$2"
      shift 2
      ;;
    --output)
      if [ "$#" -lt 2 ]; then
        echo "error: --output requires an argument" >&2
        exit 2
      fi
      OUTPUT_ICNS="$2"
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

if [ ! -f "$INPUT_SVG" ]; then
  echo "error: input SVG not found: $INPUT_SVG" >&2
  exit 1
fi

for tool in qlmanage sips iconutil; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "error: required tool not found: $tool" >&2
    exit 1
  fi
done

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/voxid-icns.XXXXXX")"
cleanup() {
  rm -rf -- "$TMP_DIR"
}
trap cleanup EXIT

qlmanage -t -s 1024 -o "$TMP_DIR" "$INPUT_SVG" >/dev/null 2>&1 || {
  echo "error: qlmanage failed to render $INPUT_SVG" >&2
  exit 1
}

BASE_PNG="$TMP_DIR/$(basename -- "$INPUT_SVG").png"
if [ ! -f "$BASE_PNG" ]; then
  echo "error: expected rendered PNG not found: $BASE_PNG" >&2
  exit 1
fi

ICONSET_DIR="$TMP_DIR/Voxid.iconset"
mkdir -p "$ICONSET_DIR"

sips -z 16 16 "$BASE_PNG" --out "$ICONSET_DIR/icon_16x16.png" >/dev/null
sips -z 32 32 "$BASE_PNG" --out "$ICONSET_DIR/icon_16x16@2x.png" >/dev/null
sips -z 32 32 "$BASE_PNG" --out "$ICONSET_DIR/icon_32x32.png" >/dev/null
sips -z 64 64 "$BASE_PNG" --out "$ICONSET_DIR/icon_32x32@2x.png" >/dev/null
sips -z 128 128 "$BASE_PNG" --out "$ICONSET_DIR/icon_128x128.png" >/dev/null
sips -z 256 256 "$BASE_PNG" --out "$ICONSET_DIR/icon_128x128@2x.png" >/dev/null
sips -z 256 256 "$BASE_PNG" --out "$ICONSET_DIR/icon_256x256.png" >/dev/null
sips -z 512 512 "$BASE_PNG" --out "$ICONSET_DIR/icon_256x256@2x.png" >/dev/null
sips -z 512 512 "$BASE_PNG" --out "$ICONSET_DIR/icon_512x512.png" >/dev/null
sips -z 1024 1024 "$BASE_PNG" --out "$ICONSET_DIR/icon_512x512@2x.png" >/dev/null

OUTPUT_DIR="$(dirname -- "$OUTPUT_ICNS")"
mkdir -p "$OUTPUT_DIR"
iconutil -c icns -o "$OUTPUT_ICNS" "$ICONSET_DIR"

echo "generated: $OUTPUT_ICNS"
