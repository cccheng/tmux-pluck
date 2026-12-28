//! Find the targets in a captured screen and measure their cells.
use crate::pattern::{Family, Rule};
use crate::target::{file_uri_path, unquote_git, Kind, Place, Target};
use regex::Regex;
use std::borrow::Cow;
use std::ops::Range;
use std::sync::LazyLock;
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub row: usize,
    pub col: usize,
    pub width: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub row: usize,
    pub col: usize,
}

/// The cells of one hit, and the blank cells next to it.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub position: Position,
    pub badge_width: usize,
    pub spans: Vec<Span>,
    pub before: usize,
    pub after: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub target: Target,
    pub layout: Layout,
}

/// SGR and other control sequences, and OSC 8 links with their URI.
pub static ESCAPES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\x1b(?:\[([0-?]*)[ -/]*[@-~]|\]8;[^;\x07\x1b]*;(?<uri>[^\x07\x1b]*)(?:\x07|\x1b\\))",
    )
    .unwrap()
});

// Japanese prose can start immediately after a URL. A browser may already
// have escaped the opening parenthesis when the URL is pasted back.
fn before_url_note(raw: &str) -> &str {
    static OPEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(https?://[^?#]+?)(?:（|%ef%bc%88)").unwrap());
    let Some(captures) = OPEN.captures(raw) else {
        return raw;
    };
    let base = captures.get(1).unwrap().as_str();
    let suffix = &raw[base.len()..];
    // Keep balanced parentheses in names like "資料（案）.pdf". A numbered
    // pull request ends at its number even for a short note like "（BE）".
    let pull = base
        .trim_end_matches('/')
        .rsplit_once("/pull/")
        .is_some_and(|(_, id)| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()));
    if !pull && (suffix.contains('）') || suffix.to_ascii_lowercase().contains("%ef%bc%89")) {
        return raw;
    }
    base
}

fn clean_url<'a>(prefix: &str, raw: &'a str) -> &'a str {
    let mut s =
        before_url_note(raw).trim_end_matches(['.', ',', '!', ';', ':', '\u{201d}', '\u{2019}']);
    if prefix.ends_with('\'') {
        s = s.strip_suffix('\'').unwrap_or(s);
    }
    for (left, right) in [('(', ')'), ('[', ']'), ('{', '}'), ('\u{ff08}', '\u{ff09}')] {
        let extra = s
            .matches(right)
            .count()
            .saturating_sub(s.matches(left).count());
        // An unwrapped URL may legitimately use ')' as its query value.
        let mut trim = if prefix.ends_with(left) {
            extra.min(1)
        } else {
            extra
        };
        while trim > 0 && s.ends_with(right) {
            let inner = s.strip_suffix(right).unwrap();
            if right == ')' && inner.ends_with('=') && !prefix.ends_with(left) {
                break;
            }
            s = inner;
            trim -= 1;
        }
    }
    s
}

fn decode(raw: &str) -> (String, Vec<(usize, usize, String)>) {
    let mut text = String::with_capacity(raw.len());
    let mut spans = Vec::new();
    let mut link: Option<(usize, &str)> = None;
    let mut last = 0;
    for cap in ESCAPES.captures_iter(raw) {
        let m = cap.get(0).unwrap();
        text.push_str(&raw[last..m.start()]);
        if let Some(uri) = cap.name("uri") {
            if let Some((start, url)) = link.take() {
                if start < text.len() {
                    spans.push((start, text.len(), url.to_owned()));
                }
            }
            let url = uri.as_str();
            // An empty URI ends a link.
            if url.contains(':') {
                link = Some((text.len(), url));
            }
        }
        last = m.end();
    }
    text.push_str(&raw[last..]);
    if let Some((start, url)) = link {
        if start < text.len() {
            spans.push((start, text.len(), url.into()));
        }
    }
    (text, spans)
}

/// The part of a joined line that is on one row of the screen.
struct Part {
    row: usize,
    start: usize,
    end: usize,
}

fn blank(text: &str) -> bool {
    text.bytes().all(|byte| byte == b' ')
}

