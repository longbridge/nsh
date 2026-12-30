//! Who the dev server answers when it listens on the network: this machine
//! always, another one only with the app's token
//! ([`crate::DevServer::start_with_host_token`]).
//!
//! A host brings the token in its URL's query ([`HOST_TOKEN_QUERY`]). A browser
//! brings it so once, when it opens the page, and in a cookie from then on.
//! Hosts name assets by the server's address alone, so an asset also goes to
//! an address a host is connected from.

use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
};

use axum::{
    extract::{ConnectInfo, MatchedPath, Request, State},
    http::{HeaderMap, StatusCode, Uri, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::{
    protocol::HOST_TOKEN_QUERY,
    server::{same_token, wants_page},
};

/// The route of the app's assets.
pub(crate) const ASSETS_ROUTE: &str = "/assets/{*path}";

/// How many refused addresses the log names: anything on the network can
/// cause a line.
const REFUSALS_LOGGED: usize = 32;

/// What other machines need to be answered, and which are connected.
pub(crate) struct HostToken {
    /// `None`: any machine is answered.
    token: Option<String>,
    /// How many hosts are connected from each address.
    connected: Mutex<HashMap<IpAddr, usize>>,
    /// The addresses the log named as refused.
    refused: Mutex<HashSet<IpAddr>>,
}

impl HostToken {
    pub(crate) fn new(token: Option<String>) -> HostToken {
        HostToken {
            token,
            connected: Mutex::default(),
            refused: Mutex::default(),
        }
    }

    /// Counts a host connected from `peer` until the value returned drops.
    pub(crate) fn connect(self: &Arc<Self>, peer: SocketAddr) -> ConnectedFrom {
        let ip = peer.ip().to_canonical();
        *self
            .connected
            .lock()
            .expect("connected lock")
            .entry(ip)
            .or_default() += 1;
        ConnectedFrom {
            hosts: self.clone(),
            ip,
        }
    }

    fn is_connected(&self, ip: IpAddr) -> bool {
        self.connected
            .lock()
            .expect("connected lock")
            .contains_key(&ip)
    }

    /// Whether to log the refusal of `ip`: once each, for the first ones.
    fn first_refusal(&self, ip: IpAddr) -> bool {
        let mut refused = self.refused.lock().expect("refused lock");
        refused.len() < REFUSALS_LOGGED && refused.insert(ip)
    }
}

/// A host's connection, as [`HostToken::connect`] counts it.
pub(crate) struct ConnectedFrom {
    hosts: Arc<HostToken>,
    ip: IpAddr,
}

impl Drop for ConnectedFrom {
    fn drop(&mut self) {
        let mut connected = self.hosts.connected.lock().expect("connected lock");
        if let Some(count) = connected.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                connected.remove(&self.ip);
            }
        }
    }
}

/// [`admit`]'s state: the server's token and the port of the listener, which
/// names the cookie (browsers send a host's cookies to all its ports).
#[derive(Clone)]
pub(crate) struct Admission {
    pub(crate) hosts: Arc<HostToken>,
    pub(crate) port: u16,
}

/// Answers a request from this machine, or one that brings the token;
/// refuses the others (`403`). Decides by the connection's address only: a
/// header says what its sender likes.
pub(crate) async fn admit(
    State(Admission { hosts, port }): State<Admission>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let Some(token) = &hosts.token else {
        return next.run(request).await;
    };
    let ip = peer.ip().to_canonical();
    if ip.is_loopback() {
        return next.run(request).await;
    }
    let route = request.extensions().get::<MatchedPath>();
    let uri = request.uri();
    if query_has_token(uri, token) {
        let page = route.is_none()
            && (matches!(uri.path(), "/" | "/index.html")
                || wants_page(request.method(), uri, request.headers()));
        return if page {
            sign_in(uri, token, port)
        } else {
            next.run(request).await
        };
    }
    let is_asset = route.is_some_and(|route| route.as_str() == ASSETS_ROUTE);
    if cookie_has_token(request.headers(), port, token) || (is_asset && hosts.is_connected(ip)) {
        return next.run(request).await;
    }
    if hosts.first_refusal(ip) {
        log::warn!(
            "dev server: refused {ip}, which did not bring this app's token: connect it with the \
             address `nsh dev --server-only` prints for devices on this network (it ends in \
             ?{HOST_TOKEN_QUERY}=…), or run with --without-token to let any device on the network in"
        );
    }
    (
        StatusCode::FORBIDDEN,
        "This dev server needs the app's token: open the address nsh prints in the terminal.\n",
    )
        .into_response()
}

