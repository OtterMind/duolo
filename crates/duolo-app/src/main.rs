//! Duolo 桌面应用的后端。
//!
//! 界面在仓库的 `app/` 目录（React + xterm.js）。这里持有 [`Engine`]，把它的能力作为命令提供给界面，
//! 并在后台定时生成 [`view::Snapshot`]，内容变化时推送给界面。Agent 的原始输出通过
//! `attach` 命令的 Channel 直接推给 xterm.js。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alerts;
mod awake;
mod background;
mod commands;
mod fnkey;
mod hosts;
mod phone;
mod phone_theme;
mod platform;
mod plugin_files;
mod plugins;
mod quota_events;
mod setup;
#[cfg(unix)]
use duolo_host::shell_env;
mod tools;
mod updater;
mod uptime;
use duolo_host::view;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use duolo_core::{Paths, UserError};
use duolo_engine::Engine;
use duolo_voice::Recorder;
#[cfg(target_os = "macos")]
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_window_state::StateFlags;

/// Started with this argument (at login), Duolo opens in the background, without a window.
pub(crate) const BACKGROUND_ARG: &str = "--background";
/// 界面多久没回应退出请求，就当作它坏了。
const QUIT_REPLY: Duration = Duration::from_secs(3);
/// 强制退出前最多等 Agent 停多久。
const FORCE_QUIT_AFTER: Duration = Duration::from_secs(8);
/// How often to look for plans that start without approval.
const PLAN_CHECK_EVERY: Duration = Duration::from_secs(1);
/// 状态推送的间隔。
const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(250);
/// 生成一次快照拿着引擎的锁超过这么久就记下来。
const SLOW_SNAPSHOT: Duration = Duration::from_millis(100);

#[derive(Debug)]
pub struct AppState {
    /// The local host: the engine and what its commands keep (see duolo_host).
    host: duolo_host::HostState,
    recorder: Mutex<Option<Recorder>>,
    voice_cancel: Mutex<Option<Arc<AtomicBool>>>,
    /// 等界面来取的"打开项目"请求。
    open_request: Mutex<Option<String>>,
    /// 界面收到了这次退出请求。
    quit_seen: AtomicBool,
    /// 正在用系统弹窗问要不要退出。
    asking_quit: AtomicBool,
    /// 正在运行的一键安装或登录。
    setup: setup::Setup,
    /// 和手机之间的连接，界面加载前在 setup 里建好。
    link: OnceLock<(duolo_link::Link, Arc<phone::AppHost>)>,
    /// The plugin host, started in setup after the phone link (see `plugins::start`).
    plugins: OnceLock<duolo_plugin_host::Host>,
    /// The remote hosts (a WSL distro), set up in setup; none are connected without `hosts.json`.
    hosts: OnceLock<Arc<duolo_host::hosts::Hosts>>,
    /// The terminals the UI watches on remote hosts.
    terminals: hosts::Terminals,
    /// What the desktop keeps of each remote host for reminders, phones and plugins.
    remote: hosts::Remote,
    /// A plugin draws the review view: reviews are offered on the desktop and the phone. Kept current on each
    /// plugin reload, so the phone's overview (built with the engine lock held) never waits for the host.
    /// A plugin draws the terminal view: plugins may open terminals the user can watch.
    /// 系统通知和 Dock 图标上的数字。
    alerts: alerts::Alerts,
    /// Running without a window, with a tray icon (see `background`).
    background: background::Background,
    /// Keeps the computer from idle sleep while agents work (see `awake`), and whether that is on in Settings.
    awake: platform::KeepAwake,
    keep_awake: AtomicBool,
    /// 各个账号的额度（左下角），按账号缓存。
    /// 侧边栏的项目按最近动过的排（设置里选的），否则按拖好的顺序。
    projects_by_recent: AtomicBool,
}

