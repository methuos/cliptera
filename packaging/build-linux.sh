#!/usr/bin/env bash
# Packs a release build of Cliptera into the Linux archive (.tar.gz) and,
# where dpkg-deb exists, a .deb. Needs cargo-about for the third-party
# licenses (packaging/third-party-licenses.sh).
#
# Usage: bash packaging/build-linux.sh [program, default target/release/cliptera] [destination, default dist]
set -euo pipefail
binary=${1:-target/release/cliptera}
destination=${2:-dist}
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
arch=$(uname -m)
mkdir -p "$destination"
staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
name="cliptera-${version}-linux-${arch}"
package="$staging/$name"
install -Dm755 "$binary" "$package/bin/cliptera"
install -Dm644 packaging/cliptera.desktop "$package/share/applications/cliptera.desktop"
install -Dm644 packaging/cliptera.xml "$package/share/mime/packages/cliptera.xml"
install -Dm644 assets/icon.svg "$package/share/icons/hicolor/scalable/apps/cliptera.svg"
install -m644 LICENSE README.md "$package/"
# The fonts of texts and subtitles are built into the program, and so are
# the Rust crates.
install -Dm644 -t "$package/licenses/fonts" assets/fonts/licenses/*.txt
bash packaging/third-party-licenses.sh "$package/licenses/THIRD-PARTY-LICENSES.txt"
sed 's#../docs/automatic-tools.md#docs/automatic-tools.md#g' packaging/README.md > "$package/INSTALL.md"
install -Dm644 docs/automatic-tools.md "$package/docs/automatic-tools.md"
# Lets Cliptera update this folder in place (src/infrastructure/app_update.rs).
# Only the archive has it: the .deb is updated through apt.
printf '%s\n' "Cliptera was unpacked here from its Linux archive. It updates the files" \
    "in this folder itself when a new version is out. Delete this file to stop" \
    "that: Cliptera then opens the download page instead." > "$package/.cliptera-archive"
tar -C "$staging" -czf "$destination/$name.tar.gz" "$name"
if command -v dpkg-deb >/dev/null && [[ "$arch" == x86_64 || "$arch" == aarch64 ]]; then
    debarch=amd64
    [[ "$arch" != aarch64 ]] || debarch=arm64
    # Debian sorts a pre-release such as 0.2.0~rc.1 before 0.2.0; with a
    # hyphen it would come after.
    debversion=${version/-/\~}
    deb="$staging/deb"
    mkdir -p "$deb/DEBIAN" "$deb/usr" "$deb/usr/share/doc/cliptera"
    cp -a "$package/bin" "$package/share" "$deb/usr/"
    cp LICENSE README.md "$deb/usr/share/doc/cliptera/"
    cp -a "$package/licenses/fonts" "$deb/usr/share/doc/cliptera/"
    cp "$package/licenses/THIRD-PARTY-LICENSES.txt" "$deb/usr/share/doc/cliptera/"
    cp -a "$package/docs" "$deb/usr/share/doc/cliptera/"
    cat > "$deb/DEBIAN/control" <<EOF
Package: cliptera
Version: $debversion
Architecture: $debarch
Maintainer: Cliptera contributors
Section: video
Priority: optional
Depends: libc6 (>= 2.39), libgcc-s1, libstdc++6, libfontconfig1, libfreetype6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0
Recommends: xdg-desktop-portal, zenity, pkexec
Description: Clip, download, record and edit videos and live streams
 Saves any part of a file, an online video or a live stream, downloads media
 and records streams. Makes vertical clips with the webcam on top, cuts and
 subtitles from speech, and edits videos on a timeline.
EOF
    dpkg-deb --root-owner-group --build "$deb" "$destination/cliptera_${version}_${debarch}.deb"
fi
