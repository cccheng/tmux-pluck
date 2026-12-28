//! The input state machine. It knows codes and keys, not tmux or the screen.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Key {
    Letter(char),
    Open,
    Multi,
    Accept,
    Paste,
    Backspace,
    Cancel,
    Other,
}

impl Key {
    fn from_byte(byte: u8) -> Self {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' => Self::Letter(char::from(byte)),
            b';' => Self::Open,
            b'\t' => Self::Multi,
            b'\r' | b'\n' => Self::Accept,
            b' ' => Self::Paste,
            8 | 127 => Self::Backspace,
            3 | 0x1b => Self::Cancel,
            _ => Self::Other,
        }
    }
}

/// Splits the input into keys. An escape sequence is one key, also when it
/// arrives in two reads.
#[derive(Default)]
pub enum Decoder {
    #[default]
    Ground,
    Escape,
    Sequence,
}

impl Decoder {
    /// Decode one read. An empty read means that no more input is waiting.
    pub fn decode(&mut self, input: &[u8]) -> Vec<Key> {
        let mut keys = Vec::new();
        for &byte in input {
            match (&self, byte) {
                (Self::Ground, 0x1b) => *self = Self::Escape,
                (Self::Ground, _) => keys.push(Key::from_byte(byte)),
                (Self::Escape, b'[' | b'O') => *self = Self::Sequence,
                (Self::Escape, _) => {
                    *self = Self::Ground;
                    keys.extend([Key::Cancel, Key::from_byte(byte)]);
                }
                (Self::Sequence, b'@'..=b'~') => {
                    *self = Self::Ground;
                    keys.push(Key::Other);
                }
                (Self::Sequence, _) => {}
            }
        }
        if input.is_empty() {
            if let Self::Escape = std::mem::take(self) {
                keys.push(Key::Cancel);
            }
        }
        keys
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verb {
    Copy,
    Paste,
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Single,
    Open,
    Multi,
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Ignore,
    Redraw,
    Cancel,
    Done(Verb, Vec<usize>),
}

pub struct Selection {
    codes: Vec<String>,
    typed: String,
    pub mode: Mode,
    /// Indices of the codes, in the order of the selection.
    pub selected: Vec<usize>,
}

impl Selection {
    pub fn new(codes: Vec<String>) -> Self {
        Self {
            codes,
            typed: String::new(),
            mode: Mode::Single,
            selected: Vec::new(),
        }
    }

    pub fn is_open(&self, index: usize) -> bool {
        self.matches(index, &self.typed)
    }

    // Shift is part of what was typed, but not part of the code.
    fn matches(&self, index: usize, typed: &str) -> bool {
        self.codes[index].starts_with(&typed.to_ascii_lowercase())
    }

    pub fn press(&mut self, key: Key) -> Step {
        match key {
            Key::Letter(letter) => self.letter(letter),
            Key::Open if self.mode != Mode::Multi => {
                self.switch(Mode::Open);
                Step::Redraw
            }
            Key::Multi => {
                self.switch(Mode::Multi);
                Step::Redraw
            }
            Key::Accept => self.finish(Verb::Copy),
            Key::Paste => self.finish(Verb::Paste),
            Key::Backspace => {
                if self.typed.pop().is_some() {
                    Step::Redraw
                } else if self.mode == Mode::Open {
                    self.mode = Mode::Single;
                    Step::Redraw
                } else {
                    Step::Ignore
                }
            }
            Key::Cancel => Step::Cancel,
            Key::Open | Key::Other => Step::Ignore,
        }
    }

    // The same key leaves the mode again.
    fn switch(&mut self, mode: Mode) {
        self.mode = if self.mode == mode {
            Mode::Single
        } else {
            mode
        };
        self.typed.clear();
        self.selected.clear();
    }

    fn letter(&mut self, letter: char) -> Step {
        let typed = format!("{}{letter}", self.typed);
        let Some(index) = (0..self.codes.len()).find(|&i| self.matches(i, &typed)) else {
            return Step::Ignore;
        };
        if self.codes[index].len() > typed.len() {
            self.typed = typed;
            return Step::Redraw;
        }
        self.typed.clear();
        match self.mode {
            Mode::Multi => {
                match self.selected.iter().position(|&i| i == index) {
                    Some(at) => drop(self.selected.remove(at)),
                    None => self.selected.push(index),
                }
                Step::Redraw
            }
            Mode::Open => Step::Done(Verb::Open, vec![index]),
            Mode::Single if typed.contains(|c: char| c.is_ascii_uppercase()) => {
                Step::Done(Verb::Paste, vec![index])
            }
            Mode::Single => Step::Done(Verb::Copy, vec![index]),
        }
    }

    fn finish(&mut self, verb: Verb) -> Step {
        if self.selected.is_empty() {
            return Step::Ignore;
        }
        Step::Done(verb, std::mem::take(&mut self.selected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(keys: &str) -> Step {
        let codes = ["a", "s", "da", "ds"].map(String::from).to_vec();
        let mut selection = Selection::new(codes);
        let mut last = Step::Ignore;
        let mut decoder = Decoder::default();
        for read in [keys.as_bytes(), &[]] {
            for key in decoder.decode(read) {
                last = selection.press(key);
            }
        }
        last
    }

    #[test]
    fn a_hint_copies_shift_pastes_and_semicolon_opens() {
        for (keys, want) in [
            ("a", Step::Done(Verb::Copy, vec![0])),
            ("da", Step::Done(Verb::Copy, vec![2])),
            ("S", Step::Done(Verb::Paste, vec![1])),
            ("DS", Step::Done(Verb::Paste, vec![3])),
            ("dS", Step::Done(Verb::Paste, vec![3])),
            (";s", Step::Done(Verb::Open, vec![1])),
            (";S", Step::Done(Verb::Open, vec![1])),
            (";;s", Step::Done(Verb::Copy, vec![1])),
            (";\x7fs", Step::Done(Verb::Copy, vec![1])),
        ] {
            assert_eq!(press(keys), want, "{keys:?}");
        }
    }

    #[test]
    fn multiple_targets_keep_the_order_of_the_selection() {
        for (keys, want) in [
            ("\tdsa\r", Step::Done(Verb::Copy, vec![3, 0])),
            ("\tdsA ", Step::Done(Verb::Paste, vec![3, 0])),
            ("\tasa\r", Step::Done(Verb::Copy, vec![1])),
            ("\taa\r", Step::Ignore),
            ("\t\r", Step::Ignore),
            ("\ta;\r", Step::Done(Verb::Copy, vec![0])),
            ("\ta\ts", Step::Done(Verb::Copy, vec![1])),
        ] {
            assert_eq!(press(keys), want, "{keys:?}");
        }
    }

    #[test]
    fn a_wrong_key_does_not_close_the_hints() {
        for (keys, want) in [
            ("x", Step::Ignore),
            ("dx", Step::Ignore),
            ("dxs", Step::Done(Verb::Copy, vec![3])),
            ("d\x7fs", Step::Done(Verb::Copy, vec![1])),
            ("\x7f", Step::Ignore),
            ("\r", Step::Ignore),
            ("\x1b[A", Step::Ignore),
            ("\x1bOP", Step::Ignore),
            ("\x1b[1;5", Step::Ignore),
            ("\x1b[1;5Aa", Step::Done(Verb::Copy, vec![0])),
            ("\u{4e2d}", Step::Ignore),
            ("\x1b", Step::Cancel),
            ("\x03", Step::Cancel),
        ] {
            assert_eq!(press(keys), want, "{keys:?}");
        }
    }

    #[test]
    fn an_escape_sequence_can_arrive_in_two_reads() {
        let sequence = b"\x1b[1;2A";
        for split in 1..sequence.len() {
            let mut decoder = Decoder::default();
            let (first, second) = sequence.split_at(split);
            assert_eq!(decoder.decode(first), []);
            assert_eq!(decoder.decode(second), [Key::Other]);
            assert_eq!(decoder.decode(b"a"), [Key::Letter('a')]);
        }
        let mut decoder = Decoder::default();
        assert_eq!(decoder.decode(b"\x1b"), []);
        assert_eq!(decoder.decode(b""), [Key::Cancel]);
        assert_eq!(decoder.decode(b""), []);
    }
}
