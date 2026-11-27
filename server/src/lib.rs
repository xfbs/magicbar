//! The magicbar server: devices and CLIs connect over Noise (see
//! `magicbar_protocol::link`); the server passes CLI requests on to devices.
//!
//! - **Devices** stay connected. Requests for a device queue up and go out one at a
//!   time; the server pings every 30 s and drops a link that's been silent for 75 s
//! - **CLIs** send [`CliToServer::Forward`]. The server passes it on only if that CLI
//!   is logged in to that device, the request isn't USB-only, and the device is online
//! - **Logins**, two ways:
//!   - over USB: `magicbar usb login` hands the CLI's key to the device, and the device
//!     tells the server ([`FromDevice::AddLogin`])
//!   - with the device's **login code** (`magicbar login desk 7Q2K-M9XD-4H6P`): the
//!     server checks it (10 failed logins a minute per IPv4 address or IPv6 /64), then
//!     the device asks whoever is there (hold C to accept)
//!
//!   Kept in `logins.json`; unused for 30 days, they expire
//! - **Login codes**: 4 characters to find the device, 8 secret. Made by the server
//!   when a device has none (or asks for a new one). Only a keyed hash is kept
//!   (BLAKE2b, with a key derived from the server's secret): `codes.json` alone isn't
//!   enough to work codes out. A device not seen for 90 days loses its code
//! - **Limits per address** (an IPv4 address, or an IPv6 /64): 32 connections open at
//!   once, 5 new devices an hour (devices already known don't count), 10 failed
//!   logins a minute
//!
//! Files in the data directory: `server.key` (secret, made on first start),
//! `logins.json`, `codes.json`.

#[cfg(feature = "testing")]
pub mod testing;

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use blake2::Blake2bMac512;
use blake2::digest::{KeyInit, Mac};
use magicbar_protocol::link::{
    self, CODE_ALPHABET, CliToServer, FromDevice, Hello, LoginInfo, LoginResult, Refusal, Role,
    ServerToCli, ToDevice, Welcome,
};
use magicbar_protocol::{Hex, Name, Request, Response, VERSION, fingerprint, key_from_hex};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, interval, sleep_until, timeout};

/// How often the server pings a device.
pub const PING_EVERY: Duration = Duration::from_secs(30);
/// A device link silent for this long is dropped.
pub const SILENT_LIMIT: Duration = Duration::from_secs(75);
/// How long a device has to answer a forwarded request.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// Logins unused for this long expire.
pub const LOGIN_EXPIRY: Duration = Duration::from_secs(30 * 24 * 3600);
/// How long someone has to answer a login on the device (the device gives up at 120 s).
pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(125);
/// Failed logins (any reason) allowed per address per minute (IPv6: per /64).
pub const LOGIN_TRIES_PER_IP_PER_MINUTE: usize = 10;
/// Devices the server hasn't seen before, allowed per address per hour (IPv6: per /64).
pub const NEW_DEVICES_PER_IP_PER_HOUR: usize = 5;
/// Connections open at once per address (IPv6: per /64).
pub const CONNECTIONS_PER_IP: usize = 32;
/// A CLI connection with nothing to say for this long is closed.
pub const CLI_IDLE: Duration = Duration::from_secs(300);
/// A device not seen for this long loses its login code.
pub const DEVICE_EXPIRY: Duration = Duration::from_secs(90 * 24 * 3600);
/// `logins.json` is rewritten for a login's "last used" at most this often (seconds),
/// or when it's used from a new address.
const LAST_USED_SAVE_EVERY: u64 = 600;

type Key = [u8; 32];

/// A request waiting to go to a device, where its answer goes, and until when the
/// CLI waits for it.
struct Job {
    request: Request,
    reply: oneshot::Sender<Response>,
    until: Instant,
}

/// A login waiting for someone at the device to accept it.
struct Confirm {
    name: Name,
    reply: oneshot::Sender<bool>,
}

/// Where to send things for a connected device.
#[derive(Clone)]
struct DeviceHandle {
    jobs: mpsc::Sender<Job>,
    confirms: mpsc::Sender<Confirm>,
}

