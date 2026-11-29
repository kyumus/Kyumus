//! Bindings to libcdio and libcdio-paranoia: the only unsafe code in
//! Kyumus. Each wrapper owns its C handle, frees it on drop, and exposes a
//! safe API; nothing here hands out raw pointers.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_long, c_void};
use std::path::Path;

#[repr(C)]
struct CdIo {
    _private: [u8; 0],
}
#[repr(C)]
struct CdText {
    _private: [u8; 0],
}
#[repr(C)]
struct CdromDrive {
    _private: [u8; 0],
}
#[repr(C)]
struct CdromParanoia {
    _private: [u8; 0],
}

/// `cdio_hwinfo_t`: fixed-size, NUL-terminated strings.
#[repr(C)]
struct HwInfo {
    vendor: [c_char; 9],
    model: [c_char; 17],
    revision: [c_char; 5],
}

type ParanoiaCallback = extern "C" fn(c_long, c_int);

unsafe extern "C" {
    // libcdio
    fn cdio_open(source: *const c_char, driver: c_int) -> *mut CdIo;
    fn cdio_destroy(p: *mut CdIo);
    fn cdio_get_first_track_num(p: *const CdIo) -> u8;
    fn cdio_get_num_tracks(p: *const CdIo) -> u8;
    fn cdio_get_track_lsn(p: *const CdIo, track: u8) -> i32;
    fn cdio_get_track_format(p: *const CdIo, track: u8) -> c_int;
    fn cdio_get_track_preemphasis(p: *const CdIo, track: u8) -> c_int;
    fn cdio_get_track_copy_permit(p: *const CdIo, track: u8) -> c_int;
    fn cdio_get_track_channels(p: *const CdIo, track: u8) -> c_int;
    fn cdio_get_mcn(p: *const CdIo) -> *mut c_char;
    fn cdio_get_track_isrc(p: *const CdIo, track: u8) -> *mut c_char;
    fn cdio_free(p: *mut c_void);
    fn cdio_get_cdtext(p: *mut CdIo) -> *mut CdText;
    fn cdtext_get_const(t: *const CdText, field: c_int, track: u8) -> *const c_char;
    fn cdtext_get_first_track(t: *const CdText) -> u8;
    fn cdtext_get_last_track(t: *const CdText) -> u8;
    fn cdio_get_hwinfo(p: *const CdIo, info: *mut HwInfo) -> bool;
    fn cdio_eject_media_drive(drive: *const c_char) -> c_int;

    // libcdio_cdda and libcdio_paranoia
    fn cdio_cddap_identify_cdio(
        p: *mut CdIo,
        message_dest: c_int,
        messages: *mut *mut c_char,
    ) -> *mut CdromDrive;
    fn cdio_cddap_open(d: *mut CdromDrive) -> c_int;
    fn cdio_cddap_close_no_free_cdio(d: *mut CdromDrive) -> bool;
    fn cdio_paranoia_init(d: *mut CdromDrive) -> *mut CdromParanoia;
    fn cdio_paranoia_free(p: *mut CdromParanoia);
    fn cdio_paranoia_modeset(p: *mut CdromParanoia, mode: c_int);
    fn cdio_paranoia_seek(p: *mut CdromParanoia, seek: i32, whence: c_int) -> i32;
    fn cdio_paranoia_read_limited(
        p: *mut CdromParanoia,
        callback: Option<ParanoiaCallback>,
        max_retries: c_int,
    ) -> *mut i16;
}

const DRIVER_LINUX: c_int = 4;
const TRACK_FORMAT_AUDIO: c_int = 0;
const TRACK_FLAG_FALSE: c_int = 0;
const TRACK_FLAG_TRUE: c_int = 1;
const INVALID_TRACK: u8 = 0xFF;
const INVALID_LSN: i32 = -45301;
const LEADOUT_TRACK: u8 = 0xAA;
const CDDA_MESSAGE_FORGETIT: c_int = 0;
const PARANOIA_MODE_FULL: c_int = 0xff;
const PARANOIA_MODE_NEVERSKIP: c_int = 0x20;
const SEEK_SET: c_int = 0;

/// 16-bit words in one CD sector (588 stereo frames).
pub const SECTOR_WORDS: usize = 1176;

