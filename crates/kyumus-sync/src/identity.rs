//! Who a device is: a self-signed certificate and its key, made once and
//! kept. A device's ID is the SHA-256 of its certificate, so pinning the ID
//! pins the certificate: nothing else can present it.

use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

/// A device's ID: its certificate's SHA-256, as 64 lower-case hex digits.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DeviceId(String);

impl DeviceId {
    /// The ID of the device presenting `cert_der`.
    pub fn of(cert_der: &[u8]) -> Self {
        Self(hex(&Sha256::digest(cert_der)))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The first 8 digits, enough to tell devices apart when shown.
    pub fn short(&self) -> &str {
        &self.0[..8]
    }
}

impl TryFrom<String> for DeviceId {
    type Error = Error;

    fn try_from(s: String) -> Result<Self> {
        if s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            Ok(Self(s))
        } else {
            Err(Error::Protocol(format!("not a device ID: {s:?}")))
        }
    }
}

impl std::str::FromStr for DeviceId {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::try_from(s.to_owned())
    }
}

impl From<DeviceId> for String {
    fn from(id: DeviceId) -> Self {
        id.0
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceId({})", self.short())
    }
}

/// This device's certificate and private key (both DER). The caller keeps
/// them (the key privately) and passes them back each time.
#[derive(Clone)]
pub struct Identity {
    cert_der: Vec<u8>,
    key_der: Vec<u8>,
}

impl Identity {
    /// Makes a new identity: an ECDSA P-256 key and a certificate for it.
    pub fn generate() -> Result<Self> {
        let made = rcgen::generate_simple_self_signed(vec!["kyumus.invalid".to_owned()])
            .map_err(|e| Error::Protocol(format!("making a certificate: {e}")))?;
        Ok(Self {
            cert_der: made.cert.der().to_vec(),
            key_der: made.signing_key.serialize_der(),
        })
    }

    /// An identity kept from before.
    pub fn from_der(cert_der: Vec<u8>, key_der: Vec<u8>) -> Self {
        Self { cert_der, key_der }
    }

    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    /// The private key (PKCS#8). Keep it private.
    pub fn key_der(&self) -> &[u8] {
        &self.key_der
    }

    pub fn id(&self) -> DeviceId {
        DeviceId::of(&self.cert_der)
    }

    /// The identity kept in `dir` (`identity.cert` and `identity.key`),
    /// made and kept there the first time. The key file is readable by
    /// this user only.
    pub fn load_or_create(dir: &std::path::Path) -> Result<Self> {
        let (cert, key) = (dir.join("identity.cert"), dir.join("identity.key"));
        if let (Ok(c), Ok(k)) = (std::fs::read(&cert), std::fs::read(&key)) {
            return Ok(Self::from_der(c, k));
        }
        let me = Self::generate()?;
        std::fs::create_dir_all(dir)?;
        write_private(&key, &me.key_der)?;
        let tmp = dir.join("identity.cert.tmp");
        std::fs::write(&tmp, &me.cert_der)?;
        // The certificate last: its presence says both are whole.
        std::fs::rename(tmp, cert)?;
        Ok(me)
    }
}

fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    std::fs::rename(tmp, path)
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never the key.
        f.debug_struct("Identity").field("id", &self.id()).finish()
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn kept_and_found_again() {
        let dir = tempfile::tempdir().unwrap();
        let first = Identity::load_or_create(dir.path()).unwrap();
        let again = Identity::load_or_create(dir.path()).unwrap();
        assert_eq!(first.id(), again.id());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("identity.key"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    use super::*;

    #[test]
    fn ids_are_stable_and_distinct() {
        let a = Identity::generate().unwrap();
        let b = Identity::generate().unwrap();
        assert_ne!(a.id(), b.id());
        let again = Identity::from_der(a.cert_der().to_vec(), a.key_der().to_vec());
        assert_eq!(again.id(), a.id());
        assert_eq!(a.id().as_str().len(), 64);
        let parsed: DeviceId = a.id().as_str().parse().unwrap();
        assert_eq!(parsed, a.id());
        assert!("XYZ".parse::<DeviceId>().is_err());
        assert!(!format!("{a:?}").contains(&hex(a.key_der())));
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(
            unhex(&hex(&[0, 1, 0xab, 0xff])).unwrap(),
            [0, 1, 0xab, 0xff]
        );
        assert!(unhex("abc").is_none());
        assert!(unhex("zz").is_none());
    }
}
