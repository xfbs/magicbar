//! The encrypted link between the server and devices or CLIs: Noise `IK`
//! (`Noise_IK_25519_ChaChaPoly_BLAKE2s`), via `clatter`.
//!
//! The device or CLI starts (it knows the server's public key); the server answers.
//! Two handshake messages, each carrying a small payload:
//!
//! ```text
//! client → server   e, es, s, ss   + Hello { protocol, role }
//! server → client   e, ee, se      + Welcome { protocol }
//! ```
//!
//! After that both sides have the other's static key (the server learns who the
//! client is from `s`) and exchange encrypted messages. On TCP every message (the two
//! handshake messages too) is a *frame*: a 2-byte big-endian length, then the bytes.
//! Inside, postcard-encoded [`ToDevice`] / [`FromDevice`] (server ⇄ device) or
//! [`CliToServer`] / [`ServerToCli`] (CLI ⇄ server).
//!
//! The random number generator is a type parameter: the device brings its own, the
//! CLI and server use the operating system's (feature `host`).

use clatter::bytearray::SensitiveByteArray;
use clatter::crypto::cipher::ChaChaPoly;
use clatter::crypto::dh::X25519;
use clatter::crypto::hash::Blake2s;
use clatter::handshakepattern::noise_ik;
use clatter::traits::{Handshaker, Rng};
use clatter::transportstate::TransportState;
use clatter::{KeyPair, NqHandshakeCore};
use serde::{Deserialize, Serialize};

use crate::{Name, Request, Response};

/// The full Noise protocol name, for other implementations (e.g. `snow`).
pub const NOISE: &str = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
/// Mixed into the handshake: a link for another purpose (or version of this one)
/// can't be mistaken for this one.
pub const PROLOGUE: &[u8] = b"magicbar link 1";
/// Largest frame we send or accept (bytes after the length prefix).
pub const MAX_FRAME: usize = 1024;
/// The default TCP port.
pub const PORT: u16 = 7700;

/// A handshake in progress.
pub type Handshake<R> = NqHandshakeCore<X25519, ChaChaPoly, Blake2s, R>;
/// An established link.
pub type Transport = TransportState<ChaChaPoly, Blake2s>;

/// Why the link failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkError {
    /// The handshake failed (e.g. the server isn't who we expected).
    Handshake,
    /// A message couldn't be encrypted or decrypted (tampered with, or out of order).
    Crypto,
    /// A message couldn't be encoded or decoded.
    Encoding,
    /// A frame was larger than [`MAX_FRAME`].
    TooLarge,
}

fn keypair(secret: &[u8; 32]) -> KeyPair<[u8; 32], SensitiveByteArray<[u8; 32]>> {
    let secret = SensitiveByteArray::new(*secret);
    let public = <X25519 as clatter::traits::Dh>::pubkey(&secret);
    KeyPair::new(public, secret)
}

/// Start a handshake as a device or CLI: `secret` is ours, `server` the server's
/// public key.
pub fn initiator<R: Rng>(secret: &[u8; 32], server: &[u8; 32]) -> Result<Handshake<R>, LinkError> {
    Handshake::<R>::new(
        noise_ik(),
        PROLOGUE,
        true,
        Some(keypair(secret)),
        None,
        Some(*server),
        None,
    )
    .map_err(|_| LinkError::Handshake)
}

/// Answer a handshake as the server.
pub fn responder<R: Rng>(secret: &[u8; 32]) -> Result<Handshake<R>, LinkError> {
    Handshake::<R>::new(noise_ik(), PROLOGUE, false, Some(keypair(secret)), None, None, None)
        .map_err(|_| LinkError::Handshake)
}

/// Write a handshake message carrying `payload` (postcard-encoded) into `out`.
pub fn write_handshake<R: Rng, T: Serialize>(
    hs: &mut Handshake<R>,
    payload: &T,
    out: &mut [u8],
) -> Result<usize, LinkError> {
    let mut plain = [0u8; 128];
    let plain = postcard::to_slice(payload, &mut plain).map_err(|_| LinkError::Encoding)?;
    hs.write_message(plain, out).map_err(|_| LinkError::Handshake)
}

