mod file;
pub use file::{replace as replace_file, FileJournal};
use vmstudio_domain::{ChildIdentity, Operation};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_id: Option<String>,
    pub vm: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_child: Option<String>,
    pub operation: Operation,
    pub argv: Vec<String>,
    pub created_ms: u64,
}

impl Intent {
    pub fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.vm.as_str()).chain(self.branch_child.as_deref())
    }
    pub fn valid(&self, codec: &dyn vmstudio_domain::backend::BackendCodec) -> bool {
        self.names().all(|name| codec.valid_name(name))
            && ((self.operation == Operation::Branch) == self.branch_child.is_some())
            && self.branch_child.as_ref() != Some(&self.vm)
            && codec.checkpoint_reference_matches(
                &self.vm,
                self.operation,
                &self.argv,
                self.checkpoint_id.as_deref(),
            )
    }
    pub fn overlaps(&self, other: &Intent) -> bool {
        self.names()
            .any(|name| other.names().any(|other| other == name))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub intent: Intent,
    pub child: Option<ChildIdentity>,
    pub resume_mark: bool,
}
/// Successful mutations are durable. An existing intent locks its VM.
pub trait Journal {
    type Error;
    fn records(&self) -> Result<Vec<Record>, Self::Error>;
    fn begin(&mut self, intent: Intent) -> Result<(), Self::Error>;
    fn record_child(&mut self, vm: &str, child: ChildIdentity) -> Result<(), Self::Error>;
    fn mark_resume(&mut self, vm: &str) -> Result<(), Self::Error>;
    fn clear(&mut self, vm: &str) -> Result<(), Self::Error>;
}
