//! The log: every line goes into a RAM ring buffer, from boot on.
//!
//! - The serial port shows new lines live (see `usb::forward_log`)
//! - `magicbar logs` reads it over the config interface, history included
//!
//! Positions count every byte ever logged since boot, so a reader can ask for "from
//! position N" and learn whether anything was overwritten in between.

use core::cell::RefCell;
use core::fmt::Write as _;

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::Instant;
use log::{Level, LevelFilter, Log, Metadata, Record};
use magicbar_core::logring::{Chunk, LogRing};

/// How much log is kept.
pub const LOG_BYTES: usize = 8192;
/// Longest single line; longer ones are cut off.
const MAX_LINE: usize = 200;

static RING: Mutex<CriticalSectionRawMutex, RefCell<LogRing<LOG_BYTES>>> = Mutex::new(RefCell::new(LogRing::new()));

/// Signalled whenever a line is added, for the serial forwarder.
pub static NEW_LINES: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Copy log bytes from position `from` (or the oldest still kept) into `out`.
pub fn read(from: u64, out: &mut [u8]) -> Chunk {
    RING.lock(|ring| ring.borrow().read(from, out))
}

/// Position after the last byte logged so far.
pub fn end() -> u64 {
    RING.lock(|ring| ring.borrow().end())
}

struct Logger;

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Info
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // Format outside the lock, so interrupts aren't held off while formatting.
        let ms = Instant::now().as_millis();
        let mut line = heapless::String::<MAX_LINE>::new();
        if write!(line, "[{:>6}.{:03}] {:<5} {}", ms / 1000, ms % 1000, record.level(), record.args()).is_err() {
            // Too long: end what fits with an ellipsis.
            while line.len() > MAX_LINE - 4 {
                line.pop();
            }
            let _ = line.push_str("...");
        }
        let _ = line.push('\n');
        RING.lock(|ring| ring.borrow_mut().push(line.as_bytes()));
        NEW_LINES.signal(());
    }

    fn flush(&self) {}
}

static LOGGER: Logger = Logger;

/// Start logging into the ring. Call first thing, so boot messages are kept.
pub fn init() {
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
}
