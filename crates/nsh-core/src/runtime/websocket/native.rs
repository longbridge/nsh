//! `websocket`'s native connections: `connect(url)`, allowed by the HTTP
//! grants a GET of its URL needs
//! ([`crate::access::Access::allows_websocket`]). Calls check their URL,
//! options, grant and limits in the JS call and reject at once (the codes
//! are the parent module's); the handshake is a task of the core, and each
//! connection's socket is driven by a task of its own on the engine's tokio
//! runtime. The task answers pings and keeps what arrives until it is read;
//! while 8 messages or 8 MiB wait unread it does not poll the socket, so
//! TCP's flow control holds the peer back (and pings wait) until the app
//! reads.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use futures_util::{FutureExt, SinkExt, StreamExt};
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};
use tokio_tungstenite::tungstenite::{
    Message,
    client::IntoClientRequest,
    http::{HeaderName, HeaderValue},
    protocol::{CloseFrame, WebSocketConfig},
};

use super::{
    CloseStatus, ConnectOptions, Data, busy, check_protocol, closed, denied, exceeded, slot,
    timed_out, too_long,
};
use crate::{
    element::{Held, JsError, Later, Spawned, System, io_code, spawn},
    read_share::{ReadShare, SharedStream},
};

/// The largest message one write sends or one read returns.
const LIMIT: usize = 8 * 1024 * 1024;
/// How long resolving, connecting with the handshake, a write and closing
/// may take.
const TIMEOUT: Duration = Duration::from_secs(30);
/// Unread messages at which the socket is no longer polled.
const UNREAD: usize = 8;
/// Bytes of unread messages at which the socket is no longer polled; with
/// the message that crossed it, less than twice this is kept. Native
/// memory the heap limit does not cover.
const UNREAD_BYTES: usize = LIMIT;
/// Bytes of writes not sent yet, per connection (the global `WebSocket`'s
/// `bufferedAmount` limit); a write past it rejects.
const PENDING_WRITES: usize = LIMIT;
/// Frames the app never sees (pings, pongs) taken before the engine's other
/// work gets its turn: a flooding peer always has the next one ready, and the
/// core polls tasks without tokio's budget. Messages are not counted, and
/// start the count again: with [`UNREAD`] of them waiting the socket is not
/// polled.
const FRAMES_PER_TURN: usize = 32;
/// How long one poll of a connection goes on reading ([`ReadShare`]). The core
/// polls a task that wakes itself many times in a turn, so this is less than
/// a poll could afford.
const READ_SHARE: Duration = Duration::from_micros(500);
/// The close code of a close frame without one (RFC 6455 7.1.5).
const NO_STATUS: u16 = 1005;

/// WebSocket client connections to the hosts the HTTP grants allow.
pub(super) struct WebSocket;

impl WebSocket {
    /// Connects to a `ws://` or `wss://` URL that capabilities.network allows
    /// a GET of (over `http` / `https`); at most 32 WebSockets per VM.
    pub(super) fn connect(
        url: String,
        options: Option<ConnectOptions>,
        sys: System,
    ) -> Result<impl Future<Output = Result<WebSocketConnection, JsError>>, JsError> {
        let parsed = url::Url::parse(&url)
            .map_err(|error| JsError::Type(format!("invalid WebSocket URL: {error}")))?;
        if !matches!(parsed.scheme(), "ws" | "wss") {
            return Err(JsError::Type(
                "connect(url) expects a ws:// or wss:// URL".into(),
            ));
        }
        // As the global `WebSocket`: the handshake would drop them silently.
        if parsed.fragment().is_some()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err(JsError::Type(
                "connect(url) expects a URL without credentials or fragment".into(),
            ));
        }
        let host = parsed
            .host_str()
            .ok_or_else(|| JsError::Type("WebSocket URL has no host".into()))?
            .to_owned();
        let port = parsed.port_or_known_default().ok_or_else(|| {
            JsError::Type("WebSocket URL has no port and no known default".into())
        })?;
        // Checked on the parsed URL, which is the one the handshake uses.
        if !sys.access.allows_websocket(parsed.as_str()) {
            return Err(denied(parsed.as_str()));
        }
        sys.check_connection(parsed.as_str())?;
        let held = slot(&sys)?;
        let ConnectOptions { headers, protocols } = options.unwrap_or_default();
        let headers = headers
            .into_iter()
            .map(|(name, value)| {
                Ok((
                    HeaderName::from_bytes(name.as_bytes())
                        .map_err(|e| JsError::Type(e.to_string()))?,
                    HeaderValue::from_str(&value).map_err(|e| JsError::Type(e.to_string()))?,
                ))
            })
            .collect::<Result<Vec<_>, JsError>>()?;
        Ok(open(parsed, host, port, headers, protocols, held))
    }
}

