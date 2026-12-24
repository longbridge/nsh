//! The host side of the web globals (`runtime/globals.ts`, which reaches
//! it through `runtime/web.ts`): `fetch`, blobs and blob URLs, `data:`
//! URLs, UTF-8 and `crypto.randomUUID`.
//!
//! `fetch`'s requests become the core's [`FetchOp`]s, which the engine
//! takes with [`App::take_network`], checks against the app's `network`
//! capability and hands to the platform's network stack, as nsh-js's
//! (`nsh_js::NetworkQueue`); what happens to them comes back through
//! [`App::fetch_event`] and [`App::fetch_refused`] to the runtime's
//! listener, which settles the promises and fills the bodies.
//!
//! Bytes cross as arrays of numbers. The bytes of blobs Rust made (a
//! picked file, `JsHost::new_file`) stay here ([`HandleTable::blobs`]),
//! and so do those of the blob URLs (`URL.createObjectURL`), which a
//! source of `<Image>` names (its bytes go with it, as on nsh-js).
//!
//! Temporary (docs/nsh-integration.md): ts-lite has no finalizers, so
//! blobs Rust made are kept until the app ends; bodies are read whole (no
//! `ReadableStream`, so no back pressure: the request is never paused).

use std::{cell::RefCell, rc::Rc, sync::Arc};

use nsh_core::{
    ImageData, Prop,
    platform::{FetchEvent, FetchOp, HttpBody, HttpCache, HttpRequest},
};
use serde_json::{Value, json};
use ts_lite::{HostError, HostModule, Root, TsFunc};

use crate::{App, Shared, json_host::HandleTable};

/// The function the runtime gives what happens to a request to: its id,
/// the kind (`head`, `data`, `end`, `failed`, `refused`), JSON (a head, an
/// error) and bytes (a chunk of the body).
type FetchListener = TsFunc<(f64, String, String, Vec<f64>), ()>;

/// The web globals' part of [`Shared`].
#[derive(Default)]
pub(crate) struct Web {
    /// What `fetch` asked of its requests since the engine last took them,
    /// in order.
    net: Vec<(u32, FetchOp)>,
    listener: Option<Root<FetchListener>>,
}

/// A blob URL: the bytes it names, their type, and the key and bytes of an
/// image source of it (made once, so that every source of it is equal).
pub(crate) struct BlobUrl {
    url: String,
    data: ImageData,
    mime: String,
    image: Option<(Arc<str>, ImageData)>,
}

impl HandleTable {
    /// Keeps the bytes of a blob Rust made: its handle.
    pub(crate) fn add_blob(&mut self, data: ImageData) -> u64 {
        let id = self.next();
        self.blobs.insert(id, data);
        id
    }

    /// The key and bytes of the image blob URL `url` names (`None` for any
    /// other URL, or one no blob has).
    pub(crate) fn image_blob(&mut self, url: &str) -> Option<(Arc<str>, ImageData)> {
        if !url.starts_with("blob:") {
            return None;
        }
        let key = url.split('#').next().unwrap_or(url);
        let entry = self.blob_urls.iter_mut().find(|e| e.url == key)?;
        let (uri, data) = entry.image.get_or_insert_with(|| {
            let made = nsh_core::ImageSource::default().with_bytes(&entry.mime, entry.data.clone());
            (made.uri, entry.data.clone())
        });
        Some((uri.clone(), data.clone()))
    }
}

/// A source of `<Image>` (or its placeholder) naming a blob URL, with its
/// bytes: the platforms show them (as nsh-js's `resolve_image_source`).
pub(crate) fn resolve_image_source(handles: &RefCell<HandleTable>, prop: &mut Prop) {
    use nsh_core::ImageProp;
    let source = match prop {
        Prop::Source(Some(source)) | Prop::Image(ImageProp::Placeholder(Some(source))) => source,
        _ => return,
    };
    if source.data.is_some() || !source.uri.starts_with("blob:") {
        return;
    }
    if let Some((uri, data)) = handles.borrow_mut().image_blob(&source.uri) {
        source.uri = uri;
        source.data = Some(data);
    }
}

