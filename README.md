<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Every coding agent on your computer, run from one place.</b><br>Any CLI agent and any ACP agent: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot and the rest, side by side, with the subscriptions you already pay for.<br>One writes, another reviews, and Duolo Bot keeps every task moving.<br>Native Rust, not Electron: a seventh of the size or less, a third of the memory and half the CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn">Website</a> · <a href="#install">Install</a> · <a href="#why-duolo">Why Duolo</a> · <a href="#duolo-vs-orca">Duolo vs. Orca</a> · <a href="docs/guide.md">Guide</a> · <a href="#community">Community</a></p>

<p align="center"><b>English</b> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="The whole Duolo window: four tasks side by side, Claude Code writing, Codex waiting for your approval, Gemini CLI's change under review, and a Claude Code review that found two issues"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="Duolo Bot on iPhone: you say what to do, and it tells you what's waiting for you">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="Duolo on iPhone: the tasks of all projects, two of them waiting for you">
</p>

Duolo is a desktop app for running coding agents in parallel. Every task gets its own git branch and worktree with the agent's real CLI inside. A second model reviews the work, and one bot can run all of it for you. Everything runs on your own computer or server, with your own accounts. macOS, Windows and Linux, plus apps for [iPhone](https://apps.apple.com/us/app/duolo/id6839929556) and [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Design principles

- **Simple to use, not simple inside.** Three panes: tasks, the agent, its review and changes. No tours, no popups to click away. The work hides behind one button: trust and update prompts answered in advance, state the agents report themselves, merges that can't lose your work, the next account when one runs out.
- **A small core, the rest plugins.** The core knows tasks, agents, terminals and git. Databases, the community, GitHub issues, notifications, token usage and themes are plugins on the same API as anyone else's, and turning one off removes all of it. An agent is a declaration, so a new one needs no core change.
- **Agents as a team.** One writes, another reviews, a third takes over halfway, and Duolo Bot hands out the work and follows up.
- **You stay in the loop.** Agents run as their real CLIs, where you can see them and take over. Merging, pushing, pull requests, database writes and cleanups wait for you, and that is enforced in code.

## Why Duolo

### All your agents, in one place

