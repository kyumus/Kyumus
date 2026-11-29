//! Cover textures for the UI.
//!
//! Covers come from the library's disk cache (square JPEGs at 256 and 512 px)
//! and are decoded on a few worker threads. The queue is last-in-first-out:
//! while scrolling, the tiles that just came on screen are decoded first,
//! and requests whose tile has since been reused are dropped before any
//! work is done. Decoded textures live in a byte-bounded cache, so memory
//! stays flat however large the library is.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};

use adw::glib;
use adw::prelude::*;
use gtk::gdk;
use kyumus_art::ArtCache;
use tokio::sync::oneshot;

/// Decoded-texture budget. A 512 px cover is 768 KiB.
const BUDGET_BYTES: usize = 192 << 20;
const DECODERS: usize = 3;

struct Decoded {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

struct Job {
    path: PathBuf,
    tx: oneshot::Sender<Option<Decoded>>,
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<Vec<Job>>,
    ready: Condvar,
}

struct Entry {
    texture: gdk::Texture,
    bytes: usize,
    used: u64,
}

struct Inner {
    cache: ArtCache,
    queue: Arc<Queue>,
    textures: RefCell<HashMap<(String, u32), Entry>>,
    bytes: Cell<usize>,
    tick: Cell<u64>,
}

/// Cheap to clone; main thread only.
#[derive(Clone)]
pub struct Covers(Rc<Inner>);

thread_local! {
    static COVERS: OnceCell<Covers> = const { OnceCell::new() };
}

/// Set up the loader once at startup.
pub fn init(cache: ArtCache) {
    COVERS.with(|c| {
        let _ = c.set(Covers::new(cache));
    });
}

pub fn covers() -> Covers {
    COVERS.with(|c| c.get().expect("covers::init not called").clone())
}

impl Covers {
    fn new(cache: ArtCache) -> Self {
        let queue = Arc::new(Queue::default());
        for i in 0..DECODERS {
            let queue = queue.clone();
            std::thread::Builder::new()
                .name(format!("kyumus-cover-{i}"))
                .spawn(move || decode_loop(&queue))
                .expect("cover thread");
        }
        Self(Rc::new(Inner {
            cache,
            queue,
            textures: RefCell::default(),
            bytes: Cell::new(0),
            tick: Cell::new(0),
        }))
    }

    /// The cached size to use for a square drawn at `device_px` pixels.
    pub fn size_for(device_px: i32) -> u32 {
        kyumus_art::SIZES
            .iter()
            .copied()
            .find(|s| *s as i32 >= device_px)
            .unwrap_or(kyumus_art::SIZES[kyumus_art::SIZES.len() - 1])
    }

    /// The cached file for `hash` (it may not exist yet).
    pub fn file(&self, hash: &str, size: u32) -> std::path::PathBuf {
        self.0.cache.path(hash, size)
    }

    pub fn cached(&self, hash: &str, size: u32) -> Option<gdk::Texture> {
        let mut map = self.0.textures.borrow_mut();
        let entry = map.get_mut(&(hash.to_owned(), size))?;
        entry.used = self.next_tick();
        Some(entry.texture.clone())
    }

    /// Decode the cover off the main thread. Dropping the future before it
    /// completes cancels the decode if it hasn't started.
    pub async fn load(&self, hash: String, size: u32) -> Option<gdk::Texture> {
        if let Some(t) = self.cached(&hash, size) {
            return Some(t);
        }
        let (tx, rx) = oneshot::channel();
        let path = self.0.cache.path(&hash, size);
        self.0
            .queue
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Job { path, tx });
        self.0.queue.ready.notify_one();
        let d = rx.await.ok().flatten()?;

        // Another request may have finished first.
        if let Some(t) = self.cached(&hash, size) {
            return Some(t);
        }
        let bytes = d.rgb.len();
        let texture: gdk::Texture = gdk::MemoryTexture::new(
            d.width as i32,
            d.height as i32,
            gdk::MemoryFormat::R8g8b8,
            &glib::Bytes::from_owned(d.rgb),
            d.width as usize * 3,
        )
        .upcast();
        self.insert((hash, size), texture.clone(), bytes);
        Some(texture)
    }

    fn next_tick(&self) -> u64 {
        let t = self.0.tick.get() + 1;
        self.0.tick.set(t);
        t
    }

    fn insert(&self, key: (String, u32), texture: gdk::Texture, bytes: usize) {
        let used = self.next_tick();
        let mut map = self.0.textures.borrow_mut();
        map.insert(
            key,
            Entry {
                texture,
                bytes,
                used,
            },
        );
        let mut total = self.0.bytes.get() + bytes;
        if total > BUDGET_BYTES {
            // Evict least recently used down to 80 % in one pass.
            let mut by_age: Vec<_> = map.iter().map(|(k, e)| (e.used, k.clone())).collect();
            by_age.sort_unstable_by_key(|(used, _)| *used);
            for (_, k) in by_age {
                if total <= BUDGET_BYTES * 4 / 5 {
                    break;
                }
                if let Some(e) = map.remove(&k) {
                    total -= e.bytes;
                }
            }
        }
        self.0.bytes.set(total);
    }
}

fn decode_loop(queue: &Queue) {
    loop {
        let job = {
            let mut jobs = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(job) = jobs.pop() {
                    break job;
                }
                jobs = queue.ready.wait(jobs).unwrap_or_else(|e| e.into_inner());
            }
        };
        if job.tx.is_closed() {
            continue;
        }
        let decoded = image::open(&job.path).ok().map(|img| {
            let rgb = img.into_rgb8();
            Decoded {
                width: rgb.width(),
                height: rgb.height(),
                rgb: rgb.into_raw(),
            }
        });
        let _ = job.tx.send(decoded);
    }
}
