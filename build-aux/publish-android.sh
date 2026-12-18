#!/bin/sh
# Prepare a tagged release's Android APK for publishing.
#
#   build-aux/publish-android.sh 2.0.0
#
# Takes the signed release APK that CI built for the tag (the
# kyumus-android-release artifact), and checks that it is signed with
# Kyumus's release key (build-aux/kyumus-android.fingerprint) and carries
# the tag's version. Then writes dist/Kyumus-VERSION.apk and its .sha256,
# and the website's android/latest.json, which Kyumus's update check reads
# (in the kyumus.github.io checkout at ../kyumus.github.io, or
# KYUMUS_SITE_DIR). Its notes are the first paragraph of the version's
# release entry in the metainfo.
#
# It doesn't push or upload anything: the last lines it prints say what to
# do, in order. The APK goes on the GitHub release before latest.json goes
# live, so no phone is offered a download that isn't there yet.
set -eu

version=${1:?usage: build-aux/publish-android.sh VERSION}
tag="v$version"
root=$(git -C "$(dirname "$0")/.." rev-parse --show-toplevel)
site=$(realpath "${KYUMUS_SITE_DIR:-$root/../kyumus.github.io}")
dist="$root/dist"
apk="Kyumus-$version.apk"
url="https://github.com/kyumus/Kyumus/releases/download/$tag/$apk"
export GH_REPO="${GH_REPO:-kyumus/Kyumus}"
want_key=$(tr -d ' :\n' < "$root/build-aux/kyumus-android.fingerprint" | tr 'A-F' 'a-f')

# The version code, as the Android build computes it: 2.0.0 is 20000.
code=$(echo "$version" | awk -F'[.-]' '{ print $1 * 10000 + $2 * 100 + $3 }')

sdk=${ANDROID_HOME:-$HOME/Android/Sdk}
tools=$(ls -d "$sdk"/build-tools/* 2>/dev/null | sort -V | tail -1)
[ -x "$tools/apksigner" ] || { echo "No Android build-tools in $sdk (set ANDROID_HOME)." >&2; exit 1; }

git -C "$root" rev-parse -q --verify "refs/tags/$tag" >/dev/null ||
    { echo "No tag $tag. Tag the release first." >&2; exit 1; }
[ -f "$site/CNAME" ] ||
    { echo "No website checkout at $site (clone kyumus/kyumus.github.io there)." >&2; exit 1; }
notes=$(python3 - "$root/data/io.github.kyumus.Kyumus.metainfo.xml" "$version" <<'EOF'
import sys, xml.etree.ElementTree as ET
for r in ET.parse(sys.argv[1]).getroot().iter("release"):
    if r.get("version") == sys.argv[2]:
        p = r.find("description/p")
        print(" ".join("".join(p.itertext()).split()) if p is not None else "")
        break
else:
    sys.exit(f"No <release version=\"{sys.argv[2]}\"> in the metainfo.")
EOF
)

# CI's run for the tag's commit, which must have passed.
commit=$(git -C "$root" rev-parse "$tag^{commit}")
run=$(gh run list --workflow ci.yml --commit "$commit" --status success --limit 1 \
    --json databaseId --jq '.[0].databaseId // empty')
[ -n "$run" ] || { echo "No passing CI run for $tag ($commit) yet." >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
gh run download "$run" --name kyumus-android-release --dir "$tmp" ||
    { echo "CI run $run has no signed release APK (are the signing secrets set?)." >&2; exit 1; }
built="$tmp/app-release.apk"

# Signed with Kyumus's key, and no other.
keys=$("$tools/apksigner" verify --print-certs "$built" | sed -n 's/^.*[Ss]igner.* certificate SHA-256 digest: //p' | sort -u)
[ "$keys" = "$want_key" ] ||
    { echo "The APK isn't signed with Kyumus's release key (got: $keys)." >&2; exit 1; }

# The tag's version.
badging=$("$tools/aapt2" dump badging "$built" | head -1)
echo "$badging" | grep -q "versionCode='$code'" && echo "$badging" | grep -q "versionName='$version'" ||
    { echo "The APK isn't version $version ($code): $badging" >&2; exit 1; }

mkdir -p "$dist"
cp "$built" "$dist/$apk"
(cd "$dist" && sha256sum "$apk" > "$apk.sha256")
sum=$(cut -d' ' -f1 "$dist/$apk.sha256")
size=$(stat -c %s "$dist/$apk")

mkdir -p "$site/android"
python3 - "$site/android/latest.json" "$version" "$code" "$url" "$sum" "$size" "$notes" <<'EOF'
import json, sys
path, version, code, url, sha, size, notes = sys.argv[1:]
with open(path, "w") as f:
    json.dump({"version": version, "code": int(code), "apk": url, "sha256": sha,
               "size": int(size), "notes": notes}, f, indent=2, ensure_ascii=False)
    f.write("\n")
EOF

cat <<EOF

Checked CI's APK for $tag (run $run): Kyumus's key, version $version ($code).
Wrote $dist/$apk ($size bytes) and $site/android/latest.json.
Next, in this order:
  gh release upload $tag "$dist/$apk" "$dist/$apk.sha256" --clobber
  curl -sIL "$url" | grep -i '^content-length'     # the APK is there
  git -C "$site" add android/latest.json && git -C "$site" commit -m "Kyumus $version for Android" && git -C "$site" push
EOF
