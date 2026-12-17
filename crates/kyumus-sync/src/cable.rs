//! Starting a session on a cable.
//!
//! A cable, unlike a TCP connection, doesn't start empty: bytes of an
//! earlier session may still be on their way (when Kyumus on the phone
//! restarted, say, or an attempt broke off). So each session starts with a
//! hello: the phone sends a line with a fresh nonce, the desktop finds the
//! last such line in what it reads and sends it back, and the phone skips
//! everything until its own line returns. Then TLS starts, on a clean
//! stream both ways.

use std::io::{Read, Write};

use crate::{Error, Result};

const HELLO: &[u8] = b"KYUMUS-CABLE-1 ";
/// The nonce, in hex.
const NONCE: usize = 32;
const LINE: usize = HELLO.len() + NONCE + 1;
/// Junk to skip before giving up.
const MAX_SKIP: usize = 1 << 20;

fn line(nonce: &[u8]) -> Vec<u8> {
    let mut l = HELLO.to_vec();
    l.extend_from_slice(nonce);
    l.push(b'\n');
    l
}

/// The phone's side: says hello, and skips what comes until it returns.
pub fn phone_hello<S: Read + Write>(s: &mut S) -> Result<()> {
    let nonce: String = rand::random::<[u8; NONCE / 2]>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let want = line(nonce.as_bytes());
    s.write_all(&want)?;
    s.flush()?;
    // Byte by byte, so nothing after the line is taken from TLS.
    let mut window: Vec<u8> = Vec::with_capacity(LINE);
    let mut skipped = 0usize;
    let mut b = [0u8; 1];
    loop {
        if s.read(&mut b)? == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
        if window.len() == LINE {
            window.remove(0);
            skipped += 1;
            if skipped > MAX_SKIP {
                return Err(Error::Protocol(
                    "the computer didn't answer on the cable".into(),
                ));
            }
        }
        window.push(b[0]);
        if window == want {
            return Ok(());
        }
    }
}

/// The last whole hello line in `buf`: its nonce.
fn last_hello(buf: &[u8]) -> Option<Vec<u8>> {
    (0..=buf.len().saturating_sub(LINE)).rev().find_map(|i| {
        let l = &buf[i..i + LINE.min(buf.len() - i)];
        (l.len() == LINE
            && l.starts_with(HELLO)
            && l[LINE - 1] == b'\n'
            && l[HELLO.len()..LINE - 1].iter().all(u8::is_ascii_hexdigit))
        .then(|| l[HELLO.len()..LINE - 1].to_vec())
    })
}

/// The desktop's side: reads until a hello (`got` is what was read
/// already), and answers the last one there. The phone sends nothing more
/// until it hears back, so nothing after it is lost.
pub fn desktop_hello<S: Read + Write>(s: &mut S, got: Vec<u8>) -> Result<()> {
    let mut buf = got;
    let mut chunk = vec![0u8; 16 * 1024];
    loop {
        if let Some(nonce) = last_hello(&buf) {
            s.write_all(&line(&nonce))?;
            s.flush()?;
            return Ok(());
        }
        // Junk: only its tail could start a hello.
        if buf.len() > 2 * LINE {
            buf.drain(..buf.len() - LINE);
        }
        let n = s.read(&mut chunk)?;
        if n == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

/// A stream that can keep what is read from it, so bytes that turn out not
/// to belong to the session (a new hello, while a pong was due) aren't lost.
pub struct Tap<S> {
    inner: S,
    kept: Option<Vec<u8>>,
}

impl<S> Tap<S> {
    pub fn new(inner: S) -> Self {
        Self { inner, kept: None }
    }

    /// Keeps what is read from now on.
    pub fn keep(&mut self) {
        self.kept = Some(Vec::new());
    }

    /// What was kept since [`Self::keep`]; keeps no more.
    pub fn take(&mut self) -> Vec<u8> {
        self.kept.take().unwrap_or_default()
    }
}

impl<S: Read> Read for Tap<S> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if let Some(k) = self.kept.as_mut() {
            k.extend_from_slice(&buf[..n]);
        }
        Ok(n)
    }
}

impl<S: Write> Write for Tap<S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    use super::*;

    #[test]
    fn hello_skips_junk_both_ways() {
        let (mut desk, mut phone) = UnixStream::pair().unwrap();
        // Left over from before, each way: a ping, an old hello.
        desk.write_all(b"\x17\x03\x03\x00\x05stale").unwrap();
        phone
            .write_all(b"junk KYUMUS-CABLE-1 0123456789abcdef0123456789abcdef\n")
            .unwrap();
        // The old hello is answered (its answer is junk to the phone now).
        desktop_hello(&mut desk, Vec::new()).unwrap();
        let t = std::thread::spawn(move || {
            phone_hello(&mut phone).unwrap();
            phone
        });
        desktop_hello(&mut desk, Vec::new()).unwrap();
        let mut phone = t.join().unwrap();
        // Both ends are clean now.
        phone.write_all(b"TLS").unwrap();
        let mut b = [0u8; 3];
        desk.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"TLS");
    }

    #[test]
    fn finds_the_last_hello() {
        let a = line(b"0123456789abcdef0123456789abcdef");
        let b = line(b"fedcba9876543210fedcba9876543210");
        let mut buf = b"xx".to_vec();
        buf.extend(&a);
        buf.extend(&b);
        assert_eq!(
            last_hello(&buf).unwrap(),
            b"fedcba9876543210fedcba9876543210"
        );
        assert_eq!(
            last_hello(&buf[..buf.len() - 1]).unwrap(),
            b"0123456789abcdef0123456789abcdef"
        );
        assert!(last_hello(b"KYUMUS-CABLE-1 zz").is_none());
    }
}
