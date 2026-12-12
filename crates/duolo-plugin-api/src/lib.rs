//! The public plugin interface of Duolo (see docs/plugin-design.md and docs/plugin-p0.md).
//!
//! This crate holds types and checks only, no runtime: the manifest (`duolo-plugin.toml`), capabilities,
//! the messages between the host and a plugin, the color table that themes fill in, and the `when`
//! expressions of toolbar buttons. Built-in plugins, the host and the TypeScript SDK all build on it.
//!
//! It is versioned and additive-only, like `duolo_core::wire`: fields are added, never changed or removed,
//! and an unknown message type is ignored rather than rejected. Only `duolo-core` sits below it.

pub mod capability;
pub mod manifest;
pub mod native;
pub mod problem;
pub mod protocol;
pub mod theme;
pub mod vscode;
pub mod when;

pub use capability::Capability;
pub use duolo_core::wire::Overview;
pub use duolo_core::{Command, CommandResult, EventKind, TaskEvent, TaskId};
pub use manifest::{check, check_builtin, Checked, Execution, Manifest, MANIFEST_FILE};
pub use native::{HostApi, HostApiExt, Job, NativeEntry, NativeFactory, NativePlugin, PluginError};
pub use problem::{Code, Problem, Severity};

/// Version of the plugin interface: `(major, minor)`. Adding methods or fields bumps the minor version;
/// changing the meaning of something that exists bumps the major one.
pub const API_VERSION: (u32, u32) = (1, 3);

/// The Duolo version this build is, which `engines.duolo` in a manifest is compared with.
pub const DUOLO_VERSION: &str = env!("CARGO_PKG_VERSION");
