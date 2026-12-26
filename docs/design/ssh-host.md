# SSH 远程主机（已实现）

目标：在本机的 Duolo 里打开远程 Linux 服务器上的项目，worktree、git、Agent、终端都在服务器上跑。合上笔记本、断网、退出 Duolo，
服务器上的 Agent 继续干活，回来接着看。

第四节的 1～5 步已经实现，代码位置见第七节；和最初方案不同的地方已改在正文里。Orca 读的是 `stablyai/orca` 的 `main`（2026-12-25，提交 `1a00fcd5`），路径相对于它的仓库根目录，
`#编号` 指它的 GitHub issue。前置设计：[wsl-host.md](wsl-host.md)（远程主机、协议、界面编号，已实现）、
[background-service.md](background-service.md) 第四节第 4 条（独立的 `duolod`）。

---

## 结论

1. **大方向和 Orca 一致，主体已经有了**。Orca 最后的形态是"服务器上跑一个完整的无界面后端，桌面只当客户端"，Duolo 的 `duolo serve` 就是这个。
   主机列表、协议、快照合并、手机转发都可以沿用 WSL 那套。
2. **不能只把 `wsl.exe` 换成 `ssh`**。现在管道一断，`serve` 就停掉所有 Agent（`serve.rs` 读到 EOF 走 `shut_down`）。WSL 的管道在本机，
   几乎不断；SSH 天天断。所以远端要有一个**常驻的 `serve`**，SSH 连接只是接上去的一根线。这是最大的一块新工作。
3. **和 Orca 一样两套 SSH**：内置客户端（`russh`）加系统的 `ssh`。按配置自动选，用户也可以给每台服务器固定一套。
   两套收在 `duolo-ssh` 一个 crate 里，对外只有"在主机上跑一条命令，给出它的输入输出"，上层不知道用的是哪一套。
4. **不开端口**：远端常驻进程只监听 Unix socket，桌面经 `ssh … duolo serve --attach` 接上去。
5. **先修断流问题**：现在远程连接写不动时会卡住整台主机的引擎（第三节），WSL 很难碰到，SSH 一定会碰到。

---

## 一、对比

| 方面 | Orca | Duolo 现状（WSL） | SSH 的做法 |
|---|---|---|---|
| 远端跑什么 | `orcad`：完整的 Node 后端，另有单独的终端守护进程 | `duolo serve --stdio`，一个 Rust 程序 | 同一个程序，改成常驻 |
| 安装 | 经 SSH 传 orcad 和固定版本的 Node；没有匹配的 node-pty 时在远端现场编译（要 make、C++、python3） | 桌面下载、校验，经管道写入；glibc ≥ 2.31 | 沿用。**不需要 Node 和编译工具，这是我们的优势** |
| SSH 实现 | 内置 ssh2 库；遇到 ProxyCommand、ProxyJump、FIDO2、Kerberos、算法不合时改用系统 `ssh`（`ssh-transport-selection.ts`） | — | 同样两套：`russh`，配置需要时用系统 `ssh` |
| 怎么连到后端 | 远端监听回环 TCP 端口，走 `ssh -L` 加配对令牌；sshd 禁止转发时改用标准输入输出桥接（`orcad-managed-tunnel-transport.ts`） | 管道 | 直接用桥接，接 Unix socket |
| 断线、退出桌面 | Agent 继续跑，回来重新接上 | Agent 停 | Agent 继续跑 |
| 重连 | 9 次、约 100 秒后放弃（`ssh-connection-timing.ts`），至今仍有 #62305 | 5 次、约 2 分钟后放弃 | 网络类错误一直重试 |
| 空闲 | 15 分钟没有客户端和工作就退出（`orcad-idle-exit.ts`） | 跟着桌面 | 同 Orca |
| 升级 | 终端在单独的守护进程里，升级不断终端；代价是一整套激活、回滚、终端清点（`managed-server/activation/`、`lifecycle/`） | 版本必须一致，重启后用会话编号接回 | 空闲时升级，用现成的接回机制 |
| 密码、验证码 | 应用内弹窗：ssh2 回调，或 `SSH_ASKPASS`（Windows 上不支持后者） | 不需要 | 同样两条路，同一个弹窗 |
| 旧方案包袱 | 先做了 relay，又迁到 orcad，`legacy-relay/`、`migration/` 至今还在 | 无 | 无 |
| 代码量 | `src/main/ssh` 约 2.8 万行，`managed-server` 加 `orcad` 约 5.2 万行（不含测试） | `duolo-host` 里约 2,600 行（含测试） | 尽量加在现有文件旁边 |

