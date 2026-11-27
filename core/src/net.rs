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

/// A new network is tried for this long before going back to the old one.
pub const WIFI_TRIAL_MS: u64 = 45_000;

/// What happened to the last Wi-Fi change, for the CLI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WifiChange {
    /// None since boot (or it was the first network: nothing to go back to).
    #[default]
    None,
    /// Trying this network; the old one is kept until it works.
    Trying(Ssid),
    /// This network works and is saved.
    Kept(Ssid),
    /// This network didn't work (why); back on the old one.
    Rejected {
        /// The network tried.
        ssid: Ssid,
        /// What went wrong, e.g. `wrong password?`.
        reason: Reason,
    },
}

/// A new network on trial: it's only saved once the board has an address on it (and,
/// if it was connected to its server before, has reached the server again). Otherwise
/// the board goes back to `old` after [`WIFI_TRIAL_MS`]: a change made from afar can't
/// strand it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiTrial {
    /// The network being tried.
    pub new: Credentials,
    /// The one to go back to.
    pub old: Credentials,
    started_ms: u64,
    needs_server: bool,
    /// The last thing that went wrong, for the rejection.
    trouble: Reason,
}

/// How a [`WifiTrial`] is going.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrialCheck {
    /// Not decided yet.
    Waiting,
    /// It works: save it.
    Works,
    /// It doesn't: go back to the old network.
    Failed(Reason),
}

impl WifiTrial {
    /// Start trying `new` (at `now_ms`) instead of `old`; `server_connected`: whether
    /// the board was connected to its server, so it must get back to it.
    pub fn new(new: Credentials, old: Credentials, now_ms: u64, server_connected: bool) -> Self {
        let trouble = Reason::try_from("no connection").unwrap_or_default();
        Self { new, old, started_ms: now_ms, needs_server: server_connected, trouble }
    }

    /// Look at how things are going.
    pub fn check(&mut self, now_ms: u64, wifi: &WifiStatus, server: &ServerState) -> TrialCheck {
        if wifi.ssid == self.new.ssid {
            match (&wifi.state, server) {
                (WifiState::Retrying { reason }, _) => self.trouble = reason.clone(),
                (WifiState::Connected, _) if wifi.ip.is_some() && !self.needs_server => {
                    return TrialCheck::Works;
                }
                (WifiState::Connected, ServerState::Connected) if wifi.ip.is_some() => {
                    return TrialCheck::Works;
                }
                (WifiState::Connected, ServerState::Retrying { .. }) if wifi.ip.is_some() => {
                    self.trouble = Reason::try_from("server unreachable").unwrap_or_default();
                }
                (WifiState::Joined, _) => {
                    self.trouble = Reason::try_from("no address (DHCP)").unwrap_or_default();
                }
                _ => {}
            }
        }
        if now_ms.saturating_sub(self.started_ms) >= WIFI_TRIAL_MS {
            return TrialCheck::Failed(self.trouble.clone());
        }
        TrialCheck::Waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(ssid: &str) -> Credentials {
        Credentials {
            ssid: Ssid::try_from(ssid).unwrap(),
            password: Password::try_from("secret123").unwrap(),
        }
    }

    fn wifi(ssid: &str, state: WifiState, ip: bool) -> WifiStatus {
        WifiStatus {
            state,
            ssid: Ssid::try_from(ssid).unwrap(),
            ip: ip.then_some([10, 0, 0, 2]),
            rssi: None,
        }
    }

    #[test]
    fn trial_keeps_a_network_that_works() {
        let mut t = WifiTrial::new(net("new"), net("old"), 0, false);
        let joining = wifi("new", WifiState::Connecting { attempt: 1 }, false);
        assert_eq!(t.check(1000, &joining, &ServerState::Off), TrialCheck::Waiting);
        let up = wifi("new", WifiState::Connected, true);
        assert_eq!(t.check(5000, &up, &ServerState::Off), TrialCheck::Works);
    }

    #[test]
    fn trial_gives_up_with_the_reason() {
        let mut t = WifiTrial::new(net("new"), net("old"), 0, false);
        let wrong = WifiState::Retrying { reason: Reason::try_from("wrong password?").unwrap() };
        assert_eq!(
            t.check(3000, &wifi("new", wrong, false), &ServerState::Off),
            TrialCheck::Waiting
        );
        let retry = wifi("new", WifiState::Connecting { attempt: 2 }, false);
        assert_eq!(
            t.check(WIFI_TRIAL_MS, &retry, &ServerState::Off),
            TrialCheck::Failed(Reason::try_from("wrong password?").unwrap())
        );
    }

    #[test]
    fn trial_needs_the_server_if_it_was_connected() {
        let mut t = WifiTrial::new(net("new"), net("old"), 0, true);
        let up = wifi("new", WifiState::Connected, true);
        assert_eq!(t.check(5000, &up, &ServerState::Connecting), TrialCheck::Waiting);
        let failed = ServerState::Retrying { reason: Reason::try_from("no answer").unwrap() };
        assert_eq!(t.check(9000, &up, &failed), TrialCheck::Waiting);
        assert_eq!(
            t.check(WIFI_TRIAL_MS, &up, &failed),
            TrialCheck::Failed(Reason::try_from("server unreachable").unwrap()),
            "an address isn't enough: a change from afar mustn't strand the board"
        );
        let mut t = WifiTrial::new(net("new"), net("old"), 0, true);
        assert_eq!(t.check(9000, &up, &ServerState::Connected), TrialCheck::Works);
    }

    #[test]
    fn trial_ignores_the_old_network_still_showing() {
        let mut t = WifiTrial::new(net("new"), net("old"), 0, false);
        let old_up = wifi("old", WifiState::Connected, true);
        assert_eq!(t.check(100, &old_up, &ServerState::Off), TrialCheck::Waiting);
    }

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
