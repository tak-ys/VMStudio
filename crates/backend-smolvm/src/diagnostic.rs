use vmstudio_domain::diagnostic::{CliDiagnostic, Excerpt};

fn start_error(text: &str) -> Option<Excerpt> {
    // Windows 1.46.5 reports this only at start. Never forward the VM name.
    const LIBRARIES: &str = concat!(
        "Error: agent operation failed: start machine: agent operation failed: monitor agent: ",
        "Error: agent operation failed: find libraries: libkrun/libkrunfw not found. ",
        "Install smolvm with bundled libraries or set SMOLVM_LIB_DIR. ",
        "(boot process exited (code 1) before the agent was ready)"
    );
    const SOCKET: &str = concat!(
        "Error: agent operation failed: start machine: agent operation failed: monitor agent: ",
        "Error: agent operation failed: configure virtio-net: failed to bind virtio-net socket: ",
        "path must be shorter than SUN_LEN (boot process exited (code 1) before the agent was ready)"
    );
    let mut lines = text.lines();
    let name = lines
        .next()?
        .strip_prefix("Starting machine '")?
        .strip_suffix("'...")?;
    if !crate::codec::valid_vm_name(name) {
        return None;
    }
    match (lines.next()?, lines.next()) {
        (LIBRARIES, None) => Some(Excerpt::MissingLibraries),
        (SOCKET, None) => Some(Excerpt::NetworkSocketPathTooLong),
        _ => None,
    }
}

pub fn diagnostic(exit_code: Option<i32>, stderr: &[u8]) -> CliDiagnostic {
    // Only fixed diagnostic phrases cross the display boundary. An arbitrary
    // value (even without a recognizable token prefix) can be sensitive.
    const PHRASES: &[&str] = &[
        "error",
        "permission denied",
        "access is denied",
        "connection refused",
        "connection timed out",
        "not found",
        "no such file or directory",
        "invalid argument",
        "use an exact DNS hostname or *.domain",
        "network is unreachable",
        "operation timed out",
    ];
    let text = String::from_utf8_lossy(stderr);
    if exit_code == Some(1) {
        if let Some(stderr) = start_error(&text) {
            return CliDiagnostic { exit_code, stderr };
        }
    }
    let mut phrases = Vec::new();
    let mut length = 0;
    let mut masked = false;
    let mut informative = false;
    for part in text
        .lines()
        .flat_map(|line| line.split(": "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let safe = PHRASES
            .iter()
            .copied()
            .find(|s| s.eq_ignore_ascii_case(part));
        if !phrases.is_empty() {
            length += 2;
        }
        masked |= safe.is_none();
        informative |= safe.is_some_and(|phrase| phrase != "error");
        // A redacted segment occupies at least one character in any display language.
        length += safe.map_or(1, str::len);
        phrases.push(safe);
        if length >= 200 {
            break;
        }
    }
    CliDiagnostic {
        exit_code,
        stderr: if masked && !informative {
            Excerpt::Masked
        } else {
            Excerpt::Phrases(phrases)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_prefix_does_not_make_a_masked_message_informative() {
        let diagnostic = diagnostic(Some(19), b"ErRoR: token=example: private message");
        assert_eq!(diagnostic.stderr, Excerpt::Masked);
        assert_eq!(diagnostic.exit_code, Some(19));
    }

    #[test]
    fn only_a_whole_host_hint_is_safe_to_display() {
        let hint = "use an exact DNS hostname or *.domain";
        for input in [
            format!("Error: {hint} extra"),
            format!("Error: prefix {hint}"),
            "Error: config operation failed: update: '=absent.invalid' is not in machine 'vmstudio-ui6''s allowed hosts".into(),
            "Error: config operation failed: update: removing the last allowed host or CIDR would allow egress to every host; say so explicitly (--net on the CLI, allowAll on the API), or turn networking off instead".into(),
        ] {
            assert_eq!(diagnostic(Some(1), input.as_bytes()).stderr, Excerpt::Masked);
        }
        for kind in ["allow host", "allow host pattern"] {
            let raw = format!(
                "Error: config operation failed: {kind}: invalid host pattern \"bad name\": {hint}"
            );
            assert_eq!(
                diagnostic(Some(1), raw.as_bytes()).stderr,
                Excerpt::Phrases(vec![Some("error"), None, None, None, Some(hint)])
            );
        }
    }

    #[test]
    fn masks_secrets_before_limiting_the_excerpt() {
        let input = format!(
            "token={}\npassword=sample\nC:\\Users\\Example\\profile\nError: permission denied",
            "X".repeat(400)
        );
        let d = diagnostic(Some(7), input.as_bytes());
        assert_eq!(d.exit_code, Some(7));
        assert_eq!(
            d.stderr,
            Excerpt::Phrases(vec![
                None,
                None,
                None,
                Some("error"),
                Some("permission denied")
            ])
        );
        let repeated = "permission denied\n".repeat(30);
        let Excerpt::Phrases(phrases) = diagnostic(None, repeated.as_bytes()).stderr else {
            panic!("expected allowlisted phrases");
        };
        assert_eq!(phrases.len(), 11);
        assert!(phrases
            .iter()
            .all(|phrase| *phrase == Some("permission denied")));
    }
}
