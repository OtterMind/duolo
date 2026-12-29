import { setVoiceEnabled, setVoiceShortcut, useTalkKey, useVoiceEnabled } from "../lib/voiceSwitch";
import { useAccountPlugins } from "../lib/accountPlugins";
import { useCallback, useEffect, useRef, useState } from "react";
import { Bot, ChevronRight, Info, Mic, Minus, Palette, Plus, Puzzle, Search, Server, SlidersHorizontal, Smartphone, TriangleAlert, UserRound, X } from "lucide-react";

import { LOCALES, useI18n, type LanguagePref, type MessageKey } from "../i18n";
import { pollVisible } from "../lib/visibility";
import {
  api,
  AUTONOMY,
  type AppUpdate,
  type BackgroundSettings as BackgroundSettingsView,
  type BotHome,
  type Check,
  type VoiceKeyStatus,
  type NotificationSettings,
  type Autonomy,
  type OnQuit,
  type Surface,
  type Updates,
  type VoiceSettings,
} from "../lib/api";
import { agentOptions, defaultChoice, rememberChoice } from "../lib/agents";
import { composing, isMac, kbd, VOICE_SHORTCUTS } from "../lib/platform";
import { agentEnabled, allPlugins, pluginName, pluginOf } from "../lib/plugins";
import { filesOpenAside, setFilesOpenAside } from "../lib/openFiles";
import { FONT_SIZES, setTerminalFontSize, terminalFontSize } from "../lib/terminalFont";
import { AccessRows } from "./SystemAccess";
import { AccountSettings } from "./AccountSettings";
import { AgentSettings } from "./AgentSettings";
import { AppearanceSettings } from "./AppearanceSettings";
import { ErrorReportSettings } from "./ErrorReports";
import { OrcaMigration, useOrcaFound } from "./OrcaMigration";
import { PhoneSettings } from "./PhoneSettings";
import { HostSettings } from "./SshSettings";
import { StorageLocation } from "./StorageLocation";
import { PluginSettings } from "./PluginSettings";

type Tab = "general" | "appearance" | "agents" | "voice" | "phone" | "hosts" | "accounts" | "plugins" | "about";

const TAB_KEY = "duolo.settingsTab";

/** Words each page answers to in the search box, besides its name: the names of its settings. */
const KEYWORDS: Record<Tab, MessageKey[]> = {
  general: [
    "settings.language",
    "settings.fontSize",
    "settings.projectOrder",
    "settings.writer",
    "settings.surface",
    "settings.reviewer",
    "settings.dispatch",
    "settings.bot",
    "access.title",
    "access.microphone",
    "access.disk",
    "access.files",
    "orca.title",
    "settings.notifications",
    "settings.notifyNeedsYou",
    "settings.notifyDone",
    "settings.background",
    "settings.privacy",
    "stats.share",
    "settings.onQuit",
    "settings.launchAtLogin",
    "settings.keepAwake",
  ],
  appearance: [
    "appearance.colorScheme",
    "appearance.themes",
    "appearance.interface",
    "appearance.contrast",
    "appearance.glass",
    "appearance.sounds",
    "appearance.volume",
  ],
  agents: [
    "agentSettings.permission",
    "agentSettings.args",
    "agentSettings.env",
    "setup.install",
    "setup.update",
    "update.agentCheck",
    "settings.agentVersions",
  ],
  accounts: ["account.autoSwitch", "account.freshSession", "account.add", "account.others", "setup.signIn", "usage.title"],
  voice: ["settings.voiceOn", "settings.hotkey", "settings.voiceWords"],
  phone: ["phone.pair", "phone.paired", "phone.localhost", "phone.hidePreviews"],
  hosts: ["ssh.title", "ssh.intro", "ssh.ports", "host.viewLog", "settings.wsl"],
  plugins: [],
  about: [
    "settings.checkUpdates",
    "update.autoCheck",
    "reports.toggle",
    "logs.send",
    "settings.configFile",
    "settings.dataDir",
  ],
};

/** One line under each page's title; pages without one explain themselves. */
const INTROS: Partial<Record<Tab, MessageKey>> = {
  general: "settings.generalIntro",
  agents: "agentSettings.intro",
  accounts: "account.intro",
  plugins: "plugin.intro",
};

