use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
use vmstudio_app::checkpoints::{Catalog, SourceCheckpoints};
use vmstudio_domain::{backend::CheckpointFile, Operation};
use vmstudio_journal::{FileJournal, Intent, Journal};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "vmstudio-cp-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const VERSION: &str = "1.35.4";
#[test]
fn pending_orphans_missing_files_and_hash_mismatch_never_restore() {
    let root = Temp::new();
    let catalog = Catalog::new(root.0.clone(), &vmstudio_backend_smolvm::codec::CODEC);
    let journal = FileJournal::open(&root.0, &vmstudio_backend_smolvm::codec::CODEC).unwrap();
    assert!(catalog
        .reserve("CON", "name", VERSION, 999_999_999)
        .is_err());
    let cp = catalog
        .reserve("CON", "save", VERSION, 1_000_000_000)
        .unwrap();
    assert!(CheckpointFile::valid_id(cp.id()));
    assert!(!cp
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .contains("CON"));
    assert!(!catalog.list(&journal).unwrap()[0].verified);
    fs::write(cp.path(), b"before").unwrap();
    assert!(
        Catalog::new(root.0.clone(), &vmstudio_backend_smolvm::codec::CODEC)
            .for_restore(cp.id(), VERSION)
            .is_err()
    );
    catalog.finish(cp.id()).unwrap();
    assert!(catalog.list(&journal).unwrap()[0].verified);
    assert!(catalog.for_restore(cp.id(), "1.18.0").is_err());
    let (_, held) = catalog.for_restore(cp.id(), VERSION).unwrap();
    #[cfg(windows)]
    {
        assert!(fs::write(cp.path(), b"after!").is_err());
        assert!(fs::remove_file(cp.path()).is_err());
    }
    drop(held);
    fs::write(cp.path(), b"after!").unwrap();
    assert!(catalog.for_restore(cp.id(), VERSION).is_err());
    fs::remove_file(cp.path()).unwrap();
    let orphan = catalog.directory().join("imported.checkpoint");
    fs::write(&orphan, b"preserve me").unwrap();
    let rows = catalog.list(&journal).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| !r.verified));
    assert!(orphan.exists());
    assert!(catalog.delete("../other", &journal).is_err());
    catalog.delete("imported", &journal).unwrap();
    catalog.rename(cp.id(), "renamed").unwrap();
    catalog.delete(cp.id(), &journal).unwrap();
    assert!(catalog.list(&journal).unwrap().is_empty());
}
#[test]
fn durable_reference_and_unreadable_journal_refuse_deletion() {
    let root = Temp::new();
    let catalog = Catalog::new(root.0.clone(), &vmstudio_backend_smolvm::codec::CODEC);
    let mut journal = FileJournal::open(&root.0, &vmstudio_backend_smolvm::codec::CODEC).unwrap();
    let cp = catalog
        .reserve("vmstudio-source", "a", VERSION, u64::MAX)
        .unwrap();
    fs::write(cp.path(), b"image").unwrap();
    catalog.finish(cp.id()).unwrap();
    let target = "vmstudio-new";
    let action = vmstudio_domain::backend::Action::CreateFrom(cp.clone());
    journal
        .begin(Intent {
            version: None,
            branch_child: None,
            checkpoint_id: Some(cp.id().into()),
            vm: target.into(),
            operation: Operation::Create,
            argv: vmstudio_backend_smolvm::codec::mutation_args(&action, target),
            created_ms: 0,
        })
        .unwrap();
    drop(journal);
    let mut reopened = FileJournal::open(&root.0, &vmstudio_backend_smolvm::codec::CODEC).unwrap();
    let row = catalog.list(&reopened).unwrap().remove(0);
    assert!(row.in_use && !row.creating);
    let source = SourceCheckpoints::for_vm("vmstudio-source", VERSION, &[row]);
    assert!(source.in_use);
    assert!(catalog
        .check_vm_delete("vmstudio-source", VERSION, &source.ids, &reopened)
        .is_err());
    assert!(catalog.delete(cp.id(), &reopened).is_err());
    assert!(cp.path().exists());
    reopened.clear(target).unwrap();
    fs::write(root.0.join("journal.jsonl"), b"broken").unwrap();
    assert!(catalog
        .check_vm_delete("vmstudio-source", VERSION, &source.ids, &reopened)
        .is_err());
    assert!(catalog.delete(cp.id(), &reopened).is_err());
    assert!(cp.path().exists());
}
#[test]
fn empty_and_missing_outputs_are_unverified() {
    let root = Temp::new();
    let catalog = Catalog::new(root.0.clone(), &vmstudio_backend_smolvm::codec::CODEC);
    let file = catalog
        .reserve("vmstudio-source", "cp", VERSION, u64::MAX)
        .unwrap();
    let mut journal = FileJournal::open(&root.0, &vmstudio_backend_smolvm::codec::CODEC).unwrap();
    let vm = "vmstudio-source";
    let action = vmstudio_domain::backend::Action::Checkpoint(file.clone());
    journal
        .begin(Intent {
            version: None,
            branch_child: None,
            checkpoint_id: Some(file.id().into()),
            vm: vm.into(),
            operation: Operation::Checkpoint,
            argv: vmstudio_backend_smolvm::codec::mutation_args(&action, vm),
            created_ms: 0,
        })
        .unwrap();
    assert!(catalog.list(&journal).unwrap()[0].creating);
    journal.clear(vm).unwrap();
    assert!(!catalog.list(&journal).unwrap()[0].creating);
    assert!(catalog.finish(file.id()).is_err());
    fs::write(file.path(), b"").unwrap();
    assert!(catalog.finish(file.id()).is_err());
    assert!(catalog.for_restore(file.id(), VERSION).is_err());
}

