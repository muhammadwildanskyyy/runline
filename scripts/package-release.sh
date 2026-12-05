#!/usr/bin/env bash
#
# Build a portable, self-contained macOS release of Runline:
#   dist/Runline-v<VERSION>-arm64.zip
#   dist/Runline-v<VERSION>-arm64.zip.sha256
#
# The archive contains Runline.app with the CLI embedded at
# Contents/MacOS/runline-cli, so a single Homebrew Cask can expose both the
# GUI and the `runline` command. Everything is ad-hoc signed, so no paid
# Apple Developer account or notarization is required.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

DIST_DIR="${ROOT_DIR}/dist"
RUST_TARGET="aarch64-apple-darwin"
RUST_TARGET_DIR="${ROOT_DIR}/target/${RUST_TARGET}/release"
APP_SRC="${ROOT_DIR}/target/macos/Runline.app"
CLI_SRC="${RUST_TARGET_DIR}/runline"
APP_NAME="Runline.app"
CLI_NAME="runline-cli"
ENTITLEMENTS="${ROOT_DIR}/macos-app/Runline.entitlements"

die() {
    echo "error: $*" >&2
    exit 1
}

# ---------------------------------------------------------------------------
# Resolve version: explicit argument > Cargo.toml > current git tag.
# ---------------------------------------------------------------------------
VERSION="${1:-}"
if [[ -z "${VERSION}" ]]; then
    VERSION="$(awk -F'"' '/^version = /{print $2; exit}' Cargo.toml)"
fi
if [[ -z "${VERSION}" ]]; then
    VERSION="$(git describe --tags --abbrev=0 2>/dev/null || true)"
fi
VERSION="${VERSION#v}"

[[ -n "${VERSION}" ]] || die "unable to determine version; pass one explicitly, e.g. ./scripts/package-release.sh 0.1.0"
[[ "${VERSION}" =~ ^[0-9A-Za-z][0-9A-Za-z._-]*$ ]] || die "invalid version: ${VERSION}"

export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"
export CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-always}"

echo "==> Packaging Runline v${VERSION} (${RUST_TARGET}, macOS ${MACOSX_DEPLOYMENT_TARGET}+)"

# ---------------------------------------------------------------------------
# Build Rust FFI library, Rust CLI, and the SwiftUI app in Release mode.
# `make app` regenerates UniFFI bindings, compiles the static Rust library,
# and assembles target/macos/Runline.app. Force ad-hoc signing for releases.
# ---------------------------------------------------------------------------
command -v make >/dev/null 2>&1 || die "make is required to build Runline"
command -v cargo >/dev/null 2>&1 || die "cargo is required to build Runline"
command -v swift >/dev/null 2>&1 || die "swift is required to build Runline"

if command -v rustup >/dev/null 2>&1; then
    rustup target list --installed 2>/dev/null | grep -qx "${RUST_TARGET}" \
        || rustup target add "${RUST_TARGET}"
fi

make APP_IDENTITY= app

[[ -d "${APP_SRC}" ]] || die "app bundle not found at ${APP_SRC}"
[[ -x "${CLI_SRC}" ]] || die "CLI binary not found at ${CLI_SRC}"

# ---------------------------------------------------------------------------
# Assemble the distributable app bundle.
# ---------------------------------------------------------------------------
rm -rf "${DIST_DIR}"
mkdir -p "${DIST_DIR}"

APP_DEST="${DIST_DIR}/${APP_NAME}"
CLI_DEST="${APP_DEST}/Contents/MacOS/${CLI_NAME}"
FRAMEWORKS_DIR="${APP_DEST}/Contents/Frameworks"

# ditto preserves symlinks, extended attributes, and bundle metadata.
ditto "${APP_SRC}" "${APP_DEST}"
install -m 0755 "${CLI_SRC}" "${CLI_DEST}"
mkdir -p "${FRAMEWORKS_DIR}"

# Keep the installed app's version in sync with the release version.
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${VERSION}" "${APP_DEST}/Contents/Info.plist" 2>/dev/null \
    || /usr/libexec/PlistBuddy -c "Add :CFBundleShortVersionString string ${VERSION}" "${APP_DEST}/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion ${VERSION}" "${APP_DEST}/Contents/Info.plist" 2>/dev/null \
    || /usr/libexec/PlistBuddy -c "Add :CFBundleVersion string ${VERSION}" "${APP_DEST}/Contents/Info.plist"

# ---------------------------------------------------------------------------
# Make the bundle relocation-safe:
#   * remove rpaths pointing at the build machine / Homebrew / CLT;
#   * bundle any non-system dylib and point to it via @rpath;
#   * add @executable_path/../Frameworks so embedded code is found after
#     Homebrew installs the app under /Applications (or the Caskroom).
# ---------------------------------------------------------------------------
system_library() {
    case "$1" in
        /System/*|/usr/lib/*|@rpath/*|@executable_path/*|@loader_path/*) return 0 ;;
        *) return 1 ;;
    esac
}

rpaths_of() {
    otool -l "$1" | awk '/cmd LC_RPATH/{getline; getline; print $2}'
}

deps_of() {
    otool -L "$1" | tail -n +2 | sed -e 's/^[[:space:]]*//' | awk '{print $1}'
}

