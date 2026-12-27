//! The proxy set in Windows (Settings, Network & internet, Proxy), for the
//! downloads that go through ureq: `fetch` and the updater
//! (`nsh_engine::net`), and remote images (`image::loader`). ureq reads the
//! environment's proxy only; the callers ask here when it names none.
//!
//! The settings are read for each request, so a proxy that is turned on or
//! off while the app runs counts from the next one, as in a browser.
//!
//! - **`https` only.** ureq opens a `CONNECT` tunnel for every request, and
//!   many proxies refuse one to port 80. Plain `http` stays direct.
//! - **Loopback is always direct**, as in WinINet: the dev server is there.
//! - **Not read:** a setup script (PAC) and automatic detection.

use url::{Host, Url};

/// Where Windows keeps the settings, under `HKEY_CURRENT_USER`.
#[cfg(windows)]
const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

/// The URL of the proxy that Windows sets for `url`; `None`: connect directly.
#[cfg(windows)]
pub fn for_url(url: &str) -> Option<String> {
    let url = target(url)?;
    let (servers, mut bypass) = registry::read(KEY)?;
    // ureq reads it only along with a proxy of the environment's own.
    if let Ok(hosts) = std::env::var("NO_PROXY") {
        bypass.push(';');
        bypass.push_str(&hosts);
    }
    choose(&url, &servers, &bypass)
}

/// `url` when a proxy may carry it: `https`, and not to this machine.
fn target(url: &str) -> Option<Url> {
    let url = Url::parse(url).ok()?;
    let local = match url.host()? {
        Host::Domain(host) => host == "localhost" || host.ends_with(".localhost"),
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
    };
    (url.scheme() == "https" && !local).then_some(url)
}

/// The proxy for `url` out of `servers` (`ProxyServer`), unless `bypass`
/// (`ProxyOverride`) lists its host.
fn choose(url: &Url, servers: &str, bypass: &str) -> Option<String> {
    let bypassed = bypass
        .split(|c: char| c == ';' || c == ',' || c.is_whitespace())
        .any(|entry| !entry.is_empty() && bypasses(entry, url));
    if bypassed { None } else { server(servers) }
}

/// The proxy for `https` in `servers`: one for everything
/// (`127.0.0.1:8080`), or one per protocol (`http=a:80;https=b:80;socks=c:1080`),
/// where `socks` serves the protocols that have none of their own.
fn server(servers: &str) -> Option<String> {
    let mut socks = None;
    for entry in servers.split(|c: char| c == ';' || c.is_whitespace()) {
        let (scheme, address) = match entry.split_once('=') {
            None => ("http", entry),
            Some((key, address)) if key.eq_ignore_ascii_case("https") => ("http", address),
            // WinINet speaks version 4 to a proxy set as `socks`.
            Some((key, address)) if key.eq_ignore_ascii_case("socks") => ("socks4a", address),
            Some(_) => continue,
        };
        if address.is_empty() {
            continue;
        }
        // `socks4a` and `socks5h` have the proxy resolve the host. With the
        // others ureq does, and hands on its first address only, which may be
        // an IPv6 one that the proxy cannot reach.
        let proxy = match address.split_once("://") {
            None => format!("{scheme}://{address}"),
            Some(("socks4", host)) => format!("socks4a://{host}"),
            Some(("socks" | "socks5", host)) => format!("socks5h://{host}"),
            Some(_) => address.to_owned(),
        };
        if scheme == "http" {
            return Some(proxy);
        }
        socks.get_or_insert(proxy);
    }
    socks
}

