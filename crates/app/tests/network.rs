use vmstudio_app::controller::{Controller, RequestError};
use vmstudio_backend_sim::{MemoryJournal, Simulator};
use vmstudio_domain::NetworkSetting;
use vmstudio_domain::{backend::Action, validation::HostLimits, Operation, State};
use vmstudio_journal::Journal;

const VM: &str = "vmstudio-network";

fn setup() -> (Controller, Simulator, MemoryJournal) {
    let mut sim = Simulator::default();
    sim.external(VM, Operation::Create);
    sim.details.get_mut(VM).unwrap().network = NetworkSetting::Plain(false);
    let mut journal = MemoryJournal::default();
    let mut app = Controller::recover(
        &mut sim,
        &mut journal,
        true,
        HostLimits {
            logical_cpus: 2,
            physical_memory_mib: 4096,
        },
    )
    .unwrap();
    app.refresh(&mut sim, None);
    (app, sim, journal)
}

#[test]
fn external_start_or_already_set_never_issues_an_update() {
    let (mut app, mut sim, mut journal) = setup();
    sim.details.get_mut(VM).unwrap().network = NetworkSetting::Plain(true);
    app.request(&mut sim, &mut journal, VM, &Action::SetNetwork(true), 0)
        .unwrap();
    assert_eq!(app.rows()[0].details.network, NetworkSetting::Plain(true));
    sim.external(VM, Operation::Start);
    assert_eq!(
        app.request(&mut sim, &mut journal, VM, &Action::SetNetwork(false), 1),
        Err(RequestError::StateChanged)
    );
    assert_eq!(app.display(VM), State::Running);
    assert_eq!(sim.calls(VM), 0);
    assert!(journal.records().unwrap().is_empty());
}

#[test]
fn restrictions_added_outside_the_gui_block_a_pending_off_request() {
    let (mut app, mut sim, mut journal) = setup();
    sim.details.get_mut(VM).unwrap().network = NetworkSetting::Plain(true);
    app.refresh(&mut sim, None);
    assert!(app.rows()[0].network_editable);

    let status = serde_json::json!({
        "name": VM, "state": "stopped", "network": true, "cpus": 1, "memory_mib": 512,
        "allowed_hosts": ["=example.org"], "block_private": []
    });
    let machine: vmstudio_backend_smolvm::Machine = serde_json::from_value(status).unwrap();
    sim.details.insert(VM.into(), machine.into_details());

    assert!(app
        .request(&mut sim, &mut journal, VM, &Action::SetNetwork(false), 0)
        .is_err());
    assert!(!app.rows()[0].network_editable);
    assert_eq!(app.rows()[0].details.network, NetworkSetting::Configured);
    assert_eq!(sim.calls(VM), 0);
    assert!(journal.records().unwrap().is_empty());
}

#[test]
fn status_must_be_known_at_issue_and_must_match_after_exit() {
    let (mut app, mut sim, mut journal) = setup();
    sim.details.get_mut(VM).unwrap().network = NetworkSetting::Unknown;
    assert_eq!(
        app.request(&mut sim, &mut journal, VM, &Action::SetNetwork(true), 0),
        Err(RequestError::BackendUnavailable)
    );
    assert_eq!(sim.calls(VM), 0);
    assert_eq!(app.rows()[0].details.network, NetworkSetting::Unknown);
    sim.details.get_mut(VM).unwrap().network = NetworkSetting::Plain(false);
    app.refresh(&mut sim, None);
    app.request(&mut sim, &mut journal, VM, &Action::SetNetwork(true), 1)
        .unwrap();
    assert_eq!(
        journal.records().unwrap()[0].intent.operation,
        Operation::SetNetwork
    );
    assert_eq!(
        app.request(&mut sim, &mut journal, VM, &Action::SetNetwork(false), 2),
        Err(RequestError::Locked)
    );
    sim.complete(VM, true);
    sim.details.get_mut(VM).unwrap().network = NetworkSetting::Plain(false);
    assert_eq!(
        app.observe_exit(VM, &mut sim, &mut journal),
        Err(RequestError::NetworkMismatch)
    );
    assert_eq!(app.rows()[0].details.network, NetworkSetting::Plain(false));
    assert!(!app.locked(VM));
    assert!(journal.records().unwrap().is_empty());
}

use vmstudio_domain::egress::{Destination, DestinationChange, HostMatch, NetworkRules};

