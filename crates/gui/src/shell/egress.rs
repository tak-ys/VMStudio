use super::*;
use slint::{Model, SharedString};
use vmstudio_domain::egress::{Destination, DestinationChange, HostError, HostMatch, NetworkRules};

use vmstudio_domain::egress::{between, permitted_changes, EgressSelection, CATALOG, CATALOG_DATE};
pub(super) fn decode(value: &str) -> Option<EgressSelection> {
    if value.is_empty() {
        Some(EgressSelection::default())
    } else {
        serde_json::from_str(value).ok()
    }
}
pub(super) fn encode(selection: &EgressSelection) -> SharedString {
    if selection.is_empty() {
        SharedString::default()
    } else {
        serde_json::to_string(selection)
            .expect("serializable selection")
            .into()
    }
}
fn toggle_item(selection: &mut EgressSelection, id: &str) -> bool {
    if !CATALOG
        .iter()
        .any(|i| i.id == id && i.selectable() && !i.conflicts_with(&selection.destinations))
    {
        return false;
    }
    if let Some(index) = selection.items.iter().position(|s| s == id) {
        selection.items.remove(index);
    } else {
        selection.items.push(id.to_owned());
    }
    true
}
fn kind(suffix: bool) -> HostMatch {
    if suffix {
        HostMatch::WithSubdomains
    } else {
        HostMatch::Exact
    }
}

pub(super) fn readback(
    text: &Messages,
    rules: &NetworkRules,
    configured: bool,
) -> (SharedString, SharedString, ModelRc<SharedString>) {
    let selected = configured.then(|| rules.destinations()).flatten();
    let snapshot = selected
        .as_ref()
        .map(|_| serde_json::to_string(rules).expect("serializable network rules"))
        .unwrap_or_default();
    let mut lines = Vec::new();
    if selected.is_none() {
        if let Some(hosts) = &rules.hosts {
            lines.push(text.invoke_recorded_hosts(hosts.join(", ").into()));
        }
        if let Some(exceptions) = &rules.private_exceptions {
            lines.push(text.invoke_private_exceptions(exceptions.join(", ").into()));
        }
    }
    if let Some(cidrs) = &rules.cidrs {
        lines.push(
            text.invoke_recorded_cidrs(cidrs.len().to_string().into(), cidrs.join(", ").into()),
        );
        lines.push(text.invoke_cidr_source());
    }
    // Only recorded bindings with readable destinations belong in the UI.
    if let Some(entries) = rules
        .bindings
        .as_deref()
        .and_then(|s| serde_json::from_str::<Vec<serde_json::Value>>(s).ok())
    {
        for entry in entries {
            if let Some(hosts) = entry["hosts"]
                .as_array()
                .filter(|hosts| !hosts.is_empty())
                .and_then(|a| a.iter().map(|h| h.as_str()).collect::<Option<Vec<_>>>())
            {
                lines.push(text.invoke_credential_destinations(hosts.join(", ").into()));
            }
        }
    }
    (
        snapshot.into(),
        encode(&EgressSelection::from_observed(
            selected.unwrap_or_default(),
            CATALOG,
        )),
        if lines.is_empty() {
            Default::default()
        } else {
            ModelRc::new(VecModel::from(lines))
        },
    )
}

