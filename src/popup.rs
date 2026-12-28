//! A borderless popup with its own terminal covers the pane. Nothing is
//! written to the program in the pane while the user selects.
use crate::action;
use crate::labels::{self, Hint};
use crate::pattern;
use crate::scan::{scan, Layout, ESCAPES};
use crate::selection::{Decoder, Mode, Selection, Step};
use crate::style::Pen;
use crate::target::{Place, Target};
use crate::tmux::{self, Config, Request};
use crate::Result;
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Dim,
    Match,
    Selected,
}

/// Cells of one row that have the same look.
struct Range {
    start: usize,
    end: usize,
    look: Look,
}

struct Screen<'a> {
    styled: &'a str,
    cols: usize,
    rows: usize,
    config: &'a Config,
}

impl Screen<'_> {
    fn overlay(&self, look: Look) -> &str {
        match look {
            Look::Dim => &self.config.dim,
            Look::Match => &self.config.matched,
            Look::Selected => &self.config.selected,
        }
    }

    fn frame(&self, hints: &[Hint], selection: &Selection) -> String {
        let mut ranges: Vec<Vec<Range>> = (0..self.rows).map(|_| Vec::new()).collect();
        let mut occupied = vec![vec![false; self.cols]; self.rows];
        let mut badges = String::new();
        for (index, hint) in hints.iter().enumerate() {
            let look = if selection.selected.contains(&index) {
                Look::Selected
            } else if selection.is_open(index) {
                Look::Match
            } else {
                continue;
            };
            let style = match look {
                Look::Selected => &self.config.selected,
                _ => &self.config.hint,
            };
            for layout in &hint.places {
                let row = layout.position.row;
                let Some(x) = place_badge(layout, hint.code.len(), &mut occupied[row]) else {
                    continue;
                };
                for span in &layout.spans {
                    ranges[span.row].push(Range {
                        start: span.col,
                        end: span.col + span.width,
                        look,
                    });
                }
                let (y, x, code) = (row + 1, x + 1, &hint.code);
                let _ = write!(badges, "\x1b[{y};{x}H\x1b[0m{style}{code}");
            }
        }
        // Without autowrap, a wide glyph cannot push the rows apart.
        let mut out = String::from("\x1b[?25l\x1b[?7l");
        let mut pen = Pen::default();
        for (y, (row, ranges)) in self.styled.lines().zip(&mut ranges).enumerate() {
            ranges.sort_unstable_by_key(|range| range.start);
            // Clear first. The cursor stays on the last cell of a full row.
            let _ = write!(out, "\x1b[{};1H\x1b[0m\x1b[K", y + 1);
            self.paint_row(&mut out, row, ranges, &mut pen);
            for range in ranges.iter() {
                occupied[y][range.start..range.end].fill(true);
            }
        }
        out.push_str(&badges);
        self.paint_mode(&mut out, selection, &occupied);
        out.push_str("\x1b[0m");
        out
    }

    // Repeat only the text and its styles, never links or other controls.
    fn paint_row(&self, out: &mut String, row: &str, ranges: &[Range], pen: &mut Pen) {
        let mut ranges = ranges.iter().peekable();
        let mut col = 0;
        let mut last = 0;
        let mut painted = None;
        for escape in ESCAPES.captures_iter(row).map(Some).chain([None]) {
            let whole = escape.as_ref().and_then(|escape| escape.get(0));
            let end = whole.map_or(row.len(), |found| found.start());
            for glyph in row[last..end].graphemes(true) {
                if glyph.chars().any(char::is_control) {
                    continue;
                }
                while ranges.peek().is_some_and(|range| range.end <= col) {
                    ranges.next();
                }
                let look = ranges
                    .peek()
                    .filter(|range| range.start <= col)
                    .map_or(Look::Dim, |range| range.look);
                if painted != Some(look) {
                    out.push_str(&pen.sgr());
                    out.push_str(self.overlay(look));
                    painted = Some(look);
                }
                out.push_str(glyph);
                col += glyph.width();
            }
            if let (Some(escape), Some(found)) = (escape, whole) {
                if let Some(params) = escape.get(1).filter(|_| found.as_str().ends_with('m')) {
                    pen.apply(params.as_str());
                    painted = None;
                }
                last = found.end();
            }
        }
    }

    /// Show the mode near the bottom, but never over a hint.
    fn paint_mode(&self, out: &mut String, selection: &Selection, occupied: &[Vec<bool>]) {
        let tag = match selection.mode {
            Mode::Single => return,
            Mode::Open => " OPEN ".into(),
            Mode::Multi => format!(" MULTI {} ", selection.selected.len()),
        };
        let Some(right) = self.cols.checked_sub(tag.len()) else {
            return;
        };
        let place = (0..self.rows)
            .rev()
            .flat_map(|y| [(y, right), (y, 0)])
            .find(|&(y, x)| !occupied[y][x..x + tag.len()].contains(&true));
        if let Some((y, x)) = place {
            let (y, x) = (y + 1, x + 1);
            let _ = write!(out, "\x1b[{y};{x}H\x1b[0m{}{tag}", self.config.hint);
        }
    }
}

