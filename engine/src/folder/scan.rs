//! Build a manifest from a folder on the disk without following any links.
use std::fmt;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use super::exclusions::{Applied, Matcher};
use super::{Entry, Kind, MAX_ENTRIES, Manifest, check_path, check_root, too_many_entries};
use crate::file_limits::validate_filesize;

const ENCODING: &str = "The name uses an unsupported encoding";

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    /// A symbolic link or a junction. It is left out of the manifest.
    Link,
    /// A pipe, a socket or a device. It is left out of the manifest.
    SpecialFile,
    /// The folder cannot be sent with this entry.
    Unsupported(&'static str),
    /// The contents or the size are unknown, so the folder cannot be sent.
    Unreadable(String),
}

impl Problem {
    /// Whether the rest of the folder can be sent without the entry.
    pub fn is_skipped(&self) -> bool {
        matches!(self, Self::Link | Self::SpecialFile)
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Link => "Links are not followed",
            Self::SpecialFile => "Only files and folders can be sent",
            Self::Unsupported(reason) => reason,
            Self::Unreadable(error) => error,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Issue {
    pub path: String,
    pub problem: Problem,
}

#[derive(Debug)]
pub struct Scan {
    /// The scanned folder, with links in its own path resolved.
    pub location: PathBuf,
    /// Missing if any issue is more than a skipped entry. The copy would
    /// otherwise lack files without the user knowing.
    pub manifest: Option<Manifest>,
    /// Everything that was skipped or prevents sending, sorted by path.
    pub issues: Vec<Issue>,
    pub excluded: Excluded,
}

/// What the rules of the user have left out.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Excluded {
    /// Every rule that applied, in the order of the rules.
    pub rules: Vec<Applied>,
    /// Whether the numbers include everything inside the folders that were left out.
    pub complete: bool,
}

impl Excluded {
    pub fn files(&self) -> u64 {
        self.rules.iter().map(|rule| rule.files).sum()
    }

