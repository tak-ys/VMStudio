use vmstudio_app::controller::{Controller, RequestError};
use vmstudio_backend_sim::{MemoryJournal, Simulator};
use vmstudio_domain::{backend::Action, validation::HostLimits};
use vmstudio_journal::Journal;

#[test]
fn invalid_requests_never_reach_the_journal_or_backend() {
    let limits = HostLimits {
        logical_cpus: 4,
        physical_memory_mib: 8192,
    };
    let mut backend = Simulator::default();
    let mut journal = MemoryJournal::default();
    let mut app = Controller::recover(&mut backend, &mut journal, true, limits).unwrap();
    app.refresh(&mut backend, None);
    for (vm, image, cpus, memory_mib) in [
        ("-invalid", "alpine:3.20", 1, 1024),
        ("a", "-example", 1, 1024),
        ("a", "rootfs.tar", 1, 1024),
        ("a", "./disk", 1, 1024),
        ("a", "alpine:3.20", 5, 1024),
        ("a", "alpine:3.20", 1, 4097),
    ] {
        let action = Action::Create {
            creation_id: None,
            image: Some(image.into()),
            cpus,
            memory_mib,
            disks: Default::default(),
            network: true,
            destinations: Vec::new(),
        };
        assert_eq!(
            app.request(&mut backend, &mut journal, vm, &action, 0),
            Err(RequestError::InvalidInput)
        );
        assert!(journal.records().unwrap().is_empty());
        assert_eq!(backend.calls(vm), 0);
    }
}

#[test]
fn registry_image_accepts_both_guest_network_choices() {
    let mut backend = Simulator::default();
    let mut journal = MemoryJournal::default();
    let mut app = Controller::recover(
        &mut backend,
        &mut journal,
        true,
        HostLimits {
            logical_cpus: 1,
            physical_memory_mib: 1024,
        },
    )
    .unwrap();
    app.refresh(&mut backend, None);
    for network in [false, true] {
        let action = Action::Create {
            creation_id: None,
            image: Some("alpine:3.20".into()),
            cpus: 1,
            memory_mib: 512,
            disks: Default::default(),
            network,
            destinations: Vec::new(),
        };
        let name = if network {
            "vmstudio-on"
        } else {
            "vmstudio-off"
        };
        assert_eq!(
            app.request(&mut backend, &mut journal, name, &action, 0),
            Ok(())
        );
        assert_eq!(backend.calls(name), 1);
        let record = journal
            .records()
            .unwrap()
            .into_iter()
            .find(|r| r.intent.vm == name)
            .unwrap();
        assert_eq!(record.intent.argv.iter().any(|arg| arg == "--net"), network);
    }
}
