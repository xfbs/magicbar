//! Network time: once there's an address, ask `pool.ntp.org` what time it is, then
//! again every 6 hours. Packets are built and checked by `magicbar_core::ntp`; this
//! only does the network part. The main loop sets the clock from [`SYNCED`].
//!
//! Off when the `SYSTEM › NTP` setting is off (the main loop keeps [`ENABLED`] in
//! step with it).

use core::sync::atomic::{AtomicBool, Ordering};

use embassy_net::dns::DnsQueryType;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{IpEndpoint, Stack};
use embassy_rp::clocks::RoscRng;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use log::{info, warn};
use magicbar_core::ntp;

/// Whether to sync at all.
pub static ENABLED: AtomicBool = AtomicBool::new(true);

/// A time from the network.
#[derive(Clone, Copy, Debug)]
pub struct Synced {
    /// Unix ms…
    pub unix_ms: i64,
    /// …at this moment (ms since boot).
    pub at_ms: u64,
}

/// The latest time from the network, for the main loop.
pub static SYNCED: Signal<CriticalSectionRawMutex, Synced> = Signal::new();

/// How long to wait for the name lookup, and for the reply.
const DNS_TIMEOUT: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(3);

/// Sync now and then, forever.
#[embassy_executor::task]
pub async fn ntp_task(stack: Stack<'static>) -> ! {
    let mut failures = 0;
    loop {
        stack.wait_config_up().await;
        if !ENABLED.load(Ordering::Relaxed) {
            Timer::after_secs(10).await;
            continue;
        }
        match sync(stack).await {
            Ok(synced) => {
                failures = 0;
                info!("time from {}: {} (unix ms)", ntp::SERVER, synced.unix_ms);
                SYNCED.signal(synced);
                Timer::after_millis(ntp::SYNC_EVERY_MS).await;
            }
            Err(why) => {
                failures += 1;
                let wait = ntp::retry_s(failures);
                warn!("ntp failed: {why}; trying again in {wait} s");
                Timer::after_secs(wait).await;
            }
        }
    }
}

/// Ask once.
async fn sync(stack: Stack<'static>) -> Result<Synced, &'static str> {
    let addresses = with_timeout(DNS_TIMEOUT, stack.dns_query(ntp::SERVER, DnsQueryType::A))
        .await
        .map_err(|_| "name lookup timed out")?
        .map_err(|_| "name lookup failed")?;
    let server = *addresses.first().ok_or("no address for the server")?;

    let (mut rx_meta, mut tx_meta) = ([PacketMetadata::EMPTY; 2], [PacketMetadata::EMPTY; 2]);
    let (mut rx_buf, mut tx_buf) = ([0u8; 128], [0u8; 128]);
    let mut socket = UdpSocket::new(stack, &mut rx_meta, &mut rx_buf, &mut tx_meta, &mut tx_buf);
    // A random high port, so replies to an earlier request don't land here.
    let port = 49152 + (RoscRng.next_u32() % 16384) as u16;
    socket.bind(port).map_err(|_| "couldn't open a socket")?;

    let nonce = RoscRng.next_u64();
    let sent = Instant::now();
    socket
        .send_to(&ntp::request(nonce), IpEndpoint::new(server, ntp::PORT))
        .await
        .map_err(|_| "couldn't send")?;

    let mut buf = [0u8; 128];
    let deadline = sent + REPLY_TIMEOUT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let (len, meta) = with_timeout(left, socket.recv_from(&mut buf))
            .await
            .map_err(|_| "no reply")?
            .map_err(|_| "receive failed")?;
        let received = Instant::now();
        if meta.endpoint.addr != server {
            continue; // not from the server we asked
        }
        match ntp::parse(&buf[..len], nonce) {
            Ok(reply) => {
                let unix_ms = ntp::time_at_receipt(&reply, sent.as_millis(), received.as_millis());
                return Ok(Synced { unix_ms, at_ms: received.as_millis() });
            }
            Err(ntp::Error::WrongOrigin) => continue, // stale or forged: keep waiting
            Err(ntp::Error::KissOfDeath) => return Err("server asked us to back off"),
            Err(_) => return Err("bad reply"),
        }
    }
}
