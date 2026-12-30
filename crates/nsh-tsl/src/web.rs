//! The host side of the web modules (`runtime/fetch.ts`, `encoding.ts`,
//! `socket.ts`): `fetch`'s requests, blobs and blob URLs, `data:` URLs,
//! form data, the encodings (`native:web`).
//!
//! `fetch`'s requests become the core's [`FetchOp`]s, which the engine
//! takes with [`App::take_network`], checks against the app's `network`
//! capability and hands to the platform's network stack, as nsh-js's
//! (`nsh_js::NetworkQueue`); what happens to them comes back through
//! [`App::fetch_event`] and [`App::fetch_refused`] to the runtime's
//! listener, which settles the promises and fills the bodies.
//!
//! The bytes of blobs Rust made (a picked file, `JsHost::new_file`) stay
//! here: the script's `Blob` holds a [`NativeBlob`], freed with it. So do
//! those of the blob URLs (`URL.createObjectURL`), which a source of
//! `<Image>` names (its bytes go with it, as on nsh-js).

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use base64::Engine as _;
use nsh_core::{
    ImageData, Prop,
    platform::{FetchEvent, FetchOp, HttpBody, HttpCache, HttpRequest},
    web_body::{self, Decoder, Encoding, Multipart},
};
use serde_json::{Value, json};
use ts_lite::{HostClass, HostError, HostModule, HostRef, Root, TsFunc};

use crate::{App, Shared};

/// The function the runtime gives what happens to a request to: its id,
/// the kind (`head`, `data`, `end`, `failed`, `refused`, `wanted`,
/// `dropped`), JSON (a head, an error) and bytes (a chunk of the body).
type FetchListener = TsFunc<(f64, String, String, Vec<u8>), ()>;

/// The web globals' part of [`Shared`].
#[derive(Default)]
pub(crate) struct Web {
    /// What `fetch` asked of its requests since the engine last took them,
    /// in order.
    net: Vec<(u32, FetchOp)>,
    listener: Option<Root<FetchListener>>,
    /// The bytes of the blobs Rust made whose [`NativeBlob`] the script has
    /// not taken yet, by handle.
    pub(crate) blobs: HashMap<u64, ImageData>,
    /// The requests whose response body the script dropped
    /// ([`FetchGuard`]).
    dropped: Rc<RefCell<Vec<u32>>>,
    /// The blob URLs (`URL.createObjectURL`).
    blob_urls: Vec<BlobUrl>,
}

/// A blob URL: the bytes it names, their type, and the key and bytes of an
/// image source of it (made once, so that every source of it is equal).
pub(crate) struct BlobUrl {
    url: String,
    data: ImageData,
    mime: String,
    image: Option<(Arc<str>, ImageData)>,
}

impl Web {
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

    /// A source of `<Image>` (or its placeholder) naming a blob URL, with
    /// its bytes: the platforms show them (as nsh-js's
    /// `resolve_image_source`).
    pub(crate) fn resolve_image_source(&mut self, prop: &mut Prop) {
        use nsh_core::ImageProp;
        let source = match prop {
            Prop::Source(Some(source)) | Prop::Image(ImageProp::Placeholder(Some(source))) => {
                source
            }
            _ => return,
        };
        if source.data.is_some() || !source.uri.starts_with("blob:") {
            return;
        }
        if let Some((uri, data)) = self.image_blob(&source.uri) {
            source.uri = uri;
            source.data = Some(data);
        }
    }

    /// A source of `<Video>` naming a blob URL, with its bytes and their
    /// type, which the platforms' players cannot ask for (as nsh-js's
    /// `resolve_video_source`).
    pub(crate) fn resolve_video_source(&self, prop: &mut Prop) {
        use nsh_core::{ImageSource, NativeProp, WebSource};
        let Prop::Native(NativeProp::Src(Some(url)) | NativeProp::Source(WebSource::Uri(url))) =
            prop
        else {
            return;
        };
        if !url.starts_with("blob:") {
            return;
        }
        let key = url.split('#').next().unwrap_or(url);
        let Some(entry) = self.blob_urls.iter().find(|e| e.url == key) else {
            return;
        };
        let source = ImageSource {
            uri: format!("{url}#nsh-type={}", entry.mime).into(),
            data: Some(entry.data.clone()),
            ..Default::default()
        };
        *prop = Prop::Source(Some(source));
    }
}

