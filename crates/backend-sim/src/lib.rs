use std::{cell::Cell, collections::BTreeMap, rc::Rc};
use vmstudio_domain::NetworkSetting;
use vmstudio_domain::{
    backend::{Action, Backend, ChildState, SpawnError},
    ChildIdentity, Inventory, ListError, Operation, State,
};
use vmstudio_journal::{Intent, Journal, Record};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    Intent,
    Spawn,
    Pid,
    ResumeMark,
    Resume,
}

/// Fault injection shared by both simulated durable resources. A simulated
/// crash unwinds the controller without rolling back completed writes.
#[derive(Clone, Default)]
pub struct Faults(Rc<Cell<Option<Boundary>>>);
impl Faults {
    pub fn arm(&self, at: Boundary) {
        self.0.set(Some(at));
    }
    fn reached(&self, at: Boundary) {
        if self.0.get() == Some(at) {
            self.0.set(None);
            std::panic::panic_any(at);
        }
    }
}

#[derive(Default)]
pub struct MemoryJournal {
    pub faults: Faults,
    pub unavailable: bool,
    records: BTreeMap<String, Record>,
}
#[derive(Debug)]
pub struct JournalError;
impl Journal for MemoryJournal {
    type Error = JournalError;
    fn records(&self) -> Result<Vec<Record>, Self::Error> {
        Ok(self.records.values().cloned().collect())
    }
    fn begin(&mut self, intent: Intent) -> Result<(), Self::Error> {
        if self.unavailable
            || !intent.valid(&vmstudio_backend_smolvm::codec::CODEC)
            || self.records.values().any(|r| r.intent.overlaps(&intent))
        {
            return Err(JournalError);
        }
        self.records.insert(
            intent.vm.clone(),
            Record {
                intent,
                child: None,
                resume_mark: false,
            },
        );
        self.faults.reached(Boundary::Intent);
        Ok(())
    }
    fn record_child(&mut self, vm: &str, child: ChildIdentity) -> Result<(), Self::Error> {
        if self.unavailable {
            return Err(JournalError);
        }
        self.records.get_mut(vm).ok_or(JournalError)?.child = Some(child);
        self.faults.reached(Boundary::Pid);
        Ok(())
    }
    fn mark_resume(&mut self, vm: &str) -> Result<(), Self::Error> {
        if self.unavailable {
            return Err(JournalError);
        }
        let record = self.records.get_mut(vm).ok_or(JournalError)?;
        if record.child.is_none() {
            return Err(JournalError);
        }
        record.resume_mark = true;
        self.faults.reached(Boundary::ResumeMark);
        Ok(())
    }
    fn clear(&mut self, vm: &str) -> Result<(), Self::Error> {
        if self.unavailable {
            return Err(JournalError);
        }
        self.records.remove(vm);
        Ok(())
    }
}