**值得照搬的原则**（`docs/agents-md-refs/ssh-execution-boundary.md`）：

- **失去联系不等于已经退出**。状态只有三种：主机说在跑、主机说退出了、不知道。连不上时显示最后一次的状态并标明"连不上"，
  不当成已停止，也不允许在同一个 worktree 再起一个 Agent。
- **绝不退回本机执行**。远程主机连不上就报错，不拿本机的同名路径顶替。

---

## 二、方案

### 1. 远端：常驻的 `serve`

```
桌面 ── ssh ──▶ duolo serve --attach ──Unix socket──▶ duolo serve --daemon ──▶ Agent
       （可以断）   （随连接结束）                        （一直在）
```

- `--daemon`：持有引擎，监听 `~/.duolo/run/serve.sock`（目录 0700，socket 0600），用文件锁保证只有一个。
- `--attach`：接上 socket，两边对拷字节。没有常驻进程就拉起一个（新会话，输出写日志），等它就绪再接。
- 桌面断开只是"客户端走了"；只有明确的 `shutdown` 才停 Agent。
- 没有客户端、没有在跑的 Agent、没有启用的定时任务，满 15 分钟自己退出。有一项查不清就算忙。
- WSL 仍用 `--stdio`，行为不变。
- 两台电脑连同一台服务器：第一版后来的接管，先来的显示"已在另一台电脑上打开"，并且**不自动重连**，否则两边会互相抢。

### 2. 连接：一条连接，做完探测、安装、启动

`hosts.json` 加 `Launch::Ssh { target, mode }`，`target` 是 `~/.ssh/config` 里的别名或 `用户@主机`，主机 id 是 `ssh:<target>`。
端口、密钥、跳板机都写在用户自己的 `~/.ssh/config` 里，我们不另存一份。

远端脚本：没装时打印一行"需要什么系统的版本"，桌面把安装包从同一条连接写过去，装好后 `exec duolo serve --attach`。
这样**密码和验证码只输一次**，也不依赖 ControlMaster（Windows 的 OpenSSH 没有）。

**选哪一套**（`duolo-ssh/src/choose.rs`）。配置一律由 `ssh -G` 解析，没有 `ssh` 程序时只用输入的地址。配置里有内置客户端不做的事，
就用系统的 `ssh`：`ProxyJump` / `ProxyCommand`、`ForwardAgent`、`BindAddress`、PKCS#11、证书和证书颁发机构、安全密钥（FIDO2）、
`PreferredAuthentications`、`UseKeychain`、`KnownHostsCommand`、`RevokedHostKeys`、`VerifyHostKeyDNS`，有 Kerberos 票据且开了 GSSAPI，
或者用户自己开着可共用的连接（`ControlPath`）。内置客户端因为算法不合，或者什么都没问用户就被拒绝，再换系统的试一次；
连不上、用户取消、主机密钥不对不换。

系统 `ssh` 的固定参数：`-T`、`ServerAliveInterval=15`、`ServerAliveCountMax=3`、`ConnectTimeout=30`、`-C`。脚本用 `/bin/sh -c` 包一层，避开 fish、csh。

### 3. 认证