    pub fn bytes(&self) -> u64 {
        self.rules.iter().map(|rule| rule.bytes).sum()
    }
}

/// How long a preview can look into folders that are left out, and at how many entries.
const MEASURE_TIME: Duration = Duration::from_secs(3);
const MEASURE_ENTRIES: usize = 300_000;

/// List a whole folder. The check runs before every entry. Its error ends the scan.
pub fn scan(path: &Path, check: impl FnMut() -> io::Result<()>) -> io::Result<Scan> {
    scan_selected(path, &Matcher::default(), false, check)
}

/// List a folder without what the rules leave out. Measuring also looks into the folders
/// that are left out, in order to tell how much that saves.
pub fn scan_selected(
    path: &Path,
    exclusions: &Matcher,
    measure: bool,
    mut check: impl FnMut() -> io::Result<()>,
) -> io::Result<Scan> {
    let location = path.canonicalize()?;
    if !location.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "Select a folder",
        ));
    }
    let name = location.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "A whole drive cannot be sent. Select a folder.",
        )
    })?;
    let root = name.to_string_lossy().into_owned();
    let mut entries = Vec::new();
    let mut issues = Vec::new();
    if let Err(reason) = name.to_str().ok_or(ENCODING).and_then(check_root) {
        issues.push(Issue {
            path: root.clone(),
            problem: Problem::Unsupported(reason),
        });
    }

    let mut applied: Vec<Option<Applied>> = vec![None; exclusions.len()];
    let mut measuring = Measuring {
        deadline: Instant::now() + MEASURE_TIME,
        entries: MEASURE_ENTRIES,
        complete: true,
    };
    let mut visited = 0;
    let mut pending = vec![(location.clone(), String::new())];
    while let Some((directory, parent)) = pending.pop() {
        let items = match fs::read_dir(&directory) {
            Ok(items) => items,
            Err(error) if parent.is_empty() => return Err(error),
            Err(error) => {
                issues.push(unreadable(parent, &error));
                continue;
            }
        };
        for item in items {
            check()?;
            let item = match item {
                Ok(item) => item,
                Err(error) if parent.is_empty() => return Err(error),
                Err(error) => {
                    issues.push(unreadable(parent.clone(), &error));
                    break;
                }
            };
            // Skipped entries count as well, which also limits the issues.
            visited += 1;
            if visited > MAX_ENTRIES {
                return Err(too_many_entries());
            }
            let name = item.file_name();
            let mut path = name.to_string_lossy().into_owned();
            if !parent.is_empty() {
                path = format!("{parent}/{path}");
            }
            // The size in a Windows directory listing can be out of date.
            let metadata = match fs::symlink_metadata(item.path()) {
                Ok(metadata) => metadata,
                Err(error) => {
                    issues.push(unreadable(path, &error));
                    continue;
                }
            };
            if let Some(rule) = exclusions.find(&path, metadata.is_dir()) {
                let applied = applied[rule].get_or_insert_with(|| Applied {
                    rule: exclusions.label(rule).to_owned(),
                    files: 0,
                    bytes: 0,
                });
                if metadata.is_file() {
                    applied.files += 1;
                    applied.bytes += metadata.len();
                } else if metadata.is_dir() && measure {
                    measuring.add(item.path(), applied, &mut check)?;
                } else if metadata.is_dir() {
                    measuring.complete = false;
                }
                continue;
            }
            let supported = name.to_str().ok_or(ENCODING).and(check_path(&path));
            let kind = match classify(&metadata, supported) {
                Ok(kind) => kind,
                Err(problem) => {
                    issues.push(Issue { path, problem });
                    continue;
                }
            };
            if kind == Kind::Directory {
                pending.push((item.path(), path.clone()));
            }
            entries.push(Entry { path, kind });
        }
    }

    issues.sort_by(|a, b| a.path.cmp(&b.path));
    let manifest = if issues.iter().all(|issue| issue.problem.is_skipped()) {
        entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        Some(Manifest::new(root, entries)?)
    } else {
        None
    };
    Ok(Scan {
        location,
        manifest,
        issues,
        excluded: Excluded {
            rules: applied.into_iter().flatten().collect(),
            complete: measuring.complete,
        },
    })
}

/// Counts the contents of folders that are left out, up to a common limit.
struct Measuring {
    deadline: Instant,
    entries: usize,
    complete: bool,
}

