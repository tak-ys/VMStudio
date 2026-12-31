use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};
use vmstudio_app::templates::{Template, Templates};
use vmstudio_domain::validation::HostLimits;

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "vmstudio-tpl-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn load(&self) -> Templates {
        Templates::load(
            Some(self.0.clone()),
            HostLimits {
                logical_cpus: 4,
                physical_memory_mib: 8192,
            },
        )
    }
    fn path(&self) -> PathBuf {
        self.0.join("templates.json")
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn template(name: &str) -> Template {
    Template {
        storage_gib: None,
        overlay_gib: None,
        name: name.into(),
        image: "".into(),
        cpus: 2,
        memory_mib: 512,
        network: true,
        egress: Default::default(),
    }
}

#[test]
fn save_reload_rename_delete_and_validation() {
    let dir = Dir::new();
    let mut store = dir.load();
    store.add(template("  Linux  ")).unwrap();
    assert!(store.add(template("linux")).is_err());
    assert!(store.add(template(&"x".repeat(65))).is_err());
    let mut invalid = template("invalid");
    invalid.cpus = 5;
    assert!(store.add(invalid).is_err());
    let mut invalid = template("invalid");
    invalid.image = "./rootfs.tar".into();
    invalid.network = false;
    assert!(store.add(invalid).is_err());
    let saved = dir.load().entries().pop().unwrap().1.unwrap();
    let mut offline = template("Debian");
    offline.image = "debian:bookworm-slim".into();
    offline.network = false;
    store.add(offline).unwrap();
    let offline = dir
        .load()
        .entries()
        .into_iter()
        .find(|(name, _)| name == "Debian")
        .unwrap()
        .1
        .unwrap();
    assert_eq!(offline.image, "debian:bookworm-slim");
    assert!(!offline.network);
    store.remove(1).unwrap();
    assert_eq!(saved.name, "Linux");
    assert_eq!(
        (saved.cpus, saved.memory_mib, saved.network),
        (2, 512, true)
    );
    store.rename(0, "New").unwrap();
    assert_eq!(dir.load().entries()[0].0, "New");
    store.remove(0).unwrap();
    assert!(dir.load().entries().is_empty());
}
#[test]
fn preserve_out_of_range_unknown_fields_duplicates_and_overflow() {
    let dir = Dir::new();
    let mut invalid = json!(template("foreign"));
    invalid["memory_mib"] = json!(100000);
    invalid["extra"] = json!("retain");
    let mut rows = vec![
        json!(template("One")),
        json!(template(" ONE ")),
        invalid.clone(),
        json!(false),
    ];
    let write = |rows: &Vec<Value>| {
        fs::write(
            dir.path(),
            json!({"version":1,"templates":rows}).to_string(),
        )
        .unwrap()
    };
    write(&rows);
    let original = fs::read(dir.path()).unwrap();
    let mut store = dir.load();
    assert_eq!(
        store
            .entries()
            .iter()
            .map(|(_, x)| x.is_some())
            .collect::<Vec<_>>(),
        [true, false, false, false]
    );
    assert_eq!(original, fs::read(dir.path()).unwrap());
    store.add(template("Two")).unwrap();
    let current: Value = serde_json::from_slice(&fs::read(dir.path()).unwrap()).unwrap();
    assert_eq!(current["templates"][2], invalid);
    assert_eq!(current["templates"][3], false);
    rows = (0..51)
        .map(|i| json!(template(&format!("entry{i}"))))
        .collect();
    write(&rows);
    let mut store = dir.load();
    assert!(store.entries()[49].1.is_some());
    assert!(store.entries()[50].1.is_none());
    assert!(store.add(template("extra")).is_err());
}
#[test]
fn corrupt_and_unknown_version_backed_up_only_on_successful_staging() {
    for invalid in [
        b"broken".as_slice(),
        br#"{"version":2,"templates":[]}"#.as_slice(),
    ] {
        let dir = Dir::new();
        fs::write(dir.path(), invalid).unwrap();
        let mut store = dir.load();
        assert!(store.unreadable && store.entries().is_empty());
        let pending = dir.0.join("templates.pending");
        fs::create_dir(&pending).unwrap();
        assert!(store.add(template("first")).is_err());
        assert_eq!(fs::read(dir.path()).unwrap(), invalid);
        fs::remove_dir(pending).unwrap();
        store.add(template("first")).unwrap();
        let backup = fs::read_dir(&dir.0)
            .unwrap()
            .flatten()
            .find(|p| p.path().extension().is_some_and(|e| e == "bak"))
            .unwrap();
        assert_eq!(fs::read(backup.path()).unwrap(), invalid);
        assert!(!dir.load().unreadable);
    }
}
#[test]
fn interrupted_stage_and_stale_writer_preserve_the_published_file() {
    let dir = Dir::new();
    let mut first = dir.load();
    let mut stale = dir.load();
    first.add(template("first")).unwrap();
    fs::write(dir.0.join("templates.pending"), b"partial").unwrap();
    assert_eq!(dir.load().entries()[0].0, "first");
    assert!(stale.add(template("lost update")).is_err());
    assert_eq!(dir.load().entries().len(), 1);
}

#[cfg(windows)]
#[test]
fn failed_windows_replacement_keeps_saved_templates() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = Dir::new();
    let mut store = dir.load();
    store.add(template("original")).unwrap();
    let before = fs::read(dir.path()).unwrap();
    // Share reads and writes, but deny replacement of this open file.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(dir.path())
        .unwrap();
    assert!(store.rename(0, "change").is_err());
    assert_eq!(fs::read(dir.path()).unwrap(), before);
    assert_eq!(store.entries()[0].0, "original");
    drop(held);
    store.rename(0, "change").unwrap();
}

