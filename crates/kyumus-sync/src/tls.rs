//! TLS 1.3 between the two devices, over any byte stream (a TCP socket on
//! the home network, or the USB accessory link).
//!
//! There are no certificate authorities: each side checks the other's
//! certificate by its ID (see [`DeviceId`]). The phone pins the desktop's ID,
//! learnt from the pairing code. The desktop takes any client certificate
//! the handshake proves the phone holds the key for, then
//! [`crate::session`] checks that ID against its paired phones (or the
//! pairing secret, the first time).

use std::io::{Read, Write};
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, ring};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, DistinguishedName, ServerConfig,
    ServerConnection, SignatureScheme, StreamOwned,
};

use crate::{DeviceId, Error, Identity, Result};

/// The name the phone asks for; certificates are checked by ID, not name.
const SERVER_NAME: &str = "kyumus.invalid";

pub type ServerStream<S> = StreamOwned<ServerConnection, S>;
pub type ClientStream<S> = StreamOwned<ClientConnection, S>;

fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

fn key(me: &Identity) -> PrivateKeyDer<'static> {
    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(me.key_der().to_vec()))
}

fn cert(me: &Identity) -> Vec<CertificateDer<'static>> {
    vec![CertificateDer::from(me.cert_der().to_vec())]
}

/// The desktop's side: completes the handshake and returns the stream and
/// the phone's ID.
pub fn accept<S: Read + Write>(mut sock: S, me: &Identity) -> Result<(ServerStream<S>, DeviceId)> {
    let algs = provider().signature_verification_algorithms;
    let config = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(Arc::new(AnyClient { algs }))
        .with_single_cert(cert(me), key(me))?;
    let mut conn = ServerConnection::new(Arc::new(config))?;
    while conn.is_handshaking() {
        conn.complete_io(&mut sock)?;
    }
    let peer = conn
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| DeviceId::of(c))
        .ok_or_else(|| Error::Protocol("the phone sent no certificate".into()))?;
    Ok((StreamOwned::new(conn, sock), peer))
}

/// The phone's side: connects to the desktop whose ID is `desktop`, and
/// fails unless that is who answers.
pub fn connect<S: Read + Write>(
    mut sock: S,
    me: &Identity,
    desktop: &DeviceId,
) -> Result<ClientStream<S>> {
    let algs = provider().signature_verification_algorithms;
    let config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned {
            expected: desktop.clone(),
            algs,
        }))
        .with_client_auth_cert(cert(me), key(me))?;
    let name = ServerName::try_from(SERVER_NAME).expect("valid name");
    let mut conn = ClientConnection::new(Arc::new(config), name)?;
    while conn.is_handshaking() {
        conn.complete_io(&mut sock)?;
    }
    Ok(StreamOwned::new(conn, sock))
}

/// Accepts only the certificate with the expected ID.
#[derive(Debug)]
struct Pinned {
    expected: DeviceId,
    algs: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if DeviceId::of(end_entity) == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "this isn't the paired computer".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

/// Takes any client certificate whose key the handshake proves; who it
/// belongs to is checked after, by ID.
#[derive(Debug)]
struct AnyClient {
    algs: WebPkiSupportedAlgorithms,
}

impl ClientCertVerifier for AnyClient {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    /// Both sides learn who the other is, and a phone expecting another
    /// computer refuses to talk.
    #[test]
    fn handshake_pins_the_desktop_and_names_the_phone() {
        let desktop = Identity::generate().unwrap();
        let phone = Identity::generate().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let d = desktop.clone();
        let server = std::thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let (mut s, peer) = accept(sock, &d).unwrap();
            let mut buf = [0u8; 5];
            s.read_exact(&mut buf).unwrap();
            s.write_all(b"world").unwrap();
            s.flush().unwrap();
            assert_eq!(&buf, b"hello");
            // A second connection, from a phone that wants someone else.
            let (sock, _) = listener.accept().unwrap();
            let refused = accept(sock, &d).is_err();
            (peer, refused)
        });
        let mut c = connect(TcpStream::connect(addr).unwrap(), &phone, &desktop.id()).unwrap();
        c.write_all(b"hello").unwrap();
        c.flush().unwrap();
        let mut buf = [0u8; 5];
        c.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"world");

        let other = Identity::generate().unwrap();
        assert!(connect(TcpStream::connect(addr).unwrap(), &phone, &other.id()).is_err());
        let (peer, refused) = server.join().unwrap();
        assert_eq!(peer, phone.id());
        assert!(refused);
    }
}
