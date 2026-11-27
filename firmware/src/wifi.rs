//! Wi-Fi, bring-up stage (plan step 3a).
//!
//! Starts the CYW43439 on PIO1 + DMA channel 3, then:
//!
//! - with a network given at build time (`MAGICBAR_WIFI_SSID`, `MAGICBAR_WIFI_PASSWORD`;
//!   for development only, until credentials can be set over USB): joins it, gets an
//!   address by DHCP, logs it, and rejoins when the link drops
//! - without: logs the networks it can see, to show the radio works
//!
//! Runs as its own task, so the display starts straight away.

use cyw43::{JoinOptions, ScanOptions, aligned_bytes};
use cyw43_pio::{PioSpi, RM2_CLOCK_DIVIDER};
use embassy_executor::Spawner;
use embassy_net::{Config, DhcpConfig, StackResources};
use embassy_rp::clocks::RoscRng;
use embassy_rp::dma;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH3, PIN_23, PIN_24, PIN_25, PIN_29, PIO1};
use embassy_rp::pio::Pio;
use embassy_rp::Peri;
use embassy_time::{Duration, Timer};
use log::{info, warn};
use static_cell::StaticCell;

use crate::Irqs;

/// Network for development builds, from the environment at build time.
const SSID: Option<&str> = option_env!("MAGICBAR_WIFI_SSID");
const PASSWORD: Option<&str> = option_env!("MAGICBAR_WIFI_PASSWORD");

/// Name the board gives itself in DHCP (shows up in the router's client list).
const HOSTNAME: &str = "magicbar";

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

/// Start the chip and the network stack, then join (or scan).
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
    let (net_device, mut control, runner) = cyw43::new(STATE.init(cyw43::State::new()), pwr, spi, firmware, nvram).await;
    spawner.spawn(chip_task(runner).unwrap());
    control.init(clm).await;
    // Mains powered: favour responsiveness over power.
    control.set_power_management(cyw43::PowerManagementMode::None).await;
    info!("wifi chip up");

    let mut dhcp = DhcpConfig::default();
    dhcp.hostname = heapless::String::try_from(HOSTNAME).ok();
    static RESOURCES: StaticCell<StackResources<4>> = StaticCell::new();
    let (stack, runner) = embassy_net::new(
        net_device,
        Config::dhcpv4(dhcp),
        RESOURCES.init(StackResources::new()),
        RoscRng.next_u64(),
    );
    spawner.spawn(net_task(runner).unwrap());

    let (Some(ssid), Some(password)) = (SSID, PASSWORD) else {
        info!("no wifi network set; scanning to check the radio");
        loop {
            let mut scanner = control.scan(ScanOptions::default()).await;
            while let Some(bss) = scanner.next().await {
                let name = core::str::from_utf8(&bss.ssid[..usize::from(bss.ssid_len).min(32)]).unwrap_or("?");
                info!("  seen {name:?} ({} dBm, channel {})", bss.rssi, bss.ctl_ch);
            }
            drop(scanner);
            Timer::after(Duration::from_secs(60)).await;
        }
    };

    let mut backoff = Duration::from_secs(1);
    loop {
        info!("joining {ssid:?}");
        match control.join(ssid, JoinOptions::new(password.as_bytes())).await {
            Ok(()) => {
                backoff = Duration::from_secs(1);
                stack.wait_config_up().await;
                if let Some(config) = stack.config_v4() {
                    info!("wifi connected: {}", config.address);
                }
                stack.wait_link_down().await;
                warn!("wifi link lost");
            }
            Err(e) => {
                warn!("joining failed: {e:?}; retrying in {} s", backoff.as_secs());
                Timer::after(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        }
    }
}
