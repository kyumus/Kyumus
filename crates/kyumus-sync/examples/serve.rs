//! A desktop sync server for trying the phone without the desktop app:
//! indexes `MUSIC`, shows a pairing code, and sends each paired phone the
//! first `N` albums (by title). Phones plugged in sync by cable.
//!
//! `cargo run -p kyumus-sync --features server --example serve -- DATA_DIR MUSIC [N]`

use std::sync::{Arc, Mutex};

use kyumus_library::{AlbumSort, Library, SyncItem};
use kyumus_sync::Identity;
use kyumus_sync::server::{Event, Server};

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(data), Some(music)) = (args.next(), args.next()) else {
        eprintln!("usage: serve DATA_DIR MUSIC [N]");
        std::process::exit(2);
    };
    let n: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(2);
    let data = std::path::PathBuf::from(data);
    let mut lib = Library::open(&data.join("library.db"), &data.join("covers")).expect("library");
    lib.add_root(std::path::Path::new(&music))
        .expect("music folder");
    let report = lib.scan(&|_| {}).expect("scan");
    println!("{} files", report.files);
    let albums: Vec<i64> = lib
        .albums(AlbumSort::Title, n, 0)
        .expect("albums")
        .iter()
        .map(|a| a.id)
        .collect();
    let lib = Arc::new(Mutex::new(lib));
    let identity = Identity::load_or_create(&data.join("sync")).expect("identity");
    let (tx, rx) = std::sync::mpsc::channel();
    let server = Server::start(
        lib.clone(),
        identity,
        "Kyumus test server",
        true,
        move |e| {
            let _ = tx.send(e);
        },
    )
    .expect("server");
    server.watch_cables();
    {
        let l = lib.lock().unwrap();
        for phone in l.phones().expect("phones") {
            for id in &albums {
                l.send_to_phone(&phone.id, &SyncItem::Album(*id))
                    .expect("send");
            }
        }
    }
    let code = server.offer_pairing(3600);
    println!("listening on port {}", server.port());
    println!("pairing code: {}", code.to_uri());
    let start = std::time::Instant::now();
    for e in rx {
        println!("{:8.3} {e:?}", start.elapsed().as_secs_f64());
        if let Event::Paired { phone, .. } = e {
            let l = lib.lock().unwrap();
            for id in &albums {
                l.send_to_phone(phone.as_str(), &SyncItem::Album(*id))
                    .expect("send");
            }
            drop(l);
            server.changed(Some(&phone));
        }
    }
}
