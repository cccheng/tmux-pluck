//! All communication with the tmux server.
use crate::scan::ESCAPES;
use crate::Result;
use std::borrow::Cow;
use std::env;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const VIEW: &str = "#{client_tty}\t#{pane_id}\t#{window_id}\t#{pane_width}\t#{pane_height}\t\
                    #{scroll_position}\t#{pane_mode}\t\
                    #{E:window-style}\t#{?pane_active,#{E:window-active-style},}\t\
                    #{pane_current_path}";

/// One pane, as one client sees it.
#[derive(Debug, PartialEq)]
pub struct View {
    pub tty: String,
    pub pane: String,
    pub window: String,
    pub cols: usize,
    pub rows: usize,
    pub copy_mode: bool,
    /// The number of lines between the screen and the end of the history.
    scroll: i64,
    /// The default colors of the pane.
    style: String,
    pub cwd: PathBuf,
}

/// The program that runs in a pane at this moment.
pub struct Program {
    pub pid: String,
    pub tty: String,
    pub command: String,
}

/// What a popup needs to do its work.
#[derive(Debug, Default)]
pub struct Request {
    pub patterns: Option<String>,
    pub action: Option<String>,
}

pub struct Config {
    pub hint: String,
    pub matched: String,
    pub selected: String,
    pub dim: String,
    /// Names and regular expressions, sorted by name.
    pub patterns: Vec<(String, String)>,
}

pub struct Capture {
    /// The rows of the screen, with their styles.
    pub styled: String,
    pub plain: String,
    /// The same text with styles and links, but without soft wraps.
    pub joined: String,
}

fn run(args: &[&str]) -> Result<String> {
    // Hooks and key bindings can run with a non-UTF-8 locale.
    output(args, Command::new("tmux").arg("-u").args(args).output()?)
}

/// Run a command that reads `text`, which can be too long for an argument.
fn feed(args: &[&str], text: &str) -> Result<()> {
    let mut child = Command::new("tmux")
        .arg("-u")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut input) = child.stdin.take() {
        // If tmux stops early, its exit status has the reason.
        let _ = input.write_all(text.as_bytes());
    }
    output(args, child.wait_with_output()?)?;
    Ok(())
}

