pub mod operations;

use crate::operation_log::utc_timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use vmstudio_domain::backend::{BackendCodec, CheckpointFile};
use vmstudio_journal::Journal;

pub const MIN_FREE_BYTES: u64 = 1_000_000_000;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckpointError {
    Unverified,
    Catalog,
    Busy,
    NameLength,
    LowSpace,
    VersionMismatch,
    UnreadableJournal,
    SelectionChanged,
    RecordChanged,
    DeleteFile,
    NoDestination,
    Unsupported,
    NotRunning,
    StateChanged,
    SaveStart,
    InvalidVmName,
    NameInUse,
    RestoreStart,
    UnknownResult,
    SaveFile,
    UnknownDestination,
    UnknownSpace,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub source: String,
    pub created: String,
    pub name: String,
    pub version: String,
    pub bytes: Option<u64>,
    pub sha256: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Index {
    version: u32,
    entries: Vec<Entry>,
}
pub struct Catalog {
    codec: &'static dyn BackendCodec,
    dir: PathBuf,
}
pub struct Row {
    pub entry: Entry,
    pub verified: bool,
    pub recorded: bool,
    pub in_use: bool,
    pub creating: bool,
}
#[derive(Default)]
pub struct SourceCheckpoints {
    pub ids: BTreeSet<String>,
    pub in_use: bool,
    pub known_bytes: u128,
    pub unknown_size: bool,
}

impl SourceCheckpoints {
    pub fn for_vm(vm: &str, version: &str, rows: &[Row]) -> Self {
        let mut group = Self::default();
        for row in rows
            .iter()
            .filter(|row| row.entry.source == vm && row.entry.version == version)
        {
            group.ids.insert(row.entry.id.clone());
            group.in_use |= row.in_use;
            if let Some(bytes) = row.entry.bytes {
                group.known_bytes += u128::from(bytes);
            } else {
                group.unknown_size = true;
            }
        }
        group
    }
}

pub fn checkpoint_name(name: &str) -> Result<String, CheckpointError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 128 {
        return Err(CheckpointError::NameLength);
    }
    Ok(name.into())
}
fn digest(file: &mut File) -> io::Result<String> {
    let mut h = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        h.update(&buffer[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
fn shared_read(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    options.open(path)
}
impl Catalog {
    pub fn new(root: PathBuf, codec: &'static dyn BackendCodec) -> Self {
        Self {
            codec,
            dir: root.join("checkpoints"),
        }
    }
    pub fn directory(&self) -> &Path {
        &self.dir
    }
    fn index_path(&self) -> PathBuf {
        self.dir.join("checkpoints.json")
    }
    fn file(&self, id: &str) -> Result<CheckpointFile, CheckpointError> {
        CheckpointFile::new(&self.dir, id).ok_or(CheckpointError::Unverified)
    }
    fn entries(&self) -> Result<BTreeMap<String, Entry>, CheckpointError> {
        let bytes = match fs::read(self.index_path()) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(_) => return Err(CheckpointError::Catalog),
        };
        let index: Index = serde_json::from_slice(&bytes).map_err(|_| CheckpointError::Catalog)?;
        if index.version != 1 {
            return Err(CheckpointError::Catalog);
        }
        let mut map = BTreeMap::new();
        for e in index.entries {
            if !CheckpointFile::valid_id(&e.id)
                || !self.codec.valid_name(&e.source)
                || map.insert(e.id.clone(), e).is_some()
            {
                return Err(CheckpointError::Catalog);
            }
        }
        Ok(map)
    }
    fn save(&self, entries: BTreeMap<String, Entry>) -> Result<(), CheckpointError> {
        fs::create_dir_all(&self.dir).map_err(|_| CheckpointError::Catalog)?;
        let temp = self.dir.join("checkpoints.pending");
        let mut f = File::create(&temp).map_err(|_| CheckpointError::Catalog)?;
        serde_json::to_writer_pretty(
            &mut f,
            &Index {
                version: 1,
                entries: entries.into_values().collect(),
            },
        )
        .map_err(|_| CheckpointError::Catalog)?;
        f.flush()
            .and_then(|()| f.sync_all())
            .map_err(|_| CheckpointError::Catalog)?;
        drop(f);
        vmstudio_journal::replace_file(&temp, &self.index_path())
            .map_err(|_| CheckpointError::Catalog)
    }
    pub fn reserve(
        &self,
        source: &str,
        name: &str,
        version: &str,
        free: u64,
    ) -> Result<CheckpointFile, CheckpointError> {
        if !self.codec.valid_name(source) {
            return Err(CheckpointError::Unverified);
        }
        let name = checkpoint_name(name)?;
        let mut rows = self.entries()?;
        let estimate = rows
            .values()
            .filter(|e| {
                e.source == source
                    && e.version == version
                    && e.bytes.is_some()
                    && e.sha256.is_some()
            })
            .max_by_key(|e| &e.created)
            .and_then(|e| e.bytes)
            .unwrap_or(64_000_000);
        if free < estimate.saturating_mul(2).max(MIN_FREE_BYTES) {
            return Err(CheckpointError::LowSpace);
        }
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| CheckpointError::Catalog)?;
        let id: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let file = self.file(&id)?;
        if rows.contains_key(&id)
            || file
                .path()
                .try_exists()
                .map_err(|_| CheckpointError::Catalog)?
        {
            return Err(CheckpointError::Catalog);
        }
        rows.insert(
            id.clone(),
            Entry {
                id,
                source: source.into(),
                created: utc_timestamp(SystemTime::now()),
                name,
                version: version.into(),
                bytes: None,
                sha256: None,
            },
        );
        self.save(rows)?;
        Ok(file)
    }
    // Only the owner of the successful, observed CLI invocation calls this.
    pub fn finish(&self, id: &str) -> Result<(), CheckpointError> {
        let mut entries = self.entries()?;
        let e = entries.get_mut(id).ok_or(CheckpointError::Unverified)?;
        let mut f = shared_read(self.file(id)?.path()).map_err(|_| CheckpointError::Unverified)?;
        let bytes = f.metadata().map_err(|_| CheckpointError::Unverified)?.len();
        if bytes == 0 {
            return Err(CheckpointError::Unverified);
        }
        e.sha256 = Some(digest(&mut f).map_err(|_| CheckpointError::Unverified)?);
        e.bytes = Some(bytes);
        self.save(entries)
    }
    pub fn for_restore(
        &self,
        id: &str,
        version: &str,
    ) -> Result<(CheckpointFile, File), CheckpointError> {
        let entries = self.entries()?;
        let e = entries.get(id).ok_or(CheckpointError::Unverified)?;
        if e.version != version {
            return Err(CheckpointError::VersionMismatch);
        }
        let file = self.file(id)?;
        let mut handle = shared_read(file.path()).map_err(|_| CheckpointError::Unverified)?;
        let size = handle
            .metadata()
            .map_err(|_| CheckpointError::Unverified)?
            .len();
        if size == 0
            || e.bytes != Some(size)
            || e.sha256.as_deref()
                != Some(
                    digest(&mut handle)
                        .map_err(|_| CheckpointError::Unverified)?
                        .as_str(),
                )
        {
            return Err(CheckpointError::Unverified);
        }
        Ok((file, handle))
    }
    pub fn hold_recovered(&self, id: &str) -> Result<File, CheckpointError> {
        shared_read(self.file(id)?.path()).map_err(|_| CheckpointError::Unverified)
    }
    fn references(journal: &impl Journal) -> Result<BTreeMap<String, bool>, CheckpointError> {
        let records = journal
            .records()
            .map_err(|_| CheckpointError::UnreadableJournal)?;
        Ok(Self::checkpoint_uses(records))
    }

    fn checkpoint_uses(records: Vec<vmstudio_journal::Record>) -> BTreeMap<String, bool> {
        let mut references = BTreeMap::new();
        for record in records {
            if let Some(id) = record.intent.checkpoint_id {
                let creating = record.intent.operation == vmstudio_domain::Operation::Checkpoint;
                *references.entry(id).or_default() |= creating;
            }
        }
        references
    }
    pub fn list(&self, journal: &impl Journal) -> Result<Vec<Row>, CheckpointError> {
        let entries = self.entries()?;
        self.rows_with_references(entries, Self::references(journal)?)
    }

    fn rows_with_references(
        &self,
        mut entries: BTreeMap<String, Entry>,
        used: BTreeMap<String, bool>,
    ) -> Result<Vec<Row>, CheckpointError> {
        let disk = match fs::read_dir(&self.dir) {
            Ok(d) => Some(d),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(_) => return Err(CheckpointError::Catalog),
        };
        let mut rows = Vec::new();
        for item in disk.into_iter().flatten() {
            let path = item.map_err(|_| CheckpointError::Catalog)?.path();
            if path.extension().is_none_or(|ext| ext != "checkpoint") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let orphan = Entry {
                id: id.into(),
                source: String::new(),
                name: id.into(),
                created: String::new(),
                version: String::new(),
                bytes: None,
                sha256: None,
            };
            let entry = entries.remove(id);
            let recorded = entry.is_some();
            let entry = entry.unwrap_or(orphan);
            let verified = entry.sha256.is_some()
                && fs::symlink_metadata(&path)
                    .is_ok_and(|m| m.is_file() && m.len() != 0 && Some(m.len()) == entry.bytes);
            rows.push(Row {
                entry,
                recorded,
                verified,
                in_use: used.contains_key(id),
                creating: used.get(id) == Some(&true),
            });
        }
        rows.extend(entries.into_values().map(|entry| Row {
            in_use: used.contains_key(&entry.id),
            creating: used.get(&entry.id) == Some(&true),
            entry,
            verified: false,
            recorded: true,
        }));
        rows.sort_by(|a, b| {
            b.entry
                .created
                .cmp(&a.entry.created)
                .then(a.entry.id.cmp(&b.entry.id))
        });
        Ok(rows)
    }
    pub fn check_vm_delete(
        &self,
        vm: &str,
        version: &str,
        confirmed: &BTreeSet<String>,
        journal: &impl Journal,
    ) -> Result<(), CheckpointError> {
        let current = SourceCheckpoints::for_vm(vm, version, &self.list(journal)?);
        if &current.ids != confirmed {
            return Err(CheckpointError::SelectionChanged);
        }
        if current.in_use {
            return Err(CheckpointError::Busy);
        }
        Ok(())
    }

    pub fn finish_vm_delete(
        &self,
        vm: &str,
        version: &str,
        confirmed: &BTreeSet<String>,
        journal: &impl Journal,
    ) -> Result<(), CheckpointError> {
        for id in confirmed {
            self.delete_entry(id, Some((vm, version)), journal)?;
        }
        Ok(())
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<(), CheckpointError> {
        let mut entries = self.entries()?;
        entries.get_mut(id).ok_or(CheckpointError::Unverified)?.name = checkpoint_name(name)?;
        self.save(entries)
    }
    pub fn delete(&self, id: &str, journal: &impl Journal) -> Result<(), CheckpointError> {
        self.delete_entry(id, None, journal)
    }

    fn delete_entry(
        &self,
        id: &str,
        source: Option<(&str, &str)>,
        journal: &impl Journal,
    ) -> Result<(), CheckpointError> {
        self.delete_with_references(id, source, &Self::references(journal)?)
    }

    fn delete_with_references(
        &self,
        id: &str,
        source: Option<(&str, &str)>,
        references: &BTreeMap<String, bool>,
    ) -> Result<(), CheckpointError> {
        if references.contains_key(id) {
            return Err(CheckpointError::Busy);
        }
        let mut entries = self.entries()?;
        if source.is_some()
            && entries
                .get(id)
                .map(|entry| (entry.source.as_str(), entry.version.as_str()))
                != source
        {
            return Err(CheckpointError::RecordChanged);
        }
        let path = if entries.contains_key(id) {
            self.file(id)?.path().to_owned()
        } else {
            // An orphan may not follow the generated name format. Resolve it only
            // by exact enumeration of a direct child of the catalog directory.
            fs::read_dir(&self.dir)
                .map_err(|_| CheckpointError::Catalog)?
                .filter_map(Result::ok)
                .map(|item| item.path())
                .find(|p| {
                    p.extension().is_some_and(|ext| ext == "checkpoint")
                        && p.file_stem().and_then(|s| s.to_str()) == Some(id)
                })
                .ok_or(CheckpointError::Unverified)?
        };
        match fs::remove_file(path) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound && entries.contains_key(id) => (),
            Err(_) => return Err(CheckpointError::DeleteFile),
        }
        entries.remove(id);
        self.save(entries)
    }
}
