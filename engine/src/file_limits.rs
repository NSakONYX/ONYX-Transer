use std::io;

pub const MAX_FILENAME_LENGTH: usize = 255;
pub const MAX_FILE_SIZE: u64 = 1024 * 1024 * 1024 * 1024;

/// Windows reserves these device names with any extension.
pub fn is_reserved_name(filename: &str) -> bool {
    let stem = filename
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9", "COM¹",
        "COM²", "COM³", "LPT¹", "LPT²", "LPT³", "CONIN$", "CONOUT$",
    ];
    reserved.contains(&stem.as_str())
}

/// These characters can make a displayed name look like another one.
pub fn is_bidi_control(character: char) -> bool {
    matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub fn validate_filename(filename: &str) -> io::Result<()> {
    if filename.len() > MAX_FILENAME_LENGTH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Filename exceeds 255 UTF-8 bytes",
        ));
    }

    let valid_characters = filename.chars().all(|character| {
        if character.is_ascii() {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-' | ' ')
        } else {
            !character.is_control() && !character.is_whitespace() && !is_bidi_control(character)
        }
    });

    if filename.is_empty()
        || filename.starts_with('.')
        || filename.ends_with('.')
        || filename.ends_with(' ')
        || !valid_characters
        || is_reserved_name(filename)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsafe filename",
        ));
    }
    Ok(())
}

pub fn validate_filesize(bytes: u64) -> io::Result<()> {
    if bytes > MAX_FILE_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "File exceeds the 1 TiB size limit",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_names_and_size_limits() {
        for name in ["file with spaces.txt", "Zażółć 東京.txt", "e\u{301}.txt"] {
            assert!(validate_filename(name).is_ok(), "{name}");
        }
        for name in [
            "../x",
            "..\\x",
            "C:x",
            "foo:stream",
            "COM¹.txt",
            "nul .txt",
            "foo. ",
            "a\u{202e}b",
        ] {
            assert!(validate_filename(name).is_err(), "{name}");
        }
        assert!(validate_filename(&"ą".repeat(128)).is_err());
        assert!(validate_filesize(0).is_ok());
        assert!(validate_filesize(5 * 1024_u64.pow(3)).is_ok());
        assert!(validate_filesize(MAX_FILE_SIZE).is_ok());
        assert!(validate_filesize(MAX_FILE_SIZE + 1).is_err());
    }
}
