//! 界面调用的命令。每个命令只做参数转换，具体逻辑都在 `duolo-engine` 里。

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use duolo_core::{AgentKey, AgentKind, Command, CommandResult, Image, TaskEvent, TaskId};
use duolo_core::{OnQuit, Permission, Settings, Surface, TaskToolbar, UserError};
use duolo_engine::check_environment;
use duolo_plugin_api::protocol::{task_source, SourceDraft};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::view::{
    self, AgentUpdatesView, AppUpdateView, AppearanceView, CheckView, DiffView, PluginView, ReleaseView, Snapshot,
    UpdatesView,
};
use crate::view::{ChatCommandView, IssueDraftView, IssueView, RewindPointView};
use crate::{AppState, OrInternal, Res};
use duolo_host::commands::{self as host, AutomationInput, ClosedView, RepoView, SetupPreview};

/// 在后台线程里做费时间的事。
async fn blocking<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppState) -> anyhow::Result<T> + Send + 'static,
) -> Res<T> {
    Ok(tauri::async_runtime::spawn_blocking(move || work(&app.state::<AppState>())).await.or_internal()??)
}

fn key(task: u64, agent: u32) -> AgentKey {
    AgentKey { task: TaskId(task), agent }
}

#[tauri::command]
pub fn snapshot(state: State<'_, AppState>) -> Snapshot {
    state.snapshot(&mut state.engine())
}

/// The page went on or off screen (see `AppState::page_visible`).
#[tauri::command]
pub fn page_visible(state: State<'_, AppState>, visible: bool) {
    state.page_visible.store(visible, Ordering::Relaxed);
}

/// 启动时发现的问题（数据文件损坏后恢复了、配置写错了），界面提示一次。
#[tauri::command]
pub fn startup_notices(state: State<'_, AppState>) -> Vec<crate::Error> {
    state.engine().take_notices().into_iter().map(Into::into).collect()
}

/// 检查 git、Agent CLI 和语音。会运行几个 `--version`，放到后台线程执行。
#[tauri::command]
pub async fn environment(state: State<'_, AppState>) -> Res<Vec<CheckView>> {
    let (config, agents, accounts) = {
        let engine = state.engine();
        (engine.config().clone(), engine.available_agents(), engine.chosen_accounts())
    };
    let checks = tauri::async_runtime::spawn_blocking(move || {
        // Finds what was installed since (the registry's PATH on Windows; quick).
        duolo_host::agent_path::refresh_quick();
        check_environment(&config, &agents, &accounts.read())
    })
    .await
    .or_internal()?;
    Ok(checks.into_iter().map(Into::into).collect())
}

/// 启动时或通过 `duolo <目录>` 请求打开的项目，取一次后清空。
#[tauri::command]
pub fn take_open_request(state: State<'_, AppState>) -> Option<String> {
    state.open_request.lock().unwrap_or_else(|p| p.into_inner()).take()
}

#[tauri::command]
pub async fn add_existing_repo(app: AppHandle, project: String, path: String) -> Res<String> {
    blocking(app, move |state| host::add_existing_repo(state, project, path)).await
}

#[tauri::command]
pub async fn remove_project_repo(app: AppHandle, project: String, path: String) -> Res<()> {
    blocking(app, move |state| host::remove_project_repo(state, project, path)).await
}

#[tauri::command]
pub async fn scratch_project(app: AppHandle) -> Res<String> {
    blocking(app, |state| host::scratch_project(state)).await
}

#[tauri::command]
pub async fn keep_as_project(app: AppHandle, task: u64, name: Option<String>) -> Res<String> {
    blocking(app, move |state| host::keep_as_project(state, task, name)).await
}

#[tauri::command]
pub async fn add_project(state: State<'_, AppState>, path: String) -> Res<String> {
    Ok(host::add_project(&state.host, path)?)
}

#[tauri::command]
pub fn move_project(state: State<'_, AppState>, project: String, before: Option<String>) -> Res<()> {
    Ok(host::move_project(&state.host, project, before)?)
}

/// 侧边栏的项目是否按最近动过的排。
#[tauri::command]
pub fn projects_by_recent(state: State<'_, AppState>) -> bool {
    state.projects_by_recent.load(Ordering::Relaxed)
}

#[tauri::command]
pub fn set_projects_by_recent(state: State<'_, AppState>, on: bool) -> Res<()> {
    let path = state.paths().settings_file();
    Settings::update(&path, |s| s.projects_by_recent = Some(on))?;
    state.projects_by_recent.store(on, Ordering::Relaxed);
    Ok(())
}

/// The dispatch bot is on (Settings → General).
#[tauri::command]
pub fn dispatch_enabled(state: State<'_, AppState>) -> bool {
    state.engine().dispatch_enabled()
}

/// Turning it off stops the bot's agent; its task, session and plans stay for when it is turned on again.
#[tauri::command]
pub async fn set_dispatch_enabled(app: AppHandle, on: bool) -> Res<()> {
    blocking(app, move |state| {
        let path = state.paths().settings_file();
        Settings::update(&path, |s| s.dispatch_enabled = Some(on))?;
        duolo_engine::dispatch::suspend_if_disabled(&state.engine);
        Ok(())
    })
    .await
}

/// The task toolbar as the user arranged it: hidden buttons and their order.
#[tauri::command]
pub fn task_toolbar(state: State<'_, AppState>) -> TaskToolbar {
    let path = state.paths().settings_file();
    Settings::load(&path).unwrap_or_default().task_toolbar.normalized()
}

#[tauri::command]
pub fn set_task_toolbar(state: State<'_, AppState>, toolbar: TaskToolbar) -> Res<()> {
    let path = state.paths().settings_file();
    Settings::update(&path, |s| s.task_toolbar = toolbar.normalized())?;
    Ok(())
}

/// 新建任务。没传的选项按配置默认：`repo` 为项目里的第一个仓库，`base` 为仓库的当前分支，
/// `branch` 为 `duolo/<编号>-<需求>`，`writer` / `reviewer` 为配置里的 Agent。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn create_task(
    app: AppHandle,
    project: String,
    prompt: String,
    repo: Option<String>,
    base: Option<String>,
    branch: Option<String>,
    writer: Option<String>,
    reviewer: Option<String>,
    surface: Option<String>,
    issue: Option<IssueView>,
    permission: Option<Permission>,
    images: Option<Vec<Image>>,
    account: Option<String>,
    model: Option<String>,
    dir: Option<String>,
    repos: Option<Vec<String>>,
    bases: Option<std::collections::BTreeMap<String, String>>,
    on_base: Option<bool>,
) -> Res<u64> {
    blocking(app, move |state| {
        host::create_task(
            state, project, prompt, repo, base, branch, writer, reviewer, surface, issue, permission, images, account,
            model, dir, repos, bases, on_base,
        )
    })
    .await
}

#[tauri::command]
pub async fn history_agents(app: AppHandle) -> Res<Vec<(String, String)>> {
    blocking(app, |state| host::history_agents(state)).await
}

#[tauri::command]
pub async fn session_history(
    app: AppHandle,
    project: Option<String>,
    kind: String,
    all: Option<bool>,
) -> Res<view::SessionHistoryView> {
    blocking(app, move |state| host::session_history(state, project, kind, all)).await
}

#[tauri::command]
pub async fn import_session(
    app: AppHandle,
    project: Option<String>,
    folder: String,
    kind: String,
    session: String,
) -> Res<u64> {
    blocking(app, move |state| host::import_session(state, project, folder, kind, session)).await
}

#[tauri::command]
pub async fn orca_found(app: AppHandle) -> Res<bool> {
    blocking(app, |state| host::orca_found(state)).await
}

#[tauri::command]
pub async fn orca_scan(app: AppHandle) -> Res<view::OrcaScanView> {
    blocking(app, |state| host::orca_scan(state)).await
}

#[tauri::command]
pub async fn orca_import(
    app: AppHandle,
    projects: Vec<view::OrcaProjectArg>,
    sessions: Vec<view::OrcaPickArg>,
) -> Res<view::OrcaImportedView> {
    blocking(app, move |state| host::orca_import(state, projects, sessions)).await
}

#[tauri::command]
pub async fn session_preview(
    app: AppHandle,
    folder: String,
    kind: String,
    session: String,
) -> Res<Vec<view::TurnView>> {
    blocking(app, move |state| host::session_preview(state, folder, kind, session)).await
}

#[tauri::command]
pub async fn resume_command(app: AppHandle, folder: String, kind: String, session: String) -> Res<String> {
    blocking(app, move |state| host::resume_command(state, folder, kind, session)).await
}

#[tauri::command]
pub async fn github_issue(app: AppHandle, repo: String, issue: String) -> Res<IssueDraftView> {
    blocking(app, move |state| {
        let host = plugin_host(state)?;
        let answer =
            host.task_source(task_source::FETCH, vec![repo, issue, String::new()]).map_err(|e| e.into_user_error())?;
        let draft: SourceDraft = serde_json::from_value(answer)?;
        Ok(draft.into())
    })
    .await
}

#[tauri::command]
pub fn task_events(state: State<'_, AppState>, task: u64, after: u64) -> Res<Vec<TaskEvent>> {
    Ok(host::task_events(&state.host, task, after)?)
}

#[tauri::command]
pub async fn execute(app: AppHandle, command: Command) -> Res<CommandResult> {
    blocking(app, move |state| host::execute(&state.host, command)).await
}

#[tauri::command]
pub async fn export_csv(app: AppHandle, data: String) -> Res<()> {
    blocking(app.clone(), move |_| crate::platform::export_csv(&app, data)).await
}

/// Keeps an image file picked or dropped into a message, for sending with it.
#[tauri::command]
pub async fn save_image_file(app: AppHandle, path: String) -> Res<Image> {
    blocking(app, move |state| {
        let paths = state.paths().clone();
        let data = duolo_engine::attachments::read_image_file(std::path::Path::new(&path))?;
        duolo_engine::attachments::save_image(&paths, &data)
    })
    .await
}

/// Keeps an image picked, pasted or dropped into a message (the request body is its bytes), for sending with it.
#[tauri::command]
pub async fn save_image(app: AppHandle, request: tauri::ipc::Request<'_>) -> Res<Image> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else { return Err(UserError::ImageUnavailable.into()) };
    let data = data.clone();
    blocking(app, move |state| {
        let paths = state.paths().clone();
        duolo_engine::attachments::save_image(&paths, &data)
    })
    .await
}

/// Deletes an image taken out of a message before it was sent.
#[tauri::command]
pub async fn discard_image(app: AppHandle, id: String) -> Res<()> {
    blocking(app, move |state| {
        duolo_engine::ops::discard_image(&state.engine, &id);
        Ok(())
    })
    .await
}

/// The plugin host, or "unavailable" before it has started.
fn plugin_host(state: &AppState) -> Result<&duolo_plugin_host::Host, duolo_core::UserError> {
    state.plugins.get().ok_or(duolo_core::UserError::PluginUnavailable { plugin: String::new() })
}

/// Which of the account features built-in plugins supply are on: the usage meter, the token usage page.
#[tauri::command]
pub fn account_plugins(state: State<'_, AppState>) -> Res<duolo_host::plugins::AccountPlugins> {
    Ok((&plugin_host(&state)?.native_accounts()).into())
}

#[tauri::command]
pub fn reported_usage(state: State<'_, AppState>) -> Res<Vec<duolo_plugin_host::host::ProviderUsage>> {
    Ok(plugin_host(&state)?.reported_usage())
}

/// Settings → Plugins.
#[tauri::command]
pub async fn plugins(app: AppHandle) -> Res<view::PluginsView> {
    blocking(app, |state| {
        let host = plugin_host(state)?;
        let dir = state.paths().plugins().display().to_string();
        let plugins: Vec<view::PluginInfoView> = host.plugins().into_iter().map(Into::into).collect();
        let node = plugins.iter().any(|p| p.info.needs_node).then(|| host.node());
        Ok(view::PluginsView {
            plugins,
            widgets: host.widgets(),
            views: host.views(),
            natives: host.natives(),
            entries: host.entries(),
            safe: host.safe_mode(),
            dir,
            node,
        })
    })
    .await
}

/// Settings → Plugins → Discover: catalog plugins matching `query`, best first. Downloads the index when it is
/// stale or `refresh` is set.
#[tauri::command]
pub async fn plugin_catalog(app: AppHandle, query: String, refresh: bool) -> Res<view::CatalogView> {
    blocking(app, move |state| {
        let paths = state.paths().clone();
        let catalogs = duolo_plugin_host::catalog::from_settings(&paths, refresh);
        let installed: Vec<duolo_plugin_host::PluginInfo> = plugin_host(state)?.plugins();
        let entries = catalogs
            .search(&query)
            .into_iter()
            .map(|listed| {
                let here = installed.iter().find(|p| p.id == listed.entry.id && p.ok);
                view::CatalogEntryView::new(listed, here.map(|p| p.version.clone()))
            })
            .collect();
        let errors = catalogs.errors.into_iter().map(|(url, err)| format!("{url}: {err}")).collect();
        Ok(view::CatalogView { entries, errors, fetched_at: catalogs.fetched_at })
    })
    .await
}

