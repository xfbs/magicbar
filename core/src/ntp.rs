//! SNTP (RFC 4330): ask a time server what time it is. Packets only; the firmware
//! does the network part.
//!
//! - **Request:** 48 bytes, "client, version 4", with a random value in the transmit
//!   timestamp. A real server copies it into the reply's origin timestamp, so
//!   replies that don't echo it (stale, or forged by someone who can't see our
//!   traffic) are refused. Plain NTP can't stop someone who *can* see it
//! - **Reply:** refused unless it's from a server (mode 4) that says it's
//!   synchronized (not leap indicator 3, stratum 1..=15). Stratum 0 is a "kiss of
//!   death": the server wants us to back off
//! - **Time:** the server's transmit time, plus half the network delay (round trip
//!   minus the time the server held the request)

/// Where to ask.
pub const SERVER: &str = "pool.ntp.org";
/// NTP's UDP port.
pub const PORT: u16 = 123;
/// Size of an NTP packet without extensions.
pub const PACKET_LEN: usize = 48;
/// Sync this often once it has worked.
pub const SYNC_EVERY_MS: u64 = 6 * 3600 * 1000;

/// Seconds from 1900 (NTP's start) to 1970 (Unix's).
const NTP_TO_UNIX_S: i64 = 2_208_988_800;

/// Why a reply was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter than an NTP packet.
    TooShort,
    /// Not a server reply (mode isn't 4).
    NotServer,
    /// The server isn't synchronized itself.
    Unsynchronized,
    /// "Kiss of death" (stratum 0): the server asks us to stop or slow down.
    KissOfDeath,
    /// It doesn't echo our request (stale or forged).
    WrongOrigin,
    /// No transmit time.
    NoTime,
}

/// The request to send, carrying `nonce` (a fresh random value each time).
pub fn request(nonce: u64) -> [u8; PACKET_LEN] {
    let mut packet = [0u8; PACKET_LEN];
    packet[0] = 0b00_100_011; // leap indicator 0, version 4, mode 3 (client)
    packet[40..48].copy_from_slice(&nonce.to_be_bytes());
    packet
}

/// The times a valid reply carries, in Unix milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    /// When the server received the request.
    pub received_ms: i64,
    /// When the server sent the reply.
    pub sent_ms: i64,
}

/// Check a reply to the request that carried `nonce`.
pub fn parse(packet: &[u8], nonce: u64) -> Result<Reply, Error> {
    let p: &[u8; PACKET_LEN] =
        packet.get(..PACKET_LEN).and_then(|p| p.try_into().ok()).ok_or(Error::TooShort)?;
    let (leap, mode, stratum) = (p[0] >> 6, p[0] & 0b111, p[1]);
    if mode != 4 {
        return Err(Error::NotServer);
    }
    if stratum == 0 {
        return Err(Error::KissOfDeath);
    }
    if leap == 3 || stratum > 15 {
        return Err(Error::Unsynchronized);
    }
    if p[24..32] != nonce.to_be_bytes() {
        return Err(Error::WrongOrigin);
    }
    let sent_ms = timestamp_ms(&p[40..48]).ok_or(Error::NoTime)?;
    let received_ms = timestamp_ms(&p[32..40]).unwrap_or(sent_ms);
    Ok(Reply { received_ms, sent_ms })
}

/// An NTP timestamp (seconds since 1900, 32.32 fixed point) as Unix ms; `None` if 0.
///
/// The seconds wrap in 2036: values below 2^31 are taken as after that (era 1),
/// which is right from 1968 until 2104.
fn timestamp_ms(bytes: &[u8]) -> Option<i64> {
    let secs = u32::from_be_bytes(bytes[..4].try_into().ok()?);
    let frac = u32::from_be_bytes(bytes[4..8].try_into().ok()?);
    if secs == 0 && frac == 0 {
        return None;
    }
    let era = if secs < 0x8000_0000 { 1i64 << 32 } else { 0 };
    let ntp_s = i64::from(secs) + era;
    // Rounded to the nearest millisecond (truncating would lose up to 1 ms).
    let ms = ((u64::from(frac) * 1000) + (1 << 31)) >> 32;
    Some((ntp_s - NTP_TO_UNIX_S) * 1000 + ms as i64)
}

/// Unix ms at the moment the reply arrived, given when the request was sent and the
/// reply received by the local (monotonic) clock.
pub fn time_at_receipt(reply: &Reply, local_sent_ms: u64, local_received_ms: u64) -> i64 {
    let round_trip = local_received_ms.saturating_sub(local_sent_ms) as i64;
    let held = (reply.sent_ms - reply.received_ms).clamp(0, round_trip);
    reply.sent_ms + (round_trip - held) / 2
}

