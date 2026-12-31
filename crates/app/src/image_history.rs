use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub vm: String,
    pub version: String,
    pub image: Option<String>,
    pub created_ms: u64,
    pub boot_ms: Option<u64>,
}

/// Matches smolvm 1.35.4's registry, namespace and tag defaults for validated references.
pub fn canonical(image: &str) -> String {
    let image = image
        .strip_prefix("index.docker.io/")
        .map(|path| format!("docker.io/{path}"))
        .unwrap_or_else(|| image.to_owned());
    let (tagged, digest) = image
        .split_once('@')
        .map_or((image.as_str(), None), |(s, d)| (s, Some(d)));
    let (name, tag) = tagged
        .rsplit_once(':')
        .filter(|(_, t)| !t.contains('/'))
        .map_or((tagged, "latest"), |(n, t)| (n, t));
    let (registry, path) = name
        .split_once('/')
        .filter(|(r, _)| r.contains(['.', ':']))
        .unwrap_or(("docker.io", name));
    let namespace = if registry == "docker.io" && !path.contains('/') {
        "library/"
    } else {
        ""
    };
    let suffix = digest.map_or_else(|| format!(":{tag}"), |d| format!("@{d}"));
    format!("{registry}/{namespace}{path}{suffix}")
}

pub fn creation_id() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Default, Deserialize, Serialize)]
struct Records {
    entries: Vec<Entry>,
}

fn read(dir: &Path) -> io::Result<Records> {
    match fs::read(dir.join("image-history.json")) {
        Ok(bytes) => {
            let records: Records = serde_json::from_slice(&bytes)?;
            if records.entries.iter().all(|row| {
                vmstudio_domain::backend::CheckpointFile::valid_id(&row.id)
                    && row
                        .image
                        .as_deref()
                        .is_none_or(vmstudio_domain::image::valid_registry_image)
            }) {
                Ok(records)
            } else {
                Err(io::ErrorKind::InvalidData.into())
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Records::default()),
        Err(e) => Err(e),
    }
}

#[derive(Default)]
pub struct History {
    dir: Option<PathBuf>,
    records: Records,
}

impl History {
    pub fn open(dir: PathBuf) -> Self {
        Self {
            records: read(&dir).unwrap_or_default(),
            dir: Some(dir),
        }
    }

    pub fn candidates(&self) -> Vec<Entry> {
        let mut entries: Vec<_> = self.records.entries.iter().collect();
        entries.sort_by_key(|r| {
            std::cmp::Reverse((
                r.boot_ms.is_some(),
                r.boot_ms.unwrap_or(r.created_ms),
                r.created_ms,
            ))
        });
        let mut seen = BTreeSet::new();
        entries
            .into_iter()
            .filter(|r| seen.insert(&r.image))
            .take(20)
            .cloned()
            .collect()
    }

    pub fn created(&mut self, entry: Entry) {
        self.update(|rows| {
            if !rows.iter().any(|r| r.id == entry.id) {
                rows.push(entry);
            }
        });
    }

    pub fn booted(&mut self, version: &str, vm: &str, id: &str, now: u64) {
        self.update(|rows| {
            if let Some(entry) = rows
                .iter_mut()
                .find(|r| r.version == version && r.vm == vm && r.id == id)
            {
                entry.boot_ms = Some(now);
            }
        });
    }

    pub fn forget(&mut self, image: Option<&str>) {
        self.update(|rows| rows.retain(|r| r.image.as_deref() != image));
    }

    fn update(&mut self, edit: impl FnOnce(&mut Vec<Entry>)) {
        let Some(dir) = &self.dir else {
            edit(&mut self.records.entries);
            return;
        };
        let save = || -> io::Result<Records> {
            fs::create_dir_all(dir)?;
            let lock = File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(dir.join("image-history.lock"))?;
            lock.try_lock()?;
            let mut records = read(dir)?;
            edit(&mut records.entries);
            let pending = dir.join("image-history.pending");
            let mut file = File::create(&pending)?;
            file.write_all(&serde_json::to_vec(&records)?)?;
            file.sync_all()?;
            drop(file);
            vmstudio_journal::replace_file(&pending, &dir.join("image-history.json"))?;
            Ok(records)
        };
        self.records = save().unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_keys_preserve_digests_tags_and_registry_ports() {
        for reference in ["alpine", "alpine:latest", "index.docker.io/library/alpine"] {
            assert_eq!(canonical(reference), "docker.io/library/alpine:latest");
        }
        assert_eq!(canonical("org/img:RC"), "docker.io/org/img:RC");
        assert_eq!(
            canonical("registry.example:5000/a:RC"),
            "registry.example:5000/a:RC"
        );
        assert_eq!(
            canonical("org/img:tag@sha256:abcd"),
            "docker.io/org/img@sha256:abcd"
        );
    }

    #[test]
    fn merge_writes_and_forget_by_image_survive_reopen() {
        let dir = std::env::temp_dir().join(format!("vmstudio-history-{}", creation_id().unwrap()));
        let mut one = History::open(dir.clone());
        let mut two = History::open(dir.clone());
        for i in 0..22 {
            let row = Entry {
                id: format!("{i:032x}"),
                vm: format!("vmstudio-{i}"),
                version: "1.35.4".into(),
                image: Some(format!("registry.example/images/i{i}:latest")),
                created_ms: i,
                boot_ms: None,
            };
            if i % 2 == 0 {
                one.created(row);
            } else {
                two.created(row);
            }
        }
        let mut loaded = History::open(dir.clone());
        loaded.booted("1.37.7", "vmstudio-0", &format!("{:032x}", 0), 100);
        assert!(loaded.candidates().iter().all(|r| r.boot_ms.is_none()));
        loaded.booted("1.35.4", "vmstudio-0", &format!("{:032x}", 0), 100);
        let entries = loaded.candidates();
        assert_eq!(entries.len(), 20);
        assert_eq!(entries[0].created_ms, 0);
        assert_eq!(entries[1].created_ms, 21);
        one.forget(entries[0].image.as_deref());
        assert!(History::open(dir.clone())
            .candidates()
            .iter()
            .all(|r| r.boot_ms.is_none()));
        fs::write(dir.join("image-history.json"), b"broken").unwrap();
        loaded.forget(None);
        assert!(loaded.candidates().is_empty());
        assert_eq!(fs::read(dir.join("image-history.json")).unwrap(), b"broken");
        fs::remove_dir_all(dir).unwrap();
    }
}
