#![cfg(windows)]
use std::{
    env,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use vmstudio_app::controller::Controller;
use vmstudio_backend_sim::MemoryJournal;
use vmstudio_backend_smolvm::Smolvm;
use vmstudio_domain::{backend::Action, validation::HostLimits, State};
use vmstudio_journal::Journal;

#[test]
#[ignore = "creates a unique real VM; run serially on the designated Windows host"]
fn lifecycle_network_off() {
    let exe =
        PathBuf::from(env::var_os("VMSTUDIO_SMOLVM_1354").expect("absolute smolvm 1.35.4 path"));
    let mut backend = Smolvm::open(&exe).unwrap();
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
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let vm = format!("vmstudio-p104-{}-{}", now.as_millis(), std::process::id());
    app.refresh(&mut backend, None);
    assert_eq!(app.display(&vm), State::Absent);
    println!("test VM {vm}");
    for (action, want) in [
        (
            Action::Create {
                creation_id: None,
                image: None,
                cpus: 1,
                memory_mib: 512,
                disks: Default::default(),
                network: false,
                destinations: Vec::new(),
            },
            State::Stopped,
        ),
        (Action::Start, State::Running),
        (Action::Stop, State::Stopped),
        (Action::ConfirmedDelete, State::Absent),
    ] {
        app.request(
            &mut backend,
            &mut journal,
            &vm,
            &action,
            now.as_millis() as u64,
        )
        .unwrap();
        let record = &journal.records().unwrap()[0];
        let root = PathBuf::from(env::var_os("LOCALAPPDATA").unwrap())
            .join("VMStudio")
            .join("smolvm");
        assert_eq!(record.intent.argv[0], "--state-dir");
        assert_eq!(PathBuf::from(&record.intent.argv[1]), root);
        assert_eq!(
            record.intent.argv[2..],
            vmstudio_backend_smolvm::codec::mutation_args(&action, &vm)
        );
        let id = record.child.unwrap();
        backend
            .watch_exit(id)
            .unwrap()
            .recv_timeout(Duration::from_secs(150))
            .expect("CLI still outstanding; reconcile before proceeding")
            .unwrap();
        let code = backend.take_result(id).unwrap().unwrap();
        app.observe_exit(&vm, &mut backend, &mut journal).unwrap();
        println!(
            "{:?}: exit {code}, state {:?}",
            action.operation(),
            app.display(&vm)
        );
        assert_eq!(code, 0);
        assert_eq!(app.display(&vm), want);
        assert!(!app.locked(&vm));
    }
}

#[test]
#[ignore = "requires an isolated temporary LOCALAPPDATA and smolvm 1.35.4"]
fn configured_disks_grow_on_the_next_boot() {
    use std::process::Command;
    use vmstudio_domain::storage::{DiskChanges, DiskSizes};
    let appdata = PathBuf::from(env::var_os("LOCALAPPDATA").unwrap())
        .canonicalize()
        .unwrap();
    let temp = env::temp_dir().canonicalize().unwrap();
    assert_eq!(appdata.parent(), Some(temp.as_path()));
    assert!(appdata
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("vmstudio-p218-live-"));
    let state = appdata.join("VMStudio").join("smolvm");
    assert!(!state.exists(), "provide a fresh isolated profile");
    let exe = PathBuf::from(env::var_os("VMSTUDIO_SMOLVM_1354").unwrap());
    let mut backend = Smolvm::open(&exe).unwrap();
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
    let vm = format!("vmstudio-p218-{}", std::process::id());
    app.refresh(&mut backend, None);
    assert_eq!(app.display(&vm), State::Absent);
    let first = DiskSizes {
        storage: 1,
        overlay: 1,
    };
    let second = DiskSizes {
        storage: 2,
        ..first
    };
    for (action, boot) in [
        (
            Action::Create {
                creation_id: None,
                image: None,
                cpus: 1,
                memory_mib: 512,
                network: false,
                destinations: Vec::new(),
                disks: DiskChanges {
                    storage: Some(1),
                    overlay: Some(1),
                },
            },
            None,
        ),
        (Action::Start, Some(first)),
        (Action::Stop, None),
        (
            Action::GrowDisks {
                before: first,
                after: second,
            },
            None,
        ),
        (Action::Start, Some(second)),
        (Action::Stop, None),
        (Action::ConfirmedDelete, None),
    ] {
        app.request(&mut backend, &mut journal, &vm, &action, 0)
            .unwrap();
        let record = journal.records().unwrap().pop().unwrap();
        assert_eq!(
            PathBuf::from(&record.intent.argv[1])
                .canonicalize()
                .unwrap(),
            state.canonicalize().unwrap()
        );
        backend
            .watch_exit(record.child.unwrap())
            .unwrap()
            .recv_timeout(Duration::from_secs(150))
            .unwrap()
            .unwrap();
        app.observe_exit(&vm, &mut backend, &mut journal).unwrap();
        if let Some(size) = boot {
            let observed = DiskSizes::observed(
                &app.rows()
                    .into_iter()
                    .find(|r| r.name == vm)
                    .unwrap()
                    .details,
            );
            assert_eq!(observed, Some(size));
            let guest = Command::new(&exe)
                .arg("--state-dir")
                .arg(&state)
                .args([
                    "machine",
                    "exec",
                    "--name",
                    &vm,
                    "--",
                    "sh",
                    "-c",
                    "cat /proc/partitions && df -k / /workspace",
                ])
                .output()
                .unwrap();
            assert!(guest.status.success());
            let text = String::from_utf8(guest.stdout).unwrap();
            for (device, gib) in [("vda", size.storage), ("vdb", size.overlay)] {
                let blocks = text
                    .lines()
                    .map(|line| line.split_whitespace().collect::<Vec<_>>())
                    .find(|parts| parts.len() == 4 && parts[3] == device)
                    .unwrap();
                assert_eq!(blocks[2].parse::<u64>().unwrap(), gib * (1 << 20));
            }
            println!(
                "storage={} overlay={} GiB\n{text}",
                size.storage, size.overlay
            );
        }
    }
    assert_eq!(app.display(&vm), State::Absent);
    assert!(journal.records().unwrap().is_empty());
}
