//! Writing to a board in boot mode over PICOBOOT: the steps the CLI and the web app
//! share. The transport (USB from a program, WebUSB from a browser) is the caller's.

use std::time::Duration;

use picoboot::{Access, Connection, Picoboot};

use crate::image::{Image, PAGE, SETTINGS_SIZE, SETTINGS_START};

/// Written and checked this much at a time (and the progress reported): whole pages.
const CHUNK: usize = 16 * 1024;

/// How far flashing has got, for showing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Erasing what's there.
    Erasing,
    /// Writing: done of total bytes.
    Writing(usize, usize),
    /// Reading it back to check: done of total bytes.
    Checking(usize, usize),
}

/// Why flashing failed.
#[derive(Debug)]
pub enum Error {
    /// Talking to the boot ROM failed.
    Picoboot(picoboot::Error),
    /// The boot ROM's flash pages aren't the size we write in.
    PageSize(usize),
    /// Flash at this address didn't read back as written.
    Mismatch(u32),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Picoboot(e) => write!(f, "{e}"),
            Error::PageSize(size) => {
                write!(f, "the boot ROM's flash pages are {size} bytes, not {PAGE}")
            }
            Error::Mismatch(addr) => {
                write!(f, "flash at {addr:#010x} doesn't read back as written. Try again.")
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<picoboot::Error> for Error {
    fn from(e: picoboot::Error) -> Self {
        Error::Picoboot(e)
    }
}

/// Connected to the boot ROM, with flash to ourselves (its USB drive ejected).
pub async fn prepare(picoboot: &mut Picoboot) -> Result<&mut Connection, Error> {
    let conn = picoboot.connect().await?;
    conn.set_exclusive_access(Access::ExclusiveAndEject).await?;
    conn.exit_xip().await?;
    let page = conn.target().flash_page_size() as usize;
    if page != PAGE {
        return Err(Error::PageSize(page));
    }
    Ok(conn)
}

/// Erase, write and check `image` (padded to whole pages), telling `progress` how
/// it goes. Settings are left alone.
pub async fn write(
    conn: &mut Connection,
    image: &Image,
    mut progress: impl FnMut(Step),
) -> Result<(), Error> {
    let sector = conn.target().flash_sector_size() as usize;
    let length = image.bytes.len().div_ceil(sector) * sector;
    progress(Step::Erasing);
    conn.flash_erase(image.base, length as u32).await?;
    let total = image.bytes.len();
    for (i, chunk) in image.bytes.chunks(CHUNK).enumerate() {
        conn.flash_write(image.base + (i * CHUNK) as u32, chunk).await?;
        progress(Step::Writing(i * CHUNK + chunk.len(), total));
    }
    for (i, chunk) in image.bytes.chunks(CHUNK).enumerate() {
        let addr = image.base + (i * CHUNK) as u32;
        let back = conn.flash_read(addr, chunk.len() as u32).await?;
        if back.get(..chunk.len()) != Some(chunk) {
            return Err(Error::Mismatch(addr));
        }
        progress(Step::Checking(i * CHUNK + chunk.len(), total));
    }
    Ok(())
}

/// Erase the settings area: the board starts as new, with a new key.
pub async fn erase_settings(conn: &mut Connection) -> Result<(), Error> {
    conn.flash_erase(SETTINGS_START, SETTINGS_SIZE).await?;
    Ok(())
}

/// Leave boot mode: run what's in flash.
pub async fn restart(conn: &mut Connection) -> Result<(), Error> {
    conn.reboot(Duration::from_millis(200)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_are_whole_pages() {
        assert_eq!(CHUNK % PAGE, 0);
    }
}
