#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Absent,
    Stopped,
    Running,
    Frozen,
    Unknown,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Operation {
    Checkpoint,
    Create,
    Start,
    Stop,
    Delete,
    SetNetwork,
    GrowDisks,
    Branch,
}

impl State {
    pub fn offered(self, locked: bool, delete_enabled: bool) -> &'static [Operation] {
        use Operation::*;
        if locked {
            return &[];
        }
        match self {
            Self::Absent => &[Create],
            Self::Stopped if delete_enabled => &[Start, Delete],
            Self::Stopped => &[Start],
            Self::Running => &[Stop],
            Self::Frozen | Self::Unknown => &[],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChildIdentity {
    pub pid: u32,
    pub start_time: u64,
    pub main_thread_id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListError {
    MissingCli,
    NonzeroExit,
    BadJson,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownReason {
    Unreachable,
    ListFailed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Parent {
    #[default]
    Unknown,
    Root,
    Machine(String),
}

/// Configured capacity, in GiB, as reported by the backend.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DiskLimit {
    #[default]
    Unknown,
    VersionDefault(u64),
    Explicit(u64),
}

impl DiskLimit {
    pub fn gib(self) -> Option<u64> {
        match self {
            Self::Unknown => None,
            Self::VersionDefault(value) | Self::Explicit(value) => Some(value),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NetworkSetting {
    #[default]
    Unknown,
    Plain(bool),
    Configured,
}

impl NetworkSetting {
    pub fn switch_value(self) -> Option<bool> {
        match self {
            Self::Plain(on) => Some(on),
            Self::Unknown | Self::Configured => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MachineDetails {
    pub creation_id: Option<String>,
    pub storage: DiskLimit,
    pub overlay: DiskLimit,
    pub image: Option<String>,
    pub parent: Parent,
    pub branchable: bool,
    pub network: NetworkSetting,
    pub network_rules: egress::NetworkRules,
    pub resources: Option<(u32, u64)>,
    pub created: bool,
    pub unknown_reason: Option<UnknownReason>,
}

pub trait Inventory {
    fn list_details(
        &mut self,
    ) -> Result<std::collections::BTreeMap<String, (State, MachineDetails)>, ListError> {
        self.list().map(|rows| {
            rows.into_iter()
                .map(|(name, state)| (name, (state, MachineDetails::default())))
                .collect()
        })
    }
    fn list(&mut self) -> Result<std::collections::BTreeMap<String, State>, ListError>;
}

pub mod backend;
pub mod egress;
pub mod storage;
pub mod validation;

pub mod image;

pub mod diagnostic;
