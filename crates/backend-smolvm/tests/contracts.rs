use vmstudio_backend_smolvm::{parse_inventory, Machine};
use vmstudio_domain::{backend::Action, ListError, State};

const LS: &[u8] = include_bytes!("../../../contracts/smolvm/1.18.0/ls-running.json");
#[test]
fn inventory_and_status_fixtures() {
    check_machine_fixtures(
        LS,
        include_str!("../../../contracts/smolvm/1.18.0/status-created.json"),
        include_str!("../../../contracts/smolvm/1.18.0/status-stopped.json"),
        include_str!("../../../contracts/smolvm/1.18.0/status-running.json"),
        include_str!("../../../contracts/smolvm/1.18.0/missing.json"),
    );
}

#[test]
fn phase_two_candidate_inventory_and_status() {
    check_machine_fixtures(
        include_bytes!("../../../contracts/smolvm/1.35.4/ls-running.json"),
        include_str!("../../../contracts/smolvm/1.35.4/status-created.json"),
        include_str!("../../../contracts/smolvm/1.35.4/status-stopped.json"),
        include_str!("../../../contracts/smolvm/1.35.4/status-running.json"),
        include_str!("../../../contracts/smolvm/1.35.4/missing.json"),
    );
}

#[test]
fn configured_disks_distinguish_explicit_null_from_missing_or_invalid_fields() {
    use vmstudio_domain::DiskLimit::{Explicit, Unknown, VersionDefault};
    let mut row: serde_json::Value = serde_json::from_str(include_str!(
        "../../../contracts/smolvm/1.35.4/status-stopped.json"
    ))
    .unwrap();
    let limits = |row: &serde_json::Value| {
        let details = serde_json::from_value::<Machine>(row.clone())
            .unwrap()
            .into_details();
        (details.storage, details.overlay)
    };
    assert_eq!(limits(&row), (VersionDefault(20), VersionDefault(10)));
    row["storage_gb"] = 2.into();
    row["overlay_gb"] = 1.into();
    assert_eq!(limits(&row), (Explicit(2), Explicit(1)));
    row.as_object_mut().unwrap().remove("storage_gb");
    row["overlay_gb"] = "invalid".into();
    assert_eq!(limits(&row), (Unknown, Unknown));
    row["storage_gb"] = 1024.into();
    row["overlay_gb"] = 0.into();
    assert_eq!(limits(&row), (Explicit(1024), Unknown));
}

#[test]
fn unrestricted_138_inventory_keeps_the_network_switch() {
    let rows = parse_inventory(
        0,
        false,
        include_bytes!("../../../contracts/smolvm/1.38.0/ls-created-unrestricted.json"),
    )
    .unwrap();
    assert_eq!(
        rows["vmstudio-q34"].network_setting(),
        vmstudio_domain::NetworkSetting::Plain(true)
    );
}

#[test]
fn only_plain_network_records_offer_a_boolean_switch() {
    use serde_json::json;
    let base: serde_json::Value = serde_json::from_str(include_str!(
        "../../../contracts/smolvm/1.35.4/status-stopped.json"
    ))
    .unwrap();
    use vmstudio_domain::NetworkSetting::{Configured, Plain, Unknown};
    for enabled in [false, true] {
        let configured = if enabled { Configured } else { Unknown };
        let mut plain = base.clone();
        plain["network"] = json!(enabled);
        for (fields, expected) in [
            (json!({}), Plain(enabled)),
            (json!({"credentials": []}), Plain(enabled)),
            (json!({"block_private": []}), configured),
            (
                json!({"allowed_hosts": ["=example.org"], "block_private": []}),
                configured,
            ),
            (json!({"allowed_cidrs": ["192.0.2.0/24"]}), configured),
            (json!({"credentials": [{}]}), configured),
            (json!({"credentials": null}), Unknown),
            (json!({"allowed_hosts": null}), Unknown),
            (json!({"block_private": false}), Unknown),
            (json!({"network": "unknown"}), Unknown),
        ] {
            let mut row = plain.clone();
            row.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            let machine: Machine = serde_json::from_value(row).unwrap();
            assert_eq!(machine.network_setting(), expected, "{fields}");
            assert_eq!(machine.into_details().network, expected, "{fields}");
        }
    }
}

#[test]
fn image_comes_from_the_inventory_row() {
    let bytes = include_bytes!("../../../contracts/smolvm/1.35.4/ls-running.json");
    let mut fixture: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    let parse_image = |fixture: &serde_json::Value| {
        parse_inventory(0, false, &serde_json::to_vec(fixture).unwrap())
            .unwrap()
            .into_values()
            .next()
            .unwrap()
            .into_details()
            .image
    };
    assert_eq!(parse_image(&fixture), None);
    fixture[0]["image"] = "alpine:3.20".into();
    assert_eq!(parse_image(&fixture).as_deref(), Some("alpine:3.20"));
    fixture[0].as_object_mut().unwrap().remove("image");
    assert_eq!(parse_image(&fixture), None);
}