/// The server.
pub struct Server {
    secret: Key,
    public: Key,
    data: PathBuf,
    /// Connected devices: where to send their requests.
    devices: Mutex<HashMap<Key, DeviceHandle>>,
    logins: Mutex<Logins>,
    codes: Mutex<Codes>,
    /// Recent failed logins, per address (IPv6: per /64, see [`ip_bucket`]).
    failed_by_ip: Mutex<HashMap<IpAddr, Vec<Instant>>>,
    /// New devices admitted lately, per address: when, and which.
    new_devices_by_ip: Mutex<HashMap<IpAddr, Vec<(Instant, Key)>>>,
    /// Open connections, per address.
    connections_by_ip: Mutex<HashMap<IpAddr, usize>>,
    /// Key for hashing login codes, derived from `secret`.
    code_key: [u8; 64],
    /// How long a CLI waits for a device's answer ([`ANSWER_TIMEOUT`]).
    answer_timeout: Duration,
}

impl Server {
    /// Open (or create) the server's data in `data`.
    pub fn open(data: &Path) -> Result<Self> {
        std::fs::create_dir_all(data).with_context(|| format!("creating {}", data.display()))?;
        let secret = load_or_make_key(&data.join("server.key"))?;
        let public =
            x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(secret)).to_bytes();
        let logins = Logins::load(&data.join("logins.json"))?;
        let codes = Codes::load(&data.join("codes.json"))?;
        Ok(Self {
            secret,
            public,
            data: data.to_path_buf(),
            devices: Mutex::default(),
            logins: Mutex::new(logins),
            codes: Mutex::new(codes),
            failed_by_ip: Mutex::default(),
            new_devices_by_ip: Mutex::default(),
            connections_by_ip: Mutex::default(),
            code_key: derive_code_key(&secret),
            answer_timeout: ANSWER_TIMEOUT,
        })
    }

    /// Wait this long for devices' answers instead (for tests).
    #[cfg(feature = "testing")]
    pub fn with_answer_timeout(mut self, timeout: Duration) -> Self {
        self.answer_timeout = timeout;
        self
    }

    /// The public key devices and CLIs need to connect.
    pub fn public_key(&self) -> Key {
        self.public
    }

    /// Whether a device is connected.
    pub fn is_online(&self, device: &Key) -> bool {
        self.devices.lock().unwrap().contains_key(device)
    }

    /// Accept connections forever.
    pub async fn serve(self: Arc<Self>, listener: TcpListener) -> Result<()> {
        // Once a day (and now), forget devices gone for good.
        let pruner = self.clone();
        tokio::spawn(async move {
            let mut daily = interval(Duration::from_secs(24 * 3600));
            loop {
                daily.tick().await;
                match pruner.prune(now()) {
                    Ok(0) => {}
                    Ok(n) => log(&format!("forgot {n} device(s) not seen for 90 days")),
                    Err(e) => log(&format!("pruning: {e:#}")),
                }
            }
        });
        loop {
            let (stream, addr) = listener.accept().await?;
            let Some(slot) = Slot::take(&self, addr.ip()) else {
                log(&format!("{addr}: too many connections from there"));
                continue; // dropping the stream closes it
            };
            let server = self.clone();
            tokio::spawn(async move {
                let _slot = slot; // given back when the connection ends
                if let Err(e) = server.handle(stream, addr).await {
                    log(&format!("{addr}: {e:#}"));
                }
            });
        }
    }

    async fn handle(self: Arc<Self>, mut stream: TcpStream, addr: SocketAddr) -> Result<()> {
        stream.set_nodelay(true)?;
        let first = timeout(Duration::from_secs(10), read_frame(&mut stream))
            .await
            .context("no handshake")??;
        let mut hs = link::responder::<OsRng>(&self.secret).map_err(link_err)?;
        let hello: Hello = link::read_handshake(&mut hs, &first).map_err(link_err)?;
        let mut buf = [0u8; link::MAX_FRAME];
        let n = link::write_handshake(&mut hs, &Welcome { protocol: VERSION }, &mut buf)
            .map_err(link_err)?;
        write_frame(&mut stream, &buf[..n]).await?;
        if hello.protocol != VERSION {
            bail!("speaks protocol {}, we speak {VERSION}", hello.protocol);
        }
        let (transport, peer) = link::finish(hs).map_err(link_err)?;
        match hello.role {
            Role::Device => self.device(stream, addr, transport, peer).await,
            Role::Cli => self.cli(stream, addr, transport, peer).await,
        }
    }

    /// A device's link, until it drops.
    async fn device(
        &self,
        stream: TcpStream,
        addr: SocketAddr,
        mut link: link::Transport,
        device: Key,
    ) -> Result<()> {
        let fp = fingerprint(&device);
        let known = self.codes.lock().unwrap().knows(&device);
        if !known && !self.admit_new_device(addr.ip(), &device) {
            bail!("device {fp}: too many new devices from there lately");
        }
        let (jobs_tx, mut jobs) = mpsc::channel::<Job>(8);
        let (confirms_tx, mut confirms) = mpsc::channel::<Confirm>(4);
        let handle = DeviceHandle { jobs: jobs_tx.clone(), confirms: confirms_tx };
        self.devices.lock().unwrap().insert(device, handle);
        log(&format!("device {fp} connected from {addr}"));

        // Frames are read on their own task, so waiting for one can be cancelled
        // without losing half of it.
        let (mut rd, mut wr) = stream.into_split();
        let (frames_tx, mut frames) = mpsc::channel::<Vec<u8>>(8);
        let reader = tokio::spawn(async move {
            while let Ok(frame) = read_frame(&mut rd).await {
                if frames_tx.send(frame).await.is_err() {
                    break;
                }
            }
        });

        let result: Result<()> = async {
            // The request the device is working on: its id, where the answer goes, and
            // when to stop waiting for it.
            let mut pending: Option<(u32, oneshot::Sender<Response>, Instant)> = None;
            let mut asking: HashMap<u32, oneshot::Sender<bool>> = HashMap::new();
            let mut next_id = 1u32;
            let mut last_heard = Instant::now();
            let mut ping = interval(PING_EVERY);
            let mut buf = [0u8; link::MAX_FRAME];
            loop {
                // Far in the future when nothing is pending (the branch is off then).
                let give_up = pending.as_ref().map_or(Instant::now() + SILENT_LIMIT, |p| p.2);
                tokio::select! {
                    frame = frames.recv() => {
                        let Some(frame) = frame else { bail!("disconnected") };
                        last_heard = Instant::now();
                        match link::open::<FromDevice>(&mut link, &frame).map_err(link_err)? {
                            FromDevice::Response { id, response } => match pending.take() {
                                Some((want, reply, _)) if want == id => { let _ = reply.send(response); }
                                other => pending = other, // stale answer: ignore
                            },
                            FromDevice::Pong => {}
                            FromDevice::AddLogin { cli_key, name } => {
                                log(&format!("device {fp}: login for CLI {} ({name})", fingerprint(&cli_key)));
                                let mut logins = self.logins.lock().unwrap();
                                logins.add(&device, &cli_key, &name, now());
                                logins.save(&self.data.join("logins.json"))?;
                            }
                            FromDevice::Ready { has_code } => {
                                let known = {
                                    let mut codes = self.codes.lock().unwrap();
                                    if codes.seen(&device, now()) {
                                        codes.save(&self.data.join("codes.json"))?;
                                    }
                                    codes.has(&device)
                                };
                                if !has_code || !known {
                                    let code = self.new_code(&device)?;
                                    let n = link::seal(&mut link, &ToDevice::SetCode { code }, &mut buf).map_err(link_err)?;
                                    write_frame(&mut wr, &buf[..n]).await?;
                                }
                            }
                            FromDevice::NewCode => {
                                log(&format!("device {fp}: new login code"));
                                let code = self.new_code(&device)?;
                                let n = link::seal(&mut link, &ToDevice::SetCode { code }, &mut buf).map_err(link_err)?;
                                write_frame(&mut wr, &buf[..n]).await?;
                            }
                            FromDevice::LogoutAll => {
                                log(&format!("device {fp}: everyone logged out"));
                                let mut logins = self.logins.lock().unwrap();
                                logins.devices.remove(&hex(&device));
                                logins.save(&self.data.join("logins.json"))?;
                            }
                            FromDevice::LoginAnswer { id, accepted } => {
                                if let Some(reply) = asking.remove(&id) {
                                    let _ = reply.send(accepted);
                                }
                            }
                        }
                    }
                    job = jobs.recv(), if pending.is_none() => {
                        let Some(job) = job else { bail!("shutting down") };
                        // The CLI stopped waiting, or soon will: don't do it late.
                        if job.reply.is_closed() || job.until.saturating_duration_since(Instant::now()) < self.answer_timeout / 10 {
                            continue;
                        }
                        let id = next_id;
                        next_id = next_id.wrapping_add(1);
                        let n = link::seal(&mut link, &ToDevice::Request { id, request: job.request }, &mut buf).map_err(link_err)?;
                        write_frame(&mut wr, &buf[..n]).await?;
                        // A little past the CLI's deadline, so it hears "timeout" (not "offline").
                        pending = Some((id, job.reply, job.until + self.answer_timeout / 10));
                    }
                    _ = sleep_until(give_up), if pending.is_some() => {
                        // No answer in time (the CLI has been told): let the next one go.
                        pending = None;
                    }
                    confirm = confirms.recv() => {
                        let Some(confirm) = confirm else { bail!("shutting down") };
                        let id = next_id;
                        next_id = next_id.wrapping_add(1);
                        let n = link::seal(&mut link, &ToDevice::ConfirmLogin { id, name: confirm.name }, &mut buf).map_err(link_err)?;
                        write_frame(&mut wr, &buf[..n]).await?;
                        asking.insert(id, confirm.reply);
                    }
                    _ = ping.tick() => {
                        asking.retain(|_, reply| !reply.is_closed()); // given up on by the CLI
                        if last_heard.elapsed() > SILENT_LIMIT {
                            bail!("silent for {} s", last_heard.elapsed().as_secs());
                        }
                        let n = link::seal(&mut link, &ToDevice::Ping, &mut buf).map_err(link_err)?;
                        write_frame(&mut wr, &buf[..n]).await?;
                    }
                }
            }
        }
        .await;

        reader.abort();
        // Forget it, unless a newer connection from the same device replaced this one.
        let mut devices = self.devices.lock().unwrap();
        if devices.get(&device).is_some_and(|h| h.jobs.same_channel(&jobs_tx)) {
            devices.remove(&device);
        }
        log(&format!(
            "device {fp} gone: {}",
            result.as_ref().err().map_or("closed".to_string(), |e| format!("{e:#}"))
        ));
        Ok(())
    }

    /// A CLI's link: requests in, answers out, one at a time.
    async fn cli(
        &self,
        mut stream: TcpStream,
        addr: SocketAddr,
        mut link: link::Transport,
        cli: Key,
    ) -> Result<()> {
        let mut buf = [0u8; link::MAX_FRAME];
        loop {
            let frame = match timeout(CLI_IDLE, read_frame(&mut stream)).await {
                Ok(Ok(frame)) => frame,
                Ok(Err(_)) => return Ok(()), // gone
                Err(_) => bail!("idle for {} s", CLI_IDLE.as_secs()),
            };
            let answer = match link::open::<CliToServer>(&mut link, &frame).map_err(link_err)? {
                CliToServer::Ping => ServerToCli::Pong,
                CliToServer::Forward { id, device, request } => {
                    match self.forward(&cli, addr, &device, request).await {
                        Ok(response) => ServerToCli::Response { id, response },
                        Err(why) => ServerToCli::Refused { id, why },
                    }
                }
                CliToServer::Login { id, code, name } => ServerToCli::LoginResult {
                    id,
                    result: self.login(&cli, addr, &code, name).await,
                },
                CliToServer::ListLogins { id, device, index } => {
                    let mut logins = self.logins.lock().unwrap();
                    if !logins.allowed(&device, &cli, now()) {
                        ServerToCli::Refused { id, why: Refusal::NotLoggedIn }
                    } else {
                        let entry = logins
                            .devices
                            .get(&hex(&device))
                            .and_then(|l| l.get(usize::from(index)))
                            .map(Login::info);
                        ServerToCli::LoginEntry { id, entry }
                    }
                }
                CliToServer::Revoke { id, device, cli_key } => {
                    let mut logins = self.logins.lock().unwrap();
                    if !logins.allowed(&device, &cli, now()) {
                        ServerToCli::Refused { id, why: Refusal::NotLoggedIn }
                    } else {
                        if let Some(list) = logins.devices.get_mut(&hex(&device)) {
                            list.retain(|l| l.cli_key != hex(&cli_key));
                        }
                        logins
                            .save(&self.data.join("logins.json"))
                            .map_err(|e| anyhow!("{e:#}"))?;
                        ServerToCli::Done { id }
                    }
                }
            };
            let n = link::seal(&mut link, &answer, &mut buf).map_err(link_err)?;
            write_frame(&mut stream, &buf[..n]).await?;
        }
    }

    /// Pass `request` from `cli` to `device`, if allowed.
    async fn forward(
        &self,
        cli: &Key,
        addr: SocketAddr,
        device: &Key,
        request: Request,
    ) -> Result<Response, Refusal> {
        if !self.logins.lock().unwrap().allowed(device, cli, now()) {
            return Err(Refusal::NotLoggedIn);
        }
        if request.usb_only() {
            return Err(Refusal::UsbOnly);
        }
        let jobs = self
            .devices
            .lock()
            .unwrap()
            .get(device)
            .map(|h| h.jobs.clone())
            .ok_or(Refusal::Offline)?;
        let (reply, answer) = oneshot::channel();
        // Waiting in the queue counts too: if the time runs out, the job is dropped
        // unsent (see `device`).
        let until = Instant::now() + self.answer_timeout;
        let response = timeout(self.answer_timeout, async {
            jobs.send(Job { request, reply, until }).await.map_err(|_| Refusal::Offline)?;
            answer.await.map_err(|_| Refusal::Offline)
        })
        .await
        .map_err(|_| Refusal::Timeout)??;
        let mut logins = self.logins.lock().unwrap();
        if logins.used(device, cli, now(), &addr.ip().to_string()) {
            let _ = logins.save(&self.data.join("logins.json"));
        }
        Ok(response)
    }
}