impl Measuring {
    /// What cannot be read is not sent either, so it only makes the numbers incomplete.
    fn add(
        &mut self,
        directory: PathBuf,
        applied: &mut Applied,
        check: &mut impl FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        let mut pending = vec![directory];
        while let Some(directory) = pending.pop() {
            let Ok(items) = fs::read_dir(&directory) else {
                self.complete = false;
                continue;
            };
            for item in items {
                check()?;
                if self.entries == 0 || Instant::now() >= self.deadline {
                    self.complete = false;
                    return Ok(());
                }
                self.entries -= 1;
                // This does not follow links.
                let Some(metadata) = item.ok().and_then(|item| {
                    let metadata = item.metadata().ok()?;
                    Some((item.path(), metadata))
                }) else {
                    self.complete = false;
                    continue;
                };
                match metadata {
                    (_, metadata) if metadata.is_symlink() => {}
                    (path, metadata) if metadata.is_dir() => pending.push(path),
                    (_, metadata) if metadata.is_file() => {
                        applied.files += 1;
                        applied.bytes += metadata.len();
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

/// A link is skipped whatever its name is, because the name is never sent.
///
/// On Windows, `is_symlink` also covers junctions. It does not cover files that
/// OneDrive keeps in the cloud, although they are reparse points too.
fn classify(metadata: &Metadata, supported: Result<(), &'static str>) -> Result<Kind, Problem> {
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        return Err(Problem::Link);
    }
    if !file_type.is_dir() && !file_type.is_file() {
        return Err(Problem::SpecialFile);
    }
    supported.map_err(Problem::Unsupported)?;
    if file_type.is_dir() {
        return Ok(Kind::Directory);
    }
    let size = metadata.len();
    validate_filesize(size)
        .map_err(|_| Problem::Unsupported("The file exceeds the 1 TiB size limit"))?;
    Ok(Kind::File {
        size,
        modified: modified(metadata),
    })
}

/// Milliseconds since the Unix epoch, or zero if the disk stores no usable time.
pub fn modified(metadata: &Metadata) -> i64 {
    let Ok(time) = metadata.modified() else {
        return 0;
    };
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).unwrap_or(0),
        Err(before) => i64::try_from(before.duration().as_millis()).map_or(0, |time| -time),
    }
}

fn unreadable(path: String, error: &io::Error) -> Issue {
    Issue {
        path,
        problem: Problem::Unreadable(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::MAX_DEPTH;
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn scan(path: &Path) -> io::Result<Scan> {
        super::scan(path, || Ok(()))
    }

    /// The desktop app runs these tests as well and has no crate for this.
    struct Temporary(PathBuf);

    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A folder in a temporary directory. The resolved path lets Windows create
    /// names that it normally refuses.
    fn folder() -> (Temporary, PathBuf) {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("onyx-scan-{}-{number}", std::process::id());
        let path = std::env::temp_dir().canonicalize().unwrap().join(name);
        fs::create_dir(&path).unwrap();
        let root = path.join("My folder");
        fs::create_dir(&root).unwrap();
        (Temporary(path), root)
    }

    #[cfg(unix)]
    fn link_directory(target: &Path, link: &Path) {
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    /// Junctions need no special rights, unlike symbolic links.
    #[cfg(windows)]
    fn link_directory(target: &Path, link: &Path) {
        let plain = |path: &Path| path.to_str().unwrap().replace(r"\\?\", "");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &plain(link), &plain(target)])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn paths(manifest: &Manifest) -> Vec<&str> {
        manifest
            .entries()
            .iter()
            .map(|entry| entry.path.as_str())
            .collect()
    }

    #[test]
    fn nested_files_and_empty_folders_are_listed() {
        let (_temporary, root) = folder();
        fs::create_dir_all(root.join("src/deep/empty")).unwrap();
        fs::write(root.join("src/deep/Zażółć (1).txt"), b"12345").unwrap();
        fs::write(root.join("src-notes.txt"), b"12").unwrap();
        fs::write(root.join(".gitignore"), b"").unwrap();

        let scan = scan(&root).unwrap();
        assert_eq!(scan.location, root);
        assert_eq!(scan.issues, []);
        let manifest = scan.manifest.unwrap();
        assert_eq!(manifest.root(), "My folder");
        assert_eq!(manifest.total_bytes(), 7);
        assert_eq!(
            paths(&manifest),
            [
                ".gitignore",
                "src",
                "src-notes.txt",
                "src/deep",
                "src/deep/Zażółć (1).txt",
                "src/deep/empty",
            ]
        );
        assert_eq!(manifest.entries()[5].kind, Kind::Directory);
        let Kind::File { size, modified } = manifest.entries()[4].kind else {
            panic!("expected a file");
        };
        assert_eq!(size, 5);
        assert!(modified > 1_700_000_000_000);
        assert_eq!(Manifest::decode(&manifest.encode()).unwrap(), manifest);
    }

    #[test]
    fn links_are_skipped_and_reported_without_reading_their_target() {
        let (temporary, root) = folder();
        let outside = temporary.0.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("secret.txt"), b"secret").unwrap();
        fs::write(root.join("kept.txt"), b"kept").unwrap();
        link_directory(&outside, &root.join("link"));
        // A link to its own parent would never end if it was followed.
        link_directory(&root, &root.join("loop"));

        let result = scan(&root).unwrap();
        assert_eq!(paths(&result.manifest.unwrap()), ["kept.txt"]);
        let skipped: Vec<_> = result
            .issues
            .iter()
            .map(|issue| (issue.path.as_str(), &issue.problem))
            .collect();
        assert_eq!(
            skipped,
            [("link", &Problem::Link), ("loop", &Problem::Link)]
        );

        // A link that the user selects directly is resolved, as for single files.
        let selected = scan(&root.join("link")).unwrap();
        assert_eq!(selected.location, outside);
        assert_eq!(selected.manifest.unwrap().root(), "outside");
    }

    #[cfg(unix)]
    #[test]
    fn special_files_and_file_links_are_skipped() {
        let (_temporary, root) = folder();
        let _socket = std::os::unix::net::UnixListener::bind(root.join("socket")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", root.join("con")).unwrap();
        let result = scan(&root).unwrap();
        assert!(result.manifest.unwrap().entries().is_empty());
        assert_eq!(result.issues[0].problem, Problem::Link);
        assert_eq!(result.issues[1].problem, Problem::SpecialFile);
    }

    #[test]
    fn unsupported_entries_prevent_sending_and_are_all_reported() {
        let (_temporary, root) = folder();
        fs::create_dir_all(root.join("a/nul")).unwrap();
        fs::write(root.join("a/nul/hidden.txt"), b"").unwrap();
        fs::write(root.join("con.txt"), b"").unwrap();
        fs::write(root.join("fine.txt"), b"").unwrap();
        let mut deep = root.clone();
        deep.extend(["d"; MAX_DEPTH + 2]);
        fs::create_dir_all(&deep).unwrap();

        let result = scan(&root).unwrap();
        assert!(result.manifest.is_none());
        let reported: Vec<_> = result
            .issues
            .iter()
            .map(|issue| (issue.path.as_str(), issue.problem.is_skipped()))
            .collect();
        let too_deep = vec!["d"; MAX_DEPTH + 1].join("/");
        assert_eq!(
            reported,
            [("a/nul", false), ("con.txt", false), (&too_deep, false)]
        );
    }

    #[test]
    fn exclusions_shape_the_manifest_and_are_measured() {
        use super::super::exclusions::Rules;
        let (temporary, root) = folder();
        fs::create_dir_all(root.join("src/target/deep")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join("src/main.rs"), b"1234").unwrap();
        fs::write(root.join("src/target/deep/a.bin"), b"12").unwrap();
        fs::write(root.join("target/b.bin"), b"123").unwrap();
        fs::write(root.join("debug.log"), b"12345").unwrap();
        // The contents of a link belong to another place.
        fs::write(temporary.0.join("outside.bin"), b"outside").unwrap();
        link_directory(&temporary.0, &root.join("target/link"));

        let rules = Rules {
            directories: vec!["target".into(), "missing".into()],
            extensions: vec!["log".into()],
            ..Rules::default()
        };
        let matcher = rules.compile().unwrap();
        let measured = scan_selected(&root, &matcher, true, || Ok(())).unwrap();
        let manifest = measured.manifest.unwrap();
        assert_eq!(paths(&manifest), ["src", "src/main.rs"]);
        assert!(measured.excluded.complete);
        assert_eq!((measured.excluded.files(), measured.excluded.bytes()), (3, 10));
        let applied: Vec<_> = measured
            .excluded
            .rules
            .iter()
            .map(|applied| (applied.rule.as_str(), applied.files, applied.bytes))
            .collect();
        assert_eq!(applied, [("target/", 2, 5), ("*.log", 1, 5)]);

        // The transfer lists the same files without looking into the others.
        let sent = scan_selected(&root, &matcher, false, || Ok(())).unwrap();
        assert_eq!(sent.manifest.unwrap(), manifest);
        assert!(!sent.excluded.complete);
        assert!(root.join("target/b.bin").is_file());
    }

    #[test]
    fn only_a_named_folder_can_be_scanned() {
        let (_temporary, root) = folder();
        let file = root.join("file.txt");
        fs::write(&file, b"").unwrap();
        assert_eq!(
            scan(&file).unwrap_err().kind(),
            io::ErrorKind::NotADirectory
        );
        assert!(scan(&root.join("missing")).is_err());
        let drive = root.ancestors().last().unwrap();
        assert_eq!(scan(drive).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
}
