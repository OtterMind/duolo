//! What Orca keeps on this computer that Duolo can take over: its projects and which account each agent uses. Read
//! only, whether Orca runs or not. Conversations and memory aren't here: they are the agents' own files, which both
//! apps share.
//!
//! Orca keeps one folder per profile (`profiles/<id>/`), with everything in `profile-state.db`; before that in
//! `orca-data.json`, first in the profile's folder and earlier still in the data folder itself. A field that is
//! missing or of another type is taken as not set: it belongs to another program, which changes it as it likes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use duolo_core::UserError;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;

/// Its name, as in the plugins' `[account].import`.
pub(crate) const NAME: &str = "Orca";
/// Its folder among the desktop apps' data.
pub(crate) const FOLDER: &str = "orca";

/// A project in Orca: a repository or a plain folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OrcaProject {
    pub path: PathBuf,
    /// Added as a plain folder, whatever repository it is in.
    pub plain: bool,
    pub name: Option<String>,
    /// The branch its new worktrees start from, when chosen.
    pub base: Option<String>,
    /// The user's own command for new worktrees (not the one in the repository's `orca.yaml`), when Orca runs it by
    /// itself and it runs here too: Duolo runs it in every new task without asking.
    pub setup: Option<String>,
    /// That command when it isn't.
    pub setup_left: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct OrcaData {
    pub projects: Vec<OrcaProject>,
    /// How many of its projects are on other computers.
    pub remote: usize,
    settings: Value,
}

impl OrcaData {
    /// The account chosen on this computer under the setting `key`: `<key>sByRuntime.host`, in older versions `key`.
    pub(crate) fn chosen_account(&self, key: &str) -> Option<&str> {
        let by_runtime = self.settings.get(format!("{key}sByRuntime")).and_then(|v| v.get("host"));
        text(by_runtime).or_else(|| text(self.settings.get(key)))
    }
}

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty())
}

/// Where the data of the profile in use is.
enum Store {
    Database(PathBuf),
    Json(PathBuf),
}

fn store(dir: &Path) -> Option<Store> {
    let index = std::fs::read(dir.join("orca-profile-index.json")).ok();
    let index: Option<Value> = index.and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let active = text(index.as_ref().and_then(|index| index.get("activeProfileId")));
    // Only ever a folder's name: it is joined to a path.
    let active = active.filter(|id| id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    let profile = dir.join("profiles").join(active.unwrap_or("local-default"));
    let database = profile.join("profile-state.db");
    if database.is_file() {
        return Some(Store::Database(database));
    }
    [profile, dir.to_path_buf()].into_iter().map(|d| d.join("orca-data.json")).find(|f| f.is_file()).map(Store::Json)
}

/// Whether Orca was used here. Looks for its files without reading its data.
pub(crate) fn is_there(dir: &Path) -> bool {
    store(dir).is_some()
}

/// What Orca keeps in its data folder `dir`; None when it was never used here.
pub(crate) fn read(dir: &Path) -> Result<Option<OrcaData>> {
    let Some(store) = store(dir) else { return Ok(None) };
    let (repos, settings) = match &store {
        Store::Database(path) => from_database(path),
        Store::Json(path) => from_json(path),
    }
    .map_err(|err| {
        eprintln!("cannot read Orca's data: {err:#}");
        duolo_core::errors::failed("orca.read", &err);
        UserError::OrcaUnreadable
    })?;
    let mut data = OrcaData { settings, ..Default::default() };
    let repos = match repos {
        Value::Array(repos) => repos,
        Value::Object(repos) => repos.into_iter().map(|(_, repo)| repo).collect(),
        _ => Vec::new(),
    };
    for repo in &repos {
        let on_host = text(repo.get("executionHostId")).is_some_and(|host| host != "local");
        if on_host || text(repo.get("connectionId")).is_some() {
            data.remote += 1;
            continue;
        }
        let Some(path) = text(repo.get("path")).map(PathBuf::from).filter(|path| path.is_absolute()) else { continue };
        let setup = text(repo.pointer("/hookSettings/scripts/setup")).map(String::from);
        let taken = setup.as_deref().is_some_and(|command| runs_by_itself(repo) && runs_in_duolo(command));
        let (setup, setup_left) = if taken { (setup, None) } else { (None, setup) };
        data.projects.push(OrcaProject {
            path: duolo_core::paths::native(path),
            plain: text(repo.get("kind")) == Some("folder"),
            name: text(repo.get("displayName")).map(String::from),
            base: text(repo.get("worktreeBaseRef")).map(String::from),
            setup,
            setup_left,
        });
    }
    Ok(Some(data))
}

/// Whether Orca runs the user's own setup command in a new worktree without being told to: it may be set to ask or to
/// skip it, or to run only the repository's.
fn runs_by_itself(repo: &Value) -> bool {
    let set = |key: &str| text(repo.pointer(&format!("/hookSettings/{key}")));
    set("setupRunPolicy").is_none_or(|policy| policy == "run-by-default")
        && set("commandSourcePolicy").is_none_or(|source| matches!(source, "local-only" | "run-both"))
}

/// A command that uses what only Orca sets (`$ORCA_ROOT_PATH`) would do something else here, such as copying from `/`.
fn runs_in_duolo(command: &str) -> bool {
    !command.contains("ORCA_")
}

fn from_database(path: &Path) -> Result<(Value, Value)> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    // Orca may be writing to it.
    db.busy_timeout(Duration::from_secs(2))?;
    let mut query = db.prepare("SELECT payload FROM profile_state_documents WHERE domain = ?1")?;
    let mut document = |domain: &str| -> Result<Value> {
        let found: Option<String> = query.query_row([domain], |row| row.get(0)).optional()?;
        found.map_or(Ok(Value::Null), |text| serde_json::from_str(&text).with_context(|| format!("its {domain}")))
    };
    Ok((document("repos")?, document("settings")?))
}

