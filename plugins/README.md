# Built-in plugins

Plugins that ship inside Duolo. They are compiled into the program (see `crates/duolo-builtins`)
and use the same manifest format as any other plugin (docs/plugin-p0.md), with two differences: their ids start
with `duolo.`, and `%key%` texts come from Duolo's own `locales/*.json`.

To add one, create `<id>/duolo-plugin.toml` here; `crates/duolo-builtins` finds it by itself. A plugin with
code is a crate in the same folder exporting `entry()`, and adds one line to `crates/duolo-builtins/Cargo.toml`
(the build says which). Its UI goes in `app/src/plugins/<folder>/`: an `index.tsx` exporting the windows it
draws (`views`, by the names its manifest gives its native panels), its components, and its own `.css`
(theme variables only). Its texts go in `locales/*.json`. Nothing else in Duolo names it
(docs/builtin-plugins.md, "新功能不改内核").

### Where things go: entries

What a plugin puts in Duolo's interface is an entry with a slot. Duolo draws every slot the same way for every
plugin; a new feature picks one of these, and only a new place needs a change in Duolo.

| Slot | Where | Click |
|---|---|---|
| `task.toolbar` | A button on a task's toolbar | `command:`, `panel:` or `widget:` |
| `task.more` | An item in a task's "More" menu | the same |
| `project.menu` | An item in a project's menu in the sidebar, and its tasks' | `panel:<native panel>`; the window gets the project |
| `sidebar.footer` | A button at the bottom of the sidebar (needs an icon) | `panel:<native panel>`; a window for the whole app |

```toml
[[contributes.panels]]
id = "feedback"
title = "%feedback.title%"
native = "feedback"

[[contributes.entries]]
id = "feedback"
slot = "sidebar.footer"
icon = "lightbulb"
title = "%feedback.title%"
action = "panel:feedback"
```

`task_actions`, `task_menu`, `project_menu` and `app_actions` still work: they are entries in `task.toolbar`,
`task.more`, `project.menu` and `sidebar.footer`. Icons are names from the toolbar icon list; an installed plugin
may also use a monochrome `.svg` from its folder. A window opens web pages with
`ctx.call("url/open", { url })` (`https` only, capability `url:open`).

### Widgets and task panels

The database window registers its toolbar entry and project menu item in its manifest. Disabling the
plugin removes them. (The terminal, changes and review panels are Duolo's own UI, not plugins.) A plugin can contribute a host-rendered panel or
widget without running a program. Text, heading and code blocks render as plain text and support
the plugin's locale keys.

```toml
[[contributes.widgets]]
id = "notes"
label = "Release notes"
placement = "float"
blocks = [{ type = "text", text = "%releaseNotes%" }]

[[contributes.task_menu]]
id = "show-notes"
title = "Release notes"
action = "widget:notes"
```

The sidebar widget button opens floating widgets. Drag the grip to move the window. The host also
supports `dock:sidebar` cards and `dock:statusbar` launchers. Duolo ships no widgets of its own.

### Appearance extensions

An enabled data plugin can supply fonts, SVG icon masks and styles independently of a color theme.
Packages apply in plugin ID order. Resources in the selected color theme's package take precedence.
Turning the package off restores the previous values, including fonts in open terminals.

```toml
[[contributes.fonts]]
target = "monospace"
file = "assets/code.woff2"

[[contributes.icon_themes]]
icons = { settings = "assets/gear.svg", "file-diff" = "assets/diff.svg" }

[[contributes.styles]]
part = "task-row"
radius = 6
font_size = 14
```

Font targets are `interface` and `monospace`; fonts must be local WOFF or WOFF2 files.
Icon names use the toolbar icon list. Supported parts are `sidebar`, `task-row`, `toolbar`,
`terminal` and `composer`. The renderer accepts border radii from 0–24 pixels and font sizes
from 10–24 pixels. Terminal cell size is controlled by the user's terminal font-size preference.