fn check_machine_fixtures(list: &[u8], created: &str, stopped: &str, running: &str, missing: &str) {
    let rows = parse_inventory(0, false, list).unwrap();
    let row = rows.values().next().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (row.display(), row.cpus, row.memory_mib),
        (State::Running, 1, 512)
    );
    for (raw, state) in [
        (created, State::Stopped),
        (stopped, State::Stopped),
        (running, State::Running),
    ] {
        let status: Machine = serde_json::from_str(raw).unwrap();
        assert_eq!(status.name, row.name);
        assert_eq!(status.display(), state);
    }
    let missing: serde_json::Value = serde_json::from_str(missing).unwrap();
    assert_eq!(
        parse_inventory(
            missing["code"].as_i64().unwrap() as i32,
            false,
            missing["stdout"].as_str().unwrap().as_bytes()
        )
        .unwrap_err(),
        ListError::NonzeroExit
    );
}
#[test]
fn partial_or_ambiguous_output_is_not_an_empty_inventory() {
    assert!(parse_inventory(0, false, b"[]").unwrap().is_empty());
    assert!(parse_inventory(0, true, b"[]").is_err());
    for bad in [b"{}".as_slice(), b"[", b"[{}]"] {
        assert!(parse_inventory(0, false, bad).is_err());
    }
    let mut rows: Vec<serde_json::Value> = serde_json::from_slice(LS).unwrap();
    rows[0].as_object_mut().unwrap().remove("state");
    let map = parse_inventory(0, false, &serde_json::to_vec(&rows).unwrap()).unwrap();
    assert_eq!(map.values().next().unwrap().display(), State::Unknown);
    rows.push(rows[0].clone());
    assert!(parse_inventory(0, false, &serde_json::to_vec(&rows).unwrap()).is_err());
}
#[test]
fn lineage_distinguishes_a_root_from_missing_or_invalid_evidence() {
    use vmstudio_domain::Parent;
    let mut row: serde_json::Value = serde_json::from_str(include_str!(
        "../../../contracts/smolvm/1.35.4/status-running.json"
    ))
    .unwrap();
    let parent = |row: &serde_json::Value| {
        serde_json::from_value::<Machine>(row.clone())
            .unwrap()
            .parent_machine
    };
    assert_eq!(parent(&row), Parent::Root);
    row.as_object_mut().unwrap().remove("parent_machine");
    assert_eq!(parent(&row), Parent::Unknown);
    row["parent_machine"] = serde_json::json!("--invalid");
    assert_eq!(parent(&row), Parent::Unknown);
    row["parent_machine"] = serde_json::json!("vmstudio-source");
    assert_eq!(parent(&row), Parent::Machine("vmstudio-source".into()));
}

#[test]
fn canonical_version() {
    use vmstudio_backend_smolvm::reported_version;
    assert_eq!(reported_version(b"smolvm 1.18.0\r\n"), Some("1.18.0"));
    assert_eq!(reported_version(b"smolvm 1.18.0\ntoken=private"), None);
    assert_eq!(reported_version(b"smolvm 1.18.x"), None);
    for good in [
        b"smolvm 1.35.4".as_slice(),
        b"smolvm 1.35.4\n",
        b"smolvm 1.35.4\r\n",
    ] {
        assert!(reported_version(good).is_some());
    }
    for bad in [
        b"smolvm 1.35.4-dev".as_slice(),
        b" smolvm 1.35.4",
        b"smolvm 1.35.4 ",
        b"smolvm 1.35.4\n\n",
        b"smolvm 65536.0.0",
        b"smolvm 1.00.2",
        b"smolvm 1.+1.0",
        b"",
        b"wrong 1.18.0",
    ] {
        assert!(reported_version(bad).is_none());
    }
}

#[test]
fn mutating_actions_match_the_historical_subcommand_contract() {
    let mut vectors: std::collections::BTreeMap<String, Vec<String>> = serde_json::from_str(
        include_str!("../../../contracts/smolvm/1.18.0/mutation-argv.json"),
    )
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
        ("start", Action::Start),
        ("stop", Action::Stop),
        ("delete", Action::ConfirmedDelete),
    ] {
        let mut expected = vectors.remove(case).expect("missing contract vector");
        if case == "start" {
            // Starting with the 1.35.4 CLI adds one flag to the 1.18.0 arguments.
            expected.push("--branchable".into());
        }
        assert_eq!(
            vmstudio_backend_smolvm::codec::mutation_args(&action, "vmstudio-a"),
            expected,
            "{case}"
        );
        // The fixture's sample name stands for the caller's validated name.
        let renamed: Vec<_> = expected
            .iter()
            .map(|s| {
                if s == "vmstudio-a" {
                    "vmstudio-other"
                } else {
                    s.as_str()
                }
            })
            .collect();
        assert_eq!(
            vmstudio_backend_smolvm::codec::mutation_args(&action, "vmstudio-other"),
            renamed,
            "{case}"
        );
    }
    assert!(vectors.is_empty(), "untested contract vectors: {vectors:?}");
}

