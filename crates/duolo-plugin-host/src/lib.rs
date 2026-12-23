//! The plugin host (docs/plugin-p0.md, "Plugin host"): finds plugins, checks them, remembers which are on,
//! and runs their programs. It never depends on the engine: the desktop app hands it what it needs through
//! [`Desk`], the same way `duolo-link` works, so it can be tested on its own and later move into a daemon.

pub mod actions;
pub mod bot_tools;
pub mod catalog;
pub mod crash;
pub mod desk;
mod dev;
pub mod files;
pub mod gate;
pub mod hooks;
pub mod host;
pub mod install;
pub mod log;
pub mod native_program;
pub mod node;
pub mod process;
pub mod queue;
pub mod registry;
pub mod rpc;
pub mod runner;
pub mod schedule;
pub mod secrets;
pub mod state;
pub mod storage;
pub mod themes;
pub mod widgets;

pub use desk::Desk;
pub use host::{CommandInfo, Host, HostError, HostOptions, NodeInfo, PluginInfo, PluginMessage, ProblemInfo};
pub use registry::{Builtins, Consent, Origin, Plugin, Registry};
pub use state::{fingerprint, PluginState, StateEntry};
