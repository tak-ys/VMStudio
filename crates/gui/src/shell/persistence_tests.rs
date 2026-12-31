use std::{
    fs,
    path::{Path, PathBuf},
};
use vmstudio_app::{
    checkpoints::Catalog,
    templates::{Template, Templates},
};
use vmstudio_domain::{validation::HostLimits, Operation};
use vmstudio_journal::{FileJournal, Intent, Journal};

const ID: &str = "0123456789abcdef0123456789abcdef";
const USER_NAME: &str = "検証用 — keep this name";
const VM: &str = "vmstudio-i18n";
const LIMITS: HostLimits = HostLimits {
    logical_cpus: 4,
    physical_memory_mib: 8192,
};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_records(root: &Path) {
    let codec = &vmstudio_backend_smolvm::codec::CODEC;
    let mut journal = FileJournal::open(root, codec).unwrap();
    journal
        .begin(Intent {
            version: None,
            vm: VM.into(),
            branch_child: None,
            checkpoint_id: None,
            operation: Operation::Start,
            created_ms: 123,
            argv: ["machine", "start", "--name", VM, "--branchable"]
                .map(String::from)
                .into(),
        })
        .unwrap();
    let mut templates = Templates::load(Some(root.into()), LIMITS);
    templates
        .add(Template {
            name: USER_NAME.into(),
            cpus: 2,
            memory_mib: 512,
            network: false,
            egress: Default::default(),
            image: "alpine:3.20".into(),
            storage_gib: None,
            overlay_gib: Some(2),
        })
        .unwrap();
    // Start from the same persisted ID, timestamp and backend result in both languages.
    let catalog = Catalog::new(root.into(), codec);
    fs::create_dir(catalog.directory()).unwrap();
    fs::write(
        catalog.directory().join("checkpoints.json"),
        serde_json::to_vec(
            &serde_json::json!({"version":1,"entries":[{"id":ID,"name":"before","source":VM,
        "created":"2026-11-28T00:00:00.000Z","version":"1.35.4","bytes":null,"sha256":null}]}),
        )
        .unwrap(),
    )
    .unwrap();
    catalog.rename(ID, USER_NAME).unwrap();
}

fn check_records(root: &Path) {
    let codec = &vmstudio_backend_smolvm::codec::CODEC;
    let journal = FileJournal::open(root, codec).unwrap();
    assert_eq!(journal.records().unwrap()[0].intent.vm, VM);
    let entries = Templates::load(Some(root.into()), LIMITS).entries();
    assert_eq!(entries[0].1.as_ref().unwrap().name, USER_NAME);
    let catalog = Catalog::new(root.into(), codec);
    assert_eq!(catalog.list(&journal).unwrap()[0].entry.name, USER_NAME);
}

#[test]
fn language_does_not_change_store_bytes_or_prevent_reopening() {
    use slint::ComponentHandle;
    let ui = super::visual_states::offscreen_shell();
    let text = ui.global::<super::Messages>();
    let path = std::env::temp_dir().join(format!("vmstudio-i18n-records-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let root = Temp(path);
    let en = root.0.join("en");
    let ja = root.0.join("ja");
    slint::select_bundled_translation("").unwrap();
    assert_eq!(text.invoke_status_running(), "Running");
    write_records(&en);
    slint::select_bundled_translation("ja").unwrap();
    assert_eq!(text.invoke_status_running(), "実行中");
    check_records(&en);
    write_records(&ja);
    slint::select_bundled_translation("").unwrap();
    check_records(&ja);
    for file in [
        "journal.jsonl",
        "templates.json",
        "checkpoints/checkpoints.json",
    ] {
        assert_eq!(
            fs::read(en.join(file)).unwrap(),
            fs::read(ja.join(file)).unwrap(),
            "{file}"
        );
    }
}
