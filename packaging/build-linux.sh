#!/usr/bin/env bash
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
install -Dm644 assets/icon.svg "$package/share/icons/hicolor/scalable/apps/cliptera.svg"
install -m644 LICENSE README.md "$package/"
# The subtitle font is built into the program.
install -Dm644 assets/fonts/OFL.txt "$package/licenses/Almarai-OFL.txt"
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
    # Debian sorts 0.1.0~beta.1 before 0.1.0; with a hyphen it would come after.
    debversion=${version/-/\~}
    deb="$staging/deb"
    mkdir -p "$deb/DEBIAN" "$deb/usr" "$deb/usr/share/doc/cliptera"
    cp -a "$package/bin" "$package/share" "$deb/usr/"
    cp LICENSE README.md "$deb/usr/share/doc/cliptera/"
    cp assets/fonts/OFL.txt "$deb/usr/share/doc/cliptera/Almarai-OFL.txt"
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
Description: Native video clipping and live stream recording
 Clip local or online videos, record streams and compose vertical clips.
EOF
    dpkg-deb --root-owner-group --build "$deb" "$destination/cliptera_${version}_${debarch}.deb"
fi
