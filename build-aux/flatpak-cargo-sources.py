#!/usr/bin/env python3
"""Write the Flatpak sources for every crate in Cargo.lock, so the Flatpak
builds without network access (as Flathub requires).

Each crate becomes an archive from static.crates.io, checked by the
checksum Cargo.lock already records, unpacked into cargo/vendor; a Cargo
config then points crates.io at that folder.

Usage: build-aux/flatpak-cargo-sources.py [Cargo.lock] > build-aux/cargo-sources.json
Run it again whenever Cargo.lock changes.
"""

import json
import sys
import tomllib

CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"


def main():
    lock_path = sys.argv[1] if len(sys.argv) > 1 else "Cargo.lock"
    with open(lock_path, "rb") as f:
        lock = tomllib.load(f)
    sources = []
    for pkg in lock["package"]:
        source = pkg.get("source")
        if source is None:
            continue  # a workspace crate
        if source != CRATES_IO:
            sys.exit(f"{pkg['name']}: only crates.io sources are handled, not {source}")
        name, version, checksum = pkg["name"], pkg["version"], pkg["checksum"]
        dest = f"cargo/vendor/{name}-{version}"
        sources.append({
            "type": "archive",
            "archive-type": "tar-gzip",
            "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
            "sha256": checksum,
            "dest": dest,
        })
        sources.append({
            "type": "inline",
            "contents": json.dumps({"package": checksum, "files": {}}),
            "dest": dest,
            "dest-filename": ".cargo-checksum.json",
        })
    sources.append({
        "type": "inline",
        "contents": (
            '[source.vendored-sources]\ndirectory = "cargo/vendor"\n\n'
            '[source.crates-io]\nreplace-with = "vendored-sources"\n'
        ),
        "dest": "cargo",
        "dest-filename": "config.toml",
    })
    json.dump(sources, sys.stdout, indent=2)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
