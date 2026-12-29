//! The tokens the agents used, from all their session records, not just those of Duolo's tasks (the way T3 Code's
//! usage page counts them). Each record format says where its sessions are and how a line tells the usage
//! ([`Format::usage`]); this reads them, keeps each reply's usage by the hour, and sums up a period.
//!
//! Reading every session takes a while the first time (gigabytes for a heavy user): what was read is kept in a file,
//! and afterwards only what was written since is read. It is read when asked (the token pages are open) and once a day
//! for the usage statistics when the user shares them (`duolo_host::stats`), never with the engine's lock held. What was counted stays when its session file is deleted (Claude
//! Code deletes those a month old) until it is older than the longest period.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use duolo_core::tokens::{AgentTokens, ModelTokens, TokenBucket, TokenReport, Tokens};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::transcript::{self, Format, UsageState};

/// What is kept, in days: a little more than the longest period asked.
const KEEP_DAYS: u64 = 92;
/// The longest period asked, in days.
pub const MAX_DAYS: u32 = 90;
/// Asked again within this long, the records aren't read again.
const FRESH: Duration = Duration::from_secs(15);
/// Folders deeper than this under a root aren't looked in (a link back up would go on for ever).
const MAX_DEPTH: usize = 8;
/// The start of a file and the end of what was read of it, to tell it was written over rather than added to.
const GUARD_BYTES: usize = 64;
/// Bumped when what is kept changes meaning: an older file is read again from the start.
const VERSION: u32 = 3;
/// Records are kept by the quarter hour, the finest a time zone's offset goes: days and hours start at local midnight
/// and on the local hour in every zone (India's +5:30, Nepal's +5:45).
const QUARTER: u64 = 900;
/// Written to its file at most this often while agents keep adding to their sessions: what wasn't is read again from
/// the sessions next time.
const SAVE_EVERY: Duration = Duration::from_secs(300);

/// Where one kind of agent keeps its sessions ([`crate::Plugin::token_source`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenSource {
    pub agent: String,
    /// Its record format's name ([`transcript::format`]).
    format: String,
    pub roots: Vec<PathBuf>,
}

impl TokenSource {
    fn format(&self) -> &'static dyn Format {
        transcript::format(&self.format).expect("a source is made only for a known format")
    }
}

/// The usage read so far, kept in `file`. Shared by whoever asks: one reads at a time, the others wait for it.
#[derive(Debug)]
pub struct TokenLedger {
    file: PathBuf,
    inner: Mutex<Option<Ledger>>,
}

#[derive(Debug, Default)]
struct Ledger {
    saved: Saved,
    read_at: Option<Instant>,
    /// The sources last read, to read again at once when they change (an account added).
    sources: Vec<TokenSource>,
    /// When it was last written to its file, and whether it changed since.
    saved_at: Option<Instant>,
    unsaved: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    files: BTreeMap<PathBuf, Scanned>,
}

/// What was read of one session file.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Scanned {
    agent: String,
    /// Its length and when it was last written (Unix milliseconds) when it was read.
    len: u64,
    modified: u64,
    /// SQLite WAL file length and mtime (Unix milliseconds) when applicable; 0 when absent or empty.
    #[serde(default)]
    wal_len: u64,
    #[serde(default)]
    wal_modified: u64,
    /// Read up to here: the end of its last whole line.
    offset: u64,
    guard: u64,
    /// The hash of the bytes just before `offset`.
    #[serde(default)]
    tail: u64,
    /// The folder its session works in, once looked up ([`Format::usage_folder`]): the file may be gone later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<PathBuf>,
    #[serde(default)]
    state: UsageState,
    /// The models of its records, by index.
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    records: Vec<Record>,
}

/// One reply: the quarter hour (Unix seconds / [`QUARTER`]), the model's index in [`Scanned::models`] (`u32::MAX`: not said), the
/// hash of its key (0: none, never the same as another) and the tokens by kind.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Record(u32, u32, u64, u64, u64, u64, u64);

impl Record {
    fn tokens(&self) -> Tokens {
        Tokens { input: self.3, cache_read: self.4, cache_write: self.5, output: self.6 }
    }

    fn set_tokens(&mut self, t: &Tokens) {
        (self.3, self.4, self.5, self.6) = (t.input, t.cache_read, t.cache_write, t.output);
    }
}

/// Which sessions are those of Duolo's own tasks: the ones working in or under one of `folders`, and the ones with an
/// id in `sessions` (a task working in the user's own folder, where they may also run agents themselves).
#[derive(Debug, Clone, Default)]
pub struct Own {
    pub folders: Vec<PathBuf>,
    pub sessions: HashSet<String>,
}

impl Own {
    fn folder(&self, dir: &Path) -> bool {
        self.folders.iter().any(|folder| duolo_core::paths::is_within(dir, folder))
    }

    /// The session's id is the file's name, the end of it, or the name of a folder it is in.
    fn file(&self, path: &Path) -> bool {
        /// How far up the session's folder may be (`<session>/.system_generated/logs/chunks/transcript/0.jsonl`).
        const UP: usize = 6;
        const UUID: usize = 36;
        path.ancestors().take(UP).filter_map(|p| p.file_stem()?.to_str()).any(|name| {
            let end = name.len().checked_sub(UUID).and_then(|at| name.get(at..));
            self.sessions.contains(name) || end.is_some_and(|id| self.sessions.contains(id))
        })
    }
}

/// What [`TokenLedger::own_days`] found.
#[derive(Debug, Default)]
pub struct OwnDays {
    pub days: Vec<DayTokens>,
    /// Why some of it is missing: an agent's database couldn't be read now (locked).
    pub unread: Option<anyhow::Error>,
}

/// The tokens an agent used in Duolo's own tasks on one day ([`TokenLedger::own_days`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayTokens {
    /// The local day, in days since 1970-01-01.
    pub day: i64,
    pub agent: String,
    pub tokens: Tokens,
}

impl TokenLedger {
    pub fn new(file: PathBuf) -> Self {
        Self { file, inner: Mutex::new(None) }
    }

    /// The usage of the last `days` days (1 to [`MAX_DAYS`]; 1 is the last 24 hours, by the hour), the days starting
    /// at midnight `offset` minutes from UTC. Reads what was written since it last read, unless that was just now.
    /// The agents in it have only their ids: names and colors are the caller's to fill in.
    pub fn report(&self, sources: &[TokenSource], days: u32, offset: i32, now: SystemTime) -> TokenReport {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let ledger = inner.get_or_insert_with(|| Ledger { saved: load(&self.file), ..Ledger::default() });
        self.refresh(ledger, sources, now);
        ledger.saved.report(days.clamp(1, MAX_DAYS), offset, now)
    }

