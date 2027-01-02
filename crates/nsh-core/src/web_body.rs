//! What the bytes of web bodies mean, in pure Rust, for both script
//! runtimes: the Encoding Standard's decoders (`TextDecoder`), `data:`
//! URLs and `multipart/form-data`.

/// An encoding `TextDecoder` decodes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Encoding {
    /// UTF-8.
    Utf8,
    /// UTF-16, little-endian.
    Utf16Le,
    /// UTF-16, big-endian.
    Utf16Be,
    /// windows-1252 (what `latin1` and `ascii` name).
    Windows1252,
}

impl Encoding {
    /// The encoding a label names (WHATWG labels, ASCII case-insensitive).
    pub fn from_label(label: &str) -> Option<Encoding> {
        let label = label
            .trim_matches(|c: char| c.is_ascii_whitespace())
            .to_ascii_lowercase();
        Some(match label.as_str() {
            "unicode-1-1-utf-8" | "unicode11utf8" | "unicode20utf8" | "utf-8" | "utf8"
            | "x-unicode20utf8" => Encoding::Utf8,
            "csunicode" | "iso-10646-ucs-2" | "ucs-2" | "unicode" | "unicodefeff" | "utf-16"
            | "utf-16le" => Encoding::Utf16Le,
            "unicodefffe" | "utf-16be" => Encoding::Utf16Be,
            "ansi_x3.4-1968" | "ascii" | "cp1252" | "cp819" | "csisolatin1" | "ibm819"
            | "iso-8859-1" | "iso-ir-100" | "iso8859-1" | "iso88591" | "iso_8859-1"
            | "iso_8859-1:1987" | "l1" | "latin1" | "us-ascii" | "windows-1252" | "x-cp1252" => {
                Encoding::Windows1252
            }
            _ => return None,
        })
    }

    /// Its name (`TextDecoder.encoding`).
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "utf-8",
            Encoding::Utf16Le => "utf-16le",
            Encoding::Utf16Be => "utf-16be",
            Encoding::Windows1252 => "windows-1252",
        }
    }
}

/// windows-1252's 0x80..0x9F (the rest is Latin-1).
const W1252: [u16; 32] = [
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0x008D, 0x017D, 0x008F, 0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178,
];

/// A decoder's state between `decode(…, { stream: true })` calls.
#[derive(Debug)]
pub struct Decoder {
    /// What it decodes.
    pub encoding: Encoding,
    /// Malformed bytes are an error, not U+FFFD.
    pub fatal: bool,
    /// A byte order mark is kept in the text.
    pub ignore_bom: bool,
    /// Bytes of a sequence cut at the end of the last chunk.
    pending: Vec<u8>,
    /// The start of the stream was seen (its BOM handled).
    started: bool,
}

/// Decoding failed (`fatal`).
#[derive(Clone, Copy, Debug)]
pub struct Malformed;

impl Decoder {
    /// A decoder at the start of a text.
    pub fn new(encoding: Encoding, fatal: bool, ignore_bom: bool) -> Decoder {
        Decoder {
            encoding,
            fatal,
            ignore_bom,
            pending: Vec::new(),
            started: false,
        }
    }

    /// Decodes `input`; `stream`: more follows (a cut sequence waits).
    pub fn decode(&mut self, input: &[u8], stream: bool) -> Result<String, Malformed> {
        let mut bytes = std::mem::take(&mut self.pending);
        bytes.extend_from_slice(input);
        let mut start = 0;
        if !self.started && !bytes.is_empty() {
            let bom: &[u8] = match self.encoding {
                Encoding::Utf8 => b"\xEF\xBB\xBF",
                Encoding::Utf16Le => b"\xFF\xFE",
                Encoding::Utf16Be => b"\xFE\xFF",
                Encoding::Windows1252 => b"",
            };
            if !bom.is_empty() && bytes.len() < bom.len() && bom.starts_with(&bytes) && stream {
                // Not yet known whether this is a BOM.
                self.pending = bytes;
                return Ok(String::new());
            }
            self.started = true;
            if !self.ignore_bom && !bom.is_empty() && bytes.starts_with(bom) {
                start = bom.len();
            }
        }
        let bytes = &bytes[start..];
        let out = match self.encoding {
            Encoding::Utf8 => self.utf8(bytes, stream),
            Encoding::Utf16Le | Encoding::Utf16Be => self.utf16(bytes, stream),
            Encoding::Windows1252 => Ok(bytes
                .iter()
                .map(|&b| match b {
                    0x80..=0x9F => {
                        char::from_u32(u32::from(W1252[(b - 0x80) as usize])).unwrap_or('\u{FFFD}')
                    }
                    _ => char::from(b),
                })
                .collect()),
        };
        if !stream {
            self.started = false;
            self.pending.clear();
        }
        out
    }

