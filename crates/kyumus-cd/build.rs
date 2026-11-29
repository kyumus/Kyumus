//! Link libcdio, libcdio_cdda and libcdio_paranoia (GPL, like Kyumus).
fn main() {
    for lib in ["libcdio_paranoia", "libcdio_cdda", "libcdio"] {
        if let Err(e) = pkg_config::Config::new().probe(lib) {
            panic!("{lib} not found ({e}); install libcdio-paranoia's development files");
        }
    }
}