impl AppState {
    fn new(engine: Engine, open_request: Option<String>) -> Self {
        let settings = duolo_core::Settings::load(&engine.paths().settings_file()).unwrap_or_default();
        Self {
            host: duolo_host::HostState::new(engine),
            recorder: Mutex::new(None),
            voice_cancel: Mutex::new(None),
            open_request: Mutex::new(open_request),
            quit_seen: AtomicBool::new(false),
            asking_quit: AtomicBool::new(false),
            setup: setup::Setup::default(),
            link: OnceLock::new(),
            plugins: OnceLock::new(),
            hosts: OnceLock::new(),
            terminals: Default::default(),
            remote: Default::default(),
            alerts: alerts::Alerts::new(alerts::NotifyPrefs::from_settings(&settings)),
            background: background::Background::default(),
            awake: platform::KeepAwake::default(),
            keep_awake: AtomicBool::new(settings.keep_awake()),
            projects_by_recent: AtomicBool::new(settings.projects_by_recent()),
        }
    }

    /// 给界面和手机的快照。
    fn snapshot(&self, engine: &mut Engine) -> view::Snapshot {
        view::snapshot(engine, self.projects_by_recent.load(Ordering::Relaxed))
    }
}

pub use duolo_host::{Error, Res};

impl std::ops::Deref for AppState {
    type Target = duolo_host::HostState;

    fn deref(&self) -> &Self::Target {
        &self.host
    }
}

/// Turns a Tauri error (a background job that panicked, a window that's gone) into a command's error.
pub(crate) trait OrInternal<T> {
    fn or_internal(self) -> Res<T>;
}

impl<T> OrInternal<T> for Result<T, tauri::Error> {
    fn or_internal(self) -> Res<T> {
        self.map_err(|err| Error::internal(err.to_string()))
    }
}

