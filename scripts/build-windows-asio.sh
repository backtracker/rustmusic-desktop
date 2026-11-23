#!/usr/bin/env bash
# Cross-compilation Windows (x86_64-pc-windows-gnu).
# ASIO natif désactivé : plus aucun SDK Steinberg ni crate vendoré requis.
set -euo pipefail
cd "$(dirname "$0")/../src-tauri"
export PATH="$HOME/.cargo/bin:$PATH"
# Note : la feature `custom-protocol` de tauri est activée dans Cargo.toml.
# Sans elle, un `cargo build` direct laisse l'app en mode dev → la WebView tente
# http://localhost:1420 au lieu des assets embarqués (page blanche « connexion
# refusée »). `tauri build` l'injecte normalement ; ici on la déclare explicitement.
echo "==> cargo check --target x86_64-pc-windows-gnu"
cargo check --target x86_64-pc-windows-gnu "$@"
