# Developing Duolo plugins

Create a program plugin in your current directory. The generated folder includes the SDK runtime and TypeScript declarations, so you can run the example offline.

```sh
duolo plugin new acme.demo --template program
duolo plugin check acme.demo
duolo plugin dev acme.demo
```

Open the desktop app and run the plugin’s command from the command palette. The terminal follows its log. Editing source files or the manifest reloads a development program on its next activation. The watcher skips symlinks and the dependency and build folders named `node_modules`, `.git` and `target`. Ctrl-C ends log watching. Use `duolo plugin dev acme.demo --remove` to unregister the directory. For a theme, use `--template data`.

**Development access.** Register only programs you trust. Development programs run with your OS account and receive their declared Duolo capabilities, including development-only permissions. Installed programs ask for permission in Settings → Plugins. Ordinary Node programs use the shared runner, while development programs get their own process. Use URLs derived from `import.meta.url` for resources next to your code. Use `duolo.dataDir` or `duolo.storage` for persistent data.

## Adding behavior

In `duolo-plugin.toml`, declare the capabilities, activation events and contributions your program uses. For example, add `hooks:transform` (for `task.create.before`), `hooks:prompt` (for `agent.prompt.before`) and `schedule` to `capabilities` and add these entries:

```toml
[[contributes.hooks]]
hook = "task.create.before"

[[contributes.schedules]]
id = "daily"
cron = "0 9 * * 1-5"
```

Register the corresponding handlers in the entry file:

```js
import { definePlugin } from "./sdk/index.mjs";

export default definePlugin({
  activate(duolo) {
    duolo.commands.register("overview", () => duolo.overview());
    duolo.hooks.on("task.create.before", draft => ({
      ...draft, prompt: draft.prompt + "\nFollow CONTRIBUTING.md.",
    }));
    duolo.schedules.on("daily", ({ run }) => duolo.log("info", String(run)));
  },
});
```

A transform receives the previous plugin’s result. Preserve the project, task and agent identifiers. The host allows one second per plugin and two seconds for the full chain. A timeout or invalid reply leaves the previous payload in effect. `agent.prompt.before` applies to submitted messages, including chat and phone messages. It needs `hooks:prompt`, a high-risk capability: like `agent:send`, it only takes effect for plugins in development (`duolo plugin dev`) for now. Rewritten text may not contain control characters other than line breaks and tabs. Raw PTY keystrokes and edits to unsent text bypass this hook.

Schedules use local time. After downtime the host can fire the latest missed occurrence within 12 hours. Each schedule receives a persistent run number. Use it when making idempotent external requests.

Use `activation = ["event:status"]` and `task:read` to wake a plugin on task status changes. Register its handler with `duolo.events.on("status", (event, dropped) => …)`. Use `eventsSince(task, after)` to read missed events. Command, hook and schedule contributions can activate the program directly.

## Task panels and terminals

A data plugin can put a panel beside a task. Declare the panel and point a toolbar button or a menu item at its ID. The host renders each block as plain text, including code samples. Titles and block text accept the same `%key%` references as other contributions.

```toml
[[contributes.panels]]
id = "guide"
title = "Project guide"
blocks = [
  { type = "heading", text = "Run the checks" },
  { type = "text", text = "Use the project terminal." },
  { type = "code", text = "npm test" },
]

[[contributes.task_actions]]
id = "show-guide"
title = "Project guide"
icon = "book-open"
action = "panel:guide"
```

A program plugin with the `terminal:open` capability can open a new auxiliary shell in the task folder. The user can watch the command run in the bundled Terminal panel. The returned number belongs to this plugin and task. A plugin can write to its own auxiliary shells while its permission and the bundled Terminal plugin are enabled.

```js
duolo.commands.register("start-dev", async ({ task }) => {
  if (task == null) return;
  const terminal = await duolo.terminal.open(task);
  await duolo.terminal.write(task, terminal, "npm run dev\r");
});
```

## Tools for agents

A program plugin can give tools to the agents Duolo starts. Duolo hands each plugin's tools to Claude Code and Codex as an MCP server, and any agent can run them with `duolo tool ls` and `duolo tool call <tool> '<JSON arguments>'`. Every call comes from a task's agent, and Duolo tells the plugin which task asks. Write the description and the input schema for the agent's model, in English.

To let the user decide which tasks may use what, declare grant levels, lowest first. The user sets a level per project (the default for its tasks) and per task in your plugin's interface; you store them with `duolo.grants` (capability `grants:own`). A tool call carries the levels the task has, and nothing for resources it may not use. Keep passwords with `duolo.secrets` (capability `secrets:own`), which saves them in the system's credential store and never in your storage or log.

```toml
capabilities = ["grants:own", "secrets:own"]

[[contributes.agent_tools]]
name = "redis_get"
description = "Read one key from a Redis server granted to this task."
input_schema = { type = "object", properties = { server = { type = "string" }, key = { type = "string" } }, required = ["server", "key"] }

[[contributes.grants]]
kind = "server"
levels = ["read", "write"]
```

```js
duolo.tools.register("redis_get", async ({ grants, arguments: { server, key } }) => {
  if (!grants[server]) throw new Error(`This task may not use ${server}. Allow it in the Redis panel.`);
  const password = await duolo.secrets.get(server);
  return await readKey(server, password, key);
});
```