    /// The tokens used in Duolo's own sessions on each of the last `days` local days (`offset` as in
    /// [`TokenLedger::report`]), by agent. Nobody is looking at the page: what was read isn't kept in memory for it.
    pub fn own_days(&self, sources: &[TokenSource], own: &Own, days: u32, offset: i32, now: SystemTime) -> OwnDays {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let unused = inner.is_none();
        let ledger = inner.get_or_insert_with(|| Ledger { saved: load(&self.file), ..Ledger::default() });
        self.refresh(ledger, sources, now);
        let (found, looked_up) = ledger.saved.own_days(sources, own, days.clamp(1, MAX_DAYS), offset, now);
        ledger.unsaved |= looked_up;
        if unused {
            if ledger.unsaved {
                save(&self.file, &ledger.saved);
            }
            *inner = None;
        }
        found
    }

    /// Reads what was written since it last read, unless that was just now.
    fn refresh(&self, ledger: &mut Ledger, sources: &[TokenSource], now: SystemTime) {
        let fresh = ledger.read_at.is_some_and(|at| at.elapsed() < FRESH) && ledger.sources == sources;
        if !fresh {
            ledger.unsaved |= ledger.saved.scan(sources, now);
            if ledger.unsaved && ledger.saved_at.is_none_or(|at| at.elapsed() >= SAVE_EVERY) {
                ledger.saved_at = Some(Instant::now());
                ledger.unsaved = !save(&self.file, &ledger.saved);
            }
            ledger.read_at = Some(Instant::now());
            ledger.sources = sources.to_vec();
        }
    }
}

fn load(file: &Path) -> Saved {
    let saved: Saved = fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    if saved.version == VERSION {
        saved
    } else {
        Saved { version: VERSION, ..Saved::default() }
    }
}

/// True when it was written. Not written, it is tried again the next time it is read (after [`SAVE_EVERY`]).
fn save(file: &Path, saved: &Saved) -> bool {
    let written = serde_json::to_vec(saved)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| duolo_core::store::save_bytes(file, &bytes));
    if let Err(err) = &written {
        eprintln!("tokens: {err:#}");
        duolo_core::errors::failed("tokens.save", err);
    }
    written.is_ok()
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Saved {
    /// Reads what was written since; true when anything changed.
    fn scan(&mut self, sources: &[TokenSource], now: SystemTime) -> bool {
        let cutoff = now.checked_sub(Duration::from_secs(KEEP_DAYS * 86_400)).unwrap_or(UNIX_EPOCH);
        let oldest = (millis(cutoff) / 1000 / QUARTER) as u32;
        let mut seen = HashSet::new();
        let mut changed = false;
        for source in sources {
            let format = source.format();
            let mut roots: Vec<PathBuf> = source.roots.iter().filter_map(|r| r.canonicalize().ok()).collect();
            roots.sort();
            roots.dedup();
            let mut files = Vec::new();
            for root in roots {
                files.extend(session_files(&root, cutoff, format));
            }
            files.sort_by(|a, b| {
                format.usage_file_priority(&a.0).cmp(&format.usage_file_priority(&b.0)).then_with(|| a.0.cmp(&b.0))
            });
            let cutoff_secs = millis(cutoff) / 1000;
            let now_secs = millis(now) / 1000;
            for (path, len, modified, wal_len, wal_modified) in files {
                if !seen.insert(path.clone()) {
                    continue;
                }
                let entry = self.files.entry(path.clone()).or_default();
                let mod_ms = millis(modified);
                let wal_mod_ms = wal_modified.map(millis).unwrap_or(0);
                if entry.agent != source.agent
                    || entry.len != len
                    || entry.modified != mod_ms
                    || entry.wal_len != wal_len
                    || entry.wal_modified != wal_mod_ms
                {
                    changed |= read(entry, &path, source, len, mod_ms, wal_len, wal_mod_ms, cutoff_secs, now_secs);
                }
            }
        }
        for file in self.files.values_mut() {
            let had = file.records.len();
            file.records.retain(|r| r.0 >= oldest);
            changed |= file.records.len() != had;
        }
        // A file gone (deleted, or its agent's package turned off) keeps what was counted until that is too old.
        let before = self.files.len();
        self.files.retain(|path, file| seen.contains(path) || !file.records.is_empty());
        changed | (self.files.len() != before)
    }

    /// [`TokenLedger::own_days`], and whether a file's folder was looked up for the first time.
    fn own_days(
        &mut self,
        sources: &[TokenSource],
        own: &Own,
        days: u32,
        offset: i32,
        now: SystemTime,
    ) -> (OwnDays, bool) {
        let shift = i64::from(offset) * 60;
        let today = ((millis(now) / 1000) as i64 + shift).div_euclid(86_400);
        let first = today - i64::from(days) + 1;
        let day_of = |quarter: u32| (i64::from(quarter) * QUARTER as i64 + shift).div_euclid(86_400);
        let since = (first * 86_400 - shift).max(0) as u64;
        let mut looked_up = false;
        let mut unread = None;
        // As in `report`: a reply in two files counts once, its biggest copy.
        let mut replies: HashMap<u64, (i64, &str, Tokens)> = HashMap::new();
        let mut used: BTreeMap<(i64, &str), Tokens> = BTreeMap::new();
        for (path, file) in &mut self.files {
            if !file.records.iter().any(|r| (first..=today).contains(&day_of(r.0))) {
                continue;
            }
            let Some(format) = sources.iter().find(|s| s.agent == file.agent).map(TokenSource::format) else {
                continue;
            };
            let picked = |id: &str, dir: &Path| own.sessions.contains(id) || own.folder(dir);
            let keys: Option<HashSet<u64>> = match format.own_usage_keys(path, since, &picked).transpose() {
                Ok(keys) => keys.map(|keys| keys.iter().map(|key| usage_key(&file.agent, key)).collect()),
                Err(err) => {
                    unread = Some(err.context(format!("cannot read the sessions of {}", file.agent)));
                    continue;
                }
            };
            if keys.is_none() && !own.file(path) {
                if file.folder.is_none() {
                    file.folder = format.usage_folder(path);
                    looked_up |= file.folder.is_some();
                }
                if !file.folder.as_deref().is_some_and(|dir| own.folder(dir)) {
                    continue;
                }
            }
            for record in &file.records {
                let day = day_of(record.0);
                if !(first..=today).contains(&day) || keys.as_ref().is_some_and(|keys| !keys.contains(&record.2)) {
                    continue;
                }
                let tokens = record.tokens();
                if record.2 == 0 {
                    used.entry((day, file.agent.as_str())).or_default().add(&tokens);
                    continue;
                }
                replies.entry(record.2).and_modify(|had| had.2 = biggest(&had.2, &tokens)).or_insert((
                    day,
                    file.agent.as_str(),
                    tokens,
                ));
            }
        }
        for (day, agent, tokens) in replies.into_values() {
            used.entry((day, agent)).or_default().add(&tokens);
        }
        let used = used.into_iter().filter(|(_, tokens)| !tokens.is_empty());
        let days = used.map(|((day, agent), tokens)| DayTokens { day, agent: agent.into(), tokens }).collect();
        (OwnDays { days, unread }, looked_up)
    }

    fn report(&self, days: u32, offset: i32, now: SystemTime) -> TokenReport {
        let now_secs = millis(now) / 1000;
        let shift = i64::from(offset) * 60;
        let hourly = days == 1;
        // Buckets: local hours (the last 24, this one included) or local days (the last `days`, today included).
        let (count, length) = if hourly { (24usize, 3600i64) } else { (days as usize, 86_400) };
        let first = (now_secs as i64 + shift).div_euclid(length) - count as i64 + 1;
        let bucket_of = |quarter: u32| -> Option<usize> {
            let at = i64::from(quarter) * QUARTER as i64;
            let index = (at + shift).div_euclid(length) - first;
            (0..count as i64).contains(&index).then_some(index as usize)
        };

        // Each reply once, its biggest copy: the same one in two files (a session copied on resume or archived).
        let mut replies: HashMap<u64, (usize, &str, Option<&str>, Tokens)> = HashMap::new();
        let mut once: Vec<(usize, &str, Option<&str>, Tokens)> = Vec::new();
        let mut sessions: BTreeMap<&str, u32> = BTreeMap::new();
        for file in self.files.values() {
            let mut used = false;
            for record in &file.records {
                let Some(bucket) = bucket_of(record.0) else { continue };
                used = true;
                let model = file.models.get(record.1 as usize).map(String::as_str);
                let reply = (bucket, file.agent.as_str(), model, record.tokens());
                if record.2 == 0 {
                    once.push(reply);
                    continue;
                }
                replies.entry(record.2).and_modify(|had| had.3 = biggest(&had.3, &reply.3)).or_insert(reply);
            }
            if used {
                *sessions.entry(file.agent.as_str()).or_default() += 1;
            }
        }

        let mut agents: BTreeMap<&str, Tokens> = BTreeMap::new();
        let mut models: BTreeMap<(&str, &str), Tokens> = BTreeMap::new();
        let mut buckets: Vec<BTreeMap<&str, u64>> = vec![BTreeMap::new(); count];
        let mut total = Tokens::default();
        for (bucket, agent, model, tokens) in replies.into_values().chain(once) {
            total.add(&tokens);
            agents.entry(agent).or_default().add(&tokens);
            if let Some(model) = model {
                models.entry((agent, model)).or_default().add(&tokens);
            }
            *buckets[bucket].entry(agent).or_default() += tokens.total();
        }
        let mut agents: Vec<AgentTokens> = agents
            .into_iter()
            .map(|(agent, tokens)| AgentTokens {
                agent: agent.into(),
                name: agent.into(),
                color: None,
                tokens,
                sessions: sessions.get(agent).copied().unwrap_or(0),
            })
            .collect();
        agents.sort_by(|a, b| b.tokens.total().cmp(&a.tokens.total()).then_with(|| a.agent.cmp(&b.agent)));
        let mut models: Vec<ModelTokens> = models
            .into_iter()
            .map(|((agent, model), tokens)| ModelTokens { model: model.into(), agent: agent.into(), tokens })
            .collect();
        models.sort_by(|a, b| b.tokens.total().cmp(&a.tokens.total()).then_with(|| a.model.cmp(&b.model)));
        let buckets = buckets
            .into_iter()
            .enumerate()
            .map(|(i, by)| TokenBucket {
                start: ((first + i as i64) * length - shift).max(0) as u64,
                agents: agents.iter().map(|a| by.get(a.agent.as_str()).copied().unwrap_or(0)).collect(),
            })
            .collect();
        TokenReport {
            at: millis(now),
            days,
            hourly,
            total,
            sessions: sessions.values().sum(),
            agents,
            models,
            buckets,
            request: None,
        }
    }
}

