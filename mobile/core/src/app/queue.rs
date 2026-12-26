//! The order of outgoing transfers. A phone has less memory, energy and cooling than a
//! computer, so only a few of them run at the same time.
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Inner, State};
use crate::platform::{Conditions, Heat};
use crate::transfer::{Direction, Status, Transfer, Wait};

/// A second transfer keeps a large one from blocking everything else.
const MAX_SENDING: usize = 2;
/// How often the same transfer may fail before the user has to decide.
const MAX_ATTEMPTS: u32 = 3;
const BUSY_RETRY: Duration = Duration::from_secs(15);
const RETRY: Duration = Duration::from_secs(20);
const LONGEST_RETRY: Duration = Duration::from_secs(300);
/// A network that comes back needs a moment.
const RECONNECT: Duration = Duration::from_secs(4);

/// When a transfer can be tried again.
pub(super) struct Retry {
    after: Instant,
    /// How often its device has not been found.
    missing: u32,
}

/// What stopped a transfer that may be tried again without asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Obstacle {
    /// There was no connection, so nothing was sent.
    Unreachable,
    Busy,
    /// The connection was lost in the middle.
    Interrupted,
}

/// How many transfers may send at the same time.
fn capacity(conditions: Conditions) -> usize {
    match conditions.heat {
        Heat::Normal if conditions.saves_power => 1,
        Heat::Normal => MAX_SENDING,
        Heat::Hot => 1,
        Heat::Critical => 0,
    }
}

impl State {
    /// Whether a transfer would start soon if the application continued to run.
    pub(super) fn has_next(&self) -> bool {
        self.transfers.iter().any(|transfer| {
            transfer.status == Status::Queued
                && matches!(transfer.wait, None | Some(Wait::Turn | Wait::Connection))
        })
    }

    /// Choose the transfers that can start now, the oldest first, and note why the others
    /// have to wait.
    fn next_transfers(&mut self) -> (Vec<String>, bool) {
        let capacity = capacity(self.conditions);
        let mut running = self.jobs.len();
        let mut next = Vec::new();
        let mut changed = false;
        for index in (0..self.transfers.len()).rev() {
            let Transfer { id, peer_id, status, wait, .. } = &self.transfers[index];
            if *status != Status::Queued || self.jobs.contains_key(id) {
                continue;
            }
            let seen = self.observations.contains_key(peer_id);
            let retry = self.retries.get(id);
            let due = retry.is_none_or(|retry| retry.after <= Instant::now());
            // A device that has appeared does not have to be searched any longer.
            let ready = due || (seen && *wait == Some(Wait::Device));
            let wait = if !ready {
                *wait
            } else if !seen && !self.addresses.contains_key(peer_id)
                || self.own_addresses.is_empty()
            {
                Some(Wait::Device)
            } else if capacity == 0 {
                Some(Wait::Heat)
            } else if running >= capacity {
                Some(Wait::Turn)
            } else {
                running += 1;
                next.push(id.clone());
                *wait
            };
            changed |= self.transfers[index].wait != wait;
            self.transfers[index].wait = wait;
        }
        (next, changed)
    }

    /// Put a transfer back into the queue, unless it has failed too often.
    pub(super) fn retry(&mut self, id: &str, obstacle: Obstacle, moved: bool) -> bool {
        let Some(transfer) = self.transfers.iter_mut().find(|transfer| transfer.id == id) else {
            return false;
        };
        let seen = self.observations.contains_key(&transfer.peer_id);
        let missing = self.retries.get(id).map_or(0, |retry| retry.missing);
        let (wait, time, missing) = match obstacle {
            Obstacle::Busy => (Wait::Busy, BUSY_RETRY, 0),
            // The user can send to a device that is still turned off.
            Obstacle::Unreachable if !seen => {
                let time = RETRY.saturating_mul(1 << missing.min(5)).min(LONGEST_RETRY);
                (Wait::Device, time, missing + 1)
            }
            Obstacle::Unreachable | Obstacle::Interrupted => {
                transfer.attempts = if moved { 1 } else { transfer.attempts + 1 };
                if transfer.attempts >= MAX_ATTEMPTS {
                    return false;
                }
                let time = if obstacle == Obstacle::Interrupted { RECONNECT } else { RETRY };
                (Wait::Connection, time, 0)
            }
        };
        transfer.status = Status::Queued;
        transfer.wait = Some(wait);
        let retry = Retry {
            after: Instant::now() + time,
            missing,
        };
        self.retries.insert(id.to_owned(), retry);
        true
    }
}

impl Inner {
    /// Start waiting transfers as far as the phone and the other devices allow it.
    pub(super) fn run_queue(self: &Arc<Self>) {
        let next = {
            let mut state = self.state();
            let (next, changed) = state.next_transfers();
            if changed {
                self.touch(&mut state);
            }
            next
        };
        for id in next {
            self.start_sending(&id);
        }
    }

    /// Ask the system about the temperature and the battery while this matters.
    pub(super) fn check_conditions(&self) {
        let working = self.state().transfers.iter().any(|transfer| {
            transfer.direction == Direction::Send
                && (transfer.status == Status::Queued || transfer.status.is_running())
        });
        if working {
            let conditions = self.platform.conditions();
            self.state().conditions = conditions;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heat_and_a_low_battery_slow_the_queue_down() {
        let conditions = |heat, saves_power| Conditions { heat, saves_power };
        assert_eq!(capacity(conditions(Heat::Normal, false)), 2);
        assert_eq!(capacity(conditions(Heat::Normal, true)), 1);
        assert_eq!(capacity(conditions(Heat::Hot, false)), 1);
        assert_eq!(capacity(conditions(Heat::Critical, false)), 0);
    }
}