/** 设置（左下角齿轮、⌘,）：左边分类（可以搜），右边内容。打开时回到上次看的那一类。 */
export function SettingsDialog({
  accessPath,
  env,
  onRefreshEnv,
  appUpdate,
  updating,
  onInstallUpdate,
  onClose,
  onError,
}: {
  accessPath?: string;
  /** 环境检查的结果：哪些 Agent 装了（默认 Agent 只能选装了的）。 */
  env: Check[] | null;
  /** Checks the environment again: an agent may have been installed or updated outside Duolo. */
  onRefreshEnv(): void;
  /** 能直接安装的 Duolo 新版本（后台查到的，或者在"关于"里查到的）。 */
  appUpdate: AppUpdate | null;
  updating: boolean;
  onInstallUpdate(): void;
  onClose(): void;
  onError(err: unknown): void;
}) {
  const { t } = useI18n();
  const accountPlugins = useAccountPlugins();
  const ref = useRef<HTMLDivElement>(null);
  const nav = useRef<HTMLElement>(null);
  const hasAccounts = allPlugins().some((p) => p.accounts || p.hasAccount);
  // Groups, each under its own heading: the app, agents and their accounts, input and the phone, plugins and about.
  const groups: { title: MessageKey; items: { id: Tab; label: string; icon: typeof Mic }[] }[] = [
    {
      title: "settings.groupApp",
      items: [
        { id: "general", label: t("settings.general"), icon: SlidersHorizontal },
        { id: "appearance", label: t("settings.appearance"), icon: Palette },
      ],
    },
    {
      title: "settings.groupAgents",
      items: [
        { id: "agents", label: t("agentSettings.title"), icon: Bot },
        ...(hasAccounts ? [{ id: "accounts" as const, label: t("account.title"), icon: UserRound }] : []),
      ],
    },
    {
      title: "settings.groupInput",
      items: [
        { id: "voice", label: t("settings.voice"), icon: Mic },
        { id: "phone", label: t("settings.phone"), icon: Smartphone },
        { id: "hosts", label: t("settings.hosts"), icon: Server },
      ],
    },
    {
      title: "settings.groupSystem",
      items: [
        { id: "plugins", label: t("settings.plugins"), icon: Puzzle },
        { id: "about", label: t("settings.about"), icon: Info },
      ],
    },
  ];
  if (__WEB__) {
    for (const group of groups) group.items = group.items.filter((x) => !["voice", "phone", "hosts", "plugins"].includes(x.id));
  }
  const tabs = groups.flatMap((g) => g.items);
  const [tab, setTab] = useState<Tab>(() => {
    const saved = readTab();
    return tabs.some((x) => x.id === saved) ? saved! : "general";
  });
  const [query, setQuery] = useState("");
  const needle = query.trim().toLowerCase();
  const words = (id: Tab) => [
    ...KEYWORDS[id].map((key) => t(key)),
    ...(id === "plugins" ? allPlugins().map((p) => p.name) : []),
  ];
  const matching = (x: { id: Tab; label: string }) =>
    !needle || [x.label, ...words(x.id)].some((w) => w.toLowerCase().includes(needle));
  const shown = groups.map((g) => ({ title: g.title, items: g.items.filter(matching) })).filter((g) => g.items.length > 0);

  useEffect(() => ref.current?.focus(), []);
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      // Above it may sit another window (upgrading an agent from About) or a menu: Esc is theirs. While
      // composing with an input method, Esc only ends the composition.
      const above = document.activeElement?.closest(".dialog");
      if (e.key !== "Escape" || composing(e) || document.querySelector(".context-menu")) return;
      if (!above || above === ref.current) {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [onClose]);

  const pick = (id: Tab) => {
    setTab(id);
    try {
      localStorage.setItem(TAB_KEY, id);
    } catch {
      // 记不住就下次从"通用"开始。
    }
  };
  /** Typing in the search box shows the first page that matches. */
  const search = (text: string) => {
    setQuery(text);
    const n = text.trim().toLowerCase();
    const first = tabs.find((x) => !n || [x.label, ...words(x.id)].some((w) => w.toLowerCase().includes(n)));
    if (first && n && !tabs.some((x) => x.id === tab && [x.label, ...words(x.id)].some((w) => w.toLowerCase().includes(n)))) {
      setTab(first.id);
    }
  };
  /** ↑ and ↓ move between the pages shown. */
  const step = (e: React.KeyboardEvent) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const list = shown.flatMap((g) => g.items);
    const at = list.findIndex((x) => x.id === tab);
    const next = list[(at + (e.key === "ArrowDown" ? 1 : list.length - 1)) % list.length];
    if (!next) return;
    e.preventDefault();
    pick(next.id);
    nav.current?.querySelector<HTMLElement>(`[data-tab="${next.id}"]`)?.focus();
  };
  const intro = INTROS[tab];

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div ref={ref} tabIndex={-1} className="dialog settings-dialog" role="dialog" aria-label={t("settings.title")}>
        <nav ref={nav} className="settings-nav" onKeyDown={step}>
          <label className="settings-search">
            <Search size={12} strokeWidth={2} />
            <input
              value={query}
              placeholder={t("settings.search")}
              aria-label={t("settings.search")}
              spellCheck={false}
              onChange={(e) => search(e.target.value)}
            />
          </label>
          {shown.length === 0 && <span className="settings-hint settings-no-match">{t("settings.noMatch")}</span>}
          {shown.map((group) => (
            <div key={group.title} className="settings-tab-group">
              <h3 className="settings-tab-title">{t(group.title)}</h3>
              {group.items.map(({ id, label, icon: Icon }) => (
                <button
                  key={id}
                  data-tab={id}
                  className={tab === id ? "settings-tab is-active" : "settings-tab"}
                  aria-current={tab === id ? "page" : undefined}
                  onClick={() => pick(id)}
                >
                  <Icon size={14} strokeWidth={1.75} />
                  {label}
                  {id === "about" && appUpdate && <span className="settings-tab-dot" title={t("update.available", { version: appUpdate.version })} />}
                </button>
              ))}
            </div>
          ))}
        </nav>
        <section className="settings-body">
          <header className="settings-body-head">
            <div className="grow">
              <h2 className="settings-crumb">
                <span className="settings-crumb-root">{t("settings.title")}</span>
                <ChevronRight size={13} strokeWidth={2} />
                {tabs.find((x) => x.id === tab)?.label}
              </h2>
              {intro && <p>{t(intro)}</p>}
            </div>
            <button className="icon-btn" title={t("common.collapse")} aria-label={t("common.collapse")} onClick={onClose}>
              <X size={15} strokeWidth={1.75} />
            </button>
          </header>
          <div className="settings-pane">
            {tab === "general" && <General env={env} onError={onError} accessPath={accessPath} />}
            {tab === "appearance" && <AppearanceSettings onError={onError} />}
            {tab === "about" && (
              <About appUpdate={appUpdate} updating={updating} onInstallUpdate={onInstallUpdate} onError={onError} />
            )}
            {tab === "voice" && <Voice onError={onError} />}
            {tab === "phone" && <PhoneSettings onError={onError} />}
            {tab === "hosts" && <HostSettings onError={onError} />}
            {tab === "accounts" && <AccountSettings key={accountPlugins.revision} env={env} onRefreshEnv={onRefreshEnv} onError={onError} />}
            {tab === "agents" && <AgentSettings env={env} onRefreshEnv={onRefreshEnv} onError={onError} />}
            {tab === "plugins" && <PluginSettings onError={onError} />}
          </div>
        </section>
      </div>
    </div>
  );
}