fn main() {
    // Agent 运行钩子时用的就是这个程序（见 duolo_core::hook）：写下事件就退出，什么界面都不开。
    if std::env::args_os().nth(1).is_some_and(|arg| arg == duolo_core::hook::HOOK_ARG) {
        return duolo_core::hook::run();
    }
    // `duolo` in an agent's conversation runs this program too (the script on its PATH adds `__cli`, see
    // platform::install_cli): act as the command line without opening any window. A `duolo` link (Homebrew)
    // has no `__cli` and is recognized by its name (platform::invoked_as_cli).
    let as_cli = std::env::args_os().nth(1).is_some_and(|arg| arg == duolo_cli::CLI_ARG);
    if as_cli || std::env::args_os().next().is_some_and(|arg0| platform::invoked_as_cli(&arg0)) {
        platform::attach_console();
        // Help shows the usage as `duolo`, not the app binary's name.
        let args = std::iter::once("duolo".into()).chain(std::env::args_os().skip(if as_cli { 2 } else { 1 }));
        let code = duolo_cli::main(args);
        std::process::exit(i32::from(code != std::process::ExitCode::SUCCESS));
    }
    #[cfg(unix)]
    shell_env::load();
    let mut engine = match Paths::discover().and_then(Engine::open) {
        Ok(engine) => engine,
        Err(err) => return cannot_start(&err),
    };
    duolo_cli::host_actions::register(&mut engine);
    if let Ok(exe) = std::env::current_exe() {
        let bin = engine.paths().root().join("bin");
        match platform::install_cli(&bin, &platform::cli_program(exe.clone())) {
            Ok(()) => engine.set_cli_dir(bin),
            Err(err) => eprintln!("cannot install the duolo command: {err}"),
        }
        engine.set_hook_program(exe);
    }
    let safe = plugins::safe_mode(std::env::args());
    let plugin_files = std::sync::Arc::new(plugin_files::PluginFiles::new(engine.paths().clone(), safe));
    phone_theme::refresh(
        engine.paths(),
        &duolo_plugin_host::Registry::for_mode(engine.paths(), safe, crate::plugins::builtins()),
    );
    let state =
        AppState::new(engine, path_arg(std::env::args().skip(1), None).inspect(|p| eprintln!("open request: {p}")));

    let builder = tauri::Builder::default()
        // 必须最先注册：第二次启动（例如 `duolo <目录>`）时把参数交给已运行的实例。
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            if let Some(path) = path_arg(args.into_iter().skip(1), Some(PathBuf::from(cwd))) {
                eprintln!("open request from another instance: {path}");
                let _ = app.emit("open-project", path);
            }
            show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        // 记住窗口的大小、位置和是否最大化，下次照原样打开（Warp、Orca 都这样）。
        // 不记"是否可见"：macOS 上关窗口只是隐藏，记下来下次启动窗口就出不来了。
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED)
                .build(),
        )
        .manage(state)
        // Files from plugin folders (wallpapers, sounds), answered on a thread so the UI never waits on disk.
        .register_asynchronous_uri_scheme_protocol(
            duolo_plugin_host::files::SCHEME,
            move |_ctx, request, responder| {
                let files = plugin_files.clone();
                std::thread::spawn(move || responder.respond(files.respond(&request)));
            },
        );
    // 原生菜单只在 macOS 上用（菜单在屏幕顶部）。Windows / Linux 上菜单会出现在窗口里，
    // 而且它的 Ctrl 快捷键会抢走终端的按键，所以那边的快捷键由界面自己处理（见 app/src/lib/platform.ts）。
    #[cfg(target_os = "macos")]
    let builder = builder
        // 界面加载后会按用户的语言调用 apply_locale 重建菜单。
        .menu(|app| build_menu(app, "en"))
        .on_menu_event(|app, event| match event.id().as_ref().strip_prefix("duolo:") {
            Some("quit") => request_quit(app),
            Some(name) => {
                let _ = app.emit("menu", name);
            }
            None => {}
        });
    let app = builder
        .setup(|app| {
            // Here, not in `main`: a second launch handed to the running one by the single-instance plugin never
            // gets this far, and must not look like the running one having crashed.
            uptime::start(app.state::<AppState>().engine().paths().root().to_path_buf());
            first_launch_size(app);
            themed_background(app);
            // The window starts hidden (tauri.conf.json): started at login it stays in the background.
            if std::env::args().any(|arg| arg == BACKGROUND_ARG) {
                background::enter(app.handle());
            } else if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
            }
            start_link(app.handle());
            hosts::start(app.handle());
            plugins::start(app.handle());
            if let Err(e) = tools::listen(app.handle()) {
                eprintln!("tool listener: {e}");
            }
            let voice = app.state::<AppState>().engine().voice_enabled();
            commands::apply_voice_switch(app.handle(), voice);
            quota_events::start(app.handle().clone());
            let handle = app.handle().clone();
            platform::init_notifications(move |task| alerts::open_task(&handle, task));
            // Agents that were running when Duolo restarted to update pick up where they were.
            let handle = app.handle().clone();
            thread::spawn(move || {
                let resumed = handle.state::<AppState>().engine().resume_after_restart();
                if !resumed.is_empty() {
                    eprintln!("resumed {} agents after the restart", resumed.len());
                }
            });
            spawn_snapshot_loop(app.handle().clone());
            spawn_automation_loop(app.handle().clone());
            spawn_plan_loop(app.handle().clone());
            fnkey::start(app.handle().clone());
            updater::start(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::Focused(focused) = event {
                window.app_handle().state::<AppState>().alerts.set_focused(*focused);
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if cfg!(target_os = "macos") {
                    // macOS：关闭窗口只是隐藏，Agent 继续在后台运行，从 Dock 可以再打开；⌘Q 才真正退出。
                    let _ = window.hide();
                } else {
                    // Windows / Linux 没有 Dock，隐藏了就找不回来：按"退出"处理，界面会先确认。
                    request_quit(window.app_handle());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::snapshot,
            hosts::hosts_list,
            hosts::host_call,
            hosts::host_attach,
            hosts::host_reconnect,
            hosts::wsl_detect,
            hosts::host_add_wsl,
            hosts::host_remove,
            hosts::host_log,
            hosts::host_reveal,
            hosts::host_open_terminal,
            hosts::host_clipboard_paths,
            commands::quit_options,
            commands::go_background,
            commands::set_link_paused,
            commands::background_settings,
            commands::set_launch_at_login,
            commands::set_login_asked,
            commands::set_keep_awake,
            commands::offline_summary,
            commands::set_quit_to_background,
            commands::startup_notices,
            commands::environment,
            commands::take_open_request,
            commands::add_project,
            commands::move_project,
            commands::projects_by_recent,
            commands::set_projects_by_recent,
            commands::dispatch_enabled,
            commands::set_dispatch_enabled,
            commands::task_toolbar,
            commands::set_task_toolbar,
            commands::create_task,
            commands::agent_plugins,
            commands::appearance,
            commands::set_appearance,
            commands::plugins,
            commands::usage_meter_enabled,
            commands::plugin_enable,
            commands::plugin_install_node,
            commands::plugin_catalog,
            commands::plugin_add,
            commands::plugin_remove,
            commands::plugin_disable,
            commands::plugin_log,
            commands::plugin_run,
            commands::task_actions,
            commands::set_sound,
            commands::agent_defaults,
            commands::set_default_reviewer,
            commands::set_default_surface,
            commands::app_info,
            commands::check_updates,
            commands::pending_update,
            commands::install_update,
            commands::auto_check_updates,
            commands::set_auto_check_updates,
            commands::task_events,
            commands::execute,
            commands::rename_task,
            commands::branches,
            commands::github_issue,
            commands::discover_repos,
            commands::clone_project,
            commands::cancel_clone,
            commands::projects_home,
            commands::create_project_folder,
            commands::project_repos,
            commands::add_repo,
            commands::set_project_setup,
            commands::setup_preview,
            commands::suggest_branch,
            commands::rename_branch,
            commands::name_task,
            commands::close_task,
            commands::remove_project,
            commands::save_automation,
            commands::remove_automation,
            commands::set_automation_enabled,
            commands::run_automation,
            commands::preview_schedule,
            commands::start_agent,
            commands::start_reviewer,
            commands::switch_writer,
            commands::resume_earlier_session,
            commands::fork_task,
            commands::open_shell,
            commands::open_launch_shell,
            commands::close_shell,
            commands::set_surface,
            commands::set_task_permission,
            commands::launch_settings,
            commands::set_launch_settings,
            commands::set_reviewer,
            commands::start_review,
            commands::cancel_review,
            commands::decide_finding,
            commands::open_bot,
            commands::new_bot_conversation,
            commands::approve_plan,
            commands::bot_home,
            commands::run_patrol,
            commands::set_patrol_enabled,
            commands::answer_patrols,
            commands::cancel_wake,
            commands::bot_autonomy,
            commands::set_bot_autonomy,
            commands::discard_plan,
            commands::attach,
            commands::write,
            commands::newline,
            commands::send_text,
            commands::resize,
            setup::setup_start,
            setup::setup_write,
            setup::setup_resize,
            setup::setup_stop,
            setup::setup_signed_in,
            commands::agent_accounts,
            commands::choose_account,
            commands::remove_account,
            commands::auto_switch_account,
            commands::set_auto_switch_account,
            commands::fresh_session_on_switch,
            commands::set_fresh_session_on_switch,
            commands::account_usage,
            commands::agent_usage,
            commands::reported_usage,
            commands::diff_stat,
            commands::task_changes,
            commands::file_diff,
            commands::send_comments,
            commands::plugin_call,
            commands::merge_task,
            commands::pr_target,
            commands::create_pr,
            commands::reveal,
            commands::open_terminal,
            commands::open_url,
            commands::link_status,
            commands::link_phones,
            commands::link_localhost,
            commands::set_link_localhost,
            commands::link_pair,
            commands::link_unpair,
            commands::clipboard_paths,
            commands::voice_start,
            commands::voice_cancel,
            commands::voice_status,
            commands::get_voice_settings,
            commands::set_voice_settings,
            commands::fn_key_status,
            commands::request_fn_key_permission,
            commands::open_system_settings,
            commands::voice_finish,
            commands::log,
            commands::quit,
            commands::quit_seen,
            commands::get_language,
            commands::system_languages,
            commands::set_language,
            commands::apply_locale,
            commands::notification_settings,
            commands::set_notification_settings,
            commands::set_viewing,
        ])
        .build({
            let context = context();
            // 要在建窗口之前：窗口一建好，WebKit 就在新位置开始存东西了。
            #[cfg(target_os = "macos")]
            platform::migrate_bundle_id(&context.config().identifier);
            context
        })
        .expect("cannot start Duolo");

    app.run(|app, event| match event {
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_main_window(app),
        RunEvent::Exit => {
            let state = app.state::<AppState>();
            uptime::stopped(state.engine().paths().root(), uptime::Kind::Quit);
            if let Some(plugins) = state.plugins.get() {
                plugins.shutdown();
            }
            hosts::disconnect_all(&state);
            state.engine().shutdown();
        }
        _ => {}
    });
}

/// `generate_context!` 会把界面文件和 Info.plist 嵌进程序，只能展开一次。
fn context() -> tauri::Context {
    tauri::generate_context!()
}

/// 第一次打开（还没记过窗口大小）时铺满屏幕的可用区域（不含菜单栏、Dock、任务栏），和 Orca 一样；
/// 以后按上次关闭时的大小打开。屏幕信息拿不到时保持配置里的 1280×820（和 Warp 的默认差不多）。
fn first_launch_size(app: &tauri::App) {
    let saved = app.path().app_config_dir().map(|dir| dir.join(tauri_plugin_window_state::DEFAULT_FILENAME));
    if saved.is_ok_and(|file| file.exists()) {
        return;
    }
    let Some(window) = app.get_webview_window("main") else { return };
    let Ok(Some(monitor)) = window.primary_monitor() else { return };
    let area = monitor.work_area();
    let _ = window.set_size(area.size);
    let _ = window.set_position(area.position);
}

/// Paints the window with the chosen theme's background before the UI loads, so a light theme doesn't flash
/// the configured dark color. Nothing to do when the user never picked a theme.
fn themed_background(app: &tauri::App) {
    let Some(window) = app.get_webview_window("main") else { return };
    let dark = window.theme().map_or(true, |theme| theme != tauri::Theme::Light);
    if let Some([r, g, b]) = phone_theme::window_background(dark) {
        let _ = window.set_background_color(Some(tauri::window::Color(r, g, b, 255)));
    }
}

/// 打不开数据目录（没有权限、磁盘只读……）：弹窗说明原因再退出，不然双击图标会毫无反应。
fn cannot_start(err: &anyhow::Error) {
    eprintln!("duolo: {err:#}");
    duolo_core::i18n::apply_preference(duolo_core::settings::LANGUAGE_AUTO);
    let message = UserError::CannotStart { detail: format!("{err:#}") }.localized();
    let mut context = context();
    // 不开主窗口：没有数据，界面什么也显示不了。
    context.config_mut().app.windows.clear();
    let shown = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            let dialog = app.dialog().message(message).title("Duolo").kind(MessageDialogKind::Error);
            dialog.show(move |_| handle.exit(1));
            Ok(())
        })
        .run(context);
    if shown.is_err() {
        std::process::exit(1);
    }
}

