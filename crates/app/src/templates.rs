use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use vmstudio_domain::{image::valid_registry_image, validation::HostLimits};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TemplateError {
    DiskRange,
    InvalidImage,
    InvalidDestinations,
    HostLimits,
    Read,
    Write,
    NameLength,
    DuplicateName,
    Capacity,
    CannotEdit,
    Missing,
    Locked,
    Changed,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Template {
    pub name: String,
    pub image: String,
    pub cpus: u32,
    pub memory_mib: u64,
    pub network: bool,
    #[serde(
        default,
        skip_serializing_if = "vmstudio_domain::egress::EgressSelection::is_empty"
    )]
    pub egress: vmstudio_domain::egress::EgressSelection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_gib: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay_gib: Option<u64>,
}
impl Template {
    pub fn disk_sizes(
        &self,
        defaults: vmstudio_domain::storage::DiskSizes,
    ) -> vmstudio_domain::storage::DiskSizes {
        vmstudio_domain::storage::DiskSizes {
            storage: self.storage_gib.unwrap_or(defaults.storage),
            overlay: self.overlay_gib.unwrap_or(defaults.overlay),
        }
    }

    fn validate(&self, limits: HostLimits) -> Result<(), TemplateError> {
        if !self.egress.valid(self.network) {
            return Err(TemplateError::InvalidDestinations);
        }
        if [self.storage_gib, self.overlay_gib]
            .into_iter()
            .flatten()
            .any(|n| !(1..=vmstudio_domain::storage::MAX_GIB).contains(&n))
        {
            return Err(TemplateError::DiskRange);
        }
        if !self.image.is_empty() && !valid_registry_image(&self.image) {
            return Err(TemplateError::InvalidImage);
        }
        limits
            .validate(self.cpus, self.memory_mib)
            .map_err(|_| TemplateError::HostLimits)
    }
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn name_of(row: &Value) -> &str {
    row["name"].as_str().unwrap_or("").trim()
}
fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.chars().count())
}

pub struct Templates {
    path: Option<PathBuf>,
    original: Option<Vec<u8>>,
    rows: Vec<Value>,
    limits: HostLimits,
    pub unreadable: bool,
}
impl Templates {
    pub fn load(dir: Option<PathBuf>, limits: HostLimits) -> Self {
        let path = dir.map(|p| p.join("templates.json"));
        let mut store = Self {
            path,
            original: None,
            rows: Vec::new(),
            limits,
            unreadable: false,
        };
        let Ok(bytes) = store
            .path
            .as_deref()
            .ok_or(())
            .and_then(|p| read(p).map_err(|_| ()))
        else {
            store.unreadable = true;
            return store;
        };
        store.original = bytes;
        if let Some(raw) = &store.original {
            match serde_json::from_slice::<Value>(raw)
                .ok()
                .filter(|v| v["version"].as_u64() == Some(1))
                .and_then(|mut v| v.get_mut("templates")?.as_array_mut().map(std::mem::take))
            {
                Some(rows) => store.rows = rows,
                None => store.unreadable = true,
            }
        }
        store
    }
    pub fn unavailable_network_item(&self, index: usize) -> Option<&str> {
        self.rows
            .get(index)?
            .get("egress")?
            .get("items")?
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .find(|id| {
                !vmstudio_domain::egress::CATALOG
                    .iter()
                    .any(|item| item.id == *id && item.selectable())
            })
    }
    pub fn entries(&self) -> Vec<(String, Option<Template>)> {
        let mut seen = HashSet::new();
        self.rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let name = name_of(row);
                let first = seen.insert(name.to_lowercase());
                let entry = serde_json::from_value::<Template>(row.clone())
                    .ok()
                    .filter(|t| {
                        i < 50 && first && valid_name(name) && t.validate(self.limits).is_ok()
                    });
                (name.to_owned(), entry)
            })
            .collect()
    }
    fn check_name(&self, name: &str, skip: Option<usize>) -> Result<(), TemplateError> {
        if !valid_name(name) {
            return Err(TemplateError::NameLength);
        }
        if self
            .rows
            .iter()
            .enumerate()
            .any(|(i, r)| Some(i) != skip && name_of(r).to_lowercase() == name.to_lowercase())
        {
            return Err(TemplateError::DuplicateName);
        }
        Ok(())
    }
    pub fn add(&mut self, mut entry: Template) -> Result<(), TemplateError> {
        if self.rows.len() >= 50 {
            return Err(TemplateError::Capacity);
        }
        entry.name = entry.name.trim().to_owned();
        self.check_name(&entry.name, None)?;
        entry.validate(self.limits)?;
        let mut rows = self.rows.clone();
        rows.push(json!(entry));
        self.save(rows)
    }
    pub fn rename(&mut self, index: usize, name: &str) -> Result<(), TemplateError> {
        let name = name.trim();
        self.check_name(name, Some(index))?;
        let mut rows = self.rows.clone();
        rows.get_mut(index)
            .and_then(Value::as_object_mut)
            .ok_or(TemplateError::CannotEdit)?
            .insert("name".into(), json!(name));
        self.save(rows)
    }
    pub fn remove(&mut self, index: usize) -> Result<(), TemplateError> {
        if index >= self.rows.len() {
            return Err(TemplateError::Missing);
        }
        let mut rows = self.rows.clone();
        rows.remove(index);
        self.save(rows)
    }
    fn save(&mut self, rows: Vec<Value>) -> Result<(), TemplateError> {
        let path = self.path.as_ref().ok_or(TemplateError::Write)?;
        let dir = path.parent().ok_or(TemplateError::Write)?;
        fs::create_dir_all(dir).map_err(|_| TemplateError::Write)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("templates.lock"))
            .map_err(|_| TemplateError::Write)?;
        lock.try_lock().map_err(|_| TemplateError::Locked)?;
        if read(path).map_err(|_| TemplateError::Read)? != self.original {
            return Err(TemplateError::Changed);
        }
        let bytes = serde_json::to_vec_pretty(&json!({"version":1,"templates":rows}))
            .map_err(|_| TemplateError::Write)?;
        let pending = dir.join("templates.pending");
        let mut file = File::create(&pending).map_err(|_| TemplateError::Write)?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| TemplateError::Write)?;
        drop(file);
        if self.unreadable {
            if let Some(original) = &self.original {
                let ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| TemplateError::Write)?
                    .as_millis();
                let mut backup = File::create_new(dir.join(format!("templates-{ms}.bak")))
                    .map_err(|_| TemplateError::Write)?;
                backup
                    .write_all(original)
                    .and_then(|()| backup.sync_all())
                    .map_err(|_| TemplateError::Write)?;
            }
        }
        vmstudio_journal::replace_file(&pending, path).map_err(|_| TemplateError::Write)?;
        self.rows = rows;
        self.original = Some(bytes);
        self.unreadable = false;
        Ok(())
    }
}