struct Child {
    id: ChildIdentity,
    vm: String,
    action: Action,
    state: ChildState,
}
#[derive(Default)]
pub struct Simulator {
    pub capability_override: Option<vmstudio_domain::backend::Capabilities>,
    pub machines: BTreeMap<String, State>,
    pub details: BTreeMap<String, vmstudio_domain::MachineDetails>,
    saved_disks: BTreeMap<String, (vmstudio_domain::DiskLimit, vmstudio_domain::DiskLimit)>,
    pub next_list_error: Option<ListError>,
    pub next_spawn_error: Option<SpawnError<ProcessError>>,
    pub faults: Faults,
    calls: BTreeMap<String, u32>,
    children: BTreeMap<u32, Child>,
    completed: BTreeMap<u32, (ChildIdentity, i32)>,
    last_pid: u32,
}
impl Simulator {
    pub fn calls(&self, vm: &str) -> u32 {
        self.calls.get(vm).copied().unwrap_or(0)
    }
    pub fn external(&mut self, vm: &str, op: Operation) {
        let old = self.machines.get(vm).copied().unwrap_or(State::Absent);
        let new = match (op, old) {
            (Operation::Create, State::Absent)
            | (Operation::Stop, State::Running | State::Frozen) => State::Stopped,
            (Operation::Start, State::Stopped) => State::Running,
            (Operation::Delete, State::Running | State::Stopped) => State::Absent,
            _ => return,
        };
        if new == State::Absent {
            self.machines.remove(vm);
            self.details.remove(vm);
        } else {
            self.machines.insert(vm.into(), new);
            let details = self.details.entry(vm.into()).or_insert_with(root_details);
            details.created = op == Operation::Create;
            details.branchable = false;
        }
    }
    pub fn complete(&mut self, vm: &str, success: bool) -> bool {
        let Some(pid) = self
            .children
            .values()
            .find(|c| c.vm == vm && c.state == ChildState::Running)
            .map(|c| c.id.pid)
        else {
            return false;
        };
        let child = self.children.remove(&pid).unwrap();
        self.completed
            .insert(pid, (child.id, if success { 0 } else { 1 }));
        if success {
            self.external(vm, child.action.operation());
            match &child.action {
                Action::Checkpoint(file) => {
                    if let Some(d) = self.details.get(vm) {
                        self.saved_disks
                            .insert(file.id().to_owned(), (d.storage, d.overlay));
                    }
                }
                Action::CreateFrom(file) => {
                    let details = self.details.entry(vm.into()).or_insert_with(root_details);
                    (details.storage, details.overlay) =
                        self.saved_disks.get(file.id()).copied().unwrap_or_default();
                }
                _ => {}
            }
            if let Action::Branch { child } = &child.action {
                let mut details = self.details.get(vm).cloned().unwrap_or_else(root_details);
                details.parent = vmstudio_domain::Parent::Machine(vm.into());
                details.branchable = false;
                self.machines.insert(vm.into(), State::Frozen);
                self.details.entry(vm.into()).or_default().branchable = false;
                self.machines.insert(child.clone(), State::Running);
                self.details.insert(child.clone(), details);
            } else if child.action == Action::Start {
                self.details.entry(vm.into()).or_default().branchable = true;
            }
            if let Action::Create {
                creation_id,
                cpus,
                memory_mib,
                network,
                destinations,
                disks,
                image,
            } = child.action
            {
                let details = self.details.entry(vm.into()).or_default();
                details.creation_id = creation_id;
                details.image = image;
                details.resources = Some((cpus, memory_mib));
                details.network = if destinations.is_empty() {
                    NetworkSetting::Plain(network)
                } else {
                    details.network_rules.hosts = Some(destinations.iter().map(sim_host).collect());
                    details.network_rules.private_exceptions = Some(Vec::new());
                    NetworkSetting::Configured
                };
                if let Some(n) = disks.storage {
                    details.storage = vmstudio_domain::DiskLimit::Explicit(n);
                }
                if let Some(n) = disks.overlay {
                    details.overlay = vmstudio_domain::DiskLimit::Explicit(n);
                }
            } else if let Action::GrowDisks { before, after } = child.action {
                let details = self.details.entry(vm.into()).or_insert_with(root_details);
                if before.storage != after.storage {
                    details.storage = vmstudio_domain::DiskLimit::Explicit(after.storage);
                }
                if before.overlay != after.overlay {
                    details.overlay = vmstudio_domain::DiskLimit::Explicit(after.overlay);
                }
            } else if let Action::EditDestination { changes, .. } = child.action {
                if let Some(hosts) = self
                    .details
                    .get_mut(vm)
                    .and_then(|d| d.network_rules.hosts.as_mut())
                {
                    for change in changes {
                        let host = sim_host(&change.destination);
                        if change.remove {
                            hosts.retain(|h| h != &host);
                        } else {
                            hosts.push(host);
                        }
                    }
                }
            } else if let Action::SetNetwork(on) = child.action {
                self.details.entry(vm.into()).or_default().network = NetworkSetting::Plain(on);
            }
        }
        true
    }
    fn owned(&mut self, id: ChildIdentity) -> Option<&mut Child> {
        self.children.get_mut(&id.pid).filter(|c| c.id == id)
    }
}
fn sim_host(d: &vmstudio_domain::egress::Destination) -> String {
    match d.kind {
        vmstudio_domain::egress::HostMatch::Exact => format!("={}", d.host),
        vmstudio_domain::egress::HostMatch::WithSubdomains => d.host.clone(),
    }
}
fn root_details() -> vmstudio_domain::MachineDetails {
    vmstudio_domain::MachineDetails {
        storage: vmstudio_domain::DiskLimit::VersionDefault(
            vmstudio_backend_smolvm::codec::DEFAULT_STORAGE_GIB,
        ),
        overlay: vmstudio_domain::DiskLimit::VersionDefault(
            vmstudio_backend_smolvm::codec::DEFAULT_OVERLAY_GIB,
        ),
        parent: vmstudio_domain::Parent::Root,
        ..Default::default()
    }
}

