use crate::{
    checkpoints::{
        operations::{self, Environment, Operations},
        Row,
    },
    controller::{Controller, RequestError, VmRow},
    feedback::{Failure, FailureKind, Feedback},
    operation_log::{Event, OperationLog},
};
use std::{collections::BTreeSet, path::PathBuf};
use vmstudio_domain::{
    backend::{Action, Backend},
    diagnostic::Diagnostics,
    validation::HostLimits,
    ListError, State,
};
use vmstudio_journal::{Journal, Record};

pub enum Command {
    Checkpoint(operations::Command),
    Terminal(String),
    ForgetImage(Option<String>),
    Refresh,
    Configure(std::path::PathBuf),
    ResetJournal,
    Release(String),
    Request(String, Action),
    ConfirmedDelete(String, BTreeSet<String>),
}

impl Command {
    pub fn request(vm: String, action: Action) -> Self {
        Self::Request(vm, action)
    }
}

pub struct Hooks<B> {
    pub simulated: bool,
    pub diagnostics: fn(&mut B) -> Diagnostics,
    pub advance: fn(&mut B, &Record) -> Result<(), RequestError>,
    pub open_terminal: fn(&B, &str) -> std::io::Result<()>,
}

pub struct Snapshot<'a> {
    pub rows: Vec<VmRow>,
    pub checkpoints: Vec<Row>,
    pub checkpoint_warning: Option<crate::checkpoints::CheckpointError>,
    pub inventory: Option<Result<bool, ListError>>,
    pub failure: Option<&'a Failure>,
    pub error: Option<RequestError>,
    pub created: Option<(String, Result<(), RequestError>)>,
    pub live_host_removals: Vec<String>,
}

pub struct Session<'a, B, J> {
    backend: &'a mut B,
    journal: &'a mut J,
    app: Controller,
    checkpoints: Operations,
    hooks: Hooks<B>,
    env: &'a Environment<'a>,
    feedback: Feedback,
    log: &'a OperationLog,
    failure: Option<Failure>,
    error: Option<RequestError>,
    created: Option<(String, Result<(), RequestError>)>,
    pending_create: Option<String>,
    live_host_removals: Vec<String>,
    pending_images: std::collections::BTreeMap<String, crate::image_history::Entry>,
    pub history: crate::image_history::History,
    pub history_changed: bool,
}

impl<'a, B: Backend, J: Journal> Session<'a, B, J> {
    pub fn recover(
        backend: &'a mut B,
        journal: &'a mut J,
        limits: HostLimits,
        log: &'a OperationLog,
        open_checkpoints: impl FnOnce() -> Operations,
        host: Host<'a, B>,
    ) -> Option<Self> {
        let mut app =
            Controller::recover_logged(backend, journal, true, limits, log.clone()).ok()?;
        app.refresh(backend, None);
        let failure = host
            .feedback
            .inventory(app.inventory(), (host.hooks.diagnostics)(backend));
        let mut checkpoints = open_checkpoints();
        checkpoints.recover_readers(journal);
        Some(Self {
            backend,
            journal,
            app,
            log,
            hooks: host.hooks,
            env: host.env,
            feedback: host.feedback,
            checkpoints,
            failure,
            error: None,
            created: None,
            pending_create: None,
            live_host_removals: Vec::new(),
            pending_images: Default::default(),
            history: Default::default(),
            history_changed: true,
        })
    }

