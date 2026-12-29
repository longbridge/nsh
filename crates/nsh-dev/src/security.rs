//! Shared loopback and token checks for `/ws` and `/attach`.

/// Whether `given` is the expected token, compared in a time that does not
/// depend on where they differ.
pub(crate) fn same_token(expected: &str, given: &str) -> bool {
    expected.len() == given.len()
        && expected
            .bytes()
            .zip(given.bytes())
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
}

/// Whether `host` (a `Host` header, maybe with its port) is an IP address
/// or `localhost`: names that no other site's DNS gives. A name may be
/// rebound to this machine by its site's DNS (a public name) or by anyone
/// on the network (`.local`, a name of one label), so only these pass.
pub(crate) fn address_host(host: &str) -> bool {
    let Some(name) = host_name(host) else {
        return false;
    };
    name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::IpAddr>().is_ok()
}

/// The name or address of a `Host` without its port: `[::1]:80` → `::1`,
/// `127.0.0.1:80` → `127.0.0.1`, `localhost` → `localhost`; `None` for an
/// IPv6 address with anything but a port after it.
fn host_name(host: &str) -> Option<&str> {
    match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((ip, port)) if port.is_empty() || port.starts_with(':') => Some(ip),
            _ => None,
        },
        None => Some(host.rsplit_once(':').map_or(host, |(name, _)| name)),
    }
}
