mod checkpoints;
mod create_pane;
mod dialogs;
mod disks;
mod egress;
mod events;
mod icon;
mod messages;
#[cfg(test)]
mod persistence_tests;
mod templates;
mod typography;
mod usage;
#[cfg(test)]
pub(crate) mod visual_states;
use crate::presentation::{state_reason, status, Tone};
use crate::worker::{Command, View};
use slint::{ComponentHandle, ModelRc, VecModel};
use vmstudio_app::controller::RequestError;
use vmstudio_domain::NetworkSetting;
use vmstudio_domain::{backend::Action, ListError, Operation, State};
slint::include_modules!();

fn apply_capabilities(ui: &Shell, caps: vmstudio_domain::backend::Capabilities) {
    ui.global::<VmActions>()
        .set_supports_disks(caps.disk_sizes.is_some());
    ui.global::<VmActions>().set_supports_branch(caps.branch);
    ui.global::<VmActions>()
        .set_supports_checkpoints(caps.checkpoint);
    ui.global::<VmActions>()
        .set_supports_network_change(caps.network_change);
    if let Some(defaults) = caps.disk_sizes {
        ui.set_default_storage(defaults.storage.to_string().into());
        ui.set_default_overlay(defaults.overlay.to_string().into());
    }
}

fn set_image_choices(ui: &Shell, history: &[vmstudio_app::image_history::Entry], version: &str) {
    ui.on_image_preset(|reference, rows| {
        use slint::Model;
        let canonical =
            (!reference.is_empty()).then(|| vmstudio_app::image_history::canonical(&reference));
        rows.iter()
            .take(rows.row_count().saturating_sub(1))
            .position(|r| r.value == reference || canonical.as_deref() == Some(r.value.as_str()))
            .map_or(-1, |i| i as i32)
    });
    let messages = ui.global::<Messages>();
    let builtin = messages.invoke_builtin_history_image();
    let mut choices = Vec::new();
    for entry in history {
        let image = entry.image.as_deref().unwrap_or("");
        let mut label = if image.is_empty() {
            builtin.to_string()
        } else {
            image.to_owned()
        };
        if let Some(ms) = entry.boot_ms {
            let date = std::time::UNIX_EPOCH
                .checked_add(std::time::Duration::from_millis(ms))
                .map(vmstudio_app::operation_log::utc_timestamp);
            if let Some(date) = date.as_deref().and_then(|s| s.get(..10)) {
                let badge = if version == entry.version {
                    messages.invoke_booted_image(date.into())
                } else {
                    messages.invoke_booted_image_version(entry.version.as_str().into(), date.into())
                };
                label.push_str("  ");
                label.push_str(&badge);
            }
        }
        choices.push(TemplateRow {
            label: label.into(),
            value: image.into(),
            usable: true,
        });
    }
    ui.set_image_history_count(choices.len() as i32);
    if !history.iter().any(|entry| entry.image.is_none()) {
        choices.push(TemplateRow {
            label: builtin,
            usable: true,
            ..Default::default()
        });
    }
    choices.push(TemplateRow {
        label: messages.invoke_custom_image(),
        usable: true,
        ..Default::default()
    });
    ui.set_image_choices(ModelRc::new(VecModel::from(choices)));
}

fn install_notice_timer(ui: &Shell) {
    let timer = slint::Timer::default();
    let weak = ui.as_weak();
    ui.on_restart_notice_timer(move || {
        let weak = weak.clone();
        timer.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_secs(5),
            move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_notice_expired(true);
                }
            },
        );
    });
}

fn confirmation_paragraphs(message: &str) -> ModelRc<slint::SharedString> {
    ModelRc::new(VecModel::from(
        message
            .lines()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>(),
    ))
}