/// The bytes of a blob Rust made, held by the script's `Blob`.
struct NativeBlob(ImageData);

/// Held by a response's body: once it is collected, nobody reads the
/// response any more, and its request is cancelled.
struct FetchGuard {
    id: u32,
    dropped: Rc<RefCell<Vec<u32>>>,
}

impl Drop for FetchGuard {
    fn drop(&mut self) {
        self.dropped.borrow_mut().push(self.id);
    }
}

/// Bytes with their type, made by one call (a `data:` URL's, a form's).
struct TypedBytes {
    bytes: Vec<u8>,
    mime: String,
}

impl App {
    /// Moves what `fetch` asked of its requests since the last call to
    /// `out`, in order: the engine makes them, if the app's capabilities
    /// grant them ([`App::fetch_refused`] when not).
    pub fn take_network(&mut self, out: &mut Vec<(u32, FetchOp)>) {
        let dropped = std::mem::take(&mut *self.shared.borrow().web.dropped.borrow_mut());
        for id in dropped {
            self.fetch_message(id, "dropped", String::new(), Vec::new());
        }
        out.append(&mut self.shared.borrow_mut().web.net);
    }

    /// Whether `fetch` asked something of its requests.
    pub fn has_network(&self) -> bool {
        let shared = self.shared.borrow();
        !shared.web.net.is_empty() || !shared.web.dropped.borrow().is_empty()
    }

