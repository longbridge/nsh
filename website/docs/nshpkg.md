---
title: nshpkg
description: "nshpkg lets a whole app, or part of its features, be updated and embedded as a plugin: how to develop and integrate it, how the app picks it up and rolls back, and what else it delivers: features after release, beta and customer editions, and a closed-source Pro edition of an open-source app."
order: 5.75
group: start
---

# nshpkg

An nshpkg (`.nshpkg`) lets a whole app, or part of its features, be updated and embedded as a plugin. It holds the
app's TSX, built by `nsh publish`. The installed app downloads it, verifies its signature against the keys it trusts,
and runs it in place of the code it shipped with or embeds it as a module. Its most common use is **dynamic OTA
updates**: ship a fix or a new screen to every installed copy, iOS and Android included, without a new app build or a
store review.

This page covers what goes into a package, how to develop for it, how to wire it into an app and a release, and then
the other things the same mechanism delivers. [OTA updates](./ota-updates.md) is the full reference for each step.

## What a package carries

A package holds what `nsh publish` builds from the app's TSX: its code, the images and fonts it imports, and the
capabilities it declares. Everything else belongs to the installed app.

| Change | Package | New app build |
| --- | --- | --- |
| Screens, logic, styles, imported images and fonts (TSX) | Yes | |
| The app's Rust code: its crate in `ext/` and the [nshm](./nshm.md) it uses | | Yes |
| A newer NSH runtime the TSX needs | | Yes |
| Name, icon, URL schemes, permissions, platform keys in `nsh.json` | | Yes |
| More [capabilities](./sandbox-and-capabilities.md) than the installed app declares | | Yes |

Most day-to-day work is TSX, so most releases can be packages. Plan Rust and runtime changes into app builds, and keep
the TSX that uses them in packages.

On macOS, Windows and Linux the app can restart into a downloaded package at once. On iOS and Android the package runs
from the next cold start. On the Web a deploy already updates the app, so there is nothing to do.

## Develop

A package is not a separate project. You write the app as usual, with `nsh dev` and its hot reload, and the same
sources become either an app build (`nsh package`) or a package (`nsh publish`). A few habits keep packages safe:

