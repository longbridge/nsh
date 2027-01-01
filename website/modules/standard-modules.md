---
title: Standard modules
description: "Eleven standard modules for the TSX layer: pinned LLRT utilities and capability-checked files, processes and networking."
order: 14.5
---

Native Shell provides eleven standard modules for TSX, imported by their bare names (Rust code uses Rust's own libraries: [From Rust](#from-rust)). They give the TSX layer basic capabilities on top of JavaScript, running in the app's VM on NSH's native runtime, with their capabilities checked in Rust. Some names and shapes follow Node.js because they are familiar, but they are not a Node.js compatibility layer: they cover what apps need, and NSH does not add APIs so that Node packages run unchanged. Their TypeScript declarations in `.nsh/types` are generated from the same specs as the modules, so what the types show is what the runtime exports.

| Module | Exports |
|---|---|
| `buffer` | `Buffer`, `atob`, `btoa`, `constants`, default (LLRT); `Buffer` is also a global |
| `crypto` | `createHash`, `createHmac`, `randomBytes`, `randomFill`, `randomFillSync`, `randomInt`, `randomUUID`, `getRandomValues`, `webcrypto`, `crypto`, `Crc32`, `Crc32c`, `Md5`, `Sha1`, `Sha256`, `Sha384`, `Sha512`, default (LLRT); `crypto` is also a global |
| `path` | `basename`, `delimiter`, `dirname`, `extname`, `format`, `isAbsolute`, `join`, `normalize`, `parse`, `relative`, `resolve`, `sep`, default (LLRT) |
| `url` | `URL`, `URLSearchParams`, `domainToASCII`, `domainToUnicode`, `fileURLToPath`, `format`, `pathToFileURL`, `urlToHttpOptions`, default; `URL` and `URLSearchParams` are NSH's global classes |
| `zlib` | `deflate`, `deflateRaw`, `inflate`, `inflateRaw`, `gzip`, `gunzip`, `brotliCompress`, `brotliDecompress`, `zstdCompress`, `zstdDecompress`, each with its `Sync` form, default (LLRT) |
| `os` | `platform()`, `arch()`, `homedir()`, `EOL`, default |
| `console` | default: the VM's `console` (`log`, `info`, `debug`, `warn`, `error`) |
| `fs/promises` | `readFile`, `writeFile`, `readdir`, `exists`, `mkdir`, `rename`, `unlink`, `rmdir`, `stat`, `lstat`, `readlink`, default |
| `process` | `run`, `spawn`, `exit`, `platform`, `arch`, `nextTick`, `ChildProcess`, default; the default object also has `env`, `dataDir` and `cacheDir` and is the global `process` |
| `net` | `connect`, `Socket`, default |
| `websocket` | `connect(url, options?)` resolving a `WebSocketConnection` (`read`, `write`, `close(code?, reason?)`, `closeCode`, `closeReason`), `WebSocketConnection`, default; the global `WebSocket` constructor on native hosts |

## From Rust

Rust code does the same work with Rust's standard library and crates.io, in the app's own native code: blocking calls run on the runtime's threads with `blocking(…)` and async ones with `background(…)` (`nsh_core::prelude`), and their results come back to the component in a task. The `capabilities` of `nsh.json` govern the app's TSX and NSH's services (`fetch`, the clipboard); the app's own Rust code runs with the permissions of the app's process. In browser apps, Rust code reaches the network with `fetch` and keeps data with `nsh_core::storage::Storage`.

| Module | Rust |
|---|---|
| `buffer` | `Vec<u8>`, `&[u8]`, the `base64` crate |
| `crypto` | crates such as `sha2`, `hmac`, `rand` and `uuid` |
| `path` | `std::path` |
| `url` | the `url` crate |
| `zlib` | crates such as `flate2`, `brotli` and `zstd` |
| `os` | `std::env::consts`, `os()` |
| `console` | the `log` crate |
| `fs/promises` | `std::fs` in `blocking(…)`; `Storage` for key-value data |
| `process` | `std::process::Command` in `blocking(…)` |
| `net` | `std::net::TcpStream` in `blocking(…)`, or `tokio::net` in `background(…)` |
| `websocket` | a crate such as `tokio-tungstenite` in `background(…)` |

## Imports and generated types

Each module is imported by exactly the name in the table: `import { join } from "path"`, `import fs from "fs/promises"`. The bundler keeps these imports, and the runtime serves them natively; the catalog is these eleven names. `buffer`, `crypto`, `path`, `url` and `zlib` are LLRT's implementations, pinned to `d9fd873e793c6551c5d92b2e31480f3279e3cd8d`, with declarations projected from that revision onto the exports the runtime has. The others are NSH's own. NSH keeps the identity of its URL, Blob, stream and event classes.

All eleven modules load on native hosts and in browser apps. `Buffer`, hashing, crypto and compression use the same portable Rust implementation in WebAssembly, including synchronous APIs; random values use browser cryptographic entropy. Browser `path` operations use POSIX paths and a virtual `/` working directory. Browser files use persistent app-private storage, and WebSockets use the browser transport. Process execution and raw TCP calls fail with `code` `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` in browsers.

## How they compare with Node.js and gpui-shell

The modules follow Node's names and shapes for the subset they export, and gpui-shell's behavior where it defines one. NSH's own choices:

- `fs/promises`' `exists` is `true` for a symlink whose target is missing, and `unlink`, `rename`, `rmdir`, `lstat` and `readlink` act on a symlink itself.
- `Stats` and `Dirent` have their fields (`size`, `mtimeMs`, `name`, ...) as own properties, as Node's do, and `isFile()`, `isDirectory()` and `isSymbolicLink()` on their prototype.
- A `ChildProcess` listener receives the event's payload: the output text, or the exit's `{ code, signal }` (with `error` and `errorCode` when the runtime ended the child). `on` returns the child. `run` resolves `{ code, signal, stdout, stderr }`: gpui-shell's output with the signal that ended the child.
- A child's environment is a small set from the host plus the names the app is granted, and it runs in the app's data directory or a `cwd` within an `fs.write` root ([Processes](#processes)).
- `process.platform`, `process.arch`, `os.platform()` and `os.arch()` give Rust's `std::env::consts` names, as gpui-shell's do: `"macos"`, `"windows"`, `"linux"`, `"ios"`, `"android"`; `"aarch64"`, `"x86_64"` ([OS metadata](#os-metadata-and-logging)).
- `process.dataDir` is `null` when the host has no data directory, and `process.cacheDir` when it has no cache directory (the web, disk caching off), the path `${cacheDir}` names; `process.exit` asks the host to close the app surface.
- Limits are part of each API: sizes, counts and timeouts are listed with each module below.

## Failures

A function that returns a promise reports every failure by rejecting it, as Node's `fs/promises` does: a wrong argument, a path or host the app is not granted, a used-up limit and an I/O error alike, so one `catch` (or `.catch`) handles them all. A synchronous function (`process.spawn`, `process.exit`, `os.homedir`, `ChildProcess.write`, the global `WebSocket`'s constructor and `send`) throws. A wrong use (an argument of the wrong type, an option out of its range) is a `TypeError` or `RangeError`. Every failure an app can handle carries a `code`, which stays the same from release to release; the message is written for people and may change, so apps branch on `code`:

| `code` | What it means |
|---|---|
| `ERR_ACCESS_DENIED` | The app's `capabilities` do not grant the call. The error has `permission`, the capability's key in `nsh.json` (`"fs"`, `"process"`, `"network"`), and `resource`, what was asked for: the path, the command (`"exit"` for `process.exit`), the `"host:port"` of a socket or the WebSocket's URL |
| `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` | The call belongs to other platforms: files run on native hosts and in browsers, processes on desktops, TCP sockets on native hosts, `os.homedir()` on hosts that configure a home directory |
| `ERR_NSH_QUOTA_EXCEEDED` | A limit of the runtime is used up: operations or data in flight, children, sockets, WebSockets, bytes waiting to be sent, listeners |
| `ETIMEDOUT` | The call ran out of time: `run`'s `timeoutMs`, a connection, a WebSocket handshake, write or close |
| `ENOENT`, `EEXIST`, `EACCES`, `ECONNREFUSED`, ... | The operating system's answer, with Node's codes; `EACCES` and `EPERM` are the OS refusing a file, apart from the app's capabilities |
| `ERR_OUT_OF_RANGE`, `ERR_FS_FILE_TOO_LARGE`, `ERR_SOCKET_CLOSED`, `ERR_CHILD_PROCESS_STDIO_MAXBUFFER` | Node's codes for a size past a limit, a closed connection and output past `run`'s capture |

```tsx
import fs from "fs/promises";

async function loadSettings(): Promise<string> {
  try {
    return await fs.readFile("${dataDir}/settings.json", "utf8");
  } catch (error) {
    if (error.code === "ENOENT") return "{}";
    if (error.code === "ERR_ACCESS_DENIED") console.warn(`not granted: ${error.permission} ${error.resource}`);
    throw error;
  }
}
```

A host app may grant less than the app declares ([Sandbox and Capabilities](../docs/sandbox-and-capabilities.md)), so an app handles `ERR_ACCESS_DENIED` as it handles a failed request.

## OS metadata and logging

`os.platform(): string` and `os.arch(): string` report the actual native host OS and architecture, and `process.platform` and `process.arch` hold the same values. They are the names of Rust's `std::env::consts::OS` and `ARCH`, as gpui-shell's are: `"macos"`, `"windows"`, `"linux"`, `"ios"`, `"android"` for the OS, `"aarch64"`, `"x86_64"` for the architecture, so apps compare against them directly (`process.platform === "macos"`). `os.EOL: string` is the host's line separator. `os.homedir(): string` returns a configured absolute host home path; where none is configured it throws an error with `code` `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`. An app that declares capabilities needs `"homeDir": true` for it ([capabilities](../docs/sandbox-and-capabilities.md#homedir)); without it the call throws an error with `code` `ERR_ACCESS_DENIED`. Directory paths are metadata: file operations still require `fs.read` / `fs.write` grants.

Browser apps read an empty `process.env` object, and `os.homedir()` throws `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` there, since home paths and environment variables belong to native hosts.

`import console from "console"` shares the VM's global `console` object. The module has a default export only, supporting `log`, `info`, `debug`, `warn`, `error`, each with signature `(...values: unknown[]): void`. It uses NSH's logger formatting.

## Compression

`zlib` is LLRT's, with one bound NSH adds: each decompression (`inflate`, `inflateRaw`, `gunzip`, `brotliDecompress`, `zstdDecompress` and their `Sync` forms) produces at most 64 MiB, or the VM's heap limit when that is smaller. Longer output throws a `RangeError`, as Node.js does for `maxOutputLength`; an app's own `maxOutputLength` sets a lower bound for one call. `Buffer.alloc`, `Buffer.allocUnsafe`, `Buffer.allocUnsafeSlow` and `crypto.randomBytes` throw a `RangeError` (`code` `ERR_OUT_OF_RANGE`) for a size past the VM's heap limit, or 1 GiB without one; `allocUnsafe` returns zeroed memory.

## Files

`fs/promises` reads and writes native files on native hosts (macOS, Windows, Linux, iOS and Android), and app-private browser files through the Origin Private File System (OPFS). Every path is checked against `capabilities.fs` before the operation starts: `read` roots for `readFile`, `readdir`, `stat`, `lstat`, `readlink` and `exists`, `write` roots for `writeFile`, `mkdir`, `rename`, `unlink` and `rmdir`. Every failure rejects the promise: a path outside the grants with `code` `ERR_ACCESS_DENIED` (`permission` `"fs"`, `resource` the path as the app wrote it), before any disk work. The same `read` roots hold the local files images,
videos and sounds show ([sandbox](../docs/sandbox-and-capabilities.md#network)).

```json
{
  "capabilities": {
    "fs": { "read": ["${dataDir}"], "write": ["${dataDir}"] }
  }
}
```

A file the user pastes into an input or drops on a view is readable at its exact path for the rest of the app's run, whatever the `read` roots say: once the `onPaste` or `onFileDrop` handler gets its `file:` URL in `uris`, `readFile`, `stat`, `exists` and the other `read` operations accept that path (as the URL names it, or resolved), as a file chosen in a picker would be. Only that path: a dropped folder lists its own entries but nothing in it is granted, nothing beside a file is, a drag that only entered (`onFileDragEnter`) grants nothing, and no `write` operation is granted. An embedding host that narrows `fs.read` narrows these too. The file is opened without listing its folder, so it reads even where the app may not list that folder, as with a screenshot's floating thumbnail dragged in on macOS.

Roots are absolute paths, `${dataDir}` (this app's data directory, chosen by the host), `${pluginDir}` (the app's directory), `${homeDir}`, `${cacheDir}` (this app's cache directory, as `cache_dir()` reports it; nothing is granted where the app has none, such as the web or with disk caching off), or paths relative to the app's directory. `"/"` is the whole file system: on Windows, every local drive and the installed WSL distributions (`\\wsl.localhost\Ubuntu\…` or `\\wsl$\Ubuntu\…`), not network shares. An absolute path only one platform has (`C:/` on Windows, `/Users` on macOS) grants nothing on the others, and `nsh check` warns about it. A relative path in a call is resolved in each granted root in turn. `updates` in the app's data directory, where NSH keeps installed updates, can be read but never written, moved or deleted, whatever is granted (`ERR_ACCESS_DENIED`). An embedding host may narrow the grants further. Every operation stays inside its granted root, symlinks included; an absolute path is checked as written, so a root is reached by its own path (or its resolved one), not through a link outside it. `lstat`, `readlink`, `exists`, `unlink`, `rename` and `rmdir` act on a symlink itself: `exists` is `true` for a symlink whose target is missing, and `unlink` removes the link and keeps its target.

Failures carry Node's error properties: `code` (`ENOENT`, `EEXIST`, `ENOTDIR`, `EISDIR`, `ENOTEMPTY`, `ELOOP`, `EACCES`, `EPERM`, ...; `EILSEQ` for text that is not UTF-8, `ERR_FS_FILE_TOO_LARGE` past the read limit), `syscall` and `path`, so `error.code === "ENOENT"` tells a missing file apart. A path outside the grants rejects with `ERR_ACCESS_DENIED`, a call in a browser without OPFS with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`, and a wrong argument (an unknown encoding or option) with a `TypeError`.

`readFile` returns a `Uint8Array`, or a string with `"utf8"`, and reads files up to 64 MiB as text and up to 2 GiB as bytes (2 GiB less one byte, [large files](#large-files)). `writeFile` writes a string or `Uint8Array` of up to 64 MiB (text counts in UTF-8 bytes), creating or replacing a regular file. Like Node's, it also takes an async iterable of them, such as a `fetch` response's `body`, and writes each chunk as it comes, so a download of any size goes to disk without being held in memory ([below](#large-downloads)). `readdir` lists up to 10 000 names (1 MiB of them; a larger directory rejects with a `RangeError`, `code` `ERR_OUT_OF_RANGE`), sorted, or `Dirent`s (`name`, `isDirectory()`) with `{ withFileTypes: true }`. `stat` and `lstat` resolve a `Stats` with `size`, `mode`, `mtimeMs` / `atimeMs` / `birthtimeMs`, `mtime` / `atime` / `birthtime` as `Date`s, and `isFile()`, `isDirectory()` and `isSymbolicLink()`. `rmdir` removes one empty directory. One VM runs up to 1024 operations at a time and holds up to 64 MiB of file data in flight (data handed to `writeFile` until it is written, data read until its promise settles); a call past these limits rejects with `ERR_NSH_QUOTA_EXCEEDED`, and a `writeFile` past 64 MiB with a `RangeError` (`code` `ERR_OUT_OF_RANGE`). Reads and writes share the 64 MiB, so await a large `writeFile` before starting other reads or writes. The chunks of an iterable are counted apart, up to another 64 MiB.

### Large downloads

```tsx
import { rename, writeFile } from "fs/promises";

async function download(url: string, path: string) {
  const response = await fetch(url);
  if (!response.ok || !response.body) throw new Error(`HTTP ${response.status}`);
  await writeFile(`${path}.part`, response.body);
  await rename(`${path}.part`, path);
}
```

The next chunk is read once the one before is written. Any async iterable works, so an `async function*` can report progress, or go on with a `Range` request when the connection drops. This one is for a file the server sends as it is, without a `Content-Encoding`; `If-Range` makes it fail, not mix two versions, when the file changed meanwhile:

```tsx
async function* resumable(url: string, onProgress: (bytes: number) => void) {
  let at = 0;
  let etag = "";
  for (let tries = 0; ; tries++) {
    try {
      const response = await fetch(url, { headers: at > 0 ? { Range: `bytes=${at}-`, "If-Range": etag } : {} });
      if (response.status !== (at > 0 ? 206 : 200) || !response.body) {
        await response.body?.cancel();
        tries = 5; // The server answered: asking again does not help.
        throw new Error(`HTTP ${response.status}`);
      }
      etag = response.headers.get("etag") ?? "";
      for await (const chunk of response.body) {
        yield chunk;
        onProgress((at += chunk.length));
      }
      return;
    } catch (error) {
      if (tries === 5 || (at > 0 && !etag)) throw error;
      await new Promise((resolve) => setTimeout(resolve, 1000 * 2 ** tries));
    }
  }
}

await writeFile(path, resumable(url, setProgress));
```

When the iterable fails, `writeFile` rejects with its error (the message, `name` and `code`) and the file keeps the chunks written so far. When a write fails, the iterable is ended, which stops a download. When the file does not open, the iterable is not used: give it to another call, or `cancel()` a response's body. Each chunk is at most 64 MiB, except a part of a [large file](#large-files), which has no limit. The file is emptied before the first chunk is asked for, so to rewrite a file from its own bytes, write another one and `rename` it. In a browser the chunks are gathered and stored at the end, at most 64 MiB for all such writes together, so a failed one leaves the file empty.

### Large files

A file past 64 MiB is not read into memory. `readFile` keeps it open, and its bytes are read as they are used, so an upload can cut its parts with `subarray`:

```tsx
import { readFile } from "fs/promises";

const PART = 64 * 1024 * 1024;

async function upload(path: string, put: (part: Uint8Array, index: number) => Promise<void>) {
  const bytes = await readFile(path);
  for (let at = 0; at < bytes.length; at += PART) await put(bytes.subarray(at, at + PART), at / PART);
}
```

Given to `fetch`, `Request`, `Response`, `Blob`, `FormData` or `writeFile`, a part goes from the file to where it is needed a little at a time, whatever its length: not on the app's thread, and with a `Content-Length` in a request. `writeFile` has no limit for one. As a chunk of your own `ReadableStream` that is a body, a part is read whole and on the app's thread (and not taken by a `type: "bytes"` stream), so give it to `fetch` itself.

The bytes are used like those of any `Uint8Array`, with these differences:

- `bytes[i]`, a loop, `indexOf`, `TextDecoder` and `slice` read the file on the app's thread, 256 KiB at a time. Use them for a header or an index, not for the whole file.
- **Copy a part with `slice()`, not with `new Uint8Array(part)`**, which goes over the bytes one by one. `for of`, `[...part]`, `Uint8Array.from(part)` and `new Uint8Array(part)` take parts of up to 4 MiB and throw a `TypeError` for a longer one; a loop over indices has no limit.
- `Buffer`, `crypto` and `zlib` take a `slice()` only: `createHash("sha256").update(part.slice())`.
- `slice(start, end)` gives a `Uint8Array` in memory. Only that has a `buffer`, is an `ArrayBuffer.isView`, and has the methods that need all bytes at once (`sort`, `reverse`, `map`, `filter`, ...); on the file's bytes these throw a `TypeError`. For a `DataView`: `new DataView(bytes.slice(0, 64).buffer)`.
- Writing to the bytes does not change the file. What you write is kept in memory, up to 64 MiB for all files of a VM.
- **The file must not change while its bytes are in use.** After that, reading them throws and a request, a `Blob` or a `writeFile` of a part fails, with `code` `ERR_NSH_FILE_CHANGED` (a `fetch` with a `TypeError`, as for any failed request). Read the file again. Renaming or deleting it does no harm.
- **On Windows, a file on any drive but a local NTFS one** (FAT32, exFAT, ReFS, a network drive) cannot be opened for writing while its bytes are in use, by another program or by the app itself: it fails with a sharing violation, a `writeFile` with `code` `EBUSY`. The file is let go once the bytes and all parts of them are collected as garbage. If someone has it open for writing already, `readFile` rejects with `EBUSY`.

A VM can use 64 such files at once; a read past that rejects with `ERR_NSH_QUOTA_EXCEEDED`. A larger file, and one past 64 MiB read as text, in a browser or in an app run with [`--nshs`](../docs/nshs.md), rejects with `ERR_FS_FILE_TOO_LARGE`. On a drive that keeps file times in whole seconds (FAT32, HFS+), reading a file that was written just now takes up to 2 seconds longer, so that a later change is noticed.

Browser storage is scoped to the page's origin and the app's own namespace, with the same file grants and size limits checked in Rust. OPFS requires a secure context, such as HTTPS or localhost. File modification times come from browser metadata; unknown access/birth times and modes are zero. `rename` uses an atomic browser handle move and reports `ENOTSUP` when the browser does not provide it. Browser entries are regular files or directories, and `readlink` reports `EINVAL`.

## Processes

`process.spawn` and `process.run` launch commands on desktop hosts (macOS, Windows and Linux). The runtime executes the program directly with an argument array, with no shell, and owns its pipes; stdout and stderr arrive as incremental UTF-8.

```json
{
  "capabilities": {
    "process": { "execute": ["git"], "env": ["GIT_AUTHOR_NAME"] },
    "fs": { "write": ["${dataDir}"] }
  }
}
```

An app runs the programs it ships ([Programs and other files](../docs/packaging.md#programs-and-other-files)) without a grant: `process.run("asset:/worker/worker")`. Any other command matches `process.execute` exactly: `git` and `/usr/bin/git` are separate grants. Bare commands resolve through the absolute directories of the host's `PATH`; on Windows a bare command also finds `<name>.com` and `<name>.exe` there. A batch file (`.cmd`, `.bat`) runs through `cmd.exe`: grant its absolute path (`C:\Windows\System32\cmd.exe`) and pass `/d`, `/c` and the script as arguments. A child's environment is `PATH`, `HOME`, `USERPROFILE`, `SystemRoot`, `TEMP`, `TMP`, `TMPDIR`, `LANG`, `LC_*`, `APPDATA`, `LOCALAPPDATA`, `PATHEXT`, `ComSpec` and `ProgramFiles` from the host (the Windows names are set only there), plus the names `process.env` grants (matched exactly, ignoring case only on Windows, whose environment does). A child runs in the app's data directory (created when missing), or in `cwd`, an existing directory within an `fs.write` root, since the child may write where it runs. An embedding host can narrow the grants.

A command or an argument written as `asset:/<path>` is a file the app ships, whose path the program gets: `process.run("node", ["asset:/daemon/main.mjs"])` runs a script of the app's. A program that came with an [OTA update](../docs/ota-updates.md) or an extension, or one an embedded app runs, needs a grant of that URL. If a file of the update or the extension was changed on disk, none of its files run: they fail with `EACCES`, and the app's next start restores them. One the app does not ship fails with `ENOENT`, as does any under `nsh run`, which serves the app's files over HTTP: run the packaged app.

```tsx tabs
import process from "process";

const { code, stdout } = await process.run("git", ["status", "--short"]);
const child = process.spawn("git", ["log", "--oneline"], { lines: true });
child.on("stdout", (line) => console.log(line));
child.on("exit", ({ code, signal }) => console.log("done", code, signal));
```

```rust tabs
use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

spawn(async move {
    // `run`: the whole output once the command exits.
    if let Ok(Ok(output)) = blocking(|| Command::new("git").args(["status", "--short"]).output()).await {
        log::info!("{} {}", output.status, String::from_utf8_lossy(&output.stdout));
    }
    // `spawn` with `lines: true`: each line as it comes.
    let _ = blocking(|| -> std::io::Result<()> {
        let mut child = Command::new("git").args(["log", "--oneline"]).stdout(Stdio::piped()).spawn()?;
        if let Some(stdout) = child.stdout.take() {
            for line in BufReader::new(stdout).lines() {
                log::info!("{}", line?);
            }
        }
        log::info!("done {}", child.wait()?);
        Ok(())
    })
    .await;
});
```

`run` resolves `{ code, signal, stdout, stderr }` for any exit status: `code` is the exit status and `signal` `null`, or, when a signal ended the child, `code` is `null` and `signal` its name (`"SIGTERM"`). It rejects on every failure. `spawn` returns a child at once; `stdin: "pipe"` enables `write` and `end`, and `lines: true` delivers complete lines. `on(event, handler)` returns the child, and a handler gets the event's payload: the text, or `{ code, signal }` once, after the final output (with `error` when the runtime ended the child: a timeout, an over-long line) (at once for a listener added later). `pid` is the child's process id. `spawn` throws what `run` rejects with, before the child starts: a command the app neither ships nor is granted fails with `ERR_ACCESS_DENIED` (`permission` `"process"`, `resource` the command), a `cwd` outside the `fs.write` grants with `ERR_ACCESS_DENIED` (`permission` `"fs"`, `resource` the `cwd`), a call off the desktops with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`, and a call past the children limit with `ERR_NSH_QUOTA_EXCEEDED`; a launch failure carries `code` (`ENOENT` for a missing executable, `EACCES` for one the OS cannot run), `syscall` (`spawn <command>`) and `path`. `run` rejects with `ETIMEDOUT` at its deadline and with a `RangeError` (`code` `ERR_CHILD_PROCESS_STDIO_MAXBUFFER`) for output past its capture; a spawned child's exit carries the same message in `error` and its code in `errorCode`. `process.dataDir` is `null` when the host has no data directory. `kill`, a timeout, the reactive owner's cleanup and the VM's teardown end the whole process tree: on Unix its process group gets SIGTERM and then SIGKILL after 250 ms (at teardown, SIGKILL at once).

| Limit | Value |
|---|---|
| `timeoutMs` | Up to 4,294,967,295 ms; `run` defaults to 30 seconds, `spawn` runs until exit |
| `run`'s capture | 8 MiB per stream |
| One line with `lines: true` | 8 MiB |
| Children per VM | 32 |
| Output in flight per VM | 8 MiB; readers wait for JS to take it |
| Pending stdin per child | 1 MiB; `write` throws `ERR_NSH_QUOTA_EXCEEDED` past it |
| Listeners | 64 per event per child |

To send a child more than 1 MiB, write it in pieces and retry a piece that does not fit. A `write` that throws `ERR_NSH_QUOTA_EXCEEDED` has queued nothing, so writing the same piece again loses and repeats no data:

```tsx
import process from "process";

const rows = Array.from({ length: 20_000 }, (_, i) => `${i} ${"x".repeat(1000)}`);
const child = process.spawn("wc", ["-l"], { stdin: "pipe" });
child.on("stdout", (text) => console.log(text));

for (const row of rows) {
  for (;;) {
    try {
      child.write(`${row}\n`);
      break;
    } catch (error) {
      if ((error as { code?: string }).code !== "ERR_NSH_QUOTA_EXCEEDED") throw error;
      await new Promise((resolve) => setTimeout(resolve, 4));
    }
  }
}
child.end();
```

Keep each piece under 1 MiB of UTF-8, since a larger one never fits. Any other error means the child no longer takes input, for example because it has exited. Pass it on, as the example does.

`process.exit(code?)` requests that the host close this app surface. Grant it with `"exit": true` in `capabilities.process`; the engine forwards the request through the platform's app-exit command. A call the grant does not cover throws `ERR_ACCESS_DENIED` (`permission` `"process"`, `resource` `"exit"`). Hosts take exit requests through an exit handler they install; elsewhere the call throws `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`. On macOS, this closes the surface window. In a browser, it stops the app and clears its surface while keeping the host page open. An embedding host controls how its surface handles the request. Gallery denies this capability so its **Request host exit** action demonstrates permission handling and keeps the demo open.

## Network permissions and boundaries

Global `fetch` retains NSH's streaming HTTP implementation, checking `network.hosts` or `network.http` for requests and redirect hops. WebSocket supports `ws:` / `wss:`, text and binary messages, event listeners and closing handshakes. A WebSocket handshake is an HTTP GET, so both the global `WebSocket` and the `websocket` module's `connect` use the HTTP grants: `ws` is checked as `http` and `wss` as `https`, using GET (a rule may also list `ws` / `wss` in `schemes`). NSH checks the initial normalized URL before starting the connection. Certificates are verified as `fetch` verifies them; on Android the app's [network security configuration](https://developer.android.com/privacy-and-security/security-config) applies to both. By default it trusts the system's roots and not those the user installed. The native handshake connects to that URL and rejects redirects; browser WebSocket redirects and connection policy are controlled by the browser. Both APIs refuse a URL with credentials or a fragment. Each VM holds at most 32 WebSockets across both APIs, and messages are at most 8 MiB in both.

On native hosts, `connect(url, { headers })` accepts extra handshake headers, including `Cookie` and `Authorization` supplied explicitly by the app. The URL still requires the same network grant. `Proxy-Authorization` and handshake-control headers (`Host`, `Connection`, `Upgrade`, and every `Sec-WebSocket-*` header) are refused with a `TypeError`, as are invalid header names or values. Browsers reject all custom handshake headers.

A URL the app is not granted is refused before any connection starts. The global `WebSocket` reports it as a browser reports a connection that fails: the constructor returns the socket, which then fires `error` and `close` (code 1006, `wasClean` `false`), so the handlers the app sets right after the constructor hear them. The module's `connect` rejects with `ERR_ACCESS_DENIED` (`permission` `"network"`, `resource` the URL). The 33rd WebSocket throws (the constructor) or rejects (`connect`) with `ERR_NSH_QUOTA_EXCEEDED`, and a malformed URL is a `SyntaxError` (the constructor) or a `TypeError` (`connect`).

The global `WebSocket` buffers what is sent until the connection writes it, as a browser's does: up to 8 MiB (`bufferedAmount`) in at most 1,024 messages, so a burst of sends in one turn is queued in order; `send()` past either throws `ERR_NSH_QUOTA_EXCEEDED`, and once the socket is closing, `send()` discards its data, as a browser's does. Its handshake and each write time out after 30 seconds, and closing waits up to 5 seconds for the peer's close frame. Messages are delivered as `message` events as they arrive.

The `websocket` module's `WebSocketConnection` holds at most eight pending operations (reads, writes, close) and at most 8 MiB of writes not sent yet; a `write()` past either rejects with `ERR_NSH_QUOTA_EXCEEDED`, and a message past 8 MiB with a `RangeError` (`code` `ERR_OUT_OF_RANGE`). One `read()` may wait at a time; a second rejects with a `TypeError`. Messages that arrive before they are read wait for the app, and their flow follows its reads: while eight messages or 8 MiB wait unread, the connection stops reading from the network, so the peer's sending waits too, and reading resumes as the app reads. Resolving, connecting and the handshake together, each write and closing time out after 30 seconds.

`read()` resolves the messages in arrival order. Once the connection has closed cleanly (the peer closed it, or the app called `close()`) and every message that came before is read, `read()` resolves `null`, as a `net` socket's does at EOF; `closeCode` and `closeReason` then hold the close frame's code and reason (`null` while the connection is open; 1005 for a close frame without a code, 1006 for a connection that ended without a closing handshake). `read()` rejects only for a failure, after the messages that came before it, with its `code`: `ERR_SOCKET_CLOSED` for a connection that ended without a closing handshake, `ETIMEDOUT`, the OS's code for a socket error, or `EPROTO` for a protocol error (with the HTTP `status` of a refused handshake). `close(code?, reason?)` sends its code (1000, the default, or 3000 to 4999) and reason (at most 123 UTF-8 bytes) in the close frame, as the global `WebSocket`'s `close()` does; a code or reason outside these rejects with a `RangeError` (`code` `ERR_OUT_OF_RANGE`). It discards the messages not read yet and resolves once the peer answers the closing handshake.

```tsx
import { connect } from "websocket";

const socket = await connect("wss://chat.example.com/socket");
await socket.write("hello");
for (let message; (message = await socket.read()) !== null; ) {
  console.log(message);
}
console.log(`closed: ${socket.closeCode} ${socket.closeReason}`);
```

`net.connect({ host, port })` uses only `network.sockets`, a list of exact `"host:port"` destinations (`"[::1]:9000"` for IPv6), checked before DNS lookup. Each entry grants one port on one host; host patterns, `network.hosts` and HTTP grants cover HTTP traffic only, and an app without `"capabilities"` lists its sockets too. The returned `Socket` provides `read(size?)`, `write(text)` and `close()`; reads return `Uint8Array`, or `null` at EOF. Every failure rejects: a destination not granted with `ERR_ACCESS_DENIED` (`permission` `"network"`, `resource` `"host:port"`), the 33rd socket and writes past the 4 MiB that may wait with `ERR_NSH_QUOTA_EXCEEDED`, a read or write past 1 MiB with a `RangeError` (`code` `ERR_OUT_OF_RANGE`); connection and I/O failures reject with Node's `code` (`ECONNREFUSED`, `ENOTFOUND`, `ETIMEDOUT`, `ECONNRESET`, ...) and `syscall`, a connection's also with `address` and `port`, and a write on a closed socket with `ERR_SOCKET_CLOSED` (a read there returns `null`). Connections and I/O have 30-second timeouts, each read/write is limited to 1 MiB, at most 4 MiB of writes may wait to be sent, and `close()` ends pending reads and writes at once. Each VM keeps at most 32 sockets open or connecting. This is a promise-based client socket interface.

Raw TCP uses native hosts. Both WebSocket interfaces use the browser transport in web apps, retaining Rust capability checks and the limits above. Custom browser handshake headers report an explicit unsupported-option error. Browser connection policies also apply. Embedding grants intersect the app's capability declaration.

## WebSocket grant example

This `nsh.json` fragment permits the GET handshake for this `wss` URL, keeping its path and HTTPS scope:

```json
{
  "capabilities": {
    "network": {
      "http": [{
        "host": "chat.example.com",
        "methods": ["GET"],
        "schemes": ["https"],
        "pathPrefix": "/socket"
      }]
    }
  }
}
```

```tsx tabs
const socket = new WebSocket("wss://chat.example.com/socket");
socket.addEventListener("open", () => socket.send("hello"));
socket.addEventListener("message", (event) => console.log(event.data));
```

```rust tabs
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{connect_async, tungstenite::Message};

spawn(async move {
    let _ = background(async {
        let (mut socket, _) = connect_async("wss://chat.example.com/socket").await?;
        socket.send(Message::text("hello")).await?;
        while let Some(message) = socket.next().await {
            log::info!("{}", message?);
        }
        Ok::<_, tokio_tungstenite::tungstenite::Error>(())
    })
    .await;
});
```

## TCP grant example

TCP uses a socket grant: the exact host and port the app connects to.

```json
{
  "capabilities": {
    "network": { "sockets": ["tcp.example.com:9000"] }
  }
}
```

```tsx tabs
import { connect } from "net";

const socket = await connect({ host: "tcp.example.com", port: 9000 });
try {
  await socket.write("hello\n");
  const bytes = await socket.read(1024);
  if (bytes) console.log(new TextDecoder().decode(bytes));
} finally {
  socket.close();
}
```

```rust tabs
use std::{
    io::{Read, Write},
    net::TcpStream,
};

spawn(async move {
    let reply = blocking(|| -> std::io::Result<String> {
        let mut socket = TcpStream::connect(("tcp.example.com", 9000))?;
        socket.write_all(b"hello\n")?;
        let mut bytes = [0; 1024];
        let n = socket.read(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes[..n]).into_owned())
    })
    .await;
    if let Ok(Ok(reply)) = reply {
        log::info!("{reply}");
    }
});
```

## Gallery

Open **Standard APIs** in `examples/gallery` to run file operations, child processes, TCP and both WebSocket interfaces, and inspect host metadata and queued jobs. The utilities action demonstrates buffers, hashing, compression and file URLs. Each action displays its result or error. Files stay in a temporary directory under the gallery's own data directory and are removed after the action. The TCP and WebSocket actions connect to local echo servers on ports 9876 and 9877. On web, file actions exercise OPFS, utilities run in WebAssembly, and both WebSocket actions use browser connections; process and TCP actions display the host's typed platform errors.

Gallery's **AI Chat** uses `process.spawn` to chat through a locally installed Claude or Codex CLI on desktop. Sign in through the CLI in a terminal, then choose the provider in the composer. Replies use the conversation as context; Stop and leaving the screen end the child process. Web and mobile run scripted streaming conversations, including reasoning, tool cards and error recovery.
