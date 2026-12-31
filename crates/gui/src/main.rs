#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(any(windows, test))]
mod event_reads;
#[cfg(windows)]
mod language;
#[cfg(windows)]
mod live;
#[cfg(any(windows, test))]
mod presentation;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod worker;
#[cfg(windows)]
fn main() -> Result<(), slint::PlatformError> {
    use vmstudio_app::operation_log::{Event, OperationLog};
    let simulation = std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--simulate")]);
    let app_dir = live::app_dir("LOCALAPPDATA").ok().map(|dir| {
        if simulation {
            dir.join("simulation")
        } else {
            dir
        }
    });
    let log = OperationLog::new(app_dir, &vmstudio_backend_smolvm::codec::CODEC);
    use slint::ComponentHandle;
    let ui = shell::Shell::new()?;
    if !language::select() {
        log.emit(None, Event::UiLanguageUnavailable);
    }
    let result = shell::run(&ui, &log);
    // A launch that ended before the backend opened has no observed CLI version.
    log.emit(
        None,
        Event::Startup {
            version: env!("CARGO_PKG_VERSION"),
            smolvm_version: None,
            journal: "not_opened",
        },
    );
    if result.is_ok() {
        log.emit(None, Event::Shutdown);
    }
    if log.take_warning() {
        live::alert(&ui.global::<shell::Messages>().invoke_log_warning());
    }
    result
}
#[cfg(not(windows))]
fn main() {
    eprintln!("VMStudio requires Windows.");
}