/// Read a handshake message and decode its payload.
pub fn read_handshake<R: Rng, T: for<'de> Deserialize<'de>>(
    hs: &mut Handshake<R>,
    message: &[u8],
) -> Result<T, LinkError> {
    let mut plain = [0u8; 128];
    let n = hs.read_message(message, &mut plain).map_err(|_| LinkError::Handshake)?;
    postcard::from_bytes(&plain[..n]).map_err(|_| LinkError::Encoding)
}

/// The finished handshake as a link, and the peer's static public key (for the
/// server: who connected).
pub fn finish<R: Rng>(hs: Handshake<R>) -> Result<(Transport, [u8; 32]), LinkError> {
    let peer = hs.get_remote_static().ok_or(LinkError::Handshake)?;
    let transport = hs.finalize().map_err(|_| LinkError::Handshake)?;
    Ok((transport, peer))
}

/// Encrypt `message` (postcard) into `out`, returning the frame's length.
pub fn seal<T: Serialize>(
    link: &mut Transport,
    message: &T,
    out: &mut [u8],
) -> Result<usize, LinkError> {
    let mut plain = [0u8; MAX_FRAME];
    let plain = postcard::to_slice(message, &mut plain).map_err(|_| LinkError::Encoding)?;
    let n = link.send(plain, out).map_err(|_| LinkError::Crypto)?;
    if n > MAX_FRAME {
        return Err(LinkError::TooLarge);
    }
    Ok(n)
}

/// Decrypt a frame and decode the message.
pub fn open<T: for<'de> Deserialize<'de>>(
    link: &mut Transport,
    frame: &[u8],
) -> Result<T, LinkError> {
    let mut plain = [0u8; MAX_FRAME];
    let n = link.receive(frame, &mut plain).map_err(|_| LinkError::Crypto)?;
    postcard::from_bytes(&plain[..n]).map_err(|_| LinkError::Encoding)
}

/// The length prefix for a frame of `len` bytes.
pub fn frame_header(len: usize) -> [u8; 2] {
    (len as u16).to_be_bytes()
}

/// A frame's length from its prefix; refuses frames larger than [`MAX_FRAME`].
pub fn frame_len(header: [u8; 2]) -> Result<usize, LinkError> {
    let len = usize::from(u16::from_be_bytes(header));
    if len > MAX_FRAME { Err(LinkError::TooLarge) } else { Ok(len) }
}

/// Who is connecting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    /// A magicbar.
    Device,
    /// The `magicbar` command.
    Cli,
}

/// The client's handshake payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// Its [`crate::VERSION`].
    pub protocol: u16,
    /// What it is.
    pub role: Role,
}

/// The server's handshake payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    /// The server's [`crate::VERSION`]. A client that doesn't match should say so and
    /// disconnect.
    pub protocol: u16,
}

/// Server → device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToDevice {
    /// Answer this (as if it came over USB, minus USB-only requests).
    Request {
        /// Echoed in the answer.
        id: u32,
        /// The request.
        request: Request,
    },
    /// Still there? Answer with [`FromDevice::Pong`].
    Ping,
    /// Your login code (keep it, show it): someone who has it can ask to log in.
    SetCode {
        /// Formatted, e.g. `7Q2K-M9XD-4H6P`.
        code: Code,
    },
    /// Someone typed the right code: may they log in? Answer with
    /// [`FromDevice::LoginAnswer`] (hold C: yes, tap D: no).
    ConfirmLogin {
        /// Echoed in the answer.
        id: u32,
        /// What they call themselves (their computer's name, or a browser).
        name: Name,
    },
}

/// Device → server.
// `Response` is much bigger than the rest, but there's no heap on the device to box
// it in, and only one of these exists at a time.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromDevice {
    /// The answer to [`ToDevice::Request`] `id`.
    Response {
        /// From the request.
        id: u32,
        /// The answer.
        response: Response,
    },
    /// Answer to [`ToDevice::Ping`].
    Pong,
    /// Let this CLI use me (it asked over USB: physical access is the proof).
    AddLogin {
        /// The CLI's public key.
        cli_key: [u8; 32],
        /// What to call it in the list of logins.
        name: Name,
    },
    /// Sent first after connecting: whether I have a login code (if not, make one).
    Ready {
        /// Whether a code is stored.
        has_code: bool,
    },
    /// The answer to [`ToDevice::ConfirmLogin`] `id`.
    LoginAnswer {
        /// From the question.
        id: u32,
        /// Whether it was accepted on the device.
        accepted: bool,
    },
    /// Make a new login code (the old one stops working; logins stay).
    NewCode,
    /// Drop every login for me.
    LogoutAll,
}

