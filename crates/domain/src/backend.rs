use crate::{ChildIdentity, Inventory, Operation};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointFile {
    id: String,
    path: String,
}
impl CheckpointFile {
    pub fn valid_id(id: &str) -> bool {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
    pub fn new(directory: &std::path::Path, id: &str) -> Option<Self> {
        if !directory.is_absolute() || !Self::valid_id(id) {
            return None;
        }
        Some(Self {
            id: id.into(),
            path: directory.join(format!("{id}.checkpoint")).to_str()?.into(),
        })
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn path(&self) -> &std::path::Path {
        self.path.as_ref()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Checkpoint(CheckpointFile),
    CreateFrom(CheckpointFile),
    Create {
        creation_id: Option<String>,
        image: Option<String>,
        cpus: u32,
        memory_mib: u64,
        network: bool,
        destinations: Vec<crate::egress::Destination>,
        disks: crate::storage::DiskChanges,
    },
    Start,
    Stop,
    ConfirmedDelete,
    SetNetwork(bool),
    EditDestination {
        state: crate::State,
        before: crate::egress::NetworkRules,
        changes: Vec<crate::egress::DestinationChange>,
    },
    GrowDisks {
        before: crate::storage::DiskSizes,
        after: crate::storage::DiskSizes,
    },
    Branch {
        child: String,
    },
}

impl Action {
    pub fn operation(&self) -> Operation {
        match self {
            Self::Checkpoint(_) => Operation::Checkpoint,
            Self::CreateFrom(_) => Operation::Create,
            Self::Create { .. } => Operation::Create,
            Self::GrowDisks { .. } => Operation::GrowDisks,
            Self::Start => Operation::Start,
            Self::Branch { .. } => Operation::Branch,
            Self::Stop => Operation::Stop,
            Self::ConfirmedDelete => Operation::Delete,
            Self::SetNetwork(_) | Self::EditDestination { .. } => Operation::SetNetwork,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildState {
    Gone,
    Suspended,
    Running,
    Uncertain,
}

#[derive(Debug)]
pub enum SpawnError<E> {
    NoChild(E),
    Uncertain(E),
}
impl<E> SpawnError<E> {
    pub fn cause(self) -> E {
        match self {
            Self::NoChild(e) | Self::Uncertain(e) => e,
        }
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub branch: bool,
    pub network_change: bool,
    pub disk_sizes: Option<crate::storage::DiskSizes>,
    pub checkpoint: bool,
}

pub trait BackendCodec: Sync {
    fn valid_name(&self, name: &str) -> bool;
    fn checkpoint_reference_matches(
        &self,
        vm: &str,
        operation: Operation,
        argv: &[String],
        id: Option<&str>,
    ) -> bool;
    fn disk_targets(&self, vm: &str, argv: &[String]) -> Option<crate::storage::DiskChanges>;
    fn destination_changes(&self, vm: &str, argv: &[String]) -> Option<Vec<(String, bool)>>;
    fn network_target(&self, vm: &str, argv: &[String]) -> Option<bool>;
}

pub trait Backend: Inventory {
    type Error;
    fn supports_creation_id(&mut self) -> bool {
        false
    }
    fn capabilities(&self) -> Capabilities;
    fn journal_version(&self) -> Option<&str> {
        None
    }
    fn codec(&self) -> &'static dyn BackendCodec;
    fn valid_name(&self, name: &str) -> bool {
        self.codec().valid_name(name)
    }
    /// Fetch the target VM immediately before and after a network change.
    fn network_status(
        &mut self,
        vm: &str,
    ) -> Result<(crate::State, crate::NetworkSetting), Self::Error>;
    /// Arguments recorded before spawning. A live backend includes its fixed global options.
    fn mutation_argv(&self, vm: &str, action: &Action) -> Result<Vec<String>, Self::Error>;
    fn spawn_suspended(
        &mut self,
        vm: &str,
        action: &Action,
    ) -> Result<ChildIdentity, SpawnError<Self::Error>>;
    fn resume(&mut self, child: ChildIdentity) -> Result<(), Self::Error>;
    fn terminate_suspended(&mut self, child: ChildIdentity) -> Result<(), Self::Error>;
    /// Without a recorded identity only a proven absence permits recovery.
    fn inspect(&mut self, vm: &str, child: Option<ChildIdentity>) -> ChildState;
    /// Collect a confirmed exit when this backend still owns the process handle.
    fn exit_code(&mut self, _child: ChildIdentity) -> Result<Option<i32>, Self::Error> {
        Ok(None)
    }
}
