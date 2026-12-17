# Duolo Guide

Everything Duolo does, how to install it every way, its shortcuts and its settings. For what Duolo is and why, see the [README](../README.md). [简体中文](guide.zh-CN.md)

## Install

**macOS and Linux**, in a terminal:

```sh
site=${DUOLO_PUBLIC_URL:-https://duolo.ottermind.cn}
curl -fsSL "${site%/}/install.sh" | sh
```

**Homebrew** (macOS):

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**, in PowerShell:

```powershell
$site = if ($env:DUOLO_PUBLIC_URL) { $env:DUOLO_PUBLIC_URL.TrimEnd('/') } else { 'https://duolo.ottermind.cn' }
irm "$site/install.ps1" | iex
```

The script picks the build for your system, checks its SHA-256 (and on Windows its signature), installs the app and puts the `duolo` command on your PATH. On a Mac it installs `Duolo.app` in Applications (Apple silicon or Intel, macOS 12+); on Linux the AppImage (x86_64 or ARM) in `~/.local/share/duolo`, with an entry in the app menu; on Windows it runs the setup program for the current user, no administrator rights needed. Run it again to update. Options for macOS and Linux go after `sh -s --`: `--version 0.2.15` installs that version, `--uninstall` removes Duolo (your tasks and settings in `~/.duolo` stay), `--help` lists the rest. On Windows, set `$env:DUOLO_VERSION = '0.2.15'` before the command for a specific version, and uninstall with `& ([scriptblock]::Create((irm "$site/install.ps1"))) -Uninstall` or from Settings → Apps.

