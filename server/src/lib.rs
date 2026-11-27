//! The magicbar server: devices and CLIs connect over Noise (see
//! `magicbar_protocol::link`); the server passes CLI requests on to devices.
//!
//! - **Devices** stay connected. Requests for a device queue up and go out one at a
//!   time; the server pings every 30 s and drops a link that's been silent for 75 s
//! - **CLIs** send [`CliToServer::Forward`]. The server passes it on only if that CLI
//!   is logged in to that device, the request isn't USB-only, and the device is online
//! - **Logins** come from devices: `magicbar usb login` hands the CLI's key to the
//!   device over USB, and the device tells the server ([`FromDevice::AddLogin`]). Kept
//!   in `logins.json`; unused for 30 days, they expire
//!
//! Files in the data directory: `server.key` (secret, made on first start),
//! `logins.json`.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use magicbar_protocol::link::{self, CliToServer, FromDevice, Hello, Refusal, Role, ServerToCli, ToDevice, Welcome};
use magicbar_protocol::{Request, Response, VERSION, fingerprint};
use rand_core::OsRng;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, interval, timeout};

/// How often the server pings a device.
pub const PING_EVERY: Duration = Duration::from_secs(30);
/// A device link silent for this long is dropped.
pub const SILENT_LIMIT: Duration = Duration::from_secs(75);
/// How long a device has to answer a forwarded request.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// Logins unused for this long expire.
pub const LOGIN_EXPIRY: Duration = Duration::from_secs(30 * 24 * 3600);

type Key = [u8; 32];

/// A request waiting to go to a device, and where its answer goes.
struct Job {
    request: Request,
    reply: oneshot::Sender<Response>,
}

/// The server.
pub struct Server {
    secret: Key,
    public: Key,
    data: PathBuf,
    /// Connected devices: where to send their requests.
    devices: Mutex<HashMap<Key, mpsc::Sender<Job>>>,
    logins: Mutex<Logins>,
}