/// Take ownership of a string libcdio allocated.
fn owned_string(p: *mut c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: libcdio returns a NUL-terminated heap string, freed here once.
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    unsafe { cdio_free(p.cast()) };
    Some(s)
}

fn fixed_string(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).trim().to_owned()
}

fn flag(v: c_int) -> Option<bool> {
    match v {
        TRACK_FLAG_FALSE => Some(false),
        TRACK_FLAG_TRUE => Some(true),
        _ => None,
    }
}

/// An open CD device, for reading its table of contents and subcodes.
pub struct Device {
    p: *mut CdIo,
}

// The handle isn't tied to the thread that opened it; it is only ever used
// by one thread at a time (moved into a ripping thread, say).
unsafe impl Send for Device {}

impl Device {
    pub fn open(path: &Path) -> Option<Self> {
        let c = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
        // SAFETY: a valid C string; NULL is checked.
        let p = unsafe { cdio_open(c.as_ptr(), DRIVER_LINUX) };
        (!p.is_null()).then_some(Self { p })
    }

    /// First and last track numbers, or `None` with no readable disc.
    pub fn track_range(&self) -> Option<(u8, u8)> {
        // SAFETY: `self.p` is a live handle for every call below.
        let first = unsafe { cdio_get_first_track_num(self.p) };
        let count = unsafe { cdio_get_num_tracks(self.p) };
        if first == INVALID_TRACK || count == INVALID_TRACK || count == 0 {
            return None;
        }
        Some((first, first + count - 1))
    }

    /// Start sector of a track (0-based, no 2 s lead-in), or of the lead-out.
    pub fn track_start(&self, track: u8) -> Option<i32> {
        let lsn = unsafe { cdio_get_track_lsn(self.p, track) };
        (lsn != INVALID_LSN).then_some(lsn)
    }

    pub fn leadout(&self) -> Option<i32> {
        self.track_start(LEADOUT_TRACK)
    }

    pub fn is_audio(&self, track: u8) -> bool {
        unsafe { cdio_get_track_format(self.p, track) == TRACK_FORMAT_AUDIO }
    }

    pub fn preemphasis(&self, track: u8) -> Option<bool> {
        flag(unsafe { cdio_get_track_preemphasis(self.p, track) })
    }

    pub fn copy_permitted(&self, track: u8) -> Option<bool> {
        flag(unsafe { cdio_get_track_copy_permit(self.p, track) })
    }

    pub fn channels(&self, track: u8) -> Option<u8> {
        let n = unsafe { cdio_get_track_channels(self.p, track) };
        u8::try_from(n).ok().filter(|&n| n > 0)
    }

    /// The media catalogue number (the disc's UPC/EAN), if the disc has one.
    pub fn mcn(&self) -> Option<String> {
        owned_string(unsafe { cdio_get_mcn(self.p) })
    }

    pub fn isrc(&self, track: u8) -> Option<String> {
        owned_string(unsafe { cdio_get_track_isrc(self.p, track) })
    }

    /// Every CD-Text field present, for the disc (track 0) and each track.
    pub fn cdtext(&mut self) -> Vec<(u8, u8, String)> {
        let t = unsafe { cdio_get_cdtext(self.p) };
        if t.is_null() {
            return Vec::new();
        }
        // SAFETY: `t` is owned by the device handle and lives as long as it.
        let (first, last) = unsafe { (cdtext_get_first_track(t), cdtext_get_last_track(t)) };
        let mut out = Vec::new();
        let tracks = std::iter::once(0).chain(first.max(1)..=last.max(first));
        for track in tracks {
            for field in 0..10u8 {
                let s = unsafe { cdtext_get_const(t, c_int::from(field), track) };
                if s.is_null() {
                    continue;
                }
                let v = unsafe { CStr::from_ptr(s) }
                    .to_string_lossy()
                    .trim()
                    .to_owned();
                if !v.is_empty() {
                    out.push((track, field, v));
                }
            }
        }
        out
    }

    /// Vendor, model and firmware revision.
    pub fn hardware(&self) -> Option<(String, String, String)> {
        let mut info = HwInfo {
            vendor: [0; 9],
            model: [0; 17],
            revision: [0; 5],
        };
        unsafe { cdio_get_hwinfo(self.p, &mut info) }.then(|| {
            (
                fixed_string(&info.vendor),
                fixed_string(&info.model),
                fixed_string(&info.revision),
            )
        })
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        unsafe { cdio_destroy(self.p) };
    }
}

