#!/usr/bin/env bash
#
# Generate macOS app-icon (.icns) and menu-bar template assets from the
# source artwork in assets/.
#
# Outputs (default: target/brand-assets):
#   AppIcon.icns
#   MenuBarIcon.png       (1x, 18px high)
#   MenuBarIcon@2x.png    (2x, 36px high)
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${1:-${ROOT_DIR}/target/brand-assets}"
LOGO_SRC="${ROOT_DIR}/assets/logo.png"
ICON_SRC="${ROOT_DIR}/assets/icon.png"
RENDERER="${ROOT_DIR}/scripts/render-brand-assets.swift"

for tool in swift sips iconutil; do
    command -v "${tool}" >/dev/null 2>&1 || {
        echo "error: ${tool} is required to generate brand assets" >&2
        exit 1
    }
done

[[ -f "${LOGO_SRC}" ]] || { echo "error: missing ${LOGO_SRC}" >&2; exit 1; }
[[ -f "${ICON_SRC}" ]] || { echo "error: missing ${ICON_SRC}" >&2; exit 1; }

rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}/AppIcon.iconset"

echo "==> Rendering app icon"
swift "${RENDERER}" app-icon "${LOGO_SRC}" "${OUT_DIR}/AppIcon-1024.png" 1024

for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z "${size}" "${size}" "${OUT_DIR}/AppIcon-1024.png" \
        --out "${OUT_DIR}/AppIcon.iconset/icon_${size}x${size}.png" >/dev/null
    sips -z "${double}" "${double}" "${OUT_DIR}/AppIcon-1024.png" \
        --out "${OUT_DIR}/AppIcon.iconset/icon_${size}x${size}@2x.png" >/dev/null
done

iconutil -c icns "${OUT_DIR}/AppIcon.iconset" -o "${OUT_DIR}/AppIcon.icns"
rm -rf "${OUT_DIR}/AppIcon.iconset" "${OUT_DIR}/AppIcon-1024.png"

echo "==> Rendering menu bar icon"
swift "${RENDERER}" menu-bar "${ICON_SRC}" "${OUT_DIR}/MenuBarIcon.png" 18
swift "${RENDERER}" menu-bar "${ICON_SRC}" "${OUT_DIR}/MenuBarIcon@2x.png" 36

echo "==> Brand assets written to ${OUT_DIR}"
ls -lh "${OUT_DIR}"
