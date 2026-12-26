//! What signing in may ask the user.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde::Serialize;

use crate::Cancel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// The account's password on the host.
    Password,
    /// The passphrase of a key file on this computer.
    Passphrase,
    /// Whatever else the server asks: usually a one-time code.
    Code,
    /// Whether to trust a host seen for the first time. Answered with [`Answer::Text`], whatever the text.
    HostKey,
    /// Nothing to answer: the user has something to do meanwhile (touch a security key), and may only give up.
    Notice,
}

/// One question, to show in a dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub kind: Kind,
    /// What the question is about: `user@host`, a key file, a fingerprint; for [`Kind::Code`] the server's own words.
    pub detail: String,
    /// The answer may be shown while typed: the server says so for what isn't secret.
    pub visible: bool,
    /// An answer to the same question was refused just before.
    pub again: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Answer {
    Text(String),
    /// The user closed the dialog: the connection is given up.
    Cancelled,
    /// There is nobody to ask (a connection made in the background).
    Nobody,
}

impl std::fmt::Debug for Answer {
    /// Without the text: it is a password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Text(_) => "Text",
            Self::Cancelled => "Cancelled",
            Self::Nobody => "Nobody",
        })
    }
}

/// Asks the user, and waits for the answer.
pub trait Ask: Send + Sync {
    /// `withdrawn` is cancelled once nobody waits for the answer any more: the question goes away.
    fn ask(&self, question: Question, withdrawn: &Cancel) -> Answer;

    /// Whether there is anybody to ask.
    fn attended(&self) -> bool {
        true
    }
}

/// Nobody to ask: a reconnection in the background doesn't put up dialogs.
#[derive(Debug, Clone, Copy)]
pub struct Nobody;

impl Ask for Nobody {
    fn ask(&self, _: Question, _: &Cancel) -> Answer {
        Answer::Nobody
    }

    fn attended(&self) -> bool {
        false
    }
}

/// Passes questions on, keeping how they were answered: whether a connection failed for want of an answer.
#[derive(Clone)]
pub(crate) struct Asked {
    ask: Arc<dyn Ask>,
    pub open: Arc<AtomicUsize>,
    pub answered: Arc<AtomicUsize>,
    pub cancelled: Arc<AtomicUsize>,
    pub nobody: Arc<AtomicUsize>,
}

impl Asked {
    pub fn new(ask: Arc<dyn Ask>) -> Self {
        Self { ask, open: Arc::default(), answered: Arc::default(), cancelled: Arc::default(), nobody: Arc::default() }
    }

    /// Waits for the user; not for an async thread.
    pub fn ask(&self, question: Question, withdrawn: &Cancel) -> Answer {
        self.open.fetch_add(1, Ordering::SeqCst);
        let answer = self.ask.ask(question, withdrawn);
        self.open.fetch_sub(1, Ordering::SeqCst);
        // Closed because it was withdrawn: the user gave nothing up.
        if withdrawn.is_cancelled() {
            return Answer::Cancelled;
        }
        let count = match answer {
            Answer::Text(_) => &self.answered,
            Answer::Cancelled => &self.cancelled,
            Answer::Nobody => &self.nobody,
        };
        count.fetch_add(1, Ordering::SeqCst);
        answer
    }

    pub fn attended(&self) -> bool {
        self.ask.attended()
    }

    /// The user is being asked right now: time spent on that isn't the host's.
    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst) > 0
    }

    pub fn was(count: &AtomicUsize) -> bool {
        count.load(Ordering::SeqCst) > 0
    }
}
