//! `Blob`, `File` (File API), `FormData` (XHR Standard) and blob URLs
//! (`URL.createObjectURL`). A blob's bytes are shared: `slice` makes a view
//! of the same bytes. `FormData` is also encoded as and parsed from
//! `multipart/form-data` here (for `fetch` bodies).

use std::{
    hash::{BuildHasher, Hasher},
    sync::{Arc, OnceLock},
};

use nsh_core::{
    pieces::Pieces,
    web_body::{self, Multipart},
};

use super::{
    Class, Key, Object, Spec, data, instance,
    iterator::{self, Part},
    js::{self, Ctx, R, Raw, V, native, trace},
    role,
};

/// A blob's bytes and type. The bytes are atomically counted so that an
/// `<Image>` showing a `blob:` URL hands them to the platform without a
/// copy ([`Blob::image_data`]), and a `File` Rust made (a picked photo)
/// holds the bytes Rust has.
///
/// One with parts of a large file (`crate::web::file_bytes`) reads them from
/// the file when they are used.
#[derive(Clone)]
pub(crate) struct Blob {
    content: Content,
    pub(crate) mime: String,
}

#[derive(Clone)]
enum Content {
    /// The bytes `start..end` of what it shares.
    Memory {
        bytes: nsh_core::ImageData,
        start: usize,
        end: usize,
    },
    Pieces(Pieces),
}

trace!(Blob {});

impl Object for Blob {
    fn blob(&mut self) -> Option<&mut Blob> {
        Some(self)
    }
}

impl Blob {
    pub(crate) fn new(bytes: Vec<u8>, mime: String) -> Blob {
        Blob::shared(nsh_core::ImageData::new(bytes), mime)
    }

    /// A blob of the bytes `bytes` holds, shared (not copied).
    pub(crate) fn shared(bytes: nsh_core::ImageData, mime: String) -> Blob {
        let end = bytes.len();
        let content = Content::Memory {
            bytes,
            start: 0,
            end,
        };
        Blob { content, mime }
    }

    pub(crate) fn of_pieces(pieces: Pieces, mime: String) -> Blob {
        let content = Content::Pieces(pieces);
        Blob { content, mime }
    }

    /// Its bytes, or where they are when they are not all in memory.
    pub(crate) fn bytes(&self) -> Result<&[u8], &Pieces> {
        match &self.content {
            Content::Memory { bytes, start, end } => Ok(&bytes[*start..*end]),
            Content::Pieces(pieces) => Err(pieces),
        }
    }

    /// A copy of its bytes, read on this thread when they are not in memory.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn read(&self, cx: Ctx) -> R<Vec<u8>> {
        match self.bytes() {
            Ok(bytes) => Ok(bytes.to_vec()),
            Err(pieces) => super::file_bytes::read_pieces(cx, pieces),
        }
    }

    pub(crate) fn len(&self) -> usize {
        match &self.content {
            Content::Memory { start, end, .. } => end - start,
            Content::Pieces(pieces) => pieces.len() as usize,
        }
    }

    /// The blob's bytes for an image source or a request body: shared with
    /// the blob, not copied, so revoking its URL or collecting it leaves them
    /// whole.
    pub(crate) fn image_data(&self) -> nsh_core::ImageData {
        match &self.content {
            Content::Memory { bytes, start, end } => {
                if *start == 0 && *end == bytes.len() {
                    return bytes.clone();
                }
                nsh_core::ImageData::new(BlobBytes(bytes.clone(), *start..*end))
            }
            Content::Pieces(pieces) => {
                nsh_core::ImageData::new(ReadWhenUsed(pieces.clone(), OnceLock::new()))
            }
        }
    }

    /// `slice(start, end)` with relative (negative) positions.
    fn slice(&self, start: Option<f64>, end: Option<f64>, mime: String) -> Blob {
        let len = self.len() as f64;
        let clamp = |x: Option<f64>, default: f64| {
            let x = x.unwrap_or(default);
            let x = if x.is_nan() { 0.0 } else { x.trunc() };
            if x < 0.0 {
                (len + x).max(0.0)
            } else {
                x.min(len)
            }
        };
        let (s, e) = (clamp(start, 0.0), clamp(end, len));
        let (s, e) = (s as usize, (e as usize).max(s as usize));
        let content = match &self.content {
            Content::Memory { bytes, start, .. } => Content::Memory {
                bytes: bytes.clone(),
                start: start + s,
                end: start + e,
            },
            Content::Pieces(pieces) => Content::Pieces(pieces.slice(s as u64..e as u64)),
        };
        Blob { content, mime }
    }
}

/// A part of a blob's bytes, held by an image source.
struct BlobBytes(nsh_core::ImageData, std::ops::Range<usize>);

impl AsRef<[u8]> for BlobBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0[self.1.clone()]
    }
}

/// Pieces an image source or a video holds, read into memory by the thread
/// that first uses them. None when they cannot be read: it fails to load.
struct ReadWhenUsed(Pieces, OnceLock<Vec<u8>>);

impl AsRef<[u8]> for ReadWhenUsed {
    fn as_ref(&self) -> &[u8] {
        self.1.get_or_init(|| {
            let mut bytes = Vec::new();
            match std::io::Read::read_to_end(&mut self.0.reader(), &mut bytes) {
                Ok(_) => bytes,
                Err(e) => {
                    log::error!(target: "js", "cannot read a blob: {e}");
                    Vec::new()
                }
            }
        })
    }
}