fn biggest(a: &Tokens, b: &Tokens) -> Tokens {
    Tokens {
        input: a.input.max(b.input),
        cache_read: a.cache_read.max(b.cache_read),
        cache_write: a.cache_write.max(b.cache_write),
        output: a.output.max(b.output),
    }
}

/// Candidate session files under `root` written since `cutoff`, with length, mtime, and optional SQLite WAL stamp.
fn session_files(
    root: &Path,
    cutoff: SystemTime,
    format: &dyn Format,
) -> Vec<(PathBuf, u64, SystemTime, u64, Option<SystemTime>)> {
    let mut found = Vec::new();
    let mut dirs = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = dirs.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            // Follows links: an account's folder links to the shared one.
            let (path, is_dir) = if kind.is_symlink() {
                let Ok(path) = entry.path().canonicalize() else { continue };
                let is_dir = path.is_dir();
                (path, is_dir)
            } else {
                (entry.path(), kind.is_dir())
            };
            if is_dir {
                if depth < MAX_DEPTH {
                    dirs.push((path, depth + 1));
                }
                continue;
            }
            if !format.usage_file(&path) {
                continue;
            }
            let meta = if kind.is_symlink() { fs::metadata(&path) } else { entry.metadata() };
            let Ok(meta) = meta else { continue };
            // Only plain files: opening a pipe would wait for it to be written to.
            if !meta.is_file() {
                continue;
            }
            let Ok(modified) = meta.modified() else { continue };
            let (wal_len, wal_modified) = wal_stamp(&path);
            let latest = wal_modified.map_or(modified, |w| w.max(modified));
            if latest >= cutoff {
                found.push((path, meta.len(), modified, wal_len, wal_modified));
            }
        }
    }
    found
}

/// For SQLite DBs in WAL mode, new writes may touch only `<db>-wal` until checkpoint.
/// A 0-byte `-wal` carries no frames (read-only opens can leave one), so it counts as absent.
fn wal_stamp(path: &Path) -> (u64, Option<SystemTime>) {
    if path.extension().is_none_or(|e| e != "db") {
        return (0, None);
    }
    let mut wal_os = path.as_os_str().to_os_string();
    wal_os.push("-wal");
    let wal_path = PathBuf::from(wal_os);
    let Ok(meta) = fs::metadata(&wal_path) else { return (0, None) };
    if !meta.is_file() || meta.len() == 0 {
        return (0, None);
    }
    (meta.len(), meta.modified().ok())
}