/// Divide a joined line into its rows, from `rows[row]` on.
fn split_rows(text: &str, rows: &[&str], mut row: usize) -> Option<Vec<Part>> {
    let mut parts = Vec::new();
    let mut start = 0;
    loop {
        let shown = *rows.get(row)?;
        let solid = shown.trim_end_matches(' ');
        let rest = text[start..].strip_prefix(solid)?;
        // If a wide glyph does not fit at the right edge, it leaves a blank
        // cell. Only the row has it, not the joined line.
        let spaces = rest.len() - rest.trim_start_matches(' ').len();
        let end = start + solid.len() + spaces.min(shown.len() - solid.len());
        parts.push(Part { row, start, end });
        if end == text.len() {
            return Some(parts);
        }
        if end == start {
            return None;
        }
        start = end;
        row += 1;
    }
}

// A joined line can span multiple screen rows. Only the visible label is
// measured, even when the embedded URI has a different length.
struct Line<'a> {
    text: &'a str,
    parts: Vec<Part>,
    cols: usize,
}

impl Line<'_> {
    fn hit(&self, start: usize, end: usize, target: &str, kind: Kind) -> Option<Hit> {
        if target.is_empty() || target.len() > 8192 || target.chars().any(char::is_control) {
            return None;
        }
        let first = self.parts.partition_point(|part| part.start <= start) - 1;
        let part = &self.parts[first];
        let prefix = &self.text[part.start..start];
        let (y, col) = (part.row, prefix.width());
        if col >= self.cols {
            return None;
        }
        // Build one underline per physical row from the visible label.
        // Its bytes need not match the URI of an embedded OSC 8 link.
        let mut spans = Vec::new();
        for part in &self.parts[first..] {
            let left = if part.row == y { col } else { 0 };
            let (lo, hi) = (start.max(part.start), end.min(part.end));
            if lo < hi {
                let width = self.text[lo..hi].width().min(self.cols - left);
                if width > 0 {
                    spans.push(Span {
                        row: part.row,
                        col: left,
                        width,
                    });
                }
            }
        }
        let head = spans.first().filter(|s| s.row == y)?;

        let mut width = head.width;
        let before = prefix.bytes().rev().take_while(|&b| b == b' ').count();
        let after = if end > part.end {
            0
        } else {
            let suffix = &self.text[end..part.end];
            let (skip, space) = trailing_space(suffix, self.cols.saturating_sub(col + width));
            width += skip;
            space
        };
        Some(Hit {
            target: Target {
                kind,
                value: target.into(),
            },
            layout: Layout {
                position: Position { row: y, col },
                badge_width: width,
                spans,
                before,
                after,
            },
        })
    }
}

// A badge may occupy the gap following punctuation. The underline ends
// at the actual match, so punctuation is never highlighted or copied.
fn trailing_space(suffix: &str, remaining: usize) -> (usize, usize) {
    if blank(suffix) {
        return (0, remaining);
    }
    let rest = suffix.trim_start_matches([
        ')', ']', '}', ',', '.', '!', ';', ':', '"', '\'', '\u{3002}', '\u{ff09}', '\u{300d}',
        '\u{3001}', '\u{201d}', '\u{2019}',
    ]);
    let skip = suffix[..suffix.len() - rest.len()].width();
    let gap = if blank(rest) {
        remaining.saturating_sub(skip)
    } else {
        rest.bytes().take_while(|&b| b == b' ').count()
    };
    if skip <= 5 && gap >= 2 {
        (skip, gap)
    } else {
        (0, suffix.bytes().take_while(|&b| b == b' ').count())
    }
}

fn overlaps(claims: &[Range<usize>], range: &Range<usize>) -> bool {
    claims
        .iter()
        .any(|claim| range.start < claim.end && claim.start < range.end)
}

