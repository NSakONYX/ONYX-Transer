use std::{
    fs::{self, File},
    io,
    path::Path,
};

use serde::Serialize;

use crate::{
    backend::{api::ApiError, model::Rules},
    file_limits::validate_filesize,
    folder::{
        check_root,
        exclusions::{self, Applied, Matcher},
        scan,
    },
};

/// The names of skipped entries that the interface can list.
const LISTED_ENTRIES: usize = 20;

#[derive(Serialize)]
pub struct SelectedFile {
    id: String,
    path: String,
    name: String,
    bytes: Option<u64>,
    error: Option<String>,
    folder: Option<SelectedFolder>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct SelectedFolder {
    files: usize,
    skipped: usize,
    /// The first skipped entries.
    skipped_paths: Vec<String>,
    excluded: Option<Excluded>,
}

/// What the rules of the user leave out of a folder.
#[derive(Debug, PartialEq, Serialize)]
pub struct Excluded {
    files: u64,
    bytes: u64,
    /// Whether everything could be counted in a short time.
    complete: bool,
    rules: Vec<Applied>,
}

/// Check rules before a folder is read. The error names the first unusable one.
pub fn compile(rules: Rules) -> Result<Matcher, ApiError> {
    exclusions::Rules {
        directories: rules.directories,
        files: rules.files,
        extensions: rules.extensions,
        patterns: rules.patterns,
    }
    .compile()
    .map_err(|detail| {
        let mut error = ApiError::new("exclusions", "An exclusion rule cannot be used.");
        error.detail = Some(detail);
        error
    })
}

pub fn inspect(path: String, exclusions: &Matcher) -> SelectedFile {
    let source = Path::new(&path);
    let mut selected = SelectedFile {
        id: path.clone(),
        name: source
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&path)
            .to_owned(),
        path: path.clone(),
        bytes: None,
        error: None,
        folder: None,
    };
    if let Err(message) = read_metadata(source, exclusions, &mut selected) {
        selected.error = Some(message);
    }
    selected
}

fn read_metadata(
    source: &Path,
    exclusions: &Matcher,
    selected: &mut SelectedFile,
) -> Result<(), String> {
    if !source.is_absolute() {
        return Err("An absolute path is required.".into());
    }
    let canonical = source.canonicalize().map_err(file_error)?;
    selected.id = canonical
        .to_str()
        .ok_or("Unsupported path encoding.")?
        .to_owned();
    let name = canonical
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Unsupported filename.")?;
    selected.name = name.to_owned();
    let metadata = fs::metadata(&canonical).map_err(file_error)?;
    if metadata.is_dir() {
        return read_folder(&canonical, exclusions, selected);
    }
    if !metadata.is_file() {
        return Err("Select a regular file.".into());
    }
    selected.bytes = Some(metadata.len());
    open_regular(&canonical).map_err(file_error)?;
    check_root(name).map_err(|problem| format!("{problem}."))?;
    validate_filesize(metadata.len()).map_err(|error| error.to_string())
}

fn read_folder(
    path: &Path,
    exclusions: &Matcher,
    selected: &mut SelectedFile,
) -> Result<(), String> {
    let scan = scan::scan_selected(path, exclusions, true, || Ok(())).map_err(folder_error)?;
    let (skipped, problems): (Vec<_>, Vec<_>) = scan
        .issues
        .into_iter()
        .partition(|issue| issue.problem.is_skipped());
    selected.folder = Some(SelectedFolder {
        files: scan
            .manifest
            .as_ref()
            .map_or(0, |manifest| manifest.files().count()),
        skipped: skipped.len(),
        skipped_paths: skipped
            .into_iter()
            .take(LISTED_ENTRIES)
            .map(|issue| issue.path)
            .collect(),
        excluded: (!exclusions.is_empty()).then(|| Excluded {
            files: scan.excluded.files(),
            bytes: scan.excluded.bytes(),
            complete: scan.excluded.complete,
            rules: scan.excluded.rules,
        }),
    });
    if let Some(manifest) = scan.manifest {
        selected.bytes = Some(manifest.total_bytes());
        return Ok(());
    }
    let more = match problems.len() {
        0 | 1 => String::new(),
        count => format!(" {} more entries have problems.", count - 1),
    };
    Err(problems.first().map_or_else(
        || "This folder cannot be sent.".into(),
        |issue| format!("“{}” cannot be sent. {}.{more}", issue.path, issue.problem),
    ))
}