impl Server {
    /// Make a new login code for `device`, keep its hash, and return it formatted.
    fn new_code(&self, device: &Key) -> Result<link::Code> {
        let mut codes = self.codes.lock().unwrap();
        let chars = loop {
            let chars = random_code()?;
            if !codes.id_taken(&chars[..4], device) {
                break chars; // the first 4 must find exactly one device
            }
        };
        let mac = Hex(&code_mac(&self.code_key, device, &chars)).to_string();
        let record = CodeRecord { id: chars[..4].to_string(), mac, last_seen: now() };
        codes.by_device.insert(hex(device), record);
        codes.save(&self.data.join("codes.json"))?;
        Ok(link::format_code(&chars))
    }

    /// Forget the codes of devices not seen for [`DEVICE_EXPIRY`] (at `now`, Unix
    /// seconds). Returns how many.
    pub fn prune(&self, now: u64) -> Result<usize> {
        let mut codes = self.codes.lock().unwrap();
        let before = codes.by_device.len();
        codes.by_device.retain(|_, c| now.saturating_sub(c.last_seen) < DEVICE_EXPIRY.as_secs());
        let gone = before - codes.by_device.len();
        if gone > 0 {
            codes.save(&self.data.join("codes.json"))?;
        }
        Ok(gone)
    }

