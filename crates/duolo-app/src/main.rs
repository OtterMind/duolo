//! Desktop shell for the agent host: Tauri commands, windows, native integrations and terminal channels.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent_updates;
mod alerts;
mod awake;
mod background;
mod commands;
mod crashes;
mod documents;
mod host_ui;
mod hosts;
mod image_files;
mod in_order;
mod pages;
mod platform;
mod plugin_files;
mod plugins;
mod setup;
mod updater;
mod uptime;
mod voice_key;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use duolo_core::errors::Program;
use duolo_core::{Paths, UserError};
use duolo_engine::Engine;
#[cfg(unix)]
use duolo_host::shell_env;
use duolo_host::{phone, phone_theme, quota_events, view};
use duolo_voice::Recorder;
#[cfg(target_os = "macos")]
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult};
use tauri_plugin_window_state::StateFlags;

/// Started with this argument (at login), Duolo opens in the background, without a window.
pub(crate) const BACKGROUND_ARG: &str = "--background";
/// 界面多久没回应退出请求，就当作它坏了。
const QUIT_REPLY: Duration = Duration::from_secs(3);
/// 强制退出前最多等 Agent 停多久。
const FORCE_QUIT_AFTER: Duration = Duration::from_secs(8);
#[derive(Debug)]
pub struct AppState {
    host: Arc<duolo_host::Runtime>,
    recorder: Mutex<Option<Recorder>>,
    voice_control: Mutex<Option<Arc<duolo_voice::RecordingControl>>>,
    /// 等界面来取的"打开项目"请求。
    open_request: Mutex<Option<String>>,
    /// 界面收到了这次退出请求。
    quit_seen: AtomicBool,
    /// 正在用系统弹窗问要不要退出。
    asking_quit: AtomicBool,
    /// 正在运行的一键安装或登录。
    setup: setup::Setup,
    /// The terminals the UI watches on remote hosts.
    terminals: hosts::Terminals,
    /// What connections to servers ask the user.
    questions: hosts::Questions,
    /// 系统通知和 Dock 图标上的数字。
    alerts: alerts::Alerts,
    /// Running without a window, with a tray icon (see `background`).
    background: background::Background,
    /// Keeps the computer from idle sleep while agents work (see `awake`), and whether that is on in Settings.
    awake: platform::KeepAwake,
    keep_awake: AtomicBool,
    /// The page is on screen (`document.hidden`, which covers a minimized, hidden or covered window): the snapshot loop
    /// waits longer while it isn't and no phone is connected.
    page_visible: AtomicBool,
    /// The folders whose files the side panel's previews can load.
    previews: documents::Previews,
}

impl AppState {
    fn new(engine: Engine, open_request: Option<String>) -> Self {
        let settings = duolo_core::Settings::load(&engine.paths().settings_file()).unwrap_or_default();
        Self {
            host: Arc::new(duolo_host::Runtime::new(engine, &settings)),
            recorder: Mutex::new(None),
            voice_control: Mutex::new(None),
            open_request: Mutex::new(open_request),
            quit_seen: AtomicBool::new(false),
            asking_quit: AtomicBool::new(false),
            setup: setup::Setup::default(),
            terminals: Default::default(),
            questions: Default::default(),
            alerts: alerts::Alerts::new(alerts::NotifyPrefs::from_settings(&settings)),
            background: background::Background::default(),
            awake: platform::KeepAwake::default(),
            keep_awake: AtomicBool::new(settings.keep_awake()),
            page_visible: AtomicBool::new(true),
            previews: Default::default(),
        }
    }
}

impl std::ops::Deref for AppState {
    type Target = duolo_host::Runtime;
    fn deref(&self) -> &Self::Target {
        &self.host
    }
}

pub use duolo_host::{Error, Res};

/// Turns a Tauri error (a background job that panicked, a window that's gone) into a command's error.
pub(crate) trait OrInternal<T> {
    fn or_internal(self) -> Res<T>;
}

impl<T> OrInternal<T> for Result<T, tauri::Error> {
    fn or_internal(self) -> Res<T> {
        self.map_err(|err| Error::internal(err.to_string()))
    }
}

