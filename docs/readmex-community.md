# 在 Duolo 里接入 ReadmeX 社区聊天（设计草案）

状态：**讨论中，未开始写代码**。末尾"需要你确认的"定了以后再动手。

## 目标

Duolo 的用户不离开 Duolo 就能进 ReadmeX 上的社区聊天：看消息、发消息、@Readmex 问答，和 ReadmeX 网站、手机 App 里是同一个群。

不做的：Duolo 自己的账号体系（身份就是 ReadmeX 账号）；在 Duolo 里重做 ReadmeX 的社区管理、项目任务这些功能。

## ReadmeX 那边已经有什么

ReadmeX 的任务 114（`/Users/chat2db/.duolo/wt/ReadmeX/114-add-readmex-to-community`，**还没提交**）正在做"社区聊天嵌入到别的网站"：

- 页面 `/embed/c/<slug>`：只有这个社区群的聊天（复用 `MessagesApp`，`pinnedOpen` 去掉会话列表），能发消息、加入社区。
- 社区管理员在设置里打开嵌入、填允许嵌入的网站（最多 10 个），这些网站才能用 iframe 嵌（CSP `frame-ancestors`）。
- 登录：iframe 里点"用 ReadmeX 登录"→ 弹出 ReadmeX 自己的窗口（第一方，已登录就直接"以 xx 继续"）→ 用一次性码 + PKCE
  交回 iframe → iframe 存一个分区 Cookie（CHIPS，`__Host-readmex-embed`），只在这个产品网站下有效。
- 链接点了在新窗口打开；未准入（邀请制）的人只看到登录卡片。

另外 ReadmeX 还有给自己 iOS/Android 原生 App 用的登录（`/api/auth/native/*`，系统浏览器 + PKCE + `readmex://` 回调）和聊天接口
（`/api/chat/*`、`/api/stream`）。

## 三种接法

### A. Duolo 界面里放一个 iframe，直接用 ReadmeX 的嵌入代码

最省事，但在 Duolo 里基本走不通：

- **来源对不上**：Duolo 界面的来源是 `tauri://localhost`（macOS、Linux）和 `http://tauri.localhost`（Windows）。
  ReadmeX 的允许名单只收 `https://` 和本机 `http://localhost`，这两个都填不进去；放宽到自定义协议等于任何 Tauri 应用都能嵌。
- **Cookie**：iframe 里是第三方 Cookie。macOS 的 WKWebView、Linux 的 WebKitGTK 对第三方 Cookie 和 CHIPS 的支持跟 Chrome 不一样，
  顶层页面还是自定义协议，分区按什么算不确定，很可能登录存不住。
- **弹窗登录**：Tauri 的 WebView 默认不处理 `window.open`，要 Duolo 接管新窗口，还得保住 `window.opener` 才能把码传回来。

### B. Duolo 开一个 WebView 直接打开 ReadmeX 的嵌入页（推荐先做这个）

不用 iframe，Duolo 自己建一个 WebView（主窗口里的子 WebView，或者单独一个窗口）直接加载
`https://readmex.com/embed/c/<slug>`。对 ReadmeX 来说这就是用户在浏览器里直接打开它的页面：

- 第一方 Cookie，`frame-ancestors`、CHIPS、允许名单都用不上，三个平台行为一致。
- 聊天的功能、样式、以后的更新都跟着 ReadmeX 走，Duolo 不用维护聊天界面。
- WebView 的数据（Cookie）存在 Duolo 自己的数据目录里，关了 Duolo 再开还是登录状态。

要补的：

**ReadmeX 这边（小改动）**

1. 嵌入页判断自己不在 iframe 里（`window.top === window`）时，"用 ReadmeX 登录"直接跳到登录页、登录完回到嵌入页，
   不走弹窗 + 一次性码（第一方页面用不着）。
2. 嵌入页允许"不在 iframe 里打开"不受"社区有没有打开嵌入"限制，或者 Duolo 官方社区打开嵌入即可（见问题 3）。
3. 语言：嵌入页支持 `?lang=`，Duolo 按自己的界面语言传；ReadmeX 只有英文、中文，其他 12 种语言 Duolo 传 `en`。

**Duolo 这边**

1. 按"内核不认识内置插件"的规则，做成内置插件 `duolo.community`：在侧边栏加一个"社区"入口，点开是 ReadmeX 的聊天。
   插件清单里写社区地址（`https://readmex.com/embed/c/duolo`）。
