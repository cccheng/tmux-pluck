//! What a hint stands for, and where a path on the screen points to.
use std::collections::HashSet;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Url,
    Path,
    /// A path in a diff, which starts at the top of the work tree.
    TreePath,
    Text,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub kind: Kind,
    pub value: String,
}

#[derive(Debug, PartialEq)]
pub struct Location {
    pub line: u32,
    pub column: Option<u32>,
}

#[derive(Debug, PartialEq)]
pub struct FileTarget {
    pub path: PathBuf,
    pub location: Option<Location>,
}

/// The directories that a relative path can start from.
pub struct Place {
    pub cwd: PathBuf,
    /// The top of the Git work tree.
    root: Option<PathBuf>,
    /// The entries of both directories, to look up each word of the screen.
    names: HashSet<String>,
}

fn split_number(value: &str) -> Option<(&str, u32)> {
    let (prefix, number) = value.rsplit_once(':')?;
    Some((prefix, number.parse::<u32>().ok()?.max(1)))
}

fn split_location(value: &str) -> (&str, Option<Location>) {
    let Some((prefix, last)) = split_number(value) else {
        return (value, None);
    };
    let (path, line, column) = match split_number(prefix) {
        Some((path, line)) => (path, line, Some(last)),
        None => (prefix, last, None),
    };
    (path, Some(Location { line, column }))
}

impl Place {
    pub fn new(cwd: &Path) -> Self {
        let root = cwd.ancestors().find(|dir| dir.join(".git").exists());
        let entries = [Some(cwd), root].into_iter().flatten();
        let entries = entries.filter_map(|dir| fs::read_dir(dir).ok()).flatten();
        Self {
            cwd: cwd.into(),
            root: root.map(Path::to_path_buf),
            names: entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .collect(),
        }
    }

    pub fn file(&self, kind: Kind, value: &str) -> FileTarget {
        let (name, location) = split_location(value);
        let path = match name.strip_prefix("~/") {
            Some(rest) => PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(rest),
            None => self.resolve(kind, name),
        };
        FileTarget { path, location }
    }

    fn resolve(&self, kind: Kind, name: &str) -> PathBuf {
        let path = self.cwd.join(name);
        let Some(top) = self.root.as_ref().map(|root| root.join(name)) else {
            return path;
        };
        let (first, second) = match kind {
            Kind::TreePath => (top, path),
            _ => (path, top),
        };
        if !first.exists() && second.exists() {
            second
        } else {
            first
        }
    }

    fn exists(&self, value: &str) -> bool {
        match split_location(value).0 {
            name if name.contains('/') => self.file(Kind::Path, name).path.exists(),
            name => self.names.contains(name),
        }
    }

    /// A path with a directory is useful even when the file is missing, and
    /// so is `name.c:12`. Any other word must be the name of a file.
    fn useful(&self, value: &str) -> bool {
        if !value.contains(char::is_alphanumeric) {
            return false;
        }
        let (name, location) = split_location(value);
        if name.trim_end_matches('/').contains('/') {
            // Prose has slashes, too, for example between two Chinese words.
            value.contains(|c: char| c.is_ascii_alphanumeric()) || self.exists(value)
        } else if name.ends_with('/') {
            self.file(Kind::Path, name).path.is_dir()
        } else if self.names.contains(name) {
            self.file(Kind::Path, name).path.is_file()
        } else {
            let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
            location.is_some() && extension.starts_with(|c: char| c.is_ascii_alphabetic())
        }
    }

    /// The part of `raw` that is a useful path, with its byte offset.
    pub fn candidate<'a>(&self, raw: &'a str) -> Option<(usize, &'a str)> {
        let value = raw.trim_end_matches('.');
        if value.eq_ignore_ascii_case("enter/esc") {
            return None;
        }
        // Chinese and Japanese prose touches the path without a space, and
        // its characters are also valid in filenames. Let the disk decide.
        if !value.is_ascii() && !self.exists(value) {
            let wide = |c: char| !c.is_ascii();
            let left = value.trim_start_matches(wide);
            let offset = value.len() - left.len();
            for (start, part) in [
                (offset, left),
                (0, value.trim_end_matches(wide)),
                (offset, left.trim_end_matches(wide)),
            ] {
                if self.exists(part) && self.useful(part) {
                    return Some((start, part));
                }
            }
        }
        self.useful(value).then_some((0, value))
    }
}

/// The local path of a `file:` URI, without a fragment or a query.
pub fn file_uri_path(uri: &str) -> Option<String> {
    let scheme = uri.get(..7)?;
    if !scheme.eq_ignore_ascii_case("file://") {
        return None;
    }
    let rest = &uri[7..];
    let rest = &rest[rest.find('/')?..];
    let mut raw = rest.split(['#', '?']).next()?.bytes();
    let mut path = Vec::with_capacity(rest.len());
    while let Some(byte) = raw.next() {
        if byte != b'%' {
            path.push(byte);
            continue;
        }
        let hex = |byte: u8| char::from(byte).to_digit(16);
        let value = hex(raw.next()?)? * 16 + hex(raw.next()?)?;
        path.push(value as u8);
    }
    OsString::from_vec(path).into_string().ok()
}

