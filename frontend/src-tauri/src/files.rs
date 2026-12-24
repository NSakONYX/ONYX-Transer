use std::{
    fs::{self, File},
    io,
    path::Path,
};

use serde::Serialize;

use crate::file_limits::{validate_filename, validate_filesize};

#[derive(Serialize)]
pub struct SelectedFile {
    id: String,
    path: String,
    name: String,
    bytes: Option<u64>,
    error: Option<String>,
}

pub fn inspect(path: String) -> SelectedFile {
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
    };
    if let Err(message) = read_metadata(source, &mut selected) {
        selected.error = Some(message);
    }
    selected
}

fn read_metadata(source: &Path, selected: &mut SelectedFile) -> Result<(), String> {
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
        return Err("Folders cannot be sent. Select the files inside the folder.".into());
    }
    if !metadata.is_file() {
        return Err("Select a regular file.".into());
    }
    selected.bytes = Some(metadata.len());
    open_regular(&canonical).map_err(file_error)?;
    validate_filename(name).map_err(|error| error.to_string())?;
    validate_filesize(metadata.len()).map_err(|error| error.to_string())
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
    use std::{
        env,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn inspects_unicode_empty_files_and_reports_directories_and_missing_paths() {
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

        assert!(
            inspect(directory.to_str().unwrap().into())
                .error
                .unwrap()
                .contains("Folders")
        );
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
