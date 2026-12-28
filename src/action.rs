//! What happens with the selected targets.
use crate::editor;
use crate::selection::Verb;
use crate::shell;
use crate::target::{file_uri_path, Kind, Place, Target};
use crate::tmux::{self, View};
use crate::Result;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{self, Command, Stdio};
use std::thread;
use std::time::Duration;

/// Do it, and return a message when the result is not visible on the screen.
pub fn run(
    verb: Verb,
    targets: &[&Target],
    custom: Option<&str>,
    view: &View,
    place: &Place,
) -> Result<Option<String>> {
    let join = |separator: &str| {
        let values: Vec<&str> = targets.iter().map(|t| t.value.as_str()).collect();
        values.join(separator)
    };
    match (verb, custom) {
        (Verb::Copy, Some(command)) => {
            pipe(command, &join("\n"), &place.cwd)?;
            Ok(None)
        }
        (Verb::Copy, None) => {
            tmux::copy(&view.tty, &join("\n"))?;
            Ok(Some(match targets.len() {
                1 => "Copied".into(),
                n => format!("Copied {n} items"),
            }))
        }
        (Verb::Paste, _) => {
            tmux::paste(view, &join(" "))?;
            Ok(None)
        }
        (Verb::Open, _) => match targets {
            [target] => open(target, view, place),
            _ => Ok(None),
        },
    }
}

fn open(target: &Target, view: &View, place: &Place) -> Result<Option<String>> {
    let copy = |reason: &str| {
        tmux::copy(&view.tty, &target.value)?;
        Ok(Some(format!("{reason} Copied instead.")))
    };
    let file = match target.kind {
        Kind::Url => match file_uri_path(&target.value) {
            Some(path) => place.file(Kind::Path, &path),
            None => return copy("A URL cannot open here."),
        },
        // Any other text can be the name of a file, too.
        kind => place.file(kind, &target.value),
    };
    if file.path.is_dir() {
        let path = file.path.to_string_lossy();
        if !shell::type_cd(view, &path)? {
            tmux::new_window(view, &path, &[])?;
        }
        return Ok(None);
    }
    if !file.path.exists() {
        return copy("No such file.");
    }
    let editor = env::var("EDITOR").unwrap_or_default();
    let editor = if editor.is_empty() { "vi" } else { &editor };
    let command = editor::command(editor, &file)?;
    tmux::new_window(view, &place.cwd.to_string_lossy(), &command)?;
    Ok(None)
}

/// A command can read this file after the popup ends. A pipe would block on
/// a long text until the command reads it.
fn unnamed_file(text: &str) -> io::Result<File> {
    let path = env::temp_dir().join(format!("tmux-pluck-{}", process::id()));
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true).mode(0o600);
    let mut file = options.open(&path)?;
    fs::remove_file(&path)?;
    file.write_all(text.as_bytes())?;
    file.rewind()?;
    Ok(file)
}

/// Give the text to a shell command, which may continue after the popup.
fn pipe(command: &str, text: &str, cwd: &Path) -> Result<()> {
    let mut shell = Command::new("sh");
    shell
        .args(["-c", command])
        .stdin(unnamed_file(text)?)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    if cwd.is_dir() {
        shell.current_dir(cwd);
    }
    let mut child = shell.spawn()?;
    // Report a mistake in the command, but do not wait for a long one.
    for _ in 0..15 {
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => return Err(format!("The action failed with {status}.").into()),
            None => thread::sleep(Duration::from_millis(20)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_custom_action_reads_everything_and_reports_an_early_failure() {
        let cwd = Path::new("/");
        assert!(pipe("cat >/dev/null", "text", cwd).is_ok());
        assert!(pipe("true", "text", Path::new("/missing")).is_ok());
        assert!(pipe("exit 3", "text", cwd).is_err());
        let long = "x".repeat(1 << 20);
        assert!(pipe("test $(wc -c) -eq 1048576", &long, cwd).is_ok());
        assert!(pipe("sleep 1", &long, cwd).is_ok());
    }
}