/// The path behind the quotes and the escapes that Git prints.
pub fn unquote_git(raw: &str) -> Option<String> {
    let mut raw = raw.strip_prefix('"')?.strip_suffix('"')?.bytes();
    let mut path = Vec::with_capacity(raw.len());
    while let Some(byte) = raw.next() {
        if byte != b'\\' {
            path.push(byte);
            continue;
        }
        path.push(match raw.next()? {
            b'a' => 7,
            b'b' => 8,
            b't' => b'\t',
            b'n' => b'\n',
            b'v' => 11,
            b'f' => 12,
            b'r' => b'\r',
            byte @ (b'"' | b'\\') => byte,
            first @ b'0'..=b'3' => {
                let mut value = first - b'0';
                for _ in 0..2 {
                    let digit = raw.next().filter(|digit| (b'0'..=b'7').contains(digit))?;
                    value = value * 8 + (digit - b'0');
                }
                value
            }
            _ => return None,
        });
    }
    String::from_utf8(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here() -> Place {
        Place::new(Path::new(env!("CARGO_MANIFEST_DIR")))
    }

    #[test]
    fn bare_names_need_a_file_or_a_location() {
        let place = here();
        for (raw, want) in [
            ("Cargo.toml", Some((0, "Cargo.toml"))),
            ("Cargo.toml.", Some((0, "Cargo.toml"))),
            ("missing.toml", None),
            ("missing.rs:42:7", Some((0, "missing.rs:42:7"))),
            ("Makefile", Some((0, "Makefile"))),
            ("Makefile:3", Some((0, "Makefile:3"))),
            (".gitignore", Some((0, ".gitignore"))),
            ("missing", None),
            ("12:30:45", None),
            ("1.2.3.4:80", None),
            // Many directory names are common words.
            ("src", None),
            ("src/", Some((0, "src/"))),
            ("missing/", None),
            ("other/preview", Some((0, "other/preview"))),
            ("enter/esc", None),
            ("Enter/Esc", None),
            ("//", None),
            ("請看src目錄", None),
            ("請看/", None),
            ("請看//", None),
            ("請看./", None),
            ("是/否", None),
        ] {
            assert_eq!(place.candidate(raw), want, "{raw}");
        }
    }

    #[test]
    fn surrounding_chinese_text_is_not_part_of_an_existing_path() {
        let place = here();
        for (raw, want) in [
            ("請看src/main.rs:42", (6, "src/main.rs:42")),
            ("src/main.rs檔案", (0, "src/main.rs")),
            ("修改Cargo.toml的", (6, "Cargo.toml")),
            ("文件/說明.md", (0, "文件/說明.md")),
        ] {
            assert_eq!(place.candidate(raw), Some(want), "{raw}");
        }
    }

    #[test]
    fn only_numeric_suffixes_describe_a_location() {
        let place = Place::new(Path::new("/work"));
        for (raw, name, expected) in [
            ("a:0:0", "a", Some((1, Some(1)))),
            ("a:20", "a", Some((20, None))),
            ("a:b:42:7", "a:b", Some((42, Some(7)))),
            ("a:b", "a:b", None),
            ("/etc/a:3", "/etc/a", Some((3, None))),
        ] {
            let file = place.file(Kind::Path, raw);
            assert_eq!(file.path, Path::new("/work").join(name));
            assert_eq!(file.location.map(|l| (l.line, l.column)), expected);
        }
    }

    #[test]
    fn a_path_from_the_top_of_the_work_tree_resolves_in_a_subdirectory() {
        let top = Path::new(env!("CARGO_MANIFEST_DIR"));
        let place = Place {
            cwd: top.join("src"),
            root: Some(top.into()),
            names: HashSet::new(),
        };
        let path = |kind, value| place.file(kind, value).path;
        assert_eq!(path(Kind::Path, "src/main.rs"), top.join("src/main.rs"));
        assert_eq!(path(Kind::Path, "main.rs"), top.join("src/main.rs"));
        assert_eq!(path(Kind::Path, "missing"), top.join("src/missing"));
        // "." exists in both directories.
        assert_eq!(path(Kind::Path, "."), top.join("src/."));
        assert_eq!(path(Kind::TreePath, "."), top.join("."));
        assert_eq!(path(Kind::TreePath, "main.rs"), top.join("src/main.rs"));
    }

    #[test]
    fn git_quotes_are_not_part_of_the_path() {
        for (raw, want) in [
            (r#""src/\344\270\255.c""#, Some("src/中.c")),
            (r#""a \"b\" \\ c""#, Some(r#"a "b" \ c"#)),
            (r#""a\q""#, None),
            (r#""\34""#, None),
            (r#""\377""#, None),
            ("src/a.c", None),
        ] {
            assert_eq!(unquote_git(raw).as_deref(), want, "{raw}");
        }
    }

    #[test]
    fn file_uris_become_paths() {
        for (uri, want) in [
            ("file:///tmp/a%20b.txt", Some("/tmp/a b.txt")),
            ("file://host/tmp/%E6%B8%AC.md#L4", Some("/tmp/測.md")),
            ("FILE:///tmp/a", Some("/tmp/a")),
            ("file:///tmp/%zz", None),
            ("中中中", None),
            ("file:///tmp/%2", None),
            ("https://e.org/", None),
        ] {
            assert_eq!(file_uri_path(uri).as_deref(), want, "{uri}");
        }
    }
}