    /// Whether a device never seen before may connect from `ip`. The same one trying
    /// again doesn't count twice.
    fn admit_new_device(&self, ip: IpAddr, device: &Key) -> bool {
        let mut admitted = self.new_devices_by_ip.lock().unwrap();
        let recent = admitted.entry(ip_bucket(ip)).or_default();
        recent.retain(|(t, _)| t.elapsed() < Duration::from_secs(3600));
        if recent.iter().any(|(_, d)| d == device) {
            return true;
        }
        if recent.len() >= NEW_DEVICES_PER_IP_PER_HOUR {
            return false;
        }
        recent.push((Instant::now(), *device));
        true
    }

    /// Whether `ip` has failed to log in too often lately.
    fn ip_blocked(&self, ip: IpAddr) -> bool {
        let ip = ip_bucket(ip);
        let mut failed = self.failed_by_ip.lock().unwrap();
        let recent = failed.entry(ip).or_default();
        recent.retain(|t| t.elapsed() < Duration::from_secs(60));
        let blocked = recent.len() >= LOGIN_TRIES_PER_IP_PER_MINUTE;
        if recent.is_empty() {
            failed.remove(&ip); // don't keep every address ever seen
        }
        blocked
    }

    fn failed(&self, ip: IpAddr) {
        self.failed_by_ip.lock().unwrap().entry(ip_bucket(ip)).or_default().push(Instant::now());
    }

