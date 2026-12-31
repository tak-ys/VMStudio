use super::{Catalog, CheckpointError, Row};
use crate::controller::Controller;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::Path,
};
use vmstudio_domain::{
    backend::{Action, Backend, CheckpointFile},
    State,
};
use vmstudio_journal::Journal;

pub struct Environment<'a> {
    pub version: &'a str,
    pub free_space: fn(&Path) -> Result<u64, CheckpointError>,
    pub now_ms: fn() -> u64,
}

pub enum Command {
    Save(String, String),
    Restore(String, String),
    Rename(String, String),
    Delete(String),
}
pub struct Operations {
    catalog: Option<Catalog>,
    pending: BTreeMap<String, CheckpointFile>,
    readers: BTreeMap<String, File>,
    // Consent is local to this launch. Recovery leaves surviving checkpoints alone.
    deleting: BTreeMap<String, BTreeSet<String>>,
}
impl Operations {
    pub fn new(catalog: Option<Catalog>) -> Self {
        Self {
            catalog,
            pending: BTreeMap::new(),
            readers: BTreeMap::new(),
            deleting: BTreeMap::new(),
        }
    }
    pub fn rows(&self, journal: &impl Journal) -> (Vec<Row>, Option<CheckpointError>) {
        match self
            .catalog
            .as_ref()
            .ok_or(CheckpointError::NoDestination)
            .and_then(|c| c.list(journal))
        {
            Ok(rows) => (rows, None),
            Err(e) => (Vec::new(), Some(e)),
        }
    }
    pub fn recover_readers(&mut self, journal: &impl Journal) {
        let (Some(catalog), Ok(records)) = (&self.catalog, journal.records()) else {
            return;
        };
        for record in records {
            if record.intent.operation == vmstudio_domain::Operation::Create {
                if let Some(handle) = record
                    .intent
                    .checkpoint_id
                    .as_deref()
                    .and_then(|id| catalog.hold_recovered(id).ok())
                {
                    self.readers.insert(record.intent.vm, handle);
                }
            }
        }
    }
    pub fn release_unused(&mut self, app: &Controller) {
        self.deleting.retain(|vm, _| app.locked(vm));
        self.readers.retain(|vm, _| app.locked(vm));
        self.pending.retain(|vm, _| app.locked(vm));
    }
    pub fn check_vm_delete(
        &self,
        vm: &str,
        version: &str,
        confirmed: &BTreeSet<String>,
        journal: &impl Journal,
    ) -> Result<(), CheckpointError> {
        self.catalog
            .as_ref()
            .ok_or(CheckpointError::NoDestination)?
            .check_vm_delete(vm, version, confirmed, journal)
    }

    pub fn remember_vm_delete(&mut self, vm: &str, confirmed: BTreeSet<String>) {
        self.deleting.insert(vm.to_owned(), confirmed);
    }

    pub fn finish_vm_delete(
        &mut self,
        vm: &str,
        version: &str,
        success: bool,
        journal: &impl Journal,
    ) -> Result<(), CheckpointError> {
        let Some(confirmed) = self.deleting.remove(vm) else {
            return Ok(());
        };
        if success {
            self.catalog
                .as_ref()
                .ok_or(CheckpointError::NoDestination)?
                .finish_vm_delete(vm, version, &confirmed, journal)?;
        }
        Ok(())
    }