    fn utf8(&mut self, bytes: &[u8], stream: bool) -> Result<String, Malformed> {
        if let Ok(s) = std::str::from_utf8(bytes) {
            return Ok(s.to_owned());
        }
        let mut out = String::with_capacity(bytes.len());
        let mut rest = bytes;
        while !rest.is_empty() {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(e) => {
                    let (valid, after) = rest.split_at(e.valid_up_to());
                    if !valid.is_empty() {
                        out.push_str(std::str::from_utf8(valid).expect("prefix is valid UTF-8"));
                    }
                    match e.error_len() {
                        Some(invalid) => {
                            if self.fatal {
                                return Err(Malformed);
                            }
                            // Replace maximal subparts, as the Encoding Standard does.
                            out.push('\u{FFFD}');
                            rest = &after[invalid..];
                        }
                        None => {
                            if stream {
                                // A sequence cut at the end waits for the next chunk.
                                self.pending = after.to_vec();
                            } else if self.fatal {
                                return Err(Malformed);
                            } else {
                                out.push('\u{FFFD}');
                            }
                            break;
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn utf16(&mut self, bytes: &[u8], stream: bool) -> Result<String, Malformed> {
        let le = self.encoding == Encoding::Utf16Le;
        let units = bytes.len() / 2;
        let unit = |i: usize| {
            let (a, b) = (bytes[i * 2], bytes[i * 2 + 1]);
            if le {
                u16::from_le_bytes([a, b])
            } else {
                u16::from_be_bytes([a, b])
            }
        };
        let mut codes: Vec<u16> = (0..units).map(unit).collect();
        let mut cut = bytes.len() % 2;
        let trailing_high = codes.last().is_some_and(|&u| (0xD800..0xDC00).contains(&u));
        // A high surrogate at the end may pair with the next chunk.
        if stream && trailing_high {
            codes.pop();
            cut += 2;
        }
        let mut out = String::with_capacity(codes.len());
        for r in char::decode_utf16(codes.iter().copied()) {
            match r {
                Ok(c) => out.push(c),
                Err(_) if self.fatal => return Err(Malformed),
                Err(_) => out.push('\u{FFFD}'),
            }
        }
        // Kept only once the chunk decoded: a fatal error drops the cut
        // sequence, as it does for UTF-8.
        if stream {
            self.pending = bytes[bytes.len() - cut..].to_vec();
        }
        // WHATWG Encoding Standard §14.2.1 (shared UTF-16 decoder): if either
        // a lead surrogate or a lead byte remains at end-of-queue, both clear
        // and emit a single error. When `trailing_high` is set, `decode_utf16`
        // above already emitted that error.
        if !stream && cut > 0 && !trailing_high {
            if self.fatal {
                return Err(Malformed);
            }
            out.push('\u{FFFD}');
        }
        Ok(out)
    }
}

/// The data: URL `url` as a response (`None`: not a valid one).
pub fn data_url(url: &str) -> Option<(Vec<u8>, String)> {
    let rest = url.strip_prefix("data:")?;
    let rest = rest.split('#').next().unwrap_or(rest);
    let (meta, data) = rest.split_once(',')?;
    let mut mime = meta.trim().to_owned();
    let bytes: Vec<u8> = percent_encoding::percent_decode_str(data).collect();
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
        let m = mime.trim_end().trim_end_matches(';').trim_end().to_owned();
        mime = m;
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

/// The infra standard's forgiving-base64 decode.
pub fn forgiving_base64(input: &[u8]) -> Option<Vec<u8>> {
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

/// A `multipart/form-data` body being written.
#[derive(Debug)]
pub struct Multipart {
    out: Vec<u8>,
    boundary: String,
}

impl Multipart {
    /// A body whose boundary ends in `random`.
    pub fn new(random: &str) -> Multipart {
        Multipart {
            out: Vec::new(),
            boundary: format!("----nshFormBoundary{random}"),
        }
    }

    /// Begins the part of entry `name`; `more` goes on its first header.
    fn part(&mut self, name: &str, more: &str) {
        // Line breaks in names become CRLF before escaping, as browsers do.
        let name = escape_header(&normalize_newlines(name));
        let head = format!(
            "--{}\r\nContent-Disposition: form-data; name=\"{name}\"{more}\r\n\r\n",
            self.boundary
        );
        self.out.extend_from_slice(head.as_bytes());
    }

    /// Adds a text entry.
    pub fn text(&mut self, name: &str, value: &str) {
        self.part(name, "");
        self.out
            .extend_from_slice(normalize_newlines(value).as_bytes());
        self.out.extend_from_slice(b"\r\n");
    }

    /// Adds a file of type `mime` (may be empty).
    pub fn file(&mut self, name: &str, filename: &str, mime: &str, bytes: &[u8]) {
        self.file_head(name, filename, mime);
        self.out.extend_from_slice(bytes);
        self.file_end();
    }

    /// Adds a file whose bytes are not in memory: the body up to them, which
    /// is taken out. [`Self::file_end`] goes after them.
    pub fn file_start(&mut self, name: &str, filename: &str, mime: &str) -> Vec<u8> {
        self.file_head(name, filename, mime);
        std::mem::take(&mut self.out)
    }

    /// Ends a file.
    pub fn file_end(&mut self) {
        self.out.extend_from_slice(b"\r\n");
    }

    fn file_head(&mut self, name: &str, filename: &str, mime: &str) {
        let mime = if mime.is_empty() {
            "application/octet-stream"
        } else {
            mime
        };
        let filename = escape_header(filename);
        self.part(
            name,
            &format!("; filename=\"{filename}\"\r\nContent-Type: {mime}"),
        );
    }

    /// The body and its content type.
    pub fn finish(mut self) -> (Vec<u8>, String) {
        self.out
            .extend_from_slice(format!("--{}--\r\n", self.boundary).as_bytes());
        let mime = format!("multipart/form-data; boundary={}", self.boundary);
        (self.out, mime)
    }
}

/// An entry of a `multipart/form-data` body.
#[derive(Debug)]
pub struct Part {
    /// The entry's name.
    pub name: String,
    /// A file's.
    pub filename: Option<String>,
    /// Its `Content-Type`, as it is (empty for none).
    pub mime: String,
    /// Where its value is in the body.
    pub value: std::ops::Range<usize>,
}

/// The entries of a `multipart/form-data` body with `boundary` (`None`:
/// malformed).
pub fn parse_multipart(body: &[u8], boundary: &str) -> Option<Vec<Part>> {
    if boundary.is_empty() {
        return None;
    }
    let crlf_delim = format!("\r\n--{boundary}");
    let crlf_delim = crlf_delim.as_bytes();
    let mut delim = find_delimiter(body, crlf_delim, 0, true)?;
    let mut parts = Vec::new();
    while let DelimiterMatch::Part { next: at, .. } = delim {
        let head_end = find_bytes(body, b"\r\n\r\n", at)?;
        let head = String::from_utf8_lossy(&body[at..head_end]);
        let content = head_end + 4;
        let next = find_delimiter(body, crlf_delim, content, false)?;
        let (mut name, mut filename, mut mime) = (None, None, String::new());
        for line in head.split("\r\n") {
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            if k.trim().eq_ignore_ascii_case("content-disposition") {
                name = header_param(v, "name");
                filename = header_param(v, "filename");
            } else if k.trim().eq_ignore_ascii_case("content-type") {
                mime = v.trim().to_owned();
            }
        }
        parts.push(Part {
            name: name?,
            filename,
            mime,
            value: content..next.start(),
        });
        delim = next;
    }
    Some(parts)
}

/// Escapes a name or filename in a part header (HTML's rule).
fn escape_header(s: &str) -> String {
    s.replace('\n', "%0A")
        .replace('\r', "%0D")
        .replace('"', "%22")
}

/// `\n` and lone `\r` as `\r\n` (form values are sent with CRLF).
fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

/// A parameter of a header value (`boundary=…`, `name="…"`).
///
/// Parses `;`-separated `key=value` parameters after the leading header value,
/// preserving `;` inside double-quoted values and skipping empty or malformed
/// segments. Double-quoted values are read verbatim up to the closing `"` (no
/// backslash unescaping), matching `escape_header`'s HTML multipart encoding.
pub fn header_param(value: &str, key: &str) -> Option<String> {
    let (_, mut rest) = value.split_once(';')?;
    while let Some(idx) = rest.find(['=', ';']) {
        if rest.as_bytes()[idx] == b';' {
            rest = &rest[idx + 1..];
            continue;
        }
        let name = rest[..idx].trim();
        let after_eq = rest[idx + 1..].trim_start();
        let (val, next) = if let Some(quoted) = after_eq.strip_prefix('"') {
            match quoted.split_once('"') {
                Some((val, trailing)) => {
                    (val, trailing.split_once(';').map_or("", |(_, next)| next))
                }
                None => (quoted, ""),
            }
        } else {
            match after_eq.split_once(';') {
                Some((val, next)) => (val.trim_end(), next),
                None => (after_eq.trim_end(), ""),
            }
        };
        if !name.is_empty() && name.eq_ignore_ascii_case(key) {
            return Some(val.to_owned());
        }
        rest = next;
    }
    None
}

/// Result of validating the bytes immediately following `--{boundary}`.
enum DelimiterTail {
    /// Part delimiter (`[SP|HTAB]*\r\n`); holds the number of trailing bytes
    /// after `--{boundary}` through `\r\n`.
    Part(usize),
    /// Closing delimiter (`--[SP|HTAB]*(EOF | \r\n...)`).
    Close,
}

/// Match returned by [`find_delimiter`].
enum DelimiterMatch {
    /// Part delimiter; `start` is the start of the delimiter (including leading
    /// `\r\n` when present) and `next` is the first byte of the part's headers.
    Part { start: usize, next: usize },
    /// Closing delimiter; `start` is the start of the delimiter (including
    /// leading `\r\n` when present).
    Close { start: usize },
}

impl DelimiterMatch {
    fn start(&self) -> usize {
        match *self {
            DelimiterMatch::Part { start, .. } | DelimiterMatch::Close { start } => start,
        }
    }
}

fn find_bytes(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// Validates the bytes immediately following `--{boundary}` per RFC 2046 §5.1.1:
/// either `--` followed by optional `SP`/`HTAB` and EOF or `\r\n` (closing
/// delimiter), or optional `SP`/`HTAB` followed by `\r\n` (part delimiter).
fn classify_delimiter_tail(after: &[u8]) -> Option<DelimiterTail> {
    if let Some(rest) = after.strip_prefix(b"--") {
        let pad = rest
            .iter()
            .take_while(|&&b| b == b' ' || b == b'\t')
            .count();
        let tail = &rest[pad..];
        return (tail.is_empty() || tail.starts_with(b"\r\n")).then_some(DelimiterTail::Close);
    }
    let pad = after
        .iter()
        .take_while(|&&b| b == b' ' || b == b'\t')
        .count();
    after[pad..]
        .starts_with(b"\r\n")
        .then_some(DelimiterTail::Part(pad + 2))
}

/// Finds the next valid RFC 2046 §5.1.1 delimiter in `body` at or after `from`.
///
/// `crlf_delim` must be `b"\r\n--{boundary}"`. When `allow_at_start` is true
/// and `from == 0`, a leading `--{boundary}` without a preamble `CRLF` is
/// checked first before scanning for `\r\n--{boundary}`.
fn find_delimiter(
    body: &[u8],
    crlf_delim: &[u8],
    from: usize,
    allow_at_start: bool,
) -> Option<DelimiterMatch> {
    let dash_delim = &crlf_delim[2..];
    if allow_at_start
        && from == 0
        && let Some(after) = body.strip_prefix(dash_delim)
        && let Some(tail) = classify_delimiter_tail(after)
    {
        return Some(match tail {
            DelimiterTail::Part(len) => DelimiterMatch::Part {
                start: 0,
                next: dash_delim.len() + len,
            },
            DelimiterTail::Close => DelimiterMatch::Close { start: 0 },
        });
    }
    let mut cursor = from;
    while let Some(pos) = find_bytes(body, crlf_delim, cursor) {
        let after_delim = pos + crlf_delim.len();
        if let Some(tail) = classify_delimiter_tail(&body[after_delim..]) {
            return Some(match tail {
                DelimiterTail::Part(len) => DelimiterMatch::Part {
                    start: pos,
                    next: after_delim + len,
                },
                DelimiterTail::Close => DelimiterMatch::Close { start: pos },
            });
        }
        cursor = pos + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_keeps_cut_sequences() {
        let mut d = Decoder::new(Encoding::Utf8, false, false);
        let bytes = "\u{FEFF}é👋".as_bytes();
        let mut out = String::new();
        for b in bytes {
            out.push_str(&d.decode(&[*b], true).ok().unwrap());
        }
        out.push_str(&d.decode(&[], false).ok().unwrap());
        assert_eq!(out, "é👋");
        // Cut at the end of a non-streaming call: a replacement.
        assert_eq!(d.decode(b"a\xF0\x9F", false).ok().unwrap(), "a\u{FFFD}");
        let mut le = Decoder::new(Encoding::Utf16Le, false, false);
        let units: Vec<u8> = "👋x".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let (a, b) = units.split_at(3);
        let s = le.decode(a, true).ok().unwrap() + &le.decode(b, false).ok().unwrap();
        assert_eq!(s, "👋x");
        let mut w = Decoder::new(Encoding::from_label(" Latin1 ").unwrap(), false, false);
        assert_eq!(w.decode(b"\x80\xE9", false).ok().unwrap(), "€é");
        assert!(
            Decoder::new(Encoding::Utf8, true, false)
                .decode(b"\xFF", false)
                .is_err()
        );
    }

    #[test]
    fn streaming_utf8_keeps_cut_sequence_after_invalid_bytes() {
        let mut d = Decoder::new(Encoding::Utf8, false, false);
        assert_eq!(d.decode(b"\xFF\xE4\xB8", true).ok().unwrap(), "\u{FFFD}");
        assert_eq!(d.decode(b"\xAD", false).ok().unwrap(), "中");

        let mut d = Decoder::new(Encoding::Utf8, false, false);
        assert_eq!(
            d.decode(b"a\xFFb\x80\xF0\x9F", true).ok().unwrap(),
            "a\u{FFFD}b\u{FFFD}"
        );
        assert_eq!(d.decode(b"\x91\x8B", true).ok().unwrap(), "👋");
        assert_eq!(d.decode(&[], false).ok().unwrap(), "");

        let mut d = Decoder::new(Encoding::Utf8, false, false);
        assert_eq!(d.decode(b"\xFF\xE4\xB8", true).ok().unwrap(), "\u{FFFD}");
        assert_eq!(d.decode(&[], false).ok().unwrap(), "\u{FFFD}");

        // Bytes that started like a BOM, followed by an invalid byte and a cut sequence.
        let mut d = Decoder::new(Encoding::Utf8, false, false);
        assert_eq!(d.decode(b"\xEF\xBB", true).ok().unwrap(), "");
        assert_eq!(
            d.decode(b"\xFF\xE4\xB8", true).ok().unwrap(),
            "\u{FFFD}\u{FFFD}"
        );
        assert_eq!(d.decode(b"\xAD", false).ok().unwrap(), "中");
    }

    #[test]
    fn fatal_streaming_utf16_errors_without_retaining_pending_bytes() {
        // A lone low surrogate, then the first byte of the next unit.
        let mut d = Decoder::new(Encoding::Utf16Le, true, false);
        assert!(d.decode(b"\x00\xDC\x41", true).is_err());
        assert_eq!(d.decode(b"\x42\x00", false).ok().unwrap(), "B");

        // A lone low surrogate, then a high surrogate that waits for its pair.
        let mut d = Decoder::new(Encoding::Utf16Le, true, false);
        assert!(d.decode(b"\x00\xDC\x3D\xD8", true).is_err());
        assert_eq!(d.decode(b"a\x00", false).ok().unwrap(), "a");
    }

    #[test]
    fn fatal_streaming_utf8_errors_without_retaining_pending_bytes() {
        let mut d = Decoder::new(Encoding::Utf8, true, false);
        assert!(d.decode(b"\xFF\xE4\xB8", true).is_err());
        assert_eq!(d.decode(b"ok", false).ok().unwrap(), "ok");

        let mut d = Decoder::new(Encoding::Utf8, true, false);
        assert_eq!(d.decode(b"\xE4\xB8", true).ok().unwrap(), "");
        assert_eq!(d.decode(b"\xAD", false).ok().unwrap(), "中");

        let mut d = Decoder::new(Encoding::Utf8, true, false);
        assert_eq!(d.decode(b"\xE4\xB8", true).ok().unwrap(), "");
        assert!(d.decode(&[], false).is_err());
    }

    #[test]
    fn utf16_trailing_high_surrogate_and_odd_byte_emit_one_replacement() {
        // Non-streaming high surrogate + odd trailing byte (LE and BE).
        let mut le = Decoder::new(Encoding::Utf16Le, false, false);
        assert_eq!(le.decode(b"\x3D\xD8\x41", false).ok().unwrap(), "\u{FFFD}");
        // State (including BOM tracking and pending bytes) resets on `!stream`.
        assert_eq!(le.decode(b"\xFF\xFE\x41\x00", false).ok().unwrap(), "A");

        let mut be = Decoder::new(Encoding::Utf16Be, false, false);
        assert_eq!(be.decode(b"\xD8\x3D\x41", false).ok().unwrap(), "\u{FFFD}");
        assert_eq!(be.decode(b"\xFE\xFF\x00\x41", false).ok().unwrap(), "A");

        // Streaming: high surrogate in chunk 1, odd trailing byte in final chunk.
        let mut le = Decoder::new(Encoding::Utf16Le, false, false);
        assert_eq!(le.decode(b"\x3D\xD8", true).ok().unwrap(), "");
        assert_eq!(le.decode(b"\x41", false).ok().unwrap(), "\u{FFFD}");
        assert_eq!(le.decode(b"\x42\x00", false).ok().unwrap(), "B");

        let mut be = Decoder::new(Encoding::Utf16Be, false, false);
        assert_eq!(be.decode(b"\xD8\x3D", true).ok().unwrap(), "");
        assert_eq!(be.decode(b"\x41", false).ok().unwrap(), "\u{FFFD}");
        assert_eq!(be.decode(b"\x00\x42", false).ok().unwrap(), "B");

        // Streaming: high surrogate + odd byte in chunk 1, empty flush finishes stream.
        let mut le = Decoder::new(Encoding::Utf16Le, false, false);
        assert_eq!(le.decode(b"\x3D\xD8\x41", true).ok().unwrap(), "");
        assert_eq!(le.decode(&[], false).ok().unwrap(), "\u{FFFD}");
        assert_eq!(le.decode(b"\xFF\xFE\x43\x00", false).ok().unwrap(), "C");

        let mut be = Decoder::new(Encoding::Utf16Be, false, false);
        assert_eq!(be.decode(b"\xD8\x3D\x41", true).ok().unwrap(), "");
        assert_eq!(be.decode(&[], false).ok().unwrap(), "\u{FFFD}");
        assert_eq!(be.decode(b"\xFE\xFF\x00\x43", false).ok().unwrap(), "C");

        // Valid surrogate pair + odd trailing byte still emits one replacement for the odd byte.
        let mut le = Decoder::new(Encoding::Utf16Le, false, false);
        assert_eq!(
            le.decode(b"\x3D\xD8\x4B\xDC\x41", false).ok().unwrap(),
            "👋\u{FFFD}"
        );
        let mut be = Decoder::new(Encoding::Utf16Be, false, false);
        assert_eq!(
            be.decode(b"\xD8\x3D\xDC\x4B\x41", false).ok().unwrap(),
            "👋\u{FFFD}"
        );

        // Lone low surrogate + odd trailing byte emits two separate replacements.
        let mut le = Decoder::new(Encoding::Utf16Le, false, false);
        assert_eq!(
            le.decode(b"\x00\xDC\x41", false).ok().unwrap(),
            "\u{FFFD}\u{FFFD}"
        );
        let mut be = Decoder::new(Encoding::Utf16Be, false, false);
        assert_eq!(
            be.decode(b"\xDC\x00\x41", false).ok().unwrap(),
            "\u{FFFD}\u{FFFD}"
        );

        // Two high surrogates + odd trailing byte: first high errors on the second,
        // and the second merges with the odd byte at end-of-queue.
        let mut le = Decoder::new(Encoding::Utf16Le, false, false);
        assert_eq!(
            le.decode(b"\x3D\xD8\x3D\xD8\x41", false).ok().unwrap(),
            "\u{FFFD}\u{FFFD}"
        );
        let mut be = Decoder::new(Encoding::Utf16Be, false, false);
        assert_eq!(
            be.decode(b"\xD8\x3D\xD8\x3D\x41", false).ok().unwrap(),
            "\u{FFFD}\u{FFFD}"
        );
        let mut le = Decoder::new(Encoding::Utf16Le, false, false);
        assert_eq!(
            le.decode(b"\x3D\xD8\x3D\xD8\x41", true).ok().unwrap(),
            "\u{FFFD}"
        );
        assert_eq!(le.decode(&[], false).ok().unwrap(), "\u{FFFD}");

        // Fatal mode returns Err and resets decoder state for subsequent calls.
        let mut le = Decoder::new(Encoding::Utf16Le, true, false);
        assert!(le.decode(b"\x3D\xD8\x41", false).is_err());
        assert_eq!(le.decode(b"\xFF\xFE\x44\x00", false).ok().unwrap(), "D");

        let mut be = Decoder::new(Encoding::Utf16Be, true, false);
        assert!(be.decode(b"\xD8\x3D\x41", false).is_err());
        assert_eq!(be.decode(b"\xFE\xFF\x00\x44", false).ok().unwrap(), "D");

        let mut le = Decoder::new(Encoding::Utf16Le, true, false);
        assert_eq!(le.decode(b"\x3D\xD8\x41", true).ok().unwrap(), "");
        assert!(le.decode(&[], false).is_err());
        assert_eq!(le.decode(b"\x45\x00", false).ok().unwrap(), "E");
    }

    #[test]
    fn data_urls_and_base64() {
        assert_eq!(super::forgiving_base64(b"aGk=").unwrap(), b"hi");
        assert_eq!(super::forgiving_base64(b" aG k ").unwrap(), b"hi");
        assert!(super::forgiving_base64(b"a").is_none());
        let (b, m) = super::data_url("data:text/plain;base64,aGk=").unwrap();
        assert_eq!((b.as_slice(), m.as_str()), (&b"hi"[..], "text/plain"));
        let (b, m) = super::data_url("data:,a%20b").unwrap();
        assert_eq!(
            (b.as_slice(), m.as_str()),
            (&b"a b"[..], "text/plain;charset=US-ASCII")
        );
        let (_, m) = super::data_url("data:;charset=utf-8,x").unwrap();
        assert_eq!(m, "text/plain;charset=utf-8");
    }

    #[test]
    fn header_param_handles_quoted_semicolons() {
        let cd = r#"form-data; name="a;b"; filename="x;y.txt""#;
        assert_eq!(header_param(cd, "name").as_deref(), Some("a;b"));
        assert_eq!(header_param(cd, "filename").as_deref(), Some("x;y.txt"));

        let multi = r#"form-data; name="a;b;c"; filename="x;y;z.txt""#;
        assert_eq!(header_param(multi, "name").as_deref(), Some("a;b;c"));
        assert_eq!(
            header_param(multi, "filename").as_deref(),
            Some("x;y;z.txt")
        );

        let embedded_key = r#"form-data; name="filename=fake"; filename="real.txt""#;
        assert_eq!(
            header_param(embedded_key, "name").as_deref(),
            Some("filename=fake")
        );
        assert_eq!(
            header_param(embedded_key, "filename").as_deref(),
            Some("real.txt")
        );

        let embedded_semi_key = r#"form-data; name="a; filename=fake"; filename="real.txt""#;
        assert_eq!(
            header_param(embedded_semi_key, "name").as_deref(),
            Some("a; filename=fake")
        );
        assert_eq!(
            header_param(embedded_semi_key, "filename").as_deref(),
            Some("real.txt")
        );

        let embedded_pct_quote = r#"form-data; name="a; filename=%22fake%22"; filename="real.txt""#;
        assert_eq!(
            header_param(embedded_pct_quote, "name").as_deref(),
            Some("a; filename=%22fake%22")
        );
        assert_eq!(
            header_param(embedded_pct_quote, "filename").as_deref(),
            Some("real.txt")
        );

        assert_eq!(
            header_param(r#"multipart/form-data; boundary="a;b;c""#, "boundary").as_deref(),
            Some("a;b;c")
        );
    }

    #[test]
    fn header_param_skips_empty_and_malformed_segments() {
        assert_eq!(
            header_param("multipart/form-data; ; boundary=abc", "boundary").as_deref(),
            Some("abc")
        );
        assert_eq!(
            header_param("multipart/form-data;;;boundary=abc;;;", "boundary").as_deref(),
            Some("abc")
        );
        assert_eq!(
            header_param("multipart/form-data; bare; boundary=abc", "boundary").as_deref(),
            Some("abc")
        );
        let cd = r#"form-data; name="a"; ; bare; filename="b.txt";"#;
        assert_eq!(header_param(cd, "name").as_deref(), Some("a"));
        assert_eq!(header_param(cd, "filename").as_deref(), Some("b.txt"));
        assert_eq!(header_param(cd, "missing"), None);

        assert_eq!(header_param("multipart/form-data; ; ;", "boundary"), None);
        assert_eq!(
            header_param("multipart/form-data; trailing;", "boundary"),
            None
        );
        assert_eq!(header_param("multipart/form-data", "boundary"), None);
        assert_eq!(header_param("", "boundary"), None);
    }

    #[test]
    fn header_param_edge_cases() {
        // Case-insensitive keys and unquoted values.
        assert_eq!(
            header_param("MULTIPART/FORM-DATA; BOUNDARY=abc", "boundary").as_deref(),
            Some("abc")
        );
        let mixed = r#"form-data; NAME="a;b"; FileName="x;y.txt""#;
        assert_eq!(header_param(mixed, "name").as_deref(), Some("a;b"));
        assert_eq!(header_param(mixed, "filename").as_deref(), Some("x;y.txt"));

        // Spaces around `=` and preservation of spaces inside quotes.
        let spaced = r#"form-data; name = " a;b " ; filename = "x;y.txt" "#;
        assert_eq!(header_param(spaced, "name").as_deref(), Some(" a;b "));
        assert_eq!(header_param(spaced, "filename").as_deref(), Some("x;y.txt"));
        assert_eq!(
            header_param("multipart/form-data; boundary = abc ", "boundary").as_deref(),
            Some("abc")
        );

        // Quoted and unquoted empty values.
        let empty = r#"form-data; name=""; filename="""#;
        assert_eq!(header_param(empty, "name").as_deref(), Some(""));
        assert_eq!(header_param(empty, "filename").as_deref(), Some(""));
        assert_eq!(
            header_param("multipart/form-data; boundary=", "boundary").as_deref(),
            Some("")
        );

        // Unclosed quotes are handled deterministically without panicking.
        assert_eq!(
            header_param(r#"form-data; name="unclosed"#, "name").as_deref(),
            Some("unclosed")
        );
        assert_eq!(
            header_param(r#"form-data; name="a;b"#, "name").as_deref(),
            Some("a;b")
        );
        assert_eq!(header_param(r#"form-data; name="a;b"#, "filename"), None);
        assert_eq!(
            header_param(r#"form-data; name=""#, "name").as_deref(),
            Some("")
        );

        // Backslashes and `%22` are kept verbatim (matching `escape_header`).
        let slashes = r#"form-data; name="dir\"; filename="c:\a;b\file%22.txt""#;
        assert_eq!(header_param(slashes, "name").as_deref(), Some(r"dir\"));
        assert_eq!(
            header_param(slashes, "filename").as_deref(),
            Some(r"c:\a;b\file%22.txt")
        );

        // Stray quote in an unquoted value does not swallow later parameters.
        assert_eq!(
            header_param(
                r#"multipart/form-data; x=foo"bar; boundary=abc"#,
                "boundary"
            )
            .as_deref(),
            Some("abc")
        );

        // Empty parameter names are ignored; UTF-8 values and duplicate keys work.
        let utf8 = r#"form-data; =ignored; name="字段;一"; filename="文件;📄.txt""#;
        assert_eq!(header_param(utf8, ""), None);
        assert_eq!(header_param(utf8, "name").as_deref(), Some("字段;一"));
        assert_eq!(
            header_param(utf8, "filename").as_deref(),
            Some("文件;📄.txt")
        );
        assert_eq!(
            header_param(r#"form-data; name="first;1"; name="second;2""#, "name").as_deref(),
            Some("first;1")
        );
    }
}
