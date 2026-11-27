//! The RP2350's boot ROM over WebUSB: a `picoboot` transport, so the browser can
//! flash a board in boot mode. Modelled on `picoboot-nusb` (which can't build for
//! the browser): each PICOBOOT transaction is the 32-byte command on the bulk OUT
//! endpoint, its data either way, and a short handshake the other way; the command
//! status and an interface reset are vendor control requests.
//!
//! `picoboot` wants its transport `Send` and `Sync`, and nusb's browser endpoints
//! and futures aren't. The browser runs this on one thread, so they're wrapped in
//! `SendWrapper` (which would panic if that were ever not so).

use std::cell::RefCell;
use std::fmt;

use nusb::descriptors::TransferType;
use nusb::transfer::{Buffer, Bulk, ControlIn, ControlOut, ControlType, In, Out, Recipient};
use nusb::{DeviceInfo, DeviceSelector, Endpoint, Interface};
use picoboot::cmd::PicobootStatusCmd;
use picoboot::{
    BoxFuture, Direction, Error, Target, Timeouts, Transaction, Transport, TransportError,
    TransportErrorKind,
};
use send_wrapper::SendWrapper;

/// The RP2350's boot ROM on USB.
pub const VID: u16 = 0x2e8a;
pub const PID: u16 = 0x000f;
/// Its PICOBOOT interface.
const CLASS: u8 = 0xFF;
const SUBCLASS: u8 = 0x00;
/// PICOBOOT's vendor control requests.
const REQUEST_RESET: u8 = 0x41;
const REQUEST_GET_COMMAND_STATUS: u8 = 0x42;
const COMMAND_STATUS_LEN: u16 = 16;

/// What to show in the browser's device picker.
pub fn selector() -> DeviceSelector {
    DeviceSelector::all().with_vid_pid(VID, PID)
}

/// A boot ROM the person picked, as a `picoboot` transport.
pub struct BootRom {
    inner: SendWrapper<Inner>,
}

struct Inner {
    info: DeviceInfo,
    /// How many opens; the first claims the interface, the last close lets it go.
    opens: RefCell<usize>,
    /// While open. Taken out for each transaction (none run at the same time here).
    link: RefCell<Option<Link>>,
}

struct Link {
    interface: Interface,
    number: u8,
    to_device: Endpoint<Bulk, Out>,
    from_device: Endpoint<Bulk, In>,
    /// Bulk IN reads are whole packets.
    packet: usize,
}

impl BootRom {
    /// The boot ROM `info` (from the browser's picker).
    pub fn new(info: DeviceInfo) -> Self {
        Self {
            inner: SendWrapper::new(Inner {
                info,
                opens: RefCell::new(0),
                link: RefCell::new(None),
            }),
        }
    }
}

impl fmt::Debug for BootRom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BootRom")
    }
}

impl fmt::Display for BootRom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RP2350 boot ROM (WebUSB)")
    }
}

fn failure(kind: TransportErrorKind, what: impl fmt::Display) -> Error {
    Error::Transport(TransportError::new(kind, what.to_string()))
}

impl Inner {
    async fn claim(&self) -> Result<Link, Error> {
        let access = |what: String| failure(TransportErrorKind::Access, what);
        let number = self
            .info
            .interfaces()
            .find(|i| i.class() == CLASS && i.subclass() == SUBCLASS)
            .map(|i| i.interface_number())
            .ok_or_else(|| access("no PICOBOOT interface".into()))?;
        let device = self.info.open().await.map_err(|e| access(format!("opening: {e}")))?;
        let interface =
            device.claim_interface(number).await.map_err(|e| access(format!("claiming: {e}")))?;
        let descriptor = interface.descriptor().ok_or_else(|| access("no descriptor".into()))?;
        let bulk = |wanted_in: bool| {
            descriptor.endpoints().find(|e| {
                e.transfer_type() == TransferType::Bulk && (e.address() & 0x80 != 0) == wanted_in
            })
        };
        let out = bulk(false).ok_or_else(|| access("no OUT endpoint".into()))?;
        let inn = bulk(true).ok_or_else(|| access("no IN endpoint".into()))?;
        let packet = inn.max_packet_size();
        let to_device =
            interface.endpoint::<Bulk, Out>(out.address()).map_err(|e| access(e.to_string()))?;
        let from_device =
            interface.endpoint::<Bulk, In>(inn.address()).map_err(|e| access(e.to_string()))?;
        Ok(Link { interface, number, to_device, from_device, packet })
    }

    fn take_link(&self) -> Result<Link, Error> {
        self.link.borrow_mut().take().ok_or_else(|| failure(TransportErrorKind::Closed, "closed"))
    }

