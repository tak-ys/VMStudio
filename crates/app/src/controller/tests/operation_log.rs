use crate::{
    controller::{Controller, RequestError},
    operation_log::{Event, OperationLog},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
use vmstudio_backend_sim::{MemoryJournal, Simulator};
use vmstudio_domain::NetworkSetting;
use vmstudio_domain::{
    backend::{Action, Backend, ChildState, SpawnError},
    validation::HostLimits,
    ChildIdentity, Inventory, ListError, State,
};
use vmstudio_journal::{Intent, Journal};

const VM: &str = "vmstudio-log-test";
const LIMITS: HostLimits = HostLimits {
    logical_cpus: 4,
    physical_memory_mib: 8192,
};
const IMAGE: &str = "example.invalid/test/private-image:v1";
const STDERR: &str = r"token=sample password=sample Authorization: sample C:\Users\Example\profile";

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "vmstudio-log-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn log(&self) -> OperationLog {
        OperationLog::new(Some(self.0.clone()), &vmstudio_backend_smolvm::codec::CODEC)
    }
    fn text(&self) -> String {
        fs::read_to_string(self.0.join("logs/vmstudio.log")).unwrap()
    }
    fn rows(&self) -> Vec<Value> {
        self.text()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create() -> Action {
    Action::Create {
        creation_id: None,
        image: Some(IMAGE.into()),
        cpus: 1,
        memory_mib: 1024,
        disks: Default::default(),
        network: true,
        destinations: Vec::new(),
    }
}

fn lifecycle(log: &OperationLog) {
    let mut sim = Simulator::default();
    let mut journal = MemoryJournal::default();
    let mut app =
        Controller::recover_logged(&mut sim, &mut journal, true, LIMITS, log.clone()).unwrap();
    app.refresh(&mut sim, None);
    for action in [
        create(),
        Action::Start,
        Action::Stop,
        Action::ConfirmedDelete,
    ] {
        app.request(&mut sim, &mut journal, VM, &action, 1).unwrap();
        app.test_state().assert_invariants("request issued");
        assert!(sim.complete(VM, true));
        app.observe_exit(VM, &mut sim, &mut journal).unwrap();
        app.test_state().assert_invariants("exit observed");
    }
    assert_eq!(app.display(VM), State::Absent);
}

#[test]
fn lifecycle_emits_four_complete_operations_without_image_or_output() {
    let tmp = Temp::new();
    let log = tmp.log();
    log.emit(
        None,
        Event::Startup {
            version: "test",
            smolvm_version: None,
            journal: "simulated",
        },
    );
    lifecycle(&log);
    log.emit(None, Event::Shutdown);
    let rows = tmp.rows();
    assert_eq!(rows.len(), 14);
    assert_eq!(rows[0]["event"], "startup");
    for (i, events) in rows[1..13].chunks(3).enumerate() {
        assert_eq!(events[0]["event"], "child_start");
        assert!(events[0]["pid"].as_u64().is_some());
        assert_eq!(events[1]["event"], "request");
        assert_eq!(
            events[1]["operation"],
            ["Create", "Start", "Stop", "Delete"][i]
        );
        assert_eq!(events[1]["result"], "issued");
        assert_eq!(events[2]["event"], "child_exit");
        assert_eq!(events[2]["exit_code"], 0);
        assert!(events[2]["duration_ms"].is_number());
        for e in events {
            assert_eq!(e["vm"], VM);
        }
    }
    assert_eq!(rows[13]["event"], "shutdown");
    for row in rows {
        let ts = row["ts"].as_str().unwrap();
        assert!(ts.ends_with('Z') && ts.len() == 24 && row["level"].is_string());
    }
    assert!(!tmp.text().contains(IMAGE));
}

struct FailingCli;
impl Inventory for FailingCli {
    fn list(&mut self) -> Result<BTreeMap<String, State>, ListError> {
        Ok(BTreeMap::new())
    }
}
impl Backend for FailingCli {
    fn codec(&self) -> &'static dyn vmstudio_domain::backend::BackendCodec {
        &vmstudio_backend_smolvm::codec::CODEC
    }
    fn capabilities(&self) -> vmstudio_domain::backend::Capabilities {
        vmstudio_backend_smolvm::codec::CAPABILITIES
    }
    fn mutation_argv(&self, vm: &str, action: &Action) -> Result<Vec<String>, Self::Error> {
        Ok(vmstudio_backend_smolvm::codec::mutation_args(action, vm))
    }

    type Error = &'static str;
    fn network_status(&mut self, _: &str) -> Result<(State, NetworkSetting), Self::Error> {
        Err(STDERR)
    }
    fn spawn_suspended(
        &mut self,
        _: &str,
        _: &Action,
    ) -> Result<ChildIdentity, SpawnError<Self::Error>> {
        Err(SpawnError::NoChild(STDERR))
    }
    fn resume(&mut self, _: ChildIdentity) -> Result<(), Self::Error> {
        unreachable!()
    }
    fn terminate_suspended(&mut self, _: ChildIdentity) -> Result<(), Self::Error> {
        unreachable!()
    }
    fn inspect(&mut self, _: &str, _: Option<ChildIdentity>) -> ChildState {
        ChildState::Gone
    }
}
#[test]
fn failed_requests_never_log_cli_diagnostics_or_invalid_names() {
    let tmp = Temp::new();
    let mut cli = FailingCli;
    let mut journal = MemoryJournal::default();
    let mut app =
        Controller::recover_logged(&mut cli, &mut journal, true, LIMITS, tmp.log()).unwrap();
    app.refresh(&mut cli, None);
    assert_eq!(
        app.request(&mut cli, &mut journal, STDERR, &create(), 1),
        Err(RequestError::InvalidInput)
    );
    assert_eq!(
        app.request(&mut cli, &mut journal, VM, &create(), 1),
        Err(RequestError::BackendUnavailable)
    );
    let raw = tmp.text();
    for forbidden in [
        IMAGE,
        "token=",
        "password=",
        "Authorization:",
        "Example",
        "--image",
    ] {
        assert!(!raw.contains(forbidden));
    }
    let rows = tmp.rows();
    assert!(rows[0].get("vm").is_none());
    assert_eq!(rows[0]["result"], "invalid_input");
    assert_eq!(rows[1]["stage"], "spawn");
    assert_eq!(rows[2]["result"], "backend_unavailable");
}