impl Server {
    /// Open (or create) the server's data in `data`.
    pub fn open(data: &Path) -> Result<Self> {
        std::fs::create_dir_all(data).with_context(|| format!("creating {}", data.display()))?;
        let secret = load_or_make_key(&data.join("server.key"))?;
        let public = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(secret)).to_bytes();
        let logins = Logins::load(&data.join("logins.json"))?;
        Ok(Self { secret, public, data: data.to_path_buf(), devices: Mutex::default(), logins: Mutex::new(logins) })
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
        loop {
            let (stream, addr) = listener.accept().await?;
            let server = self.clone();
            tokio::spawn(async move {
                if let Err(e) = server.handle(stream, addr).await {
                    log(&format!("{addr}: {e:#}"));
                }
            });
        }
    }

    async fn handle(self: Arc<Self>, mut stream: TcpStream, addr: SocketAddr) -> Result<()> {
        stream.set_nodelay(true)?;
        let first = timeout(Duration::from_secs(10), read_frame(&mut stream)).await.context("no handshake")??;
        let mut hs = link::responder::<OsRng>(&self.secret).map_err(link_err)?;
        let hello: Hello = link::read_handshake(&mut hs, &first).map_err(link_err)?;
        let mut buf = [0u8; link::MAX_FRAME];
        let n = link::write_handshake(&mut hs, &Welcome { protocol: VERSION }, &mut buf).map_err(link_err)?;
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
    async fn device(&self, stream: TcpStream, addr: SocketAddr, mut link: link::Transport, device: Key) -> Result<()> {
        let fp = fingerprint(&device);
        let (jobs_tx, mut jobs) = mpsc::channel::<Job>(8);
        self.devices.lock().unwrap().insert(device, jobs_tx.clone());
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
            let mut pending: Option<(u32, oneshot::Sender<Response>, Instant)> = None;
            let mut next_id = 1u32;
            let mut last_heard = Instant::now();
            let mut ping = interval(PING_EVERY);
            let mut buf = [0u8; link::MAX_FRAME];
            loop {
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
                        }
                    }
                    job = jobs.recv(), if pending.is_none() => {
                        let Some(job) = job else { bail!("shutting down") };
                        let id = next_id;
                        next_id = next_id.wrapping_add(1);
                        let n = link::seal(&mut link, &ToDevice::Request { id, request: job.request }, &mut buf).map_err(link_err)?;
                        write_frame(&mut wr, &buf[..n]).await?;
                        pending = Some((id, job.reply, Instant::now()));
                    }
                    _ = ping.tick() => {
                        if last_heard.elapsed() > SILENT_LIMIT {
                            bail!("silent for {} s", last_heard.elapsed().as_secs());
                        }
                        // A request nobody answered blocks the queue: give up on it.
                        if pending.as_ref().is_some_and(|(_, _, sent)| sent.elapsed() > 2 * ANSWER_TIMEOUT) {
                            pending = None;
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
        if devices.get(&device).is_some_and(|tx| tx.same_channel(&jobs_tx)) {
            devices.remove(&device);
        }
        log(&format!("device {fp} gone: {}", result.as_ref().err().map_or("closed".to_string(), |e| format!("{e:#}"))));
        Ok(())
    }

    /// A CLI's link: requests in, answers out, one at a time.
    async fn cli(&self, mut stream: TcpStream, addr: SocketAddr, mut link: link::Transport, cli: Key) -> Result<()> {
        let mut buf = [0u8; link::MAX_FRAME];
        loop {
            let Ok(frame) = read_frame(&mut stream).await else { return Ok(()) };
            let answer = match link::open::<CliToServer>(&mut link, &frame).map_err(link_err)? {
                CliToServer::Ping => ServerToCli::Pong,
                CliToServer::Forward { id, device, request } => match self.forward(&cli, addr, &device, request).await {
                    Ok(response) => ServerToCli::Response { id, response },
                    Err(why) => ServerToCli::Refused { id, why },
                },
            };
            let n = link::seal(&mut link, &answer, &mut buf).map_err(link_err)?;
            write_frame(&mut stream, &buf[..n]).await?;
        }
    }

    /// Pass `request` from `cli` to `device`, if allowed.
    async fn forward(&self, cli: &Key, addr: SocketAddr, device: &Key, request: Request) -> Result<Response, Refusal> {
        if !self.logins.lock().unwrap().allowed(device, cli, now()) {
            return Err(Refusal::NotLoggedIn);
        }
        if request.usb_only() {
            return Err(Refusal::UsbOnly);
        }
        let jobs = self.devices.lock().unwrap().get(device).cloned().ok_or(Refusal::Offline)?;
        let (reply, answer) = oneshot::channel();
        jobs.send(Job { request, reply }).await.map_err(|_| Refusal::Offline)?;
        let response = match timeout(ANSWER_TIMEOUT, answer).await {
            Ok(Ok(response)) => response,
            Ok(Err(_)) => return Err(Refusal::Offline),
            Err(_) => return Err(Refusal::Timeout),
        };
        let mut logins = self.logins.lock().unwrap();
        logins.used(device, cli, now(), &addr.ip().to_string());
        let _ = logins.save(&self.data.join("logins.json"));
        Ok(response)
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

impl Logins {
    fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).with_context(|| format!("reading {}", path.display())),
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
        list.push(Login { cli_key: hex(cli), name: name.to_string(), added: now, last_used: None, last_ip: None });
    }

    /// Whether `cli` may use `device` now. Drops logins that have expired.
    pub fn allowed(&mut self, device: &Key, cli: &Key, now: u64) -> bool {
        let Some(list) = self.devices.get_mut(&hex(device)) else { return false };
        list.retain(|l| now.saturating_sub(l.last_used.unwrap_or(l.added)) < LOGIN_EXPIRY.as_secs());
        list.iter().any(|l| l.cli_key == hex(cli))
    }

    fn used(&mut self, device: &Key, cli: &Key, now: u64, ip: &str) {
        if let Some(login) = self.devices.get_mut(&hex(device)).and_then(|l| l.iter_mut().find(|l| l.cli_key == hex(cli))) {
            login.last_used = Some(now);
            login.last_ip = Some(ip.to_string());
        }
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
        Ok(bytes) => bytes.try_into().map_err(|_| anyhow!("{} isn't a 32-byte key", path.display())),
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
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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
    fn key_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let a = Server::open(dir.path()).unwrap().public_key();
        let b = Server::open(dir.path()).unwrap().public_key();
        assert_eq!(a, b);
    }
}
