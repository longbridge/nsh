---
title: nshpkg
description: "签名包（.nshpkg）在更新之外的用途：为开源应用提供闭源的 Pro 版，下发到同一个应用里并融入它的界面；包括扩展点、构建、发布和需要的检查。"
order: 5.75
group: start
---

# nshpkg

签名包（`.nshpkg`）是应用的 TSX，由 `nsh publish` 构建并签名。已安装的应用下载它，用自己信任的密钥校验，然后用它替换随应用发布的代码运行。最直接的用途是 [OTA 更新](./ota-updates.md)：不发新的应用构建，也能修好一个页面。

同一套机制还能做更多事。应用可以运行公开源码里没有的代码，这就是给**开源应用做收费 Pro 版**的方法：

- 开源应用本身完整可用。任何人都能阅读、构建和修改它。
- Pro 代码放在私有仓库，从不以源码形式发布。用户拿到的是签名包。
- 用户只装一个应用。Pro 不是第二个应用，不是插件管理器，也不是单独的窗口：它的页面以标签页、菜单项和按钮的形式，出现在用户已经在用的界面里。

本文以一个这样做的真实应用为例：一个桌面工具，免费版开源在 GitHub 上，另有付费 Pro 版。下面逐一说明各部分如何实现。

## 用户看到什么

1. 用户从 Release 安装免费版。免费版的所有功能不需要账号就能用。
2. 标题栏有一个 Pro 按钮。点开是 Pro 介绍页：列出 Pro 增加了什么、和免费版的对比，以及在浏览器里打开的购买页链接。
3. 应用在后台下载 Pro 包并重启进入它，无论是否登录。之后 Pro 的页面就是应用的一部分：编辑器里多了标签页，Tools 菜单里多了工具，每个物品槽多了一个搜索按钮。
4. 没有 Pro 账号时，这些页面打开的是演示数据，用户可以先试再买。购买并登录后，同样的页面打开的是他们自己的数据。

不需要装两遍，免费版的任何功能也不依赖 Pro 存在。

## 整体结构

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

Pro 包不是挂在应用旁边加载的小插件，而是**整个应用的 TSX**：用公开源码加上 Pro 的文件构建而成。它运行时替换应用自带的代码，所以 Pro 的部分和免费版的界面是同一个程序，共用一份状态、一套主题和一套组件。正因如此，Pro 才能在已有页面里加一个标签页，而不是另开一个自己的页面。

### 开源应用里的扩展点

免费版在一个注册表模块里声明 Pro 可以往哪里加东西。每个扩展点是一个保存列表的 signal，免费版的界面渲染注册进来的内容：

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

界面读取这些列表。某个分组没有页面时，它的标签页就不显示，所以免费版里不会出现空的 Pro 标签页：

```tsx
// src/editor/BuildEditor.tsx (public)
import { groupPages } from "../pro/registry";

<If when={groupPages("trade").length > 0}>
  <TradeTab pages={groupPages("trade")} />
</If>
```

扩展点按应用的实际用法来选。真实应用里有大约十个：编辑器三个标签页里的页面、Tools 菜单项、启动页链接、编辑器头部的一个位置、物品搜索对话框、演示，以及「后台服务已启动」和「用户账号变化」两个钩子。Pro 代码还能拿到应用的几个动作（打开编辑器、打开 Pro 页面），让它的页面能回到免费版的界面。

免费版自己的页面也通过同样的函数注册。这样注册表不会形同虚设：免费版能用的扩展点 Pro 也能用，没人需要维护第二条路径。

### 唯一不同的文件

免费版有一个什么都不注册的空实现：

```tsx
// src/pro/index.tsx (public)
/** Whether this is the Pro edition's code. */
export const IS_PRO = false;

/** Registers Pro's parts: nothing in the free app. */
export function registerPro(): void {}
```

应用启动时调用一次：

```tsx
// src/App.tsx (public)
import { registerPro } from "./pro";

registerPro();
```

私有仓库在同一位置放自己的 `src/pro/index.tsx`，由它导入私有模块并注册：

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

其余全部是公开代码，原封不动。Pro 构建就是：把公开仓库检出到某个 Release 标签，再把私有文件覆盖上去。公开源码从不按名字引用私有模块，所以公开仓库可以独立构建和运行。

### 按账号控制功能，而不是按包

每个已安装的应用都运行 Pro 包，不管用户是否付费。包决定**运行什么代码**，账号决定**这些代码开放什么**。这样分发很简单（所有人同一个包，不需要按用户构建，包里也没有授权文件），演示也不需要账号。

账号模块向你的服务器询问当前登录的是谁、是否有 Pro，Pro 页面据此判断：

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

把结果缓存一段时间，让应用离线也能用。真实应用把服务器的回答复用 10 分钟；服务器连不上时，Pro 账号保留 3 天的使用权。只保存会话令牌，不保存密码。付款在你的网站上、在浏览器里完成；应用只负责登录和重新查询。

> [!NOTE]
> 包是签名的，不是加密的。有心人可以解开它，读到打包后的 JS。这里的闭源是指你的源码不公开，账号校验在你的服务器上进行。不要把机密放进包里；不能被复制的东西（价格、权益、付费数据）放在服务器后面。

### Rust 留在应用里

包里只有 TSX。应用的 Rust 代码，即 `ext/` 里应用自己的 crate 和它用到的 [nshm](./nshm.md)，编译进已安装的应用（[签名包](./signed-packages.md)）。对 Pro 版来说：

