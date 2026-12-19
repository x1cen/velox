#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "Usage: $0 <bin_path> <output_appimage_path>" >&2
  exit 2
fi

BIN_PATH="$1"
OUTPUT_PATH="$2"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

if [[ ! -f "$BIN_PATH" ]]; then
  echo "error: binary not found: $BIN_PATH" >&2
  exit 1
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

APPDIR="$WORK_DIR/Velox.AppDir"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
  "$APPDIR/usr/share/icons/hicolor/scalable/apps"

cp "$BIN_PATH" "$APPDIR/usr/bin/velox"
chmod +x "$APPDIR/usr/bin/velox"

cat > "$APPDIR/AppRun" << 'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/velox" "$@"
EOF
chmod +x "$APPDIR/AppRun"

cp "$REPO_ROOT/packaging/linux/velox.desktop" "$APPDIR/velox.desktop"
cp "$REPO_ROOT/packaging/linux/velox.desktop" "$APPDIR/usr/share/applications/velox.desktop"
cp "$REPO_ROOT/assets/velox-icon-256.png" "$APPDIR/velox.png"
cp "$REPO_ROOT/assets/velox-icon-256.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/velox.png"
cp "$REPO_ROOT/assets/velox-icon.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/velox.svg"
ln -s "velox.png" "$APPDIR/.DirIcon"

TOOL="${APPIMAGETOOL:-}"
if [[ -z "$TOOL" ]]; then
  CACHE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/velox-build"
  mkdir -p "$CACHE_DIR"
  TOOL="$CACHE_DIR/appimagetool-x86_64.AppImage"
  if [[ ! -x "$TOOL" ]]; then
    echo "Downloading appimagetool..."
    curl -fsSL \
      "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage" \
      -o "$TOOL"
    chmod +x "$TOOL"
  fi
fi

mkdir -p "$(dirname "$OUTPUT_PATH")"
ARCH=x86_64 "$TOOL" --appimage-extract-and-run --no-appstream "$APPDIR" "$OUTPUT_PATH"
chmod +x "$OUTPUT_PATH"
echo "Built AppImage: $OUTPUT_PATH"
