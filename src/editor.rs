//! `EDITOR` names a single trusted executable. This module builds its arguments.
use crate::target::FileTarget;
use crate::Result;
use std::path::Path;

fn executable_name(editor: &str) -> Result<&str> {
    let path = Path::new(editor);
    let bare_name = !editor.is_empty()
        && !editor.starts_with('-')
        && editor
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_+.".contains(&c));
    if !(bare_name || (path.is_absolute() && path.is_file())) {
        return Err("Use one executable name or absolute path in EDITOR, without flags.".into());
    }
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Invalid EDITOR executable.".into())
}

/// The command line that opens a file at its location.
pub fn command(editor: &str, file: &FileTarget) -> Result<Vec<String>> {
    let name = executable_name(editor)?;
    let path = file.path.to_string_lossy().into_owned();
    let mut command = vec![editor.to_owned()];
    let vim = matches!(name, "nvim" | "vim");
    if let Some(location) = &file.location {
        let line = location.line;
        match (name, location.column) {
            ("nvim" | "vim", Some(column)) => {
                command.push(format!("+call cursor({line},{column})"));
            }
            ("nano", Some(column)) => command.push(format!("+{line},{column}")),
            ("nvim" | "vim" | "vi" | "nano" | "emacs" | "emacsclient", _) => {
                command.push(format!("+{line}"));
            }
            ("hx", column) => {
                let column = column.map(|n| format!(":{n}")).unwrap_or_default();
                command.push(format!("{path}:{line}{column}"));
                return Ok(command);
            }
            // Other editors still receive the file.
            _ => {}
        }
    }
    if vim {
        command.push("--".into());
    }
    command.push(path);
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::Location;

    fn args(editor: &str, location: Option<(u32, Option<u32>)>) -> Vec<String> {
        let file = FileTarget {
            path: "/tmp/a file".into(),
            location: location.map(|(line, column)| Location { line, column }),
        };
        command(editor, &file).unwrap()
    }

    #[test]
    fn each_editor_gets_its_own_location_syntax() {
        let place = Some((12, Some(7)));
        assert_eq!(
            args("nvim", place),
            ["nvim", "+call cursor(12,7)", "--", "/tmp/a file"]
        );
        assert_eq!(
            args("vim", Some((12, None))),
            ["vim", "+12", "--", "/tmp/a file"]
        );
        assert_eq!(args("vi", place), ["vi", "+12", "/tmp/a file"]);
        assert_eq!(args("nano", place), ["nano", "+12,7", "/tmp/a file"]);
        assert_eq!(args("hx", place), ["hx", "/tmp/a file:12:7"]);
        assert_eq!(args("my-editor", place), ["my-editor", "/tmp/a file"]);
        assert_eq!(args("nvim", None), ["nvim", "--", "/tmp/a file"]);
    }

    #[test]
    fn editor_is_one_program() {
        for invalid in [
            "",
            "  ",
            "code --wait",
            "nvim -u NONE",
            "./editor",
            "-foo",
            "..",
            "/",
        ] {
            assert!(executable_name(invalid).is_err(), "{invalid}");
        }
    }
}
