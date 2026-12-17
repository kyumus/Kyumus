//! Cable sync from the desktop (feature `usb`): Android's accessory mode.
//!
//! A phone plugged in shows up as a USB device. The desktop asks it to
//! switch to accessory mode ([`switch`]); it disconnects and comes back as
//! Google's accessory device, and Android offers Kyumus, whose accessory
//! filter matches the strings sent. Then [`Cable`] is a byte stream between
//! the two, carrying the same TLS session as the home network.
//!
//! Nothing here touches a device unless asked to: the server only switches
//! phones it recognises (see `server`).

use std::io::{Read, Write};
use std::time::Duration;

use nusb::transfer::{Bulk, ControlIn, ControlOut, ControlType, Direction, In, Out, Recipient};
use nusb::{DeviceInfo, MaybeFuture};

use crate::{DeviceId, Error, Result};

impl From<nusb::Error> for Error {
    fn from(e: nusb::Error) -> Self {
        Self::Io(e.into())
    }
}

/// Google's vendor ID, which a phone takes in accessory mode.
const GOOGLE: u16 = 0x18d1;
/// Accessory mode, alone or with USB debugging, audio or both.
const ACCESSORY: [u16; 6] = [0x2d00, 0x2d01, 0x2d02, 0x2d03, 0x2d04, 0x2d05];
/// The accessory protocol's requests.
const GET_PROTOCOL: u8 = 51;
const SEND_STRING: u8 = 52;
const START: u8 = 53;
/// For each control request.
const CONTROL: Duration = Duration::from_secs(2);
/// Android reads the accessory in blocks of 16 KB; more is fine.
const TRANSFER: usize = 64 * 1024;

/// What Kyumus on the phone matches (its accessory filter).
pub const MANUFACTURER: &str = "Kyumus";
pub const MODEL: &str = "Kyumus Sync";
/// Shown by Android when no app on the phone takes the accessory.
const URI: &str = "https://kyumus.app/";

/// Whether `d` is a phone in accessory mode.
pub fn is_accessory(d: &DeviceInfo) -> bool {
    d.vendor_id() == GOOGLE && ACCESSORY.contains(&d.product_id())
}

/// Whether `d` could be a phone: a device whose class is given per
/// interface (phones are), not a hub, keyboard or the like.
pub fn may_be_phone(d: &DeviceInfo) -> bool {
    d.class() == 0 && !is_accessory(d)
}

/// Asks the phone `d` to switch to accessory mode, for Kyumus, as the
/// desktop `desktop` called `name`. The phone disconnects, and comes back
/// as an accessory (see [`is_accessory`]) a moment later.
pub fn switch(d: &DeviceInfo, desktop: &DeviceId, name: &str) -> Result<()> {
    let dev = d.open().wait()?;
    let v = dev
        .control_in(
            ControlIn {
                control_type: ControlType::Vendor,
                recipient: Recipient::Device,
                request: GET_PROTOCOL,
                value: 0,
                index: 0,
                length: 2,
            },
            CONTROL,
        )
        .wait()
        .map_err(std::io::Error::from)?;
    let version = match v[..] {
        [a, b] => u16::from_le_bytes([a, b]),
        _ => 0,
    };
    if version == 0 {
        return Err(Error::Protocol(
            "it doesn't speak Android's accessory protocol".into(),
        ));
    }
    // Manufacturer, model, description, version, URI, serial: the serial
    // is the desktop's ID, so the phone knows which computer this is.
    let description = format!("Kyumus on {name}");
    let strings = [
        MANUFACTURER,
        MODEL,
        &description,
        "1",
        URI,
        desktop.as_str(),
    ];
    for (i, s) in strings.iter().enumerate() {
        let mut data = s.as_bytes().to_vec();
        data.push(0);
        dev.control_out(
            ControlOut {
                control_type: ControlType::Vendor,
                recipient: Recipient::Device,
                request: SEND_STRING,
                value: 0,
                index: i as u16,
                data: &data,
            },
            CONTROL,
        )
        .wait()
        .map_err(std::io::Error::from)?;
    }
    dev.control_out(
        ControlOut {
            control_type: ControlType::Vendor,
            recipient: Recipient::Device,
            request: START,
            value: 0,
            index: 0,
            data: &[],
        },
        CONTROL,
    )
    .wait()
    .map_err(std::io::Error::from)?;
    Ok(())
}

/// The byte stream to Kyumus on a phone in accessory mode.
pub struct Cable {
    reader: nusb::io::EndpointRead<Bulk>,
    writer: nusb::io::EndpointWrite<Bulk>,
}

impl Cable {
    /// Opens the accessory `d` (see [`is_accessory`]). Reads and writes
    /// fail after `timeout` without progress.
    pub fn open(d: &DeviceInfo, timeout: Duration) -> Result<Self> {
        let dev = d.open().wait()?;
        // The accessory's own interface: vendor-specific, with a bulk
        // endpoint each way (USB debugging's has subclass 0x42).
        let (number, ep_in, ep_out) = {
            let config = dev.active_configuration().map_err(std::io::Error::from)?;
            config
                .interface_alt_settings()
                .filter(|i| i.alternate_setting() == 0 && i.class() == 0xff && i.subclass() == 0xff)
                .find_map(|i| {
                    let bulk = |dir: Direction| {
                        i.endpoints()
                            .find(|e| {
                                e.direction() == dir
                                    && e.transfer_type() == nusb::descriptors::TransferType::Bulk
                            })
                            .map(|e| e.address())
                    };
                    Some((
                        i.interface_number(),
                        bulk(Direction::In)?,
                        bulk(Direction::Out)?,
                    ))
                })
                .ok_or_else(|| Error::Protocol("the accessory has no data interface".into()))?
        };
        let iface = dev.claim_interface(number).wait()?;
        let reader = iface
            .endpoint::<Bulk, In>(ep_in)?
            .reader(TRANSFER)
            .with_num_transfers(4)
            .with_read_timeout(timeout);
        let writer = iface
            .endpoint::<Bulk, Out>(ep_out)?
            .writer(TRANSFER)
            .with_num_transfers(4)
            .with_write_timeout(timeout);
        Ok(Self { reader, writer })
    }
}

impl Read for Cable {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.reader.read(buf)
    }
}

impl Write for Cable {
    /// Each write goes at once, ended by a short (or empty) packet: the
    /// phone's read returns only at the end of a transfer, so data left
    /// waiting for more would never arrive.
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.writer.write_all(buf)?;
        self.writer.submit_end();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush_end()
    }
}
