//! What is worth a hint. The order of the rules is the priority.
use crate::target::Kind;
use crate::Result;
use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Family {
    Custom,
    Url,
    Kernel,
    Git,
    Path,
    Id,
}

#[derive(Debug)]
pub struct Rule {
    pub family: Family,
    pub kind: Kind,
    /// The target is the group `match`, or everything without that group.
    pub regex: Regex,
    /// Keep later rules out of the complete match, not only the target.
    pub whole: bool,
    /// A rule outside `--patterns` that only keeps paths out of its matches.
    pub shield: bool,
}

struct Builtin {
    name: &'static str,
    family: Family,
    kind: Kind,
    whole: bool,
    regex: &'static str,
}

const fn builtin(
    name: &'static str,
    family: Family,
    kind: Kind,
    whole: bool,
    regex: &'static str,
) -> Builtin {
    Builtin {
        name,
        family,
        kind,
        whole,
        regex,
    }
}

const BUILTINS: &[Builtin] = &[
    // Stop at CJK brackets and fullwidth punctuation.
    builtin(
        "url",
        Family::Url,
        Kind::Url,
        true,
        concat!(
            r"(?i)(?:https?://|file:///|ssh://|git://|ftp://|git@)",
            r#"[^\s<>"\x60\u{300C}-\u{3011}\u{3001}\u{3002}\u{FF0C}\u{FF01}\u{FF1F}]+"#
        ),
    ),
    // One frame of a call trace. scripts/faddr2line accepts it as it is.
    builtin(
        "kernel",
        Family::Kernel,
        Kind::Text,
        false,
        r"[A-Za-z_][\w.$]*\+0x[0-9a-f]+/0x[0-9a-f]+",
    ),
    builtin(
        "git",
        Family::Git,
        Kind::TreePath,
        true,
        concat!(
            r#"^diff --git (?<match>"[abciow]/(?:[^"\\]|\\.)*"|[abciow]/.+?)"#,
            r#" "?[abciow]/.*$"#
        ),
    ),
    builtin(
        "git",
        Family::Git,
        Kind::TreePath,
        true,
        r#"^(?:---|\+\+\+) (?<match>"[abciow]/(?:[^"\\]|\\.)*"|[abciow]/[^\t]+?)\s*$"#,
    ),
    builtin(
        "git",
        Family::Git,
        Kind::Path,
        false,
        concat!(
            r"^\s+(?:new file|copied|modified|renamed|typechange|deleted|unmerged",
            r"|(?:both|added by|deleted by) \w+):\s+(?:.+ -> )?(?<match>.+?)",
            r"(?: \((?:new commits|modified content|untracked content)[^)]*\))?\s*$"
        ),
    ),
    builtin(
        "git",
        Family::Git,
        Kind::Text,
        false,
        r"^On branch (?<match>\S+)",
    ),
    builtin(
        "git",
        Family::Git,
        Kind::Text,
        false,
        r"^Your branch (?:is|and)\b[^']*'(?<match>[^']+)'",
    ),
    builtin(
        "path",
        Family::Path,
        Kind::Path,
        false,
        concat!(
            r"(?:(?:[\w@.+~-]+)?/[\w@.+~/-]*",
            // Any word can be a filename. Place::candidate decides.
            r"|\.?\w[\w.+-]*)(?::[0-9]+(?::[0-9]+)?)?"
        ),
    ),
    builtin(
        "id",
        Family::Id,
        Kind::Text,
        false,
        concat!(
            r"(?i)\b[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\b",
            r"|\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}(?::[0-9]+)?\b|\b[0-9a-f]{7,64}\b",
            r"|#[0-9a-f]{6}\b|\b0x[0-9a-f]+\b|\b[0-9]{4,}\b"
        ),
    ),
];

/// Compile the user's patterns and the built-in ones.
///
/// `only` is a comma-separated list of names, and keeps just those patterns.
pub fn compile(custom: &[(String, String)], only: Option<&str>) -> Result<Vec<Rule>> {
    let only: Option<Vec<&str>> = only.map(|names| names.split(',').map(str::trim).collect());
    let wanted = |name: &str| only.as_ref().is_none_or(|names| names.contains(&name));
    for name in only.iter().flatten() {
        if !BUILTINS.iter().any(|b| b.name == *name) && !custom.iter().any(|(n, _)| n == name) {
            return Err(format!("Unknown pattern \"{name}\".").into());
        }
    }
    let mut rules = Vec::new();
    for (name, source) in custom.iter().filter(|(name, _)| wanted(name)) {
        let regex = Regex::new(source).map_err(|error| {
            // The first lines show the pattern again. The last one is the reason.
            let error = error.to_string();
            let reason = error.lines().last().unwrap_or_default();
            format!("Invalid @pluck-pattern-{name}: {reason}")
        })?;
        rules.push(Rule {
            family: Family::Custom,
            kind: Kind::Text,
            regex,
            whole: false,
            shield: false,
        });
    }
    for builtin in BUILTINS {
        // Parts of a URL or of a call trace look like paths.
        let shield = !wanted(builtin.name);
        if shield && !matches!(builtin.family, Family::Url | Family::Kernel) {
            continue;
        }
        rules.push(Rule {
            family: builtin.family,
            kind: builtin.kind,
            regex: Regex::new(builtin.regex)?,
            whole: builtin.whole,
            shield,
        });
    }
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_name_the_pattern() {
        let custom = [("ticket".to_owned(), "(?=x)".to_owned())];
        let error = compile(&custom, None).unwrap_err().to_string();
        assert!(error.contains("@pluck-pattern-ticket"), "{error}");
        assert!(error.contains("look-around"), "{error}");
        // A pattern that is not in use cannot break the others.
        assert!(compile(&custom, Some("url")).is_ok());
        let error = compile(&[], Some("url,sha")).unwrap_err().to_string();
        assert!(error.contains("\"sha\""), "{error}");
    }
}
