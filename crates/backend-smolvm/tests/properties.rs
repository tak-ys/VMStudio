use proptest::prelude::*;
use vmstudio_backend_smolvm::codec::{parse_state, valid_vm_name};
use vmstudio_domain::State;
proptest! {
    #[test]
    fn segmented_names(first in "[A-Za-z0-9]", segments in prop::collection::vec("[a-zA-Z0-9_]{1,8}", 1..30)) {
        let name = first + &segments.join("-");
        prop_assert_eq!(valid_vm_name(&name),name.len()<=128);
    }
    #[test]
    fn any_accepted_name_follows_the_cli_contract(s in ".{0,140}") {
        if valid_vm_name(&s) {
            prop_assert!(s.len() <= 128 && s.starts_with(|c:char|c.is_ascii_alphanumeric()));
            prop_assert!(s.split('-').all(|piece| !piece.is_empty() && piece.chars().all(|c|c=='_' || c.is_ascii_alphanumeric())));
        }
    }
    #[test]
    fn rejects_disallowed_characters(prefix in "[a-zA-Z0-9]{1,8}",c in any::<char>().prop_filter("not a VM name character",|c|!c.is_ascii_alphanumeric() && !matches!(c,'_'|'-'))) {
        let name=format!("{prefix}{c}"); prop_assert!(!valid_vm_name(&name));
    }
    #[test]
    fn unknown_labels_offer_no_mutation(value in prop::option::of(".*"),locked in any::<bool>(),delete in any::<bool>()){
        let state=parse_state(value.as_deref());
        let expected=match value.as_deref(){Some("created"|"stopped")=>State::Stopped,Some("running")=>State::Running,Some("frozen")=>State::Frozen,_=>State::Unknown};
        prop_assert_eq!(state,expected);
        if expected==State::Unknown {prop_assert!(state.offered(locked,delete).is_empty());}
    }
}
#[test]
fn exact_boundaries() {
    for n in ["A", "9", "A_B", "a-b", "a_"] {
        assert!(valid_vm_name(n));
    }
    for n in ["", "-a", "_a", "a--b", "a-"] {
        assert!(!valid_vm_name(n));
    }
    assert!(valid_vm_name(&"A".repeat(128)));
    assert!(!valid_vm_name(&"A".repeat(129)));
    for (value, state) in [
        ("created", State::Stopped),
        ("stopped", State::Stopped),
        ("running", State::Running),
        ("unreachable", State::Unknown),
    ] {
        assert_eq!(parse_state(Some(value)), state);
    }
}
