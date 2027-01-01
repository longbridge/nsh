---
title: 网页视图与视频
description: 用 WebView 显示网页、用 Video 播放视频：来源、页面与应用之间的消息、导航、播放控制、ref 以及能力声明。
order: 80
group: interaction
---

# 网页视图与视频

Web 视图和视频播放器把平台自己的网页引擎和媒体播放器作为普通视图嵌入：Rust 中是 `web_view` 和 `video`（`nsh_core::prelude`），TSX 中是 `nsh` 的 `WebView` 和 `Video`。由于 NSH 用原生视图渲染，它们在布局中与其他元素无异：随父视图滚动、支持圆角和裁剪，其他视图可以覆盖在它们上面而不会出现层级问题。

| 组件 | iOS | Android | macOS | Linux | Windows |
|---|---|---|---|---|---|
| `WebView` | WKWebView | `android.webkit.WebView` | WKWebView | WebKitGTK 6.0 的 `WebKitWebView` | WebView2，位于子窗口中 |
| `Video` | AVPlayerLayer；设置 `controls` 时为 AVPlayerViewController | TextureView 上的 MediaPlayer；设置 `controls` 时为 NSH 自己的控制栏 | AVPlayerLayer；设置 `controls` 时为 AVKit 的 AVPlayerView | `GtkPicture` 中的 GTK 媒体流（GStreamer）；设置 `controls` 时为 `GtkVideo` | Media Foundation 媒体引擎，画面用 Direct2D 绘制；设置 `controls` 时为 NSH 自己的控制栏 |

它们背后的框架（WebKit、AVFoundation）在应用第一次用到时才加载，所以从不显示网页或视频的应用不会在启动时为它们付出代价。

页面播放的视频在每个平台上都在 Web 视图里播放，iPhone 也一样——否则 WebKit 会把第一帧交给系统的全屏播放器（页面上的 `playsinline` 拦不住）。页面自己的控件要求全屏时，仍能占满整个屏幕：在 Apple 的 Web 视图和 Android 上，`element.requestFullscreen()` 会像在浏览器里一样接管屏幕。在 Android 上，页面占着屏幕时系统栏会隐藏，按返回键会退出全屏，和页面自己的退出按钮一样。在 Web 上，只要浏览器允许页面全屏，页面就能占满屏幕（iPhone 上的 Safari 不允许）；应用打开对话框或提示框时，页面会退出全屏。

在 Web 上，页面自己的“复制”按钮可以使用：用户在页面里点击后，`navigator.clipboard.writeText()` 会写入剪贴板，前提是页面处于安全上下文（HTTPS）。NSH 没有给页面读取剪贴板的权限。如果应用自己运行在 `iframe` 里，它只能把外层页面给它的权限交给网页：需要在那个 `iframe` 上写 `allow="fullscreen; clipboard-write"`。

在 [macOS](./macos.md) 上，Web 视图没有自己的滚动视图：`scrollable={false}` 时，鼠标滚轮和触控板滚动的是它外面的应用滚动视图，
而不是页面；页面仍可用键盘和它自己的脚本滚动。

在 [iOS](./ios.md) 上，键盘弹出时 WebKit 会把页面整个上移，露出聚焦的输入框。`scrollable={false}` 时，只有键盘盖住了 Web 视图才会这样。
应用让 Web 视图止于键盘上方时（给它外面的视图设 `paddingBottom: "env(keyboard-inset-height)"`），页面停在原位，适合自己按视图大小排版的页面：页面就排在剩下的区域里。

在 [Linux](./linux.md) 上，Web 视图是绘制在它的视图之内的 WebKitGTK 页面：绘制在它上方的 NSH 内容（对话框、sheet）会遮住它，父视图会裁剪它。
那里的 `webview` 权限同样作用于框架的导航（未获授权的主机的 `iframe` 保持空白），`scrollable: false` 让页面本身不滚动（页面中的元素仍可滚动）。
应用需要装有 WebKitGTK 6.0；没有它时，Web 视图显示中性的占位视图。视频能播放哪些格式取决于已安装的
GStreamer 插件；不支持 `rate`（始终以 1× 播放），`onEnd` 只对不循环的视频触发。

在 [Windows](./windows.md) 上，Web 视图是位于子窗口中的 WebView2 控件，跟随它的视图移动：它会被父视图和圆角裁剪，但绘制在它上方的
NSH 内容（对话框、sheet）会被它遮住。它需要 WebView2 Runtime（Windows 11 自带，Windows 10 上随 Edge 安装），否则显示占位视图。
视频是普通内容（像其他视图一样被裁剪、
变换和遮挡），能播放哪些格式取决于已安装的 Media Foundation 解码器；`rate` 可用，开启 `controls` 时控制栏始终显示。

## WebView

```tsx tabs
import { mount, WebView } from "nsh";
import { Window } from "nsh/desktop";

function App() {
  return <WebView src="https://en.m.wikipedia.org/wiki/Swift_(programming_language)" style={{ flex: 1 }} />;
}

mount(() => (
  <Window id="main">
    <App />
  </Window>
));
```

```rust tabs
use nsh_core::prelude::*;

#[component]
pub fn App() -> impl IntoElement {
    web_view("https://en.m.wikipedia.org/wiki/Swift_(programming_language)").flex_1()
}
```

### 来源

网页视图显示 `src` 和 `html` 二者之一：

| 属性 | 显示内容 |
|---|---|
| `src="https://…"` | 一个网页。 |
| `html="<!doctype html>…"` | 字符串形式的 HTML，代替 `src` 显示。 |
| `html` 加上 `baseUrl="https://example.com/"` | 相对 URL 以 `baseUrl` 为基准解析的 HTML。 |

在 Rust 中，`web_view(url)` 显示网页，`web_view_html(html, base_url)` 显示 HTML（`base_url` 是 `Option<&str>`）；URL 和 HTML 都可以是 signal 或闭包，它读取的值变化时页面会重新加载。改变 `src` 或 `html` 会加载新的页面。