fn render(ui: &Shell, view: &View, selected: &str) {
    checkpoints::render(ui, view);
    let mut info = Vec::with_capacity(view.rows.len());
    for row in &view.rows {
        let (cpu, memory) = row.details.resources.map_or_else(
            || {
                (
                    ui.global::<Messages>().invoke_unknown(),
                    ui.global::<Messages>().invoke_unknown(),
                )
            },
            |(cpus, mib)| (format!("{cpus} vCPU").into(), format!("{mib} MiB").into()),
        );
        let tone = match crate::presentation::tone(row) {
            Tone::Busy => StatusTone::Busy,
            Tone::Running => StatusTone::Running,
            Tone::Unknown => StatusTone::Unknown,
            Tone::Created => StatusTone::Created,
            Tone::Stopped => StatusTone::Stopped,
        };
        let reason = state_reason(&ui.global::<Messages>(), row);
        let blocked = if !row.offered.is_empty() {
            "".into()
        } else if !reason.is_empty() {
            reason.as_str().into()
        } else if row.processing.is_some() {
            ui.global::<Messages>().invoke_wait_for_operation()
        } else {
            ui.global::<Messages>().invoke_read_only()
        };
        let source = vmstudio_app::checkpoints::SourceCheckpoints::for_vm(
            &row.name,
            view.version
                .as_deref()
                .unwrap_or(vmstudio_backend_smolvm::LEGACY_VERSION),
            &view.checkpoints,
        );
        let storage = disks::field(&ui.global::<Messages>(), row.details.storage);
        let overlay = disks::field(&ui.global::<Messages>(), row.details.overlay);
        let (network_snapshot, destination_draft, network_fields) = egress::readback(
            &ui.global::<Messages>(),
            &row.details.network_rules,
            row.details.network == NetworkSetting::Configured,
        );
        let template_draft = match (
            &row.details.image,
            row.details.resources,
            row.details
                .network
                .switch_value()
                .or_else(|| (!network_snapshot.is_empty()).then_some(false)),
        ) {
            (Some(image), Some((cpu, memory)), Some(network)) => Draft {
                name: row.name.as_str().into(),
                image: image.as_str().into(),
                cpu: cpu.to_string().into(),
                memory: memory.to_string().into(),
                storage: storage.value.clone(),
                overlay: overlay.value.clone(),
                network,
                destinations: destination_draft.clone(),
            },
            _ => Draft::default(),
        };
        let grow_block = if row.processing.is_some()
            || row.uncertain
            || view.journal_unreadable
            || !matches!(view.inventory, Some(Ok(_)))
        {
            ui.global::<Messages>().invoke_wait_refresh()
        } else if row.state != State::Stopped {
            ui.global::<Messages>().invoke_grow_stopped()
        } else if storage.value.is_empty() || overlay.value.is_empty() {
            ui.global::<Messages>().invoke_refresh_disk()
        } else if !storage.reason.is_empty() && !overlay.reason.is_empty() {
            ui.global::<Messages>().invoke_disk_limit()
        } else {
            "".into()
        };
        info.push(RowInfo {
            storage,
            overlay,
            grow_block,
            template_draft,
            checkpoint_count: source.ids.len() as i32,
            name: row.name.as_str().into(),
            status: status(&ui.global::<Messages>(), row).into(),
            reason: reason.into(),
            blocked,
            image: row.details.image.as_deref().unwrap_or_default().into(),
            tone,
            cpu,
            memory,
            destination_editable: !network_snapshot.is_empty()
                && matches!(row.state, State::Running | State::Stopped)
                && row.processing.is_none()
                && !row.uncertain
                && !view.journal_unreadable
                && matches!(view.inventory, Some(Ok(_))),
            destination_draft,
            network_fields,
            network_snapshot,
            network_configured: row.details.network == NetworkSetting::Configured,
            network_plain: row.details.network.switch_value().is_some(),
            network_known: row.details.network.switch_value().is_some()
                && row.state != State::Unknown
                && matches!(
                    row.processing,
                    None | Some(Operation::Start | Operation::Stop)
                ),
            network_on: row.details.network == NetworkSetting::Plain(true),
            running: row.state == State::Running,
            network_editable: row.network_editable && row.processing.is_none(),
            branchable: row.details.branchable
                && row.state == State::Running
                && row.offered.contains(&Operation::Stop),
            parent_name: match &row.details.parent {
                vmstudio_domain::Parent::Machine(parent) => parent.as_str().into(),
                _ => "".into(),
            },
            children: ModelRc::new(VecModel::from(
                row.children
                    .iter()
                    .map(|child| child.as_str().into())
                    .collect::<Vec<_>>(),
            )),
            start: row.offered.contains(&Operation::Start),
            stop: row.offered.contains(&Operation::Stop),
            delete_allowed: row.offered.contains(&Operation::Delete)
                && view.checkpoint_warning.is_none()
                && !source.in_use,
            delete_note: crate::presentation::confirmation(&ui.global::<Messages>(), &source)
                .into(),
            checkpoint_block: if source.in_use {
                ui.global::<Messages>().invoke_delete_checkpoint_in_use()
            } else {
                view.checkpoint_warning
                    .map(|e| messages::checkpoints(ui, e))
                    .unwrap_or_default()
            },
            uncertain: row.uncertain,
        });
    }
    let idx = if selected.is_empty() {
        (view.recovered || ui.get_selected() >= 0).then_some(0)
    } else {
        info.iter().position(|row| row.name.as_str() >= selected)
    }
    .map_or(-1, |i| i as i32);
    let target = ui.get_menu_name();
    let menu_index = info.iter().position(|r| r.name == target);
    if ui.get_pending() {
        let target = if ui.get_page() == Page::CreateFrom {
            ui.get_from_name()
        } else {
            ui.get_draft().name
        };
        ui.set_pending_reason(
            view.rows
                .iter()
                .find(|r| r.name == target.as_str() && r.timed_out)
                .map(|r| state_reason(&ui.global::<Messages>(), r).into())
                .unwrap_or_default(),
        );
    } else {
        ui.set_pending_reason("".into());
    }
    ui.set_menu_index(menu_index.map_or(-1, |i| i as i32));
    ui.set_info(ModelRc::new(VecModel::from(info)));
    ui.set_selected(idx);
    ui.set_list_readiness(match &view.inventory {
        Some(Ok(_)) => ListReadiness::Ready,
        Some(Err(_)) => ListReadiness::Failed,
        None if view.failure.is_some() || view.error.is_some() => ListReadiness::Failed,
        None => ListReadiness::Loading,
    });
    ui.set_can_reset(view.reset);
    ui.set_journal_unreadable(view.journal_unreadable);
    let rendered = view
        .failure
        .as_ref()
        .map(|report| messages::failure(ui, report));
    let failure = rendered.as_ref();
    let heading = failure.map_or("", |f| f.summary.as_str());
    let detail = failure.map_or("", |f| f.detail.as_str());
    if ui.get_failure_heading() != heading || ui.get_failure_detail() != detail {
        ui.set_failure_hidden(false);
    }
    ui.set_banner_action(failure.map(|f| f.recovery).unwrap_or_default().into());
    ui.set_failure_heading(heading.into());
    ui.set_failure_description(failure.map_or("", |f| f.description.as_str()).into());
    ui.set_failure_detail(detail.into());
    let msg = if !target.is_empty() && menu_index.is_none() {
        ui.global::<Messages>().invoke_menu_vm_gone()
    } else if let Some(notice) = view.notice {
        match notice {
            crate::worker::Notice::JournalRead => {
                ui.global::<Messages>().invoke_notice_read_journal()
            }
            crate::worker::Notice::JournalBackup => ui.global::<Messages>().invoke_notice_backup(),
            crate::worker::Notice::Unconfirmed => {
                ui.global::<Messages>().invoke_notice_unconfirmed()
            }
            crate::worker::Notice::FixtureRead => ui.global::<Messages>().invoke_fixture_error(),
        }
    } else if failure.is_some() {
        "".into()
    } else if let Some(e) = &view.error {
        err_text(ui, e)
    } else {
        match view.inventory {
            Some(Err(ListError::MissingCli)) => ui.global::<Messages>().invoke_missing_cli(),
            Some(Err(_)) => ui.global::<Messages>().invoke_refresh_failed(),
            _ => "".into(),
        }
    };
    ui.set_message(msg);
    ui.invoke_validate_confirm();
}

