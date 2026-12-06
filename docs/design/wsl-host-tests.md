# WSL 远程主机的测试场景

[wsl-host.md](wsl-host.md) 的配套：Orca、T3 Code 的用户在 WSL 上遇到过的问题，每条对应我们的哪个测试、在哪一层跑。
新问题先在这里加一行，再写测试。

## 一、和 Orca、T3 Code 的对比（2026-12）

| | Orca | T3 Code | Duolo |
|---|---|---|---|
| WSL 相关单元测试 | 78 个测试文件（大多是界面和搬家流程） | 约 10 个，`wsl.exe` 是模拟的 | `duolo-host` 的单元测试 + 本机进程集成测试 |
| 真实 WSL 的端到端测试 | 1 个流程（在 WSL 里打开终端、启动 Agent，重复 3 次），只在手动触发或被调用时跑；粘贴、图片、发行版停止的测试已撤掉 | 没有；Windows 测试也只能手动触发 | 每次推送都跑：9 个场景 × WSL 2 / WSL 1 / Windows Server 2022 × 3 轮 |
| 干净 Linux 上能不能跑 | 部署时探测 glibc | 依赖发行版里装的 Node | 每次推送：检查链接的库和 glibc 版本，在 3 个干净镜像（x86_64 和 ARM 各一遍）里跑完整流程，Alpine 必须被明确拒绝 |
| "确实跑了"的检查 | 有（核对 3 次都执行了） | 无 | 有：先列出应跑的场景数，再核对通过数；跑了 0 个算失败 |
| 发行版的 WSL 版本 | 读注册表的 `Version`（实际是文件系统格式，见下文第 13 条），部署时再看 `uname -r` | 解析 `wsl -l -v` 的文字 | 读注册表的 `Flags` 的 `0x8` 位，CI 用 WSL 1 和 WSL 2 各验证一次 |

## 二、测试层级

| 层级 | 在哪跑 | 位置 |
|---|---|---|
| 单元 | 每个平台 | `crates/duolo-host/src/{wsl,hosts,client}.rs` 的 `tests` |
| 本机进程 | macOS、Linux（真的 `duolo serve` 子进程，用 `sh` 脚本模拟出问题的主机） | `crates/duolo-cli/tests/host_scenarios.rs`、`serve.rs` |
| 干净容器 | CI 的 `linux-cli`：x86_64 和 ARM；ubuntu:22.04、ubuntu:24.04、debian:bookworm-slim，非 root 用户，Alpine；`docker exec` 代替 `wsl.exe` | `crates/duolo-host/tests/remote_host.rs` 的 `container_*`、`unsupported_*`；`scripts/ci/remote-host-containers.sh` |
| 真实 WSL | CI 的 `wsl`：Windows 最新版上 WSL 2 和 WSL 1，Windows Server 2022 上 WSL 1；固定版本的 Ubuntu 24.04 镜像，`wsl --import`。WSL 1 的两项失败时只提醒、不挡合并：runner 上的 WSL 1 会一连几分钟出错（60 秒没有回应、"找不到"、连接断开），红了要看日志 | `remote_host.rs` 的 `wsl_*`；`scripts/ci/remote-host-wsl.ps1` |

本地跑容器那一层：先编译 Linux 版（`cargo build -p duolo-cli --no-default-features`，Mac 上用 Docker 编译），再
`scripts/ci/remote-host-containers.sh <linux 版 duolo>`。

## 三、场景

"层级"一列：单 = 单元，本 = 本机进程，容 = 干净容器，W = 真实 WSL。

