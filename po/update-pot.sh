#!/bin/sh
# Regenerate po/kyumus.pot from the sources listed in po/POTFILES, then
# merge it into each language in po/LINGUAS. Needs GNU gettext >= 0.24
# (Rust support). Run from the repository root.
set -e
cd "$(dirname "$0")/.."
xgettext --language=Rust --from-code=UTF-8 \
    --package-name=kyumus \
    --add-comments=TRANSLATORS \
    --keyword=tr --keyword=trf:1 --keyword=ntr:1,2 --keyword=N_ \
    --keyword=toast --keyword=error:1 \
    --files-from=po/POTFILES --output=po/kyumus.pot
for lang in $(grep -v '^#' po/LINGUAS); do
    msgmerge --quiet --update --backup=none "po/$lang.po" po/kyumus.pot
done
echo "$(grep -c '^msgid ' po/kyumus.pot) strings in po/kyumus.pot"