/// A file: a blob with a name.
pub(crate) struct File {
    pub(crate) blob: Blob,
    pub(crate) name: String,
    last_modified: f64,
}

trace!(File {});

impl Object for File {
    fn blob(&mut self) -> Option<&mut Blob> {
        Some(&mut self.blob)
    }
}

/// The blob part of `v` (a `Blob` or a `File`).
pub(crate) fn blob_of(cx: Ctx, v: Raw) -> R<Option<Blob>> {
    if !is_blob(cx, v) {
        return Ok(None);
    }
    Ok(Some(role(cx, v, "Blob", |o| o.blob())?.clone()))
}

/// Whether `v` is a `Blob` (or a `File`).
pub(crate) fn is_blob(cx: Ctx, v: Raw) -> bool {
    super::is::<Blob>(cx, v) || super::is::<File>(cx, v)
}

/// A type as `Blob` keeps it: lower case, empty unless printable ASCII.
fn normalize_type(t: &str) -> String {
    if t.bytes().all(|b| (0x20..=0x7E).contains(&b)) {
        t.to_ascii_lowercase()
    } else {
        String::new()
    }
}

/// Bytes put together from several places: one run of memory, unless parts
/// of large files are among them.
#[derive(Default)]
struct Joined {
    /// What came before `rest`.
    parts: Vec<Pieces>,
    rest: Vec<u8>,
}

impl Joined {
    fn push(&mut self, pieces: Pieces) {
        self.flush();
        self.parts.push(pieces);
    }

    fn flush(&mut self) {
        if !self.rest.is_empty() {
            let rest = nsh_core::ImageData::new(std::mem::take(&mut self.rest));
            self.parts.push(Pieces::memory(rest));
        }
    }

    /// All of them, in memory when no part of a file is among them.
    fn finish(mut self) -> Result<Vec<u8>, Pieces> {
        if self.parts.is_empty() {
            return Ok(self.rest);
        }
        self.flush();
        Err(Pieces::joined(self.parts))
    }

    fn blob(self, mime: String) -> Blob {
        match self.finish() {
            Ok(bytes) => Blob::new(bytes, mime),
            Err(pieces) => Blob::of_pieces(pieces, mime),
        }
    }
}

/// The bytes of a `BlobPart` sequence (`endings: "native"` turns line
/// breaks into `\n`, the native one here), as a blob of type `mime`.
fn blob_parts(cx: Ctx, parts: Raw, native_endings: bool, mime: String) -> R<Blob> {
    let mut joined = Joined::default();
    if js::is_undefined(parts) {
        return Ok(joined.blob(mime));
    }
    if !js::is_object(parts) {
        return Err(js::type_error(cx, "blobParts must be a sequence"));
    }
    js::for_each(cx, parts, |part| {
        let out = &mut joined.rest;
        // Most parts are strings, which are none of these.
        let object = js::is_object(part.raw());
        if object && let Some(b) = blob_of(cx, part.raw())? {
            match b.bytes() {
                Ok(bytes) => out.extend_from_slice(bytes),
                Err(pieces) => joined.push(pieces.clone()),
            }
        // SAFETY: copied before any JS runs.
        } else if object && let Some(bytes) = unsafe { js::bytes_of(cx, part.raw()) } {
            out.extend_from_slice(bytes);
        } else {
            #[cfg(not(target_arch = "wasm32"))]
            if object && let Some(pieces) = super::file_bytes::pieces(cx, part.raw()) {
                joined.push(pieces);
                return Ok(());
            }
            let s = js::to_string(cx, part.raw())?;
            if native_endings {
                out.extend_from_slice(s.replace("\r\n", "\n").replace('\r', "\n").as_bytes());
            } else {
                out.extend_from_slice(s.as_bytes());
            }
        }
        Ok(())
    })?;
    Ok(joined.blob(mime))
}

/// Converts a JS number using WebIDL `ConvertToInt(V, 64, "signed")` (`long long`).
pub(crate) fn to_long_long(n: f64) -> i64 {
    const TWO_POW_64: f64 = 18_446_744_073_709_551_616.0; // 2^64
    if !n.is_finite() || n == 0.0 {
        return 0;
    }
    // IEEE-754 `fmod` against 2^64 is exact and yields `|r| <= 2^64 - 2048`,
    // which fits losslessly in `u64`.
    let r = n.trunc() % TWO_POW_64;
    if r >= 0.0 {
        (r as u64) as i64
    } else {
        ((-r) as u64).wrapping_neg() as i64
    }
}

