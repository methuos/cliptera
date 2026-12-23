#!/usr/bin/env bash
# Releases the version in Cargo.toml in two steps.
#
#   bash packaging/release.sh            creates a draft GitHub release from the
#                                        files GitHub Actions built and tested
#                                        for the pushed commit
#   bash packaging/release.sh --publish  publishes that draft
#
# Cliptera passes over drafts, so a draft can be downloaded and tried before
# anyone is offered it. Once published, every Cliptera on an older version
# offers it inside the app.
#
# Before: raise `version` in Cargo.toml, add its dated section to
# CHANGELOG.md, commit and push.
set -euo pipefail

cd "$(dirname "$0")/.."
repository=methuos/cliptera
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
tag="v$version"

fail() {
    echo "release: $*" >&2
    exit 1
}

command -v gh >/dev/null || fail "needs the GitHub CLI (gh)"
gh auth status >/dev/null 2>&1 || fail "not logged in: run gh auth login"

if [[ ${1:-} == --publish ]]; then
    draft=$(gh release view "$tag" --json isDraft --jq .isDraft 2>/dev/null) ||
        fail "there is no draft of $tag: run bash packaging/release.sh first"
    [[ $draft == true ]] || fail "$tag is already published"
    options=(--draft=false)
    # A version with a suffix (0.2.0-rc.1) stays a pre-release.
    [[ $version == *-* ]] || options+=(--latest)
    gh release edit "$tag" "${options[@]}" >/dev/null
    git fetch --quiet --tags origin
    echo "Published: $(gh release view "$tag" --json url --jq .url)"
    echo "Cliptera $version is offered to everyone on an older version the next time they start Cliptera."
    exit 0
fi
[[ $# -eq 0 ]] || fail "usage: bash packaging/release.sh [--publish]"

[[ -z $(git status --porcelain) ]] || fail "commit or put away your changes first"
git fetch --quiet origin
[[ $(git rev-parse HEAD) == $(git rev-parse '@{upstream}') ]] ||
    fail "push your commits first (git push)"
if gh release view "$tag" >/dev/null 2>&1; then
    fail "$tag already exists, as a draft or a release: raise the version in Cargo.toml"
fi

# The changelog's section for this version is the heart of the notes.
heading=$(grep -m1 -E "^## \[${version//./\\.}\] - [0-9]{4}-[0-9]{2}-[0-9]{2}\$" CHANGELOG.md) ||
    fail "CHANGELOG.md has no dated section \"## [$version] - YYYY-MM-DD\""
changes=$(awk -v heading="$heading" '
    $0 == heading { found = 1; next }
    found && (/^## \[/ || /^\[[^]]*\]: /) { exit }
    found { print }
' CHANGELOG.md)
[[ -n ${changes//[[:space:]]/} ]] || fail "the CHANGELOG.md section for $version is empty"

# The files are GitHub's build of this very commit: the Linux packages on
# Ubuntu 24.04 (a program built on a newer system would not start on most
# others), the Windows installer cross-compiled there and installed on
# Windows by the same run. The media tools every Cliptera downloads and updates
# are tried on both systems by a run of their own. The runs a push starts, or
# ones started by hand when a push started none (gh workflow run ci.yml --ref
# main, and managed-tools.yml).
commit=$(git rev-parse HEAD)
run_of() {
    gh run list --workflow "$1" --commit "$commit" --json databaseId,event \
        --jq '[.[] | select(.event == "push" or .event == "workflow_dispatch")][0].databaseId // empty'
}
started() {
    local run
    run=$(run_of "$1")
    for _ in {1..12}; do
        [[ -n $run ]] && break
        sleep 10
        run=$(run_of "$1")
    done
    [[ -n $run ]] || fail "GitHub has not started $1 for $commit"
    echo "$run"
}
run=$(started ci.yml)
tools_run=$(started managed-tools.yml)

echo "Preparing Cliptera $version ($tag)."
echo "Waiting for GitHub's build and tests of $commit..."
for each in "$run" "$tools_run"; do
    gh run watch "$each" --exit-status >/dev/null ||
        fail "the build or tests failed: gh run view $each --log-failed"
done

files=$(mktemp -d)
trap 'rm -f "$files"/*; rmdir "$files"' EXIT
gh run download "$run" --name cliptera-linux --dir "$files"
gh run download "$run" --name cliptera-windows --dir "$files"
assets=()
for name in "Cliptera-$version-windows-x64-setup.exe" \
    "cliptera_${version}_amd64.deb" \
    "cliptera-$version-linux-x86_64.tar.gz"; do
    [[ -f $files/$name ]] || fail "the build has no $name"
    gh attestation verify "$files/$name" --repo "$repository" >/dev/null ||
        fail "$name doesn't match its build attestation"
    (cd "$files" && sha256sum "$name" >"$name.sha256")
    assets+=("$files/$name" "$files/$name.sha256")
done

notes="$files/notes.md"
{
    printf '%s\n' "$changes" | sed '/./,$!d'
    cat <<EOF

## Download

| System | File |
| --- | --- |
| Windows 10 and 11 (64-bit) | \`Cliptera-$version-windows-x64-setup.exe\` |
| Ubuntu, Debian and Linux Mint | \`cliptera_${version}_amd64.deb\` |
| Fedora, Arch, openSUSE and other Linux | \`cliptera-$version-linux-x86_64.tar.gz\` |

The [README](https://github.com/$repository#install) has the install steps.
Already using Cliptera? It offers this version by itself: **Settings → About →
Check for updates**.

The Windows installer isn't code-signed yet, so Windows may say "Windows
protected your PC": click **More info**, then **Run anyway**.

## Verify

Every file has a \`.sha256\` file beside it, and was built by GitHub Actions
from this release's source code:

\`\`\`sh
sha256sum -c cliptera_${version}_amd64.deb.sha256
gh attestation verify cliptera_${version}_amd64.deb --repo $repository
\`\`\`
EOF
} >"$notes"

options=(--draft --target "$commit" --title "Cliptera $version" --notes-file "$notes")
[[ $version == *-* ]] && options+=(--prerelease)
gh release create "$tag" "${options[@]}" "${assets[@]}" >/dev/null
echo "Draft: $(gh release view "$tag" --json url --jq .url)"
echo "Try its files (gh release download $tag --dir <folder>), then publish it:"
echo "  bash packaging/release.sh --publish"
