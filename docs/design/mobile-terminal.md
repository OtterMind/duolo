# 手机上的终端：和 Orca 逐项对照

状态：第一版已实现（电脑端、iOS、Android）。用法和消息格式见 docs/mobile.md 的「手机上的终端」。

目标：任何 Agent 的任务都能在手机上看终端、在终端里输入，遇到聊天界面处理不了的情况（扩展自己画的表单、
卡住的提示、要按特定键的程序）也能在手机上解决。做法参照 Orca 的手机终端（`mobile/src/terminal/`），
但不改 Duolo 的架构：仍然是电脑上的引擎持有终端会话，手机经现有的端到端加密连接收发，不新开端口、不加服务端逻辑。

## 怎么接进现有架构

- `duolo-pty`：会话的输出除了给电脑的界面，还给登记的旁听者（`Session::watch`）；登记时在解析器的锁里拍一张快照
  （`Mirror`：vt100 的画面、最近 192 KB 回滚、光标和模式），所以快照和之后的输出既不丢也不重。
- `duolo-engine`：`watch_terminal` / `unwatch_terminal` / `terminal_watched`，任务在聊天模式下时回 `terminalInChat`。
  新增 `Command::SetSurface`，手机可以把聊天模式切回终端。
- `duolo-link/terminal.rs`：每条流的窗口、合帧、积压、心跳、重发去重都在这里；只通过 `Terminals` 接口找宿主，
  不认识引擎。流的锁里从不调用宿主（不和 PTY 的读线程互相等）。
- `duolo-host`：`PhoneTerminals` 实现 `Terminals`，手机的输入走 `Engine::write`，和电脑上打字一样算用户接管。
- 手机：核心库（`DuoloKit/Terminal`、`core/Terminal.kt`）管消息、帧号、键码、输入编号；界面只负责画和转发按键，
  画终端的网页 `mobile/terminal/` 两端打包同一份（xterm.js 6.0.0 + unicode11 + web-links，压缩后约 130 KB）。

## 对照表

「做了」是和 Orca 行为一致；「改了」是按 Duolo 的情况换了做法；「以后」是第一版没做的。