type Reply<T> = oneshot::Sender<Result<T, JsError>>;

enum Command {
    Read(Reply<Option<Message>>),
    Write(Message, Reply<()>),
    Close(CloseStatus, Reply<()>),
}

/// An open WebSocket connection: one read, up to eight commands and 8 MiB
/// of writes may wait at once.
pub(super) struct WebSocketConnection {
    commands: mpsc::Sender<Command>,
    reading: Rc<Cell<bool>>,
    /// Bytes of writes not sent yet.
    pending: Rc<Cell<usize>>,
    /// How the connection closed, once it ended; the driver sets it.
    status: Rc<RefCell<Option<CloseStatus>>>,
    /// The subprotocol the server chose (empty: none).
    protocol: String,
    /// The task driving the socket; dropping it closes the connection.
    _driver: Spawned<()>,
}

impl WebSocketConnection {
    /// Sends a text (string) or binary (Uint8Array) message of at most
    /// 8 MiB; at most 8 MiB of writes may wait to be sent.
    pub(super) fn write(&self, data: Data) -> Result<Later<()>, JsError> {
        let message = match data {
            Data::Text(text) => Message::Text(text.into()),
            Data::Bytes(bytes) => Message::Binary(bytes.into()),
        };
        let length = message.len();
        if length > LIMIT {
            return Err(too_long(length));
        }
        let queued = self.pending.get() + length;
        if queued > PENDING_WRITES {
            return Err(exceeded(format!(
                "WebSocket writes waiting to be sent exceeded the {PENDING_WRITES} byte limit"
            )));
        }
        self.pending.set(queued);
        struct Pending(Rc<Cell<usize>>, usize);
        impl Drop for Pending {
            fn drop(&mut self) {
                self.0.set(self.0.get() - self.1);
            }
        }
        let pending = Pending(self.pending.clone(), length);
        let (send, receive) = oneshot::channel();
        let sent = enqueue(&self.commands, Command::Write(message, send), receive);
        Ok(Later::new(async move {
            let _pending = pending;
            sent.await
        }))
    }

    /// The next message: a string for text, a Uint8Array for bytes; `null`
    /// once the connection closed cleanly and every message was read.
    pub(super) fn read(&self) -> Result<Later<Option<Data>>, JsError> {
        if self.reading.replace(true) {
            return Err(busy());
        }
        struct Reading(Rc<Cell<bool>>);
        impl Drop for Reading {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let reading = Reading(self.reading.clone());
        let (send, receive) = oneshot::channel();
        let message = enqueue(&self.commands, Command::Read(send), receive);
        Ok(Later::new(async move {
            let _reading = reading;
            Ok::<_, JsError>(message.await?.map(|message| match message {
                Message::Text(text) => Data::Text(text.as_str().to_owned()),
                Message::Binary(bytes) => Data::Bytes(bytes.to_vec()),
                _ => unreachable!("the driver returns data messages only"),
            }))
        }))
    }

    /// Sends a close frame with `frame`'s code and reason and waits for the
    /// peer's reply.
    pub(super) fn close(&self, frame: CloseStatus) -> Later<()> {
        let (send, receive) = oneshot::channel();
        Later::new(enqueue(
            &self.commands,
            Command::Close(frame, send),
            receive,
        ))
    }

    /// The subprotocol the server chose (empty: none).
    pub(super) fn protocol(&self) -> &str {
        &self.protocol
    }

    /// How the connection closed, once it did.
    pub(super) fn status(&self) -> Option<CloseStatus> {
        self.status.borrow().clone()
    }
}

/// Queues `command` now (a full queue fails the call's promise) and waits
/// for its reply.
fn enqueue<T: 'static>(
    commands: &mpsc::Sender<Command>,
    command: Command,
    reply: oneshot::Receiver<Result<T, JsError>>,
) -> impl Future<Output = Result<T, JsError>> + 'static {
    let queued = commands.try_send(command).map_err(|error| match error {
        mpsc::error::TrySendError::Full(_) => exceeded(
            "WebSocket command queue is full; wait for an outstanding operation".to_owned(),
        ),
        mpsc::error::TrySendError::Closed(_) => closed("WebSocket connection is closed"),
    });
    async move {
        queued?;
        reply
            .await
            .map_err(|_| closed("WebSocket connection is closed"))?
    }
}

