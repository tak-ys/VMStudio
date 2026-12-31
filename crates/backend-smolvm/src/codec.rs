use vmstudio_domain::{
    backend::{Action, BackendCodec, Capabilities, CheckpointFile},
    Operation, State,
};
pub const DEFAULT_STORAGE_GIB: u64 = 20;
pub const DEFAULT_OVERLAY_GIB: u64 = 10;

pub struct SmolvmCodec;
pub const CODEC: SmolvmCodec = SmolvmCodec;
pub const CAPABILITIES: Capabilities = Capabilities {
    branch: true,
    disk_sizes: Some(vmstudio_domain::storage::DiskSizes {
        storage: DEFAULT_STORAGE_GIB,
        overlay: DEFAULT_OVERLAY_GIB,
    }),
    network_change: true,
    checkpoint: true,
};
// Both the live backend (scoped) and historical simulator records (unscoped)
// persist the same subcommand. No executable or filesystem access is needed.
fn subcommand(argv: &[String]) -> &[String] {
    match argv {
        [flag, _, args @ ..] if flag == "--state-dir" => args,
        args => args,
    }
}

impl BackendCodec for SmolvmCodec {
    fn valid_name(&self, name: &str) -> bool {
        valid_vm_name(name)
    }

    fn disk_targets(
        &self,
        vm: &str,
        argv: &[String],
    ) -> Option<vmstudio_domain::storage::DiskChanges> {
        let [machine, update, flag, name, rest @ ..] = subcommand(argv) else {
            return None;
        };
        if machine != "machine"
            || update != "update"
            || flag != "--name"
            || name != vm
            || rest.is_empty()
        {
            return None;
        }
        let mut sizes = vmstudio_domain::storage::DiskChanges::default();
        let mut args = rest.iter();
        while let Some(flag) = args.next() {
            let dest = match flag.as_str() {
                "--storage" => &mut sizes.storage,
                "--overlay" => &mut sizes.overlay,
                _ => return None,
            };
            let value = args.next()?.parse::<u64>().ok()?;
            if !(1..=vmstudio_domain::storage::MAX_GIB).contains(&value)
                || dest.replace(value).is_some()
            {
                return None;
            }
        }
        Some(sizes)
    }

    fn destination_changes(&self, vm: &str, argv: &[String]) -> Option<Vec<(String, bool)>> {
        let [machine, verb, flag, name, changes @ ..] = subcommand(argv) else {
            return None;
        };
        if machine != "machine"
            || verb != "update"
            || flag != "--name"
            || name != vm
            || changes.is_empty()
        {
            return None;
        }
        changes
            .iter()
            .map(|arg| {
                if let Some(host) = arg.strip_prefix("--remove-allow-host=") {
                    Some((host.to_owned(), true))
                } else if let Some(host) = arg.strip_prefix("--allow-host-pattern=") {
                    Some((format!("={host}"), false))
                } else {
                    arg.strip_prefix("--allow-host=")
                        .map(|host| (host.to_owned(), false))
                }
            })
            .collect()
    }

    fn network_target(&self, vm: &str, argv: &[String]) -> Option<bool> {
        let [machine, verb, name_flag, name, target] = subcommand(argv) else {
            return None;
        };
        if machine != "machine" || verb != "update" || name_flag != "--name" || name != vm {
            return None;
        }
        match target.as_str() {
            "--net" => Some(true),
            "--no-net" => Some(false),
            _ => None,
        }
    }

    fn checkpoint_reference_matches(
        &self,
        vm: &str,
        operation: Operation,
        argv: &[String],
        id: Option<&str>,
    ) -> bool {
        let args = subcommand(argv);
        let (verb, flag) = match operation {
            Operation::Checkpoint => ("checkpoint", "-o"),
            Operation::Create if args.iter().any(|arg| arg == "--from") => ("create", "--from"),
            _ => return id.is_none(),
        };
        let Some(id) = id.filter(|id| CheckpointFile::valid_id(id)) else {
            return false;
        };
        let [machine, command, name_flag, name, file_flag, file] = args else {
            return false;
        };
        machine == "machine"
            && command == verb
            && name_flag == "--name"
            && name == vm
            && file_flag == flag
            && file
                .rsplit(['/', '\\'])
                .next()
                .and_then(|name| name.strip_suffix(".checkpoint"))
                == Some(id)
    }
}
/// smolvm 1.18.0 persisted name, src/data/mod.rs::validate_vm_name.
pub fn valid_vm_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=128).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && !bytes.ends_with(b"-")
        && !name.contains("--")
}

