//! 界面调用的命令。每个命令只做参数转换，具体逻辑都在 `duolo-engine` 里。

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use duolo_core::{AgentKey, AgentKind, AutomationId, Command, CommandResult, ProjectId, TaskEvent, TaskId};
use duolo_core::{Permission, Settings, Surface, TaskToolbar, UserError, VoiceConfig};
use duolo_engine::{automation, check_environment, ops, AutomationDraft, Size, TaskOptions};
use duolo_plugin_api::protocol::{task_source, SourceDraft};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::view::{
    self, AppUpdateView, AppearanceView, CheckView, DiffView, PluginView, ReleaseView, Snapshot, UpdatesView,
};
use crate::view::{IssueDraftView, IssueView};
use crate::{AppState, Res};

/// 在后台线程里做费时间的事。
async fn blocking<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppState) -> anyhow::Result<T> + Send + 'static,
) -> Res<T> {
    Ok(tauri::async_runtime::spawn_blocking(move || work(&app.state::<AppState>())).await??)
}

fn key(task: u64, agent: u32) -> AgentKey {
    AgentKey { task: TaskId(task), agent }
}

#[tauri::command]
pub fn snapshot(state: State<'_, AppState>) -> Snapshot {
    state.snapshot(&mut state.engine())
}

/// 启动时发现的问题（数据文件损坏后恢复了、配置写错了），界面提示一次。
#[tauri::command]
pub fn startup_notices(state: State<'_, AppState>) -> Vec<crate::Error> {
    state.engine().take_notices().into_iter().map(Into::into).collect()
}

/// 检查 git、Agent CLI 和语音。会运行几个 `--version`，放到后台线程执行。
#[tauri::command]
pub async fn environment(state: State<'_, AppState>) -> Res<Vec<CheckView>> {
    let (mut config, agents) = {
        let engine = state.engine();
        (engine.config().clone(), engine.available_agents())
    };
    config.voice = voice_config(&state);
    let checks = tauri::async_runtime::spawn_blocking(move || check_environment(&config, &agents)).await?;
    Ok(checks.into_iter().map(Into::into).collect())
}

/// 启动时或通过 `duolo <目录>` 请求打开的项目，取一次后清空。
#[tauri::command]
pub fn take_open_request(state: State<'_, AppState>) -> Option<String> {
    state.open_request.lock().unwrap_or_else(|p| p.into_inner()).take()
}

#[tauri::command]
pub async fn add_project(state: State<'_, AppState>, path: String) -> Res<String> {
    Ok(state.engine().add_project(&PathBuf::from(path))?.0)
}

/// 侧边栏里拖动项目：把 `project` 挪到 `before` 前面，`before` 为空时挪到最后。
#[tauri::command]
pub fn move_project(state: State<'_, AppState>, project: String, before: Option<String>) -> Res<()> {
    Ok(state.engine().move_project(&ProjectId(project), before.map(ProjectId).as_ref())?)
}

/// 侧边栏的项目是否按最近动过的排。
#[tauri::command]
pub fn projects_by_recent(state: State<'_, AppState>) -> bool {
    state.projects_by_recent.load(Ordering::Relaxed)
}

#[tauri::command]
pub fn set_projects_by_recent(state: State<'_, AppState>, on: bool) -> Res<()> {
    let path = state.engine().paths().settings_file();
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
        let path = state.engine().paths().settings_file();
        Settings::update(&path, |s| s.dispatch_enabled = Some(on))?;
        duolo_engine::dispatch::suspend_if_disabled(&state.engine);
        Ok(())
    })
    .await
}

/// The task toolbar as the user arranged it: hidden buttons and their order.
#[tauri::command]
pub fn task_toolbar(state: State<'_, AppState>) -> TaskToolbar {
    let path = state.engine().paths().settings_file();
    Settings::load(&path).unwrap_or_default().task_toolbar.normalized()
}

