use super::*;
use crate::worker::checkpoints::Command as Cp;
use slint::Model;
use std::time::SystemTime;

// Convert the catalog's canonical UTC timestamp using historical local time-zone rules.
pub(super) fn local_timestamp(utc: &str) -> Option<String> {
    use windows_sys::Win32::{
        Foundation::SYSTEMTIME, System::Time::SystemTimeToTzSpecificLocalTimeEx,
    };
    if utc.len() != 24 || !utc.is_ascii() {
        return None;
    }
    let (date, time) = utc.strip_suffix('Z')?.split_once('T')?;
    let mut date = date.split('-');
    let (hms, millis) = time.split_once('.')?;
    let mut time = hms.split(':');
    let input = SYSTEMTIME {
        wYear: date.next()?.parse().ok()?,
        wMonth: date.next()?.parse().ok()?,
        wDay: date.next()?.parse().ok()?,
        wHour: time.next()?.parse().ok()?,
        wMinute: time.next()?.parse().ok()?,
        wSecond: time.next()?.parse().ok()?,
        wMilliseconds: millis.parse().ok()?,
        wDayOfWeek: 0,
    };
    if date.next().is_some() || time.next().is_some() {
        return None;
    }
    let mut local = SYSTEMTIME::default();
    if unsafe { SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &input, &mut local) } == 0 {
        return None;
    }
    Some(crate::presentation::local_minute(
        local.wYear,
        local.wMonth,
        local.wDay,
        local.wHour,
        local.wMinute,
    ))
}

pub(super) fn render(ui: &Shell, view: &View) {
    let today = vmstudio_app::operation_log::utc_timestamp(SystemTime::now());
    let rows: Vec<_> = view
        .checkpoints
        .iter()
        .map(|row| {
            let e = &row.entry;
            let same_root = e.version
                == view
                    .version
                    .as_deref()
                    .unwrap_or(vmstudio_backend_smolvm::LEGACY_VERSION);
            let parent = if e.source.is_empty() {
                ui.global::<Messages>().invoke_source_unknown()
            } else if same_root && view.rows.iter().any(|r| r.name == e.source) {
                ui.global::<Messages>()
                    .invoke_source_vm(e.source.as_str().into())
            } else if same_root && matches!(view.inventory, Some(Ok(_))) {
                ui.global::<Messages>()
                    .invoke_source_deleted(e.source.as_str().into())
            } else {
                ui.global::<Messages>()
                    .invoke_source_state(e.source.as_str().into())
            };
            let created = local_timestamp(&e.created)
                .unwrap_or_else(|| ui.global::<Messages>().invoke_time_unknown().to_string());
            let condition = match (row.creating, row.verified, row.in_use) {
                (true, _, _) => "".into(),
                (false, false, true) => ui.global::<Messages>().invoke_unverified_used(),
                (false, false, false) => ui.global::<Messages>().invoke_unverified(),
                (false, true, true) => ui.global::<Messages>().invoke_in_use(),
                _ => "".into(),
            };
            let name = e.source.chars().take(117).collect::<String>();
            CheckpointRow {
                id: e.id.as_str().into(),
                version: e.version.as_str().into(),
                foreign_root: !same_root,
                name: e.name.as_str().into(),
                source: e.source.as_str().into(),
                origin: parent,
                condition,
                local_summary: if row.creating {
                    ui.global::<Messages>().invoke_cp_creating()
                } else {
                    match e.bytes {
                        Some(bytes) => ui.global::<Messages>().invoke_checkpoint_meta(
                            created.into(),
                            crate::presentation::checkpoint_size(bytes.into()).into(),
                        ),
                        None => created.into(),
                    }
                },
                suggestion: format!("{}-{}", name.trim_end_matches('-'), &today[..10]).into(),
                restore: row.verified && same_root,
                rename: row.recorded,
                remove: !row.in_use,
            }
        })
        .collect();
    ui.set_checkpoints(ModelRc::new(VecModel::from(rows)));
    ui.set_checkpoint_warning(
        view.checkpoint_warning
            .map(|e| messages::checkpoints(ui, e))
            .unwrap_or_default(),
    );
}
pub(super) fn install(ui: &Shell, tx: &crate::worker::CommandSender) {
    let actions = ui.global::<VmActions>();
    let weak = ui.as_weak();
    actions.on_suggest_checkpoint_name(move || {
        let Some(ui) = weak.upgrade() else {
            return Default::default();
        };
        let now = vmstudio_app::operation_log::utc_timestamp(SystemTime::now());
        let stamp = local_timestamp(&now).unwrap_or(now);
        ui.global::<Messages>()
            .invoke_suggested_checkpoint(stamp.into())
    });
    let weak = ui.as_weak();
    actions.on_checkpoint_name_error(move |name| {
        vmstudio_app::checkpoints::checkpoint_name(&name)
            .err()
            .and_then(|error| weak.upgrade().map(|ui| messages::checkpoints(&ui, error)))
            .unwrap_or_default()
    });
    let sender = tx.clone();
    actions.on_save_checkpoint(move |vm, name| {
        let _ = sender.send(Command::Checkpoint(Cp::Save(vm.into(), name.into())));
    });
    install_restore_and_rename(ui, tx);
}

fn install_restore_and_rename(ui: &Shell, tx: &crate::worker::CommandSender) {
    let weak = ui.as_weak();
    ui.global::<VmActions>()
        .on_restore_checkpoint(move |id, suggested| {
            if let Some(ui) = weak.upgrade() {
                if ui.get_checkpoints().iter().any(|r| r.id == id && r.restore) {
                    ui.invoke_open_from(id, suggested);
                }
            }
        });
    let weak = ui.as_weak();
    let sender = tx.clone();
    ui.on_submit_from(move |id, name| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_pending()
            || !ui.invoke_child_available(name.clone())
            || !ui
                .get_checkpoints()
                .iter()
                .any(|row| row.id == id && row.restore)
        {
            return;
        }
        ui.set_create_error("".into());
        if sender
            .send(Command::Checkpoint(Cp::Restore(
                id.to_string(),
                name.to_string(),
            )))
            .is_ok()
        {
            ui.set_pending(true);
        } else {
            ui.set_create_error(ui.global::<Messages>().invoke_queue_failed());
        }
    });
    let sender = tx.clone();
    ui.global::<VmActions>()
        .on_rename_checkpoint(move |id, name| {
            let _ = sender.send(Command::Checkpoint(Cp::Rename(id.into(), name.into())));
        });
}
