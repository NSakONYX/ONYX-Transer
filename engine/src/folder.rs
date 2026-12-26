//! The contents of a folder that is sent in one ONB6 session. An ONB7 session
//! lists its files in the same format.
//!
//! A manifest lists every directory and file below the root folder. Paths are
//! relative to the root and use `/` on all systems. The sender builds a manifest
//! from a scan and the receiver decodes it, so both apply the same checks.
//!
//! All integers are big-endian. The manifest is the root name, a `u32` entry
//! count and the entries in ascending byte order of their paths. An entry is a
//! type byte and a path. A file adds its size as `u64` and its modification
//! time as `i64`. Every name and path has a `u16` length prefix.
use std::collections::{HashMap, HashSet};
use std::io;

use crate::file_limits::{
    MAX_FILE_SIZE, MAX_FILENAME_LENGTH, is_bidi_control, is_reserved_name, validate_filesize,
};

// The desktop app includes this file by its path as well.
#[path = "folder/exclusions.rs"]
pub mod exclusions;
#[path = "folder/scan.rs"]
pub mod scan;

pub const MAX_ENTRIES: usize = 100_000;
pub const MAX_DEPTH: usize = 64;
/// macOS does not accept longer paths.
pub const MAX_PATH_LENGTH: usize = 1024;
pub const MAX_MANIFEST_SIZE: usize = 16 * 1024 * 1024;
pub const MAX_TOTAL_SIZE: u64 = MAX_FILE_SIZE;

const DIRECTORY: u8 = 0;
const FILE: u8 = 1;
/// The receiver keeps unfinished transfers under names with this prefix.
const PRIVATE_PREFIX: &str = ".onyx-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Directory,
    File {
        size: u64,
        /// Milliseconds since the Unix epoch.
        modified: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub kind: Kind,
}

/// A file of a manifest.
#[derive(Clone, Copy, Debug)]
pub struct File<'a> {
    pub path: &'a str,
    pub size: u64,
    pub modified: i64,
}

/// Every existing value has passed all checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    root: String,
    entries: Vec<Entry>,
    total_bytes: u64,
}

impl Manifest {
    /// Entries must be in ascending order of their paths. This also rules out
    /// repeated paths.
    pub fn new(root: String, entries: Vec<Entry>) -> io::Result<Self> {
        check_root(&root).map_err(invalid)?;
        if entries.len() > MAX_ENTRIES {
            return Err(too_many_entries());
        }
        let mut directories = HashSet::new();
        let mut previous = None;
        let mut total_bytes = 0_u64;
        let mut encoded_size = 2 + root.len() + 4;
        for entry in &entries {
            let path = entry.path.as_str();
            check_path(path).map_err(invalid)?;
            if previous.is_some_and(|previous| previous >= path) {
                return Err(invalid("Folder entries are repeated or out of order"));
            }
            previous = Some(path);
            if let Some((parent, _)) = path.rsplit_once('/')
                && !directories.contains(parent)
            {
                return Err(invalid("A folder entry has no parent folder"));
            }
            encoded_size += 3 + path.len();
            match entry.kind {
                Kind::Directory => {
                    directories.insert(path);
                }
                Kind::File { size, .. } => {
                    validate_filesize(size)?;
                    // Both values are limited, so this cannot overflow.
                    total_bytes += size;
                    if total_bytes > MAX_TOTAL_SIZE {
                        return Err(invalid("The files exceed the 1 TiB size limit together"));
                    }
                    encoded_size += 16;
                }
            }
        }
        if encoded_size > MAX_MANIFEST_SIZE {
            return Err(manifest_too_large());
        }
        Ok(Self {
            root,
            entries,
            total_bytes,
        })
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    #[cfg(test)]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// The files in the order in which they are sent.
    pub fn files(&self) -> impl Iterator<Item = File<'_>> {
        self.entries.iter().filter_map(|entry| match entry.kind {
            Kind::Directory => None,
            Kind::File { size, modified } => Some(File {
                path: &entry.path,
                size,
                modified,
            }),
        })
    }