/// Where the visible text of a link stands for the target, and the target.
fn link_target(text: &str, label: Range<usize>, uri: &str, url: &Regex) -> (usize, String, Kind) {
    if let Some(path) = file_uri_path(uri) {
        return (label.end, path, Kind::Path);
    }
    // An auto-linker may escape the note in its OSC 8 URI but show
    // literal text. Never trim the destination behind a named link.
    let shown = &text[label.clone()];
    if shown == uri || before_url_note(shown) == before_url_note(uri) {
        let raw = url
            .find(uri)
            .filter(|m| m.start() == 0)
            .map_or(uri, |m| m.as_str());
        let target = clean_url(&text[..label.start], raw);
        return (label.start + target.len(), target.into(), Kind::Url);
    }
    (label.end, uri.into(), Kind::Url)
}

/// Where a path that Git printed is in `raw`, and the path itself.
fn git_path(raw: &str, kind: Kind) -> Option<(usize, Cow<'_, str>)> {
    // The patterns of a diff include the prefix "a/" or "b/".
    let prefix = if kind == Kind::TreePath { 2 } else { 0 };
    if raw.starts_with('"') {
        let path = unquote_git(raw)?.get(prefix..)?.to_owned();
        return Some((0, path.into()));
    }
    Some((prefix, raw[prefix..].into()))
}

/// Find the hits of one joined line. An earlier rule wins an overlap.
fn scan_line(
    line: &Line,
    links: &[(usize, usize, String)],
    rules: &[Rule],
    place: &Place,
    hits: &mut Vec<(usize, Hit)>,
) {
    let text = line.text;
    // The ranges of the active rules, then the ranges of the shields.
    let mut taken: [Vec<Range<usize>>; 2] = [Vec::new(), Vec::new()];
    for (rank, rule) in rules.iter().enumerate() {
        let own = usize::from(rule.shield);
        let mut add = |start, end, target: &str, kind| {
            if rule.shield {
                return;
            }
            if let Some(hit) = line.hit(start, end, target, kind) {
                hits.push((rank, hit));
            }
        };
        if rule.family == Family::Url {
            for (start, end, uri) in links {
                if !overlaps(&taken[own], &(*start..*end)) {
                    taken[own].push(*start..*end);
                    let (end, target, kind) = link_target(text, *start..*end, uri, &rule.regex);
                    add(*start, end, &target, kind);
                }
            }
        }
        let named = rule.regex.capture_names().flatten().any(|n| n == "match");
        for found in rule.regex.captures_iter(text) {
            let whole = found.get(0).unwrap();
            let part = if named {
                found.name("match")
            } else {
                Some(whole)
            };
            let Some(part) = part else {
                continue;
            };
            let claim = if rule.whole { whole } else { part }.range();
            if claim.is_empty()
                || overlaps(&taken[own], &claim)
                || (rule.family == Family::Path && overlaps(&taken[1], &claim))
            {
                continue;
            }
            let raw = part.as_str();
            let (skip, target) = match rule.family {
                Family::Url => (0, clean_url(&text[..part.start()], raw).into()),
                Family::Path => match place.candidate(raw) {
                    Some((skip, path)) => (skip, path.into()),
                    None => continue,
                },
                Family::Git if rule.kind != Kind::Text => match git_path(raw, rule.kind) {
                    Some(found) => found,
                    None => continue,
                },
                _ => (0, Cow::from(raw)),
            };
            taken[own].push(claim);
            let start = part.start() + skip;
            // The text of a quoted path differs from the path.
            let end = match raw[skip..].starts_with(&*target) {
                true => start + target.len(),
                false => part.end(),
            };
            add(start, end, &target, rule.kind);
        }
    }
}

