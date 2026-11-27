//! A magicbar on USB, from the browser (WebUSB through `nusb`): the same requests
//! and answers as the CLI, COBS-framed postcard, one at a time.

use magicbar_protocol::{self as protocol, Request, Response};
use nusb::descriptors::TransferType;
use nusb::transfer::{Buffer, Bulk, ControlOut, ControlType, In, Out, Recipient};
use nusb::{Device, DeviceInfo, DeviceSelector, Endpoint, Interface};

/// picotool's reset interface, and its "restart into boot mode" request.
const RESET_INTERFACE: (u8, u8, u8) = (0xFF, 0x00, 0x01);
const RESET_REQUEST_BOOTSEL: u8 = 0x01;

/// A board on USB, connected.
pub struct Board {
    info: DeviceInfo,
    device: Device,
    /// Kept open while we talk to it.
    _interface: Interface,
    to_device: Endpoint<Bulk, Out>,
    from_device: Endpoint<Bulk, In>,
}

fn selector() -> DeviceSelector {
    DeviceSelector::all().with_vid_pid(protocol::USB_VID, protocol::USB_PID)
}

impl Board {
    /// Ask the browser for a magicbar (it shows its device picker; this must run
    /// right after a click). `None` if the person picked none.
    pub async fn choose() -> Result<Option<Board>, String> {
        let chosen = nusb::request_device(&[selector()]).await.map_err(|e| e.to_string())?;
        match chosen {
            Some(info) => Self::open(info).await.map(Some),
            None => Ok(None),
        }
    }

    /// A magicbar this page may already use (picked before), without asking:
    /// `None` if there's none plugged in.
    pub async fn find() -> Result<Option<Board>, String> {
        let devices = nusb::list_devices().await.map_err(|e| e.to_string())?;
        let found = devices
            .filter(|d| d.vendor_id() == protocol::USB_VID && d.product_id() == protocol::USB_PID)
            .last();
        match found {
            Some(info) => Self::open(info).await.map(Some),
            None => Ok(None),
        }
    }

    async fn open(info: DeviceInfo) -> Result<Board, String> {
        let number = info
            .interfaces()
            .find(|i| {
                (i.class(), i.subclass(), i.protocol())
                    == (
                        protocol::INTERFACE_CLASS,
                        protocol::INTERFACE_SUBCLASS,
                        protocol::INTERFACE_PROTOCOL,
                    )
            })
            .map(|i| i.interface_number())
            .ok_or("this board doesn't run the magicbar firmware")?;
        let device = info.open().await.map_err(|e| format!("opening the board: {e}"))?;
        let interface = device
            .claim_interface(number)
            .await
            .map_err(|e| format!("claiming the board (is the CLI using it?): {e}"))?;

        let descriptor = interface.descriptor().ok_or("no interface descriptor")?;
        let bulk = |wanted_in: bool| {
            descriptor
                .endpoints()
                .find(|e| {
                    e.transfer_type() == TransferType::Bulk
                        && (e.address() & 0x80 != 0) == wanted_in
                })
                .map(|e| e.address())
        };
        let (out_addr, in_addr) =
            (bulk(false).ok_or("no OUT endpoint")?, bulk(true).ok_or("no IN endpoint")?);
        let to_device = interface.endpoint::<Bulk, Out>(out_addr).map_err(|e| e.to_string())?;
        let from_device = interface.endpoint::<Bulk, In>(in_addr).map_err(|e| e.to_string())?;
        Ok(Board { info, device, _interface: interface, to_device, from_device })
    }

    /// Send `request`, wait for the answer.
    pub async fn request(&mut self, request: &Request) -> Result<Response, String> {
        let mut buf = [0u8; protocol::MAX_MESSAGE];
        let bytes = protocol::encode(request, &mut buf).map_err(|e| e.to_string())?;
        self.to_device.submit(Buffer::from(bytes.to_vec()));
        self.to_device.next_complete().await.status.map_err(|e| format!("sending: {e}"))?;

        // Packets until the frame's closing 0.
        let mut frame = Vec::new();
        while frame.last() != Some(&0) {
            let packet = self.from_device.allocate(usize::from(protocol::MAX_PACKET));
            self.from_device.submit(packet);
            let done = self.from_device.next_complete().await;
            done.status.map_err(|e| format!("receiving: {e}"))?;
            frame.extend_from_slice(&done.buffer[..done.actual_len]);
            if frame.len() > protocol::MAX_MESSAGE {
                return Err("the board's answer is too long".into());
            }
        }
        protocol::decode(&mut frame).map_err(|e| format!("reading the answer: {e}"))
    }

    /// Restart the board into its boot mode, through picotool's reset interface
    /// (a fixed request, whatever firmware version runs). The board goes away and
    /// comes back as the RP2350's boot ROM.
    pub async fn restart_into_boot_mode(self) -> Result<(), String> {
        let reset = self
            .info
            .interfaces()
            .find(|i| (i.class(), i.subclass(), i.protocol()) == RESET_INTERFACE)
            .map(|i| i.interface_number())
            .ok_or("the board's firmware has no reset interface")?;
        let interface = self
            .device
            .claim_interface(reset)
            .await
            .map_err(|e| format!("claiming the reset interface: {e}"))?;
        let request = ControlOut {
            control_type: ControlType::Class,
            recipient: Recipient::Interface,
            request: RESET_REQUEST_BOOTSEL,
            value: 0,
            index: u16::from(reset),
            data: &[],
        };
        // The board may restart before it answers: an error here is expected.
        let _ = interface.control_out(request, std::time::Duration::from_secs(1)).await;
        Ok(())
    }
}
