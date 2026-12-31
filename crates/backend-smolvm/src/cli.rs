use crate::codec::valid_vm_name;
use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
};
use vmstudio_domain::backend::Action;

pub(super) enum Invocation<'a> {
    Version,
    Inventory,
    #[cfg(windows)]
    CreateHelp,
    Stats(&'a str),
    EgressEvents(&'a str),
    Status(&'a str),
    Mutation(&'a str, &'a Action),
    Terminal(&'a str),
}

/// The executable is private so every launch goes through the state-dir prefix.
#[derive(Clone)]
pub(super) struct Cli {
    exe: PathBuf,
    state_dir: PathBuf,
}

pub(super) fn app_directory(local_app_data: Option<PathBuf>) -> io::Result<PathBuf> {
    let local = local_app_data.filter(|p| p.is_absolute()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "absolute LOCALAPPDATA required",
        )
    })?;
    Ok(local.join("VMStudio"))
}

impl Cli {
    fn new(exe: &Path, state_dir: PathBuf) -> io::Result<Self> {
        if !exe.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "absolute smolvm path required",
            ));
        }
        Ok(Self {
            exe: exe.canonicalize()?,
            state_dir,
        })
    }

    pub(super) fn for_version(exe: &Path, app: &Path, version: &str) -> io::Result<Self> {
        Self::new(exe, crate::version_root(app, version)?)
    }
    #[cfg(windows)]
    pub(super) fn version_probe(exe: &Path, app: &Path) -> io::Result<Command> {
        Self::new(exe, app.join("version-probe"))?.command(Invocation::Version)
    }

    pub(super) fn command(&self, invocation: Invocation<'_>) -> io::Result<Command> {
        let mut command = Command::new(&self.exe);
        command.arg("--state-dir").arg(&self.state_dir);
        match invocation {
            Invocation::Version => command.arg("--version"),
            #[cfg(windows)]
            Invocation::CreateHelp => command.args(["machine", "create", "--help"]),
            Invocation::Inventory => command.args(["machine", "ls", "--json"]),
            Invocation::Mutation(vm, _)
            | Invocation::Terminal(vm)
            | Invocation::Stats(vm)
            | Invocation::EgressEvents(vm)
            | Invocation::Status(vm)
                if !valid_vm_name(vm) =>
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid VM name",
                ));
            }
            Invocation::Status(vm) => command.args(["machine", "status", "--name", vm, "--json"]),
            Invocation::Mutation(vm, Action::Branch { child })
                if !valid_vm_name(child) || child == vm =>
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid branch target",
                ));
            }
            Invocation::Mutation(vm, action) => {
                command.args(crate::codec::mutation_args(action, vm))
            }
            Invocation::EgressEvents(vm) => command.args([
                "machine",
                "egress-events",
                "--name",
                vm,
                "--json",
                "--limit",
                "50",
            ]),
            Invocation::Stats(vm) => command.args(["machine", "stats", "--name", vm, "--json"]),
            Invocation::Terminal(vm) => {
                command.args(["machine", "exec", "-it", "--name", vm, "--", "/bin/sh"])
            }
        };
        Ok(command)
    }
}

