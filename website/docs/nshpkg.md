---
title: nshpkg
description: "What signed packages (.nshpkg) are for beyond updates: a closed-source Pro edition of an open-source app, delivered into the same app and woven into its screens, with the extension points, the build, the release and the checks it takes."
order: 5.75
group: start
---

# nshpkg

A signed package (`.nshpkg`) is an app's TSX, built and signed by `nsh publish`. The installed app downloads it,
checks it against the keys it trusts and runs it in place of the code it shipped with. [OTA updates](./ota-updates.md)
are the obvious use: fix a screen without a new app build.

The same mechanism does more. An app can run code its public sources do not contain. That is how you sell a **Pro
edition of an open-source app**:

- The open-source app is complete and useful on its own. Anyone can read, build and change it.
- The Pro code lives in a private repository and never ships as source. Users get it as a signed package.
- Users install one app. Pro is not a second app, a plugin manager or a separate window: its pages appear as tabs,
  menu items and buttons inside the screens they already use.

This page walks through a real app built this way, a desktop tool with a free edition on GitHub and a paid Pro
edition, and shows how each part works.

## What the user sees

1. They install the free app from its releases. Every feature of the free edition works without an account.
2. The title bar has a Pro button. It opens a screen that lists what Pro adds, compares it with the free edition and
   links to the purchase page in the browser.
3. The app downloads the Pro package in the background and restarts into it, signed in or not. From then on the Pro
   pages are part of the app: new tabs in the editor, new tools in the Tools menu, a search button on each item slot.
4. Without a Pro account, those pages open on a demo build, so people can try them before paying. After they buy and
   sign in, the same pages open on their own data.

Nothing is installed twice, and nothing in the free edition depends on Pro being there.

## How it fits together

```text
public repository                         private repository
─────────────────                         ──────────────────
src/…            (the whole app)          the public repository, checked out at a release
src/pro/registry.ts  extension points     + src/pro/index.tsx   registers Pro's parts
src/pro/index.tsx    registerPro() {}     + src/pro/…           Pro's pages and tools
src/pro/Pro.tsx      offer, account,      + worker/             accounts and payments
                     install
        │                                         │
        │ nsh package                             │ nsh publish
        ▼                                         ▼
   the app (free edition)  ◄── downloads ──  pro-<version>.nshpkg (signed)
```

The Pro package is not a small add-on loaded beside the app. It is the **whole app's TSX**, built from the public
sources with Pro's files added. When it runs, it replaces the code the app shipped with, so Pro's parts and the free
app's screens are one program with one state, one theme and one set of components. That is what lets Pro add a tab to
an existing screen instead of opening a screen of its own.

### Extension points in the open-source app

The free app declares where Pro may add things, in a registry module. Each point is a signal holding a list, and the
free screens render whatever is registered:

```tsx
// src/pro/registry.ts (public)
import { type JSX, signal } from "nsh";

export type GroupKey = "analysis" | "trade" | "compare";

export type GroupPage = {
  key: string;
  label: () => string;
  order: number;
  render: () => JSX.Element;
  /** Whether the account cannot open it now: its name then shows a lock. */
  locked?: () => boolean;
};

export type Tool = {
  id: string;
  label: () => string;
  order: number;
  render: (app: { openEditor: () => void }) => JSX.Element;
};

const groups = signal<Record<GroupKey, GroupPage[]>>({ analysis: [], trade: [], compare: [] });
const toolList = signal<Tool[]>([]);

const byOrder = <T extends { order: number }>(list: T[]) => [...list].sort((a, b) => a.order - b.order);

export function registerGroupPage(group: GroupKey, page: GroupPage) {
  groups.update((all) => ({ ...all, [group]: byOrder([...all[group].filter((p) => p.key !== page.key), page]) }));
}
export const groupPages = (group: GroupKey) => groups()[group];

export function registerTool(tool: Tool) {
  toolList.update((all) => byOrder([...all.filter((t) => t.id !== tool.id), tool]));
}
export const tools = () => toolList();
```

The screens read these lists. A tab whose group has no pages is not shown, so the free edition has no empty Pro tabs:

```tsx
// src/editor/BuildEditor.tsx (public)
import { groupPages } from "../pro/registry";

<If when={groupPages("trade").length > 0}>
  <TradeTab pages={groupPages("trade")} />
</If>
```

Choose points that match how the app is used. The real app has about ten: pages in three editor tabs, Tools menu
entries, launcher links, a slot in the editor header, the item search dialog, a demo, and hooks for "the background
service started" and "the user's accounts changed". Pro code also gets a few of the app's actions (open the editor,
open the Pro screen), so its pages can lead back into the free app.

