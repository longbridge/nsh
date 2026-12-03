---
title: nshpkg
description: "nshpkg 是把应用的 TSX 打成的包，已安装的应用下载后运行：不发新的应用构建就更新 TSX，或在发布后给应用加载新功能。怎样构建、集成、测试和回滚，以及开源应用闭源 Pro 版等例子。"
order: 5.75
group: start
---

# nshpkg

nshpkg（`.nshpkg`）是 `nsh publish` 把应用的 TSX 构建成的一个文件。已安装的应用下载后运行它：可以替换随应用发布的 TSX，用来更新应用；也可以和原有 TSX 一起运行，给应用加上发布时没有的功能。运行前，应用会用自己信任的密钥校验它的签名。

最常见的用途是 **OTA 更新**：不发新的应用构建、不等商店审核，就能把修复或新页面推到每一份已安装的应用上，iOS 和 Android 也一样。

本文先讲包里有什么、怎样为它开发、怎样接入应用和发布流程，再讲同一机制还能下发什么。每一步的完整说明见 [OTA 更新](./ota-updates.md)。

## 包里有什么

包里是 `nsh publish` 从应用 TSX 构建出的内容：代码、代码导入的图片和字体，以及声明的能力。其余部分属于已安装的应用。

| 改动 | 包 | 新的应用构建 |
| --- | --- | --- |
| 页面、逻辑、样式、导入的图片和字体（TSX） | 是 | |
| 应用的 Rust 代码：`ext/` 里的 crate 和用到的 [nshm](./nshm.md) | | 是 |
| TSX 需要更新的 NSH 运行时 | | 是 |
| 名称、图标、URL scheme、权限、`nsh.json` 里的平台配置 | | 是 |
| 超出已安装应用声明的[能力](./sandbox-and-capabilities.md) | | 是 |

日常开发大多改 TSX，所以大多数发布都可以走包。Rust 和运行时的改动排进应用构建，用到它们的 TSX 再通过包下发。

在 macOS、Windows 和 Linux 上，应用下载完可以立即重启进入新包；在 iOS 和 Android 上，包从下次冷启动开始运行。Web 上部署本身就会更新应用，不需要包。

## 开发

包不是单独的项目。照常用 `nsh dev` 和热重载开发应用，同一份源码既能构建成应用（`nsh package`），也能发布成包（`nsh publish`）。几个习惯能让包更安全：

