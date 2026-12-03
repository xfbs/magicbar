//! Our link (`clatter`) against `snow`, the reference Noise implementation: each
//! as the client of the other.
//!
//! `snow` runs the protocol (the handshake pattern, key derivation, nonces), which
//! is what's being compared. Its primitives are given to it here, from the crates
//! we use ourselves: its own X25519 needs an older `curve25519-dalek`.

use blake2::{Blake2s256, Digest};
use chacha20poly1305::aead::{AeadInPlace, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Tag};
use magicbar_protocol::VERSION;
use magicbar_protocol::link::*;
use rand_core::{OsRng, RngCore};
use snow::params::{CipherChoice, DHChoice, HashChoice};
use snow::types::{Cipher, Dh, Hash, Random};
use x25519_dalek::{PublicKey, StaticSecret};

struct Os;

impl Random for Os {
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), snow::Error> {
        OsRng.fill_bytes(dest);
        Ok(())
    }
}

#[derive(Default)]
struct X25519 {
    secret: [u8; 32],
    public: [u8; 32],
}

impl Dh for X25519 {
    fn name(&self) -> &'static str {
        "25519"
    }
    fn pub_len(&self) -> usize {
        32
    }
    fn priv_len(&self) -> usize {
        32
    }
    fn set(&mut self, secret: &[u8]) {
        self.secret.copy_from_slice(secret);
        self.public = PublicKey::from(&StaticSecret::from(self.secret)).to_bytes();
    }
    fn generate(&mut self, rng: &mut dyn Random) -> Result<(), snow::Error> {
        let mut secret = [0; 32];
        rng.try_fill_bytes(&mut secret)?;
        self.set(&secret);
        Ok(())
    }
    fn pubkey(&self) -> &[u8] {
        &self.public
    }
    fn privkey(&self) -> &[u8] {
        &self.secret
    }
    fn dh(&self, public: &[u8], out: &mut [u8]) -> Result<(), snow::Error> {
        let public: [u8; 32] = public[..32].try_into().unwrap();
        let shared = StaticSecret::from(self.secret).diffie_hellman(&PublicKey::from(public));
        out[..32].copy_from_slice(shared.as_bytes());
        Ok(())
    }
}

#[derive(Default)]
struct Blake2s(Blake2s256);

impl Hash for Blake2s {
    fn name(&self) -> &'static str {
        "BLAKE2s"
    }
    fn block_len(&self) -> usize {
        64
    }
    fn hash_len(&self) -> usize {
        32
    }
    fn reset(&mut self) {
        self.0 = Blake2s256::new();
    }
    fn input(&mut self, data: &[u8]) {
        self.0.update(data);
    }
    fn result(&mut self, out: &mut [u8]) {
        out[..32].copy_from_slice(&self.0.finalize_reset());
    }
}

#[derive(Default)]
struct ChaChaPoly([u8; 32]);

/// Noise's nonce for ChaChaPoly: four zero bytes, then the counter, little-endian.
fn nonce(counter: u64) -> chacha20poly1305::Nonce {
    let mut nonce = [0; 12];
    nonce[4..].copy_from_slice(&counter.to_le_bytes());
    nonce.into()
}

impl Cipher for ChaChaPoly {
    fn name(&self) -> &'static str {
        "ChaChaPoly"
    }
    fn set(&mut self, key: &[u8; 32]) {
        self.0 = *key;
    }
    fn encrypt(&self, counter: u64, authtext: &[u8], plaintext: &[u8], out: &mut [u8]) -> usize {
        let (text, rest) = out.split_at_mut(plaintext.len());
        text.copy_from_slice(plaintext);
        let tag = ChaCha20Poly1305::new(&self.0.into())
            .encrypt_in_place_detached(&nonce(counter), authtext, text)
            .unwrap();
        rest[..16].copy_from_slice(&tag);
        plaintext.len() + 16
    }
    fn decrypt(
        &self,
        counter: u64,
        authtext: &[u8],
        ciphertext: &[u8],
        out: &mut [u8],
    ) -> Result<usize, snow::Error> {
        let len = ciphertext.len().checked_sub(16).ok_or(snow::Error::Decrypt)?;
        let (text, tag) = ciphertext.split_at(len);
        out[..len].copy_from_slice(text);
        ChaCha20Poly1305::new(&self.0.into())
            .decrypt_in_place_detached(
                &nonce(counter),
                authtext,
                &mut out[..len],
                Tag::from_slice(tag),
            )
            .map_err(|_| snow::Error::Decrypt)?;
        Ok(len)
    }
}

/// The primitives of [`NOISE`], and no others.
struct Primitives;

