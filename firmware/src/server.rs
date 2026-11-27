//! The server connection: once there's a network and a server is set, connect, prove
//! who we are (Noise `IK`, see `magicbar_protocol::link`), and answer the server's
//! requests like USB ones. Reconnects with a growing pause (1 s … 60 s).
//!
//! ```text
//! Off ──config + network──► Connecting ──handshake──► Connected
//!                              ▲                          │ dropped / silent 90 s
//!                              └── Retrying (pause) ◄─────┘
//! ```
//!
//! Requests the server passes on go to the main loop (`config::REQUESTS`, from
//! [`Source::Server`]); USB-only ones are refused here too, whatever the server says.

use core::cell::RefCell;
use core::str::FromStr;

use embassy_futures::select::{Either, Either3, select, select3};
use embassy_net::dns::DnsQueryType;
use embassy_net::tcp::TcpSocket;
use embassy_net::{IpAddress, IpEndpoint, Stack};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::once_lock::OnceLock;
use embassy_time::{Duration, Timer, with_timeout};
use embedded_io_async::Write as _;
use log::{info, warn};
use magicbar_core::net::{Backoff, LoginCode, Reason, ServerConfig, ServerState, ServerStatus};
use magicbar_protocol::link::{self, FromDevice, Hello, Role, ToDevice, Welcome};
use magicbar_protocol::{Error, Name, Response, VERSION, fingerprint};

use crate::config::{NET_RESPONSES, REQUESTS, Source};
use crate::rng::DeviceRng;

/// The device's secret key, set at boot (the task waits for it).
pub static SECRET: OnceLock<[u8; 32]> = OnceLock::new();

/// Giving up on connecting after this long.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The server pings every 30 s: this long without hearing from it, the link is dead.
const SILENT_LIMIT: Duration = Duration::from_secs(90);

/// What the server task can be asked to do.
#[derive(Clone, Debug)]
pub enum Command {
    /// Use this server from now on (`None`: none).
    Configure(Option<ServerConfig>),
    /// Tell the server this CLI may use the device.
    AddLogin {
        /// The CLI's public key.
        cli_key: [u8; 32],
        /// Its name.
        name: Name,
    },
    /// The answer to a login question.
    LoginAnswer {
        /// From the question.
        id: u32,
        /// Accepted on the device?
        accepted: bool,
    },
    /// Ask the server for a new login code.
    NewCode,
    /// Ask the server to drop every login.
    LogoutAll,
}

/// Commands for the server task.
pub static COMMANDS: Channel<CriticalSectionRawMutex, Command, 4> = Channel::new();

/// Things the server said that the main loop handles.
#[derive(Clone, Debug)]
pub enum Event {
    /// A new login code: save it.
    Code(LoginCode),
    /// May `name` log in? Ask on the screen.
    ConfirmLogin {
        /// Echo in the answer.
        id: u32,
        /// Who.
        name: Name,
    },
}

/// Events for the main loop.
pub static EVENTS: Channel<CriticalSectionRawMutex, Event, 4> = Channel::new();

/// The login code loaded from flash at boot.
pub fn set_code(code: LoginCode) {
    STATUS.lock(|s| s.borrow_mut().code = code);
}

static STATUS: Mutex<CriticalSectionRawMutex, RefCell<ServerStatus>> =
    Mutex::new(RefCell::new(ServerStatus::new()));
static CONFIG: Mutex<CriticalSectionRawMutex, RefCell<Option<ServerConfig>>> =
    Mutex::new(RefCell::new(None));

/// How the connection is doing.
pub fn status() -> ServerStatus {
    STATUS.lock(|s| s.borrow().clone())
}

/// The server set, if any.
pub fn config() -> Option<ServerConfig> {
    CONFIG.lock(|c| c.borrow().clone())
}

fn set_state(state: ServerState) {
    STATUS.lock(|s| s.borrow_mut().state = state);
}

fn reason(text: &str) -> Reason {
    let mut r = Reason::new();
    for c in text.chars() {
        if r.push(c).is_err() {
            break;
        }
    }
    r
}

