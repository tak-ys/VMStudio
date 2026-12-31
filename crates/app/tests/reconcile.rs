use vmstudio_app::controller::Controller;
use vmstudio_backend_sim::{MemoryJournal, Simulator};
use vmstudio_domain::{backend::Action, validation::HostLimits, Operation, State};
#[test]
fn after_a_successful_stop_the_inventory_still_wins() {
    let mut sim = Simulator::default();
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
    let vm = "vmstudio-a";
    sim.machines.insert(vm.into(), State::Running);
    app.refresh(&mut sim, None);
    app.request(&mut sim, &mut journal, vm, &Action::Stop, 0)
        .unwrap();
    assert!(sim.complete(vm, true));
    sim.external(vm, Operation::Start);
    app.observe_exit(vm, &mut sim, &mut journal).unwrap();
    assert_eq!(app.display(vm), State::Running);
    assert_eq!(app.offered(vm), &[Operation::Stop]);
}

#[test]
fn failed_spawn_releases_only_a_provably_empty_slot() {
    use vmstudio_backend_sim::ProcessError;
    use vmstudio_domain::backend::SpawnError;
    use vmstudio_journal::Journal;
    for uncertain in [false, true] {
        let mut sim = Simulator::default();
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
        let vm = "vmstudio-a";
        sim.machines.insert(vm.into(), State::Stopped);
        sim.next_spawn_error = Some(if uncertain {
            SpawnError::Uncertain(ProcessError)
        } else {
            SpawnError::NoChild(ProcessError)
        });
        app.refresh(&mut sim, None);
        assert!(app
            .request(&mut sim, &mut journal, vm, &Action::Start, 0)
            .is_err());
        assert_eq!(app.locked(vm), uncertain);
        assert_eq!(journal.records().unwrap().len(), usize::from(uncertain));
        assert_eq!(sim.calls(vm), 0);
    }
}
