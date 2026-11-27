//! Logging in with a device's login code: a real server, a fake device that answers
//! (accepts or declines), fake CLIs.

use std::time::Duration;

use magicbar_protocol::link::{CliToServer, LoginResult, Refusal, Role, ServerToCli};
use magicbar_protocol::{Name, Request, Response};
use magicbar_server::testing::{Client, FakeDevice, Seen, TestServer, fake_device, public};

async fn login(s: &TestServer, cli_secret: &[u8; 32], code: &str) -> LoginResult {
    let mut c = Client::connect(s.addr, cli_secret, &s.key, Role::Cli).await;
    let msg = CliToServer::Login {
        id: 1,
        code: heapless::String::try_from(code).unwrap(),
        name: Name::try_from("laptop").unwrap(),
    };
    c.send(&msg).await;
    match c.recv().await {
        ServerToCli::LoginResult { id: 1, result } => result,
        other => panic!("{other:?}"),
    }
}

/// A device with no code yet, connected; returns what it sees and its code.
async fn device_with_code(s: &TestServer, secret: &[u8; 32], accept: bool) -> (Seen, String) {
    let d = Client::connect(s.addr, secret, &s.key, Role::Device).await;
    let mut seen = fake_device(d, FakeDevice { ready: Some(false), accept, ..Default::default() });
    let code = tokio::time::timeout(Duration::from_secs(5), seen.codes.recv()).await.unwrap();
    (seen, code.unwrap())
}

#[tokio::test]
async fn code_login_accepted_on_the_device() {
    let s = TestServer::start().await;
    let device_secret = [11u8; 32];
    let device = public(&device_secret);
    let (mut seen, code) = device_with_code(&s, &device_secret, true).await;
    assert_eq!(code.len(), 14, "XXXX-XXXX-XXXX: {code}");
    assert!(s.server.is_online(&device));

    // Typed casually: lower case, no dashes.
    let cli_secret = [12u8; 32];
    let typed = code.replace('-', "").to_lowercase();
    assert_eq!(login(&s, &cli_secret, &typed).await, LoginResult::Accepted { device });
    assert_eq!(seen.asked.recv().await.unwrap(), "laptop", "the device was asked");

    // Logged in: requests get through, and the login shows up in the list.
    let mut c = Client::connect(s.addr, &cli_secret, &s.key, Role::Cli).await;
    c.send(&CliToServer::Forward { id: 2, device, request: Request::Info }).await;
    assert_eq!(
        c.recv::<ServerToCli>().await,
        ServerToCli::Response { id: 2, response: Response::Done }
    );
    c.send(&CliToServer::ListLogins { id: 3, device, index: 0 }).await;
    let ServerToCli::LoginEntry { id: 3, entry: Some(entry) } = c.recv().await else { panic!() };
    assert_eq!((entry.cli_key, entry.name.as_str()), (public(&cli_secret), "laptop"));
    c.send(&CliToServer::ListLogins { id: 4, device, index: 1 }).await;
    assert_eq!(c.recv::<ServerToCli>().await, ServerToCli::LoginEntry { id: 4, entry: None });

    // Logging out: then it's refused.
    c.send(&CliToServer::Revoke { id: 5, device, cli_key: public(&cli_secret) }).await;
    assert_eq!(c.recv::<ServerToCli>().await, ServerToCli::Done { id: 5 });
    c.send(&CliToServer::Forward { id: 6, device, request: Request::Info }).await;
    assert_eq!(
        c.recv::<ServerToCli>().await,
        ServerToCli::Refused { id: 6, why: Refusal::NotLoggedIn }
    );
}

#[tokio::test]
async fn declined_and_wrong_codes() {
    let s = TestServer::start().await;
    let (_seen, code) = device_with_code(&s, &[21u8; 32], false).await;

    let cli = [22u8; 32];
    assert_eq!(login(&s, &cli, &code).await, LoginResult::Declined, "no one accepted");

    // Right device, wrong secret: counted. After 5, even the right code waits.
    let wrong = format!("{}-2222-2222", &code[..4]);
    for _ in 0..5 {
        assert_eq!(login(&s, &cli, &wrong).await, LoginResult::WrongCode);
    }
    assert_eq!(login(&s, &cli, &code).await, LoginResult::TooManyTries);
}

/// Failures from one address count whatever the code, even ones that find no device.
#[tokio::test]
async fn too_many_failures_from_one_address() {
    let s = TestServer::start().await;
    let (_seen, code) = device_with_code(&s, &[41u8; 32], true).await;
    let cli = [42u8; 32];
    assert_eq!(login(&s, &cli, "nonsense").await, LoginResult::WrongCode);
    for i in 0..9 {
        // Unknown devices: cheap to try, so they must count too.
        assert_eq!(login(&s, &cli, "2222-2222-2222").await, LoginResult::WrongCode, "try {i}");
    }
    assert_eq!(login(&s, &cli, &code).await, LoginResult::TooManyTries);
}

#[tokio::test]
async fn a_device_with_a_code_keeps_it() {
    let s = TestServer::start().await;
    let device_secret = [31u8; 32];
    let (seen, _code) = device_with_code(&s, &device_secret, true).await;
    drop(seen);

    // Reconnecting, with the code kept: no new one.
    let d = Client::connect(s.addr, &device_secret, &s.key, Role::Device).await;
    let mut seen = fake_device(d, FakeDevice { ready: Some(true), ..Default::default() });
    let got = tokio::time::timeout(Duration::from_millis(300), seen.codes.recv()).await;
    assert!(got.is_err(), "no new code: {got:?}");
}
