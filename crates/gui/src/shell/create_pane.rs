use super::*;
use slint::Model;
use vmstudio_domain::{image::valid_registry_image, validation::HostLimits};

// Normalize the text delivered by the field; never access the system clipboard.
fn normalize_image(input: &str) -> &str {
    let input = input.trim();
    let Some((tool, tail)) = input.split_once(char::is_whitespace) else {
        return input;
    };
    if !matches!(tool, "docker" | "podman" | "nerdctl") {
        return input;
    }
    let Some((command, arguments)) = tail.trim_start().split_once(char::is_whitespace) else {
        return input;
    };
    if command == "pull" && !input.split_whitespace().any(|part| part.starts_with('-')) {
        arguments.trim()
    } else {
        input
    }
}

pub(super) fn name_issue(
    text: &Messages,
    name: &str,
    rows: &ModelRc<RowInfo>,
) -> slint::SharedString {
    if name.is_empty() {
        text.invoke_name_empty()
    } else if !vmstudio_backend_smolvm::codec::valid_vm_name(name) {
        text.invoke_name_invalid()
    } else if rows.iter().any(|r| r.name.as_str() == name) {
        text.invoke_name_exists()
    } else {
        Default::default()
    }
}

fn issues(
    text: &Messages,
    d: &Draft,
    rows: &ModelRc<RowInfo>,
    limits: HostLimits,
    supports_disks: bool,
) -> Issues {
    let mut errors = Issues {
        name: name_issue(text, &d.name, rows),
        ..Default::default()
    };
    if !d.image.is_empty() {
        if d.image.split_whitespace().any(|word| word.starts_with('-')) {
            errors.image = text.invoke_image_options();
        } else if !valid_registry_image(&d.image) {
            errors.image = text.invoke_image_reference();
        }
    }
    if !d
        .cpu
        .parse::<u32>()
        .is_ok_and(|n| (1..=limits.logical_cpus).contains(&n))
    {
        errors.cpu = text.invoke_cpu_range_error(limits.logical_cpus.to_string().into());
    }
    let max_memory = limits.physical_memory_mib / 2;
    if !d
        .memory
        .parse::<u64>()
        .is_ok_and(|n| (256..=max_memory).contains(&n))
    {
        errors.memory = text.invoke_memory_range_error(max_memory.to_string().into());
    }
    if supports_disks {
        for (field, error) in [
            (&d.storage, &mut errors.storage),
            (&d.overlay, &mut errors.overlay),
        ] {
            if !field.bytes().all(|c| c.is_ascii_digit())
                || !field
                    .parse::<u64>()
                    .is_ok_and(|n| (1..=vmstudio_domain::storage::MAX_GIB).contains(&n))
            {
                *error = text.invoke_disk_range_error();
            }
        }
    }
    errors
}

pub(super) fn space_warning(
    text: &Messages,
    data: &str,
    system: &str,
    available: Option<u64>,
) -> String {
    let Some(free) = available else {
        return String::new();
    };
    let Some(s) = disks::sizes(data, system) else {
        return String::new();
    };
    if [s.storage, s.overlay]
        .into_iter()
        .all(|n| (1..=vmstudio_domain::storage::MAX_GIB).contains(&n))
        && (s.storage + s.overlay) * (1 << 30) > free
    {
        text.invoke_storage_warning(format!("{:.1}", free as f64 / 1e9).into())
            .to_string()
    } else {
        String::new()
    }
}