/// Reads what was added to `path` since `file` was read, or all of it again when rewritten or non-JSONL.
#[allow(clippy::too_many_arguments)]
fn read(
    file: &mut Scanned,
    path: &Path,
    source: &TokenSource,
    len: u64,
    modified: u64,
    wal_len: u64,
    wal_modified: u64,
    cutoff_secs: u64,
    now_secs: u64,
) -> bool {
    let format = source.format();
    let mut state = if file.agent == source.agent { file.state.clone() } else { UsageState::default() };
    if let Some(whole) = format.read_usage_file(path, modified / 1000, cutoff_secs, now_secs, &mut state) {
        if !whole.incremental || file.agent != source.agent {
            *file = Scanned { agent: source.agent.clone(), ..Scanned::default() };
        }
        file.len = len;
        file.modified = modified;
        file.wal_len = wal_len;
        file.wal_modified = wal_modified;
        file.state = state;
        // Build a key index so incremental upserts update modified records in place without unbounded growth.
        let mut by_key: HashMap<u64, usize> =
            file.records.iter().enumerate().filter(|(_, r)| r.2 != 0).map(|(i, r)| (r.2, i)).collect();
        for (at, usage) in whole.records {
            upsert_usage(file, &source.agent, at, usage, &mut by_key);
        }
        return true;
    }

    let Ok(mut f) = File::open(path) else { return false };
    let mut head = vec![0; GUARD_BYTES];
    let head_len = read_up_to(&mut f, &mut head);
    let guard = hash(&head[..head_len]);
    // Written over with the same start (the same session header) and no shorter: what was read isn't there any more.
    let tail = hash_before(&mut f, file.offset);
    if file.agent != source.agent || len < file.offset || guard != file.guard || tail != file.tail {
        *file = Scanned { agent: source.agent.clone(), guard, ..Scanned::default() };
    }
    if file.state.session.is_none() {
        file.state.session = format.usage_session_from_path(path);
    }
    file.len = len;
    file.modified = modified;
    file.wal_len = wal_len;
    file.wal_modified = wal_modified;
    if f.seek(SeekFrom::Start(file.offset)).is_err() {
        return true;
    }
    let markers = format.usage_markers();
    let mut reader = BufReader::new(f);
    let mut line = Vec::new();
    // The last few replies read, to put a repeated one (a line for each part of it) together with the first.
    let mut recent: Vec<(u64, usize)> =
        file.records.iter().enumerate().rev().take(RECENT).filter(|(_, r)| r.2 != 0).map(|(i, r)| (r.2, i)).collect();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            // The line being written now: read next time.
            Ok(_) if line.last() != Some(&b'\n') => break,
            Ok(n) => file.offset += n as u64,
        }
        let Ok(text) = std::str::from_utf8(&line) else { continue };
        let text = text.trim_start_matches('\u{feff}');
        if !markers.iter().any(|m| text.contains(m)) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(text) else { continue };
        let usages = format.usage_many(&value, &mut file.state);
        if usages.is_empty() {
            continue;
        }
        let at = format.usage_timestamp(&value).or_else(|| timestamp(&value)).unwrap_or(modified / 1000);
        for usage in usages {
            push_usage(file, &source.agent, at, usage, &mut recent);
        }
    }
    file.tail = hash_before(reader.get_mut(), file.offset);
    true
}

/// What a reply's key is kept as ([`Record`]); 0 is for one without a key.
fn usage_key(agent: &str, key: &str) -> u64 {
    hash(format!("{agent}\0{key}").as_bytes()).max(1)
}

fn push_usage(file: &mut Scanned, agent: &str, at: u64, usage: transcript::Usage, recent: &mut Vec<(u64, usize)>) {
    let model = match usage.model {
        Some(model) => match file.models.iter().position(|m| *m == model) {
            Some(i) => i as u32,
            None => {
                file.models.push(model);
                (file.models.len() - 1) as u32
            }
        },
        None => u32::MAX,
    };
    let key = usage.key.map(|k| usage_key(agent, &k)).unwrap_or(0);
    if let Some(&(_, i)) = recent.iter().find(|(k, _)| key != 0 && *k == key) {
        let had = file.records[i].tokens();
        file.records[i].set_tokens(&biggest(&had, &usage.tokens));
        return;
    }
    let mut record = Record((at / QUARTER) as u32, model, key, 0, 0, 0, 0);
    record.set_tokens(&usage.tokens);
    file.records.push(record);
    if key != 0 {
        recent.insert(0, (key, file.records.len() - 1));
        recent.truncate(RECENT);
    }
}

fn upsert_usage(file: &mut Scanned, agent: &str, at: u64, usage: transcript::Usage, by_key: &mut HashMap<u64, usize>) {
    let model = match usage.model {
        Some(model) => match file.models.iter().position(|m| *m == model) {
            Some(i) => i as u32,
            None => {
                file.models.push(model);
                (file.models.len() - 1) as u32
            }
        },
        None => u32::MAX,
    };
    let key = usage.key.map(|k| usage_key(agent, &k)).unwrap_or(0);
    if key != 0 {
        if let Some(&i) = by_key.get(&key) {
            let quarter = (at / QUARTER) as u32;
            if quarter > 0 {
                file.records[i].0 = quarter;
            }
            if model != u32::MAX {
                file.records[i].1 = model;
            }
            let had = file.records[i].tokens();
            file.records[i].set_tokens(&biggest(&had, &usage.tokens));
            return;
        }
    }
    let mut record = Record((at / QUARTER) as u32, model, key, 0, 0, 0, 0);
    record.set_tokens(&usage.tokens);
    let idx = file.records.len();
    file.records.push(record);
    if key != 0 {
        by_key.insert(key, idx);
    }
}

/// The hash of the [`GUARD_BYTES`] (or fewer, at the start) before `end`.
fn hash_before(f: &mut File, end: u64) -> u64 {
    let start = end.saturating_sub(GUARD_BYTES as u64);
    let mut bytes = vec![0; (end - start) as usize];
    let read = f.seek(SeekFrom::Start(start)).map_or(0, |_| read_up_to(f, &mut bytes));
    hash(&bytes[..read])
}

/// How many replies back a repeated line is looked for.
const RECENT: usize = 16;

