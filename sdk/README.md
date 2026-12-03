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

In `duolo-plugin.toml`, declare the capabilities, activation events and contributions your program uses. For example, add `hooks:transform` and `schedule` to `capabilities` and add these entries:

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

A transform receives the previous plugin’s result. Preserve the project, task and agent identifiers. The host allows one second per plugin and two seconds for the full chain. A timeout or invalid reply leaves the previous payload in effect. `agent.prompt.before` applies to submitted messages, including chat and phone messages. Raw PTY keystrokes and edits to unsent text bypass this hook.

Schedules use local time. After downtime the host can fire the latest missed occurrence within 12 hours. Each schedule receives a persistent run number. Use it when making idempotent external requests.

Use `activation = ["event:status"]` and `task:read` to wake a plugin on task status changes. Register its handler with `duolo.events.on("status", (event, dropped) => …)`. Use `eventsSince(task, after)` to read missed events. Command, hook and schedule contributions can activate the program directly.

## Trying the examples

The [Feishu example](examples/acme.feishu) sends a task’s title to a configured Feishu bot when its agent reports idle. Install its local SDK dependency in the repository checkout:

```sh
cd sdk/examples/acme.feishu
npm install --offline --ignore-scripts --package-lock=false
duolo plugin check .
duolo plugin dev .
```

Provide a bot webhook in the desktop process environment as `DUOLO_FEISHU_WEBHOOK` or in the plugin’s private storage under `webhook`. Without a webhook the plugin records `webhookMissing` in its log. Its “Send test message” command uses the same endpoint. The [Python example](examples/acme.python) implements a ping command using only standard input, standard output and JSON.

## TypeScript

TypeScript consumers can install [@duolo/plugin](typescript) from the local folder, import `definePlugin` and compile their entry point to ESM for Node 20 or newer. Set `main.args` to the generated JS file. Include the SDK dependency when distributing your plugin.

Run `node sdk/typescript/generate.mjs` from the repository root to regenerate wire declarations from the Rust types. The desktop build checks the generated file for drift. The [protocol definitions](../crates/duolo-plugin-api/src/protocol.rs) and [fixtures](../crates/duolo-plugin-api/fixtures/protocol.json) describe the messages used by other languages.
