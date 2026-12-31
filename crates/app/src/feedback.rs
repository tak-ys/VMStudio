use crate::controller::RequestError;
use vmstudio_domain::{diagnostic::Diagnostics, ListError, Operation};

#[derive(Clone, Copy)]
pub struct DiskSpace {
    pub bytes: u64,
    pub drive: Option<char>,
}

#[derive(Clone)]
pub struct Failure {
    pub kind: FailureKind,
    pub diagnostics: Diagnostics,
    pub available: Option<DiskSpace>,
}

#[derive(Clone, Debug)]
pub enum ConfigurationError {
    NotConfigured,
    TerminalOpen,
    Journal,
    JournalVersion(String),
    InvalidPath,
    NotFound,
    FoundVersion(String),
    UnsupportedVersion,
    Launch,
    Save,
}

#[derive(Clone)]
pub enum FailureKind {
    Inventory(ListError),
    Snapshot,
    Operation {
        vm: Option<String>,
        operation: Operation,
        reason: OperationFailure,
    },
    Configuration(ConfigurationError),
    Checkpoint(crate::checkpoints::CheckpointError),
    Terminal {
        state_changed: bool,
    },
    Delete(crate::checkpoints::CheckpointError),
    DeleteRunning,
    UnreadableJournal,
    RemainingCheckpoints(crate::checkpoints::CheckpointError),
    SaveCheckpoint(crate::checkpoints::CheckpointError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationFailure {
    PreflightInventory,
    Request(RequestError),
    FinalInventory,
}

pub struct Feedback(pub fn() -> Option<DiskSpace>);

impl Feedback {
    fn describe(&self, kind: FailureKind, diagnostics: Diagnostics) -> Failure {
        Failure {
            kind,
            diagnostics,
            available: (self.0)(),
        }
    }

    pub fn message(&self, kind: FailureKind) -> Failure {
        self.describe(kind, Diagnostics::default())
    }

    pub fn inventory(
        &self,
        result: Option<Result<bool, ListError>>,
        diagnostics: Diagnostics,
    ) -> Option<Failure> {
        Some(self.describe(FailureKind::Inventory(result?.err()?), diagnostics))
    }

    pub fn snapshot(&self, diagnostics: Diagnostics) -> Option<Failure> {
        diagnostics.inventory.as_ref()?;
        Some(self.describe(FailureKind::Snapshot, diagnostics))
    }

    pub fn operation(
        &self,
        codec: &dyn vmstudio_domain::backend::BackendCodec,
        vm: &str,
        operation: Operation,
        result: &Result<(), RequestError>,
        diagnostics: Diagnostics,
    ) -> Option<Failure> {
        let reason = match result {
            Err(_) if diagnostics.inventory.is_some() && diagnostics.operation.is_none() => {
                OperationFailure::PreflightInventory
            }
            Err(error) => OperationFailure::Request(*error),
            Ok(()) if diagnostics.inventory.is_some() => OperationFailure::FinalInventory,
            Ok(()) => return None,
        };
        let vm = codec.valid_name(vm).then(|| vm.to_owned());
        Some(self.describe(
            FailureKind::Operation {
                vm,
                operation,
                reason,
            },
            diagnostics,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_preflight_failure_from_failed_refresh_after_success() {
        let feedback = Feedback(|| None);
        for (result, expected) in [
            (
                Err(RequestError::BackendUnavailable),
                OperationFailure::PreflightInventory,
            ),
            (Ok(()), OperationFailure::FinalInventory),
        ] {
            let diagnostics = Diagnostics {
                inventory: Some(vmstudio_backend_smolvm::diagnostic(Some(1), b"")),
                operation: None,
            };
            let failure = feedback
                .operation(
                    &vmstudio_backend_smolvm::codec::CODEC,
                    "../invalid",
                    Operation::Stop,
                    &result,
                    diagnostics,
                )
                .unwrap();
            assert!(
                matches!(failure.kind, FailureKind::Operation { vm: None, reason, .. } if reason == expected)
            );
        }
    }
}
