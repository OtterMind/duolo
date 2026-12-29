//! On-demand discovery in the folder the agent will resume in. Only the selected session gets a conversation
//! excerpt, so browsing a long history never loads all the transcripts or publishes them to task events.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use duolo_core::{paths::same_folder, text::truncate_chars, UserError};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use super::{first_lines, is_session_id, modified, recent_sessions, short, sorted_dirs, Entry, Format, TAIL_BYTES};
use crate::manifest::HistoryFormat;

#[derive(Debug, Clone)]
pub struct HistoricalSession {
    pub id: String,
    pub title: String,
    /// Unix seconds.
    pub updated: u64,
    /// When it started (Unix seconds); its last change when that isn't known.
    pub created: u64,
    /// The user never said anything in it: there is nothing to resume. Only set when its whole beginning was read;
    /// a session listed by an index or a command without a title is not known to be empty.
    pub empty: bool,
    /// The file it is kept in, when it is one.
    pub log: Option<PathBuf>,
    pub messages: Vec<Entry>,
}

impl HistoricalSession {
    pub(super) fn new(id: &str, title: Option<&str>, updated: u64) -> Self {
        let title = title.filter(|s| !s.trim().is_empty()).map(short).unwrap_or_else(|| id.to_owned());
        Self { id: id.into(), title, updated, created: updated, empty: false, log: None, messages: Vec::new() }
    }

    /// The session kept in the file `path`: its times are the file's.
    fn in_file(id: &str, title: Option<&str>, path: &Path) -> Self {
        let mut row = Self::new(id, title, timestamp(path));
        row.created = fs::metadata(path)
            .and_then(|m| m.created())
            .ok()
            .and_then(|c| c.duration_since(UNIX_EPOCH).ok())
            .map_or(row.updated, |d| d.as_secs().min(row.updated));
        row.log = Some(path.to_path_buf());
        row
    }
}

