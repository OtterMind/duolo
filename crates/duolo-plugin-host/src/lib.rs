//! The plugin host (docs/plugin-p0.md, "Plugin host"): finds plugins, checks them, remembers which are on,
//! and (from step 4 on) runs their programs. It never depends on the engine: the desktop app hands it what it
//! needs, the same way `duolo-link` works, so it can be tested on its own and later move into a daemon.

pub mod files;
pub mod registry;
pub mod state;
pub mod themes;

pub use registry::{Origin, Plugin, Registry};
pub use state::{fingerprint, PluginState, StateEntry};