/// Interpret a row that exists in a successful inventory response.
pub fn parse_state(value: Option<&str>) -> State {
    match value {
        Some("stopped" | "created") => State::Stopped,
        Some("frozen") => State::Frozen,
        Some("running") => State::Running,
        _ => State::Unknown,
    }
}

fn allow_argument(d: &vmstudio_domain::egress::Destination) -> String {
    let flag = match d.kind {
        vmstudio_domain::egress::HostMatch::Exact => "--allow-host-pattern",
        vmstudio_domain::egress::HostMatch::WithSubdomains => "--allow-host",
    };
    format!("{flag}={}", d.host)
}

pub fn mutation_args(action: &Action, vm: &str) -> Vec<String> {
    let verb = match action.operation() {
        Operation::Checkpoint => "checkpoint",
        Operation::SetNetwork | Operation::GrowDisks => "update",
        Operation::Branch => "branch",
        Operation::Start => "start",
        Operation::Stop => "stop",
        Operation::Delete => "delete",
        Operation::Create => "create",
    };
    if let Action::Branch { child } = action {
        return [
            "machine",
            verb,
            "--from",
            vm,
            "--name",
            child,
            "--freeze-source",
        ]
        .map(String::from)
        .to_vec();
    }
    let mut argv = ["machine", verb, "--name", vm].map(String::from).to_vec();
    match action {
        Action::Checkpoint(file) => argv.extend([
            "-o".into(),
            file.path().to_str().expect("validated path").to_owned(),
        ]),
        Action::CreateFrom(file) => argv.extend([
            "--from".into(),
            file.path().to_str().expect("validated path").to_owned(),
        ]),
        Action::Create {
            creation_id,
            image,
            cpus,
            memory_mib,
            disks,
            network,
            destinations,
        } => {
            if let Some(id) = creation_id {
                argv.extend(["--label".into(), format!("vmstudio.creation-id={id}")]);
            }
            if let Some(image) = image {
                argv.extend(["--image".into(), image.clone()]);
            }
            argv.extend([
                "--cpus".into(),
                cpus.to_string(),
                "--mem".into(),
                memory_mib.to_string(),
            ]);
            if *network {
                argv.push("--net".into());
            }
            if !destinations.is_empty() {
                argv.extend(destinations.iter().map(allow_argument));
                argv.push("--block-private".into());
            }
            if let Some(n) = disks.storage.filter(|n| *n != DEFAULT_STORAGE_GIB) {
                argv.extend(["--storage".into(), n.to_string()]);
            }
            if let Some(n) = disks.overlay.filter(|n| *n != DEFAULT_OVERLAY_GIB) {
                argv.extend(["--overlay".into(), n.to_string()]);
            }
        }
        Action::GrowDisks { before, after } => {
            if after.storage != before.storage {
                argv.extend(["--storage".into(), after.storage.to_string()]);
            }
            if after.overlay != before.overlay {
                argv.extend(["--overlay".into(), after.overlay.to_string()]);
            }
        }
        Action::EditDestination { changes, .. } => argv.extend(changes.iter().map(|change| {
            if change.remove {
                format!("--remove-allow-host={}", change.destination.host)
            } else {
                allow_argument(&change.destination)
            }
        })),
        Action::SetNetwork(on) => argv.push(if *on { "--net" } else { "--no-net" }.into()),
        Action::Start => argv.push("--branchable".into()),
        Action::ConfirmedDelete => argv.push("--force".into()),
        _ => {}
    }
    argv
}
