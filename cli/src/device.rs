//! Finding a device and talking to it.
//!
//! A device is named on the command line: `usb` for the board plugged in (`usb:2` if
//! there are several), or a name from `devices.toml`, reached through a server.
//! Either way it answers the same requests.

use std::io::{BufRead, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use magicbar_protocol::{self as protocol, Request, Response};
use nusb::descriptors::TransferType;
use nusb::io::{EndpointRead, EndpointWrite};
use nusb::transfer::{Bulk, In, Out};
use nusb::{DeviceInfo, MaybeFuture};

use crate::config;
use crate::remote::Remote;

/// How long to wait for an answer.
const TIMEOUT: Duration = Duration::from_secs(3);

/// Which device a command is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The board on USB; `Some(n)` picks the n-th (from 1) if there are several.
    Usb(Option<usize>),
    /// A device from `devices.toml`.
    Named(String),
}

impl Target {
    /// `usb`, `usb:2`, or a device name.
    pub fn parse(name: &str) -> Result<Self> {
        if name == "usb" {
            return Ok(Target::Usb(None));
        }
        if let Some(n) = name.strip_prefix("usb:") {
            let n: usize = n
                .parse()
                .ok()
                .filter(|&n| n >= 1)
                .with_context(|| format!("{name:?}: expected usb:1, usb:2, …"))?;
            return Ok(Target::Usb(Some(n)));
        }
        config::check_name(name)?;
        Ok(Target::Named(name.to_string()))
    }

    /// Connect to it.
    pub fn open(&self) -> Result<Device> {
        match self {
            Target::Usb(n) => Device::open_usb(*n),
            Target::Named(_) => {
                let mut device = Device::Remote(self.open_remote()?);
                device.check_version()?;
                Ok(device)
            }
        }
    }

    /// Connect to the server for a named device (for what only the server knows,
    /// such as who's logged in).
    pub fn open_remote(&self) -> Result<Remote> {
        let Target::Named(name) = self else {
            bail!(
                "that's kept on the server: use the device's name (see `magicbar devices`), not usb"
            )
        };
        let dir = config::dir();
        let devices = config::Devices::load(&dir)?;
        let Some(known) = devices.devices.get(name) else {
            let mut names: Vec<&str> = vec!["usb"];
            names.extend(devices.devices.keys().map(String::as_str));
            bail!(
                "unknown device {name:?}; known: {}. (magicbar login {name} CODE, or with it plugged in: magicbar usb login {name})",
                names.join(", ")
            );
        };
        let (secret, _) = config::cli_key(&dir)?;
        Remote::connect(
            &known.server,
            &config::unhex(&known.server_key)?,
            &secret,
            config::unhex(&known.key)?,
            name,
        )
    }
}

/// A magicbar on USB, before connecting.
pub struct UsbBoard {
    info: DeviceInfo,
    interface: u8,
}

impl UsbBoard {
    /// What USB says about it.
    #[cfg(feature = "flash")]
    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }

    /// Its USB serial number (the chip's ID), if it has one.
    pub fn serial(&self) -> Option<&str> {
        self.info.serial_number()
    }
}

/// Every magicbar on USB, in a stable order (by serial number).
pub fn usb_boards() -> Result<Vec<UsbBoard>> {
    let mut boards: Vec<UsbBoard> = nusb::list_devices()
        .wait()
        .context("listing USB devices")?
        .filter(|d| d.vendor_id() == protocol::USB_VID && d.product_id() == protocol::USB_PID)
        .filter_map(|info| {
            let interface = info
                .interfaces()
                .find(|i| {
                    (i.class(), i.subclass(), i.protocol())
                        == (
                            protocol::INTERFACE_CLASS,
                            protocol::INTERFACE_SUBCLASS,
                            protocol::INTERFACE_PROTOCOL,
                        )
                })?
                .interface_number();
            Some(UsbBoard { info, interface })
        })
        .collect();
    boards.sort_by(|a, b| a.serial().cmp(&b.serial()));
    Ok(boards)
}

/// A connected device: over USB, or through the server.
pub enum Device {
    /// Plugged in.
    Usb(Usb),
    /// Through the server.
    Remote(Remote),
}

impl Device {
    /// Open the board on USB: the only one, or the `n`-th (from 1).
    pub fn open_usb(n: Option<usize>) -> Result<Self> {
        let mut device = Device::Usb(Usb::open(n)?);
        device.check_version()?;
        Ok(device)
    }