/// Installs a catalog plugin (`id`) or one from a folder or git URL (`source`, `url#rev`). A plugin that runs code
/// is installed off and waits for consent in the desktop queue.
#[tauri::command]
pub async fn plugin_add(app: AppHandle, id: Option<String>, source: Option<String>) -> Res<view::InstalledView> {
    let notify = app.clone();
    blocking(app, move |state| {
        let paths = state.paths().clone();
        let installed = match (id, source) {
            (Some(id), _) => duolo_plugin_host::catalog::install(
                &paths,
                &duolo_plugin_host::catalog::from_settings(&paths, false),
                &id,
            )?,
            (None, Some(source)) => {
                let (url, rev) = duolo_plugin_host::install::parse_location(source.trim());
                duolo_plugin_host::install::install(&paths, url, rev, None)?
            }
            (None, None) => return Err(anyhow::anyhow!("nothing to install")),
        };
        let host = plugin_host(state)?;
        host.reload();
        if installed.needs_consent {
            if let Some(plugin) = host.plugins().into_iter().find(|p| p.id == installed.id && p.origin == "user") {
                state.confirmations.request(plugin.id, plugin.fingerprint);
                let _ = notify.emit("desktop-prompts-changed", ());
            }
        }
        Ok(view::InstalledView { id: installed.id, needs_consent: installed.needs_consent })
    })
    .await
}