    /// Every directory comes after its parent.
    pub fn directories(&self) -> impl Iterator<Item = &str> {
        self.entries
            .iter()
            .filter(|entry| entry.kind == Kind::Directory)
            .map(|entry| entry.path.as_str())
    }

    /// Pairs of paths that differ only in letter case. A disk that ignores case
    /// cannot hold both, so its receiver must refuse the folder.
    ///
    /// This does not find names that differ only in Unicode normalization.
    /// Creating the second one fails on a disk that treats them as equal.
    pub fn case_collisions(&self) -> Vec<(&str, &str)> {
        let mut seen = HashMap::new();
        let mut collisions = Vec::new();
        for entry in &self.entries {
            let path = entry.path.as_str();
            if let Some(first) = seen.insert(fold_case(path), path) {
                collisions.push((first, path));
            }
        }
        collisions
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut data = Vec::new();
        put_text(&mut data, &self.root);
        data.extend((self.entries.len() as u32).to_be_bytes());
        for entry in &self.entries {
            match entry.kind {
                Kind::Directory => {
                    data.push(DIRECTORY);
                    put_text(&mut data, &entry.path);
                }
                Kind::File { size, modified } => {
                    data.push(FILE);
                    put_text(&mut data, &entry.path);
                    data.extend(size.to_be_bytes());
                    data.extend(modified.to_be_bytes());
                }
            }
        }
        data
    }

    pub fn decode(mut data: &[u8]) -> io::Result<Self> {
        if data.len() > MAX_MANIFEST_SIZE {
            return Err(manifest_too_large());
        }
        let root = take_text(&mut data)?;
        let count = u32::from_be_bytes(take(&mut data)?) as usize;
        if count > MAX_ENTRIES {
            return Err(too_many_entries());
        }
        // The count is a claim, so memory grows only with the received entries.
        let mut entries = Vec::new();
        for _ in 0..count {
            let [kind] = take(&mut data)?;
            let path = take_text(&mut data)?;
            let kind = match kind {
                DIRECTORY => Kind::Directory,
                FILE => Kind::File {
                    size: u64::from_be_bytes(take(&mut data)?),
                    modified: i64::from_be_bytes(take(&mut data)?),
                },
                _ => return Err(invalid("Unknown folder entry type")),
            };
            entries.push(Entry { path, kind });
        }
        if !data.is_empty() {
            return Err(invalid("Unexpected data after the folder manifest"));
        }
        Self::new(root, entries)
    }
}

/// Check one name in a folder. ONB6 allows more names than ONB5, but only those
/// that Windows, Linux and macOS can all store without changing them.
pub fn check_name(name: &str) -> Result<(), &'static str> {
    if matches!(name, "" | "." | "..") {
        return Err("The name is empty or refers to another folder");
    }
    if name.len() > MAX_FILENAME_LENGTH {
        return Err("The name is longer than 255 bytes");
    }
    for character in name.chars() {
        if matches!(
            character,
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
        ) {
            return Err("The name contains a character that Windows does not allow");
        }
        if character.is_control()
            || is_bidi_control(character)
            || matches!(character, '\u{2028}' | '\u{2029}')
        {
            return Err("The name contains an invisible control character");
        }
    }
    if name.ends_with(['.', ' ']) {
        return Err("The name ends with a dot or a space");
    }
    if is_reserved_name(name) {
        return Err("Windows reserves this name");
    }
    Ok(())
}

/// Check a path below the root folder. Absolute paths have an empty first name.
pub fn check_path(path: &str) -> Result<(), &'static str> {
    if path.len() > MAX_PATH_LENGTH {
        return Err("The path is longer than 1024 bytes");
    }
    if path.split('/').count() > MAX_DEPTH {
        return Err("The path has more than 64 levels");
    }
    path.split('/').try_for_each(check_name)
}

