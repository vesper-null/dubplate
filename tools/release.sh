#!/bin/sh
# Makes a release from this computer, in one go: the Windows (program, zip and installer), Mac and
# Linux downloads built from one commit and tested, SHA256SUMS (the updater checks downloads against it), the release on GitHub with
# the version's notes from CHANGELOG.md, then every file downloaded back from GitHub and checked
# against what was built. The tag also has GitHub build and push the home's Docker image
# (.github/workflows/docker.yml, on Linux); this waits for that, pulls the image and checks that it
# starts, answers and is the same version.
#
#   sh tools/release.sh          checks, builds, tests and packs, shows what it will publish, asks
#   sh tools/release.sh --yes    the same without asking
#
# Before: the new version in Cargo.toml (and Cargo.lock), its notes in CHANGELOG.md ("## <version>"),
# everything committed and pushed to GitHub's main. Needs Docker, gh logged in to an account that can
# publish to the repository, python3 and readelf. Alpha, beta and rc versions (anything with a "-")
# are published as pre-releases: only test copies are offered them. The files are kept in
# dist/<version>/.
set -eu
cd "$(dirname "$0")/.."

REPO=vesper-null/dubplate
IMAGE=ghcr.io/vesper-null/dubplate
YES=no
case "${1:-}" in
    --yes) YES=yes ;;
    "") ;;
    *) echo "usage: sh tools/release.sh [--yes]" >&2; exit 2 ;;
esac

say() { printf '\n== %s\n' "$*"; }
die() { printf '\nrelease: %s\n' "$*" >&2; exit 1; }

V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TAG="v$V"
DIST="dist/$V"
HEAD=$(git rev-parse HEAD)