impl From<crate::presentation::failure::Recovery> for BannerAction {
    fn from(value: crate::presentation::failure::Recovery) -> Self {
        use crate::presentation::failure::Recovery;
        match value {
            Recovery::Refresh => Self::Refresh,
            Recovery::Settings => Self::Settings,
            Recovery::Dismiss => Self::Dismiss,
        }
    }
}

fn err_text(ui: &Shell, e: &RequestError) -> slint::SharedString {
    match e {
        RequestError::Unsupported => ui.global::<Messages>().invoke_unsupported(),
        RequestError::DiskMismatch { .. } => {
            crate::presentation::failure::disk_mismatch(&ui.global::<Messages>(), *e).into()
        }
        RequestError::NetworkMismatch => ui.global::<Messages>().invoke_network_state(),
        RequestError::InvalidInput => ui.global::<Messages>().invoke_check_input(),
        RequestError::StateChanged => ui.global::<Messages>().invoke_wrong_state(),
        RequestError::Locked => ui.global::<Messages>().invoke_vm_busy(),
        RequestError::JournalUnavailable => ui.global::<Messages>().invoke_save_record_failed(),
        RequestError::BackendUnavailable => ui.global::<Messages>().invoke_no_state(),
    }
}
fn submit(ui: &Shell, tx: &crate::worker::CommandSender, cmd: Command) {
    ui.global::<VmActions>().invoke_user_action();
    ui.set_failure_hidden(false);
    if tx.send(cmd).is_err() {
        ui.set_message(ui.global::<Messages>().invoke_queue_reopen());
    }
}
fn finish(main: &slint::Weak<Shell>) {
    if let Some(ui) = main.upgrade() {
        ui.set_modal_open(false);
        ui.invoke_focus_list();
        ui.global::<VmActions>().invoke_restore_focus();
    }
}
pub fn run(
    ui: &Shell,
    log: &vmstudio_app::operation_log::OperationLog,
) -> Result<(), slint::PlatformError> {
    use crate::live;
    use vmstudio_journal::FileJournal;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let simulation = args.len() == 1 && args[0] == "--simulate";
    let mut path = live::configured();
    if args.len() == 2 && args[0] == "--smolvm" {
        path = Some(std::path::PathBuf::from(&args[1]));
    } else if !args.is_empty() && !simulation {
        live::alert(&ui.global::<Messages>().invoke_launch_args());
        return Ok(());
    }
    let journal = if simulation {
        None
    } else {
        match live::app_dir("LOCALAPPDATA").and_then(|dir| {
            FileJournal::acquire_scoped(
                &dir,
                &vmstudio_backend_smolvm::codec::CODEC,
                vmstudio_backend_smolvm::journal_scope_matches,
            )
        }) {
            Ok(j) => Some(j),
            Err(e) => {
                let message =
                    if e.kind() == std::io::ErrorKind::WouldBlock || e.raw_os_error() == Some(33) {
                        ui.global::<Messages>().invoke_already_running()
                    } else {
                        ui.global::<Messages>().invoke_journal_open()
                    };
                live::alert(&message);
                return Ok(());
            }
        }
    };
    let limits = if simulation {
        vmstudio_domain::validation::HostLimits {
            logical_cpus: 4,
            physical_memory_mib: 8192,
        }
    } else {
        match live::limits() {
            Ok(l) => l,
            Err(_) => {
                live::alert(&ui.global::<Messages>().invoke_host_limits());
                return Ok(());
            }
        }
    };
    apply_capabilities(ui, vmstudio_backend_smolvm::codec::CAPABILITIES);
    set_image_choices(ui, &[], "");
    typography::install(ui);
    install_notice_timer(ui);
    install_ready_marker(ui)?;
    let weak = ui.as_weak();
    ui.on_dismiss_warning(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_log_warning("".into());
        }
    });
    ui.set_simulation(simulation);
    let (tx, rx) = crate::worker::channel();
    let shell = ui.as_weak();
    let templates = templates::install(ui, limits, simulation);
    dialogs::install(ui, &tx, path.clone(), templates);
    create_pane::install(ui, &tx, limits);
    egress::install(ui, &tx);
    let (usage_source, _polling) = usage::install(ui);
    let _events = events::install(
        ui,
        usage_source.clone(),
        rx.active.clone(),
        tx.displayed.clone(),
    );
    checkpoints::install(ui, &tx);
    let log = log.clone();
    let active = rx.active.clone();
    let displayed = tx.displayed.clone();
    std::thread::spawn(move || {
        let warnings = log.clone();
        let publish = move |view: View| {
            let warnings = warnings.clone();
            let usage_source = usage_source.clone();
            let active = active.clone();
            let displayed = displayed.clone();
            let _ = shell.upgrade_in_event_loop(move |ui| {
                use std::sync::atomic::Ordering;
                if view.generation != active.load(Ordering::SeqCst) {
                    return;
                }
                let switched = displayed.swap(view.generation, Ordering::SeqCst) != view.generation;
                if switched {
                    ui.invoke_reset_usage();
                    ui.set_pending(false);
                    ui.invoke_reset_version_ui();
                    ui.set_modal_open(false);
                    ui.set_selected(-1);
                    ui.set_menu_index(-1);
                    ui.set_page(Page::Detail);
                }
                *usage_source.lock().unwrap() = view.usage.clone();
                show_snapshot(&ui, &view);
                if switched {
                    ui.invoke_request_events(false);
                }
                if view.show_settings {
                    ui.invoke_configure();
                }
                if warnings.take_warning() {
                    ui.set_log_warning(ui.global::<Messages>().invoke_log_warning());
                }
            });
        };
        if let Some(journal) = journal {
            live::run(journal, path, limits, rx, publish, &log)
        } else {
            crate::worker::simulation(rx, publish, &log)
        }
    });
    install_vm_actions(ui, &tx);
    ui.show()?;
    // The final native window becomes available once winit runs its event loop.
    let caption_window = ui.as_weak();
    slint::invoke_from_event_loop(move || {
        if let Some(ui) = caption_window.upgrade() {
            set_window_appearance(&ui);
        }
    })
    .map_err(|e| slint::PlatformError::Other(e.to_string()))?;
    ui.invoke_focus_list();
    slint::run_event_loop()
}