impl snow::resolvers::CryptoResolver for Primitives {
    fn resolve_rng(&self) -> Option<Box<dyn Random>> {
        Some(Box::new(Os))
    }
    fn resolve_dh(&self, choice: &DHChoice) -> Option<Box<dyn Dh>> {
        matches!(choice, DHChoice::Curve25519).then(|| Box::new(X25519::default()) as _)
    }
    fn resolve_hash(&self, choice: &HashChoice) -> Option<Box<dyn Hash>> {
        matches!(choice, HashChoice::Blake2s).then(|| Box::new(Blake2s::default()) as _)
    }
    fn resolve_cipher(&self, choice: &CipherChoice) -> Option<Box<dyn Cipher>> {
        matches!(choice, CipherChoice::ChaChaPoly).then(|| Box::new(ChaChaPoly::default()) as _)
    }
}

fn snow_builder<'a>() -> snow::Builder<'a> {
    snow::Builder::with_resolver(NOISE.parse().unwrap(), Box::new(Primitives))
}

/// Keys made the same way the device and CLI make them.
fn key(seed: u8) -> ([u8; 32], [u8; 32]) {
    let secret = [seed; 32];
    (secret, PublicKey::from(&StaticSecret::from(secret)).to_bytes())
}

fn hello() -> Hello {
    Hello { protocol: VERSION, role: Role::Device }
}

/// `clatter` (ours) as the client, `snow` (the reference) as the server.
#[test]
fn clatter_client_snow_server() {
    let (device_secret, _) = key(1);
    let (server_secret, server_public) = key(2);
    let mut client = initiator::<OsRng>(&device_secret, &server_public).unwrap();
    let mut server = snow_builder()
        .local_private_key(&server_secret)
        .unwrap()
        .prologue(PROLOGUE)
        .unwrap()
        .build_responder()
        .unwrap();

    let (mut a, mut b) = (vec![0u8; MAX_FRAME], vec![0u8; MAX_FRAME]);
    let n = write_handshake(&mut client, &hello(), &mut a).unwrap();
    let p = server.read_message(&a[..n], &mut b).unwrap();
    assert_eq!(postcard::from_bytes::<Hello>(&b[..p]).unwrap(), hello());
    let payload = postcard::to_allocvec(&Welcome { protocol: VERSION }).unwrap();
    let n = server.write_message(&payload, &mut a).unwrap();
    read_handshake::<_, Welcome>(&mut client, &a[..n]).unwrap();

    let (mut client, _) = finish(client).unwrap();
    let mut server = server.into_transport_mode().unwrap();
    let n = seal(&mut client, &FromDevice::Pong, &mut a).unwrap();
    let p = server.read_message(&a[..n], &mut b).unwrap();
    assert_eq!(postcard::from_bytes::<FromDevice>(&b[..p]).unwrap(), FromDevice::Pong);
    let reply = postcard::to_allocvec(&ToDevice::Ping).unwrap();
    let n = server.write_message(&reply, &mut a).unwrap();
    assert_eq!(open::<ToDevice>(&mut client, &a[..n]).unwrap(), ToDevice::Ping);
}

/// `snow` as the client, `clatter` (ours) as the server.
#[test]
fn snow_client_clatter_server() {
    let (device_secret, device_public) = key(1);
    let (server_secret, server_public) = key(2);
    let mut client = snow_builder()
        .local_private_key(&device_secret)
        .unwrap()
        .remote_public_key(&server_public)
        .unwrap()
        .prologue(PROLOGUE)
        .unwrap()
        .build_initiator()
        .unwrap();
    let mut server = responder::<OsRng>(&server_secret).unwrap();

    let (mut a, mut b) = (vec![0u8; MAX_FRAME], vec![0u8; MAX_FRAME]);
    let payload = postcard::to_allocvec(&hello()).unwrap();
    let n = client.write_message(&payload, &mut a).unwrap();
    assert_eq!(read_handshake::<_, Hello>(&mut server, &a[..n]).unwrap(), hello());
    let n = write_handshake(&mut server, &Welcome { protocol: VERSION }, &mut a).unwrap();
    client.read_message(&a[..n], &mut b).unwrap();

    let (mut server, seen) = finish(server).unwrap();
    assert_eq!(seen, device_public);
    let mut client = client.into_transport_mode().unwrap();
    let msg = postcard::to_allocvec(&FromDevice::Pong).unwrap();
    let n = client.write_message(&msg, &mut a).unwrap();
    assert_eq!(open::<FromDevice>(&mut server, &a[..n]).unwrap(), FromDevice::Pong);
}