/// Whether an entry of the bypass list names the host of `url`: a host with
/// `*` for any characters, perhaps with a scheme and a port, `.example.com`
/// for the names under it, or `<local>` for the names without a dot.
fn bypasses(entry: &str, url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if entry.eq_ignore_ascii_case("<local>") {
        return matches!(url.host(), Some(Host::Domain(name)) if !name.contains('.'));
    }
    let entry = entry.to_ascii_lowercase();
    let entry = match entry.split_once("://") {
        Some((scheme, _)) if scheme != url.scheme() => return false,
        Some((_, rest)) => rest,
        None => &entry,
    };
    let (pattern, port) = match entry.rsplit_once(':') {
        // `[::1]`, not `[::1]:443`.
        Some(_) if entry.ends_with(']') => (entry, None),
        Some((pattern, port)) => match port.parse::<u16>() {
            Ok(port) => (pattern, Some(port)),
            Err(_) => return false,
        },
        None => (entry, None),
    };
    let named = if pattern.starts_with('.') {
        host.ends_with(pattern)
    } else {
        matches(pattern, host)
    };
    named && port.is_none_or(|port| url.port_or_known_default() == Some(port))
}

/// Whether `text` is `pattern`, where each `*` stands for any characters.
fn matches(pattern: &str, text: &str) -> bool {
    let Some((first, rest)) = pattern.split_once('*') else {
        return pattern == text;
    };
    let Some(mut text) = text.strip_prefix(first) else {
        return false;
    };
    let (middle, last) = rest.rsplit_once('*').unwrap_or(("", rest));
    for part in middle.split('*') {
        match text.find(part) {
            Some(at) => text = &text[at + part.len()..],
            None => return false,
        }
    }
    text.ends_with(last)
}

#[cfg(windows)]
mod registry {
    use std::ptr::null_mut;

