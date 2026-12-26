//! Rules for what a folder transfer leaves out.
//!
//! The sender applies them while it lists the folder, so a left out file never becomes a
//! part of the manifest. Rules only compare names below the source folder. They cannot
//! refer to anything outside of it.
use std::collections::HashSet;

use serde::{Deserialize, Serialize};

pub const MAX_RULES: usize = 200;
const MAX_RULE_LENGTH: usize = 256;

/// Every kind of rule ignores letter case. A rule without `/` applies at any depth, and
/// one with `/` to that path below the source folder, so `/build` only means a `build` at
/// its top. `*` and `?` stand for characters of one name, `**` for any number of folders.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    pub directories: Vec<String>,
    pub files: Vec<String>,
    /// With or without the dot in front.
    pub extensions: Vec<String>,
    /// These apply to files and to folders. A `/` at the end limits one to folders.
    pub patterns: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Applies {
    Directories,
    Files,
    Both,
}

#[derive(Debug)]
struct Rule {
    label: String,
    applies: Applies,
    /// The names of a path in small letters.
    pattern: Vec<Vec<char>>,
    anywhere: bool,
}

/// Checked rules in the form that a scan uses.
#[derive(Debug, Default)]
pub struct Matcher {
    rules: Vec<Rule>,
}

/// What one rule has left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Applied {
    pub rule: String,
    pub files: u64,
    pub bytes: u64,
}

impl Rules {
    pub fn is_empty(&self) -> bool {
        self.directories.is_empty()
            && self.files.is_empty()
            && self.extensions.is_empty()
            && self.patterns.is_empty()
    }

    /// Check all rules. The error names the first one that cannot be used.
    pub fn compile(&self) -> Result<Matcher, String> {
        let count = self.directories.len()
            + self.files.len()
            + self.extensions.len()
            + self.patterns.len();
        if count > MAX_RULES {
            return Err(format!("At most {MAX_RULES} exclusion rules can be used"));
        }
        let mut rules: Vec<Rule> = Vec::with_capacity(count);
        let mut seen = HashSet::new();
        let mut add = |text: &str, applies, extension: bool| -> Result<(), String> {
            let rule = read(text, applies, extension)
                .map_err(|reason| format!("“{}” cannot be used as an exclusion. {reason}.", text.trim()))?;
            if seen.insert(rule.label.clone()) {
                rules.push(rule);
            }
            Ok(())
        };
        for text in &self.directories {
            add(text, Applies::Directories, false)?;
        }
        for text in &self.files {
            add(text, Applies::Files, false)?;
        }
        for text in &self.extensions {
            add(text, Applies::Files, true)?;
        }
        for text in &self.patterns {
            let directory = text.trim().ends_with(['/', '\\']);
            add(text, if directory { Applies::Directories } else { Applies::Both }, false)?;
        }
        Ok(Matcher { rules })
    }
}

fn read(text: &str, applies: Applies, extension: bool) -> Result<Rule, &'static str> {
    let text = text.trim();
    if text.len() > MAX_RULE_LENGTH {
        return Err("It is longer than 256 bytes");
    }
    if text.chars().any(char::is_control) {
        return Err("It contains a control character");
    }
    if extension {
        let name = text.trim_start_matches("*.").trim_start_matches('.');
        if name.is_empty() || name.contains(['/', '\\', ':', '*', '?']) {
            return Err("Enter an extension such as .log");
        }
        let label = format!("*.{name}");
        return Ok(Rule {
            pattern: vec![letters(&label)],
            label,
            applies,
            anywhere: true,
        });
    }
    let path = text.replace('\\', "/");
    // The source folder is the root of every rule, never the one of the file system.
    let inner = path.strip_prefix("./").or_else(|| path.strip_prefix('/'));
    let (path, at_top) = (inner.unwrap_or(&path), inner.is_some());
    if path.contains(':') {
        return Err("Enter a path inside the folder that you send");
    }
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        return Err("It is empty");
    }
    let names: Vec<&str> = path.split('/').collect();
    if names.iter().any(|name| matches!(*name, "." | "..")) {
        return Err("It must not leave the folder that you send");
    }
    if names.iter().any(|name| name.is_empty()) {
        return Err("It contains an empty folder name");
    }
    if names.iter().all(|name| name.chars().all(|character| character == '*')) {
        return Err("It would leave out everything");
    }
    let anywhere = names.len() == 1 && !at_top;
    let mut label = if at_top && names.len() == 1 { format!("/{path}") } else { path.to_owned() };
    if applies == Applies::Directories {
        label.push('/');
    }
    Ok(Rule {
        label,
        applies,
        anywhere,
        pattern: names.into_iter().map(letters).collect(),
    })
}

