//! `magicbar usb flash` (the firmware built into this CLI) and `magicbar usb
//! factory-reset` (erase every setting, the board's key too). Only with the `flash`
//! feature, which builds the firmware in (see `build.rs`).
//!
//! Both restart the board into the RP2350's boot mode through picotool's reset
//! interface (a fixed USB request, whatever firmware version is running), then talk
//! to the boot ROM over PICOBOOT (the `picoboot` crate). A board already in boot
//! mode (BOOTSEL held while plugging in) is used as it is.

use std::io::Write as _;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use magicbar_flash::Image;
use magicbar_flash::write::{self, Step};
use magicbar_protocol::{Request, Response, fingerprint};
use nusb::MaybeFuture;
use nusb::transfer::{ControlOut, ControlType, Recipient};
use picoboot::Picoboot;
use picoboot_nusb::UsbDevice;

use crate::config;
use crate::device::{self, Target};

/// The firmware built into this CLI (see `build.rs`).
static FIRMWARE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/firmware.bin"));

/// The RP2350's boot ROM on USB.
const BOOT_VID: u16 = 0x2e8a;
const BOOT_PID: u16 = 0x000f;
/// picotool's reset interface, and its "restart into boot mode" request.
const RESET_INTERFACE: (u8, u8, u8) = (0xFF, 0x00, 0x01);
const RESET_REQUEST_BOOTSEL: u8 = 0x01;
/// How long the board may take to restart, either way.
const RESTART_TIMEOUT: Duration = Duration::from_secs(15);

/// `magicbar usb flash`.
pub fn flash(target: &Target) -> Result<()> {
    let image = built_in();
    println!(
        "firmware {} ({}), {} KiB",
        env!("CARGO_PKG_VERSION"),
        env!("MAGICBAR_FIRMWARE_COMMIT"),
        image.bytes.len() / 1024
    );
    enter_boot_mode(target)?;
    block_on(async {
        let mut picoboot = boot_rom().await?;
        let conn = write::prepare(&mut picoboot).await?;
        let mut shown = None;
        write::write(conn, &image, |step| show(step, &mut shown)).await?;
        println!();
        step("restarting");
        write::restart(conn).await?;
        Ok(())
    })?;
    let (version, commit, _) = wait_for_board(target)?;
    println!("Done. The board runs {version} ({commit}), with its settings kept.");
    Ok(())
}

/// `magicbar usb factory-reset`: erase the settings area, so the board starts as
/// new, with a new key.
pub fn factory_reset(target: &Target, yes: bool) -> Result<()> {
    // Which board this was, to forget it in devices.toml afterwards.
    let old_key = match target.open() {
        Ok(mut device) if device.is_usb() => match device.request(&Request::Info) {
            Ok(Response::Info(info)) => Some(info.device_key),
            _ => None,
        },
        Ok(_) => bail!("a factory reset needs the board on USB: magicbar usb factory-reset"),
        Err(_) => None, // in boot mode, or older firmware: fine
    };
    if !yes {
        println!("This erases everything the board has saved: settings, alarms, Wi-Fi");
        println!("network and password, server, and the board's own key. It gets a new");
        println!("one, so every login to it stops working.");
        print!("Type `yes` to go on: ");
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if answer.trim() != "yes" {
            bail!("nothing erased");
        }
    }
    enter_boot_mode(target)?;
    block_on(async {
        let mut picoboot = boot_rom().await?;
        let conn = write::prepare(&mut picoboot).await?;
        step("erasing the settings");
        write::erase_settings(conn).await?;
        step("restarting");
        write::restart(conn).await?;
        Ok(())
    })?;
    let (_, _, new_key) = wait_for_board(target)?;
    println!("Done. The board starts as new, with the key {}.", fingerprint(&new_key));

    // Names this CLI had for it now point at a key that's gone.
    if let Some(old_key) = old_key {
        let dir = config::dir();
        let mut devices = config::Devices::load(&dir)?;
        let old = config::hex(&old_key);
        let gone: Vec<String> =
            devices.devices.iter().filter(|(_, d)| d.key == old).map(|(n, _)| n.clone()).collect();
        if !gone.is_empty() {
            devices.devices.retain(|_, d| d.key != old);
            devices.save(&dir)?;
            println!("Forgot {}: its old key no longer exists.", gone.join(", "));
        }
    }
    Ok(())
}

/// Run `work` (talking to the boot ROM) to the end. Nothing more is needed: nusb
/// runs its blocking calls on its own thread pool (picoboot-nusb's `smol`).
fn block_on<T>(work: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    pollster::block_on(work)
}