fn output(args: &[&str], out: Output) -> Result<String> {
    if !out.status.success() {
        let reason = String::from_utf8_lossy(&out.stderr);
        return Err(format!("tmux {} failed: {}", args[0], reason.trim()).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// tmux takes a final `;` of any argument as a command separator.
fn data(value: &str) -> Cow<'_, str> {
    match value.strip_suffix(';') {
        Some(rest) => format!("{rest}\\;").into(),
        None => value.into(),
    }
}

/// Keep `#` in arguments that tmux expands as a format.
fn literal(value: &str) -> String {
    data(value).replace('#', "##")
}

pub fn tell(tty: &str, message: &str) {
    // The message is also a time format.
    let message = literal(message).replace('%', "%%");
    let _ = run(&["display-message", "-c", tty, &format!("Pluck · {message}")]);
}

pub fn view(client: Option<&str>, pane: Option<&str>) -> Result<View> {
    let mut args = vec!["display-message", "-p"];
    if let Some(client) = client {
        args.extend(["-c", client]);
    }
    if let Some(pane) = pane {
        args.extend(["-t", pane]);
    }
    args.push(VIEW);
    parse_view(&run(&args)?)
}

fn parse_view(line: &str) -> Result<View> {
    let fields: Vec<&str> = line.trim_end_matches('\n').splitn(10, '\t').collect();
    let &[tty, pane, window, cols, rows, scroll, mode, all, active, cwd] = fields.as_slice() else {
        return Err("Could not read the tmux pane details.".into());
    };
    if tty.is_empty() {
        return Err("No tmux client found.".into());
    }
    if !matches!(mode, "" | "copy-mode") {
        return Err(format!("Leave {mode} first.").into());
    }
    // For a pane, `default` means the next style. For a popup, it means popup-style.
    let mut style = vec!["fg=terminal", "bg=terminal"];
    for parts in [all, active] {
        let parts = parts.split([',', ' ']);
        style.extend(parts.filter(|part| !part.is_empty() && !part.ends_with("default")));
    }
    Ok(View {
        tty: tty.into(),
        pane: pane.into(),
        window: window.into(),
        cols: cols.parse()?,
        rows: rows.parse()?,
        copy_mode: !mode.is_empty(),
        scroll: scroll.parse().unwrap_or(0),
        style: style.join(","),
        cwd: cwd.into(),
    })
}

pub fn program(view: &View) -> Result<Program> {
    let format = "#{pane_pid}\t#{pane_tty}\t#{pane_current_command}";
    let line = run(&["display-message", "-p", "-t", &view.pane, format])?;
    let mut fields = line
        .trim_end_matches('\n')
        .splitn(3, '\t')
        .map(String::from);
    let mut field = || fields.next().unwrap_or_default();
    Ok(Program {
        pid: field(),
        tty: field(),
        command: field(),
    })
}

pub fn config() -> Result<Config> {
    let options = run(&["show-options", "-g"])?;
    let mut names: Vec<&str> = options
        .lines()
        .filter_map(|line| line.split(' ').next())
        .filter(|name| name.starts_with("@pluck-"))
        .collect();
    names.sort_unstable();
    let value = |name: &str| -> Result<String> {
        if !names.contains(&name) {
            return Ok(String::new());
        }
        let value = run(&["show-options", "-gqv", name])?;
        Ok(value.strip_suffix('\n').unwrap_or(&value).into())
    };
    let style = |name: &str, default: &str| {
        let value = value(name)?;
        crate::style::parse(name, if value.is_empty() { default } else { &value })
    };
    let mut patterns = Vec::new();
    for option in &names {
        if let Some(name) = option.strip_prefix("@pluck-pattern-") {
            let regex = value(option)?;
            if !regex.is_empty() {
                patterns.push((name.into(), regex));
            }
        }
    }
    Ok(Config {
        hint: style("@pluck-hint-style", "fg=black,bg=yellow,bold")?,
        matched: style("@pluck-match-style", "underscore")?,
        selected: style("@pluck-selected-style", "fg=black,bg=green,bold")?,
        dim: style("@pluck-dim-style", "dim")?,
        patterns,
    })
}

pub fn capture<T>(
    view: &View,
    mut accept: impl FnMut(&Capture) -> Option<T>,
) -> Result<(Capture, T)> {
    for _ in 0..3 {
        // Output continues behind copy mode. Only -M reads what the user
        // sees, but tmux 3.5 and earlier do not have it.
        let output = match view.copy_mode {
            true => capture_rows(view, "M").or_else(|_| capture_rows(view, ""))?,
            false => capture_rows(view, "")?,
        };
        if let Some(capture) = split_capture(&output, view.rows) {
            if let Some(result) = accept(&capture) {
                return Ok((capture, result));
            }
        }
    }
    Err("The pane changed during the scan. Try again.".into())
}

fn capture_rows(view: &View, flags: &str) -> Result<String> {
    let start = (-view.scroll).to_string();
    let end = (view.rows as i64 - view.scroll - 1).to_string();
    // One command queue reads the same screen twice. The first output has
    // exactly one line for each row. The second one joins soft wraps.
    let rows = format!("-{flags}epN");
    let joined = format!("-{flags}epJ");
    let range = ["-t", &view.pane, "-S", &start, "-E", &end];
    let mut args = vec!["capture-pane", &rows];
    args.extend(range);
    args.extend([";", "capture-pane", &joined]);
    args.extend(range);
    run(&args)
}

fn split_capture(output: &str, rows: usize) -> Option<Capture> {
    let (cut, _) = output.match_indices('\n').nth(rows.checked_sub(1)?)?;
    let (styled, joined) = output.split_at(cut + 1);
    let styled = line_drawing(styled);
    Some(Capture {
        plain: ESCAPES.replace_all(&styled, "").into_owned(),
        styled,
        joined: line_drawing(joined),
    })
}

// tmux prints line drawing cells as letters between SO and SI.
fn line_drawing(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut active = false;
    let mut push = |out: &mut String, part: &str| {
        for c in part.chars() {
            match c {
                '\x0e' => active = true,
                '\x0f' => active = false,
                _ => out.push(if active { drawn(c) } else { c }),
            }
        }
    };
    for escape in ESCAPES.find_iter(text) {
        push(&mut out, &text[last..escape.start()]);
        out.push_str(escape.as_str());
        last = escape.end();
    }
    push(&mut out, &text[last..]);
    out
}

fn drawn(c: char) -> char {
    const LETTERS: &str = "jklmnqtuvwxa0`fghiopsryz{|}~+,-.";
    const LINES: &str = "┘┐┌└┼─├┤┴┬│▒▮◆°±␤␋⎺⎻⎽⎼≤≥π≠£·→←↑↓";
    let at = LETTERS.chars().position(|letter| letter == c);
    at.and_then(|at| LINES.chars().nth(at)).unwrap_or(c)
}

pub fn copy(tty: &str, text: &str) -> Result<()> {
    // -w also sends the text to the terminal of the client, as OSC 52.
    feed(&["load-buffer", "-w", "-t", tty, "-"], text)
}

pub fn paste(view: &View, text: &str) -> Result<()> {
    if view.copy_mode {
        run(&["copy-mode", "-q", "-t", &view.pane])?;
    }
    let buffer = format!("pluck-paste-{}", std::process::id());
    feed(&["load-buffer", "-b", &buffer, "-"], text)?;
    run(&["paste-buffer", "-p", "-d", "-b", &buffer, "-t", &view.pane])?;
    Ok(())
}

pub fn new_window(view: &View, cwd: &str, command: &[String]) -> Result<()> {
    let cwd = literal(cwd);
    let command: Vec<_> = command.iter().map(|arg| data(arg)).collect();
    let mut args = vec!["new-window", "-a", "-t", &view.window, "-c", &cwd];
    args.extend(command.iter().map(AsRef::as_ref));
    run(&args)?;
    Ok(())
}

/// Cover the pane with a popup that runs `tmux-pluck popup`.
pub fn popup(view: &View, request: &Request) -> Result<()> {
    let bin = env::current_exe()?;
    let set = |name: &str, value: &str| data(&format!("PLUCK_{name}={value}")).into_owned();
    let variables = [
        set("BIN", &bin.to_string_lossy()),
        set("TTY", &view.tty),
        set("PANE", &view.pane),
        set("PATTERNS", request.patterns.as_deref().unwrap_or_default()),
        set("ACTION", request.action.as_deref().unwrap_or_default()),
    ];
    let (cols, rows) = (view.cols.to_string(), view.rows.to_string());
    let mut args = vec!["display-popup", "-BE", "-c", &view.tty, "-t", &view.pane];
    // Without this, popup-style replaces the default colors of the pane.
    args.extend(["-s", &view.style]);
    args.extend(["-x", "P", "-y", "P", "-w", &cols, "-h", &rows]);
    for variable in &variables {
        args.extend(["-e", variable]);
    }
    args.push(r#"exec "$PLUCK_BIN" popup"#);
    // The exit status is the one of the popup, which reports its own errors.
    let out = Command::new("tmux").args(args).output()?;
    let reason = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() && !reason.trim().is_empty() {
        return Err(format!("Could not open the popup: {}", reason.trim()).into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_fields_may_be_empty_and_the_path_may_have_tabs() {
        let view = parse_view("/dev/pts/3\t%4\t@2\t80\t24\t\t\t\tdefault\t/tmp/a\tb\n").unwrap();
        assert_eq!((view.cols, view.rows, view.scroll), (80, 24, 0));
        assert!(!view.copy_mode);
        assert_eq!(view.cwd, PathBuf::from("/tmp/a\tb"));
        assert_eq!(view.style, "fg=terminal,bg=terminal");
        let view =
            parse_view("/dev/pts/3\t%4\t@2\t80\t24\t7\tcopy-mode\tfg=red,bg=default\tbg=blue\t/\n")
                .unwrap();
        assert!(view.copy_mode && view.scroll == 7);
        assert_eq!(view.style, "fg=terminal,bg=terminal,fg=red,bg=blue");
        for bad in [
            "\n",
            "\t%4\t@2\t80\t24\t\t\t\t\t/\n",
            "tty\t%4\t@2\t80\t24\t\ttree-mode\t\t\t/\n",
        ] {
            assert!(parse_view(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn capture_splits_after_the_last_row() {
        let capture = split_capture("\x1b[31mab\x1b[0m\nc\nabc\n", 2).unwrap();
        assert_eq!(capture.plain, "ab\nc\n");
        assert_eq!(capture.joined, "abc\n");
        assert!(split_capture("a\n", 2).is_none());
        assert!(split_capture("a\n", 0).is_none());
    }

    #[test]
    fn line_drawing_changes_only_marked_cells() {
        assert_eq!(
            line_drawing("q\x0elq\x1b[31mqk\x0fq\x1b[0m\n"),
            "q┌─\x1b[31m─┐q\x1b[0m\n"
        );
    }

    #[test]
    fn arguments_stay_literal() {
        assert_eq!(data("a;b;"), "a;b\\;");
        assert_eq!(data("a;b"), "a;b");
        assert_eq!(literal("#(id);"), "##(id)\\;");
    }
}
