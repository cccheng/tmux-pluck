//! Type `cd` for the user, if a shell seems to wait for a command.
use crate::tmux::{self, View};
use crate::Result;
use std::fs::OpenOptions;
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const SHELLS: [&str; 9] = [
    "sh", "bash", "zsh", "fish", "dash", "ksh", "tcsh", "csh", "ash",
];

/// Type `cd` at the prompt of the shell in the pane, without Enter.
///
/// A command that runs inside the shell itself, such as `read`, looks like the
/// prompt. Thus the user looks at the line, and then runs it. `false` means
/// that the pane shows something else, and that it got no input.
pub fn type_cd(view: &View, path: &str) -> Result<bool> {
    // Without these characters, all shells read single quotes the same way.
    let special = |c: char| c.is_control() || matches!(c, '\'' | '\\' | '!');
    if path.contains(special) || !waits(view)? {
        return Ok(false);
    }
    // The user reads the line, so leave out parts such as `/./`.
    let path: PathBuf = Path::new(path).components().collect();
    tmux::paste(view, &format!("cd '{}'", path.display()))?;
    Ok(true)
}

fn waits(view: &View) -> Result<bool> {
    let program = tmux::program(view)?;
    Ok(SHELLS.contains(&program.command.trim_start_matches('-'))
        && is_interactive(&program.pid)
        && edits_a_line(&program.tty))
}

/// A script has the name of a shell too. It is a child of the pane's shell, or
/// the pane runs `sh script` or `sh -c command`.
fn is_interactive(pid: &str) -> bool {
    let args = ["-o", "tpgid=", "-o", "pgid=", "-o", "args=", "-p", pid];
    let Ok(out) = Command::new("ps").args(args).output() else {
        return false;
    };
    let out = String::from_utf8_lossy(&out.stdout);
    let words: Vec<&str> = out.split_whitespace().collect();
    matches!(&words[..], [foreground, own, _, options @ ..]
        if foreground == own && options.iter().all(|word| starts_a_prompt(word)))
}

/// Whether a shell with this argument still reads its commands from the user.
fn starts_a_prompt(argument: &str) -> bool {
    match argument.strip_prefix("--") {
        Some(long) => !long.starts_with("command"),
        None => argument.starts_with('-') && !argument.contains('c'),
    }
}

/// A shell reads single keys at its prompt, and whole lines at other times.
fn edits_a_line(tty: &str) -> bool {
    let mut options = OpenOptions::new();
    options.custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK);
    let Ok(tty) = options.read(true).open(tty) else {
        return false;
    };
    let mut mode = MaybeUninit::<libc::termios>::uninit();
    // SAFETY: tcgetattr initializes the whole termios when it returns 0.
    unsafe {
        libc::tcgetattr(tty.as_raw_fd(), mode.as_mut_ptr()) == 0
            && mode.assume_init().c_lflag & libc::ICANON == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_and_commands_do_not_start_a_prompt() {
        for (arguments, want) in [
            ("", true),
            ("-i -l", true),
            ("--norc -i", true),
            ("--no-config", true),
            ("-c read", false),
            ("-ic read", false),
            ("--command=read", false),
            ("script.sh", false),
            ("-x script.sh", false),
        ] {
            let prompt = arguments.split_whitespace().all(starts_a_prompt);
            assert_eq!(prompt, want, "{arguments}");
        }
    }
}