/// The image built into this CLI (the `flash` feature always builds one in).
fn built_in() -> Image {
    Image::from_embedded(FIRMWARE).expect("build.rs embeds the firmware")
}

/// Get the board into boot mode: already there, or restart it through the reset
/// interface and wait for the boot ROM to show up.
fn enter_boot_mode(target: &Target) -> Result<()> {
    let Target::Usb(n) = target else {
        bail!("flashing needs the board on USB: magicbar usb …");
    };
    match boot_roms()?.len() {
        0 => {}
        1 => return Ok(()), // e.g. a new board, BOOTSEL held while plugging in
        _ => bail!("several boards are in boot mode: unplug all but one"),
    }
    let boards = device::usb_boards()?;
    let board = match (boards.len(), n) {
        (0, _) => bail!(
            "no board found. Plug it in; if it doesn't run magicbar yet, hold BOOTSEL \
             while plugging it in"
        ),
        (1, None) => &boards[0],
        (_, None) => {
            bail!("{} boards plugged in: say which, usb:1 to usb:{}", boards.len(), boards.len())
        }
        (count, Some(i)) => {
            boards.get(i - 1).with_context(|| format!("no usb:{i}: {count} board(s) plugged in"))?
        }
    };
    step("restarting the board into boot mode");
    let info = board.info();
    let reset = info
        .interfaces()
        .find(|i| (i.class(), i.subclass(), i.protocol()) == RESET_INTERFACE)
        .map(|i| i.interface_number())
        .context(
            "the board's firmware has no reset interface: hold BOOTSEL while plugging it in",
        )?;
    let device = info.open().wait().context("opening the board")?;
    let interface = device.claim_interface(reset).wait().context("claiming the reset interface")?;
    let request = ControlOut {
        control_type: ControlType::Class,
        recipient: Recipient::Interface,
        request: RESET_REQUEST_BOOTSEL,
        value: 0,
        index: u16::from(reset),
        data: &[],
    };
    // The board may restart before it answers: an error here is expected.
    let _ = interface.control_out(request, Duration::from_secs(1)).wait();
    drop((interface, device));

    let start = Instant::now();
    while boot_roms()?.is_empty() {
        if start.elapsed() > RESTART_TIMEOUT {
            bail!("the board didn't come back in boot mode; hold BOOTSEL while plugging it in");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

/// Boot ROMs on USB.
fn boot_roms() -> Result<Vec<nusb::DeviceInfo>> {
    Ok(nusb::list_devices()
        .wait()
        .context("listing USB devices")?
        .filter(|d| d.vendor_id() == BOOT_VID && d.product_id() == BOOT_PID)
        .collect())
}

/// A PICOBOOT connection to the one boot ROM. It may take a moment to be ready
/// after it appears.
async fn boot_rom() -> Result<Picoboot> {
    let start = Instant::now();
    loop {
        let info = boot_roms()?.into_iter().next().context("the boot ROM went away")?;
        match UsbDevice::new(info).await {
            Ok(usb) => return Picoboot::new(usb).map_err(|e| anyhow!("{e}")),
            Err(_) if start.elapsed() < RESTART_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(200))
            }
            Err(e) => return Err(anyhow!("opening the boot ROM: {e}")),
        }
    }
}

/// Wait for the board to be back running magicbar; its firmware version, commit and
/// key.
fn wait_for_board(target: &Target) -> Result<(String, String, [u8; 32])> {
    step("waiting for the board");
    let start = Instant::now();
    loop {
        if let Ok(mut device) = target.open()
            && let Ok(Response::Info(info)) = device.request(&Request::Info)
        {
            return Ok((info.firmware.to_string(), info.commit.to_string(), info.device_key));
        }
        if start.elapsed() > RESTART_TIMEOUT {
            bail!("the board didn't come back; `magicbar usb logs` may say why");
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// A step, on its own line.
fn step(what: &str) {
    println!("{what}…");
}

/// Show `step`: erasing on its own line, writing and checking as a percentage
/// updated in place. `shown` is the step showing, to end its line when the next
/// begins.
fn show(step_now: Step, shown: &mut Option<std::mem::Discriminant<Step>>) {
    let kind = std::mem::discriminant(&step_now);
    if shown.is_some_and(|k| k != kind) {
        println!();
    }
    *shown = Some(kind);
    let (what, done, total) = match step_now {
        Step::Erasing => return print!("erasing…"),
        Step::Writing(done, total) => ("writing", done, total),
        Step::Checking(done, total) => ("checking", done, total),
    };
    print!("\r{what} {:3} %", done * 100 / total.max(1));
    let _ = std::io::stdout().flush();
}
