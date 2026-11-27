//! Wi-Fi: joins the saved network, keeps it up, scans on request.
//!
//! Starts the CYW43439 on PIO1 + DMA channel 3, then waits for [`Command`]s from the
//! main loop (the network loaded at boot, or one set over USB). Reports how it's
//! doing through [`status`]; scan results through [`scan_result`].
//!
//! ```text
//! Off ──Connect──► Connecting ──ok──► Joined ──DHCP──► Connected
//!                     │  ▲                                 │ link lost
//!                     ▼  │ pause 1 s, 2 s, … 60 s           ▼
//!                   Retrying ◄────────────────────── (join again)
//! ```
//!
//! Runs as its own task, so the display starts straight away.

use core::cell::RefCell;

use cyw43::{JoinError, JoinOptions, ScanOptions, aligned_bytes};
use cyw43_pio::{PioSpi, RM2_CLOCK_DIVIDER};
use embassy_executor::Spawner;
use embassy_futures::select::{Either, Either3, Either4, select, select3, select4};
use embassy_net::{Config, DhcpConfig, Stack, StackResources};
use embassy_rp::Peri;
use embassy_rp::clocks::RoscRng;
use embassy_rp::dma;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH3, PIN_23, PIN_24, PIN_25, PIN_29, PIO1};
use embassy_rp::pio::Pio;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant, Timer};
use log::{info, warn};
use magicbar_core::net::{Backoff, Credentials, Reason, Ssid, WifiChange, WifiState, WifiStatus};
use static_cell::StaticCell;

use crate::Irqs;

/// Name the board gives itself in DHCP (shows up in the router's client list).
const HOSTNAME: &str = "magicbar";
/// Seconds before resending an unanswered DHCP DISCOVER or first REQUEST
/// (smoltcp's defaults: 10 and 5).
const DHCP_RETRY_S: u64 = 2;
/// How long the link may take to come up after a join.
const LINK_UP_TIMEOUT: Duration = Duration::from_secs(10);
/// How often to refresh the signal strength while connected.
const RSSI_EVERY: Duration = Duration::from_secs(10);
/// Networks kept from a scan.
const MAX_SCAN: usize = 16;

/// What the Wi-Fi task can be asked to do.
#[derive(Clone, Debug)]
pub enum Command {
    /// Join this network (leaving any other), and keep rejoining it.
    Connect(Credentials),
    /// Leave, and stay off.
    Forget,
    /// Look for networks.
    Scan,
}

/// Commands for the Wi-Fi task.
pub static COMMANDS: Channel<CriticalSectionRawMutex, Command, 4> = Channel::new();

static STATUS: Mutex<CriticalSectionRawMutex, RefCell<WifiStatus>> =
    Mutex::new(RefCell::new(WifiStatus {
        state: WifiState::Starting,
        ssid: Ssid::new(),
        ip: None,
        rssi: None,
    }));

static CHANGE: Mutex<CriticalSectionRawMutex, RefCell<WifiChange>> =
    Mutex::new(RefCell::new(WifiChange::None));

/// What happened to the last change of network (the main loop decides, see
/// `magicbar_core::net::WifiTrial`).
pub fn change() -> WifiChange {
    CHANGE.lock(|c| c.borrow().clone())
}

/// Record what happened to the last change of network.
pub fn set_change(change: WifiChange) {
    CHANGE.lock(|c| *c.borrow_mut() = change);
}

/// How Wi-Fi is doing.
pub fn status() -> WifiStatus {
    STATUS.lock(|s| s.borrow().clone())
}

fn update(f: impl FnOnce(&mut WifiStatus)) {
    STATUS.lock(|s| f(&mut s.borrow_mut()));
}

/// A network found by a scan.
#[derive(Clone, Debug)]
pub struct Found {
    /// Its name.
    pub ssid: Ssid,
    /// Signal strength, dBm.
    pub rssi: i16,
    /// Channel.
    pub channel: u8,
    /// Whether it needs a passphrase.
    pub secured: bool,
}

struct ScanResults {
    done: bool,
    networks: heapless::Vec<Found, MAX_SCAN>,
}

static SCAN: Mutex<CriticalSectionRawMutex, RefCell<ScanResults>> =
    Mutex::new(RefCell::new(ScanResults { done: true, networks: heapless::Vec::new() }));

/// Ask for a scan: results are cleared now, so readers see "not done yet" at once.
pub fn start_scan() {
    SCAN.lock(|s| {
        let mut s = s.borrow_mut();
        s.done = false;
        s.networks.clear();
    });
    if COMMANDS.try_send(Command::Scan).is_err() {
        warn!("wifi busy: scan not started");
        SCAN.lock(|s| s.borrow_mut().done = true);
    }
}

/// Whether the last scan has finished, and network `n` of it (strongest first).
pub fn scan_result(n: usize) -> (bool, Option<Found>) {
    SCAN.lock(|s| {
        let s = s.borrow();
        (s.done, s.networks.get(n).cloned())
    })
}

