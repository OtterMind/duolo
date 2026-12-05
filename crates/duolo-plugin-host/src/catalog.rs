//! Plugin catalogs: an `index.json` listing plugins and the reviewed commit of each (docs/plugin-design.md,
//! "Installing and distributing"). The official one is a public repository where adding a plugin is a pull
//! request; teams can add their own in settings (`Settings::plugin_catalogs`).
//!
//! The client only downloads the index and searches it locally; installing clones the listed repository at the
//! listed commit ([`crate::install`]). Indexes are cached in `~/.duolo/cache/catalogs/`, so searching works
//! offline with what was fetched last.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use duolo_core::text::now_secs;
use duolo_core::{Paths, UserError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The index format this version reads.
pub const SCHEMA: u32 = 1;

/// How long a fetched index is used before fetching again.
pub const MAX_AGE_SECS: u64 = 6 * 3600;

/// An index is a list of short entries; anything bigger is not one.
const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;

/// A catalog's `index.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Index {
    pub schema: u32,
    pub plugins: Vec<Entry>,
}

/// One plugin in a catalog. Everything but `id` and `repo` is optional, so an index written for a newer Duolo
/// still reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub id: String,
    pub name: String,
    /// In English.
    pub description: String,
    /// The description in other languages, by language code (`zh-CN`, `ja`…).
    pub descriptions: std::collections::BTreeMap<String, String>,
    pub version: String,
    /// The git repository to clone.
    pub repo: String,
    /// The reviewed commit (or tag) to install.
    pub rev: Option<String>,
    pub author: String,
    pub homepage: Option<String>,
    pub tags: Vec<String>,
    /// `data` or `program`, as in the manifest.
    pub execution: String,
    /// What it asks for, as in the manifest; shown before installing. The installed manifest is what counts.
    pub capabilities: Vec<String>,
    /// A name from the shared icon set.
    pub icon: Option<String>,
}

impl Entry {
    /// The description in the current language, falling back to English.
    pub fn localized_description(&self) -> &str {
        self.descriptions.get(duolo_core::i18n::locale()).unwrap_or(&self.description)
    }
}

/// An entry with the catalog it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub catalog: String,
    pub entry: Entry,
}

/// What the catalogs hold right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalogs {
    pub entries: Vec<Listed>,
    /// Catalogs that could not be fetched, with why; their cached copy is used when there is one.
    pub errors: Vec<(String, String)>,
    /// When the oldest index in use was fetched, Unix seconds; `None` when nothing was ever fetched.
    pub fetched_at: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Cached {
    url: String,
    fetched_at: u64,
    index: Index,
}

fn cache_file(paths: &Paths, url: &str) -> PathBuf {
    let hash = Sha256::digest(url.as_bytes());
    let name: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    paths.root().join("cache").join("catalogs").join(format!("{name}.json"))
}

fn cached(paths: &Paths, url: &str) -> Option<Cached> {
    duolo_core::store::load_json::<Cached>(&cache_file(paths, url)).ok().filter(|c| c.url == url)
}

/// Downloads an index, trying [`mirror`] when the address itself can't be reached.
fn download(url: &str) -> Result<Index, String> {
    match (download_from(url), mirror(url)) {
        (Err(err), Some(other)) => download_from(&other).map_err(|again| format!("{err}; {other}: {again}")),
        (result, _) => result,
    }
}

/// The jsDelivr copy of a file on `raw.githubusercontent.com`, which some networks can't reach. jsDelivr may lag
/// behind by a few hours, which is fine for an index.
fn mirror(url: &str) -> Option<String> {
    let path = url.strip_prefix("https://raw.githubusercontent.com/")?;
    let mut parts = path.splitn(4, '/');
    let (owner, repo, branch, file) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let usable = [owner, repo, branch, file].iter().all(|p| !p.is_empty());
    usable.then(|| format!("https://cdn.jsdelivr.net/gh/{owner}/{repo}@{branch}/{file}"))
}