#[cfg(windows)]
impl Cli {
    pub(super) fn inspect(
        &self,
        id: vmstudio_domain::ChildIdentity,
    ) -> vmstudio_domain::backend::ChildState {
        vmstudio_proc_win::inspect(&self.exe, id)
    }
    pub(super) fn terminate_suspended(&self, id: vmstudio_domain::ChildIdentity) -> io::Result<()> {
        vmstudio_proc_win::terminate_verified_suspended(&self.exe, id)
    }
    pub(super) fn watch_exit(
        &self,
        id: vmstudio_domain::ChildIdentity,
    ) -> io::Result<std::sync::mpsc::Receiver<io::Result<()>>> {
        vmstudio_proc_win::watch_exit(&self.exe, id)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::ffi::OsString;

    #[test]
    fn every_invocation_targets_the_owned_directory() {
        let exe = std::env::current_exe().unwrap();
        let local = std::env::temp_dir().join("Local App Data 日本語");
        let cli = Cli::for_version(
            &exe,
            &app_directory(Some(local.clone())).unwrap(),
            crate::LEGACY_VERSION,
        )
        .unwrap();
        let root = local.join("VMStudio").join("smolvm");
        let file = vmstudio_domain::backend::CheckpointFile::new(
            &local.join("VMStudio/checkpoints"),
            "1234567890abcdef1234567890abcdef",
        )
        .unwrap();
        let vm = "vmstudio-a";
        let check = |cmd: Command, vector: &[String]| {
            let args: Vec<_> = vector
                .iter()
                .map(|arg| {
                    if arg == "<STATE_DIR>" {
                        root.as_os_str().to_owned()
                    } else if arg == "<CHECKPOINT_FILE>" {
                        file.path().as_os_str().to_owned()
                    } else {
                        OsString::from(arg)
                    }
                })
                .collect();
            assert_eq!(cmd.get_args().collect::<Vec<_>>(), args);
        };
        for (invoke, tail) in [
            (
                Invocation::Status(vm),
                vec!["machine", "status", "--name", vm, "--json"],
            ),
            (Invocation::Version, vec!["--version"]),
            (Invocation::Inventory, vec!["machine", "ls", "--json"]),
            (
                Invocation::EgressEvents(vm),
                vec![
                    "machine",
                    "egress-events",
                    "--name",
                    vm,
                    "--json",
                    "--limit",
                    "50",
                ],
            ),
            (
                Invocation::Stats(vm),
                vec!["machine", "stats", "--name", vm, "--json"],
            ),
            (
                Invocation::Terminal(vm),
                vec!["machine", "exec", "-it", "--name", vm, "--", "/bin/sh"],
            ),
        ] {
            let args: Vec<_> = ["--state-dir", "<STATE_DIR>"]
                .into_iter()
                .chain(tail)
                .map(str::to_owned)
                .collect();
            check(cli.command(invoke).unwrap(), &args);
        }
        let mut vectors: BTreeMap<String, Vec<String>> = serde_json::from_str(include_str!(
            "../../../contracts/smolvm/1.35.4/mutation-argv.json"
        ))
        .unwrap();
        let create = |image: Option<&str>, cpus, memory_mib, network| Action::Create {
            creation_id: None,
            image: image.map(str::to_owned),
            cpus,
            memory_mib,
            disks: Default::default(),
            network,
            destinations: Vec::new(),
        };
        for (case, action) in [
            ("create_builtin_off", create(None, 1, 512, false)),
            ("create_builtin_on", create(None, 2, 768, true)),
            ("create_image_on", create(Some("alpine:3.20"), 1, 512, true)),
            (
                "create_image_off",
                create(Some("alpine:3.20"), 1, 512, false),
            ),
            ("start", Action::Start),
            (
                "freeze_branch",
                Action::Branch {
                    child: "vmstudio-b".into(),
                },
            ),
            ("net_on", Action::SetNetwork(true)),
            ("net_off", Action::SetNetwork(false)),
            ("stop", Action::Stop),
            ("delete", Action::ConfirmedDelete),
            ("checkpoint", Action::Checkpoint(file.clone())),
            ("create_from", Action::CreateFrom(file.clone())),
        ] {
            let cmd = cli.command(Invocation::Mutation(vm, &action)).unwrap();
            check(cmd, &vectors.remove(case).unwrap());
        }
        assert!(vectors.is_empty());
        assert!(cli.command(Invocation::Terminal("--state-dir")).is_err());
        assert!(cli
            .command(Invocation::EgressEvents("--state-dir"))
            .is_err());
    }

    #[test]
    fn missing_or_relative_local_app_data_cannot_launch() {
        for local in [None, Some(PathBuf::new()), Some(PathBuf::from("relative"))] {
            assert!(app_directory(local).is_err());
        }
    }
}
