# 提需求和 bug

状态：**已完成，轻量版**，还没在真的 GitHub 上走过一遍。社区聊天放在后面做，见 [readmex-community.md](readmex-community.md)；
两件事互不依赖，反馈不经过 ReadmeX。

## 目标

- 一句话就能给 Duolo 提需求或 bug，不填表。
- 提上去就是 [OtterMind/duolo](https://github.com/OtterMind/duolo) 的 GitHub issue，开发者在 GitHub 上照常处理。
- 修好了，提的人知道在哪个版本修好的。

能交给 GitHub 的都交给 GitHub：不自建服务、不存数据、不在 Duolo 里跟踪进度。

## 用户看到的样子

1. **入口**：侧边栏底部的灯泡按钮。社区抽屉做好以后，抽屉顶部也放一个。
2. **写一句话**：一个输入框，下面一行写明会附上什么（Duolo 版本、平台、系统版本）。最多 4000 字，超过时提示并且不能发送。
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
| 插件 | `plugins/duolo.feedback/`：命令 `status`（`gh` 登录的账号、附带的信息）、`submit`（`gh issue create`）、`link`（预填好的新建 issue 地址） |
| 窗口 | `app/src/plugins/feedback/` |
| 侧边栏按钮 | 插件贡献点 `app_actions`（`duolo-plugin-api` 的 manifest），按钮打开插件的全局窗口 |
| 修好了回复 | `scripts/ci/fixed-issues.mjs`，在 `release-published.yml` 里运行，见 [release.md](release.md) "修好了哪些 issue" |

- 内置插件只通过 `duolo-plugin-api` 和内核打交道，内核不认识这个插件。
- 浏览器地址超过 8000 字节时（大约 2500 个中文字），GitHub 打不开，插件提示删短一些或登录 `gh`；不悄悄截断用户的话。
- 修好的 issue 怎么认：上一个正式版到这一版之间合并的 PR 关闭的 issue，加上提交说明里写了 `Fixes #12` 的；之后被回滚的不算。
  草稿和预发布不回复。重复运行不会重复回复。

## 有意不做的

- **由 Duolo 代提**：没有 GitHub 账号的人提不了。Duolo 的用户基本是开发者，先不为这部分人建服务和机器人账号。
- **查相似 issue、"我也遇到了"**：重复的由维护者在 GitHub 上标记。
- **"我的反馈"列表、在 Duolo 里弹"已修复"通知**：GitHub 已经会通知，也能在 GitHub 上看到自己提的 issue。
- **截图、Agent 拟标题、自动去掉隐私信息**：用户写什么就发什么，发之前能看到会附上的信息。