/** 下次打开设置时先显示哪一类（例如从左下角的额度点"管理账号"）。 */
export function rememberSettingsTab(tab: Tab) {
  try {
    localStorage.setItem(TAB_KEY, tab);
  } catch {
    // 记不住就打开上次的那一类。
  }
}

function readTab(): Tab | null {
  try {
    return localStorage.getItem(TAB_KEY) as Tab | null;
  } catch {
    return null;
  }
}

function General({ env, onError, accessPath }: { env: Check[] | null; onError(err: unknown): void; accessPath?: string }) {
  const { pref, setPref, t } = useI18n();
  const [fontSize, setFontSize] = useState(terminalFontSize);
  const [defaults, setDefaults] = useState<{ writer: string; reviewer: string; surface: Surface } | null>(null);
  const [byRecent, setByRecent] = useState<boolean | null>(null);
  const [dispatch, setDispatch] = useState<boolean | null>(null);
  const [worktree, setWorktree] = useState<boolean | null>(null);
  const [openAside, setOpenAside] = useState(filesOpenAside);
  const installed = agentOptions(env).filter((a) => a.installed);
  const orca = useOrcaFound();
  const [moving, setMoving] = useState(false);

  useEffect(() => {
    api.projectsByRecent().then(setByRecent, onError);
    api.dispatchEnabled().then(setDispatch, onError);
    api.worktreeForNewTasks().then(setWorktree, onError);
  }, [onError]);
  useEffect(() => {
    api.agentDefaults().then(
      (d) => setDefaults({ ...d, writer: defaultChoice(env, d).writer }),
      onError,
    );
  }, [env, onError]);

  /** 下拉框里要有当前值，哪怕它没装。 */
  const options = (selected: string, filter: (id: string) => boolean = () => true, reviewing = false) => {
    const list = installed.filter((a) => filter(a.id));
    // A reviewer that can't be limited to reading says so: a native option holds no icon.
    const label = (a: (typeof list)[number]) =>
      reviewing && allPlugins().find((p) => p.id === a.id)?.reviewsReadOnly === false
        ? t("settings.notReadOnly", { agent: a.name })
        : a.name;
    const missing = selected && agentEnabled(selected) && !list.some((a) => a.id === selected);
    return (
      <>
        {missing && (
          <option value={selected}>
            {t("settings.notInstalled", { agent: agentOptions(env).find((a) => a.id === selected)?.name ?? selected })}
          </option>
        )}
        {list.map((a) => (
          <option key={a.id} value={a.id}>
            {label(a)}
          </option>
        ))}
      </>
    );
  };

  const sizeAt = FONT_SIZES.indexOf(fontSize as (typeof FONT_SIZES)[number]);
  const setSize = (size: number) => {
    setTerminalFontSize(size);
    setFontSize(size);
  };

  return (
    <>
      <div className="settings-group-title">{t("settings.display")}</div>
      <div className="settings-card">
        <label className="settings-row">
          <span className="grow">{t("settings.language")}</span>
          <select value={pref} onChange={(e) => setPref(e.target.value as LanguagePref)}>
            <option value="auto">{t("sidebar.languageAuto")}</option>
            {LOCALES.map((l) => (
              <option key={l.code} value={l.code}>
                {l.name}
              </option>
            ))}
          </select>
        </label>
        <div className="settings-row">
          <span className="grow">{t("settings.fontSize")}</span>
          <span className="settings-stepper">
            <button
              title={t("settings.fontSmaller")}
              aria-label={t("settings.fontSmaller")}
              disabled={sizeAt <= 0}
              onClick={() => setSize(FONT_SIZES[sizeAt - 1])}
            >
              <Minus size={12} strokeWidth={2} />
            </button>
            <span>{fontSize}</span>
            <button
              title={t("settings.fontLarger")}
              aria-label={t("settings.fontLarger")}
              disabled={sizeAt < 0 || sizeAt >= FONT_SIZES.length - 1}
              onClick={() => setSize(FONT_SIZES[sizeAt + 1])}
            >
              <Plus size={12} strokeWidth={2} />
            </button>
          </span>
        </div>
        {!__WEB__ && (
          <label className="settings-row">
            <span className="grow">
              {t("settings.openFilesAside")}
              <span className="settings-hint">{t("settings.openFilesAsideHint")}</span>
            </span>
            <input
              type="checkbox"
              className="switch"
              checked={openAside}
              onChange={(e) => {
                setOpenAside(e.target.checked);
                setFilesOpenAside(e.target.checked);
              }}
            />
          </label>
        )}
        <label className="settings-row">
          <span className="grow">{t("settings.projectOrder")}</span>
          <select
            value={byRecent ? "recent" : "manual"}
            disabled={byRecent === null}
            onChange={(e) => {
              const on = e.target.value === "recent";
              setByRecent(on);
              api.setProjectsByRecent(on).catch(onError);
            }}
          >
            <option value="manual">{t("settings.projectOrderManual")}</option>
            <option value="recent">{t("settings.projectOrderRecent")}</option>
          </select>
        </label>
      </div>
      <div className="settings-group-title">{t("settings.newTasks")}</div>
      <div className="settings-card">
        <label className="settings-row">
          <span className="grow">
            {t("settings.writer")}
            <span className="settings-hint">{t("settings.writerHint")}</span>
          </span>
          <select
            value={defaults?.writer ?? ""}
            disabled={!defaults}
            onChange={(e) => {
              rememberChoice({ writer: e.target.value });
              setDefaults((d) => d && { ...d, writer: e.target.value });
            }}
          >
            {defaults && options(defaults.writer)}
          </select>
        </label>
        <div className="settings-row">
          <span className="grow">{t("settings.surface")}</span>
          <span className="settings-segmented" role="radiogroup" aria-label={t("settings.surface")}>
            {(["terminal", "chat"] as const).map((surface) => (
              <button
                key={surface}
                role="radio"
                aria-checked={defaults?.surface === surface}
                className={defaults?.surface === surface ? "is-on" : ""}
                disabled={!defaults}
                onClick={() => {
                  setDefaults((d) => d && { ...d, surface });
                  api.setDefaultSurface(surface).catch(onError);
                }}
              >
                {t(surface === "terminal" ? "settings.surfaceTerminal" : "settings.surfaceChat")}
              </button>
            ))}
          </span>
        </div>
        <label className="settings-row">
          <span className="grow">
            {t("settings.reviewer")}
            <span className="settings-hint">{t("settings.reviewerHint")}</span>
          </span>
          <select
            value={defaults?.reviewer ?? ""}
            disabled={!defaults}
            onChange={(e) => {
              const reviewer = e.target.value;
              setDefaults((d) => d && { ...d, reviewer });
              api.setDefaultReviewer(reviewer).catch(onError);
            }}
          >
            {defaults && options(defaults.reviewer, (id) => allPlugins().find((p) => p.id === id)?.reviews ?? true, true)}
          </select>
        </label>
        <label className="settings-row">
          <span className="grow">
            {t("settings.worktreeForNewTasks")}
            <span className="settings-hint">{t("settings.worktreeForNewTasksHint")}</span>
          </span>
          <input
            type="checkbox"
            className="switch"
            checked={worktree ?? true}
            disabled={worktree === null}
            onChange={(e) => {
              const on = e.target.checked;
              setWorktree(on);
              api.setWorktreeForNewTasks(on).catch(onError);
            }}
          />
        </label>
        {!__WEB__ && <StorageLocation onError={onError} />}
        {!__WEB__ && (
          <label className="settings-row">
            <span className="grow">
              {t("settings.dispatch")}
              <span className="settings-hint">{t("settings.dispatchHint")}</span>
            </span>
            <input
              type="checkbox"
              className="switch"
              checked={dispatch ?? true}
              disabled={dispatch === null}
              onChange={(e) => {
                const on = e.target.checked;
                setDispatch(on);
                api.setDispatchEnabled(on).catch(onError);
              }}
            />
          </label>
        )}
      </div>
      {orca && (
        <div className="settings-card">
          <div className="settings-row">
            <span className="grow">
              {t("orca.title")}
              <span className="settings-hint">{t("orca.hint")}</span>
            </span>
            <button className="btn small" onClick={() => setMoving(true)}>{t("orca.open")}</button>
          </div>
        </div>
      )}
      {moving && <OrcaMigration onClose={() => setMoving(false)} />}
      {dispatch && <BotSettings env={env} onError={onError} />}
      {/* Duolo's notification channels; plugins only decide when to remind (`notify/task`). */}
      {!__WEB__ && (
        <>
          <Notifications onError={onError} accessPath={accessPath} />
          <BackgroundSettings onError={onError} />
          <PrivacySettings onError={onError} />
        </>
      )}
    </>
  );
}