/// Removes an installed plugin (not built-in ones or folders in development).
#[tauri::command]
pub async fn plugin_remove(app: AppHandle, id: String) -> Res<()> {
    blocking(app, move |state| {
        duolo_plugin_host::install::remove(state.paths(), &id)?;
        plugin_host(state)?.reload();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn plugin_install_node(app: AppHandle) -> Res<()> {
    blocking(app, |state| {
        plugin_host(state)?.install_node();
        Ok(())
    })
    .await
}

/// Turns a plugin on. For one that runs code, the consent dialog has been shown: this records the agreement.
#[tauri::command]
pub async fn plugin_enable(app: AppHandle, id: String, fingerprint: Option<String>) -> Res<()> {
    blocking(app, move |state| {
        Ok(plugin_host(state)?.enable_as_shown(&id, fingerprint.as_deref()).map_err(|e| e.into_user_error())?)
    })
    .await
}

#[tauri::command]
pub async fn plugin_disable(app: AppHandle, id: String) -> Res<()> {
    blocking(app, move |state| Ok(plugin_host(state)?.disable(&id).map_err(|e| e.into_user_error())?)).await
}

/// The last lines of a plugin's log.
#[tauri::command]
pub async fn plugin_log(app: AppHandle, id: String) -> Res<Vec<String>> {
    // Reads files: off the main thread.
    blocking(app, move |state| Ok(plugin_host(state)?.log_tail(&id, 200))).await
}

/// Runs one of a plugin's commands (⌘K), on the task in view when there is one.
#[tauri::command]
pub async fn plugin_run(
    app: AppHandle,
    plugin: String,
    command: String,
    task: Option<u64>,
    agent: Option<u32>,
) -> Res<serde_json::Value> {
    blocking(app, move |state| {
        let params =
            duolo_plugin_api::protocol::CommandRunParams { command, task: task.map(TaskId), agent, args: Vec::new() };
        Ok(plugin_host(state)?.run_command(&plugin, params).map_err(|e| e.into_user_error())?)
    })
    .await
}

/// Toolbar buttons and "More" menu items of the plugins that are on; none before the host has started.
#[tauri::command]
pub async fn task_actions(app: AppHandle) -> Res<Vec<view::TaskActionView>> {
    blocking(app, |state| Ok(state.plugins.get().map(|host| host.task_actions()).unwrap_or_default())).await
}

/// The agents on this computer: names and icons.
#[tauri::command]
pub async fn agent_plugins(app: AppHandle) -> Res<Vec<PluginView>> {
    blocking(app, |state| host::agent_plugins(&state.host)).await
}

/// Settings → Agents: adds an agent of the user's own; returns its id.
#[tauri::command]
pub fn add_agent(state: State<'_, AppState>, agent: duolo_engine::CustomAgent) -> Res<String> {
    Ok(host::add_agent(&state.host, agent)?)
}

/// Settings → Agents: the agents in the ACP Registry. Reads the network, so not under the engine lock.
#[tauri::command]
pub async fn acp_registry(app: AppHandle) -> Res<Vec<duolo_engine::acp_registry::Listing>> {
    blocking(app, |state| host::acp_registry(&state.host)).await
}

/// Settings → Agents: adds an agent from the ACP Registry, downloading its build; returns its id.
#[tauri::command]
pub async fn add_acp_agent(app: AppHandle, id: String) -> Res<String> {
    blocking(app, move |state| host::add_acp_agent(&state.host, id)).await
}

/// Settings → Agents: removes an agent added there.
#[tauri::command]
pub fn remove_agent(state: State<'_, AppState>, agent: String) -> Res<()> {
    Ok(host::remove_agent(&state.host, agent)?)
}

/// Settings → Agents: the user says where an agent's program is (`path` null forgets it). Runs it once to check, so
/// not under the engine lock.
#[tauri::command]
pub async fn set_agent_location(app: AppHandle, agent: String, path: Option<std::path::PathBuf>) -> Res<()> {
    blocking(app, move |state| {
        let kind = AgentKind(agent);
        if let Some(path) = &path {
            let agents = state.engine().agents().clone();
            duolo_engine::check_location(agents.get(&kind)?, path)?;
        }
        state.engine().set_agent_location(&kind, path)
    })
    .await
}

/// Settings → Appearance: themes and the current choice. Reads plugin files, so not under the engine lock.
#[tauri::command]
pub async fn appearance(app: AppHandle) -> Res<AppearanceView> {
    blocking(app, |state| {
        let paths = state.paths().clone();
        let registry = duolo_plugin_host::Registry::for_mode(
            &paths,
            state.plugins.get().is_some_and(|h| h.safe_mode()),
            crate::plugins::builtins(),
        );
        crate::phone_theme::refresh(&paths, &registry);
        Ok(view::appearance(&paths, &registry))
    })
    .await
}

/// Saves the theme choice: a theme id or `auto`, and the themes for light and dark mode.
#[tauri::command]
pub async fn set_appearance(app: AppHandle, theme: String, theme_light: String, theme_dark: String) -> Res<()> {
    blocking(app, move |state| {
        let paths = state.paths().clone();
        Settings::update(&paths.settings_file(), |s| {
            s.theme = Some(theme);
            s.theme_light = Some(theme_light);
            s.theme_dark = Some(theme_dark);
        })?;
        let registry = duolo_plugin_host::Registry::for_mode(
            &paths,
            state.plugins.get().is_some_and(|h| h.safe_mode()),
            crate::plugins::builtins(),
        );
        crate::phone_theme::refresh(&paths, &registry);
        Ok(())
    })
    .await
}

/// Saves how much contrast borders and secondary text have, and how solid floating surfaces are (percent).
#[tauri::command]
pub fn set_interface(state: State<'_, AppState>, contrast: u8, glass: u8) -> Res<()> {
    let path = state.paths().settings_file();
    Settings::update(&path, |s| {
        s.appearance_contrast =
            Some(contrast.clamp(Settings::MIN_APPEARANCE_CONTRAST, Settings::MAX_APPEARANCE_CONTRAST));
        s.glass_opacity = Some(glass.clamp(Settings::MIN_GLASS_OPACITY, Settings::MAX_GLASS_OPACITY));
    })?;
    Ok(())
}

/// Saves the volume (0–100) of plugin sounds and whether they are muted.
#[tauri::command]
pub fn set_sound(state: State<'_, AppState>, volume: u8, muted: bool) -> Res<()> {
    let path = state.paths().settings_file();
    Settings::update(&path, |s| {
        s.sound_volume = Some(volume.min(100));
        s.sound_muted = Some(muted);
    })?;
    Ok(())
}

/// 设置里选的默认审阅 Agent。
#[tauri::command]
pub fn set_default_reviewer(state: State<'_, AppState>, agent: String) -> Res<()> {
    Ok(state.engine().set_default_reviewer(AgentKind(agent))?)
}

/// 设置里选的新任务默认运行方式。
#[tauri::command]
pub fn set_default_surface(state: State<'_, AppState>, surface: Surface) {
    state.engine().set_default_surface(surface);
}

/// 检查 Duolo 和各个 Agent 有没有新版本。要联网，几秒。
/// Duolo 先按更新清单查能不能直接更新；查不到（这个系统没有更新包、还没发过清单）时按 GitHub 上的最新版本，只给下载页。
#[tauri::command]
pub async fn check_updates(app: AppHandle, state: State<'_, AppState>) -> Res<UpdatesView> {
    let agents = state.engine().available_agents();
    let current = app.package_info().version.to_string();
    let others = tauri::async_runtime::spawn_blocking(move || {
        std::thread::scope(|scope| {
            let duolo = scope.spawn(|| duolo_engine::duolo_update(&current));
            let latest = duolo_engine::agent_versions(&agents);
            (duolo.join().unwrap_or_else(|_| Err(anyhow::anyhow!("update check panicked"))), latest)
        })
    });
    let installable = crate::updater::check(&app, true).await;
    let (duolo, latest) = others.await.or_internal()?;
    // A check from the settings counts for the background schedule and refreshes the sidebar's hint.
    crate::agent_updates::record(&app, &latest);
    let latest = latest.unwrap_or_default();
    let installable = installable.inspect_err(|err| eprintln!("update check: {err:#}")).ok().flatten();
    let duolo = match installable {
        Some(update) => Ok(Some(ReleaseView {
            url: duolo.ok().flatten().map(|r| r.url).unwrap_or_default(),
            version: update.version,
            installable: true,
        })),
        None => duolo.map(|r| r.map(|r| ReleaseView { version: r.version, url: r.url, installable: false })),
    };
    Ok(UpdatesView {
        duolo_failed: duolo.is_err(),
        duolo: duolo.ok().flatten(),
        agents: latest.into_iter().filter_map(|(kind, version)| Some((kind.0, version?))).collect(),
    })
}

/// 后台已经查到、能直接安装的 Duolo 新版本。
#[tauri::command]
pub fn pending_update(app: AppHandle) -> Option<AppUpdateView> {
    crate::updater::pending(&app)
}

/// 下载、安装新版本，结束所有 Agent 并重启。成功时不返回。
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Res<()> {
    Ok(crate::updater::install(app).await?)
}

/// 是否在后台自动检查 Duolo 的新版本。
#[tauri::command]
pub fn auto_check_updates(app: AppHandle) -> bool {
    crate::updater::auto_check(&app)
}

#[tauri::command]
pub fn set_auto_check_updates(app: AppHandle, on: bool) -> Res<()> {
    Ok(crate::updater::set_auto_check(&app, on)?)
}

/// Whether a new task gets a git worktree and a branch of its own (on when never set).
#[tauri::command]
pub fn worktree_for_new_tasks(state: State<'_, AppState>) -> bool {
    Settings::load(&state.paths().settings_file()).unwrap_or_default().worktree_for_new_tasks()
}

#[tauri::command]
pub fn set_worktree_for_new_tasks(state: State<'_, AppState>, on: bool) -> Res<()> {
    let path = state.paths().settings_file();
    Settings::update(&path, |s| s.worktree_for_new_tasks = Some(on))?;
    Ok(())
}

/// Where new worktrees, quick tasks, projects and clones go (see `duolo_core::storage`).
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageView {
    dir: String,
    /// The usual places: nothing to go back to.
    is_default: bool,
}

/// Tells the UI to ask again where new projects go.
pub const STORAGE_CHANGED: &str = "storage-changed";

fn storage_view(paths: &duolo_core::Paths) -> StorageView {
    let chosen = paths.storage_dir();
    let is_default = chosen.is_none();
    let dir = chosen.unwrap_or_else(duolo_core::process::default_projects_dir);
    StorageView { dir: dir.display().to_string(), is_default }
}

#[tauri::command]
pub fn storage_location(state: State<'_, AppState>) -> StorageView {
    storage_view(state.paths())
}

/// `dir` empty: back to the usual places. On a thread of its own: an unplugged or network drive can take long.
#[tauri::command]
pub async fn set_storage_location(app: AppHandle, dir: Option<String>) -> Res<StorageView> {
    let ui = app.clone();
    blocking(app, move |state| {
        let paths = state.paths();
        duolo_core::storage::choose(paths, dir.as_deref().map(std::path::Path::new))?;
        let _ = ui.emit(STORAGE_CHANGED, ());
        Ok(storage_view(paths))
    })
    .await
}

/// What the background check knows about the agents' releases (also sent as `agent-updates`).
#[tauri::command]
pub fn agent_updates(app: AppHandle) -> AgentUpdatesView {
    crate::agent_updates::view(&app)
}

/// No hint for `version` of `agent` until a newer one comes out; `unreachable` when an update ended without reaching it.
#[tauri::command]
pub fn dismiss_agent_update(app: AppHandle, agent: String, version: String, unreachable: bool) {
    crate::agent_updates::dismiss(&app, &agent, &version, unreachable);
}

/// Whether the agents' releases are checked in the background.
#[tauri::command]
pub fn check_agent_updates(app: AppHandle) -> bool {
    crate::agent_updates::enabled(&app)
}

#[tauri::command]
pub fn set_check_agent_updates(app: AppHandle, on: bool) -> Res<()> {
    Ok(crate::agent_updates::set_enabled(&app, on)?)
}

/// 设置的"关于"：版本，数据和配置文件在哪里。
#[tauri::command]
pub fn app_info(app: AppHandle, state: State<'_, AppState>) -> AppInfo {
    let engine = state.engine();
    AppInfo {
        version: app.package_info().version.to_string(),
        data_dir: engine.paths().root().display().to_string(),
        config_file: engine.paths().config_file().display().to_string(),
    }
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    version: String,
    data_dir: String,
    config_file: String,
}

/// 默认写代码和审阅的 Agent（审阅的是上次叫的，没有时按配置）。
#[tauri::command]
pub fn agent_defaults(state: State<'_, AppState>) -> AgentDefaults {
    let engine = state.engine();
    AgentDefaults {
        writer: engine.default_writer().0,
        reviewer: engine.default_reviewer().0,
        surface: engine.default_surface(),
    }
}

#[derive(Debug, serde::Serialize)]
pub struct AgentDefaults {
    writer: String,
    reviewer: String,
    /// 新任务默认在终端里还是聊天模式下运行（上次选的）。
    surface: Surface,
}

/// 根据需求让 AI 给新分支起名；没装、超时或结果不能用时返回空，界面用默认名字。
#[tauri::command]
pub async fn suggest_branch(app: AppHandle, prompt: String) -> Res<Option<String>> {
    // A plugin offering naming answers (the built-in one asks the quick AI agent); takes seconds.
    blocking(app, move |state| Ok(state.plugins.get().and_then(|host| host.suggest_branch(&prompt)))).await
}

#[tauri::command]
pub async fn set_base(app: AppHandle, task: u64, base: String) -> Res<()> {
    blocking(app, move |state| host::set_base(&state.host, task, base)).await
}

#[tauri::command]
pub async fn task_branches(app: AppHandle, task: u64) -> Res<Vec<String>> {
    blocking(app, move |state| host::task_branches(&state.host, task)).await
}

#[tauri::command]
pub async fn rename_branch(state: State<'_, AppState>, task: u64, branch: String) -> Res<()> {
    Ok(host::rename_branch(&state.host, task, branch)?)
}

#[tauri::command]
pub async fn rename_task(state: State<'_, AppState>, task: u64, title: String) -> Res<()> {
    Ok(host::rename_task(&state.host, task, title)?)
}

#[tauri::command]
pub async fn project_repos(app: AppHandle, project: String) -> Res<Vec<RepoView>> {
    blocking(app, move |state| host::project_repos(&state.host, project)).await
}

#[tauri::command]
pub async fn add_repo(app: AppHandle, project: String, name: Option<String>) -> Res<String> {
    blocking(app, move |state| host::add_repo(&state.host, project, name)).await
}

#[tauri::command]
pub fn set_project_setup(state: State<'_, AppState>, project: String, command: Option<String>) -> Res<()> {
    Ok(host::set_project_setup(&state.host, project, command)?)
}

#[tauri::command]
pub async fn setup_preview(app: AppHandle, project: String) -> Res<SetupPreview> {
    blocking(app, move |state| host::setup_preview(&state.host, project)).await
}

#[tauri::command]
pub async fn branches(app: AppHandle, repo: String) -> Res<Vec<host::BranchView>> {
    blocking(app, move |state| host::branches(&state.host, repo)).await
}

#[tauri::command]
pub async fn review_bases(app: AppHandle, repo: String) -> Res<Vec<view::ReviewBase>> {
    blocking(app, move |state| host::review_bases(&state.host, repo)).await
}

#[tauri::command]
pub async fn direct_branch(app: AppHandle, repo: String, base: Option<String>) -> Res<host::DirectBranchView> {
    blocking(app, move |state| host::direct_branch(&state.host, repo, base)).await
}

#[tauri::command]
pub async fn fetch_branches(app: AppHandle, repo: String) -> Res<Vec<host::BranchView>> {
    blocking(app, move |state| host::fetch_branches(&state.host, repo)).await
}

#[tauri::command]
pub async fn folder_repos(app: AppHandle, path: String) -> Res<Vec<RepoView>> {
    blocking(app, move |state| host::folder_repos(&state.host, path)).await
}

#[tauri::command]
pub fn set_repo_base(state: State<'_, AppState>, project: String, repo: String, base: Option<String>) -> Res<()> {
    Ok(host::set_repo_base(&state.host, project, repo, base)?)
}

#[tauri::command]
pub async fn github_repos(app: AppHandle) -> Res<Vec<duolo_git::AccountRepo>> {
    blocking(app, move |_| duolo_git::account_repos()).await
}

#[tauri::command]
pub async fn discover_repos(app: AppHandle) -> Res<Vec<RepoView>> {
    blocking(app, move |state| host::discover_repos(&state.host)).await
}

#[tauri::command]
pub fn projects_home(state: State<'_, AppState>) -> Res<String> {
    Ok(host::projects_home(&state.host)?)
}

#[tauri::command]
pub async fn create_project_folder(state: State<'_, AppState>, name: String, parent: Option<String>) -> Res<String> {
    Ok(host::create_project_folder(&state.host, name, parent)?)
}

/// 克隆的进度，发给界面（见 `duolo_git::CloneProgress`）。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneProgressView {
    /// `connecting`、`preparing`、`receiving`、`resolving`、`checkingOut`。
    phase: &'static str,
    percent: Option<u8>,
    /// 下载时已下载的大小和速度（git 的写法）。
    detail: String,
}

/// 克隆仓库到 `~/DuoloProjects`，并加为项目。进度通过 `on_progress` 发给界面，`cancel_clone` 可以取消。
#[tauri::command]
pub async fn clone_project(
    app: AppHandle,
    state: State<'_, AppState>,
    url: String,
    on_progress: Channel<CloneProgressView>,
) -> Res<String> {
    let url = url.trim().to_string();
    let name = duolo_git::repo_name_from_url(&url)
        .filter(|_| (url.contains('/') || url.contains(':')) && !url.starts_with('-'))
        .ok_or_else(|| UserError::InvalidCloneUrl { url: url.clone() })?;
    let dest = host::projects_dir().join(&name);
    if dest.exists() {
        return Err(UserError::PathExists { path: dest.display().to_string() }.into());
    }
    duolo_core::storage::make_dir(&host::projects_dir())?;
    clone_to(app, &state, url, dest.clone(), on_progress).await?;
    Ok(state.engine().add_project(&dest)?.0)
}

/// The folder a clone of `url` is named after; refused when it isn't a URL.
fn clone_name(url: &str) -> Res<String> {
    Ok(duolo_git::repo_name_from_url(url)
        .filter(|_| (url.contains('/') || url.contains(':')) && !url.starts_with('-'))
        .ok_or_else(|| UserError::InvalidCloneUrl { url: url.to_string() })?)
}

/// Clones `url` to `dest`, its progress sent to the UI. `cancel_clone` stops every clone running.
async fn clone_to(
    app: AppHandle,
    state: &AppState,
    url: String,
    dest: PathBuf,
    on_progress: Channel<CloneProgressView>,
) -> Res<()> {
    if dest.exists() {
        return Err(UserError::PathExists { path: dest.display().to_string() }.into());
    }
    state.clone_cancel.store(false, Ordering::SeqCst);
    blocking(app, move |state| {
        duolo_git::clone_with_progress(&url, &dest, &state.clone_cancel, |p| {
            let phase = match p.phase {
                duolo_git::ClonePhase::Connecting => "connecting",
                duolo_git::ClonePhase::Preparing => "preparing",
                duolo_git::ClonePhase::Receiving => "receiving",
                duolo_git::ClonePhase::Resolving => "resolving",
                duolo_git::ClonePhase::CheckingOut => "checkingOut",
            };
            let _ = on_progress.send(CloneProgressView { phase, percent: p.percent, detail: p.detail.clone() });
        })
    })
    .await
}

/// Clones one of several repositories into the folder `group` under `~/DuoloProjects` (made when missing), without
/// adding a project: once they are in, the UI adds the folder as one multi-repo project. Returns the clone's path.
#[tauri::command]
pub async fn clone_into_group(
    app: AppHandle,
    state: State<'_, AppState>,
    url: String,
    group: String,
    on_progress: Channel<CloneProgressView>,
) -> Res<String> {
    let url = url.trim().to_string();
    let name = clone_name(&url)?;
    let group = group.trim();
    if group.is_empty() || group.contains(['/', '\\']) || group == "." || group == ".." {
        return Err(UserError::NotAFolder { path: group.to_string() }.into());
    }
    let folder = host::projects_dir().join(group);
    duolo_core::storage::make_dir(&folder)?;
    let dest = folder.join(name);
    // Cloned already, by a try at these same repositories that stopped at a later one: used as it is, so trying again
    // goes on from there (a clone that fails leaves nothing behind).
    if cloned_from(&dest, &url) {
        return Ok(dest.display().to_string());
    }
    clone_to(app, &state, url, dest.clone(), on_progress).await?;
    Ok(dest.display().to_string())
}

use duolo_engine::ops::cloned_from;

/// Clones a repository into a project (see `Engine::clone_dir_for`): into its folder, or next to it when the project
/// is itself a repository, then added from elsewhere. Returns the clone's path.
#[tauri::command]
pub async fn clone_repo(
    app: AppHandle,
    state: State<'_, AppState>,
    project: String,
    url: String,
    on_progress: Channel<CloneProgressView>,
) -> Res<String> {
    let url = url.trim().to_string();
    let name = clone_name(&url)?;
    let project = duolo_core::ProjectId(project);
    let (dest, outside) = state.engine().clone_dir_for(&project, &name)?;
    clone_to(app, &state, url, dest.clone(), on_progress).await?;
    if outside {
        state.engine().add_existing_repo(&project, &dest)?;
    }
    Ok(dest.display().to_string())
}

/// 取消正在进行的克隆：结束 git，删掉克隆了一半的目录。
#[tauri::command]
pub fn cancel_clone(state: State<'_, AppState>) {
    state.clone_cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
pub async fn name_task(state: State<'_, AppState>, task: u64, prompt: String, branch: Option<String>) -> Res<()> {
    Ok(host::name_task(&state.host, task, prompt, branch)?)
}

#[tauri::command]
pub async fn close_task(app: AppHandle, task: u64) -> Res<ClosedView> {
    blocking(app, move |state| host::close_task(&state.host, task)).await
}

#[tauri::command]
pub async fn remove_project(app: AppHandle, project: String) -> Res<Vec<ClosedView>> {
    blocking(app, move |state| host::remove_project(&state.host, project)).await
}

#[tauri::command]
pub async fn save_automation(state: State<'_, AppState>, id: Option<u64>, input: AutomationInput) -> Res<u64> {
    Ok(host::save_automation(&state.host, id, input)?)
}

#[tauri::command]
pub async fn remove_automation(state: State<'_, AppState>, id: u64) -> Res<()> {
    Ok(host::remove_automation(&state.host, id)?)
}

#[tauri::command]
pub async fn set_automation_enabled(state: State<'_, AppState>, id: u64, enabled: bool) -> Res<()> {
    Ok(host::set_automation_enabled(&state.host, id, enabled)?)
}

#[tauri::command]
pub async fn run_automation(app: AppHandle, id: u64) -> Res<Vec<u64>> {
    blocking(app, move |state| host::run_automation(&state.host, id)).await
}

#[tauri::command]
pub fn preview_schedule(state: State<'_, AppState>, cron: String) -> Res<Option<u64>> {
    Ok(host::preview_schedule(&state.host, cron)?)
}

#[tauri::command]
pub async fn start_agent(app: AppHandle, task: u64, agent: u32) -> Res<()> {
    blocking(app, move |state| host::start_agent(&state.host, task, agent)).await
}

#[tauri::command]
pub async fn set_surface(state: State<'_, AppState>, task: u64, surface: String) -> Res<()> {
    Ok(host::set_surface(&state.host, task, surface)?)
}

#[tauri::command]
pub async fn set_task_permission(
    state: State<'_, AppState>,
    task: u64,
    permission: Option<Permission>,
    restart: bool,
) -> Res<()> {
    Ok(host::set_task_permission(&state.host, task, permission, restart)?)
}

#[tauri::command]
pub async fn set_task_model(
    app: AppHandle,
    task: u64,
    agent: u32,
    model: Option<String>,
    effort: Option<String>,
    restart: bool,
) -> Res<()> {
    blocking(app, move |state| host::set_task_model(state, task, agent, model, effort, restart)).await
}

#[tauri::command]
pub async fn open_model_menu(app: AppHandle, task: u64, agent: u32, effort: bool) -> Res<()> {
    blocking(app, move |state| host::open_model_menu(state, task, agent, effort)).await
}

/// 设置里的权限和每种 Agent 多带的参数、环境变量。
#[tauri::command]
pub fn launch_settings(state: State<'_, AppState>) -> view::LaunchSettingsView {
    let path = state.paths().settings_file();
    Settings::load(&path).unwrap_or_default().into()
}

#[tauri::command]
pub fn set_launch_settings(state: State<'_, AppState>, settings: view::LaunchSettingsView) -> Res<()> {
    let path = state.paths().settings_file();
    Ok(Settings::update(&path, |s| {
        s.permission = Some(settings.permission);
        s.agent_permissions = settings.agent_permissions;
        s.agent_args = settings.agent_args.into_iter().filter(|(_, args)| !args.trim().is_empty()).collect();
        s.agent_env = settings.agent_env.into_iter().filter(|(_, env)| !env.is_empty()).collect();
    })?)
}

#[tauri::command]
pub async fn start_reviewer(state: State<'_, AppState>, task: u64) -> Res<u32> {
    Ok(host::start_reviewer(&state.host, task)?)
}

#[tauri::command]
pub async fn switch_writer(app: AppHandle, task: u64, kind: String, request: Option<String>) -> Res<u32> {
    blocking(app, move |state| host::switch_writer(&state.host, task, kind, request)).await
}

#[tauri::command]
pub fn resume_earlier_session(state: State<'_, AppState>, task: u64) -> Res<u32> {
    Ok(host::resume_earlier_session(&state.host, task)?)
}

#[tauri::command]
pub fn restart_agent(state: State<'_, AppState>, task: u64) -> Res<()> {
    Ok(host::restart_agent(&state.host, task)?)
}

#[tauri::command]
pub fn chat_sign_in(state: State<'_, AppState>, task: u64, method: String) -> Res<()> {
    Ok(host::chat_sign_in(&state.host, task, method)?)
}

#[tauri::command]
pub fn chat_new_session(state: State<'_, AppState>, task: u64) -> Res<()> {
    Ok(host::chat_new_session(&state.host, task)?)
}

#[tauri::command]
pub fn set_task_account(state: State<'_, AppState>, task: u64, account: Option<String>, restart: bool) -> Res<()> {
    Ok(host::set_task_account(&state.host, task, account, restart)?)
}

#[tauri::command]
pub fn follow_chosen_account(
    state: State<'_, AppState>,
    task: u64,
    agent: u32,
    account: String,
    drop_draft: bool,
) -> Res<()> {
    Ok(host::follow_chosen_account(&state.host, task, agent, account, drop_draft)?)
}

#[tauri::command]
pub async fn fork_task(app: AppHandle, task: u64, kind: String, request: String) -> Res<u64> {
    blocking(app, move |state| host::fork_task(&state.host, task, kind, request)).await
}

#[tauri::command]
pub async fn open_shell(state: State<'_, AppState>, task: u64) -> Res<u32> {
    Ok(host::open_shell(&state.host, task)?)
}

#[tauri::command]
pub async fn open_launch_shell(state: State<'_, AppState>, task: u64, agent: u32) -> Res<u32> {
    Ok(host::open_launch_shell(&state.host, task, agent)?)
}

#[tauri::command]
pub async fn close_shell(state: State<'_, AppState>, task: u64, agent: u32) -> Res<()> {
    Ok(host::close_shell(&state.host, task, agent)?)
}

#[tauri::command]
pub async fn set_reviewer(state: State<'_, AppState>, task: u64, kind: String) -> Res<()> {
    Ok(host::set_reviewer(&state.host, task, kind)?)
}

#[tauri::command]
pub async fn start_review(state: State<'_, AppState>, task: u64, reviewer: Option<String>) -> Res<()> {
    Ok(host::start_review(&state.host, task, reviewer)?)
}

#[tauri::command]
pub async fn start_self_review(state: State<'_, AppState>, task: u64, agent: u32) -> Res<()> {
    Ok(host::start_self_review(&state.host, task, agent)?)
}

#[tauri::command]
pub fn cancel_review(state: State<'_, AppState>, task: u64) {
    let _ = host::cancel_review(&state.host, task);
}

/// 打开调度：返回 bot 的任务，第一次打开时新建。
#[tauri::command]
pub fn open_bot(state: State<'_, AppState>) -> Res<u64> {
    Ok(state.engine().open_bot()?.0)
}

/// Start Duolo Bot over in a new conversation.
#[tauri::command]
pub fn new_bot_conversation(state: State<'_, AppState>) -> Res<()> {
    Ok(state.engine().new_bot_conversation()?)
}

/// Approve the bot's plan: create tasks, start agents, run actions (worktrees and cleaning take seconds, so not under the lock); returns the created tasks.
/// `items` are the ticked items (from 1); omitted means all.
#[tauri::command]
pub async fn approve_plan(app: AppHandle, plan: u64, items: Option<Vec<u32>>) -> Res<Vec<u64>> {
    let tasks =
        blocking(app, move |state| duolo_engine::dispatch::approve_plan(&state.engine, plan, items.as_deref())).await?;
    Ok(tasks.into_iter().map(|t| t.0).collect())
}

/// Duolo Bot's home: capabilities, shortcuts, patrols.
#[tauri::command]
pub fn bot_home(state: State<'_, AppState>) -> duolo_engine::home::Home {
    state.engine().bot_home()
}

/// Patrol right now (walks files, so not under the lock); returns how many findings were sent to the bot.
#[tauri::command]
pub async fn run_patrol(app: AppHandle) -> Res<usize> {
    blocking(app, |state| Ok(duolo_engine::patrol::run_now(&state.engine))).await
}

/// Turn one patrol on or off; also counts as answering "turn on patrols?" on the home.
#[tauri::command]
pub fn set_patrol_enabled(state: State<'_, AppState>, id: String, on: bool) -> Res<()> {
    let path = state.paths().settings_file();
    Ok(Settings::update(&path, |s| {
        s.patrols.insert(id, on);
        s.patrols_asked = Some(true);
    })?)
}

/// "Turn on patrols?" on the home: `on` keeps all on (the default), otherwise turns all off; not asked again.
#[tauri::command]
pub fn answer_patrols(state: State<'_, AppState>, on: bool) -> Res<()> {
    let path = state.paths().settings_file();
    Ok(Settings::update(&path, |s| {
        for p in duolo_engine::patrol::patrols() {
            s.patrols.insert(p.id().to_string(), on);
        }
        s.patrols_asked = Some(true);
    })?)
}

/// Cancels a wake-up the bot set (its home lists them).
#[tauri::command]
pub fn cancel_wake(state: State<'_, AppState>, id: u64) -> Res<()> {
    Ok(state.engine().remove_wake(id)?)
}

/// Whether each risk level needs your approval before the bot does it (Settings → Duolo Bot).
#[tauri::command]
pub fn bot_autonomy(state: State<'_, AppState>) -> duolo_core::Autonomy {
    Settings::load(&state.paths().settings_file()).unwrap_or_default().bot_autonomy()
}

/// Choosing a level replaces any per-risk switches saved by older versions, so the level is what applies.
#[tauri::command]
pub fn set_bot_autonomy(state: State<'_, AppState>, level: duolo_core::Autonomy) -> Res<()> {
    let path = state.paths().settings_file();
    Ok(Settings::update(&path, |s| {
        s.bot_autonomy = Some(level);
        s.bot_approval.clear();
    })?)
}

/// The agent Duolo Bot runs on (Settings → Duolo Bot): the bot's own, or the one a new bot would get.
#[tauri::command]
pub fn bot_agent(state: State<'_, AppState>) -> String {
    let engine = state.engine();
    let current = engine.state().bot.and_then(|bot| engine.writer_kind(bot));
    current.unwrap_or_else(|| engine.bot_agent()).0
}

#[tauri::command]
pub fn set_bot_agent(state: State<'_, AppState>, kind: String) -> Res<()> {
    Ok(duolo_engine::ops::set_bot_agent(&state.engine, duolo_core::AgentKind(kind))?)
}

#[tauri::command]
pub fn discard_plan(state: State<'_, AppState>, plan: u64) -> Res<()> {
    Ok(state.engine().discard_plan(plan)?)
}

#[tauri::command]
pub fn decide_finding(state: State<'_, AppState>, task: u64, item: u32, decision: String) -> Res<()> {
    Ok(host::decide_finding(&state.host, task, item, decision)?)
}

/// Sends the writer the review's open findings, worded the same as for phones (`Engine::findings_message`).
#[tauri::command]
pub async fn send_findings(
    state: State<'_, AppState>,
    task: u64,
    round: u32,
    items: Option<Vec<u32>>,
    fixer: Option<String>,
) -> Res<()> {
    Ok(host::send_findings(&state.host, task, round, items, fixer)?)
}

/// Subscribe to the requested process and replay its output before streaming new bytes.
#[tauri::command]
pub fn attach(
    state: State<'_, AppState>,
    task: u64,
    agent: u32,
    session: Option<u64>,
    on_data: Channel<InvokeResponseBody>,
) -> Res<()> {
    let sink = Box::new(move |bytes: &[u8]| {
        let _ = on_data.send(InvokeResponseBody::Raw(bytes.to_vec()));
    });
    Ok(state.engine().attach_session(key(task, agent), session, sink)?)
}

#[tauri::command]
pub fn write(state: State<'_, AppState>, task: u64, agent: u32, data: String, scroll: Option<bool>) -> Res<()> {
    Ok(host::write(&state.host, task, agent, data, scroll)?)
}

#[tauri::command]
pub fn newline(state: State<'_, AppState>, task: u64, agent: u32) -> Res<()> {
    Ok(host::newline(&state.host, task, agent)?)
}

#[tauri::command]
pub fn flush_queued(state: State<'_, AppState>, task: u64, agent: u32) -> Res<()> {
    Ok(host::flush_queued(&state.host, task, agent)?)
}

#[tauri::command]
pub fn clear_queued(state: State<'_, AppState>, task: u64, agent: u32) -> Res<()> {
    Ok(host::clear_queued(&state.host, task, agent)?)
}

/// Async: it may wait for the agent to say whether it had read the message.
#[tauri::command]
pub async fn withdraw_waiting(app: AppHandle, task: u64, agent: u32, message: u64) -> Res<bool> {
    blocking(app, move |state| host::withdraw_waiting(&state.host, task, agent, message)).await
}

#[tauri::command]
pub fn move_waiting(state: State<'_, AppState>, task: u64, agent: u32, message: u64, before: Option<u64>) -> Res<bool> {
    Ok(host::move_waiting(&state.host, task, agent, message, before)?)
}

#[tauri::command]
pub async fn first_start_pending(app: AppHandle, task: u64, agent: u32) -> Res<bool> {
    blocking(app, move |state| host::first_start_pending(&state.host, task, agent)).await
}

#[tauri::command]
pub async fn unrecorded_turns(app: AppHandle, task: u64, agent: u32) -> Res<Option<Vec<view::TurnView>>> {
    blocking(app, move |state| host::unrecorded_turns(&state.host, task, agent)).await
}

/// Async: it may wait for the agent to tell.
#[tauri::command]
pub async fn chat_commands(app: AppHandle, task: u64, agent: u32) -> Res<Vec<ChatCommandView>> {
    blocking(app, move |state| host::chat_commands(&state.host, task, agent)).await
}

#[tauri::command]
pub async fn tool_detail(app: AppHandle, task: u64, agent: u32, call: String) -> Res<Option<duolo_engine::ToolDetail>> {
    blocking(app, move |state| host::tool_detail(&state.host, task, agent, call)).await
}

#[tauri::command]
pub fn stop_background(state: State<'_, AppState>, task: u64, agent: u32, id: String) -> Res<bool> {
    Ok(host::stop_background(&state.host, task, agent, id)?)
}

#[tauri::command]
pub async fn rewind_points(app: AppHandle, task: u64, agent: u32) -> Res<Vec<RewindPointView>> {
    blocking(app, move |state| host::rewind_points(&state.host, task, agent)).await
}

/// Async: the agent and git take a moment.
#[tauri::command]
pub async fn rewind_chat(app: AppHandle, task: u64, agent: u32, seq: u64, files: bool) -> Res<Option<crate::Error>> {
    blocking(app, move |state| host::rewind_chat(&state.host, task, agent, seq, files)).await
}

#[tauri::command]
pub fn send_waiting_now(state: State<'_, AppState>, task: u64, agent: u32, message: u64) -> Res<()> {
    Ok(host::send_waiting_now(&state.host, task, agent, message)?)
}

#[tauri::command]
pub async fn send_chat_context(
    app: AppHandle,
    task: u64,
    agent: u32,
    text: String,
    refs: Vec<serde_json::Value>,
    images: Vec<Image>,
) -> Res<()> {
    blocking(app, move |state| host::send_chat_context(&state.host, task, agent, text, refs, images)).await
}

#[tauri::command]
pub async fn insert_context(
    app: AppHandle,
    task: u64,
    agent: u32,
    session: u64,
    refs: Vec<serde_json::Value>,
) -> Res<()> {
    blocking(app, move |state| host::insert_context(&state.host, task, agent, session, refs)).await
}

#[tauri::command]
pub async fn send_text(app: AppHandle, task: u64, agent: u32, text: String, submit: bool) -> Res<()> {
    blocking(app, move |state| host::send_text(&state.host, task, agent, text, submit)).await
}

#[tauri::command]
pub fn resize(state: State<'_, AppState>, task: u64, agent: u32, rows: u16, cols: u16) {
    let _ = host::resize(&state.host, task, agent, rows, cols);
}

#[tauri::command]
pub async fn diff_stat(app: AppHandle, task: u64) -> Res<Option<DiffView>> {
    blocking(app, move |state| host::diff_stat(&state.host, task)).await
}

#[tauri::command]
pub async fn task_changes(app: AppHandle, task: u64) -> Res<view::ChangesView> {
    blocking(app, move |state| host::task_changes(&state.host, task)).await
}

#[tauri::command]
pub async fn file_diff(
    app: AppHandle,
    task: u64,
    from: String,
    to: String,
    path: String,
    old_path: Option<String>,
) -> Res<view::FileDiffView> {
    blocking(app, move |state| host::file_diff(&state.host, task, from, to, path, old_path)).await
}

#[tauri::command]
pub async fn task_files(app: AppHandle, task: u64) -> Res<view::TaskFilesView> {
    blocking(app, move |state| host::task_files(&state.host, task)).await
}

/// A call from a plugin's own panel, on its behalf (`Host::ui_call`): the plugin's capabilities apply. Takes as
/// long as the method needs (diffs, reviews), so off the main thread.
#[tauri::command]
pub async fn plugin_call(
    app: AppHandle,
    plugin: String,
    method: String,
    params: serde_json::Value,
) -> Res<serde_json::Value> {
    blocking(app, move |state| plugin_host(state)?.ui_call(&plugin, &method, params)).await
}

#[tauri::command]
pub async fn send_comments(app: AppHandle, task: u64, comments: Vec<duolo_engine::LineComment>) -> Res<()> {
    blocking(app, move |state| host::send_comments(&state.host, task, comments)).await
}

#[tauri::command]
pub async fn merge_task(
    app: AppHandle,
    task: u64,
    message: String,
    merge_commit: bool,
    base: Option<String>,
    into: Option<String>,
    push: Option<bool>,
) -> Res<view::MergedView> {
    blocking(app, move |state| host::merge_task(&state.host, task, message, merge_commit, base, into, push)).await
}

#[tauri::command]
pub async fn send_dictated(app: AppHandle, task: u64, agent: u32, text: String) -> Res<bool> {
    blocking(app, move |state| host::send_dictated(&state.host, task, agent, text)).await
}

#[tauri::command]
pub async fn push_merge(app: AppHandle, task: u64, into: Option<String>) -> Res<String> {
    blocking(app, move |state| host::push_merge(&state.host, task, into)).await
}

#[tauri::command]
pub async fn merge_check(app: AppHandle, task: u64) -> Res<view::MergeCheckView> {
    blocking(app, move |state| host::merge_check(&state.host, task)).await
}

#[tauri::command]
pub async fn pr_target(app: AppHandle, task: u64) -> Res<view::PrTargetView> {
    blocking(app, move |state| host::pr_target(&state.host, task)).await
}

#[tauri::command]
pub async fn hosting_check(app: AppHandle, task: u64) -> Res<Vec<view::HostingCheckView>> {
    blocking(app, move |state| host::hosting_check(&state.host, task)).await
}

#[tauri::command]
pub async fn hosted_review(
    app: AppHandle,
    task: u64,
    target: duolo_engine::hosted::Target,
    action: duolo_engine::hosted::Action,
) -> Res<view::HostedResult> {
    blocking(app, move |state| host::hosted_review(&state.host, task, target, action)).await
}

#[tauri::command]
pub async fn task_pull_requests(app: AppHandle, task: u64) -> Res<Vec<view::RepoPrView>> {
    blocking(app, move |state| host::task_pull_requests(&state.host, task)).await
}

#[tauri::command]
pub async fn create_pr(
    app: AppHandle,
    task: u64,
    message: String,
    title: String,
    body: String,
    base: String,
    draft: Option<bool>,
) -> Res<view::PullRequestView> {
    blocking(app, move |state| host::create_pr(&state.host, task, message, title, body, base, draft)).await
}

/// 在系统的文件管理器里打开目录。
#[tauri::command]
pub fn reveal(path: String) -> Res<()> {
    Ok(crate::platform::reveal(&PathBuf::from(path))?)
}

/// Test only the selected path. Folder access alone cannot prove a system-wide grant.
#[tauri::command]
pub async fn path_readable(path: String) -> Res<bool> {
    tauri::async_runtime::spawn_blocking(move || crate::platform::path_readable(std::path::Path::new(&path)))
        .await
        .or_internal()
}

/// Resolve links against the task directory, including the task's own WSL distro. `reveal`: shows the file in the
/// file manager instead of opening it.
#[tauri::command]
pub async fn open_document(
    app: AppHandle,
    path: String,
    worktree: String,
    host: Option<String>,
    task: Option<u64>,
    agent: Option<u32>,
    reveal: Option<bool>,
) -> Res<()> {
    if let Some(host) = host.as_deref().filter(|id| duolo_host::ssh::is_ssh(id)) {
        return crate::hosts::open_remote_document(app, host.to_string(), worktree, path).await;
    }
    let distro = host.map(|id| crate::hosts::distro(&app.state::<AppState>(), &id)).transpose()?;
    blocking(app, move |state| {
        let base = document_base(state, worktree, distro.as_deref(), task, agent);
        let open = if reveal == Some(true) { crate::platform::reveal_document } else { crate::platform::open_document };
        open(&path, &base.to_string_lossy(), distro.as_deref()).map_err(|err| document_error(err, path, &base))?;
        Ok(())
    })
    .await
}

/// A file for the side panel. `path` is resolved like in `open_document`, against `cwd`, the folder it was printed in
/// (default: the terminal's, else the task's). `line` is in the part of a long file returned; `exact`: see
/// `Previews::view`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn view_document(
    app: AppHandle,
    path: String,
    worktree: String,
    cwd: Option<String>,
    host: Option<String>,
    task: Option<u64>,
    agent: Option<u32>,
    line: Option<usize>,
    exact: Option<bool>,
) -> Res<view::DocumentView> {
    if let Some(host) = on_server(&host) {
        let asked = serde_json::json!({
            "path": path, "worktree": worktree, "cwd": cwd, "task": task, "agent": agent, "line": line, "exact": exact,
        });
        return crate::hosts::view_remote_document(app, host, worktree, asked).await;
    }
    let distro = host.map(|id| crate::hosts::distro(&app.state::<AppState>(), &id)).transpose()?;
    blocking(app, move |state| {
        let base = match cwd {
            Some(cwd) => PathBuf::from(cwd),
            None => document_base(state, worktree.clone(), distro.as_deref(), task, agent),
        };
        let view = state.previews.view(
            &path,
            &base.to_string_lossy(),
            &worktree,
            distro.as_deref(),
            line,
            exact == Some(true),
        );
        Ok(view.map_err(|err| document_error(err, path, &base))?)
    })
    .await
}

/// The server `host` is, reached over SSH: its files are only looked at from here, the server reads them.
fn on_server(host: &Option<String>) -> Option<String> {
    host.clone().filter(|id| duolo_host::ssh::is_ssh(id))
}

/// Runs `work` with the distro of the host a file is on, off the UI's threads.
async fn on_document<T: Send + 'static>(
    app: AppHandle,
    host: Option<String>,
    work: impl FnOnce(Option<&str>) -> anyhow::Result<T> + Send + 'static,
) -> Res<T> {
    let distro = host.map(|id| crate::hosts::distro(&app.state::<AppState>(), &id)).transpose()?;
    blocking(app, move |_| work(distro.as_deref())).await
}

/// The version of a file `view_document` showed as it is now, null when it is gone: asked again and again while the
/// file is open, to show what something else wrote.
#[tauri::command]
pub async fn document_version(
    app: AppHandle,
    path: String,
    worktree: String,
    host: Option<String>,
) -> Res<Option<String>> {
    if let Some(host) = on_server(&host) {
        return crate::hosts::remote_document_version(app, host, worktree, path).await;
    }
    on_document(app, host, move |distro| Ok(crate::documents::version(&path, &worktree, distro))).await
}

/// The whole of a file `view_document` showed, to edit it; null when it can only be shown. Paths here are a
/// `DocumentView`'s or from the file tree.
#[tauri::command]
pub async fn read_document(
    app: AppHandle,
    path: String,
    worktree: String,
    host: Option<String>,
) -> Res<Option<view::EditView>> {
    if on_server(&host).is_some() {
        return Ok(None);
    }
    on_document(app, host, move |distro| crate::documents::read(&path, &worktree, distro)).await
}

/// Saves an edited file; its version now. `version` is the one that was edited, null to write over any other; `format`
/// the one it had, to make it again.
#[tauri::command]
pub async fn save_document(
    app: AppHandle,
    path: String,
    worktree: String,
    host: Option<String>,
    content: String,
    version: Option<String>,
    format: Option<String>,
) -> Res<String> {
    on_document(app, host, move |distro| {
        crate::documents::save(&path, &worktree, distro, &content, version.as_deref(), format.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn create_document(
    app: AppHandle,
    path: String,
    worktree: String,
    host: Option<String>,
    folder: bool,
) -> Res<()> {
    on_document(app, host, move |distro| crate::documents::create(&path, &worktree, distro, folder)).await
}

#[tauri::command]
pub async fn rename_document(
    app: AppHandle,
    path: String,
    to: String,
    worktree: String,
    host: Option<String>,
) -> Res<()> {
    on_document(app, host, move |distro| crate::documents::rename(&path, &to, &worktree, distro)).await
}

#[tauri::command]
pub async fn trash_document(app: AppHandle, path: String, worktree: String, host: Option<String>) -> Res<()> {
    on_document(app, host, move |distro| crate::documents::trash(&path, &worktree, distro)).await
}

/// The folder of the user's notes, made on first use.
#[tauri::command]
pub async fn notes_dir(app: AppHandle) -> Res<String> {
    blocking(app, |_| Ok(duolo_engine::ops::notes_dir()?.display().to_string())).await
}

#[tauri::command]
pub async fn list_notes(app: AppHandle, query: String) -> Res<Vec<view::NoteView>> {
    blocking(app, move |_| {
        let notes = duolo_engine::ops::list_notes(&duolo_engine::ops::notes_dir()?, &query)?;
        Ok(notes.into_iter().map(Into::into).collect())
    })
    .await
}

/// The folder paths printed in a terminal are relative to: its shell's when known, else the task's.
fn document_base(
    state: &AppState,
    worktree: String,
    distro: Option<&str>,
    task: Option<u64>,
    agent: Option<u32>,
) -> PathBuf {
    let shell = task
        .zip(agent)
        .filter(|_| distro.is_none())
        .and_then(|(task, agent)| state.engine().session(key(task, agent))?.pid());
    shell.and_then(duolo_engine::terminal_directory).unwrap_or_else(|| PathBuf::from(worktree))
}

fn document_error(err: std::io::Error, path: String, base: &std::path::Path) -> UserError {
    if err.kind() != std::io::ErrorKind::PermissionDenied {
        return UserError::CannotOpenFile { path };
    }
    let path = match path.strip_prefix("~/") {
        Some(relative) => duolo_core::process::home_dir().join(relative),
        None => base.join(path),
    };
    UserError::ProjectAccessDenied { path: path.display().to_string() }
}

/// 在终端里打开目录。
#[tauri::command]
pub fn open_terminal(path: String) -> Res<()> {
    Ok(crate::platform::open_terminal(&PathBuf::from(path))?)
}

/// 剪贴板里的文件或图片对应的路径（粘贴给 Agent），只有文字时为空。见 `platform::clipboard_paths`。
#[tauri::command]
pub async fn clipboard_paths() -> Res<Vec<String>> {
    Ok(crate::platform::clipboard_paths()?)
}

/// 和手机之间的连接现在怎么样。
#[tauri::command]
pub fn link_status(state: State<'_, AppState>) -> duolo_link::Status {
    state.link.get().map_or(duolo_link::Status::Off, |(link, _)| link.status())
}

/// Pauses or resumes remote control from the phone (also in the tray menu while in the background).
#[tauri::command]
pub fn set_link_paused(state: State<'_, AppState>, paused: bool) {
    if let Some((link, _)) = state.link.get() {
        link.set_paused(paused);
    }
}

/// 配好对的手机。
#[tauri::command]
pub fn link_phones(state: State<'_, AppState>) -> Vec<duolo_link::PhoneView> {
    state.link.get().map_or_else(Vec::new, |(link, _)| link.phones())
}

#[tauri::command]
pub fn link_hide_previews(state: State<'_, AppState>, hide: Option<bool>) -> Res<bool> {
    let (link, _) = state.link.get().ok_or(UserError::LinkNotConfigured)?;
    if let Some(value) = hide {
        link.set_hide_push_details(value)?;
    }
    Ok(link.hide_push_details())
}

/// The QR code that installs the phone app (`<server>/app`); null when this computer has no server.
#[tauri::command]
pub fn link_install_code(state: State<'_, AppState>) -> Res<Option<duolo_link::InstallCode>> {
    let Some((link, _)) = state.link.get() else { return Ok(None) };
    Ok(link.install_code().map_err(link_error)?)
}

/// 生成给手机扫的配对二维码（要连服务器）。
#[tauri::command]
pub async fn link_pair(app: AppHandle) -> Res<duolo_link::Pairing> {
    blocking(app, |state| {
        let (link, _) = state.link.get().ok_or(UserError::LinkNotConfigured)?;
        link.pair().map_err(link_error)
    })
    .await
}

/// 解除一台手机。
#[tauri::command]
pub async fn link_unpair(app: AppHandle, id: String) -> Res<()> {
    blocking(app, move |state| {
        let (link, _) = state.link.get().ok_or(UserError::LinkNotConfigured)?;
        link.unpair(&id).map_err(link_error)
    })
    .await
}

#[tauri::command]
pub async fn lan_status(app: AppHandle) -> Res<duolo_host::lan::LanSnapshotView> {
    blocking(app, |state| host::lan_status(&state.host)).await
}

#[tauri::command]
pub async fn lan_set_enabled(app: AppHandle, enabled: bool) -> Res<duolo_host::lan::LanSnapshotView> {
    blocking(app, move |state| host::lan_set_enabled(&state.host, enabled)).await
}

#[tauri::command]
pub async fn lan_update_profile(
    app: AppHandle,
    display_name: String,
    bio: String,
    allowed_projects: Vec<String>,
    bots: Option<Vec<duolo_host::lan::LocalBotCard>>,
) -> Res<duolo_host::lan::LanSnapshotView> {
    blocking(app, move |state| host::lan_update_profile(&state.host, display_name, bio, allowed_projects, bots)).await
}

#[tauri::command]
pub async fn lan_create_invite(app: AppHandle) -> Res<duolo_host::lan::LanSnapshotView> {
    blocking(app, |state| host::lan_create_invite(&state.host)).await
}

#[tauri::command]
pub async fn lan_redeem_invite(
    app: AppHandle,
    payload: String,
    code: Option<String>,
) -> Res<duolo_host::lan::LanSnapshotView> {
    blocking(app, move |state| host::lan_redeem_invite(&state.host, payload, code)).await
}

#[tauri::command]
pub async fn lan_request_pair(
    app: AppHandle,
    peer_id: String,
    addr: String,
) -> Res<duolo_host::lan::LanPairingChallenge> {
    blocking(app, move |state| host::lan_request_pair(&state.host, peer_id, addr)).await
}

#[tauri::command]
pub async fn lan_respond_pair(
    app: AppHandle,
    request_id: String,
    accept: bool,
) -> Res<duolo_host::lan::LanSnapshotView> {
    blocking(app, move |state| host::lan_respond_pair(&state.host, request_id, accept)).await
}

#[tauri::command]
pub async fn lan_update_peer_addr(
    app: AppHandle,
    peer_id: String,
    addr: String,
) -> Res<duolo_host::lan::LanSnapshotView> {
    blocking(app, move |state| host::lan_update_peer_addr(&state.host, peer_id, addr)).await
}

#[tauri::command]
pub async fn lan_unpair(app: AppHandle, peer_id: String) -> Res<duolo_host::lan::LanSnapshotView> {
    blocking(app, move |state| host::lan_unpair(&state.host, peer_id)).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn lan_send_message(
    app: AppHandle,
    peer_id: String,
    kind: String,
    text: String,
    project_id: Option<String>,
    reply_to_id: Option<String>,
    target_bot_id: Option<String>,
    target_bot_name: Option<String>,
) -> Res<duolo_host::lan::LanMutationReceipt> {
    blocking(app, move |state| {
        host::lan_send_message(
            &state.host,
            peer_id,
            kind,
            text,
            project_id,
            reply_to_id,
            target_bot_id,
            target_bot_name,
        )
    })
    .await
}

#[tauri::command]
pub async fn lan_send_file(app: AppHandle, peer_id: String, path: String) -> Res<duolo_host::lan::LanMutationReceipt> {
    blocking(app, move |state| host::lan_send_file(&state.host, peer_id, path)).await
}

#[tauri::command]
pub async fn lan_investigate_exchange(app: AppHandle, exchange_id: String) -> Res<duolo_host::lan::LanSnapshotView> {
    blocking(app, move |state| host::lan_investigate_exchange(&state.host, exchange_id)).await
}

#[tauri::command]
pub async fn lan_send_draft_reply(
    app: AppHandle,
    exchange_id: String,
    text: String,
    expected_generation: Option<u64>,
) -> Res<duolo_host::lan::LanMutationReceipt> {
    blocking(app, move |state| host::lan_send_draft_reply(&state.host, exchange_id, text, expected_generation)).await
}

#[tauri::command]
pub async fn lan_dismiss_exchange(
    app: AppHandle,
    exchange_id: String,
    expected_generation: Option<u64>,
) -> Res<duolo_host::lan::LanMutationReceipt> {
    blocking(app, move |state| host::lan_dismiss_exchange(&state.host, exchange_id, expected_generation)).await
}

/// 配好对的手机能不能打开这台电脑本机的网页。
#[tauri::command]
pub fn link_localhost(state: State<'_, AppState>) -> bool {
    let path = state.paths().settings_file();
    crate::phone::localhost_enabled(&Settings::load(&path).unwrap_or_default())
}

#[tauri::command]
pub fn set_link_localhost(state: State<'_, AppState>, on: bool) -> Res<()> {
    let path = state.paths().settings_file();
    Settings::update(&path, |s| s.phone_localhost = Some(on))?;
    if let Some((_, host)) = state.link.get() {
        host.set_localhost(on);
    }
    Ok(())
}

/// Whether paired phones can see the tasks' terminals and type into them.
#[tauri::command]
pub fn link_terminal(state: State<'_, AppState>) -> bool {
    let path = state.paths().settings_file();
    Settings::load(&path).unwrap_or_default().phone_terminal()
}

#[tauri::command]
pub fn set_link_terminal(state: State<'_, AppState>, on: bool) -> Res<()> {
    let path = state.paths().settings_file();
    Settings::update(&path, |s| s.phone_terminal = Some(on))?;
    if let Some((_, host)) = state.link.get() {
        host.set_terminal(on);
    }
    Ok(())
}

/// 连服务器失败：连不上和被拒绝分开说。
fn link_error(err: anyhow::Error) -> anyhow::Error {
    if err.downcast_ref::<UserError>().is_some() {
        return err;
    }
    eprintln!("link: {err:#}");
    match err.downcast_ref::<duolo_link::ApiError>() {
        Some(_) => UserError::LinkRefused.into(),
        None => UserError::LinkOffline.into(),
    }
}

/// 用默认浏览器打开网址（终端里按住 ⌘ / Ctrl 点链接）。
#[tauri::command]
pub fn open_url(url: String) -> Res<()> {
    Ok(crate::platform::open_url(&url)?)
}

/// Whether the site can't be shown in the side panel; fails when nothing answers there.
#[tauri::command]
pub async fn refuses_frames(url: String) -> Res<bool> {
    let asked = tauri::async_runtime::spawn_blocking(move || crate::pages::refuses_frames(&url));
    Ok(asked.await.map_err(anyhow::Error::from)??)
}

/// Opens the desktop app that shares an agent's account (its plugin's `[account].apps`), to ask its AI for help.
/// Off the main thread: the system may take a while to start it.
#[tauri::command]
pub async fn open_agent_app(app: AppHandle, agent: String) -> Res<()> {
    blocking(app, move |state| {
        // The engine is let go at once: starting the app can take a while.
        let plugin = state.engine().agents().get(&AgentKind(agent))?.clone();
        // Gone since it was found (uninstalled): named by the agent, as it has no path any more.
        let path = plugin.installed_app_path().ok_or(UserError::CannotOpenFile { path: plugin.name().to_string() })?;
        if crate::platform::open_app(&path) {
            Ok(())
        } else {
            Err(UserError::CannotOpenFile { path: path.display().to_string() }.into())
        }
    })
    .await
}

// ---- 语音 ----

/// Voice never asks the server to clean the transcript up: what was heard live goes as soon as recognition ends,
/// rather than after another round trip to a model. (`voice.organize` and the saved setting stay, unused.)
const NO_CLEANUP: bool = false;

/// 界面里的语音设置。
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct VoiceSettings {
    /// Voice input is on at all (unset in an older UI's request: unchanged).
    #[serde(default)]
    enabled: Option<bool>,
    organize: bool,
    /// 要认准的词。
    #[serde(default)]
    words: Vec<String>,
    /// The voice shortcut's preset id (see `voice_key::Preset`).
    #[serde(default)]
    shortcut: Option<String>,
}

#[tauri::command]
pub fn get_voice_settings(state: State<'_, AppState>) -> Res<VoiceSettings> {
    let (organize, path) = {
        let engine = state.engine();
        (engine.config().voice.organize, engine.paths().settings_file())
    };
    let settings = Settings::load(&path)?;
    Ok(VoiceSettings {
        enabled: Some(settings.voice_enabled()),
        organize: settings.voice_organize.unwrap_or(organize),
        words: settings.voice_words,
        shortcut: Some(crate::voice_key::Preset::from_id(settings.voice_shortcut.as_deref()).id().into()),
    })
}

#[tauri::command]
pub fn set_voice_settings(app: AppHandle, state: State<'_, AppState>, voice: VoiceSettings) -> Res<()> {
    let path = state.paths().settings_file();
    let mut settings = Settings::load(&path)?;
    settings.voice_organize = Some(voice.organize);
    settings.voice_words = duolo_voice::clean_words(&voice.words);
    if let Some(on) = voice.enabled {
        settings.voice_enabled = Some(on);
    }
    let shortcut = voice.shortcut.map(|id| crate::voice_key::Preset::from_id(Some(&id)));
    if let Some(preset) = shortcut {
        settings.voice_shortcut = Some(preset.id().into());
    }
    settings.save(&path)?;
    if let Some(preset) = shortcut.filter(|p| *p != crate::voice_key::preset()) {
        crate::voice_key::set_preset(preset);
        crate::refresh_menu(&app);
    }
    apply_voice_switch(&app, settings.voice_enabled());
    let _ = tauri::Emitter::emit(&app, "voice-switch", settings.voice_enabled());
    Ok(())
}

/// Voice input turned on or off: the menu item, the push-to-talk key, and a recording under way.
pub fn apply_voice_switch(app: &AppHandle, on: bool) {
    #[cfg(target_os = "macos")]
    crate::update_native_menu_item(app, "duolo-edit-menu", "duolo:voice", on);
    if crate::voice_key::set_enabled(on) && !on {
        cancel_recording(&app.state::<AppState>());
    }
}

/// Whether the voice shortcut works, or another program holds it.
#[tauri::command]
pub fn voice_key_status() -> Res<crate::voice_key::VoiceKeyStatus> {
    crate::voice_key::generation()?;
    Ok(crate::voice_key::status())
}

#[tauri::command]
pub async fn request_system_permission(pane: String) -> Res<&'static str> {
    let permission = tauri::async_runtime::spawn_blocking(move || match pane.as_str() {
        "microphone" => crate::platform::microphone_permission(true),
        "notifications" => crate::platform::request_notification_permission(),
        "accessibility" => crate::platform::accessibility_permission(true),
        _ => crate::platform::SystemPermission::Unknown,
    })
    .await
    .or_internal()?;
    Ok(permission.code())
}

/// Open the relevant OS settings page.
#[tauri::command]
pub fn open_system_settings(pane: String) -> Res<()> {
    crate::platform::open_settings(&pane).map_err(|_| UserError::SystemSettingsUnavailable.into())
}

/// 开始录音：连上 Duolo 服务器，带上 `task` 的热词和最近的对话（新建任务时只有项目名）。
#[tauri::command]
pub async fn voice_start(
    app: AppHandle,
    task: Option<u64>,
    project: Option<String>,
    on_capture: Channel<bool>,
) -> Res<()> {
    let generation = crate::voice_key::generation()?;
    eprintln!("voice: start (task {task:?})");
    // Make both stop and discard available before the service handshake.
    let control = std::sync::Arc::new(duolo_voice::RecordingControl::default());
    {
        let state = app.state::<AppState>();
        let mut slot = state.voice_control.lock().unwrap_or_else(|p| p.into_inner());
        crate::voice_key::check(generation)?;
        if let Some(old) = slot.replace(control.clone()) {
            old.cancel();
        }
    }
    blocking(app, move |state| {
        // Permission is requested separately, before starting a recording.
        use crate::platform::SystemPermission;
        if matches!(
            crate::platform::microphone_permission(false),
            SystemPermission::Denied | SystemPermission::NotDetermined
        ) {
            return Err(UserError::VoicePermission.into());
        }
        if control.is_cancelled() {
            return Err(UserError::NotRecording.into());
        }
        let words = Settings::load(&state.paths().settings_file()).unwrap_or_default().voice_words;
        // A remote host's project is named here by its own id.
        let project = project.map(|p| duolo_host::hosts::project_on(&p).map_or(p.clone(), |(_, id)| id.to_string()));
        // A WSL host's task: its words come from its host (asked before taking the engine's lock).
        let remote = task.and_then(|id| {
            let hosts = state.hosts.get()?;
            let (host, id) = hosts.task_on(id)?;
            let args = serde_json::json!({ "task": id });
            // Recording starts without the task's words rather than waiting for a host that hangs.
            let found = hosts.call_within(&host, "voice_source", args, std::time::Duration::from_secs(3)).ok()?;
            serde_json::from_value::<Option<host::VoiceSource>>(found).ok().flatten()
        });
        let (paths, server, hints) = {
            let engine = state.engine();
            let hints = match &remote {
                Some(source) => duolo_voice::hints(&duolo_voice::HintSource {
                    project: source.project.as_deref().or(project.as_deref()),
                    task_title: Some(&source.title),
                    branch: Some(&source.branch),
                    words: &words,
                    events: &source.events,
                }),
                None => {
                    let task = task.and_then(|id| engine.state().task(TaskId(id)));
                    let events = task.and_then(|t| engine.events_since(t.id, 0).ok()).unwrap_or_default();
                    let project_name = task.and_then(|t| engine.state().project(&t.project)).map(|p| p.name.as_str());
                    duolo_voice::hints(&duolo_voice::HintSource {
                        project: project_name.or(project.as_deref()),
                        task_title: task.map(|t| t.title.as_str()),
                        branch: task.map(|t| t.branch.as_str()),
                        words: &words,
                        events: &events,
                    })
                }
            };
            (engine.paths().clone(), engine.config().server.clone(), hints)
        };
        crate::voice_key::check(generation)?;
        let recorder = duolo_voice::start_cancellable(&paths, &server, hints, NO_CLEANUP, control.clone(), || {
            crate::voice_key::set_recording(true);
            if control.is_cancelled() || on_capture.send(true).is_err() {
                control.cancel();
                crate::voice_key::set_recording(false);
            }
        })
        .inspect_err(|e| {
            crate::voice_key::set_recording(false);
            eprintln!("voice: cannot start: {e:#}");
            duolo_core::errors::failed("voice.start", e);
        })?;
        let mut slot = state.recorder.lock().unwrap_or_else(|p| p.into_inner());
        if let Err(err) = crate::voice_key::check(generation) {
            drop(slot);
            recorder.cancel();
            return Err(err.into());
        }
        if control.is_cancelled() {
            drop(slot);
            recorder.cancel();
            return Err(UserError::NotRecording.into());
        }
        if let Some(old) = slot.replace(recorder) {
            old.cancel();
        }
        Ok(())
    })
    .await
}

/// 录音中目前听到的内容和音量。
#[tauri::command]
pub fn voice_status(state: State<'_, AppState>) -> Res<VoiceStatus> {
    crate::voice_key::generation()?;
    let recorder = state.recorder.lock().unwrap_or_else(|p| p.into_inner());
    Ok(match recorder.as_ref() {
        Some(r) => VoiceStatus { text: r.partial(), level: r.level() },
        None => VoiceStatus { text: String::new(), level: None },
    })
}

#[derive(Debug, serde::Serialize)]
pub struct VoiceStatus {
    text: String,
    /// 0~1；还没收到声音时为空。
    level: Option<f32>,
}

/// Stop collecting samples without discarding the audio awaiting the handshake.
#[tauri::command]
pub fn voice_stop_capture(state: State<'_, AppState>) -> Res<()> {
    let slot = state.voice_control.lock().unwrap_or_else(|p| p.into_inner());
    slot.as_ref().ok_or(UserError::NotRecording)?.stop();
    drop(slot);
    crate::voice_key::set_recording(false);
    Ok(())
}

#[tauri::command]
pub fn voice_cancel(state: State<'_, AppState>) {
    cancel_recording(&state);
}

pub(crate) fn cancel_recording(state: &AppState) {
    if let Some(control) = state.voice_control.lock().unwrap_or_else(|p| p.into_inner()).take() {
        control.cancel();
    }
    crate::voice_key::set_recording(false);
    if let Some(recorder) = state.recorder.lock().unwrap_or_else(|p| p.into_inner()).take() {
        recorder.cancel();
    }
}

/// 结束录音，返回原话和服务器整理后的指令（没开整理或整理失败时为 None）。
#[tauri::command]
pub async fn voice_finish(state: State<'_, AppState>) -> Res<VoiceResult> {
    let generation = crate::voice_key::generation()?;
    crate::voice_key::set_recording(false);
    let recorder = state.recorder.lock().unwrap_or_else(|p| p.into_inner()).take().ok_or(UserError::NotRecording)?;
    let transcript = tauri::async_runtime::spawn_blocking(move || recorder.finish()).await.or_internal()??;
    crate::voice_key::check(generation)?;
    Ok(VoiceResult { raw: transcript.raw, organized: transcript.organized })
}

#[derive(Debug, serde::Serialize)]
pub struct VoiceResult {
    raw: String,
    organized: Option<String>,
}

// ---- 语言 ----

/// 用户选择的界面语言：`auto` 或语言代码。
#[tauri::command]
pub fn get_language(state: State<'_, AppState>) -> Res<String> {
    let path = state.paths().settings_file();
    Ok(Settings::load(&path)?.language)
}

#[tauri::command]
pub fn set_language(state: State<'_, AppState>, language: String) -> Res<()> {
    let path = state.paths().settings_file();
    let mut settings = Settings::load(&path)?;
    settings.language = language;
    Ok(settings.save(&path)?)
}

/// 系统的首选语言列表（如 `zh-Hans-CN`）。网页引擎里的 navigator.languages 不一定反映系统设置，以这里为准。
#[tauri::command]
pub fn system_languages() -> Vec<String> {
    sys_locale::get_locales().collect()
}

/// 界面确定了实际使用的语言后调用：菜单和审阅结论跟着切换。
#[tauri::command]
pub fn apply_locale(app: AppHandle, locale: String) -> Res<()> {
    crate::apply_locale(&app, &locale).or_internal()
}

/// 界面里的报错写到 stderr，方便排查。
#[tauri::command]
pub fn log(message: String) {
    eprintln!("[ui] {message}");
}

/// Records an exception in the UI (`duolo_core::errors`); its text goes to [`log`].
#[tauri::command]
pub fn ui_error(error: duolo_core::errors::UiError) {
    duolo_core::errors::ui(error);
}

/// A command that failed, as the UI tells of it (`app/src/lib/invoke.ts`).
#[derive(serde::Deserialize)]
pub struct FailedCommand {
    name: String,
    code: String,
    cause: Option<String>,
    /// For `duolo.log` on this computer only.
    message: Option<String>,
    /// On this computer: what is known of its agent goes in the record, not which one it is.
    task: Option<u64>,
    agent: Option<u32>,
    /// `plugin_call`: whose, and which of its commands.
    plugin: Option<String>,
    call: Option<String>,
}

/// Records that a command the UI called failed: its name, the error's kind and what is known of the agent it was about.
/// What the error said goes to `duolo.log`.
#[tauri::command]
pub fn command_failed(state: State<'_, AppState>, failed: FailedCommand) {
    let FailedCommand { mut name, code, cause, message, task, agent, plugin, call } = failed;
    if let Some(plugin) = &plugin {
        // An installed plugin's id and commands are its author's words.
        let builtin = state.plugins.get().is_some_and(|host| host.is_builtin(plugin));
        let call = call.unwrap_or_default().replace('/', ".");
        name = if builtin { format!("{name}.{plugin}.{call}") } else { format!("{name}.installed") };
    }
    if worth_a_line(&name, &code) {
        let task = task.map(|task| format!(" (task {task})")).unwrap_or_default();
        let message: String = message.unwrap_or_default().chars().take(MESSAGE_CHARS).collect();
        eprintln!("command {name}{task} failed, {code}: {}", message.replace(['\r', '\n'], " / "));
    }
    let facts = task.map(|task| {
        let engine = state.engine();
        let key = agent.map(|agent| key(task, agent)).or_else(|| engine.writer_of(TaskId(task)));
        key.map(|key| engine.agent_facts(key)).unwrap_or_default()
    });
    duolo_core::errors::failure_with(&format!("command.{name}"), &code, cause.as_deref(), facts.unwrap_or_default());
}

const MESSAGE_CHARS: usize = 1000;

/// A command asked every few seconds may fail each time: the same failure is written once in a while.
fn worth_a_line(name: &str, code: &str) -> bool {
    use std::time::{Duration, Instant};
    const AGAIN: Duration = Duration::from_secs(5 * 60);
    static WRITTEN: std::sync::Mutex<Vec<(String, Instant)>> = std::sync::Mutex::new(Vec::new());
    let what = format!("{name} {code}");
    let mut written = WRITTEN.lock().unwrap_or_else(|p| p.into_inner());
    written.retain(|(_, at)| at.elapsed() < AGAIN);
    let fresh = written.iter().all(|(other, _)| *other != what);
    if fresh {
        written.push((what, Instant::now()));
    }
    fresh
}

/// Whether error records are sent to Duolo's developers (docs/error-reporting.md).
#[tauri::command]
pub fn error_reports(state: State<'_, AppState>) -> duolo_core::reports::State {
    duolo_host::reports::current_state(&state)
}

#[tauri::command]
pub async fn set_error_reports(app: AppHandle, on: bool) -> Res<()> {
    blocking(app, move |state| duolo_host::reports::set_enabled(state, on)).await
}

#[tauri::command]
pub fn sent_error_reports(state: State<'_, AppState>) -> Vec<duolo_core::reports::Sent> {
    duolo_host::reports::history(&state)
}

/// The logs to send to Duolo's developers, for the user to look through first.
#[tauri::command]
pub async fn diagnostics(app: AppHandle) -> Res<duolo_host::reports::Bundle> {
    blocking(app, |state| Ok(duolo_host::reports::bundle(state))).await
}

/// Sends them as the user left them; returns the number to quote.
#[tauri::command]
pub async fn send_diagnostics(app: AppHandle, text: String) -> Res<String> {
    blocking(app, move |state| duolo_host::reports::send_bundle(state, &text)).await
}

#[tauri::command]
pub fn sent_diagnostics(state: State<'_, AppState>) -> Vec<duolo_host::reports::SentBundle> {
    duolo_host::reports::bundles_sent(&state)
}

#[tauri::command]
pub async fn delete_diagnostics(app: AppHandle, id: String) -> Res<()> {
    blocking(app, move |state| duolo_host::reports::delete_bundle(state, &id)).await
}

/// The UI got the request to quit and handles it (see `request_quit`). Waits its turn behind the other commands
/// (`crate::in_order`), as the `quit_options` it asks for next: while those are stuck, the system's dialog must ask.
#[tauri::command]
pub fn quit_seen(state: State<'_, AppState>) {
    state.quit_seen.store(true, Ordering::Relaxed);
}

/// What quitting should do, and what would stop with it (see `QuitOptionsView`).
#[tauri::command]
pub fn quit_options(app: AppHandle, state: State<'_, AppState>, show_dialog: Option<bool>) -> view::QuitOptionsView {
    let options = current_quit_options(&state);
    if show_dialog == Some(true)
        && options.needs_dialog()
        && app
            .get_webview_window("main")
            .is_some_and(|w| !w.is_visible().unwrap_or(true) || w.is_minimized().unwrap_or(false))
    {
        crate::show_main_window(&app);
    }
    options
}

pub(crate) fn current_quit_options(state: &AppState) -> view::QuitOptionsView {
    let (paths, live, kept, keeps, automations) = {
        let mut engine = state.engine();
        (
            engine.paths().clone(),
            // The hosts' too: quitting ends their `duolo serve` (docs/design/wsl-host.md), but not a server's.
            engine.live_agent_count() + state.remote.live_agents(),
            engine.kept_agent_count(),
            engine.keeps_agents(),
            engine.state().automations.iter().filter(|a| a.enabled).count(),
        )
    };
    let remembered = Settings::load(&paths.settings_file()).unwrap_or_default().on_quit();
    let phones = state.link.get().map_or(0, |(link, _)| link.phones().len());
    view::QuitOptionsView { remembered, live, kept, keeps, phones, automations }
}

/// Keeps Duolo running in the background instead of quitting; `remember` makes it the answer from now on.
#[tauri::command]
pub fn go_background(app: AppHandle, remember: bool) -> Res<()> {
    if remember {
        set_on_quit(app.clone(), Some(OnQuit::Background))?;
    }
    crate::background::enter(&app);
    Ok(())
}

/// Quits; `stop`: every agent stops first, otherwise those that can go on do. `remember` makes it the answer from now
/// on.
#[tauri::command]
pub fn quit(app: AppHandle, stop: bool, remember: Option<bool>) -> Res<()> {
    if remember == Some(true) {
        set_on_quit(app.clone(), Some(if stop { OnQuit::Stop } else { OnQuit::Leave }))?;
    }
    crate::quit_now(&app, stop);
    Ok(())
}

/// What quitting does from now on: `None` asks each time again (Settings → General).
#[tauri::command]
pub fn set_on_quit(app: AppHandle, choice: Option<OnQuit>) -> Res<()> {
    let path = app.state::<AppState>().paths().settings_file();
    Ok(Settings::update(&path, |s| s.set_on_quit(choice))?)
}

/// Starting at login and staying awake (Settings → General).
#[tauri::command]
pub fn background_settings(app: AppHandle) -> view::BackgroundSettingsView {
    let path = app.state::<AppState>().paths().settings_file();
    let settings = Settings::load(&path).unwrap_or_default();
    view::BackgroundSettingsView {
        launch_at_login: crate::platform::launch_at_login(&app.config().identifier),
        login_asked: settings.login_asked.unwrap_or(false),
        keep_awake: settings.keep_awake(),
    }
}

#[tauri::command]
pub fn set_launch_at_login(app: AppHandle, on: bool) -> Res<()> {
    crate::platform::set_launch_at_login(&app.config().identifier, on)?;
    set_login_asked(app)
}

/// The question about starting at login (asked once, after the first phone pairs) was answered.
#[tauri::command]
pub fn set_login_asked(app: AppHandle) -> Res<()> {
    let path = app.state::<AppState>().paths().settings_file();
    Ok(Settings::update(&path, |s| {
        s.login_asked = Some(true);
        s.login_offer_pending = false;
    })?)
}

#[tauri::command]
pub fn set_keep_awake(app: AppHandle, on: bool) -> Res<()> {
    let state = app.state::<AppState>();
    let path = state.paths().settings_file();
    Settings::update(&path, |s| s.keep_awake = Some(on))?;
    state.keep_awake.store(on, Ordering::Relaxed);
    Ok(())
}

/// Whether usage statistics are shared (Settings → General, the first run).
#[tauri::command]
pub fn usage_sharing(app: AppHandle) -> view::UsageSharingView {
    let state = app.state::<AppState>();
    let engine = state.engine();
    let settings = Settings::load(&engine.paths().settings_file()).unwrap_or_else(|_| Settings::lost());
    view::UsageSharingView {
        on: settings.shares_usage(),
        available: duolo_host::stats::available(&engine.config().server),
    }
}

#[tauri::command]
pub fn set_share_usage(app: AppHandle, on: bool) -> Res<()> {
    let paths = app.state::<AppState>().engine().paths().clone();
    Settings::update(&paths.settings_file(), |s| s.share_usage = Some(on))?;
    if !on {
        duolo_host::stats::forget(&paths)?;
    }
    Ok(())
}

/// Whether Duolo quit during the first-run guide: it opens again.
#[tauri::command]
pub fn first_run_unfinished(app: AppHandle) -> bool {
    let path = app.state::<AppState>().paths().settings_file();
    Settings::load(&path).is_ok_and(|s| s.first_run_over == Some(false))
}

/// The UI started without the first-run guide or it was left (`over`), or it opened.
#[tauri::command]
pub fn set_first_run_over(app: AppHandle, over: bool) -> Res<()> {
    let path = app.state::<AppState>().paths().settings_file();
    if Settings::load(&path)?.first_run_over != Some(over) {
        Settings::update(&path, |s| s.first_run_over = Some(over))?;
    }
    Ok(())
}

/// Why this computer was offline for phones in the last 30 days (Settings → Phone).
#[tauri::command]
pub fn offline_summary(state: State<'_, AppState>) -> crate::uptime::OfflineSummary {
    let root = state.paths().root().to_path_buf();
    crate::uptime::summary(&root)
}

/// 一种 Agent 的账号和各自的登录状态（每个账号查一次，同时查）。
#[tauri::command]
pub async fn agent_accounts(app: AppHandle, agent: String) -> Res<Vec<view::AccountView>> {
    blocking(app, move |state| host::agent_accounts(&state.host, agent)).await
}

/// 选账号：之后启动的用它。
#[tauri::command]
pub fn choose_account(state: State<'_, AppState>, agent: String, id: String) -> Res<()> {
    Ok(host::choose_account(&state.host, agent, id)?)
}

/// Names an account; an empty name goes back to who is signed in.
#[tauri::command]
pub fn rename_account(state: State<'_, AppState>, agent: String, id: String, name: String) -> Res<()> {
    Ok(host::rename_account(&state.host, agent, id, name)?)
}

/// Leaves an account out when switching automatically, or no longer.
#[tauri::command]
pub fn pause_account(state: State<'_, AppState>, agent: String, id: String, paused: bool) -> Res<()> {
    Ok(host::pause_account(&state.host, agent, id, paused)?)
}

/// Puts an agent's accounts in this order, which is also the one they are switched in.
#[tauri::command]
pub fn order_accounts(state: State<'_, AppState>, agent: String, ids: Vec<String>) -> Res<()> {
    Ok(host::order_accounts(&state.host, agent, ids)?)
}

/// Removes an account: one added in Duolo is deleted, another sign-in only taken off the list. Moves its folder, and
/// the credential store may ask the user first.
#[tauri::command]
pub async fn remove_account(app: AppHandle, agent: String, id: String) -> Res<()> {
    blocking(app, move |state| host::remove_account(&state.host, agent, id)).await
}

/// Saves values for reading an account's usage in the system's credential store, which may ask the user first.
#[tauri::command]
pub async fn set_usage_keys(
    app: AppHandle,
    agent: String,
    id: String,
    keys: std::collections::BTreeMap<String, Option<String>>,
) -> Res<()> {
    blocking(app, move |state| host::set_usage_keys(&state.host, agent, id, keys)).await
}

/// How many of an agent's accounts were taken off the list and can be brought back.
#[tauri::command]
pub fn removed_accounts(state: State<'_, AppState>, agent: String) -> Res<usize> {
    Ok(host::removed_accounts(&state.host, agent)?)
}

/// Lists the accounts taken off the list again.
#[tauri::command]
pub fn restore_accounts(state: State<'_, AppState>, agent: String) -> Res<()> {
    Ok(host::restore_accounts(&state.host, agent)?)
}

/// The user signed an account in with the setup dialog: switching may use it again.
#[tauri::command]
pub fn account_signed_in(state: State<'_, AppState>, agent: String, id: String) -> Res<()> {
    Ok(host::account_signed_in(&state.host, agent, id)?)
}

/// A usage-limit reset may have been used in the agent itself: reads the account's usage, so what waits for it goes on.
#[tauri::command]
pub async fn limit_reset_used(app: AppHandle, agent: String, id: String) -> Res<bool> {
    blocking(app, move |state| host::limit_reset_used(&state.host, agent, id)).await
}

/// The models an agent offers with an account (the new-task panel's model menu); listing them again takes seconds.
#[tauri::command]
pub async fn agent_models(
    app: AppHandle,
    agent: String,
    account: Option<String>,
    refresh: String,
) -> Res<view::ModelsView> {
    blocking(app, move |state| host::agent_models(&state.host, agent, account, refresh)).await
}

/// Return the current account and cached quota immediately for the sidebar.
/// An explicit refresh waits for the provider, subject to the cache's rate limit.
#[tauri::command]
pub async fn account_usage(app: AppHandle, task: u64, force: Option<bool>) -> Res<Option<view::UsageView>> {
    blocking(app, move |state| host::account_usage(&state.host, task, force)).await
}

/// The tokens the agents used in the last `days` days, the days starting `offset` minutes from UTC. Reads the agents'
/// session records: off the UI thread.
#[tauri::command]
pub async fn token_usage(app: AppHandle, days: u32, offset: i32) -> Res<duolo_core::tokens::TokenReport> {
    blocking(app, move |state| host::token_usage(&state.host, days, offset)).await
}

/// Spends one of the account's usage-limit resets: `reset`, `nothingToReset` or `noCredit`. Asks the provider: off the
/// UI thread.
#[tauri::command]
pub async fn reset_usage_limit(app: AppHandle, agent: String, id: String) -> Res<String> {
    blocking(app, move |state| host::reset_usage_limit(&state.host, agent, id)).await
}

/// 一种 Agent 所有账号的额度（详情里的"其他账号"、设置里的账号列表），顺序和 `accounts` 一样。
#[tauri::command]
pub async fn agent_usage(app: AppHandle, agent: String, force: Option<bool>) -> Res<Vec<view::UsageView>> {
    blocking(app, move |state| host::agent_usage(&state.host, agent, force)).await
}

/// 额度用完时自动换账号。
#[tauri::command]
pub fn auto_switch_account(state: State<'_, AppState>) -> Option<bool> {
    state.engine().auto_switch_account()
}

#[tauri::command]
pub fn set_auto_switch_account(state: State<'_, AppState>, on: bool) -> Res<()> {
    Ok(state.engine().set_auto_switch_account(on)?)
}

/// 换账号时上下文太大就开新会话接着做。
#[tauri::command]
pub fn fresh_session_on_switch(state: State<'_, AppState>) -> bool {
    state.engine().fresh_session_on_switch()
}

#[tauri::command]
pub fn set_fresh_session_on_switch(state: State<'_, AppState>, on: bool) -> Res<()> {
    Ok(state.engine().set_fresh_session_on_switch(on)?)
}

/// 设置里的通知开关，和现在有没有系统的通知权限。
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationSettings {
    #[serde(flatten)]
    prefs: crate::alerts::NotifyPrefs,
    /// `granted`、`denied`、`notDetermined` 或 `unknown`（这个系统上查不到）。
    permission: &'static str,
    microphone: &'static str,
    accessibility: &'static str,
}

#[tauri::command]
pub async fn notification_settings(app: AppHandle) -> Res<NotificationSettings> {
    let prefs = app.state::<AppState>().alerts.prefs();
    // 问系统要等它回答，放到后台线程。
    let permission = tauri::async_runtime::spawn_blocking(crate::platform::notify_permission)
        .await
        .unwrap_or(crate::platform::SystemPermission::Unknown);
    Ok(NotificationSettings {
        prefs,
        permission: permission.code(),
        microphone: crate::platform::microphone_permission(false).code(),
        accessibility: crate::platform::accessibility_permission(false).code(),
    })
}

#[tauri::command]
pub fn set_notification_settings(state: State<'_, AppState>, prefs: crate::alerts::NotifyPrefs) -> Res<()> {
    state.alerts.set_prefs(prefs);
    let path = state.paths().settings_file();
    Ok(Settings::update(&path, |s| {
        s.notify_needs_you = Some(prefs.needs_you);
        s.notify_done = Some(prefs.done);
    })?)
}

/// 界面右侧正在显示的任务：窗口在前台时，这些任务不发通知。
#[tauri::command]
pub fn set_viewing(state: State<'_, AppState>, tasks: Vec<u64>) {
    state.alerts.set_viewing(tasks);
}

/// The same queue serves explicit enable requests and installations completing with the window closed.
#[tauri::command]
pub fn request_plugin_consent(app: AppHandle, id: String, fingerprint: Option<String>) {
    app.state::<AppState>().confirmations.request_front(id, fingerprint);
    let _ = app.emit("desktop-prompts-changed", ());
}

#[tauri::command]
pub fn finish_plugin_consent(state: State<'_, AppState>, id: String, fingerprint: Option<String>) {
    state.confirmations.finish(&duolo_host::confirmations::Request { id, fingerprint });
}

/// Peeking leaves the request pending across window hides and WebView reloads. Only the normal
/// fingerprint-checked enable command can grant permissions.
#[tauri::command]
pub async fn next_desktop_prompt(app: AppHandle) -> Res<Option<view::DesktopPrompt>> {
    let Some(window) = app.get_webview_window("main") else { return Ok(None) };
    if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
        return Ok(None);
    }
    let app_id = app.config().identifier.clone();
    blocking(app, move |state| {
        while let Some(request) = state.confirmations.front() {
            let host = plugin_host(state)?;
            if let Some(info) = host
                .plugins()
                .into_iter()
                .find(|p| p.ok && !p.enabled && p.id == request.id && p.fingerprint == request.fingerprint)
            {
                let node = info.needs_node.then(|| host.node());
                return Ok(Some(view::DesktopPrompt::Plugin { plugin: Box::new(info.into()), node }));
            }
            state.confirmations.finish(&request);
        }
        if state.link.get().is_some_and(|(link, _)| link.has_phones()) {
            let path = state.paths().settings_file();
            if Settings::load(&path)?.login_offer_pending && !crate::platform::launch_at_login(&app_id) {
                return Ok(Some(view::DesktopPrompt::Login));
            }
        }
        Ok(None)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clone_made_before_is_known_by_its_address() {
        let dir = tempfile::tempdir().unwrap();
        let (source, dest) = (dir.path().join("api"), dir.path().join("group").join("api"));
        std::fs::create_dir(&source).unwrap();
        duolo_git::init_repo(&source).unwrap();
        let url = format!("file://{}", source.display());
        assert!(!cloned_from(&dest, &url), "nothing there yet");
        duolo_git::clone(&url, &dest).unwrap();
        assert!(cloned_from(&dest, &url));
        assert!(cloned_from(&dest, &format!("{url}/")));
        assert!(!cloned_from(&dest, "https://github.com/o/other.git"), "another repository in the way");
    }
}
