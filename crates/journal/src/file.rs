use crate::{Intent, Journal, Record};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};
use vmstudio_domain::ChildIdentity;

type ScopeCheck = fn(&Path, Option<&str>, &[String]) -> bool;

type Entries = BTreeMap<String, Record>;
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid journal snapshot")
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    version: u32,
    records: usize,
}

/// One live controller per journal. Otherwise a second instance could recover
/// a suspended operation while its owner is between recording and resuming it.
pub struct FileJournal {
    scope: Option<ScopeCheck>,
    codec: &'static dyn vmstudio_domain::backend::BackendCodec,
    path: PathBuf,
    pending: PathBuf,
    _lock: File,
}
impl FileJournal {
    pub fn open(
        dir: &Path,
        codec: &'static dyn vmstudio_domain::backend::BackendCodec,
    ) -> io::Result<Self> {
        let journal = Self::acquire(dir, codec)?;
        journal.initialize()?;
        Ok(journal)
    }

    /// Hold the single-instance lock even if the snapshot requires user recovery.
    pub fn acquire(
        dir: &Path,
        codec: &'static dyn vmstudio_domain::backend::BackendCodec,
    ) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("journal.lock"))?;
        lock.try_lock()?;
        Ok(Self {
            scope: None,
            path: dir.join("journal.jsonl"),
            pending: dir.join("journal.pending"),
            _lock: lock,
            codec,
        })
    }

    /// Validate the state directory before accepting any persisted mutation.
    pub fn acquire_scoped(
        dir: &Path,
        codec: &'static dyn vmstudio_domain::backend::BackendCodec,
        scope: ScopeCheck,
    ) -> io::Result<Self> {
        let mut journal = Self::acquire(dir, codec)?;
        journal.scope = Some(scope);
        Ok(journal)
    }
    fn valid_intent(&self, intent: &Intent) -> bool {
        intent.valid(self.codec)
            && self.scope.is_none_or(|check| {
                self.path
                    .parent()
                    .is_some_and(|dir| check(dir, intent.version.as_deref(), &intent.argv))
            })
    }

    /// Exercise the actual atomic replacement under the single-writer lock.
    pub fn verify_writable(&self) -> io::Result<()> {
        self.publish(&self.read()?)
    }

    pub fn initialize(&self) -> io::Result<()> {
        self.initialize_status().map(|_| ())
    }
    /// True when this is the first successful initialization.
    pub fn initialize_status(&self) -> io::Result<bool> {
        let initialized = match self._lock.metadata()?.len() {
            0 => false,
            1 => true,
            _ => return Err(invalid()),
        };
        // This file can only have been staged by the previous lock owner. It
        // has never been committed, even if it contains a complete snapshot.
        match fs::remove_file(&self.pending) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        match self.read() {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound && !initialized => {
                self.publish(&Entries::new())?
            }
            Err(e) => return Err(e),
        }
        if !initialized {
            (&self._lock).write_all(b"1")?;
            self._lock.sync_all()?;
        }
        Ok(!initialized)
    }

    /// Revalidate under the held lock, preserving the exact corrupt bytes first.
    pub fn archive_and_reset(&self) -> io::Result<()> {
        match self.read() {
            Ok(_) => return Err(io::Error::other("snapshot is readable")),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                let mut dst =
                    File::create_new(self.path.with_file_name(format!("journal-{stamp}.jsonl")))?;
                io::copy(&mut File::open(&self.path)?, &mut dst)?;
                dst.sync_all()?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && self._lock.metadata()?.len() == 1 => {}
            Err(e) => return Err(e),
        }
        self.publish(&Entries::new())?;
        self.initialize()
    }
    #[cfg(windows)]
    pub fn for_current_user(
        codec: &'static dyn vmstudio_domain::backend::BackendCodec,
    ) -> io::Result<Self> {
        let dir = std::env::var_os("LOCALAPPDATA")
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA unavailable"))?;
        let dir = PathBuf::from(dir);
        if !dir.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "absolute application data directory required",
            ));
        }
        Self::open(&dir.join("VMStudio"), codec)
    }
    fn read(&self) -> io::Result<Entries> {
        let mut lines = BufReader::new(File::open(&self.path)?).lines();
        let header: Header = serde_json::from_str(&lines.next().transpose()?.ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
        if header.version != 1 {
            return Err(invalid());
        }
        let mut entries = Entries::new();
        let mut names = std::collections::BTreeSet::new();
        for line in lines {
            let record: Record = serde_json::from_str(&line?).map_err(|_| invalid())?;
            if !self.valid_intent(&record.intent)
                || !record
                    .intent
                    .names()
                    .all(|name| names.insert(name.to_owned()))
                || record.resume_mark && record.child.is_none()
                || record
                    .child
                    .is_some_and(|c| c.pid == 0 || c.start_time == 0 || c.main_thread_id == 0)
                || entries.insert(record.intent.vm.clone(), record).is_some()
            {
                return Err(invalid());
            }
        }
        if entries.len() != header.records {
            return Err(invalid());
        }
        Ok(entries)
    }
    fn stage(&self, entries: &Entries) -> io::Result<()> {
        let mut out = BufWriter::new(
            OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&self.pending)?,
        );
        serde_json::to_writer(
            &mut out,
            &Header {
                version: 1,
                records: entries.len(),
            },
        )?;
        out.write_all(b"\n")?;
        for record in entries.values() {
            serde_json::to_writer(&mut out, record)?;
            out.write_all(b"\n")?;
        }
        out.flush()?;
        out.get_ref().sync_all()
    }
    fn publish(&self, entries: &Entries) -> io::Result<()> {
        self.stage(entries)?;
        replace(&self.pending, &self.path)
    }
    fn update(&mut self, change: impl FnOnce(&mut Entries) -> io::Result<()>) -> io::Result<()> {
        let mut entries = self.read()?;
        change(&mut entries)?;
        self.publish(&entries)
    }
}
#[cfg(windows)]
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    fn wide(p: &Path) -> io::Result<Vec<u16>> {
        let mut value: Vec<_> = p.as_os_str().encode_wide().collect();
        if value.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        value.push(0);
        Ok(value)
    }
    let from = wide(from)?;
    let to = wide(to)?;
    if unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