    /// A login with a code: check it, ask on the device, remember the login if yes.
    async fn login(&self, cli: &Key, addr: SocketAddr, typed: &str, name: Name) -> LoginResult {
        if self.ip_blocked(addr.ip()) {
            return LoginResult::TooManyTries;
        }
        let Some(code) = link::normalize_code(typed) else {
            self.failed(addr.ip());
            return LoginResult::WrongCode;
        };
        let found = self.codes.lock().unwrap().find(&code[..4]);
        let Some((device, hash)) = found else {
            self.failed(addr.ip());
            return LoginResult::WrongCode;
        };

        let right = code_mac_matches(&self.code_key, &device, &code, &hash);
        if !right {
            self.failed(addr.ip());
            log(&format!("{addr}: wrong login code for device {}", fingerprint(&device)));
            return LoginResult::WrongCode;
        }

        let Some(confirms) = self.devices.lock().unwrap().get(&device).map(|h| h.confirms.clone())
        else {
            return LoginResult::Offline;
        };
        let (reply, answer) = oneshot::channel();
        log(&format!(
            "{addr}: right code for device {}; asking on the device",
            fingerprint(&device)
        ));
        if confirms.send(Confirm { name: name.clone(), reply }).await.is_err() {
            return LoginResult::Offline;
        }
        match timeout(CONFIRM_TIMEOUT, answer).await {
            Ok(Ok(true)) => {
                let mut logins = self.logins.lock().unwrap();
                logins.add(&device, cli, &name, now());
                logins.used(&device, cli, now(), &addr.ip().to_string());
                let _ = logins.save(&self.data.join("logins.json"));
                log(&format!(
                    "device {}: login for CLI {} ({name}) accepted",
                    fingerprint(&device),
                    fingerprint(cli)
                ));
                LoginResult::Accepted { device }
            }
            Ok(Ok(false)) => LoginResult::Declined,
            Ok(Err(_)) => LoginResult::Offline,
            Err(_) => LoginResult::NoAnswer,
        }
    }
}

