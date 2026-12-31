<div align="center">

<a href="https://nsh.dev">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://nsh.dev/versions/main/brand/nsh-logo-on-dark.png">
    <img width="128" alt="Native Shell logo" src="https://nsh.dev/versions/main/brand/nsh-logo-on-light.png">
  </picture>
</a>

<h1>Native Shell</h1>

<p><strong>Build once, native everywhere.</strong></p>

<p>
  <a href="https://nsh.dev">Website</a> ·
  <a href="https://nsh.dev/docs/getting-started">Getting started</a> ·
  <a href="https://nsh.dev/elements">Components</a> ·
  <a href="https://discord.gg/TZ6pvjYaR">Discord</a> ·
  <a href="https://x.com/native_shell">X</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://nsh.dev/versions/main/brand/nsh-banner-dark.png">
  <img width="1200" alt="Native Shell: Build once, native everywhere" src="https://nsh.dev/versions/main/brand/nsh-banner-light.png">
</picture>

</div>

Native Shell is a native UI framework with a Rust core. Write your app once in TSX and ship it to iOS, Android,
macOS, Windows, Linux and the web. The design is your own, and the interaction is each system's.

## Install

macOS and Linux:

```sh
curl -fsSL https://nsh.dev/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://nsh.dev/install.ps1 | iex
```

<details>
<summary>Homebrew, Scoop, mise and MacPorts</summary>

```sh
brew install longbridge/tap/nsh    # Homebrew
scoop install nsh                  # Scoop
mise use nsh                       # mise
sudo port install native-shell     # MacPorts
```

</details>

The [installation guide](https://nsh.dev/docs/installation) covers nightly builds and what each platform needs.

## Your first app

Create an app and open it in a native window:

```sh
nsh init my-app
cd my-app
nsh run
```

Save a change to `App.tsx` and the running app updates, keeping its state:

```tsx
import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

function App() {
  const count = signal(0);
  return (
    <View class="flex-1 items-center justify-center gap-4 bg-background">
      <Text class="text-3xl font-semibold text-foreground">{count()}</Text>
      <View
        role="button"
        class="rounded-lg bg-primary px-5 py-3 active:bg-primary/90"
        onPress={() => count.update((c) => c + 1)}
      >
        <Text class="text-lg text-primary-foreground">Tap</Text>
      </View>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
```

Run the same app somewhere else, then package it:

```sh
nsh run --target ios
nsh run --target android
nsh package App.tsx --target macos
```

## Features

- **Native behavior.** Input methods, autofill, text selection, scrolling, back gestures and screen readers work the
  way people know from their own device. A menu is a popup on the desktop and a sheet on a phone.
- **Your own design.** Style with [Tailwind classes](https://nsh.dev/docs/tailwind) and share one design across
  phones and desktops. Add `ios:` or `android:` where one platform should differ.
- **More than 60 headless UI components.** Buttons, dialogs, data tables, charts, a code editor and a terminal
  [come with](https://nsh.dev/elements) interaction, keyboard use and accessibility. You decide how they look.
- **Motion and shaders.** [Springs, gestures that follow the finger](https://nsh.dev/docs/animation) and
  [GPU shaders](https://nsh.dev/elements/shader) are built in.
- **Rust when you need it.** Move heavy computation into a [Rust extension](https://nsh.dev/docs/nshm), or
  [write the whole app in Rust](https://nsh.dev/docs/rust).
- **Fits the app you have.** [Embed](https://nsh.dev/docs/embedding) one screen, tab or card in an existing native app.
- **Updates after release.** Deliver new TSX screens as [signed packages](https://nsh.dev/docs/signed-packages). They
  run in a [sandbox](https://nsh.dev/docs/sandbox-and-capabilities) with only the capabilities you grant, which also
  suits plugins and interfaces written by AI.
- **One tool.** The `nsh` command creates, runs, tests and packages your app. A TSX app needs no Rust toolchain.

## Performance

Layout, drawing, animation and state updates all run in Rust. The same small counter app, next to a window written
directly in AppKit on a Mac mini (M6):

| | Native Shell | AppKit |
|---|---|---|
| Window on screen | 146–165 ms | 132–139 ms |
| Memory at rest | 26.5 MB | 18.8 MB |
| CPU at rest | 0% | 0% |

See the [performance report](https://nsh.dev/docs/performance-report) for other platforms and how to reproduce the
numbers.

## Platforms

| Platform | Requires |
|---|---|
| [iOS](https://nsh.dev/docs/ios) | iOS 15 or later |
| [Android](https://nsh.dev/docs/android) | Android 8 or later |
| [macOS](https://nsh.dev/docs/macos) | macOS 14 or later |
| [Windows](https://nsh.dev/docs/windows) | Windows 10 1809 or later |
| [Linux](https://nsh.dev/docs/linux) | GTK 4.14 or later |
| [Web](https://nsh.dev/docs/web) | Modern browsers |

Native Shell also runs [in a terminal](https://nsh.dev/docs/tui) and
[inside GPUI apps](https://nsh.dev/docs/gpui).

## Examples

| Example | What it shows |
|---|---|
| [Gallery](examples/gallery) | A tour of components, gestures, animation, text and media |
| [Tasks](examples/tasks) | A small, complete app with pages, a store and tests |
| [Hopper](examples/hopper) | A dark dashboard with interactive charts |
| [Desktop](examples/desktop) | A desktop app with its own title bar and menus |
| [Rust extension](examples/rust-exports) | A TSX app that uses its own Rust code |
| [Tasks in Rust](examples/tasks-rs) | The Tasks app written only in Rust |
| Embedding: [iOS](examples/embed-ios), [Android](examples/embed-android) | Native Shell inside an existing app |

## Build with AI

Install the skills so Claude Code, Codex, Cursor and other coding agents know how to build and design Native Shell
apps:

```sh
npx skills add longbridge/nsh
```

Agents can also read the docs through [llms.txt](https://nsh.dev/llms.txt) or the
[MCP server](https://nsh.dev/docs/mcp).

## License

[Apache License 2.0](LICENSE-APACHE)
