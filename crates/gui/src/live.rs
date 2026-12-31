pub(crate) mod settings;
use crate::worker::{self, Command, Driver, View};
use settings::Settings;
use std::{
    env, io,
    path::{Path, PathBuf},
    time::Duration,
};
use vmstudio_app::controller::{Controller, RequestError};
use vmstudio_app::feedback::ConfigurationError;
use vmstudio_app::operation_log::{Event, OperationLog};
use vmstudio_backend_smolvm::Smolvm;
use vmstudio_domain::validation::HostLimits;
use vmstudio_journal::{FileJournal, Journal, Record};

pub fn app_dir(key: &str) -> io::Result<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("VMStudio"))
        .ok_or_else(|| io::Error::other("application data directory unavailable"))
}
pub fn limits() -> io::Result<HostLimits> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut info = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(HostLimits {
        logical_cpus: std::thread::available_parallelism()?.get() as u32,
        physical_memory_mib: info.ullTotalPhys / (1024 * 1024),
    })
}
pub fn alert(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(message).as_ptr(),
            wide("VMStudio").as_ptr(),
            MB_ICONINFORMATION | MB_OK,
        );
    }
}
impl Driver for Smolvm {
    fn usage_client(&self) -> Option<vmstudio_backend_smolvm::UsageClient> {
        Some(Smolvm::usage_client(self))
    }
    fn open_terminal(&self, vm: &str) -> io::Result<()> {
        Smolvm::open_terminal(self, vm)
    }
    fn take_diagnostics(&mut self) -> vmstudio_backend_smolvm::Diagnostics {
        Smolvm::take_diagnostics(self)
    }
    fn interval(&self) -> Duration {
        Duration::from_secs(2)
    }
    fn advance(&mut self, _r: &Record) -> Result<(), RequestError> {
        Ok(())
    }
}
pub fn other_roots(version: &str) -> bool {
    use vmstudio_backend_smolvm::{valid_version, LEGACY_VERSION};
    fn nonempty(dir: &Path) -> bool {
        std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
            && std::fs::read_dir(dir).is_ok_and(|mut items| items.any(|entry| entry.is_ok()))
    }
    let Ok(dir) = app_dir("LOCALAPPDATA") else {
        return false;
    };
    if version != LEGACY_VERSION && nonempty(&dir.join("smolvm")) {
        return true;
    }
    std::fs::read_dir(dir.join("vm")).is_ok_and(|dirs| {
        dirs.filter_map(Result::ok).any(|entry| {
            let name = entry.file_name();
            name.to_str()
                .is_some_and(|v| v != version && v != LEGACY_VERSION && valid_version(v))
                && nonempty(&entry.path())
        })
    })
}

fn settings() -> io::Result<PathBuf> {
    Ok(app_dir("APPDATA")?.join("settings.json"))
}
pub fn configured() -> Option<PathBuf> {
    Settings::load().ok()?.smolvm
}
pub(crate) fn register(path: &Path) -> Result<(), ConfigurationError> {
    let cli = open(Some(path))?;
    Settings::update(|settings| settings.remember(path.to_owned(), cli.version()))
        .map_err(|_| ConfigurationError::Save)
}
fn select(path: &Path, version: &str) -> io::Result<()> {
    Settings::update(|s| {
        s.remember(path.to_owned(), version);
        s.smolvm = Some(path.to_owned());
        s.version = Some(version.to_owned());
    })
}
fn checked(path: Option<&Path>, startup: bool) -> Result<Smolvm, ConfigurationError> {
    let cli = open(path)?;
    let settings = Settings::load().map_err(|_| ConfigurationError::Save)?;
    let expected = if startup && settings.smolvm.as_deref() == path {
        settings.version.as_deref()
    } else {
        settings
            .executables
            .iter()
            .find(|e| Some(e.path.as_path()) == path)
            .map(|e| e.version.as_str())
    };
    if expected.is_some_and(|v| v != cli.version()) {
        return Err(ConfigurationError::FoundVersion(cli.version().to_owned()));
    }
    Ok(cli)
}
fn open(path: Option<&Path>) -> Result<Smolvm, ConfigurationError> {
    let path = path.ok_or(ConfigurationError::NotConfigured)?;
    if !path.is_absolute()
        || !path
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("smolvm.exe"))
    {
        return Err(ConfigurationError::InvalidPath);
    }
    Smolvm::open(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => ConfigurationError::NotFound,
        io::ErrorKind::InvalidData => ConfigurationError::UnsupportedVersion,
        _ => ConfigurationError::Launch,
    })
}