    pub fn snapshot(&mut self) -> Snapshot<'_> {
        self.checkpoints.release_unused(&self.app);
        let (checkpoints, checkpoint_warning) = self.checkpoints.rows(self.journal);
        Snapshot {
            rows: self.app.rows(),
            checkpoints,
            checkpoint_warning,
            inventory: self.app.inventory(),
            failure: self.failure.as_ref(),
            error: self.error.take(),
            created: self.created.take(),
            live_host_removals: std::mem::take(&mut self.live_host_removals),
        }
    }

    pub fn handle(&mut self, command: Command) -> Option<PathBuf> {
        match command {
            Command::Checkpoint(command) => {
                let destination = match &command {
                    operations::Command::Restore(_, name) => Some(name.clone()),
                    _ => None,
                };
                let result = self.checkpoints.execute(
                    command,
                    &mut self.app,
                    self.backend,
                    self.journal,
                    self.env,
                );
                if let Some(name) = destination {
                    if result.is_ok() {
                        self.pending_create = Some(name);
                    } else {
                        self.created = Some((name, Err(RequestError::BackendUnavailable)));
                    }
                }
                self.failure = result
                    .err()
                    .map(|reason| self.feedback.message(FailureKind::Checkpoint(reason)));
            }
            Command::ForgetImage(image) => {
                self.history.forget(image.as_deref());
                self.history_changed = true;
            }
            Command::Terminal(vm) => {
                let result = attach(&mut self.app, self.backend, &vm, self.hooks.open_terminal);
                self.failure = result.as_ref().err().map(|why| {
                    self.feedback.message(FailureKind::Terminal {
                        state_changed: *why == "state_changed",
                    })
                });
                self.log.emit(
                    Some(&vm),
                    Event::Terminal {
                        result: result.err().unwrap_or("opened"),
                    },
                );
            }
            Command::Release(vm) => {
                self.error = self
                    .app
                    .release_uncertain(&vm, self.backend, self.journal)
                    .err();
                self.failure = self
                    .feedback
                    .snapshot((self.hooks.diagnostics)(self.backend));
                let result = match self.error {
                    None => "success",
                    Some(RequestError::Locked) => "refused",
                    _ => "failed",
                };
                self.log.emit(
                    Some(&vm),
                    Event::Manual {
                        action: "release",
                        confirmed: true,
                        result,
                    },
                );
            }
            Command::ResetJournal => {
                self.failure = None;
                self.log.emit(
                    None,
                    Event::Manual {
                        action: "reset_journal",
                        confirmed: true,
                        result: "refused",
                    },
                );
            }
            Command::Configure(path) => {
                self.failure = None;
                if !self.app.rows().iter().any(|row| row.processing.is_some())
                    && self.journal.records().is_ok_and(|r| r.is_empty())
                {
                    return Some(path);
                }
                self.error = Some(RequestError::Locked);
            }
            Command::Refresh => {
                self.app.refresh(self.backend, None);
                self.failure = self
                    .feedback
                    .inventory(self.app.inventory(), (self.hooks.diagnostics)(self.backend));
            }
            Command::Request(vm, action) => self.request(vm, action, BTreeSet::new()),
            Command::ConfirmedDelete(vm, ids) => self.request(vm, Action::ConfirmedDelete, ids),
        }
        None
    }

    fn request(&mut self, vm: String, mut action: Action, confirmed: BTreeSet<String>) {
        if action == Action::ConfirmedDelete {
            if let Err(reason) =
                self.checkpoints
                    .check_vm_delete(&vm, self.env.version, &confirmed, self.journal)
            {
                self.log.emit(
                    Some(&vm),
                    Event::Request {
                        operation: action.operation(),
                        result: "refused",
                    },
                );
                self.failure = Some(self.feedback.message(FailureKind::Delete(reason)));
                return;
            }
        }
        let mut entry = None;
        if let Action::Create {
            image, creation_id, ..
        } = &mut action
        {
            if let Some(id) = crate::image_history::creation_id() {
                *creation_id = self.backend.supports_creation_id().then(|| id.clone());
                entry = Some(crate::image_history::Entry {
                    id,
                    vm: vm.clone(),
                    version: self.env.version.into(),
                    image: image.as_deref().map(crate::image_history::canonical),
                    created_ms: (self.env.now_ms)(),
                    boot_ms: None,
                });
            }
        }
        let result = self.app.request(
            self.backend,
            self.journal,
            &vm,
            &action,
            (self.env.now_ms)(),
        );
        if result.is_ok() && action == Action::ConfirmedDelete && !confirmed.is_empty() {
            self.checkpoints.remember_vm_delete(&vm, confirmed);
        }
        let diagnostics = (self.hooks.diagnostics)(self.backend);
        self.failure = if action == Action::ConfirmedDelete
            && result == Err(RequestError::StateChanged)
            && self.app.display(&vm) == State::Running
        {
            Some(self.feedback.message(FailureKind::DeleteRunning))
        } else {
            self.feedback.operation(
                self.backend.codec(),
                &vm,
                action.operation(),
                &result,
                diagnostics,
            )
        };
        if matches!(action, Action::Create { .. }) {
            match result {
                Ok(()) => {
                    if let Some(entry) = entry {
                        self.pending_images.insert(vm.clone(), entry);
                    }
                    self.pending_create = Some(vm);
                }
                Err(e) => self.created = Some((vm, Err(e))),
            }
        } else {
            self.error = result.err();
        }
    }

    pub fn sweep(&mut self) {
        match self.journal.records() {
            Ok(records) => {
                for record in records {
                    self.observe(&record);
                }
            }
            Err(_) => {
                self.failure = Some(self.feedback.message(FailureKind::UnreadableJournal));
                self.created = self
                    .pending_create
                    .take()
                    .map(|vm| (vm, Err(RequestError::JournalUnavailable)));
                self.error = Some(RequestError::JournalUnavailable);
            }
        }
    }

    fn observe(&mut self, record: &Record) {
        let vm = &record.intent.vm;
        let elapsed = (self.env.now_ms)().saturating_sub(record.intent.created_ms);
        if elapsed >= operation_timeout_ms(&record.intent) {
            self.app.timed_out_after(self.backend, vm, elapsed);
        }
        let outcome = (self.hooks.advance)(self.backend, record);
        let mut exit_code = None;
        let observed =
            self.app
                .observe_with_exit_code(vm, self.backend, self.journal, &mut exit_code);
        let mut result = outcome.and(observed);
        if !self.app.locked(vm) {
            use vmstudio_domain::Operation;
            let succeeded = result.is_ok() && exit_code == Some(0);
            match record.intent.operation {
                Operation::Create => {
                    if let Some(entry) = self.pending_images.remove(vm) {
                        if succeeded
                            && matches!(self.app.display(vm), State::Stopped | State::Running)
                        {
                            self.history.created(entry);
                            self.history_changed = true;
                        }
                    }
                }
                Operation::SetNetwork
                    if succeeded
                        && self.app.display(vm) == State::Running
                        && self
                            .backend
                            .codec()
                            .destination_changes(vm, &record.intent.argv)
                            .is_some_and(|changes| changes.iter().any(|(_, remove)| *remove)) =>
                {
                    self.live_host_removals.push(vm.clone());
                }
                Operation::Start if succeeded && self.app.display(vm) == State::Running => {
                    if let Some(id) = self.app.creation_id(vm) {
                        self.history
                            .booted(self.env.version, vm, id, (self.env.now_ms)());
                        self.history_changed = true;
                    }
                }
                _ => {}
            }
            if let Err(why) = self.checkpoints.finish_vm_delete(
                vm,
                self.env.version,
                result.is_ok() && self.app.display(vm) == State::Absent,
                self.journal,
            ) {
                self.failure = Some(
                    self.feedback
                        .message(FailureKind::RemainingCheckpoints(why)),
                );
            }
            if let Err(why) = self
                .checkpoints
                .completed(vm, result.is_ok(), self.hooks.simulated)
            {
                self.failure = Some(self.feedback.message(FailureKind::SaveCheckpoint(why)));
            }
        }
        let finished_create = self.pending_create.as_deref() == Some(vm.as_str())
            && (result.is_err() || !self.app.locked(vm));
        if finished_create
            && result.is_ok()
            && !matches!(self.app.display(vm), State::Stopped | State::Running)
        {
            result = Err(RequestError::BackendUnavailable);
        }
        if let Some(new) = self.feedback.operation(
            self.backend.codec(),
            vm,
            record.intent.operation,
            &result,
            (self.hooks.diagnostics)(self.backend),
        ) {
            self.failure = Some(new);
        }
        if finished_create {
            self.created = self.pending_create.take().map(|name| (name, result));
        } else if let Err(e) = result {
            self.error = Some(e);
        }
    }
}

