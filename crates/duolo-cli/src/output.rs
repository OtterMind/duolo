//! What the commands print. The standard `println!` panics when it can't write, and whoever reads the output may stop
//! at any time (`duolo ls | head -1`): these take its place in this crate. Once a write failed, the rest is dropped
//! and the command goes on, so that one that changes something never stops halfway; [`finish`] tells what went wrong.

use std::fmt::Arguments;
use std::io::{self, ErrorKind, Write};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Why nothing is written any more.
static FAILED: Mutex<Option<io::Error>> = Mutex::new(None);

macro_rules! print {
    ($($arg:tt)*) => { $crate::output::print(format_args!($($arg)*)) };
}

macro_rules! println {
    () => { $crate::output::print(format_args!("\n")) };
    ($($arg:tt)*) => { $crate::output::print(format_args!("{}\n", format_args!($($arg)*))) };
}

macro_rules! eprint {
    ($($arg:tt)*) => { $crate::output::eprint(format_args!($($arg)*)) };
}

macro_rules! eprintln {
    ($($arg:tt)*) => { $crate::output::eprint(format_args!("{}\n", format_args!($($arg)*))) };
}

fn failed() -> MutexGuard<'static, Option<io::Error>> {
    FAILED.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn print(text: Arguments<'_>) {
    let mut failed = failed();
    if failed.is_none() {
        *failed = io::stdout().lock().write_fmt(text).err();
    }
}

/// There is nowhere left to say that this failed.
pub(crate) fn eprint(text: Arguments<'_>) {
    let _ = io::stderr().lock().write_fmt(text);
}

/// Whether what is printed gets nowhere: time to end for a command that prints until it is stopped.
pub(crate) fn closed() -> bool {
    failed().is_some()
}

/// Writes out what is left. An error unless everything was written or the reader had enough.
pub(crate) fn finish() -> io::Result<()> {
    let mut failed = failed();
    let result = match failed.take() {
        Some(err) => Err(err),
        None => io::stdout().lock().flush(),
    };
    result.or_else(|err| if err.kind() == ErrorKind::BrokenPipe { Ok(()) } else { Err(err) })
}

/// Standard output for what is copied to it as it comes, under the same rules.
#[derive(Debug)]
pub(crate) struct Stdout {
    /// Writing fails once the output is closed, which ends the copying. Otherwise the rest is dropped.
    pub fails: bool,
}

impl Write for Stdout {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut failed = failed();
        if failed.is_none() {
            *failed = io::stdout().lock().write_all(bytes).err();
        }
        if self.fails && failed.is_some() {
            return Err(ErrorKind::BrokenPipe.into());
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut failed = failed();
        if failed.is_none() {
            *failed = io::stdout().lock().flush().err();
        }
        Ok(())
    }
}
