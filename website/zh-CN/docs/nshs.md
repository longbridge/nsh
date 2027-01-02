---
title: 试用 nshs
description: 实验性的 --nshs 参数让应用的 TypeScript 在 nshs 上运行，代替 QuickJS：为什么加入它，怎样用它运行、测试和打包应用，以及目前还不支持什么。
order: 80
group: tools
---

# 试用 nshs

[nshs](https://crates.io/crates/nshs) 是为 NSH 打造的 TypeScript 运行时。它检查应用的类型，编译 TypeScript 并运行。加上 `--nshs` 参数，应用就在 nshs 上运行，不再使用 QuickJS。

> **实验性功能。** 我们 NSH 团队加入 `--nshs`，是为了在自己的应用里尝试 nshs。QuickJS 仍是默认引擎，正式发布应用请继续使用它。`--nshs` 可能在任何版本中改变或移除。

你也可以试用。组件、signal 和样式的写法都不变；不加这个参数，应用不受任何影响。

## 运行应用

```sh
nsh run --nshs
```

命令启动时会说明当前的引擎，应用连接时再报告一次：

```text
→ nshs mode (experimental): the app runs on nshs, not QuickJS
• macOS connected, build 1, nshs 0.0.1
```

在应用里，`nsh` 的 [`runtimeInfo()`](../modules/nsh.md#runtimeinfo) 报告同样的信息：`engine` 为 `"nshs"` 或 `"quickjs"`。

热重载和在 QuickJS 上一样可用。去掉参数再运行，就回到 QuickJS。

## 命令

| 命令 | 加上 `--nshs` |
|---|---|
| `nsh run`、`nsh dev` | 在 nshs 上运行应用。 |
| `nsh test` | 在 nshs 上运行测试文件和它们打开的应用。 |
| `nsh package` | 打包时使用以 nshs 代替 QuickJS 的 runner。自带 Rust crate 的应用要用 nightly（`nsh upgrade nightly`），其他应用需要 NSH 源码目录来构建这个 runner。 |
| `nsh publish` | 为用 `--nshs` 打包的应用发布更新或扩展。 |
| `nsh build` | 先用 nshs 检查应用的类型，产物仍是 JavaScript bundle。 |

## 平台

| 平台 | 应用的运行方式 |
|---|---|
| macOS、Windows、Linux、Android、终端 | 运行时编译成原生代码。Windows 尚未测试。 |
| 32 位 ARM 的 Android（`armeabi-v7a`） | 不支持：`nsh run --nshs` 会拒绝这类设备，`nsh package --nshs` 默认只为 `arm64-v8a` 构建。使用 QuickJS 的应用可以在上面运行。 |
| iOS | 解释执行：iOS 不允许应用生成原生代码。 |
| Web | nshs 只检查类型，应用由浏览器的引擎运行。 |

## 目前还不支持

- 只提供 JavaScript 的 npm 包，以及应用自己的 `.js`、`.jsx` 模块。nshs 需要 TypeScript 源码。
- `eval`、`new Function`、`Proxy` 和装饰器。
- 在运行时修改原型，例如 `Array.prototype.last = …` 或 `Reflect.setPrototypeOf`。
- 没有写类型的参数和属性（隐式 `any`）。
- 读取超过 64 MiB 的文件：应用运行时 `fs.readFile` 会拒绝，错误码是 `ERR_FS_FILE_TOO_LARGE`。

除最后一项外，nshs 编译应用时会报告这些问题，并指出源码位置。如果应用在 QuickJS 上正常，在 nshs 上却因为其他原因失败，欢迎[提交 issue](https://github.com/longbridge/nsh/issues)。
