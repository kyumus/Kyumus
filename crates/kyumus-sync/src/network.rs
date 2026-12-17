//! Finding each other on the home network (feature `network`).
//!
//! The desktop announces `_kyumus._tcp` over mDNS with its device ID in
//! the TXT record; the phone looks for the ID it paired with. The pairing
//! code also carries the desktop's addresses, tried first.

use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::{DeviceId, Error, Result};

pub const SERVICE_TYPE: &str = "_kyumus._tcp.local.";
/// The port the desktop listens on, when free.
pub const PORT: u16 = 47_823;

/// This device's addresses on the home network, best first: private IPv4
/// addresses (not loopback, link-local or a container bridge's), then
/// any other IPv4.
pub fn local_addrs() -> Vec<IpAddr> {
    let Ok(ifs) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut out: Vec<(u8, IpAddr)> = Vec::new();
    for i in ifs {
        let IpAddr::V4(v4) = i.ip() else { continue };
        if v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() {
            continue;
        }
        let virt = [
            "docker", "br-", "veth", "virbr", "lxc", "podman", "tun", "wg",
        ]
        .iter()
        .any(|p| i.name.starts_with(p));
        let rank = match (virt, v4.octets()) {
            (true, _) => 3,
            (_, [192, 168, ..]) => 0,
            (_, [10, ..]) | (_, [172, 16..=31, ..]) => 1,
            _ => 2,
        };
        out.push((rank, IpAddr::V4(v4)));
    }
    out.sort();
    out.dedup();
    out.into_iter().map(|(_, a)| a).collect()
}

/// Announces this desktop on the network until dropped.
pub struct Announcement {
    daemon: mdns_sd::ServiceDaemon,
    fullname: String,
}

impl Announcement {
    pub fn start(id: &DeviceId, name: &str, port: u16) -> Result<Self> {
        let err = |e: mdns_sd::Error| Error::Protocol(format!("mDNS: {e}"));
        let daemon = mdns_sd::ServiceDaemon::new().map_err(err)?;
        let host = format!("kyumus-{}.local.", id.short());
        let info = mdns_sd::ServiceInfo::new(
            SERVICE_TYPE,
            name,
            &host,
            "",
            port,
            &[("id", id.as_str()), ("v", "1")][..],
        )
        .map_err(err)?
        .enable_addr_auto();
        let fullname = info.get_fullname().to_owned();
        daemon.register(info).map_err(err)?;
        Ok(Self { daemon, fullname })
    }
}

impl Drop for Announcement {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

/// Looks for the desktop `id` on the network for at most `timeout`, and
/// returns its addresses (empty if it wasn't found).
pub fn find(id: &DeviceId, timeout: Duration) -> Vec<SocketAddr> {
    let Ok(daemon) = mdns_sd::ServiceDaemon::new() else {
        return Vec::new();
    };
    let Ok(rx) = daemon.browse(SERVICE_TYPE) else {
        return Vec::new();
    };
    let end = Instant::now() + timeout;
    let mut found = Vec::new();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let Ok(event) = rx.recv_timeout(left) else {
            break;
        };
        if let mdns_sd::ServiceEvent::ServiceResolved(s) = event
            && s.get_property_val_str("id") == Some(id.as_str())
        {
            let mut v4: Vec<_> = s.get_addresses_v4().into_iter().collect();
            v4.sort();
            found.extend(
                v4.into_iter()
                    .map(|a| SocketAddr::new(IpAddr::V4(a), s.port)),
            );
            break;
        }
    }
    let _ = daemon.stop_browse(SERVICE_TYPE);
    let _ = daemon.shutdown();
    found
}

/// Connects to the first of `addrs` ("host:port") that answers within
/// `timeout` each.
pub fn connect_any<A: AsRef<str>>(addrs: &[A], timeout: Duration) -> Result<TcpStream> {
    let mut last = None;
    for a in addrs {
        let Ok(resolved) = a.as_ref().to_socket_addrs() else {
            continue;
        };
        for sa in resolved {
            match TcpStream::connect_timeout(&sa, timeout) {
                Ok(s) => return Ok(s),
                Err(e) => last = Some(e),
            }
        }
    }
    Err(last.map_or_else(|| Error::Protocol("no address to try".into()), Error::Io))
}
