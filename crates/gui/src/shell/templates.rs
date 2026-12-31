use super::*;
use crate::live;
use std::{cell::RefCell, rc::Rc};
use vmstudio_app::templates::{Template, Templates};
use vmstudio_domain::validation::HostLimits;

pub(super) type Store = Rc<RefCell<Templates>>;

fn publish(ui: &Shell, store: &Templates, message: &str) {
    let rows: Vec<_> = store
        .entries()
        .into_iter()
        .enumerate()
        .map(|(index, (name, template))| TemplateRow {
            label: if template.is_some() {
                name.into()
            } else if let Some(id) = store.unavailable_network_item(index) {
                ui.global::<Messages>()
                    .invoke_template_unknown_service(name.into(), id.into())
            } else {
                ui.global::<Messages>()
                    .invoke_unusable_template(name.into())
            },
            usable: template.is_some(),
            ..Default::default()
        })
        .collect();
    ui.set_templates(ModelRc::new(VecModel::from(rows)));
    ui.set_template_message(message.into());
    ui.set_templates_unreadable(store.unreadable);
}

fn report_edit(
    ui: &Shell,
    store: &Templates,
    result: Result<(), vmstudio_app::templates::TemplateError>,
    success: slint::SharedString,
) {
    match result {
        Ok(()) => {
            publish(ui, store, "");
            ui.invoke_show_success(success);
        }
        Err(error) => publish(ui, store, &messages::templates(ui, error)),
    }
}

fn apply_template(ui: &Shell, t: Template) {
    let sizes = disks::sizes(&ui.get_default_storage(), &ui.get_default_overlay())
        .map(|defaults| t.disk_sizes(defaults));
    ui.set_draft(Draft {
        name: ui.get_draft().name,
        image: t.image.into(),
        cpu: t.cpus.to_string().into(),
        memory: t.memory_mib.to_string().into(),
        storage: sizes
            .map(|s| s.storage.to_string().into())
            .unwrap_or_default(),
        overlay: sizes
            .map(|s| s.overlay.to_string().into())
            .unwrap_or_default(),
        network: t.network,
        destinations: super::egress::encode(&t.egress),
    });
}