/// Seconds to wait after `failures` failed syncs in a row: 1 min, doubling, at most 1 h.
pub fn retry_s(failures: u32) -> u64 {
    (60u64 << failures.saturating_sub(1).min(6)).min(3600)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-27 10:00:00 UTC in Unix seconds.
    const UNIX_S: i64 = 1_795_773_600;

    /// An NTP timestamp for Unix ms.
    fn ntp(unix_ms: i64) -> [u8; 8] {
        let ntp_ms = unix_ms + NTP_TO_UNIX_S * 1000;
        let secs = (ntp_ms / 1000) as u64 as u32; // wraps after 2036, as on the wire
        let frac = (((ntp_ms % 1000) as u64) << 32) / 1000;
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&secs.to_be_bytes());
        b[4..].copy_from_slice(&(frac as u32).to_be_bytes());
        b
    }

    /// A good server reply to `nonce`.
    fn reply(nonce: u64, received_ms: i64, sent_ms: i64) -> [u8; PACKET_LEN] {
        let mut p = [0u8; PACKET_LEN];
        p[0] = 0b00_100_100; // leap 0, version 4, mode 4 (server)
        p[1] = 2; // stratum
        p[24..32].copy_from_slice(&nonce.to_be_bytes());
        p[32..40].copy_from_slice(&ntp(received_ms));
        p[40..48].copy_from_slice(&ntp(sent_ms));
        p
    }

    #[test]
    fn request_is_a_v4_client_packet_with_the_nonce() {
        let r = request(0x0102_0304_0506_0708);
        assert_eq!(r[0], 0x23);
        assert_eq!(&r[40..48], &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(r[1..40].iter().all(|&b| b == 0));
    }

    #[test]
    fn reads_the_time() {
        let t = UNIX_S * 1000 + 250;
        let parsed = parse(&reply(42, t - 3, t), 42).unwrap();
        assert_eq!(parsed, Reply { received_ms: t - 3, sent_ms: t });
    }

    #[test]
    fn every_millisecond_survives_the_round_trip() {
        for ms in 0..1000 {
            let t = UNIX_S * 1000 + ms;
            assert_eq!(parse(&reply(1, t, t), 1).unwrap().sent_ms, t, "{ms} ms");
        }
    }

    #[test]
    fn after_2036_still_right() {
        // 2040-01-01 00:00:00 UTC: NTP seconds have wrapped (era 1).
        let t = 2_208_988_800_000;
        assert_eq!(parse(&reply(7, t, t), 7).unwrap().sent_ms, t);
    }

    #[test]
    fn refuses_bad_replies() {
        let t = UNIX_S * 1000;
        let good = reply(9, t, t);
        assert_eq!(parse(&good[..47], 9), Err(Error::TooShort));
        assert_eq!(parse(&good, 8), Err(Error::WrongOrigin));

        let mut client = good;
        client[0] = 0b00_100_011;
        assert_eq!(parse(&client, 9), Err(Error::NotServer));
        let mut unsynced = good;
        unsynced[0] |= 0b11 << 6;
        assert_eq!(parse(&unsynced, 9), Err(Error::Unsynchronized));
        let mut kod = good;
        kod[1] = 0;
        assert_eq!(parse(&kod, 9), Err(Error::KissOfDeath));
        let mut stratum16 = good;
        stratum16[1] = 16;
        assert_eq!(parse(&stratum16, 9), Err(Error::Unsynchronized));
        let mut no_time = good;
        no_time[40..48].fill(0);
        assert_eq!(parse(&no_time, 9), Err(Error::NoTime));
    }

    #[test]
    fn compensates_for_network_delay() {
        // 100 ms round trip, server held it 20 ms: 40 ms each way.
        let r = Reply { received_ms: 1_000_000, sent_ms: 1_000_020 };
        assert_eq!(time_at_receipt(&r, 5000, 5100), 1_000_060);
        // A server claiming to hold it longer than the round trip can't add time.
        let odd = Reply { received_ms: 1_000_000, sent_ms: 1_000_500 };
        assert_eq!(time_at_receipt(&odd, 5000, 5100), 1_000_500);
    }

    #[test]
    fn retries_slow_down_to_an_hour() {
        let waits: Vec<u64> = (1..=9).map(retry_s).collect();
        assert_eq!(waits, [60, 120, 240, 480, 960, 1920, 3600, 3600, 3600]);
    }
}
