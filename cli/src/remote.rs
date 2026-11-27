//! Talking to a device through the server: one Noise link to the server (see
//! `magicbar_protocol::link`), requests forwarded to the device. Blocking, one request
//! at a time.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use magicbar_protocol::link::{self, CliToServer, Hello, Refusal, Role, ServerToCli, Welcome};
use magicbar_protocol::{Request, Response, VERSION};
use rand_core::OsRng;

/// How long to wait for the server (and, through it, the device).
const TIMEOUT: Duration = Duration::from_secs(10);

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
    pub fn connect(address: &str, server_key: &[u8; 32], secret: &[u8; 32], device: [u8; 32], name: &str) -> Result<Self> {
        let target = if address.contains(':') { address.to_string() } else { format!("{address}:{}", link::PORT) };
        let addr = target
            .to_socket_addrs()
            .with_context(|| format!("looking up {target}"))?
            .next()
            .with_context(|| format!("no address for {target}"))?;
        let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT).with_context(|| format!("connecting to {target}"))?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        stream.set_nodelay(true)?;

        let mut hs = link::initiator::<OsRng>(secret, server_key).map_err(|e| anyhow!("{e:?}"))?;
        let mut buf = [0u8; link::MAX_FRAME];
        let n = link::write_handshake(&mut hs, &Hello { protocol: VERSION, role: Role::Cli }, &mut buf).map_err(|e| anyhow!("{e:?}"))?;
        write_frame(&mut stream, &buf[..n])?;
        let reply = read_frame(&mut stream).context("the server hung up during the handshake (wrong server key?)")?;
        let welcome: Welcome = link::read_handshake(&mut hs, &reply)
            .map_err(|_| anyhow!("the server at {target} doesn't have the key we expected"))?;
        if welcome.protocol != VERSION {
            bail!("the server speaks protocol {}, this CLI {VERSION}", welcome.protocol);
        }
        let (link, _) = link::finish(hs).map_err(|e| anyhow!("{e:?}"))?;
        Ok(Self { stream, link, device, name: name.to_string(), next_id: 1 })
    }

    /// Send `request` to the device, wait for its answer.
    pub fn request(&mut self, request: &Request) -> Result<Response> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let mut buf = [0u8; link::MAX_FRAME];
        let forward = CliToServer::Forward { id, device: self.device, request: request.clone() };
        let n = link::seal(&mut self.link, &forward, &mut buf).map_err(|e| anyhow!("{e:?}"))?;
        write_frame(&mut self.stream, &buf[..n])?;
        loop {
            let frame = read_frame(&mut self.stream).context("waiting for the server")?;
            match link::open::<ServerToCli>(&mut self.link, &frame).map_err(|e| anyhow!("{e:?}"))? {
                ServerToCli::Response { id: got, response } if got == id => return Ok(response),
                ServerToCli::Refused { id: got, why } if got == id => {
                    let name = &self.name;
                    bail!(match why {
                        Refusal::NotLoggedIn => format!(
                            "not logged in to {name} (or the login expired): plug it in and run `magicbar usb login {name}`"
                        ),
                        Refusal::Offline => format!("{name} isn't connected to the server right now"),
                        Refusal::Timeout => format!("{name} didn't answer in time"),
                        Refusal::UsbOnly => "that only works over USB".to_string(),
                    })
                }
                _ => {} // something stale: keep waiting for ours
            }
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
    async fn device(addr: std::net::SocketAddr, secret: [u8; 32], server_key: [u8; 32], cli: [u8; 32]) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut hs = link::initiator::<OsRng>(&secret, &server_key).unwrap();
        let mut buf = [0u8; link::MAX_FRAME];
        let n = link::write_handshake(&mut hs, &Hello { protocol: VERSION, role: Role::Device }, &mut buf).unwrap();
        write_frame(&mut stream, &buf[..n]).await.unwrap();
        let reply = read_frame(&mut stream).await.unwrap();
        let _: Welcome = link::read_handshake(&mut hs, &reply).unwrap();
        let (mut link, _) = link::finish(hs).unwrap();
        let n = link::seal(&mut link, &FromDevice::AddLogin { cli_key: cli, name: Name::try_from("test").unwrap() }, &mut buf).unwrap();
        write_frame(&mut stream, &buf[..n]).await.unwrap();
        loop {
            let Ok(frame) = read_frame(&mut stream).await else { return };
            let reply = match link::open::<ToDevice>(&mut link, &frame).unwrap() {
                ToDevice::Request { id, .. } => FromDevice::Response { id, response: Response::Done },
                ToDevice::Ping => FromDevice::Pong,
            };
            let n = link::seal(&mut link, &reply, &mut buf).unwrap();
            write_frame(&mut stream, &buf[..n]).await.unwrap();
        }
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
        let mut remote = Remote::connect(&addr.to_string(), &server_key, &cli_secret, device_key, "desk").unwrap();
        assert_eq!(remote.request(&Request::Info).unwrap(), Response::Done);

        // A CLI the device never vouched for gets a helpful refusal.
        let mut stranger = Remote::connect(&addr.to_string(), &server_key, &[7u8; 32], device_key, "desk").unwrap();
        let err = stranger.request(&Request::Info).unwrap_err().to_string();
        assert!(err.contains("magicbar usb login desk"), "{err}");

        // The wrong server key is caught at once.
        let wrong = Remote::connect(&addr.to_string(), &public(&[9u8; 32]), &cli_secret, device_key, "desk");
        assert!(wrong.is_err());
    }
}
