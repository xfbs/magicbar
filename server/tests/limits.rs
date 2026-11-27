//! Limits per address: new devices, and connections open at once.

use std::time::Duration;

use magicbar_protocol::link::Role;
use magicbar_server::testing::{Client, FakeDevice, TestServer, fake_device, public};
use magicbar_server::{CONNECTIONS_PER_IP, NEW_DEVICES_PER_IP_PER_HOUR};
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

/// Connect a device that asks for a code; whether the server took it.
async fn device(s: &TestServer, secret: [u8; 32]) -> bool {
    let d = Client::connect(s.addr, &secret, &s.key, Role::Device).await;
    let mut seen = fake_device(d, FakeDevice { ready: Some(false), ..Default::default() });
    // A device the server takes gets a code; one it refuses is hung up on.
    tokio::time::timeout(Duration::from_secs(2), seen.codes.recv()).await.ok().flatten().is_some()
}

#[tokio::test]
async fn new_devices_per_address() {
    let s = TestServer::start().await;
    for n in 0..NEW_DEVICES_PER_IP_PER_HOUR {
        assert!(device(&s, [n as u8 + 1; 32]).await, "device {n}");
    }
    assert!(!device(&s, [99; 32]).await, "one new device too many");
    assert!(!s.server.is_online(&public(&[99; 32])));

    // Devices it already knows still get in.
    assert!(s.server.is_online(&public(&[1; 32])));
    let again = Client::connect(s.addr, &[1; 32], &s.key, Role::Device).await;
    fake_device(again, FakeDevice { ready: Some(true), ..Default::default() });
    s.wait_online(&public(&[1; 32]), true).await;
}

#[tokio::test]
async fn connections_per_address() {
    let s = TestServer::start().await;
    let mut open = Vec::new();
    for _ in 0..CONNECTIONS_PER_IP {
        open.push(TcpStream::connect(s.addr).await.unwrap());
    }
    // One more: closed at once (the others wait for a handshake).
    let mut extra = TcpStream::connect(s.addr).await.unwrap();
    let mut byte = [0u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(2), extra.read(&mut byte)).await;
    assert!(matches!(read, Ok(Ok(0)) | Ok(Err(_))), "not closed: {read:?}");

    // Closing one makes room again.
    drop(open.pop());
    tokio::time::sleep(Duration::from_millis(100)).await;
    let cli = Client::connect(s.addr, &[5; 32], &s.key, Role::Cli).await;
    drop(cli);
}
