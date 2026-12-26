//! Saved choices of the user: rules for what a folder leaves out, and whole transfers.
//!
//! A preset only prepares an ordinary transfer. Everything that applies to a transfer applies
//! to it as well, above all the approval of the receiver.
use onyx_engine::folder::exclusions::Rules;
use serde::{Deserialize, Serialize};

use super::{Core, Document, Inner, State};

const MAX_PRESETS: usize = 64;
const MAX_NAME: usize = 60;

/// Something that the preset sends. The system can end the access to it at any time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub uri: String,
    pub name: String,
    pub folder: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferPreset {
    pub recipients: Vec<String>,
    pub sources: Vec<Source>,
    pub update: bool,
    pub exclusions: Rules,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "content", rename_all = "snake_case")]
pub enum Content {
    Exclusions(Rules),
    Transfer(TransferPreset),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub content: Content,
}

/// What a preset could prepare.
#[derive(Debug, Serialize)]
pub struct Prepared {
    /// Those that are still paired.
    pub recipients: Vec<String>,
    pub update: bool,
    /// The names of what the app cannot read any more.
    pub missing: Vec<String>,
}

impl Core {
    /// Save rules under a name. An existing preset with this name is replaced.
    pub fn save_exclusions(&self, name: &str, rules: Rules) -> Result<(), String> {
        rules.compile()?;
        if rules.is_empty() {
            return Err("Add a rule first.".to_owned());
        }
        self.save_preset(name, |_| Ok(Content::Exclusions(rules)))
    }

    /// Save the current selection and where it goes. An existing preset with this name is
    /// replaced.
    pub fn save_transfer(
        &self,
        name: &str,
        recipients: Vec<String>,
        update: bool,
    ) -> Result<(), String> {
        self.save_preset(name, |state| {
            if state.selection.is_empty() {
                return Err("Select files or a folder first.".to_owned());
            }
            Ok(Content::Transfer(TransferPreset {
                recipients: recipients.into_iter().filter(|id| state.is_paired(id)).collect(),
                sources: state
                    .selection
                    .iter()
                    .map(|item| Source {
                        uri: item.uri.clone(),
                        name: item.name.clone(),
                        folder: item.folder.is_some(),
                    })
                    .collect(),
                update,
                exclusions: state.exclusions.clone(),
            }))
        })
    }

    fn save_preset(
        &self,
        name: &str,
        content: impl FnOnce(&State) -> Result<Content, String>,
    ) -> Result<(), String> {
        let name = check_name(name)?;
        let id = Inner::new_id().map_err(|error| error.to_string())?;
        let mut state = self.0.state();
        let content = content(&state)?;
        let kind = std::mem::discriminant(&content);
        let same_kind = |preset: &Preset| std::mem::discriminant(&preset.content) == kind;
        let known = state.presets.iter().position(|preset| {
            same_kind(preset) && preset.name.to_lowercase() == name.to_lowercase()
        });
        let replaced = if let Some(position) = known {
            let preset = &mut state.presets[position];
            preset.name = name;
            Some(std::mem::replace(&mut preset.content, content))
        } else {
            if state.presets.iter().filter(|preset| same_kind(preset)).count() >= MAX_PRESETS {
                return Err(format!("There can be up to {MAX_PRESETS} presets."));
            }
            state.presets.push(Preset { id, name, content });
            None
        };
        self.0.presets_changed(&mut state, replaced);
        drop(state);
        self.0.release_unused();
        Ok(())
    }

    pub fn rename_preset(&self, id: &str, name: &str) -> Result<(), String> {
        let name = check_name(name)?;
        let mut state = self.0.state();
        let position = state.presets.iter().position(|preset| preset.id == id);
        let position = position.ok_or("The preset does not exist any more.")?;
        let kind = std::mem::discriminant(&state.presets[position].content);
        if state.presets.iter().any(|preset| {
            preset.id != id
                && std::mem::discriminant(&preset.content) == kind
                && preset.name.to_lowercase() == name.to_lowercase()
        }) {
            return Err("A preset with this name already exists.".to_owned());
        }
        state.presets[position].name = name;
        self.0.presets_changed(&mut state, None);
        Ok(())
    }

    pub fn delete_preset(&self, id: &str) {
        let mut state = self.0.state();
        if let Some(position) = state.presets.iter().position(|preset| preset.id == id) {
            let removed = state.presets.remove(position);
            self.0.presets_changed(&mut state, Some(removed.content));
        }
        drop(state);
        self.0.release_unused();
    }

    /// Select what a preset sends instead of the current selection. Nothing is sent before the
    /// user has seen the result and confirms it.
    pub fn use_preset(&self, id: &str) -> Result<Prepared, String> {
        let preset = {
            let state = self.0.state();
            let preset = state.presets.iter().find(|preset| preset.id == id);
            match preset.map(|preset| preset.content.clone()) {
                Some(Content::Transfer(preset)) => preset,
                _ => return Err("The preset does not exist any more.".to_owned()),
            }
        };
        self.deselect(None);
        self.set_exclusions(preset.exclusions)?;
        let mut prepared = Prepared {
            recipients: preset.recipients,
            update: preset.update,
            missing: Vec::new(),
        };
        let mut documents = Vec::new();
        for source in preset.sources {
            if source.folder {
                let readable = self.0.platform.list_folder(&source.uri, None).is_ok();
                if !readable || self.add_folder(&source.uri, &source.name).is_err() {
                    prepared.missing.push(source.name);
                }
            } else if let Ok(file) = self.0.platform.open_document(&source.uri) {
                let metadata = file.metadata().ok().filter(std::fs::Metadata::is_file);
                documents.push(Document {
                    bytes: metadata.map(|metadata| metadata.len()),
                    uri: source.uri,
                    name: source.name,
                });
            } else {
                prepared.missing.push(source.name);
            }
        }
        self.add_files(documents);
        let state = self.0.state();
        prepared.recipients.retain(|recipient| state.is_paired(recipient));
        Ok(prepared)
    }
}

fn check_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(format!("Use a name with 1 to {MAX_NAME} characters."));
    }
    Ok(name.to_owned())
}

impl State {
    pub(super) fn is_in_preset(&self, uri: &str) -> bool {
        self.presets.iter().any(|preset| match &preset.content {
            Content::Transfer(preset) => preset.sources.iter().any(|source| source.uri == uri),
            Content::Exclusions(_) => false,
        })
    }
}

impl Inner {
    fn presets_changed(&self, state: &mut State, removed: Option<Content>) {
        if let Some(Content::Transfer(removed)) = removed {
            state.released.extend(removed.sources.into_iter().map(|source| source.uri));
        }
        state.presets.sort_by_key(|preset| preset.name.to_lowercase());
        self.store("presets.json", &state.presets);
        self.touch(state);
    }
}