/// Downloads an index: `http(s)://` over the network, anything else as a local file (a team's catalog checked
/// out somewhere, tests).
fn download_from(url: &str) -> Result<Index, String> {
    let text = if url.starts_with("https://") || url.starts_with("http://") {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent("duolo")
            .build()
            .into();
        let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
        response.body_mut().with_config().limit(MAX_INDEX_BYTES).read_to_string().map_err(|e| e.to_string())?
    } else {
        let path = Path::new(url.strip_prefix("file://").unwrap_or(url));
        let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        if size > MAX_INDEX_BYTES {
            return Err(format!("larger than {} MB", MAX_INDEX_BYTES >> 20));
        }
        std::fs::read_to_string(path).map_err(|e| e.to_string())?
    };
    let index: Index = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if index.schema > SCHEMA {
        return Err(format!("written for a newer Duolo (schema {})", index.schema));
    }
    Ok(index)
}

/// The entries of every catalog in `urls`. Fetches an index when `refresh` is set or the cached one is older
/// than [`MAX_AGE_SECS`]; a catalog that can't be fetched falls back to its cached copy. Downloads, so never
/// call it while holding a lock.
pub fn load(paths: &Paths, urls: &[String], refresh: bool) -> Catalogs {
    let now = now_secs();
    let mut out = Catalogs::default();
    for url in urls {
        let mut current = cached(paths, url);
        let stale = current.as_ref().is_none_or(|c| now.saturating_sub(c.fetched_at) >= MAX_AGE_SECS);
        if refresh || stale {
            match download(url) {
                Ok(index) => {
                    let fresh = Cached { url: url.clone(), fetched_at: now, index };
                    if let Err(err) = duolo_core::store::save_json(&cache_file(paths, url), &fresh) {
                        eprintln!("cannot cache the plugin catalog {url}: {err:#}");
                    }
                    current = Some(fresh);
                }
                Err(err) => out.errors.push((url.clone(), err)),
            }
        }
        let Some(current) = current else { continue };
        out.fetched_at = Some(out.fetched_at.map_or(current.fetched_at, |at| at.min(current.fetched_at)));
        for entry in current.index.plugins {
            // A malformed entry is skipped rather than failing the whole catalog; the first catalog listing an id wins.
            let usable = duolo_plugin_api::manifest::valid_plugin_id(&entry.id) && !entry.repo.is_empty();
            if usable && !out.entries.iter().any(|l| l.entry.id == entry.id) {
                out.entries.push(Listed { catalog: url.clone(), entry });
            }
        }
    }
    out
}

/// [`load`] with the catalogs set in settings (`Settings::plugin_catalogs`).
pub fn from_settings(paths: &Paths, refresh: bool) -> Catalogs {
    let urls = duolo_core::Settings::load(&paths.settings_file()).unwrap_or_default().plugin_catalogs();
    load(paths, &urls, refresh)
}

impl Catalogs {
    /// Entries matching `query` (words, any case), best first: a match in the id or name beats one in the tags,
    /// which beats one in the description. Every word has to match somewhere. An empty query lists everything
    /// by name.
    pub fn search(&self, query: &str) -> Vec<&Listed> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut found: Vec<(u32, &Listed)> = self
            .entries
            .iter()
            .filter_map(|listed| {
                let e = &listed.entry;
                let head = format!("{} {}", e.id, e.name).to_lowercase();
                let tags = e.tags.join(" ").to_lowercase();
                let body = format!("{} {}", e.description, e.localized_description()).to_lowercase();
                let mut score = 0;
                for word in &words {
                    score += if head.contains(word.as_str()) {
                        4
                    } else if tags.contains(word.as_str()) {
                        2
                    } else if body.contains(word.as_str()) {
                        1
                    } else {
                        return None;
                    };
                }
                Some((score, listed))
            })
            .collect();
        found.sort_by(|a, b| {
            b.0.cmp(&a.0).then_with(|| a.1.entry.name.to_lowercase().cmp(&b.1.entry.name.to_lowercase()))
        });
        found.into_iter().map(|(_, listed)| listed).collect()
    }

    pub fn find(&self, id: &str) -> Option<&Listed> {
        self.entries.iter().find(|l| l.entry.id == id)
    }
}