/// The peripherals the Wi-Fi chip uses. All internal to the Pico 2 W module.
pub struct Peripherals {
    /// Chip power, GPIO 23.
    pub pwr: Peri<'static, PIN_23>,
    /// SPI data (half duplex), GPIO 24.
    pub dio: Peri<'static, PIN_24>,
    /// SPI chip select, GPIO 25.
    pub cs: Peri<'static, PIN_25>,
    /// SPI clock, GPIO 29.
    pub clk: Peri<'static, PIN_29>,
    /// PIO block for the SPI program (PIO0 drives the display and audio).
    pub pio: Peri<'static, PIO1>,
    /// DMA channel (0..=2 belong to the display driver).
    pub dma: Peri<'static, DMA_CH3>,
}

type Spi = PioSpi<'static, PIO1, 0>;

#[embassy_executor::task]
async fn chip_task(runner: cyw43::Runner<'static, cyw43::SpiBus<Output<'static>, Spi>>) -> ! {
    runner.run().await
}

#[embassy_executor::task]
async fn net_task(mut runner: embassy_net::Runner<'static, cyw43::NetDriver<'static>>) -> ! {
    runner.run().await
}

/// Start the chip and the network stack, then follow [`Command`]s.
#[embassy_executor::task]
pub async fn wifi_task(spawner: Spawner, p: Peripherals) -> ! {
    let firmware = aligned_bytes!("../cyw43-firmware/43439A0.bin");
    let clm = aligned_bytes!("../cyw43-firmware/43439A0_clm.bin");
    let nvram = aligned_bytes!("../cyw43-firmware/nvram_rp2040.bin");

    let pwr = Output::new(p.pwr, Level::Low);
    let cs = Output::new(p.cs, Level::High);
    let mut pio = Pio::new(p.pio, Irqs);
    let spi = PioSpi::new(
        &mut pio.common,
        pio.sm0,
        // The Pico 2 W needs a slower SPI clock than the Pico W (embassy issue #3960).
        RM2_CLOCK_DIVIDER,
        pio.irq0,
        cs,
        p.dio,
        p.clk,
        dma::Channel::new(p.dma, Irqs),
    );

    static STATE: StaticCell<cyw43::State> = StaticCell::new();
    let (net_device, mut control, runner) =
        cyw43::new(STATE.init(cyw43::State::new()), pwr, spi, firmware, nvram).await;
    spawner.spawn(chip_task(runner).unwrap());
    control.init(clm).await;
    // Mains powered: favour responsiveness over power.
    control.set_power_management(cyw43::PowerManagementMode::None).await;
    info!("wifi chip up");

    let mut dhcp = DhcpConfig::default();
    dhcp.hostname = heapless::String::try_from(HOSTNAME).ok();
    // The first DISCOVER often goes out a moment before the network passes broadcasts
    // and is lost; the default 10 s before retrying made getting an address take ~11 s.
    dhcp.retry_config.discover_timeout = smoltcp::time::Duration::from_secs(DHCP_RETRY_S);
    dhcp.retry_config.initial_request_timeout = smoltcp::time::Duration::from_secs(DHCP_RETRY_S);
    static RESOURCES: StaticCell<StackResources<4>> = StaticCell::new();
    let (stack, runner) = embassy_net::new(
        net_device,
        Config::dhcpv4(dhcp),
        RESOURCES.init(StackResources::new()),
        RoscRng.next_u64(),
    );
    spawner.spawn(net_task(runner).unwrap());
    spawner.spawn(crate::server::server_task(stack).unwrap());
    spawner.spawn(crate::ntp::ntp_task(stack).unwrap());

    update(|s| s.state = WifiState::Off);
    run(&mut control, stack).await
}

/// The Wi-Fi state machine, forever.
async fn run(control: &mut cyw43::Control<'static>, stack: Stack<'static>) -> ! {
    let mut network: Option<Credentials> = None;
    let mut backoff = Backoff::new();
    let mut attempt = 0;
    loop {
        let Some(creds) = network.clone() else {
            update(|s| {
                *s = WifiStatus { state: WifiState::Off, ..Default::default() };
            });
            network = match COMMANDS.receive().await {
                Command::Connect(c) => Some(c),
                Command::Forget => None,
                Command::Scan => {
                    scan(control).await;
                    None
                }
            };
            continue;
        };

        attempt += 1;
        info!("joining {:?} (attempt {attempt})", creds.ssid.as_str());
        update(|s| {
            *s = WifiStatus {
                state: WifiState::Connecting { attempt },
                ssid: creds.ssid.clone(),
                ..Default::default()
            };
        });
        let options = if creds.is_open() {
            JoinOptions::new_open()
        } else {
            JoinOptions::new(creds.password.as_bytes())
        };

        let started = Instant::now();
        let next = match control.join(&creds.ssid, options).await {
            Ok(()) => {
                info!("joined after {} ms", started.elapsed().as_millis());
                backoff.reset();
                attempt = 0;
                connected(control, stack, started).await
            }
            Err(e) => {
                let pause = backoff.next_pause_s();
                let reason = reason(&e);
                warn!("joining failed: {}; retrying in {pause} s", reason.as_str());
                update(|s| s.state = WifiState::Retrying { reason });
                match select(Timer::after_secs(pause.into()), COMMANDS.receive()).await {
                    Either::First(()) => None,
                    Either::Second(command) => Some(command),
                }
            }
        };

        // A command cut things short: act on it.
        match next {
            None => {}
            Some(Command::Connect(c)) => {
                control.leave().await;
                (network, attempt) = (Some(c), 0);
                backoff.reset();
            }
            Some(Command::Forget) => {
                control.leave().await;
                info!("wifi forgotten");
                (network, attempt) = (None, 0);
            }
            Some(Command::Scan) => scan(control).await,
        }
    }
}