/// 12 random code characters.
fn random_code() -> Result<String> {
    let mut bytes = [0u8; link::CODE_LEN];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("no randomness: {e}"))?;
    // 32 characters: 5 bits each, so every character is equally likely.
    Ok(bytes.iter().map(|b| char::from(CODE_ALPHABET[usize::from(b & 31)])).collect())
}

/// One of an address's [`CONNECTIONS_PER_IP`] connections, given back when dropped.
struct Slot {
    server: Arc<Server>,
    ip: IpAddr,
}

impl Slot {
    /// A connection slot for `ip`, if it has any left.
    fn take(server: &Arc<Server>, ip: IpAddr) -> Option<Self> {
        let ip = ip_bucket(ip);
        let mut open = server.connections_by_ip.lock().unwrap();
        let count = open.entry(ip).or_default();
        if *count >= CONNECTIONS_PER_IP {
            return None;
        }
        *count += 1;
        Some(Self { server: server.clone(), ip })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut open = self.server.connections_by_ip.lock().unwrap();
        if let Some(count) = open.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                open.remove(&self.ip);
            }
        }
    }
}

/// The key for hashing login codes: from the server's secret, for this use only.
fn derive_code_key(secret: &Key) -> [u8; 64] {
    let mut mac = <Blake2bMac512 as KeyInit>::new_from_slice(secret).expect("32-byte key fits");
    mac.update(b"magicbar login codes 1");
    mac.finalize().into_bytes().into()
}

/// A login code's keyed hash. The device's key goes in too, so the same code for two
/// devices hashes differently.
fn code_mac(key: &[u8; 64], device: &Key, chars: &str) -> [u8; 64] {
    let mut mac = <Blake2bMac512 as KeyInit>::new_from_slice(key).expect("64-byte key fits");
    mac.update(device);
    mac.update(chars.as_bytes());
    mac.finalize().into_bytes().into()
}

/// Whether `chars` is the code whose hash is `expected` (hex), in constant time.
fn code_mac_matches(key: &[u8; 64], device: &Key, chars: &str, expected: &str) -> bool {
    let Some(expected) = (0..64)
        .map(|i| expected.get(2 * i..2 * i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
        .collect::<Option<Vec<u8>>>()
    else {
        return false;
    };
    let mut mac = <Blake2bMac512 as KeyInit>::new_from_slice(key).expect("64-byte key fits");
    mac.update(device);
    mac.update(chars.as_bytes());
    mac.verify_slice(&expected).is_ok()
}

/// Rate limits apply per IPv4 address, and per /64 for IPv6 (one machine usually has
/// a whole /64 to pick addresses from).
fn ip_bucket(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6((u128::from(v6) & !((1u128 << 64) - 1)).into()),
        },
        v4 => v4,
    }
}

/// A device's login code, as kept: how to find it, and its keyed hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeRecord {
    /// The first 4 characters (not secret).
    pub id: String,
    /// Keyed BLAKE2b of the device's key and all 12 characters, hex. Empty (e.g. from
    /// an older server): no usable code, a new one is made.
    #[serde(default)]
    pub mac: String,
    /// When the device last connected (Unix seconds).
    #[serde(default)]
    pub last_seen: u64,
}