/// Prefer blank cells next to the target, then cover its start or its end.
///
/// A badge that touches the word on its right always belongs to that word.
fn place_badge(layout: &Layout, width: usize, used: &mut [bool]) -> Option<usize> {
    let left = layout.position.col;
    let right = left + layout.badge_width;
    let mut places = Vec::new();
    if layout.before >= width {
        places.push(left - width - usize::from(layout.before > width + 1));
    }
    if layout.after > width {
        places.push(right + usize::from(layout.after > width + 1));
    }
    let excess = width.saturating_sub(layout.badge_width);
    if excess == 0 {
        places.extend([left, right - width]);
    } else {
        // A badge that is longer than its target also covers blank cells. It
        // must not touch another word, so one more blank cell or the edge of
        // the screen follows on each side.
        let free_before = |cells| layout.before > cells || left == cells;
        let free_after = |cells| layout.after > cells || right + cells == used.len();
        places.extend(
            (0..=excess)
                .filter(|&cells| (cells == 0 || free_before(cells)) && free_after(excess - cells))
                .map(|cells| left - cells),
        );
    }
    let x = places
        .into_iter()
        .find(|&x| x + width <= used.len() && !used[x..x + width].contains(&true))?;
    used[x..x + width].fill(true);
    Some(x)
}

struct RawInput(libc::termios);

impl RawInput {
    fn enter() -> io::Result<Self> {
        // SAFETY: tcgetattr initializes the whole termios on success. Both
        // tcsetattr calls use that same tty and a valid termios value.
        unsafe {
            let mut original = std::mem::MaybeUninit::uninit();
            if libc::tcgetattr(0, original.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            let saved = original.assume_init();
            let mut raw = saved;
            libc::cfmakeraw(&mut raw);
            raw.c_cc[libc::VMIN] = 0;
            raw.c_cc[libc::VTIME] = 1;
            if libc::tcsetattr(0, libc::TCSANOW, &raw) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(saved))
        }
    }
}

impl Drop for RawInput {
    fn drop(&mut self) {
        let _ = io::stdout().write_all(b"\x1b[0m\x1b[?7h\x1b[?25h");
        // SAFETY: restore the attributes returned by tcgetattr on this PTY.
        unsafe {
            libc::tcsetattr(0, libc::TCSANOW, &self.0);
        }
    }
}

fn terminal_size() -> io::Result<(usize, usize)> {
    // SAFETY: winsize is plain data, and TIOCGWINSZ only writes to it.
    let size = unsafe {
        let mut size: libc::winsize = std::mem::zeroed();
        if libc::ioctl(1, libc::TIOCGWINSZ, &mut size) != 0 {
            return Err(io::Error::last_os_error());
        }
        size
    };
    Ok((size.ws_col.into(), size.ws_row.into()))
}

/// Let the user select. `None` means that nothing should happen.
fn select(screen: &Screen, hints: &[Hint]) -> Result<Option<Step>> {
    let mut selection = Selection::new(hints.iter().map(|hint| hint.code.clone()).collect());
    let _raw = RawInput::enter()?;
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut decoder = Decoder::default();
    let mut redraw = true;
    let mut last_key = Instant::now();
    loop {
        if redraw {
            output.write_all(screen.frame(hints, &selection).as_bytes())?;
            output.flush()?;
            redraw = false;
        }
        let mut bytes = [0u8; 64];
        let count = input.read(&mut bytes)?;
        if count > 0 {
            last_key = Instant::now();
        } else if last_key.elapsed() > TIMEOUT {
            return Ok(None);
        }
        for key in decoder.decode(&bytes[..count]) {
            match selection.press(key) {
                Step::Ignore => {}
                Step::Redraw => redraw = true,
                Step::Cancel => return Ok(None),
                done @ Step::Done(..) => return Ok(Some(done)),
            }
        }
    }
}