A thrown error's message reaches the agent as it is, so write it for the user who will read it.

## Tools for Duolo Bot

A program plugin can also give Duolo Bot something to do. Each tool becomes an action of kind `<plugin id>.<name>`: the bot runs it directly, or puts it in a plan for the user to approve, depending on its `risk` (`read`, `reversible`, `hard` or `external`) and the user's settings. Duolo raises the risk to match the plugin's capabilities, so a plugin that can reach the network or send to agents always counts as `external`, and one that creates tasks or keeps secrets at least as `hard`. Write `guide` for the bot, in English: what it does, when to use it, and its params (a JSON object). With a `description`, the bot's home shows a card for it.

```toml
capabilities = ["net:hooks.slack.com"]

[[contributes.bot_tools]]
name = "post-standup"
title = "%tool.post%"
description = "%tool.postBody%"
guide = "Posts yesterday's summary to the team channel. Params: {\"channel\": \"name, optional\"}"
risk = "external"
icon = "message-square"
```

```js
duolo.botTools.register("post-standup", async ({ channel = "team" }) => {
  await post(channel, await summary());
  return `Posted the standup to #${channel}.`;
});
```

Return one sentence on what was done; it goes to the bot and onto the plan card. A thrown error's message is shown as why it failed.

## Making plugins with Duolo Bot

Ask Duolo Bot to make one (its home has a "Make a plugin" entry, as does Settings → Plugins → Discover). It asks what the plugin should do, runs `duolo plugin new <id> --project` to create it in `~/DuoloProjects/Plugins/<id>` as a Duolo project, and proposes a task there. The generated `AGENTS.md` (and `CLAUDE.md`) tells the writing agent how to check and load it. When you're happy with it, the bot can share it: push it for your team (`duolo plugin add <git URL>#<commit>` installs it), or submit it to the [official catalog](https://github.com/OtterMind/duolo-plugins) with the entry `duolo plugin entry <folder> --repo <URL>` prints.

## Trying the examples

The [Feishu example](examples/acme.feishu) sends a task’s title to a configured Feishu bot when its agent reports idle. Install its local SDK dependency in the repository checkout:

```sh
cd sdk/examples/acme.feishu
npm install --offline --ignore-scripts --package-lock=false
duolo plugin check .
duolo plugin dev .
```

Provide a bot webhook in the desktop process environment as `DUOLO_FEISHU_WEBHOOK` or in the plugin’s private storage under `webhook`. Without a webhook the plugin records `webhookMissing` in its log. Its “Send test message” command uses the same endpoint. The [Python example](examples/acme.python) implements a ping command using only standard input, standard output and JSON.

The [notes example](examples/acme.notes) gives agents two tools for a shared note. Run “Allow this task to read the note” or “… write the note” from a task (⌘K); its agent can then use `notes_read` and `notes_append`, as MCP tools in Claude Code and Codex or with `duolo tool call`. Install and register it like the Feishu example.

## TypeScript

TypeScript consumers can install [@duolo/plugin](typescript) from the local folder, import `definePlugin` and compile their entry point to ESM for Node 20 or newer. Set `main.args` to the generated JS file. Include the SDK dependency when distributing your plugin.

Run `node sdk/typescript/generate.mjs` from the repository root to regenerate wire declarations from the Rust types. The desktop build checks the generated file for drift. The [protocol definitions](../crates/duolo-plugin-api/src/protocol.rs) and [fixtures](../crates/duolo-plugin-api/fixtures/protocol.json) describe the messages used by other languages.

### Account quota events

Request `usage:read` and list the events your plugin needs in `activation`. A listener can wake its own queued work when a quota window resets.

```toml
capabilities = ["usage:read"]
activation = ["event:quota_reset"]
```

```ts
duolo.events.on("quota_reset", async ({ agent, account, minutes }) => {
  await retryWaitingWork(agent, account, minutes);
});
```

The desktop host sends `quota_changed` for the initial window and subsequent changes, `quota_warning` when usage reaches 80%, `quota_limit` at 100% or when the agent reports a limit, and `quota_reset` when the window rolls over. Each event includes an agent type, an opaque numeric account handle and a Unix timestamp. Window events also include their duration in minutes, the percentage used and a reset time when available. Account handles are local to the running desktop session. The host monitors enabled sources while a plugin subscribes, including when the sidebar meter is hidden.

### Providing quota windows

The [clock-based quota example](examples/acme.quota) runs locally with Python 3 and needs no account. From the repo root, run `duolo plugin dev sdk/examples/acme.quota` to try it in the sidebar.

Declare `usage:provide` and a `[[contributes.usage_sources]]` entry with its own `id`, localized `title` and registered `command`. The host calls that command with no task, agent, arguments or account credentials. Return a JSON object such as `{"windows":[{"minutes":60,"percent":25,"resetsAt":1830000000}]}`. A report can contain up to 32 windows with distinct positive durations and percentages from 0 through 100. The optional reset time is in Unix seconds. The host refreshes at most once per minute while the meter or a quota observer requests data. Reports disappear when the provider is disabled. Other plugins with `usage:read` can observe window changes.