#[cfg(not(windows))]
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)?;
    File::open(to.parent().unwrap())?.sync_all()
}

impl Journal for FileJournal {
    type Error = io::Error;
    fn records(&self) -> io::Result<Vec<Record>> {
        Ok(self.read()?.into_values().collect())
    }
    fn begin(&mut self, intent: Intent) -> io::Result<()> {
        if !self.valid_intent(&intent) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.update(|entries| {
            if entries.values().any(|r| r.intent.overlaps(&intent)) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            entries.insert(
                intent.vm.clone(),
                Record {
                    intent,
                    child: None,
                    resume_mark: false,
                },
            );
            Ok(())
        })
    }
    fn record_child(&mut self, vm: &str, child: ChildIdentity) -> io::Result<()> {
        self.update(|entries| {
            let record = entries.get_mut(vm).ok_or_else(invalid)?;
            if record.child.is_some()
                || child.pid == 0
                || child.start_time == 0
                || child.main_thread_id == 0
            {
                return Err(invalid());
            }
            record.child = Some(child);
            Ok(())
        })
    }
    fn mark_resume(&mut self, vm: &str) -> io::Result<()> {
        self.update(|entries| {
            let record = entries.get_mut(vm).ok_or_else(invalid)?;
            if record.child.is_none() || record.resume_mark {
                return Err(invalid());
            }
            record.resume_mark = true;
            Ok(())
        })
    }
    fn clear(&mut self, vm: &str) -> io::Result<()> {
        self.update(|entries| {
            entries.remove(vm).ok_or_else(invalid)?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env,
        process::{Child, Command, Stdio},
        sync::{
            atomic::{AtomicUsize, Ordering},
            RwLock,
        },
        thread,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };
    use vmstudio_domain::Operation;

    // A fork can keep unrelated file locks alive until exec, even with CLOEXEC.
    // Tests opening a journal must take the read side; only the spawning test takes write.
    static SPAWN_GATE: RwLock<()> = RwLock::new(());

    const VM: &str = "vmstudio-journal";
    fn intent() -> Intent {
        Intent {
            version: None,
            branch_child: None,
            checkpoint_id: None,
            vm: VM.into(),
            operation: Operation::Start,
            argv: vec!["machine".into(), "start".into(), "--name".into(), VM.into()],
            created_ms: 1,
        }
    }
    const ID: ChildIdentity = ChildIdentity {
        pid: 11,
        start_time: 123,
        main_thread_id: 14,
    };
    struct Dir(PathBuf);
    impl Dir {
        fn new() -> Self {
            static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);
            let dir = env::temp_dir().join(format!(
                "vmstudio-journal-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT_DIR.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            for f in ["ready", "journal.jsonl", "journal.pending", "journal.lock"] {
                let _ = fs::remove_file(self.0.join(f));
            }
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn scoped_reopen_validates_legacy_and_versioned_records_before_recovery() {
        use vmstudio_backend_smolvm::{
            codec::CODEC, journal_scope_matches, version_root, LEGACY_VERSION,
        };
        let _guard = SPAWN_GATE.read().unwrap_or_else(|e| e.into_inner());
        let dir = Dir::new();
        let mut j = FileJournal::acquire_scoped(&dir.0, &CODEC, journal_scope_matches).unwrap();
        j.initialize().unwrap();
        let mut legacy = intent();
        let root = version_root(&dir.0, LEGACY_VERSION).unwrap();
        legacy
            .argv
            .splice(0..0, ["--state-dir".into(), root.to_str().unwrap().into()]);
        j.begin(legacy.clone()).unwrap();
        assert!(j.records().unwrap()[0].intent.version.is_none());
        j.clear(VM).unwrap();
        legacy.version = Some("1.37.7".into());
        assert!(j.begin(legacy.clone()).is_err());
        legacy.argv[1] = version_root(&dir.0, "1.37.7")
            .unwrap()
            .to_str()
            .unwrap()
            .into();
        j.begin(legacy).unwrap();
        drop(j);
        let file = dir.0.join("journal.jsonl");
        let text = fs::read_to_string(&file).unwrap();
        fs::write(
            &file,
            text.replace("\"version\":\"1.37.7\"", "\"version\":\"1.35.4\""),
        )
        .unwrap();
        let j = FileJournal::acquire_scoped(&dir.0, &CODEC, journal_scope_matches).unwrap();
        assert_eq!(j.records().unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn recovery_preserves_corrupt_bytes_under_the_single_instance_lock() {
        let _guard = SPAWN_GATE.read().unwrap_or_else(|e| e.into_inner());
        let dir = Dir::new();
        drop(FileJournal::open(&dir.0, &vmstudio_backend_smolvm::codec::CODEC).unwrap());
        let path = dir.0.join("journal.jsonl");
        fs::write(&path, b"truncated").unwrap();
        let journal = FileJournal::acquire(&dir.0, &vmstudio_backend_smolvm::codec::CODEC).unwrap();
        assert!(journal.initialize().is_err());
        assert!(FileJournal::acquire(&dir.0, &vmstudio_backend_smolvm::codec::CODEC).is_err());
        journal.archive_and_reset().unwrap();
        assert!(journal.records().unwrap().is_empty());
        assert!(journal.archive_and_reset().is_err());
        let archived = fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("journal-")
            })
            .unwrap();
        assert_eq!(fs::read(&archived).unwrap(), b"truncated");
        fs::remove_file(archived).unwrap();
        fs::remove_file(&path).unwrap();
        journal.archive_and_reset().unwrap();
        assert!(journal.records().unwrap().is_empty());
    }

    #[test]
    fn reopened_checkpoint_intents_require_the_original_matching_reference() {
        use vmstudio_backend_smolvm::codec::CODEC;
        let _guard = SPAWN_GATE.read().unwrap_or_else(|e| e.into_inner());
        let dir = Dir::new();
        let path = dir.0.join("journal.jsonl");
        let id = "0123456789abcdef0123456789abcdef";
        for (operation, verb, flag) in [
            (Operation::Create, "create", "--from"),
            (Operation::Checkpoint, "checkpoint", "-o"),
        ] {
            let mut entry = intent();
            entry.operation = operation;
            entry.checkpoint_id = Some(id.into());
            entry.argv = ["--state-dir", "state", "machine", verb, "--name", VM, flag]
                .map(String::from)
                .to_vec();
            entry
                .argv
                .push(format!(r"C:\isolated\checkpoints\{id}.checkpoint"));
            let mut journal = FileJournal::open(&dir.0, &CODEC).unwrap();
            journal.begin(entry.clone()).unwrap();
            drop(journal);
            let mut journal = FileJournal::open(&dir.0, &CODEC).unwrap();
            assert_eq!(journal.records().unwrap()[0].intent, entry);
            journal.clear(VM).unwrap();
            for malformed in [
                vec![flag.to_owned()],
                vec![flag.into(), "wrong.checkpoint".into()],
            ] {
                let mut bad = entry.clone();
                bad.argv.truncate(6);
                bad.argv.extend(malformed);
                assert!(journal.begin(bad.clone()).is_err());
                let record = Record {
                    intent: bad,
                    child: None,
                    resume_mark: false,
                };
                let clean = fs::read(&path).unwrap();
                drop(journal);
                fs::write(
                    &path,
                    format!(
                        "{{\"version\":1,\"records\":1}}\n{}\n",
                        serde_json::to_string(&record).unwrap()
                    ),
                )
                .unwrap();
                assert!(FileJournal::open(&dir.0, &CODEC).is_err());
                fs::write(&path, clean).unwrap();
                journal = FileJournal::open(&dir.0, &CODEC).unwrap();
            }
        }
    }

    #[test]
    fn corruption_or_missing_snapshot_blocks_dispatch() {
        let _guard = SPAWN_GATE.read().unwrap_or_else(|e| e.into_inner());
        let dir = Dir::new();
        let mut journal =
            FileJournal::open(&dir.0, &vmstudio_backend_smolvm::codec::CODEC).unwrap();
        journal.begin(intent()).unwrap();
        assert!(journal.begin(intent()).is_err());
        assert!(journal.mark_resume(VM).is_err());
        assert!(FileJournal::open(&dir.0, &vmstudio_backend_smolvm::codec::CODEC).is_err());
        drop(journal);
        fs::write(
            dir.0.join("journal.jsonl"),
            "{\"version\":1,\"records\":1}\n",
        )
        .unwrap();
        assert!(FileJournal::open(&dir.0, &vmstudio_backend_smolvm::codec::CODEC).is_err());
        fs::remove_file(dir.0.join("journal.jsonl")).unwrap();
        assert!(FileJournal::open(&dir.0, &vmstudio_backend_smolvm::codec::CODEC).is_err());
    }

    #[test]
    #[ignore = "subprocess used by killed_writer_keeps_committed_snapshot"]
    fn crash_worker() {
        let dir = PathBuf::from(env::var_os("VMSTUDIO_JOURNAL_TEST_DIR").unwrap());
        let stage = env::var("VMSTUDIO_JOURNAL_TEST_STAGE").unwrap();
        let mut journal = FileJournal::open(&dir, &vmstudio_backend_smolvm::codec::CODEC).unwrap();
        journal.begin(intent()).unwrap();
        if stage != "intent" {
            journal.record_child(VM, ID).unwrap();
        }
        if stage == "staged" {
            let mut candidate = journal.read().unwrap();
            candidate.get_mut(VM).unwrap().resume_mark = true;
            journal.stage(&candidate).unwrap();
        } else if stage == "marked" || stage == "cleared" {
            journal.mark_resume(VM).unwrap();
        }
        if stage == "cleared" {
            journal.clear(VM).unwrap();
        }
        fs::write(dir.join("ready"), b"1").unwrap();
        loop {
            thread::park();
        }
    }
    struct Worker(Child);
    impl Drop for Worker {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    #[test]
    fn killed_writer_keeps_committed_snapshot() {
        let _guard = SPAWN_GATE.write().unwrap_or_else(|e| e.into_inner());
        for stage in ["intent", "pid", "staged", "marked", "cleared"] {
            let dir = Dir::new();
            let mut worker = Worker(
                Command::new(env::current_exe().unwrap())
                    .args(["--ignored", "--exact", "file::tests::crash_worker"])
                    .env("VMSTUDIO_JOURNAL_TEST_DIR", &dir.0)
                    .env("VMSTUDIO_JOURNAL_TEST_STAGE", stage)
                    .stdout(Stdio::null())
                    .spawn()
                    .unwrap(),
            );
            let deadline = Instant::now() + Duration::from_secs(15);
            while !dir.0.join("ready").exists() {
                assert!(
                    worker.0.try_wait().unwrap().is_none() && Instant::now() < deadline,
                    "helper failed at {stage}"
                );
                thread::sleep(Duration::from_millis(10));
            }
            assert!(FileJournal::open(&dir.0, &vmstudio_backend_smolvm::codec::CODEC).is_err());
            worker.0.kill().unwrap();
            worker.0.wait().unwrap();
            let journal =
                FileJournal::open(&dir.0, &vmstudio_backend_smolvm::codec::CODEC).unwrap();
            let records = journal.records().unwrap();
            if stage == "cleared" {
                assert!(records.is_empty());
                continue;
            }
            assert_eq!(records.len(), 1);
            assert_eq!(
                records[0].child,
                if stage == "intent" { None } else { Some(ID) }
            );
            assert_eq!(records[0].resume_mark, stage == "marked");
            assert_eq!(records[0].intent, intent());
            assert!(!dir.0.join("journal.pending").exists());
        }
    }
}
