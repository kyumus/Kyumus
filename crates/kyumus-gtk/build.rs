//! Compiles the app's bundled resources (its own icons) into a GResource
//! that `main` embeds. Uses `glib-compile-resources`, which comes with GLib's
//! development tools and with the GNOME SDK that the Flatpak builds against.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("resources");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("kyumus.gresource");
    let xml = dir.join("kyumus.gresource.xml");

    let status = Command::new("glib-compile-resources")
        .arg("--sourcedir")
        .arg(&dir)
        .arg("--target")
        .arg(&out)
        .arg(&xml)
        .status()
        .expect("glib-compile-resources is needed to build kyumus-gtk (install GLib's development tools)");
    assert!(
        status.success(),
        "glib-compile-resources failed on {}",
        xml.display()
    );

    println!("cargo::rerun-if-changed=resources");
}
