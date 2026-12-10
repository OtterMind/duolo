# Duolo 社区设计稿

方案见 [docs/readmex-community.md](../../readmex-community.md)。在线画布（可评论）：https://claude.ai/artifact/PdYRhtMQQUaih4Vt2QGk7y

字体和 Duolo 一致：正文 Roboto 13px，代码 Hack。每张稿都有能直接用浏览器打开的 `.html` 和一张 `.png` 截图。人名和内容都是示例。

| 稿 | 说明 |
|---|---|
| [Main](Main.html)（[截图](Main.png)） | 聊天在右侧，和任务并排。头像上的蓝点表示这个人的 Agent 在跑。点左下角图标或 × 收起；顶部灯泡是"提需求或 bug" |
| [Rail](Rail.html)（[截图](Rail.png)） | Agent 叫你时，聊天收起，只留一个图标和未读点 |
| [SignIn](SignIn.html)（[截图](SignIn.png)） | 第一次打开：用 ReadmeX 账号登录 |
| [Feedback](Feedback.html)（[截图](Feedback.png)） | 一句话提需求或 bug，可能重复时点"是这个"就行。登录了 `gh` 用你自己的 GitHub 账号提交；没登录由 Duolo 代你提交（`Feedback.html?bot`，[截图](Feedback-bot.png)）。提交后（[截图](Feedback-sent.png)） |
| [Fixed](Fixed.html)（[截图](Fixed.png)） | 修好了提醒你在哪个版本修好，可以直接重启更新；右边是"我的反馈"和每条的状态 |

`source/` 是画布的原始文件，改完可以重新传回画布。