/// Check a name that appears in the receive directory: that of a folder itself or
/// of a single file.
pub fn check_root(name: &str) -> Result<(), &'static str> {
    check_name(name)?;
    if name
        .get(..PRIVATE_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(PRIVATE_PREFIX))
    {
        return Err("ONYX Transfer reserves names that start with “.onyx-”");
    }
    Ok(())
}

/// Compare like NTFS, which maps single characters. A longer mapping would
/// report "Straße" and "Strasse", which Windows can tell apart.
fn fold_case(path: &str) -> String {
    path.chars()
        .map(|character| {
            let mut upper = character.to_uppercase();
            let upper = match upper.len() {
                1 => upper.next().unwrap_or(character),
                _ => character,
            };
            let mut lower = upper.to_lowercase();
            match lower.len() {
                1 => lower.next().unwrap_or(upper),
                _ => upper,
            }
        })
        .collect()
}

fn put_text(data: &mut Vec<u8>, text: &str) {
    // Checked names and paths are much shorter than the prefix allows.
    data.extend((text.len() as u16).to_be_bytes());
    data.extend(text.as_bytes());
}

fn take<const N: usize>(data: &mut &[u8]) -> io::Result<[u8; N]> {
    let (value, rest) = data.split_first_chunk().ok_or_else(incomplete)?;
    *data = rest;
    Ok(*value)
}

