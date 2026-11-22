//! Incremental terminal key decoding, independent of the terminal reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Escape,
    Backspace,
    Interrupt,
    Char(char),
}

#[derive(Default)]
pub struct Decoder {
    pending: Vec<u8>,
}

impl Decoder {
    pub fn push(&mut self, byte: u8) -> Option<Key> {
        if byte == 3 {
            self.pending.clear();
            return Some(Key::Interrupt);
        }
        if self.pending.first() == Some(&27) {
            self.pending.push(byte);
            return match self.pending.as_slice() {
                [27, b'['] | [27, b'O'] => None,
                [27, b'[' | b'O', b'A'] => {
                    self.pending.clear();
                    Some(Key::Up)
                }
                [27, b'[' | b'O', b'B'] => {
                    self.pending.clear();
                    Some(Key::Down)
                }
                _ => {
                    self.pending.clear();
                    Some(Key::Escape)
                }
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
