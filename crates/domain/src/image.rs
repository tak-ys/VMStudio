//! Registry references accepted by the VM creation form.
//! Grammar follows distribution/reference; local archive forms are excluded.
use std::net::Ipv6Addr;

fn valid_host(host: &str) -> bool {
    let (name, port) = if host.starts_with('[') {
        let Some((addr, tail)) = host.split_once(']') else {
            return false;
        };
        if addr[1..].parse::<Ipv6Addr>().is_err() {
            return false;
        }
        if tail.is_empty() {
            return true;
        }
        ("", tail.strip_prefix(':'))
    } else {
        let (domain, port) = host
            .split_once(':')
            .map_or((host, None), |(h, p)| (h, Some(p)));
        if !domain.split('.').all(|label| {
            !label.is_empty()
                && label.as_bytes()[0].is_ascii_alphanumeric()
                && label.as_bytes().last().unwrap().is_ascii_alphanumeric()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }) {
            return false;
        }
        (domain, port)
    };
    match port {
        Some(p) => !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()),
        None => !name.is_empty(),
    }
}

fn component(s: &str) -> bool {
    let mut bytes = s.bytes().peekable();
    loop {
        let mut length = 0;
        while bytes
            .next_if(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            .is_some()
        {
            length += 1;
        }
        if length == 0 {
            return false;
        }
        match bytes.next() {
            None => return true,
            Some(b'.') => {}
            Some(b'_') => {
                bytes.next_if_eq(&b'_');
            }
            Some(b'-') => while bytes.next_if_eq(&b'-').is_some() {},
            _ => return false,
        }
    }
}

pub fn valid_registry_image(image: &str) -> bool {
    if !image.is_ascii()
        || [".tar", ".tar.gz", ".tgz"]
            .iter()
            .any(|s| image.ends_with(s))
    {
        return false;
    }
    let (tagged, digest) = image
        .split_once('@')
        .map_or((image, None), |(n, d)| (n, Some(d)));
    if let Some(digest) = digest {
        let Some((algorithm, hex)) = digest.split_once(':') else {
            return false;
        };
        let length = match algorithm {
            "sha256" => 64,
            "sha384" => 96,
            "sha512" => 128,
            _ => return false,
        };
        if hex.len() != length || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
    }
    let (base, last) = tagged.rsplit_once('/').unwrap_or(("", tagged));
    let (leaf, tag) = last
        .split_once(':')
        .map_or((last, None), |(n, t)| (n, Some(t)));
    if let Some(tag) = tag {
        let b = tag.as_bytes();
        if b.is_empty()
            || b.len() > 128
            || !(b[0].is_ascii_alphanumeric() || b[0] == b'_')
            || !b
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        {
            return false;
        }
    }
    if !component(leaf) || tagged.len() - last.len() + leaf.len() > 255 || tagged.starts_with('/') {
        return false;
    }
    if base.is_empty() {
        return true;
    }
    let mut parts = base.split('/');
    let first = parts.next().unwrap();
    let registry = first.contains(['.', ':', '['])
        || first == "localhost"
        || first.bytes().any(|b| b.is_ascii_uppercase());
    (if registry {
        valid_host(first)
    } else {
        component(first)
    }) && parts.all(component)
}