    pub fn execute(
        &mut self,
        command: Command,
        app: &mut Controller,
        backend: &mut impl Backend,
        journal: &mut impl Journal,
        env: &Environment,
    ) -> Result<(), CheckpointError> {
        if matches!(command, Command::Save(..) | Command::Restore(..))
            && !backend.capabilities().checkpoint
        {
            return Err(CheckpointError::Unsupported);
        }
        let catalog = self
            .catalog
            .as_ref()
            .ok_or(CheckpointError::NoDestination)?;
        let version = env.version;
        match command {
            Command::Save(vm, name) => {
                if app.locked(&vm) || app.display(&vm) != State::Running {
                    return Err(CheckpointError::NotRunning);
                }
                app.refresh(backend, Some(&vm));
                if app.display(&vm) != State::Running {
                    return Err(CheckpointError::StateChanged);
                }
                let file =
                    catalog.reserve(&vm, &name, version, (env.free_space)(catalog.directory())?)?;
                let result = app.request(
                    backend,
                    journal,
                    &vm,
                    &Action::Checkpoint(file.clone()),
                    (env.now_ms)(),
                );
                if result.is_ok() {
                    self.pending.insert(vm, file);
                }
                result.map_err(|_| CheckpointError::SaveStart)?;
            }
            Command::Restore(id, vm) => {
                if !backend.valid_name(&vm) {
                    return Err(CheckpointError::InvalidVmName);
                }
                if app.locked(&vm) || app.display(&vm) != State::Absent {
                    return Err(CheckpointError::NameInUse);
                }
                let (file, guard) = catalog.for_restore(&id, version)?;
                let result = app.request(
                    backend,
                    journal,
                    &vm,
                    &Action::CreateFrom(file),
                    (env.now_ms)(),
                );
                if app.locked(&vm) {
                    self.readers.insert(vm, guard);
                }
                result.map_err(|_| CheckpointError::RestoreStart)?;
            }
            Command::Rename(id, name) => catalog.rename(&id, &name)?,
            Command::Delete(id) => catalog.delete(&id, journal)?,
        }
        Ok(())
    }
    pub fn completed(
        &mut self,
        vm: &str,
        success: bool,
        simulation: bool,
    ) -> Result<(), CheckpointError> {
        self.readers.remove(vm);
        if let Some(file) = self.pending.remove(vm) {
            if !success {
                return Err(CheckpointError::UnknownResult);
            }
            if simulation {
                std::fs::write(file.path(), b"VMStudio simulated checkpoint")
                    .map_err(|_| CheckpointError::SaveFile)?;
            }
            self.catalog
                .as_ref()
                .ok_or(CheckpointError::NoDestination)?
                .finish(file.id())?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkpoints::SourceCheckpoints;
    use vmstudio_backend_sim::{MemoryJournal, Simulator};
    use vmstudio_domain::validation::HostLimits;
    use vmstudio_domain::Operation;

    #[test]
    fn unsupported_save_and_restore_stop_before_opening_the_catalog() {
        let mut sim = Simulator::default();
        sim.capability_override = Some(Default::default());
        let mut journal = MemoryJournal::default();
        let mut app = Controller::recover(
            &mut sim,
            &mut journal,
            true,
            HostLimits {
                logical_cpus: 2,
                physical_memory_mib: 4096,
            },
        )
        .unwrap();
        let mut operations = Operations::new(None);
        let env = Environment {
            version: "test",
            free_space: |_| panic!("unexpected I/O"),
            now_ms: || panic!("unexpected dispatch"),
        };
        for command in [
            Command::Save("vmstudio-source".into(), "point".into()),
            Command::Restore("id".into(), "vmstudio-new".into()),
        ] {
            assert_eq!(
                operations.execute(command, &mut app, &mut sim, &mut journal, &env),
                Err(CheckpointError::Unsupported)
            );
        }
    }

    #[test]
    fn save_rechecks_running_state_and_restart_preserves_unverified_record() {
        let vm = "vmstudio-cp-flow";
        let root = std::env::temp_dir().join(format!(
            "vmstudio-cp-flow-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let env = Environment {
            version: "1.35.4",
            free_space: |_| Ok(u64::MAX),
            now_ms: || 100,
        };
        let mut sim = Simulator::default();
        sim.external(vm, Operation::Create);
        sim.external(vm, Operation::Start);
        let mut journal = MemoryJournal::default();
        let mut app = Controller::recover(
            &mut sim,
            &mut journal,
            true,
            HostLimits {
                logical_cpus: 1,
                physical_memory_mib: 1024,
            },
        )
        .unwrap();
        app.refresh(&mut sim, None);
        let mut ops = Operations::new(Some(Catalog::new(
            root.clone(),
            &vmstudio_backend_smolvm::codec::CODEC,
        )));
        sim.external(vm, Operation::Stop);
        let save = || Command::Save(vm.into(), "saved".into());
        assert!(ops
            .execute(save(), &mut app, &mut sim, &mut journal, &env)
            .is_err());
        assert!(ops.rows(&journal).0.is_empty());

        sim.external(vm, Operation::Start);
        app.refresh(&mut sim, None);
        let low_space = Environment {
            free_space: |_| Ok(0),
            ..env
        };
        assert!(ops
            .execute(save(), &mut app, &mut sim, &mut journal, &low_space)
            .is_err());
        assert!(ops.rows(&journal).0.is_empty());
        ops.execute(save(), &mut app, &mut sim, &mut journal, &env)
            .unwrap();
        let record = journal.records().unwrap().pop().unwrap();
        assert_eq!(record.intent.created_ms, 100);
        assert!(ops.rows(&journal).0[0].creating);
        drop(ops);
        let mut recovered = Operations::new(Some(Catalog::new(
            root.clone(),
            &vmstudio_backend_smolvm::codec::CODEC,
        )));
        recovered.recover_readers(&journal);
        assert!(sim.complete(vm, true));
        app.observe_exit(vm, &mut sim, &mut journal).unwrap();
        recovered.completed(vm, true, true).unwrap();
        let rows = recovered.rows(&journal).0;
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].verified && !rows[0].creating);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_vm_delete_preserves_checkpoint_and_a_new_confirmation_can_finish() {
        let vm = "vmstudio-delete-test";
        let root = std::env::temp_dir().join(format!(
            "vmstudio-delete-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let catalog = Catalog::new(root.clone(), &vmstudio_backend_smolvm::codec::CODEC);
        let file = catalog.reserve(vm, "saved", "1.35.4", u64::MAX).unwrap();
        std::fs::write(file.path(), b"checkpoint").unwrap();
        catalog.finish(file.id()).unwrap();
        let mut operations = Operations::new(Some(catalog));
        let mut sim = Simulator::default();
        sim.external(vm, Operation::Create);
        let mut journal = MemoryJournal::default();
        let limits = HostLimits {
            logical_cpus: 1,
            physical_memory_mib: 1024,
        };
        let mut app = Controller::recover(&mut sim, &mut journal, true, limits).unwrap();
        app.refresh(&mut sim, None);
        for success in [false, true] {
            let (rows, warning) = operations.rows(&journal);
            assert!(warning.is_none());
            let confirmed = SourceCheckpoints::for_vm(vm, "1.35.4", &rows).ids;
            operations
                .check_vm_delete(vm, "1.35.4", &confirmed, &journal)
                .unwrap();
            app.request(&mut sim, &mut journal, vm, &Action::ConfirmedDelete, 1)
                .unwrap();
            operations.remember_vm_delete(vm, confirmed);
            assert!(file.path().exists());
            assert!(sim.complete(vm, success));
            let result = app.observe_exit(vm, &mut sim, &mut journal);
            assert_eq!(result.is_ok(), success);
            operations
                .finish_vm_delete(
                    vm,
                    "1.35.4",
                    result.is_ok() && app.display(vm) == State::Absent,
                    &journal,
                )
                .unwrap();
            assert_eq!(file.path().exists(), !success);
            assert_eq!(operations.rows(&journal).0.is_empty(), success);
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