- 内置客户端按 `ssh` 的顺序试：agent 里的密钥、密钥文件、键盘交互、密码。加锁的密钥只有服务器认它时才问口令。
  服务器要几样都过（先密码再验证码）时，每过一样重新看它还要什么。私钥只在 agent 里、本机只有 `.pub` 的，也按 `IdentitiesOnly` 认。
- 系统的 `ssh`：`SSH_ASKPASS` 指向 `duolo` 自己，配 `SSH_ASKPASS_REQUIRE=force`（OpenSSH 8.4 起），把 `ssh` 的提问转成 Duolo 里的弹窗：
  密码、密钥口令、验证码、首次连接的指纹确认。答案只在内存里用一次，不保存。
  触摸安全密钥的提示（`SSH_ASKPASS_PROMPT=none`）没有输入框，`ssh` 结束那个提问进程时弹窗跟着关。
- 主机密钥变了：直接失败，显示 `ssh` 给的原因和 `ssh-keygen -R` 命令，不提供"忽略"。命令里的名字用 `ssh` 自己说的
  （`Host key for … has changed`）：配置里可以另写地址、端口和别名，用户输入的名字不一定是 `known_hosts` 里那个。
- 关掉一个登录弹窗就是放弃这次连接，不再问下一把密钥或验证码（Orca 相同，`ssh-passphrase.ts`）。
- 有 `HostKeyAlias` 时只按别名查 `known_hosts`，不看原来的地址（Orca 相同，`ssh-known-hosts.ts`）；没有别名、端口不是 22 时才也认不带端口的名字。
- 系统的 `ssh` 加 `RemoteCommand=none`：配置里有 `RemoteCommand` 时，`ssh` 不肯再接一条命令。Orca 没处理这种配置。
- `known_hosts` 两套共用同一个文件；内置客户端认哈希、通配符、`@revoked`，新主机按 `HashKnownHosts` 写入。
  `ssh -G` 打印带空格的路径不加引号（`C:\Users\First Last`）：文件在的按存在与否拼回去，不在的拼到下一个像路径开头的词为止；
  Windows 的 `__PROGRAMDATA__` 换成真实路径。Orca 相同（`ssh-known-hosts-source.ts`），只是不拼还不存在的文件。
- Windows 上两套都能用密码、密钥口令和首次连接的指纹确认（Windows 11 自带的 OpenSSH 9.5p2 实测，`SSH_ASKPASS` 有效）。
- Windows 自带的 `ssh.exe` 在**没有桌面的会话**里（用 SSH 登录进 Windows、系统服务）接普通管道时没有输出、也不结束，
  30 秒后按超时报错；桌面会话里正常，内置客户端不受影响。所以测系统 `ssh` 要在桌面会话里跑（计划任务），不能直接在 SSH 登录里跑。
- `ForwardAgent` 听用户配置。常驻进程用固定路径的符号链接当 `SSH_AUTH_SOCK`，每次接上时更新指向，否则重连后就失效（#47388）。

### 4. 断线和重连

| 错误 | 处理 |
|---|---|
| 网络不通、超时、解析失败、代理先断开（#42470） | 2、5、15、30、60 秒，之后每 60 秒一直试；电脑唤醒、网络恢复时立即试 |
| 认证失败、主机密钥不对、版本不合、系统不支持 | 不重试，显示原因 |
| 需要用户输入 | 后台重连不弹窗，显示"需要登录"，点了再弹 |

启动后的第一次连接、用户点的"重新连接"也按这张表。登录到一半断开算网络不通，不算认证失败。

修改类命令断线时不知道成没成功：请求带编号，常驻进程记住最近的结果，重连后用同一编号再问，不重复执行。
终端里的按键另有规矩：同一个任务的按键排成一队，一次只发一个，等的时候攒起来一起发（`hosts.ts` 的 `afterTheRest`，对应本机的 `in_order.rs`）。
断线时最多留 60 秒，接回同一个常驻进程就补发，否则这一队全部作废：少一半的命令是另一条命令。Orca 的做法是给每段输入编号、
主机端按编号去重和排序，断线最多留 5 分钟（`terminal-input-sequence-ledger.ts`、`remote-runtime-disconnected-input-grace.ts`）；
我们一次只有一个在路上，用请求编号去重就够。