    use windows_sys::Win32::{
        Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS},
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW},
    };

    /// The proxies and the bypass list in `key`, while the proxy is on.
    pub(super) fn read(key: &str) -> Option<(String, String)> {
        let key = wide(key);
        if number(&key, "ProxyEnable")? == 0 {
            return None;
        }
        let bypass = string(&key, "ProxyOverride").unwrap_or_default();
        Some((string(&key, "ProxyServer")?, bypass))
    }

    /// `text` with a terminating zero.
    pub(super) fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn number(key: &[u16], name: &str) -> Option<u32> {
        let mut value = 0u32;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: both names end in a zero, and `value` holds `size` bytes.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_REG_DWORD,
                null_mut(),
                (&raw mut value).cast(),
                &mut size,
            )
        };
        (status == ERROR_SUCCESS).then_some(value)
    }

    fn string(key: &[u16], name: &str) -> Option<String> {
        let name = wide(name);
        let mut data = vec![0u16; 256];
        loop {
            let mut size = size_of_val(data.as_slice()) as u32;
            // SAFETY: both names end in a zero, and `data` holds `size` bytes.
            let status = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    RRF_RT_REG_SZ,
                    null_mut(),
                    data.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            match status {
                ERROR_SUCCESS => {
                    let len = data.iter().position(|&u| u == 0).unwrap_or(data.len());
                    return Some(String::from_utf16_lossy(&data[..len]));
                }
                // `size` is what it takes now; it may grow again.
                ERROR_MORE_DATA => data = vec![0; (size as usize).div_ceil(2).max(data.len() * 2)],
                _ => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxy(url: &str, servers: &str, bypass: &str) -> Option<String> {
        choose(&target(url)?, servers, bypass)
    }

    #[test]
    fn a_proxy_for_https_is_found_in_every_form() {
        for (servers, expected) in [
            ("127.0.0.1:8800", Some("http://127.0.0.1:8800")),
            ("http://127.0.0.1:8800", Some("http://127.0.0.1:8800")),
            ("http=a:80;https=b:81;socks=c:1080", Some("http://b:81")),
            ("socks=c:1080;HTTPS=b:81", Some("http://b:81")),
            ("http=a:80 https=b:81", Some("http://b:81")),
            ("http=a:80;socks=c:1080", Some("socks4a://c:1080")),
            ("socks=socks5://c:1080", Some("socks5h://c:1080")),
            ("socks5://c:1080", Some("socks5h://c:1080")),
            ("http=a:80;ftp=d:21", None),
            ("https=", None),
            ("", None),
        ] {
            let found = proxy("https://github.com/", servers, "");
            assert_eq!(found.as_deref(), expected, "{servers}");
        }
    }

    #[test]
    fn http_and_loopback_urls_are_direct() {
        for url in [
            "http://example.com/",
            "https://localhost:8443/",
            "https://app.localhost/",
            "https://127.0.0.1/",
            "https://[::1]:8443/",
            "asset:/logo.png",
            "not a url",
        ] {
            assert_eq!(proxy(url, "127.0.0.1:8800", ""), None, "{url}");
        }
    }

    #[test]
    fn the_bypass_list_names_hosts() {
        let bypassed = |url: &str, list: &str| proxy(url, "127.0.0.1:8800", list).is_none();
        for (list, url, expected) in [
            ("<local>", "https://intranet/", true),
            ("<local>", "https://example.com/", false),
            ("<local>", "https://[2001:db8::1]/", false),
            ("*.example.com", "https://api.example.com/", true),
            ("*.example.com", "https://example.com/", false),
            ("*.Example.com", "https://API.example.COM/", true),
            (".example.com", "https://api.example.com/", true),
            (".example.com", "https://example.com/", false),
            ("example.com", "https://api.example.com/", false),
            ("10.*;192.168.*", "https://192.168.1.4/", true),
            ("10.*; 192.168.*", "https://10.0.0.1/", true),
            ("10.*", "https://110.0.0.1/", false),
            ("a*b*c.com", "https://a-b-b-c.com/", true),
            ("a*b*c.com", "https://a-c.com/", false),
            ("ab*ba", "https://aba/", false),
            ("*", "https://example.com/", true),
            ("https://example.com", "https://example.com/", true),
            ("http://example.com", "https://example.com/", false),
            ("example.com:443", "https://example.com/", true),
            ("example.com:443", "https://example.com:8443/", false),
            ("[2001:db8::1]", "https://[2001:db8::1]/", true),
            ("[2001:db8::1]:443", "https://[2001:db8::1]/", true),
            (";;", "https://example.com/", false),
        ] {
            assert_eq!(bypassed(url, list), expected, "{list} {url}");
        }
    }

    /// The registry as Windows writes it, in a key of the test's own.
    #[cfg(windows)]
    #[test]
    fn the_settings_are_read_from_the_registry() {
        use registry::{read, wide};
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RegDeleteTreeW, RegSetKeyValueW,
        };

        let key = format!(r"Software\nsh-system-proxy-test-{}", std::process::id());
        let set = |name: &str, kind: u32, data: &[u8]| {
            // SAFETY: both names end in a zero; `data` with its length.
            let status = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    wide(&key).as_ptr(),
                    wide(name).as_ptr(),
                    kind,
                    data.as_ptr().cast(),
                    data.len() as u32,
                )
            };
            assert_eq!(status, 0, "{name}");
        };
        let text = |s: &str| -> Vec<u8> { wide(s).iter().flat_map(|u| u.to_le_bytes()).collect() };
        // Longer than the first buffer.
        let bypass = "*.example.com;".repeat(200);

        let missing = read(&key);
        set("ProxyServer", REG_SZ, &text("127.0.0.1:8800"));
        set("ProxyEnable", REG_DWORD, &0u32.to_le_bytes());
        let off = read(&key);
        set("ProxyEnable", REG_DWORD, &1u32.to_le_bytes());
        let on = read(&key);
        set("ProxyOverride", REG_SZ, &text(&bypass));
        let with_bypass = read(&key);
        // SAFETY: deletes the key made above.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&key).as_ptr()) };

        let server = || "127.0.0.1:8800".to_owned();
        assert_eq!(missing, None);
        assert_eq!(off, None);
        assert_eq!(on, Some((server(), String::new())));
        assert_eq!(with_bypass, Some((server(), bypass)));
    }
}