    /// What happened to request `id`: its promise settles, its body fills.
    pub fn fetch_event(&mut self, id: u32, event: FetchEvent) {
        let (kind, json, bytes) = match event {
            FetchEvent::BodyWanted => ("wanted", String::new(), Vec::new()),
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
            FetchEvent::Data(bytes) => ("data", String::new(), bytes),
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

    fn fetch_message(&mut self, id: u32, kind: &str, json: String, bytes: Vec<u8>) {
        let Some(listener) = self.shared.borrow_mut().web.listener.take() else {
            return;
        };
        let result = listener.call(&mut self.vm, (f64::from(id), kind.to_owned(), json, bytes));
        self.shared.borrow_mut().web.listener = Some(listener);
        if let Err(e) = result {
            crate::failed(&self.shared, e.is_interrupt(), &e.to_string());
        }
        self.run_microtasks();
    }
}

/// `start..end` of `len` bytes, clamped.
fn range(start: f64, end: f64, len: usize) -> std::ops::Range<usize> {
    let end = (end.max(0.0) as usize).min(len);
    let start = (start.max(0.0) as usize).min(end);
    start..end
}

/// The bytes a request or a blob URL takes: those of `blob` from `start` to
/// `end`, or `body` without one.
fn blob_or_bytes(
    blob: Option<HostRef<NativeBlob>>,
    start: f64,
    end: f64,
    body: Vec<u8>,
) -> ImageData {
    let Some(blob) = blob else {
        return ImageData::new(body);
    };
    let data = &blob.0;
    let r = range(start, end, data.len());
    if r == (0..data.len()) {
        return data.clone();
    }
    ImageData::new(data[r].to_vec())
}

/// Random hexadecimal digits from the system's secure source.
fn random_hex() -> Result<String, HostError> {
    let mut out = [0u8; 16];
    getrandom::fill(&mut out).map_err(|e| HostError::msg(format!("no random source: {e}")))?;
    Ok(out.iter().map(|x| format!("{x:02x}")).collect())
}

/// `url`, absolute, as the URL standard writes it.
fn parse_url(url: &str) -> Option<url::Url> {
    url::Url::parse(url).ok()
}

/// The body of a form: `entries` is JSON (`[{ name, filename, type, size
/// }]`), whose values are `values` one after the other.
fn write_form(entries: &str, values: &[u8]) -> Result<TypedBytes, HostError> {
    #[derive(serde::Deserialize)]
    struct Entry {
        name: String,
        filename: Option<String>,
        #[serde(rename = "type")]
        mime: String,
        size: usize,
    }
    let entries: Vec<Entry> =
        serde_json::from_str(entries).map_err(|e| HostError::type_error(format!("form: {e}")))?;
    let mut form = Multipart::new(&random_hex()?);
    let mut rest = values;
    for e in entries {
        let (value, after) = rest.split_at(e.size.min(rest.len()));
        rest = after;
        match e.filename {
            Some(filename) => form.file(&e.name, &filename, &e.mime, value),
            None => form.text(&e.name, &String::from_utf8_lossy(value)),
        }
    }
    let (bytes, mime) = form.finish();
    Ok(TypedBytes { bytes, mime })
}

/// The entries of form `body` (JSON `[{ name, filename, type, start, end
/// }]`); `None` when it is malformed.
fn read_form(body: &[u8], boundary: &str) -> Option<String> {
    let parts = web_body::parse_multipart(body, boundary)?;
    let parts: Vec<Value> = parts
        .iter()
        .map(|p| {
            json!({
                "name": p.name,
                "filename": p.filename,
                "type": p.mime,
                "start": p.value.start,
                "end": p.value.end,
            })
        })
        .collect();
    Some(Value::Array(parts).to_string())
}

/// The request `fetchStart` gets besides its body: JSON `{ method, url,
/// headers: [[name, value], ...], redirect, cache, credentials, streamed
/// }`.
fn request_of(json: &str, body: HttpBody) -> Result<FetchOp, HostError> {
    let v: Value =
        serde_json::from_str(json).map_err(|e| HostError::type_error(format!("fetch: {e}")))?;
    let text = |key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default();
    let body = if v.get("streamed").and_then(Value::as_bool) == Some(true) {
        HttpBody::Stream
    } else if body.is_empty() {
        HttpBody::Empty
    } else {
        body
    };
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
    let request = HttpRequest {
        method: text("method").to_owned(),
        url: text("url").to_owned(),
        headers,
        body,
        follow_redirects: text("redirect") == "follow",
        cache: HttpCache::parse(text("cache")).unwrap_or_default(),
    };
    Ok(match text("credentials") {
        "omit" => FetchOp::StartWithoutCookies(request),
        _ => FetchOp::Start(request),
    })
}

/// `native:web`.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    // (The class of blobs first: requests take them.)
    let module = blobs(HostModule::new("native:web"), shared);
    let module = requests(module, shared);
    let module = bodies(encodings(module));
    let s = shared.clone();
    // Throws what the global `WebSocket` does past the VM's limit.
    module.func("webSocketRoom", move |cx: &mut ts_lite::HostCx| {
        let bridge = s.borrow().bridge.clone();
        bridge.web_socket_room(cx)
    })
}

/// `fetch`'s requests.
fn requests(module: HostModule, shared: &Rc<RefCell<Shared>>) -> HostModule {
    // Request `id` (JSON, [`request_of`]) with body `body`, or the bytes of
    // `blob` from `start` to `end`.
    let s = shared.clone();
    let module = module.func(
        "fetchStart",
        move |id: f64,
              request: String,
              blob: Option<HostRef<NativeBlob>>,
              start: f64,
              end: f64,
              body: Vec<u8>|
              -> Result<(), HostError> {
            // (A blob's bytes are shared with it: a file's may be mapped
            // into memory, which a copy would load whole.)
            let body = match blob {
                Some(_) => HttpBody::Shared(blob_or_bytes(blob, start, end, body)),
                None => HttpBody::Bytes(body),
            };
            let op = request_of(&request, body)?;
            s.borrow_mut().web.net.push((id as u32, op));
            Ok(())
        },
    );
    // Aborts request `id`: one the engine has not taken yet is dropped.
    let s = shared.clone();
    let module = module.func("fetchCancel", move |id: f64| {
        let id = id as u32;
        let net = &mut s.borrow_mut().web.net;
        let queued = net.iter().any(|(r, op)| {
            *r == id && matches!(op, FetchOp::Start(_) | FetchOp::StartWithoutCookies(_))
        });
        net.retain(|(r, _)| *r != id);
        if !queued {
            net.push((id, FetchOp::Cancel));
        }
    });
    // Stops reading request `id`'s response, or goes on.
    let s = shared.clone();
    let module = module.func("fetchPause", move |id: f64, paused: bool| {
        let op = FetchOp::Pause(paused);
        s.borrow_mut().web.net.push((id as u32, op));
    });
    // The next chunk of request `id`'s streamed body, and its end.
    let s = shared.clone();
    let module = module.func("fetchSend", move |id: f64, chunk: Vec<u8>| {
        let op = FetchOp::Send(chunk);
        s.borrow_mut().web.net.push((id as u32, op));
    });
    let s = shared.clone();
    let module = module.func("fetchFinish", move |id: f64| {
        s.borrow_mut().web.net.push((id as u32, FetchOp::Finish));
    });
    let s = shared.clone();
    let module = module.func(
        "setFetchListener",
        move |cx: &mut ts_lite::HostCx, f: FetchListener| {
            s.borrow_mut().web.listener = Some(Root::new(cx, &f));
        },
    );
    let dropped = shared.borrow().web.dropped.clone();
    module
        .class(
            HostClass::<FetchGuard>::new("FetchGuard")
                .constructor(move |id: f64| FetchGuard {
                    id: id as u32,
                    dropped: dropped.clone(),
                })
                .method("id", |g: &mut FetchGuard| f64::from(g.id)),
        )
        // A request's URL as it is sent; throws for one it cannot have.
        .func("requestUrl", |url: String| -> Result<String, HostError> {
            let parsed = parse_url(&url)
                .ok_or_else(|| HostError::type_error(format!("Invalid URL: {url}")))?;
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err(HostError::type_error(
                    "a request URL cannot have credentials",
                ));
            }
            Ok(parsed.to_string())
        })
        .func("normalizeUrl", |url: String| {
            parse_url(&url).map(|u| u.to_string())
        })
}

