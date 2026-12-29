//! Loopback WebSocket server for [`ATTACH_PATH`] in apps that embed an NSH
//! view directly instead of connecting to an `nsh dev` server.
//!
//! Speaks the same [`AttachRequest`] / [`AttachReply`] wire protocol that
//! [`crate::Attachment`] and `nsh test --attach` speak, with the same local
//! safety checks as [`crate::DevServer`]'s `/attach` endpoint: loopback only,
//! no browser `Origin`, IP/localhost `Host` only (DNS rebinding guard) and
//! constant-time token verification.

use std::{
    io::{self, ErrorKind},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use tungstenite::{
    Message, WebSocket,
    handshake::server::{ErrorResponse, Request, Response},
    http::{StatusCode, header},
    protocol::WebSocketConfig,
};

use crate::{
    protocol::{
        ATTACH_PATH, AttachHost, AttachReply, AttachRequest, HostPlatform, MAX_MESSAGE_SIZE,
        PROTOCOL_VERSION, StepOutcome, TestStep,
    },
    security::{address_host, same_token},
};

/// How long a newly accepted client may take to send its WebSocket handshake
/// and [`AttachRequest::Hello`].
const HELLO: Duration = Duration::from_secs(5);
/// Read poll interval once authenticated, so connected clients notice server
/// shutdown promptly without busy-spinning.
const IDLE_POLL: Duration = Duration::from_millis(250);
/// Maximum number of concurrent attached client connections.
const MAX_CLIENTS: usize = 16;

/// Handler invoked on a client thread to take one [`TestStep`] within its
/// timeout.
type StepHandler = Arc<dyn Fn(TestStep, Duration) -> StepOutcome + Send + Sync>;

struct RegisteredHost {
    id: u64,
    device: String,
    platform: Option<HostPlatform>,
    take: StepHandler,
}

struct Shared {
    token: String,
    closed: AtomicBool,
    active_clients: AtomicUsize,
    next_host: AtomicU64,
    hosts: Mutex<Vec<RegisteredHost>>,
}

/// Loopback WebSocket server exposing [`ATTACH_PATH`] so [`crate::Attachment`]
/// and `nsh test --attach` can inspect and drive embedded NSH views in-process
/// without connecting to an external `nsh dev` server.
///
/// One server can host any number of views registered via
/// [`AttachServer::register`] (for example, every window of a multi-window
/// desktop app). Dropping the server stops listening and ends active client
/// loops.
pub struct AttachServer {
    shared: Arc<Shared>,
    addr: SocketAddr,
    accept: Mutex<Option<JoinHandle<()>>>,
}

/// Registration of one host on an [`AttachServer`]. Dropping it unregisters the
/// host so future connections no longer list it and in-flight/later steps fail
/// cleanly.
pub struct AttachRegistration {
    shared: Weak<Shared>,
    id: u64,
}

impl AttachRegistration {
    /// The host id advertised in [`AttachHost::id`].
    pub fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for AttachRegistration {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            shared
                .hosts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|h| h.id != self.id);
        }
    }
}

