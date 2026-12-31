pub mod codec;
mod diagnostic;
use codec::valid_vm_name;
pub use diagnostic::diagnostic;
use serde::Deserialize;
use std::collections::BTreeMap;
use vmstudio_domain::{DiskLimit, ListError, State};

#[cfg(any(windows, test))]
mod cli;
pub mod events;
mod usage;
pub use usage::Usage;
pub use vmstudio_domain::diagnostic::{CliDiagnostic, Diagnostics};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Smolvm, UsageClient};

#[derive(Debug, Deserialize)]
pub struct Machine {
    pub name: String,
    #[serde(default)]
    pub state: serde_json::Value,
    #[serde(default)]
    pub network: serde_json::Value,
    #[serde(default, deserialize_with = "present")]
    allowed_hosts: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "present")]
    allowed_cidrs: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "present")]
    block_private: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "present")]
    credentials: Option<serde_json::Value>,
    #[serde(default)]
    pub branchable: serde_json::Value,
    #[serde(default, deserialize_with = "parent_machine")]
    pub parent_machine: vmstudio_domain::Parent,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub labels: serde_json::Value,
    pub cpus: u32,
    pub memory_mib: u64,
    #[serde(default, deserialize_with = "storage_limit")]
    pub storage_gb: DiskLimit,
    #[serde(default, deserialize_with = "overlay_limit")]
    pub overlay_gb: DiskLimit,
}

// Preserve explicit null separately from an omitted optional setting.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(d).map(Some)
}

fn storage_limit<'de, D: serde::Deserializer<'de>>(d: D) -> Result<DiskLimit, D::Error> {
    disk_limit(d, codec::DEFAULT_STORAGE_GIB)
}

fn overlay_limit<'de, D: serde::Deserializer<'de>>(d: D) -> Result<DiskLimit, D::Error> {
    disk_limit(d, codec::DEFAULT_OVERLAY_GIB)
}

fn disk_limit<'de, D: serde::Deserializer<'de>>(d: D, default: u64) -> Result<DiskLimit, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(if value.is_null() {
        DiskLimit::VersionDefault(default)
    } else {
        value
            .as_u64()
            .filter(|n| *n > 0)
            .map_or(DiskLimit::Unknown, DiskLimit::Explicit)
    })
}

fn parent_machine<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<vmstudio_domain::Parent, D::Error> {
    use vmstudio_domain::Parent;
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Null => Parent::Root,
        serde_json::Value::String(name) if valid_vm_name(&name) => Parent::Machine(name),
        _ => Parent::Unknown,
    })
}

fn string_list(field: Option<serde_json::Value>) -> Option<Vec<String>> {
    serde_json::from_value(field?).ok()
}

impl Machine {
    pub fn network_setting(&self) -> vmstudio_domain::NetworkSetting {
        use vmstudio_domain::NetworkSetting;
        let Some(enabled) = self.network.as_bool() else {
            return NetworkSetting::Unknown;
        };
        let restrictions = [
            &self.allowed_hosts,
            &self.allowed_cidrs,
            &self.block_private,
        ];
        for field in restrictions.iter().filter_map(|field| field.as_ref()) {
            if !field
                .as_array()
                .is_some_and(|items| items.iter().all(serde_json::Value::is_string))
            {
                return NetworkSetting::Unknown;
            }
        }
        let has_bindings = match &self.credentials {
            None => false,
            Some(serde_json::Value::Array(items)) => !items.is_empty(),
            _ => return NetworkSetting::Unknown,
        };
        if restrictions.iter().any(|field| field.is_some()) || has_bindings {
            if enabled {
                NetworkSetting::Configured
            } else {
                NetworkSetting::Unknown
            }
        } else {
            NetworkSetting::Plain(enabled)
        }
    }