/// Parses `BlobPropertyBag` (`{ endings, type }`), and when `read_last_modified`
/// is true, `FilePropertyBag`'s `lastModified` (`long long`).
fn bag(cx: Ctx, options: Raw, read_last_modified: bool) -> R<(String, bool, Option<f64>)> {
    if js::is_nullish(options) {
        return Ok((String::new(), false, None));
    }
    if !js::is_object(options) {
        return Err(js::type_error(cx, "options must be an object"));
    }
    let endings = js::get(cx, options, "endings")?;
    let native = match js::opt_string(cx, endings.raw())?.as_deref() {
        None | Some("transparent") => false,
        Some("native") => true,
        Some(other) => {
            return Err(js::type_error(cx, &format!("invalid endings `{other}`")));
        }
    };
    let t = js::get(cx, options, "type")?;
    let t = js::opt_string(cx, t.raw())?.unwrap_or_default();
    let last = if read_last_modified {
        let last = js::get(cx, options, "lastModified")?;
        if last.is_undefined() {
            None
        } else {
            Some(to_long_long(js::to_number(cx, last.raw())?) as f64)
        }
    } else {
        None
    };
    Ok((normalize_type(&t), native, last))
}

/// Milliseconds since the epoch.
pub(crate) fn now_ms() -> f64 {
    nsh_core::time::unix_ms().trunc()
}

/// A new `Blob` object.
pub(crate) fn new_blob(cx: Ctx, blob: Blob) -> R<V> {
    instance(cx, js::UNDEFINED, Class::Blob, blob)
}

/// A new `File` object.
pub(crate) fn new_file(cx: Ctx, blob: Blob, name: String, last_modified: f64) -> R<V> {
    instance(
        cx,
        js::UNDEFINED,
        Class::File,
        File {
            blob,
            name,
            last_modified,
        },
    )
}

native!(
    fn blob_constructor(cx, this, args) {
        let (mime, native, _) = bag(cx, args.get(1), false)?;
        let blob = blob_parts(cx, args.get(0), native, mime)?;
        instance(cx, this, Class::Blob, blob)
    }
);

native!(
    fn file_constructor(cx, this, args) {
        if args.len() < 2 {
            return Err(js::type_error(cx, "File needs bits and a name"));
        }
        let (mime, native, last) = bag(cx, args.get(2), true)?;
        let blob = blob_parts(cx, args.get(0), native, mime)?;
        let name = js::to_string(cx, args.get(1))?;
        let file = File {
            blob,
            name,
            last_modified: last.unwrap_or_else(now_ms),
        };
        instance(cx, this, Class::File, file)
    }
);

fn blob<'a>(cx: Ctx, v: Raw) -> R<std::cell::RefMut<'a, Blob>> {
    role(cx, v, "Blob", |o| o.blob())
}

native!(
    fn blob_size(cx, this, args) {
        Ok(V::num(blob(cx, this)?.len() as f64))
    }
);

native!(
    fn blob_type(cx, this, args) {
        let t = blob(cx, this)?.mime.clone();
        js::string(cx, &t)
    }
);

native!(
    fn blob_slice(cx, this, args) {
        let num = |v: Raw| -> R<Option<f64>> {
            if js::is_undefined(v) { Ok(None) } else { js::to_number(cx, v).map(Some) }
        };
        let (start, end) = (num(args.get(0))?, num(args.get(1))?);
        let mime = normalize_type(&js::opt_string(cx, args.get(2))?.unwrap_or_default());
        let sliced = blob(cx, this)?.slice(start, end, mime);
        new_blob(cx, sliced)
    }
);

/// What `f` makes of the blob's bytes, or a promise of it when they have to
/// be read first.
fn when_read(cx: Ctx, blob: &Blob, f: fn(Ctx, &[u8]) -> R<V>) -> R<V> {
    let pieces = match blob.bytes() {
        Ok(bytes) => return f(cx, bytes),
        Err(pieces) => pieces.clone(),
    };
    let bytes = super::fetch::read_pieces(cx, pieces)?;
    let convert = js::closure(cx, Vec::new(), move |cx, _, args| {
        // SAFETY: `f` copies them before it runs any JS.
        f(
            cx,
            unsafe { js::bytes_of(cx, args.get(0)) }.unwrap_or_default(),
        )
    })?;
    js::then(cx, bytes.raw(), convert.raw(), js::UNDEFINED)
}

native!(
    fn blob_array_buffer(cx, this, args) {
        js::promise_of(cx, || {
            let b = blob(cx, this)?.clone();
            when_read(cx, &b, js::array_buffer)
        })
    }
);

native!(
    fn blob_bytes(cx, this, args) {
        js::promise_of(cx, || {
            let b = blob(cx, this)?.clone();
            when_read(cx, &b, js::uint8_array)
        })
    }
);

native!(
    fn blob_text(cx, this, args) {
        js::promise_of(cx, || {
            let b = blob(cx, this)?.clone();
            // File API §4.3.2 runs WHATWG UTF-8 decode, which strips at most one
            // leading UTF-8 BOM (0xEF 0xBB 0xBF).
            when_read(cx, &b, |cx, bytes| {
                let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
                js::string(cx, &String::from_utf8_lossy(bytes))
            })
        })
    }
);

native!(
    fn blob_stream(cx, this, args) {
        let b = blob(cx, this)?.clone();
        match b.bytes() {
            Ok(bytes) => super::streams::bytes_stream(cx, bytes.to_vec()),
            Err(pieces) => super::fetch::pieces_stream(cx, pieces.clone()),
        }
    }
);

fn file<'a>(cx: Ctx, v: Raw) -> R<std::cell::RefMut<'a, File>> {
    data::<File>(cx, v, "File")
}

