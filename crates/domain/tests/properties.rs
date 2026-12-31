use proptest::prelude::*;
use vmstudio_domain::{validation::HostLimits, Operation, State};

proptest! {
    #[test]
    fn resource_limits(logical in 0u32..512, physical in 0u64..1_000_000, cpu in 0u32..520, mem in 0u64..550_000) {
        let limits=HostLimits{logical_cpus:logical,physical_memory_mib:physical};
        prop_assert_eq!(limits.validate(cpu,mem).is_ok(), cpu>0 && cpu<=logical && mem>=256 && mem.saturating_mul(2)<=physical);
    }
    #[test]
    fn permissions(index in 0usize..4, locked in any::<bool>(), delete in any::<bool>()){
        let state=[State::Absent,State::Stopped,State::Running,State::Unknown][index];
        let offered=state.offered(locked,delete);
        for op in [Operation::Create,Operation::Start,Operation::Stop,Operation::Delete] {
            let permitted=match op{Operation::GrowDisks|Operation::Checkpoint|Operation::SetNetwork|Operation::Branch=>false,Operation::Create=>state==State::Absent,Operation::Start=>state==State::Stopped,Operation::Stop=>state==State::Running,Operation::Delete=>state==State::Stopped && delete};
            prop_assert_eq!(offered.contains(&op),!locked && permitted);
        }
    }
}
#[test]
fn exact_resource_boundaries() {
    let limits = HostLimits {
        logical_cpus: 1,
        physical_memory_mib: 513,
    };
    assert!(limits.validate(1, 256).is_ok());
    for (cpu, mem) in [(0, 256), (2, 256), (1, 255), (1, 257), (1, u64::MAX)] {
        assert!(limits.validate(cpu, mem).is_err());
    }
}
proptest! {
    #[test]
    fn tagged_repository(repo in "[a-z][a-z0-9]{0,28}", tag in "[A-Za-z0-9_][A-Za-z0-9._-]{0,40}") {
        let image=format!("registry.example:5000/team/{repo}:{tag}");
        prop_assert!(vmstudio_domain::image::valid_registry_image(&image));
        for c in [' ', '\\', '\n', '?', '#'] {
            let invalid=format!("{image}{c}");
            prop_assert!(!vmstudio_domain::image::valid_registry_image(&invalid));
        }
    }
}

#[test]
fn registry_reference_boundaries() {
    use vmstudio_domain::image::valid_registry_image as valid;
    for s in [
        "alpine",
        "org/my__img",
        "localhost:5000/repo:v1",
        "[::1]:5000/team/my--img:_v1",
    ] {
        assert!(valid(s), "{s}");
    }
    for s in [
        "",
        "-",
        "./archive",
        "/abs",
        "C:/rootfs",
        "test.tgz",
        "repo/image.tar.gz",
        "https://host/image",
        "a///b",
        "[::1]oops/r",
        "a@sha256:0",
        "a:",
        "a..b",
    ] {
        assert!(!valid(s), "{s}");
    }
    assert!(valid(&format!("repo@sha256:{}", "a".repeat(64))));
    assert!(!valid(&format!("repo:{}", "a".repeat(129))));
}
