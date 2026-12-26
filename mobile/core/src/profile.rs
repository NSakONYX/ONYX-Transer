//! What the user has decided about a paired device. Nobody else learns any of it.
use serde::{Deserialize, Serialize};

use crate::organize::Organize;
use crate::platform::SaveTarget;

const MAX_ALIAS: usize = 64;

/// Whether a device can run speed tests with this phone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkTests {
    #[default]
    Ask,
    Always,
    Never,
}

/// Belongs to the cryptographic identity of a device and ends with the trust in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// Shown instead of the name that the device gives itself.
    pub alias: Option<String>,
    pub favorite: bool,
    /// Where files from this device are saved, unless it is the usual place.
    pub save_target: Option<SaveTarget>,
    /// Accept requests of this device without asking.
    pub auto_accept: bool,
    /// The most bytes that are accepted this way at the same time.
    pub auto_accept_limit: u64,
    /// Subfolders for its files.
    pub organize: Organize,
    pub link_tests: LinkTests,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            alias: None,
            favorite: false,
            save_target: None,
            auto_accept: false,
            auto_accept_limit: 1 << 30,
            organize: Organize::None,
            link_tests: LinkTests::Ask,
        }
    }
}

impl Profile {
    const MAX_LIMIT: u64 = 1 << 40;

    /// Bring what the user has entered into its usual form.
    pub fn check(mut self) -> Result<Self, String> {
        let alias = self.alias.as_deref().map(str::trim).filter(|alias| !alias.is_empty());
        if alias.is_some_and(|alias| {
            alias.chars().count() > MAX_ALIAS || alias.chars().any(char::is_control)
        }) {
            return Err(format!("Use at most {MAX_ALIAS} characters for the name."));
        }
        self.alias = alias.map(str::to_owned);
        if !(1..=Self::MAX_LIMIT).contains(&self.auto_accept_limit) {
            return Err("The size limit must be between 1 byte and 1 TiB.".to_owned());
        }
        Ok(self)
    }
}

/// What decides whether a request can be accepted without asking.
pub struct Circumstances<'a> {
    pub profile: &'a Profile,
    pub paired: bool,
    pub pairing_unconfirmed: bool,
    pub receiving_enabled: bool,
    pub resuming: bool,
    pub update: bool,
    /// Received files can be saved where the user wants them.
    pub target_available: bool,
    /// A name at the save target is taken.
    pub conflict: bool,
    pub bytes: u64,
    /// What was accepted from the same device without asking and is still on its way.
    pub accepted_bytes: u64,
    /// The space that this transfer needs, with the copy for other applications.
    pub needed_bytes: u64,
    /// Nothing if the system does not know the free space.
    pub free_bytes: Option<u64>,
    /// What the running transfers will still need.
    pub reserved_bytes: u64,
}

/// Other applications need space as well.
pub const FREE_MARGIN: u64 = 256 * 1024 * 1024;

impl Circumstances<'_> {
    /// Why the user has to decide, or nothing if the request can be accepted.
    pub fn objection(&self) -> Option<&'static str> {
        if self.resuming {
            return Some("A resumed transfer needs your approval.");
        }
        if self.update {
            return Some("A Smart Folder Update needs your approval.");
        }
        if !self.receiving_enabled {
            return Some("Receiving files is turned off.");
        }
        if !self.paired {
            return Some("The device is not paired.");
        }
        if self.pairing_unconfirmed {
            return Some("The pairing of this device is not confirmed.");
        }
        if !self.target_available {
            return Some("The save folder is not available.");
        }
        if self.conflict {
            return Some("Something with the same name already exists.");
        }
        if self.accepted_bytes.saturating_add(self.bytes) > self.profile.auto_accept_limit {
            return Some(if self.accepted_bytes > 0 {
                "Together with the active transfers it exceeds the size limit."
            } else {
                "It is larger than the size limit."
            });
        }
        let needed = self
            .needed_bytes
            .saturating_add(self.reserved_bytes)
            .saturating_add(FREE_MARGIN);
        if self.free_bytes.is_none_or(|free| free < needed) {
            return Some("There is not enough free space.");
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_harmless_requests_are_accepted_without_asking() {
        const GIB: u64 = 1 << 30;
        let profile = Profile::default();
        let harmless = || Circumstances {
            profile: &profile,
            paired: true,
            pairing_unconfirmed: false,
            receiving_enabled: true,
            resuming: false,
            update: false,
            target_available: true,
            conflict: false,
            bytes: GIB / 2,
            accepted_bytes: 0,
            needed_bytes: GIB,
            free_bytes: Some(2 * GIB),
            reserved_bytes: 0,
        };
        assert_eq!(harmless().objection(), None);
        for risky in [
            Circumstances { paired: false, ..harmless() },
            Circumstances { pairing_unconfirmed: true, ..harmless() },
            Circumstances { receiving_enabled: false, ..harmless() },
            Circumstances { resuming: true, ..harmless() },
            Circumstances { update: true, ..harmless() },
            Circumstances { target_available: false, ..harmless() },
            Circumstances { conflict: true, ..harmless() },
            Circumstances { bytes: GIB + 1, ..harmless() },
            Circumstances { accepted_bytes: GIB / 2 + 1, ..harmless() },
            Circumstances { reserved_bytes: GIB, ..harmless() },
            Circumstances { free_bytes: Some(GIB), ..harmless() },
            Circumstances { free_bytes: None, ..harmless() },
        ] {
            assert!(risky.objection().is_some());
        }
    }

    #[test]
    fn a_profile_is_checked() {
        let profile = Profile { alias: Some("  Work PC ".to_owned()), ..Profile::default() };
        assert_eq!(profile.check().unwrap().alias.as_deref(), Some("Work PC"));
        let empty = Profile { alias: Some(" ".to_owned()), ..Profile::default() };
        assert_eq!(empty.check().unwrap(), Profile::default());
        for wrong in [
            Profile { alias: Some("a\nb".to_owned()), ..Profile::default() },
            Profile { alias: Some("ż".repeat(65)), ..Profile::default() },
            Profile { auto_accept_limit: 0, ..Profile::default() },
            Profile { auto_accept_limit: u64::MAX, ..Profile::default() },
        ] {
            assert!(wrong.check().is_err());
        }
        assert!(!Profile::default().auto_accept);
    }
}
