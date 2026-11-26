//! Sounds, as short sequences of notes. The hardware side plays them.
//!
//! Each note fades out by itself over its length (on the board: synth envelope with
//! decay = length, sustain = 0), so there is no "note off".
//!
//! [`Player`] turns a [`Sound`] into notes at the right times; call
//! [`Player::poll`] every frame.

/// The sounds magicbar makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// Two rising notes: timer done.
    Chime,
    /// A short click: feedback when changing the volume, at the new volume.
    Pop,
    /// Three quick high beeps: the alarm, repeated while it rings.
    Alarm,
}

/// One note of a sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    /// When it starts, from the start of the sound.
    pub at_ms: u16,
    /// Pitch.
    pub freq_hz: u16,
    /// How long it takes to fade out.
    pub length_ms: u16,
}

impl Sound {
    /// The notes, in start order.
    pub fn notes(self) -> &'static [Note] {
        match self {
            // E6, then B6 (a fifth up).
            Sound::Chime => &[
                Note { at_ms: 0, freq_hz: 1319, length_ms: 400 },
                Note { at_ms: 160, freq_hz: 1976, length_ms: 700 },
            ],
            Sound::Pop => &[Note { at_ms: 0, freq_hz: 880, length_ms: 60 }],
            // A6, three times.
            Sound::Alarm => &[
                Note { at_ms: 0, freq_hz: 1760, length_ms: 110 },
                Note { at_ms: 150, freq_hz: 1760, length_ms: 110 },
                Note { at_ms: 300, freq_hz: 1760, length_ms: 110 },
            ],
        }
    }
}

/// Synth voices a player cycles through, so overlapping notes don't cut each other off.
pub const VOICES: usize = 4;

/// A note to start now, on `voice` (`0..VOICES`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Play {
    /// Synth voice.
    pub voice: usize,
    /// The note.
    pub note: Note,
}

/// Plays one sound at a time; starting another replaces it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Player {
    current: Option<(Sound, u64)>,
    /// Notes of the current sound already started.
    started: usize,
}

impl Player {
    /// Silent.
    pub const fn new() -> Self {
        Self { current: None, started: 0 }
    }

    /// Start `sound` now, replacing anything playing.
    pub fn start(&mut self, sound: Sound, now_ms: u64) {
        self.current = Some((sound, now_ms));
        self.started = 0;
    }

    /// Hand every note that is due to `play`.
    pub fn poll(&mut self, now_ms: u64, mut play: impl FnMut(Play)) {
        let Some((sound, start)) = self.current else {
            return;
        };
        let notes = sound.notes();
        while let Some(&note) = notes.get(self.started) {
            if now_ms < start + u64::from(note.at_ms) {
                return;
            }
            play(Play { voice: self.started % VOICES, note });
            self.started += 1;
        }
        self.current = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn played(player: &mut Player, now: u64) -> Vec<Play> {
        let mut out = Vec::new();
        player.poll(now, |p| out.push(p));
        out
    }

    #[test]
    fn notes_come_on_time() {
        let mut p = Player::new();
        assert!(played(&mut p, 0).is_empty(), "silent until started");
        p.start(Sound::Chime, 1000);
        let first = played(&mut p, 1000);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].voice, 0);
        assert!(played(&mut p, 1100).is_empty());
        let second = played(&mut p, 1160);
        assert_eq!((second.len(), second[0].voice), (1, 1));
        assert!(played(&mut p, 5000).is_empty(), "done");
    }

    #[test]
    fn late_poll_plays_everything_due() {
        let mut p = Player::new();
        p.start(Sound::Chime, 0);
        assert_eq!(played(&mut p, 1000).len(), Sound::Chime.notes().len());
    }

    #[test]
    fn restart_replaces() {
        let mut p = Player::new();
        p.start(Sound::Chime, 0);
        played(&mut p, 0);
        p.start(Sound::Chime, 50);
        assert_eq!(played(&mut p, 50).len(), 1, "starts from the first note again");
    }
}