**Or download a package** from [duolo.ottermind.cn](https://duolo.ottermind.cn) or the [latest release](https://github.com/OtterMind/duolo/releases/latest):

| System | Package | Updates |
|---|---|---|
| macOS 12+, Apple silicon or Intel | `Duolo_<version>_universal.dmg`: drag Duolo into Applications. Signed and notarized | Itself |
| Windows 10 / 11 (x64) | `Duolo_<version>_x64-setup.exe`: installs for the current user. Signed. Also as `.msi` | Itself (the `.msi` doesn't: download the new one) |
| Linux x86_64 or ARM | `Duolo_<version>_amd64.AppImage` / `_aarch64.AppImage`: any distribution; `chmod +x` it first, needs FUSE 2 (`libfuse2`, `libfuse2t64` on Ubuntu 24.04+) | Itself |
| Debian 12+ / Ubuntu 22.04+ | `Duolo_<version>_amd64.deb` / `_arm64.deb`: `sudo apt install ./Duolo_<version>_amd64.deb` | Install the new `.deb` |
| Fedora, RHEL and other rpm systems | `Duolo-<version>-1.x86_64.rpm` / `.aarch64.rpm`: `sudo dnf install ./Duolo-<version>-1.x86_64.rpm` | Install the new `.rpm` |

When a new version is out, a small icon appears next to the settings gear; click it to update and restart (you can turn off the background check in Settings → About). On Linux, Duolo needs WebKitGTK 4.1 (included in Ubuntu 22.04+ and Debian 12+). The desktop app writes the `duolo` command to `~/.duolo/bin` when it starts; if you installed a package rather than with the script, add that folder to your PATH to use it in your own terminal.

With Homebrew, `brew upgrade --cask duolo` updates too, and `brew uninstall --cask duolo` removes Duolo (add `--zap` to also delete `~/.duolo`).

**On a server without a desktop**, install only the `duolo` command (Linux x86_64 or ARM, glibc 2.31+, also in WSL): `curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only`, then use `duolo tui` over SSH. It creates tasks and runs the terminal UI; automations and Duolo Bot run only in the desktop app.

**Coming soon:** winget and an apt repository.

You also need git and at least one agent CLI: [Claude Code](https://docs.claude.com/en/docs/claude-code), [Codex](https://github.com/openai/codex), [OpenCode](https://opencode.ai), [pi](https://pi.dev), [Grok](https://x.ai/cli), [Antigravity](https://antigravity.google/docs/cli), [Gemini CLI](https://github.com/google-gemini/gemini-cli), [GitHub Copilot](https://github.com/github/copilot-cli), [Qwen Code](https://github.com/QwenLM/qwen-code), [DeepSeek Harness](https://deepseek-harness.github.io/deepseek-harness/), [Hermes](https://hermes-agent.nousresearch.com/docs/), [Kimi Code](https://www.kimi.com/code), [Kilo Code](https://kilo.ai/docs/cli), [goose](https://goose-docs.ai), [CodeBuddy](https://www.codebuddy.ai/cli), [Cline](https://docs.cline.bot/cline-cli/overview). Cursor CLI, Droid, Kiro, Qoder CLI (and Qoder CLI CN), Auggie, Devin, Amp, Aider, Crush, OpenClaude, oh-my-pi, MiMo Code, MiniMax Code, Mistral Vibe, Muse Code, Rovo Dev, Command Code, Continue, Codebuff, Freebuff, Ante, Autohand, Prime Agent, Reasonix, jcode and OpenClaw are built in too, at a basic level: Duolo starts them, hands them the first message and sets their permissions; status comes from the agent's own reports or a spinner in its terminal title. Any other command-line agent can be added in Settings → Agents → Add agent, and any agent in the [ACP Registry](https://agentclientprotocol.com/get-started/registry) with one click there. Duolo can install Claude Code and Codex for you and sign you in with your existing Claude or ChatGPT account.

Before installing an npm agent, Duolo checks which Node.js it needs: if yours is missing or too old, it says which version to install from nodejs.org instead of letting npm fail with a puzzling error. If an install fails, Duolo says why when it can tell (no Node.js, too old a Node.js, no permission, no network), and another agent already on your computer can install it for you in the same window (it asks before each step), or you can copy what happened and paste it into your own AI, such as ChatGPT or Claude. Duolo checks again when you come back. Installed only the desktop app (ChatGPT, Claude, Cursor, Antigravity, Kiro, Qoder…)? The agent list puts its agent first: it uses the same account. With the Codex or ChatGPT desktop app installed, Duolo uses the Codex CLI that comes with it, so there's nothing to install.

<details>
<summary><b>Agent install commands, and building from source</b></summary>

Install commands for the agents: Claude Code `curl -fsSL https://claude.ai/install.sh | bash`, Codex `curl -fsSL https://chatgpt.com/codex/install.sh | sh`, OpenCode `npm install -g opencode-ai`, pi `npm install -g @earendil-works/pi-coding-agent`, Grok `curl -fsSL https://x.ai/cli/install.sh | bash`, Antigravity `curl -fsSL https://antigravity.google/cli/install.sh | bash`, Gemini CLI `npm install -g @google/gemini-cli`, GitHub Copilot `npm install -g @github/copilot`, Qwen Code `npm install -g @qwen-code/qwen-code`, DeepSeek Harness `npm install -g @deepseek-ai/dsh @deepseek-harness-tui/dsh-tui` (Node 24.9+), Hermes `curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash`, Kimi Code `curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash`, Kilo Code `npm install -g @kilocode/cli`, goose `curl -fsSL https://github.com/block/goose/releases/download/stable/download_cli.sh | bash`, CodeBuddy `npm install -g @tencent-ai/codebuddy-code`, Cline `npm install -g cline` (on a Mac `npm install -g cline@3.0.75` for now: 3.0.76 lacks its Apple Silicon build). Building needs Rust 1.89+, Node 20+ and pnpm.

```sh
git clone https://github.com/OtterMind/duolo.git && cd duolo
cd app && pnpm install && pnpm tauri build
cargo install --path ../crates/duolo-cli        # optional: the duolo command on its own
```

Bundles are written to `target/release/bundle/`:

| System | Bundle | Notes |
|---|---|---|
| macOS 12+ | `macos/Duolo.app` | Copy it to Applications |
| Windows 10 / 11 | `nsis/Duolo_*_x64-setup.exe`, `msi/*.msi` | The setup program installs for the current user, no administrator rights needed |
| Linux | `deb/*.deb`, `appimage/*.AppImage` | To build: `libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libxdo-dev libssl-dev` |

For development, `cd app && pnpm tauri dev` reloads the interface as you edit.

</details>

## Features

### Projects and tasks

- **Projects.** A project is a folder: one git repository, or a folder holding several. Add one (`⌘O`) by opening a folder, creating one, cloning from GitHub, or picking a repository found on your computer. You can also drop a folder on the window. New folders and clones go to `~/DuoloProjects`. When you dismiss the Add Project dialog with Esc or a click outside, reopen it with `⌘O` to continue with the same folder name, location or clone URL. The draft stays in this window until you add a project or close the window. Right-click a project (or its ⋯) to remove it from Duolo: its tasks are closed first with their changes saved on their branches, and the folder stays on your disk (`duolo remove <project> --yes` from the command line).
- **New tasks.** Click + next to a project (or press `⌘N`), type a request and press Enter. Everything else has a default you can change: repository, base branch, branch name (AI suggests one such as `feat/order-csv-export`), and who writes and who reviews. The base branch list has the remote's branches too, fetched when you open it; starting from one you never checked out makes a local branch tracking it, from what is on the remote now.
- **From a GitHub issue.** In the new-task panel, click the issue icon to list the repository's open issues (assigned to you, or all), search them, or type `#123` or paste an issue link (pasting a link into the empty request box works too). The request is filled in with the issue's title, text, link and latest comments for you to edit, and the branch carries the issue number (`duolo/<task>-issue-123-…`). The task's top bar links back to the issue. The agent is told to treat the issue as the request and not to close or comment on it. This uses the [GitHub CLI](https://cli.github.com) (`gh auth login` once) and the repository's `origin` remote. From the command line: `duolo new --issue 123` (or a link; anything after it is added as extra instructions).
- **Parallel tasks.** Each task has its own branch and working directory (a git worktree under `~/.duolo/wt/`). Tasks don't affect each other or the checkout you are working in.
- **New tasks come ready to run.** Files ignored by git, such as `.env` and `.env.local`, are copied from the project into each new task's folder: `.env` and `.env.*` by default, or whatever a `.worktreeinclude` file (gitignore syntax, the same convention as Claude Code) at the repository root lists. Big folders such as `node_modules` are skipped unless you list them. A project can also have a setup command such as `pnpm install`: it runs in a terminal tab of its own in each new task, so you see its progress and errors, while the agent starts right away. Set it from the project's right-click (or ⋯) menu, Prepare new tasks, or with `duolo setup "pnpm install"` (`--clear` to stop).
- **Side by side.** Drag tasks from the sidebar to the right (or `⌘`-click them) to watch up to six at once; drop on a pane's edge to put it beside, in the middle to replace it. The grid icon next to a project shows all its tasks side by side, waiting ones first. Drag the lines between panes to resize them (double-click one to even it out), drag a pane by its handle to move it, enlarge one with `⌘⇧↵`, and close one with its × (the task keeps running). `⌘\` goes back to one.
- **Built-in terminal.** Press `⌃`` (or the terminal icon in a task's top bar) to open terminals below the agent, in the task's own folder with your own shell; open several as tabs, drag the line above them to resize. If an agent exits (say after `Ctrl+C`), the bar at the bottom resumes its conversation or opens a terminal right there. Pasting a copied image or file (from Finder, a screenshot, or a web page) gives the agent its path, so Claude Code and Codex attach it. Click a link in any terminal to open it in your browser (dragging still selects text). Nothing opens outside Duolo ("Open in system terminal" is still in the ⋯ menu). A task doesn't need an AI either: pick Terminal when creating it and type a command such as `pnpm dev` or `cargo test`, or leave it empty for a plain shell. It runs in a shell in the task's own branch, and the terminal stays open afterwards so you can keep typing. From the command line: `duolo new --writer shell "cargo test"`.

### Agents

- **The real CLIs.** The main pane is the agent itself (Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok and 36 more), and you can switch between them per task. Duolo doesn't change how they behave.
- **Terminal or chat.** Claude Code, Codex and agents that speak ACP (OpenCode, Grok, Antigravity, Gemini CLI, GitHub Copilot, Qwen Code, DeepSeek Harness, Hermes, Kimi Code, Kilo Code, goose, CodeBuddy, Cline, Cursor CLI, Droid, Kiro, Qoder CLI and Auggie) can also run in chat mode: Duolo draws the conversation, tool calls and approval buttons itself, and streams the reply as it is written. Switch with the icons in the task's top bar; it continues the same session, and new tasks use your last choice.
- **Hand off to another agent.** Click Hand off in the task's top bar (or right-click the task) and choose who takes over in the same folder or continues in a new task. A new task copies the current code, uncommitted changes included, to its own branch, and the original agent keeps working, so both run side by side. Either way the new agent gets the request and the recent conversation, plus an optional note from you, and looks at the current changes first. Switch back within a day and the earlier agent picks up its own conversation, told what happened while it was away. Use `duolo handoff <task> --to codex [--fork] [note]`. In the terminal UI, press `t`.
- **No startup questions.** Before starting an agent in a task, Duolo marks the folder as trusted in Claude Code (`~/.claude.json`) and Codex (`~/.codex/config.toml`, for the repository) and turns off their update prompts, so they don't stop to ask. Claude's entry is removed when the task closes.
- **Import session history.** In the desktop sidebar, open the project's ⋯ menu and choose **Import session history**. You can also use the history icon in New Task or search with ⌘K. Choose the original project folder or repository and the installed agent, search by title or session ID, then select **Import and resume**. Close the original client first to avoid two writers. Duolo resumes the same ID in a terminal, directly in that folder on its current branch. It skips project setup and creates no worktree. Closing the task leaves the folder and the original session in place.
  - The list uses the selected agent’s local history and current account on the project's host. Sessions already attached to a task are hidden. OpenCode, Kilo Code, goose, Kimi Code and Cline request up to 1,000 entries from their CLI. Other agents use local files or indexes. Some show only an ID. Refresh to scan again.
  - Where Duolo can read the transcript, it adds up to 20 recent text messages from the last MiB to the task for handoff. Otherwise, add a note when handing off to another agent. The original agent resumes from its own history.
  - Imported tasks stay pinned to the imported session ID so they do not pick up unrelated sessions in the same folder (agents that report session switches via hooks still update). Start a new task rather than running `/new` inside an imported terminal when you want a fresh conversation.
- **Sessions resume.** Reopening a task continues that agent's own conversation, by session ID (`claude --resume <id>`, `codex resume <id>`).
- **Accounts.** Duolo can install Claude Code and Codex for you and sign you in with your existing Claude or ChatGPT account; if it sees the Claude or ChatGPT desktop app, it offers to. You can sign in to several accounts (or use the ones already signed in to Orca); when one runs out of usage, Duolo switches to the next and continues the conversation. The bottom-left corner of the sidebar shows how much of the current 5-hour window and the week the current task's Claude or ChatGPT account has used (the same numbers as Claude Code's `/usage`); click it for the details: the plan, when each window resets, when you'll run out at the current pace, extra usage or credits, when the subscription renews, and your other accounts' usage, with a switch button. Settings → Accounts also shows each account's plan, usage and reset times. A switch is said at the top of the task and in the phone's conversation; when every account has run out, the task waits and goes on by itself once usage is back (you get a notification). A task can also have its own account, picked next to the agent in the new-task panel (or for an automation, or from the usage panel for a running task): it then uses only that one and waits for it when it runs out, so routine automations never use up the account you keep for urgent work. From the command line: `duolo new --account 2 "…"` (the number in Settings → Accounts, `default`, or the email).
- **Models.** Choose a model next to the agent or enter its ID. Claude, Codex, OpenCode, Kilo, Antigravity, Cursor CLI, Grok, Kiro and Pi can list models before a session starts. Some require sign-in. Kimi, Qwen and Hermes share their lists when you open a chat. Duolo remembers your choice on this computer for each local agent and account after a task is created. Choose **Default** to let the agent decide again. Lists refresh in the background after an agent update or a day, or manually from the menu. Duolo tries unlisted IDs when the list may be incomplete. If chat rejects the model, Duolo shows a notice and continues with the default. A terminal agent may report an invalid ID itself. You can also run `duolo new --model opus "…"`.
- **New task drafts.** Press Esc or click outside the panel to hide it. Reopen it with ⌘N to continue editing. Clicking + on another project moves the same draft there, including its text and images. Check the destination before submitting. Adding a project from the project picker selects it in the same draft. Duolo checks the repository list and automatic account again when you reopen the panel. Creating the task clears the draft. Only the text and linked issue survive an app restart.

### Review, merge and pull requests

- **Review Changes.** Open the review panel from the task toolbar or the sidebar context menu. When the writer supports native code review (currently Codex), you can run it first. Send findings back to the writer, check the fixes, then choose another agent to review the full task and verify those fixes. You can also start directly with another reviewer. Any agent that runs in a terminal can review. Each review runs in a temporary copy that includes uncommitted changes and new files, and the copy is deleted afterwards. Most agents review with read-only tools. The few that can't be limited to reading are told not to change anything, and the push and publish tokens in their environment are left out (logins saved on your computer still work). What they changed is checked afterwards and shown as a warning, and a pass from one that changed files doesn't count as a pass. They are marked with a shield where you pick a reviewer, and the review panel says so while they run. For code you don't trust, pick a reviewer that only reads; when Duolo picks a stand-in reviewer itself, it prefers one that does. Self-review leaves your preferred reviewer unchanged. As the reviewer reports issues, the desktop panel shows them one by one. Select fixes from the final list when the review finishes. In the terminal UI, press `r` for the default reviewer or `R` to pick one.
- **Reviews go in rounds, and settle.** The task you open shows its review on the right, and the sidebar's second line shows who reviewed it and where it stands. The reviewer concludes first (pass, n issues, or rethink the approach), then lists numbered findings as P0 (goes wrong once merged), P1 or P2. Only the P0 ones go back by default; tick others to send them too, and pick who fixes them: the writer, or another agent that takes the task over. The writer judges each finding before fixing it and replies (fixed, or not changing and why) with `duolo review reply <n> fixed|declined "note"`. You decide the ones it declined (leave it, or fix it anyway), then re-review: the reviewer checks the fixes and what changed since, and doesn't raise again what was settled in earlier rounds. From the command line: `duolo review [task] [-r codex] [--reason "why"]`, and `duolo review send <task> [--items 1,3] [--to <agent>]`.
- **Changes, merge and pull requests.** The diff icon in a task's top bar opens Changes: every file the task changed since it branched off, including uncommitted work and new files, each with its own +/−, and the diff of the one you pick. Click a line number to comment on it (⇧-click to cover several lines); collect a few and send them to the writing agent in one message, with file paths, line numbers and the code. Merge into the base branch commits uncommitted work first (the message is yours to edit) and then merges. Your own checkout is never put at risk: if it has uncommitted changes, is in the middle of a merge or rebase, would lose untracked or ignored files, or the merge would conflict, Duolo stops without touching anything and says why; if the base branch has moved on, it asks before creating a merge commit. Create PR pushes the branch and opens a pull request with the GitHub CLI (`gh`), title and description prefilled from the task. From the command line: `duolo diff`, `duolo merge` and `duolo pr`, for the current task or a task number.

### Duolo Bot

- **Duolo Bot.** Pinned at the top of the sidebar is a bot that coordinates work across all your projects. Tell it what you want done; it splits the work into tasks (work whose steps depend on each other stays in one task, done step by step by one agent; only independent work runs in parallel) and starts them on its own, each in its own worktree, telling you in one line who got what. The conversation stays a plain chat: what waits for you (plans to approve, tasks waiting for your choice, reviews waiting for your decision) is in the bot's side panel, opened from "N waiting for you" above its input, the button at the top, or ⌘⇧Y; each item opens in place into its form, and the panel also shows the team (plans in progress, recent requests, follow-ups) and what the bot can do. Big plans (three or more new tasks, or several projects) wait for your approval, and so does anything that leaves your computer. Ask it how things are going, have it continue an existing task, or ask which tasks can be archived. Besides tasks and automations, a plan can hold actions such as cleaning a task's build output or archiving a task; untick the items you don't want when a plan waits for approval. How much the bot does on its own is one setting in Settings → General → Duolo Bot: ask every time, on its own (the default), or hands off; merging, pushing, pull requests and installing plugins always wait for you. The same place picks the agent it runs on: by default your default agent. Any installed agent works: most take the bot's instructions as part of their system prompt or in a file they read, and the few that can't are marked “instructions in the conversation”: each new conversation starts by asking them to read the instructions, which they may follow less closely. Switching starts a new conversation on the new agent, and the bot can still look back at the last one. What it can do (the + by its input, or "Duolo Bot home" in ⌘K) shows shortcuts such as "Make a plugin" or "Free disk space", and the daily checks: once a day Duolo looks for idle task worktrees whose build output (`node_modules`, `target` and other git-ignored build folders) takes disk space and tells the bot only when it's worth it, at no token cost. Plugins come from the plugin catalog: search and install them in Settings → Plugins → Discover (or `duolo plugin search` and `duolo plugin add <id | git URL>`), let the bot suggest one (installing is an action you approve, and a plugin that runs code stays off until you agree to what it may do), or have the bot make one for you: it creates the plugin as a project, has an agent build it, loads it for you to try, and can share it with your team or submit it to the [official catalog](https://github.com/OtterMind/duolo-plugins). Plugins can also give the bot tools of their own. The bot can set itself wake-ups (at a time, or when a task stops) to follow up on its own, and keeps notes on how you like to work in a `memory.md` you can edit. The bot doesn't write code; it uses `duolo status`, `duolo plan propose`, `duolo send <task> "message"`, `duolo answer <task> <n>`, `duolo review`, `duolo action ls|run`, `duolo patrol run` and `duolo wake add|ls|rm`, which you can use yourself too (a plan proposed from outside the bot, by you or another task's agent, always waits for your approval).

### Status, notifications and safety

- **Status at a glance.** One row per task: which model, and whether it is running, waiting for you, done or failed, plus the review result. Search, collapse projects, double-click to rename, right-click for more.
- **Notifications.** When a task stops to ask you something, finishes, fails, or its review is done, you get a system notification (Notification Center on macOS, toasts on Windows, the desktop's notifications on Linux). Click it to open that task (macOS and Linux). Nothing is sent for the task you're looking at, brief flickers are ignored, and the same task doesn't notify twice in a minute. The Dock icon shows how many tasks are waiting for you (a red dot on the Windows taskbar). Turn "needs you" and "done" on or off separately in Settings → General.
- **Keeps working in the background.** `⌘W` hides the window (macOS). Quitting (`⌘Q`, or closing the window on Windows and Linux) while agents work, phones are paired or automations are on asks whether to keep running in the background: the window goes away, a menu bar / tray icon stays, and your phone keeps control. Duolo can also start in the background at login and keep the computer from idle sleep while agents work (Settings → General). Updates wait until you restart, and agents pick up again after it.
- **Nothing lost on close.** Closing a task commits uncommitted changes to its branch before deleting the working directory. If something can't be saved, such as a nested repository, the task stays open and Duolo tells you why. Files ignored by git, such as `.env`, are deleted.

### Token usage

- **Token usage.** The chart button at the top of the sidebar (next to the alarm clock; also "Token usage" in ⌘K) shows how many tokens the agents on this computer used in the last 24 hours, 7, 30 or 90 days: the total split into input, cache reads, cache writes and output, each hour or day per agent, and each agent and model. It reads the agents' own session records (Claude Code, Codex, Antigravity, OpenCode, Gemini CLI, GitHub Copilot, Kimi Code, Muse Code, Qwen Code and pi), sessions you ran outside Duolo included, the way T3 Code's usage page does; each reply counts once, also when a resumed or archived session copies it. The first look reads 90 days of records and takes a few seconds; afterwards only what was written since is read (kept in `~/.duolo/token-usage.json`, which can be deleted). A session counted once stays counted when its agent deletes it later (Claude Code deletes month-old ones). The numbers are tokens, not a bill: what a subscription charges isn't counted here. The phone app has the same page as a tab. It is the built-in plugin "Token usage": turn it off in Settings → Plugins and the button and the phone's tab go away.

### Automations

- **Automations.** Click the alarm clock at the top of the sidebar to open the Automations page and have Duolo do things on a schedule (every day, weekdays, every week, every hour, or any cron). Each automation picks where it runs: a new task in a project each time, handed to the agent you picked; an existing task, continuing its conversation; or no project (tasks go in a separate Automations project). You can also just tell the agent in a task "every weekday at 9, …" and it sets one up with Duolo's `duolo` command (Claude knows about it for now). The list shows each automation's state (its schedule, next run and last runs as dots) and can narrow to the ones that need a look or are paused; open one for its settings and its last 20 runs by day, and open a run for its whole summary and its task. Run one now or pause it from the list or its page. Tasks it started carry a clock icon and the run time in their title. When the agent finishes it reports a result and a summary: runs that found something, failed or wait for you reach the dispatch bot right away, and the rest go into a daily digest the bot writes at 9 a.m. You can also have the dispatch bot manage automations: it pauses, edits and runs them directly, and puts new or deleted ones in a plan for you to approve. An automation that fails 3 times in a row is paused, tasks whose run went fine and changed no code are archived after 3 days, new automations can start from a template, and the phone app's Automations tab lists them the same way: open one to pause it, run it now or read its runs. Automations run while Duolo is open (a closed window counts); if Duolo was quit, a run missed within the last 12 hours runs once when you open it again, and if the previous run is still working the next one is skipped. From the command line: `duolo automation add "Fix the flakiest test" --cron "0 9 * * 1-5"` (`--here` sends it into the current task, `--no-project` keeps it out of your projects), plus `ls`, `show`, `edit`, `run`, `pause`, `resume` and `rm`.

### Phone

- **Phone privacy.** In Settings → Phone you can hide task names and messages in new phone notifications, see when a phone was last active and revoke access. Update both devices to see detailed notifications with the new dedicated notification key. An updated phone paired with an older desktop shows generic alerts.
- **Phone.** Scan the QR code in Settings → Phone with the Duolo phone app, then approve the phone on your computer to check on tasks, answer agents and start new tasks while you're away. The app opens on your chat with Duolo Bot, with a line under its name about the tasks at work (tap it to see them) and everything that waits for you behind one button above the input; the full task list is one level down. Your phone gets a notification when a task needs you or finishes. From a task's menu you can hand it to another agent (here or as a new task) or ask one to review it, and the menu's AI accounts page shows each account's usage, lets you switch accounts and turns automatic switching on or off. Tap a `http://localhost:3000` link in a task (or type a port) to open your dev server's page on the phone: your computer fetches it from its own localhost and sends it through the same encrypted connection. It reaches only this computer's localhost, and you can turn it off in Settings → Phone. Live reload doesn't work there; tap reload. Messages and notifications between the phone and your computer are end-to-end encrypted, and the Duolo server ([server/](../server/README.md)) only relays them.

### Remote and multi-user servers

- **Background server and remote desktops.** Turn a machine—with or without a desktop—into a persistent Duolo server from Settings → Servers or from the command line with `duolo serve -d` (`duolo serve status` and `duolo serve stop` check or stop it; closing the desktop app leaves a detached server running). Another Duolo desktop connects in Settings → Servers either by pasting a one-time invite link (`duolo://server?v=1&…`) or directly over WebSocket (`ws://` / `wss://` with a bearer token).
- **Zero-config relay invite links.** Start the server with `--relay` (or `--relay=<URL>` for a self-hosted relay, or `relay = "…"` in `server.toml`) so machines behind NAT or firewalls need no port forwarding or public IP. Generate a 10-minute invite link or QR code in Settings → Servers or with `duolo serve link [--user <id>] [--workspace <path>]`; every link carries the server's X25519 public key and a one-time pairing secret so all RPCs and terminal streams are end-to-end encrypted with X25519 + HKDF-SHA256 + ChaCha20-Poly1305 and the relay never sees plaintext. List or revoke paired clients in Settings → Servers or with `duolo serve clients` and `duolo serve revoke <device-id>`.
- **Multi-user workspaces and data directory.** Multiple users can share one server while seeing only their own projects, tasks, git worktrees and Duolo state. Define `[[users]]` (`id`, `token`, `workspace`) in `~/.duolo/server.toml` (or bind `--user` and `--workspace` when creating an invite link); each user's Duolo state lives under `<data_dir>/users/<id>/duolo` and their default workspace under `<data_dir>/users/<id>/workspace` unless overridden. The server's own data directory (`~/.duolo/server` by default) can be customized in Settings → Servers, with `--data-dir <path>`, `data_dir` in `server.toml`, or `server_data_dir` in `~/.duolo/config.toml`.

### Community

- **Community.** The speech-bubble button at the bottom of the sidebar opens Duolo's community beside your tasks, on the right of the window; click it again to close it, and drag its left edge to make it wider. It is a group chat on [ReadmeX](https://readmex.ai), the same group as on ReadmeX's site and phone apps. Anyone can read it; to write, sign in to ReadmeX with GitHub or Google in your browser, or with a code ReadmeX emails you (the last email is filled in), and join the community. Reply to a message, write `@Readmex` to ask ReadmeX's AI, delete your own messages; links open in your browser. New messages arrive every few seconds while the panel is open and the window is in view, and nothing is fetched while it is closed. The "AI Trending" tab lists ReadmeX's top AI stories of the day; one opens on ReadmeX in your browser. The gear picks which ReadmeX community the panel shows (its name in `readmex.ai/c/<name>`) and signs you out. The sign-in is kept in the system's credential store and only sent to readmex.ai. It is the built-in plugin "Community": turn it off in Settings → Plugins and the button goes away.

### Voice

- **Voice.** Press `⌥Space` (`Alt+Space` on Windows and Linux) and talk; `↵` sends it, `⌥Space` again inserts it without sending. No system permission is needed besides the microphone. Recognition knows the task's file and code names and puts names said in pieces back together ("use state" → `useState`); add your own words in Settings → Voice. Duolo can tidy up what you said into an instruction before inserting it, and you can switch back to your exact words.

Speech is recognized by the Duolo server (which passes it to Doubao streaming speech recognition), the same on macOS, Windows and Linux:

- Duolo records from the current input device, so a headset's microphone works when you wear one. The system asks for microphone access the first time.
- Duolo uses task names and your word list locally to join names that come back in pieces ("export CSV" → `exportCsv`).
- The phone apps use the word list and the tidy-up setting from your computer.
- No sign-up: the first time, Duolo gets an anonymous identity from the server and keeps it in `~/.duolo/account.json`. The server limits use per identity per day.
- Your recording goes through the Duolo server to the recognition service. Task hints and recent conversations stay on the device during dictation. Optional cleanup sends the transcript to the configured model. If the server can't be reached, voice input is unavailable and Duolo says why.

## Shortcuts

These are the macOS keys. On Windows and Linux `⌘` is `Ctrl` and `⌥` is `Alt`, and `⌘` plus a letter also takes `Shift` (`⌘N` is `Ctrl+Shift+N`), because `Ctrl` plus a letter belongs to the agent in the terminal. `Ctrl+C` copies when text is selected, and `Ctrl+V` pastes.

| Key | Action |
|---|---|
| `⌘N` | New task (press Enter with nothing typed for a blank one) |
| `⌘K` | Search tasks |
| `⌥↓` | Next task waiting for you |
| `⌘O` | Add a project |
| `⌘⇧R` | Start the first review (native self-review when available) or toggle review progress and results |
| `⌃Tab` | Switch between the task's agents |
| `⌘1`–`⌘9`, `⌘⌥↑↓` | Switch tasks |
| `⌘\` | Put another task beside this one / back to one pane |
| `⌃`` | Show or hide the task's terminals |
| `⌘⌥←→` / `⌘⇧↵` | Side by side: go to the previous or next pane / enlarge the current one |
| `⌘⇧F` | Show the working directory in your file manager |
| `⌘⇧W` | Close the task |
| `⌥Space` | Voice input: press and talk, press again to insert without sending; held while talking, letting go inserts. Works with Duolo in the background. You can also click the microphone |
| `↵` / `Esc` while recording | Send / discard |
| `⇧↵` | New line in the agent's input |
| `⌘W` / `⌘Q` | Hide the window (macOS only) / quit or keep running in the background |

If another app already uses `⌥Space` (Alfred, Raycast, PowerToys Run), pick `⌃⌥Space` or `⌘⇧Space` in Settings → Voice input; Settings tells you when that happens.

## Configuration

`~/.duolo/config.toml`. Every field is optional:

```toml
writer = "claude"          # default agent for writing code
reviewer = "codex"         # default agent for reviews
server = "https://duolo.ottermind.cn"  # the Duolo server (speech recognition, phone pairing and relay); empty means none
server_data_dir = "~/.duolo/server"    # where `duolo serve` stores daemon state, relay pairing and per-user data

[agents.claude]            # changes the built-in settings; anything not listed stays as it is
command = "/opt/homebrew/bin/claude"
args = ["--model", "opus"]

[voice]
organize = false   # have the server tidy up filler words and self-corrections (off by default)
```

Set `PUBLIC_URL` on the server for the website and pairing links. The desktop uses the `server` setting above. Phones use the address in the pairing QR code. To build clients with a different default, edit `config/public-url.txt` before building the desktop and mobile apps.

### Adding another agent

In Settings → Agents, **Add agent** takes a name, the command that opens the agent's interactive interface, how it takes the first message (typed in once it's ready, as the last argument, or after an option such as `--prompt=`) and, optionally, the arguments that make it ask for nothing and the command of its ACP server for chat mode (with only that, it runs only in chat mode; with both, a conversation stays in the mode it began in). It then works like a built-in agent; one added there can be removed there too (its folder is kept in `~/.duolo/agents/.removed/`). **Browse the ACP Registry** lists the agents that speak the Agent Client Protocol; **Add** downloads the agent's own build for your system into `~/.duolo/acp/` (or runs it with `npx` or `uvx`, which need Node.js or uv), and it then runs in chat mode only. Agents Duolo already has show as already available. With a WSL distro or another host connected, choose where agents are added at the bottom of the page: a host has agents of its own, and a new task in one of its projects offers the agents there. When a chat-mode agent asks you to sign in first, its error lists the ways it offers: one that runs in a terminal opens in Duolo's sign-in window, and you can go on chatting when it's done; the others the agent carries out itself, often in your browser. Every agent is a plugin: an `agent.toml` that says how to start, resume and review with it, in `~/.duolo/agents/<id>/`, which is what Add agent writes. See [docs/agents.md](agents.md) (in Chinese). How Duolo keeps working when an agent updates (status reports, no startup dialogs, version checks, hooks) is in [docs/agent-compat.md](agent-compat.md).

## Languages

The app, menus, system permission prompts, error messages, the command line and the terminal UI are available in 14 languages. Duolo follows your system language by default; switch it in Settings (bottom left of the sidebar), and the command line and terminal UI follow. The conventions are in [docs/i18n.md](i18n.md); every new feature has to follow them.

## Architecture

Details are in [architecture.md](architecture.md) (in Chinese).

```
app/ (React + xterm.js)
   │ Tauri commands / events / channels
duolo-app ─┐
duolo-tui ─┴▶ duolo-engine ─▶ duolo-pty   (PTY, output, state detection)
     │              ├───────▶ duolo-git   (worktrees, diffs)
     └▶ duolo-voice └───────▶ duolo-core  (model, config, storage)
```