fn restricted() -> NetworkRules {
    NetworkRules {
        hosts: Some(vec!["=first.example".into()]),
        private_exceptions: Some(vec![]),
        ..Default::default()
    }
}
fn edit(before: &NetworkRules, state: State, host: &str, remove: bool) -> Action {
    Action::EditDestination {
        before: before.clone(),
        state,
        changes: vec![DestinationChange {
            destination: Destination::new(host, HostMatch::Exact).unwrap(),
            remove,
        }],
    }
}

#[test]
fn edits_are_journaled_and_read_back_in_both_states() {
    for state in [State::Stopped, State::Running] {
        let (mut app, mut sim, mut journal) = setup();
        if state == State::Running {
            sim.external(VM, Operation::Start);
        }
        let d = sim.details.get_mut(VM).unwrap();
        d.network = NetworkSetting::Configured;
        d.network_rules = restricted();
        app.refresh(&mut sim, None);
        let action = edit(&restricted(), state, "second.example", false);
        app.request(&mut sim, &mut journal, VM, &action, 1).unwrap();
        assert_eq!(
            journal.records().unwrap()[0].intent.argv.last().unwrap(),
            "--allow-host-pattern=second.example"
        );
        assert_eq!(
            app.request(&mut sim, &mut journal, VM, &action, 2),
            Err(RequestError::Locked)
        );
        sim.complete(VM, true);
        app.observe_exit(VM, &mut sim, &mut journal).unwrap();
        let after_add = app.rows()[0].details.network_rules.clone();
        assert_eq!(after_add.hosts.as_ref().unwrap().len(), 2);
        app.request(
            &mut sim,
            &mut journal,
            VM,
            &edit(&after_add, state, "second.example", true),
            3,
        )
        .unwrap();
        assert_eq!(
            journal.records().unwrap()[0].intent.argv.last().unwrap(),
            "--remove-allow-host=second.example"
        );
        sim.complete(VM, true);
        app.observe_exit(VM, &mut sim, &mut journal).unwrap();
        assert_eq!(app.rows()[0].details.network_rules, restricted());
        assert!(app
            .request(
                &mut sim,
                &mut journal,
                VM,
                &edit(&restricted(), state, "first.example", true),
                4
            )
            .is_err());
        assert_eq!(sim.calls(VM), 2);
    }
}

#[test]
fn any_change_since_display_refuses_the_edit_before_journaling() {
    for field in [
        "hosts",
        "cidrs",
        "exceptions",
        "bindings",
        "state",
        "network",
    ] {
        let (mut app, mut sim, mut journal) = setup();
        let d = sim.details.get_mut(VM).unwrap();
        d.network = NetworkSetting::Configured;
        d.network_rules = restricted();
        app.refresh(&mut sim, None);
        let d = sim.details.get_mut(VM).unwrap();
        match field {
            "hosts" => d
                .network_rules
                .hosts
                .as_mut()
                .unwrap()
                .push("=third.example".into()),
            "cidrs" => d.network_rules.cidrs = Some(vec!["192.0.2.0/24".into()]),
            "exceptions" => d.network_rules.private_exceptions = None,
            "bindings" => d.network_rules.bindings = Some("[]".into()),
            "state" => sim.external(VM, Operation::Start),
            _ => d.network = NetworkSetting::Unknown,
        }
        assert_eq!(
            app.request(
                &mut sim,
                &mut journal,
                VM,
                &edit(&restricted(), State::Stopped, "second.example", false),
                4
            ),
            Err(RequestError::StateChanged),
            "{field}"
        );
        assert!(journal.records().unwrap().is_empty());
        assert_eq!(sim.calls(VM), 0);
    }
}

#[test]
fn removing_an_entire_group_preserves_the_last_host_and_issues_one_command() {
    let (mut app, mut sim, mut journal) = setup();
    let mut before = restricted();
    before.hosts = Some(
        ["=one.example", "=two.example", "=keep.example"]
            .map(String::from)
            .to_vec(),
    );
    let d = sim.details.get_mut(VM).unwrap();
    d.network = NetworkSetting::Configured;
    d.network_rules = before.clone();
    app.refresh(&mut sim, None);
    let make = |names: &[&str]| Action::EditDestination {
        state: State::Stopped,
        before: before.clone(),
        changes: names
            .iter()
            .map(|h| DestinationChange {
                destination: Destination::new(h, HostMatch::Exact).unwrap(),
                remove: true,
            })
            .collect(),
    };
    assert_eq!(
        app.request(
            &mut sim,
            &mut journal,
            VM,
            &make(&["one.example", "two.example", "keep.example"]),
            0
        ),
        Err(RequestError::InvalidInput)
    );
    assert_eq!(sim.calls(VM), 0);
    app.request(
        &mut sim,
        &mut journal,
        VM,
        &make(&["one.example", "two.example"]),
        1,
    )
    .unwrap();
    assert_eq!(sim.calls(VM), 1);
    sim.complete(VM, true);
    app.observe_exit(VM, &mut sim, &mut journal).unwrap();
    assert_eq!(
        app.rows()[0].details.network_rules.hosts.as_deref(),
        Some(&[String::from("=keep.example")][..])
    );
}