#[test]
fn vm_delete_checks_confirmed_ids_and_preserves_remaining_files_on_failure() {
    let root = Temp::new();
    let catalog = Catalog::new(root.0.clone(), &vmstudio_backend_smolvm::codec::CODEC);
    let journal = FileJournal::open(&root.0, &vmstudio_backend_smolvm::codec::CODEC).unwrap();
    let vm = "vmstudio-source";
    let unrelated = catalog
        .reserve("vmstudio-other", "other", VERSION, u64::MAX)
        .unwrap();
    fs::write(unrelated.path(), b"keep").unwrap();
    let empty = SourceCheckpoints::for_vm(vm, VERSION, &catalog.list(&journal).unwrap());
    assert!(empty.ids.is_empty());
    let mut files = Vec::new();
    for name in ["first", "second", "third"] {
        let file = catalog.reserve(vm, name, VERSION, u64::MAX).unwrap();
        fs::write(file.path(), b"saved").unwrap();
        files.push(file);
    }
    files.sort_by(|a, b| a.id().cmp(b.id()));
    catalog.finish(files[0].id()).unwrap();
    assert!(catalog
        .check_vm_delete(vm, VERSION, &empty.ids, &journal)
        .is_err());
    let group = SourceCheckpoints::for_vm(vm, VERSION, &catalog.list(&journal).unwrap());
    assert_eq!(group.ids.len(), 3);
    assert_eq!(group.known_bytes, 5);
    assert!(group.unknown_size);
    let mut stale = group.ids.clone();
    stale.remove(files[0].id());
    stale.insert(unrelated.id().to_string());
    assert!(catalog
        .check_vm_delete(vm, VERSION, &stale, &journal)
        .is_err());
    assert!(files.iter().all(|file| file.path().exists()));
    catalog
        .check_vm_delete(vm, VERSION, &group.ids, &journal)
        .unwrap();
    // A directory in place of the second file forces a reproducible unlink error.
    fs::remove_file(files[1].path()).unwrap();
    fs::create_dir(files[1].path()).unwrap();
    assert!(catalog
        .finish_vm_delete(vm, VERSION, &group.ids, &journal)
        .is_err());
    assert!(!files[0].path().exists());
    assert!(files[2].path().exists());
    let remaining = SourceCheckpoints::for_vm(vm, VERSION, &catalog.list(&journal).unwrap());
    assert_eq!(remaining.ids.len(), 2);
    fs::remove_dir(files[1].path()).unwrap();
    for id in remaining.ids {
        catalog.delete(&id, &journal).unwrap();
    }
    assert_eq!(catalog.list(&journal).unwrap().len(), 1);
    assert!(unrelated.path().exists());
}

#[test]
fn same_named_vm_in_another_version_keeps_its_checkpoint() {
    let root = Temp::new();
    let catalog = Catalog::new(root.0.clone(), &vmstudio_backend_smolvm::codec::CODEC);
    let journal = FileJournal::open(&root.0, &vmstudio_backend_smolvm::codec::CODEC).unwrap();
    let vm = "vmstudio-shared";
    let a = catalog.reserve(vm, "old", VERSION, u64::MAX).unwrap();
    let b = catalog.reserve(vm, "new", "1.37.7", u64::MAX).unwrap();
    for (file, bytes) in [(&a, &b"aaa"[..]), (&b, &b"bbbb"[..])] {
        fs::write(file.path(), bytes).unwrap();
        catalog.finish(file.id()).unwrap();
    }
    let rows = catalog.list(&journal).unwrap();
    let ours = SourceCheckpoints::for_vm(vm, VERSION, &rows);
    let theirs = SourceCheckpoints::for_vm(vm, "1.37.7", &rows);
    assert_eq!((ours.ids.len(), ours.known_bytes), (1, 3));
    assert!(catalog
        .check_vm_delete(vm, VERSION, &theirs.ids, &journal)
        .is_err());
    assert!(catalog
        .finish_vm_delete(vm, VERSION, &theirs.ids, &journal)
        .is_err());
    catalog
        .finish_vm_delete(vm, VERSION, &ours.ids, &journal)
        .unwrap();
    assert_eq!(fs::read(b.path()).unwrap(), b"bbbb");
    assert_eq!(catalog.list(&journal).unwrap()[0].entry.id, b.id());
}