- Pro 需要的 Rust 随免费版发布。把它写成在开源应用里也说得通的通用模块（解析器、搜索索引、文件服务），用到它们的产品逻辑留在 Pro 的 TSX 里。
- Pro 的版本不能依赖已安装应用里没有的 Rust。Rust 的改动排进免费版的发布，Pro 包按这些版本带的运行时发布（[哪些运行时能运行包](./signed-packages.md#哪些运行时能运行包)）。

## 设置应用

### 密钥和 nsh.json

密钥只需生成一次，密钥文件不进任何一个仓库（[签名包](./signed-packages.md#密钥两个层级)）：

```sh
nsh keygen keys/update      # signs the update manifests
nsh keygen keys/root        # offline: certifies release keys
nsh keygen keys/release     # signs the Pro packages, in the private repository's CI
nsh certify --root keys/root.secret --key keys/release.pub --apps com.example.studio -o keys/release.cert
```

在公开的 `nsh.json` 里信任根密钥，并由代码指定去哪里找包：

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

`"github"` 继续负责免费版自己的更新。`"source": "runtime"` 让代码在每次检查时传入 Pro 更新源的 URL（[运行时指定的更新源](./ota-updates.md#运行时指定的更新源)）。公钥可以公开：它们只让应用能校验签名。有人 fork 开源应用、用自己的密钥构建，得到的是他们自己的应用，不会运行你的包，你的应用也不会运行他们的包。

### 构建号

包的 build 必须高于应用自身的 `build` 才会运行。在两次应用发布之间给 Pro 留出空间：每个应用版本的 build 取 `version × 1000`（0.9.0 是 900000），该版本的 Pro 包取 900001 到 900999。0.9.0 的 Pro 修复版就是 900002；下一个应用版本 0.9.1（901000）高于 0.9.0 的所有 Pro 包，用户会重新下载对应版本的 Pro 包（[构建号](./ota-updates.md#构建号)）。

### 查找、下载并启动 Pro

每个 Pro 包和它的清单发布在由应用版本推出的 URL 上，免费版总能找到用同一份源码构建的 Pro 包：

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

真实应用里的两个细节：

- 更新器一次只执行一个操作，而免费版自己的更新检查也随应用启动。Pro 检查遇到 "already in progress" 失败时，过几秒重试，不要报错。
- 更新免费版会装上 build 更高的新应用，原来的 Pro 包不再更新，也就不再运行。下次启动时的后台检查会找到新版本对应的 Pro 包，把 Pro 恢复回来。

### 第一次启动就有 Pro

真实应用还在每个 Release 里把该版本的 Pro 包放在程序旁边，第一次启动时通过同样的 `checkForPackage` 和 `downloadPackage` 安装它，清单由应用在本机回环地址上提供。包仍然经过全部签名检查，新安装的用户不用等下载，打开就是 Pro 页面。记下用这种方式装过的 build，这样启动失败的包不会每次启动都重装。

## 发布

Pro 要在它对应的应用版本**之前**发布：

1. 在公开仓库提高 `version` 和 `build` 并推送。
2. 在私有仓库的 CI 里：把公开仓库检出到那个提交，覆盖上私有文件，跑测试，然后发布：

   ```sh
   nsh publish App.tsx --key keys/release.secret --cert keys/release.cert --build 900001 --source-map file
   ```

   `--source-map file` 把 source map（包含你的原始源码）留在包外。私下保存它，用 `nsh symbolicate` 还原错误报告（[已发布包的报错](./signed-packages.md#已发布包的报错)）。
3. 把包和签名后的清单上传到 Pro 更新源（这里是公开仓库的预发布版本 `pro-v0.9.0`：预发布版本不会成为 latest，免费版自己的更新检查会忽略它）。
4. 给公开仓库打 Release 标签。它的 workflow 可以下载该版本的 Pro 包，检查清单是否指向这个包、哈希是否一致、build 是否属于该版本，然后把它放在程序旁边一起发布。

如果 Pro 还没准备好，应用版本可以先不带它发布，每个已安装的应用会在 Pro 发布后自动拿到。两次应用发布之间的 Pro 修复只需要第 2、3 步，用下一个 build 号。

## 同一模式的其他用途

Pro 版是「已安装的应用运行它没有随包发布的代码」的一种情况。同样的组件还能用于：

- **发布后的修复和新功能**：应用自身页面的 [OTA 更新](./ota-updates.md)，带试运行和回滚。
- **客户专属版本**：为某家公司加页面的企业版，用它自己的更新源 URL 发布。
- **抢先体验**：用户在设置里选择加入的 beta 更新源，用的是同一个运行时更新源。
- **小程序**：运行其他团队应用的宿主应用，每个应用用自己的 app id 签名，并受它声明的[能力](./sandbox-and-capabilities.md)约束。

## 检查清单

- 免费版完整：只用公开仓库、不带任何 Pro 文件就能构建和使用。
- Pro 加界面的每个位置都是免费版自己也在用的注册表；没有注册内容的地方界面隐藏。
- 私有仓库只新增文件，不修改公开文件。
- 能否使用由服务器上的账号决定；包里没有机密。
- Pro 需要的 Rust 在免费版的版本里，每个 Pro 包针对该版本的运行时。
- 每个 Pro 包的 build 介于它的应用版本和下一个应用版本之间。
- 上传前 `nsh verify --root keys/root.pub` 通过。

## 另见

- [签名包](./signed-packages.md)：密钥、证书、校验和吊销
- [OTA 更新](./ota-updates.md)：下载、试运行和回滚包的更新器
- [沙箱与能力](./sandbox-and-capabilities.md)：包能做什么
- [nshm](./nshm.md)：随应用发布的 Rust