The free edition registers its own pages through the same functions. That keeps the registry honest: if the free app
can use a point, Pro can too, and nobody has to maintain a second path.

### The one file that differs

The free app has a stub that registers nothing:

```tsx
// src/pro/index.tsx (public)
/** Whether this is the Pro edition's code. */
export const IS_PRO = false;

/** Registers Pro's parts: nothing in the free app. */
export function registerPro(): void {}
```

It calls it once, as it starts:

```tsx
// src/App.tsx (public)
import { registerPro } from "./pro";

registerPro();
```

The private repository puts its own `src/pro/index.tsx` in the same place, and that file imports the private modules
and registers them:

```tsx
// src/pro/index.tsx (private)
import { registerGroupPage, registerTool } from "./registry";
import { TradePage } from "./trade/TradePage";
import { PlannerTool } from "./planner/PlannerTool";
import { isPro } from "./account";

export const IS_PRO = true;

export function registerPro() {
  registerGroupPage("trade", {
    key: "weighted-search",
    label: () => "Weighted search",
    order: 10,
    render: () => <TradePage />,
    locked: () => !isPro(),
  });
  registerTool({ id: "planner", label: () => "Planner", order: 20, render: (app) => <PlannerTool app={app} /> });
}
```

Everything else is the public code, unchanged. A Pro build is a checkout of the public repository at a release tag
with the private files copied over it. The public sources never mention the private modules by name, so the public
repository builds and runs on its own.

### Gate features by account, not by package

Every installed copy runs the Pro package, whether the user paid or not. The package decides **what code runs**; the
account decides **what that code opens**. This keeps distribution simple (one package for everyone, no per-user
builds, no license file in the package) and lets the demo work without an account.

The account module asks your server who is signed in and whether they have Pro, and the Pro pages check it:

```tsx
// src/pro/trade/TradePage.tsx (private)
import { isPro } from "../account";
import { DemoBuild } from "../demo";

export function TradePage() {
  return (
    <If when={isPro()} else={<DemoBuild page="trade" />}>
      <WeightedSearch />
    </If>
  );
}
```

Keep the answer for a while so the app works offline. The real app reuses the server's answer for 10 minutes, and
keeps a Pro account's access for 3 days while the server cannot be reached. Store the session token, never the
password. Payment happens on your website, in the browser; the app only signs in and asks again.

> [!NOTE]
> The package is signed, not encrypted. Someone determined can unpack it and read the bundled JS. Closed source here
> means your sources are not published, and the account check runs on your server. Do not put secrets in the package,
> and keep anything that must not be copied (prices, entitlements, paid data) behind the server.

### Rust stays in the app

A package holds TSX only. The app's Rust code, its own crate in `ext/` and the [nshm](./nshm.md) it uses, is
compiled into the installed app ([Signed packages](./signed-packages.md)). For a Pro edition this means:

- Rust that Pro needs ships in the free app. Write it as general building blocks (a parser, a search index, a
  file service) that make sense in the open-source app, and keep the product logic that uses them in Pro's TSX.