#[test]
fn network_target_requires_the_recorded_vm_and_one_unambiguous_target() {
    use vmstudio_backend_smolvm::codec::CODEC;
    use vmstudio_domain::backend::BackendCodec;
    let vectors: std::collections::BTreeMap<String, Vec<String>> = serde_json::from_str(
        include_str!("../../../contracts/smolvm/1.35.4/mutation-argv.json"),
    )
    .unwrap();
    for (key, expected) in [("net_off", false), ("net_on", true)] {
        let args = &vectors[key];
        for record in [args.as_slice(), &args[2..]] {
            assert_eq!(CODEC.network_target("vmstudio-a", record), Some(expected));
            assert_eq!(CODEC.network_target("vmstudio-b", record), None);
            let mut ambiguous = record.to_vec();
            ambiguous.push("--net".into());
            assert_eq!(CODEC.network_target("vmstudio-a", &ambiguous), None);
        }
    }
}

#[test]
fn disk_arguments_only_include_changed_axes_and_are_decodable_after_restart() {
    use vmstudio_backend_smolvm::codec::{mutation_args, CODEC};
    use vmstudio_domain::{
        backend::BackendCodec,
        storage::{DiskChanges, DiskSizes},
    };
    let vectors: std::collections::BTreeMap<String, Vec<String>> = serde_json::from_str(
        include_str!("../../../contracts/smolvm/1.35.4/disk-argv.json"),
    )
    .unwrap();
    let create = |storage, overlay| Action::Create {
        creation_id: None,
        image: None,
        cpus: 1,
        memory_mib: 512,
        network: false,
        destinations: Vec::new(),
        disks: DiskChanges { storage, overlay },
    };
    assert_eq!(
        mutation_args(&create(Some(20), Some(10)), "vmstudio-a"),
        mutation_args(&create(None, None), "vmstudio-a")
    );
    for (case, action) in [
        ("create_storage", create(Some(2), None)),
        ("create_overlay", create(None, Some(1))),
        (
            "grow_overlay",
            Action::GrowDisks {
                before: DiskSizes {
                    storage: 1024,
                    overlay: 10,
                },
                after: DiskSizes {
                    storage: 1024,
                    overlay: 12,
                },
            },
        ),
        (
            "grow_both",
            Action::GrowDisks {
                before: DiskSizes {
                    storage: 2,
                    overlay: 1,
                },
                after: DiskSizes {
                    storage: 5,
                    overlay: 3,
                },
            },
        ),
    ] {
        let args = mutation_args(&action, "vmstudio-a");
        assert_eq!(args, vectors[case]);
        if let Action::GrowDisks { before, after } = action {
            let mut scoped = vec!["--state-dir".to_string(), "<STATE_DIR>".to_string()];
            scoped.extend(args);
            assert_eq!(
                CODEC.disk_targets("vmstudio-a", &scoped),
                after.growth_from(before)
            );
            assert!(CODEC.disk_targets("vmstudio-b", &scoped).is_none());
            scoped.extend(["--overlay".into(), "12".into()]);
            assert!(CODEC.disk_targets("vmstudio-a", &scoped).is_none());
        }
    }
}

#[test]
fn recorded_creation_identity_round_trips_through_the_cli_contract() {
    let observed = parse_inventory(
        0,
        false,
        include_bytes!("../../../contracts/smolvm/1.35.4/ls-created-label.json"),
    )
    .unwrap();
    let (vm, row) = observed.into_iter().next().unwrap();
    let id = row.into_details().creation_id.unwrap();
    assert_eq!(id, "a82bc2a35c7b41b9b55c15c16b760f15");
    let action = Action::Create {
        creation_id: Some(id.clone()),
        image: None,
        cpus: 1,
        memory_mib: 512,
        network: false,
        destinations: Vec::new(),
        disks: Default::default(),
    };
    let args = vmstudio_backend_smolvm::codec::mutation_args(&action, &vm);
    assert!(args
        .windows(2)
        .any(|pair| pair[0] == "--label" && pair[1] == format!("vmstudio.creation-id={id}")));
}