/** Running without a window (docs/design/background-service.md): what quitting does. */
function BackgroundSettings({ onError }: { onError(err: unknown): void }) {
  const { t } = useI18n();
  /** `undefined` while loading. */
  const [onQuit, setOnQuit] = useState<OnQuit | null | undefined>(undefined);
  const [keeps, setKeeps] = useState(false);
  const [settings, setSettings] = useState<BackgroundSettingsView | null>(null);
  useEffect(() => {
    api.quitOptions().then((o) => {
      setOnQuit(o.remembered);
      setKeeps(o.keeps);
    }, onError);
    api.backgroundSettings().then(setSettings, onError);
  }, [onError]);
  const toggle = (label: string, hint: string, checked: boolean | undefined, set: (on: boolean) => Promise<void>, key: keyof BackgroundSettingsView) => (
    <label className="settings-row">
      <span className="grow">
        {label}
        <span className="settings-hint">{hint}</span>
      </span>
      <input
        type="checkbox"
        className="switch"
        checked={checked ?? false}
        disabled={!settings}
        onChange={(e) => {
          const on = e.target.checked;
          setSettings((old) => old && { ...old, [key]: on });
          set(on).catch((err) => {
            setSettings((old) => old && { ...old, [key]: !on });
            onError(err);
          });
        }}
      />
    </label>
  );
  return (
    <>
      <div className="settings-group-title">{t("settings.background")}</div>
      <div className="settings-card">
        <label className="settings-row">
          <span className="grow">
            {t("settings.onQuit")}
            <span className="settings-hint">{t(isMac ? "settings.onQuitHintMac" : "settings.onQuitHint")} {!isMac && t("quit.trayFallback")}</span>
          </span>
          <select
            value={onQuit ?? "ask"}
            disabled={onQuit === undefined}
            onChange={(e) => {
              const next = e.target.value === "ask" ? null : (e.target.value as OnQuit);
              setOnQuit(next);
              api.setOnQuit(next).catch(onError);
            }}
          >
            <option value="ask">{t("settings.onQuitAsk")}</option>
            <option value="background">{t("settings.onQuitBackground")}</option>
            {(keeps || onQuit === "leave") && <option value="leave">{t("settings.onQuitLeave")}</option>}
            <option value="stop">{t("settings.onQuitStop")}</option>
          </select>
        </label>
        {toggle(t("settings.launchAtLogin"), t("settings.launchAtLoginHint"), settings?.launchAtLogin, api.setLaunchAtLogin, "launchAtLogin")}
        {toggle(t("settings.keepAwake"), t("settings.keepAwakeHint"), settings?.keepAwake, api.setKeepAwake, "keepAwake")}
      </div>
    </>
  );
}