relocate_binary() {
    local binary="$1"
    local dep base dest

    while IFS= read -r dep; do
        [[ -z "${dep}" ]] && continue
        system_library "${dep}" && continue
        [[ -f "${dep}" ]] || die "missing non-system dependency '${dep}' referenced by ${binary}"

        base="$(basename "${dep}")"
        dest="${FRAMEWORKS_DIR}/${base}"
        if [[ ! -f "${dest}" ]]; then
            echo "    bundling ${dep} -> Frameworks/${base}"
            cp -f "${dep}" "${dest}"
            chmod u+w "${dest}"
            install_name_tool -id "@rpath/${base}" "${dest}"
        fi
        install_name_tool -change "${dep}" "@rpath/${base}" "${binary}"
    done < <(deps_of "${binary}")

    # Drop build-machine / package-manager rpaths.
    while IFS= read -r rpath; do
        [[ -z "${rpath}" ]] && continue
        case "${rpath}" in
            /Users/*|/opt/homebrew/*|/usr/local/*|/Library/Developer/*)
                echo "    removing rpath ${rpath} from $(basename "${binary}")"
                install_name_tool -delete_rpath "${rpath}" "${binary}" 2>/dev/null || true
                ;;
        esac
    done < <(rpaths_of "${binary}")

    # Ensure embedded frameworks resolve relative to the executable.
    if ! rpaths_of "${binary}" | grep -qx "@executable_path/../Frameworks"; then
        install_name_tool -add_rpath "@executable_path/../Frameworks" "${binary}" 2>/dev/null || true
    fi
}

echo "==> Relocating embedded binaries"
for binary in "${APP_DEST}/Contents/MacOS/RunlineApp" "${CLI_DEST}"; do
    [[ -f "${binary}" ]] || die "expected binary not found: ${binary}"
    relocate_binary "${binary}"
done

# Also relocate anything that landed in Frameworks itself (defensive; the
# current build statically links the Rust core).
if find "${FRAMEWORKS_DIR}" -type f -name '*.dylib' -print -quit | grep -q .; then
    while IFS= read -r dylib; do
        relocate_binary "${dylib}"
    done < <(find "${FRAMEWORKS_DIR}" -type f -name '*.dylib')
fi

# Fail closed if any user/build-machine or package-manager dependency remains.
echo "==> Verifying relocation"
for binary in "${APP_DEST}/Contents/MacOS/RunlineApp" "${CLI_DEST}"; do
    bad_deps="$(deps_of "${binary}" | grep -E '^(/Users/|/opt/homebrew/|/usr/local/)' || true)"
    bad_rpaths="$(rpaths_of "${binary}" | grep -E '^(/Users/|/opt/homebrew/|/usr/local/|/Library/Developer/)' || true)"
    if [[ -n "${bad_deps}" || -n "${bad_rpaths}" ]]; then
        echo "${bad_deps}" >&2
        echo "${bad_rpaths}" >&2
        die "non-relocatable dependency or rpath remains in ${binary}"
    fi
done

# ---------------------------------------------------------------------------
# Ad-hoc sign (no Developer ID, no notarization).
# ---------------------------------------------------------------------------
echo "==> Ad-hoc signing"
xattr -cr "${APP_DEST}" 2>/dev/null || true
if find "${FRAMEWORKS_DIR}" -type f -name '*.dylib' -print -quit | grep -q .; then
    while IFS= read -r dylib; do
        codesign --force --sign - "${dylib}"
    done < <(find "${FRAMEWORKS_DIR}" -type f -name '*.dylib')
fi
codesign --force --sign - "${CLI_DEST}"
if [[ -f "${ENTITLEMENTS}" ]]; then
    codesign --force --deep --sign - --entitlements "${ENTITLEMENTS}" "${APP_DEST}"
else
    codesign --force --deep --sign - "${APP_DEST}"
fi
codesign --verify --deep --strict --verbose=2 "${APP_DEST}"

# ---------------------------------------------------------------------------
# Package. ditto (not zip) preserves symlinks and bundle metadata.
# ---------------------------------------------------------------------------
ZIP_NAME="Runline-v${VERSION}-arm64.zip"
ZIP_PATH="${DIST_DIR}/${ZIP_NAME}"

echo "==> Creating ${ZIP_NAME}"
ditto -c -k --sequesterRsrc --keepParent "${APP_DEST}" "${ZIP_PATH}"

(
    cd "${DIST_DIR}"
    shasum -a 256 "${ZIP_NAME}" > "${ZIP_NAME}.sha256"
)

echo "==> Release artifacts ready in ${DIST_DIR}"
ls -lh "${DIST_DIR}"
echo
echo "Version: ${VERSION}"
echo "SHA256:  $(awk '{print $1}' "${ZIP_PATH}.sha256")"
