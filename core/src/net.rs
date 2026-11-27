//! Network state, as plain data: what the firmware's Wi-Fi task reports, what the CLI
//! and the Network app show. No hardware here.

/// A network name: up to 32 bytes.
pub type Ssid = heapless::String<32>;
/// A WPA passphrase: 8..=63 characters (or empty for an open network).
pub type Password = heapless::String<64>;
/// A short reason, e.g. why joining failed.
pub type Reason = heapless::String<24>;

/// The network to join.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credentials {
    /// Network name.
    pub ssid: Ssid,
    /// Passphrase; empty for an open network.
    pub password: Password,
}

/// Why credentials were refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialsError {
    /// Empty network name.
    NoSsid,
    /// WPA passphrases are 8 to 63 characters.
    PasswordLength,
}

impl Credentials {
    /// Check they could work: a name, and an empty or 8..=63 character passphrase.
    pub fn validate(&self) -> Result<(), CredentialsError> {
        if self.ssid.is_empty() {
            return Err(CredentialsError::NoSsid);
        }
        let n = self.password.chars().count();
        if n != 0 && !(8..=63).contains(&n) {
            return Err(CredentialsError::PasswordLength);
        }
        Ok(())
    }

    /// Whether it's an open network (no passphrase).
    pub fn is_open(&self) -> bool {
        self.password.is_empty()
    }
}

/// Where Wi-Fi is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WifiState {
    /// The chip is starting.
    #[default]
    Starting,
    /// No network set.
    Off,
    /// Trying to join. `attempt` counts from 1.
    Connecting {
        /// Which try this is.
        attempt: u32,
    },
    /// Joined, waiting for an address.
    Joined,
    /// Joined, with an address.
    Connected,
    /// The last attempt failed; retrying after a pause.
    Retrying {
        /// What went wrong.
        reason: Reason,
    },
}

/// Everything about Wi-Fi worth showing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WifiStatus {
    /// Where it is.
    pub state: WifiState,
    /// The network it's set to (empty if none).
    pub ssid: Ssid,
    /// IPv4 address, once it has one.
    pub ip: Option<[u8; 4]>,
    /// Signal strength in dBm while connected (e.g. -55; above -67 is good).
    pub rssi: Option<i16>,
}

impl WifiStatus {
    /// Nothing known yet (the chip is starting).
    pub const fn new() -> Self {
        Self { state: WifiState::Starting, ssid: Ssid::new(), ip: None, rssi: None }
    }
}

/// A server address, `host:port`.
pub type Address = heapless::String<64>;

/// Which server to connect to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerConfig {
    /// `host:port` (empty: no server).
    pub address: Address,
    /// Its public key: only a server that has the matching secret key is accepted.
    pub key: [u8; 32],
}

/// How the server connection is doing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ServerState {
    /// No server set, or no network yet.
    #[default]
    Off,
    /// Connecting.
    Connecting,
    /// Connected (the server proved its key).
    Connected,
    /// The last attempt failed; trying again after a pause.
    Retrying {
        /// What went wrong.
        reason: Reason,
    },
}

/// A login code, `XXXX-XXXX-XXXX`.
pub type LoginCode = heapless::String<16>;

/// The server connection, for the CLI and the Network app.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerStatus {
    /// Where (empty: none set).
    pub address: Address,
    /// How it's going.
    pub state: ServerState,
    /// This device's login code, once the server has given one (empty until then).
    pub code: LoginCode,
}

impl ServerStatus {
    /// Nothing set.
    pub const fn new() -> Self {
        Self { address: Address::new(), state: ServerState::Off, code: LoginCode::new() }
    }
}

/// Pauses between attempts: 1 s, doubling, at most 60 s. Starts over on success.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backoff {
    next_s: u32,
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

impl Backoff {
    /// First pause.
    pub const FIRST_S: u32 = 1;
    /// Longest pause.
    pub const MAX_S: u32 = 60;

    /// Starting over.
    pub const fn new() -> Self {
        Self { next_s: Self::FIRST_S }
    }

    /// The pause before the next attempt, in seconds; each call doubles the next.
    pub fn next_pause_s(&mut self) -> u32 {
        let pause = self.next_s;
        self.next_s = (self.next_s * 2).min(Self::MAX_S);
        pause
    }

    /// It worked: the next failure starts from the beginning.
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creds(ssid: &str, password: &str) -> Credentials {
        Credentials {
            ssid: Ssid::try_from(ssid).unwrap(),
            password: Password::try_from(password).unwrap(),
        }
    }

    #[test]
    fn credentials_are_checked() {
        assert_eq!(creds("home", "correct horse").validate(), Ok(()));
        assert_eq!(creds("cafe", "").validate(), Ok(()), "open network");
        assert!(creds("cafe", "").is_open());
        assert_eq!(creds("", "whatever1").validate(), Err(CredentialsError::NoSsid));
        assert_eq!(creds("home", "short").validate(), Err(CredentialsError::PasswordLength));
        assert_eq!(
            creds("home", &"x".repeat(64)).validate(),
            Err(CredentialsError::PasswordLength)
        );
        assert_eq!(creds("home", &"x".repeat(63)).validate(), Ok(()));
    }

    #[test]
    fn backoff_doubles_up_to_a_minute_and_resets() {
        let mut b = Backoff::new();
        let pauses: Vec<u32> = (0..9).map(|_| b.next_pause_s()).collect();
        assert_eq!(pauses, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        b.reset();
        assert_eq!(b.next_pause_s(), 1);
    }
}