| Orca | Duolo | 说明 |
|---|---|---|
| 先发序列化的缓冲区快照，再发实时输出（`terminal-stream-subscribe`、`terminal-snapshot-byte-budget`） | 做了 | 快照来自 vt100 的画面加回滚，回滚上限 192 KB |
| 断线后恢复（`terminal-stream-resume`） | 做了 | 电脑在手机离线时忘掉它的流，手机重新连上后自动开新流、拿新快照 |
| 输出确认窗口、积压后重新快照（`output-flow/terminal-output-ack`） | 做了 | 窗口 192 KB；积压超过 1 MB 丢掉积压、窗口空了重发快照 |
| 合并写入（`terminal-write-coalescer`） | 做了 | 电脑端 16 毫秒合一帧，一帧最多 48 KB；手机按顺序写入 xterm，写完才确认 |
| 帧号断了要求重新同步 | 做了 | `terminal_ack` 带 `resync`，等到 `reset` 帧前忽略其他帧 |
| 输入编号、去重、按序写入（`input-delivery`、`terminal-send-request`） | 做了 | `seq` 连续编号，电脑按编号去重；3 秒没确认重发；输出帧带 `input` 表示打到了哪 |
| 不连接时不发输入（`terminal-input-connection-gate`） | 做了 | 电脑不在线时输入不发；重新连上是新流，之前没确认的不重发（不知道打没打进去） |
| 查询的回答不当作输入（query-reply 标记） | 做了 | 手机上 xterm 的回答（DA、CPR、DSR、焦点、OSC、DCS、DECRPM、窗口报告）不发给电脑，由电脑的终端回答；规则在契约 `replies` |
| 按键栏：Esc、Tab、方向键、Ctrl 组合（`terminal-key-definitions`、`MobileTerminalToolbar`） | 做了 | 键码表在契约 `keys.plain`，三端测试核对 |
| 按住不放的修饰键（`terminal-sticky-modifiers`） | 做了 | Ctrl / Alt 按一下保持到下一个键；修饰参数按 xterm 规则（`keys.modified`、`keys.text`） |
| 长按连发（`terminal-accessory-repeat`） | 做了 | 方向键 400 毫秒后每 60 毫秒一次 |
| 应用光标模式（`terminal-key-mode-encoding`） | 做了 | 页面上报 DECCKM，方向键、Home、End 改发 SS3 |
| 更多按键面板（`MobileTerminalMoreKeysSheet`） | 做了 | Home/End/PgUp/PgDn/Ins/Del、F1–F12、更多 Ctrl 组合 |
| 粘贴 | 做了 | 程序要求时包上 bracketed paste（xterm 自己处理）；超过 32 KB 按字符边界分条 |
| 输入法（隐藏输入框、预编辑，`live-input`） | 改了 | 直接用 xterm 自己的隐藏 textarea，组字由 WebView 处理；只看不输入时不让它拿焦点 |
| 宽字符（Unicode 11） | 做了 | 和电脑端一样加载 unicode11，中文和 emoji 的宽度一致 |
| 链接点开（`use-mobile-terminal-link-open`） | 做了 | localhost 地址在应用里经电脑打开，其他交给系统浏览器 |
| 复制屏幕文字 | 改了 | 第一版复制整个缓冲区的文字；Orca 有拖选覆盖层（`document/selection`），见「以后」 |
| 适配宽度、两指缩放（`viewport/terminal-grid-fit`、`fit-scale`） | 做了 | 按电脑的列数算字号铺满宽度，缩放后可以横向滑动；缩放比例记住 |
| 单指滚动回滚（`pointer-input/terminal-gesture-input`） | 做了 | 按行滚动 xterm 的回滚 |
| 键盘避让（`keyboard/terminal-keyboard-avoidance-lift`） | 改了 | 用系统的键盘避让（iOS 安全区、Android `imePadding`），按键栏贴着键盘 |
| 收起键盘（`terminal-keyboard-dismiss`） | 做了 | 按键栏上的按钮 |
| 电脑端显示谁在看（driver 标识） | 做了 | 任务页显示「手机正在显示这个终端」 |
| 手机宽度模式（调整 PTY 大小再还原） | 以后 | 第一版不改终端大小，只用电脑的列数（Orca 的「桌面宽度」模式）；改大小会让电脑上的画面跟着重排 |
| 预测回显 | 以后 | 输入延迟明显时再做 |
| 方向盘（`MobileTerminalDirectionPad`） | 以后 | 现在是四个方向键 |
| 输入历史面板（`terminal-input-history`、`MobileTerminalHistorySheet`） | 以后 | |
| 快捷命令、自定义按键（`quick-commands`、`terminal-custom-keys`） | 以后 | |
| Agent 专用按键（`send-agent-smart-key`） | 以后 | 按 Agent 区分的键要写进插件声明（docs/agents.md），不写死 |
| 拖选文字（`document/selection`） | 以后 | |
| OSC 52 剪贴板、鼠标上报 | 以后 | 鼠标模式下页面已经上报 `mouse`，还没有把触摸转成鼠标事件 |
| 字体、字号设置（`terminal-font-settings`） | 以后 | 现在用系统等宽字体，缩放记住比例 |
| 多个终端、新建 shell（`session/creation`、`pane-layout`） | 以后 | 现在只看任务写代码的 Agent 的终端 |
| WSL 等远程主机上的任务 | 以后 | 回 `terminalRemoteHost` |
| 进入输入前要求解锁 | 以后 | 配好对的手机本来就能让 Agent 运行命令；需要时再加系统认证 |

## 验证

- 三端测试都读 `mobile/contract/terminal.json`：消息样例、帧的处理顺序、键码表、回答过滤、上限。
- 电脑端 `crates/duolo-link/src/terminal/tests.rs`：快照后直播、确认窗口、落后重新快照、resync、输入去重和顺序、
  大小变化和进程退出、拒绝的各种情况、关闭和离线、关掉开关立即结束。
- 手机端 `TerminalTests.swift`、`TerminalTest.kt` 和 `SyncTest.kt` 的 `TerminalSyncTest`：经假中继打开、快照、确认、输入、
  resync、结束，以及断线重连后开新流。
- 页面：用 WebKit 加载 `mobile/terminal/terminal.html`，喂和手机一样的消息，核对写完确认、键盘输入、方向键、粘贴、
  模式上报、复制文字，以及 80 列铺满宽度时中文和 emoji 对齐。
- 联调沙箱（`pnpm mobile-sandbox`）的模拟电脑支持 `terminal` 和 `set_surface`：一个会回显的假 shell。
