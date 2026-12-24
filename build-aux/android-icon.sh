#!/bin/sh
# Make Kyumus's Android launcher icon from the desktop's icons.
#
#   build-aux/android-icon.sh
#
# An adaptive icon: the desktop icon's sleeve and record, unchanged, as
# the foreground, scaled into the 66 dp safe zone of the 108 dp layer, so
# every launcher's mask (circle, squircle, rounded square) keeps it
# whole; a plain background in the website's paper colour, against which the
# record shows as it does on the desktop; and the symbolic
# icon as the monochrome layer for themed icons (Android 13 and later).
# Writes PNG layers for each density into android/app/src/main/res, and
# the 512 px store icon into fastlane/. Needs rsvg-convert.
set -eu

root=$(git -C "$(dirname "$0")/.." rev-parse --show-toplevel)
res="$root/android/app/src/main/res"
icon="$root/data/icons/hicolor/scalable/apps/io.github.kyumus.Kyumus.svg"
symbolic="$root/data/icons/hicolor/symbolic/apps/io.github.kyumus.Kyumus-symbolic.svg"
background="#e9e4da"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# The desktop icon's drawing (the record spans x 38-118, the sleeve
# y 18-102): its inside, without the outer <svg> element.
inner=$(sed -e '1d' -e '$d' "$icon")
symbolic_inner=$(sed -e '1d' -e '$d' "$symbolic" | sed 's/#222222/#000000/g')

# Foreground: the drawing (sleeve 10-90 by 18-102, record to x 118),
# centred on the point equally far from the sleeve's corners and the
# record's edge (62 units), scaled so that lies within the 33 dp safe radius.
cat >"$tmp/foreground.svg" <<EOF
<svg xmlns="http://www.w3.org/2000/svg" width="108" height="108" viewBox="0 0 108 108">
  <g transform="translate(54 54) scale(0.53) translate(-55.8 -60)">
$inner
  </g>
</svg>
EOF

# Monochrome: the symbolic icon (16 px, its shapes 1-15 by 2-14), 52 dp wide.
cat >"$tmp/monochrome.svg" <<EOF
<svg xmlns="http://www.w3.org/2000/svg" width="108" height="108" viewBox="0 0 108 108">
  <g transform="translate(54 54) scale(3.7) translate(-8 -8)">
$symbolic_inner
  </g>
</svg>
EOF

# The store icon: both layers, in a rounded square.
cat >"$tmp/store.svg" <<EOF
<svg xmlns="http://www.w3.org/2000/svg" width="108" height="108" viewBox="0 0 108 108">
  <rect width="108" height="108" rx="24" fill="$background"/>
  <g transform="translate(54 54) scale(0.53) translate(-55.8 -60)">
$inner
  </g>
</svg>
EOF

for d in mdpi:108 hdpi:162 xhdpi:216 xxhdpi:324 xxxhdpi:432; do
    dir="$res/mipmap-${d%%:*}"
    px=${d##*:}
    mkdir -p "$dir"
    rsvg-convert -w "$px" -h "$px" "$tmp/foreground.svg" -o "$dir/ic_launcher_foreground.png"
    rsvg-convert -w "$px" -h "$px" "$tmp/monochrome.svg" -o "$dir/ic_launcher_monochrome.png"
done

mkdir -p "$res/mipmap-anydpi" "$res/values"
cat >"$res/mipmap-anydpi/ic_launcher.xml" <<'EOF'
<?xml version="1.0" encoding="utf-8"?>
<!-- Made by build-aux/android-icon.sh from the desktop's icons. -->
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background" />
    <foreground android:drawable="@mipmap/ic_launcher_foreground" />
    <monochrome android:drawable="@mipmap/ic_launcher_monochrome" />
</adaptive-icon>
EOF
cat >"$res/values/ic_launcher.xml" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<!-- Made by build-aux/android-icon.sh. -->
<resources>
    <color name="ic_launcher_background">$background</color>
</resources>
EOF

store="$root/fastlane/metadata/android/en-US/images"
mkdir -p "$store"
rsvg-convert -w 512 -h 512 "$tmp/store.svg" -o "$store/icon.png"
echo "Wrote the launcher icon into $res and $store/icon.png"
