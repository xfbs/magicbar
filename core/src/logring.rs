//! A byte ring for log text: keeps the last `N` bytes, addressed by position.
//!
//! A position counts every byte ever pushed, so a reader can ask for "from position
//! P" and tell from the answer whether anything was overwritten since.

/// The last `N` bytes pushed.
#[derive(Debug)]
pub struct LogRing<const N: usize> {
    buf: [u8; N],
    /// Bytes ever pushed; the next goes at `written % N`.
    written: u64,
}

/// What [`LogRing::read`] copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chunk {
    /// Position of the first byte copied: later than asked for if that was overwritten.
    pub start: u64,
    /// Bytes copied.
    pub len: usize,
    /// Position after the newest byte.
    pub end: u64,
}

impl<const N: usize> Default for LogRing<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> LogRing<N> {
    /// Empty.
    pub const fn new() -> Self {
        Self { buf: [0; N], written: 0 }
    }

    /// Add bytes, overwriting the oldest when full.
    pub fn push(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.buf[(self.written % N as u64) as usize] = b;
            self.written += 1;
        }
    }

    /// Position after the newest byte.
    pub fn end(&self) -> u64 {
        self.written
    }

    /// Copy bytes from position `from` (or the oldest still kept) into `out`.
    pub fn read(&self, from: u64, out: &mut [u8]) -> Chunk {
        let oldest = self.written.saturating_sub(N as u64);
        let start = from.clamp(oldest, self.written);
        let len = out.len().min((self.written - start) as usize);
        for (i, slot) in out[..len].iter_mut().enumerate() {
            *slot = self.buf[((start + i as u64) % N as u64) as usize];
        }
        Chunk { start, len, end: self.written }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all<const N: usize>(ring: &LogRing<N>, from: u64) -> (u64, Vec<u8>) {
        let mut out = vec![0; 1000];
        let c = ring.read(from, &mut out);
        out.truncate(c.len);
        (c.start, out)
    }

    #[test]
    fn reads_what_was_pushed() {
        let mut ring = LogRing::<16>::new();
        ring.push(b"hello\n");
        assert_eq!(read_all(&ring, 0), (0, b"hello\n".to_vec()));
        assert_eq!(read_all(&ring, 2), (2, b"llo\n".to_vec()));
        assert_eq!(read_all(&ring, 6), (6, vec![]), "caught up");
        assert_eq!(read_all(&ring, 99), (6, vec![]), "from the future: nothing");
    }

    #[test]
    fn keeps_the_newest_when_full() {
        let mut ring = LogRing::<8>::new();
        ring.push(b"0123456789AB"); // 12 bytes into 8
        assert_eq!(ring.end(), 12);
        assert_eq!(read_all(&ring, 0), (4, b"456789AB".to_vec()), "oldest kept is position 4");
        assert_eq!(read_all(&ring, 10), (10, b"AB".to_vec()));
    }

    #[test]
    fn reads_in_pieces_across_the_wrap() {
        let mut ring = LogRing::<8>::new();
        ring.push(b"abcdefghijk");
        let mut out = [0u8; 3];
        let mut pos = 0;
        let mut got = Vec::new();
        loop {
            let c = ring.read(pos, &mut out);
            if c.len == 0 {
                break;
            }
            got.extend_from_slice(&out[..c.len]);
            pos = c.start + c.len as u64;
        }
        assert_eq!(got, b"defghijk");
    }
}