impl App {
    /// Moves what `fetch` asked of its requests since the last call to
    /// `out`, in order: the engine makes them, if the app's capabilities
    /// grant them ([`App::fetch_refused`] when not).
    pub fn take_network(&mut self, out: &mut Vec<(u32, FetchOp)>) {
        out.append(&mut self.shared.borrow_mut().web.net);
    }

    /// Whether `fetch` asked something of its requests.
    pub fn has_network(&self) -> bool {
        !self.shared.borrow().web.net.is_empty()
    }

    /// What happened to request `id`: its promise settles, its body fills.
    pub fn fetch_event(&mut self, id: u32, event: FetchEvent) {
        let (kind, json, bytes) = match event {
            // Request bodies are sent whole.
            FetchEvent::BodyWanted => return,
            FetchEvent::Head(head) => {
                let headers: Vec<Value> = head
                    .headers
                    .iter()
                    .map(|(k, v)| json!([k.to_ascii_lowercase(), v]))
                    .collect();
                let head = json!({
                    "status": head.status,
                    "statusText": head.status_text,
                    "url": head.url,
                    "redirected": head.redirected,
                    "headers": headers,
                });
                ("head", head.to_string(), Vec::new())
            }
            FetchEvent::Data(bytes) => ("data", String::new(), numbers(&bytes)),
            FetchEvent::End => ("end", String::new(), Vec::new()),
            FetchEvent::Failed(message) => ("failed", message, Vec::new()),
        };
        self.fetch_message(id, kind, json, bytes);
    }

    /// Request `id` is not granted by the app's capabilities (`message`
    /// says why; `url` is the request's or a redirect's): it fails with a
    /// `TypeError` whose `code` is `ERR_ACCESS_DENIED`, as on nsh-js.
    pub fn fetch_refused(&mut self, id: u32, message: &str, url: &str) {
        let json = json!({ "message": message, "url": url }).to_string();
        self.fetch_message(id, "refused", json, Vec::new());
    }

    fn fetch_message(&mut self, id: u32, kind: &str, json: String, bytes: Vec<f64>) {
        let Some(listener) = self.shared.borrow_mut().web.listener.take() else {
            return;
        };
        let result = listener.call(&mut self.vm, (f64::from(id), kind.to_owned(), json, bytes));
        self.shared.borrow_mut().web.listener = Some(listener);
        if let Err(e) = result {
            log::error!(target: "js", "uncaught: {e}");
        }
        if let Err(e) = self.vm.run_microtasks() {
            log::error!(target: "js", "uncaught: {e}");
        }
    }
}

/// Bytes as the runtime takes them.
fn numbers(bytes: &[u8]) -> Vec<f64> {
    bytes.iter().map(|b| f64::from(*b)).collect()
}

/// Numbers from the runtime as bytes.
fn bytes(numbers: &[f64]) -> Vec<u8> {
    numbers.iter().map(|n| *n as u8).collect()
}

/// `start..end` of `len` bytes, clamped.
fn range(start: f64, end: f64, len: usize) -> std::ops::Range<usize> {
    let end = (end.max(0.0) as usize).min(len);
    let start = (start.max(0.0) as usize).min(end);
    start..end
}

/// The bytes a request or a blob URL takes: those of blob `handle` (from
/// `start` to `end`), or `body` for handle 0.
fn blob_or_bytes(
    handles: &RefCell<HandleTable>,
    handle: f64,
    start: f64,
    end: f64,
    body: &[f64],
) -> Result<ImageData, HostError> {
    if handle <= 0.0 {
        return Ok(ImageData::new(bytes(body)));
    }
    let handles = handles.borrow();
    let data = handles
        .blobs
        .get(&(handle as u64))
        .ok_or_else(|| HostError::type_error("the blob's bytes are gone"))?;
    let r = range(start, end, data.len());
    if r == (0..data.len()) {
        return Ok(data.clone());
    }
    Ok(ImageData::new(data[r].to_vec()))
}

