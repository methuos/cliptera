#!/usr/bin/env bash
# Writes the licenses of everything built into Cliptera besides its own code
# (the Rust crates, and the Almarai font used for subtitles) to one text
# file. The packages ship it beside the program, as those licenses require.
#
# Needs cargo-about: cargo install --locked cargo-about --features cli
# Usage: bash packaging/third-party-licenses.sh <output file>
set -euo pipefail

output=${1:?usage: $0 <output file>}
root=$(cd "$(dirname "$0")/.." && pwd)
case $output in
    /*) ;;
    *) output="$PWD/$output" ;;
esac

if ! command -v cargo-about >/dev/null; then
    echo "Missing cargo-about: cargo install --locked cargo-about --features cli" >&2
    exit 1
fi

cd "$root"
cargo about generate --locked --fail --config about.toml \
    --output-file "$output" packaging/third-party-licenses.hbs
{
    printf '\n%s\n' "================================================================================"
    printf '%s\n' "Almarai font (assets/fonts/Almarai-ExtraBold.ttf), used for subtitles"
    printf '%s\n\n' "SIL Open Font License 1.1"
    cat assets/fonts/OFL.txt
} >>"$output"
