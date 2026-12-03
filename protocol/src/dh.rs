//! X25519 for the Noise handshake, on `x25519-dalek`.
//!
//! `clatter` has its own (feature `use-25519`), tied to an older `x25519-dalek`.
//! Bringing ours keeps the whole project on one current version of the curve code.

use clatter::KeyPair;
use clatter::bytearray::{ByteArray, SensitiveByteArray};
use clatter::error::DhResult;
use clatter::traits::{CryptoComponent, Dh, Rng};
use x25519_dalek::{PublicKey, StaticSecret};

/// X25519 (the `25519` in the Noise protocol name).
#[derive(Clone)]
pub struct X25519;

impl CryptoComponent for X25519 {
    fn name() -> &'static str {
        "25519"
    }
}

impl Dh for X25519 {
    type PrivateKey = SensitiveByteArray<[u8; 32]>;
    type PubKey = [u8; 32];
    type Output = SensitiveByteArray<[u8; 32]>;

    fn genkey_rng<R: Rng>(rng: &mut R) -> DhResult<KeyPair<Self::PubKey, Self::PrivateKey>> {
        // Any 32 random bytes are a secret key (it's clamped when used).
        let mut secret = Self::PrivateKey::new_zero();
        rng.fill_bytes(secret.as_mut());
        Ok(KeyPair { public: Self::pubkey(&secret), secret })
    }

    fn pubkey(secret: &Self::PrivateKey) -> Self::PubKey {
        PublicKey::from(&StaticSecret::from(**secret)).to_bytes()
    }

    fn dh(secret: &Self::PrivateKey, public: &Self::PubKey) -> DhResult<Self::Output> {
        let shared = StaticSecret::from(**secret).diffie_hellman(&PublicKey::from(*public));
        Ok(Self::Output::from_slice(shared.as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> [u8; 32] {
        core::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
    }

    /// The example in RFC 7748, section 6.1.
    #[test]
    fn rfc_7748() {
        let alice = SensitiveByteArray::new(bytes(
            "77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a",
        ));
        let alice_public =
            bytes("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        let bob_public = bytes("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
        let shared = bytes("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");

        assert_eq!(X25519::pubkey(&alice), alice_public);
        assert_eq!(*X25519::dh(&alice, &bob_public).unwrap(), shared);
    }
}
