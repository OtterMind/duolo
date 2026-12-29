/**
 * What the UI asks its backend for that a browser answers itself, or that isn't there in one. Everything else goes to
 * the server. `scripts/check-web.mjs` makes sure each command the UI uses is in one of the three: one nobody thought of
 * would do nothing when clicked.
 */
import type {
  AccountPlugins, AgentUpdates, Appearance, BackgroundSettings, NotificationSettings, OfflineSummary, PluginsView,
  QuitOptions, Updates, UsageSharing, VoiceKeyStatus, VoiceSettings,
} from "../lib/api";
import type { HostInfo } from "../lib/hosts";

type Args = Record<string, any>;

/** What the user chose in this browser: another one, or the desktop, keeps its own. */
const CHOICES = "duolo.web.choices";
interface Choices {
  language?: string;
  appearance?: Partial<Appearance>;
}
function choices(): Choices {
  try {
    return JSON.parse(localStorage.getItem(CHOICES) ?? "{}");
  } catch {
    return {};
  }
}
const choose = (change: Choices) => localStorage.setItem(CHOICES, JSON.stringify({ ...choices(), ...change }));
const look = (change: Partial<Appearance>) => choose({ appearance: { ...choices().appearance, ...change } });

/** The server's themes, shown as chosen here. */
export const chosenLook = (appearance: Appearance): Appearance => ({ ...appearance, ...choices().appearance });

const nothing = () => null;
const no = () => false;
const none = () => [];

type Call = (method: string) => Promise<unknown>;

export const HERE: Record<string, (args: Args, call: Call) => unknown> = {
  get_language: () => choices().language ?? "auto",
  set_language: ({ language }) => choose({ language }),
  system_languages: () => [...navigator.languages],
  apply_locale: nothing,
  set_appearance: ({ theme, themeLight, themeDark }) => look({ theme, themeLight, themeDark }),
  set_interface: ({ contrast, glass }) => look({ appearanceContrast: contrast, glassOpacity: glass }),
  set_sound: ({ volume, muted }) => look({ soundVolume: volume, soundMuted: muted }),

  open_url: ({ url }) => {
    // Only what a link may lead to: not `javascript:`.
    if (/^(https?|mailto):/i.test(url)) window.open(url, "_blank", "noopener,noreferrer");
    return null;
  },
  log: ({ message }) => console.warn(message),
  ui_error: nothing,
  command_failed: nothing,
  page_visible: nothing,
  set_viewing: nothing,
  startup_notices: none,
  take_open_request: nothing,
  next_desktop_prompt: nothing,

  // One server, and it is "this computer".
  hosts_list: (): HostInfo[] => [],
  hosts_try_now: nothing,
  ssh_names: none,
  wsl_detect: () => ({ distros: [] }),

  // Nothing plugins draw is in the browser yet. Which built-in ones are on also decides which agents there are.
  plugins: async (_, call): Promise<PluginsView> => ({
    widgets: [], views: [], natives: [], entries: [], node: null, safe: false, dir: "",
    plugins: ((await call("enabled_builtins")) as string[]).map((id) => ({
      id, name: id, origin: "builtin", ok: true, enabled: true, version: "", description: null, execution: "data",
      needsNode: false, fingerprint: null, consent: "notNeeded", capabilities: [], capabilityInfo: [], granted: [],
      problems: [], running: false, crashes: 0, dir: null, commands: [],
    })),
  }),
  task_actions: none,
  // These two only read what the server knows itself.
  account_plugins: (): AccountPlugins => ({ meter: true, tokens: true }),
  reported_usage: none,
  suggest_branch: nothing,

  // The desktop app's own.
  pending_update: nothing,
  auto_check_updates: no,
  check_agent_updates: no,
  agent_updates: (): AgentUpdates => ({ enabled: false, latest: {}, dismissed: {}, unreachable: {} }),
  check_updates: (): Updates => ({ duolo: null, duoloFailed: false, agents: {} }),
  background_settings: (): BackgroundSettings => ({ launchAtLogin: false, loginAsked: true, keepAwake: false }),
  quit_options: (): QuitOptions => ({ live: 0, kept: 0, keeps: false, remembered: null, phones: 0, automations: 0 }),
  offline_summary: (): OfflineSummary => ({ sleep: 0, update: 0, quit: 0, crash: 0 }),
  first_run_unfinished: no,
  usage_sharing: (): UsageSharing => ({ on: false, available: false }),
  notification_settings: (): NotificationSettings => ({
    needsYou: false, done: false, permission: "unknown", microphone: "unknown", accessibility: "unknown",
  }),
  dispatch_enabled: no,
  bot_agent: () => "",
  bot_autonomy: () => "ask",
  get_voice_settings: (): VoiceSettings => ({ enabled: false, organize: false, words: [] }),
  voice_key_status: (): VoiceKeyStatus => ({ active: false, taken: false, shortcut: "" }),

  // Pasted files come with the paste itself (`files.ts`).
  clipboard_paths: none,
  path_readable: () => true,
  // Files are only looked at: null is "can't be edited".
  read_document: nothing,
};