// R-CHK acceptance 1, 2. The public build does not ship the internal argv
// examples. Keep the order, pairing each host with its flag (R-CHK-20).
#[test]
fn destination_arguments_follow_the_selected_scope_and_order() {
    use vmstudio_backend_smolvm::codec::mutation_args;
    use vmstudio_domain::egress::{EgressSelection, CATALOG};
    let tail = |network, destinations| {
        let action = Action::Create {
            creation_id: None,
            image: None,
            cpus: 1,
            memory_mib: 256,
            disks: Default::default(),
            network,
            destinations,
        };
        let mut args = mutation_args(&action, VM);
        assert!(!args.iter().any(|arg| arg.starts_with("--credential")));
        args.split_off(8)
    };
    assert!(tail(false, vec![]).is_empty());
    assert_eq!(tail(true, vec![]), ["--net"]);
    for (id, expected) in [
        (
            "claude-code",
            vec![
                "--allow-host-pattern=api.anthropic.com",
                "--allow-host-pattern=claude.ai",
                "--allow-host-pattern=downloads.claude.ai",
                "--allow-host-pattern=platform.claude.com",
                "--block-private",
            ],
        ),
        (
            "codex",
            vec![
                "--allow-host-pattern=auth.openai.com",
                "--allow-host-pattern=chatgpt.com",
                "--allow-host-pattern=releases.openai.com",
                "--block-private",
            ],
        ),
        (
            "github",
            vec![
                "--allow-host-pattern=api.github.com",
                "--allow-host-pattern=github.com",
                "--block-private",
            ],
        ),
        (
            "npm",
            vec!["--allow-host-pattern=registry.npmjs.org", "--block-private"],
        ),
        (
            "pypi",
            vec![
                "--allow-host-pattern=files.pythonhosted.org",
                "--allow-host-pattern=pypi.org",
                "--block-private",
            ],
        ),
        (
            "crates-io",
            vec![
                "--allow-host-pattern=index.crates.io",
                "--allow-host-pattern=static.crates.io",
                "--block-private",
            ],
        ),
    ] {
        let hosts = EgressSelection {
            items: vec![id.into()],
            ..Default::default()
        }
        .resolve(CATALOG)
        .unwrap();
        assert_eq!(tail(false, hosts.into_iter().collect()), expected, "{id}");
    }
    for (hosts, expected) in [
        (
            vec!["api.anthropic.com"],
            vec!["--allow-host-pattern=api.anthropic.com", "--block-private"],
        ),
        (
            vec!["chatgpt.com", "registry.npmjs.org"],
            vec![
                "--allow-host-pattern=chatgpt.com",
                "--allow-host-pattern=registry.npmjs.org",
                "--block-private",
            ],
        ),
    ] {
        let manual = hosts
            .into_iter()
            .map(|host| Destination::new(host, HostMatch::Exact).unwrap())
            .collect();
        assert_eq!(tail(false, manual), expected);
    }
}

#[test]
fn github_updates_only_the_two_hosts_in_one_command_without_credentials() {
    check_group_update("github", &["api.github.com", "github.com"]);
}

#[test]
fn each_agent_updates_only_its_hosts_in_one_command_without_credentials() {
    check_group_update(
        "claude-code",
        &[
            "api.anthropic.com",
            "claude.ai",
            "downloads.claude.ai",
            "platform.claude.com",
        ],
    );
    check_group_update(
        "codex",
        &["auth.openai.com", "chatgpt.com", "releases.openai.com"],
    );
}