/// 命令行参数里的目录（相对路径按 `cwd` 解析）。
fn path_arg(mut args: impl Iterator<Item = String>, cwd: Option<PathBuf>) -> Option<String> {
    let arg = args.find(|a| !a.starts_with('-'))?;
    let path = PathBuf::from(arg);
    let path = match cwd {
        Some(cwd) if path.is_relative() => cwd.join(path),
        _ => path,
    };
    Some(path.display().to_string())
}

/// 请界面处理退出（有 Agent 在运行时先确认）。界面没有回应（崩溃、卡死）时改用系统弹窗问，不然窗口会关不掉。
fn request_quit(app: &AppHandle) {
    let app = app.clone();
    app.state::<AppState>().quit_seen.store(false, Ordering::Relaxed);
    let _ = app.emit("menu", "quit");
    thread::spawn(move || {
        thread::sleep(QUIT_REPLY);
        let state = app.state::<AppState>();
        if state.quit_seen.load(Ordering::Relaxed) || state.asking_quit.swap(true, Ordering::Relaxed) {
            return;
        }
        let buttons =
            MessageDialogButtons::OkCancelCustom(duolo_core::t("confirm.quitAction"), duolo_core::t("common.cancel"));
        let dialog = app.dialog().message(duolo_core::t("quit.notResponding")).title("Duolo").buttons(buttons);
        let handle = app.clone();
        dialog.kind(MessageDialogKind::Warning).show(move |yes| {
            handle.state::<AppState>().asking_quit.store(false, Ordering::Relaxed);
            if yes {
                force_quit(handle);
            }
        });
    });
}

