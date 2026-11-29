#!/bin/sh
# Compile each language in po/LINGUAS to DESTDIR/<lang>/LC_MESSAGES/kyumus.mo.
# Usage: po/build-mo.sh /app/share/locale
set -e
dest=${1:?usage: build-mo.sh LOCALEDIR}
cd "$(dirname "$0")"
for lang in $(grep -v '^#' LINGUAS); do
    mkdir -p "$dest/$lang/LC_MESSAGES"
    msgfmt --check -o "$dest/$lang/LC_MESSAGES/kyumus.mo" "$lang.po"
done
