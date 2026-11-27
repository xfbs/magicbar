//! Random numbers for the server link's one-time keys: ChaCha20, seeded once at boot
//! from the RP2350's hardware random number generator.
//!
//! The Noise library wants a generator it can make on its own (`Default`), so
//! [`DeviceRng`] is an empty handle to the one shared generator.

use core::cell::RefCell;

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use rand_chacha::ChaCha20Rng;
use rand_core::{CryptoRng, RngCore, SeedableRng};

static RNG: Mutex<CriticalSectionRawMutex, RefCell<Option<ChaCha20Rng>>> =
    Mutex::new(RefCell::new(None));

/// Seed the generator. Call once at boot, with 32 bytes from the hardware RNG.
pub fn seed(seed: [u8; 32]) {
    RNG.lock(|rng| *rng.borrow_mut() = Some(ChaCha20Rng::from_seed(seed)));
}

/// A handle to the shared generator.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeviceRng;

impl DeviceRng {
    fn with<R>(f: impl FnOnce(&mut ChaCha20Rng) -> R) -> R {
        RNG.lock(|rng| f(rng.borrow_mut().as_mut().expect("rng::seed is called at boot")))
    }
}

impl RngCore for DeviceRng {
    fn next_u32(&mut self) -> u32 {
        Self::with(|r| r.next_u32())
    }

    fn next_u64(&mut self) -> u64 {
        Self::with(|r| r.next_u64())
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        Self::with(|r| r.fill_bytes(dest));
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl CryptoRng for DeviceRng {}
