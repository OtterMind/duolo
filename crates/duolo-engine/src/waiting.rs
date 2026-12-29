//! The user's messages no agent has read yet, kept in a file ([`duolo_core::Paths::waiting_file`]) so that quitting
//! Duolo, or a crash, doesn't lose them. The process that runs the agents reads them back when it starts, held
//! ([`Outgoing::held`]): nothing goes to an agent before the user says so again.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread::JoinHandle;

use duolo_chat::{Attachment, Outgoing};
use duolo_core::{AgentKey, Image, Paths, PromptTransform, TaskId};
use serde::{Deserialize, Serialize};

use crate::Engine;

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    messages: Vec<Saved>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Saved {
    task: TaskId,
    agent: u32,
    /// In the user's own words. What an `@` reference stands for is not saved, only its token.
    text: String,
    /// As the prompt hooks changed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transform: Option<PromptTransform>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    images: Vec<Image>,
}

/// Writes the file on a thread of its own: the engine's lock is held where the messages are looked at.
#[derive(Debug)]
pub(crate) struct Keeper {
    saved: Vec<Saved>,
    write: mpsc::Sender<Vec<Saved>>,
    writer: JoinHandle<()>,
}

impl Keeper {
    fn new(path: PathBuf, saved: Vec<Saved>) -> Self {
        let (write, writes) = mpsc::channel::<Vec<Saved>>();
        let writer = std::thread::spawn(move || {
            while let Ok(mut messages) = writes.recv() {
                // Only how it is now matters.
                while let Ok(newer) = writes.try_recv() {
                    messages = newer;
                }
                if let Err(err) = duolo_core::store::save_private_json(&path, &File { messages }) {
                    eprintln!("waiting messages: {err:#}");
                    duolo_core::errors::failed("messages.save", &err);
                }
            }
        });
        Self { saved, write, writer }
    }

    fn save(&mut self, messages: Vec<Saved>) {
        if messages != self.saved {
            self.saved.clone_from(&messages);
            let _ = self.write.send(messages);
        }
    }
}

fn read(paths: &Paths) -> Vec<Saved> {
    let path = paths.waiting_file();
    match duolo_core::store::load_json::<File>(&path) {
        Ok(file) => file.messages,
        Err(err) => {
            eprintln!("waiting messages: {err:#}");
            duolo_core::errors::failed("messages.load", &err);
            Vec::new()
        }
    }
}

/// The images of the messages in the file: not to be deleted ([`crate::attachments::sweep`]).
pub(crate) fn images(paths: &Paths) -> HashSet<String> {
    read(paths).into_iter().flat_map(|m| m.images).map(|i| i.id).collect()
}

impl Engine {
    /// From now on this process keeps the messages waiting in it in the file, after taking in those an earlier one
    /// left there. Only for the one that runs the agents (it holds [`duolo_core::Paths::live_lock`]).
    pub fn keep_waiting_messages(&mut self) {
        if self.live.waiting.is_some() {
            return;
        }
        let path = self.paths.waiting_file();
        let left = read(&self.paths);
        if left.is_empty() && path.exists() && duolo_core::store::load_json::<File>(&path).is_err() {
            // Damaged: put aside rather than written over.
            let _ = std::fs::rename(&path, path.with_extension("json.damaged"));
        }
        self.live.waiting = Some(Keeper::new(path, left.clone()));
        for message in left {
            self.take_in(message);
        }
        self.changes.raise();
    }

    fn take_in(&mut self, saved: Saved) {
        // Another agent took the task over meanwhile, or the task is gone.
        let key = AgentKey { task: saved.task, agent: saved.agent };
        let there = self.state.task(key.task).is_some_and(|t| t.agent(key.agent).is_some());
        let Some(key) = there.then_some(key).or_else(|| self.writer_key(saved.task).ok()) else { return };
        let sent = saved.transform.as_ref().map_or(&saved.text, |t| &t.sent).clone();
        let images = saved.images.into_iter();
        let images = images.filter_map(|image| Some(Attachment { path: self.paths.image(&image)?, image })).collect();
        self.remember_transform(key, &saved.text, saved.transform);
        let delivery = Some(self.new_delivery());
        let message = Outgoing { images, delivery, held: true, ..Outgoing::from(sent.as_str()) };
        self.live.pending.entry(key).or_default().push(message);
    }

    /// Writes the waiting messages down when they changed.
    pub(crate) fn save_waiting_messages(&mut self) {
        if self.live.waiting.is_none() {
            return;
        }
        let messages = self.messages_to_keep();
        if let Some(keeper) = &mut self.live.waiting {
            keeper.save(messages);
        }
    }

    /// The process is about to end its agents: the file stays as it is now, whatever happens to them. The returned
    /// closure waits until it is written.
    pub(crate) fn close_waiting_messages(&mut self) -> impl FnOnce() + Send + 'static + use<> {
        let keeper = self.live.waiting.take();
        move || {
            if let Some(Keeper { write, writer, .. }) = keeper {
                drop(write);
                let _ = writer.join();
            }
        }
    }

    fn messages_to_keep(&self) -> Vec<Saved> {
        let mut keys: Vec<AgentKey> = self.chats.keys().chain(self.live.pending.keys()).copied().collect();
        keys.sort_by_key(|k| (k.task.0, k.agent));
        keys.dedup();
        let mut messages = Vec::new();
        for key in keys {
            for (waiting, transform) in self.unread_messages(key) {
                // Review findings can be handed back again from the review, and a start's prompt is given again; not
                // to an agent that goes on, which hasn't got it.
                if self.rides_or_starts(key, waiting.message.delivery) && !self.is_kept(key) {
                    continue;
                }
                messages.push(Saved {
                    task: key.task,
                    agent: key.agent,
                    text: waiting.message.text,
                    transform,
                    images: waiting.message.images.into_iter().map(|a| a.image).collect(),
                });
            }
        }
        messages
    }
}
