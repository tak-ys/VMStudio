use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostMatch {
    Exact,
    WithSubdomains,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Destination {
    pub host: String,
    pub kind: HostMatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostError {
    Empty,
    Pattern,
    Address,
}

impl Destination {
    pub fn new(input: &str, kind: HostMatch) -> Result<Self, HostError> {
        let host = input.trim();
        if host.is_empty() {
            return Err(HostError::Empty);
        }
        if host.contains('*') || host.starts_with('=') {
            return Err(HostError::Pattern);
        }
        let address = host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host);
        if address.parse::<std::net::IpAddr>().is_ok() {
            return Err(HostError::Address);
        }
        Ok(Self {
            host: host.into(),
            kind,
        })
    }
    pub fn valid(&self) -> bool {
        Self::new(&self.host, self.kind).as_ref() == Ok(self)
    }
}

// Keep the observable fields together for the final pre-dispatch comparison.
// None and an explicitly empty list can describe different policies.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkRules {
    pub hosts: Option<Vec<String>>,
    pub cidrs: Option<Vec<String>>,
    pub private_exceptions: Option<Vec<String>>,
    pub bindings: Option<String>,
}

impl NetworkRules {
    pub fn destinations(&self) -> Option<BTreeSet<Destination>> {
        if !self.private_exceptions.as_ref()?.is_empty() {
            return None;
        }
        let hosts = self.hosts.as_ref()?;
        if hosts.is_empty() {
            return None;
        }
        hosts
            .iter()
            .map(|wire| {
                let (host, kind) = wire
                    .strip_prefix('=')
                    .map_or((wire.as_str(), HostMatch::WithSubdomains), |s| {
                        (s, HostMatch::Exact)
                    });
                Destination::new(host, kind).ok().filter(|d| d.host == host)
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationChange {
    pub destination: Destination,
    pub remove: bool,
}
impl DestinationChange {
    pub fn permitted(&self, rules: &NetworkRules) -> bool {
        let Some(hosts) = rules.destinations() else {
            return false;
        };
        self.destination.valid()
            && if self.remove {
                hosts.len() > 1
                    && hosts.contains(&self.destination)
                    && hosts
                        .iter()
                        .filter(|d| d.host.eq_ignore_ascii_case(&self.destination.host))
                        .count()
                        == 1
            } else {
                !hosts
                    .iter()
                    .any(|d| d.host.eq_ignore_ascii_case(&self.destination.host))
            }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EgressSelection {
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default)]
    pub destinations: Vec<Destination>,
}
impl EgressSelection {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.destinations.is_empty()
    }
    pub fn valid(&self, unrestricted: bool) -> bool {
        self.resolve(CATALOG).is_some() && (!unrestricted || self.is_empty())
    }
}

pub fn valid_destinations(hosts: &[Destination], unrestricted: bool) -> bool {
    (!unrestricted || hosts.is_empty())
        && hosts.iter().all(Destination::valid)
        && hosts
            .iter()
            .map(|d| d.host.to_ascii_lowercase())
            .collect::<BTreeSet<_>>()
            .len()
            == hosts.len()
}

pub const CATALOG_DATE: &str = "2026-12-31";
// These destinations were checked with the Windows CLI. Keep the scope and verification date with each entry.
const SERVICE_TEST_VERSION: &str = "1.46.5";

pub struct CatalogItem {
    pub id: &'static str,
    pub label: &'static str,
    pub agent: bool,
    pub hosts: &'static [(&'static str, HostMatch)],
    pub source: &'static str,
    // Set only after the complete end-to-end workflow has passed.
    pub verified_on: Option<&'static str>,
}
use HostMatch::Exact;
pub const CATALOG: &[CatalogItem] = &[
    CatalogItem {
        id: "claude-code",
        label: "Claude Code",
        agent: true,
        hosts: &[
            ("api.anthropic.com", Exact),
            ("claude.ai", Exact),
            ("downloads.claude.ai", Exact),
            ("platform.claude.com", Exact),
        ],
        source: SERVICE_TEST_VERSION,
        verified_on: Some("2026-12-31"),
    },
    CatalogItem {
        id: "codex",
        label: "Codex",
        agent: true,
        hosts: &[
            ("auth.openai.com", Exact),
            ("chatgpt.com", Exact),
            ("releases.openai.com", Exact),
        ],
        source: SERVICE_TEST_VERSION,
        verified_on: Some("2026-12-31"),
    },
    CatalogItem {
        id: "github",
        label: "GitHub",
        agent: false,
        hosts: &[("api.github.com", Exact), ("github.com", Exact)],
        source: SERVICE_TEST_VERSION,
        verified_on: Some("2026-12-31"),
    },
    CatalogItem {
        id: "npm",
        label: "npm",
        agent: false,
        hosts: &[("registry.npmjs.org", Exact)],
        source: SERVICE_TEST_VERSION,
        verified_on: Some("2026-12-30"),
    },
    CatalogItem {
        id: "pypi",
        label: "PyPI",
        agent: false,
        hosts: &[("pypi.org", Exact), ("files.pythonhosted.org", Exact)],
        source: SERVICE_TEST_VERSION,
        verified_on: Some("2026-12-30"),
    },
    CatalogItem {
        id: "crates-io",
        label: "crates.io",
        agent: false,
        hosts: &[("index.crates.io", Exact), ("static.crates.io", Exact)],
        source: SERVICE_TEST_VERSION,
        verified_on: Some("2026-12-30"),
    },
];
impl CatalogItem {
    pub fn selectable(&self) -> bool {
        self.verified_on.is_some() && !self.hosts.is_empty()
    }
    pub fn conflicts_with(&self, manual: &[Destination]) -> bool {
        self.hosts.iter().any(|(host, kind)| {
            manual
                .iter()
                .any(|d| d.host.eq_ignore_ascii_case(host) && d.kind != *kind)
        })
    }
    fn destinations(&self) -> impl Iterator<Item = Destination> + '_ {
        self.hosts.iter().map(|(host, kind)| Destination {
            host: (*host).to_owned(),
            kind: *kind,
        })
    }
}
impl EgressSelection {
    pub fn unavailable_item(&self, catalog: &[CatalogItem]) -> Option<&str> {
        self.items
            .iter()
            .find(|id| {
                !catalog
                    .iter()
                    .any(|item| item.id == *id && item.selectable())
            })
            .map(String::as_str)
    }
    pub fn resolve(&self, catalog: &[CatalogItem]) -> Option<BTreeSet<Destination>> {
        if !valid_destinations(&self.destinations, false)
            || self.unavailable_item(catalog).is_some()
        {
            return None;
        }
        let mut hosts: BTreeSet<_> = self.destinations.iter().cloned().collect();
        for item in catalog
            .iter()
            .filter(|item| self.items.iter().any(|id| id == item.id))
        {
            if item.conflicts_with(&self.destinations) {
                return None;
            }
            for host in item.destinations() {
                hosts.retain(|d| !d.host.eq_ignore_ascii_case(&host.host));
                hosts.insert(host);
            }
        }
        Some(hosts)
    }
    pub fn from_observed(mut hosts: BTreeSet<Destination>, catalog: &[CatalogItem]) -> Self {
        let mut items = Vec::new();
        let mut covered = BTreeSet::new();
        for item in catalog.iter().filter(|item| item.selectable()) {
            if item.destinations().all(|d| hosts.contains(&d)) {
                items.push(item.id.into());
                covered.extend(item.destinations());
            }
        }
        hosts.retain(|d| !covered.contains(d));
        Self {
            items,
            destinations: hosts.into_iter().collect(),
        }
    }
}

