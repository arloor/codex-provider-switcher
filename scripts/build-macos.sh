#!/usr/bin/env bash
set -euo pipefail

TARGET="${1:?Usage: build-macos.sh <rust-target> <arch-label> <expected-version>}"
ARCH_LABEL="${2:?Usage: build-macos.sh <rust-target> <arch-label> <expected-version>}"
EXPECTED_VERSION="${3:?Usage: build-macos.sh <rust-target> <arch-label> <expected-version>}"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

echo "==> Building codex-provider-switcher for ${TARGET}..."
cargo build --release --target "${TARGET}"

BIN_PATH="${REPO_ROOT}/target/${TARGET}/release/codex-provider-switcher"
if [[ ! -f "${BIN_PATH}" ]]; then
  echo "::error::Release binary not found: ${BIN_PATH}"
  exit 1
fi

# Verify -V and --version on native or Rosetta-compatible binaries
HOST_ARCH="$(uname -m)"
if [[ "${TARGET}" == "aarch64-apple-darwin" && "${HOST_ARCH}" == "arm64" ]] || \
   [[ "${TARGET}" == "x86_64-apple-darwin" && ( "${HOST_ARCH}" == "x86_64" || "$(arch -x86_64 /usr/bin/true 2>/dev/null && echo ok || true)" == "ok" ) ]]; then
  SHORT_VER="$("${BIN_PATH}" -V)"
  LONG_VER="$("${BIN_PATH}" --version)"
  echo "    -V        : ${SHORT_VER}"
  echo "    --version : ${LONG_VER}"
  if [[ "${SHORT_VER}" != "${EXPECTED_VERSION}" ]]; then
    echo "::error::Version mismatch: expected '${EXPECTED_VERSION}', got '${SHORT_VER}'"
    exit 1
  fi
fi

APP_NAME="Codex Provider Switcher.app"
DIST_DIR="${REPO_ROOT}/dist"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT
mkdir -p "${DIST_DIR}"

APP_DIR="${STAGE_DIR}/${APP_NAME}"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources"
cp "${BIN_PATH}" "${APP_DIR}/Contents/MacOS/codex-provider-switcher"
chmod +x "${APP_DIR}/Contents/MacOS/codex-provider-switcher"

# Build AppIcon.icns from assets/icon.png using macOS sips + iconutil
ICONSET_DIR="${STAGE_DIR}/AppIcon.iconset"
mkdir -p "${ICONSET_DIR}"
for sz in 16 32 128 256; do
  sips -z "${sz}" "${sz}" "${REPO_ROOT}/assets/icon.png" --out "${ICONSET_DIR}/icon_${sz}x${sz}.png" >/dev/null
  double=$((sz * 2))
  sips -z "${double}" "${double}" "${REPO_ROOT}/assets/icon.png" --out "${ICONSET_DIR}/icon_${sz}x${sz}@2x.png" >/dev/null
done
iconutil -c icns "${ICONSET_DIR}" -o "${APP_DIR}/Contents/Resources/AppIcon.icns"

cat > "${APP_DIR}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>Codex Provider Switcher</string>
  <key>CFBundleExecutable</key>
  <string>codex-provider-switcher</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>com.arloor.codex-provider-switcher</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Codex Provider Switcher</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${EXPECTED_VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${EXPECTED_VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF

# Ad-hoc sign so Apple Silicon macOS runs the bundle cleanly
codesign --force --deep --sign - "${APP_DIR}"

ZIP_PATH="${DIST_DIR}/CodexProviderSwitcher-${EXPECTED_VERSION}-macos-${ARCH_LABEL}.zip"
(
  cd "${STAGE_DIR}"
  ditto -c -k --sequesterRsrc --keepParent "${APP_NAME}" "${ZIP_PATH}"
)

DMG_STAGE="${STAGE_DIR}/dmg-root"
mkdir -p "${DMG_STAGE}"
cp -R "${APP_DIR}" "${DMG_STAGE}/"
ln -s /Applications "${DMG_STAGE}/Applications"

DMG_PATH="${DIST_DIR}/CodexProviderSwitcher-${EXPECTED_VERSION}-macos-${ARCH_LABEL}.dmg"
hdiutil create -volname "Codex Provider Switcher" -srcfolder "${DMG_STAGE}" -ov -format UDZO "${DMG_PATH}"

echo "==> Created macOS packages:"
ls -lh "${ZIP_PATH}" "${DMG_PATH}"