pub fn eject(path: &Path) -> bool {
    let Ok(c) = CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    unsafe { cdio_eject_media_drive(c.as_ptr()) == 0 }
}

/// What paranoia reported while reading, by kind (`paranoia_cb_mode_t`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReadEvents {
    /// Jitter or dropped/duplicated bytes found and corrected.
    pub fixed: u32,
    /// Retries exhausted: the sector is the best read, not a verified one.
    pub skipped: u32,
    /// Hard read errors from the drive.
    pub read_errors: u32,
    /// The drive's cache got in the way of a re-read.
    pub cache_errors: u32,
}

thread_local! {
    static EVENTS: RefCell<ReadEvents> = RefCell::default();
}

extern "C" fn on_read(_position: c_long, mode: c_int) {
    EVENTS.with(|e| {
        let mut e = e.borrow_mut();
        match mode {
            // FIXUP_EDGE, FIXUP_ATOM, FIXUP_DROPPED, FIXUP_DUPED
            2 | 3 | 10 | 11 => e.fixed += 1,
            // SKIP
            6 => e.skipped += 1,
            // READERR
            12 => e.read_errors += 1,
            // CACHEERR
            13 => e.cache_errors += 1,
            _ => {}
        }
    });
}

/// Secure audio reading through cdparanoia.
pub struct Paranoia {
    /// Owns the CdIo handle that `drive` reads through; dropped last.
    #[allow(dead_code)]
    device: Device,
    drive: *mut CdromDrive,
    p: *mut CdromParanoia,
}

unsafe impl Send for Paranoia {}

impl Paranoia {
    pub fn open(path: &Path) -> Result<Self, String> {
        let device = Device::open(path).ok_or("cannot open the drive")?;
        let drive = unsafe {
            cdio_cddap_identify_cdio(device.p, CDDA_MESSAGE_FORGETIT, std::ptr::null_mut())
        };
        if drive.is_null() {
            return Err("the drive can't read audio CDs".into());
        }
        if unsafe { cdio_cddap_open(drive) } != 0 {
            unsafe { cdio_cddap_close_no_free_cdio(drive) };
            return Err("no audio disc in the drive".into());
        }
        let p = unsafe { cdio_paranoia_init(drive) };
        if p.is_null() {
            unsafe { cdio_cddap_close_no_free_cdio(drive) };
            return Err("cdparanoia failed to start".into());
        }
        // Full paranoia, but carry on past sectors that never verify: they
        // are counted as skipped and reported, never passed off as good.
        unsafe { cdio_paranoia_modeset(p, PARANOIA_MODE_FULL & !PARANOIA_MODE_NEVERSKIP) };
        Ok(Self { device, drive, p })
    }

    pub fn seek(&mut self, sector: i32) -> bool {
        unsafe { cdio_paranoia_seek(self.p, sector, SEEK_SET) >= 0 }
    }

    /// Read the next sector: 1176 interleaved 16-bit samples (left, right)
    /// in host order, and what paranoia had to do to get them.
    pub fn read(&mut self, max_retries: u32) -> Option<(&[i16], ReadEvents)> {
        EVENTS.with(|e| *e.borrow_mut() = ReadEvents::default());
        let retries = c_int::try_from(max_retries).unwrap_or(c_int::MAX);
        let buf = unsafe { cdio_paranoia_read_limited(self.p, Some(on_read), retries) };
        let events = EVENTS.with(|e| *e.borrow());
        if buf.is_null() {
            return None;
        }
        // SAFETY: paranoia returns a full sector that stays valid until the
        // next read, which needs `&mut self`, so the borrow can't outlive it.
        Some((
            unsafe { std::slice::from_raw_parts(buf, SECTOR_WORDS) },
            events,
        ))
    }
}

impl Drop for Paranoia {
    fn drop(&mut self) {
        unsafe {
            cdio_paranoia_free(self.p);
            cdio_cddap_close_no_free_cdio(self.drive);
        }
        // `device` drops after this, destroying the CdIo handle last.
    }
}