/// 尽量先停下 Agent 再退出；后端也卡住时不再等。
fn force_quit(app: AppHandle) {
    thread::spawn(|| {
        thread::sleep(FORCE_QUIT_AFTER);
        std::process::exit(1);
    });
    thread::spawn(move || {
        app.state::<AppState>().engine().shutdown();
        app.exit(0);
    });
}

pub(crate) fn show_main_window(app: &AppHandle) {
    background::leave(app);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    // The UI offers an update that is ready each time it comes back (see `updater`).
    let _ = app.emit("window-shown", ());
}

/// Stops every agent and quits, once the user chose to (the quit dialog, or "Quit Duolo" in the tray). A new
/// version already downloaded is installed on the way out, so the next start is the new one.
pub(crate) fn quit_now(app: &AppHandle) {
    let app = app.clone();
    // Waits for the agents' processes to go, off the UI thread.
    thread::spawn(move || {
        updater::install_on_quit(&app);
        app.exit(0);
    });
}

/// "Quit Duolo" in the tray: there is no window to ask in, so running agents are confirmed in a system dialog.
pub(crate) fn quit_from_tray(app: &AppHandle) {
    let live = app.state::<AppState>().engine().summary();
    let count = live.running + live.needs_input;
    if count == 0 {
        return quit_now(app);
    }
    let buttons =
        MessageDialogButtons::OkCancelCustom(duolo_core::t("confirm.quitAction"), duolo_core::t("common.cancel"));
    let handle = app.clone();
    app.dialog()
        .message(duolo_core::tf("confirm.quitBody", &[("count", &count)]))
        .title(duolo_core::t("confirm.quitTitle"))
        .buttons(buttons)
        .kind(MessageDialogKind::Warning)
        .show(move |yes| {
            if yes {
                quit_now(&handle);
            }
        });
}

