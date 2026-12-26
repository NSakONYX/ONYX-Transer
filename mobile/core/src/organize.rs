//! Subfolders for received files. The user of this phone chooses them, and the other device
//! only contributes its name.
use onyx_engine::categories;
use onyx_engine::folder::check_root;
use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime};

const MAX_NAME: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Organize {
    /// No subfolders. In a profile, this means that the settings decide.
    #[default]
    None,
    /// No subfolders for this device, whatever the settings say. Only for profiles.
    Off,
    Day,
    Month,
    Device,
    Type,
    DeviceDay,
    DeviceDayType,
}

impl Organize {
    /// The choice for a device.
    pub fn of(profile: Self, settings: Self) -> Self {
        match profile {
            Self::None => settings,
            chosen => chosen,
        }
    }

    /// The path below the save folder for one file, or for a whole folder.
    pub fn folder(self, device: &str, fingerprint: &str, name: &str, is_folder: bool) -> String {
        self.folder_at(today(), device, fingerprint, name, is_folder)
    }

    fn folder_at(
        self,
        day: Date,
        device: &str,
        fingerprint: &str,
        name: &str,
        is_folder: bool,
    ) -> String {
        let device = || device_folder(device, fingerprint);
        let kind = || if is_folder { categories::FOLDERS } else { categories::of_file(name) };
        let month = || format!("{:04}-{:02}", day.year(), u8::from(day.month()));
        let day = || format!("{}-{:02}", month(), day.day());
        match self {
            Self::None | Self::Off => String::new(),
            Self::Day => day(),
            Self::Month => month(),
            Self::Device => device(),
            Self::Type => kind().to_owned(),
            Self::DeviceDay => format!("{}/{}", device(), day()),
            Self::DeviceDayType => format!("{}/{}/{}", device(), day(), kind()),
        }
    }
}

/// A folder name for a device that is valid on every system. Everything in its name that could
/// lead to another place or hide a character is replaced.
fn device_folder(name: &str, fingerprint: &str) -> String {
    const EDGES: [char; 4] = ['.', '-', '_', ' '];
    let mut folder = String::new();
    for character in name.chars() {
        if character.is_alphanumeric() || "_.+()".contains(character) {
            folder.push(character);
        } else if !folder.ends_with('-') {
            folder.push('-');
        }
    }
    let folder: String = folder.trim_matches(EDGES).chars().take(MAX_NAME).collect();
    let folder = folder.trim_end_matches(EDGES);
    if folder.is_empty() || check_root(folder).is_err() {
        return format!("Device-{}", fingerprint.get(..8).unwrap_or(fingerprint));
    }
    folder.to_owned()
}

/// The current day where the user is.
#[cfg(unix)]
fn today() -> Date {
    let now = OffsetDateTime::now_utc();
    let time = now.unix_timestamp() as libc::time_t;
    // SAFETY: All fields are numbers or a pointer that is not used, so zero is valid.
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: Both pointers are valid for the whole call.
    let converted = unsafe { libc::localtime_r(&raw const time, &raw mut local) };
    if converted.is_null() {
        return now.date();
    }
    Date::from_ordinal_date(local.tm_year + 1900, local.tm_yday as u16 + 1).unwrap_or(now.date())
}

#[cfg(not(unix))]
fn today() -> Date {
    OffsetDateTime::now_utc().date()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn received_files_get_their_subfolders() {
        let day = Date::from_ordinal_date(2026, 360).unwrap();
        let folder = |organize: Organize, name: &str, is_folder| {
            organize.folder_at(day, "Galaxy S24 Ultra", "0123456789", name, is_folder)
        };
        for (organize, expected) in [
            (Organize::None, ""),
            (Organize::Off, ""),
            (Organize::Day, "2026-12-26"),
            (Organize::Month, "2026-12"),
            (Organize::Device, "Galaxy-S24-Ultra"),
            (Organize::Type, "Photos"),
            (Organize::DeviceDay, "Galaxy-S24-Ultra/2026-12-26"),
            (Organize::DeviceDayType, "Galaxy-S24-Ultra/2026-12-26/Photos"),
        ] {
            assert_eq!(folder(organize, "a.JPG", false), expected);
        }
        assert_eq!(folder(Organize::Type, "a.jpg", true), "Folders");
        assert_eq!(Organize::of(Organize::None, Organize::Day), Organize::Day);
        assert_eq!(Organize::of(Organize::Off, Organize::Day), Organize::Off);
    }

    #[test]
    fn no_device_name_leads_to_another_place() {
        for (name, expected) in [
            ("../../etc", "etc"),
            ("Zażółć 東京", "Zażółć-東京"),
            ("a/b\\c:d", "a-b-c-d"),
            ("..", "Device-01234567"),
            ("con", "Device-01234567"),
            ("\u{202e}", "Device-01234567"),
            ("", "Device-01234567"),
        ] {
            assert_eq!(device_folder(name, "0123456789"), expected);
        }
        assert!(device_folder(&"ż".repeat(200), "0").chars().count() <= MAX_NAME);
    }
}
