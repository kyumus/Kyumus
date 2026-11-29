#!/bin/sh
# Publish a tagged release to the Kyumus Flatpak repository and build its bundle.
#
#   build-aux/publish-repo.sh 1.0.2
#
# Builds the tag (not the working tree) into the OSTree repository checked out
# at ../flatpak-repo (override with KYUMUS_REPO_DIR), signs the commits and the
# summary with the key named in build-aux/kyumus-repo.fingerprint, and writes
# dist/Kyumus-VERSION-x86_64.flatpak and its .sha256. The bundle carries the
# repository's URL and key, so installing it also sets up updates.
#
# It doesn't push or upload anything: the last lines it prints say what to do.
set -eu

version=${1:?usage: build-aux/publish-repo.sh VERSION}
tag="v$version"
root=$(git -C "$(dirname "$0")/.." rev-parse --show-toplevel)
pub=$(realpath "${KYUMUS_REPO_DIR:-$root/../flatpak-repo}")
key=$(cat "$root/build-aux/kyumus-repo.fingerprint")
app=io.github.kyumus.Kyumus
url=https://kyumus.app/repo/
dist="$root/dist"
bundle="Kyumus-$version-x86_64.flatpak"

git -C "$root" rev-parse -q --verify "refs/tags/$tag" >/dev/null ||
    { echo "No tag $tag. Tag the release first." >&2; exit 1; }
[ -f "$pub/config" ] ||
    { echo "No OSTree repository at $pub (clone kyumus/repo there)." >&2; exit 1; }
gpg --list-secret-keys "$key" >/dev/null 2>&1 ||
    { echo "The signing key $key isn't in this GPG keyring." >&2; exit 1; }

# Build from a clean checkout of the tag. flatpak-builder needs its build
# directory on the same file system as its cache, so both stay in the repo.
src=$(mktemp -d)
cleanup() { git -C "$root" worktree remove --force "$src" 2>/dev/null || true; rm -rf "$src"; }
trap cleanup EXIT
git -C "$root" worktree add -q --detach "$src" "$tag"
(
    cd "$src"
    flatpak-builder --force-clean --state-dir="$root/.flatpak-builder" \
        --repo="$pub" --gpg-sign="$key" --default-branch=stable \
        "$root/build-dir" build-aux/$app.json
)

# Sign the summary, keep the last ten builds of each branch, and add deltas
# so updates download only what changed.
flatpak build-update-repo --gpg-sign="$key" --generate-static-deltas \
    --prune --prune-depth=10 \
    --title="Kyumus" \
    --comment="Bit-perfect music player for Linux" \
    --homepage=https://kyumus.app/ \
    --icon=https://kyumus.app/assets/icon-128.png \
    "$pub"

mkdir -p "$dist"
flatpak build-bundle --repo-url="$url" \
    --gpg-keys="$root/build-aux/kyumus-repo.gpg" \
    --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
    "$pub" "$dist/$bundle" "$app" stable
(cd "$dist" && sha256sum "$bundle" > "$bundle.sha256")

cat <<EOF

Built $tag into $pub and $dist/$bundle.
Next:
  git -C "$pub" add -A && git -C "$pub" commit -m "Kyumus $version" && git -C "$pub" push
  gh release upload $tag "$dist/$bundle" "$dist/$bundle.sha256" --clobber
EOF
