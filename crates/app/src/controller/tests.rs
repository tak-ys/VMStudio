use super::{BTreeMap, BTreeSet, Controller, Operation};

mod acceptance;
mod branch;
mod operation_log;

/// Observable positions in the controller's operation state at a transition boundary.
/// Only this projection needs to know how the controller stores those positions.
#[derive(Default)]
struct TestState {
    locks: BTreeMap<String, Operation>,
    uncertain: BTreeSet<String>,
    timed_out: BTreeSet<String>,
    started: BTreeSet<String>,
    exit_logged: BTreeSet<String>,
    branches: BTreeMap<String, String>,
}

impl Controller {
    fn test_state(&self) -> TestState {
        use super::operations::{InFlight, Process};
        let mut state = TestState::default();
        for (vm, entry) in self.operations.iter() {
            state.locks.insert(vm.clone(), entry.operation());
            if entry.uncertain() {
                state.uncertain.insert(vm.clone());
            }
            if entry.timed_out() {
                state.timed_out.insert(vm.clone());
            }
            if let InFlight::Source {
                process,
                branch_child,
                ..
            } = entry
            {
                match process {
                    Process::Started(_) => {
                        state.started.insert(vm.clone());
                    }
                    Process::ExitLogged => {
                        state.exit_logged.insert(vm.clone());
                    }
                    Process::Unobserved => {}
                }
                if let Some(child) = branch_child {
                    state.branches.insert(vm.clone(), child.clone());
                }
            }
        }
        state
    }
}

impl TestState {
    #[track_caller]
    fn assert_invariants(&self, context: &str) {
        for vm in &self.uncertain {
            assert!(
                self.locks.contains_key(vm),
                "{context}: uncertain but unlocked: {vm}"
            );
        }
        for vm in &self.timed_out {
            assert!(
                self.locks.contains_key(vm),
                "{context}: timed out but unlocked: {vm}"
            );
        }
        let mut endpoints = BTreeSet::new();
        let children: BTreeSet<_> = self.branches.values().collect();
        for (source, child) in &self.branches {
            assert!(
                endpoints.insert(source),
                "{context}: repeated branch endpoint: {source}"
            );
            assert!(
                endpoints.insert(child),
                "{context}: repeated branch endpoint: {child}"
            );
        }
        let branch_locks: BTreeSet<_> = self
            .locks
            .iter()
            .filter_map(|(vm, op)| (*op == Operation::Branch).then_some(vm))
            .collect();
        assert_eq!(
            endpoints, branch_locks,
            "{context}: branch pairs and locks disagree"
        );
        for vm in &self.started {
            assert!(
                self.locks.contains_key(vm) && !children.contains(vm),
                "{context}: started outside a locked source: {vm}"
            );
        }
    }
}

#[test]
fn absent_capabilities_reject_dispatch_without_touching_inventory_or_journal() {
    use vmstudio_backend_sim::{MemoryJournal, Simulator};
    use vmstudio_domain::{
        backend::{Action, Capabilities, CheckpointFile},
        validation::HostLimits,
        ListError, State,
    };
    use vmstudio_journal::Journal;
    let mut sim = Simulator::default();
    sim.capability_override = Some(Capabilities::default());
    let vm = "vmstudio-basic";
    sim.machines.insert(vm.into(), State::Stopped);
    sim.details.insert(vm.into(), Default::default());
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
    app.refresh(&mut sim, None);
    assert_eq!(app.offered(vm), &[Operation::Start, Operation::Delete]);
    assert!(!app.rows()[0].network_editable);
    let file =
        CheckpointFile::new(&std::env::temp_dir(), "0123456789abcdef0123456789abcdef").unwrap();
    sim.next_list_error = Some(ListError::BadJson);
    for action in [
        Action::Checkpoint(file.clone()),
        Action::CreateFrom(file),
        Action::Branch {
            child: "vmstudio-child".into(),
        },
        Action::SetNetwork(true),
    ] {
        assert_eq!(
            app.request(&mut sim, &mut journal, vm, &action, 0),
            Err(super::RequestError::Unsupported)
        );
    }
    assert_eq!(sim.next_list_error, Some(ListError::BadJson));
    assert_eq!(sim.calls(vm), 0);
    assert!(journal.records().unwrap().is_empty());
}