fn folder_error(error: io::Error) -> String {
    match error.kind() {
        // The scanner explains why it refuses a folder.
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput => format!("{error}."),
        _ => file_error(error),
    }
}

pub(crate) fn open_regular(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    // A file replaced by a FIFO between metadata and open must not block IPC.
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Not a regular file"));
    }
    Ok(file)
}

fn file_error(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => "The file no longer exists.".into(),
        io::ErrorKind::PermissionDenied => "The file cannot be read. Check its permissions.".into(),
        _ => format!("Could not access the file. {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inspect(path: String) -> SelectedFile {
        super::inspect(path, &Matcher::default())
    }

    #[test]
    fn exclusions_are_checked_and_counted() {
        assert!(compile(Rules { patterns: vec!["../x".into()], ..Rules::default() }).is_err());
        let matcher =
            compile(Rules { directories: vec!["target".into()], ..Rules::default() }).unwrap();
        let directory = env::temp_dir().join(format!("onyx-exclusions-{}", std::process::id()));
        fs::create_dir_all(directory.join("target")).unwrap();
        fs::write(directory.join("target/app"), b"12345").unwrap();
        fs::write(directory.join("main.rs"), b"123").unwrap();
        let selected = super::inspect(directory.to_str().unwrap().into(), &matcher);
        fs::remove_dir_all(&directory).unwrap();
        assert_eq!((selected.bytes, &selected.error), (Some(3), &None));
        let excluded = selected.folder.unwrap().excluded.unwrap();
        assert_eq!((excluded.files, excluded.bytes, excluded.complete), (1, 5, true));
        assert_eq!(excluded.rules.len(), 1);
    }

    use std::{
        env,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn inspects_unicode_empty_files_folders_and_missing_paths() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = env::temp_dir().join(format!("onyx-file-metadata-{nonce}"));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("Zażółć 東京.txt");
        let file = File::create(&path).unwrap();
        let selected = inspect(path.to_str().unwrap().into());
        assert_eq!(selected.name, "Zażółć 東京.txt");
        assert_eq!(selected.bytes, Some(0));
        assert_eq!(selected.error, None);
        for (name, error) in [
            (".env", None),
            ("report [final] (1) & co.pdf", None),
            (
                ".onyx-1.part",
                Some("ONYX Transfer reserves names that start with “.onyx-”."),
            ),
        ] {
            let path = directory.join(name);
            fs::write(&path, b"").unwrap();
            let selected = inspect(path.to_str().unwrap().into());
            assert_eq!(selected.name, name);
            assert_eq!(selected.error.as_deref(), error);
            fs::remove_file(&path).unwrap();
        }

        #[cfg(windows)]
        let sparse = std::process::Command::new("fsutil")
            .args(["sparse", "setflag"])
            .arg(&path)
            .output()
            .is_ok_and(|output| output.status.success());
        #[cfg(target_os = "linux")]
        let sparse = true;
        #[cfg(not(any(windows, target_os = "linux")))]
        let sparse = false;

        if sparse {
            let bytes = 5 * 1024_u64.pow(3);
            file.set_len(bytes).unwrap();
            assert_eq!(inspect(path.to_str().unwrap().into()).bytes, Some(bytes));
            println!("Verified {bytes} sparse-file bytes through metadata.");
        } else {
            eprintln!("Sparse files are unavailable; skipping the large metadata assertion.");
        }

        file.set_len(3).unwrap();
        fs::create_dir(directory.join("empty")).unwrap();
        let folder = inspect(directory.to_str().unwrap().into());
        assert_eq!(folder.error, None);
        assert_eq!(folder.bytes, Some(3));
        assert_eq!(
            folder.folder,
            Some(SelectedFolder {
                files: 1,
                skipped: 0,
                skipped_paths: Vec::new(),
                excluded: None,
            })
        );
        // The verbatim path lets Windows create a name that it reserves.
        let reserved = directory.canonicalize().unwrap().join("empty").join("nul");
        fs::write(&reserved, b"").unwrap();
        let folder = inspect(directory.to_str().unwrap().into());
        assert_eq!(
            folder.error.unwrap(),
            "“empty/nul” cannot be sent. Windows reserves this name."
        );
        assert_eq!(folder.bytes, None);
        fs::remove_file(&reserved).unwrap();
        fs::remove_dir(directory.join("empty")).unwrap();
        drop(file);
        fs::remove_file(&path).unwrap();
        assert!(
            inspect(path.to_str().unwrap().into())
                .error
                .unwrap()
                .contains("no longer exists")
        );
        fs::remove_dir(&directory).unwrap();
    }
}