/// `__hold <socket> <build>`: see `duolo_engine::kept`.
fn hold() {
    #[cfg(target_os = "macos")]
    duolo_core::process::answer_for_itself();
    #[cfg(unix)]
    duolo_core::process::new_session();
    let mut args = std::env::args_os().skip(2);
    let (Some(socket), Some(build)) = (args.next(), args.next()) else { std::process::exit(2) };
    // Its panics too: every agent's terminal ends with it.
    if let Ok(paths) = Paths::discover() {
        duolo_core::errors::install(&paths, Program::App);
    }
    if let Err(err) = duolo_engine::kept::run_holder(std::path::Path::new(&socket), &build.to_string_lossy()) {
        eprintln!("holder: {err}");
        duolo_core::errors::failed("holder.run", &err.into());
        std::process::exit(1);
    }
}

fn main() {
    // `ssh` runs this program to ask for a password (see duolo_ssh::askpass): asks the Duolo that started it.
    if let Some(code) = duolo_ssh::askpass::run_if_asked() {
        std::process::exit(code);
    }
    // Agent 运行钩子时用的就是这个程序（见 duolo_core::hook）：写下事件就退出，什么界面都不开。
    if std::env::args_os().nth(1).is_some_and(|arg| arg == duolo_core::hook::HOOK_ARG) {
        return duolo_core::hook::run();
    }
    // The process that keeps agents' terminals running without Duolo (docs/design/agents-outlive-app.md).
    if std::env::args_os().nth(1).is_some_and(|arg| arg == duolo_engine::kept::HOLD_ARG) {
        return hold();
    }
    // A built-in plugin's own process (`NativeEntry::own_process`), started by the plugin host: no window either.
    let args: Vec<_> = std::env::args_os().collect();
    if let Some(code) = duolo_plugin_host::native_program::run_if_asked(&args, Program::App, duolo_builtins::natives) {
        std::process::exit(i32::from(code != std::process::ExitCode::SUCCESS));
    }
    // `duolo` in an agent's conversation runs this program too (the script on its PATH adds `__cli`, see
    // platform::install_cli): act as the command line without opening any window. A `duolo` link (Homebrew)
    // has no `__cli` and is recognized by its name (platform::invoked_as_cli).
    let as_cli = std::env::args_os().nth(1).is_some_and(|arg| arg == duolo_cli::CLI_ARG);
    if as_cli || std::env::args_os().next().is_some_and(|arg0| platform::invoked_as_cli(&arg0)) {
        platform::attach_console();
        if let Ok(exe) = std::env::current_exe() {
            duolo_cli::set_app(platform::cli_program(exe));
        }
        // Help shows the usage as `duolo`, not the app binary's name.
        let args = std::iter::once("duolo".into()).chain(std::env::args_os().skip(if as_cli { 2 } else { 1 }));
        let code = duolo_cli::main(args);
        std::process::exit(i32::from(code != std::process::ExitCode::SUCCESS));
    }
    // First, while this is the only thread: it sets the process's environment from the last run's cache (`DUOLO_HOME`
    // may come from it). The login shell is read in the background: the window doesn't wait for it (see `shell_env`).
    #[cfg(unix)]
    shell_env::start();
    let paths = match Paths::discover() {
        Ok(paths) => paths,
        Err(err) => {
            duolo_core::i18n::apply_preference(duolo_core::settings::LANGUAGE_AUTO);
            return cannot_start(&err);
        }
    };
    platform::log_stderr(&paths.logs());
    duolo_core::errors::install(&paths, Program::App);
    duolo_core::errors::write_behind();
    let mut engine = match Engine::open(paths) {
        Ok(engine) => engine,
        Err(err) => {
            duolo_core::i18n::apply_preference(duolo_core::settings::LANGUAGE_AUTO);
            return cannot_start(&err);
        }
    };
    duolo_cli::host_actions::register(&mut engine);
    duolo_host::agent_path::start();
    // The language chosen, already for what starts before the window says it (`apply_locale`): the remote hosts
    // connected at startup take it with their `hello`.
    let chosen = duolo_core::Settings::load(&engine.paths().settings_file()).unwrap_or_default().language;
    duolo_core::i18n::apply_preference(&chosen);
    if let Ok(exe) = std::env::current_exe() {
        let bin = engine.paths().root().join("bin");
        match platform::install_cli(&bin, &platform::cli_program(exe.clone())) {
            Ok(()) => engine.set_cli_dir(bin),
            Err(err) => {
                eprintln!("cannot install the duolo command: {err}");
                duolo_core::errors::failed("cli.install", &err.into());
            }
        }
        // The agents that go on without Duolo run it too.
        engine.set_hook_program(platform::cli_program(exe));
    }
    let safe = plugins::safe_mode(std::env::args());
    let plugin_files = std::sync::Arc::new(plugin_files::PluginFiles::new(engine.paths().clone(), safe));
    let image_paths = engine.paths().clone();
    phone_theme::refresh(
        engine.paths(),
        &duolo_plugin_host::Registry::for_mode(engine.paths(), safe, crate::plugins::builtins()),
    );
    let state =
        AppState::new(engine, path_arg(std::env::args().skip(1), None).inspect(|p| eprintln!("open request: {p}")));

    let previews = state.previews.clone();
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
        // 记住窗口的大小、位置和是否最大化，下次照原样打开（Warp、Orca 都这样）。
        // 不记"是否可见"：macOS 上关窗口只是隐藏，记下来下次启动窗口就出不来了。
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED)
                .build(),
        )
        .manage(state)
        // Files from plugin folders (wallpapers, sounds), answered on a thread so the UI never waits on disk.
        .register_asynchronous_uri_scheme_protocol(duolo_plugin_host::files::SCHEME, move |_ctx, request, responder| {
            let files = plugin_files.clone();
            std::thread::spawn(move || responder.respond(files.respond(&request)));
        })
        .register_asynchronous_uri_scheme_protocol(image_files::SCHEME, move |_ctx, request, responder| {
            let paths = image_paths.clone();
            std::thread::spawn(move || responder.respond(image_files::respond(&paths, &request)));
        })
        .register_asynchronous_uri_scheme_protocol(documents::SCHEME, move |_ctx, request, responder| {
            let previews = previews.clone();
            std::thread::spawn(move || responder.respond(previews.respond(&request)));
        });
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
    let built = builder
        .setup(|app| {
            if let Err(err) = open_main_window(app) {
                no_main_window(app, &err);
                return Ok(());
            }
            // A version downloaded before installs first, while nothing runs and the window is still hidden.
            updater::init(app.handle());
            agent_updates::init(app.handle());
            // Here, not in `main`: a second launch handed to the running one by the single-instance plugin never
            // gets this far, and must not look like the running one having crashed.
            let paths = app.state::<AppState>().paths().clone();
            crashes::start(paths.reports(), uptime::start(paths.root().to_path_buf()));
            // The agents that went on without Duolo, before anything can start them a second time. Not in `main`
            // either: a second launch must not take them from the running one.
            let picked_up = duolo_engine::kept::pick_up(&app.state::<AppState>().engine, true);
            if picked_up > 0 {
                eprintln!("picked up {picked_up} agents that went on without Duolo");
            }
            duolo_engine::kept::expect_holder(&app.state::<AppState>().engine);
            first_launch_size(app);
            themed_background(app);
            // The window starts hidden (tauri.conf.json): started at login it stays in the background.
            if std::env::args().any(|arg| arg == BACKGROUND_ARG) {
                background::enter(app.handle());
            } else if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
            }
            let host = app.state::<AppState>().host.clone();
            let ui = Arc::new(host_ui::DesktopUi(app.handle().clone()));
            let window_ui = Arc::downgrade(&ui);
            host.start_link(platform::device_name(), platform::PLATFORM, move || {
                if let Some(ui) = window_ui.upgrade() {
                    let _ = ui.0.emit("desktop-prompts-changed", ());
                }
            });
            hosts::start(app.handle());
            duolo_host::plugins::start(&host, ui.clone(), plugins::options());
            if let Err(e) = duolo_host::tools::listen(&host) {
                eprintln!("tool listener: {e}");
                duolo_core::errors::failed("tools.listen", &e);
            }
            let settings = duolo_core::Settings::load(&app.state::<AppState>().paths().settings_file());
            let voice = settings.as_ref().map_or(true, duolo_core::Settings::voice_enabled);
            let chosen = settings.ok().and_then(|s| s.voice_shortcut);
            voice_key::set_preset(voice_key::Preset::from_id(chosen.as_deref()));
            refresh_menu(app.handle());
            commands::apply_voice_switch(app.handle(), voice);
            quota_events::start(host.clone());
            let handle = app.handle().clone();
            platform::init_notifications(move |task| alerts::open_task(&handle, task));
            // Agents that were running when Duolo restarted to update pick up where they were.
            let handle = app.handle().clone();
            thread::spawn(move || {
                // Also without its path: agents already started wait to hear that there is no holder.
                let program = std::env::current_exe().map(platform::cli_program).unwrap_or_default();
                let engine = &handle.state::<AppState>().engine;
                duolo_engine::kept::open_holder(engine, &program, duolo_core::build());
                // With the user's variables, read from the login shell in the meantime, even when it is slow.
                duolo_core::process::await_shell_env_to_resume();
                let engine = &handle.state::<AppState>().engine;
                let resume = || {
                    let resumed = duolo_engine::ops::resume_after_restart(engine);
                    if !resumed.is_empty() {
                        eprintln!("resumed {} agents after the restart", resumed.len());
                    }
                };
                resume();
                // Those left out until it was known whether they still run.
                if duolo_engine::kept::pick_up_rest(engine, true, None) {
                    resume();
                }
            });
            // Images of drafts never sent and of tasks closed since.
            let handle = app.handle().clone();
            thread::spawn(move || {
                let swept = duolo_engine::ops::sweep_attachments(&handle.state::<AppState>().engine);
                if swept > 0 {
                    eprintln!("deleted {swept} images nothing has any more");
                }
            });
            #[cfg(windows)]
            {
                let id = app.config().identifier.clone();
                let paths = host.paths().clone();
                let handle = app.handle().clone();
                thread::spawn(move || {
                    platform::follow_moved_app(&id, &paths);
                    // The add-project form may have asked where projects go before that was decided.
                    let _ = handle.emit(commands::STORAGE_CHANGED, ());
                });
            }
            duolo_host::start_loops(host, ui);
            voice_key::start(app.handle().clone());
            updater::start(app.handle());
            agent_updates::start(app.handle());
            duolo_host::stats::start(app.state::<AppState>().host.clone(), platform::PLATFORM);
            // From here on this thread draws the window.
            duolo_engine::held::watch_window_thread();
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::Focused(focused) = event {
                window.app_handle().state::<AppState>().alerts.set_focused(*focused);
                let state = window.app_handle().state::<AppState>();
                state.host.front.lock().unwrap_or_else(|p| p.into_inner()).set(*focused);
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
        .invoke_handler(in_order::off_main(with_changes(tauri::generate_handler![
            commands::snapshot,
            commands::page_visible,
            hosts::hosts_list,
            hosts::host_call,
            hosts::host_attach,
            hosts::host_reconnect,
            hosts::wsl_detect,
            hosts::host_add_wsl,
            hosts::ssh_names,
            hosts::host_add_ssh,
            hosts::host_answer,
            hosts::host_update,
            hosts::host_stop_agents,
            hosts::hosts_try_now,
            hosts::host_forward,
            hosts::host_forwards,
            hosts::host_end_forward,
            hosts::host_open_vscode,
            hosts::host_remove,
            hosts::host_log,
            hosts::host_reveal,
            hosts::host_open_terminal,
            hosts::host_clipboard_paths,
            hosts::host_put_images,
            commands::quit_options,
            request_full_quit,
            commands::go_background,
            commands::set_link_paused,
            commands::background_settings,
            commands::set_launch_at_login,
            commands::set_login_asked,
            commands::next_desktop_prompt,
            commands::request_plugin_consent,
            commands::finish_plugin_consent,
            commands::set_keep_awake,
            commands::usage_sharing,
            commands::set_share_usage,
            commands::first_run_unfinished,
            commands::set_first_run_over,
            commands::offline_summary,
            commands::set_on_quit,
            commands::startup_notices,
            commands::environment,
            commands::take_open_request,
            commands::add_project,
            commands::scratch_project,
            commands::keep_as_project,
            commands::clone_into_group,
            commands::clone_repo,
            commands::add_existing_repo,
            commands::remove_project_repo,
            commands::move_project,
            commands::projects_by_recent,
            commands::set_projects_by_recent,
            commands::dispatch_enabled,
            commands::set_dispatch_enabled,
            commands::task_toolbar,
            commands::set_task_toolbar,
            commands::create_task,
            commands::history_agents,
            commands::session_history,
            commands::import_session,
            commands::orca_found,
            commands::orca_scan,
            commands::orca_import,
            commands::session_preview,
            commands::resume_command,
            commands::first_start_pending,
            commands::unrecorded_turns,
            commands::export_csv,
            commands::save_image,
            commands::save_image_file,
            commands::discard_image,
            commands::agent_plugins,
            commands::add_agent,
            commands::acp_registry,
            commands::add_acp_agent,
            commands::chat_sign_in,
            commands::chat_new_session,
            commands::remove_agent,
            commands::set_agent_location,
            commands::appearance,
            commands::set_appearance,
            commands::plugins,
            commands::account_plugins,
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
            commands::set_interface,
            commands::agent_defaults,
            commands::set_default_reviewer,
            commands::set_default_surface,
            commands::app_info,
            commands::check_updates,
            commands::pending_update,
            commands::install_update,
            commands::auto_check_updates,
            commands::set_auto_check_updates,
            commands::worktree_for_new_tasks,
            commands::set_worktree_for_new_tasks,
            commands::storage_location,
            commands::set_storage_location,
            commands::agent_updates,
            commands::dismiss_agent_update,
            commands::check_agent_updates,
            commands::set_check_agent_updates,
            commands::task_events,
            commands::execute,
            commands::rename_task,
            commands::branches,
            commands::fetch_branches,
            commands::direct_branch,
            commands::review_bases,
            commands::github_issue,
            commands::discover_repos,
            commands::clone_project,
            commands::cancel_clone,
            commands::projects_home,
            commands::create_project_folder,
            commands::project_repos,
            commands::folder_repos,
            commands::set_repo_base,
            commands::github_repos,
            commands::add_repo,
            commands::set_project_setup,
            commands::setup_preview,
            commands::suggest_branch,
            commands::rename_branch,
            commands::set_base,
            commands::task_branches,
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
            commands::restart_agent,
            commands::set_task_account,
            commands::follow_chosen_account,
            commands::fork_task,
            commands::open_shell,
            commands::open_launch_shell,
            commands::close_shell,
            commands::set_surface,
            commands::set_task_permission,
            commands::set_task_model,
            commands::open_model_menu,
            commands::launch_settings,
            commands::set_launch_settings,
            commands::set_reviewer,
            commands::start_review,
            commands::start_self_review,
            commands::cancel_review,
            commands::decide_finding,
            commands::send_findings,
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
            commands::bot_agent,
            commands::set_bot_agent,
            commands::discard_plan,
            commands::attach,
            commands::write,
            commands::newline,
            commands::flush_queued,
            commands::clear_queued,
            commands::withdraw_waiting,
            commands::send_waiting_now,
            commands::move_waiting,
            commands::chat_commands,
            commands::tool_detail,
            commands::stop_background,
            commands::rewind_points,
            commands::rewind_chat,
            commands::send_chat_context,
            commands::insert_context,
            commands::send_text,
            commands::resize,
            setup::setup_start,
            setup::setup_write,
            setup::setup_resize,
            setup::setup_stop,
            setup::setup_signed_in,
            setup::setup_ai_prompt,
            commands::open_agent_app,
            commands::agent_accounts,
            commands::agent_models,
            commands::choose_account,
            commands::rename_account,
            commands::pause_account,
            commands::order_accounts,
            commands::remove_account,
            commands::set_usage_keys,
            commands::removed_accounts,
            commands::restore_accounts,
            commands::account_signed_in,
            commands::limit_reset_used,
            commands::reset_usage_limit,
            commands::auto_switch_account,
            commands::set_auto_switch_account,
            commands::fresh_session_on_switch,
            commands::set_fresh_session_on_switch,
            commands::account_usage,
            commands::token_usage,
            commands::agent_usage,
            commands::reported_usage,
            commands::diff_stat,
            commands::task_changes,
            commands::file_diff,
            commands::task_files,
            commands::send_comments,
            commands::plugin_call,
            commands::merge_task,
            commands::merge_check,
            commands::push_merge,
            commands::send_dictated,
            commands::pr_target,
            commands::task_pull_requests,
            commands::hosted_review,
            commands::hosting_check,
            commands::create_pr,
            commands::reveal,
            commands::open_document,
            commands::view_document,
            commands::document_version,
            commands::read_document,
            commands::save_document,
            commands::create_document,
            commands::rename_document,
            commands::trash_document,
            commands::notes_dir,
            commands::list_notes,
            commands::path_readable,
            commands::open_terminal,
            commands::open_url,
            commands::refuses_frames,
            commands::link_status,
            commands::link_phones,
            commands::link_hide_previews,
            commands::link_localhost,
            commands::set_link_localhost,
            commands::link_terminal,
            commands::set_link_terminal,
            commands::link_pair,
            commands::link_install_code,
            commands::link_unpair,
            commands::lan_status,
            commands::lan_set_enabled,
            commands::lan_update_profile,
            commands::lan_create_invite,
            commands::lan_redeem_invite,
            commands::lan_request_pair,
            commands::lan_respond_pair,
            commands::lan_update_peer_addr,
            commands::lan_unpair,
            commands::lan_send_message,
            commands::lan_send_file,
            commands::lan_investigate_exchange,
            commands::lan_send_draft_reply,
            commands::lan_dismiss_exchange,
            commands::clipboard_paths,
            commands::voice_start,
            commands::voice_stop_capture,
            commands::voice_cancel,
            commands::voice_status,
            commands::get_voice_settings,
            commands::set_voice_settings,
            commands::voice_key_status,
            commands::open_system_settings,
            commands::request_system_permission,
            commands::voice_finish,
            commands::log,
            commands::ui_error,
            commands::command_failed,
            commands::error_reports,
            commands::set_error_reports,
            commands::sent_error_reports,
            commands::diagnostics,
            commands::send_diagnostics,
            commands::sent_diagnostics,
            commands::delete_diagnostics,
            commands::quit,
            commands::quit_seen,
            commands::get_language,
            commands::system_languages,
            commands::set_language,
            commands::apply_locale,
            commands::notification_settings,
            commands::set_notification_settings,
            commands::set_viewing,
        ])))
        .build({
            let context = context();
            // 要在建窗口之前：窗口一建好，WebKit 就在新位置开始存东西了。
            #[cfg(target_os = "macos")]
            platform::migrate_bundle_id(&context.config().identifier);
            context
        });
    let app = match built {
        Ok(app) => app,
        // Not a panic: without a console nobody would see one, and its record wouldn't say what failed.
        Err(err) => return cannot_start(&err.into()),
    };

    app.run(|app, event| match event {
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_main_window(app),
        RunEvent::Exit => {
            duolo_engine::held::window_closing();
            let state = app.state::<AppState>();
            uptime::stopped(state.paths().root(), uptime::Kind::Quit);
            if let Some(plugins) = state.plugins.get() {
                plugins.shutdown();
            }
            hosts::disconnect_all(&state);
            // Nothing is left to end after `quit_now`; otherwise the system ends Duolo, not the user the agents.
            let leave = state.engine().take_leave();
            leave();
            duolo_core::errors::settle();
        }
        _ => {}
    });
}

/// `generate_context!` 会把界面文件和 Info.plist 嵌进程序，只能展开一次。
fn context() -> tauri::Context {
    tauri::generate_context!()
}

/// The UI's commands, each also raising the host's [`duolo_host::HostState::changed`] (but those it polls, see
/// [`duolo_host::QUIET_COMMANDS`]): what a command changes shows in the next snapshot without waiting for the snapshot
/// loop's idle pace. Their names go with the records of errors that follow (`duolo_core::errors::action`).
fn with_changes(
    handler: impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    move |invoke| {
        let app = invoke.message.webview().app_handle().clone();
        let quiet = duolo_host::QUIET_COMMANDS.contains(&invoke.message.command());
        if !quiet {
            duolo_core::errors::action(invoke.message.command());
        }
        let handled = handler(invoke);
        // After a command that ran right here. One that goes on in the background (an async command) is shown as the
        // engine raises its changes: saved state, recorded events, agents started.
        if let Some(state) = app.try_state::<AppState>().filter(|_| !quiet) {
            state.changed();
        }
        handled
    }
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

/// The window described in tauri.conf.json, which says `"create": false`: Tauri panics when one it makes itself fails.
fn open_main_window(app: &tauri::App) -> tauri::Result<()> {
    for window in &app.config().app.windows {
        tauri::WebviewWindowBuilder::from_config(app.handle(), window)?.build()?;
    }
    Ok(())
}

/// As [`cannot_start`], with the event loop running already.
fn no_main_window(app: &tauri::App, err: &tauri::Error) {
    eprintln!("duolo: no window: {err}");
    duolo_core::errors::failure("app.start", "internal", Some(&format!("window.{}", part_of(err))));
    duolo_core::errors::settle();
    let message = UserError::CannotStart { detail: err.to_string() }.localized();
    #[cfg(windows)]
    {
        let _ = app;
        platform::alert("Duolo", &message);
        std::process::exit(1);
    }
    #[cfg(not(windows))]
    app.dialog().message(message).title("Duolo").kind(MessageDialogKind::Error).show(|_| std::process::exit(1));
}

/// The data folder can't be opened (no permission, a read-only disk), or the window system doesn't start: says why and
/// ends, as otherwise opening Duolo would do nothing at all.
fn cannot_start(err: &anyhow::Error) {
    eprintln!("duolo: {err:#}");
    match err.downcast_ref::<tauri::Error>() {
        Some(err) => duolo_core::errors::failure("app.start", "internal", Some(&part_of(err))),
        None => duolo_core::errors::failed("app.start", err),
    }
    duolo_core::errors::settle();
    let message = UserError::CannotStart { detail: format!("{err:#}") }.localized();
    // The system's own message box: what failed may be what a window of Duolo's needs.
    #[cfg(windows)]
    platform::alert("Duolo", &message);
    #[cfg(not(windows))]
    show_and_exit(message);
    std::process::exit(1);
}

/// Shows `message` in a dialog without the main window, and exits when it is closed.
#[cfg(not(windows))]
fn show_and_exit(message: String) {
    let mut context = context();
    // No main window: without data the UI has nothing to show.
    context.config_mut().app.windows.clear();
    let _ = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            let dialog = app.dialog().message(message).title("Duolo").kind(MessageDialogKind::Error);
            dialog.show(move |_| handle.exit(1));
            Ok(())
        })
        .run(context);
}