用户点"重新连接"、换一套 `ssh`，和断线一样：等结果的命令继续等，按键补发；只有断开、移除主机才立刻放弃（`Conn::again`）。
Orca 也把"用户主动断开"和连接状态分开记（`ssh-user-disconnect.ts`）。

接回后，显示着的终端重新报一次大小：可能被另一台电脑改过，断线时在这边改的也没送到。

终端输出积压超过上限就整段丢掉，等**丢掉那一刻之前**排队的内容写完，再发当前画面；之后排进来的不算，否则一个大下载会让终端一直停着。

`duolo status`、`duolo ls` 最多等一台服务器 15 秒连上（含登录 Shell），共 30 秒；超时只影响那一台的那一段。

只记小的结果（单个 256 KB、总共 16 MB 以内）：大的都是读文件、读快照，再读一次就是，留着会占满小服务器的内存。

### 5. 升级

握手前先走一组**永远不改格式**的控制命令：`hello`、`status`、`prepare_restart`、`shutdown`。版本不同时：

- 远端较旧且没有活在干：停掉、装新版、接上，开着的 Agent 用会话编号接回。"有活"是：Agent 正在一轮里或等用户回答、审阅在跑、终端里有前台命令；
  从来不报告状态的 Agent 分不清，算有活（`Engine::working_count`）；
- 远端较旧但 Agent 在干活：显示"有 N 个 Agent 在运行"，让用户选"现在升级"或"等它们做完"；升级走
  `prepare_restart` / `resume_after_restart`，用会话编号接回，正在进行的那一轮会被打断，用户开的 Shell 会关闭；
- 远端较新（另一台电脑升过）：提示升级本机的 Duolo，不降级。

端口转发优先用同一个端口号，但先试着连 `127.0.0.1` 和 `::1`，本机已有程序应答就换一个空闲端口：浏览器先试 `::1`，macOS 还允许在通配地址旁边
再监听 `127.0.0.1`。Orca 相同，只是会先往后试 20 个端口号（`forward-local-port-choice.ts`）。

不做 Orca 那种独立的终端守护进程：能保住终端，但升级路径复杂很多。

### 6. 界面

- 设置里的"WSL"页改成"远程主机"，三个系统都有；WSL 部分仍只在 Windows 显示。
- 添加主机：一个输入框，下拉列出 `~/.ssh/config` 里的具体别名（展开 `Include`，跳过通配符）。
- 添加项目、任务顶栏、侧边栏标识已经支持远程主机，把写死的 WSL 文案改成通用说法。
- 退出 Duolo 的确认框说明：SSH 主机上的 Agent 会继续运行。主机菜单里有"停止全部 Agent"。

---

## 三、动手前要先修的两处（WSL 也受益）

1. **写不动会卡住引擎**。终端输出由 PTY 读线程直接写进连接（`serve.rs` 的 `attach` → `Out::send`），写的时候拿着解析器的锁
   （`session.rs` 读线程）；接入时重放最多 8 MB 历史，还拿着引擎的锁（`host.engine().attach_session`）。网络一停，管道写满，
   Agent 停住，整台主机的命令都没有回应。
   改法：每个客户端一个有上限的发送队列和单独的写线程，重放挪到锁外；队列满了就丢掉积压，用 `Session::mirror` 重发当前画面。
2. **接入太重**。每次重连，每个打开的终端都可能重放 8 MB（base64 后约 11 MB）。远程改成只发 `Mirror`（最近的滚动历史加当前画面）。

快照现在每次变化都整份发（600 个任务约 450 KB）。先靠 `ssh -C` 压缩，实测带宽后再决定要不要发差量。