/// 连上服务器，等手机来配对、收发（见 `duolo_link`）。没配置服务器时什么也不做。
fn start_link(app: &AppHandle) {
    let state = app.state::<AppState>();
    let (paths, server) = {
        let engine = state.engine();
        (engine.paths().clone(), engine.config().server.clone())
    };
    let settings = duolo_core::Settings::load(&paths.settings_file()).unwrap_or_default();
    let host = Arc::new(phone::AppHost::new(app.clone(), &settings));
    let options =
        duolo_link::Options { paths, server, name: platform::device_name(), platform: platform::PLATFORM.into() };
    let link = duolo_link::Link::start(options, host.clone());
    let _ = state.link.set((link, host));
}

/// 后台定时生成状态快照，变化时推送给界面；有在线的手机时也推给它们。
fn spawn_snapshot_loop(app: AppHandle) {
    thread::spawn(move || {
        let mut last = None;
        let mut live_at = std::time::Instant::now() - std::time::Duration::from_secs(60);
        loop {
            let state = app.state::<AppState>();
            let link = state.link.get();
            let held = std::time::Instant::now();
            let (snapshot, events, overview, due, pushes) = {
                let mut engine = state.engine();
                let (snapshot, events) =
                    duolo_host::live::poll(&mut engine, state.projects_by_recent.load(Ordering::Relaxed));
                let overview = link
                    .filter(|(link, _)| link.wants_updates())
                    .map(|(_, host)| host.overview(&mut engine, &snapshot));
                // Reminders plugins asked for since the last snapshot (when to remind is theirs, see `alerts`):
                // a system notification here, a push to the phone.
                let due = state.alerts.take();
                let pushes = match link {
                    Some((link, _)) if !due.is_empty() && link.has_phones() => {
                        phone::notices(&mut engine, &snapshot, &due)
                    }
                    _ => Vec::new(),
                };
                (snapshot, events, overview, due, pushes)
            };
            // 各任务的实时状态写给命令行（调度 bot 的 `duolo status`）。
            if live_at.elapsed().as_millis() as u64 >= duolo_engine::dispatch::LIVE_EVERY_MS {
                live_at = std::time::Instant::now();
                duolo_host::live::write_live(&state.engine().paths().clone(), &snapshot);
            }
            // 拿着锁的这段挡住所有按键和手机命令，太久时记一笔，方便找界面、手机变慢的原因。
            if held.elapsed() > SLOW_SNAPSHOT {
                eprintln!("snapshot: held the engine for {:?}", held.elapsed());
            }
            // The remote hosts' tasks: reminded, pushed and counted like this computer's.
            let remote = state.remote.states();
            let mut pushes = pushes;
            if link.is_some_and(|(link, _)| link.has_phones()) {
                pushes.extend(due.iter().filter_map(|n| alerts::remote_notice(&remote, n)));
            }
            state.alerts.show(&app, &snapshot, &remote, &due);
            let (running, needs_input) = remote
                .iter()
                .fold((snapshot.running, snapshot.needs_input), |(r, n), (_, s)| (r + s.running, n + s.needs_input));
            background::refresh(&app, running, needs_input);
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
            state.awake.set(awake::wanted(state.keep_awake.load(Ordering::Relaxed), &snapshot, now));
            if let Some((link, _)) = link {
                link.notify(pushes);
            }
            // 任务的事件流（对话、工具调用、状态、等你选……），手机端也用它。The remote hosts' share of the
            // overview and their events go too: phones replace the whole overview each time.
            let remote_events = state.remote.take_events();
            if let (Some((link, _)), Some(mut overview)) = (link, overview) {
                if let Some(hosts) = state.hosts.get() {
                    let (projects, tasks, agents) = state.remote.phone_parts(&app, hosts, false);
                    overview.projects.extend(projects);
                    overview.tasks.extend(tasks);
                    duolo_host::phone::add_agents(&mut overview.agents, agents);
                }
                let all: Vec<_> = events.iter().chain(&remote_events).cloned().collect();
                link.publish(overview, &all);
            }
            // Plugins get the same events, queued per plugin; the engine lock is already released here.
            if let Some(plugins) = state.plugins.get() {
                plugins.deliver(&events);
                plugins.deliver(&remote_events);
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                plugins.deliver_states(&alerts::task_states(&snapshot, &remote, now.as_millis() as u64));
            }
            if !events.is_empty() {
                let _ = app.emit("task-events", &events);
            }
            if last.as_ref() != Some(&snapshot) {
                let _ = app.emit("snapshot", &snapshot);
                last = Some(snapshot);
            }
            thread::sleep(SNAPSHOT_INTERVAL);
        }
    });
}