#[tauri::command]
pub fn set_task_toolbar(state: State<'_, AppState>, toolbar: TaskToolbar) -> Res<()> {
    let path = state.engine().paths().settings_file();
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
) -> Res<u64> {
    let opts = TaskOptions {
        repo: repo.map(PathBuf::from),
        base,
        branch,
        title: None,
        writer: writer.map(AgentKind),
        reviewer: reviewer.map(AgentKind),
        surface: surface.map(|s| if s == "chat" { Surface::Chat } else { Surface::Terminal }),
        issue: issue.map(Into::into),
        permission,
        origin: None,
    };
    blocking(app, move |state| ops::create_task(&state.engine, &ProjectId(project), &prompt, &opts))
        .await
        .map(|id| id.0)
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

/// 任务第 `after` 条之后的事件（`after` 为 0 时是全部）。新事件通过 `task-events` 推送。
#[tauri::command]
pub fn task_events(state: State<'_, AppState>, task: u64, after: u64) -> Res<Vec<TaskEvent>> {
    Ok(state.engine().events_since(TaskId(task), after)?)
}

/// 执行一条命令（和手机端发来的命令同一套格式）。
#[tauri::command]
pub async fn execute(app: AppHandle, command: Command) -> Res<CommandResult> {
    blocking(app, move |state| Ok(ops::execute(&state.engine, command))).await
}

/// The plugin host, or "unavailable" before it has started.
fn plugin_host(state: &AppState) -> Result<&duolo_plugin_host::Host, duolo_core::UserError> {
    state.plugins.get().ok_or(duolo_core::UserError::PluginUnavailable { plugin: String::new() })
}

/// Whether an enabled sidebar contribution supplies the account usage meter.
#[tauri::command]
pub fn usage_meter_enabled(state: State<'_, AppState>) -> Res<bool> {
    Ok(plugin_host(&state)?.native_accounts().usage_meter)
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
        let dir = state.engine().paths().plugins().display().to_string();
        let plugins: Vec<view::PluginInfoView> = host.plugins().into_iter().map(Into::into).collect();
        let node = plugins.iter().any(|p| p.info.needs_node).then(|| host.node());
        Ok(view::PluginsView {
            plugins,
            widgets: host.widgets(),
            views: host.views(),
            natives: host.natives(),
            project_actions: host.project_actions(),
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
        let paths = state.engine().paths().clone();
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
        let paths = state.engine().paths().clone();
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
        duolo_plugin_host::install::remove(state.engine().paths(), &id)?;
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

/// 可用的 Agent 插件：名字和图标。
#[tauri::command]
pub fn agent_plugins(state: State<'_, AppState>) -> Vec<PluginView> {
    state.engine().agents().iter().map(Into::into).collect()
}

/// Settings → Appearance: themes and the current choice. Reads plugin files, so not under the engine lock.
#[tauri::command]
pub async fn appearance(app: AppHandle) -> Res<AppearanceView> {
    blocking(app, |state| {
        let paths = state.engine().paths().clone();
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
        let paths = state.engine().paths().clone();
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

/// Saves the volume (0–100) of plugin sounds and whether they are muted.
#[tauri::command]
pub fn set_sound(state: State<'_, AppState>, volume: u8, muted: bool) -> Res<()> {
    let path = state.engine().paths().settings_file();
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
    let installable = crate::updater::check(&app).await;
    let (duolo, latest) = others.await?;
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
        agents: latest.into_iter().map(|(kind, version)| (kind.0, version)).collect(),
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

/// AI 起好名字后，换掉任务自动起的分支名。
#[tauri::command]
pub async fn rename_branch(state: State<'_, AppState>, task: u64, branch: String) -> Res<()> {
    Ok(state.engine().rename_branch(TaskId(task), &branch)?)
}

#[tauri::command]
pub async fn rename_task(state: State<'_, AppState>, task: u64, title: String) -> Res<()> {
    Ok(state.engine().rename_task(TaskId(task), &title)?)
}

/// 项目里的 git 仓库。`name` 是相对项目文件夹的路径，项目本身就是仓库时为空。
#[tauri::command]
pub async fn project_repos(state: State<'_, AppState>, project: String) -> Res<Vec<RepoView>> {
    let root = state
        .engine()
        .state()
        .project(&ProjectId(project))
        .map(|p| p.root.clone())
        .ok_or(UserError::ProjectNotFound)?;
    let folder = root.clone();
    let repos = tauri::async_runtime::spawn_blocking(move || duolo_engine::repos_in(&folder)).await?;
    Ok(repos
        .into_iter()
        .map(|path| RepoView {
            name: path.strip_prefix(&root).map(|p| p.display().to_string()).unwrap_or_default(),
            path: path.display().to_string(),
        })
        .collect())
}

/// 在项目里建一个 git 仓库：`name` 为空时把项目文件夹本身初始化为仓库，否则新建子文件夹。返回仓库路径。
#[tauri::command]
pub async fn add_repo(app: AppHandle, project: String, name: Option<String>) -> Res<String> {
    blocking(app, move |state| ops::add_repo(&state.engine, &ProjectId(project), name.as_deref()))
        .await
        .map(|dir| dir.display().to_string())
}

/// 设置项目的初始化命令（新任务建好 worktree 后在任务里另开的终端里运行）。空的就是不运行。
#[tauri::command]
pub fn set_project_setup(state: State<'_, AppState>, project: String, command: Option<String>) -> Res<()> {
    Ok(state.engine().set_project_setup(&ProjectId(project), command.as_deref())?)
}

/// 新任务会从项目里复制哪些被 git 忽略的文件：项目里各个仓库有没有 `.worktreeinclude`，
/// 现在会复制的文件（相对项目文件夹）。要运行 git，放到后台线程。
#[tauri::command]
pub async fn setup_preview(state: State<'_, AppState>, project: String) -> Res<SetupPreview> {
    let root = state
        .engine()
        .state()
        .project(&ProjectId(project))
        .map(|p| p.root.clone())
        .ok_or(UserError::ProjectNotFound)?;
    Ok(tauri::async_runtime::spawn_blocking(move || {
        let mut preview = SetupPreview { include_file: false, files: Vec::new() };
        for repo in duolo_engine::repos_in(&root) {
            preview.include_file |= repo.join(duolo_git::INCLUDE_FILE).is_file();
            let files = duolo_git::ignored_to_copy(&repo).unwrap_or_default();
            let prefix = repo.strip_prefix(&root).unwrap_or(&repo).to_path_buf();
            preview.files.extend(files.into_iter().map(|f| prefix.join(f).display().to_string()));
        }
        preview
    })
    .await?)
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupPreview {
    include_file: bool,
    files: Vec<String>,
}

/// 仓库的本地分支，当前分支在最前面。
#[tauri::command]
pub async fn branches(repo: String) -> Res<Vec<String>> {
    Ok(tauri::async_runtime::spawn_blocking(move || duolo_git::branches(&PathBuf::from(repo))).await??)
}

/// 这台 Mac 上常见代码目录里、还没有添加为项目的 git 仓库。
#[tauri::command]
pub async fn discover_repos(state: State<'_, AppState>) -> Res<Vec<RepoView>> {
    let added: Vec<_> = state.engine().state().projects.iter().filter_map(|p| duolo_git::file_id(&p.root)).collect();
    let roots = code_dirs();
    let found = tauri::async_runtime::spawn_blocking(move || duolo_git::find_repos(&roots, 40)).await?;
    Ok(found
        .into_iter()
        .filter(|path| duolo_git::file_id(path).is_none_or(|id| !added.contains(&id)))
        .map(|path| RepoView {
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            path: path.display().to_string(),
        })
        .collect())
}

#[derive(Debug, serde::Serialize)]
pub struct RepoView {
    name: String,
    path: String,
}

/// 放代码的常见目录，存在的才返回。Duolo 自己的目录排在最前面。
fn code_dirs() -> Vec<PathBuf> {
    let Some(home) = home() else { return Vec::new() };
    CODE_DIRS.iter().map(|d| home.join(d)).filter(|d| d.is_dir()).collect()
}

const CODE_DIRS: &[&str] = &[
    // Duolo 自己的（见 duolo_core::process::projects_dir）。
    "DuoloProjects",
    "projects",
    "Projects",
    "code",
    "Code",
    "src",
    "dev",
    "Developer",
    "workspace",
    "work",
    "repos",
    "github",
    "git",
];

fn home() -> Option<PathBuf> {
    Some(duolo_core::process::home_dir()).filter(|p| !p.as_os_str().is_empty())
}

fn projects_dir() -> PathBuf {
    duolo_core::process::projects_dir()
}

/// 新建文件夹和克隆仓库默认放在哪里（界面里显示给用户）。
#[tauri::command]
pub fn projects_home() -> String {
    projects_dir().display().to_string()
}

/// 新建一个文件夹作为项目（初始化为 git 仓库）。`parent` 为空时放在 `~/DuoloProjects`。
#[tauri::command]
pub async fn create_project_folder(state: State<'_, AppState>, name: String, parent: Option<String>) -> Res<String> {
    let parent = parent.map(PathBuf::from).unwrap_or_else(projects_dir);
    Ok(state.engine().create_project_folder(&parent, &name)?.0)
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
        .filter(|_| url.contains('/') || url.contains(':'))
        .ok_or_else(|| UserError::InvalidCloneUrl { url: url.clone() })?;
    let dest = projects_dir().join(&name);
    if dest.exists() {
        return Err(UserError::PathExists { path: dest.display().to_string() }.into());
    }
    let target = dest.clone();
    state.clone_cancel.store(false, Ordering::SeqCst);
    blocking(app, move |state| {
        duolo_git::clone_with_progress(&url, &target, &state.clone_cancel, |p| {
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
    .await?;
    Ok(state.engine().add_project(&dest)?.0)
}

/// 取消正在进行的克隆：结束 git，删掉克隆了一半的目录。
#[tauri::command]
pub fn cancel_clone(state: State<'_, AppState>) {
    state.clone_cancel.store(true, Ordering::SeqCst);
}

/// 用户在 CLI 里第一次输入的内容作为任务的需求，补上标题；`branch` 是 AI 起的分支名（可以为空）。
#[tauri::command]
pub async fn name_task(state: State<'_, AppState>, task: u64, prompt: String, branch: Option<String>) -> Res<()> {
    Ok(state.engine().name_task(TaskId(task), &prompt, branch.as_deref())?)
}

/// 关闭任务，返回没提交的改动保存到了哪里。
#[tauri::command]
pub async fn close_task(app: AppHandle, task: u64) -> Res<ClosedView> {
    let closed = blocking(app, move |state| ops::close_task(&state.engine, TaskId(task))).await?;
    Ok(ClosedView { saved_to: closed.saved_to, left_at: closed.left_at.map(|p| p.display().to_string()) })
}

/// 移除项目：先关闭它的任务（没提交的改动提交到各自的分支），再从列表里去掉，磁盘上的文件夹不动。
/// 返回关掉的任务各自把改动存到了哪个分支。
#[tauri::command]
pub async fn remove_project(app: AppHandle, project: String) -> Res<Vec<ClosedView>> {
    let closed = blocking(app, move |state| {
        let project = ProjectId(project);
        ops::remove_project(&state.engine, &project)
    })
    .await?;
    Ok(closed
        .into_iter()
        .map(|c| ClosedView { saved_to: c.saved_to, left_at: c.left_at.map(|p| p.display().to_string()) })
        .collect())
}

/// 新建、修改定时任务时填的内容。
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationInput {
    name: String,
    /// 每次在这个项目里新建任务；为空时不针对哪个项目。
    project: Option<String>,
    /// 发进这个任务接着对话。
    task: Option<u64>,
    prompt: String,
    agent: Option<String>,
    base: Option<String>,
    cron: String,
}

impl From<AutomationInput> for AutomationDraft {
    fn from(input: AutomationInput) -> Self {
        Self {
            name: input.name,
            project: input.project.map(ProjectId),
            task: input.task.map(TaskId),
            prompt: input.prompt,
            agent: input.agent.map(AgentKind),
            base: input.base,
            cron: input.cron,
        }
    }
}

/// 新建定时任务（`id` 为空）或修改已有的，返回它的编号。
#[tauri::command]
pub async fn save_automation(state: State<'_, AppState>, id: Option<u64>, input: AutomationInput) -> Res<u64> {
    let mut engine = state.engine();
    match id {
        Some(id) => engine.update_automation(AutomationId(id), input.into()).map(|()| id),
        None => engine.add_automation(input.into()).map(|id| id.0),
    }
    .map_err(Into::into)
}

#[tauri::command]
pub async fn remove_automation(state: State<'_, AppState>, id: u64) -> Res<()> {
    Ok(state.engine().remove_automation(AutomationId(id))?)
}

#[tauri::command]
pub async fn set_automation_enabled(state: State<'_, AppState>, id: u64, enabled: bool) -> Res<()> {
    Ok(state.engine().set_automation_enabled(AutomationId(id), enabled)?)
}

/// 立即运行一次：记下请求，马上检查一遍（建任务要几秒，不占着界面）。返回新建的任务。
#[tauri::command]
pub async fn run_automation(app: AppHandle, id: u64) -> Res<Vec<u64>> {
    app.state::<AppState>().engine().request_automation_run(AutomationId(id))?;
    let started = blocking(app, |state| Ok(automation::run_due(&state.engine))).await?;
    Ok(started.into_iter().map(|t| t.0).collect())
}

/// 时间表下一次的时间（Unix 秒），编辑时预览用；时间表不合法时报错。
#[tauri::command]
pub async fn preview_schedule(cron: String) -> Res<Option<u64>> {
    automation::parse_cron(&cron)?;
    Ok(automation::next_run(&cron, duolo_core::text::now_secs()))
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosedView {
    saved_to: Option<String>,
    left_at: Option<String>,
}

/// 找不到命令时再读一遍登录 shell 的 PATH 再试一次：启动时可能没读到，或者是刚装好的。
#[tauri::command]
pub async fn start_agent(app: AppHandle, task: u64, agent: u32) -> Res<()> {
    blocking(app, move |state| {
        let result = state.engine().start_agent(key(task, agent));
        #[cfg(unix)]
        if let Err(err) = &result {
            let not_found = err.chain().any(|e| matches!(e.downcast_ref(), Some(UserError::CommandNotFound { .. })));
            if not_found && crate::shell_env::refresh_path() {
                return state.engine().start_agent(key(task, agent));
            }
        }
        result
    })
    .await
}

/// 换个方式运行写代码的 Agent：`terminal` 或 `chat`，接着同一个会话。
#[tauri::command]
pub async fn set_surface(state: State<'_, AppState>, task: u64, surface: String) -> Res<()> {
    let surface = if surface == "chat" { Surface::Chat } else { Surface::Terminal };
    Ok(state.engine().set_surface(TaskId(task), surface)?)
}

/// 换这个任务的权限（`null` 回到按设置）：聊天模式下马上生效；在终端里运行的下次启动生效，`restart` 时马上重新启动。
#[tauri::command]
pub async fn set_task_permission(
    state: State<'_, AppState>,
    task: u64,
    permission: Option<Permission>,
    restart: bool,
) -> Res<()> {
    Ok(state.engine().set_task_permission(TaskId(task), permission, restart)?)
}

/// 设置里的权限和每种 Agent 多带的参数、环境变量。
#[tauri::command]
pub fn launch_settings(state: State<'_, AppState>) -> view::LaunchSettingsView {
    let path = state.engine().paths().settings_file();
    Settings::load(&path).unwrap_or_default().into()
}

#[tauri::command]
pub fn set_launch_settings(state: State<'_, AppState>, settings: view::LaunchSettingsView) -> Res<()> {
    let path = state.engine().paths().settings_file();
    Ok(Settings::update(&path, |s| {
        s.permission = Some(settings.permission);
        s.agent_permissions = settings.agent_permissions;
        s.agent_args = settings.agent_args.into_iter().filter(|(_, args)| !args.trim().is_empty()).collect();
        s.agent_env = settings.agent_env.into_iter().filter(|(_, env)| !env.is_empty()).collect();
    })?)
}

#[tauri::command]
pub async fn start_reviewer(state: State<'_, AppState>, task: u64) -> Res<u32> {
    Ok(state.engine().start_reviewer(TaskId(task))?.agent)
}

/// 换写代码的 Agent：原来的停下，`kind` 在同一个 worktree 里接着做，交接说明后面带上 `request`。返回接手的 Agent。
#[tauri::command]
pub async fn switch_writer(app: AppHandle, task: u64, kind: String, request: Option<String>) -> Res<u32> {
    let request = request.unwrap_or_default();
    blocking(app, move |state| ops::switch_writer(&state.engine, TaskId(task), AgentKind(kind), &request))
        .await
        .map(|key| key.agent)
}

/// 换账号时开了新会话后，改为接回原来的会话。返回接回的 Agent。
#[tauri::command]
pub fn resume_earlier_session(state: State<'_, AppState>, task: u64) -> Res<u32> {
    Ok(state.engine().resume_earlier_session(TaskId(task))?.agent)
}

/// 分出新任务：照着现在的代码新建 worktree，`kind` 带着交接说明和 `request` 接着做，原来的任务不停。返回新任务。
#[tauri::command]
pub async fn fork_task(app: AppHandle, task: u64, kind: String, request: String) -> Res<u64> {
    blocking(app, move |state| ops::fork_task(&state.engine, TaskId(task), AgentKind(kind), &request))
        .await
        .map(|id| id.0)
}

/// 在任务里开一个终端（用户自己的 shell，在任务的工作目录里）。返回它的编号。
#[tauri::command]
pub async fn open_shell(state: State<'_, AppState>, task: u64) -> Res<u32> {
    Ok(state.engine().open_shell(TaskId(task))?.agent)
}

/// Opens a shell in the task with the agent's start command typed, not run, to see why it quit right away.
#[tauri::command]
pub async fn open_launch_shell(state: State<'_, AppState>, task: u64, agent: u32) -> Res<u32> {
    Ok(state.engine().open_launch_shell(key(task, agent))?.agent)
}

/// 关掉任务里另开的终端。
#[tauri::command]
pub async fn close_shell(state: State<'_, AppState>, task: u64, agent: u32) -> Res<()> {
    Ok(state.engine().close_shell(key(task, agent))?)
}

/// 换审阅的 Agent，下一次审阅起生效。
#[tauri::command]
pub async fn set_reviewer(state: State<'_, AppState>, task: u64, kind: String) -> Res<()> {
    Ok(state.engine().set_reviewer(TaskId(task), AgentKind(kind))?)
}

/// 在后台审阅任务的改动。`reviewer` 是这次叫谁来审（会记住），不给就用上次叫的。
#[tauri::command]
pub async fn start_review(state: State<'_, AppState>, task: u64, reviewer: Option<String>) -> Res<()> {
    let mut engine = state.engine();
    match reviewer {
        Some(kind) => engine.review_with(TaskId(task), AgentKind(kind))?,
        None => engine.start_review(TaskId(task))?,
    }
    Ok(())
}

#[tauri::command]
pub fn cancel_review(state: State<'_, AppState>, task: u64) {
    state.engine().cancel_review(TaskId(task));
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
    let path = state.engine().paths().settings_file();
    Ok(Settings::update(&path, |s| {
        s.patrols.insert(id, on);
        s.patrols_asked = Some(true);
    })?)
}

/// "Turn on patrols?" on the home: `on` keeps all on (the default), otherwise turns all off; not asked again.
#[tauri::command]
pub fn answer_patrols(state: State<'_, AppState>, on: bool) -> Res<()> {
    let path = state.engine().paths().settings_file();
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
    Settings::load(&state.engine().paths().settings_file()).unwrap_or_default().bot_autonomy()
}

/// Choosing a level replaces any per-risk switches saved by older versions, so the level is what applies.
#[tauri::command]
pub fn set_bot_autonomy(state: State<'_, AppState>, level: duolo_core::Autonomy) -> Res<()> {
    let path = state.engine().paths().settings_file();
    Ok(Settings::update(&path, |s| {
        s.bot_autonomy = Some(level);
        s.bot_approval.clear();
    })?)
}

#[tauri::command]
pub fn discard_plan(state: State<'_, AppState>, plan: u64) -> Res<()> {
    Ok(state.engine().discard_plan(plan)?)
}

/// 你对审阅里一条"不改"的决定：`accepted` 同意不改，`must_fix` 还是要改。
#[tauri::command]
pub fn decide_finding(state: State<'_, AppState>, task: u64, item: u32, decision: String) -> Res<()> {
    let decision = match decision.as_str() {
        "accepted" => duolo_core::Decision::Accepted,
        _ => duolo_core::Decision::MustFix,
    };
    Ok(state.engine().decide_finding(TaskId(task), item, decision)?)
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
pub fn write(state: State<'_, AppState>, task: u64, agent: u32, data: String) -> Res<()> {
    Ok(state.engine().write(key(task, agent), data.as_bytes())?)
}

/// 在 Agent 的输入框里换行（⇧↵）。
#[tauri::command]
pub fn newline(state: State<'_, AppState>, task: u64, agent: u32) -> Res<()> {
    Ok(state.engine().newline(key(task, agent))?)
}

#[tauri::command]
pub async fn send_text(app: AppHandle, task: u64, agent: u32, text: String, submit: bool) -> Res<()> {
    blocking(app, move |state| {
        let key = key(task, agent);
        if submit {
            ops::submit(&state.engine, key, &text)
        } else {
            state.engine().paste(key, &text, false)
        }
    })
    .await
}

/// 一个 Agent 终端的尺寸：分屏时两格各是各的。
#[tauri::command]
pub fn resize(state: State<'_, AppState>, task: u64, agent: u32, rows: u16, cols: u16) {
    state.engine().set_agent_size(key(task, agent), Size::new(rows, cols));
}

#[tauri::command]
pub async fn diff_stat(app: AppHandle, task: u64) -> Res<Option<DiffView>> {
    blocking(app, move |state| {
        // 第一次要等后台算完；太久就先不显示，界面过几秒会再问。
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let (stat, pending) = {
                let mut engine = state.engine();
                (engine.diff_stat(TaskId(task)), engine.diff_pending(TaskId(task)))
            };
            if !pending || Instant::now() >= deadline {
                return Ok(stat.map(Into::into));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    })
    .await
}

/// 任务改了哪些文件（包括没提交的改动和新文件）。
#[tauri::command]
pub async fn task_changes(app: AppHandle, task: u64) -> Res<view::ChangesView> {
    blocking(app, move |state| ops::task_changes(&state.engine, TaskId(task)).map(Into::into)).await
}

/// 一个文件的 diff，`from` / `to` 是 `task_changes` 给的。
#[tauri::command]
pub async fn file_diff(
    app: AppHandle,
    task: u64,
    from: String,
    to: String,
    path: String,
    old_path: Option<String>,
) -> Res<view::FileDiffView> {
    blocking(app, move |state| {
        ops::task_file_diff(&state.engine, TaskId(task), &from, &to, &path, old_path.as_deref()).map(Into::into)
    })
    .await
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

/// 把 diff 上的留言发给写代码的 Agent。
#[tauri::command]
pub async fn send_comments(app: AppHandle, task: u64, comments: Vec<duolo_engine::LineComment>) -> Res<()> {
    // The prompt hooks may take a moment: off the main thread.
    blocking(app, move |state| ops::send_comments(&state.engine, TaskId(task), &comments)).await
}

/// 提交没提交的改动，把任务的分支合并进基准分支。不能快进时 `merge_commit` 为 true 才建合并提交。
#[tauri::command]
pub async fn merge_task(app: AppHandle, task: u64, message: String, merge_commit: bool) -> Res<view::MergedView> {
    blocking(app, move |state| {
        let result = ops::merge_task(&state.engine, TaskId(task), &message, merge_commit)?;
        Ok(view::MergedView {
            base: result.merged.base,
            commit: result.merged.commit,
            fast_forward: result.merged.fast_forward,
            committed: result.committed,
            worktree: result.merged.worktree.map(|p| p.display().to_string()),
        })
    })
    .await
}

/// PR 能合并到远程的哪些分支、默认哪个。
#[tauri::command]
pub async fn pr_target(app: AppHandle, task: u64) -> Res<view::PrTargetView> {
    blocking(app, move |state| {
        let target = ops::pr_target(&state.engine, TaskId(task))?;
        Ok(view::PrTargetView {
            remote: target.remote,
            head: target.head,
            branches: target.branches,
            base: target.base,
        })
    })
    .await
}

/// 提交没提交的改动，推送任务的分支，用 `gh` 创建合并到远程 `base` 分支的 PR。
#[tauri::command]
pub async fn create_pr(
    app: AppHandle,
    task: u64,
    message: String,
    title: String,
    body: String,
    base: String,
) -> Res<view::PullRequestView> {
    blocking(app, move |state| {
        let pr = ops::pull_request(&state.engine, TaskId(task), &message, &title, &body, Some(&base))?;
        Ok(view::PullRequestView { url: pr.url, existed: pr.existed })
    })
    .await
}

/// 在系统的文件管理器里打开目录。
#[tauri::command]
pub fn reveal(path: String) -> Res<()> {
    Ok(crate::platform::reveal(&PathBuf::from(path))?)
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
    state.link.get().map(|(link, _)| link.phones()).unwrap_or_default()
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

/// 配好对的手机能不能打开这台电脑本机的网页。
#[tauri::command]
pub fn link_localhost(state: State<'_, AppState>) -> bool {
    let path = state.engine().paths().settings_file();
    crate::phone::localhost_enabled(&Settings::load(&path).unwrap_or_default())
}

#[tauri::command]
pub fn set_link_localhost(state: State<'_, AppState>, on: bool) -> Res<()> {
    let path = state.engine().paths().settings_file();
    Settings::update(&path, |s| s.phone_localhost = Some(on))?;
    if let Some((_, host)) = state.link.get() {
        host.set_localhost(on);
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

// ---- 语音 ----

/// 实际使用的语音配置：是否整理按界面里的设置。
fn voice_config(state: &AppState) -> VoiceConfig {
    let (mut config, settings_path) = {
        let engine = state.engine();
        (engine.config().voice.clone(), engine.paths().settings_file())
    };
    let settings = Settings::load(&settings_path).unwrap_or_default();
    if let Some(organize) = settings.voice_organize {
        config.organize = organize;
    }
    config
}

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
    })
}

#[tauri::command]
pub fn set_voice_settings(app: AppHandle, state: State<'_, AppState>, voice: VoiceSettings) -> Res<()> {
    let path = state.engine().paths().settings_file();
    let mut settings = Settings::load(&path)?;
    settings.voice_organize = Some(voice.organize);
    settings.voice_words = duolo_voice::clean_words(&voice.words);
    if let Some(on) = voice.enabled {
        settings.voice_enabled = Some(on);
    }
    settings.save(&path)?;
    apply_voice_switch(&app, settings.voice_enabled());
    let _ = tauri::Emitter::emit(&app, "voice-switch", settings.voice_enabled());
    Ok(())
}

/// Voice input turned on or off: the menu item, the push-to-talk key, and a recording under way.
pub fn apply_voice_switch(app: &AppHandle, on: bool) {
    #[cfg(target_os = "macos")]
    crate::update_native_menu_item(app, "duolo-edit-menu", "duolo:voice", on);
    if crate::fnkey::set_enabled(on) && !on {
        cancel_recording(&app.state::<AppState>());
    }
}

/// 按住 Fn 说话是否可用。
#[tauri::command]
pub fn fn_key_status() -> Res<crate::fnkey::FnKeyStatus> {
    crate::fnkey::generation()?;
    Ok(crate::fnkey::status())
}

/// 弹出系统的辅助功能授权提示。
#[tauri::command]
pub fn request_fn_key_permission() -> Res<()> {
    crate::fnkey::generation()?;
    crate::fnkey::request_permission();
    Ok(())
}

/// 打开系统设置的对应页面（麦克风、辅助功能、键盘…）。
#[tauri::command]
pub fn open_system_settings(pane: String) -> Res<()> {
    Ok(crate::platform::open_settings(&pane)?)
}

/// 开始录音：连上 Duolo 服务器，带上 `task` 的热词和最近的对话（新建任务时只有项目名）。
#[tauri::command]
pub async fn voice_start(app: AppHandle, task: Option<u64>, project: Option<String>) -> Res<()> {
    let generation = crate::fnkey::generation()?;
    eprintln!("voice: start (task {task:?})");
    blocking(app, move |state| {
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let mut slot = state.voice_cancel.lock().unwrap_or_else(|p| p.into_inner());
            crate::fnkey::check(generation)?;
            if let Some(old) = slot.replace(cancelled.clone()) {
                old.store(true, Ordering::SeqCst);
            }
        }
        let words = Settings::load(&state.engine().paths().settings_file()).unwrap_or_default().voice_words;
        let (paths, server, hints) = {
            let engine = state.engine();
            let task = task.and_then(|id| engine.state().task(TaskId(id)));
            let events = task.and_then(|t| engine.events_since(t.id, 0).ok()).unwrap_or_default();
            let project_name = task.and_then(|t| engine.state().project(&t.project)).map(|p| p.name.as_str());
            let hints = duolo_voice::hints(&duolo_voice::HintSource {
                project: project_name.or(project.as_deref()),
                task_title: task.map(|t| t.title.as_str()),
                branch: task.map(|t| t.branch.as_str()),
                words: &words,
                events: &events,
            });
            (engine.paths().clone(), engine.config().server.clone(), hints)
        };
        let organize = voice_config(state).organize;
        crate::fnkey::check(generation)?;
        let recorder = duolo_voice::start_cancellable(&paths, &server, hints, organize, cancelled.clone())
            .inspect_err(|e| eprintln!("voice: cannot start: {e:#}"))?;
        let mut slot = state.recorder.lock().unwrap_or_else(|p| p.into_inner());
        if let Err(err) = crate::fnkey::check(generation) {
            drop(slot);
            recorder.cancel();
            return Err(err.into());
        }
        if cancelled.load(Ordering::SeqCst) {
            drop(slot);
            recorder.cancel();
            return Err(UserError::NotRecording.into());
        }
        if let Some(old) = slot.replace(recorder) {
            old.cancel();
        }
        crate::fnkey::set_recording(true);
        Ok(())
    })
    .await
}

/// 录音中目前听到的内容和音量。
#[tauri::command]
pub fn voice_status(state: State<'_, AppState>) -> Res<VoiceStatus> {
    crate::fnkey::generation()?;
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

#[tauri::command]
pub fn voice_cancel(state: State<'_, AppState>) {
    cancel_recording(&state);
}

pub(crate) fn cancel_recording(state: &AppState) {
    if let Some(flag) = state.voice_cancel.lock().unwrap_or_else(|p| p.into_inner()).take() {
        flag.store(true, Ordering::SeqCst);
    }
    crate::fnkey::set_recording(false);
    if let Some(recorder) = state.recorder.lock().unwrap_or_else(|p| p.into_inner()).take() {
        recorder.cancel();
    }
}

/// 结束录音，返回原话和服务器整理后的指令（没开整理或整理失败时为 None）。
#[tauri::command]
pub async fn voice_finish(state: State<'_, AppState>) -> Res<VoiceResult> {
    let generation = crate::fnkey::generation()?;
    crate::fnkey::set_recording(false);
    let recorder = state.recorder.lock().unwrap_or_else(|p| p.into_inner()).take().ok_or(UserError::NotRecording)?;
    let transcript = tauri::async_runtime::spawn_blocking(move || recorder.finish()).await??;
    crate::fnkey::check(generation)?;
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
    let path = state.engine().paths().settings_file();
    Ok(Settings::load(&path)?.language)
}

#[tauri::command]
pub fn set_language(state: State<'_, AppState>, language: String) -> Res<()> {
    let path = state.engine().paths().settings_file();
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
    Ok(crate::apply_locale(&app, &locale)?)
}

/// 界面里的报错写到 stderr，方便排查。
#[tauri::command]
pub fn log(message: String) {
    eprintln!("[ui] {message}");
}

/// 界面收到了退出请求，会自己处理（见 `request_quit`）。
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
    let (paths, live, automations) = {
        let mut engine = state.engine();
        (
            engine.paths().clone(),
            engine.live_agent_count(),
            engine.state().automations.iter().filter(|a| a.enabled).count(),
        )
    };
    let remembered = Settings::load(&paths.settings_file()).unwrap_or_default().quit_to_background;
    let phones = state.link.get().map_or(0, |(link, _)| link.phones().len());
    view::QuitOptionsView { remembered, live, phones, automations }
}

/// Keeps Duolo running in the background instead of quitting; `remember` makes it the answer from now on.
#[tauri::command]
pub fn go_background(app: AppHandle, remember: bool) -> Res<()> {
    if remember {
        remember_quit_choice(&app, true)?;
    }
    crate::background::enter(&app);
    Ok(())
}

/// Stops every agent and quits; `remember` makes it the answer from now on.
#[tauri::command]
pub fn quit(app: AppHandle, remember: Option<bool>) -> Res<()> {
    if remember == Some(true) {
        remember_quit_choice(&app, false)?;
    }
    crate::quit_now(&app);
    Ok(())
}

/// What quitting does from now on: `None` asks each time again (Settings → General).
#[tauri::command]
pub fn set_quit_to_background(app: AppHandle, background: Option<bool>) -> Res<()> {
    let path = app.state::<AppState>().engine().paths().settings_file();
    Ok(Settings::update(&path, |s| s.quit_to_background = background)?)
}

/// Starting at login and staying awake (Settings → General).
#[tauri::command]
pub fn background_settings(app: AppHandle) -> view::BackgroundSettingsView {
    let path = app.state::<AppState>().engine().paths().settings_file();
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
    let path = app.state::<AppState>().engine().paths().settings_file();
    Ok(Settings::update(&path, |s| {
        s.login_asked = Some(true);
        s.login_offer_pending = false;
    })?)
}

#[tauri::command]
pub fn set_keep_awake(app: AppHandle, on: bool) -> Res<()> {
    let state = app.state::<AppState>();
    let path = state.engine().paths().settings_file();
    Settings::update(&path, |s| s.keep_awake = Some(on))?;
    state.keep_awake.store(on, Ordering::Relaxed);
    Ok(())
}

/// Why this computer was offline for phones in the last 30 days (Settings → Phone).
#[tauri::command]
pub fn offline_summary(state: State<'_, AppState>) -> crate::uptime::OfflineSummary {
    let root = state.engine().paths().root().to_path_buf();
    crate::uptime::summary(&root)
}

fn remember_quit_choice(app: &AppHandle, background: bool) -> anyhow::Result<()> {
    let path = app.state::<AppState>().engine().paths().settings_file();
    Settings::update(&path, |s| s.quit_to_background = Some(background))
}

/// 一种 Agent 的账号和各自的登录状态（每个账号查一次，同时查）。
#[tauri::command]
pub async fn agent_accounts(app: AppHandle, agent: String) -> Res<Vec<view::AccountView>> {
    blocking(app, move |state| {
        let kind = AgentKind(agent);
        let (agents, accounts, chosen) = {
            let engine = state.engine();
            (engine.agents().clone(), engine.accounts_of(&kind)?, engine.chosen_account(&kind).id())
        };
        // 每个账号的登录状态都要读钥匙串，一起查。额度另外查（`agent_usage`），慢一点也不挡着账号列表。
        let statuses: Vec<duolo_engine::AccountStatus> = std::thread::scope(|scope| {
            let running: Vec<_> = accounts
                .iter()
                .map(|account| scope.spawn(|| duolo_engine::account_status(&agents, &kind, account)))
                .collect();
            running.into_iter().map(|h| h.join().unwrap_or_default()).collect()
        });
        Ok(accounts.iter().zip(statuses).map(|(a, s)| view::AccountView::new(a, s, &chosen)).collect())
    })
    .await
}

/// 选账号：之后启动的用它。
#[tauri::command]
pub fn choose_account(state: State<'_, AppState>, agent: String, id: String) -> Res<()> {
    Ok(state.engine().choose_account(&AgentKind(agent), &id)?)
}

/// 删掉在 Duolo 里添加的账号。
#[tauri::command]
pub fn remove_account(state: State<'_, AppState>, agent: String, id: String) -> Res<()> {
    Ok(state.engine().remove_account(&AgentKind(agent), &id)?)
}

/// Return the current account and cached quota immediately for the sidebar.
/// An explicit refresh waits for the provider, subject to the cache's rate limit.
#[tauri::command]
pub async fn account_usage(app: AppHandle, task: u64, force: Option<bool>) -> Res<Option<view::UsageView>> {
    blocking(app, move |state| {
        let target = state.engine().usage_target(TaskId(task));
        Ok(target.map(|target| {
            view::UsageView::new(if force == Some(true) {
                state.usage.force(&target)
            } else {
                state.usage.get_background(&target)
            })
        }))
    })
    .await
}

/// 一种 Agent 所有账号的额度（详情里的"其他账号"、设置里的账号列表），顺序和 `accounts` 一样。
#[tauri::command]
pub async fn agent_usage(app: AppHandle, agent: String, force: Option<bool>) -> Res<Vec<view::UsageView>> {
    blocking(app, move |state| {
        let targets = state.engine().usage_targets(&AgentKind(agent));
        Ok(state.usage.all(&targets, force == Some(true)).into_iter().map(view::UsageView::new).collect())
    })
    .await
}

/// 额度用完时自动换账号。
#[tauri::command]
pub fn auto_switch_account(state: State<'_, AppState>) -> Option<bool> {
    state.engine().auto_switch_account()
}

#[tauri::command]
pub fn set_auto_switch_account(state: State<'_, AppState>, on: bool) {
    state.engine().set_auto_switch_account(on);
}

/// 换账号时上下文太大就开新会话接着做。
#[tauri::command]
pub fn fresh_session_on_switch(state: State<'_, AppState>) -> bool {
    state.engine().fresh_session_on_switch()
}

#[tauri::command]
pub fn set_fresh_session_on_switch(state: State<'_, AppState>, on: bool) {
    state.engine().set_fresh_session_on_switch(on);
}

/// 设置里的通知开关，和现在有没有系统的通知权限。
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationSettings {
    #[serde(flatten)]
    prefs: crate::alerts::NotifyPrefs,
    /// `granted`、`denied`、`notDetermined` 或 `unknown`（这个系统上查不到）。
    permission: &'static str,
}

#[tauri::command]
pub async fn notification_settings(app: AppHandle) -> Res<NotificationSettings> {
    let prefs = app.state::<AppState>().alerts.prefs();
    // 问系统要等它回答，放到后台线程。
    let permission = tauri::async_runtime::spawn_blocking(crate::platform::notify_permission)
        .await
        .unwrap_or(crate::platform::NotifyPermission::Unknown);
    Ok(NotificationSettings { prefs, permission: permission.code() })
}

#[tauri::command]
pub fn set_notification_settings(state: State<'_, AppState>, prefs: crate::alerts::NotifyPrefs) -> Res<()> {
    state.alerts.set_prefs(prefs);
    let path = state.engine().paths().settings_file();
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
            let path = state.engine().paths().settings_file();
            if Settings::load(&path)?.login_offer_pending && !crate::platform::launch_at_login(&app_id) {
                return Ok(Some(view::DesktopPrompt::Login));
            }
        }
        Ok(None)
    })
    .await
}