native!(
    fn file_name(cx, this, args) {
        let n = file(cx, this)?.name.clone();
        js::string(cx, &n)
    }
);

native!(
    fn file_last_modified(cx, this, args) {
        Ok(V::num(file(cx, this)?.last_modified))
    }
);

native!(
    fn file_relative_path(cx, this, args) {
        file(cx, this)?;
        js::string(cx, "")
    }
);

// --- Blob URLs ------------------------------------------------------------

/// A random hex string (boundaries, blob URL ids).
pub(crate) fn random_hex() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::hash::RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    let a = h.finish();
    h.write_u64(a);
    format!("{a:016x}{:016x}", h.finish())
}

/// The blobs of `blob:` URLs, per context.
#[derive(Default)]
pub(crate) struct BlobUrls {
    map: Vec<BlobUrl>,
}

struct BlobUrl {
    url: String,
    blob: Blob,
    /// The key and bytes an image source of this URL shows, made once: a
    /// URL set again hashes nothing, and its sources share their bytes, so
    /// they compare equal and send nothing new.
    image: Option<(Arc<str>, nsh_core::ImageData)>,
}

/// The fragment-excluded lookup key of a `blob:` URL (W3C File API §7.4).
fn blob_url_key(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

fn find_blob_url<'a>(cx: Ctx, url: &str) -> Option<&'a mut BlobUrl> {
    let url = blob_url_key(url);
    blob_urls(cx).map.iter_mut().find(|e| e.url == url)
}

fn blob_urls<'a>(cx: Ctx) -> &'a mut BlobUrls {
    // SAFETY: a projection of the state's field, briefly.
    unsafe { &mut (*crate::state::state(cx)).web.blob_urls }
}

/// The blob `url` names (`blob:…`), if registered.
pub(crate) fn resolve_blob_url(cx: Ctx, url: &str) -> Option<Blob> {
    find_blob_url(cx, url).map(|e| e.blob.clone())
}

/// Gives the image source of `prop` its blob's bytes when it is a `blob:`
/// URL ([`resolve_image_url`]). One revoked or never created keeps its URL
/// and gets no bytes: the image fails.
pub(crate) fn resolve_image_source(cx: Ctx, prop: &mut nsh_core::Prop) {
    use nsh_core::{ImageProp, Prop};
    let source = match prop {
        Prop::Source(Some(source)) | Prop::Image(ImageProp::Placeholder(Some(source))) => source,
        _ => return,
    };
    if source.data.is_some() {
        return;
    }
    if let Some((uri, data)) = resolve_image_url(cx, &source.uri) {
        source.uri = uri;
        source.data = Some(data);
    }
}

/// A video's `blob:` URL becomes a source with its blob's bytes, shared,
/// which the core writes to a file the player can open. The URI is the URL
/// followed by the blob's media type, as the core reads it (`video_source`).
/// Nothing changes on the web, which has no files.
pub(crate) fn resolve_video_source(cx: Ctx, prop: &mut nsh_core::Prop) {
    use nsh_core::{ImageSource, NativeProp, Prop, WebSource};
    if cfg!(target_arch = "wasm32") {
        return;
    }
    let Prop::Native(NativeProp::Src(Some(url)) | NativeProp::Source(WebSource::Uri(url))) = prop
    else {
        return;
    };
    if !url.starts_with("blob:") {
        return;
    }
    let Some(blob) = resolve_blob_url(cx, url) else {
        return;
    };
    let source = ImageSource {
        uri: format!("{url}#nsh-type={}", blob.mime).into(),
        data: Some(blob.image_data()),
        ..Default::default()
    };
    *prop = Prop::Source(Some(source));
}

/// The key and bytes of the image `blob:` URL `url` names: a source of it
/// goes by a digest of them, as a `data:` URI's does. Made once per URL,
/// so every source of it (a host `<Image>`'s, a Rust component's image
/// prop, `JsHost::image_blob`) shares them and compares equal. `None` for
/// any other URL, or one no blob has.
pub(crate) fn resolve_image_url(cx: Ctx, url: &str) -> Option<(Arc<str>, nsh_core::ImageData)> {
    if !url.starts_with("blob:") {
        return None;
    }
    let entry = find_blob_url(cx, url)?;
    let (uri, data) = entry.image.get_or_insert_with(|| {
        let data = entry.blob.image_data();
        let made = nsh_core::ImageSource::default().with_bytes(&entry.blob.mime, data.clone());
        (made.uri, data)
    });
    Some((uri.clone(), data.clone()))
}

native!(
    fn create_object_url(cx, this, args) {
        let b = blob_of(cx, args.get(0))?
            .ok_or_else(|| js::type_error(cx, "createObjectURL needs a Blob"))?;
        let url = format!("blob:nsh://app/{}", random_hex());
        blob_urls(cx).map.push(BlobUrl {
            url: url.clone(),
            blob: b,
            image: None,
        });
        js::string(cx, &url)
    }
);

native!(
    fn revoke_object_url(cx, this, args) {
        let url = js::to_string(cx, args.get(0))?;
        let key = blob_url_key(&url);
        blob_urls(cx).map.retain(|e| e.url != key);
        Ok(V::undefined())
    }
);

// --- FormData -------------------------------------------------------------

/// A value of a form entry: a string or a `File` object.
pub(crate) enum FormValue {
    Str(String),
    File(V),
}

impl js::Trace for FormValue {
    fn trace(&self, mark: &mut dyn FnMut(Raw)) {
        if let FormValue::File(f) = self {
            f.trace(mark);
        }
    }
}

impl FormValue {
    fn to_js(&self, cx: Ctx) -> R<V> {
        match self {
            FormValue::Str(s) => js::string(cx, s),
            FormValue::File(f) => Ok(f.clone_ref()),
        }
    }

    fn clone_ref(&self) -> FormValue {
        match self {
            FormValue::Str(s) => FormValue::Str(s.clone()),
            FormValue::File(f) => FormValue::File(f.clone_ref()),
        }
    }
}

pub(crate) struct FormData {
    pub(crate) entries: Vec<(String, FormValue)>,
}

trace!(FormData { entries });

impl Object for FormData {}

fn form<'a>(cx: Ctx, v: Raw) -> R<std::cell::RefMut<'a, FormData>> {
    data::<FormData>(cx, v, "FormData")
}

/// Whether `v` is a `FormData`.
pub(crate) fn is_form_data(cx: Ctx, v: Raw) -> bool {
    super::is::<FormData>(cx, v)
}

/// The entry `append` / `set` make of `value` (and `filename`).
fn form_value(cx: Ctx, value: Raw, filename: Raw) -> R<FormValue> {
    let Some(b) = blob_of(cx, value)? else {
        return Ok(FormValue::Str(js::to_string(cx, value)?));
    };
    let is_file = super::is::<File>(cx, value);
    if is_file && js::is_undefined(filename) {
        return Ok(FormValue::File(V::dup(cx, value)));
    }
    let (name, last) = if is_file {
        let f = file(cx, value)?;
        (f.name.clone(), f.last_modified)
    } else {
        ("blob".to_owned(), now_ms())
    };
    let name = js::opt_string(cx, filename)?.unwrap_or(name);
    Ok(FormValue::File(new_file(cx, b, name, last)?))
}

native!(
    fn form_constructor(cx, this, args) {
        if !js::is_undefined(args.get(0)) {
            return Err(js::type_error(cx, "FormData has no form elements here"));
        }
        instance(cx, this, Class::FormData, FormData { entries: Vec::new() })
    }
);

/// A new `FormData` with `entries`.
pub(crate) fn new_form_data(cx: Ctx, entries: Vec<(String, FormValue)>) -> R<V> {
    instance(cx, js::UNDEFINED, Class::FormData, FormData { entries })
}

fn two_or_three(cx: Ctx, args: js::Args<'_>) -> R<()> {
    if args.len() < 2 {
        return Err(js::type_error(cx, "a name and a value are required"));
    }
    if args.len() > 2 && !js::is_undefined(args.get(2)) && !is_blob(cx, args.get(1)) {
        return Err(js::type_error(cx, "a filename needs a Blob value"));
    }
    Ok(())
}

native!(
    fn form_append(cx, this, args) {
        two_or_three(cx, args)?;
        let name = js::to_string(cx, args.get(0))?;
        let value = form_value(cx, args.get(1), args.get(2))?;
        form(cx, this)?.entries.push((name, value));
        Ok(V::undefined())
    }
);

native!(
    fn form_set(cx, this, args) {
        two_or_three(cx, args)?;
        let name = js::to_string(cx, args.get(0))?;
        let value = form_value(cx, args.get(1), args.get(2))?;
        let removed = {
            let mut f = form(cx, this)?;
            match f.entries.iter().position(|(n, _)| *n == name) {
                Some(i) => {
                    let old = std::mem::replace(&mut f.entries[i].1, value);
                    let mut j = 0;
                    let mut rest = Vec::new();
                    let entries = std::mem::take(&mut f.entries);
                    for (n, v) in entries {
                        j += 1;
                        if j - 1 > i && n == name {
                            rest.push(v);
                        } else {
                            f.entries.push((n, v));
                        }
                    }
                    rest.push(old);
                    rest
                }
                None => {
                    f.entries.push((name, value));
                    Vec::new()
                }
            }
        };
        drop(removed);
        Ok(V::undefined())
    }
);

native!(
    fn form_delete(cx, this, args) {
        let name = js::to_string(cx, args.get(0))?;
        let removed: Vec<_> = {
            let mut f = form(cx, this)?;
            let (gone, kept) = std::mem::take(&mut f.entries)
                .into_iter()
                .partition(|(n, _)| *n == name);
            f.entries = kept;
            gone
        };
        drop::<Vec<(String, FormValue)>>(removed);
        Ok(V::undefined())
    }
);

native!(
    fn form_get(cx, this, args) {
        let name = js::to_string(cx, args.get(0))?;
        let found = form(cx, this)?
            .entries
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.clone_ref());
        match found {
            Some(v) => v.to_js(cx),
            None => Ok(V::null()),
        }
    }
);

