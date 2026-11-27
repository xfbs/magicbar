//! Logging in with a device's login code: a real server, a fake device that answers
//! (accepts or declines), fake CLIs.

use std::sync::Arc;
use std::time::Duration;

use magicbar_protocol::link::{
    self, CliToServer, FromDevice, Hello, LoginResult, Refusal, Role, ServerToCli, ToDevice,
    Welcome,
};
use magicbar_protocol::{Name, Request, Response, VERSION};
use magicbar_server::{Server, read_frame, write_frame};
use rand_core::OsRng;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

fn public(secret: &[u8; 32]) -> [u8; 32] {
    x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(*secret)).to_bytes()
}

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
    let _: Welcome = link::read_handshake(&mut hs, &reply).unwrap();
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

/// A device: says it has no code, reports the code it's given, answers login
/// questions with `accept`, and requests with `Done`.
async fn fake_device(
    mut stream: TcpStream,
    mut link: link::Transport,
    has_code: bool,
    accept: bool,
    codes: mpsc::UnboundedSender<String>,
    asked: mpsc::UnboundedSender<String>,
) {
    send(&mut stream, &mut link, &FromDevice::Ready { has_code }).await;
    loop {
        let Ok(frame) = read_frame(&mut stream).await else { return };
        let reply = match link::open::<ToDevice>(&mut link, &frame).unwrap() {
            ToDevice::SetCode { code } => {
                let _ = codes.send(code.to_string());
                continue;
            }
            ToDevice::ConfirmLogin { id, name } => {
                let _ = asked.send(name.to_string());
                FromDevice::LoginAnswer { id, accepted: accept }
            }
            ToDevice::Request { id, .. } => FromDevice::Response { id, response: Response::Done },
            ToDevice::Ping => FromDevice::Pong,
        };
        send(&mut stream, &mut link, &reply).await;
    }
}

struct Setup {
    addr: std::net::SocketAddr,
    server: Arc<Server>,
    server_key: [u8; 32],
    _dir: tempfile::TempDir,
}

async fn start() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::open(dir.path()).unwrap());
    let server_key = server.public_key();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(server.clone().serve(listener));
    Setup { addr, server, server_key, _dir: dir }
}

async fn login(s: &Setup, cli_secret: &[u8; 32], code: &str) -> LoginResult {
    let (mut c, mut cl) = connect(s.addr, cli_secret, &s.server_key, Role::Cli).await;
    let msg = CliToServer::Login {
        id: 1,
        code: heapless::String::try_from(code).unwrap(),
        name: Name::try_from("laptop").unwrap(),
    };
    send(&mut c, &mut cl, &msg).await;
    match recv(&mut c, &mut cl).await {
        ServerToCli::LoginResult { id: 1, result } => result,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn code_login_accepted_on_the_device() {
    let s = start().await;
    let device_secret = [11u8; 32];
    let device = public(&device_secret);
    let (codes_tx, mut codes) = mpsc::unbounded_channel();
    let (asked_tx, mut asked) = mpsc::unbounded_channel();
    let (d, dl) = connect(s.addr, &device_secret, &s.server_key, Role::Device).await;
    tokio::spawn(fake_device(d, dl, false, true, codes_tx, asked_tx));
    let code = tokio::time::timeout(Duration::from_secs(5), codes.recv()).await.unwrap().unwrap();
    assert_eq!(code.len(), 14, "XXXX-XXXX-XXXX: {code}");
    assert!(s.server.is_online(&device));

    // Typed casually: lower case, no dashes.
    let cli_secret = [12u8; 32];
    let typed = code.replace('-', "").to_lowercase();
    assert_eq!(login(&s, &cli_secret, &typed).await, LoginResult::Accepted { device });
    assert_eq!(asked.recv().await.unwrap(), "laptop", "the device was asked");

    // Logged in: requests get through, and the login shows up in the list.
    let (mut c, mut cl) = connect(s.addr, &cli_secret, &s.server_key, Role::Cli).await;
    send(&mut c, &mut cl, &CliToServer::Forward { id: 2, device, request: Request::Info }).await;
    assert_eq!(
        recv::<ServerToCli>(&mut c, &mut cl).await,
        ServerToCli::Response { id: 2, response: Response::Done }
    );
    send(&mut c, &mut cl, &CliToServer::ListLogins { id: 3, device, index: 0 }).await;
    let ServerToCli::LoginEntry { id: 3, entry: Some(entry) } = recv(&mut c, &mut cl).await else {
        panic!()
    };
    assert_eq!((entry.cli_key, entry.name.as_str()), (public(&cli_secret), "laptop"));
    send(&mut c, &mut cl, &CliToServer::ListLogins { id: 4, device, index: 1 }).await;
    assert_eq!(
        recv::<ServerToCli>(&mut c, &mut cl).await,
        ServerToCli::LoginEntry { id: 4, entry: None }
    );

    // Logging out: then it's refused.
    send(&mut c, &mut cl, &CliToServer::Revoke { id: 5, device, cli_key: public(&cli_secret) })
        .await;
    assert_eq!(recv::<ServerToCli>(&mut c, &mut cl).await, ServerToCli::Done { id: 5 });
    send(&mut c, &mut cl, &CliToServer::Forward { id: 6, device, request: Request::Info }).await;
    assert_eq!(
        recv::<ServerToCli>(&mut c, &mut cl).await,
        ServerToCli::Refused { id: 6, why: Refusal::NotLoggedIn }
    );
}

#[tokio::test]
async fn declined_and_wrong_codes() {
    let s = start().await;
    let device_secret = [21u8; 32];
    let (codes_tx, mut codes) = mpsc::unbounded_channel();
    let (asked_tx, _asked) = mpsc::unbounded_channel();
    let (d, dl) = connect(s.addr, &device_secret, &s.server_key, Role::Device).await;
    tokio::spawn(fake_device(d, dl, false, false, codes_tx, asked_tx));
    let code = codes.recv().await.unwrap();

    let cli = [22u8; 32];
    assert_eq!(login(&s, &cli, &code).await, LoginResult::Declined, "no one accepted");
    assert_eq!(login(&s, &cli, "nonsense").await, LoginResult::WrongCode);

    // Right device, wrong secret: counted. After 5, even the right code waits.
    let wrong = format!("{}-2222-2222", &code[..4]);
    for _ in 0..5 {
        assert_eq!(login(&s, &cli, &wrong).await, LoginResult::WrongCode);
    }
    assert_eq!(login(&s, &cli, &code).await, LoginResult::TooManyTries);
}

#[tokio::test]
async fn a_device_with_a_code_keeps_it() {
    let s = start().await;
    let device_secret = [31u8; 32];
    let (codes_tx, mut codes) = mpsc::unbounded_channel();
    {
        let (asked_tx, _asked) = mpsc::unbounded_channel();
        let (d, dl) = connect(s.addr, &device_secret, &s.server_key, Role::Device).await;
        tokio::spawn(fake_device(d, dl, false, true, codes_tx.clone(), asked_tx));
        codes.recv().await.unwrap();
    }
    // Reconnecting, with the code kept: no new one.
    let (asked_tx, _asked) = mpsc::unbounded_channel();
    let (d, dl) = connect(s.addr, &device_secret, &s.server_key, Role::Device).await;
    tokio::spawn(fake_device(d, dl, true, true, codes_tx, asked_tx));
    let got = tokio::time::timeout(Duration::from_millis(300), codes.recv()).await;
    assert!(got.is_err(), "no new code: {got:?}");
}