fn window_hwnd(ui: &Shell) -> Option<windows_sys::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match ui.window().window_handle().window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(window) => Some(window.hwnd.get() as _),
        _ => None,
    }
}

fn set_window_appearance(ui: &Shell) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
    let Some(hwnd) = window_hwnd(ui) else { return };
    icon::install(hwnd);
    let dark = 1i32;
    // DWM reads one BOOL synchronously. The Slint window owns this HWND.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark as *const i32).cast(),
            std::mem::size_of_val(&dark) as u32,
        );
    }
}

fn install_ready_marker(ui: &Shell) -> Result<(), slint::PlatformError> {
    if let Some(path) = std::env::var_os("VMSTUDIO_BENCH_READY") {
        use std::{
            fs::File,
            io::Write,
            time::{SystemTime, UNIX_EPOCH},
        };
        let shell = ui.as_weak();
        let mut marker = Some(path);
        ui.window()
            .set_rendering_notifier(move |state, _| {
                // The first frame can precede the worker's initial successful inventory.
                if matches!(state, slint::RenderingState::AfterRendering)
                    && marker.is_some()
                    && shell.upgrade().is_some_and(|ui| ui.get_can_create())
                {
                    if let Some(path) = marker.take() {
                        let time = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default();
                        if let Ok(mut file) = File::create_new(path) {
                            let _ = write!(file, "{}", time.as_millis());
                        }
                    }
                }
            })
            .map_err(|e| {
                slint::PlatformError::Other(format!("benchmark rendering notifier: {e:?}"))
            })?;
    }
    Ok(())
}

