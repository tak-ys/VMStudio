pub mod checkpoints;
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use vmstudio_app::controller::{RequestError, VmRow};
use vmstudio_app::feedback::Failure;
use vmstudio_app::operation_log::{Event, OperationLog};
use vmstudio_backend_sim::{MemoryJournal, Simulator};
use vmstudio_backend_smolvm::Diagnostics;
use vmstudio_domain::NetworkSetting;
use vmstudio_domain::{backend::Backend, validation::HostLimits, ListError, MachineDetails, State};
use vmstudio_journal::{Journal, Record};

pub use vmstudio_app::session::Command;

#[derive(Clone)]
pub struct CommandSender {
    inner: mpsc::Sender<(u64, Command)>,
    pub displayed: Arc<AtomicU64>,
}
pub struct Inbox {
    inner: mpsc::Receiver<(u64, Command)>,
    pub active: Arc<AtomicU64>,
}
pub fn channel() -> (CommandSender, Inbox) {
    let (tx, rx) = mpsc::channel();
    (
        CommandSender {
            inner: tx,
            displayed: Arc::default(),
        },
        Inbox {
            inner: rx,
            active: Arc::default(),
        },
    )
}
impl CommandSender {
    pub fn generation(&self) -> u64 {
        self.displayed.load(Ordering::SeqCst)
    }
    pub fn send(&self, command: Command) -> Result<(), mpsc::SendError<()>> {
        self.inner
            .send((self.generation(), command))
            .map_err(|_| mpsc::SendError(()))
    }
}
impl Inbox {
    pub fn generation(&self) -> u64 {
        self.active.load(Ordering::SeqCst)
    }
    pub fn advance(&self) {
        self.active.fetch_add(1, Ordering::SeqCst);
    }
    pub fn recv(&self) -> Result<Command, mpsc::RecvError> {
        loop {
            let (generation, cmd) = self.inner.recv()?;
            if generation == self.generation() {
                return Ok(cmd);
            }
        }
    }
    fn recv_timeout(&self, until: Duration) -> Result<Command, RecvTimeoutError> {
        let deadline = Instant::now() + until;
        loop {
            let (generation, cmd) = self
                .inner
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
            if generation == self.generation() {
                return Ok(cmd);
            }
        }
    }
}

pub const FEEDBACK: vmstudio_app::feedback::Feedback = vmstudio_app::feedback::Feedback(|| {
    let dir = crate::live::app_dir("LOCALAPPDATA").ok()?;
    checkpoints::disk_space(&dir).ok()
});

#[derive(Clone, Copy)]
pub enum Notice {
    JournalRead,
    JournalBackup,
    Unconfirmed,
    FixtureRead,
}

#[derive(Default)]
pub struct View {
    pub generation: u64,
    pub recovered: bool,
    pub show_settings: bool,
    pub other_roots: bool,
    pub images: Option<Vec<vmstudio_app::image_history::Entry>>,
    pub version: Option<String>,
    pub capabilities: Option<vmstudio_domain::backend::Capabilities>,
    pub usage: Option<vmstudio_backend_smolvm::UsageClient>,
    pub checkpoints: Vec<vmstudio_app::checkpoints::Row>,
    pub checkpoint_warning: Option<vmstudio_app::checkpoints::CheckpointError>,
    pub notice: Option<Notice>,
    pub failure: Option<Failure>,
    pub reset: bool,
    pub journal_unreadable: bool,
    pub live_host_removals: Vec<String>,
    pub rows: Vec<VmRow>,
    pub inventory: Option<Result<bool, ListError>>,
    pub error: Option<RequestError>,
    pub created: Option<(String, Result<(), RequestError>)>,
}

pub trait Driver: Backend {
    fn usage_client(&self) -> Option<vmstudio_backend_smolvm::UsageClient> {
        None
    }
    fn simulated(&self) -> bool {
        false
    }
    fn open_terminal(&self, vm: &str) -> std::io::Result<()>;
    fn interval(&self) -> Duration;
    fn take_diagnostics(&mut self) -> Diagnostics {
        Diagnostics::default()
    }
    fn advance(&mut self, record: &Record) -> Result<(), RequestError>;
}
impl Driver for Simulator {
    fn simulated(&self) -> bool {
        true
    }
    fn open_terminal(&self, _vm: &str) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn interval(&self) -> Duration {
        Duration::from_millis(450)
    }
    fn advance(&mut self, record: &Record) -> Result<(), RequestError> {
        self.complete(&record.intent.vm, true);
        Ok(())
    }
}

