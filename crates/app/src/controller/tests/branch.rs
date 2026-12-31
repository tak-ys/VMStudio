use crate::controller::{Controller, RequestError};
use vmstudio_backend_sim::{Boundary, MemoryJournal, Simulator};
use vmstudio_domain::{
    backend::Action, validation::HostLimits, MachineDetails, Operation, Parent, State,
};
use vmstudio_journal::Journal;

const SOURCE: &str = "vmstudio-parent";
const CHILD: &str = "vmstudio-child";
const LIMITS: HostLimits = HostLimits {
    logical_cpus: 2,
    physical_memory_mib: 4096,
};

fn setup() -> (Controller, Simulator, MemoryJournal) {
    let mut sim = Simulator::default();
    sim.external(SOURCE, Operation::Create);
    sim.external(SOURCE, Operation::Start);
    sim.details.get_mut(SOURCE).unwrap().branchable = true;
    let mut journal = MemoryJournal::default();
    journal.faults = sim.faults.clone();
    let mut app = Controller::recover(&mut sim, &mut journal, true, LIMITS).unwrap();
    app.refresh(&mut sim, None);
    app.test_state().assert_invariants("branch setup");
    (app, sim, journal)
}
fn branch() -> Action {
    Action::Branch {
        child: CHILD.into(),
    }
}

#[test]
fn paired_locks_survive_recovery_and_child_relationship_controls_frozen_stop() {
    let (mut app, mut sim, mut journal) = setup();
    sim.faults.arm(Boundary::Resume);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        app.request(&mut sim, &mut journal, SOURCE, &branch(), 0)
    }));
    assert!(result.is_err());
    assert_eq!(
        journal.records().unwrap()[0].intent.branch_child.as_deref(),
        Some(CHILD)
    );
    let mut app = Controller::recover(&mut sim, &mut journal, true, LIMITS).unwrap();
    app.test_state().assert_invariants("recovered branch");
    assert!(app.locked(SOURCE) && app.locked(CHILD));
    sim.complete(SOURCE, true);
    app.observe_exit(SOURCE, &mut sim, &mut journal).unwrap();
    app.test_state().assert_invariants("completed branch");
    assert!(!app.locked(SOURCE) && !app.locked(CHILD));
    assert_eq!(app.display(SOURCE), State::Frozen);
    assert_eq!(app.display(CHILD), State::Running);
    assert!(app.offered(SOURCE).is_empty());
    sim.external(CHILD, Operation::Stop);
    app.refresh(&mut sim, None);
    assert!(app.offered(SOURCE).is_empty());
    sim.external(CHILD, Operation::Delete);
    app.refresh(&mut sim, None);
    assert_eq!(app.offered(SOURCE), &[Operation::Stop]);
}

#[test]
fn ambiguous_child_keeps_both_locks_including_after_restart() {
    let (mut app, mut sim, mut journal) = setup();
    app.request(&mut sim, &mut journal, SOURCE, &branch(), 0)
        .unwrap();
    app.test_state().assert_invariants("branch issued");
    sim.complete(SOURCE, false);
    sim.external(CHILD, Operation::Create);
    assert_eq!(
        app.observe_exit(SOURCE, &mut sim, &mut journal),
        Err(RequestError::StateChanged)
    );
    app.test_state().assert_invariants("ambiguous child");
    for name in [SOURCE, CHILD] {
        assert!(app.locked(name));
        assert_eq!(app.display(name), State::Unknown);
    }
    let mut app = Controller::recover(&mut sim, &mut journal, true, LIMITS).unwrap();
    app.refresh(&mut sim, None);
    assert_eq!(
        app.release_uncertain(CHILD, &mut sim, &mut journal),
        Err(RequestError::Locked)
    );
    app.test_state().assert_invariants("release refused");
    assert!(app.locked(CHILD) && app.locked(SOURCE));
    assert_eq!(journal.records().unwrap().len(), 1);
}

#[test]
fn checks_branch_target_and_branchability_again_before_dispatch() {
    let (mut app, mut sim, mut journal) = setup();
    sim.details.get_mut(SOURCE).unwrap().branchable = false;
    assert_eq!(
        app.request(&mut sim, &mut journal, SOURCE, &branch(), 0),
        Err(RequestError::StateChanged)
    );
    sim.details.get_mut(SOURCE).unwrap().branchable = true;
    app.refresh(&mut sim, None);
    sim.external(CHILD, Operation::Create);
    assert_eq!(
        app.request(&mut sim, &mut journal, SOURCE, &branch(), 0),
        Err(RequestError::StateChanged)
    );
    assert_eq!(sim.calls(SOURCE), 0);
    assert!(journal.records().unwrap().is_empty());
}

#[test]
fn incomplete_parent_fields_or_children_block_start_and_delete_even_after_external_stop() {
    let (mut app, mut sim, mut journal) = setup();
    sim.external(SOURCE, Operation::Stop);
    app.refresh(&mut sim, None);
    sim.external(CHILD, Operation::Create);
    sim.details.insert(
        CHILD.into(),
        MachineDetails {
            parent: Parent::Unknown,
            ..Default::default()
        },
    );
    assert_eq!(
        app.request(&mut sim, &mut journal, SOURCE, &Action::ConfirmedDelete, 0),
        Err(RequestError::StateChanged)
    );
    assert!(app.offered(SOURCE).is_empty());
    sim.details.get_mut(CHILD).unwrap().parent = Parent::Machine(SOURCE.into());
    app.refresh(&mut sim, None);
    assert!(app.offered(SOURCE).is_empty());
    for action in [Action::Start, Action::ConfirmedDelete] {
        assert_eq!(
            app.request(&mut sim, &mut journal, SOURCE, &action, 0),
            Err(RequestError::StateChanged)
        );
    }
    assert_eq!(sim.calls(SOURCE), 0);
}

#[test]
fn branch_timeout_marks_and_locks_both_names_until_exit() {
    let (mut app, mut sim, mut journal) = setup();
    app.request(&mut sim, &mut journal, SOURCE, &branch(), 0)
        .unwrap();
    app.timed_out_after(&mut sim, SOURCE, 30_000);
    let state = app.test_state();
    state.assert_invariants("branch timeout");
    assert!(state.timed_out.contains(SOURCE) && state.timed_out.contains(CHILD));
    assert!(state.started.contains(SOURCE));
    sim.complete(SOURCE, true);
    app.observe_exit(SOURCE, &mut sim, &mut journal).unwrap();
    let state = app.test_state();
    state.assert_invariants("late branch exit");
    assert!(state.locks.is_empty());
}