    fn put_link(&self, link: Link) {
        *self.link.borrow_mut() = Some(link);
    }
}

impl Link {
    async fn write(&mut self, data: &[u8]) -> Result<usize, String> {
        self.to_device.submit(Buffer::from(data.to_vec()));
        let done = self.to_device.next_complete().await;
        done.status.map_err(|e| format!("sending: {e}"))?;
        Ok(done.actual_len)
    }

    async fn read(&mut self, len: usize) -> Result<Vec<u8>, String> {
        let size = len.div_ceil(self.packet).max(1) * self.packet;
        self.from_device.submit(self.from_device.allocate(size));
        let done = self.from_device.next_complete().await;
        done.status.map_err(|e| format!("receiving: {e}"))?;
        let mut data = done.buffer.into_vec();
        data.truncate(done.actual_len.min(len));
        Ok(data)
    }

    /// One PICOBOOT transaction: the command, its data, the handshake.
    async fn transact(&mut self, transaction: &Transaction<'_>) -> Result<Vec<u8>, Error> {
        let sent = self
            .write(transaction.packet)
            .await
            .map_err(|e| failure(TransportErrorKind::Other, e))?;
        if sent != transaction.packet.len() {
            return Err(failure(TransportErrorKind::Other, "the command went out short"));
        }
        let after = |e: String| failure(TransportErrorKind::AfterSend, e);
        let mut data = Vec::new();
        if transaction.transfer_len != 0 {
            match transaction.direction {
                Direction::In => data = self.read(transaction.transfer_len).await.map_err(after)?,
                Direction::Out => {
                    let written = self.write(transaction.out).await.map_err(after)?;
                    if written != transaction.out.len() {
                        return Err(after("the data went out short".into()));
                    }
                }
            }
        }
        // The handshake, the other way.
        match transaction.direction {
            Direction::In => self.write(&[0]).await.map(|_| ()),
            Direction::Out => self.read(1).await.map(|_| ()),
        }
        .map_err(after)?;
        Ok(data)
    }
}

impl Transport for BootRom {
    fn target(&self) -> Option<Target> {
        Some(Target::Rp2350)
    }

    fn open<'a>(
        &'a self,
        _target: &'a Target,
        _: &'a Timeouts,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(SendWrapper::new(async move {
            if *self.inner.opens.borrow() == 0 {
                let link = self.inner.claim().await?;
                self.inner.put_link(link);
            }
            *self.inner.opens.borrow_mut() += 1;
            Ok(())
        }))
    }

    fn close(&self) {
        let mut opens = self.inner.opens.borrow_mut();
        *opens = opens.saturating_sub(1);
        if *opens == 0 {
            self.inner.link.borrow_mut().take();
        }
    }

    fn command<'a>(
        &'a self,
        transaction: Transaction<'a>,
        _: &'a Timeouts,
    ) -> BoxFuture<'a, Result<Vec<u8>, Error>> {
        Box::pin(SendWrapper::new(async move {
            let mut link = self.inner.take_link()?;
            let result = link.transact(&transaction).await;
            self.inner.put_link(link);
            result
        }))
    }

    fn command_status<'a>(
        &'a self,
        _: &'a Timeouts,
    ) -> BoxFuture<'a, Result<PicobootStatusCmd, Error>> {
        Box::pin(SendWrapper::new(async move {
            let link = self.inner.take_link()?;
            let request = ControlIn {
                control_type: ControlType::Vendor,
                recipient: Recipient::Interface,
                request: REQUEST_GET_COMMAND_STATUS,
                value: 0,
                index: u16::from(link.number),
                length: COMMAND_STATUS_LEN,
            };
            let answer =
                link.interface.control_in(request, std::time::Duration::from_secs(1)).await;
            self.inner.put_link(link);
            let bytes = answer.map_err(|e| failure(TransportErrorKind::Other, e))?;
            let bytes: [u8; 16] = bytes
                .as_slice()
                .try_into()
                .map_err(|_| failure(TransportErrorKind::Other, "short command status"))?;
            Ok(PicobootStatusCmd::from(bytes))
        }))
    }

    fn reset<'a>(&'a self, _: &'a Timeouts) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(SendWrapper::new(async move {
            let link = self.inner.take_link()?;
            let request = ControlOut {
                control_type: ControlType::Vendor,
                recipient: Recipient::Interface,
                request: REQUEST_RESET,
                value: 0,
                index: u16::from(link.number),
                data: &[],
            };
            let done = link.interface.control_out(request, std::time::Duration::from_secs(1)).await;
            self.inner.put_link(link);
            done.map_err(|e| failure(TransportErrorKind::Other, e))
        }))
    }
}
