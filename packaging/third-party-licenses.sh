#!/usr/bin/env bash
# Writes the licenses of everything built into Cliptera besides its own code
# (the Rust crates, the fonts of Edit's texts and Convey's subtitles, and the
# interface's icons) to one text file. The packages ship it beside the
# program, as those licenses require.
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
# Each font's license is named after it: Montserrat-OFL.txt covers
# Montserrat-ExtraBold.ttf.
for license in assets/fonts/licenses/*.txt; do
    name=$(basename "$license" .txt)
    font=${name%%-*}
    case $name in
        *-OFL) kind="SIL Open Font License 1.1" ;;
        *-Apache-2.0) kind="Apache License 2.0" ;;
        *) echo "Unknown font license: $license" >&2; exit 1 ;;
    esac
    files=$(cd assets/fonts && ls "$font"-*.ttf)
    {
        printf '\n%s\n' "================================================================================"
        printf '%s\n' "$font font (assets/fonts/$files), used for texts and subtitles"
        printf '%s\n\n' "$kind"
        cat "$license"
    } >>"$output"
done
# The interface's icons are compiled into the program too.
{
    printf '\n%s\n' "================================================================================"
    printf '%s\n' "Lucide icons (assets/icons), used in the interface"
    printf '%s\n\n' "ISC License, and the MIT License for those derived from Feather"
    cat assets/icons/LICENSE
} >>"$output"