/// A failure of the socket or the protocol, `context` first in its
/// message: the OS's code for an I/O error (`ERR_SOCKET_CLOSED` for one
/// without), `ERR_SOCKET_CLOSED` for a closed connection, `EMSGSIZE` for a message past the limit, `EPROTO`
/// (and the HTTP `status` of a refused handshake) for the rest.
fn failure(context: &str, error: tokio_tungstenite::tungstenite::Error) -> JsError {
    use tokio_tungstenite::tungstenite::Error as E;
    let message = format!("{context}: {error}");
    match error {
        E::Io(ref io) => match io_code(io) {
            Some(code) => JsError::Error(message).with_code(code),
            None => closed(message),
        },
        E::ConnectionClosed | E::AlreadyClosed => closed(message),
        E::Capacity(_) => JsError::Error(message).with_code("EMSGSIZE"),
        E::WriteBufferFull(_) => exceeded(message),
        E::Http(ref response) => JsError::Error(message)
            .with_code("EPROTO")
            .with("status", response.status().as_u16()),
        _ => JsError::Error(message).with_code("EPROTO"),
    }
}

type Socket = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<SharedStream<tokio::net::TcpStream>>,
>;

/// Resolves, connects and shakes hands within [`TIMEOUT`].
async fn open(
    url: url::Url,
    host: String,
    port: u16,
    headers: Vec<(HeaderName, HeaderValue)>,
    protocols: Vec<String>,
    held: Held,
) -> Result<WebSocketConnection, JsError> {
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|error| failure("WebSocket handshake failed", error))?;
    request.headers_mut().extend(headers);
    if !protocols.is_empty() {
        let value = HeaderValue::from_str(&protocols.join(", "))
            .map_err(|e| JsError::Type(e.to_string()))?;
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", value);
    }
    request
        .headers_mut()
        .entry("User-Agent")
        .or_insert(HeaderValue::from_static(concat!(
            "nsh/",
            env!("CARGO_PKG_VERSION")
        )));
    let config = WebSocketConfig::default()
        .max_message_size(Some(LIMIT))
        .max_frame_size(Some(LIMIT));
    let operation = format!("WebSocket host {host}:{port}");
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    let addresses =
        tokio::time::timeout_at(deadline, tokio::net::lookup_host((host.as_str(), port)))
            .await
            .map_err(|_| {
                timed_out(&format!(
                    "WebSocket connection failed: resolving {operation}"
                ))
            })?
            // A failed lookup names no OS error: Node calls it ENOTFOUND.
            .map_err(|error| {
                JsError::Error(format!(
                    "WebSocket connection failed: resolving {operation} failed: {error}"
                ))
                .with_code("ENOTFOUND")
            })?;
    let mut connected = None;
    let mut last_error = None;
    for address in addresses {
        match tokio::time::timeout_at(deadline, tokio::net::TcpStream::connect(address)).await {
            Ok(Ok(stream)) => {
                connected = Some(stream);
                break;
            }
            Ok(Err(error)) => last_error = Some(error),
            Err(_) => {
                return Err(timed_out(&format!(
                    "WebSocket connection failed: connecting to {operation}"
                )));
            }
        }
    }
    let stream = connected.ok_or_else(|| {
        let message = format!(
            "WebSocket connection failed: connecting to {operation} failed: {}",
            last_error
                .as_ref()
                .map(|error| error.to_string())
                .unwrap_or_else(|| "host resolved to no addresses".into())
        );
        let code = last_error.as_ref().and_then(io_code).unwrap_or("ENOTFOUND");
        JsError::Error(message).with_code(code)
    })?;
    let connector = if url.scheme() == "wss" {
        Some(tokio_tungstenite::Connector::Rustls(
            Arc::new(tls_config()?),
        ))
    } else {
        None
    };
    let share = ReadShare::new(READ_SHARE);
    let (socket, response) = tokio::time::timeout_at(
        deadline,
        share.run(tokio_tungstenite::client_async_tls_with_config(
            request,
            share.stream(stream),
            Some(config),
            connector,
        )),
    )
    .await
    .map_err(|_| timed_out("WebSocket handshake"))?
    .map_err(|error| failure("WebSocket handshake failed", error))?;
    let protocol = response
        .headers()
        .get("Sec-WebSocket-Protocol")
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    check_protocol(&protocol, &protocols)?;
    let (commands, receiver) = mpsc::channel(UNREAD);
    let status = Rc::<RefCell<Option<CloseStatus>>>::default();
    let driver = spawn(share.run(drive(socket, receiver, held, status.clone())));
    Ok(WebSocketConnection {
        commands,
        reading: Rc::default(),
        pending: Rc::default(),
        status,
        protocol,
        _driver: driver,
    })
}

