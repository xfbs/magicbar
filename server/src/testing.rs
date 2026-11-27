//! For tests (here and in the CLI): a server on a random port, clients speaking the
//! link protocol to it, and a fake device.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use magicbar_protocol::link::{self, FromDevice, Hello, Role, ToDevice, Welcome};
use magicbar_protocol::{Response, VERSION};
use rand_core::OsRng;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use crate::{Server, read_frame, write_frame};

/// A public key from a secret one.
pub fn public(secret: &[u8; 32]) -> [u8; 32] {
    x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(*secret)).to_bytes()
}

/// A running server, with its data in a temporary directory.
pub struct TestServer {
    /// Where it listens.
    pub addr: SocketAddr,
    /// The server itself.
    pub server: Arc<Server>,
    /// Its public key.
    pub key: [u8; 32],
    /// Its data directory (removed when dropped).
    pub dir: tempfile::TempDir,
}

impl TestServer {
    /// Start one, on the current Tokio runtime.
    pub async fn start() -> Self {
        Self::start_with(crate::ANSWER_TIMEOUT).await
    }

    /// Start one that waits `answer_timeout` for devices' answers.
    pub async fn start_with(answer_timeout: Duration) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let server =
            Arc::new(Server::open(dir.path()).unwrap().with_answer_timeout(answer_timeout));
        let key = server.public_key();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(server.clone().serve(listener));
        Self { addr, server, key, dir }
    }

    /// Wait (up to a second) until `device` is connected, or not.
    pub async fn wait_online(&self, device: &[u8; 32], online: bool) {
        for _ in 0..100 {
            if self.server.is_online(device) == online {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("device never became {}", if online { "online" } else { "offline" });
    }
}

/// An established link to the server.
pub struct Client {
    /// The connection.
    pub stream: TcpStream,
    /// The encryption.
    pub link: link::Transport,
}

impl Client {
    /// Connect to `server` (whose key is `key`) and do the handshake as `role`.
    pub async fn connect(addr: SocketAddr, secret: &[u8; 32], key: &[u8; 32], role: Role) -> Self {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let mut hs = link::initiator::<OsRng>(secret, key).unwrap();
        let mut buf = [0u8; link::MAX_FRAME];
        let n =
            link::write_handshake(&mut hs, &Hello { protocol: VERSION, role }, &mut buf).unwrap();
        write_frame(&mut stream, &buf[..n]).await.unwrap();
        let reply = read_frame(&mut stream).await.unwrap();
        let welcome: Welcome = link::read_handshake(&mut hs, &reply).unwrap();
        assert_eq!(welcome.protocol, VERSION);
        Self { stream, link: link::finish(hs).unwrap().0 }
    }

    /// Send a message.
    pub async fn send<T: serde::Serialize>(&mut self, message: &T) {
        let mut buf = [0u8; link::MAX_FRAME];
        let n = link::seal(&mut self.link, message, &mut buf).unwrap();
        write_frame(&mut self.stream, &buf[..n]).await.unwrap();
    }

    /// Wait for a message.
    pub async fn recv<T: for<'de> serde::Deserialize<'de>>(&mut self) -> T {
        let frame = read_frame(&mut self.stream).await.unwrap();
        link::open(&mut self.link, &frame).unwrap()
    }

    /// Wait for a message; `None` if the server hung up.
    pub async fn try_recv<T: for<'de> serde::Deserialize<'de>>(&mut self) -> Option<T> {
        let frame = read_frame(&mut self.stream).await.ok()?;
        Some(link::open(&mut self.link, &frame).unwrap())
    }
}

/// How a [`fake_device`] behaves.
#[derive(Clone, Debug)]
pub struct FakeDevice {
    /// Send `Ready { has_code }` first (`None`: don't, like a device before codes).
    pub ready: Option<bool>,
    /// The answer to login questions.
    pub accept: bool,
    /// How long to take answering a request.
    pub delay: Duration,
}

impl Default for FakeDevice {
    fn default() -> Self {
        Self { ready: None, accept: true, delay: Duration::ZERO }
    }
}

/// What a [`fake_device`] saw.
pub struct Seen {
    /// Login codes it was given.
    pub codes: mpsc::UnboundedReceiver<String>,
    /// Names it was asked to let in.
    pub asked: mpsc::UnboundedReceiver<String>,
    /// Requests it answered.
    pub requests: mpsc::UnboundedReceiver<magicbar_protocol::Request>,
}

/// Run a device on `client` (already connected as a device): answer requests with
/// `Done`, pings with pongs, login questions with `how.accept`. Returns what it sees.
pub fn fake_device(mut client: Client, how: FakeDevice) -> Seen {
    let (codes_tx, codes) = mpsc::unbounded_channel();
    let (asked_tx, asked) = mpsc::unbounded_channel();
    let (requests_tx, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        if let Some(has_code) = how.ready {
            client.send(&FromDevice::Ready { has_code }).await;
        }
        while let Some(message) = client.try_recv::<ToDevice>().await {
            let reply = match message {
                ToDevice::SetCode { code } => {
                    let _ = codes_tx.send(code.to_string());
                    continue;
                }
                ToDevice::ConfirmLogin { id, name } => {
                    let _ = asked_tx.send(name.to_string());
                    FromDevice::LoginAnswer { id, accepted: how.accept }
                }
                ToDevice::Request { id, request } => {
                    tokio::time::sleep(how.delay).await;
                    let _ = requests_tx.send(request);
                    FromDevice::Response { id, response: Response::Done }
                }
                ToDevice::Ping => FromDevice::Pong,
            };
            client.send(&reply).await;
        }
    });
    Seen { codes, asked, requests }
}
