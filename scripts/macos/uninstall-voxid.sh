#!/bin/sh
set -eu

# Integrated macOS uninstaller for Voxid (root ADR 0202).
# Compatible with BSD sh/sed/grep on macOS.
# Removes Voxid.app, Voxid.driver, user-level LaunchAgent, installer receipts,
# runtime sockets/locks, shared memory fallback, and logs.
# Preserves user config/profiles/assets unless --remove-user-data is passed.
# Never deletes ~/Downloads or external custom recording directories.

REMOVE_USER_DATA=0
DRY_RUN=0
VERIFY_ONLY=0
SKIP_PKGUTIL=0
SKIP_COREAUDIO=0
APP_PATH="${VOXID_APP_PATH:-/Applications/Voxid.app}"
HAL_DIR="${VOXID_HAL_DIR:-/Library/Audio/Plug-Ins/HAL}"
DRIVER_PATH="$HAL_DIR/Voxid.driver"
SHM_FALLBACK_PATH="${VOXID_SHM_FALLBACK_PATH:-/Library/Preferences/Audio/Data/voxid-shm-v1}"
USER_HOME="${HOME:-}"
RUNTIME_DIR="${VOXID_RUNTIME_DIR:-}"
LOG_DIR="${VOXID_LOG_DIR:-}"

usage() {
  echo "Usage: uninstall-voxid.sh [--remove-user-data] [--dry-run] [--verify-only] [--skip-pkgutil] [--skip-coreaudio]"
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --remove-user-data)
      REMOVE_USER_DATA=1
      shift 1
      ;;
    --dry-run)
      DRY_RUN=1
      shift 1
      ;;
    --verify-only)
      VERIFY_ONLY=1
      shift 1
      ;;
    --skip-pkgutil)
      SKIP_PKGUTIL=1
      shift 1
      ;;
    --skip-coreaudio)
      SKIP_COREAUDIO=1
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

if [ -z "$RUNTIME_DIR" ]; then
  UID_NUM="$(id -u)"
  RUNTIME_DIR="${TMPDIR:-/tmp}/voxid-$UID_NUM"
fi

if [ -z "$LOG_DIR" ] && [ -n "$USER_HOME" ]; then
  LOG_DIR="$USER_HOME/Library/Logs/voxid"
fi

LAUNCH_AGENT=""
PLAYER_AGENT=""
CONFIG_DIR=""
if [ -n "$USER_HOME" ]; then
  LAUNCH_AGENT="$USER_HOME/Library/LaunchAgents/com.voxid.engine.plist"
  PLAYER_AGENT="$USER_HOME/Library/LaunchAgents/com.voxid.player.plist"
  CONFIG_DIR="$USER_HOME/Library/Application Support/voxid"
fi

check_residuals() {
  found=0
  for p in "$APP_PATH" "$DRIVER_PATH" "$SHM_FALLBACK_PATH" "$RUNTIME_DIR" "$LOG_DIR" "$LAUNCH_AGENT" "$PLAYER_AGENT"; do
    if [ -n "$p" ] && [ -e "$p" ]; then
      echo "residual: $p"
      found=1
    fi
  done
  if [ "$REMOVE_USER_DATA" -eq 1 ] && [ -n "$CONFIG_DIR" ] && [ -e "$CONFIG_DIR" ]; then
    echo "residual: $CONFIG_DIR"
    found=1
  fi
  if [ "$found" -eq 0 ]; then
    echo "residual check: CLEAN"
    return 0
  fi
  echo "residual check: RESIDUALS_FOUND"
  return 1
}

if [ "$VERIFY_ONLY" -eq 1 ]; then
  check_residuals
  exit $?
fi

remove_item() {
  target="$1"
  if [ -z "$target" ]; then
    return 0
  fi
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "[dry-run] remove: $target"
    return 0
  fi
  if [ -e "$target" ] || [ -L "$target" ]; then
    rm -rf -- "$target"
    echo "removed: $target"
  fi
}

# 1. Stop the user-level LaunchAgents of the daemon and the player if present.
for agent in "$LAUNCH_AGENT" "$PLAYER_AGENT"; do
  if [ -z "$agent" ] || [ ! -e "$agent" ]; then
    continue
  fi
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "[dry-run] launchctl bootout gui/$(id -u) $agent"
  elif command -v launchctl >/dev/null 2>&1; then
    launchctl bootout "gui/$(id -u)" "$agent" >/dev/null 2>&1 || true
  fi
done

# 2. Remove LaunchAgent plists, app bundle, driver bundle, runtime files, SHM fallback, and logs.
remove_item "$LAUNCH_AGENT"
remove_item "$PLAYER_AGENT"
remove_item "$APP_PATH"
remove_item "$DRIVER_PATH"
remove_item "$RUNTIME_DIR/engine.sock"
remove_item "$RUNTIME_DIR/engine.lock"
remove_item "$RUNTIME_DIR/player.sock"
remove_item "$RUNTIME_DIR/player.lock"
remove_item "$RUNTIME_DIR"
remove_item "$SHM_FALLBACK_PATH"
remove_item "$LOG_DIR"

# 3. Reload coreaudiod when removing the system HAL driver.
if [ "$SKIP_COREAUDIO" -eq 0 ]; then
  if [ "$DRY_RUN" -eq 1 ]; then
    echo "[dry-run] /usr/bin/killall coreaudiod"
  elif [ -x /usr/bin/killall ]; then
    /usr/bin/killall coreaudiod >/dev/null 2>&1 || true
  fi
fi

# 4. Forget all Voxid installer package receipts.
if [ "$SKIP_PKGUTIL" -eq 0 ] && command -v pkgutil >/dev/null 2>&1; then
  PKG_IDS="$(pkgutil --pkgs='^com\.github\.tett23\.voxid\.' 2>/dev/null || true)"
  if [ -n "$PKG_IDS" ]; then
    for pkg_id in $PKG_IDS; do
      if [ "$DRY_RUN" -eq 1 ]; then
        echo "[dry-run] pkgutil --forget $pkg_id"
      else
        pkgutil --forget "$pkg_id" >/dev/null 2>&1 || true
      fi
    done
  fi
fi

# 5. Remove managed user data ONLY when explicitly requested.
#    ~/Downloads and external custom recording directories are never deleted.
if [ "$REMOVE_USER_DATA" -eq 1 ] && [ -n "$CONFIG_DIR" ]; then
  remove_item "$CONFIG_DIR"
elif [ -n "$CONFIG_DIR" ]; then
  echo "preserved: $CONFIG_DIR"
fi

if [ "$DRY_RUN" -eq 1 ]; then
  exit 0
fi

check_residuals
