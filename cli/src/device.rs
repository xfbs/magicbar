//! Finding the device and talking to it over its config interface.

use std::io::{BufRead, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use magicbar_protocol::{self as protocol, Request, Response};
use nusb::MaybeFuture;
use nusb::descriptors::TransferType;
use nusb::io::{EndpointRead, EndpointWrite};
use nusb::transfer::{Bulk, In, Out};

/// How long to wait for an answer.
const TIMEOUT: Duration = Duration::from_secs(3);

/// A connected device.
pub struct Device {
    from_device: EndpointRead<Bulk>,
    to_device: EndpointWrite<Bulk>,
}

impl Device {
    /// Find the first magicbar on USB, open its config interface, and check it speaks
    /// our protocol version.
    pub fn open() -> Result<Self> {
        let (info, interface_number) = nusb::list_devices()
            .wait()
            .context("listing USB devices")?
            .filter(|d| d.vendor_id() == protocol::USB_VID && d.product_id() == protocol::USB_PID)
            .find_map(|d| {
                let number = d
                    .interfaces()
                    .find(|i| {
                        (i.class(), i.subclass(), i.protocol())
                            == (protocol::INTERFACE_CLASS, protocol::INTERFACE_SUBCLASS, protocol::INTERFACE_PROTOCOL)
                    })?
                    .interface_number();
                Some((d, number))
            })
            .context("no magicbar found: is it plugged in and running the magicbar firmware?")?;

        let device = info.open().wait().context("opening the device")?;
        let interface = device
            .claim_interface(interface_number)
            .wait()
            .context("claiming the config interface (is another magicbar command running?)")?;

        let descriptor = interface.descriptor().context("reading the interface descriptor")?;
        let bulk = |dir_in: bool| {
            descriptor
                .endpoints()
                .find(|e| e.transfer_type() == TransferType::Bulk && (e.address() & 0x80 != 0) == dir_in)
                .map(|e| e.address())
        };
        let (out_addr, in_addr) = (bulk(false).context("no OUT endpoint")?, bulk(true).context("no IN endpoint")?);

        let mut from_device = interface.endpoint::<Bulk, In>(in_addr)?.reader(protocol::MAX_PACKET.into());
        from_device.set_read_timeout(TIMEOUT);
        let mut to_device = interface.endpoint::<Bulk, Out>(out_addr)?.writer(protocol::MAX_PACKET.into());
        to_device.set_write_timeout(TIMEOUT);

        let mut device = Self { from_device, to_device };
        device.check_version()?;
        Ok(device)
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

    /// Send `request`, wait for the response.
    pub fn request(&mut self, request: &Request) -> Result<Response> {
        let mut buf = [0u8; protocol::MAX_MESSAGE];
        let bytes = protocol::encode(request, &mut buf).context("encoding the request")?;
        self.to_device.write_all(bytes).context("sending to the device")?;
        self.to_device.flush().context("sending to the device")?;

        let mut frame = Vec::new();
        self.from_device
            .read_until(0, &mut frame)
            .context("waiting for the device to answer")?;
        if frame.last() != Some(&0) {
            bail!("the device stopped answering mid-message");
        }
        protocol::decode(&mut frame).context("reading the device's answer")
    }
}
