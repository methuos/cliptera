#!/usr/bin/env bash
# Publishes the version in Cargo.toml as a GitHub release with its Windows
# installer and Linux packages. Cliptera finds it there and offers it inside
# the app.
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

# The Linux packages are GitHub's build of this very commit, on Ubuntu 24.04:
# a program built on a newer system would not start on most others. The
# build a push starts, or one started by hand when a push started none
# (gh workflow run ci.yml --ref main).
commit=$(git rev-parse HEAD)
linux_run() {
    gh run list --workflow ci.yml --commit "$commit" --json databaseId,event \
        --jq '[.[] | select(.event == "push" or .event == "workflow_dispatch")][0].databaseId // empty'
}
run=$(linux_run)
for _ in {1..12}; do
    [[ -n $run ]] && break
    sleep 10
    run=$(linux_run)
done
[[ -n $run ]] || fail "GitHub has not started the Linux build of $commit"

echo "Releasing Cliptera $label ($tag)..."
bash packaging/windows/build-windows.sh dist
installer="dist/Cliptera-$version-windows-x64-setup.exe"

echo "Waiting for GitHub's Linux build and tests of this commit..."
gh run watch "$run" --exit-status >/dev/null ||
    fail "the Linux build or tests failed: gh run view $run --log-failed"
linux=$(mktemp -d)
trap 'rm -f "$linux"/*; rmdir "$linux"' EXIT
gh run download "$run" --name cliptera-linux --dir "$linux"
packages=("$linux/cliptera-$version-linux-x86_64.tar.gz" "$linux/cliptera_${version}_amd64.deb")
for package in "${packages[@]}"; do
    [[ -f $package ]] || fail "the Linux build has no $(basename "$package")"
    (cd "$linux" && sha256sum "$(basename "$package")" > "$(basename "$package").sha256")
    packages+=("$package.sha256")
done

options=(--target "$(git rev-parse HEAD)" --title "Cliptera $label")
[[ $version == *-* ]] && options+=(--prerelease)
if [[ -n $notes ]]; then
    options+=(--notes-file "$notes")
else
    options+=(--generate-notes)
fi
gh release create "$tag" "${options[@]}" "$installer" "$installer.sha256" "${packages[@]}"
git fetch --quiet --tags origin
echo "Released: $(gh release view "$tag" --json url --jq .url)"
echo "Cliptera $label is offered to everyone on an older version the next time they start Cliptera."