native!(
    fn form_get_all(cx, this, args) {
        let name = js::to_string(cx, args.get(0))?;
        let all: Vec<FormValue> = form(cx, this)?
            .entries
            .iter()
            .filter(|(n, _)| *n == name)
            .map(|(_, v)| v.clone_ref())
            .collect();
        let items = all.iter().map(|v| v.to_js(cx)).collect::<R<Vec<_>>>()?;
        js::new_array(cx, items)
    }
);

native!(
    fn form_has(cx, this, args) {
        let name = js::to_string(cx, args.get(0))?;
        Ok(V::bool(form(cx, this)?.entries.iter().any(|(n, _)| *n == name)))
    }
);

native!(
    fn form_for_each(cx, this, args) {
        let f = args.get(0);
        if !js::is_function(cx, f) {
            return Err(js::type_error(cx, "the callback is not a function"));
        }
        let mut i = 0;
        loop {
            let entry = form(cx, this)?
                .entries
                .get(i)
                .map(|(n, v)| (n.clone(), v.clone_ref()));
            let Some((n, v)) = entry else { break };
            let (n, v) = (js::string(cx, &n)?, v.to_js(cx)?);
            js::call(cx, f, args.get(1), &[v.raw(), n.raw(), this])?;
            i += 1;
        }
        Ok(V::undefined())
    }
);

