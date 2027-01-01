//! What goes between the app and a holder: frames of a kind, a length and that many bytes. The app's first frame on a
//! connection is an [`Ask`]; the holder answers it, and a connection that started or attached a terminal then carries
//! that terminal both ways.
//!
//! Holders of earlier versions of Duolo are still talked to: kinds and fields are only added, never changed, and what
//! isn't known is skipped.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::session::Exit;
use crate::status::Reported;

/// From the app: an [`Ask`], once.
pub const ASK: u8 = 1;
/// Bytes for the program.
pub const INPUT: u8 = 2;
/// A [`Resize`].
pub const RESIZE: u8 = 3;
/// End the program and all it started.
pub const STOP: u8 = 4;
/// The app has the terminal it had started: from here on it stays when the connection ends.
pub const TAKEN: u8 = 5;
/// A value kept for the next one to attach ([`Opened::note`]).
pub const NOTE: u8 = 6;

/// From the holder: `Result<_, Refusal>` for the ask, once.
pub const ANSWER: u8 = 16;
/// What the program printed before; followed by what it prints from now on.
pub const PAST: u8 = 17;
pub const OUTPUT: u8 = 18;
/// How many more bytes of [`INPUT`] reached the terminal (4 bytes, big-endian).
pub const WRITTEN: u8 = 19;
/// The program's [`Exit`]: nothing follows.
pub const EXIT: u8 = 20;

/// Larger frames are a mistake (or not from Duolo): the connection is given up.
const FRAME_MAX: usize = 32 << 20;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Ask {
    /// Which terminals it holds: a [`Status`].
    Status,
    /// Stay while this connection lasts.
    Use,
    /// Run a program: [`Opened`], then the terminal.
    Start(Launch),
    /// Connect to a terminal: [`Opened`], then the terminal. `take`: also from whoever is connected to it now.
    Attach { id: u64, take: bool },
    /// End these and wait until they are gone.
    End { ids: Vec<u64> },
}

/// The whole command: the holder's own environment is none of the agent's business.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Launch {
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub rows: u16,
    pub cols: u16,
    #[serde(default)]
    pub label: Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Status {
    pub build: String,
    pub terminals: Vec<Listed>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Listed {
    pub id: u64,
    pub label: Value,
    pub running: bool,
    /// Someone is connected to it.
    pub attached: bool,
    /// Since when nobody was (Unix milliseconds).
    #[serde(default)]
    pub away_since: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Opened {
    pub id: u64,
    pub pid: Option<u32>,
    pub rows: u16,
    pub cols: u16,
    /// How long ago it started (milliseconds).
    pub age: u64,
    #[serde(default)]
    pub reported: Option<Reported>,
    #[serde(default)]
    pub working_reports: u64,
    #[serde(default)]
    pub note: Value,
    /// What starting it took; earlier holders don't say.
    #[serde(default)]
    pub took: Option<Took>,
}

/// The steps of a start that may take long, in milliseconds.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Took {
    /// Opening the pseudo terminal: on Windows a program of its own.
    pub console: u64,
    /// Starting the program in it.
    pub program: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Resize {
    pub rows: u16,
    pub cols: u16,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Refusal {
    /// There is no such program.
    #[serde(default)]
    pub not_found: bool,
    pub message: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Ended {
    pub code: u32,
    pub success: bool,
}

impl From<Ended> for Exit {
    fn from(ended: Ended) -> Self {
        Self { code: ended.code, success: ended.success }
    }
}

/// The bytes of one frame.
pub fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(body.len() + 5);
    bytes.push(kind);
    bytes.extend_from_slice(&u32::try_from(body.len()).unwrap_or(u32::MAX).to_be_bytes());
    bytes.extend_from_slice(body);
    bytes
}

pub fn json_frame(kind: u8, value: &impl Serialize) -> io::Result<Vec<u8>> {
    Ok(frame(kind, &serde_json::to_vec(value)?))
}

pub fn send(to: &mut impl Write, kind: u8, body: &[u8]) -> io::Result<()> {
    to.write_all(&frame(kind, body))
}

/// The next frame; `UnexpectedEof` when the connection ended.
pub fn receive(from: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 5];
    from.read_exact(&mut head)?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > FRAME_MAX {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too long"));
    }
    let mut body = vec![0; len];
    from.read_exact(&mut body)?;
    Ok((head[0], body))
}