/// CLI → server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CliToServer {
    /// Pass `request` to `device` and bring back the answer.
    Forward {
        /// Echoed in the answer.
        id: u32,
        /// The device's public key.
        device: [u8; 32],
        /// The request.
        request: Request,
    },
    /// Still there?
    Ping,
    /// Log in to the device whose login code this is. Answered with
    /// [`ServerToCli::LoginResult`] once someone has answered on the device (or not).
    Login {
        /// Echoed in the answer.
        id: u32,
        /// As typed (see [`normalize_code`]).
        code: heapless::String<24>,
        /// What the device should call this CLI.
        name: Name,
    },
    /// Login `index` of `device` (0, 1, … until `None`). Only for a logged-in CLI.
    ListLogins {
        /// Echoed in the answer.
        id: u32,
        /// The device.
        device: [u8; 32],
        /// Which one.
        index: u16,
    },
    /// End the login of `cli_key` (one's own, or another's) on `device`.
    Revoke {
        /// Echoed in the answer.
        id: u32,
        /// The device.
        device: [u8; 32],
        /// Whose login.
        cli_key: [u8; 32],
    },
}

/// Server → CLI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerToCli {
    /// The device's answer to [`CliToServer::Forward`] `id`.
    Response {
        /// From the request.
        id: u32,
        /// The device's answer.
        response: Response,
    },
    /// The request wasn't passed on, or got no answer.
    Refused {
        /// From the request.
        id: u32,
        /// Why.
        why: Refusal,
    },
    /// Answer to [`CliToServer::Ping`].
    Pong,
    /// Answer to [`CliToServer::Login`].
    LoginResult {
        /// From the request.
        id: u32,
        /// How it went.
        result: LoginResult,
    },
    /// Answer to [`CliToServer::ListLogins`].
    LoginEntry {
        /// From the request.
        id: u32,
        /// The login, if there are that many.
        entry: Option<LoginInfo>,
    },
    /// Answer to [`CliToServer::Revoke`].
    Done {
        /// From the request.
        id: u32,
    },
}

/// How a login attempt went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoginResult {
    /// Accepted on the device: this CLI may use it from now on.
    Accepted {
        /// The device's public key, to address it with.
        device: [u8; 32],
    },
    /// No device has that code.
    WrongCode,
    /// Too many failed logins from this address lately: try again in a minute.
    TooManyTries,
    /// The device isn't connected, so nobody can confirm.
    Offline,
    /// Declined on the device.
    Declined,
    /// Nobody answered on the device in time.
    NoAnswer,
}

/// One login, for listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginInfo {
    /// The CLI's public key.
    pub cli_key: [u8; 32],
    /// Its name.
    pub name: Name,
    /// When it logged in (Unix seconds).
    pub added: u64,
    /// When it was last used (Unix seconds).
    pub last_used: Option<u64>,
    /// From where.
    pub last_ip: heapless::String<45>,
}

/// A login code, formatted: `7Q2K-M9XD-4H6P`.
pub type Code = heapless::String<16>;

/// Characters a login code uses: no `0`, `O`, `1`, `I`, which look alike.
pub const CODE_ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
/// Characters in a code: 4 to find the device, 8 secret.
pub const CODE_LEN: usize = 12;

/// A code as typed (any case, with or without dashes or spaces) to its 12 characters;
/// `None` if it isn't one.
pub fn normalize_code(typed: &str) -> Option<heapless::String<CODE_LEN>> {
    let mut out = heapless::String::new();
    for c in typed.chars().filter(|c| !matches!(c, '-' | ' ')) {
        let c = c.to_ascii_uppercase();
        if !c.is_ascii() || !CODE_ALPHABET.contains(&(c as u8)) {
            return None;
        }
        out.push(c).ok()?;
    }
    (out.len() == CODE_LEN).then_some(out)
}

/// 12 code characters as `XXXX-XXXX-XXXX`.
pub fn format_code(chars: &str) -> Code {
    let mut out = Code::new();
    for (i, c) in chars.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            let _ = out.push('-');
        }
        let _ = out.push(c);
    }
    out
}

