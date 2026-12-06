# 安装渠道

用户怎么装上 Duolo。已经能用的写在 README 的"安装"一节；这里记它们怎么实现、还没上线的渠道要做什么。
发版流程见 [release.md](release.md)。

## 已经有的

| 渠道 | 在哪里 | 说明 |
|---|---|---|
| 安装包 | GitHub Releases（`OtterMind/duolo`） | dmg（通用二进制）、Windows 安装程序和 msi、AppImage、deb；Android apk |
| 一行安装（macOS、Linux） | `server/site/install.sh`，由 duolo.io 提供：`curl -fsSL https://duolo.io/install.sh \| sh` | 见下 |
| Homebrew（macOS） | tap 仓库 [`OtterMind/homebrew-duolo`](https://github.com/OtterMind/homebrew-duolo)：`brew install --cask ottermind/duolo/duolo` | 见下 |
| 发版自动发布安装方式 | `.github/workflows/release-published.yml` | 见下 |
| 一行安装（Windows） | `server/site/install.ps1`：`irm https://duolo.io/install.ps1 \| iex` | 见下 |
| 从源码构建 | README | `pnpm tauri build`，`cargo install --path crates/duolo-cli` |

### 安装脚本怎么工作

- **版本**：读 `releases/latest/download/latest.json` 的 `version`（就是自动更新的清单），`--version` / `DUOLO_VERSION` 指定版本。
- **下载的文件**：macOS 是 `Duolo.app.tar.gz`（自动更新用的包，签名公证过的通用二进制，不用挂载 dmg），Linux 是
  `Duolo_<版本>_amd64.AppImage`，Windows 是 `Duolo_<版本>_x64-setup.exe`。**改这些文件名会让安装脚本失效**。
- **校验**：先找同名的 `<文件>.sha256`（发版时生成），旧版本没有时用 GitHub API 里这个文件的 `digest`；
  拿不到校验和就不装。Windows 上再要求 Authenticode 签名有效。
- **装在哪里**：macOS 是 `/Applications`（不可写时 `~/Applications`，`--dir` 可改）；Linux 是 `~/.local/share/duolo/Duolo.AppImage`
  （文件名不带版本号，自动更新原地替换），加一个 `~/.local/share/applications/duolo.desktop`；Windows 是安装程序的默认位置
  `%LOCALAPPDATA%\Duolo`（静默安装 `/S`）。
- **`duolo` 命令**：写 `~/.duolo/bin/duolo`（Windows 是 `duolo.cmd`），内容和桌面应用每次启动时写的完全一样（`platform::install_cli`），
  然后加到 PATH：macOS / Linux 上 `~/.local/bin` 在 PATH 里就放个链接，否则在 shell 配置文件末尾加一行（行尾带 `# duolo-install`，卸载时按它删）；
  Windows 上改用户的 PATH 环境变量。
- **卸载**：删应用、`duolo` 命令和 PATH 里加的那一行；`~/.duolo`（任务、设置、账号）保留。
- **文案**：`locales/*.json` 的 `install.*`，`node server/scripts/install-messages.mjs` 把脚本用到的键复制进脚本，`app/scripts/check-i18n.mjs` 检查是否最新。
  语言取 Duolo 设置里选的，其次是系统语言。
- **测试**：`server/test/install.test.ts` 用假的发布（`file://`）在 macOS / Linux 上跑完整流程；CI 里还跑 shellcheck 和 PowerShell 语法检查。
  Windows 的完整流程没有自动化测试，改 `install.ps1` 后要在 Windows 上手动试一次安装、再运行一次（应显示已是最新）、卸载。

### Homebrew

- cask 在 tap 仓库的 `Casks/duolo.rb`，用通用 dmg，`auto_updates true`（应用自己更新，`brew upgrade` 不和它抢）。
  本仓库的 [`packaging/homebrew/Casks/duolo.rb`](../packaging/homebrew/Casks/duolo.rb) 是它的参考副本。
- **自动跟版本**：tap 仓库的 `.github/workflows/bump.yml` 每两小时查一次本仓库的最新正式 Release，改好版本号和 sha256（取 GitHub 记录的 digest）
  后提交。只用 tap 仓库自己的 `GITHUB_TOKEN`，不需要额外的密钥；草稿发布之后两小时内跟上，急的话在 tap 仓库的 Actions 里手动运行。
- **`duolo` 命令**：版本到 0.2.16 时，工作流自动给 cask 加上 `binary` 链接（应用以 `duolo` 名字运行时就是命令行，这个版本起才有）。
- 第三方 tap 在 Homebrew 7 里要"信任"才能加载；用户写全名 `ottermind/duolo/duolo` 安装时会自动信任，所以 README 里一律写全名。
- 以后想进 homebrew/cask 官方仓库（`brew install --cask duolo`），需要满足它的知名度要求（GitHub 星标等），到时提 PR 即可。

上线方式：随服务端一起部署（`deploy/deploy.sh release`），脚本在镜像的 `site/` 下。脚本只依赖已经发布的 Release，不需要等发新版本。

### 发版时自动做的事

`.github/workflows/release-published.yml` 在 `v*` 的 Release 从草稿正式发布时运行（也可以手动运行补一个标签）：

1. 把这个标签里的 `install.sh`、`install.ps1`（各带 `.sha256`）挂到 Release 上。duolo.io 打不开时，
   `curl -fsSL https://github.com/OtterMind/duolo/releases/latest/download/install.sh | sh` 也能装。
2. 在发布说明最前面加上安装命令（带 `<!-- install -->` 标记，重跑不会重复加）。
3. 通知 Homebrew tap 立刻更新：需要 Secret `HOMEBREW_TAP_TOKEN`（一个只授权 `OtterMind/homebrew-duolo`、Actions 读写的 fine-grained token）。
   没有时跳过，tap 自己两小时内跟上。
4. 提交新版本到 winget：需要 Secret `WINGET_TOKEN`（`WINGET_FORK_USER` 这个账号的 classic token，`public_repo` 权限）和变量
   `WINGET_FORK_USER`（已设为 `Chat2DB-Pro`，它名下有 `winget-pkgs` 的 fork）。没有 token 时跳过，到时手动提交。
   要等 `OtterMind.Duolo` 的第一个版本合进 winget-pkgs 之后才能用。

### winget（Windows）

- 包名 `OtterMind.Duolo`，安装程序类型 `nullsoft`，`Scope: user`。0.2.15 的清单已提交：
  [microsoft/winget-pkgs#497946](https://github.com/microsoft/winget-pkgs/pull/497946)（从 `Chat2DB-Pro/winget-pkgs` 的分支提的，CLA 已以 OtterMind 名义签署）。
  之后由 winget 的流水线自动校验、志愿者审核合并。合并后用户就能 `winget install OtterMind.Duolo`。
- 以后的版本由上面第 4 步自动提交；手动的话用 [wingetcreate](https://github.com/microsoft/winget-create)：
  `wingetcreate update OtterMind.Duolo -u <新的 exe 地址> -v <版本> --submit`。

### 没有桌面的服务器：只装 `duolo` 命令

从 0.2.16 起，Linux 任务另外编译 `duolo-cli`，打成 `duolo-<版本>-linux-<x86_64|aarch64>.tar.gz` 放进 Release。
`curl -fsSL https://duolo.io/install.sh | sh -s -- --cli-only` 把它装到 `~/.duolo/bin/duolo` 并加到 PATH。它不带语音输入
（`--no-default-features`），libdbus 和 OpenSSL 编译进程序里，运行时只需要 glibc 2.31 以上（Ubuntu 20.04、Debian 11 起，在 Ubuntu 20.04 里编译）；
CI 的 `linux-cli` 任务用 `scripts/ci/check-linux-deps.sh` 检查这一点，并在干净的容器里装上、跑起来。WSL 里用的也是这个包。
注意定时任务、调度 bot 只在桌面应用里执行；单独的命令行能建任务、用 `duolo tui`，但没有常驻进程。

### Linux：rpm、ARM

从 0.2.16 起发版时一起打（`release.yml` 的 `linux` 任务分 `x86_64`、`aarch64` 两个矩阵项，ARM 用 `ubuntu-22.04-arm`）：
AppImage（`_amd64` / `_aarch64`）、deb（`_amd64` / `_arm64`）、rpm（`.x86_64` / `.aarch64`）。`latest.json` 多一个 `linux-aarch64`，
`install.sh` 在 ARM 上装 `_aarch64` 的 AppImage；之前的版本没有 ARM 包，脚本会说明。

## 还没上线的

都需要外部账号或新仓库。

### 1. Linux：AUR、apt 源

- **AUR**：`duolo-bin` 包（从 deb 或 AppImage 解出），需要 AUR 账号和 SSH 公钥；可用 `KSXGitHub/github-actions-deploy-aur` 每次发版更新
  （私钥存成 Secret）。社区也可能自己维护（Orca 的 AUR 包就是社区维护的）。
- **apt 源**：签名的 apt 仓库，用户 `apt upgrade` 就能更新 deb。需要一把 GPG 签名密钥（存成 Secret）和一个放仓库的地方：
  duolo.io 的服务器上一个静态目录，或者 Cloudsmith / packagecloud 这类托管服务。维护成本最高，等 Linux 用户多了再做。
  在那之前 deb 用户靠"设置 → 关于"的下载页更新。

### 2. 下载镜像

GitHub 下载在部分地区很慢。可以像 Orca 一样把每次发布的文件同步一份到对象存储（例如 R2，挂在 `downloads.duolo.io`），
安装脚本用 `DUOLO_DOWNLOAD_BASE` 就能切过去。需要存储账号和一个能写入的密钥。
