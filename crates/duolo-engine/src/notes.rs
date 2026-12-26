//! The user's own notes: ordinary text files in `~/DuoloProjects/DuoloNotes`, not part of any project, so closing a task
//! never commits or removes them. The folder is the only record; files put there by other apps show up as well.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The notes' folder under `~/DuoloProjects`, where projects are cloned too: a name no repository is likely to have.
pub const NOTES_FOLDER: &str = "DuoloNotes";

const MAX_NOTES: usize = 2000;
/// Read of each note for its title and first words.
const HEAD_BYTES: u64 = 4 * 1024;
/// Searched of each note.
const SEARCH_BYTES: u64 = 1024 * 1024;
const LINE_CHARS: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    /// From the notes' folder, with `/`.
    pub path: String,
    /// Its first line; empty for an empty note or one that isn't text.
    pub title: String,
    /// The next line, or the one a search found.
    pub excerpt: String,
    /// Milliseconds since 1970.
    pub modified: u64,
}

/// The notes' folder, made when it isn't there.
pub fn notes_dir() -> io::Result<PathBuf> {
    let dir = duolo_core::process::projects_dir().join(NOTES_FOLDER);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The notes in `dir`, the latest first; with `query`, those whose name or text has it, whatever its case.
pub fn list_notes(dir: &Path, query: &str) -> io::Result<Vec<Note>> {
    let query = query.trim().to_lowercase();
    let mut files = Vec::new();
    let mut folders = VecDeque::from([(dir.to_path_buf(), String::new())]);
    let mut first = true;
    while let Some((folder, prefix)) = folders.pop_front() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(err) if first => return Err(err),
            Err(_) => continue,
        };
        first = false;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            // Links aren't followed: they can go round in circles or lead to the whole disk.
            let Ok(kind) = entry.file_type() else { continue };
            if name.starts_with('.') || kind.is_symlink() {
                continue;
            }
            let path = format!("{prefix}{name}");
            if kind.is_dir() {
                folders.push_back((entry.path(), format!("{path}/")));
            } else if kind.is_file() {
                let modified = entry.metadata().and_then(|m| m.modified()).ok();
                let modified = modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
                files.push((modified as u64, path, entry.path()));
            }
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut notes = Vec::new();
    for (modified, path, file) in files {
        if notes.len() == MAX_NOTES {
            break;
        }
        let text = head(&file, if query.is_empty() { HEAD_BYTES } else { SEARCH_BYTES }).unwrap_or_default();
        let mut lines = text.lines().map(plain).filter(|l| !l.is_empty());
        let title = lines.next().unwrap_or_default();
        let mut excerpt = lines.next().unwrap_or_default();
        if !query.is_empty() {
            let found = text.lines().find(|l| l.to_lowercase().contains(&query));
            match found.map(plain) {
                Some(line) if line != title => excerpt = line,
                Some(_) => {}
                None if path.to_lowercase().contains(&query) => {}
                None => continue,
            }
        }
        notes.push(Note { path, title, excerpt, modified });
    }
    Ok(notes)
}

/// The beginning of a text file; `None` when it isn't text.
fn head(path: &Path, limit: u64) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(limit).read_to_end(&mut bytes).ok()?;
    if crate::text_file::is_binary(&bytes[..bytes.len().min(8192)]) {
        return None;
    }
    // Cut in the middle of a character, it would no longer read as UTF-8.
    if let Err(err) = std::str::from_utf8(&bytes) {
        if err.error_len().is_none() {
            bytes.truncate(err.valid_up_to());
        }
    }
    Some(crate::text_file::decode(&bytes))
}

/// A line without the marks Markdown starts it with, cut to what a list shows.
fn plain(line: &str) -> String {
    let line = line.trim();
    let line = line.trim_start_matches(['#', '>', '-', '*', '+', '=']).trim_start();
    line.chars().take(LINE_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn notes_are_listed_latest_first_and_searched_by_name_and_text() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8], age: u64| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        };
        write("shop.md", b"# Shopping\n\n- Milk\n- Green tea\n", 30);
        write("work/plan.txt", b"Plan\nShip it", 10);
        write("empty.md", b"", 20);
        write("photo.png", b"\x89PNG\x00", 40);
        write(".hidden", b"no", 0);
        let list = |query: &str| -> Vec<(String, String, String)> {
            let notes = list_notes(dir.path(), query).unwrap();
            notes.into_iter().map(|n| (n.path, n.title, n.excerpt)).collect()
        };
        let row = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        let shop = row("shop.md", "Shopping", "Milk");
        assert_eq!(
            list(""),
            [row("work/plan.txt", "Plan", "Ship it"), row("empty.md", "", ""), shop.clone(), row("photo.png", "", "")]
        );
        assert_eq!(list("GREEN"), [row("shop.md", "Shopping", "Green tea")]);
        assert_eq!(list("shopping"), [shop]);
        assert_eq!(list("work/"), [row("work/plan.txt", "Plan", "Ship it")]);
        assert_eq!(list("nothing"), []);
    }

    #[test]
    fn a_long_note_is_cut_between_characters() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("long.md"), "樱".repeat(HEAD_BYTES as usize)).unwrap();
        assert_eq!(list_notes(dir.path(), "").unwrap()[0].title, "樱".repeat(LINE_CHARS));
    }
}