/** Whether usage statistics are shared; nothing where they are never sent (a development build, a server of one's own). */
function PrivacySettings({ onError }: { onError(err: unknown): void }) {
  const { t } = useI18n();
  const [on, setOn] = useState<boolean | null>(null);
  useEffect(() => {
    api.usageSharing().then((sharing) => setOn(sharing.available ? sharing.on : null), onError);
  }, [onError]);
  if (on === null) return null;
  return (
    <>
      <div className="settings-group-title">{t("settings.privacy")}</div>
      <div className="settings-card">
        <label className="settings-row">
          <span className="grow">
            {t("stats.share")}
            <span className="settings-hint">{t("stats.shareHint")}</span>
          </span>
          <input
            type="checkbox"
            className="switch"
            checked={on}
            onChange={(e) => {
              const next = e.target.checked;
              setOn(next);
              api.setShareUsage(next).catch((err) => {
                onError(err);
                // It may have been saved all the same: show what it is now.
                api.usageSharing().then((sharing) => setOn(sharing.on), onError);
              });
            }}
          />
        </label>
      </div>
    </>
  );
}

/**
  * Duolo Bot: how much it does on its own (enforced in code, see docs/mobile-bot.md), and the daily patrol switches.
 */
/** Each autonomy level's name and what it means (locale keys). */
const AUTONOMY_TEXT = {
  ask: { name: "settings.autonomy.ask", hint: "settings.autonomy.askHint" },
  auto: { name: "settings.autonomy.auto", hint: "settings.autonomy.autoHint" },
  open: { name: "settings.autonomy.open", hint: "settings.autonomy.openHint" },
} as const;