fn simulation_inventory() -> Result<Simulator, std::io::Error> {
    let mut sim = Simulator::default();
    if let Some(path) = std::env::var_os("VMSTUDIO_BENCH_FIXTURE") {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct FixtureRow {
            name: String,
            state: String,
            cpus: u32,
            memory_mib: u64,
        }
        let rows: Vec<FixtureRow> = serde_json::from_reader(std::fs::File::open(path)?)?;
        for row in rows {
            let state = match row.state.as_str() {
                "Running" => State::Running,
                "Stopped" => State::Stopped,
                "Unknown" => State::Unknown,
                _ => return Err(std::io::Error::other("unknown benchmark fixture state")),
            };
            sim.details.insert(
                row.name.clone(),
                MachineDetails {
                    storage: vmstudio_domain::DiskLimit::VersionDefault(
                        vmstudio_backend_smolvm::codec::DEFAULT_STORAGE_GIB,
                    ),
                    overlay: vmstudio_domain::DiskLimit::VersionDefault(
                        vmstudio_backend_smolvm::codec::DEFAULT_OVERLAY_GIB,
                    ),
                    parent: vmstudio_domain::Parent::Root,
                    resources: Some((row.cpus, row.memory_mib)),
                    created: false,
                    ..Default::default()
                },
            );
            sim.machines.insert(row.name, state);
        }
        return Ok(sim);
    }
    for (name, state) in [
        ("vmstudio-a", State::Stopped),
        ("vmstudio-b", State::Running),
        ("vmstudio-c", State::Unknown),
    ] {
        sim.machines.insert(name.into(), state);
        sim.details.insert(
            name.into(),
            MachineDetails {
                network: if state == State::Unknown {
                    NetworkSetting::Unknown
                } else {
                    NetworkSetting::Plain(false)
                },
                storage: vmstudio_domain::DiskLimit::VersionDefault(
                    vmstudio_backend_smolvm::codec::DEFAULT_STORAGE_GIB,
                ),
                overlay: vmstudio_domain::DiskLimit::VersionDefault(
                    vmstudio_backend_smolvm::codec::DEFAULT_OVERLAY_GIB,
                ),
                parent: vmstudio_domain::Parent::Root,
                resources: Some((1, 1024)),
                created: false,
                ..Default::default()
            },
        );
    }
    Ok(sim)
}

pub fn simulation(rx: Inbox, mut send: impl FnMut(View), log: &OperationLog) {
    log.emit(
        None,
        Event::Startup {
            version: env!("CARGO_PKG_VERSION"),
            smolvm_version: None,
            journal: "simulated",
        },
    );
    let Ok(mut sim) = simulation_inventory() else {
        send(View {
            notice: Some(Notice::FixtureRead),
            ..View::default()
        });
        return;
    };
    run(
        &mut sim,
        &mut MemoryJournal::default(),
        HostLimits {
            logical_cpus: 4,
            physical_memory_mib: 8192,
        },
        &rx,
        send,
        log,
    );
}

pub fn run(
    backend: &mut impl Driver,
    journal: &mut impl Journal,
    limits: HostLimits,
    rx: &Inbox,
    mut send: impl FnMut(View),
    log: &OperationLog,
) -> Option<std::path::PathBuf> {
    use vmstudio_app::session::{Hooks, Host, Session};
    let version = backend
        .journal_version()
        .unwrap_or(vmstudio_backend_smolvm::LEGACY_VERSION)
        .to_owned();
    let interval = backend.interval();
    let usage = backend.usage_client();
    let simulated = backend.simulated();
    let mut _simulation_lock = None;
    let mut capabilities = Some(backend.capabilities());
    let codec = backend.codec();
    let open_checkpoints = || {
        let (operations, lock) = checkpoints::open(simulated, codec);
        _simulation_lock = lock;
        operations
    };
    let host = Host {
        env: &checkpoints::environment(&version),
        feedback: FEEDBACK,
        hooks: Hooks {
            simulated,
            diagnostics: Driver::take_diagnostics,
            advance: Driver::advance,
            open_terminal: Driver::open_terminal,
        },
    };
    let Some(mut session) = Session::recover(backend, journal, limits, log, open_checkpoints, host)
    else {
        send(View {
            capabilities,
            error: Some(RequestError::JournalUnavailable),
            journal_unreadable: true,
            ..View::default()
        });
        return None;
    };
    if let Ok(dir) = crate::live::app_dir("LOCALAPPDATA") {
        session.history = vmstudio_app::image_history::History::open(if simulated {
            dir.join("simulation")
        } else {
            dir
        });
    }
    let mut deadline = Instant::now() + interval;
    loop {
        let images =
            std::mem::take(&mut session.history_changed).then(|| session.history.candidates());
        let state = session.snapshot();
        let busy = state.rows.iter().any(|r| r.processing.is_some());
        send(View {
            images,
            other_roots: !simulated
                && state.rows.is_empty()
                && matches!(state.inventory, Some(Ok(_)))
                && crate::live::other_roots(&version),
            version: Some(version.clone()),
            capabilities: capabilities.take(),
            usage: usage.clone(),
            checkpoints: state.checkpoints,
            checkpoint_warning: state.checkpoint_warning,
            rows: state.rows,
            inventory: state.inventory,
            failure: state.failure.cloned(),
            error: state.error,
            created: state.created,
            live_host_removals: state.live_host_removals,
            ..View::default()
        });
        let command = if busy {
            if Instant::now() >= deadline {
                Err(RecvTimeoutError::Timeout)
            } else {
                rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            }
        } else {
            let cmd = rx.recv().map_err(|_| RecvTimeoutError::Disconnected);
            deadline = Instant::now() + interval;
            cmd
        };
        match command {
            Ok(command) => {
                if let Some(path) = session.handle(command) {
                    return Some(path);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                session.sweep();
                deadline = Instant::now() + interval;
            }
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod generation_tests {
    use super::*;
    #[test]
    fn old_commands_stay_stale_after_a_round_trip_or_same_version_switch() {
        let (sender, inbox) = channel();
        assert!(sender.send(Command::ResetJournal).is_ok());
        inbox.advance();
        sender.displayed.store(inbox.generation(), Ordering::SeqCst);
        assert!(sender.send(Command::ResetJournal).is_ok());
        inbox.advance();
        sender.displayed.store(inbox.generation(), Ordering::SeqCst);
        assert!(sender.send(Command::Refresh).is_ok());
        assert!(matches!(inbox.recv().unwrap(), Command::Refresh));
    }
}
