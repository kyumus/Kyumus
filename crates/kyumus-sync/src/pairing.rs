//! Pairing: the desktop shows a QR code, the phone scans it once.
//!
//! The code carries the desktop's ID (so the phone pins its certificate),
//! where to reach it, and a one-time secret. The phone connects, presenting
//! its own certificate, and proves it read the code with an HMAC of both IDs
//! keyed by the secret. The desktop then keeps the phone's ID; later
//! connections need no secret. A secret works once, and only until it
//! expires (a few minutes), so a photo of an old code is useless.

use hmac::{Hmac, KeyInit, Mac};
use rand::RngCore;
use sha2::Sha256;

use crate::identity::{hex, unhex};
use crate::{DeviceId, Error, Result};

const SCHEME: &str = "kyumus://pair?";
const VERSION: &str = "1";

/// What the QR code says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingCode {
    pub desktop: DeviceId,
    /// The desktop's name, to show on the phone.
    pub name: String,
    /// Where to reach it: `host:port`, most likely first.
    pub addrs: Vec<String>,
    secret: [u8; 16],
}

impl PairingCode {
    /// The code as a URI, for the QR code.
    pub fn to_uri(&self) -> String {
        format!(
            "{SCHEME}v={VERSION}&id={}&s={}&n={}&a={}",
            self.desktop,
            hex(&self.secret),
            encode(&self.name),
            encode(&self.addrs.join(",")),
        )
    }

    /// Reads a scanned code.
    pub fn parse(uri: &str) -> Result<Self> {
        let bad = |why: &str| Error::Protocol(format!("not a Kyumus pairing code: {why}"));
        let query = uri.strip_prefix(SCHEME).ok_or_else(|| bad("scheme"))?;
        let (mut version, mut id, mut secret, mut name, mut addrs) = (None, None, None, None, None);
        for part in query.split('&') {
            let (k, v) = part.split_once('=').ok_or_else(|| bad("field"))?;
            match k {
                "v" => version = Some(v),
                "id" => id = Some(v.parse::<DeviceId>()?),
                "s" => secret = unhex(v).and_then(|s| <[u8; 16]>::try_from(s).ok()),
                "n" => name = decode(v),
                "a" => addrs = decode(v),
                _ => {} // Later versions may add fields.
            }
        }
        if version != Some(VERSION) {
            return Err(bad("version"));
        }
        Ok(Self {
            desktop: id.ok_or_else(|| bad("id"))?,
            name: name.ok_or_else(|| bad("name"))?,
            addrs: addrs
                .ok_or_else(|| bad("address"))?
                .split(',')
                .filter(|a| !a.is_empty())
                .map(str::to_owned)
                .collect(),
            secret: secret.ok_or_else(|| bad("secret"))?,
        })
    }

    /// What the phone sends to prove it read this code.
    pub fn proof(&self, phone: &DeviceId) -> String {
        hex(&mac(&self.secret, phone, &self.desktop)
            .finalize()
            .into_bytes())
    }
}

/// The desktop's side of a pairing: the code on show, until it is used or
/// expires.
pub struct PairingOffer {
    code: PairingCode,
    expires_at: i64,
    used: bool,
}

impl PairingOffer {
    /// A new code for `desktop`, valid for `ttl_secs` from `now` (unix
    /// seconds).
    pub fn new(desktop: DeviceId, name: &str, addrs: Vec<String>, now: i64, ttl_secs: i64) -> Self {
        let mut secret = [0u8; 16];
        rand::rng().fill_bytes(&mut secret);
        Self {
            code: PairingCode {
                desktop,
                name: name.to_owned(),
                addrs,
                secret,
            },
            expires_at: now + ttl_secs,
            used: false,
        }
    }

    pub fn code(&self) -> &PairingCode {
        &self.code
    }

    /// Whether it can still be used at `now`.
    pub fn is_open(&self, now: i64) -> bool {
        !self.used && now < self.expires_at
    }

    /// Checks a phone's proof. True once only: the code is then used up,
    /// as it is after a wrong proof, so guessing can't go on.
    pub fn accept(&mut self, phone: &DeviceId, proof: &str, now: i64) -> bool {
        if !self.is_open(now) {
            return false;
        }
        self.used = true;
        let Some(proof) = unhex(proof) else {
            return false;
        };
        mac(&self.code.secret, phone, &self.code.desktop)
            .verify_slice(&proof)
            .is_ok()
    }
}

fn mac(secret: &[u8; 16], phone: &DeviceId, desktop: &DeviceId) -> Hmac<Sha256> {
    let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(secret).expect("any key length");
    m.update(b"kyumus-pair-1\0");
    m.update(phone.as_str().as_bytes());
    m.update(b"\0");
    m.update(desktop.as_str().as_bytes());
    m
}

/// Percent-encodes all but unreserved characters.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(s.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;

    fn ids() -> (DeviceId, DeviceId) {
        (
            Identity::generate().unwrap().id(),
            Identity::generate().unwrap().id(),
        )
    }

    #[test]
    fn the_code_round_trips_through_its_uri() {
        let (desktop, _) = ids();
        let offer = PairingOffer::new(
            desktop.clone(),
            "The study’s desktop & more",
            vec!["192.168.1.20:47100".into(), "[fe80::1]:47100".into()],
            1000,
            300,
        );
        let uri = offer.code().to_uri();
        assert!(uri.starts_with("kyumus://pair?v=1&id="));
        assert!(uri.is_ascii());
        let back = PairingCode::parse(&uri).unwrap();
        assert_eq!(&back, offer.code());
        assert!(PairingCode::parse("https://example.com").is_err());
        assert!(PairingCode::parse(&uri.replace("v=1", "v=9")).is_err());
    }

    #[test]
    fn a_proof_works_once_for_its_phone_until_it_expires() {
        let (desktop, phone) = ids();
        let (_, other) = ids();
        let mut offer = PairingOffer::new(desktop.clone(), "Desk", vec![], 1000, 300);
        let code = PairingCode::parse(&offer.code().to_uri()).unwrap();
        // A proof made for one phone doesn't pass for another.
        assert!(!offer.accept(&other, &code.proof(&phone), 1010));
        // And a wrong try uses the code up.
        assert!(!offer.accept(&phone, &code.proof(&phone), 1010));

        let mut offer = PairingOffer::new(desktop.clone(), "Desk", vec![], 1000, 300);
        let code = PairingCode::parse(&offer.code().to_uri()).unwrap();
        assert!(offer.accept(&phone, &code.proof(&phone), 1010));
        assert!(
            !offer.accept(&phone, &code.proof(&phone), 1011),
            "used once"
        );

        let mut offer = PairingOffer::new(desktop, "Desk", vec![], 1000, 300);
        let code = PairingCode::parse(&offer.code().to_uri()).unwrap();
        assert!(!offer.accept(&phone, &code.proof(&phone), 1300), "expired");
    }

    #[test]
    fn each_offer_has_its_own_secret() {
        let (desktop, phone) = ids();
        let a = PairingOffer::new(desktop.clone(), "D", vec![], 0, 60);
        let b = PairingOffer::new(desktop, "D", vec![], 0, 60);
        assert_ne!(a.code().proof(&phone), b.code().proof(&phone));
    }
}
