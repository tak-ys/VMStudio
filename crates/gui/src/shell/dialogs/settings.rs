use super::*;

fn choices(ui: &Shell) {
    let settings = crate::live::settings::Settings::load().unwrap_or_default();
    ui.set_executables(ModelRc::new(VecModel::from(
        settings
            .executables
            .iter()
            .map(|entry| {
                let path = entry.path.to_string_lossy();
                TemplateRow {
                    label: format!("{} — {}", entry.version, path).into(),
                    value: path.as_ref().into(),
                    usable: entry.path.is_file(),
                }
            })
            .collect::<Vec<_>>(),
    )));
}

pub(super) fn install(
    ui: &Shell,
    tx: &crate::worker::CommandSender,
    path: Option<PathBuf>,
    store: templates::Store,
) {
    use slint::Model;
    ui.on_executable_available(|path, entries| {
        entries
            .iter()
            .any(|entry| entry.value == path && entry.usable)
    });
    ui.on_selected_executable(move |path, entries| {
        entries
            .iter()
            .find(|e| e.value == path)
            .map_or(path, |entry| entry.label)
    });
    let weak = ui.as_weak();
    ui.on_read_settings(move || {
        if let Some(ui) = weak.upgrade() {
            choices(&ui);
        }
        crate::live::configured()
            .or_else(|| path.clone())
            .map(|p| p.to_string_lossy().as_ref().into())
            .unwrap_or_default()
    });
    let sender = tx.clone();
    let weak = ui.as_weak();
    ui.on_apply_settings(move |path| {
        if let Some(ui) = weak.upgrade() {
            if ui.get_modal_open() || ui.get_pending() {
                return;
            }
            submit(&ui, &sender, Command::Configure(path.as_str().into()));
        }
    });
    let weak = ui.as_weak();
    ui.on_browse_cli(move || {
        let Some(ui) = weak.upgrade() else { return };
        let Some(path) = choose_cli(&ui) else { return };
        ui.set_probing_executable(true);
        let handle = ui.as_weak();
        let launch = std::thread::Builder::new()
            .name("smolvm-version".into())
            .spawn(move || {
                let result = crate::live::register(std::path::Path::new(&path));
                let _ = handle.upgrade_in_event_loop(move |ui| {
                    ui.set_probing_executable(false);
                    match result {
                        Ok(()) => {
                            choices(&ui);
                            if ui.get_page() == Page::Settings {
                                ui.set_settings_path(path.into());
                            }
                        }
                        Err(reason) => {
                            let failure = crate::worker::FEEDBACK.message(
                                vmstudio_app::feedback::FailureKind::Configuration(reason),
                            );
                            ui.set_message(messages::failure(&ui, &failure).description.into());
                        }
                    }
                });
            });
        if launch.is_err() {
            ui.set_probing_executable(false);
            ui.set_message(ui.global::<Messages>().invoke_config_start());
        }
    });
    let weak = ui.as_weak();
    ui.on_forget_executable(move |value| {
        let Some(ui) = weak.upgrade() else { return };
        let missing = PathBuf::from(value.as_str());
        if missing.is_file() {
            choices(&ui);
            return;
        }
        let result = crate::live::settings::Settings::update(|s| {
            s.executables.retain(|e| e.path != missing);
            if s.smolvm.as_ref() == Some(&missing) {
                s.smolvm = None;
                s.version = None;
            }
        });
        if result.is_err() {
            ui.set_message(ui.global::<Messages>().invoke_config_save());
        } else {
            if ui.get_settings_path() == value {
                ui.set_settings_path("".into());
            }
            choices(&ui);
        }
    });
    let weak = ui.as_weak();
    ui.on_open_journal_folder(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !open_journal_folder(&ui) {
            ui.set_message(ui.global::<Messages>().invoke_folder_error());
        }
    });
    templates::wire_settings(ui, store);
}

fn choose_cli(ui: &Shell) -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
        OPENFILENAMEW,
    };
    let filter: Vec<_> = "smolvm.exe\0smolvm.exe\0\0".encode_utf16().collect();
    let mut file = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: crate::shell::window_hwnd(ui)?,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    // The native dialog uses the filter and writes to file only during this call.
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        return None;
    }
    let end = file.iter().position(|&c| c == 0)?;
    String::from_utf16(&file[..end]).ok()
}

fn open_journal_folder(ui: &Shell) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let Ok(dir) = crate::live::app_dir("LOCALAPPDATA") else {
        return false;
    };
    if !dir.is_dir() {
        return false;
    }
    let path: Vec<_> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    // Pass the fixed application directory to the shell, with no command or arguments.
    let result = unsafe {
        ShellExecuteW(
            crate::shell::window_hwnd(ui).unwrap_or_default(),
            windows_sys::core::w!("open"),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    (result as isize) > 32
}