pub fn permitted_changes(rules: &NetworkRules, changes: &[DestinationChange]) -> bool {
    let Some(mut hosts) = rules.destinations() else {
        return false;
    };
    if changes.is_empty() {
        return false;
    }
    for change in changes {
        if !change.permitted(rules) {
            return false;
        }
        if change.remove {
            if !hosts.remove(&change.destination) {
                return false;
            }
        } else if hosts
            .iter()
            .any(|d| d.host.eq_ignore_ascii_case(&change.destination.host))
            || !hosts.insert(change.destination.clone())
        {
            return false;
        }
    }
    !hosts.is_empty()
}

pub fn between(
    before: &BTreeSet<Destination>,
    after: &BTreeSet<Destination>,
) -> Vec<DestinationChange> {
    after
        .difference(before)
        .map(|d| DestinationChange {
            destination: d.clone(),
            remove: false,
        })
        .chain(before.difference(after).map(|d| DestinationChange {
            destination: d.clone(),
            remove: true,
        }))
        .collect()
}

#[cfg(test)]
mod catalog_tests {
    use super::*;
    #[test]
    fn mixed_matches_for_one_registry_host_are_rejected_before_dispatch() {
        let mut selection = EgressSelection {
            items: vec!["pypi".into()],
            destinations: vec![Destination::new("PyPI.org", HostMatch::WithSubdomains).unwrap()],
        };
        assert!(selection.resolve(CATALOG).is_none());
        selection.destinations[0].kind = Exact;
        assert_eq!(selection.resolve(CATALOG).unwrap().len(), 2);
    }
    #[test]
    fn service_readback_requires_all_hosts_and_exact_matching() {
        for (id, names) in [
            (
                "claude-code",
                &[
                    "api.anthropic.com",
                    "claude.ai",
                    "downloads.claude.ai",
                    "platform.claude.com",
                ][..],
            ),
            (
                "codex",
                &["auth.openai.com", "chatgpt.com", "releases.openai.com"][..],
            ),
            ("github", &["api.github.com", "github.com"][..]),
            ("npm", &["registry.npmjs.org"][..]),
            ("pypi", &["pypi.org", "files.pythonhosted.org"][..]),
            ("crates-io", &["index.crates.io", "static.crates.io"][..]),
        ] {
            let selection = EgressSelection {
                items: vec![id.into()],
                destinations: vec![],
            };
            let hosts: BTreeSet<_> = names
                .iter()
                .map(|host| Destination::new(host, Exact).unwrap())
                .collect();
            assert_eq!(selection.resolve(CATALOG).unwrap(), hosts);
            assert_eq!(
                EgressSelection::from_observed(hosts.clone(), CATALOG),
                selection
            );
            for d in &hosts {
                let mut partial = hosts.clone();
                partial.remove(d);
                let observed = EgressSelection::from_observed(partial.clone(), CATALOG);
                assert!(observed.items.is_empty());
                assert_eq!(observed.resolve(CATALOG).unwrap(), partial);
                partial.insert(Destination::new(&d.host, HostMatch::WithSubdomains).unwrap());
                let observed = EgressSelection::from_observed(partial.clone(), CATALOG);
                assert!(observed.items.is_empty());
                assert_eq!(observed.resolve(CATALOG).unwrap(), partial);
            }
        }
    }
    #[test]
    fn unavailable_items_stay_hidden_and_overlapping_entries_round_trip() {
        assert_eq!(
            CATALOG
                .iter()
                .filter(|item| item.selectable())
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            ["claude-code", "codex", "github", "npm", "pypi", "crates-io"]
        );
        let catalog = [
            CatalogItem {
                id: "one",
                label: "One",
                agent: true,
                hosts: &[("a.example", Exact), ("b.example", Exact)],
                source: "fixture",
                verified_on: Some("test"),
            },
            CatalogItem {
                id: "two",
                label: "Two",
                agent: false,
                hosts: &[("b.example", Exact), ("c.example", Exact)],
                source: "fixture",
                verified_on: Some("test"),
            },
        ];
        let mut s = EgressSelection {
            items: vec!["one".into(), "two".into()],
            destinations: Vec::new(),
        };
        let hosts = s.resolve(&catalog).unwrap();
        assert_eq!(hosts.len(), 3);
        assert_eq!(EgressSelection::from_observed(hosts, &catalog), s);
        s.items.pop();
        assert_eq!(s.resolve(&catalog).unwrap().len(), 2);
        let partial = [Destination::new("a.example", Exact).unwrap()]
            .into_iter()
            .collect();
        let observed = EgressSelection::from_observed(partial, &catalog);
        assert!(observed.items.is_empty());
        assert_eq!(observed.destinations.len(), 1);
    }
}