/// Installs a catalog plugin at its listed revision. Downloads, so never call it while holding a lock.
pub fn install(paths: &Paths, catalogs: &Catalogs, id: &str) -> Result<crate::install::Installed> {
    let listed = catalogs.find(id).ok_or_else(|| UserError::PluginNotInCatalog { plugin: id.into() })?;
    let entry = &listed.entry;
    crate::install::install(paths, &entry.repo, entry.rev.as_deref(), Some(&listed.catalog))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str, tags: &[&str], description: &str) -> Entry {
        Entry {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            repo: format!("https://example.com/{id}.git"),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            ..Entry::default()
        }
    }

    fn write_index(path: &Path, plugins: Vec<Entry>) {
        std::fs::write(path, serde_json::to_string(&Index { schema: 1, plugins }).unwrap()).unwrap();
    }

    #[test]
    fn loads_caches_and_falls_back_when_a_catalog_is_gone() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::at(home.path().join(".duolo"));
        let index = home.path().join("index.json");
        let bad = Entry { repo: String::new(), ..entry("acme.norepo", "No repo", &[], "") };
        write_index(&index, vec![entry("acme.feishu", "Feishu", &["chat"], "Messages"), bad]);
        let url = index.to_string_lossy().into_owned();
        let other = home.path().join("team.json");
        write_index(&other, vec![entry("acme.feishu", "Shadowed", &[], ""), entry("team.deploy", "Deploy", &[], "")]);
        let urls = [url.clone(), other.to_string_lossy().into_owned()];
        let loaded = load(&paths, &urls, false);
        let ids: Vec<&str> = loaded.entries.iter().map(|l| l.entry.id.as_str()).collect();
        assert_eq!(ids, ["acme.feishu", "team.deploy"], "malformed entries are skipped and the first catalog wins");
        assert_eq!(loaded.find("acme.feishu").unwrap().entry.name, "Feishu");
        assert!(loaded.errors.is_empty() && loaded.fetched_at.is_some());

        std::fs::remove_file(&index).unwrap();
        let offline = load(&paths, &urls, true);
        assert_eq!(offline.errors.len(), 1);
        assert_eq!(offline.entries.len(), 2, "the cached copy is still searchable");

        std::fs::write(&index, r#"{"schema": 2, "plugins": []}"#).unwrap();
        assert!(load(&paths, &urls[..1], true).errors[0].1.contains("newer"));
    }

    #[test]
    fn github_raw_files_have_a_mirror() {
        assert_eq!(
            mirror("https://raw.githubusercontent.com/OtterMind/duolo-plugins/main/index.json").as_deref(),
            Some("https://cdn.jsdelivr.net/gh/OtterMind/duolo-plugins@main/index.json")
        );
        assert_eq!(mirror("https://example.com/index.json"), None);
        assert_eq!(mirror("https://raw.githubusercontent.com/a/b/main"), None);
    }

    #[test]
    fn search_ranks_names_over_tags_over_descriptions() {
        let catalogs = Catalogs {
            entries: vec![
                entry("acme.notes", "Notes", &["slack"], "Keep notes"),
                entry("acme.slack", "Slack", &[], "Post to a channel"),
                entry("acme.mail", "Mail", &[], "Like slack, but email"),
            ]
            .into_iter()
            .map(|entry| Listed { catalog: "c".into(), entry })
            .collect(),
            ..Catalogs::default()
        };
        let ids = |q: &str| catalogs.search(q).iter().map(|l| l.entry.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids("SLACK"), ["acme.slack", "acme.notes", "acme.mail"]);
        assert_eq!(ids("slack email"), ["acme.mail"]);
        assert_eq!(ids(""), ["acme.mail", "acme.notes", "acme.slack"]);
        assert!(ids("nothing").is_empty());
    }
}
