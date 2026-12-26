//! Groups of paired devices. They only make it easier to choose several recipients, stay on this
//! phone and give no device any right.
use serde::{Deserialize, Serialize};

use super::{Core, Inner, State};

const MAX_GROUPS: usize = 64;
const MAX_NAME: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// Fingerprints of paired devices.
    pub members: Vec<String>,
}

impl Core {
    /// Create a group, or change the one with this identifier.
    pub fn save_group(
        &self,
        id: Option<&str>,
        name: &str,
        members: Vec<String>,
    ) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > MAX_NAME
            || name.chars().any(char::is_control)
        {
            return Err(format!("Use a name with 1 to {MAX_NAME} characters."));
        }
        let new_id = Inner::new_id().map_err(|error| error.to_string())?;
        let mut state = self.0.state();
        if state.groups.iter().any(|group| {
            Some(group.id.as_str()) != id && group.name.to_lowercase() == name.to_lowercase()
        }) {
            return Err("A group with this name already exists.".to_owned());
        }
        let mut known = Vec::new();
        for member in members {
            if !state.is_paired(&member) {
                return Err("A device in this group is not paired any more.".to_owned());
            }
            if !known.contains(&member) {
                known.push(member);
            }
        }
        let group = Group {
            id: id.map_or(new_id, str::to_owned),
            name: name.to_owned(),
            members: known,
        };
        if id.is_some() {
            let old = state.groups.iter_mut().find(|other| other.id == group.id);
            *old.ok_or("This group does not exist any more.")? = group;
        } else if state.groups.len() >= MAX_GROUPS {
            return Err(format!("There can be up to {MAX_GROUPS} groups."));
        } else {
            state.groups.push(group);
        }
        self.0.groups_changed(&mut state);
        Ok(())
    }

    /// Delete only the group. Its devices stay paired.
    pub fn delete_group(&self, id: &str) {
        let mut state = self.0.state();
        state.groups.retain(|group| group.id != id);
        self.0.groups_changed(&mut state);
    }
}

impl State {
    /// A device without trust is in no group. Returns whether it was in one.
    fn leave_groups(&mut self, fingerprint: &str) -> bool {
        let mut left = false;
        for group in &mut self.groups {
            let members = group.members.len();
            group.members.retain(|member| member != fingerprint);
            left |= group.members.len() != members;
        }
        left
    }
}

impl Inner {
    /// Forget a device whose trust was removed.
    pub(super) fn forget_member(&self, state: &mut State, fingerprint: &str) {
        if state.leave_groups(fingerprint) {
            self.store("groups.json", &state.groups);
        }
    }

    fn groups_changed(&self, state: &mut State) {
        state.groups.sort_by_key(|group| group.name.to_lowercase());
        self.store("groups.json", &state.groups);
        self.touch(state);
    }
}

/// Keep only members that are still paired. The trust can have been removed while the groups
/// could not be saved.
pub(super) fn known_members(mut groups: Vec<Group>, paired: &dyn Fn(&str) -> bool) -> Vec<Group> {
    for group in &mut groups {
        group.members.retain(|member| paired(member));
    }
    groups
}
