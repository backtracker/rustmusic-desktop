#!/usr/bin/env bash
# Package the cross-compiled Windows binary into the two deliverables:
#   dist-windows/RustMusic-<version>-x64-portable.zip
#   dist-windows/RustMusic-<version>-x64-setup.exe
#   dist-windows/SHA256SUMS.txt
# No updater signature (.sig) — no private key available (see effort map).
# ASIO natif désactivé : le binaire ne dépend plus que de WebView2Loader.dll
# (vérifié via `x86_64-w64-mingw32-objdump -p` : aucun libstdc++/libgcc).
set -euo pipefail
REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"

VERSION="0.4.7"
EXE="src-tauri/target/x86_64-pc-windows-gnu/release/rustmusic.exe"
WEBVIEW="$(find "$HOME/.cargo/registry/src" -path '*/webview2-com-sys-*/x64/WebView2Loader.dll' | sort | tail -1)"
[ -f "$EXE" ] || { echo "missing $EXE — build first" >&2; exit 1; }
[ -f "$WEBVIEW" ] || { echo "missing WebView2Loader.dll" >&2; exit 1; }

OUT="$REPO/dist-windows"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

# Portable: RustMusic.exe + WebView2Loader.dll (seule dépendance non-système)
cp "$EXE" "$STAGE/RustMusic.exe"
cp "$WEBVIEW" "$STAGE/WebView2Loader.dll"
( cd "$STAGE" && zip -q -9 "$OUT/RustMusic-${VERSION}-x64-portable.zip" RustMusic.exe WebView2Loader.dll )

# Setup: NSIS installer (0.4.7 overwrites the same filename)
cp "$WEBVIEW" "$STAGE/WebView2Loader.dll"
makensis -DAPP_VERSION="$VERSION" \
  -DSRC_EXE="$STAGE/RustMusic.exe" \
  -DWEBVIEW_DLL="$STAGE/WebView2Loader.dll" \
  "$REPO/packaging/windows/installer.nsi" >/dev/null
# NSIS resolves OutFile relative to the .nsi script directory.
mv "$REPO/packaging/windows/RustMusic-${VERSION}-x64-setup.exe" \
   "$OUT/RustMusic-${VERSION}-x64-setup.exe"

# SHA256 manifest
( cd "$OUT" && sha256sum "RustMusic-${VERSION}-x64-portable.zip" "RustMusic-${VERSION}-x64-setup.exe" > SHA256SUMS.txt )
echo "=== packaged ==="
ls -la "$OUT"
cat "$OUT/SHA256SUMS.txt"
