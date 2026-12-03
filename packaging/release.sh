#!/usr/bin/env bash
# Publishes the version in Cargo.toml as a GitHub release with its Windows
# installer. Cliptera finds it there and offers it inside the app.
#
# Before: change `version` in Cargo.toml, commit and push.
# Usage:  bash packaging/release.sh [notes.md]
#         Without a notes file, GitHub lists the changes since the last release.
set -euo pipefail

cd "$(dirname "$0")/.."
notes=${1:-}

version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
tag="v$version"
number=${version%%-*}
label=$number
if [[ $version == *-* ]]; then
    stage=${version#*-}
    name=${stage%%.*}
    label="$label ${name^}"
    [[ $stage == *.* ]] && label="$label ${stage#*.}"
fi

fail() {
    echo "release: $*" >&2
    exit 1
}

command -v gh >/dev/null || fail "needs the GitHub CLI (gh)"
gh auth status >/dev/null 2>&1 || fail "not logged in: run gh auth login"
[[ -z $notes || -f $notes ]] || fail "no notes file at $notes"
[[ -z $(git status --porcelain) ]] || fail "commit or put away your changes first"
git fetch --quiet origin
[[ $(git rev-parse HEAD) == $(git rev-parse '@{upstream}') ]] ||
    fail "push your commits first (git push)"
if gh release view "$tag" >/dev/null 2>&1; then
    fail "$tag is already released: raise the version in Cargo.toml"
fi

echo "Releasing Cliptera $label ($tag)..."
bash packaging/windows/build-windows.sh dist
installer="dist/Cliptera-$version-windows-x64-setup.exe"

options=(--target "$(git rev-parse HEAD)" --title "Cliptera $label")
[[ $version == *-* ]] && options+=(--prerelease)
if [[ -n $notes ]]; then
    options+=(--notes-file "$notes")
else
    options+=(--generate-notes)
fi
gh release create "$tag" "${options[@]}" "$installer" "$installer.sha256"
git fetch --quiet --tags origin
echo "Released: $(gh release view "$tag" --json url --jq .url)"
echo "Cliptera $label is offered to everyone on an older version the next time they start Cliptera."
