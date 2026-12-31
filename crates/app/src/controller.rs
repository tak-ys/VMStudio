use crate::operation_log::{Event, OperationLog};
use std::collections::{BTreeMap, BTreeSet};
use vmstudio_domain::NetworkSetting;
mod operations;
use operations::{InFlight, Operations};
use vmstudio_domain::validation::HostLimits;
use vmstudio_domain::{
    backend::{Action, Backend, Capabilities, ChildState, SpawnError},
    ListError, Operation, State, UnknownReason,
};
use vmstudio_journal::{Intent, Journal};

type InventorySnapshot =
    Result<BTreeMap<String, (State, vmstudio_domain::MachineDetails)>, ListError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestError {
    Unsupported,
    Locked,
    StateChanged,
    JournalUnavailable,
    BackendUnavailable,
    InvalidInput,
    NetworkMismatch,
    DiskMismatch {
        storage: Option<bool>,
        overlay: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmRow {
    pub name: String,
    pub state: State,
    pub details: vmstudio_domain::MachineDetails,
    pub network_editable: bool,
    pub children: Vec<String>,
    pub lineage_complete: bool,
    pub processing: Option<Operation>,
    pub uncertain: bool,
    pub timed_out: bool,
    pub offered: &'static [Operation],
}

pub struct Controller {
    capabilities: Capabilities,
    log: OperationLog,
    operations: Operations,
    details: BTreeMap<String, vmstudio_domain::MachineDetails>,
    display: BTreeMap<String, State>,
    children: BTreeMap<String, Vec<String>>,
    lineage_complete: bool,
    inventory: Option<Result<bool, ListError>>,
    delete_enabled: bool,
    limits: HostLimits,
}

impl Controller {
    /// Recovery must succeed before exposing any operations.
    pub fn recover(
        backend: &mut impl Backend,
        journal: &mut impl Journal,
        delete_enabled: bool,
        limits: HostLimits,
    ) -> Result<Self, RequestError> {
        Self::recover_logged(
            backend,
            journal,
            delete_enabled,
            limits,
            OperationLog::default(),
        )
    }
    pub fn recover_logged(
        backend: &mut impl Backend,
        journal: &mut impl Journal,
        delete_enabled: bool,
        limits: HostLimits,
        log: OperationLog,
    ) -> Result<Self, RequestError> {
        let mut app = Self::new(delete_enabled, limits, backend.capabilities());
        app.log = log;

        for record in journal
            .records()
            .map_err(|_| RequestError::JournalUnavailable)?
        {
            let vm = &record.intent.vm;
            let status = backend.inspect(vm, record.child);
            app.operations.begin(
                vm,
                record.intent.operation,
                record.intent.branch_child.clone(),
            );
            let uncertain = (record.resume_mark && status == ChildState::Suspended)
                || status == ChildState::Uncertain
                || (record.child.is_none() && status != ChildState::Gone);
            let finished = match (status, record.child) {
                (ChildState::Gone, _) => true,
                (ChildState::Suspended, Some(id)) if !record.resume_mark => {
                    backend.terminate_suspended(id).is_ok()
                }
                _ => false,
            };
            let finished = finished
                && record.intent.branch_child.as_deref().is_none_or(|child| {
                    !record.resume_mark
                        || Self::branch_reconciled(&backend.list_details(), vm, child)
                });
            if uncertain
                || (!finished && status == ChildState::Gone && record.intent.branch_child.is_some())
            {
                app.mark_uncertain(vm);
            }
            let branch = match status {
                ChildState::Gone => "gone",
                ChildState::Suspended if finished => "terminated_suspended",
                ChildState::Running if record.child.is_some() => "wait_running",
                _ => "locked",
            };
            app.log.emit(Some(vm), Event::Recovery { branch });
            // The next session sweep compares the observed capacities with the recorded
            // targets, even when the child exited while VMStudio was closed.
            let needs_disk_check = record.intent.operation == Operation::GrowDisks
                && record.resume_mark
                && record.child.is_some()
                && status == ChildState::Gone;
            if finished && !needs_disk_check {
                if record.child.is_some() {
                    app.log_exit(vm, None);
                }
                if journal.clear(vm).is_ok() {
                    app.operations.finish(vm);
                }
            }
        }
        Ok(app)
    }

    fn new(delete_enabled: bool, limits: HostLimits, capabilities: Capabilities) -> Self {
        Self {
            capabilities,
            log: OperationLog::default(),
            operations: Operations::default(),
            display: Default::default(),
            details: Default::default(),
            children: Default::default(),
            lineage_complete: false,
            inventory: None,
            delete_enabled,
            limits,
        }
    }
    /// Inventory-only snapshots expose no actions before durable recovery.
    pub fn read_only_rows(backend: &mut impl Backend, limits: HostLimits) -> Vec<VmRow> {
        Self::read_only_rows_logged(backend, limits, OperationLog::default())
    }
    pub fn read_only_rows_logged(
        backend: &mut impl Backend,
        limits: HostLimits,
        log: OperationLog,
    ) -> Vec<VmRow> {
        let mut view = Self::new(false, limits, backend.capabilities());
        view.log = log;
        view.refresh(backend, None);
        let mut rows = view.rows();
        for row in &mut rows {
            row.offered = &[];
            row.network_editable = false;
        }
        rows
    }
    pub fn locked(&self, vm: &str) -> bool {
        self.operations.get(vm).is_some()
    }
    pub fn inventory(&self) -> Option<Result<bool, ListError>> {
        self.inventory
    }
    pub fn display(&self, vm: &str) -> State {
        self.display.get(vm).copied().unwrap_or_else(|| {
            if matches!(self.inventory, Some(Ok(_))) && !self.locked(vm) {
                State::Absent
            } else {
                State::Unknown
            }
        })
    }
    pub fn offered(&self, vm: &str) -> &'static [Operation] {
        let state = self.display(vm);
        if self.capabilities.branch && matches!(state, State::Stopped | State::Frozen) {
            if !self.lineage_complete || self.children.contains_key(vm) || self.locked(vm) {
                return &[];
            }
            if state == State::Frozen {
                return &[Operation::Stop];
            }
        }
        state.offered(self.locked(vm), self.delete_enabled)
    }
    // Basic lifecycle actions are independent of checkpoint catalog availability.
    fn permits(&self, vm: &str, action: &Action) -> bool {
        if matches!(action, Action::Checkpoint(_)) {
            self.display(vm) == State::Running && !self.locked(vm)
        } else {
            self.offered(vm).contains(&action.operation())
        }
    }

    pub fn rows(&self) -> Vec<VmRow> {
        let names: BTreeSet<_> = self
            .display
            .keys()
            .chain(self.operations.iter().map(|(name, _)| name))
            .collect();
        names
            .into_iter()
            .filter(|vm| self.display(vm) != State::Absent || self.locked(vm))
            .map(|vm| {
                let flight = self.operations.get(vm);
                VmRow {
                    name: vm.clone(),
                    state: self.display(vm),
                    details: self.details.get(vm).cloned().unwrap_or_default(),
                    network_editable: self.capabilities.network_change
                        && self
                            .details
                            .get(vm)
                            .and_then(|d| d.network.switch_value())
                            .is_some()
                        && self.display(vm) == State::Stopped
                        && !self.locked(vm),
                    children: self.children.get(vm).cloned().unwrap_or_default(),
                    lineage_complete: self.lineage_complete,
                    processing: flight.map(InFlight::operation),
                    uncertain: flight.is_some_and(InFlight::uncertain),
                    timed_out: flight.is_some_and(InFlight::timed_out),
                    offered: self.offered(vm),
                }
            })
            .collect()
    }

    pub fn refresh(&mut self, backend: &mut impl Backend, vm: Option<&str>) {
        self.apply_inventory(backend.list_details(), vm);
    }

    fn apply_inventory(&mut self, mut rows: InventorySnapshot, vm: Option<&str>) {
        self.children.clear();
        self.lineage_complete = rows.is_ok();
        if let Ok(rows) = &mut rows {
            for (name, (state, details)) in rows {
                if !self.capabilities.branch {
                    if *state == State::Frozen {
                        *state = State::Unknown;
                    }
                    details.parent = vmstudio_domain::Parent::Unknown;
                    details.branchable = false;
                    continue;
                }
                match &details.parent {
                    vmstudio_domain::Parent::Unknown => self.lineage_complete = false,
                    vmstudio_domain::Parent::Machine(parent) => self
                        .children
                        .entry(parent.clone())
                        .or_default()
                        .push(name.clone()),
                    vmstudio_domain::Parent::Root => {}
                }
            }
        }
        if let Err(e) = &rows {
            self.log.emit(
                None,
                Event::ListFailure {
                    kind: match e {
                        ListError::MissingCli => "missing_cli",
                        ListError::NonzeroExit => "nonzero_exit",
                        ListError::BadJson => "bad_json",
                    },
                },
            );
        }
        if let Some(vm) = vm {
            let (state, details) = match rows {
                Ok(rows) => rows
                    .get(vm)
                    .cloned()
                    .unwrap_or((State::Absent, Default::default())),
                Err(_) => (
                    State::Unknown,
                    vmstudio_domain::MachineDetails {
                        network: NetworkSetting::Unknown,
                        storage: vmstudio_domain::DiskLimit::Unknown,
                        overlay: vmstudio_domain::DiskLimit::Unknown,
                        unknown_reason: Some(UnknownReason::ListFailed),
                        ..self.details.get(vm).cloned().unwrap_or_default()
                    },
                ),
            };
            self.display.insert(vm.into(), state);
            self.details.insert(vm.into(), details);
        } else {
            self.inventory = Some(rows.as_ref().map(|rows| rows.is_empty()).map_err(|e| *e));
            match rows {
                Ok(rows) => {
                    self.display.clear();
                    self.details.clear();
                    for (name, (state, details)) in rows {
                        self.details.insert(name.clone(), details);
                        self.display.insert(name, state);
                    }
                }
                Err(_) => self.display.retain(|name, state| {
                    if *state == State::Absent {
                        return false;
                    }
                    let details = self.details.entry(name.clone()).or_default();
                    details.unknown_reason = Some(UnknownReason::ListFailed);
                    details.network = NetworkSetting::Unknown;
                    details.storage = vmstudio_domain::DiskLimit::Unknown;
                    details.overlay = vmstudio_domain::DiskLimit::Unknown;
                    *state = State::Unknown;
                    true
                }),
            }
        }
        for (name, op) in self.operations.iter() {
            if op.uncertain() {
                self.display.insert(name.clone(), State::Unknown);
            }
        }
    }

    pub fn request(
        &mut self,
        backend: &mut impl Backend,
        journal: &mut impl Journal,
        vm: &str,
        action: &Action,
        now_ms: u64,
    ) -> Result<(), RequestError> {
        let result = self.issue(backend, journal, vm, action, now_ms);
        self.log.emit(
            Some(vm),
            Event::Request {
                operation: action.operation(),
                result: match &result {
                    Ok(true) => "issued",
                    Ok(false) => "already_set",
                    Err(RequestError::DiskMismatch { .. }) => "disk_mismatch",
                    Err(RequestError::NetworkMismatch) => "network_mismatch",
                    Err(RequestError::Unsupported) => "unsupported",
                    Err(RequestError::Locked) => "locked",
                    Err(RequestError::StateChanged) => "state_changed",
                    Err(RequestError::JournalUnavailable) => "journal_unavailable",
                    Err(RequestError::BackendUnavailable) => "backend_unavailable",
                    Err(RequestError::InvalidInput) => "invalid_input",
                },
            },
        );
        result.map(|_| ())
    }
    fn validate_action(&self, valid_name: bool, action: &Action) -> Result<(), RequestError> {
        let supported = match action {
            Action::Checkpoint(_) | Action::CreateFrom(_) => self.capabilities.checkpoint,
            Action::Branch { .. } => self.capabilities.branch,
            Action::Create { disks, .. } if disks.storage.is_some() || disks.overlay.is_some() => {
                self.capabilities.disk_sizes.is_some()
            }
            Action::GrowDisks { .. } => self.capabilities.disk_sizes.is_some(),
            Action::SetNetwork(_) | Action::EditDestination { .. } => {
                self.capabilities.network_change
            }
            _ => true,
        };
        if !supported {
            return Err(RequestError::Unsupported);
        }
        if !valid_name {
            return Err(RequestError::InvalidInput);
        }
        if let Action::Create {
            image,
            cpus,
            memory_mib,
            disks,
            network,
            destinations,
            ..
        } = action
        {
            if (!destinations.is_empty() && !self.capabilities.network_change)
                || !vmstudio_domain::egress::valid_destinations(destinations, *network)
                || image.as_deref().is_some_and(|reference| {
                    !vmstudio_domain::image::valid_registry_image(reference)
                })
                || [disks.storage, disks.overlay]
                    .into_iter()
                    .flatten()
                    .any(|n| !(1..=vmstudio_domain::storage::MAX_GIB).contains(&n))
                || self.limits.validate(*cpus, *memory_mib).is_err()
            {
                return Err(RequestError::InvalidInput);
            }
        }
        Ok(())
    }

    fn issue(
        &mut self,
        backend: &mut impl Backend,
        journal: &mut impl Journal,
        vm: &str,
        action: &Action,
        now_ms: u64,
    ) -> Result<bool, RequestError> {
        self.validate_action(backend.valid_name(vm), action)?;
        if self.locked(vm) {
            return Err(RequestError::Locked);
        }
        if let Action::Branch { child } = action {
            if !backend.valid_name(child) || vm == child {
                return Err(RequestError::InvalidInput);
            }
            let permits_branch = |s: &Self| {
                s.display(vm) == State::Running
                    && s.details.get(vm).is_some_and(|d| d.branchable)
                    && !s.locked(child)
                    && s.display(child) == State::Absent
            };
            if !permits_branch(self) {
                return Err(RequestError::StateChanged);
            }
            self.refresh(backend, None);
            if !permits_branch(self) {
                return Err(RequestError::StateChanged);
            }
        } else if let Action::GrowDisks { before, after } = action {
            if after.growth_from(*before).is_none() {
                return Err(RequestError::InvalidInput);
            }
            let unchanged = |app: &Self| {
                app.display(vm) == State::Stopped
                    && app
                        .details
                        .get(vm)
                        .and_then(vmstudio_domain::storage::DiskSizes::observed)
                        == Some(*before)
            };
            if !unchanged(self) {
                return Err(RequestError::StateChanged);
            }
            self.refresh(backend, Some(vm));
            if !unchanged(self) {
                return Err(RequestError::StateChanged);
            }
        } else if let Action::EditDestination {
            state,
            before,
            changes,
        } = action
        {
            if !matches!(state, State::Running | State::Stopped)
                || !vmstudio_domain::egress::permitted_changes(before, changes)
            {
                return Err(RequestError::InvalidInput);
            }
            let unchanged = |controller: &Self| {
                controller.display(vm) == *state
                    && controller.details.get(vm).is_some_and(|d| {
                        d.network == NetworkSetting::Configured && &d.network_rules == before
                    })
            };
            if !unchanged(self) {
                return Err(RequestError::StateChanged);
            }
            self.refresh(backend, Some(vm));
            if !unchanged(self) {
                return Err(RequestError::StateChanged);
            }
        } else if let Action::SetNetwork(target) = action {
            if self.display(vm) != State::Stopped
                || self
                    .details
                    .get(vm)
                    .and_then(|d| d.network.switch_value())
                    .is_none()
            {
                return Err(RequestError::StateChanged);
            }
            let actual = self.refresh_network(backend, vm)?;
            if self.display(vm) != State::Stopped {
                return Err(RequestError::StateChanged);
            }
            if actual == *target {
                return Ok(false);
            }
        } else {
            if !self.permits(vm, action) {
                return Err(RequestError::StateChanged);
            }
            self.refresh(backend, Some(vm));
            if !self.permits(vm, action) {
                return Err(RequestError::StateChanged);
            }
        }
        let branch_child = match action {
            Action::Branch { child } => Some(child.clone()),
            _ => None,
        };
        let intent = Intent {
            version: backend.journal_version().map(str::to_owned),
            branch_child: branch_child.clone(),
            checkpoint_id: match action {
                Action::CreateFrom(f) | Action::Checkpoint(f) => Some(f.id().to_owned()),
                _ => None,
            },
            vm: vm.into(),
            operation: action.operation(),
            argv: backend
                .mutation_argv(vm, action)
                .map_err(|_| RequestError::BackendUnavailable)?,
            created_ms: now_ms,
        };
        journal
            .begin(intent)
            .map_err(|_| RequestError::JournalUnavailable)?;
        self.operations.begin(vm, action.operation(), branch_child);
        let child = match backend.spawn_suspended(vm, action) {
            Ok(id) => id,
            Err(error) => {
                self.log
                    .emit(Some(vm), Event::ChildFailure { stage: "spawn" });
                if matches!(error, SpawnError::NoChild(_)) {
                    self.cleanup(vm, journal)?;
                } else {
                    self.mark_uncertain(vm);
                }

                return Err(RequestError::BackendUnavailable);
            }
        };
        self.operations.started(vm);
        self.log
            .emit(Some(vm), Event::ChildStart { pid: child.pid });
        if journal
            .record_child(vm, child)
            .and_then(|()| journal.mark_resume(vm))
            .is_err()
        {
            if backend.terminate_suspended(child).is_ok() {
                self.log_exit(vm, None);
                self.cleanup(vm, journal)?;
            }
            return Err(RequestError::JournalUnavailable);
        }
        if backend.resume(child).is_err() {
            self.log
                .emit(Some(vm), Event::ChildFailure { stage: "resume" });
            if backend.inspect(vm, Some(child)) == ChildState::Suspended
                && backend.terminate_suspended(child).is_ok()
            {
                self.log_exit(vm, None);
                self.cleanup(vm, journal)?;
            }
            return Err(RequestError::BackendUnavailable);
        }
        Ok(true)
    }

    fn refresh_network(
        &mut self,
        backend: &mut impl Backend,
        vm: &str,
    ) -> Result<bool, RequestError> {
        let (state, network) = backend
            .network_status(vm)
            .unwrap_or((State::Unknown, NetworkSetting::Unknown));
        let old_state = self.display.insert(vm.into(), state);
        let details = self.details.entry(vm.into()).or_default();
        if old_state != Some(state) {
            details.created = false;
        }
        details.network = if matches!(state, State::Running | State::Stopped) {
            network
        } else {
            NetworkSetting::Unknown
        };
        details
            .network
            .switch_value()
            .ok_or(RequestError::BackendUnavailable)
    }

    fn mark_uncertain(&mut self, vm: &str) {
        self.operations.mark_uncertain(vm);
        self.mark_display_unknown(vm);
    }

    /// A successful whole inventory proves absence, or attributes the child to this source.
    fn branch_reconciled(snapshot: &InventorySnapshot, source: &str, child: &str) -> bool {
        let Ok(rows) = snapshot else {
            return false;
        };
        let source_known = rows
            .get(source)
            .is_none_or(|(state, _)| *state != State::Unknown);
        source_known && rows.get(child).is_none_or(|(state, details)| *state != State::Unknown &&
            matches!(&details.parent, vmstudio_domain::Parent::Machine(parent) if parent == source))
    }
    fn log_exit(&mut self, vm: &str, code: Option<i32>) {
        if let Some(event) = self.operations.record_exit(vm, code) {
            self.log.emit(Some(vm), event);
        }
    }
    fn cleanup(&mut self, vm: &str, journal: &mut impl Journal) -> Result<(), RequestError> {
        journal
            .clear(vm)
            .map_err(|_| RequestError::JournalUnavailable)?;
        self.operations.finish(vm);
        Ok(())
    }
    /// Called only after explicit user confirmation. Never terminates a process.
    pub fn release_uncertain(
        &mut self,
        vm: &str,
        backend: &mut impl Backend,
        journal: &mut impl Journal,
    ) -> Result<(), RequestError> {
        if !self.operations.get(vm).is_some_and(InFlight::uncertain) {
            return Err(RequestError::Locked);
        }
        let record = journal
            .records()
            .map_err(|_| RequestError::JournalUnavailable)?
            .into_iter()
            .find(|r| r.intent.names().any(|name| name == vm))
            .ok_or(RequestError::Locked)?;
        let vm = record.intent.vm.as_str();
        if let Some(child) = &record.intent.branch_child {
            if !Self::branch_reconciled(&backend.list_details(), vm, child) {
                return Err(RequestError::Locked);
            }
        }
        let state = backend.inspect(vm, record.child);
        if state == ChildState::Running
            || (record.child.is_some() && state == ChildState::Uncertain)
        {
            return Err(RequestError::Locked);
        }
        self.cleanup(vm, journal)?;
        self.refresh(
            backend,
            if record.intent.branch_child.is_some() {
                None
            } else {
                Some(vm)
            },
        );
        Ok(())
    }
    fn mark_display_unknown(&mut self, vm: &str) {
        self.display.insert(vm.into(), State::Unknown);
        if let Some(child) = self.operations.branch_child(vm) {
            self.display.insert(child.to_owned(), State::Unknown);
        }
    }
    pub fn timeout(&mut self, vm: &str) {
        if self.locked(vm) {
            self.mark_display_unknown(vm);
        }
    }
    pub fn timed_out_after(&mut self, backend: &mut impl Backend, vm: &str, elapsed_ms: u64) {
        self.timeout(vm);
        if self.operations.mark_timeout(vm) {
            if let Some(child) = self.operations.branch_child(vm) {
                let snapshot = backend.list_details();
                let reconciled = Self::branch_reconciled(&snapshot, vm, child);
                self.apply_inventory(snapshot, None);
                if !reconciled {
                    self.mark_uncertain(vm);
                }
                self.timeout(vm);
            }
            self.log.emit(Some(vm), Event::Timeout { elapsed_ms });
        }
    }
    pub fn observe_exit(
        &mut self,
        vm: &str,
        backend: &mut impl Backend,
        journal: &mut impl Journal,
    ) -> Result<(), RequestError> {
        self.observe_with_exit_code(vm, backend, journal, &mut None)
    }

    pub(crate) fn creation_id(&self, vm: &str) -> Option<&str> {
        self.details.get(vm)?.creation_id.as_deref()
    }

    pub(crate) fn observe_with_exit_code(
        &mut self,
        vm: &str,
        backend: &mut impl Backend,
        journal: &mut impl Journal,
        exit_code: &mut Option<i32>,
    ) -> Result<(), RequestError> {
        let record = journal
            .records()
            .map_err(|_| RequestError::JournalUnavailable)?
            .into_iter()
            .find(|r| r.intent.vm == vm);
        if let Some(record) = record {
            if let Some(id) = record
                .child
                .filter(|_| backend.inspect(vm, record.child) == ChildState::Gone)
            {
                let exit = backend.exit_code(id);
                let code = exit.as_ref().ok().copied().flatten();
                *exit_code = code;
                self.log_exit(vm, code);
                if let Some(child) = &record.intent.branch_child {
                    let snapshot = backend.list_details();
                    if !Self::branch_reconciled(&snapshot, vm, child) {
                        self.apply_inventory(snapshot, None);
                        self.mark_uncertain(vm);
                        return Err(RequestError::StateChanged);
                    }
                    self.cleanup(vm, journal)?;
                    self.apply_inventory(snapshot, None);
                    if exit.is_err() || code.is_some_and(|code| code != 0) {
                        return Err(RequestError::BackendUnavailable);
                    }
                    if self.display(vm) != State::Frozen || self.display(child) != State::Running {
                        return Err(RequestError::StateChanged);
                    }
                    return Ok(());
                }
                self.cleanup(vm, journal)?;
                if record.intent.operation == Operation::GrowDisks {
                    self.refresh(backend, Some(vm));
                    let expected = backend
                        .codec()
                        .disk_targets(vm, &record.intent.argv)
                        .ok_or(RequestError::BackendUnavailable)?;
                    let actual = self
                        .details
                        .get(vm)
                        .and_then(vmstudio_domain::storage::DiskSizes::observed)
                        .filter(|_| self.display(vm) != State::Unknown)
                        .ok_or(RequestError::BackendUnavailable)?;
                    let storage = expected.storage.map(|n| n == actual.storage);
                    let overlay = expected.overlay.map(|n| n == actual.overlay);
                    if storage == Some(false) || overlay == Some(false) {
                        return Err(RequestError::DiskMismatch { storage, overlay });
                    }
                } else if record.intent.operation == Operation::SetNetwork {
                    if let Some(changes) =
                        backend.codec().destination_changes(vm, &record.intent.argv)
                    {
                        self.refresh(backend, Some(vm));
                        let matches = self
                            .details
                            .get(vm)
                            .filter(|d| d.network == NetworkSetting::Configured)
                            .and_then(|d| d.network_rules.hosts.as_ref())
                            .is_some_and(|hosts| {
                                changes.iter().all(|(host, remove)| {
                                    if *remove {
                                        !hosts.iter().any(|h| {
                                            h.trim_start_matches('=').eq_ignore_ascii_case(host)
                                        })
                                    } else {
                                        hosts.iter().any(|h| h.eq_ignore_ascii_case(host))
                                    }
                                })
                            });
                        if !matches {
                            return Err(RequestError::NetworkMismatch);
                        }
                    } else {
                        let actual = self.refresh_network(backend, vm)?;
                        let expected = backend
                            .codec()
                            .network_target(vm, &record.intent.argv)
                            .ok_or(RequestError::BackendUnavailable)?;
                        if actual != expected {
                            return Err(RequestError::NetworkMismatch);
                        }
                    }
                } else {
                    self.refresh(backend, Some(vm));
                }
                if exit.is_err()
                    || code.is_some_and(|code| code != 0)
                    || (matches!(
                        record.intent.operation,
                        Operation::Checkpoint | Operation::Delete
                    ) && code != Some(0))
                {
                    return Err(RequestError::BackendUnavailable);
                }
                if record.intent.operation == Operation::Delete && self.display(vm) != State::Absent
                {
                    return Err(RequestError::StateChanged);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
