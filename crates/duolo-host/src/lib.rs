//! What a Duolo host does without a window: the views it sends to the UI and the commands it runs.
//!
//! The desktop app runs the local host in its own process; a remote host (a WSL distro, see
//! docs/design/wsl-host.md) runs the same code in `duolo serve`. Nothing here depends on Tauri.

pub mod client;
pub mod commands;
mod error;
pub mod hosts;
pub mod live;
#[doc(hidden)]
pub mod perf;
pub mod phone;
pub mod rpc;
pub mod serve;
#[cfg(unix)]
pub mod shell_env;
mod state;
pub mod view;
pub mod wsl;

pub use error::{Error, Res};
pub use state::HostState;
