#!/usr/bin/env bash
# Builds the Windows installer on Linux: Cliptera for 64-bit Windows with
# MinGW, then an NSIS installer that also sets up the media tools.
#
# Needs, once:
#   Fedora:  sudo dnf install mingw64-gcc mingw64-winpthreads-static mingw32-nsis
#   Ubuntu:  sudo apt-get install gcc-mingw-w64-x86-64 nsis
#   both:    rustup target add x86_64-pc-windows-gnu
#            cargo install --locked cargo-about --features cli   (packaging/third-party-licenses.sh)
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
# Windows' own version numbers have four parts and no pre-release name.
number=${version%%-*}
numeric="$number.0"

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
destination=$(cd "$destination" && pwd)
sed 's/\r$//; s/$/\r/' LICENSE >"$staging/LICENSE.txt"
# NSIS matches file names whatever their case, so the generated file must not
# be called like the one the installer takes.
bash packaging/third-party-licenses.sh "$staging/licenses-generated.txt"
sed 's/\r$//; s/$/\r/' "$staging/licenses-generated.txt" >"$staging/THIRD-PARTY-LICENSES.txt"

installer="$destination/Cliptera-$version-windows-x64-setup.exe"
makensis -V2 -INPUTCHARSET UTF8 \
    "-DVERSION=$version" "-DNUMERIC=$numeric" \
    "-DEXE=$PWD/$exe" "-DSTAGE=$PWD/$staging" "-DROOT=$PWD" \
    "-DOUTFILE=$installer" \
    packaging/windows/cliptera.nsi
(cd "$destination" && sha256sum "$(basename "$installer")" >"$(basename "$installer").sha256")
echo "Installer: $installer ($(du -h "$installer" | cut -f1))"