fn timestamp(path: &Path) -> u64 {
    modified(path).and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

fn head(path: &Path) -> impl Iterator<Item = Value> {
    first_lines(path).filter_map(|s| serde_json::from_str(&s).ok())
}

fn excerpt(path: &Path, parse: impl Fn(&Value) -> Vec<Entry>) -> Vec<Entry> {
    let Ok(mut file) = File::open(path) else { return Vec::new() };
    let mut bytes = Vec::new();
    let read = file
        .metadata()
        .and_then(|m| file.seek(SeekFrom::Start(m.len().saturating_sub(TAIL_BYTES))))
        .and_then(|_| file.take(TAIL_BYTES).read_to_end(&mut bytes));
    if read.is_err() {
        return Vec::new();
    }
    let mut entries: Vec<_> = String::from_utf8_lossy(&bytes)
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .flat_map(|line| parse(&line).into_iter().rev())
        .filter_map(|entry| match entry {
            Entry::User(text) => Some(Entry::User(truncate_chars(&text, 4096))),
            Entry::Agent(text) => Some(Entry::Agent(truncate_chars(&text, 4096))),
            Entry::Tool { .. } => None,
        })
        .take(20)
        .collect();
    entries.reverse();
    entries
}

pub(crate) fn file_history(
    format: &dyn Format,
    data: &Path,
    cwd: &Path,
    wanted: Option<&str>,
) -> Vec<HistoricalSession> {
    scan_file_history(format, data, cwd, wanted, true)
}

pub(crate) fn has_file_session(format: &dyn Format, data: &Path, cwd: &Path, id: &str) -> bool {
    !scan_file_history(format, data, cwd, Some(id), false).is_empty()
}

fn scan_file_history(
    format: &dyn Format,
    data: &Path,
    cwd: &Path,
    wanted: Option<&str>,
    with_excerpt: bool,
) -> Vec<HistoricalSession> {
    let titles = if with_excerpt || wanted.is_none() { format.history_titles(data) } else { Default::default() };
    let real = duolo_core::paths::real(cwd).filter(|p| p != cwd);
    [Some(cwd), real.as_deref()]
        .into_iter()
        .flatten()
        .flat_map(|folder| {
            format
                .history_files(data, folder, wanted)
                .into_iter()
                .filter_map(|path| file_row(format, &path, folder, &titles, wanted, with_excerpt))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// [`file_history`] for several folders, reading the agent's records once: `(index in folders, session)`.
pub(crate) fn file_history_many(
    format: &dyn Format,
    data: &Path,
    folders: &[PathBuf],
) -> Vec<(usize, HistoricalSession)> {
    let titles = format.history_titles(data);
    // Each folder as given and as it really is (a link), like `scan_file_history`.
    let mut names: Vec<(usize, PathBuf)> = Vec::new();
    for (index, folder) in folders.iter().enumerate() {
        names.push((index, folder.clone()));
        if let Some(real) = duolo_core::paths::real(folder).filter(|p| p != folder) {
            names.push((index, real));
        }
    }
    let paths: Vec<&Path> = names.iter().map(|(_, p)| p.as_path()).collect();
    let mut seen = HashSet::new();
    format
        .history_files_many(data, &paths)
        .into_iter()
        .filter(|(_, path)| seen.insert(path.clone()))
        .filter_map(|(name, path)| {
            let (index, folder) = &names[name];
            Some((*index, file_row(format, &path, folder, &titles, None, false)?))
        })
        .collect()
}

/// The session in the file `path`, working in `folder`; None when it isn't one or works elsewhere.
fn file_row(
    format: &dyn Format,
    path: &Path,
    folder: &Path,
    titles: &HashMap<String, String>,
    wanted: Option<&str>,
    with_excerpt: bool,
) -> Option<HistoricalSession> {
    // Reading the file is remembered until it changes: the next listing only reads what changed.
    let (id, said) = super::memo("history-row", path, folder, || file_head(format, path, folder))?;
    if wanted.is_some_and(|w| w != id) {
        return None;
    }
    let title = titles.get(&id).or(said.as_ref());
    let mut row = HistoricalSession::in_file(&id, title.map(String::as_str), path);
    // Formats without readable messages can't tell an empty session from another.
    row.empty = format.has_entries() && said.is_none() && title.is_none();
    if with_excerpt && wanted.is_some() && format.has_entries() {
        row.messages = excerpt(path, |line| format.parse(line));
    }
    Some(row)
}

/// The id and the first thing the user said in the file `path`, when it is a session working in `folder`.
fn file_head(format: &dyn Format, path: &Path, folder: &Path) -> Option<(String, Option<String>)> {
    let id = format.session_id(path)?;
    if !is_session_id(&id) || !path.is_file() {
        return None;
    }
    let mut said = None;
    if format.has_entries() {
        let mut readable = false;
        // Folder names with escaped punctuation can collide. Check the recorded path too when available.
        for record in head(path) {
            readable = true;
            if record["cwd"].as_str().is_some_and(|p| !same_folder(Path::new(p), folder)) {
                return None;
            }
            said = format.parse(&record).into_iter().find_map(|e| match e {
                Entry::User(text) => Some(text),
                _ => None,
            });
            if said.is_some() {
                break;
            }
        }
        if !readable {
            return None;
        }
    }
    Some((id, said))
}

/// Every session in the agent's records with the folder it works in, newest first: the `limit` newest of those
/// whose folder `keep` takes, and whether there were more. None when its records don't say the folder.
pub(crate) fn file_history_all(
    format: &dyn Format,
    data: &Path,
    keep: &dyn Fn(&Path) -> bool,
    limit: usize,
) -> Option<(Vec<(PathBuf, HistoricalSession)>, bool)> {
    let mut files: Vec<_> = format
        .history_files_all(data)?
        .into_iter()
        .filter(|(cwd, _)| keep(cwd))
        .filter_map(|(cwd, path)| Some((modified(&path)?, cwd, path)))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
    let more = files.len() > limit;
    let titles = format.history_titles(data);
    let rows = files
        .into_iter()
        .take(limit)
        .filter_map(|(_, cwd, path)| {
            let row = file_row(format, &path, &cwd, &titles, None, false)?;
            Some((cwd, row))
        })
        .collect();
    Some((rows, more))
}

/// These formats provide an index for import but aren't used by the live terminal watcher.
pub(crate) fn indexed_history(
    format: HistoryFormat,
    data: &Path,
    cwd: &Path,
    wanted: Option<&str>,
) -> anyhow::Result<Vec<HistoricalSession>> {
    match format {
        HistoryFormat::CodeBuddy => Ok(codebuddy(data, cwd, wanted)),
        HistoryFormat::Gemini => Ok(gemini(data, cwd, wanted)),
        HistoryFormat::Hermes | HistoryFormat::Antigravity => {
            let rows = database(format, data, &|dir| same_folder(dir, cwd).then_some(0));
            Ok(rows.map_err(|_| UserError::HistoryUnavailable)?.into_iter().map(|(_, row)| row).collect())
        }
    }
}

/// Every session in the index with the folder it works in, newest first: the `limit` newest of those whose folder
/// `keep` takes, and whether there were more.
pub(crate) fn indexed_history_all(
    format: HistoryFormat,
    data: &Path,
    keep: &dyn Fn(&Path) -> bool,
    limit: usize,
) -> anyhow::Result<(Vec<(PathBuf, HistoricalSession)>, bool)> {
    let seen = std::cell::RefCell::new(Vec::<PathBuf>::new());
    let here = |dir: &Path| {
        if !keep(dir) {
            return None;
        }
        let mut seen = seen.borrow_mut();
        Some(seen.iter().position(|d| d == dir).unwrap_or_else(|| {
            seen.push(dir.to_path_buf());
            seen.len() - 1
        }))
    };
    let mut rows = indexed_rows(format, data, &here)?;
    rows.sort_by_key(|(_, session)| std::cmp::Reverse(session.updated));
    let more = rows.len() > limit;
    let folders = seen.into_inner();
    Ok((rows.into_iter().take(limit).map(|(i, row)| (folders[i].clone(), row)).collect(), more))
}

fn indexed_rows(format: HistoryFormat, data: &Path, here: FolderOf) -> anyhow::Result<Vec<(usize, HistoricalSession)>> {
    match format {
        HistoryFormat::CodeBuddy => {
            Ok(codebuddy_files(data, None).filter_map(|p| indexed_file(&p, Some(here), None, false)).collect())
        }
        HistoryFormat::Gemini => Ok(gemini_dirs(data)
            .into_iter()
            .filter_map(|(root, dir)| Some((here(&root)?, dir)))
            .flat_map(|(index, dir)| {
                let rows = recent_sessions(&dir.join("chats"), UNIX_EPOCH).into_iter();
                rows.filter_map(move |path| Some((index, indexed_file(&path, None, None, true)?.1)))
            })
            .collect()),
        HistoryFormat::Hermes | HistoryFormat::Antigravity => {
            database(format, data, here).map_err(|_| UserError::HistoryUnavailable.into())
        }
    }
}

/// Skip replaying unusually large Gemini logs rather than risking memory spikes or corrupting a tail replay.
const MAX_GEMINI_REPLAY_BYTES: u64 = 32 * 1024 * 1024;

fn message_for_role(role: &str, content: &Value) -> Vec<Entry> {
    let text = match content.as_str() {
        Some(text) => text.to_owned(),
        None => content
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    };
    if text.trim().is_empty() {
        return Vec::new();
    }
    match role {
        "user" => super::user_text(&text).into_iter().collect(),
        "assistant" | "gemini" => vec![Entry::Agent(text)],
        _ => Vec::new(),
    }
}

fn message(record: &Value) -> Vec<Entry> {
    let Some(role) = record["role"].as_str().or_else(|| record["type"].as_str()) else {
        return Vec::new();
    };
    message_for_role(role, &record["content"])
}

/// A message of the user's or the agent's, whatever is in it, other than the context Gemini CLI writes as the user's.
fn says_something(record: &Value) -> bool {
    let role = record["role"].as_str().or_else(|| record["type"].as_str());
    let content = &record["content"];
    let text = content.as_str().or_else(|| content.pointer("/0/text").and_then(Value::as_str));
    matches!(role, Some("user" | "assistant" | "gemini"))
        && !text.is_some_and(|text| text.trim_start().starts_with("<session_context>"))
}

fn truncate_entry(entry: Entry) -> Option<Entry> {
    match entry {
        Entry::User(text) => Some(Entry::User(truncate_chars(&text, 4096))),
        Entry::Agent(text) => Some(Entry::Agent(truncate_chars(&text, 4096))),
        Entry::Tool { .. } => None,
    }
}

/// Replay Gemini CLI's append-only JSONL log so duplicate message id updates, `$patch` edits/removals/reorders
/// and `$rewindTo` rollbacks produce the surviving last 20 messages. Returns empty if reconstruction is unreliable.
fn gemini_excerpt(path: &Path) -> Vec<Entry> {
    let Ok(file) = File::open(path) else { return Vec::new() };
    if !file.metadata().is_ok_and(|m| m.len() <= MAX_GEMINI_REPLAY_BYTES) {
        return Vec::new();
    }
    type Slot = (Option<String>, String, Option<Entry>);
    fn apply_patch(messages: &mut [Slot], patch: &serde_json::Map<String, Value>) {
        let Some(id) = patch.get("id").and_then(Value::as_str) else { return };
        let Some(content) = patch.get("content") else { return };
        if let Some((_, role, entry)) = messages.iter_mut().find(|(mid, _, _)| mid.as_deref() == Some(id)) {
            *entry = message_for_role(role, content).into_iter().next();
        }
    }

    let mut messages: Vec<Slot> = Vec::new();
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { return Vec::new() };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(&line) else { continue };
        if let Some(rewind_id) = record.get("$rewindTo").and_then(Value::as_str) {
            if let Some(idx) = messages.iter().position(|(id, _, _)| id.as_deref() == Some(rewind_id)) {
                messages.truncate(idx);
            } else {
                messages.clear();
            }
        } else if let Some(patch) = record.get("$patch").and_then(Value::as_object) {
            apply_patch(&mut messages, patch);
            if let Some(updates) = patch.get("updates").and_then(Value::as_array) {
                for update in updates.iter().filter_map(Value::as_object) {
                    apply_patch(&mut messages, update);
                }
            }
            if let Some(remove_ids) = patch.get("removeIds").and_then(Value::as_array) {
                let removed: std::collections::HashSet<&str> = remove_ids.iter().filter_map(Value::as_str).collect();
                messages.retain(|(id, _, _)| id.as_deref().is_none_or(|id| !removed.contains(id)));
            }
            if let Some(order_ids) = patch.get("orderIds").and_then(Value::as_array) {
                let order: Vec<&str> = order_ids.iter().filter_map(Value::as_str).collect();
                let order_set: std::collections::HashSet<&str> = order.iter().copied().collect();
                let mut moved: std::collections::HashMap<String, Slot> = std::collections::HashMap::new();
                let mut prefix = Vec::with_capacity(messages.len());
                for slot in messages.drain(..) {
                    if let Some(id) = slot.0.as_deref().filter(|id| order_set.contains(id)) {
                        moved.insert(id.to_owned(), slot);
                    } else {
                        prefix.push(slot);
                    }
                }
                messages = prefix;
                for id in order {
                    if let Some(slot) = moved.remove(id) {
                        messages.push(slot);
                    }
                }
            }
        } else if record.get("$set").is_some() {
            continue;
        } else if record.as_object().is_some_and(|obj| obj.keys().any(|k| k.starts_with('$'))) {
            // An unfamiliar control record could invalidate prior messages; omit rather than hand off stale text.
            return Vec::new();
        } else if record.get("sessionId").is_some() && record.get("type").is_none() && record.get("role").is_none() {
            continue;
        } else {
            let role = record["role"].as_str().or_else(|| record["type"].as_str()).unwrap_or_default().to_owned();
            let entry = message_for_role(&role, &record["content"]).into_iter().next();
            if let Some(id) = record.get("id").and_then(Value::as_str) {
                if let Some(existing) = messages.iter_mut().find(|(mid, _, _)| mid.as_deref() == Some(id)) {
                    existing.1 = role;
                    existing.2 = entry;
                } else {
                    messages.push((Some(id.to_owned()), role, entry));
                }
            } else if entry.is_some() {
                messages.push((None, role, entry));
            }
        }
    }
    let mut surviving: Vec<Entry> = messages.into_iter().filter_map(|(_, _, e)| e.and_then(truncate_entry)).collect();
    if surviving.len() > 20 {
        surviving.drain(..surviving.len() - 20);
    }
    surviving
}

/// Which folder a recorded `cwd` is: its index, None when it is none of them.
type FolderOf<'a> = &'a dyn Fn(&Path) -> Option<usize>;

/// The session in `path` and the folder (`here`) it works in; without `here`, the folder isn't checked (index 0).
fn indexed_file(
    path: &Path,
    here: Option<FolderOf>,
    wanted: Option<&str>,
    gemini_log: bool,
) -> Option<(usize, HistoricalSession)> {
    let mut records = head(path);
    let first = records.next()?;
    let id = first["sessionId"].as_str()?.to_owned();
    if !is_session_id(&id) || wanted.is_some_and(|w| w != id) || first["kind"].as_str().is_some_and(|k| k != "main") {
        return None;
    }
    let mut matched = here.is_none().then_some(0);
    let (mut title, mut said) = (None, false);
    for record in std::iter::once(first).chain(records) {
        if let (Some(here), Some(p)) = (here, record["cwd"].as_str()) {
            let index = here(Path::new(p))?;
            if matched.is_some_and(|m| m != index) {
                return None;
            }
            matched = Some(index);
        }
        if let Some(Entry::User(text)) = message(&record).into_iter().next() {
            title = Some(text);
            break;
        }
        said |= says_something(&record);
    }
    let index = matched?;
    let mut row = HistoricalSession::in_file(&id, title.as_deref(), path);
    // Gemini CLI writes the file, with its own context in it, before the user says anything. A message that makes no
    // title (pasted markup, a picture) is one all the same.
    row.empty = title.is_none() && !said && fs::metadata(path).is_ok_and(|m| m.len() <= super::HEAD_BYTES);
    if wanted.is_some() {
        row.messages = if gemini_log { gemini_excerpt(path) } else { excerpt(path, message) };
    }
    Some((index, row))
}

fn codebuddy_files(data: &Path, wanted: Option<&str>) -> impl Iterator<Item = PathBuf> {
    let wanted = wanted.map(str::to_owned);
    sorted_dirs(&data.join("projects"))
        .into_iter()
        .flat_map(|dir| recent_sessions(&dir, UNIX_EPOCH))
        .filter(move |p| wanted.as_deref().is_none_or(|id| p.file_stem().is_some_and(|s| s == id)))
}

fn codebuddy(data: &Path, cwd: &Path, wanted: Option<&str>) -> Vec<HistoricalSession> {
    let here = |dir: &Path| same_folder(dir, cwd).then_some(0);
    codebuddy_files(data, wanted).filter_map(|path| Some(indexed_file(&path, Some(&here), wanted, false)?.1)).collect()
}

/// Gemini's per-project folders with the project folder each names (`.project_root`).
fn gemini_dirs(data: &Path) -> Vec<(PathBuf, PathBuf)> {
    sorted_dirs(&data.join(".gemini/tmp"))
        .into_iter()
        .filter_map(|dir| Some((PathBuf::from(fs::read_to_string(dir.join(".project_root")).ok()?.trim()), dir)))
        .collect()
}

fn gemini(data: &Path, cwd: &Path, wanted: Option<&str>) -> Vec<HistoricalSession> {
    gemini_dirs(data)
        .into_iter()
        .filter(|(root, _)| same_folder(root, cwd))
        .flat_map(|(_, dir)| recent_sessions(&dir.join("chats"), UNIX_EPOCH))
        .filter_map(|path| Some(indexed_file(&path, None, wanted, true)?.1))
        .collect()
}

fn database(format: HistoryFormat, data: &Path, here: FolderOf) -> rusqlite::Result<Vec<(usize, HistoricalSession)>> {
    let hermes = matches!(format, HistoryFormat::Hermes);
    let (path, query) =
        if hermes {
            (
                data.join("state.db"),
                "SELECT id, title, CAST(COALESCE(last_activity_at, started_at) AS INTEGER), cwd
          FROM sessions WHERE source IN ('local','cli','acp') AND parent_session_id IS NULL AND cwd IS NOT NULL",
            )
        } else {
            (data.join("antigravity-cli/conversation_summaries.db"),
         "SELECT conversation_id, COALESCE(NULLIF(title,''),preview), unixepoch(last_modified_time), workspace_uris
          FROM conversation_summaries WHERE nesting_depth=0 AND workspace_uris IS NOT NULL")
        };
    if !path.exists() {
        return Ok(Vec::new());
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = db.prepare(query)?;
    let mut rows = stmt.query([])?;
    let mut sessions = Vec::new();
    while let Some(row) = rows.next()? {
        let Some(dir) = row.get::<_, Option<String>>(3)? else { continue };
        let index = if hermes {
            here(Path::new(&dir))
        } else {
            let uris = serde_json::from_str::<Vec<String>>(&dir).unwrap_or_default();
            let folder = (uris.len() == 1).then(|| url::Url::parse(&uris[0]).ok()?.to_file_path().ok()).flatten();
            folder.and_then(|path| here(&path))
        };
        if let Some(index) = index {
            let Some(id) = row.get::<_, Option<String>>(0)? else { continue };
            let title: Option<String> = row.get(1)?;
            let updated = row.get::<_, u64>(2).unwrap_or_default();
            sessions.push((index, HistoricalSession::new(&id, title.as_deref(), updated)));
        }
    }
    Ok(sessions)
}

/// Every session kept in an OpenCode-style database (`session` table): with the folder it works in, newest first.
/// Sessions an agent started for itself (with a parent) and archived ones are left out.
pub(crate) fn session_database_all(path: &Path) -> anyhow::Result<Vec<(PathBuf, HistoricalSession)>> {
    session_database_rows(path, None)
}

/// Session `id` in an OpenCode-style database, with its latest turns; None when it isn't there (or is a child or
/// archived session). Looked up by its id, so a session older than what its command lists can still be resumed.
pub(crate) fn session_database_one(path: &Path, id: &str) -> anyhow::Result<Option<(PathBuf, HistoricalSession)>> {
    let Some(mut found) = session_database_rows(path, Some(id))?.pop() else { return Ok(None) };
    found.1.messages = database_excerpt(path, id);
    Ok(Some(found))
}

fn open_read_only(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
}

fn session_database_rows(path: &Path, wanted: Option<&str>) -> anyhow::Result<Vec<(PathBuf, HistoricalSession)>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let read = || -> rusqlite::Result<Vec<(PathBuf, HistoricalSession)>> {
        let db = open_read_only(path)?;
        let columns: Vec<String> = db
            .prepare("SELECT name FROM pragma_table_info('session')")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let archived = if columns.iter().any(|c| c == "time_archived") { " AND time_archived IS NULL" } else { "" };
        let one = if wanted.is_some() { " AND id = ?1" } else { "" };
        let query = format!(
            "SELECT id, title, directory, time_created, time_updated FROM session WHERE parent_id IS NULL{archived}{one} \
             ORDER BY time_updated DESC"
        );
        let mut stmt = db.prepare(&query)?;
        let to_row = |row: &rusqlite::Row| {
            let (id, title, dir): (String, Option<String>, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
            let (created, updated): (Option<i64>, Option<i64>) = (row.get(3)?, row.get(4)?);
            let secs = |ms: Option<i64>| ms.map_or(0, |ms| (ms.max(0) / 1000) as u64);
            let mut session = HistoricalSession::new(&id, title.as_deref(), secs(updated));
            if secs(created) > 0 {
                session.created = secs(created);
            }
            Ok((PathBuf::from(dir), session))
        };
        let rows: Vec<_> = match wanted {
            Some(id) => stmt.query_map([id], to_row)?.filter_map(Result::ok).collect(),
            None => stmt.query_map([], to_row)?.filter_map(Result::ok).collect(),
        };
        Ok(rows.into_iter().filter(|(dir, row)| !dir.as_os_str().is_empty() && is_session_id(&row.id)).collect())
    };
    read().map_err(|_| UserError::HistoryUnavailable.into())
}

/// The latest turns of session `id` (at most 20, oldest first) from the `message` and `part` tables; empty when
/// the database keeps them some other way.
fn database_excerpt(path: &Path, id: &str) -> Vec<Entry> {
    let read = || -> rusqlite::Result<Vec<Entry>> {
        let db = open_read_only(path)?;
        let mut stmt = db.prepare(
            "SELECT m.id, m.data, p.data FROM message m JOIN part p ON p.message_id = m.id WHERE m.session_id = ?1 \
             ORDER BY m.time_created DESC, m.id DESC, p.id ASC LIMIT 400",
        )?;
        let parts = stmt.query_map([id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
        })?;
        // One turn per message, its text parts joined; read newest first.
        let mut turns: Vec<(String, bool, String)> = Vec::new();
        for (key, message, part) in parts.filter_map(Result::ok) {
            let (Ok(message), Ok(part)) =
                (serde_json::from_str::<Value>(&message), serde_json::from_str::<Value>(&part))
            else {
                continue;
            };
            let Some(text) = part["text"].as_str().filter(|_| part["type"] == "text" && part["synthetic"] != true)
            else {
                continue;
            };
            let user = message["role"] == "user";
            match turns.last_mut() {
                Some((last, _, said)) if *last == key => {
                    said.push('\n');
                    said.push_str(text);
                }
                _ => turns.push((key, user, text.to_owned())),
            }
        }
        let latest = turns.into_iter().filter(|(_, _, text)| !text.trim().is_empty()).take(20);
        let mut entries: Vec<Entry> =
            latest.map(|(_, user, text)| if user { Entry::User(text) } else { Entry::Agent(text) }).collect();
        entries.reverse();
        Ok(entries)
    };
    read().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Home, Registry};
    use duolo_core::AgentKind;
    use serde_json::json;

    fn write(path: &Path, text: impl AsRef<[u8]>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn old_interactive_sessions_only_and_recent_messages_only_on_import() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("project");
        let data = dir.path().join(".codex");
        for (year, id, folder, source) in [
            (2019, "old", cwd.clone(), json!("cli")),
            (2022, "other", dir.path().join("other"), json!("cli")),
            (2023, "quick", cwd.clone(), json!("exec")),
            (2024, "child", cwd.clone(), json!({"subagent":{}})),
            (2025, "--flag", cwd.clone(), json!("cli")),
        ] {
            let meta = json!({"type":"session_meta","payload":{"id":id,"cwd":folder,"source":source}});
            let mut text = format!("{meta}\n");
            for i in 0..25 {
                let line = json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":i.to_string()}]}});
                text.push_str(&format!("{line}\n"));
            }
            write(&data.join(format!("sessions/{year}/01/02/rollout-time-{id}.jsonl")), text);
        }
        write(&data.join("session_index.jsonl"), "{\"id\":\"old\",\"thread_name\":\"Billing\"}\ninvalid\n");
        let registry = Registry::builtin();
        let plugin = registry.get(&AgentKind("codex".into())).unwrap();
        let home = Home::At(dir.path().into());
        let overridden = plugin.clone().with(&duolo_core::AgentOverride {
            resume_session_args: Some(vec!["--last".into()]),
            ..Default::default()
        });
        assert!(!overridden.supports_history());
        let rows = plugin.history(&cwd, &home, vec![], None).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Billing");
        assert!(rows[0].messages.is_empty());
        assert!(plugin.history(&cwd, &home, vec![], Some("other")).unwrap().is_empty());
        let selected = plugin.history(&cwd, &home, vec![], Some("old")).unwrap();
        assert_eq!(selected[0].messages.len(), 20);
        assert_eq!(selected[0].messages[0], Entry::User("5".into()));
        assert_eq!(selected[0].messages[19], Entry::User("24".into()));
    }

    #[test]
    fn every_folder_is_listed_with_the_folder_each_session_works_in() {
        let dir = tempfile::tempdir().unwrap();
        let (shop, api, other) = (dir.path().join("shop"), dir.path().join("shop/api"), dir.path().join("other"));
        let home = Home::At(dir.path().into());
        let registry = Registry::builtin();
        let codex = registry.get(&AgentKind("codex".into())).unwrap();
        for (day, id, folder) in [(1, "s-1", &shop), (2, "a-1", &api), (3, "o-1", &other)] {
            let meta = json!({"type":"session_meta","payload":{"id":id,"cwd":folder,"source":"cli"}});
            write(
                &dir.path().join(format!(".codex/sessions/2024/01/0{day}/rollout-t-{id}.jsonl")),
                format!("{meta}\n"),
            );
        }
        let copilot = registry.get(&AgentKind("copilot".into())).unwrap();
        let start = json!({"type":"session.start","data":{"context":{"cwd":api}}});
        let said = json!({"type":"user.message","data":{"content":"Fix api"}});
        write(&dir.path().join(".copilot/session-state/c-1/events.jsonl"), format!("{start}\n{said}\n"));

        let every = |_: &Path| true;
        // These agents record the folder: the projects' folders are never walked for them.
        let unwalked = || -> Vec<PathBuf> { panic!("folders walked") };
        let ids = |(rows, _): (Vec<(PathBuf, HistoricalSession)>, bool)| {
            let mut ids = rows.into_iter().map(|(dir, r)| (dir, r.id)).collect::<Vec<_>>();
            ids.sort();
            ids
        };
        // Every folder, whatever folders are known; then only those `keep` takes, and the newest `limit`.
        let all = ids(codex.history_everywhere(&unwalked, &every, 10, &home, vec![]).unwrap());
        assert_eq!(all, [(other.clone(), "o-1".into()), (shop.clone(), "s-1".into()), (api.clone(), "a-1".into())]);
        let in_shop = |dir: &Path| duolo_core::paths::is_within(dir, &shop);
        let found = ids(codex.history_everywhere(&unwalked, &in_shop, 10, &home, vec![]).unwrap());
        assert_eq!(found, [(shop.clone(), "s-1".into()), (api.clone(), "a-1".into())]);
        let (one, more) = codex.history_everywhere(&unwalked, &every, 1, &home, vec![]).unwrap();
        assert!(one.len() == 1 && more);
        let (found, _) = copilot.history_everywhere(&unwalked, &every, 10, &home, vec![]).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((&found[0].0, found[0].1.title.as_str(), found[0].1.empty), (&api, "Fix api", false));
        assert!(found[0].1.log.as_ref().is_some_and(|log| log.ends_with("c-1/events.jsonl")));
    }

    #[test]
    fn file_adapters_respect_the_session_directory() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = Path::new("/work/shop");
        let home = Home::At(dir.path().into());
        let fixtures = [
            (
                "claude",
                ".claude/projects/-work-shop/s.jsonl",
                r#"{"cwd":"/work/shop","type":"user","message":{"content":"Change tax"}}"#,
            ),
            (
                "qwen",
                ".qwen/projects/-work-shop/chats/s.jsonl",
                r#"{"type":"user","message":{"parts":[{"text":"Change tax"}]}}"#,
            ),
            (
                "copilot",
                ".copilot/session-state/s/events.jsonl",
                r#"{"type":"session.start","data":{"context":{"cwd":"/work/shop"}}}"#,
            ),
            ("pi", ".pi/agent/sessions/--work-shop--/t_s.jsonl", r#"{"type":"session","cwd":"/work/shop","id":"s"}"#),
            ("dsh", ".dsh/sessions/--work-shop--/s/session.v4.jsonl.zstd", "compressed"),
            (
                "grok",
                ".grok/sessions/%2Fwork%2Fshop/s/chat_history.jsonl",
                r#"{"type":"user","content":"<user_query>Change tax</user_query>"}"#,
            ),
            (
                "codebuddy",
                ".codebuddy/projects/shop/s.jsonl",
                r#"{"sessionId":"s","cwd":"/work/shop","role":"user","content":[{"text":"Change tax"}]}"#,
            ),
            (
                "gemini",
                ".gemini/tmp/shop/chats/session-s.jsonl",
                r#"{"sessionId":"s","kind":"main"}
{"type":"user","content":[{"text":"Change tax"}]}"#,
            ),
        ];
        write(&dir.path().join(".gemini/tmp/shop/.project_root"), "/work/shop");
        write(
            &dir.path().join(".claude/projects/-work-shop/collision.jsonl"),
            r#"{"cwd":"/work-shop","type":"user","message":{"content":"Other"}}"#,
        );
        let registry = Registry::builtin();
        for (kind, file, content) in fixtures {
            write(&dir.path().join(file), content);
            let plugin = registry.get(&AgentKind(kind.into())).unwrap();
            let rows = plugin.history(cwd, &home, vec![], None).unwrap();
            assert_eq!(rows.len(), 1, "{kind}");
            assert_eq!(rows[0].id, "s");
            assert_eq!(plugin.history(cwd, &home, vec![], Some("s")).unwrap().len(), 1);
            assert!(plugin.history(Path::new("/other"), &home, vec![], None).unwrap().is_empty(), "{kind}");
        }
    }

    #[test]
    fn a_gemini_session_nobody_said_anything_in_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::At(dir.path().into());
        let context = r#"{"sessionId":"s","kind":"main"}
{"type":"user","content":[{"text":"<session_context>\nThis is the Gemini CLI.\n</session_context>"}]}
"#;
        write(&dir.path().join(".gemini/tmp/shop/.project_root"), "/work/shop");
        write(&dir.path().join(".gemini/tmp/shop/chats/session-a.jsonl"), context);
        let said = context.replace(r#""s""#, r#""t""#) + r#"{"type":"user","content":[{"text":"Change tax"}]}"#;
        write(&dir.path().join(".gemini/tmp/shop/chats/session-b.jsonl"), &said);
        // No title can be made of it, but it was said.
        let pasted =
            context.replace(r#""s""#, r#""u""#) + r#"{"type":"user","content":[{"text":"<div>a</div> why?"}]}"#;
        write(&dir.path().join(".gemini/tmp/shop/chats/session-c.jsonl"), &pasted);
        let gemini = Registry::builtin().get(&AgentKind("gemini".into())).unwrap().clone();
        let mut rows = gemini.history(Path::new("/work/shop"), &home, vec![], None).unwrap();
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        let found: Vec<_> = rows.iter().map(|r| (r.id.as_str(), r.title.as_str(), r.empty)).collect();
        assert_eq!(found, [("s", "s", true), ("t", "Change tax", false), ("u", "u", false)]);
    }

    #[test]
    fn opencode_database_lists_every_folder_without_child_or_archived_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("opencode.db");
        assert!(session_database_all(&file).unwrap().is_empty());
        let db = Connection::open(&file).unwrap();
        db.execute_batch(
            "CREATE TABLE session(id TEXT, parent_id TEXT, directory TEXT, title TEXT, time_created INTEGER,
               time_updated INTEGER, time_archived INTEGER);
             INSERT INTO session VALUES('ses_a',NULL,'/shop','Billing',1000,5000,NULL),
               ('ses_b',NULL,'/docs','Guide',2000,9000,NULL),
               ('ses_c','ses_a','/shop','Child',1000,9500,NULL),
               ('ses_d',NULL,'/shop','Old',1000,9900,7);",
        )
        .unwrap();
        let rows = session_database_all(&file).unwrap();
        let found: Vec<_> =
            rows.iter().map(|(dir, r)| (dir.to_str().unwrap(), r.id.as_str(), r.created, r.updated)).collect();
        assert_eq!(found, [("/docs", "ses_b", 2, 9), ("/shop", "ses_a", 1, 5)]);
    }

    #[test]
    fn claude_sessions_everywhere_name_their_folder_and_skip_background_runs() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::At(dir.path().into());
        let claude = Registry::builtin().get(&AgentKind("claude".into())).unwrap().clone();
        let projects = dir.path().join(".claude/projects");
        let line = |cwd: &str, entry: &str, text: &str| {
            json!({"type":"user","cwd":cwd,"entrypoint":entry,"message":{"content":text}}).to_string() + "\n"
        };
        write(&projects.join("-a/one.jsonl"), line("/work/a", "cli", "Fix login"));
        write(&projects.join("-a/quiet.jsonl"), json!({"type":"summary","cwd":"/work/a"}).to_string() + "\n");
        write(&projects.join("-b/review.jsonl"), line("/work/b", "sdk-cli", "Review"));
        // Many summaries before the first record with a folder: still found.
        let summaries = json!({"type":"summary","summary":"Earlier work"}).to_string() + "\n";
        write(&projects.join("-c/late.jsonl"), summaries.repeat(40) + &line("/work/c", "cli", "Continue"));
        let unwalked = || -> Vec<PathBuf> { panic!("folders walked") };
        let (rows, more) = claude.history_everywhere(&unwalked, &|_| true, 10, &home, vec![]).unwrap();
        let mut found: Vec<_> = rows.iter().map(|(dir, r)| (dir.to_str().unwrap(), r.id.as_str(), r.empty)).collect();
        found.sort();
        assert_eq!(found, [("/work/a", "one", false), ("/work/a", "quiet", true), ("/work/c", "late", false)]);
        assert!(!more);
        assert_eq!(rows.iter().find(|(_, r)| r.id == "one").unwrap().1.title, "Fix login");
    }

    fn database_in(format: HistoryFormat, data: &Path, cwd: &Path) -> rusqlite::Result<Vec<HistoricalSession>> {
        Ok(database(format, data, &|dir| same_folder(dir, cwd).then_some(0))?.into_iter().map(|(_, row)| row).collect())
    }

    #[test]
    fn database_history_is_scoped_and_does_not_create_databases() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let cwd = data.join("the shop");
        assert!(database_in(HistoryFormat::Hermes, data, &cwd).unwrap().is_empty());
        assert!(!data.join("state.db").exists());
        let db = Connection::open(data.join("state.db")).unwrap();
        db.execute_batch("CREATE TABLE sessions(id,title,started_at,last_activity_at,cwd,source,parent_session_id);")
            .unwrap();
        db.execute(
            "INSERT INTO sessions VALUES('a',NULL,10,20,?1,'local',NULL),('b','Tool',10,20,?1,'tool',NULL)",
            [cwd.to_str()],
        )
        .unwrap();
        let rows = database_in(HistoryFormat::Hermes, data, &cwd).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].updated, 20);
        // An index's session without a title isn't known to be empty.
        assert!(!rows[0].empty);
        fs::create_dir(data.join("antigravity-cli")).unwrap();
        let db = Connection::open(data.join("antigravity-cli/conversation_summaries.db")).unwrap();
        db.execute_batch("CREATE TABLE conversation_summaries(conversation_id,title,preview,last_modified_time,workspace_uris,nesting_depth);").unwrap();
        let uris = json!([url::Url::from_file_path(&cwd).unwrap().as_str()]);
        db.execute(
            "INSERT INTO conversation_summaries VALUES('a','','Test','2025-01-01',?1,0),('b','','NullUri','2025-01-01',NULL,0)",
            [uris.to_string()],
        )
        .unwrap();
        let rows = database_in(HistoryFormat::Antigravity, data, &cwd).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Test");
        assert!(database_in(HistoryFormat::Antigravity, data, data).unwrap().is_empty());
    }

    #[test]
    fn gemini_excerpt_merges_updates_and_applies_rewind_and_patches() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("shop");
        write(&dir.path().join(".gemini/tmp/shop/.project_root"), cwd.to_string_lossy().as_ref());
        let log = [
            json!({"sessionId": "g1", "kind": "main"}),
            json!({"id": "m1", "type": "user", "content": [{"text": "Add invoice totals"}]}),
            json!({"id": "m2", "type": "gemini", "content": "Draft reply"}),
            // Same message id appended again with token metadata / final text.
            json!({"id": "m2", "type": "gemini", "content": "Final reply", "tokens": {"total": 42}}),
            json!({"id": "m3", "type": "user", "content": [{"text": "Wrong turn"}]}),
            json!({"id": "m4", "type": "gemini", "content": "Rewound answer"}),
            json!({"$rewindTo": "m3"}),
            json!({"id": "m5", "type": "user", "content": [{"text": "Add tax check"}]}),
            json!({"id": "m6", "type": "gemini", "content": "Old"}),
            json!({"$patch": {"id": "m6", "content": "Updated tax check"}}),
            json!({"$set": {"lastUpdated": "2026-12-17T00:00:00Z"}}),
        ]
        .into_iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        write(&dir.path().join(".gemini/tmp/shop/chats/session-g1.jsonl"), log);
        let rows = gemini(dir.path(), &cwd, Some("g1"));
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].messages,
            vec![
                Entry::User("Add invoice totals".into()),
                Entry::Agent("Final reply".into()),
                Entry::User("Add tax check".into()),
                Entry::Agent("Updated tax check".into()),
            ]
        );

        // Unknown control ops omit the excerpt rather than emitting unreliable history.
        let unknown = [
            json!({"sessionId": "g2", "kind": "main"}),
            json!({"id": "m1", "type": "user", "content": [{"text": "Hello"}]}),
            json!({"$futureOp": true}),
        ]
        .into_iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        write(&dir.path().join(".gemini/tmp/shop/chats/session-g2.jsonl"), unknown);
        let rows = gemini(dir.path(), &cwd, Some("g2"));
        assert_eq!(rows.len(), 1);
        assert!(rows[0].messages.is_empty());
    }
}