function BotSettings({ env, onError }: { env: Check[] | null; onError(err: unknown): void }) {
  const { t } = useI18n();
  const [autonomy, setAutonomy] = useState<Autonomy | null>(null);
  const [agent, setAgent] = useState<string | null>(null);
  const [home, setHome] = useState<BotHome | null>(null);
  useEffect(() => {
    api.botAutonomy().then(setAutonomy, onError);
    api.botAgent().then(setAgent, onError);
    api.botHome().then(setHome, onError);
  }, [onError]);
  // The installed agents; the one it runs on stays listed even when it isn't.
  const agents = agentOptions(env).filter((a) => a.installed);
  const pickAgent = (kind: string) => {
    const before = agent;
    setAgent(kind);
    api.setBotAgent(kind).catch((err) => {
      setAgent(before);
      onError(err);
    });
  };
  const level = autonomy ?? "auto";
  const row = (key: string, label: string, hint: string, checked: boolean, disabled: boolean, set: (on: boolean) => void) => (
    <label className="settings-row" key={key}>
      <span className="grow">
        {label}
        <span className="settings-hint">{hint}</span>
      </span>
      <input type="checkbox" className="switch" checked={checked} disabled={disabled} onChange={(e) => set(e.target.checked)} />
    </label>
  );
  return (
    <>
      <div className="settings-group-title">{t("settings.bot")}</div>
      <div className="settings-card">
        <div className="settings-row">
          <span className="grow">
            {t("settings.botAutonomy")}
            <span className="settings-hint">{t(AUTONOMY_TEXT[level].hint)}</span>
          </span>
          <span className="settings-segmented" role="radiogroup" aria-label={t("settings.botAutonomy")}>
            {AUTONOMY.map((option) => (
              <button
                key={option}
                role="radio"
                aria-checked={level === option}
                className={level === option ? "is-on" : ""}
                disabled={!autonomy}
                onClick={() => {
                  setAutonomy(option);
                  api.setBotAutonomy(option).catch(onError);
                }}
              >
                {t(AUTONOMY_TEXT[option].name)}
              </button>
            ))}
          </span>
        </div>
        <label className="settings-row">
          <span className="grow">
            {t("settings.botAgent")}
            <span className="settings-hint">{t("settings.botAgentHint")}</span>
          </span>
          {/* Until the environment check is back, only the one it runs on, not yet known to be missing. */}
          <select value={agent ?? ""} disabled={!agent || env === null} onChange={(e) => pickAgent(e.target.value)}>
            {agent && !agents.some((a) => a.id === agent) && (
              <option value={agent} disabled>
                {env === null ? pluginName(agent) : t("settings.notInstalled", { agent: pluginName(agent) })}
              </option>
            )}
            {agents.map((a) => (
              <option key={a.id} value={a.id}>
                {pluginOf(a.id)?.botByMessage ? t("settings.botAgentByMessage", { agent: a.name }) : a.name}
              </option>
            ))}
          </select>
        </label>
        {home?.patrols.map((p) =>
          row(p.id, t("settings.botPatrol", { patrol: p.title }), p.body, p.enabled, false, (on) => {
            setHome((old) => old && { ...old, patrols: old.patrols.map((x) => (x.id === p.id ? { ...x, enabled: on } : x)) });
            api.setPatrolEnabled(p.id, on).catch(onError);
          }),
        )}
      </div>
    </>
  );
}

