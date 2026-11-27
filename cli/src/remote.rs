//! Talking to a device through the server: one Noise link to the server (see
//! `magicbar_protocol::link`), requests forwarded to the device. Blocking, one request
//! at a time.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use magicbar_protocol::link::{
    self, CliToServer, Hello, LoginInfo, LoginResult, Refusal, Role, ServerToCli, Welcome,
};
use magicbar_protocol::{Name, Request, Response, VERSION};
use rand_core::OsRng;

/// How long to wait for the server (and, through it, the device).
const TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for someone to answer a login on the device (the server gives up
/// after 125 s).
const LOGIN_TIMEOUT: Duration = Duration::from_secs(135);

/// A connection to the server, for one device.
pub struct Remote {
    stream: TcpStream,
    link: link::Transport,
    device: [u8; 32],
    name: String,
    next_id: u32,
}

impl Remote {
    /// Connect to the server at `address` (`host:port`, or `host` for the default port)
    /// whose key is `server_key`, as this CLI (`secret`), for `device`.
    pub fn connect(
        address: &str,
        server_key: &[u8; 32],
        secret: &[u8; 32],
        device: [u8; 32],
        name: &str,
    ) -> Result<Self> {
        let target = if address.contains(':') {
            address.to_string()
        } else {
            format!("{address}:{}", link::PORT)
        };
        let addr = target
            .to_socket_addrs()
            .with_context(|| format!("looking up {target}"))?
            .next()
            .with_context(|| format!("no address for {target}"))?;
        let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT)
            .with_context(|| format!("connecting to {target}"))?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        stream.set_nodelay(true)?;

        let mut hs = link::initiator::<OsRng>(secret, server_key).map_err(|e| anyhow!("{e:?}"))?;
        let mut buf = [0u8; link::MAX_FRAME];
        let n =
            link::write_handshake(&mut hs, &Hello { protocol: VERSION, role: Role::Cli }, &mut buf)
                .map_err(|e| anyhow!("{e:?}"))?;
        write_frame(&mut stream, &buf[..n])?;
        let reply = read_frame(&mut stream)
            .context("the server hung up during the handshake (wrong server key?)")?;
        let welcome: Welcome = link::read_handshake(&mut hs, &reply)
            .map_err(|_| anyhow!("the server at {target} doesn't have the key we expected"))?;
        if welcome.protocol != VERSION {
            bail!("the server speaks protocol {}, this CLI {VERSION}", welcome.protocol);
        }
        let (link, _) = link::finish(hs).map_err(|e| anyhow!("{e:?}"))?;
        Ok(Self { stream, link, device, name: name.to_string(), next_id: 1 })
    }

    /// Send `message` (made with a fresh id) to the server and wait for the answer
    /// with that id. Refusals become errors.
    fn call(&mut self, message: impl FnOnce(u32) -> CliToServer) -> Result<ServerToCli> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let mut buf = [0u8; link::MAX_FRAME];
        let n = link::seal(&mut self.link, &message(id), &mut buf).map_err(|e| anyhow!("{e:?}"))?;
        write_frame(&mut self.stream, &buf[..n])?;
        loop {
            let frame = read_frame(&mut self.stream).context("waiting for the server")?;
            let answer =
                link::open::<ServerToCli>(&mut self.link, &frame).map_err(|e| anyhow!("{e:?}"))?;
            let got = match &answer {
                ServerToCli::Response { id, .. }
                | ServerToCli::Refused { id, .. }
                | ServerToCli::LoginResult { id, .. }
                | ServerToCli::LoginEntry { id, .. }
                | ServerToCli::Done { id } => *id,
                ServerToCli::Pong => continue,
            };
            if got != id {
                continue; // something stale: keep waiting for ours
            }
            if let ServerToCli::Refused { why, .. } = answer {
                let name = &self.name;
                bail!(match why {
                    Refusal::NotLoggedIn => format!(
                        "not logged in to {name} (or the login expired): `magicbar login {name} CODE` with the code \
                         from its Network app, or plug it in and run `magicbar usb login {name}`"
                    ),
                    Refusal::Offline => format!("{name} isn't connected to the server right now"),
                    Refusal::Timeout => format!("{name} didn't answer in time"),
                    Refusal::UsbOnly => "that only works over USB".to_string(),
                })
            }
            return Ok(answer);
        }
    }

    /// Send `request` to the device, wait for its answer.
    pub fn request(&mut self, request: &Request) -> Result<Response> {
        let device = self.device;
        match self.call(|id| CliToServer::Forward { id, device, request: request.clone() })? {
            ServerToCli::Response { response, .. } => Ok(response),
            other => bail!("unexpected answer from the server: {other:?}"),
        }
    }

    /// Log in with a device's login code, as `label`. Waits until someone answers on
    /// the device (up to two minutes).
    pub fn login(&mut self, code: &str, label: &Name) -> Result<LoginResult> {
        let code = heapless::String::try_from(code)
            .map_err(|_| anyhow!("that's not a login code (XXXX-XXXX-XXXX)"))?;
        self.stream.set_read_timeout(Some(LOGIN_TIMEOUT))?;
        let answer = self.call(|id| CliToServer::Login { id, code, name: label.clone() });
        self.stream.set_read_timeout(Some(TIMEOUT))?;
        match answer? {
            ServerToCli::LoginResult { result, .. } => Ok(result),
            other => bail!("unexpected answer from the server: {other:?}"),
        }
    }

    /// Everyone logged in to the device.
    pub fn logins(&mut self) -> Result<Vec<LoginInfo>> {
        let device = self.device;
        let mut out = Vec::new();
        for index in 0..=u16::MAX {
            match self.call(|id| CliToServer::ListLogins { id, device, index })? {
                ServerToCli::LoginEntry { entry: Some(entry), .. } => out.push(entry),
                ServerToCli::LoginEntry { entry: None, .. } => break,
                other => bail!("unexpected answer from the server: {other:?}"),
            }
        }
        Ok(out)
    }

    /// End the login of `cli_key` on the device.
    pub fn revoke(&mut self, cli_key: [u8; 32]) -> Result<()> {
        let device = self.device;
        match self.call(|id| CliToServer::Revoke { id, device, cli_key })? {
            ServerToCli::Done { .. } => Ok(()),
            other => bail!("unexpected answer from the server: {other:?}"),
        }
    }
}

