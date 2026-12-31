use crate::controller::{Controller, RequestError};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
};
use vmstudio_backend_sim::{Boundary, MemoryJournal, Simulator};
use vmstudio_domain::{backend::Action, ListError, Operation};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    id: String,
    title: String,
    covers: Vec<String>,
    config: Config,
    initial: Initial,
    steps: Vec<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Config {
    delete_enabled: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Initial {
    vms: Vec<Row>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    name: String,
    state: String,
}

#[derive(Deserialize, Debug, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Verb {
    Create,
    Start,
    Stop,
    Delete,
}
impl Verb {
    fn action(
        self,
        image: Option<String>,
        cpus: Option<u32>,
        memory_mib: Option<u64>,
        network: bool,
    ) -> Action {
        match self {
            Self::Create => Action::Create {
                creation_id: None,
                image,
                cpus: cpus.unwrap_or(1),
                memory_mib: memory_mib.unwrap_or(1024),
                disks: Default::default(),
                network,
                destinations: Vec::new(),
            },
            Self::Start => Action::Start,
            Self::Stop => Action::Stop,
            Self::Delete => Action::ConfirmedDelete,
        }
    }
}
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
enum At {
    #[serde(rename = "afterIntent")]
    Intent,
    #[serde(rename = "afterSpawn")]
    Spawn,
    #[serde(rename = "afterPid")]
    Pid,
    #[serde(rename = "afterResumeMark")]
    ResumeMark,
    #[serde(rename = "afterResume")]
    Resume,
}
impl From<At> for Boundary {
    fn from(at: At) -> Self {
        match at {
            At::Intent => Self::Intent,
            At::Spawn => Self::Spawn,
            At::Pid => Self::Pid,
            At::ResumeMark => Self::ResumeMark,
            At::Resume => Self::Resume,
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Failure {
    MissingCli,
    NonzeroExit,
    BadJson,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Success,
    Failure,
}
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "camelCase", deny_unknown_fields)]
enum Step {
    Refresh {
        vm: Option<String>,
    },
    Request {
        vm: String,
        op: Verb,
        image: Option<String>,
        cpus: Option<u32>,
        #[serde(rename = "memoryMib")]
        memory_mib: Option<u64>,
        #[serde(default)]
        network: bool,
    },
    Complete {
        vm: String,
        outcome: Outcome,
    },
    Timeout {
        vm: String,
    },
    External {
        vm: String,
        op: Verb,
    },
    CrashRestart {
        at: Option<At>,
    },
    FailJournal {
        enabled: bool,
    },
    FailList {
        kind: Failure,
    },
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct Expect {
    display: BTreeMap<String, String>,
    offered: BTreeMap<String, Vec<String>>,
    locked: BTreeMap<String, bool>,
    backend_calls: BTreeMap<String, u32>,
    list_status: Option<String>,
    dispatched: Option<bool>,
    error: Option<String>,
}

const HOST: vmstudio_domain::validation::HostLimits = vmstudio_domain::validation::HostLimits {
    logical_cpus: 4,
    physical_memory_mib: 8192,
};
struct Case {
    app: Controller,
    sim: Simulator,
    journal: MemoryJournal,
    delete_enabled: bool,
}
impl Case {
    fn restart(&mut self) {
        self.app = Controller::recover(&mut self.sim, &mut self.journal, self.delete_enabled, HOST)
            .unwrap();
    }

