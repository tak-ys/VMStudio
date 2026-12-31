use super::*;
use std::sync::{atomic::Ordering, mpsc};
use vmstudio_app::checkpoints::{Catalog, SourceCheckpoints};
use vmstudio_backend_smolvm::codec::CODEC;
use vmstudio_domain::{backend::Action, storage::DiskChanges};

const NAME: &str = "vmstudio-p31-shared";

/// Requires a separate driver that prepares two isolated Windows CLI installations.
#[test]
#[ignore = "requires two real Windows executables and disposable app data"]
fn version_switch_and_dispatch() {
    let profile = PathBuf::from(env::var_os("VMSTUDIO_VERSION_TEST_ROOT").unwrap());
    assert!(profile.starts_with(env::temp_dir()));
    assert!(profile
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("vmstudio-p31-real-"));
    let dir = app_dir("LOCALAPPDATA").unwrap();
    assert_eq!(dir, profile.join("local/VMStudio"));
    assert_eq!(
        app_dir("APPDATA").unwrap(),
        profile.join("roaming/VMStudio")
    );
    assert_eq!(std::fs::read(profile.join("test-marker")).unwrap(), b"P3-1");
    let first = PathBuf::from(env::var_os("VMSTUDIO_VERSION_FIRST").unwrap());
    let second = PathBuf::from(env::var_os("VMSTUDIO_VERSION_SECOND").unwrap());
    let first_version = open(Some(&first)).unwrap().version().to_owned();
    let second_version = open(Some(&second)).unwrap().version().to_owned();
    assert_ne!(first_version, second_version);
    register(&first).unwrap();
    register(&second).unwrap();
    select(&first, &first_version).unwrap();
    Settings::update(|s| s.version = Some(second_version.clone())).unwrap();
    assert!(matches!(
        checked(Some(&first), true),
        Err(ConfigurationError::FoundVersion(_))
    ));
    select(&first, &first_version).unwrap();
    assert!(matches!(
        checked(Some(&profile.join("missing/smolvm.exe")), true),
        Err(ConfigurationError::NotFound)
    ));
    if env::var("VMSTUDIO_VERSION_ACTION").unwrap() == "create" && second_version == "1.35.4" {
        refuses_foreign_recovery(&dir, &first, &second);
    }
    let journal =
        FileJournal::acquire_scoped(&dir, &CODEC, vmstudio_backend_smolvm::journal_scope_matches)
            .unwrap();
    let (sender, rx) = worker::channel();
    let (changed, views) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        run(
            journal,
            Some(first),
            HostLimits {
                logical_cpus: 2,
                physical_memory_mib: 4096,
            },
            rx,
            |v| {
                changed.send(v).unwrap();
            },
            &OperationLog::default(),
        )
    });
    let receive = || {
        let v = views.recv_timeout(Duration::from_secs(45)).unwrap();
        assert!(
            v.error.is_none() && v.failure.is_none(),
            "unexpected failure: {:?}",
            v.error
        );
        assert!(matches!(v.inventory, Some(Ok(_))));
        sender.displayed.store(v.generation, Ordering::SeqCst);
        v
    };
    let initial = receive();
    assert_eq!(initial.version.as_deref(), Some(first_version.as_str()));
    let stage = settings().unwrap().with_extension("pending");
    std::fs::create_dir(&stage).unwrap();
    assert!(sender.send(Command::Configure(second.clone())).is_ok());
    let refused = views.recv_timeout(Duration::from_secs(45)).unwrap();
    assert!(refused.show_settings && refused.failure.is_some());
    assert_eq!(refused.version, initial.version);
    assert!(refused.generation > initial.generation);
    sender.displayed.store(refused.generation, Ordering::SeqCst);
    assert_eq!(Settings::load().unwrap().version, initial.version);
    std::fs::remove_dir(stage).unwrap();
    assert!(sender.send(Command::Configure(second.clone())).is_ok());
    let selected = receive();
    assert_eq!(selected.version.as_deref(), Some(second_version.as_str()));
    assert!(selected.generation > initial.generation);
    assert_eq!(
        Settings::load().unwrap().version.as_deref(),
        Some(second_version.as_str())
    );
    assert_eq!(Settings::load().unwrap().executables.len(), 2);
    let create = env::var("VMSTUDIO_VERSION_ACTION").unwrap() == "create";
    let cpu = |version: &str| if version == "1.35.4" { 1 } else { 2 };
    let command = if create {
        assert!(selected.rows.is_empty());
        Command::Request(
            NAME.into(),
            Action::Create {
                creation_id: None,
                image: None,
                cpus: cpu(&second_version),
                memory_mib: 512,
                network: false,
                destinations: Vec::new(),
                disks: DiskChanges {
                    storage: Some(1),
                    overlay: Some(1),
                },
            },
        )
    } else {
        let row = selected.rows.iter().find(|r| r.name == NAME).unwrap();
        assert_eq!(row.details.resources.unwrap().0, cpu(&second_version));
        let group = SourceCheckpoints::for_vm(NAME, &second_version, &selected.checkpoints);
        assert_eq!(group.ids.len(), 1);
        Command::ConfirmedDelete(NAME.into(), group.ids)
    };
    let dispatch = |command| {
        assert!(sender.send(command).is_ok());
        let mut state = receive();
        while state.rows.iter().any(|r| r.processing.is_some()) {
            state = receive();
        }
        state
    };
    let v = dispatch(command);
    assert_eq!(v.rows.iter().any(|r| r.name == NAME), create);
    if create {
        assert_eq!(v.rows[0].details.resources.unwrap().0, cpu(&second_version));
        if env::var("VMSTUDIO_VERSION_BOOT_LEGACY").as_deref() == Ok("1")
            && second_version == "1.35.4"
        {
            use vmstudio_app::checkpoints::operations::Command::Save;
            assert_eq!(
                dispatch(Command::Request(NAME.into(), Action::Start)).rows[0].state,
                vmstudio_domain::State::Running
            );
            let saved = dispatch(Command::Checkpoint(Save(NAME.into(), "saved".into())));
            assert!(saved.checkpoint_warning.is_none());
            assert!(saved.checkpoints.iter().any(|r| r.verified
                && r.entry.source == NAME
                && r.entry.version == second_version));
            assert_eq!(
                dispatch(Command::Request(NAME.into(), Action::Stop)).rows[0].state,
                vmstudio_domain::State::Stopped
            );
        } else {
            let catalog = Catalog::new(dir, &CODEC);
            let file = catalog
                .reserve(NAME, "fixture", &second_version, u64::MAX)
                .unwrap();
            std::fs::write(file.path(), second_version.as_bytes()).unwrap();
            catalog.finish(file.id()).unwrap();
        }
    }
    drop(sender);
    thread.join().unwrap();
}

