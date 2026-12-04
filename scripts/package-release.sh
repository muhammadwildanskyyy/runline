#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="${ROOT_DIR}/dist"
APP_SRC="${ROOT_DIR}/target/macos/Runline.app"
CLI_SRC="${ROOT_DIR}/target/aarch64-apple-darwin/release/runline"

rm -rf "${DIST_DIR}"
mkdir -p "${DIST_DIR}"

cp -R "${APP_SRC}" "${DIST_DIR}/Runline.app"
cp "${CLI_SRC}" "${DIST_DIR}/runline"
chmod +x "${DIST_DIR}/runline"

codesign --force --sign - "${DIST_DIR}/Runline.app"
codesign --force --sign - "${DIST_DIR}/runline"

echo "Packaged standalone release artifacts in ${DIST_DIR}:"
ls -lh "${DIST_DIR}"