fn from_json(path: &Path) -> Result<(Value, Value)> {
    let mut data: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    let mut take = |key: &str| data.get_mut(key).map(Value::take).unwrap_or_default();
    Ok((take("repos"), take("settings")))
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;

    /// Orca's data as version 1.4 keeps it.
    pub(crate) fn write_database(dir: &Path, repos: &Value, settings: &Value) {
        let profile = dir.join("profiles").join("work-1");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(dir.join("orca-profile-index.json"), r#"{"schemaVersion":1,"activeProfileId":"work-1"}"#)
            .unwrap();
        let db = Connection::open(profile.join("profile-state.db")).unwrap();
        db.pragma_update(None, "journal_mode", "WAL").unwrap();
        db.execute_batch(
            "CREATE TABLE profile_state_documents (domain TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL,
             domain_version INTEGER NOT NULL, revision INTEGER NOT NULL, updated_at INTEGER NOT NULL,
             content_hash TEXT NOT NULL)",
        )
        .unwrap();
        for (domain, payload) in [("repos", repos), ("settings", settings)] {
            db.execute(
                "INSERT INTO profile_state_documents VALUES (?1, ?2, 1, 1, 0, '')",
                [domain, &payload.to_string()],
            )
            .unwrap();
        }
    }

    fn here(name: &str) -> PathBuf {
        std::env::temp_dir().join(name)
    }

    #[test]
    fn reads_the_profile_in_use_and_leaves_out_other_computers() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_there(dir.path()) && read(dir.path()).unwrap().is_none());
        let repos = json!([
            {"path": here("shop"), "displayName": "Shop", "kind": "git", "worktreeBaseRef": "origin/dev",
             "hookSettings": {"scripts": {"setup": "pnpm install\n", "archive": ""}}},
            {"path": here("docs"), "displayName": "", "kind": "folder", "executionHostId": "local", "connectionId": null,
             "hookSettings": {"scripts": {"setup": "cp $ORCA_ROOT_PATH/.env .env"}}},
            {"path": "/srv/api", "connectionId": "ssh-1"},
            {"path": "/srv/web", "executionHostId": "ssh:box"},
            {"path": "relative"},
            {"displayName": 7},
        ]);
        let settings =
            json!({"activeToyId": "old", "activeToyIdsByRuntime": {"host": "acc-2", "wsl": {}}, "otherId": "acc-1"});
        write_database(dir.path(), &repos, &settings);

        assert!(is_there(dir.path()));
        let data = read(dir.path()).unwrap().unwrap();
        assert_eq!(data.remote, 2);
        let shop = OrcaProject {
            path: here("shop"),
            plain: false,
            name: Some("Shop".into()),
            base: Some("origin/dev".into()),
            setup: Some("pnpm install".into()),
            setup_left: None,
        };
        let left = Some("cp $ORCA_ROOT_PATH/.env .env".into());
        let docs =
            OrcaProject { path: here("docs"), plain: true, name: None, base: None, setup: None, setup_left: left };
        assert_eq!(data.projects, [shop, docs]);
        assert_eq!(data.chosen_account("activeToyId"), Some("acc-2"));
        assert_eq!(data.chosen_account("otherId"), Some("acc-1"));
        assert_eq!(data.chosen_account("missing"), None);
    }

    /// Duolo runs a project's setup command in every new task: one Orca asks about or skips is not taken over.
    #[test]
    fn a_setup_command_orca_does_not_run_by_itself_is_left() {
        let taken = |settings: Value| {
            let dir = tempfile::tempdir().unwrap();
            let mut settings = settings;
            settings["scripts"] = json!({"setup": "reset-db"});
            write_database(dir.path(), &json!([{"path": here("shop"), "hookSettings": settings}]), &json!({}));
            let data = read(dir.path()).unwrap().unwrap();
            let project = data.projects[0].clone();
            assert_eq!(project.setup.clone().or(project.setup_left).as_deref(), Some("reset-db"));
            project.setup.is_some()
        };
        assert!(taken(json!({})));
        assert!(taken(json!({"setupRunPolicy": "run-by-default", "commandSourcePolicy": "run-both"})));
        assert!(taken(json!({"commandSourcePolicy": "local-only"})));
        for policy in ["ask", "skip-by-default", "one of a later version"] {
            assert!(!taken(json!({"setupRunPolicy": policy})), "{policy}");
        }
        assert!(!taken(json!({"commandSourcePolicy": "shared-only"})));
    }

    #[test]
    fn reads_the_files_older_versions_kept() {
        let dir = tempfile::tempdir().unwrap();
        let data = |name: &str| json!({"repos": [{"path": here(name)}], "settings": {"id": name}}).to_string();
        std::fs::write(dir.path().join("orca-data.json"), data("first")).unwrap();
        let read = || super::read(dir.path()).unwrap().unwrap();
        assert_eq!(read().projects[0].path, here("first"));
        // Then one a profile, also named by an index that can't be trusted with a path.
        std::fs::write(dir.path().join("orca-profile-index.json"), r#"{"activeProfileId":"../.."}"#).unwrap();
        let profile = dir.path().join("profiles/local-default");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("orca-data.json"), data("second")).unwrap();
        assert_eq!(read().projects[0].path, here("second"));
        assert_eq!(read().chosen_account("id"), Some("second"));
    }

    #[test]
    fn data_it_cannot_read_is_said() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("orca-data.json"), "{").unwrap();
        let err = read(dir.path()).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::OrcaUnreadable));
    }
}