impl Inventory for Simulator {
    fn list_details(
        &mut self,
    ) -> Result<BTreeMap<String, (State, vmstudio_domain::MachineDetails)>, ListError> {
        Ok(self
            .list()?
            .into_iter()
            .map(|(name, state)| {
                let details = self
                    .details
                    .get(&name)
                    .cloned()
                    .unwrap_or_else(root_details);
                (name, (state, details))
            })
            .collect())
    }
    fn list(&mut self) -> Result<BTreeMap<String, State>, ListError> {
        match self.next_list_error.take() {
            Some(err) => Err(err),
            None => Ok(self.machines.clone()),
        }
    }
}
#[derive(Debug)]
pub struct ProcessError;
impl Backend for Simulator {
    fn supports_creation_id(&mut self) -> bool {
        true
    }
    fn codec(&self) -> &'static dyn vmstudio_domain::backend::BackendCodec {
        &vmstudio_backend_smolvm::codec::CODEC
    }
    fn capabilities(&self) -> vmstudio_domain::backend::Capabilities {
        self.capability_override
            .unwrap_or(vmstudio_backend_smolvm::codec::CAPABILITIES)
    }
    fn mutation_argv(&self, vm: &str, action: &Action) -> Result<Vec<String>, Self::Error> {
        Ok(vmstudio_backend_smolvm::codec::mutation_args(action, vm))
    }

    type Error = ProcessError;
    fn network_status(&mut self, vm: &str) -> Result<(State, NetworkSetting), Self::Error> {
        let state = self.machines.get(vm).copied().ok_or(ProcessError)?;
        Ok((
            state,
            self.details.get(vm).map(|d| d.network).unwrap_or_default(),
        ))
    }
    fn exit_code(&mut self, id: ChildIdentity) -> Result<Option<i32>, Self::Error> {
        Ok(self
            .completed
            .remove(&id.pid)
            .and_then(|(owner, code)| (id == owner).then_some(code)))
    }
    fn spawn_suspended(
        &mut self,
        vm: &str,
        action: &Action,
    ) -> Result<ChildIdentity, SpawnError<Self::Error>> {
        if let Some(e) = self.next_spawn_error.take() {
            return Err(e);
        }
        self.last_pid += 1;
        let id = ChildIdentity {
            pid: self.last_pid,
            start_time: u64::from(self.last_pid),
            main_thread_id: self.last_pid,
        };
        self.children.insert(
            id.pid,
            Child {
                id,
                vm: vm.into(),
                action: action.clone(),
                state: ChildState::Suspended,
            },
        );
        self.faults.reached(Boundary::Spawn);
        Ok(id)
    }
    fn resume(&mut self, id: ChildIdentity) -> Result<(), Self::Error> {
        let child = self
            .owned(id)
            .filter(|c| c.state == ChildState::Suspended)
            .ok_or(ProcessError)?;
        child.state = ChildState::Running;
        let vm = child.vm.clone();
        *self.calls.entry(vm).or_default() += 1;
        self.faults.reached(Boundary::Resume);
        Ok(())
    }
    fn terminate_suspended(&mut self, id: ChildIdentity) -> Result<(), Self::Error> {
        self.owned(id)
            .filter(|c| c.state == ChildState::Suspended)
            .ok_or(ProcessError)?;
        self.children.remove(&id.pid);
        Ok(())
    }
    fn inspect(&mut self, vm: &str, id: Option<ChildIdentity>) -> ChildState {
        match id {
            Some(id) => self.owned(id).map(|c| c.state).unwrap_or(ChildState::Gone),
            None if self.children.values().any(|c| c.vm == vm) => ChildState::Uncertain,
            None => ChildState::Gone,
        }
    }
}