2. 内核要新加一种视图："打开一个外部网站的 WebView"（插件声明网址和 `net:<域名>` 能力，宿主负责建 WebView、放在哪、什么时候销毁）。
   这是插件接口的新能力，按 builtin-plugins.md 的流程加协议、能力说明和 14 种语言的文案。
   - 主窗口里的子 WebView 要开 Tauri 的 `unstable` 特性（多 WebView）；不想开就先做成单独的窗口。
   - 只允许在 ReadmeX 的域名内导航；别的链接（`window.open`、`target=_blank`）一律交给系统浏览器打开。
   - 这个 WebView 不注入 Duolo 的任何接口（`__TAURI__` 之类），网页拿不到本机能力。
3. **登录**：WebView 里用邮箱验证码、GitHub 登录都可以；**Google 不允许在内嵌 WebView 里登录**（会报 `disallowed_useragent`）。
   两种处理：
   - P0：WebView 里登录，Google 登录的按钮在 Duolo 里隐藏或提示"用其他方式登录"。
   - P1：用 ReadmeX 原生 App 那套登录——Duolo 在系统浏览器里打开 ReadmeX 授权页，回调到 Duolo（本机回环端口或 `duolo://`），
     换到会话后写进 WebView 的 Cookie。ReadmeX 要给 Duolo 加一个回调地址；Tauri 设置 WebView Cookie 的接口要先确认。
4. 新消息提醒（P1）：侧边栏"社区"上的未读数。WebView 页面通过受限的 `postMessage` 或 Duolo 用 ReadmeX 的接口查未读数，
   放到后面定。

### C. Duolo 自己画聊天界面，调 ReadmeX 的接口（和 ReadmeX 的原生 App 一样）

体验最好：和 Duolo 风格一致、Duolo 的 14 种语言、手机端也能做、可以和任务联动（把任务、改动、审阅结果一键发到群里）。
但工作量最大：消息列表、输入框、表情、图片、@Readmex、实时推送都要重做一遍，还要跟着 ReadmeX 改；ReadmeX 的接口要当成对外稳定的协议来维护；
ReadmeX 服务端的报错只有中英文。

建议先做 B，用起来以后看哪些地方需要和 Duolo 深度结合，再决定要不要局部做 C（比如"把这个任务发到社区"只需要一个发消息接口，不用整个聊天界面）。

## 推荐方案的步骤

| 步 | 内容 | 仓库 |
|---|---|---|
| 1 | 嵌入页支持顶层打开：直接跳转登录、`?lang=`、链接新窗口 | ReadmeX（接在任务 114 后面） |
| 2 | 插件接口新增"外部网站视图"能力，宿主实现子 WebView（或单独窗口）、导航限制、外链交系统浏览器 | Duolo |
| 3 | 内置插件 `duolo.community`：侧边栏入口 + 打开 Duolo 官方社区；14 种语言的入口文案和提示 | Duolo |
| 4 | 三个平台实测：登录（邮箱、GitHub）、重开 Duolo 后仍登录、发消息、外链、切换语言 | 两边 |
| 5（P1） | 系统浏览器登录（支持 Google）、未读数、"把任务发到社区" | 两边 |

## 风险

- ReadmeX 是邀请制的话，没有邀请的 Duolo 用户进不了群，只能看到登录卡片（见问题 4）。
- 多 WebView 是 Tauri 的 `unstable` 特性，升级 Tauri 时可能要改；单独窗口则没有这个问题。
- ReadmeX 页面里出错、加载慢，Duolo 只能显示"加载失败，重试"，没法细说原因。

## 需要你确认的

1. **接法**：先做 B（Duolo 开 WebView 加载 ReadmeX 嵌入页），C 以后按需局部做。可以吗？
2. **接哪个社区**：只接 Duolo 官方社区（固定一个，比如 `readmex.com/c/duolo`），还是也支持"当前项目在 ReadmeX 上的社区"
   （按项目的 GitHub 仓库地址匹配 ReadmeX 的项目社区，找到就在项目菜单里多一个入口）？官方社区的 slug 是什么，已经建好了吗？
3. **放在哪**：主窗口里的一个视图（侧边栏点"社区"，右边整块显示聊天；要开 Tauri 多 WebView）还是单独一个窗口？
4. **准入**：ReadmeX 现在是邀请制的话，Duolo 用户是否自动准入，或者只放开 Duolo 官方社区？这是 ReadmeX 的策略，需要你定。
5. **ReadmeX 的改动**：接在任务 114 里一起做，还是等 114 合并后单开一个任务？