fn form_iterator(cx: Ctx, this: Raw, part: Part) -> R<V> {
    let entries: Vec<(String, FormValue)> = form(cx, this)?
        .entries
        .iter()
        .map(|(n, v)| (n.clone(), v.clone_ref()))
        .collect();
    let items = entries
        .iter()
        .map(|(n, v)| iterator::pair_value(cx, n, v.to_js(cx)?, part))
        .collect::<R<Vec<_>>>()?;
    iterator::new(cx, items)
}

native!(
    fn form_entries(cx, this, args) {
        form_iterator(cx, this, Part::Entries)
    }
);

native!(
    fn form_keys(cx, this, args) {
        form_iterator(cx, this, Part::Keys)
    }
);

native!(
    fn form_values(cx, this, args) {
        form_iterator(cx, this, Part::Values)
    }
);

// --- multipart/form-data --------------------------------------------------

/// Encodes `form` as `multipart/form-data`: the body, in pieces when it has
/// parts of large files, and its content type.
pub(crate) fn encode_multipart(cx: Ctx, form_obj: Raw) -> R<(Result<Vec<u8>, Pieces>, String)> {
    let entries: Vec<(String, FormValue)> = form(cx, form_obj)?
        .entries
        .iter()
        .map(|(n, v)| (n.clone(), v.clone_ref()))
        .collect();
    let mut joined = Joined::default();
    let mut out = Multipart::new(&random_hex()[..24]);
    for (name, value) in entries {
        match value {
            FormValue::Str(s) => out.text(&name, &s),
            FormValue::File(f) => {
                let file = file(cx, f.raw())?;
                match file.blob.bytes() {
                    Ok(bytes) => out.file(&name, &file.name, &file.blob.mime, bytes),
                    Err(pieces) => {
                        joined.rest = out.file_start(&name, &file.name, &file.blob.mime);
                        joined.push(pieces.clone());
                        out.file_end();
                    }
                }
            }
        }
    }
    let (rest, mime) = out.finish();
    joined.rest = rest;
    Ok((joined.finish(), mime))
}

/// Parses a `multipart/form-data` body with `boundary`: its entries
/// (`None`: malformed).
pub(crate) fn parse_multipart(
    cx: Ctx,
    body: &[u8],
    boundary: &str,
) -> R<Option<Vec<(String, FormValue)>>> {
    let Some(parts) = web_body::parse_multipart(body, boundary) else {
        return Ok(None);
    };
    let mut entries = Vec::new();
    for part in parts {
        let value = &body[part.value];
        let value = match part.filename {
            Some(filename) => {
                let blob = Blob::new(value.to_vec(), normalize_type(&part.mime));
                FormValue::File(new_file(cx, blob, filename, now_ms())?)
            }
            None => FormValue::Str(String::from_utf8_lossy(value).into_owned()),
        };
        entries.push((part.name, value));
    }
    Ok(Some(entries))
}