#[test]
fn unknown_exit_after_restart_has_null_observations() {
    let tmp = Temp::new();
    let mut journal = MemoryJournal::default();
    let mut sim = Simulator::default();
    journal
        .begin(Intent {
            version: None,
            branch_child: None,
            checkpoint_id: None,
            vm: VM.into(),
            operation: vmstudio_domain::Operation::Start,
            argv: vec![],
            created_ms: 1,
        })
        .unwrap();
    journal
        .record_child(
            VM,
            ChildIdentity {
                pid: 10,
                start_time: 20,
                main_thread_id: 30,
            },
        )
        .unwrap();
    journal.mark_resume(VM).unwrap();
    let mut app =
        Controller::recover_logged(&mut sim, &mut journal, true, LIMITS, tmp.log()).unwrap();
    let state = app.test_state();
    state.assert_invariants("recovered completed child");
    assert!(journal.records().unwrap().is_empty());
    assert!(!app.locked(VM));
    assert!(
        !state.exit_logged.contains(VM),
        "a cleared operation must not retain an exit marker"
    );
    app.observe_exit(VM, &mut sim, &mut journal).unwrap();
    let rows = tmp.rows();
    assert_eq!(
        rows.iter().filter(|r| r["event"] == "child_exit").count(),
        1
    );
    assert_eq!(rows[0]["branch"], "gone");
    assert_eq!(rows[1]["event"], "child_exit");
    for key in ["exit_code", "duration_ms"] {
        assert_eq!(rows[1].get(key), Some(&Value::Null));
    }
}

#[test]
fn rotates_before_writing_and_retains_newest_five_files() {
    let tmp = Temp::new();
    let log = tmp.log();
    let dir = tmp.0.join("logs");
    fs::create_dir(&dir).unwrap();
    for n in 0..7 {
        let prefix = format!("{{\"generation\":{n},\"padding\":\"");
        let line = format!("{prefix}{}\"}}\n", " ".repeat(1_000_000 - prefix.len() - 3));
        fs::write(dir.join("vmstudio.log"), line).unwrap();
        log.emit(Some(VM), Event::Timeout { elapsed_ms: 30000 });
    }
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 5);
    for n in 1..=4 {
        let bytes = fs::read(dir.join(format!("vmstudio.{n}.log"))).unwrap();
        assert_eq!(bytes.len(), 1_000_000);
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["generation"],
            7 - n
        );
    }
    assert!(tmp.text().len() < 1_000_000 && !log.take_warning());
}

#[test]
fn unavailable_log_warns_once_and_all_operations_complete() {
    let tmp = Temp::new();
    fs::write(tmp.0.join("logs"), "not a directory").unwrap();
    let log = tmp.log();
    lifecycle(&log);
    assert!(log.take_warning());
    lifecycle(&log);
    assert!(!log.take_warning());
}

#[test]
fn interrupted_append_preserves_prior_complete_lines() {
    let tmp = Temp::new();
    let log = tmp.log();
    log.emit(Some(VM), Event::Timeout { elapsed_ms: 30000 });
    let first = tmp.text();
    fs::write(
        tmp.0.join("logs/vmstudio.log"),
        format!("{first}{{\"partial\":"),
    )
    .unwrap();
    log.emit(None, Event::Shutdown);
    assert!(tmp.text().starts_with(&first));
    assert_eq!(tmp.rows().len(), 2);
    assert_eq!(tmp.rows()[1]["event"], "shutdown");
}