    /// Connect to `board` on USB.
    pub fn connect(board: UsbBoard) -> Result<Self> {
        let mut device = Device::Usb(Usb::connect(board)?);
        device.check_version()?;
        Ok(device)
    }

    /// Send `request`, wait for the response.
    pub fn request(&mut self, request: &Request) -> Result<Response> {
        match self {
            Device::Usb(usb) => usb.request(request),
            Device::Remote(remote) => remote.request(request),
        }
    }

    /// Whether this is the board plugged in.
    pub fn is_usb(&self) -> bool {
        matches!(self, Device::Usb(_))
    }

    fn check_version(&mut self) -> Result<()> {
        match self.request(&Request::Info)? {
            Response::Info(info) if info.protocol == protocol::VERSION => Ok(()),
            Response::Info(info) => bail!(
                "the device speaks protocol version {}, this CLI version {}: update the {}",
                info.protocol,
                protocol::VERSION,
                if info.protocol > protocol::VERSION { "CLI" } else { "firmware" }
            ),
            other => bail!("unexpected answer to Info: {other:?} (protocol mismatch?)"),
        }
    }
}

/// The board on USB, connected.
pub struct Usb {
    from_device: EndpointRead<Bulk>,
    to_device: EndpointWrite<Bulk>,
}

impl Usb {
    fn open(n: Option<usize>) -> Result<Self> {
        let mut boards = usb_boards()?;
        let board = match (n, boards.len()) {
            (_, 0) => bail!(
                "no magicbar found on USB: is it plugged in and running the magicbar firmware?"
            ),
            (None, 1) => boards.remove(0),
            (None, count) => {
                let list: Vec<String> = boards
                    .iter()
                    .enumerate()
                    .map(|(i, b)| format!("usb:{} ({})", i + 1, b.serial().unwrap_or("no serial")))
                    .collect();
                bail!("{count} boards on USB; pick one: {}", list.join(", "));
            }
            (Some(n), count) if n > count => bail!("usb:{n}: there are only {count} boards on USB"),
            (Some(n), _) => boards.remove(n - 1),
        };
        Self::connect(board)
    }

    fn connect(board: UsbBoard) -> Result<Self> {
        let device = board.info.open().wait().context("opening the device")?;
        let interface = device
            .claim_interface(board.interface)
            .wait()
            .context("claiming the config interface (is another magicbar command running?)")?;

        let descriptor = interface.descriptor().context("reading the interface descriptor")?;
        let bulk = |dir_in: bool| {
            descriptor
                .endpoints()
                .find(|e| {
                    e.transfer_type() == TransferType::Bulk && (e.address() & 0x80 != 0) == dir_in
                })
                .map(|e| e.address())
        };
        let (out_addr, in_addr) =
            (bulk(false).context("no OUT endpoint")?, bulk(true).context("no IN endpoint")?);

        let mut from_device =
            interface.endpoint::<Bulk, In>(in_addr)?.reader(protocol::MAX_PACKET.into());
        from_device.set_read_timeout(TIMEOUT);
        let mut to_device =
            interface.endpoint::<Bulk, Out>(out_addr)?.writer(protocol::MAX_PACKET.into());
        to_device.set_write_timeout(TIMEOUT);

        Ok(Self { from_device, to_device })
    }

    /// Send `request`, wait for the response.
    pub fn request(&mut self, request: &Request) -> Result<Response> {
        let mut buf = [0u8; protocol::MAX_MESSAGE];
        let bytes = protocol::encode(request, &mut buf).context("encoding the request")?;
        self.to_device.write_all(bytes).context("sending to the device")?;
        self.to_device.flush().context("sending to the device")?;

        let mut frame = Vec::new();
        self.from_device.read_until(0, &mut frame).context("waiting for the device to answer")?;
        if frame.last() != Some(&0) {
            bail!("the device stopped answering mid-message");
        }
        protocol::decode(&mut frame).context("reading the device's answer")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        assert_eq!(Target::parse("usb").unwrap(), Target::Usb(None));
        assert_eq!(Target::parse("usb:2").unwrap(), Target::Usb(Some(2)));
        assert!(Target::parse("usb:0").is_err());
        assert!(Target::parse("usb:x").is_err());
        assert_eq!(Target::parse("desk").unwrap(), Target::Named("desk".into()));
    }
}
