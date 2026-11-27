//! Forwarding CLI requests to devices: who may, and what happens when the device is
//! slow or gone.

use std::time::Duration;

use magicbar_protocol::link::{self, CliToServer, FromDevice, Hello, Refusal, Role, ServerToCli};
use magicbar_protocol::{Address, Name, Request, Response, Text, VERSION};
use magicbar_server::testing::{Client, FakeDevice, TestServer, fake_device, public};
use magicbar_server::{read_frame, write_frame};
use rand_core::OsRng;
use tokio::net::TcpStream;

async fn forward(cli: &mut Client, device: [u8; 32], request: Request) -> ServerToCli {
    cli.send(&CliToServer::Forward { id: 1, device, request }).await;
    cli.recv().await
}

fn notify(text: &str) -> Request {
    Request::Notify { text: Text::try_from(text).unwrap(), color: [255, 255, 255] }
}

#[tokio::test]
async fn cli_reaches_a_device_once_the_device_vouches_for_it() {
    let s = TestServer::start().await;
    let (device_secret, cli_secret) = ([7u8; 32], [8u8; 32]);
    let (device, cli) = (public(&device_secret), public(&cli_secret));

    // The CLI first: the device isn't known yet.
    let mut c = Client::connect(s.addr, &cli_secret, &s.key, Role::Cli).await;
    let refused = ServerToCli::Refused { id: 1, why: Refusal::NotLoggedIn };
    assert_eq!(forward(&mut c, device, Request::Info).await, refused);

    // The device connects and vouches for the CLI (as after `magicbar usb login`).
    let mut d = Client::connect(s.addr, &device_secret, &s.key, Role::Device).await;
    d.send(&FromDevice::AddLogin { cli_key: cli, name: Name::try_from("laptop").unwrap() }).await;
    fake_device(d, FakeDevice::default());
    s.wait_online(&device, true).await;
    tokio::time::sleep(Duration::from_millis(50)).await; // let the login land

    assert_eq!(
        forward(&mut c, device, Request::Info).await,
        ServerToCli::Response { id: 1, response: Response::Done },
        "now it gets through"
    );
    let set_server = Request::ServerSet { address: Address::new(), key: [0; 32] };
    assert_eq!(
        forward(&mut c, device, set_server).await,
        ServerToCli::Refused { id: 1, why: Refusal::UsbOnly },
        "repointing a device takes physical access"
    );

    // The login was saved, with where it was used from.
    let saved = std::fs::read_to_string(s.dir.path().join("logins.json")).unwrap();
    assert!(saved.contains("laptop") && saved.contains("127.0.0.1"), "{saved}");
}

#[tokio::test]
async fn offline_devices_and_strangers() {
    let s = TestServer::start().await;
    let (device_secret, cli_secret) = ([7u8; 32], [8u8; 32]);
    let (device, cli) = (public(&device_secret), public(&cli_secret));

    // Log in, then let the device go away.
    {
        let mut d = Client::connect(s.addr, &device_secret, &s.key, Role::Device).await;
        d.send(&FromDevice::AddLogin { cli_key: cli, name: Name::try_from("laptop").unwrap() })
            .await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    s.wait_online(&device, false).await;

    let mut c = Client::connect(s.addr, &cli_secret, &s.key, Role::Cli).await;
    assert_eq!(
        forward(&mut c, device, Request::Info).await,
        ServerToCli::Refused { id: 1, why: Refusal::Offline }
    );

    // Someone with the wrong server key gets nowhere.
    let mut stream = TcpStream::connect(s.addr).await.unwrap();
    let mut hs = link::initiator::<OsRng>(&cli_secret, &public(&[9u8; 32])).unwrap();
    let mut buf = [0u8; link::MAX_FRAME];
    let n = link::write_handshake(&mut hs, &Hello { protocol: VERSION, role: Role::Cli }, &mut buf)
        .unwrap();
    write_frame(&mut stream, &buf[..n]).await.unwrap();
    assert!(read_frame(&mut stream).await.is_err(), "the server hangs up");
}

/// A request that timed out isn't carried out later, and a slow device doesn't hold
/// up the next request for long.
#[tokio::test]
async fn timed_out_requests_are_dropped() {
    // Answers in 0.5 s, or the CLI gets "timeout".
    let s = TestServer::start_with(Duration::from_millis(500)).await;
    let (device_secret, cli_secret) = ([17u8; 32], [18u8; 32]);
    let (device, cli) = (public(&device_secret), public(&cli_secret));
    let mut d = Client::connect(s.addr, &device_secret, &s.key, Role::Device).await;
    d.send(&FromDevice::AddLogin { cli_key: cli, name: Name::try_from("laptop").unwrap() }).await;
    // Slower than the server waits.
    let slow = FakeDevice { delay: Duration::from_millis(700), ..Default::default() };
    let mut seen = fake_device(d, slow);
    s.wait_online(&device, true).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Two CLIs at once: the first request goes to the device (and takes too long),
    // the second waits behind it and times out in the queue.
    let mut first = Client::connect(s.addr, &cli_secret, &s.key, Role::Cli).await;
    let mut second = Client::connect(s.addr, &cli_secret, &s.key, Role::Cli).await;
    first.send(&CliToServer::Forward { id: 1, device, request: notify("first") }).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    second.send(&CliToServer::Forward { id: 1, device, request: notify("second") }).await;
    let timeout = ServerToCli::Refused { id: 1, why: Refusal::Timeout };
    assert_eq!(first.recv::<ServerToCli>().await, timeout);
    assert_eq!(second.recv::<ServerToCli>().await, timeout);

    // The device finishes the first; the second never reaches it (it would by 1.4 s).
    let got = tokio::time::timeout(Duration::from_secs(2), seen.requests.recv()).await.unwrap();
    assert_eq!(got, Some(notify("first")));
    let late = tokio::time::timeout(Duration::from_secs(2), seen.requests.recv()).await;
    assert!(late.is_err(), "the timed-out request was carried out anyway: {late:?}");
}