- **Every CLI agent and every ACP agent, the real one.** 45 are built in: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp and more. Any other command-line agent is added in Settings → Agents with its command, or with [one file](docs/agents.md). Any agent that speaks the [Agent Client Protocol](https://agentclientprotocol.com) is added there too, by its command or with one click from the ACP Registry. Each runs as itself, in its own terminal or in a chat view of the same session, on the model you pick for the task.
- **Every task side by side.** Each task has its own branch and worktree, so agents never step on each other or on your checkout. Watch up to six at once.
- **Tasks the size of the job.** One task can change several repositories at once, each on the same branch, and merging or opening pull requests covers them all. A quick task needs no project and no git: it gets an empty folder of its own, and you can keep it as a project later.
- **Pick up where you left off.** Import a session you started outside Duolo, from any installed agent and any folder, and it resumes in place, with its own history.
- **One row tells you who needs you.** Agents report their own state, so Duolo doesn't have to guess from the screen. Each task's row says running, waiting for you, done or failed, and `⌥↓` jumps to the next one that needs you. Agents start without stopping at trust or update prompts.
- **Mix agents in one task.** Claude writes, Codex reviews, and Gemini takes over halfway. You can also fork a task so two agents try it in parallel. Switch back and each agent picks up its own conversation.
- **Drive it from anywhere.** From your desk, your phone, a browser, by voice, from the `duolo` command line, or from a terminal UI over SSH. They all work with the same tasks.

### One writes, another reviews

You don't have to read every diff yourself. Any agent can review another's work in a throwaway copy that includes uncommitted changes. Findings come numbered, P0 (breaks once merged) to P2, and go back to the writer in one click. The writer answers each one: fixed, or not changing and why. You decide the ones it declined. The next round checks the fixes and what changed since, without reopening what was settled. When you're happy, merge or open a pull request from the same window.

### One bot for all your tasks

Pinned at the top of the sidebar, Duolo Bot is where you start. Tell it what you want, across all your projects. It splits the work into tasks, keeping dependent steps in one task, picks the agents and starts them, and tells you in one line who got what. Then it follows up: it sets itself wake-ups, checks on tasks when they stop, and comes back to you only when something needs a decision. Big plans wait for your approval. Merging, pushing, pull requests and installing plugins always do, and that rule is enforced in code, not left to the bot. It runs on whichever agent you pick, remembers how you like to work in a `memory.md` you can edit, and on your phone it's the first screen you see.

### On your own server, from any browser

Agents don't have to run on your laptop. Add a Linux server you reach over SSH, and its projects, agents and terminals sit in the desktop app beside your local ones. Close the laptop and they keep working. Or run `duolo serve --web` on the server, directly or with [Docker Compose](docker/compose.yml), and open Duolo in any browser, with nothing to install where you are: start tasks, talk to agents, review, merge and open pull requests. The desktop app and the browser show the same tasks. It's your own copy, for you alone, and it can only be reached from the server itself until you open a way in over SSH, Tailscale or HTTPS.

### Light enough to leave running

Duolo is a Rust core in a Tauri shell that uses the system's own WebView, and its phone apps are native Swift and Kotlin. That makes it a fraction of the size of tools built on Electron and React Native: a 33 MB download on a Mac and 12 MB on Windows, 10.5 MB on iPhone and 4.5 MB on Android. With ten Claude Code tasks open it uses 160–370 MB of memory, a third to a sixth of what Orca uses for the same tasks, and about half its CPU. Idle tasks stay cheap. When the window is hidden, its animations, timers and screen updates stop, and a task's changes are counted again only when something could have changed them, so the CPU and GPU go to your agents. Background checks, such as finding task folders whose build output takes disk space, are plain code and cost no tokens.

### And more

- **GitHub and GitLab, from issue to merge.** Start a task from an issue or an open pull or merge request. Follow its checks and comments beside the task, send failed checks and feedback to the agent, and merge when it's ready. Self-hosted GitLab works too.
- **Change course halfway.** In chat view you can keep writing while the agent works; Claude Code and Codex read it right away. With those two you can also go back to an earlier message and take the files back with it.
- **Voice that knows your code.** Press `⌥Space` and talk. Recognition knows the task's file names and code names, and joins names said in pieces ("use state" → `useState`). Works on your phone too.
- **Point the agent at exactly what you mean.** Type `@` in chat, or press `⌘⇧U` in the terminal, to attach a file, the task's changes, a branch, a table or the rows you picked from a query. The agent gets what you chose, as data, and nothing is sent until you send it.
- **Agents that can read your database.** Add a connection to a project, for any of 20 databases (SQLite, PostgreSQL, MySQL, SQL Server, Oracle, Db2, ClickHouse, DuckDB, TiDB, Dameng and more), through an SSH jump host if you need one, then decide per task: read only, confirm each write, or read and write. The agent asks when it needs more, and beside the task you see every query it ran, with the results as a table or a chart. Passwords are kept in the system's credential store.
- **Files and notes beside the task.** Open, edit and search files with syntax highlighting, preview Markdown and HTML, and keep notes you can hand to an agent.
- **Plugins.** Install them from the catalog, or ask Duolo Bot to make one for you. A plugin that runs code stays off until you agree to what it may do.
- **Doesn't stop at a usage limit.** Sign in to several Claude or ChatGPT accounts. When one runs out, the task moves to the next and continues the same conversation.
- **See where the tokens go.** One page shows the tokens your agents used over a day, a week or up to 90 days, per agent and model, sessions run outside Duolo included.
- **Nothing gets lost.** Closing a task commits its uncommitted changes to its branch first. Merging never touches your own checkout if that could lose anything.
- **Your phone, end to end encrypted.** Check on tasks, answer agents, start new ones, merge or open a pull request, and open your dev server's page. See any agent's terminal as it is on your computer and type into it. The Duolo server only relays messages it can't read.
- **Automations.** Run things on a schedule. You can also just tell an agent "every weekday at 9, …".
- **14 languages** in the app, the command line, the terminal UI and the phone apps.

Every feature, shortcut and setting is in the [Guide](docs/guide.md).

## Duolo vs. Orca

**Everything you use Orca for, at an eighth of the download, a third of the memory and half the CPU, with review, handoff and a bot built in.**

Both run the agents' real CLIs with your own subscriptions, one git worktree per task, with diff, merge, pull requests, a phone app, automations, and terminal and chat views. Duolo can use the accounts you're already signed in to in Orca, so you can keep both installed while you try it.

### Size and speed

| | Duolo | Orca |
|---|---|---|
| Built on | Rust and the system WebView | Electron |
| Download, macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Installed on a Mac | **75 MB** | 650 MB |
| Phone app, iPhone / Android | **10.5 MB / 4.5 MB**, native Swift and Kotlin | 37.6 MB / 127 MB, React Native |
| Memory, 10–16 tasks | **160–370 MB** | 940–1,060 MB |
| CPU, tasks idle / three agents working | **1.3% / 3.5%** | 2.6% / 9.9% |
| From launch to your tasks on screen | **1.0 s** | 1.6 s |

An Electron app carries its own Chromium and Node.js; Duolo's window uses the WebView the system already has. It also does nothing while nothing changes: the window updates when an agent writes or a task's state moves, and everything stops when the window is hidden.

### What's different

| | Duolo | Orca |
|---|---|---|
| A second model reviews, findings go back in one click | ✓ in rounds, until settled | You review the diff |
| Hand a task to another agent halfway, with the conversation | ✓ | – |
| Next account at a usage limit, same conversation | ✓ automatic | You switch accounts |
| One bot that runs tasks across all your projects | ✓ follows up, asks before anything leaves your computer | An orchestrator agent splits a job among workers |
| Agents that query your database, with per-task permissions | ✓ | – |
| Daily check for task folders wasting disk | ✓ no tokens spent | – |
| Voice input that knows the task's code names | ✓ automatic | Dictation with a vocabulary you maintain |
| Terminal UI over SSH | ✓ | – |
| Agents on remote machines | ✓ SSH servers | ✓ SSH hosts, remote server, cloud VMs |
| In a browser, from your own server | ✓ installed or with Docker Compose | ✓ `orca serve` |
| Bots in Slack, GitHub and Linear | – | ✓ |

Measured on an Apple silicon Mac with [scripts/measure-resources.py](scripts/measure-resources.py): Duolo 0.2.34 against Orca 1.4.301, each with ten Claude Code tasks, counting the app's own processes and the git commands it runs, not the agents. Download sizes are Duolo 0.2.30 and Orca 1.4.309; phone sizes are the App Store size and the universal APK. Orca's features are taken from its README and website in December 2026; "–" means we couldn't find it there.

## Install

**macOS and Linux**, in a terminal:

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew** (macOS):

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**, in PowerShell:

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

The script picks the build for your system, checks it, installs the app and puts the `duolo` command on your PATH. You can also download a package (`.dmg`, `.exe`, `.msi`, `.AppImage`, `.deb`, `.rpm`) from the [latest release](https://github.com/OtterMind/duolo/releases/latest). Duolo updates itself.

**Phone:** scan the download QR code in Settings → Phone on your computer, or get Duolo from the [App Store](https://apps.apple.com/us/app/duolo/id6839929556) or [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (or the `.apk` in the latest release). Then pair it with the QR code in the same place.

**On a Linux server, to use from a browser:**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # keeps running until you stop it
duolo web link      # in another terminal: prints a link that signs a browser in
```

It listens on `127.0.0.1:7420` of the server. Reaching it from elsewhere, systemd and Docker are in the [Guide](docs/guide.md#duolo-in-a-browser).

You also need git and at least one agent CLI. Duolo can install Claude Code and Codex for you and sign you in with your Claude or ChatGPT account. Install options, every package, a command-line-only install for servers, and building from source are in the [Guide](docs/guide.md#install).

## Quick start

1. **Add a project** (`⌘O`): open a folder, clone one or more repositories from GitHub or GitLab, or pick a repository Duolo found on your computer. For a one-off with no project, press `⌘⌥N` for a quick task.
2. **Describe the task** (`⌘N`): type or say what you want and press Enter. Duolo creates a branch and a worktree and starts the agent. Or tell Duolo Bot, and it starts the tasks for you.
3. **Review** (`⌘⇧R`): a second agent reviews the change and you send its findings back. Then open Changes to merge the branch or create a pull request.

From the command line:

```sh
cd ~/code/shop
duolo                                                 # open Duolo with this repository
duolo new "Export orders as CSV, filter by date"      # create a task without opening the app
duolo new --issue 123                                 # create a task from GitHub or GitLab issue #123
duolo new --repo api --repo web "Rename userId"       # one task across two repositories
duolo new --no-project "Convert these CSVs to JSON"   # a quick task, no project or git
duolo review 3 -r codex                               # have Codex review task 3
duolo handoff 3 --to gemini --fork                    # Gemini tries it in a new task; task 3 keeps going
duolo pr 3                                            # push task 3's branch and open a pull request
duolo tui                                             # terminal UI, handy over SSH
duolo serve --web                                     # use Duolo in a browser, from your own server
```

## Community

- **In the app.** The people button at the top of the sidebar opens Duolo's community beside your tasks. Report bugs, ask for features and get answers there, without leaving your work.
- **WeChat group** (in Chinese). For trying new builds first and deciding what comes next, scan the code with WeChat. A group code lasts seven days; if this one has expired, you'll find us in the in-app community.
- **GitHub.** [Issues](https://github.com/OtterMind/duolo/issues) are read too.

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="QR code for the Duolo WeChat group"></p>

## Contributing

Issues and pull requests are welcome. How the code is organized is in [docs/architecture.md](docs/architecture.md) (in Chinese). Before submitting, run:

```sh
(cd app && pnpm build)          # type check and language files
(cd app && pnpm test)           # layout tests run in WebKit: pnpm exec playwright install webkit, once
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # if you changed the server; run docker compose up -d first
```

Conventions are in [AGENTS.md](AGENTS.md): all user-facing text must exist in all 14 languages, and the desktop app must work on all three systems.

## License

[MIT](LICENSE). Claude and Claude Code are trademarks of Anthropic, and Codex is a trademark of OpenAI. Duolo is an independent project and is not affiliated with either company, or with Orca.