/// Blobs Rust made, and blob URLs.
fn blobs(module: HostModule, shared: &Rc<RefCell<Shared>>) -> HostModule {
    let s = shared.clone();
    let module = module.class(
        HostClass::<NativeBlob>::new("NativeBlob")
            .constructor(move |handle: f64| -> Result<NativeBlob, HostError> {
                let blob = s.borrow_mut().web.blobs.remove(&(handle as u64));
                blob.map(NativeBlob)
                    .ok_or_else(|| HostError::type_error("the blob's bytes are gone"))
            })
            .method("bytes", |b: &mut NativeBlob, start: f64, end: f64| {
                b.0[range(start, end, b.0.len())].to_vec()
            }),
    );
    // A new blob URL naming `blob` from `start` to `end` (the bytes `body`
    // without one), of type `mime`.
    let s = shared.clone();
    let module = module.func(
        "createObjectUrl",
        move |blob: Option<HostRef<NativeBlob>>,
              start: f64,
              end: f64,
              body: Vec<u8>,
              mime: String|
              -> Result<String, HostError> {
            let data = blob_or_bytes(blob, start, end, body);
            let url = format!("blob:nsh://app/{}", random_hex()?);
            s.borrow_mut().web.blob_urls.push(BlobUrl {
                url: url.clone(),
                data,
                mime,
                image: None,
            });
            Ok(url)
        },
    );
    let s = shared.clone();
    module.func("revokeObjectUrl", move |url: String| {
        s.borrow_mut().web.blob_urls.retain(|e| e.url != url);
    })
}