/// Login codes by device (public key, hex).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Codes {
    /// Device key → its code.
    pub by_device: BTreeMap<String, CodeRecord>,
}

impl Codes {
    fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    fn save(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("json.new");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Whether the server has seen `device` before.
    fn knows(&self, device: &Key) -> bool {
        self.by_device.contains_key(&hex(device))
    }

    /// Whether `device` has a usable code.
    fn has(&self, device: &Key) -> bool {
        self.by_device.get(&hex(device)).is_some_and(|c| !c.mac.is_empty())
    }

    /// Note that `device` is connected now.
    fn seen(&mut self, device: &Key, now: u64) -> bool {
        match self.by_device.get_mut(&hex(device)) {
            Some(c) => {
                c.last_seen = now;
                true
            }
            None => false,
        }
    }

    /// Whether another device's code starts with `id`.
    fn id_taken(&self, id: &str, device: &Key) -> bool {
        let device = hex(device);
        self.by_device.iter().any(|(d, c)| c.id == id && *d != device)
    }

    /// The device whose code starts with `id`, and the code's hash.
    fn find(&self, id: &str) -> Option<(Key, String)> {
        let (device, record) = self.by_device.iter().find(|(_, r)| r.id == id)?;
        Some((key_from_hex(device)?, record.mac.clone()))
    }
}

/// One CLI allowed to use one device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    /// The CLI's public key, hex.
    pub cli_key: String,
    /// Its name, as given when logging in.
    pub name: String,
    /// When (Unix seconds).
    pub added: u64,
    /// Last forwarded request (Unix seconds).
    pub last_used: Option<u64>,
    /// Where that came from.
    pub last_ip: Option<String>,
}

/// Logins by device (public key, hex).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Logins {
    /// Device key → its logins.
    pub devices: BTreeMap<String, Vec<Login>>,
}

impl Login {
    fn info(&self) -> LoginInfo {
        let cli_key = key_from_hex(&self.cli_key).unwrap_or_default();
        LoginInfo {
            cli_key,
            name: Name::try_from(self.name.chars().take(16).collect::<String>().as_str())
                .unwrap_or_default(),
            added: self.added,
            last_used: self.last_used,
            last_ip: heapless::String::try_from(self.last_ip.as_deref().unwrap_or(""))
                .unwrap_or_default(),
        }
    }
}

impl Logins {
    fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    fn save(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("json.new");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)?; // all or nothing
        Ok(())
    }

    /// Add (or renew) a login.
    pub fn add(&mut self, device: &Key, cli: &Key, name: &str, now: u64) {
        let list = self.devices.entry(hex(device)).or_default();
        list.retain(|l| l.cli_key != hex(cli));
        list.push(Login {
            cli_key: hex(cli),
            name: name.to_string(),
            added: now,
            last_used: None,
            last_ip: None,
        });
    }

    /// Whether `cli` may use `device` now. Drops logins that have expired.
    pub fn allowed(&mut self, device: &Key, cli: &Key, now: u64) -> bool {
        let Some(list) = self.devices.get_mut(&hex(device)) else { return false };
        list.retain(|l| {
            now.saturating_sub(l.last_used.unwrap_or(l.added)) < LOGIN_EXPIRY.as_secs()
        });
        list.iter().any(|l| l.cli_key == hex(cli))
    }

    /// Note that `cli` used `device` from `ip`. Whether it's worth saving: the first
    /// use in a while, or from a new address.
    fn used(&mut self, device: &Key, cli: &Key, now: u64, ip: &str) -> bool {
        let Some(login) = self
            .devices
            .get_mut(&hex(device))
            .and_then(|l| l.iter_mut().find(|l| l.cli_key == hex(cli)))
        else {
            return false;
        };
        let worth_saving = login.last_ip.as_deref() != Some(ip)
            || login.last_used.is_none_or(|t| now.saturating_sub(t) >= LAST_USED_SAVE_EVERY);
        login.last_used = Some(now);
        login.last_ip = Some(ip.to_string());
        worth_saving
    }
}

/// Read a frame: 2-byte length, then the bytes.
pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Vec<u8>> {
    let mut header = [0u8; 2];
    r.read_exact(&mut header).await?;
    let mut frame = vec![0u8; link::frame_len(header).map_err(link_err)?];
    r.read_exact(&mut frame).await?;
    Ok(frame)
}