fn install_vm_actions(ui: &Shell, tx: &crate::worker::CommandSender) {
    let sender = tx.clone();
    ui.on_forget_image(move |reference| {
        let _ = sender.send(Command::ForgetImage(
            (!reference.is_empty()).then(|| reference.to_string()),
        ));
    });
    let weak = ui.as_weak();
    ui.global::<VmActions>().on_start_vm({
        let sender = tx.clone();
        let w = weak.clone();
        move |name| {
            if let Some(ui) = w.upgrade() {
                submit(
                    &ui,
                    &sender,
                    Command::request(name.to_string(), Action::Start),
                );
            }
        }
    });
    ui.global::<VmActions>().on_open_terminal({
        let sender = tx.clone();
        let w = weak.clone();
        move |name| {
            if let Some(ui) = w.upgrade() {
                submit(&ui, &sender, Command::Terminal(name.to_string()));
            }
        }
    });
    ui.global::<VmActions>().on_stop_vm({
        let sender = tx.clone();
        let w = weak.clone();
        move |name| {
            if let Some(ui) = w.upgrade() {
                submit(
                    &ui,
                    &sender,
                    Command::request(name.to_string(), Action::Stop),
                );
            }
        }
    });
    ui.on_refresh({
        let sender = tx.clone();
        let w = weak.clone();
        move || {
            if let Some(ui) = w.upgrade() {
                submit(&ui, &sender, Command::Refresh);
            }
        }
    });
}

