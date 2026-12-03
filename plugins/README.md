# Built-in plugins

Plugins that ship inside Duolo. They are compiled into the program (see `crates/duolo-plugin-host/src/registry.rs`)
and use the same manifest format as any other plugin (docs/plugin-p0.md), with two differences: their ids start
with `duolo.`, and `%key%` texts come from Duolo's own `locales/*.json`.

To add one, create `<id>/duolo-plugin.toml` here and list the id in the `builtin!` macro.

### Widgets and task panels

Built-in terminal, changes, review and database panels register their toolbar entries in their
manifests. Disabling a panel removes its entry. A plugin can contribute a host-rendered panel or
widget without running a program. Text, heading and code blocks render as plain text and support
the plugin's locale keys. The host rejects native renderer names in external packages.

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
supports `dock:sidebar` cards and `dock:statusbar` launchers. The built-in system monitor samples
local CPU and memory while open, the music player opens a local audio file, and 2048 pauses when
an agent needs input. All three can be disabled separately in Settings → Plugins.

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