say "Checking $TAG before building"
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "commit everything first (git status shows changes)"
# (not gh auth status: an old account that can't log in any more makes it fail)
command -v gh >/dev/null && gh api user --jq .login >/dev/null 2>&1 || die "gh isn't installed or isn't logged in"
command -v readelf >/dev/null || die "readelf is missing (binutils)"
docker info >/dev/null 2>&1 || die "Docker isn't running"
# GitHub skips a workflow it can't read without saying so (rc.3's Docker image never started)
python3 -c 'import sys, yaml; [yaml.safe_load(open(f)) for f in sys.argv[1:]]' .github/workflows/*.yml || die "a workflow in .github/workflows isn't valid YAML"
git fetch -q origin main
[ "$HEAD" = "$(git rev-parse origin/main)" ] || die "this commit isn't GitHub's main: git push origin main first"
gh release view "$TAG" -R "$REPO" >/dev/null 2>&1 && die "$TAG is released already"
if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
    [ "$(git rev-parse "$TAG^{commit}")" = "$HEAD" ] || die "the tag $TAG is on another commit"
fi
remote=$(git ls-remote origin "refs/tags/$TAG" | cut -f1)
[ -z "$remote" ] || [ "$(git rev-parse "$remote^{commit}" 2>/dev/null)" = "$HEAD" ] || die "GitHub's tag $TAG is on another commit"
rm -rf "$DIST" && mkdir -p "$DIST"
awk -v v="$V" '/^## /{p = ($2 == v)} p && !/^## /' CHANGELOG.md > "$DIST/../notes-$V.md"
grep -q '[^[:space:]]' "$DIST/../notes-$V.md" || die "CHANGELOG.md has no notes under \"## $V\""
grep -A1 '^name = "dubplate"$' Cargo.lock | grep -q "^version = \"$V\"" || die "Cargo.lock still has the old version: run cargo build once and commit it"

built() { [ "$(cat "$1/checkout/.commit" 2>/dev/null)" = "$HEAD" ] || die "$1 didn't build this commit"; }
say "Windows and its installer (tested under Wine)"
sh tools/build-windows.sh --test
built target/windows-gnu
say "Mac (checked: macOS 11+, its libraries, signature)"
sh tools/build-macos.sh
built target/macos
say "Linux (tested)"
sh tools/build-linux.sh --test
built target/linux-musl

say "Packing into $DIST"
python3 tools/make-guide.py docs "$DIST/dubplate-guide.html"
cp windows/dubplate.exe "$DIST/dubplate-windows-x86_64.exe"
cp windows/dubplate-setup.exe "$DIST/dubplate-windows-setup.exe"
python3 -c "import os, sys, zipfile; z = zipfile.ZipFile(sys.argv[1], 'w', zipfile.ZIP_DEFLATED); [z.write(f, os.path.basename(f)) for f in sys.argv[2:]]; z.close()" \
    "$DIST/dubplate-windows.zip" windows/dubplate.exe "$DIST/dubplate-guide.html"
cp mac/dubplate.app/Contents/MacOS/dubplate "$DIST/dubplate-macos"
cp mac/dubplate-macos.zip "$DIST/dubplate-macos.zip"
cp linux/dubplate-linux-x86_64 "$DIST/dubplate-linux-x86_64"
grep -q "<string>$V</string>" mac/dubplate.app/Contents/Info.plist || die "the Mac app doesn't say $V"
[ "$("$DIST/dubplate-linux-x86_64" --version)" = "dubplate $V" ] || die "the Linux program isn't $V"
(cd "$DIST" && sha256sum dubplate-* > SHA256SUMS)
FILES=$(cd "$DIST" && ls)
ls -l "$DIST"
cat "$DIST/../notes-$V.md"

if [ $YES = no ]; then
    pre=""; case "$V" in *-*) pre=" (a pre-release)" ;; esac
    printf '\nPublish %s%s from %s with the files above? Type yes: ' "$TAG" "$pre" "$(git log -1 --format='%h %s' | cut -c1-60)"
    read -r answer
    [ "$answer" = yes ] || die "not published; the files are in $DIST"
fi

say "Publishing $TAG"
git rev-parse -q --verify "refs/tags/$TAG" >/dev/null || git tag "$TAG"
# the tag on GitHub starts the Docker image's build (docker.yml)
git push origin "$TAG"
git push home "$TAG" 2>/dev/null || echo "(couldn't push the tag to Forgejo: push it later with git push home $TAG)"
pre=""; case "$V" in *-*) pre="--prerelease" ;; esac
# shellcheck disable=SC2086
gh release create "$TAG" -R "$REPO" --verify-tag --title "dubplate $TAG" --notes-file "$DIST/../notes-$V.md" $pre \
    $(for f in $FILES; do printf '%s ' "$DIST/$f"; done)

say "Downloading every file back from GitHub"
BACK="dist/$V-back"
rm -rf "$BACK" && mkdir -p "$BACK"
gh release download "$TAG" -R "$REPO" -D "$BACK"
[ "$(cd "$BACK" && ls)" = "$FILES" ] || die "GitHub has other files than were built: $(cd "$BACK" && ls | tr '\n' ' ')"
(cd "$BACK" && sha256sum -c SHA256SUMS)
for f in $FILES; do cmp -s "$DIST/$f" "$BACK/$f" || die "$f came back different"; done
rm -rf "$BACK"

say "The home's Docker image ($IMAGE:$V)"
run=""
for _ in $(seq 40); do
    run=$(gh run list -R "$REPO" --workflow docker.yml --branch "$TAG" --limit 1 --json databaseId -q '.[0].databaseId' 2>/dev/null || true)
    [ -n "$run" ] && break
    sleep 3
done
[ -n "$run" ] || die "GitHub didn't start the Docker image's build for $TAG (Actions → Docker image)"
gh run watch "$run" -R "$REPO" --exit-status >/dev/null || die "GitHub's Docker image build failed: gh run view $run -R $REPO --log-failed"
docker pull -q "$IMAGE:$V" >/dev/null || die "couldn't pull $IMAGE:$V. The first time, make the package public on GitHub (Packages → dubplate → Package settings → Change visibility), then: docker pull $IMAGE:$V"
docker rm -f dubplate-release-check >/dev/null 2>&1 || true
docker run -d --name dubplate-release-check -p 127.0.0.1:18765:8765 "$IMAGE:$V" >/dev/null
ok=no
for _ in $(seq 30); do
    if curl -fsS http://127.0.0.1:18765/api/info 2>/dev/null | grep -q "\"version\":\"$V\""; then ok=yes; break; fi
    sleep 1
done
docker rm -f dubplate-release-check >/dev/null
[ $ok = yes ] || die "the image $IMAGE:$V didn't answer as $V"

say "Released $TAG: https://github.com/$REPO/releases/tag/$TAG"
echo "Every file came back the same, and the Docker image $IMAGE:$V answers as $V."