/// Connect and stay connected, forever. Started by the Wi-Fi task, which owns `stack`.
#[embassy_executor::task]
pub async fn server_task(stack: Stack<'static>) -> ! {
    let secret = *SECRET.get().await;
    let mut backoff = Backoff::new();
    let mut config: Option<ServerConfig> = None;
    loop {
        // Remember what's set, for `ServerStatus` and the Network app.
        CONFIG.lock(|c| *c.borrow_mut() = config.clone());
        STATUS.lock(|s| {
            s.borrow_mut().address = config.as_ref().map(|c| c.address.clone()).unwrap_or_default();
        });

        let Some(cfg) = config.clone().filter(|c| !c.address.is_empty()) else {
            set_state(ServerState::Off);
            if let Command::Configure(c) = COMMANDS.receive().await {
                (config, backoff) = (c, Backoff::new());
            }
            continue;
        };
        // Wait for the network, still listening for a new setting.
        if let Either::Second(command) = select(stack.wait_config_up(), COMMANDS.receive()).await {
            if let Command::Configure(c) = command {
                (config, backoff) = (c, Backoff::new());
            }
            continue;
        }

        set_state(ServerState::Connecting);
        info!("connecting to server {}", cfg.address.as_str());
        let why = match session(stack, &secret, &cfg, &mut backoff).await {
            Ok(new_config) => {
                (config, backoff) = (new_config, Backoff::new());
                continue;
            }
            Err(why) => why,
        };
        let pause = backoff.next_pause_s();
        warn!("server: {}; trying again in {pause} s", why.as_str());
        set_state(ServerState::Retrying { reason: why });
        if let Either::Second(Command::Configure(c)) =
            select(Timer::after_secs(pause.into()), COMMANDS.receive()).await
        {
            (config, backoff) = (c, Backoff::new());
        }
    }
}

/// One connection, from connecting until it ends. `Ok` with a new setting if one
/// arrived (reconnect at once), `Err` with why it ended otherwise.
async fn session(
    stack: Stack<'static>,
    secret: &[u8; 32],
    cfg: &ServerConfig,
    backoff: &mut Backoff,
) -> Result<Option<ServerConfig>, Reason> {
    let endpoint = resolve(stack, &cfg.address).await?;
    let (mut rx, mut tx) = ([0u8; 2048], [0u8; 2048]);
    let mut socket = TcpSocket::new(stack, &mut rx, &mut tx);
    socket.set_keep_alive(Some(Duration::from_secs(30)));
    match with_timeout(CONNECT_TIMEOUT, socket.connect(endpoint)).await {
        Ok(Ok(())) => {}
        Ok(Err(_)) => return Err(reason("connection refused")),
        Err(_) => return Err(reason("no answer")),
    }

    // Handshake: prove who we are, and check the server is who it should be.
    let mut hs =
        link::initiator::<DeviceRng>(secret, &cfg.key).map_err(|_| reason("bad server key"))?;
    let mut buf = [0u8; link::MAX_FRAME];
    let n =
        link::write_handshake(&mut hs, &Hello { protocol: VERSION, role: Role::Device }, &mut buf)
            .map_err(|_| reason("handshake"))?;
    send_frame(&mut socket, &buf[..n]).await?;
    let mut frames = Frames::new();
    let reply = match with_timeout(CONNECT_TIMEOUT, frames.next(&mut socket)).await {
        Ok(Ok(len)) => len,
        Ok(Err(e)) => return Err(e),
        Err(_) => return Err(reason("no handshake answer")),
    };
    let welcome: Welcome = link::read_handshake(&mut hs, frames.frame(reply))
        .map_err(|_| reason("wrong server key?"))?;
    frames.consume(reply);
    if welcome.protocol != VERSION {
        return Err(reason("server version differs"));
    }
    let (mut link, _) = link::finish(hs).map_err(|_| reason("handshake"))?;

    set_state(ServerState::Connected);
    backoff.reset();
    info!("server connected (key {})", fingerprint(&cfg.key));
    let has_code = STATUS.lock(|s| !s.borrow().code.is_empty());
    send(&mut link, &mut socket, &FromDevice::Ready { has_code }).await?;

    loop {
        // Frames already received first; then wait for more, a command, or silence.
        if let Some(len) = frames.complete() {
            let message = link::open::<ToDevice>(&mut link, frames.frame(len));
            frames.consume(len);
            let reply = match message.map_err(|_| reason("bad message"))? {
                ToDevice::Ping => FromDevice::Pong,
                ToDevice::SetCode { code } => {
                    info!("new login code from the server");
                    let code = LoginCode::try_from(code.as_str()).unwrap_or_default();
                    set_code(code.clone());
                    EVENTS.send(Event::Code(code)).await;
                    continue;
                }
                ToDevice::ConfirmLogin { id, name } => {
                    info!("login question from the server: {}", name.as_str());
                    EVENTS.send(Event::ConfirmLogin { id, name }).await;
                    continue;
                }
                ToDevice::Request { id, request } => {
                    let response = if request.usb_only() {
                        Response::Error(Error::BadRequest)
                    } else {
                        REQUESTS.send((Source::Server, request)).await;
                        NET_RESPONSES.receive().await
                    };
                    FromDevice::Response { id, response }
                }
            };
            send(&mut link, &mut socket, &reply).await?;
            continue;
        }
        match select3(frames.fill(&mut socket), COMMANDS.receive(), Timer::after(SILENT_LIMIT))
            .await
        {
            Either3::First(result) => result?,
            Either3::Second(Command::Configure(new)) => return Ok(new),
            Either3::Second(Command::AddLogin { cli_key, name }) => {
                info!("telling the server: CLI {} may use this device", fingerprint(&cli_key));
                send(&mut link, &mut socket, &FromDevice::AddLogin { cli_key, name }).await?;
            }
            Either3::Second(Command::LoginAnswer { id, accepted }) => {
                send(&mut link, &mut socket, &FromDevice::LoginAnswer { id, accepted }).await?;
            }
            Either3::Second(Command::NewCode) => {
                send(&mut link, &mut socket, &FromDevice::NewCode).await?
            }
            Either3::Second(Command::LogoutAll) => {
                send(&mut link, &mut socket, &FromDevice::LogoutAll).await?
            }
            Either3::Third(()) => return Err(reason("server went silent")),
        }
    }
}