新的 `html` 无论改动多小都是一个新页面：它从顶部开始显示，脚本重新运行，图片可能会重新请求。要在原页面上更新内容（例如实时预览用户正在写的内容），保持 `html` 不变，在 `onLoad` 报告页面加载完成后，用 ref 的 [`postMessage`](#页面与应用之间的消息) 把新内容发给页面，由页面里的脚本显示。

### 属性

在 Rust 中，每个属性是一个蛇形命名的构建方法（`injected_java_script`、`java_script_enabled`、`scrollable`、`user_agent`、`incognito`；`injectedJavaScriptBeforeContentLoaded` 对应 `injected_java_script_before_content`，iOS 的 `allowsBackForwardNavigationGestures` 对应 `back_forward_gestures`），每个事件是一个 `on_…` 方法（`on_navigation_state_change`），其监听函数收到 `WebNavigation`（`url`、`title`、`loading`、`can_go_back`、`can_go_forward`），`on_error` 和 `on_message` 收到 `&str`。Rust 还可以用 `url_scheme` 向页面提供应用自己的资源（[见下文](#应用提供的资源)）。

| 属性 | 类型 | 默认值 | 说明 |
|---|---|---|---|
| `src` | `string` | | 要显示的页面的 URL，不能是 `javascript:` 地址（请用 `injectJavaScript`）。 |
| `html` | `string` | | 内联 HTML，代替 `src` 显示。 |
| `baseUrl` | `string` | | `html` 中相对 URL 的解析基准。它需要与该地址的页面相同的授权（`webview.hosts`，或网页视图[提供的 scheme](#应用自带的页面)）；未授权时 HTML 不带基准 URL 加载，`onError` 报告 `ERR_ACCESS_DENIED`。 |
| `allowOrigin` | `string` | | 除 `webview.hosts` 之外，这个网页视图还可以显示和导航到的一个源，用于应用运行时才知道的源（例如用户填写的服务器）：`scheme://host[:port]`，`http` 或 `https`，精确匹配（相同的 scheme、主机和端口，不包括子域名）。需要在 [`capabilities.webview`](../docs/sandbox-and-capabilities.md#webview) 中声明 `"runtimeOrigin": true`；其他值会被拒绝并给出提示。与 `src` 在同一次渲染中设置时，对这个 `src` 生效；之后再改，从下一次导航开始生效。其他网页视图和页面打开的窗口都没有它。 |
| `allowNavigation` | `string[]` | | 收窄这个网页视图可以显示和导航到的主机，写法与 `webview.hosts` 相同（`*`、`*.example.com` 或主机名）。不在其中的页面在发出请求前就被拒绝（[在 Windows 上](./sandbox-and-capabilities.md#webview)它的 `GET` 仍可能发出），并通过 `onError` 报告，`code` 为 `ERR_ACCESS_DENIED`，带上 `url`。Android 上，已授权的网站用 307、308 转发表单的 `POST` 时，请求发出后才拒绝，网页视图变为空白。它不会放宽应用的授权；空列表拒绝所有网页；无法解析的模式会被拒绝并给出提示。其他 scheme（`about:blank`、应用自己的文件和 URL scheme）仍按应用自己的规则。在 Web 上不起作用。 |
| `injectedJavaScript` | `string` | | 每个页面加载完成后运行。 |
| `injectedJavaScriptBeforeContentLoaded` | `string` | | 在每个页面自己的脚本之前运行。请通过 `window` 与页面共享名称（`window.bridge = {…}`）：在 Android 和 Windows 上，顶层的 `const`、`let`、`class` 只在这段脚本内有效。在 Android 9 之前的系统或旧版 Android System WebView 上，从 URL 加载的页面可能在自己最早的脚本之后才运行它。 |
| `javaScriptEnabled` | `boolean` | `true` | 页面可以运行脚本。关闭后，页面自己的脚本不再运行；应用的脚本（`injectedJavaScript`、`injectJavaScript`）在 iOS、macOS、Linux 和 Windows 上照常运行，在 Android 和 Web 上不运行（见[下文](#只运行应用的脚本)）。 |
| `scrollable` | `boolean` | `true` | 用户可以滚动页面。关闭时页面仍会收到触摸，它自己的拖动处理（滑块、拖拽排序）照常工作，脚本也仍可滚动它。在 `Scroll` 中时，页面没有用到的拖动（页面自己的滚动区域在滚动，或用 `preventDefault`、`touch-action: none` 占用的除外）会滚动这个 `Scroll`，与 iOS 一致。 |
| `userAgent` | `string` | | 浏览器的 user agent 字符串。 |
| `incognito` | `boolean` | `false` | 页面的网站数据只与网页视图同存亡，各平台的做法见[下文](#网站数据)。在网页视图创建时读取。 |
| `zoomable` | `boolean` | `false` | 用户可以双指缩放页面，也可以超出页面 viewport 的缩放限制：Android 上是内置缩放（不显示缩放按钮），iOS 上忽略 viewport 的缩放限制，macOS 上是放大。关闭时保持各平台自己的行为（Android 和 macOS 不缩放，iOS 在 viewport 允许的范围内缩放，Windows 可以缩放）。在网页视图创建时读取。 |
| `ios={{ allowsBackForwardNavigationGestures }}` | `boolean` | | iOS：滑动在页面历史中前进后退。 |
| `desktop={{ allowsBackForwardNavigationGestures }}` | `boolean` | | macOS：双指在触控板上轻扫，在页面历史中前进后退；Windows：在触摸屏上轻扫；Linux：在触控板上轻扫。 |

事件：

| 事件 | 参数 | 触发时机 |
|---|---|---|
| `onLoadStart` | `WebViewNavigation` | 页面开始加载。 |
| `onLoad` | `WebViewNavigation` | 页面加载完成。 |
| `onError` | `{ message, code?, url? }` | 加载失败、跳转被拒绝（`code` 为 `"ERR_ACCESS_DENIED"`，目标地址在 `url` 里）、平台无法显示网页视图（`code` 为 `"ERR_FEATURE_UNAVAILABLE_ON_PLATFORM"`），或页面的进程结束（`code` 为 `"ERR_NSH_WEBVIEW_TERMINATED"`）；后两种见下文。 |
| `onNavigationStateChange` | `WebViewNavigation` | URL、标题、加载状态或历史改变。 |
| `onMessage` | `{ data: string }` | 页面发来消息（见下文）。 |

`WebViewNavigation` 为 `{ url, title, loading, canGoBack, canGoForward }`。

### 带前进后退的浏览器

Web 视图的 ref（Rust 中用 `.element_ref(&web)` 挂上的 `element_ref()`，TSX 中的 `ref`）提供 `reload`、`go_back` / `goBack`、`go_forward` / `goForward`、`stop_loading` / `stopLoading`、`inject_java_script` / `injectJavaScript(script)`、`post_message` / `postMessage(data)`、`load` / `load({ src, headers })`（见[下文](#已登录的页面请求头)）和 `send_input` / `sendInput(input)`（见[下文](#像用户一样输入)）：

```tsx tabs
import { mount, signal, Text, View, WebView, type WebViewNavigation, type WebViewRef } from "nsh";
import { Window } from "nsh/desktop";

function Browser() {
  let web!: WebViewRef;
  const nav = signal<WebViewNavigation | null>(null);
  const button = (label: string, enabled: boolean, action: () => void) => (
    <Text onPress={enabled ? action : undefined} style={{ padding: 12, color: enabled ? "#0969da" : "#8c959f" }}>
      {label}
    </Text>
  );
  return (
    <View style={{ flex: 1, paddingTop: 50 }}>
      <Text style={{ numberOfLines: 1, paddingHorizontal: 12, color: "#57606a" }}>
        {nav()?.loading ? "Loading…" : nav()?.title ?? ""}
      </Text>
      <WebView
        ref={web}
        src="https://developer.mozilla.org/"
        style={{ flex: 1 }}
        onNavigationStateChange={(n) => nav.set(n)}
        ios={{ allowsBackForwardNavigationGestures: true }}
      />
      <View style={{ flexDirection: "row", justifyContent: "space-around" }}>
        {button("Back", !!nav()?.canGoBack, () => web.goBack())}
        {button("Forward", !!nav()?.canGoForward, () => web.goForward())}
        {button("Reload", true, () => web.reload())}
      </View>
    </View>
  );
}

mount(() => (
  <Window id="main">
    <Browser />
  </Window>
));
```

```rust tabs
use nsh_core::prelude::*;

pub fn browser() -> impl IntoElement {
    let web = element_ref();
    let nav = signal(None::<WebNavigation>);
    let button = move |label: &'static str, enabled: fn(&WebNavigation) -> bool, action: fn(&ElementRef)| {
        let enabled = move || nav.with(|n| n.as_ref().is_some_and(enabled));
        text(label)
            .p(px(12.0))
            .text_color(move || if enabled() { rgb(0x0969da) } else { rgb(0x8c959f) })
            .disabled(move || !enabled())
            .on_press(move || action(&web))
    };
    view()
        .flex_1()
        .pt(px(50.0))
        .child(
            text(move || {
                nav.with(|n| match n {
                    Some(n) if n.loading => "Loading…".to_owned(),
                    Some(n) => n.title.clone(),
                    None => String::new(),
                })
            })
            .number_of_lines(1)
            .px(px(12.0))
            .text_color(rgb(0x57606a)),
        )
        .child(
            web_view("https://developer.mozilla.org/")
                .element_ref(&web)
                .flex_1()
                .on_navigation_state_change(move |n: &WebNavigation| nav.set(Some(n.clone())))
                .back_forward_gestures(true),
        )
        .child(
            view()
                .flex_row()
                .justify_around()
                .child(button("Back", |n| n.can_go_back, |web| web.go_back()))
                .child(button("Forward", |n| n.can_go_forward, |web| web.go_forward()))
                .child(button("Reload", |_| true, |web| web.reload())),
        )
}
```

### 页面与应用之间的消息

页面通过 `window.nsh.postMessage(string)` 向应用发消息，应用收到 `on_message`（`onMessage`）。应用通过 ref 的 `post_message`（`postMessage(string)`）向页面发消息，页面在 `window` 上收到 `message` 事件。消息是字符串；结构化数据请发送 JSON。收到的消息要当作不可信的数据，检查后再处理：页面运行的任何脚本都能发消息。页面里的 frame（`iframe`）不能：需要告诉应用什么时，用 `parent.postMessage` 发给页面，由页面决定是否转发。在 Android 上，这需要系统 WebView 支持在文档开始时运行脚本（Android 9 及以上，且 WebView 保持更新）；在更旧的 WebView 上，frame 也能发消息。

```tsx tabs
import { mount, signal, Text, View, WebView, type WebViewRef } from "nsh";
import { Window } from "nsh/desktop";

const page = `<!doctype html>
<html><head><meta name="viewport" content="width=device-width"></head>
<body style="font-family: -apple-system, sans-serif; margin: 16px">
  <button onclick="window.nsh.postMessage(JSON.stringify({ type: 'hello', at: Date.now() }))">
    Post to the app
  </button>
  <p id="got">Nothing from the app yet.</p>
  <script>
    window.addEventListener("message", (e) => {
      document.getElementById("got").textContent = "The app says: " + e.data;
    });
  </script>
</body></html>`;

function App() {
  let web!: WebViewRef;
  const last = signal("");
  return (
    <View style={{ flex: 1, paddingTop: 50, gap: 12 }}>
      <WebView
        ref={web}
        html={page}
        style={{ height: 240 }}
        onMessage={(e) => last.set(JSON.parse(e.data).type)}
      />
      <Text onPress={() => web.postMessage("hi from nsh")} style={{ padding: 16, color: "#0969da" }}>
        Post to the page
      </Text>
      <Text style={{ paddingHorizontal: 16 }}>Last message: {last()}</Text>
    </View>
  );
}

mount(() => (
  <Window id="main">
    <App />
  </Window>
));
```

```rust tabs
use nsh_core::prelude::*;

const PAGE: &str = r#"<!doctype html>
<html><head><meta name="viewport" content="width=device-width"></head>
<body style="font-family: -apple-system, sans-serif; margin: 16px">
  <button onclick="window.nsh.postMessage(JSON.stringify({ type: 'hello', at: Date.now() }))">
    Post to the app
  </button>
  <p id="got">Nothing from the app yet.</p>
  <script>
    window.addEventListener("message", (e) => {
      document.getElementById("got").textContent = "The app says: " + e.data;
    });
  </script>
</body></html>"#;

#[component]
pub fn App() -> impl IntoElement {
    let web = element_ref();
    let last = signal(String::new());
    view()
        .flex_1()
        .pt(px(50.0))
        .gap(px(12.0))
        .child(
            web_view_html(PAGE, None)
                .element_ref(&web)
                .h(px(240.0))
                .on_message(move |data: &str| {
                    let message: serde_json::Value = serde_json::from_str(data).unwrap_or_default();
                    last.set(message["type"].as_str().unwrap_or_default().to_owned());
                }),
        )
        .child(
            text("Post to the page")
                .p(px(16.0))
                .text_color(rgb(0x0969da))
                .on_press(move || web.post_message("hi from nsh")),
        )
        .child(text(move || format!("Last message: {}", last.get())).px(px(16.0)))
}
```

ref 的 `inject_java_script`（`injectJavaScript(script)`）可以随时在当前页面中运行代码；`injected_java_script` 和 `injected_java_script_before_content`（`injectedJavaScript`、`injectedJavaScriptBeforeContentLoaded`）在每次页面加载时运行，分别在页面自己的脚本之后或之前，适合用来安装钩子：

```tsx tabs
<WebView
  src="https://example.com"
  injectedJavaScriptBeforeContentLoaded={`window.isNativeApp = true;`}
  injectedJavaScript={`window.nsh.postMessage(document.title);`}
  onMessage={(e) => console.log("title", e.data)}
/>
```

```rust tabs
web_view("https://example.com")
    .injected_java_script_before_content("window.isNativeApp = true;")
    .injected_java_script("window.nsh.postMessage(document.title);")
    .on_message(|title: &str| log::info!("title {title}"))
```

### 只运行应用的脚本

`javaScriptEnabled={false}`（`.java_script_enabled(false)`）停用页面自己的脚本。应用的脚本是否还运行，由各平台的网页引擎决定：在 iOS、macOS、Linux 和 Windows 上，`injectedJavaScript` 和 `injectJavaScript` 照常运行；在 Android 和 Web 上，任何脚本都不运行。在 Windows 上，这些脚本只从头到尾执行一遍，它们设置的监听器和定时器不会被调用，所以这样的页面也收不到 `postMessage` 发来的消息。

如果要停用页面自己的脚本，又想在 Android 和 Web 上保留应用的脚本、在 Windows 上保留它们的监听器，就让 `javaScriptEnabled` 保持开启，在 HTML 的最前面写一条 Content-Security-Policy，禁止其后的脚本。应用的脚本放在 `injectedJavaScriptBeforeContentLoaded` 里：

```tsx tabs
<WebView
  html={`<!doctype html><meta http-equiv="Content-Security-Policy" content="script-src 'none'">${body}`}
  injectedJavaScriptBeforeContentLoaded={`addEventListener("load", () => {
    window.nsh.postMessage(String(document.documentElement.scrollHeight));
  });`}
  onMessage={(e) => height.set(Number(e.data))}
/>
```

```rust tabs
let html = format!(
    r#"<!doctype html><meta http-equiv="Content-Security-Policy" content="script-src 'none'">{body}"#
);
web_view_html(html, None)
    .injected_java_script_before_content(
        r#"addEventListener("load", () => {
            window.nsh.postMessage(String(document.documentElement.scrollHeight));
        });"#,
    )
    .on_message(move |data: &str| height.set(data.parse().unwrap_or(0.0)))
```

其他网站的 frame 仍会运行自己的脚本；在策略里加上 `frame-src 'none'`，就不加载这些 frame。在 Web 上，`injectedJavaScript` 和 `injectJavaScript` 排在这条策略之后，也会被挡住。

### 应用提供的资源

页面可以从应用自己的 URL scheme 加载应用持有的字节（内存或磁盘中的图片、邮件的附件）。`url_scheme` 指定 scheme
和应答其请求的 Rust 函数；页面像引用其他 URL 一样引用它的 URL（`<img src="app-image://img/42">`、
`fetch("app-image://img/42")`），网页引擎像加载任何子资源一样加载它们：字节原样传给页面，不经过页面的脚本。几十 MB
的图片也能以读文件的速度加载。

```rust
use nsh_core::{
    prelude::*,
    web_resource::{WebResource, WebResourceRequest},
};

fn serve(request: WebResourceRequest) {
    // 在主线程上调用：把耗时的工作交给线程，并在那里应答。
    std::thread::spawn(move || match std::fs::read(path_for(request.url())) {
        Ok(bytes) if !request.is_cancelled() => request.respond(WebResource::new("image/png", bytes)),
        _ => request.fail(),
    });
}

web_view_html(html, None).url_scheme("app-image", serve).flex_1()
```

处理函数在平台的主线程上运行，因此应立即返回；请求只应答一次，可以当场或稍后、在任何线程上应答：`respond`
（字节和 MIME 类型）或 `fail`（图片的 `error` 事件、被拒绝的 `fetch`）。未应答就被丢弃的请求视为失败。页面不再需要
它时（页面已跳转、网页视图已移除），`is_cancelled()` 变为 true，之后的应答会被丢弃。应答以页面
自己的来源作为 `Access-Control-Allow-Origin`，所以页面的脚本能 `fetch` 它们，其他来源的 iframe 中的脚本不能。没有来源的
页面（未设置 `baseUrl` 的 HTML、本地文件）与同样没有来源的其他文档（如沙箱 iframe）无法区分，因此显示其他网站的 HTML 应设置
`baseUrl`。Content-Security-Policy 像其他来源一样写出 scheme 即可（`img-src app-image:`）。

scheme 以字母开头，后接字母、数字、`+`、`-` 或 `.`，且不能是 Web 或系统的 scheme（`http`、`https`、`file`、
`data`、`blob`、`about` 等）。多个 scheme 就调用多次。与 `incognito` 一样，scheme 在创建网页视图时读取。iOS、
macOS、Linux 和 Windows 提供它们（WebKit 的 `WKURLSchemeHandler`、`webkit_web_context_register_uri_scheme` 和
WebView2 的自定义 scheme 注册）。

URL 请写成 `scheme://host/path` 的形式（`app-image://img/42`）：所有平台都把这种 URL 原样交给处理函数。Windows
像读取 `https` URL 一样读取 scheme 的 URL，页面才能 `fetch` 它们；因此在 Windows 上 `app-image:42` 到达处理函数时是
`app-image://42/`，第一段成为主机名并转为小写。

在 Windows 上，WebView2 在应用最先创建网页视图时为应用的所有网页视图一次性注册 scheme：同一页面上的网页视图一起
注册各自的 scheme，之后创建的网页视图带来的新 scheme 不会被注册，日志中会有警告：页面仍能把它的 URL 当作图片
加载，但不能 `fetch` 它，也不能用 `XMLHttpRequest` 读取它。提供多个 scheme 的应用应把它们交给最先显示的网页视图。在那里，失败的请求应答 HTTP 404（图片的 `error` 事件；`fetch` 得到一个 `ok` 为 false 的响应）；
从 HTML 加载且没有 base URL 的页面可以加载该 scheme 的图片，但不能 `fetch` 它，也不能用 `XMLHttpRequest`
读取它，因为 WebView2 不放行来自该页面不透明来源、带 `Origin` 头的请求；页面的脚本需要读取 scheme 时，请给页面
一个 base URL。没有 base URL 的 HTML 超过约 1.5 MB 时，页面在 Windows 上有自己的来源，也就有存储。应用每次加载 HTML，
两者都是新的，只有同一页面重新加载后能读到它存下的内容。这些内容会留在磁盘上，除非网页视图是 `incognito`。
较短的 HTML 两者都没有，页面的脚本需要它们时请设置 base URL。

### 应用自带的页面

同一个 scheme 也能提供整个页面，因此打包在应用里的网页不需要启动本地服务器。让网页视图指向它，并像应答脚本和样式
一样应答页面本身：

```rust
fn serve(request: WebResourceRequest) {
    let path = request.url().trim_start_matches("app-assets://app/");
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let (mime, bytes): (_, &[u8]) = match path {
        "main.js" => ("text/javascript", include_bytes!("../web/main.js")),
        "style.css" => ("text/css", include_bytes!("../web/style.css")),
        // 页面本身，无论处于哪个路由。
        _ => ("text/html", include_bytes!("../web/index.html")),
    };
    request.respond(WebResource::new(mime, bytes));
}

web_view("app-assets://app/").url_scheme("app-assets", serve).flex_1()
```

页面从根路径引用自己的文件（`<script type="module" src="/main.js">`），这样处于任何路由都能加载。
页面有自己的源 `app-assets://app`，每次运行都相同。它是安全上下文，`localStorage`、`history.pushState`、ES 模块、
相对 URL 和页面之间的链接都像在 `https` 网站上一样工作。访问其他源的请求和普通网站一样是跨源请求，需要对方服务器
通过 CORS 允许。

不需要在 `webview.hosts` 中列出它；`nsh.json` 声明了 `"capabilities"` 时只需要有 `webview`
（`"webview": { "hosts": [] }` 就够）。应用显示了该 scheme 的页面后，这个 scheme 才开放：通过 `src`、以它为 base URL 的内联
HTML，或 ref 的 `load`。此后这个页面以及由它跳转到的页面都可以在该 scheme 内导航，直到应用显示别的内容。如果网页视图只用
某个 scheme 提供资源，其中的远程页面永远不能导航到它。

如果页面链接到 `webview.hosts` 中的网站，那个网站可以带着任意的查询参数和片段跳回该 scheme，所以请把两者都当作不可信的
输入。来自应用之外的文件（例如邮件的附件）请用另一个 scheme 提供，不要与页面共用，这样它们就不会在页面的源中运行。

在 Windows 上，请像上文那样把 scheme 交给应用最先显示的网页视图：之后才出现的 scheme 不会被注册，它的页面会被拒绝。Android 和 Web
不提供 `url_scheme`，会拒绝这样的页面并报告 `ERR_ACCESS_DENIED`。

### 已登录的页面：请求头

要显示应用已登录的某个服务的页面，把凭据放在页面请求的请求头里，而不是 URL 里：URL 会留在历史记录、日志和 `Referer` 中。ref 的 `load` 加载一个页面，并只给这一个请求带上请求头：

```tsx tabs
web.load({ src: "https://docs.example.com/", headers: { Authorization: `Bearer ${token}` } });
```

```rust tabs
use nsh_core::{WebLoad, prelude::*};

fn open(web: &ElementRef, token: &str) {
    let headers = vec![("Authorization".to_owned(), format!("Bearer {token}"))];
    if let Some(load) = WebLoad::new("https://docs.example.com/", headers) {
        web.load(load);
    }
}
```

- 只有页面自身的请求带这些请求头：它的图片、脚本等子资源不带，之后的导航和 `reload()` 也不带，所以凭据不会发给页面用到的其他主机。页面再次需要它时（点链接、重新加载），用 `load` 再加载一次，并为那次请求生成新值（DPoP proof 与 URL 绑定）。
- 之后页面的显示与 `src` 加载的一样；之后 `src` 属性一变，就改为加载那个页面。
- 它的主机必须是 `webview.hosts` 允许的（[`webview`](./sandbox-and-capabilities.md#webview)），与 `src` 相同；否则什么也不加载，核心会在日志里说明要添加哪个主机。
- 请求头的名字不是 HTTP token、或值里有换行时，抛出 `TypeError`（`WebLoad::new` 返回 `None`），一个请求头不能借此开始另一个。NSH 的日志只写请求头的名字，从不写值。
- macOS、iOS、Mac Catalyst、Android、Windows、Linux 和 GPUI 后端会发送这些请求头；浏览器后端做不到（iframe 无法设置请求头），调用不做任何事。

### 像用户一样输入

`injectJavaScript` 只能产生合成事件，页面会把它们视为不可信（`event.isTrusted` 为 `false`），有些控件会忽略它们。ref 的 `send_input`（`sendInput(input)`）以用户亲手操作的方式把输入交给页面，因此页面收到的事件是可信的：

- `{ type: "click", x, y }` 点击视口中的一个点，单位为 CSS 像素（即 `getBoundingClientRect()` 报告的值）。
- `{ type: "text", text }` 把文本逐键输入到页面中当前有焦点的元素：每个字符用 US 布局上对应的键，换行按 Enter，US 键盘打不出的字符（`é`、中日韩文字、emoji）不对应任何键（`code` 为 `"Unidentified"`）。
- `{ type: "key", key }` 按下 `Enter`、`Tab`、`Escape` 或 `Backspace`。

```tsx tabs
web.sendInput({ type: "click", x: 120, y: 40 });
setTimeout(() => {
  web.sendInput({ type: "text", text: "espresso" });
  web.sendInput({ type: "key", key: "Enter" });
}, 50);
```

```rust tabs
use nsh_core::{WebInput, WebKey, prelude::*};
use std::time::Duration;

fn search(web: &ElementRef) {
    web.send_input(WebInput::Click { x: px(120.0), y: px(40.0) });
    let web = *web;
    set_timeout(Duration::from_millis(50), move || {
        web.send_input(WebInput::Text("espresso".into()));
        web.send_input(WebInput::Key(WebKey::Enter));
    });
}
```

在 Rust 中它们是 `WebInput::Click { x, y }`、`WebInput::Text(text)` 和 `WebInput::Key(WebKey::Enter)`。

可信输入带有用户激活（它可以打开窗口、写入剪贴板、打开系统的文件面板，或按下页面的确认按钮），所以它是一项单独的能力：应用需要在 `nsh.json` 的 `capabilities` 中声明 `"webview": { "input": true }`（见 [`webview`](./sandbox-and-capabilities.md#webview)），没有声明任何能力的应用也一样，否则核心会丢弃这次调用。

和点击一样，`sendInput` 会把键盘焦点交给网页视图，应用自己的 `Input` 随之失去焦点。页面按自己的节奏处理输入：点击的事件在下一次调用开始时可能仍在途中，所以点击后先等它生效（大约一帧）再输入。目前由 macOS、Windows 和 Android 投递这些输入。Windows 上点击走 WebView2 自身的鼠标输入，文本和按键走浏览器的按键通道，`KeyboardEvent.code` 按美式键盘布局命名（美式键盘打不出的字符为空）。Android 上点击是手指的轻点（先有触摸事件，再有点击），点进输入框会像用户轻点一样弹出键盘；美式键盘打不出的字符按输入法上屏的方式提交（`code` 为空）。Linux（WebKitGTK 无法在不移动系统指针的前提下给页面可信输入）和 iOS 暂时忽略。

在提供依赖它的功能之前，先确认它在当前环境下可用：`web_input_available()`（`WebView.inputAvailable()`）只有在平台会投递输入、并且应用拥有 `webview.input` 授权时才得到 `true`；在忽略这个调用的平台上，或者应用没有这项授权时，结果都是 `false`。

```tsx tabs
import { signal, WebView } from "nsh";

const input = signal(false);
WebView.inputAvailable().then((available) => input.set(available));
```

```rust tabs
use nsh_core::prelude::*;

let input = signal(false);
spawn(async move { input.set(web_input_available().await) });
```

### 把键盘交给页面

在 iOS、Android、macOS、Windows 和 Web 上，对网页视图的 ref 调用 `focus()` 会把键盘交给其中的页面，和点进页面一样，`blur()` 再把键盘收回。适合在页面上方的应用浮层关闭之后，或应用刚打开一篇文档时调用。页面会收到自己窗口的 `focus` 事件，在这里放好光标：在 Web 上，浏览器只允许已经拿到键盘的页面聚焦自己的输入框，键盘离开后也不会记住原来的输入框。

```html
<textarea></textarea>
<script>
  addEventListener("focus", () => document.querySelector("textarea").focus());
</script>
```

设了 `focusable={false}`，或位于禁用视图中的网页视图不会拿到键盘。设了 `focusable` 的网页视图在 Web 上自己就是 Tab 的停靠点：`focus()` 聚焦的是视图，不是其中的页面。在 iOS 和 Android 上交出的是实体键盘；没接实体键盘时，页面里聚焦着输入框会弹出软键盘。

### 网站数据

网页视图把页面的网站数据（cookie、local storage、IndexedDB、缓存）和应用的放在一起，所以在一个网页视图里登录，下一个网页视图里、
应用重启后也还是登录状态。显示应用不信任的页面（别人生成的 HTML、一次性的登录页）的网页视图加上 `incognito`：在 iOS、macOS 和
Linux 上，它的页面使用一份自己的存储，只在内存里，随网页视图一起销毁；在 Windows 和 Android 上，网页视图之间仍可能共用数据，见下表。

```tsx tabs
<WebView src="https://example.com/preview" incognito style={{ flex: 1 }} />
```

```rust tabs
web_view("https://example.com/preview").incognito(true).flex_1()
```

`incognito` 在网页视图创建时读取，所以在 Rust 里它接收一个值；在 TSX 里之后再改它，网页视图保留原来的存储并打印一条警告。
要切换，就显示一个新的网页视图。各平台这样保存它的存储：

| 平台 | incognito 网页视图的存储 |
|---|---|
| iOS、macOS | 自己的一份非持久 `WKWebsiteDataStore`。 |
| Linux | 自己的一份临时 WebKit 网络会话。 |
| Windows | InPrivate 模式的 WebView2 控制器。同时打开的 incognito 网页视图共用一份内存中的存储，最后一个关闭时清空。要让各自的会话互不相通，先关闭一个再打开下一个。 |
| Android | cookie 和网页存储属于整个应用，所有网页视图共用，网页视图关闭后仍然保留。incognito 网页视图加载时不使用 HTTP 缓存，也不保存表单数据。 |
| Web | 浏览器为页面所在源保存的存储，和任何 `iframe` 一样。 |

### 网页视图可以显示哪些网站

如果 `nsh.json` 声明了 `"capabilities"`，网页视图只能显示并导航到 `webview` 下列出的主机：

```json
{
  "capabilities": {
    "webview": { "hosts": ["example.com", "*.example.com"] }
  }
}
```

检查覆盖网页视图的 `src` 以及页面发起的每一次顶层导航（链接、重定向、修改 `location`）；它在平台询问能否继续导航时由原生决定。在 Windows 上，此时被拒绝页面的 `GET` 可能已经发出。页面自己的子资源（脚本、图片、iframe）属于网页内容自身的事情，不做检查。`*.example.com` 只匹配子域名；要包括裸域名，还需列出 `example.com`。没有 `"capabilities"` 键的应用可以显示任何页面。[应用提供的 scheme](#应用自带的页面) 的页面不需要列出主机。在 Web 上，发布的应用由浏览器执行这项检查，与原生平台[有些不同](./sandbox-and-capabilities.md#webview)，例如应用自己的 `html` 里的 iframe 也会检查。见[沙箱与能力声明](./sandbox-and-capabilities.md)。

### 没有网页引擎时

网页视图依赖平台的网页引擎，而有些环境里没有：没有 WebKitGTK 6.0 的 Linux 系统、没有安装 WebView2 Runtime 的 Windows、没有启用系统 WebView 的 Android 设备。这时网页视图显示占位内容，应用可以立刻改为显示别的东西（代码块、链接、文件卡片）。

可以先用 `web_view_available()`（`WebView.available()`）询问：平台在启动时就知道自己无法显示网页视图时，或应用的能力未授予 `webview` 时，它得到 `false`。

```tsx tabs
import { signal, WebView } from "nsh";

const web = signal(true);
WebView.available().then((available) => web.set(available));
```

```rust tabs
use nsh_core::prelude::*;

let web = signal(true);
spawn(async move { web.set(web_view_available().await) });
```

有些引擎要到网页视图启动时才会失败（Linux 上的 WebKitGTK、Windows 上的 WebView2），所以网页视图自己也会报告：平台一旦知道，就触发 `onError`，其 `code` 为 `"ERR_FEATURE_UNAVAILABLE_ON_PLATFORM"`。

```tsx
import { signal, Text, WebView } from "nsh";

function Preview(props: { url: string }) {
  const failed = signal(false);
  return (
    <If when={!failed()} else={<Text>{props.url}</Text>}>
      <WebView
        src={props.url}
        onError={(e) => e.code === "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM" && failed.set(true)}
        style={{ flex: 1 }}
      />
    </If>
  );
}
```

### 检查页面

应用在开发宿主（`nsh run`、`nsh dev`）里运行时，页面可以用网页引擎的开发者工具检查：Windows 上按 F12 或用右键菜单的「检查」，macOS
（13.3 起）和 iOS（16.4 起）用 Safari 的「开发」菜单，Linux 用右键菜单的「检查元素」，Android 用 `chrome://inspect`。打包后的应用，
页面不能被检查，已登录页面的 cookie、存储和脚本，以及它与应用之间的桥，用户都碰不到。

### 页面的进程结束时

网页视图的页面运行在单独的进程里，这个进程可能在应用运行时结束：它崩溃了，或系统回收了它的内存。应用继续运行，网页视图不再显示页面；它的
`onError` 触发，`code` 为 `"ERR_NSH_WEBVIEW_TERMINATED"`（Rust 中为 `.on_process_terminated`，参数为消息）。ref 的 `reload()`、
`load()` 或新的 `src` / `html` 会重新显示页面（Android 会为此新建一个 WebView）。iOS、macOS、Linux、Windows 和 Android 会报告它。

```tsx
import { WebView, type WebViewRef } from "nsh";

function Diagram(props: { html: string }) {
  let web!: WebViewRef;
  return (
    <WebView
      ref={web}
      html={props.html}
      onError={(e) => e.code === "ERR_NSH_WEBVIEW_TERMINATED" && web.reload()}
      style={{ flex: 1 }}
    />
  );
}
```

## Video

```tsx tabs
import { mount, signal, Text, Video, type VideoRef, View } from "nsh";
import { Window } from "nsh/desktop";

function Player() {
  let video!: VideoRef;
  const paused = signal(true);
  const time = signal("");
  return (
    <View style={{ flex: 1, justifyContent: "center", padding: 16, gap: 12 }}>
      <Video
        ref={video}
        src="https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4"
        paused={paused()}
        repeat
        style={{ height: 220, borderRadius: 12, overflow: "hidden", backgroundColor: "#000000" }}
        onProgress={(e) => time.set(`${e.currentTime.toFixed(1)} / ${e.duration.toFixed(1)} s`)}
        onEnd={() => paused.set(true)}
      />
      <View style={{ flexDirection: "row", gap: 16, alignItems: "center" }}>
        <Text onPress={() => paused.set(!paused())} style={{ color: "#0969da", fontWeight: "600" }}>
          {paused() ? "Play" : "Pause"}
        </Text>
        <Text onPress={() => video.seek(0)} style={{ color: "#0969da" }}>
          Restart
        </Text>
        <Text style={{ color: "#57606a" }}>{time()}</Text>
      </View>
    </View>
  );
}

mount(() => (
  <Window id="main">
    <Player />
  </Window>
));
```

```rust tabs
use nsh_core::prelude::*;

pub fn player() -> impl IntoElement {
    let player = element_ref();
    let paused = signal(true);
    let time = signal(String::new());
    let link = |label: &'static str| text(label).text_color(rgb(0x0969da));
    view()
        .flex_1()
        .justify_center()
        .p(px(16.0))
        .gap(px(12.0))
        .child(
            video("https://interactive-examples.mdn.mozilla.net/media/cc0-videos/flower.mp4")
                .element_ref(&player)
                .paused(paused)
                .repeat(true)
                .object_fit(ResizeMode::Contain)
                .h(px(220.0))
                .rounded(px(12.0))
                .overflow_hidden()
                .bg(rgb(0x000000))
                .on_progress(move |e: &VideoProgress| {
                    time.set(format!("{:.1} / {:.1} s", e.current_time, e.duration))
                })
                .on_end(move || paused.set(true)),
        )
        .child(
            view()
                .flex_row()
                .gap(px(16.0))
                .items_center()
                .child(
                    text(move || if paused.get() { "Play" } else { "Pause" })
                        .text_color(rgb(0x0969da))
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_press(move || paused.update(|p| *p = !*p)),
                )
                .child(link("Restart").on_press(move || player.seek(0.0)))
                .child(text(move || time.get()).text_color(rgb(0x57606a))),
        )
}
```

播放由属性控制：用 signal 设置 `paused`、`muted`、`volume` 和 `rate`，播放器随之变化。已播放到结尾的视频，取消暂停后从头再播。ref 提供 `seek(seconds)`。在视频加载完成前调用时，会在加载完成后跳转；更换 `src` 会取消它。

在 Rust 中，`video(url)` 创建播放器（URL 可以是值、signal 或闭包），每个属性是一个蛇形命名的构建方法（`paused`、`repeat(true)`、`object_fit(ResizeMode::Contain)`，`progressUpdateInterval` 对应 `progress_interval`）；`on_load` 收到 `VideoInfo`（`duration`、`size`），`on_progress` 收到 `VideoProgress`（`current_time`、`duration`），`on_buffer` 收到 `bool`。

| 属性 | 类型 | 默认值 | 说明 |
|---|---|---|---|
| `src` | `string` | | 视频的 URL，也可以是 `blob:` URL（`URL.createObjectURL`）或 `data:` URI。`onLoad` 之后就可以撤销 `blob:` URL。 |
| `poster` | `string` | | 视频加载时显示的图片，直到第一帧就绪。 |
| `paused` | `boolean` | `false` | 暂停播放。 |
| `muted` | `boolean` | `false` | 静音。 |
| `volume` | `number` | `1` | 0..1。 |
| `rate` | `number` | `1` | 播放速度。 |
| `repeat` | `boolean` | `false` | 播放到结尾后从头再播。 |
| `objectFit`（样式）、`object-*` 类 | `"cover" \| "contain" \| "fill" \| "none" \| "scale-down"` | `"contain"` | 画面如何适应视图，与 CSS 的 `object-fit` 相同（`class="object-cover"`）。 |
| `controls` | `boolean` | `false` | 显示平台的播放控件。 |
| `progressUpdateInterval` | `number` | `250` | 两次 `onProgress` 之间的毫秒数。 |

| 事件 | 参数 | 触发时机 |
|---|---|---|
| `onLoadStart` | | 开始加载。 |
| `onLoad` | `{ duration, size }` | 视频就绪：时长（秒）与尺寸。 |
| `onProgress` | `{ currentTime, duration }` | 播放期间，每 `progressUpdateInterval` 毫秒一次。 |
| `onBuffer` | `{ isBuffering }` | 因等待数据而暂停，或恢复播放。 |
| `onEnd` | | 播放到结尾。 |
| `onError` | `{ message }` | 加载或播放失败。 |

设置 `controls` 时，平台会绘制自己的播放按钮、进度条和全屏按钮。不设置时，用视图在视频上方或下方画你自己的控件；由于视频是布局中的原生视图，覆盖层可以自然地叠在上面：

```tsx tabs
<View style={{ height: 220 }}>
  <Video src={url} paused={paused()} style={{ flex: 1 }} />
  <View
    onPress={() => paused.set(!paused())}
    style={{ position: "absolute", top: 0, left: 0, right: 0, bottom: 0, alignItems: "center", justifyContent: "center" }}
  >
    <If when={paused()}>
      <Text style={{ fontSize: 48, color: "#ffffff" }}>▶</Text>
    </If>
  </View>
</View>
```

```rust tabs
view()
    .h(px(220.0))
    .child(video(url).paused(paused).flex_1())
    .child(
        view()
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .on_press(move || paused.update(|p| *p = !*p))
            .child(when(move || paused.get(), || {
                text("▶").text_size(px(48.0)).text_color(rgb(0xffffff))
            })),
    )
```

视频来源是网络请求：声明了能力时，视频所在的主机必须在 `nsh.json` 的 `network` 下得到允许，与 `fetch` 和远程图片相同。被拒绝的来源不显示任何内容，并且会记录一次日志，指出需要添加的键。

## 相关内容

- [`WebView`](../elements/web-view.md) 与 [`Video`](../elements/video.md)：元素参考。
- [沙箱与能力声明](./sandbox-and-capabilities.md)：`webview` 与 `network` 授权。
- [原生组件](./native-components.md)：嵌入宿主应用提供的其他原生视图。