#[test]
fn legacy_template_uses_the_backend_defaults_independently_for_each_disk() {
    use vmstudio_domain::storage::DiskSizes;
    let defaults = DiskSizes {
        storage: 20,
        overlay: 10,
    };
    let dir = Dir::new();
    let path = dir.0.join("templates.json");
    let mut old = serde_json::to_value(template("legacy")).unwrap();
    assert!(old.get("storage_gib").is_none() && old.get("overlay_gib").is_none());
    let mut custom = old.clone();
    custom["name"] = "custom".into();
    custom["overlay_gib"] = 3.into();
    old["name"] = "old".into();
    fs::write(
        path,
        json!({"version":1,"templates":[old,custom]}).to_string(),
    )
    .unwrap();
    let entries = dir.load().entries();
    assert_eq!(
        entries[0].1.as_ref().unwrap().disk_sizes(defaults),
        defaults
    );
    assert_eq!(
        entries[1].1.as_ref().unwrap().disk_sizes(defaults),
        DiskSizes {
            storage: 20,
            overlay: 3
        }
    );
}

#[test]
fn mixed_registry_match_kinds_are_unavailable_on_reload() {
    use vmstudio_domain::egress::{Destination, HostMatch};
    let dir = Dir::new();
    let mut entry = template("mixed");
    entry.network = false;
    entry.egress.items.push("pypi".to_owned());
    entry
        .egress
        .destinations
        .push(Destination::new("pypi.org", HostMatch::WithSubdomains).unwrap());
    assert!(dir.load().add(entry.clone()).is_err());
    let raw = serde_json::to_vec(&json!({"version":1,"templates":[entry]})).unwrap();
    fs::write(dir.path(), &raw).unwrap();
    assert!(dir.load().entries()[0].1.is_none());
    assert_eq!(fs::read(dir.path()).unwrap(), raw);
}

#[test]
fn service_templates_store_ids_and_restore_their_exact_hosts() {
    let dir = Dir::new();
    let mut entry = template("packages");
    entry.network = false;
    entry.egress.items = ["claude-code", "codex", "github", "npm", "pypi", "crates-io"]
        .map(String::from)
        .to_vec();
    dir.load().add(entry.clone()).unwrap();
    let saved = dir.load().entries().pop().unwrap().1.unwrap();
    assert_eq!(entry.egress, saved.egress);
    assert_eq!(
        saved
            .egress
            .resolve(vmstudio_domain::egress::CATALOG)
            .unwrap()
            .len(),
        14
    );
    let json = fs::read_to_string(dir.path()).unwrap();
    assert!(!json.contains("api.anthropic.com"));
    assert!(!json.contains("releases.openai.com"));
    assert!(!json.contains("registry.npmjs.org"));
    assert!(!json.contains("github.com"));
}

#[test]
fn restricted_templates_validate_before_save_and_leave_invalid_rows_on_disk() {
    use vmstudio_domain::egress::{Destination, HostMatch};
    let dir = Dir::new();
    let mut entry = template("restricted");
    entry.network = false;
    entry
        .egress
        .destinations
        .push(Destination::new("example.org", HostMatch::Exact).unwrap());
    dir.load().add(entry.clone()).unwrap();
    let saved = dir.load().entries().pop().unwrap().1.unwrap();
    assert_eq!(saved.egress, entry.egress);
    entry.network = true;
    assert!(dir.load().add(entry.clone()).is_err());
    entry.network = false;
    entry.egress.items.push("unknown-service".into());
    let raw = serde_json::to_vec(&json!({"version":1,"templates":[entry]})).unwrap();
    fs::write(dir.path(), &raw).unwrap();
    assert!(dir.load().entries()[0].1.is_none());
    assert_eq!(
        dir.load().unavailable_network_item(0),
        Some("unknown-service")
    );
    assert_eq!(fs::read(dir.path()).unwrap(), raw);
}

#[test]
fn malformed_hosts_are_never_usable_as_template_destinations() {
    use vmstudio_domain::egress::{Destination, HostMatch};
    for host in ["*.example.org", "=example.org", "192.0.2.1", "2001:db8::1"] {
        for kind in [HostMatch::Exact, HostMatch::WithSubdomains] {
            let dir = Dir::new();
            let mut entry = template("malformed");
            entry.network = false;
            entry.egress.destinations.push(Destination {
                host: host.into(),
                kind,
            });
            assert!(dir.load().add(entry.clone()).is_err());
            let raw = serde_json::to_vec(&json!({"version":1,"templates":[entry]})).unwrap();
            fs::write(dir.path(), &raw).unwrap();
            assert!(dir.load().entries()[0].1.is_none());
            assert_eq!(fs::read(dir.path()).unwrap(), raw);
        }
    }
}