| # | 场景 | 别人的问题 | 我们的测试 | 层级 |
|---|---|---|---|---|
| 1 | 没装 WSL 的电脑不启动任何 WSL 相关的东西 | T3 #27723（弹出 WSL 安装），Orca #40771（每 5 分钟跑一次 `wsl.exe`，弹出 UAC） | `detects_without_starting_anything`、`no_file_means_no_hosts`；探测只读注册表 | 单 |
| 2 | `wsl.exe` 用系统目录里的那个 | Orca #45172（十处从 PATH 找 `wsl.exe`） | `wsl_exe_is_windows_own` | 单 |
| 3 | 发行版名字不是 ASCII、带标点 | Orca #51540（乱码，不能用） | `lists_the_users_distros_default_first`、`starts_serve_without_letting_wsl_rewrite_the_arguments`、`wsl_unusual_distro_name`（现在的 WSL 不接受非 ASCII 名字，CI 里改用 `Duolo.e2e_test-1`） | 单、W |
| 4 | `wsl.exe` 的报错是 UTF-16 | Orca #51600（非英文 Windows 上乱码） | `reads_wsl_exe_messages_in_either_encoding`、`a_wsl_exe_error_is_reported_as_it_reads`、`wsl_unknown_distro_fails_with_a_readable_reason`（Windows Server 2022 自带的 WSL 把报错用 UTF-16 写在标准输出，CI 就是在这里抓到的） | 单、W |
| 5 | 连接前有别的输出（登录提示、`.bashrc`） | T3 #3709（静默卡在"Connecting to WSL…"） | `output_before_the_protocol_is_skipped` | 本 |
| 6 | 主机一启动就崩溃 | T3 #14393（一直显示连接中） | `a_host_that_crashes_on_start_fails_fast_with_its_log`、`a_host_that_goes_away_fails` | 本 |
| 7 | 发行版在连接中被停掉（`wsl --terminate`、`--shutdown`） | T3 #14393；Orca 撤掉了这个测试 | `wsl_distro_stopping_is_reported_and_recovers`（报"连接断开"，重连恢复） | W |
| 8 | 发行版不存在或已卸载 | Orca #33085 | `wsl_unknown_distro_fails_with_a_readable_reason`、`calls_to_a_host_that_isnt_there_say_so` | 单、W |
| 9 | 版本不一致、装坏的程序 | T3 #19735、#48433（截断的二进制被装上，反复崩溃） | `a_host_of_another_build_is_refused`、`installs_a_build_that_runs_and_keeps_two`（坏包、跑不起来的程序都不替换已装的）、`downloads_only_what_matches_its_checksum` | 单、本 |
| 10 | 旧主机没退，挡住重连 | T3 #19735、#26200（端口被占用） | `reconnecting_replaces_the_old_host`、`*_reconnect_keeps_one_host`（发行版里只剩一个 `serve`） | 本、容、W |
| 11 | 退出、崩溃后 Linux 里有残留进程 | Orca #19316（只结束了 `wsl.exe`） | `a_hung_host_is_ended_with_its_children`、`*_desktop_crash_ends_the_host`（只杀启动器，`serve` 自己退出）、每个场景结尾的 `nothing_left` | 本、容、W |
| 12 | 每次调用都起一个 `wsl.exe`，界面卡死 | Orca #53572、#20497、#11363 | `calls_are_fast_in_a_row_and_at_once`、`installs_and_serves` 里的 200 次连续调用和 8 线程并发（记录 p50 / p95） | 本、容、W |
| 13 | 判断发行版是 WSL 1 还是 2 | Orca 读注册表的 `Version`，那是文件系统格式，新发行版都是 2 | `lists_the_users_distros_default_first`（按 `Flags`）、`wsl_installs_and_serves`（和设定的 WSL 版本核对） | 单、W |
| 14 | 大量输出被切碎、拼得很慢 | Orca #56126 | `many_projects_with_any_names_arrive_whole`（150 个项目的快照） | 本 |
| 15 | 路径里有空格、中文、`$`、引号 | T3（`--exec` 的注释）、多处 | `reads_windows_paths_into_a_distro`、`many_projects_with_any_names_arrive_whole`、`container_user_with_a_space_in_home`、`installs_and_serves` 的项目名 | 单、本、容、W |
| 16 | 主机报告的是 Windows 路径 | T3 #16365，Orca #26290（WSL 里跑了 Windows 的 hook） | `the_host_reports_its_own_paths`、`installs_and_serves` 的 `projects_home` | 本、容、W |
| 17 | 不挂 Windows 盘或挂在别处 | T3 #8297（后端起不来），Orca #57157 | `wsl_works_without_windows_drives`、`wsl_adds_a_windows_project_under_a_custom_mount_root` | W |
| 18 | 精简的发行版缺系统库 | 我们自己的 libasound / libssl / libdbus | `check-linux-deps.sh`、干净镜像里直接跑 `--version` | 容 |
| 19 | 不支持的发行版（musl、NixOS、glibc 太旧） | Orca #33085 | `unsupported_distro_is_refused_with_a_reason`（Alpine） | 容 |
| 20 | ARM 版 | T3 #9504（缺 ARM 版后端），Orca #22186 | `linux-cli` 在 ARM 机器上整套再跑一遍；`release_file` 的单元测试 | 单、容 |
| 21 | `hosts.json` 写坏了 | T3 #4750、#34076（文件坏了整个应用空白） | `a_broken_file_is_reported_and_kept`、`hosts_are_saved_and_read_back` | 单 |
| 22 | 主机日志写得很多 | — | `a_host_that_floods_its_log_still_connects` | 本 |
| 23 | 正在连接时断开 | — | `disconnecting_while_connecting_stays_stopped` | 本 |
| 24 | 多台主机互不干扰 | Orca #45251（账号串了）的前提 | `several_hosts_keep_to_themselves` | 本 |
| 25 | 失败原因被"连接断开"覆盖 | 这批测试发现的 | `a_host_of_another_build_is_refused` 的后半段 | 本 |
| 26 | 非 root 用户、家目录带空格 | — | `container_user_with_a_space_in_home` | 容 |
| 27 | 粘贴给 WSL 里 Agent 的文件，Agent 读不到（拿到的是 `C:\…`） | Orca #48483 一类：Windows 的东西进了 WSL | `pasted_files_become_paths_in_the_distro`（发行版里的用 Linux 路径，Windows 文件夹用挂载的盘，其余上传）、`pasted_files_keep_their_name`、`installs_and_serves` 里上传中文名文件后在发行版里读回 | 单、容、W |
| 28 | 多个用户共用 `/tmp`，粘贴目录被别人占了 | 这批测试发现的（root 先建了 `/tmp/duolo-paste`，普通用户写不进去） | 粘贴的文件存进各自的 `~/.duolo/pastes`，7 天后清掉；`container_user_with_a_space_in_home` | 容 |
| 29 | 账号、用量按主机算 | Orca #45251、#48914；T3 #7858 | `usage_is_asked_of_the_tasks_host`；用量面板的"其他账号"、切换账号跟着任务走 | 本 |
| 30 | 手机看得到、操作得了 WSL 里的任务 | Orca #57733；T3 #16817、#13048 | `phones_see_a_remote_hosts_projects`、`commands_go_where_their_task_is`、`a_remote_overview_is_numbered_and_labelled`；契约样例里的远程任务（Rust、Swift、Kotlin 三端） | 单、本 |
| 31 | 调度 bot 看得到、操作得了 WSL 里的任务 | Orca #46387、#50215 | `wsl_cli.rs`（替身 `wsl.exe`：`status --json`、`ls`、`rename`、`send`、没装 Duolo 的提示）；CI 的 WSL 任务用真的 `wsl.exe` 跑 `status --json` | 本、W |
| 32 | 插件对 WSL 项目悄悄失效 | Orca #51917、#30852 | 事件和命令转到主机；碰任务目录、终端、授权的能力明确报 `pluginOnHost`（`remote_tasks_and_projects_are_told_apart`） | 单 |
| 33 | WSL 里的任务没有提醒、手机收不到推送 | Orca #57733 一类 | `remote_tasks_are_reminded_too`、`the_host_reports_its_tasks_states` | 单 |
| 34 | 语音热词用错了一边 | — | `voice_hears_a_remote_tasks_words` | 本 |
| 35 | 两边的远程任务编号算得不一样 | 这批工作的前提 | Rust `numbers_remote_tasks_as_the_ui_does` 和前端 `hosts.test.ts` 钉着同一组值（含中文主机名） | 单 |
| 36 | 主机卡住，桌面跟着卡住（快照循环、手机、插件都在等它） | 这次审查发现的 | 所有调用都有超时（界面命令 5 分钟，桌面自己的循环 10 秒），超时报 `hostNotResponding`；手机总览在后台取，快照循环只读缓存；`a_host_that_hangs_is_given_up_on` | 本 |
| 37 | 断开后一直失败，要手动重连 | T3 #14393、#13738 | 意外断开后按 2、5、15、30、60 秒自动重连，要用户处理的错误不重试，手动断开的不重连；`a_host_that_goes_away_comes_back_by_itself`、`reconnecting_gives_up_and_never_undoes_a_disconnect`、`wsl_distro_stopping_is_reported_and_recovers`（真实 WSL 里停掉发行版后自己恢复） | 本、W |
| 38 | 第一次连接下载安装时看起来卡住了 | T3 的"一直显示连接中" | 下载、安装期间状态是"正在安装 Duolo…" | 单 |
| 39 | 远程终端：打开、输入、调整大小、大量输出 | T3 #8361；Orca 唯一保留的 WSL 端到端测试就是终端 | `a_remote_terminal_works_over_the_connection`（本机 230 万字节）、`container_terminal_works`、`wsl_terminal_works`（WSL 1 和 WSL 2 的终端） | 本、容、W |
| 40 | 对远程任务点插件按钮报内部错误 | 这次审查发现的（`plugin_run` 被发给了主机） | 插件按钮固定在本机执行 | — |
| 41 | 断开的主机的任务还算"运行中" | 这次审查发现的 | `doesn't count a host's agents as running once it went away` | 单 |
| 42 | WSL 项目的定时任务建到了本机、看不到、操作不了 | 这次审查发现的（`input` 里的项目没被识别） | 界面：`shows a host's automations and sends what is done with them there`；手机：`commands_go_where_their_task_is`（`automation` 字段） | 单 |
| 43 | 拖动排序远程项目不生效 | 这次审查发现的（`before` 没被转换） | `moves a project only among its own host's` | 单 |
| 44 | `hosts.json` 坏了以后再也加不了主机 | T3 #4750 一类 | 改列表时把坏文件留存为 `hosts.json.broken-<时间>`，从空列表开始；`a_broken_file_is_set_aside_when_changing_the_list` | 单 |
| 45 | 桌面更新重启后，WSL 里原来在跑的 Agent 没接上（本机的会接上） | 这次审查发现的 | 更新前让每台连着的主机标记它在跑的 Agent，主机下次启动时接回，只接一次；`a_hosts_agents_resume_after_an_update_restart` | 本 |
| 46 | 退出时不提醒 WSL 里还开着的 Agent，退出就被结束了 | 合并后台模式时发现的 | 主机在 `task-states` 里报告开着的会话和审阅数（`live`），桌面退出前把它们算进去；`a_hosts_agents_resume_after_an_update_restart` 检查报告 | 本 |
| 47 | 打字回显慢、别的终端刷屏时打字卡顿 | Orca 为此给每个会话设了水位线（`daemon-stream-backpressure.ts`） | 每个按键经连接写过去，计时到回显回来；另开一个终端用 `yes` 刷屏时再测一遍，日志里记 p50、p95、最大值；`typing_stays_quick_while_another_terminal_floods`（本机进程）、`container_typing_stays_quick`、`wsl_typing_stays_quick` | 本、容、W |
| 48 | WSL 里的 Agent 没有登录配置里的 PATH、`SSH_AUTH_SOCK`；用了 Windows 那边的 `duolo`、hook | T3 #35168、#5740、#11872；Orca #26290、#48483 | 在主机的 `~/.profile` 里设变量、`SSH_AUTH_SOCK` 和 PATH 目录，经连接启动一个把环境写下来的测试 Agent：三样都要有，`duolo` 是主机上装的 Linux 版，`DUOLO_*` 里没有 Windows 路径；`container_agents_get_the_login_environment`、`wsl_agents_get_the_login_environment` | 容、W |
| 49 | 每调用一次 `gh` 漏一个 `dbus-daemon`，直到 inotify 耗尽 | T3 #23603 | Linux 上没有会话总线时，Duolo 自己调用的 `gh` 带 `DBUS_SESSION_BUS_ADDRESS=disabled:`（照 T3 的判断：地址、`/run/user/<uid>/bus`、`dbus-session` 文件）；`gh_starts_no_bus_of_its_own`。在 Ubuntu 24.04 的 `gh` 2.45 上复现过：三次调用留下三个，带上之后一个不留；token 存在配置文件里时照样读得到。Agent 自己运行的 `gh` 不在此列 | 单 |
| 50 | 读登录 shell 的环境后，shell 配置启动的进程留下来 | 这次实测发现的（一台 Mac 上留着 5 天前的两个） | 读完按进程树结束；`a_shell_that_stays_is_ended_with_what_it_started` | 单 |
| 51 | Ubuntu 20.04、Debian 11 装不上（`GLIBC_2.32 not found`），Alpine 报的是加载器的原文 | 内网 Windows 实测发现；Orca #33085 | 在 Ubuntu 20.04 里编译（glibc 2.31），`check-linux-deps.sh` 卡住 2.31；探测时读 C 库，太旧、musl 在下载前说明；`a_distro_without_a_new_enough_glibc_is_refused_plainly`、`unsupported_distro_is_refused_with_a_reason`（Alpine 容器）；内网 Windows 上 Ubuntu 20.04 走全部 WSL 场景 | 单、容、W |
| 52 | 主机卡住不回应时，桌面放弃了，发行版里的 `duolo serve` 和它的子进程还在；WSL 卡死时主机一直"正在连接" | Orca #19316；内网 Windows 上全新的 Ubuntu 24.04（WSL 1）第一次连接有一次 60 秒没回应；CI 的 Windows Server 2022 上 `wsl --terminate` 之后 `wsl.exe` 全部卡住 | `serve` 启动时把进程号记在 `~/.duolo/run/serve-<编号>.pid`，桌面放弃一台还在输出的主机时进发行版按 `/proc` 结束它和子进程；探测、安装的脚本 120 秒没结果就报"主机没有响应"；`a_hung_serve_is_ended_with_its_children`（Linux）、`a_hung_script_is_given_up_on`、`wsl_a_hung_host_is_ended_in_the_distro` | 单、W |

## 四、还没覆盖的（随后面的步骤补）

| 场景 | 别人的问题 | 什么时候补 |
|---|---|---|
| 项目在 `/mnt/c` 上时提示会很慢 | T3 #36675、#37045 | 第 4 步（界面） |
| 启动外部程序不闪控制台窗口 | T3 #36791，Orca #41125 | 第 4 步，手动清单 |
| 中文 Windows 上的 `wsl.exe` 报错 | Orca #51600 | 单元测试已覆盖解码；真机放进手动清单 |