- **按线上应用的运行时发布。** 每个包都记录运行它所需的最低 NSH 运行时（`minRuntime`），默认是发布它的 `nsh` 版本，更旧的应用收不到它。用构建线上应用时的 `nsh` 版本发布；TSX 只用到那个运行时已有的能力时，也可以传 `--min-runtime`（[哪些运行时能运行包](./signed-packages.md#哪些运行时能运行包)）。
- **用新的 Rust 前先检查。** 某个页面依赖只有新应用构建才有的 Rust 时，先看 `shellInfo()`（已安装应用的版本和构建号），不满足就降级或提示更新应用。
- **只有一个构建号。** `nsh.json` 里的 `build` 同时给应用构建和包计数。包的 build 必须高于已安装应用的 build 才会运行，所以每次发布应用或包都要加一（[构建号](./ota-updates.md#构建号)）。
- **首帧保持简单可靠。** 新包会先试运行：代码加载失败就被删除，应用回到之前运行的版本。避免在模块顶层做可能抛错的事。

## 集成

### 密钥

密钥只需生成一次，所有 `.secret` 都不进仓库（[签名与校验](./signed-packages.md#密钥两个层级)）：

```sh
nsh keygen keys/root      # 应用信任它；keys/root.secret 离线保存
nsh keygen keys/release   # 在 CI 里给包签名
nsh keygen keys/update    # 在 CI 里给 manifest 签名
nsh certify --root keys/root.secret --key keys/release.pub --apps com.example.studio -o keys/release.cert
```

应用只信任根密钥，所以更换发布密钥或证书不需要更新应用。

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

`nsh package` 会把这些写进应用，所以只有用这份配置构建的应用才能接收包：第一次 OTA 发布前，先发一版这样的应用。如果代码要在运行时决定更新源的 URL（比如按服务器或按版本），在 `packages` 下加 `"source": "runtime"`（[运行时指定的更新源](./ota-updates.md#运行时指定的更新源)）。

### 检查、下载、重启

[`nsh/updater`](../modules/nsh-updater.md#ota-updates) 的四个函数完成这些工作。应用启动后调用一次：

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

`packageReady()` 为 true 时显示一条「新版本已就绪」的提示和重启按钮。用户不重启，下次打开应用时也会运行新包。`runningPackage()` 返回当前包的版本和构建号，可用于关于页面或错误报告。更新器同一时间只执行一个操作，遇到 "already in progress" 稍后重试即可。

### 发布

提高 `version` 和 `build`，然后发布包和签名的 manifest：

```sh
nsh publish --key keys/release.secret --cert keys/release.cert -o dist/com.example.studio-13.nshpkg
nsh update-manifest --package dist/com.example.studio-13.nshpkg --notes CHANGES.md --key keys/update.secret -o dist \
  --base-url "https://github.com/example/studio/releases/download/v1.2.1"
gh release create v1.2.1 dist/com.example.studio-13.nshpkg dist/latest.json dist/latest.json.sig --notes-file CHANGES.md
```

实际项目里这一步在 CI 中随 tag 运行，完整 workflow 见[从 GitHub Actions 发布](./ota-updates.md#从-github-actions-发布)。加上 `--source-map file` 可以把 source map 留在包外，之后用 `nsh symbolicate` 还原错误报告。用自己的服务器时，先上传包，最后上传 manifest。

### 在本机试用

打包并安装应用，改一点 TSX，提高 `build`，发布成 `next.nshpkg`，用 `nsh verify next.nshpkg --root keys/root.pub` 校验，再复制到应用的 `updates` 目录。下次启动就会运行它（[在本机试用](./ota-updates.md#在本机试用)）。

### 设备上会发生什么

下载的包在下次启动时再校验一次，然后试运行。首帧之后正常运行 10 秒就成为当前代码；加载失败就被删除，应用启动之前运行的版本。被接受的构建号还会抬高下限，旧包不能再被运行。要撤回有问题的版本，就发布一个修复后的新构建，必要时[吊销](./signed-packages.md#吊销密钥和包)有问题的包。

## 不只是修复：下发功能

包是整个应用的 TSX，而不是挂在旁边的补丁。OTA 接好之后，同一条流水线能下发的不只是修复：

- **发布后的新功能。** 新页面或工具做好就推，不用等下一次商店发布。
- **Beta 和抢先体验。** 设置里的开关把运行时更新源指向 Beta 地址，只有主动加入的用户收到这些包。
- **客户定制版。** 给某家企业加几个页面，用单独的更新源发布。
- **小程序。** 宿主应用运行其他团队的应用，每个应用受自己声明的[能力](./sandbox-and-capabilities.md)限制，并用自己的应用 id 签名。
- **开源应用的 Pro 版**，见下文。

### 案例：开源应用的 Pro 版

这是一个真实做法，来自一个桌面工具：免费版在 GitHub 开源，另有付费 Pro 版。

- 开源应用本身完整可用，任何人都能阅读、构建和修改。
- Pro 代码放在私有仓库，只以 nshpkg 的形式下发。
- 用户只装一个应用。Pro 的页面以标签页、菜单项和按钮的形式出现在他们已经在用的界面里。

包替换的是应用的 TSX，所以 Pro 和免费版界面是同一个程序，共用状态、主题和组件。正因如此，Pro 才能在已有界面里加一个标签页，而不是另开一个窗口。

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

**扩展点。** 免费版用一个由 signal 组成的注册表声明 Pro 可以加东西的位置，界面渲染注册表里的内容。没有注册内容的标签页不显示，所以免费版里没有空的 Pro 标签页：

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

这个应用有十个左右这样的扩展点：编辑器标签页里的页面、Tools 菜单项、编辑器顶部的一个位置、搜索对话框，以及应用事件的钩子。免费版自己的页面也通过同样的函数注册，每个扩展点都有人用，不需要维护第二条路径。

**只有一个文件不同。** 公开仓库的 `src/pro/index.tsx` 是空实现 `export function registerPro(): void {}`，由 `App.tsx` 在启动时调用一次。私有仓库只替换这个文件，在里面导入自己的模块并注册。Pro 构建就是公开仓库某个发布 tag 的代码，再覆盖上私有文件。

**按账号控制，而不是按包。** 每一份安装都可以运行 Pro 包；账号决定页面打开什么。没有 Pro 时打开演示数据，用户可以先试再买：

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

`isPro()` 向你的服务器查询，并把结果缓存一段时间，让应用离线也能用。付款在网站上完成，应用里只登录。

> [!NOTE]
> 包只签名，不加密。有心人可以解开它读到打包后的 JS。这里的闭源是指不公开源码，权益由服务器判定。密钥和付费数据都要留在服务器后面。

**更新源和构建号。** 应用使用 `"source": "runtime"`，按自己的版本号拼出 Pro 的地址（例如 prerelease `pro-v0.9.0`，免费版自己的更新检查会忽略它），因此总能找到用同一份源码构建的 Pro 包。应用版本的 build 取 `version × 1000`（0.9.0 是 900000），该版本的 Pro 包取 900001 到 900999：Pro 修复能排在两次应用发布之间，下一个应用版本又高于它们。

**发布顺序。** 先发布 Pro 包，再发布它对应的应用版本。应用版本可以把 Pro 包随程序一起分发，首次启动时经过同样的签名校验安装，新用户一打开就是 Pro 页面。Pro 需要的 Rust 随免费版发布，写成通用的基础能力；产品逻辑留在 Pro 的 TSX 里。

## 检查清单

- 已安装的应用用 `"packages": { "roots" }` 构建，启动后会调用 `checkForUpdates()`。
- 所有 `.secret` 都放在 CI secrets 或离线保存，不进任何仓库；`root.secret` 始终离线。
- 每次发布都提高 `build`，包按线上应用的运行时发布。
- 上传前 `nsh verify --root keys/root.pub` 通过。
- Rust、运行时或应用元数据的改动通过应用构建发布。
- 做 Pro 版时：免费版只用公开仓库就能构建运行，访问权限由服务器决定。

## 另请参阅

- [OTA 更新](./ota-updates.md)：密钥、CI 发布、应用内流程、试运行和回滚
- [签名与校验](./signed-packages.md)：nshpkg 的密钥、证书、校验和吊销
- [应用更新](./app-updates.md)：更新整个应用
- [沙箱与能力](./sandbox-and-capabilities.md)：包能做什么
- [nshm](./nshm.md)：随应用发布的 Rust