/// Starts the plans the bot submitted that need no approval (see `duolo_engine::dispatch::start_pending`). Its own loop:
/// creating worktrees takes seconds, and a plan should start within a second of `duolo plan propose`.
fn spawn_plan_loop(app: AppHandle) {
    thread::spawn(move || loop {
        duolo_host::live::start_plans(&app.state::<AppState>());
        thread::sleep(PLAN_CHECK_EVERY);
    });
}

/// Background loop for automations: creates tasks and starts agents when due (see `duolo_engine::automation`); due patrols
/// and the bot's wake-ups run here too (see `duolo_engine::patrol`, `duolo_engine::wake`).
/// Kept apart from the snapshot loop: creating a task takes seconds and must not slow the 250ms snapshots.
fn spawn_automation_loop(app: AppHandle) {
    thread::spawn(move || loop {
        duolo_host::live::run_due(&app.state::<AppState>());
        thread::sleep(duolo_engine::automation::CHECK_EVERY);
    });
}

#[cfg(target_os = "macos")]
fn update_native_menu_item(app: &AppHandle, menu_id: &'static str, item_id: &'static str, enabled: bool) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(submenu) = handle.menu().and_then(|menu| menu.get(menu_id)) else { return };
        if let Some(item) = submenu.as_submenu().and_then(|menu| menu.get(item_id)) {
            if let Some(item) = item.as_menuitem() {
                let _ = item.set_enabled(enabled);
            }
        }
    });
}

