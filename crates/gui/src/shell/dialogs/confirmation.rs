use super::*;
use crate::worker::checkpoints::Command as CheckpointCommand;
use slint::Model;
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

enum Target {
    Vm {
        name: String,
        checkpoints: BTreeSet<String>,
    },
    Branch(String),
    Network(String),
    Grow(String, vmstudio_domain::storage::DiskSizes),
    Release(String),
    Reset,
    Checkpoint {
        id: String,
        name: String,
    },
    Template(String),
}

fn checkpoint_ids(ui: &Shell, vm: &str) -> BTreeSet<String> {
    ui.get_checkpoints()
        .iter()
        .filter(|row| !row.foreign_root && row.source == vm)
        .map(|row| row.id.to_string())
        .collect()
}

impl Target {
    fn title(&self, text: &Messages) -> slint::SharedString {
        match self {
            Self::Vm { .. } => text.invoke_confirm_delete_vm(),
            Self::Grow(..) => text.invoke_confirm_grow(),
            Self::Branch(_) => text.invoke_confirm_branch(),
            Self::Network(_) => text.invoke_confirm_network(),
            Self::Release(_) => text.invoke_confirm_release(),
            Self::Reset => text.invoke_confirm_reset(),
            Self::Checkpoint { .. } => text.invoke_confirm_delete_checkpoint(),
            Self::Template(_) => text.invoke_confirm_delete_template(),
        }
    }
    fn label(&self, text: &Messages) -> slint::SharedString {
        match self {
            Self::Vm { name, .. }
            | Self::Grow(name, _)
            | Self::Branch(name)
            | Self::Release(name)
            | Self::Network(name) => text.invoke_target_vm(name.as_str().into()),
            Self::Checkpoint { name, .. } => text.invoke_target_checkpoint(name.as_str().into()),
            Self::Template(name) => text.invoke_target_template(name.as_str().into()),
            Self::Reset => Default::default(),
        }
    }
    fn action(&self, text: &Messages) -> slint::SharedString {
        match self {
            Self::Vm { .. } | Self::Checkpoint { .. } | Self::Template(_) => text.invoke_delete(),
            Self::Branch(_) => text.invoke_action_branch(),
            Self::Grow(..) => text.invoke_action_grow(),
            Self::Network(_) => text.invoke_action_network(),
            Self::Release(_) => text.invoke_action_release(),
            Self::Reset => text.invoke_action_reset(),
        }
    }
    fn valid(&self, ui: &Shell, templates: &templates::Store) -> bool {
        match self {
            Self::Vm { name, checkpoints } => {
                ui.get_info()
                    .iter()
                    .any(|r| r.name == name.as_str() && r.delete_allowed)
                    && checkpoint_ids(ui, name) == *checkpoints
            }
            Self::Grow(name, before) => ui.get_info().iter().any(|row| {
                row.name == name.as_str()
                    && row.grow_block.is_empty()
                    && disks::sizes(&row.storage.value, &row.overlay.value) == Some(*before)
            }),
            Self::Network(name) => ui.get_info().iter().any(|r| {
                r.name == name.as_str() && r.network_editable && r.network_known && !r.network_on
            }),
            Self::Branch(name) => ui
                .get_info()
                .iter()
                .any(|r| r.name == name.as_str() && r.branchable),
            Self::Release(name) => ui
                .get_info()
                .iter()
                .any(|r| r.name == name.as_str() && r.uncertain),
            Self::Reset => ui.get_can_reset(),
            Self::Checkpoint { id, name } => ui
                .get_checkpoints()
                .iter()
                .any(|r| r.id == id.as_str() && r.name == name.as_str() && r.remove),
            Self::Template(name) => templates
                .borrow()
                .entries()
                .iter()
                .any(|(key, _)| key == name),
        }
    }
    fn dispatch(self, ui: &Shell, sender: &crate::worker::CommandSender) {
        let command = match self {
            Self::Vm { name, checkpoints } => Command::ConfirmedDelete(name, checkpoints),
            Self::Branch(name) => Command::request(
                name,
                Action::Branch {
                    child: ui.get_branch_name().to_string(),
                },
            ),
            Self::Grow(name, before) => {
                let Some(after) = disks::sizes(&ui.get_new_storage(), &ui.get_new_overlay()) else {
                    return;
                };
                if after.growth_from(before).is_none() {
                    return;
                }
                Command::request(name, Action::GrowDisks { before, after })
            }
            Self::Network(name) => Command::request(name, Action::SetNetwork(true)),
            Self::Release(name) => Command::Release(name),
            Self::Reset => Command::ResetJournal,
            Self::Checkpoint { id, .. } => Command::Checkpoint(CheckpointCommand::Delete(id)),
            Self::Template(name) => {
                ui.invoke_remove_template(name.into());
                return;
            }
        };
        submit(ui, sender, command);
    }
}

