//! tmux style strings, and the SGR state of captured pane text.
use crate::Result;
use std::fmt::Write as _;

const COLORS: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

/// SGR parameters for a color. `base` is 30, 40 or 50 for text, background
/// and underline. The underline has no short form for the named colors.
fn color(name: &str, base: u8) -> Option<String> {
    let extended = base + 8;
    if matches!(name, "default" | "terminal") {
        return Some((base + 9).to_string());
    }
    if let Some(hex) = name.strip_prefix('#') {
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let part = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
        let (red, green, blue) = (part(0)?, part(2)?, part(4)?);
        return Some(format!("{extended};2;{red};{green};{blue}"));
    }
    let number = name
        .strip_prefix("colour")
        .or_else(|| name.strip_prefix("color"));
    if let Some(number) = number {
        return Some(format!("{extended};5;{}", number.parse::<u8>().ok()?));
    }
    let (plain, bright) = match name.strip_prefix("bright") {
        Some(plain) => (plain, true),
        None => (name, false),
    };
    let index = COLORS.iter().position(|&c| c == plain)? as u8;
    Some(match (base, bright) {
        (50, _) => format!("58;5;{}", index + if bright { 8 } else { 0 }),
        (_, true) => (base + 60 + index).to_string(),
        (_, false) => (base + index).to_string(),
    })
}

fn attribute(name: &str) -> Option<&'static str> {
    Some(match name {
        "bold" | "bright" => "1",
        "dim" => "2",
        "italics" => "3",
        "underscore" => "4",
        "double-underscore" => "4:2",
        "curly-underscore" => "4:3",
        "dotted-underscore" => "4:4",
        "dashed-underscore" => "4:5",
        "blink" => "5",
        "reverse" => "7",
        "hidden" => "8",
        "strikethrough" => "9",
        "overline" => "53",
        _ => return None,
    })
}

/// Translate a tmux style such as `fg=black,bg=yellow,bold` to an escape
/// sequence that adds to the current style.
pub fn parse(option: &str, style: &str) -> Result<String> {
    let mut params = Vec::new();
    for word in style.split([',', ' ']).filter(|word| !word.is_empty()) {
        let param = match word.split_once('=') {
            Some(("fg", name)) => color(name, 30),
            Some(("bg", name)) => color(name, 40),
            Some(("us", name)) => color(name, 50),
            Some(_) => None,
            None if matches!(word, "none" | "default") => continue,
            None => attribute(word).map(String::from),
        };
        params.push(param.ok_or_else(|| format!("Invalid style \"{word}\" in {option}."))?);
    }
    if params.is_empty() {
        return Ok(String::new());
    }
    Ok(format!("\x1b[{}m", params.join(";")))
}

/// The style of the pane text at one position. tmux sends only the changes,
/// so an overlay can end only when the complete style is known.
#[derive(Default)]
pub struct Pen {
    attributes: Vec<String>,
    colors: [String; 3],
}

impl Pen {
    /// Apply the parameters of one SGR sequence.
    pub fn apply(&mut self, params: &str) {
        let mut params = params.split(';');
        while let Some(param) = params.next() {
            let code = param.split(':').next().unwrap_or_default();
            let slot = match code.parse::<u8>().unwrap_or(0) {
                0 => {
                    *self = Self::default();
                    continue;
                }
                30..=39 | 90..=97 => 0,
                40..=49 | 100..=107 => 1,
                58 | 59 => 2,
                _ => {
                    self.attributes.push(param.into());
                    continue;
                }
            };
            let mut value = param.to_owned();
            if matches!(param, "38" | "48" | "58") {
                let kind = params.next().unwrap_or_default();
                let _ = write!(value, ";{kind}");
                for part in params.by_ref().take(if kind == "2" { 3 } else { 1 }) {
                    let _ = write!(value, ";{part}");
                }
            }
            self.colors[slot] = value;
        }
    }

    /// A sequence that sets exactly this style.
    pub fn sgr(&self) -> String {
        let mut out = String::from("\x1b[0");
        for param in self.attributes.iter().chain(&self.colors) {
            if !param.is_empty() {
                let _ = write!(out, ";{param}");
            }
        }
        out.push('m');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tmux_styles() {
        for (style, want) in [
            ("fg=black,bg=yellow,bold", "\x1b[30;43;1m"),
            ("fg=brightred bg=colour240", "\x1b[91;48;5;240m"),
            (
                "fg=#ff8000,us=red,curly-underscore",
                "\x1b[38;2;255;128;0;58;5;1;4:3m",
            ),
            ("bg=default", "\x1b[49m"),
            ("none", ""),
            ("", ""),
        ] {
            assert_eq!(parse("@x", style).unwrap(), want, "{style}");
        }
        for style in ["fg=mauve", "fg=#12345", "bg=colour256", "shiny", "hg=red"] {
            let error = parse("@x", style).unwrap_err().to_string();
            assert!(error.contains(style) && error.contains("@x"), "{error}");
        }
    }

    #[test]
    fn pen_keeps_only_the_latest_color() {
        let mut pen = Pen::default();
        for params in ["1", "38;5;4", "48;2;1;2;3", "31", "4:3"] {
            pen.apply(params);
        }
        assert_eq!(pen.sgr(), "\x1b[0;1;4:3;31;48;2;1;2;3m");
        pen.apply("0;7");
        assert_eq!(pen.sgr(), "\x1b[0;7m");
        pen.apply("");
        assert_eq!(pen.sgr(), "\x1b[0m");
    }
}
