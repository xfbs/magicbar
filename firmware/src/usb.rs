// Adapted from galactic-unicorn-oxide (MIT), src/usb.rs at 7979dca.
//! USB device: a CDC-ACM serial port showing the log live, picotool's reset
//! interface, and the config interface the `magicbar` CLI talks to.
//!
//! The reset interface lets `picotool reboot -f -u` (and so `cargo run`) drop a
//! running board into BOOTSEL without touching the button.

use embassy_futures::join::join3;
use embassy_rp::peripherals::USB;
use embassy_rp::usb::{Driver, Endpoint, In, Out};
use embassy_usb::driver::{Endpoint as _, EndpointIn as _, EndpointOut as _};
use magicbar_protocol as protocol;

use crate::config::{REQUESTS, RESPONSES, Source};
use crate::logbuf;
use embassy_usb::class::cdc_acm::{CdcAcmClass, Sender, State};
use embassy_usb::control::{InResponse, OutResponse, Recipient, Request, RequestType};
use embassy_usb::types::InterfaceNumber;
use embassy_usb::{Builder, Config, Handler};
use static_cell::StaticCell;

/// Class/subclass/protocol picotool looks for.
const RESET_CLASS: u8 = 0xFF;
const RESET_SUBCLASS: u8 = 0x00;
const RESET_PROTOCOL: u8 = 0x01;

/// pico-sdk `reset_interface` requests.
const RESET_REQUEST_BOOTSEL: u8 = 0x01;
const RESET_REQUEST_FLASH: u8 = 0x02;

struct ResetHandler {
    interface: InterfaceNumber,
}

impl Handler for ResetHandler {
    fn control_out(&mut self, req: Request, _data: &[u8]) -> Option<OutResponse> {
        if req.request_type != RequestType::Class
            || req.recipient != Recipient::Interface
            || req.index != u8::from(self.interface) as u16
        {
            return None;
        }
        match req.request {
            RESET_REQUEST_BOOTSEL => {
                embassy_rp::rom_data::reset_to_usb_boot(0, 0);
                Some(OutResponse::Accepted)
            }
            RESET_REQUEST_FLASH => cortex_m::peripheral::SCB::sys_reset(),
            _ => Some(OutResponse::Rejected),
        }
    }

    fn control_in<'a>(&'a mut self, _req: Request, _buf: &'a mut [u8]) -> Option<InResponse<'a>> {
        None
    }
}

/// Run the USB device and the serial logger. Never returns.
pub async fn run(driver: Driver<'static, USB>) -> ! {
    static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static MSOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; 64]> = StaticCell::new();
    static CDC_STATE: StaticCell<State> = StaticCell::new();
    static RESET: StaticCell<ResetHandler> = StaticCell::new();

    // Raspberry Pi's VID with the pico-sdk CDC PID, which picotool recognises.
    let mut config = Config::new(0x2e8a, 0x000a);
    config.manufacturer = Some("magicbar");
    config.product = Some("magicbar");
    // picotool matches the running app to the BOOTSEL device by serial number,
    // which the boot ROM sets to the chip ID.
    static SERIAL: StaticCell<[u8; 16]> = StaticCell::new();
    if let Ok(id) = embassy_rp::otp::get_chipid() {
        let hex = SERIAL.init([0; 16]);
        for (i, c) in hex.iter_mut().enumerate() {
            *c = b"0123456789ABCDEF"[(id >> (60 - 4 * i) & 0xf) as usize];
        }
        config.serial_number = core::str::from_utf8(hex).ok();
    }
    config.max_power = 100;
    config.max_packet_size_0 = 64;

    let mut builder = Builder::new(
        driver,
        config,
        CONFIG_DESC.init([0; 256]),
        BOS_DESC.init([0; 256]),
        MSOS_DESC.init([0; 256]),
        CONTROL_BUF.init([0; 64]),
    );

    let class = CdcAcmClass::new(&mut builder, CDC_STATE.init(State::new()), 64);

    let mut function = builder.function(RESET_CLASS, RESET_SUBCLASS, RESET_PROTOCOL);
    let mut interface = function.interface();
    let interface_number = interface.interface_number();
    interface.alt_setting(RESET_CLASS, RESET_SUBCLASS, RESET_PROTOCOL, None);
    drop(function);
    builder.handler(RESET.init(ResetHandler { interface: interface_number }));

    // Config interface: vendor specific, one bulk endpoint each way.
    let mut function = builder.function(
        protocol::INTERFACE_CLASS,
        protocol::INTERFACE_SUBCLASS,
        protocol::INTERFACE_PROTOCOL,
    );
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(
        protocol::INTERFACE_CLASS,
        protocol::INTERFACE_SUBCLASS,
        protocol::INTERFACE_PROTOCOL,
        None,
    );
    let from_host = alt.endpoint_bulk_out(None, protocol::MAX_PACKET);
    let to_host = alt.endpoint_bulk_in(None, protocol::MAX_PACKET);
    drop(function);

    let mut device = builder.build();
    let (log_sender, _log_receiver) = class.split();
    join3(device.run(), forward_log(log_sender), serve(from_host, to_host)).await;
    unreachable!()
}

/// Answer CLI requests forever: read bytes up to a `0` (one message), hand the request
/// to the main loop, send back its response.
async fn serve(
    mut from_host: Endpoint<'static, USB, Out>,
    mut to_host: Endpoint<'static, USB, In>,
) -> ! {
    let mut frame = [0u8; protocol::MAX_MESSAGE];
    let mut len = 0;
    let mut overflow = false;
    loop {
        from_host.wait_enabled().await;
        let mut packet = [0u8; protocol::MAX_PACKET as usize];
        let Ok(n) = from_host.read(&mut packet).await else {
            // Unplugged or reset: start over.
            (len, overflow) = (0, false);
            continue;
        };
        for &byte in &packet[..n] {
            match frame.get_mut(len) {
                Some(slot) => {
                    *slot = byte;
                    len += 1;
                }
                None => overflow = true,
            }
            if byte != 0 {
                continue;
            }
            let response =
                match (overflow, protocol::decode::<protocol::Request>(&mut frame[..len])) {
                    (false, Ok(request)) => {
                        REQUESTS.send((Source::Usb, request)).await;
                        RESPONSES.receive().await
                    }
                    _ => protocol::Response::Error(protocol::Error::BadRequest),
                };
            send(&mut to_host, &response).await;
            (len, overflow) = (0, false);
        }
    }
}

async fn send(to_host: &mut Endpoint<'static, USB, In>, response: &protocol::Response) {
    let mut buf = [0u8; protocol::MAX_MESSAGE];
    let Ok(bytes) = protocol::encode(response, &mut buf) else {
        log::warn!("response too large to encode");
        return;
    };
    // Framing is by the final 0, so no zero-length packet is needed.
    if to_host.write_transfer(bytes, false).await.is_err() {
        log::warn!("sending a response failed (unplugged?)");
    }
}

/// Show new log lines on the serial port while something has it open. History is
/// for `magicbar logs`; the serial port starts from when it was opened.
async fn forward_log(mut sender: Sender<'static, Driver<'static, USB>>) -> ! {
    loop {
        sender.wait_connection().await;
        let mut position = logbuf::end();
        loop {
            let mut packet = [0u8; 64];
            let chunk = logbuf::read(position, &mut packet);
            if chunk.len == 0 {
                logbuf::NEW_LINES.wait().await;
                continue;
            }
            if sender.write_packet(&packet[..chunk.len]).await.is_err() {
                break; // closed: wait for the next connection
            }
            position = chunk.start + chunk.len as u64;
        }
    }
}