    fn step(&mut self, step: Step, expect: Expect, context: &str) {
        let mut dispatched = None;
        let mut error = None;
        match step {
            Step::Refresh { vm } => self.app.refresh(&mut self.sim, vm.as_deref()),
            Step::Request {
                vm,
                op,
                image,
                cpus,
                memory_mib,
                network,
            } => {
                let before = self.sim.calls(&vm);
                let action = op.action(image, cpus, memory_mib, network);
                let result = catch_unwind(AssertUnwindSafe(|| {
                    self.app
                        .request(&mut self.sim, &mut self.journal, &vm, &action, 0)
                }));
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        error = Some(match e {
                            RequestError::DiskMismatch { .. } => "diskMismatch",
                            RequestError::NetworkMismatch => "networkMismatch",
                            RequestError::InvalidInput => "invalidInput",
                            RequestError::Locked => "locked",
                            RequestError::StateChanged => "stateChanged",
                            RequestError::JournalUnavailable => "journalUnavailable",
                            RequestError::BackendUnavailable => "backendUnavailable",
                            RequestError::Unsupported => "unsupported",
                        })
                    }
                    Err(e) if e.is::<Boundary>() => self.restart(),
                    Err(e) => std::panic::resume_unwind(e),
                }
                dispatched = Some(self.sim.calls(&vm) > before);
            }
            Step::Complete { vm, outcome } => {
                assert!(
                    self.sim.complete(&vm, matches!(outcome, Outcome::Success)),
                    "{context}: no outstanding call"
                );
                self.app
                    .observe_exit(&vm, &mut self.sim, &mut self.journal)
                    .unwrap();
            }
            Step::Timeout { vm } => self.app.timeout(&vm),
            Step::External { vm, op } => self
                .sim
                .external(&vm, op.action(None, None, None, false).operation()),
            Step::CrashRestart { at: None } => self.restart(),
            Step::CrashRestart { at: Some(at) } => self.sim.faults.arm(at.into()),
            Step::FailJournal { enabled } => self.journal.unavailable = enabled,
            Step::FailList { kind } => {
                self.sim.next_list_error = Some(match kind {
                    Failure::MissingCli => ListError::MissingCli,
                    Failure::BadJson => ListError::BadJson,
                    Failure::NonzeroExit => ListError::NonzeroExit,
                })
            }
        }
        self.app.test_state().assert_invariants(context);
        if let Some(want) = expect.dispatched {
            assert_eq!(dispatched, Some(want), "{context}: dispatched");
        }
        if let Some(want) = expect.error {
            assert_eq!(error, Some(want.as_str()), "{context}: error");
        }
        if let Some(want) = expect.list_status {
            let actual = match self.app.inventory() {
                None => "unobserved",
                Some(Ok(true)) => "empty",
                Some(Ok(false)) => "ok",
                Some(Err(ListError::BadJson)) => "badJson",
                Some(Err(ListError::MissingCli)) => "missingCli",
                Some(Err(ListError::NonzeroExit)) => "nonzeroExit",
            };
            assert_eq!(actual, want, "{context}: listStatus");
        }
        for (vm, want) in expect.display {
            assert_eq!(
                format!("{:?}", self.app.display(&vm)),
                want,
                "{context}: display[{vm}]"
            );
        }
        for (vm, want) in expect.locked {
            assert_eq!(self.app.locked(&vm), want, "{context}: locked[{vm}]");
        }
        for (vm, want) in expect.backend_calls {
            assert_eq!(self.sim.calls(&vm), want, "{context}: backendCalls[{vm}]");
        }
        for (vm, want) in expect.offered {
            let actual: BTreeSet<_> = self
                .app
                .offered(&vm)
                .iter()
                .map(|op| match op {
                    Operation::Create => "create",
                    Operation::Start => "start",
                    Operation::Stop => "stop",
                    Operation::Branch => "branch",
                    Operation::GrowDisks => "growDisks",
                    Operation::SetNetwork => "setNetwork",
                    Operation::Delete => "delete",
                    Operation::Checkpoint => "checkpoint",
                })
                .collect();
            assert_eq!(
                actual,
                want.iter().map(String::as_str).collect(),
                "{context}: offered[{vm}]"
            );
        }
    }
}
fn replay(path: &Path) {
    let fx: Fixture = serde_json::from_slice(&fs::read(path).unwrap())
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(path.file_stem().unwrap().to_str(), Some(fx.id.as_str()));
    assert!(!fx.title.is_empty() && !fx.covers.is_empty() && !fx.steps.is_empty());
    let mut sim = Simulator::default();
    sim.machines.extend(fx.initial.vms.into_iter().map(|r| {
        (
            r.name,
            vmstudio_backend_smolvm::codec::parse_state(Some(&r.state)),
        )
    }));
    let mut journal = MemoryJournal::default();
    journal.faults = sim.faults.clone();
    let delete_enabled = fx.config.delete_enabled;
    let app = Controller::recover(&mut sim, &mut journal, delete_enabled, HOST).unwrap();
    app.test_state().assert_invariants(&fx.id);
    let mut case = Case {
        app,
        sim,
        journal,
        delete_enabled,
    };
    for (i, mut value) in fx.steps.into_iter().enumerate() {
        let ctx = format!("{} step {} ({})", fx.id, i + 1, value["do"]);
        let ex = value
            .as_object_mut()
            .unwrap_or_else(|| panic!("{ctx}: expected object"))
            .remove("expect");
        let expect = ex
            .map(serde_json::from_value)
            .transpose()
            .unwrap_or_else(|e| panic!("{ctx}: {e}"))
            .unwrap_or_default();
        let step = serde_json::from_value(value).unwrap_or_else(|e| panic!("{ctx}: {e}"));
        case.step(step, expect, &ctx);
    }
}
fn suite(subdir: &str, minimum: usize) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/acceptance")
        .join(subdir);
    let mut paths: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
        .collect();
    paths.sort();
    assert!(paths.len() >= minimum, "missing scenarios");
    for path in paths {
        replay(&path);
    }
}
#[test]
fn acceptance_scenarios() {
    suite("", 15);
}
#[test]
fn quint_traces() {
    suite("mbt", 20);
}
#[test]
fn rejects_unknown_vocabulary() {
    assert!(serde_json::from_str::<Expect>(r#"{"loked":{}}"#).is_err());
    assert!(serde_json::from_str::<Step>(r#"{"do":"refesh"}"#).is_err());
}