pub struct Host<'a, B> {
    pub hooks: Hooks<B>,
    pub env: &'a Environment<'a>,
    pub feedback: Feedback,
}

fn attach<B: Backend>(
    app: &mut Controller,
    backend: &mut B,
    vm: &str,
    open: fn(&B, &str) -> std::io::Result<()>,
) -> Result<(), &'static str> {
    if !backend.valid_name(vm) || app.locked(vm) {
        return Err("state_changed");
    }
    app.refresh(backend, None);
    if app.display(vm) != State::Running {
        return Err("state_changed");
    }
    open(backend, vm).map_err(|_| "failed")
}

fn operation_timeout_ms(intent: &vmstudio_journal::Intent) -> u64 {
    if intent.checkpoint_id.is_some() {
        180_000
    } else {
        30_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vmstudio_backend_sim::{MemoryJournal, Simulator};

    #[test]
    fn history_tracks_confirmed_create_and_boot_of_one_instance() {
        use vmstudio_domain::Operation;
        let vm = "vmstudio-history";
        let mut backend = Simulator::default();
        let mut journal = MemoryJournal::default();
        let log = OperationLog::default();
        let env = Environment {
            version: "1.35.4",
            now_ms: || 42,
            free_space: |_| Ok(u64::MAX),
        };
        let host = Host {
            env: &env,
            feedback: Feedback(|| None),
            hooks: Hooks {
                simulated: true,
                diagnostics: |_| Diagnostics::default(),
                advance: |_, _| Ok(()),
                open_terminal: |_, _| Ok(()),
            },
        };
        let mut session = Session::recover(
            &mut backend,
            &mut journal,
            HostLimits {
                logical_cpus: 2,
                physical_memory_mib: 4096,
            },
            &log,
            || Operations::new(None),
            host,
        )
        .unwrap();
        let create = |image: &str| Action::Create {
            creation_id: None,
            image: Some(image.into()),
            cpus: 1,
            memory_mib: 512,
            network: false,
            destinations: Vec::new(),
            disks: Default::default(),
        };
        session.handle(Command::request(vm.into(), create("alpine")));
        assert!(session.backend.complete(vm, false));
        session.sweep();
        assert!(session.history.candidates().is_empty());
        session.handle(Command::request(vm.into(), create("alpine")));
        assert!(session.backend.complete(vm, true));
        session.sweep();
        assert_eq!(session.history.candidates()[0].boot_ms, None);
        session.handle(Command::request(vm.into(), Action::Start));
        assert!(session.backend.complete(vm, true));
        session.sweep();
        let booted = session.history.candidates().pop().unwrap();
        assert_eq!(booted.boot_ms, Some(42));
        session.backend.external(vm, Operation::Delete);
        session.handle(Command::Refresh);
        session.handle(Command::request(vm.into(), create("debian")));
        assert!(session.backend.complete(vm, true));
        session.sweep();
        let rows = session.history.candidates();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], booted);
        assert_ne!(rows[1].id, booted.id);
        assert_eq!(rows[1].boot_ms, None);
        // Another process replaces the VM before its first start.
        session.backend.details.get_mut(vm).unwrap().creation_id = None;
        session.handle(Command::request(vm.into(), Action::Start));
        assert!(session.backend.complete(vm, true));
        session.sweep();
        assert_eq!(session.history.candidates(), rows);
        session.handle(Command::ForgetImage(booted.image));
        assert_eq!(session.history.candidates(), rows[1..]);
    }

    #[test]
    fn sweep_reconciles_start_after_timeout_and_session_restart() {
        let vm = "vmstudio-timeout";
        let mut sim = Simulator::default();
        sim.external(vm, vmstudio_domain::Operation::Create);
        let mut journal = MemoryJournal::default();
        let log = OperationLog::default();
        let mut env = Environment {
            version: "1.35.4",
            now_ms: || 10,
            free_space: |_| Ok(u64::MAX),
        };
        let limits = HostLimits {
            logical_cpus: 2,
            physical_memory_mib: 4096,
        };
        fn host<'a>(env: &'a Environment<'a>) -> Host<'a, Simulator> {
            Host {
                env,
                feedback: Feedback(|| None),
                hooks: Hooks {
                    simulated: true,
                    open_terminal: |_, _| Ok(()),
                    diagnostics: |_| Diagnostics::default(),
                    advance: |_, _| Ok(()),
                },
            }
        }
        {
            let mut session = Session::recover(
                &mut sim,
                &mut journal,
                limits,
                &log,
                || Operations::new(None),
                host(&env),
            )
            .unwrap();
            session.handle(Command::Request(vm.into(), Action::Start));
            assert_eq!(
                session.snapshot().rows[0].processing,
                Some(vmstudio_domain::Operation::Start)
            );
        }
        env.now_ms = || 30_010;
        let mut session = Session::recover(
            &mut sim,
            &mut journal,
            limits,
            &log,
            || Operations::new(None),
            host(&env),
        )
        .unwrap();
        session.sweep();
        let row = &session.snapshot().rows[0];
        assert!(row.timed_out);
        assert!(row.processing.is_some());
        assert!(session.backend.complete(vm, true));
        session.sweep();
        let row = &session.snapshot().rows[0];
        assert_eq!(row.state, State::Running);
        assert!(row.processing.is_none());
        assert!(session.journal.records().unwrap().is_empty());
    }

    #[test]
    fn stopped_after_display_does_not_open_terminal() {
        let mut sim = Simulator::default();
        let mut journal = MemoryJournal::default();
        let vm = "vmstudio-race";
        sim.machines.insert(vm.into(), State::Running);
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
        app.refresh(&mut sim, None);
        assert_eq!(app.display(vm), State::Running);
        sim.machines.insert(vm.into(), State::Stopped);
        assert_eq!(
            attach(&mut app, &mut sim, vm, |_, _| panic!(
                "stopped VM must not launch a terminal"
            )),
            Err("state_changed")
        );
        assert_eq!(app.display(vm), State::Stopped);
        assert!(journal.records().unwrap().is_empty());
    }
}