fn refuses_foreign_recovery(dir: &Path, active: &Path, owner: &Path) {
    use vmstudio_domain::{backend::Backend, Operation};
    use vmstudio_journal::Intent;
    let foreign = open(Some(owner)).unwrap();
    let acquire = || {
        FileJournal::acquire_scoped(dir, &CODEC, vmstudio_backend_smolvm::journal_scope_matches)
            .unwrap()
    };
    let mut journal = acquire();
    journal.initialize().unwrap();
    journal
        .begin(Intent {
            version: Some(foreign.version().into()),
            vm: NAME.into(),
            operation: Operation::Start,
            argv: foreign.mutation_argv(NAME, &Action::Start).unwrap(),
            created_ms: 1,
            branch_child: None,
            checkpoint_id: None,
        })
        .unwrap();
    let file = dir.join("journal.jsonl");
    let before = std::fs::read(&file).unwrap();
    let (tx, inbox) = worker::channel();
    let (changed, views) = mpsc::channel();
    let active = active.to_owned();
    let handle = std::thread::spawn(move || {
        run(
            journal,
            Some(active),
            HostLimits {
                logical_cpus: 2,
                physical_memory_mib: 4096,
            },
            inbox,
            |v| changed.send(v).unwrap(),
            &OperationLog::default(),
        )
    });
    let view = views.recv_timeout(Duration::from_secs(30)).unwrap();
    assert!(view.show_settings && view.rows.is_empty());
    assert!(
        matches!(view.failure.map(|f| f.kind), Some(vmstudio_app::feedback::FailureKind::Configuration(ConfigurationError::JournalVersion(v))) if v == foreign.version())
    );
    assert!(tx
        .send(Command::Request(NAME.into(), Action::Start))
        .is_ok());
    let refused = views.recv_timeout(Duration::from_secs(30)).unwrap();
    assert!(refused.show_settings && refused.rows.is_empty());
    drop(tx);
    handle.join().unwrap();
    assert_eq!(std::fs::read(file).unwrap(), before);
    acquire().clear(NAME).unwrap();
}
