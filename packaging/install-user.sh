#!/usr/bin/env bash
# Installs Cliptera for the current user only: no root, nothing outside the
# home folder. `packaging/install-user.sh --remove` takes it away again.
set -euo pipefail
cd "$(dirname "$0")/.."
bin="$HOME/.local/bin/cliptera"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
entry="$data/applications/cliptera.desktop"
icon="$data/icons/hicolor/scalable/apps/cliptera.svg"

if [[ "${1:-}" == --remove ]]; then
    rm -f -- "$bin" "$entry" "$icon"
    echo "Removed. Settings and videos were kept."
else
    binary=${1:-target/release/cliptera}
    [[ -x "$binary" ]] || { echo "Build it first: cargo build --release" >&2; exit 1; }
    install -Dm755 "$binary" "$bin"
    install -Dm644 assets/icon.svg "$icon"
    install -d "$(dirname "$entry")"
    # Menus don't always look in ~/.local/bin.
    sed "s|^Exec=cliptera|Exec=$bin|" packaging/cliptera.desktop > "$entry"
    echo "Installed. Cliptera is in the applications menu."
fi
command -v update-desktop-database >/dev/null && update-desktop-database "$data/applications" || true