fn write_frame(stream: &mut TcpStream, bytes: &[u8]) -> Result<()> {
    stream.write_all(&link::frame_header(bytes.len()))?;
    stream.write_all(bytes)?;
    Ok(())
}

fn read_frame(stream: &mut TcpStream) -> Result<Vec<u8>> {
    let mut header = [0u8; 2];
    stream.read_exact(&mut header)?;
    let mut frame = vec![0u8; link::frame_len(header).map_err(|e| anyhow!("{e:?}"))?];
    stream.read_exact(&mut frame)?;
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use magicbar_protocol::link::{FromDevice, ToDevice};
    use magicbar_protocol::{Name, Request, Response};
    use magicbar_server::{Server, read_frame, write_frame};

    use super::*;

    fn public(secret: &[u8; 32]) -> [u8; 32] {
        x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(*secret)).to_bytes()
    }

    /// A device on the server that vouches for `cli` and answers `Info` requests with
    /// a fixed `Done` (enough to see the round trip).
    async fn device(
        addr: std::net::SocketAddr,
        secret: [u8; 32],
        server_key: [u8; 32],
        cli: [u8; 32],
    ) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut hs = link::initiator::<OsRng>(&secret, &server_key).unwrap();
        let mut buf = [0u8; link::MAX_FRAME];
        let n = link::write_handshake(
            &mut hs,
            &Hello { protocol: VERSION, role: Role::Device },
            &mut buf,
        )
        .unwrap();
        write_frame(&mut stream, &buf[..n]).await.unwrap();
        let reply = read_frame(&mut stream).await.unwrap();
        let _: Welcome = link::read_handshake(&mut hs, &reply).unwrap();
        let (mut link, _) = link::finish(hs).unwrap();
        let n = link::seal(
            &mut link,
            &FromDevice::AddLogin { cli_key: cli, name: Name::try_from("test").unwrap() },
            &mut buf,
        )
        .unwrap();
        write_frame(&mut stream, &buf[..n]).await.unwrap();
        loop {
            let Ok(frame) = read_frame(&mut stream).await else { return };
            let reply = match link::open::<ToDevice>(&mut link, &frame).unwrap() {
                ToDevice::Request { id, .. } => {
                    FromDevice::Response { id, response: Response::Done }
                }
                ToDevice::Ping => FromDevice::Pong,
                _ => continue,
            };
            let n = link::seal(&mut link, &reply, &mut buf).unwrap();
            write_frame(&mut stream, &buf[..n]).await.unwrap();
        }
    }

    /// A device that asks for a login code, hands it over, and accepts every login.
    async fn accepting_device(
        addr: std::net::SocketAddr,
        secret: [u8; 32],
        server_key: [u8; 32],
        code: tokio::sync::oneshot::Sender<String>,
    ) {
        let mut code = Some(code);
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut hs = link::initiator::<OsRng>(&secret, &server_key).unwrap();
        let mut buf = [0u8; link::MAX_FRAME];
        let n = link::write_handshake(
            &mut hs,
            &Hello { protocol: VERSION, role: Role::Device },
            &mut buf,
        )
        .unwrap();
        write_frame(&mut stream, &buf[..n]).await.unwrap();
        let reply = read_frame(&mut stream).await.unwrap();
        let _: Welcome = link::read_handshake(&mut hs, &reply).unwrap();
        let (mut link, _) = link::finish(hs).unwrap();
        let n = link::seal(&mut link, &FromDevice::Ready { has_code: false }, &mut buf).unwrap();
        write_frame(&mut stream, &buf[..n]).await.unwrap();
        loop {
            let Ok(frame) = read_frame(&mut stream).await else { return };
            let reply = match link::open::<ToDevice>(&mut link, &frame).unwrap() {
                ToDevice::SetCode { code: c } => {
                    if let Some(tx) = code.take() {
                        let _ = tx.send(c.to_string());
                    }
                    continue;
                }
                ToDevice::ConfirmLogin { id, .. } => FromDevice::LoginAnswer { id, accepted: true },
                ToDevice::Request { id, .. } => {
                    FromDevice::Response { id, response: Response::Done }
                }
                ToDevice::Ping => FromDevice::Pong,
            };
            let n = link::seal(&mut link, &reply, &mut buf).unwrap();
            write_frame(&mut stream, &buf[..n]).await.unwrap();
        }
    }

    #[test]
    fn login_with_a_code_then_list_and_revoke() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = Arc::new(Server::open(dir.path()).unwrap());
        let server_key = server.public_key();
        let (device_secret, cli_secret) = ([15u8; 32], [16u8; 32]);
        let device_key = public(&device_secret);

        let (addr, code) = runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(server.clone().serve(listener));
            let (tx, rx) = tokio::sync::oneshot::channel();
            tokio::spawn(accepting_device(addr, device_secret, server_key, tx));
            (addr, rx.await.unwrap())
        });

        // Not knowing the device yet: address nobody.
        let mut remote =
            Remote::connect(&addr.to_string(), &server_key, &cli_secret, [0; 32], "desk").unwrap();
        let label = Name::try_from("laptop").unwrap();
        assert_eq!(
            remote.login(&code, &label).unwrap(),
            LoginResult::Accepted { device: device_key }
        );

        let mut remote =
            Remote::connect(&addr.to_string(), &server_key, &cli_secret, device_key, "desk")
                .unwrap();
        assert_eq!(remote.request(&Request::Info).unwrap(), Response::Done);
        let logins = remote.logins().unwrap();
        assert_eq!(logins.len(), 1);
        assert_eq!((logins[0].name.as_str(), logins[0].last_ip.as_str()), ("laptop", "127.0.0.1"));
        remote.revoke(public(&cli_secret)).unwrap();
        let err = remote.request(&Request::Info).unwrap_err().to_string();
        assert!(err.contains("magicbar login desk CODE"), "{err}");
    }

    #[test]
    fn requests_go_through_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = Arc::new(Server::open(dir.path()).unwrap());
        let server_key = server.public_key();
        let (device_secret, cli_secret) = ([5u8; 32], [6u8; 32]);
        let (device_key, cli_key) = (public(&device_secret), public(&cli_secret));

        let addr = runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(server.clone().serve(listener));
            tokio::spawn(device(addr, device_secret, server_key, cli_key));
            for _ in 0..100 {
                if server.is_online(&device_key) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            addr
        });

        // The CLI's own code, blocking, as on the command line.
        let mut remote =
            Remote::connect(&addr.to_string(), &server_key, &cli_secret, device_key, "desk")
                .unwrap();
        assert_eq!(remote.request(&Request::Info).unwrap(), Response::Done);

        // A CLI the device never vouched for gets a helpful refusal.
        let mut stranger =
            Remote::connect(&addr.to_string(), &server_key, &[7u8; 32], device_key, "desk")
                .unwrap();
        let err = stranger.request(&Request::Info).unwrap_err().to_string();
        assert!(err.contains("magicbar usb login desk"), "{err}");

        // The wrong server key is caught at once.
        let wrong = Remote::connect(
            &addr.to_string(),
            &public(&[9u8; 32]),
            &cli_secret,
            device_key,
            "desk",
        );
        assert!(wrong.is_err());
    }
}