impl AttachServer {
    /// Starts listening for [`ATTACH_PATH`] connections on loopback `addr`,
    /// requiring `token` in [`AttachRequest::Hello`].
    ///
    /// Fails with [`ErrorKind::InvalidInput`] if `addr` is not a loopback
    /// address or `token` is empty.
    pub fn start(addr: SocketAddr, token: impl Into<String>) -> io::Result<Arc<AttachServer>> {
        if !addr.ip().is_loopback() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!("attach server only listens on loopback, not {addr}"),
            ));
        }
        let token = token.into();
        if token.is_empty() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "attach server requires a non-empty token",
            ));
        }
        let listener = TcpListener::bind(addr)?;
        let bound = listener.local_addr()?;
        let shared = Arc::new(Shared {
            token,
            closed: AtomicBool::new(false),
            active_clients: AtomicUsize::new(0),
            next_host: AtomicU64::new(1),
            hosts: Mutex::default(),
        });
        let loop_shared = Arc::clone(&shared);
        let accept = thread::Builder::new()
            .name("nsh-attach-server".into())
            .spawn(move || accept_loop(listener, loop_shared))?;
        Ok(Arc::new(AttachServer {
            shared,
            addr: bound,
            accept: Mutex::new(Some(accept)),
        }))
    }

    /// The bound loopback address (useful when started with port `0`).
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Registers a host named `device` on this server. Steps addressed to its
    /// [`AttachHost::id`] call `take` on the client's thread. Dropping the
    /// returned [`AttachRegistration`] removes the host.
    pub fn register(
        &self,
        device: impl Into<String>,
        platform: Option<HostPlatform>,
        take: impl Fn(TestStep, Duration) -> StepOutcome + Send + Sync + 'static,
    ) -> AttachRegistration {
        let id = self.shared.next_host.fetch_add(1, Ordering::Relaxed);
        self.shared
            .hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(RegisteredHost {
                id,
                device: device.into(),
                platform,
                take: Arc::new(take),
            });
        AttachRegistration {
            shared: Arc::downgrade(&self.shared),
            id,
        }
    }

    /// Stops accepting new connections and waits for the accept loop to exit.
    pub fn stop(&self) {
        if self.shared.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.shared
            .hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        // Wake the blocking `TcpListener::accept` cleanly.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(100));
        if let Some(handle) = self.accept.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AttachServer {
    fn drop(&mut self) {
        self.stop();
    }
}

struct ClientSlot(Arc<Shared>);

impl Drop for ClientSlot {
    fn drop(&mut self) {
        self.0.active_clients.fetch_sub(1, Ordering::AcqRel);
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    while !shared.closed.load(Ordering::Acquire) {
        let (stream, peer) = match listener.accept() {
            Ok(conn) => conn,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => {
                if !shared.closed.load(Ordering::Acquire) {
                    log::debug!("attach server accept ended: {err}");
                }
                break;
            }
        };
        if shared.closed.load(Ordering::Acquire) {
            break;
        }
        if !peer.ip().is_loopback() {
            log::warn!("attach server: refused connection from non-loopback {peer}");
            continue;
        }
        let current = shared.active_clients.fetch_add(1, Ordering::AcqRel);
        if current >= MAX_CLIENTS {
            shared.active_clients.fetch_sub(1, Ordering::AcqRel);
            log::warn!("attach server: refused {peer} (too many concurrent clients)");
            continue;
        }
        let slot = ClientSlot(Arc::clone(&shared));
        let client_shared = Arc::clone(&shared);
        let spawned = thread::Builder::new()
            .name("nsh-attach-client".into())
            .spawn(move || {
                let _slot = slot;
                if let Err(err) = serve_client(stream, peer, client_shared) {
                    log::debug!("attach client {peer} ended: {err}");
                }
            });
        if let Err(err) = spawned {
            log::debug!("attach server could not spawn client thread: {err}");
        }
    }
}

fn http_error(status: StatusCode) -> ErrorResponse {
    tungstenite::http::Response::builder()
        .status(status)
        .body(None)
        .expect("valid HTTP error response")
}

fn handshake_allowed(request: &Request) -> Result<(), StatusCode> {
    if request.uri().path() != ATTACH_PATH {
        return Err(StatusCode::NOT_FOUND);
    }
    if request.headers().contains_key(header::ORIGIN) {
        return Err(StatusCode::FORBIDDEN);
    }
    let host_ok = match request.headers().get(header::HOST) {
        Some(host) => host.to_str().is_ok_and(address_host),
        None => request.uri().host().is_none_or(address_host),
    };
    if !host_ok {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

fn serve_client(stream: TcpStream, peer: SocketAddr, shared: Arc<Shared>) -> Result<(), String> {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HELLO));
    let _ = stream.set_write_timeout(Some(HELLO));

    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_SIZE))
        .max_frame_size(Some(MAX_MESSAGE_SIZE));
    #[allow(
        clippy::result_large_err,
        reason = "tungstenite::accept_hdr_with_config requires ErrorResponse by value"
    )]
    let callback = |request: &Request, response: Response| match handshake_allowed(request) {
        Ok(()) => Ok(response),
        Err(status) => {
            log::warn!(
                "attach server: refused {} from {peer} ({status})",
                request.uri().path()
            );
            Err(http_error(status))
        }
    };
    let mut socket = tungstenite::accept_hdr_with_config(stream, callback, Some(config))
        .map_err(|e| e.to_string())?;

    let hello_text = read_text_until(&mut socket, Instant::now() + HELLO, &shared)?;
    let hello: AttachRequest = serde_json::from_str(&hello_text).map_err(|e| e.to_string())?;
    let refusal = match hello {
        AttachRequest::Hello { protocol, .. } if protocol != PROTOCOL_VERSION => Some(format!(
            "the dev server speaks protocol {PROTOCOL_VERSION}, this nsh {protocol}: use the nsh \
             that runs the session"
        )),
        AttachRequest::Hello { token, .. } => {
            if same_token(&shared.token, &token) {
                None
            } else {
                Some("the session's token differs: it was replaced or restarted".into())
            }
        }
        AttachRequest::Step { .. } => Some("expected hello".into()),
    };
    if let Some(message) = refusal {
        send_reply(&mut socket, &AttachReply::Refused { message })?;
        let _ = socket.close(None);
        return Ok(());
    }

    let hosts: Vec<AttachHost> = shared
        .hosts
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|h| AttachHost {
            id: h.id,
            device: h.device.clone(),
            platform: h.platform,
            steps: true,
        })
        .collect();
    send_reply(&mut socket, &AttachReply::Hosts { hosts })?;

    let _ = socket.get_mut().set_read_timeout(Some(IDLE_POLL));
    let _ = socket.get_mut().set_write_timeout(None);

    while !shared.closed.load(Ordering::Acquire) {
        let text = match socket.read() {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(_)) => break,
            Ok(_) => continue,
            Err(tungstenite::Error::Io(err))
                if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                continue;
            }
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => break,
            Err(err) => return Err(err.to_string()),
        };
        let request: AttachRequest = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let AttachRequest::Step {
            id,
            host,
            step,
            timeout_ms,
        } = request
        else {
            continue;
        };
        let outcome = if matches!(step, TestStep::Quit) {
            StepOutcome::Failed {
                message: "an attached session leaves the app running: it does not quit it".into(),
            }
        } else {
            let handler = shared
                .hosts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .find(|h| h.id == host)
                .map(|h| Arc::clone(&h.take));
            match handler {
                Some(take) => take(step, Duration::from_millis(timeout_ms)),
                None => StepOutcome::Failed {
                    message: "the host left, or takes no steps".into(),
                },
            }
        };
        send_reply(&mut socket, &AttachReply::StepDone { id, outcome })?;
    }
    Ok(())
}

fn read_text_until(
    socket: &mut WebSocket<TcpStream>,
    deadline: Instant,
    shared: &Shared,
) -> Result<String, String> {
    loop {
        if shared.closed.load(Ordering::Acquire) {
            return Err("attach server stopped".into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("no hello".into());
        }
        let _ = socket.get_mut().set_read_timeout(Some(left.min(IDLE_POLL)));
        match socket.read() {
            Ok(Message::Text(text)) => return Ok(text.to_string()),
            Ok(Message::Close(_)) => return Err("closed before hello".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(err))
                if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(err) => return Err(err.to_string()),
        }
    }
}

fn send_reply(socket: &mut WebSocket<TcpStream>, reply: &AttachReply) -> Result<(), String> {
    let text = serde_json::to_string(reply).map_err(|e| e.to_string())?;
    socket
        .send(Message::Text(text.into()))
        .map_err(|e| e.to_string())
}
