//! Who a device is: an X25519 key pair. The secret half is made from the hardware
//! random number generator on first boot and kept in flash; the public half
//! identifies the device to the server and the CLI. Also the key Noise uses.

/// A secret X25519 key (32 random bytes; clamped when used).
pub type SecretKey = [u8; 32];
/// A public X25519 key.
pub type PublicKey = [u8; 32];

/// The public key for `secret`.
pub fn public_key(secret: &SecretKey) -> PublicKey {
    let secret = x25519_dalek::StaticSecret::from(*secret);
    x25519_dalek::PublicKey::from(&secret).to_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
        }
        out
    }

    #[test]
    fn rfc_7748_test_vector() {
        // RFC 7748, section 6.1: Alice's key pair.
        let secret = hex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let public = hex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        assert_eq!(public_key(&secret), public);
    }
}