/// 应用菜单（只在 macOS 上用），文案按 `locale` 显示。
/// 自定义项的 id 以 `duolo:` 开头，点击后转发给界面处理，快捷键也在这里注册。
#[cfg(target_os = "macos")]
fn build_menu(app: &AppHandle, locale: &str) -> tauri::Result<Menu<tauri::Wry>> {
    let t = |key: &str| duolo_core::i18n::translate(locale, key);
    let item =
        |id: &str, label: &str, accel: &str| MenuItem::with_id(app, format!("duolo:{id}"), label, true, Some(accel));
    let app_menu = Submenu::with_items(
        app,
        "Duolo",
        true,
        &[
            &PredefinedMenuItem::about(app, Some(t("menu.about").as_str()), None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, Some(t("menu.hide").as_str()))?,
            &PredefinedMenuItem::hide_others(app, Some(t("menu.hideOthers").as_str()))?,
            &PredefinedMenuItem::separator(app)?,
            &item("quit", &t("menu.quit"), "CmdOrCtrl+Q")?,
        ],
    )?;
    let task_menu = Submenu::with_id_and_items(
        app,
        "duolo-task-menu",
        t("menu.task"),
        true,
        &[
            &item("new-task", &t("menu.newTask"), "CmdOrCtrl+N")?,
            &item("add-project", &t("menu.addProject"), "CmdOrCtrl+O")?,
            &PredefinedMenuItem::separator(app)?,
            &item("review", &t("menu.review"), "CmdOrCtrl+Shift+R")?,
            &item("prev-task", &t("menu.prevTask"), "CmdOrCtrl+Alt+Up")?,
            &item("next-task", &t("menu.nextTask"), "CmdOrCtrl+Alt+Down")?,
            &PredefinedMenuItem::separator(app)?,
            &item("reveal", &t("menu.reveal"), "CmdOrCtrl+Shift+F")?,
            &item("close-task", &t("menu.closeTask"), "CmdOrCtrl+Shift+W")?,
        ],
    )?;
    let edit_menu = Submenu::with_id_and_items(
        app,
        "duolo-edit-menu",
        t("menu.edit"),
        true,
        &[
            &PredefinedMenuItem::undo(app, Some(t("menu.undo").as_str()))?,
            &PredefinedMenuItem::redo(app, Some(t("menu.redo").as_str()))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, Some(t("menu.cut").as_str()))?,
            &PredefinedMenuItem::copy(app, Some(t("menu.copy").as_str()))?,
            &PredefinedMenuItem::paste(app, Some(t("menu.paste").as_str()))?,
            &PredefinedMenuItem::select_all(app, Some(t("menu.selectAll").as_str()))?,
            &PredefinedMenuItem::separator(app)?,
            &item("voice", &t("menu.voice"), "CmdOrCtrl+Shift+Space")?,
        ],
    )?;
    let window_menu = Submenu::with_items(
        app,
        t("menu.window"),
        true,
        &[
            &PredefinedMenuItem::minimize(app, Some(t("menu.minimize").as_str()))?,
            &PredefinedMenuItem::fullscreen(app, Some(t("menu.fullscreen").as_str()))?,
            &PredefinedMenuItem::close_window(app, Some(t("menu.closeWindow").as_str()))?,
        ],
    )?;
    Menu::with_items(app, &[&app_menu, &task_menu, &edit_menu, &window_menu])
}

/// 切换界面语言：重建菜单，审阅结论也改用这种语言。
pub fn apply_locale(app: &AppHandle, locale: &str) -> tauri::Result<()> {
    duolo_core::i18n::set_locale(locale);
    #[cfg(target_os = "macos")]
    {
        app.set_menu(build_menu(app, locale)?)?;
        if app.state::<AppState>().plugins.get().is_some() {
            update_native_menu_item(
                app,
                "duolo-edit-menu",
                "duolo:voice",
                app.state::<AppState>().engine().voice_enabled(),
            );
        }
    }
    let state = app.state::<AppState>();
    state.engine().set_reply_language(duolo_core::i18n::language_name(locale));
    if let Some(host) = state.plugins.get() {
        host.locale_changed(locale);
    }
    Ok(())
}