/// Why the server didn't deliver a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    /// This CLI isn't logged in to that device.
    NotLoggedIn,
    /// The device isn't connected right now.
    Offline,
    /// The device didn't answer in time.
    Timeout,
    /// That request only works over USB.
    UsbOnly,
}

#[cfg(test)]
mod tests {
    extern crate std;
    use std::{vec, vec::Vec};

    use super::*;
    use crate::VERSION;
    use rand_core::OsRng;

    /// Keys made the same way the device and CLI make them.
    fn key(seed: u8) -> ([u8; 32], [u8; 32]) {
        let secret = [seed; 32];
        (secret, <X25519 as clatter::traits::Dh>::pubkey(&SensitiveByteArray::new(secret)))
    }

    fn hello() -> Hello {
        Hello { protocol: VERSION, role: Role::Device }
    }

    #[test]
    fn handshake_and_messages_both_ways() {
        let (device_secret, device_public) = key(1);
        let (server_secret, server_public) = key(2);
        let mut client = initiator::<OsRng>(&device_secret, &server_public).unwrap();
        let mut server = responder::<OsRng>(&server_secret).unwrap();

        let mut m1 = [0u8; MAX_FRAME];
        let n = write_handshake(&mut client, &hello(), &mut m1).unwrap();
        assert_eq!(read_handshake::<_, Hello>(&mut server, &m1[..n]).unwrap(), hello());
        let mut m2 = [0u8; MAX_FRAME];
        let n = write_handshake(&mut server, &Welcome { protocol: VERSION }, &mut m2).unwrap();
        assert_eq!(read_handshake::<_, Welcome>(&mut client, &m2[..n]).unwrap().protocol, VERSION);

        let (mut client, server_seen) = finish(client).unwrap();
        let (mut server, client_seen) = finish(server).unwrap();
        assert_eq!(client_seen, device_public, "the server learns who connected");
        assert_eq!(server_seen, server_public);

        let mut frame = [0u8; MAX_FRAME];
        let msg = ToDevice::Request { id: 7, request: Request::Info };
        let n = seal(&mut server, &msg, &mut frame).unwrap();
        assert_eq!(open::<ToDevice>(&mut client, &frame[..n]).unwrap(), msg);
        let back = FromDevice::Pong;
        let n = seal(&mut client, &back, &mut frame).unwrap();
        assert_eq!(open::<FromDevice>(&mut server, &frame[..n]).unwrap(), back);
    }

    #[test]
    fn wrong_server_key_fails() {
        let (device_secret, _) = key(1);
        let (server_secret, _) = key(2);
        let (_, someone_else) = key(3);
        let mut client = initiator::<OsRng>(&device_secret, &someone_else).unwrap();
        let mut server = responder::<OsRng>(&server_secret).unwrap();
        let mut m1 = [0u8; MAX_FRAME];
        let n = write_handshake(&mut client, &hello(), &mut m1).unwrap();
        assert_eq!(read_handshake::<_, Hello>(&mut server, &m1[..n]), Err(LinkError::Handshake));
    }

    #[test]
    fn tampering_is_noticed() {
        let (device_secret, _) = key(1);
        let (server_secret, server_public) = key(2);
        let mut client = initiator::<OsRng>(&device_secret, &server_public).unwrap();
        let mut server = responder::<OsRng>(&server_secret).unwrap();
        let mut buf = [0u8; MAX_FRAME];
        let n = write_handshake(&mut client, &hello(), &mut buf).unwrap();
        read_handshake::<_, Hello>(&mut server, &buf[..n]).unwrap();
        let n = write_handshake(&mut server, &Welcome { protocol: VERSION }, &mut buf).unwrap();
        read_handshake::<_, Welcome>(&mut client, &buf[..n]).unwrap();
        let (mut client, _) = finish(client).unwrap();
        let (mut server, _) = finish(server).unwrap();
        let n = seal(&mut client, &FromDevice::Pong, &mut buf).unwrap();
        buf[n / 2] ^= 1;
        assert_eq!(open::<FromDevice>(&mut server, &buf[..n]), Err(LinkError::Crypto));
    }

