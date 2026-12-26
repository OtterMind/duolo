# 性能：没人操作时不花钱

目标：窗口在前台、几个 Agent 在跑、用户不操作时，Duolo 整体（含它启动的子进程）CPU 和 GPU 都在个位数。

这份文档来自一次实际的排查（#172）：0.2.32 上 6 个任务挂着 Agent，界面每帧重画，后台每秒起十几个 git，
合计约 120% CPU、14% GPU；修完是 7% CPU、0% GPU。两个原因都不显眼，下面的规矩就是为了不再犯。

## 怎么量

- **算上子进程**。一个应用是主进程、WebKit 的 GPU 进程和内容进程（Windows 上是 WebView2 的几个进程）。
  主进程起的短命子进程（git）量的时候早就退出了，只数还活着的进程会漏掉它们；它们的 CPU 记在主进程的
  `child_user_time` / `child_system_time`（rusage）里。#172 里漏掉的这部分是大头：主进程自己 4%，它起的 git 79%。
- **按进程拆开看**，原因各不相同：
  - WebKit GPU 进程和内容进程高：界面在重画，看下面"界面"一节；
  - 主进程的子进程高：后台在起进程，按命令行数一数是谁（每 5 ms 看一次 `ps -axo pid=,ppid=,args=`，
    记下父进程是 Duolo 的）；
  - 主进程自己高：轮询循环或锁上的活儿。
- **修改前后在同样条件下比**：都用 release 构建（debug 版的 Rust 没优化），窗口状态一样（前台 / 后台 / 隐藏），
  任务数和在写的 Agent 数一样，先放两三分钟再量 60 秒。
- **不动自己正在用的 Duolo**：用另一个名字和 bundle id 打包，配一个全新的 `DUOLO_HOME`，两份可以同时开：
  `pnpm tauri build --bundles app --config '{"productName":"Duolo After","identifier":"io.duolo.perf.after"}'`。
  `config.toml` 里把 Agent 的 `command` 换成一个假脚本（每秒输出一行算"在写"，打个提示符等着算"空闲"），
  负载就能重现。不带 `DUOLO_HOME` 运行任何 Duolo 二进制都会改写 `~/.duolo/bin/duolo`。
  release 版会自动下载并安装正式版本，把这份换成正式的 Duolo（bundle id 也换回来）：先在那个 `DUOLO_HOME` 的
  `settings.json` 里写上 `"auto_check_updates": false`。
- 工具：`scripts/measure-resources.py Duolo --by-process`（CPU、GPU、唤醒次数，含回收的子进程；`--by-process`
  每个进程一行，子进程的 CPU 单独列出来；两份同名的应用用主进程的 pid 区分）；
  Safari Web Inspector 的 Timelines（Rendering Frames、Layout & Rendering）看谁在触发重画；
  系统的"减弱动态效果"或临时去掉某个动画做对照。

## 后台的周期性工作

起一个进程不便宜：一个 git 要 10–20 ms CPU。**每 N 秒 × 每个任务 × 每次几个进程**，任务一多就是每秒十几个。
加周期性的工作前先把这笔账算出来，写在注释里。

- **只在结果可能变的时候算**。改动统计（`duolo-engine/src/diffs.rs`）按需要分级：Agent 在写或用户正看着的
  （`Need::Live`）从 10 秒起，最长 30 秒；其他的（包括窗口隐藏时、没人看的定时检查）最长 5 分钟。结果没变就把
  间隔翻倍，Agent 重新开始写时退回 10 秒（`Diffs::wake`）。
- **有信号就马上算**，而不是靠缩短间隔去追：Agent 一轮结束（`Diffs::touch`）、git 有了动作
  （`duolo_git::refs_stamp`）。两次之间仍至少隔 3 秒。
- **先用不起进程的便宜检查决定要不要做贵的**。`refs_stamp` 读 HEAD 和分支指针的内容（提交号），再看 packed-refs、
  config 和 `FETCH_HEAD` 的修改时间、大小、ctime 和 inode，不起 git。照 Orca 的做法：能读内容的不看时间；
  文件刚写过不到 2 秒的戳记不拿来证明"没变"（FAT 和网络盘的时间只精确到 2 秒，两次写入可能分不出来）。
  信号要挑会改变结果的：不看 index，暂存不改变统计，而编辑器每次 `git status` 都会重写它，看了它就又回到每 3 秒
  一次。