fn read_up_to(f: &mut File, buf: &mut [u8]) -> usize {
    let mut filled = 0;
    while filled < buf.len() {
        match f.read(&mut buf[filled..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => filled += n,
        }
    }
    filled
}

/// FNV-1a: the same everywhere and in every build, unlike `std`'s hasher.
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// The line's `timestamp` (Unix seconds): RFC 3339, or Unix milliseconds.
fn timestamp(line: &Value) -> Option<u64> {
    match &line["timestamp"] {
        Value::String(text) => chrono::DateTime::parse_from_rfc3339(text).ok().map(|t| t.timestamp().max(0) as u64),
        Value::Number(n) => n.as_u64().map(|ms| if ms > 100_000_000_000 { ms / 1000 } else { ms }),
        _ => None,
    }
}

/// The format named `name`, for a [`TokenSource`].
pub(crate) fn source(agent: &str, format: &str, roots: Vec<PathBuf>) -> Option<TokenSource> {
    let found = transcript::format(format)?;
    (!found.usage_markers().is_empty() || found.has_whole_file_usage()).then(|| TokenSource {
        agent: agent.into(),
        format: format.into(),
        roots,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn claude_line(at: &str, id: &str, input: u64, output: u64) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{at}","requestId":"r{id}","message":{{"id":"m{id}","model":"claude-opus-5-5","usage":{{"input_tokens":{input},"cache_read_input_tokens":100,"output_tokens":{output}}}}}}}"#
        )
    }

    fn write(path: &Path, lines: &[String]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut f = fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
        for line in lines {
            writeln!(f, "{line}").unwrap();
        }
    }

    fn claude(root: &Path) -> TokenSource {
        source("claude", "claude", vec![root.join("projects")]).unwrap()
    }

    fn at(stamp: &str) -> SystemTime {
        let secs = chrono::DateTime::parse_from_rfc3339(stamp).unwrap().timestamp() as u64;
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn counts_each_reply_once_across_its_lines_and_copies() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("projects/-work/a.jsonl");
        // Two lines of one reply (the second with the final output), then another reply.
        write(
            &session,
            &[
                claude_line("2026-12-15T10:00:00Z", "1", 10, 1),
                claude_line("2026-12-15T10:00:01Z", "1", 10, 5),
                claude_line("2026-12-15T11:30:00Z", "2", 20, 7),
            ],
        );
        // A resumed session's copy of the first reply.
        write(&dir.path().join("projects/-work/b.jsonl"), &[claude_line("2026-12-15T10:00:00Z", "1", 10, 5)]);
        let ledger = TokenLedger::new(dir.path().join("tokens.json"));
        let now = at("2026-12-15T12:00:00Z");
        let report = ledger.report(&[claude(dir.path())], 1, 0, now);
        assert_eq!(report.total, Tokens { input: 30, cache_read: 200, cache_write: 0, output: 12 });
        assert_eq!(report.sessions, 2);
        assert_eq!(report.agents[0].agent, "claude");
        assert_eq!(report.models[0].model, "claude-opus-5-5");
        assert!(report.hourly);
        assert_eq!(report.buckets.len(), 24);
        // The last bucket is this hour.
        assert_eq!(report.buckets[21].start, millis(at("2026-12-15T10:00:00Z")) / 1000);
        assert_eq!(report.buckets[21].agents, vec![115]);
        assert_eq!(report.buckets[22].agents, vec![127]);

        // Added to later: only the new line is read, from the file kept.
        write(&session, &[claude_line("2026-12-15T11:40:00Z", "3", 1, 1)]);
        let again = TokenLedger::new(dir.path().join("tokens.json"));
        let report = again.report(&[claude(dir.path())], 7, 0, now);
        assert_eq!(report.total.input, 31);
        assert!(!report.hourly);
        assert_eq!(report.buckets.len(), 7);
        assert_eq!(report.buckets[6].agents, vec![115 + 127 + 102]);
    }

    #[test]
    fn counts_only_duolos_own_sessions_by_day() {
        let dir = tempfile::tempdir().unwrap();
        let line = |at: &str, id: &str, cwd: &str| {
            claude_line(at, id, 10, 1).replacen('{', &format!(r#"{{"cwd":"{cwd}","#), 1)
        };
        let projects = dir.path().join("projects");
        write(
            &projects.join("-wt-shop-1/a.jsonl"),
            &[line("2026-12-14T10:00:00Z", "1", "/wt/shop/1"), line("2026-12-15T10:00:00Z", "2", "/wt/shop/1")],
        );
        // The user's own folder: a session of theirs, and one of a task working there, with its subagent.
        write(&projects.join("-shop/theirs.jsonl"), &[line("2026-12-15T10:00:00Z", "3", "/shop")]);
        write(&projects.join("-shop/ours.jsonl"), &[line("2026-12-15T10:00:00Z", "4", "/shop")]);
        write(&projects.join("-shop/ours/subagents/x.jsonl"), &[line("2026-12-15T10:00:00Z", "5", "/shop")]);
        // A folder whose name only starts the same, and a day too old.
        write(&projects.join("-wt2/b.jsonl"), &[line("2026-12-15T10:00:00Z", "6", "/wt2")]);
        write(&projects.join("-wt-old/c.jsonl"), &[line("2026-12-10T10:00:00Z", "7", "/wt/old")]);
        let own = Own { folders: vec!["/wt".into()], sessions: HashSet::from(["ours".to_string()]) };
        let file = dir.path().join("tokens.json");
        let now = at("2026-12-15T12:00:00Z");
        let each = Tokens { input: 10, cache_read: 100, cache_write: 0, output: 1 };
        let mut three = each;
        three.add(&each);
        three.add(&each);
        let today = (millis(now) / 86_400_000) as i64;
        let expected = vec![
            DayTokens { day: today - 1, agent: "claude".into(), tokens: each },
            DayTokens { day: today, agent: "claude".into(), tokens: three },
        ];
        let ledger = TokenLedger::new(file.clone());
        assert_eq!(ledger.own_days(&[claude(dir.path())], &own, 2, 0, now).days, expected);
        assert!(ledger.inner.lock().unwrap().is_none(), "not kept in memory");
        // The folder is remembered when the session is deleted.
        fs::remove_file(projects.join("-wt-shop-1/a.jsonl")).unwrap();
        assert_eq!(TokenLedger::new(file).own_days(&[claude(dir.path())], &own, 2, 0, now).days, expected);
    }

    #[test]
    fn picks_duolos_sessions_out_of_a_database() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("opencode");
        fs::create_dir_all(&root).unwrap();
        let database = root.join("opencode.db");
        let conn = rusqlite::Connection::open(&database).unwrap();
        conn.execute_batch(
            "CREATE TABLE session (id TEXT PRIMARY KEY, parent_id TEXT, directory TEXT, model TEXT, time_created INTEGER, time_updated INTEGER);
             CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);
             INSERT INTO session VALUES ('own', NULL, '/wt/a', NULL, 1, 1), ('child', 'own', '/elsewhere', NULL, 1, 1), ('theirs', NULL, '/shop', NULL, 1, 1);",
        )
        .unwrap();
        let now = at("2026-12-15T12:00:00Z");
        for (id, session, input) in [("m1", "own", 1), ("m2", "child", 20), ("m3", "theirs", 300)] {
            let data = format!(r#"{{"role":"assistant","tokens":{{"input":{input},"output":0}}}}"#);
            let ms = millis(now) as i64 - 1000;
            conn.execute("INSERT INTO message VALUES (?1, ?2, ?3, ?3, ?4)", rusqlite::params![id, session, ms, data])
                .unwrap();
        }
        drop(conn);
        let source = source("opencode", "opencode", vec![root]).unwrap();
        let ledger = TokenLedger::new(dir.path().join("tokens.json"));
        let own = Own { folders: vec!["/wt".into()], ..Own::default() };
        let used = ledger.own_days(std::slice::from_ref(&source), &own, 1, 0, now);
        assert_eq!(used.days.iter().map(|d| d.tokens.input).collect::<Vec<_>>(), [21]);
        assert!(used.unread.is_none());
        // Locked by the agent: said, not taken as nothing used.
        let lock = rusqlite::Connection::open(&database).unwrap();
        lock.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let used = ledger.own_days(std::slice::from_ref(&source), &own, 1, 0, now);
        assert!(used.days.is_empty() && used.unread.is_some());
        drop(lock);
        assert_eq!(ledger.report(&[source], 1, 0, now).total.input, 321, "the page still counts all");
    }

    #[test]
    fn days_start_at_the_local_midnight() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("projects/-w/a.jsonl"), &[claude_line("2026-12-14T23:30:00Z", "1", 1, 0)]);
        let ledger = TokenLedger::new(dir.path().join("tokens.json"));
        let now = at("2026-12-15T12:00:00Z");
        // UTC: yesterday. Eight hours ahead of it: already today there.
        let utc = ledger.report(&[claude(dir.path())], 2, 0, now);
        assert_eq!(utc.buckets.iter().map(|b| b.agents[0]).collect::<Vec<_>>(), vec![101, 0]);
        let ahead = ledger.report(&[claude(dir.path())], 2, 480, now);
        assert_eq!(ahead.buckets.iter().map(|b| b.agents[0]).collect::<Vec<_>>(), vec![0, 101]);
        assert_eq!(ahead.buckets[1].start, millis(at("2026-12-14T16:00:00Z")) / 1000);
    }

    #[test]
    fn hours_and_days_are_local_in_half_hour_zones() {
        let dir = tempfile::tempdir().unwrap();
        // 23:50 local in India (+5:30): the day before, the 23:00 hour there.
        write(&dir.path().join("projects/-w/a.jsonl"), &[claude_line("2026-12-14T18:20:00Z", "1", 1, 0)]);
        let ledger = TokenLedger::new(dir.path().join("tokens.json"));
        let now = at("2026-12-15T06:00:00Z");
        let days = ledger.report(&[claude(dir.path())], 2, 330, now);
        assert_eq!(days.buckets.iter().map(|b| b.agents[0]).collect::<Vec<_>>(), vec![101, 0]);
        assert_eq!(days.buckets[1].start, millis(at("2026-12-14T18:30:00Z")) / 1000);
        let hours = ledger.report(&[claude(dir.path())], 1, 330, now);
        // Now is 11:30 there: the last bucket is the 11:00 hour, the 23:00 one twelve before it.
        assert_eq!(hours.buckets[23].start, millis(at("2026-12-15T05:30:00Z")) / 1000);
        assert_eq!(hours.buckets[11].start, millis(at("2026-12-14T17:30:00Z")) / 1000);
        assert_eq!(hours.buckets[11].agents, vec![101]);
    }

    #[test]
    fn keeps_what_was_counted_when_a_session_file_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("projects/-w/old.jsonl");
        write(&old, &[claude_line("2026-12-10T10:00:00Z", "1", 40, 0)]);
        let now = at("2026-12-15T12:00:00Z");
        assert_eq!(
            TokenLedger::new(dir.path().join("tokens.json")).report(&[claude(dir.path())], 7, 0, now).total.input,
            40
        );
        fs::remove_file(&old).unwrap();
        let again = TokenLedger::new(dir.path().join("tokens.json"));
        assert_eq!(again.report(&[claude(dir.path())], 7, 0, now).total.input, 40);
        // Its agent no longer asked about (its package turned off): still there.
        assert_eq!(again.report(&[], 7, 0, now).total.input, 40);
        // Gone when it is older than what is kept.
        let later = now + Duration::from_secs(KEEP_DAYS * 86_400);
        let third = TokenLedger::new(dir.path().join("tokens.json"));
        assert_eq!(third.report(&[claude(dir.path())], MAX_DAYS, 0, later).total.input, 0);
        assert!(load(&dir.path().join("tokens.json")).files.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_linked_to_from_another_account_counts_once() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("shared/projects/-w/a.jsonl"), &[claude_line("2026-12-15T10:00:00Z", "1", 9, 0)]);
        fs::create_dir_all(dir.path().join("account")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("shared/projects"), dir.path().join("account/projects")).unwrap();
        let both = source("claude", "claude", vec![dir.path().join("shared/projects"), dir.path().join("account")]);
        let report =
            TokenLedger::new(dir.path().join("tokens.json")).report(&[both.unwrap()], 1, 0, at("2026-12-15T12:00:00Z"));
        assert_eq!((report.total.input, report.sessions), (9, 1));
    }

    #[test]
    fn pi_replies_of_two_sessions_with_one_id_both_count() {
        let dir = tempfile::tempdir().unwrap();
        let session = |id: &str| {
            [
                format!(r#"{{"type":"session","version":3,"id":"{id}","timestamp":"2026-12-15T10:00:00Z","cwd":"/w"}}"#),
                r#"{"type":"message","id":"a1b2c3d4","timestamp":"2026-12-15T10:00:01Z","message":{"role":"assistant","model":"m","usage":{"input":10,"output":2,"cacheRead":0,"cacheWrite":0}}}"#.to_string(),
            ]
        };
        write(&dir.path().join("sessions/--w--/one.jsonl"), &session("s1"));
        write(&dir.path().join("sessions/--w--/two.jsonl"), &session("s2"));
        let pi = source("pi", "pi", vec![dir.path().join("sessions")]).unwrap();
        let report = TokenLedger::new(dir.path().join("tokens.json")).report(&[pi], 1, 0, at("2026-12-15T12:00:00Z"));
        assert_eq!(report.total.input, 20);
    }

    #[test]
    fn a_codex_session_moved_to_the_archive_counts_once() {
        let dir = tempfile::tempdir().unwrap();
        let lines = [
            r#"{"timestamp":"2026-12-15T10:00:00Z","type":"session_meta","payload":{"id":"s1","cwd":"/w"}}"#,
            r#"{"timestamp":"2026-12-15T10:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":15},"last_token_usage":{"input_tokens":10,"output_tokens":5}}}}"#,
        ]
        .map(str::to_string);
        let live = dir.path().join("sessions/2026/12/15/rollout-s1.jsonl");
        write(&live, &lines);
        let codex =
            || source("codex", "codex", vec![dir.path().join("sessions"), dir.path().join("archived_sessions")]);
        let ledger = TokenLedger::new(dir.path().join("tokens.json"));
        let now = at("2026-12-15T12:00:00Z");
        assert_eq!(ledger.report(&[codex().unwrap()], 1, 0, now).total.input, 10);
        // Moved between two reads: what was counted at the old path stays, and is the same requests.
        fs::create_dir_all(dir.path().join("archived_sessions")).unwrap();
        fs::rename(&live, dir.path().join("archived_sessions/rollout-s1.jsonl")).unwrap();
        let again = TokenLedger::new(dir.path().join("tokens.json"));
        assert_eq!(again.report(&[codex().unwrap()], 1, 0, now).total.input, 10);
    }

    #[test]
    fn a_file_written_over_with_the_same_start_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("projects/-w/a.jsonl");
        let header = r#"{"type":"summary","summary":"a header line longer than the guard at the start of the file"}"#;
        write(&session, &[header.to_string(), claude_line("2026-12-15T10:00:00Z", "1", 10, 0)]);
        let now = at("2026-12-15T12:00:00Z");
        assert_eq!(
            TokenLedger::new(dir.path().join("tokens.json")).report(&[claude(dir.path())], 1, 0, now).total.input,
            10
        );
        fs::remove_file(&session).unwrap();
        write(&session, &[header.to_string(), claude_line("2026-12-15T10:00:00Z", "1", 100, 0)]);
        let again = TokenLedger::new(dir.path().join("tokens.json"));
        assert_eq!(again.report(&[claude(dir.path())], 1, 0, now).total.input, 100);
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_named_like_a_session_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("projects/-w")).unwrap();
        let made =
            std::process::Command::new("mkfifo").arg(dir.path().join("projects/-w/pipe.jsonl")).status().unwrap();
        assert!(made.success());
        write(&dir.path().join("projects/-w/a.jsonl"), &[claude_line("2026-12-15T10:00:00Z", "1", 3, 0)]);
        let ledger = TokenLedger::new(dir.path().join("tokens.json"));
        assert_eq!(ledger.report(&[claude(dir.path())], 1, 0, at("2026-12-15T12:00:00Z")).total.input, 3);
    }

    #[test]
    fn codex_counts_each_request_once() {
        let dir = tempfile::tempdir().unwrap();
        let token_count = |total: u64, input: u64, cached: u64| {
            format!(
                r#"{{"timestamp":"2026-12-15T10:00:00Z","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"total_tokens":{total}}},"last_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":5}}}}}}}}"#
            )
        };
        let lines = [
            r#"{"timestamp":"2026-12-15T10:00:00Z","type":"session_meta","payload":{"id":"s1","cwd":"/w"}}"#
                .to_string(),
            r#"{"timestamp":"2026-12-15T10:00:00Z","type":"turn_context","payload":{"model":"gpt-5.5"}}"#.to_string(),
            token_count(105, 100, 60),
            // Said again with a rate limit update: no new request.
            token_count(105, 100, 60),
            token_count(230, 120, 100),
        ];
        write(&dir.path().join("sessions/2026/12/15/rollout-s1.jsonl"), &lines);
        // Archived with the same requests in it.
        write(&dir.path().join("archived_sessions/rollout-s1.jsonl"), &lines);
        let codex = source("codex", "codex", vec![dir.path().join("sessions"), dir.path().join("archived_sessions")]);
        let ledger = TokenLedger::new(dir.path().join("tokens.json"));
        let report = ledger.report(&[codex.unwrap()], 1, 0, at("2026-12-15T12:00:00Z"));
        assert_eq!(report.total, Tokens { input: 60, cache_read: 160, cache_write: 0, output: 10 });
        assert_eq!(report.models[0].model, "gpt-5.5");
    }

    #[test]
    fn a_file_written_over_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("projects/-w/a.jsonl");
        write(&session, &[claude_line("2026-12-15T10:00:00Z", "1", 50, 0)]);
        let ledger = TokenLedger::new(dir.path().join("tokens.json"));
        let now = at("2026-12-15T12:00:00Z");
        assert_eq!(ledger.report(&[claude(dir.path())], 1, 0, now).total.input, 50);
        fs::remove_file(&session).unwrap();
        write(&session, &[claude_line("2026-12-15T10:00:00Z", "9", 7, 0)]);
        let again = TokenLedger::new(dir.path().join("tokens.json"));
        assert_eq!(again.report(&[claude(dir.path())], 1, 0, now).total.input, 7);
        // The partly written last line waits for the rest.
        let mut f = fs::OpenOptions::new().append(true).open(&session).unwrap();
        write!(f, "{}", &claude_line("2026-12-15T11:00:00Z", "8", 3, 0)[..40]).unwrap();
        let third = TokenLedger::new(dir.path().join("tokens.json"));
        assert_eq!(third.report(&[claude(dir.path())], 1, 0, now).total.input, 7);
    }

    #[test]
    fn scans_antigravity_muse_kimi_copilot_gemini_and_opencode() {
        let dir = tempfile::tempdir().unwrap();
        let now = at("2026-12-15T12:00:00Z");

        // Antigravity: transcript.jsonl counted, transcript_full.jsonl ignored.
        let agy_logs = dir.path().join("gemini/antigravity-cli/brain/c1/.system_generated/logs");
        let agy_line = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-15T10:00:00Z","model":"gemini-4-neon-high","input_tokens":500,"cache_read_tokens":200,"output_tokens":50}"#;
        write(&agy_logs.join("transcript.jsonl"), &[agy_line.to_string()]);
        write(&agy_logs.join("transcript_full.jsonl"), &[agy_line.to_string()]);

        // Muse: retained_frame + microsecond timestamp.
        let muse_line = r#"{"payload_type":"runtime.session","recorded_at":1797328800000000,"payload":{"event":{"kind":"model_completed","model":"llama-4","usage":{"input_tokens":300,"cached_tokens":100,"output_tokens":40}}}}"#;
        write(&dir.path().join("share/muse/sessions/2026/12/15/s1/session.jsonl"), &[muse_line.to_string()]);

        // Kimi: turn counted, session summary skipped.
        let kimi_lines = [
            r#"{"type":"usage.record","agentId":"main","model":"kimi-k2.5","usage":{"inputOther":120,"output":30,"inputCacheRead":80,"inputCacheCreation":10},"usageScope":"turn","time":1797328800000}"#.to_string(),
            r#"{"type":"usage.record","agentId":"main","model":"kimi-k2.5","usage":{"inputOther":999,"output":999},"usageScope":"session","time":1797328801000}"#.to_string(),
        ];
        write(&dir.path().join("kimi/sessions/ws/s1/agents/main/wire.jsonl"), &kimi_lines);

        // Copilot: cumulative accountingSnapshot deltas.
        let copilot_lines = [
            r#"{"id":"e0","timestamp":"2026-12-15T10:00:00Z","type":"session.start","data":{"sessionId":"cp1"}}"#.to_string(),
            r#"{"id":"e1","timestamp":"2026-12-15T10:05:00Z","type":"session.shutdown","data":{"accountingSnapshot":{},"modelMetrics":{"gpt-5":{"tokenDetails":{"input":{"tokenCount":100},"cache_read":{"tokenCount":50},"cache_write":{"tokenCount":0},"output":{"tokenCount":20}}}}}}"#.to_string(),
            r#"{"id":"e2","timestamp":"2026-12-15T10:10:00Z","type":"session.shutdown","data":{"accountingSnapshot":{},"modelMetrics":{"gpt-5":{"tokenDetails":{"input":{"tokenCount":160},"cache_read":{"tokenCount":90},"cache_write":{"tokenCount":0},"output":{"tokenCount":35}}}}}}"#.to_string(),
        ];
        write(&dir.path().join("copilot/session-state/cp1/events.jsonl"), &copilot_lines);

        // Gemini: rewritten message ID deduplicated.
        let gemini_lines = [
            r#"{"sessionId":"g1","startTime":"2026-12-15T10:00:00Z"}"#.to_string(),
            r#"{"id":"m1","timestamp":"2026-12-15T10:01:00Z","type":"gemini","model":"gemini-2.5-pro","tokens":{"input":100,"cached":20,"output":10,"total":110}}"#.to_string(),
            r#"{"id":"m1","timestamp":"2026-12-15T10:02:00Z","type":"gemini","model":"gemini-2.5-pro","tokens":{"input":150,"cached":30,"output":25,"total":175}}"#.to_string(),
        ];
        write(&dir.path().join("gemini-cli/tmp/proj/chats/session-1.jsonl"), &gemini_lines);

        // OpenCode: SQLite DB.
        let oc_dir = dir.path().join("share/opencode");
        fs::create_dir_all(&oc_dir).unwrap();
        let conn = rusqlite::Connection::open(oc_dir.join("opencode.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE session (id TEXT PRIMARY KEY, model TEXT, time_created INTEGER, time_updated INTEGER);
             CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT);
             INSERT INTO session VALUES ('oc1', NULL, 1797328800000, 1797328800000);
             INSERT INTO message VALUES ('om1', 'oc1', 1797328800000, 1797328800000, \
             '{\"role\":\"assistant\",\"modelID\":\"deepseek-v4\",\"providerID\":\"opencode\",\"tokens\":{\"input\":210,\"output\":45,\"reasoning\":15,\"cache\":{\"read\":90,\"write\":5}}}');",
        )
        .unwrap();
        drop(conn);

        let sources = vec![
            source("antigravity", "antigravity", vec![dir.path().join("gemini/antigravity-cli/brain")]).unwrap(),
            source("muse", "muse", vec![dir.path().join("share/muse/sessions")]).unwrap(),
            source("kimi", "kimi", vec![dir.path().join("kimi/sessions")]).unwrap(),
            source("copilot", "copilot", vec![dir.path().join("copilot/session-state")]).unwrap(),
            source("gemini", "gemini", vec![dir.path().join("gemini-cli/tmp")]).unwrap(),
            source("opencode", "opencode", vec![oc_dir]).unwrap(),
        ];

        let ledger = TokenLedger::new(dir.path().join("tokens.json"));
        let report = ledger.report(&sources, 1, 0, now);
        assert_eq!(report.agents.len(), 6);
        let by = |id: &str| report.agents.iter().find(|a| a.agent == id).unwrap().tokens;
        assert_eq!(by("antigravity"), Tokens { input: 500, cache_read: 200, cache_write: 0, output: 50 });
        assert_eq!(by("muse"), Tokens { input: 200, cache_read: 100, cache_write: 0, output: 40 });
        assert_eq!(by("kimi"), Tokens { input: 120, cache_read: 80, cache_write: 10, output: 30 });
        assert_eq!(by("copilot"), Tokens { input: 160, cache_read: 90, cache_write: 0, output: 35 });
        assert_eq!(by("gemini"), Tokens { input: 120, cache_read: 30, cache_write: 0, output: 25 });
        assert_eq!(by("opencode"), Tokens { input: 210, cache_read: 90, cache_write: 5, output: 60 });
    }

    #[test]
    fn upsert_updates_time_bucket_and_model_for_existing_key() {
        let mut file = Scanned { agent: "opencode".into(), ..Scanned::default() };
        let mut by_key = HashMap::new();
        let t1 = millis(at("2026-12-14T10:00:00Z")) / 1000;
        let t2 = millis(at("2026-12-15T11:30:00Z")) / 1000;
        upsert_usage(
            &mut file,
            "opencode",
            t1,
            transcript::Usage {
                tokens: Tokens { input: 100, cache_read: 0, cache_write: 0, output: 20 },
                model: None,
                key: Some("session:s1".into()),
            },
            &mut by_key,
        );
        assert_eq!(file.records.len(), 1);
        assert_eq!(file.records[0].0, (t1 / QUARTER) as u32);
        assert_eq!(file.records[0].1, u32::MAX);

        upsert_usage(
            &mut file,
            "opencode",
            t2,
            transcript::Usage {
                tokens: Tokens { input: 350, cache_read: 50, cache_write: 0, output: 80 },
                model: Some("opencode/deepseek-v4".into()),
                key: Some("session:s1".into()),
            },
            &mut by_key,
        );
        assert_eq!(file.records.len(), 1);
        assert_eq!(file.records[0].0, (t2 / QUARTER) as u32);
        assert_eq!(file.models.get(file.records[0].1 as usize).map(String::as_str), Some("opencode/deepseek-v4"));
        assert_eq!(file.records[0].tokens(), Tokens { input: 350, cache_read: 50, cache_write: 0, output: 80 });
    }
}