/// `data:` URLs and form data.
fn bodies(module: HostModule) -> HostModule {
    module
        .class(
            HostClass::<TypedBytes>::new("TypedBytes")
                // A `data:` URL's, or a form's (`form`: its entries, whose
                // values are `values`).
                .constructor(
                    |url: String,
                     form: Option<String>,
                     values: Vec<u8>|
                     -> Result<TypedBytes, HostError> {
                        if let Some(form) = form {
                            return write_form(&form, &values);
                        }
                        let (bytes, mime) = web_body::data_url(&url).ok_or_else(|| {
                            HostError::type_error("Network request failed: invalid data: URL")
                        })?;
                        Ok(TypedBytes { bytes, mime })
                    },
                )
                .method("take", |t: &mut TypedBytes| std::mem::take(&mut t.bytes))
                .method("type", |t: &mut TypedBytes| t.mime.clone()),
        )
        .func("parseMultipart", |body: Vec<u8>, boundary: String| {
            read_form(&body, &boundary)
        })
        .func("headerParam", |value: String, name: String| {
            web_body::header_param(&value, &name)
        })
}

/// `TextDecoder`, UTF-8 and base64.
fn encodings(module: HostModule) -> HostModule {
    module
        .class(
            HostClass::<Decoder>::new("Decoder")
                .constructor(
                    |label: String, fatal: bool, ignore_bom: bool| -> Result<Decoder, HostError> {
                        let encoding = Encoding::from_label(&label).ok_or_else(|| {
                            HostError::range_error(format!(
                                "The encoding \"{label}\" is not supported"
                            ))
                        })?;
                        Ok(Decoder::new(encoding, fatal, ignore_bom))
                    },
                )
                .method("encoding", |d: &mut Decoder| d.encoding.name().to_owned())
                .method(
                    "decode",
                    |d: &mut Decoder, bytes: Vec<u8>, stream: bool| -> Result<String, HostError> {
                        d.decode(&bytes, stream)
                            .map_err(|_| HostError::type_error("The encoded data was not valid"))
                    },
                ),
        )
        // UTF-8 without a BOM, bad sequences replaced (`text()`).
        .func("decodeUtf8", |b: Vec<u8>| {
            let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&b);
            String::from_utf8_lossy(b).into_owned()
        })
        .func("encodeUtf8", |text: String| text.into_bytes())
        // As much of `text` in whole characters as `max` bytes have room for.
        .func("encodeUtf8Into", |text: String, max: f64| {
            let end = text.floor_char_boundary(max.max(0.0) as usize);
            text.as_bytes()[..end].to_vec()
        })
        .func("decodeBase64", |text: String| -> Option<String> {
            let bytes = web_body::forgiving_base64(text.as_bytes())?;
            Some(bytes.into_iter().map(char::from).collect())
        })
        .func("encodeBase64", |text: String| -> Option<String> {
            let bytes: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(c).ok()).collect();
            bytes.map(|b| base64::engine::general_purpose::STANDARD.encode(b))
        })
}

#[cfg(test)]
mod tests {
    #[test]
    fn forms_are_read_as_written() {
        let entries = r#"[{"name":"a","filename":null,"type":"","size":2},{"name":"f","filename":"x.bin","type":"","size":3}]"#;
        let form = super::write_form(entries, b"hi\0\x01\x02").unwrap();
        let boundary = nsh_core::web_body::header_param(&form.mime, "boundary").unwrap();
        let json = super::read_form(&form.bytes, &boundary).unwrap();
        let parts: serde_json::Value = serde_json::from_str(&json).unwrap();
        let value = |i: usize| {
            let at = |key| parts[i][key].as_u64().unwrap() as usize;
            &form.bytes[at("start")..at("end")]
        };
        assert_eq!(value(0), b"hi");
        assert_eq!(value(1), b"\0\x01\x02");
        assert_eq!(parts[1]["filename"], "x.bin");
        assert_eq!(parts[1]["type"], "application/octet-stream");
    }
}