fn show_snapshot(ui: &Shell, view: &View) {
    ui.set_active_version(view.version.as_deref().unwrap_or_default().into());
    ui.set_other_roots(view.other_roots);
    if let Some(history) = &view.images {
        set_image_choices(ui, history, view.version.as_deref().unwrap_or(""));
    }
    if let Some(caps) = view.capabilities {
        apply_capabilities(ui, caps);
    }
    let mut selected = ui.get_vm_name().to_string();
    let mut created = None;
    if let Some((name, result)) = &view.created {
        if ui.get_pending()
            && (ui.get_draft().name == name.as_str()
                || (ui.get_page() == Page::CreateFrom && ui.get_from_name() == name.as_str()))
        {
            ui.set_pending(false);
            match result {
                Ok(()) => {
                    selected = name.clone();
                    created = Some((name, ui.get_page() == Page::CreateBlank));
                    ui.set_page(Page::Detail);
                    ui.invoke_focus_list();
                }
                Err(RequestError::BackendUnavailable) => {
                    ui.set_create_error(ui.global::<Messages>().invoke_create_unknown())
                }
                Err(e) => ui.set_create_error(err_text(ui, e)),
            }
        }
    }
    render(ui, view, &selected);
    if !view.live_host_removals.is_empty() {
        ui.set_message(
            ui.global::<Messages>()
                .invoke_connections_may_remain(view.live_host_removals.join(", ").into()),
        );
    }
    if let Some((name, can_save)) = created {
        let message = ui
            .global::<Messages>()
            .invoke_vm_created(name.as_str().into());
        if can_save {
            ui.invoke_show_created(message);
        } else {
            ui.invoke_show_success(message);
        }
    }
}
