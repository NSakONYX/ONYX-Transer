//! Subfolders for received files by their type. The name of a file decides, never its
//! contents, so the receiver can show the place before anything arrives.

pub const PHOTOS: &str = "Photos";
pub const VIDEOS: &str = "Videos";
pub const AUDIO: &str = "Audio";
pub const DOCUMENTS: &str = "Documents";
pub const ARCHIVES: &str = "Archives";
pub const OTHER: &str = "Other";
/// Folders keep their files together.
pub const FOLDERS: &str = "Folders";

/// The subfolder for a single file.
pub fn of_file(name: &str) -> &'static str {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return OTHER;
    };
    match extension.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "avif" | "bmp" | "tif"
        | "tiff" | "svg" | "dng" | "raw" | "cr2" | "cr3" | "nef" | "arw" | "orf" | "rw2" => PHOTOS,
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "3gp" | "wmv" | "mpg" | "mpeg"
        | "mts" | "m2ts" => VIDEOS,
        "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" | "opus" | "wma" | "aiff" => AUDIO,
        "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "xls" | "xlsx" | "ods" | "csv"
        | "ppt" | "pptx" | "odp" | "epub" | "tex" | "pages" | "numbers" | "key" => DOCUMENTS,
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" => ARCHIVES,
        _ => OTHER,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_extension_decides() {
        for (name, expected) in [
            ("IMG_1.JPG", PHOTOS),
            ("holiday.2026.mp4", VIDEOS),
            ("notes.txt", DOCUMENTS),
            ("backup.tar.gz", ARCHIVES),
            ("photo.jpg.exe", OTHER),
            ("README", OTHER),
            (".jpg", PHOTOS),
        ] {
            assert_eq!(of_file(name), expected, "{name}");
        }
    }
}
