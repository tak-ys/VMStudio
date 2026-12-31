use vmstudio_app::controller::Controller;
use vmstudio_backend_sim::{MemoryJournal, Simulator};
use vmstudio_domain::{backend::Action, validation::HostLimits, ListError, Operation, State};

#[test]
fn external_rows_survive_list_errors_and_locks_have_no_actions() {
    let mut backend = Simulator::default();
    backend.machines.insert("external".into(), State::Stopped);
    let mut journal = MemoryJournal::default();
    let mut app = Controller::recover(
        &mut backend,
        &mut journal,
        true,
        HostLimits {
            logical_cpus: 4,
            physical_memory_mib: 8192,
        },
    )
    .unwrap();
    app.refresh(&mut backend, None);
    assert_eq!(app.rows()[0].details.resources, None);
    backend.next_list_error = Some(ListError::BadJson);
    app.refresh(&mut backend, None);
    let rows = app.rows();
    assert_eq!(
        (&*rows[0].name, rows[0].state),
        ("external", State::Unknown)
    );
    assert!(rows[0].offered.is_empty());
    app.refresh(&mut backend, None);
    app.request(&mut backend, &mut journal, "external", &Action::Start, 0)
        .unwrap();
    assert_eq!(app.rows()[0].processing, Some(Operation::Start));
    assert!(app.rows()[0].offered.is_empty());
    backend.complete("external", true);
    app.observe_exit("external", &mut backend, &mut journal)
        .unwrap();
    assert_eq!(app.rows()[0].state, State::Running);
    backend.external("external", Operation::Delete);
    app.refresh(&mut backend, None);
    assert!(app.rows().is_empty());
}