/// `host:port` (or `host`, for the default port) to an address, looking up names.
async fn resolve(stack: Stack<'static>, address: &str) -> Result<IpEndpoint, Reason> {
    let (host, port) = match address.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().map_err(|_| reason("bad port"))?),
        None => (address, link::PORT),
    };
    if let Ok(ip) = core::net::Ipv4Addr::from_str(host) {
        return Ok(IpEndpoint::new(IpAddress::Ipv4(ip), port));
    }
    let found = with_timeout(CONNECT_TIMEOUT, stack.dns_query(host, DnsQueryType::A))
        .await
        .map_err(|_| reason("name lookup timed out"))?
        .map_err(|_| reason("name not found"))?;
    let ip = *found.first().ok_or(reason("name not found"))?;
    Ok(IpEndpoint::new(ip, port))
}

/// Encrypt and send a message.
async fn send<T: serde::Serialize>(
    link: &mut link::Transport,
    socket: &mut TcpSocket<'_>,
    message: &T,
) -> Result<(), Reason> {
    let mut buf = [0u8; link::MAX_FRAME];
    let n = link::seal(link, message, &mut buf).map_err(|_| reason("message too big"))?;
    send_frame(socket, &buf[..n]).await
}

async fn send_frame(socket: &mut TcpSocket<'_>, bytes: &[u8]) -> Result<(), Reason> {
    socket.write_all(&link::frame_header(bytes.len())).await.map_err(|_| reason("send failed"))?;
    socket.write_all(bytes).await.map_err(|_| reason("send failed"))?;
    // Until the server has it: an answer that sits in the buffer is lost if the board
    // leaves the network next (e.g. to try another one).
    with_timeout(CONNECT_TIMEOUT, socket.flush())
        .await
        .map_err(|_| reason("send timed out"))?
        .map_err(|_| reason("send failed"))
}

/// Bytes from the server, cut into frames. Reading is safe to interrupt: what arrived
/// stays here until a whole frame is in.
struct Frames {
    buf: [u8; 2 + link::MAX_FRAME],
    len: usize,
}

impl Frames {
    fn new() -> Self {
        Self { buf: [0; 2 + link::MAX_FRAME], len: 0 }
    }

    /// The length of the first frame, if it has all arrived.
    fn complete(&self) -> Option<usize> {
        if self.len < 2 {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([self.buf[0], self.buf[1]]));
        (self.len >= 2 + len).then_some(len)
    }

    /// The first frame's bytes (`len` from [`complete`](Self::complete)).
    fn frame(&self, len: usize) -> &[u8] {
        &self.buf[2..2 + len]
    }

    /// Drop the first frame.
    fn consume(&mut self, len: usize) {
        self.buf.copy_within(2 + len..self.len, 0);
        self.len -= 2 + len;
    }

    /// Read whatever has arrived (at least one byte).
    async fn fill(&mut self, socket: &mut TcpSocket<'_>) -> Result<(), Reason> {
        if self.len >= 2 && link::frame_len([self.buf[0], self.buf[1]]).is_err() {
            return Err(reason("frame too big"));
        }
        match socket.read(&mut self.buf[self.len..]).await {
            Ok(0) | Err(_) => Err(reason("server closed")),
            Ok(n) => {
                self.len += n;
                Ok(())
            }
        }
    }

    /// Read until a whole frame is in; its length.
    async fn next(&mut self, socket: &mut TcpSocket<'_>) -> Result<usize, Reason> {
        loop {
            if let Some(len) = self.complete() {
                return Ok(len);
            }
            self.fill(socket).await?;
        }
    }
}