pub(super) fn install(ui: &Shell, sender: &crate::worker::CommandSender, store: templates::Store) {
    let pending: Rc<RefCell<Option<(u64, Target)>>> = Rc::default();
    let weak = ui.as_weak();
    let targets = pending.clone();
    let templates = store.clone();
    let origin = sender.clone();
    let open = Rc::new(move |target: Target, message: String| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_modal_open() || !target.valid(&ui, &templates) {
            return;
        }
        ui.set_confirm_title(target.title(&ui.global::<Messages>()));
        ui.set_confirm_target(target.label(&ui.global::<Messages>()));
        ui.set_confirm_paragraphs(crate::shell::confirmation_paragraphs(&message));
        ui.set_confirm_action(target.action(&ui.global::<Messages>()));
        ui.set_confirm_danger(matches!(
            target,
            Target::Vm { .. }
                | Target::Checkpoint { .. }
                | Target::Template(_)
                | Target::Release(_)
                | Target::Reset
        ));
        ui.set_confirm_grow(matches!(target, Target::Grow(..)));
        ui.set_confirm_branch(matches!(target, Target::Branch(_)));
        ui.set_confirm_help(match target {
            Target::Release(_) => ConfirmHelp::Lock,
            Target::Reset => ConfirmHelp::Journal,
            _ => ConfirmHelp::None,
        });
        if let Target::Branch(ref name) = target {
            let stem: String = name.chars().take(100).collect();
            let trimmed = stem.trim_end_matches('-');
            let prefix = if vmstudio_backend_smolvm::codec::valid_vm_name(trimmed) {
                trimmed
            } else {
                "vmstudio"
            };
            let suggestion = (1..)
                .map(|n| format!("{prefix}-branch-{n}"))
                .find(|n| ui.invoke_child_available(n.as_str().into()))
                .unwrap();
            ui.set_branch_name(suggestion.into());
        }
        targets.replace(Some((origin.generation(), target)));
        ui.set_modal_open(true);
    });
    let weak = ui.as_weak();
    ui.on_name_issue(move |name, rows| {
        weak.upgrade()
            .map(|ui| crate::shell::create_pane::name_issue(&ui.global::<Messages>(), &name, &rows))
            .unwrap_or_default()
    });
    let weak = ui.as_weak();
    let show = open.clone();
    let local = ui.as_weak();
    ui.on_growth_issue(move |a, b, c, d| {
        let Some(ui) = local.upgrade() else {
            return Default::default();
        };
        let valid = disks::sizes(&a, &b)
            .zip(disks::sizes(&c, &d))
            .and_then(|(old, new)| new.growth_from(old))
            .is_some();
        if valid {
            "".into()
        } else {
            ui.global::<Messages>().invoke_grow_invalid()
        }
    });
    ui.on_ask_grow(move |name| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let Some(row) = ui
            .get_info()
            .iter()
            .find(|r| r.name == name && r.grow_block.is_empty())
        else {
            return;
        };
        let Some(before) = disks::sizes(&row.storage.value, &row.overlay.value) else {
            return;
        };
        ui.set_new_storage(row.storage.value.clone());
        ui.set_new_overlay(row.overlay.value.clone());
        ui.set_grow_source(row);
        show(
            Target::Grow(name.to_string(), before),
            ui.global::<Messages>().invoke_no_shrink().to_string(),
        );
    });
    let weak = ui.as_weak();
    let show = open.clone();
    ui.on_ask_delete(move |name| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(row) = ui
            .get_info()
            .iter()
            .find(|r| r.name == name && r.delete_allowed)
        else {
            return;
        };
        let reason =
            crate::presentation::delete_consequences(&ui.global::<Messages>(), &row.delete_note);
        show(
            Target::Vm {
                checkpoints: checkpoint_ids(&ui, &name),
                name: name.to_string(),
            },
            reason,
        );
    });
    let show = open.clone();
    let weak = ui.as_weak();
    ui.on_ask_branch(move |name| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let Some(row) = ui.get_info().iter().find(|row| row.name == name) else {
            return;
        };
        let message = disks::branch_message(
            &ui.global::<Messages>(),
            &row,
            ui.global::<VmActions>().get_supports_disks(),
        );
        show(Target::Branch(name.to_string()), message);
    });
    let weak = ui.as_weak();
    let show = open.clone();
    let tx = sender.clone();
    ui.global::<VmActions>().on_change_network(move |name, on| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_modal_open() {
            return;
        }
        if on {
            show(
                Target::Network(name.to_string()),
                ui.global::<Messages>()
                    .invoke_network_consequence()
                    .to_string(),
            );
        } else if ui
            .get_info()
            .iter()
            .any(|r| r.name == name && r.network_editable && r.network_known && r.network_on)
        {
            submit(
                &ui,
                &tx,
                Command::request(name.to_string(), Action::SetNetwork(false)),
            );
        }
    });
    let show = open.clone();
    let local = ui.as_weak();
    ui.on_ask_reset(move || {
        let Some(ui) = local.upgrade() else {
            return;
        };
        show(
            Target::Reset,
            ui.global::<Messages>()
                .invoke_reset_consequence()
                .to_string(),
        )
    });
    let weak = ui.as_weak();
    let show = open.clone();
    ui.global::<VmActions>().on_ask_release(move || {
        if let Some(ui) = weak.upgrade() {
            show(
                Target::Release(ui.get_vm_name().to_string()),
                ui.global::<Messages>()
                    .invoke_release_consequence()
                    .to_string(),
            );
        }
    });
    let show = open.clone();
    let local = ui.as_weak();
    ui.global::<VmActions>()
        .on_ask_delete_checkpoint(move |id, name| {
            let Some(ui) = local.upgrade() else {
                return;
            };
            show(
                Target::Checkpoint {
                    id: id.to_string(),
                    name: name.to_string(),
                },
                ui.global::<Messages>()
                    .invoke_delete_checkpoint_consequence()
                    .to_string(),
            );
        });
    let templates = store.clone();
    let local = ui.as_weak();
    ui.on_ask_delete_template(move |index| {
        let Some(ui) = local.upgrade() else {
            return;
        };
        if let Some((key, _)) = templates.borrow().entries().into_iter().nth(index as usize) {
            open(
                Target::Template(key),
                ui.global::<Messages>()
                    .invoke_delete_template_consequence()
                    .to_string(),
            );
        }
    });
    let targets = pending.clone();
    let weak = ui.as_weak();
    let templates = store.clone();
    let origin = sender.clone();
    ui.on_validate_confirm(move || {
        let Some(ui) = weak.upgrade() else { return };
        if targets
            .borrow()
            .as_ref()
            .is_some_and(|(g, t)| *g != origin.generation() || !t.valid(&ui, &templates))
        {
            targets.take();
            finish(&weak);
            ui.set_message(ui.global::<Messages>().invoke_target_changed());
        }
    });
    let weak = ui.as_weak();
    let tx = sender.clone();
    ui.on_answer_confirm(move |ok| {
        let Some(ui) = weak.upgrade() else { return };
        if ok && ui.get_confirm_branch() && !ui.invoke_child_available(ui.get_branch_name()) {
            return;
        }
        let Some((generation, target)) = pending.take() else {
            return;
        };
        finish(&weak);
        if ok && generation == tx.generation() {
            if target.valid(&ui, &store) {
                target.dispatch(&ui, &tx);
            } else {
                ui.set_message(ui.global::<Messages>().invoke_target_changed());
            }
        }
    });
}
