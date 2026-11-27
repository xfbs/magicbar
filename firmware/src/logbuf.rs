//! The log: every line goes into a RAM ring buffer, from boot on, and it survives
//! restarts (not power cuts), so the lines before a crash can still be read.
//!
//! - The serial port shows new lines live (see `usb::forward_log`)
//! - `magicbar logs` reads it over the config interface, history included
//! - A panic writes its message here, then restarts the board (see `main.rs`)
//!
//! The ring lives in `.uninit`, RAM the startup code doesn't clear. A marker tells a
//! kept log (after a restart) from random contents (after power-on).
//!
//! Positions count every byte logged, so a reader can ask for "from position N" and
//! learn whether anything was overwritten in between.

use core::fmt::Write as _;
use core::mem::MaybeUninit;

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::Instant;
use log::{Level, LevelFilter, Log, Metadata, Record};
use magicbar_core::logring::{Chunk, LogRing};

/// How much log is kept.
pub const LOG_BYTES: usize = 8192;
/// Longest single line; longer ones are cut off.
const MAX_LINE: usize = 200;
/// Marks a ring written by this firmware ("mbLG"), not leftover RAM contents.
const MAGIC: u32 = 0x6d62_4c47;

struct Kept {
    magic: u32,
    ring: LogRing<LOG_BYTES>,
}

#[unsafe(link_section = ".uninit.magicbar_log")]
static mut KEPT: MaybeUninit<Kept> = MaybeUninit::uninit();

/// Run `f` on the ring, with interrupts off (so a log line from an interrupt can't
/// interleave). Only valid after [`init`].
fn with_ring<R>(f: impl FnOnce(&mut LogRing<LOG_BYTES>) -> R) -> R {
    critical_section::with(|_| {
        // SAFETY: initialised by `init` before any logging; only touched here, with
        // interrupts off on a single core, so never aliased.
        let kept = unsafe { &mut *(&raw mut KEPT).cast::<Kept>() };
        f(&mut kept.ring)
    })
}

/// Signalled whenever a line is added, for the serial forwarder.
pub static NEW_LINES: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Copy log bytes from position `from` (or the oldest still kept) into `out`.
pub fn read(from: u64, out: &mut [u8]) -> Chunk {
    with_ring(|ring| ring.read(from, out))
}

/// Position after the last byte logged so far.
pub fn end() -> u64 {
    with_ring(|ring| ring.end())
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
        // Format outside the critical section, so interrupts aren't held off long.
        let ms = Instant::now().as_millis();
        let mut line = heapless::String::<MAX_LINE>::new();
        if write!(
            line,
            "[{:>6}.{:03}] {:<5} {}",
            ms / 1000,
            ms % 1000,
            record.level(),
            record.args()
        )
        .is_err()
        {
            // Too long: end what fits with an ellipsis.
            while line.len() > MAX_LINE - 4 {
                line.pop();
            }
            let _ = line.push_str("...");
        }
        let _ = line.push('\n');
        with_ring(|ring| ring.push(line.as_bytes()));
        NEW_LINES.signal(());
    }

    fn flush(&self) {}
}

static LOGGER: Logger = Logger;

/// Start logging. Call first thing, so boot messages are kept. Keeps the log from
/// before a restart if there is one, and says so.
pub fn init() {
    let kept = critical_section::with(|_| {
        // SAFETY: nothing else touches KEPT before init; interrupts are off.
        unsafe {
            let p = (&raw mut KEPT).cast::<Kept>();
            let valid = (*p).magic == MAGIC;
            if !valid {
                p.write(Kept { magic: MAGIC, ring: LogRing::new() });
            }
            valid
        }
    });
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
    if kept {
        with_ring(|ring| ring.push(b"---- restarted (lines above are from before) ----\n"));
    }
}
