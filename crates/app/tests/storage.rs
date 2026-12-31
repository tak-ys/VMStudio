use vmstudio_app::controller::{Controller, RequestError};
use vmstudio_backend_sim::{MemoryJournal, Simulator};
use vmstudio_domain::{
    backend::Action, storage::DiskSizes, validation::HostLimits, DiskLimit, Operation,
};
use vmstudio_journal::Journal;

const VM: &str = "vmstudio-disk";
fn setup() -> (Controller, Simulator, MemoryJournal) {
    let mut sim = Simulator::default();
    sim.external(VM, Operation::Create);
    sim.details.get_mut(VM).unwrap().storage = DiskLimit::Explicit(1024);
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
    (app, sim, journal)
}
fn grow() -> Action {
    Action::GrowDisks {
        before: DiskSizes {
            storage: 1024,
            overlay: 10,
        },
        after: DiskSizes {
            storage: 1024,
            overlay: 12,
        },
    }
}

#[test]
fn changing_the_other_disk_preserves_an_external_limit_and_locks_across_restart() {
    let (mut app, mut sim, mut journal) = setup();
    app.request(&mut sim, &mut journal, VM, &grow(), 1).unwrap();
    let intent = &journal.records().unwrap()[0].intent;
    assert_eq!(
        intent.argv,
        ["machine", "update", "--name", VM, "--overlay", "12"]
    );
    let mut restarted = Controller::recover(
        &mut sim,
        &mut journal,
        true,
        HostLimits {
            logical_cpus: 2,
            physical_memory_mib: 4096,
        },
    )
    .unwrap();
    assert!(restarted.locked(VM));
    assert!(sim.complete(VM, true));
    restarted.observe_exit(VM, &mut sim, &mut journal).unwrap();
    assert!(!restarted.locked(VM));
    assert_eq!(sim.details[VM].storage, DiskLimit::Explicit(1024));
    assert_eq!(sim.details[VM].overlay, DiskLimit::Explicit(12));
}

#[test]
fn state_or_capacity_changed_since_open_blocks_dispatch() {
    for start in [false, true] {
        let (mut app, mut sim, mut journal) = setup();
        if start {
            sim.external(VM, Operation::Start);
        } else {
            sim.details.get_mut(VM).unwrap().overlay = DiskLimit::Explicit(11);
        }
        assert_eq!(
            app.request(&mut sim, &mut journal, VM, &grow(), 1),
            Err(RequestError::StateChanged)
        );
        assert_eq!(sim.calls(VM), 0);
        assert!(journal.records().unwrap().is_empty());
    }
}

#[test]
fn partial_completion_reports_the_failed_axis_and_refreshes_both_values() {
    let (mut app, mut sim, mut journal) = setup();
    sim.details.get_mut(VM).unwrap().storage = DiskLimit::Explicit(1);
    app.refresh(&mut sim, None);
    let action = Action::GrowDisks {
        before: DiskSizes {
            storage: 1,
            overlay: 10,
        },
        after: DiskSizes {
            storage: 2,
            overlay: 12,
        },
    };
    app.request(&mut sim, &mut journal, VM, &action, 1).unwrap();
    sim.complete(VM, false);
    sim.details.get_mut(VM).unwrap().storage = DiskLimit::Explicit(2);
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
    assert!(app.locked(VM));
    assert_eq!(
        app.observe_exit(VM, &mut sim, &mut journal),
        Err(RequestError::DiskMismatch {
            storage: Some(true),
            overlay: Some(false)
        })
    );
    assert_eq!(
        DiskSizes::observed(&app.rows()[0].details),
        Some(DiskSizes {
            storage: 2,
            overlay: 10
        })
    );
    assert_eq!(sim.calls(VM), 1);
}

#[test]
fn unsupported_backend_refuses_explicit_disk_choices_and_growth_before_spawning() {
    let mut sim = Simulator::default();
    sim.capability_override = Some(vmstudio_domain::backend::Capabilities::default());
    let mut journal = MemoryJournal::default();
    let mut app = Controller::recover(
        &mut sim,
        &mut journal,
        true,
        HostLimits {
            logical_cpus: 1,
            physical_memory_mib: 2048,
        },
    )
    .unwrap();
    app.refresh(&mut sim, None);
    for action in [
        Action::Create {
            creation_id: None,
            image: None,
            cpus: 1,
            memory_mib: 512,
            network: false,
            destinations: Vec::new(),
            disks: vmstudio_domain::storage::DiskChanges {
                storage: Some(2),
                overlay: None,
            },
        },
        grow(),
    ] {
        assert_eq!(
            app.request(&mut sim, &mut journal, VM, &action, 0),
            Err(RequestError::Unsupported)
        );
    }
    assert_eq!(sim.calls(VM), 0);
    assert!(journal.records().unwrap().is_empty());
}
