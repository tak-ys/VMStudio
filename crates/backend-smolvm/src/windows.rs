use super::cli::{Cli, Invocation};
use super::{parse_inventory, Diagnostics, Machine};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    time::Duration,
};
use vmstudio_domain::NetworkSetting;
use vmstudio_domain::{
    backend::{Action, Backend, ChildState, SpawnError},
    ChildIdentity, Inventory, ListError, State,
};
use vmstudio_proc_win::Process;

pub struct Smolvm {
    creation_labels: Option<bool>,
    cli: Cli,
    version: String,
    terminals: std::cell::RefCell<Vec<std::process::Child>>,
    children: BTreeMap<u32, Process>,
    diagnostics: Diagnostics,
}
#[derive(Clone)]
pub struct UsageClient(Cli);
impl UsageClient {
    pub fn denied_events(
        &self,
        vm: &str,
        active: impl Fn() -> bool,
    ) -> Result<Vec<super::events::Event>, super::events::ReadError> {
        use super::events::{parse, ReadError};
        let cmd = self
            .0
            .command(Invocation::EgressEvents(vm))
            .map_err(|_| ReadError::Process)?;
        let (code, out) = Process::query_command_while(cmd, Duration::from_secs(5), active)
            .map_err(|e| {
                if e.kind() == io::ErrorKind::TimedOut {
                    ReadError::Timeout
                } else {
                    ReadError::Process
                }
            })?;
        parse(code, out.truncated, &out.stdout)
    }