/// Respect the embedding host's provider; otherwise ring is local to this
/// connection. Selecting a fallback must not configure the host's other TLS clients.
fn tls_config() -> Result<rustls::ClientConfig, JsError> {
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::ring::default_provider()));
    let failed = |error: rustls::Error| {
        JsError::Error(format!("WebSocket TLS configuration failed: {error}"))
    };
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(failed)?;
    // The system trust store: roots the OS (or an administrator) trusts,
    // such as a corporate proxy's, verify without NSH bundling them. On
    // Android the app's network security config decides which roots those are
    // (by default not the installed ones), and the host initializes the
    // verifier over JNI first.
    let builder = builder
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(
            rustls_platform_verifier::Verifier::new(provider).map_err(failed)?,
        ));
    Ok(builder.with_no_client_auth())
}

/// What a close frame says: its code and reason, 1005 for a frame
/// without a code.
fn received(frame: Option<CloseFrame>) -> CloseStatus {
    frame.map_or(
        CloseStatus {
            code: NO_STATUS,
            reason: String::new(),
        },
        |frame| CloseStatus {
            code: frame.code.into(),
            reason: frame.reason.as_str().to_owned(),
        },
    )
}

/// The close handshake the app starts: its close frame, then the peer's
/// reply, which tells how the connection closed (1006 when the peer ended
/// it without one). What arrives before the reply is dropped: the app
/// reads no more.
async fn handshake(socket: &mut Socket, frame: CloseStatus) -> Result<CloseStatus, JsError> {
    let frame = CloseFrame {
        code: frame.code.into(),
        reason: frame.reason.into(),
    };
    socket
        .close(Some(frame))
        .await
        .map_err(|error| failure("WebSocket close failed", error))?;
    let mut taken = 0;
    loop {
        match socket.next().await {
            Some(Ok(Message::Close(frame))) => return Ok(received(frame)),
            Some(Ok(_)) => taken += 1,
            Some(Err(_)) | None => return Ok(CloseStatus::abnormal()),
        }
        if taken % FRAMES_PER_TURN == 0 {
            tokio::task::yield_now().await;
        }
    }
}

/// What the socket did ([`advance`]).
enum Progress {
    /// A frame arrived; none when the connection ended.
    Frame(Option<Result<Message, tokio_tungstenite::tungstenite::Error>>),
    /// The pong was sent, or could not be.
    Pong(Result<(), JsError>),
}

/// Takes the socket's next step: the pong it owes, by `pong`, before the
/// next frame. A peer that does not take its pongs is not read either, or
/// they would pile up. Dropping it loses nothing.
async fn advance(socket: &mut Socket, pong: Option<Instant>) -> Progress {
    match pong {
        Some(until) => Progress::Pong(
            tokio::time::timeout_at(until, socket.flush())
                .await
                .map_err(|_| timed_out("WebSocket pong"))
                .and_then(|sent| sent.map_err(|error| failure("WebSocket pong failed", error))),
        ),
        None => Progress::Frame(socket.next().await),
    }
}