pub(super) fn install(ui: &Shell, sender: &crate::worker::CommandSender, limits: HostLimits) {
    ui.on_needs_agent_memory_note(|destinations, memory| {
        memory.parse::<u64>().is_ok_and(|mib| mib < 4096)
            && super::egress::decode(&destinations)
                .is_some_and(|selection| selection.items.iter().any(|id| id == "claude-code"))
    });
    ui.on_normalize_image(|input| normalize_image(&input).into());
    ui.set_cpu_range(
        ui.global::<Messages>()
            .invoke_cpu_range(limits.logical_cpus.to_string().into()),
    );
    ui.set_memory_range(
        ui.global::<Messages>()
            .invoke_memory_range((limits.physical_memory_mib / 2).to_string().into()),
    );
    let weak = ui.as_weak();
    ui.on_suggest_vm_name(move || {
        let Some(ui) = weak.upgrade() else {
            return "vmstudio-1".into();
        };
        let rows = ui.get_info();
        (1..)
            .map(|i| format!("vmstudio-{i}"))
            .find(|name| !rows.iter().any(|r| r.name == name.as_str()))
            .unwrap()
            .into()
    });
    let weak = ui.as_weak();
    ui.on_validate(move |d, rows| {
        let Some(ui) = weak.upgrade() else {
            return Issues::default();
        };
        issues(
            &ui.global::<Messages>(),
            &d,
            &rows,
            limits,
            ui.global::<VmActions>().get_supports_disks(),
        )
    });
    let weak = ui.as_weak();
    ui.on_space_warning(move |storage, overlay| {
        let Some(ui) = weak.upgrade() else {
            return Default::default();
        };
        let version = ui.get_active_version();
        let free = crate::live::app_dir("LOCALAPPDATA")
            .ok()
            .and_then(|dir| vmstudio_backend_smolvm::version_root(&dir, &version).ok())
            .and_then(|dir| {
                dir.ancestors()
                    .find(|p| p.exists())
                    .and_then(|p| crate::worker::checkpoints::free_space(p).ok())
            });
        space_warning(&ui.global::<Messages>(), &storage, &overlay, free).into()
    });
    let weak = ui.as_weak();
    ui.on_for_selection(move |name| {
        if let Some(ui) = weak.upgrade() {
            if let Some(i) = ui.get_info().iter().position(|r| r.name == name) {
                ui.set_selected(i as i32);
            }
            ui.invoke_focus_list();
        }
    });
    let weak = ui.as_weak();
    let sender = sender.clone();
    ui.on_submit_create(move |d| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_pending()
            || !ui.get_can_create()
            || (ui.get_custom_image() && d.image.is_empty())
            || issues(
                &ui.global::<Messages>(),
                &d,
                &ui.get_info(),
                limits,
                ui.global::<VmActions>().get_supports_disks(),
            ) != Issues::default()
        {
            return;
        }
        let (Ok(cpus), Ok(memory_mib)) = (d.cpu.parse(), d.memory.parse()) else {
            return;
        };
        let mut disks = vmstudio_domain::storage::DiskChanges::default();
        if ui.global::<VmActions>().get_supports_disks() {
            let Some(sizes) = disks::sizes(&d.storage, &d.overlay) else {
                return;
            };
            let Some(defaults) = disks::sizes(&ui.get_default_storage(), &ui.get_default_overlay())
            else {
                return;
            };
            disks.storage = (sizes.storage != defaults.storage).then_some(sizes.storage);
            disks.overlay = (sizes.overlay != defaults.overlay).then_some(sizes.overlay);
        }
        let Some(destinations) = super::egress::decode(&d.destinations)
            .and_then(|s| s.resolve(vmstudio_domain::egress::CATALOG))
        else {
            return;
        };
        let action = Action::Create {
            creation_id: None,
            image: (!d.image.is_empty()).then(|| d.image.to_string()),
            cpus,
            memory_mib,
            network: d.network,
            destinations: destinations.into_iter().collect(),
            disks,
        };
        ui.set_create_error("".into());
        if sender
            .send(Command::request(d.name.to_string(), action))
            .is_ok()
        {
            ui.set_pending(true);
        } else {
            ui.set_create_error(ui.global::<Messages>().invoke_queue_reopen());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warning_uses_state_volume_free_bytes_and_allows_exact_capacity() {
        let ui = super::super::visual_states::offscreen_shell();
        assert!(space_warning(&ui.global::<Messages>(), "1", "1", Some(2 << 30)).is_empty());
        assert!(
            space_warning(&ui.global::<Messages>(), "1", "1", Some(2_000_000_000))
                .contains("2.0 GB")
        );
        assert!(space_warning(&ui.global::<Messages>(), "33", "1", Some(0)).is_empty());
    }
    #[test]
    fn pull_text_accepts_only_the_reference_and_reports_options() {
        let ui = super::super::visual_states::offscreen_shell();
        for tool in ["docker", "podman", "nerdctl"] {
            assert_eq!(
                normalize_image(&format!("  {tool}  pull\talpine:3.20  ")),
                "alpine:3.20"
            );
        }
        assert_eq!(
            normalize_image(" debian:bookworm-slim "),
            "debian:bookworm-slim"
        );
        for text in [
            "docker pull -q alpine",
            "nerdctl --debug pull alpine",
            "podman pull alpine --all-tags",
        ] {
            let d = Draft {
                image: normalize_image(text).into(),
                network: true,
                ..Default::default()
            };
            let errors = issues(
                &ui.global::<Messages>(),
                &d,
                &ModelRc::default(),
                HostLimits {
                    logical_cpus: 4,
                    physical_memory_mib: 8192,
                },
                false,
            );
            assert!(errors.image.contains("オプション"));
        }
        for text in [
            "docker run alpine",
            "docker pull alpine extra",
            "docker pull x.tar",
        ] {
            assert!(!valid_registry_image(normalize_image(text)));
        }
    }
}
