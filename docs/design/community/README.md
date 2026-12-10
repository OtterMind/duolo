# Duolo 社区设计稿

方案见 [docs/readmex-community.md](../../readmex-community.md)。在线画布（可评论）：https://claude.ai/artifact/PdYRhtMQQUaih4Vt2QGk7y

每张稿都有一个能直接用浏览器打开的 `.html`（字体从 Google Fonts 加载）和一张 `.png` 截图。人名、作品名和数字都是示例。

| 稿 | 说明 |
|---|---|
| [Main](Main.html)（[截图](Main.png)） | 等 Agent 时，社区在右侧抽屉里。头像外转圈 = 这个人的 Agent 正在跑。点左下角社区图标或 × 可以收起/打开 |
| [Rail](Rail.html)（[截图](Rail.png)） | Agent 需要你时，聊天自动缩成窄栏，只记未读和 @你，不弹提醒 |
| [SignIn](SignIn.html)（[截图](SignIn.png)） | 第一次打开：GitHub / Google 在浏览器里登录，或邮箱登录 |
| [Share](Share.html)（[截图](Share.png)） | 分享任务卡片：勾选带上什么，右边预览跟着变；像密钥的内容自动遮住 |
| [Relay](Relay.html)（[截图](Relay.png)） | 卡片详情：谁接力了、Claude 和 Codex 谁跑得好；右边一键接力到自己的项目 |
| [Showcase](Showcase.html)（[截图](Showcase.png)） | 作品墙（第二期）：每个方块是一个任务，橙色 Claude、蓝色 Codex |

`source/` 是画布的原始文件（`.dc.html` 和 `canvas.json`），改完可以重新传回画布。
