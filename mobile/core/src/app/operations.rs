//! Sending one selection to several devices. Every device gets transfers of its own, with their
//! own approval, progress and result. An operation only remembers which of them belong together.
use serde::{Deserialize, Serialize};

use super::{Core, Inner, State};
use crate::network::now;
use crate::transfer::{Direction, FileStatus, Status, Transfer};

/// How many results stay visible until the user removes them.
const KEPT: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    pub id: String,
    pub created_at: String,
    pub recipients: Vec<String>,
    /// They are running, or in the history.
    pub transfers: Vec<String>,
}

impl Core {
    /// Send again what one of the devices, or all of them, did not get.
    pub fn retry_operation(&self, id: &str, recipient: Option<&str>) -> Result<(), String> {
        let (waiting, ended) = {
            let state = self.0.state();
            let operation = state.operations.iter().find(|operation| operation.id == id);
            let operation = operation.ok_or("This transfer does not exist any more.")?;
            let wanted = |transfer: &&Transfer| {
                operation.transfers.contains(&transfer.id)
                    && recipient.is_none_or(|recipient| transfer.peer_id == recipient)
                    && state.is_paired(&transfer.peer_id)
            };
            let waiting: Vec<_> = state
                .transfers
                .iter()
                .filter(wanted)
                .filter(|transfer| {
                    matches!(transfer.status, Status::Paused | Status::Interrupted | Status::Failed)
                })
                .map(|transfer| transfer.id.clone())
                .collect();
            let ended: Vec<_> = state
                .history
                .iter()
                .filter(wanted)
                .filter(|transfer| transfer.status != Status::Completed)
                .cloned()
                .collect();
            (waiting, ended)
        };
        if waiting.is_empty() && ended.is_empty() {
            return Err("There is nothing to send again.".to_owned());
        }
        let again: Vec<_> = ended
            .iter()
            .map(|transfer| Ok((transfer.id.clone(), transfer.again()?)))
            .collect::<Result<_, String>>()?;
        if !again.is_empty() {
            let mut state = self.0.state();
            for (old, transfer) in again {
                if let Some(operation) = state.operations.iter_mut().find(|other| other.id == id) {
                    // The history keeps the earlier attempt.
                    operation.transfers.retain(|other| *other != old);
                    operation.transfers.push(transfer.id.clone());
                }
                state.transfers.insert(0, transfer);
            }
            self.0.save_transfers(&state);
            self.0.store("operations.json", &state.operations);
            self.0.touch(&mut state);
        }
        for transfer in waiting {
            // It can have ended or continued in the meantime.
            let _ = self.resume(&transfer);
        }
        self.0.run_queue();
        Ok(())
    }

    /// Cancel everything that an operation still sends.
    pub fn cancel_operation(&self, id: &str) {
        let transfers: Vec<_> = {
            let state = self.0.state();
            let operation = state.operations.iter().find(|operation| operation.id == id);
            operation.into_iter().flat_map(|operation| operation.transfers.clone()).collect()
        };
        for transfer in transfers {
            self.cancel(&transfer);
        }
    }

    /// Forget which transfers belonged together. They stay as they are.
    pub fn dismiss_operation(&self, id: &str) {
        let mut state = self.0.state();
        state.operations.retain(|operation| operation.id != id);
        self.0.store("operations.json", &state.operations);
        self.0.touch(&mut state);
    }
}

impl Transfer {
    /// A new attempt for what the receiver has not got.
    fn again(&self) -> Result<Self, String> {
        let mut files: Vec<_> = self
            .files
            .iter()
            .filter(|file| !matches!(file.status, FileStatus::Done | FileStatus::Skipped))
            .cloned()
            .collect();
        for file in &mut files {
            if file.source.is_none() {
                return Err(format!(
                    "The app has no access to “{}” any more. Select it again.",
                    file.name
                ));
            }
            file.start_over();
            file.sha256 = None;
        }
        let id = Inner::new_id().map_err(|error| error.to_string())?;
        let mut transfer =
            Self::new(id, Direction::Send, &self.peer_id, &self.peer_name, files);
        transfer.enter_queue();
        Ok(transfer)
    }
}

impl Inner {
    pub(super) fn remember_operation(
        &self,
        state: &mut State,
        recipients: &[String],
        transfers: &[String],
    ) {
        let Ok(id) = Self::new_id() else {
            return;
        };
        let operation = Operation {
            id,
            created_at: now(),
            recipients: recipients.to_vec(),
            transfers: transfers.to_vec(),
        };
        state.operations.insert(0, operation);
        let mut kept = 0;
        let running = &state.transfers;
        state.operations.retain(|operation| {
            kept += 1;
            kept <= KEPT || running.iter().any(|transfer| operation.transfers.contains(&transfer.id))
        });
        self.store("operations.json", &state.operations);
    }

    /// Drop operations without any transfer that is still known.
    pub(super) fn forget_operations(&self, state: &mut State) {
        let known = |id: &String| {
            state.transfers.iter().chain(&state.history).any(|transfer| transfer.id == *id)
        };
        let operations: Vec<_> = state
            .operations
            .iter()
            .filter(|operation| operation.transfers.iter().any(known))
            .cloned()
            .collect();
        if operations.len() != state.operations.len() {
            state.operations = operations;
            self.store("operations.json", &state.operations);
        }
    }
}
