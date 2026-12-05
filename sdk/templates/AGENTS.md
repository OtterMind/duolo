# Building this Duolo plugin

This folder is a Duolo plugin. `duolo-plugin.toml` declares what it is and what it may do; for a program plugin, `main.mjs` runs it with the SDK copied into `sdk/` (types in `sdk/index.d.mts` and `sdk/wire.d.mts`). The full guide is the SDK README: https://github.com/OtterMind/duolo/blob/main/sdk/README.md

## The loop

1. Change the manifest or the code.
2. `duolo plugin check .`: it must pass with no errors before anything else.
3. `duolo plugin dev .`: loads this folder in Duolo in development mode. Edits reload it on its next activation; run it once, not after every change.
4. `duolo plugin logs <id>` shows what the program logged (`duolo.log("info", "...")`).
5. If this folder is a git repository, commit your work as you go.

If you work in a copy of the plugin's folder (a Duolo task worktree), `duolo plugin dev .` loads the copy. Once the work is merged, load the plugin's own folder again with `duolo plugin dev <plugin folder>` and drop the copy with `duolo plugin dev <copy> --remove`.

When it works, say exactly how to try it in Duolo: which command in ⌘K, which button, or what to ask Duolo Bot.

## Rules

- Ask only for the capabilities the plugin needs, in `capabilities`. Users see them before turning the plugin on, and Duolo enforces them.
- Text the user sees goes through `%key%` in the manifest and `locales/<language>.json` (English in `locales/en.json`; other languages are welcome, `duolo plugin check` says which are missing).
- Don't download and run other code, and don't write secrets into files: use `duolo.secrets`. Keep data in `duolo.storage` or `duolo.dataDir`.
- The `duolo.` id prefix is Duolo's own; keep this plugin's id.

## Giving Duolo Bot a tool

A program plugin can offer Duolo Bot something to do. Declare it:

```toml
[[contributes.bot_tools]]
name = "post-standup"
title = "Post the standup"
description = "Posts what your tasks did yesterday to the team channel"
guide = "Posts yesterday's summary to the team channel. Params: {\"channel\": \"name, optional\"}"
risk = "external"
icon = "message-square"
```

and answer it in `main.mjs`:

```js
duolo.botTools.register("post-standup", async (params) => {
  // ... do it ...
  return "Posted the standup to #team.";
});
```

The bot sees it as the action `<plugin id>.post-standup`. `risk` (`read`, `reversible`, `hard` or `external`) decides whether the user must approve it first; Duolo raises it to match the capabilities (a plugin that can reach the network counts as `external`). `guide` is for the bot, in English: what it does, when to use it, and its params. With a `description`, the bot's home shows a card for it.

## Sharing

- With a team: make this folder a git repository if it isn't one (`git init`, commit) and push it; others install it with `duolo plugin add <git URL>#<commit>`.
- In the official catalog: push it to a public repository, then `duolo plugin entry . --repo <git URL>` prints the entry to add to `index.json` in https://github.com/OtterMind/duolo-plugins with a pull request.