/// Joined: wait for the link and an address, keep the status fresh, until the link
/// drops (`None`; the network is left, ready to join again) or a command arrives.
///
/// `started` is when joining began, for the timings in the log.
async fn connected(
    control: &mut cyw43::Control<'static>,
    stack: Stack<'static>,
    started: Instant,
) -> Option<Command> {
    update(|s| s.state = WifiState::Joined);
    // The stack learns about the link a moment after the join returns. Watching for
    // "link down" before it has seen "up" would fire at once.
    match select3(stack.wait_link_up(), COMMANDS.receive(), Timer::after(LINK_UP_TIMEOUT)).await {
        Either3::First(()) => info!("link up after {} ms", started.elapsed().as_millis()),
        Either3::Second(command) => return Some(command),
        Either3::Third(()) => {
            warn!("joined, but the link didn't come up");
            control.leave().await;
            return None;
        }
    }
    loop {
        let config = stack.config_v4();
        if let Some(c) = &config {
            update(|s| {
                s.state = WifiState::Connected;
                s.ip = Some(c.address.address().octets());
            });
        }
        let waiting_for_address = async {
            if config.is_none() {
                stack.wait_config_up().await;
                let address = stack.config_v4().map(|c| c.address);
                info!("wifi connected after {} ms: {address:?}", started.elapsed().as_millis());
            } else {
                core::future::pending::<()>().await;
            }
        };
        match select4(
            stack.wait_link_down(),
            COMMANDS.receive(),
            waiting_for_address,
            Timer::after(RSSI_EVERY),
        )
        .await
        {
            Either4::First(()) => {
                warn!("wifi link lost");
                update(|s| (s.ip, s.rssi) = (None, None));
                // Leave properly, so the next join starts from a clean state.
                control.leave().await;
                return None;
            }
            Either4::Second(Command::Scan) => scan(control).await,
            Either4::Second(command) => return Some(command),
            Either4::Third(()) => {}
            Either4::Fourth(()) => {
                let rssi = control.get_rssi().await;
                update(|s| s.rssi = i16::try_from(rssi).ok());
            }
        }
    }
}

/// Look for networks; keep the strongest entry per name, strongest first.
async fn scan(control: &mut cyw43::Control<'static>) {
    SCAN.lock(|s| {
        let mut s = s.borrow_mut();
        s.done = false;
        s.networks.clear();
    });
    let mut scanner = control.scan(ScanOptions::default()).await;
    while let Some(bss) = scanner.next().await {
        let len = usize::from(bss.ssid_len).min(32);
        let Ok(name) = core::str::from_utf8(&bss.ssid[..len]) else { continue };
        if name.is_empty() {
            continue; // hidden network
        }
        let found = Found {
            ssid: Ssid::try_from(name).unwrap_or_default(),
            rssi: bss.rssi,
            channel: bss.ctl_ch,
            // The "privacy" capability bit.
            secured: bss.capability & 0x0010 != 0,
        };
        SCAN.lock(|s| {
            let networks = &mut s.borrow_mut().networks;
            match networks.iter_mut().find(|n| n.ssid == found.ssid) {
                Some(seen) if seen.rssi >= found.rssi => {}
                Some(seen) => *seen = found,
                None => {
                    let _ = networks.push(found);
                }
            }
        });
    }
    drop(scanner);
    SCAN.lock(|s| {
        let mut s = s.borrow_mut();
        s.networks.sort_unstable_by_key(|n| core::cmp::Reverse(n.rssi));
        s.done = true;
    });
    info!("scan done: {} networks", SCAN.lock(|s| s.borrow().networks.len()));
}

/// A short reason for the status, from a join error.
fn reason(e: &JoinError) -> Reason {
    let mut r = Reason::new();
    match e {
        JoinError::NetworkNotFound => {
            let _ = r.push_str("network not found");
        }
        JoinError::AuthenticationFailure => {
            let _ = r.push_str("wrong password?");
        }
        JoinError::JoinFailure(code) => {
            let _ = core::fmt::write(&mut r, format_args!("join failed ({code})"));
        }
    }
    r
}
