//! What a browser may ask a host for (`duolo serve --web`, docs/design/web-client.md): the commands the desktop's
//! remote hosts answer too, less those that are the desktop's business ([`REFUSED`]), and a few the desktop app runs in
//! its own process instead. To a browser the server is "this computer".

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use anyhow::Result;
use base64::Engine as _;
use duolo_core::{AgentKey, Settings, Surface, TaskId, UserError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::commands::{self, host_commands};
use crate::view::{self, CheckView, DocumentText, DocumentView, Preview};
use crate::HostState;

/// Commands of [`commands::METHODS`] a browser has no use for or mustn't have. Every other one is in [`ALLOWED`]; a
/// new command is refused until it is put in one of them.
pub const REFUSED: &[&str] = &[
    "wsl_mounted_folder",
    "wsl_drive_mounts",
    "take_error_reports",
    // For the whole host, a desktop's agents too: a browser words things in its own language itself.
    "set_locale",
    "prepare_restart",
    "phone_overview",
    "phone_events",
    "phone_review",
    "phone_review_round",
    "phone_execute",
    "phone_created_by",
    "phone_creation_result",
    "phone_repo_branches",
    // API keys are put into the host's credential store from the desktop.
    "set_usage_keys",
    // Follows the agent opened in the setup dialog, which a browser doesn't have.
    "limit_reset_used",
    "account_signed_in",
    // Answered by the browser's own watch of the terminal (`serve::Server::handle_viewer`).
    "write",
    "resize",
];

pub const ALLOWED: &[&str] = &[
    "scratch_project",
    "keep_as_project",
    "add_project",
    "move_project",
    "task_events",
    "execute",
    "rename_branch",
    "set_base",
    "task_branches",
    "rename_task",
    "project_repos",
    "add_existing_repo",
    "set_repo_base",
    "remove_project_repo",
    "add_repo",
    "set_project_setup",
    "setup_preview",
    "branches",
    "fetch_branches",
    "direct_branch",
    "review_bases",
    "discover_repos",
    "folder_repos",
    "projects_home",
    "agent_plugins",
    "agent_checks",
    "agent_icon",
    "add_agent",
    "acp_registry",
    "add_acp_agent",
    "remove_agent",
    "agent_accounts",
    "choose_account",
    "reset_usage_limit",
    "remove_account",
    "rename_account",
    "pause_account",
    "order_accounts",
    "removed_accounts",
    "restore_accounts",
    "account_usage",
    "token_usage",
    "agent_usage",
    "voice_source",
    "save_paste",
    "fetch_document",
    "put_image",
    "create_project_folder",
    "name_task",
    "close_task",
    "remove_project",
    "save_automation",
    "remove_automation",
    "set_automation_enabled",
    "run_automation",
    "preview_schedule",
    "start_agent",
    "set_surface",
    "set_task_permission",
    "set_task_model",
    "open_model_menu",
    "start_reviewer",
    "switch_writer",
    "resume_earlier_session",
    "restart_agent",
    "chat_sign_in",
    "chat_new_session",
    "set_task_account",
    "follow_chosen_account",
    "agent_models",
    "create_task",
    "history_agents",
    "session_history",
    "import_session",
    "orca_found",
    "orca_scan",
    "orca_import",
    "session_preview",
    "resume_command",
    "first_start_pending",
    "unrecorded_turns",
    "fork_task",
    "open_shell",
    "open_launch_shell",
    "close_shell",
    "set_reviewer",
    "start_review",
    "start_self_review",
    "cancel_review",
    "send_findings",
    "decide_finding",
    "newline",
    "flush_queued",
    "clear_queued",
    "withdraw_waiting",
    "move_waiting",
    "chat_commands",
    "tool_detail",
    "stop_background",
    "rewind_points",
    "rewind_chat",
    "send_waiting_now",
    "send_chat_context",
    "insert_context",
    "send_text",
    "send_dictated",
    "diff_stat",
    "task_changes",
    "file_diff",
    "task_files",
    "send_comments",
    "merge_task",
    "push_merge",
    "merge_check",
    "task_pull_requests",
    "hosting_check",
    "hosted_review",
    "pr_target",
    "create_pr",
    "lan_status",
    "lan_set_enabled",
    "lan_update_profile",
    "lan_create_invite",
    "lan_redeem_invite",
    "lan_request_pair",
    "lan_respond_pair",
    "lan_update_peer_addr",
    "lan_unpair",
    "lan_send_message",
    "lan_send_file",
    "lan_investigate_exchange",
    "lan_send_draft_reply",
    "lan_dismiss_exchange",
];

pub fn allowed(method: &str) -> bool {
    ALLOWED.contains(&method) || METHODS.contains(&method)
}

/// The largest picture shown in the side panel.
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
/// The most entries of a folder the picker gets.
const MAX_ENTRIES: usize = 2000;

#[derive(Debug, Serialize)]
pub struct AgentDefaults {
    writer: String,
    reviewer: String,
    surface: Surface,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    version: String,
    data_dir: String,
    config_file: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageView {
    dir: String,
    is_default: bool,
}

/// A folder as the picker shows it.
#[derive(Debug, Serialize)]
pub struct FolderView {
    path: String,
    parent: Option<String>,
    folders: Vec<String>,
    files: Vec<String>,
    /// More than [`MAX_ENTRIES`]: the rest is left out.
    more: bool,
}

fn settings(host: &HostState) -> Settings {
    Settings::load(&host.paths().settings_file()).unwrap_or_default()
}

fn update(host: &HostState, change: impl FnOnce(&mut Settings)) -> Result<()> {
    Settings::update(&host.paths().settings_file(), change)?;
    Ok(())
}

host_commands! {
    fn environment(host) -> Vec<CheckView> {
        host.refresh_packages();
        let (config, agents, accounts) = {
            let engine = host.engine();
            (engine.config().clone(), engine.available_agents(), engine.chosen_accounts())
        };
        crate::agent_path::refresh_quick();
        Ok(duolo_engine::check_environment(&config, &agents, &accounts.read()).into_iter().map(Into::into).collect())
    }

    fn agent_defaults(host) -> AgentDefaults {
        let engine = host.engine();
        Ok(AgentDefaults {
            writer: engine.default_writer().0,
            reviewer: engine.default_reviewer().0,
            surface: engine.default_surface(),
        })
    }

    fn set_default_reviewer(host, agent: String) -> () {
        host.engine().set_default_reviewer(duolo_core::AgentKind(agent))
    }

    fn set_default_surface(host, surface: Surface) -> () {
        host.engine().set_default_surface(surface);
        Ok(())
    }

    /// The built-in plugins that are on: the page shows an agent, for one, only while its plugin is.
    fn enabled_builtins(host) -> Vec<String> {
        let builtins = host.builtins.get().ok_or_else(|| anyhow::anyhow!("no plugins here"))?;
        let registry = duolo_plugin_host::Registry::load(host.paths(), builtins);
        Ok(crate::plugins::enabled_builtins(&registry).into_iter().collect())
    }

    /// The themes, and the one chosen on this host; a browser's own choice is kept in the browser.
    fn appearance(host) -> view::AppearanceView {
        let builtins = host.builtins.get().ok_or_else(|| anyhow::anyhow!("no themes here"))?;
        let registry = duolo_plugin_host::Registry::load(host.paths(), builtins);
        Ok(view::appearance(host.paths(), &registry))
    }

    fn app_info(host) -> AppInfo {
        Ok(AppInfo {
            version: duolo_core::build().to_string(),
            data_dir: host.paths().root().display().to_string(),
            config_file: host.paths().config_file().display().to_string(),
        })
    }

    fn storage_location(host) -> StorageView {
        let chosen = host.paths().storage_dir();
        let is_default = chosen.is_none();
        let dir = chosen.unwrap_or_else(duolo_core::process::default_projects_dir);
        Ok(StorageView { dir: dir.display().to_string(), is_default })
    }

    fn worktree_for_new_tasks(host) -> bool {
        Ok(settings(host).worktree_for_new_tasks())
    }

    fn set_worktree_for_new_tasks(host, on: bool) -> () {
        update(host, |s| s.worktree_for_new_tasks = Some(on))
    }

    fn projects_by_recent(host) -> bool {
        Ok(settings(host).projects_by_recent())
    }

    fn set_projects_by_recent(host, on: bool) -> () {
        Settings::update(&host.paths().settings_file(), |s| s.projects_by_recent = Some(on))?;
        host.projects_by_recent.store(on, Ordering::Relaxed);
        Ok(())
    }

    fn task_toolbar(host) -> duolo_core::TaskToolbar {
        Ok(settings(host).task_toolbar.normalized())
    }

    fn set_task_toolbar(host, toolbar: duolo_core::TaskToolbar) -> () {
        update(host, |s| s.task_toolbar = toolbar.normalized())
    }

    fn launch_settings(host) -> view::LaunchSettingsView {
        Ok(settings(host).into())
    }

    fn set_launch_settings(host, settings: view::LaunchSettingsView) -> () {
        update(host, |s| {
            s.permission = Some(settings.permission);
            s.agent_permissions = settings.agent_permissions;
            s.agent_args = settings.agent_args.into_iter().filter(|(_, args)| !args.trim().is_empty()).collect();
            s.agent_env = settings.agent_env.into_iter().filter(|(_, env)| !env.is_empty()).collect();
        })
    }

    fn auto_switch_account(host) -> Option<bool> {
        Ok(host.engine().auto_switch_account())
    }

    fn set_auto_switch_account(host, on: bool) -> () {
        host.engine().set_auto_switch_account(on)
    }

    fn fresh_session_on_switch(host) -> bool {
        Ok(host.engine().fresh_session_on_switch())
    }

    fn set_fresh_session_on_switch(host, on: bool) -> () {
        host.engine().set_fresh_session_on_switch(on)
    }

    fn github_repos(_host) -> Vec<duolo_git::AccountRepo> {
        duolo_git::account_repos()
    }

    /// An image for a message, sent by the browser.
    fn save_image(host, data: String) -> duolo_core::Image {
        let data = base64::engine::general_purpose::STANDARD.decode(data).map_err(|_| UserError::ImageUnavailable)?;
        duolo_engine::attachments::save_image(host.paths(), &data)
    }

    /// The same, of a file on this host.
    fn save_image_file(host, path: String) -> duolo_core::Image {
        let data = duolo_engine::attachments::read_image_file(Path::new(&path))?;
        duolo_engine::attachments::save_image(host.paths(), &data)
    }

    fn discard_image(host, id: String) -> () {
        duolo_engine::ops::discard_image(&host.engine, &id);
        Ok(())
    }

    /// The folders and files in `path` (the home folder when none is given), for the picker.
    fn list_folder(_host, path: Option<String>) -> FolderView {
        let home = duolo_core::process::home_dir();
        list_folder_at(&match path.as_deref() {
            None | Some("~") => home,
            // An absolute path stays what it is.
            Some(path) => home.join(path.strip_prefix("~/").unwrap_or(path)),
        })
    }

    /// The version of a file `view_document` showed as it is now, null when it is gone. `path` is that view's.
    fn document_version(_host, path: String, worktree: String) -> Option<String> {
        Ok(Path::new(&worktree).join(path).metadata().ok().filter(|m| m.is_file()).map(|m| version_of(&m)))
    }

    /// A file for the side panel, read only. `path` is taken as an agent wrote it from `cwd`, else from where the
    /// terminal it was printed in is, else from the task's folder; or, with `exact`, as a file's own in that.
    fn view_document(
        host,
        path: String,
        worktree: String,
        cwd: Option<String>,
        task: Option<u64>,
        agent: Option<u32>,
        line: Option<usize>,
        exact: Option<bool>,
    ) -> DocumentView {
        let terminal = || {
            let key = AgentKey { task: TaskId(task?), agent: agent? };
            let pid = host.engine().session(key)?.pid()?;
            duolo_engine::terminal_directory(pid)
        };
        let base = match exact {
            Some(true) => None,
            _ => cwd.map(PathBuf::from).or_else(terminal),
        };
        let base = base.unwrap_or_else(|| PathBuf::from(&worktree));
        let file = match path.strip_prefix("~/") {
            Some(rest) if exact != Some(true) => duolo_core::process::home_dir().join(rest),
            _ => base.join(&path),
        };
        document(&file, Path::new(&worktree), line).map_err(|err| match err.kind() {
            std::io::ErrorKind::PermissionDenied => {
                UserError::ProjectAccessDenied { path: file.display().to_string() }.into()
            }
            _ => UserError::CannotOpenFile { path }.into(),
        })
    }
}

fn list_folder_at(path: &Path) -> Result<FolderView> {
    let shown = path.display().to_string();
    let read = |err: std::io::Error| match err.kind() {
        std::io::ErrorKind::PermissionDenied => UserError::ProjectAccessDenied { path: shown.clone() },
        _ => UserError::NotAFolder { path: shown.clone() },
    };
    let path = path.canonicalize().map_err(read)?;
    let (mut folders, mut files, mut more) = (Vec::new(), Vec::new(), false);
    for entry in std::fs::read_dir(&path).map_err(read)?.flatten() {
        if folders.len() + files.len() >= MAX_ENTRIES {
            more = true;
            break;
        }
        // A name that isn't text couldn't be asked for again.
        let Ok(name) = entry.file_name().into_string() else { continue };
        // Of where a link leads.
        if entry.path().is_dir() {
            folders.push(name);
        } else {
            files.push(name);
        }
    }
    folders.sort_by_key(|name| name.to_lowercase());
    files.sort_by_key(|name| name.to_lowercase());
    Ok(FolderView {
        parent: path.parent().map(|p| p.display().to_string()),
        path: path.display().to_string(),
        folders,
        files,
        more,
    })
}

fn version_of(meta: &std::fs::Metadata) -> String {
    let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
    format!("{modified:x}-{:x}", meta.len())
}

fn document(file: &Path, worktree: &Path, line: Option<usize>) -> std::io::Result<DocumentView> {
    let file = file.canonicalize()?;
    let worktree = worktree.canonicalize().ok();
    let relative = worktree.as_deref().and_then(|dir| file.strip_prefix(dir).ok());
    let mut view = DocumentView {
        path: relative.unwrap_or(&file).to_string_lossy().into_owned(),
        text: None,
        preview: None,
        token: None,
        file: None,
        page: None,
        version: String::new(),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Ok(view);
    }
    view.version = version_of(&meta);
    let extension = file.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    let picture = picture_type(&file).is_some();
    if !picture || extension == "svg" {
        let text = if extension == "rtf" { None } else { duolo_engine::ops::read_text(&file, line)? };
        view.text = text.map(|t| DocumentText {
            content: t.content,
            first_line: t.first_line,
            shown_lines: t.shown_lines,
            total_lines: t.total_lines,
            truncated: t.truncated,
        });
    }
    // An HTML page is shown as its text: a page an agent wrote isn't served from where Duolo itself is.
    view.preview = match extension.as_str() {
        "md" | "markdown" | "mdx" if view.text.is_some() => Some(Preview::Markdown),
        _ if picture && meta.len() <= MAX_IMAGE_BYTES => Some(Preview::Image),
        _ => None,
    };
    if view.preview.is_some() {
        // Pictures a page refers to are found in the task's folder; next to any other file.
        let (folder, name) = match (&worktree, relative) {
            (Some(dir), Some(name)) => (Some(dir.as_path()), Some(name.as_os_str())),
            _ => (file.parent(), file.file_name()),
        };
        if let (Some(folder), Some(name)) = (folder, name) {
            view.token = Some(folder_token(folder));
            view.file = Some(name.to_string_lossy().into_owned());
        }
    }
    Ok(view)
}

/// Names a folder in the address of a picture in it. Whoever has the ticket in front of it may read any file here
/// anyway (`crate::web`), so it needn't be kept nor secret.
fn folder_token(folder: &Path) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(folder.to_string_lossy().as_bytes())
}

/// The picture at `file` in the folder `token` names, and its type; nothing else is served that way.
pub fn picture(token: &str, file: &str) -> Option<(PathBuf, &'static str)> {
    let folder = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(token).ok()?;
    let folder = PathBuf::from(String::from_utf8(folder).ok()?);
    let path = duolo_plugin_host::files::inside(&folder, file).ok()?;
    // Of the file itself: a link `logo.png` can point at anything.
    let mime = picture_type(&path)?;
    path.metadata().is_ok_and(|m| m.len() <= MAX_IMAGE_BYTES).then_some((path, mime))
}

fn picture_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match extension.as_str() {
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        _ => Some(duolo_plugin_host::files::content_type(path)).filter(|mime| mime.starts_with("image/")),
    }
}