- **能沿用的中间结果就沿用，但要有期限**：戳记没变时沿用比较的起点（fork point），最多 1 分钟，因为戳记盖不全它依赖的
  refs（别的远程、基准分支删掉后退回的默认分支）；出错退回的结果不沿用，否则一次偶发失败会变成长期错误；开始统计前
  重读一次戳记。index 的位置从 git 目录直接算，不问 `git rev-parse`。
- **起进程本身的开销也算上**：macOS 的 `/usr/bin/git` 是个转发壳，每次先问 xcrun 开发工具在哪，
  `git --version` 的 13 ms CPU 里它占 9 ms。`duolo_git::git_command` 找一次真正的 git 记下来直接调，
  找不到（还没装开发工具）才走转发壳。
- **找程序也算慢活**：`process::find` 每次把 PATH 的每个目录、每种扩展名试一遍，有的 Windows 电脑上一次要 100 ms 以上，
  找不到的最慢。几十个 Agent 逐个问，曾经让引擎的锁和主线程一卡就是 20 秒。对所有 Agent 逐个问、或拿着锁问的用
  `process::find_known`（只看上次的结果，不定时重找），拿锁之前先用 `Registry::look_up_commands` 找好没找过的；
  要确定现在装没装的（环境检查、启动）才用 `find` / `resolve`，它们找到的也会记下来。
- **锁里不跑 git、不找程序**：新建任务、启动 Agent 都分成"拿锁取数据 → 放锁做慢事 → 拿锁登记"，登记前再查一次任务和
  Agent 还能不能用（`ops::create_task`、`ops::start_agent`）；一次启动多个 Agent 时每个之间放一次锁。测试用
  `held::slow_calls` 数这个线程拿着锁时找程序、跑命令的次数，新的流程照 `runs_nothing_slow_under_the_lock` 加一条。
- **单次的开销也要量，别只数次数**：用 `GIT_TRACE2_EVENT=<文件>` 启动应用，能记下每次 git 调用和它的耗时。
  #172 里统计频率已经对了，git 仍占 8%：`snapshot_tree` 每次从真 index 复制一份临时 index，刷新过的文件信息
  随临时文件丢掉；新检出的 worktree 里文件和 index 同一时刻写成（racily clean），每次 `add -A` 都把所有文件
  重新算哈希（176 ms，手动跑只要 40 ms）。现在链接 worktree 留一份"只刷新了文件信息"的真 index（`update-index
  --refresh`），真 index 一变就重建，下次从它开始。
- **缓存只能省时间，不能改结果**：上面那份 index 起初直接留下 `add -A` 之后的样子，结果跟踪的文件、忽略规则、
  `git gc` 保护的对象都和真 index 不一样了（新加进 `.gitignore` 的 `.env` 照样进快照，`add -f` 的文件漏掉，
  gc 之后树里缺文件）。缓存的东西要和原来的输入等价，有疑问就以原来的为准；同理，要拿来做决定（比如自动归档）
  的结果，动手前直接再算一次，别用几分钟前的缓存。缓存用不了时（目录写不进、被同时进行的另一次换掉）退回原来的
  做法，不能退成一个更差的（比如从空的 index 开始）。
- **慢的少做**：间隔至少是上次耗时的 5 倍，大仓库不会被一直压着。
- **不用文件监听代替轮询**：Linux 上监听装满 `node_modules` 的目录代价很大，三个平台也各不相同。
  Orca 用监听加 60 秒兜底，T3 Code 用一轮结束触发加翻倍退避，Duolo 取后者。