    pub fn sample(&self, vm: &str, active: impl Fn() -> bool) -> io::Result<super::Usage> {
        let cmd = self.0.command(Invocation::Stats(vm))?;
        let (code, out) = Process::query_command_while(cmd, Duration::from_secs(5), active)?;
        if code == 0 && !out.truncated {
            if let Some(value) = super::Usage::parse(&out.stdout, vm) {
                return Ok(value);
            }
        }
        Err(io::ErrorKind::InvalidData.into())
    }
}
impl Smolvm {
    pub fn version(&self) -> &str {
        &self.version
    }
    pub fn terminal_open(&self) -> bool {
        let mut terminals = self.terminals.borrow_mut();
        terminals.retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_))));
        !terminals.is_empty()
    }
    pub fn usage_client(&self) -> UsageClient {
        UsageClient(self.cli.clone())
    }
    pub fn open(exe: &Path) -> io::Result<Self> {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let app_dir = super::cli::app_directory(local)?;
        let (code, out) =
            Process::query_command(Cli::version_probe(exe, &app_dir)?, Duration::from_secs(10))?;
        if code != 0 {
            return Err(io::Error::other("smolvm version probe failed"));
        }
        if out.truncated {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let version = super::reported_version(&out.stdout).ok_or(io::ErrorKind::InvalidData)?;
        let cli = Cli::for_version(exe, &app_dir, version)?;
        Ok(Self {
            cli,
            creation_labels: None,
            version: version.to_owned(),
            terminals: Default::default(),
            children: BTreeMap::new(),
            diagnostics: Diagnostics::default(),
        })
    }
    /// Register this once per recovered running record, then call observe_exit on notification.
    pub fn watch_exit(
        &self,
        id: ChildIdentity,
    ) -> io::Result<std::sync::mpsc::Receiver<io::Result<()>>> {
        self.cli.watch_exit(id)
    }
    /// Caller checks the VM lock and refreshes its state immediately before attaching.
    pub fn open_terminal(&self, vm: &str) -> io::Result<()> {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x10;
        self.terminal_open();
        let child = self
            .cli
            .command(Invocation::Terminal(vm))?
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()?;
        self.terminals.borrow_mut().push(child);
        Ok(())
    }
    pub fn take_diagnostics(&mut self) -> Diagnostics {
        std::mem::take(&mut self.diagnostics)
    }
    pub fn machines(&mut self) -> Result<BTreeMap<String, Machine>, ListError> {
        let (code, out) = self
            .cli
            .command(Invocation::Inventory)
            .and_then(|cmd| Process::query_command(cmd, Duration::from_secs(10)))
            .map_err(|e| {
                self.diagnostics.inventory = Some(crate::diagnostic(None, &[]));
                if e.kind() == io::ErrorKind::NotFound {
                    ListError::MissingCli
                } else {
                    ListError::NonzeroExit
                }
            })?;
        let result = parse_inventory(code, out.truncated, &out.stdout);
        self.diagnostics.inventory = result
            .as_ref()
            .err()
            .map(|_| crate::diagnostic(Some(code), &out.stderr));
        result
    }
    /// Call for an outstanding journal identity when its handle becomes signaled.
    /// Capture finishes at parent exit even if a descendant inherited a writer.
    pub fn take_result(&mut self, id: ChildIdentity) -> io::Result<Option<i32>> {
        let Some(p) = self.children.get_mut(&id.pid).filter(|p| p.id() == id) else {
            return Ok(None);
        };
        if !p.exited()? {
            return Ok(None);
        }
        let (code, out) = self.children.remove(&id.pid).unwrap().output()?;
        if code != 0 {
            self.diagnostics.operation = Some(crate::diagnostic(Some(code), &out.stderr));
        }
        Ok(Some(code))
    }
}
impl Inventory for Smolvm {
    fn list_details(
        &mut self,
    ) -> Result<BTreeMap<String, (State, vmstudio_domain::MachineDetails)>, ListError> {
        Ok(self
            .machines()?
            .into_iter()
            .map(|(name, row)| (name, (row.display(), row.into_details())))
            .collect())
    }
    fn list(&mut self) -> Result<BTreeMap<String, State>, ListError> {
        Ok(self
            .machines()?
            .into_iter()
            .map(|(name, row)| (name, row.display()))
            .collect())
    }
}
impl Backend for Smolvm {
    fn supports_creation_id(&mut self) -> bool {
        *self.creation_labels.get_or_insert_with(|| {
            self.cli
                .command(Invocation::CreateHelp)
                .and_then(|cmd| Process::query_command(cmd, Duration::from_secs(5)))
                .is_ok_and(|(code, output)| {
                    code == 0
                        && !output.truncated
                        && String::from_utf8_lossy(&output.stdout)
                            .lines()
                            .any(|line| line.split_ascii_whitespace().next() == Some("--label"))
                })
        })
    }
    fn codec(&self) -> &'static dyn vmstudio_domain::backend::BackendCodec {
        &crate::codec::CODEC
    }
    fn capabilities(&self) -> vmstudio_domain::backend::Capabilities {
        crate::codec::CAPABILITIES
    }

    fn journal_version(&self) -> Option<&str> {
        Some(self.version())
    }
    type Error = io::Error;
    fn network_status(&mut self, vm: &str) -> io::Result<(State, NetworkSetting)> {
        let (code, output) = Process::query_command(
            self.cli.command(Invocation::Status(vm))?,
            Duration::from_secs(10),
        )?;
        if code != 0 || output.truncated {
            return Err(io::Error::other("could not read machine status"));
        }
        let row: Machine = serde_json::from_slice(&output.stdout)?;
        if row.name != vm {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected machine in status",
            ));
        }
        Ok((row.display(), row.network_setting()))
    }
    fn mutation_argv(&self, vm: &str, action: &Action) -> io::Result<Vec<String>> {
        self.cli
            .command(Invocation::Mutation(vm, action))?
            .get_args()
            .map(|arg| {
                arg.to_str().map(str::to_owned).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "argument cannot be recorded in journal",
                    )
                })
            })
            .collect()
    }
    fn exit_code(&mut self, id: ChildIdentity) -> io::Result<Option<i32>> {
        self.take_result(id)
    }
    fn spawn_suspended(
        &mut self,
        vm: &str,
        action: &Action,
    ) -> Result<ChildIdentity, SpawnError<io::Error>> {
        let cmd = self
            .cli
            .command(Invocation::Mutation(vm, action))
            .map_err(SpawnError::NoChild)?;
        let p = Process::spawn_command(cmd)?;
        let id = p.id();
        self.children.insert(id.pid, p);
        Ok(id)
    }
    fn resume(&mut self, id: ChildIdentity) -> io::Result<()> {
        self.children
            .get_mut(&id.pid)
            .filter(|p| p.id() == id)
            .ok_or(io::ErrorKind::NotFound)?
            .resume()
    }
    fn terminate_suspended(&mut self, id: ChildIdentity) -> io::Result<()> {
        if let Some(p) = self.children.get_mut(&id.pid).filter(|p| p.id() == id) {
            p.terminate_suspended()?;
            self.children.remove(&id.pid);
            return Ok(());
        }
        self.cli.terminate_suspended(id)
    }
    fn inspect(&mut self, _vm: &str, id: Option<ChildIdentity>) -> ChildState {
        let Some(id) = id else {
            return ChildState::Uncertain;
        };
        if let Some(p) = self.children.get_mut(&id.pid).filter(|p| p.id() == id) {
            return match p.exited() {
                Ok(true) => ChildState::Gone,
                Ok(false) => p.state(),
                Err(_) => ChildState::Uncertain,
            };
        }
        self.cli.inspect(id)
    }
}