fn check_group_update(id: &str, names: &[&str]) {
    use vmstudio_domain::egress::{between, EgressSelection, CATALOG};
    for state in [State::Stopped, State::Running] {
        let (mut app, mut sim, mut journal) = setup();
        if state == State::Running {
            sim.external(VM, Operation::Start);
        }
        let details = sim.details.get_mut(VM).unwrap();
        details.network = NetworkSetting::Configured;
        details.network_rules = restricted();
        app.refresh(&mut sim, None);
        for (add, flag) in [
            (true, "--allow-host-pattern"),
            (false, "--remove-allow-host"),
        ] {
            let mut expected = ["machine", "update", "--name", VM]
                .map(String::from)
                .to_vec();
            expected.extend(names.iter().map(|name| format!("{flag}={name}")));
            let before = app.rows()[0].details.network_rules.clone();
            let hosts = before.destinations().unwrap();
            let mut selection = EgressSelection::from_observed(hosts.clone(), CATALOG);
            if add {
                selection.items.push(id.into());
            } else {
                assert_eq!(selection.items, [id]);
                selection.items.clear();
            }
            let desired = selection.resolve(CATALOG).unwrap();
            let action = Action::EditDestination {
                state,
                before,
                changes: between(&hosts, &desired),
            };
            app.request(&mut sim, &mut journal, VM, &action, if add { 1 } else { 2 })
                .unwrap();
            assert_eq!(journal.records().unwrap()[0].intent.argv, expected);
            sim.complete(VM, true);
            app.observe_exit(VM, &mut sim, &mut journal).unwrap();
        }
        assert_eq!(app.rows()[0].details.network_rules, restricted());
        assert_eq!(sim.calls(VM), 2);
    }
}

#[test]
fn invalid_manual_destinations_never_reach_create_or_update() {
    let (mut app, mut sim, mut journal) = setup();
    let d = sim.details.get_mut(VM).unwrap();
    d.network = NetworkSetting::Configured;
    d.network_rules = restricted();
    app.refresh(&mut sim, None);
    for host in ["*.example.org", "=example.org", "192.0.2.1", "2001:db8::1"] {
        for kind in [HostMatch::Exact, HostMatch::WithSubdomains] {
            let dest = Destination {
                host: host.into(),
                kind,
            };
            let create = Action::Create {
                creation_id: None,
                image: None,
                cpus: 1,
                memory_mib: 256,
                disks: Default::default(),
                network: false,
                destinations: vec![dest.clone()],
            };
            let update = Action::EditDestination {
                state: State::Stopped,
                before: restricted(),
                changes: vec![DestinationChange {
                    destination: dest,
                    remove: false,
                }],
            };
            for (vm, action) in [("vmstudio-new", &create), (VM, &update)] {
                assert_eq!(
                    app.request(&mut sim, &mut journal, vm, action, 0),
                    Err(RequestError::InvalidInput),
                    "{host}"
                );
                assert_eq!(sim.calls(vm), 0);
                assert!(journal.records().unwrap().is_empty());
            }
        }
    }
}

#[test]
fn frozen_unknown_and_read_only_networks_do_not_dispatch() {
    for (state, network) in [
        (State::Frozen, NetworkSetting::Configured),
        (State::Unknown, NetworkSetting::Configured),
        (State::Stopped, NetworkSetting::Unknown),
        (State::Stopped, NetworkSetting::Plain(false)),
        (State::Stopped, NetworkSetting::Plain(true)),
    ] {
        let (mut app, mut sim, mut journal) = setup();
        sim.machines.insert(VM.into(), state);
        let d = sim.details.get_mut(VM).unwrap();
        d.network = network;
        d.network_rules = restricted();
        app.refresh(&mut sim, None);
        for requested in [state, State::Stopped] {
            let action = edit(&restricted(), requested, "second.example", false);
            assert!(app.request(&mut sim, &mut journal, VM, &action, 0).is_err());
        }
        assert_eq!(sim.calls(VM), 0);
        assert!(journal.records().unwrap().is_empty());
    }
}

#[test]
fn rejected_host_edit_reports_the_mismatch_and_keeps_the_observed_hosts() {
    let (mut app, mut sim, mut journal) = setup();
    let d = sim.details.get_mut(VM).unwrap();
    d.network = NetworkSetting::Configured;
    d.network_rules = restricted();
    app.refresh(&mut sim, None);
    let action = edit(&restricted(), State::Stopped, "bad name", false);
    app.request(&mut sim, &mut journal, VM, &action, 1).unwrap();
    assert_eq!(
        journal.records().unwrap()[0].intent.argv.last().unwrap(),
        "--allow-host-pattern=bad name"
    );
    assert!(sim.complete(VM, false));
    assert_eq!(
        app.observe_exit(VM, &mut sim, &mut journal),
        Err(RequestError::NetworkMismatch)
    );
    assert_eq!(app.rows()[0].details.network_rules, restricted());
    assert_eq!(sim.calls(VM), 1);
    assert!(!app.locked(VM));
}