/// Clones for the UI's `clone_project`, `clone_into_group` and `clone_repo`, telling `progress` how far it is; `None`
/// when `method` is none of them. Setting `cancel` ends it.
pub fn clone(
    host: &HostState,
    method: &str,
    params: &Value,
    cancel: &AtomicBool,
    progress: impl FnMut(Value),
) -> Option<Result<Value>> {
    #[derive(Deserialize)]
    struct Args {
        url: String,
        #[serde(default)]
        group: String,
        #[serde(default)]
        project: String,
    }
    if !["clone_project", "clone_into_group", "clone_repo"].contains(&method) {
        return None;
    }
    let work = || -> Result<Value> {
        let Args { url, group, project } = serde_json::from_value(params.clone())?;
        let url = url.trim();
        let name = duolo_git::repo_name_from_url(url)
            .filter(|_| (url.contains('/') || url.contains(':')) && !url.starts_with('-'))
            .ok_or_else(|| UserError::InvalidCloneUrl { url: url.to_string() })?;
        let home = commands::projects_dir();
        match method {
            "clone_project" => {
                duolo_core::storage::make_dir(&home)?;
                let dest = home.join(&name);
                clone_to(url, &dest, cancel, progress)?;
                Ok(json!(duolo_engine::ops::add_cloned_project(&host.engine, &dest)?.0))
            }
            "clone_into_group" => {
                let group = group.trim();
                if group.is_empty() || group.contains(['/', '\\']) || group == "." || group == ".." {
                    return Err(UserError::NotAFolder { path: group.to_string() }.into());
                }
                let folder = home.join(group);
                duolo_core::storage::make_dir(&folder)?;
                let dest = folder.join(name);
                // Left by a try at these same repositories that stopped at a later one: goes on from there.
                if !duolo_engine::ops::cloned_from(&dest, url) {
                    clone_to(url, &dest, cancel, progress)?;
                }
                Ok(json!(dest.display().to_string()))
            }
            _ => {
                let project = duolo_core::ProjectId(project);
                let (dest, outside) = host.engine().clone_dir_for(&project, &name)?;
                clone_to(url, &dest, cancel, progress)?;
                if outside {
                    duolo_engine::ops::add_cloned_repo(&host.engine, &project, &dest)?;
                }
                Ok(json!(dest.display().to_string()))
            }
        }
    };
    Some(work())
}

