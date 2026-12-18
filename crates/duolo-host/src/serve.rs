//! `duolo serve --stdio`: a single-client ephemeral host without a window, driven by the desktop app over standard
//! input and output (docs/design/wsl-host.md), built on [`crate::server::ManagedHost`].

use std::io::{BufRead, Write};
use std::sync::Arc;

use crate::server::{HostOptions, LineReader, LineWriter, ManagedHost};
use crate::HostState;

/// Serves the desktop on `input` and `output` until the input ends or the desktop asks to shut down; the agents are
/// stopped either way.
pub fn serve(input: impl BufRead, output: impl Write + Send + 'static, host: Arc<HostState>) {
    let managed = ManagedHost::start(host, HostOptions::ephemeral());
    managed.serve_client(LineReader::new(input), LineWriter::new(output));
    managed.shutdown();
}
