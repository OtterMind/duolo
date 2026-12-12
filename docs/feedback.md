# 提需求和 bug

状态：**已完成，轻量版**，还没在真的 GitHub 上走过一遍。社区聊天放在后面另做（设计在 `docs/readmex-community` 分支）；
两件事互不依赖，反馈不经过 ReadmeX。

## 目标

- 一句话就能给 Duolo 提需求或 bug，不填表。
- 提上去就是 [OtterMind/duolo](https://github.com/OtterMind/duolo) 的 GitHub issue，开发者在 GitHub 上照常处理。
- 修好了，提的人知道在哪个版本修好的。

能交给 GitHub 的都交给 GitHub：不自建服务、不存数据、不在 Duolo 里跟踪进度。

## 用户看到的样子

1. **入口**：侧边栏底部的灯泡按钮。社区抽屉做好以后，抽屉顶部也放一个。
2. **写一句话**：一个输入框，下面一行写明会附上什么（Duolo 版本、平台、系统版本）。没发出去就关掉窗口，再打开时写的还在；
   点窗口外面不关，用输入法时按 Esc 只结束输入，发送途中不能关。
3. **发送**：
   - 本机 `gh` 已登录：左下角写"用你的 GitHub 账号 xxx 提交"，点"发送"后直接建 issue，显示"已提交 #493，修好后 GitHub 会通知你"，可以点开 GitHub 看。
   - 没有 `gh` 或没登录：左下角写"将在浏览器里的 GitHub 页面提交"，按钮是"去 GitHub 提交"。点了在浏览器里打开填好标题和正文的新建 issue 页面，用户自己点提交，窗口关闭。
4. **修好了**：发版时在 issue 下回复"Fixed in vX.Y.Z"，GitHub 按用户自己的设置通知他（邮件、网页、手机）。

issue 的标题是用户写的第一行，正文是用户的原话，后面附上：

```
---
Duolo 0.9.2 (macos-aarch64) · macOS 15.3
Sent from Duolo
```

## 实现

| 部分 | 位置 |
|---|---|
| 插件 | `plugins/duolo.feedback/`：命令 `status`（仓库、`gh` 登录的账号、附带的信息）、`submit`（`gh issue create`） |
| 窗口 | `app/src/plugins/feedback/`：标题、正文和浏览器里的新建 issue 地址都在这里生成，两条路发出去的一样 |
| 侧边栏按钮 | 清单里的 `entries`，位置 `sidebar.footer`；打开网页用能力 `url:open`（见 [builtin-plugins.md](builtin-plugins.md) "新功能不改内核"） |
| 修好了回复 | `scripts/ci/fixed-issues.mjs`，在 `release-published.yml` 里运行，见 [release.md](release.md) "修好了哪些 issue" |

- 内置插件只通过 `duolo-plugin-api` 和内核打交道，内核不认识这个插件。
- **同一次提交只建一个 issue**：每次提交有一个编号，写在正文末尾的 HTML 注释里（GitHub 上看不到）。`gh` 等不到 GitHub 回答
  （GitHub 可能已经建好了）、或者用户再点一次发送时，先在这个人最近提的 issue 里按编号找，找到就直接用。
- 系统版本：macOS 用 `sw_vers`，Linux 读 `/etc/os-release`，Windows 读注册表（`ver` 的输出跟着系统语言和代码页变，会乱码）。
- 用 `gh` 提交没有字数限制（GitHub 允许 65536 字）。浏览器地址超过 8000 字节时（大约 800 个中文字或 7000 个英文字符），
  GitHub 打不开，窗口提示删短一些或登录 `gh`，按钮不能点；不悄悄截断用户的话。
- 修好的 issue 怎么认：沿主线（`--first-parent`）看上一个正式版到这一版之间合进来的每个 PR，算它关闭的 issue，加上它带进来的
  提交说明里写了 `Fixes #12` 的。之后被回滚的不算：回滚 PR 里任何一个提交，整个 PR 修的都撤回；回滚的又被回滚，再算回来。
  只有撤回了这段范围里的提交才算回滚，压缩合并的说明里提到的分支内部回滚不算。每个 PR 只查一次 GitHub。
- 草稿和预发布不回复。回复带着版本号做标记，重复运行不会重复回复；同一个 issue 后来又在新版本修好，会再回复一次。
  编号其实是 PR 的跳过；某个 issue 回复失败（锁定、删了）不影响其他的，最后让任务失败，好让人看到。

## 有意不做的

- **由 Duolo 代提**：没有 GitHub 账号的人提不了。Duolo 的用户基本是开发者，先不为这部分人建服务和机器人账号。
- **查相似 issue、"我也遇到了"**：重复的由维护者在 GitHub 上标记。
- **"我的反馈"列表、在 Duolo 里弹"已修复"通知**：GitHub 已经会通知，也能在 GitHub 上看到自己提的 issue。
- **截图、Agent 拟标题、自动去掉隐私信息**：用户写什么就发什么，发之前能看到会附上的信息。