/// Run the whole selection, and return a message for the user.
pub fn run(tty: &str, pane: &str, request: &Request) -> Result<Option<String>> {
    let view = tmux::view(Some(tty), Some(pane))?;
    let config = tmux::config()?;
    let rules = pattern::compile(&config.patterns, request.patterns.as_deref())?;
    let place = Place::new(&view.cwd);
    let size = (view.cols, view.rows);
    let (capture, hits) = tmux::capture(&view, |capture| {
        scan(&capture.joined, &capture.plain, size, &rules, &place)
    })?;
    if hits.is_empty() {
        return Ok(Some("No targets found.".into()));
    }
    let (cols, rows) = terminal_size()?;
    if cols < view.cols || rows < view.rows {
        return Err("The popup does not fit over the pane.".into());
    }
    let hints = labels::assign(hits);
    let screen = Screen {
        styled: &capture.styled,
        cols: view.cols,
        rows: view.rows,
        config: &config,
    };
    let Some(Step::Done(verb, indices)) = select(&screen, &hints)? else {
        return Ok(None);
    };
    let targets: Vec<&Target> = indices.iter().map(|&index| &hints[index].target).collect();
    action::run(verb, &targets, request.action.as_deref(), &view, &place)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Position, Span};

    fn config() -> Config {
        Config {
            hint: "<hint>".into(),
            matched: "<match>".into(),
            selected: "<selected>".into(),
            dim: "<dim>".into(),
            patterns: Vec::new(),
        }
    }

    fn paint(row: &str, ranges: &[(usize, usize)]) -> String {
        let config = config();
        let screen = Screen {
            styled: "",
            cols: 80,
            rows: 1,
            config: &config,
        };
        let ranges: Vec<Range> = ranges
            .iter()
            .map(|&(start, end)| Range {
                start,
                end,
                look: Look::Match,
            })
            .collect();
        let mut out = String::new();
        screen.paint_row(&mut out, row, &ranges, &mut Pen::default());
        out
    }

    #[test]
    fn text_keeps_its_style_and_alignment_but_not_its_links() {
        let row = "Ａ \x1b[36m\x1b]8;;https://example.org\x1b\\docs\x1b]8;;\x1b\\.";
        assert_eq!(
            paint(row, &[(3, 7)]),
            "\x1b[0m<dim>Ａ \x1b[0;36m<match>docs\x1b[0;36m<dim>."
        );
    }

    #[test]
    fn a_match_starts_after_combining_marks_and_joined_emoji() {
        let prefix = "e\u{301} \u{1f469}\u{200d}\u{1f4bb} ";
        assert_eq!(
            paint(&format!("{prefix}link."), &[(5, 9)]),
            format!("\x1b[0m<dim>{prefix}\x1b[0m<match>link\x1b[0m<dim>.")
        );
    }

    #[test]
    fn badges_use_blank_cells_and_never_overlap() {
        let layout = |col, before, after| Layout {
            position: Position { row: 0, col },
            badge_width: 4,
            spans: vec![Span {
                row: 0,
                col,
                width: 4,
            }],
            before,
            after,
        };
        let alone = |layout: Layout| place_badge(&layout, 1, &mut [false; 12]);
        assert_eq!(alone(layout(4, 3, 0)), Some(2));
        assert_eq!(alone(layout(4, 2, 0)), Some(3));
        assert_eq!(alone(layout(4, 1, 0)), Some(3));
        assert_eq!(alone(layout(0, 0, 3)), Some(5));
        assert_eq!(alone(layout(0, 0, 2)), Some(4));
        // In the only blank cell, it would seem to belong to the next word.
        assert_eq!(alone(layout(0, 0, 1)), Some(0));

        let long = |layout: Layout| place_badge(&layout, 5, &mut [false; 12]);
        assert_eq!(long(layout(0, 0, 1)), None);
        assert_eq!(long(layout(0, 0, 2)), Some(0));
        assert_eq!(long(layout(1, 1, 1)), Some(0));
        assert_eq!(long(layout(3, 2, 1)), Some(2));
        assert_eq!(long(layout(3, 1, 1)), None);
        assert_eq!(long(layout(7, 1, 1)), Some(7));

        let mut used = [false; 12];
        assert_eq!(place_badge(&layout(6, 1, 0), 1, &mut used), Some(5));
        assert_eq!(place_badge(&layout(6, 1, 0), 1, &mut used), Some(6));
        assert_eq!(place_badge(&layout(6, 1, 0), 1, &mut used), Some(9));
        assert_eq!(place_badge(&layout(6, 1, 0), 1, &mut used), None);
    }
}
