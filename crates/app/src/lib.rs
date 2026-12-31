use vmstudio_domain::{Inventory, ListError, State};

/// Only a successful inventory can establish absence.
pub fn preflight(backend: &mut impl Inventory, name: &str) -> Result<State, ListError> {
    Ok(backend.list()?.get(name).copied().unwrap_or(State::Absent))
}

pub mod checkpoints;
pub mod controller;
pub mod feedback;
pub mod image_history;
pub mod operation_log;
pub mod session;
pub mod templates;