fn switch(
    journal: &FileJournal,
    next: &Path,
    recovery_owner: Option<&str>,
) -> Result<Smolvm, ConfigurationError> {
    journal
        .verify_writable()
        .map_err(|_| ConfigurationError::Journal)?;
    let cli = checked(Some(next), false)?;
    let records = journal.records().map_err(|_| ConfigurationError::Journal)?;
    if !records.is_empty()
        && !(recovery_owner == Some(cli.version())
            && records.iter().all(|r| {
                r.intent
                    .version
                    .as_deref()
                    .unwrap_or(vmstudio_backend_smolvm::LEGACY_VERSION)
                    == cli.version()
            }))
    {
        return Err(ConfigurationError::Journal);
    }
    select(next, cli.version()).map_err(|_| ConfigurationError::Save)?;
    Ok(cli)
}

pub fn run(
    mut journal: FileJournal,
    mut path: Option<PathBuf>,
    limits: HostLimits,
    rx: worker::Inbox,
    mut send: impl FnMut(View),
    log: &OperationLog,
) {
    let mut backend = checked(path.as_deref(), true);
    let mut recovered = false;
    let mut next_failure = None;
    let mut notice = None;
    let mut refused_create = None;
    loop {
        let init = journal.initialize_status().and_then(|initialized| {
            let records = journal.records()?;
            let mut versions = records.iter().map(|r| {
                r.intent
                    .version
                    .as_deref()
                    .unwrap_or(vmstudio_backend_smolvm::LEGACY_VERSION)
            });
            let owner = versions.next();
            if versions.any(|v| Some(v) != owner) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok((initialized, owner.map(str::to_owned)))
        });
        let owner = init.as_ref().ok().and_then(|(_, v)| v.as_deref());
        let mismatch =
            owner.filter(|v| backend.as_ref().ok().is_none_or(|cli| cli.version() != *v));
        let missing_backend = backend.is_err();
        let generation = rx.generation();
        let mut publish = |mut view: View| {
            view.generation = generation;
            view.recovered = std::mem::take(&mut recovered) && mismatch.is_none() && init.is_ok();
            if let Some(reason) = next_failure.take() {
                view.failure = Some(
                    worker::FEEDBACK
                        .message(vmstudio_app::feedback::FailureKind::Configuration(reason)),
                );
                view.show_settings = true;
            }
            if let Some(result) = refused_create.take() {
                view.created = Some(result);
            }
            send(view);
        };
        log.emit(
            None,
            Event::Startup {
                version: env!("CARGO_PKG_VERSION"),
                smolvm_version: backend.as_ref().ok().map(Smolvm::version),
                journal: match &init {
                    Ok((true, _)) => "initialized",
                    Ok((false, _)) => "ok",
                    Err(_) => "unreadable",
                },
            },
        );
        if backend.is_err() && (path.is_none() || path.as_deref().is_some_and(|p| !p.exists())) {
            log.emit(
                None,
                Event::ListFailure {
                    kind: "missing_cli",
                },
            );
        }
        if let (Ok(_), Ok(cli), None) = (&init, &mut backend, mismatch) {
            let Some(next) = worker::run(cli, &mut journal, limits, &rx, &mut publish, log) else {
                return;
            };
            let result = if cli.terminal_open() {
                Err(ConfigurationError::TerminalOpen)
            } else {
                switch(&journal, &next, None)
            };
            match result {
                Ok(new) => {
                    backend = Ok(new);
                    path = Some(next);
                }
                Err(reason) => next_failure = Some(reason),
            }
            rx.advance();
            continue;
        }
        let reset = init.as_ref().is_err_and(|e| {
            matches!(
                e.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::NotFound
            )
        });
        let rows = backend
            .as_mut()
            .ok()
            .filter(|_| mismatch.is_none())
            .map(|cli| Controller::read_only_rows_logged(cli, limits, log.clone()))
            .unwrap_or_default();
        let failure = if let Some(version) = mismatch {
            Some(
                worker::FEEDBACK.message(vmstudio_app::feedback::FailureKind::Configuration(
                    ConfigurationError::JournalVersion(version.into()),
                )),
            )
        } else {
            match &mut backend {
                Ok(cli) => worker::FEEDBACK.snapshot(cli.take_diagnostics()),
                Err(reason) => Some(worker::FEEDBACK.message(
                    vmstudio_app::feedback::FailureKind::Configuration(reason.clone()),
                )),
            }
        };
        if notice.is_none() && init.is_err() {
            notice = Some(worker::Notice::JournalRead);
        }
        publish(View {
            show_settings: missing_backend || mismatch.is_some(),
            version: backend.as_ref().ok().map(|b| b.version().to_owned()),
            rows,
            journal_unreadable: init.is_err(),
            failure,
            notice: std::mem::take(&mut notice),
            reset,
            ..View::default()
        });
        match rx.recv() {
            Ok(Command::Refresh) => {
                if backend.is_err() && init.is_ok() {
                    backend = checked(path.as_deref(), true);
                    if backend.is_ok() {
                        recovered = true;
                        // Re-enter the loop for the journal owner check before any request.
                        rx.advance();
                    }
                }
            }
            Ok(Command::Configure(next)) if init.is_ok() => {
                match switch(&journal, &next, owner) {
                    Ok(new) => {
                        backend = Ok(new);
                        path = Some(next);
                    }
                    Err(reason) => next_failure = Some(reason),
                }
                rx.advance();
            }
            Ok(Command::ResetJournal) if reset => {
                let ok = journal.archive_and_reset().is_ok();
                log.emit(
                    None,
                    Event::Manual {
                        action: "reset_journal",
                        confirmed: true,
                        result: if ok { "success" } else { "failed" },
                    },
                );
                if !ok {
                    notice = Some(worker::Notice::JournalBackup);
                }
            }
            Ok(cmd) => {
                let refusal = if init.is_err() {
                    "journal_unavailable"
                } else {
                    "backend_unavailable"
                };
                match cmd {
                    Command::Terminal(vm) => {
                        log.emit(Some(&vm), Event::Terminal { result: "failed" })
                    }
                    Command::ResetJournal => log.emit(
                        None,
                        Event::Manual {
                            action: "reset_journal",
                            confirmed: true,
                            result: "refused",
                        },
                    ),
                    Command::Release(vm) => log.emit(
                        Some(&vm),
                        Event::Manual {
                            action: "release",
                            confirmed: true,
                            result: "refused",
                        },
                    ),
                    Command::ConfirmedDelete(vm, _) => log.emit(
                        Some(&vm),
                        Event::Request {
                            operation: vmstudio_domain::Operation::Delete,
                            result: refusal,
                        },
                    ),
                    Command::Request(vm, action) => {
                        log.emit(
                            Some(&vm),
                            Event::Request {
                                operation: action.operation(),
                                result: refusal,
                            },
                        );
                        if matches!(action, vmstudio_domain::backend::Action::Create { .. }) {
                            let error = if init.is_err() {
                                RequestError::JournalUnavailable
                            } else {
                                RequestError::BackendUnavailable
                            };
                            refused_create = Some((vm, Err(error)));
                        }
                    }
                    _ => {}
                }
                notice = Some(worker::Notice::Unconfirmed)
            }
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod acceptance;
