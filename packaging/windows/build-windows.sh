#!/usr/bin/env bash
# Builds the Windows installer on Linux: Cliptera for 64-bit Windows with
# MinGW, then an NSIS installer that also sets up the media tools.
#
# Needs, once (Fedora):
#   sudo dnf install mingw64-gcc mingw64-winpthreads-static mingw32-nsis
#   rustup target add x86_64-pc-windows-gnu
#
# Usage: bash packaging/windows/build-windows.sh [destination folder, default dist]
set -euo pipefail

cd "$(dirname "$0")/../.."
target=x86_64-pc-windows-gnu
destination=${1:-dist}

for tool in x86_64-w64-mingw32-gcc x86_64-w64-mingw32-objdump makensis; do
    if ! command -v "$tool" >/dev/null; then
        echo "Missing $tool: see the top of $0" >&2
        exit 1
    fi
done

version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
number=${version%%-*}
numeric="$number.0"
# 0.1.0-beta.1 reads "0.1.0 Beta 1", as in the app (domain/feedback.rs).
label=$number
if [[ $version == *-* ]]; then
    stage=${version#*-}
    name=${stage%%.*}
    label="$label ${name^}"
    [[ $stage == *.* ]] && label="$label ${stage#*.}"
fi

echo "Building Cliptera $version for Windows..."
cargo build --release --locked --target "$target"
exe="target/$target/release/cliptera.exe"

# Only Windows' own libraries: nothing of MinGW may be needed beside it.
imports=$(x86_64-w64-mingw32-objdump -p "$exe" | sed -n 's/^[[:space:]]*DLL Name: //p' | sort -u)
echo "cliptera.exe uses: $(echo "$imports" | tr '\n' ' ')"
if grep -qiE '^(libgcc|libwinpthread|libstdc)' <<<"$imports"; then
    echo "cliptera.exe needs MinGW libraries; link them statically" >&2
    exit 1
fi
if ! x86_64-w64-mingw32-objdump -h "$exe" | grep -q '\.rsrc'; then
    echo "cliptera.exe has no icon or version resource" >&2
    exit 1
fi
if ! grep -aq 'Microsoft.Windows.Common-Controls' "$exe"; then
    echo "cliptera.exe has no manifest (packaging/windows/cliptera.exe.manifest)" >&2
    exit 1
fi

# Text files with Windows line ends, for the license page and Notepad. Files
# are overwritten one by one; nothing is deleted.
staging=target/windows-installer
mkdir -p "$staging" "$destination"
sed 's/\r$//; s/$/\r/' LICENSE >"$staging/LICENSE.txt"
sed 's/\r$//; s/$/\r/' packaging/windows/BETA-NOTES.txt >"$staging/BETA-NOTES.txt"

installer="$destination/Cliptera-$version-windows-x64-setup.exe"
makensis -V2 -INPUTCHARSET UTF8 \
    "-DVERSION=$version" "-DLABEL=$label" "-DNUMERIC=$numeric" \
    "-DEXE=$PWD/$exe" "-DSTAGE=$PWD/$staging" "-DROOT=$PWD" \
    "-DOUTFILE=$PWD/$installer" \
    packaging/windows/cliptera.nsi
(cd "$destination" && sha256sum "$(basename "$installer")" >"$(basename "$installer").sha256")
echo "Installer: $installer ($(du -h "$installer" | cut -f1))"
