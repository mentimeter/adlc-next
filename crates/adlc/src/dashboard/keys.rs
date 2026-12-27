//! Incremental terminal key decoding, independent of the terminal reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Escape,
    Backspace,
    Interrupt,
    Char(char),
}

#[derive(Default)]
pub struct Decoder {
    pending: Vec<u8>,
    discard_csi: bool,
    queued: Option<Key>,
}

impl Decoder {
    pub fn push(&mut self, byte: u8) -> Option<Key> {
        if byte == 3 {
            self.pending.clear();
            self.discard_csi = false;
            return Some(Key::Interrupt);
        }
        let final_byte = (0x40..=0x7e).contains(&byte);
        if self.discard_csi {
            if final_byte {
                self.discard_csi = false;
            }
            return None;
        }
        if self.pending.first() == Some(&27) {
            if self.pending.len() == 1 {
                if matches!(byte, b'[' | b'O') {
                    self.pending.push(byte);
                    return None;
                }
                // Escape followed quickly by an ordinary key is two keys.
                self.pending.clear();
                self.queued = self.push(byte);
                return Some(Key::Escape);
            }
            if self.pending[1] == b'[' {
                // Retain at most 16 bytes and discard an overlong CSI through
                // its final byte, so parameters never become commands.
                if self.pending.len() >= 16 {
                    self.pending.clear();
                    self.discard_csi = !final_byte;
                    return None;
                }
                if !final_byte {
                    self.pending.push(byte);
                    return None;
                }
                self.pending.clear();
            } else {
                // SS3 sequences consist of ESC, O and one final byte.
                self.pending.clear();
            }
            return match byte {
                b'A' => Some(Key::Up),
                b'B' => Some(Key::Down),
                b'C' => Some(Key::Right),
                b'D' => Some(Key::Left),
                _ => None,
            };
        }
        if byte == 27 && self.pending.is_empty() {
            self.pending.push(byte);
            return None;
        }
        if self.pending.is_empty() {
            match byte {
                b'\r' | b'\n' => return Some(Key::Enter),
                8 | 127 => return Some(Key::Backspace),
                0..=31 => return None,
                _ => {}
            }
        }
        self.pending.push(byte);
        match std::str::from_utf8(&self.pending) {
            Ok(s) => {
                let ch = s.chars().next();
                self.pending.clear();
                ch.map(Key::Char)
            }
            Err(e) if e.error_len().is_none() && self.pending.len() < 4 => None,
            Err(_) => {
                self.pending.clear();
                None
            }
        }
    }

    /// The second key of a pair that `push` decoded from one byte.
    pub fn queued(&mut self) -> Option<Key> {
        self.queued.take()
    }

    /// An isolated Escape is emitted when the terminal read times out.
    pub fn timeout(&mut self) -> Option<Key> {
        if self.pending == [27] {
            self.pending.clear();
            Some(Key::Escape)
        } else {
            None
        }
    }
}
