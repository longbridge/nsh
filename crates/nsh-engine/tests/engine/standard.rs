//! The standard modules (`buffer`, `crypto`, `path`, `url`, `zlib`) give an
//! app the same on either VM: the cases of nsh-js's
//! `tests/standard/{utilities,safety}.rs`, as TypeScript, with its results.

use std::sync::atomic::{AtomicUsize, Ordering};

use nsh_core::ApproxTextEngine;
use nsh_engine::{Engine, EngineConfig};
use serde_json::{Value, json};

use crate::{ChannelSink, rust_classes::shown};

/// What an app of `body` reports (`report(value)`), through JSON.
fn run(body: &str) -> Value {
    static APPS: AtomicUsize = AtomicUsize::new(0);
    let root = crate::temporary_root().join(format!(
        "nsh-standard-{}-{}",
        std::process::id(),
        APPS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let entry = root.join("App.tsx");
    let source = format!(
        r#"import {{ mount, signal, Text }} from "nsh";
{body}
const shown = signal("waiting");
const report = (value: unknown) => shown.set(`done ${{JSON.stringify(value)}}`);
main(report).catch((e: any) => shown.set(`done ${{JSON.stringify(String(e))}}`));
mount(() => <Text>{{shown()}}</Text>);
"#
    );
    std::fs::write(&entry, source).unwrap();
    let bundled = crate::vm::bundle(&nsh_bundler::BundleOptions {
        entry,
        minify: false,
        split: false,
        ui_sets: Vec::new(),
        ..Default::default()
    })
    .unwrap();
    let (tx, rx) = crossbeam_channel::unbounded();
    let config = EngineConfig::new(crate::vm::source(bundled.code));
    let engine = Engine::start(config, || ApproxTextEngine, ChannelSink(tx)).unwrap();
    let text = shown(&rx, "done ");
    drop(engine);
    let _ = std::fs::remove_dir_all(&root);
    let json = text.strip_prefix("done ").unwrap_or(&text);
    serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}: {text}"))
}

#[test]
fn buffers_encode_utf16() {
    let out = run(r#"
import { Buffer } from "buffer";
async function main(report: (value: unknown) => void) {
  const big = ["utf16be", "UTF-16BE"].map((label) => {
    const text = "A中🌍";
    const bytes = Buffer.from(text, label);
    const target = Buffer.alloc(10, "A", label);
    const written = target.write(text, 1, 8, label);
    return [Buffer.isEncoding(label), Buffer.byteLength(text, label), bytes.toString("hex"),
      written, target.toString(label, 1, 9), Buffer.from("utf16be").toString()];
  });
  const labels = ["utf16le", "utf-16le", "ucs2", "UCS-2", "utf-16", "utf16be", "UTF-16BE"];
  const lengths = labels.map((label) => {
    const bytes = Buffer.alloc(Buffer.byteLength("hello", label));
    return [bytes.length, Buffer.from("hello", label).byteLength, Buffer.byteLength("你好", label),
      Buffer.from("你好", label).byteLength, Buffer.byteLength("A中🌍", label), bytes.write("hello", label),
      bytes.toString(label)];
  });
  report([big, lengths, Buffer.byteLength(Buffer.alloc(3), "utf16le"), Buffer.byteLength(new Uint8Array(5), "ucs2")]);
}
"#);
    let big = json!([true, 8, "00414e2dd83cdf0d", 8, "A中🌍", "utf16be"]);
    let lengths = json!([10, 10, 4, 4, 8, 10, "hello"]);
    assert_eq!(out, json!([[big, big], vec![lengths; 7], 3, 5]));
}

#[test]
fn buffers_encode_single_bytes() {
    let out = run(r#"
import { Buffer } from "buffer";
async function main(report: (value: unknown) => void) {
  const latin1 = ["latin1", " LATIN1 ", "iso-8859-1", "l1"].map((label) => {
    const raw = Buffer.from("\x00\x80\x9f\xff", label);
    const target = Buffer.alloc(5);
    const written = target.subarray(1, 4).write("tést", 0, 2, label);
    return [Buffer.byteLength("é", label), Buffer.byteLength("tést", label), Buffer.byteLength("A中🌍", label),
      Buffer.from("tést", label).toString("hex"), raw.toString("hex"),
      [...raw.toString(label)].map((c) => c.charCodeAt(0)), btoa(raw.toString(label)),
      Buffer.alloc(3, "é", label).toString("hex"), Buffer.alloc(2, "", label).toString("hex"), written,
      target.toString("hex"), target.toString(label, 1, 3), target.toString(label, 3, 1)];
  });
  const ascii = Buffer.from("tést\x80\xff", "ascii");
  const win = Buffer.from("€é“”", "windows-1252");
  report({
    latin1,
    ascii: [Buffer.byteLength("tést", "ascii"), ascii.toString("hex"),
      [...ascii.toString("ascii")].map((c) => c.charCodeAt(0))],
    win: [Buffer.byteLength("€é“”", "windows-1252"), win.toString("hex"),
      win.toString("windows-1252")],
  });
}
"#);
    let row = json!([
        1,
        4,
        4,
        "74e97374",
        "00809fff",
        [0, 128, 159, 255],
        "AICf/w==",
        "e9e9e9",
        "0000",
        2,
        "0074e90000",
        "té",
        ""
    ]);
    let expected = json!({
        "latin1": vec![row; 4],
        "ascii": [4, "74e9737480ff", [116, 105, 115, 116, 0, 127]],
        "win": [4, "80e99394", "€é“”"],
    });
    assert_eq!(out, expected);
}

#[test]
fn buffers_share_and_round_trip_bytes() {
    let out = run(r#"
import { Buffer } from "buffer";
async function main(report: (value: unknown) => void) {
  const text = Buffer.from("你好 🌍", "utf8");
  const binary = Buffer.from([0, 255, 128, 65]);
  const bytes = Buffer.alloc(6);
  bytes.writeUInt32BE(0x12345678, 1);
  const view = bytes.subarray(1, 5);
  view[0] = 0xab;
  report([
    [text.toString("utf8"), Buffer.byteLength("你好 🌍"), binary.toString("hex"),
      Buffer.from(binary.toString("base64"), "base64").toString("hex"),
      Buffer.concat([Buffer.from([0]), text]).subarray(1).toString(),
      Buffer.isBuffer(text), Buffer.isBuffer(new Uint8Array(2))],
    [bytes.toString("hex"), view.readUInt32BE(0), view.readUInt32LE(0), view.length, bytes[0], bytes[5]],
  ]);
}
"#);
    let expected = json!([
        [
            "你好 🌍",
            11,
            "00ff8041",
            "00ff8041",
            "你好 🌍",
            true,
            false
        ],
        ["00ab34567800", 2872333944u32, 2018915499, 4, 0, 0],
    ]);
    assert_eq!(out, expected);
}

#[test]
fn buffer_alloc_repeats_its_fill() {
    let out = run(r#"
import { Buffer } from "buffer";
async function main(report: (value: unknown) => void) {
  const none = [
    Buffer.alloc(2, ""),
    Buffer.alloc(2, "", "utf8"),
    Buffer.alloc(2, "", "hex"),
    Buffer.alloc(2, "", "base64"),
    Buffer.alloc(2, new Uint8Array(0)),
  ];
  const filled = [
    Buffer.alloc(7, "abc"),
    Buffer.alloc(2, "abc"),
    Buffer.alloc(3, "a"),
    Buffer.alloc(0, "abc"),
    Buffer.alloc(3, "ff01", "hex"),
    Buffer.alloc(3, "_-8=", "base64"),
    Buffer.alloc(3, "a", "utf16be"),
    Buffer.alloc(3, "a", " UTF-16LE "),
    Buffer.alloc(3, new Uint8Array([9, 1, 2]).subarray(1)),
    Buffer.alloc(2, 7),
  ];
  const own = Buffer.alloc(2, "a");
  own.write("b");
  report([none.map((b) => b.toString("hex")), filled.map((b) => b.toString("hex")), own.toString()]);
}
"#);
    let expected = json!([
        ["0000", "0000", "0000", "0000", "0000"],
        [
            "61626361626361",
            "6162",
            "616161",
            "",
            "ff01ff",
            "ffefff",
            "006100",
            "610061",
            "010201",
            "0707"
        ],
        "ba",
    ]);
    assert_eq!(out, expected);
}

#[test]
#[cfg(not(windows))]
fn paths_are_taken_apart_and_joined() {
    let out = run(r#"
import path from "path";
async function main(report: (value: unknown) => void) {
  const parsed = path.parse("/workspace/你好/report.test.md");
  report([path.join("/workspace", "a", "..", "你好", "report.md"), path.normalize("/a//b/../c"),
    path.basename("/a/report.test.md", ".md"), path.dirname("/a/report.test.md"), path.extname(".gitignore"),
    path.relative("/a/b", "/a/c/report.md"), path.isAbsolute("/a"), path.format(parsed), path.sep, path.delimiter]);
}
"#);
    let expected = json!([
        "/workspace/你好/report.md",
        "/a/c",
        "report.test",
        "/a",
        "",
        "../c/report.md",
        true,
        "/workspace/你好/report.test.md",
        "/",
        ":"
    ]);
    assert_eq!(out, expected);
}

#[test]
fn urls_and_their_queries() {
    let out = run(r#"
import * as url from "url";
import { URLSearchParams as Params, domainToASCII, domainToUnicode } from "url";
async function main(report: (value: unknown) => void) {
  const at = new URL("../你好?q=a+b&q=c%26d#part", "https://example.com/a/b/");
  const params = new Params(at.search);
  const before = params.getAll("q");
  params.set("q", "中文 &");
  params.append("empty", "");
  const blob = await new Response("native").blob();
  const link = URL.createObjectURL(blob);
  const read = await (await fetch(link)).text();
  URL.revokeObjectURL(link);
  report([at.pathname, before, params.toString(), at.origin, domainToASCII("例え.jp"),
    domainToUnicode("xn--r8jz45g.jp"), url.URL === URL, url.URLSearchParams === URLSearchParams,
    url.pathToFileURL("/a") instanceof URL, link.startsWith("blob:"), read]);
}
"#);
    let expected = json!([
        "/a/%E4%BD%A0%E5%A5%BD",
        ["a b", "c&d"],
        "q=%E4%B8%AD%E6%96%87+%26&empty=",
        "https://example.com",
        "xn--r8jz45g.jp",
        "例え.jp",
        true,
        true,
        true,
        true,
        "native"
    ]);
    assert_eq!(out, expected);
}

/// The fixture nsh-js has from gpui-shell (`url-parity.js`), typed.
#[test]
#[cfg(not(windows))]
fn url_utilities_match_the_shared_fixture() {
    let out = run(r#"
import * as url from "url";
async function main(report: (value: unknown) => void) {
  const sources = [
    "https://user:pass@example.com:8443/p?q=1#x",
    "https://a%20b:p%40ss@example.com/p",
    "https://example.com/",
    "https://example.com/p?#",
    "mailto:user@example.com",
    "file:///a%20b.txt",
    "https://[::1]:8443/p?q=1#x",
    "https://xn--fiq228c.com:8443/p?q=1#x",
  ];
  const formats = sources.map((source) => {
    const value = new url.URL(source);
    return [url.format(value), url.format(value, { auth: false, fragment: false, search: false }),
      url.format(value, { unicode: true })];
  });
  const options = sources.map((source) => url.urlToHttpOptions(new url.URL(source)));
  const toPath = (value: string | URL) => {
    try { return url.fileURLToPath(value); } catch (error: any) { return error.name; }
  };
  const paths = ["file:///a%20b.txt", "file:///a%2Fb", "file://server/share/a", "file:///C:/hello%20world",
    "file:///%E4%BD%A0%E5%A5%BD.txt", "https://example.com/not-file"]
    .map((source) => [toPath(source), toPath(new url.URL(source))]);
  const files = ["/a b#%.txt", "/你好/file.txt"].map((path) => {
    const file = url.pathToFileURL(path);
    return [file.href, file instanceof url.URL, url.fileURLToPath(file)];
  });
  report({ formats, options, paths, files,
    domain: [url.domainToASCII("中文.com"), url.domainToUnicode("xn--fiq228c.com")],
    brands: [url.URL === URL, url.URLSearchParams === URLSearchParams,
      new url.URL("https://example.com/?a=1").searchParams instanceof url.URLSearchParams] });
}
"#);
    let reference = include_str!("../../../nsh-js/tests/standard/url-parity.expected.json");
    let mut reference: Value = serde_json::from_str(reference).unwrap();
    if crate::vm::nshs() {
        // LLRT leaves the host out of what `unicode` gives, and takes
        // `mailto:` for a URL with a host; nshs gives what Node does.
        let formats = &mut reference["formats"];
        formats[0][2] = "https://user:pass@example.com:8443/p?q=1#x".into();
        formats[4] = json!(vec!["mailto:user@example.com"; 3]);
        formats[6][2] = "https://[::1]:8443/p?q=1#x".into();
        formats[7][2] = "https://中文.com:8443/p?q=1#x".into();
    }
    assert_eq!(out, reference);
}

#[test]
fn hashes_of_both_apis() {
    let out = run(r#"
import { createHash, createHmac, webcrypto } from "crypto";
import { Buffer } from "buffer";
async function main(report: (value: unknown) => void) {
  const backing = new Uint8Array([0xff, 97, 98, 99, 0xff]);
  const digest = await webcrypto.subtle.digest("SHA-256", backing.subarray(1, 4));
  report([createHash("sha256").update("a").update(Buffer.from("bc")).digest("hex"),
    createHash("sha256").digest("hex"),
    createHmac("sha256", "key").update("The quick brown fox jumps over the lazy dog").digest("hex"),
    digest.byteLength, Buffer.from(digest).toString("hex"),
    webcrypto === crypto, webcrypto.subtle === crypto.subtle, crypto.randomUUID().length]);
}
"#);
    let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let expected = json!([
        abc,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8",
        32,
        abc,
        true,
        true,
        36
    ]);
    assert_eq!(out, expected);
}

#[test]
fn zlib_round_trips_and_keeps_its_limits() {
    let out = run(r#"
import zlib, { deflateRawSync, deflateSync, gunzip, gunzipSync, gzip, gzipSync, inflateRawSync, inflateSync } from "zlib";
import { Buffer } from "buffer";
async function main(report: (value: unknown) => void) {
  const source = Buffer.concat([Buffer.from("你好 🌍"), Buffer.from([0, 255, 128])]);
  const known = Buffer.from("1f8b08000000000002034b4c4a0600c241243503000000", "hex");
  const packed = gzipSync(source);
  const rounds = [gunzipSync(known).toString(), packed[0], packed[1], gunzipSync(packed).toString("hex"),
    inflateSync(deflateSync(source)).toString("hex"), inflateRawSync(deflateRawSync(source)).toString("hex")];
  let calls = 0;
  const made = await new Promise<Buffer>((resolve, reject) => {
    gzip(Buffer.from([0, 255, 128, 65]), (error, data) => {
      calls++;
      if (error) reject(error);
      else resolve(data);
    });
  });
  const size = 16 * 1024 * 1024 + 1;
  const large = zlib.gunzipSync(gzipSync(Buffer.alloc(size)));
  const small = gzipSync("hello");
  const limits: string[] = [];
  for (const maxOutputLength of [4, 5, size]) {
    try { limits.push(gunzipSync(small, { maxOutputLength }).toString()); }
    catch (error: any) { limits.push(error.name); }
  }
  for (const maxOutputLength of [4, 5]) {
    limits.push(await new Promise<string>((resolve) => gunzip(small, { maxOutputLength },
      (error, value) => resolve(error ? error.name : value.toString()))));
  }
  // (More than an app is given: nsh's own limit.)
  const bomb = gzipSync(Buffer.alloc(64 * 1024 * 1024 + 1));
  try { limits.push(String(gunzipSync(bomb).length)); } catch (error: any) { limits.push(error.name); }
  report([rounds, calls, Buffer.isBuffer(made), gunzipSync(made).toString("hex"),
    large.length, large[0], large[size - 1], limits]);
}
"#);
    let bytes = "e4bda0e5a5bd20f09f8c8d00ff80";
    let expected = json!([
        ["abc", 31, 139, bytes, bytes, bytes],
        1,
        true,
        "00ff8041",
        16777217,
        0,
        0,
        [
            "RangeError",
            "hello",
            "hello",
            "RangeError",
            "hello",
            "RangeError"
        ]
    ]);
    assert_eq!(out, expected);
}
