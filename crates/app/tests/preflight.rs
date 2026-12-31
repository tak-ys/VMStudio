use vmstudio_app::preflight;
use vmstudio_backend_sim::Simulator;
use vmstudio_domain::{ListError, State};

#[test]
fn a_failed_inventory_cannot_establish_absence() {
    let mut backend = Simulator::default();
    backend.next_list_error = Some(ListError::BadJson);
    assert_eq!(
        preflight(&mut backend, "vmstudio-a"),
        Err(ListError::BadJson)
    );
    assert_eq!(preflight(&mut backend, "vmstudio-a"), Ok(State::Absent));
}