pub(super) fn install(ui: &Shell, sender: &crate::worker::CommandSender) {
    let actions = ui.global::<VmActions>();
    // A readback partitions the allowed hosts between complete services and manual entries.
    actions.on_single_selection(|value| {
        decode(&value).is_some_and(|s| s.items.len() + s.destinations.len() == 1)
    });
    actions.on_host_rows(|value| {
        let rows = decode(&value)
            .unwrap_or_default()
            .destinations
            .into_iter()
            .map(|d| HostRow {
                host: d.host.into(),
                suffix: d.kind == HostMatch::WithSubdomains,
            })
            .collect::<Vec<_>>();
        ModelRc::new(VecModel::from(rows))
    });
    let weak = ui.as_weak();
    actions.on_host_error(move |value, host, suffix| {
        let Some(ui) = weak.upgrade() else {
            return Default::default();
        };
        let text = ui.global::<Messages>();
        match Destination::new(&host, kind(suffix)) {
            Err(HostError::Empty) => text.invoke_enter_host(),
            Err(HostError::Pattern) => text.invoke_host_pattern_error(),
            Err(HostError::Address) => text.invoke_host_address_error(),
            Ok(d)
                if decode(&value)
                    .and_then(|s| s.resolve(CATALOG))
                    .is_none_or(|rows| {
                        rows.iter().any(|r| r.host.eq_ignore_ascii_case(&d.host))
                    }) =>
            {
                text.invoke_duplicate_host()
            }
            Ok(_) => Default::default(),
        }
    });
    actions.on_draft_change(|value, host, suffix, remove| {
        let Some(mut selection) = decode(&value) else {
            return value;
        };
        let Ok(d) = Destination::new(&host, kind(suffix)) else {
            return value;
        };
        let hosts = &mut selection.destinations;
        if remove {
            hosts.retain(|h| h != &d);
        } else if !hosts.iter().any(|h| h.host.eq_ignore_ascii_case(&d.host)) {
            hosts.push(d);
        }
        encode(&selection)
    });
    actions.on_service_rows(|value, agent| {
        let selection = decode(&value).unwrap_or_default();
        let rows = CATALOG
            .iter()
            .filter(|i| i.agent == agent && i.selectable())
            .map(|item| ServiceRow {
                id: item.id.into(),
                label: item.label.into(),
                conflict: item.conflicts_with(&selection.destinations),
                selected: selection.items.iter().any(|s| s == item.id),
                source: item.source.into(),
                verified: item.verified_on.unwrap_or_default().into(),
                revision: CATALOG_DATE.into(),
                hosts: ModelRc::new(VecModel::from(
                    item.hosts
                        .iter()
                        .map(|(host, kind)| HostRow {
                            host: (*host).into(),
                            suffix: *kind == HostMatch::WithSubdomains,
                        })
                        .collect::<Vec<_>>(),
                )),
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            ModelRc::default()
        } else {
            ModelRc::new(VecModel::from(rows))
        }
    });
    actions.on_toggle_service(|value, id| {
        let Some(mut selection) = decode(&value) else {
            return value;
        };
        if !toggle_item(&mut selection, &id) {
            return value;
        }
        encode(&selection)
    });
    let weak = ui.as_weak();
    let tx = sender.clone();
    actions.on_edit_destination(
        move |name, running, snapshot, host, suffix, remove, service| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_modal_open()
                || !ui.get_info().iter().any(|r| {
                    r.name == name
                        && r.destination_editable
                        && r.network_snapshot == snapshot
                        && r.running == running
                })
            {
                return;
            }
            let Ok(before) = serde_json::from_str::<NetworkRules>(&snapshot) else {
                return;
            };
            let changes = if service {
                let Some(hosts) = before.destinations() else {
                    return;
                };
                let mut selection = EgressSelection::from_observed(hosts.clone(), CATALOG);
                if !toggle_item(&mut selection, &host) {
                    return;
                }
                let Some(desired) = selection.resolve(CATALOG) else {
                    return;
                };
                between(&hosts, &desired)
            } else {
                let Ok(destination) = Destination::new(&host, kind(suffix)) else {
                    return;
                };
                vec![DestinationChange {
                    destination,
                    remove,
                }]
            };
            if !permitted_changes(&before, &changes) {
                return;
            }
            let state = if running {
                State::Running
            } else {
                State::Stopped
            };
            submit(
                &ui,
                &tx,
                Command::request(
                    name.to_string(),
                    Action::EditDestination {
                        state,
                        before,
                        changes,
                    },
                ),
            );
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binding_text_requires_recorded_destinations_in_both_languages() {
        let ui = super::super::visual_states::offscreen_shell();
        let fixtures: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../contracts/smolvm/1.46.5/machines.json"
        ))
        .unwrap();
        let recorded = fixtures["bound"]["status"]["credentials"].to_string();
        for (lang, label) in [
            ("ja", "認証の置き換えの接続先: receiver.invalid"),
            ("", "Credential destinations: receiver.invalid"),
        ] {
            slint::select_bundled_translation(lang).unwrap();
            let text = ui.global::<Messages>();
            for bindings in [
                None,
                Some("[]"),
                Some("null"),
                Some("[{}]"),
                Some(recorded.as_str()),
            ] {
                let rules = NetworkRules {
                    hosts: Some(vec!["=github.com".into(), "=api.github.com".into()]),
                    private_exceptions: Some(vec![]),
                    bindings: bindings.map(str::to_owned),
                    ..Default::default()
                };
                let (snapshot, _, lines) = readback(&text, &rules, true);
                assert_eq!(
                    serde_json::from_str::<NetworkRules>(&snapshot).unwrap(),
                    rules
                );
                if bindings == Some(recorded.as_str()) {
                    assert_eq!(lines.row_count(), 1);
                    assert_eq!(lines.row_data(0).unwrap(), label);
                } else {
                    assert_eq!(lines.row_count(), 0);
                }
            }
        }
    }

    #[test]
    fn github_requires_both_exact_hosts_and_rejects_a_conflicting_manual_entry() {
        let ui = super::super::visual_states::offscreen_shell();
        let actions = ui.global::<VmActions>();
        for host in ["github.com", "api.github.com"] {
            let conflict = actions.invoke_draft_change(
                "".into(),
                host.to_ascii_uppercase().into(),
                true,
                false,
            );
            let github = actions
                .invoke_service_rows(conflict.clone(), false)
                .iter()
                .find(|r| r.id == "github")
                .unwrap();
            assert!(github.conflict);
            assert_eq!(
                actions.invoke_toggle_service(conflict.clone(), "github".into()),
                conflict
            );
        }
        let selected = actions.invoke_toggle_service("".into(), "github".into());
        assert!(actions.invoke_single_selection(selected.clone()));
        assert!(actions
            .invoke_toggle_service(selected, "github".into())
            .is_empty());
    }

    #[test]
    fn both_languages_expose_only_verified_items_and_preserve_the_match_kind() {
        let ui = super::super::visual_states::offscreen_shell();
        for language in ["ja", ""] {
            slint::select_bundled_translation(language).unwrap();
            let actions = ui.global::<VmActions>();
            let agents = actions.invoke_service_rows("".into(), true);
            assert_eq!(agents.row_count(), 2);
            let mut combined = SharedString::default();
            for (row, (id, label, count)) in agents
                .iter()
                .zip([("claude-code", "Claude Code", 4), ("codex", "Codex", 3)])
            {
                assert_eq!(row.id, id);
                assert_eq!(row.label, label);
                assert!(!row.selected);
                assert_eq!(row.hosts.row_count(), count);
                assert!(row.hosts.iter().all(|host| !host.suffix));
                assert_eq!(row.source, "1.46.5");
                assert_eq!(row.verified, "2026-12-31");
                assert_eq!(row.revision, "2026-12-31");
                let conflict = actions.invoke_draft_change(
                    "".into(),
                    row.hosts.row_data(0).unwrap().host,
                    true,
                    false,
                );
                assert_eq!(
                    actions.invoke_toggle_service(conflict.clone(), row.id.clone()),
                    conflict
                );
                combined = actions.invoke_toggle_service(combined, row.id);
            }
            assert!(actions
                .invoke_service_rows(combined.clone(), true)
                .iter()
                .all(|r| r.selected));
            assert_eq!(
                decode(&combined).unwrap().resolve(CATALOG).unwrap().len(),
                7
            );
            assert!(!actions.invoke_single_selection(combined.clone()));
            let one = actions.invoke_toggle_service(combined, "codex".into());
            assert!(actions.invoke_single_selection(one.clone()));
            assert!(actions
                .invoke_toggle_service(one, "claude-code".into())
                .is_empty());
            let conflict = actions.invoke_draft_change("".into(), "PYPI.org".into(), true, false);
            let blocked = actions.invoke_service_rows(conflict.clone(), false);
            assert!(blocked.row_data(2).unwrap().conflict);
            assert!(!blocked.row_data(1).unwrap().conflict);
            assert!(!blocked.row_data(0).unwrap().conflict);
            assert_eq!(
                actions.invoke_toggle_service(conflict.clone(), "pypi".into()),
                conflict
            );
            let services = actions.invoke_service_rows("".into(), false);
            assert_eq!(services.row_count(), 4);
            let mut draft = SharedString::default();
            for (row, (id, label)) in services.iter().zip([
                ("github", "GitHub"),
                ("npm", "npm"),
                ("pypi", "PyPI"),
                ("crates-io", "crates.io"),
            ]) {
                assert_eq!(row.label, label);
                assert_eq!(row.id, id);
                assert!(!row.selected);
                assert!(row.hosts.iter().all(|host| !host.suffix));
                assert_eq!(row.source, "1.46.5");
                assert_eq!(
                    row.verified,
                    if id == "github" {
                        "2026-12-31"
                    } else {
                        "2026-12-30"
                    }
                );
                assert_eq!(row.revision, "2026-12-31");
                draft = actions.invoke_toggle_service(draft, row.id);
            }
            assert!(actions
                .invoke_service_rows(draft.clone(), false)
                .iter()
                .all(|r| r.selected));
            assert!(!actions.invoke_single_selection(draft.clone()));
            assert_eq!(decode(&draft).unwrap().resolve(CATALOG).unwrap().len(), 7);
            draft = actions.invoke_toggle_service(draft, "github".into());
            assert_eq!(decode(&draft).unwrap().resolve(CATALOG).unwrap().len(), 5);
            for id in ["pypi", "npm"] {
                draft = actions.invoke_toggle_service(draft, id.into());
            }
            assert!(actions.invoke_single_selection(draft.clone()));
            let mixed = actions.invoke_draft_change(draft.clone(), "pypi.org".into(), false, false);
            assert!(!actions.invoke_single_selection(mixed.clone()));
            let manual = actions.invoke_toggle_service(mixed, "crates-io".into());
            assert!(actions.invoke_single_selection(manual));
            assert!(actions
                .invoke_toggle_service(draft, "crates-io".into())
                .is_empty());
            assert!(!actions
                .invoke_host_error("".into(), "::1".into(), true)
                .is_empty());
            let draft = actions.invoke_draft_change("".into(), " example.org ".into(), true, false);
            let rows = actions.invoke_host_rows(draft.clone());
            assert!(rows.row_data(0).unwrap().suffix);
            assert_eq!(rows.row_data(0).unwrap().host, "example.org");
            assert!(!actions
                .invoke_host_error(draft.clone(), "EXAMPLE.ORG".into(), false)
                .is_empty());
            assert!(actions
                .invoke_draft_change(draft, "example.org".into(), true, true)
                .is_empty());
        }
    }
}