fn letters(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

impl Matcher {
    /// The number of the first rule that leaves out an entry. Entries inside a folder
    /// that is left out are not asked for.
    pub fn find(&self, path: &str, directory: bool) -> Option<usize> {
        if self.rules.is_empty() {
            return None;
        }
        let names: Vec<_> = path.split('/').map(letters).collect();
        self.rules.iter().position(|rule| {
            let applies = match rule.applies {
                Applies::Both => true,
                Applies::Directories => directory,
                Applies::Files => !directory,
            };
            applies
                && if rule.anywhere {
                    names.last().is_some_and(|name| matches_name(&rule.pattern[0], name))
                } else {
                    matches_path(&rule.pattern, &names)
                }
        })
    }

    pub fn label(&self, rule: usize) -> &str {
        &self.rules[rule].label
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
}

/// Compare without recursion, so a hostile pattern only costs its length times the name.
fn matches_name(pattern: &[char], name: &[char]) -> bool {
    wildcard(pattern, name, |part| *part == '*', |part, letter| *part == '?' || part == letter)
}

fn matches_path(pattern: &[Vec<char>], names: &[Vec<char>]) -> bool {
    wildcard(
        pattern,
        names,
        |part| part[..] == ['*', '*'],
        |part, name| matches_name(part, name),
    )
}

fn wildcard<P, T>(
    pattern: &[P],
    text: &[T],
    is_any: impl Fn(&P) -> bool,
    fits: impl Fn(&P, &T) -> bool,
) -> bool {
    let (mut at, mut next) = (0, 0);
    // The last position from which a wildcard can take one more item.
    let mut retry = None;
    while at < text.len() {
        if next < pattern.len() && is_any(&pattern[next]) {
            next += 1;
            retry = Some((next, at));
        } else if next < pattern.len() && fits(&pattern[next], &text[at]) {
            next += 1;
            at += 1;
        } else if let Some((after, from)) = retry {
            next = after;
            at = from + 1;
            retry = Some((after, at));
        } else {
            return false;
        }
    }
    pattern[next..].iter().all(is_any)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn names_extensions_and_paths_select_what_is_left_out() {
        let rules = Rules {
            directories: strings(&["target", "build/cache", "/out"]),
            files: strings(&["Thumbs.db", "secret-*.txt"]),
            extensions: strings(&[".log", "tar.gz"]),
            patterns: strings(&["docs/**/draft?.md", "tmp*/", "**/obj"]),
        };
        let matcher = rules.compile().unwrap();
        for (path, directory, expected) in [
            ("target", true, Some("target/")),
            ("crates/a/Target", true, Some("target/")),
            ("target", false, None),
            ("out", true, Some("/out/")),
            ("a/out", true, None),
            ("build/cache", true, Some("build/cache/")),
            ("other/build/cache", true, None),
            ("a/thumbs.DB", false, Some("Thumbs.db")),
            ("secret-1.txt", false, Some("secret-*.txt")),
            ("a/b.LOG", false, Some("*.log")),
            ("log", false, None),
            ("x.tar.gz", false, Some("*.tar.gz")),
            ("docs/draft1.md", false, Some("docs/**/draft?.md")),
            ("docs/a/b/draft2.md", false, Some("docs/**/draft?.md")),
            ("docs/a/draft12.md", false, None),
            ("a/tmp1", true, Some("tmp*/")),
            ("a/tmp1", false, None),
            ("a/b/obj", true, Some("**/obj")),
            ("obj", true, Some("**/obj")),
        ] {
            let found = matcher.find(path, directory).map(|rule| matcher.label(rule));
            assert_eq!(found, expected, "{path}");
        }
    }

    #[test]
    fn a_rule_cannot_leave_the_source_or_take_everything() {
        for text in [
            "", "  ", "//server/share", "C:\\Users", "/C:/", "../other", "/../other", "a/../b",
            "..", "a//b", "*", "/*", "**/*", "/", "./", "a\u{0}b",
        ] {
            let rules = Rules { patterns: strings(&[text]), ..Rules::default() };
            assert!(rules.compile().is_err(), "{text:?}");
        }
        for text in ["", ".", "a/b", "*"] {
            let rules = Rules { extensions: strings(&[text]), ..Rules::default() };
            assert!(rules.compile().is_err(), "{text:?}");
        }
        let many = Rules { files: vec!["a".to_owned(); MAX_RULES + 1], ..Rules::default() };
        assert!(many.compile().is_err());
        let long = Rules { files: vec!["a".repeat(257)], ..Rules::default() };
        assert!(long.compile().is_err());
        assert_eq!(Rules::default().compile().unwrap().len(), 0);
    }

    #[test]
    fn a_hostile_pattern_ends_quickly() {
        let rules = Rules { files: vec!["*a".repeat(100) + "b"], ..Rules::default() };
        let matcher = rules.compile().unwrap();
        assert_eq!(matcher.find(&"a".repeat(255), false), None);
    }
}
