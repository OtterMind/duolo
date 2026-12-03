# Built-in plugins

Plugins that ship inside Duolo. They are compiled into the program (see `crates/duolo-plugin-host/src/registry.rs`)
and use the same manifest format as any other plugin (docs/plugin-p0.md), with two differences: their ids start
with `duolo.`, and `%key%` texts come from Duolo's own `locales/*.json`.

To add one, create `<id>/duolo-plugin.toml` here and list the id in the `builtin!` macro.
