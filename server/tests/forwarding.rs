//! A real server on a random port, with a fake device and a fake CLI speaking the
//! link protocol to it.

use std::sync::Arc;
use std::time::Duration;

use magicbar_protocol::link::{
    self, CliToServer, FromDevice, Hello, Refusal, Role, ServerToCli, ToDevice, Welcome,
};
use magicbar_protocol::{Address, Name, Request, Response, VERSION};
use magicbar_server::{Server, read_frame, write_frame};
use rand_core::OsRng;
use tokio::net::{TcpListener, TcpStream};

fn public(secret: &[u8; 32]) -> [u8; 32] {
    x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(*secret)).to_bytes()
}

/// Connect and do the handshake as `role`.
async fn connect(
    addr: std::net::SocketAddr,
    secret: &[u8; 32],
    server: &[u8; 32],
    role: Role,
) -> (TcpStream, link::Transport) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let mut hs = link::initiator::<OsRng>(secret, server).unwrap();
    let mut buf = [0u8; link::MAX_FRAME];
    let n = link::write_handshake(&mut hs, &Hello { protocol: VERSION, role }, &mut buf).unwrap();
    write_frame(&mut stream, &buf[..n]).await.unwrap();
    let reply = read_frame(&mut stream).await.unwrap();
    let welcome: Welcome = link::read_handshake(&mut hs, &reply).unwrap();
    assert_eq!(welcome.protocol, VERSION);
    (stream, link::finish(hs).unwrap().0)
}

async fn send<T: serde::Serialize>(stream: &mut TcpStream, link: &mut link::Transport, msg: &T) {
    let mut buf = [0u8; link::MAX_FRAME];
    let n = link::seal(link, msg, &mut buf).unwrap();
    write_frame(stream, &buf[..n]).await.unwrap();
}

async fn recv<T: for<'de> serde::Deserialize<'de>>(
    stream: &mut TcpStream,
    link: &mut link::Transport,
) -> T {
    let frame = read_frame(stream).await.unwrap();
    link::open(link, &frame).unwrap()
}

/// A device that answers every request with `Done`, and pings with pongs.
async fn fake_device(mut stream: TcpStream, mut link: link::Transport) {
    loop {
        let Ok(frame) = read_frame(&mut stream).await else { return };
        let reply = match link::open::<ToDevice>(&mut link, &frame).unwrap() {
            ToDevice::Request { id, .. } => FromDevice::Response { id, response: Response::Done },
            ToDevice::Ping => FromDevice::Pong,
            _ => continue, // login codes and questions: not needed here
        };
        send(&mut stream, &mut link, &reply).await;
    }
}

async fn forward(
    stream: &mut TcpStream,
    link: &mut link::Transport,
    device: [u8; 32],
    request: Request,
) -> ServerToCli {
    send(stream, link, &CliToServer::Forward { id: 1, device, request }).await;
    recv(stream, link).await
}

#[tokio::test]
async fn cli_reaches_a_device_once_the_device_vouches_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::open(dir.path()).unwrap());
    let server_key = server.public_key();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(server.clone().serve(listener));

    let (device_secret, cli_secret) = ([7u8; 32], [8u8; 32]);
    let (device, cli) = (public(&device_secret), public(&cli_secret));

    // The CLI first: the device isn't known yet.
    let (mut c, mut cl) = connect(addr, &cli_secret, &server_key, Role::Cli).await;
    let refused = ServerToCli::Refused { id: 1, why: Refusal::NotLoggedIn };
    assert_eq!(forward(&mut c, &mut cl, device, Request::Info).await, refused);

    // The device connects and vouches for the CLI (as after `magicbar usb login`).
    let (mut d, mut dl) = connect(addr, &device_secret, &server_key, Role::Device).await;
    let add = FromDevice::AddLogin { cli_key: cli, name: Name::try_from("laptop").unwrap() };
    send(&mut d, &mut dl, &add).await;
    tokio::spawn(fake_device(d, dl));
    for _ in 0..50 {
        if server.is_online(&device) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await; // let the login land

    assert_eq!(
        forward(&mut c, &mut cl, device, Request::Info).await,
        ServerToCli::Response { id: 1, response: Response::Done },
        "now it gets through"
    );
    let set_server = Request::ServerSet { address: Address::new(), key: [0; 32] };
    assert_eq!(
        forward(&mut c, &mut cl, device, set_server).await,
        ServerToCli::Refused { id: 1, why: Refusal::UsbOnly },
        "repointing a device takes physical access"
    );

    // The login was saved, with where it was used from.
    let saved = std::fs::read_to_string(dir.path().join("logins.json")).unwrap();
    assert!(saved.contains("laptop") && saved.contains("127.0.0.1"), "{saved}");
}

#[tokio::test]
async fn offline_devices_and_strangers() {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::open(dir.path()).unwrap());
    let server_key = server.public_key();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(server.clone().serve(listener));

    let (device_secret, cli_secret) = ([7u8; 32], [8u8; 32]);
    let (device, cli) = (public(&device_secret), public(&cli_secret));

    // Log in, then let the device go away.
    {
        let (mut d, mut dl) = connect(addr, &device_secret, &server_key, Role::Device).await;
        send(
            &mut d,
            &mut dl,
            &FromDevice::AddLogin { cli_key: cli, name: Name::try_from("laptop").unwrap() },
        )
        .await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for _ in 0..50 {
        if !server.is_online(&device) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let (mut c, mut cl) = connect(addr, &cli_secret, &server_key, Role::Cli).await;
    assert_eq!(
        forward(&mut c, &mut cl, device, Request::Info).await,
        ServerToCli::Refused { id: 1, why: Refusal::Offline }
    );

    // Someone with the wrong server key gets nowhere.
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let mut hs = link::initiator::<OsRng>(&cli_secret, &public(&[9u8; 32])).unwrap();
    let mut buf = [0u8; link::MAX_FRAME];
    let n = link::write_handshake(&mut hs, &Hello { protocol: VERSION, role: Role::Cli }, &mut buf)
        .unwrap();
    write_frame(&mut stream, &buf[..n]).await.unwrap();
    assert!(read_frame(&mut stream).await.is_err(), "the server hangs up");
}
