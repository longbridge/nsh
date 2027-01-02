---
title: Trying nshs
description: The experimental --nshs flag runs an app's TypeScript on nshs in place of QuickJS - why it is here, how to run, test and package an app with it, and what does not work yet.
order: 80
group: tools
---

# Trying nshs

[nshs](https://crates.io/crates/nshs) is a TypeScript runtime made for NSH. It checks the types of your app, compiles the TypeScript and runs it. With the `--nshs` flag, an app runs on nshs in place of QuickJS.

> **Experimental.** We, the NSH team, added `--nshs` to try nshs in our own apps. QuickJS stays the default engine and the one to ship your apps with. `--nshs` can change or go away in any release.

You can try it too. Your components, signals and styles stay the same, and nothing changes for an app until you pass the flag.

## Run an app

```sh
nsh run --nshs
```

The command says which engine is on when it starts, and again when the app connects:

```text
→ nshs mode (experimental): the app runs on nshs, not QuickJS
• macOS connected, build 1, nshs 0.0.1
```

In the app, [`runtimeInfo()`](../modules/nsh.md#runtimeinfo) from `nsh` reports the same: its `engine` is `"nshs"` or `"quickjs"`.

Hot reload works as it does on QuickJS. To go back to QuickJS, run the command without the flag.

## Commands

| Command | With `--nshs` |
|---|---|
| `nsh run`, `nsh dev` | Runs the app on nshs. |
| `nsh test` | Runs the test files and the apps they open on nshs. |
| `nsh package` | Packages the app with a runner that has nshs in place of QuickJS. An app with Rust crates of its own needs the nightly (`nsh upgrade nightly`), any other an NSH checkout, which builds the runner. |
| `nsh publish` | Publishes an update or an extension for an app packaged with `--nshs`. |
| `nsh build` | Checks the app's types with nshs first. The output is still a JavaScript bundle. |

## Platforms

| Platform | How the app runs |
|---|---|
| macOS, Windows, Linux, Android, the terminal | Compiled to native code while it runs. Windows has not been tested yet. |
| Android on 32-bit ARM (`armeabi-v7a`) | Not supported: `nsh run --nshs` refuses such a device, and `nsh package --nshs` builds for `arm64-v8a` by default. Apps on QuickJS run there. |
| iOS | Interpreted: iOS does not let apps make native code. |
| Web | nshs only checks the types. The browser's engine runs the app. |

## What does not work yet

- npm packages that ship only JavaScript, and `.js` or `.jsx` modules of your app. nshs needs the TypeScript sources.
- `eval`, `new Function`, `Proxy` and decorators.
- Changing a prototype while the app runs, such as `Array.prototype.last = …` or `Reflect.setPrototypeOf`.
- Parameters and properties with no type (implicit `any`).
- Reading files over 64 MiB: `fs.readFile` rejects with the code `ERR_FS_FILE_TOO_LARGE` while the app runs.

nshs reports the others when it compiles the app, with the place in your source. If an app runs on QuickJS and fails on nshs for another reason, please [open an issue](https://github.com/longbridge/nsh/issues).