/** Not in a browser, and nothing in it leads here (`__WEB__` in the components). */
export const ABSENT = new Set([
  // The Duolo Bot.
  "answer_patrols", "approve_plan", "bot_home", "cancel_wake", "discard_plan", "new_bot_conversation", "open_bot",
  "run_patrol", "set_bot_agent", "set_bot_autonomy", "set_dispatch_enabled", "set_patrol_enabled",
  // Plugins.
  "finish_plugin_consent", "github_issue", "plugin_add", "plugin_call", "plugin_catalog", "plugin_disable",
  "plugin_enable", "plugin_install_node", "plugin_log", "plugin_remove", "plugin_run", "request_plugin_consent",
  // Phones, voice.
  "link_hide_previews", "link_install_code", "link_localhost", "link_pair", "link_phones",
  "link_status", "link_terminal", "link_unpair", "set_link_localhost", "set_link_paused", "set_link_terminal",
  "set_voice_settings", "voice_cancel", "voice_finish", "voice_start", "voice_status", "voice_stop_capture",
  // Other hosts.
  "host_add_ssh", "host_add_wsl", "host_answer", "host_attach", "host_call", "host_clipboard_paths",
  "host_end_forward", "host_forward", "host_forwards", "host_log", "host_open_terminal", "host_open_vscode",
  "host_put_images", "host_reconnect", "host_remove", "host_reveal", "host_stop_agents", "host_update",
  // The computer the desktop app runs on: its windows, files, settings and updates.
  "delete_diagnostics", "diagnostics", "dismiss_agent_update", "error_reports", "export_csv",
  "go_background", "install_update", "open_agent_app", "open_document", "open_system_settings", "open_terminal",
  "quit", "quit_seen", "request_full_quit", "request_system_permission", "reveal", "send_diagnostics",
  "sent_diagnostics", "sent_error_reports", "set_auto_check_updates", "set_check_agent_updates", "set_error_reports",
  "set_keep_awake", "set_launch_at_login", "set_login_asked", "set_notification_settings",
  "set_on_quit", "set_share_usage", "set_first_run_over", "set_storage_location", "set_agent_location",
  // The side panel's browser: `localhost` there would be the user's own computer, not the server.
  "refuses_frames",
  // Editing files, the notes page.
  "create_document", "list_notes", "notes_dir", "rename_document", "save_document", "trash_document",
  // Installing an agent and signing in to it: in a shell on the server for now.
  "limit_reset_used", "account_signed_in", "setup_ai_prompt", "setup_resize", "setup_signed_in", "setup_start", "setup_stop", "setup_write",
  // API keys for the server's credential store.
  "set_usage_keys",
]);