/// Runs the connection's commands and keeps what arrives until it is read.
/// While [`UNREAD`] messages or [`UNREAD_BYTES`] wait, the socket is not
/// polled: TCP holds the peer back until a read takes one. Once the
/// connection ends, the messages that came before are still read, in
/// order; then a clean close reads `null` and a failure rejects with why it
/// ended. The VM's place for the connection is given back then.
async fn drive(
    mut socket: Socket,
    mut commands: mpsc::Receiver<Command>,
    held: Held,
    status: Rc<RefCell<Option<CloseStatus>>>,
) {
    let mut messages: VecDeque<Message> = VecDeque::new();
    let mut unread = 0;
    let mut read: Option<Reply<Option<Message>>> = None;
    // When the pong owed to the peer must be sent by.
    let mut pong: Option<Instant> = None;
    let mut taken = 0;
    // How it ended, and the error reads reject with (none for a clean close).
    let (ended, error) = loop {
        if taken >= FRAMES_PER_TURN {
            taken = 0;
            tokio::task::yield_now().await;
        }
        let room = messages.len() < UNREAD && unread < UNREAD_BYTES;
        tokio::select! {
            biased;
            command = commands.recv() => match command {
                None => {
                    messages.clear();
                    break (CloseStatus::abnormal(), Some(closed("WebSocket connection is closed")));
                }
                Some(Command::Read(reply)) => match messages.pop_front() {
                    Some(message) => {
                        unread -= message.len();
                        let _ = reply.send(Ok(Some(message)));
                    }
                    None => read = Some(reply),
                },
                Some(Command::Write(message, reply)) => {
                    let result = tokio::time::timeout(TIMEOUT, socket.send(message))
                        .await
                        .map_err(|_| timed_out("WebSocket write"))
                        .and_then(|result| result.map_err(|error| failure("WebSocket write failed", error)));
                    let failure = result.as_ref().err().cloned();
                    let _ = reply.send(result);
                    if let Some(error) = failure {
                        break (CloseStatus::abnormal(), Some(error));
                    }
                }
                Some(Command::Close(frame, reply)) => {
                    // Closed by the app: what was not read goes with it.
                    messages.clear();
                    let result = tokio::time::timeout(TIMEOUT, handshake(&mut socket, frame))
                        .await
                        .map_err(|_| timed_out("WebSocket close"))
                        .and_then(|result| result);
                    let ended = result.as_ref().map_or_else(|_| CloseStatus::abnormal(), Clone::clone);
                    // Set before the reply: `closeCode` is there once
                    // `close()` resolves.
                    *status.borrow_mut() = Some(ended.clone());
                    let _ = reply.send(result.map(drop));
                    break (ended, None);
                }
            },
            progress = advance(&mut socket, pong), if room || pong.is_some() => match progress {
                Progress::Pong(Ok(())) => pong = None,
                Progress::Pong(Err(error)) => break (CloseStatus::abnormal(), Some(error)),
                Progress::Frame(Some(Ok(message @ (Message::Text(_) | Message::Binary(_))))) => {
                    taken = 0;
                    if let Some(reply) = read.take() {
                        let _ = reply.send(Ok(Some(message)));
                    } else {
                        unread += message.len();
                        messages.push_back(message);
                    }
                }
                Progress::Frame(Some(Ok(Message::Ping(_)))) => {
                    taken += 1;
                    // Sent at once, as a rule: `advance` waits for a peer that
                    // does not take it.
                    match socket.flush().now_or_never() {
                        Some(Ok(())) => {}
                        Some(Err(error)) => break (CloseStatus::abnormal(), Some(failure("WebSocket pong failed", error))),
                        None => pong = Some(Instant::now() + TIMEOUT),
                    }
                }
                Progress::Frame(Some(Ok(Message::Close(frame)))) => {
                    // Sends the reply tungstenite queued, to a peer that takes it.
                    let _ = tokio::time::timeout(TIMEOUT, socket.flush()).await;
                    break (received(frame), None);
                }
                Progress::Frame(Some(Ok(_))) => taken += 1,
                Progress::Frame(Some(Err(error))) => break (CloseStatus::abnormal(), Some(failure("WebSocket read failed", error))),
                Progress::Frame(None) => break (
                    CloseStatus::abnormal(),
                    Some(closed("WebSocket connection ended without a close handshake")),
                ),
            }
        }
    };
    *status.borrow_mut() = Some(ended);
    let next = |messages: &mut VecDeque<Message>| match messages.pop_front() {
        Some(message) => Ok(Some(message)),
        None => error.clone().map_or(Ok(None), Err),
    };
    if let Some(reply) = read {
        let _ = reply.send(next(&mut messages));
    }
    drop(socket);
    drop(held);
    while let Some(command) = commands.recv().await {
        match command {
            Command::Read(reply) => {
                let _ = reply.send(next(&mut messages));
            }
            Command::Write(_, reply) => {
                let _ = reply.send(Err(closed("WebSocket connection is closed")));
            }
            Command::Close(_, reply) => {
                messages.clear();
                let _ = reply.send(Ok(()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Access;

    #[test]
    fn tls_provider_is_scoped_to_the_connection() {
        // The default provider is a process-wide OnceLock. Exercise both its
        // empty and installed states in a fresh process, apart from other tests.
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "runtime::websocket::native::tests::tls_provider_in_fresh_process",
                "--ignored",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    #[tokio::test]
    #[ignore = "run by tls_provider_is_scoped_to_the_connection in a fresh process"]
    async fn tls_provider_in_fresh_process() {
        use rustls::crypto::CryptoProvider;
        assert!(CryptoProvider::get_default().is_none());
        for scheme in ["ws", "wss"] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let peer = std::thread::spawn(move || {
                drop(listener.accept().unwrap());
            });
            let sys = System {
                access: Arc::new(Access::all()),
                ..System::default()
            };
            let result = WebSocket::connect(format!("{scheme}://127.0.0.1:{port}"), None, sys)
                .unwrap()
                .await;
            assert!(
                matches!(result, Err(ref error) if error.message().contains("WebSocket handshake failed"))
            );
            peer.join().unwrap();
            assert!(
                CryptoProvider::get_default().is_none(),
                "{scheme} selected the host's provider"
            );
        }
        let mut host = rustls::crypto::ring::default_provider();
        host.cipher_suites.truncate(1);
        host.install_default().unwrap();
        let host = CryptoProvider::get_default().unwrap();
        let config = tls_config().unwrap();
        assert!(Arc::ptr_eq(config.crypto_provider(), host));
    }

    /// Drives a connection to `serve`, which runs on a thread of its own with
    /// the raw stream once the WebSocket is open.
    async fn connected(
        serve: impl FnOnce(std::net::TcpStream) + Send + 'static,
    ) -> (
        mpsc::Sender<Command>,
        impl Future<Output = ()>,
        std::thread::JoinHandle<()>,
    ) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let raw = stream.try_clone().unwrap();
            let _open = tokio_tungstenite::tungstenite::accept(stream).unwrap();
            serve(raw);
        });
        let share = ReadShare::new(READ_SHARE);
        let stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let (socket, _) = share
            .run(tokio_tungstenite::client_async_tls(
                format!("ws://{address}"),
                share.stream(stream),
            ))
            .await
            .unwrap();
        let (commands, receiver) = mpsc::channel(UNREAD);
        let held = slot(&System::default()).unwrap();
        let drive = drive(socket, receiver, held, Rc::default());
        (commands, share.run(drive), server)
    }

    /// The answer to a read, when it comes within `limit`.
    async fn read(
        commands: &mpsc::Sender<Command>,
        limit: Duration,
    ) -> Option<Result<Option<Message>, JsError>> {
        let (reply, answer) = oneshot::channel();
        commands.send(Command::Read(reply)).await.ok()?;
        tokio::time::timeout(limit, answer).await.ok()?.ok()
    }

    #[tokio::test]
    async fn a_peer_that_takes_no_pongs_does_not_hold_the_app() {
        use std::io::Write;
        let (stalled, wait) = oneshot::channel();
        let (answered, stay) = std::sync::mpsc::channel::<()>();
        let (commands, driver, server) = connected(move |mut peer| {
            peer.set_write_timeout(Some(Duration::from_millis(500)))
                .unwrap();
            peer.write_all(&[0x81, 2, b'h', b'i']).unwrap();
            let mut ping = vec![0x89, 125];
            ping.extend([0; 125]);
            let burst = ping.repeat(512);
            // Reads nothing: once the buffers are full of pongs the client
            // stops reading too, and holds no more of them.
            let sent = (0..4096).take_while(|_| peer.write_all(&burst).is_ok());
            assert!(sent.count() < 4096, "256 MiB of pings were taken");
            stalled.send(()).unwrap();
            // Open, and nothing read, until the app has its answer.
            let _ = stay.recv();
        })
        .await;
        let app = async {
            wait.await.unwrap();
            let message = read(&commands, Duration::from_secs(5)).await;
            drop((commands, answered));
            message
        };
        let (message, ()) = tokio::join!(app, driver);
        let message = message.expect("the pong held the app's read").unwrap();
        assert_eq!(message, Some(Message::text("hi")));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn a_flood_of_frames_lets_the_engine_run() {
        use std::io::Write;
        for frame in [[0x8a, 0], [0x89, 0]] {
            let (commands, driver, server) = connected(move |mut peer| {
                peer.set_write_timeout(Some(Duration::from_secs(1)))
                    .unwrap();
                let mut pongs = peer.try_clone().unwrap();
                std::thread::spawn(move || std::io::copy(&mut pongs, &mut std::io::sink()));
                let burst = frame.repeat(32 * 1024);
                let end = std::time::Instant::now() + Duration::from_secs(4);
                while std::time::Instant::now() < end && peer.write_all(&burst).is_ok() {}
            })
            .await;
            let start = std::time::Instant::now();
            let app = async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let ran = start.elapsed();
                // Closing waits for a close frame that never comes.
                let (reply, _closed) = oneshot::channel();
                commands
                    .send(Command::Close(CloseStatus::abnormal(), reply))
                    .await
                    .ok()
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(100)).await;
                (ran, start.elapsed())
            };
            // As the core polls tasks: without tokio's budget.
            let driver = tokio::task::unconstrained(driver);
            let (open, closing) = tokio::select! {
                times = app => times,
                () = driver => panic!("the connection ended"),
            };
            assert!(
                open < Duration::from_secs(2),
                "{frame:?}: ran after {open:?}"
            );
            assert!(
                closing < Duration::from_secs(3),
                "{frame:?}: ran after {closing:?}"
            );
            server.join().unwrap();
        }
    }

    #[tokio::test]
    async fn a_ping_is_answered_while_nothing_else_is_sent() {
        use std::io::{Read, Write};
        let (commands, driver, server) = connected(|mut peer| {
            peer.write_all(&[0x89, 2, b'h', b'i']).unwrap();
            // A masked pong of two bytes.
            let mut pong = [0; 8];
            peer.read_exact(&mut pong).unwrap();
            assert_eq!(pong[..2], [0x8a, 0x82]);
            assert_eq!([pong[6] ^ pong[2], pong[7] ^ pong[3]], *b"hi");
        })
        .await;
        let closed = async {
            // The peer goes once it has its pong.
            let ended = read(&commands, Duration::from_secs(20)).await;
            drop(commands);
            ended
        };
        let (ended, ()) = tokio::join!(closed, driver);
        assert!(ended.expect("no pong").is_err());
        server.join().unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn pieces_of_an_unfinished_message_let_the_engine_run() {
        use std::{
            io::Write,
            sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
            task::Poll,
        };
        /// More than one poll reads and the sockets buffer: a peer that sends
        /// as much meanwhile is read without an end. In bytes, not time, so
        /// that a busy machine does not look like it.
        const HELD: usize = 32 * 1024 * 1024;
        // Text without an end: its reader hears of no frame.
        for piece in [&[0x00, 0x00][..], &[0x00, 0x01, b'a']] {
            let polls = Arc::new(AtomicUsize::new(0));
            let held = Arc::new(AtomicBool::new(false));
            let (poll, holds) = (polls.clone(), held.clone());
            let (commands, driver, server) = connected(move |mut peer| {
                peer.write_all(&[0x01, 0x00]).unwrap();
                let burst = piece.repeat(16 * 1024);
                let (mut during, mut sent) = (0, 0);
                // Until the connection is dropped.
                while peer.write_all(&burst).is_ok() {
                    let now = poll.load(Relaxed);
                    sent = if now == during { sent + burst.len() } else { 0 };
                    during = now;
                    if sent > HELD {
                        holds.store(true, Relaxed);
                        break;
                    }
                }
            })
            .await;
            // As the core polls tasks: without tokio's budget.
            let mut driver = Box::pin(tokio::task::unconstrained(driver));
            let mut turns = async |count: usize| {
                for _ in 0..count {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                    std::future::poll_fn(|cx| {
                        polls.fetch_add(1, Relaxed);
                        let polled = driver.as_mut().poll(cx);
                        assert!(!held.load(Relaxed), "{piece:?}: a poll read all of it");
                        assert!(polled.is_pending(), "{piece:?}: ended");
                        Poll::Ready(())
                    })
                    .await;
                }
            };
            turns(20).await;
            // Closing waits for a close frame that never comes.
            let (reply, _closed) = oneshot::channel();
            let sent = commands.try_send(Command::Close(CloseStatus::abnormal(), reply));
            assert!(sent.is_ok());
            turns(20).await;
            drop(driver);
            server.join().unwrap();
        }
    }
}