---

## 四、步骤

每步都能单独合并、单独验收。

| 步骤 | 内容 | 验收 |
|---|---|---|
| 1 | 发送队列、轻量接入、心跳 | 故意不读连接时，Agent 和其他命令照常；WSL 测试不变 |
| 2 | `--daemon` / `--attach`、空闲退出、控制命令、请求去重 | 本机测试：杀掉 `--attach`，Agent 还在跑；重接后画面和事件不丢 |
| 3 | `Launch::Ssh`、单连接安装、`SSH_ASKPASS`、错误分类和重连 | CI 用带 `sshd` 的容器：密钥、密码、跳板机、断网 5 分钟后恢复 |
| 4 | 界面、14 种语言、命令行和 bot 认 `ssh:主机/编号`、文档 | 真机走一遍 |
| 5 | 端口转发（走自己的协议，不用 `ssh -L`，两套 SSH 都能用）、点 `localhost` 链接自动转发、在 VS Code 里打开 | 断线重连后转发仍可用 |

第 3 步以前不对用户开放：没有第 2 步的 SSH 一断网就丢工作，比没有更糟。

**第一版不做**：macOS 和 Windows 服务器、Alpine（musl）、云端临时虚拟机、多台电脑同时操作、把本机的账号登录复制过去（在服务器上单独登录）。

---

## 五、风险，要实测

- **注销时进程被清掉**：有的服务器设了 `KillUserProcesses=yes`，脱离会话也会被 systemd 结束。要能检测出来，并提示 `loginctl enable-linger`。
- **多台机器共用 NFS 家目录**（计算集群）：两台登录节点会各起一个常驻进程、写同一份 `state.json`。锁里记主机名，不是本机的就拒绝启动。
- **socket 路径超长**：Unix socket 路径上限约 104～108 字节，家目录很深时换到 `$XDG_RUNTIME_DIR` 或 `/tmp/duolo-<uid>`。
- **`noexec` 的家目录**：安装时会跑 `--version`，要给出明确的错误。
- **手机**：手机只连桌面。电脑合上后服务器上的 Agent 还在跑，但手机看不到。

---

## 六、已经定的事

1. 退出 Duolo 后，SSH 主机上的 Agent 继续跑。
2. 两套 SSH：内置客户端加系统 `ssh`。最初建议只用系统的，用户决定参考 Orca 两套都做；好处是没有 `ssh` 的电脑、Windows 上的密码登录也能用。
3. 升级时打断正在进行的一轮、再接回，不做独立的终端守护进程。
4. 第一版只支持 Linux 服务器。

---

## 七、代码和测试

| 位置 | 内容 |
|---|---|
| `crates/duolo-ssh` | 地址解析、`ssh -G`、`known_hosts`、选哪一套、内置客户端、系统 `ssh`、`SSH_ASKPASS` |
| `duolo-host/src/ssh.rs` | 远端脚本、安装、握手 |
| `duolo-host/src/daemon.rs`、`serve.rs`、`rpc.rs` | 常驻进程和 `--attach`、换客户端、发送队列、请求去重 |
| `duolo-host/src/tunnel.rs`、`client.rs` | 端口转发 |
| `duolo-host/src/hosts.rs` | 连接状态、重连、断线后用同一编号再问 |

测试：`duolo-cli/tests/ssh_transport.rs` 用本机的 `sshd`（自己的端口、密钥和配置，不碰 `~/.ssh`）跑两套传输；
`duolo-cli/tests/daemon.rs` 测常驻进程；`duolo-host/tests/ssh_host.rs` 在容器里跑完整流程（`scripts/ci/ssh-host-containers.sh`）：
密码登录和安装、断开后 Agent 继续、掉线恢复且命令只执行一次、另一台电脑接管、端口转发、跳板机、csh 和 fish、命令行、Alpine 拒绝。