    #[test]
    fn codes() {
        assert_eq!(normalize_code("7q2k-m9xd-4h6p").unwrap().as_str(), "7Q2KM9XD4H6P");
        assert_eq!(normalize_code(" 7Q2K M9XD 4H6P ").unwrap().as_str(), "7Q2KM9XD4H6P");
        assert_eq!(normalize_code("7Q2K-M9XD-4H60"), None, "0 isn't used");
        assert_eq!(normalize_code("7Q2K-M9XD"), None, "too short");
        assert_eq!(format_code("7Q2KM9XD4H6P").as_str(), "7Q2K-M9XD-4H6P");
        assert_eq!(
            CODE_ALPHABET.iter().collect::<std::collections::BTreeSet<_>>().len(),
            32,
            "no repeats"
        );
    }

    #[test]
    fn frames() {
        assert_eq!(frame_len(frame_header(300)), Ok(300));
        assert_eq!(frame_len(frame_header(MAX_FRAME + 1)), Err(LinkError::TooLarge));
    }

    /// `clatter` (ours) as the client, `snow` (the reference) as the server.
    #[test]
    fn clatter_client_snow_server() {
        let (device_secret, _) = key(1);
        let (server_secret, server_public) = key(2);
        let mut client = initiator::<OsRng>(&device_secret, &server_public).unwrap();
        let mut server = snow::Builder::new(NOISE.parse().unwrap())
            .local_private_key(&server_secret)
            .unwrap()
            .prologue(PROLOGUE)
            .unwrap()
            .build_responder()
            .unwrap();

        let (mut a, mut b) = (vec![0u8; MAX_FRAME], vec![0u8; MAX_FRAME]);
        let n = write_handshake(&mut client, &hello(), &mut a).unwrap();
        let p = server.read_message(&a[..n], &mut b).unwrap();
        assert_eq!(postcard::from_bytes::<Hello>(&b[..p]).unwrap(), hello());
        let payload = postcard::to_allocvec(&Welcome { protocol: VERSION }).unwrap();
        let n = server.write_message(&payload, &mut a).unwrap();
        read_handshake::<_, Welcome>(&mut client, &a[..n]).unwrap();

        let (mut client, _) = finish(client).unwrap();
        let mut server = server.into_transport_mode().unwrap();
        let n = seal(&mut client, &FromDevice::Pong, &mut a).unwrap();
        let p = server.read_message(&a[..n], &mut b).unwrap();
        assert_eq!(postcard::from_bytes::<FromDevice>(&b[..p]).unwrap(), FromDevice::Pong);
        let reply = postcard::to_allocvec(&ToDevice::Ping).unwrap();
        let n = server.write_message(&reply, &mut a).unwrap();
        assert_eq!(open::<ToDevice>(&mut client, &a[..n]).unwrap(), ToDevice::Ping);
    }

    /// `snow` as the client, `clatter` (ours) as the server.
    #[test]
    fn snow_client_clatter_server() {
        let (device_secret, device_public) = key(1);
        let (server_secret, server_public) = key(2);
        let mut client = snow::Builder::new(NOISE.parse().unwrap())
            .local_private_key(&device_secret)
            .unwrap()
            .remote_public_key(&server_public)
            .unwrap()
            .prologue(PROLOGUE)
            .unwrap()
            .build_initiator()
            .unwrap();
        let mut server = responder::<OsRng>(&server_secret).unwrap();

        let (mut a, mut b): (Vec<u8>, Vec<u8>) = (vec![0u8; MAX_FRAME], vec![0u8; MAX_FRAME]);
        let payload = postcard::to_allocvec(&hello()).unwrap();
        let n = client.write_message(&payload, &mut a).unwrap();
        assert_eq!(read_handshake::<_, Hello>(&mut server, &a[..n]).unwrap(), hello());
        let n = write_handshake(&mut server, &Welcome { protocol: VERSION }, &mut a).unwrap();
        client.read_message(&a[..n], &mut b).unwrap();

        let (mut server, seen) = finish(server).unwrap();
        assert_eq!(seen, device_public);
        let mut client = client.into_transport_mode().unwrap();
        let msg = postcard::to_allocvec(&FromDevice::Pong).unwrap();
        let n = client.write_message(&msg, &mut a).unwrap();
        assert_eq!(open::<FromDevice>(&mut server, &a[..n]).unwrap(), FromDevice::Pong);
    }
}