- A Pro release cannot need Rust the installed app does not have. Plan Rust changes into the free app's releases, and
  publish the Pro package for the runtime those releases carry ([Which runtimes run a package](./signed-packages.md#which-runtimes-run-a-package)).

## Set up the app

### Keys and nsh.json

Make the keys once and keep the secrets out of both repositories ([Signed packages](./signed-packages.md#keys-two-levels)):

```sh
nsh keygen keys/update      # signs the update manifests
nsh keygen keys/root        # offline: certifies release keys
nsh keygen keys/release     # signs the Pro packages, in the private repository's CI
nsh certify --root keys/root.secret --key keys/release.pub --apps com.example.studio -o keys/release.cert
```

In the public `nsh.json`, trust the root and let the code choose where to look for packages:

```json
{
  "id": "com.example.studio",
  "version": "0.9.0",
  "build": 900000,
  "updater": {
    "github": "example/studio",
    "publicKey": "<contents of keys/update.pub>",
    "packages": {
      "roots": ["<contents of keys/root.pub>"],
      "source": "runtime"
    }
  }
}
```

`"github"` keeps serving the free app's own updates. `"source": "runtime"` lets the code pass the Pro feed's URL at
each check ([A feed chosen at run time](./ota-updates.md#a-feed-chosen-at-run-time)). The public keys are safe to
publish: they only let the app check signatures. Whoever forks the open-source app and builds it with their own keys
gets their own app, which will not run your packages, and yours will not run theirs.

### Build numbers

A package runs only when its build is higher than the app's own `build`. Leave room for Pro between app releases:
give each app release `version × 1000` (0.9.0 is 900000) and each Pro package of that version a build from 900001 to
900999. A Pro fix for 0.9.0 is then 900002, and the next app release, 0.9.1 (901000), starts above every Pro package
of 0.9.0, so the user downloads the matching Pro package again ([Build numbers](./ota-updates.md#build-numbers)).

### Find, download and start Pro

Publish each Pro package with its manifest at a URL derived from the app's version, so a free app always finds the
Pro package built from the same sources:

```tsx
// src/pro/Pro.tsx (public)
import { checkForPackage, downloadPackage, restartToPackage, runningPackage, shellInfo } from "nsh/updater";
import { IS_PRO } from "./index";

const proManifestUrl = (version: string) =>
  `https://github.com/example/studio/releases/download/pro-v${encodeURIComponent(version)}/latest.json`;

const findPro = () => checkForPackage({ url: proManifestUrl(shellInfo().version ?? "") });

/** Once a run: download a newer Pro package for this version, to run from the next start. */
export async function checkProInBackground() {
  if (!shellInfo().packages) return; // a development run, or an app built without packages
  const found = await findPro();
  if (found) await downloadPackage();
}

/** The Pro screen's Install / Update button. */
export async function installPro() {
  if (await findPro()) {
    await downloadPackage();
    await restartToPackage(); // desktops; on iOS and Android Pro runs from the next cold start
  }
}

/** For the Pro screen: the version of Pro running, or null in the free edition. */
export const runningPro = () => (IS_PRO ? runningPackage() : null);
```

Two details from the real app:

- The updater runs one operation at a time, and the free app's own update check starts with the app too. Retry a Pro
  check that fails with "already in progress" a few seconds later instead of reporting it.
- Updating the free app installs a new app with a higher build, so the Pro package it had is no longer newer and stops
  running. The background check at the next start finds the Pro package of the new version and brings Pro back.

### Pro from the first start

The real app also ships the Pro package of its version beside the program in each release, and installs it at the
first start through the same `checkForPackage` and `downloadPackage` path, from a manifest the app serves on a loopback
address. The package still goes through every signature check, and a new install opens on the Pro pages without
waiting for a download. Remember which build you installed this way, so a package that fails to start is not installed
again at every start.

## Release

Publish Pro **before** the app release it belongs to:

1. Raise `version` and `build` in the public repository and push it.
2. In the private repository's CI: check out the public repository at that commit, copy the private files over it,
   run the tests, and publish:

   ```sh
   nsh publish App.tsx --key keys/release.secret --cert keys/release.cert --build 900001 --source-map file
   ```

   `--source-map file` keeps the source map, which holds your original sources, out of the package. Keep it privately
   to map error reports with `nsh symbolicate` ([Errors from published packages](./signed-packages.md#errors-from-published-packages)).
3. Upload the package and its signed manifest to the Pro feed (here a prerelease `pro-v0.9.0` of the public
   repository: prereleases are never "latest", so the free app's own update check ignores them).
4. Tag the public release. Its workflow can download the Pro package of that version, check that the manifest names
   it, its hash and a build of that version, and ship it beside the program.

If Pro is not ready, the app release ships without it and every installed copy picks Pro up once it is published.
Pro fixes between app releases are only steps 2 and 3, with the next build number.

## Other uses of the same pattern

A Pro edition is one case of "the installed app runs code it did not ship with". The same pieces cover:

- **Fixes and features after release**: [OTA updates](./ota-updates.md) of the app's own screens, with a trial run
  and rollback.
- **Editions for customers**: an enterprise build with extra pages for one company, published under its own feed URL.
- **Early access**: a beta feed that some users opt into from settings, using the same runtime source.
- **Mini apps**: a host app that runs other teams' apps, each sandboxed by its declared
  [capabilities](./sandbox-and-capabilities.md) and signed under its own app id.

## Checklist

- The free edition is complete: build and use it from the public repository alone, with no Pro files.
- Every point where Pro adds UI is a registry the free app also uses; screens hide what has nothing registered.
- The private repository only adds files; it does not patch the public ones.
- Access is decided by the account on your server; the package has no secrets.
- Rust Pro needs is in the free app's release, and each Pro package targets that release's runtime.
- Each Pro package's build sits between its app release and the next one.
- `nsh verify --root keys/root.pub` passes before the package is uploaded.

## See also

- [Signed packages](./signed-packages.md): keys, certificates, verification and revocation
- [OTA updates](./ota-updates.md): the updater that downloads, tries and rolls back packages
- [Sandbox and capabilities](./sandbox-and-capabilities.md): what a package may do
- [nshm](./nshm.md): the Rust that ships with the app