    pub fn into_details(self) -> vmstudio_domain::MachineDetails {
        let network = self.network_setting();
        vmstudio_domain::MachineDetails {
            storage: self.storage_gb,
            overlay: self.overlay_gb,
            parent: self.parent_machine,
            image: self.image,
            creation_id: self.labels["vmstudio.creation-id"]
                .as_str()
                .filter(|id| vmstudio_domain::backend::CheckpointFile::valid_id(id))
                .map(str::to_owned),
            branchable: self.branchable.as_bool() == Some(true),
            network_rules: vmstudio_domain::egress::NetworkRules {
                hosts: string_list(self.allowed_hosts),
                cidrs: string_list(self.allowed_cidrs),
                private_exceptions: string_list(self.block_private),
                bindings: self.credentials.map(|value| value.to_string()),
            },
            network,
            resources: Some((self.cpus, self.memory_mib)),
            created: self.state.as_str() == Some("created"),
            unknown_reason: (self.state.as_str() == Some("unreachable"))
                .then_some(vmstudio_domain::UnknownReason::Unreachable),
        }
    }

    pub fn display(&self) -> State {
        codec::parse_state(self.state.as_str())
    }
}

pub fn parse_inventory(
    code: i32,
    truncated: bool,
    bytes: &[u8],
) -> Result<BTreeMap<String, Machine>, ListError> {
    if code != 0 {
        return Err(ListError::NonzeroExit);
    }
    if truncated {
        return Err(ListError::BadJson);
    }
    let rows: Vec<Machine> = serde_json::from_slice(bytes).map_err(|_| ListError::BadJson)?;
    let mut result = BTreeMap::new();
    for row in rows {
        if !valid_vm_name(&row.name) || result.insert(row.name.clone(), row).is_some() {
            return Err(ListError::BadJson);
        }
    }
    Ok(result)
}
pub const LEGACY_VERSION: &str = "1.35.4";

/// A version used in a directory component or a persisted identity must be canonical.
pub fn valid_version(number: &str) -> bool {
    let mut parts = number.split('.');
    for _ in 0..3 {
        let Some(part) = parts.next() else {
            return false;
        };
        if (part.len() > 1 && part.starts_with('0'))
            || !part.bytes().all(|b| b.is_ascii_digit())
            || part.parse::<u16>().is_err()
        {
            return false;
        }
    }
    parts.next().is_none()
}

pub fn reported_version(bytes: &[u8]) -> Option<&str> {
    let line = bytes
        .strip_suffix(b"\r\n")
        .or_else(|| bytes.strip_suffix(b"\n"))
        .unwrap_or(bytes);
    let number = std::str::from_utf8(line.strip_prefix(b"smolvm ")?).ok()?;
    valid_version(number).then_some(number)
}

pub fn version_root(
    app_dir: &std::path::Path,
    version: &str,
) -> std::io::Result<std::path::PathBuf> {
    if !app_dir.is_absolute() || !valid_version(version) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(if version == LEGACY_VERSION {
        app_dir.join("smolvm")
    } else {
        app_dir.join("vm").join(version)
    })
}

pub fn journal_scope_matches(
    app_dir: &std::path::Path,
    version: Option<&str>,
    argv: &[String],
) -> bool {
    let [flag, path, args @ ..] = argv else {
        return false;
    };
    flag == "--state-dir"
        && !args
            .iter()
            .any(|arg| arg == "--state-dir" || arg.starts_with("--state-dir="))
        && version_root(app_dir, version.unwrap_or(LEGACY_VERSION))
            .is_ok_and(|root| root.as_os_str() == std::ffi::OsStr::new(path))
}

#[cfg(test)]
mod storage_tests {
    use super::*;

    #[test]
    fn storage_and_journal_use_the_same_version_scope() {
        let app = std::env::temp_dir().join("VMStudio");
        for (version, relative) in [
            ("1.35.4", "smolvm"),
            ("1.46.5", "vm/1.46.5"),
            ("1.47.0", "vm/1.47.0"),
        ] {
            let path = version_root(&app, version).unwrap();
            assert_eq!(path, app.join(relative));
            let args = ["--state-dir".to_owned(), path.to_str().unwrap().to_owned()];
            assert!(journal_scope_matches(&app, Some(version), &args));
            assert_eq!(
                journal_scope_matches(&app, None, &args),
                version == LEGACY_VERSION
            );
            assert_eq!(
                journal_scope_matches(&app, Some("1.46.5"), &args),
                version == "1.46.5"
            );
        }
        assert!(version_root(&app, "../1.46.5").is_err());
    }
}