/// Write a frame.
pub async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, bytes: &[u8]) -> Result<()> {
    w.write_all(&link::frame_header(bytes.len())).await?;
    w.write_all(bytes).await?;
    Ok(())
}

fn load_or_make_key(path: &Path) -> Result<Key> {
    match std::fs::read(path) {
        Ok(bytes) => {
            bytes.try_into().map_err(|_| anyhow!("{} isn't a 32-byte key", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut key = [0u8; 32];
            getrandom::fill(&mut key).map_err(|e| anyhow!("no randomness: {e}"))?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            use std::io::Write;
            options.open(path)?.write_all(&key)?;
            Ok(key)
        }
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn link_err(e: link::LinkError) -> anyhow::Error {
    anyhow!("link: {e:?}")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Bytes as lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    Hex(bytes).to_string()
}

fn log(line: &str) {
    eprintln!("[{}] {line}", now());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins_expire_after_30_days_unused() {
        let (device, cli) = ([1u8; 32], [2u8; 32]);
        let mut logins = Logins::default();
        assert!(!logins.allowed(&device, &cli, 0));
        logins.add(&device, &cli, "laptop", 1000);
        assert!(logins.allowed(&device, &cli, 1000));
        assert!(!logins.allowed(&device, &[3u8; 32], 1000), "another CLI");
        assert!(!logins.allowed(&[9u8; 32], &cli, 1000), "another device");
        logins.used(&device, &cli, 2000, "203.0.113.7");
        assert!(logins.allowed(&device, &cli, 2000 + LOGIN_EXPIRY.as_secs() - 1));
        assert!(!logins.allowed(&device, &cli, 2000 + LOGIN_EXPIRY.as_secs()), "expired");
        assert!(logins.devices[&hex(&device)].is_empty(), "and removed");
    }

    #[test]
    fn ipv6_limits_per_64() {
        let a: IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: IpAddr = "2001:db8:1:2:bbbb::9".parse().unwrap();
        let other: IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(ip_bucket(a), ip_bucket(b), "same /64");
        assert_ne!(ip_bucket(a), ip_bucket(other));
        let v4: IpAddr = "203.0.113.7".parse().unwrap();
        assert_eq!(ip_bucket(v4), v4);
        let mapped: IpAddr = "::ffff:203.0.113.7".parse().unwrap();
        assert_eq!(ip_bucket(mapped), v4, "IPv4 written as IPv6");
    }

    #[test]
    fn code_hashes_need_the_server_key() {
        let (device, other_device) = ([1u8; 32], [2u8; 32]);
        let key = derive_code_key(&[7u8; 32]);
        let mac = Hex(&code_mac(&key, &device, "7Q2KM9XD4H6P")).to_string();
        assert!(code_mac_matches(&key, &device, "7Q2KM9XD4H6P", &mac));
        assert!(!code_mac_matches(&key, &device, "7Q2KM9XD4H6Q", &mac), "another code");
        assert!(!code_mac_matches(&key, &other_device, "7Q2KM9XD4H6P", &mac), "another device");
        let other_server = derive_code_key(&[8u8; 32]);
        assert!(!code_mac_matches(&other_server, &device, "7Q2KM9XD4H6P", &mac));
        assert!(!code_mac_matches(&key, &device, "7Q2KM9XD4H6P", "nonsense"));
    }

    #[test]
    fn devices_gone_for_90_days_lose_their_code() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::open(dir.path()).unwrap();
        let (old, recent) = ([1u8; 32], [2u8; 32]);
        server.new_code(&old).unwrap();
        server.new_code(&recent).unwrap();
        let start = now();
        server.codes.lock().unwrap().seen(&old, start);
        server.codes.lock().unwrap().seen(&recent, start + 80 * 24 * 3600);
        assert_eq!(server.prune(start + DEVICE_EXPIRY.as_secs() - 1).unwrap(), 0);
        assert_eq!(server.prune(start + DEVICE_EXPIRY.as_secs()).unwrap(), 1);
        let codes = server.codes.lock().unwrap();
        assert!(!codes.has(&old) && codes.has(&recent));
        drop(codes);
        // And saved that way.
        let saved = Codes::load(&dir.path().join("codes.json")).unwrap();
        assert_eq!(saved.by_device.len(), 1);
    }

    #[test]
    fn key_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let a = Server::open(dir.path()).unwrap().public_key();
        let b = Server::open(dir.path()).unwrap().public_key();
        assert_eq!(a, b);
    }
}