/// The part of the window system that failed to start, for the record of it: never the error's text.
fn part_of(err: &tauri::Error) -> String {
    match err {
        tauri::Error::PluginInitialization(plugin, _) => format!("plugin.{plugin}"),
        tauri::Error::Runtime(_) => "runtime".into(),
        tauri::Error::Io(err) => format!("io.{:?}", err.kind()),
        _ => "other".into(),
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
        if !app.state::<AppState>().quit_seen.load(Ordering::Relaxed) {
            ask_to_force_quit(&app);
        }
    });
}

/// Asks with the system's dialog whether to quit though Duolo doesn't answer.
fn ask_to_force_quit(app: &AppHandle) {
    if app.state::<AppState>().asking_quit.swap(true, Ordering::Relaxed) {
        return;
    }
    let buttons =
        MessageDialogButtons::OkCancelCustom(duolo_core::t("confirm.quitAction"), duolo_core::t("common.cancel"));
    let dialog = app.dialog().message(duolo_core::t("quit.notResponding")).title("Duolo").buttons(buttons);
    let handle = app.clone();
    dialog.kind(MessageDialogKind::Warning).show(move |yes| {
        handle.state::<AppState>().asking_quit.store(false, Ordering::Relaxed);
        if yes {
            force_quit(handle, false);
        }
    });
}

