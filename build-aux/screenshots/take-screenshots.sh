#!/bin/sh
# Take the metainfo screenshots in a headless mutter, so they are always
# 1200x800 at scale 1 and nothing opens on your screen.
#
# Usage: build-aux/screenshots/take-screenshots.sh DEMO_DIR [OUT_DIR]
#   DEMO_DIR  made by make-demo-library.py
#   OUT_DIR   defaults to data/screenshots
# Needs: mutter, dbus-run-session, a release build (target/release/kyumus).
set -e

if [ -z "$KYUMUS_SHOT_INNER" ]; then
    data=$(realpath "${1:?usage: take-screenshots.sh DEMO_DIR [OUT_DIR]}")
    out=$(realpath -m "${2:-data/screenshots}")
    mkdir -p "$out"
    # Again, inside a private D-Bus session that starts no services (no
    # portals or desktop daemons): only mutter and Kyumus are on it.
    conf=$(mktemp)
    cat >"$conf" <<'XML'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
XML
    KYUMUS_SHOT_INNER=1 dbus-run-session --config-file="$conf" -- "$0" "$data" "$out"
    status=$?
    rm -f "$conf"
    exit $status
fi

data=$1
out=$2
kyumus=$(realpath target/release/kyumus)
tmp=$(mktemp -d)
display=kyumus-shot-$$
mutter --headless --no-x11 --wayland-display="$display" \
    --virtual-monitor 1600x1000 >"$tmp/mutter.log" 2>&1 &
mutter=$!
trap 'kill $mutter 2>/dev/null; rm -rf "$tmp"' EXIT
i=0
while [ ! -S "$XDG_RUNTIME_DIR/$display" ] && [ $i -lt 100 ]; do
    sleep 0.1
    i=$((i + 1))
done

shot() {
    name=$1
    shift
    # GTK_A11Y=none: never touch the session's accessibility bus, which
    # lives in the shared XDG_RUNTIME_DIR.
    WAYLAND_DISPLAY=$display GDK_BACKEND=wayland GDK_DEBUG=no-portals GTK_A11Y=none \
        XDG_CONFIG_HOME="$tmp/config" XDG_DATA_HOME="$tmp/data" \
        XDG_STATE_HOME="$tmp/state" HOME="$data/home" \
        "$kyumus" --data-dir "$data/data" --no-scan --size 1200x800 "$@" \
        --screenshot "$out/$name.png" >/dev/null 2>>"$tmp/kyumus.log"
    echo "$out/$name.png"
}

shot albums --dark --open section:albums --open wait:500
shot album --dark --open album:1 --open wait:500
shot album-light --light --open album:1 --open wait:500
shot now-playing --dark --open sheet: --open action:win.lyrics --open wait:1200
shot playlist --dark --open playlist:2 --open wait:500
shot phone --dark --open section:phone --open wait:500