fn take_text(data: &mut &[u8]) -> io::Result<String> {
    let length = usize::from(u16::from_be_bytes(take(data)?));
    let (text, rest) = data.split_at_checked(length).ok_or_else(incomplete)?;
    *data = rest;
    String::from_utf8(text.to_vec()).map_err(|_| invalid("A folder entry name is not valid UTF-8"))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn incomplete() -> io::Error {
    invalid("The folder manifest is incomplete")
}

fn too_many_entries() -> io::Error {
    invalid("The folder has more than 100,000 entries")
}

fn manifest_too_large() -> io::Error {
    invalid("The list of files in the folder exceeds 16 MiB")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_limits::validate_filename;

    fn directory(path: &str) -> Entry {
        Entry {
            path: path.to_owned(),
            kind: Kind::Directory,
        }
    }

    fn file(path: &str, size: u64) -> Entry {
        Entry {
            path: path.to_owned(),
            kind: Kind::File { size, modified: 5 },
        }
    }

    fn manifest(entries: Vec<Entry>) -> io::Result<Manifest> {
        Manifest::new("Root".to_owned(), entries)
    }

    /// Encode without any checks, like a hostile sender.
    fn encode(entries: Vec<Entry>) -> Vec<u8> {
        Manifest {
            root: "Root".to_owned(),
            entries,
            total_bytes: 0,
        }
        .encode()
    }

    #[test]
    fn folder_names_are_wider_than_single_file_names_but_still_portable() {
        for name in [
            "report (1).pdf",
            "a+b & c, [d] #1 @2 $3 'e' {f} 100%.txt",
            ".gitignore",
            // macOS puts a narrow no-break space in names of screenshots.
            "Screenshot at 3.04.05\u{202f}PM.png",
            "東京\u{3000}写真.jpg",
        ] {
            assert_eq!(check_name(name), Ok(()), "{name}");
            // The rule for ONB5 has not changed.
            assert!(validate_filename(name).is_err(), "{name}");
        }
        for name in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "C:",
            "file:stream",
            "what?",
            "line\nbreak",
            "a\u{202e}b",
            "a\u{2028}b",
            "ends.",
            "ends ",
            "nul",
            "Con.txt",
            "COM¹.log",
            "conin$",
        ] {
            assert!(check_name(name).is_err(), "{name:?}");
        }
        assert!(check_name(&"a".repeat(255)).is_ok());
        assert!(check_name(&"ą".repeat(128)).is_err());
        assert!(check_root(".config").is_ok());
        assert!(check_root(".ONYX-key.part").is_err());
    }

    #[test]
    fn manifest_keeps_the_structure_and_has_a_fixed_encoding() {
        let original = manifest(vec![
            directory("a"),
            file("a-b.txt", 7),
            directory("a/empty"),
            file("a/ż.bin", 0),
        ])
        .unwrap();
        assert_eq!(original.total_bytes(), 7);
        assert_eq!(Manifest::decode(&original.encode()).unwrap(), original);

        let small = manifest(vec![directory("d"), file("d/f", 258)]).unwrap();
        let expected = b"\0\x04Root\0\0\0\x02\
            \0\0\x01d\
            \x01\0\x03d/f\0\0\0\0\0\0\x01\x02\0\0\0\0\0\0\0\x05";
        assert_eq!(small.encode(), expected);

        let empty = manifest(Vec::new()).unwrap();
        assert_eq!(Manifest::decode(&empty.encode()).unwrap(), empty);
    }

    #[test]
    fn hostile_manifests_are_rejected() {
        for entries in [
            vec![file("../x", 1)],
            vec![file("/etc/x", 1)],
            vec![file("C:/x", 1)],
            vec![file("a\\..\\x", 1)],
            vec![directory("a"), file("a/../x", 1)],
            vec![directory("a"), file("a//x", 1)],
            vec![directory("a/")],
            // The parent is missing, or it is a file.
            vec![file("a/x", 1)],
            vec![file("a", 1), file("a/x", 1)],
            // Repeated and unordered.
            vec![file("a", 1), file("a", 1)],
            vec![directory("a"), file("a", 1)],
            vec![file("b", 1), file("a", 1)],
            vec![file("a", MAX_FILE_SIZE + 1)],
            vec![file("a", MAX_FILE_SIZE), file("b", 1)],
        ] {
            assert!(
                Manifest::decode(&encode(entries.clone())).is_err(),
                "{entries:?}"
            );
        }

        let valid = encode(vec![directory("d"), file("d/f", 1)]);
        assert!(Manifest::decode(&valid).is_ok());
        for length in 0..valid.len() {
            assert!(Manifest::decode(&valid[..length]).is_err());
        }
        assert!(Manifest::decode(&[&valid[..], b"\0"].concat()).is_err());
        let mut unknown = valid.clone();
        // The type of the first entry follows the root name and the count.
        unknown[10] = 2;
        assert!(Manifest::decode(&unknown).is_err());
        let mut count = valid;
        count[6..10].copy_from_slice(&(MAX_ENTRIES as u32 + 1).to_be_bytes());
        assert!(Manifest::decode(&count).is_err());
    }

    #[test]
    fn limits_cover_depth_path_length_count_and_manifest_size() {
        assert!(check_path(&vec!["d"; MAX_DEPTH].join("/")).is_ok());
        assert!(check_path(&vec!["d"; MAX_DEPTH + 1].join("/")).is_err());
        let long = [&"x".repeat(200)[..]; 5].join("/");
        assert!(check_path(&long).is_ok());
        assert!(check_path(&format!("{long}/{}", "x".repeat(20))).is_err());

        let entries = |count: usize, name: &str| {
            (0..count)
                .map(|id| file(&format!("{id:06}{name}"), 1))
                .collect()
        };
        assert!(manifest(entries(MAX_ENTRIES, "")).is_ok());
        assert!(manifest(entries(MAX_ENTRIES + 1, "")).is_err());
        assert!(manifest(entries(MAX_ENTRIES, &"x".repeat(200))).is_err());
        assert!(Manifest::decode(&vec![0; MAX_MANIFEST_SIZE + 1]).is_err());
    }

    #[test]
    fn paths_that_differ_only_in_case_are_reported() {
        let folder = manifest(vec![
            directory("Docs"),
            file("Docs/a", 1),
            file("MAKEFILE", 1),
            file("Makefile", 1),
            file("Strasse", 1),
            file("Straße", 1),
            directory("docs"),
            file("docs/b", 1),
            file("Ż", 1),
            file("ż", 1),
        ])
        .unwrap();
        assert_eq!(
            folder.case_collisions(),
            [("MAKEFILE", "Makefile"), ("Docs", "docs"), ("Ż", "ż")]
        );
    }
}