/// Whether the engine's lock can be had within [`FORCE_QUIT_AFTER`]: quitting must not wait for one that is stuck.
fn engine_answers(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    let deadline = std::time::Instant::now() + FORCE_QUIT_AFTER;
    while matches!(state.host.engine.try_lock(), Err(std::sync::TryLockError::WouldBlock)) {
        if std::time::Instant::now() > deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
    true
}

/// 尽量先停下 Agent 再退出；后端也卡住时不再等。
fn force_quit(app: AppHandle, stop: bool) {
    let root = app.state::<AppState>().paths().root().to_path_buf();
    thread::spawn(move || {
        thread::sleep(FORCE_QUIT_AFTER);
        if stop {
            duolo_engine::kept::end_all(&root);
        }
        std::process::exit(1);
    });
    thread::spawn(move || {
        updater::end_agents(&app.state::<AppState>(), stop);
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

/// Quits, once the user chose to (the quit dialog, or "Quit Duolo" in the tray); `stop`: every agent stops, otherwise
/// those that can go on do. A new version already downloaded is installed on the way out, so the next start is the new
/// one.
pub(crate) fn quit_now(app: &AppHandle, stop: bool) {
    let app = app.clone();
    // Waits for the agents' processes to go, off the UI thread.
    thread::spawn(move || {
        if !engine_answers(&app) {
            return force_quit(app, stop);
        }
        updater::install_on_quit(&app, stop);
        app.exit(0);
    });
}

/// Both the window and the tray use this policy for a full quit that has not been confirmed. Asks the engine on a
/// thread of its own: this is called on the main thread.
#[tauri::command]
fn request_full_quit(app: AppHandle) {
    thread::spawn(move || confirm_full_quit(app));
}

fn confirm_full_quit(app: AppHandle) {
    if !engine_answers(&app) {
        return ask_to_force_quit(&app);
    }
    let options = commands::current_quit_options(&app.state::<AppState>());
    if !options.confirm_full_quit() {
        return quit_now(&app, options.remembered != Some(duolo_core::OnQuit::Leave));
    }
    // The tray menu still works while the dialog is up: a second "Quit" doesn't stack another one.
    static ASKING: AtomicBool = AtomicBool::new(false);
    if ASKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let count = options.live;
    let cancel = duolo_core::t("common.cancel");
    let (leave, stop) = (duolo_core::t("quit.leave"), duolo_core::t("quit.stopAll"));
    let (body, buttons) = if options.keeps {
        let buttons = MessageDialogButtons::YesNoCancelCustom(leave.clone(), stop.clone(), cancel);
        ("confirm.quitKeepsBody", buttons)
    } else {
        let quit = duolo_core::t("confirm.quitAction");
        ("confirm.quitBody", MessageDialogButtons::OkCancelCustom(quit, cancel))
    };
    let (handle, keeps) = (app.clone(), options.keeps);
    app.dialog()
        .message(duolo_core::tf(body, &[("count", &count)]))
        .title(duolo_core::t("confirm.quitTitle"))
        .buttons(buttons)
        .kind(MessageDialogKind::Warning)
        .show_with_result(move |answer| {
            ASKING.store(false, Ordering::SeqCst);
            // Which button it was comes back as a kind or as its text, by system.
            let is = |text: &str| matches!(&answer, MessageDialogResult::Custom(chosen) if chosen == text);
            match keeps {
                true if answer == MessageDialogResult::Yes || is(&leave) => quit_now(&handle, false),
                true if answer == MessageDialogResult::No || is(&stop) => quit_now(&handle, true),
                false if answer == MessageDialogResult::Ok || is(&duolo_core::t("confirm.quitAction")) => {
                    quit_now(&handle, true)
                }
                _ => {}
            }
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
            &item("voice", &t("menu.voice"), crate::voice_key::preset().accelerator())?,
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

/// Rebuilds the native menu (macOS), e.g. to show another voice shortcut.
pub fn refresh_menu(app: &AppHandle) {
    // Menus belong to the main thread; the language is the one of when it gets to it.
    #[cfg(target_os = "macos")]
    {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Err(err) = set_menu(&handle, duolo_core::i18n::locale()) {
                eprintln!("menu: {err}");
                duolo_core::errors::failed_std("menu.set", &err);
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

#[cfg(target_os = "macos")]
fn set_menu(app: &AppHandle, locale: &str) -> tauri::Result<()> {
    app.set_menu(build_menu(app, locale)?)?;
    if app.state::<AppState>().plugins.get().is_some() {
        let settings = duolo_core::Settings::load(&app.state::<AppState>().paths().settings_file());
        let voice = settings.as_ref().map_or(true, duolo_core::Settings::voice_enabled);
        update_native_menu_item(app, "duolo-edit-menu", "duolo:voice", voice);
    }
    Ok(())
}

/// 切换界面语言：重建菜单，审阅结论也改用这种语言。
pub fn apply_locale(app: &AppHandle, locale: &str) -> tauri::Result<()> {
    duolo_core::i18n::set_locale(locale);
    refresh_menu(app);
    let state = app.state::<AppState>();
    state.engine().set_reply_language(duolo_core::i18n::language_name(locale));
    if let Some(host) = state.plugins.get() {
        host.locale_changed(locale);
    }
    // Off this thread: a host that hangs mustn't hold the window up.
    if let Some(hosts) = state.hosts.get().cloned() {
        std::thread::spawn(move || hosts.set_locale());
    }
    Ok(())
}