- 窗口隐藏时降级；界面的轮询用 `pollVisible`，看不见就停。
- **快照循环按事件跑，不按固定节拍**（`duolo-host` 的 `pace.rs`、`live::wait_for_round`）。一轮要拿引擎的锁、
  读别的进程的修改、重建所有任务的快照、交给界面、手机和插件，原来每 250 ms 一轮，空闲时也一样。现在：
  - **有变化就叫醒**：改了什么的地方拉响 `Engine::changes`（`duolo_core::wake::Signal`）——`Engine::update` 和读进
    别的进程的修改、记下事件、启动 Agent、开始关闭任务、Agent 终端的输出（包括输出结束）、会话记录有了新内容、
    聊天模式的输出、改动统计算完、远程主机上报、插件要提醒、界面和手机的命令（界面每几秒轮询的只读命令除外，
    见 `duolo_host::QUIET_COMMANDS`）。两轮之间至少隔 250 ms：有事件时界面和手机的延迟不比原来长，一阵输出只算一轮。
  - **没信号时退避兜底**：靠时钟到期的事（状态稳定 1.5 秒、Enter 补按、重试、改动统计、插件的提醒稳定期）没人拉信号。
    刚有变化（或 Agent 刚输出过）的 4 秒内仍每 250 ms 一轮；之后间隔是"距上次变化"的四分之一，最长 5 秒；窗口不在屏幕上
    又没有手机连着时最长 20 秒。`Engine::busy`（状态在稳定、Enter 没按完、审阅在跑）为真时算有变化。
  - **别的进程的修改先便宜地看**：两轮之间每秒看一次 `Engine::outside_stamp`：`state.json`、各 Agent 的钩子目录、
    事件目录里的 `.written`（任何进程记事件都会碰它，追加写文件不改目录的时间），和有 Agent 的任务的 git 指针文件（`duolo_git::refs_paths`，路径找一次缓存起来），都只 `stat` 修改时间、大小、
    inode，不读文件、不起进程，变了才跑一轮，那一轮再按内容细看（`refs_stamp`）。CLI 的 `duolo new`、`duolo send`、
    `duolo plan propose`、`duolo review` 记的事件，终端里的提交、切分支、fetch，都在一秒内被看到，和窗口在不在
    前台无关。戳记在读进修改之前拍，读的过程中别的进程又改的，下一次看就能发现。
  - **没变就不写**：`live.json` 内容变了才写；桌面运行期间拿着 `live.lock`，命令行看锁有没有人拿判断桌面开没开，
    不再靠每 2 秒重写一次当心跳。只有拿着锁的进程写；锁被别的进程占着（更新后重启、旧进程还没退出）时只每 2 秒
    试着拿锁，拿到后马上重写一次。拿不了锁（文件系统不支持、锁文件打不开）时，照命令行的办法看有没有别人拿着：
    有就不写，没有才退回每 2 秒的心跳。
  - **跟着的线程也一样**：会话记录线程没新内容时把间隔从 250 ms 翻倍到 5 秒，Agent 在干活时引擎叫醒它
    （`Watch::nudge`），先看文件大小再决定要不要打开读；插件宿主有事件排队就马上送，兜底每秒看一次；计划循环由快照
    循环看到新方案时叫醒，兜底 30 秒。
  - 计时类的显示（审阅用了多久、额度什么时候恢复）在界面上按 `useNow` 自己算，不靠后台推快照刷新；快照里只放时间点。
  - 加新的"会变的东西"时，想清楚谁来拉信号；只能靠时钟的，让 `Engine::busy` 在那段时间为真。

## 界面

- **无限动画只动整个元素的 `transform` / `opacity`**：作用在 HTML 元素或整个 `<svg>` 上，浏览器交给合成层
  （macOS 的 Core Animation，WebView2 和 WebKitGTK 的合成线程），不用重画。
- **不动 SVG 里面的元素**：`<path>`、`<circle>` 上的 `transform`，以及 `stroke-dashoffset`、`width`、`background`、
  `box-shadow`、`filter` 这类属性的动画，每帧都要重画整个图层，而且每个运行中的任务一份。
  #172 的侧边栏转圈就是转 SVG 里的弧，改成转整个 `<svg>`（背景圆是对称的，看起来一样）后，
  WebKit GPU 进程从 22% CPU / 14% GPU 降到 0.1% / 0%。
- **看不见的不跑**：窗口隐藏时 `html[data-page-hidden]` 暂停循环动画（`styles.css` 末尾的列表，新的循环动画要加进去）；
  折叠的分组不渲染行；`prefers-reduced-motion` 下停掉。
- 新加的循环动画写一个浏览器测试（参照 `visibility.browser.test.tsx` 里的转圈测试）：动画在哪个元素上、
  窗口隐藏时暂停。