/** 系统通知的开关：任务等你处理、做完时提醒（规则见 `crates/duolo-engine/src/notify.rs`）。 */
export function Notifications({ onError, accessPath }: { onError(err: unknown): void; accessPath?: string }) {
  const { t } = useI18n();
  const [settings, setSettings] = useState<NotificationSettings | null>(null);

  const save = (next: NotificationSettings) => {
    setSettings(next);
    api.setNotificationSettings({ needsYou: next.needsYou, done: next.done }).catch(onError);
  };
  const toggle = (key: "needsYou" | "done", label: string, hint: string) => (
    <label className="settings-row">
      <span className="grow">
        {label}
        <span className="settings-hint">{hint}</span>
      </span>
      <input
        type="checkbox"
        className="switch"
        checked={settings?.[key] ?? false}
        disabled={!settings}
        onChange={(e) => settings && save({ ...settings, [key]: e.target.checked })}
      />
    </label>
  );

  return (
    <>
      <div className="settings-group-title">{t("access.title")}</div>
      <AccessRows onError={onError} onInitialSettings={setSettings} accessPath={accessPath} />
      <div className="settings-group-title">{t("settings.notifications")}</div>
      <div className="settings-card">
        {toggle("needsYou", t("settings.notifyNeedsYou"), t("settings.notifyNeedsYouHint"))}
        {toggle("done", t("settings.notifyDone"), t("settings.notifyDoneHint"))}
      </div>
    </>
  );
}

function About({
  appUpdate,
  updating,
  onInstallUpdate,
  onError,
}: {
  appUpdate: AppUpdate | null;
  updating: boolean;
  onInstallUpdate(): void;
  onError(err: unknown): void;
}) {
  const { t } = useI18n();
  const [info, setInfo] = useState<{ version: string; dataDir: string; configFile: string } | null>(null);
  const [autoCheck, setAutoCheck] = useState<boolean | null>(null);
  /** null：正在查。 */
  const [updates, setUpdates] = useState<Updates | null>(null);
  const check = useCallback(() => {
    setUpdates(null);
    // 查不到时当作网络不通，各个 Agent 只显示装的版本。
    api.checkUpdates().then(setUpdates, () => setUpdates({ duolo: null, duoloFailed: true, agents: {} }));
  }, []);

  useEffect(() => {
    api.appInfo().then(setInfo, onError);
    api.autoCheckUpdates().then(setAutoCheck, onError);
  }, [onError]);
  // 打开这一页就查一次。
  useEffect(check, [check]);

  // The server updates the page along with itself, and its folders can't be opened from here.
  if (__WEB__) {
    return (
      <div className="settings-card">
        <div className="settings-row"><span className="grow">Duolo {info?.version ?? ""}</span></div>
        <div className="settings-row">
          <span className="grow">
            {t("settings.dataDir")}
            <span className="settings-hint">{info?.dataDir}</span>
          </span>
        </div>
      </div>
    );
  }
  const reveal = t(isMac ? "task.reveal" : "task.openFolder");
  return (
    <>
      <div className="settings-card">
        <div className="settings-row">
          <span className="grow">
            Duolo {info?.version ?? ""}
            <span className="settings-hint">
              {appUpdate
                ? t("settings.newVersion", { version: appUpdate.version })
                : updates === null
                  ? t("settings.checking")
                  : updates.duolo
                    ? t("settings.newVersion", { version: updates.duolo.version })
                    : updates.duoloFailed
                      ? t("settings.checkFailed")
                      : t("settings.upToDate")}
            </span>
          </span>
          {/* 能直接装的（后台查到的，或者这次查到时也会通过事件传过来）：更新并重启；不能的：打开下载页。 */}
          {appUpdate ? (
            <button className="btn small primary" disabled={updating} onClick={onInstallUpdate}>
              {updating ? t("update.installing") : t("update.install")}
            </button>
          ) : updates?.duolo && !updates.duolo.installable ? (
            <button className="btn small primary" onClick={() => api.openUrl(updates.duolo!.url).catch(onError)}>
              {t("settings.download")}
            </button>
          ) : (
            <button className="btn small" disabled={updates === null} onClick={check}>
              {t("settings.checkUpdates")}
            </button>
          )}
        </div>
        <label className="settings-row">
          <span className="grow">
            {t("update.autoCheck")}
            <span className="settings-hint">{t("update.autoCheckHint")}</span>
          </span>
          <input
            type="checkbox"
            className="switch"
            checked={autoCheck ?? false}
            disabled={autoCheck === null}
            onChange={(e) => {
              setAutoCheck(e.target.checked);
              api.setAutoCheckUpdates(e.target.checked).catch(onError);
            }}
          />
        </label>
      </div>
      <ErrorReportSettings onError={onError} />
      <div className="settings-card">
        <div className="settings-row">
          <span className="grow">
            {t("settings.configFile")}
            <span className="settings-hint">{info?.configFile}</span>
          </span>
          <button className="btn small" disabled={!info} onClick={() => info && api.reveal(info.configFile).catch(onError)}>
            {reveal}
          </button>
        </div>
        <div className="settings-row">
          <span className="grow">
            {t("settings.dataDir")}
            <span className="settings-hint">{info?.dataDir}</span>
          </span>
          <button className="btn small" disabled={!info} onClick={() => info && api.reveal(info.dataDir).catch(onError)}>
            {reveal}
          </button>
        </div>
      </div>
    </>
  );
}