#[test]
fn typed_destination_arguments_keep_user_input_in_one_argument() {
    use vmstudio_backend_smolvm::codec::mutation_args;
    use vmstudio_domain::backend::Action;
    use vmstudio_domain::egress::{Destination, HostMatch};
    for (kind, flag) in [
        (HostMatch::Exact, "--allow-host-pattern"),
        (HostMatch::WithSubdomains, "--allow-host"),
    ] {
        for host in [" example.org ", "-option.example", "a b"] {
            let d = Destination::new(host, kind).unwrap();
            let argv = mutation_args(
                &Action::Create {
                    creation_id: None,
                    image: None,
                    cpus: 1,
                    memory_mib: 256,
                    network: false,
                    disks: Default::default(),
                    destinations: vec![d],
                },
                "vmstudio-net",
            );
            assert_eq!(
                &argv[8..],
                &[
                    format!("{flag}={}", host.trim()),
                    "--block-private".to_owned()
                ]
            );
        }
        for host in [
            "",
            "*.example.org",
            "=example.org",
            "192.0.2.1",
            "2001:db8::1",
            "[::1]",
        ] {
            assert!(Destination::new(host, kind).is_err(), "{host}");
        }
    }
}

#[test]
fn observed_network_modes_preserve_host_matching_cidrs_and_binding_visibility() {
    use serde_json::{json, Value};
    use vmstudio_domain::egress::HostMatch;
    use vmstudio_domain::NetworkSetting;
    let details = |raw: &str| {
        let mut row = json!({"name":"vmstudio-projection","cpus":1,"memory_mib":256});
        let fields: Value = serde_json::from_str(raw).unwrap();
        row.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        serde_json::from_value::<Machine>(row)
            .unwrap()
            .into_details()
    };
    for (raw, kind, count) in [
        (
            include_str!("../../../contracts/smolvm/1.35.4/network-suffix.json"),
            HostMatch::WithSubdomains,
            Some(4),
        ),
        (
            include_str!("../../../contracts/smolvm/1.35.4/network-exact.json"),
            HostMatch::Exact,
            None,
        ),
    ] {
        let row = details(raw);
        assert_eq!(row.network, NetworkSetting::Configured);
        let rules = row.network_rules;
        assert_eq!(rules.destinations().unwrap().first().unwrap().kind, kind);
        assert_eq!(rules.cidrs.as_ref().map(Vec::len), count);
        assert_eq!(rules.private_exceptions, Some(vec![]));
        assert!(rules.bindings.is_none());
    }
    let row = details(include_str!(
        "../../../contracts/smolvm/1.38.0/network-off.json"
    ));
    assert_eq!(row.network, NetworkSetting::Plain(false));
    assert_eq!(row.network_rules.bindings.as_deref(), Some("[]"));
}

#[test]
fn windows_1465_inventory_and_status_preserve_state_and_policy() {
    use vmstudio_domain::NetworkSetting::{Configured, Plain};
    use vmstudio_domain::Parent;
    use State::{Frozen, Running, Stopped};

    let networks: serde_json::Value = serde_json::from_str(include_str!(
        "../../../contracts/smolvm/1.46.5/network.json"
    ))
    .unwrap();
    let machines: serde_json::Value = serde_json::from_str(include_str!(
        "../../../contracts/smolvm/1.46.5/machines.json"
    ))
    .unwrap();
    for (sample, state, network) in [
        (&networks["unrestricted"], Running, Plain(true)),
        (&networks["exact"], Stopped, Configured),
        (&networks["suffix"], Stopped, Configured),
        (&networks["two"], Stopped, Configured),
        (&networks["off"], Stopped, Plain(false)),
        (&networks["offRestart"], Running, Plain(false)),
        (&networks["privateAfterRemoval"], Running, Configured),
        (&machines["bound"], Stopped, Configured),
        (&machines["frozen"], Frozen, Plain(false)),
        (&machines["child"], Running, Plain(false)),
    ] {
        let inventory =
            parse_inventory(0, false, &serde_json::to_vec(&sample["ls"]).unwrap()).unwrap();
        let status: Machine = serde_json::from_value(sample["status"].clone()).unwrap();
        assert_eq!(inventory.len(), 1);
        assert_eq!(sample["ls"][0], sample["status"]);
        for row in [&inventory[&status.name], &status] {
            assert_eq!(row.display(), state, "{}", row.name);
            assert_eq!(row.network_setting(), network, "{}", row.name);
            assert_eq!((row.cpus, row.memory_mib), (1, 256));
            if row.name == "vmstudio-child" {
                assert_eq!(
                    row.parent_machine,
                    Parent::Machine("vmstudio-parent".into())
                );
            }
        }
    }
    let bound = &machines["bound"]["status"];
    assert_eq!(bound["credentials"].as_array().unwrap().len(), 1);
    // A binding alone must prevent classification as unrestricted.
    let mut binding_only = bound.clone();
    for key in ["allowed_hosts", "block_private"] {
        binding_only.as_object_mut().unwrap().remove(key);
    }
    assert_eq!(
        serde_json::from_value::<Machine>(binding_only)
            .unwrap()
            .network_setting(),
        Configured
    );
}