fn clone_to(url: &str, dest: &Path, cancel: &AtomicBool, mut progress: impl FnMut(Value)) -> Result<()> {
    if dest.exists() {
        return Err(UserError::PathExists { path: dest.display().to_string() }.into());
    }
    duolo_git::clone_with_progress(url, dest, cancel, |p| {
        let phase = match p.phase {
            duolo_git::ClonePhase::Connecting => "connecting",
            duolo_git::ClonePhase::Preparing => "preparing",
            duolo_git::ClonePhase::Receiving => "receiving",
            duolo_git::ClonePhase::Resolving => "resolving",
            duolo_git::ClonePhase::CheckingOut => "checkingOut",
        };
        progress(json!({ "phase": phase, "percent": p.percent, "detail": p.detail }));
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command added for the desktop doesn't reach browsers unnoticed.
    #[test]
    fn every_command_is_allowed_or_refused() {
        for method in commands::METHODS {
            let (yes, no) = (ALLOWED.contains(method), REFUSED.contains(method));
            assert!(yes != no, "{method}: put it in ALLOWED or REFUSED");
            assert!(!METHODS.contains(method), "{method} is there twice");
        }
        for method in ALLOWED.iter().chain(REFUSED) {
            assert!(commands::METHODS.contains(method), "{method} is gone");
        }
    }

    /// Only pictures inside the folder named are served, wherever a link leads.
    #[cfg(unix)]
    #[test]
    fn only_pictures_in_the_folder_are_served() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("task");
        std::fs::create_dir_all(folder.join("img")).unwrap();
        std::fs::write(folder.join("img/a.png"), "png").unwrap();
        std::fs::write(folder.join("notes.txt"), "text").unwrap();
        std::fs::write(dir.path().join("secret.png"), "png").unwrap();
        std::os::unix::fs::symlink(folder.join("notes.txt"), folder.join("fake.png")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret.png"), folder.join("out.png")).unwrap();
        let token = folder_token(&folder);
        assert_eq!(picture(&token, "img/a.png").unwrap().1, "image/png");
        for file in ["notes.txt", "fake.png", "out.png", "../secret.png", "/etc/hosts", "img"] {
            assert!(picture(&token, file).is_none(), "{file}");
        }
        assert!(picture("not base64!", "img/a.png").is_none());
    }

    #[test]
    fn a_folder_is_listed_with_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["b", "A"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        std::fs::write(dir.path().join("file.txt"), "").unwrap();
        let view = list_folder_at(dir.path()).unwrap();
        assert_eq!(
            (view.folders, view.files, view.more),
            (vec!["A".into(), "b".into()], vec!["file.txt".into()], false)
        );
        assert!(view.parent.is_some());
        assert!(list_folder_at(&dir.path().join("none")).is_err());
    }
}