/// Keeps the token in a cookie, which the page's scripts cannot read, and
/// sends the browser on to the same address without it. The page does that,
/// not a redirect: from another site's link (a chat, a mail) a redirect is
/// still that site's navigation, and leaves out a `SameSite=Strict` cookie.
fn sign_in(uri: &Uri, token: &str, port: u16) -> Response {
    (
        [
            (
                header::REFRESH,
                format!("0;url={}", without_token(uri, token)),
            ),
            (
                header::SET_COOKIE,
                format!(
                    "{}={token}; Path=/; HttpOnly; SameSite=Strict",
                    cookie_name(port)
                ),
            ),
            (header::CACHE_CONTROL, "no-store".to_owned()),
            (header::REFERRER_POLICY, "no-referrer".to_owned()),
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_owned()),
        ],
        "<!doctype html><title>nsh dev</title>",
    )
        .into_response()
}

fn cookie_name(port: u16) -> String {
    format!("nsh-dev-{port}")
}

/// Whether a query's `pair` is the token. The app's own pages may take a
/// parameter of that name: another value is theirs.
fn is_token(pair: &str, token: &str) -> bool {
    pair.split_once('=')
        .is_some_and(|(name, value)| name == HOST_TOKEN_QUERY && same_token(token, value))
}

fn query_has_token(uri: &Uri, token: &str) -> bool {
    uri.query()
        .is_some_and(|query| query.split('&').any(|pair| is_token(pair, token)))
}

fn cookie_has_token(headers: &HeaderMap, port: u16, token: &str) -> bool {
    let name = cookie_name(port);
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .any(|(key, value)| key == name && same_token(token, value))
}

/// The path and query of `uri` without the token. One slash starts it: a
/// target that starts with two names another site.
fn without_token(uri: &Uri, token: &str) -> String {
    let path = uri.path().trim_start_matches(['/', '\\']);
    let query: Vec<&str> = uri
        .query()
        .into_iter()
        .flat_map(|query| query.split('&'))
        .filter(|pair| !is_token(pair, token))
        .collect();
    if query.is_empty() {
        format!("/{path}")
    } else {
        format!("/{path}?{}", query.join("&"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "00112233445566778899aabbccddeeff";

    #[test]
    fn the_token_leaves_the_address_and_nothing_else_does() {
        let left = |uri: &str| without_token(&uri.parse().unwrap(), TOKEN);
        assert_eq!(left(&format!("/?token={TOKEN}")), "/");
        assert_eq!(
            left(&format!("/a/b?tab=live&token={TOKEN}&x=1")),
            "/a/b?tab=live&x=1"
        );
        // The app's own parameter of that name.
        assert_eq!(
            left(&format!("/a?token=mine&token={TOKEN}")),
            "/a?token=mine"
        );
        // Never another site.
        assert_eq!(
            left(&format!("//evil.example/?token={TOKEN}")),
            "/evil.example/"
        );
        assert_eq!(
            left(&format!("/\\evil.example/?token={TOKEN}")),
            "/evil.example/"
        );
    }

    #[test]
    fn a_cookie_is_its_ports() {
        let has = |cookie: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::COOKIE, cookie.parse().unwrap());
            cookie_has_token(&headers, 8790, TOKEN)
        };
        assert!(has(&format!("nsh-dev-8790={TOKEN}")));
        assert!(has(&format!("a=b; nsh-dev-8790={TOKEN}; c=d")));
        assert!(!has(&format!("nsh-dev-8791={TOKEN}")));
        assert!(!has("nsh-dev-8790="));
        assert!(!has(&format!("nsh-dev-8790={TOKEN}0")));
    }

    #[test]
    fn an_address_is_connected_while_one_of_its_hosts_is() {
        let hosts = Arc::new(HostToken::new(Some(TOKEN.into())));
        let ip: IpAddr = "192.168.1.20".parse().unwrap();
        let first = hosts.connect((ip, 1).into());
        // As a listener of both families names the same device.
        let second = hosts.connect("[::ffff:192.168.1.20]:2".parse().unwrap());
        drop(first);
        assert!(hosts.is_connected(ip));
        assert!(!hosts.is_connected("192.168.1.21".parse().unwrap()));
        drop(second);
        assert!(!hosts.is_connected(ip));
    }

    #[test]
    fn a_refused_address_is_logged_once_and_the_first_ones_only() {
        let hosts = HostToken::new(Some(TOKEN.into()));
        let ip = |n: usize| IpAddr::from([10, 0, 0, n as u8]);
        assert!(hosts.first_refusal(ip(0)));
        assert!(!hosts.first_refusal(ip(0)));
        for n in 1..REFUSALS_LOGGED {
            assert!(hosts.first_refusal(ip(n)));
        }
        assert!(!hosts.first_refusal(ip(REFUSALS_LOGGED)));
    }
}