/// Random bytes from the system's secure source.
fn random<const N: usize>() -> Result<[u8; N], HostError> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|e| HostError::msg(format!("no random source: {e}")))?;
    Ok(out)
}

/// A version 4 UUID from the system's secure source (`crypto.randomUUID`,
/// as nsh-js's).
fn random_uuid() -> Result<String, HostError> {
    let mut b = random::<16>()?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

/// The request `fetchStart` gets besides its body: JSON `{ method, url,
/// headers: [[name, value], ...], redirect, cache }`.
fn request_of(json: &str, body: HttpBody) -> Result<HttpRequest, HostError> {
    let v: Value =
        serde_json::from_str(json).map_err(|e| HostError::type_error(format!("fetch: {e}")))?;
    let text = |key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default();
    let headers = v
        .get("headers")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|pair| {
                    let pair = pair.as_array()?;
                    Some((
                        pair.first()?.as_str()?.to_owned(),
                        pair.get(1)?.as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(HttpRequest {
        method: text("method").to_owned(),
        url: text("url").to_owned(),
        headers,
        body,
        follow_redirects: text("redirect") == "follow",
        cache: HttpCache::parse(text("cache")).unwrap_or_default(),
    })
}

/// `native:web`: what `runtime/web.ts` hands the web globals.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let module = HostModule::new("native:web");
    // Request `id` (JSON, `RequestJson`) with body `body`, or the bytes of
    // blob `blob` from `start` to `end` (a picked file's).
    let s = shared.clone();
    let module = module.func(
        "fetchStart",
        move |id: f64,
              request: String,
              body: Vec<f64>,
              blob: f64,
              start: f64,
              end: f64|
              -> Result<(), HostError> {
            let handles = s.borrow().handles.clone();
            let data = blob_or_bytes(&handles, blob, start, end, &body)?;
            let body = if data.is_empty() {
                HttpBody::Empty
            } else {
                HttpBody::Bytes(data.to_vec())
            };
            let request = request_of(&request, body)?;
            s.borrow_mut()
                .web
                .net
                .push((id as u32, FetchOp::Start(request)));
            Ok(())
        },
    );
    // Aborts request `id`: one the engine has not taken yet is dropped.
    let s = shared.clone();
    let module = module.func("fetchCancel", move |id: f64| {
        let id = id as u32;
        let net = &mut s.borrow_mut().web.net;
        let queued = net
            .iter()
            .any(|(r, op)| *r == id && matches!(op, FetchOp::Start(_)));
        if queued {
            net.retain(|(r, _)| *r != id);
        } else {
            net.push((id, FetchOp::Cancel));
        }
    });
    let s = shared.clone();
    let module = module.func(
        "setFetchListener",
        move |cx: &mut ts_lite::HostCx, f: FetchListener| {
            s.borrow_mut().web.listener = Some(Root::new(cx, &f));
        },
    );
    // The bytes of blob `handle` from `start` to `end`.
    let s = shared.clone();
    let module = module.func(
        "blobBytes",
        move |handle: f64, start: f64, end: f64| -> Result<Vec<f64>, HostError> {
            let handles = s.borrow().handles.clone();
            let data = blob_or_bytes(&handles, handle, start, end, &[])?;
            Ok(numbers(&data))
        },
    );
    // A new blob URL naming blob `handle` (from `start` to `end`), or the
    // bytes `body` for handle 0, of type `mime`.
    let s = shared.clone();
    let module = module.func(
        "createObjectUrl",
        move |handle: f64,
              start: f64,
              end: f64,
              body: Vec<f64>,
              mime: String|
              -> Result<String, HostError> {
            let handles = s.borrow().handles.clone();
            let data = blob_or_bytes(&handles, handle, start, end, &body)?;
            let hex: String = random::<16>()?.iter().map(|x| format!("{x:02x}")).collect();
            let url = format!("blob:nsh://app/{hex}");
            handles.borrow_mut().blob_urls.push(BlobUrl {
                url: url.clone(),
                data,
                mime,
                image: None,
            });
            Ok(url)
        },
    );
    let s = shared.clone();
    let module = module.func("revokeObjectUrl", move |url: String| {
        let key = url.split('#').next().unwrap_or(&url).to_owned();
        let handles = s.borrow().handles.clone();
        handles.borrow_mut().blob_urls.retain(|e| e.url != key);
    });
    // The bytes and type of `data:` URL `url` (JSON `{ type, bytes }`),
    // `""` when it is not a valid one.
    let module = module.func("dataUrl", move |url: String| -> String {
        match data_url(&url) {
            Some((bytes, mime)) => json!({ "type": mime, "bytes": bytes }).to_string(),
            None => String::new(),
        }
    });
    // UTF-8 without a BOM, bad sequences replaced (`text()`).
    let module = module.func("decodeUtf8", move |b: Vec<f64>| -> String {
        let b = bytes(&b);
        let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&b);
        String::from_utf8_lossy(b).into_owned()
    });
    let module = module.func("encodeUtf8", move |text: String| -> Vec<f64> {
        numbers(text.as_bytes())
    });
    module.func("randomUuid", random_uuid)
}

/// The `data:` URL `url`'s bytes and type (`None`: not a valid one), as
/// nsh-js's `fetch` reads one.
fn data_url(url: &str) -> Option<(Vec<u8>, String)> {
    let rest = url.strip_prefix("data:")?;
    let rest = rest.split('#').next().unwrap_or(rest);
    let (meta, data) = rest.split_once(',')?;
    let mut mime = meta.trim().to_owned();
    let bytes = percent_decode(data.as_bytes());
    let base64 = mime
        .to_ascii_lowercase()
        .trim_end()
        .strip_suffix("base64")
        .is_some_and(|m| m.trim_end().ends_with(';'));
    let bytes = if base64 {
        let cut = mime
            .to_ascii_lowercase()
            .rfind("base64")
            .unwrap_or(mime.len());
        mime.truncate(cut);
        mime = mime.trim_end().trim_end_matches(';').trim_end().to_owned();
        forgiving_base64(&bytes)?
    } else {
        bytes
    };
    if mime.starts_with(';') {
        mime = format!("text/plain{mime}");
    }
    if mime.is_empty() || !mime.contains('/') {
        mime = "text/plain;charset=US-ASCII".to_owned();
    }
    Some((bytes, mime))
}

/// `%XX` escapes decoded (others kept as they are).
fn percent_decode(input: &[u8]) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%'
            && let (Some(h), Some(l)) = (
                input.get(i + 1).copied().and_then(hex),
                input.get(i + 2).copied().and_then(hex),
            )
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

/// The infra standard's forgiving-base64 decode.
fn forgiving_base64(input: &[u8]) -> Option<Vec<u8>> {
    let mut data: Vec<u8> = input
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if data.len().is_multiple_of(4) {
        if data.ends_with(b"==") {
            data.truncate(data.len() - 2);
        } else if data.ends_with(b"=") {
            data.truncate(data.len() - 1);
        }
    }
    if data.len() % 4 == 1 {
        return None;
    }
    let value = |b: u8| -> Option<u32> {
        Some(match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(data.len() * 3 / 4);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for b in data {
        buffer = (buffer << 6) | value(b)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn data_urls() {
        let (b, m) = super::data_url("data:text/plain;base64,aGk=").unwrap();
        assert_eq!((b.as_slice(), m.as_str()), (&b"hi"[..], "text/plain"));
        let (b, m) = super::data_url("data:,a%20b").unwrap();
        assert_eq!(
            (b.as_slice(), m.as_str()),
            (&b"a b"[..], "text/plain;charset=US-ASCII")
        );
        assert!(super::data_url("data:;base64,a").is_none());
    }

    #[test]
    fn uuids_are_version_4() {
        let u = super::random_uuid().unwrap();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert!(matches!(&u[19..20], "8" | "9" | "a" | "b"), "{u}");
        assert_ne!(u, super::random_uuid().unwrap());
    }
}