function Voice({ onError }: { onError(err: unknown): void }) {
  const { t } = useI18n();
  const [voice, setVoice] = useState<VoiceSettings | null>(null);
  // 编辑中的词（逗号、换行分开），离开输入框时保存，后端负责拆开去重。
  const [words, setWords] = useState("");
  const keyStatus = useVoiceKeyStatus();
  const talkKey = useTalkKey();

  useEffect(() => {
    api.getVoiceSettings().then((v) => {
      setVoice(v);
      setWords(v.words.join(", "));
    }, onError);
  }, [onError]);

  const saveVoice = (next: VoiceSettings) => {
    setVoice(next);
    api.setVoiceSettings(next).catch(onError);
  };
  const on = useVoiceEnabled();
  // Closing settings (Esc, another page) doesn't blur the box first: save what was typed on the way out.
  const pending = useRef({ voice, words });
  pending.current = { voice, words };
  useEffect(
    () => () => {
      const { voice: last, words: typed } = pending.current;
      if (last && typed !== last.words.join(", ")) api.setVoiceSettings({ ...last, words: [typed] }).catch(onError);
    },
    [onError],
  );

  return (
    <>
      {on && keyStatus?.taken && (
        <div className="settings-note">
          <TriangleAlert size={13} strokeWidth={1.75} />
          <span className="grow">{t("settings.voiceShortcutTaken", { key: talkKey })}</span>
        </div>
      )}
      <div className="settings-card">
        <label className="settings-row">
          <span className="grow">{t("settings.voiceOn")}</span>
          <input
            type="checkbox"
            className="switch"
            checked={on}
            disabled={!voice}
            onChange={(e) => {
              if (!voice) return;
              setVoiceEnabled(e.target.checked);
              saveVoice({ ...voice, enabled: e.target.checked });
            }}
          />
        </label>
      </div>
      <div className="settings-card">
        <label className="settings-row">
          <span className="grow">{t("settings.hotkey")}</span>
          <select
            value={voice?.shortcut ?? VOICE_SHORTCUTS[0].id}
            disabled={!voice}
            onChange={(e) => {
              if (!voice) return;
              setVoiceShortcut(e.target.value);
              saveVoice({ ...voice, shortcut: e.target.value });
            }}
          >
            {VOICE_SHORTCUTS.map((s) => (
              <option key={s.id} value={s.id}>
                {kbd(s.keys)}
              </option>
            ))}
          </select>
        </label>
        <div className="settings-row">
          <span className="settings-hint">{t("settings.voiceHowTo", { key: talkKey })}</span>
        </div>
      </div>
      <div className="settings-group-title">{t("settings.voiceWords")}</div>
      <div className="settings-card">
        <div className="settings-words">
          <textarea
            value={words}
            disabled={!voice}
            rows={3}
            spellCheck={false}
            placeholder={t("settings.voiceWordsPlaceholder")}
            onChange={(e) => setWords(e.target.value)}
            onBlur={() => voice && saveVoice({ ...voice, words: [words] })}
          />
          <span className="settings-hint">{t("settings.voiceWordsHint")}</span>
        </div>
      </div>
    </>
  );
}

/** Whether the voice shortcut works; refreshed every 2 seconds while settings are open. */
export function useVoiceKeyStatus() {
  const [status, setStatus] = useState<VoiceKeyStatus | null>(null);
  useEffect(() => {
    let alive = true;
    const load = () => api.voiceKeyStatus().then((s) => alive && setStatus(s), () => {});
    const stop = pollVisible(load, 2000);
    return () => {
      alive = false;
      stop();
    };
  }, []);
  return status;
}