/// Find all hits on a screen of `cols` by `height` cells.
///
/// The second, unjoined capture supplies exact row boundaries even when a wide
/// glyph was wrapped one cell early. `None` means that the captures differ.
pub fn scan(
    joined: &str,
    physical: &str,
    (cols, height): (usize, usize),
    rules: &[Rule],
    place: &Place,
) -> Option<Vec<Hit>> {
    let rows: Vec<&str> = physical.split_terminator('\n').collect();
    if rows.len() != height || cols == 0 {
        return None;
    }
    let mut hits = Vec::new();
    let mut row = 0;
    for raw in joined.split_terminator('\n') {
        let (text, links) = decode(raw);
        // An erased row after a soft wrap has no trace in the joined line.
        let parts = loop {
            match split_rows(&text, &rows, row) {
                Some(parts) => break parts,
                None if blank(rows.get(row)?) => row += 1,
                None => return None,
            }
        };
        row += parts.len();
        let line = Line {
            text: &text,
            parts,
            cols,
        };
        scan_line(&line, &links, rules, place, &mut hits);
    }
    if !rows[row..].iter().all(|row| blank(row)) {
        return None;
    }
    hits.sort_by_key(|(rank, hit)| (*rank, hit.layout.position));
    Some(hits.into_iter().map(|(_, hit)| hit).collect())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::pattern::compile;
    use std::path::Path;

    fn scan(joined: &str, physical: &str, cols: usize, height: usize) -> Option<Vec<Hit>> {
        let place = Place::new(Path::new("/nonexistent"));
        super::scan(
            joined,
            physical,
            (cols, height),
            &compile(&[], None).unwrap(),
            &place,
        )
    }
    pub fn scan_text(text: &str) -> Vec<Hit> {
        scan(text, text, 180, text.lines().count()).unwrap()
    }
    fn found(text: &str, custom: &[(&str, &str)], only: Option<&str>) -> Vec<(Kind, String)> {
        let custom: Vec<_> = custom
            .iter()
            .map(|(n, p)| (n.to_string(), p.to_string()))
            .collect();
        let place = Place::new(Path::new(env!("CARGO_MANIFEST_DIR")));
        let rules = compile(&custom, only).unwrap();
        let size = (180, text.lines().count());
        let hits = super::scan(text, text, size, &rules, &place).unwrap();
        hits.into_iter()
            .map(|h| (h.target.kind, h.target.value))
            .collect()
    }
    fn sample(line: &str) -> Vec<Hit> {
        scan(&format!("{line}\n"), &format!("{line}\n"), 180, 1).unwrap()
    }
    fn spans(hit: &Hit) -> Vec<(usize, usize, usize)> {
        hit.layout
            .spans
            .iter()
            .map(|s| (s.col, s.row, s.width))
            .collect()
    }

    #[test]
    fn prose_and_markdown() {
        for (line, want) in [
            ("(https://e.org/Foo_(Bar)).", "https://e.org/Foo_(Bar)"),
            ("[link](https://e.org/Foo_(Bar))", "https://e.org/Foo_(Bar)"),
            (
                "See \u{ff08}https://e.org/guide\u{ff09}\u{3002}",
                "https://e.org/guide",
            ),
            ("'https://e.org/it's'", "https://e.org/it's"),
            ("https://e.org/?q=)", "https://e.org/?q=)"),
            ("(https://e.org/?q=))", "https://e.org/?q=)"),
            (
                "http://localhost:5173/x?a=b&c=1",
                "http://localhost:5173/x?a=b&c=1",
            ),
            ("src/test.rs:42:2", "src/test.rs:42:2"),
            ("README.md:12", "README.md:12"),
            ("See docs/refactor.diff.txt.", "docs/refactor.diff.txt"),
            ("(notes.v2.txt:8:5)", "notes.v2.txt:8:5"),
        ] {
            let hit = &sample(line)[0];
            assert_eq!(hit.target.value, want);
            let col = line[..line.find(want).unwrap()].width();
            assert_eq!(spans(hit), [(col, 0, want.width())]);
        }
    }

    #[test]
    fn fullwidth_notes_end_the_url_and_underline() {
        assert_eq!(
            sample("https://example.org/guide（see details）")[0]
                .target
                .value,
            "https://example.org/guide"
        );
        let url = "https://github.com/example/repo/pull/12345";
        for note in ["（BE changes）", "%EF%BC%88BE", "%ef%bc%88BE", "（BE）"] {
            let plain = format!("  {url}{note}\n");
            let styled = format!("  \x1b[4m{url}\x1b[0m{note}\n");
            let hits = scan(&styled, &plain, 100, 1).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].target.value, url);
            assert_eq!(spans(&hits[0]), [(2, 0, url.len())]);
        }
        let uri = format!("{url}%EF%BC%88BE");
        for visible in [&uri, &format!("{url}（BE")] {
            let marked = format!("\x1b]8;;{uri}\x1b\\{visible}\x1b]8;;\x1b\\\n");
            let hits = scan(&marked, &format!("{visible}\n"), 100, 1).unwrap();
            assert_eq!(hits[0].target.value, url);
            assert_eq!(spans(&hits[0]), [(0, 0, url.len())]);
        }
        let named = format!("\x1b]8;;{uri}\x1b\\PR\x1b]8;;\x1b\\\n");
        let hits = scan(&named, "PR\n", 100, 1).unwrap();
        assert_eq!(hits[0].target.value, uri);
        assert_eq!(spans(&hits[0]), [(0, 0, 2)]);
    }

    #[test]
    fn fullwidth_characters_in_destinations_are_preserved() {
        for url in [
            "https://example.org/%EF%BC%A1",
            "https://example.org/資料（案）.pdf",
            "https://example.org/docs%EF%BC%88v2%EF%BC%89",
            "https://example.org/search?q=%EF%BC%88BE",
            "https://example.org/pull/42#note（BE",
            "file:///tmp/notes%EF%BC%88BE",
        ] {
            assert_eq!(sample(url)[0].target.value, url);
        }
    }

    #[test]
    fn ansi_osc_and_columns() {
        let x = scan(
            "\u{ff21}\u{ff22} \x1b[33m\x1b]8;;https://e.org/pr/1\x1b\\#176\x1b]8;;\x1b\\\x1b[0m\n",
            "\u{ff21}\u{ff22} #176\n",
            50,
            1,
        )
        .unwrap();
        assert_eq!(x.len(), 1);
        assert_eq!(
            (x[0].target.value.as_str(), x[0].layout.position.col),
            ("https://e.org/pr/1", 5)
        );
        assert_eq!(spans(&x[0]), [(5, 0, 4)]);
    }

    #[test]
    fn pi_reply_links_keep_their_labels_and_local_destinations() {
        let raw = concat!(
            "Here is your \x1b[4m\x1b[38;5;4m\x1b]8;;file:///tmp/weekly.html\x1b\\",
            "HTML preview\x1b[0m\x1b]8;;\x1b\\ and ",
            "\x1b[4m\x1b[38;5;4m\x1b]8;;file:///tmp/weekly.csv\x1b\\",
            "CSV data\x1b[0m\x1b]8;;\x1b\\.\n"
        );
        let hits = scan(raw, "Here is your HTML preview and CSV data.\n", 80, 1).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].target.value, "/tmp/weekly.html");
        assert_eq!(spans(&hits[0]), [(13, 0, 12)]);
        assert_eq!(hits[1].target.value, "/tmp/weekly.csv");
        assert_eq!(spans(&hits[1]), [(30, 0, 8)]);
    }

    #[test]
    fn cli_auto_links_match_plain_ranges_without_changing_named_links() {
        let url = "https://example.org/atlas/pull/128";
        let plain = format!("  Preview   ({url}).\n");
        let marked = format!("  Preview   (\x1b]8;id=link;{url}).\x1b\\{url}).\x1b]8;;\x1b\\\n");
        let hits = scan(&marked, &plain, 80, 1).unwrap();
        assert_eq!(hits, scan(&plain, &plain, 80, 1).unwrap());
        assert_eq!(hits[0].target.value, url);
        let named = format!("\x1b]8;;{url}.\x1b\\PR\x1b]8;;\x1b\\\n");
        let named = scan(&named, "PR\n", 80, 1).unwrap();
        assert_eq!(named[0].target.value, format!("{url}."));
        assert_eq!(spans(&named[0]), [(0, 0, 2)]);
    }

    #[test]
    fn wrapping() {
        let x = scan(
            "https://abcd/xyz\nsrc/f.rs\n",
            "https://ab\ncd/xyz\nsrc/f.rs\n",
            10,
            3,
        )
        .unwrap();
        assert_eq!(x[0].target.value, "https://abcd/xyz");
        assert_eq!(spans(&x[0]), [(0, 0, 10), (0, 1, 6)]);
        assert_eq!(x[1].layout.position.row, 2);
    }

    #[test]
    fn wide_glyph_wrap_does_not_underline_padding_or_punctuation() {
        let x = scan(
            " (https://a\u{ff21}\u{ff22}\u{ff23}/abcdefgh)\u{3002}\n",
            " (https://a\n\u{ff21}\u{ff22}\u{ff23}/abcde\nfgh)\u{3002}\n",
            12,
            3,
        )
        .unwrap();
        assert_eq!(
            x[0].target.value,
            "https://a\u{ff21}\u{ff22}\u{ff23}/abcdefgh"
        );
        assert_eq!(spans(&x[0]), [(2, 0, 9), (0, 1, 12), (0, 2, 3)]);
    }

    #[test]
    fn a_blank_cell_before_a_wide_glyph_is_only_in_the_row() {
        let url = "https://example.org/012345678\u{6587}/aaa";
        let rows = "https://example.org/012345678 \n\u{6587}/aaa\n";
        let hits = scan(&format!("{url}\n"), rows, 30, 2).unwrap();
        assert_eq!(hits[0].target.value, url);
        assert_eq!(spans(&hits[0]), [(0, 0, 29), (0, 1, 6)]);
        assert_eq!(hits[0].layout.after, 0);
    }

    #[test]
    fn a_target_can_end_with_a_character_without_width_on_the_next_row() {
        let url = "https://example.org/0123456789";
        let joined = format!("{url}\u{ad} x\n");
        let rows = format!("{url}\n\u{ad} x    \n");
        let hits = scan(&joined, &rows, 30, 2).unwrap();
        assert_eq!(spans(&hits[0]), [(0, 0, 30)]);
        assert_eq!(hits[0].layout.after, 0);
    }

    #[test]
    fn blank_rows_keep_the_lines_in_step() {
        let row = |text: &str| format!("{text:<10}\n");
        let rows = |all: &[&str]| all.iter().map(|text| row(text)).collect::<String>();
        for (joined, physical) in [
            // The second row holds only spaces.
            ("0123456789   \nsrc/a\n", rows(&["0123456789", "", "src/a"])),
            // The second row was erased after the wrap.
            ("0123456789\nsrc/a\n", rows(&["0123456789", "", "src/a"])),
            // A line starts with a whole row of spaces.
            ("0\n          src/a\n", rows(&["0", "", "src/a"])),
            ("0\n\nsrc/a\n", rows(&["0", "", "src/a"])),
        ] {
            let hits = scan(joined, &physical, 10, 3).unwrap();
            let hit = hits.iter().find(|hit| hit.target.value == "src/a").unwrap();
            assert_eq!(spans(hit), [(0, 2, 5)], "{joined:?}");
        }
        assert_eq!(scan("a\nb\n", &rows(&["a", "c"]), 10, 2), None);
        assert_eq!(scan("a\n", &rows(&["a", "c"]), 10, 2), None);
    }

    #[test]
    fn a_link_keeps_its_destination() {
        for uri in ["ssh://host/repo", "mailto:a@e.org", "HTTPS://e.org/x"] {
            let marked = format!("\x1b]8;;{uri}\x1b\\src/a.c\x1b]8;;\x1b\\\n");
            let hits = scan(&marked, "src/a.c\n", 80, 1).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].target.value, uri);
        }
    }

    #[test]
    fn kernel_call_traces() {
        for (line, want) in [
            (
                "RIP: 0010:btrfs_search_slot+0x1a/0x2b0 [btrfs]",
                "btrfs_search_slot+0x1a/0x2b0",
            ),
            (" ? __schedule+0x2d8/0x870", "__schedule+0x2d8/0x870"),
            (
                "pc : __d_lookup.constprop.0+0x10/0x20",
                "__d_lookup.constprop.0+0x10/0x20",
            ),
            (
                "[   12.345678]  [<ffffffffa0123456>] ? foo.isra.12+0x82/0xc0 [btrfs]",
                "foo.isra.12+0x82/0xc0",
            ),
        ] {
            assert_eq!(found(line, &[], None)[0], (Kind::Text, want.into()));
        }
        let line = "WARNING: CPU: 1 PID: 1234 at fs/btrfs/ctree.c:1234 btrfs_x+0x12/0x34 [btrfs]";
        assert_eq!(
            found(line, &[], Some("kernel,path")),
            [
                (Kind::Text, "btrfs_x+0x12/0x34".into()),
                (Kind::Path, "fs/btrfs/ctree.c:1234".into())
            ]
        );
    }

    #[test]
    fn git_output() {
        let path = |value: &str| (Kind::Path, value.to_owned());
        let tree = |value: &str| (Kind::TreePath, value.to_owned());
        let text = |value: &str| (Kind::Text, value.to_owned());
        for (line, want) in [
            ("\tmodified:   my notes.txt", vec![path("my notes.txt")]),
            (
                "\tmodified:   lib (new commits, untracked content)",
                vec![path("lib")],
            ),
            ("\tboth modified:   a", vec![path("a")]),
            (
                "\trenamed:    src/a.c -> src/b.c",
                vec![path("src/b.c"), path("src/a.c")],
            ),
            ("diff --git i/src/a.c w/src/a.c", vec![tree("src/a.c")]),
            ("--- a/src/a.c", vec![tree("src/a.c")]),
            ("+++ b/Makefile", vec![tree("Makefile")]),
            (
                r#"	modified:   "src/\344\270\255.c""#,
                vec![path("src/中.c")],
            ),
            (r#"+++ "b/src/\344\270\255.c""#, vec![tree("src/中.c")]),
            (r#"diff --git "a/\344.c" "b/\344\270\255.c""#, vec![]),
            (
                r#"diff --git "a/\344\270\255.c" "b/\344\270\255.c""#,
                vec![tree("中.c")],
            ),
            ("On branch fix/hints", vec![text("fix/hints")]),
            (
                "Your branch is ahead of 'origin/main' by 2 commits.",
                vec![text("origin/main")],
            ),
            (
                "Your branch and 'origin/main' have diverged,",
                vec![text("origin/main")],
            ),
        ] {
            assert_eq!(found(line, &[], None), want, "{line}");
        }
    }

    #[test]
    fn an_earlier_rule_wins() {
        let ticket = ("ticket", "(?<match>[A-Z]+-[0-9]+)");
        let text = |value: &str| (Kind::Text, value.to_owned());
        assert_eq!(found("fix ABC-12345", &[], None), [text("12345")]);
        assert_eq!(found("fix ABC-12345", &[ticket], None), [text("ABC-12345")]);
        let line = "https://e.org/browse/ABC-12345";
        assert_eq!(found(line, &[ticket], None), [text("ABC-12345")]);
        // The other patterns do not hide a target of the selected ones.
        assert_eq!(
            found(line, &[ticket], Some("url")),
            [(Kind::Url, line.into())]
        );
        assert_eq!(found(line, &[ticket], Some("path")), []);
        assert_eq!(found("f+0x1/0x2", &[], Some("path")), []);
        let line = "\tmodified:   src/x.c";
        assert_eq!(
            found(line, &[], Some("path")),
            [(Kind::Path, "src/x.c".into())]
        );
        // The group is optional, but only the group is a target.
        let ticket = ("ticket", "(?<match>BUG-[0-9]+)|SKIP");
        assert_eq!(found("SKIP BUG-1", &[ticket], None), [text("BUG-1")]);
        // A pattern that can match nothing gives no empty target.
        assert_eq!(found("ab", &[("empty", "x*")], None), []);
    }

    #[test]
    fn chinese_text_next_to_a_path() {
        let line = "請看src/main.rs:42的說明";
        let place = Place::new(Path::new(env!("CARGO_MANIFEST_DIR")));
        let rules = compile(&[], None).unwrap();
        let hits = super::scan(line, line, (80, 1), &rules, &place).unwrap();
        assert_eq!(hits[0].target.value, "src/main.rs:42");
        assert_eq!(spans(&hits[0]), [(4, 0, 14)]);
    }
}