- **Target the runtime in the field.** Each package records the lowest NSH runtime it needs (`minRuntime`), by default
  the `nsh` that published it, and older apps are not offered it. Publish with the `nsh` version the installed apps were
  built with, or pass `--min-runtime` when the TSX only uses what that runtime has
  ([Which runtimes run a package](./signed-packages.md#which-runtimes-run-a-package)).
- **Check before using new Rust.** When a screen needs Rust that only newer app builds have, check `shellInfo()`
  (the installed app's version and build) and fall back or offer the app update.
- **One build counter.** `build` in `nsh.json` counts both app builds and packages. A package runs only when its build
  is higher than the installed app's, so raise it for every release of either ([Build numbers](./ota-updates.md#build-numbers)).
- **Make the first frame cheap and safe.** A new package runs on trial: if its code fails to load, it is deleted and
  the app goes back to what it ran before. Avoid top-level work that can throw.

## Integrate

### Keys

Make the keys once and keep every `.secret` out of the repository ([Signing and verification](./signed-packages.md#keys-two-levels)):

```sh
nsh keygen keys/root      # the app trusts it; keep keys/root.secret offline
nsh keygen keys/release   # signs the packages, in CI
nsh keygen keys/update    # signs the manifest, in CI
nsh certify --root keys/root.secret --key keys/release.pub --apps com.example.studio -o keys/release.cert
```

The app trusts only the root. A new release key or certificate therefore needs no app update.

### nsh.json

```json
{
  "id": "com.example.studio",
  "version": "1.2.0",
  "build": 12,
  "updater": {
    "github": "example/studio",
    "publicKey": "<contents of keys/update.pub>",
    "packages": { "roots": ["<contents of keys/root.pub>"] }
  }
}
```

`nsh package` writes this into the app, so only builds made with it take packages: ship one such build before the
first OTA release. Add `"source": "runtime"` under `packages` when the code picks the feed's URL at run time, for
example per server or per edition ([A feed chosen at run time](./ota-updates.md#a-feed-chosen-at-run-time)).

### Check, download, restart

Four functions of [`nsh/updater`](../modules/nsh-updater.md#ota-updates) do the work. Call this once the app has
started:

```tsx
// src/updates.ts
import { signal } from "nsh";
import { isAvailable as canRestart } from "nsh/desktop";
import { checkForPackage, downloadPackage, restartToPackage } from "nsh/updater";

/** A package is downloaded and the app can restart into it (the desktops). */
export const packageReady = signal(false);

export async function checkForUpdates() {
  try {
    if (await checkForPackage()) {
      await downloadPackage();
      packageReady.set(canRestart); // iOS and Android: it runs from the next cold start
    }
  } catch (error) {
    console.warn("update check failed:", error); // the next check tries again
  }
}

export const restart = () => restartToPackage();
```

Show a small "A new version is ready" banner with a Restart button while `packageReady()` is true. A user who ignores
it gets the package the next time they open the app. `runningPackage()` reports the package's version and build for an
About screen or error reports. The updater runs one operation at a time, so retry a call that fails with "already in
progress" a little later.

### Publish

Raise `version` and `build`, then publish the package and a signed manifest:

```sh
nsh publish --key keys/release.secret --cert keys/release.cert -o dist/com.example.studio-13.nshpkg
nsh update-manifest --package dist/com.example.studio-13.nshpkg --notes CHANGES.md --key keys/update.secret -o dist \
  --base-url "https://github.com/example/studio/releases/download/v1.2.1"
gh release create v1.2.1 dist/com.example.studio-13.nshpkg dist/latest.json dist/latest.json.sig --notes-file CHANGES.md
```

In practice this runs in CI on a tag; [From GitHub Actions](./ota-updates.md#from-github-actions) has a complete
workflow. Add `--source-map file` to keep the source map out of the package and map error reports later with
`nsh symbolicate`. On your own host, upload the package first and the manifest last.

### Try it locally

Package and install the app, change some TSX, raise `build`, publish to `next.nshpkg`, check it with
`nsh verify next.nshpkg --root keys/root.pub`, and copy it into the app's `updates` directory. The next start runs it
([Try it locally](./ota-updates.md#try-it-locally)).

### What happens on the device

A downloaded package is verified again at the next start and runs on trial. Once it has run 10 seconds past its first
frame it becomes the current code; if it fails to load, it is deleted and the app starts what it ran before. An
accepted build also raises the floor, so an older package cannot be made to run again. To pull a bad release, publish
a newer build with the fix, and [revoke](./signed-packages.md#revoke-keys-and-packages) the bad one if needed.

## Beyond fixes: delivering features

A package is the whole app's TSX, not a patch beside it. Once OTA is in place, the same pipeline can deliver more than
fixes:

- **Features after release.** Ship a new screen or tool the week it is ready, instead of waiting for the next store
  release.
- **Beta and early access.** A settings switch points the runtime feed at a beta URL; only users who opt in get those
  packages.
- **Customer editions.** An enterprise build with extra pages for one company, published under its own feed.
- **Mini apps.** A host app runs other teams' apps, each limited by its declared
  [capabilities](./sandbox-and-capabilities.md) and signed under its own app id.
- **A Pro edition of an open-source app**, described below.

### Example: a Pro edition of an open-source app

This is a real pattern, from a desktop tool with a free edition on GitHub and a paid Pro edition:

- The open-source app is complete and useful on its own. Anyone can read, build and change it.
- The Pro code lives in a private repository and ships only as an nshpkg.
- Users install one app. Pro pages appear as tabs, menu items and buttons inside the screens they already use.

Because the package replaces the app's TSX, Pro and the free screens are one program with one state, one theme and
one set of components. That is what lets Pro add a tab to an existing screen instead of opening a window of its own.

```text
public repository                         private repository
─────────────────                         ──────────────────
src/…            (the whole app)          the public repository, checked out at a release
src/pro/registry.ts  extension points     + src/pro/index.tsx   registers Pro's parts
src/pro/index.tsx    registerPro() {}     + src/pro/…           Pro's pages and tools
        │ nsh package                             │ nsh publish
        ▼                                         ▼
   the app (free edition)  ◄── downloads ──  pro-<version>.nshpkg (signed)
```

**Extension points.** The free app declares where Pro may add things, in a registry of signals that its screens
render. A tab with nothing registered is hidden, so the free edition has no empty Pro tabs:

```tsx
// src/pro/registry.ts (public)
import { type JSX, signal } from "nsh";

export type Tool = { id: string; label: () => string; order: number; render: () => JSX.Element };

const toolList = signal<Tool[]>([]);

export function registerTool(tool: Tool) {
  toolList.update((all) => [...all.filter((t) => t.id !== tool.id), tool].sort((a, b) => a.order - b.order));
}
export const tools = () => toolList();
```

The real app has about ten such points: pages in editor tabs, Tools menu entries, a slot in the editor header, the
search dialog, and hooks for app events. The free edition registers its own pages through the same functions, so
every point stays in use and there is no second path to maintain.

**One file differs.** The public `src/pro/index.tsx` is a stub, `export function registerPro(): void {}`, which
`App.tsx` calls once at start. The private repository replaces only that file, importing its own modules and
registering them. A Pro build is the public repository at a release tag with the private files copied over it.

**Gate by account, not by package.** Every installed copy can run the Pro package; the account decides what its pages
open. Without Pro they open on a demo, so people can try before paying:

```tsx
// src/pro/planner/PlannerTool.tsx (private)
export function PlannerTool() {
  return (
    <If when={isPro()} else={<Demo page="planner" />}>
      <Planner />
    </If>
  );
}
```

`isPro()` asks your server and caches the answer for a while so the app works offline. Payment happens on your
website; the app only signs in.

> [!NOTE]
> A package is signed, not encrypted. Someone determined can unpack it and read the bundled JS. Closed source here
> means your sources are not published and entitlements are decided on your server. Keep secrets and paid data
> behind the server.

**Feed and build numbers.** The app uses `"source": "runtime"` and looks for Pro at a URL derived from its own version
(for example a prerelease `pro-v0.9.0`, which the free app's own update check ignores), so it always finds the Pro
package built from the same sources. App releases take builds `version × 1000` (0.9.0 is 900000) and Pro packages of
that version 900001 to 900999, so Pro fixes fit between app releases and the next app release starts above them.

**Release order.** Publish the Pro package before the app release it belongs to. The app release can then ship it
beside the program and install it at first start, through the same signature checks, so a new install opens on the
Pro pages at once. Rust that Pro needs ships in the free app, written as general building blocks; the product logic
stays in Pro's TSX.

## Checklist

- The installed app was built with `"packages": { "roots" }`, and `checkForUpdates()` runs after start.
- Every `.secret` is in CI secrets or offline, never in a repository; `root.secret` stays offline.
- Each release raises `build`, and packages target the runtime of the apps in the field.
- `nsh verify --root keys/root.pub` passes before a package is uploaded.
- Changes to Rust, the runtime or app metadata go out as app builds.
- For a Pro edition: the free app builds and runs from the public repository alone, and access is decided on the server.

## See also

- [OTA updates](./ota-updates.md): keys, releases from CI, the in-app flow, trial runs and rollback
- [Signing and verification](./signed-packages.md): keys, certificates, verification and revocation for nshpkg
- [App updates](./app-updates.md): updating the whole app
- [Sandbox and capabilities](./sandbox-and-capabilities.md): what a package may do
- [nshm](./nshm.md): the Rust that ships with the app