pub(crate) const SPECS: &[Spec] = &[
    Spec {
        class: Class::Blob,
        name: c"Blob",
        parent: None,
        constructor: Some((blob_constructor, 0)),
        methods: &[
            (Key::Name(c"slice"), blob_slice, 0),
            (Key::Name(c"arrayBuffer"), blob_array_buffer, 0),
            (Key::Name(c"bytes"), blob_bytes, 0),
            (Key::Name(c"text"), blob_text, 0),
            (Key::Name(c"stream"), blob_stream, 0),
        ],
        accessors: &[(c"size", blob_size, None), (c"type", blob_type, None)],
        statics: &[],
        constants: &[],
        global: true,
        ts: crate::web::ClassTs {
            doc: "",
            head: "",
            members: r#"constructor(blobParts?: Iterable<BlobPart>, options?: BlobPropertyBag);
readonly size: number;
readonly type: string;
slice(start?: number, end?: number, contentType?: string): Blob;
arrayBuffer(): Promise<ArrayBuffer>;
bytes(): Promise<Uint8Array>;
text(): Promise<string>;
stream(): ReadableStream<Uint8Array>;"#,
        }
        .declared(),
    },
    Spec {
        class: Class::File,
        name: c"File",
        parent: Some(Class::Blob),
        constructor: Some((file_constructor, 2)),
        methods: &[],
        accessors: &[
            (c"name", file_name, None),
            (c"lastModified", file_last_modified, None),
            (c"webkitRelativePath", file_relative_path, None),
        ],
        statics: &[],
        constants: &[],
        global: true,
        ts: crate::web::ClassTs {
            doc: "",
            head: " extends Blob",
            members: r#"constructor(fileBits: Iterable<BlobPart>, fileName: string, options?: BlobPropertyBag & { lastModified?: number });
readonly name: string;
readonly lastModified: number;
readonly webkitRelativePath: string;"#,
        }
        .declared(),
    },
    Spec {
        class: Class::FormData,
        name: c"FormData",
        parent: None,
        constructor: Some((form_constructor, 0)),
        methods: &[
            (Key::Name(c"append"), form_append, 2),
            (Key::Name(c"delete"), form_delete, 1),
            (Key::Name(c"get"), form_get, 1),
            (Key::Name(c"getAll"), form_get_all, 1),
            (Key::Name(c"has"), form_has, 1),
            (Key::Name(c"set"), form_set, 2),
            (Key::Name(c"forEach"), form_for_each, 1),
            (Key::Name(c"entries"), form_entries, 0),
            (Key::Name(c"keys"), form_keys, 0),
            (Key::Name(c"values"), form_values, 0),
            (Key::Iterator, form_entries, 0),
        ],
        accessors: &[],
        statics: &[],
        constants: &[],
        global: true,
        ts: crate::web::ClassTs {
            doc: "",
            head: "",
            members: r#"constructor();
append(name: string, value: string | Blob, fileName?: string): void;
delete(name: string): void;
get(name: string): FormDataEntryValue | null;
getAll(name: string): FormDataEntryValue[];
has(name: string): boolean;
set(name: string, value: string | Blob, fileName?: string): void;
forEach(callback: (value: FormDataEntryValue, key: string, parent: FormData) => void, thisArg?: unknown): void;
entries(): IterableIterator<[string, FormDataEntryValue]>;
keys(): IterableIterator<string>;
values(): IterableIterator<FormDataEntryValue>;
[Symbol.iterator](): IterableIterator<[string, FormDataEntryValue]>;"#,
        }
        .declared(),
    },
];

/// The TypeScript types of this file's classes (`globals.d.ts`).
pub(crate) const TYPES: &str = r#"type BlobPart = BufferSource | Blob | string;

interface BlobPropertyBag {
  type?: string;
  endings?: "transparent" | "native";
}

type FormDataEntryValue = File | string;
"#;

#[cfg(test)]
mod tests {
    use nsh_core::Op;

    use crate::Host;

    fn run_async(host: &Host, body: &str) -> String {
        host.eval_source(&format!(
            "globalThis.done = (async () => {{ {body} }})().then((v) => {{ globalThis.result = JSON.stringify(v); }}, (e) => {{ globalThis.result = `ERR ${{e}} ${{e && e.stack}}`; }});"
        ))
        .unwrap();
        for _ in 0..4 {
            host.run_jobs();
        }
        host.eval_source(
            "import { text as __text } from \"nsh:rt\";\n__text(String(globalThis.result));",
        )
        .unwrap();
        let mut ops = Vec::new();
        ops.extend(host.take_ops().ops);
        ops.into_iter()
            .rev()
            .find_map(|op| match op {
                Op::CreateText { text, .. } => Some(text.to_string()),
                _ => None,
            })
            .expect("no output")
    }

    #[test]
    fn multipart_form_data_roundtrip_with_semicolons_and_empty_segments() {
        let host = Host::new().unwrap();
        let out = run_async(
            &host,
            r#"
            const fd = new FormData();
            fd.append("a;b", "val1");
            fd.append("field;1", new Blob(["hello"], { type: "text/plain" }), "x;y;z.txt");
            fd.append("dir\\", new Blob(["win"], { type: "text/plain" }), "c:\\a;b\\end\\");
            fd.append("name;filename=fake", new Blob(["ok"], { type: "text/plain" }), "real.txt");
            const req = new Request("https://e.com/", { method: "POST", body: fd });
            const back = await req.formData();

            const body = [
                "--test-boundary",
                'Content-Disposition: form-data; ; name="p;1"; ; filename="f;1.txt";',
                "Content-Type: text/plain",
                "",
                "payload",
                "--test-boundary--",
                "",
            ].join("\r\n");
            const resp = new Response(body, {
                headers: { "content-type": "multipart/form-data; ; boundary=test-boundary;" },
            });
            const parsed = await resp.formData();

            return [
                back.get("a;b"),
                back.get("field;1").name,
                await back.get("field;1").text(),
                back.get("dir\\").name,
                await back.get("dir\\").text(),
                back.get("name;filename=fake").name,
                parsed.get("p;1").name,
                await parsed.get("p;1").text(),
            ];
            "#,
        );
        assert_eq!(
            out,
            r#"["val1","x;y;z.txt","hello","c:\\a;b\\end\\","win","real.txt","f;1.txt","payload"]"#
        );
    }