pub(super) fn install(ui: &Shell, limits: HostLimits, simulation: bool) -> Store {
    let dir = live::app_dir("APPDATA")
        .ok()
        .map(|p| if simulation { p.join("simulation") } else { p });
    let store = Rc::new(RefCell::new(Templates::load(dir, limits)));
    let warning = if store.borrow().unreadable {
        ui.global::<Messages>().invoke_templates_read_error()
    } else {
        Default::default()
    };
    publish(ui, &store.borrow(), &warning);
    let weak = ui.as_weak();
    let current = store.clone();
    ui.on_apply_template(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        if let Some((_, Some(t))) = current.borrow().entries().into_iter().nth(index as usize) {
            apply_template(&ui, t);
            ui.set_template_message("".into());
        }
    });
    let weak = ui.as_weak();
    let current = store.clone();
    ui.on_save_template(move |name, d| {
        let Some(ui) = weak.upgrade() else {
            return false;
        };
        let (Ok(cpus), Ok(memory_mib)) = (d.cpu.parse(), d.memory.parse()) else {
            ui.set_template_save_error(ui.global::<Messages>().invoke_template_integers());
            return false;
        };
        if ui.global::<VmActions>().get_supports_disks()
            && disks::sizes(&d.storage, &d.overlay).is_none()
        {
            ui.set_template_save_error(ui.global::<Messages>().invoke_template_disk_range());
            return false;
        }
        let Some(egress) = super::egress::decode(&d.destinations) else {
            return false;
        };
        let result = current.borrow_mut().add(Template {
            name: name.to_string(),
            image: d.image.to_string(),
            cpus,
            memory_mib,
            network: d.network,
            egress,
            storage_gib: d.storage.parse().ok(),
            overlay_gib: d.overlay.parse().ok(),
        });
        match result {
            Ok(()) => {
                publish(&ui, &current.borrow(), "");
                ui.invoke_show_success(ui.global::<Messages>().invoke_template_saved());
                true
            }
            Err(err) => {
                ui.set_template_save_error(messages::templates(&ui, err));
                false
            }
        }
    });
    store
}
pub(super) fn wire_settings(ui: &Shell, store: Store) {
    let weak = ui.as_weak();
    let current = store.clone();
    ui.on_rename_template(move |index, name| {
        let Some(ui) = weak.upgrade() else { return };
        let result = current.borrow_mut().rename(index as usize, &name);
        report_edit(
            &ui,
            &current.borrow(),
            result,
            ui.global::<Messages>().invoke_template_updated(),
        );
        if result.is_ok() {
            ui.set_template_selection(-1);
        }
    });
    let weak = ui.as_weak();
    ui.on_remove_template(move |name| {
        let Some(ui) = weak.upgrade() else { return };
        let index = store
            .borrow()
            .entries()
            .iter()
            .position(|(key, _)| key == name.as_str());
        let Some(index) = index else {
            publish(
                &ui,
                &store.borrow(),
                &ui.global::<Messages>().invoke_template_changed(),
            );
            return;
        };
        let result = store.borrow_mut().remove(index);
        report_edit(
            &ui,
            &store.borrow(),
            result,
            ui.global::<Messages>().invoke_template_deleted(),
        );
        if result.is_ok() {
            ui.set_template_selection(-1);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_note_follows_the_current_draft_without_changing_validation() {
        let ui = super::super::visual_states::offscreen_shell();
        let (tx, _) = crate::worker::channel();
        super::super::create_pane::install(
            &ui,
            &tx,
            HostLimits {
                logical_cpus: 2,
                physical_memory_mib: 16384,
            },
        );
        ui.set_list_readiness(ListReadiness::Ready);
        ui.set_default_storage("20".into());
        ui.set_default_overlay("10".into());
        ui.set_page(Page::CreateBlank);
        assert_eq!(ui.get_draft().memory, "1024");
        let mut draft = ui.get_draft();
        draft.name = "vmstudio-example".into();
        draft.storage = "20".into();
        draft.overlay = "10".into();
        draft.cpu = "1".into();
        let claude = &["claude-code"][..];
        let both = &["claude-code", "codex"][..];
        for (lang, note) in [
            (
                "ja",
                "Claude Code の公式ドキュメントでは、4 GB 以上のメモリが必要とされています。",
            ),
            (
                "",
                "Claude Code’s documentation says it needs at least 4 GB of memory.",
            ),
        ] {
            slint::select_bundled_translation(lang).unwrap();
            for (ids, memory, shown, enabled) in [
                (claude, "4095", true, true),
                (claude, "4096", false, true),
                (both, "1024", true, true),
                (&["codex"][..], "1024", false, true),
                (&[][..], "1024", false, true),
                (claude, "", false, false),
                (claude, "bad", false, false),
                (claude, "255", true, false),
                (claude, "8193", false, false),
            ] {
                draft.memory = memory.into();
                draft.destinations = ids.iter().fold(Default::default(), |draft, id| {
                    ui.global::<VmActions>()
                        .invoke_toggle_service(draft, (*id).into())
                });
                ui.set_draft(draft.clone());
                assert_eq!(
                    ui.get_memory_note(),
                    if shown { note } else { "" },
                    "{ids:?} {memory}"
                );
                assert_eq!(ui.get_can_submit_create(), enabled, "{ids:?} {memory}");
                assert_eq!(ui.get_draft().memory, memory);
            }
            for memory_mib in [1024, 4096] {
                apply_template(
                    &ui,
                    Template {
                        name: "sample".into(),
                        image: String::new(),
                        cpus: 1,
                        memory_mib,
                        network: false,
                        storage_gib: None,
                        overlay_gib: None,
                        egress: vmstudio_domain::egress::EgressSelection {
                            items: vec!["claude-code".into()],
                            ..Default::default()
                        },
                    },
                );
                assert_eq!(
                    ui.get_memory_note(),
                    if memory_mib == 1024 { note } else { "" }
                );
                assert!(ui.get_can_submit_create());
            }
        }
    }
}