    #[test]
    fn multipart_form_data_ignores_prefix_boundary_matches_in_values() {
        let host = Host::new().unwrap();
        let out = run_async(
            &host,
            r#"
            const body = [
                "--abc",
                'Content-Disposition: form-data; name="text"',
                "",
                "a",
                "--abc-extra",
                "--abc--extra",
                "--abc x",
                "prefix--abc",
                "--abc-- y",
                "b",
                "--abc",
                'Content-Disposition: form-data; name="file"; filename="log.txt"',
                "Content-Type: text/plain",
                "",
                "head",
                "--abc-extra",
                "--abc--extra",
                "tail",
                "--abc",
                'Content-Disposition: form-data; name="empty"',
                "",
                "",
                "--abc--",
                "",
            ].join("\r\n");
            const fd = await new Response(body, {
                headers: { "content-type": "multipart/form-data; boundary=abc" },
            }).formData();
            return [
                fd.get("text"),
                fd.get("file").name,
                await fd.get("file").text(),
                fd.get("empty"),
            ];
            "#,
        );
        assert_eq!(
            out,
            r#"["a\r\n--abc-extra\r\n--abc--extra\r\n--abc x\r\nprefix--abc\r\n--abc-- y\r\nb","log.txt","head\r\n--abc-extra\r\n--abc--extra\r\ntail",""]"#
        );
    }

    #[test]
    fn multipart_form_data_handles_preamble_and_transport_padding() {
        let host = Host::new().unwrap();
        let out = run_async(
            &host,
            r#"
            const parse = (body) =>
                new Response(body, {
                    headers: { "content-type": "multipart/form-data; boundary=abc" },
                }).formData();

            // Preamble with prefix-matching lines and mid-line delimiter,
            // plus RFC 2046 transport-padding (SP/HTAB) on every delimiter.
            const withPreamble = [
                "--abc-extra",
                "preamble--abc",
                "--abc--extra",
                "--abc x",
                "--abc \t",
                'Content-Disposition: form-data; name="first"',
                "",
                "one",
                "--abc\t ",
                'Content-Disposition: form-data; name="second"',
                "",
                "two",
                "--abc-- \t",
                "epilogue line",
                "--abc",
            ].join("\r\n");
            const fd1 = await parse(withPreamble);

            // Closing delimiter at EOF (no trailing CRLF), with and without OWS.
            const eofExact = [
                "--abc",
                'Content-Disposition: form-data; name="k"',
                "",
                "v1",
                "--abc--",
            ].join("\r\n");
            const eofOws = [
                "--abc",
                'Content-Disposition: form-data; name="k"',
                "",
                "v2",
                "--abc-- \t",
            ].join("\r\n");
            const fd2 = await parse(eofExact);
            const fd3 = await parse(eofOws);

            // Empty multipart bodies (direct closing, preamble + closing, and
            // mid-line fake delimiter before closing).
            const emptyDirect = await parse("--abc--\r\n");
            const emptyPreamble = await parse("--abc-extra\r\npreamble\r\n--abc--");
            const emptyMidline = await parse(
                'junk--abc\r\nContent-Disposition: form-data; name="a"\r\n\r\nval\r\n--abc--\r\n'
            );

            return [
                fd1.get("first"),
                fd1.get("second"),
                fd2.get("k"),
                fd3.get("k"),
                [...emptyDirect].length,
                [...emptyPreamble].length,
                [...emptyMidline].length,
            ];
            "#,
        );
        assert_eq!(out, r#"["one","two","v1","v2",0,0,0]"#);
    }

    #[test]
    fn multipart_form_data_rejects_malformed_delimiters() {
        let host = Host::new().unwrap();
        let out = run_async(
            &host,
            r#"
            const rejectsTypeError = async (body, boundary = "abc") => {
                try {
                    await new Response(body, {
                        headers: { "content-type": `multipart/form-data; boundary=${boundary}` },
                    }).formData();
                    return false;
                } catch (e) {
                    return e instanceof TypeError;
                }
            };

            const part = '--abc\r\nContent-Disposition: form-data; name="a"\r\n\r\nval';
            return [
                // Missing closing delimiter.
                await rejectsTypeError(part),
                // Prefix-matching fake closing delimiters.
                await rejectsTypeError(`${part}\r\n--abc--extra`),
                await rejectsTypeError(`${part}\r\n--abc--extra\r\n`),
                await rejectsTypeError(`${part}\r\n--abc-- trailing\r\n`),
                await rejectsTypeError(`${part}\r\n--abc--\r`),
                await rejectsTypeError(`${part}\r\n--abc--\n`),
                // Truncated next-part delimiters.
                await rejectsTypeError(`${part}\r\n--abc`),
                await rejectsTypeError(`${part}\r\n--abc \t`),
                await rejectsTypeError(`${part}\r\n--abc\r\n`),
                // Closing delimiter not at start of a line (no preceding CRLF).
                await rejectsTypeError('junk--abc--\r\n'),
                // Bare LF delimiters (no CRLF).
                await rejectsTypeError('--abc\nContent-Disposition: form-data; name="a"\n\nval\n--abc--\n'),
                await rejectsTypeError(`${part}\n--abc--\r\n`),
                // Empty boundary parameter.
                await rejectsTypeError('----\r\n', ""),
            ];
            "#,
        );
        assert_eq!(
            out,
            "[true,true,true,true,true,true,true,true,true,true,true,true,true]"
        );
    }
}
